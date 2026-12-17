//! GPU resources of `attach #gl` (M1): meshes, shaders and the draw call.
//! The checks that need no GPU (attribute and uniform compatibility) are plain functions.

use std::sync::atomic::{AtomicUsize, Ordering};

use glow::HasContext;

use crate::window::GlWindow;

// how many GL objects were ever created: lets tests prove that draw() allocates nothing
static MESHES_CREATED: AtomicUsize = AtomicUsize::new(0);
static SHADERS_CREATED: AtomicUsize = AtomicUsize::new(0);

pub fn meshes_created() -> usize {
    MESHES_CREATED.load(Ordering::SeqCst)
}

pub fn shaders_created() -> usize {
    SHADERS_CREATED.load(Ordering::SeqCst)
}

/// the vertex layout every mesh has, always in this order: position (3 floats), normal (3),
/// uv (2), color (3). 11 floats per vertex. a shader uses the ones it declares
pub const VERTEX_FLOATS: usize = 11;
pub const POSITION: &str = "position";
pub const NORMAL: &str = "normal";
pub const UV: &str = "uv";
pub const COLOR: &str = "color";
// byte offsets of each attribute inside a vertex (stride is VERTEX_FLOATS * 4)
const NORMAL_OFFSET: i32 = 12;
const UV_OFFSET: i32 = 24;
const COLOR_OFFSET: i32 = 32;

/// the type of a shader variable, as far as this library supports it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Float,
    Vec2,
    Vec3,
    Mat4,
    Sampler2D,
}

/// a uniform value sent by the program
#[derive(Clone, Debug, PartialEq)]
pub enum UniformValue {
    Float(f32),
    Vec3([f32; 3]),
    Mat4([f32; 16]),
    // a texture: bound to a texture unit when the draw happens
    Sampler(glow::Texture),
}

impl UniformValue {
    pub fn kind(&self) -> Kind {
        match self {
            UniformValue::Float(_) => Kind::Float,
            UniformValue::Vec3(_) => Kind::Vec3,
            UniformValue::Mat4(_) => Kind::Mat4,
            UniformValue::Sampler(_) => Kind::Sampler2D,
        }
    }
}

/// every attribute of a shader must be one the mesh layout provides, with the same type
pub fn check_attributes(shader: &[(String, Kind)]) -> Result<(), String> {
    for (name, kind) in shader {
        let wanted = match name.as_str() {
            POSITION | NORMAL | COLOR => Kind::Vec3,
            UV => Kind::Vec2,
            _ => {
                return Err(format!(
                    "the shader needs the attribute '{name}', which the mesh does not have (a mesh has '{POSITION}', '{NORMAL}' and '{COLOR}' as vec3, and '{UV}' as vec2)"
                ));
            }
        };
        if *kind != wanted {
            let type_name = if wanted == Kind::Vec2 { "vec2" } else { "vec3" };
            return Err(format!("the attribute '{name}' must be a {type_name} in the shader"));
        }
    }
    Ok(())
}

/// the uniforms given must be exactly the ones the shader uses, with the same types
pub fn check_uniforms(shader: &[(String, Kind)], given: &[(String, UniformValue)]) -> Result<(), String> {
    for (name, kind) in shader {
        match given.iter().find(|(n, _)| n == name) {
            None => return Err(format!("the shader needs the uniform '{name}', which was not given")),
            Some((_, value)) if value.kind() != *kind => {
                return Err(format!("the uniform '{name}' has the wrong type: the shader expects {kind:?}, got {:?}", value.kind()))
            }
            Some(_) => {}
        }
    }
    for (name, _) in given {
        if !shader.iter().any(|(n, _)| n == name) {
            return Err(format!("the uniform '{name}' is not used by the shader (or the compiler removed it)"));
        }
    }
    Ok(())
}

pub struct GpuMesh {
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    index_count: i32,
    // bytes the two buffers can hold: an update that fits reuses them
    vbo_capacity: usize,
    ebo_capacity: usize,
}

impl GpuMesh {
    /// true when both meshes use the same GL objects (for tests and for the update rule)
    pub fn same_buffers(&self, other: &GpuMesh) -> bool {
        self.vao == other.vao && self.vbo == other.vbo && self.ebo == other.ebo
    }
}

