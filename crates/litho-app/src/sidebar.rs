use litho_core::{BorderStyle, ShapeProjection};

use crate::state::AppState;

/// Actions and interaction flags emitted by the sidebar during an `egui` frame.
#[derive(Debug, Default, Clone, Copy)]
pub struct SidebarAction {
    /// Any geometry, optical, border, or image-prep parameter changed this frame.
    pub changed: bool,
    /// A continuous slider is currently being dragged (selects interactive 3.0 px/mm preview).
    pub any_dragging: bool,
    /// User clicked `Open / Replace Photo...`.
    pub open_image: bool,
    /// User clicked `EXPORT .STL`.
    pub export_stl: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShapeKind {
    Flat,
    Arc,
    Cylinder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BorderKind {
    Framed,
    PedestalStand,
    Frameless,
}

/// Renders the strict 5-section progressive-disclosure sidebar and returns requested actions.
pub fn render_sidebar(ui: &mut egui::Ui, state: &mut AppState) -> SidebarAction {
    let mut action = SidebarAction::default();

    ui.heading("Lithophane Studio");
    ui.label(
        egui::RichText::new("Offline • Pure Rust • Watertight STL")
            .small()
            .weak(),
    );
    ui.separator();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 1. Image
            render_image_section(ui, state, &mut action);
            ui.add_space(8.0);
            ui.separator();

            // 2. Shape
            render_shape_section(ui, state, &mut action);
            ui.add_space(8.0);
            ui.separator();

            // 3. Dimensions (mm)
            render_dimensions_section(ui, state, &mut action);
            ui.add_space(8.0);
            ui.separator();

            // 4. Thickness (mm)
            render_thickness_section(ui, state, &mut action);
            ui.add_space(8.0);
            ui.separator();

            // 5. Border / Stand
            render_border_section(ui, state, &mut action);
            ui.add_space(8.0);
            ui.separator();

            // Collapsible Advanced (Mesh & Optics)
            egui::CollapsingHeader::new("Advanced (Mesh & Optics)")
                .default_open(state.advanced_open)
                .show(ui, |ui| {
                    state.advanced_open = true;
                    let res = ui.add(
                        egui::Slider::new(&mut state.params.image.px_per_mm, 1.0..=12.0)
                            .step_by(0.5)
                            .suffix(" px/mm")
                            .text("Resolution"),
                    );
                    track_slider(&res, &mut action);

                    let mu = ui.add(
                        egui::Slider::new(&mut state.params.optical.attenuation_mu, 0.0..=5.0)
                            .step_by(0.05)
                            .suffix(" /mm")
                            .text("Attenuation μ"),
                    );
                    track_slider(&mu, &mut action);

                    let denoise = ui.add(
                        egui::Slider::new(&mut state.params.image.denoise_sigma, 0.0..=2.0)
                            .step_by(0.05)
                            .text("Denoise"),
                    );
                    track_slider(&denoise, &mut action);

                    if ui
                        .checkbox(&mut state.params.optical.invert, "Invert (Positive Relief)")
                        .changed()
                    {
                        action.changed = true;
                    }
                });

            ui.add_space(10.0);

            if let Some(err) = &state.error_banner {
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(95, 28, 28))
                    .inner_margin(8.0)
                    .rounding(4.0)
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(err)
                                .color(egui::Color32::from_rgb(255, 220, 220))
                                .small(),
                        );
                    });
                ui.add_space(6.0);
            } else if let Some(notice) = &state.status_notice {
                ui.label(egui::RichText::new(notice).small().weak());
                ui.add_space(6.0);
            }

            let can_export =
                state.loaded_image.is_some() && state.error_banner.is_none() && !state.is_exporting;
            let cta_label = if state.is_exporting {
                "EXPORTING .STL..."
            } else {
                "EXPORT .STL"
            };

            let cta = ui
                .add_enabled(
                    can_export,
                    egui::Button::new(egui::RichText::new(cta_label).strong().size(15.0))
                        .min_size(egui::vec2(ui.available_width(), 38.0)),
                )
                .on_hover_text(
                    "Print vertically along Y-axis with 100% infill / 99 perimeters and a brim",
                );
            if cta.clicked() {
                action.export_stl = true;
            }
        });

    action
}

