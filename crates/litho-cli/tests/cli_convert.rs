use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use image::{Rgba, RgbaImage};

static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), id));
        std::fs::create_dir_all(&dir).expect("create temp test directory");
        Self { path: dir }
    }

    fn child(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn read_f32_le(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes.try_into().expect("4-byte float slice"))
}

fn verify_stl_soup_watertight(bytes: &[u8]) {
    assert!(bytes.len() >= 84, "STL missing 84-byte header");
    let tri_count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    assert!(tri_count > 0, "STL must contain triangles");
    assert_eq!(bytes.len(), 84 + 50 * tri_count, "STL byte count mismatch");

    let mut edges: HashMap<([u32; 3], [u32; 3]), (u32, u32)> =
        HashMap::with_capacity(tri_count * 3 / 2);
    let mut signed_volume_6 = 0.0_f64;

    for idx in 0..tri_count {
        let rec = &bytes[84 + idx * 50..84 + (idx + 1) * 50];
        let v0 = [
            read_f32_le(&rec[12..16]),
            read_f32_le(&rec[16..20]),
            read_f32_le(&rec[20..24]),
        ];
        let v1 = [
            read_f32_le(&rec[24..28]),
            read_f32_le(&rec[28..32]),
            read_f32_le(&rec[32..36]),
        ];
        let v2 = [
            read_f32_le(&rec[36..40]),
            read_f32_le(&rec[40..44]),
            read_f32_le(&rec[44..48]),
        ];

        for v in [v0, v1, v2] {
            assert!(v.iter().all(|c| c.is_finite()), "non-finite STL coordinate");
        }

        let d0 = [v0[0] as f64, v0[1] as f64, v0[2] as f64];
        let d1 = [v1[0] as f64, v1[1] as f64, v1[2] as f64];
        let d2 = [v2[0] as f64, v2[1] as f64, v2[2] as f64];
        let cross_12 = [
            d1[1] * d2[2] - d1[2] * d2[1],
            d1[2] * d2[0] - d1[0] * d2[2],
            d1[0] * d2[1] - d1[1] * d2[0],
        ];
        signed_volume_6 += d0[0] * cross_12[0] + d0[1] * cross_12[1] + d0[2] * cross_12[2];

        let k0 = [v0[0].to_bits(), v0[1].to_bits(), v0[2].to_bits()];
        let k1 = [v1[0].to_bits(), v1[1].to_bits(), v1[2].to_bits()];
        let k2 = [v2[0].to_bits(), v2[1].to_bits(), v2[2].to_bits()];

        for (a, b) in [(k0, k1), (k1, k2), (k2, k0)] {
            assert_ne!(a, b, "degenerate zero-length edge in STL");
            if a < b {
                edges.entry((a, b)).or_insert((0, 0)).0 += 1;
            } else {
                edges.entry((b, a)).or_insert((0, 0)).1 += 1;
            }
        }
    }

    assert!(
        signed_volume_6 > 0.0,
        "STL signed volume must be positive, got {}",
        signed_volume_6 / 6.0
    );
    for ((a, b), (fwd, bwd)) in edges {
        assert_eq!(
            (fwd, bwd),
            (1, 1),
            "edge ({a:?}, {b:?}) broke manifold parity: fwd={fwd}, bwd={bwd}"
        );
    }
}

#[test]
fn cli_convert_png_to_valid_binary_stl_with_aspect_ratio() {
    let dir = TempDirGuard::new("litho_cli_convert");
    let input_png = dir.child("input.png");
    let output_stl = dir.child("output.stl");

    let mut img = RgbaImage::new(80, 40);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let luma = ((x * 255 / 79) + (y * 255 / 39)) / 2;
        *pixel = Rgba([luma as u8, luma as u8, luma as u8, 255]);
    }
    img.save(&input_png).expect("save synthetic PNG");

    let output = Command::new(env!("CARGO_BIN_EXE_litho-cli"))
        .args([
            "convert",
            input_png.to_str().unwrap(),
            "-o",
            output_stl.to_str().unwrap(),
            "--width",
            "40",
            "--px-per-mm",
            "2",
            "--shape",
            "arc",
            "--border",
            "framed",
        ])
        .output()
        .expect("execute litho-cli");

    assert!(
        output.status.success(),
        "litho-cli failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Watertight: true | Tris: "),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("Volume: "), "stdout: {stdout}");
    assert!(stdout.contains("Size: "), "stdout: {stdout}");
    assert!(stdout.contains("Elapsed: "), "stdout: {stdout}");

    let stl_bytes = std::fs::read(&output_stl).expect("read generated STL");
    verify_stl_soup_watertight(&stl_bytes);
}

#[test]
fn cli_convert_invalid_params_exits_nonzero_without_writing_stl() {
    let dir = TempDirGuard::new("litho_cli_invalid");
    let input_png = dir.child("input.png");
    let output_stl = dir.child("should_not_exist.stl");

    let img = RgbaImage::from_pixel(16, 16, Rgba([128, 128, 128, 255]));
    img.save(&input_png).expect("save synthetic PNG");

    let output = Command::new(env!("CARGO_BIN_EXE_litho-cli"))
        .args([
            "convert",
            input_png.to_str().unwrap(),
            "-o",
            output_stl.to_str().unwrap(),
            "--t-min",
            "0.2",
        ])
        .output()
        .expect("execute litho-cli");

    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).trim().is_empty());
    assert!(!output_stl.exists());
}

#[test]
fn cli_convert_missing_input_exits_nonzero() {
    let dir = TempDirGuard::new("litho_cli_missing");
    let missing_png = dir.child("does_not_exist.png");
    let output_stl = dir.child("out.stl");

    let output = Command::new(env!("CARGO_BIN_EXE_litho-cli"))
        .args([
            "convert",
            missing_png.to_str().unwrap(),
            "-o",
            output_stl.to_str().unwrap(),
        ])
        .output()
        .expect("execute litho-cli");

    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).trim().is_empty());
    assert!(!output_stl.exists());
}
