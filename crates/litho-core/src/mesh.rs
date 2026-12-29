use crate::error::LithoError;
use crate::optical::ThicknessGrid;
use crate::projection::{
    arc_angle_rad, cylinder_angle_rad, grid_y_mm, project_flat_back, project_flat_back_center,
    project_flat_front, project_radial,
};
use crate::types::ShapeProjection;

/// Indexed watertight 3D triangle mesh in physical millimeters.
#[derive(Debug, Clone)]
pub struct IndexedMesh {
    /// Unique 3D vertices in millimeters.
    pub positions: Vec<[f32; 3]>,
    /// Outward-oriented CCW triangle index triples into `positions`.
    pub indices: Vec<[u32; 3]>,
    /// Per-vertex local physical thickness in millimeters (for backlit GPU preview shader).
    pub vertex_thickness: Vec<f32>,
}

/// Builds a closed, watertight 2-manifold indexed mesh from a physical thickness grid
/// and target geometric projection (`Flat`, `Arc`, or `Cylinder`).
pub fn build_lithophane_mesh(
    thickness: &ThicknessGrid,
    shape: &ShapeProjection,
) -> Result<IndexedMesh, LithoError> {
    validate_mesh_inputs(thickness, shape)?;

    match *shape {
        ShapeProjection::Flat => build_flat_mesh(thickness),
        ShapeProjection::Arc {
            angle_deg,
            inner_radius_mm,
        } => build_arc_mesh(thickness, angle_deg, inner_radius_mm),
        ShapeProjection::Cylinder { inner_radius_mm } => {
            build_cylinder_mesh(thickness, inner_radius_mm)
        }
    }
}

fn validate_mesh_inputs(
    thickness: &ThicknessGrid,
    shape: &ShapeProjection,
) -> Result<(), LithoError> {
    let nx = thickness.nx;
    let ny = thickness.ny;
    if nx < 2 || ny < 2 {
        return Err(LithoError::ManifoldViolation(
            "thickness grid must be at least 2x2".into(),
        ));
    }
    if matches!(shape, ShapeProjection::Cylinder { .. }) && nx < 3 {
        return Err(LithoError::ManifoldViolation(
            "cylinder projection requires at least 3 columns".into(),
        ));
    }
    let expected_len = nx
        .checked_mul(ny)
        .ok_or_else(|| LithoError::ManifoldViolation("grid dimensions overflow usize".into()))?;
    if thickness.thickness_mm.len() != expected_len {
        return Err(LithoError::ManifoldViolation(format!(
            "thickness grid length {} does not match {}x{} ({expected_len})",
            thickness.thickness_mm.len(),
            nx,
            ny
        )));
    }
    if !thickness.total_width_mm.is_finite() || thickness.total_width_mm <= 0.0 {
        return Err(LithoError::InvalidParam {
            field: "total_width_mm",
            reason: "must be finite and strictly positive".into(),
        });
    }
    if !thickness.total_height_mm.is_finite() || thickness.total_height_mm <= 0.0 {
        return Err(LithoError::InvalidParam {
            field: "total_height_mm",
            reason: "must be finite and strictly positive".into(),
        });
    }

    let mut max_t = 0.0_f32;
    for (idx, &t) in thickness.thickness_mm.iter().enumerate() {
        if !t.is_finite() || t <= 0.0 {
            return Err(LithoError::ManifoldViolation(format!(
                "thickness sample at index {idx} must be finite and strictly positive (got {t})"
            )));
        }
        max_t = max_t.max(t);
    }

    match *shape {
        ShapeProjection::Flat => {}
        ShapeProjection::Arc {
            angle_deg,
            inner_radius_mm,
        } => {
            if !angle_deg.is_finite() || angle_deg <= 0.0 || angle_deg > 359.9 {
                return Err(LithoError::InvalidParam {
                    field: "angle_deg",
                    reason: "must be finite and within (0.0, 359.9] degrees".into(),
                });
            }
            if !inner_radius_mm.is_finite() || inner_radius_mm <= 0.0 {
                return Err(LithoError::InvalidParam {
                    field: "inner_radius_mm",
                    reason: "must be finite and strictly positive".into(),
                });
            }
        }
        ShapeProjection::Cylinder { inner_radius_mm } => {
            if !inner_radius_mm.is_finite() || inner_radius_mm <= 0.0 {
                return Err(LithoError::InvalidParam {
                    field: "inner_radius_mm",
                    reason: "must be finite and strictly positive".into(),
                });
            }
        }
    }

    let (vert_count, tri_count) = match shape {
        ShapeProjection::Flat => {
            let p = 2 * (nx - 1) + 2 * (ny - 1);
            (nx * ny + p + 1, 2 * (nx - 1) * (ny - 1) + 3 * p)
        }
        ShapeProjection::Arc { .. } => {
            let p = 2 * (nx - 1) + 2 * (ny - 1);
            (2 * nx * ny, 4 * (nx - 1) * (ny - 1) + 2 * p)
        }
        ShapeProjection::Cylinder { .. } => (2 * nx * ny, 4 * nx * (ny - 1) + 4 * nx),
    };

    if vert_count > u32::MAX as usize || tri_count > u32::MAX as usize {
        return Err(LithoError::ManifoldViolation(
            "mesh vertex or triangle count exceeds u32 capacity".into(),
        ));
    }

    Ok(())
}

