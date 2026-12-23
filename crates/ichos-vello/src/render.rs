//! Renders a [`VelloEditor`](crate::VelloEditor)'s scene into its window.
//!
//! Vello draws into a storage texture, which the surface's formats don't
//! support, so each frame renders to an intermediate texture and blits that
//! to the window. With the `egui` feature, egui runs its pass around the
//! drawing function and is painted over the scene.

use crate::Inner;
use crate::input::InputCollector;
use crate::text::Fonts;
use crate::theme::Theme;
use crate::ui::{Memory, Ui};
use ecolor::Color32;
use emath::Vec2;
use ichos_core::UndoHost;
#[cfg(feature = "accessibility")]
use ichos_wgpu_baseview::baseview::WindowEvent;
use ichos_wgpu_baseview::baseview::{
    DropEffect, Event, EventStatus, MouseCursor, MouseEvent, WindowContext,
};
use ichos_wgpu_baseview::wgpu;
use ichos_wgpu_baseview::{App, Frame, Gpu};
use std::sync::{Arc, Mutex};
use vello::kurbo::Affine;
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

/// egui, drawn over the scene.
#[cfg(feature = "egui")]
struct Overlay {
    ctx: egui::Context,
    translator: ichos_egui_baseview::EventTranslator,
    /// Input gathered for egui's next pass.
    raw: egui::RawInput,
    renderer: Option<egui_wgpu::Renderer>,
    started: std::time::Instant,
    /// The palette egui's look was last matched to.
    palette: Option<crate::theme::Palette>,
}

#[cfg(feature = "egui")]
impl Overlay {
    fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            translator: ichos_egui_baseview::EventTranslator::new(),
            raw: egui::RawInput::default(),
            renderer: None,
            started: std::time::Instant::now(),
            palette: None,
        }
    }

    /// Starts egui's pass for a `logical`-sized frame at `scale`.
    fn begin(&mut self, logical: (f32, f32), scale: f64, host: &Arc<UndoHost>, theme: &Theme) {
        if self.palette.as_ref() != Some(&theme.palette) {
            self.ctx.set_visuals(theme.egui_visuals());
            self.palette = Some(theme.palette.clone());
        }
        let mut raw = self.raw.take();
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(logical.0, logical.1),
        ));
        raw.time = Some(self.started.elapsed().as_secs_f64());
        raw.viewports
            .entry(raw.viewport_id)
            .or_default()
            .native_pixels_per_point = Some(scale as f32);
        ichos_egui::set_gui_host(&self.ctx, host.clone());
        self.ctx.begin_pass(raw);
    }

    /// Whether the pointer is egui's: over an egui area, or dragging in one.
    fn has_pointer(&self) -> bool {
        crate::overlay::egui_has_pointer(&self.ctx)
    }

    /// Ends the pass and paints it over `target`. Returns the cursor egui
    /// wants.
    fn end(&mut self, frame: &mut Frame<'_>, encoder: &mut wgpu::CommandEncoder) -> MouseCursor {
        let mut output = self.ctx.end_pass();
        self.translator.handle_output(&mut output.platform_output);
        if output
            .viewport_output
            .values()
            .any(|v| v.repaint_delay.is_zero())
        {
            frame.request_redraw();
        }
        let cursor = ichos_egui_baseview::cursor_for(output.platform_output.cursor_icon);
        let Some(renderer) = &mut self.renderer else {
            output.textures_delta.clear();
            return cursor;
        };
        let (device, queue) = (&frame.gpu.device, &frame.gpu.queue);
        // drained as they're handled: epaint checks none are dropped unapplied
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in &deltas {
                renderer.update_texture(device, queue, id, delta);
            }
        }
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [frame.size.width, frame.size.height],
            pixels_per_point: output.pixels_per_point,
        };
        let commands = renderer.update_buffers(device, queue, encoder, &primitives, &screen);
        if !commands.is_empty() {
            queue.submit(commands);
        }
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ichos egui overlay"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: frame.target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            renderer.render(&mut pass, &primitives, &screen);
        }
        for id in output.textures_delta.free.drain() {
            renderer.free_texture(&id);
        }
        cursor
    }
}

