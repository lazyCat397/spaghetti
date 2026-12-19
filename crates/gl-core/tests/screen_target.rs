//! M4b test: the scene drawn into a small render target, then scaled to the window.
//! It needs a display: run it with `xvfb-run` or a desktop session.
//! Winit allows one event loop per process, so the whole scenario is one test.

use gl_core::{GlWindow, Scaling};

const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

#[test]
fn scene_is_scaled_into_the_window() {
    // 300x200 window, 2x2 scene: fit is 100x whole multiple, 200x200, centered at x 50..250
    let mut win = GlWindow::open("screen test", 300, 200).expect("open");
    win.set_internal(Some((2, 2))).expect("render target");

    // the whole scene is red: fit shows it in the middle, with black bars on the sides
    win.clear(1.0, 0.0, 0.0, 1.0);
    win.present();
    assert_eq!(win.read_pixel(10, 100), Some(BLACK), "left border is black");
    assert_eq!(win.read_pixel(100, 100), Some(RED), "scene, left part");
    assert_eq!(win.read_pixel(200, 0), Some(RED), "scene, bottom edge");
    assert_eq!(win.read_pixel(200, 199), Some(RED), "scene, top edge");
    assert_eq!(win.read_pixel(260, 100), Some(BLACK), "right border is black");

    // nearest fills the whole window, so the border goes away
    win.set_scaling(Scaling::Nearest);
    win.clear(1.0, 0.0, 0.0, 1.0);
    win.present();
    assert_eq!(win.read_pixel(10, 100), Some(RED), "nearest fills the left side");
    assert_eq!(win.read_pixel(290, 100), Some(RED), "nearest fills the right side");

    // a frame goes through next_frame: it presents, swaps, and the next frame draws again
    win.set_scaling(Scaling::Fit);
    win.clear(0.0, 0.0, 1.0, 1.0);
    let dt = win.next_frame();
    assert!(dt >= 0.0);
    assert!(win.is_open());
    win.clear(0.0, 0.0, 1.0, 1.0);
    win.present();
    assert_eq!(win.read_pixel(100, 100), Some(BLUE), "after next_frame, blue shows in the scene");

    // None goes back to drawing into the window: the clear reaches the window directly
    win.set_internal(None).expect("back to the window");
    win.clear(0.0, 0.0, 1.0, 1.0);
    assert_eq!(win.read_pixel(10, 100), Some(BLUE), "no scene: the window is the target again");

    // a size that is not allowed by the library is rejected before this point, but a second
    // render target replaces the first one without leaking it
    win.set_internal(Some((4, 4))).expect("second target");
    win.set_internal(Some((8, 8))).expect("third target replaces the second");

    // after kill, the render target is gone with the context and the calls report it
    win.kill();
    assert!(!win.is_open());
    assert!(win.set_internal(Some((2, 2))).is_err(), "closed window");
}
