//! `attach #gl`: OpenGL windows (M0) and the first draw path (M1): `MeshData` -> `Mesh`,
//! `Shader`, and `window.draw(shader, mesh, uniforms)`. The program holds small `{ id }`
//! structs; the real objects live in registries here, keyed by handles from gl-core.

use std::cell::RefCell;
use std::collections::HashSet;

use gl_core::{check_attributes, cube, sphere, Filter, GlWindow, Handle, Owned, Registry, Resource, UniformValue};

use crate::mat4lib;
use crate::ui::resolve_path;
use crate::{CallCtx, Kind, LibError, LibValue, NativeFn, NativeModule, NativeObject};

pub static MODULE: NativeModule = NativeModule {
    kind: Kind::Attach,
    name: "gl",
    doc: "OpenGL: windows with a GL 3.3 core context, meshes, shaders and mat4 (attach #gl)",
    structs: &[
        // the ids are private: a program cannot make a handle by hand (same rule as ui's Window)
        "struct Window {\n    id: int\n}\n",
        "struct Mesh {\n    id: int\n}\n",
        "struct Shader {\n    id: int\n}\n",
        // the data of a mesh is public: the program builds it, like PsResult is read
        "struct MeshData {\n    public vertices: array<float>,\n    public indices: array<int>\n}\n",
        "struct Texture {\n    id: int\n}\n",
        // the PS1 look. every field has a default (the PS1 look), so Look { colorBits: 4 } is valid
        "struct Look {\n    public snap: bool = true,\n    public affine: bool = true,\n    public colorBits: int = 5,\n    public grid: int = 0\n}\n",
        // what the driver reports, read from the live context (w.info())
        "struct GlInfo {\n    public vendor: string,\n    public renderer: string,\n    public version: string\n}\n",
    ],
    objects: &[
        NativeObject {
            name: "Window",
            fields: &[],
            methods: &[
                ("open", "isOpen"),
                ("nextFrame", "nextFrame"),
                ("clear", "clear"),
                ("resolution", "resolution"),
                ("scaling", "scaling"),
                ("programLook", "programLook"),
                ("screenshot", "screenshot"),
                ("pixel", "pixel"),
                ("kill", "kill"),
                ("mesh", "mesh"),
                ("program", "program"),
                ("draw", "draw"),
                ("keyDown", "keyDown"),
                ("mouseDown", "mouseDown"),
                ("mousePressed", "mousePressed"),
                ("keyPressed", "keyPressed"),
                ("mouseX", "mouseX"),
                ("mouseY", "mouseY"),
                ("mouseDX", "mouseDX"),
                ("mouseDY", "mouseDY"),
                ("scroll", "scroll"),
                ("info", "info"),
                ("texture", "texture"),
                ("textureSmooth", "textureSmooth"),
            ],
        },
        NativeObject { name: "Mesh", fields: &[], methods: &[("kill", "killMesh"), ("update", "updateMesh")] },
        NativeObject { name: "Shader", fields: &[], methods: &[("kill", "killShader")] },
        NativeObject { name: "Texture", fields: &[], methods: &[("kill", "killTexture")] },
    ],
    functions: &[
        NativeFn { name: "window", sig: "(width: int, height: int, title: string) -> Window", doc: "opens a window with an OpenGL 3.3 core context", call: window },
        NativeFn { name: "isOpen", sig: "(w: Window) -> bool", doc: "false once the window is closed or killed", call: is_open },
        NativeFn { name: "nextFrame", sig: "(w: Window) -> float", doc: "presents the frame drawn since the last call; gives the seconds since then", call: next_frame },
        NativeFn { name: "resolution", sig: "(w: Window, width: int, height: int) -> void", doc: "draws the scene at this size and scales it to the window; 0, 0 turns it off", call: resolution },
        NativeFn { name: "scaling", sig: "(w: Window, mode: string) -> void", doc: "how the scene is scaled to the window: 'fit' (default, whole multiples), 'nearest' or 'linear'", call: scaling },
        NativeFn { name: "programLook", sig: "(w: Window, vertex: string, fragment: string, look: Look) -> Shader", doc: "like program, with a look (gl.lookPsx() or gl.lookClean()) applied to the sources", call: program_look },
        NativeFn { name: "screenshot", sig: "(w: Window, path: string) -> void", doc: "saves the window as a PNG at its size, as it is shown. call it after draw and before nextFrame. the path is relative to the .spg file", call: screenshot },
        NativeFn { name: "clear", sig: "(w: Window, r: float, g: float, b: float, a: float) -> void", doc: "clears the frame with a color (0.0 to 1.0, alpha included)", call: clear },
        NativeFn { name: "pixel", sig: "(w: Window, x: int, y: int) -> int", doc: "the color of a pixel as 0xRRGGBBAA (for tests)", call: pixel },
        NativeFn { name: "keyDown", sig: "(w: Window, key: string) -> bool", doc: "true while the key is held: letters (lowercase), left, right, up, down, space, escape, enter, tab, shift", call: key_down },
        NativeFn { name: "kill", sig: "(w: Window) -> void", doc: "closes the window and frees its meshes and shaders", call: kill },
        NativeFn { name: "mesh", sig: "(w: Window, data: MeshData) -> Mesh", doc: "uploads a mesh: 11 floats per vertex (position 3, normal 3, uv 2, color 3), 3 indices per triangle", call: mesh },
        NativeFn { name: "program", sig: "(w: Window, vertSrc: string, fragSrc: string) -> Shader", doc: "compiles and links a shader. attributes: position, color (vec3)", call: program },
        NativeFn { name: "draw", sig: "(w: Window, shader: Shader, mesh: Mesh, uniforms: any) -> void", doc: "draws a mesh with a shader; the uniforms struct must match the shader", call: draw },
        NativeFn { name: "killMesh", sig: "(m: Mesh) -> void", doc: "frees a mesh now. killing it twice is an error", call: kill_mesh },
        NativeFn { name: "updateMesh", sig: "(m: Mesh, data: MeshData) -> void", doc: "replaces the geometry; the buffers are kept when the new data fits", call: update_mesh },
        NativeFn { name: "killShader", sig: "(s: Shader) -> void", doc: "frees a shader now. killing it twice is an error", call: kill_shader },
        NativeFn { name: "mouseDown", sig: "(w: Window, button: string) -> bool", doc: "true while the mouse button is held: left, right or middle", call: mouse_down },
        NativeFn { name: "mousePressed", sig: "(w: Window, button: string) -> bool", doc: "true only in the frame where the button was pressed (since the last nextFrame)", call: mouse_pressed },
        NativeFn { name: "keyPressed", sig: "(w: Window, key: string) -> bool", doc: "true only in the frame where the key was pressed (since the last nextFrame)", call: key_pressed },
        NativeFn { name: "mouseX", sig: "(w: Window) -> int", doc: "cursor x in physical pixels from the left; -1 when outside the window", call: mouse_x },
        NativeFn { name: "mouseY", sig: "(w: Window) -> int", doc: "cursor y in physical pixels from the top; -1 when outside the window", call: mouse_y },
        NativeFn { name: "mouseDX", sig: "(w: Window) -> float", doc: "cursor movement in x since the last nextFrame, in pixels", call: mouse_dx },
        NativeFn { name: "mouseDY", sig: "(w: Window) -> float", doc: "cursor movement in y since the last nextFrame, in pixels", call: mouse_dy },
        NativeFn { name: "scroll", sig: "(w: Window) -> float", doc: "wheel turned since the last nextFrame, in lines: positive is up", call: scroll },
        NativeFn { name: "texture", sig: "(w: Window, path: string) -> Texture", doc: "loads a PNG (path relative to the .spg file) as an RGBA texture, sharp pixels (nearest)", call: texture },
        NativeFn { name: "textureSmooth", sig: "(w: Window, path: string) -> Texture", doc: "like texture, but blends neighbouring pixels (linear)", call: texture_smooth },
        NativeFn { name: "killTexture", sig: "(t: Texture) -> void", doc: "frees a texture now. killing it twice is an error", call: kill_texture },
        NativeFn { name: "lookPsx", sig: "() -> Look", doc: "the PS1 look: snap, affine texturing, 5 bits per channel", call: look_psx },
        NativeFn { name: "lookClean", sig: "() -> Look", doc: "no look: the shaders go through unchanged", call: look_clean },
        NativeFn { name: "info", sig: "(w: Window) -> GlInfo", doc: "what the driver reports: vendor, renderer and GL version", call: info },
        NativeFn { name: "sphereData", sig: "(radius: float, slices: int, stacks: int) -> MeshData", doc: "a sphere centred on the origin, with normals and uv: slices around, stacks from pole to pole (slices >= 3, stacks >= 2)", call: sphere_data },
        NativeFn { name: "cubeData", sig: "() -> MeshData", doc: "a unit cube (-1 to 1): 24 vertices, one color per face, 36 indices", call: cube_data },
    ],
};

