//! `attach #gl`: OpenGL windows (M0) and the first draw path (M1): `MeshData` -> `Mesh`,
//! `Shader`, and `window.draw(shader, mesh, uniforms)`. The program holds small `{ id }`
//! structs; the real objects live in registries here, keyed by handles from gl-core.

use std::cell::RefCell;
use std::collections::HashSet;

use gl_core::{check_attributes, cube, GlWindow, Handle, Owned, Registry, Resource, UniformValue};

use crate::mat4lib;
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
    ],
    objects: &[
        NativeObject {
            name: "Window",
            fields: &[],
            methods: &[
                ("open", "isOpen"),
                ("nextFrame", "nextFrame"),
                ("clear", "clear"),
                ("pixel", "pixel"),
                ("kill", "kill"),
                ("mesh", "mesh"),
                ("program", "program"),
                ("draw", "draw"),
                ("keyDown", "keyDown"),
            ],
        },
        NativeObject { name: "Mesh", fields: &[], methods: &[("kill", "killMesh"), ("update", "updateMesh")] },
        NativeObject { name: "Shader", fields: &[], methods: &[("kill", "killShader")] },
    ],
    functions: &[
        NativeFn { name: "window", sig: "(width: int, height: int, title: string) -> Window", doc: "opens a window with an OpenGL 3.3 core context", call: window },
        NativeFn { name: "isOpen", sig: "(w: Window) -> bool", doc: "false once the window is closed or killed", call: is_open },
        NativeFn { name: "nextFrame", sig: "(w: Window) -> float", doc: "presents the frame drawn since the last call; gives the seconds since then", call: next_frame },
        NativeFn { name: "clear", sig: "(w: Window, r: float, g: float, b: float, a: float) -> void", doc: "clears the frame with a color (0.0 to 1.0, alpha included)", call: clear },
        NativeFn { name: "pixel", sig: "(w: Window, x: int, y: int) -> int", doc: "the color of a pixel as 0xRRGGBBAA (for tests)", call: pixel },
        NativeFn { name: "keyDown", sig: "(w: Window, key: string) -> bool", doc: "true while the key is held: letters (lowercase), left, right, up, down, space, escape, enter, tab, shift", call: key_down },
        NativeFn { name: "kill", sig: "(w: Window) -> void", doc: "closes the window and frees its meshes and shaders", call: kill },
        NativeFn { name: "mesh", sig: "(w: Window, data: MeshData) -> Mesh", doc: "uploads a mesh: 6 floats per vertex (position, color), 3 indices per triangle", call: mesh },
        NativeFn { name: "program", sig: "(w: Window, vertSrc: string, fragSrc: string) -> Shader", doc: "compiles and links a shader. attributes: position, color (vec3)", call: program },
        NativeFn { name: "draw", sig: "(w: Window, shader: Shader, mesh: Mesh, uniforms: any) -> void", doc: "draws a mesh with a shader; the uniforms struct must match the shader", call: draw },
        NativeFn { name: "killMesh", sig: "(m: Mesh) -> void", doc: "frees a mesh now. killing it twice is an error", call: kill_mesh },
        NativeFn { name: "updateMesh", sig: "(m: Mesh, data: MeshData) -> void", doc: "replaces the geometry; the buffers are kept when the new data fits", call: update_mesh },
        NativeFn { name: "killShader", sig: "(s: Shader) -> void", doc: "frees a shader now. killing it twice is an error", call: kill_shader },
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
fn uniforms_of(v: &LibValue, f: &'static str) -> Result<Vec<(String, UniformValue)>, LibError> {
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
    let uniforms = uniforms_of(&args[3], F)?;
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
            };
            let mesh = match owned_by_window(mh, "mesh")? {
                Resource::Mesh(m) => m,
                Resource::Shader(_) => return Err(LibError::new(F, "expected a mesh, got a shader")),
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
            (Resource::Mesh(_), "Mesh") | (Resource::Shader(_), "Shader") => Ok(()),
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
