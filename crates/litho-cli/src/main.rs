use std::fs::File;
use std::path::PathBuf;
use std::time::Instant;

use clap::{Args, Parser, Subcommand, ValueEnum};
use litho_core::{
    apply_physical_border, build_lithophane_mesh, decode_image_with_exif,
    map_perceptual_to_thickness, prepare_perceptual_grid, verify_manifold, write_binary_stl,
    BorderStyle, ImagePrepParams, LithoParams, OpticalParams, ShapeProjection,
};

#[derive(Parser, Debug)]
#[command(
    name = "litho-cli",
    version,
    about = "Deterministic headless Image-to-Lithophane STL generator"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Convert an input image into a verified watertight binary STL lithophane
    Convert(ConvertArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ShapeArg {
    Flat,
    Arc,
    Cylinder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum BorderArg {
    Framed,
    Pedestal,
    Frameless,
}

#[derive(Args, Debug, Clone)]
struct ConvertArgs {
    /// Input image file path (PNG, JPEG, WebP)
    #[arg(value_name = "INPUT")]
    input: PathBuf,

    /// Output binary STL file path
    #[arg(short = 'o', long = "output", value_name = "OUTPUT.stl")]
    output: PathBuf,

    /// Physical image width in millimeters
    #[arg(long, default_value_t = 120.0, value_name = "MM")]
    width: f32,

    /// Physical image height in millimeters (preserves aspect ratio if omitted)
    #[arg(long, value_name = "MM")]
    height: Option<f32>,

    /// Sampling resolution in pixels per millimeter
    #[arg(long, default_value_t = 6.0, value_name = "VAL")]
    px_per_mm: f32,

    /// 3D geometric projection mode
    #[arg(long, value_enum, default_value_t = ShapeArg::Arc)]
    shape: ShapeArg,

    /// Arc sweep angle in degrees (used when --shape arc)
    #[arg(long, default_value_t = 60.0, value_name = "DEG")]
    angle: f32,

    /// Inner radius in millimeters (optional; used for arc/cylinder)
    #[arg(long, value_name = "MM")]
    radius: Option<f32>,

    /// Minimum thickness in millimeters for brightest whites
    #[arg(long, default_value_t = 0.8, value_name = "MM")]
    t_min: f32,

    /// Maximum thickness in millimeters for darkest shadows
    #[arg(long, default_value_t = 3.0, value_name = "MM")]
    t_max: f32,

    /// Beer-Lambert optical attenuation coefficient in mm^-1
    #[arg(long, default_value_t = 1.5, value_name = "VAL")]
    mu: f32,

    /// Physical structural border style
    #[arg(long, value_enum, default_value_t = BorderArg::Framed)]
    border: BorderArg,

    /// Perimeter frame width in millimeters (used for framed/pedestal)
    #[arg(long, default_value_t = 3.0, value_name = "MM")]
    border_width: f32,

    /// Disable CLAHE adaptive contrast equalization
    #[arg(long)]
    no_clahe: bool,

    /// Invert lightness mapping (positive relief)
    #[arg(long)]
    invert: bool,
}

fn resolve_height_mm(
    width_mm: f32,
    explicit_height: Option<f32>,
    img_width: u32,
    img_height: u32,
) -> f32 {
	if let Some(h) = explicit_height {
          return h;
	}
 
        if img_width == 0 {
            width_mm
        } else {
            width_mm * (img_height as f32) / (img_width as f32)
        }
}

fn build_params(args: &ConvertArgs, img_width: u32, img_height: u32) -> LithoParams {
    let defaults = ImagePrepParams::default();
    let height_mm = resolve_height_mm(args.width, args.height, img_width, img_height);

    let shape = match args.shape {
        ShapeArg::Flat => ShapeProjection::Flat,
        ShapeArg::Arc => ShapeProjection::Arc {
            angle_deg: args.angle,
            inner_radius_mm: args
                .radius
                .unwrap_or_else(|| 50.0_f32.max(args.t_max + 5.0)),
        },
        ShapeArg::Cylinder => ShapeProjection::Cylinder {
            inner_radius_mm: args
                .radius
                .unwrap_or_else(|| 40.0_f32.max(args.t_max + 5.0)),
        },
    };

    let border = match args.border {
        BorderArg::Framed => BorderStyle::Framed {
            width_mm: args.border_width,
            ramp_mm: 1.0,
        },
        BorderArg::Pedestal => BorderStyle::PedestalBase {
            width_mm: args.border_width,
            ramp_mm: 1.0,
            base_height_mm: 3.0,
            base_thickness_mm: args.t_max.max(4.0),
        },
        BorderArg::Frameless => BorderStyle::Frameless { bottom_lip_mm: 1.2 },
    };

    LithoParams {
        image: ImagePrepParams {
            width_mm: args.width,
            height_mm,
            px_per_mm: args.px_per_mm,
            clahe_enabled: !args.no_clahe,
            contrast: defaults.contrast,
            denoise_sigma: defaults.denoise_sigma,
        },
        optical: OpticalParams {
            t_min_mm: args.t_min,
            t_max_mm: args.t_max,
            attenuation_mu: args.mu,
            invert: args.invert,
        },
        shape,
        border,
    }
}

fn run_convert(args: &ConvertArgs) -> Result<String, String> {
    let start = Instant::now();

    let bytes = std::fs::read(&args.input)
        .map_err(|e| format!("failed to read '{}': {e}", args.input.display()))?;

    let (_hash, rgba) = decode_image_with_exif(&bytes).map_err(|e| e.to_string())?;
    let params = build_params(args, rgba.width(), rgba.height());
    params.validate().map_err(|e| e.to_string())?;

    let perceptual = prepare_perceptual_grid(&rgba, &params.image).map_err(|e| e.to_string())?;
    let raw_thickness =
        map_perceptual_to_thickness(&perceptual, &params.optical, params.image.px_per_mm);
    let thickness = apply_physical_border(
        &raw_thickness,
        &params.border,
        &params.optical,
        params.image.px_per_mm,
    );

    let mesh = build_lithophane_mesh(&thickness, &params.shape).map_err(|e| e.to_string())?;
    let report = verify_manifold(&mesh).map_err(|e| e.to_string())?;

    let file = File::create(&args.output)
        .map_err(|e| format!("failed to create '{}': {e}", args.output.display()))?;
    let size_bytes = write_binary_stl(&mesh, file).map_err(|e| e.to_string())?;

    Ok(format!(
        "Watertight: true | Tris: {} | Volume: {:.2} mm³ | Size: {} bytes | Elapsed: {} ms",
        report.triangle_count,
        report.signed_volume_mm3,
        size_bytes,
        start.elapsed().as_millis()
    ))
}

fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Convert(ref args) => run_convert(args),
    };

    match result {
        Ok(summary) => println!("{summary}"),
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_height_preserves_aspect_ratio_and_respects_explicit_override() {
        let landscape_h = resolve_height_mm(120.0, None, 1600, 1200);
        assert!((landscape_h - 90.0).abs() < 1e-4);

        let portrait_h = resolve_height_mm(80.0, None, 1000, 2000);
        assert!((portrait_h - 160.0).abs() < 1e-4);

        let explicit_h = resolve_height_mm(120.0, Some(75.5), 1600, 1200);
        assert!((explicit_h - 75.5).abs() < 1e-6);
    }

    #[test]
    fn cli_parses_defaults_and_custom_convert_flags() {
        let cli_default =
            Cli::try_parse_from(["litho-cli", "convert", "photo.png", "-o", "out.stl"]).unwrap();
        let Commands::Convert(args) = cli_default.command;
        assert_eq!(args.input, PathBuf::from("photo.png"));
        assert_eq!(args.output, PathBuf::from("out.stl"));
        assert_eq!(args.width, 120.0);
        assert_eq!(args.height, None);
        assert_eq!(args.px_per_mm, 6.0);
        assert_eq!(args.shape, ShapeArg::Arc);
        assert_eq!(args.angle, 60.0);
        assert_eq!(args.radius, None);
        assert_eq!(args.t_min, 0.8);
        assert_eq!(args.t_max, 3.0);
        assert_eq!(args.mu, 1.5);
        assert_eq!(args.border, BorderArg::Framed);
        assert_eq!(args.border_width, 3.0);
        assert!(!args.no_clahe);
        assert!(!args.invert);

        let cli_custom = Cli::try_parse_from([
            "litho-cli",
            "convert",
            "in.jpg",
            "-o",
            "cyl.stl",
            "--width",
            "100",
            "--height",
            "140",
            "--px-per-mm",
            "5",
            "--shape",
            "cylinder",
            "--radius",
            "42",
            "--t-min",
            "0.6",
            "--t-max",
            "3.2",
            "--mu",
            "1.8",
            "--border",
            "pedestal",
            "--border-width",
            "4.0",
            "--no-clahe",
            "--invert",
        ])
        .unwrap();
        let Commands::Convert(custom) = cli_custom.command;
        assert_eq!(custom.height, Some(140.0));
        assert_eq!(custom.shape, ShapeArg::Cylinder);
        assert_eq!(custom.radius, Some(42.0));
        assert_eq!(custom.border, BorderArg::Pedestal);
        assert!(custom.no_clahe);
        assert!(custom.invert);

        let params = build_params(&custom, 1000, 1000);
        assert!(params.validate().is_ok());
        assert!(!params.image.clahe_enabled);
        assert!(params.optical.invert);
        assert_eq!(
            params.shape,
            ShapeProjection::Cylinder {
                inner_radius_mm: 42.0
            }
        );
    }
}
