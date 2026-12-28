use crate::error::LithoError;

/// Geometric projection surface onto which the lithophane thickness field is mapped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShapeProjection {
    /// Planar lithophane panel lying along the XY plane with relief extruded along +Z.
    Flat,
    /// Curved cylindrical arc panel for unassisted standing and bed stability.
    Arc {
        /// Total sweep angle in degrees, strictly in `(0.0, 359.9]`.
        angle_deg: f32,
        /// Inner concave radius in millimeters; must exceed `t_max_mm` to prevent self-intersection.
        inner_radius_mm: f32,
    },
    /// Closed 360-degree cylindrical lamp-shade lithophane.
    Cylinder {
        /// Inner radius in millimeters; must exceed `t_max_mm` to prevent self-intersection.
        inner_radius_mm: f32,
    },
}

impl Default for ShapeProjection {
    fn default() -> Self {
        Self::Arc {
            angle_deg: 60.0,
            inner_radius_mm: 50.0,
        }
    }
}

/// Structural border style padded around the image heightfield in physical millimeters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BorderStyle {
    /// Full perimeter frame at `t_max_mm` with an inward chamfer ramp into the image.
    Framed {
        /// Frame width in millimeters around all four sides.
        width_mm: f32,
        /// Linear chamfer ramp width in millimeters between the frame and image region.
        ramp_mm: f32,
    },
    /// Perimeter frame with an extra-thickened bottom pedestal for vertical print stability.
    PedestalBase {
        /// Side and top frame width in millimeters.
        width_mm: f32,
        /// Chamfer ramp width in millimeters.
        ramp_mm: f32,
        /// Height of the thickened bottom pedestal zone in millimeters.
        base_height_mm: f32,
        /// Target thickness of the bottom pedestal in millimeters.
        base_thickness_mm: f32,
    },
    /// Unframed sides/top with a mandatory bottom bed-adhesion lip at `t_max_mm`.
    Frameless {
        /// Minimum bottom bed-contact lip height in millimeters (`>= 1.2`).
        bottom_lip_mm: f32,
    },
}

impl Default for BorderStyle {
    fn default() -> Self {
        Self::Framed {
            width_mm: 3.0,
            ramp_mm: 1.0,
        }
    }
}

/// Optical Beer-Lambert light transmission and thickness bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpticalParams {
    /// Minimum thickness in millimeters for brightest whites (`>= 0.4` to prevent pinholes).
    pub t_min_mm: f32,
    /// Maximum thickness in millimeters for darkest shadows (`> t_min_mm` and `<= 15.0`).
    pub t_max_mm: f32,
    /// Material light attenuation coefficient `mu` in `mm^-1` (`0.0` falls back to linear).
    pub attenuation_mu: f32,
    /// Invert lightness mapping (positive relief vs. negative lithophane).
    pub invert: bool,
}

impl Default for OpticalParams {
    fn default() -> Self {
        Self {
            t_min_mm: 0.8,
            t_max_mm: 3.0,
            attenuation_mu: 1.5,
            invert: false,
        }
    }
}

/// Stage 1 image resampling, contrast, and spike-suppression parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImagePrepParams {
    /// Target physical width of the image region in millimeters (`>= 10.0`).
    pub width_mm: f32,
    /// Target physical height of the image region in millimeters (`>= 10.0`).
    pub height_mm: f32,
    /// Physical sampling density in pixels per millimeter (`[1.0, 20.0]`).
    pub px_per_mm: f32,
    /// Enable Contrast Limited Adaptive Histogram Equalization (CLAHE).
    pub clahe_enabled: bool,
    /// Global contrast multiplier around mid-lightness (`[0.5, 2.0]`).
    pub contrast: f32,
    /// Bilateral range/spatial spike suppression strength (`[0.0, 2.0]`).
    pub denoise_sigma: f32,
}

impl Default for ImagePrepParams {
    fn default() -> Self {
        Self {
            width_mm: 120.0,
            height_mm: 90.0,
            px_per_mm: 6.0,
            clahe_enabled: true,
            contrast: 1.0,
            denoise_sigma: 0.6,
        }
    }
}

