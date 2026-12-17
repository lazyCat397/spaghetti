//! 4x4 transforms for `attach #gl`. Same convention as OpenGL and GLSL: column-major storage
//! (element `m[col * 4 + row]`), column vectors, right-handed coordinates, angles in radians.
//! `multiply(a, b)` is `a * b`: applied to a point, `b` happens first.

pub type Mat = [f32; 16];

pub fn identity() -> Mat {
    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]
}

pub fn multiply(a: &Mat, b: &Mat) -> Mat {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    out
}

pub fn translate(x: f32, y: f32, z: f32) -> Mat {
    let mut m = identity();
    m[12] = x;
    m[13] = y;
    m[14] = z;
    m
}

/// rotation about the x axis: y goes towards z
pub fn rotate_x(angle: f32) -> Mat {
    let (s, c) = angle.sin_cos();
    [1.0, 0.0, 0.0, 0.0, 0.0, c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0]
}

/// rotation about the y axis: z goes towards x
pub fn rotate_y(angle: f32) -> Mat {
    let (s, c) = angle.sin_cos();
    [c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0]
}

/// rotation about the z axis: x goes towards y
pub fn rotate_z(angle: f32) -> Mat {
    let (s, c) = angle.sin_cos();
    [c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]
}

/// perspective projection: fov_y in radians; the eye looks down -z; depth goes to [-1, 1]
pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat {
    let f = 1.0 / (fov_y / 2.0).tan();
    [
        f / aspect, 0.0, 0.0, 0.0,
        0.0, f, 0.0, 0.0,
        0.0, 0.0, (far + near) / (near - far), -1.0,
        0.0, 0.0, 2.0 * far * near / (near - far), 0.0,
    ]
}

/// m * v for a homogeneous point
pub fn transform(m: &Mat, v: [f32; 4]) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for (row, slot) in out.iter_mut().enumerate() {
        *slot = (0..4).map(|k| m[k * 4 + row] * v[k]).sum();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn identity_is_neutral_for_multiply() {
        let r = rotate_y(0.7);
        assert_eq!(multiply(&identity(), &r), r);
        assert_eq!(multiply(&r, &identity()), r);
    }

    #[test]
    fn rotate_y_quarter_turn_sends_x_to_minus_z() {
        let p = transform(&rotate_y(std::f32::consts::FRAC_PI_2), [1.0, 0.0, 0.0, 1.0]);
        assert!(close(p, [0.0, 0.0, -1.0, 1.0]), "{p:?}");
    }

    #[test]
    fn rotate_x_quarter_turn_sends_y_to_z() {
        let p = transform(&rotate_x(std::f32::consts::FRAC_PI_2), [0.0, 1.0, 0.0, 1.0]);
        assert!(close(p, [0.0, 0.0, 1.0, 1.0]), "{p:?}");
    }

    #[test]
    fn rotate_z_quarter_turn_sends_x_to_y() {
        let p = transform(&rotate_z(std::f32::consts::FRAC_PI_2), [1.0, 0.0, 0.0, 1.0]);
        assert!(close(p, [0.0, 1.0, 0.0, 1.0]), "{p:?}");
    }

    #[test]
    fn translate_moves_a_point() {
        let p = transform(&translate(1.0, 2.0, -5.0), [0.5, 0.0, 0.0, 1.0]);
        assert!(close(p, [1.5, 2.0, -5.0, 1.0]), "{p:?}");
    }

    #[test]
    fn multiply_applies_the_right_operand_first() {
        // (T * R) p == T (R p)
        let t = translate(0.0, 0.0, -5.0);
        let r = rotate_y(std::f32::consts::FRAC_PI_2);
        let p = [1.0, 0.0, 0.0, 1.0];
        let combined = transform(&multiply(&t, &r), p);
        let stepwise = transform(&t, transform(&r, p));
        assert!(close(combined, stepwise), "{combined:?} vs {stepwise:?}");
    }

    #[test]
    fn perspective_maps_near_and_far_planes_to_minus_one_and_one() {
        let (near, far) = (0.1, 100.0);
        let m = perspective(1.0, 1.0, near, far);
        let at_near = transform(&m, [0.0, 0.0, -near, 1.0]);
        let at_far = transform(&m, [0.0, 0.0, -far, 1.0]);
        assert!((at_near[2] / at_near[3] + 1.0).abs() < 1e-4, "near: {at_near:?}");
        assert!((at_far[2] / at_far[3] - 1.0).abs() < 1e-4, "far: {at_far:?}");
    }

    #[test]
    fn perspective_shrinks_farther_points() {
        let m = perspective(1.0, 1.0, 0.1, 100.0);
        let near_x = transform(&m, [1.0, 0.0, -2.0, 1.0]);
        let far_x = transform(&m, [1.0, 0.0, -20.0, 1.0]);
        assert!(near_x[0] / near_x[3] > far_x[0] / far_x[3], "a farther point must be smaller on screen");
    }

    #[test]
    fn perspective_fov_sets_the_edge_of_the_view() {
        // at fov 90 degrees, a point at x = z is exactly on the right edge (ndc x = 1)
        let m = perspective(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 100.0);
        let p = transform(&m, [2.0, 0.0, -2.0, 1.0]);
        assert!((p[0] / p[3] - 1.0).abs() < 1e-5, "{p:?}");
    }
}
