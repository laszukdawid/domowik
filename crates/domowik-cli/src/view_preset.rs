//! Height-aware 2D visibility presets, elevation-band filtering, draw-priority
//! ordering, and deterministic collision-free label placement.
//!
//! Shared by both [`crate::svg`] and [`crate::png`] so vector and raster
//! exports make identical visibility, styling, and labeling decisions without
//! mutating document geometry or persisting view-local state.
//!
//! All coordinates and elevations are level-relative plan millimetres (+Y up).
//! Ordering is canonical and deterministic (explicit priority keys with UUID
//! tie-breakers).

use crate::png::resolved_asset_2d_pose_cached;
use domowik_format::layout::{resolve_asset_dimensions, resolve_asset_pose_with_dims};
use domowik_format::{
    AssetAttachment, AssetInstance, AssetRole, BodyRole, Document, ParametricKind, PlanConstruction,
};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

/// Upper bound of the default floor / working elevation band, in mm.
pub const FLOOR_BAND_MAX_MM: f64 = 1200.0;
/// Lower bound at which wall-mounted items are classified as overhead, in mm.
pub const OVERHEAD_ELEVATION_MM: f64 = 1200.0;
/// Lower bound of the ceiling elevation band, in mm.
pub const CEILING_ELEVATION_MM: f64 = 2100.0;

/// Maximum footprint area (mm²) for untagged non-parametric items treated as
/// minor staging clutter (~245 × 245 mm).
pub const MINOR_PROP_MAX_AREA_MM2: f64 = 60_000.0;
/// Maximum footprint area (mm²) for `AssetRole::Decor` floor items treated as
/// minor staging clutter (500 × 500 mm).
pub const DECOR_PROP_MAX_AREA_MM2: f64 = 250_000.0;
/// Maximum footprint area (mm²) for staging-named floor props (~400 × 400 mm).
pub const STAGING_NAME_MAX_AREA_MM2: f64 = 160_000.0;

/// Minimum plan-space footprint area (mm²) before auto-labeling minor / small
/// items (~300 × 300 mm).
pub const MIN_MINOR_LABEL_AREA_MM2: f64 = 90_000.0;
/// Minimum plan-space footprint area (mm²) before auto-labeling main items
/// (200 × 200 mm).
pub const MIN_MAIN_LABEL_AREA_MM2: f64 = 40_000.0;
/// Minimum effective screen-space footprint area (px²) for minor item labels.
pub const MIN_MINOR_LABEL_AREA_PX2: f64 = 900.0;
/// Minimum effective screen-space footprint area (px²) for major item labels.
pub const MIN_MAIN_LABEL_AREA_PX2: f64 = 360.0;
/// Minimum overlap ratio (intersection / smaller area) to suppress a competing
/// countertop label over base cabinets.
pub const COUNTERTOP_OVERLAP_RATIO: f64 = 0.35;
/// Minimum overlap ratio to suppress a base cabinet label buried under a major
/// countertop/inset appliance (e.g. sink or cooktop).
pub const APPLIANCE_CABINET_OVERLAP_RATIO: f64 = 0.45;

/// Height-aware 2D display preset (view-local; never alters document data).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanViewPreset {
    /// Structural walls, openings, rooms, and architectural elements only.
    Architecture,
    /// Floor finishes, main furniture, base cabinetry, and major appliances;
    /// overhead items drawn as dashed outlines; tiny staging props suppressed.
    Furnished,
    /// Cabinetry, countertops, appliances, and fixtures; competing duplicate
    /// cabinet+countertop labels suppressed.
    Kitchen,
    /// Upper cabinets (1200–2100 mm), elevated fixtures, ceiling fixtures and
    /// bulkheads (2100+ mm) emphasized; floor objects dimmed to reference
    /// outlines.
    Overhead,
    /// All objects including small props and staging.
    Detailed,
    /// User-configurable horizontal cut-plane elevation slice
    /// (`min_mm..max_mm`).
    Custom,
}

impl PlanViewPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Architecture => "architecture",
            Self::Furnished => "furnished",
            Self::Kitchen => "kitchen",
            Self::Overhead => "overhead",
            Self::Detailed => "detailed",
            Self::Custom => "custom",
        }
    }

    pub fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "architecture" | "arch" => Some(Self::Architecture),
            "furnished" => Some(Self::Furnished),
            "kitchen" => Some(Self::Kitchen),
            "overhead" | "ceiling" | "rcp" => Some(Self::Overhead),
            "detailed" | "all" => Some(Self::Detailed),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

/// Label placement mode for 2D exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelMode {
    /// Deterministic collision-free placement: reserves room labels & key
    /// dimensions first, filters tiny items, suppresses redundant
    /// countertop/cabinet labels, and rejects colliding candidates.
    Auto,
    /// Draws every eligible label at its primary anchor without collision
    /// rejection or footprint-size suppression.
    All,
    /// Suppresses all text labels (geometry-only export).
    None,
}

impl LabelMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::All => "all",
            Self::None => "none",
        }
    }

    pub fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "all" => Some(Self::All),
            "none" | "off" => Some(Self::None),
            _ => None,
        }
    }
}

/// Level-relative vertical cut-plane band in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElevationRange {
    pub min_mm: f64,
    /// Exclusive upper bound in mm, or `None` for open-ended (`2100+ mm`).
    /// When `max_mm == Some(min_mm)`, acts as an exact horizontal slice plane.
    pub max_mm: Option<f64>,
}

impl ElevationRange {
    /// Default floor band (`0–1200 mm`).
    pub const FLOOR_BAND: Self = Self {
        min_mm: 0.0,
        max_mm: Some(FLOOR_BAND_MAX_MM),
    };
    /// Default wall / upper-cabinet band (`1200–2100 mm`).
    pub const ELEVATED_BAND: Self = Self {
        min_mm: OVERHEAD_ELEVATION_MM,
        max_mm: Some(CEILING_ELEVATION_MM),
    };
    /// Default ceiling band (`2100+ mm`).
    pub const CEILING_BAND: Self = Self {
        min_mm: CEILING_ELEVATION_MM,
        max_mm: None,
    };

    pub fn new(min_mm: f64, max_mm: Option<f64>) -> Result<Self, String> {
        if !min_mm.is_finite() {
            return Err("min elevation must be a finite number in millimetres".into());
        }
        if let Some(max) = max_mm {
            if !max.is_finite() {
                return Err("max elevation must be a finite number in millimetres".into());
            }
            if max < min_mm {
                return Err(format!(
                    "max elevation ({max:.0} mm) must be >= min elevation ({min_mm:.0} mm)"
                ));
            }
        }
        Ok(Self { min_mm, max_mm })
    }

