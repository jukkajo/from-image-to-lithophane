use std::sync::Arc;

use image::RgbaImage;

use crate::error::LithoError;
use crate::image_prep::{compute_grid_dimensions, prepare_perceptual_grid, PerceptualGrid};
use crate::types::ImagePrepParams;

/// Dirty-flag cache key covering Stage 1 inputs and resampling/filtering parameters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stage1Key {
    /// Deterministic hash of the canonical EXIF-oriented RGBA image.
    pub image_hash: u64,
    /// Resampled physical grid column count.
    pub nx: usize,
    /// Resampled physical grid row count.
    pub ny: usize,
    /// Whether adaptive CLAHE contrast enhancement is enabled.
    pub clahe_enabled: bool,
    /// Canonical IEEE-754 bit pattern of `ImagePrepParams::contrast`.
    pub contrast_bits: u32,
    /// Canonical IEEE-754 bit pattern of `ImagePrepParams::denoise_sigma`.
    pub denoise_sigma_bits: u32,
}

impl Stage1Key {
    /// Builds a Stage 1 cache key from an image hash and validated [`ImagePrepParams`].
    pub fn from_params(image_hash: u64, params: &ImagePrepParams) -> Result<Self, LithoError> {
        let (nx, ny) = compute_grid_dimensions(params)?;
        Ok(Self {
            image_hash,
            nx,
            ny,
            clahe_enabled: params.clahe_enabled,
            contrast_bits: canonical_f32_bits(params.contrast),
            denoise_sigma_bits: canonical_f32_bits(params.denoise_sigma),
        })
    }
}

/// Single-entry thread-safe-sharable (`Arc`) cache preventing redundant Stage 1 resampling and
/// filtering when only optical, border, or shape projection parameters change.
#[derive(Debug, Default)]
pub struct Stage1Cache {
    last: Option<(Stage1Key, Arc<PerceptualGrid>)>,
}

impl Stage1Cache {
    /// Returns the cached [`Arc<PerceptualGrid>`] on a matching [`Stage1Key`], or recomputes,
    /// caches, and returns a new perceptual grid.
    pub fn get_or_compute(
        &mut self,
        image_hash: u64,
        rgba: &RgbaImage,
        params: &ImagePrepParams,
    ) -> Result<Arc<PerceptualGrid>, LithoError> {
        let key = Stage1Key::from_params(image_hash, params)?;
        if let Some((cached_key, cached_grid)) = &self.last {
            if *cached_key == key {
                return Ok(Arc::clone(cached_grid));
            }
        }

        let grid = Arc::new(prepare_perceptual_grid(rgba, params)?);
        self.last = Some((key, Arc::clone(&grid)));
        Ok(grid)
    }
}

fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0_f32.to_bits()
    } else {
        value.to_bits()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::types::{BorderStyle, LithoParams, ShapeProjection};

    #[test]
    fn cache_hits_when_only_optical_border_or_shape_changes() {
        let img = RgbaImage::from_pixel(24, 18, Rgba([128, 128, 128, 255]));
        let mut cache = Stage1Cache::default();

        let params_a = LithoParams::default();
        let grid_a = cache.get_or_compute(42, &img, &params_a.image).unwrap();

        let mut params_b = params_a;
        params_b.optical.t_min_mm = 0.6;
        params_b.optical.t_max_mm = 3.6;
        params_b.optical.attenuation_mu = 2.1;
        params_b.shape = ShapeProjection::Cylinder {
            inner_radius_mm: 40.0,
        };
        params_b.border = BorderStyle::Frameless { bottom_lip_mm: 1.5 };

        let grid_b = cache.get_or_compute(42, &img, &params_b.image).unwrap();
        assert!(
            Arc::ptr_eq(&grid_a, &grid_b),
            "Stage 1 cache must return identical Arc when only Stage 2/3 params change"
        );
    }

    #[test]
    fn cache_misses_when_stage1_inputs_change() {
        let img = RgbaImage::from_pixel(24, 18, Rgba([128, 128, 128, 255]));
        let mut cache = Stage1Cache::default();
        let base = ImagePrepParams {
            width_mm: 12.0,
            height_mm: 10.0,
            px_per_mm: 2.0,
            ..ImagePrepParams::default()
        };

        let grid_base = cache.get_or_compute(100, &img, &base).unwrap();

        let mut diff_contrast = base;
        diff_contrast.contrast = 1.25;
        let grid_contrast = cache.get_or_compute(100, &img, &diff_contrast).unwrap();
        assert!(!Arc::ptr_eq(&grid_base, &grid_contrast));

        let mut diff_clahe = diff_contrast;
        diff_clahe.clahe_enabled = false;
        let grid_clahe = cache.get_or_compute(100, &img, &diff_clahe).unwrap();
        assert!(!Arc::ptr_eq(&grid_contrast, &grid_clahe));

        let mut diff_denoise = diff_clahe;
        diff_denoise.denoise_sigma = 0.2;
        let grid_denoise = cache.get_or_compute(100, &img, &diff_denoise).unwrap();
        assert!(!Arc::ptr_eq(&grid_clahe, &grid_denoise));

        let mut diff_res = diff_denoise;
        diff_res.px_per_mm = 3.0;
        let grid_res = cache.get_or_compute(100, &img, &diff_res).unwrap();
        assert!(!Arc::ptr_eq(&grid_denoise, &grid_res));

        let grid_hash = cache.get_or_compute(101, &img, &diff_res).unwrap();
        assert!(!Arc::ptr_eq(&grid_res, &grid_hash));
    }
}
