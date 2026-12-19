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
use crate::screen::{destination, Scaling};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key, NamedKey};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::window::{Window, WindowAttributes, WindowId};

/// the render target of the scene: a framebuffer with a color texture and a depth buffer
struct Target {
    fb: glow::Framebuffer,
    color: glow::Texture,
    depth: glow::Renderbuffer,
    size: (u32, u32),
}

impl Target {
    fn create(gl: &glow::Context, size: (u32, u32)) -> Result<Target, String> {
        let (w, h) = (size.0 as i32, size.1 as i32);
        unsafe {
            let fb = gl.create_framebuffer()?;
            let color = gl.create_texture()?;
            let depth = gl.create_renderbuffer()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(color));
            // the scene is sharp: no filtering, no mipmaps
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(color), 0);
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, w, h);
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fb);
                gl.delete_texture(color);
                gl.delete_renderbuffer(depth);
                return Err(format!("the render target is not complete (status {status:#x})"));
            }
            Ok(Target { fb, color, depth, size })
        }
    }

    fn delete(self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fb);
            gl.delete_texture(self.color);
            gl.delete_renderbuffer(self.depth);
        }
    }
}

struct Live {
    window: Window,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    gl: glow::Context,
    // the scene's render target, when a resolution is set; how it is scaled to the window
    target: Option<Target>,
    scaling: Scaling,
}

/// the scene draws into its render target: the framebuffer and the viewport of the internal size
fn bind_scene(live: &Live) {
    if let Some(t) = &live.target {
        unsafe {
            live.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.fb));
            live.gl.viewport(0, 0, t.size.0 as i32, t.size.1 as i32);
        }
    }
}

/// scales the scene to the window with the chosen filter. the border (fit only) is black
fn present_scene(live: &Live) {
    let Some(t) = &live.target else { return };
    let size = live.window.inner_size();
    let (ww, wh) = (size.width, size.height);
    let (x0, y0, x1, y1) = destination(t.size, (ww, wh), live.scaling);
    let filter = if live.scaling == Scaling::Linear { glow::LINEAR } else { glow::NEAREST };
    unsafe {
        let gl = &live.gl;
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.viewport(0, 0, ww as i32, wh as i32);
        gl.clear_color(0.0, 0.0, 0.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(t.fb));
        gl.blit_framebuffer(0, 0, t.size.0 as i32, t.size.1 as i32, x0, y0, x1, y1, glow::COLOR_BUFFER_BIT, filter);
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
    }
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
    // the mouse buttons: held now, and pressed since the last frame
    mouse: Buttons,
    // keys pressed since the last frame (not auto-repeat)
    keys_pressed: HashSet<String>,
    // cursor position, movement and wheel
    pointer: Pointer,
}

impl App {
    /// called at the start of each frame: the "since the last frame" values start again
    fn begin_frame(&mut self) {
        self.mouse.begin_frame();
        self.pointer.begin_frame();
        self.keys_pressed.clear();
    }
}

/// where the cursor is, how far it moved and how far the wheel turned, as the program sees them.
/// positions are in physical pixels from the top-left corner of the window, like the framebuffer
#[derive(Default)]
pub struct Pointer {
    pos: Option<(f64, f64)>,
    delta: (f64, f64),
    scroll: f64,
}

impl Pointer {
    pub fn moved(&mut self, x: f64, y: f64) {
        if let Some((px, py)) = self.pos {
            self.delta.0 += x - px;
            self.delta.1 += y - py;
        }
        self.pos = Some((x, y));
    }

    /// the cursor left the window: no position until it comes back, and no jump when it does
    pub fn left(&mut self) {
        self.pos = None;
    }

    /// lines turned on the wheel: positive is up (away from the user)
    pub fn scroll_by(&mut self, lines: f64) {
        self.scroll += lines;
    }

    pub fn begin_frame(&mut self) {
        self.delta = (0.0, 0.0);
        self.scroll = 0.0;
    }

    pub fn position(&self) -> Option<(f64, f64)> {
        self.pos
    }

    pub fn delta(&self) -> (f64, f64) {
        self.delta
    }

    pub fn scroll(&self) -> f64 {
        self.scroll
    }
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
        Ok(Live { window, surface, context, gl, target: None, scaling: Scaling::Fit })
    }
}

/// the mouse buttons as the program sees them: which ones are held now, and which were pressed
/// since the last frame. a click that is pressed and released inside one frame still counts as
/// pressed, but not as held
#[derive(Default)]
pub struct Buttons {
    held: HashSet<String>,
    pressed: HashSet<String>,
}

impl Buttons {
    pub fn press(&mut self, name: &str) {
        self.held.insert(name.to_string());
        self.pressed.insert(name.to_string());
    }

    pub fn release(&mut self, name: &str) {
        self.held.remove(name);
    }

