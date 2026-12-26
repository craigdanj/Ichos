//! wgpu surfaces in [baseview] windows, for GPU-drawn Ichos plugin editors.
//!
//! A [`WgpuWindow`] opens a baseview window, standalone or inside a host's
//! window, gives it a wgpu surface (Metal on macOS, DX12 or Vulkan on
//! Windows, Vulkan on Linux) and calls an [`App`] to draw each frame. It
//! knows nothing about what is drawn: `ichos-vello` renders Vello scenes
//! through it.
//!
//! It is the wgpu counterpart of `ichos-egui-baseview`, which stays the
//! OpenGL path for egui editors.

mod icon;
mod reentrant;

pub use icon::WindowIcon;

use reentrant::Reentrant;

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

/// How soon to try again when the window has no frame to draw into.
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

use baseview::dpi::{LogicalSize, PhysicalSize, Size};
use baseview::{
    Event, EventStatus, HandlerError, ParentWindowHandle, TimerHandle, Window, WindowContext,
    WindowHandler, WindowSettings, WindowSize,
};
use raw_window_handle::HasWindowHandle;

pub use baseview;
pub use wgpu;

/// The GPU objects a window draws with.
#[derive(Debug)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// One frame to draw, handed to [`App::render`].
pub struct Frame<'a> {
    /// The device and queue to draw with.
    pub gpu: &'a Gpu,
    /// The window's surface texture for this frame. Draw into it, submit,
    /// and return: the window presents it afterwards.
    pub target: &'a wgpu::TextureView,
    /// The format of [`target`](Self::target). Never an sRGB format: like
    /// egui and Vello, apps write colours already in sRGB.
    pub format: wgpu::TextureFormat,
    /// The size of [`target`](Self::target) in physical pixels.
    pub size: PhysicalSize<u32>,
    /// Physical pixels per logical pixel (2.0 on a Retina display).
    pub scale: f64,
    /// The baseview window.
    pub window: &'a WindowContext,
    redraw: &'a Cell<bool>,
}

impl std::fmt::Debug for Frame<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("format", &self.format)
            .field("size", &self.size)
            .field("scale", &self.scale)
            .finish_non_exhaustive()
    }
}

impl Frame<'_> {
    /// Asks for another frame straight away (for animation), within the
    /// window's [maximum frame rate](WgpuWindowSettings::max_frame_rate).
    pub fn request_redraw(&self) {
        self.redraw.set(true);
    }
}

/// What a [`WgpuWindow`] runs: drawing and input.
pub trait App: Send + 'static {
    /// Called once the GPU is ready, before the first frame. `format` is the
    /// surface's texture format.
    fn init(&mut self, gpu: &Gpu, format: wgpu::TextureFormat) -> Result<(), String> {
        let _ = (gpu, format);
        Ok(())
    }

    /// Draws one frame into [`Frame::target`].
    fn render(&mut self, frame: &mut Frame<'_>);

    /// Handles a mouse, keyboard or window event. Return
    /// [`EventStatus::Captured`] if it was used, so the host doesn't also act
    /// on it (a key the editor ignores should reach the DAW).
    fn on_event(&mut self, event: &Event, window: &WindowContext) -> EventStatus {
        let _ = (event, window);
        EventStatus::Ignored
    }

    /// Called at the [poll interval](WgpuWindowSettings::poll_interval), to
    /// check for outside changes (host automation, meters). Call
    /// [`WindowContext::request_redraw`] if the window needs drawing again.
    fn poll(&mut self, window: &WindowContext) {
        let _ = window;
    }
}