fn render_image_section(ui: &mut egui::Ui, state: &mut AppState, action: &mut SidebarAction) {
    ui.label(egui::RichText::new("1. Image").strong());

    let button_label = if state.loaded_image.is_some() {
        "Replace Photo..."
    } else {
        "Open Photo..."
    };
    if ui
        .add(egui::Button::new(button_label).min_size(egui::vec2(ui.available_width(), 28.0)))
        .clicked()
    {
        action.open_image = true;
    }

    if let Some((_, rgba, name)) = &state.loaded_image {
        ui.label(
            egui::RichText::new(format!("{name} ({}×{} px)", rgba.width(), rgba.height()))
                .small()
                .weak(),
        );
    }

    if ui
        .checkbox(&mut state.params.image.clahe_enabled, "Auto-Tone (CLAHE)")
        .changed()
    {
        action.changed = true;
    }

    let contrast = ui.add(
        egui::Slider::new(&mut state.params.image.contrast, 0.5..=2.0)
            .step_by(0.05)
            .text("Contrast"),
    );
    track_slider(&contrast, action);
}

fn render_shape_section(ui: &mut egui::Ui, state: &mut AppState, action: &mut SidebarAction) {
    ui.label(egui::RichText::new("2. Shape").strong());

    let mut kind = match state.params.shape {
        ShapeProjection::Flat => ShapeKind::Flat,
        ShapeProjection::Arc { .. } => ShapeKind::Arc,
        ShapeProjection::Cylinder { .. } => ShapeKind::Cylinder,
    };
    let prev_kind = kind;

    ui.horizontal(|ui| {
        ui.selectable_value(&mut kind, ShapeKind::Flat, "Flat");
        ui.selectable_value(&mut kind, ShapeKind::Arc, "Arc");
        ui.selectable_value(&mut kind, ShapeKind::Cylinder, "Cylinder");
    });

    let min_radius = (state.params.optical.t_max_mm + 2.0).max(15.0);
    if kind != prev_kind {
        state.params.shape = match kind {
            ShapeKind::Flat => ShapeProjection::Flat,
            ShapeKind::Arc => ShapeProjection::Arc {
                angle_deg: 60.0,
                inner_radius_mm: 50.0_f32.max(min_radius),
            },
            ShapeKind::Cylinder => ShapeProjection::Cylinder {
                inner_radius_mm: 45.0_f32.max(min_radius),
            },
        };
        state.camera_needs_reset = true;
        action.changed = true;
    }

    match &mut state.params.shape {
        ShapeProjection::Flat => {}
        ShapeProjection::Arc {
            angle_deg,
            inner_radius_mm,
        } => {
            let angle = ui.add(
                egui::Slider::new(angle_deg, 15.0..=180.0)
                    .step_by(1.0)
                    .suffix("°")
                    .text("Curve Angle"),
            );
            track_slider(&angle, action);

            let radius = ui.add(
                egui::Slider::new(inner_radius_mm, min_radius..=250.0)
                    .step_by(1.0)
                    .suffix(" mm")
                    .text("Inner Radius"),
            );
            track_slider(&radius, action);
        }
        ShapeProjection::Cylinder { inner_radius_mm } => {
            let radius = ui.add(
                egui::Slider::new(inner_radius_mm, min_radius..=250.0)
                    .step_by(1.0)
                    .suffix(" mm")
                    .text("Inner Radius"),
            );
            track_slider(&radius, action);
        }
    }
}

fn render_dimensions_section(ui: &mut egui::Ui, state: &mut AppState, action: &mut SidebarAction) {
    ui.label(egui::RichText::new("3. Dimensions (mm)").strong());

    if ui
        .checkbox(&mut state.aspect_locked, "Lock aspect ratio")
        .changed()
        && state.aspect_locked
    {
        state.image_aspect_ratio =
            (state.params.image.width_mm / state.params.image.height_mm.max(1.0)).clamp(0.1, 10.0);
    }

    let w_resp = ui.add(
        egui::Slider::new(&mut state.params.image.width_mm, 10.0..=300.0)
            .step_by(1.0)
            .suffix(" mm")
            .text("Width"),
    );
    if w_resp.changed() && state.aspect_locked {
        let ratio = state.image_aspect_ratio.max(0.1);
        state.params.image.height_mm = (state.params.image.width_mm / ratio).clamp(10.0, 300.0);
    }
    track_slider(&w_resp, action);

    let h_resp = ui.add(
        egui::Slider::new(&mut state.params.image.height_mm, 10.0..=300.0)
            .step_by(1.0)
            .suffix(" mm")
            .text("Height"),
    );
    if h_resp.changed() && state.aspect_locked {
        let ratio = state.image_aspect_ratio.max(0.1);
        state.params.image.width_mm = (state.params.image.height_mm * ratio).clamp(10.0, 300.0);
    }
    track_slider(&h_resp, action);
}

