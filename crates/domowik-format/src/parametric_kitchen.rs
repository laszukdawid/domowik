//! Parametric kitchen cabinetry, corner units, countertops with constructive
//! cutouts, and kitchen sinks.
//!
//! All dimensions are overall exterior physical extents in millimetres
//! (`widthMm × depthMm × heightMm`, or `thicknessMm` for countertop slabs).
//! Plan-space coordinates use `+X` right and `+Y` front (matching Domowik's
//! 2D plan convention; in 3D glTF space, local `-Z` maps to plan `+Y`).

use crate::parametric::{check_range, AutoCount, DetailLevel};
use crate::parametric_living::Handing;
use serde::{Deserialize, Serialize};

/// Validated material slots emitted by [`KitchenCabinetParams`] meshes.
pub const KITCHEN_CABINET_MATERIAL_SLOTS: &[&str] = &["default", "front", "worktop", "handle"];
/// Validated material slots emitted by [`CornerCabinetParams`] meshes.
pub const CORNER_CABINET_MATERIAL_SLOTS: &[&str] = &["default", "front", "worktop", "handle"];
/// Validated material slots emitted by [`CountertopParams`] meshes.
pub const COUNTERTOP_MATERIAL_SLOTS: &[&str] = &["worktop"];
/// Validated material slots emitted by [`KitchenSinkParams`] meshes.
pub const KITCHEN_SINK_MATERIAL_SLOTS: &[&str] = &["basin", "faucet"];

/// Structural mounting and architectural role for a procedural kitchen cabinet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KitchenCabinetVariant {
    #[default]
    Base,
    Upper,
    Tall,
    SinkBase,
    Island,
}

impl KitchenCabinetVariant {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Upper => "upper",
            Self::Tall => "tall",
            Self::SinkBase => "sinkBase",
            Self::Island => "island",
        }
    }
}

/// Front door/drawer styling for kitchen cabinets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KitchenFrontStyle {
    #[default]
    Shaker,
    Flat,
}

impl KitchenFrontStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shaker => "shaker",
            Self::Flat => "flat",
        }
    }
}

/// Handle hardware style for kitchen cabinets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KitchenHandleStyle {
    #[default]
    Bar,
    Knob,
    None,
}

impl KitchenHandleStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Knob => "knob",
            Self::None => "none",
        }
    }
}

fn default_toe_kick_height_mm() -> f64 {
    100.0
}

fn default_toe_kick_inset_mm() -> f64 {
    70.0
}

fn default_countertop_thickness_mm() -> f64 {
    40.0
}

/// Basin layout for a standalone or integrated kitchen sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SinkBowlConfig {
    #[default]
    Single,
    Double,
}

impl SinkBowlConfig {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Double => "double",
        }
    }
}

/// Parameters for a procedural kitchen cabinet (`archetype: "kitchen-cabinet"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KitchenCabinetParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub variant: KitchenCabinetVariant,
    #[serde(default)]
    pub front_style: KitchenFrontStyle,
    #[serde(default)]
    pub door_count: AutoCount,
    #[serde(default)]
    pub drawer_count: AutoCount,
    #[serde(default = "default_toe_kick_height_mm")]
    pub toe_kick_height_mm: f64,
    #[serde(default = "default_toe_kick_inset_mm")]
    pub toe_kick_inset_mm: f64,
    #[serde(default)]
    pub handle_style: KitchenHandleStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_worktop: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sink_bowls: Option<SinkBowlConfig>,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for KitchenCabinetParams {
    fn default() -> Self {
        Self {
            width_mm: 600.0,
            depth_mm: 600.0,
            height_mm: 900.0,
            variant: KitchenCabinetVariant::Base,
            front_style: KitchenFrontStyle::Shaker,
            door_count: AutoCount::Auto,
            drawer_count: AutoCount::Auto,
            toe_kick_height_mm: default_toe_kick_height_mm(),
            toe_kick_inset_mm: default_toe_kick_inset_mm(),
            handle_style: KitchenHandleStyle::Bar,
            has_worktop: None,
            sink_bowls: None,
            detail: DetailLevel::Standard,
        }
    }
}

impl KitchenCabinetParams {
    pub const MIN_WIDTH_MM: f64 = 250.0;
    pub const MAX_WIDTH_MM: f64 = 3600.0;
    pub const MIN_DEPTH_MM: f64 = 250.0;
    pub const MAX_DEPTH_MM: f64 = 1400.0;
    pub const MIN_HEIGHT_MM: f64 = 350.0;
    pub const MAX_HEIGHT_MM: f64 = 2600.0;
    pub const MAX_TOE_KICK_HEIGHT_MM: f64 = 200.0;
    pub const MAX_TOE_KICK_INSET_MM: f64 = 120.0;
    pub const MIN_DOOR_WIDTH_MM: f64 = 160.0;

    /// Variant-specific `[width_range, depth_range, height_range]` bounds in mm.
    pub const fn variant_bounds_mm(&self) -> ([f64; 2], [f64; 2], [f64; 2]) {
        match self.variant {
            KitchenCabinetVariant::Base => ([250.0, 2400.0], [400.0, 900.0], [600.0, 1100.0]),
            KitchenCabinetVariant::Upper => ([250.0, 2400.0], [250.0, 600.0], [350.0, 1300.0]),
            KitchenCabinetVariant::Tall => ([300.0, 1800.0], [400.0, 900.0], [1400.0, 2600.0]),
            KitchenCabinetVariant::SinkBase => ([450.0, 2000.0], [450.0, 900.0], [650.0, 1100.0]),
            KitchenCabinetVariant::Island => ([800.0, 3600.0], [600.0, 1400.0], [700.0, 1150.0]),
        }
    }