thread_local! {
    static WINDOWS: RefCell<Registry<GlWindow>> = RefCell::new(Registry::new());
    // meshes and shaders; each one is owned by the window it was made in
    static RESOURCES: RefCell<Registry<Owned<Resource>>> = RefCell::new(Registry::new());
    // pairs (shader, mesh) already checked: the check runs on the first draw only
    static CHECKED: RefCell<HashSet<(Handle, Handle)>> = RefCell::new(HashSet::new());
}

// the program sees one int: generation in the high 32 bits, index in the low 32 bits
fn encode(h: Handle) -> i64 {
    ((h.generation as i64) << 32) | (h.index as i64 & 0xFFFF_FFFF)
}

fn decode(id: i64) -> Handle {
    Handle { index: (id & 0xFFFF_FFFF) as u32, generation: ((id >> 32) & 0xFFFF_FFFF) as u32 }
}

// the `id` field of a struct of the given type, as a handle
fn handle_of(v: &LibValue, type_name: &str, f: &'static str) -> Result<Handle, LibError> {
    match v {
        LibValue::Struct { name, fields } if name == type_name => fields
            .iter()
            .find_map(|(n, x)| match x {
                LibValue::Int(id) if n == "id" => Some(decode(*id)),
                _ => None,
            })
            .ok_or_else(|| LibError::new(f, format!("the {type_name} has no id"))),
        LibValue::Struct { name, .. } => Err(LibError::new(f, format!("expected a {type_name}, got a {name}"))),
        _ => Err(LibError::new(f, format!("expected a {type_name}"))),
    }
}

