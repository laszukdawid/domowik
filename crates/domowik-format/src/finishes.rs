//! Native architectural surface finishes: explicit procedural pattern
//! vocabulary ([`SurfaceFinishSpec`]), room floor finish zones
//! ([`FloorFinishZone`]), and wall finish regions ([`WallFinishRegion`]).
//!
//! All coordinates and physical dimensions are millimetres in Domowik's
//! right-handed plan space (`+X` east, `+Y` north; `+Z` up from the host
//! level's finished floor).
//!
//! # Backward compatibility (FORMAT-SPEC §8 U2)
//!
//! - `FloorFinishZone` lists are stored under `RoomRecord.unknown["floorFinishZones"]`,
//!   preserving `RoomRecord.floor_style_ref` for legacy readers and keeping
//!   existing rooms byte-identical when no zones exist.
//! - `WallFinishRegion` lists are stored under `Wall.unknown["wallFinishRegions"]`,
//!   preserving `color`, `colorLeft`, and `colorRight` for legacy readers.
//! - No `.domo` schema version bump or new entity kind is required.
//!
//! # Geometry & numerical guarantees
//!
//! - Validation predicates (`is_simple_polygon`, `floor_finish_zones_overlap`)
//!   use a Shewchuk-style floating-point filter escalating to an exact
//!   fixed-point integer determinant over all finite binary64 coordinates.
//! - [`partition_room_floor_finishes`] runs a deterministic, snap-rounded
//!   planar arrangement on Domowik's ratified topology grid
//!   ([`crate::JOIN_COINCIDENCE_MM`] = 2⁻¹⁰ mm), guaranteeing non-overlapping
//!   output polygons with canonical CCW outer rings and CW hole rings.
//! - [`wall_finish_region_rectangles_excluding_openings`] performs exact
//!   axis-aligned rectangle subtraction in wall-local `(s_mm, z_mm)` space.

use crate::appearance::RgbColor;
use crate::layout::FloorFinish;
use crate::{
    topology_cell, Opening, Point, RoomRecord, Side, Wall, COORD_BOUND_MM, DIMENSION_CAP_MM,
    JOIN_COINCIDENCE_MM,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;

/// Flat-map key storing [`FloorFinishZone`] entries on [`RoomRecord::unknown`].
pub const FLOOR_FINISH_ZONES_FIELD: &str = "floorFinishZones";

/// Flat-map key storing [`WallFinishRegion`] entries on [`Wall::unknown`].
pub const WALL_FINISH_REGIONS_FIELD: &str = "wallFinishRegions";

/// Maximum secondary colour entries permitted in [`SurfaceFinishSpec::palette`].
pub const MAX_FINISH_PALETTE_LEN: usize = 8;

/// Oriented wall face selector (`Left` = `+n̂`, `Right` = `−n̂`).
pub type WallSide = Side;

fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn positive_dim(v: f64) -> bool {
    v.is_finite() && v > 0.0 && v <= DIMENSION_CAP_MM
}

fn non_negative_dim(v: f64) -> bool {
    v.is_finite() && (0.0..=DIMENSION_CAP_MM).contains(&v)
}

/// Explicit procedural surface pattern vocabulary, replacing colour heuristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SurfaceFinishPattern {
    Solid,
    CeramicTile,
    MosaicLinear,
    GraniteSpeckled,
    WoodPlank,
}

impl SurfaceFinishPattern {
    /// Canonical kebab-case wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::CeramicTile => "ceramic-tile",
            Self::MosaicLinear => "mosaic-linear",
            Self::GraniteSpeckled => "granite-speckled",
            Self::WoodPlank => "wood-plank",
        }
    }

    /// Parses kebab-case, snake_case, or camelCase pattern spellings.
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "solid" => Some(Self::Solid),
            "ceramic-tile" | "ceramic_tile" | "ceramictile" => Some(Self::CeramicTile),
            "mosaic-linear" | "mosaic_linear" | "mosaiclinear" => Some(Self::MosaicLinear),
            "granite-speckled" | "granite_speckled" | "granitespeckled" => {
                Some(Self::GraniteSpeckled)
            }
            "wood-plank" | "wood_plank" | "woodplank" => Some(Self::WoodPlank),
            _ => None,
        }
    }
}

/// Explicit procedural finish specification shared by floor zones, wall
/// finish regions, and preset resolution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceFinishSpec {
    pub pattern: SurfaceFinishPattern,
    /// Primary `#RRGGBB` sRGB base colour.
    pub base_color: String,
    /// Physical `[width_mm, height_mm]` of a tile, plank, or mosaic strip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_mm: Option<[f64; 2]>,
    /// Joint / grout width in millimetres (`>= 0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grout_mm: Option<f64>,
    /// Optional `#RRGGBB` grout/joint colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grout_color: Option<String>,
    /// Pattern orientation in degrees CCW (default `0.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub rotation_deg: f64,
    /// Optional PBR surface roughness in `[0.0, 1.0]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f64>,
    /// Deterministic visual variation seed (default `0`).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub seed: u32,
    /// Optional secondary `#RRGGBB` colours (at most [`MAX_FINISH_PALETTE_LEN`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<String>,
}

impl SurfaceFinishSpec {
    /// Constructs a solid colour finish specification.
    pub fn solid(base_color: impl Into<String>) -> Self {
        Self {
            pattern: SurfaceFinishPattern::Solid,
            base_color: base_color.into(),
            module_mm: None,
            grout_mm: None,
            grout_color: None,
            rotation_deg: 0.0,
            roughness: None,
            seed: 0,
            palette: Vec::new(),
        }
    }

    /// Resolves a built-in floor preset ID (backward-compatible with
    /// [`FloorFinish::resolve`]) or a `#RRGGBB` hex colour into an explicit
    /// [`SurfaceFinishSpec`]. Unrecognized opaque style tokens return `None`
    /// without error so external style references remain untouched.
    pub fn from_preset(token: &str) -> Option<Self> {
        let spec = match token {
            "wood-oak" => Self {
                pattern: SurfaceFinishPattern::WoodPlank,
                base_color: "#C6A072".to_owned(),
                module_mm: Some([1200.0, 180.0]),
                grout_mm: Some(1.5),
                grout_color: Some("#7B5B3B".to_owned()),
                rotation_deg: 0.0,
                roughness: Some(0.55),
                seed: 0,
                palette: vec!["#BA9364".to_owned(), "#D1AE82".to_owned()],
            },
            "wood-light" => Self {
                pattern: SurfaceFinishPattern::WoodPlank,
                base_color: "#DEC8A5".to_owned(),
                module_mm: Some([1200.0, 180.0]),
                grout_mm: Some(1.5),
                grout_color: Some("#9E8768".to_owned()),
                rotation_deg: 0.0,
                roughness: Some(0.55),
                seed: 0,
                palette: vec!["#D3BC97".to_owned(), "#E7D4B6".to_owned()],
            },
            "wood-walnut" => Self {
                pattern: SurfaceFinishPattern::WoodPlank,
                base_color: "#7C583B".to_owned(),
                module_mm: Some([1200.0, 180.0]),
                grout_mm: Some(1.5),
                grout_color: Some("#4A321F".to_owned()),
                rotation_deg: 0.0,
                roughness: Some(0.52),
                seed: 0,
                palette: vec!["#6C4B31".to_owned(), "#8B6547".to_owned()],
            },
            "tile-light" => Self {
                pattern: SurfaceFinishPattern::CeramicTile,
                base_color: "#DCD8CE".to_owned(),
                module_mm: Some([600.0, 600.0]),
                grout_mm: Some(3.0),
                grout_color: Some("#B8B4AA".to_owned()),
                rotation_deg: 0.0,
                roughness: Some(0.32),
                seed: 0,
                palette: Vec::new(),
            },
            "tile-slate" => Self {
                pattern: SurfaceFinishPattern::CeramicTile,
                base_color: "#60666E".to_owned(),
                module_mm: Some([600.0, 600.0]),
                grout_mm: Some(3.0),
                grout_color: Some("#3F444B".to_owned()),
                rotation_deg: 0.0,
                roughness: Some(0.45),
                seed: 0,
                palette: Vec::new(),
            },
            "carpet-beige" => Self {
                pattern: SurfaceFinishPattern::Solid,
                base_color: "#CFC2AC".to_owned(),
                module_mm: None,
                grout_mm: None,
                grout_color: None,
                rotation_deg: 0.0,
                roughness: Some(0.92),
                seed: 0,
                palette: Vec::new(),
            },
            "carpet-grey" => Self {
                pattern: SurfaceFinishPattern::Solid,
                base_color: "#9A9D9E".to_owned(),
                module_mm: None,
                grout_mm: None,
                grout_color: None,
                rotation_deg: 0.0,
                roughness: Some(0.92),
                seed: 0,
                palette: Vec::new(),
            },
            "concrete" => Self {
                pattern: SurfaceFinishPattern::GraniteSpeckled,
                base_color: "#A9AAA6".to_owned(),
                module_mm: None,
                grout_mm: None,
                grout_color: None,
                rotation_deg: 0.0,
                roughness: Some(0.65),
                seed: 0,
                palette: vec!["#9E9F9B".to_owned(), "#B4B5B1".to_owned()],
            },
            other => {
                let color = RgbColor::parse(other).ok()?;
                Self::solid(color.hex())
            }
        };
        Some(spec)
    }

    /// Resolves a [`FloorFinish`] preset or custom colour into a [`SurfaceFinishSpec`].
    pub fn from_floor_finish(finish: FloorFinish) -> Self {
        Self::from_preset(finish.id).unwrap_or_else(|| Self::solid(finish.color.hex()))
    }

    /// Parses and returns the primary [`RgbColor`].
    pub fn base_rgb(&self) -> Result<RgbColor, String> {
        RgbColor::parse(&self.base_color)
    }

    /// Parses and returns the optional grout [`RgbColor`].
    pub fn grout_rgb(&self) -> Result<Option<RgbColor>, String> {
        self.grout_color.as_deref().map(RgbColor::parse).transpose()
    }

    /// Parses and returns the secondary palette colours.
    pub fn palette_rgb(&self) -> Result<Vec<RgbColor>, String> {
        self.palette.iter().map(|c| RgbColor::parse(c)).collect()
    }

    /// Validates all colours, numeric ranges, and palette bounds.
    pub fn validate(&self) -> Result<(), String> {
        RgbColor::parse(&self.base_color)
            .map_err(|e| format!("finish baseColor {:?}: {e}", self.base_color))?;
        if let Some([w, h]) = self.module_mm {
            if !positive_dim(w) || !positive_dim(h) {
                return Err(format!(
                    "finish moduleMm [{w}, {h}] must have finite positive components <= {DIMENSION_CAP_MM}"
                ));
            }
        }
        if let Some(g) = self.grout_mm {
            if !non_negative_dim(g) {
                return Err(format!(
                    "finish groutMm {g} must be finite and in [0, {DIMENSION_CAP_MM}]"
                ));
            }
        }
        if let Some(ref c) = self.grout_color {
            RgbColor::parse(c).map_err(|e| format!("finish groutColor {c:?}: {e}"))?;
        }
        if !self.rotation_deg.is_finite() {
            return Err("finish rotationDeg must be finite".into());
        }
        if let Some(r) = self.roughness {
            if !r.is_finite() || !(0.0..=1.0).contains(&r) {
                return Err(format!(
                    "finish roughness {r} must be finite and in [0.0, 1.0]"
                ));
            }
        }
        if self.palette.len() > MAX_FINISH_PALETTE_LEN {
            return Err(format!(
                "finish palette has {} entries; maximum is {MAX_FINISH_PALETTE_LEN}",
                self.palette.len()
            ));
        }
        for (i, c) in self.palette.iter().enumerate() {
            RgbColor::parse(c).map_err(|e| format!("finish palette[{i}] {c:?}: {e}"))?;
        }
        Ok(())
    }

