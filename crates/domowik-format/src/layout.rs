//! Realistic home-layout primitives: window sills, typed asset attachments,
//! semantic roles/layers, and built-in room floor finish resolution.
//!
//! All dimensions are millimetres; coordinate and dimension bounds match
//! [`COORD_BOUND_MM`] and [`DIMENSION_CAP_MM`]. Owned, cloneable document
//! values with no UI, renderer or network dependencies.

use crate::{
    appearance::RgbColor, Document, OpeningKind, Side, ValidationError, COORD_BOUND_MM,
    DIMENSION_CAP_MM,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Default vertical thickness of a floor-covering rug/mat in millimetres.
pub const DEFAULT_FLOOR_SURFACE_THICKNESS_MM: f64 = 8.0;

/// Reserved content-digest sentinel for parametric/unhydrated catalog assets
/// (e.g. items imported via `RoomFragment` v2 before model blobs are fetched).
/// Scene builders and asset resolvers MUST NOT look this digest up in a
/// content-addressed blob cache and MUST instead render a parametric
/// placeholder sized from `editorFootprintMm`/`editorHeightMm`.
pub const PLACEHOLDER_ASSET_DIGEST: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

fn default_floor_surface_thickness_mm() -> f64 {
    DEFAULT_FLOOR_SURFACE_THICKNESS_MM
}

/// Parametric physical window sill board hosted by a window [`crate::Opening`].
///
/// The top surface of the sill sits at `level.elevation_mm + opening.sill_mm`
/// so the window frame rests directly on top of the sill board. Projections
/// follow Domowik's oriented wall convention (`Left` = `+n̂`, `Right` = `−n̂`),
/// so wall reversal swaps `left_projection_mm` and `right_projection_mm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindowSill {
    /// Protrusion past the wall's `Left` (`+n̂`) finished face, in mm (`>= 0`).
    #[serde(default)]
    pub left_projection_mm: f64,
    /// Protrusion past the wall's `Right` (`−n̂`) finished face, in mm (`>= 0`).
    #[serde(default)]
    pub right_projection_mm: f64,
    /// Extension past each jamb along the wall axis, in mm (`>= 0`).
    #[serde(default)]
    pub overhang_mm: f64,
    /// Vertical board thickness, in mm (`> 0`).
    pub thickness_mm: f64,
    /// Optional solid finish colour; absent uses the scene's default stone/off-white.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<RgbColor>,
}

impl WindowSill {
    /// Standard symmetrical window sill (50 mm projection each side, 30 mm overhang & thickness).
    pub fn standard() -> Self {
        Self {
            left_projection_mm: 50.0,
            right_projection_mm: 50.0,
            overhang_mm: 30.0,
            thickness_mm: 30.0,
            color: None,
        }
    }

    /// Returns an equivalent sill after its host wall reverses (`startMm <-> endMm`).
    pub fn reversed(&self) -> Self {
        Self {
            left_projection_mm: self.right_projection_mm,
            right_projection_mm: self.left_projection_mm,
            overhang_mm: self.overhang_mm,
            thickness_mm: self.thickness_mm,
            color: self.color,
        }
    }

    /// Validates numeric bounds in millimetres.
    pub fn is_valid(&self) -> bool {
        non_negative(self.left_projection_mm)
            && non_negative(self.right_projection_mm)
            && non_negative(self.overhang_mm)
            && positive(self.thickness_mm)
    }
}

/// Authoritative mounting relationship for an [`crate::AssetInstance`].
///
/// When present, Rust derives the effective 2D/3D pose from this attachment
/// rather than relying solely on free-floating `transform.translation_mm`.
/// Wall attachments participate in wall moves, splits, reversals, and deletions
/// atomically in `domowik-edit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AssetAttachment {
    /// Standard floor-standing item (same semantics as absent attachment).
    Floor,
    /// Flat floor-covering item (area rug, carpet mat). Ranks underneath
    /// standing furniture in 2D selection and lifts slightly above the floor
    /// slab in 3D to avoid z-fighting.
    FloorSurface {
        #[serde(default = "default_floor_surface_thickness_mm")]
        thickness_mm: f64,
    },
    /// Mounted on one finished face of a host wall (light switch, electrical
    /// receptacle, wall sconce, thermostat, radiator, curtain, wall art).
    Wall {
        host_wall_id: Uuid,
        side: Side,
        /// Parametric position along the host wall's centre line in `[0, 1]`.
        u: f64,
        /// Bottom elevation above the host level's finished floor, in mm.
        elevation_mm: f64,
        /// Offset along the host face's outward normal in mm (`0` = flush on
        /// the finished wall face, positive pushes into the room, negative
        /// recesses into the wall).
        #[serde(default)]
        inset_mm: f64,
    },
    /// Mounted on or suspended from a ceiling datum. When `ceiling_height_mm`
    /// is omitted, resolves against `level.elevation_mm + level.default_ceiling_height_mm`;
    /// when supplied (e.g. by a surveyed room fragment whose walls differ from
    /// the level default), resolves against `level.elevation_mm + ceiling_height_mm`.
    /// Anchored to `level_id` rather than derived room topology (R5.1.8).
    Ceiling {
        /// Distance downward from the ceiling surface to the fixture top, in mm (`>= 0`).
        #[serde(default)]
        drop_mm: f64,
        /// Optional room-specific ceiling height above `level.elevation_mm` in mm (`> 0`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ceiling_height_mm: Option<f64>,
    },
}