fn with_window<R>(args: &[LibValue], f: &'static str, op: impl FnOnce(&mut GlWindow) -> R) -> Result<R, LibError> {
    let h = handle_of(&args[0], "Window", f)?;
    WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        match w.get_mut(h) {
            Ok(win) => Ok(op(win)),
            Err(_) => Err(LibError::new(f, "the window is closed or was killed")),
        }
    })
}

fn float_arg(v: &LibValue, f: &'static str) -> Result<f32, LibError> {
    match v {
        LibValue::Float(x) => Ok(*x as f32),
        LibValue::Int(x) => Ok(*x as f32),
        _ => Err(LibError::new(f, "expected a float")),
    }
}

fn number(v: &LibValue) -> Option<f32> {
    match v {
        LibValue::Float(x) => Some(*x as f32),
        LibValue::Int(x) => Some(*x as f32),
        _ => None,
    }
}

// ---- window -------------------------------------------------------------------------------

fn window(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.window";
    let (width, height, title) = match (&args[0], &args[1], &args[2]) {
        (LibValue::Int(w), LibValue::Int(h), LibValue::Str(t)) if *w > 0 && *h > 0 => (*w as u32, *h as u32, t.clone()),
        _ => return Err(LibError::new(F, "expected a positive width, height and a title")),
    };
    // one window at a time for now: winit allows one event loop per process
    let busy = WINDOWS.with(|w| !w.borrow().handles_where(|_| true).is_empty());
    if busy {
        return Err(LibError::new(F, "a window is already open: close it before opening another"));
    }
    let win = GlWindow::open(&title, width, height).map_err(|e| LibError::new(F, e))?;
    let h = WINDOWS.with(|w| w.borrow_mut().insert(win));
    Ok(LibValue::record("Window", vec![("id", LibValue::Int(encode(h)))]))
}

fn is_open(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    match with_window(&args, "gl.isOpen", |w| w.is_open()) {
        Ok(open) => Ok(LibValue::Bool(open)),
        Err(_) => Ok(LibValue::Bool(false)),
    }
}

fn next_frame(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(LibValue::Float(with_window(&args, "gl.nextFrame", |w| w.next_frame())?))
}

fn clear(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.clear";
    let r = float_arg(&args[1], F)?;
    let g = float_arg(&args[2], F)?;
    let b = float_arg(&args[3], F)?;
    let a = float_arg(&args[4], F)?;
    with_window(&args, F, |w| w.clear(r, g, b, a))?;
    Ok(LibValue::Void)
}

// the scene's internal size: it is drawn at this size and scaled to the window. 0, 0 turns it off
fn resolution(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "w.resolution";
    let (width, height) = match (&args[1], &args[2]) {
        (LibValue::Int(w), LibValue::Int(h)) => (*w, *h),
        _ => return Err(LibError::new(F, "expected int width and height")),
    };
    let size = if width == 0 && height == 0 {
        None
    } else if gl_core::valid_size(width, height) {
        Some((width as u32, height as u32))
    } else {
        return Err(LibError::new(F, "expected a size from 1 to 4096, or 0, 0 to turn it off"));
    };
    with_window(&args, F, |w| w.set_internal(size))?.map_err(|e| LibError::new(F, e))?;
    Ok(LibValue::Void)
}