    /// Effective toe-kick height in mm (always `0.0` for wall-hung `Upper` units).
    pub fn resolved_toe_kick_height_mm(&self) -> f64 {
        if self.variant == KitchenCabinetVariant::Upper {
            0.0
        } else {
            self.toe_kick_height_mm
        }
    }

    /// Effective toe-kick front recession in mm (`0.0` for `Upper` or flush units).
    pub fn resolved_toe_kick_inset_mm(&self) -> f64 {
        if self.variant == KitchenCabinetVariant::Upper || self.toe_kick_height_mm <= 0.0 {
            0.0
        } else {
            self.toe_kick_inset_mm
        }
    }

    /// Whether a worktop cap/rim is included on this cabinet.
    pub fn resolved_has_worktop(&self) -> bool {
        self.has_worktop.unwrap_or(matches!(
            self.variant,
            KitchenCabinetVariant::Base
                | KitchenCabinetVariant::SinkBase
                | KitchenCabinetVariant::Island
        ))
    }

    /// Effective number of operable drawer rows on the front face.
    pub fn resolved_drawer_count(&self) -> u8 {
        match self.drawer_count {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => match self.variant {
                KitchenCabinetVariant::Base => {
                    if self.height_mm >= 680.0 {
                        1
                    } else {
                        0
                    }
                }
                KitchenCabinetVariant::Island => 1,
                KitchenCabinetVariant::Upper
                | KitchenCabinetVariant::Tall
                | KitchenCabinetVariant::SinkBase => 0,
            },
        }
    }

    /// Effective number of front hinged door columns.
    pub fn resolved_door_count(&self) -> u8 {
        match self.door_count {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let usable_w = (self.width_mm - 20.0).max(Self::MIN_DOOR_WIDTH_MM);
                let max_fit = (usable_w / Self::MIN_DOOR_WIDTH_MM).floor().clamp(1.0, 6.0);
                match self.variant {
                    KitchenCabinetVariant::Base => {
                        if matches!(self.drawer_count, AutoCount::Fixed(n) if n >= 3) {
                            0
                        } else {
                            (self.width_mm / 520.0).round().clamp(1.0, max_fit.min(5.0)) as u8
                        }
                    }
                    KitchenCabinetVariant::Upper => {
                        (self.width_mm / 460.0).round().clamp(1.0, max_fit.min(5.0)) as u8
                    }
                    KitchenCabinetVariant::Tall => {
                        (self.width_mm / 650.0).round().clamp(1.0, max_fit.min(4.0)) as u8
                    }
                    KitchenCabinetVariant::SinkBase => {
                        if self.width_mm >= 1350.0 {
                            3.min(max_fit as u8)
                        } else if self.width_mm >= 650.0 {
                            2.min(max_fit as u8)
                        } else {
                            1
                        }
                    }
                    KitchenCabinetVariant::Island => {
                        (self.width_mm / 550.0).round().clamp(1.0, max_fit.min(6.0)) as u8
                    }
                }
            }
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let (wr, dr, hr) = self.variant_bounds_mm();
        check_range("widthMm", self.width_mm, wr[0], wr[1])?;
        check_range("depthMm", self.depth_mm, dr[0], dr[1])?;
        check_range("heightMm", self.height_mm, hr[0], hr[1])?;
        check_range(
            "toeKickHeightMm",
            self.toe_kick_height_mm,
            0.0,
            Self::MAX_TOE_KICK_HEIGHT_MM,
        )?;
        check_range(
            "toeKickInsetMm",
            self.toe_kick_inset_mm,
            0.0,
            Self::MAX_TOE_KICK_INSET_MM,
        )?;

        let toe_h = self.resolved_toe_kick_height_mm();
        let toe_inset = self.resolved_toe_kick_inset_mm();
        if self.variant != KitchenCabinetVariant::Upper {
            if self.height_mm - toe_h < 250.0 {
                return Err(format!(
                    "toeKickHeightMm ({toe_h:.0}) leaves too little cabinet body height inside {:.0} mm",
                    self.height_mm
                ));
            }
            if toe_inset > self.depth_mm * 0.35 {
                return Err(format!(
                    "toeKickInsetMm ({toe_inset:.0}) exceeds 35% of cabinet depth ({:.0} mm)",
                    self.depth_mm
                ));
            }
        }

        if self.sink_bowls.is_some() && self.variant != KitchenCabinetVariant::SinkBase {
            return Err("sinkBowls is only supported on sinkBase kitchen cabinets".into());
        }
        if matches!(self.sink_bowls, Some(SinkBowlConfig::Double)) && self.width_mm < 700.0 {
            return Err(format!(
                "double-bowl integrated sink requires widthMm >= 700 (got {:.0})",
                self.width_mm
            ));
        }

        let doors = self.resolved_door_count();
        let drawers = self.resolved_drawer_count();
        if doors > 6 {
            return Err(format!(
                "kitchen-cabinet doorCount must be 0..=6, got {doors}"
            ));
        }
        if drawers > 5 {
            return Err(format!(
                "kitchen-cabinet drawerCount must be 0..=5, got {drawers}"
            ));
        }
        if self.variant == KitchenCabinetVariant::Upper && drawers > 0 {
            return Err("upper kitchen cabinet does not support drawers".into());
        }
        if self.variant == KitchenCabinetVariant::SinkBase {
            if drawers > 0 {
                return Err(
                    "sinkBase kitchen cabinet reserves the upper bay for sink clearance and does not support drawers"
                        .into(),
                );
            }
            if doors == 0 {
                return Err("sinkBase kitchen cabinet requires at least 1 door".into());
            }
        }
        if doors == 0 && drawers == 0 {
            return Err("kitchen cabinet requires at least one door or drawer".into());
        }
        if doors > 0 {
            let per_door = (self.width_mm - 20.0) / f64::from(doors);
            if per_door < Self::MIN_DOOR_WIDTH_MM {
                return Err(format!(
                    "{doors} doors on a {:.0} mm kitchen cabinet would make each door {:.0} mm wide (minimum {:.0} mm)",
                    self.width_mm, per_door, Self::MIN_DOOR_WIDTH_MM
                ));
            }
        }
        if drawers > 0 {
            let worktop_h = if self.resolved_has_worktop() {
                40.0
            } else {
                0.0
            };
            let body_h = self.height_mm - toe_h - worktop_h;
            let min_needed = f64::from(drawers) * 110.0 + if doors > 0 { 200.0 } else { 0.0 };
            if body_h < min_needed {
                return Err(format!(
                    "{drawers} drawer(s){} do not fit inside a {:.0} mm cabinet body",
                    if doors > 0 { " + doors" } else { "" },
                    body_h
                ));
            }
        }
        Ok(())
    }
}

