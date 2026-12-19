//! M5 test: the PS1 look compiles, runs, and changes the color like it should.
//! It needs a display: run it with `xvfb-run` or a desktop session.
//! Winit allows one event loop per process, so the whole scenario is one test.

use gl_core::{GlWindow, CLEAN, PSX};

const VS: &str = "#version 330 core\nin vec3 position;\nvoid main() {\n    gl_Position = vec4(position, 1.0);\n}\n";
const FS: &str = "#version 330 core\nout vec4 fragColor;\nvoid main() {\n    fragColor = vec4(0.5, 0.5, 0.5, 1.0);\n}\n";

#[test]
fn psx_look_quantizes_the_color() {
    let win = GlWindow::open("look test", 64, 64).expect("open");

    // one triangle covering the whole window; each vertex: position, normal, uv, color (11 floats)
    let mut vertices: Vec<f32> = Vec::new();
    for p in [[-1.0f32, -1.0, 0.0], [3.0, -1.0, 0.0], [-1.0, 3.0, 0.0]] {
        vertices.extend_from_slice(&p);
        vertices.extend_from_slice(&[0.0, 0.0, 1.0]);
        vertices.extend_from_slice(&[0.0, 0.0]);
        vertices.extend_from_slice(&[1.0, 1.0, 1.0]);
    }
    let mesh = win.create_mesh(&vertices, &[0, 1, 2]).expect("mesh");

    // no look: 0.5 stays near 128
    let plain = win.create_shader_look(VS, FS, &CLEAN).expect("clean shader");
    win.clear(0.0, 0.0, 0.0, 1.0);
    win.draw(&plain, &mesh, &[]).expect("draw clean");
    let clean = win.read_pixel(32, 32).expect("pixel")[0];
    assert!((127..=128).contains(&clean), "clean 0.5 is about 128, got {clean}");

    // PS1 look: 5 bits per channel. 0.5 falls to 15/31, which is about 123
    let psx = win.create_shader_look(VS, FS, &PSX).expect("psx shader");
    win.clear(0.0, 0.0, 0.0, 1.0);
    win.draw(&psx, &mesh, &[]).expect("draw psx");
    let quantized = win.read_pixel(32, 32).expect("pixel")[0];
    assert!((122..=124).contains(&quantized), "psx 0.5 is about 123, got {quantized}");
    assert!(quantized != clean, "the look must change the color");

    // a shader without a color output is refused with a clear reason
    let no_out = "#version 330 core\nvoid main() {}\n";
    assert!(win.create_shader_look(VS, no_out, &PSX).is_err(), "no out vec4");
}
