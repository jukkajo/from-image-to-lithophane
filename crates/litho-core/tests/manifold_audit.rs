use std::collections::{HashMap, HashSet};
use std::time::Instant;

use image::{Rgba, RgbaImage};
use litho_core::{
    apply_physical_border, build_lithophane_mesh, map_perceptual_to_thickness,
    prepare_perceptual_grid, verify_manifold, write_binary_stl, BorderStyle, ImagePrepParams,
    IndexedMesh, LithoParams, OpticalParams, ShapeProjection,
};

type PosKey = [u32; 3];

fn make_linear_gradient(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    let denom_x = (w.saturating_sub(1)).max(1);
    let denom_y = (h.saturating_sub(1)).max(1);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let gx = (x * 255) / denom_x;
        let gy = (y * 255) / denom_y;
        let luma = ((gx + gy) / 2) as u8;
        *px = Rgba([luma, luma, luma, 255]);
    }
    img
}

fn make_checkerboard(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let luma = if (x + y) % 2 == 0 { 255 } else { 0 };
        *px = Rgba([luma, luma, luma, 255]);
    }
    img
}

fn make_single_pixel_white_spike(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255]));
    img.put_pixel(w / 2, h / 2, Rgba([255, 255, 255, 255]));
    img
}

#[inline]
fn read_f32_le(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes.try_into().expect("4-byte f32 slice"))
}

#[inline]
fn read_vec3_le(bytes: &[u8]) -> [f32; 3] {
    [
        read_f32_le(&bytes[0..4]),
        read_f32_le(&bytes[4..8]),
        read_f32_le(&bytes[8..12]),
    ]
}

#[inline]
fn pos_key(p: [f32; 3]) -> PosKey {
    [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()]
}

#[inline]
fn to_f64(p: [f32; 3]) -> [f64; 3] {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}

