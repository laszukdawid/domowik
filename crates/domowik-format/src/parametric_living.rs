//! Additional parametric furniture archetypes (Phase 3):
//! Tables, Desks, Beds, Sofas & Sectionals, Seating (Chairs, Benches, Stools,
//! Ottomans), and Decor & Textiles (Rugs, Curtains, Wall Decor).

use crate::parametric::{check_range, AutoCount, BaseStyle, DetailLevel};
use serde::{Deserialize, Serialize};

/// One axis-aligned local plan-space box composing an item's 2D footprint
/// (in millimetres relative to the item center, `+X` right, `+Y` front).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalBoxMm {
    pub center_mm: [f64; 2],
    pub width_mm: f64,
    pub depth_mm: f64,
}

/// Plan-view or silhouette footprint shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FootprintShape {
    #[default]
    Rectangular,
    Round,
}

impl FootprintShape {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rectangular => "rectangular",
            Self::Round => "round",
        }
    }
}

/// Left/right handedness for L-shaped furniture (viewer facing the front of the
/// piece; matches `catalog/generate.py` convention where `Left` extends at `-X`
/// and `Right` extends at `+X`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Handing {
    #[default]
    Left,
    Right,
}

impl Handing {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// Leg/base geometry style for tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TableLegStyle {
    #[default]
    Tapered,
    Straight,
    Pedestal,
    Trestle,
}

impl TableLegStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tapered => "tapered",
            Self::Straight => "straight",
            Self::Pedestal => "pedestal",
            Self::Trestle => "trestle",
        }
    }
}

/// Parameters for a procedural table (`archetype: "table"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub shape: FootprintShape,
    #[serde(default)]
    pub leg_style: TableLegStyle,
    #[serde(default)]
    pub lower_shelf: bool,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for TableParams {
    fn default() -> Self {
        Self {
            width_mm: 1200.0,
            depth_mm: 800.0,
            height_mm: 750.0,
            shape: FootprintShape::Rectangular,
            leg_style: TableLegStyle::Tapered,
            lower_shelf: false,
            detail: DetailLevel::Standard,
        }
    }
}

impl TableParams {
    pub const MIN_WIDTH_MM: f64 = 300.0;
    pub const MAX_WIDTH_MM: f64 = 4000.0;
    pub const MIN_DEPTH_MM: f64 = 250.0;
    pub const MAX_DEPTH_MM: f64 = 2000.0;
    pub const MIN_HEIGHT_MM: f64 = 250.0;
    pub const MAX_HEIGHT_MM: f64 = 1200.0;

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
        Ok(())
    }
}

/// Structural configuration for a procedural desk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeskStyle {
    #[default]
    Straight,
    Standing,
    LReturn,
}

impl DeskStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Straight => "straight",
            Self::Standing => "standing",
            Self::LReturn => "lReturn",
        }
    }
}

/// Parameters for a procedural desk (`archetype: "desk"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeskParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: DeskStyle,
    #[serde(default)]
    pub handing: Handing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_depth_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_width_mm: Option<f64>,
    #[serde(default)]
    pub pedestal_drawers: bool,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for DeskParams {
    fn default() -> Self {
        Self {
            width_mm: 1200.0,
            depth_mm: 600.0,
            height_mm: 740.0,
            style: DeskStyle::Straight,
            handing: Handing::Left,
            main_depth_mm: None,
            return_width_mm: None,
            pedestal_drawers: false,
            detail: DetailLevel::Standard,
        }
    }
}

impl DeskParams {
    pub const MIN_WIDTH_MM: f64 = 700.0;
    pub const MIN_L_WIDTH_MM: f64 = 1100.0;
    pub const MAX_WIDTH_MM: f64 = 3200.0;
    pub const MIN_DEPTH_MM: f64 = 450.0;
    pub const MIN_L_DEPTH_MM: f64 = 900.0;
    pub const MAX_DEPTH_MM: f64 = 2200.0;
    pub const MIN_HEIGHT_MM: f64 = 600.0;
    pub const MAX_HEIGHT_MM: f64 = 1300.0;

