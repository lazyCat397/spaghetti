//! M3 GPU lifecycle test: creation, draws that allocate nothing, update that keeps the buffers,
//! and deletion that really frees the GL objects. Needs a display. One event loop: one test.

use gl_core::{meshes_created, shaders_created, GlWindow, UniformValue};

const VS: &str = "#version 330 core
in vec3 position;
in vec3 color;
uniform float scale;
out vec3 vColor;
void main() {
    gl_Position = vec4(position * scale, 1.0);
    vColor = color;
}";

const FS: &str = "#version 330 core
in vec3 vColor;
out vec4 fragColor;
void main() {
    fragColor = vec4(vColor, 1.0);
}";

#[rustfmt::skip]
const TRIANGLE: [f32; 33] = [
    // position, normal, uv, color
    -0.8, -0.8, 0.0,  0.0, 0.0, 1.0,  0.0, 0.0,  1.0, 0.0, 0.0,
     0.8, -0.8, 0.0,  0.0, 0.0, 1.0,  1.0, 0.0,  0.0, 1.0, 0.0,
     0.0,  0.8, 0.0,  0.0, 0.0, 1.0,  0.5, 1.0,  0.0, 0.0, 1.0,
];

#[test]
fn m3_lifecycle() {
    let mut win = GlWindow::open("m3 lifecycle", 64, 64).expect("open");
    let shader = win.create_shader(VS, FS).expect("shader");
    let mut mesh = win.create_mesh(&TRIANGLE, &[0, 1, 2]).expect("mesh");
    assert!(win.mesh_gl_alive(&mesh));
    assert!(win.shader_gl_alive(&shader));

    // repeated draws allocate nothing
    let (m0, s0) = (meshes_created(), shaders_created());
    let uniforms = [("scale".to_string(), UniformValue::Float(1.0))];
    for _ in 0..1000 {
        win.clear(0.0, 0.0, 0.0, 1.0);
        win.draw(&shader, &mesh, &uniforms).expect("draw");
    }
    assert_eq!((meshes_created(), shaders_created()), (m0, s0), "draw must not create GL objects");

    // update with less or equal data keeps the same buffers
    // position, normal, uv, color for each of the 3 vertices (11 floats each)
    let smaller = [
        0.0, 0.0, 0.0,  0.0, 0.0, 1.0,  0.0, 0.0,  1.0, 1.0, 1.0,
        0.5, 0.0, 0.0,  0.0, 0.0, 1.0,  1.0, 0.0,  1.0, 1.0, 1.0,
        0.0, 0.5, 0.0,  0.0, 0.0, 1.0,  0.5, 1.0,  1.0, 1.0, 1.0,
    ];
    let before = mesh.same_buffers(&mesh);
    win.update_mesh(&mut mesh, &smaller, &[0, 1, 2]).expect("update smaller");
    assert!(before && win.mesh_gl_alive(&mesh));
    let kept = {
        let reference = win.create_mesh(&TRIANGLE, &[0, 1, 2]).expect("reference");
        let same = mesh.same_buffers(&reference);
        win.delete_mesh(&reference);
        same
    };
    assert!(!kept, "a different mesh never shares buffers");

    // the updated geometry is what gets drawn: the new triangle is small, so the corner stays clear
    win.clear(0.0, 0.0, 0.0, 1.0);
    win.draw(&shader, &mesh, &uniforms).expect("draw updated");
    assert_eq!(win.read_pixel(4, 60), Some([0, 0, 0, 255]), "small triangle leaves the corner clear");
    assert!(win.read_pixel(32, 32).unwrap()[0] > 0, "the small triangle still covers the center");

    // deletion frees the GL objects
    win.delete_mesh(&mesh);
    assert!(!win.mesh_gl_alive(&mesh), "buffers and vertex array must be gone");
    win.delete_shader(&shader);
    assert!(!win.shader_gl_alive(&shader), "program must be gone");

    win.kill();
}
