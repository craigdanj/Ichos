//! Helpers for the widgets' tests: a host that records edits, and frames of
//! input without a window or GPU.

use crate::input::Input;
use crate::text::Fonts;
use crate::ui::{Memory, Ui};
use emath::Pos2;
use ichos_core::GuiHost;
use ichos_params::{FloatParam, FloatRange, Param};
use std::sync::Mutex;

/// Records the edits widgets send, and applies them.
#[derive(Default)]
pub(crate) struct Recorder(Mutex<Vec<String>>);

impl Recorder {
    /// The edits so far, emptying the record.
    pub(crate) fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl GuiHost for Recorder {
    fn begin_edit(&self, _: &dyn Param) {
        self.0.lock().unwrap().push("begin".into());
    }
    fn set_param(&self, param: &dyn Param, normalized: f32) {
        param.set_normalized(normalized);
        self.0.lock().unwrap().push(format!("set {normalized:.3}"));
    }
    fn end_edit(&self, _: &dyn Param) {
        self.0.lock().unwrap().push("end".into());
    }
}

/// A test bench: the host, the UI's memory and fonts.
pub(crate) struct Bench {
    pub(crate) host: Recorder,
    memory: Memory,
    fonts: Fonts,
}

impl Bench {
    pub(crate) fn new() -> Self {
        Self {
            host: Recorder::default(),
            memory: Memory::default(),
            fonts: Fonts::new(&[]),
        }
    }

    /// Runs one 400×200 frame with `input`, drawing with `draw`.
    pub(crate) fn frame<R>(&mut self, input: Input, draw: impl FnOnce(&mut Ui<'_>) -> R) -> R {
        self.frame_sized(input, (400.0, 200.0), &mut vello::Scene::new(), draw)
    }

    /// Runs one `size` frame with `input`, drawing into `scene`.
    pub(crate) fn frame_sized<R>(
        &mut self,
        input: Input,
        size: (f32, f32),
        scene: &mut vello::Scene,
        draw: impl FnOnce(&mut Ui<'_>) -> R,
    ) -> R {
        let mut ui = Ui::new(
            scene,
            &input,
            &mut self.memory,
            &mut self.fonts,
            &self.host,
            size,
            1.0,
        );
        draw(&mut ui)
    }
}

impl Bench {
    /// Runs one frame with egui over it, as the editor does: `input` for the
    /// Vello widgets, `events` for egui. Returns what `draw` returned and
    /// the text egui showed.
    #[cfg(feature = "egui")]
    pub(crate) fn frame_with_egui<R>(
        &mut self,
        ctx: &egui::Context,
        input: Input,
        events: Vec<egui::Event>,
        draw: impl FnOnce(&mut Ui<'_>) -> R,
    ) -> (R, Vec<String>) {
        let raw = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            ..Default::default()
        };
        ctx.begin_pass(raw);
        let mut scene = vello::Scene::new();
        let result = {
            let mut ui = Ui::new(
                &mut scene,
                &input,
                &mut self.memory,
                &mut self.fonts,
                &self.host,
                (400.0, 200.0),
                1.0,
            );
            ui.set_egui(ctx);
            draw(&mut ui)
        };
        let mut output = ctx.end_pass();
        output.textures_delta.clear(); // headless: nothing uploads them
        let texts = output
            .shapes
            .iter()
            .flat_map(|s| texts_of(&s.shape))
            .collect();
        (result, texts)
    }
}

#[cfg(feature = "egui")]
fn texts_of(shape: &egui::Shape) -> Vec<String> {
    match shape {
        egui::Shape::Text(t) => vec![t.galley.text().to_string()],
        egui::Shape::Vec(v) => v.iter().flat_map(texts_of).collect(),
        _ => Vec::new(),
    }
}

/// A continuous parameter from -1 to 1, starting at 0 (0.5 normalized).
pub(crate) fn bipolar(id: &'static str) -> FloatParam {
    FloatParam::new(
        id,
        "Gain",
        0.0,
        FloatRange::Linear {
            min: -1.0,
            max: 1.0,
        },
    )
}

pub(crate) fn at(x: f32, y: f32) -> Input {
    Input {
        pointer: Some(Pos2::new(x, y)),
        ..Default::default()
    }
}

pub(crate) fn press(x: f32, y: f32) -> Input {
    Input {
        pressed: Some(Pos2::new(x, y)),
        primary_down: true,
        ..at(x, y)
    }
}

pub(crate) fn drag_to(x: f32, y: f32) -> Input {
    Input {
        primary_down: true,
        ..at(x, y)
    }
}

pub(crate) fn release(x: f32, y: f32) -> Input {
    Input {
        released: true,
        ..at(x, y)
    }
}

/// Renders one frame of `size` logical pixels, at twice that, on the GPU
/// and saves it as `target/vello-snapshots/<name>.ppm`, for looking at a
/// skin without opening a window. Returns false, saving nothing, without a
/// GPU.
pub(crate) fn snapshot(name: &str, size: (u32, u32), draw: impl FnOnce(&mut Ui<'_>)) -> bool {
    use ichos_wgpu_baseview::wgpu;
    use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions};

    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        return false;
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        return false;
    };
    let mut bench = Bench::new();
    let mut scene = vello::Scene::new();
    let logical = (size.0 as f32, size.1 as f32);
    bench.frame_sized(Input::default(), logical, &mut scene, draw);
    let background = crate::paint::color(bench.memory.theme.palette.background);
    let mut scaled = vello::Scene::new();
    scaled.append(&scene, Some(vello::kurbo::Affine::scale(2.0)));

    let (width, height) = (size.0 * 2, size.1 * 2);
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
    .expect("Vello starts");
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
        .expect("Vello renders");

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
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the GPU finishes");
    let data = buffer.slice(..).get_mapped_range().expect("mapped");
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    for y in 0..height {
        let line = &data[(y * row) as usize..][..(width * 4) as usize];
        for px in line.chunks(4) {
            ppm.extend_from_slice(&px[..3]);
        }
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/vello-snapshots");
    std::fs::create_dir_all(&dir).expect("snapshot folder");
    std::fs::write(dir.join(format!("{name}.ppm")), ppm).expect("snapshot written");
    true
}