/// How the panel is fitted to the window.
pub(crate) struct Sizing {
    /// Scale the panel, laid out at this size, to fit the window. `None`
    /// lays it out at the window's size.
    pub(crate) design: Option<(u32, u32)>,
    /// Kept up to date with the window's logical size, if it can change.
    pub(crate) window_size: Option<Arc<Mutex<(u32, u32)>>>,
}

/// Where the panel sits in a window of `window` logical pixels: the size
/// it's laid out at, its zoom, and its top left in the window.
pub(crate) fn fit(design: Option<(u32, u32)>, window: (f32, f32)) -> ((f32, f32), f32, Vec2) {
    match design {
        Some((w, h)) if w > 0 && h > 0 => {
            let (w, h) = (w as f32, h as f32);
            let zoom = (window.0 / w).min(window.1 / h).max(1e-3);
            let offset = Vec2::new(
                ((window.0 - w * zoom) * 0.5).max(0.0),
                ((window.1 - h * zoom) * 0.5).max(0.0),
            );
            ((w, h), zoom, offset)
        }
        _ => (window, 1.0, Vec2::ZERO),
    }
}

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
    /// Physical pixels per panel pixel (the display's scale times the
    /// panel's zoom), as of the last frame, for converting mouse positions.
    scale: f64,
    /// The panel's top left in the window, in panel pixels.
    offset: Vec2,
    sizing: Sizing,
    /// Behind everything; the theme's background when `None`.
    background: Option<Color32>,
    renderer: Option<Renderer>,
    blitter: Option<wgpu::util::TextureBlitter>,
    target: Option<Target>,
    /// What the drawing function fills, in logical pixels.
    user_scene: Scene,
    /// `user_scene` scaled to physical pixels, as rendered.
    scene: Scene,
    #[cfg(feature = "egui")]
    overlay: Overlay,
    #[cfg(feature = "accessibility")]
    access: Access,
}

/// The screen reader's connection to the window.
#[cfg(feature = "accessibility")]
#[derive(Default)]
struct Access {
    adapter: Option<crate::access::platform::Adapter>,
    /// An adapter has been tried for, made or not.
    tried: bool,
    requests: crate::access::platform::Requests,
    latest: crate::access::platform::Latest,
}

#[cfg(feature = "accessibility")]
impl Access {
    /// Attaches to the window's view, the first time it's called: from the
    /// first frame or the first poll, whichever comes first (a window that
    /// starts hidden draws nothing until shown).
    fn attach(&mut self, window: &WindowContext) {
        if self.tried {
            return;
        }
        self.tried = true;
        self.adapter = crate::access::platform::Adapter::new(
            window,
            self.requests.clone(),
            self.latest.clone(),
        );
        log::debug!(
            "screen reader support: {}",
            if self.adapter.is_some() {
                "on"
            } else {
                "unavailable"
            }
        );
    }
}