    /// Effective main desktop depth (back run) when `style == LReturn`.
    pub fn resolved_main_depth_mm(&self) -> f64 {
        if self.style != DeskStyle::LReturn {
            return self.depth_mm;
        }
        self.main_depth_mm.unwrap_or_else(|| {
            let max_d = (self.depth_mm - 300.0).max(400.0);
            (self.depth_mm * 0.48).clamp(400.0, max_d).min(750.0)
        })
    }

    /// Effective side-return wing width when `style == LReturn`.
    pub fn resolved_return_width_mm(&self) -> f64 {
        if self.style != DeskStyle::LReturn {
            return self.width_mm;
        }
        self.return_width_mm.unwrap_or_else(|| {
            let max_w = (self.width_mm - 450.0).max(350.0);
            (self.width_mm * 0.36).clamp(350.0, max_w).min(700.0)
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        let min_w = if self.style == DeskStyle::LReturn {
            Self::MIN_L_WIDTH_MM
        } else {
            Self::MIN_WIDTH_MM
        };
        let min_d = if self.style == DeskStyle::LReturn {
            Self::MIN_L_DEPTH_MM
        } else {
            Self::MIN_DEPTH_MM
        };
        check_range("widthMm", self.width_mm, min_w, Self::MAX_WIDTH_MM)?;
        check_range("depthMm", self.depth_mm, min_d, Self::MAX_DEPTH_MM)?;
        check_range(
            "heightMm",
            self.height_mm,
            Self::MIN_HEIGHT_MM,
            Self::MAX_HEIGHT_MM,
        )?;
        if let Some(md) = self.main_depth_mm {
            check_range("mainDepthMm", md, 350.0, Self::MAX_DEPTH_MM)?;
        }
        if let Some(rw) = self.return_width_mm {
            check_range("returnWidthMm", rw, 300.0, Self::MAX_WIDTH_MM)?;
        }
        if self.style == DeskStyle::Straight && self.pedestal_drawers && self.width_mm < 900.0 {
            return Err(format!(
                "straight desk with pedestalDrawers requires widthMm >= 900 (got {:.0})",
                self.width_mm
            ));
        }
        if self.style == DeskStyle::LReturn {
            let md = self.resolved_main_depth_mm();
            let rw = self.resolved_return_width_mm();
            if md < 400.0 || self.depth_mm - md < 300.0 {
                return Err(format!(
                    "L-return desk mainDepthMm ({md:.0}) must leave at least 300 mm return projection inside depthMm ({:.0})",
                    self.depth_mm
                ));
            }
            if rw < 350.0 || self.width_mm - rw < 450.0 {
                return Err(format!(
                    "L-return desk returnWidthMm ({rw:.0}) must leave at least 450 mm knee width inside widthMm ({:.0})",
                    self.width_mm
                ));
            }
        }
        Ok(())
    }
}

/// Structural style for a procedural bed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BedStyle {
    #[default]
    Standard,
    Daybed,
    Bunk,
}

impl BedStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Daybed => "daybed",
            Self::Bunk => "bunk",
        }
    }
}

/// Headboard treatment for a procedural bed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeadboardStyle {
    #[default]
    Panel,
    Slatted,
    Upholstered,
    None,
}

impl HeadboardStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Slatted => "slatted",
            Self::Upholstered => "upholstered",
            Self::None => "none",
        }
    }
}

/// Parameters for a procedural bed (`archetype: "bed"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BedParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: BedStyle,
    #[serde(default)]
    pub headboard: HeadboardStyle,
    #[serde(default)]
    pub storage_drawers: bool,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for BedParams {
    fn default() -> Self {
        Self {
            width_mm: 1650.0,
            depth_mm: 2150.0,
            height_mm: 1000.0,
            style: BedStyle::Standard,
            headboard: HeadboardStyle::Panel,
            storage_drawers: false,
            detail: DetailLevel::Standard,
        }
    }
}