pub struct GpuShader {
    program: glow::Program,
    pub attributes: Vec<(String, Kind)>,
    pub uniforms: Vec<(String, Kind)>,
    locations: Vec<Option<glow::UniformLocation>>,
}

/// what a handle can point to in the resource table
pub enum Resource {
    Mesh(GpuMesh),
    Shader(GpuShader),
    Texture(crate::texture::GpuTexture),
}

fn kind_of(gl_type: u32) -> Option<Kind> {
    match gl_type {
        glow::FLOAT => Some(Kind::Float),
        glow::FLOAT_VEC2 => Some(Kind::Vec2),
        glow::FLOAT_VEC3 => Some(Kind::Vec3),
        glow::FLOAT_MAT4 => Some(Kind::Mat4),
        glow::SAMPLER_2D => Some(Kind::Sampler2D),
        _ => None,
    }
}

/// the checks of a mesh that need no GPU: layout, index count, and index range
pub fn validate_mesh_data(vertices: &[f32], indices: &[u32]) -> Result<(), String> {
    if vertices.is_empty() || vertices.len() % VERTEX_FLOATS != 0 {
        return Err(format!("the vertices must be a multiple of {VERTEX_FLOATS} floats (position 3, normal 3, uv 2, color 3)"));
    }
    if indices.is_empty() || indices.len() % 3 != 0 {
        return Err("the indices must be a multiple of 3 (one triangle each)".to_string());
    }
    let count = (vertices.len() / VERTEX_FLOATS) as u32;
    if let Some(bad) = indices.iter().find(|&&i| i >= count) {
        return Err(format!("the index {bad} is out of range: the mesh has {count} vertices"));
    }
    Ok(())
}

fn floats_to_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

fn compile(gl: &glow::Context, kind: u32, source: &str) -> Result<glow::Shader, String> {
    unsafe {
        let shader = gl.create_shader(kind)?;
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            let stage = if kind == glow::VERTEX_SHADER { "vertex" } else { "fragment" };
            return Err(format!("the {stage} shader does not compile:\n{log}"));
        }
        Ok(shader)
    }
}