    /// True when an item occupying vertical span `[bottom_mm, top_mm]`
    /// intersects this cut-plane elevation range.
    ///
    /// Uses half-open `[min_mm, max_mm)` semantics for positive-height spans so
    /// adjacent bands (`0–1200`, `1200–2100`, `2100+`) partition cleanly
    /// without double-counting items resting exactly on a boundary.
    pub fn contains_span(self, bottom_mm: f64, top_mm: f64) -> bool {
        if !bottom_mm.is_finite() || !top_mm.is_finite() {
            return false;
        }
        let b = bottom_mm.min(top_mm);
        let t = bottom_mm.max(top_mm);
        if let Some(max) = self.max_mm {
            if (max - self.min_mm).abs() < 1e-9 {
                return b <= self.min_mm && t >= self.min_mm;
            }
            if t > b {
                t > self.min_mm && b < max
            } else {
                b >= self.min_mm && b < max
            }
        } else if t > b {
            t > self.min_mm
        } else {
            b >= self.min_mm
        }
    }
}

/// View-preset and label options shared by SVG and PNG exporters.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExportViewOptions {
    pub preset: Option<PlanViewPreset>,
    pub labels: Option<LabelMode>,
    pub custom_range: Option<ElevationRange>,
}

impl ExportViewOptions {
    /// True when no view preset, label mode, custom range, or review flag was
    /// requested, so exporters preserve legacy output verbatim.
    pub fn is_legacy_plain(&self, review: bool) -> bool {
        !review && self.preset.is_none() && self.labels.is_none() && self.custom_range.is_none()
    }

    /// Resolves the active preset (`None` only in legacy plain mode).
    pub fn effective_preset(&self, review: bool) -> Option<PlanViewPreset> {
        if let Some(p) = self.preset {
            Some(p)
        } else if self.custom_range.is_some() {
            Some(PlanViewPreset::Custom)
        } else if review {
            Some(PlanViewPreset::Furnished)
        } else {
            None
        }
    }

    /// Resolves the active label mode (`None` only in legacy plain mode).
    pub fn effective_labels(&self, review: bool) -> Option<LabelMode> {
        if let Some(m) = self.labels {
            Some(m)
        } else if review || self.preset.is_some() || self.custom_range.is_some() {
            Some(LabelMode::Auto)
        } else {
            None
        }
    }

    /// Effective cut-plane range when [`PlanViewPreset::Custom`] is active.
    pub fn effective_custom_range(&self) -> ElevationRange {
        self.custom_range.unwrap_or(ElevationRange::FLOOR_BAND)
    }

    /// Validates option combinations (e.g. elevation bounds require `custom`).
    pub fn validate(&self) -> Result<(), String> {
        if let Some(range) = self.custom_range {
            ElevationRange::new(range.min_mm, range.max_mm)?;
            if let Some(preset) = self.preset {
                if preset != PlanViewPreset::Custom {
                    return Err(format!(
                        "--min-elevation/--max-elevation cannot be combined with --view {}",
                        preset.as_str()
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Height band derived from attachment, role, and level-relative bottom
/// elevation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ElevationBand {
    /// Floor / working zone (`< 1200 mm`).
    Floor,
    /// Elevated wall-mounted zone (`1200–2100 mm`, e.g. upper cabinets).
    Elevated,
    /// Ceiling zone (`2100+ mm`, ceiling attachment, or ceiling lamp role).
    Ceiling,
}

impl ElevationBand {
    pub fn is_overhead(self) -> bool {
        matches!(self, Self::Elevated | Self::Ceiling)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Floor => "floor",
            Self::Elevated => "elevated",
            Self::Ceiling => "ceiling",
        }
    }
}

/// Semantic category for view filtering, draw ordering, and label priorities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanItemCategory {
    FloorFinish,
    TechnicalFixture,
    Countertop,
    Cabinetry,
    MajorAppliance,
    SmallAppliance,
    MinorProp,
    MainFurniture,
}

/// How an asset or construction body should be drawn in the active preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemVisualStyle {
    Hidden,
    Solid,
    Countertop,
    Appliance,
    DashedOverhead,
    EmphasizedElevated,
    EmphasizedCeiling,
    DimmedReference,
}

impl ItemVisualStyle {
    pub fn is_visible(self) -> bool {
        !matches!(self, Self::Hidden)
    }

    pub fn is_dashed(self) -> bool {
        matches!(self, Self::DashedOverhead)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hidden => "hidden",
            Self::Solid => "solid",
            Self::Countertop => "countertop",
            Self::Appliance => "appliance",
            Self::DashedOverhead => "dashed-overhead",
            Self::EmphasizedElevated => "emphasized-elevated",
            Self::EmphasizedCeiling => "emphasized-ceiling",
            Self::DimmedReference => "dimmed-reference",
        }
    }
}

/// Axis-aligned rectangle in plan millimetres (+Y up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanRect {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl PlanRect {
    pub fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self {
            min_x: min_x.min(max_x),
            min_y: min_y.min(max_y),
            max_x: min_x.max(max_x),
            max_y: min_y.max(max_y),
        }
    }

    pub fn from_center(cx: f64, cy: f64, width: f64, height: f64) -> Self {
        let hw = width.abs() * 0.5;
        let hh = height.abs() * 0.5;
        Self {
            min_x: cx - hw,
            min_y: cy - hh,
            max_x: cx + hw,
            max_y: cy + hh,
        }
    }

    pub fn inflate(self, pad: f64) -> Self {
        Self {
            min_x: self.min_x - pad,
            min_y: self.min_y - pad,
            max_x: self.max_x + pad,
            max_y: self.max_y + pad,
        }
    }

    pub fn width(self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    pub fn height(self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }

    pub fn area(self) -> f64 {
        self.width() * self.height()
    }

    pub fn center(self) -> [f64; 2] {
        [
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
        ]
    }

    /// Strict open-interior intersection test: touching edges do not overlap.
    pub fn intersects(self, other: Self) -> bool {
        self.min_x < other.max_x
            && self.max_x > other.min_x
            && self.min_y < other.max_y
            && self.max_y > other.min_y
    }

    pub fn intersection_area(self, other: Self) -> f64 {
        let dx = (self.max_x.min(other.max_x) - self.min_x.max(other.min_x)).max(0.0);
        let dy = (self.max_y.min(other.max_y) - self.min_y.max(other.min_y)).max(0.0);
        dx * dy
    }

    pub fn contained_in(self, outer: Self) -> bool {
        self.min_x >= outer.min_x
            && self.max_x <= outer.max_x
            && self.min_y >= outer.min_y
            && self.max_y <= outer.max_y
    }

    pub fn is_finite(self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
    }
}

/// Asset instance resolved, classified, styled, and ordered for 2D export.
#[derive(Debug, Clone)]
pub struct ResolvedPlanAsset<'a> {
    pub inst: &'a AssetInstance,
    pub center_mm: [f64; 2],
    pub rotation_deg: f64,
    pub footprint_mm: [f64; 2],
    pub bottom_mm: f64,
    pub top_mm: f64,
    pub aabb: PlanRect,
    pub elevation_band: ElevationBand,
    pub category: PlanItemCategory,
    pub style: ItemVisualStyle,
    pub draw_priority: u8,
    pub label_priority: u8,
    pub suppress_label: bool,
}