impl AssetAttachment {
    /// Returns the host wall ID when this attachment is wall-hosted.
    pub fn host_wall_id(&self) -> Option<Uuid> {
        match self {
            Self::Wall { host_wall_id, .. } => Some(*host_wall_id),
            _ => None,
        }
    }

    /// True when this attachment is a flat floor-covering layer (rug/mat).
    pub fn is_floor_surface(&self) -> bool {
        matches!(self, Self::FloorSurface { .. })
    }
}

/// Semantic role for 2D technical drafting symbols and visibility layers.
///
/// Orthogonal to [`AssetAttachment`] and catalog category: e.g. a lamp may be
/// ceiling-, wall-, or floor-mounted while always appearing on the Lighting layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssetRole {
    Furniture,
    Rug,
    Switch,
    Receptacle,
    LampCeiling,
    LampWall,
    LampFloor,
    LampTable,
    Radiator,
    Thermostat,
    Curtain,
    Decor,
}

/// High-level visibility layer for 2D plan views and exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssetLayer {
    Furniture,
    Lighting,
    Electrical,
}

impl AssetRole {
    /// Visibility layer that controls this role in 2D views and exports.
    pub fn layer(self) -> AssetLayer {
        match self {
            Self::Furniture | Self::Rug | Self::Curtain | Self::Decor => AssetLayer::Furniture,
            Self::LampCeiling | Self::LampWall | Self::LampFloor | Self::LampTable => {
                AssetLayer::Lighting
            }
            Self::Switch | Self::Receptacle | Self::Radiator | Self::Thermostat => {
                AssetLayer::Electrical
            }
        }
    }

    /// True when this role represents a flat floor covering (area rug/mat).
    pub fn is_floor_surface(self) -> bool {
        matches!(self, Self::Rug)
    }

    /// Wire token matching serde camelCase serialization.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Furniture => "furniture",
            Self::Rug => "rug",
            Self::Switch => "switch",
            Self::Receptacle => "receptacle",
            Self::LampCeiling => "lampCeiling",
            Self::LampWall => "lampWall",
            Self::LampFloor => "lampFloor",
            Self::LampTable => "lampTable",
            Self::Radiator => "radiator",
            Self::Thermostat => "thermostat",
            Self::Curtain => "curtain",
            Self::Decor => "decor",
        }
    }

    /// Parse from canonical camelCase or kebab-case token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "furniture" => Some(Self::Furniture),
            "rug" | "carpet" => Some(Self::Rug),
            "switch" | "light-switch" => Some(Self::Switch),
            "receptacle" | "outlet" | "socket" => Some(Self::Receptacle),
            "lampCeiling" | "lamp-ceiling" | "ceiling-lamp" => Some(Self::LampCeiling),
            "lampWall" | "lamp-wall" | "wall-lamp" | "sconce" => Some(Self::LampWall),
            "lampFloor" | "lamp-floor" | "floor-lamp" => Some(Self::LampFloor),
            "lampTable" | "lamp-table" | "table-lamp" => Some(Self::LampTable),
            "radiator" => Some(Self::Radiator),
            "thermostat" => Some(Self::Thermostat),
            "curtain" | "curtains" | "blinds" => Some(Self::Curtain),
            "decor" => Some(Self::Decor),
            _ => None,
        }
    }
}

/// Visual surface pattern family for resolved built-in room floor finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FloorPattern {
    Solid,
    WoodPlank,
    TileGrid,
    CarpetWeave,
    Concrete,
}

/// Resolved built-in floor finish from `RoomRecord.floor_style_ref`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloorFinish {
    pub id: &'static str,
    pub label: &'static str,
    pub color: RgbColor,
    pub pattern: FloorPattern,
}