    /// called at the start of each frame: "pressed" only lasts until the next frame
    pub fn begin_frame(&mut self) {
        self.pressed.clear();
    }

    /// forgets everything: used when the window loses focus, so a release that happens
    /// outside it cannot leave a button held forever
    pub fn clear(&mut self) {
        self.held.clear();
        self.pressed.clear();
    }

    pub fn held(&self, name: &str) -> bool {
        self.held.contains(name)
    }

    pub fn just_pressed(&self, name: &str) -> bool {
        self.pressed.contains(name)
    }
}

/// the name a program uses for a mouse button
fn button_name(button: MouseButton) -> Option<&'static str> {
    match button {
        MouseButton::Left => Some("left"),
        MouseButton::Right => Some("right"),
        MouseButton::Middle => Some("middle"),
        _ => None,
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
                            if !event.repeat {
                                self.keys_pressed.insert(name.clone());
                            }
                            self.keys.insert(name);
                        }
                        ElementState::Released => {
                            self.keys.remove(&name);
                        }
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(name) = button_name(button) {
                    match state {
                        ElementState::Pressed => self.mouse.press(name),
                        ElementState::Released => self.mouse.release(name),
                    }
                }
            }
            // a key released while the window is in the background would stay held forever
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.keys_pressed.clear();
                self.mouse.clear();
                self.pointer.left();
            }
            WindowEvent::CursorMoved { position, .. } => self.pointer.moved(position.x, position.y),
            WindowEvent::CursorLeft { .. } => self.pointer.left(),
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    // touchpads report pixels: about 40 of them make a line
                    MouseScrollDelta::PixelDelta(p) => p.y / 40.0,
                };
                self.pointer.scroll_by(lines);
            }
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
        let mut app = App { title: title.to_string(), width, height, live: None, error: None, closed: false, keys: HashSet::new(), mouse: Buttons::default(), keys_pressed: HashSet::new(), pointer: Pointer::default() };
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

    /// true only in the frame where the key was pressed (since the last nextFrame)
    pub fn key_pressed(&self, name: &str) -> bool {
        self.app.keys_pressed.contains(name)
    }

    /// the cursor position in physical pixels, top-left origin; None when outside the window
    pub fn mouse_position(&self) -> Option<(f64, f64)> {
        self.app.pointer.position()
    }

    /// how far the cursor moved since the last nextFrame, in pixels
    pub fn mouse_delta(&self) -> (f64, f64) {
        self.app.pointer.delta()
    }

    /// wheel turned since the last nextFrame, in lines: positive is up
    pub fn scroll(&self) -> f64 {
        self.app.pointer.scroll()
    }

    /// true while the mouse button is held down: "left", "right" or "middle"
    pub fn mouse_down(&self, name: &str) -> bool {
        self.app.mouse.held(name)
    }

    /// true only during the frame in which the button was pressed (since the last nextFrame)
    pub fn mouse_pressed(&self, name: &str) -> bool {
        self.app.mouse.just_pressed(name)
    }

    pub fn is_open(&self) -> bool {
        self.app.live.is_some() && !self.app.closed
    }

    /// draws the scene at this internal size and scales it to the window (see `present`).
    /// None goes back to drawing straight into the window
    pub fn set_internal(&mut self, size: Option<(u32, u32)>) -> Result<(), String> {
        let live = self.app.live.as_mut().ok_or("the window is closed")?;
        if let Some(old) = live.target.take() {
            old.delete(&live.gl);
        }
        match size {
            Some(s) => {
                live.target = Some(Target::create(&live.gl, s)?);
                bind_scene(live);
            }
            None => unsafe {
                let window = live.window.inner_size();
                live.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                live.gl.viewport(0, 0, window.width as i32, window.height as i32);
            },
        }
        Ok(())
    }

    /// compiles a shader with the PS1 look applied to its sources. the snap grid is the scene's
    /// internal size, or the window size when there is no scene: set the resolution first
    pub fn create_shader_look(&self, vertex: &str, fragment: &str, look: &crate::look::Look) -> Result<crate::gpu::GpuShader, String> {
        let live = self.app.live.as_ref().ok_or("the window is closed")?;
        let size = match &live.target {
            Some(t) => t.size,
            None => {
                let s = live.window.inner_size();
                (s.width, s.height)
            }
        };
        let (vs, fs) = crate::look::apply(vertex, fragment, look, size)?;
        self.create_shader(&vs, &fs)
    }

    /// how the scene is scaled to the window: fit (default), nearest or linear
    pub fn set_scaling(&mut self, scaling: Scaling) {
        if let Some(live) = self.app.live.as_mut() {
            live.scaling = scaling;
        }
    }

    /// scales the scene into the window's back buffer, without swapping. next_frame does this
    /// and then swaps; a test can call it alone and read the window's pixels
    pub fn present(&self) {
        if let Some(live) = &self.app.live {
            present_scene(live);
        }
    }

    /// presents the frame drawn since the last call, handles the window events, and gives
    /// back the seconds since the previous call
    pub fn next_frame(&mut self) -> f64 {
        // "pressed" refers to the frame that is starting: forget the clicks of the previous one
        self.app.begin_frame();
        self.event_loop.pump_app_events(Some(Duration::ZERO), &mut self.app);
        if let Some(live) = &self.app.live {
            present_scene(live);
            let _ = live.surface.swap_buffers(&live.context);
            // the next frame draws into the scene again
            bind_scene(live);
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

    /// what the driver of the live context reports: (vendor, renderer, version). None once closed
    pub fn info(&self) -> Option<(String, String, String)> {
        let live = self.app.live.as_ref()?;
        unsafe {
            Some((
                live.gl.get_parameter_string(glow::VENDOR),
                live.gl.get_parameter_string(glow::RENDERER),
                live.gl.get_parameter_string(glow::VERSION),
            ))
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

    /// saves the window as a PNG at its size, as it is shown. call it after the draw of the
    /// frame and before nextFrame: it reads what is being drawn right now. the scene, when there
    /// is one, is scaled into the window first, so the file matches the screen
    pub fn screenshot(&self, path: &std::path::Path) -> Result<(), String> {
        let live = self.app.live.as_ref().ok_or("the window is closed")?;
        present_scene(live);
        let size = live.window.inner_size();
        let (w, h) = (size.width, size.height);
        let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        unsafe {
            live.gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            live.gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
        }
        // the frame goes on: the draws after the screenshot still go to the scene
        bind_scene(live);
        // GL counts rows from the bottom; the file starts at the top
        let row = (w as usize) * 4;
        let mut top_first = Vec::with_capacity(pixels.len());
        for y in (0..h as usize).rev() {
            top_first.extend_from_slice(&pixels[y * row..(y + 1) * row]);
        }
        crate::screenshot::write_png(path, w, h, &top_first)
    }

    /// closes the window and drops its context
    pub fn kill(&mut self) {
        self.app.closed = true;
        self.app.live = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{Buttons, Pointer};

    #[test]
    fn first_move_gives_no_delta_but_sets_position() {
        let mut p = Pointer::default();
        p.moved(10.0, 20.0);
        assert_eq!(p.position(), Some((10.0, 20.0)));
        assert_eq!(p.delta(), (0.0, 0.0));
    }

    #[test]
    fn moves_accumulate_until_next_frame() {
        let mut p = Pointer::default();
        p.moved(10.0, 20.0);
        p.moved(15.0, 18.0);
        p.moved(20.0, 30.0);
        assert_eq!(p.delta(), (10.0, 10.0));
        p.begin_frame();
        assert_eq!(p.delta(), (0.0, 0.0));
        assert_eq!(p.position(), Some((20.0, 30.0)), "position survives the frame");
    }

    #[test]
    fn leaving_and_coming_back_does_not_jump() {
        let mut p = Pointer::default();
        p.moved(10.0, 10.0);
        p.left();
        assert_eq!(p.position(), None);
        p.moved(300.0, 200.0);
        assert_eq!(p.delta(), (0.0, 0.0));
    }

    #[test]
    fn scroll_accumulates_and_resets_each_frame() {
        let mut p = Pointer::default();
        p.scroll_by(1.0);
        p.scroll_by(2.5);
        p.scroll_by(-0.5);
        assert_eq!(p.scroll(), 3.0);
        p.begin_frame();
        assert_eq!(p.scroll(), 0.0);
    }

    #[test]
    fn press_is_held_and_pressed_in_the_same_frame() {
        let mut b = Buttons::default();
        b.press("left");
        assert!(b.held("left"));
        assert!(b.just_pressed("left"));
        assert!(!b.held("right"));
    }

    #[test]
    fn next_frame_keeps_held_but_forgets_pressed() {
        let mut b = Buttons::default();
        b.press("left");
        b.begin_frame();
        assert!(b.held("left"), "still held");
        assert!(!b.just_pressed("left"), "the press belonged to the last frame");
    }

    #[test]
    fn click_inside_one_frame_is_pressed_but_not_held() {
        let mut b = Buttons::default();
        b.press("left");
        b.release("left");
        assert!(b.just_pressed("left"));
        assert!(!b.held("left"));
    }

    #[test]
    fn release_ends_the_hold() {
        let mut b = Buttons::default();
        b.press("right");
        b.begin_frame();
        b.release("right");
        assert!(!b.held("right"));
    }

    #[test]
    fn clear_forgets_everything() {
        let mut b = Buttons::default();
        b.press("middle");
        b.clear();
        assert!(!b.held("middle"));
        assert!(!b.just_pressed("middle"));
    }
}
