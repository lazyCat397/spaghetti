//! Textures (M4): decoding a PNG into RGBA8, uploading it to the GPU, and freeing it.
//! The PNG reader is the same crate the `ui` uses (pure Rust, only PNG for now).

use glow::HasContext;
use png::{ColorType, Decoder, Transformations};

use crate::window::GlWindow;

/// the largest side accepted for a texture: keeps a bad file from eating the GPU memory
const MAX_SIDE: u32 = 8192;

/// a decoded image: width x height pixels, 4 bytes each (red, green, blue, alpha), top row first
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// how a texture is sampled when it is drawn bigger or smaller than its pixels.
/// Nearest keeps the texels sharp (retro and pixel art); Linear blends neighbouring texels.
/// there are no mipmaps: a large texture drawn small can shimmer
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Nearest,
    Linear,
}

/// a texture on the GPU. freed with `GlWindow::delete_texture`
pub struct GpuTexture {
    pub tex: glow::Texture,
    pub width: u32,
    pub height: u32,
}

/// decodes PNG bytes into RGBA8. grayscale and RGB get full alpha; 16-bit channels are reduced
pub fn decode_png(bytes: &[u8]) -> Result<Image, String> {
    let mut decoder = Decoder::new(bytes);
    decoder.set_transformations(Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("not a readable PNG: {e}"))?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!("the image is {width}x{height}: each side must be between 1 and {MAX_SIDE}"));
    }
    let mut buffer = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buffer).map_err(|e| format!("broken PNG: {e}"))?;
    let data = &buffer[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        ColorType::Rgba => data.to_vec(),
        ColorType::Rgb => data.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        ColorType::GrayscaleAlpha => data.chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        ColorType::Indexed => return Err("indexed PNG was not expanded".to_string()),
    };
    Ok(Image { width: info.width, height: info.height, rgba })
}

impl GlWindow {
    /// uploads an image as an RGBA texture with the given filter; edges are clamped
    pub fn create_texture(&self, image: &Image, filter: Filter) -> Result<GpuTexture, String> {
        let gl = self.gl().ok_or("the window is closed")?;
        unsafe {
            let tex = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            let gl_filter = (match filter {
                Filter::Nearest => glow::NEAREST,
                Filter::Linear => glow::LINEAR,
            }) as i32;
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, gl_filter);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, gl_filter);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                image.width as i32,
                image.height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(image.rgba.as_slice())),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            Ok(GpuTexture { tex, width: image.width, height: image.height })
        }
    }

    /// frees a texture's GL object. call it while the window is still open
    pub fn delete_texture(&self, texture: &GpuTexture) {
        if let Some(gl) = self.gl() {
            unsafe { gl.delete_texture(texture.tex) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::decode_png;

    // a 2x1 RGB image: one red pixel, one blue pixel
    fn tiny_png() -> Vec<u8> {
        fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
            let mut out = (data.len() as u32).to_be_bytes().to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let mut crc_input = kind.to_vec();
            crc_input.extend_from_slice(data);
            out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
            out
        }
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in bytes {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            !crc
        }
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&2u32.to_be_bytes());
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 bits, RGB
        // stored deflate block: header 0x01, then LEN, NLEN, raw data
        let raw = [0u8, 255, 0, 0, 0, 0, 255]; // filter byte, red, blue
        let mut idat = vec![0x78, 0x01, 0x01];
        idat.extend_from_slice(&(raw.len() as u16).to_le_bytes());
        idat.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
        idat.extend_from_slice(&raw);
        let adler = {
            let (mut a, mut b) = (1u32, 0u32);
            for &x in &raw {
                a = (a + x as u32) % 65521;
                b = (b + a) % 65521;
            }
            (b << 16) | a
        };
        idat.extend_from_slice(&adler.to_be_bytes());
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &ihdr));
        png.extend(chunk(b"IDAT", &idat));
        png.extend(chunk(b"IEND", &[]));
        png
    }

    #[test]
    fn decodes_rgb_into_rgba() {
        let img = decode_png(&tiny_png()).expect("decode");
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(img.rgba, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(decode_png(b"not a png").is_err());
    }
}