// how the scene is scaled to the window: "fit", "nearest" or "linear"
fn scaling(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "w.scaling";
    let name = match &args[1] {
        LibValue::Str(s) => s.clone(),
        _ => return Err(LibError::new(F, "expected a string: \"fit\", \"nearest\" or \"linear\"")),
    };
    let mode = gl_core::Scaling::from_name(&name)
        .ok_or_else(|| LibError::new(F, format!("unknown scaling '{name}': use \"fit\", \"nearest\" or \"linear\"")))?;
    with_window(&args, F, |w| w.set_scaling(mode))?;
    Ok(LibValue::Void)
}

// w.screenshot(path): the frame as it is shown, written as a PNG
fn screenshot(ctx: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "w.screenshot";
    let wh = handle_of(&args[0], "Window", F)?;
    let path = match &args[1] {
        LibValue::Str(s) => s.clone(),
        _ => return Err(LibError::new(F, "expected the file path as text")),
    };
    let resolved = resolve_path(ctx, &path);
    WINDOWS.with(|ws| {
        let ws = ws.borrow();
        let win = ws.get(wh).map_err(|_| LibError::new(F, "the window is closed or was killed"))?;
        win.screenshot(&resolved).map_err(|e| LibError::new(F, format!("\"{path}\": {e}")))
    })?;
    Ok(LibValue::Void)
}

fn pixel(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.pixel";
    let (x, y) = match (&args[1], &args[2]) {
        (LibValue::Int(x), LibValue::Int(y)) => (*x as i32, *y as i32),
        _ => return Err(LibError::new(F, "expected int coordinates")),
    };
    let rgba = with_window(&args, F, |w| w.read_pixel(x, y))?
        .ok_or_else(|| LibError::new(F, "the window has no frame to read"))?;
    let packed = ((rgba[0] as i64) << 24) | ((rgba[1] as i64) << 16) | ((rgba[2] as i64) << 8) | rgba[3] as i64;
    Ok(LibValue::Int(packed))
}

// frees the meshes and shaders of the window while its context is still alive, then closes it
fn kill(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.kill";
    let h = handle_of(&args[0], "Window", F)?;
    let killed = WINDOWS.with(|ws| {
        let mut ws = ws.borrow_mut();
        let victims = RESOURCES.with(|rs| rs.borrow().handles_where(|o| o.owner == h));
        if let Ok(win) = ws.get(h) {
            for vh in victims {
                let owned = RESOURCES.with(|rs| rs.borrow_mut().kill(vh));
                if let Ok(owned) = owned {
                    match owned.value {
                        Resource::Mesh(m) => win.delete_mesh(&m),
                        Resource::Shader(s) => win.delete_shader(&s),
                        Resource::Texture(t) => win.delete_texture(&t),
                    }
                }
            }
        }
        // every checked pair may name a resource that just died: forget them all
        CHECKED.with(|c| c.borrow_mut().clear());
        ws.kill(h)
    });
    match killed {
        Ok(mut win) => {
            win.kill();
            Ok(LibValue::Void)
        }
        Err(_) => Err(LibError::new(F, "the window is already closed or killed")),
    }
}

// ---- meshes and shaders ---------------------------------------------------------------------

fn mesh_data(v: &LibValue, f: &'static str) -> Result<(Vec<f32>, Vec<u32>), LibError> {
    let fields = match v {
        LibValue::Struct { name, fields } if name == "MeshData" => fields,
        _ => return Err(LibError::new(f, "expected a MeshData")),
    };
    let field = |n: &str| fields.iter().find(|(k, _)| k == n).map(|(_, x)| x);
    let vertices = match field("vertices") {
        Some(LibValue::Array(items)) => items
            .iter()
            .map(|x| number(x).ok_or_else(|| LibError::new(f, "the vertices must be numbers")))
            .collect::<Result<Vec<f32>, _>>()?,
        _ => return Err(LibError::new(f, "the MeshData has no vertices array")),
    };
    let indices = match field("indices") {
        Some(LibValue::Array(items)) => items
            .iter()
            .map(|x| match x {
                LibValue::Int(i) if *i >= 0 && *i <= u32::MAX as i64 => Ok(*i as u32),
                _ => Err(LibError::new(f, "the indices must be non-negative ints")),
            })
            .collect::<Result<Vec<u32>, _>>()?,
        _ => return Err(LibError::new(f, "the MeshData has no indices array")),
    };
    Ok((vertices, indices))
}

