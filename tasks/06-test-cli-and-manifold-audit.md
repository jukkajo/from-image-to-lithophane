# Task Envelope 06: Headless CLI Runner & Exhaustive Manifold Verification Suite

## Envelope Metadata
- **Branch Name:** `test/None-cli-and-manifold-audit`
- **Precursor Branch:** `feat/None-gpu-viewport-and-gui`
- **Scope:** `test`
- **Target Files:**
  - `crates/litho-cli/Cargo.toml`
  - `crates/litho-cli/src/main.rs`
  - `crates/litho-core/tests/manifold_audit.rs`
- **Commit Message Template:** `test: add headless cli and exhaustive manifold audit suite`

---

## Objective & Architectural Context
Implement the scriptable headless CLI (`litho-cli`) for batch conversions and build an exhaustive automated test suite proving that every shape/border combination satisfies strict 2-manifold topology, signed volume, physical dimension invariants, and `< 150 ms` end-to-end meshing speed.

---

## Exact File & Symbol Specification

### 1. `crates/litho-cli/src/main.rs`
Expose clean CLI subcommands via `clap`:
```text
litho-cli convert <INPUT> -o <OUTPUT.stl>
  --width <MM>          [default: 120.0]
  --height <MM>         (optional; preserves aspect ratio if omitted)
  --px-per-mm <VAL>     [default: 6.0]
  --shape <flat|arc|cylinder> [default: arc]
  --angle <DEG>         [default: 60.0]
  --radius <MM>         (optional inner radius)
  --t-min <MM>          [default: 0.8]
  --t-max <MM>          [default: 3.0]
  --mu <VAL>            [default: 1.5]
  --border <framed|pedestal|frameless> [default: framed]
  --border-width <MM>   [default: 3.0]
  --no-clahe
  --invert
```
- Runs Stage 1 $\to$ Stage 2 $\to$ Stage 3 $\to$ `verify_manifold` $\to$ `write_binary_stl`.
- Prints concise verification summary to stdout (`Watertight: true | Tris: N | Volume: V mm³ | Size: B bytes | Elapsed: T ms`).
- Exits non-zero cleanly with human-readable message on invalid params or I/O errors.

### 2. `crates/litho-core/tests/manifold_audit.rs`
Synthesize deterministic in-memory test images (no external binary fixtures needed):
1. **Linear Gradient** (0..255 horizontal + vertical).
2. **High-Frequency Checkerboard** (stress-tests edge jumps & ramp transitions).
3. **1-Pixel White Spike on Black Field** (stress-tests bilateral denoise & minimum thickness floor).

Execute full matrix assertions over:
- **Shapes:** `Flat`, `Arc { angle_deg: 60.0, inner_radius_mm: 50.0 }`, `Cylinder { inner_radius_mm: 40.0 }`
- **Borders:** `Framed`, `PedestalBase`, `Frameless`

Assert on **every** $(3 \times 3 \times 3 = 27)$ generated STL buffer:
1. `verify_manifold(&mesh)` passes with `open_edges == 0`, `non_manifold_edges == 0`, `signed_volume_mm3 > 0.0`, `min_area_mm2 > 1e-9`.
2. **Raw STL Re-Parse Audit:** Parse back the written binary STL bytes triangle-by-triangle, hash every `[u32; 3]` coordinate bit-triple, and verify that the raw emitted STL soup has `0` unpaired half-edges and `file_bytes.len() == 84 + 50 * tri_count`.
3. **T-Junction Check (Flat Mode):** Verify no boundary vertex lies strictly inside the interior of another triangle's edge.
4. **Performance Target (`--release`):** Assert that a $120 \times 90\text{ mm}$ at $6\text{ px/mm}$ ($720 \times 540$) Stage 2 + Stage 3 + Binary STL buffer write completes in `< 150 ms` (log timing in test output).

---

## Edge Cases & Guardrails
- Test aspect-ratio auto-calculation in `litho-cli` when `--height` is omitted.
- Ensure `test` targets clean up any temporary files (prefer `Vec<u8>` in-memory writers for STL roundtrip checks).

---

## Acceptance Criteria & Verification Commands
1. All 27 matrix permutations pass manifold & raw-STL roundtrip checks.
2. CLI integration test verifies end-to-end conversion of a generated PNG to a valid binary STL file.
3. Run:
   ```bash
   cargo test --workspace
   cargo test --release -p litho-core --test manifold_audit -- --nocapture
   ```
