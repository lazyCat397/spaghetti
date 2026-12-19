//! Saving a frame as a PNG. The bytes are RGBA8, rows from the top. The window reads its own
//! pixels (see `GlWindow::screenshot`); this module only writes the file.

use std::path::Path;

/// writes `rgba` (width x height pixels, 4 bytes each, top row first) as an RGBA PNG
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if rgba.len() != (width as usize) * (height as usize) * 4 {
        return Err("the pixel data does not match the size".to_string());
    }
    let file = std::fs::File::create(path).map_err(|e| format!("cannot write \"{}\": {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_png;

    #[test]
    fn a_written_png_reads_back_the_same_pixels() {
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, //
            10, 20, 30, 255, 40, 50, 60, 128, 70, 80, 90, 0,
        ];
        let path = std::env::temp_dir().join(format!("gl-core-shot-{}.png", std::process::id()));
        write_png(&path, 3, 2, &rgba).expect("write");
        let image = decode_png(&std::fs::read(&path).expect("read back")).expect("decode");
        let _ = std::fs::remove_file(&path);
        assert_eq!((image.width, image.height), (3, 2));
        assert_eq!(image.rgba, rgba);
    }

    #[test]
    fn a_wrong_size_is_refused_before_writing() {
        let path = std::env::temp_dir().join("gl-core-never-written.png");
        assert!(write_png(&path, 3, 2, &[0; 5]).is_err());
        assert!(!path.exists());
    }
}