impl ResolvedPlanAsset<'_> {
    pub fn footprint_area_mm2(&self) -> f64 {
        self.footprint_mm[0] * self.footprint_mm[1]
    }
}

/// Construction graphic classified for view-preset draw order and style.
#[derive(Debug, Clone)]
pub struct ClassifiedConstruction {
    pub item: PlanConstruction,
    pub elevation_band: ElevationBand,
    pub style: ItemVisualStyle,
    pub is_overhead: bool,
}

/// Classifies the elevation band of an asset from its attachment, role, and
/// level-relative bottom elevation.
pub fn classify_elevation_band(
    attachment: Option<&AssetAttachment>,
    role: Option<AssetRole>,
    bottom_mm: f64,
) -> ElevationBand {
    if matches!(attachment, Some(AssetAttachment::Ceiling { .. }))
        || matches!(role, Some(AssetRole::LampCeiling))
        || bottom_mm >= CEILING_ELEVATION_MM
    {
        ElevationBand::Ceiling
    } else if bottom_mm >= OVERHEAD_ELEVATION_MM {
        ElevationBand::Elevated
    } else {
        ElevationBand::Floor
    }
}

fn contains_any_keyword(haystack_lower: &str, keywords: &[&str]) -> bool {
    keywords
        .iter()
        .any(|kw| contains_word_phrase(haystack_lower, kw))
}

