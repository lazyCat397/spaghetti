//! M1 GPU test: a colored triangle, drawn with a uniform, read back from the frame.
//! Needs a display (xvfb-run or a desktop session). One event loop per process: one test.

use gl_core::{GlWindow, UniformValue};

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

#[test]
fn m1_colored_triangle_with_uniform() {
    let mut win = GlWindow::open("m1 triangle", 64, 64).expect("open");
    let shader = win.create_shader(VS, FS).expect("shader");
    assert_eq!(shader.uniforms.len(), 1, "scale is the only uniform");

    // position (x, y, z), normal (x, y, z), uv (u, v), color (r, g, b): red bottom-left,
    // green bottom-right, blue apex
    #[rustfmt::skip]
    let vertices = [
        -0.8, -0.8, 0.0,  0.0, 0.0, 1.0,  0.0, 0.0,  1.0, 0.0, 0.0,
         0.8, -0.8, 0.0,  0.0, 0.0, 1.0,  1.0, 0.0,  0.0, 1.0, 0.0,
         0.0,  0.8, 0.0,  0.0, 0.0, 1.0,  0.5, 1.0,  0.0, 0.0, 1.0,
    ];
    let indices = [0u32, 1, 2];
    let mesh = win.create_mesh(&vertices, &indices).expect("mesh");

    win.clear(0.0, 0.0, 0.0, 1.0);
    win.draw(&shader, &mesh, &[("scale".to_string(), UniformValue::Float(1.0))]).expect("draw");

    // the center of the triangle sits at barycentric weights 0.25 / 0.25 / 0.5 (red, green, blue)
    let center = win.read_pixel(32, 32).expect("frame");
    assert!((center[0] as i32 - 64).abs() <= 8, "red at center: {center:?}");
    assert!((center[1] as i32 - 64).abs() <= 8, "green at center: {center:?}");
    assert!((center[2] as i32 - 128).abs() <= 8, "blue at center: {center:?}");

    // a corner outside the triangle keeps the clear color
    assert_eq!(win.read_pixel(1, 62), Some([0, 0, 0, 255]), "outside is the clear color");

    // the uniform changes the result: scale 0.5 shrinks the triangle, the corner is now clear
    win.clear(0.0, 0.0, 0.0, 1.0);
    win.draw(&shader, &mesh, &[("scale".to_string(), UniformValue::Float(0.5))]).expect("draw");
    assert_eq!(win.read_pixel(4, 60), Some([0, 0, 0, 255]), "shrunk triangle leaves the corner clear");

    win.delete_mesh(&mesh);
    win.delete_shader(&shader);
    win.kill();
}