/// Returns `(i, j)` coordinates of the perimeter loop in canonical CCW order when viewed
/// from the front (`+Z` / `+r`) surface: bottom -> right -> top -> left.
fn ccw_perimeter_coords(nx: usize, ny: usize) -> Vec<(usize, usize)> {
    let p = 2 * (nx - 1) + 2 * (ny - 1);
    let mut coords = Vec::with_capacity(p);
    for i in 0..(nx - 1) {
        coords.push((i, 0));
    }
    for j in 0..(ny - 1) {
        coords.push((nx - 1, j));
    }
    for i in (1..nx).rev() {
        coords.push((i, ny - 1));
    }
    for j in (1..ny).rev() {
        coords.push((0, j));
    }
    coords
}

#[inline]
fn grid_idx(i: usize, j: usize, nx: usize, base: usize) -> u32 {
    (base + j * nx + i) as u32
}

fn push_front_grid_tris(indices: &mut Vec<[u32; 3]>, nx: usize, ny: usize, front_base: usize) {
    for j in 0..(ny - 1) {
        for i in 0..(nx - 1) {
            let v00 = grid_idx(i, j, nx, front_base);
            let v10 = grid_idx(i + 1, j, nx, front_base);
            let v11 = grid_idx(i + 1, j + 1, nx, front_base);
            let v01 = grid_idx(i, j + 1, nx, front_base);
            indices.push([v00, v10, v11]);
            indices.push([v00, v11, v01]);
        }
    }
}

fn push_back_grid_tris(indices: &mut Vec<[u32; 3]>, nx: usize, ny: usize, back_base: usize) {
    for j in 0..(ny - 1) {
        for i in 0..(nx - 1) {
            let v00 = grid_idx(i, j, nx, back_base);
            let v10 = grid_idx(i + 1, j, nx, back_base);
            let v11 = grid_idx(i + 1, j + 1, nx, back_base);
            let v01 = grid_idx(i, j + 1, nx, back_base);
            indices.push([v00, v11, v10]);
            indices.push([v00, v01, v11]);
        }
    }
}

fn push_perimeter_skirts(indices: &mut Vec<[u32; 3]>, front_loop: &[u32], back_loop: &[u32]) {
    let p = front_loop.len();
    for k in 0..p {
        let next_k = (k + 1) % p;
        let f0 = front_loop[k];
        let f1 = front_loop[next_k];
        let b0 = back_loop[k];
        let b1 = back_loop[next_k];
        indices.push([f1, f0, b0]);
        indices.push([f1, b0, b1]);
    }
}

