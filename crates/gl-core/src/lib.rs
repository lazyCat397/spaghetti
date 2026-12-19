//! The OpenGL core of `attach #gl`: a window with a GL 3.3 core context, and the handle
//! registry that every resource of the library lives in.

pub mod gpu;
pub mod look;

// re-exported so the libraries that use these handles name the same glow types
pub use glow;
pub mod mat4;
pub mod registry;
pub mod screen;
pub mod screenshot;
pub mod texture;
pub mod window;

pub use gpu::{cube, sphere, check_attributes, meshes_created, shaders_created, validate_mesh_data, check_uniforms, GpuMesh, GpuShader, Kind, Resource, UniformValue, COLOR, POSITION, VERTEX_FLOATS};
pub use registry::{kill_owned, Handle, HandleError, Owned, Registry};
pub use texture::{decode_png, Filter, GpuTexture, Image};
pub use look::{Look, CLEAN, PSX};
pub use screenshot::write_png;
pub use screen::{destination, valid_size, Scaling};
pub use window::GlWindow;