fn mesh(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.mesh";
    let wh = handle_of(&args[0], "Window", F)?;
    let (vertices, indices) = mesh_data(&args[1], F)?;
    let gpu = WINDOWS.with(|ws| {
        let ws = ws.borrow();
        let win = ws.get(wh).map_err(|_| LibError::new(F, "the window is closed or was killed"))?;
        win.create_mesh(&vertices, &indices).map_err(|e| LibError::new(F, e))
    })?;
    let h = RESOURCES.with(|rs| rs.borrow_mut().insert(Owned { owner: wh, value: Resource::Mesh(gpu) }));
    Ok(LibValue::record("Mesh", vec![("id", LibValue::Int(encode(h)))]))
}

fn program(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.program";
    let wh = handle_of(&args[0], "Window", F)?;
    let (vs, fs) = match (&args[1], &args[2]) {
        (LibValue::Str(v), LibValue::Str(f)) => (v.clone(), f.clone()),
        _ => return Err(LibError::new(F, "expected the vertex and fragment sources as text")),
    };
    let gpu = WINDOWS.with(|ws| {
        let ws = ws.borrow();
        let win = ws.get(wh).map_err(|_| LibError::new(F, "the window is closed or was killed"))?;
        win.create_shader(&vs, &fs).map_err(|e| LibError::new(F, e))
    })?;
    let h = RESOURCES.with(|rs| rs.borrow_mut().insert(Owned { owner: wh, value: Resource::Shader(gpu) }));
    Ok(LibValue::record("Shader", vec![("id", LibValue::Int(encode(h)))]))
}

// the uniforms struct: each field is a uniform. float, vec3 as an array of 3 floats, or Mat4
fn uniforms_of(v: &LibValue, f: &'static str, wh: Handle) -> Result<Vec<(String, UniformValue)>, LibError> {
    let fields = match v {
        LibValue::Struct { fields, .. } => fields,
        _ => return Err(LibError::new(f, "the uniforms must be a struct: each field is one uniform")),
    };
    fields
        .iter()
        .map(|(name, x)| {
            let value = match x {
                LibValue::Float(v) => UniformValue::Float(*v as f32),
                LibValue::Array(items) if items.len() == 3 => {
                    let mut out = [0.0f32; 3];
                    for (slot, item) in out.iter_mut().zip(items) {
                        *slot = number(item).ok_or_else(|| {
                            LibError::new(f, format!("the uniform '{name}' must be an array of 3 floats"))
                        })?;
                    }
                    UniformValue::Vec3(out)
                }
                LibValue::Struct { name: type_name, .. } if type_name == "Mat4" => {
                    UniformValue::Mat4(mat4lib::read(x, f)?)
                }
                LibValue::Struct { name: type_name, .. } if type_name == "Texture" => {
                    UniformValue::Sampler(texture_of(x, name, f, wh)?)
                }
                LibValue::Int(_) => {
                    return Err(LibError::new(
                        f,
                        format!("the uniform '{name}' is an int: write it as a float, for example 1.0"),
                    ))
                }
                _ => {
                    return Err(LibError::new(
                        f,
                        format!("the uniform '{name}' has a type this library does not support (float, array of 3 floats, or mat4)"),
                    ))
                }
            };
            Ok((name.clone(), value))
        })
        .collect()
}

fn draw(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.draw";
    let wh = handle_of(&args[0], "Window", F)?;
    let sh = handle_of(&args[1], "Shader", F)?;
    let mh = handle_of(&args[2], "Mesh", F)?;
    let uniforms = uniforms_of(&args[3], F, wh)?;
    WINDOWS.with(|ws| {
        let mut ws = ws.borrow_mut();
        let win = ws.get_mut(wh).map_err(|_| LibError::new(F, "the window is closed or was killed"))?;
        RESOURCES.with(|rs| {
            let rs = rs.borrow();
            let owned_by_window = |h: Handle, what: &str| -> Result<&Resource, LibError> {
                let owned = rs.get(h).map_err(|_| LibError::new(F, format!("the {what} was killed")))?;
                if owned.owner != wh {
                    return Err(LibError::new(F, format!("the {what} belongs to another window")));
                }
                Ok(&owned.value)
            };
            let shader = match owned_by_window(sh, "shader")? {
                Resource::Shader(s) => s,
                Resource::Mesh(_) => return Err(LibError::new(F, "expected a shader, got a mesh")),
                Resource::Texture(_) => return Err(LibError::new(F, "expected a shader, got a texture")),
            };
            let mesh = match owned_by_window(mh, "mesh")? {
                Resource::Mesh(m) => m,
                Resource::Shader(_) => return Err(LibError::new(F, "expected a mesh, got a shader")),
                Resource::Texture(_) => return Err(LibError::new(F, "expected a mesh, got a texture")),
            };
            // the pair is checked once; the uniforms are checked on every draw (gl-core)
            let first_time = CHECKED.with(|c| c.borrow_mut().insert((sh, mh)));
            if first_time {
                if let Err(e) = check_attributes(&shader.attributes) {
                    CHECKED.with(|c| c.borrow_mut().remove(&(sh, mh)));
                    return Err(LibError::new(F, e));
                }
            }
            win.draw(shader, mesh, &uniforms).map_err(|e| LibError::new(F, e))
        })
    })?;
    Ok(LibValue::Void)
}

