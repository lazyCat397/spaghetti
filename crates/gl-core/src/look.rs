//! The PS1 look, as a source transform. The user's shader is wrapped, not rewritten:
//! its `main` becomes `psx_main`, and a new `main` calls it and then changes the result.
//! The transform is text only, so it is tested here without a GPU.

/// the visual effects of the old consoles, each one optional
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// vertices are rounded onto the grid of the internal pixels: the geometry jitters
    pub snap: bool,
    /// texture coordinates are not corrected for perspective (no noperspective = affine)
    pub affine: bool,
    /// bits per color channel, 0 (off) to 8. the PS1 used 5 (15-bit color)
    pub color_bits: u32,
    /// the snap grid, in pixels per axis. 0 uses the scene's internal size
    pub grid: u32,
}

/// the PS1 look: snap, affine texturing and 5 bits per channel
pub const PSX: Look = Look { snap: true, affine: true, color_bits: 5, grid: 0 };

/// no effect: the shaders go through unchanged
pub const CLEAN: Look = Look { snap: false, affine: false, color_bits: 0, grid: 0 };

/// wraps the vertex and fragment sources. `size` is the grid of the snap: the internal size
pub fn apply(vertex: &str, fragment: &str, look: &Look, size: (u32, u32)) -> Result<(String, String), String> {
    if look.color_bits > 8 {
        return Err("colorBits must be from 0 (off) to 8".to_string());
    }
    if look.grid > 4096 {
        return Err("grid must be from 0 (the scene size) to 4096".to_string());
    }
    // the grid is the internal size unless the look sets one
    let grid = if look.grid > 0 { (look.grid, look.grid) } else { size };
    Ok((vertex_source(vertex, look, grid)?, fragment_source(fragment, look)?))
}

fn vertex_source(src: &str, look: &Look, grid_size: (u32, u32)) -> Result<String, String> {
    if !look.snap && !look.affine {
        return Ok(src.to_string());
    }
    let mut out = if look.affine { mark_varyings(src, "out ") } else { src.to_string() };
    out = rename_main(&out, "vertex")?;
    out.push_str("\nvoid main() {\n    psx_main();\n");
    if look.snap {
        // the clip position is rounded to the pixel grid of the internal size
        let (w, h) = (grid_size.0.max(1) as f64, grid_size.1.max(1) as f64);
        out.push_str(&format!(
            "    vec2 grid = vec2({w:.1}, {h:.1}) * 0.5;\n    vec2 ndc = gl_Position.xy / gl_Position.w;\n    gl_Position.xy = floor(ndc * grid) / grid * gl_Position.w;\n"
        ));
    }
    out.push_str("}\n");
    Ok(out)
}

fn fragment_source(src: &str, look: &Look) -> Result<String, String> {
    if look.color_bits == 0 && !look.affine {
        return Ok(src.to_string());
    }
    let mut out = if look.affine { mark_varyings(src, "in ") } else { src.to_string() };
    if look.color_bits == 0 {
        return Ok(out);
    }
    let name = output_name(&out)?;
    out = rename_main(&out, "fragment")?;
    let levels = ((1u32 << look.color_bits) - 1) as f64;
    out.push_str(&format!(
        "\nvoid main() {{\n    psx_main();\n    {name}.rgb = floor({name}.rgb * {levels:.1}) / {levels:.1};\n}}\n"
    ));
    Ok(out)
}

// marks the interpolated values (lines that start with `prefix`) as noperspective
fn mark_varyings(src: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(src.len() + 64);
    for line in src.split_inclusive('\n') {
        let indent = line.len() - line.trim_start().len();
        let rest = &line[indent..];
        if rest.starts_with(prefix) {
            out.push_str(&line[..indent]);
            out.push_str("noperspective ");
            out.push_str(rest);
        } else {
            out.push_str(line);
        }
    }
    out
}

