//! Renders a [`VelloEditor`](crate::VelloEditor)'s scene into its window.
//!
//! Vello draws into a storage texture, which the surface's formats don't
//! support, so each frame renders to an intermediate texture and blits that
//! to the window.

use crate::Inner;
use crate::input::InputCollector;
use crate::text::Fonts;
use crate::ui::{Memory, Ui};
use ichos_core::UndoHost;
use ichos_wgpu_baseview::baseview::{Event, EventStatus, MouseCursor, WindowContext};
use ichos_wgpu_baseview::wgpu;
use ichos_wgpu_baseview::{App, Frame, Gpu};
use std::sync::{Arc, Mutex};
use vello::kurbo::Affine;
use vello::peniko::Color;
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

struct Target {
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

pub(crate) struct VelloApp<S> {
    inner: Arc<Mutex<Inner<S>>>,
    /// Edits go through this, and are recorded for undo.
    host: Arc<UndoHost>,
    input: InputCollector,
    memory: Memory,
    fonts: Fonts,
    /// The cursor last set, so it's only changed when a widget asks.
    cursor: MouseCursor,
    /// Physical pixels per logical pixel, as of the last frame, for
    /// converting mouse positions.
    scale: f64,
    background: Color,
    renderer: Option<Renderer>,
    blitter: Option<wgpu::util::TextureBlitter>,
    target: Option<Target>,
    /// What the drawing function fills, in logical pixels.
    user_scene: Scene,
    /// `user_scene` scaled to physical pixels, as rendered.
    scene: Scene,
}

impl<S> VelloApp<S> {
    pub(crate) fn new(
        inner: Arc<Mutex<Inner<S>>>,
        host: Arc<UndoHost>,
        background: Color,
        fonts: &[&'static [u8]],
    ) -> Self {
        Self {
            inner,
            host,
            input: InputCollector::default(),
            memory: Memory::default(),
            fonts: Fonts::new(fonts),
            cursor: MouseCursor::Default,
            scale: 1.0,
            background,
            renderer: None,
            blitter: None,
            target: None,
            user_scene: Scene::new(),
            scene: Scene::new(),
        }
    }

    /// The intermediate texture, recreated when the window's size changes.
    fn target(&mut self, device: &wgpu::Device, width: u32, height: u32) -> &wgpu::TextureView {
        let stale = self
            .target
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height);
        if stale {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ichos vello target"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.target = Some(Target {
                view,
                width,
                height,
            });
        }
        &self.target.as_ref().expect("just created").view
    }
}

impl<S: Send + 'static> App for VelloApp<S> {
    fn init(&mut self, gpu: &Gpu, format: wgpu::TextureFormat) -> Result<(), String> {
        let renderer = Renderer::new(
            &gpu.device,
            RendererOptions {
                antialiasing_support: AaSupport::area_only(),
                ..Default::default()
            },
        )
        .map_err(|e| format!("couldn't start Vello: {e}"))?;
        self.renderer = Some(renderer);
        self.blitter = Some(wgpu::util::TextureBlitter::new(&gpu.device, format));
        Ok(())
    }

    fn render(&mut self, frame: &mut Frame<'_>) {
        let (width, height) = (frame.size.width, frame.size.height);
        self.scale = frame.scale;
        let logical = (width as f64 / frame.scale, height as f64 / frame.scale);
        let input = self.input.take();

        self.user_scene.reset();
        let cursor = {
            let mut ui = Ui::new(
                &mut self.user_scene,
                &input,
                &mut self.memory,
                &mut self.fonts,
                &*self.host,
                logical,
                frame.scale,
            );
            if let Ok(mut inner) = self.inner.lock() {
                inner.draw(&mut ui);
            }
            ui.cursor()
        };
        if cursor != self.cursor && frame.window.set_mouse_cursor(cursor).is_ok() {
            self.cursor = cursor;
        }
        self.scene.reset();
        self.scene
            .append(&self.user_scene, Some(Affine::scale(frame.scale)));

        let device = &frame.gpu.device;
        let queue = &frame.gpu.queue;
        let background = self.background;
        // Make sure the target exists at this size, then borrow it with the rest.
        self.target(device, width, height);
        let (Some(renderer), Some(blitter), Some(target)) =
            (&mut self.renderer, &self.blitter, &self.target)
        else {
            return;
        };
        let params = RenderParams {
            base_color: background,
            width,
            height,
            antialiasing_method: AaConfig::Area,
        };
        if let Err(e) =
            renderer.render_to_texture(device, queue, &self.scene, &target.view, &params)
        {
            log::error!("Vello couldn't render the editor: {e}");
            return;
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ichos vello blit"),
        });
        blitter.copy(device, &mut encoder, &target.view, frame.target);
        queue.submit([encoder.finish()]);
    }

    fn on_event(&mut self, event: &Event, window: &WindowContext) -> EventStatus {
        if self.input.event(event, self.scale) {
            window.request_redraw();
            // Keep mouse events from the host while over the editor; keys
            // go on to the DAW (no widget takes them yet).
            EventStatus::Captured
        } else {
            EventStatus::Ignored
        }
    }

    fn poll(&mut self, window: &WindowContext) {
        // Parameters can change from outside the editor (host automation,
        // MIDI), so redraw at the poll rate, as the egui editors do.
        window.request_redraw();
    }
}
