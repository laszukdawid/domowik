//! Room fragment import, preview, and atomic placement into an existing level.
//!
//! A [`RoomFragment`] describes one room by its clear interior polygon, per-edge
//! wall thicknesses, optional heights, and hosted openings. Placement plans the
//! entire gesture on a scratch projection of the destination level, reuses
//! matched existing partition walls without altering their axes, thicknesses,
//! heights, finishes, or matched openings, and emits one atomic operation batch
//! suitable for [`domowik_document::session::Session::commit`].
//!
//! # Coordinate & numerical guarantees
//!
//! - All lengths and coordinates are in **millimetres** in the document's
//!   right-handed XY plan frame (`+X` east, `+Y` north), bounded by
//!   [`COORD_BOUND_MM`] and [`DIMENSION_CAP_MM`].
//! - Fragment clear rings are counter-clockwise with implicit closure from the
//!   last vertex to the first; edge `i` runs from `vertices_mm[i]` to
//!   `vertices_mm[(i + 1) % n]`.
//! - Opening `near_jamb_mm` is measured from `vertices_mm[wall_index]` along
//!   that clear edge.
//! - Existing host walls are matched against transformed clear faces within
//!   [`FACE_MATCH_TOL_MM`] (1.0 mm) and [`ANGLE_MATCH_TOL_DEG`] (0.25°). Near
//!   misses or newly introduced solid-band overlaps are refused with an explicit
//!   diagnostic instead of silently creating double walls or slivers.
//! - Output is deterministic: host walls, openings, and cuts are processed in
//!   stable UUID / parametric order.

use crate::{
    apply_preview, create_room_operations, resolve_contacts, split_operations, EditError, WallEdit,
};
use domowik_document::operation::{Operation, OperationKind};
use domowik_document::warnings::{wall_area_overlap_warnings, WallAreaOverlapBlock};
pub use domowik_format::room_fragment::*;
use domowik_format::{
    appearance::validate_material_colors,
    finishes::{
        floor_finish_zones_overlap, set_room_floor_finish_zones, validate_simple_polygon,
        FloorFinishZone, WallFinishRegion,
    },
    host_local_to_world, is_well_formed_digest,
    layout::{
        resolve_asset_dimensions, resolve_asset_pose, resolve_asset_pose_with_dims,
        AssetAttachment, WindowSill,
    },
    normalize_angle_deg, normalize_zero, param_along, topology_cell, world_to_host_local,
    AssetInstance, ConstructionBody, Document, Entity, Hinge, InstanceTransform, JoinMember,
    Opening, OpeningKind, OpeningMechanism, ParametricAsset, Point, RectFootprint, Role,
    RoomRecord, Side, SupportAttachment, Wall, WallJoin, COORD_BOUND_MM, DIMENSION_CAP_MM,
    DISPLAY_STRING_CAP_BYTES, EDITOR_ELEVATION_FIELD,
};
use domowik_geometry::arrangement::{classify_point, Containment};
use domowik_geometry::polygon::{signed_double_area, Polygon};
use domowik_geometry::rooms::{self, RoomStatus};
use domowik_geometry::wall_polygon;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

/// Maximum perpendicular distance (mm) from an existing host wall's physical
/// face (measured at both ends of the shared interval and edge endpoints) for
/// an incoming clear edge to be treated as flush with that host.
pub const FACE_MATCH_TOL_MM: f64 = 1.0;
/// Maximum angular deviation (degrees) between an incoming clear edge and a
/// collinear existing host wall.
pub const ANGLE_MATCH_TOL_DEG: f64 = 0.25;
/// Angular window (degrees) within which a non-matching overlapping wall band
/// is reported as an explicit incompatible wall contact.
const NEAR_PARALLEL_ANGLE_DEG: f64 = 5.0;
/// Minimum overlap length (mm) along a host axis for an edge to reuse that host.
pub const MIN_HOST_OVERLAP_MM: f64 = 1.0;
/// Minimum clear interior edge length (mm) accepted in a fragment (v1 frozen limit).
pub const MIN_FRAGMENT_EDGE_MM: f64 = 50.0;
/// Minimum clear interior polygon area (mm²) accepted in a fragment (v1 frozen limit).
pub const MIN_FRAGMENT_AREA_MM2: f64 = 10_000.0;
/// Snap tolerance (mm) for snapping a computed host cut point onto an existing
/// host wall's endpoint to avoid microscopic split slivers.
const ENDPOINT_SNAP_TOL_MM: f64 = 1.0;
/// Maximum miter offset multiple relative to `max(th_prev, th_next)`.
const MAX_MITER_RATIO: f64 = 12.0;
/// Maximum horizontal jamb residual (mm) for automatic opening matching.
const MAX_OPENING_JAMB_RESIDUAL_MM: f64 = 150.0;
/// Maximum vertical sill/head residual (mm) for automatic opening matching.
const MAX_OPENING_VERT_RESIDUAL_MM: f64 = 150.0;
/// Minimum horizontal intersection-over-union for automatic opening matching.
const MIN_OPENING_HORIZ_IOU: f64 = 0.65;
/// Minimum vertical intersection-over-union for automatic opening matching.
const MIN_OPENING_VERT_IOU: f64 = 0.65;

/// Maximum perpendicular wall/doorway near-miss distance (mm) reported as a
/// structured loop-closure discrepancy diagnostic (WP-2.3).
pub const LOOP_CLOSURE_MAX_GAP_MM: f64 = 250.0;
/// Maximum heading mismatch (deg) reported as a near-miss loop-closure
/// discrepancy diagnostic (WP-2.3).
pub const LOOP_CLOSURE_MAX_ANGLE_DEG: f64 = 3.0;
/// Minimum overlap length along a host wall (mm) for a near-miss wall discrepancy.
const LOOP_CLOSURE_MIN_OVERLAP_MM: f64 = 50.0;

/// Calibration provenance status for an edge involved in a loop-closure discrepancy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CalibrationState {
    Calibrated,
    Estimated,
}

/// Structured diagnostic emitted when placing a room leaves a near-miss wall or
/// doorway gap (`1..250 mm` or `0.25°..3.0°`) against an existing room on the
/// same level. Pure diagnostic — never silently warps or stretches walls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopClosureDiscrepancy {
    pub fragment_wall_index: usize,
    pub host_wall_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_opening_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_room_name: Option<String>,
    pub gap_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jamb_delta_mm: Option<f64>,
    pub angle_delta_deg: f64,
    pub fragment_calibration: CalibrationState,
    pub host_calibration: CalibrationState,
    pub summary: String,
}

/// Which local fragment point a free placement's `(x, y)` positions and
/// rotates around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlacementAnchor {
    /// Centre of the fragment clear polygon's axis-aligned bounding box.
    #[default]
    BboxCenter,
    /// Fragment local origin `[0, 0]`.
    Origin,
}

/// Reference alignment along a host wall for [`RoomPlacementMode::AttachWall`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WallAlign {
    /// Align the incoming edge's start (along the host direction) to `host.start`.
    Start,
    /// Centre the incoming edge along the host wall.
    #[default]
    Center,
    /// Align the incoming edge's end (along the host direction) to `host.end`.
    End,
}

/// How the incoming room's rigid pose on the target level is specified.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum RoomPlacementMode {
    /// Place the fragment rigidly at `position_mm` rotated CCW by `rotation_deg`
    /// around `anchor`.
    #[serde(rename_all = "camelCase")]
    Free {
        position_mm: [f64; 2],
        #[serde(default)]
        rotation_deg: f64,
        #[serde(default)]
        anchor: PlacementAnchor,
    },
    /// Attach `fragment_wall_index` flush to the free physical face of
    /// `host_wall_id`, optionally sliding along the host's direction.
    #[serde(rename_all = "camelCase")]
    AttachWall {
        fragment_wall_index: usize,
        host_wall_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_side: Option<Side>,
        #[serde(default)]
        align: WallAlign,
        #[serde(default)]
        slide_mm: f64,
    },
    /// Attach `fragment_opening_index`'s wall flush to `host_opening_id`'s wall
    /// and align the two openings' physical centres along the host axis.
    #[serde(rename_all = "camelCase")]
    AttachOpening {
        fragment_opening_index: usize,
        host_opening_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_side: Option<Side>,
    },
}

/// Placement request shared by preview, CLI, and editor bridges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomPlacementRequest {
    pub level_id: Uuid,
    pub fragment: RoomFragment,
    pub placement: RoomPlacementMode,
}

/// Effective resolution of one fragment edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdgeResolution {
    pub fragment_wall_index: usize,
    pub requested_thickness_mm: f64,
    pub effective_thickness_mm: f64,
    pub reused_host_wall_ids: Vec<Uuid>,
    pub new_wall_segments: usize,
}

/// Effective resolution of one fragment opening.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum OpeningResolution {
    /// A new opening will be created on `host_wall_id`.
    #[serde(rename_all = "camelCase")]
    Created {
        fragment_opening_index: usize,
        opening_id: Uuid,
        host_wall_id: Uuid,
        u: f64,
        reversed_from_fragment: bool,
    },
    /// An existing physical opening on the shared partition is retained
    /// untouched; residuals record disagreement between incoming and existing.
    #[serde(rename_all = "camelCase")]
    MatchedExisting {
        fragment_opening_index: usize,
        existing_opening_id: Uuid,
        host_wall_id: Uuid,
        start_jamb_residual_mm: f64,
        end_jamb_residual_mm: f64,
        width_diff_mm: f64,
    },
}

/// Preview geometry for one newly created wall segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedWall {
    pub id: Uuid,
    pub fragment_wall_index: usize,
    pub start_mm: [f64; 2],
    pub end_mm: [f64; 2],
    pub thickness_mm: f64,
    pub height_mm: f64,
}

/// Final derived clear interior face admitted for the newly placed room.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalRoomFace {
    pub outer_mm: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes_mm: Vec<Vec<[f64; 2]>>,
    pub area_m2: f64,
}

/// Final post-split, post-contact-resolution wall segment involved in placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalWallSegment {
    pub id: Uuid,
    pub start_mm: [f64; 2],
    pub end_mm: [f64; 2],
    pub thickness_mm: f64,
    pub height_mm: f64,
    pub is_new: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragment_wall_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_wall_id: Option<Uuid>,
}

/// Read-only preview and diagnostic summary of a valid room placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomPlacementReport {
    pub level_id: Uuid,
    pub clear_ring_mm: Vec<[f64; 2]>,
    pub final_face: FinalRoomFace,
    pub final_walls: Vec<FinalWallSegment>,
    pub planned_walls: Vec<PlannedWall>,
    pub edges: Vec<EdgeResolution>,
    pub openings: Vec<OpeningResolution>,
    pub reused_host_wall_ids: Vec<Uuid>,
    pub split_host_wall_ids: Vec<Uuid>,
    pub splits: usize,
    pub joins: usize,
    pub room_record_id: Uuid,
    pub room_seed_mm: [f64; 2],
    pub enclosed_area_m2: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling_height_applied_to_new_walls_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed_item_ids: Vec<Uuid>,
    /// Mapping from v3 fragment-local `item.id` to newly allocated document `AssetInstance` UUID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub placed_item_id_map: BTreeMap<String, Uuid>,
    /// Newly created `FloorFinishZone` UUIDs attached to `room_record_id` (v3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed_floor_finish_zone_ids: Vec<Uuid>,
    /// Newly created `WallFinishRegion` UUIDs attached to placed/reused walls (v3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed_wall_finish_region_ids: Vec<Uuid>,
    /// Newly created `ConstructionBody` UUIDs created on `level_id` (v3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed_construction_body_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Near-miss multi-room loop-closure diagnostics against existing walls/doorways.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loop_closure_discrepancies: Vec<LoopClosureDiscrepancy>,
}

/// Complete planned atomic batch plus its diagnostic report.
#[derive(Debug, Clone)]
pub struct RoomPlacementEdit {
    pub operations: Vec<Operation>,
    pub report: RoomPlacementReport,
}

/// Why a room fragment or placement was refused.
#[derive(Debug, thiserror::Error)]
pub enum RoomPlacementError {
    #[error("fragment-too-large: fragment JSON exceeds {limit} bytes")]
    PayloadTooLarge { limit: usize },
    #[error("malformed-fragment: {0}")]
    MalformedJson(String),
    #[error("unsupported-fragment-version: expected schemaVersion 1..={expected}, got {got}")]
    UnsupportedVersion { expected: u32, got: u32 },
    #[error("invalid-fragment: {0}")]
    InvalidFragment(String),
    #[error("unknown-level: level {0} does not exist")]
    UnknownLevel(Uuid),
    #[error("unknown-host-wall: wall {0} does not exist on target level")]
    UnknownHostWall(Uuid),
    #[error("unknown-host-opening: opening {0} does not exist on target level")]
    UnknownHostOpening(Uuid),
    #[error("host-wall-enclosed: both sides of wall {wall_id} already belong to enclosed rooms")]
    HostBothSidesEnclosed { wall_id: Uuid },
    #[error("invalid-pose: {0}")]
    InvalidPose(String),
    #[error(
        "incompatible-wall-contact: fragment edge {fragment_wall_index} misses host wall \
         {host_wall_id} face (residuals: start {start_residual_mm:+.2} mm, end {end_residual_mm:+.2} mm)"
    )]
    IncompatibleWallContact {
        fragment_wall_index: usize,
        host_wall_id: Uuid,
        start_residual_mm: f64,
        end_residual_mm: f64,
    },
    #[error("collinear-thickness-step: {0}")]
    CollinearThicknessStep(String),
    #[error("geometry-construction: {0}")]
    GeometryConstruction(String),
    #[error("wall-band-overlap: new wall on fragment edge {fragment_wall_index} overlaps existing wall {existing_wall_id}")]
    WallBandOverlap {
        fragment_wall_index: usize,
        existing_wall_id: Uuid,
    },
    #[error("opening-conflict: {0}")]
    OpeningConflict(String),
    #[error(
        "space-already-enclosed: target region is already enclosed by existing walls \
         ({area_m2:.2} m²); name or edit the existing room instead"
    )]
    SpaceAlreadyEnclosed {
        area_m2: f64,
        existing_record_id: Option<Uuid>,
    },
    #[error("existing-room-altered: {0}")]
    ExistingRoomAltered(String),
    #[error("footprint-mismatch: {0}")]
    FootprintMismatch(String),
    #[error("no-enclosed-room: placement did not produce a valid enclosed room face")]
    NoEnclosedRoom,
    #[error(transparent)]
    Edit(#[from] EditError),
}

pub type PlacementResult<T> = std::result::Result<T, RoomPlacementError>;

/// Parse and validate a [`RoomFragment`] from UTF-8 JSON bytes with size bounds.
pub fn parse_room_fragment_json(bytes: &[u8]) -> PlacementResult<RoomFragment> {
    if bytes.len() > MAX_FRAGMENT_JSON_BYTES {
        return Err(RoomPlacementError::PayloadTooLarge {
            limit: MAX_FRAGMENT_JSON_BYTES,
        });
    }
    let raw: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| RoomPlacementError::MalformedJson(e.to_string()))?;
    if let Some(obj) = raw.as_object() {
        let ver = obj.get("schemaVersion").and_then(|v| v.as_u64());
        let has_v3_top_key = obj.contains_key("floorFinishZones")
            || obj.contains_key("wallFinishRegions")
            || obj.contains_key("constructionBodies");
        let has_v3_item_key = obj
            .get("items")
            .and_then(|items| items.as_array())
            .is_some_and(|items| {
                items.iter().any(|it| {
                    it.as_object().is_some_and(|m| {
                        m.contains_key("id")
                            || m.contains_key("parametric")
                            || m.contains_key("supportedBy")
                            || m.contains_key("presentation")
                    })
                })
            });
        if ver == Some(ROOM_FRAGMENT_VERSION as u64) {
            let has_v2_key = obj.contains_key("floorFinish")
                || obj.contains_key("items")
                || obj
                    .get("walls")
                    .and_then(|w| w.as_array())
                    .is_some_and(|ws| {
                        ws.iter().any(|w| {
                            w.as_object()
                                .is_some_and(|m| m.contains_key("interiorColor"))
                        })
                    })
                || obj
                    .get("openings")
                    .and_then(|o| o.as_array())
                    .is_some_and(|os| {
                        os.iter()
                            .any(|o| o.as_object().is_some_and(|m| m.contains_key("windowSill")))
                    });
            if has_v2_key || has_v3_top_key || has_v3_item_key {
                return Err(RoomPlacementError::InvalidFragment(
                    "schemaVersion 1 fragments cannot carry v2/v3 fields (floorFinish, interiorColor, windowSill, items, floorFinishZones, wallFinishRegions, constructionBodies); set schemaVersion to 2 or 3".into(),
                ));
            }
        } else if ver == Some(ROOM_FRAGMENT_V2_VERSION as u64)
            && (has_v3_top_key || has_v3_item_key)
        {
            return Err(RoomPlacementError::InvalidFragment(
                "schemaVersion 2 fragments cannot carry v3 fields (floorFinishZones, wallFinishRegions, constructionBodies, item id/parametric/supportedBy/presentation); set schemaVersion to 3".into(),
            ));
        }
    }
    let fragment: RoomFragment = serde_json::from_value(raw)
        .map_err(|e| RoomPlacementError::MalformedJson(e.to_string()))?;
    validate_room_fragment(&fragment)?;
    Ok(fragment)
}