    /// Validates and returns a canonical copy with uppercase `#RRGGBB` strings
    /// and normalized `+0.0` zeros (FORMAT-SPEC §3.2).
    pub fn canonicalized(&self) -> Result<Self, String> {
        self.validate()?;
        Ok(Self {
            pattern: self.pattern,
            base_color: RgbColor::parse(&self.base_color)?.hex(),
            module_mm: self
                .module_mm
                .map(|[w, h]| [normalize_zero(w), normalize_zero(h)]),
            grout_mm: self.grout_mm.map(normalize_zero),
            grout_color: self
                .grout_color
                .as_deref()
                .map(|c| RgbColor::parse(c).map(RgbColor::hex))
                .transpose()?,
            rotation_deg: normalize_zero(self.rotation_deg),
            roughness: self.roughness.map(normalize_zero),
            seed: self.seed,
            palette: self
                .palette
                .iter()
                .map(|c| RgbColor::parse(c).map(RgbColor::hex))
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

/// An editable floor finish override polygon owned by a [`RoomRecord`].
///
/// Overrides the surface finish within its polygon without splitting the room,
/// altering room area or topology, or adding physical thickness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FloorFinishZone {
    pub id: Uuid,
    /// Open ring of simple polygon vertices in plan millimetres (`>= 3`).
    pub vertices_mm: Vec<[f64; 2]>,
    pub finish: SurfaceFinishSpec,
}

impl FloorFinishZone {
    pub fn new(vertices_mm: Vec<[f64; 2]>, finish: SurfaceFinishSpec) -> Self {
        Self {
            id: Uuid::now_v7(),
            vertices_mm,
            finish,
        }
    }

    /// Validates vertex bounds, polygon simplicity, and finish specification.
    pub fn validate(&self) -> Result<(), String> {
        self.finish.validate()?;
        validate_simple_polygon(&self.vertices_mm)
            .map_err(|e| format!("floor finish zone {}: {e}", self.id))
    }

    /// Validates and normalizes hex colours and `-0.0` coordinates.
    pub fn canonicalized(&self) -> Result<Self, String> {
        self.validate()?;
        Ok(Self {
            id: self.id,
            vertices_mm: self
                .vertices_mm
                .iter()
                .map(|&[x, y]| [normalize_zero(x), normalize_zero(y)])
                .collect(),
            finish: self.finish.canonicalized()?,
        })
    }
}

/// An editable rectangular surface finish region (e.g. kitchen backsplash,
/// wainscot, accent panel) hosted on one oriented face of a [`Wall`].
///
/// Coordinates are wall-local millimetres:
/// - `start_mm`, `end_mm`: distance along the wall centre line from `startMm`
///   toward `endMm`, with `0 <= start_mm < end_mm <= wall.length_mm()`.
/// - `bottom_mm`, `top_mm`: elevation above the host level's finished floor,
///   with `0 <= bottom_mm < top_mm <= wall.height_mm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WallFinishRegion {
    pub id: Uuid,
    pub side: WallSide,
    pub start_mm: f64,
    pub end_mm: f64,
    pub bottom_mm: f64,
    pub top_mm: f64,
    pub finish: SurfaceFinishSpec,
}

impl WallFinishRegion {
    pub fn new(
        side: WallSide,
        start_mm: f64,
        end_mm: f64,
        bottom_mm: f64,
        top_mm: f64,
        finish: SurfaceFinishSpec,
    ) -> Self {
        Self {
            id: Uuid::now_v7(),
            side,
            start_mm,
            end_mm,
            bottom_mm,
            top_mm,
            finish,
        }
    }

    /// Wall-local rectangle `[start_mm, end_mm] × [bottom_mm, top_mm]`.
    pub fn rect(&self) -> WallSurfaceRect {
        WallSurfaceRect {
            start_mm: self.start_mm,
            end_mm: self.end_mm,
            bottom_mm: self.bottom_mm,
            top_mm: self.top_mm,
        }
    }

    /// Validates extents against a host wall of length `wall_length_mm` and
    /// height `wall_height_mm`.
    pub fn validate_for_wall(
        &self,
        wall_length_mm: f64,
        wall_height_mm: f64,
    ) -> Result<(), String> {
        self.finish
            .validate()
            .map_err(|e| format!("wall finish region {}: {e}", self.id))?;
        if !self.start_mm.is_finite() || !self.end_mm.is_finite() {
            return Err(format!(
                "wall finish region {}: startMm and endMm must be finite",
                self.id
            ));
        }
        if self.start_mm < 0.0 || self.start_mm >= self.end_mm {
            return Err(format!(
                "wall finish region {}: require 0 <= startMm < endMm (got {}..{})",
                self.id, self.start_mm, self.end_mm
            ));
        }
        if wall_length_mm.is_finite() && wall_length_mm > 0.0 && self.end_mm > wall_length_mm {
            return Err(format!(
                "wall finish region {}: endMm ({}) exceeds host wall length ({wall_length_mm})",
                self.id, self.end_mm
            ));
        }
        if !self.bottom_mm.is_finite() || !self.top_mm.is_finite() {
            return Err(format!(
                "wall finish region {}: bottomMm and topMm must be finite",
                self.id
            ));
        }
        if self.bottom_mm < 0.0 || self.bottom_mm >= self.top_mm || self.top_mm > DIMENSION_CAP_MM {
            return Err(format!(
                "wall finish region {}: require 0 <= bottomMm < topMm <= {DIMENSION_CAP_MM} (got {}..{})",
                self.id, self.bottom_mm, self.top_mm
            ));
        }
        if wall_height_mm.is_finite() && wall_height_mm > 0.0 && self.top_mm > wall_height_mm {
            return Err(format!(
                "wall finish region {}: topMm ({}) exceeds host wall height ({wall_height_mm})",
                self.id, self.top_mm
            ));
        }
        Ok(())
    }

    /// Validates against host bounds and normalizes hex strings and `-0.0`.
    pub fn canonicalized_for_wall(
        &self,
        wall_length_mm: f64,
        wall_height_mm: f64,
    ) -> Result<Self, String> {
        self.validate_for_wall(wall_length_mm, wall_height_mm)?;
        Ok(Self {
            id: self.id,
            side: self.side,
            start_mm: normalize_zero(self.start_mm),
            end_mm: normalize_zero(self.end_mm),
            bottom_mm: normalize_zero(self.bottom_mm),
            top_mm: normalize_zero(self.top_mm),
            finish: self.finish.canonicalized()?,
        })
    }
}

// ----------------------------------------------------------------- Entity I/O

/// Reads optional `floorFinishZones` from a [`RoomRecord`]'s flat field map.
/// Absent field returns an empty vector.
pub fn room_floor_finish_zones(room: &RoomRecord) -> Result<Vec<FloorFinishZone>, String> {
    let Some(value) = room.unknown.get(FLOOR_FINISH_ZONES_FIELD) else {
        return Ok(Vec::new());
    };
    serde_json::from_value(value.clone())
        .map_err(|e| format!("malformed {FLOOR_FINISH_ZONES_FIELD}: {e}"))
}

/// Validates, canonicalizes, and writes `floorFinishZones` onto `room`'s flat
/// field map. Clears the key when `zones` is empty so rooms without zones stay
/// byte-identical to legacy documents.
pub fn set_room_floor_finish_zones(
    room: &mut RoomRecord,
    zones: Vec<FloorFinishZone>,
) -> Result<(), String> {
    if zones.is_empty() {
        room.unknown.remove(FLOOR_FINISH_ZONES_FIELD);
        return Ok(());
    }
    let mut canonical = Vec::with_capacity(zones.len());
    let mut ids = BTreeSet::new();
    for zone in zones {
        if !ids.insert(zone.id) {
            return Err(format!("duplicate floorFinishZone id {}", zone.id));
        }
        canonical.push(zone.canonicalized()?);
    }
    for (i, a) in canonical.iter().enumerate() {
        for b in canonical.iter().skip(i + 1) {
            if floor_finish_zones_overlap(&a.vertices_mm, &b.vertices_mm) {
                return Err(format!("floor finish zones {} and {} overlap", a.id, b.id));
            }
        }
    }
    let value = serde_json::to_value(&canonical)
        .map_err(|e| format!("failed to serialise {FLOOR_FINISH_ZONES_FIELD}: {e}"))?;
    room.unknown
        .insert(FLOOR_FINISH_ZONES_FIELD.to_owned(), value);
    Ok(())
}

/// Validates all `floorFinishZones` on `room`: schema, simple polygons,
/// unique zone IDs, and non-overlapping zone interiors.
pub fn validate_room_floor_finish_zones(room: &RoomRecord) -> Result<(), String> {
    let zones = room_floor_finish_zones(room)?;
    let mut ids = BTreeSet::new();
    for zone in &zones {
        if !ids.insert(zone.id) {
            return Err(format!("duplicate floorFinishZone id {}", zone.id));
        }
        zone.validate()?;
    }
    for (i, a) in zones.iter().enumerate() {
        for b in zones.iter().skip(i + 1) {
            if floor_finish_zones_overlap(&a.vertices_mm, &b.vertices_mm) {
                return Err(format!("floor finish zones {} and {} overlap", a.id, b.id));
            }
        }
    }
    Ok(())
}

/// Reads optional `wallFinishRegions` from a [`Wall`]'s flat field map.
/// Absent field returns an empty vector.
pub fn wall_finish_regions(wall: &Wall) -> Result<Vec<WallFinishRegion>, String> {
    let Some(value) = wall.unknown.get(WALL_FINISH_REGIONS_FIELD) else {
        return Ok(Vec::new());
    };
    serde_json::from_value(value.clone())
        .map_err(|e| format!("malformed {WALL_FINISH_REGIONS_FIELD}: {e}"))
}

/// Validates, canonicalizes, and writes `wallFinishRegions` onto `wall`'s flat
/// field map. Clears the key when `regions` is empty so walls without finish
/// regions stay byte-identical to legacy documents.
pub fn set_wall_finish_regions(
    wall: &mut Wall,
    regions: Vec<WallFinishRegion>,
) -> Result<(), String> {
    if regions.is_empty() {
        wall.unknown.remove(WALL_FINISH_REGIONS_FIELD);
        return Ok(());
    }
    let wall_len = wall.length_mm();
    let wall_height = wall.height_mm;
    let mut canonical = Vec::with_capacity(regions.len());
    let mut ids = BTreeSet::new();
    for region in regions {
        if !ids.insert(region.id) {
            return Err(format!("duplicate wallFinishRegion id {}", region.id));
        }
        canonical.push(region.canonicalized_for_wall(wall_len, wall_height)?);
    }
    for (i, a) in canonical.iter().enumerate() {
        for b in canonical.iter().skip(i + 1) {
            if wall_finish_regions_overlap(a, b) {
                return Err(format!(
                    "wall finish regions {} and {} overlap on {:?} face",
                    a.id, b.id, a.side
                ));
            }
        }
    }
    let value = serde_json::to_value(&canonical)
        .map_err(|e| format!("failed to serialise {WALL_FINISH_REGIONS_FIELD}: {e}"))?;
    wall.unknown
        .insert(WALL_FINISH_REGIONS_FIELD.to_owned(), value);
    Ok(())
}

/// Validates all `wallFinishRegions` on `wall`: schema, host extent bounds,
/// unique region IDs, and non-overlapping regions on the same wall face.
/// Regions on opposite faces (`Left` vs `Right`) are independent.
pub fn validate_wall_finish_regions(wall: &Wall) -> Result<(), String> {
    let regions = wall_finish_regions(wall)?;
    let wall_len = wall.length_mm();
    let wall_height = wall.height_mm;
    let mut ids = BTreeSet::new();
    for region in &regions {
        if !ids.insert(region.id) {
            return Err(format!("duplicate wallFinishRegion id {}", region.id));
        }
        region.validate_for_wall(wall_len, wall_height)?;
    }
    for (i, a) in regions.iter().enumerate() {
        for b in regions.iter().skip(i + 1) {
            if wall_finish_regions_overlap(a, b) {
                return Err(format!(
                    "wall finish regions {} and {} overlap on {:?} face",
                    a.id, b.id, a.side
                ));
            }
        }
    }
    Ok(())
}

/// True iff `a` and `b` are on the same wall side and their horizontal AND
/// vertical open intervals both intersect with positive extent.
pub fn wall_finish_regions_overlap(a: &WallFinishRegion, b: &WallFinishRegion) -> bool {
    a.side == b.side
        && a.start_mm < b.end_mm
        && b.start_mm < a.end_mm
        && a.bottom_mm < b.top_mm
        && b.bottom_mm < a.top_mm
}

// ------------------------------------------------ Wall opening subtraction

/// An axis-aligned rectangle in wall-local `(s_mm, z_mm)` coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallSurfaceRect {
    pub start_mm: f64,
    pub end_mm: f64,
    pub bottom_mm: f64,
    pub top_mm: f64,
}

impl WallSurfaceRect {
    pub const fn new(start_mm: f64, end_mm: f64, bottom_mm: f64, top_mm: f64) -> Self {
        Self {
            start_mm,
            end_mm,
            bottom_mm,
            top_mm,
        }
    }