fn contains_word_phrase(haystack_lower: &str, phrase: &str) -> bool {
    let bytes = haystack_lower.as_bytes();
    let needle = phrase.as_bytes();
    if needle.is_empty() || needle.len() > bytes.len() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(phrase) {
        let idx = start + pos;
        let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let after_idx = idx + needle.len();
        let after_ok = after_idx == bytes.len() || !bytes[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

/// Classifies an asset's semantic category deterministically.
pub fn classify_item_category(
    inst: &AssetInstance,
    footprint_mm: [f64; 2],
    height_mm: f64,
    bottom_mm: f64,
) -> PlanItemCategory {
    let area_mm2 = footprint_mm[0] * footprint_mm[1];
    let name_lower = inst
        .display_name
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_parametric = inst.is_parametric();
    let parametric_kind = inst.parametric().map(|p| &p.kind);

    if matches!(inst.attachment, Some(AssetAttachment::FloorSurface { .. }))
        || matches!(inst.role, Some(AssetRole::Rug))
        || matches!(parametric_kind, Some(ParametricKind::Rug(_)))
    {
        return PlanItemCategory::FloorFinish;
    }

    if matches!(
        inst.role,
        Some(
            AssetRole::Switch
                | AssetRole::Receptacle
                | AssetRole::LampCeiling
                | AssetRole::LampWall
                | AssetRole::LampFloor
                | AssetRole::LampTable
                | AssetRole::Radiator
                | AssetRole::Thermostat
        )
    ) || matches!(
        parametric_kind,
        Some(ParametricKind::LightSwitch(_) | ParametricKind::Receptacle(_))
    ) || matches!(inst.attachment, Some(AssetAttachment::Ceiling { .. }))
    {
        return PlanItemCategory::TechnicalFixture;
    }

    const COUNTERTOP_KEYWORDS: &[&str] = &[
        "countertop",
        "counter top",
        "worktop",
        "work top",
        "benchtop",
        "island top",
        "butcher block",
    ];
    if contains_any_keyword(&name_lower, COUNTERTOP_KEYWORDS)
        || ((700.0..=1050.0).contains(&bottom_mm)
            && height_mm <= 120.0
            && area_mm2 >= 200_000.0
            && contains_any_keyword(&name_lower, &["counter", "top", "slab"]))
    {
        return PlanItemCategory::Countertop;
    }

    const MAJOR_APPLIANCE_KEYWORDS: &[&str] = &[
        "fridge",
        "refrigerator",
        "freezer",
        "oven",
        "range",
        "stove",
        "cooktop",
        "hob",
        "dishwasher",
        "washer",
        "washing machine",
        "dryer",
        "microwave",
        "range hood",
        "extractor",
        "hood",
        "vent hood",
        "sink",
        "basin",
        "bathtub",
        "shower",
        "toilet",
        "boiler",
        "water heater",
        "wine cooler",
    ];
    if contains_any_keyword(&name_lower, MAJOR_APPLIANCE_KEYWORDS) {
        return PlanItemCategory::MajorAppliance;
    }

    const CABINETRY_KEYWORDS: &[&str] = &[
        "cabinet",
        "cupboard",
        "pantry",
        "drawer unit",
        "base unit",
        "wall unit",
        "upper unit",
        "tall unit",
        "vanity",
        "kitchen island",
        "island base",
        "hutch",
        "credenza",
    ];
    if contains_any_keyword(&name_lower, CABINETRY_KEYWORDS) {
        return PlanItemCategory::Cabinetry;
    }

    const SMALL_APPLIANCE_KEYWORDS: &[&str] = &[
        "coffee maker",
        "coffee machine",
        "espresso",
        "kettle",
        "toaster",
        "blender",
        "stand mixer",
        "hand mixer",
        "air fryer",
        "food processor",
        "juicer",
        "rice cooker",
        "slow cooker",
    ];
    const STAGING_PROP_KEYWORDS: &[&str] = &[
        "vase",
        "bowl",
        "mug",
        "cup",
        "plate",
        "dish",
        "glass",
        "bottle",
        "jar",
        "spice",
        "candle",
        "book",
        "books",
        "magazine",
        "cutting board",
        "chopping board",
        "utensil",
        "knife",
        "fruit",
        "napkin",
        "soap",
        "towel",
        "ornament",
        "trinket",
        "coaster",
        "tray",
        "prop",
        "decor",
        "decoration",
        "plant pot",
        "potted plant",
        "succulent",
        "flower",
        "figurine",
        "basket",
    ];
    let is_decor_role = matches!(inst.role, Some(AssetRole::Decor));
    let is_parametric_furniture =
        is_parametric && !matches!(parametric_kind, Some(ParametricKind::WallDecor(_)));
    let is_small_appliance_name = contains_any_keyword(&name_lower, SMALL_APPLIANCE_KEYWORDS);

    if !is_parametric_furniture
        && bottom_mm < OVERHEAD_ELEVATION_MM
        && ((is_decor_role && area_mm2 < DECOR_PROP_MAX_AREA_MM2)
            || (!is_parametric && !is_small_appliance_name && area_mm2 <= MINOR_PROP_MAX_AREA_MM2)
            || (area_mm2 < STAGING_NAME_MAX_AREA_MM2
                && contains_any_keyword(&name_lower, STAGING_PROP_KEYWORDS)))
    {
        return PlanItemCategory::MinorProp;
    }

    if is_small_appliance_name {
        return PlanItemCategory::SmallAppliance;
    }

    PlanItemCategory::MainFurniture
}

/// Resolves visual style, draw priority, and label priority for one classified
/// asset under `preset` (and `custom_range` when `preset == Custom`).
pub fn resolve_asset_presentation(
    preset: PlanViewPreset,
    custom_range: ElevationRange,
    band: ElevationBand,
    category: PlanItemCategory,
    bottom_mm: f64,
    top_mm: f64,
) -> (ItemVisualStyle, u8, u8) {
    match preset {
        PlanViewPreset::Architecture => (ItemVisualStyle::Hidden, 0, 255),
        PlanViewPreset::Furnished => {
            if category == PlanItemCategory::MinorProp {
                return (ItemVisualStyle::Hidden, 0, 255);
            }
            if band.is_overhead() {
                let draw_p = if band == ElevationBand::Ceiling {
                    80
                } else {
                    70
                };
                return (ItemVisualStyle::DashedOverhead, draw_p, 50);
            }
            match category {
                PlanItemCategory::FloorFinish => (ItemVisualStyle::Solid, 10, 40),
                PlanItemCategory::Cabinetry | PlanItemCategory::MainFurniture => {
                    (ItemVisualStyle::Solid, 30, 20)
                }
                PlanItemCategory::Countertop => (ItemVisualStyle::Countertop, 40, 30),
                PlanItemCategory::MajorAppliance => (ItemVisualStyle::Appliance, 50, 10),
                PlanItemCategory::SmallAppliance => (ItemVisualStyle::Appliance, 60, 45),
                PlanItemCategory::TechnicalFixture => (ItemVisualStyle::Appliance, 60, 60),
                PlanItemCategory::MinorProp => (ItemVisualStyle::Hidden, 0, 255),
            }
        }
        PlanViewPreset::Kitchen => match category {
            PlanItemCategory::Cabinetry => {
                if band.is_overhead() {
                    (ItemVisualStyle::DashedOverhead, 70, 50)
                } else {
                    (ItemVisualStyle::Solid, 30, 20)
                }
            }
            PlanItemCategory::Countertop => (ItemVisualStyle::Countertop, 40, 30),
            PlanItemCategory::MajorAppliance => {
                if band.is_overhead() {
                    (ItemVisualStyle::DashedOverhead, 70, 45)
                } else {
                    (ItemVisualStyle::Appliance, 50, 10)
                }
            }
            PlanItemCategory::SmallAppliance => (ItemVisualStyle::Appliance, 60, 45),
            PlanItemCategory::TechnicalFixture => {
                if band.is_overhead() {
                    let draw_p = if band == ElevationBand::Ceiling {
                        80
                    } else {
                        70
                    };
                    (ItemVisualStyle::DashedOverhead, draw_p, 55)
                } else {
                    (ItemVisualStyle::Appliance, 60, 60)
                }
            }
            PlanItemCategory::FloorFinish
            | PlanItemCategory::MinorProp
            | PlanItemCategory::MainFurniture => (ItemVisualStyle::Hidden, 0, 255),
        },
        PlanViewPreset::Overhead => {
            if band == ElevationBand::Ceiling {
                return (ItemVisualStyle::EmphasizedCeiling, 80, 10);
            }
            if band == ElevationBand::Elevated {
                return (ItemVisualStyle::EmphasizedElevated, 70, 20);
            }
            // Floor-band objects serve as dimmed reference context (unlabeled).
            match category {
                PlanItemCategory::MinorProp
                | PlanItemCategory::SmallAppliance
                | PlanItemCategory::FloorFinish => (ItemVisualStyle::Hidden, 0, 255),
                _ => (ItemVisualStyle::DimmedReference, 20, 255),
            }
        }
        PlanViewPreset::Detailed => {
            if band.is_overhead() {
                let draw_p = if band == ElevationBand::Ceiling {
                    80
                } else {
                    70
                };
                return (ItemVisualStyle::DashedOverhead, draw_p, 50);
            }
            match category {
                PlanItemCategory::FloorFinish => (ItemVisualStyle::Solid, 10, 40),
                PlanItemCategory::Cabinetry | PlanItemCategory::MainFurniture => {
                    (ItemVisualStyle::Solid, 30, 20)
                }
                PlanItemCategory::Countertop => (ItemVisualStyle::Countertop, 40, 30),
                PlanItemCategory::MajorAppliance => (ItemVisualStyle::Appliance, 50, 10),
                PlanItemCategory::SmallAppliance => (ItemVisualStyle::Appliance, 60, 45),
                PlanItemCategory::TechnicalFixture => (ItemVisualStyle::Appliance, 60, 60),
                PlanItemCategory::MinorProp => (ItemVisualStyle::Solid, 65, 70),
            }
        }
        PlanViewPreset::Custom => {
            if !custom_range.contains_span(bottom_mm, top_mm) {
                return (ItemVisualStyle::Hidden, 0, 255);
            }
            if band == ElevationBand::Ceiling {
                let style = if custom_range.min_mm >= OVERHEAD_ELEVATION_MM {
                    ItemVisualStyle::EmphasizedCeiling
                } else {
                    ItemVisualStyle::DashedOverhead
                };
                return (style, 80, 20);
            }
            if band == ElevationBand::Elevated {
                let style = if custom_range.min_mm >= OVERHEAD_ELEVATION_MM {
                    ItemVisualStyle::EmphasizedElevated
                } else {
                    ItemVisualStyle::DashedOverhead
                };
                return (style, 70, 25);
            }
            match category {
                PlanItemCategory::FloorFinish => (ItemVisualStyle::Solid, 10, 40),
                PlanItemCategory::Cabinetry | PlanItemCategory::MainFurniture => {
                    (ItemVisualStyle::Solid, 30, 20)
                }
                PlanItemCategory::Countertop => (ItemVisualStyle::Countertop, 40, 30),
                PlanItemCategory::MajorAppliance => (ItemVisualStyle::Appliance, 50, 10),
                PlanItemCategory::SmallAppliance => (ItemVisualStyle::Appliance, 60, 45),
                PlanItemCategory::TechnicalFixture => (ItemVisualStyle::Appliance, 60, 60),
                PlanItemCategory::MinorProp => (ItemVisualStyle::Solid, 65, 70),
            }
        }
    }
}

/// Resolves, classifies, filters, deduplicates competing labels, and sorts all
/// visible asset instances on `level_id` in deterministic draw order.
pub fn prepare_level_assets<'a>(
    doc: &'a Document,
    level_id: Uuid,
    assets: &BTreeMap<String, Vec<u8>>,
    dim_cache: &mut HashMap<String, Option<[f64; 3]>>,
    preset: PlanViewPreset,
    custom_range: ElevationRange,
) -> Vec<ResolvedPlanAsset<'a>> {
    let mut resolved = Vec::new();
    for inst in doc.asset_instances_on_level(level_id) {
        let (center_mm, rotation_deg, footprint_mm, height_mm) =
            resolved_asset_2d_pose_cached(doc, inst, assets, dim_cache);
        if !center_mm[0].is_finite()
            || !center_mm[1].is_finite()
            || !rotation_deg.is_finite()
            || !footprint_mm[0].is_finite()
            || !footprint_mm[1].is_finite()
            || footprint_mm[0] <= 0.0
            || footprint_mm[1] <= 0.0
        {
            continue;
        }
        // Derive level-relative bottom elevation authoritatively from the
        // layout pose resolver (covers Floor, FloorSurface, Wall, Ceiling, and
        // legacy editorElevationMm).
        let decoded = inst
            .model_digest()
            .and_then(|d| dim_cache.get(d).copied().flatten());
        let dims = resolve_asset_dimensions(inst, decoded, [1000.0, 1000.0], Some(1000.0));
        let pose = resolve_asset_pose_with_dims(doc, inst, dims);
        let bottom_mm = pose.elevation_mm;
        let top_mm = bottom_mm + height_mm.max(0.0);

        let elevation_band =
            classify_elevation_band(inst.attachment.as_ref(), inst.role, bottom_mm);
        let category = classify_item_category(inst, footprint_mm, height_mm, bottom_mm);
        let (style, draw_priority, label_priority) = resolve_asset_presentation(
            preset,
            custom_range,
            elevation_band,
            category,
            bottom_mm,
            top_mm,
        );
        if !style.is_visible() {
            continue;
        }

        let aabb = rotated_rect_aabb(center_mm, footprint_mm[0], footprint_mm[1], rotation_deg);
        resolved.push(ResolvedPlanAsset {
            inst,
            center_mm,
            rotation_deg,
            footprint_mm,
            bottom_mm,
            top_mm,
            aabb,
            elevation_band,
            category,
            style,
            draw_priority,
            label_priority,
            suppress_label: matches!(style, ItemVisualStyle::DimmedReference),
        });
    }

    // Suppress competing/redundant countertop & buried-base-cabinet labels.
    let n = resolved.len();
    for i in 0..n {
        if resolved[i].suppress_label {
            continue;
        }
        match resolved[i].category {
            PlanItemCategory::Countertop => {
                // Suppress redundant countertop label when it spans over one or
                // more visible floor-level base cabinets.
                let overlaps_base_cabinet = (0..n).any(|j| {
                    j != i
                        && resolved[j].category == PlanItemCategory::Cabinetry
                        && resolved[j].elevation_band == ElevationBand::Floor
                        && overlap_ratio(resolved[i].aabb, resolved[j].aabb)
                            >= COUNTERTOP_OVERLAP_RATIO
                });
                if overlaps_base_cabinet {
                    resolved[i].suppress_label = true;
                }
            }
            PlanItemCategory::Cabinetry if resolved[i].elevation_band == ElevationBand::Floor => {
                // Suppress a buried base-cabinet label when a major appliance
                // (e.g. sink or cooktop) sits directly over it.
                let buried_under_appliance = (0..n).any(|j| {
                    j != i
                        && resolved[j].category == PlanItemCategory::MajorAppliance
                        && resolved[j].elevation_band == ElevationBand::Floor
                        && overlap_ratio(resolved[i].aabb, resolved[j].aabb)
                            >= APPLIANCE_CABINET_OVERLAP_RATIO
                });
                if buried_under_appliance {
                    resolved[i].suppress_label = true;
                }
            }
            _ => {}
        }
    }

    // Deterministic draw order: priority ascending, elevation ascending, larger
    // footprint first, UUID ascending tie-break.
    resolved.sort_by(|a, b| {
        a.draw_priority
            .cmp(&b.draw_priority)
            .then_with(|| quantize_mm(a.bottom_mm).cmp(&quantize_mm(b.bottom_mm)))
            .then_with(|| {
                quantize_mm(b.footprint_area_mm2()).cmp(&quantize_mm(a.footprint_area_mm2()))
            })
            .then_with(|| a.inst.id.cmp(&b.inst.id))
    });

    resolved
}

/// Classifies derived architectural construction items (bodies and stairs)
/// under `preset` and `custom_range`.
pub fn classify_construction(
    doc: &Document,
    items: Vec<PlanConstruction>,
    preset: PlanViewPreset,
    custom_range: ElevationRange,
) -> Vec<ClassifiedConstruction> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if item.kind != "body" {
            // Stairs remain visible structural elements across all presets.
            out.push(ClassifiedConstruction {
                item,
                elevation_band: ElevationBand::Floor,
                style: if preset == PlanViewPreset::Overhead {
                    ItemVisualStyle::DimmedReference
                } else {
                    ItemVisualStyle::Solid
                },
                is_overhead: false,
            });
            continue;
        }

        let (bottom_mm, top_mm, is_beam) = doc
            .construction_body(item.id)
            .map(|b| {
                let min_b = b.bottom_offsets_mm[0].min(b.bottom_offsets_mm[1]);
                let max_b = b.bottom_offsets_mm[0].max(b.bottom_offsets_mm[1]);
                (min_b, max_b + b.thickness_mm, b.role == BodyRole::Beam)
            })
            .unwrap_or((0.0, 200.0, false));

        let band = if bottom_mm >= CEILING_ELEVATION_MM
            || (is_beam && top_mm >= CEILING_ELEVATION_MM && bottom_mm >= OVERHEAD_ELEVATION_MM)
        {
            ElevationBand::Ceiling
        } else if bottom_mm >= OVERHEAD_ELEVATION_MM || (is_beam && bottom_mm >= 1000.0) {
            ElevationBand::Elevated
        } else {
            ElevationBand::Floor
        };
        let is_overhead = band.is_overhead();

        let style = match preset {
            PlanViewPreset::Custom => {
                if !custom_range.contains_span(bottom_mm, top_mm) {
                    ItemVisualStyle::Hidden
                } else if band == ElevationBand::Ceiling {
                    if custom_range.min_mm >= OVERHEAD_ELEVATION_MM {
                        ItemVisualStyle::EmphasizedCeiling
                    } else {
                        ItemVisualStyle::DashedOverhead
                    }
                } else if band == ElevationBand::Elevated {
                    if custom_range.min_mm >= OVERHEAD_ELEVATION_MM {
                        ItemVisualStyle::EmphasizedElevated
                    } else {
                        ItemVisualStyle::DashedOverhead
                    }
                } else {
                    ItemVisualStyle::Solid
                }
            }
            PlanViewPreset::Overhead => match band {
                ElevationBand::Ceiling => ItemVisualStyle::EmphasizedCeiling,
                ElevationBand::Elevated => ItemVisualStyle::EmphasizedElevated,
                ElevationBand::Floor => ItemVisualStyle::DimmedReference,
            },
            PlanViewPreset::Architecture
            | PlanViewPreset::Furnished
            | PlanViewPreset::Kitchen
            | PlanViewPreset::Detailed => {
                if is_overhead {
                    ItemVisualStyle::DashedOverhead
                } else {
                    ItemVisualStyle::Solid
                }
            }
        };

        if style.is_visible() {
            out.push(ClassifiedConstruction {
                item,
                elevation_band: band,
                style,
                is_overhead,
            });
        }
    }
    out
}