impl<S> VelloApp<S> {
    pub(crate) fn new(
        inner: Arc<Mutex<Inner<S>>>,
        host: Arc<UndoHost>,
        background: Option<Color32>,
        fonts: &[&'static [u8]],
        theme: Theme,
        sizing: Sizing,
    ) -> Self {
        Self {
            inner,
            host,
            input: InputCollector::default(),
            memory: Memory {
                theme,
                ..Memory::default()
            },
            fonts: Fonts::new(fonts),
            cursor: MouseCursor::Default,
            scale: 1.0,
            offset: Vec2::ZERO,
            sizing,
            background,
            renderer: None,
            blitter: None,
            target: None,
            user_scene: Scene::new(),
            scene: Scene::new(),
            #[cfg(feature = "egui")]
            overlay: Overlay::new(),
            #[cfg(feature = "accessibility")]
            access: Access::default(),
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
        #[cfg(feature = "egui")]
        {
            self.overlay.renderer = Some(egui_wgpu::Renderer::new(
                &gpu.device,
                format,
                egui_wgpu::RendererOptions::default(),
            ));
        }
        Ok(())
    }

    fn render(&mut self, frame: &mut Frame<'_>) {
        let (width, height) = (frame.size.width, frame.size.height);
        let window = (
            (width as f64 / frame.scale) as f32,
            (height as f64 / frame.scale) as f32,
        );
        if let Some(size) = &self.sizing.window_size
            && let Ok(mut size) = size.lock()
        {
            *size = (window.0.round() as u32, window.1.round() as u32);
        }
        // The panel is laid out at `logical` and drawn `zoom` times as big,
        // centred: window = offset + panel * zoom.
        let (logical, zoom, offset) = fit(self.sizing.design, window);
        let scale = frame.scale * zoom as f64;
        self.scale = scale;
        self.offset = offset / zoom;
        #[allow(unused_mut)]
        let mut input = self.input.take();
        // A text field in egui has the keys.
        #[cfg(feature = "egui")]
        if self.overlay.ctx.egui_wants_keyboard_input() {
            input.keys.clear();
        }
        #[cfg(feature = "accessibility")]
        {
            let access = &mut self.access;
            access.attach(frame.window);
            let requests = access
                .requests
                .lock()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();
            for request in requests {
                self.memory.access.request(request);
            }
        }

        // egui gets the pointer while it's over an egui area, unless a
        // Vello widget is mid-drag; the widgets then see no pointer.
        #[cfg(feature = "egui")]
        let egui_has_pointer = {
            self.overlay.begin(
                (window.0 / zoom, window.1 / zoom),
                scale,
                &self.host,
                &self.memory.theme,
            );
            let has = self.overlay.has_pointer() && self.memory.drag.is_none();
            if has {
                input.pointer = None;
                input.pressed = None;
                input.secondary_pressed = None;
                input.double_clicked = false;
                input.scroll = 0.0;
                input.dropped.clear();
            }
            has
        };

        self.user_scene.reset();
        let cursor = {
            let mut ui = Ui::new(
                &mut self.user_scene,
                &input,
                &mut self.memory,
                &mut self.fonts,
                &*self.host,
                logical,
                scale as f32,
            );
            #[cfg(feature = "egui")]
            {
                ui.set_egui(&self.overlay.ctx);
                ui.set_egui_offset(self.offset);
            }
            if let Ok(mut inner) = self.inner.lock() {
                inner.draw(&mut ui);
            }
            ui.cursor()
        };
        #[cfg(feature = "accessibility")]
        {
            // panel pixels to the window's physical pixels
            let s = frame.scale;
            let z = s * zoom as f64;
            let transform = [z, 0.0, 0.0, z, s * offset.x as f64, s * offset.y as f64];
            if let Some(tree) = self.memory.access.tree(transform, logical) {
                if let Ok(mut latest) = self.access.latest.lock() {
                    *latest = Some(tree.clone());
                }
                if let Some(adapter) = &mut self.access.adapter {
                    adapter.update(|| tree);
                }
            }
        }
        self.scene.reset();
        let place = Affine::scale(frame.scale)
            * Affine::translate((offset.x as f64, offset.y as f64))
            * Affine::scale(zoom as f64);
        self.scene.append(&self.user_scene, Some(place));

        let device = &frame.gpu.device;
        let queue = &frame.gpu.queue;
        let background = crate::paint::color(
            self.background
                .unwrap_or(self.memory.theme.palette.background),
        );
        // Make sure the target exists at this size, then borrow it with the rest.
        self.target(device, width, height);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ichos vello frame"),
        });
        if let (Some(renderer), Some(blitter), Some(target)) =
            (&mut self.renderer, &self.blitter, &self.target)
        {
            let params = RenderParams {
                base_color: background,
                width,
                height,
                antialiasing_method: AaConfig::Area,
            };
            match renderer.render_to_texture(device, queue, &self.scene, &target.view, &params) {
                Ok(()) => blitter.copy(device, &mut encoder, &target.view, frame.target),
                Err(e) => log::error!("Vello couldn't render the editor: {e}"),
            }
        }

        #[cfg(feature = "egui")]
        let cursor = {
            let egui_cursor = self.overlay.end(frame, &mut encoder);
            if egui_has_pointer {
                egui_cursor
            } else {
                cursor
            }
        };
        frame.gpu.queue.submit([encoder.finish()]);
        if cursor != self.cursor && frame.window.set_mouse_cursor(cursor).is_ok() {
            self.cursor = cursor;
        }
    }

