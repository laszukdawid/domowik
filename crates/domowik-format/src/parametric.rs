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
use crate::{is_well_formed_digest, PLACEHOLDER_ASSET_DIGEST};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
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
            _ => None,
        }
    }

    /// Maps a legacy first-party `catalog/v1` slug to its parametric equivalent,
    /// optionally overriding overall exterior dimensions (e.g. from Room Survey).
    pub fn from_legacy_catalog_id(
        catalog_id: &str,
        measured_dims_mm: Option<[f64; 3]>,
    ) -> Option<Self> {
        let mut spec = match catalog_id {
            "single-wardrobe" | "double-wardrobe" | "triple-wardrobe" | "low-wardrobe" => {
                Self::from_archetype("wardrobe", Some(catalog_id))?
            }
            "compact-sideboard" | "wide-sideboard" | "shoe-cabinet" | "compact-tv-stand"
            | "wide-tv-stand" => Self::from_archetype("sideboard", Some(catalog_id))?,
            "three-drawer-dresser" | "wide-dresser" | "tall-drawer-chest" => {
                Self::from_archetype("dresser", Some(catalog_id))?
            }
            "small-nightstand" | "wide-nightstand" => {
                Self::from_archetype("nightstand", Some(catalog_id))?
            }
            "two-shelf-bookcase" | "three-shelf-bookcase" | "tall-bookcase" | "low-bookcase" => {
                Self::from_archetype("bookcase", Some(catalog_id))?
            }
            "four-cube-shelf" | "six-cube-shelf" => {
                Self::from_archetype("cube-shelf", Some(catalog_id))?
            }
            _ => return None,
        };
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
        }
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
        }
    }

    /// Default semantic [`AssetRole`] for 2D layers and symbols.
    pub fn default_role(&self) -> AssetRole {
        match &self.kind {
            ParametricKind::Wardrobe(_)
            | ParametricKind::Sideboard(_)
            | ParametricKind::Dresser(_)
            | ParametricKind::Nightstand(_)
            | ParametricKind::Bookcase(_)
            | ParametricKind::CubeShelf(_) => AssetRole::Furniture,
        }
    }

    /// Default authoritative [`AssetAttachment`].
    pub fn default_attachment(&self) -> AssetAttachment {
        match &self.kind {
            ParametricKind::Wardrobe(_)
            | ParametricKind::Sideboard(_)
            | ParametricKind::Dresser(_)
            | ParametricKind::Nightstand(_)
            | ParametricKind::Bookcase(_)
            | ParametricKind::CubeShelf(_) => AssetAttachment::Floor,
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
    ];
    ALL
}

/// Looks up metadata for one parametric archetype by stable ID.
pub fn describe_parametric_archetype(id: &str) -> Option<&'static ParametricArchetypeInfo> {
    parametric_archetypes().iter().find(|a| a.id == id)
}

fn check_range(field: &str, value: f64, min: f64, max: f64) -> Result<(), String> {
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
        assert_eq!(archetypes.len(), 6);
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
            }
        }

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