/// Computes the plan-space AABB of a rotated rectangle.
pub fn rotated_rect_aabb(center: [f64; 2], width: f64, depth: f64, rot_deg: f64) -> PlanRect {
    let (sin, cos) = rot_deg.rem_euclid(360.0).to_radians().sin_cos();
    let hw = width * 0.5;
    let hd = depth * 0.5;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for [lx, ly] in [[-hw, -hd], [hw, -hd], [hw, hd], [-hw, hd]] {
        let wx = center[0] + lx * cos - ly * sin;
        let wy = center[1] + lx * sin + ly * cos;
        min_x = min_x.min(wx);
        min_y = min_y.min(wy);
        max_x = max_x.max(wx);
        max_y = max_y.max(wy);
    }
    PlanRect {
        min_x,
        min_y,
        max_x,
        max_y,
    }
}

pub fn overlap_ratio(a: PlanRect, b: PlanRect) -> f64 {
    let denom = a.area().min(b.area());
    if denom <= 1e-6 {
        return 0.0;
    }
    a.intersection_area(b) / denom
}

fn quantize_mm(v: f64) -> i64 {
    if !v.is_finite() {
        return 0;
    }
    (v * 10.0).round() as i64
}

/// Semantic kind of a placed 2D label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelKind {
    Room,
    Stair,
    Wall,
    Opening,
    Asset,
    ScaleBar,
}