/// Footprint geometry for a procedural kitchen corner cabinet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CornerCabinetStyle {
    #[default]
    LCorner,
    Diagonal,
}

impl CornerCabinetStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LCorner => "lCorner",
            Self::Diagonal => "diagonal",
        }
    }
}

/// Floor-standing base or wall-hung upper mounting for a corner cabinet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CornerCabinetMount {
    #[default]
    Base,
    Upper,
}

impl CornerCabinetMount {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Upper => "upper",
        }
    }
}

/// Parameters for a procedural kitchen corner cabinet (`archetype: "corner-cabinet"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CornerCabinetParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: CornerCabinetStyle,
    #[serde(default)]
    pub mount: CornerCabinetMount,
    #[serde(default)]
    pub handing: Handing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_depth_mm: Option<f64>,
    #[serde(default)]
    pub front_style: KitchenFrontStyle,
    #[serde(default)]
    pub handle_style: KitchenHandleStyle,
    #[serde(default = "default_toe_kick_height_mm")]
    pub toe_kick_height_mm: f64,
    #[serde(default = "default_toe_kick_inset_mm")]
    pub toe_kick_inset_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_worktop: Option<bool>,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for CornerCabinetParams {
    fn default() -> Self {
        Self {
            width_mm: 900.0,
            depth_mm: 900.0,
            height_mm: 900.0,
            style: CornerCabinetStyle::LCorner,
            mount: CornerCabinetMount::Base,
            handing: Handing::Left,
            run_depth_mm: None,
            front_style: KitchenFrontStyle::Shaker,
            handle_style: KitchenHandleStyle::Bar,
            toe_kick_height_mm: default_toe_kick_height_mm(),
            toe_kick_inset_mm: default_toe_kick_inset_mm(),
            has_worktop: None,
            detail: DetailLevel::Standard,
        }
    }
}

impl CornerCabinetParams {
    pub const MIN_WIDTH_MM: f64 = 550.0;
    pub const MAX_WIDTH_MM: f64 = 1500.0;
    pub const MIN_DEPTH_MM: f64 = 550.0;
    pub const MAX_DEPTH_MM: f64 = 1500.0;
    pub const MIN_HEIGHT_MM: f64 = 350.0;
    pub const MAX_HEIGHT_MM: f64 = 2600.0;
    pub const MIN_RUN_DEPTH_MM: f64 = 220.0;
    pub const MIN_INNER_CLEARANCE_MM: f64 = 160.0;

    /// Effective wing run depth matching adjacent straight kitchen cabinets.
    pub fn resolved_run_depth_mm(&self) -> f64 {
        self.run_depth_mm.unwrap_or_else(|| {
            let max_d = (self.width_mm.min(self.depth_mm) - Self::MIN_INNER_CLEARANCE_MM)
                .max(Self::MIN_RUN_DEPTH_MM);
            let nominal: f64 = match self.mount {
                CornerCabinetMount::Base => 600.0,
                CornerCabinetMount::Upper => 350.0,
            };
            nominal.clamp(Self::MIN_RUN_DEPTH_MM, max_d)
        })
    }

    pub fn resolved_toe_kick_height_mm(&self) -> f64 {
        if self.mount == CornerCabinetMount::Upper {
            0.0
        } else {
            self.toe_kick_height_mm
        }
    }

    pub fn resolved_toe_kick_inset_mm(&self) -> f64 {
        if self.mount == CornerCabinetMount::Upper || self.toe_kick_height_mm <= 0.0 {
            0.0
        } else {
            self.toe_kick_inset_mm
        }
    }

