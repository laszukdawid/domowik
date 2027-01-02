//! Authoritative parametric furniture specifications and explicit [`AssetSource`]
//! identity (schema `0.4`).
//!
//! Parametric instances store compact, versioned specifications in millimetres
//! and structural options. Geometry is synthesized deterministically on demand
//! by `domowik-models::parametric`; no derived GLB blobs are persisted in `.domo`
//! archives.
//!
//! All dimensions represent overall exterior physical extents (including
//! protruding handles/hardware) so homeowner measurements match room clearance
//! and placement directly.

use crate::layout::{AssetAttachment, AssetRole};
use crate::parametric_kitchen::*;
use crate::parametric_living::*;
use crate::{is_well_formed_digest, PLACEHOLDER_ASSET_DIGEST};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::f64::consts::PI;
use std::fmt;

/// Current generator revision for parametric furniture specifications.
pub const PARAMETRIC_REVISION_V1: u32 = 1;

/// Validated content digest for an imported or static catalog asset blob
/// (`sha256:<64 lowercase hex>`, distinct from [`PLACEHOLDER_ASSET_DIGEST`]).
///
/// Deserialisation preserves raw strings so document-level validation reports
/// malformed digests with structured entity diagnostics rather than failing
/// opaque JSON parsing; constructors enforce validity for newly created data.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetDigest(String);

impl AssetDigest {
    /// Constructs a validated blob digest, rejecting malformed hashes and the
    /// reserved placeholder sentinel.
    pub fn new(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        if !is_well_formed_digest(&s) {
            return Err(format!("malformed asset digest {s:?}"));
        }
        if s == PLACEHOLDER_ASSET_DIGEST {
            return Err("placeholder sentinel is not a model blob digest".into());
        }
        Ok(Self(s))
    }

    /// Preserves a raw wire string so [`crate::Document::validate`] can emit
    /// structured [`crate::ValidationError::MalformedDigest`] diagnostics.
    pub fn from_wire_raw(raw: String) -> Self {
        Self(raw)
    }

    /// Returns the canonical `sha256:...` string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the newtype and returns the owned digest string.
    pub fn into_inner(self) -> String {
        self.0
    }

    /// True when the digest is well-formed and not the placeholder sentinel.
    pub fn is_valid(&self) -> bool {
        is_well_formed_digest(&self.0) && self.0 != PLACEHOLDER_ASSET_DIGEST
    }
}

impl fmt::Display for AssetDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for AssetDigest {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Authoritative content source of a placed [`crate::AssetInstance`].
///
/// Keeps three distinct identities cleanly separated:
/// 1. Instance UUID (selection, placement, history)
/// 2. Blob [`AssetDigest`] (immutable imported/catalog bytes)
/// 3. Derived render key (GPU mesh caching & previews)
#[derive(Debug, Clone, PartialEq)]
pub enum AssetSource {
    /// Content-addressed imported or static catalog 3D model (GLB/USD/OBJ/ZIP).
    Model { digest: AssetDigest },
    /// Pure Rust procedural furniture parameterized by physical dimensions & options.
    Parametric { spec: Box<ParametricAsset> },
    /// Unhydrated placeholder box (wire-compatible with legacy `PLACEHOLDER_ASSET_DIGEST`).
    Placeholder,
}

impl AssetSource {
    /// Convenience constructor from a raw digest string: maps
    /// [`PLACEHOLDER_ASSET_DIGEST`] to [`Self::Placeholder`] and everything
    /// else to [`Self::Model`].
    pub fn from_legacy_digest(digest: impl Into<String>) -> Self {
        let s = digest.into();
        if s == PLACEHOLDER_ASSET_DIGEST {
            Self::Placeholder
        } else {
            Self::Model {
                digest: AssetDigest::from_wire_raw(s),
            }
        }
    }

    /// Returns the blob digest when backed by an embedded/cached model file.
    pub fn model_digest(&self) -> Option<&str> {
        match self {
            Self::Model { digest } => Some(digest.as_str()),
            Self::Parametric { .. } | Self::Placeholder => None,
        }
    }

    /// Returns the parametric specification when procedurally generated.
    pub fn parametric(&self) -> Option<&ParametricAsset> {
        match self {
            Self::Parametric { spec } => Some(spec.as_ref()),
            Self::Model { .. } | Self::Placeholder => None,
        }
    }

    pub fn is_parametric(&self) -> bool {
        matches!(self, Self::Parametric { .. })
    }

    pub fn is_placeholder(&self) -> bool {
        matches!(self, Self::Placeholder)
    }
}

/// Wire representation for `AssetInstance.source` in schema `0.4`.
///
/// Only parametric sources use `"source"` on the wire; model-backed and
/// placeholder instances always serialize via `"digest"` so `0.1`–`0.3` wire
/// compatibility and `setFields` undo/redo inverses stay unambiguous.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AssetSourceWire {
    Parametric {
        #[serde(flatten)]
        spec: Box<ParametricAsset>,
    },
}

impl From<AssetSourceWire> for AssetSource {
    fn from(wire: AssetSourceWire) -> Self {
        match wire {
            AssetSourceWire::Parametric { spec } => Self::Parametric { spec },
        }
    }
}

/// Either an intelligent dimension-driven automatic count (`"auto"`) or an
/// explicit user override (`1..=255`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AutoCount {
    #[default]
    Auto,
    Fixed(u8),
}

impl Serialize for AutoCount {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => s.serialize_str("auto"),
            Self::Fixed(n) => s.serialize_u8(*n),
        }
    }
}

impl<'de> Deserialize<'de> for AutoCount {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = AutoCount;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(r#""auto" or a positive integer count"#)
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if v.eq_ignore_ascii_case("auto") {
                    Ok(AutoCount::Auto)
                } else {
                    Err(E::custom(format!(
                        r#"expected "auto" or an integer count, got {v:?}"#
                    )))
                }
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                let n = u8::try_from(v)
                    .map_err(|_| E::custom(format!("count {v} exceeds supported range")))?;
                Ok(AutoCount::Fixed(n))
            }
        }
        d.deserialize_any(Visitor)
    }
}

/// Cabinet/storage base support style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BaseStyle {
    #[default]
    Plinth,
    Legs,
    Floor,
}

impl BaseStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plinth => "plinth",
            Self::Legs => "legs",
            Self::Floor => "floor",
        }
    }
}

/// Door/drawer front panel detail style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FrontStyle {
    #[default]
    Shaker,
    Flat,
    Louvered,
}

impl FrontStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shaker => "shaker",
            Self::Flat => "flat",
            Self::Louvered => "louvered",
        }
    }
}

/// Closed-cabinet door opening mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorMechanism {
    #[default]
    Hinged,
    Sliding,
}

impl DoorMechanism {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hinged => "hinged",
            Self::Sliding => "sliding",
        }
    }
}

/// Hardware pull/knob style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HandleStyle {
    #[default]
    Bar,
    Knob,
    Recessed,
    None,
}

impl HandleStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Knob => "knob",
            Self::Recessed => "recessed",
            Self::None => "none",
        }
    }
}

/// Progressive geometric detail level for procedural furniture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DetailLevel {
    Simple,
    #[default]
    Standard,
    Detailed,
}

impl DetailLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Standard => "standard",
            Self::Detailed => "detailed",
        }
    }
}

/// Parameters for a procedural wardrobe (`archetype: "wardrobe"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WardrobeParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub doors: AutoCount,
    #[serde(default)]
    pub door_mechanism: DoorMechanism,
    #[serde(default)]
    pub front_style: FrontStyle,
    #[serde(default)]
    pub handle_style: HandleStyle,
    #[serde(default)]
    pub base_style: BaseStyle,
    #[serde(default)]
    pub bottom_drawers: u8,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for WardrobeParams {
    fn default() -> Self {
        Self {
            width_mm: 1200.0,
            depth_mm: 600.0,
            height_mm: 2100.0,
            doors: AutoCount::Auto,
            door_mechanism: DoorMechanism::Hinged,
            front_style: FrontStyle::Shaker,
            handle_style: HandleStyle::Bar,
            base_style: BaseStyle::Plinth,
            bottom_drawers: 0,
            detail: DetailLevel::Standard,
        }
    }
}

impl WardrobeParams {
    pub const MIN_WIDTH_MM: f64 = 350.0;
    pub const MAX_WIDTH_MM: f64 = 4200.0;
    pub const MIN_DEPTH_MM: f64 = 300.0;
    pub const MAX_DEPTH_MM: f64 = 900.0;
    pub const MIN_HEIGHT_MM: f64 = 900.0;
    pub const MAX_HEIGHT_MM: f64 = 3000.0;
    pub const MIN_DOOR_WIDTH_MM: f64 = 220.0;
    pub const MAX_BOTTOM_DRAWERS: u8 = 3;

    /// Computes the effective door count under revision 1's intelligent rules.
    pub fn resolved_doors(&self) -> u8 {
        match self.doors {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => match self.door_mechanism {
                DoorMechanism::Sliding => (self.width_mm / 850.0).round().clamp(2.0, 4.0) as u8,
                DoorMechanism::Hinged => (self.width_mm / 550.0).round().clamp(1.0, 6.0) as u8,
            },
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
        if self.bottom_drawers > Self::MAX_BOTTOM_DRAWERS {
            return Err(format!(
                "bottomDrawers is {}; must be 0..={}",
                self.bottom_drawers,
                Self::MAX_BOTTOM_DRAWERS
            ));
        }
        let drawer_height = f64::from(self.bottom_drawers) * 190.0;
        if self.height_mm - drawer_height < 600.0 {
            return Err(format!(
                "{} bottom drawer(s) leave too little upper door height on a {:.0} mm wardrobe",
                self.bottom_drawers, self.height_mm
            ));
        }
        let doors = self.resolved_doors();
        let (min_doors, max_doors) = match self.door_mechanism {
            DoorMechanism::Sliding => (2u8, 4u8),
            DoorMechanism::Hinged => (1u8, 6u8),
        };
        if doors < min_doors || doors > max_doors {
            return Err(format!(
                "{} wardrobe requires {min_doors}..={max_doors} doors, got {doors}",
                self.door_mechanism.as_str()
            ));
        }
        let usable_w = self.width_mm - 40.0;
        let per_door = usable_w / f64::from(doors);
        if per_door < Self::MIN_DOOR_WIDTH_MM {
            return Err(format!(
                "{doors} doors on a {:.0} mm wardrobe would make each door {:.0} mm wide (minimum {:.0} mm)",
                self.width_mm,
                per_door,
                Self::MIN_DOOR_WIDTH_MM
            ));
        }
        Ok(())
    }
}

/// Layout configuration for a sideboard / media console (`archetype: "sideboard"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SideboardLayout {
    #[default]
    Doors,
    CenterOpen,
    DrawersAndDoors,
}

impl SideboardLayout {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Doors => "doors",
            Self::CenterOpen => "centerOpen",
            Self::DrawersAndDoors => "drawersAndDoors",
        }
    }
}

/// Parameters for a procedural sideboard / TV unit / shoe cabinet (`archetype: "sideboard"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SideboardParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub bays: AutoCount,
    #[serde(default)]
    pub layout: SideboardLayout,
    #[serde(default)]
    pub front_style: FrontStyle,
    #[serde(default)]
    pub handle_style: HandleStyle,
    #[serde(default = "default_legs_base")]
    pub base_style: BaseStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

fn default_legs_base() -> BaseStyle {
    BaseStyle::Legs
}

fn default_floor_base() -> BaseStyle {
    BaseStyle::Floor
}

fn default_true() -> bool {
    true
}

impl Default for SideboardParams {
    fn default() -> Self {
        Self {
            width_mm: 1500.0,
            depth_mm: 420.0,
            height_mm: 780.0,
            bays: AutoCount::Auto,
            layout: SideboardLayout::Doors,
            front_style: FrontStyle::Shaker,
            handle_style: HandleStyle::Bar,
            base_style: BaseStyle::Legs,
            detail: DetailLevel::Standard,
        }
    }
}

impl SideboardParams {
    pub const MIN_WIDTH_MM: f64 = 500.0;
    pub const MAX_WIDTH_MM: f64 = 3200.0;
    pub const MIN_DEPTH_MM: f64 = 220.0;
    pub const MAX_DEPTH_MM: f64 = 650.0;
    pub const MIN_HEIGHT_MM: f64 = 350.0;
    pub const MAX_HEIGHT_MM: f64 = 1200.0;

    pub fn resolved_bays(&self) -> u8 {
        match self.bays {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let max_fitting = ((self.width_mm - 40.0) / 200.0).floor().clamp(2.0, 5.0);
                let min_bays = if self.layout == SideboardLayout::CenterOpen {
                    3.0_f64.min(max_fitting)
                } else {
                    2.0
                };
                (self.width_mm / 480.0).round().clamp(min_bays, max_fitting) as u8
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
        let bays = self.resolved_bays();
        if !(2..=5).contains(&bays) {
            return Err(format!("sideboard bays must be 2..=5, got {bays}"));
        }
        let per_bay = (self.width_mm - 40.0) / f64::from(bays);
        if per_bay < 200.0 {
            return Err(format!(
                "{bays} bays on a {:.0} mm sideboard would make each bay {:.0} mm wide (minimum 200 mm)",
                self.width_mm, per_bay
            ));
        }
        Ok(())
    }
}

/// Parameters for a procedural dresser / chest of drawers (`archetype: "dresser"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DresserParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub rows: AutoCount,
    #[serde(default)]
    pub columns: AutoCount,
    #[serde(default)]
    pub front_style: FrontStyle,
    #[serde(default)]
    pub handle_style: HandleStyle,
    #[serde(default = "default_legs_base")]
    pub base_style: BaseStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for DresserParams {
    fn default() -> Self {
        Self {
            width_mm: 900.0,
            depth_mm: 450.0,
            height_mm: 800.0,
            rows: AutoCount::Auto,
            columns: AutoCount::Auto,
            front_style: FrontStyle::Shaker,
            handle_style: HandleStyle::Knob,
            base_style: BaseStyle::Legs,
            detail: DetailLevel::Standard,
        }
    }
}

impl DresserParams {
    pub const MIN_WIDTH_MM: f64 = 450.0;
    pub const MAX_WIDTH_MM: f64 = 2200.0;
    pub const MIN_DEPTH_MM: f64 = 320.0;
    pub const MAX_DEPTH_MM: f64 = 650.0;
    pub const MIN_HEIGHT_MM: f64 = 500.0;
    pub const MAX_HEIGHT_MM: f64 = 1500.0;

    pub fn resolved_rows(&self) -> u8 {
        match self.rows {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let body_h = (self.height_mm - 120.0).max(240.0);
                (body_h / 215.0).round().clamp(2.0, 6.0) as u8
            }
        }
    }

    pub fn resolved_columns(&self) -> u8 {
        match self.columns {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                if self.width_mm >= 1750.0 {
                    3
                } else if self.width_mm >= 1150.0 {
                    2
                } else {
                    1
                }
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
        let rows = self.resolved_rows();
        let cols = self.resolved_columns();
        if !(1..=6).contains(&rows) {
            return Err(format!("dresser rows must be 1..=6, got {rows}"));
        }
        if !(1..=3).contains(&cols) {
            return Err(format!("dresser columns must be 1..=3, got {cols}"));
        }
        if (self.width_mm - 40.0) / f64::from(cols) < 260.0 {
            return Err(format!(
                "{cols} columns on a {:.0} mm dresser are too narrow",
                self.width_mm
            ));
        }
        if (self.height_mm - 100.0) / f64::from(rows) < 110.0 {
            return Err(format!(
                "{rows} drawer rows on a {:.0} mm dresser are too tight",
                self.height_mm
            ));
        }
        Ok(())
    }
}

/// Parameters for a procedural nightstand / bedside table (`archetype: "nightstand"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NightstandParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub drawers: AutoCount,
    #[serde(default = "default_true")]
    pub open_shelf: bool,
    #[serde(default)]
    pub front_style: FrontStyle,
    #[serde(default)]
    pub handle_style: HandleStyle,
    #[serde(default = "default_legs_base")]
    pub base_style: BaseStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for NightstandParams {
    fn default() -> Self {
        Self {
            width_mm: 480.0,
            depth_mm: 380.0,
            height_mm: 520.0,
            drawers: AutoCount::Auto,
            open_shelf: true,
            front_style: FrontStyle::Flat,
            handle_style: HandleStyle::Knob,
            base_style: BaseStyle::Legs,
            detail: DetailLevel::Standard,
        }
    }
}

impl NightstandParams {
    pub const MIN_WIDTH_MM: f64 = 300.0;
    pub const MAX_WIDTH_MM: f64 = 800.0;
    pub const MIN_DEPTH_MM: f64 = 260.0;
    pub const MAX_DEPTH_MM: f64 = 550.0;
    pub const MIN_HEIGHT_MM: f64 = 360.0;
    pub const MAX_HEIGHT_MM: f64 = 750.0;

    fn base_height_mm(&self) -> f64 {
        match self.base_style {
            BaseStyle::Legs => 120.0,
            BaseStyle::Plinth => 70.0,
            BaseStyle::Floor => 0.0,
        }
    }

    pub fn resolved_drawers(&self) -> u8 {
        match self.drawers {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let usable_h = (self.height_mm - self.base_height_mm() - 40.0).max(90.0);
                let max_slots = (usable_h / 90.0).floor().clamp(1.0, 4.0);
                let max_drawers = if self.open_shelf {
                    (max_slots - 1.0).clamp(1.0, 3.0) as u8
                } else {
                    max_slots.clamp(1.0, 3.0) as u8
                };
                if self.open_shelf {
                    1.min(max_drawers)
                } else if self.height_mm >= 530.0 {
                    2.min(max_drawers)
                } else {
                    1
                }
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
        let drawers = self.resolved_drawers();
        if !(1..=3).contains(&drawers) {
            return Err(format!("nightstand drawers must be 1..=3, got {drawers}"));
        }
        let slots = f64::from(drawers) + if self.open_shelf { 1.0 } else { 0.0 };
        let usable_h = self.height_mm - self.base_height_mm() - 40.0;
        if usable_h / slots < 90.0 {
            return Err(format!(
                "{drawers} drawer(s){} do not fit in a {:.0} mm nightstand with {} base",
                if self.open_shelf { " + open shelf" } else { "" },
                self.height_mm,
                self.base_style.as_str()
            ));
        }
        Ok(())
    }
}

/// Parameters for a procedural architectural bookcase (`archetype: "bookcase"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BookcaseParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub shelves: AutoCount,
    #[serde(default)]
    pub bays: AutoCount,
    #[serde(default = "default_true")]
    pub back_panel: bool,
    #[serde(default)]
    pub base_style: BaseStyle,
    #[serde(default = "default_true")]
    pub decor: bool,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for BookcaseParams {
    fn default() -> Self {
        Self {
            width_mm: 800.0,
            depth_mm: 320.0,
            height_mm: 2000.0,
            shelves: AutoCount::Auto,
            bays: AutoCount::Auto,
            back_panel: true,
            base_style: BaseStyle::Plinth,
            decor: true,
            detail: DetailLevel::Standard,
        }
    }
}

impl BookcaseParams {
    pub const MIN_WIDTH_MM: f64 = 400.0;
    pub const MAX_WIDTH_MM: f64 = 2600.0;
    pub const MIN_DEPTH_MM: f64 = 200.0;
    pub const MAX_DEPTH_MM: f64 = 520.0;
    pub const MIN_HEIGHT_MM: f64 = 550.0;
    pub const MAX_HEIGHT_MM: f64 = 2600.0;

    pub fn resolved_shelves(&self) -> u8 {
        match self.shelves {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let inner_h = (self.height_mm - 94.0).max(300.0);
                (inner_h / 340.0).round().clamp(2.0, 8.0) as u8
            }
        }
    }

    pub fn resolved_bays(&self) -> u8 {
        match self.bays {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                if self.width_mm >= 1900.0 {
                    3
                } else if self.width_mm >= 1100.0 {
                    2
                } else {
                    1
                }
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
        let shelves = self.resolved_shelves();
        let bays = self.resolved_bays();
        if !(2..=8).contains(&shelves) {
            return Err(format!("bookcase shelves must be 2..=8, got {shelves}"));
        }
        if !(1..=4).contains(&bays) {
            return Err(format!("bookcase bays must be 1..=4, got {bays}"));
        }
        if (self.height_mm - 90.0) / f64::from(shelves) < 160.0 {
            return Err(format!(
                "{shelves} shelves do not fit cleanly in a {:.0} mm bookcase",
                self.height_mm
            ));
        }
        if (self.width_mm - 40.0) / f64::from(bays) < 220.0 {
            return Err(format!(
                "{bays} vertical bays are too narrow for a {:.0} mm bookcase",
                self.width_mm
            ));
        }
        Ok(())
    }
}

/// Parameters for a procedural modular cube shelving unit (`archetype: "cube-shelf"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CubeShelfParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub columns: AutoCount,
    #[serde(default)]
    pub rows: AutoCount,
    #[serde(default)]
    pub back_panel: bool,
    #[serde(default = "default_floor_base")]
    pub base_style: BaseStyle,
    #[serde(default)]
    pub detail: DetailLevel,
}

impl Default for CubeShelfParams {
    fn default() -> Self {
        Self {
            width_mm: 1100.0,
            depth_mm: 360.0,
            height_mm: 760.0,
            columns: AutoCount::Auto,
            rows: AutoCount::Auto,
            back_panel: false,
            base_style: BaseStyle::Floor,
            detail: DetailLevel::Standard,
        }
    }
}

impl CubeShelfParams {
    pub const MIN_WIDTH_MM: f64 = 350.0;
    pub const MAX_WIDTH_MM: f64 = 2400.0;
    pub const MIN_DEPTH_MM: f64 = 240.0;
    pub const MAX_DEPTH_MM: f64 = 480.0;
    pub const MIN_HEIGHT_MM: f64 = 350.0;
    pub const MAX_HEIGHT_MM: f64 = 2200.0;

    fn base_height_mm(&self) -> f64 {
        match self.base_style {
            BaseStyle::Legs => 120.0,
            BaseStyle::Plinth => 70.0,
            BaseStyle::Floor => 0.0,
        }
    }