impl LabelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Room => "room",
            Self::Stair => "stair",
            Self::Wall => "wall",
            Self::Opening => "opening",
            Self::Asset => "asset",
            Self::ScaleBar => "scale",
        }
    }
}

/// One accepted label and its plan-space bounding box.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedLabelBox {
    pub kind: LabelKind,
    pub entity_id: Option<Uuid>,
    pub text: String,
    pub bounds_mm: PlanRect,
}

/// Deterministic collision-free label placer operating in plan millimetres.
///
/// Higher-priority labels (rooms, stair directions, key dimensions) reserve
/// their boxes first. Subsequent item labels try candidate anchors around/inside
/// their footprint; any candidate intersecting an existing box (with `pad_mm`
/// separation) is rejected instead of drawing overlapping text.
#[derive(Debug, Clone)]
pub struct LabelPlacer {
    placed: Vec<PlacedLabelBox>,
    bounds: Option<PlanRect>,
    pad_mm: f64,
}

impl LabelPlacer {
    pub fn new(bounds: Option<PlanRect>, pad_mm: f64) -> Self {
        Self {
            placed: Vec::new(),
            bounds,
            pad_mm: pad_mm.max(0.0),
        }
    }

    /// Reserves a mandatory high-priority label (such as a room label anchored
    /// by R5.3.3) so subsequent item/review labels cannot overlap it.
    pub fn reserve(&mut self, item: PlacedLabelBox) {
        if item.bounds_mm.is_finite() {
            self.placed.push(item);
        }
    }

    /// Returns `true` if `rect` collides with any already-placed label box
    /// (including `pad_mm` clearance).
    pub fn collides(&self, rect: PlanRect) -> bool {
        let padded = rect.inflate(self.pad_mm);
        self.placed
            .iter()
            .any(|existing| padded.intersects(existing.bounds_mm))
    }

    /// Tries candidate center anchors in order and commits the first non-
    /// colliding box within canvas bounds.
    ///
    /// When `force` is `true` (`LabelMode::All`), accepts the first finite
    /// candidate without collision rejection.
    #[allow(clippy::too_many_arguments)]
    pub fn try_place(
        &mut self,
        kind: LabelKind,
        entity_id: Option<Uuid>,
        text: String,
        label_w: f64,
        label_h: f64,
        candidates: &[[f64; 2]],
        force: bool,
    ) -> Option<PlacedLabelBox> {
        if !label_w.is_finite() || !label_h.is_finite() || label_w <= 0.0 || label_h <= 0.0 {
            return None;
        }
        for &[cx, cy] in candidates {
            if !cx.is_finite() || !cy.is_finite() {
                continue;
            }
            let rect = PlanRect::from_center(cx, cy, label_w, label_h);
            if !rect.is_finite() {
                continue;
            }
            if !force {
                if let Some(bounds) = self.bounds {
                    if !rect.contained_in(bounds) {
                        continue;
                    }
                }
                if self.collides(rect) {
                    continue;
                }
            }
            let entry = PlacedLabelBox {
                kind,
                entity_id,
                text,
                bounds_mm: rect,
            };
            self.placed.push(entry.clone());
            return Some(entry);
        }
        None
    }

    pub fn placed(&self) -> &[PlacedLabelBox] {
        &self.placed
    }

    pub fn into_placed(self) -> Vec<PlacedLabelBox> {
        self.placed
    }

    /// Returns `true` if any two boxes in `boxes` strictly intersect.
    pub fn has_any_overlap(boxes: &[PlacedLabelBox]) -> bool {
        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                if boxes[i].bounds_mm.intersects(boxes[j].bounds_mm) {
                    return true;
                }
            }
        }
        false
    }
}

/// Generates deterministic candidate label centers (plan mm, +Y up) around and
/// inside an item's bounding box.
pub fn candidate_anchors_for_aabb(
    aabb: PlanRect,
    label_w: f64,
    label_h: f64,
    gap_mm: f64,
) -> [[f64; 2]; 9] {
    let [cx, cy] = aabb.center();
    let hw = label_w * 0.5;
    let hh = label_h * 0.5;
    let inset_y = (aabb.height() * 0.25).min(hh * 0.9);
    [
        // 0. Footprint center (primary)
        [cx, cy],
        // 1. Above footprint (+Y)
        [cx, aabb.max_y + gap_mm + hh],
        // 2. Below footprint (-Y)
        [cx, aabb.min_y - gap_mm - hh],
        // 3. Right of footprint (+X)
        [aabb.max_x + gap_mm + hw, cy],
        // 4. Left of footprint (-X)
        [aabb.min_x - gap_mm - hw, cy],
        // 5. Upper inside
        [cx, cy + inset_y],
        // 6. Lower inside
        [cx, cy - inset_y],
        // 7. Upper-right outside
        [aabb.max_x + gap_mm + hw, aabb.max_y - hh],
        // 8. Lower-left outside
        [aabb.min_x - gap_mm - hw, aabb.min_y + hh],
    ]
}