    /// Surface area in square millimetres.
    pub fn area_mm2(self) -> f64 {
        (self.end_mm - self.start_mm).max(0.0) * (self.top_mm - self.bottom_mm).max(0.0)
    }

    /// Converts a hosted [`Opening`] into its wall-local `(s_mm, z_mm)`
    /// aperture rectangle given its host wall's centre-line length.
    pub fn from_opening(opening: &Opening, wall_length_mm: f64) -> Option<Self> {
        let (u0, u1) = opening.span(wall_length_mm)?;
        let start_mm = u0 * wall_length_mm;
        let end_mm = u1 * wall_length_mm;
        let bottom_mm = opening.sill_mm;
        let top_mm = opening.sill_mm + opening.height_mm;
        if !(start_mm.is_finite()
            && end_mm.is_finite()
            && bottom_mm.is_finite()
            && top_mm.is_finite()
            && end_mm > start_mm
            && top_mm > bottom_mm)
        {
            return None;
        }
        Some(Self {
            start_mm,
            end_mm,
            bottom_mm,
            top_mm,
        })
    }
}

/// Splits a rectangular [`WallFinishRegion`] around zero or more wall openings
/// in wall-local `(s_mm, z_mm)` coordinates.
///
/// Output rectangles are guaranteed pairwise disjoint with positive area, exact
/// area conservation, and deterministic ascending `(start_mm, bottom_mm,
/// end_mm, top_mm)` order.
pub fn wall_finish_region_rectangles_excluding_openings(
    region: &WallFinishRegion,
    wall_openings: &[WallSurfaceRect],
) -> Vec<WallSurfaceRect> {
    let base = region.rect();
    if !(base.start_mm.is_finite()
        && base.end_mm.is_finite()
        && base.bottom_mm.is_finite()
        && base.top_mm.is_finite()
        && base.end_mm > base.start_mm
        && base.top_mm > base.bottom_mm)
    {
        return Vec::new();
    }

    let mut pieces = vec![base];
    for &cut in wall_openings {
        if !(cut.start_mm.is_finite()
            && cut.end_mm.is_finite()
            && cut.bottom_mm.is_finite()
            && cut.top_mm.is_finite()
            && cut.end_mm > cut.start_mm
            && cut.top_mm > cut.bottom_mm)
        {
            continue;
        }
        let mut next = Vec::with_capacity(pieces.len() + 3);
        for piece in pieces {
            if cut.end_mm <= piece.start_mm
                || cut.start_mm >= piece.end_mm
                || cut.top_mm <= piece.bottom_mm
                || cut.bottom_mm >= piece.top_mm
            {
                next.push(piece);
                continue;
            }
            let ix0 = piece.start_mm.max(cut.start_mm);
            let ix1 = piece.end_mm.min(cut.end_mm);
            let iz0 = piece.bottom_mm.max(cut.bottom_mm);
            let iz1 = piece.top_mm.min(cut.top_mm);
            if ix0 > piece.start_mm {
                next.push(WallSurfaceRect::new(
                    piece.start_mm,
                    ix0,
                    piece.bottom_mm,
                    piece.top_mm,
                ));
            }
            if piece.end_mm > ix1 {
                next.push(WallSurfaceRect::new(
                    ix1,
                    piece.end_mm,
                    piece.bottom_mm,
                    piece.top_mm,
                ));
            }
            if iz0 > piece.bottom_mm {
                next.push(WallSurfaceRect::new(ix0, ix1, piece.bottom_mm, iz0));
            }
            if piece.top_mm > iz1 {
                next.push(WallSurfaceRect::new(ix0, ix1, iz1, piece.top_mm));
            }
        }
        pieces = next;
        if pieces.is_empty() {
            break;
        }
    }

    pieces.sort_by(|a, b| {
        a.start_mm
            .total_cmp(&b.start_mm)
            .then_with(|| a.bottom_mm.total_cmp(&b.bottom_mm))
            .then_with(|| a.end_mm.total_cmp(&b.end_mm))
            .then_with(|| a.top_mm.total_cmp(&b.top_mm))
    });
    pieces
}

/// Convenience wrapper converting hosted [`Opening`] entities on `wall` into
/// wall-local aperture rectangles and subtracting them from `region`.
pub fn wall_finish_region_rectangles_on_wall(
    region: &WallFinishRegion,
    wall: &Wall,
    openings: &[Opening],
) -> Vec<WallSurfaceRect> {
    let wall_len = wall.length_mm();
    let rects: Vec<WallSurfaceRect> = openings
        .iter()
        .filter(|o| o.host_wall_id == wall.id)
        .filter_map(|o| WallSurfaceRect::from_opening(o, wall_len))
        .collect();
    wall_finish_region_rectangles_excluding_openings(region, &rects)
}

// ---------------------------------------------- Exact 2D orientation & tests

/// Exact sign of `(b - a) × (c - a)` for all finite binary64 coordinates.
///
/// Uses a fast floating-point filter first and escalates to exact fixed-point
/// arithmetic on ambiguous/near-collinear inputs.
fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Ordering {
    let dx1 = b[0] - a[0];
    let dy1 = b[1] - a[1];
    let dx2 = c[0] - a[0];
    let dy2 = c[1] - a[1];
    let left = dx1 * dy2;
    let right = dy1 * dx2;
    let det = left - right;
    let sum = left.abs() + right.abs();
    // Shewchuk's Stage-A error bound: `(3 + 16ε)ε ≈ 3.3306690738754716e-16`.
    const ERR_BOUND: f64 = 3.330_669_073_875_471_6e-16;
    if det.is_finite() && sum.is_finite() && det.abs() > ERR_BOUND * sum {
        return if det > 0.0 {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    exact_orient2d(a, b, c)
}

/// Exact integer fixed-point fallback for `(b - a) × (c - a)` over all finite `f64`.
fn exact_orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Ordering {
    const MIN_EXP: i32 = -2148;
    const MAX_EXP: i32 = 1942;
    const SPAN_BITS: usize = (MAX_EXP - MIN_EXP) as usize + 106 + 3;
    const LIMBS: usize = SPAN_BITS.div_ceil(64);

    fn split_f64(v: f64) -> (bool, u64, i32) {
        let bits = v.to_bits();
        let neg = (bits >> 63) != 0;
        let exp = ((bits >> 52) & 0x7ff) as i32;
        let frac = bits & ((1u64 << 52) - 1);
        if exp == 0 {
            if frac == 0 {
                (false, 0, 0)
            } else {
                (neg, frac, -1074)
            }
        } else {
            (neg, frac | (1u64 << 52), exp - 1075)
        }
    }

    fn add_limb(limbs: &mut [u64; LIMBS], mut idx: usize, mut carry: u64) {
        while carry != 0 {
            let (sum, overflow) = limbs[idx].overflowing_add(carry);
            limbs[idx] = sum;
            carry = u64::from(overflow);
            idx += 1;
        }
    }

    fn add_term(pos: &mut [u64; LIMBS], neg: &mut [u64; LIMBS], x: f64, y: f64, sign: bool) {
        let (nx, mx, ex) = split_f64(x);
        let (ny, my, ey) = split_f64(y);
        if mx == 0 || my == 0 {
            return;
        }
        let prod = u128::from(mx) * u128::from(my);
        let exp = ex + ey;
        let offset = (exp - MIN_EXP) as usize;
        let idx = offset / 64;
        let shift = offset % 64;
        let lo = prod as u64;
        let hi = (prod >> 64) as u64;
        let (w0, w1, w2) = if shift == 0 {
            (lo, hi, 0)
        } else {
            (
                lo << shift,
                (hi << shift) | (lo >> (64 - shift)),
                hi >> (64 - shift),
            )
        };
        let target = if nx ^ ny ^ sign { neg } else { pos };
        if w0 != 0 {
            add_limb(target, idx, w0);
        }
        if w1 != 0 {
            add_limb(target, idx + 1, w1);
        }
        if w2 != 0 {
            add_limb(target, idx + 2, w2);
        }
    }

    let mut pos = [0u64; LIMBS];
    let mut neg = [0u64; LIMBS];
    // (bx - ax)(cy - ay) - (by - ay)(cx - ax)
    // = bx*cy - bx*ay - ax*cy - by*cx + by*ax + ay*cx
    add_term(&mut pos, &mut neg, b[0], c[1], false);
    add_term(&mut pos, &mut neg, b[0], a[1], true);
    add_term(&mut pos, &mut neg, a[0], c[1], true);
    add_term(&mut pos, &mut neg, b[1], c[0], true);
    add_term(&mut pos, &mut neg, b[1], a[0], false);
    add_term(&mut pos, &mut neg, a[1], c[0], false);

    for i in (0..LIMBS).rev() {
        match pos[i].cmp(&neg[i]) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

fn on_segment_closed(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    orient2d(a, b, p) == Ordering::Equal
        && p[0] >= a[0].min(b[0])
        && p[0] <= a[0].max(b[0])
        && p[1] >= a[1].min(b[1])
        && p[1] <= a[1].max(b[1])
}

fn segments_intersect_closed(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    if a[0].max(b[0]) < c[0].min(d[0])
        || c[0].max(d[0]) < a[0].min(b[0])
        || a[1].max(b[1]) < c[1].min(d[1])
        || c[1].max(d[1]) < a[1].min(b[1])
    {
        return false;
    }
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    if o1 != Ordering::Equal
        && o2 != Ordering::Equal
        && o3 != Ordering::Equal
        && o4 != Ordering::Equal
        && o1 != o2
        && o3 != o4
    {
        return true;
    }
    (o1 == Ordering::Equal && on_segment_closed(a, b, c))
        || (o2 == Ordering::Equal && on_segment_closed(a, b, d))
        || (o3 == Ordering::Equal && on_segment_closed(c, d, a))
        || (o4 == Ordering::Equal && on_segment_closed(c, d, b))
}

fn segments_properly_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    if a[0].max(b[0]) <= c[0].min(d[0])
        || c[0].max(d[0]) <= a[0].min(b[0])
        || a[1].max(b[1]) <= c[1].min(d[1])
        || c[1].max(d[1]) <= a[1].min(b[1])
    {
        return false;
    }
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    if o1 == Ordering::Equal || o2 == Ordering::Equal || o1 == o2 {
        return false;
    }
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    o3 != Ordering::Equal && o4 != Ordering::Equal && o3 != o4
}

fn signed_double_area_f64(ring: &[[f64; 2]]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let o = ring[0];
    let mut sum = 0.0;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        let (ax, ay) = (a[0] - o[0], a[1] - o[1]);
        let (bx, by) = (b[0] - o[0], b[1] - o[1]);
        sum += ax * by - bx * ay;
    }
    sum
}

/// Validates that `vertices_mm` forms a bounded, non-degenerate, simple
/// (non-self-intersecting) polygon with at least 3 vertices.
pub fn validate_simple_polygon(vertices_mm: &[[f64; 2]]) -> Result<(), String> {
    let n = vertices_mm.len();
    if n < 3 {
        return Err(format!("polygon requires at least 3 vertices (got {n})"));
    }
    for (i, &v) in vertices_mm.iter().enumerate() {
        if !Point::from(v).is_within_bounds() {
            return Err(format!(
                "polygon vertex[{i}] ({}, {}) is non-finite or exceeds ±{COORD_BOUND_MM} mm",
                v[0], v[1]
            ));
        }
    }
    for i in 0..n {
        let a = vertices_mm[i];
        let b = vertices_mm[(i + 1) % n];
        if a[0] == b[0] && a[1] == b[1] {
            return Err(format!("polygon has zero-length edge at vertex[{i}]"));
        }
        // Adjacent edges (prev -> a) and (a -> b) must not fold back 180°.
        let prev = vertices_mm[(i + n - 1) % n];
        if orient2d(prev, a, b) == Ordering::Equal {
            let dot = (prev[0] - a[0]) * (b[0] - a[0]) + (prev[1] - a[1]) * (b[1] - a[1]);
            if dot >= 0.0 {
                return Err(format!("polygon folds back on itself at vertex[{i}]"));
            }
        }
    }
    for i in 0..n {
        let a = vertices_mm[i];
        let b = vertices_mm[(i + 1) % n];
        for j in (i + 2)..n {
            if i == 0 && j == n - 1 {
                continue;
            }
            let c = vertices_mm[j];
            let d = vertices_mm[(j + 1) % n];
            if segments_intersect_closed(a, b, c, d) {
                return Err(format!(
                    "polygon self-intersects between edge {i} and edge {j}"
                ));
            }
        }
    }
    if signed_double_area_f64(vertices_mm).abs() <= 0.0 {
        return Err("polygon encloses zero area".into());
    }
    Ok(())
}

/// True iff `vertices_mm` is a valid, bounded, simple non-self-intersecting
/// polygon with positive area.
pub fn is_simple_polygon(vertices_mm: &[[f64; 2]]) -> bool {
    validate_simple_polygon(vertices_mm).is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PointContainment {
    Inside,
    Boundary,
    Outside,
}

fn point_in_ring(p: [f64; 2], ring: &[[f64; 2]]) -> PointContainment {
    let n = ring.len();
    let mut winding = 0i32;
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        if on_segment_closed(a, b, p) {
            return PointContainment::Boundary;
        }
        if a[1] <= p[1] {
            if b[1] > p[1] && orient2d(a, b, p) == Ordering::Greater {
                winding += 1;
            }
        } else if b[1] <= p[1] && orient2d(a, b, p) == Ordering::Less {
            winding -= 1;
        }
    }
    if winding != 0 {
        PointContainment::Inside
    } else {
        PointContainment::Outside
    }
}

/// Returns a point guaranteed strictly inside a simple polygon `ring`, or
/// `None` if `ring` is degenerate.
fn strict_interior_point(ring: &[[f64; 2]]) -> Option<[f64; 2]> {
    // Strip collinear vertices so the lexicographically least vertex is
    // strictly convex.
    let mut pts: Vec<[f64; 2]> = ring.to_vec();
    if signed_double_area_f64(&pts) < 0.0 {
        pts.reverse();
    }
    let mut i = 0;
    while i < pts.len() && pts.len() >= 3 {
        let n = pts.len();
        let prev = pts[(i + n - 1) % n];
        let cur = pts[i];
        let next = pts[(i + 1) % n];
        if orient2d(prev, cur, next) == Ordering::Equal {
            pts.remove(i);
        } else {
            i += 1;
        }
    }
    let n = pts.len();
    if n < 3 {
        return None;
    }

    // Try every convex vertex using the Meisters / Two-Ears construction so
    // even thin polygons find a verified strict interior point.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        pts[a][0]
            .total_cmp(&pts[b][0])
            .then_with(|| pts[a][1].total_cmp(&pts[b][1]))
    });

    for k in order {
        let prev = pts[(k + n - 1) % n];
        let cur = pts[k];
        let next = pts[(k + 1) % n];
        if orient2d(prev, cur, next) != Ordering::Greater {
            continue;
        }
        // Check if any other vertex lies inside or on triangle (prev, cur, next).
        let mut blocker: Option<(f64, [f64; 2])> = None;
        let dx = next[0] - prev[0];
        let dy = next[1] - prev[1];
        for (m, &v) in pts.iter().enumerate() {
            if m == k || m == (k + n - 1) % n || m == (k + 1) % n {
                continue;
            }
            if orient2d(prev, cur, v) != Ordering::Less
                && orient2d(cur, next, v) != Ordering::Less
                && orient2d(next, prev, v) != Ordering::Less
            {
                // Distance from line (prev -> next) toward cur (most negative
                // cross((next - prev), (v - prev)) is closest to cur).
                let score = dx * (v[1] - prev[1]) - dy * (v[0] - prev[0]);
                if blocker.is_none_or(|(best, _)| score < best) {
                    blocker = Some((score, v));
                }
            }
        }
        let candidate = match blocker {
            Some((_, v)) => [(cur[0] + v[0]) * 0.5, (cur[1] + v[1]) * 0.5],
            None => [
                (prev[0] + cur[0] + next[0]) / 3.0,
                (prev[1] + cur[1] + next[1]) / 3.0,
            ],
        };
        if point_in_ring(candidate, ring) == PointContainment::Inside {
            return Some(candidate);
        }
    }
    None
}

fn ring_bbox(ring: &[[f64; 2]]) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for &[x, y] in ring {
        b[0] = b[0].min(x);
        b[1] = b[1].min(y);
        b[2] = b[2].max(x);
        b[3] = b[3].max(y);
    }
    b
}