/// Validate a [`RoomFragment`]'s version, ring topology, wall specs, openings,
/// v2/v3 items, and v3 floor finish zones, wall finish regions, and construction bodies.
pub fn validate_room_fragment(fragment: &RoomFragment) -> PlacementResult<()> {
    if fragment.schema_version != ROOM_FRAGMENT_VERSION
        && fragment.schema_version != ROOM_FRAGMENT_V2_VERSION
        && fragment.schema_version != ROOM_FRAGMENT_V3_VERSION
    {
        return Err(RoomPlacementError::UnsupportedVersion {
            expected: ROOM_FRAGMENT_V3_VERSION,
            got: fragment.schema_version,
        });
    }
    if fragment.schema_version == ROOM_FRAGMENT_VERSION {
        let uses_v2 = fragment.floor_finish.is_some()
            || !fragment.items.is_empty()
            || fragment.walls.iter().any(|w| w.interior_color.is_some())
            || fragment.openings.iter().any(|o| o.window_sill.is_some());
        if uses_v2 || fragment.has_v3_features() {
            return Err(RoomPlacementError::InvalidFragment(
                "schemaVersion 1 fragments cannot carry v2/v3 fields; set schemaVersion to 2 or 3"
                    .into(),
            ));
        }
    }
    if fragment.schema_version == ROOM_FRAGMENT_V2_VERSION && fragment.has_v3_features() {
        return Err(RoomPlacementError::InvalidFragment(
            "schemaVersion 2 fragments cannot carry v3 fields (floorFinishZones, wallFinishRegions, constructionBodies, item id/parametric/supportedBy/presentation); set schemaVersion to 3".into(),
        ));
    }
    if let Some(ref finish) = fragment.floor_finish {
        if finish.is_empty() || finish.len() > DISPLAY_STRING_CAP_BYTES {
            return Err(RoomPlacementError::InvalidFragment(
                "floorFinish must be a non-empty string within display string cap".into(),
            ));
        }
    }
    if fragment.items.len() > MAX_FRAGMENT_ITEMS {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "fragment has {} items, exceeding cap of {MAX_FRAGMENT_ITEMS}",
            fragment.items.len()
        )));
    }
    let n = fragment.vertices_mm.len();
    if n < 3 {
        return Err(RoomPlacementError::InvalidFragment(
            "fragment requires at least 3 vertices".into(),
        ));
    }
    if n > MAX_FRAGMENT_VERTICES {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "fragment has {n} vertices, exceeding cap of {MAX_FRAGMENT_VERTICES}"
        )));
    }
    if fragment.walls.len() != n {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "walls count ({}) must match verticesMm count ({n})",
            fragment.walls.len()
        )));
    }
    if fragment.openings.len() > MAX_FRAGMENT_OPENINGS {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "fragment has {} openings, exceeding cap of {MAX_FRAGMENT_OPENINGS}",
            fragment.openings.len()
        )));
    }
    if let Some(ch) = fragment.ceiling_height_mm {
        if !ch.is_finite() || ch <= 0.0 || ch > DIMENSION_CAP_MM {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "ceilingHeightMm ({ch}) must be finite and in (0, {DIMENSION_CAP_MM}]"
            )));
        }
    }

    let pts: Vec<Point> = fragment
        .vertices_mm
        .iter()
        .enumerate()
        .map(|(i, [x, y])| {
            if !x.is_finite() || !y.is_finite() {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "vertex {i} has non-finite coordinates"
                )));
            }
            let p = Point::new(*x, *y);
            if !p.is_within_bounds() {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "vertex {i} exceeds coordinate bound {COORD_BOUND_MM} mm"
                )));
            }
            Ok(p)
        })
        .collect::<PlacementResult<_>>()?;

    let mut edge_lengths = Vec::with_capacity(n);
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let len = a.distance_to(b);
        if !len.is_finite() || len < MIN_FRAGMENT_EDGE_MM {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "edge {i} length ({len:.2} mm) is below minimum {MIN_FRAGMENT_EDGE_MM} mm"
            )));
        }
        edge_lengths.push(len);

        let w = &fragment.walls[i];
        if !w.thickness_mm.is_finite() || w.thickness_mm <= 0.0 || w.thickness_mm > DIMENSION_CAP_MM
        {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "wall {i} thicknessMm ({}) must be in (0, {DIMENSION_CAP_MM}]",
                w.thickness_mm
            )));
        }
        if let Some(h) = w.height_mm {
            if !h.is_finite() || h <= 0.0 || h > DIMENSION_CAP_MM {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "wall {i} heightMm ({h}) must be in (0, {DIMENSION_CAP_MM}]"
                )));
            }
        }
    }

    let area2 = signed_double_area(&pts);
    if !area2.is_finite() || area2 <= 0.0 {
        return Err(RoomPlacementError::InvalidFragment(
            "fragment clear ring must be strictly counter-clockwise with positive area".into(),
        ));
    }
    if area2 * 0.5 < MIN_FRAGMENT_AREA_MM2 {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "fragment clear area ({:.1} mm²) is below minimum {MIN_FRAGMENT_AREA_MM2} mm²",
            area2 * 0.5
        )));
    }

    // Simple polygon check: no non-adjacent edges may intersect.
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        for j in (i + 1)..n {
            if j == i || j == (i + 1) % n || (j + 1) % n == i {
                continue;
            }
            let c = pts[j];
            let d = pts[(j + 1) % n];
            if segments_intersect_closed(a, b, c, d) {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "fragment clear ring self-intersects between edges {i} and {j}"
                )));
            }
        }
    }

    // Validate openings individually and for same-wall 2D (horizontal + vertical) overlaps.
    #[derive(Clone, Copy)]
    struct OpeningBox {
        idx: usize,
        lo: f64,
        hi: f64,
        v_lo: f64,
        v_hi: f64,
    }
    let mut by_wall: BTreeMap<usize, Vec<OpeningBox>> = BTreeMap::new();
    for (idx, op) in fragment.openings.iter().enumerate() {
        if op.wall_index >= n {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "opening {idx} references out-of-range wallIndex {} (walls={n})",
                op.wall_index
            )));
        }
        let elen = edge_lengths[op.wall_index];
        if !op.near_jamb_mm.is_finite()
            || !op.width_mm.is_finite()
            || !op.height_mm.is_finite()
            || !op.sill_mm.is_finite()
        {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "opening {idx} has non-finite dimensions"
            )));
        }
        if op.width_mm <= 0.0 || op.width_mm > DIMENSION_CAP_MM {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "opening {idx} widthMm must be in (0, {DIMENSION_CAP_MM}]"
            )));
        }
        if op.height_mm <= 0.0 || op.height_mm > DIMENSION_CAP_MM {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "opening {idx} heightMm must be in (0, {DIMENSION_CAP_MM}]"
            )));
        }
        if op.sill_mm < 0.0 || op.sill_mm > DIMENSION_CAP_MM {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "opening {idx} sillMm must be in [0, {DIMENSION_CAP_MM}]"
            )));
        }
        if op.kind == OpeningKind::Door && op.sill_mm != 0.0 {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "door opening {idx} must have sillMm == 0"
            )));
        }
        if op.near_jamb_mm <= 0.0 || op.near_jamb_mm + op.width_mm >= elen {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "opening {idx} span [{:.1}, {:.1}] must fit strictly inside edge {} ({:.1} mm)",
                op.near_jamb_mm,
                op.near_jamb_mm + op.width_mm,
                op.wall_index,
                elen
            )));
        }
        if let Some(swing) = op.swing_deg {
            if !swing.is_finite() || !(0.0..=180.0).contains(&swing) {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "opening {idx} swingDeg ({swing}) must be in [0, 180]"
                )));
            }
        }
        if let Some(mech) = op.mechanism {
            if !mech.accepts(op.kind) {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "opening {idx} mechanism {mech:?} is incompatible with kind {:?}",
                    op.kind
                )));
            }
        }
        if let Some(ref sill) = op.window_sill {
            if op.kind != OpeningKind::Window {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "opening {idx}: windowSill is only valid on window openings"
                )));
            }
            if !sill.is_valid() {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "opening {idx}: windowSill dimensions are out of bounds"
                )));
            }
        }

        let lo = op.near_jamb_mm;
        let hi = op.near_jamb_mm + op.width_mm;
        let v_lo = op.sill_mm;
        let v_hi = op.sill_mm + op.height_mm;
        let siblings = by_wall.entry(op.wall_index).or_default();
        for other in siblings.iter() {
            // Exact R4.1.4 rule: conflict iff BOTH horizontal and vertical intervals
            // intersect with strictly positive length.
            let h_ov = lo.max(other.lo) < hi.min(other.hi);
            let v_ov = v_lo.max(other.v_lo) < v_hi.min(other.v_hi);
            if h_ov && v_ov {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "openings {} and {idx} overlap on wallIndex {}",
                    other.idx, op.wall_index
                )));
            }
        }
        siblings.push(OpeningBox {
            idx,
            lo,
            hi,
            v_lo,
            v_hi,
        });
    }

    // Validate v3 floorFinishZones (caps, simple polygons, finish specs, pairwise non-overlap).
    if fragment.floor_finish_zones.len() > MAX_FRAGMENT_FLOOR_FINISH_ZONES {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "fragment has {} floorFinishZones, exceeding cap of {MAX_FRAGMENT_FLOOR_FINISH_ZONES}",
            fragment.floor_finish_zones.len()
        )));
    }
    for (idx, zone) in fragment.floor_finish_zones.iter().enumerate() {
        if zone.vertices_mm.len() > MAX_FRAGMENT_VERTICES {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "floorFinishZone {idx} has {} vertices, exceeding cap of {MAX_FRAGMENT_VERTICES}",
                zone.vertices_mm.len()
            )));
        }
        zone.finish.validate().map_err(|e| {
            RoomPlacementError::InvalidFragment(format!("floorFinishZone {idx}: {e}"))
        })?;
        validate_simple_polygon(&zone.vertices_mm).map_err(|e| {
            RoomPlacementError::InvalidFragment(format!("floorFinishZone {idx}: {e}"))
        })?;
    }
    for (i, a) in fragment.floor_finish_zones.iter().enumerate() {
        for (j, b) in fragment.floor_finish_zones.iter().enumerate().skip(i + 1) {
            if floor_finish_zones_overlap(&a.vertices_mm, &b.vertices_mm) {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "floorFinishZones {i} and {j} overlap"
                )));
            }
        }
    }

    // Validate v3 wallFinishRegions (caps, wall index, extents, finish spec, same-face non-overlap).
    if fragment.wall_finish_regions.len() > MAX_FRAGMENT_WALL_FINISH_REGIONS {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "fragment has {} wallFinishRegions, exceeding cap of {MAX_FRAGMENT_WALL_FINISH_REGIONS}",
            fragment.wall_finish_regions.len()
        )));
    }
    for (idx, region) in fragment.wall_finish_regions.iter().enumerate() {
        if region.wall_index >= n {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "wallFinishRegion {idx} references out-of-range wallIndex {} (walls={n})",
                region.wall_index
            )));
        }
        region.finish.validate().map_err(|e| {
            RoomPlacementError::InvalidFragment(format!("wallFinishRegion {idx}: {e}"))
        })?;
        let elen = edge_lengths[region.wall_index];
        let wall_h_cap = fragment.walls[region.wall_index]
            .height_mm
            .or(fragment.ceiling_height_mm)
            .unwrap_or(DIMENSION_CAP_MM);
        if !region.start_mm.is_finite()
            || !region.end_mm.is_finite()
            || region.start_mm < 0.0
            || region.start_mm >= region.end_mm
            || region.end_mm > elen
        {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "wallFinishRegion {idx} horizontal span [{:.1}, {:.1}] must satisfy 0 <= startMm < endMm <= {:.1} on wallIndex {}",
                region.start_mm, region.end_mm, elen, region.wall_index
            )));
        }
        if !region.bottom_mm.is_finite()
            || !region.top_mm.is_finite()
            || region.bottom_mm < 0.0
            || region.bottom_mm >= region.top_mm
            || region.top_mm > wall_h_cap
        {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "wallFinishRegion {idx} vertical span [{:.1}, {:.1}] must satisfy 0 <= bottomMm < topMm <= {:.1} on wallIndex {}",
                region.bottom_mm, region.top_mm, wall_h_cap, region.wall_index
            )));
        }
    }
    for (i, a) in fragment.wall_finish_regions.iter().enumerate() {
        for (j, b) in fragment.wall_finish_regions.iter().enumerate().skip(i + 1) {
            if a.wall_index == b.wall_index
                && a.side == b.side
                && a.start_mm < b.end_mm
                && b.start_mm < a.end_mm
                && a.bottom_mm < b.top_mm
                && b.bottom_mm < a.top_mm
            {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "wallFinishRegions {i} and {j} overlap on wallIndex {} ({:?} face)",
                    a.wall_index, a.side
                )));
            }
        }
    }

    // Validate v3 constructionBodies (either explicit bottomOffsetsMm+thicknessMm or ceiling-relative dropMm).
    if fragment.construction_bodies.len() > MAX_FRAGMENT_CONSTRUCTION_BODIES {
        return Err(RoomPlacementError::InvalidFragment(format!(
            "fragment has {} constructionBodies, exceeding cap of {MAX_FRAGMENT_CONSTRUCTION_BODIES}",
            fragment.construction_bodies.len()
        )));
    }
    for (idx, body) in fragment.construction_bodies.iter().enumerate() {
        if body.name.trim().is_empty() || body.name.len() > DISPLAY_STRING_CAP_BYTES {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "constructionBody {idx} name must be non-empty and at most {DISPLAY_STRING_CAP_BYTES} bytes"
            )));
        }
        if !body.footprint.valid() {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "constructionBody {idx} ({:?}) footprint is invalid",
                body.name
            )));
        }
        match (
            body.drop_mm,
            body.bottom_offsets_mm,
            body.thickness_mm,
            body.ceiling_height_mm,
        ) {
            (Some(drop_mm), None, None, ceiling_override) => {
                if !drop_mm.is_finite() || drop_mm <= 0.0 || drop_mm > DIMENSION_CAP_MM {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "constructionBody {idx} dropMm ({drop_mm}) must be finite and in (0, {DIMENSION_CAP_MM}]"
                    )));
                }
                if let Some(ch) = ceiling_override {
                    if !ch.is_finite() || ch <= 0.0 || ch > DIMENSION_CAP_MM {
                        return Err(RoomPlacementError::InvalidFragment(format!(
                            "constructionBody {idx} ceilingHeightMm ({ch}) must be finite and in (0, {DIMENSION_CAP_MM}]"
                        )));
                    }
                }
                if let Some(eff_ch) = ceiling_override.or(fragment.ceiling_height_mm) {
                    if drop_mm >= eff_ch {
                        return Err(RoomPlacementError::InvalidFragment(format!(
                            "constructionBody {idx} dropMm ({drop_mm}) must be less than ceiling height ({eff_ch})"
                        )));
                    }
                }
            }
            (None, Some(bottom_offsets_mm), Some(thickness_mm), None) => {
                if !thickness_mm.is_finite()
                    || thickness_mm <= 0.0
                    || thickness_mm > DIMENSION_CAP_MM
                {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "constructionBody {idx} thicknessMm ({thickness_mm}) must be finite and in (0, {DIMENSION_CAP_MM}]"
                    )));
                }
                for (end_i, off) in bottom_offsets_mm.iter().enumerate() {
                    if !off.is_finite()
                        || off.abs() > COORD_BOUND_MM
                        || (*off + thickness_mm).abs() > COORD_BOUND_MM
                    {
                        return Err(RoomPlacementError::InvalidFragment(format!(
                            "constructionBody {idx} bottomOffsetsMm[{end_i}] ({off}) is non-finite or exceeds ±{COORD_BOUND_MM} mm"
                        )));
                    }
                }
            }
            _ => {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "constructionBody {idx} ({:?}) must specify either ceiling-relative dropMm (with optional ceilingHeightMm) OR explicit bottomOffsetsMm and thicknessMm, never both or neither",
                    body.name
                )));
            }
        }
    }

    // Validate v2/v3 items (dimensions, optional digest/colors, explicit parametric,
    // fragment-local IDs, supportedBy DAG, and room-local placements).
    let topo_order = fragment
        .topological_item_order()
        .map_err(RoomPlacementError::InvalidFragment)?;
    let ceiling_cap = fragment.ceiling_height_mm.unwrap_or(DIMENSION_CAP_MM);

    for (idx, item) in fragment.items.iter().enumerate() {
        if item.name.trim().is_empty() || item.name.len() > DISPLAY_STRING_CAP_BYTES {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "item {idx} name must be non-empty and at most {DISPLAY_STRING_CAP_BYTES} bytes"
            )));
        }
        if let Some(ref cat) = item.catalog_id {
            if cat.is_empty() || cat.len() > 120 {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "item {idx} catalogId must be 1..=120 bytes"
                )));
            }
        }
        if let Some(ref digest) = item.digest {
            if !is_well_formed_digest(digest) {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "item {idx} digest {digest:?} is malformed"
                )));
            }
        }
        if item
            .dimensions_mm
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.0 || *v > DIMENSION_CAP_MM)
        {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "item {idx} dimensionsMm must be positive finite values <= {DIMENSION_CAP_MM}"
            )));
        }
        if let Some(ref colors) = item.material_colors {
            validate_material_colors(colors).map_err(|e| {
                RoomPlacementError::InvalidFragment(format!("item {idx} materialColors: {e}"))
            })?;
        }
        if let Some(ref spec) = item.parametric {
            spec.validate().map_err(|e| {
                RoomPlacementError::InvalidFragment(format!("item {idx} parametric: {e}"))
            })?;
            match item.placement {
                FragmentItemPlacement::FloorSurface { thickness_mm, .. } => {
                    if !spec.default_attachment().is_floor_surface() {
                        return Err(RoomPlacementError::InvalidFragment(format!(
                            "item {idx} parametric archetype {:?} cannot use floorSurface placement",
                            spec.archetype_id()
                        )));
                    }
                    if (thickness_mm - spec.dimensions_mm()[2]).abs() > 1.0 {
                        return Err(RoomPlacementError::InvalidFragment(format!(
                            "item {idx} floorSurface thicknessMm ({thickness_mm}) must match parametric height ({})",
                            spec.dimensions_mm()[2]
                        )));
                    }
                }
                FragmentItemPlacement::Wall { .. } | FragmentItemPlacement::Ceiling { .. } => {
                    if spec.default_attachment().is_floor_surface() {
                        return Err(RoomPlacementError::InvalidFragment(format!(
                            "item {idx} floor-surface parametric archetype {:?} cannot use wall or ceiling placement",
                            spec.archetype_id()
                        )));
                    }
                }
                FragmentItemPlacement::Floor { .. } => {}
            }
        }
        if item.supported_by.is_some()
            && matches!(
                item.placement,
                FragmentItemPlacement::Wall { .. } | FragmentItemPlacement::Ceiling { .. }
            )
        {
            return Err(RoomPlacementError::InvalidFragment(format!(
                "item {idx} cannot combine supportedBy with a wall or ceiling placement"
            )));
        }
        let has_explicit_support_pos = item
            .supported_by
            .as_ref()
            .is_some_and(|s| s.local_position_mm.is_some());
        match item.placement {
            FragmentItemPlacement::Floor {
                position_mm,
                rotation_deg,
                elevation_mm,
            } => {
                let pt = Point::from(position_mm);
                if !pt.is_within_bounds()
                    || !rotation_deg.is_finite()
                    || !elevation_mm.is_finite()
                    || elevation_mm < 0.0
                    || elevation_mm > ceiling_cap
                {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} floor placement has out-of-bounds or non-finite values"
                    )));
                }
                if !has_explicit_support_pos && !point_in_or_near_ring(pt, &pts, 10.0) {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} floor position ({:.1}, {:.1}) lies outside the room clear ring",
                        pt.x, pt.y
                    )));
                }
            }
            FragmentItemPlacement::FloorSurface {
                position_mm,
                rotation_deg,
                thickness_mm,
            } => {
                let pt = Point::from(position_mm);
                if !pt.is_within_bounds()
                    || !rotation_deg.is_finite()
                    || !thickness_mm.is_finite()
                    || thickness_mm <= 0.0
                    || thickness_mm > DIMENSION_CAP_MM
                {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} floorSurface placement has invalid coordinates or thicknessMm"
                    )));
                }
                if !has_explicit_support_pos && !point_in_or_near_ring(pt, &pts, 10.0) {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} floorSurface position ({:.1}, {:.1}) lies outside the room clear ring",
                        pt.x, pt.y
                    )));
                }
            }
            FragmentItemPlacement::Ceiling {
                position_mm,
                rotation_deg,
                drop_mm,
            } => {
                let pt = Point::from(position_mm);
                if !pt.is_within_bounds()
                    || !rotation_deg.is_finite()
                    || !drop_mm.is_finite()
                    || drop_mm < 0.0
                    || drop_mm > ceiling_cap
                {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} ceiling placement has invalid coordinates or dropMm"
                    )));
                }
                if !point_in_or_near_ring(pt, &pts, 10.0) {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} ceiling position ({:.1}, {:.1}) lies outside the room clear ring",
                        pt.x, pt.y
                    )));
                }
            }
            FragmentItemPlacement::Wall {
                wall_index,
                along_wall_mm,
                elevation_mm,
                inset_mm,
            } => {
                if wall_index >= n {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} references out-of-range wallIndex {wall_index} (walls={n})"
                    )));
                }
                let elen = edge_lengths[wall_index];
                let wall_h_cap = fragment.walls[wall_index]
                    .height_mm
                    .or(fragment.ceiling_height_mm)
                    .unwrap_or(DIMENSION_CAP_MM);
                if !along_wall_mm.is_finite() || along_wall_mm < 0.0 || along_wall_mm > elen {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} alongWallMm ({along_wall_mm}) must lie in [0, {elen:.1}]"
                    )));
                }
                if !elevation_mm.is_finite()
                    || elevation_mm < 0.0
                    || elevation_mm > wall_h_cap
                    || !inset_mm.is_finite()
                    || !(-200.0..=500.0).contains(&inset_mm)
                {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "item {idx} wall placement elevationMm ({elevation_mm}) or insetMm ({inset_mm}) out of valid range"
                    )));
                }
            }
        }
    }

    // Validate resolved poses of any supportedBy items (ensuring explicit localPositionMm
    // stays inside the room clear ring and stacked elevation stays within ceiling bounds).
    if fragment.items.iter().any(|i| i.supported_by.is_some()) {
        let resolved_poses = fragment
            .resolve_fragment_local_item_poses(&topo_order)
            .map_err(RoomPlacementError::InvalidFragment)?;
        for (idx, item) in fragment.items.iter().enumerate() {
            if item.supported_by.is_none() {
                continue;
            }
            let pose = resolved_poses[idx];
            let pt = Point::from(pose.position_mm);
            if !point_in_or_near_ring(pt, &pts, 10.0) {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "item {idx} resolved supportedBy position ({:.1}, {:.1}) lies outside the room clear ring",
                    pt.x, pt.y
                )));
            }
            if pose.elevation_mm < 0.0 || pose.elevation_mm > ceiling_cap {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "item {idx} resolved supportedBy elevation ({:.1} mm) lies outside [0, {:.1}]",
                    pose.elevation_mm, ceiling_cap
                )));
            }
        }
    }

    Ok(())
}

/// Capability-controlled placement options for [`place_room_operations_with_options`].
///
/// The `RoomFragment` v2 wire schema stays unchanged (`deny_unknown_fields`).
/// Callers opt into converting recognized first-party `catalogId` items into
/// parametric furniture via `prefer_parametric: true`; private/generated GLBs
/// without a recognized first-party `catalogId` are always preserved verbatim.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoomPlacementOptions {
    pub prefer_parametric: bool,
}

/// Resolves a v2 [`FragmentItem`] into a [`domowik_format::ParametricAsset`] at
/// its exact measured `dimensions_mm` when `catalog_id` names a recognized
/// first-party parametric catalog item and its dimensions lie within valid
/// structural bounds. Private/custom GLB items (`catalog_id: None`) and
/// unrecognized static catalog items always return `None`.
pub fn resolve_parametric_fragment_item(
    item: &FragmentItem,
) -> Option<domowik_format::ParametricAsset> {
    let cat_id = item.catalog_id.as_deref()?;
    match item.placement {
        FragmentItemPlacement::FloorSurface { thickness_mm, .. } => {
            // Only floor-surface parametric archetypes (rugs) may replace a
            // FloorSurface fragment item, and the parametric height must equal
            // the fragment's physical surface thickness (never turning an 8 mm
            // floor surface into a 500 mm table or bypassing the 40 mm rug max).
            let dims = [item.dimensions_mm[0], item.dimensions_mm[1], thickness_mm];
            let spec = domowik_format::ParametricAsset::from_legacy_catalog_id_exact(cat_id, dims)?;
            if !spec.default_attachment().is_floor_surface() {
                return None;
            }
            Some(spec)
        }
        FragmentItemPlacement::Ceiling { .. } => None,
        FragmentItemPlacement::Wall { .. } => {
            let spec = domowik_format::ParametricAsset::from_legacy_catalog_id_exact(
                cat_id,
                item.dimensions_mm,
            )?;
            if spec.default_attachment().is_floor_surface() {
                return None;
            }
            Some(spec)
        }
        FragmentItemPlacement::Floor { .. } => {
            domowik_format::ParametricAsset::from_legacy_catalog_id_exact(
                cat_id,
                item.dimensions_mm,
            )
        }
    }
}

/// Plan a read-only preview of placing `request` into `doc`.
///
/// Runs the exact same validation, host matching, scratch splitting, opening
/// reconciliation, and room-enclosure proof as [`place_room_operations`].
pub fn preview_room_placement(
    doc: &Document,
    request: &RoomPlacementRequest,
) -> PlacementResult<RoomPlacementReport> {
    Ok(place_room_operations(doc, request)?.report)
}

/// Build one atomic operation batch placing `request` into `doc`.
///
/// Does not mutate `doc`; callers commit `edit.operations` through
/// `Session::commit` as one undoable batch.
pub fn place_room_operations(
    doc: &Document,
    request: &RoomPlacementRequest,
) -> PlacementResult<RoomPlacementEdit> {
    place_room_operations_with_options(doc, request, RoomPlacementOptions::default())
}

/// Like [`place_room_operations`], with explicit capability-controlled options
/// (such as converting recognized first-party `catalogId` items to parametric
/// furniture during placement while preserving custom/private GLBs verbatim).
pub fn place_room_operations_with_options(
    doc: &Document,
    request: &RoomPlacementRequest,
    options: RoomPlacementOptions,
) -> PlacementResult<RoomPlacementEdit> {
    validate_room_fragment(&request.fragment)?;
    let level = doc
        .level(request.level_id)
        .ok_or(RoomPlacementError::UnknownLevel(request.level_id))?;
    let level_id = level.id;
    let before_rooms = rooms::project_level(doc, level_id);
    place_room_operations_precomputed(doc, level_id, &before_rooms, request, options)
}