/// Returns `true` when `asset` passes plan-space and effective screen-space
/// minimum-footprint checks for `LabelMode::Auto`.
pub fn passes_auto_label_threshold(
    asset: &ResolvedPlanAsset<'_>,
    eff_scale_px_per_mm: f64,
) -> bool {
    if asset.suppress_label || asset.label_priority == u8::MAX {
        return false;
    }
    // Small wall-mounted switches/outlets/thermostats read via icons, not text
    // soup, in auto mode.
    if matches!(
        asset.inst.role,
        Some(AssetRole::Switch | AssetRole::Receptacle | AssetRole::Thermostat)
    ) {
        return false;
    }
    let area_mm2 = asset.footprint_area_mm2();
    let max_side_mm = asset.footprint_mm[0].max(asset.footprint_mm[1]);
    let screen_area_px2 = area_mm2 * eff_scale_px_per_mm * eff_scale_px_per_mm;
    let screen_max_px = max_side_mm * eff_scale_px_per_mm;

    match asset.category {
        PlanItemCategory::MinorProp | PlanItemCategory::SmallAppliance => {
            area_mm2 >= MIN_MINOR_LABEL_AREA_MM2
                && max_side_mm >= 250.0
                && screen_area_px2 >= MIN_MINOR_LABEL_AREA_PX2
                && screen_max_px >= 24.0
        }
        _ => {
            area_mm2 >= MIN_MAIN_LABEL_AREA_MM2
                && max_side_mm >= 180.0
                && screen_area_px2 >= MIN_MAIN_LABEL_AREA_PX2
                && screen_max_px >= 18.0
        }
    }
}