impl BedParams {
    pub const MIN_WIDTH_MM: f64 = 700.0;
    pub const MAX_WIDTH_MM: f64 = 2600.0;
    pub const MIN_DEPTH_MM: f64 = 1400.0;
    pub const MAX_DEPTH_MM: f64 = 2500.0;
    pub const MIN_HEIGHT_MM: f64 = 550.0;
    pub const MIN_BUNK_HEIGHT_MM: f64 = 1400.0;
    pub const MAX_HEIGHT_MM: f64 = 2100.0;

    /// Intelligent pillow count driven by overall bed width.
    pub fn resolved_pillows(&self) -> u8 {
        if self.width_mm >= 1300.0 {
            2
        } else {
            1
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
        let min_h = if self.style == BedStyle::Bunk {
            Self::MIN_BUNK_HEIGHT_MM
        } else {
            Self::MIN_HEIGHT_MM
        };
        check_range("heightMm", self.height_mm, min_h, Self::MAX_HEIGHT_MM)?;
        if self.style == BedStyle::Bunk && self.storage_drawers {
            return Err("bunk bed does not support storageDrawers".into());
        }
        Ok(())
    }
}

/// Optional chaise extension side on a sofa/sectional.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChaiseSide {
    #[default]
    None,
    Left,
    Right,
}

impl ChaiseSide {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// Armrest profile for a procedural sofa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SofaArmStyle {
    #[default]
    Track,
    Rolled,
    Armless,
}

impl SofaArmStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Rolled => "rolled",
            Self::Armless => "armless",
        }
    }
}

fn default_sofa_base() -> BaseStyle {
    BaseStyle::Legs
}

/// Parameters for a procedural sofa or L-sectional (`archetype: "sofa"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SofaParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub seats: AutoCount,
    #[serde(default)]
    pub chaise: ChaiseSide,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_depth_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chaise_width_mm: Option<f64>,
    #[serde(default)]
    pub arm_style: SofaArmStyle,
    #[serde(default = "default_sofa_base")]
    pub base_style: BaseStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for SofaParams {
    fn default() -> Self {
        Self {
            width_mm: 2200.0,
            depth_mm: 900.0,
            height_mm: 850.0,
            seats: AutoCount::Auto,
            chaise: ChaiseSide::None,
            main_depth_mm: None,
            chaise_width_mm: None,
            arm_style: SofaArmStyle::Track,
            base_style: BaseStyle::Legs,
            detail: DetailLevel::Standard,
        }
    }
}

impl SofaParams {
    pub const MIN_WIDTH_MM: f64 = 700.0;
    pub const MIN_SECTIONAL_WIDTH_MM: f64 = 1600.0;
    pub const MAX_WIDTH_MM: f64 = 4200.0;
    pub const MIN_DEPTH_MM: f64 = 700.0;
    pub const MIN_SECTIONAL_DEPTH_MM: f64 = 1200.0;
    pub const MAX_DEPTH_MM: f64 = 2600.0;
    pub const MIN_HEIGHT_MM: f64 = 550.0;
    pub const MAX_HEIGHT_MM: f64 = 1300.0;

    /// Armrest width in millimetres (0 when armless).
    pub fn arm_width_mm(&self) -> f64 {
        match self.arm_style {
            SofaArmStyle::Armless => 0.0,
            SofaArmStyle::Track => (self.width_mm * 0.11).clamp(80.0, 140.0),
            SofaArmStyle::Rolled => (self.width_mm * 0.13).clamp(100.0, 170.0),
        }
    }

