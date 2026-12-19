//! Screenshot test: the file has the window's size, the rows start at the top, and it shows
//! what was drawn, also when a scene is scaled into the window. It needs a display.
//! Winit allows one event loop per process, so the whole scenario is one test.

use gl_core::{decode_png, GlWindow};

const VS: &str = "#version 330 core\nin vec3 position;\nvoid main() {\n    gl_Position = vec4(position, 1.0);\n}\n";
const FS: &str = "#version 330 core\nout vec4 fragColor;\nvoid main() {\n    fragColor = vec4(1.0, 0.0, 0.0, 1.0);\n}\n";

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn pixel_in(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}

#[test]
fn screenshot_matches_the_window() {
    let mut win = GlWindow::open("screenshot test", 64, 48).expect("open");

    // a red triangle in the upper-left half of the screen; the rest is blue
    let mut vertices: Vec<f32> = Vec::new();
    for p in [[-1.0f32, 1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, -1.0, 0.0]] {
        vertices.extend_from_slice(&p);
        vertices.extend_from_slice(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
    }
    let mesh = win.create_mesh(&vertices, &[0, 1, 2]).expect("mesh");
    let shader = win.create_shader(VS, FS).expect("shader");
    let path = std::env::temp_dir().join(format!("gl-core-window-{}.png", std::process::id()));

    // no scene: the window itself
    win.clear(0.0, 0.0, 1.0, 1.0);
    win.draw(&shader, &mesh, &[]).expect("draw");
    win.screenshot(&path).expect("screenshot");
    let image = decode_png(&std::fs::read(&path).expect("read")).expect("decode");
    assert_eq!((image.width, image.height), (64, 48), "the file has the window's size");
    assert_eq!(pixel_in(&image.rgba, 64, 0, 0), RED, "top-left is the triangle: the rows start at the top");
    assert_eq!(pixel_in(&image.rgba, 64, 63, 47), BLUE, "bottom-right is the background");

    // a scene of 16x12 scaled to the 64x48 window (4x, no border): the same picture, bigger pixels
    win.set_internal(Some((16, 12))).expect("scene");
    win.clear(0.0, 0.0, 1.0, 1.0);
    win.draw(&shader, &mesh, &[]).expect("draw the scene");
    win.screenshot(&path).expect("screenshot of the scene");
    let scaled = decode_png(&std::fs::read(&path).expect("read")).expect("decode");
    let _ = std::fs::remove_file(&path);
    assert_eq!((scaled.width, scaled.height), (64, 48), "the file is the window, not the scene");
    assert_eq!(pixel_in(&scaled.rgba, 64, 0, 0), RED, "the scene's top-left, scaled");
    assert_eq!(pixel_in(&scaled.rgba, 64, 63, 47), BLUE, "the scene's bottom-right, scaled");
    win.set_internal(None).expect("back to the window");
}
