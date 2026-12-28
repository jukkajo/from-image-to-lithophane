use std::borrow::Cow;
use std::io::Cursor;
use std::sync::OnceLock;

use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};

use crate::error::LithoError;
use crate::types::ImagePrepParams;

/// Normalized CIE L* perceptual lightness grid resampled to physical printer resolution.
#[derive(Debug, Clone)]
pub struct PerceptualGrid {
    /// Grid columns along the horizontal print axis.
    pub nx: usize,
    /// Grid rows along the vertical print axis.
    pub ny: usize,
    /// Normalized CIE L* lightness in `[0.0, 1.0]`, row-major (`j * nx + i`).
    ///
    /// Convention: row `j = 0` corresponds to the **bottom** of the physical print (`y = 0.0 mm`)
    /// and row `j = ny - 1` corresponds to the **top** (`y = H_mm`).
    pub data: Vec<f32>,
}

impl PerceptualGrid {
    /// Returns the normalized CIE L* lightness at column `i` and bottom-up row `j`.
    pub fn get(&self, i: usize, j: usize) -> f32 {
        self.data[j * self.nx + i]
    }
}

/// Computes the physical `(nx, ny)` grid resolution clamped to at least 2x2 samples.
pub fn compute_grid_dimensions(params: &ImagePrepParams) -> Result<(usize, usize), LithoError> {
    params.validate()?;

    let nx_f = (params.width_mm * params.px_per_mm).round().max(2.0);
    let ny_f = (params.height_mm * params.px_per_mm).round().max(2.0);

    if !nx_f.is_finite() || nx_f > u32::MAX as f32 {
        return Err(LithoError::InvalidParam {
            field: "width_mm",
            reason: "computed grid width exceeds supported u32 bounds".into(),
        });
    }
    if !ny_f.is_finite() || ny_f > u32::MAX as f32 {
        return Err(LithoError::InvalidParam {
            field: "height_mm",
            reason: "computed grid height exceeds supported u32 bounds".into(),
        });
    }

    Ok((nx_f as usize, ny_f as usize))
}

/// Decodes raw encoded image bytes, applies EXIF orientation tags (1..8), and returns a
/// canonical `(image_hash, RgbaImage)` pair.
pub fn decode_image_with_exif(bytes: &[u8]) -> Result<(u64, RgbaImage), LithoError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| LithoError::ImageDecode(e.to_string()))?;

    let mut decoder = reader
        .into_decoder()
        .map_err(|e| LithoError::ImageDecode(e.to_string()))?;

    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);

    let mut dynamic =
        DynamicImage::from_decoder(decoder).map_err(|e| LithoError::ImageDecode(e.to_string()))?;
    dynamic.apply_orientation(orientation);

    let rgba = dynamic.to_rgba8();
    if rgba.width() == 0 || rgba.height() == 0 {
        return Err(LithoError::ImageDecode(
            "decoded image has zero width or height".into(),
        ));
    }

    let hash = fnv1a_rgba_hash(&rgba);
    Ok((hash, rgba))
}