    /// Intelligent seat cushion count driven by inner seating width.
    pub fn resolved_seats(&self) -> u8 {
        match self.seats {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let inner_w = (self.width_mm - 2.0 * self.arm_width_mm()).max(360.0);
                let max_fit = (inner_w / 360.0).floor().clamp(1.0, 5.0);
                (self.width_mm / 720.0).round().clamp(1.0, max_fit) as u8
            }
        }
    }

    /// Main back-run depth in mm when `chaise != None`.
    pub fn resolved_main_depth_mm(&self) -> f64 {
        if self.chaise == ChaiseSide::None {
            return self.depth_mm;
        }
        self.main_depth_mm.unwrap_or_else(|| {
            let max_d = (self.depth_mm - 300.0).max(700.0);
            (self.depth_mm * 0.58).clamp(700.0, max_d).min(1000.0)
        })
    }

    /// Chaise wing width in mm when `chaise != None`.
    pub fn resolved_chaise_width_mm(&self) -> f64 {
        if self.chaise == ChaiseSide::None {
            return self.width_mm;
        }
        self.chaise_width_mm.unwrap_or_else(|| {
            let max_w = (self.width_mm - 650.0).max(650.0);
            (self.width_mm * 0.34).clamp(650.0, max_w).min(1100.0)
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        let min_w = if self.chaise != ChaiseSide::None {
            Self::MIN_SECTIONAL_WIDTH_MM
        } else {
            Self::MIN_WIDTH_MM
        };
        let min_d = if self.chaise != ChaiseSide::None {
            Self::MIN_SECTIONAL_DEPTH_MM
        } else {
            Self::MIN_DEPTH_MM
        };
        check_range("widthMm", self.width_mm, min_w, Self::MAX_WIDTH_MM)?;
        check_range("depthMm", self.depth_mm, min_d, Self::MAX_DEPTH_MM)?;
        check_range(
            "heightMm",
            self.height_mm,
            Self::MIN_HEIGHT_MM,
            Self::MAX_HEIGHT_MM,
        )?;
        if let Some(md) = self.main_depth_mm {
            check_range("mainDepthMm", md, 650.0, Self::MAX_DEPTH_MM)?;
        }
        if let Some(cw) = self.chaise_width_mm {
            check_range("chaiseWidthMm", cw, 600.0, Self::MAX_WIDTH_MM)?;
        }
        let seats = self.resolved_seats();
        if !(1..=5).contains(&seats) {
            return Err(format!("sofa seats must be 1..=5, got {seats}"));
        }
        let inner_w = self.width_mm - 2.0 * self.arm_width_mm();
        if inner_w / f64::from(seats) < 360.0 {
            return Err(format!(
                "{seats} seats are too narrow for a {:.0} mm sofa",
                self.width_mm
            ));
        }
        if self.chaise != ChaiseSide::None {
            let md = self.resolved_main_depth_mm();
            let cw = self.resolved_chaise_width_mm();
            if md < 700.0 || self.depth_mm - md < 300.0 {
                return Err(format!(
                    "sectional mainDepthMm ({md:.0}) must leave at least 300 mm chaise projection inside depthMm ({:.0})",
                    self.depth_mm
                ));
            }
            if cw < 650.0 || self.width_mm - cw < 650.0 {
                return Err(format!(
                    "sectional chaiseWidthMm ({cw:.0}) must leave at least 650 mm open run inside widthMm ({:.0})",
                    self.width_mm
                ));
            }
        }
        Ok(())
    }
}

/// Architectural silhouette for a procedural chair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChairStyle {
    #[default]
    Dining,
    SlatBack,
    Upholstered,
    Armchair,
    Lounge,
    Bar,
    Task,
}

impl ChairStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dining => "dining",
            Self::SlatBack => "slatBack",
            Self::Upholstered => "upholstered",
            Self::Armchair => "armchair",
            Self::Lounge => "lounge",
            Self::Bar => "bar",
            Self::Task => "task",
        }
    }
}

/// Parameters for a procedural chair (`archetype: "chair"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChairParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: ChairStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for ChairParams {
    fn default() -> Self {
        Self {
            width_mm: 450.0,
            depth_mm: 500.0,
            height_mm: 850.0,
            style: ChairStyle::Dining,
            detail: DetailLevel::Standard,
        }
    }
}

impl ChairParams {
    pub const MIN_WIDTH_MM: f64 = 300.0;
    pub const MAX_WIDTH_MM: f64 = 1200.0;
    pub const MIN_DEPTH_MM: f64 = 300.0;
    pub const MAX_DEPTH_MM: f64 = 1200.0;
    pub const MIN_HEIGHT_MM: f64 = 500.0;
    pub const MAX_HEIGHT_MM: f64 = 1300.0;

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
        Ok(())
    }
}