fn place_room_operations_precomputed(
    doc: &Document,
    level_id: Uuid,
    before_rooms: &rooms::LevelRooms,
    request: &RoomPlacementRequest,
    options: RoomPlacementOptions,
) -> PlacementResult<RoomPlacementEdit> {
    let level = doc
        .level(level_id)
        .ok_or(RoomPlacementError::UnknownLevel(level_id))?;
    let fragment = &request.fragment;

    // 1. Resolve rigid 2D transform of the clear interior ring.
    let explicit_opening_pair = match &request.placement {
        RoomPlacementMode::AttachOpening {
            fragment_opening_index,
            host_opening_id,
            ..
        } => Some((*fragment_opening_index, *host_opening_id)),
        _ => None,
    };
    let clear_ring = resolve_transformed_ring(doc, level_id, before_rooms, request)?;
    let n = clear_ring.len();
    for (i, p) in clear_ring.iter().enumerate() {
        if !p.x.is_finite() || !p.y.is_finite() || !p.is_within_bounds() {
            return Err(RoomPlacementError::InvalidPose(format!(
                "transformed vertex {i} ({}, {}) is out of document bounds",
                p.x, p.y
            )));
        }
    }

    // 2. Match transformed clear edges against existing host wall physical faces BEFORE building
    //    incoming centerlines (prevents unequal-thickness centerline offset errors).
    let existing_walls: Vec<&Wall> = {
        let mut ws: Vec<&Wall> = doc.walls_on_level(level_id).collect();
        ws.sort_by_key(|w| w.id);
        ws
    };

    let mut edge_hosts: Vec<Vec<MatchedHost>> = vec![Vec::new(); n];
    let mut warnings: Vec<String> = Vec::new();
    let cos_tol = ANGLE_MATCH_TOL_DEG.to_radians().cos();
    let cos_near = NEAR_PARALLEL_ANGLE_DEG.to_radians().cos();

    for i in 0..n {
        let p0 = clear_ring[i];
        let p1 = clear_ring[(i + 1) % n];
        let (tx, ty, edge_len) = unit_vec(p0, p1).ok_or_else(|| {
            RoomPlacementError::GeometryConstruction(format!("degenerate transformed edge {i}"))
        })?;
        // CCW clear ring: inward normal = (-ty, tx), outward normal into wall = (ty, -tx).
        let (out_x, out_y) = (ty, -tx);

        for &w in &existing_walls {
            let Some((ux, uy, w_len)) = unit_vec(w.start(), w.end()) else {
                continue;
            };
            let dot = tx * ux + ty * uy;
            if dot.abs() < cos_near {
                continue;
            }
            // Same direction (dot > 0) => incoming room sits on host's Left (+n_L) face.
            // Opposite direction (dot < 0) => incoming room sits on host's Right (-n_L) face.
            let same_dir = dot > 0.0;
            let (face_nx, face_ny) = if same_dir { (-uy, ux) } else { (uy, -ux) };
            let half_w = w.thickness_mm * 0.5;

            // Check 1D span overlap along host axis (using edge endpoints projected onto host).
            let s0 = (p0.x - w.start().x) * ux + (p0.y - w.start().y) * uy;
            let s1 = (p1.x - w.start().x) * ux + (p1.y - w.start().y) * uy;
            let (s_lo, s_hi) = (s0.min(s1), s0.max(s1));
            let ov_lo = s_lo.max(0.0);
            let ov_hi = s_hi.min(w_len);
            let overlap_len = ov_hi - ov_lo;
            if overlap_len <= MIN_HOST_OVERLAP_MM {
                continue;
            }

            // Compute exact points on the incoming edge at both ends of the shared interval
            // and measure signed perpendicular residuals at both shared ends and edge endpoints.
            let ds = s1 - s0;
            let alpha_lo = if ds.abs() > 1e-9 {
                ((ov_lo - s0) / ds).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let alpha_hi = if ds.abs() > 1e-9 {
                ((ov_hi - s0) / ds).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let q_lo = Point::new(
                p0.x + alpha_lo * (p1.x - p0.x),
                p0.y + alpha_lo * (p1.y - p0.y),
            );
            let q_hi = Point::new(
                p0.x + alpha_hi * (p1.x - p0.x),
                p0.y + alpha_hi * (p1.y - p0.y),
            );
            let signed_d = |q: Point| (q.x - w.start().x) * face_nx + (q.y - w.start().y) * face_ny;
            let d_lo = signed_d(q_lo);
            let d_hi = signed_d(q_hi);
            let res_lo = d_lo - half_w;
            let res_hi = d_hi - half_w;
            let res_p0 = signed_d(p0) - half_w;
            let res_p1 = signed_d(p1) - half_w;

            // Report residuals ordered along the incoming fragment edge (p0 -> p1).
            let (start_residual_mm, end_residual_mm) = if same_dir {
                (res_lo, res_hi)
            } else {
                (res_hi, res_lo)
            };

            if dot.abs() >= cos_tol
                && res_lo.abs() <= FACE_MATCH_TOL_MM
                && res_hi.abs() <= FACE_MATCH_TOL_MM
                && res_p0.abs() <= FACE_MATCH_TOL_MM
                && res_p1.abs() <= FACE_MATCH_TOL_MM
            {
                edge_hosts[i].push(MatchedHost {
                    wall_id: w.id,
                    start: w.start(),
                    end: w.end(),
                    ux,
                    uy,
                    w_len,
                    thickness_mm: w.thickness_mm,
                    same_dir,
                    ov_lo,
                    ov_hi,
                });
            } else {
                // Check if the incoming wall band [d - frag_th, d] overlaps the existing wall band
                // [-half_w, +half_w] anywhere over the shared interval [q_lo, q_hi].
                let frag_th = fragment.walls[i].thickness_mm;
                let inc_lo = d_lo.min(d_hi) - frag_th;
                let inc_hi = d_lo.max(d_hi);
                let band_overlaps = inc_lo < half_w - 1e-3 && inc_hi > -half_w + 1e-3;
                if band_overlaps {
                    return Err(RoomPlacementError::IncompatibleWallContact {
                        fragment_wall_index: i,
                        host_wall_id: w.id,
                        start_residual_mm,
                        end_residual_mm,
                    });
                }
            }
        }

        // Verify all matched collinear hosts along edge i share one centerline & thickness
        // at BOTH of each segment's endpoints (prevents oblique/stepped multi-host drift).
        if edge_hosts[i].len() > 1 {
            let ref_h = &edge_hosts[i][0];
            for other in &edge_hosts[i][1..] {
                if (other.thickness_mm - ref_h.thickness_mm).abs() > 1e-3 {
                    return Err(RoomPlacementError::CollinearThicknessStep(format!(
                        "fragment edge {i} spans collinear host walls {} ({:.1} mm) and {} ({:.1} mm) \
                         with unequal thicknesses",
                        ref_h.wall_id, ref_h.thickness_mm, other.wall_id, other.thickness_mm
                    )));
                }
                let perp_s = ((other.start.x - ref_h.start.x) * (-ref_h.uy)
                    + (other.start.y - ref_h.start.y) * ref_h.ux)
                    .abs();
                let perp_e = ((other.end.x - ref_h.start.x) * (-ref_h.uy)
                    + (other.end.y - ref_h.start.y) * ref_h.ux)
                    .abs();
                if perp_s > FACE_MATCH_TOL_MM || perp_e > FACE_MATCH_TOL_MM {
                    return Err(RoomPlacementError::CollinearThicknessStep(format!(
                        "fragment edge {i} matches offset host axes {} and {} ({perp_s:.2} / {perp_e:.2} mm)",
                        ref_h.wall_id, other.wall_id
                    )));
                }
            }
        }
        let _ = (out_x, out_y, edge_len);
    }

    // Require positive reuse of the explicitly targeted host wall in AttachWall / AttachOpening.
    match &request.placement {
        RoomPlacementMode::AttachWall {
            fragment_wall_index,
            host_wall_id,
            ..
        } => {
            if !edge_hosts[*fragment_wall_index]
                .iter()
                .any(|h| h.wall_id == *host_wall_id)
            {
                return Err(RoomPlacementError::InvalidPose(format!(
                    "attachment slide/alignment detached fragment edge {fragment_wall_index} from host wall {host_wall_id}"
                )));
            }
        }
        RoomPlacementMode::AttachOpening {
            fragment_opening_index,
            host_opening_id,
            ..
        } => {
            let fop = &fragment.openings[*fragment_opening_index];
            if let Some(host_op) = doc.openings.iter().find(|o| o.id == *host_opening_id) {
                if !edge_hosts[fop.wall_index]
                    .iter()
                    .any(|h| h.wall_id == host_op.host_wall_id)
                {
                    return Err(RoomPlacementError::InvalidPose(format!(
                        "opening attachment detached fragment opening {fragment_opening_index} from host wall {}",
                        host_op.host_wall_id
                    )));
                }
            }
        }
        RoomPlacementMode::Free { .. } => {}
    }

    // 3. Build effective centerline support lines for all n edges and intersect adjacent lines.
    //    First detect collinear continuation walls for edges that have no direct overlapping host
    //    (e.g. a perimeter wall continuing cleanly across a T-junction from an adjacent room) so
    //    both rooms share one flush centerline and corner join without a microscopic stub or
    //    wall-area-overlap warning.
    let mut continuation_host: Vec<Option<MatchedHost>> = vec![None; n];
    for i in 0..n {
        if !edge_hosts[i].is_empty() {
            continue;
        }
        let prev = (i + n - 1) % n;
        let next = (i + 1) % n;
        let adj_max_half = edge_hosts[prev]
            .first()
            .map(|h| h.thickness_mm * 0.5)
            .into_iter()
            .chain(edge_hosts[next].first().map(|h| h.thickness_mm * 0.5))
            .fold(0.0_f64, f64::max);
        if adj_max_half <= 0.0 {
            continue;
        }
        let p0 = clear_ring[i];
        let p1 = clear_ring[(i + 1) % n];
        let (tx, ty, _) = unit_vec(p0, p1).unwrap();
        let max_gap = adj_max_half + ENDPOINT_SNAP_TOL_MM;

        for &w in &existing_walls {
            let Some((ux, uy, w_len)) = unit_vec(w.start(), w.end()) else {
                continue;
            };
            let dot = tx * ux + ty * uy;
            if dot.abs() < cos_tol {
                continue;
            }
            let same_dir = dot > 0.0;
            let (face_nx, face_ny) = if same_dir { (-uy, ux) } else { (uy, -ux) };
            let d_clear0 = (p0.x - w.start().x) * face_nx + (p0.y - w.start().y) * face_ny;
            let d_clear1 = (p1.x - w.start().x) * face_nx + (p1.y - w.start().y) * face_ny;
            if (d_clear0 - w.thickness_mm * 0.5).abs() > FACE_MATCH_TOL_MM
                || (d_clear1 - w.thickness_mm * 0.5).abs() > FACE_MATCH_TOL_MM
            {
                continue;
            }
            // Must be adjacent across the shared partition (non-overlapping, small gap <= half partition).
            let s0 = (p0.x - w.start().x) * ux + (p0.y - w.start().y) * uy;
            let s1 = (p1.x - w.start().x) * ux + (p1.y - w.start().y) * uy;
            let (s_lo, s_hi) = (s0.min(s1), s0.max(s1));
            let gap = if s_lo >= w_len {
                s_lo - w_len
            } else if s_hi <= 0.0 {
                -s_hi
            } else {
                continue;
            };
            if gap <= max_gap {
                continuation_host[i] = Some(MatchedHost {
                    wall_id: w.id,
                    start: w.start(),
                    end: w.end(),
                    ux,
                    uy,
                    w_len,
                    thickness_mm: w.thickness_mm,
                    same_dir,
                    ov_lo: 0.0,
                    ov_hi: 0.0,
                });
                break;
            }
        }
    }

    let mut support_lines: Vec<SupportLine> = Vec::with_capacity(n);
    let mut effective_thickness: Vec<f64> = Vec::with_capacity(n);
    let mut ceiling_applied = false;

    for i in 0..n {
        let p0 = clear_ring[i];
        let p1 = clear_ring[(i + 1) % n];
        let (tx, ty, _) = unit_vec(p0, p1).ok_or_else(|| {
            RoomPlacementError::GeometryConstruction(format!("degenerate transformed edge {i}"))
        })?;
        let (out_x, out_y) = (ty, -tx);

        if let Some(h) = edge_hosts[i].first() {
            // Reused host centerline is authoritative.
            let dir = if h.same_dir {
                (h.ux, h.uy)
            } else {
                (-h.ux, -h.uy)
            };
            support_lines.push(SupportLine {
                origin: h.start,
                dx: dir.0,
                dy: dir.1,
            });
            effective_thickness.push(h.thickness_mm);
            if (h.thickness_mm - fragment.walls[i].thickness_mm).abs() > 0.5 {
                warnings.push(format!(
                    "edge {i}: adopted existing partition wall {} thickness ({:.0} mm instead of {:.0} mm)",
                    h.wall_id, h.thickness_mm, fragment.walls[i].thickness_mm
                ));
            }
        } else if let Some(h) = continuation_host[i].as_ref() {
            // Continue collinear perimeter wall cleanly into the existing corner join.
            let dir = if h.same_dir {
                (h.ux, h.uy)
            } else {
                (-h.ux, -h.uy)
            };
            support_lines.push(SupportLine {
                origin: h.start,
                dx: dir.0,
                dy: dir.1,
            });
            effective_thickness.push(h.thickness_mm);
            if (h.thickness_mm - fragment.walls[i].thickness_mm).abs() > 0.5 {
                warnings.push(format!(
                    "edge {i}: adopted collinear continuation wall {} thickness ({:.0} mm instead of {:.0} mm)",
                    h.wall_id, h.thickness_mm, fragment.walls[i].thickness_mm
                ));
            }
        } else {
            let th = fragment.walls[i].thickness_mm;
            let half = th * 0.5;
            support_lines.push(SupportLine {
                origin: Point::new(p0.x + out_x * half, p0.y + out_y * half),
                dx: tx,
                dy: ty,
            });
            effective_thickness.push(th);
        }
    }

    let mut center_verts: Vec<Point> = Vec::with_capacity(n);
    for i in 0..n {
        let prev = (i + n - 1) % n;
        let l1 = &support_lines[prev];
        let l2 = &support_lines[i];
        let cross = l1.dx * l2.dy - l1.dy * l2.dx;
        let pt = if cross.abs() < 1e-7 {
            // Parallel consecutive edges: verify they lie on the same centerline (no thickness step).
            let perp = ((l2.origin.x - l1.origin.x) * (-l1.dy)
                + (l2.origin.y - l1.origin.y) * l1.dx)
                .abs();
            if perp > 0.5 {
                return Err(RoomPlacementError::CollinearThicknessStep(format!(
                    "collinear edges {prev} and {i} have mismatched wall centerlines ({perp:.1} mm step)"
                )));
            }
            project_onto_line(clear_ring[i], l1)
        } else {
            let rx = l2.origin.x - l1.origin.x;
            let ry = l2.origin.y - l1.origin.y;
            let t = (rx * l2.dy - ry * l2.dx) / cross;
            let cand = Point::new(l1.origin.x + t * l1.dx, l1.origin.y + t * l1.dy);
            let max_miter = MAX_MITER_RATIO * effective_thickness[prev].max(effective_thickness[i]);
            if !cand.x.is_finite()
                || !cand.y.is_finite()
                || cand.distance_to(clear_ring[i]) > max_miter
            {
                return Err(RoomPlacementError::GeometryConstruction(format!(
                    "unbounded miter at corner {i} (exceeds {:.0} mm)",
                    max_miter
                )));
            }
            cand
        };
        if !pt.is_within_bounds() {
            return Err(RoomPlacementError::InvalidPose(format!(
                "wall centerline corner {i} exceeds coordinate bound"
            )));
        }
        center_verts.push(pt);
    }

    // Verify no centerline edge collapsed or reversed relative to its clear edge direction.
    for i in 0..n {
        let c0 = center_verts[i];
        let c1 = center_verts[(i + 1) % n];
        let p0 = clear_ring[i];
        let p1 = clear_ring[(i + 1) % n];
        let (tx, ty, _) = unit_vec(p0, p1).unwrap();
        let proj = (c1.x - c0.x) * tx + (c1.y - c0.y) * ty;
        if proj < 1.0 {
            return Err(RoomPlacementError::GeometryConstruction(format!(
                "edge {i} collapsed or reversed after wall-thickness offsetting ({proj:.2} mm)"
            )));
        }
    }

    // 4. Partition each centerline edge into reused host intervals vs uncovered new wall runs,
    //    and collect exact cut points strictly inside existing host walls.
    let mut host_cuts: BTreeMap<Uuid, Vec<Point>> = BTreeMap::new();
    let mut planned_walls: Vec<PlannedWall> = Vec::new();
    let mut edge_resolutions: Vec<EdgeResolution> = Vec::with_capacity(n);
    let mut reused_host_set: HashSet<Uuid> = HashSet::new();

    for i in 0..n {
        let mut c0 = center_verts[i];
        let mut c1 = center_verts[(i + 1) % n];
        let th = effective_thickness[i];
        let (height, used_ceiling) = resolve_new_wall_height(
            fragment.walls[i].height_mm,
            fragment.ceiling_height_mm,
            level.default_wall_height_mm,
        );

        if edge_hosts[i].is_empty() {
            if used_ceiling {
                ceiling_applied = true;
            }
            let wall_id = Uuid::now_v7();
            planned_walls.push(PlannedWall {
                id: wall_id,
                fragment_wall_index: i,
                start_mm: c0.into(),
                end_mm: c1.into(),
                thickness_mm: th,
                height_mm: height,
            });
            edge_resolutions.push(EdgeResolution {
                fragment_wall_index: i,
                requested_thickness_mm: fragment.walls[i].thickness_mm,
                effective_thickness_mm: th,
                reused_host_wall_ids: Vec::new(),
                new_wall_segments: 1,
            });
            continue;
        }

        // Snap endpoints c0, c1 onto any host wall's exact endpoint if within ENDPOINT_SNAP_TOL_MM,
        // or project onto the host's exact axis if strictly interior (collecting the split cut).
        let Some((ex, ey, elen)) = unit_vec(c0, c1) else {
            return Err(RoomPlacementError::GeometryConstruction(format!(
                "zero-length centerline on edge {i}"
            )));
        };

        // Determine whether vertex `k` is a redundant collinear vertex sitting strictly inside
        // a continuous shared run along `host_id` (no branch or non-collinear corner meets it).
        let is_redundant_collinear_on = |k: usize, host_id: Uuid| -> bool {
            let prev = (k + n - 1) % n;
            let l_prev = &support_lines[prev];
            let l_curr = &support_lines[k];
            let cross = l_prev.dx * l_curr.dy - l_prev.dy * l_curr.dx;
            let dot = l_prev.dx * l_curr.dx + l_prev.dy * l_curr.dy;
            if cross.abs() > 1e-6 || dot <= 0.0 {
                return false;
            }
            edge_hosts[prev].iter().any(|h| h.wall_id == host_id)
                && edge_hosts[k].iter().any(|h| h.wall_id == host_id)
        };

        let mut covered_intervals: Vec<(f64, f64)> = Vec::new();
        let mut edge_reused_ids: Vec<Uuid> = Vec::new();

        for h in &edge_hosts[i] {
            let mut snap_or_cut = |pt: &mut Point, vert_idx: usize| {
                if pt.distance_to(h.start) <= ENDPOINT_SNAP_TOL_MM {
                    *pt = h.start;
                    return;
                }
                if pt.distance_to(h.end) <= ENDPOINT_SNAP_TOL_MM {
                    *pt = h.end;
                    return;
                }
                let t = param_along(h.start, h.end, *pt);
                let d_start = t * h.w_len;
                let d_end = (1.0 - t) * h.w_len;
                if d_start > ENDPOINT_SNAP_TOL_MM && d_end > ENDPOINT_SNAP_TOL_MM {
                    let on_axis = Point::new(
                        h.start.x + t * (h.end.x - h.start.x),
                        h.start.y + t * (h.end.y - h.start.y),
                    );
                    *pt = on_axis;
                    if !is_redundant_collinear_on(vert_idx, h.wall_id) {
                        host_cuts.entry(h.wall_id).or_default().push(on_axis);
                    }
                }
            };
            snap_or_cut(&mut c0, i);
            snap_or_cut(&mut c1, (i + 1) % n);

            // Project host endpoints onto edge centerline c0 -> c1.
            let p_hs = (h.start.x - c0.x) * ex + (h.start.y - c0.y) * ey;
            let p_he = (h.end.x - c0.x) * ex + (h.end.y - c0.y) * ey;
            let a = p_hs.min(p_he).max(0.0);
            let b = p_hs.max(p_he).min(elen);
            if b - a > MIN_HOST_OVERLAP_MM {
                covered_intervals.push((a, b));
                edge_reused_ids.push(h.wall_id);
                reused_host_set.insert(h.wall_id);
            }
        }

        // Keep center_verts synchronized with exact snapped endpoints so adjacent edges meet at the
        // exact same IEEE-754 point (guaranteeing matching topology cells at T-junctions!).
        center_verts[i] = c0;
        center_verts[(i + 1) % n] = c1;

        // Also update any already-planned full (non-host) adjacent wall sharing vertex i or (i + 1) % n.
        // Never overwrite partial uncovered tails on edges that share a host wall!
        for pw in &mut planned_walls {
            if !edge_hosts[pw.fragment_wall_index].is_empty() {
                continue;
            }
            if (pw.fragment_wall_index + 1) % n == i {
                pw.end_mm = c0.into();
            }
            if pw.fragment_wall_index == (i + 1) % n {
                pw.start_mm = c1.into();
            }
        }

        // Compute uncovered sub-intervals along [0, elen] in edge direction.
        let elen_final = c0.distance_to(c1);
        let (ex_f, ey_f, _) = unit_vec(c0, c1).unwrap();
        covered_intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged_cov: Vec<(f64, f64)> = Vec::new();
        for (a, b) in covered_intervals {
            let a = a.clamp(0.0, elen_final);
            let b = b.clamp(0.0, elen_final);
            if let Some(last) = merged_cov.last_mut() {
                if a <= last.1 + ENDPOINT_SNAP_TOL_MM {
                    last.1 = last.1.max(b);
                    continue;
                }
            }
            merged_cov.push((a, b));
        }

        let mut uncovered: Vec<(f64, f64)> = Vec::new();
        let mut cursor = 0.0;
        for (a, b) in &merged_cov {
            if *a - cursor > ENDPOINT_SNAP_TOL_MM {
                uncovered.push((cursor, *a));
            }
            cursor = cursor.max(*b);
        }
        if elen_final - cursor > ENDPOINT_SNAP_TOL_MM {
            uncovered.push((cursor, elen_final));
        }

        let mut created_segs = 0;
        for (ua, ub) in uncovered {
            let mut sa = Point::new(c0.x + ex_f * ua, c0.y + ey_f * ua);
            let mut sb = Point::new(c0.x + ex_f * ub, c0.y + ey_f * ub);
            // Snap exact endpoints to existing host endpoints where the tail meets a host.
            for h in &edge_hosts[i] {
                if sa.distance_to(h.start) <= ENDPOINT_SNAP_TOL_MM {
                    sa = h.start;
                } else if sa.distance_to(h.end) <= ENDPOINT_SNAP_TOL_MM {
                    sa = h.end;
                }
                if sb.distance_to(h.start) <= ENDPOINT_SNAP_TOL_MM {
                    sb = h.start;
                } else if sb.distance_to(h.end) <= ENDPOINT_SNAP_TOL_MM {
                    sb = h.end;
                }
            }
            if sa.distance_to(sb) <= ENDPOINT_SNAP_TOL_MM {
                continue;
            }
            if used_ceiling {
                ceiling_applied = true;
            }
            planned_walls.push(PlannedWall {
                id: Uuid::now_v7(),
                fragment_wall_index: i,
                start_mm: sa.into(),
                end_mm: sb.into(),
                thickness_mm: th,
                height_mm: height,
            });
            created_segs += 1;
        }
        if created_segs > 0 && (th - fragment.walls[i].thickness_mm).abs() > 0.5 {
            warnings.push(format!(
                "edge {i}: extended uncovered tail at {:.0} mm thickness to stay flush with shared partition",
                th
            ));
        }

        edge_resolutions.push(EdgeResolution {
            fragment_wall_index: i,
            requested_thickness_mm: fragment.walls[i].thickness_mm,
            effective_thickness_mm: th,
            reused_host_wall_ids: edge_reused_ids,
            new_wall_segments: created_segs,
        });
    }

    // Re-sync any planned wall endpoints that touch a corner adjusted by a later reused edge.
    for pw in &mut planned_walls {
        let idx = pw.fragment_wall_index;
        if edge_hosts[idx].is_empty() {
            pw.start_mm = center_verts[idx].into();
            pw.end_mm = center_verts[(idx + 1) % n].into();
        }
    }

    // Gather incidental contact cuts (T-endpoints and proper crossings) from every planned new
    // wall onto original existing walls BEFORE splitting so every original host wall is split
    // at most once and every existing opening is remapped directly to its final child (no
    // chained `u` remaps across two split passes).
    for pw in &planned_walls {
        let pa: Point = pw.start_mm.into();
        let pb: Point = pw.end_mm.into();
        for &ew in &existing_walls {
            let Some((_, _, w_len)) = unit_vec(ew.start(), ew.end()) else {
                continue;
            };
            let mut maybe_record_cut = |pt: Point| {
                let t = param_along(ew.start(), ew.end(), pt);
                let d_start = t * w_len;
                let d_end = (1.0 - t) * w_len;
                if d_start <= ENDPOINT_SNAP_TOL_MM || d_end <= ENDPOINT_SNAP_TOL_MM {
                    return;
                }
                let on_axis = Point::new(
                    ew.start().x + t * (ew.end().x - ew.start().x),
                    ew.start().y + t * (ew.end().y - ew.start().y),
                );
                if pt.distance_to(on_axis) <= ENDPOINT_SNAP_TOL_MM {
                    host_cuts.entry(ew.id).or_default().push(on_axis);
                }
            };
            maybe_record_cut(pa);
            maybe_record_cut(pb);
            if let Some(cross_pt) = proper_segment_intersection(pa, pb, ew.start(), ew.end()) {
                maybe_record_cut(cross_pt);
            }
        }
    }

    // 5. Build scratch document and execute ONE whole-gesture split + create + resolve_contacts!
    let mut projected = doc.clone();
    let mut edit = WallEdit::default();
    let mut split_host_wall_ids: Vec<Uuid> = Vec::new();
    let mut affected_wall_ids: Vec<Uuid> = Vec::new();
    let mut ancestry: HashMap<Uuid, WallAncestry> = HashMap::new();
    for &ew in &existing_walls {
        ancestry.insert(ew.id, WallAncestry::Original(ew.id));
    }

    // 5a. Deduplicate cuts per host by topology cell and split each matched/contacted host once.
    for (host_id, raw_pts) in &host_cuts {
        let mut seen_cells: HashSet<(i64, i64)> = HashSet::new();
        let mut deduped: Vec<Point> = Vec::new();
        for &p in raw_pts {
            if seen_cells.insert(topology_cell(p)) {
                deduped.push(p);
            }
        }
        if deduped.is_empty() {
            continue;
        }
        let split_ops = split_operations(&projected, *host_id, &deduped)?;
        if !split_ops.is_empty() {
            split_host_wall_ids.push(*host_id);
            edit.splits += deduped.len();
            affected_wall_ids.push(*host_id);
            for op in &split_ops {
                apply_preview(&mut projected, op);
                if let OperationKind::CreateEntity {
                    entity: Entity::Wall(child),
                } = &op.kind
                {
                    affected_wall_ids.push(child.id);
                    ancestry.insert(child.id, WallAncestry::Original(*host_id));
                }
            }
            edit.operations.extend(split_ops);
        }
    }

    // 5b. Create all uncovered new walls on scratch state.
    let mut new_wall_id_set: HashSet<Uuid> = HashSet::new();
    for pw in &planned_walls {
        let mut wall = Wall::new(
            level_id,
            pw.start_mm.into(),
            pw.end_mm.into(),
            pw.thickness_mm,
            pw.height_mm,
        );
        wall.id = pw.id;
        // Newly created fragment walls run CCW, so `Side::Left` is the interior face.
        if let Some(color) = fragment.walls[pw.fragment_wall_index].interior_color {
            wall.unknown
                .insert("colorLeft".into(), serde_json::json!(color.hex()));
        }
        // Persist effective per-edge calibration provenance so subsequent room placements
        // adjacent to this wall accurately report host_calibration.
        if let Some(calibrated) = fragment.walls[pw.fragment_wall_index]
            .calibrated
            .or(fragment.calibrated)
        {
            wall.unknown
                .insert("calibrated".into(), serde_json::json!(calibrated));
        }
        new_wall_id_set.insert(wall.id);
        ancestry.insert(wall.id, WallAncestry::Incoming(pw.fragment_wall_index));
        affected_wall_ids.push(wall.id);
        let op = Operation::create(Entity::Wall(wall));
        apply_preview(&mut projected, &op);
        edit.operations.push(op);
    }

    // Snapshot wall geometry + ancestry before contact resolution so any split children minted
    // inside `resolve_contacts` inherit their exact parent ancestry.
    let pre_resolve_walls: Vec<(Uuid, Point, Point, WallAncestry)> = projected
        .walls_on_level(level_id)
        .filter_map(|w| {
            ancestry
                .get(&w.id)
                .map(|&anc| (w.id, w.start(), w.end(), anc))
        })
        .collect();

    // 5c. Resolve all remaining contacts, incidental splits, and joins across the whole gesture.
    if !affected_wall_ids.is_empty() {
        resolve_contacts(doc, level_id, &mut projected, &mut edit, &affected_wall_ids)?;
    }

    // Populate ancestry for any child wall created by `resolve_contacts`.
    for w in projected.walls_on_level(level_id) {
        if ancestry.contains_key(&w.id) {
            continue;
        }
        if let Some((_, _, _, parent_anc)) = pre_resolve_walls
            .iter()
            .filter_map(|entry| {
                let (ux, uy, w_len) = unit_vec(entry.1, entry.2)?;
                let (wx, wy, _) = unit_vec(w.start(), w.end())?;
                if (ux * wx + uy * wy).abs() < cos_tol {
                    return None;
                }
                let perp_s =
                    ((w.start().x - entry.1.x) * (-uy) + (w.start().y - entry.1.y) * ux).abs();
                let perp_e = ((w.end().x - entry.1.x) * (-uy) + (w.end().y - entry.1.y) * ux).abs();
                let t_s = param_along(entry.1, entry.2, w.start()) * w_len;
                let t_e = param_along(entry.1, entry.2, w.end()) * w_len;
                if perp_s <= ENDPOINT_SNAP_TOL_MM
                    && perp_e <= ENDPOINT_SNAP_TOL_MM
                    && t_s.min(t_e) >= -ENDPOINT_SNAP_TOL_MM
                    && t_s.max(t_e) <= w_len + ENDPOINT_SNAP_TOL_MM
                {
                    Some((perp_s + perp_e, entry))
                } else {
                    None
                }
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, entry)| entry)
        {
            ancestry.insert(w.id, *parent_anc);
            match *parent_anc {
                WallAncestry::Incoming(_) => {
                    new_wall_id_set.insert(w.id);
                }
                WallAncestry::Original(orig_id) => {
                    split_host_wall_ids.push(orig_id);
                }
            }
        }
    }

    // 5d. Guard against newly introduced unintended solid-band overlaps (ancestry-aware
    //     `wall-area-overlap` plus SAT + shallow-angle joined overlap check on all final walls).
    check_new_wall_band_overlaps(doc, &projected, level_id, &ancestry)?;

    // 6. Reconcile fragment openings against the post-split, post-join projected walls.
    let mut opening_resolutions: Vec<OpeningResolution> =
        Vec::with_capacity(fragment.openings.len());
    let mut matched_existing_openings: HashSet<Uuid> = HashSet::new();

    for (op_idx, fop) in fragment.openings.iter().enumerate() {
        let edge_idx = fop.wall_index;
        let p0 = clear_ring[edge_idx];
        let p1 = clear_ring[(edge_idx + 1) % n];
        let (tx, ty, _) = unit_vec(p0, p1).unwrap();
        let clear_center_along = fop.near_jamb_mm + fop.width_mm * 0.5;
        let p_clear_center = Point::new(
            p0.x + tx * clear_center_along,
            p0.y + ty * clear_center_along,
        );

        let host_wall = find_final_host_wall_for_opening(
            &projected,
            level_id,
            &support_lines[edge_idx],
            p_clear_center,
            fop.width_mm,
            cos_tol,
        )
        .ok_or_else(|| {
            RoomPlacementError::OpeningConflict(format!(
                "opening {op_idx} on edge {edge_idx} does not fit strictly inside any single final wall segment"
            ))
        })?;

        let host_wall_id = host_wall.id;
        let host_wall_height = host_wall.height_mm;
        let host_wall_thickness = host_wall.thickness_mm;
        let (h_ux, h_uy, h_len) = unit_vec(host_wall.start(), host_wall.end()).unwrap();
        let same_dir = (tx * h_ux + ty * h_uy) >= 0.0;
        let proj_center = project_onto_line(
            p_clear_center,
            &SupportLine {
                origin: host_wall.start(),
                dx: h_ux,
                dy: h_uy,
            },
        );
        let u_new = param_along(host_wall.start(), host_wall.end(), proj_center);
        let center_mm = u_new * h_len;
        let new_lo = center_mm - fop.width_mm * 0.5;
        let new_hi = center_mm + fop.width_mm * 0.5;
        let new_v_lo = fop.sill_mm;
        let new_v_hi = fop.sill_mm + fop.height_mm;

        let is_existing_host = !new_wall_id_set.contains(&host_wall_id);
        let incoming_side = if same_dir { Side::Left } else { Side::Right };
        let host_openings: Vec<&Opening> = {
            let mut os: Vec<&Opening> = projected.openings_on_wall(host_wall_id);
            os.sort_by_key(|o| o.id);
            os
        };

        // Helper checking whether an existing opening on `host_wall` represents the same physical
        // cut as `fop`: matching kind, compatible cut depth & side, strictly positive 2D overlap,
        // and bounded horizontal/vertical jamb residuals & IoU.
        let check_same_physical_opening = |existing: &Opening| -> PlacementResult<(f64, f64)> {
            if existing.kind != fop.kind {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} ({:?}) conflicts with existing {:?} {} on wall {host_wall_id}",
                    fop.kind, existing.kind, existing.id
                )));
            }
            // A partial-depth recess on the opposite face of a shared partition is not the same
            // physical cut as an incoming aperture from this room.
            if existing.depth_mm < host_wall_thickness - 0.5 && existing.side != incoming_side {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} on {:?} face conflicts with partial-depth opening {} ({:.0}/{:.0} mm) on {:?} face of wall {host_wall_id}",
                    incoming_side, existing.id, existing.depth_mm, host_wall_thickness, existing.side
                )));
            }
            let ex_c = existing.u * h_len;
            let ex_lo = ex_c - existing.width_mm * 0.5;
            let ex_hi = ex_c + existing.width_mm * 0.5;
            let ex_v_lo = existing.sill_mm;
            let ex_v_hi = existing.sill_mm + existing.height_mm;

            let h_ov = new_hi.min(ex_hi) - new_lo.max(ex_lo);
            let v_ov = new_v_hi.min(ex_v_hi) - new_v_lo.max(ex_v_lo);
            if h_ov <= 0.0 || v_ov <= 0.0 {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} does not share a physical 2D aperture with existing opening {} on wall {host_wall_id}",
                    existing.id
                )));
            }

            let h_union = new_hi.max(ex_hi) - new_lo.min(ex_lo);
            let v_union = new_v_hi.max(ex_v_hi) - new_v_lo.min(ex_v_lo);
            let h_iou = if h_union > 0.0 { h_ov / h_union } else { 0.0 };
            let v_iou = if v_union > 0.0 { v_ov / v_union } else { 0.0 };

            let (start_res, end_res) = if same_dir {
                (ex_lo - new_lo, ex_hi - new_hi)
            } else {
                (new_hi - ex_hi, new_lo - ex_lo)
            };
            let max_w = fop.width_mm.max(existing.width_mm);
            let jamb_tol = MAX_OPENING_JAMB_RESIDUAL_MM.min(0.25 * max_w);
            let sill_diff = (new_v_lo - ex_v_lo).abs();
            let head_diff = (new_v_hi - ex_v_hi).abs();

            if start_res.abs() > jamb_tol
                || end_res.abs() > jamb_tol
                || h_iou < MIN_OPENING_HORIZ_IOU
                || sill_diff > MAX_OPENING_VERT_RESIDUAL_MM
                || head_diff > MAX_OPENING_VERT_RESIDUAL_MM
                || v_iou < MIN_OPENING_VERT_IOU
            {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} does not match existing opening {} on wall {host_wall_id} \
                     (jamb residuals {start_res:+.1}/{end_res:+.1} mm, hIoU {h_iou:.2}, \
                      sill/head diff {sill_diff:.1}/{head_diff:.1} mm, vIoU {v_iou:.2})",
                    existing.id
                )));
            }
            Ok((start_res, end_res))
        };

        // Explicit `AttachOpening`: resolve by original opening ID on its final split child and
        // require retention as the same physical aperture (never fall through to creating a second
        // opening on the shared partition).
        if let Some((exp_idx, target_opening_id)) = explicit_opening_pair {
            if exp_idx == op_idx {
                let target = projected
                    .openings
                    .iter()
                    .find(|o| o.id == target_opening_id)
                    .ok_or_else(|| {
                        RoomPlacementError::OpeningConflict(format!(
                            "explicit target opening {target_opening_id} was lost during host splitting"
                        ))
                    })?;
                if target.host_wall_id != host_wall_id {
                    return Err(RoomPlacementError::OpeningConflict(format!(
                        "explicit target opening {target_opening_id} sits on wall {}, not final host {host_wall_id}",
                        target.host_wall_id
                    )));
                }
                let (start_res, end_res) = check_same_physical_opening(target)?;
                // Ensure no *other* existing opening on this final host overlaps `fop`.
                for &ex in &host_openings {
                    if ex.id == target.id {
                        continue;
                    }
                    let ex_c = ex.u * h_len;
                    let ex_lo = ex_c - ex.width_mm * 0.5;
                    let ex_hi = ex_c + ex.width_mm * 0.5;
                    if new_lo.max(ex_lo) < new_hi.min(ex_hi)
                        && new_v_lo.max(ex.sill_mm) < new_v_hi.min(ex.sill_mm + ex.height_mm)
                    {
                        return Err(RoomPlacementError::OpeningConflict(format!(
                            "explicitly attached opening {op_idx} also overlaps existing opening {} on wall {host_wall_id}",
                            ex.id
                        )));
                    }
                }
                if !matched_existing_openings.insert(target.id) {
                    return Err(RoomPlacementError::OpeningConflict(format!(
                        "multiple fragment openings match the same existing opening {}",
                        target.id
                    )));
                }
                let target_id = target.id;
                let target_width = target.width_mm;
                let existing_sill = target.window_sill.clone();
                reconcile_matched_window_sill(
                    op_idx,
                    target_id,
                    existing_sill.as_ref(),
                    fop.window_sill.as_ref(),
                    same_dir,
                    &mut projected,
                    &mut edit,
                    &mut warnings,
                )?;
                opening_resolutions.push(OpeningResolution::MatchedExisting {
                    fragment_opening_index: op_idx,
                    existing_opening_id: target_id,
                    host_wall_id,
                    start_jamb_residual_mm: start_res,
                    end_jamb_residual_mm: end_res,
                    width_diff_mm: fop.width_mm - target_width,
                });
                continue;
            }
        }

        // Check vertical and horizontal overlap against existing openings on this final host
        // using the exact R4.1.4 positive-length intersection rule.
        let mut overlapping: Vec<&Opening> = Vec::new();
        for &ex in &host_openings {
            let ex_c = ex.u * h_len;
            let ex_lo = ex_c - ex.width_mm * 0.5;
            let ex_hi = ex_c + ex.width_mm * 0.5;
            let h_ov = new_lo.max(ex_lo) < new_hi.min(ex_hi);
            let v_ov = new_v_lo.max(ex.sill_mm) < new_v_hi.min(ex.sill_mm + ex.height_mm);
            if h_ov && v_ov {
                overlapping.push(ex);
            }
        }

        if !overlapping.is_empty() {
            if !is_existing_host {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} overlaps another opening on newly created wall {host_wall_id}"
                )));
            }
            if overlapping.len() > 1 {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} ambiguously overlaps {} existing openings on wall {host_wall_id}",
                    overlapping.len()
                )));
            }
            let existing = overlapping[0];
            let (start_res, end_res) = check_same_physical_opening(existing)?;
            if !matched_existing_openings.insert(existing.id) {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "multiple fragment openings match the same existing opening {}",
                    existing.id
                )));
            }
            let existing_id = existing.id;
            let existing_width = existing.width_mm;
            let existing_sill = existing.window_sill.clone();
            reconcile_matched_window_sill(
                op_idx,
                existing_id,
                existing_sill.as_ref(),
                fop.window_sill.as_ref(),
                same_dir,
                &mut projected,
                &mut edit,
                &mut warnings,
            )?;
            opening_resolutions.push(OpeningResolution::MatchedExisting {
                fragment_opening_index: op_idx,
                existing_opening_id: existing_id,
                host_wall_id,
                start_jamb_residual_mm: start_res,
                end_jamb_residual_mm: end_res,
                width_diff_mm: fop.width_mm - existing_width,
            });
            continue;
        }

        // No existing opening matched -> create a new opening hosted on `host_wall`, checking
        // the exact document admission rules (R4.1.2 strict fit, R4.1.3 inclusive top).
        if new_v_hi > host_wall_height {
            return Err(RoomPlacementError::OpeningConflict(format!(
                "opening {op_idx} top ({new_v_hi:.3} mm) exceeds host wall {host_wall_id} height ({host_wall_height:.3} mm)"
            )));
        }

        let default_hinge = fop.hinge.unwrap_or(Hinge::NearStart);
        let default_opens_toward = fop.opens_toward.unwrap_or(Side::Left);
        let (side, hinge, opens_toward) = if same_dir {
            (Side::Left, default_hinge, default_opens_toward)
        } else {
            (
                Side::Right,
                flip_hinge(default_hinge),
                flip_side(default_opens_toward),
            )
        };
        let swing_deg = fop.swing_deg.unwrap_or(match fop.kind {
            OpeningKind::Door => match fop.mechanism {
                Some(OpeningMechanism::DoorSliding | OpeningMechanism::DoorGarage) => 0.0,
                _ => 90.0,
            },
            OpeningKind::Window => 0.0,
        });
        let opening_id = Uuid::now_v7();
        let opening = Opening {
            id: opening_id,
            kind: fop.kind,
            mechanism: fop.mechanism,
            host_wall_id,
            u: u_new,
            width_mm: fop.width_mm,
            height_mm: fop.height_mm,
            sill_mm: fop.sill_mm,
            depth_mm: host_wall_thickness,
            side,
            hinge,
            opens_toward,
            swing_deg,
            style_refs: Vec::new(),
            window_sill: fop.window_sill.as_ref().map(|s| {
                if same_dir {
                    s.clone()
                } else {
                    s.reversed()
                }
            }),
            unknown: Default::default(),
        };
        let Some((span_s, span_e)) = opening.span(h_len) else {
            return Err(RoomPlacementError::OpeningConflict(format!(
                "opening {op_idx} has invalid span on host wall {host_wall_id}"
            )));
        };
        if span_s <= 0.0 || span_e >= 1.0 {
            return Err(RoomPlacementError::OpeningConflict(format!(
                "opening {op_idx} span [{:.1}, {:.1}] mm does not fit strictly inside host wall {host_wall_id} ({h_len:.1} mm)",
                span_s * h_len,
                span_e * h_len
            )));
        }
        let op = Operation::create(Entity::Opening(opening));
        apply_preview(&mut projected, &op);
        edit.operations.push(op);

        opening_resolutions.push(OpeningResolution::Created {
            fragment_opening_index: op_idx,
            opening_id,
            host_wall_id,
            u: u_new,
            reversed_from_fragment: !same_dir,
        });
    }

    // 7. Prove room enclosure against the intended footprint and verify every pre-existing room
    //    retains its canonical clear boundary, holes, and effective UUID.
    let clear_poly = Polygon::new(clear_ring.clone());
    let probe = rooms::interior_point(&clear_poly).ok_or(RoomPlacementError::NoEnclosedRoom)?;

    // 7a. Check if the intended footprint is already enclosed or contains/overlaps an existing
    //     enclosed room before placement.
    if let Some(existing_face_idx) = find_containing_face(&before_rooms.faces, probe) {
        let area_m2 = before_rooms.faces[existing_face_idx].area_mm2() / 1_000_000.0;
        return Err(RoomPlacementError::SpaceAlreadyEnclosed {
            area_m2,
            existing_record_id: before_rooms.effective_record(existing_face_idx),
        });
    }
    for (before_idx, before_face) in before_rooms.faces.iter().enumerate() {
        let overlaps_footprint = rooms::interior_point(before_face)
            .is_some_and(|bp| classify_point(bp, &clear_poly.outer) == Containment::Inside)
            || clear_ring.iter().enumerate().any(|(i, &p)| {
                let next = clear_ring[(i + 1) % n];
                let mid = Point::new(0.5 * (p.x + next.x), 0.5 * (p.y + next.y));
                find_containing_face(std::slice::from_ref(before_face), p).is_some()
                    || find_containing_face(std::slice::from_ref(before_face), mid).is_some()
            });
        if overlaps_footprint {
            let area_m2 = before_face.area_mm2() / 1_000_000.0;
            return Err(RoomPlacementError::SpaceAlreadyEnclosed {
                area_m2,
                existing_record_id: before_rooms.effective_record(before_idx),
            });
        }
    }

    // Also refuse if any pre-existing non-boundary wall penetrates the strict interior of the
    // incoming clear footprint (e.g. a partition bisecting the incoming room).
    for &ew in &existing_walls {
        if reused_host_set.contains(&ew.id) {
            continue;
        }
        let clearance_margin = ew.thickness_mm * 0.5 + FACE_MATCH_TOL_MM;
        for frac in [0.25, 0.5, 0.75] {
            let sample = Point::new(
                ew.start().x + frac * (ew.end().x - ew.start().x),
                ew.start().y + frac * (ew.end().y - ew.start().y),
            );
            if classify_point(sample, &clear_poly.outer) == Containment::Inside
                && point_to_ring_distance(sample, &clear_poly.outer) > clearance_margin
            {
                return Err(RoomPlacementError::FootprintMismatch(format!(
                    "pre-existing wall {} penetrates the interior of the incoming room footprint",
                    ew.id
                )));
            }
        }
    }

    let after_rooms = rooms::project_level(&projected, level_id);

    // 7b. Protect every pre-existing face: canonical outer boundary, holes, area, and effective
    //     record ID must survive unchanged.
    for (before_idx, before_face) in before_rooms.faces.iter().enumerate() {
        let Some(before_pt) = rooms::interior_point(before_face) else {
            continue;
        };
        let Some(after_idx) = find_containing_face(&after_rooms.faces, before_pt) else {
            return Err(RoomPlacementError::ExistingRoomAltered(format!(
                "pre-existing room face #{before_idx} was destroyed or invaded by placement"
            )));
        };
        let after_face = &after_rooms.faces[after_idx];
        if !polygons_match_canonical(before_face, after_face, 1.5, 1.0) {
            return Err(RoomPlacementError::ExistingRoomAltered(format!(
                "pre-existing room face #{before_idx} clear boundary or holes changed \
                 (area delta {:.1} mm², holes {} -> {})",
                (after_face.area_mm2() - before_face.area_mm2()).abs(),
                before_face.holes.len(),
                after_face.holes.len()
            )));
        }
        if after_rooms.effective_record(after_idx) != before_rooms.effective_record(before_idx) {
            return Err(RoomPlacementError::ExistingRoomAltered(format!(
                "pre-existing room face #{before_idx} effective record changed"
            )));
        }
    }

    // 7c. Locate the newly enclosed face containing `probe` and prove it matches the transformed
    //     incoming fragment bidirectionally (with localized reflex-join allowance).
    let Some(new_face_idx) = find_containing_face(&after_rooms.faces, probe) else {
        return Err(RoomPlacementError::NoEnclosedRoom);
    };
    if let Some(existing_owner) = after_rooms.effective_record(new_face_idx) {
        return Err(RoomPlacementError::ExistingRoomAltered(format!(
            "target enclosed face is already owned by existing room record {existing_owner}"
        )));
    }

    let new_face = &after_rooms.faces[new_face_idx];
    verify_derived_face_matches_fragment(&center_verts, &effective_thickness, probe, new_face)?;

    // Rigid fragment-local -> placed world 2D transform shared by floor finish zones,
    // construction bodies, and placed items.
    let local_a0 = Point::from(fragment.vertices_mm[0]);
    let local_a1 = Point::from(fragment.vertices_mm[1]);
    let (lu_x, lu_y, _) = unit_vec(local_a0, local_a1).ok_or_else(|| {
        RoomPlacementError::GeometryConstruction("degenerate local edge 0".into())
    })?;
    let world_b0 = clear_ring[0];
    let world_b1 = clear_ring[1];
    let (wu_x, wu_y, _) = unit_vec(world_b0, world_b1).ok_or_else(|| {
        RoomPlacementError::GeometryConstruction("degenerate world edge 0".into())
    })?;
    let cos_r = lu_x * wu_x + lu_y * wu_y;
    let sin_r = lu_x * wu_y - lu_y * wu_x;
    let rot_deg_delta = {
        let norm = normalize_angle_deg(sin_r.atan2(cos_r).to_degrees());
        if norm < 1e-9 || (360.0 - norm) < 1e-9 {
            0.0
        } else {
            norm
        }
    };
    let map_local = |p: [f64; 2]| -> PlacementResult<[f64; 2]> {
        let rx = p[0] - local_a0.x;
        let ry = p[1] - local_a0.y;
        let wx = normalize_zero(world_b0.x + cos_r * rx - sin_r * ry);
        let wy = normalize_zero(world_b0.y + sin_r * rx + cos_r * ry);
        if !Point::new(wx, wy).is_within_bounds() {
            return Err(RoomPlacementError::InvalidPose(format!(
                "transformed fragment coordinate ({wx:.1}, {wy:.1}) exceeds document bounds"
            )));
        }
        Ok([wx, wy])
    };

    let seed = rooms::interior_point(new_face).ok_or(RoomPlacementError::NoEnclosedRoom)?;
    let mut record = RoomRecord::new(Uuid::now_v7(), level_id, seed);
    if let Some(name) = fragment
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        record.name = Some(name.to_owned());
    }
    if let Some(ref finish) = fragment.floor_finish {
        record.floor_style_ref = Some(finish.clone());
    }

    // 7d. Transform optional v3 floorFinishZones into world coordinates and store on RoomRecord.
    let mut placed_floor_finish_zone_ids: Vec<Uuid> =
        Vec::with_capacity(fragment.floor_finish_zones.len());
    if !fragment.floor_finish_zones.is_empty() {
        let mut world_zones = Vec::with_capacity(fragment.floor_finish_zones.len());
        for (z_idx, zone) in fragment.floor_finish_zones.iter().enumerate() {
            let world_verts: Vec<[f64; 2]> = zone
                .vertices_mm
                .iter()
                .map(|&v| map_local(v))
                .collect::<PlacementResult<_>>()?;
            let mut finish = zone.finish.clone();
            if rot_deg_delta != 0.0 {
                finish.rotation_deg = normalize_angle_deg(finish.rotation_deg + rot_deg_delta);
            }
            let placed_zone = FloorFinishZone::new(world_verts, finish)
                .canonicalized()
                .map_err(|e| {
                    RoomPlacementError::InvalidFragment(format!("floorFinishZone {z_idx}: {e}"))
                })?;
            placed_floor_finish_zone_ids.push(placed_zone.id);
            world_zones.push(placed_zone);
        }
        set_room_floor_finish_zones(&mut record, world_zones)
            .map_err(|e| RoomPlacementError::InvalidFragment(format!("floorFinishZones: {e}")))?;
    }

    let room_record_id = record.id;
    let room_ops = create_room_operations(&projected, record)?;
    for op in &room_ops {
        apply_preview(&mut projected, op);
    }
    edit.operations.extend(room_ops);

    // Final enclosure proof: re-project and assert the new RoomRecord is effectively associated!
    let final_rooms = rooms::project_level(&projected, level_id);
    let rec_proj = final_rooms
        .record(room_record_id)
        .ok_or(RoomPlacementError::NoEnclosedRoom)?;
    if rec_proj.status != RoomStatus::Associated {
        return Err(RoomPlacementError::NoEnclosedRoom);
    }
    let final_face_idx = rec_proj.face.ok_or(RoomPlacementError::NoEnclosedRoom)?;
    if final_rooms.effective_record(final_face_idx) != Some(room_record_id) {
        return Err(RoomPlacementError::NoEnclosedRoom);
    }
    let final_poly = &final_rooms.faces[final_face_idx];
    let enclosed_area_m2 = final_poly.area_mm2() / 1_000_000.0;
    let final_face = FinalRoomFace {
        outer_mm: final_poly.outer.iter().copied().map(Into::into).collect(),
        holes_mm: final_poly
            .holes
            .iter()
            .map(|h| h.iter().copied().map(Into::into).collect())
            .collect(),
        area_m2: enclosed_area_m2,
    };

    let mut reused_host_wall_ids: Vec<Uuid> = reused_host_set.iter().copied().collect();
    reused_host_wall_ids.sort();
    split_host_wall_ids.sort();
    split_host_wall_ids.dedup();
    let split_host_set: HashSet<Uuid> = split_host_wall_ids.iter().copied().collect();

    // Collect every final post-split/post-join wall segment created or reused/split by placement.
    let mut final_walls: Vec<FinalWallSegment> = projected
        .walls_on_level(level_id)
        .filter_map(|w| match ancestry.get(&w.id).copied() {
            Some(WallAncestry::Incoming(edge_idx)) => Some(FinalWallSegment {
                id: w.id,
                start_mm: w.start().into(),
                end_mm: w.end().into(),
                thickness_mm: w.thickness_mm,
                height_mm: w.height_mm,
                is_new: true,
                fragment_wall_index: Some(edge_idx),
                origin_wall_id: None,
            }),
            Some(WallAncestry::Original(orig_id))
                if reused_host_set.contains(&orig_id) || split_host_set.contains(&orig_id) =>
            {
                Some(FinalWallSegment {
                    id: w.id,
                    start_mm: w.start().into(),
                    end_mm: w.end().into(),
                    thickness_mm: w.thickness_mm,
                    height_mm: w.height_mm,
                    is_new: false,
                    fragment_wall_index: None,
                    origin_wall_id: Some(orig_id),
                })
            }
            _ => None,
        })
        .collect();
    final_walls.sort_by_key(|w| w.id);

    // 7e. Map optional v3 wallFinishRegions onto final owned wall segments (handling
    //     reused, reversed, and split host walls deterministically by wall ancestry).
    let mut placed_wall_finish_region_ids: Vec<Uuid> = Vec::new();
    for (reg_idx, region) in fragment.wall_finish_regions.iter().enumerate() {
        let edge_idx = region.wall_index;
        let p0 = clear_ring[edge_idx];
        let p1 = clear_ring[(edge_idx + 1) % n];
        let (tx, ty, edge_len) = unit_vec(p0, p1).ok_or_else(|| {
            RoomPlacementError::GeometryConstruction(format!("degenerate wall edge {edge_idx}"))
        })?;

        let mut mapped_segments: Vec<(Uuid, f64, f64, Side)> = Vec::new();
        {
            let mut owned: Vec<(f64, f64, &Wall)> = projected
                .walls_on_level(level_id)
                .filter_map(|w| {
                    let belongs = match ancestry.get(&w.id) {
                        Some(WallAncestry::Incoming(e)) => *e == edge_idx,
                        Some(WallAncestry::Original(orig_id)) => edge_resolutions[edge_idx]
                            .reused_host_wall_ids
                            .contains(orig_id),
                        None => false,
                    };
                    if !belongs {
                        return None;
                    }
                    let ts = param_along(p0, p1, w.start()) * edge_len;
                    let te = param_along(p0, p1, w.end()) * edge_len;
                    let (t_lo, t_hi) = if ts <= te { (ts, te) } else { (te, ts) };
                    if t_hi < -ENDPOINT_SNAP_TOL_MM || t_lo > edge_len + ENDPOINT_SNAP_TOL_MM {
                        return None;
                    }
                    Some((t_lo, t_hi, w))
                })
                .collect();
            owned.sort_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then_with(|| a.1.total_cmp(&b.1))
                    .then_with(|| a.2.id.cmp(&b.2.id))
            });

            for (t_lo, t_hi, w) in owned {
                let ov_lo = region.start_mm.max(t_lo);
                let ov_hi = region.end_mm.min(t_hi);
                if ov_hi - ov_lo <= 1e-4 {
                    continue;
                }
                let Some((h_ux, h_uy, h_len)) = unit_vec(w.start(), w.end()) else {
                    continue;
                };
                if region.top_mm > w.height_mm {
                    return Err(RoomPlacementError::InvalidFragment(format!(
                        "wallFinishRegion {reg_idx} topMm ({:.1}) exceeds host wall {} height ({:.1} mm)",
                        region.top_mm, w.id, w.height_mm
                    )));
                }
                let q_lo = Point::new(p0.x + tx * ov_lo, p0.y + ty * ov_lo);
                let q_hi = Point::new(p0.x + tx * ov_hi, p0.y + ty * ov_hi);
                let host_line = SupportLine {
                    origin: w.start(),
                    dx: h_ux,
                    dy: h_uy,
                };
                let s0 = (param_along(w.start(), w.end(), project_onto_line(q_lo, &host_line))
                    * h_len)
                    .clamp(0.0, h_len);
                let s1 = (param_along(w.start(), w.end(), project_onto_line(q_hi, &host_line))
                    * h_len)
                    .clamp(0.0, h_len);
                let seg_start = normalize_zero(s0.min(s1));
                let seg_end = normalize_zero(s0.max(s1));
                if seg_end - seg_start <= 1e-4 {
                    continue;
                }
                let same_dir = (tx * h_ux + ty * h_uy) >= 0.0;
                let mapped_side = if same_dir {
                    region.side
                } else {
                    flip_side(region.side)
                };
                mapped_segments.push((w.id, seg_start, seg_end, mapped_side));
            }
        }

        if mapped_segments.is_empty() {
            return Err(RoomPlacementError::GeometryConstruction(format!(
                "wallFinishRegion {reg_idx} on wallIndex {edge_idx} could not map to any owned wall segment"
            )));
        }

        for (wall_id, seg_start, seg_end, mapped_side) in mapped_segments {
            let placed_region = WallFinishRegion::new(
                mapped_side,
                seg_start,
                seg_end,
                region.bottom_mm,
                region.top_mm,
                region.finish.clone(),
            );
            let region_id = placed_region.id;
            let ops = crate::finishes::add_wall_finish_region(&projected, wall_id, placed_region)
                .map_err(|e| {
                RoomPlacementError::InvalidFragment(format!("wallFinishRegion {reg_idx}: {e}"))
            })?;
            for op in &ops {
                apply_preview(&mut projected, op);
            }
            edit.operations.extend(ops);
            placed_wall_finish_region_ids.push(region_id);
        }
    }

    // 7f. Transform and create optional v3 architectural constructionBodies (bulkheads,
    //     soffits, slabs, beams, columns, platforms).
    let mut placed_construction_body_ids: Vec<Uuid> =
        Vec::with_capacity(fragment.construction_bodies.len());
    for (body_idx, body) in fragment.construction_bodies.iter().enumerate() {
        let world_footprint = RectFootprint {
            start_mm: map_local(body.footprint.start_mm)?,
            end_mm: map_local(body.footprint.end_mm)?,
            width_mm: body.footprint.width_mm,
        };
        if !world_footprint.valid() {
            return Err(RoomPlacementError::InvalidPose(format!(
                "transformed constructionBody {body_idx} ({:?}) footprint is out of bounds",
                body.name
            )));
        }
        let (bottom_offsets_mm, thickness_mm) = if let Some(drop_mm) = body.drop_mm {
            let eff_ceiling = body
                .ceiling_height_mm
                .or(fragment.ceiling_height_mm)
                .unwrap_or(level.default_ceiling_height_mm);
            if !eff_ceiling.is_finite() || eff_ceiling <= 0.0 || eff_ceiling > DIMENSION_CAP_MM {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "constructionBody {body_idx} effective ceiling height ({eff_ceiling}) is invalid"
                )));
            }
            if drop_mm >= eff_ceiling {
                return Err(RoomPlacementError::InvalidFragment(format!(
                    "constructionBody {body_idx} dropMm ({drop_mm}) must be less than effective ceiling height ({eff_ceiling})"
                )));
            }
            let bottom = normalize_zero(eff_ceiling - drop_mm);
            ([bottom, bottom], normalize_zero(drop_mm))
        } else {
            let offs = body.bottom_offsets_mm.expect("validated explicit body");
            let thick = body.thickness_mm.expect("validated explicit body");
            (
                [normalize_zero(offs[0]), normalize_zero(offs[1])],
                normalize_zero(thick),
            )
        };
        for off in bottom_offsets_mm {
            let abs_bot = level.elevation_mm + off;
            let abs_top = abs_bot + thickness_mm;
            if !abs_bot.is_finite()
                || !abs_top.is_finite()
                || abs_bot.abs() > COORD_BOUND_MM
                || abs_top.abs() > COORD_BOUND_MM
            {
                return Err(RoomPlacementError::InvalidPose(format!(
                    "constructionBody {body_idx} ({:?}) elevation exceeds coordinate bounds on level {}",
                    body.name, level.name
                )));
            }
        }
        let mut unknown = serde_json::Map::new();
        if let Some(color) = body.color {
            unknown.insert("color".into(), serde_json::json!(color));
        }
        let body_id = Uuid::now_v7();
        let cb = ConstructionBody {
            id: body_id,
            level_id,
            name: body.name.clone(),
            role: body.role,
            footprint: world_footprint,
            bottom_offsets_mm,
            thickness_mm,
            unknown,
        };
        let op = Operation::create(Entity::ConstructionBody(cb));
        apply_preview(&mut projected, &op);
        edit.operations.push(op);
        placed_construction_body_ids.push(body_id);
    }

    // 8. Place optional v2/v3 items (furniture, rugs, lighting, wall-hosted fixtures,
    //    explicit parametric specs, and horizontal supportedBy hierarchies) inside the
    //    same atomic operation batch. Pre-allocate UUIDs 1:1 with original item order
    //    while emitting operations in topological parent-before-child order.
    let placed_item_ids: Vec<Uuid> = (0..fragment.items.len()).map(|_| Uuid::now_v7()).collect();
    let mut placed_item_id_map: BTreeMap<String, Uuid> = BTreeMap::new();
    for (idx, item) in fragment.items.iter().enumerate() {
        if let Some(ref local_id) = item.id {
            placed_item_id_map.insert(local_id.clone(), placed_item_ids[idx]);
        }
    }
    if !fragment.items.is_empty() {
        let topo_order = fragment
            .topological_item_order()
            .map_err(RoomPlacementError::InvalidFragment)?;

        for item_idx in topo_order {
            let item = &fragment.items[item_idx];
            let item_id = placed_item_ids[item_idx];
            let parametric_spec = if let Some(ref spec) = item.parametric {
                Some(spec.clone())
            } else if options.prefer_parametric {
                resolve_parametric_fragment_item(item)
            } else {
                None
            };
            let [w_mm, d_mm, h_mm] = parametric_spec
                .as_ref()
                .map_or(item.dimensions_mm, ParametricAsset::dimensions_mm);
            let mut unknown = if parametric_spec.is_some() {
                serde_json::Map::new()
            } else {
                serde_json::Map::from_iter([
                    ("editorFootprintMm".into(), serde_json::json!([w_mm, d_mm])),
                    ("editorHeightMm".into(), serde_json::json!(h_mm)),
                ])
            };
            if let Some(ref cat) = item.catalog_id {
                unknown.insert("catalogId".into(), serde_json::json!(cat));
            }
            if let Some(ref colors) = item.material_colors {
                if !colors.is_empty() {
                    unknown.insert("materialColors".into(), serde_json::json!(colors));
                }
            }
            if let Some(presentation) = item.presentation {
                unknown.insert(
                    "presentation".into(),
                    serde_json::json!(presentation.as_str()),
                );
            }
            let digest = item
                .digest
                .clone()
                .unwrap_or_else(|| FRAGMENT_PLACEHOLDER_DIGEST.to_owned());

            let (mut translation_mm, mut rotation_deg, attachment) = match item.placement {
                FragmentItemPlacement::Floor {
                    position_mm,
                    rotation_deg,
                    elevation_mm,
                } => {
                    if elevation_mm != 0.0 && item.supported_by.is_none() {
                        unknown.insert(
                            EDITOR_ELEVATION_FIELD.into(),
                            serde_json::json!(elevation_mm),
                        );
                    }
                    (
                        map_local(position_mm)?,
                        normalize_angle_deg(rotation_deg + rot_deg_delta),
                        Some(AssetAttachment::Floor),
                    )
                }
                FragmentItemPlacement::FloorSurface {
                    position_mm,
                    rotation_deg,
                    thickness_mm,
                } => (
                    map_local(position_mm)?,
                    normalize_angle_deg(rotation_deg + rot_deg_delta),
                    Some(AssetAttachment::FloorSurface { thickness_mm }),
                ),
                FragmentItemPlacement::Ceiling {
                    position_mm,
                    rotation_deg,
                    drop_mm,
                } => (
                    map_local(position_mm)?,
                    normalize_angle_deg(rotation_deg + rot_deg_delta),
                    Some(AssetAttachment::Ceiling {
                        drop_mm,
                        ceiling_height_mm: fragment.ceiling_height_mm,
                    }),
                ),
                FragmentItemPlacement::Wall {
                    wall_index,
                    along_wall_mm,
                    elevation_mm,
                    inset_mm,
                } => {
                    let p0 = clear_ring[wall_index];
                    let p1 = clear_ring[(wall_index + 1) % n];
                    let (tx, ty, _) = unit_vec(p0, p1).ok_or_else(|| {
                        RoomPlacementError::GeometryConstruction(format!(
                            "degenerate wall edge {wall_index}"
                        ))
                    })?;
                    let p_clear = Point::new(p0.x + tx * along_wall_mm, p0.y + ty * along_wall_mm);
                    let (host_wall, u) = resolve_wall_item_host_by_identity(
                        &projected,
                        level_id,
                        wall_index,
                        &edge_resolutions[wall_index].reused_host_wall_ids,
                        &ancestry,
                        p0,
                        p1,
                        along_wall_mm,
                        p_clear,
                    )
                    .ok_or_else(|| {
                        RoomPlacementError::GeometryConstruction(format!(
                            "item {item_idx} on wallIndex {wall_index} at {along_wall_mm:.1} mm could not map to an owned wall segment"
                        ))
                    })?;
                    if elevation_mm > host_wall.height_mm {
                        return Err(RoomPlacementError::InvalidFragment(format!(
                            "item {item_idx} elevationMm ({elevation_mm:.1}) exceeds host wall {} height ({:.1} mm)",
                            host_wall.id, host_wall.height_mm
                        )));
                    }
                    let (h_ux, h_uy, _) = unit_vec(host_wall.start(), host_wall.end()).unwrap();
                    let same_dir = (tx * h_ux + ty * h_uy) >= 0.0;
                    let side = if same_dir { Side::Left } else { Side::Right };
                    let att = AssetAttachment::Wall {
                        host_wall_id: host_wall.id,
                        side,
                        u,
                        elevation_mm,
                        inset_mm,
                    };
                    ([p_clear.x, p_clear.y], 0.0, Some(att))
                }
            };

            let resolved_support = if let Some(ref sup) = item.supported_by {
                let &host_uuid = placed_item_id_map.get(&sup.host_item_id).ok_or_else(|| {
                    RoomPlacementError::InvalidFragment(format!(
                        "item {item_idx} supportedBy references unknown hostItemId {:?}",
                        sup.host_item_id
                    ))
                })?;
                let host_asset = projected.asset_instance(host_uuid).ok_or_else(|| {
                    RoomPlacementError::GeometryConstruction(format!(
                        "item {item_idx} supportedBy host {host_uuid} missing from projected level"
                    ))
                })?;
                let host_dims = resolve_asset_dimensions(host_asset, None, [1000.0, 1000.0], None);
                let host_pose = resolve_asset_pose_with_dims(&projected, host_asset, host_dims);
                let host_top_mm = normalize_zero(host_pose.elevation_mm + host_dims.scaled_mm[2]);
                let (derived_pos, derived_rot) = world_to_host_local(
                    host_pose.translation_mm,
                    host_pose.rotation_deg,
                    translation_mm,
                    rotation_deg,
                );
                let support = SupportAttachment {
                    host_asset_id: host_uuid,
                    surface: sup.surface,
                    local_position_mm: sup.local_position_mm.unwrap_or(derived_pos),
                    clearance_mm: sup.clearance_mm,
                    local_rotation_deg: sup.local_rotation_deg.unwrap_or(derived_rot),
                }
                .normalized();
                support
                    .validate_fields()
                    .map_err(RoomPlacementError::InvalidFragment)?;
                let target_pose = host_local_to_world(
                    host_pose.translation_mm,
                    host_pose.rotation_deg,
                    host_top_mm,
                    &support,
                );
                if !Point::from(target_pose.translation_mm).is_within_bounds()
                    || !target_pose.elevation_mm.is_finite()
                    || target_pose.elevation_mm.abs() > COORD_BOUND_MM
                {
                    return Err(RoomPlacementError::InvalidPose(format!(
                        "item {item_idx} supportedBy resolved world pose exceeds coordinate bounds"
                    )));
                }
                translation_mm = target_pose.translation_mm;
                rotation_deg = target_pose.rotation_deg;
                unknown.insert(
                    EDITOR_ELEVATION_FIELD.into(),
                    serde_json::json!(target_pose.elevation_mm),
                );
                Some(support)
            } else {
                None
            };

            let (source, resolved_role) = match parametric_spec {
                Some(spec) => {
                    let role = item.role.or_else(|| Some(spec.default_role()));
                    (
                        domowik_format::AssetSource::Parametric {
                            spec: Box::new(spec),
                        },
                        role,
                    )
                }
                None => (
                    domowik_format::AssetSource::from_legacy_digest(digest),
                    item.role,
                ),
            };
            let mut asset = AssetInstance {
                id: item_id,
                level_id,
                source,
                transform: InstanceTransform {
                    translation_mm,
                    scale_uniform: 1.0,
                    rotation_deg,
                    unknown: Default::default(),
                },
                display_name: Some(item.name.clone()),
                attachment,
                role: resolved_role,
                unknown,
            };
            if let Some(support) = resolved_support {
                asset.set_support_attachment(Some(support));
            }
            if matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
                let pose = resolve_asset_pose(&projected, &asset, d_mm, h_mm);
                asset.transform.translation_mm = pose.translation_mm;
                asset.transform.rotation_deg = pose.rotation_deg;
            }
            let op = Operation::create(Entity::AssetInstance(asset));
            apply_preview(&mut projected, &op);
            edit.operations.push(op);
        }
    }

    let loop_closure_discrepancies = detect_loop_closure_discrepancies(
        doc,
        level_id,
        before_rooms,
        fragment,
        &clear_ring,
        &reused_host_wall_ids,
    );

    let report = RoomPlacementReport {
        level_id,
        clear_ring_mm: clear_ring.into_iter().map(Into::into).collect(),
        final_face,
        final_walls,
        planned_walls,
        edges: edge_resolutions,
        openings: opening_resolutions,
        reused_host_wall_ids,
        split_host_wall_ids,
        splits: edit.splits,
        joins: edit.joins,
        room_record_id,
        room_seed_mm: seed.into(),
        enclosed_area_m2,
        ceiling_height_applied_to_new_walls_mm: ceiling_applied
            .then_some(fragment.ceiling_height_mm)
            .flatten(),
        placed_item_ids,
        placed_item_id_map,
        placed_floor_finish_zone_ids,
        placed_wall_finish_region_ids,
        placed_construction_body_ids,
        warnings,
        loop_closure_discrepancies,
    };

    Ok(RoomPlacementEdit {
        operations: edit.operations,
        report,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WallAncestry {
    Original(Uuid),
    Incoming(usize),
}

#[derive(Debug, Clone)]
struct MatchedHost {
    wall_id: Uuid,
    start: Point,
    end: Point,
    ux: f64,
    uy: f64,
    w_len: f64,
    thickness_mm: f64,
    same_dir: bool,
    #[allow(dead_code)]
    ov_lo: f64,
    #[allow(dead_code)]
    ov_hi: f64,
}

#[derive(Debug, Clone, Copy)]
struct SupportLine {
    origin: Point,
    dx: f64,
    dy: f64,
}

fn resolve_new_wall_height(
    wall_height_mm: Option<f64>,
    ceiling_height_mm: Option<f64>,
    level_default_mm: f64,
) -> (f64, bool) {
    if let Some(h) = wall_height_mm {
        (h, false)
    } else if let Some(ch) = ceiling_height_mm {
        (ch, true)
    } else {
        (level_default_mm, false)
    }
}

fn resolve_transformed_ring(
    doc: &Document,
    level_id: Uuid,
    before_rooms: &rooms::LevelRooms,
    request: &RoomPlacementRequest,
) -> PlacementResult<Vec<Point>> {
    let raw_pts: Vec<Point> = request
        .fragment
        .vertices_mm
        .iter()
        .map(|&[x, y]| Point::new(x, y))
        .collect();
    let n = raw_pts.len();

    match &request.placement {
        RoomPlacementMode::Free {
            position_mm,
            rotation_deg,
            anchor,
        } => {
            if !position_mm[0].is_finite()
                || !position_mm[1].is_finite()
                || !rotation_deg.is_finite()
            {
                return Err(RoomPlacementError::InvalidPose(
                    "positionMm and rotationDeg must be finite".into(),
                ));
            }
            let pivot = match anchor {
                PlacementAnchor::Origin => Point::new(0.0, 0.0),
                PlacementAnchor::BboxCenter => bbox_center(&raw_pts),
            };
            let rad = rotation_deg.to_radians();
            let (ca, sa) = (rad.cos(), rad.sin());
            let tx = position_mm[0];
            let ty = position_mm[1];
            Ok(raw_pts
                .into_iter()
                .map(|p| {
                    let dx = p.x - pivot.x;
                    let dy = p.y - pivot.y;
                    Point::new(tx + dx * ca - dy * sa, ty + dx * sa + dy * ca)
                })
                .collect())
        }
        RoomPlacementMode::AttachWall {
            fragment_wall_index,
            host_wall_id,
            host_side,
            align,
            slide_mm,
        } => {
            if *fragment_wall_index >= n {
                return Err(RoomPlacementError::InvalidPose(format!(
                    "fragmentWallIndex {fragment_wall_index} out of range (walls={n})"
                )));
            }
            if !slide_mm.is_finite() {
                return Err(RoomPlacementError::InvalidPose(
                    "slideMm must be finite".into(),
                ));
            }
            let host = doc
                .wall(*host_wall_id)
                .filter(|w| w.level_id == level_id)
                .ok_or(RoomPlacementError::UnknownHostWall(*host_wall_id))?;
            let side = resolve_free_host_side(host, *host_side, before_rooms)?;

            let f0 = raw_pts[*fragment_wall_index];
            let f1 = raw_pts[(*fragment_wall_index + 1) % n];
            let (_, _, f_len) = unit_vec(f0, f1).ok_or_else(|| {
                RoomPlacementError::InvalidPose("degenerate fragment attachment edge".into())
            })?;
            let (_, _, h_len) = unit_vec(host.start(), host.end())
                .ok_or_else(|| RoomPlacementError::InvalidPose("degenerate host wall".into()))?;

            // Target position along host axis for the fragment edge's midpoint.
            let target_mid_s = match align {
                WallAlign::Start => f_len * 0.5 + *slide_mm,
                WallAlign::Center => h_len * 0.5 + *slide_mm,
                WallAlign::End => h_len - f_len * 0.5 + *slide_mm,
            };
            Ok(align_edge_to_host_face(
                &raw_pts,
                *fragment_wall_index,
                host,
                side,
                f_len * 0.5,
                target_mid_s,
            ))
        }
        RoomPlacementMode::AttachOpening {
            fragment_opening_index,
            host_opening_id,
            host_side,
        } => {
            let fop = request
                .fragment
                .openings
                .get(*fragment_opening_index)
                .ok_or_else(|| {
                    RoomPlacementError::InvalidPose(format!(
                        "fragmentOpeningIndex {fragment_opening_index} out of range"
                    ))
                })?;
            let host_op = doc
                .openings
                .iter()
                .find(|o| o.id == *host_opening_id)
                .ok_or(RoomPlacementError::UnknownHostOpening(*host_opening_id))?;
            let host = doc
                .wall(host_op.host_wall_id)
                .filter(|w| w.level_id == level_id)
                .ok_or(RoomPlacementError::UnknownHostOpening(*host_opening_id))?;
            if host_op.kind != fop.kind {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "cannot attach {:?} fragment opening {fragment_opening_index} to {:?} host opening {host_opening_id}",
                    fop.kind, host_op.kind
                )));
            }
            let side = resolve_free_host_side(host, *host_side, before_rooms)?;
            let f_center_along = fop.near_jamb_mm + fop.width_mm * 0.5;
            let h_center_along = host_op.u * host.length_mm();
            Ok(align_edge_to_host_face(
                &raw_pts,
                fop.wall_index,
                host,
                side,
                f_center_along,
                h_center_along,
            ))
        }
    }
}