fn any_edge_subsegment_inside(src: &[[f64; 2]], dst: &[[f64; 2]]) -> bool {
    for i in 0..src.len() {
        let a = src[i];
        let b = src[(i + 1) % src.len()];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len2 = dx * dx + dy * dy;
        if len2 == 0.0 {
            continue;
        }
        let mut ts: Vec<f64> = vec![0.0, 1.0];
        for &v in dst {
            if on_segment_closed(a, b, v) {
                let t = ((v[0] - a[0]) * dx + (v[1] - a[1]) * dy) / len2;
                if t > 0.0 && t < 1.0 {
                    ts.push(t);
                }
            }
        }
        ts.sort_by(f64::total_cmp);
        ts.dedup();
        for w in ts.windows(2) {
            let tm = (w[0] + w[1]) * 0.5;
            let mid = [a[0] + dx * tm, a[1] + dy * tm];
            if point_in_ring(mid, dst) == PointContainment::Inside {
                return true;
            }
        }
    }
    false
}

/// True iff two simple polygons `a` and `b` have positive-area interior
/// overlap. Polygons that touch only along a shared edge or at a vertex return
/// `false`.
pub fn floor_finish_zones_overlap(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    let ba = ring_bbox(a);
    let bb = ring_bbox(b);
    if ba[2] <= bb[0] || bb[2] <= ba[0] || ba[3] <= bb[1] || bb[3] <= ba[1] {
        return false;
    }
    // 1. Any proper edge crossing implies intersecting interiors.
    for i in 0..a.len() {
        let a0 = a[i];
        let a1 = a[(i + 1) % a.len()];
        for j in 0..b.len() {
            let b0 = b[j];
            let b1 = b[(j + 1) % b.len()];
            if segments_properly_cross(a0, a1, b0, b1) {
                return true;
            }
        }
    }
    // 2. Any vertex strictly inside the other polygon.
    if a.iter()
        .any(|&v| point_in_ring(v, b) == PointContainment::Inside)
    {
        return true;
    }
    if b.iter()
        .any(|&v| point_in_ring(v, a) == PointContainment::Inside)
    {
        return true;
    }
    // 3. Any open sub-segment between vertices on ∂A cutting through int(B),
    // or vice versa.
    if any_edge_subsegment_inside(a, b) || any_edge_subsegment_inside(b, a) {
        return true;
    }
    // 4. Whole containment (including identical polygons).
    if let Some(p) = strict_interior_point(a) {
        if point_in_ring(p, b) == PointContainment::Inside {
            return true;
        }
    }
    if let Some(p) = strict_interior_point(b) {
        if point_in_ring(p, a) == PointContainment::Inside {
            return true;
        }
    }
    false
}

// ---------------------------------------- Room floor finish clipping/partition

/// A simple 2D polygon with optional interior holes in plan millimetres.
/// Exterior rings wind counter-clockwise and holes wind clockwise.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishPolygon {
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
}

impl FinishPolygon {
    /// Builds a polygon with no holes.
    pub fn new(outer: Vec<[f64; 2]>) -> Self {
        Self {
            outer,
            holes: Vec::new(),
        }
    }

    /// Net enclosed area in square millimetres (outer minus holes).
    pub fn area_mm2(&self) -> f64 {
        let gross = signed_double_area_f64(&self.outer).abs() * 0.5;
        let holes: f64 = self
            .holes
            .iter()
            .map(|h| signed_double_area_f64(h).abs() * 0.5)
            .sum();
        (gross - holes).max(0.0)
    }
}

/// One non-overlapping floor finish piece produced by
/// [`partition_room_floor_finishes`].
#[derive(Debug, Clone, PartialEq)]
pub struct FloorFinishPartition {
    /// `Some(zone_id)` for a clipped [`FloorFinishZone`], or `None` for the
    /// remaining room floor that uses the room's base `floorStyleRef`.
    pub zone_id: Option<Uuid>,
    /// Override finish specification when `zone_id` is `Some(_)`, or `None`
    /// for the room's default floor finish.
    pub finish: Option<SurfaceFinishSpec>,
    /// Clipped, non-overlapping polygons belonging to this partition.
    pub polygons: Vec<FinishPolygon>,
}