    fn on_event(&mut self, event: &Event, window: &WindowContext) -> EventStatus {
        #[allow(unused_mut)]
        let mut redraw = self.input.event(event, self.scale, self.offset);
        #[cfg(feature = "egui")]
        {
            let overlay = &mut self.overlay;
            let scale = self.scale;
            redraw |= overlay
                .translator
                .event(event, scale, scale, &mut overlay.raw);
        }
        if redraw {
            window.request_redraw();
        }
        #[cfg(feature = "accessibility")]
        if let (Event::Window(e), Some(adapter)) = (event, &mut self.access.adapter) {
            match e {
                WindowEvent::Focused => adapter.focused(true),
                WindowEvent::Unfocused => adapter.focused(false),
                _ => {}
            }
        }
        match event {
            // Files dragged over the editor can be dropped on it.
            Event::Mouse(
                MouseEvent::DragEntered { .. }
                | MouseEvent::DragMoved { .. }
                | MouseEvent::DragDropped { .. },
            ) => EventStatus::AcceptDrop(DropEffect::Copy),
            // Keep mouse events from the host while over the editor.
            Event::Mouse(_) => EventStatus::Captured,
            // Keys go to egui while it has a text field focused, and on to
            // the DAW otherwise, so its shortcuts keep working.
            #[cfg(feature = "egui")]
            Event::Keyboard(_) if self.overlay.ctx.egui_wants_keyboard_input() => {
                EventStatus::Captured
            }
            // Tab, and the arrows and the rest while a widget has focus.
            Event::Keyboard(key)
                if crate::input::nav_key(key)
                    .is_some_and(|press| self.memory.access.wants_key(press.key)) =>
            {
                EventStatus::Captured
            }
            Event::Keyboard(_)
                if self.memory.capture_keys || ichos_core::GuiHost::is_standalone(&*self.host) =>
            {
                EventStatus::Captured
            }
            _ => EventStatus::Ignored,
        }
    }

    fn poll(&mut self, window: &WindowContext) {
        #[cfg(feature = "accessibility")]
        self.access.attach(window);
        // Parameters can change from outside the editor (host automation,
        // MIDI), so redraw at the poll rate, as the egui editors do.
        window.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::fit;
    use emath::Vec2;

    #[test]
    fn a_free_panel_takes_the_window() {
        assert_eq!(fit(None, (800.0, 500.0)), ((800.0, 500.0), 1.0, Vec2::ZERO));
    }

    #[test]
    fn a_scaling_panel_keeps_its_layout_and_shape() {
        // twice the size: twice the zoom
        assert_eq!(
            fit(Some((600, 300)), (1200.0, 600.0)),
            ((600.0, 300.0), 2.0, Vec2::ZERO)
        );
        // too wide: the height decides, centred across
        assert_eq!(
            fit(Some((600, 300)), (1000.0, 300.0)),
            ((600.0, 300.0), 1.0, Vec2::new(200.0, 0.0))
        );
        // too tall: the width decides, centred down
        assert_eq!(
            fit(Some((600, 300)), (300.0, 400.0)),
            ((600.0, 300.0), 0.5, Vec2::new(0.0, 125.0))
        );
    }
}
