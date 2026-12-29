use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use image::RgbaImage;
use litho_core::{
    apply_physical_border, build_lithophane_mesh, decode_image_with_exif,
    map_perceptual_to_thickness, verify_manifold, write_binary_stl, IndexedMesh, LithoParams,
    Stage1Cache, VerificationReport,
};

/// Upper sampling bound used during interactive slider drags (`< 8 ms` rebuild budget).
pub const INTERACTIVE_MAX_PX_PER_MM: f32 = 3.0;

/// Lighting and material simulation mode for the real-time 3D viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewMode {
    /// Warm 3000K incandescent/LED backlight transmitted through plastic (default).
    #[default]
    BacklitWarm3000K,
    /// Cool 6000K daylight backlight transmitted through plastic.
    BacklitDaylight6000K,
    /// Pure matte white PLA filament inspection without backlighting.
    WhitePlastic,
}

impl PreviewMode {
    /// Numeric shader mode selector (`0.0` = 3000K, `1.0` = 6000K, `2.0` = WhitePlastic).
    pub fn mode_id(self) -> f32 {
        match self {
            Self::BacklitWarm3000K => 0.0,
            Self::BacklitDaylight6000K => 1.0,
            Self::WhitePlastic => 2.0,
        }
    }

    /// Linear RGB tint color for the viewport shader.
    pub fn light_color(self) -> [f32; 3] {
        match self {
            Self::BacklitWarm3000K => [1.0, 0.80, 0.56],
            Self::BacklitDaylight6000K => [0.94, 0.97, 1.0],
            Self::WhitePlastic => [0.93, 0.92, 0.90],
        }
    }

    /// Display label for the viewport segmented toggle.
    pub fn label(self) -> &'static str {
        match self {
            Self::BacklitWarm3000K => "Backlit 3000K",
            Self::BacklitDaylight6000K => "Backlit 6000K",
            Self::WhitePlastic => "White Plastic",
        }
    }
}

/// Completed background meshing output returned to the UI thread.
#[derive(Debug, Clone)]
pub struct MeshUpdate {
    /// Monotonic generation ID this result belongs to.
    pub generation: u64,
    /// Whether this mesh was computed at the user's full target `px_per_mm`.
    pub is_full_res: bool,
    /// Generated watertight indexed mesh.
    pub mesh: Arc<IndexedMesh>,
    /// Pre-flight half-edge, volume, and non-degenerate area report.
    pub report: VerificationReport,
    /// Mesh bounding-box dimensions `[width, height, depth]` in millimeters.
    pub dims_mm: [f32; 3],
    /// Exact binary STL file byte size (`84 + 50 * triangle_count`).
    pub estimated_stl_bytes: u64,
}

/// Request queued for the background meshing thread.
#[derive(Debug, Clone)]
pub struct MeshJob {
    pub generation: u64,
    pub is_full_res: bool,
    pub image_hash: u64,
    pub rgba: Arc<RgbaImage>,
    pub params: LithoParams,
    pub repaint_ctx: Option<egui::Context>,
}

/// Messages sent from background worker threads back to `AppState`.
pub enum WorkerResult {
    MeshReady(MeshUpdate),
    MeshError {
        generation: u64,
        error: String,
    },
    ImageLoaded {
        hash: u64,
        rgba: Arc<RgbaImage>,
        filename: String,
    },
    ImageLoadCancelled,
    ImageLoadError(String),
    ExportSuccess {
        path: PathBuf,
        bytes_written: u64,
        triangle_count: usize,
    },
    ExportCancelled,
    ExportError(String),
}

/// Computes preview parameters following the two-resolution strategy:
/// interactive drags clamp `px_per_mm` to `min(px_per_mm, 3.0)`, while full-resolution
/// refinement and export preserve `params.image.px_per_mm`.
pub fn preview_params(params: &LithoParams, interactive: bool) -> LithoParams {
    let mut out = *params;
    if interactive {
        out.image.px_per_mm = out.image.px_per_mm.min(INTERACTIVE_MAX_PX_PER_MM);
    }
    out
}