impl FloorFinishPartition {
    /// Total net area of all polygons in this partition, in square millimetres.
    pub fn area_mm2(&self) -> f64 {
        self.polygons.iter().map(FinishPolygon::area_mm2).sum()
    }
}

/// Clips `zones` cleanly against `room_polygon` minus `floor_openings` and
/// partitions the effective room floor into mutually disjoint polygons so
/// renderers and 2D exporters have zero coplanar overlap (no z-fighting).
///
/// Output ordering is deterministic:
/// 1. Each surviving zone partition (in `zones` order) whose clipped area is
///    positive.
/// 2. The room's default floor remainder (`zone_id: None`, `finish: None`),
///    if any non-zone floor area remains.
pub fn partition_room_floor_finishes(
    room_polygon: &FinishPolygon,
    floor_openings: &[FinishPolygon],
    zones: &[FloorFinishZone],
) -> Vec<FloorFinishPartition> {
    const ROOM_LABEL: u32 = 0;
    const OPENING_LABEL: u32 = 1;
    const ZONE_LABEL_BASE: u32 = 2;

    let mut inputs: Vec<SignedRing> = Vec::new();
    push_finish_polygon(&mut inputs, room_polygon, ROOM_LABEL);
    for opening in floor_openings {
        push_finish_polygon(&mut inputs, opening, OPENING_LABEL);
    }
    for (idx, zone) in zones.iter().enumerate() {
        let label = ZONE_LABEL_BASE + idx as u32;
        push_ring(&mut inputs, &zone.vertices_mm, label, 1);
    }

    let arr = GridArrangement::build(&inputs);
    let mut out = Vec::new();

    for (idx, zone) in zones.iter().enumerate() {
        let z_label = ZONE_LABEL_BASE + idx as u32;
        let polys = arr.extract_polygons(|f| {
            arr.winding(f, ROOM_LABEL) > 0
                && arr.winding(f, OPENING_LABEL) <= 0
                && arr.winding(f, z_label) > 0
                && (0..idx).all(|prev| arr.winding(f, ZONE_LABEL_BASE + prev as u32) <= 0)
        });
        if !polys.is_empty() {
            out.push(FloorFinishPartition {
                zone_id: Some(zone.id),
                finish: Some(zone.finish.clone()),
                polygons: polys,
            });
        }
    }

    let default_polys = arr.extract_polygons(|f| {
        arr.winding(f, ROOM_LABEL) > 0
            && arr.winding(f, OPENING_LABEL) <= 0
            && (0..zones.len()).all(|idx| arr.winding(f, ZONE_LABEL_BASE + idx as u32) <= 0)
    });
    if !default_polys.is_empty() {
        out.push(FloorFinishPartition {
            zone_id: None,
            finish: None,
            polygons: default_polys,
        });
    }

    out
}

// ------------------------- Compact snap-rounded integer planar arrangement

const CELLS_PER_MM: f64 = 1.0 / JOIN_COINCIDENCE_MM;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Cell {
    x: i64,
    y: i64,
}

impl Cell {
    fn of(p: [f64; 2]) -> Option<Self> {
        let pt = Point::from(p);
        if !pt.is_within_bounds() {
            return None;
        }
        let (x, y) = topology_cell(pt);
        Some(Self { x, y })
    }

    fn to_mm(self) -> [f64; 2] {
        [
            normalize_zero(self.x as f64 / CELLS_PER_MM),
            normalize_zero(self.y as f64 / CELLS_PER_MM),
        ]
    }
}

struct SignedRing {
    cells: Vec<Cell>,
    label: u32,
    /// `+1` for CCW outer boundaries, `-1` for CW holes (stored CCW here).
    weight: i32,
}

fn push_finish_polygon(out: &mut Vec<SignedRing>, poly: &FinishPolygon, label: u32) {
    push_ring(out, &poly.outer, label, 1);
    for hole in &poly.holes {
        push_ring(out, hole, label, -1);
    }
}

fn push_ring(out: &mut Vec<SignedRing>, ring: &[[f64; 2]], label: u32, weight: i32) {
    let mut cells: Vec<Cell> = Vec::with_capacity(ring.len());
    for &p in ring {
        let Some(c) = Cell::of(p) else {
            return;
        };
        if cells.last() != Some(&c) {
            cells.push(c);
        }
    }
    while cells.len() > 1 && cells.first() == cells.last() {
        cells.pop();
    }
    if cells.len() < 3 {
        return;
    }
    let area = cell_double_area(&cells);
    if area == 0 {
        return;
    }
    if area < 0 {
        cells.reverse();
    }
    out.push(SignedRing {
        cells,
        label,
        weight,
    });
}

fn cell_cross(o: Cell, a: Cell, b: Cell) -> i128 {
    let (ax, ay) = (i128::from(a.x - o.x), i128::from(a.y - o.y));
    let (bx, by) = (i128::from(b.x - o.x), i128::from(b.y - o.y));
    ax * by - ay * bx
}

fn cell_double_area(ring: &[Cell]) -> i128 {
    let o = ring[0];
    let mut sum = 0i128;
    for i in 1..ring.len().saturating_sub(1) {
        sum += cell_cross(o, ring[i], ring[i + 1]);
    }
    sum
}

fn cell_angle_cmp(a: (i64, i64), b: (i64, i64)) -> Ordering {
    let half = |d: (i64, i64)| {
        if d.1 > 0 || (d.1 == 0 && d.0 > 0) {
            0
        } else {
            1
        }
    };
    half(a).cmp(&half(b)).then_with(|| {
        let c = i128::from(a.0) * i128::from(b.1) - i128::from(a.1) * i128::from(b.0);
        0.cmp(&c)
    })
}

fn round_crossing_coord(base: i64, num: i128, delta: i64, den: i128) -> (i64, Option<i64>) {
    let prod = num * i128::from(delta);
    let q = prod.div_euclid(den);
    let r = prod.rem_euclid(den);
    let two_r = r * 2;
    let lo = (i128::from(base) + q) as i64;
    if two_r < den {
        (lo, None)
    } else if two_r > den {
        (lo + 1, None)
    } else {
        (lo, Some(lo + 1))
    }
}

fn add_crossing_hot_cells(a: Cell, b: Cell, c: Cell, d: Cell, hot: &mut Vec<Cell>) {
    if a.x.max(b.x) < c.x.min(d.x)
        || c.x.max(d.x) < a.x.min(b.x)
        || a.y.max(b.y) < c.y.min(d.y)
        || c.y.max(d.y) < a.y.min(b.y)
    {
        return;
    }
    let o1 = cell_cross(a, b, c).signum();
    let o2 = cell_cross(a, b, d).signum();
    if o1 == 0 || o2 == 0 || o1 == o2 {
        return;
    }
    let o3 = cell_cross(c, d, a).signum();
    let o4 = cell_cross(c, d, b).signum();
    if o3 == 0 || o4 == 0 || o3 == o4 {
        return;
    }
    let rx = i128::from(b.x - a.x);
    let ry = i128::from(b.y - a.y);
    let sx = i128::from(d.x - c.x);
    let sy = i128::from(d.y - c.y);
    let wx = i128::from(c.x - a.x);
    let wy = i128::from(c.y - a.y);
    let mut den = rx * sy - ry * sx;
    let mut num = wx * sy - wy * sx;
    if den < 0 {
        den = -den;
        num = -num;
    }
    if den == 0 {
        return;
    }
    let (x0, x1) = round_crossing_coord(a.x, num, b.x - a.x, den);
    let (y0, y1) = round_crossing_coord(a.y, num, b.y - a.y, den);
    for cx in std::iter::once(x0).chain(x1) {
        for cy in std::iter::once(y0).chain(y1) {
            hot.push(Cell { x: cx, y: cy });
        }
    }
}

/// Exact integer test for whether segment `a -> b` meets half-open cell box
/// `[c.x - 1/2, c.x + 1/2) × [c.y - 1/2, c.y + 1/2)`.
fn segment_meets_cell(a: Cell, b: Cell, c: Cell) -> bool {
    let ax = i128::from(a.x) * 2;
    let ay = i128::from(a.y) * 2;
    let bx = i128::from(b.x) * 2;
    let by = i128::from(b.y) * 2;
    let x0 = i128::from(c.x) * 2 - 1;
    let x1 = i128::from(c.x) * 2 + 1;
    let y0 = i128::from(c.y) * 2 - 1;
    let y1 = i128::from(c.y) * 2 + 1;

    if !(ax.min(bx) < x1 && ax.max(bx) >= x0) {
        return false;
    }
    if !(ay.min(by) < y1 && ay.max(by) >= y0) {
        return false;
    }

    let dx = bx - ax;
    let dy = by - ay;
    let mut pos = false;
    let mut neg = false;
    for (cx, cy, sx, sy) in [
        (x0, y0, 0i128, 0i128),
        (x1, y0, 1, 0),
        (x0, y1, 0, 1),
        (x1, y1, 1, 1),
    ] {
        let det = dx * (cy - ay) - dy * (cx - ax);
        let sign = if det > 0 {
            1
        } else if det < 0 {
            -1
        } else {
            (sx * dy - sy * dx).signum()
        };
        match sign {
            0 => return true,
            s if s > 0 => pos = true,
            _ => neg = true,
        }
    }
    pos && neg
}

type Weights = Vec<(u32, i32)>;

fn add_weight(acc: &mut Weights, label: u32, delta: i32) {
    if delta == 0 {
        return;
    }
    match acc.binary_search_by_key(&label, |e| e.0) {
        Ok(i) => {
            acc[i].1 += delta;
            if acc[i].1 == 0 {
                acc.remove(i);
            }
        }
        Err(i) => acc.insert(i, (label, delta)),
    }
}

fn combine_weights(a: &Weights, b: &Weights, sign: i32) -> Weights {
    let mut out = a.clone();
    for &(l, w) in b {
        add_weight(&mut out, l, -sign * w);
    }
    out
}

fn winding_of(w: &Weights, label: u32) -> i32 {
    w.binary_search_by_key(&label, |e| e.0)
        .map(|i| w[i].1)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellSide {
    Inside,
    Boundary,
    Outside,
}

fn classify_doubled_cell(p: (i128, i128), ring: &[Cell]) -> CellSide {
    let n = ring.len();
    let mut winding = 0i32;
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let (ax, ay) = (2 * i128::from(a.x), 2 * i128::from(a.y));
        let (bx, by) = (2 * i128::from(b.x), 2 * i128::from(b.y));
        let c = (bx - ax) * (p.1 - ay) - (by - ay) * (p.0 - ax);
        if c == 0
            && p.0 >= ax.min(bx)
            && p.0 <= ax.max(bx)
            && p.1 >= ay.min(by)
            && p.1 <= ay.max(by)
        {
            return CellSide::Boundary;
        }
        if ay <= p.1 {
            if by > p.1 && c > 0 {
                winding += 1;
            }
        } else if by <= p.1 && c < 0 {
            winding -= 1;
        }
    }
    if winding != 0 {
        CellSide::Inside
    } else {
        CellSide::Outside
    }
}