#[inline]
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn audit_raw_binary_stl(stl_bytes: &[u8], expected_tris: usize, label: &str) {
    assert_eq!(
        stl_bytes.len(),
        84 + 50 * expected_tris,
        "[{label}] raw STL byte size mismatch"
    );

    let header_tri_count = u32::from_le_bytes(stl_bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(
        header_tri_count, expected_tris,
        "[{label}] STL header triangle count mismatch"
    );

    let neg_zero_bits = (-0.0_f32).to_bits();
    let edge_cap = expected_tris.saturating_mul(3).saturating_div(2).max(16);
    let mut edges: HashMap<(PosKey, PosKey), (u32, u32)> = HashMap::with_capacity(edge_cap);
    let mut signed_volume_6 = 0.0_f64;

    for tri_idx in 0..expected_tris {
        let rec = &stl_bytes[84 + tri_idx * 50..84 + (tri_idx + 1) * 50];
        let normal = read_vec3_le(&rec[0..12]);
        let v0 = read_vec3_le(&rec[12..24]);
        let v1 = read_vec3_le(&rec[24..36]);
        let v2 = read_vec3_le(&rec[36..48]);

        for vec in [normal, v0, v1, v2] {
            for c in vec {
                assert!(
                    c.is_finite(),
                    "[{label}] non-finite float in triangle {tri_idx}"
                );
                assert_ne!(
                    c.to_bits(),
                    neg_zero_bits,
                    "[{label}] -0.0 bit pattern leaked into triangle {tri_idx}"
                );
            }
        }

        let d0 = to_f64(v0);
        let d1 = to_f64(v1);
        let d2 = to_f64(v2);

        signed_volume_6 += dot(d0, cross(d1, d2));
        let tri_cross = cross(sub(d1, d0), sub(d2, d0));
        let area = 0.5 * dot(tri_cross, tri_cross).sqrt();
        assert!(
            area > 1e-9,
            "[{label}] degenerate triangle {tri_idx} with area {area}"
        );

        let k0 = pos_key(v0);
        let k1 = pos_key(v1);
        let k2 = pos_key(v2);

        for (a, b) in [(k0, k1), (k1, k2), (k2, k0)] {
            assert_ne!(a, b, "[{label}] zero-length edge in triangle {tri_idx}");
            if a < b {
                edges.entry((a, b)).or_insert((0, 0)).0 += 1;
            } else {
                edges.entry((b, a)).or_insert((0, 0)).1 += 1;
            }
        }
    }

    let mut open_edges = 0usize;
    let mut non_manifold_edges = 0usize;
    for (fwd, bwd) in edges.into_values() {
        let total = fwd + bwd;
        if total == 1 {
            open_edges += 1;
        } else if fwd != 1 || bwd != 1 {
            non_manifold_edges += 1;
        }
    }

    assert_eq!(
        open_edges, 0,
        "[{label}] raw STL soup has {open_edges} open edges"
    );
    assert_eq!(
        non_manifold_edges, 0,
        "[{label}] raw STL soup has {non_manifold_edges} non-manifold edges"
    );
    assert!(
        signed_volume_6 / 6.0 > 0.0,
        "[{label}] raw STL signed volume is not positive: {}",
        signed_volume_6 / 6.0
    );
}

struct UniqueEdge {
    ak: PosKey,
    bk: PosKey,
    a: [f64; 3],
    b: [f64; 3],
    min: [f64; 3],
    max: [f64; 3],
}

fn assert_no_flat_t_junctions(mesh: &IndexedMesh, width_mm: f32, height_mm: f32, label: &str) {
    let mut unique_edge_keys: HashSet<(PosKey, PosKey)> = HashSet::new();
    let mut unique_edges: Vec<UniqueEdge> = Vec::new();

    for &[i0, i1, i2] in &mesh.indices {
        let p0 = mesh.positions[i0 as usize];
        let p1 = mesh.positions[i1 as usize];
        let p2 = mesh.positions[i2 as usize];
        for (pa, pb) in [(p0, p1), (p1, p2), (p2, p0)] {
            let ka = pos_key(pa);
            let kb = pos_key(pb);
            let (lo_k, hi_k, lo_p, hi_p) = if ka < kb {
                (ka, kb, pa, pb)
            } else {
                (kb, ka, pb, pa)
            };
            if unique_edge_keys.insert((lo_k, hi_k)) {
                let a = to_f64(lo_p);
                let b = to_f64(hi_p);
                let min = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
                let max = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
                unique_edges.push(UniqueEdge {
                    ak: lo_k,
                    bk: hi_k,
                    a,
                    b,
                    min,
                    max,
                });
            }
        }
    }

    let eps = 1e-4_f64;
    let eps_sq = eps * eps;
    let mut seen_verts: HashSet<PosKey> = HashSet::new();

    for &p in &mesh.positions {
        let is_boundary = p[2] == 0.0
            || p[0] <= 1e-5
            || (p[0] - width_mm).abs() <= 1e-5
            || p[1] <= 1e-5
            || (p[1] - height_mm).abs() <= 1e-5;
        if !is_boundary {
            continue;
        }
        let vk = pos_key(p);
        if !seen_verts.insert(vk) {
            continue;
        }
        let v = to_f64(p);

        for edge in &unique_edges {
            if vk == edge.ak || vk == edge.bk {
                continue;
            }
            if v[0] < edge.min[0] - eps
                || v[0] > edge.max[0] + eps
                || v[1] < edge.min[1] - eps
                || v[1] > edge.max[1] + eps
                || v[2] < edge.min[2] - eps
                || v[2] > edge.max[2] + eps
            {
                continue;
            }

            let ab = sub(edge.b, edge.a);
            let ab_len_sq = dot(ab, ab);
            if ab_len_sq == 0.0 {
                continue;
            }
            let av = sub(v, edge.a);
            let t = dot(av, ab) / ab_len_sq;
            if t > 1e-5 && t < 1.0 - 1e-5 {
                let c = cross(av, ab);
                let dist_sq = dot(c, c) / ab_len_sq;
                assert!(
                    dist_sq > eps_sq,
                    "[{label}] T-junction detected: boundary vertex {p:?} lies strictly inside edge {:?} -> {:?} (dist_sq={dist_sq})",
                    edge.a,
                    edge.b
                );
            }
        }
    }
}

#[test]
fn exhaustive_27_permutation_manifold_and_stl_audit() {
    let images: [(&str, RgbaImage); 3] = [
        ("linear_gradient", make_linear_gradient(64, 48)),
        ("checkerboard", make_checkerboard(64, 48)),
        ("white_spike", make_single_pixel_white_spike(64, 48)),
    ];

    let shapes: [(&str, ShapeProjection); 3] = [
        ("flat", ShapeProjection::Flat),
        (
            "arc",
            ShapeProjection::Arc {
                angle_deg: 60.0,
                inner_radius_mm: 50.0,
            },
        ),
        (
            "cylinder",
            ShapeProjection::Cylinder {
                inner_radius_mm: 40.0,
            },
        ),
    ];

    let borders: [(&str, BorderStyle); 3] = [
        (
            "framed",
            BorderStyle::Framed {
                width_mm: 3.0,
                ramp_mm: 1.0,
            },
        ),
        (
            "pedestal",
            BorderStyle::PedestalBase {
                width_mm: 3.0,
                ramp_mm: 1.0,
                base_height_mm: 3.0,
                base_thickness_mm: 4.0,
            },
        ),
        ("frameless", BorderStyle::Frameless { bottom_lip_mm: 1.2 }),
    ];

    let image_params = ImagePrepParams {
        width_mm: 24.0,
        height_mm: 18.0,
        px_per_mm: 2.0,
        ..Default::default()
    };
    let optical = OpticalParams::default();

    let mut permutations = 0usize;

    for (img_name, rgba) in &images {
        let perceptual = prepare_perceptual_grid(rgba, &image_params)
            .expect("Stage 1 perceptual preparation succeeds");
        let raw_thickness =
            map_perceptual_to_thickness(&perceptual, &optical, image_params.px_per_mm);

        for (border_name, border) in &borders {
            let thickness =
                apply_physical_border(&raw_thickness, border, &optical, image_params.px_per_mm);
            let max_expected_t = match *border {
                BorderStyle::PedestalBase {
                    base_thickness_mm, ..
                } => optical.t_max_mm.max(base_thickness_mm),
                _ => optical.t_max_mm,
            };

            for &t in &thickness.thickness_mm {
                assert!(
                    t.is_finite() && t >= optical.t_min_mm - 1e-5 && t <= max_expected_t + 1e-5,
                    "[{img_name}/{border_name}] out-of-range thickness sample {t}"
                );
            }

            for (shape_name, shape) in &shapes {
                permutations += 1;
                let label = format!("{img_name}/{border_name}/{shape_name}");

                let params = LithoParams {
                    image: image_params,
                    optical,
                    shape: *shape,
                    border: *border,
                };
                params
                    .validate()
                    .unwrap_or_else(|e| panic!("[{label}] validation failed: {e}"));

                let mesh = build_lithophane_mesh(&thickness, shape)
                    .unwrap_or_else(|e| panic!("[{label}] mesh generation failed: {e}"));

                let report = verify_manifold(&mesh)
                    .unwrap_or_else(|e| panic!("[{label}] manifold verification failed: {e}"));
                assert_eq!(report.open_edges, 0, "[{label}] open_edges");
                assert_eq!(report.non_manifold_edges, 0, "[{label}] non_manifold_edges");
                assert!(report.signed_volume_mm3 > 0.0, "[{label}] signed_volume");
                assert!(report.min_area_mm2 > 1e-9, "[{label}] min_area_mm2");

                let mut stl_bytes = Vec::with_capacity(84 + 50 * report.triangle_count);
                let written = write_binary_stl(&mesh, &mut stl_bytes)
                    .unwrap_or_else(|e| panic!("[{label}] STL write failed: {e}"));
                assert_eq!(written as usize, stl_bytes.len(), "[{label}] written bytes");

                audit_raw_binary_stl(&stl_bytes, report.triangle_count, &label);

                if matches!(*shape, ShapeProjection::Flat) {
                    let mut min_x = f32::INFINITY;
                    let mut max_x = f32::NEG_INFINITY;
                    let mut min_y = f32::INFINITY;
                    let mut max_y = f32::NEG_INFINITY;
                    let mut min_z = f32::INFINITY;
                    for &p in &mesh.positions {
                        min_x = min_x.min(p[0]);
                        max_x = max_x.max(p[0]);
                        min_y = min_y.min(p[1]);
                        max_y = max_y.max(p[1]);
                        min_z = min_z.min(p[2]);
                    }
                    assert!(min_x >= -1e-5 && (max_x - thickness.total_width_mm).abs() <= 1e-4);
                    assert!(min_y >= -1e-5 && (max_y - thickness.total_height_mm).abs() <= 1e-4);
                    assert!(min_z >= -1e-5);

                    assert_no_flat_t_junctions(
                        &mesh,
                        thickness.total_width_mm,
                        thickness.total_height_mm,
                        &label,
                    );
                }
            }
        }
    }

    assert_eq!(permutations, 27);
}

#[test]
fn single_pixel_white_spike_respects_min_thickness_floor() {
    let spike = make_single_pixel_white_spike(48, 36);
    let optical = OpticalParams::default();

    let params_denoised = ImagePrepParams {
        width_mm: 24.0,
        height_mm: 18.0,
        px_per_mm: 2.0,
        clahe_enabled: false,
        contrast: 1.0,
        denoise_sigma: 0.6,
    };
    let params_raw = ImagePrepParams {
        denoise_sigma: 0.0,
        ..params_denoised
    };

    let grid_denoised = prepare_perceptual_grid(&spike, &params_denoised).unwrap();
    let grid_raw = prepare_perceptual_grid(&spike, &params_raw).unwrap();

    let thick_denoised =
        map_perceptual_to_thickness(&grid_denoised, &optical, params_denoised.px_per_mm);
    let thick_raw = map_perceptual_to_thickness(&grid_raw, &optical, params_raw.px_per_mm);

    let min_denoised = thick_denoised
        .thickness_mm
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let min_raw = thick_raw
        .thickness_mm
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);

    assert!(
        min_denoised >= optical.t_min_mm - 1e-5,
        "minimum thickness {min_denoised} dropped below t_min_mm {}",
        optical.t_min_mm
    );
    assert!(
        min_denoised > min_raw + 0.1,
        "bilateral spike suppression should thicken isolated 1-px white spike (denoised={min_denoised}, raw={min_raw})"
    );
}

