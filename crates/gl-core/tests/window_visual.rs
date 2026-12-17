//! M0 window test. It needs a display: run it with `xvfb-run` or a desktop session.
//! Winit allows one event loop per process, so the whole lifecycle is one test.

use gl_core::GlWindow;

#[test]
fn m0_window_lifecycle() {
    // open, clear, read back: the color must be the one we cleared with
    let mut win = GlWindow::open("m0 test", 64, 64).expect("open");
    assert!(win.is_open());
    win.clear(1.0, 0.0, 0.0, 1.0);
    assert_eq!(win.read_pixel(32, 32), Some([255, 0, 0, 255]), "red");
    win.clear(0.0, 0.0, 1.0, 1.0);
    assert_eq!(win.read_pixel(32, 32), Some([0, 0, 255, 255]), "blue");

    // next_frame presents the frame, keeps the window open, and gives the elapsed time
    let dt = win.next_frame();
    assert!(dt >= 0.0);
    assert!(win.is_open());

    // kill closes the window and drops the context
    win.kill();
    assert!(!win.is_open());
    assert_eq!(win.read_pixel(0, 0), None);
}