/// How to open a [`WgpuWindow`].
#[derive(Debug, Clone)]
pub struct WgpuWindowSettings {
    pub title: String,
    /// Initial size in logical pixels.
    pub size: (u32, u32),
    /// Smallest size in logical pixels, for a resizable window.
    pub min_size: Option<(u32, u32)>,
    pub resizable: bool,
    /// The app's icon. Ignored inside a host's window: that's the host's app.
    pub icon: Option<WindowIcon>,
    /// The host window to open inside, for a plugin editor. `None` opens a
    /// top-level window.
    pub parent: Option<ParentWindowHandle>,
    /// The scale the host suggests, used where baseview can't ask the
    /// system (older Windows, X11 without `Xft.dpi`).
    pub fallback_scale_factor: Option<f64>,
    /// The most frames a second drawn for [`Frame::request_redraw`].
    pub max_frame_rate: f64,
    /// How often [`App::poll`] runs.
    pub poll_interval: Duration,
    /// Wait for the display's refresh before presenting. Off by default:
    /// the window already draws in step with the display, and waiting can
    /// block the host's main thread (on macOS, for up to a second while the
    /// window is hidden).
    pub vsync: bool,
}

impl Default for WgpuWindowSettings {
    fn default() -> Self {
        Self {
            title: String::from("Ichos editor"),
            size: (400, 300),
            min_size: None,
            resizable: false,
            icon: None,
            parent: None,
            fallback_scale_factor: None,
            max_frame_rate: 60.0,
            poll_interval: Duration::from_secs_f64(1.0 / 30.0),
            vsync: false,
        }
    }
}

impl WgpuWindowSettings {
    /// Opens inside `parent`, a host's window.
    pub fn with_parent<'a, P: HasWindowHandle + 'a>(mut self, parent: &'a P) -> Self {
        self.parent = Some(ParentWindowHandle::from_window(parent));
        self
    }
}

/// Why the GPU couldn't be set up.
fn gpu_error(what: &str, err: impl std::fmt::Display) -> HandlerError {
    let message = format!("{what}: {err}");
    log::error!("{message}");
    HandlerError::from_boxed(Box::new(std::io::Error::other(message)))
}

/// Whether an editor may draw with `adapter`: anything but Windows' software
/// renderer ("Microsoft Basic Render Driver"). wgpu offers that one where
/// there's no graphics driver, but it crashes running Vello, and an editor
/// would take the DAW with it. [`WgpuWindow`] refuses to open on it.
pub fn is_usable(adapter: &wgpu::Adapter) -> bool {
    usable(adapter.get_info().device_type, cfg!(windows))
}

fn usable(kind: wgpu::DeviceType, windows: bool) -> bool {
    !(windows && kind == wgpu::DeviceType::Cpu)
}

/// Whether wgpu finds a [usable](is_usable) GPU adapter on this machine,
/// checked once and remembered. `false` means a [`WgpuWindow`] would fail to open, so an
/// editor should use something else. (An adapter can still fail to draw to
/// a particular window: opening the window reports that.)
pub fn gpu_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let instance = wgpu::Instance::default();
        match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        {
            Ok(adapter) if !is_usable(&adapter) => {
                log::warn!(
                    "no graphics driver: only {:?}, which can't draw editors",
                    adapter.get_info().name
                );
                false
            }
            Ok(adapter) => {
                log::debug!("GPU for editors: {:?}", adapter.get_info().name);
                true
            }
            Err(e) => {
                log::warn!("no GPU adapter for wgpu editors: {e}");
                false
            }
        }
    })
}

/// A baseview window drawn with wgpu by an [`App`].
#[derive(Debug)]
pub struct WgpuWindow;

impl WgpuWindow {
    /// Creates the window without showing it: call [`Window::show`], or
    /// [`Window::run_until_closed`] for a standalone app. Dropping the
    /// returned [`Window`] closes it.
    pub fn create<A: App>(
        mut settings: WgpuWindowSettings,
        app: A,
    ) -> Result<Window, baseview::Error> {
        let logical = |(w, h): (u32, u32)| Size::Logical(LogicalSize::new(w as f64, h as f64));
        let mut options = WindowSettings::new()
            .with_title(settings.title.clone())
            .with_size(logical(settings.size))
            .with_min_size::<Size>(settings.min_size.map(logical))
            .with_resizable(settings.resizable)
            .with_fallback_scale_factor(settings.fallback_scale_factor);
        options.parent = settings.parent.take();
        if options.parent.is_some() {
            settings.icon = None;
        }
        Window::create(options, move |window| Handler::new(window, settings, app))
    }

