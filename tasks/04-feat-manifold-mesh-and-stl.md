# Task Envelope 04: Stage 3 & 4 Manifold-by-Construction Mesh Engine & Binary STL Streamer

## Envelope Metadata
- **Branch Name:** `feat/None-manifold-mesh-and-stl`
- **Precursor Branch:** `feat/None-optical-and-border-engine`
- **Scope:** `feat`
- **Target Files:**
  - `crates/litho-core/src/projection.rs`
  - `crates/litho-core/src/mesh.rs`
  - `crates/litho-core/src/verify.rs`
  - `crates/litho-core/src/stl_writer.rs`
  - `crates/litho-core/src/lib.rs` (export Stage 3/4 symbols)
- **Commit Message Template:** `feat: implement manifold mesh engine, half-edge verifier, and binary stl writer`

---

## Objective & Architectural Context
Build the indexed, strictly watertight 2-manifold mesh builder, coordinate projectors (`Flat`, `Arc`, `Cylinder`), pre-flight half-edge/volume verifier, and zero-overhead streaming binary STL writer.

Directly satisfies audit findings:
- **F-01:** Flat back face uses a **Center-Vertex Perimeter Fan** connecting $(W/2, H/2, 0)$ to every boundary skirt vertex at $z=0$ — reducing back-face triangles by 99.6% with **zero collinear T-junctions**.
- **F-03:** Cylinder mode wraps column $N_x - 1 \to 0$ purely by vertex index (`(i + 1) % Nx`), guaranteeing **bit-exact** IEEE 754 vertex sharing across the $\theta = 0$ seam.
- **F-04:** Pre-flight verification runs a **Bit-Exact Half-Edge Parity Check** on the emitted STL triangle indices/coordinates, plus signed volume $V > 0$, non-degenerate triangle area, and finite-float checks.

---

## Exact File & Symbol Specification

### 1. `crates/litho-core/src/projection.rs` & `crates/litho-core/src/mesh.rs`
```rust
#[derive(Debug, Clone)]
pub struct IndexedMesh {
    /// Unique 3D vertices in millimeters.
    pub positions: Vec<[f32; 3]>,
    /// Outward-oriented CCW triangle index triples into `positions`.
    pub indices: Vec<[u32; 3]>,
    /// Per-vertex local physical thickness in mm (for backlit GPU preview shader).
    pub vertex_thickness: Vec<f32>,
}

pub fn build_lithophane_mesh(
    thickness: &ThicknessGrid,
    shape: &ShapeProjection,
) -> Result<IndexedMesh, LithoError>;
```

#### Topological Construction Rules
1. **Flat Mode (`ShapeProjection::Flat`):**
   - **Front Grid ($N_x \times N_y$):** $V_F(i, j) = (x_i, y_j, t_{i,j})$ where $x_i = \frac{i}{N_x - 1} W$, $y_j = \frac{j}{N_y - 1} H$.
   - **Back Perimeter Loop ($2(N_x-1) + 2(N_y-1)$ vertices):** Only perimeter vertices at $z = 0$ (no interior back-grid vertices).
   - **Back Center Vertex (1 vertex):** $V_{\text{center}} = (W/2, H/2, 0)$.
   - **Front Surface Tris:** $2(N_x - 1)(N_y - 1)$ outward ($+Z$) CCW triangles.
   - **4 Watertight Side Skirts:** Connect front boundary loop to back perimeter loop ($2 \times [2(N_x-1) + 2(N_y-1)]$ triangles).
   - **Back Center-Fan Tris:** Connect consecutive back perimeter vertices around the loop to $V_{\text{center}}$ with $-Z$ outward winding ($2(N_x - 1) + 2(N_y - 1)$ triangles). Every skirt edge at $z=0$ shares its exact two endpoint indices with one back-fan triangle.