fn build_flat_mesh(thickness: &ThicknessGrid) -> Result<IndexedMesh, LithoError> {
    let nx = thickness.nx;
    let ny = thickness.ny;
    let w = thickness.total_width_mm;
    let h = thickness.total_height_mm;
    let perim_coords = ccw_perimeter_coords(nx, ny);
    let p = perim_coords.len();

    let vert_count = nx * ny + p + 1;
    let tri_count = 2 * (nx - 1) * (ny - 1) + 3 * p;
    let mut positions = Vec::with_capacity(vert_count);
    let mut vertex_thickness = Vec::with_capacity(vert_count);
    let mut indices = Vec::with_capacity(tri_count);

    let mut t_sum = 0.0_f64;
    for j in 0..ny {
        for i in 0..nx {
            let t = thickness.get(i, j);
            t_sum += t as f64;
            positions.push(project_flat_front(i, j, nx, ny, w, h, t));
            vertex_thickness.push(t);
        }
    }

    let front_loop: Vec<u32> = perim_coords
        .iter()
        .map(|&(i, j)| grid_idx(i, j, nx, 0))
        .collect();
    let back_loop_start = positions.len();
    let mut back_loop = Vec::with_capacity(p);
    for (idx, &(i, j)) in perim_coords.iter().enumerate() {
        positions.push(project_flat_back(i, j, nx, ny, w, h));
        vertex_thickness.push(thickness.get(i, j));
        back_loop.push((back_loop_start + idx) as u32);
    }

    let center_idx = positions.len() as u32;
    positions.push(project_flat_back_center(w, h));
    vertex_thickness.push((t_sum / ((nx * ny) as f64)) as f32);

    push_front_grid_tris(&mut indices, nx, ny, 0);
    push_perimeter_skirts(&mut indices, &front_loop, &back_loop);

    // Center-Vertex Perimeter Fan (outward -Z normal, 0 T-junctions).
    for k in 0..p {
        let next_k = (k + 1) % p;
        indices.push([center_idx, back_loop[next_k], back_loop[k]]);
    }

    Ok(IndexedMesh {
        positions,
        indices,
        vertex_thickness,
    })
}

fn build_arc_mesh(
    thickness: &ThicknessGrid,
    angle_deg: f32,
    inner_radius_mm: f32,
) -> Result<IndexedMesh, LithoError> {
    let nx = thickness.nx;
    let ny = thickness.ny;
    let h = thickness.total_height_mm;
    let r_inner = inner_radius_mm as f64;
    let perim_coords = ccw_perimeter_coords(nx, ny);
    let p = perim_coords.len();

    let vert_count = 2 * nx * ny;
    let tri_count = 4 * (nx - 1) * (ny - 1) + 2 * p;
    let mut positions = Vec::with_capacity(vert_count);
    let mut vertex_thickness = Vec::with_capacity(vert_count);
    let mut indices = Vec::with_capacity(tri_count);

    let thetas: Vec<f64> = (0..nx).map(|i| arc_angle_rad(i, nx, angle_deg)).collect();
    let ys: Vec<f32> = (0..ny).map(|j| grid_y_mm(j, ny, h)).collect();

    // Front grid (0..nx*ny)
    for (j, &y) in ys.iter().enumerate() {
        for (i, &theta) in thetas.iter().enumerate() {
            let t = thickness.get(i, j);
            positions.push(project_radial(theta, y, r_inner + t as f64));
            vertex_thickness.push(t);
        }
    }

    // Back inner grid (nx*ny..2*nx*ny)
    let back_base = nx * ny;
    for (j, &y) in ys.iter().enumerate() {
        for (i, &theta) in thetas.iter().enumerate() {
            let t = thickness.get(i, j);
            positions.push(project_radial(theta, y, r_inner));
            vertex_thickness.push(t);
        }
    }

    push_front_grid_tris(&mut indices, nx, ny, 0);
    push_back_grid_tris(&mut indices, nx, ny, back_base);

    let front_loop: Vec<u32> = perim_coords
        .iter()
        .map(|&(i, j)| grid_idx(i, j, nx, 0))
        .collect();
    let back_loop: Vec<u32> = perim_coords
        .iter()
        .map(|&(i, j)| grid_idx(i, j, nx, back_base))
        .collect();
    push_perimeter_skirts(&mut indices, &front_loop, &back_loop);

    Ok(IndexedMesh {
        positions,
        indices,
        vertex_thickness,
    })
}