// ---- the PS1 look ----------------------------------------------------------------------
fn look_record(snap: bool, affine: bool, color_bits: i64, grid: i64) -> LibValue {
    LibValue::record(
        "Look",
        vec![
            ("snap", LibValue::Bool(snap)),
            ("affine", LibValue::Bool(affine)),
            ("colorBits", LibValue::Int(color_bits)),
            ("grid", LibValue::Int(grid)),
        ],
    )
}

fn look_psx(_: &CallCtx, _args: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(look_record(true, true, 5, 0))
}

fn look_clean(_: &CallCtx, _args: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(look_record(false, false, 0, 0))
}

// reads a Look struct: snap and affine as bool, colorBits as an int from 0 to 8
fn look_of(v: &LibValue, f: &'static str) -> Result<gl_core::Look, LibError> {
    let fields = match v {
        LibValue::Struct { name, fields } if name == "Look" => fields,
        _ => return Err(LibError::new(f, "expected a Look: use gl.lookPsx() or gl.lookClean()")),
    };
    let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    let snap = match get("snap") {
        Some(LibValue::Bool(b)) => *b,
        _ => return Err(LibError::new(f, "Look.snap must be a bool")),
    };
    let affine = match get("affine") {
        Some(LibValue::Bool(b)) => *b,
        _ => return Err(LibError::new(f, "Look.affine must be a bool")),
    };
    let color_bits = match get("colorBits") {
        Some(LibValue::Int(i)) if (0..=8).contains(i) => *i as u32,
        _ => return Err(LibError::new(f, "Look.colorBits must be an int from 0 (off) to 8")),
    };
    let grid = match get("grid") {
        Some(LibValue::Int(i)) if (0..=4096).contains(i) => *i as u32,
        _ => return Err(LibError::new(f, "Look.grid must be an int from 0 (the scene size) to 4096")),
    };
    Ok(gl_core::Look { snap, affine, color_bits, grid })
}

// w.programLook(vertex, fragment, look): the same as w.program, with the look applied
fn program_look(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "w.programLook";
    let wh = handle_of(&args[0], "Window", F)?;
    let (vs, fs) = match (&args[1], &args[2]) {
        (LibValue::Str(v), LibValue::Str(f)) => (v.clone(), f.clone()),
        _ => return Err(LibError::new(F, "expected the vertex and fragment sources as text")),
    };
    let look = look_of(&args[3], F)?;
    let gpu = WINDOWS.with(|ws| {
        let ws = ws.borrow();
        let win = ws.get(wh).map_err(|_| LibError::new(F, "the window is closed or was killed"))?;
        win.create_shader_look(&vs, &fs, &look).map_err(|e| LibError::new(F, e))
    })?;
    let h = RESOURCES.with(|rs| rs.borrow_mut().insert(Owned { owner: wh, value: Resource::Shader(gpu) }));
    Ok(LibValue::record("Shader", vec![("id", LibValue::Int(encode(h)))]))
}

// ---- driver info ------------------------------------------------------------------------
fn info(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.info";
    let (vendor, renderer, version) = match with_window(&args, F, |w| w.info())? {
        Some(t) => t,
        None => return Err(LibError::new(F, "the window is closed or was killed")),
    };
    Ok(LibValue::record(
        "GlInfo",
        vec![
            ("vendor", LibValue::Str(vendor)),
            ("renderer", LibValue::Str(renderer)),
            ("version", LibValue::Str(version)),
        ],
    ))
}

// ---- sphere data ------------------------------------------------------------------------
fn sphere_data(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.sphereData";
    let radius = float_arg(&args[0], F)?;
    let (slices, stacks) = match (&args[1], &args[2]) {
        (LibValue::Int(sl), LibValue::Int(st)) if *sl >= 3 && *st >= 2 => (*sl as u32, *st as u32),
        _ => return Err(LibError::new(F, "expected slices >= 3 and stacks >= 2")),
    };
    if !(radius > 0.0) {
        return Err(LibError::new(F, "the radius must be positive"));
    }
    let (vertices, indices) = sphere(radius, slices, stacks);
    Ok(LibValue::record(
        "MeshData",
        vec![
            ("vertices", LibValue::Array(vertices.iter().map(|v| LibValue::Float(*v as f64)).collect())),
            ("indices", LibValue::Array(indices.iter().map(|i| LibValue::Int(*i as i64)).collect())),
        ],
    ))
}