/// Style of a procedural bench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BenchStyle {
    #[default]
    Plain,
    Upholstered,
    Backrest,
}

impl BenchStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Upholstered => "upholstered",
            Self::Backrest => "backrest",
        }
    }
}

/// Parameters for a procedural bench (`archetype: "bench"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BenchParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: BenchStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for BenchParams {
    fn default() -> Self {
        Self {
            width_mm: 1100.0,
            depth_mm: 400.0,
            height_mm: 450.0,
            style: BenchStyle::Plain,
            detail: DetailLevel::Standard,
        }
    }
}

impl BenchParams {
    pub const MIN_WIDTH_MM: f64 = 600.0;
    pub const MAX_WIDTH_MM: f64 = 2800.0;
    pub const MIN_DEPTH_MM: f64 = 300.0;
    pub const MAX_DEPTH_MM: f64 = 750.0;
    pub const MIN_HEIGHT_MM: f64 = 350.0;
    pub const MAX_HEIGHT_MM: f64 = 1000.0;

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
        Ok(())
    }
}

/// Style of a procedural stool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoolStyle {
    #[default]
    Wood,
    Counter,
    Footstool,
}

impl StoolStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wood => "wood",
            Self::Counter => "counter",
            Self::Footstool => "footstool",
        }
    }
}

/// Parameters for a procedural stool (`archetype: "stool"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoolParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: StoolStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for StoolParams {
    fn default() -> Self {
        Self {
            width_mm: 380.0,
            depth_mm: 380.0,
            height_mm: 450.0,
            style: StoolStyle::Wood,
            detail: DetailLevel::Standard,
        }
    }
}

impl StoolParams {
    pub const MIN_WIDTH_MM: f64 = 280.0;
    pub const MAX_WIDTH_MM: f64 = 700.0;
    pub const MIN_DEPTH_MM: f64 = 280.0;
    pub const MAX_DEPTH_MM: f64 = 650.0;
    pub const MIN_HEIGHT_MM: f64 = 240.0;
    pub const MAX_HEIGHT_MM: f64 = 900.0;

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
        Ok(())
    }
}

fn default_true() -> bool {
    true
}

/// Parameters for a procedural ottoman or floor pouf (`archetype: "ottoman"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OttomanParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub shape: FootprintShape,
    #[serde(default = "default_true")]
    pub tufted: bool,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for OttomanParams {
    fn default() -> Self {
        Self {
            width_mm: 600.0,
            depth_mm: 600.0,
            height_mm: 420.0,
            shape: FootprintShape::Rectangular,
            tufted: true,
            detail: DetailLevel::Standard,
        }
    }
}

impl OttomanParams {
    pub const MIN_WIDTH_MM: f64 = 350.0;
    pub const MAX_WIDTH_MM: f64 = 1600.0;
    pub const MIN_DEPTH_MM: f64 = 350.0;
    pub const MAX_DEPTH_MM: f64 = 1200.0;
    pub const MIN_HEIGHT_MM: f64 = 250.0;
    pub const MAX_HEIGHT_MM: f64 = 600.0;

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
        Ok(())
    }
}

/// Parameters for a procedural area rug (`archetype: "rug"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RugParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    #[serde(default = "default_rug_height_mm")]
    pub height_mm: f64,
    #[serde(default)]
    pub shape: FootprintShape,
    #[serde(default = "default_true")]
    pub border: bool,
    #[serde(default)]
    pub detail: DetailLevel,
}

fn default_rug_height_mm() -> f64 {
    12.0
}

impl Default for RugParams {
    fn default() -> Self {
        Self {
            width_mm: 2000.0,
            depth_mm: 1400.0,
            height_mm: 12.0,
            shape: FootprintShape::Rectangular,
            border: true,
            detail: DetailLevel::Standard,
        }
    }
}

