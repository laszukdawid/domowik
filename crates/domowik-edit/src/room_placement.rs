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
use domowik_format::{
    param_along, topology_cell, Document, Entity, Hinge, Opening, OpeningKind, OpeningMechanism,
    Point, RoomRecord, Side, Wall, COORD_BOUND_MM, DIMENSION_CAP_MM,
};
use domowik_geometry::arrangement::{classify_point, Containment};
use domowik_geometry::polygon::{signed_double_area, Polygon};
use domowik_geometry::rooms::{self, RoomStatus};
use domowik_geometry::wall_polygon;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// Current version of the [`RoomFragment`] wire format.
pub const ROOM_FRAGMENT_VERSION: u32 = 1;
/// Upper bound on vertices in one imported room fragment.
pub const MAX_FRAGMENT_VERTICES: usize = 256;
/// Upper bound on openings in one imported room fragment.
pub const MAX_FRAGMENT_OPENINGS: usize = 256;
/// Upper bound on serialized fragment JSON size (256 KiB).
pub const MAX_FRAGMENT_JSON_BYTES: usize = 256 * 1024;

/// Maximum perpendicular distance (mm) from an existing host wall's physical
/// face for an incoming clear edge to be treated as flush with that host.
pub const FACE_MATCH_TOL_MM: f64 = 1.0;
/// Maximum angular deviation (degrees) between an incoming clear edge and a
/// collinear existing host wall.
pub const ANGLE_MATCH_TOL_DEG: f64 = 0.25;
/// Minimum overlap length (mm) along a host axis for an edge to reuse that host.
pub const MIN_HOST_OVERLAP_MM: f64 = 1.0;
/// Minimum clear interior edge length (mm) accepted in a fragment.
pub const MIN_FRAGMENT_EDGE_MM: f64 = 10.0;
/// Minimum clear interior polygon area (mm²) accepted in a fragment.
pub const MIN_FRAGMENT_AREA_MM2: f64 = 1000.0;
/// Snap tolerance (mm) for snapping a computed host cut point onto an existing
/// host wall's endpoint to avoid microscopic split slivers.
const ENDPOINT_SNAP_TOL_MM: f64 = 1.0;
/// Maximum miter offset multiple relative to `max(th_prev, th_next)`.
const MAX_MITER_RATIO: f64 = 12.0;
/// Minimum horizontal overlap ratio (of the narrower opening) to treat an
/// incoming opening as matching an existing opening on a shared partition.
const OPENING_MATCH_OVERLAP_RATIO: f64 = 0.25;

/// A portable, versioned single-room description in clear interior coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomFragment {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional surveyed ceiling height in millimetres. Used to supply wall
    /// height for newly created walls that omit `heightMm`; never modifies
    /// existing host walls or the destination level's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling_height_mm: Option<f64>,
    /// Clear interior polygon vertices in right-handed XY millimetres, CCW.
    pub vertices_mm: Vec<[f64; 2]>,
    /// Per-edge wall specifications, 1:1 with edges `i -> (i + 1) % n`.
    pub walls: Vec<FragmentWall>,
    /// Openings along the clear interior edges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub openings: Vec<FragmentOpening>,
}

/// Per-edge wall metadata in a [`RoomFragment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FragmentWall {
    pub thickness_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_mm: Option<f64>,
    /// Optional input hint only; Domowik `Wall` has no exterior flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exterior: Option<bool>,
}

/// One door or window in a [`RoomFragment`], anchored on clear edge `wall_index`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FragmentOpening {
    pub kind: OpeningKind,
    pub wall_index: usize,
    /// Distance from `vertices_mm[wall_index]` to the near jamb along the
    /// clear interior edge, in millimetres.
    pub near_jamb_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub sill_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hinge: Option<Hinge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens_toward: Option<Side>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swing_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanism: Option<OpeningMechanism>,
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

/// Read-only preview and diagnostic summary of a valid room placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomPlacementReport {
    pub level_id: Uuid,
    pub clear_ring_mm: Vec<[f64; 2]>,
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
    pub warnings: Vec<String>,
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
    #[error("unsupported-fragment-version: expected schemaVersion {expected}, got {got}")]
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
         {host_wall_id} face by {residual_mm:.1} mm"
    )]
    IncompatibleWallContact {
        fragment_wall_index: usize,
        host_wall_id: Uuid,
        residual_mm: f64,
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
    let fragment: RoomFragment = serde_json::from_slice(bytes)
        .map_err(|e| RoomPlacementError::MalformedJson(e.to_string()))?;
    validate_room_fragment(&fragment)?;
    Ok(fragment)
}