/// Transform `raw_pts` rigidly so edge `edge_idx` sits flush on `host`'s `side`
/// physical face, with distance `frag_s` along edge `edge_idx` landing at
/// distance `host_s` along `host.start -> host.end`.
fn align_edge_to_host_face(
    raw_pts: &[Point],
    edge_idx: usize,
    host: &Wall,
    side: Side,
    frag_s: f64,
    host_s: f64,
) -> Vec<Point> {
    let n = raw_pts.len();
    let f0 = raw_pts[edge_idx];
    let f1 = raw_pts[(edge_idx + 1) % n];
    let (fx, fy, _) = unit_vec(f0, f1).expect("validated edge");
    let (ux, uy, _) = unit_vec(host.start(), host.end()).expect("valid host wall");

    // On Side::Left (+n_L), the new room's inward normal points along +n_L => edge tangent = +u_H.
    // On Side::Right (-n_L), the new room's inward normal points along -n_L => edge tangent = -u_H.
    let (target_tx, target_ty, face_nx, face_ny) = match side {
        Side::Left => (ux, uy, -uy, ux),
        Side::Right => (-ux, -uy, uy, -ux),
    };

    // Rigid 2D rotation mapping (fx, fy) -> (target_tx, target_ty).
    let ca = fx * target_tx + fy * target_ty;
    let sa = fx * target_ty - fy * target_tx;

    let frag_anchor = Point::new(f0.x + fx * frag_s, f0.y + fy * frag_s);
    let half_h = host.thickness_mm * 0.5;
    let host_anchor = Point::new(
        host.start().x + ux * host_s + face_nx * half_h,
        host.start().y + uy * host_s + face_ny * half_h,
    );

    raw_pts
        .iter()
        .map(|p| {
            let dx = p.x - frag_anchor.x;
            let dy = p.y - frag_anchor.y;
            Point::new(
                host_anchor.x + dx * ca - dy * sa,
                host_anchor.y + dx * sa + dy * ca,
            )
        })
        .collect()
}