impl ImagePrepParams {
    /// Validates Stage 1 image resampling, contrast, and denoising bounds.
    pub fn validate(&self) -> Result<(), LithoError> {
        require_finite("width_mm", self.width_mm)?;
        require_finite("height_mm", self.height_mm)?;
        require_finite("px_per_mm", self.px_per_mm)?;
        require_finite("contrast", self.contrast)?;
        require_finite("denoise_sigma", self.denoise_sigma)?;

        if self.width_mm < 10.0 {
            return Err(invalid("width_mm", "must be at least 10.0 mm"));
        }
        if self.height_mm < 10.0 {
            return Err(invalid("height_mm", "must be at least 10.0 mm"));
        }
        if !(1.0..=20.0).contains(&self.px_per_mm) {
            return Err(invalid("px_per_mm", "must be within [1.0, 20.0] px/mm"));
        }
        if !(0.5..=2.0).contains(&self.contrast) {
            return Err(invalid("contrast", "must be within [0.5, 2.0]"));
        }
        if !(0.0..=2.0).contains(&self.denoise_sigma) {
            return Err(invalid("denoise_sigma", "must be within [0.0, 2.0]"));
        }
        Ok(())
    }
}

/// Complete configuration for generating a watertight lithophane mesh.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LithoParams {
    /// Stage 1 image pre-processing and physical grid parameters.
    pub image: ImagePrepParams,
    /// Stage 2 Beer-Lambert optical transfer parameters.
    pub optical: OpticalParams,
    /// Stage 3 target 3D projection geometry.
    pub shape: ShapeProjection,
    /// Stage 2 physical border and bed-adhesion configuration.
    pub border: BorderStyle,
}

impl LithoParams {
    /// Validates all numeric bounds, finite invariants, and printability guardrails.
    pub fn validate(&self) -> Result<(), LithoError> {
        self.validate_image()?;
        self.validate_optical()?;
        self.validate_border()?;
        self.validate_shape()?;
        Ok(())
    }

    fn validate_image(&self) -> Result<(), LithoError> {
        self.image.validate()
    }

    fn validate_optical(&self) -> Result<(), LithoError> {
        let opt = &self.optical;
        require_finite("t_min_mm", opt.t_min_mm)?;
        require_finite("t_max_mm", opt.t_max_mm)?;
        require_finite("attenuation_mu", opt.attenuation_mu)?;

        if opt.t_min_mm < 0.4 {
            return Err(invalid(
                "t_min_mm",
                "must be at least 0.4 mm to prevent slicer pinholes",
            ));
        }
        if opt.t_max_mm <= opt.t_min_mm || opt.t_max_mm > 15.0 {
            return Err(invalid(
                "t_max_mm",
                "must be strictly greater than t_min_mm and at most 15.0 mm",
            ));
        }
        if opt.attenuation_mu < 0.0 {
            return Err(invalid("attenuation_mu", "must be non-negative"));
        }
        Ok(())
    }

    fn validate_border(&self) -> Result<(), LithoError> {
        match self.border {
            BorderStyle::Framed { width_mm, ramp_mm } => {
                require_non_negative_finite("width_mm", width_mm)?;
                require_non_negative_finite("ramp_mm", ramp_mm)?;
            }
            BorderStyle::PedestalBase {
                width_mm,
                ramp_mm,
                base_height_mm,
                base_thickness_mm,
            } => {
                require_non_negative_finite("width_mm", width_mm)?;
                require_non_negative_finite("ramp_mm", ramp_mm)?;
                require_non_negative_finite("base_height_mm", base_height_mm)?;
                require_finite("base_thickness_mm", base_thickness_mm)?;
                if base_thickness_mm < self.optical.t_min_mm || base_thickness_mm > 25.0 {
                    return Err(invalid(
                        "base_thickness_mm",
                        "must be at least t_min_mm and at most 25.0 mm",
                    ));
                }
            }
            BorderStyle::Frameless { bottom_lip_mm } => {
                require_finite("bottom_lip_mm", bottom_lip_mm)?;
                if bottom_lip_mm < 1.2 {
                    return Err(invalid(
                        "bottom_lip_mm",
                        "must be at least 1.2 mm to ensure bed adhesion",
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_shape(&self) -> Result<(), LithoError> {
        let t_max = self.optical.t_max_mm;
        match self.shape {
            ShapeProjection::Flat => Ok(()),
            ShapeProjection::Arc {
                angle_deg,
                inner_radius_mm,
            } => {
                require_finite("angle_deg", angle_deg)?;
                require_finite("inner_radius_mm", inner_radius_mm)?;
                if angle_deg <= 0.0 || angle_deg > 359.9 {
                    return Err(invalid("angle_deg", "must be within (0.0, 359.9] degrees"));
                }
                if inner_radius_mm <= t_max {
                    return Err(invalid(
                        "inner_radius_mm",
                        "must exceed t_max_mm to prevent normal self-intersection",
                    ));
                }
                Ok(())
            }
            ShapeProjection::Cylinder { inner_radius_mm } => {
                require_finite("inner_radius_mm", inner_radius_mm)?;
                if inner_radius_mm <= t_max {
                    return Err(invalid(
                        "inner_radius_mm",
                        "must exceed t_max_mm to prevent normal self-intersection",
                    ));
                }
                Ok(())
            }
        }
    }
}

fn require_finite(field: &'static str, value: f32) -> Result<(), LithoError> {
    if !value.is_finite() {
        return Err(invalid(field, "must be a finite number"));
    }
    Ok(())
}

fn require_non_negative_finite(field: &'static str, value: f32) -> Result<(), LithoError> {
    require_finite(field, value)?;
    if value < 0.0 {
        return Err(invalid(field, "must be non-negative"));
    }
    Ok(())
}

fn invalid(field: &'static str, reason: impl Into<String>) -> LithoError {
    LithoError::InvalidParam {
        field,
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_params_are_valid() {
        assert!(LithoParams::default().validate().is_ok());
    }

    #[test]
    fn rejects_thin_floor_below_0_4mm() {
        let mut params = LithoParams::default();
        params.optical.t_min_mm = 0.39;
        let err = params.validate().unwrap_err();
        assert!(matches!(
            err,
            LithoError::InvalidParam {
                field: "t_min_mm",
                ..
            }
        ));
    }

    #[test]
    fn rejects_invalid_t_max_and_negative_mu() {
        let mut params = LithoParams::default();
        params.optical.t_max_mm = params.optical.t_min_mm;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "t_max_mm",
                ..
            })
        ));

        params.optical.t_max_mm = 15.1;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "t_max_mm",
                ..
            })
        ));