fn build_cylinder_mesh(
    thickness: &ThicknessGrid,
    inner_radius_mm: f32,
) -> Result<IndexedMesh, LithoError> {
    let nx = thickness.nx;
    let ny = thickness.ny;
    let h = thickness.total_height_mm;
    let r_inner = inner_radius_mm as f64;

    let vert_count = 2 * nx * ny;
    let tri_count = 4 * nx * (ny - 1) + 4 * nx;
    let mut positions = Vec::with_capacity(vert_count);
    let mut vertex_thickness = Vec::with_capacity(vert_count);
    let mut indices = Vec::with_capacity(tri_count);

    let thetas: Vec<f64> = (0..nx).map(|i| cylinder_angle_rad(i, nx)).collect();
    let ys: Vec<f32> = (0..ny).map(|j| grid_y_mm(j, ny, h)).collect();

    // Front outer surface (0..nx*ny)
    for (j, &y) in ys.iter().enumerate() {
        for (i, &theta) in thetas.iter().enumerate() {
            let t = thickness.get(i, j);
            positions.push(project_radial(theta, y, r_inner + t as f64));
            vertex_thickness.push(t);
        }
    }

    // Back inner surface (nx*ny..2*nx*ny)
    let back_base = nx * ny;
    for (j, &y) in ys.iter().enumerate() {
        for (i, &theta) in thetas.iter().enumerate() {
            let t = thickness.get(i, j);
            positions.push(project_radial(theta, y, r_inner));
            vertex_thickness.push(t);
        }
    }

    // Wrap column nx - 1 -> 0 strictly by vertex index ((i + 1) % nx).
    for j in 0..(ny - 1) {
        for i in 0..nx {
            let next_i = (i + 1) % nx;

            let f00 = grid_idx(i, j, nx, 0);
            let f10 = grid_idx(next_i, j, nx, 0);
            let f11 = grid_idx(next_i, j + 1, nx, 0);
            let f01 = grid_idx(i, j + 1, nx, 0);
            indices.push([f00, f10, f11]);
            indices.push([f00, f11, f01]);

            let b00 = grid_idx(i, j, nx, back_base);
            let b10 = grid_idx(next_i, j, nx, back_base);
            let b11 = grid_idx(next_i, j + 1, nx, back_base);
            let b01 = grid_idx(i, j + 1, nx, back_base);
            indices.push([b00, b11, b10]);
            indices.push([b00, b01, b11]);
        }
    }

    // Bottom annular skirt (j = 0, outward -Y) and top annular skirt (j = ny - 1, outward +Y).
    for i in 0..nx {
        let next_i = (i + 1) % nx;

        let fb0 = grid_idx(i, 0, nx, 0);
        let fb1 = grid_idx(next_i, 0, nx, 0);
        let bb0 = grid_idx(i, 0, nx, back_base);
        let bb1 = grid_idx(next_i, 0, nx, back_base);
        indices.push([fb1, fb0, bb0]);
        indices.push([fb1, bb0, bb1]);

        let ft0 = grid_idx(i, ny - 1, nx, 0);
        let ft1 = grid_idx(next_i, ny - 1, nx, 0);
        let bt0 = grid_idx(i, ny - 1, nx, back_base);
        let bt1 = grid_idx(next_i, ny - 1, nx, back_base);
        indices.push([ft0, ft1, bt1]);
        indices.push([ft0, bt1, bt0]);
    }

    Ok(IndexedMesh {
        positions,
        indices,
        vertex_thickness,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::verify::verify_manifold;

    fn sample_thickness(nx: usize, ny: usize) -> ThicknessGrid {
        let mut thickness_mm = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                thickness_mm.push(0.9 + (((i * 7 + j * 13) % 9) as f32) * 0.22);
            }
        }
        ThicknessGrid {
            nx,
            ny,
            total_width_mm: 60.0,
            total_height_mm: 40.0,
            thickness_mm,
        }
    }

    #[test]
    fn flat_mesh_is_watertight_with_center_fan_back_face() {
        let grid = sample_thickness(10, 8);
        let mesh = build_lithophane_mesh(&grid, &ShapeProjection::Flat).unwrap();
        let report = verify_manifold(&mesh).unwrap();

        assert_eq!(report.open_edges, 0);
        assert_eq!(report.non_manifold_edges, 0);
        assert!(report.signed_volume_mm3 > 0.0);

        let expected_perim = 2 * (grid.nx - 1) + 2 * (grid.ny - 1);
        let front_tris = 2 * (grid.nx - 1) * (grid.ny - 1);
        let skirt_tris = 2 * expected_perim;
        let back_fan_tris = expected_perim;
        assert_eq!(mesh.indices.len(), front_tris + skirt_tris + back_fan_tris);

        let back_start = front_tris + skirt_tris;
        let back_tris = &mesh.indices[back_start..];
        assert_eq!(back_tris.len(), expected_perim);
        let center_idx = (grid.nx * grid.ny + expected_perim) as u32;
        assert!(back_tris.iter().all(|tri| tri[0] == center_idx));
    }

    #[test]
    fn arc_mesh_is_watertight_manifold() {
        let grid = sample_thickness(12, 9);
        let shape = ShapeProjection::Arc {
            angle_deg: 60.0,
            inner_radius_mm: 50.0,
        };
        let mesh = build_lithophane_mesh(&grid, &shape).unwrap();
        let report = verify_manifold(&mesh).unwrap();

        assert_eq!(report.open_edges, 0);
        assert_eq!(report.non_manifold_edges, 0);
        assert!(report.signed_volume_mm3 > 0.0);
    }

    #[test]
    fn cylinder_mesh_is_watertight_genus_1_tube() {
        let grid = sample_thickness(16, 10);
        let shape = ShapeProjection::Cylinder {
            inner_radius_mm: 40.0,
        };
        let mesh = build_lithophane_mesh(&grid, &shape).unwrap();
        let report = verify_manifold(&mesh).unwrap();

        assert_eq!(report.open_edges, 0);
        assert_eq!(report.non_manifold_edges, 0);
        assert!(report.signed_volume_mm3 > 0.0);

        // Verify Genus-1 Euler characteristic: V - E + F == 0.
        let mut edges = HashSet::new();
        for &[a, b, c] in &mesh.indices {
            for (u, v) in [(a, b), (b, c), (c, a)] {
                edges.insert(if u < v { (u, v) } else { (v, u) });
            }
        }
        let v = mesh.positions.len() as isize;
        let e = edges.len() as isize;
        let f = mesh.indices.len() as isize;
        assert_eq!(v - e + f, 0, "expected genus-1 Euler V-E+F=0");
    }

    #[test]
    fn rejects_invalid_grid_and_shape_inputs() {
        let small = ThicknessGrid {
            nx: 2,
            ny: 2,
            total_width_mm: 10.0,
            total_height_mm: 10.0,
            thickness_mm: vec![1.0; 4],
        };
        assert!(build_lithophane_mesh(
            &small,
            &ShapeProjection::Cylinder {
                inner_radius_mm: 20.0
            }
        )
        .is_err());

        let zero_t = ThicknessGrid {
            nx: 3,
            ny: 3,
            total_width_mm: 10.0,
            total_height_mm: 10.0,
            thickness_mm: vec![0.0; 9],
        };
        assert!(build_lithophane_mesh(&zero_t, &ShapeProjection::Flat).is_err());
    }
}