fn cell_ring_within(inner: &[Cell], outer: &[Cell]) -> bool {
    let mut strictly = false;
    let n = inner.len();
    for i in 0..n {
        let a = inner[i];
        let b = inner[(i + 1) % n];
        for p in [
            (2 * i128::from(a.x), 2 * i128::from(a.y)),
            (
                i128::from(a.x) + i128::from(b.x),
                i128::from(a.y) + i128::from(b.y),
            ),
        ] {
            match classify_doubled_cell(p, outer) {
                CellSide::Outside => return false,
                CellSide::Inside => strictly = true,
                CellSide::Boundary => {}
            }
        }
    }
    strictly
}

fn canonical_cell_ring(mut cells: Vec<Cell>, ccw: bool) -> Option<Vec<Cell>> {
    let mut i = 0;
    while i < cells.len() && cells.len() >= 3 {
        let n = cells.len();
        if cell_cross(cells[(i + n - 1) % n], cells[i], cells[(i + 1) % n]) == 0 {
            cells.remove(i);
        } else {
            i += 1;
        }
    }
    if cells.len() < 3 {
        return None;
    }
    let area = cell_double_area(&cells);
    if area == 0 {
        return None;
    }
    if (area > 0) != ccw {
        cells.reverse();
    }
    let best = (0..cells.len()).min_by_key(|&i| cells[i]).unwrap_or(0);
    cells.rotate_left(best);
    Some(cells)
}

fn cell_bounds(cells: &[Cell]) -> [i64; 4] {
    let mut b = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for c in cells {
        b[0] = b[0].min(c.x);
        b[1] = b[1].min(c.y);
        b[2] = b[2].max(c.x);
        b[3] = b[3].max(c.y);
    }
    b
}

struct GridArrangement {
    verts: Vec<Cell>,
    ends: Vec<(u32, u32)>,
    weights: Vec<Weights>,
    out: Vec<Vec<u32>>,
    pos: Vec<u32>,
    face_of: Vec<u32>,
    face_edge: Vec<u32>,
    face_area: Vec<i128>,
    face_winding: Vec<Weights>,
}

impl GridArrangement {
    fn build(rings: &[SignedRing]) -> Self {
        let mut segs: Vec<(Cell, Cell, u32, i32)> = Vec::new();
        for ring in rings {
            let n = ring.cells.len();
            for i in 0..n {
                let a = ring.cells[i];
                let b = ring.cells[(i + 1) % n];
                if a != b {
                    segs.push((a, b, ring.label, ring.weight));
                }
            }
        }

        let mut hot: Vec<Cell> = Vec::with_capacity(segs.len() * 2);
        for &(a, b, _, _) in &segs {
            hot.push(a);
            hot.push(b);
        }
        for i in 0..segs.len() {
            let (a, b, _, _) = segs[i];
            for &(c, d, _, _) in segs.iter().skip(i + 1) {
                add_crossing_hot_cells(a, b, c, d, &mut hot);
            }
        }
        hot.sort_unstable();
        hot.dedup();

        let mut vindex: HashMap<Cell, u32> = HashMap::new();
        let mut verts: Vec<Cell> = Vec::new();
        let mut vid = |c: Cell, verts: &mut Vec<Cell>| -> u32 {
            *vindex.entry(c).or_insert_with(|| {
                verts.push(c);
                (verts.len() - 1) as u32
            })
        };

        let mut eindex: HashMap<(u32, u32), u32> = HashMap::new();
        let mut ends: Vec<(u32, u32)> = Vec::new();
        let mut weights: Vec<Weights> = Vec::new();

        for &(a, b, label, weight) in &segs {
            let mut met: Vec<Cell> = hot
                .iter()
                .copied()
                .filter(|&c| segment_meets_cell(a, b, c))
                .collect();
            let sx = (b.x - a.x).signum();
            let sy = (b.y - a.y).signum();
            met.sort_unstable_by_key(|c| (sx * c.x, sy * c.y));
            met.dedup();
            for w in met.windows(2) {
                let u = vid(w[0], &mut verts);
                let v = vid(w[1], &mut verts);
                let (key, dir) = if verts[u as usize] < verts[v as usize] {
                    ((u, v), 1)
                } else {
                    ((v, u), -1)
                };
                let e = *eindex.entry(key).or_insert_with(|| {
                    ends.push(key);
                    weights.push(Vec::new());
                    (ends.len() - 1) as u32
                });
                add_weight(&mut weights[e as usize], label, dir * weight);
            }
        }

        let mut kept_ends = Vec::new();
        let mut kept_weights = Vec::new();
        for (end, w) in ends.into_iter().zip(weights) {
            if !w.is_empty() {
                kept_ends.push(end);
                kept_weights.push(w);
            }
        }
        let ends = kept_ends;
        let weights = kept_weights;

        let nh = ends.len() * 2;
        let origin = |h: usize| -> u32 {
            let (u, v) = ends[h / 2];
            if h.is_multiple_of(2) {
                u
            } else {
                v
            }
        };
        let mut out: Vec<Vec<u32>> = vec![Vec::new(); verts.len()];
        for h in 0..nh {
            out[origin(h) as usize].push(h as u32);
        }
        let dir = |h: u32| -> (i64, i64) {
            let (u, v) = ends[h as usize / 2];
            let (a, b) = if h.is_multiple_of(2) { (u, v) } else { (v, u) };
            let (a, b) = (verts[a as usize], verts[b as usize]);
            (b.x - a.x, b.y - a.y)
        };
        let mut pos = vec![0u32; nh];
        for list in &mut out {
            list.sort_unstable_by(|&p, &q| cell_angle_cmp(dir(p), dir(q)));
            for (i, &h) in list.iter().enumerate() {
                pos[h as usize] = i as u32;
            }
        }

        let mut arr = Self {
            verts,
            ends,
            weights,
            out,
            pos,
            face_of: vec![u32::MAX; nh],
            face_edge: Vec::new(),
            face_area: Vec::new(),
            face_winding: Vec::new(),
        };
        arr.trace_faces();
        arr.assign_windings();
        arr
    }

    fn origin(&self, h: u32) -> u32 {
        let (u, v) = self.ends[h as usize / 2];
        if h.is_multiple_of(2) {
            u
        } else {
            v
        }
    }

    fn dest(&self, h: u32) -> u32 {
        self.origin(h ^ 1)
    }

    fn next(&self, h: u32) -> u32 {
        let v = self.dest(h) as usize;
        let list = &self.out[v];
        let i = self.pos[(h ^ 1) as usize] as usize;
        list[(i + list.len() - 1) % list.len()]
    }

    fn half_weight(&self, h: u32) -> Weights {
        let w = &self.weights[h as usize / 2];
        if h.is_multiple_of(2) {
            w.clone()
        } else {
            w.iter().map(|&(l, x)| (l, -x)).collect()
        }
    }

    fn trace_faces(&mut self) {
        let nh = self.ends.len() * 2;
        for start in 0..nh as u32 {
            if self.face_of[start as usize] != u32::MAX {
                continue;
            }
            let f = self.face_edge.len() as u32;
            let mut ring = Vec::new();
            let mut h = start;
            loop {
                self.face_of[h as usize] = f;
                ring.push(self.verts[self.origin(h) as usize]);
                h = self.next(h);
                if h == start {
                    break;
                }
            }
            self.face_edge.push(start);
            self.face_area.push(cell_double_area(&ring));
        }
    }

    fn assign_windings(&mut self) {
        let nv = self.verts.len();
        let nf = self.face_edge.len();
        self.face_winding = vec![Vec::new(); nf];
        if nf == 0 {
            return;
        }

        let mut parent: Vec<u32> = (0..nv as u32).collect();
        fn find(p: &mut [u32], mut x: u32) -> u32 {
            while p[x as usize] != x {
                p[x as usize] = p[p[x as usize] as usize];
                x = p[x as usize];
            }
            x
        }
        for &(u, v) in &self.ends {
            let (a, b) = (find(&mut parent, u), find(&mut parent, v));
            if a != b {
                parent[a as usize] = b;
            }
        }

        let mut piece_of_vertex = vec![u32::MAX; nv];
        let mut pieces: Vec<Vec<u32>> = Vec::new();
        let mut root_index: HashMap<u32, u32> = HashMap::new();
        for v in 0..nv as u32 {
            if self.out[v as usize].is_empty() {
                continue;
            }
            let r = find(&mut parent, v);
            let i = *root_index.entry(r).or_insert_with(|| {
                pieces.push(Vec::new());
                (pieces.len() - 1) as u32
            });
            piece_of_vertex[v as usize] = i;
        }
        for (e, &(u, _)) in self.ends.iter().enumerate() {
            pieces[piece_of_vertex[u as usize] as usize].push(e as u32);
        }

        let mut outer_face = vec![u32::MAX; pieces.len()];
        for f in 0..nf {
            let h = self.face_edge[f];
            let p = piece_of_vertex[self.origin(h) as usize] as usize;
            let cur = outer_face[p];
            if cur == u32::MAX || self.face_area[f] < self.face_area[cur as usize] {
                outer_face[p] = f as u32;
            }
        }

        let mut assigned = vec![false; nf];
        let mut queue: Vec<u32> = Vec::new();
        for (p, edges) in pieces.iter().enumerate() {
            let probe = self.verts[self.ends[edges[0] as usize].0 as usize];
            let mut w0: Weights = Vec::new();
            for (q, q_edges) in pieces.iter().enumerate() {
                if q == p {
                    continue;
                }
                for &e in q_edges {
                    self.accumulate_crossing(e, probe, &mut w0);
                }
            }
            let f0 = outer_face[p];
            self.face_winding[f0 as usize] = w0;
            assigned[f0 as usize] = true;
            queue.push(f0);
            while let Some(f) = queue.pop() {
                let start = self.face_edge[f as usize];
                let mut h = start;
                loop {
                    let g = self.face_of[(h ^ 1) as usize];
                    if !assigned[g as usize] {
                        let w = combine_weights(
                            &self.face_winding[f as usize],
                            &self.half_weight(h),
                            1,
                        );
                        self.face_winding[g as usize] = w;
                        assigned[g as usize] = true;
                        queue.push(g);
                    }
                    h = self.next(h);
                    if h == start {
                        break;
                    }
                }
            }
        }
    }

    fn accumulate_crossing(&self, e: u32, p: Cell, acc: &mut Weights) {
        let (u, v) = self.ends[e as usize];
        let (a, b) = (self.verts[u as usize], self.verts[v as usize]);
        let c = cell_cross(a, b, p);
        let sign = if a.y <= p.y {
            if b.y > p.y && c > 0 {
                1
            } else {
                0
            }
        } else if b.y <= p.y && c < 0 {
            -1
        } else {
            0
        };
        if sign != 0 {
            for &(l, w) in &self.weights[e as usize] {
                add_weight(acc, l, sign * w);
            }
        }
    }

    fn winding(&self, f: usize, label: u32) -> i32 {
        winding_of(&self.face_winding[f], label)
    }

