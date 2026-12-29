# Task Envelope 05: Pure Rust `wgpu` Backlit Viewport & Zero-Clutter `egui` Desktop App

## Envelope Metadata
- **Branch Name:** `feat/None-gpu-viewport-and-gui`
- **Precursor Branch:** `feat/None-manifold-mesh-and-stl`
- **Scope:** `feat`
- **Target Files:**
  - `crates/litho-app/Cargo.toml`
  - `crates/litho-app/src/main.rs`
  - `crates/litho-app/src/state.rs`
  - `crates/litho-app/src/viewport.rs`
  - `crates/litho-app/src/shader.wgsl`
  - `crates/litho-app/src/sidebar.rs`
- **Commit Message Template:** `feat: implement wgpu backlit viewport and zero-clutter egui sidebar`

---

## Objective & Architectural Context
Build the native, offline-first desktop application in Pure Rust using `eframe` (`egui` + `wgpu`), featuring a zero-clutter 2-pane UI and real-time Backlit Beer–Lambert Subsurface Shader preview.

Directly satisfies audit findings:
- **F-05:** Eliminate IPC serialization bottlenecks by running `litho-core` and `wgpu` in the same native process, uploading vertex/thickness buffers directly via `wgpu::Queue::write_buffer` (`< 8 ms` interactive updates).
- **F-10:** Background worker thread integrates `Stage1Cache` with a generation/cancellation token so dragging thickness or curve sliders never drops UI frames.

---

## Exact File & Symbol Specification

### 1. `crates/litho-app/Cargo.toml`
- `eframe = { version = "0.29", features = ["wgpu"] }`
- `egui = "0.29"`
- `wgpu = "22"`
- `glam = "0.29"`
- `rfd = "0.15"` (native OS file open/save dialog)
- `litho-core = { path = "../litho-core" }`

### 2. `crates/litho-app/src/state.rs`
- `AppState` holding:
  - `params: LithoParams`
  - `loaded_image: Option<(u64, image::RgbaImage, String)>`
  - `preview_mode: PreviewMode` (`BacklitWarm3000K`, `BacklitDaylight6000K`, `WhitePlastic`)
  - `latest_report: Option<VerificationReport>`
  - `generation_id: Arc<AtomicU64>` (incremented on every slider change; worker drops stale jobs when `job_gen != generation_id.load(...)`)
  - `mpsc` / `crossbeam` channel from background meshing thread to UI thread (`MeshUpdate { generation, mesh, report }`).
- **Two-Resolution Strategy:**
  - Interactive preview clamps `px_per_mm` to `min(params.image.px_per_mm, 3.0)` during active slider drags (`~180k` tris, `< 8 ms` rebuild), then triggers full-resolution (`6.0 px/mm`) refinement on release/export.

### 3. `crates/litho-app/src/shader.wgsl` & `viewport.rs`
- Vertex layout:
  ```wgsl
  struct VertexIn {
      @location(0) position: vec3<f32>,
      @location(1) normal: vec3<f32>,
      @location(2) thickness: f32,
  };
  ```
- **Backlit Subsurface Transmission Fragment Shader:**
  - Computes transmitted radiance using Beer–Lambert attenuation:
    `let transmitted = light_color * exp(-mu * in.thickness);`
  - Blends subtle front-surface Lambertian relief shading (`ambient + 0.25 * diffuse`) with `transmitted` so both 3D relief ridges and the glowing backlit image are simultaneously legible.
  - `WhitePlastic` mode renders pure matte filament shading for surface inspection.
- Orbit/pan/zoom arcball camera with smooth mouse drag & scroll wheel inside `egui::PaintCallback`.

### 4. `crates/litho-app/src/sidebar.rs`
Strict **5-Section Progressive Disclosure Sidebar** (`~300 px` wide):
1. **Image:** `[Open / Replace Photo...]`, `[x] Auto-Tone (CLAHE)`, `Contrast` slider.
2. **Shape:** Segmented toggle `[Flat] [Arc] [Cylinder]` + conditional `Curve Angle` (`15°..180°`) or `Inner Radius`.
3. **Dimensions (mm):** `Width` / `Height` with aspect-ratio lock toggle.
4. **Thickness (mm):** `Min (Bright)` (`0.4..2.0`, default `0.8`) and `Max (Dark)` (`1.5..6.0`, default `3.0`).
5. **Border / Stand:** Segmented toggle `[Framed] [Pedestal Stand] [Frameless]` + `Frame Width`.
- Collapsible `> Advanced (Mesh & Optics)`: `Resolution (px/mm)`, `Attenuation μ`, `Denoise`, `Invert`.
- Primary CTA: `[ EXPORT .STL ]` with slicer orientation tooltip (*"Print vertically along Y-axis with 100% infill / 99 perimeters and a brim"*).
- Bottom viewport status pill: `✓ Watertight | W×H×T mm | N tris | M MB`.

---

## Edge Cases & Guardrails
- Never block the `eframe::App::update` thread on image decoding or STL writing; run export on a background thread and show non-blocking status feedback.
- Handle window resize and DPI scaling cleanly in `wgpu` depth buffer recreation.
- Display clear inline error banner if `LithoParams::validate()` fails or image decoding fails (no panics/`unwrap`).

---

## Acceptance Criteria & Verification Commands
1. `cargo check -p litho-app` and `cargo build -p litho-app` succeed with zero errors.
2. Unit tests in `state.rs` verify stale `generation_id` jobs are skipped without overwriting newer state.
3. Run:
   ```bash
   cargo test -p litho-app
   ```