/// Choose the free physical side of `host`, or validate an explicitly requested side.
fn resolve_free_host_side(
    host: &Wall,
    requested: Option<Side>,
    before_rooms: &rooms::LevelRooms,
) -> PlacementResult<Side> {
    let (ux, uy, len) =
        unit_vec(host.start(), host.end()).ok_or(RoomPlacementError::UnknownHostWall(host.id))?;
    let mid = Point::new(
        host.start().x + ux * (len * 0.5),
        host.start().y + uy * (len * 0.5),
    );
    let probe_dist = host.thickness_mm * 0.5 + 5.0;
    let left_probe = Point::new(mid.x - uy * probe_dist, mid.y + ux * probe_dist);
    let right_probe = Point::new(mid.x + uy * probe_dist, mid.y - ux * probe_dist);

    let left_enclosed = find_containing_face(&before_rooms.faces, left_probe).is_some();
    let right_enclosed = find_containing_face(&before_rooms.faces, right_probe).is_some();

    if let Some(side) = requested {
        let busy = match side {
            Side::Left => left_enclosed,
            Side::Right => right_enclosed,
        };
        if busy {
            return Err(RoomPlacementError::HostBothSidesEnclosed { wall_id: host.id });
        }
        return Ok(side);
    }

    match (left_enclosed, right_enclosed) {
        (true, true) => Err(RoomPlacementError::HostBothSidesEnclosed { wall_id: host.id }),
        (true, false) => Ok(Side::Right),
        (false, true) => Ok(Side::Left),
        (false, false) => Ok(Side::Right),
    }
}

fn find_final_host_wall_for_opening<'a>(
    projected: &'a Document,
    level_id: Uuid,
    support: &SupportLine,
    p_clear_center: Point,
    width_mm: f64,
    cos_tol: f64,
) -> Option<&'a Wall> {
    let proj_c = project_onto_line(p_clear_center, support);
    let mut candidates: Vec<&Wall> = projected
        .walls_on_level(level_id)
        .filter(|w| {
            let Some((ux, uy, wlen)) = unit_vec(w.start(), w.end()) else {
                return false;
            };
            if (ux * support.dx + uy * support.dy).abs() < cos_tol {
                return false;
            }
            let perp = ((proj_c.x - w.start().x) * (-uy) + (proj_c.y - w.start().y) * ux).abs();
            if perp > FACE_MATCH_TOL_MM {
                return false;
            }
            let u = param_along(w.start(), w.end(), proj_c);
            let s = u * wlen;
            s > 0.0 && s < wlen && wlen > width_mm
        })
        .collect();
    candidates.sort_by_key(|w| w.id);
    candidates.into_iter().next()
}

fn point_in_or_near_ring(pt: Point, ring: &[Point], tol_mm: f64) -> bool {
    if classify_point(pt, ring) != Containment::Outside {
        return true;
    }
    point_to_ring_distance(pt, ring) <= tol_mm
}

fn sills_equivalent(a: &WindowSill, b: &WindowSill) -> bool {
    (a.left_projection_mm - b.left_projection_mm).abs() <= 0.5
        && (a.right_projection_mm - b.right_projection_mm).abs() <= 0.5
        && (a.overhang_mm - b.overhang_mm).abs() <= 0.5
        && (a.thickness_mm - b.thickness_mm).abs() <= 0.5
        && a.color == b.color
}

#[allow(clippy::too_many_arguments)]
fn reconcile_matched_window_sill(
    op_idx: usize,
    existing_opening_id: Uuid,
    existing_sill: Option<&WindowSill>,
    incoming_sill: Option<&WindowSill>,
    same_dir: bool,
    projected: &mut Document,
    edit: &mut WallEdit,
    warnings: &mut Vec<String>,
) -> PlacementResult<()> {
    let Some(raw_sill) = incoming_sill else {
        return Ok(());
    };
    let normalized = if same_dir {
        raw_sill.clone()
    } else {
        raw_sill.reversed()
    };
    match existing_sill {
        None => {
            let val = serde_json::to_value(&normalized)
                .map_err(|e| RoomPlacementError::GeometryConstruction(e.to_string()))?;
            let op = Operation::set_fields(
                existing_opening_id,
                serde_json::Map::from_iter([("windowSill".into(), val)]),
            );
            apply_preview(projected, &op);
            edit.operations.push(op);
        }
        Some(existing) if !sills_equivalent(existing, &normalized) => {
            warnings.push(format!(
                "opening {op_idx} matched existing window {existing_opening_id} which already has a different window sill; kept existing host sill"
            ));
        }
        Some(_) => {}
    }
    Ok(())
}

/// Resolves the final wall segment hosting a v2 wall item strictly by wall
/// ancestry (never by level-wide geometric proximity). Only walls created for
/// `wall_index` or descended from `reused_host_wall_ids` of `wall_index` are
/// eligible. Segments are ordered along the fragment edge `(p0 -> p1)` by
/// `(t_lo, t_hi, id)`; an item landing on an exact split boundary deterministically
/// attaches to the earlier segment along the fragment edge.
#[allow(clippy::too_many_arguments)]
fn resolve_wall_item_host_by_identity<'a>(
    projected: &'a Document,
    level_id: Uuid,
    wall_index: usize,
    reused_host_wall_ids: &[Uuid],
    ancestry: &HashMap<Uuid, WallAncestry>,
    p0: Point,
    p1: Point,
    along_wall_mm: f64,
    p_clear: Point,
) -> Option<(&'a Wall, f64)> {
    let (_, _, edge_len) = unit_vec(p0, p1)?;
    let mut owned: Vec<(f64, f64, &'a Wall)> = projected
        .walls_on_level(level_id)
        .filter_map(|w| {
            let belongs = match ancestry.get(&w.id) {
                Some(WallAncestry::Incoming(e)) => *e == wall_index,
                Some(WallAncestry::Original(orig_id)) => reused_host_wall_ids.contains(orig_id),
                None => false,
            };
            if !belongs {
                return None;
            }
            let ts = param_along(p0, p1, w.start()) * edge_len;
            let te = param_along(p0, p1, w.end()) * edge_len;
            let (t_lo, t_hi) = if ts <= te { (ts, te) } else { (te, ts) };
            // Only keep segments that actually cover a portion of this clear edge.
            if t_hi < -ENDPOINT_SNAP_TOL_MM || t_lo > edge_len + ENDPOINT_SNAP_TOL_MM {
                return None;
            }
            Some((t_lo, t_hi, w))
        })
        .collect();

    owned.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.2.id.cmp(&b.2.id))
    });

    // Exact interval match first (with tiny floating tolerance), then snap tolerance
    // for items sitting directly at a mitered room corner endpoint.
    for tol in [1e-4_f64, ENDPOINT_SNAP_TOL_MM] {
        for &(t_lo, t_hi, w) in &owned {
            if along_wall_mm >= t_lo - tol && along_wall_mm <= t_hi + tol {
                let (h_ux, h_uy, _) = unit_vec(w.start(), w.end())?;
                let proj_pt = project_onto_line(
                    p_clear,
                    &SupportLine {
                        origin: w.start(),
                        dx: h_ux,
                        dy: h_uy,
                    },
                );
                let u_raw = param_along(w.start(), w.end(), proj_pt);
                if u_raw < -tol / w.length_mm().max(1.0) - 1e-4
                    || u_raw > 1.0 + tol / w.length_mm().max(1.0) + 1e-4
                {
                    continue;
                }
                return Some((w, u_raw.clamp(0.0, 1.0)));
            }
        }
    }
    None
}