    /// Opens a top-level window and blocks until it closes.
    pub fn run<A: App>(settings: WgpuWindowSettings, app: A) -> Result<(), baseview::Error> {
        Self::create(settings, app)?.run_until_closed()
    }
}

struct Surface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

struct Handler<A: App> {
    app: Reentrant<A>,
    gpu: Gpu,
    surface: RefCell<Surface>,
    window: WindowContext,
    poll_timer: TimerHandle,
    min_frame_interval: Duration,
    /// When a capped redraw is due, so only one is pending at a time.
    next_wake: Cell<Option<Instant>>,
    /// Set with the first frame, once the window is the app's own.
    icon: Cell<Option<WindowIcon>>,
    /// A frame or resize came while drawing: draw again afterwards.
    missed_frame: Cell<bool>,
}

impl<A: App> Handler<A> {
    fn new(
        window: WindowContext,
        settings: WgpuWindowSettings,
        mut app: A,
    ) -> Result<Self, HandlerError> {
        let instance = wgpu::Instance::default();
        // A platform handle is 'static and Send, so the surface can be too.
        let surface = instance
            .create_surface(window.platform_handle())
            .map_err(|e| gpu_error("couldn't create a wgpu surface", e))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| gpu_error("no GPU adapter can draw to this window", e))?;
        if !is_usable(&adapter) {
            let name = adapter.get_info().name;
            return Err(gpu_error("no graphics driver to draw with, only", name));
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("ichos editor"),
            ..Default::default()
        }))
        .map_err(|e| gpu_error("couldn't open the GPU device", e))?;
        log::debug!("editor GPU: {:?}", adapter.get_info());

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| gpu_error("the surface has no formats", "empty list"))?;
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes[0]
        };
        let size = window.size().physical;
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| gpu_error("the GPU can't draw to this window", "unsupported surface"))?;
        config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        config.format = format;
        config.present_mode = if settings.vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        config.desired_maximum_frame_latency = 2;
        config.alpha_mode = alpha_mode;
        config.view_formats = vec![];
        surface.configure(&device, &config);

        let gpu = Gpu {
            instance,
            adapter,
            device,
            queue,
        };
        app.init(&gpu, format)
            .map_err(|e| gpu_error("the editor couldn't start", e))?;

        let poll_timer = window.create_timer(settings.poll_interval)?;
        let min_frame_interval = if settings.max_frame_rate > 0.0 {
            Duration::from_secs_f64(1.0 / settings.max_frame_rate)
        } else {
            Duration::ZERO
        };

        Ok(Self {
            app: Reentrant::new(app),
            gpu,
            surface: RefCell::new(Surface { surface, config }),
            window,
            poll_timer,
            min_frame_interval,
            next_wake: Cell::new(None),
            icon: Cell::new(settings.icon),
            missed_frame: Cell::new(false),
        })
    }

    /// Runs `f` on the app, then hands it the events that arrived meanwhile.
    /// `None` if the app is already running, further up the stack.
    fn with_app<R>(&self, f: impl FnOnce(&mut A) -> R) -> Option<R> {
        self.app.run(f, |app, event| {
            app.on_event(event, &self.window);
        })
    }

    /// Reconfigures the surface if the window's physical size changed.
    fn fit_surface(&self, surface: &mut Surface, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        if surface.config.width != size.width || surface.config.height != size.height {
            surface.config.width = size.width;
            surface.config.height = size.height;
            surface.surface.configure(&self.gpu.device, &surface.config);
        }
    }

    /// Asks for a frame after a skipped one, once per retry interval.
    fn retry_later(&self) {
        if !self.next_wake.get().is_some_and(|due| due > Instant::now()) {
            self.next_wake.set(Some(Instant::now() + RETRY_INTERVAL));
            self.window.request_redraw_after(RETRY_INTERVAL);
        }
    }

    /// Asks for the next frame, no sooner than the frame-rate cap allows.
    fn schedule_redraw(&self, frame_start: Instant) {
        let wait = self
            .min_frame_interval
            .saturating_sub(frame_start.elapsed());
        if wait.is_zero() {
            self.window.request_redraw();
        } else if !self.next_wake.get().is_some_and(|due| due > Instant::now()) {
            self.next_wake.set(Some(Instant::now() + wait));
            self.window.request_redraw_after(wait);
        }
    }
}