    pub fn resolved_columns(&self) -> u8 {
        match self.columns {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let usable_w = (self.width_mm - 60.0).max(150.0);
                let max_cols = (usable_w / 150.0).floor().clamp(1.0, 6.0);
                (self.width_mm / 365.0).round().clamp(1.0, max_cols) as u8
            }
        }
    }

    pub fn resolved_rows(&self) -> u8 {
        match self.rows {
            AutoCount::Fixed(n) => n,
            AutoCount::Auto => {
                let usable_h = (self.height_mm - self.base_height_mm() - 60.0).max(140.0);
                let max_rows = (usable_h / 140.0).floor().clamp(1.0, 6.0);
                (usable_h / 340.0).round().clamp(1.0, max_rows) as u8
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
        let cols = self.resolved_columns();
        let rows = self.resolved_rows();
        if !(1..=6).contains(&cols) {
            return Err(format!("cube-shelf columns must be 1..=6, got {cols}"));
        }
        if !(1..=6).contains(&rows) {
            return Err(format!("cube-shelf rows must be 1..=6, got {rows}"));
        }
        let usable_w = self.width_mm - 60.0;
        if usable_w / f64::from(cols) < 150.0 {
            return Err(format!(
                "{cols} columns are too narrow for a {:.0} mm cube shelf",
                self.width_mm
            ));
        }
        let usable_h = self.height_mm - self.base_height_mm() - 60.0;
        if usable_h / f64::from(rows) < 140.0 {
            return Err(format!(
                "{rows} rows are too tight for a {:.0} mm cube shelf with {} base",
                self.height_mm,
                self.base_style.as_str()
            ));
        }
        Ok(())
    }
}

/// Tagged parametric archetype variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "archetype", rename_all = "kebab-case")]
pub enum ParametricKind {
    Wardrobe(WardrobeParams),
    Sideboard(SideboardParams),
    Dresser(DresserParams),
    Nightstand(NightstandParams),
    Bookcase(BookcaseParams),
    CubeShelf(CubeShelfParams),
    Table(TableParams),
    Desk(DeskParams),
    Bed(BedParams),
    Sofa(SofaParams),
    Chair(ChairParams),
    Bench(BenchParams),
    Stool(StoolParams),
    Ottoman(OttomanParams),
    Rug(RugParams),
    Curtain(CurtainParams),
    WallDecor(WallDecorParams),
    LightSwitch(LightSwitchParams),
    Receptacle(ReceptacleParams),
    KitchenCabinet(KitchenCabinetParams),
    CornerCabinet(CornerCabinetParams),
    Countertop(CountertopParams),
    KitchenSink(KitchenSinkParams),
}

/// Versioned parametric furniture specification stored inside `AssetSource::Parametric`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricAsset {
    /// Generator behavior revision. Preserving revision ensures older plans keep
    /// exact geometry even if future revisions tune automatic heuristics.
    pub revision: u32,
    /// Optional UI preset hint (e.g., `"double-wardrobe"`). Never functional:
    /// geometry is derived strictly from `revision` and `kind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(flatten)]
    pub kind: ParametricKind,
}

impl ParametricAsset {
    /// Constructs a revision-1 wardrobe specification.
    pub fn wardrobe(params: WardrobeParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Wardrobe(params),
        }
    }