impl GlWindow {
    /// vertices: 11 floats per vertex (position, normal, uv, color). indices: 3 per triangle
    pub fn create_mesh(&self, vertices: &[f32], indices: &[u32]) -> Result<GpuMesh, String> {
        validate_mesh_data(vertices, indices)?;
        let gl = self.gl().ok_or("the window is closed")?;
        let vbytes = floats_to_bytes(vertices);
        let ebytes: Vec<u8> = indices.iter().flat_map(|i| i.to_ne_bytes()).collect();
        unsafe {
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &vbytes, glow::STATIC_DRAW);
            let stride = (VERTEX_FLOATS * 4) as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, stride, NORMAL_OFFSET);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, stride, UV_OFFSET);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(3, 3, glow::FLOAT, false, stride, COLOR_OFFSET);
            let ebo = gl.create_buffer()?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &ebytes, glow::STATIC_DRAW);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            MESHES_CREATED.fetch_add(1, Ordering::SeqCst);
            Ok(GpuMesh { vao, vbo, ebo, index_count: indices.len() as i32, vbo_capacity: vbytes.len(), ebo_capacity: ebytes.len() })
        }
    }

    /// replaces the geometry of a mesh. the VAO and both buffers are kept when the new data fits
    /// in them; a bigger geometry reallocates the buffer that needs it
    pub fn update_mesh(&self, mesh: &mut GpuMesh, vertices: &[f32], indices: &[u32]) -> Result<(), String> {
        validate_mesh_data(vertices, indices)?;
        let gl = self.gl().ok_or("the window is closed")?;
        let vbytes = floats_to_bytes(vertices);
        let ebytes: Vec<u8> = indices.iter().flat_map(|i| i.to_ne_bytes()).collect();
        unsafe {
            gl.bind_vertex_array(Some(mesh.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(mesh.vbo));
            if vbytes.len() <= mesh.vbo_capacity {
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, &vbytes);
            } else {
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &vbytes, glow::STATIC_DRAW);
                mesh.vbo_capacity = vbytes.len();
            }
            // the element buffer belongs to the VAO: it is bound while the VAO is bound
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(mesh.ebo));
            if ebytes.len() <= mesh.ebo_capacity {
                gl.buffer_sub_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, 0, &ebytes);
            } else {
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &ebytes, glow::STATIC_DRAW);
                mesh.ebo_capacity = ebytes.len();
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        mesh.index_count = indices.len() as i32;
        Ok(())
    }

    /// true while the mesh's buffers exist. the buffers hold the memory; the VAO is only a small
    /// name, and glow exposes no existence check for it, so it is checked by its own delete call
    pub fn mesh_gl_alive(&self, mesh: &GpuMesh) -> bool {
        match self.gl() {
            Some(gl) => unsafe { gl.is_buffer(mesh.vbo) && gl.is_buffer(mesh.ebo) },
            None => false,
        }
    }

    pub fn shader_gl_alive(&self, shader: &GpuShader) -> bool {
        match self.gl() {
            Some(gl) => unsafe { gl.is_program(shader.program) },
            None => false,
        }
    }

    pub fn create_shader(&self, vertex: &str, fragment: &str) -> Result<GpuShader, String> {
        let gl = self.gl().ok_or("the window is closed")?;
        let vs = compile(gl, glow::VERTEX_SHADER, vertex)?;
        let fs = match compile(gl, glow::FRAGMENT_SHADER, fragment) {
            Ok(fs) => fs,
            Err(e) => {
                unsafe { gl.delete_shader(vs) };
                return Err(e);
            }
        };
        unsafe {
            let program = gl.create_program()?;
            gl.attach_shader(program, vs);
            gl.attach_shader(program, fs);
            gl.bind_attrib_location(program, 0, POSITION);
            gl.bind_attrib_location(program, 1, NORMAL);
            gl.bind_attrib_location(program, 2, UV);
            gl.bind_attrib_location(program, 3, COLOR);
            gl.link_program(program);
            gl.detach_shader(program, vs);
            gl.detach_shader(program, fs);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(format!("the shader does not link:\n{log}"));
            }

            let mut attributes = Vec::new();
            for i in 0..gl.get_active_attributes(program) {
                if let Some(a) = gl.get_active_attribute(program, i) {
                    let kind = kind_of(a.atype).ok_or_else(|| {
                        gl.delete_program(program);
                        format!("the attribute '{}' has a type this library does not support", a.name)
                    })?;
                    attributes.push((a.name, kind));
                }
            }
            let mut uniforms = Vec::new();
            let mut locations = Vec::new();
            for i in 0..gl.get_active_uniforms(program) {
                if let Some(u) = gl.get_active_uniform(program, i) {
                    let kind = kind_of(u.utype).ok_or_else(|| {
                        gl.delete_program(program);
                        format!("the uniform '{}' has a type this library does not support", u.name)
                    })?;
                    locations.push(gl.get_uniform_location(program, &u.name));
                    uniforms.push((u.name, kind));
                }
            }
            SHADERS_CREATED.fetch_add(1, Ordering::SeqCst);
            Ok(GpuShader { program, attributes, uniforms, locations })
        }
    }

    /// draws a mesh with a shader and the given uniforms. the uniforms must match the shader
    pub fn draw(&self, shader: &GpuShader, mesh: &GpuMesh, uniforms: &[(String, UniformValue)]) -> Result<(), String> {
        let gl = self.gl().ok_or("the window is closed")?;
        check_uniforms(&shader.uniforms, uniforms)?;
        unsafe {
            gl.use_program(Some(shader.program));
            // each texture uniform takes the next texture unit; GL guarantees at least 16
            let mut units = 0u32;
            for (name, value) in uniforms {
                let index = shader.uniforms.iter().position(|(n, _)| n == name).expect("checked above");
                let loc = shader.locations[index].as_ref();
                match value {
                    UniformValue::Float(x) => gl.uniform_1_f32(loc, *x),
                    UniformValue::Vec3(v) => gl.uniform_3_f32(loc, v[0], v[1], v[2]),
                    UniformValue::Mat4(m) => gl.uniform_matrix_4_f32_slice(loc, false, m),
                    UniformValue::Sampler(tex) => {
                        if units >= 16 {
                            gl.use_program(None);
                            return Err("a draw can use at most 16 textures".to_string());
                        }
                        gl.active_texture(glow::TEXTURE0 + units);
                        gl.bind_texture(glow::TEXTURE_2D, Some(*tex));
                        gl.uniform_1_i32(loc, units as i32);
                        units += 1;
                    }
                }
            }
            gl.bind_vertex_array(Some(mesh.vao));
            gl.draw_elements(glow::TRIANGLES, mesh.index_count, glow::UNSIGNED_INT, 0);
            gl.bind_vertex_array(None);
            for unit in 0..units {
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            gl.active_texture(glow::TEXTURE0);
            gl.use_program(None);
        }
        Ok(())
    }

    /// frees a mesh's GL objects. call it while the window is still open
    pub fn delete_mesh(&self, mesh: &GpuMesh) {
        if let Some(gl) = self.gl() {
            unsafe {
                gl.delete_buffer(mesh.vbo);
                gl.delete_buffer(mesh.ebo);
                gl.delete_vertex_array(mesh.vao);
            }
        }
    }

    pub fn delete_shader(&self, shader: &GpuShader) {
        if let Some(gl) = self.gl() {
            unsafe { gl.delete_program(shader.program) };
        }
    }
}