impl<A: App> WindowHandler for Handler<A> {
    fn draw(&self) -> Result<(), HandlerError> {
        if let Some(icon) = self.icon.take() {
            icon.apply(&self.window);
        }
        let frame_start = Instant::now();
        let size = self.window.size();
        log::trace!("draw at {:?}, scale {}", size.physical, size.scale_factor);
        if size.physical.width == 0 || size.physical.height == 0 {
            return Ok(());
        }
        // A dialog opened by the app can run the event loop from inside its
        // frame: that frame is still being drawn, so this one has to wait.
        let surface = self.surface.try_borrow_mut();
        let (Ok(mut surface), false) = (surface, self.app.is_busy()) else {
            self.missed_frame.set(true);
            return Ok(());
        };
        self.fit_surface(&mut surface, size.physical);

        let texture = match surface.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                surface.surface.configure(&self.gpu.device, &surface.config);
                self.window.request_redraw();
                return Ok(());
            }
            // Hidden or busy (a window that isn't on screen yet is too):
            // try again shortly, or it would stay blank until an event.
            status @ (wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded) => {
                log::trace!("no frame to draw into ({status:?}): the window is hidden or busy");
                self.retry_later();
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(gpu_error(
                    "couldn't get a frame to draw",
                    "validation error",
                ));
            }
        };
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let redraw = Cell::new(false);
        let mut frame = Frame {
            gpu: &self.gpu,
            target: &view,
            format: surface.config.format,
            size: size.physical,
            scale: size.scale_factor,
            window: &self.window,
            redraw: &redraw,
        };
        self.with_app(|app| app.render(&mut frame));
        self.gpu.queue.present(texture);

        if self.missed_frame.take() {
            self.window.request_redraw();
        } else if redraw.get() {
            self.schedule_redraw(frame_start);
        }
        Ok(())
    }

    fn resized(&self, new_size: WindowSize) -> Result<(), HandlerError> {
        // Mid-frame, the next frame fits the surface instead.
        match self.surface.try_borrow_mut() {
            Ok(mut surface) => self.fit_surface(&mut surface, new_size.physical),
            Err(_) => self.missed_frame.set(true),
        }
        self.window.request_redraw();
        Ok(())
    }

    fn on_event(&self, event: Event) -> EventStatus {
        // Embedded windows don't always take keyboard focus on a click.
        if matches!(
            event,
            Event::Mouse(baseview::MouseEvent::ButtonPressed { .. })
        ) && !self.window.has_focus()
        {
            let _ = self.window.focus();
        }
        match self.with_app(|app| app.on_event(&event, &self.window)) {
            Some(status) => status,
            // The app gets it as soon as it's free, so the host shouldn't.
            None => {
                self.app.defer(event);
                EventStatus::Captured
            }
        }
    }

    fn poll(&self) {}

    fn on_timer(&self, timer: &TimerHandle) {
        if *timer == self.poll_timer {
            // Busy: the next tick will do.
            self.with_app(|app| app.poll(&self.window));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_software_renderer_is_turned_down() {
        use wgpu::DeviceType::*;
        assert!(!usable(Cpu, true));
        assert!(usable(Cpu, false), "only Windows' is known to crash");
        for gpu in [IntegratedGpu, DiscreteGpu, VirtualGpu, Other] {
            assert!(usable(gpu, true));
        }
    }
}