// ---- cube data (M2) ----------------------------------------------------------------
fn cube_data(_: &CallCtx, _: Vec<LibValue>) -> Result<LibValue, LibError> {
    let (vertices, indices) = cube();
    Ok(LibValue::record(
        "MeshData",
        vec![
            ("vertices", LibValue::Array(vertices.iter().map(|v| LibValue::Float(*v as f64)).collect())),
            ("indices", LibValue::Array(indices.iter().map(|i| LibValue::Int(*i as i64)).collect())),
        ],
    ))
}

// ---- lifecycle (M3): kill and update ---------------------------------------------------------

// frees one mesh or shader now: its GL objects go, and the pairs that named it are forgotten
fn kill_resource(args: &[LibValue], want: &'static str, f: &'static str) -> Result<(), LibError> {
    let h = handle_of(&args[0], want, f)?;
    RESOURCES.with(|rs| match rs.borrow().get(h) {
        Ok(owned) => match (&owned.value, want) {
            (Resource::Mesh(_), "Mesh") | (Resource::Shader(_), "Shader") | (Resource::Texture(_), "Texture") => Ok(()),
            _ => Err(LibError::new(f, format!("expected a {want}"))),
        },
        Err(_) => Err(LibError::new(f, format!("the {} is already killed", want.to_lowercase()))),
    })?;
    let owned = RESOURCES
        .with(|rs| rs.borrow_mut().kill(h))
        .map_err(|_| LibError::new(f, format!("the {} is already killed", want.to_lowercase())))?;
    WINDOWS.with(|ws| {
        // if the window is already closed, its context freed these objects when it closed
        if let Ok(win) = ws.borrow().get(owned.owner) {
            match &owned.value {
                Resource::Mesh(m) => win.delete_mesh(m),
                Resource::Shader(s) => win.delete_shader(s),
                Resource::Texture(t) => win.delete_texture(t),
            }
        }
    });
    CHECKED.with(|c| c.borrow_mut().retain(|(a, b)| *a != h && *b != h));
    Ok(())
}

fn kill_mesh(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    kill_resource(&args, "Mesh", "gl.killMesh")?;
    Ok(LibValue::Void)
}

fn kill_shader(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    kill_resource(&args, "Shader", "gl.killShader")?;
    Ok(LibValue::Void)
}

fn update_mesh(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.updateMesh";
    let h = handle_of(&args[0], "Mesh", F)?;
    let (vertices, indices) = mesh_data(&args[1], F)?;
    RESOURCES.with(|rs| -> Result<(), LibError> {
        let mut rs = rs.borrow_mut();
        let owned = rs.get_mut(h).map_err(|_| LibError::new(F, "the mesh is already killed"))?;
        let owner = owned.owner;
        let mesh = match &mut owned.value {
            Resource::Mesh(m) => m,
            Resource::Shader(_) => return Err(LibError::new(F, "expected a mesh, got a shader")),
            Resource::Texture(_) => return Err(LibError::new(F, "expected a mesh, got a texture")),
        };
        WINDOWS.with(|ws| {
            let ws = ws.borrow();
            let win = ws.get(owner).map_err(|_| LibError::new(F, "the window is closed or was killed"))?;
            win.update_mesh(mesh, &vertices, &indices).map_err(|e| LibError::new(F, e))
        })
    })?;
    Ok(LibValue::Void)
}

// ---- keyboard (the app layer) ---------------------------------------------------------------

fn key_down(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.keyDown";
    let name = match &args[1] {
        LibValue::Str(s) => s.clone(),
        _ => return Err(LibError::new(F, "expected the key name as text")),
    };
    match with_window(&args, F, |w| w.key_down(&name)) {
        Ok(held) => Ok(LibValue::Bool(held)),
        Err(_) => Ok(LibValue::Bool(false)),
    }
}

// ---- mouse -----------------------------------------------------------------------------------

// the button name the program passed: only the three known ones, so a typo is an error
fn button_arg(args: &[LibValue], f: &'static str) -> Result<String, LibError> {
    match &args[1] {
        LibValue::Str(s) if matches!(s.as_str(), "left" | "right" | "middle") => Ok(s.clone()),
        LibValue::Str(s) => Err(LibError::new(f, format!("unknown mouse button '{s}': use left, right or middle"))),
        _ => Err(LibError::new(f, "expected the button name as text")),
    }
}

