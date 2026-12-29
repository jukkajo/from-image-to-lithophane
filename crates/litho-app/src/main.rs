mod sidebar;
mod state;
mod viewport;

use sidebar::render_sidebar;
use state::AppState;
use viewport::{render_viewport, OrbitCamera, ViewportGpuResources};

struct LithophaneApp {
    state: AppState,
    camera: OrbitCamera,
}

impl LithophaneApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let Some(wgpu_state) = &cc.wgpu_render_state else {
            return Err(
                "wgpu render state unavailable; verify GPU drivers or Vulkan/GL support".into(),
            );
        };

        let gpu_resources = ViewportGpuResources::new(&wgpu_state.device, wgpu_state.target_format);
        wgpu_state
            .renderer
            .write()
            .callback_resources
            .insert(gpu_resources);

        Ok(Self {
            state: AppState::new(),
            camera: OrbitCamera::default(),
        })
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(first_path) = dropped.into_iter().find_map(|f| f.path) {
            self.state.load_image_from_path(first_path, ctx.clone());
        }
    }
}

impl eframe::App for LithophaneApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.state.poll_worker_results(Some(ctx.clone()));
        self.handle_dropped_files(ctx);

        let mut sidebar_action = sidebar::SidebarAction::default();
        egui::SidePanel::left("litho_controls_sidebar")
            .resizable(false)
            .exact_width(300.0)
            .show(ctx, |ui| {
                sidebar_action = render_sidebar(ui, &mut self.state);
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            render_viewport(ui, &mut self.state, &mut self.camera);
        });

        if sidebar_action.open_image {
            self.state.open_image_dialog(ctx.clone());
        }
        if sidebar_action.export_stl {
            self.state.export_stl_dialog(ctx.clone());
        }

        if sidebar_action.changed {
            self.state
                .request_rebuild(sidebar_action.any_dragging, Some(ctx.clone()));
        } else if !sidebar_action.any_dragging && self.state.pending_full_res_refinement {
            self.state.request_rebuild(false, Some(ctx.clone()));
        }

        if self.state.is_computing || self.state.is_exporting {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

fn main() {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("Lithophane Studio")
            .with_inner_size([1240.0, 800.0])
            .with_min_inner_size([860.0, 580.0]),
        ..Default::default()
    };

    let result = eframe::run_native(
        "Lithophane Studio",
        options,
        Box::new(|cc| match LithophaneApp::new(cc) {
            Ok(app) => Ok(Box::new(app)),
            Err(err) => Err(Box::<dyn std::error::Error + Send + Sync>::from(err)),
        }),
    );

    if let Err(err) = result {
        eprintln!("Failed to launch Lithophane Studio: {err}");
        std::process::exit(1);
    }
}