/// Detect newly introduced solid-band overlaps across final post-split segments:
/// - Ancestry-aware `wall-area-overlap` check (never falsely blames a pre-existing overlap
///   whose host wall got split into new UUIDs, and reports the exact incoming fragment edge).
/// - SAT check on all non-joined final pairs involving an incoming wall.
/// - Shallow-angle overlap check on joined pairs involving an incoming wall (catches walls
///   that share a join yet double back and overlap well beyond the intended junction).
fn check_new_wall_band_overlaps(
    before: &Document,
    projected: &Document,
    level_id: Uuid,
    ancestry: &HashMap<Uuid, WallAncestry>,
) -> PlacementResult<()> {
    let mut joined_pairs: HashMap<(Uuid, Uuid), Point> = HashMap::new();
    for join in &projected.joins {
        for i in 0..join.members.len() {
            let ma = &join.members[i];
            let Some(wa) = projected.wall(ma.wall_id) else {
                continue;
            };
            let j_pt = match ma.role {
                domowik_format::Role::Start => wa.start(),
                domowik_format::Role::End => wa.end(),
            };
            for j in (i + 1)..join.members.len() {
                let a = join.members[i].wall_id;
                let b = join.members[j].wall_id;
                joined_pairs.insert((a.min(b), a.max(b)), j_pt);
            }
        }
    }

    let mut all_walls: Vec<&Wall> = projected.walls_on_level(level_id).collect();
    all_walls.sort_by_key(|w| w.id);

    let incoming_walls: Vec<(&Wall, usize)> = all_walls
        .iter()
        .filter_map(|&w| match ancestry.get(&w.id) {
            Some(WallAncestry::Incoming(edge_idx)) => Some((w, *edge_idx)),
            _ => None,
        })
        .collect();

    let cos_30 = 30.0_f64.to_radians().cos();
    let cos_10 = 10.0_f64.to_radians().cos();

    for &(new_w, edge_idx) in &incoming_walls {
        let Some(rect_a) = wall_polygon(new_w.start(), new_w.end(), new_w.thickness_mm) else {
            continue;
        };
        for &other_w in &all_walls {
            if other_w.id == new_w.id {
                continue;
            }
            // Avoid checking an incoming-incoming pair twice.
            if matches!(ancestry.get(&other_w.id), Some(WallAncestry::Incoming(_)))
                && other_w.id < new_w.id
            {
                continue;
            }
            let Some(rect_b) = wall_polygon(other_w.start(), other_w.end(), other_w.thickness_mm)
            else {
                continue;
            };
            let key = (new_w.id.min(other_w.id), new_w.id.max(other_w.id));
            if let Some(&j_pt) = joined_pairs.get(&key) {
                // Check for shallow/acute fold-back overlap beyond the intended junction.
                let other_end_a =
                    if new_w.start().distance_to(j_pt) <= new_w.end().distance_to(j_pt) {
                        new_w.end()
                    } else {
                        new_w.start()
                    };
                let other_end_b =
                    if other_w.start().distance_to(j_pt) <= other_w.end().distance_to(j_pt) {
                        other_w.end()
                    } else {
                        other_w.start()
                    };
                if let (Some((ax, ay, _)), Some((bx, by, _))) =
                    (unit_vec(j_pt, other_end_a), unit_vec(j_pt, other_end_b))
                {
                    let cos_theta = ax * bx + ay * by;
                    if cos_theta > 0.0 {
                        let inter = clip_convex_polygons(&rect_a, &rect_b);
                        let inter_area = unsigned_polygon_area(&inter);
                        let max_dist = inter
                            .iter()
                            .map(|p| p.distance_to(j_pt))
                            .fold(0.0_f64, f64::max);
                        let max_th = new_w.thickness_mm.max(other_w.thickness_mm);
                        let shallow_excess = (cos_theta > cos_10 && inter_area > 1.0)
                            || (cos_theta > cos_30
                                && (max_dist > 2.2 * max_th
                                    || inter_area
                                        > 2.5 * new_w.thickness_mm * other_w.thickness_mm));
                        if shallow_excess {
                            return Err(RoomPlacementError::WallBandOverlap {
                                fragment_wall_index: edge_idx,
                                existing_wall_id: other_w.id,
                            });
                        }
                    }
                }
            } else if convex_quads_strictly_overlap(&rect_a, &rect_b, 0.5) {
                return Err(RoomPlacementError::WallBandOverlap {
                    fragment_wall_index: edge_idx,
                    existing_wall_id: other_w.id,
                });
            }
        }
    }

    // Also ensure no new Domowik `wall-area-overlap` warning was introduced on this level,
    // comparing original wall ancestry so splitting a wall with a pre-existing warning does not
    // masquerade as a brand-new overlap.
    let before_overlaps: HashSet<(Uuid, Uuid)> = wall_area_overlap_warnings(before)
        .into_iter()
        .filter_map(
            |WallAreaOverlapBlock::WallAreaOverlap { level, wall, other }| {
                (level == level_id).then_some((wall.min(other), wall.max(other)))
            },
        )
        .collect();
    for WallAreaOverlapBlock::WallAreaOverlap { level, wall, other } in
        wall_area_overlap_warnings(projected)
    {
        if level != level_id {
            continue;
        }
        let anc_a = ancestry.get(&wall).copied();
        let anc_b = ancestry.get(&other).copied();
        if let (Some(WallAncestry::Original(orig_a)), Some(WallAncestry::Original(orig_b))) =
            (anc_a, anc_b)
        {
            if orig_a == orig_b
                || before_overlaps.contains(&(orig_a.min(orig_b), orig_a.max(orig_b)))
            {
                continue;
            }
        }
        let (frag_idx, other_id) = match (anc_a, anc_b) {
            (Some(WallAncestry::Incoming(idx)), _) => (idx, other),
            (_, Some(WallAncestry::Incoming(idx))) => (idx, wall),
            _ => (0, other),
        };
        return Err(RoomPlacementError::WallBandOverlap {
            fragment_wall_index: frag_idx,
            existing_wall_id: other_id,
        });
    }
    Ok(())
}

/// Proper interior intersection of two segments (excludes endpoint-only touches and collinearity).
fn proper_segment_intersection(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let rx = b.x - a.x;
    let ry = b.y - a.y;
    let sx = d.x - c.x;
    let sy = d.y - c.y;
    let denom = rx * sy - ry * sx;
    if denom.abs() <= 1e-9 {
        return None;
    }
    let qpx = c.x - a.x;
    let qpy = c.y - a.y;
    let t = (qpx * sy - qpy * sx) / denom;
    let u = (qpx * ry - qpy * rx) / denom;
    if t > 1e-6 && t < 1.0 - 1e-6 && u > 1e-6 && u < 1.0 - 1e-6 {
        Some(Point::new(a.x + t * rx, a.y + t * ry))
    } else {
        None
    }
}

/// Sutherland-Hodgman intersection of two CCW convex polygons.
fn clip_convex_polygons(subject: &[Point], clip: &[Point]) -> Vec<Point> {
    if subject.len() < 3 || clip.len() < 3 {
        return Vec::new();
    }
    let mut output = subject.to_vec();
    let clip_ccw = signed_double_area(clip) >= 0.0;
    for i in 0..clip.len() {
        let a = clip[i];
        let b = clip[(i + 1) % clip.len()];
        let input = output;
        output = Vec::new();
        if input.is_empty() {
            break;
        }
        let is_inside = |p: Point| {
            let o = orient_2d(a, b, p);
            if clip_ccw {
                o >= -1e-9
            } else {
                o <= 1e-9
            }
        };
        let intersect = |p1: Point, p2: Point| -> Point {
            let d1 = orient_2d(a, b, p1);
            let d2 = orient_2d(a, b, p2);
            let denom = d1 - d2;
            if denom.abs() <= 1e-12 {
                p1
            } else {
                let t = (d1 / denom).clamp(0.0, 1.0);
                Point::new(p1.x + t * (p2.x - p1.x), p1.y + t * (p2.y - p1.y))
            }
        };
        let mut s = *input.last().unwrap();
        for &e in &input {
            let e_in = is_inside(e);
            let s_in = is_inside(s);
            if e_in {
                if !s_in {
                    output.push(intersect(s, e));
                }
                output.push(e);
            } else if s_in {
                output.push(intersect(s, e));
            }
            s = e;
        }
    }
    output
}

fn unsigned_polygon_area(pts: &[Point]) -> f64 {
    if pts.len() < 3 {
        0.0
    } else {
        signed_double_area(pts).abs() * 0.5
    }
}

fn point_to_segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-12 {
        return p.distance_to(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    let proj = Point::new(a.x + t * dx, a.y + t * dy);
    p.distance_to(proj)
}

fn point_to_ring_distance(p: Point, ring: &[Point]) -> f64 {
    let n = ring.len();
    if n == 0 {
        return f64::INFINITY;
    }
    let mut best = f64::INFINITY;
    for i in 0..n {
        let d = point_to_segment_distance(p, ring[i], ring[(i + 1) % n]);
        if d < best {
            best = d;
        }
    }
    best
}

fn ring_perimeter(ring: &[Point]) -> f64 {
    let n = ring.len();
    (0..n).map(|i| ring[i].distance_to(ring[(i + 1) % n])).sum()
}

/// Bidirectional closed-polyline comparison invariant to cyclic shifts and collinear vertex splits.
fn rings_match_within_tol(a: &[Point], b: &[Point], tol_mm: f64) -> bool {
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    let one_way = |src: &[Point], dst: &[Point]| {
        let m = src.len();
        for i in 0..m {
            let p0 = src[i];
            let p1 = src[(i + 1) % m];
            let mid = Point::new(0.5 * (p0.x + p1.x), 0.5 * (p0.y + p1.y));
            if point_to_ring_distance(p0, dst) > tol_mm || point_to_ring_distance(mid, dst) > tol_mm
            {
                return false;
            }
        }
        true
    };
    one_way(a, b) && one_way(b, a)
}

/// Canonical polygon comparison: outer boundary, hole set, and clear area all match within bounds.
fn polygons_match_canonical(
    a: &Polygon,
    b: &Polygon,
    boundary_tol_mm: f64,
    area_tol_mm2: f64,
) -> bool {
    if (a.area_mm2() - b.area_mm2()).abs() > area_tol_mm2 {
        return false;
    }
    if a.holes.len() != b.holes.len() {
        return false;
    }
    if !rings_match_within_tol(&a.outer, &b.outer, boundary_tol_mm) {
        return false;
    }
    let mut used = vec![false; b.holes.len()];
    for ha in &a.holes {
        let Some(pos) = b
            .holes
            .iter()
            .enumerate()
            .position(|(j, hb)| !used[j] && rings_match_within_tol(ha, hb, boundary_tol_mm))
        else {
            return false;
        };
        used[pos] = true;
    }
    true
}

/// Derive the exact R3.2.3 room face produced by the fragment's own `n` walls in isolation.
fn derive_expected_fragment_face(
    center_verts: &[Point],
    effective_thickness: &[f64],
    probe: Point,
) -> PlacementResult<Polygon> {
    let n = center_verts.len();
    let mut standalone_doc = Document::with_ground_floor();
    let level_id = standalone_doc.levels[0].id;
    let mut wall_ids = Vec::with_capacity(n);
    for i in 0..n {
        let a = center_verts[i];
        let b = center_verts[(i + 1) % n];
        let wall = Wall::new(level_id, a, b, effective_thickness[i], 2500.0);
        wall_ids.push(wall.id);
        standalone_doc.walls.push(wall);
    }
    for i in 0..n {
        let prev = (i + n - 1) % n;
        standalone_doc.joins.push(WallJoin::new(vec![
            JoinMember::new(wall_ids[prev], Role::End),
            JoinMember::new(wall_ids[i], Role::Start),
        ]));
    }

    let standalone_rooms = rooms::project_level(&standalone_doc, level_id);
    if standalone_rooms.faces.len() != 1 {
        return Err(RoomPlacementError::FootprintMismatch(format!(
            "fragment walls enclose {} room face(s) in isolation; expected 1",
            standalone_rooms.faces.len()
        )));
    }
    let expected = standalone_rooms.faces.into_iter().next().unwrap();
    if !expected.holes.is_empty()
        || find_containing_face(std::slice::from_ref(&expected), probe).is_none()
    {
        return Err(RoomPlacementError::NoEnclosedRoom);
    }
    Ok(expected)
}

/// Sample every vertex and dense interior edge points (`<= 100 mm` spacing) along `ring`
/// and return the worst point-to-ring distance against `other`, along with the offending point.
fn max_ring_deviation(ring: &[Point], other: &[Point]) -> (f64, Point) {
    let n = ring.len();
    let mut worst_d = 0.0;
    let mut worst_pt = ring[0];
    for i in 0..n {
        let p0 = ring[i];
        let p1 = ring[(i + 1) % n];
        let edge_len = p0.distance_to(p1);
        let steps = ((edge_len / 100.0).ceil() as usize).clamp(2, 512);
        for s in 0..steps {
            let t = (s as f64) / (steps as f64);
            let pt = Point::new(p0.x + t * (p1.x - p0.x), p0.y + t * (p1.y - p0.y));
            let d = point_to_ring_distance(pt, other);
            if d > worst_d {
                worst_d = d;
                worst_pt = pt;
            }
        }
    }
    (worst_d, worst_pt)
}

/// Verify that the derived room face matches the exact R3.2.3 room face of the transformed
/// incoming fragment bidirectionally (with dense boundary sampling and no holes), rejecting
/// protruding existing walls while accurately accepting equal- and unequal-thickness R3.2.3 joins.
fn verify_derived_face_matches_fragment(
    center_verts: &[Point],
    effective_thickness: &[f64],
    probe: Point,
    derived: &Polygon,
) -> PlacementResult<()> {
    if !derived.holes.is_empty() {
        return Err(RoomPlacementError::FootprintMismatch(format!(
            "derived room face contains {} interior hole(s); incoming footprint encloses existing geometry",
            derived.holes.len()
        )));
    }
    let expected = derive_expected_fragment_face(center_verts, effective_thickness, probe)?;
    let base_tol: f64 = 2.5;

    let (omit_d, omit_pt) = max_ring_deviation(&expected.outer, &derived.outer);
    if omit_d > base_tol {
        return Err(RoomPlacementError::FootprintMismatch(format!(
            "derived room face omits fragment boundary near ({:.0}, {:.0}) by {omit_d:.1} mm",
            omit_pt.x, omit_pt.y
        )));
    }

    let (diverge_d, diverge_pt) = max_ring_deviation(&derived.outer, &expected.outer);
    if diverge_d > base_tol {
        return Err(RoomPlacementError::FootprintMismatch(format!(
            "derived room face diverges from fragment boundary near ({:.0}, {:.0}) by {diverge_d:.1} mm",
            diverge_pt.x, diverge_pt.y
        )));
    }

    let expected_area = expected.area_mm2();
    let actual_area = derived.area_mm2();
    let max_area_delta = ring_perimeter(&expected.outer) * base_tol;
    if (actual_area - expected_area).abs() > max_area_delta {
        return Err(RoomPlacementError::FootprintMismatch(format!(
            "derived room area ({:.2} m²) disagrees with fragment footprint ({:.2} m²)",
            actual_area / 1_000_000.0,
            expected_area / 1_000_000.0
        )));
    }
    Ok(())
}

/// Separating-axis test returning true iff two convex quads overlap by more
/// than `min_penetration_mm` along every separating axis.
fn convex_quads_strictly_overlap(a: &[Point; 4], b: &[Point; 4], min_penetration_mm: f64) -> bool {
    for poly in [a, b] {
        for i in 0..4 {
            let p0 = poly[i];
            let p1 = poly[(i + 1) % 4];
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let len = dx.hypot(dy);
            if len < 1e-9 {
                continue;
            }
            let (nx, ny) = (-dy / len, dx / len);
            let (mut min_a, mut max_a) = (f64::INFINITY, f64::NEG_INFINITY);
            for p in a {
                let v = p.x * nx + p.y * ny;
                min_a = min_a.min(v);
                max_a = max_a.max(v);
            }
            let (mut min_b, mut max_b) = (f64::INFINITY, f64::NEG_INFINITY);
            for p in b {
                let v = p.x * nx + p.y * ny;
                min_b = min_b.min(v);
                max_b = max_b.max(v);
            }
            let overlap = max_a.min(max_b) - min_a.max(min_b);
            if overlap <= min_penetration_mm {
                return false;
            }
        }
    }
    true
}

fn find_containing_face(faces: &[Polygon], point: Point) -> Option<usize> {
    faces.iter().position(|face| {
        if classify_point(point, &face.outer) != Containment::Inside {
            return false;
        }
        for hole in &face.holes {
            if classify_point(point, hole) != Containment::Outside {
                return false;
            }
        }
        true
    })
}

fn bbox_center(pts: &[Point]) -> Point {
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in pts {
        min_x = min_x.min(p.x);
        max_x = max_x.max(p.x);
        min_y = min_y.min(p.y);
        max_y = max_y.max(p.y);
    }
    Point::new(0.5 * (min_x + max_x), 0.5 * (min_y + max_y))
}

fn unit_vec(a: Point, b: Point) -> Option<(f64, f64, f64)> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 1e-9 {
        None
    } else {
        Some((dx / len, dy / len, len))
    }
}

fn project_onto_line(p: Point, line: &SupportLine) -> Point {
    let t = (p.x - line.origin.x) * line.dx + (p.y - line.origin.y) * line.dy;
    Point::new(line.origin.x + t * line.dx, line.origin.y + t * line.dy)
}

fn flip_hinge(h: Hinge) -> Hinge {
    match h {
        Hinge::NearStart => Hinge::NearEnd,
        Hinge::NearEnd => Hinge::NearStart,
    }
}

fn flip_side(s: Side) -> Side {
    match s {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    }
}

fn orient_2d(a: Point, b: Point, c: Point) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn on_segment(a: Point, b: Point, p: Point) -> bool {
    p.x >= a.x.min(b.x) - 1e-9
        && p.x <= a.x.max(b.x) + 1e-9
        && p.y >= a.y.min(b.y) - 1e-9
        && p.y <= a.y.max(b.y) + 1e-9
}

fn segments_intersect_closed(a: Point, b: Point, c: Point, d: Point) -> bool {
    let o1 = orient_2d(a, b, c);
    let o2 = orient_2d(a, b, d);
    let o3 = orient_2d(c, d, a);
    let o4 = orient_2d(c, d, b);
    if ((o1 > 1e-9 && o2 < -1e-9) || (o1 < -1e-9 && o2 > 1e-9))
        && ((o3 > 1e-9 && o4 < -1e-9) || (o3 < -1e-9 && o4 > 1e-9))
    {
        return true;
    }
    (o1.abs() <= 1e-9 && on_segment(a, b, c))
        || (o2.abs() <= 1e-9 && on_segment(a, b, d))
        || (o3.abs() <= 1e-9 && on_segment(c, d, a))
        || (o4.abs() <= 1e-9 && on_segment(c, d, b))
}

fn default_true() -> bool {
    true
}

fn default_snap_radius_mm() -> f64 {
    450.0
}

/// Interactive drag/hover preview request for [`preview_room_placement_interactive`].
///
/// Either provides an explicit `placement` mode, or provides `cursor_mm` +
/// `rotation_deg` + optional `snap` assist so Rust resolves door-to-door and
/// wall-face snaps authoritatively without duplicating geometry math in UI code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveRoomPreviewRequest {
    pub level_id: Uuid,
    pub fragment: RoomFragment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<RoomPlacementMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_mm: Option<[f64; 2]>,
    #[serde(default)]
    pub rotation_deg: f64,
    #[serde(default)]
    pub anchor: PlacementAnchor,
    #[serde(default = "default_true")]
    pub snap: bool,
    #[serde(default = "default_snap_radius_mm")]
    pub snap_radius_mm: f64,
}

/// What kind of magnetic target an interactive preview snapped to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RoomSnapKind {
    None,
    Wall,
    Opening,
}

/// World-space segment of one fragment opening for ghost rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostOpening {
    pub fragment_opening_index: usize,
    pub kind: OpeningKind,
    pub start_mm: [f64; 2],
    pub end_mm: [f64; 2],
    pub matched_existing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_jamb_residual_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_jamb_residual_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_diff_mm: Option<f64>,
}

/// Read-only interactive preview response for editor ghost rendering and commit.
///
/// When `valid == true`, passing `resolved_placement` straight to
/// [`place_room_operations`] commits the exact previewed geometry. When
/// `valid == false`, `clear_ring_mm` and `ghost_openings` still describe the
/// ghost at the cursor and `error` explains why placement is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomPreviewResponse {
    pub valid: bool,
    pub snapped_to: RoomSnapKind,
    pub resolved_placement: RoomPlacementMode,
    pub clear_ring_mm: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ghost_openings: Vec<GhostOpening>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<RoomPlacementReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Diagnostic from the closest nearby snap target when snapping was
    /// attempted and refused before falling back to a valid free placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snap_warning: Option<String>,
    /// Structured near-miss loop-closure discrepancies detected for the previewed
    /// room pose (populated on both valid near-miss placements and rejected contacts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loop_closure_discrepancies: Vec<LoopClosureDiscrepancy>,
}

const INTERACTIVE_SNAP_ANGLE_DEG: f64 = 25.0;
const INTERACTIVE_CORNER_DETENT_MM: f64 = 150.0;
const MAX_SNAP_CANDIDATES_TRIED: usize = 4;