2. **Arc Mode (`ShapeProjection::Arc { angle_deg, inner_radius_mm }`):**
   - $\theta_i = \left(\frac{i}{N_x - 1} - 0.5\right) \theta_{\text{rad}}$
   - $V_B(i, j) = (R \sin\theta_i,\; y_j,\; R \cos\theta_i)$, $V_F(i, j) = ((R + t_{i,j})\sin\theta_i,\; y_j,\; (R + t_{i,j})\cos\theta_i)$
   - Full $N_x \times N_y$ front and back grids + 4 watertight side skirts.
3. **Cylinder Mode (`ShapeProjection::Cylinder { inner_radius_mm }`):**
   - $N_x$ columns with $\theta_i = \frac{2\pi i}{N_x}$ for $i \in [0, N_x - 1]$.
   - Column $i = N_x - 1$ connects directly to `next_i = (i + 1) % Nx` by **vertex index** (no duplicate seam vertices).
   - Full annular top skirt ($j = N_y - 1$) and bottom skirt ($j = 0$); zero left/right side skirts (Genus-1 closed tube).

### 2. `crates/litho-core/src/verify.rs`
```rust
#[derive(Debug, Clone)]
pub struct VerificationReport {
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub open_edges: usize,
    pub non_manifold_edges: usize,
    pub signed_volume_mm3: f64,
    pub min_area_mm2: f64,
}

pub fn verify_manifold(mesh: &IndexedMesh) -> Result<VerificationReport, LithoError>;
```
Checks performed before export:
1. All coordinates finite (`!is_nan() && !is_infinite()`).
2. **Bit-exact coordinate-keyed Half-Edge Map:** Map each triangle's directed edges `([u32; 3] position bits)` to counts. Verify:
   - `open_edges == 0` (every directed edge $(A, B)$ has a matching $(B, A)$).
   - `non_manifold_edges == 0` (every undirected edge has count `== 2`, i.e., 1 forward + 1 reverse).
   - Note: Key by **quantized/bit-exact vertex coordinates** `[u32; 3]` (`f.to_bits()`, normalizing `-0.0` to `+0.0`), catching any coordinate-level cracks even after unindexing into STL triangles.
3. **Signed Volume:** $\sum \frac{1}{6} v_0 \cdot (v_1 \times v_2) > 0.0$ (proves global outward winding).
4. **Non-Degenerate Area:** Every triangle $\frac{1}{2}\|(v_1 - v_0) \times (v_2 - v_0)\| > 10^{-9}\text{ mm}^2$.

### 3. `crates/litho-core/src/stl_writer.rs`
```rust
pub fn write_binary_stl<W: std::io::Write>(
    mesh: &IndexedMesh,
    writer: W,
) -> Result<u64, LithoError>;
```
- Writes 80-byte ASCII header (`"Lithophane Studio Binary STL"` padded with `0u8`).
- Writes `u32` little-endian triangle count.
- Streams packed 50-byte records (`normal: [f32; 3]`, `v0: [f32; 3]`, `v1: [f32; 3]`, `v2: [f32; 3]`, `attr: u16 = 0`) using `BufWriter::with_capacity(65536, writer)` and `bytemuck::bytes_of`.
- Returns exact byte count (`84 + 50 * indices.len() as u64`).

---

## Edge Cases & Guardrails
- Normalize `-0.0_f32` to `0.0_f32` in bit-exact edge checks.
- Verify unit-normal calculation safely handles small triangles without `NaN` (verify `len > 0.0`).
- Ensure `indices.len() <= u32::MAX` (guaranteed for reasonable physical grids, check cleanly).

---

## Acceptance Criteria & Verification Commands
1. Unit tests verify:
   - `Flat` mode passes `verify_manifold` with `open_edges == 0`, `non_manifold_edges == 0`, `signed_volume_mm3 > 0.0`, and back-face triangle count equals `2*(nx-1) + 2*(ny-1)`.
   - `Arc` mode (e.g., `60 deg`) passes `verify_manifold` with 0 open/non-manifold edges.
   - `Cylinder` mode passes `verify_manifold` with 0 seam cracks (`open_edges == 0`) and positive volume.
   - `write_binary_stl` outputs exact byte length `84 + 50 * triangle_count`.
2. Run:
   ```bash
   cargo test -p litho-core projection mesh verify stl_writer
   ```