fn render_thickness_section(ui: &mut egui::Ui, state: &mut AppState, action: &mut SidebarAction) {
    ui.label(egui::RichText::new("4. Thickness (mm)").strong());

    let t_min_resp = ui.add(
        egui::Slider::new(&mut state.params.optical.t_min_mm, 0.4..=2.0)
            .step_by(0.05)
            .suffix(" mm")
            .text("Min (Bright)"),
    );
    if t_min_resp.changed() && state.params.optical.t_max_mm <= state.params.optical.t_min_mm + 0.05
    {
        state.params.optical.t_max_mm = (state.params.optical.t_min_mm + 0.1).min(6.0);
    }
    track_slider(&t_min_resp, action);

    let max_floor = (state.params.optical.t_min_mm + 0.1).clamp(1.5, 6.0);
    let t_max_resp = ui.add(
        egui::Slider::new(&mut state.params.optical.t_max_mm, max_floor..=6.0)
            .step_by(0.05)
            .suffix(" mm")
            .text("Max (Dark)"),
    );
    if t_max_resp.changed() {
        if state.params.optical.t_max_mm <= state.params.optical.t_min_mm {
            state.params.optical.t_min_mm = (state.params.optical.t_max_mm - 0.1).max(0.4);
        }
        let min_radius = state.params.optical.t_max_mm + 2.0;
        match &mut state.params.shape {
            ShapeProjection::Arc {
                inner_radius_mm, ..
            }
            | ShapeProjection::Cylinder { inner_radius_mm } => {
                if *inner_radius_mm < min_radius {
                    *inner_radius_mm = min_radius;
                }
            }
            ShapeProjection::Flat => {}
        }
        if let BorderStyle::PedestalBase {
            base_thickness_mm, ..
        } = &mut state.params.border
        {
            *base_thickness_mm = (*base_thickness_mm).max(state.params.optical.t_max_mm);
        }
    }
    track_slider(&t_max_resp, action);
}

fn render_border_section(ui: &mut egui::Ui, state: &mut AppState, action: &mut SidebarAction) {
    ui.label(egui::RichText::new("5. Border / Stand").strong());

    let mut kind = match state.params.border {
        BorderStyle::Framed { .. } => BorderKind::Framed,
        BorderStyle::PedestalBase { .. } => BorderKind::PedestalStand,
        BorderStyle::Frameless { .. } => BorderKind::Frameless,
    };
    let prev_kind = kind;

    ui.horizontal(|ui| {
        ui.selectable_value(&mut kind, BorderKind::Framed, "Framed");
        ui.selectable_value(&mut kind, BorderKind::PedestalStand, "Pedestal Stand");
        ui.selectable_value(&mut kind, BorderKind::Frameless, "Frameless");
    });

    if kind != prev_kind {
        let t_max = state.params.optical.t_max_mm;
        state.params.border = match kind {
            BorderKind::Framed => BorderStyle::Framed {
                width_mm: 3.0,
                ramp_mm: 1.0,
            },
            BorderKind::PedestalStand => BorderStyle::PedestalBase {
                width_mm: 3.0,
                ramp_mm: 1.0,
                base_height_mm: 3.0,
                base_thickness_mm: t_max.max(4.0),
            },
            BorderKind::Frameless => BorderStyle::Frameless { bottom_lip_mm: 1.2 },
        };
        action.changed = true;
    }

    match &mut state.params.border {
        BorderStyle::Framed { width_mm, .. } => {
            let w = ui.add(
                egui::Slider::new(width_mm, 0.0..=15.0)
                    .step_by(0.5)
                    .suffix(" mm")
                    .text("Frame Width"),
            );
            track_slider(&w, action);
        }
        BorderStyle::PedestalBase {
            width_mm,
            base_thickness_mm,
            ..
        } => {
            let w = ui.add(
                egui::Slider::new(width_mm, 0.0..=15.0)
                    .step_by(0.5)
                    .suffix(" mm")
                    .text("Frame Width"),
            );
            track_slider(&w, action);
            *base_thickness_mm = (*base_thickness_mm).max(state.params.optical.t_max_mm);
        }
        BorderStyle::Frameless { bottom_lip_mm } => {
            let lip = ui.add(
                egui::Slider::new(bottom_lip_mm, 1.2..=10.0)
                    .step_by(0.2)
                    .suffix(" mm")
                    .text("Bottom Lip"),
            );
            track_slider(&lip, action);
        }
    }
}

#[inline]
fn track_slider(response: &egui::Response, action: &mut SidebarAction) {
    if response.changed() {
        action.changed = true;
    }
    if response.dragged() {
        action.any_dragging = true;
    }
}