impl RugParams {
    pub const MIN_WIDTH_MM: f64 = 500.0;
    pub const MAX_WIDTH_MM: f64 = 6000.0;
    pub const MIN_DEPTH_MM: f64 = 500.0;
    pub const MAX_DEPTH_MM: f64 = 6000.0;
    pub const MIN_HEIGHT_MM: f64 = 5.0;
    pub const MAX_HEIGHT_MM: f64 = 40.0;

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
        Ok(())
    }
}

/// Panel grouping for procedural window curtains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CurtainPanels {
    #[default]
    Double,
    Single,
}

impl CurtainPanels {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Double => "double",
            Self::Single => "single",
        }
    }
}

/// Parameters for procedural window curtains (`archetype: "curtain"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CurtainParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub panels: CurtainPanels,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for CurtainParams {
    fn default() -> Self {
        Self {
            width_mm: 1800.0,
            depth_mm: 120.0,
            height_mm: 2200.0,
            panels: CurtainPanels::Double,
            detail: DetailLevel::Standard,
        }
    }
}

impl CurtainParams {
    pub const MIN_WIDTH_MM: f64 = 600.0;
    pub const MAX_WIDTH_MM: f64 = 5000.0;
    pub const MIN_DEPTH_MM: f64 = 60.0;
    pub const MAX_DEPTH_MM: f64 = 300.0;
    pub const MIN_HEIGHT_MM: f64 = 800.0;
    pub const MAX_HEIGHT_MM: f64 = 3500.0;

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
        Ok(())
    }
}

/// Visual style of wall-mounted decor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WallDecorStyle {
    #[default]
    FramedArt,
    Mirror,
}

impl WallDecorStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FramedArt => "framedArt",
            Self::Mirror => "mirror",
        }
    }
}

/// Parameters for procedural wall art or mirror (`archetype: "wall-decor"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WallDecorParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: WallDecorStyle,
    #[serde(default)]
    pub shape: FootprintShape,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for WallDecorParams {
    fn default() -> Self {
        Self {
            width_mm: 800.0,
            depth_mm: 40.0,
            height_mm: 600.0,
            style: WallDecorStyle::FramedArt,
            shape: FootprintShape::Rectangular,
            detail: DetailLevel::Standard,
        }
    }
}

impl WallDecorParams {
    pub const MIN_WIDTH_MM: f64 = 200.0;
    pub const MAX_WIDTH_MM: f64 = 2800.0;
    pub const MIN_DEPTH_MM: f64 = 15.0;
    pub const MAX_DEPTH_MM: f64 = 120.0;
    pub const MIN_HEIGHT_MM: f64 = 200.0;
    pub const MAX_HEIGHT_MM: f64 = 2400.0;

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
        Ok(())
    }
}

/// Actuator and faceplate style for a procedural wall light switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwitchStyle {
    #[default]
    Decora,
    Toggle,
    EuRocker,
    Dimmer,
}

impl SwitchStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Decora => "decora",
            Self::Toggle => "toggle",
            Self::EuRocker => "euRocker",
            Self::Dimmer => "dimmer",
        }
    }
}

/// Parameters for a procedural wall light switch (`archetype: "light-switch"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LightSwitchParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: SwitchStyle,
    #[serde(default)]
    pub gangs: AutoCount,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for LightSwitchParams {
    fn default() -> Self {
        Self {
            width_mm: 70.0,
            depth_mm: 20.0,
            height_mm: 115.0,
            style: SwitchStyle::Decora,
            gangs: AutoCount::Auto,
            detail: DetailLevel::Standard,
        }
    }
}

impl LightSwitchParams {
    pub const MIN_WIDTH_MM: f64 = 55.0;
    pub const MAX_WIDTH_MM: f64 = 320.0;
    pub const MIN_DEPTH_MM: f64 = 10.0;
    pub const MAX_DEPTH_MM: f64 = 45.0;
    pub const MIN_HEIGHT_MM: f64 = 55.0;
    pub const MAX_HEIGHT_MM: f64 = 160.0;

