//! The internal resolution of a window: the scene is drawn at a small size into a render
//! target, then scaled to the window with sharp pixels. This module is the pure part: the
//! rules for the size and for the rectangle the scene lands in. No GPU here.

/// how the scene is scaled to the window
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scaling {
    /// fills the window with nearest-neighbour sampling (pixels may come out uneven)
    Nearest,
    /// fills the window with linear filtering (blurry, not pixel-art)
    Linear,
    /// the largest whole multiple of the internal size that fits, centered, with a black border.
    /// every pixel has the same size: the default
    Fit,
}

impl Scaling {
    /// the name the program uses: "nearest", "linear" or "fit"
    pub fn from_name(name: &str) -> Option<Scaling> {
        match name {
            "nearest" => Some(Scaling::Nearest),
            "linear" => Some(Scaling::Linear),
            "fit" => Some(Scaling::Fit),
            _ => None,
        }
    }
}

/// the largest side of an internal size. 4096 x 4096 RGBA is 64 MB of color
pub const MAX_SIDE: i64 = 4096;

/// true when a width and a height can be a render target
pub fn valid_size(width: i64, height: i64) -> bool {
    (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height)
}

/// where the internal frame lands inside a window of `window` pixels, as (x0, y0, x1, y1) with
/// the origin at the bottom-left corner, like GL. Nearest and linear fill the whole window.
/// Fit keeps the pixels square: it takes the largest whole multiple that fits, and centers it.
/// If the window is smaller than the internal size, fit still draws at 1x, cropped by the window.
pub fn destination(internal: (u32, u32), window: (u32, u32), scaling: Scaling) -> (i32, i32, i32, i32) {
    let (iw, ih) = (internal.0 as i64, internal.1 as i64);
    let (ww, wh) = (window.0 as i64, window.1 as i64);
    match scaling {
        Scaling::Nearest | Scaling::Linear => (0, 0, ww as i32, wh as i32),
        Scaling::Fit => {
            let k = (ww / iw).min(wh / ih).max(1);
            let (dw, dh) = (iw * k, ih * k);
            let x0 = (ww - dw) / 2;
            let y0 = (wh - dh) / 2;
            (x0 as i32, y0 as i32, (x0 + dw) as i32, (y0 + dh) as i32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_program_names() {
        assert_eq!(Scaling::from_name("fit"), Some(Scaling::Fit));
        assert_eq!(Scaling::from_name("nearest"), Some(Scaling::Nearest));
        assert_eq!(Scaling::from_name("linear"), Some(Scaling::Linear));
        assert_eq!(Scaling::from_name("sharp"), None);
        assert_eq!(Scaling::from_name("FIT"), None);
    }

    #[test]
    fn sizes_must_be_between_one_and_the_limit() {
        assert!(valid_size(1, 1));
        assert!(valid_size(160, 120));
        assert!(valid_size(4096, 4096));
        assert!(!valid_size(0, 120));
        assert!(!valid_size(160, 0));
        assert!(!valid_size(4097, 120));
        assert!(!valid_size(-1, 10));
    }

    #[test]
    fn nearest_and_linear_fill_the_window() {
        assert_eq!(destination((160, 120), (637, 470), Scaling::Nearest), (0, 0, 637, 470));
        assert_eq!(destination((160, 120), (637, 470), Scaling::Linear), (0, 0, 637, 470));
    }

    #[test]
    fn fit_uses_a_whole_multiple_and_centers_it() {
        // 640x480 over 160x120 is exactly 4x: no border
        assert_eq!(destination((160, 120), (640, 480), Scaling::Fit), (0, 0, 640, 480));
        // 637x470: the limit is 470/120 = 3, so 480x360, centered with a border of 78 and 55
        assert_eq!(destination((160, 120), (637, 470), Scaling::Fit), (78, 55, 558, 415));
        // 700x500: 4x fits (640x480), centered
        assert_eq!(destination((160, 120), (700, 500), Scaling::Fit), (30, 10, 670, 490));
    }

    #[test]
    fn fit_never_goes_below_one_to_one() {
        // a window smaller than the scene: 1x, centered, cropped by the window
        assert_eq!(destination((160, 120), (100, 80), Scaling::Fit), (-30, -20, 130, 100));
    }
}
