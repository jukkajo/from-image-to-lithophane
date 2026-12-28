use rayon::prelude::*;

use crate::optical::ThicknessGrid;
use crate::types::{BorderStyle, OpticalParams};

/// Pads a physical-millimeter structural border around `image_thickness` without cropping
/// or overwriting central image pixels.
pub fn apply_physical_border(
    image_thickness: &ThicknessGrid,
    border: &BorderStyle,
    optical: &OpticalParams,
    px_per_mm: f32,
) -> ThicknessGrid {
    let img_nx = image_thickness.nx;
    let img_ny = image_thickness.ny;
    if img_nx == 0 || img_ny == 0 || !px_per_mm.is_finite() || px_per_mm <= 0.0 {
        return image_thickness.clone();
    }

    let delta = 1.0 / px_per_mm;
    let t_max = optical.t_max_mm;

    match *border {
        BorderStyle::Framed { width_mm, ramp_mm } => {
            let pad_x = (width_mm.max(0.0) * px_per_mm).round() as usize;
            let pad_y = pad_x;
            build_padded_frame(
                image_thickness,
                pad_x,
                pad_y,
                pad_y,
                ramp_mm,
                t_max,
                delta,
                px_per_mm,
                0,
                t_max,
            )
        }
        BorderStyle::PedestalBase {
            width_mm,
            ramp_mm,
            base_height_mm,
            base_thickness_mm,
        } => {
            let pad_x = (width_mm.max(0.0) * px_per_mm).round() as usize;
            let pad_top = pad_x;
            let pad_base = (base_height_mm.max(0.0) * px_per_mm).round() as usize;
            let pad_bottom = pad_top.max(pad_base);
            let base_t = t_max.max(base_thickness_mm);
            build_padded_frame(
                image_thickness,
                pad_x,
                pad_bottom,
                pad_top,
                ramp_mm,
                t_max,
                delta,
                px_per_mm,
                pad_base,
                base_t,
            )
        }
        BorderStyle::Frameless { bottom_lip_mm } => {
            let k_lip = ((bottom_lip_mm.max(0.0) * px_per_mm).round() as usize).max(1);
            let new_nx = img_nx;
            let new_ny = img_ny + k_lip;
            let mut thickness_mm = vec![0.0_f32; new_nx * new_ny];

            thickness_mm
                .par_chunks_exact_mut(new_nx)
                .enumerate()
                .for_each(|(j, out_row)| {
                    if j < k_lip {
                        out_row.fill(t_max);
                    } else {
                        let src_row_start = (j - k_lip) * img_nx;
                        out_row.copy_from_slice(
                            &image_thickness.thickness_mm[src_row_start..src_row_start + img_nx],
                        );
                    }
                });

            ThicknessGrid {
                nx: new_nx,
                ny: new_ny,
                total_width_mm: new_nx.saturating_sub(1) as f32 / px_per_mm,
                total_height_mm: new_ny.saturating_sub(1) as f32 / px_per_mm,
                thickness_mm,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_padded_frame(
    image_thickness: &ThicknessGrid,
    pad_x: usize,
    pad_bottom: usize,
    pad_top: usize,
    ramp_mm: f32,
    t_max: f32,
    delta: f32,
    px_per_mm: f32,
    pad_base: usize,
    base_t: f32,
) -> ThicknessGrid {
    let img_nx = image_thickness.nx;
    let img_ny = image_thickness.ny;
    let new_nx = img_nx + 2 * pad_x;
    let new_ny = img_ny + pad_bottom + pad_top;
    let has_ramp = ramp_mm.is_finite() && ramp_mm > 0.0;

    let mut thickness_mm = vec![0.0_f32; new_nx * new_ny];
    thickness_mm
        .par_chunks_exact_mut(new_nx)
        .enumerate()
        .for_each(|(j, out_row)| {
            for (i, cell) in out_row.iter_mut().enumerate() {
                let in_x = i >= pad_x && i < pad_x + img_nx;
                let in_y = j >= pad_bottom && j < pad_bottom + img_ny;

                let t_framed = if !in_x || !in_y {
                    t_max
                } else {
                    let src_i = i - pad_x;
                    let src_j = j - pad_bottom;
                    let t_img = image_thickness.get(src_i, src_j);
                    if !has_ramp {
                        t_img
                    } else {
                        let d_left = if pad_x > 0 {
                            (src_i + 1) as f32 * delta
                        } else {
                            f32::INFINITY
                        };
                        let d_right = if pad_x > 0 {
                            (img_nx - src_i) as f32 * delta
                        } else {
                            f32::INFINITY
                        };
                        let d_bottom = if pad_bottom > 0 {
                            (src_j + 1) as f32 * delta
                        } else {
                            f32::INFINITY
                        };
                        let d_top = if pad_top > 0 {
                            (img_ny - src_j) as f32 * delta
                        } else {
                            f32::INFINITY
                        };
                        let d = d_left.min(d_right).min(d_bottom).min(d_top);
                        if d >= ramp_mm {
                            t_img
                        } else {
                            let alpha = (d / ramp_mm).clamp(0.0, 1.0);
                            (1.0 - alpha) * t_max + alpha * t_img
                        }
                    }
                };

                *cell = if pad_base == 0 {
                    t_framed
                } else if j < pad_base {
                    base_t
                } else if has_ramp {
                    let dy = (j - pad_base + 1) as f32 * delta;
                    if dy < ramp_mm {
                        let alpha = (dy / ramp_mm).clamp(0.0, 1.0);
                        (1.0 - alpha) * base_t + alpha * t_framed
                    } else {
                        t_framed
                    }
                } else {
                    t_framed
                };
            }
        });

    ThicknessGrid {
        nx: new_nx,
        ny: new_ny,
        total_width_mm: new_nx.saturating_sub(1) as f32 / px_per_mm,
        total_height_mm: new_ny.saturating_sub(1) as f32 / px_per_mm,
        thickness_mm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_thickness_grid(nx: usize, ny: usize, px_per_mm: f32) -> ThicknessGrid {
        let mut thickness_mm = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                thickness_mm.push(0.8 + ((i + 3 * j) % 10) as f32 * 0.15);
            }
        }
        ThicknessGrid {
            nx,
            ny,
            total_width_mm: (nx - 1) as f32 / px_per_mm,
            total_height_mm: (ny - 1) as f32 / px_per_mm,
            thickness_mm,
        }
    }

    #[test]
    fn framed_pads_outside_without_cropping_central_samples() {
        let px_per_mm = 4.0;
        let img = sample_thickness_grid(20, 16, px_per_mm);
        let optical = OpticalParams::default();
        let border = BorderStyle::Framed {
            width_mm: 2.0,
            ramp_mm: 1.0,
        };

        let out = apply_physical_border(&img, &border, &optical, px_per_mm);
        let pad = 8; // 2.0 * 4.0
        assert_eq!(out.nx, 20 + 2 * pad);
        assert_eq!(out.ny, 16 + 2 * pad);
        assert!((out.total_width_mm - (out.nx - 1) as f32 / px_per_mm).abs() < 1e-6);
        assert!((out.total_height_mm - (out.ny - 1) as f32 / px_per_mm).abs() < 1e-6);

        // Outer border perimeter equals t_max.
        assert_eq!(out.get(0, 0), optical.t_max_mm);
        assert_eq!(out.get(out.nx - 1, out.ny - 1), optical.t_max_mm);
        assert_eq!(out.get(pad - 1, pad), optical.t_max_mm);

        // Central un-ramped interior (distance >= ramp_mm = 4 cells) is bit-exact untouched.
        for j in 4..(img.ny - 4) {
            for i in 4..(img.nx - 4) {
                assert_eq!(
                    out.get(i + pad, j + pad).to_bits(),
                    img.get(i, j).to_bits(),
                    "central sample ({i}, {j}) changed unexpectedly"
                );
            }
        }

        // First row inside the frame transitions between t_max and image thickness.
        let flat_img = ThicknessGrid {
            nx: 12,
            ny: 12,
            total_width_mm: 11.0 / px_per_mm,
            total_height_mm: 11.0 / px_per_mm,
            thickness_mm: vec![optical.t_min_mm; 144],
        };
        let ramped = apply_physical_border(&flat_img, &border, &optical, px_per_mm);
        let d1 = ramped.get(pad, pad + 6);
        let d2 = ramped.get(pad + 1, pad + 6);
        let d3 = ramped.get(pad + 2, pad + 6);
        let d4 = ramped.get(pad + 3, pad + 6);
        assert!(optical.t_max_mm > d1 && d1 > d2 && d2 > d3 && d3 > d4);
        assert_eq!(d4.to_bits(), optical.t_min_mm.to_bits());
    }

    #[test]
    fn framed_zero_ramp_steps_cleanly_without_nan() {
        let px_per_mm = 4.0;
        let img = sample_thickness_grid(12, 10, px_per_mm);
        let optical = OpticalParams::default();
        let border = BorderStyle::Framed {
            width_mm: 1.5,
            ramp_mm: 0.0,
        };

        let out = apply_physical_border(&img, &border, &optical, px_per_mm);
        assert!(out.thickness_mm.iter().all(|v| v.is_finite()));

        let pad = 6; // 1.5 * 4.0
        for j in 0..img.ny {
            for i in 0..img.nx {
                assert_eq!(out.get(i + pad, j + pad).to_bits(), img.get(i, j).to_bits());
            }
        }
    }

    #[test]
    fn pedestal_base_thickens_bottom_and_ramps_smoothly() {
        let px_per_mm = 4.0;
        let img = sample_thickness_grid(20, 20, px_per_mm);
        let optical = OpticalParams::default();
        let border = BorderStyle::PedestalBase {
            width_mm: 2.0,
            ramp_mm: 1.0,
            base_height_mm: 3.0,
            base_thickness_mm: 4.0,
        };

        let out = apply_physical_border(&img, &border, &optical, px_per_mm);
        let pad_x = 8;
        let pad_top = 8;
        let pad_base = 12; // 3.0 * 4.0 > pad_top (8) -> bottom padding expands to 12
        assert_eq!(out.nx, 20 + 2 * pad_x);
        assert_eq!(out.ny, 20 + pad_base + pad_top);

        // Bottom pedestal band is strictly base_thickness_mm.
        for j in 0..pad_base {
            for i in 0..out.nx {
                assert_eq!(out.get(i, j), 4.0);
            }
        }

        // First row above pedestal (j == pad_base) ramps smoothly from 4.0 toward framed value.
        let just_above = out.get(out.nx / 2, pad_base);
        assert!(just_above < 4.0 && just_above > img.get(img.nx / 2 - pad_x, 0));

        // Central interior remains untouched.
        for j in 4..(img.ny - 4) {
            for i in 4..(img.nx - 4) {
                assert_eq!(
                    out.get(i + pad_x, j + pad_base).to_bits(),
                    img.get(i, j).to_bits()
                );
            }
        }
    }

    #[test]
    fn frameless_enforces_bottom_adhesion_lip_without_side_padding() {
        let px_per_mm = 5.0;
        let img = sample_thickness_grid(14, 10, px_per_mm);
        let optical = OpticalParams::default();
        let border = BorderStyle::Frameless { bottom_lip_mm: 1.2 };

        let out = apply_physical_border(&img, &border, &optical, px_per_mm);
        let k_lip = 6; // round(1.2 * 5.0)
        assert_eq!(out.nx, img.nx);
        assert_eq!(out.ny, img.ny + k_lip);

        for j in 0..k_lip {
            for i in 0..out.nx {
                assert!(out.get(i, j) >= optical.t_max_mm);
            }
        }
        for j in 0..img.ny {
            for i in 0..img.nx {
                assert_eq!(out.get(i, j + k_lip).to_bits(), img.get(i, j).to_bits());
            }
        }
    }
}