    /// Effective gang count driven by faceplate width when `gangs == Auto`.
    pub fn resolved_gangs(&self) -> u8 {
        match self.gangs {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let max_fit = (self.width_mm / 40.0).floor().clamp(1.0, 4.0);
                let natural = match self.style {
                    SwitchStyle::EuRocker => {
                        if self.width_mm >= 130.0 {
                            ((self.width_mm - 14.0) / 72.0).round()
                        } else {
                            1.0
                        }
                    }
                    _ => {
                        if self.width_mm >= 100.0 {
                            ((self.width_mm - 22.0) / 46.0).round()
                        } else {
                            1.0
                        }
                    }
                };
                natural.clamp(1.0, max_fit) as u8
            }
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
            "heightMm",
            self.height_mm,
            Self::MIN_HEIGHT_MM,
            Self::MAX_HEIGHT_MM,
        )?;
        let gangs = self.resolved_gangs();
        if !(1..=4).contains(&gangs) {
            return Err(format!("light-switch gangs must be 1..=4, got {gangs}"));
        }
        if self.width_mm / f64::from(gangs) < 40.0 {
            return Err(format!(
                "{gangs} gangs are too narrow for a {:.0} mm light switch (minimum {:.0} mm)",
                self.width_mm,
                f64::from(gangs) * 40.0
            ));
        }
        Ok(())
    }
}

/// Socket standard and configuration for a procedural wall receptacle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceptacleStyle {
    #[default]
    DuplexNa,
    GfciNa,
    SchukoEu,
    UsbNa,
}

impl ReceptacleStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DuplexNa => "duplexNa",
            Self::GfciNa => "gfciNa",
            Self::SchukoEu => "schukoEu",
            Self::UsbNa => "usbNa",
        }
    }
}

/// Parameters for a procedural wall electrical receptacle (`archetype: "receptacle"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceptacleParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub style: ReceptacleStyle,
    #[serde(default)]
    pub gangs: AutoCount,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for ReceptacleParams {
    fn default() -> Self {
        Self {
            width_mm: 70.0,
            depth_mm: 18.0,
            height_mm: 115.0,
            style: ReceptacleStyle::DuplexNa,
            gangs: AutoCount::Auto,
            detail: DetailLevel::Standard,
        }
    }
}

impl ReceptacleParams {
    pub const MIN_WIDTH_MM: f64 = 55.0;
    pub const MAX_WIDTH_MM: f64 = 320.0;
    pub const MIN_DEPTH_MM: f64 = 10.0;
    pub const MAX_DEPTH_MM: f64 = 45.0;
    pub const MIN_HEIGHT_MM: f64 = 55.0;
    pub const MAX_HEIGHT_MM: f64 = 160.0;

    /// Effective gang count driven by faceplate width when `gangs == Auto`.
    pub fn resolved_gangs(&self) -> u8 {
        match self.gangs {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let max_fit = (self.width_mm / 40.0).floor().clamp(1.0, 4.0);
                let natural = match self.style {
                    ReceptacleStyle::SchukoEu => {
                        if self.width_mm >= 130.0 {
                            ((self.width_mm - 14.0) / 72.0).round()
                        } else {
                            1.0
                        }
                    }
                    _ => {
                        if self.width_mm >= 100.0 {
                            ((self.width_mm - 22.0) / 46.0).round()
                        } else {
                            1.0
                        }
                    }
                };
                natural.clamp(1.0, max_fit) as u8
            }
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
            "heightMm",
            self.height_mm,
            Self::MIN_HEIGHT_MM,
            Self::MAX_HEIGHT_MM,
        )?;
        let gangs = self.resolved_gangs();
        if !(1..=4).contains(&gangs) {
            return Err(format!("receptacle gangs must be 1..=4, got {gangs}"));
        }
        if self.width_mm / f64::from(gangs) < 40.0 {
            return Err(format!(
                "{gangs} gangs are too narrow for a {:.0} mm receptacle (minimum {:.0} mm)",
                self.width_mm,
                f64::from(gangs) * 40.0
            ));
        }
        Ok(())
    }
}
