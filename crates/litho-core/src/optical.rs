use rayon::prelude::*;

use crate::image_prep::PerceptualGrid;
use crate::types::OpticalParams;

/// Physical lithophane thickness grid in millimeters.
#[derive(Debug, Clone)]
pub struct ThicknessGrid {
    /// Grid columns along the horizontal print axis.
    pub nx: usize,
    /// Grid rows along the vertical print axis.
    pub ny: usize,
    /// Physical width spanned by `nx` columns (`(nx - 1) / px_per_mm`) in millimeters.
    pub total_width_mm: f32,
    /// Physical height spanned by `ny` rows (`(ny - 1) / px_per_mm`) in millimeters.
    pub total_height_mm: f32,
    /// Physical thickness in millimeters, row-major (`j = 0` is bottom `y = 0`).
    pub thickness_mm: Vec<f32>,
}

impl ThicknessGrid {
    /// Returns the physical thickness in millimeters at column `i` and bottom-up row `j`.
    pub fn get(&self, i: usize, j: usize) -> f32 {
        self.thickness_mm[j * self.nx + i]
    }
}

/// Maps a normalized CIE L* perceptual lightness grid into a physical thickness grid
/// using true Beer–Lambert exponential light attenuation inversion, with a smooth
/// linear fallback when `attenuation_mu < 1e-4` mm^-1.
pub fn map_perceptual_to_thickness(
    grid: &PerceptualGrid,
    optical: &OpticalParams,
    px_per_mm: f32,
) -> ThicknessGrid {
    let nx = grid.nx;
    let ny = grid.ny;

    if nx == 0 || ny == 0 {
        return ThicknessGrid {
            nx,
            ny,
            total_width_mm: 0.0,
            total_height_mm: 0.0,
            thickness_mm: Vec::new(),
        };
    }

    let valid_pitch = px_per_mm.is_finite() && px_per_mm > 0.0;
    let total_width_mm = if nx >= 2 && valid_pitch {
        (nx - 1) as f32 / px_per_mm
    } else {
        0.0
    };
    let total_height_mm = if ny >= 2 && valid_pitch {
        (ny - 1) as f32 / px_per_mm
    } else {
        0.0
    };

    let t_min_f32 = optical.t_min_mm.min(optical.t_max_mm);
    let t_max_f32 = optical.t_min_mm.max(optical.t_max_mm);
    let t_min = t_min_f32 as f64;
    let t_max = t_max_f32 as f64;
    let mu = optical.attenuation_mu as f64;
    let linear_fallback = !mu.is_finite() || mu < 1e-4;
    let trans_min = if linear_fallback {
        0.0
    } else {
        (-mu * t_max).exp()
    };
    let trans_max = if linear_fallback {
        0.0
    } else {
        (-mu * t_min).exp()
    };
    let trans_span = trans_max - trans_min;
    let invert = optical.invert;

    let mut thickness_mm = vec![0.0_f32; nx * ny];
    thickness_mm
        .par_chunks_exact_mut(nx)
        .zip(grid.data.par_chunks_exact(nx))
        .for_each(|(out_row, in_row)| {
            for (out, &raw_l) in out_row.iter_mut().zip(in_row.iter()) {
                let clamped_l = if raw_l.is_finite() {
                    raw_l.clamp(0.0, 1.0) as f64
                } else {
                    0.0
                };
                let l = if invert { 1.0 - clamped_l } else { clamped_l };
                let t = if linear_fallback {
                    t_max - l * (t_max - t_min)
                } else {
                    let trans = trans_min + l * trans_span;
                    if trans <= 0.0 {
                        t_max
                    } else {
                        -trans.ln() / mu
                    }
                };
                *out = (t as f32).clamp(t_min_f32, t_max_f32);
            }
        });

    ThicknessGrid {
        nx,
        ny,
        total_width_mm,
        total_height_mm,
        thickness_mm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid_from_values(nx: usize, ny: usize, data: Vec<f32>) -> PerceptualGrid {
        PerceptualGrid { nx, ny, data }
    }

    #[test]
    fn endpoints_map_to_t_min_and_t_max() {
        let grid = grid_from_values(2, 2, vec![0.0, 1.0, 0.0, 1.0]);
        for mu in [1.5_f32, 0.0_f32] {
            let optical = OpticalParams {
                t_min_mm: 0.8,
                t_max_mm: 3.0,
                attenuation_mu: mu,
                invert: false,
            };
            let thickness = map_perceptual_to_thickness(&grid, &optical, 6.0);
            assert!((thickness.get(0, 0) - 3.0).abs() < 1e-5);
            assert!((thickness.get(1, 0) - 0.8).abs() < 1e-5);
        }
    }

    #[test]
    fn beer_lambert_midtone_is_thinner_than_linear_midpoint() {
        let grid = grid_from_values(2, 2, vec![0.5; 4]);
        let optical = OpticalParams {
            t_min_mm: 0.8,
            t_max_mm: 3.0,
            attenuation_mu: 1.5,
            invert: false,
        };
        let thickness = map_perceptual_to_thickness(&grid, &optical, 6.0);
        let linear_mid = 0.5 * (optical.t_min_mm + optical.t_max_mm);
        let t_mid = thickness.get(0, 0);
        assert!(t_mid < linear_mid, "expected {t_mid} < {linear_mid}");

        let t_min = optical.t_min_mm as f64;
        let t_max = optical.t_max_mm as f64;
        let mu = optical.attenuation_mu as f64;
        let expected = -((0.5 * ((-mu * t_max).exp() + (-mu * t_min).exp())).ln() / mu) as f32;
        assert!((t_mid - expected).abs() < 1e-5);
    }

    #[test]
    fn zero_attenuation_limit_is_continuous() {
        let samples = vec![0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0, 0.33];
        let grid = grid_from_values(4, 2, samples);

        let linear = OpticalParams {
            t_min_mm: 0.8,
            t_max_mm: 3.0,
            attenuation_mu: 0.0,
            invert: false,
        };
        let sub_threshold = OpticalParams {
            attenuation_mu: 1e-5,
            ..linear
        };
        let above_threshold = OpticalParams {
            attenuation_mu: 1.0001e-4,
            ..linear
        };

        let t_zero = map_perceptual_to_thickness(&grid, &linear, 6.0);
        let t_sub = map_perceptual_to_thickness(&grid, &sub_threshold, 6.0);
        let t_above = map_perceptual_to_thickness(&grid, &above_threshold, 6.0);

        for (idx, ((&z, &s), &a)) in t_zero
            .thickness_mm
            .iter()
            .zip(t_sub.thickness_mm.iter())
            .zip(t_above.thickness_mm.iter())
            .enumerate()
        {
            assert!(
                (s - z).abs() < 1e-4,
                "sample {idx}: |{s} - {z}| exceeded 1e-4 mm"
            );
            assert!(
                (a - z).abs() < 1e-4,
                "sample {idx}: |{a} - {z}| exceeded 1e-4 mm"
            );
        }
    }

    #[test]
    fn invert_flips_lightness_mapping() {
        let grid = grid_from_values(2, 2, vec![0.0, 1.0, 0.25, 0.75]);
        let optical = OpticalParams {
            t_min_mm: 0.8,
            t_max_mm: 3.0,
            attenuation_mu: 1.5,
            invert: true,
        };
        let thickness = map_perceptual_to_thickness(&grid, &optical, 6.0);
        assert!((thickness.get(0, 0) - 0.8).abs() < 1e-5);
        assert!((thickness.get(1, 0) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn preserves_dimensions_and_bottom_up_row_order() {
        let grid = grid_from_values(3, 2, vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        let optical = OpticalParams::default();
        let thickness = map_perceptual_to_thickness(&grid, &optical, 2.0);
        assert_eq!(thickness.nx, 3);
        assert_eq!(thickness.ny, 2);
        assert!((thickness.total_width_mm - 1.0).abs() < 1e-6);
        assert!((thickness.total_height_mm - 0.5).abs() < 1e-6);
        assert!((thickness.get(1, 0) - optical.t_max_mm).abs() < 1e-5);
        assert!((thickness.get(1, 1) - optical.t_min_mm).abs() < 1e-5);
    }
}
