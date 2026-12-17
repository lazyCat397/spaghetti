//! M2 GPU test: a cube with model/view/projection uniforms and the depth buffer.
//! The +z face is red and the -z face is cyan. The -z face is drawn LAST, so without the
//! depth test the cyan would cover the red at angle 0. Needs a display (xvfb-run).

use gl_core::mat4::{perspective, rotate_y, translate};
use gl_core::{GlWindow, UniformValue};

const VS: &str = "#version 330 core
in vec3 position;
in vec3 color;
uniform mat4 model;
uniform mat4 view;
uniform mat4 proj;
out vec3 vColor;
void main() {
    gl_Position = proj * view * model * vec4(position, 1.0);
    vColor = color;
}";

const FS: &str = "#version 330 core
in vec3 vColor;
out vec4 fragColor;
void main() {
    fragColor = vec4(vColor, 1.0);
}";

fn draw_cube(win: &GlWindow, shader: &gl_core::GpuShader, mesh: &gl_core::GpuMesh, angle: f32) {
    let proj = perspective(1.0, 1.0, 0.1, 100.0);
    let view = translate(0.0, 0.0, -5.0);
    win.clear(0.0, 0.0, 0.0, 1.0);
    win.draw(
        shader,
        mesh,
        &[
            ("model".to_string(), UniformValue::Mat4(rotate_y(angle))),
            ("view".to_string(), UniformValue::Mat4(view)),
            ("proj".to_string(), UniformValue::Mat4(proj)),
        ],
    )
    .expect("draw");
}

#[test]
fn m2_cube_faces_and_depth() {
    let mut win = GlWindow::open("m2 cube", 64, 64).expect("open");
    let shader = win.create_shader(VS, FS).expect("shader");
    let (vertices, indices) = gl_core::cube();
    assert_eq!(vertices.len(), 24 * 11);
    assert_eq!(indices.len(), 36);
    let mesh = win.create_mesh(&vertices, &indices).expect("mesh");

    // angle 0: the red +z face is the nearest one, and the cyan -z face is behind it
    draw_cube(&win, &shader, &mesh, 0.0);
    let front = win.read_pixel(32, 32).expect("frame");
    assert!(front[0] > 200 && front[1] < 40 && front[2] < 40, "red face in front: {front:?}");

    // angle pi: the -z face turns to the camera: cyan
    draw_cube(&win, &shader, &mesh, std::f32::consts::PI);
    let back = win.read_pixel(32, 32).expect("frame");
    assert!(back[0] < 40 && back[1] > 200 && back[2] > 200, "cyan face in front: {back:?}");

    win.delete_mesh(&mesh);
    win.delete_shader(&shader);
    win.kill();
}