/// Resolve an interactive room placement preview on `doc`, running optional
/// Rust-authoritative opening/wall snapping and caller-supplied session
/// admission validation (`validate_ops`) without mutating `doc`.
pub fn preview_room_placement_interactive<F>(
    doc: &Document,
    request: &InteractiveRoomPreviewRequest,
    mut validate_ops: F,
) -> PlacementResult<RoomPreviewResponse>
where
    F: FnMut(&[Operation]) -> Result<(), String>,
{
    validate_room_fragment(&request.fragment)?;
    let level = doc
        .level(request.level_id)
        .ok_or(RoomPlacementError::UnknownLevel(request.level_id))?;
    let level_id = level.id;
    let fragment = &request.fragment;
    let before_rooms = rooms::project_level(doc, level_id);

    let mut eval_candidate = |mode: &RoomPlacementMode| -> Result<RoomPlacementReport, String> {
        let req = RoomPlacementRequest {
            level_id,
            fragment: fragment.clone(),
            placement: mode.clone(),
        };
        let planned = place_room_operations_precomputed(
            doc,
            level_id,
            &before_rooms,
            &req,
            RoomPlacementOptions::default(),
        )
        .map_err(|e| e.to_string())?;
        validate_ops(&planned.operations)?;
        Ok(planned.report)
    };

    // Explicit placement mode bypasses cursor snap search.
    if let Some(mode) = &request.placement {
        let fallback_ring = resolve_transformed_ring(
            doc,
            level_id,
            &before_rooms,
            &RoomPlacementRequest {
                level_id,
                fragment: fragment.clone(),
                placement: mode.clone(),
            },
        )
        .unwrap_or_else(|_| {
            fragment
                .vertices_mm
                .iter()
                .map(|&[x, y]| Point::new(x, y))
                .collect()
        });
        let snapped_to = match mode {
            RoomPlacementMode::Free { .. } => RoomSnapKind::None,
            RoomPlacementMode::AttachWall { .. } => RoomSnapKind::Wall,
            RoomPlacementMode::AttachOpening { .. } => RoomSnapKind::Opening,
        };
        return match eval_candidate(mode) {
            Ok(report) => {
                let ring: Vec<Point> = report.clear_ring_mm.iter().map(|&p| p.into()).collect();
                let ghost_openings = build_ghost_openings(doc, &ring, fragment, Some(&report));
                let discrepancies = report.loop_closure_discrepancies.clone();
                Ok(RoomPreviewResponse {
                    valid: true,
                    snapped_to,
                    resolved_placement: mode.clone(),
                    clear_ring_mm: report.clear_ring_mm.clone(),
                    ghost_openings,
                    report: Some(report),
                    error: None,
                    snap_warning: None,
                    loop_closure_discrepancies: discrepancies,
                })
            }
            Err(err) => {
                let ghost_openings = build_ghost_openings(doc, &fallback_ring, fragment, None);
                let discrepancies = detect_loop_closure_discrepancies(
                    doc,
                    level_id,
                    &before_rooms,
                    fragment,
                    &fallback_ring,
                    &[],
                );
                Ok(RoomPreviewResponse {
                    valid: false,
                    snapped_to,
                    resolved_placement: mode.clone(),
                    clear_ring_mm: fallback_ring.into_iter().map(Into::into).collect(),
                    ghost_openings,
                    report: None,
                    error: Some(err),
                    snap_warning: None,
                    loop_closure_discrepancies: discrepancies,
                })
            }
        };
    }

    let cursor_mm = request.cursor_mm.ok_or_else(|| {
        RoomPlacementError::InvalidPose("provide either `placement` or `cursorMm`".into())
    })?;
    if !cursor_mm[0].is_finite() || !cursor_mm[1].is_finite() || !request.rotation_deg.is_finite() {
        return Err(RoomPlacementError::InvalidPose(
            "cursorMm and rotationDeg must be finite".into(),
        ));
    }

    let free_mode = RoomPlacementMode::Free {
        position_mm: cursor_mm,
        rotation_deg: request.rotation_deg,
        anchor: request.anchor,
    };
    let free_ring = resolve_transformed_ring(
        doc,
        level_id,
        &before_rooms,
        &RoomPlacementRequest {
            level_id,
            fragment: fragment.clone(),
            placement: free_mode.clone(),
        },
    )?;

    let snap_radius = if request.snap_radius_mm.is_finite() {
        request.snap_radius_mm.clamp(50.0, 2000.0)
    } else {
        default_snap_radius_mm()
    };

    // Preserve the closest rejected snap diagnostic so that if every snap AND the
    // free fallback fail, the user sees the actionable snap residual instead of a
    // generic free-pose error.
    let mut best_rejected_snap_error: Option<String> = None;

    if request.snap {
        let mut existing_walls: Vec<&Wall> = doc.walls_on_level(level_id).collect();
        existing_walls.sort_by_key(|w| w.id);
        let cos_win = INTERACTIVE_SNAP_ANGLE_DEG.to_radians().cos();
        let n = free_ring.len();

        // Priority 1: Opening-to-opening snap candidates (prefiltered for physical
        // aperture compatibility before capping candidates tried).
        let mut opening_candidates: Vec<(f64, usize, Uuid, RoomPlacementMode)> = Vec::new();
        let mut level_openings: Vec<(&Opening, &Wall)> = doc
            .openings
            .iter()
            .filter_map(|o| {
                let w = doc.wall(o.host_wall_id)?;
                (w.level_id == level_id).then_some((o, w))
            })
            .collect();
        level_openings.sort_by_key(|(o, _)| o.id);

        for (fop_idx, fop) in fragment.openings.iter().enumerate() {
            let p0 = free_ring[fop.wall_index];
            let p1 = free_ring[(fop.wall_index + 1) % n];
            let Some((tx, ty, f_len)) = unit_vec(p0, p1) else {
                continue;
            };
            let fc_along = fop.near_jamb_mm + fop.width_mm * 0.5;
            let f_center = Point::new(p0.x + tx * fc_along, p0.y + ty * fc_along);

            for &(hop, hw) in &level_openings {
                if hop.kind != fop.kind {
                    continue;
                }
                let Some((ux, uy, h_len)) = unit_vec(hw.start(), hw.end()) else {
                    continue;
                };
                let dot = tx * ux + ty * uy;
                if dot.abs() < cos_win {
                    continue;
                }
                let side = if dot > 0.0 { Side::Left } else { Side::Right };
                if resolve_free_host_side(hw, Some(side), &before_rooms).is_err() {
                    continue;
                }
                if !openings_physically_compatible_for_snap(fop, hop, hw, side) {
                    continue;
                }
                let (face_nx, face_ny) = match side {
                    Side::Left => (-uy, ux),
                    Side::Right => (uy, -ux),
                };
                let half_h = hw.thickness_mm * 0.5;
                let h_center = Point::new(
                    hw.start().x + ux * (hop.u * h_len) + face_nx * half_h,
                    hw.start().y + uy * (hop.u * h_len) + face_ny * half_h,
                );
                let dist = f_center.distance_to(h_center);
                if dist > snap_radius {
                    continue;
                }
                let dir = if dot > 0.0 { 1.0 } else { -1.0 };
                let target_p0 = Point::new(
                    h_center.x - dir * ux * fc_along,
                    h_center.y - dir * uy * fc_along,
                );
                let target_p1 = Point::new(
                    target_p0.x + dir * ux * f_len,
                    target_p0.y + dir * uy * f_len,
                );
                let max_edge_pull = p0.distance_to(target_p0).max(p1.distance_to(target_p1));
                if max_edge_pull > snap_radius * 1.5 {
                    continue;
                }
                let score = dist + 0.15 * max_edge_pull;
                opening_candidates.push((
                    score,
                    fop_idx,
                    hop.id,
                    RoomPlacementMode::AttachOpening {
                        fragment_opening_index: fop_idx,
                        host_opening_id: hop.id,
                        host_side: Some(side),
                    },
                ));
            }
        }
        opening_candidates.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        for (_, _, _, mode) in opening_candidates
            .into_iter()
            .take(MAX_SNAP_CANDIDATES_TRIED)
        {
            match eval_candidate(&mode) {
                Ok(report) => {
                    let ring: Vec<Point> = report.clear_ring_mm.iter().map(|&p| p.into()).collect();
                    let ghost_openings = build_ghost_openings(doc, &ring, fragment, Some(&report));
                    let discrepancies = report.loop_closure_discrepancies.clone();
                    return Ok(RoomPreviewResponse {
                        valid: true,
                        snapped_to: RoomSnapKind::Opening,
                        resolved_placement: mode,
                        clear_ring_mm: report.clear_ring_mm.clone(),
                        ghost_openings,
                        report: Some(report),
                        error: None,
                        snap_warning: None,
                        loop_closure_discrepancies: discrepancies,
                    });
                }
                Err(err) => {
                    if best_rejected_snap_error.is_none() {
                        best_rejected_snap_error = Some(err);
                    }
                }
            }
        }

        // Priority 2: Wall-face snap candidates with physical corner detents and
        // undetented slide fallback when a detent conflicts (e.g. near a jamb).
        let mut wall_candidates: Vec<(
            f64,
            usize,
            Uuid,
            Option<RoomPlacementMode>,
            RoomPlacementMode,
        )> = Vec::new();
        for i in 0..n {
            let p0 = free_ring[i];
            let p1 = free_ring[(i + 1) % n];
            let Some((tx, ty, f_len)) = unit_vec(p0, p1) else {
                continue;
            };
            let p_mid = Point::new(0.5 * (p0.x + p1.x), 0.5 * (p0.y + p1.y));

            for &hw in &existing_walls {
                let Some((ux, uy, h_len)) = unit_vec(hw.start(), hw.end()) else {
                    continue;
                };
                let dot = tx * ux + ty * uy;
                if dot.abs() < cos_win {
                    continue;
                }
                let side = if dot > 0.0 { Side::Left } else { Side::Right };
                if resolve_free_host_side(hw, Some(side), &before_rooms).is_err() {
                    continue;
                }
                let (face_nx, face_ny) = match side {
                    Side::Left => (-uy, ux),
                    Side::Right => (uy, -ux),
                };
                let d_clear =
                    (p_mid.x - hw.start().x) * face_nx + (p_mid.y - hw.start().y) * face_ny;
                let face_err = (d_clear - hw.thickness_mm * 0.5).abs();
                if face_err > snap_radius {
                    continue;
                }
                let raw_s_mid = (p_mid.x - hw.start().x) * ux + (p_mid.y - hw.start().y) * uy;
                // Clamp so the snapped edge always retains positive overlap with `hw`,
                // and cap sideways pull to `snap_radius`.
                let min_s = -f_len * 0.5 + 50.0_f64.min(f_len * 0.25);
                let max_s = h_len + f_len * 0.5 - 50.0_f64.min(f_len * 0.25);
                let base_s = raw_s_mid.clamp(min_s, max_s);
                let along_pull = (base_s - raw_s_mid).abs();
                if along_pull > snap_radius {
                    continue;
                }

                // Cap corner/endpoint swing from combined translation and rotation.
                let dir = if dot > 0.0 { 1.0 } else { -1.0 };
                let half_h = hw.thickness_mm * 0.5;
                let target_mid = Point::new(
                    hw.start().x + ux * base_s + face_nx * half_h,
                    hw.start().y + uy * base_s + face_ny * half_h,
                );
                let target_p0 = Point::new(
                    target_mid.x - dir * ux * (f_len * 0.5),
                    target_mid.y - dir * uy * (f_len * 0.5),
                );
                let target_p1 = Point::new(
                    target_mid.x + dir * ux * (f_len * 0.5),
                    target_mid.y + dir * uy * (f_len * 0.5),
                );
                let max_edge_pull = p0.distance_to(target_p0).max(p1.distance_to(target_p1));
                if max_edge_pull > snap_radius * 1.5 {
                    continue;
                }

                let raw_ov =
                    (raw_s_mid + f_len * 0.5).min(h_len) - (raw_s_mid - f_len * 0.5).max(0.0);
                let ov_ratio = (raw_ov.max(0.0) / f_len.min(h_len).max(1.0)).clamp(0.0, 1.0);
                let angle_deg = dot.abs().clamp(0.0, 1.0).acos().to_degrees();
                let pose_move = (face_err * face_err + along_pull * along_pull).sqrt();
                let score =
                    pose_move + 0.2 * max_edge_pull + angle_deg * 4.0 + (1.0 - ov_ratio) * 60.0;

                // Compute physical flush-corner detents from actual joined walls extending
                // onto `side` (0.0 at bare open ends).
                let start_setback =
                    corner_face_setback_mm(doc, hw, domowik_format::Role::Start, side);
                let end_setback = corner_face_setback_mm(doc, hw, domowik_format::Role::End, side);
                let detents = [
                    start_setback + f_len * 0.5,
                    h_len - end_setback - f_len * 0.5,
                    h_len * 0.5,
                ];
                let detented_mode = detents
                    .into_iter()
                    .map(|target| ((base_s - target).abs(), target))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .and_then(|(best_dist, best_s)| {
                        let clamped = best_s.clamp(min_s, max_s);
                        if best_dist > INTERACTIVE_CORNER_DETENT_MM
                            || (clamped - base_s).abs() <= 1e-3
                            || (clamped - raw_s_mid).abs() > snap_radius
                        {
                            return None;
                        }
                        let d_mid = Point::new(
                            hw.start().x + ux * clamped + face_nx * half_h,
                            hw.start().y + uy * clamped + face_ny * half_h,
                        );
                        let d_p0 = Point::new(
                            d_mid.x - dir * ux * (f_len * 0.5),
                            d_mid.y - dir * uy * (f_len * 0.5),
                        );
                        let d_p1 = Point::new(
                            d_mid.x + dir * ux * (f_len * 0.5),
                            d_mid.y + dir * uy * (f_len * 0.5),
                        );
                        let d_edge_pull = p0.distance_to(d_p0).max(p1.distance_to(d_p1));
                        if d_edge_pull > snap_radius * 1.5 {
                            return None;
                        }
                        Some(RoomPlacementMode::AttachWall {
                            fragment_wall_index: i,
                            host_wall_id: hw.id,
                            host_side: Some(side),
                            align: WallAlign::Center,
                            slide_mm: clamped - h_len * 0.5,
                        })
                    });

                let base_mode = RoomPlacementMode::AttachWall {
                    fragment_wall_index: i,
                    host_wall_id: hw.id,
                    host_side: Some(side),
                    align: WallAlign::Center,
                    slide_mm: base_s - h_len * 0.5,
                };

                wall_candidates.push((score, i, hw.id, detented_mode, base_mode));
            }
        }
        wall_candidates.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        for (_, _, _, detented_mode, base_mode) in
            wall_candidates.into_iter().take(MAX_SNAP_CANDIDATES_TRIED)
        {
            if let Some(d_mode) = detented_mode {
                match eval_candidate(&d_mode) {
                    Ok(report) => {
                        let ring: Vec<Point> =
                            report.clear_ring_mm.iter().map(|&p| p.into()).collect();
                        let ghost_openings =
                            build_ghost_openings(doc, &ring, fragment, Some(&report));
                        let discrepancies = report.loop_closure_discrepancies.clone();
                        return Ok(RoomPreviewResponse {
                            valid: true,
                            snapped_to: RoomSnapKind::Wall,
                            resolved_placement: d_mode,
                            clear_ring_mm: report.clear_ring_mm.clone(),
                            ghost_openings,
                            report: Some(report),
                            error: None,
                            snap_warning: None,
                            loop_closure_discrepancies: discrepancies,
                        });
                    }
                    Err(err) => {
                        if best_rejected_snap_error.is_none() {
                            best_rejected_snap_error = Some(err);
                        }
                    }
                }
            }
            match eval_candidate(&base_mode) {
                Ok(report) => {
                    let ring: Vec<Point> = report.clear_ring_mm.iter().map(|&p| p.into()).collect();
                    let ghost_openings = build_ghost_openings(doc, &ring, fragment, Some(&report));
                    let discrepancies = report.loop_closure_discrepancies.clone();
                    return Ok(RoomPreviewResponse {
                        valid: true,
                        snapped_to: RoomSnapKind::Wall,
                        resolved_placement: base_mode,
                        clear_ring_mm: report.clear_ring_mm.clone(),
                        ghost_openings,
                        report: Some(report),
                        error: None,
                        snap_warning: None,
                        loop_closure_discrepancies: discrepancies,
                    });
                }
                Err(err) => {
                    if best_rejected_snap_error.is_none() {
                        best_rejected_snap_error = Some(err);
                    }
                }
            }
        }
    }

    // Fallback: evaluate free pose directly at the cursor.
    match eval_candidate(&free_mode) {
        Ok(report) => {
            let ring: Vec<Point> = report.clear_ring_mm.iter().map(|&p| p.into()).collect();
            let ghost_openings = build_ghost_openings(doc, &ring, fragment, Some(&report));
            let discrepancies = report.loop_closure_discrepancies.clone();
            Ok(RoomPreviewResponse {
                valid: true,
                snapped_to: RoomSnapKind::None,
                resolved_placement: free_mode,
                clear_ring_mm: report.clear_ring_mm.clone(),
                ghost_openings,
                report: Some(report),
                error: None,
                snap_warning: best_rejected_snap_error,
                loop_closure_discrepancies: discrepancies,
            })
        }
        Err(err) => {
            let ghost_openings = build_ghost_openings(doc, &free_ring, fragment, None);
            let discrepancies = detect_loop_closure_discrepancies(
                doc,
                level_id,
                &before_rooms,
                fragment,
                &free_ring,
                &[],
            );
            Ok(RoomPreviewResponse {
                valid: false,
                snapped_to: RoomSnapKind::None,
                resolved_placement: free_mode,
                clear_ring_mm: free_ring.into_iter().map(Into::into).collect(),
                ghost_openings,
                report: None,
                error: Some(best_rejected_snap_error.unwrap_or(err)),
                snap_warning: None,
                loop_closure_discrepancies: discrepancies,
            })
        }
    }
}

fn adjacent_room_name_for_wall(
    doc: &Document,
    before_rooms: &rooms::LevelRooms,
    wall: &Wall,
    preferred_side: Side,
) -> Option<String> {
    let (ux, uy, w_len) = unit_vec(wall.start(), wall.end())?;
    let mid = Point::new(
        wall.start().x + ux * (w_len * 0.5),
        wall.start().y + uy * (w_len * 0.5),
    );
    let probe_dist = wall.thickness_mm * 0.5 + 80.0;
    let sides = match preferred_side {
        Side::Left => [Side::Right, Side::Left],
        Side::Right => [Side::Left, Side::Right],
    };
    for s in sides {
        let (nx, ny) = match s {
            Side::Left => (-uy, ux),
            Side::Right => (uy, -ux),
        };
        let pt = Point::new(mid.x + nx * probe_dist, mid.y + ny * probe_dist);
        if let Some(face_idx) = find_containing_face(&before_rooms.faces, pt) {
            if let Some(rec_id) = before_rooms.effective_record(face_idx) {
                if let Some(name) = doc
                    .room_record(rec_id)
                    .and_then(|r| r.name.as_deref())
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                {
                    return Some(name.to_owned());
                }
            }
            return Some("Room".to_owned());
        }
    }
    None
}

