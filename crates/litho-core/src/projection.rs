/// Normalizes negative zero (`-0.0_f32`) to `+0.0_f32` for bit-exact coordinate parity.
#[inline]
pub fn normalize_zero(v: f32) -> f32 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Computes the vertical Y coordinate in millimeters for grid row `j` (`j = 0` at bottom).
#[inline]
pub fn grid_y_mm(j: usize, ny: usize, height_mm: f32) -> f32 {
    let t = (j as f64) / ((ny - 1) as f64);
    normalize_zero((t * (height_mm as f64)) as f32)
}

/// Computes the horizontal X coordinate in millimeters for flat grid column `i`.
#[inline]
pub fn grid_x_mm(i: usize, nx: usize, width_mm: f32) -> f32 {
    let t = (i as f64) / ((nx - 1) as f64);
    normalize_zero((t * (width_mm as f64)) as f32)
}

/// Projects a front-surface grid vertex `(i, j)` onto a planar (`Z = t_mm`) lithophane.
#[inline]
pub fn project_flat_front(
    i: usize,
    j: usize,
    nx: usize,
    ny: usize,
    width_mm: f32,
    height_mm: f32,
    t_mm: f32,
) -> [f32; 3] {
    [
        grid_x_mm(i, nx, width_mm),
        grid_y_mm(j, ny, height_mm),
        normalize_zero(t_mm),
    ]
}

/// Projects a back-perimeter vertex `(i, j)` onto the planar back face (`Z = 0.0`).
#[inline]
pub fn project_flat_back(
    i: usize,
    j: usize,
    nx: usize,
    ny: usize,
    width_mm: f32,
    height_mm: f32,
) -> [f32; 3] {
    [grid_x_mm(i, nx, width_mm), grid_y_mm(j, ny, height_mm), 0.0]
}

/// Returns the center vertex `(W/2, H/2, 0.0)` for the flat back perimeter fan.
#[inline]
pub fn project_flat_back_center(width_mm: f32, height_mm: f32) -> [f32; 3] {
    [
        normalize_zero(((width_mm as f64) * 0.5) as f32),
        normalize_zero(((height_mm as f64) * 0.5) as f32),
        0.0,
    ]
}

/// Computes the azimuth angle in radians for column `i` in `Arc` projection (`[-span/2, +span/2]`).
#[inline]
pub fn arc_angle_rad(i: usize, nx: usize, angle_deg: f32) -> f64 {
    ((i as f64) / ((nx - 1) as f64) - 0.5) * (angle_deg as f64).to_radians()
}

/// Computes the azimuth angle in radians for column `i` in closed `Cylinder` projection (`[0, 2*pi)`).
#[inline]
pub fn cylinder_angle_rad(i: usize, nx: usize) -> f64 {
    2.0 * std::f64::consts::PI * (i as f64) / (nx as f64)
}

/// Projects cylindrical polar coordinates `(theta_rad, y_mm, radius_mm)` into 3D space.
#[inline]
pub fn project_radial(theta_rad: f64, y_mm: f32, radius_mm: f64) -> [f32; 3] {
    [
        normalize_zero((radius_mm * theta_rad.sin()) as f32),
        normalize_zero(y_mm),
        normalize_zero((radius_mm * theta_rad.cos()) as f32),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_zero_clears_negative_zero_sign_bit() {
        let neg_zero = -0.0_f32;
        assert_eq!(neg_zero.to_bits(), 0x8000_0000);
        assert_eq!(normalize_zero(neg_zero).to_bits(), 0);
        assert_eq!(normalize_zero(3.25), 3.25);
    }

    #[test]
    fn flat_projection_maps_corners_and_center() {
        let front = project_flat_front(4, 2, 5, 3, 100.0, 50.0, 2.5);
        assert_eq!(front, [100.0, 50.0, 2.5]);
        let back = project_flat_back(0, 0, 5, 3, 100.0, 50.0);
        assert_eq!(back, [0.0, 0.0, 0.0]);
        let center = project_flat_back_center(100.0, 50.0);
        assert_eq!(center, [50.0, 25.0, 0.0]);
    }

    #[test]
    fn arc_and_cylinder_radial_projections_are_symmetric_and_consistent() {
        let theta_left = arc_angle_rad(0, 5, 60.0);
        let theta_mid = arc_angle_rad(2, 5, 60.0);
        let theta_right = arc_angle_rad(4, 5, 60.0);
        assert!((theta_left + theta_right).abs() < 1e-12);
        assert!(theta_mid.abs() < 1e-12);

        let p_back = project_radial(theta_mid, 10.0, 50.0);
        let p_front = project_radial(theta_mid, 10.0, 52.5);
        assert_eq!(p_back, [0.0, 10.0, 50.0]);
        assert_eq!(p_front, [0.0, 10.0, 52.5]);

        let cyl_0 = cylinder_angle_rad(0, 8);
        let cyl_q = cylinder_angle_rad(2, 8);
        assert!(cyl_0.abs() < 1e-12);
        assert!((cyl_q - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }
}