    fn extract_polygons<F: Fn(usize) -> bool>(&self, inside: F) -> Vec<FinishPolygon> {
        let is_boundary = |h: u32| {
            inside(self.face_of[h as usize] as usize)
                && !inside(self.face_of[(h ^ 1) as usize] as usize)
        };
        let nh = (self.ends.len() * 2) as u32;
        let mut visited = vec![false; nh as usize];
        let mut outers: Vec<(Vec<Cell>, i128, [i64; 4])> = Vec::new();
        let mut holes: Vec<Vec<Cell>> = Vec::new();

        for start in 0..nh {
            if visited[start as usize] || !is_boundary(start) {
                continue;
            }
            let mut cells = Vec::new();
            let mut h = start;
            loop {
                visited[h as usize] = true;
                cells.push(self.verts[self.origin(h) as usize]);
                let v = self.dest(h) as usize;
                let list = &self.out[v];
                let mut i = self.pos[(h ^ 1) as usize] as usize;
                let mut next = None;
                for _ in 0..list.len() {
                    i = (i + list.len() - 1) % list.len();
                    if is_boundary(list[i]) {
                        next = Some(list[i]);
                        break;
                    }
                }
                let Some(next_h) = next else {
                    break;
                };
                if next_h == start || visited[next_h as usize] {
                    break;
                }
                h = next_h;
            }
            if cells.len() < 3 {
                continue;
            }
            let area = cell_double_area(&cells);
            if area > 0 {
                if let Some(ring) = canonical_cell_ring(cells, true) {
                    let a = cell_double_area(&ring);
                    let b = cell_bounds(&ring);
                    outers.push((ring, a, b));
                }
            } else if area < 0 {
                if let Some(ring) = canonical_cell_ring(cells, false) {
                    holes.push(ring);
                }
            }
        }

        let mut order: Vec<usize> = (0..outers.len()).collect();
        order.sort_by_key(|&i| outers[i].1);
        let mut assembled: Vec<(Vec<Cell>, Vec<Vec<Cell>>)> = outers
            .iter()
            .map(|(r, _, _)| (r.clone(), Vec::new()))
            .collect();
        for hole in holes {
            let hb = cell_bounds(&hole);
            for &i in &order {
                let ob = outers[i].2;
                if hb[0] < ob[0] || hb[1] < ob[1] || hb[2] > ob[2] || hb[3] > ob[3] {
                    continue;
                }
                if cell_ring_within(&hole, &outers[i].0) {
                    assembled[i].1.push(hole);
                    break;
                }
            }
        }
        for (_, hlist) in &mut assembled {
            hlist.sort();
        }
        assembled.sort();

        assembled
            .into_iter()
            .map(|(outer, holes)| FinishPolygon {
                outer: outer.into_iter().map(Cell::to_mm).collect(),
                holes: holes
                    .into_iter()
                    .map(|h| h.into_iter().map(Cell::to_mm).collect())
                    .collect(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{FloorFinish, FLOOR_FINISH_PRESETS};
    use crate::{Document, Opening, Point, RoomRecord, ValidationError, Wall};

    fn rect_poly(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    #[test]
    fn preset_resolver_is_backward_compatible_with_all_floor_finish_presets() {
        for preset in FLOOR_FINISH_PRESETS {
            let resolved = SurfaceFinishSpec::from_preset(preset.id)
                .unwrap_or_else(|| panic!("preset {} must resolve", preset.id));
            assert!(resolved.validate().is_ok(), "preset {}", preset.id);
            assert_eq!(resolved.base_color, preset.color.hex());
            assert_eq!(SurfaceFinishSpec::from_floor_finish(*preset), resolved);
        }
        let hex = SurfaceFinishSpec::from_preset("#a1b2c3").expect("hex resolves");
        assert_eq!(hex.pattern, SurfaceFinishPattern::Solid);
        assert_eq!(hex.base_color, "#A1B2C3");
        assert_eq!(
            FloorFinish::resolve("#a1b2c3").unwrap().color.hex(),
            hex.base_color
        );
        assert!(SurfaceFinishSpec::from_preset("F0").is_none());
        assert!(SurfaceFinishSpec::from_preset("opaque-custom").is_none());
    }

    #[test]
    fn surface_finish_spec_serde_and_validation_reject_invalid_values() {
        let json = serde_json::json!({
            "pattern": "mosaic-linear",
            "baseColor": "#d9cfc1",
            "moduleMm": [25.0, 100.0],
            "groutMm": 2.0,
            "groutColor": "#8c867c",
            "rotationDeg": 0.0,
            "roughness": 0.35,
            "seed": 42,
            "palette": ["#c7bca9", "#e5ddd1"]
        });
        let spec: SurfaceFinishSpec = serde_json::from_value(json).unwrap();
        let canonical = spec.canonicalized().unwrap();
        assert_eq!(canonical.pattern, SurfaceFinishPattern::MosaicLinear);
        assert_eq!(canonical.base_color, "#D9CFC1");
        assert_eq!(canonical.grout_color.as_deref(), Some("#8C867C"));
        assert_eq!(canonical.palette, vec!["#C7BCA9", "#E5DDD1"]);

        // deny_unknown_fields rejects typos
        let unknown_field = serde_json::json!({
            "pattern": "solid",
            "baseColor": "#FFFFFF",
            "mystery": 1
        });
        assert!(serde_json::from_value::<SurfaceFinishSpec>(unknown_field).is_err());

        // Bad hex
        let mut bad = canonical.clone();
        bad.base_color = "#FFF".into();
        assert!(bad.validate().is_err());

        // Bad roughness > 1.0 and < 0.0 and NaN
        for r in [-0.01, 1.01, f64::NAN, f64::INFINITY] {
            let mut bad = canonical.clone();
            bad.roughness = Some(r);
            assert!(bad.validate().is_err(), "roughness {r} should fail");
        }

        // Bad module / grout / rotation / palette length
        let mut bad_mod = canonical.clone();
        bad_mod.module_mm = Some([0.0, 100.0]);
        assert!(bad_mod.validate().is_err());

        let mut bad_grout = canonical.clone();
        bad_grout.grout_mm = Some(-1.0);
        assert!(bad_grout.validate().is_err());

        let mut bad_rot = canonical.clone();
        bad_rot.rotation_deg = f64::INFINITY;
        assert!(bad_rot.validate().is_err());

        let mut bad_pal = canonical.clone();
        bad_pal.palette = vec!["#112233".into(); MAX_FINISH_PALETTE_LEN + 1];
        assert!(bad_pal.validate().is_err());
    }

    #[test]
    fn simple_polygon_and_overlap_predicates_cover_edge_cases() {
        let a = rect_poly(0.0, 0.0, 2400.0, 3000.0);
        let adjacent = rect_poly(2400.0, 0.0, 5000.0, 3000.0);
        let overlapping = rect_poly(2000.0, 0.0, 5000.0, 3000.0);
        let corner_touch = rect_poly(2400.0, 3000.0, 4000.0, 5000.0);
        let inscribed = vec![
            [1200.0, 0.0],
            [2400.0, 1500.0],
            [1200.0, 3000.0],
            [0.0, 1500.0],
        ];

        assert!(is_simple_polygon(&a));
        assert!(!floor_finish_zones_overlap(&a, &adjacent));
        assert!(!floor_finish_zones_overlap(&a, &corner_touch));
        assert!(floor_finish_zones_overlap(&a, &overlapping));
        assert!(floor_finish_zones_overlap(&a, &a));
        assert!(floor_finish_zones_overlap(&a, &inscribed));
        assert!(floor_finish_zones_overlap(&inscribed, &a));

        // Self-intersecting bowtie
        let bowtie = vec![[0.0, 0.0], [1000.0, 1000.0], [1000.0, 0.0], [0.0, 1000.0]];
        assert!(!is_simple_polygon(&bowtie));

        // Collinear zero-area degenerate polygon
        let line = vec![[0.0, 0.0], [1000.0, 0.0], [2000.0, 0.0]];
        assert!(!is_simple_polygon(&line));

        // Fold-back spike
        let spike = vec![[0.0, 0.0], [1000.0, 0.0], [500.0, 0.0], [0.0, 1000.0]];
        assert!(!is_simple_polygon(&spike));
    }

    #[test]
    fn partition_room_floor_finishes_clips_to_room_and_openings_with_zero_overlap() {
        // 30.62 m² open-plan room: 6124 mm × 5000 mm = 30,620,000 mm² = 30.62 m².
        let room = FinishPolygon::new(rect_poly(0.0, 0.0, 6124.0, 5000.0));
        assert!((room.area_mm2() - 30_620_000.0).abs() < 1e-6);

        // Kitchen tile zone intentionally extends past x=0 and y=0 to test clipping.
        let kitchen_tile = SurfaceFinishSpec::from_preset("tile-light").unwrap();
        let zone = FloorFinishZone::new(rect_poly(-200.0, -100.0, 2500.0, 3200.0), kitchen_tile);
        let zone_id = zone.id;

        // Stair floor opening straddling the tile/walnut boundary x=2500.
        let stair_cut = FinishPolygon::new(rect_poly(2000.0, 1000.0, 3000.0, 2000.0));

        let parts = partition_room_floor_finishes(&room, std::slice::from_ref(&stair_cut), &[zone]);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].zone_id, Some(zone_id));
        assert_eq!(parts[1].zone_id, None);
        assert!(parts[1].finish.is_none());

        // Expected areas:
        // Clipped tile: [0, 2500]×[0, 3200] = 8,000,000 minus [2000, 2500]×[1000, 2000] = 500,000 -> 7,500,000 mm²
        // Clipped walnut: 30,620,000 - 8,000,000 - 500,000 = 22,120,000 mm²
        assert!((parts[0].area_mm2() - 7_500_000.0).abs() < 1e-3);
        assert!((parts[1].area_mm2() - 22_120_000.0).abs() < 1e-3);
        assert!(
            ((parts[0].area_mm2() + parts[1].area_mm2())
                - (room.area_mm2() - stair_cut.area_mm2()))
            .abs()
                < 1e-3
        );

        // Zero overlap between the tile partition and the default floor partition.
        for tp in &parts[0].polygons {
            for dp in &parts[1].polygons {
                assert!(!floor_finish_zones_overlap(&tp.outer, &dp.outer));
            }
        }
    }

    #[test]
    fn partition_room_floor_finishes_punches_hole_for_interior_island_zone() {
        let room = FinishPolygon::new(rect_poly(0.0, 0.0, 6000.0, 5000.0));
        let island = FloorFinishZone::new(
            rect_poly(2000.0, 1500.0, 4000.0, 3500.0),
            SurfaceFinishSpec::from_preset("tile-slate").unwrap(),
        );
        let parts = partition_room_floor_finishes(&room, &[], &[island]);
        assert_eq!(parts.len(), 2);
        assert!((parts[0].area_mm2() - 4_000_000.0).abs() < 1e-3);
        assert!((parts[1].area_mm2() - 26_000_000.0).abs() < 1e-3);
        assert_eq!(parts[1].polygons.len(), 1);
        assert_eq!(parts[1].polygons[0].holes.len(), 1);
    }

    #[test]
    fn wall_finish_region_subtracts_window_and_door_openings_cleanly() {
        let wall = Wall::new(
            Uuid::now_v7(),
            Point::new(0.0, 0.0),
            Point::new(3500.0, 0.0),
            200.0,
            2600.0,
        );
        let backsplash = WallFinishRegion::new(
            WallSide::Left,
            300.0,
            2850.0,
            915.0,
            1450.0,
            SurfaceFinishSpec {
                pattern: SurfaceFinishPattern::MosaicLinear,
                base_color: "#D9CFC1".into(),
                module_mm: Some([25.0, 100.0]),
                grout_mm: Some(2.0),
                grout_color: Some("#8C867C".into()),
                rotation_deg: 0.0,
                roughness: Some(0.35),
                seed: 7,
                palette: vec!["#C7BCA9".into(), "#E5DDD1".into()],
            },
        );
        // Window centred at s=1500 (u = 1500/3500), width 1000 (s=[1000, 2000]), sill 1100, height 1200.
        let win = Opening::window(wall.id, 1500.0 / 3500.0, 1000.0, 1200.0, 1100.0, 200.0);
        let rects = wall_finish_region_rectangles_on_wall(&backsplash, &wall, &[win]);
        assert_eq!(rects.len(), 3);
        // Left strip [300, 1000] × [915, 1450]
        assert!((rects[0].start_mm - 300.0).abs() < 1e-6);
        assert!((rects[0].end_mm - 1000.0).abs() < 1e-6);
        assert!((rects[0].bottom_mm - 915.0).abs() < 1e-6);
        assert!((rects[0].top_mm - 1450.0).abs() < 1e-6);
        // Under-sill strip [1000, 2000] × [915, 1100]
        assert!((rects[1].start_mm - 1000.0).abs() < 1e-6);
        assert!((rects[1].end_mm - 2000.0).abs() < 1e-6);
        assert!((rects[1].bottom_mm - 915.0).abs() < 1e-6);
        assert!((rects[1].top_mm - 1100.0).abs() < 1e-6);
        // Right strip [2000, 2850] × [915, 1450]
        assert!((rects[2].start_mm - 2000.0).abs() < 1e-6);
        assert!((rects[2].end_mm - 2850.0).abs() < 1e-6);
        assert!((rects[2].bottom_mm - 915.0).abs() < 1e-6);
        assert!((rects[2].top_mm - 1450.0).abs() < 1e-6);

        let total_area: f64 = rects.iter().map(|r| r.area_mm2()).sum();
        let expected_area = (2850.0 - 300.0) * (1450.0 - 915.0) - 1000.0 * (1450.0 - 1100.0);
        assert!((total_area - expected_area).abs() < 1e-6);
    }

    #[test]
    fn document_validation_rejects_invalid_floor_zones_and_wall_regions() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let mut wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(3000.0, 0.0),
            120.0,
            2500.0,
        );
        let spec = SurfaceFinishSpec::from_preset("tile-light").unwrap();
        // Opposite faces with identical extents are valid!
        let r_left =
            WallFinishRegion::new(WallSide::Left, 300.0, 2700.0, 915.0, 1450.0, spec.clone());
        let r_right =
            WallFinishRegion::new(WallSide::Right, 300.0, 2700.0, 915.0, 1450.0, spec.clone());
        wall.unknown.insert(
            WALL_FINISH_REGIONS_FIELD.into(),
            serde_json::to_value(vec![r_left.clone(), r_right]).unwrap(),
        );
        doc.walls.push(wall);
        assert!(doc.validate().is_empty());

        // Overlapping same-side wall region is rejected.
        let mut overlap_doc = doc.clone();
        let r_overlap =
            WallFinishRegion::new(WallSide::Left, 2000.0, 2900.0, 1000.0, 1600.0, spec.clone());
        overlap_doc.walls[0].unknown.insert(
            WALL_FINISH_REGIONS_FIELD.into(),
            serde_json::to_value(vec![r_left.clone(), r_overlap]).unwrap(),
        );
        assert!(overlap_doc
            .validate()
            .iter()
            .any(|e| matches!(e, ValidationError::InvalidFinish { .. })));

        // Out-of-bounds wall extent (endMm > wall length) is rejected.
        let mut oob_doc = doc.clone();
        let r_oob =
            WallFinishRegion::new(WallSide::Left, 300.0, 3100.0, 915.0, 1450.0, spec.clone());
        oob_doc.walls[0].unknown.insert(
            WALL_FINISH_REGIONS_FIELD.into(),
            serde_json::to_value(vec![r_oob]).unwrap(),
        );
        assert!(oob_doc
            .validate()
            .iter()
            .any(|e| matches!(e, ValidationError::InvalidFinish { .. })));

        // Overlapping floor zones on a room are rejected.
        let mut room = RoomRecord::new(Uuid::now_v7(), level_id, Point::new(1000.0, 1000.0));
        let z1 = FloorFinishZone::new(rect_poly(0.0, 0.0, 2000.0, 2000.0), spec.clone());
        let z2 = FloorFinishZone::new(rect_poly(1500.0, 500.0, 3000.0, 2000.0), spec);
        room.unknown.insert(
            FLOOR_FINISH_ZONES_FIELD.into(),
            serde_json::to_value(vec![z1, z2]).unwrap(),
        );
        let mut room_doc = doc.clone();
        room_doc.room_records.push(room);
        assert!(room_doc
            .validate()
            .iter()
            .any(|e| matches!(e, ValidationError::InvalidFinish { .. })));

        // Out-of-bounds vertical extent (topMm > wall height) and null field are rejected.
        let mut tall_doc = doc.clone();
        let r_tall = WallFinishRegion::new(
            WallSide::Left,
            100.0,
            1000.0,
            900.0,
            2600.0,
            SurfaceFinishSpec::solid("#FFFFFF"),
        );
        tall_doc.walls[0].unknown.insert(
            WALL_FINISH_REGIONS_FIELD.into(),
            serde_json::to_value(vec![r_tall]).unwrap(),
        );
        assert!(tall_doc
            .validate()
            .iter()
            .any(|e| matches!(e, ValidationError::InvalidFinish { .. })));

        let mut null_doc = doc;
        null_doc.walls[0]
            .unknown
            .insert(WALL_FINISH_REGIONS_FIELD.into(), serde_json::Value::Null);
        assert!(null_doc
            .validate()
            .iter()
            .any(|e| matches!(e, ValidationError::InvalidFinish { .. })));
    }

    #[test]
    fn partition_handles_l_shaped_room_diagonal_zone_and_adjacent_zones() {
        // Concave L-shaped room: 6000×5000 minus top-right 2000×2000 notch = 26,000,000 mm².
        let l_room = FinishPolygon::new(vec![
            [0.0, 0.0],
            [6000.0, 0.0],
            [6000.0, 3000.0],
            [4000.0, 3000.0],
            [4000.0, 5000.0],
            [0.0, 5000.0],
        ]);
        assert!((l_room.area_mm2() - 26_000_000.0).abs() < 1e-6);

        // Two edge-sharing zones: entry rectangle [0,1500]×[0,2000] and diagonal triangle
        // adjacent along x=1500 extending into the concave notch to verify clipping.
        let z_entry = FloorFinishZone::new(
            rect_poly(0.0, 0.0, 1500.0, 2000.0),
            SurfaceFinishSpec::from_preset("tile-slate").unwrap(),
        );
        let z_diag = FloorFinishZone::new(
            vec![[1500.0, 0.0], [5500.0, 0.0], [1500.0, 4000.0]],
            SurfaceFinishSpec::from_preset("tile-light").unwrap(),
        );
        assert!(!floor_finish_zones_overlap(
            &z_entry.vertices_mm,
            &z_diag.vertices_mm
        ));

        let parts = partition_room_floor_finishes(&l_room, &[], &[z_entry.clone(), z_diag.clone()]);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].zone_id, Some(z_entry.id));
        assert_eq!(parts[1].zone_id, Some(z_diag.id));
        assert_eq!(parts[2].zone_id, None);
        // Entry area = 1500 * 2000 = 3,000,000 mm².
        // Diagonal triangle: legs 4000×4000 -> area 8,000,000 mm², wholly inside the L-room
        // (at x=4000, y_line = 1500 <= 3000).
        assert!((parts[0].area_mm2() - 3_000_000.0).abs() < 1.0);
        assert!((parts[1].area_mm2() - 8_000_000.0).abs() < 1.0);
        assert!((parts[2].area_mm2() - 15_000_000.0).abs() < 1.0);
        let total: f64 = parts.iter().map(FloorFinishPartition::area_mm2).sum();
        assert!((total - l_room.area_mm2()).abs() < 1.0);
    }

    #[test]
    fn wall_opening_subtraction_handles_interior_hole_and_full_coverage() {
        let region = WallFinishRegion::new(
            WallSide::Left,
            0.0,
            3000.0,
            0.0,
            2500.0,
            SurfaceFinishSpec::solid("#EFECE6"),
        );
        // Interior window produces 4 disjoint strips around it.
        let hole = WallSurfaceRect::new(1000.0, 2000.0, 900.0, 2000.0);
        let four = wall_finish_region_rectangles_excluding_openings(&region, &[hole]);
        assert_eq!(four.len(), 4);
        let area: f64 = four.iter().map(|r| r.area_mm2()).sum();
        assert!((area - (3000.0 * 2500.0 - 1000.0 * 1100.0)).abs() < 1e-6);

        // Full coverage leaves zero rectangles.
        let cover = WallSurfaceRect::new(0.0, 3000.0, 0.0, 2500.0);
        assert!(wall_finish_region_rectangles_excluding_openings(&region, &[cover]).is_empty());
    }

    #[test]
    fn set_room_floor_finish_zones_and_wall_finish_regions_validate_and_clear() {
        let mut room = RoomRecord::new(Uuid::now_v7(), Uuid::now_v7(), Point::new(1500.0, 1500.0));
        let z1 = FloorFinishZone::new(
            rect_poly(0.0, 0.0, 1500.0, 1500.0),
            SurfaceFinishSpec::from_preset("tile-light").unwrap(),
        );
        let z2_overlap = FloorFinishZone::new(
            rect_poly(1000.0, 0.0, 2500.0, 1500.0),
            SurfaceFinishSpec::from_preset("tile-slate").unwrap(),
        );
        assert!(set_room_floor_finish_zones(&mut room, vec![z1.clone(), z2_overlap]).is_err());
        assert!(!room.unknown.contains_key(FLOOR_FINISH_ZONES_FIELD));

        set_room_floor_finish_zones(&mut room, vec![z1.clone()]).expect("valid zone");
        assert_eq!(room_floor_finish_zones(&room).unwrap(), vec![z1]);
        set_room_floor_finish_zones(&mut room, vec![]).expect("clear zones");
        assert!(!room.unknown.contains_key(FLOOR_FINISH_ZONES_FIELD));

        let mut wall = Wall::new(
            Uuid::now_v7(),
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            150.0,
            2600.0,
        );
        let r1 = WallFinishRegion::new(
            WallSide::Left,
            500.0,
            2500.0,
            900.0,
            1500.0,
            SurfaceFinishSpec::solid("#dfe3e6"),
        );
        let r2_overlap = WallFinishRegion::new(
            WallSide::Left,
            2000.0,
            3000.0,
            1000.0,
            1600.0,
            SurfaceFinishSpec::solid("#ccd2d8"),
        );
        assert!(set_wall_finish_regions(&mut wall, vec![r1.clone(), r2_overlap]).is_err());
        assert!(!wall.unknown.contains_key(WALL_FINISH_REGIONS_FIELD));

        set_wall_finish_regions(&mut wall, vec![r1]).expect("valid region");
        let stored = wall_finish_regions(&wall).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].finish.base_color, "#DFE3E6");
        set_wall_finish_regions(&mut wall, vec![]).expect("clear regions");
        assert!(!wall.unknown.contains_key(WALL_FINISH_REGIONS_FIELD));
    }
}