/// Runs Stage 1 image preparation: Lanczos3 physical resampling, sRGB LUT -> CIE L* lightness
/// conversion (with bottom-up Y-flip and white alpha compositing), optional CLAHE, global
/// contrast pivot, and optional 3x3 edge-preserving bilateral spike suppression.
pub fn prepare_perceptual_grid(
    rgba: &RgbaImage,
    params: &ImagePrepParams,
) -> Result<PerceptualGrid, LithoError> {
    if rgba.width() == 0 || rgba.height() == 0 {
        return Err(LithoError::ImageDecode(
            "input image has zero width or height".into(),
        ));
    }

    let (nx, ny) = compute_grid_dimensions(params)?;

    let resampled: Cow<'_, RgbaImage> =
        if rgba.width() as usize == nx && rgba.height() as usize == ny {
            Cow::Borrowed(rgba)
        } else {
            Cow::Owned(image::imageops::resize(
                rgba,
                nx as u32,
                ny as u32,
                FilterType::Lanczos3,
            ))
        };

    let lut = srgb_to_linear_lut();
    let mut data = Vec::with_capacity(nx * ny);

    // Flip image-space top-down rows once so row j = 0 is the physical print bottom (y = 0 mm).
    for j in 0..ny {
        let src_y = (ny - 1 - j) as u32;
        for i in 0..nx {
            let [r, g, b, a] = resampled.get_pixel(i as u32, src_y).0;
            let alpha = f32::from(a) / 255.0;
            let inv_alpha = 1.0 - alpha;

            // Alpha-composite against pure white (1.0) in linear RGB so transparent regions do not create dark voids.
            let r_lin = lut[usize::from(r)] * alpha + inv_alpha;
            let g_lin = lut[usize::from(g)] * alpha + inv_alpha;
            let b_lin = lut[usize::from(b)] * alpha + inv_alpha;

            let y = (0.2126 * r_lin + 0.7152 * g_lin + 0.0722 * b_lin).clamp(0.0, 1.0);
            let lightness = luminance_to_cie_l_star(y);
            data.push(lightness);
        }
    }

    if params.clahe_enabled {
        apply_clahe(&mut data, nx, ny);
    }

    if (params.contrast - 1.0).abs() > f32::EPSILON {
        for v in &mut data {
            *v = ((*v - 0.5) * params.contrast + 0.5).clamp(0.0, 1.0);
        }
    }

    if params.denoise_sigma > 0.0 {
        data = apply_bilateral_3x3(&data, nx, ny, params.denoise_sigma);
    }

    for v in &mut data {
        debug_assert!(v.is_finite(), "PerceptualGrid contains non-finite value");
        *v = v.clamp(0.0, 1.0);
    }

    Ok(PerceptualGrid { nx, ny, data })
}

fn srgb_to_linear_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0_f32; 256];
        for (idx, slot) in table.iter_mut().enumerate() {
            let c = idx as f32 / 255.0;
            *slot = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
        }
        table
    })
}

fn luminance_to_cie_l_star(y: f32) -> f32 {
    let l = if y <= 0.008856 {
        9.033 * y
    } else {
        1.16 * y.cbrt() - 0.16
    };
    l.clamp(0.0, 1.0)
}

fn fnv1a_rgba_hash(rgba: &RgbaImage) -> u64 {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = FNV_OFFSET_BASIS;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(FNV_PRIME);
        }
    };

    feed(&mut hash, &rgba.width().to_le_bytes());
    feed(&mut hash, &rgba.height().to_le_bytes());
    feed(&mut hash, rgba.as_raw());
    hash
}

fn apply_clahe(data: &mut [f32], nx: usize, ny: usize) {
    const CLIP_LIMIT_FACTOR: f32 = 2.0;

    let tx_count = nx.clamp(1, 8);
    let ty_count = ny.clamp(1, 8);

    let x_bounds: Vec<(usize, usize)> = (0..tx_count)
        .map(|tx| (tx * nx / tx_count, (tx + 1) * nx / tx_count))
        .collect();
    let y_bounds: Vec<(usize, usize)> = (0..ty_count)
        .map(|ty| (ty * ny / ty_count, (ty + 1) * ny / ty_count))
        .collect();

    let x_centers: Vec<f32> = x_bounds
        .iter()
        .map(|&(s, e)| 0.5 * (s + e) as f32 - 0.5)
        .collect();
    let y_centers: Vec<f32> = y_bounds
        .iter()
        .map(|&(s, e)| 0.5 * (s + e) as f32 - 0.5)
        .collect();

    let mut tile_luts = Vec::with_capacity(tx_count * ty_count);
    for &(y0, y1) in &y_bounds {
        for &(x0, x1) in &x_bounds {
            tile_luts.push(build_tile_lut(data, nx, x0, x1, y0, y1, CLIP_LIMIT_FACTOR));
        }
    }

    let snapshot = data.to_vec();
    for j in 0..ny {
        let (ty0, ty1, wy) = bracket_tile_center(j as f32, &y_centers);
        for i in 0..nx {
            let (tx0, tx1, wx) = bracket_tile_center(i as f32, &x_centers);
            let idx = j * nx + i;
            let bin = quantize_bin(snapshot[idx]);

            let l00 = tile_luts[ty0 * tx_count + tx0][bin];
            let l10 = tile_luts[ty0 * tx_count + tx1][bin];
            let l01 = tile_luts[ty1 * tx_count + tx0][bin];
            let l11 = tile_luts[ty1 * tx_count + tx1][bin];

            let top = l00 + (l10 - l00) * wx;
            let bottom = l01 + (l11 - l01) * wx;
            data[idx] = (top + (bottom - top) * wy).clamp(0.0, 1.0);
        }
    }
}