#[test]
fn performance_target_120x90_at_6px_per_mm() {
    let rgba = make_linear_gradient(720, 540);
    let image_params = ImagePrepParams {
        width_mm: 120.0,
        height_mm: 90.0,
        px_per_mm: 6.0,
        ..Default::default()
    };
    let optical = OpticalParams::default();
    let border = BorderStyle::Frameless { bottom_lip_mm: 1.2 };
    let shape = ShapeProjection::Flat;

    let perceptual = prepare_perceptual_grid(&rgba, &image_params).unwrap();

    let start = Instant::now();
    let raw_thickness = map_perceptual_to_thickness(&perceptual, &optical, image_params.px_per_mm);
    let thickness =
        apply_physical_border(&raw_thickness, &border, &optical, image_params.px_per_mm);
    let mesh = build_lithophane_mesh(&thickness, &shape).unwrap();
    let mut stl_bytes = Vec::with_capacity(84 + 50 * mesh.indices.len());
    let written = write_binary_stl(&mesh, &mut stl_bytes).unwrap();
    let elapsed = start.elapsed();

    println!(
        "Perf benchmark (120x90mm @ 6px/mm, {} tris, {} bytes): {:.2} ms",
        mesh.indices.len(),
        written,
        elapsed.as_secs_f64() * 1000.0
    );

    assert_eq!(written as usize, 84 + 50 * mesh.indices.len());
    assert_eq!(stl_bytes.len(), written as usize);

    let report = verify_manifold(&mesh).unwrap();
    assert_eq!(report.open_edges, 0);
    assert_eq!(report.non_manifold_edges, 0);
    assert!(report.signed_volume_mm3 > 0.0);

    #[cfg(not(debug_assertions))]
    assert!(
        elapsed.as_millis() < 150,
        "Stage 2 + Stage 3 + Binary STL write took {:.2} ms (target < 150 ms)",
        elapsed.as_secs_f64() * 1000.0
    );
}