    pub fn resolved_has_worktop(&self) -> bool {
        self.has_worktop
            .unwrap_or(self.mount == CornerCabinetMount::Base)
    }

    pub fn validate(&self) -> Result<(), String> {
        check_range(
            "widthMm",
            self.width_mm,
            Self::MIN_WIDTH_MM,
            Self::MAX_WIDTH_MM,
        )?;
        check_range(
            "depthMm",
            self.depth_mm,
            Self::MIN_DEPTH_MM,
            Self::MAX_DEPTH_MM,
        )?;
        check_range(
            "heightMm",
            self.height_mm,
            Self::MIN_HEIGHT_MM,
            Self::MAX_HEIGHT_MM,
        )?;
        check_range(
            "toeKickHeightMm",
            self.toe_kick_height_mm,
            0.0,
            KitchenCabinetParams::MAX_TOE_KICK_HEIGHT_MM,
        )?;
        check_range(
            "toeKickInsetMm",
            self.toe_kick_inset_mm,
            0.0,
            KitchenCabinetParams::MAX_TOE_KICK_INSET_MM,
        )?;
        if let Some(rd) = self.run_depth_mm {
            check_range("runDepthMm", rd, Self::MIN_RUN_DEPTH_MM, Self::MAX_DEPTH_MM)?;
        }
        let run_d = self.resolved_run_depth_mm();
        if run_d < Self::MIN_RUN_DEPTH_MM
            || self.width_mm - run_d < Self::MIN_INNER_CLEARANCE_MM
            || self.depth_mm - run_d < Self::MIN_INNER_CLEARANCE_MM
        {
            return Err(format!(
                "corner-cabinet runDepthMm ({run_d:.0}) must leave at least {:.0} mm inner face width inside {:.0}×{:.0} mm",
                Self::MIN_INNER_CLEARANCE_MM,
                self.width_mm,
                self.depth_mm
            ));
        }
        if self.mount == CornerCabinetMount::Base {
            let toe_h = self.resolved_toe_kick_height_mm();
            let toe_inset = self.resolved_toe_kick_inset_mm();
            if self.height_mm - toe_h < 250.0 {
                return Err(format!(
                    "toeKickHeightMm ({toe_h:.0}) leaves too little corner cabinet height inside {:.0} mm",
                    self.height_mm
                ));
            }
            if toe_inset > run_d * 0.35 {
                return Err(format!(
                    "toeKickInsetMm ({toe_inset:.0}) exceeds 35% of corner runDepthMm ({run_d:.0})"
                ));
            }
        }
        Ok(())
    }
}

/// Edge cross-section profile along the perimeter of a countertop slab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CountertopEdgeProfile {
    #[default]
    Square,
    Beveled,
    Bullnose,
}

impl CountertopEdgeProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Beveled => "beveled",
            Self::Bullnose => "bullnose",
        }
    }
}

/// Semantic purpose of a through-cutout opening in a countertop slab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CutoutKind {
    #[default]
    Sink,
    Cooktop,
    Custom,
}

impl CutoutKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sink => "sink",
            Self::Cooktop => "cooktop",
            Self::Custom => "custom",
        }
    }
}

/// One rectangular or rounded-corner through-opening in a [`CountertopParams`] slab.
///
/// Coordinates are in local plan millimetres (`+X` right, `+Y` front). When
/// `CountertopParams::outline_mm` is omitted, `(0, 0)` is the center of the
/// rectangular slab; when `outline_mm` is provided, `(center_x_mm, center_y_mm)`
/// uses the same coordinate frame as `outline_mm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CountertopCutout {
    #[serde(default)]
    pub kind: CutoutKind,
    pub center_x_mm: f64,
    pub center_y_mm: f64,
    pub width_mm: f64,
    pub depth_mm: f64,
    #[serde(default)]
    pub corner_radius_mm: f64,
}

impl CountertopCutout {
    pub const MIN_WIDTH_MM: f64 = 100.0;
    pub const MAX_WIDTH_MM: f64 = 2000.0;
    pub const MIN_DEPTH_MM: f64 = 100.0;
    pub const MAX_DEPTH_MM: f64 = 1200.0;
}

/// Parameters for a procedural kitchen countertop slab (`archetype: "countertop"`).
///
/// Supports rectangular slabs (`width_mm × depth_mm`) or arbitrary simple 2D
/// polygon outlines (`outline_mm`), square/beveled/bullnose edge profiles, and
/// real constructive-face through-cutouts for sinks and cooktops without any
/// external mesh-boolean library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CountertopParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    /// Slab vertical thickness in millimetres. Serialized on the wire as `heightMm`
    /// for uniform parametric dimension handling while also accepting `thicknessMm`.
    #[serde(
        default = "default_countertop_thickness_mm",
        rename = "heightMm",
        alias = "thicknessMm"
    )]
    pub thickness_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline_mm: Option<Vec<[f64; 2]>>,
    #[serde(default)]
    pub edge_profile: CountertopEdgeProfile,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cutouts: Vec<CountertopCutout>,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for CountertopParams {
    fn default() -> Self {
        Self {
            width_mm: 1800.0,
            depth_mm: 620.0,
            thickness_mm: default_countertop_thickness_mm(),
            outline_mm: None,
            edge_profile: CountertopEdgeProfile::Square,
            cutouts: Vec::new(),
            detail: DetailLevel::Standard,
        }
    }
}