fn build_tile_lut(
    data: &[f32],
    nx: usize,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    clip_factor: f32,
) -> [f32; 256] {
    let mut hist = [0_usize; 256];
    let mut count = 0_usize;
    let mut min_bin = 255_usize;
    let mut max_bin = 0_usize;

    for j in y0..y1 {
        let row = j * nx;
        for i in x0..x1 {
            let bin = quantize_bin(data[row + i]);
            hist[bin] += 1;
            count += 1;
            min_bin = min_bin.min(bin);
            max_bin = max_bin.max(bin);
        }
    }

    if count == 0 || min_bin == max_bin {
        return identity_lut();
    }

    let clip = ((clip_factor * count as f32 / 256.0).ceil() as usize).max(1);
    let mut excess = 0_usize;
    for bin_count in &mut hist {
        if *bin_count > clip {
            excess += *bin_count - clip;
            *bin_count = clip;
        }
    }

    let base_add = excess / 256;
    let rem = excess % 256;
    for (idx, bin_count) in hist.iter_mut().enumerate() {
        *bin_count += base_add + usize::from(idx < rem);
    }

    let mut lut = [0.0_f32; 256];
    let mut cdf = 0_usize;
    let mut cdf_min = None;

    for (idx, &bin_count) in hist.iter().enumerate() {
        cdf += bin_count;
        if cdf > 0 && cdf_min.is_none() {
            cdf_min = Some(cdf);
        }
        let min_val = cdf_min.unwrap_or(0);
        let denom = count.saturating_sub(min_val).max(1) as f32;
        lut[idx] = (cdf.saturating_sub(min_val) as f32 / denom).clamp(0.0, 1.0);
    }

    lut
}

fn identity_lut() -> [f32; 256] {
    let mut lut = [0.0_f32; 256];
    for (idx, slot) in lut.iter_mut().enumerate() {
        *slot = idx as f32 / 255.0;
    }
    lut
}