    pub fn sideboard(params: SideboardParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Sideboard(params),
        }
    }

    pub fn dresser(params: DresserParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Dresser(params),
        }
    }

    pub fn nightstand(params: NightstandParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Nightstand(params),
        }
    }

    pub fn bookcase(params: BookcaseParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Bookcase(params),
        }
    }

    pub fn cube_shelf(params: CubeShelfParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::CubeShelf(params),
        }
    }

    pub fn table(params: TableParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Table(params),
        }
    }

    pub fn desk(params: DeskParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Desk(params),
        }
    }

    pub fn bed(params: BedParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Bed(params),
        }
    }

    pub fn sofa(params: SofaParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Sofa(params),
        }
    }

    pub fn chair(params: ChairParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Chair(params),
        }
    }

    pub fn bench(params: BenchParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Bench(params),
        }
    }

    pub fn stool(params: StoolParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Stool(params),
        }
    }

    pub fn ottoman(params: OttomanParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Ottoman(params),
        }
    }

    pub fn rug(params: RugParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Rug(params),
        }
    }

    pub fn curtain(params: CurtainParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Curtain(params),
        }
    }

    pub fn wall_decor(params: WallDecorParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::WallDecor(params),
        }
    }

    pub fn light_switch(params: LightSwitchParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::LightSwitch(params),
        }
    }

    pub fn receptacle(params: ReceptacleParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Receptacle(params),
        }
    }

    pub fn kitchen_cabinet(params: KitchenCabinetParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::KitchenCabinet(params),
        }
    }

    pub fn corner_cabinet(params: CornerCabinetParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::CornerCabinet(params),
        }
    }

    pub fn countertop(params: CountertopParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::Countertop(params),
        }
    }

    pub fn kitchen_sink(params: KitchenSinkParams, preset: Option<String>) -> Self {
        Self {
            revision: PARAMETRIC_REVISION_V1,
            preset,
            kind: ParametricKind::KitchenSink(params),
        }
    }

    /// Creates a parametric specification from a canonical archetype token and
    /// optional preset slug, returning sensible homeowner defaults.
    pub fn from_archetype(archetype: &str, preset: Option<&str>) -> Option<Self> {
        match archetype {
            "wardrobe" => {
                let mut params = WardrobeParams::default();
                let preset_id = match preset {
                    Some("single-wardrobe" | "single") => {
                        params.width_mm = 600.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 2000.0;
                        Some("single-wardrobe".to_owned())
                    }
                    Some("double-wardrobe" | "double") => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 2100.0;
                        Some("double-wardrobe".to_owned())
                    }
                    Some("triple-wardrobe" | "triple") => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 2100.0;
                        Some("triple-wardrobe".to_owned())
                    }
                    Some("low-wardrobe" | "low") => {
                        params.width_mm = 1000.0;
                        params.depth_mm = 550.0;
                        params.height_mm = 1500.0;
                        Some("low-wardrobe".to_owned())
                    }
                    Some("sliding-wardrobe" | "sliding") => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 620.0;
                        params.height_mm = 2150.0;
                        params.door_mechanism = DoorMechanism::Sliding;
                        params.handle_style = HandleStyle::Recessed;
                        Some("sliding-wardrobe".to_owned())
                    }
                    None => Some("double-wardrobe".to_owned()),
                    Some(_) => return None,
                };
                Some(Self::wardrobe(params, preset_id))
            }
            "sideboard" => {
                let mut params = SideboardParams::default();
                let preset_id = match preset {
                    Some("compact-sideboard" | "compact") => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 420.0;
                        params.height_mm = 800.0;
                        params.layout = SideboardLayout::Doors;
                        Some("compact-sideboard".to_owned())
                    }
                    Some("wide-sideboard" | "wide") | None => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 450.0;
                        params.height_mm = 850.0;
                        params.layout = SideboardLayout::DrawersAndDoors;
                        Some("wide-sideboard".to_owned())
                    }
                    Some("compact-tv-stand" | "tv-compact") => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 400.0;
                        params.height_mm = 450.0;
                        params.layout = SideboardLayout::CenterOpen;
                        params.front_style = FrontStyle::Flat;
                        Some("compact-tv-stand".to_owned())
                    }
                    Some("wide-tv-stand" | "tv-wide") => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 450.0;
                        params.height_mm = 500.0;
                        params.layout = SideboardLayout::CenterOpen;
                        params.front_style = FrontStyle::Flat;
                        Some("wide-tv-stand".to_owned())
                    }
                    Some("shoe-cabinet" | "shoe") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 250.0;
                        params.height_mm = 1000.0;
                        params.layout = SideboardLayout::DrawersAndDoors;
                        params.base_style = BaseStyle::Plinth;
                        Some("shoe-cabinet".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::sideboard(params, preset_id))
            }
            "dresser" => {
                let mut params = DresserParams::default();
                let preset_id = match preset {
                    Some("three-drawer-dresser" | "standard") | None => {
                        params.width_mm = 900.0;
                        params.depth_mm = 450.0;
                        params.height_mm = 800.0;
                        Some("three-drawer-dresser".to_owned())
                    }
                    Some("wide-dresser" | "wide") => {
                        params.width_mm = 1400.0;
                        params.depth_mm = 450.0;
                        params.height_mm = 850.0;
                        Some("wide-dresser".to_owned())
                    }
                    Some("tall-drawer-chest" | "tall") => {
                        params.width_mm = 650.0;
                        params.depth_mm = 450.0;
                        params.height_mm = 1200.0;
                        Some("tall-drawer-chest".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::dresser(params, preset_id))
            }
            "nightstand" => {
                let mut params = NightstandParams::default();
                let preset_id = match preset {
                    Some("small-nightstand" | "small") | None => {
                        params.width_mm = 400.0;
                        params.depth_mm = 350.0;
                        params.height_mm = 500.0;
                        params.open_shelf = true;
                        Some("small-nightstand".to_owned())
                    }
                    Some("wide-nightstand" | "wide") => {
                        params.width_mm = 550.0;
                        params.depth_mm = 400.0;
                        params.height_mm = 550.0;
                        params.open_shelf = false;
                        Some("wide-nightstand".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::nightstand(params, preset_id))
            }
            "bookcase" => {
                let mut params = BookcaseParams::default();
                let preset_id = match preset {
                    Some("two-shelf-bookcase" | "two-shelf") => {
                        params.width_mm = 700.0;
                        params.depth_mm = 300.0;
                        params.height_mm = 800.0;
                        Some("two-shelf-bookcase".to_owned())
                    }
                    Some("three-shelf-bookcase" | "three-shelf") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 300.0;
                        params.height_mm = 1200.0;
                        Some("three-shelf-bookcase".to_owned())
                    }
                    Some("tall-bookcase" | "tall") | None => {
                        params.width_mm = 800.0;
                        params.depth_mm = 320.0;
                        params.height_mm = 2000.0;
                        Some("tall-bookcase".to_owned())
                    }
                    Some("low-bookcase" | "low") => {
                        params.width_mm = 1400.0;
                        params.depth_mm = 300.0;
                        params.height_mm = 750.0;
                        Some("low-bookcase".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::bookcase(params, preset_id))
            }
            "cube-shelf" => {
                let mut params = CubeShelfParams::default();
                let preset_id = match preset {
                    Some("four-cube-shelf" | "four-cube") => {
                        params.width_mm = 760.0;
                        params.depth_mm = 360.0;
                        params.height_mm = 760.0;
                        Some("four-cube-shelf".to_owned())
                    }
                    Some("six-cube-shelf" | "six-cube") | None => {
                        params.width_mm = 1100.0;
                        params.depth_mm = 360.0;
                        params.height_mm = 760.0;
                        Some("six-cube-shelf".to_owned())
                    }
                    Some("eight-cube-shelf" | "eight-cube") => {
                        params.width_mm = 1470.0;
                        params.depth_mm = 390.0;
                        params.height_mm = 770.0;
                        Some("eight-cube-shelf".to_owned())
                    }
                    Some("tall-cube-shelf" | "tall-cube") => {
                        params.width_mm = 770.0;
                        params.depth_mm = 390.0;
                        params.height_mm = 1470.0;
                        Some("tall-cube-shelf".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::cube_shelf(params, preset_id))
            }
            "table" => {
                let mut params = TableParams::default();
                let preset_id = match preset {
                    Some("small-dining-table") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 700.0;
                        params.height_mm = 750.0;
                        Some("small-dining-table".to_owned())
                    }
                    Some("four-person-table" | "dining") | None => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 800.0;
                        params.height_mm = 750.0;
                        Some("four-person-table".to_owned())
                    }
                    Some("six-person-table") => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 900.0;
                        params.height_mm = 750.0;
                        Some("six-person-table".to_owned())
                    }
                    Some("eight-person-table") => {
                        params.width_mm = 2400.0;
                        params.depth_mm = 1000.0;
                        params.height_mm = 750.0;
                        params.leg_style = TableLegStyle::Trestle;
                        Some("eight-person-table".to_owned())
                    }
                    Some("round-dining-table" | "round") => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 1200.0;
                        params.height_mm = 750.0;
                        params.shape = FootprintShape::Round;
                        params.leg_style = TableLegStyle::Pedestal;
                        Some("round-dining-table".to_owned())
                    }
                    Some("counter-table") => {
                        params.width_mm = 1400.0;
                        params.depth_mm = 700.0;
                        params.height_mm = 950.0;
                        Some("counter-table".to_owned())
                    }
                    Some("coffee-table" | "coffee") => {
                        params.width_mm = 1100.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 420.0;
                        params.lower_shelf = true;
                        Some("coffee-table".to_owned())
                    }
                    Some("square-coffee-table") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 800.0;
                        params.height_mm = 400.0;
                        params.lower_shelf = true;
                        Some("square-coffee-table".to_owned())
                    }
                    Some("low-coffee-table") => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 650.0;
                        params.height_mm = 300.0;
                        params.lower_shelf = true;
                        Some("low-coffee-table".to_owned())
                    }
                    Some("side-table") => {
                        params.width_mm = 450.0;
                        params.depth_mm = 450.0;
                        params.height_mm = 520.0;
                        params.shape = FootprintShape::Round;
                        params.lower_shelf = true;
                        Some("side-table".to_owned())
                    }
                    Some("tall-side-table") => {
                        params.width_mm = 400.0;
                        params.depth_mm = 400.0;
                        params.height_mm = 650.0;
                        params.shape = FootprintShape::Round;
                        params.lower_shelf = true;
                        Some("tall-side-table".to_owned())
                    }
                    Some("console-table") => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 350.0;
                        params.height_mm = 800.0;
                        params.lower_shelf = true;
                        Some("console-table".to_owned())
                    }
                    Some("narrow-console") => {
                        params.width_mm = 900.0;
                        params.depth_mm = 280.0;
                        params.height_mm = 750.0;
                        params.lower_shelf = true;
                        Some("narrow-console".to_owned())
                    }
                    Some("child-table") => {
                        params.width_mm = 700.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 500.0;
                        Some("child-table".to_owned())
                    }
                    Some("utility-table") => {
                        params.width_mm = 1500.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 740.0;
                        params.leg_style = TableLegStyle::Straight;
                        Some("utility-table".to_owned())
                    }
                    Some("large-work-table") => {
                        params.width_mm = 2000.0;
                        params.depth_mm = 900.0;
                        params.height_mm = 760.0;
                        params.leg_style = TableLegStyle::Straight;
                        Some("large-work-table".to_owned())
                    }
                    Some("meeting-table") => {
                        params.width_mm = 2200.0;
                        params.depth_mm = 1000.0;
                        params.height_mm = 740.0;
                        params.leg_style = TableLegStyle::Trestle;
                        Some("meeting-table".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::table(params, preset_id))
            }
            "desk" => {
                let mut params = DeskParams::default();
                let preset_id = match preset {
                    Some("compact-desk" | "compact") => {
                        params.width_mm = 900.0;
                        params.depth_mm = 500.0;
                        params.height_mm = 740.0;
                        Some("compact-desk".to_owned())
                    }
                    Some("standard-desk" | "standard") | None => {
                        params.width_mm = 1200.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 740.0;
                        params.pedestal_drawers = true;
                        Some("standard-desk".to_owned())
                    }
                    Some("wide-desk" | "wide") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 750.0;
                        params.height_mm = 750.0;
                        params.pedestal_drawers = true;
                        Some("wide-desk".to_owned())
                    }
                    Some("left-corner-desk" | "left-l") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 1200.0;
                        params.height_mm = 750.0;
                        params.style = DeskStyle::LReturn;
                        params.handing = Handing::Left;
                        params.pedestal_drawers = true;
                        Some("left-corner-desk".to_owned())
                    }
                    Some("right-corner-desk" | "right-l") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 1200.0;
                        params.height_mm = 750.0;
                        params.style = DeskStyle::LReturn;
                        params.handing = Handing::Right;
                        params.pedestal_drawers = true;
                        Some("right-corner-desk".to_owned())
                    }
                    Some("standing-desk" | "standing") => {
                        params.width_mm = 1400.0;
                        params.depth_mm = 700.0;
                        params.height_mm = 1100.0;
                        params.style = DeskStyle::Standing;
                        Some("standing-desk".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::desk(params, preset_id))
            }
            "bed" => {
                let mut params = BedParams::default();
                let preset_id = match preset {
                    Some("child-bed") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 1700.0;
                        params.height_mm = 750.0;
                        Some("child-bed".to_owned())
                    }
                    Some("single-bed" | "single") => {
                        params.width_mm = 950.0;
                        params.depth_mm = 2100.0;
                        params.height_mm = 900.0;
                        Some("single-bed".to_owned())
                    }
                    Some("long-single-bed") => {
                        params.width_mm = 1000.0;
                        params.depth_mm = 2250.0;
                        params.height_mm = 900.0;
                        Some("long-single-bed".to_owned())
                    }
                    Some("double-bed" | "double") => {
                        params.width_mm = 1450.0;
                        params.depth_mm = 2100.0;
                        params.height_mm = 950.0;
                        Some("double-bed".to_owned())
                    }
                    Some("queen-bed" | "queen") | None => {
                        params.width_mm = 1650.0;
                        params.depth_mm = 2150.0;
                        params.height_mm = 1000.0;
                        params.headboard = HeadboardStyle::Upholstered;
                        Some("queen-bed".to_owned())
                    }
                    Some("king-bed" | "king") => {
                        params.width_mm = 1850.0;
                        params.depth_mm = 2150.0;
                        params.height_mm = 1000.0;
                        params.headboard = HeadboardStyle::Upholstered;
                        Some("king-bed".to_owned())
                    }
                    Some("super-king-bed") => {
                        params.width_mm = 2050.0;
                        params.depth_mm = 2150.0;
                        params.height_mm = 1100.0;
                        params.headboard = HeadboardStyle::Upholstered;
                        Some("super-king-bed".to_owned())
                    }
                    Some("daybed") => {
                        params.width_mm = 950.0;
                        params.depth_mm = 2100.0;
                        params.height_mm = 800.0;
                        params.style = BedStyle::Daybed;
                        params.headboard = HeadboardStyle::Slatted;
                        Some("daybed".to_owned())
                    }
                    Some("bunk-bed" | "bunk") => {
                        params.width_mm = 1000.0;
                        params.depth_mm = 2150.0;
                        params.height_mm = 1750.0;
                        params.style = BedStyle::Bunk;
                        params.headboard = HeadboardStyle::Slatted;
                        Some("bunk-bed".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::bed(params, preset_id))
            }
            "sofa" => {
                let mut params = SofaParams::default();
                let preset_id = match preset {
                    Some("compact-loveseat" | "loveseat") => {
                        params.width_mm = 1400.0;
                        params.depth_mm = 800.0;
                        params.height_mm = 800.0;
                        Some("compact-loveseat".to_owned())
                    }
                    Some("two-seat-sofa" | "two-seat") => {
                        params.width_mm = 1700.0;
                        params.depth_mm = 900.0;
                        params.height_mm = 850.0;
                        Some("two-seat-sofa".to_owned())
                    }
                    Some("wide-two-seat-sofa") => {
                        params.width_mm = 1900.0;
                        params.depth_mm = 950.0;
                        params.height_mm = 850.0;
                        params.seats = AutoCount::Fixed(2);
                        Some("wide-two-seat-sofa".to_owned())
                    }
                    Some("three-seat-sofa" | "three-seat") | None => {
                        params.width_mm = 2200.0;
                        params.depth_mm = 900.0;
                        params.height_mm = 850.0;
                        Some("three-seat-sofa".to_owned())
                    }
                    Some("four-seat-sofa" | "four-seat") => {
                        params.width_mm = 2800.0;
                        params.depth_mm = 950.0;
                        params.height_mm = 850.0;
                        Some("four-seat-sofa".to_owned())
                    }
                    Some("high-back-sofa") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 850.0;
                        params.height_mm = 1050.0;
                        Some("high-back-sofa".to_owned())
                    }
                    Some("low-sofa") => {
                        params.width_mm = 2100.0;
                        params.depth_mm = 1000.0;
                        params.height_mm = 650.0;
                        params.base_style = BaseStyle::Plinth;
                        Some("low-sofa".to_owned())
                    }
                    Some("left-sectional") => {
                        params.width_mm = 2600.0;
                        params.depth_mm = 1600.0;
                        params.height_mm = 850.0;
                        params.chaise = ChaiseSide::Left;
                        Some("left-sectional".to_owned())
                    }
                    Some("right-sectional") => {
                        params.width_mm = 2600.0;
                        params.depth_mm = 1600.0;
                        params.height_mm = 850.0;
                        params.chaise = ChaiseSide::Right;
                        Some("right-sectional".to_owned())
                    }
                    Some("chaise-lounge") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 1650.0;
                        params.height_mm = 800.0;
                        params.seats = AutoCount::Fixed(1);
                        params.arm_style = SofaArmStyle::Armless;
                        Some("chaise-lounge".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::sofa(params, preset_id))
            }
            "chair" => {
                let mut params = ChairParams::default();
                let preset_id = match preset {
                    Some("dining-chair" | "dining") | None => {
                        params.width_mm = 450.0;
                        params.depth_mm = 500.0;
                        params.height_mm = 850.0;
                        params.style = ChairStyle::Dining;
                        Some("dining-chair".to_owned())
                    }
                    Some("slat-back-chair") => {
                        params.width_mm = 460.0;
                        params.depth_mm = 520.0;
                        params.height_mm = 900.0;
                        params.style = ChairStyle::SlatBack;
                        Some("slat-back-chair".to_owned())
                    }
                    Some("upholstered-chair") => {
                        params.width_mm = 500.0;
                        params.depth_mm = 550.0;
                        params.height_mm = 880.0;
                        params.style = ChairStyle::Upholstered;
                        Some("upholstered-chair".to_owned())
                    }
                    Some("dining-armchair" | "armchair") => {
                        params.width_mm = 580.0;
                        params.depth_mm = 560.0;
                        params.height_mm = 900.0;
                        params.style = ChairStyle::Armchair;
                        Some("dining-armchair".to_owned())
                    }
                    Some("lounge-chair" | "lounge") => {
                        params.width_mm = 780.0;
                        params.depth_mm = 820.0;
                        params.height_mm = 850.0;
                        params.style = ChairStyle::Lounge;
                        Some("lounge-chair".to_owned())
                    }
                    Some("low-lounge-chair") => {
                        params.width_mm = 720.0;
                        params.depth_mm = 800.0;
                        params.height_mm = 680.0;
                        params.style = ChairStyle::Lounge;
                        Some("low-lounge-chair".to_owned())
                    }
                    Some("bar-chair" | "bar") => {
                        params.width_mm = 440.0;
                        params.depth_mm = 480.0;
                        params.height_mm = 1050.0;
                        params.style = ChairStyle::Bar;
                        Some("bar-chair".to_owned())
                    }
                    Some("desk-chair" | "task") => {
                        params.width_mm = 520.0;
                        params.depth_mm = 550.0;
                        params.height_mm = 900.0;
                        params.style = ChairStyle::Task;
                        Some("desk-chair".to_owned())
                    }
                    Some("task-armchair") => {
                        params.width_mm = 620.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 1000.0;
                        params.style = ChairStyle::Task;
                        Some("task-armchair".to_owned())
                    }
                    Some("visitor-chair") => {
                        params.width_mm = 520.0;
                        params.depth_mm = 570.0;
                        params.height_mm = 800.0;
                        params.style = ChairStyle::SlatBack;
                        Some("visitor-chair".to_owned())
                    }
                    Some("child-chair") => {
                        params.width_mm = 320.0;
                        params.depth_mm = 350.0;
                        params.height_mm = 600.0;
                        params.style = ChairStyle::Dining;
                        Some("child-chair".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::chair(params, preset_id))
            }
            "bench" => {
                let mut params = BenchParams::default();
                let preset_id = match preset {
                    Some("two-seat-bench" | "standard") | None => {
                        params.width_mm = 1100.0;
                        params.depth_mm = 400.0;
                        params.height_mm = 450.0;
                        params.style = BenchStyle::Plain;
                        Some("two-seat-bench".to_owned())
                    }
                    Some("three-seat-bench") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 420.0;
                        params.height_mm = 450.0;
                        params.style = BenchStyle::Plain;
                        Some("three-seat-bench".to_owned())
                    }
                    Some("entry-bench") => {
                        params.width_mm = 1000.0;
                        params.depth_mm = 420.0;
                        params.height_mm = 480.0;
                        params.style = BenchStyle::Upholstered;
                        Some("entry-bench".to_owned())
                    }
                    Some("garden-bench") => {
                        params.width_mm = 1500.0;
                        params.depth_mm = 500.0;
                        params.height_mm = 800.0;
                        params.style = BenchStyle::Backrest;
                        Some("garden-bench".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::bench(params, preset_id))
            }
            "stool" => {
                let mut params = StoolParams::default();
                let preset_id = match preset {
                    Some("kitchen-stool" | "wood") | None => {
                        params.width_mm = 380.0;
                        params.depth_mm = 380.0;
                        params.height_mm = 450.0;
                        params.style = StoolStyle::Wood;
                        Some("kitchen-stool".to_owned())
                    }
                    Some("counter-stool" | "counter") => {
                        params.width_mm = 400.0;
                        params.depth_mm = 400.0;
                        params.height_mm = 650.0;
                        params.style = StoolStyle::Counter;
                        Some("counter-stool".to_owned())
                    }
                    Some("footstool") => {
                        params.width_mm = 450.0;
                        params.depth_mm = 350.0;
                        params.height_mm = 300.0;
                        params.style = StoolStyle::Footstool;
                        Some("footstool".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::stool(params, preset_id))
            }
            "ottoman" => {
                let mut params = OttomanParams::default();
                let preset_id = match preset {
                    Some("square-ottoman" | "square") | None => {
                        params.width_mm = 600.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 420.0;
                        params.shape = FootprintShape::Rectangular;
                        params.tufted = true;
                        Some("square-ottoman".to_owned())
                    }
                    Some("wide-ottoman" | "wide") => {
                        params.width_mm = 1000.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 420.0;
                        params.shape = FootprintShape::Rectangular;
                        params.tufted = true;
                        Some("wide-ottoman".to_owned())
                    }
                    Some("floor-pouf" | "pouf" | "round") => {
                        params.width_mm = 550.0;
                        params.depth_mm = 550.0;
                        params.height_mm = 320.0;
                        params.shape = FootprintShape::Round;
                        params.tufted = false;
                        Some("floor-pouf".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::ottoman(params, preset_id))
            }
            "rug" => {
                let mut params = RugParams::default();
                let preset_id = match preset {
                    Some("rectangular-area-rug" | "standard") | None => {
                        params.width_mm = 2000.0;
                        params.depth_mm = 1400.0;
                        params.height_mm = 12.0;
                        params.shape = FootprintShape::Rectangular;
                        Some("rectangular-area-rug".to_owned())
                    }
                    Some("large-area-rug" | "large") => {
                        params.width_mm = 3000.0;
                        params.depth_mm = 2000.0;
                        params.height_mm = 12.0;
                        params.shape = FootprintShape::Rectangular;
                        Some("large-area-rug".to_owned())
                    }
                    Some("round-area-rug" | "round") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 1600.0;
                        params.height_mm = 12.0;
                        params.shape = FootprintShape::Round;
                        Some("round-area-rug".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::rug(params, preset_id))
            }
            "curtain" => {
                let mut params = CurtainParams::default();
                let preset_id = match preset {
                    Some("window-curtains" | "double") | None => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 120.0;
                        params.height_mm = 2200.0;
                        params.panels = CurtainPanels::Double;
                        Some("window-curtains".to_owned())
                    }
                    Some("single-curtain" | "single") => {
                        params.width_mm = 1100.0;
                        params.depth_mm = 120.0;
                        params.height_mm = 2200.0;
                        params.panels = CurtainPanels::Single;
                        Some("single-curtain".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::curtain(params, preset_id))
            }
            "wall-decor" => {
                let mut params = WallDecorParams::default();
                let preset_id = match preset {
                    Some("framed-wall-art" | "art") | None => {
                        params.width_mm = 800.0;
                        params.depth_mm = 40.0;
                        params.height_mm = 600.0;
                        params.style = WallDecorStyle::FramedArt;
                        params.shape = FootprintShape::Rectangular;
                        Some("framed-wall-art".to_owned())
                    }
                    Some("wall-mirror" | "mirror") => {
                        params.width_mm = 700.0;
                        params.depth_mm = 40.0;
                        params.height_mm = 1000.0;
                        params.style = WallDecorStyle::Mirror;
                        params.shape = FootprintShape::Rectangular;
                        Some("wall-mirror".to_owned())
                    }
                    Some("round-mirror") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 35.0;
                        params.height_mm = 800.0;
                        params.style = WallDecorStyle::Mirror;
                        params.shape = FootprintShape::Round;
                        Some("round-mirror".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::wall_decor(params, preset_id))
            }
            "light-switch" => {
                let mut params = LightSwitchParams::default();
                let preset_id = match preset {
                    Some("decora-light-switch" | "decora") | None => {
                        params.width_mm = 70.0;
                        params.depth_mm = 20.0;
                        params.height_mm = 115.0;
                        params.style = SwitchStyle::Decora;
                        Some("decora-light-switch".to_owned())
                    }
                    Some("us-light-switch" | "toggle") => {
                        params.width_mm = 70.0;
                        params.depth_mm = 24.0;
                        params.height_mm = 115.0;
                        params.style = SwitchStyle::Toggle;
                        Some("us-light-switch".to_owned())
                    }
                    Some("eu-light-switch" | "eu") => {
                        params.width_mm = 86.0;
                        params.depth_mm = 22.0;
                        params.height_mm = 86.0;
                        params.style = SwitchStyle::EuRocker;
                        Some("eu-light-switch".to_owned())
                    }
                    Some("dimmer-switch" | "dimmer") => {
                        params.width_mm = 70.0;
                        params.depth_mm = 24.0;
                        params.height_mm = 115.0;
                        params.style = SwitchStyle::Dimmer;
                        Some("dimmer-switch".to_owned())
                    }
                    Some("double-light-switch" | "double") => {
                        params.width_mm = 115.0;
                        params.depth_mm = 20.0;
                        params.height_mm = 115.0;
                        params.style = SwitchStyle::Decora;
                        params.gangs = AutoCount::Fixed(2);
                        Some("double-light-switch".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::light_switch(params, preset_id))
            }
            "receptacle" => {
                let mut params = ReceptacleParams::default();
                let preset_id = match preset {
                    Some("us-duplex-receptacle" | "duplex" | "standard") | None => {
                        params.width_mm = 70.0;
                        params.depth_mm = 18.0;
                        params.height_mm = 115.0;
                        params.style = ReceptacleStyle::DuplexNa;
                        Some("us-duplex-receptacle".to_owned())
                    }
                    Some("gfci-receptacle" | "gfci") => {
                        params.width_mm = 70.0;
                        params.depth_mm = 20.0;
                        params.height_mm = 115.0;
                        params.style = ReceptacleStyle::GfciNa;
                        Some("gfci-receptacle".to_owned())
                    }
                    Some("eu-wall-receptacle" | "eu" | "schuko") => {
                        params.width_mm = 86.0;
                        params.depth_mm = 20.0;
                        params.height_mm = 86.0;
                        params.style = ReceptacleStyle::SchukoEu;
                        Some("eu-wall-receptacle".to_owned())
                    }
                    Some("usb-receptacle" | "usb") => {
                        params.width_mm = 70.0;
                        params.depth_mm = 20.0;
                        params.height_mm = 115.0;
                        params.style = ReceptacleStyle::UsbNa;
                        Some("usb-receptacle".to_owned())
                    }
                    Some("double-receptacle" | "double") => {
                        params.width_mm = 115.0;
                        params.depth_mm = 18.0;
                        params.height_mm = 115.0;
                        params.style = ReceptacleStyle::DuplexNa;
                        params.gangs = AutoCount::Fixed(2);
                        Some("double-receptacle".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::receptacle(params, preset_id))
            }
            "kitchen-cabinet" => {
                let mut params = KitchenCabinetParams::default();
                let preset_id = match preset {
                    Some("kitchen-base-cabinet" | "base") | None => {
                        params.width_mm = 600.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 900.0;
                        params.variant = KitchenCabinetVariant::Base;
                        Some("kitchen-base-cabinet".to_owned())
                    }
                    Some("kitchen-wall-cabinet" | "upper") => {
                        params.width_mm = 800.0;
                        params.depth_mm = 350.0;
                        params.height_mm = 700.0;
                        params.variant = KitchenCabinetVariant::Upper;
                        params.toe_kick_height_mm = 0.0;
                        params.toe_kick_inset_mm = 0.0;
                        Some("kitchen-wall-cabinet".to_owned())
                    }
                    Some("pantry-cabinet" | "tall" | "pantry") => {
                        params.width_mm = 600.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 2100.0;
                        params.variant = KitchenCabinetVariant::Tall;
                        Some("pantry-cabinet".to_owned())
                    }
                    Some("sink-cabinet" | "sink-base") => {
                        params.width_mm = 900.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 900.0;
                        params.variant = KitchenCabinetVariant::SinkBase;
                        params.sink_bowls = Some(SinkBowlConfig::Single);
                        Some("sink-cabinet".to_owned())
                    }
                    Some("kitchen-island" | "island") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 800.0;
                        params.height_mm = 900.0;
                        params.variant = KitchenCabinetVariant::Island;
                        Some("kitchen-island".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::kitchen_cabinet(params, preset_id))
            }
            "corner-cabinet" => {
                let mut params = CornerCabinetParams::default();
                let preset_id = match preset {
                    Some("l-corner-cabinet" | "l-corner" | "left") | None => {
                        params.width_mm = 900.0;
                        params.depth_mm = 900.0;
                        params.height_mm = 900.0;
                        params.style = CornerCabinetStyle::LCorner;
                        params.mount = CornerCabinetMount::Base;
                        params.handing = Handing::Left;
                        Some("l-corner-cabinet".to_owned())
                    }
                    Some("l-corner-cabinet-right" | "right") => {
                        params.width_mm = 900.0;
                        params.depth_mm = 900.0;
                        params.height_mm = 900.0;
                        params.style = CornerCabinetStyle::LCorner;
                        params.mount = CornerCabinetMount::Base;
                        params.handing = Handing::Right;
                        Some("l-corner-cabinet-right".to_owned())
                    }
                    Some("diagonal-corner-cabinet" | "diagonal") => {
                        params.width_mm = 900.0;
                        params.depth_mm = 900.0;
                        params.height_mm = 900.0;
                        params.style = CornerCabinetStyle::Diagonal;
                        params.mount = CornerCabinetMount::Base;
                        params.handing = Handing::Left;
                        Some("diagonal-corner-cabinet".to_owned())
                    }
                    Some("upper-corner-cabinet" | "upper") => {
                        params.width_mm = 600.0;
                        params.depth_mm = 600.0;
                        params.height_mm = 700.0;
                        params.style = CornerCabinetStyle::Diagonal;
                        params.mount = CornerCabinetMount::Upper;
                        params.handing = Handing::Left;
                        params.toe_kick_height_mm = 0.0;
                        params.toe_kick_inset_mm = 0.0;
                        Some("upper-corner-cabinet".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::corner_cabinet(params, preset_id))
            }
            "countertop" => {
                let mut params = CountertopParams::default();
                let preset_id = match preset {
                    Some("straight-countertop" | "straight") | None => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 620.0;
                        params.thickness_mm = 40.0;
                        params.edge_profile = CountertopEdgeProfile::Square;
                        Some("straight-countertop".to_owned())
                    }
                    Some("sink-cutout-countertop" | "sink-cutout") => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 620.0;
                        params.thickness_mm = 40.0;
                        params.edge_profile = CountertopEdgeProfile::Beveled;
                        params.cutouts = vec![CountertopCutout {
                            kind: CutoutKind::Sink,
                            center_x_mm: 0.0,
                            center_y_mm: 0.0,
                            width_mm: 760.0,
                            depth_mm: 450.0,
                            corner_radius_mm: 30.0,
                        }];
                        Some("sink-cutout-countertop".to_owned())
                    }
                    Some("cooktop-cutout-countertop" | "cooktop-cutout") => {
                        params.width_mm = 1800.0;
                        params.depth_mm = 620.0;
                        params.thickness_mm = 40.0;
                        params.edge_profile = CountertopEdgeProfile::Square;
                        params.cutouts = vec![CountertopCutout {
                            kind: CutoutKind::Cooktop,
                            center_x_mm: 0.0,
                            center_y_mm: 0.0,
                            width_mm: 560.0,
                            depth_mm: 490.0,
                            corner_radius_mm: 0.0,
                        }];
                        Some("cooktop-cutout-countertop".to_owned())
                    }
                    Some("island-countertop" | "island") => {
                        params.width_mm = 1600.0;
                        params.depth_mm = 900.0;
                        params.thickness_mm = 40.0;
                        params.edge_profile = CountertopEdgeProfile::Bullnose;
                        Some("island-countertop".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::countertop(params, preset_id))
            }
            "kitchen-sink" => {
                let mut params = KitchenSinkParams::default();
                let preset_id = match preset {
                    Some("single-bowl-sink" | "single") | None => {
                        params.width_mm = 600.0;
                        params.depth_mm = 500.0;
                        params.height_mm = 420.0;
                        params.bowls = SinkBowlConfig::Single;
                        params.mount_style = SinkMountStyle::TopMount;
                        params.faucet_style = FaucetStyle::Gooseneck;
                        Some("single-bowl-sink".to_owned())
                    }
                    Some("double-bowl-sink" | "double") => {
                        params.width_mm = 860.0;
                        params.depth_mm = 500.0;
                        params.height_mm = 450.0;
                        params.bowls = SinkBowlConfig::Double;
                        params.mount_style = SinkMountStyle::TopMount;
                        params.faucet_style = FaucetStyle::Gooseneck;
                        Some("double-bowl-sink".to_owned())
                    }
                    Some("undermount-sink" | "undermount") => {
                        params.width_mm = 760.0;
                        params.depth_mm = 480.0;
                        params.height_mm = 420.0;
                        params.bowls = SinkBowlConfig::Single;
                        params.mount_style = SinkMountStyle::Undermount;
                        params.faucet_style = FaucetStyle::Gooseneck;
                        Some("undermount-sink".to_owned())
                    }
                    Some("farmhouse-sink" | "apron") => {
                        params.width_mm = 840.0;
                        params.depth_mm = 520.0;
                        params.height_mm = 450.0;
                        params.bowls = SinkBowlConfig::Single;
                        params.mount_style = SinkMountStyle::ApronFront;
                        params.faucet_style = FaucetStyle::Gooseneck;
                        Some("farmhouse-sink".to_owned())
                    }
                    Some(_) => return None,
                };
                Some(Self::kitchen_sink(params, preset_id))
            }
            _ => None,
        }
    }

    fn legacy_base_spec(catalog_id: &str) -> Option<Self> {
        match catalog_id {
            // Storage (20)
            "single-wardrobe" | "double-wardrobe" | "triple-wardrobe" | "low-wardrobe" => {
                Self::from_archetype("wardrobe", Some(catalog_id))
            }
            "compact-sideboard" | "wide-sideboard" | "shoe-cabinet" | "compact-tv-stand"
            | "wide-tv-stand" => Self::from_archetype("sideboard", Some(catalog_id)),
            "three-drawer-dresser" | "wide-dresser" | "tall-drawer-chest" => {
                Self::from_archetype("dresser", Some(catalog_id))
            }
            "small-nightstand" | "wide-nightstand" => {
                Self::from_archetype("nightstand", Some(catalog_id))
            }
            "two-shelf-bookcase" | "three-shelf-bookcase" | "tall-bookcase" | "low-bookcase" => {
                Self::from_archetype("bookcase", Some(catalog_id))
            }
            "four-cube-shelf" | "six-cube-shelf" => {
                Self::from_archetype("cube-shelf", Some(catalog_id))
            }
            // Tables (16)
            "small-dining-table"
            | "four-person-table"
            | "six-person-table"
            | "eight-person-table"
            | "counter-table"
            | "coffee-table"
            | "square-coffee-table"
            | "low-coffee-table"
            | "side-table"
            | "tall-side-table"
            | "console-table"
            | "narrow-console"
            | "child-table"
            | "utility-table"
            | "large-work-table"
            | "meeting-table" => Self::from_archetype("table", Some(catalog_id)),
            // Desks (6)
            "compact-desk" | "standard-desk" | "wide-desk" | "left-corner-desk"
            | "right-corner-desk" | "standing-desk" => {
                Self::from_archetype("desk", Some(catalog_id))
            }
            // Beds (9; crib remains static)
            "child-bed" | "single-bed" | "long-single-bed" | "double-bed" | "queen-bed"
            | "king-bed" | "super-king-bed" | "daybed" | "bunk-bed" => {
                Self::from_archetype("bed", Some(catalog_id))
            }
            // Sofas & sectionals (10)
            "compact-loveseat" | "two-seat-sofa" | "wide-two-seat-sofa" | "three-seat-sofa"
            | "four-seat-sofa" | "high-back-sofa" | "low-sofa" | "left-sectional"
            | "right-sectional" | "chaise-lounge" => Self::from_archetype("sofa", Some(catalog_id)),
            // Seating: chairs, benches, stools, ottomans (21)
            "dining-chair" | "slat-back-chair" | "upholstered-chair" | "dining-armchair"
            | "lounge-chair" | "low-lounge-chair" | "bar-chair" | "desk-chair"
            | "task-armchair" | "visitor-chair" | "child-chair" => {
                Self::from_archetype("chair", Some(catalog_id))
            }
            "two-seat-bench" | "three-seat-bench" | "entry-bench" | "garden-bench" => {
                Self::from_archetype("bench", Some(catalog_id))
            }
            "kitchen-stool" | "counter-stool" | "footstool" => {
                Self::from_archetype("stool", Some(catalog_id))
            }
            "square-ottoman" | "wide-ottoman" | "floor-pouf" => {
                Self::from_archetype("ottoman", Some(catalog_id))
            }
            // Rugs, curtains, wall decor (6)
            "rectangular-area-rug" | "large-area-rug" | "round-area-rug" => {
                Self::from_archetype("rug", Some(catalog_id))
            }
            "window-curtains" => Self::from_archetype("curtain", Some(catalog_id)),
            "wall-mirror" | "framed-wall-art" => {
                Self::from_archetype("wall-decor", Some(catalog_id))
            }
            // Electrical wall switches & receptacles (6)
            "decora-light-switch" | "us-light-switch" | "eu-light-switch" => {
                Self::from_archetype("light-switch", Some(catalog_id))
            }
            "us-duplex-receptacle" | "gfci-receptacle" | "eu-wall-receptacle" => {
                Self::from_archetype("receptacle", Some(catalog_id))
            }
            // Kitchen cabinetry (5)
            "kitchen-base-cabinet"
            | "kitchen-wall-cabinet"
            | "pantry-cabinet"
            | "sink-cabinet"
            | "kitchen-island" => Self::from_archetype("kitchen-cabinet", Some(catalog_id)),
            _ => None,
        }
    }

    /// Maps a legacy first-party `catalog/v1` slug to its parametric equivalent,
    /// optionally clamping override exterior dimensions into the archetype range.
    pub fn from_legacy_catalog_id(
        catalog_id: &str,
        measured_dims_mm: Option<[f64; 3]>,
    ) -> Option<Self> {
        let mut spec = Self::legacy_base_spec(catalog_id)?;
        if let Some([w, d, h]) = measured_dims_mm {
            let (wr, dr, hr) = spec.dimensions_bounds_mm();
            let clamped = [
                w.clamp(wr[0], wr[1]),
                d.clamp(dr[0], dr[1]),
                h.clamp(hr[0], hr[1]),
            ];
            let prior = spec.dimensions_mm();
            if (clamped[0] - prior[0]).abs() > 1e-6
                || (clamped[1] - prior[1]).abs() > 1e-6
                || (clamped[2] - prior[2]).abs() > 1e-6
            {
                spec.set_dimensions_mm(clamped[0], clamped[1], clamped[2]);
                spec.preset = None;
            }
            if let ParametricKind::Sofa(ref mut s) = spec.kind {
                s.seats = AutoCount::Auto;
            }
            if let ParametricKind::Desk(ref mut d) = spec.kind {
                if d.style == DeskStyle::Straight && d.width_mm < 900.0 {
                    d.pedestal_drawers = false;
                }
            }
            if let ParametricKind::LightSwitch(ref mut s) = spec.kind {
                s.gangs = AutoCount::Auto;
            }
            if let ParametricKind::Receptacle(ref mut r) = spec.kind {
                r.gangs = AutoCount::Auto;
            }
        }
        spec.validate().ok()?;
        Some(spec)
    }

    /// Maps a legacy first-party `catalog/v1` slug to a parametric specification
    /// at **exact** measured dimensions without silently clamping or distorting
    /// scan measurements. Returns `None` if `catalog_id` is unrecognized or if
    /// the measured extents lie outside the archetype's valid structural bounds.
    pub fn from_legacy_catalog_id_exact(
        catalog_id: &str,
        measured_dims_mm: [f64; 3],
    ) -> Option<Self> {
        if !measured_dims_mm
            .iter()
            .all(|v| v.is_finite() && *v > 0.0 && *v <= crate::DIMENSION_CAP_MM)
        {
            return None;
        }
        let mut spec = Self::legacy_base_spec(catalog_id)?;
        let prior = spec.dimensions_mm();
        spec.set_dimensions_mm(
            measured_dims_mm[0],
            measured_dims_mm[1],
            measured_dims_mm[2],
        );
        if measured_dims_mm != prior {
            spec.preset = None;
            if let ParametricKind::Sofa(ref mut s) = spec.kind {
                s.seats = AutoCount::Auto;
            }
            if let ParametricKind::Desk(ref mut d) = spec.kind {
                if d.style == DeskStyle::Straight && d.width_mm < 900.0 {
                    d.pedestal_drawers = false;
                }
            }
            if let ParametricKind::LightSwitch(ref mut s) = spec.kind {
                s.gangs = AutoCount::Auto;
            }
            if let ParametricKind::Receptacle(ref mut r) = spec.kind {
                r.gangs = AutoCount::Auto;
            }
        }
        spec.validate().ok()?;
        Some(spec)
    }

    /// Stable archetype identifier token.
    pub fn archetype_id(&self) -> &'static str {
        match &self.kind {
            ParametricKind::Wardrobe(_) => "wardrobe",
            ParametricKind::Sideboard(_) => "sideboard",
            ParametricKind::Dresser(_) => "dresser",
            ParametricKind::Nightstand(_) => "nightstand",
            ParametricKind::Bookcase(_) => "bookcase",
            ParametricKind::CubeShelf(_) => "cube-shelf",
            ParametricKind::Table(_) => "table",
            ParametricKind::Desk(_) => "desk",
            ParametricKind::Bed(_) => "bed",
            ParametricKind::Sofa(_) => "sofa",
            ParametricKind::Chair(_) => "chair",
            ParametricKind::Bench(_) => "bench",
            ParametricKind::Stool(_) => "stool",
            ParametricKind::Ottoman(_) => "ottoman",
            ParametricKind::Rug(_) => "rug",
            ParametricKind::Curtain(_) => "curtain",
            ParametricKind::WallDecor(_) => "wall-decor",
            ParametricKind::LightSwitch(_) => "light-switch",
            ParametricKind::Receptacle(_) => "receptacle",
            ParametricKind::KitchenCabinet(_) => "kitchen-cabinet",
            ParametricKind::CornerCabinet(_) => "corner-cabinet",
            ParametricKind::Countertop(_) => "countertop",
            ParametricKind::KitchenSink(_) => "kitchen-sink",
        }
    }

    /// Default human-readable display name for newly placed instances.
    pub fn default_display_name(&self) -> &'static str {
        match &self.kind {
            ParametricKind::Wardrobe(_) => "Wardrobe",
            ParametricKind::Sideboard(s) => match s.layout {
                SideboardLayout::CenterOpen => "TV Unit",
                _ => "Sideboard",
            },
            ParametricKind::Dresser(_) => "Dresser",
            ParametricKind::Nightstand(_) => "Nightstand",
            ParametricKind::Bookcase(_) => "Bookcase",
            ParametricKind::CubeShelf(_) => "Cube Shelf",
            ParametricKind::Table(t) => {
                if t.height_mm <= 480.0 {
                    "Coffee Table"
                } else if t.depth_mm <= 400.0 && t.width_mm >= 700.0 {
                    "Console Table"
                } else {
                    "Table"
                }
            }
            ParametricKind::Desk(d) => match d.style {
                DeskStyle::Standing => "Standing Desk",
                DeskStyle::LReturn => "Corner Desk",
                DeskStyle::Straight => "Desk",
            },
            ParametricKind::Bed(b) => match b.style {
                BedStyle::Bunk => "Bunk Bed",
                BedStyle::Daybed => "Daybed",
                BedStyle::Standard => "Bed",
            },
            ParametricKind::Sofa(s) => match s.chaise {
                ChaiseSide::None => "Sofa",
                ChaiseSide::Left | ChaiseSide::Right => "Sectional Sofa",
            },
            ParametricKind::Chair(c) => match c.style {
                ChairStyle::Lounge => "Lounge Chair",
                ChairStyle::Armchair => "Armchair",
                ChairStyle::Bar => "Bar Chair",
                ChairStyle::Task => "Desk Chair",
                _ => "Chair",
            },
            ParametricKind::Bench(_) => "Bench",
            ParametricKind::Stool(s) => match s.style {
                StoolStyle::Footstool => "Footstool",
                StoolStyle::Counter => "Counter Stool",
                StoolStyle::Wood => "Stool",
            },
            ParametricKind::Ottoman(o) => match o.shape {
                FootprintShape::Round => "Pouf",
                FootprintShape::Rectangular => "Ottoman",
            },
            ParametricKind::Rug(_) => "Area Rug",
            ParametricKind::Curtain(_) => "Curtains",
            ParametricKind::WallDecor(w) => match w.style {
                WallDecorStyle::Mirror => "Wall Mirror",
                WallDecorStyle::FramedArt => "Wall Art",
            },
            ParametricKind::LightSwitch(s) => match s.style {
                SwitchStyle::Dimmer => "Dimmer Switch",
                _ => "Light Switch",
            },
            ParametricKind::Receptacle(r) => match r.style {
                ReceptacleStyle::GfciNa => "GFCI Receptacle",
                ReceptacleStyle::UsbNa => "USB Receptacle",
                _ => "Receptacle",
            },
            ParametricKind::KitchenCabinet(k) => match k.variant {
                KitchenCabinetVariant::Base => "Kitchen Base Cabinet",
                KitchenCabinetVariant::Upper => "Kitchen Wall Cabinet",
                KitchenCabinetVariant::Tall => "Tall Pantry Cabinet",
                KitchenCabinetVariant::SinkBase => "Kitchen Sink Cabinet",
                KitchenCabinetVariant::Island => "Kitchen Island",
            },
            ParametricKind::CornerCabinet(c) => match (c.mount, c.style) {
                (CornerCabinetMount::Upper, _) => "Upper Corner Cabinet",
                (_, CornerCabinetStyle::Diagonal) => "Diagonal Corner Cabinet",
                (_, CornerCabinetStyle::LCorner) => "Corner Cabinet",
            },
            ParametricKind::Countertop(_) => "Countertop",
            ParametricKind::KitchenSink(s) => match s.bowls {
                SinkBowlConfig::Double => "Double Kitchen Sink",
                SinkBowlConfig::Single => "Kitchen Sink",
            },
        }
    }

    /// Default semantic [`AssetRole`] for 2D layers and symbols.
    pub fn default_role(&self) -> AssetRole {
        match &self.kind {
            ParametricKind::Rug(_) => AssetRole::Rug,
            ParametricKind::Curtain(_) => AssetRole::Curtain,
            ParametricKind::WallDecor(_) => AssetRole::Decor,
            ParametricKind::LightSwitch(_) => AssetRole::Switch,
            ParametricKind::Receptacle(_) => AssetRole::Receptacle,
            _ => AssetRole::Furniture,
        }
    }

    /// Default authoritative [`AssetAttachment`].
    pub fn default_attachment(&self) -> AssetAttachment {
        match &self.kind {
            ParametricKind::Rug(r) => AssetAttachment::FloorSurface {
                thickness_mm: r.height_mm.clamp(5.0, 40.0),
            },
            _ => AssetAttachment::Floor,
        }
    }

    /// Suggested default wall-mount elevation in mm when placing near a wall
    /// (used by curtains, wall decor, light switches, and receptacles).
    pub fn default_wall_elevation_mm(&self) -> Option<f64> {
        match &self.kind {
            ParametricKind::Curtain(_) => Some(100.0),
            ParametricKind::WallDecor(w) => match w.style {
                WallDecorStyle::Mirror => Some(1200.0),
                WallDecorStyle::FramedArt => Some(1450.0),
            },
            ParametricKind::LightSwitch(s) => match s.style {
                SwitchStyle::EuRocker => Some(1100.0),
                _ => Some(1150.0),
            },
            ParametricKind::Receptacle(r) => match r.style {
                ReceptacleStyle::GfciNa => Some(1100.0),
                ReceptacleStyle::SchukoEu => Some(300.0),
                _ => Some(350.0),
            },
            ParametricKind::KitchenCabinet(k) if k.variant == KitchenCabinetVariant::Upper => {
                Some(1450.0)
            }
            ParametricKind::CornerCabinet(c) if c.mount == CornerCabinetMount::Upper => {
                Some(1450.0)
            }
            _ => None,
        }
    }

    /// Authoritative `[width_range, depth_range, height_range]` bounds in mm.
    pub fn dimensions_bounds_mm(&self) -> ([f64; 2], [f64; 2], [f64; 2]) {
        match &self.kind {
            ParametricKind::Wardrobe(_) => (
                [WardrobeParams::MIN_WIDTH_MM, WardrobeParams::MAX_WIDTH_MM],
                [WardrobeParams::MIN_DEPTH_MM, WardrobeParams::MAX_DEPTH_MM],
                [WardrobeParams::MIN_HEIGHT_MM, WardrobeParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Sideboard(_) => (
                [SideboardParams::MIN_WIDTH_MM, SideboardParams::MAX_WIDTH_MM],
                [SideboardParams::MIN_DEPTH_MM, SideboardParams::MAX_DEPTH_MM],
                [
                    SideboardParams::MIN_HEIGHT_MM,
                    SideboardParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::Dresser(_) => (
                [DresserParams::MIN_WIDTH_MM, DresserParams::MAX_WIDTH_MM],
                [DresserParams::MIN_DEPTH_MM, DresserParams::MAX_DEPTH_MM],
                [DresserParams::MIN_HEIGHT_MM, DresserParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Nightstand(_) => (
                [
                    NightstandParams::MIN_WIDTH_MM,
                    NightstandParams::MAX_WIDTH_MM,
                ],
                [
                    NightstandParams::MIN_DEPTH_MM,
                    NightstandParams::MAX_DEPTH_MM,
                ],
                [
                    NightstandParams::MIN_HEIGHT_MM,
                    NightstandParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::Bookcase(_) => (
                [BookcaseParams::MIN_WIDTH_MM, BookcaseParams::MAX_WIDTH_MM],
                [BookcaseParams::MIN_DEPTH_MM, BookcaseParams::MAX_DEPTH_MM],
                [BookcaseParams::MIN_HEIGHT_MM, BookcaseParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::CubeShelf(_) => (
                [CubeShelfParams::MIN_WIDTH_MM, CubeShelfParams::MAX_WIDTH_MM],
                [CubeShelfParams::MIN_DEPTH_MM, CubeShelfParams::MAX_DEPTH_MM],
                [
                    CubeShelfParams::MIN_HEIGHT_MM,
                    CubeShelfParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::Table(_) => (
                [TableParams::MIN_WIDTH_MM, TableParams::MAX_WIDTH_MM],
                [TableParams::MIN_DEPTH_MM, TableParams::MAX_DEPTH_MM],
                [TableParams::MIN_HEIGHT_MM, TableParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Desk(d) => (
                [
                    if d.style == DeskStyle::LReturn {
                        DeskParams::MIN_L_WIDTH_MM
                    } else {
                        DeskParams::MIN_WIDTH_MM
                    },
                    DeskParams::MAX_WIDTH_MM,
                ],
                [
                    if d.style == DeskStyle::LReturn {
                        DeskParams::MIN_L_DEPTH_MM
                    } else {
                        DeskParams::MIN_DEPTH_MM
                    },
                    DeskParams::MAX_DEPTH_MM,
                ],
                [DeskParams::MIN_HEIGHT_MM, DeskParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Bed(b) => (
                [BedParams::MIN_WIDTH_MM, BedParams::MAX_WIDTH_MM],
                [BedParams::MIN_DEPTH_MM, BedParams::MAX_DEPTH_MM],
                [
                    if b.style == BedStyle::Bunk {
                        BedParams::MIN_BUNK_HEIGHT_MM
                    } else {
                        BedParams::MIN_HEIGHT_MM
                    },
                    BedParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::Sofa(s) => (
                [
                    if s.chaise != ChaiseSide::None {
                        SofaParams::MIN_SECTIONAL_WIDTH_MM
                    } else {
                        SofaParams::MIN_WIDTH_MM
                    },
                    SofaParams::MAX_WIDTH_MM,
                ],
                [
                    if s.chaise != ChaiseSide::None {
                        SofaParams::MIN_SECTIONAL_DEPTH_MM
                    } else {
                        SofaParams::MIN_DEPTH_MM
                    },
                    SofaParams::MAX_DEPTH_MM,
                ],
                [SofaParams::MIN_HEIGHT_MM, SofaParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Chair(_) => (
                [ChairParams::MIN_WIDTH_MM, ChairParams::MAX_WIDTH_MM],
                [ChairParams::MIN_DEPTH_MM, ChairParams::MAX_DEPTH_MM],
                [ChairParams::MIN_HEIGHT_MM, ChairParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Bench(_) => (
                [BenchParams::MIN_WIDTH_MM, BenchParams::MAX_WIDTH_MM],
                [BenchParams::MIN_DEPTH_MM, BenchParams::MAX_DEPTH_MM],
                [BenchParams::MIN_HEIGHT_MM, BenchParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Stool(_) => (
                [StoolParams::MIN_WIDTH_MM, StoolParams::MAX_WIDTH_MM],
                [StoolParams::MIN_DEPTH_MM, StoolParams::MAX_DEPTH_MM],
                [StoolParams::MIN_HEIGHT_MM, StoolParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Ottoman(_) => (
                [OttomanParams::MIN_WIDTH_MM, OttomanParams::MAX_WIDTH_MM],
                [OttomanParams::MIN_DEPTH_MM, OttomanParams::MAX_DEPTH_MM],
                [OttomanParams::MIN_HEIGHT_MM, OttomanParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Rug(_) => (
                [RugParams::MIN_WIDTH_MM, RugParams::MAX_WIDTH_MM],
                [RugParams::MIN_DEPTH_MM, RugParams::MAX_DEPTH_MM],
                [RugParams::MIN_HEIGHT_MM, RugParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::Curtain(_) => (
                [CurtainParams::MIN_WIDTH_MM, CurtainParams::MAX_WIDTH_MM],
                [CurtainParams::MIN_DEPTH_MM, CurtainParams::MAX_DEPTH_MM],
                [CurtainParams::MIN_HEIGHT_MM, CurtainParams::MAX_HEIGHT_MM],
            ),
            ParametricKind::WallDecor(_) => (
                [WallDecorParams::MIN_WIDTH_MM, WallDecorParams::MAX_WIDTH_MM],
                [WallDecorParams::MIN_DEPTH_MM, WallDecorParams::MAX_DEPTH_MM],
                [
                    WallDecorParams::MIN_HEIGHT_MM,
                    WallDecorParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::LightSwitch(_) => (
                [
                    LightSwitchParams::MIN_WIDTH_MM,
                    LightSwitchParams::MAX_WIDTH_MM,
                ],
                [
                    LightSwitchParams::MIN_DEPTH_MM,
                    LightSwitchParams::MAX_DEPTH_MM,
                ],
                [
                    LightSwitchParams::MIN_HEIGHT_MM,
                    LightSwitchParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::Receptacle(_) => (
                [
                    ReceptacleParams::MIN_WIDTH_MM,
                    ReceptacleParams::MAX_WIDTH_MM,
                ],
                [
                    ReceptacleParams::MIN_DEPTH_MM,
                    ReceptacleParams::MAX_DEPTH_MM,
                ],
                [
                    ReceptacleParams::MIN_HEIGHT_MM,
                    ReceptacleParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::KitchenCabinet(k) => k.variant_bounds_mm(),
            ParametricKind::CornerCabinet(_) => (
                [
                    CornerCabinetParams::MIN_WIDTH_MM,
                    CornerCabinetParams::MAX_WIDTH_MM,
                ],
                [
                    CornerCabinetParams::MIN_DEPTH_MM,
                    CornerCabinetParams::MAX_DEPTH_MM,
                ],
                [
                    CornerCabinetParams::MIN_HEIGHT_MM,
                    CornerCabinetParams::MAX_HEIGHT_MM,
                ],
            ),
            ParametricKind::Countertop(_) => (
                [
                    CountertopParams::MIN_WIDTH_MM,
                    CountertopParams::MAX_WIDTH_MM,
                ],
                [
                    CountertopParams::MIN_DEPTH_MM,
                    CountertopParams::MAX_DEPTH_MM,
                ],
                [
                    CountertopParams::MIN_THICKNESS_MM,
                    CountertopParams::MAX_THICKNESS_MM,
                ],
            ),
            ParametricKind::KitchenSink(s) => (
                [s.min_width_for_config(), KitchenSinkParams::MAX_WIDTH_MM],
                [
                    KitchenSinkParams::MIN_DEPTH_MM,
                    KitchenSinkParams::MAX_DEPTH_MM,
                ],
                [
                    KitchenSinkParams::MIN_HEIGHT_MM,
                    KitchenSinkParams::MAX_HEIGHT_MM,
                ],
            ),
        }
    }

    /// Overall exterior physical dimensions `[width_mm, depth_mm, height_mm]`.
    pub fn dimensions_mm(&self) -> [f64; 3] {
        match &self.kind {
            ParametricKind::Wardrobe(w) => [w.width_mm, w.depth_mm, w.height_mm],
            ParametricKind::Sideboard(s) => [s.width_mm, s.depth_mm, s.height_mm],
            ParametricKind::Dresser(d) => [d.width_mm, d.depth_mm, d.height_mm],
            ParametricKind::Nightstand(n) => [n.width_mm, n.depth_mm, n.height_mm],
            ParametricKind::Bookcase(b) => [b.width_mm, b.depth_mm, b.height_mm],
            ParametricKind::CubeShelf(c) => [c.width_mm, c.depth_mm, c.height_mm],
            ParametricKind::Table(t) => [t.width_mm, t.depth_mm, t.height_mm],
            ParametricKind::Desk(d) => [d.width_mm, d.depth_mm, d.height_mm],
            ParametricKind::Bed(b) => [b.width_mm, b.depth_mm, b.height_mm],
            ParametricKind::Sofa(s) => [s.width_mm, s.depth_mm, s.height_mm],
            ParametricKind::Chair(c) => [c.width_mm, c.depth_mm, c.height_mm],
            ParametricKind::Bench(b) => [b.width_mm, b.depth_mm, b.height_mm],
            ParametricKind::Stool(s) => [s.width_mm, s.depth_mm, s.height_mm],
            ParametricKind::Ottoman(o) => [o.width_mm, o.depth_mm, o.height_mm],
            ParametricKind::Rug(r) => [r.width_mm, r.depth_mm, r.height_mm],
            ParametricKind::Curtain(c) => [c.width_mm, c.depth_mm, c.height_mm],
            ParametricKind::WallDecor(w) => [w.width_mm, w.depth_mm, w.height_mm],
            ParametricKind::LightSwitch(s) => [s.width_mm, s.depth_mm, s.height_mm],
            ParametricKind::Receptacle(r) => [r.width_mm, r.depth_mm, r.height_mm],
            ParametricKind::KitchenCabinet(k) => [k.width_mm, k.depth_mm, k.height_mm],
            ParametricKind::CornerCabinet(c) => [c.width_mm, c.depth_mm, c.height_mm],
            ParametricKind::Countertop(ct) => [ct.width_mm, ct.depth_mm, ct.thickness_mm],
            ParametricKind::KitchenSink(ks) => [ks.width_mm, ks.depth_mm, ks.height_mm],
        }
    }

    /// Updates overall exterior physical dimensions `[width_mm, depth_mm, height_mm]`.
    pub fn set_dimensions_mm(&mut self, width_mm: f64, depth_mm: f64, height_mm: f64) {
        match &mut self.kind {
            ParametricKind::Wardrobe(w) => {
                w.width_mm = width_mm;
                w.depth_mm = depth_mm;
                w.height_mm = height_mm;
            }
            ParametricKind::Sideboard(s) => {
                s.width_mm = width_mm;
                s.depth_mm = depth_mm;
                s.height_mm = height_mm;
            }
            ParametricKind::Dresser(d) => {
                d.width_mm = width_mm;
                d.depth_mm = depth_mm;
                d.height_mm = height_mm;
            }
            ParametricKind::Nightstand(n) => {
                n.width_mm = width_mm;
                n.depth_mm = depth_mm;
                n.height_mm = height_mm;
            }
            ParametricKind::Bookcase(b) => {
                b.width_mm = width_mm;
                b.depth_mm = depth_mm;
                b.height_mm = height_mm;
            }
            ParametricKind::CubeShelf(c) => {
                c.width_mm = width_mm;
                c.depth_mm = depth_mm;
                c.height_mm = height_mm;
            }
            ParametricKind::Table(t) => {
                t.width_mm = width_mm;
                t.depth_mm = depth_mm;
                t.height_mm = height_mm;
            }
            ParametricKind::Desk(d) => {
                d.width_mm = width_mm;
                d.depth_mm = depth_mm;
                d.height_mm = height_mm;
            }
            ParametricKind::Bed(b) => {
                b.width_mm = width_mm;
                b.depth_mm = depth_mm;
                b.height_mm = height_mm;
            }
            ParametricKind::Sofa(s) => {
                s.width_mm = width_mm;
                s.depth_mm = depth_mm;
                s.height_mm = height_mm;
            }
            ParametricKind::Chair(c) => {
                c.width_mm = width_mm;
                c.depth_mm = depth_mm;
                c.height_mm = height_mm;
            }
            ParametricKind::Bench(b) => {
                b.width_mm = width_mm;
                b.depth_mm = depth_mm;
                b.height_mm = height_mm;
            }
            ParametricKind::Stool(s) => {
                s.width_mm = width_mm;
                s.depth_mm = depth_mm;
                s.height_mm = height_mm;
            }
            ParametricKind::Ottoman(o) => {
                o.width_mm = width_mm;
                o.depth_mm = depth_mm;
                o.height_mm = height_mm;
            }
            ParametricKind::Rug(r) => {
                r.width_mm = width_mm;
                r.depth_mm = depth_mm;
                r.height_mm = height_mm;
            }
            ParametricKind::Curtain(c) => {
                c.width_mm = width_mm;
                c.depth_mm = depth_mm;
                c.height_mm = height_mm;
            }
            ParametricKind::WallDecor(w) => {
                w.width_mm = width_mm;
                w.depth_mm = depth_mm;
                w.height_mm = height_mm;
            }
            ParametricKind::LightSwitch(s) => {
                s.width_mm = width_mm;
                s.depth_mm = depth_mm;
                s.height_mm = height_mm;
            }
            ParametricKind::Receptacle(r) => {
                r.width_mm = width_mm;
                r.depth_mm = depth_mm;
                r.height_mm = height_mm;
            }
            ParametricKind::KitchenCabinet(k) => {
                k.width_mm = width_mm;
                k.depth_mm = depth_mm;
                k.height_mm = height_mm;
            }
            ParametricKind::CornerCabinet(c) => {
                c.width_mm = width_mm;
                c.depth_mm = depth_mm;
                c.height_mm = height_mm;
            }
            ParametricKind::Countertop(ct) => {
                let old_w = ct.width_mm;
                let old_d = ct.depth_mm;
                if let Some(ref mut poly) = ct.outline_mm {
                    if old_w > 1e-6 && old_d > 1e-6 {
                        let sx = width_mm / old_w;
                        let sy = depth_mm / old_d;
                        let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
                        let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
                        for p in poly.iter() {
                            min_x = min_x.min(p[0]);
                            max_x = max_x.max(p[0]);
                            min_y = min_y.min(p[1]);
                            max_y = max_y.max(p[1]);
                        }
                        let cx = 0.5 * (min_x + max_x);
                        let cy = 0.5 * (min_y + max_y);
                        for p in poly.iter_mut() {
                            p[0] = cx + (p[0] - cx) * sx;
                            p[1] = cy + (p[1] - cy) * sy;
                        }
                    }
                }
                ct.width_mm = width_mm;
                ct.depth_mm = depth_mm;
                ct.thickness_mm = height_mm;
            }
            ParametricKind::KitchenSink(ks) => {
                ks.width_mm = width_mm;
                ks.depth_mm = depth_mm;
                ks.height_mm = height_mm;
            }
        }
    }

    /// Exact local 2D footprint box decomposition in plan coordinates (`+X` right,
    /// `+Y` front). Rectangular items return 1 box; L-shaped sectionals and L-return
    /// desks return 2 non-overlapping boxes so clearance queries leave the open
    /// cutout unobstructed.
    pub fn footprint_boxes_local_mm(&self) -> Vec<LocalBoxMm> {
        let [w, d, _] = self.dimensions_mm();
        match &self.kind {
            ParametricKind::Desk(desk) if desk.style == DeskStyle::LReturn => {
                let main_d = desk.resolved_main_depth_mm();
                let wing_w = desk.resolved_return_width_mm();
                let wing_d = (d - main_d).max(1.0);
                let wing_cx = match desk.handing {
                    Handing::Left => -w * 0.5 + wing_w * 0.5,
                    Handing::Right => w * 0.5 - wing_w * 0.5,
                };
                vec![
                    LocalBoxMm {
                        center_mm: [0.0, -d * 0.5 + main_d * 0.5],
                        width_mm: w,
                        depth_mm: main_d,
                    },
                    LocalBoxMm {
                        center_mm: [wing_cx, -d * 0.5 + main_d + wing_d * 0.5],
                        width_mm: wing_w,
                        depth_mm: wing_d,
                    },
                ]
            }
            ParametricKind::Sofa(sofa) if sofa.chaise != ChaiseSide::None => {
                let main_d = sofa.resolved_main_depth_mm();
                let wing_w = sofa.resolved_chaise_width_mm();
                let wing_d = (d - main_d).max(1.0);
                let wing_cx = match sofa.chaise {
                    ChaiseSide::Left => -w * 0.5 + wing_w * 0.5,
                    ChaiseSide::Right => w * 0.5 - wing_w * 0.5,
                    ChaiseSide::None => 0.0,
                };
                vec![
                    LocalBoxMm {
                        center_mm: [0.0, -d * 0.5 + main_d * 0.5],
                        width_mm: w,
                        depth_mm: main_d,
                    },
                    LocalBoxMm {
                        center_mm: [wing_cx, -d * 0.5 + main_d + wing_d * 0.5],
                        width_mm: wing_w,
                        depth_mm: wing_d,
                    },
                ]
            }
            ParametricKind::CornerCabinet(corner)
                if corner.style == CornerCabinetStyle::LCorner =>
            {
                let run_d = corner.resolved_run_depth_mm();
                let wing_d = (d - run_d).max(1.0);
                let wing_cx = match corner.handing {
                    Handing::Left => -w * 0.5 + run_d * 0.5,
                    Handing::Right => w * 0.5 - run_d * 0.5,
                };
                vec![
                    LocalBoxMm {
                        center_mm: [0.0, -d * 0.5 + run_d * 0.5],
                        width_mm: w,
                        depth_mm: run_d,
                    },
                    LocalBoxMm {
                        center_mm: [wing_cx, -d * 0.5 + run_d + wing_d * 0.5],
                        width_mm: run_d,
                        depth_mm: wing_d,
                    },
                ]
            }
            _ => vec![LocalBoxMm {
                center_mm: [0.0, 0.0],
                width_mm: w,
                depth_mm: d,
            }],
        }
    }

    /// True when this item's horizontal 2D plan footprint is circular/elliptical.
    pub fn is_round_horizontal(&self) -> bool {
        match &self.kind {
            ParametricKind::Table(t) => t.shape == FootprintShape::Round,
            ParametricKind::Ottoman(o) => o.shape == FootprintShape::Round,
            ParametricKind::Rug(r) => r.shape == FootprintShape::Round,
            ParametricKind::Stool(s) => s.style != StoolStyle::Footstool,
            _ => false,
        }
    }

    /// Canonical segment count shared by 3D mesh synthesis and 2D plan outlines
    /// for horizontally round/elliptical archetypes (always a multiple of 4).
    pub fn round_footprint_segments(&self) -> usize {
        match &self.kind {
            ParametricKind::Table(t) => match t.detail {
                DetailLevel::Simple => 12,
                DetailLevel::Standard => 16,
                DetailLevel::Detailed => 20,
            },
            ParametricKind::Rug(r) => match r.detail {
                DetailLevel::Simple => 16,
                DetailLevel::Standard => 24,
                DetailLevel::Detailed => 28,
            },
            ParametricKind::Ottoman(_) => 20,
            ParametricKind::Stool(_) => 16,
            _ => 16,
        }
    }

    /// Optional non-rectangular CCW 2D outline polygon in normalized `[-0.5, 0.5]^2`
    /// local plan space (`+Y` = front) for L-shapes and round horizontal furniture.
    pub fn footprint_polygon_normalized(&self) -> Option<Vec<[f64; 2]>> {
        let [w, d, _] = self.dimensions_mm();
        if w <= 1e-6 || d <= 1e-6 {
            return None;
        }
        match &self.kind {
            ParametricKind::Desk(desk) if desk.style == DeskStyle::LReturn => {
                let my = -0.5 + (desk.resolved_main_depth_mm() / d).clamp(0.1, 0.9);
                let wf = (desk.resolved_return_width_mm() / w).clamp(0.1, 0.9);
                Some(l_polygon_normalized(desk.handing, my, wf))
            }
            ParametricKind::Sofa(sofa) if sofa.chaise != ChaiseSide::None => {
                let my = -0.5 + (sofa.resolved_main_depth_mm() / d).clamp(0.1, 0.9);
                let wf = (sofa.resolved_chaise_width_mm() / w).clamp(0.1, 0.9);
                let handing = if sofa.chaise == ChaiseSide::Left {
                    Handing::Left
                } else {
                    Handing::Right
                };
                Some(l_polygon_normalized(handing, my, wf))
            }
            ParametricKind::CornerCabinet(corner) => {
                let run_d = corner.resolved_run_depth_mm();
                let my = -0.5 + (run_d / d).clamp(0.1, 0.9);
                let wf = (run_d / w).clamp(0.1, 0.9);
                match corner.style {
                    CornerCabinetStyle::LCorner => {
                        Some(l_polygon_normalized(corner.handing, my, wf))
                    }
                    CornerCabinetStyle::Diagonal => {
                        Some(diagonal_corner_polygon_normalized(corner.handing, my, wf))
                    }
                }
            }
            ParametricKind::Countertop(ct) if ct.outline_mm.is_some() => {
                let (centered, _) = ct.centered_outline_mm().ok()?;
                Some(centered.into_iter().map(|p| [p[0] / w, p[1] / d]).collect())
            }
            _ if self.is_round_horizontal() => {
                Some(ellipse_polygon_normalized(self.round_footprint_segments()))
            }
            _ => None,
        }
    }

    /// Validates revision, parameter ranges, and structural constraints.
    pub fn validate(&self) -> Result<(), String> {
        if self.revision != PARAMETRIC_REVISION_V1 {
            return Err(format!(
                "unsupported parametric revision {}; supported: {PARAMETRIC_REVISION_V1}",
                self.revision
            ));
        }
        if let Some(ref p) = self.preset {
            if p.len() > crate::DISPLAY_STRING_CAP_BYTES {
                return Err("parametric preset exceeds display string cap".into());
            }
        }
        match &self.kind {
            ParametricKind::Wardrobe(w) => w.validate(),
            ParametricKind::Sideboard(s) => s.validate(),
            ParametricKind::Dresser(d) => d.validate(),
            ParametricKind::Nightstand(n) => n.validate(),
            ParametricKind::Bookcase(b) => b.validate(),
            ParametricKind::CubeShelf(c) => c.validate(),
            ParametricKind::Table(t) => t.validate(),
            ParametricKind::Desk(d) => d.validate(),
            ParametricKind::Bed(b) => b.validate(),
            ParametricKind::Sofa(s) => s.validate(),
            ParametricKind::Chair(c) => c.validate(),
            ParametricKind::Bench(b) => b.validate(),
            ParametricKind::Stool(s) => s.validate(),
            ParametricKind::Ottoman(o) => o.validate(),
            ParametricKind::Rug(r) => r.validate(),
            ParametricKind::Curtain(c) => c.validate(),
            ParametricKind::WallDecor(w) => w.validate(),
            ParametricKind::LightSwitch(s) => s.validate(),
            ParametricKind::Receptacle(r) => r.validate(),
            ParametricKind::KitchenCabinet(k) => k.validate(),
            ParametricKind::CornerCabinet(c) => c.validate(),
            ParametricKind::Countertop(ct) => ct.validate(),
            ParametricKind::KitchenSink(ks) => ks.validate(),
        }
    }

    /// Deterministic, collision-free canonical geometry cache key.
    ///
    /// Depends solely on `revision` and geometry-affecting parameters (never on
    /// `preset`, display name, UUID, or placement), normalizing `-0.0` to `0.0`.
    pub fn geometry_key(&self) -> String {
        match &self.kind {
            ParametricKind::Wardrobe(w) => {
                let doors = match w.doors {
                    AutoCount::Auto => format!("a{}", w.resolved_doors()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                format!(
                    "parametric:v{}:wardrobe:w{}:d{}:h{}:dr={}:m={}:f={}:hd={}:b={}:bd={}:dt={}",
                    self.revision,
                    canon_mm(w.width_mm),
                    canon_mm(w.depth_mm),
                    canon_mm(w.height_mm),
                    doors,
                    w.door_mechanism.as_str(),
                    w.front_style.as_str(),
                    w.handle_style.as_str(),
                    w.base_style.as_str(),
                    w.bottom_drawers,
                    w.detail.as_str(),
                )
            }
            ParametricKind::Sideboard(s) => {
                let bays = match s.bays {
                    AutoCount::Auto => format!("a{}", s.resolved_bays()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                format!(
                    "parametric:v{}:sideboard:w{}:d{}:h{}:by={}:ly={}:f={}:hd={}:b={}:dt={}",
                    self.revision,
                    canon_mm(s.width_mm),
                    canon_mm(s.depth_mm),
                    canon_mm(s.height_mm),
                    bays,
                    s.layout.as_str(),
                    s.front_style.as_str(),
                    s.handle_style.as_str(),
                    s.base_style.as_str(),
                    s.detail.as_str(),
                )
            }
            ParametricKind::Dresser(d) => {
                let rows = match d.rows {
                    AutoCount::Auto => format!("a{}", d.resolved_rows()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                let cols = match d.columns {
                    AutoCount::Auto => format!("a{}", d.resolved_columns()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                format!(
                    "parametric:v{}:dresser:w{}:d{}:h{}:r={}:c={}:f={}:hd={}:b={}:dt={}",
                    self.revision,
                    canon_mm(d.width_mm),
                    canon_mm(d.depth_mm),
                    canon_mm(d.height_mm),
                    rows,
                    cols,
                    d.front_style.as_str(),
                    d.handle_style.as_str(),
                    d.base_style.as_str(),
                    d.detail.as_str(),
                )
            }
            ParametricKind::Nightstand(n) => {
                let drawers = match n.drawers {
                    AutoCount::Auto => format!("a{}", n.resolved_drawers()),
                    AutoCount::Fixed(k) => format!("f{k}"),
                };
                format!(
                    "parametric:v{}:nightstand:w{}:d{}:h{}:dr={}:os={}:f={}:hd={}:b={}:dt={}",
                    self.revision,
                    canon_mm(n.width_mm),
                    canon_mm(n.depth_mm),
                    canon_mm(n.height_mm),
                    drawers,
                    u8::from(n.open_shelf),
                    n.front_style.as_str(),
                    n.handle_style.as_str(),
                    n.base_style.as_str(),
                    n.detail.as_str(),
                )
            }
            ParametricKind::Bookcase(b) => {
                let shelves = match b.shelves {
                    AutoCount::Auto => format!("a{}", b.resolved_shelves()),
                    AutoCount::Fixed(k) => format!("f{k}"),
                };
                let bays = match b.bays {
                    AutoCount::Auto => format!("a{}", b.resolved_bays()),
                    AutoCount::Fixed(k) => format!("f{k}"),
                };
                format!(
                    "parametric:v{}:bookcase:w{}:d{}:h{}:sh={}:by={}:bp={}:b={}:dc={}:dt={}",
                    self.revision,
                    canon_mm(b.width_mm),
                    canon_mm(b.depth_mm),
                    canon_mm(b.height_mm),
                    shelves,
                    bays,
                    u8::from(b.back_panel),
                    b.base_style.as_str(),
                    u8::from(b.decor),
                    b.detail.as_str(),
                )
            }
            ParametricKind::CubeShelf(c) => {
                let cols = match c.columns {
                    AutoCount::Auto => format!("a{}", c.resolved_columns()),
                    AutoCount::Fixed(k) => format!("f{k}"),
                };
                let rows = match c.rows {
                    AutoCount::Auto => format!("a{}", c.resolved_rows()),
                    AutoCount::Fixed(k) => format!("f{k}"),
                };
                format!(
                    "parametric:v{}:cube-shelf:w{}:d{}:h{}:c={}:r={}:bp={}:b={}:dt={}",
                    self.revision,
                    canon_mm(c.width_mm),
                    canon_mm(c.depth_mm),
                    canon_mm(c.height_mm),
                    cols,
                    rows,
                    u8::from(c.back_panel),
                    c.base_style.as_str(),
                    c.detail.as_str(),
                )
            }
            ParametricKind::Table(t) => format!(
                "parametric:v{}:table:w{}:d{}:h{}:sh={}:lg={}:ls={}:dt={}",
                self.revision,
                canon_mm(t.width_mm),
                canon_mm(t.depth_mm),
                canon_mm(t.height_mm),
                t.shape.as_str(),
                t.leg_style.as_str(),
                u8::from(t.lower_shelf),
                t.detail.as_str(),
            ),
            ParametricKind::Desk(d) => format!(
                "parametric:v{}:desk:w{}:d{}:h{}:st={}:hd={}:md={}:rw={}:pd={}:dt={}",
                self.revision,
                canon_mm(d.width_mm),
                canon_mm(d.depth_mm),
                canon_mm(d.height_mm),
                d.style.as_str(),
                d.handing.as_str(),
                canon_mm(d.resolved_main_depth_mm()),
                canon_mm(d.resolved_return_width_mm()),
                u8::from(d.pedestal_drawers),
                d.detail.as_str(),
            ),
            ParametricKind::Bed(b) => format!(
                "parametric:v{}:bed:w{}:d{}:h{}:st={}:hb={}:sd={}:dt={}",
                self.revision,
                canon_mm(b.width_mm),
                canon_mm(b.depth_mm),
                canon_mm(b.height_mm),
                b.style.as_str(),
                b.headboard.as_str(),
                u8::from(b.storage_drawers),
                b.detail.as_str(),
            ),
            ParametricKind::Sofa(s) => {
                let seats = match s.seats {
                    AutoCount::Auto => format!("a{}", s.resolved_seats()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                format!(
                    "parametric:v{}:sofa:w{}:d{}:h{}:st={}:ch={}:md={}:cw={}:ar={}:b={}:dt={}",
                    self.revision,
                    canon_mm(s.width_mm),
                    canon_mm(s.depth_mm),
                    canon_mm(s.height_mm),
                    seats,
                    s.chaise.as_str(),
                    canon_mm(s.resolved_main_depth_mm()),
                    canon_mm(s.resolved_chaise_width_mm()),
                    s.arm_style.as_str(),
                    s.base_style.as_str(),
                    s.detail.as_str(),
                )
            }
            ParametricKind::Chair(c) => format!(
                "parametric:v{}:chair:w{}:d{}:h{}:st={}:dt={}",
                self.revision,
                canon_mm(c.width_mm),
                canon_mm(c.depth_mm),
                canon_mm(c.height_mm),
                c.style.as_str(),
                c.detail.as_str(),
            ),
            ParametricKind::Bench(b) => format!(
                "parametric:v{}:bench:w{}:d{}:h{}:st={}:dt={}",
                self.revision,
                canon_mm(b.width_mm),
                canon_mm(b.depth_mm),
                canon_mm(b.height_mm),
                b.style.as_str(),
                b.detail.as_str(),
            ),
            ParametricKind::Stool(s) => format!(
                "parametric:v{}:stool:w{}:d{}:h{}:st={}:dt={}",
                self.revision,
                canon_mm(s.width_mm),
                canon_mm(s.depth_mm),
                canon_mm(s.height_mm),
                s.style.as_str(),
                s.detail.as_str(),
            ),
            ParametricKind::Ottoman(o) => format!(
                "parametric:v{}:ottoman:w{}:d{}:h{}:sh={}:tf={}:dt={}",
                self.revision,
                canon_mm(o.width_mm),
                canon_mm(o.depth_mm),
                canon_mm(o.height_mm),
                o.shape.as_str(),
                u8::from(o.tufted),
                o.detail.as_str(),
            ),
            ParametricKind::Rug(r) => format!(
                "parametric:v{}:rug:w{}:d{}:h{}:sh={}:bd={}:dt={}",
                self.revision,
                canon_mm(r.width_mm),
                canon_mm(r.depth_mm),
                canon_mm(r.height_mm),
                r.shape.as_str(),
                u8::from(r.border),
                r.detail.as_str(),
            ),
            ParametricKind::Curtain(c) => format!(
                "parametric:v{}:curtain:w{}:d{}:h{}:pn={}:dt={}",
                self.revision,
                canon_mm(c.width_mm),
                canon_mm(c.depth_mm),
                canon_mm(c.height_mm),
                c.panels.as_str(),
                c.detail.as_str(),
            ),
            ParametricKind::WallDecor(w) => format!(
                "parametric:v{}:wall-decor:w{}:d{}:h{}:st={}:sh={}:dt={}",
                self.revision,
                canon_mm(w.width_mm),
                canon_mm(w.depth_mm),
                canon_mm(w.height_mm),
                w.style.as_str(),
                w.shape.as_str(),
                w.detail.as_str(),
            ),
            ParametricKind::LightSwitch(s) => {
                let gangs = match s.gangs {
                    AutoCount::Auto => format!("a{}", s.resolved_gangs()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                format!(
                    "parametric:v{}:light-switch:w{}:d{}:h{}:st={}:gn={}:dt={}",
                    self.revision,
                    canon_mm(s.width_mm),
                    canon_mm(s.depth_mm),
                    canon_mm(s.height_mm),
                    s.style.as_str(),
                    gangs,
                    s.detail.as_str(),
                )
            }
            ParametricKind::Receptacle(r) => {
                let gangs = match r.gangs {
                    AutoCount::Auto => format!("a{}", r.resolved_gangs()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                format!(
                    "parametric:v{}:receptacle:w{}:d{}:h{}:st={}:gn={}:dt={}",
                    self.revision,
                    canon_mm(r.width_mm),
                    canon_mm(r.depth_mm),
                    canon_mm(r.height_mm),
                    r.style.as_str(),
                    gangs,
                    r.detail.as_str(),
                )
            }
            ParametricKind::KitchenCabinet(k) => {
                let doors = match k.door_count {
                    AutoCount::Auto => format!("a{}", k.resolved_door_count()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                let drawers = match k.drawer_count {
                    AutoCount::Auto => format!("a{}", k.resolved_drawer_count()),
                    AutoCount::Fixed(n) => format!("f{n}"),
                };
                let sink = k.sink_bowls.map_or("none", SinkBowlConfig::as_str);
                format!(
                    "parametric:v{}:kitchen-cabinet:w{}:d{}:h{}:vr={}:f={}:dr={}:dw={}:tkh={}:tki={}:hd={}:wt={}:sk={}:dt={}",
                    self.revision,
                    canon_mm(k.width_mm),
                    canon_mm(k.depth_mm),
                    canon_mm(k.height_mm),
                    k.variant.as_str(),
                    k.front_style.as_str(),
                    doors,
                    drawers,
                    canon_mm(k.resolved_toe_kick_height_mm()),
                    canon_mm(k.resolved_toe_kick_inset_mm()),
                    k.handle_style.as_str(),
                    u8::from(k.resolved_has_worktop()),
                    sink,
                    k.detail.as_str(),
                )
            }
            ParametricKind::CornerCabinet(c) => format!(
                "parametric:v{}:corner-cabinet:w{}:d{}:h{}:st={}:mt={}:hn={}:rd={}:f={}:hd={}:tkh={}:tki={}:wt={}:dt={}",
                self.revision,
                canon_mm(c.width_mm),
                canon_mm(c.depth_mm),
                canon_mm(c.height_mm),
                c.style.as_str(),
                c.mount.as_str(),
                c.handing.as_str(),
                canon_mm(c.resolved_run_depth_mm()),
                c.front_style.as_str(),
                c.handle_style.as_str(),
                canon_mm(c.resolved_toe_kick_height_mm()),
                canon_mm(c.resolved_toe_kick_inset_mm()),
                u8::from(c.resolved_has_worktop()),
                c.detail.as_str(),
            ),
            ParametricKind::Countertop(ct) => {
                let mut key = format!(
                    "parametric:v{}:countertop:w{}:d{}:t{}:ep={}:dt={}",
                    self.revision,
                    canon_mm(ct.width_mm),
                    canon_mm(ct.depth_mm),
                    canon_mm(ct.thickness_mm),
                    ct.edge_profile.as_str(),
                    ct.detail.as_str(),
                );
                if let Some(ref poly) = ct.outline_mm {
                    key.push_str(":ol=");
                    for (i, p) in poly.iter().enumerate() {
                        if i > 0 {
                            key.push(';');
                        }
                        key.push_str(&format!("{},{}", canon_mm(p[0]), canon_mm(p[1])));
                    }
                }
                if !ct.cutouts.is_empty() {
                    key.push_str(":cu=");
                    for (i, cu) in ct.cutouts.iter().enumerate() {
                        if i > 0 {
                            key.push(';');
                        }
                        key.push_str(&format!(
                            "{}:{},{},{},{},{}",
                            cu.kind.as_str(),
                            canon_mm(cu.center_x_mm),
                            canon_mm(cu.center_y_mm),
                            canon_mm(cu.width_mm),
                            canon_mm(cu.depth_mm),
                            canon_mm(cu.corner_radius_mm),
                        ));
                    }
                }
                key
            }
            ParametricKind::KitchenSink(ks) => format!(
                "parametric:v{}:kitchen-sink:w{}:d{}:h{}:bw={}:mt={}:fc={}:db={}:dt={}",
                self.revision,
                canon_mm(ks.width_mm),
                canon_mm(ks.depth_mm),
                canon_mm(ks.height_mm),
                ks.bowls.as_str(),
                ks.mount_style.as_str(),
                ks.faucet_style.as_str(),
                u8::from(ks.drainboard),
                ks.detail.as_str(),
            ),
        }
    }

    /// Resolved automatic counts and derived summary for UI / CLI / MCP inspection.
    pub fn resolved_summary(&self) -> serde_json::Value {
        match &self.kind {
            ParametricKind::Wardrobe(w) => serde_json::json!({
                "archetype": "wardrobe",
                "revision": self.revision,
                "dimensionsMm": [w.width_mm, w.depth_mm, w.height_mm],
                "resolvedDoors": w.resolved_doors(),
                "doorsIsAuto": matches!(w.doors, AutoCount::Auto),
                "doorMechanism": w.door_mechanism,
                "frontStyle": w.front_style,
                "handleStyle": w.handle_style,
                "baseStyle": w.base_style,
                "bottomDrawers": w.bottom_drawers,
                "detail": w.detail,
            }),
            ParametricKind::Sideboard(s) => serde_json::json!({
                "archetype": "sideboard",
                "revision": self.revision,
                "dimensionsMm": [s.width_mm, s.depth_mm, s.height_mm],
                "resolvedBays": s.resolved_bays(),
                "baysIsAuto": matches!(s.bays, AutoCount::Auto),
                "layout": s.layout,
                "frontStyle": s.front_style,
                "handleStyle": s.handle_style,
                "baseStyle": s.base_style,
                "detail": s.detail,
            }),
            ParametricKind::Dresser(d) => serde_json::json!({
                "archetype": "dresser",
                "revision": self.revision,
                "dimensionsMm": [d.width_mm, d.depth_mm, d.height_mm],
                "resolvedRows": d.resolved_rows(),
                "resolvedColumns": d.resolved_columns(),
                "rowsIsAuto": matches!(d.rows, AutoCount::Auto),
                "columnsIsAuto": matches!(d.columns, AutoCount::Auto),
                "frontStyle": d.front_style,
                "handleStyle": d.handle_style,
                "baseStyle": d.base_style,
                "detail": d.detail,
            }),
            ParametricKind::Nightstand(n) => serde_json::json!({
                "archetype": "nightstand",
                "revision": self.revision,
                "dimensionsMm": [n.width_mm, n.depth_mm, n.height_mm],
                "resolvedDrawers": n.resolved_drawers(),
                "drawersIsAuto": matches!(n.drawers, AutoCount::Auto),
                "openShelf": n.open_shelf,
                "frontStyle": n.front_style,
                "handleStyle": n.handle_style,
                "baseStyle": n.base_style,
                "detail": n.detail,
            }),
            ParametricKind::Bookcase(b) => serde_json::json!({
                "archetype": "bookcase",
                "revision": self.revision,
                "dimensionsMm": [b.width_mm, b.depth_mm, b.height_mm],
                "resolvedShelves": b.resolved_shelves(),
                "resolvedBays": b.resolved_bays(),
                "shelvesIsAuto": matches!(b.shelves, AutoCount::Auto),
                "baysIsAuto": matches!(b.bays, AutoCount::Auto),
                "backPanel": b.back_panel,
                "baseStyle": b.base_style,
                "decor": b.decor,
                "detail": b.detail,
            }),
            ParametricKind::CubeShelf(c) => serde_json::json!({
                "archetype": "cube-shelf",
                "revision": self.revision,
                "dimensionsMm": [c.width_mm, c.depth_mm, c.height_mm],
                "resolvedColumns": c.resolved_columns(),
                "resolvedRows": c.resolved_rows(),
                "columnsIsAuto": matches!(c.columns, AutoCount::Auto),
                "rowsIsAuto": matches!(c.rows, AutoCount::Auto),
                "backPanel": c.back_panel,
                "baseStyle": c.base_style,
                "detail": c.detail,
            }),
            ParametricKind::Table(t) => serde_json::json!({
                "archetype": "table",
                "revision": self.revision,
                "dimensionsMm": [t.width_mm, t.depth_mm, t.height_mm],
                "shape": t.shape,
                "legStyle": t.leg_style,
                "lowerShelf": t.lower_shelf,
                "detail": t.detail,
            }),
            ParametricKind::Desk(d) => serde_json::json!({
                "archetype": "desk",
                "revision": self.revision,
                "dimensionsMm": [d.width_mm, d.depth_mm, d.height_mm],
                "style": d.style,
                "handing": d.handing,
                "resolvedMainDepthMm": d.resolved_main_depth_mm(),
                "resolvedReturnWidthMm": d.resolved_return_width_mm(),
                "pedestalDrawers": d.pedestal_drawers,
                "detail": d.detail,
            }),
            ParametricKind::Bed(b) => serde_json::json!({
                "archetype": "bed",
                "revision": self.revision,
                "dimensionsMm": [b.width_mm, b.depth_mm, b.height_mm],
                "style": b.style,
                "headboard": b.headboard,
                "storageDrawers": b.storage_drawers,
                "resolvedPillows": b.resolved_pillows(),
                "detail": b.detail,
            }),
            ParametricKind::Sofa(s) => serde_json::json!({
                "archetype": "sofa",
                "revision": self.revision,
                "dimensionsMm": [s.width_mm, s.depth_mm, s.height_mm],
                "resolvedSeats": s.resolved_seats(),
                "seatsIsAuto": matches!(s.seats, AutoCount::Auto),
                "chaise": s.chaise,
                "resolvedMainDepthMm": s.resolved_main_depth_mm(),
                "resolvedChaiseWidthMm": s.resolved_chaise_width_mm(),
                "armStyle": s.arm_style,
                "baseStyle": s.base_style,
                "detail": s.detail,
            }),
            ParametricKind::Chair(c) => serde_json::json!({
                "archetype": "chair",
                "revision": self.revision,
                "dimensionsMm": [c.width_mm, c.depth_mm, c.height_mm],
                "style": c.style,
                "detail": c.detail,
            }),
            ParametricKind::Bench(b) => serde_json::json!({
                "archetype": "bench",
                "revision": self.revision,
                "dimensionsMm": [b.width_mm, b.depth_mm, b.height_mm],
                "style": b.style,
                "detail": b.detail,
            }),
            ParametricKind::Stool(s) => serde_json::json!({
                "archetype": "stool",
                "revision": self.revision,
                "dimensionsMm": [s.width_mm, s.depth_mm, s.height_mm],
                "style": s.style,
                "detail": s.detail,
            }),
            ParametricKind::Ottoman(o) => serde_json::json!({
                "archetype": "ottoman",
                "revision": self.revision,
                "dimensionsMm": [o.width_mm, o.depth_mm, o.height_mm],
                "shape": o.shape,
                "tufted": o.tufted,
                "detail": o.detail,
            }),
            ParametricKind::Rug(r) => serde_json::json!({
                "archetype": "rug",
                "revision": self.revision,
                "dimensionsMm": [r.width_mm, r.depth_mm, r.height_mm],
                "shape": r.shape,
                "border": r.border,
                "detail": r.detail,
            }),
            ParametricKind::Curtain(c) => serde_json::json!({
                "archetype": "curtain",
                "revision": self.revision,
                "dimensionsMm": [c.width_mm, c.depth_mm, c.height_mm],
                "panels": c.panels,
                "detail": c.detail,
            }),
            ParametricKind::WallDecor(w) => serde_json::json!({
                "archetype": "wall-decor",
                "revision": self.revision,
                "dimensionsMm": [w.width_mm, w.depth_mm, w.height_mm],
                "style": w.style,
                "shape": w.shape,
                "detail": w.detail,
            }),
            ParametricKind::LightSwitch(s) => serde_json::json!({
                "archetype": "light-switch",
                "revision": self.revision,
                "dimensionsMm": [s.width_mm, s.depth_mm, s.height_mm],
                "style": s.style,
                "resolvedGangs": s.resolved_gangs(),
                "gangsIsAuto": matches!(s.gangs, AutoCount::Auto),
                "detail": s.detail,
            }),
            ParametricKind::Receptacle(r) => serde_json::json!({
                "archetype": "receptacle",
                "revision": self.revision,
                "dimensionsMm": [r.width_mm, r.depth_mm, r.height_mm],
                "style": r.style,
                "resolvedGangs": r.resolved_gangs(),
                "gangsIsAuto": matches!(r.gangs, AutoCount::Auto),
                "detail": r.detail,
            }),
            ParametricKind::KitchenCabinet(k) => serde_json::json!({
                "archetype": "kitchen-cabinet",
                "revision": self.revision,
                "dimensionsMm": [k.width_mm, k.depth_mm, k.height_mm],
                "variant": k.variant,
                "frontStyle": k.front_style,
                "resolvedDoorCount": k.resolved_door_count(),
                "resolvedDrawerCount": k.resolved_drawer_count(),
                "doorCountIsAuto": matches!(k.door_count, AutoCount::Auto),
                "drawerCountIsAuto": matches!(k.drawer_count, AutoCount::Auto),
                "toeKickHeightMm": k.resolved_toe_kick_height_mm(),
                "toeKickInsetMm": k.resolved_toe_kick_inset_mm(),
                "handleStyle": k.handle_style,
                "hasWorktop": k.resolved_has_worktop(),
                "sinkBowls": k.sink_bowls,
                "detail": k.detail,
            }),
            ParametricKind::CornerCabinet(c) => serde_json::json!({
                "archetype": "corner-cabinet",
                "revision": self.revision,
                "dimensionsMm": [c.width_mm, c.depth_mm, c.height_mm],
                "style": c.style,
                "mount": c.mount,
                "handing": c.handing,
                "resolvedRunDepthMm": c.resolved_run_depth_mm(),
                "frontStyle": c.front_style,
                "handleStyle": c.handle_style,
                "toeKickHeightMm": c.resolved_toe_kick_height_mm(),
                "toeKickInsetMm": c.resolved_toe_kick_inset_mm(),
                "hasWorktop": c.resolved_has_worktop(),
                "detail": c.detail,
            }),
            ParametricKind::Countertop(ct) => serde_json::json!({
                "archetype": "countertop",
                "revision": self.revision,
                "dimensionsMm": [ct.width_mm, ct.depth_mm, ct.thickness_mm],
                "thicknessMm": ct.thickness_mm,
                "edgeProfile": ct.edge_profile,
                "cutoutCount": ct.cutouts.len(),
                "hasCustomOutline": ct.outline_mm.is_some(),
                "detail": ct.detail,
            }),
            ParametricKind::KitchenSink(ks) => serde_json::json!({
                "archetype": "kitchen-sink",
                "revision": self.revision,
                "dimensionsMm": [ks.width_mm, ks.depth_mm, ks.height_mm],
                "bowls": ks.bowls,
                "mountStyle": ks.mount_style,
                "faucetStyle": ks.faucet_style,
                "drainboard": ks.drainboard,
                "detail": ks.detail,
            }),
        }
    }
}

/// Self-describing archetype catalog metadata shared by CLI, MCP, and editor UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricPresetInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    pub legacy_catalog_id: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricArchetypeInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub revision: u32,
    pub width_range_mm: [f64; 2],
    pub depth_range_mm: [f64; 2],
    pub height_range_mm: [f64; 2],
    pub material_slots: &'static [&'static str],
    pub search_aliases: &'static [&'static str],
    pub presets: &'static [ParametricPresetInfo],
}

const WARDROBE_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "single-wardrobe",
        label: "Single",
        width_mm: 600.0,
        depth_mm: 600.0,
        height_mm: 2000.0,
        legacy_catalog_id: Some("single-wardrobe"),
    },
    ParametricPresetInfo {
        id: "double-wardrobe",
        label: "Double",
        width_mm: 1200.0,
        depth_mm: 600.0,
        height_mm: 2100.0,
        legacy_catalog_id: Some("double-wardrobe"),
    },
    ParametricPresetInfo {
        id: "triple-wardrobe",
        label: "Triple",
        width_mm: 1800.0,
        depth_mm: 600.0,
        height_mm: 2100.0,
        legacy_catalog_id: Some("triple-wardrobe"),
    },
    ParametricPresetInfo {
        id: "low-wardrobe",
        label: "Low",
        width_mm: 1000.0,
        depth_mm: 550.0,
        height_mm: 1500.0,
        legacy_catalog_id: Some("low-wardrobe"),
    },
    ParametricPresetInfo {
        id: "sliding-wardrobe",
        label: "Sliding",
        width_mm: 1800.0,
        depth_mm: 620.0,
        height_mm: 2150.0,
        legacy_catalog_id: None,
    },
];

const SIDEBOARD_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "compact-sideboard",
        label: "Compact Sideboard",
        width_mm: 1200.0,
        depth_mm: 420.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("compact-sideboard"),
    },
    ParametricPresetInfo {
        id: "wide-sideboard",
        label: "Wide Sideboard",
        width_mm: 1800.0,
        depth_mm: 450.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("wide-sideboard"),
    },
    ParametricPresetInfo {
        id: "compact-tv-stand",
        label: "Compact TV Stand",
        width_mm: 1200.0,
        depth_mm: 400.0,
        height_mm: 450.0,
        legacy_catalog_id: Some("compact-tv-stand"),
    },
    ParametricPresetInfo {
        id: "wide-tv-stand",
        label: "Wide TV Stand",
        width_mm: 1800.0,
        depth_mm: 450.0,
        height_mm: 500.0,
        legacy_catalog_id: Some("wide-tv-stand"),
    },
    ParametricPresetInfo {
        id: "shoe-cabinet",
        label: "Shoe Cabinet",
        width_mm: 800.0,
        depth_mm: 250.0,
        height_mm: 1000.0,
        legacy_catalog_id: Some("shoe-cabinet"),
    },
];

const DRESSER_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "three-drawer-dresser",
        label: "3-Drawer",
        width_mm: 900.0,
        depth_mm: 450.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("three-drawer-dresser"),
    },
    ParametricPresetInfo {
        id: "wide-dresser",
        label: "Wide",
        width_mm: 1400.0,
        depth_mm: 450.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("wide-dresser"),
    },
    ParametricPresetInfo {
        id: "tall-drawer-chest",
        label: "Tall Chest",
        width_mm: 650.0,
        depth_mm: 450.0,
        height_mm: 1200.0,
        legacy_catalog_id: Some("tall-drawer-chest"),
    },
];

const NIGHTSTAND_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "small-nightstand",
        label: "Small",
        width_mm: 400.0,
        depth_mm: 350.0,
        height_mm: 500.0,
        legacy_catalog_id: Some("small-nightstand"),
    },
    ParametricPresetInfo {
        id: "wide-nightstand",
        label: "Wide",
        width_mm: 550.0,
        depth_mm: 400.0,
        height_mm: 550.0,
        legacy_catalog_id: Some("wide-nightstand"),
    },
];

const BOOKCASE_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "two-shelf-bookcase",
        label: "2-Shelf",
        width_mm: 700.0,
        depth_mm: 300.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("two-shelf-bookcase"),
    },
    ParametricPresetInfo {
        id: "three-shelf-bookcase",
        label: "3-Shelf",
        width_mm: 800.0,
        depth_mm: 300.0,
        height_mm: 1200.0,
        legacy_catalog_id: Some("three-shelf-bookcase"),
    },
    ParametricPresetInfo {
        id: "tall-bookcase",
        label: "Tall",
        width_mm: 800.0,
        depth_mm: 320.0,
        height_mm: 2000.0,
        legacy_catalog_id: Some("tall-bookcase"),
    },
    ParametricPresetInfo {
        id: "low-bookcase",
        label: "Low Wide",
        width_mm: 1400.0,
        depth_mm: 300.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("low-bookcase"),
    },
];

const CUBE_SHELF_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "four-cube-shelf",
        label: "2×2 Cubes",
        width_mm: 760.0,
        depth_mm: 360.0,
        height_mm: 760.0,
        legacy_catalog_id: Some("four-cube-shelf"),
    },
    ParametricPresetInfo {
        id: "six-cube-shelf",
        label: "3×2 Cubes",
        width_mm: 1100.0,
        depth_mm: 360.0,
        height_mm: 760.0,
        legacy_catalog_id: Some("six-cube-shelf"),
    },
    ParametricPresetInfo {
        id: "eight-cube-shelf",
        label: "4×2 Cubes",
        width_mm: 1470.0,
        depth_mm: 390.0,
        height_mm: 770.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "tall-cube-shelf",
        label: "2×4 Tall",
        width_mm: 770.0,
        depth_mm: 390.0,
        height_mm: 1470.0,
        legacy_catalog_id: None,
    },
];

const TABLE_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "small-dining-table",
        label: "2-Seat Dining",
        width_mm: 800.0,
        depth_mm: 700.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("small-dining-table"),
    },
    ParametricPresetInfo {
        id: "four-person-table",
        label: "4-Seat Dining",
        width_mm: 1200.0,
        depth_mm: 800.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("four-person-table"),
    },
    ParametricPresetInfo {
        id: "six-person-table",
        label: "6-Seat Dining",
        width_mm: 1800.0,
        depth_mm: 900.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("six-person-table"),
    },
    ParametricPresetInfo {
        id: "eight-person-table",
        label: "8-Seat Dining",
        width_mm: 2400.0,
        depth_mm: 1000.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("eight-person-table"),
    },
    ParametricPresetInfo {
        id: "round-dining-table",
        label: "Round Dining",
        width_mm: 1200.0,
        depth_mm: 1200.0,
        height_mm: 750.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "counter-table",
        label: "Counter Table",
        width_mm: 1400.0,
        depth_mm: 700.0,
        height_mm: 950.0,
        legacy_catalog_id: Some("counter-table"),
    },
    ParametricPresetInfo {
        id: "coffee-table",
        label: "Coffee Table",
        width_mm: 1100.0,
        depth_mm: 600.0,
        height_mm: 420.0,
        legacy_catalog_id: Some("coffee-table"),
    },
    ParametricPresetInfo {
        id: "square-coffee-table",
        label: "Square Coffee",
        width_mm: 800.0,
        depth_mm: 800.0,
        height_mm: 400.0,
        legacy_catalog_id: Some("square-coffee-table"),
    },
    ParametricPresetInfo {
        id: "low-coffee-table",
        label: "Low Coffee",
        width_mm: 1200.0,
        depth_mm: 650.0,
        height_mm: 300.0,
        legacy_catalog_id: Some("low-coffee-table"),
    },
    ParametricPresetInfo {
        id: "side-table",
        label: "Side Table",
        width_mm: 450.0,
        depth_mm: 450.0,
        height_mm: 520.0,
        legacy_catalog_id: Some("side-table"),
    },
    ParametricPresetInfo {
        id: "tall-side-table",
        label: "Tall Side",
        width_mm: 400.0,
        depth_mm: 400.0,
        height_mm: 650.0,
        legacy_catalog_id: Some("tall-side-table"),
    },
    ParametricPresetInfo {
        id: "console-table",
        label: "Console",
        width_mm: 1200.0,
        depth_mm: 350.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("console-table"),
    },
    ParametricPresetInfo {
        id: "narrow-console",
        label: "Narrow Console",
        width_mm: 900.0,
        depth_mm: 280.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("narrow-console"),
    },
    ParametricPresetInfo {
        id: "child-table",
        label: "Child Table",
        width_mm: 700.0,
        depth_mm: 600.0,
        height_mm: 500.0,
        legacy_catalog_id: Some("child-table"),
    },
    ParametricPresetInfo {
        id: "utility-table",
        label: "Utility",
        width_mm: 1500.0,
        depth_mm: 600.0,
        height_mm: 740.0,
        legacy_catalog_id: Some("utility-table"),
    },
    ParametricPresetInfo {
        id: "large-work-table",
        label: "Work Table",
        width_mm: 2000.0,
        depth_mm: 900.0,
        height_mm: 760.0,
        legacy_catalog_id: Some("large-work-table"),
    },
    ParametricPresetInfo {
        id: "meeting-table",
        label: "Meeting Table",
        width_mm: 2200.0,
        depth_mm: 1000.0,
        height_mm: 740.0,
        legacy_catalog_id: Some("meeting-table"),
    },
];

const DESK_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "compact-desk",
        label: "Compact",
        width_mm: 900.0,
        depth_mm: 500.0,
        height_mm: 740.0,
        legacy_catalog_id: Some("compact-desk"),
    },
    ParametricPresetInfo {
        id: "standard-desk",
        label: "Standard",
        width_mm: 1200.0,
        depth_mm: 600.0,
        height_mm: 740.0,
        legacy_catalog_id: Some("standard-desk"),
    },
    ParametricPresetInfo {
        id: "wide-desk",
        label: "Wide",
        width_mm: 1600.0,
        depth_mm: 750.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("wide-desk"),
    },
    ParametricPresetInfo {
        id: "left-corner-desk",
        label: "Left L-Desk",
        width_mm: 1600.0,
        depth_mm: 1200.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("left-corner-desk"),
    },
    ParametricPresetInfo {
        id: "right-corner-desk",
        label: "Right L-Desk",
        width_mm: 1600.0,
        depth_mm: 1200.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("right-corner-desk"),
    },
    ParametricPresetInfo {
        id: "standing-desk",
        label: "Standing",
        width_mm: 1400.0,
        depth_mm: 700.0,
        height_mm: 1100.0,
        legacy_catalog_id: Some("standing-desk"),
    },
];

const BED_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "child-bed",
        label: "Child",
        width_mm: 800.0,
        depth_mm: 1700.0,
        height_mm: 750.0,
        legacy_catalog_id: Some("child-bed"),
    },
    ParametricPresetInfo {
        id: "single-bed",
        label: "Single",
        width_mm: 950.0,
        depth_mm: 2100.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("single-bed"),
    },
    ParametricPresetInfo {
        id: "long-single-bed",
        label: "Long Single",
        width_mm: 1000.0,
        depth_mm: 2250.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("long-single-bed"),
    },
    ParametricPresetInfo {
        id: "double-bed",
        label: "Double",
        width_mm: 1450.0,
        depth_mm: 2100.0,
        height_mm: 950.0,
        legacy_catalog_id: Some("double-bed"),
    },
    ParametricPresetInfo {
        id: "queen-bed",
        label: "Queen",
        width_mm: 1650.0,
        depth_mm: 2150.0,
        height_mm: 1000.0,
        legacy_catalog_id: Some("queen-bed"),
    },
    ParametricPresetInfo {
        id: "king-bed",
        label: "King",
        width_mm: 1850.0,
        depth_mm: 2150.0,
        height_mm: 1000.0,
        legacy_catalog_id: Some("king-bed"),
    },
    ParametricPresetInfo {
        id: "super-king-bed",
        label: "Super King",
        width_mm: 2050.0,
        depth_mm: 2150.0,
        height_mm: 1100.0,
        legacy_catalog_id: Some("super-king-bed"),
    },
    ParametricPresetInfo {
        id: "daybed",
        label: "Daybed",
        width_mm: 950.0,
        depth_mm: 2100.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("daybed"),
    },
    ParametricPresetInfo {
        id: "bunk-bed",
        label: "Bunk Bed",
        width_mm: 1000.0,
        depth_mm: 2150.0,
        height_mm: 1750.0,
        legacy_catalog_id: Some("bunk-bed"),
    },
];

const SOFA_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "compact-loveseat",
        label: "Loveseat",
        width_mm: 1400.0,
        depth_mm: 800.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("compact-loveseat"),
    },
    ParametricPresetInfo {
        id: "two-seat-sofa",
        label: "2-Seat",
        width_mm: 1700.0,
        depth_mm: 900.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("two-seat-sofa"),
    },
    ParametricPresetInfo {
        id: "wide-two-seat-sofa",
        label: "Wide 2-Seat",
        width_mm: 1900.0,
        depth_mm: 950.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("wide-two-seat-sofa"),
    },
    ParametricPresetInfo {
        id: "three-seat-sofa",
        label: "3-Seat",
        width_mm: 2200.0,
        depth_mm: 900.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("three-seat-sofa"),
    },
    ParametricPresetInfo {
        id: "four-seat-sofa",
        label: "4-Seat",
        width_mm: 2800.0,
        depth_mm: 950.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("four-seat-sofa"),
    },
    ParametricPresetInfo {
        id: "high-back-sofa",
        label: "High-Back",
        width_mm: 1600.0,
        depth_mm: 850.0,
        height_mm: 1050.0,
        legacy_catalog_id: Some("high-back-sofa"),
    },
    ParametricPresetInfo {
        id: "low-sofa",
        label: "Low Sofa",
        width_mm: 2100.0,
        depth_mm: 1000.0,
        height_mm: 650.0,
        legacy_catalog_id: Some("low-sofa"),
    },
    ParametricPresetInfo {
        id: "left-sectional",
        label: "Left Sectional",
        width_mm: 2600.0,
        depth_mm: 1600.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("left-sectional"),
    },
    ParametricPresetInfo {
        id: "right-sectional",
        label: "Right Sectional",
        width_mm: 2600.0,
        depth_mm: 1600.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("right-sectional"),
    },
    ParametricPresetInfo {
        id: "chaise-lounge",
        label: "Chaise",
        width_mm: 800.0,
        depth_mm: 1650.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("chaise-lounge"),
    },
];

const CHAIR_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "dining-chair",
        label: "Dining",
        width_mm: 450.0,
        depth_mm: 500.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("dining-chair"),
    },
    ParametricPresetInfo {
        id: "slat-back-chair",
        label: "Slat Back",
        width_mm: 460.0,
        depth_mm: 520.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("slat-back-chair"),
    },
    ParametricPresetInfo {
        id: "upholstered-chair",
        label: "Upholstered",
        width_mm: 500.0,
        depth_mm: 550.0,
        height_mm: 880.0,
        legacy_catalog_id: Some("upholstered-chair"),
    },
    ParametricPresetInfo {
        id: "dining-armchair",
        label: "Armchair",
        width_mm: 580.0,
        depth_mm: 560.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("dining-armchair"),
    },
    ParametricPresetInfo {
        id: "lounge-chair",
        label: "Lounge",
        width_mm: 780.0,
        depth_mm: 820.0,
        height_mm: 850.0,
        legacy_catalog_id: Some("lounge-chair"),
    },
    ParametricPresetInfo {
        id: "low-lounge-chair",
        label: "Low Lounge",
        width_mm: 720.0,
        depth_mm: 800.0,
        height_mm: 680.0,
        legacy_catalog_id: Some("low-lounge-chair"),
    },
    ParametricPresetInfo {
        id: "bar-chair",
        label: "Bar Chair",
        width_mm: 440.0,
        depth_mm: 480.0,
        height_mm: 1050.0,
        legacy_catalog_id: Some("bar-chair"),
    },
    ParametricPresetInfo {
        id: "desk-chair",
        label: "Desk Chair",
        width_mm: 520.0,
        depth_mm: 550.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("desk-chair"),
    },
    ParametricPresetInfo {
        id: "task-armchair",
        label: "Task Chair",
        width_mm: 620.0,
        depth_mm: 600.0,
        height_mm: 1000.0,
        legacy_catalog_id: Some("task-armchair"),
    },
    ParametricPresetInfo {
        id: "visitor-chair",
        label: "Visitor",
        width_mm: 520.0,
        depth_mm: 570.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("visitor-chair"),
    },
    ParametricPresetInfo {
        id: "child-chair",
        label: "Child",
        width_mm: 320.0,
        depth_mm: 350.0,
        height_mm: 600.0,
        legacy_catalog_id: Some("child-chair"),
    },
];

const BENCH_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "two-seat-bench",
        label: "2-Seat",
        width_mm: 1100.0,
        depth_mm: 400.0,
        height_mm: 450.0,
        legacy_catalog_id: Some("two-seat-bench"),
    },
    ParametricPresetInfo {
        id: "three-seat-bench",
        label: "3-Seat",
        width_mm: 1600.0,
        depth_mm: 420.0,
        height_mm: 450.0,
        legacy_catalog_id: Some("three-seat-bench"),
    },
    ParametricPresetInfo {
        id: "entry-bench",
        label: "Entry",
        width_mm: 1000.0,
        depth_mm: 420.0,
        height_mm: 480.0,
        legacy_catalog_id: Some("entry-bench"),
    },
    ParametricPresetInfo {
        id: "garden-bench",
        label: "Backrest",
        width_mm: 1500.0,
        depth_mm: 500.0,
        height_mm: 800.0,
        legacy_catalog_id: Some("garden-bench"),
    },
];

const STOOL_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "kitchen-stool",
        label: "Kitchen",
        width_mm: 380.0,
        depth_mm: 380.0,
        height_mm: 450.0,
        legacy_catalog_id: Some("kitchen-stool"),
    },
    ParametricPresetInfo {
        id: "counter-stool",
        label: "Counter",
        width_mm: 400.0,
        depth_mm: 400.0,
        height_mm: 650.0,
        legacy_catalog_id: Some("counter-stool"),
    },
    ParametricPresetInfo {
        id: "footstool",
        label: "Footstool",
        width_mm: 450.0,
        depth_mm: 350.0,
        height_mm: 300.0,
        legacy_catalog_id: Some("footstool"),
    },
];

const OTTOMAN_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "square-ottoman",
        label: "Square",
        width_mm: 600.0,
        depth_mm: 600.0,
        height_mm: 420.0,
        legacy_catalog_id: Some("square-ottoman"),
    },
    ParametricPresetInfo {
        id: "wide-ottoman",
        label: "Wide",
        width_mm: 1000.0,
        depth_mm: 600.0,
        height_mm: 420.0,
        legacy_catalog_id: Some("wide-ottoman"),
    },
    ParametricPresetInfo {
        id: "floor-pouf",
        label: "Round Pouf",
        width_mm: 550.0,
        depth_mm: 550.0,
        height_mm: 320.0,
        legacy_catalog_id: Some("floor-pouf"),
    },
];

const RUG_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "rectangular-area-rug",
        label: "Medium",
        width_mm: 2000.0,
        depth_mm: 1400.0,
        height_mm: 12.0,
        legacy_catalog_id: Some("rectangular-area-rug"),
    },
    ParametricPresetInfo {
        id: "large-area-rug",
        label: "Large",
        width_mm: 3000.0,
        depth_mm: 2000.0,
        height_mm: 12.0,
        legacy_catalog_id: Some("large-area-rug"),
    },
    ParametricPresetInfo {
        id: "round-area-rug",
        label: "Round",
        width_mm: 1600.0,
        depth_mm: 1600.0,
        height_mm: 12.0,
        legacy_catalog_id: Some("round-area-rug"),
    },
];

const CURTAIN_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "window-curtains",
        label: "Double Panel",
        width_mm: 1800.0,
        depth_mm: 120.0,
        height_mm: 2200.0,
        legacy_catalog_id: Some("window-curtains"),
    },
    ParametricPresetInfo {
        id: "single-curtain",
        label: "Single Panel",
        width_mm: 1100.0,
        depth_mm: 120.0,
        height_mm: 2200.0,
        legacy_catalog_id: None,
    },
];

const WALL_DECOR_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "framed-wall-art",
        label: "Framed Art",
        width_mm: 800.0,
        depth_mm: 40.0,
        height_mm: 600.0,
        legacy_catalog_id: Some("framed-wall-art"),
    },
    ParametricPresetInfo {
        id: "wall-mirror",
        label: "Wall Mirror",
        width_mm: 700.0,
        depth_mm: 40.0,
        height_mm: 1000.0,
        legacy_catalog_id: Some("wall-mirror"),
    },
    ParametricPresetInfo {
        id: "round-mirror",
        label: "Round Mirror",
        width_mm: 800.0,
        depth_mm: 35.0,
        height_mm: 800.0,
        legacy_catalog_id: None,
    },
];

const LIGHT_SWITCH_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "decora-light-switch",
        label: "Decora (NA)",
        width_mm: 70.0,
        depth_mm: 20.0,
        height_mm: 115.0,
        legacy_catalog_id: Some("decora-light-switch"),
    },
    ParametricPresetInfo {
        id: "us-light-switch",
        label: "Toggle (NA)",
        width_mm: 70.0,
        depth_mm: 24.0,
        height_mm: 115.0,
        legacy_catalog_id: Some("us-light-switch"),
    },
    ParametricPresetInfo {
        id: "eu-light-switch",
        label: "Rocker (EU)",
        width_mm: 86.0,
        depth_mm: 22.0,
        height_mm: 86.0,
        legacy_catalog_id: Some("eu-light-switch"),
    },
    ParametricPresetInfo {
        id: "dimmer-switch",
        label: "Dimmer",
        width_mm: 70.0,
        depth_mm: 24.0,
        height_mm: 115.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "double-light-switch",
        label: "2-Gang",
        width_mm: 115.0,
        depth_mm: 20.0,
        height_mm: 115.0,
        legacy_catalog_id: None,
    },
];

const RECEPTACLE_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "us-duplex-receptacle",
        label: "Standard (NA)",
        width_mm: 70.0,
        depth_mm: 18.0,
        height_mm: 115.0,
        legacy_catalog_id: Some("us-duplex-receptacle"),
    },
    ParametricPresetInfo {
        id: "gfci-receptacle",
        label: "GFCI (NA)",
        width_mm: 70.0,
        depth_mm: 20.0,
        height_mm: 115.0,
        legacy_catalog_id: Some("gfci-receptacle"),
    },
    ParametricPresetInfo {
        id: "eu-wall-receptacle",
        label: "Schuko (EU)",
        width_mm: 86.0,
        depth_mm: 20.0,
        height_mm: 86.0,
        legacy_catalog_id: Some("eu-wall-receptacle"),
    },
    ParametricPresetInfo {
        id: "usb-receptacle",
        label: "USB",
        width_mm: 70.0,
        depth_mm: 20.0,
        height_mm: 115.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "double-receptacle",
        label: "2-Gang",
        width_mm: 115.0,
        depth_mm: 18.0,
        height_mm: 115.0,
        legacy_catalog_id: None,
    },
];

const KITCHEN_CABINET_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "kitchen-base-cabinet",
        label: "Base",
        width_mm: 600.0,
        depth_mm: 600.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("kitchen-base-cabinet"),
    },
    ParametricPresetInfo {
        id: "kitchen-wall-cabinet",
        label: "Upper",
        width_mm: 800.0,
        depth_mm: 350.0,
        height_mm: 700.0,
        legacy_catalog_id: Some("kitchen-wall-cabinet"),
    },
    ParametricPresetInfo {
        id: "pantry-cabinet",
        label: "Tall Pantry",
        width_mm: 600.0,
        depth_mm: 600.0,
        height_mm: 2100.0,
        legacy_catalog_id: Some("pantry-cabinet"),
    },
    ParametricPresetInfo {
        id: "sink-cabinet",
        label: "Sink Base",
        width_mm: 900.0,
        depth_mm: 600.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("sink-cabinet"),
    },
    ParametricPresetInfo {
        id: "kitchen-island",
        label: "Island",
        width_mm: 1600.0,
        depth_mm: 800.0,
        height_mm: 900.0,
        legacy_catalog_id: Some("kitchen-island"),
    },
];

const CORNER_CABINET_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "l-corner-cabinet",
        label: "L-Corner (L)",
        width_mm: 900.0,
        depth_mm: 900.0,
        height_mm: 900.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "l-corner-cabinet-right",
        label: "L-Corner (R)",
        width_mm: 900.0,
        depth_mm: 900.0,
        height_mm: 900.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "diagonal-corner-cabinet",
        label: "Diagonal",
        width_mm: 900.0,
        depth_mm: 900.0,
        height_mm: 900.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "upper-corner-cabinet",
        label: "Upper Corner",
        width_mm: 600.0,
        depth_mm: 600.0,
        height_mm: 700.0,
        legacy_catalog_id: None,
    },
];

const COUNTERTOP_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "straight-countertop",
        label: "Straight",
        width_mm: 1800.0,
        depth_mm: 620.0,
        height_mm: 40.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "sink-cutout-countertop",
        label: "Sink Cutout",
        width_mm: 1800.0,
        depth_mm: 620.0,
        height_mm: 40.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "cooktop-cutout-countertop",
        label: "Cooktop Cutout",
        width_mm: 1800.0,
        depth_mm: 620.0,
        height_mm: 40.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "island-countertop",
        label: "Island Top",
        width_mm: 1600.0,
        depth_mm: 900.0,
        height_mm: 40.0,
        legacy_catalog_id: None,
    },
];

const KITCHEN_SINK_PRESETS: &[ParametricPresetInfo] = &[
    ParametricPresetInfo {
        id: "single-bowl-sink",
        label: "Single Bowl",
        width_mm: 600.0,
        depth_mm: 500.0,
        height_mm: 420.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "double-bowl-sink",
        label: "Double Bowl",
        width_mm: 860.0,
        depth_mm: 500.0,
        height_mm: 450.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "undermount-sink",
        label: "Undermount",
        width_mm: 760.0,
        depth_mm: 480.0,
        height_mm: 420.0,
        legacy_catalog_id: None,
    },
    ParametricPresetInfo {
        id: "farmhouse-sink",
        label: "Farmhouse",
        width_mm: 840.0,
        depth_mm: 520.0,
        height_mm: 450.0,
        legacy_catalog_id: None,
    },
];

/// Registry of all supported parametric furniture archetypes.
pub fn parametric_archetypes() -> &'static [ParametricArchetypeInfo] {
    static ALL: &[ParametricArchetypeInfo] = &[
        ParametricArchetypeInfo {
            id: "wardrobe",
            name: "Wardrobe",
            category: "Storage",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [WardrobeParams::MIN_WIDTH_MM, WardrobeParams::MAX_WIDTH_MM],
            depth_range_mm: [WardrobeParams::MIN_DEPTH_MM, WardrobeParams::MAX_DEPTH_MM],
            height_range_mm: [WardrobeParams::MIN_HEIGHT_MM, WardrobeParams::MAX_HEIGHT_MM],
            material_slots: &["frame", "doors", "drawers", "base", "handles", "top"],
            search_aliases: &[
                "wardrobe",
                "closet",
                "armoire",
                "cupboard",
                "single wardrobe",
                "double wardrobe",
                "triple wardrobe",
                "low wardrobe",
                "sliding wardrobe",
            ],
            presets: WARDROBE_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "sideboard",
            name: "Sideboard & TV unit",
            category: "Storage",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [SideboardParams::MIN_WIDTH_MM, SideboardParams::MAX_WIDTH_MM],
            depth_range_mm: [SideboardParams::MIN_DEPTH_MM, SideboardParams::MAX_DEPTH_MM],
            height_range_mm: [
                SideboardParams::MIN_HEIGHT_MM,
                SideboardParams::MAX_HEIGHT_MM,
            ],
            material_slots: &[
                "frame", "doors", "drawers", "shelves", "base", "handles", "top",
            ],
            search_aliases: &[
                "sideboard",
                "credenza",
                "buffet",
                "tv stand",
                "tv unit",
                "media console",
                "entertainment center",
                "shoe cabinet",
                "compact sideboard",
                "wide sideboard",
                "compact tv stand",
                "wide tv stand",
            ],
            presets: SIDEBOARD_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "dresser",
            name: "Dresser",
            category: "Storage",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [DresserParams::MIN_WIDTH_MM, DresserParams::MAX_WIDTH_MM],
            depth_range_mm: [DresserParams::MIN_DEPTH_MM, DresserParams::MAX_DEPTH_MM],
            height_range_mm: [DresserParams::MIN_HEIGHT_MM, DresserParams::MAX_HEIGHT_MM],
            material_slots: &["frame", "drawers", "base", "handles", "top"],
            search_aliases: &[
                "dresser",
                "chest",
                "chest of drawers",
                "tallboy",
                "drawer chest",
                "three-drawer dresser",
                "wide dresser",
                "tall drawer chest",
            ],
            presets: DRESSER_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "nightstand",
            name: "Nightstand",
            category: "Storage",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [
                NightstandParams::MIN_WIDTH_MM,
                NightstandParams::MAX_WIDTH_MM,
            ],
            depth_range_mm: [
                NightstandParams::MIN_DEPTH_MM,
                NightstandParams::MAX_DEPTH_MM,
            ],
            height_range_mm: [
                NightstandParams::MIN_HEIGHT_MM,
                NightstandParams::MAX_HEIGHT_MM,
            ],
            material_slots: &["frame", "drawers", "shelves", "base", "handles", "top"],
            search_aliases: &[
                "nightstand",
                "bedside table",
                "bedside cabinet",
                "small nightstand",
                "wide nightstand",
            ],
            presets: NIGHTSTAND_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "bookcase",
            name: "Bookcase",
            category: "Storage",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [BookcaseParams::MIN_WIDTH_MM, BookcaseParams::MAX_WIDTH_MM],
            depth_range_mm: [BookcaseParams::MIN_DEPTH_MM, BookcaseParams::MAX_DEPTH_MM],
            height_range_mm: [BookcaseParams::MIN_HEIGHT_MM, BookcaseParams::MAX_HEIGHT_MM],
            material_slots: &["frame", "shelves", "base", "top"],
            search_aliases: &[
                "bookcase",
                "bookshelf",
                "shelving",
                "tall bookcase",
                "low bookcase",
                "two-shelf bookcase",
                "three-shelf bookcase",
            ],
            presets: BOOKCASE_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "cube-shelf",
            name: "Cube shelf",
            category: "Storage",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [CubeShelfParams::MIN_WIDTH_MM, CubeShelfParams::MAX_WIDTH_MM],
            depth_range_mm: [CubeShelfParams::MIN_DEPTH_MM, CubeShelfParams::MAX_DEPTH_MM],
            height_range_mm: [
                CubeShelfParams::MIN_HEIGHT_MM,
                CubeShelfParams::MAX_HEIGHT_MM,
            ],
            material_slots: &["frame", "shelves", "base"],
            search_aliases: &[
                "cube shelf",
                "cubby",
                "kallax",
                "modular shelf",
                "four-cube shelf",
                "six-cube shelf",
            ],
            presets: CUBE_SHELF_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "table",
            name: "Table",
            category: "Tables",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [TableParams::MIN_WIDTH_MM, TableParams::MAX_WIDTH_MM],
            depth_range_mm: [TableParams::MIN_DEPTH_MM, TableParams::MAX_DEPTH_MM],
            height_range_mm: [TableParams::MIN_HEIGHT_MM, TableParams::MAX_HEIGHT_MM],
            material_slots: &["top", "legs", "frame"],
            search_aliases: &[
                "table",
                "dining table",
                "coffee table",
                "side table",
                "end table",
                "console table",
                "round table",
                "counter table",
                "meeting table",
                "work table",
            ],
            presets: TABLE_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "desk",
            name: "Desk",
            category: "Office",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [DeskParams::MIN_WIDTH_MM, DeskParams::MAX_WIDTH_MM],
            depth_range_mm: [DeskParams::MIN_DEPTH_MM, DeskParams::MAX_DEPTH_MM],
            height_range_mm: [DeskParams::MIN_HEIGHT_MM, DeskParams::MAX_HEIGHT_MM],
            material_slots: &["top", "legs", "frame", "drawers", "handles"],
            search_aliases: &[
                "desk",
                "office desk",
                "writing desk",
                "computer desk",
                "corner desk",
                "l-desk",
                "l-shaped desk",
                "standing desk",
                "sit-stand desk",
            ],
            presets: DESK_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "bed",
            name: "Bed",
            category: "Beds",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [BedParams::MIN_WIDTH_MM, BedParams::MAX_WIDTH_MM],
            depth_range_mm: [BedParams::MIN_DEPTH_MM, BedParams::MAX_DEPTH_MM],
            height_range_mm: [BedParams::MIN_HEIGHT_MM, BedParams::MAX_HEIGHT_MM],
            material_slots: &["frame", "headboard", "mattress", "bedding", "pillows"],
            search_aliases: &[
                "bed",
                "single bed",
                "twin bed",
                "double bed",
                "full bed",
                "queen bed",
                "king bed",
                "super king",
                "daybed",
                "bunk bed",
                "child bed",
            ],
            presets: BED_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "sofa",
            name: "Sofa & Sectional",
            category: "Sofas",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [SofaParams::MIN_WIDTH_MM, SofaParams::MAX_WIDTH_MM],
            depth_range_mm: [SofaParams::MIN_DEPTH_MM, SofaParams::MAX_DEPTH_MM],
            height_range_mm: [SofaParams::MIN_HEIGHT_MM, SofaParams::MAX_HEIGHT_MM],
            material_slots: &["upholstery", "cushions", "base", "frame"],
            search_aliases: &[
                "sofa",
                "couch",
                "loveseat",
                "sectional",
                "l-sofa",
                "corner sofa",
                "settee",
                "chaise",
                "chaise lounge",
                "three-seat sofa",
                "two-seat sofa",
            ],
            presets: SOFA_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "chair",
            name: "Chair",
            category: "Seating",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [ChairParams::MIN_WIDTH_MM, ChairParams::MAX_WIDTH_MM],
            depth_range_mm: [ChairParams::MIN_DEPTH_MM, ChairParams::MAX_DEPTH_MM],
            height_range_mm: [ChairParams::MIN_HEIGHT_MM, ChairParams::MAX_HEIGHT_MM],
            material_slots: &["frame", "upholstery", "base"],
            search_aliases: &[
                "chair",
                "dining chair",
                "armchair",
                "lounge chair",
                "accent chair",
                "bar chair",
                "desk chair",
                "office chair",
                "task chair",
                "visitor chair",
            ],
            presets: CHAIR_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "bench",
            name: "Bench",
            category: "Seating",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [BenchParams::MIN_WIDTH_MM, BenchParams::MAX_WIDTH_MM],
            depth_range_mm: [BenchParams::MIN_DEPTH_MM, BenchParams::MAX_DEPTH_MM],
            height_range_mm: [BenchParams::MIN_HEIGHT_MM, BenchParams::MAX_HEIGHT_MM],
            material_slots: &["frame", "upholstery", "legs"],
            search_aliases: &[
                "bench",
                "entry bench",
                "dining bench",
                "hallway bench",
                "garden bench",
            ],
            presets: BENCH_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "stool",
            name: "Stool",
            category: "Seating",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [StoolParams::MIN_WIDTH_MM, StoolParams::MAX_WIDTH_MM],
            depth_range_mm: [StoolParams::MIN_DEPTH_MM, StoolParams::MAX_DEPTH_MM],
            height_range_mm: [StoolParams::MIN_HEIGHT_MM, StoolParams::MAX_HEIGHT_MM],
            material_slots: &["top", "upholstery", "legs", "frame"],
            search_aliases: &[
                "stool",
                "bar stool",
                "counter stool",
                "kitchen stool",
                "footstool",
            ],
            presets: STOOL_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "ottoman",
            name: "Ottoman & Pouf",
            category: "Seating",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [OttomanParams::MIN_WIDTH_MM, OttomanParams::MAX_WIDTH_MM],
            depth_range_mm: [OttomanParams::MIN_DEPTH_MM, OttomanParams::MAX_DEPTH_MM],
            height_range_mm: [OttomanParams::MIN_HEIGHT_MM, OttomanParams::MAX_HEIGHT_MM],
            material_slots: &["upholstery", "base"],
            search_aliases: &["ottoman", "pouf", "floor pouf", "footrest", "hassock"],
            presets: OTTOMAN_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "rug",
            name: "Area Rug",
            category: "Textiles and decor",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [RugParams::MIN_WIDTH_MM, RugParams::MAX_WIDTH_MM],
            depth_range_mm: [RugParams::MIN_DEPTH_MM, RugParams::MAX_DEPTH_MM],
            height_range_mm: [RugParams::MIN_HEIGHT_MM, RugParams::MAX_HEIGHT_MM],
            material_slots: &["rug", "border"],
            search_aliases: &["rug", "area rug", "carpet", "mat", "runner", "round rug"],
            presets: RUG_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "curtain",
            name: "Curtains",
            category: "Textiles and decor",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [CurtainParams::MIN_WIDTH_MM, CurtainParams::MAX_WIDTH_MM],
            depth_range_mm: [CurtainParams::MIN_DEPTH_MM, CurtainParams::MAX_DEPTH_MM],
            height_range_mm: [CurtainParams::MIN_HEIGHT_MM, CurtainParams::MAX_HEIGHT_MM],
            material_slots: &["fabric", "rod", "rings"],
            search_aliases: &[
                "curtain",
                "curtains",
                "drapes",
                "drapery",
                "window curtains",
            ],
            presets: CURTAIN_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "wall-decor",
            name: "Mirror & Wall Art",
            category: "Textiles and decor",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [WallDecorParams::MIN_WIDTH_MM, WallDecorParams::MAX_WIDTH_MM],
            depth_range_mm: [WallDecorParams::MIN_DEPTH_MM, WallDecorParams::MAX_DEPTH_MM],
            height_range_mm: [
                WallDecorParams::MIN_HEIGHT_MM,
                WallDecorParams::MAX_HEIGHT_MM,
            ],
            material_slots: &["frame", "canvas", "glass", "mat"],
            search_aliases: &[
                "mirror",
                "wall mirror",
                "round mirror",
                "wall art",
                "framed art",
                "painting",
                "poster",
                "picture frame",
                "decor",
            ],
            presets: WALL_DECOR_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "light-switch",
            name: "Light switch",
            category: "Electrical and HVAC",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [
                LightSwitchParams::MIN_WIDTH_MM,
                LightSwitchParams::MAX_WIDTH_MM,
            ],
            depth_range_mm: [
                LightSwitchParams::MIN_DEPTH_MM,
                LightSwitchParams::MAX_DEPTH_MM,
            ],
            height_range_mm: [
                LightSwitchParams::MIN_HEIGHT_MM,
                LightSwitchParams::MAX_HEIGHT_MM,
            ],
            material_slots: &["plate", "switch", "accent"],
            search_aliases: &[
                "light switch",
                "switch",
                "wall switch",
                "decora",
                "toggle switch",
                "rocker switch",
                "dimmer",
                "eu switch",
                "na switch",
                "2-gang switch",
                "electrical",
            ],
            presets: LIGHT_SWITCH_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "receptacle",
            name: "Receptacle",
            category: "Electrical and HVAC",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [
                ReceptacleParams::MIN_WIDTH_MM,
                ReceptacleParams::MAX_WIDTH_MM,
            ],
            depth_range_mm: [
                ReceptacleParams::MIN_DEPTH_MM,
                ReceptacleParams::MAX_DEPTH_MM,
            ],
            height_range_mm: [
                ReceptacleParams::MIN_HEIGHT_MM,
                ReceptacleParams::MAX_HEIGHT_MM,
            ],
            material_slots: &["plate", "outlet", "accent", "indicator"],
            search_aliases: &[
                "receptacle",
                "outlet",
                "wall outlet",
                "socket",
                "plug",
                "power outlet",
                "duplex receptacle",
                "gfci",
                "gfci receptacle",
                "gfi",
                "schuko",
                "eu outlet",
                "usb outlet",
                "electrical",
            ],
            presets: RECEPTACLE_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "kitchen-cabinet",
            name: "Kitchen cabinet",
            category: "Kitchen and bathroom",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [
                KitchenCabinetParams::MIN_WIDTH_MM,
                KitchenCabinetParams::MAX_WIDTH_MM,
            ],
            depth_range_mm: [
                KitchenCabinetParams::MIN_DEPTH_MM,
                KitchenCabinetParams::MAX_DEPTH_MM,
            ],
            height_range_mm: [
                KitchenCabinetParams::MIN_HEIGHT_MM,
                KitchenCabinetParams::MAX_HEIGHT_MM,
            ],
            material_slots: KITCHEN_CABINET_MATERIAL_SLOTS,
            search_aliases: &[
                "kitchen cabinet",
                "base cabinet",
                "kitchen base cabinet",
                "wall cabinet",
                "upper cabinet",
                "kitchen wall cabinet",
                "pantry",
                "pantry cabinet",
                "tall cabinet",
                "sink cabinet",
                "sink base",
                "kitchen island",
                "island",
                "cabinetry",
                "kitchen",
            ],
            presets: KITCHEN_CABINET_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "corner-cabinet",
            name: "Corner cabinet",
            category: "Kitchen and bathroom",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [
                CornerCabinetParams::MIN_WIDTH_MM,
                CornerCabinetParams::MAX_WIDTH_MM,
            ],
            depth_range_mm: [
                CornerCabinetParams::MIN_DEPTH_MM,
                CornerCabinetParams::MAX_DEPTH_MM,
            ],
            height_range_mm: [
                CornerCabinetParams::MIN_HEIGHT_MM,
                CornerCabinetParams::MAX_HEIGHT_MM,
            ],
            material_slots: CORNER_CABINET_MATERIAL_SLOTS,
            search_aliases: &[
                "corner cabinet",
                "kitchen corner cabinet",
                "l corner cabinet",
                "lazy susan",
                "diagonal corner cabinet",
                "upper corner cabinet",
                "kitchen",
            ],
            presets: CORNER_CABINET_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "countertop",
            name: "Countertop",
            category: "Kitchen and bathroom",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [
                CountertopParams::MIN_WIDTH_MM,
                CountertopParams::MAX_WIDTH_MM,
            ],
            depth_range_mm: [
                CountertopParams::MIN_DEPTH_MM,
                CountertopParams::MAX_DEPTH_MM,
            ],
            height_range_mm: [
                CountertopParams::MIN_THICKNESS_MM,
                CountertopParams::MAX_THICKNESS_MM,
            ],
            material_slots: COUNTERTOP_MATERIAL_SLOTS,
            search_aliases: &[
                "countertop",
                "worktop",
                "kitchen counter",
                "counter slab",
                "sink cutout",
                "cooktop cutout",
                "island top",
                "butcher block",
                "quartz",
                "granite",
                "kitchen",
            ],
            presets: COUNTERTOP_PRESETS,
        },
        ParametricArchetypeInfo {
            id: "kitchen-sink",
            name: "Kitchen sink",
            category: "Kitchen and bathroom",
            revision: PARAMETRIC_REVISION_V1,
            width_range_mm: [
                KitchenSinkParams::MIN_WIDTH_MM,
                KitchenSinkParams::MAX_WIDTH_MM,
            ],
            depth_range_mm: [
                KitchenSinkParams::MIN_DEPTH_MM,
                KitchenSinkParams::MAX_DEPTH_MM,
            ],
            height_range_mm: [
                KitchenSinkParams::MIN_HEIGHT_MM,
                KitchenSinkParams::MAX_HEIGHT_MM,
            ],
            material_slots: KITCHEN_SINK_MATERIAL_SLOTS,
            search_aliases: &[
                "kitchen sink",
                "sink",
                "basin",
                "single bowl sink",
                "double bowl sink",
                "undermount sink",
                "farmhouse sink",
                "apron sink",
                "faucet",
                "kitchen",
            ],
            presets: KITCHEN_SINK_PRESETS,
        },
    ];
    ALL
}

/// Looks up metadata for one parametric archetype by stable ID.
pub fn describe_parametric_archetype(id: &str) -> Option<&'static ParametricArchetypeInfo> {
    parametric_archetypes().iter().find(|a| a.id == id)
}

fn l_polygon_normalized(handing: Handing, my: f64, wing_frac: f64) -> Vec<[f64; 2]> {
    match handing {
        Handing::Left => {
            let wx = -0.5 + wing_frac;
            vec![
                [-0.5, -0.5],
                [0.5, -0.5],
                [0.5, my],
                [wx, my],
                [wx, 0.5],
                [-0.5, 0.5],
            ]
        }
        Handing::Right => {
            let wx = 0.5 - wing_frac;
            vec![
                [-0.5, -0.5],
                [0.5, -0.5],
                [0.5, 0.5],
                [wx, 0.5],
                [wx, my],
                [-0.5, my],
            ]
        }
    }
}

fn diagonal_corner_polygon_normalized(handing: Handing, my: f64, wing_frac: f64) -> Vec<[f64; 2]> {
    match handing {
        Handing::Left => {
            let wx = -0.5 + wing_frac;
            vec![[-0.5, -0.5], [0.5, -0.5], [0.5, my], [wx, 0.5], [-0.5, 0.5]]
        }
        Handing::Right => {
            let wx = 0.5 - wing_frac;
            vec![[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [wx, 0.5], [-0.5, my]]
        }
    }
}

fn ellipse_polygon_normalized(segments: usize) -> Vec<[f64; 2]> {
    (0..segments)
        .map(|i| {
            let a = 2.0 * PI * (i as f64) / (segments as f64);
            [0.5 * a.cos(), 0.5 * a.sin()]
        })
        .collect()
}

pub(crate) fn check_range(field: &str, value: f64, min: f64, max: f64) -> Result<(), String> {
    if !value.is_finite() || value < min || value > max {
        return Err(format!(
            "{field} is {value} mm; must be finite and in [{min}, {max}]"
        ));
    }
    Ok(())
}

/// Canonicalizes a finite millimetre value to exact IEEE-754 bits (normalizing
/// `-0.0` to `+0.0`) so two specs share a geometry cache key if and only if the
/// generator receives identical dimension values.
fn canon_mm(mm: f64) -> String {
    let v = if mm == 0.0 { 0.0 } else { mm };
    format!("{:016x}", v.to_bits())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wardrobe_intelligent_door_defaults_and_bounds() {
        for (width, expected) in [(600.0, 1), (1200.0, 2), (1800.0, 3), (2200.0, 4)] {
            let p = WardrobeParams {
                width_mm: width,
                ..Default::default()
            };
            assert_eq!(p.resolved_doors(), expected);
            assert!(p.validate().is_ok());
        }
        let sliding = WardrobeParams {
            width_mm: 900.0,
            door_mechanism: DoorMechanism::Sliding,
            ..Default::default()
        };
        assert_eq!(sliding.resolved_doors(), 2);
        assert!(sliding.validate().is_ok());

        let too_many = WardrobeParams {
            width_mm: 600.0,
            doors: AutoCount::Fixed(4),
            ..Default::default()
        };
        assert!(too_many.validate().is_err());

        let too_many_drawers = WardrobeParams {
            height_mm: 950.0,
            bottom_drawers: 3,
            ..Default::default()
        };
        assert!(too_many_drawers.validate().is_err());
    }

    #[test]
    fn geometry_key_ignores_preset_and_normalizes_dimensions() {
        let a =
            ParametricAsset::wardrobe(WardrobeParams::default(), Some("double-wardrobe".into()));
        let b = ParametricAsset::wardrobe(WardrobeParams::default(), None);
        assert_eq!(a.geometry_key(), b.geometry_key());

        let mut c = a.clone();
        let ParametricKind::Wardrobe(ref mut w) = c.kind else {
            panic!("expected wardrobe");
        };
        w.width_mm = 1800.0;
        assert_ne!(a.geometry_key(), c.geometry_key());
    }

    #[test]
    fn all_storage_archetypes_presets_and_legacy_aliases_validate_and_round_trip() {
        let archetypes = parametric_archetypes();
        assert_eq!(archetypes.len(), 23);
        for arch in archetypes {
            let def = ParametricAsset::from_archetype(arch.id, None).expect("default");
            def.validate().expect("default validates");
            assert_eq!(def.archetype_id(), arch.id);
            let json = serde_json::to_value(&def).expect("serialize");
            let back: ParametricAsset = serde_json::from_value(json).expect("deserialize");
            assert_eq!(back, def);
            for preset in arch.presets {
                let spec = ParametricAsset::from_archetype(arch.id, Some(preset.id))
                    .expect("preset exists");
                spec.validate().expect("preset validates");
                assert_eq!(
                    spec.dimensions_mm(),
                    [preset.width_mm, preset.depth_mm, preset.height_mm]
                );
                if let Some(legacy_id) = preset.legacy_catalog_id {
                    let mapped = ParametricAsset::from_legacy_catalog_id(legacy_id, None)
                        .unwrap_or_else(|| panic!("missing legacy alias: {legacy_id}"));
                    mapped.validate().expect("mapped legacy alias validates");
                }
            }
        }

        // Non-rectangular footprints: L-sectional & L-desk emit 2 exact boxes & 6-vertex polygon.
        for (arch, preset) in [
            ("sofa", "left-sectional"),
            ("sofa", "right-sectional"),
            ("desk", "left-corner-desk"),
            ("desk", "right-corner-desk"),
        ] {
            let spec = ParametricAsset::from_archetype(arch, Some(preset)).unwrap();
            assert_eq!(spec.footprint_boxes_local_mm().len(), 2);
            let poly = spec.footprint_polygon_normalized().expect("L polygon");
            assert_eq!(poly.len(), 6);
        }

        // Exact legacy mapping refuses out-of-range measurements without silent clamping.
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "double-wardrobe",
            [1500.0, 580.0, 2200.0]
        )
        .is_some());
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "double-wardrobe",
            [9000.0, 600.0, 2100.0]
        )
        .is_none());
        assert!(ParametricAsset::from_legacy_catalog_id_exact(
            "refrigerator",
            [650.0, 700.0, 1850.0]
        )
        .is_none());

        // All 20 first-party catalog/v1 Storage IDs map to valid parametric specs.
        for legacy_id in [
            "single-wardrobe",
            "double-wardrobe",
            "triple-wardrobe",
            "low-wardrobe",
            "compact-sideboard",
            "wide-sideboard",
            "shoe-cabinet",
            "compact-tv-stand",
            "wide-tv-stand",
            "three-drawer-dresser",
            "wide-dresser",
            "tall-drawer-chest",
            "small-nightstand",
            "wide-nightstand",
            "two-shelf-bookcase",
            "three-shelf-bookcase",
            "tall-bookcase",
            "low-bookcase",
            "four-cube-shelf",
            "six-cube-shelf",
        ] {
            let spec = ParametricAsset::from_legacy_catalog_id(legacy_id, None)
                .unwrap_or_else(|| panic!("missing legacy storage alias: {legacy_id}"));
            spec.validate()
                .unwrap_or_else(|e| panic!("legacy storage alias {legacy_id} invalid: {e}"));
        }
    }

    #[test]
    fn auto_count_wire_round_trip() {
        let auto_json = serde_json::to_value(AutoCount::Auto).unwrap();
        assert_eq!(auto_json, serde_json::json!("auto"));
        assert_eq!(
            serde_json::from_value::<AutoCount>(auto_json).unwrap(),
            AutoCount::Auto
        );
        let fixed_json = serde_json::to_value(AutoCount::Fixed(3)).unwrap();
        assert_eq!(fixed_json, serde_json::json!(3));
        assert_eq!(
            serde_json::from_value::<AutoCount>(fixed_json).unwrap(),
            AutoCount::Fixed(3)
        );
    }
}