/// Canonical built-in floor finish presets shared by 2D, 3D, CLI and editor UI.
pub const FLOOR_FINISH_PRESETS: &[FloorFinish] = &[
    FloorFinish {
        id: "wood-oak",
        label: "Warm oak",
        color: RgbColor([198, 160, 114]),
        pattern: FloorPattern::WoodPlank,
    },
    FloorFinish {
        id: "wood-light",
        label: "Pale birch",
        color: RgbColor([222, 200, 165]),
        pattern: FloorPattern::WoodPlank,
    },
    FloorFinish {
        id: "wood-walnut",
        label: "Dark walnut",
        color: RgbColor([124, 88, 59]),
        pattern: FloorPattern::WoodPlank,
    },
    FloorFinish {
        id: "tile-light",
        label: "Light ceramic tile",
        color: RgbColor([220, 216, 206]),
        pattern: FloorPattern::TileGrid,
    },
    FloorFinish {
        id: "tile-slate",
        label: "Slate tile",
        color: RgbColor([96, 102, 110]),
        pattern: FloorPattern::TileGrid,
    },
    FloorFinish {
        id: "carpet-beige",
        label: "Beige carpet",
        color: RgbColor([207, 194, 172]),
        pattern: FloorPattern::CarpetWeave,
    },
    FloorFinish {
        id: "carpet-grey",
        label: "Grey carpet",
        color: RgbColor([154, 157, 158]),
        pattern: FloorPattern::CarpetWeave,
    },
    FloorFinish {
        id: "concrete",
        label: "Polished concrete",
        color: RgbColor([169, 170, 166]),
        pattern: FloorPattern::Concrete,
    },
];

impl FloorFinish {
    /// Resolves a `RoomRecord.floor_style_ref` token into a built-in preset or
    /// `#RRGGBB` solid finish. Unrecognized opaque tokens return `None` without
    /// error so external style references survive round trips untouched.
    pub fn resolve(style_ref: &str) -> Option<Self> {
        if let Some(preset) = FLOOR_FINISH_PRESETS.iter().find(|p| p.id == style_ref) {
            return Some(*preset);
        }
        RgbColor::parse(style_ref).ok().map(|color| Self {
            id: "custom",
            label: "Custom colour",
            color,
            pattern: FloorPattern::Solid,
        })
    }

    /// Converts this resolved floor finish preset or custom hex colour into an
    /// explicit procedural [`crate::finishes::SurfaceFinishSpec`].
    pub fn to_surface_finish(self) -> crate::finishes::SurfaceFinishSpec {
        crate::finishes::SurfaceFinishSpec::from_floor_finish(self)
    }
}

fn coordinate(v: f64) -> bool {
    v.is_finite() && v.abs() <= COORD_BOUND_MM
}

fn positive(v: f64) -> bool {
    v.is_finite() && v > 0.0 && v <= DIMENSION_CAP_MM
}

fn non_negative(v: f64) -> bool {
    v.is_finite() && (0.0..=DIMENSION_CAP_MM).contains(&v)
}

impl Document {
    /// Asset instances attached to `wall_id`, in document order.
    pub fn wall_attached_assets(
        &self,
        wall_id: Uuid,
    ) -> impl Iterator<Item = &crate::AssetInstance> {
        self.asset_instances.iter().filter(move |a| {
            a.attachment
                .as_ref()
                .and_then(AssetAttachment::host_wall_id)
                == Some(wall_id)
        })
    }

    /// True when the document uses `0.3` layout features (`windowSill`,
    /// `attachment`, or `role`). Older `0.1`/`0.2` documents return `false`.
    pub fn has_layout_extensions(&self) -> bool {
        self.openings.iter().any(|o| o.window_sill.is_some())
            || self
                .asset_instances
                .iter()
                .any(|a| a.attachment.is_some() || a.role.is_some())
    }