fn bracket_tile_center(pos: f32, centers: &[f32]) -> (usize, usize, f32) {
    debug_assert!(!centers.is_empty());
    let last = centers.len() - 1;
    if last == 0 || pos <= centers[0] {
        return (0, 0, 0.0);
    }
    if pos >= centers[last] {
        return (last, last, 0.0);
    }

    for t in 0..last {
        let c0 = centers[t];
        let c1 = centers[t + 1];
        if pos <= c1 {
            let span = c1 - c0;
            let w = if span > f32::EPSILON {
                ((pos - c0) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return (t, t + 1, w);
        }
    }

    (last, last, 0.0)
}

fn quantize_bin(value: f32) -> usize {
    (value * 255.0).round().clamp(0.0, 255.0) as usize
}

fn apply_bilateral_3x3(data: &[f32], nx: usize, ny: usize, range_sigma: f32) -> Vec<f32> {
    const SPATIAL_SIGMA: f32 = 1.0;
    let inv_two_sigma_s2 = 1.0_f32 / (2.0 * SPATIAL_SIGMA * SPATIAL_SIGMA);
    let inv_two_sigma_r2 = 1.0_f32 / (2.0 * range_sigma * range_sigma);

    let mut out = Vec::with_capacity(data.len());

    for j in 0..ny {
        for i in 0..nx {
            let center = data[j * nx + i];
            let mut sum_weight = 0.0_f32;
            let mut sum_weighted_val = 0.0_f32;

            for dj in -1_isize..=1 {
                let nj = j as isize + dj;
                if nj < 0 || nj >= ny as isize {
                    continue;
                }
                for di in -1_isize..=1 {
                    let ni = i as isize + di;
                    if ni < 0 || ni >= nx as isize {
                        continue;
                    }

                    let neighbor = data[nj as usize * nx + ni as usize];
                    let dist2 = (di * di + dj * dj) as f32;
                    let diff = neighbor - center;
                    let w = (-dist2 * inv_two_sigma_s2 - diff * diff * inv_two_sigma_r2).exp();

                    sum_weight += w;
                    sum_weighted_val += w * neighbor;
                }
            }

            let filtered = if sum_weight > 0.0 {
                (sum_weighted_val / sum_weight).clamp(0.0, 1.0)
            } else {
                center
            };
            out.push(filtered);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;

    fn raw_linear_params(width_mm: f32, height_mm: f32, px_per_mm: f32) -> ImagePrepParams {
        ImagePrepParams {
            width_mm,
            height_mm,
            px_per_mm,
            clahe_enabled: false,
            contrast: 1.0,
            denoise_sigma: 0.0,
        }
    }

    #[test]
    fn cie_l_star_reference_tones_match_perceptual_curve() {
        let params = raw_linear_params(10.0, 10.0, 1.0); // 10x10 exact match
        for (rgb, expected, tol) in [
            ([0, 0, 0, 255], 0.0_f32, 1e-6_f32),
            ([255, 255, 255, 255], 1.0_f32, 1e-5_f32),
            ([128, 128, 128, 255], 0.535_f32, 0.005_f32),
        ] {
            let img = RgbaImage::from_pixel(10, 10, Rgba(rgb));
            let grid = prepare_perceptual_grid(&img, &params).unwrap();
            let v = grid.get(5, 5);
            assert!(
                (v - expected).abs() <= tol,
                "rgb={rgb:?}: got {v}, expected {expected} +/- {tol}"
            );
            if rgb[0] == 128 {
                assert!(
                    (v - 0.215).abs() > 0.25,
                    "mid-gray must be perceptual L*, not linear Y (~0.215): got {v}"
                );
            }
        }
    }

    #[test]
    fn transparent_pixels_composite_against_pure_white() {
        let params = raw_linear_params(10.0, 10.0, 1.0);
        let transparent_black = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 0]));
        let grid = prepare_perceptual_grid(&transparent_black, &params).unwrap();
        assert!(
            (grid.get(5, 5) - 1.0).abs() < 1e-5,
            "fully transparent pixel should composite to white (1.0), got {}",
            grid.get(5, 5)
        );
    }

    #[test]
    fn y_axis_flips_so_row_zero_is_print_bottom() {
        let params = raw_linear_params(10.0, 10.0, 1.0);
        let mut img = RgbaImage::new(10, 10);
        for y in 0..10 {
            let color = if y < 5 {
                Rgba([255, 255, 255, 255]) // image top
            } else {
                Rgba([0, 0, 0, 255]) // image bottom
            };
            for x in 0..10 {
                img.put_pixel(x, y, color);
            }
        }

        let grid = prepare_perceptual_grid(&img, &params).unwrap();
        assert!(grid.get(5, 0) < 1e-5, "bottom row j=0 should be black");
        assert!(
            (grid.get(5, grid.ny - 1) - 1.0).abs() < 1e-5,
            "top row j=ny-1 should be white"
        );
    }

    #[test]
    fn bilateral_filter_suppresses_isolated_spike_and_preserves_step_edge() {
        let mut img = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
        img.put_pixel(5, 5, Rgba([255, 255, 255, 255]));

        let off = raw_linear_params(10.0, 10.0, 1.0);
        let grid_off = prepare_perceptual_grid(&img, &off).unwrap();
        assert!((grid_off.get(5, 4) - 1.0).abs() < 1e-5);

        let mut on = off;
        on.denoise_sigma = 0.6;
        let grid_on = prepare_perceptual_grid(&img, &on).unwrap();
        let spike_val = grid_on.get(5, 4);
        assert!(
            spike_val < 0.75,
            "expected isolated spike attenuation with denoise_sigma=0.6, got {spike_val}"
        );

        let mut step = RgbaImage::new(10, 10);
        for y in 0..10 {
            for x in 0..10 {
                let px = if x < 5 {
                    Rgba([0, 0, 0, 255])
                } else {
                    Rgba([255, 255, 255, 255])
                };
                step.put_pixel(x, y, px);
            }
        }
        let step_grid = prepare_perceptual_grid(&step, &on).unwrap();
        assert!(step_grid.get(4, 5) < 0.15, "dark side of edge blurred");
        assert!(step_grid.get(5, 5) > 0.85, "bright side of edge blurred");
    }

    #[test]
    fn clahe_expands_narrow_band_contrast_and_stays_finite() {
        let mut img = RgbaImage::new(16, 16);
        for y in 0..16 {
            for x in 0..16 {
                let v = 100 + ((x + y) / 2) as u8;
                img.put_pixel(x, y, Rgba([v, v, v, 255]));
            }
        }

        let no_clahe = raw_linear_params(16.0, 16.0, 1.0);
        let grid_plain = prepare_perceptual_grid(&img, &no_clahe).unwrap();
        let plain_span = span(&grid_plain.data);

        let mut with_clahe = no_clahe;
        with_clahe.clahe_enabled = true;
        let grid_clahe = prepare_perceptual_grid(&img, &with_clahe).unwrap();
        let clahe_span = span(&grid_clahe.data);

        assert!(
            clahe_span > plain_span * 2.0,
            "CLAHE should expand narrow gradient span: plain={plain_span}, clahe={clahe_span}"
        );
        for &v in &grid_clahe.data {
            assert!(v.is_finite() && (0.0..=1.0).contains(&v));
        }
    }

    #[test]
    fn decode_image_with_exif_applies_orientation_6_and_hashes_deterministically() {
        let mut raw = RgbaImage::from_pixel(4, 2, Rgba([0, 0, 0, 255]));
        raw.put_pixel(0, 0, Rgba([255, 255, 255, 255]));

        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(raw.clone())
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .unwrap();
        let (h1, decoded_png) = decode_image_with_exif(&png_bytes).unwrap();
        let (h2, _) = decode_image_with_exif(&png_bytes).unwrap();
        assert_eq!(h1, h2);
        assert_eq!(decoded_png.dimensions(), (4, 2));

        let mut jpeg_bytes = Vec::new();
        DynamicImage::ImageRgba8(raw)
            .into_rgb8()
            .write_to(&mut Cursor::new(&mut jpeg_bytes), ImageFormat::Jpeg)
            .unwrap();
        let jpeg_with_exif = inject_exif_orientation(&jpeg_bytes, 6);

        let (_, rotated) = decode_image_with_exif(&jpeg_with_exif).unwrap();
        assert_eq!(rotated.dimensions(), (2, 4));
        // Orientation 6 (Rotate 90 CW): (x=0, y=0) in 4x2 maps to (x=1, y=0) in 2x4.
        let corner = rotated.get_pixel(1, 0).0;
        let opposite = rotated.get_pixel(0, 0).0;
        assert!(
            corner[0] > 200 && opposite[0] < 40,
            "expected white marker rotated to (1,0): corner={corner:?}, opposite={opposite:?}"
        );
    }

    #[test]
    fn rejects_zero_dimension_image_and_invalid_params() {
        let zero = RgbaImage::new(0, 10);
        let params = ImagePrepParams::default();
        assert!(matches!(
            prepare_perceptual_grid(&zero, &params),
            Err(LithoError::ImageDecode(_))
        ));

        let valid_img = RgbaImage::from_pixel(10, 10, Rgba([128, 128, 128, 255]));
        let bad_params = ImagePrepParams {
            width_mm: 5.0,
            ..ImagePrepParams::default()
        };
        assert!(matches!(
            prepare_perceptual_grid(&valid_img, &bad_params),
            Err(LithoError::InvalidParam {
                field: "width_mm",
                ..
            })
        ));
    }

    fn span(values: &[f32]) -> f32 {
        let min = values.iter().copied().fold(f32::INFINITY, f32::min);
        let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        max - min
    }

    fn inject_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));
        let mut tiff = Vec::new();
        // Big-endian TIFF header + IFD0 with single Orientation tag (0x0112).
        tiff.extend_from_slice(b"MM\x00\x2A");
        tiff.extend_from_slice(&8_u32.to_be_bytes());
        tiff.extend_from_slice(&1_u16.to_be_bytes());
        tiff.extend_from_slice(&0x0112_u16.to_be_bytes());
        tiff.extend_from_slice(&3_u16.to_be_bytes()); // SHORT
        tiff.extend_from_slice(&1_u32.to_be_bytes()); // count = 1
        tiff.extend_from_slice(&orientation.to_be_bytes());
        tiff.extend_from_slice(&0_u16.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes()); // next IFD offset = 0

        let payload_len = (2 + 6 + tiff.len()) as u16;
        let mut out = Vec::with_capacity(jpeg.len() + 4 + 6 + tiff.len());
        out.extend_from_slice(&jpeg[..2]);
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&payload_len.to_be_bytes());
        out.extend_from_slice(b"Exif\x00\x00");
        out.extend_from_slice(&tiff);
        out.extend_from_slice(&jpeg[2..]);
        out
    }
}
