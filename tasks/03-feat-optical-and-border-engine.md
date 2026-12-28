# Task Envelope 03: Stage 2 Beer–Lambert Optical Transfer & Physical Borders

## Envelope Metadata
- **Branch Name:** `feat/None-optical-and-border-engine`
- **Precursor Branch:** `feat/None-image-prep-pipeline`
- **Scope:** `feat`
- **Target Files:**
  - `crates/litho-core/src/optical.rs`
  - `crates/litho-core/src/border.rs`
  - `crates/litho-core/src/lib.rs` (export Stage 2 symbols)
- **Commit Message Template:** `feat: implement beer-lambert optical thickness and border engine`

---

## Objective & Architectural Context
Convert the cached `PerceptualGrid` (`L ∈ [0, 1]`) into a physical thickness field `ThicknessGrid` (`t ∈ [t_min, t_max]` in millimeters) using true Beer–Lambert logarithmic light transmission, and pad physical-millimeter structural borders around the image.

Directly satisfies audit findings:
- **F-02:** Heightfield-native structural borders (`Framed`, `PedestalBase`, `Frameless`) without non-manifold through-holes.
- **F-06:** True Beer–Lambert inversion parameterized by material attenuation coefficient $\mu$ ($\text{mm}^{-1}$), replacing ad-hoc power-law gamma.
- **F-08:** Mandatory bottom bed-adhesion lip ($t = t_{\max}$ over $1.2\text{ mm}$) in `Frameless` mode so prints never balance on a $0.8\text{ mm}$ knife-edge.
- **F-09:** Physical millimeter border padding *outside* the image grid so outer photo pixels are never cropped or overwritten.

---

## Exact File & Symbol Specification

### 1. `crates/litho-core/src/optical.rs`
```rust
#[derive(Debug, Clone)]
pub struct ThicknessGrid {
    pub nx: usize,
    pub ny: usize,
    pub total_width_mm: f32,
    pub total_height_mm: f32,
    /// Physical thickness in millimeters, row-major (j = 0 is bottom y = 0).
    pub thickness_mm: Vec<f32>,
}

pub fn map_perceptual_to_thickness(
    grid: &PerceptualGrid,
    optical: &OpticalParams,
    px_per_mm: f32,
) -> ThicknessGrid;
```

#### Beer–Lambert Optical Transfer Formula
For each perceptual lightness value $L \in [0, 1]$ (or $1 - L$ if `optical.invert` is `true`):
- **Normal Regime ($\mu \ge 10^{-4}\text{ mm}^{-1}$):**
  $$T_{\min} = e^{-\mu t_{\max}}, \quad T_{\max} = e^{-\mu t_{\min}}$$
  $$T(L) = T_{\min} + L \cdot (T_{\max} - T_{\min})$$
  $$t(L) = -\frac{1}{\mu} \ln\big(T(L)\big)$$
- **Zero-Attenuation Limit ($\mu < 10^{-4}\text{ mm}^{-1}$):**
  $$t(L) = t_{\max} - L \cdot (t_{\max} - t_{\min})$$
- Clamp result strictly to `[optical.t_min_mm, optical.t_max_mm]`.
- Parallelize row computation via `rayon::prelude::*`.

### 2. `crates/litho-core/src/border.rs`
```rust
pub fn apply_physical_border(
    image_thickness: &ThicknessGrid,
    border: &BorderStyle,
    optical: &OpticalParams,
    px_per_mm: f32,
) -> ThicknessGrid;
```

#### Padding & Ramp Geometry (Physical Millimeters)
Let cell pitch be $\Delta = 1.0 / r_{\text{px/mm}}$:
1. **`BorderStyle::Framed { width_mm, ramp_mm }`:**
   - Pad $k_x = \text{round}(w_{\text{frame}} \cdot r_{\text{px/mm}})$ columns on left & right, and $k_y = \text{round}(w_{\text{frame}} \cdot r_{\text{px/mm}})$ rows on top & bottom.
   - Outer frame cells have constant thickness $t_{\max}$.
   - Inside the inner boundary over distance $d \in [0, w_{\text{ramp}}]$, smoothly blend between $t_{\max}$ and the underlying image thickness $t_{\text{img}}$ using linear (or smoothstep) chamfer weight $\alpha = \text{clamp}(d / w_{\text{ramp}}, 0, 1)$:
     $$t = (1 - \alpha)\, t_{\max} + \alpha\, t_{\text{img}}$$
2. **`BorderStyle::PedestalBase { width_mm, ramp_mm, base_height_mm, base_thickness_mm }`:**
   - Same perimeter padding as `Framed`, plus thickened bottom zone for $y \le \text{base\_height\_mm}$ smoothly ramped to `max(t_max_mm, base_thickness_mm)` (default `4.0 mm` thickness over `3.0 mm` height) for unassisted desk standing & bed adhesion.
3. **`BorderStyle::Frameless { bottom_lip_mm }`:**
   - Zero left/right/top padding; pad/overwrite bottom $k_{\text{lip}} = \max(1, \text{round}(\text{bottom\_lip\_mm} \cdot r_{\text{px/mm}}))$ rows at $t = t_{\max}$ (Fix **F-08**).

---

## Edge Cases & Guardrails
- `total_width_mm = (new_nx - 1) as f32 / px_per_mm` (or exact physical padding sum: `image.total_width_mm + 2.0 * pad_mm`), kept consistent with Stage 3 vertex coordinate spacing.
- Image pixels inside the un-ramped interior remain untouched by border padding (Fix **F-09**).
- If `ramp_mm == 0.0`, skip division and step cleanly from $t_{\max}$ frame to $t_{\text{img}}$.

---

## Acceptance Criteria & Verification Commands
1. Unit tests verify:
   - $L = 1.0 \implies t = t_{\min}$, $L = 0.0 \implies t = t_{\max}$ within $10^{-5}\text{ mm}$.
   - Midtone $L = 0.5$ with $\mu = 1.5$ yields $t < \frac{t_{\min} + t_{\max}}{2}$ (reflecting exponential light absorption).
   - Limit continuity: $|\text{thickness}(\mu = 10^{-5}) - \text{thickness}(\mu = 0)| < 10^{-4}\text{ mm}$.
   - `Framed` increases `(nx, ny)` without cropping central image samples.
   - `Frameless` enforces $t \ge t_{\max}$ across the bottom `bottom_lip_mm` band.
2. Run:
   ```bash
   cargo test -p litho-core optical border
   ```