        params = LithoParams::default();
        params.optical.attenuation_mu = -0.1;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "attenuation_mu",
                ..
            })
        ));
    }

    #[test]
    fn rejects_out_of_bounds_image_params() {
        let mut params = LithoParams::default();
        params.image.width_mm = 9.5;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "width_mm",
                ..
            })
        ));

        params = LithoParams::default();
        params.image.height_mm = 9.5;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "height_mm",
                ..
            })
        ));

        params = LithoParams::default();
        params.image.px_per_mm = 0.5;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "px_per_mm",
                ..
            })
        ));
        params.image.px_per_mm = 21.0;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "px_per_mm",
                ..
            })
        ));

        params = LithoParams::default();
        params.image.contrast = 0.4;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "contrast",
                ..
            })
        ));

        params = LithoParams::default();
        params.image.denoise_sigma = 2.5;
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "denoise_sigma",
                ..
            })
        ));
    }

    #[test]
    fn validates_border_styles_and_frameless_lip() {
        let mut params = LithoParams {
            border: BorderStyle::Frameless { bottom_lip_mm: 0.5 },
            ..Default::default()
        };
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "bottom_lip_mm",
                ..
            })
        ));

        params.border = BorderStyle::Frameless { bottom_lip_mm: 1.2 };
        assert!(params.validate().is_ok());

        params.border = BorderStyle::Framed {
            width_mm: -1.0,
            ramp_mm: 1.0,
        };
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "width_mm",
                ..
            })
        ));

        params.border = BorderStyle::PedestalBase {
            width_mm: 3.0,
            ramp_mm: -0.5,
            base_height_mm: 3.0,
            base_thickness_mm: 4.0,
        };
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "ramp_mm",
                ..
            })
        ));
    }

    #[test]
    fn validates_shape_curvature_and_angle_bounds() {
        let mut params = LithoParams {
            shape: ShapeProjection::Flat,
            ..Default::default()
        };
        assert!(params.validate().is_ok());

        params.shape = ShapeProjection::Arc {
            angle_deg: 0.0,
            inner_radius_mm: 50.0,
        };
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "angle_deg",
                ..
            })
        ));

        params.shape = ShapeProjection::Arc {
            angle_deg: 360.0,
            inner_radius_mm: 50.0,
        };
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "angle_deg",
                ..
            })
        ));

        params.shape = ShapeProjection::Arc {
            angle_deg: 60.0,
            inner_radius_mm: params.optical.t_max_mm,
        };
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "inner_radius_mm",
                ..
            })
        ));

        params.shape = ShapeProjection::Cylinder {
            inner_radius_mm: 2.5,
        };
        assert!(matches!(
            params.validate(),
            Err(LithoError::InvalidParam {
                field: "inner_radius_mm",
                ..
            })
        ));
    }

    #[test]
    fn rejects_nan_and_infinity_values() {
        let mut params = LithoParams::default();
        params.optical.t_min_mm = f32::NAN;
        assert!(params.validate().is_err());

        params = LithoParams::default();
        params.image.width_mm = f32::INFINITY;
        assert!(params.validate().is_err());
    }
}