    pub(crate) fn validate_layout(&self, errors: &mut Vec<ValidationError>) {
        let mut fail = |id: Uuid, reason: &str| {
            errors.push(ValidationError::Layout {
                id,
                reason: reason.into(),
            });
        };

        for opening in &self.openings {
            if let Some(sill) = &opening.window_sill {
                if opening.kind != OpeningKind::Window {
                    fail(opening.id, "windowSill is only valid on window openings");
                }
                if !sill.is_valid() {
                    fail(
                        opening.id,
                        "windowSill dimensions must be finite, non-negative projections/overhang and positive thickness within bounds",
                    );
                }
            }
        }

        for asset in &self.asset_instances {
            let Some(attachment) = &asset.attachment else {
                continue;
            };
            match attachment {
                AssetAttachment::Floor => {}
                AssetAttachment::FloorSurface { thickness_mm } => {
                    if !positive(*thickness_mm) {
                        fail(
                            asset.id,
                            "floorSurface thicknessMm must be positive and within dimension bounds",
                        );
                    }
                }
                AssetAttachment::Wall {
                    host_wall_id,
                    side: _,
                    u,
                    elevation_mm,
                    inset_mm,
                } => {
                    match self.wall(*host_wall_id) {
                        None => fail(asset.id, "wall attachment references unknown hostWallId"),
                        Some(wall) => {
                            if wall.level_id != asset.level_id {
                                fail(
                                    asset.id,
                                    "wall attachment hostWallId must be on the same level as the asset",
                                );
                            }
                        }
                    }
                    if !u.is_finite() || !(0.0..=1.0).contains(u) {
                        fail(asset.id, "wall attachment u must be finite and in [0, 1]");
                    }
                    if !coordinate(*elevation_mm) {
                        fail(
                            asset.id,
                            "wall attachment elevationMm must be finite and within coordinate bounds",
                        );
                    } else if let Some(level) = self.level(asset.level_id) {
                        if !coordinate(level.elevation_mm + *elevation_mm) {
                            fail(
                                asset.id,
                                "wall attachment derived elevation exceeds coordinate bounds",
                            );
                        }
                    }
                    if !inset_mm.is_finite() || inset_mm.abs() > DIMENSION_CAP_MM {
                        fail(
                            asset.id,
                            "wall attachment insetMm must be finite and within dimension bounds",
                        );
                    }
                }
                AssetAttachment::Ceiling {
                    drop_mm,
                    ceiling_height_mm,
                } => {
                    if !non_negative(*drop_mm) {
                        fail(
                            asset.id,
                            "ceiling attachment dropMm must be finite, non-negative and within dimension bounds",
                        );
                    }
                    if let Some(h) = ceiling_height_mm {
                        if !positive(*h) {
                            fail(
                                asset.id,
                                "ceiling attachment ceilingHeightMm must be finite, positive and within dimension bounds",
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Resolved plan-space pose of an [`crate::AssetInstance`] in millimetres/degrees,
/// derived authoritatively from its [`AssetAttachment`] (or legacy `transform` +
/// `editorElevationMm` when unattached).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedAssetPose {
    /// Plan-plane centre `[x, y]` in millimetres.
    pub translation_mm: [f64; 2],
    /// Plan yaw in degrees (CCW); at `0°`, the model's front (`-Z` in glTF) faces `+Y`.
    pub rotation_deg: f64,
    /// Bottom elevation offset relative to the asset's host `level.elevation_mm`, in mm.
    pub elevation_mm: f64,
}

/// Reads optional `editorFootprintMm` (`[width_mm, depth_mm]`) from an asset's
/// preserved `unknown` map when both dimensions are finite and within bounds.
pub fn editor_footprint_mm(asset: &crate::AssetInstance) -> Option<[f64; 2]> {
    let arr = asset.unknown.get("editorFootprintMm")?.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    let w = arr[0].as_f64()?;
    let d = arr[1].as_f64()?;
    (positive(w) && positive(d)).then_some([w, d])
}

/// Reads optional `editorHeightMm` from an asset's preserved `unknown` map when
/// finite and within bounds.
pub fn editor_height_mm(asset: &crate::AssetInstance) -> Option<f64> {
    asset
        .unknown
        .get("editorHeightMm")
        .and_then(serde_json::Value::as_f64)
        .filter(|h| positive(*h))
}

/// Source-independent physical dimensions of an [`crate::AssetInstance`] in millimetres.
///
/// Unifies dimension resolution across 3D scene placement, 2D hit-testing,
/// clearance analysis, wall/ceiling attachment resolution, PNG/SVG export, and
/// CLI/MCP inspection so every consumer derives identical single-scaled extents.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedAssetDimensions {
    /// Unscaled physical `[width, depth, height]` in millimetres (overall exterior
    /// extent including protruding hardware). Pass `unscaled_mm[1]` and
    /// `unscaled_mm[2]` into [`resolve_asset_pose`], which applies `scale_uniform`
    /// internally.
    pub unscaled_mm: [f64; 3],
    /// Effective scaled physical `[width, depth, height]` in millimetres.
    pub scaled_mm: [f64; 3],
    /// Positive finite uniform scale applied to `unscaled_mm` (defaults to `1.0`
    /// for malformed legacy values).
    pub scale_uniform: f64,
    /// True when footprint (`width`, `depth`) fell back to caller defaults.
    pub footprint_approximate: bool,
    /// True when height fell back to caller defaults or proportional inference.
    pub height_approximate: bool,
    /// True when vertical height was explicitly specified via `FloorSurface.thickness_mm`
    /// or `editorHeightMm` (as opposed to inferred from `height_ratio` or fallback).
    pub explicit_vertical: bool,
}

impl ResolvedAssetDimensions {
    /// True when either footprint or height relied on fallback defaults.
    pub fn is_approximate(&self) -> bool {
        self.footprint_approximate || self.height_approximate
    }
}

/// Resolves an asset's unscaled and effective scaled physical dimensions `[W, D, H]` in mm.
///
/// Precedence:
/// - **Footprint `[W, D]`:** `editorFootprintMm` → caller-provided `measured_mm[0..2]`
///   → `default_footprint_mm` (marked approximate).
/// - **Height `H`:** authoritative `FloorSurface.thickness_mm` → `editorHeightMm`
///   → caller-provided `measured_mm[2]` → `default_height_mm` (marked approximate;
///   defaults to `unscaled_width` if `None`).
pub fn resolve_asset_dimensions(
    asset: &crate::AssetInstance,
    measured_mm: Option<[f64; 3]>,
    default_footprint_mm: [f64; 2],
    default_height_mm: Option<f64>,
) -> ResolvedAssetDimensions {
    if let Some(spec) = asset.parametric() {
        let [w, d, spec_h] = spec.dimensions_mm();
        let h = match (spec.default_attachment(), &asset.attachment) {
            (
                AssetAttachment::FloorSurface { .. },
                Some(AssetAttachment::FloorSurface { thickness_mm }),
            ) if positive(*thickness_mm) => *thickness_mm,
            _ => spec_h,
        };
        let unscaled_mm = [w, d, h];
        return ResolvedAssetDimensions {
            unscaled_mm,
            scaled_mm: unscaled_mm,
            scale_uniform: 1.0,
            footprint_approximate: false,
            height_approximate: false,
            explicit_vertical: true,
        };
    }
    let valid_measured = measured_mm.filter(|m| m.iter().all(|v| positive(*v)));
    let explicit_fp = editor_footprint_mm(asset);
    let (fp, footprint_approximate) = match explicit_fp {
        Some(fp) => (fp, false),
        None => match valid_measured {
            Some(m) => ([m[0], m[1]], false),
            None => (default_footprint_mm, true),
        },
    };

    let floor_surface_thickness = match asset.attachment {
        Some(AssetAttachment::FloorSurface { thickness_mm }) if positive(thickness_mm) => {
            Some(thickness_mm)
        }
        _ => None,
    };
    let explicit_h = editor_height_mm(asset);
    let explicit_vertical = floor_surface_thickness.is_some() || explicit_h.is_some();
    let (height, height_approximate) = if let Some(t) = floor_surface_thickness {
        (t, false)
    } else if let Some(h) = explicit_h {
        (h, false)
    } else if let Some(m) = valid_measured {
        (m[2], false)
    } else {
        (default_height_mm.unwrap_or(fp[0]), true)
    };

    let scale_uniform =
        if asset.transform.scale_uniform.is_finite() && asset.transform.scale_uniform > 0.0 {
            asset.transform.scale_uniform
        } else {
            1.0
        };
    let unscaled_mm = [fp[0], fp[1], height];
    let scaled_mm = [
        unscaled_mm[0] * scale_uniform,
        unscaled_mm[1] * scale_uniform,
        unscaled_mm[2] * scale_uniform,
    ];
    ResolvedAssetDimensions {
        unscaled_mm,
        scaled_mm,
        scale_uniform,
        footprint_approximate,
        height_approximate,
        explicit_vertical,
    }
}

/// Resolves dimensions for 3D scene placement where an untagged asset's height
/// derives from `unscaled_width * height_ratio`.
pub fn resolve_asset_dimensions_for_scene(
    asset: &crate::AssetInstance,
    height_ratio: f64,
) -> ResolvedAssetDimensions {
    let safe_ratio = if height_ratio.is_finite() && height_ratio > 0.0 {
        height_ratio
    } else {
        1.0
    };
    let base_fp = editor_footprint_mm(asset).unwrap_or([1000.0, 1000.0]);
    resolve_asset_dimensions(asset, None, [1000.0, 1000.0], Some(base_fp[0] * safe_ratio))
}

/// True when any placed asset instance on any level uses a parametric source.
pub fn has_parametric_assets(doc: &Document) -> bool {
    doc.asset_instances
        .iter()
        .any(crate::AssetInstance::is_parametric)
}

/// Convenience wrapper passing `dims.unscaled_mm` into [`resolve_asset_pose`] so
/// `scale_uniform` is never applied twice.
pub fn resolve_asset_pose_with_dims(
    doc: &Document,
    asset: &crate::AssetInstance,
    dims: ResolvedAssetDimensions,
) -> ResolvedAssetPose {
    resolve_asset_pose(doc, asset, dims.unscaled_mm[1], dims.unscaled_mm[2])
}

/// Reads an optional measurement provenance hint from an entity's preserved
/// `unknown` map (FORMAT-SPEC §8 U2) without modifying `.domo` schema
/// compatibility.
///
/// Recognized keys:
/// - `"measurementProvenance"`: `"manual" | "calibrated-scan" | "uncalibrated-scan" | "catalog-approx"`
/// - `"scanCalibrated"`: `bool` (`true` -> `"calibrated-scan"`, `false` -> `"uncalibrated-scan"`)
/// - `"scanCalibration"`: `"calibrated" | "uncalibrated"`
/// - `"measurementSource"` / `"surveySource"` / `"source"`:
///   - `"manual"` -> `"manual"`
///   - `"calibrated-scan"` -> `"calibrated-scan"`
///   - `"uncalibrated-scan" | "photo-scan" | "room-survey" | "scan" | "lidar" | "laser-scan"` -> `"uncalibrated-scan"`
///     (sensor technology alone does not establish calibration without explicit
///     `"scanCalibrated": true`, `"scanCalibration": "calibrated"`, or `"calibrated-scan"`)
///   - `"catalog-approx" | "catalog"` -> `"catalog-approx"`
pub fn measurement_provenance_hint(
    unknown: &serde_json::Map<String, serde_json::Value>,
) -> Option<&'static str> {
    if let Some(raw) = unknown
        .get("measurementProvenance")
        .and_then(serde_json::Value::as_str)
    {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => return Some("manual"),
            "calibrated-scan" | "calibrated_scan" | "calibratedscan" => {
                return Some("calibrated-scan")
            }
            "uncalibrated-scan" | "uncalibrated_scan" | "uncalibratedscan" => {
                return Some("uncalibrated-scan")
            }
            "catalog-approx" | "catalog_approx" | "catalogapprox" => return Some("catalog-approx"),
            _ => {}
        }
    }
    if let Some(cal) = unknown
        .get("scanCalibrated")
        .and_then(serde_json::Value::as_bool)
    {
        return Some(if cal {
            "calibrated-scan"
        } else {
            "uncalibrated-scan"
        });
    }
    if let Some(cal) = unknown
        .get("scanCalibration")
        .and_then(serde_json::Value::as_str)
    {
        match cal.trim().to_ascii_lowercase().as_str() {
            "calibrated" => return Some("calibrated-scan"),
            "uncalibrated" => return Some("uncalibrated-scan"),
            _ => {}
        }
    }
    for key in ["measurementSource", "surveySource", "source"] {
        if let Some(src) = unknown.get(key).and_then(serde_json::Value::as_str) {
            match src.trim().to_ascii_lowercase().as_str() {
                "manual" => return Some("manual"),
                "calibrated-scan" | "calibrated_scan" => {
                    return Some("calibrated-scan");
                }
                "uncalibrated-scan" | "uncalibrated_scan" | "photo-scan" | "photo_scan"
                | "room-survey" | "room_survey" | "scan" | "lidar" | "laser-scan"
                | "laser_scan" => {
                    return Some("uncalibrated-scan");
                }
                "catalog-approx" | "catalog_approx" | "catalog" => {
                    return Some("catalog-approx");
                }
                _ => {}
            }
        }
    }
    None
}

/// Convenience provenance-hint accessors across document/level/wall/room/asset
/// preserved `unknown` maps.
pub fn document_provenance_hint(doc: &Document) -> Option<&'static str> {
    measurement_provenance_hint(&doc.unknown)
}

pub fn level_provenance_hint(level: &crate::Level) -> Option<&'static str> {
    measurement_provenance_hint(&level.unknown)
}

pub fn wall_provenance_hint(wall: &crate::Wall) -> Option<&'static str> {
    measurement_provenance_hint(&wall.unknown)
}

pub fn room_provenance_hint(room: &crate::RoomRecord) -> Option<&'static str> {
    measurement_provenance_hint(&room.unknown)
}

