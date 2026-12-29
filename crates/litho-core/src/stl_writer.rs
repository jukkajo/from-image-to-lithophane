use std::io::{BufWriter, Write};

use bytemuck::{Pod, Zeroable};

use crate::error::LithoError;
use crate::mesh::IndexedMesh;
use crate::projection::normalize_zero;

const STL_HEADER_BYTES: usize = 80;
const STL_BUF_CAPACITY: usize = 65_536;
const STL_RECORD_BYTES: u64 = 50;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct StlTriangleRecord {
    normal: [[u8; 4]; 3],
    v0: [[u8; 4]; 3],
    v1: [[u8; 4]; 3],
    v2: [[u8; 4]; 3],
    attr: [u8; 2],
}

const _: () = assert!(std::mem::size_of::<StlTriangleRecord>() == 50);

#[inline]
fn encode_vec3_le(v: [f32; 3]) -> [[u8; 4]; 3] {
    [
        normalize_zero(v[0]).to_le_bytes(),
        normalize_zero(v[1]).to_le_bytes(),
        normalize_zero(v[2]).to_le_bytes(),
    ]
}

#[inline]
fn compute_unit_normal(v0: [f32; 3], v1: [f32; 3], v2: [f32; 3]) -> [f32; 3] {
    let ux = v1[0] as f64 - v0[0] as f64;
    let uy = v1[1] as f64 - v0[1] as f64;
    let uz = v1[2] as f64 - v0[2] as f64;

    let vx = v2[0] as f64 - v0[0] as f64;
    let vy = v2[1] as f64 - v0[1] as f64;
    let vz = v2[2] as f64 - v0[2] as f64;

    let nx = uy * vz - uz * vy;
    let ny = uz * vx - ux * vz;
    let nz = ux * vy - uy * vx;

    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if len.is_finite() && len > 0.0 {
        [
            normalize_zero((nx / len) as f32),
            normalize_zero((ny / len) as f32),
            normalize_zero((nz / len) as f32),
        ]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Streams a binary STL representation of `mesh` through a 64 KB buffered writer and
/// returns the exact number of bytes written (`84 + 50 * triangle_count`).
pub fn write_binary_stl<W: Write>(mesh: &IndexedMesh, writer: W) -> Result<u64, LithoError> {
    let tri_count_u32 = u32::try_from(mesh.indices.len()).map_err(|_| {
        LithoError::ManifoldViolation("triangle count exceeds binary STL u32 limit".into())
    })?;

    let vert_len = mesh.positions.len();
    let mut buf = BufWriter::with_capacity(STL_BUF_CAPACITY, writer);

    let mut header = [0_u8; STL_HEADER_BYTES];
    let banner = b"Lithophane Studio Binary STL";
    header[..banner.len()].copy_from_slice(banner);
    buf.write_all(&header)?;
    buf.write_all(&tri_count_u32.to_le_bytes())?;

    for (tri_idx, &[i0, i1, i2]) in mesh.indices.iter().enumerate() {
        let (u0, u1, u2) = (i0 as usize, i1 as usize, i2 as usize);
        if u0 >= vert_len || u1 >= vert_len || u2 >= vert_len {
            return Err(LithoError::ManifoldViolation(format!(
                "triangle {tri_idx} references out-of-bounds vertex index"
            )));
        }

        let v0 = mesh.positions[u0];
        let v1 = mesh.positions[u1];
        let v2 = mesh.positions[u2];
        let normal = compute_unit_normal(v0, v1, v2);

        let record = StlTriangleRecord {
            normal: encode_vec3_le(normal),
            v0: encode_vec3_le(v0),
            v1: encode_vec3_le(v1),
            v2: encode_vec3_le(v2),
            attr: 0_u16.to_le_bytes(),
        };
        buf.write_all(bytemuck::bytes_of(&record))?;
    }

    buf.flush()?;
    Ok(84 + STL_RECORD_BYTES * (mesh.indices.len() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::build_lithophane_mesh;
    use crate::optical::ThicknessGrid;
    use crate::types::ShapeProjection;
    use crate::verify::verify_manifold;

    fn read_f32_le(bytes: &[u8]) -> f32 {
        f32::from_le_bytes(bytes.try_into().unwrap())
    }

    #[test]
    fn binary_stl_byte_length_and_round_trip_manifold_verify() {
        let grid = ThicknessGrid {
            nx: 6,
            ny: 5,
            total_width_mm: 25.0,
            total_height_mm: 20.0,
            thickness_mm: vec![1.6; 30],
        };
        let mesh = build_lithophane_mesh(&grid, &ShapeProjection::Flat).unwrap();
        let mut out = Vec::new();
        let written = write_binary_stl(&mesh, &mut out).unwrap();

        let expected_bytes = 84 + 50 * mesh.indices.len() as u64;
        assert_eq!(written, expected_bytes);
        assert_eq!(out.len() as u64, expected_bytes);
        assert!(out[..80].starts_with(b"Lithophane Studio Binary STL"));

        let tri_count = u32::from_le_bytes(out[80..84].try_into().unwrap()) as usize;
        assert_eq!(tri_count, mesh.indices.len());

        // Re-parse emitted STL soup vertices into IndexedMesh without sharing vertex indices
        // so bit-exact coordinate parity in verify_manifold verifies the raw STL output.
        let mut soup_positions = Vec::with_capacity(tri_count * 3);
        let mut soup_indices = Vec::with_capacity(tri_count);
        for t in 0..tri_count {
            let rec = &out[84 + t * 50..84 + (t + 1) * 50];
            let nx = read_f32_le(&rec[0..4]);
            let ny = read_f32_le(&rec[4..8]);
            let nz = read_f32_le(&rec[8..12]);
            assert!(nx.is_finite() && ny.is_finite() && nz.is_finite());

            let base = (t * 3) as u32;
            for k in 0..3 {
                let off = 12 + k * 12;
                soup_positions.push([
                    read_f32_le(&rec[off..off + 4]),
                    read_f32_le(&rec[off + 4..off + 8]),
                    read_f32_le(&rec[off + 8..off + 12]),
                ]);
            }
            soup_indices.push([base, base + 1, base + 2]);
        }

        let soup_mesh = IndexedMesh {
            positions: soup_positions,
            indices: soup_indices,
            vertex_thickness: Vec::new(),
        };
        let report = verify_manifold(&soup_mesh).unwrap();
        assert_eq!(report.open_edges, 0);
        assert_eq!(report.non_manifold_edges, 0);
        assert!(report.signed_volume_mm3 > 0.0);
    }

    #[test]
    fn degenerate_triangle_normal_falls_back_to_zero_without_nan() {
        let normal = compute_unit_normal([1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0]);
        assert_eq!(normal, [0.0, 0.0, 0.0]);
    }
}