impl CountertopParams {
    pub const MIN_WIDTH_MM: f64 = 300.0;
    pub const MAX_WIDTH_MM: f64 = 6000.0;
    pub const MIN_DEPTH_MM: f64 = 300.0;
    pub const MAX_DEPTH_MM: f64 = 2400.0;
    pub const MIN_THICKNESS_MM: f64 = 15.0;
    pub const MAX_THICKNESS_MM: f64 = 120.0;
    pub const MAX_OUTLINE_VERTICES: usize = 64;
    pub const MAX_CUTOUTS: usize = 6;
    pub const MIN_CUTOUT_MARGIN_MM: f64 = 25.0;

    /// Constructs a countertop from an explicit simple 2D polygon outline in mm,
    /// computing overall `width_mm` and `depth_mm` directly from the outline's
    /// axis-aligned bounding box.
    pub fn from_outline(
        outline_mm: Vec<[f64; 2]>,
        thickness_mm: f64,
        edge_profile: CountertopEdgeProfile,
        cutouts: Vec<CountertopCutout>,
    ) -> Result<Self, String> {
        let (min_x, max_x, min_y, max_y) = polygon_bounds(&outline_mm)
            .ok_or_else(|| "countertop outlineMm must contain finite vertices".to_owned())?;
        let params = Self {
            width_mm: max_x - min_x,
            depth_mm: max_y - min_y,
            thickness_mm,
            outline_mm: Some(outline_mm),
            edge_profile,
            cutouts,
            detail: DetailLevel::Standard,
        };
        params.validate()?;
        Ok(params)
    }

