//! `attach #mat4`: 4x4 matrices as values. A `Mat4` is a struct with one private field, the
//! 16 floats: no registry and no `kill`. The program cannot write the field, so a matrix never
//! changes after it is made, and sharing it is safe. Column-major, column vectors, right-handed,
//! angles in radians.

use gl_core::mat4::{self, Mat};

use crate::{CallCtx, Kind, LibError, LibValue, NativeFn, NativeModule};

pub static MODULE: NativeModule = NativeModule {
    kind: Kind::Attach,
    name: "mat4",
    doc: "4x4 matrices as values: identity, rotations, translate, perspective, multiply (attach #mat4)",
    // the field is private: a program cannot build a Mat4 by hand, only through these functions
    structs: &["struct Mat4 {\n    m: array<float>\n}\n"],
    objects: &[],
    functions: &[
        NativeFn { name: "identity", sig: "() -> Mat4", doc: "the identity matrix", call: identity },
        NativeFn { name: "rotateX", sig: "(angle: float) -> Mat4", doc: "rotation about x, in radians (right-handed)", call: rotate_x },
        NativeFn { name: "rotateY", sig: "(angle: float) -> Mat4", doc: "rotation about y, in radians (right-handed)", call: rotate_y },
        NativeFn { name: "rotateZ", sig: "(angle: float) -> Mat4", doc: "rotation about z, in radians (right-handed)", call: rotate_z },
        NativeFn { name: "translate", sig: "(x: float, y: float, z: float) -> Mat4", doc: "a translation", call: translate },
        NativeFn { name: "perspective", sig: "(fovY: float, aspect: float, near: float, far: float) -> Mat4", doc: "a perspective projection; fovY in radians", call: perspective },
        NativeFn { name: "multiply", sig: "(a: Mat4, b: Mat4) -> Mat4", doc: "a * b: applied to a point, b happens first", call: multiply },
        NativeFn { name: "at", sig: "(m: Mat4, index: int) -> float", doc: "one element, column-major (0 to 15)", call: at },
    ],
};

/// the value of a Mat4 read from its struct
pub fn read(v: &LibValue, f: &'static str) -> Result<Mat, LibError> {
    match v {
        LibValue::Struct { name, fields } if name == "Mat4" => {
            let items = fields.iter().find(|(k, _)| k == "m").map(|(_, x)| x);
            match items {
                Some(LibValue::Array(xs)) if xs.len() == 16 => {
                    let mut out = [0.0f32; 16];
                    for (slot, x) in out.iter_mut().zip(xs) {
                        *slot = match x {
                            LibValue::Float(v) => *v as f32,
                            _ => return Err(LibError::new(f, "a Mat4 holds floats")),
                        };
                    }
                    Ok(out)
                }
                _ => Err(LibError::new(f, "the Mat4 is damaged: it must hold 16 floats")),
            }
        }
        LibValue::Struct { name, .. } => Err(LibError::new(f, format!("expected a Mat4, got a {name}"))),
        _ => Err(LibError::new(f, "expected a Mat4")),
    }
}

fn value(m: Mat) -> LibValue {
    LibValue::record("Mat4", vec![("m", LibValue::Array(m.iter().map(|x| LibValue::Float(*x as f64)).collect()))])
}

fn number(v: &LibValue, f: &'static str) -> Result<f32, LibError> {
    match v {
        LibValue::Float(x) => Ok(*x as f32),
        LibValue::Int(x) => Ok(*x as f32),
        _ => Err(LibError::new(f, "expected a float")),
    }
}

fn identity(_: &CallCtx, _: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(value(mat4::identity()))
}

fn rotate_x(_: &CallCtx, a: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(value(mat4::rotate_x(number(&a[0], "mat4.rotateX")?)))
}

fn rotate_y(_: &CallCtx, a: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(value(mat4::rotate_y(number(&a[0], "mat4.rotateY")?)))
}

fn rotate_z(_: &CallCtx, a: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(value(mat4::rotate_z(number(&a[0], "mat4.rotateZ")?)))
}

fn translate(_: &CallCtx, a: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "mat4.translate";
    Ok(value(mat4::translate(number(&a[0], F)?, number(&a[1], F)?, number(&a[2], F)?)))
}

fn perspective(_: &CallCtx, a: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "mat4.perspective";
    let fov = number(&a[0], F)?;
    let aspect = number(&a[1], F)?;
    let near = number(&a[2], F)?;
    let far = number(&a[3], F)?;
    if !(fov > 0.0 && fov < std::f32::consts::PI) {
        return Err(LibError::new(F, "the field of view must be between 0 and pi radians"));
    }
    if aspect <= 0.0 {
        return Err(LibError::new(F, "the aspect ratio must be positive"));
    }
    if !(near > 0.0 && far > near) {
        return Err(LibError::new(F, "the planes must satisfy 0 < near < far"));
    }
    Ok(value(mat4::perspective(fov, aspect, near, far)))
}

fn multiply(_: &CallCtx, a: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "mat4.multiply";
    let x = read(&a[0], F)?;
    let y = read(&a[1], F)?;
    Ok(value(mat4::multiply(&x, &y)))
}

fn at(_: &CallCtx, a: Vec<LibValue>) -> Result<LibValue, LibError> {
    const F: &str = "mat4.at";
    let m = read(&a[0], F)?;
    match a[1] {
        LibValue::Int(i) if (0..16).contains(&i) => Ok(LibValue::Float(m[i as usize] as f64)),
        _ => Err(LibError::new(F, "the index must be an int from 0 to 15")),
    }
}