/// Computes the physical axis-aligned bounding box `[width, height, depth]` in millimeters.
pub fn compute_mesh_dims_mm(mesh: &IndexedMesh) -> [f32; 3] {
    if mesh.positions.is_empty() {
        return [0.0, 0.0, 0.0];
    }
    let mut min_p = [f32::INFINITY; 3];
    let mut max_p = [f32::NEG_INFINITY; 3];
    for p in &mesh.positions {
        for axis in 0..3 {
            min_p[axis] = min_p[axis].min(p[axis]);
            max_p[axis] = max_p[axis].max(p[axis]);
        }
    }
    [
        (max_p[0] - min_p[0]).max(0.0),
        (max_p[1] - min_p[1]).max(0.0),
        (max_p[2] - min_p[2]).max(0.0),
    ]
}

#[inline]
fn is_stale(job_generation: u64, latest_gen: &AtomicU64) -> bool {
    job_generation != latest_gen.load(Ordering::Acquire)
}

/// Executes Stages 1 -> 2 -> 3 -> 4 verification on the worker thread, aborting early
/// whenever `job.generation` no longer matches `latest_gen`.
pub fn execute_mesh_job(
    cache: &mut Stage1Cache,
    job: &MeshJob,
    latest_gen: &AtomicU64,
) -> Result<Option<MeshUpdate>, String> {
    if is_stale(job.generation, latest_gen) {
        return Ok(None);
    }

    job.params.validate().map_err(|e| e.to_string())?;
    let perceptual = cache
        .get_or_compute(job.image_hash, &job.rgba, &job.params.image)
        .map_err(|e| e.to_string())?;
    if is_stale(job.generation, latest_gen) {
        return Ok(None);
    }

    let raw_thickness =
        map_perceptual_to_thickness(&perceptual, &job.params.optical, job.params.image.px_per_mm);
    if is_stale(job.generation, latest_gen) {
        return Ok(None);
    }

    let padded_thickness = apply_physical_border(
        &raw_thickness,
        &job.params.border,
        &job.params.optical,
        job.params.image.px_per_mm,
    );
    if is_stale(job.generation, latest_gen) {
        return Ok(None);
    }

    let mesh =
        build_lithophane_mesh(&padded_thickness, &job.params.shape).map_err(|e| e.to_string())?;
    if is_stale(job.generation, latest_gen) {
        return Ok(None);
    }

    let report = verify_manifold(&mesh).map_err(|e| e.to_string())?;
    if is_stale(job.generation, latest_gen) {
        return Ok(None);
    }

    let dims_mm = compute_mesh_dims_mm(&mesh);
    let estimated_stl_bytes =
        84_u64.saturating_add(50_u64.saturating_mul(report.triangle_count as u64));
    Ok(Some(MeshUpdate {
        generation: job.generation,
        is_full_res: job.is_full_res,
        mesh: Arc::new(mesh),
        report,
        dims_mm,
        estimated_stl_bytes,
    }))
}