/// Validate a [`RoomFragment`]'s version, ring topology, wall specs, and openings.
pub fn validate_room_fragment(fragment: &RoomFragment) -> PlacementResult<()> {
    if fragment.schema_version != ROOM_FRAGMENT_VERSION {
        return Err(RoomPlacementError::UnsupportedVersion {
            expected: ROOM_FRAGMENT_VERSION,
            got: fragment.schema_version,
        });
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

        let lo = op.near_jamb_mm;
        let hi = op.near_jamb_mm + op.width_mm;
        let v_lo = op.sill_mm;
        let v_hi = op.sill_mm + op.height_mm;
        let siblings = by_wall.entry(op.wall_index).or_default();
        for other in siblings.iter() {
            let h_ov = lo.max(other.lo) < hi.min(other.hi) - 1e-6;
            let v_ov = v_lo.max(other.v_lo) < v_hi.min(other.v_hi) - 1e-6;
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

    Ok(())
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
    validate_room_fragment(&request.fragment)?;
    let level = doc
        .level(request.level_id)
        .ok_or(RoomPlacementError::UnknownLevel(request.level_id))?;
    let level_id = level.id;
    let fragment = &request.fragment;

    // Project the existing level once for free-side detection and pre-existing room protection.
    let before_rooms = rooms::project_level(doc, level_id);

    // 1. Resolve rigid 2D transform of the clear interior ring.
    let explicit_opening_pair = match &request.placement {
        RoomPlacementMode::AttachOpening {
            fragment_opening_index,
            host_opening_id,
            ..
        } => Some((*fragment_opening_index, *host_opening_id)),
        _ => None,
    };
    let clear_ring = resolve_transformed_ring(doc, level_id, &before_rooms, request)?;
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
            if dot.abs() < cos_tol {
                continue;
            }
            // Same direction (dot > 0) => incoming room sits on host's Left (+n_L) face.
            // Opposite direction (dot < 0) => incoming room sits on host's Right (-n_L) face.
            let same_dir = dot > 0.0;
            let (face_nx, face_ny) = if same_dir { (-uy, ux) } else { (uy, -ux) };
            // Signed perpendicular distance from host centerline to incoming clear edge along face_n.
            let d_clear = (p0.x - w.start().x) * face_nx + (p0.y - w.start().y) * face_ny;
            let half_w = w.thickness_mm * 0.5;
            let face_residual = d_clear - half_w;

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

            if face_residual.abs() <= FACE_MATCH_TOL_MM {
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
                // Check if the incoming wall band (spanning [d_clear - frag_th, d_clear] along face_n,
                // wait: incoming clear edge is at d_clear, its wall extends outward along -face_n by frag_th!)
                // So incoming wall solid along face_n covers [d_clear - frag_th, d_clear].
                // Existing wall solid along face_n covers [-half_w, +half_w].
                let frag_th = fragment.walls[i].thickness_mm;
                let inc_lo = d_clear - frag_th;
                let inc_hi = d_clear;
                let band_overlaps = inc_lo < half_w - 1e-3 && inc_hi > -half_w + 1e-3;
                if band_overlaps {
                    return Err(RoomPlacementError::IncompatibleWallContact {
                        fragment_wall_index: i,
                        host_wall_id: w.id,
                        residual_mm: face_residual,
                    });
                }
            }
        }

        // Verify all matched collinear hosts along edge i share one centerline & thickness.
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
                let perp = ((other.start.x - ref_h.start.x) * (-ref_h.uy)
                    + (other.start.y - ref_h.start.y) * ref_h.ux)
                    .abs();
                if perp > FACE_MATCH_TOL_MM {
                    return Err(RoomPlacementError::CollinearThicknessStep(format!(
                        "fragment edge {i} matches offset host axes {} and {}",
                        ref_h.wall_id, other.wall_id
                    )));
                }
            }
        }
        let _ = (out_x, out_y, edge_len);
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
            let d_clear = (p0.x - w.start().x) * face_nx + (p0.y - w.start().y) * face_ny;
            if (d_clear - w.thickness_mm * 0.5).abs() > FACE_MATCH_TOL_MM {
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

        let mut covered_intervals: Vec<(f64, f64)> = Vec::new();
        let mut edge_reused_ids: Vec<Uuid> = Vec::new();

        for h in &edge_hosts[i] {
            let mut snap_or_cut = |pt: &mut Point| {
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
                    host_cuts.entry(h.wall_id).or_default().push(on_axis);
                }
            };
            snap_or_cut(&mut c0);
            snap_or_cut(&mut c1);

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

        // Also update any already-planned adjacent wall sharing vertex i or (i + 1) % n.
        for pw in &mut planned_walls {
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

    // 5. Build scratch document and execute ONE whole-gesture split + create + resolve_contacts!
    let mut projected = doc.clone();
    let mut edit = WallEdit::default();
    let mut split_host_wall_ids: Vec<Uuid> = Vec::new();
    let mut affected_wall_ids: Vec<Uuid> = Vec::new();

    // 5a. Deduplicate cuts per host by topology cell and split each matched host once.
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
        new_wall_id_set.insert(wall.id);
        affected_wall_ids.push(wall.id);
        let op = Operation::create(Entity::Wall(wall));
        apply_preview(&mut projected, &op);
        edit.operations.push(op);
    }

    // 5c. Resolve all remaining contacts, incidental splits, and joins across the whole gesture.
    if !affected_wall_ids.is_empty() {
        resolve_contacts(doc, level_id, &mut projected, &mut edit, &affected_wall_ids)?;
    }

    // 5d. Guard against newly introduced unintended solid-band overlaps (both SAT check on new
    //     walls and Domowik's exact wall-area-overlap diagnostic across the whole level).
    check_new_wall_band_overlaps(doc, &projected, level_id, &planned_walls, &new_wall_id_set)?;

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
        let host_openings: Vec<&Opening> = {
            let mut os: Vec<&Opening> = projected.openings_on_wall(host_wall_id);
            os.sort_by_key(|o| o.id);
            os
        };

        // Check vertical and horizontal overlap against existing openings on this final host.
        let mut overlapping: Vec<&Opening> = Vec::new();
        for &ex in &host_openings {
            let ex_c = ex.u * h_len;
            let ex_lo = ex_c - ex.width_mm * 0.5;
            let ex_hi = ex_c + ex.width_mm * 0.5;
            let h_ov = (new_lo.max(ex_lo), new_hi.min(ex_hi));
            let v_ov = new_v_lo.max(ex.sill_mm) < new_v_hi.min(ex.sill_mm + ex.height_mm) - 1e-6;
            if h_ov.1 - h_ov.0 > 1e-6 && v_ov {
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
            if existing.kind != fop.kind {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} ({:?}) conflicts with existing {:?} {} on wall {host_wall_id}",
                    fop.kind, existing.kind, existing.id
                )));
            }
            let ex_c = existing.u * h_len;
            let ex_lo = ex_c - existing.width_mm * 0.5;
            let ex_hi = ex_c + existing.width_mm * 0.5;
            let ov_len = new_hi.min(ex_hi) - new_lo.max(ex_lo);
            let min_w = fop.width_mm.min(existing.width_mm);
            let is_explicit_pair = explicit_opening_pair == Some((op_idx, existing.id));
            if !is_explicit_pair && ov_len < min_w * OPENING_MATCH_OVERLAP_RATIO {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "opening {op_idx} clips existing opening {} on wall {host_wall_id} without matching it",
                    existing.id
                )));
            }
            if !matched_existing_openings.insert(existing.id) {
                return Err(RoomPlacementError::OpeningConflict(format!(
                    "multiple fragment openings match the same existing opening {}",
                    existing.id
                )));
            }
            // Preserve the existing physical opening untouched; report jamb residuals in fragment direction.
            let (start_res, end_res) = if same_dir {
                (ex_lo - new_lo, ex_hi - new_hi)
            } else {
                (new_hi - ex_hi, new_lo - ex_lo)
            };
            opening_resolutions.push(OpeningResolution::MatchedExisting {
                fragment_opening_index: op_idx,
                existing_opening_id: existing.id,
                host_wall_id,
                start_jamb_residual_mm: start_res,
                end_jamb_residual_mm: end_res,
                width_diff_mm: fop.width_mm - existing.width_mm,
            });
            continue;
        }

        // No existing opening matched -> create a new opening hosted on `host_wall`.
        if new_lo <= 0.0 || new_hi >= h_len {
            return Err(RoomPlacementError::OpeningConflict(format!(
                "opening {op_idx} span [{new_lo:.1}, {new_hi:.1}] mm does not fit strictly inside host wall {host_wall_id} ({h_len:.1} mm)"
            )));
        }
        if new_v_hi > host_wall_height + 1e-6 {
            return Err(RoomPlacementError::OpeningConflict(format!(
                "opening {op_idx} top ({new_v_hi:.1} mm) exceeds host wall {host_wall_id} height ({host_wall_height:.1} mm)"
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
            OpeningKind::Door => 90.0,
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
            unknown: Default::default(),
        };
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

    // 7. Prove room enclosure and verify pre-existing rooms retain clear faces & effective UUIDs.
    let clear_poly = Polygon::new(clear_ring.clone());
    let probe = rooms::interior_point(&clear_poly).ok_or(RoomPlacementError::NoEnclosedRoom)?;

    // Check if the target space was ALREADY enclosed before placement (e.g. a hall bounded by
    // surrounding rooms). Reject cleanly instead of dropping a duplicate ring or superseding seed.
    if let Some(existing_face_idx) = find_containing_face(&before_rooms.faces, probe) {
        let area_m2 = before_rooms.faces[existing_face_idx].area_mm2() / 1_000_000.0;
        return Err(RoomPlacementError::SpaceAlreadyEnclosed {
            area_m2,
            existing_record_id: before_rooms.effective_record(existing_face_idx),
        });
    }

    let after_rooms = rooms::project_level(&projected, level_id);

    // Protect every pre-existing face: its clear area, holes, and effective record ID must survive.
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
        let area_diff = (after_face.area_mm2() - before_face.area_mm2()).abs();
        if area_diff > 1.0 || after_face.holes.len() != before_face.holes.len() {
            return Err(RoomPlacementError::ExistingRoomAltered(format!(
                "pre-existing room face #{before_idx} clear geometry changed (area delta {area_diff:.1} mm²)"
            )));
        }
        if after_rooms.effective_record(after_idx) != before_rooms.effective_record(before_idx) {
            return Err(RoomPlacementError::ExistingRoomAltered(format!(
                "pre-existing room face #{before_idx} effective record changed"
            )));
        }
    }

    // Locate the newly enclosed face containing `probe`.
    let Some(new_face_idx) = find_containing_face(&after_rooms.faces, probe) else {
        return Err(RoomPlacementError::NoEnclosedRoom);
    };
    if let Some(existing_owner) = after_rooms.effective_record(new_face_idx) {
        return Err(RoomPlacementError::ExistingRoomAltered(format!(
            "target enclosed face is already owned by existing room record {existing_owner}"
        )));
    }

    let new_face = &after_rooms.faces[new_face_idx];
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
    let enclosed_area_m2 = final_rooms.faces[final_face_idx].area_mm2() / 1_000_000.0;

    let mut reused_host_wall_ids: Vec<Uuid> = reused_host_set.into_iter().collect();
    reused_host_wall_ids.sort();
    split_host_wall_ids.sort();
    split_host_wall_ids.dedup();

    let report = RoomPlacementReport {
        level_id,
        clear_ring_mm: clear_ring.into_iter().map(Into::into).collect(),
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
        warnings,
    };

    Ok(RoomPlacementEdit {
        operations: edit.operations,
        report,
    })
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

/// Detect newly introduced solid-band overlaps (both SAT check on new walls and
/// Domowik's authoritative `wall-area-overlap` diagnostic on `level_id`).
fn check_new_wall_band_overlaps(
    before: &Document,
    projected: &Document,
    level_id: Uuid,
    planned_walls: &[PlannedWall],
    new_wall_ids: &HashSet<Uuid>,
) -> PlacementResult<()> {
    let mut joined_pairs: HashSet<(Uuid, Uuid)> = HashSet::new();
    for join in &projected.joins {
        for i in 0..join.members.len() {
            for j in (i + 1)..join.members.len() {
                let a = join.members[i].wall_id;
                let b = join.members[j].wall_id;
                joined_pairs.insert((a.min(b), a.max(b)));
            }
        }
    }

    let mut existing_on_level: Vec<&Wall> = projected
        .walls_on_level(level_id)
        .filter(|w| !new_wall_ids.contains(&w.id))
        .collect();
    existing_on_level.sort_by_key(|w| w.id);

    for pw in planned_walls {
        let Some(new_w) = projected.wall(pw.id) else {
            continue;
        };
        let Some(rect_a) = wall_polygon(new_w.start(), new_w.end(), new_w.thickness_mm) else {
            continue;
        };
        for &ex_w in &existing_on_level {
            let key = (new_w.id.min(ex_w.id), new_w.id.max(ex_w.id));
            if joined_pairs.contains(&key) {
                continue;
            }
            let Some(rect_b) = wall_polygon(ex_w.start(), ex_w.end(), ex_w.thickness_mm) else {
                continue;
            };
            if convex_quads_strictly_overlap(&rect_a, &rect_b, 0.5) {
                return Err(RoomPlacementError::WallBandOverlap {
                    fragment_wall_index: pw.fragment_wall_index,
                    existing_wall_id: ex_w.id,
                });
            }
        }
    }

    // Also ensure no new Domowik `wall-area-overlap` warning was introduced on this level
    // (for example, a split child overlapping a perpendicular wall's solid band).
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
        let pair = (wall.min(other), wall.max(other));
        if !before_overlaps.contains(&pair) {
            let frag_idx = planned_walls
                .iter()
                .find(|pw| pw.id == wall || pw.id == other)
                .map_or(0, |pw| pw.fragment_wall_index);
            let other_id = if new_wall_ids.contains(&wall) {
                other
            } else {
                wall
            };
            return Err(RoomPlacementError::WallBandOverlap {
                fragment_wall_index: frag_idx,
                existing_wall_id: other_id,
            });
        }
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