/// Compact human-readable item label (ellipsised with U+2026 so long asset
/// names stay bounded in dense floor plans).
pub fn compact_asset_label(inst: &AssetInstance, include_short_id: bool) -> Option<String> {
    let raw = inst.display_name.as_deref().map(str::trim).unwrap_or("");
    let base = if raw.is_empty() {
        if include_short_id {
            return Some(crate::refs::short_id(inst.id));
        }
        return None;
    } else {
        truncate_chars(raw, 22)
    };
    if include_short_id {
        Some(format!("{base} {}", crate::refs::short_id(inst.id)))
    } else {
        Some(base)
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Computes the union bounding box of a set of closed glyph contours.
pub fn contours_bounds(contours: &[Vec<[f64; 2]>]) -> Option<PlanRect> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for ring in contours {
        for &[x, y] in ring {
            if x.is_finite() && y.is_finite() {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x <= max_x && min_y <= max_y {
        Some(PlanRect {
            min_x,
            min_y,
            max_x,
            max_y,
        })
    } else {
        None
    }
}

/// Deterministic label order for visible assets (higher-priority items first,
/// larger footprint first, UUID ascending tie-break).
pub fn label_order_indices(assets: &[ResolvedPlanAsset<'_>]) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..assets.len()).collect();
    indices.sort_by(|&a, &b| {
        assets[a]
            .label_priority
            .cmp(&assets[b].label_priority)
            .then_with(|| {
                quantize_mm(assets[b].footprint_area_mm2())
                    .cmp(&quantize_mm(assets[a].footprint_area_mm2()))
            })
            .then_with(|| assets[a].inst.id.cmp(&assets[b].inst.id))
    });
    indices
}

/// One clipped floor finish polygon ready for shared 2D SVG and PNG export.
#[derive(Debug, Clone)]
pub struct FloorPaintPolygon {
    pub polygon: domowik_geometry::polygon::Polygon,
    pub rgb: (u8, u8, u8),
    pub zone_id: Option<Uuid>,
}

fn blend_floor_rgb_with_white([r, g, b]: [u8; 3], factor: f64) -> (u8, u8, u8) {
    let blend = |c: u8| -> u8 { ((255.0 * (1.0 - factor) + f64::from(c) * factor).round()) as u8 };
    (blend(r), blend(g), blend(b))
}

/// Resolves all room floor polygons on `level_id` for the shared 2D paint
/// model, clipping `floorFinishZones` cleanly against room boundaries and
/// `OpeningHost::LevelFloor` openings via
/// [`domowik_format::finishes::partition_room_floor_finishes`].
pub fn prepare_level_floor_paints(
    doc: &Document,
    level_id: Uuid,
    projection: &domowik_geometry::rooms::LevelRooms,
    paint_base_finish: bool,
    paint_zones: bool,
) -> Vec<FloorPaintPolygon> {
    use domowik_format::finishes::{
        partition_room_floor_finishes, room_floor_finish_zones, FinishPolygon,
    };
    use domowik_format::{FloorFinish, Point};
    use domowik_geometry::polygon::Polygon;

    let floor_openings: Vec<FinishPolygon> = doc
        .hosted_openings
        .iter()
        .filter(|o| {
            o.host == domowik_format::OpeningHost::LevelFloor(level_id) && o.footprint.valid()
        })
        .map(|o| FinishPolygon::new(o.footprint.corners().to_vec()))
        .collect();

    let mut out = Vec::with_capacity(projection.faces.len());
    for (idx, face) in projection.faces.iter().enumerate() {
        let record = projection
            .effective_record(idx)
            .and_then(|id| doc.room_record(id));
        let zones = if paint_zones {
            record
                .and_then(|r| room_floor_finish_zones(r).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let base_rgb = if paint_base_finish || !zones.is_empty() {
            record
                .and_then(|r| r.floor_style_ref.as_deref())
                .and_then(FloorFinish::resolve)
                .map(|finish| blend_floor_rgb_with_white(finish.color.0, 0.25))
                .unwrap_or((0xff, 0xff, 0xff))
        } else {
            (0xff, 0xff, 0xff)
        };
        if zones.is_empty() {
            for poly in domowik_geometry::architecture::cut_surfaces(
                doc,
                domowik_format::OpeningHost::LevelFloor(level_id),
                std::slice::from_ref(face),
            ) {
                out.push(FloorPaintPolygon {
                    polygon: poly,
                    rgb: base_rgb,
                    zone_id: None,
                });
            }
            continue;
        }
        let room_fp = FinishPolygon {
            outer: face.outer.iter().map(|p| [p.x, p.y]).collect(),
            holes: face
                .holes
                .iter()
                .map(|h| h.iter().map(|p| [p.x, p.y]).collect())
                .collect(),
        };
        let partitions = partition_room_floor_finishes(&room_fp, &floor_openings, &zones);
        for part in partitions {
            let rgb = match &part.finish {
                Some(spec) => spec
                    .base_rgb()
                    .map(|c| blend_floor_rgb_with_white(c.0, 0.25))
                    .unwrap_or(base_rgb),
                None => base_rgb,
            };
            for fp in part.polygons {
                let poly = Polygon {
                    outer: fp.outer.into_iter().map(Point::from).collect(),
                    holes: fp
                        .holes
                        .into_iter()
                        .map(|h| h.into_iter().map(Point::from).collect())
                        .collect(),
                };
                out.push(FloorPaintPolygon {
                    polygon: poly,
                    rgb,
                    zone_id: part.zone_id,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_format::{AssetSource, InstanceTransform, Point, Side, Wall};

    #[allow(clippy::too_many_arguments)]
    fn make_asset(
        level_id: Uuid,
        name: &str,
        pos: [f64; 2],
        fp: [f64; 2],
        height: f64,
        elev: f64,
        role: Option<AssetRole>,
        attachment: Option<AssetAttachment>,
    ) -> AssetInstance {
        let mut unknown = serde_json::Map::new();
        unknown.insert("editorFootprintMm".into(), serde_json::json!(fp));
        unknown.insert("editorHeightMm".into(), serde_json::json!(height));
        if attachment.is_none() && elev != 0.0 {
            unknown.insert("editorElevationMm".into(), serde_json::json!(elev));
        }
        AssetInstance {
            id: Uuid::now_v7(),
            level_id,
            source: AssetSource::Placeholder,
            transform: InstanceTransform {
                translation_mm: pos,
                scale_uniform: 1.0,
                rotation_deg: 0.0,
                unknown: Default::default(),
            },
            display_name: Some(name.into()),
            attachment,
            role,
            unknown,
        }
    }

    #[test]
    fn elevation_bands_partition_cleanly_at_1200_and_2100() {
        let floor = ElevationRange::FLOOR_BAND;
        let elev = ElevationRange::ELEVATED_BAND;
        let ceil = ElevationRange::CEILING_BAND;

        // Floor base cabinet [0, 860]
        assert!(floor.contains_span(0.0, 860.0));
        assert!(!elev.contains_span(0.0, 860.0));
        assert!(!ceil.contains_span(0.0, 860.0));

        // Exactly ending at 1200 belongs to floor, not elevated
        assert!(floor.contains_span(0.0, 1200.0));
        assert!(!elev.contains_span(0.0, 1200.0));

        // Wall cabinet starting at 1200 belongs to elevated, not floor
        assert!(!floor.contains_span(1200.0, 1900.0));
        assert!(elev.contains_span(1200.0, 1900.0));
        assert!(!ceil.contains_span(1200.0, 1900.0));

        // Ceiling fixture [2250, 2500]
        assert!(!floor.contains_span(2250.0, 2500.0));
        assert!(!elev.contains_span(2250.0, 2500.0));
        assert!(ceil.contains_span(2250.0, 2500.0));

        // Exact horizontal slice plane min == max
        let plane = ElevationRange::new(1500.0, Some(1500.0)).unwrap();
        assert!(!plane.contains_span(0.0, 860.0));
        assert!(plane.contains_span(1400.0, 2100.0));
    }

    #[test]
    fn kitchen_stack_classifies_draw_order_and_suppresses_countertop_label() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 3000.0),
            Point::new(4000.0, 3000.0),
            200.0,
            2600.0,
        );
        let wall_id = wall.id;
        doc.walls.push(wall);

        let rug = make_asset(
            level_id,
            "Runner Rug",
            [1500.0, 1500.0],
            [1800.0, 700.0],
            8.0,
            0.0,
            Some(AssetRole::Rug),
            Some(AssetAttachment::FloorSurface { thickness_mm: 8.0 }),
        );
        let base_cab = make_asset(
            level_id,
            "Base Cabinet",
            [1000.0, 2600.0],
            [600.0, 600.0],
            860.0,
            0.0,
            Some(AssetRole::Furniture),
            None,
        );
        let countertop = make_asset(
            level_id,
            "Oak Countertop",
            [1000.0, 2600.0],
            [1200.0, 620.0],
            40.0,
            860.0,
            Some(AssetRole::Furniture),
            None,
        );
        let upper_cab = make_asset(
            level_id,
            "Upper Cabinet",
            [1000.0, 2725.0],
            [600.0, 350.0],
            720.0,
            1450.0,
            Some(AssetRole::Furniture),
            Some(AssetAttachment::Wall {
                host_wall_id: wall_id,
                side: Side::Right,
                u: 0.25,
                elevation_mm: 1450.0,
                inset_mm: 0.0,
            }),
        );
        let ceiling_lamp = make_asset(
            level_id,
            "Ceiling Pendant",
            [2000.0, 1500.0],
            [350.0, 350.0],
            250.0,
            0.0,
            Some(AssetRole::LampCeiling),
            Some(AssetAttachment::Ceiling {
                drop_mm: 150.0,
                ceiling_height_mm: None,
            }),
        );
        let tiny_mug = make_asset(
            level_id,
            "Coffee Mug",
            [1000.0, 2600.0],
            [100.0, 100.0],
            110.0,
            900.0,
            Some(AssetRole::Decor),
            None,
        );

        let rug_id = rug.id;
        let base_id = base_cab.id;
        let counter_id = countertop.id;
        let upper_id = upper_cab.id;
        let lamp_id = ceiling_lamp.id;
        let mug_id = tiny_mug.id;
        doc.asset_instances
            .extend([tiny_mug, ceiling_lamp, upper_cab, countertop, base_cab, rug]);

        let mut cache = HashMap::new();
        let prepared = prepare_level_assets(
            &doc,
            level_id,
            &BTreeMap::new(),
            &mut cache,
            PlanViewPreset::Furnished,
            ElevationRange::FLOOR_BAND,
        );
        let ids: Vec<Uuid> = prepared.iter().map(|a| a.inst.id).collect();
        // Tiny prop suppressed in furnished view.
        assert!(!ids.contains(&mug_id));
        // Exact priority order: rug -> base cabinet -> countertop -> upper cab -> ceiling lamp.
        assert_eq!(ids, vec![rug_id, base_id, counter_id, upper_id, lamp_id]);
        assert!(
            prepared
                .iter()
                .find(|a| a.inst.id == counter_id)
                .unwrap()
                .suppress_label
        );
        assert!(
            !prepared
                .iter()
                .find(|a| a.inst.id == base_id)
                .unwrap()
                .suppress_label
        );
        assert!(prepared
            .iter()
            .find(|a| a.inst.id == upper_id)
            .unwrap()
            .style
            .is_dashed());
        assert!(prepared
            .iter()
            .find(|a| a.inst.id == lamp_id)
            .unwrap()
            .style
            .is_dashed());
    }

    #[test]
    fn label_placer_rejects_overlapping_boxes_deterministically() {
        let mut placer = LabelPlacer::new(Some(PlanRect::new(0.0, 0.0, 2000.0, 2000.0)), 10.0);
        placer.reserve(PlacedLabelBox {
            kind: LabelKind::Room,
            entity_id: None,
            text: "Kitchen".into(),
            bounds_mm: PlanRect::from_center(1000.0, 1000.0, 400.0, 200.0),
        });
        // Primary candidate collides with room label; second candidate (above) succeeds.
        let candidates = candidate_anchors_for_aabb(
            PlanRect::from_center(1000.0, 1000.0, 300.0, 300.0),
            200.0,
            80.0,
            20.0,
        );
        let placed = placer
            .try_place(
                LabelKind::Asset,
                None,
                "Island".into(),
                200.0,
                80.0,
                &candidates,
                false,
            )
            .expect("should shift to free candidate");
        assert!(placed.bounds_mm.center()[1] > 1100.0);
        assert!(!LabelPlacer::has_any_overlap(placer.placed()));

        // A box whose only candidate overlaps the room label is rejected.
        let rejected = placer.try_place(
            LabelKind::Asset,
            None,
            "Clutter".into(),
            200.0,
            80.0,
            &[[1000.0, 1000.0]],
            false,
        );
        assert!(rejected.is_none());
        assert!(!LabelPlacer::has_any_overlap(placer.placed()));
    }
}
