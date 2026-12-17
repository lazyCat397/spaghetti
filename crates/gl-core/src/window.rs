//! A window with an OpenGL 3.3 core context (winit for the window, glutin for the context).
//! Frames are driven by the caller: `next_frame` presents what was drawn since the last call.

use std::collections::HashSet;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow as _};
use raw_window_handle::HasWindowHandle;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::{Key, NamedKey};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::window::{Window, WindowAttributes, WindowId};

struct Live {
    window: Window,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    gl: glow::Context,
}

struct App {
    title: String,
    width: u32,
    height: u32,
    live: Option<Live>,
    error: Option<String>,
    closed: bool,
    // names of the keys held down now (see key_name)
    keys: HashSet<String>,
}

impl App {
    fn create(&self, event_loop: &ActiveEventLoop) -> Result<Live, String> {
        let attributes = WindowAttributes::default()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(self.width, self.height));
        let template = ConfigTemplateBuilder::new().with_alpha_size(8).with_depth_size(24);
        let (window, gl_config) = DisplayBuilder::new()
            .with_window_attributes(Some(attributes))
            .build(event_loop, template, |configs| {
                configs.reduce(|best, c| if c.num_samples() < best.num_samples() { c } else { best }).expect("no GL config")
            })
            .map_err(|e| format!("could not create the window: {e}"))?;
        let window = window.ok_or("the window was not created")?;

        let display = gl_config.display();
        let handle = window
            .window_handle()
            .map_err(|e| format!("no window handle: {e}"))?
            .as_raw();
        let context_attributes = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(handle));
        let not_current = unsafe { display.create_context(&gl_config, &context_attributes) }
            .map_err(|e| format!("could not create the OpenGL 3.3 context: {e}"))?;

        let surface_attributes = window
            .build_surface_attributes(Default::default())
            .map_err(|e| format!("no surface attributes: {e}"))?;
        let surface = unsafe { display.create_window_surface(&gl_config, &surface_attributes) }
            .map_err(|e| format!("could not create the surface: {e}"))?;
        let context = not_current
            .make_current(&surface)
            .map_err(|e| format!("could not make the context current: {e}"))?;
        let gl = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        // hidden faces are removed by depth: the nearest fragment wins, whatever the draw order
        unsafe { gl.enable(glow::DEPTH_TEST) };
        Ok(Live { window, surface, context, gl })
    }
}

/// the name a program uses for a key: letters in lowercase, and words for the special keys
fn key_name(key: &Key) -> Option<String> {
    let name = match key {
        Key::Character(c) => return Some(c.to_lowercase()),
        Key::Named(NamedKey::ArrowLeft) => "left",
        Key::Named(NamedKey::ArrowRight) => "right",
        Key::Named(NamedKey::ArrowUp) => "up",
        Key::Named(NamedKey::ArrowDown) => "down",
        Key::Named(NamedKey::Space) => "space",
        Key::Named(NamedKey::Escape) => "escape",
        Key::Named(NamedKey::Enter) => "enter",
        Key::Named(NamedKey::Tab) => "tab",
        Key::Named(NamedKey::Shift) => "shift",
        _ => return None,
    };
    Some(name.to_string())
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.live.is_some() || self.error.is_some() {
            return;
        }
        match self.create(event_loop) {
            Ok(live) => self.live = Some(live),
            Err(e) => self.error = Some(e),
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.closed = true,
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(name) = key_name(&event.logical_key) {
                    match event.state {
                        ElementState::Pressed => {
                            self.keys.insert(name);
                        }
                        ElementState::Released => {
                            self.keys.remove(&name);
                        }
                    }
                }
            }
            // a key released while the window is in the background would stay held forever
            WindowEvent::Focused(false) => self.keys.clear(),
            WindowEvent::Resized(size) => {
                if let Some(live) = &self.live {
                    if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                        live.surface.resize(&live.context, w, h);
                    }
                }
            }
            _ => {}
        }
    }
}

pub struct GlWindow {
    event_loop: EventLoop<()>,
    app: App,
    last_frame: Instant,
}

impl GlWindow {
    /// opens a window and makes its OpenGL 3.3 core context current
    pub fn open(title: &str, width: u32, height: u32) -> Result<GlWindow, String> {
        let mut builder = EventLoop::builder();
        // the VM runs on the main thread, but tests and embedders may not: allow any thread
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_any_thread(true);
        }
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            builder.with_any_thread(true);
        }
        let mut event_loop = builder
            .build()
            .map_err(|e| format!("could not start the event loop: {e}"))?;
        let mut app = App { title: title.to_string(), width, height, live: None, error: None, closed: false, keys: HashSet::new() };
        // the window is created in `resumed`, which the event loop calls on its first turns
        for _ in 0..200 {
            event_loop.pump_app_events(Some(Duration::from_millis(10)), &mut app);
            if app.live.is_some() || app.error.is_some() {
                break;
            }
        }
        if let Some(e) = app.error.take() {
            return Err(e);
        }
        if app.live.is_none() {
            return Err("the window did not open in time".to_string());
        }
        Ok(GlWindow { event_loop, app, last_frame: Instant::now() })
    }

    /// the OpenGL objects of the window, for the GPU calls. None once it is closed
    pub(crate) fn gl(&self) -> Option<&glow::Context> {
        self.app.live.as_ref().map(|l| &l.gl)
    }

    /// true while the key is held down. names: letters, left, right, up, down, space, escape,
    /// enter, tab, shift
    pub fn key_down(&self, name: &str) -> bool {
        self.app.keys.contains(name)
    }

    pub fn is_open(&self) -> bool {
        self.app.live.is_some() && !self.app.closed
    }

    /// presents the frame drawn since the last call, handles the window events, and gives
    /// back the seconds since the previous call
    pub fn next_frame(&mut self) -> f64 {
        self.event_loop.pump_app_events(Some(Duration::ZERO), &mut self.app);
        if let Some(live) = &self.app.live {
            let _ = live.surface.swap_buffers(&live.context);
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f64();
        self.last_frame = now;
        dt
    }

    pub fn clear(&self, r: f32, g: f32, b: f32, a: f32) {
        if let Some(live) = &self.app.live {
            unsafe {
                live.gl.clear_color(r, g, b, a);
                live.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            }
        }
    }

    /// the color of one pixel of the back buffer, from the bottom-left corner. for tests
    pub fn read_pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        let live = self.app.live.as_ref()?;
        let mut out = [0u8; 4];
        unsafe {
            live.gl.read_pixels(x, y, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut out)));
        }
        Some(out)
    }

    /// closes the window and drops its context
    pub fn kill(&mut self) {
        self.app.closed = true;
        self.app.live = None;
    }
}