    /// Returns the CCW outer polygon centered at `(0, 0)` in millimetres along
    /// with the `(cx, cy)` translation subtracted from raw outline coordinates
    /// (so cutouts shift identically into centered local slab space).
    pub fn centered_outline_mm(&self) -> Result<(Vec<[f64; 2]>, [f64; 2]), String> {
        if let Some(ref poly) = self.outline_mm {
            let (min_x, max_x, min_y, max_y) = polygon_bounds(poly)
                .ok_or_else(|| "countertop outlineMm contains non-finite vertices".to_owned())?;
            let cx = 0.5 * (min_x + max_x);
            let cy = 0.5 * (min_y + max_y);
            let mut centered: Vec<[f64; 2]> = poly.iter().map(|p| [p[0] - cx, p[1] - cy]).collect();
            if signed_area_2d(&centered) < 0.0 {
                centered.reverse();
            }
            Ok((centered, [cx, cy]))
        } else {
            let hw = self.width_mm * 0.5;
            let hd = self.depth_mm * 0.5;
            Ok((vec![[-hw, -hd], [hw, -hd], [hw, hd], [-hw, hd]], [0.0, 0.0]))
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        check_range(
            "widthMm",
            self.width_mm,
            Self::MIN_WIDTH_MM,
            Self::MAX_WIDTH_MM,
        )?;
        check_range(
            "depthMm",
            self.depth_mm,
            Self::MIN_DEPTH_MM,
            Self::MAX_DEPTH_MM,
        )?;
        check_range(
            "thicknessMm",
            self.thickness_mm,
            Self::MIN_THICKNESS_MM,
            Self::MAX_THICKNESS_MM,
        )?;
        if self.cutouts.len() > Self::MAX_CUTOUTS {
            return Err(format!(
                "countertop supports at most {} cutouts (got {})",
                Self::MAX_CUTOUTS,
                self.cutouts.len()
            ));
        }

        if let Some(ref poly) = self.outline_mm {
            if poly.len() < 3 || poly.len() > Self::MAX_OUTLINE_VERTICES {
                return Err(format!(
                    "countertop outlineMm must have 3..={} vertices (got {})",
                    Self::MAX_OUTLINE_VERTICES,
                    poly.len()
                ));
            }
            for (i, pt) in poly.iter().enumerate() {
                if !pt[0].is_finite()
                    || !pt[1].is_finite()
                    || pt[0].abs() > crate::COORD_BOUND_MM
                    || pt[1].abs() > crate::COORD_BOUND_MM
                {
                    return Err(format!(
                        "countertop outlineMm vertex {i} is non-finite or out of bounds"
                    ));
                }
            }
            let n = poly.len();
            for i in 0..n {
                let a = poly[i];
                let b = poly[(i + 1) % n];
                if (b[0] - a[0]).hypot(b[1] - a[1]) < 1.0 {
                    return Err(format!(
                        "countertop outlineMm edge {i} is shorter than 1 mm"
                    ));
                }
            }
            if polygon_has_self_intersection(poly) {
                return Err(
                    "countertop outlineMm must be a simple non-self-intersecting polygon".into(),
                );
            }
            let area = signed_area_2d(poly).abs();
            if area < 10_000.0 {
                return Err(format!(
                    "countertop outlineMm area ({area:.1} mm²) is too small (minimum 10000 mm²)"
                ));
            }
            let (min_x, max_x, min_y, max_y) = polygon_bounds(poly).unwrap();
            let ow = max_x - min_x;
            let od = max_y - min_y;
            if (ow - self.width_mm).abs() > 1.0 || (od - self.depth_mm).abs() > 1.0 {
                return Err(format!(
                    "countertop outlineMm extent ({ow:.1}×{od:.1} mm) must match widthMm×depthMm ({:.1}×{:.1} mm)",
                    self.width_mm, self.depth_mm
                ));
            }
        }

        let (outer, shift) = self.centered_outline_mm()?;
        let mut cutout_boxes: Vec<[f64; 4]> = Vec::with_capacity(self.cutouts.len());

        for (idx, cut) in self.cutouts.iter().enumerate() {
            if !cut.center_x_mm.is_finite() || !cut.center_y_mm.is_finite() {
                return Err(format!("countertop cutout {idx} has non-finite center"));
            }
            check_range(
                "cutout.widthMm",
                cut.width_mm,
                CountertopCutout::MIN_WIDTH_MM,
                CountertopCutout::MAX_WIDTH_MM,
            )?;
            check_range(
                "cutout.depthMm",
                cut.depth_mm,
                CountertopCutout::MIN_DEPTH_MM,
                CountertopCutout::MAX_DEPTH_MM,
            )?;
            let max_r = cut.width_mm.min(cut.depth_mm) * 0.48;
            check_range("cutout.cornerRadiusMm", cut.corner_radius_mm, 0.0, max_r)?;

            let cx = cut.center_x_mm - shift[0];
            let cy = cut.center_y_mm - shift[1];
            let hw = cut.width_mm * 0.5;
            let hd = cut.depth_mm * 0.5;
            let rect_pts = [
                [cx - hw, cy - hd],
                [cx + hw, cy - hd],
                [cx + hw, cy + hd],
                [cx - hw, cy + hd],
            ];
            for corner in &rect_pts {
                if !point_strictly_in_polygon(*corner, &outer) {
                    return Err(format!(
                        "countertop cutout {idx} extends outside the countertop outline"
                    ));
                }
            }
            if !point_strictly_in_polygon([cx, cy], &outer) {
                return Err(format!(
                    "countertop cutout {idx} center lies outside the countertop outline"
                ));
            }
            // Also verify no outer polygon vertex falls inside the cutout box,
            // catching concave re-entrant corners protruding into a cutout.
            for ov in &outer {
                if ov[0] >= cx - hw - Self::MIN_CUTOUT_MARGIN_MM
                    && ov[0] <= cx + hw + Self::MIN_CUTOUT_MARGIN_MM
                    && ov[1] >= cy - hd - Self::MIN_CUTOUT_MARGIN_MM
                    && ov[1] <= cy + hd + Self::MIN_CUTOUT_MARGIN_MM
                    && ov[0] > cx - hw
                    && ov[0] < cx + hw
                    && ov[1] > cy - hd
                    && ov[1] < cy + hd
                {
                    return Err(format!(
                        "countertop cutout {idx} intersects the countertop perimeter"
                    ));
                }
            }
            let min_dist_sq = Self::MIN_CUTOUT_MARGIN_MM * Self::MIN_CUTOUT_MARGIN_MM;
            let n_out = outer.len();
            for i in 0..4 {
                let ca = rect_pts[i];
                let cb = rect_pts[(i + 1) % 4];
                for j in 0..n_out {
                    let oa = outer[j];
                    let ob = outer[(j + 1) % n_out];
                    if segments_distance_sq_2d(ca, cb, oa, ob) < min_dist_sq - 1e-6 {
                        return Err(format!(
                            "countertop cutout {idx} must keep at least {:.0} mm rim margin from the outer edge",
                            Self::MIN_CUTOUT_MARGIN_MM
                        ));
                    }
                }
            }

            let bbox = [cx - hw, cx + hw, cy - hd, cy + hd];
            for (prev_idx, prev) in cutout_boxes.iter().enumerate() {
                let sep_x = (bbox[0] - prev[1]).max(prev[0] - bbox[1]);
                let sep_y = (bbox[2] - prev[3]).max(prev[2] - bbox[3]);
                if sep_x.max(sep_y) < Self::MIN_CUTOUT_MARGIN_MM - 1e-6 {
                    return Err(format!(
                        "countertop cutouts {prev_idx} and {idx} must stay at least {:.0} mm apart",
                        Self::MIN_CUTOUT_MARGIN_MM
                    ));
                }
            }
            cutout_boxes.push(bbox);
        }

        Ok(())
    }
}

/// Installation mount style for a procedural kitchen sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SinkMountStyle {
    #[default]
    TopMount,
    Undermount,
    ApronFront,
}

impl SinkMountStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TopMount => "topMount",
            Self::Undermount => "undermount",
            Self::ApronFront => "apronFront",
        }
    }
}

/// Faucet geometry style for a procedural kitchen sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FaucetStyle {
    #[default]
    Gooseneck,
    LowArc,
    None,
}

impl FaucetStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gooseneck => "gooseneck",
            Self::LowArc => "lowArc",
            Self::None => "none",
        }
    }
}

