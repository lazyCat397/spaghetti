//! The OpenGL core of `attach #gl`: a window with a GL 3.3 core context, and the handle
//! registry that every resource of the library lives in.

pub mod gpu;
pub mod mat4;
pub mod registry;
pub mod window;

pub use gpu::{cube, check_attributes, meshes_created, shaders_created, validate_mesh_data, check_uniforms, GpuMesh, GpuShader, Kind, Resource, UniformValue, COLOR, POSITION, VERTEX_FLOATS};
pub use registry::{kill_owned, Handle, HandleError, Owned, Registry};
pub use window::GlWindow;
