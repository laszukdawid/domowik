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

/// Tagged parametric archetype variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "archetype", rename_all = "camelCase")]
pub enum ParametricKind {
    Wardrobe(WardrobeParams),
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
            _ => return None,
        };
        if let Some([w, d, h]) = measured_dims_mm {
            spec.set_dimensions_mm(w, d, h);
        }
        Some(spec)
    }

    /// Stable archetype identifier token.
    pub fn archetype_id(&self) -> &'static str {
        match &self.kind {
            ParametricKind::Wardrobe(_) => "wardrobe",
        }
    }

    /// Default human-readable display name for newly placed instances.
    pub fn default_display_name(&self) -> &'static str {
        match &self.kind {
            ParametricKind::Wardrobe(_) => "Wardrobe",
        }
    }

    /// Default semantic [`AssetRole`] for 2D layers and symbols.
    pub fn default_role(&self) -> AssetRole {
        match &self.kind {
            ParametricKind::Wardrobe(_) => AssetRole::Furniture,
        }
    }

    /// Default authoritative [`AssetAttachment`].
    pub fn default_attachment(&self) -> AssetAttachment {
        match &self.kind {
            ParametricKind::Wardrobe(_) => AssetAttachment::Floor,
        }
    }

    /// Overall exterior physical dimensions `[width_mm, depth_mm, height_mm]`.
    pub fn dimensions_mm(&self) -> [f64; 3] {
        match &self.kind {
            ParametricKind::Wardrobe(w) => [w.width_mm, w.depth_mm, w.height_mm],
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

/// Registry of all supported parametric furniture archetypes.
pub fn parametric_archetypes() -> &'static [ParametricArchetypeInfo] {
    static ALL: &[ParametricArchetypeInfo] = &[ParametricArchetypeInfo {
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
    }];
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
        let ParametricKind::Wardrobe(ref mut w) = c.kind;
        w.width_mm = 1800.0;
        assert_ne!(a.geometry_key(), c.geometry_key());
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