// the user's main is renamed, so the wrapper can be the only main. there must be exactly one
fn rename_main(src: &str, which: &str) -> Result<String, String> {
    match src.matches("void main()").count() {
        1 => Ok(src.replacen("void main()", "void psx_main()", 1)),
        _ => Err(format!("the {which} shader must have exactly one 'void main()'")),
    }
}

// the name of the color output: the first line `out vec4 name;`
fn output_name(src: &str) -> Result<String, String> {
    for line in src.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("out vec4 ") {
            if let Some(name) = rest.strip_suffix(';') {
                let name = name.trim();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Ok(name.to_string());
                }
            }
        }
    }
    Err("the fragment shader needs a color output: 'out vec4 name;'".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VS: &str = "#version 330 core\nin vec3 position;\nout vec2 vUv;\nvoid main() {\n    gl_Position = vec4(position, 1.0);\n    vUv = position.xy;\n}\n";
    const FS: &str = "#version 330 core\nin vec2 vUv;\nout vec4 fragColor;\nvoid main() {\n    fragColor = vec4(vUv, 0.0, 1.0);\n}\n";

    #[test]
    fn clean_look_changes_nothing() {
        let (vs, fs) = apply(VS, FS, &CLEAN, (160, 120)).unwrap();
        assert_eq!(vs, VS);
        assert_eq!(fs, FS);
    }

    #[test]
    fn psx_wraps_both_mains_and_marks_the_varyings() {
        let (vs, fs) = apply(VS, FS, &PSX, (160, 120)).unwrap();
        assert!(vs.contains("void psx_main()"));
        assert!(vs.contains("noperspective out vec2 vUv;"));
        assert!(vs.contains("grid = vec2(160.0, 120.0) * 0.5"));
        assert!(vs.contains("gl_Position.xy = floor(ndc * grid) / grid * gl_Position.w;"));
        assert!(fs.contains("void psx_main()"));
        assert!(fs.contains("noperspective in vec2 vUv;"));
        assert!(fs.contains("fragColor.rgb = floor(fragColor.rgb * 31.0) / 31.0;"));
    }

    #[test]
    fn attributes_are_not_marked() {
        let (vs, _) = apply(VS, FS, &PSX, (160, 120)).unwrap();
        assert!(vs.contains("in vec3 position;"), "attribute stays plain");
        assert!(!vs.contains("noperspective in"));
    }

    #[test]
    fn color_bits_set_the_levels() {
        let eight = Look { snap: false, affine: false, color_bits: 8, grid: 0 };
        let (_, fs) = apply(VS, FS, &eight, (1, 1)).unwrap();
        assert!(fs.contains("* 255.0) / 255.0"));
    }

    #[test]
    fn grid_overrides_the_scene_size() {
        let coarse = Look { grid: 16, ..PSX };
        let (vs, _) = apply(VS, FS, &coarse, (640, 480)).unwrap();
        assert!(vs.contains("grid = vec2(16.0, 16.0) * 0.5"), "the look's grid wins over the scene");
        let (vs, _) = apply(VS, FS, &PSX, (640, 480)).unwrap();
        assert!(vs.contains("grid = vec2(640.0, 480.0) * 0.5"), "grid 0 uses the scene size");
        let huge = Look { grid: 5000, ..PSX };
        assert!(apply(VS, FS, &huge, (1, 1)).is_err(), "grid above 4096");
    }

    #[test]
    fn errors_are_clear() {
        let no_out = "#version 330 core\nvoid main() {}\n";
        assert!(apply(VS, no_out, &PSX, (1, 1)).is_err(), "fragment without out vec4");
        assert!(apply(VS, no_out, &CLEAN, (1, 1)).is_ok(), "clean look does not need the output");
        let two = "void main() {}\nvoid main() {}\n";
        assert!(apply(two, FS, &PSX, (1, 1)).is_err(), "two mains");
        let too_many = Look { snap: true, affine: true, color_bits: 9, grid: 0 };
        assert!(apply(VS, FS, &too_many, (1, 1)).is_err(), "colorBits above 8");
    }
}