fn mouse_down(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.mouseDown";
    let name = button_arg(&args, F)?;
    match with_window(&args, F, |w| w.mouse_down(&name)) {
        Ok(held) => Ok(LibValue::Bool(held)),
        Err(_) => Ok(LibValue::Bool(false)),
    }
}

fn mouse_pressed(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.mousePressed";
    let name = button_arg(&args, F)?;
    match with_window(&args, F, |w| w.mouse_pressed(&name)) {
        Ok(pressed) => Ok(LibValue::Bool(pressed)),
        Err(_) => Ok(LibValue::Bool(false)),
    }
}

// ---- keyboard edges and pointer -------------------------------------------------------------

fn key_pressed(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.keyPressed";
    let name = match &args[1] {
        LibValue::Str(s) => s.clone(),
        _ => return Err(LibError::new(F, "expected the key name as text")),
    };
    match with_window(&args, F, |w| w.key_pressed(&name)) {
        Ok(v) => Ok(LibValue::Bool(v)),
        Err(_) => Ok(LibValue::Bool(false)),
    }
}

fn mouse_x(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.mouseX";
    let v = with_window(&args, F, |w| w.mouse_position()).ok().flatten();
    Ok(LibValue::Int(v.map(|(x, _)| x.round() as i64).unwrap_or(-1)))
}

fn mouse_y(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.mouseY";
    let v = with_window(&args, F, |w| w.mouse_position()).ok().flatten();
    Ok(LibValue::Int(v.map(|(_, y)| y.round() as i64).unwrap_or(-1)))
}

fn mouse_dx(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.mouseDX";
    let v = with_window(&args, F, |w| w.mouse_delta()).map(|(dx, _)| dx).unwrap_or(0.0);
    Ok(LibValue::Float(v))
}

fn mouse_dy(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.mouseDY";
    let v = with_window(&args, F, |w| w.mouse_delta()).map(|(_, dy)| dy).unwrap_or(0.0);
    Ok(LibValue::Float(v))
}

fn scroll(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "gl.scroll";
    let v = with_window(&args, F, |w| w.scroll()).unwrap_or(0.0);
    Ok(LibValue::Float(v))
}

// ---- textures (M4) -----------------------------------------------------------------------

// the GL texture behind a Texture value; it must be alive and belong to the same window
fn texture_of(v: &LibValue, uniform: &str, f: &'static str, wh: Handle) -> Result<gl_core::glow::Texture, LibError> {
    let h = handle_of(v, "Texture", f)?;
    RESOURCES.with(|rs| {
        let rs = rs.borrow();
        let owned = rs.get(h).map_err(|_| LibError::new(f, format!("the texture of '{uniform}' was killed")))?;
        if owned.owner != wh {
            return Err(LibError::new(f, format!("the texture of '{uniform}' belongs to another window")));
        }
        match &owned.value {
            Resource::Texture(t) => Ok(t.tex),
            _ => Err(LibError::new(f, format!("'{uniform}' expects a texture"))),
        }
    })
}

fn texture(ctx: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    texture_with(ctx, args, Filter::Nearest, "gl.texture")
}

fn texture_smooth(ctx: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    texture_with(ctx, args, Filter::Linear, "gl.textureSmooth")
}

fn texture_with(ctx: &CallCtx, args: Vec<LibValue>, filter: Filter, f: &'static str) -> Result<LibValue, LibError> {
    let fname = f;
    let wh = handle_of(&args[0], "Window", fname)?;
    let path = match &args[1] {
        LibValue::Str(s) => s.clone(),
        _ => return Err(LibError::new(fname, "expected the image path as text")),
    };
    let resolved = resolve_path(ctx, &path);
    let bytes = std::fs::read(&resolved).map_err(|e| LibError::new(fname, format!("cannot read the image \"{path}\": {e}")))?;
    let image = gl_core::decode_png(&bytes).map_err(|e| LibError::new(fname, format!("\"{path}\": {e}")))?;
    let gpu = WINDOWS.with(|ws| {
        let ws = ws.borrow();
        let win = ws.get(wh).map_err(|_| LibError::new(fname, "the window is closed or was killed"))?;
        win.create_texture(&image, filter).map_err(|e| LibError::new(fname, e))
    })?;
    let h = RESOURCES.with(|rs| rs.borrow_mut().insert(Owned { owner: wh, value: Resource::Texture(gpu) }));
    Ok(LibValue::record("Texture", vec![("id", LibValue::Int(encode(h)))]))
}

fn kill_texture(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    kill_resource(&args, "Texture", "gl.killTexture")?;
    Ok(LibValue::Void)
}
