use std::collections::HashMap;

use crate::error::LithoError;
use crate::mesh::IndexedMesh;
use crate::projection::normalize_zero;

/// Pre-flight watertightness, orientation, and triangle quality metrics for a generated mesh.
#[derive(Debug, Clone)]
pub struct VerificationReport {
    /// Total number of vertex positions in `mesh.positions`.
    pub vertex_count: usize,
    /// Total number of triangles in `mesh.indices`.
    pub triangle_count: usize,
    /// Undirected edges traversed only once (missing neighbor / crack).
    pub open_edges: usize,
    /// Undirected edges with invalid half-edge multiplicity or conflicting orientation.
    pub non_manifold_edges: usize,
    /// Signed enclosed volume in cubic millimeters (`> 0` confirms outward CCW winding).
    pub signed_volume_mm3: f64,
    /// Minimum triangle area across the mesh in square millimeters.
    pub min_area_mm2: f64,
}

type PosKey = [u32; 3];

const MIN_TRIANGLE_AREA_MM2: f64 = 1e-9;

#[inline]
fn pos_key(p: [f32; 3]) -> PosKey {
    [
        normalize_zero(p[0]).to_bits(),
        normalize_zero(p[1]).to_bits(),
        normalize_zero(p[2]).to_bits(),
    ]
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

/// Runs a bit-exact coordinate-keyed half-edge parity check, finite-float scan,
/// minimum triangle area check, and signed volume orientation check.
pub fn verify_manifold(mesh: &IndexedMesh) -> Result<VerificationReport, LithoError> {
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        return Err(LithoError::ManifoldViolation(
            "mesh contains zero vertices or triangles".into(),
        ));
    }

    for (idx, p) in mesh.positions.iter().enumerate() {
        if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            return Err(LithoError::ManifoldViolation(format!(
                "non-finite vertex coordinate at index {idx}: {p:?}"
            )));
        }
    }

    let edge_cap = mesh
        .indices
        .len()
        .saturating_mul(3)
        .saturating_div(2)
        .max(16);
    let mut edges: HashMap<(PosKey, PosKey), (u32, u32)> = HashMap::with_capacity(edge_cap);

    let mut signed_volume_6 = 0.0_f64;
    let mut min_area_mm2 = f64::INFINITY;
    let vert_len = mesh.positions.len();

    for (tri_idx, &[i0, i1, i2]) in mesh.indices.iter().enumerate() {
        let (u0, u1, u2) = (i0 as usize, i1 as usize, i2 as usize);
        if u0 >= vert_len || u1 >= vert_len || u2 >= vert_len {
            return Err(LithoError::ManifoldViolation(format!(
                "triangle {tri_idx} references out-of-bounds vertex index"
            )));
        }

        let p0 = mesh.positions[u0];
        let p1 = mesh.positions[u1];
        let p2 = mesh.positions[u2];

        let v0 = to_f64(p0);
        let v1 = to_f64(p1);
        let v2 = to_f64(p2);

        signed_volume_6 += dot(v0, cross(v1, v2));
        let tri_cross = cross(sub(v1, v0), sub(v2, v0));
        let area = 0.5 * dot(tri_cross, tri_cross).sqrt();
        if !area.is_finite() {
            return Err(LithoError::ManifoldViolation(format!(
                "non-finite triangle area at triangle {tri_idx}"
            )));
        }
        min_area_mm2 = min_area_mm2.min(area);

        let k0 = pos_key(p0);
        let k1 = pos_key(p1);
        let k2 = pos_key(p2);

        for (a, b) in [(k0, k1), (k1, k2), (k2, k0)] {
            if a == b {
                return Err(LithoError::ManifoldViolation(format!(
                    "degenerate zero-length edge in triangle {tri_idx}"
                )));
            }
            let (canon, is_fwd) = if a < b {
                ((a, b), true)
            } else {
                ((b, a), false)
            };
            let counts = edges.entry(canon).or_insert((0, 0));
            if is_fwd {
                counts.0 = counts.0.saturating_add(1);
            } else {
                counts.1 = counts.1.saturating_add(1);
            }
        }
    }

    let mut open_edges = 0_usize;
    let mut non_manifold_edges = 0_usize;
    for &(fwd, rev) in edges.values() {
        if fwd == 1 && rev == 1 {
            continue;
        }
        if fwd + rev == 1 {
            open_edges += 1;
        } else {
            non_manifold_edges += 1;
        }
    }

    let signed_volume_mm3 = signed_volume_6 / 6.0;
    if open_edges > 0 {
        return Err(LithoError::ManifoldViolation(format!(
            "mesh is not watertight: {open_edges} open edge(s) and {non_manifold_edges} non-manifold edge(s)"
        )));
    }
    if non_manifold_edges > 0 {
        return Err(LithoError::ManifoldViolation(format!(
            "mesh has {non_manifold_edges} non-manifold edge(s)"
        )));
    }
    if !signed_volume_mm3.is_finite() || signed_volume_mm3 <= 0.0 {
        return Err(LithoError::ManifoldViolation(format!(
            "mesh has non-positive signed volume ({signed_volume_mm3} mm^3)"
        )));
    }
    if !min_area_mm2.is_finite() || min_area_mm2 <= MIN_TRIANGLE_AREA_MM2 {
        return Err(LithoError::ManifoldViolation(format!(
            "mesh contains degenerate triangle area ({min_area_mm2} mm^2 <= {MIN_TRIANGLE_AREA_MM2} mm^2)"
        )));
    }

    Ok(VerificationReport {
        vertex_count: mesh.positions.len(),
        triangle_count: mesh.indices.len(),
        open_edges,
        non_manifold_edges,
        signed_volume_mm3,
        min_area_mm2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_cube_mesh() -> IndexedMesh {
        let positions = vec![
            [-0.0, 0.0, 0.0], // intentionally -0.0 to exercise zero-bit normalization
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 1.0, 1.0],
        ];
        let indices = vec![
            // Bottom (-Z)
            [0, 2, 1],
            [0, 3, 2],
            // Top (+Z)
            [4, 5, 6],
            [4, 6, 7],
            // South (-Y)
            [0, 1, 5],
            [0, 5, 4],
            // North (+Y)
            [3, 7, 6],
            [3, 6, 2],
            // West (-X)
            [0, 4, 7],
            [0, 7, 3],
            // East (+X)
            [1, 2, 6],
            [1, 6, 5],
        ];
        let vertex_thickness = vec![1.0; positions.len()];
        IndexedMesh {
            positions,
            indices,
            vertex_thickness,
        }
    }

    #[test]
    fn valid_cube_passes_half_edge_and_volume_verification() {
        let cube = unit_cube_mesh();
        let report = verify_manifold(&cube).unwrap();
        assert_eq!(report.open_edges, 0);
        assert_eq!(report.non_manifold_edges, 0);
        assert!((report.signed_volume_mm3 - 1.0).abs() < 1e-12);
        assert!((report.min_area_mm2 - 0.5).abs() < 1e-12);
    }

    #[test]
    fn missing_face_triggers_open_edge_failure() {
        let mut cube = unit_cube_mesh();
        cube.indices.pop();
        let err = verify_manifold(&cube).unwrap_err();
        assert!(matches!(err, LithoError::ManifoldViolation(_)));
    }

    #[test]
    fn inverted_winding_fails_signed_volume_check() {
        let mut cube = unit_cube_mesh();
        for tri in &mut cube.indices {
            tri.swap(1, 2);
        }
        let err = verify_manifold(&cube).unwrap_err();
        assert!(matches!(err, LithoError::ManifoldViolation(_)));
    }

    #[test]
    fn flipped_single_face_triggers_non_manifold_failure() {
        let mut cube = unit_cube_mesh();
        cube.indices[0].swap(1, 2);
        let err = verify_manifold(&cube).unwrap_err();
        assert!(matches!(err, LithoError::ManifoldViolation(_)));
    }

    #[test]
    fn nan_coordinate_and_tiny_area_fail_verification() {
        let mut nan_cube = unit_cube_mesh();
        nan_cube.positions[0][0] = f32::NAN;
        assert!(verify_manifold(&nan_cube).is_err());

        let tiny = IndexedMesh {
            positions: vec![
                [0.0, 0.0, 0.0],
                [1e-6, 0.0, 0.0],
                [0.0, 1e-6, 0.0],
                [0.0, 0.0, 1.0],
            ],
            indices: vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]],
            vertex_thickness: vec![1.0; 4],
        };
        assert!(verify_manifold(&tiny).is_err());
    }
}