/// Detects near-miss wall and doorway loop-closure discrepancies (`1..250 mm` gap
/// or `0.25°..3.0°` heading mismatch) against existing walls on `level_id`.
///
/// Pure read-only diagnostic; never modifies or warps any geometry.
pub fn detect_loop_closure_discrepancies(
    doc: &Document,
    level_id: Uuid,
    before_rooms: &rooms::LevelRooms,
    fragment: &RoomFragment,
    ring: &[Point],
    reused_host_wall_ids: &[Uuid],
) -> Vec<LoopClosureDiscrepancy> {
    let n = ring.len();
    if n < 3 || fragment.walls.len() != n {
        return Vec::new();
    }
    let reused: HashSet<Uuid> = reused_host_wall_ids.iter().copied().collect();
    let mut existing_walls: Vec<&Wall> = doc.walls_on_level(level_id).collect();
    existing_walls.sort_by_key(|w| w.id);

    let mut out = Vec::new();
    let mut seen: HashSet<(usize, Uuid)> = HashSet::new();

    for i in 0..n {
        let p0 = ring[i];
        let p1 = ring[(i + 1) % n];
        let Some((tx, ty, _f_len)) = unit_vec(p0, p1) else {
            continue;
        };
        let frag_th = fragment.walls[i].thickness_mm;
        let frag_calibrated = fragment.walls[i]
            .calibrated
            .or(fragment.calibrated)
            .unwrap_or(false);
        let frag_cal = if frag_calibrated {
            CalibrationState::Calibrated
        } else {
            CalibrationState::Estimated
        };

        for &w in &existing_walls {
            if seen.contains(&(i, w.id)) {
                continue;
            }
            let wall_is_reused = reused.contains(&w.id);
            let Some((ux, uy, w_len)) = unit_vec(w.start(), w.end()) else {
                continue;
            };
            let dot = tx * ux + ty * uy;
            let angle_delta_deg = dot.abs().clamp(0.0, 1.0).acos().to_degrees();
            if angle_delta_deg > LOOP_CLOSURE_MAX_ANGLE_DEG {
                continue;
            }
            let s0 = (p0.x - w.start().x) * ux + (p0.y - w.start().y) * uy;
            let s1 = (p1.x - w.start().x) * ux + (p1.y - w.start().y) * uy;
            let s_lo = s0.min(s1);
            let s_hi = s0.max(s1);
            let ov_lo = s_lo.max(0.0);
            let ov_hi = s_hi.min(w_len);
            let overlap = ov_hi - ov_lo;
            if overlap < LOOP_CLOSURE_MIN_OVERLAP_MM {
                continue;
            }

            let side = if dot > 0.0 { Side::Left } else { Side::Right };
            let (face_nx, face_ny) = match side {
                Side::Left => (-uy, ux),
                Side::Right => (uy, -ux),
            };
            let half_w = w.thickness_mm * 0.5;
            let ds = s1 - s0;
            let alpha_lo = if ds.abs() > 1e-9 {
                ((ov_lo - s0) / ds).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let alpha_hi = if ds.abs() > 1e-9 {
                ((ov_hi - s0) / ds).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let q_lo = Point::new(
                p0.x + alpha_lo * (p1.x - p0.x),
                p0.y + alpha_lo * (p1.y - p0.y),
            );
            let q_hi = Point::new(
                p0.x + alpha_hi * (p1.x - p0.x),
                p0.y + alpha_hi * (p1.y - p0.y),
            );
            let signed_d = |q: Point| (q.x - w.start().x) * face_nx + (q.y - w.start().y) * face_ny;
            let d_lo = signed_d(q_lo);
            let d_hi = signed_d(q_hi);
            // Distance from the incoming interior face to the host wall's matching face
            // (flush contact has `d == +half_w`, or back-to-back outer face contact has
            // `d - frag_th == +half_w` when leaving a double wall).
            let flush_gap = (d_lo - half_w).abs().max((d_hi - half_w).abs());
            let outer_gap = ((d_lo - frag_th) - half_w)
                .abs()
                .max(((d_hi - frag_th) - half_w).abs());
            let face_gap_mm = flush_gap.min(outer_gap);
            if face_gap_mm > LOOP_CLOSURE_MAX_GAP_MM {
                continue;
            }

            let is_gap_near_miss = !wall_is_reused
                && face_gap_mm > FACE_MATCH_TOL_MM
                && face_gap_mm <= LOOP_CLOSURE_MAX_GAP_MM;
            let is_angle_near_miss = !wall_is_reused
                && face_gap_mm <= LOOP_CLOSURE_MAX_GAP_MM
                && angle_delta_deg > ANGLE_MATCH_TOL_DEG;

            // Compare compatible incoming and host apertures (same kind + positive vertical
            // overlap) so doorways only pair with doorways, windows only pair with windows,
            // and along-wall jamb shifts on flush shared walls are also reported.
            let mut matched_opening: Option<(&Opening, f64, f64)> = None;
            let host_openings: Vec<&Opening> = doc
                .openings
                .iter()
                .filter(|o| o.host_wall_id == w.id)
                .collect();
            for fop in fragment.openings.iter().filter(|o| o.wall_index == i) {
                let fj0 = Point::new(p0.x + tx * fop.near_jamb_mm, p0.y + ty * fop.near_jamb_mm);
                let fj1 = Point::new(
                    p0.x + tx * (fop.near_jamb_mm + fop.width_mm),
                    p0.y + ty * (fop.near_jamb_mm + fop.width_mm),
                );
                let sf0 = (fj0.x - w.start().x) * ux + (fj0.y - w.start().y) * uy;
                let sf1 = (fj1.x - w.start().x) * ux + (fj1.y - w.start().y) * uy;
                let f_lo = sf0.min(sf1);
                let f_hi = sf0.max(sf1);
                let f_top = fop.sill_mm + fop.height_mm;

                let best_host = host_openings
                    .iter()
                    .copied()
                    .filter(|hop| {
                        if hop.kind != fop.kind {
                            return false;
                        }
                        // A partial-depth recess on the opposite face of a host wall does not
                        // pierce through to the incoming room's side.
                        if hop.depth_mm < w.thickness_mm && hop.side != side {
                            return false;
                        }
                        let h_top = hop.sill_mm + hop.height_mm;
                        if f_top.min(h_top) <= fop.sill_mm.max(hop.sill_mm) {
                            return false;
                        }
                        let hc = hop.u * w_len;
                        let h_lo = hc - hop.width_mm * 0.5;
                        let h_hi = hc + hop.width_mm * 0.5;
                        // Require strictly positive horizontal overlap so horizontally
                        // disjoint narrow apertures are never falsely paired.
                        let h_ov = f_hi.min(h_hi) - f_lo.max(h_lo);
                        if h_ov <= 0.0 {
                            return false;
                        }
                        let along_jamb = (f_lo - h_lo).abs().max((f_hi - h_hi).abs());
                        along_jamb <= LOOP_CLOSURE_MAX_GAP_MM
                    })
                    .min_by(|a, b| {
                        let jamb = |hop: &Opening| {
                            let hc = hop.u * w_len;
                            let h_lo = hc - hop.width_mm * 0.5;
                            let h_hi = hc + hop.width_mm * 0.5;
                            (f_lo - h_lo).abs().max((f_hi - h_hi).abs())
                        };
                        jamb(a).total_cmp(&jamb(b)).then_with(|| a.id.cmp(&b.id))
                    });

                if let Some(hop) = best_host {
                    let hc = hop.u * w_len;
                    let h_lo = hc - hop.width_mm * 0.5;
                    let h_hi = hc + hop.width_mm * 0.5;
                    let along_jamb_mm = (f_lo - h_lo).abs().max((f_hi - h_hi).abs());
                    let is_aperture_near_miss = is_gap_near_miss
                        || is_angle_near_miss
                        || (along_jamb_mm > FACE_MATCH_TOL_MM
                            && along_jamb_mm <= LOOP_CLOSURE_MAX_GAP_MM);
                    if !is_aperture_near_miss {
                        continue;
                    }
                    let combined_mm = if wall_is_reused || face_gap_mm <= FACE_MATCH_TOL_MM {
                        along_jamb_mm
                    } else {
                        face_gap_mm.hypot(along_jamb_mm)
                    };
                    let replace = match matched_opening {
                        None => true,
                        Some((prev_hop, _, prev_comb)) => {
                            combined_mm > prev_comb
                                || ((combined_mm - prev_comb).abs() <= 1e-9 && hop.id < prev_hop.id)
                        }
                    };
                    if replace {
                        matched_opening = Some((hop, along_jamb_mm, combined_mm));
                    }
                }
            }

            if matched_opening.is_none() && !is_gap_near_miss && !is_angle_near_miss {
                continue;
            }

            let host_room_name = adjacent_room_name_for_wall(doc, before_rooms, w, side);
            let host_calibrated = w
                .unknown
                .get("calibrated")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let host_cal = if host_calibrated {
                CalibrationState::Calibrated
            } else {
                CalibrationState::Estimated
            };

            let target_label = host_room_name.as_deref().unwrap_or("adjacent room");
            let frag_name = fragment
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("this room");
            let angle_note = if angle_delta_deg > ANGLE_MATCH_TOL_DEG {
                format!(" ({angle_delta_deg:.1}°)")
            } else {
                String::new()
            };

            let (host_opening_id, gap_mm, jamb_delta_mm, summary) = if let Some((
                hop,
                along_jamb_mm,
                combined_mm,
            )) = matched_opening
            {
                let subject = match hop.kind {
                    OpeningKind::Door => "This doorway",
                    OpeningKind::Window => "This window",
                };
                let jamb_opt = (along_jamb_mm > FACE_MATCH_TOL_MM).then_some(along_jamb_mm);
                let detail = if wall_is_reused || face_gap_mm <= FACE_MATCH_TOL_MM {
                    format!(
                            "{subject} is shifted {:.0} mm along the shared wall with {target_label}{angle_note}. \
                             Review {frag_name} width or place with a small gap to adjust manually.",
                            along_jamb_mm
                        )
                } else if along_jamb_mm > FACE_MATCH_TOL_MM {
                    format!(
                            "{subject} misses {target_label} by {:.0} mm ({:.0} mm wall gap, {:.0} mm jamb shift){angle_note}. \
                             Review {frag_name} width or place with a small gap to adjust manually.",
                            combined_mm, face_gap_mm, along_jamb_mm
                        )
                } else {
                    format!(
                            "{subject} misses {target_label} by {:.0} mm{angle_note}. \
                             Review {frag_name} width or place with a small gap to adjust manually.",
                            combined_mm
                        )
                };
                (Some(hop.id), combined_mm, jamb_opt, detail)
            } else {
                let subject = format!("Wall {}", i + 1);
                let detail = format!(
                    "{subject} misses {target_label} by {:.0} mm{angle_note}. \
                         Review {frag_name} width or place with a small gap to adjust manually.",
                    face_gap_mm
                );
                (None, face_gap_mm, None, detail)
            };

            seen.insert((i, w.id));
            out.push(LoopClosureDiscrepancy {
                fragment_wall_index: i,
                host_wall_id: w.id,
                host_opening_id,
                host_room_name,
                gap_mm,
                jamb_delta_mm,
                angle_delta_deg,
                fragment_calibration: frag_cal,
                host_calibration: host_cal,
                summary,
            });
        }
    }

    out.sort_by(|a, b| {
        a.gap_mm
            .total_cmp(&b.gap_mm)
            .then_with(|| a.fragment_wall_index.cmp(&b.fragment_wall_index))
            .then_with(|| a.host_wall_id.cmp(&b.host_wall_id))
    });
    out
}

/// Fast physical aperture prefilter for interactive opening snap candidates.
/// Matches the admission rules of `check_same_physical_opening` when centers align,
/// so incompatible openings cannot crowd out compatible candidates in the top-N cap.
fn openings_physically_compatible_for_snap(
    fop: &FragmentOpening,
    hop: &Opening,
    hw: &Wall,
    incoming_side: Side,
) -> bool {
    if hop.kind != fop.kind {
        return false;
    }
    if hop.depth_mm < hw.thickness_mm - 0.5 && hop.side != incoming_side {
        return false;
    }
    let half_w_diff = (fop.width_mm - hop.width_mm).abs() * 0.5;
    let max_w = fop.width_mm.max(hop.width_mm);
    let min_w = fop.width_mm.min(hop.width_mm);
    let jamb_tol = MAX_OPENING_JAMB_RESIDUAL_MM.min(0.25 * max_w);
    let h_iou = if max_w > 0.0 { min_w / max_w } else { 0.0 };
    if half_w_diff > jamb_tol || h_iou < MIN_OPENING_HORIZ_IOU {
        return false;
    }
    let f_top = fop.sill_mm + fop.height_mm;
    let h_top = hop.sill_mm + hop.height_mm;
    let v_ov = f_top.min(h_top) - fop.sill_mm.max(hop.sill_mm);
    let v_union = f_top.max(h_top) - fop.sill_mm.min(hop.sill_mm);
    let v_iou = if v_union > 0.0 { v_ov / v_union } else { 0.0 };
    let sill_diff = (fop.sill_mm - hop.sill_mm).abs();
    let head_diff = (f_top - h_top).abs();
    v_ov > 0.0
        && sill_diff <= MAX_OPENING_VERT_RESIDUAL_MM
        && head_diff <= MAX_OPENING_VERT_RESIDUAL_MM
        && v_iou >= MIN_OPENING_VERT_IOU
}

/// Interior-face setback along `host` at `role` caused by joined walls extending
/// onto `side` of `host`. Returns `0.0` at a bare open end or when joined walls
/// only lie on the opposite side.
fn corner_face_setback_mm(
    doc: &Document,
    host: &Wall,
    role: domowik_format::Role,
    side: Side,
) -> f64 {
    let Some((ux, uy, _)) = unit_vec(host.start(), host.end()) else {
        return 0.0;
    };
    let (face_nx, face_ny) = match side {
        Side::Left => (-uy, ux),
        Side::Right => (uy, -ux),
    };
    let member = domowik_format::JoinMember::new(host.id, role);
    let mut best = 0.0_f64;
    for join in &doc.joins {
        if !join.contains(member) {
            continue;
        }
        for other in &join.members {
            if other.wall_id == host.id {
                continue;
            }
            let Some(ow) = doc.wall(other.wall_id) else {
                continue;
            };
            let Some((ox_raw, oy_raw, _)) = unit_vec(ow.start(), ow.end()) else {
                continue;
            };
            // Outgoing direction of `other` away from the join.
            let (ox, oy) = match other.role {
                domowik_format::Role::Start => (ox_raw, oy_raw),
                domowik_format::Role::End => (-ox_raw, -oy_raw),
            };
            // Only walls extending onto the incoming room's `side` create an
            // interior clear-face setback on this side of `host`.
            if ox * face_nx + oy * face_ny <= 0.1 {
                continue;
            }
            let sin_theta = (ux * oy - uy * ox).abs();
            if sin_theta > 0.2 {
                let setback = ((ow.thickness_mm * 0.5) / sin_theta).min(ow.thickness_mm * 2.0);
                best = best.max(setback);
            }
        }
    }
    best
}

fn build_ghost_openings(
    doc: &Document,
    clear_ring: &[Point],
    fragment: &RoomFragment,
    report: Option<&RoomPlacementReport>,
) -> Vec<GhostOpening> {
    let n = clear_ring.len();
    let matched: HashMap<usize, (Uuid, f64, f64, f64)> = report
        .map(|r| {
            r.openings
                .iter()
                .filter_map(|o| match *o {
                    OpeningResolution::MatchedExisting {
                        fragment_opening_index,
                        existing_opening_id,
                        start_jamb_residual_mm,
                        end_jamb_residual_mm,
                        width_diff_mm,
                        ..
                    } => Some((
                        fragment_opening_index,
                        (
                            existing_opening_id,
                            start_jamb_residual_mm,
                            end_jamb_residual_mm,
                            width_diff_mm,
                        ),
                    )),
                    OpeningResolution::Created { .. } => None,
                })
                .collect()
        })
        .unwrap_or_default();

    fragment
        .openings
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| {
            if op.wall_index >= n {
                return None;
            }
            let p0 = clear_ring[op.wall_index];
            let p1 = clear_ring[(op.wall_index + 1) % n];
            let (tx, ty, _) = unit_vec(p0, p1)?;

            if let Some(&(existing_id, start_res, end_res, width_diff)) = matched.get(&idx) {
                // Draw the admitted existing aperture's physical endpoints projected
                // onto this clear face rather than the fragment's raw observation.
                if let Some(ex) = doc.openings.iter().find(|o| o.id == existing_id) {
                    if let Some(hw) = doc.wall(ex.host_wall_id) {
                        if let Some((ux, uy, h_len)) = unit_vec(hw.start(), hw.end()) {
                            let c = ex.u * h_len;
                            let lo = c - ex.width_mm * 0.5;
                            let hi = c + ex.width_mm * 0.5;
                            let ex_p0 = Point::new(hw.start().x + ux * lo, hw.start().y + uy * lo);
                            let ex_p1 = Point::new(hw.start().x + ux * hi, hw.start().y + uy * hi);
                            let t0 = (ex_p0.x - p0.x) * tx + (ex_p0.y - p0.y) * ty;
                            let t1 = (ex_p1.x - p0.x) * tx + (ex_p1.y - p0.y) * ty;
                            let (s0, s1) = (t0.min(t1), t0.max(t1));
                            return Some(GhostOpening {
                                fragment_opening_index: idx,
                                kind: ex.kind,
                                start_mm: [p0.x + tx * s0, p0.y + ty * s0],
                                end_mm: [p0.x + tx * s1, p0.y + ty * s1],
                                matched_existing: true,
                                start_jamb_residual_mm: Some(start_res),
                                end_jamb_residual_mm: Some(end_res),
                                width_diff_mm: Some(width_diff),
                            });
                        }
                    }
                }
            }

            let s0 = op.near_jamb_mm;
            let s1 = op.near_jamb_mm + op.width_mm;
            Some(GhostOpening {
                fragment_opening_index: idx,
                kind: op.kind,
                start_mm: [p0.x + tx * s0, p0.y + ty * s0],
                end_mm: [p0.x + tx * s1, p0.y + ty * s1],
                matched_existing: matched.contains_key(&idx),
                start_jamb_residual_mm: matched.get(&idx).map(|m| m.1),
                end_jamb_residual_mm: matched.get(&idx).map(|m| m.2),
                width_diff_mm: matched.get(&idx).map(|m| m.3),
            })
        })
        .collect()
}

#[cfg(test)]
mod loop_closure_tests {
    use super::*;
    use domowik_format::{Document, Opening, OpeningKind};

    fn rect_frag(
        name: &str,
        w: f64,
        h: f64,
        th: f64,
        calibrated: Option<bool>,
        with_door: bool,
    ) -> RoomFragment {
        RoomFragment {
            schema_version: 1,
            name: Some(name.into()),
            ceiling_height_mm: Some(2600.0),
            vertices_mm: vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
            walls: vec![
                FragmentWall {
                    thickness_mm: th,
                    height_mm: None,
                    exterior: None,
                    interior_color: None,
                    calibrated,
                };
                4
            ],
            openings: if with_door {
                vec![FragmentOpening {
                    kind: OpeningKind::Door,
                    wall_index: 0,
                    near_jamb_mm: 1000.0,
                    width_mm: 900.0,
                    height_mm: 2050.0,
                    sill_mm: 0.0,
                    hinge: None,
                    opens_toward: None,
                    swing_deg: None,
                    mechanism: None,
                    window_sill: None,
                }]
            } else {
                vec![]
            },
            floor_finish: None,
            items: vec![],
            calibrated,
            floor_finish_zones: vec![],
            wall_finish_regions: vec![],
            construction_bodies: vec![],
        }
    }

    #[test]
    fn loop_closure_reports_exact_doorway_gap_and_room_name_without_warping() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;

        // Place Kitchen at origin [0..4000, 0..3000] with 150 mm walls and a south door on y = 0.
        let kitchen = rect_frag("Kitchen", 4000.0, 3000.0, 150.0, Some(true), true);
        let kitchen_edit = place_room_operations(
            &doc,
            &RoomPlacementRequest {
                level_id,
                fragment: kitchen,
                placement: RoomPlacementMode::Free {
                    position_mm: [0.0, 0.0],
                    rotation_deg: 0.0,
                    anchor: PlacementAnchor::Origin,
                },
            },
        )
        .expect("place kitchen");
        for op in &kitchen_edit.operations {
            crate::apply_preview(&mut doc, op);
        }
        assert!(kitchen_edit.report.loop_closure_discrepancies.is_empty());

        // Kitchen was placed with calibrated=Some(true); calibration must persist automatically
        // onto its newly created walls without any manual metadata patching.
        let south_wall_id = doc
            .openings
            .iter()
            .find(|o| o.kind == OpeningKind::Door)
            .map(|o| o.host_wall_id)
            .expect("kitchen door host wall");
        let door_id = doc
            .openings
            .iter()
            .find(|o| o.host_wall_id == south_wall_id)
            .map(|o| o.id)
            .unwrap();

        // Place Hallway rotated 180° directly south of Kitchen, deliberately leaving a 65 mm gap
        // between Kitchen's south exterior face (y = -150) and Hallway's north interior face (y = -215).
        // With Hallway rotated 180° at (4000, -215), edge 0 runs (4000, -215) -> (0, -215), so
        // near_jamb_mm = 2100 puts Hallway's 900 mm door at x in [1000, 1900], directly opposite
        // Kitchen's south door at x in [1000, 1900]!
        let mut hallway = rect_frag("Hallway", 4000.0, 2000.0, 150.0, Some(false), true);
        hallway.openings[0].near_jamb_mm = 2100.0;
        let req = InteractiveRoomPreviewRequest {
            level_id,
            fragment: hallway,
            placement: Some(RoomPlacementMode::Free {
                position_mm: [4000.0, -215.0],
                rotation_deg: 180.0,
                anchor: PlacementAnchor::Origin,
            }),
            cursor_mm: None,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
            snap: false,
            snap_radius_mm: 500.0,
        };
        let preview =
            preview_room_placement_interactive(&doc, &req, |_| Ok(())).expect("preview ok");
        assert!(
            !preview.loop_closure_discrepancies.is_empty(),
            "expected loop closure discrepancy for 65 mm doorway gap"
        );
        let disc = &preview.loop_closure_discrepancies[0];
        assert_eq!(disc.host_wall_id, south_wall_id);
        assert_eq!(disc.host_opening_id, Some(door_id));
        assert_eq!(disc.host_room_name.as_deref(), Some("Kitchen"));
        assert!((disc.gap_mm - 65.0).abs() < 1.0, "gap_mm={}", disc.gap_mm);
        assert!(disc.jamb_delta_mm.is_none());
        assert!(disc.angle_delta_deg < 0.01);
        assert_eq!(disc.fragment_calibration, CalibrationState::Estimated);
        assert_eq!(disc.host_calibration, CalibrationState::Calibrated);
        assert!(disc
            .summary
            .contains("This doorway misses Kitchen by 65 mm"));

        // Flush shared wall with a 45 mm along-wall doorway jamb shift must also be detected!
        let mut hallway_shifted = rect_frag("Hallway", 4000.0, 2000.0, 150.0, Some(false), true);
        hallway_shifted.openings[0].near_jamb_mm = 2055.0; // x in [1045, 1945], shifted +45 mm along wall
        let flush_req = InteractiveRoomPreviewRequest {
            level_id,
            fragment: hallway_shifted,
            placement: Some(RoomPlacementMode::Free {
                position_mm: [4000.0, -150.0],
                rotation_deg: 180.0,
                anchor: PlacementAnchor::Origin,
            }),
            cursor_mm: None,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
            snap: false,
            snap_radius_mm: 500.0,
        };
        let flush_preview = preview_room_placement_interactive(&doc, &flush_req, |_| Ok(()))
            .expect("flush preview");
        assert!(flush_preview.valid);
        let flush_disc = flush_preview
            .loop_closure_discrepancies
            .first()
            .expect("expected 45 mm along-wall doorway discrepancy on flush shared wall");
        assert_eq!(flush_disc.host_opening_id, Some(door_id));
        assert!((flush_disc.gap_mm - 45.0).abs() < 1.0);
        assert!((flush_disc.jamb_delta_mm.unwrap() - 45.0).abs() < 1.0);
        assert!(flush_disc.summary.contains("This doorway is shifted 45 mm"));

        // Incoming solid wall (no opening) near a host wall with a window must NOT label the window
        // as "This doorway"; it must emit a wall-only diagnostic with host_opening_id == None.
        let mut study_doc = Document::with_ground_floor();
        let study_lvl = study_doc.levels[0].id;
        let mut study = rect_frag("Study", 4000.0, 3000.0, 150.0, Some(true), false);
        study.openings.push(FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 0,
            near_jamb_mm: 1000.0,
            width_mm: 1200.0,
            height_mm: 1200.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        });
        let study_edit = place_room_operations(
            &study_doc,
            &RoomPlacementRequest {
                level_id: study_lvl,
                fragment: study,
                placement: RoomPlacementMode::Free {
                    position_mm: [0.0, 0.0],
                    rotation_deg: 0.0,
                    anchor: PlacementAnchor::Origin,
                },
            },
        )
        .expect("place study");
        for op in &study_edit.operations {
            crate::apply_preview(&mut study_doc, op);
        }
        let plain_room = rect_frag("Porch", 4000.0, 2000.0, 150.0, Some(false), false);
        let plain_preview = preview_room_placement_interactive(
            &study_doc,
            &InteractiveRoomPreviewRequest {
                level_id: study_lvl,
                fragment: plain_room,
                placement: Some(RoomPlacementMode::Free {
                    position_mm: [4000.0, -215.0],
                    rotation_deg: 180.0,
                    anchor: PlacementAnchor::Origin,
                }),
                cursor_mm: None,
                rotation_deg: 0.0,
                anchor: PlacementAnchor::Origin,
                snap: false,
                snap_radius_mm: 500.0,
            },
            |_| Ok(()),
        )
        .expect("plain preview");
        let plain_disc = plain_preview
            .loop_closure_discrepancies
            .first()
            .expect("expected wall-only discrepancy");
        assert_eq!(plain_disc.host_opening_id, None);
        assert!(plain_disc.summary.starts_with("Wall 1 misses Study"));
        assert!(!plain_disc.summary.contains("doorway"));

        // Matching incoming window against host window reports "This window".
        let mut patio = rect_frag("Patio", 4000.0, 2000.0, 150.0, Some(false), false);
        patio.openings.push(FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 0,
            near_jamb_mm: 1800.0,
            width_mm: 1200.0,
            height_mm: 1200.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        });
        let win_preview = preview_room_placement_interactive(
            &study_doc,
            &InteractiveRoomPreviewRequest {
                level_id: study_lvl,
                fragment: patio,
                placement: Some(RoomPlacementMode::Free {
                    position_mm: [4000.0, -215.0],
                    rotation_deg: 180.0,
                    anchor: PlacementAnchor::Origin,
                }),
                cursor_mm: None,
                rotation_deg: 0.0,
                anchor: PlacementAnchor::Origin,
                snap: false,
                snap_radius_mm: 500.0,
            },
            |_| Ok(()),
        )
        .expect("window preview");
        let win_disc = win_preview
            .loop_closure_discrepancies
            .first()
            .expect("expected window discrepancy");
        assert!(win_disc.host_opening_id.is_some());
        assert!(win_disc.summary.starts_with("This window misses Study"));

        // Horizontally disjoint narrow windows (200 mm wide, 220 mm center-to-center -> 0 overlap)
        // must NOT pair as a window discrepancy; fall back to wall-only diagnostic.
        let mut narrow_doc = Document::with_ground_floor();
        let narrow_lvl = narrow_doc.levels[0].id;
        let mut host_narrow = rect_frag("Atelier", 4000.0, 3000.0, 150.0, Some(true), false);
        host_narrow.openings.push(FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 0,
            near_jamb_mm: 1000.0, // x in [1000, 1200]
            width_mm: 200.0,
            height_mm: 1000.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        });
        let host_narrow_edit = place_room_operations(
            &narrow_doc,
            &RoomPlacementRequest {
                level_id: narrow_lvl,
                fragment: host_narrow,
                placement: RoomPlacementMode::Free {
                    position_mm: [0.0, 0.0],
                    rotation_deg: 0.0,
                    anchor: PlacementAnchor::Origin,
                },
            },
        )
        .expect("place atelier");
        for op in &host_narrow_edit.operations {
            crate::apply_preview(&mut narrow_doc, op);
        }
        // Incoming rotated 180° at (4000, -215): near_jamb_mm=2580 -> x in [1220, 1420], disjoint from [1000, 1200].
        let mut disjoint_win = rect_frag("Sunroom", 4000.0, 2000.0, 150.0, Some(false), false);
        disjoint_win.openings.push(FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 0,
            near_jamb_mm: 2580.0,
            width_mm: 200.0,
            height_mm: 1000.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        });
        let disjoint_prev = preview_room_placement_interactive(
            &narrow_doc,
            &InteractiveRoomPreviewRequest {
                level_id: narrow_lvl,
                fragment: disjoint_win,
                placement: Some(RoomPlacementMode::Free {
                    position_mm: [4000.0, -215.0],
                    rotation_deg: 180.0,
                    anchor: PlacementAnchor::Origin,
                }),
                cursor_mm: None,
                rotation_deg: 0.0,
                anchor: PlacementAnchor::Origin,
                snap: false,
                snap_radius_mm: 500.0,
            },
            |_| Ok(()),
        )
        .expect("disjoint preview");
        let disjoint_disc = disjoint_prev
            .loop_closure_discrepancies
            .first()
            .expect("expected wall-only discrepancy for disjoint narrow windows");
        assert_eq!(disjoint_disc.host_opening_id, None);
        assert!(disjoint_disc.summary.starts_with("Wall 1 misses Atelier"));

        // Opposite-face partial-depth recess must also NOT pair with an incoming opening.
        let mut recess_doc = study_doc.clone();
        recess_doc.openings[0].depth_mm = 70.0; // partial depth (< 150 mm wall thickness)
        recess_doc.openings[0].side = Side::Left; // faces into Study (north), away from Patio (south/Right)
        let mut patio_recess = rect_frag("Patio", 4000.0, 2000.0, 150.0, Some(false), false);
        patio_recess.openings.push(FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 0,
            near_jamb_mm: 1800.0,
            width_mm: 1200.0,
            height_mm: 1200.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        });
        let recess_prev = preview_room_placement_interactive(
            &recess_doc,
            &InteractiveRoomPreviewRequest {
                level_id: study_lvl,
                fragment: patio_recess,
                placement: Some(RoomPlacementMode::Free {
                    position_mm: [4000.0, -215.0],
                    rotation_deg: 180.0,
                    anchor: PlacementAnchor::Origin,
                }),
                cursor_mm: None,
                rotation_deg: 0.0,
                anchor: PlacementAnchor::Origin,
                snap: false,
                snap_radius_mm: 500.0,
            },
            |_| Ok(()),
        )
        .expect("recess preview");
        let recess_disc = recess_prev
            .loop_closure_discrepancies
            .first()
            .expect("expected wall-only discrepancy for opposite-face recess");
        assert_eq!(recess_disc.host_opening_id, None);
        assert!(recess_disc.summary.starts_with("Wall 1 misses Study"));
    }

    #[test]
    fn loop_closure_reports_angle_mismatch_on_rejected_wall_contact() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let kitchen = rect_frag("Kitchen", 4000.0, 3000.0, 150.0, None, false);
        let kitchen_edit = place_room_operations(
            &doc,
            &RoomPlacementRequest {
                level_id,
                fragment: kitchen,
                placement: RoomPlacementMode::Free {
                    position_mm: [0.0, 0.0],
                    rotation_deg: 0.0,
                    anchor: PlacementAnchor::Origin,
                },
            },
        )
        .expect("place kitchen");
        for op in &kitchen_edit.operations {
            crate::apply_preview(&mut doc, op);
        }

        // Slightly tilted 1.5° adjacent room overlapping Kitchen's south wall -> refused with
        // structured LoopClosureDiscrepancy naming the 1.5° heading mismatch.
        let hall = rect_frag("Hallway", 4000.0, 2000.0, 150.0, None, false);
        let req = InteractiveRoomPreviewRequest {
            level_id,
            fragment: hall,
            placement: Some(RoomPlacementMode::Free {
                position_mm: [4000.0, -140.0],
                rotation_deg: 181.5,
                anchor: PlacementAnchor::Origin,
            }),
            cursor_mm: None,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
            snap: false,
            snap_radius_mm: 500.0,
        };
        let preview =
            preview_room_placement_interactive(&doc, &req, |_| Ok(())).expect("preview ok");
        assert!(!preview.valid);
        assert!(
            preview
                .loop_closure_discrepancies
                .iter()
                .any(|d| (d.angle_delta_deg - 1.5).abs() < 0.05),
            "expected ~1.5 deg angle mismatch discrepancy, got {:?}",
            preview.loop_closure_discrepancies
        );
    }

    #[test]
    fn exact_doorway_snap_emits_zero_loop_closure_discrepancies() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let kitchen = rect_frag("Kitchen", 4000.0, 3000.0, 150.0, None, true);
        let kitchen_edit = place_room_operations(
            &doc,
            &RoomPlacementRequest {
                level_id,
                fragment: kitchen,
                placement: RoomPlacementMode::Free {
                    position_mm: [0.0, 0.0],
                    rotation_deg: 0.0,
                    anchor: PlacementAnchor::Origin,
                },
            },
        )
        .expect("place kitchen");
        for op in &kitchen_edit.operations {
            crate::apply_preview(&mut doc, op);
        }
        let door_id = doc
            .openings
            .iter()
            .find(|o: &&Opening| o.kind == OpeningKind::Door)
            .map(|o| o.id)
            .unwrap();
        let hall = rect_frag("Hallway", 4000.0, 2000.0, 150.0, None, true);
        let hall_edit = place_room_operations(
            &doc,
            &RoomPlacementRequest {
                level_id,
                fragment: hall,
                placement: RoomPlacementMode::AttachOpening {
                    fragment_opening_index: 0,
                    host_opening_id: door_id,
                    host_side: None,
                },
            },
        )
        .expect("exact doorway attach");
        assert!(hall_edit.report.loop_closure_discrepancies.is_empty());
    }

    #[test]
    fn resolve_parametric_fragment_item_maps_exact_kitchen_v2_ids_and_respects_placement_and_bounds(
    ) {
        use domowik_format::{KitchenCabinetVariant, ParametricKind};

        let make_floor = |cat: Option<&str>, digest: Option<&str>, dims: [f64; 3]| FragmentItem {
            id: None,
            name: "Item".into(),
            role: None,
            catalog_id: cat.map(str::to_owned),
            digest: digest.map(str::to_owned),
            dimensions_mm: dims,
            material_colors: None,
            parametric: None,
            supported_by: None,
            presentation: None,
            placement: FragmentItemPlacement::Floor {
                position_mm: [1200.0, 1200.0],
                rotation_deg: 0.0,
                elevation_mm: 0.0,
            },
        };

        let private_digest = format!("sha256:{}", "a".repeat(64));

        for (slug, dims, expected_variant) in [
            (
                "kitchen-base-cabinet",
                [610.0, 600.0, 900.0],
                KitchenCabinetVariant::Base,
            ),
            (
                "kitchen-wall-cabinet",
                [820.0, 355.0, 710.0],
                KitchenCabinetVariant::Upper,
            ),
            (
                "pantry-cabinet",
                [600.0, 600.0, 2100.0],
                KitchenCabinetVariant::Tall,
            ),
            (
                "sink-cabinet",
                [900.0, 600.0, 900.0],
                KitchenCabinetVariant::SinkBase,
            ),
            (
                "kitchen-island",
                [1650.0, 820.0, 900.0],
                KitchenCabinetVariant::Island,
            ),
        ] {
            let item = make_floor(Some(slug), None, dims);
            let spec = resolve_parametric_fragment_item(&item)
                .unwrap_or_else(|| panic!("expected {slug} to resolve"));
            assert_eq!(spec.archetype_id(), "kitchen-cabinet");
            assert_eq!(spec.dimensions_mm(), dims);
            let ParametricKind::KitchenCabinet(kc) = spec.kind else {
                panic!("expected KitchenCabinet");
            };
            assert_eq!(kc.variant, expected_variant);
        }

        // Wall-hosted kitchen-wall-cabinet converts cleanly; ceiling and floorSurface reject.
        let wall_upper = FragmentItem {
            id: None,
            name: "Upper".into(),
            role: None,
            catalog_id: Some("kitchen-wall-cabinet".into()),
            digest: None,
            dimensions_mm: [800.0, 350.0, 700.0],
            material_colors: None,
            parametric: None,
            supported_by: None,
            presentation: None,
            placement: FragmentItemPlacement::Wall {
                wall_index: 0,
                along_wall_mm: 1000.0,
                elevation_mm: 1450.0,
                inset_mm: 0.0,
            },
        };
        assert!(resolve_parametric_fragment_item(&wall_upper).is_some());

        let mut ceiling_upper = wall_upper.clone();
        ceiling_upper.placement = FragmentItemPlacement::Ceiling {
            position_mm: [1200.0, 1200.0],
            rotation_deg: 0.0,
            drop_mm: 0.0,
        };
        assert!(resolve_parametric_fragment_item(&ceiling_upper).is_none());

        let mut surface_base =
            make_floor(Some("kitchen-base-cabinet"), None, [600.0, 600.0, 900.0]);
        surface_base.placement = FragmentItemPlacement::FloorSurface {
            position_mm: [1200.0, 1200.0],
            rotation_deg: 0.0,
            thickness_mm: 10.0,
        };
        assert!(resolve_parametric_fragment_item(&surface_base).is_none());

        // Ambiguous catalogId ("kitchen-upper-cabinet") + private digest MUST NOT convert.
        let ambiguous = make_floor(
            Some("kitchen-upper-cabinet"),
            Some(&private_digest),
            [800.0, 350.0, 700.0],
        );
        assert!(resolve_parametric_fragment_item(&ambiguous).is_none());

        // Private digest without catalogId MUST NOT convert.
        let private_only = make_floor(None, Some(&private_digest), [600.0, 600.0, 900.0]);
        assert!(resolve_parametric_fragment_item(&private_only).is_none());

        // Out-of-bounds dimensions MUST NOT clamp or convert.
        let oob = make_floor(
            Some("kitchen-base-cabinet"),
            Some(&private_digest),
            [3000.0, 600.0, 900.0],
        );
        assert!(resolve_parametric_fragment_item(&oob).is_none());

        // With prefer_parametric: false, recognized kitchen items keep their model digest verbatim.
        let doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let mut frag = rect_frag("Kitchen", 4000.0, 3000.0, 150.0, None, false);
        frag.schema_version = ROOM_FRAGMENT_V2_VERSION;
        frag.items.push(make_floor(
            Some("kitchen-base-cabinet"),
            Some(&private_digest),
            [600.0, 600.0, 900.0],
        ));
        let edit_static = place_room_operations_with_options(
            &doc,
            &RoomPlacementRequest {
                level_id,
                fragment: frag,
                placement: RoomPlacementMode::Free {
                    position_mm: [0.0, 0.0],
                    rotation_deg: 0.0,
                    anchor: PlacementAnchor::Origin,
                },
            },
            RoomPlacementOptions {
                prefer_parametric: false,
            },
        )
        .expect("place static");
        let mut projected = doc.clone();
        for op in &edit_static.operations {
            crate::apply_preview(&mut projected, op);
        }
        assert_eq!(projected.asset_instances.len(), 1);
        assert!(!projected.asset_instances[0].is_parametric());
        assert_eq!(
            projected.asset_instances[0].model_digest(),
            Some(private_digest.as_str())
        );
    }
}