/// Parameters for a procedural kitchen sink (`archetype: "kitchen-sink"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KitchenSinkParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub bowls: SinkBowlConfig,
    #[serde(default)]
    pub mount_style: SinkMountStyle,
    #[serde(default)]
    pub faucet_style: FaucetStyle,
    #[serde(default)]
    pub drainboard: bool,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for KitchenSinkParams {
    fn default() -> Self {
        Self {
            width_mm: 800.0,
            depth_mm: 500.0,
            height_mm: 450.0,
            bowls: SinkBowlConfig::Single,
            mount_style: SinkMountStyle::TopMount,
            faucet_style: FaucetStyle::Gooseneck,
            drainboard: false,
            detail: DetailLevel::Standard,
        }
    }
}

impl KitchenSinkParams {
    pub const MIN_WIDTH_MM: f64 = 350.0;
    pub const MIN_DOUBLE_WIDTH_MM: f64 = 650.0;
    pub const MAX_WIDTH_MM: f64 = 1500.0;
    pub const MIN_DEPTH_MM: f64 = 350.0;
    pub const MAX_DEPTH_MM: f64 = 750.0;
    pub const MIN_HEIGHT_MM: f64 = 150.0;
    pub const MAX_HEIGHT_MM: f64 = 700.0;

    pub fn min_width_for_config(&self) -> f64 {
        match (self.bowls, self.drainboard) {
            (SinkBowlConfig::Single, false) => Self::MIN_WIDTH_MM,
            (SinkBowlConfig::Single, true) => 600.0,
            (SinkBowlConfig::Double, false) => Self::MIN_DOUBLE_WIDTH_MM,
            (SinkBowlConfig::Double, true) => 850.0,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        check_range(
            "widthMm",
            self.width_mm,
            self.min_width_for_config(),
            Self::MAX_WIDTH_MM,
        )?;
        check_range(
            "depthMm",
            self.depth_mm,
            Self::MIN_DEPTH_MM,
            Self::MAX_DEPTH_MM,
        )?;
        check_range(
            "heightMm",
            self.height_mm,
            Self::MIN_HEIGHT_MM,
            Self::MAX_HEIGHT_MM,
        )?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Pure 2D geometric predicates for countertop outline & cutout validation
// ---------------------------------------------------------------------------

fn polygon_bounds(pts: &[[f64; 2]]) -> Option<(f64, f64, f64, f64)> {
    if pts.is_empty() {
        return None;
    }
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in pts {
        if !p[0].is_finite() || !p[1].is_finite() {
            return None;
        }
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    Some((min_x, max_x, min_y, max_y))
}

pub(crate) fn signed_area_2d(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn orient_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn on_segment_2d(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    let eps = 1e-6;
    p[0] >= a[0].min(b[0]) - eps
        && p[0] <= a[0].max(b[0]) + eps
        && p[1] >= a[1].min(b[1]) - eps
        && p[1] <= a[1].max(b[1]) + eps
}

fn segments_intersect_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let eps = 1e-7;
    let o1 = orient_2d(a, b, c);
    let o2 = orient_2d(a, b, d);
    let o3 = orient_2d(c, d, a);
    let o4 = orient_2d(c, d, b);
    if ((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps))
        && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps))
    {
        return true;
    }
    (o1.abs() <= eps && on_segment_2d(a, b, c))
        || (o2.abs() <= eps && on_segment_2d(a, b, d))
        || (o3.abs() <= eps && on_segment_2d(c, d, a))
        || (o4.abs() <= eps && on_segment_2d(c, d, b))
}

fn polygon_has_self_intersection(pts: &[[f64; 2]]) -> bool {
    let n = pts.len();
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        for j in (i + 2)..n {
            if i == 0 && j + 1 == n {
                continue;
            }
            let c = pts[j];
            let d = pts[(j + 1) % n];
            if segments_intersect_2d(a, b, c, d) {
                return true;
            }
        }
    }
    false
}

fn point_strictly_in_polygon(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x_int = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x_int {
                inside = !inside;
            }
        }
    }
    inside
}

fn point_to_segment_dist_sq_2d(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq <= 1e-12 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0)
    };
    let qx = a[0] + t * dx;
    let qy = a[1] + t * dy;
    let ex = p[0] - qx;
    let ey = p[1] - qy;
    ex * ex + ey * ey
}

