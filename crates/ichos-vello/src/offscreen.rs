//! Drawing an editor without a window: for screenshots, documentation and
//! tests that check how a panel looks.
//!
//! ```no_run
//! use ichos_vello::{Knob, Theme, offscreen};
//! # let gain = ichos_params::FloatParam::new("g", "Gain", 0.5, ichos_params::FloatRange::Linear { min: 0.0, max: 1.0 });
//! if let Some(shot) = offscreen::render((300, 200), 2.0, Theme::default(), |ui| {
//!     Knob::new(&gain).show_labelled(ui, ui.rect());
//! }) {
//!     shot.save_png("knob.png".as_ref()).unwrap();
//! }
//! ```

use crate::input::Input;
use crate::text::Fonts;
use crate::ui::{Memory, Ui};
use crate::{Theme, paint};
use ichos_wgpu_baseview::wgpu;
use std::path::Path;
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions};

/// A rendered frame: RGBA pixels, row by row.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Snapshot {
    /// Saves the frame as a PNG.
    pub fn save_png(&self, path: &Path) -> std::io::Result<()> {
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut encoder = png::Encoder::new(file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer
            .write_image_data(&self.rgba)
            .map_err(std::io::Error::other)?;
        writer.finish().map_err(std::io::Error::other)
    }
}

/// Draws one frame of `size` logical pixels at `scale` (2 for a Retina
/// picture) with `draw`, as an editor would, and reads it back. No input
/// reaches the widgets, and egui drawn with [`Ui::egui_in`] is left out.
/// Returns `None` without a GPU, and with only Windows' software renderer,
/// which crashes.
pub fn render(
    size: (u32, u32),
    scale: f32,
    theme: Theme,
    draw: impl FnOnce(&mut Ui<'_>),
) -> Option<Snapshot> {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    if !ichos_wgpu_baseview::is_usable(&adapter) {
        return None;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).ok()?;

    let mut memory = Memory {
        theme,
        ..Memory::default()
    };
    let mut fonts = Fonts::new(&[]);
    let host = ichos_core::DirectHost;
    let input = Input::default();
    let mut scene = vello::Scene::new();
    let logical = (size.0 as f32, size.1 as f32);
    {
        #[cfg(feature = "egui")]
        let ctx = egui::Context::default();
        #[cfg(feature = "egui")]
        ctx.begin_pass(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(logical.0, logical.1),
            )),
            ..Default::default()
        });
        let mut ui = Ui::new(
            &mut scene,
            &input,
            &mut memory,
            &mut fonts,
            &host,
            logical,
            1.0,
        );
        #[cfg(feature = "egui")]
        ui.set_egui(&ctx);
        draw(&mut ui);
        // Headless: nothing uploads egui's textures.
        #[cfg(feature = "egui")]
        ctx.end_pass().textures_delta.clear();
    }
    let background = paint::color(memory.theme.palette.background);
    let mut scaled = vello::Scene::new();
    scaled.append(&scene, Some(vello::kurbo::Affine::scale(scale as f64)));

    let (width, height) = (
        (size.0 as f32 * scale).round() as u32,
        (size.1 as f32 * scale).round() as u32,
    );
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let mut renderer = Renderer::new(
        &device,
        RendererOptions {
            antialiasing_support: AaSupport::area_only(),
            ..Default::default()
        },
    )
    .ok()?;
    renderer
        .render_to_texture(
            &device,
            &queue,
            &scaled,
            &view,
            &RenderParams {
                base_color: background,
                width,
                height,
                antialiasing_method: AaConfig::Area,
            },
        )
        .ok()?;

    let row = (width * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    let data = buffer.slice(..).get_mapped_range().ok()?;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        rgba.extend_from_slice(&data[(y * row) as usize..][..(width * 4) as usize]);
    }
    Some(Snapshot {
        width,
        height,
        rgba,
    })
}

#[cfg(all(test, windows))]
mod tests {
    /// On a machine without a graphics driver, such as GitHub's, this
    /// crashed the whole process.
    #[test]
    fn a_picture_is_drawn_or_refused_but_never_crashes() {
        let theme = crate::Theme::default();
        let shot = super::render((64, 64), 1.0, theme, |ui| {
            let rect = ui.rect();
            ui.painter().rect_filled(rect, 4.0, ecolor::Color32::WHITE);
        });
        assert_eq!(shot.is_some(), ichos_wgpu_baseview::gpu_available());
    }
}