pub fn asset_provenance_hint(asset: &crate::AssetInstance) -> Option<&'static str> {
    measurement_provenance_hint(&asset.unknown)
}

/// Derives the authoritative 2D/3D pose of `asset` from its attachment and
/// host geometry. `depth_mm` and `height_mm` are the asset's unscaled local
/// depth (plan Y at yaw 0) and vertical height in millimetres.
///
/// Deterministic binary64 geometry; falls back cleanly to the stored transform
/// if a wall host is missing or degenerate.
pub fn resolve_asset_pose(
    doc: &Document,
    asset: &crate::AssetInstance,
    depth_mm: f64,
    height_mm: f64,
) -> ResolvedAssetPose {
    let legacy_elevation = asset
        .unknown
        .get("editorElevationMm")
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && v.abs() <= COORD_BOUND_MM)
        .unwrap_or(0.0);
    let scale = if asset.transform.scale_uniform.is_finite() && asset.transform.scale_uniform > 0.0
    {
        asset.transform.scale_uniform
    } else {
        1.0
    };
    let safe_depth = if depth_mm.is_finite() && depth_mm > 0.0 {
        depth_mm * scale
    } else {
        0.0
    };
    let safe_height = if height_mm.is_finite() && height_mm > 0.0 {
        height_mm * scale
    } else {
        0.0
    };

    match &asset.attachment {
        None | Some(AssetAttachment::Floor) => ResolvedAssetPose {
            translation_mm: asset.transform.translation_mm,
            rotation_deg: asset.transform.rotation_deg,
            elevation_mm: legacy_elevation,
        },
        Some(AssetAttachment::FloorSurface { .. }) => ResolvedAssetPose {
            translation_mm: asset.transform.translation_mm,
            rotation_deg: asset.transform.rotation_deg,
            elevation_mm: if legacy_elevation > 0.0 {
                legacy_elevation
            } else {
                2.0
            },
        },
        Some(AssetAttachment::Wall {
            host_wall_id,
            side,
            u,
            elevation_mm,
            inset_mm,
        }) => {
            if let Some(wall) = doc.wall(*host_wall_id) {
                let a = wall.start();
                let b = wall.end();
                let dx = b.x - a.x;
                let dy = b.y - a.y;
                let len = dx.hypot(dy);
                if len > 0.0 && len.is_finite() {
                    let tx = dx / len;
                    let ty = dy / len;
                    let (nx, ny, yaw_deg) = match side {
                        Side::Left => (-ty, tx, dy.atan2(dx).to_degrees()),
                        Side::Right => (
                            ty,
                            -tx,
                            (dy.atan2(dx).to_degrees() + 180.0).rem_euclid(360.0),
                        ),
                    };
                    let px = a.x + dx * u;
                    let py = a.y + dy * u;
                    let offset = wall.thickness_mm / 2.0 + inset_mm + safe_depth / 2.0;
                    return ResolvedAssetPose {
                        translation_mm: [px + nx * offset, py + ny * offset],
                        rotation_deg: yaw_deg.rem_euclid(360.0),
                        elevation_mm: *elevation_mm,
                    };
                }
            }
            ResolvedAssetPose {
                translation_mm: asset.transform.translation_mm,
                rotation_deg: asset.transform.rotation_deg,
                elevation_mm: *elevation_mm,
            }
        }
        Some(AssetAttachment::Ceiling {
            drop_mm,
            ceiling_height_mm,
        }) => {
            let ceiling = ceiling_height_mm
                .filter(|h| h.is_finite() && *h > 0.0)
                .unwrap_or_else(|| {
                    doc.level(asset.level_id)
                        .map(|l| l.default_ceiling_height_mm)
                        .unwrap_or(2500.0)
                });
            ResolvedAssetPose {
                translation_mm: asset.transform.translation_mm,
                rotation_deg: asset.transform.rotation_deg,
                elevation_mm: ceiling - drop_mm - safe_height,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetInstance, InstanceTransform, Opening, Point, Wall};

    fn dummy_digest() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    #[test]
    fn window_sill_validation_and_reversal() {
        let mut doc = Document::with_ground_floor();
        let wall = Wall::new(
            doc.levels[0].id,
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            200.0,
            2600.0,
        );
        let mut win = Opening::window(wall.id, 0.5, 1200.0, 1300.0, 900.0, 200.0);
        win.window_sill = Some(WindowSill {
            left_projection_mm: 120.0,
            right_projection_mm: 20.0,
            overhang_mm: 40.0,
            thickness_mm: 30.0,
            color: Some(RgbColor([240, 238, 232])),
        });
        let rev = win.window_sill.as_ref().unwrap().reversed();
        assert_eq!(rev.left_projection_mm, 20.0);
        assert_eq!(rev.right_projection_mm, 120.0);

        doc.walls.push(wall);
        doc.openings.push(win);
        assert!(doc.has_layout_extensions());
        assert!(doc.validate().is_empty());

        // Reject sill on door
        doc.openings[0].kind = OpeningKind::Door;
        doc.openings[0].sill_mm = 0.0;
        assert!(doc
            .validate()
            .iter()
            .any(|e| matches!(e, ValidationError::Layout { .. })));
    }

    #[test]
    fn wall_attachment_validates_host_and_bounds() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(3000.0, 0.0),
            120.0,
            2500.0,
        );
        let wall_id = wall.id;
        doc.walls.push(wall);
        doc.asset_instances.push(AssetInstance {
            id: Uuid::now_v7(),
            level_id,
            source: crate::AssetSource::from_legacy_digest(dummy_digest()),
            transform: InstanceTransform::default(),
            display_name: Some("Light switch".into()),
            attachment: Some(AssetAttachment::Wall {
                host_wall_id: wall_id,
                side: Side::Left,
                u: 0.25,
                elevation_mm: 1100.0,
                inset_mm: 0.0,
            }),
            role: Some(AssetRole::Switch),
            unknown: Default::default(),
        });
        assert!(doc.validate().is_empty());
        assert_eq!(doc.wall_attached_assets(wall_id).count(), 1);

        // Out-of-range u fails validation
        doc.asset_instances[0].attachment = Some(AssetAttachment::Wall {
            host_wall_id: wall_id,
            side: Side::Left,
            u: 1.5,
            elevation_mm: 1100.0,
            inset_mm: 0.0,
        });
        assert!(doc
            .validate()
            .iter()
            .any(|e| matches!(e, ValidationError::Layout { .. })));
    }

    #[test]
    fn floor_finish_resolves_presets_and_hex_and_leaves_opaque_tokens_none() {
        assert_eq!(
            FloorFinish::resolve("wood-oak").unwrap().pattern,
            FloorPattern::WoodPlank
        );
        assert_eq!(
            FloorFinish::resolve("#112233").unwrap().color,
            RgbColor([0x11, 0x22, 0x33])
        );
        assert!(FloorFinish::resolve("custom:opaque-vendor-style").is_none());
    }

    #[test]
    fn asset_attachment_serializes_fields_as_camel_case() {
        let wall_id = Uuid::now_v7();
        let wall = AssetAttachment::Wall {
            host_wall_id: wall_id,
            side: Side::Left,
            u: 0.4,
            elevation_mm: 1100.0,
            inset_mm: 5.0,
        };
        let v = serde_json::to_value(&wall).unwrap();
        assert_eq!(v["kind"], "wall");
        assert_eq!(v["hostWallId"], wall_id.to_string());
        assert_eq!(v["elevationMm"], 1100.0);
        assert_eq!(v["insetMm"], 5.0);
        assert_eq!(serde_json::from_value::<AssetAttachment>(v).unwrap(), wall);

        let ceil: AssetAttachment =
            serde_json::from_value(serde_json::json!({"kind": "ceiling", "dropMm": 120.0}))
                .unwrap();
        assert_eq!(
            ceil,
            AssetAttachment::Ceiling {
                drop_mm: 120.0,
                ceiling_height_mm: None,
            }
        );

        let rug: AssetAttachment = serde_json::from_value(
            serde_json::json!({"kind": "floorSurface", "thicknessMm": 10.0}),
        )
        .unwrap();
        assert_eq!(rug, AssetAttachment::FloorSurface { thickness_mm: 10.0 });
    }

    #[test]
    fn sensor_source_alone_does_not_claim_calibrated_scan() {
        for raw_src in ["lidar", "laser-scan", "laser_scan", "scan", "photo-scan"] {
            let mut map = serde_json::Map::new();
            map.insert("measurementSource".into(), serde_json::json!(raw_src));
            assert_eq!(
                measurement_provenance_hint(&map),
                Some("uncalibrated-scan"),
                "source {raw_src:?} without calibration evidence must remain uncalibrated"
            );
        }

        // Affirmative calibration evidence promotes a scan to calibrated-scan.
        let mut cal_bool = serde_json::Map::new();
        cal_bool.insert("measurementSource".into(), serde_json::json!("lidar"));
        cal_bool.insert("scanCalibrated".into(), serde_json::json!(true));
        assert_eq!(
            measurement_provenance_hint(&cal_bool),
            Some("calibrated-scan")
        );

        let mut cal_str = serde_json::Map::new();
        cal_str.insert("measurementSource".into(), serde_json::json!("laser-scan"));
        cal_str.insert("scanCalibration".into(), serde_json::json!("calibrated"));
        assert_eq!(
            measurement_provenance_hint(&cal_str),
            Some("calibrated-scan")
        );

        let mut explicit = serde_json::Map::new();
        explicit.insert(
            "measurementSource".into(),
            serde_json::json!("calibrated-scan"),
        );
        assert_eq!(
            measurement_provenance_hint(&explicit),
            Some("calibrated-scan")
        );
    }

    #[test]
    fn resolve_asset_dimensions_precedence_and_single_scale_pose() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            200.0,
            2600.0,
        );
        let wall_id = wall.id;
        doc.walls.push(wall);

        let mut inst = AssetInstance {
            id: Uuid::now_v7(),
            level_id,
            source: crate::AssetSource::from_legacy_digest(dummy_digest()),
            transform: InstanceTransform {
                translation_mm: [1000.0, 500.0],
                scale_uniform: 2.0,
                rotation_deg: 0.0,
                unknown: Default::default(),
            },
            display_name: Some("Cabinet".into()),
            attachment: Some(AssetAttachment::Wall {
                host_wall_id: wall_id,
                side: Side::Left,
                u: 0.5,
                elevation_mm: 0.0,
                inset_mm: 0.0,
            }),
            role: Some(AssetRole::Furniture),
            unknown: Default::default(),
        };
        inst.unknown.insert(
            "editorFootprintMm".into(),
            serde_json::json!([600.0, 300.0]),
        );
        inst.unknown
            .insert("editorHeightMm".into(), serde_json::json!(900.0));

        let dims = resolve_asset_dimensions(&inst, None, [1000.0, 1000.0], Some(1000.0));
        assert_eq!(dims.unscaled_mm, [600.0, 300.0, 900.0]);
        assert_eq!(dims.scaled_mm, [1200.0, 600.0, 1800.0]);
        assert!(!dims.is_approximate());
        assert!(dims.explicit_vertical);

        // Wall center y = 0, wall half-thickness = 100, scaled depth/2 = 300 -> y = 400 (not 700!).
        let pose = resolve_asset_pose_with_dims(&doc, &inst, dims);
        assert!((pose.translation_mm[1] - 400.0).abs() < 1e-6);

        // FloorSurface thickness overrides editorHeightMm.
        inst.attachment = Some(AssetAttachment::FloorSurface { thickness_mm: 12.0 });
        let rug_dims = resolve_asset_dimensions(&inst, None, [1000.0, 1000.0], Some(1000.0));
        assert_eq!(rug_dims.unscaled_mm[2], 12.0);
        assert_eq!(rug_dims.scaled_mm[2], 24.0);
        assert!(rug_dims.explicit_vertical);
    }
}