/// a unit cube centered at the origin (-1 to 1): 24 vertices (4 per face, so each face has its
/// own color) and 36 indices. the faces: +z red, -z cyan, +x green, -x magenta, +y blue, -y yellow
pub fn cube() -> (Vec<f32>, Vec<u32>) {
    // (corners of the face in order, color)
    #[rustfmt::skip]
    let faces: [([[f32; 3]; 4], [f32; 3]); 6] = [
        ([[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0]], [1.0, 0.0, 0.0]),
        ([[1.0, -1.0, -1.0], [-1.0, -1.0, -1.0], [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0]], [0.0, 1.0, 1.0]),
        ([[1.0, -1.0, 1.0], [1.0, -1.0, -1.0], [1.0, 1.0, -1.0], [1.0, 1.0, 1.0]], [0.0, 1.0, 0.0]),
        ([[-1.0, -1.0, -1.0], [-1.0, -1.0, 1.0], [-1.0, 1.0, 1.0], [-1.0, 1.0, -1.0]], [1.0, 0.0, 1.0]),
        ([[-1.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, -1.0], [-1.0, 1.0, -1.0]], [0.0, 0.0, 1.0]),
        ([[-1.0, -1.0, -1.0], [1.0, -1.0, -1.0], [1.0, -1.0, 1.0], [-1.0, -1.0, 1.0]], [1.0, 1.0, 0.0]),
    ];
    // outward normal of each face, in the same order as `faces`
    let normals: [[f32; 3]; 6] = [
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
    ];
    // the uv of the four corners of a face, in the order the corners are listed
    let uvs: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut vertices = Vec::with_capacity(24 * VERTEX_FLOATS);
    let mut indices = Vec::with_capacity(36);
    for (face, (corners, color)) in faces.iter().enumerate() {
        for (corner, uv) in corners.iter().zip(uvs.iter()) {
            vertices.extend_from_slice(corner);
            vertices.extend_from_slice(&normals[face]);
            vertices.extend_from_slice(uv);
            vertices.extend_from_slice(color);
        }
        let base = (face * 4) as u32;
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (vertices, indices)
}

/// a sphere of the given radius centred on the origin, as (vertices, indices). poles on the y
/// axis. each vertex has its outward normal (the unit direction), uv (longitude, latitude) and
/// a color made from the normal (n * 0.5 + 0.5), so the shading is easy to see
pub fn sphere(radius: f32, slices: u32, stacks: u32) -> (Vec<f32>, Vec<u32>) {
    use std::f32::consts::PI;
    let mut vertices = Vec::with_capacity(((slices + 1) * (stacks + 1)) as usize * VERTEX_FLOATS);
    for i in 0..=stacks {
        let v = i as f32 / stacks as f32;
        let phi = PI * v; // 0 at the top pole, PI at the bottom one
        for j in 0..=slices {
            let u = j as f32 / slices as f32;
            let theta = 2.0 * PI * u;
            let n = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
            vertices.extend_from_slice(&[n[0] * radius, n[1] * radius, n[2] * radius]); // position
            vertices.extend_from_slice(&n); // normal
            vertices.extend_from_slice(&[u, v]); // uv
            vertices.extend_from_slice(&[n[0] * 0.5 + 0.5, n[1] * 0.5 + 0.5, n[2] * 0.5 + 0.5]); // color
        }
    }
    let row = slices + 1;
    let mut indices = Vec::with_capacity((slices * stacks * 6) as usize);
    for i in 0..stacks {
        for j in 0..slices {
            let a = i * row + j;
            let b = a + row;
            indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    (vertices, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attrs(list: &[(&str, Kind)]) -> Vec<(String, Kind)> {
        list.iter().map(|(n, k)| (n.to_string(), *k)).collect()
    }

    #[test]
    fn mesh_data_rules() {
        assert!(validate_mesh_data(&[0.0; 11], &[0, 0, 0]).is_ok());
        assert!(validate_mesh_data(&[0.0; 6], &[0, 0, 0]).unwrap_err().contains("multiple of 11"));
        assert!(validate_mesh_data(&[0.0; 11], &[0, 0]).unwrap_err().contains("multiple of 3"));
        assert!(validate_mesh_data(&[0.0; 11], &[0, 0, 1]).unwrap_err().contains("out of range"));
    }

    #[test]
    fn shader_with_position_and_color_is_compatible() {
        assert!(check_attributes(&attrs(&[(POSITION, Kind::Vec3), (COLOR, Kind::Vec3)])).is_ok());
    }

    #[test]
    fn shader_with_normal_and_uv_is_compatible() {
        assert!(check_attributes(&attrs(&[(POSITION, Kind::Vec3), (NORMAL, Kind::Vec3), (UV, Kind::Vec2)])).is_ok());
    }

    #[test]
    fn shader_needing_unknown_attribute_names_it() {
        let err = check_attributes(&attrs(&[(POSITION, Kind::Vec3), ("tangent", Kind::Vec3)])).unwrap_err();
        assert!(err.contains("'tangent'"), "{err}");
    }

    #[test]
    fn uv_as_vec3_is_an_error() {
        let err = check_attributes(&attrs(&[(UV, Kind::Vec3)])).unwrap_err();
        assert!(err.contains("vec2"), "{err}");
    }

    #[test]
    fn attribute_of_the_wrong_type_is_an_error() {
        let err = check_attributes(&attrs(&[(POSITION, Kind::Float)])).unwrap_err();
        assert!(err.contains("vec3"), "{err}");
    }

    #[test]
    fn uniforms_that_match_pass() {
        let shader = vec![("scale".to_string(), Kind::Float)];
        let given = vec![("scale".to_string(), UniformValue::Float(1.0))];
        assert!(check_uniforms(&shader, &given).is_ok());
    }

    #[test]
    fn missing_uniform_names_it() {
        let shader = vec![("model".to_string(), Kind::Mat4)];
        let err = check_uniforms(&shader, &[]).unwrap_err();
        assert!(err.contains("'model'") && err.contains("not given"), "{err}");
    }

    #[test]
    fn uniform_of_the_wrong_type_names_the_expected_type() {
        let shader = vec![("model".to_string(), Kind::Mat4)];
        let given = vec![("model".to_string(), UniformValue::Float(1.0))];
        let err = check_uniforms(&shader, &given).unwrap_err();
        assert!(err.contains("Mat4") && err.contains("Float"), "{err}");
    }

    #[test]
    fn extra_uniform_is_an_error_not_silence() {
        let given = vec![("time".to_string(), UniformValue::Float(0.5))];
        let err = check_uniforms(&[], &given).unwrap_err();
        assert!(err.contains("'time'") && err.contains("not used"), "{err}");
    }

    #[test]
    fn sphere_layout_and_counts() {
        let (v, i) = sphere(1.0, 8, 4);
        assert_eq!(v.len(), 9 * 5 * VERTEX_FLOATS);
        assert_eq!(i.len(), 8 * 4 * 6);
        assert!(validate_mesh_data(&v, &i).is_ok());
    }

    #[test]
    fn sphere_normals_are_unit_and_point_out() {
        let (v, _) = sphere(2.0, 16, 8);
        for vert in v.chunks(VERTEX_FLOATS) {
            let (pos, nor) = (&vert[0..3], &vert[3..6]);
            let len = (nor[0] * nor[0] + nor[1] * nor[1] + nor[2] * nor[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-5, "normal length {len}");
            // position = radius * normal
            for k in 0..3 {
                assert!((pos[k] - 2.0 * nor[k]).abs() < 1e-5);
            }
        }
    }
}
