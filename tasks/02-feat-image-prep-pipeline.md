# Task Envelope 02: Stage 1 Image Prep, CIE $L^*$ Conversion & Dirty-Flag Cache

## Envelope Metadata
- **Branch Name:** `feat/None-image-prep-pipeline`
- **Precursor Branch:** `build/None-workspace-and-core-types`
- **Scope:** `feat`
- **Target Files:**
  - `crates/litho-core/src/image_prep.rs`
  - `crates/litho-core/src/cache.rs`
  - `crates/litho-core/src/lib.rs` (export Stage 1 symbols)
- **Commit Message Template:** `feat: implement stage 1 image prep and perceptual cache`

---

## Objective & Architectural Context
Implement deterministic Stage 1 image decoding, sRGB-to-CIE $L^*$ perceptual lightness conversion, optional CLAHE local contrast enhancement, $3 \times 3$ edge-preserving bilateral spike suppression, Lanczos3 physical resolution resampling, and a thread-safe dirty-flag cache.

Directly satisfies audit findings:
- **F-07:** Convert gamma-encoded sRGB bytes through linear RGB and Rec. 709 luminance $Y$ into perceptual CIE $L^*$ before optical thickness mapping.
- **F-10:** Cache Stage 1 output as `Arc<PerceptualGrid>` keyed on image hash and Stage 1 parameters so thickness/border/curve slider drags skip resampling (`< 8 ms` interactive loop).

---

## Exact File & Symbol Specification

### 1. `crates/litho-core/src/image_prep.rs`
```rust
#[derive(Debug, Clone)]
pub struct PerceptualGrid {
    pub nx: usize,
    pub ny: usize,
    /// Normalized CIE L* lightness in [0.0, 1.0], row-major (y = 0 at bottom or top; document convention consistently).
    pub data: Vec<f32>,
}

pub fn prepare_perceptual_grid(
    rgba: &image::RgbaImage,
    params: &ImagePrepParams,
) -> Result<PerceptualGrid, LithoError>;
```

#### Required Mathematical & Processing Steps
1. **Grid Dimension Clamping:**
   $$N_x = \max\big(2,\; \text{round}(W_{\text{mm}} \cdot r_{\text{px/mm}})\big), \quad N_y = \max\big(2,\; \text{round}(H_{\text{mm}} \cdot r_{\text{px/mm}})\big)$$
2. **Lanczos3 Resampling:**
   Resample the input image to $(N_x, N_y)$ using `image::imageops::FilterType::Lanczos3`.
   *(Note: Resampling before bilateral/CLAHE keeps per-pixel filtering $O(N_x N_y)$ instead of running on 12 MP raw photos.)*
3. **sRGB LUT $\to$ Linear RGB $\to$ Rec. 709 Luminance $\to$ CIE $L^*$:**
   Precompute `[f32; 256]` sRGB-to-linear lookup table:
   $$c_{\text{lin}} = \begin{cases} c / 12.92 & c \le 0.04045 \\ \big((c + 0.055) / 1.055\big)^{2.4} & c > 0.04045 \end{cases}$$
   Compute Rec. 709 linear luminance:
   $$Y = 0.2126 R_{\text{lin}} + 0.7152 G_{\text{lin}} + 0.0722 B_{\text{lin}}$$
   Convert to normalized CIE $L^* \in [0.0, 1.0]$:
   $$L = \begin{cases} 9.033 Y & Y \le 0.008856 \\ 1.16 Y^{1/3} - 0.16 & Y > 0.008856 \end{cases}$$
   Alpha-composite transparent pixels against pure white ($1.0$) so PNG transparency does not produce black voids.
4. **Optional CLAHE + Global Contrast:**
   If `params.clahe_enabled`, apply tiled Contrast Limited Adaptive Histogram Equalization (e.g., $8 \times 8$ tiles, clip limit `2.0`, bilinear tile interpolation). Then apply contrast pivot around `0.5` clamped to `[0.0, 1.0]`.
5. **Edge-Preserving $3 \times 3$ Bilateral Denoise:**
   When `params.denoise_sigma > 0.0`, apply a $3 \times 3$ spatial/range bilateral filter over the $N_x \times N_y$ grid to suppress 1-pixel JPEG ringing spikes while keeping sharp edges intact.

### 2. `crates/litho-core/src/cache.rs`
```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stage1Key {
    pub image_hash: u64,
    pub nx: usize,
    pub ny: usize,
    pub clahe_enabled: bool,
    pub contrast_bits: u32,
    pub denoise_sigma_bits: u32,
}

#[derive(Default)]
pub struct Stage1Cache {
    last: Option<(Stage1Key, std::sync::Arc<PerceptualGrid>)>,
}

impl Stage1Cache {
    pub fn get_or_compute(
        &mut self,
        image_hash: u64,
        rgba: &image::RgbaImage,
        params: &ImagePrepParams,
    ) -> Result<std::sync::Arc<PerceptualGrid>, LithoError>;
}
```

---

## Edge Cases & Guardrails
- **EXIF Orientation:** Provide `decode_image_with_exif(bytes: &[u8]) -> Result<(u64, image::RgbaImage), LithoError>` honoring EXIF orientation tags (1..8) if present, and hashing the canonical decoded bytes (`u64` FNV/SipHash) for `Stage1Key`.
- **Coordinate Y-Axis Convention:** Document clearly that row `j = 0` corresponds to the **bottom** of the physical print (`y = 0.0 mm`) and `j = ny - 1` corresponds to the **top** (`y = H_mm`), flipping image-space top-down rows once during `prepare_perceptual_grid`.
- **NaN-Free Output:** Assert every entry in `PerceptualGrid.data` is finite and clamped to `[0.0, 1.0]`.

---

## Acceptance Criteria & Verification Commands
1. Unit tests verify:
   - Pure black `(0,0,0)` maps to $L \approx 0.0$; pure white `(255,255,255)` maps to $L \approx 1.0$; mid-gray sRGB `(128,128,128)` maps close to perceptual $L \approx 0.535$ (not linear $0.215$).
   - 1-pixel isolated white spike in a black field is attenuated when `denoise_sigma > 0.0`.
   - `Stage1Cache::get_or_compute` returns an `Arc::ptr_eq` cache hit when only `OpticalParams` or `ShapeProjection` changes.
2. Run:
   ```bash
   cargo test -p litho-core image_prep cache
   ```