fn segments_distance_sq_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    if segments_intersect_2d(a, b, c, d) {
        return 0.0;
    }
    point_to_segment_dist_sq_2d(a, c, d)
        .min(point_to_segment_dist_sq_2d(b, c, d))
        .min(point_to_segment_dist_sq_2d(c, a, b))
        .min(point_to_segment_dist_sq_2d(d, a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParametricAsset, ParametricKind};

    #[test]
    fn exact_five_legacy_kitchen_catalog_ids_map_without_clamping() {
        let cases = [
            (
                "kitchen-base-cabinet",
                [625.0, 615.0, 905.0],
                KitchenCabinetVariant::Base,
            ),
            (
                "kitchen-wall-cabinet",
                [840.0, 360.0, 720.0],
                KitchenCabinetVariant::Upper,
            ),
            (
                "pantry-cabinet",
                [650.0, 610.0, 2180.0],
                KitchenCabinetVariant::Tall,
            ),
            (
                "sink-cabinet",
                [920.0, 605.0, 900.0],
                KitchenCabinetVariant::SinkBase,
            ),
            (
                "kitchen-island",
                [1750.0, 880.0, 910.0],
                KitchenCabinetVariant::Island,
            ),
        ];
        for (catalog_id, dims, expected_variant) in cases {
            let spec = ParametricAsset::from_legacy_catalog_id_exact(catalog_id, dims)
                .unwrap_or_else(|| panic!("expected {catalog_id} to convert"));
            assert_eq!(spec.archetype_id(), "kitchen-cabinet");
            assert_eq!(spec.dimensions_mm(), dims);
            let ParametricKind::KitchenCabinet(ref kc) = spec.kind else {
                panic!("expected KitchenCabinet for {catalog_id}");
            };
            assert_eq!(kc.variant, expected_variant);
            spec.validate().expect("converted spec validates");
        }

        // Wrong / non-catalog slug MUST NOT match!
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "kitchen-upper-cabinet",
            [800.0, 350.0, 700.0]
        )
        .is_none());
        // Static appliances & bathroom vanity stay static!
        for static_id in ["refrigerator", "oven", "washing-machine", "bathroom-vanity"] {
            assert!(
                ParametricAsset::from_legacy_catalog_id_exact(static_id, [650.0, 650.0, 900.0])
                    .is_none(),
                "{static_id} must stay static"
            );
        }

        // Out-of-bounds dimensions MUST return None (no silent clamping!).
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "kitchen-wall-cabinet",
            [800.0, 700.0, 700.0] // depth > 600 max for Upper
        )
        .is_none());
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "pantry-cabinet",
            [600.0, 600.0, 900.0] // height < 1400 min for Tall
        )
        .is_none());
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "sink-cabinet",
            [350.0, 600.0, 900.0] // width < 450 min for SinkBase
        )
        .is_none());
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "kitchen-island",
            [600.0, 800.0, 900.0] // width < 800 min for Island
        )
        .is_none());
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "kitchen-base-cabinet",
            [600.0, 600.0, 1800.0] // height > 1100 max for Base
        )
        .is_none());
    }

    #[test]
    fn countertop_accepts_thickness_mm_alias_and_validates_cutouts_and_outlines() {
        // Deserializes with `thicknessMm` alias and serializes uniformly with `heightMm`.
        let raw = serde_json::json!({
            "revision": 1,
            "archetype": "countertop",
            "widthMm": 2000.0,
            "depthMm": 620.0,
            "thicknessMm": 38.0,
            "edgeProfile": "beveled",
            "cutouts": [{
                "kind": "sink",
                "centerXMm": 0.0,
                "centerYMm": 0.0,
                "widthMm": 760.0,
                "depthMm": 440.0,
                "cornerRadiusMm": 25.0
            }]
        });
        let spec: ParametricAsset = serde_json::from_value(raw).expect("deserialize thicknessMm");
        spec.validate().expect("valid countertop");
        assert_eq!(spec.dimensions_mm(), [2000.0, 620.0, 38.0]);
        let wire = serde_json::to_value(&spec).unwrap();
        assert_eq!(wire["heightMm"], serde_json::json!(38.0));

        // Cutout violating 25 mm rim margin is rejected.
        let too_close = CountertopParams {
            width_mm: 800.0,
            depth_mm: 600.0,
            thickness_mm: 40.0,
            cutouts: vec![CountertopCutout {
                kind: CutoutKind::Sink,
                center_x_mm: 0.0,
                center_y_mm: 0.0,
                width_mm: 780.0, // leaves only 10 mm rim on each side (< 25 mm)
                depth_mm: 400.0,
                corner_radius_mm: 0.0,
            }],
            ..Default::default()
        };
        assert!(too_close.validate().is_err());

        // Overlapping cutouts are rejected.
        let overlapping = CountertopParams {
            width_mm: 1800.0,
            depth_mm: 620.0,
            thickness_mm: 40.0,
            cutouts: vec![
                CountertopCutout {
                    kind: CutoutKind::Sink,
                    center_x_mm: -200.0,
                    center_y_mm: 0.0,
                    width_mm: 500.0,
                    depth_mm: 400.0,
                    corner_radius_mm: 10.0,
                },
                CountertopCutout {
                    kind: CutoutKind::Cooktop,
                    center_x_mm: 200.0,
                    center_y_mm: 0.0,
                    width_mm: 500.0,
                    depth_mm: 400.0,
                    corner_radius_mm: 0.0,
                },
            ],
            ..Default::default()
        };
        assert!(overlapping.validate().is_err());

        // Self-intersecting bowtie outline is rejected.
        let bowtie = CountertopParams {
            width_mm: 1000.0,
            depth_mm: 1000.0,
            thickness_mm: 40.0,
            outline_mm: Some(vec![
                [-500.0, -500.0],
                [500.0, 500.0],
                [500.0, -500.0],
                [-500.0, 500.0],
            ]),
            ..Default::default()
        };
        assert!(bowtie.validate().is_err());
    }

    #[test]
    fn corner_cabinet_emits_non_rectangular_footprints() {
        let l_corner = ParametricAsset::from_archetype("corner-cabinet", Some("l-corner-cabinet"))
            .expect("l-corner");
        assert_eq!(l_corner.footprint_boxes_local_mm().len(), 2);
        assert_eq!(l_corner.footprint_polygon_normalized().unwrap().len(), 6);

        let diag =
            ParametricAsset::from_archetype("corner-cabinet", Some("diagonal-corner-cabinet"))
                .expect("diagonal");
        assert_eq!(diag.footprint_polygon_normalized().unwrap().len(), 5);
    }
}