fn spawn_meshing_worker(
    job_rx: Receiver<MeshJob>,
    result_tx: Sender<WorkerResult>,
    latest_gen: Arc<AtomicU64>,
) {
    std::thread::spawn(move || {
        let mut cache = Stage1Cache::default();
        while let Ok(mut job) = job_rx.recv() {
            // Coalesce queued jobs so rapid slider drags only run the newest request.
            while let Ok(newer) = job_rx.try_recv() {
                job = newer;
            }

            let repaint_ctx = job.repaint_ctx.clone();
            let generation = job.generation;
            match execute_mesh_job(&mut cache, &job, &latest_gen) {
                Ok(Some(update)) => {
                    if result_tx.send(WorkerResult::MeshReady(update)).is_err() {
                        break;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    if result_tx
                        .send(WorkerResult::MeshError { generation, error })
                        .is_err()
                    {
                        break;
                    }
                }
            }

            if let Some(ctx) = repaint_ctx {
                ctx.request_repaint();
            }
        }
    });
}

/// Complete desktop application state connecting `egui` UI, background meshing worker,
/// and GPU viewport updates.
pub struct AppState {
    pub params: LithoParams,
    pub loaded_image: Option<(u64, Arc<RgbaImage>, String)>,
    pub aspect_locked: bool,
    pub image_aspect_ratio: f32,
    pub preview_mode: PreviewMode,
    pub latest_report: Option<VerificationReport>,
    pub latest_dims_mm: Option<[f32; 3]>,
    pub latest_stl_bytes: Option<u64>,
    pub latest_mesh: Option<Arc<IndexedMesh>>,
    pub latest_mesh_is_full_res: bool,
    pub mesh_version: u64,
    pub generation_id: Arc<AtomicU64>,
    pub last_applied_generation: u64,
    pub pending_full_res_refinement: bool,
    pub is_computing: bool,
    pub is_exporting: bool,
    pub error_banner: Option<String>,
    pub status_notice: Option<String>,
    pub advanced_open: bool,
    pub camera_needs_reset: bool,
    job_tx: Sender<MeshJob>,
    result_tx: Sender<WorkerResult>,
    result_rx: Receiver<WorkerResult>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    /// Creates `AppState` and starts the persistent Stage 1->4 background meshing thread.
    pub fn new() -> Self {
        let params = LithoParams::default();
        let image_aspect_ratio = params.image.width_mm / params.image.height_mm;
        let generation_id = Arc::new(AtomicU64::new(0));
        let (job_tx, job_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();

        spawn_meshing_worker(job_rx, result_tx.clone(), Arc::clone(&generation_id));

        Self {
            params,
            loaded_image: None,
            aspect_locked: true,
            image_aspect_ratio,
            preview_mode: PreviewMode::default(),
            latest_report: None,
            latest_dims_mm: None,
            latest_stl_bytes: None,
            latest_mesh: None,
            latest_mesh_is_full_res: false,
            mesh_version: 0,
            generation_id,
            last_applied_generation: 0,
            pending_full_res_refinement: false,
            is_computing: false,
            is_exporting: false,
            error_banner: None,
            status_notice: None,
            advanced_open: false,
            camera_needs_reset: false,
            job_tx,
            result_tx,
            result_rx,
        }
    }

    /// Validates `self.params` and dispatches an interactive or full-resolution rebuild job.
    pub fn request_rebuild(&mut self, interactive: bool, repaint_ctx: Option<egui::Context>) {
        if let Err(err) = self.params.validate() {
            self.error_banner = Some(err.to_string());
            self.is_computing = false;
            self.pending_full_res_refinement = false;
            return;
        }
        self.error_banner = None;

        let Some((image_hash, rgba, _)) = &self.loaded_image else {
            self.is_computing = false;
            self.pending_full_res_refinement = false;
            return;
        };

        let gen = self.generation_id.fetch_add(1, Ordering::AcqRel) + 1;
        let is_full_res = !interactive || self.params.image.px_per_mm <= INTERACTIVE_MAX_PX_PER_MM;
        self.pending_full_res_refinement = !is_full_res;
        self.is_computing = true;

        let job = MeshJob {
            generation: gen,
            is_full_res,
            image_hash: *image_hash,
            rgba: Arc::clone(rgba),
            params: preview_params(&self.params, interactive),
            repaint_ctx,
        };

        if self.job_tx.send(job).is_err() {
            self.is_computing = false;
            self.error_banner = Some("Background meshing worker stopped unexpectedly".into());
        }
    }

    /// Applies an already-decoded image (used by UI loaders and unit tests) and starts meshing.
    pub fn set_loaded_image(
        &mut self,
        image_hash: u64,
        rgba: Arc<RgbaImage>,
        filename: String,
        repaint_ctx: Option<egui::Context>,
    ) {
        let w = rgba.width().max(1) as f32;
        let h = rgba.height().max(1) as f32;
        let ratio = (w / h).clamp(0.1, 10.0);
        self.image_aspect_ratio = ratio;

        if self.aspect_locked {
            let candidate_h = (self.params.image.width_mm / ratio).clamp(10.0, 300.0);
            self.params.image.height_mm = candidate_h;
            self.params.image.width_mm = (candidate_h * ratio).clamp(10.0, 300.0);
        }

        self.loaded_image = Some((image_hash, rgba, filename.clone()));
        self.status_notice = Some(format!("Loaded {filename}"));
        self.camera_needs_reset = true;
        self.request_rebuild(false, repaint_ctx);
    }

    /// Processes a single worker result while enforcing stale-generation rejection.
    pub fn apply_worker_result(&mut self, msg: WorkerResult, repaint_ctx: Option<egui::Context>) {
        match msg {
            WorkerResult::MeshReady(update) => {
                let current_gen = self.generation_id.load(Ordering::Acquire);
                if update.generation < self.last_applied_generation
                    || update.generation != current_gen
                {
                    return;
                }

                self.last_applied_generation = update.generation;
                self.latest_mesh_is_full_res = update.is_full_res;
                self.latest_mesh = Some(update.mesh);
                self.latest_report = Some(update.report);
                self.latest_dims_mm = Some(update.dims_mm);
                self.latest_stl_bytes = Some(update.estimated_stl_bytes);
                self.mesh_version = self.mesh_version.wrapping_add(1);
                self.is_computing = false;
                self.error_banner = None;
            }
            WorkerResult::MeshError { generation, error } => {
                let current_gen = self.generation_id.load(Ordering::Acquire);
                if generation < self.last_applied_generation || generation != current_gen {
                    return;
                }
                self.is_computing = false;
                self.pending_full_res_refinement = false;
                self.error_banner = Some(error);
            }
            WorkerResult::ImageLoaded {
                hash,
                rgba,
                filename,
            } => {
                self.set_loaded_image(hash, rgba, filename, repaint_ctx);
            }
            WorkerResult::ImageLoadCancelled => {}
            WorkerResult::ImageLoadError(err) => {
                self.error_banner = Some(format!("Failed to load image: {err}"));
            }
            WorkerResult::ExportSuccess {
                path,
                bytes_written,
                triangle_count,
            } => {
                self.is_exporting = false;
                let mb = bytes_written as f64 / (1024.0 * 1024.0);
                self.status_notice = Some(format!(
                    "Exported {} ({} tris, {:.2} MB)",
                    path.display(),
                    triangle_count,
                    mb
                ));
            }
            WorkerResult::ExportCancelled => {
                self.is_exporting = false;
            }
            WorkerResult::ExportError(err) => {
                self.is_exporting = false;
                self.error_banner = Some(format!("STL export failed: {err}"));
            }
        }
    }

    /// Drains all completed background worker messages into UI state without blocking.
    pub fn poll_worker_results(&mut self, repaint_ctx: Option<egui::Context>) {
        while let Ok(msg) = self.result_rx.try_recv() {
            self.apply_worker_result(msg, repaint_ctx.clone());
        }
    }

    /// Opens an OS file dialog on a background thread to pick and decode an image.
    pub fn open_image_dialog(&self, ctx: egui::Context) {
        let tx = self.result_tx.clone();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .add_filter(
                    "Images",
                    &["png", "jpg", "jpeg", "webp", "PNG", "JPG", "JPEG", "WEBP"],
                )
                .pick_file();

            match picked {
                Some(path) => send_decoded_image_from_path(path, &tx),
                None => {
                    let _ = tx.send(WorkerResult::ImageLoadCancelled);
                }
            }
            ctx.request_repaint();
        });
    }

    /// Loads and decodes a dropped image path on a background thread.
    pub fn load_image_from_path(&self, path: PathBuf, ctx: egui::Context) {
        let tx = self.result_tx.clone();
        std::thread::spawn(move || {
            send_decoded_image_from_path(path, &tx);
            ctx.request_repaint();
        });
    }

    /// Opens an OS save dialog and exports the full-resolution verified binary STL off-thread.
    pub fn export_stl_dialog(&mut self, ctx: egui::Context) {
        if self.is_exporting {
            return;
        }
        if let Err(err) = self.params.validate() {
            self.error_banner = Some(err.to_string());
            return;
        }
        let Some((image_hash, rgba, filename)) = &self.loaded_image else {
            self.error_banner = Some("Load a photo before exporting an STL.".into());
            return;
        };

        let stem = PathBuf::from(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("lithophane")
            .to_string();
        let default_name = format!("{stem}.stl");

        let current_gen = self.generation_id.load(Ordering::Acquire);
        let reusable_full_mesh = if self.latest_mesh_is_full_res
            && !self.is_computing
            && self.last_applied_generation == current_gen
        {
            self.latest_mesh.as_ref().map(Arc::clone)
        } else {
            None
        };

        self.is_exporting = true;
        self.error_banner = None;

        let tx = self.result_tx.clone();
        let params = self.params;
        let rgba_arc = Arc::clone(rgba);
        let hash = *image_hash;

        std::thread::spawn(move || {
            let Some(dest) = rfd::FileDialog::new()
                .set_file_name(&default_name)
                .add_filter("Binary STL", &["stl"])
                .save_file()
            else {
                let _ = tx.send(WorkerResult::ExportCancelled);
                ctx.request_repaint();
                return;
            };

            let result = export_stl_to_path(&dest, hash, &rgba_arc, &params, reusable_full_mesh);
            match result {
                Ok((bytes_written, triangle_count)) => {
                    let _ = tx.send(WorkerResult::ExportSuccess {
                        path: dest,
                        bytes_written,
                        triangle_count,
                    });
                }
                Err(err) => {
                    let _ = tx.send(WorkerResult::ExportError(err));
                }
            }
            ctx.request_repaint();
        });
    }
}

fn send_decoded_image_from_path(path: PathBuf, tx: &Sender<WorkerResult>) {
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image")
        .to_string();

    match std::fs::read(&path) {
        Ok(bytes) => match decode_image_with_exif(&bytes) {
            Ok((hash, rgba)) => {
                let _ = tx.send(WorkerResult::ImageLoaded {
                    hash,
                    rgba: Arc::new(rgba),
                    filename,
                });
            }
            Err(err) => {
                let _ = tx.send(WorkerResult::ImageLoadError(err.to_string()));
            }
        },
        Err(err) => {
            let _ = tx.send(WorkerResult::ImageLoadError(err.to_string()));
        }
    }
}

fn export_stl_to_path(
    dest: &PathBuf,
    image_hash: u64,
    rgba: &RgbaImage,
    params: &LithoParams,
    reusable_full_mesh: Option<Arc<IndexedMesh>>,
) -> Result<(u64, usize), String> {
    let mesh = if let Some(ready) = reusable_full_mesh {
        ready
    } else {
        params.validate().map_err(|e| e.to_string())?;
        let mut cache = Stage1Cache::default();
        let perceptual = cache
            .get_or_compute(image_hash, rgba, &params.image)
            .map_err(|e| e.to_string())?;
        let raw_thickness =
            map_perceptual_to_thickness(&perceptual, &params.optical, params.image.px_per_mm);
        let padded = apply_physical_border(
            &raw_thickness,
            &params.border,
            &params.optical,
            params.image.px_per_mm,
        );
        Arc::new(build_lithophane_mesh(&padded, &params.shape).map_err(|e| e.to_string())?)
    };

    let report = verify_manifold(&mesh).map_err(|e| e.to_string())?;
    let file = File::create(dest).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::with_capacity(65_536, file);
    let bytes_written = write_binary_stl(&mesh, &mut writer).map_err(|e| e.to_string())?;
    Ok((bytes_written, report.triangle_count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn synthetic_rgba(w: u32, h: u32) -> Arc<RgbaImage> {
        let mut img = RgbaImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let v = (((x * 13 + y * 29) % 256) & 0xff) as u8;
            *px = Rgba([v, v, v, 255]);
        }
        Arc::new(img)
    }

    fn small_valid_params(px_per_mm: f32) -> LithoParams {
        let mut params = LithoParams::default();
        params.image.width_mm = 12.0;
        params.image.height_mm = 10.0;
        params.image.px_per_mm = px_per_mm;
        params
    }

    #[test]
    fn stale_generation_job_is_skipped_without_executing() {
        let mut cache = Stage1Cache::default();
        let latest_gen = AtomicU64::new(5);
        let stale_job = MeshJob {
            generation: 4,
            is_full_res: false,
            image_hash: 99,
            rgba: synthetic_rgba(16, 12),
            params: small_valid_params(2.0),
            repaint_ctx: None,
        };

        let result = execute_mesh_job(&mut cache, &stale_job, &latest_gen)
            .expect("stale check must short-circuit cleanly");
        assert!(result.is_none(), "stale job must be skipped");
    }

    #[test]
    fn stale_mesh_update_does_not_overwrite_newer_state() {
        let mut state = AppState::new();
        let mut cache = Stage1Cache::default();
        let rgba = synthetic_rgba(16, 12);

        let gen1 = 1;
        let gen2 = 2;
        state.generation_id.store(gen2, Ordering::Release);

        let job2 = MeshJob {
            generation: gen2,
            is_full_res: true,
            image_hash: 1,
            rgba: Arc::clone(&rgba),
            params: small_valid_params(2.0),
            repaint_ctx: None,
        };
        let update2 = execute_mesh_job(&mut cache, &job2, &AtomicU64::new(gen2))
            .unwrap()
            .unwrap();
        state.apply_worker_result(WorkerResult::MeshReady(update2), None);
        let expected_version = state.mesh_version;
        let expected_tris = state.latest_report.as_ref().unwrap().triangle_count;

        let mut larger_params = small_valid_params(3.0);
        larger_params.image.width_mm = 18.0;
        let job1_stale = MeshJob {
            generation: gen1,
            is_full_res: false,
            image_hash: 1,
            rgba,
            params: larger_params,
            repaint_ctx: None,
        };
        let stale_update = execute_mesh_job(&mut cache, &job1_stale, &AtomicU64::new(gen1))
            .unwrap()
            .unwrap();

        state.apply_worker_result(WorkerResult::MeshReady(stale_update), None);

        assert_eq!(state.last_applied_generation, gen2);
        assert_eq!(state.mesh_version, expected_version);
        assert_eq!(
            state.latest_report.as_ref().unwrap().triangle_count,
            expected_tris
        );
    }

    #[test]
    fn interactive_preview_clamps_px_per_mm_to_three() {
        let params = small_valid_params(6.0);
        let interactive = preview_params(&params, true);
        let full = preview_params(&params, false);

        assert!((interactive.image.px_per_mm - 3.0).abs() < 1e-6);
        assert!((full.image.px_per_mm - 6.0).abs() < 1e-6);
    }

    #[test]
    fn worker_produces_verified_watertight_mesh_for_synthetic_image() {
        let mut cache = Stage1Cache::default();
        let latest_gen = AtomicU64::new(1);
        let job = MeshJob {
            generation: 1,
            is_full_res: true,
            image_hash: 7,
            rgba: synthetic_rgba(24, 20),
            params: small_valid_params(2.0),
            repaint_ctx: None,
        };

        let update = execute_mesh_job(&mut cache, &job, &latest_gen)
            .expect("meshing must succeed")
            .expect("matching generation must produce mesh");
        assert_eq!(update.report.open_edges, 0);
        assert_eq!(update.report.non_manifold_edges, 0);
        assert!(update.report.signed_volume_mm3 > 0.0);
        assert_eq!(
            update.estimated_stl_bytes,
            84 + 50 * update.report.triangle_count as u64
        );
    }

    #[test]
    fn invalid_params_set_error_banner_without_panicking() {
        let mut state = AppState::new();
        state.params.optical.t_min_mm = 0.2;
        state.request_rebuild(false, None);

        assert!(state.error_banner.is_some());
        assert!(!state.is_computing);
    }
}
