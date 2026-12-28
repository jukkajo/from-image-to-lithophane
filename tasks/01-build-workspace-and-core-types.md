# Task Envelope 01: Cargo Workspace Scaffold & Core Domain Types

## Envelope Metadata
- **Branch Name:** `build/None-workspace-and-core-types`
- **Precursor Branch:** `docs/None-master-plan`
- **Scope:** `build`
- **Target Files:**
  - `Cargo.toml` (workspace root)
  - `crates/litho-core/Cargo.toml`
  - `crates/litho-core/src/lib.rs`
  - `crates/litho-core/src/types.rs`
  - `crates/litho-core/src/error.rs`
  - `crates/litho-cli/Cargo.toml` + stub `src/main.rs`
  - `crates/litho-app/Cargo.toml` + stub `src/main.rs`
- **Commit Message Template:** `build: scaffold cargo workspace and core domain types`

---

## Objective & Architectural Context
Establish the Pure Rust Cargo workspace (`litho-core`, `litho-cli`, `litho-app`) and define the immutable, strongly validated parameter model shared across the headless CLI, core engine, and `eframe`/`wgpu` desktop application.

Addresses safety and printability guardrails from `MASTER_PLAN.md`:
- Hard thickness floor $t_{\min} \ge 0.4\text{ mm}$ (preventing slicer pinholes).
- Curvature inner-radius guard $R_{\text{inner}} > t_{\max}$ (preventing normal self-intersection).
- Physical XY resolution clamping $r_{\text{px/mm}} \in [1.0, 20.0]$ (preventing 1 GB+ triangle explosions).

---

## Exact File & Symbol Specification

### 1. Workspace `Cargo.toml`
Configure workspace `resolver = "2"` with shared `[workspace.package]` metadata (`edition = "2021"`, `license = "MIT OR Apache-2.0"`) and shared `[workspace.dependencies]`:
- `image = { version = "0.25", default-features = false, features = ["png", "jpeg", "webp"] }`
- `rayon = "1.10"`
- `bytemuck = { version = "1.18", features = ["derive"] }`
- `thiserror = "2.0"`
- `clap = { version = "4.5", features = ["derive"] }`

### 2. `crates/litho-core/src/error.rs`
```rust
#[derive(Debug, thiserror::Error)]
pub enum LithoError {
    #[error("invalid parameter `{field}`: {reason}")]
    InvalidParam { field: &'static str, reason: String },

    #[error("image decode error: {0}")]
    ImageDecode(String),

    #[error("manifold verification failed: {0}")]
    ManifoldViolation(String),

    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}
```

### 3. `crates/litho-core/src/types.rs`
Define the core structs and enums with `Default` and `Clone`/`Debug`/`PartialEq`:

- **`ShapeProjection`:**
  - `Flat`
  - `Arc { angle_deg: f32, inner_radius_mm: f32 }`
  - `Cylinder { inner_radius_mm: f32 }`
- **`BorderStyle`:**
  - `Framed { width_mm: f32, ramp_mm: f32 }`
  - `PedestalBase { width_mm: f32, ramp_mm: f32, base_height_mm: f32, base_thickness_mm: f32 }`
  - `Frameless { bottom_lip_mm: f32 }`
- **`OpticalParams`:**
  - `t_min_mm: f32` (default `0.8`)
  - `t_max_mm: f32` (default `3.0`)
  - `attenuation_mu: f32` (default `1.5`, unit $\text{mm}^{-1}$)
  - `invert: bool` (default `false`)
- **`ImagePrepParams`:**
  - `width_mm: f32` (default `120.0`)
  - `height_mm: f32` (default `90.0`)
  - `px_per_mm: f32` (default `6.0`)
  - `clahe_enabled: bool` (default `true`)
  - `contrast: f32` (default `1.0`, range `[0.5, 2.0]`)
  - `denoise_sigma: f32` (default `0.6`, range `[0.0, 2.0]`)
- **`LithoParams`:**
  - `image: ImagePrepParams`
  - `optical: OpticalParams`
  - `shape: ShapeProjection`
  - `border: BorderStyle`

Implement `LithoParams::validate(&self) -> Result<(), LithoError>`:
- Reject `NaN` or non-finite floats across all numeric fields.
- Enforce `optical.t_min_mm >= 0.4`.
- Enforce `optical.t_max_mm > optical.t_min_mm` and `optical.t_max_mm <= 15.0`.
- Enforce `optical.attenuation_mu >= 0.0`.
- Enforce `image.width_mm >= 10.0`, `image.height_mm >= 10.0`, and `image.px_per_mm` in `[1.0, 20.0]`.
- For `ShapeProjection::Arc { angle_deg, inner_radius_mm }`:
  - `angle_deg` in `(0.0, 359.9]`
  - `inner_radius_mm > optical.t_max_mm`
- For `ShapeProjection::Cylinder { inner_radius_mm }`:
  - `inner_radius_mm > optical.t_max_mm`
- For `BorderStyle::Frameless { bottom_lip_mm }`:
  - `bottom_lip_mm >= 1.2` (Fix **F-08** mandatory bed-adhesion lip).

---

## Edge Cases & Guardrails
- `BorderStyle` widths and ramps must be `>= 0.0` and finite.
- No `unwrap()` in validation paths; always return descriptive `LithoError::InvalidParam`.
- Keep `litho-core` completely free of GUI/windowing dependencies (`eframe`, `wgpu`).

---

## Acceptance Criteria & Verification Commands
1. `cargo check --workspace` passes cleanly with zero warnings.
2. Unit tests in `crates/litho-core/src/types.rs` verify:
   - `LithoParams::default().validate().is_ok()`
   - `t_min_mm < 0.4` returns `Err(LithoError::InvalidParam { field: "t_min_mm", .. })`
   - `Frameless { bottom_lip_mm: 0.5 }` returns `Err(LithoError::InvalidParam { .. })`
   - `Arc` / `Cylinder` with `inner_radius_mm <= t_max_mm` is rejected.
3. Run:
   ```bash
   cargo test -p litho-core
   ```
