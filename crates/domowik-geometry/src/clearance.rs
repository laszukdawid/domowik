//! Deterministic 2D/2.5D spatial clearance and candidate fit-checking engine.
//!
//! Computes walking-height clearance gaps, furniture overlaps, and hinged door
//! swing collisions over a level's physical wall segments (with individual wall
//! heights and open apertures subtracted), hosted doors ([`OpeningKind::Door`]),
//! and resolved [`AssetInstance`] oriented bounding boxes.
//!
//! # Numerical contract
//!
//! - **Units:** plan millimetres for coordinates, distances and vertical
//!   elevations; degrees (CCW) for yaw angles.
//! - **Domain:** validated [`Document`] coordinates within
//!   [`domowik_format::COORD_BOUND_MM`] and positive dimensions within
//!   [`domowik_format::DIMENSION_CAP_MM`]. Non-finite or non-positive candidate
//!   dimensions / thresholds yield `None` rather than panicking.
//! - **Arithmetic:** deterministic binary64 oriented-box / segment / circular-sector
//!   geometry using exact [`crate::orientation`] predicates for crossing tests,
//!   [`crate::arrangement::classify_point`] for polygon containment, and
//!   analytical SAT separating-axis evaluation for OBB-OBB and convex
//!   door-sector collisions.
//! - **Determinism & Bounds:** all asset and opening collections are processed
//!   in stable UUID order, broad-phase AABB sweep-and-prune filters candidate
//!   obstacle pairs before exact SAT checks, and output witnesses are totally
//!   ordered and capped to bound memory on dense plans (FORMAT-SPEC C1).
//! - **Walking-height filtering:** flat floor coverings
//!   ([`AssetAttachment::FloorSurface`] or [`AssetRole::Rug`]) and ceiling
//!   fixtures ([`AssetAttachment::Ceiling`] or [`AssetRole::LampCeiling`]) are
//!   excluded from walking-height obstacles. Remaining pairs are tested for
//!   vertical interval overlap (`[z_min, z_max]`) with a 1 mm touch tolerance so
//!   items stacked cleanly (e.g. a wall cabinet above a counter, or a table lamp
//!   resting on a table) do not report false collisions.

use crate::arrangement::{classify_point, Containment};
use crate::cuts::{self, Aperture};
use crate::polygon::Polygon;
use crate::rooms::LevelRooms;
use crate::walls::{self, Endpoint, JoinMember, JoinSpec, WallSolid};
use crate::{orientation, Orientation};
use domowik_format::layout::{
    asset_provenance_hint, document_provenance_hint, editor_footprint_mm, level_provenance_hint,
    resolve_asset_pose, room_provenance_hint, wall_provenance_hint, AssetAttachment, AssetRole,
};
use domowik_format::{
    AssetInstance, Document, Hinge, Opening, OpeningKind, OpeningMechanism, Point, Role, Side,
    Wall, COORD_BOUND_MM, DIMENSION_CAP_MM,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

/// Default minimum comfortable walkway clearance in millimetres (80 cm).
pub const DEFAULT_WALKWAY_THRESHOLD_MM: f64 = 800.0;

/// Standard standing/walking headroom ceiling in millimetres (2.1 m).
pub const WALKING_HEADROOM_MM: f64 = 2_100.0;

/// Fallback unscaled plan footprint `[width_mm, depth_mm]` when neither a caller
/// override nor `editorFootprintMm` is present on an [`AssetInstance`].
pub const DEFAULT_ASSET_FOOTPRINT_MM: [f64; 2] = [1_000.0, 1_000.0];

/// Fallback unscaled height in millimetres when neither a caller override nor
/// `editorHeightMm` is present on an [`AssetInstance`].
pub const DEFAULT_ASSET_HEIGHT_MM: f64 = 900.0;

/// Hard upper bound on floor-standing assets evaluated in one whole-level
/// clearance query so dense/adversarial plans stay responsive in native & WASM.
pub const MAX_LEVEL_CLEARANCE_ASSETS: usize = 512;

/// Maximum number of deduplicated issue witnesses retained in one
/// [`LevelClearanceReport`].
pub const MAX_LEVEL_WITNESSES: usize = 256;

/// Maximum number of issue witnesses retained in one [`AssetClearanceReport`].
pub const MAX_WITNESSES_PER_ASSET: usize = 64;

/// Maximum number of broad-phase overlapping neighbor boxes tested per asset
/// during a whole-level query before flagging truncation.
const MAX_LEVEL_NEIGHBOR_CHECKS_PER_ASSET: usize = 64;

/// Maximum number of broad-phase overlapping neighbor boxes tested in a single
/// asset or candidate query before flagging truncation.
const MAX_SINGLE_NEIGHBOR_CHECKS: usize = 4_096;

/// Penetration threshold in millimetres below which boundary contact is
/// treated as touching (`0.0 mm`) rather than strict penetration.
const PENETRATION_EPS_MM: f64 = 1e-3;

/// Vertical touch tolerance in millimetres so an item resting flush on top of
/// another (e.g. lamp at `z = 750` on a `750 mm` table) does not collide.
const VERTICAL_TOUCH_EPS_MM: f64 = 1.0;

/// Classification of the obstacle in a [`ClearanceWitness`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObstacleKind {
    /// An interior wall face (or wall solid when penetrating).
    WallFace,
    /// Another placed [`AssetInstance`] on the same level.
    Asset(Uuid),
    /// The swept circular sector of a hinged [`OpeningKind::Door`].
    DoorSwing(Uuid),
}

impl ObstacleKind {
    /// Stable kebab-case wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WallFace => "wall-face",
            Self::Asset(_) => "asset",
            Self::DoorSwing(_) => "door-swing",
        }
    }

    /// The obstacle's entity UUID when applicable.
    pub fn entity_id(self) -> Option<Uuid> {
        match self {
            Self::WallFace => None,
            Self::Asset(id) | Self::DoorSwing(id) => Some(id),
        }
    }

    fn sort_key(self) -> (u8, Option<Uuid>) {
        match self {
            Self::DoorSwing(id) => (0, Some(id)),
            Self::Asset(id) => (1, Some(id)),
            Self::WallFace => (2, None),
        }
    }
}

/// Overall clearance status relative to `threshold_mm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClearanceStatus {
    /// Clearance meets or exceeds `threshold_mm` and no collision occurs.
    Pass,
    /// Separated (no penetration), but gap is below `threshold_mm`.
    Tight,
    /// Penetrating overlap with a wall/asset or intersection with a door swing.
    Blocked,
}

impl ClearanceStatus {
    /// Stable lowercase wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Tight => "tight",
            Self::Blocked => "blocked",
        }
    }

    /// Rank for severity ordering (`Blocked` worst, `Pass` best).
    pub fn severity_rank(self) -> u8 {
        match self {
            Self::Blocked => 0,
            Self::Tight => 1,
            Self::Pass => 2,
        }
    }

    /// Combines two statuses, returning the stricter/worse of the two.
    pub fn worst(self, other: Self) -> Self {
        if self.severity_rank() <= other.severity_rank() {
            self
        } else {
            other
        }
    }
}

/// Explicit measurement provenance indicating how trustworthy the underlying
/// geometry and dimensions are.
///
/// Serialized in kebab-case across CLI, MCP, and bridge payloads:
/// `"manual"`, `"calibrated-scan"`, `"uncalibrated-scan"`, `"catalog-approx"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MeasurementProvenance {
    /// Hand-drafted or explicitly measured coordinates and asset dimensions.
    Manual,
    /// Room geometry sourced from a calibrated scan with affirmative calibration evidence.
    CalibratedScan,
    /// Room geometry sourced from an uncalibrated scan (e.g. photo scan without scale verification).
    UncalibratedScan,
    /// Asset dimensions rely on approximate catalog/placeholder defaults.
    CatalogApprox,
}

impl MeasurementProvenance {
    /// Stable kebab-case wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::CalibratedScan => "calibrated-scan",
            Self::UncalibratedScan => "uncalibrated-scan",
            Self::CatalogApprox => "catalog-approx",
        }
    }

    /// Parses a kebab-case or camelCase provenance token.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Some(Self::Manual),
            "calibrated-scan" | "calibrated_scan" | "calibratedscan" => Some(Self::CalibratedScan),
            "uncalibrated-scan" | "uncalibrated_scan" | "uncalibratedscan" => {
                Some(Self::UncalibratedScan)
            }
            "catalog-approx" | "catalog_approx" | "catalogapprox" => Some(Self::CatalogApprox),
            _ => None,
        }
    }

    /// Conservative trust rank (`0` least trustworthy, `3` most trustworthy).
    pub fn trust_rank(self) -> u8 {
        match self {
            Self::UncalibratedScan => 0,
            Self::CatalogApprox => 1,
            Self::CalibratedScan => 2,
            Self::Manual => 3,
        }
    }

    /// Combines two provenances, returning the less reliable of the two.
    pub fn worst(self, other: Self) -> Self {
        if self.trust_rank() <= other.trust_rank() {
            self
        } else {
            other
        }
    }

    /// Returns whether clearance measurements under this provenance are verified
    /// (safe to show an authoritative green "Clear" state).
    pub fn is_verified(self) -> bool {
        matches!(self, Self::Manual | Self::CalibratedScan)
    }
}

/// One geometric clearance witness between a target rectangle and an obstacle.
#[derive(Debug, Clone, PartialEq)]
pub struct ClearanceWitness {
    /// Placed target asset UUID, or `None` for a hypothetical candidate check.
    pub target_asset_id: Option<Uuid>,
    /// Kind (and entity UUID when applicable) of the obstacle.
    pub obstacle_kind: ObstacleKind,
    /// Human-readable obstacle label (e.g. `"Wall"`, `"Door"`, or asset name).
    pub obstacle_label: Option<String>,
    /// Signed minimum clearance in millimetres:
    /// positive gap when separated, `0.0` when flush-touching, `< 0.0` when
    /// strictly overlapping/penetrating.
    pub min_distance_mm: f64,
    /// Witness point on the target rectangle in plan millimetres.
    pub target_point_mm: Point,
    /// Witness point on the obstacle in plan millimetres.
    pub obstacle_point_mm: Point,
    /// Walkway threshold in millimetres used to classify `Pass` vs `Tight`.
    pub threshold_mm: f64,
    /// Derived clearance status.
    pub status: ClearanceStatus,
}

/// Optional unscaled physical dimensions `(width, depth, height)` in mm for an
/// [`AssetInstance`], supplied when an external resolver (such as the asset
/// library) has decoded model bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssetDimensions {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    /// True when any dimension (footprint or height) fell back to an
    /// approximate/default value rather than explicit metadata or decoded
    /// model proportions.
    pub approximate: bool,
}

impl AssetDimensions {
    /// Exact resolved dimensions (all axes backed by explicit metadata or decoded model bounds).
    pub fn exact(width_mm: f64, depth_mm: f64, height_mm: f64) -> Self {
        Self {
            width_mm,
            depth_mm,
            height_mm,
            approximate: false,
        }
    }

    /// Dimensions where at least one axis relied on an approximate fallback.
    pub fn approximate(width_mm: f64, depth_mm: f64, height_mm: f64) -> Self {
        Self {
            width_mm,
            depth_mm,
            height_mm,
            approximate: true,
        }
    }

    pub fn is_valid(self) -> bool {
        [self.width_mm, self.depth_mm, self.height_mm]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0 && *v <= DIMENSION_CAP_MM)
    }
}

/// Prospective placement rectangle to evaluate without mutating the document.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CandidatePlacement {
    pub center_mm: Point,
    pub width_mm: f64,
    pub depth_mm: f64,
    pub rotation_deg: f64,
    pub elevation_mm: f64,
    pub height_mm: f64,
    pub threshold_mm: f64,
    /// Optional existing asset UUID to exclude from obstacles (useful when
    /// live-previewing a drag of an already-placed item).
    pub ignore_asset_id: Option<Uuid>,
}

/// Prospective pose override for an existing [`AssetInstance`] during live
/// interactive drags, preserving the asset's uniform scale, resolved bounds,
/// attachment semantics, and provenance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProposedAssetPose {
    pub center_mm: Point,
    pub rotation_deg: Option<f64>,
    pub elevation_mm: Option<f64>,
}

/// Complete clearance evaluation for one placed asset or candidate rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetClearanceReport {
    pub asset_id: Option<Uuid>,
    pub asset_label: Option<String>,
    pub threshold_mm: f64,
    pub status: ClearanceStatus,
    pub provenance: MeasurementProvenance,
    /// Closest witness overall (smallest `min_distance_mm`), if any obstacle exists.
    pub nearest_witness: Option<ClearanceWitness>,
    /// Bounded list of `Blocked` and `Tight` witnesses (including door-swing
    /// collisions), sorted deterministically worst-first.
    pub issues: Vec<ClearanceWitness>,
    /// Subset of `issues` with [`ObstacleKind::DoorSwing`], capped at
    /// [`MAX_WITNESSES_PER_ASSET`].
    pub door_swing_collisions: Vec<ClearanceWitness>,
    /// Exact total count of door-swing collisions detected for this target
    /// (may exceed `door_swing_collisions.len()` when `truncated` is true).
    pub door_swing_collision_count: usize,
    /// True when witness collection or dense neighbor checks hit resource bounds.
    pub truncated: bool,
}

/// Whole-level clearance summary across all walking-height floor-standing assets.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelClearanceReport {
    pub level_id: Uuid,
    pub threshold_mm: f64,
    pub status: ClearanceStatus,
    pub provenance: MeasurementProvenance,
    pub checked_assets: usize,
    pub pass_count: usize,
    pub tight_count: usize,
    pub blocked_count: usize,
    pub door_swing_collisions: usize,
    /// Overall worst/closest witness across the level (retained even on passing levels).
    pub nearest_witness: Option<ClearanceWitness>,
    /// Deduplicated, severity-sorted issue witnesses capped at [`MAX_LEVEL_WITNESSES`].
    pub witnesses: Vec<ClearanceWitness>,
    pub assets: Vec<AssetClearanceReport>,
    /// True when asset count, neighbor checks, or returned witnesses hit resource bounds.
    pub truncated: bool,
}

/// Axis-aligned 2D bounding box in plan millimetres for broad-phase filtering.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Aabb {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl Aabb {
    fn from_points(pts: &[Point]) -> Option<Self> {
        let first = *pts.first()?;
        let mut min_x = first.x;
        let mut min_y = first.y;
        let mut max_x = first.x;
        let mut max_y = first.y;
        for &p in &pts[1..] {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
        Some(Self {
            min_x,
            min_y,
            max_x,
            max_y,
        })
    }

    #[inline]
    fn overlaps(&self, other: &Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    /// Exact Euclidean gap between two AABBs (`0.0` if overlapping/touching).
    /// Guaranteed lower bound on the exact distance between any shapes enclosed
    /// by these AABBs.
    #[inline]
    fn min_distance_to(&self, other: &Self) -> f64 {
        let dx = (self.min_x - other.max_x)
            .max(other.min_x - self.max_x)
            .max(0.0);
        let dy = (self.min_y - other.max_y)
            .max(other.min_y - self.max_y)
            .max(0.0);
        dx.hypot(dy)
    }
}

/// Resolved 2.5D oriented box (or inscribed regular convex ellipse polygon when
/// `round_segments >= 8`) in plan space + vertical interval `[z_min_mm, z_max_mm]`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct OrientedBox {
    center: Point,
    half_w: f64,
    half_d: f64,
    /// Unit vector along local +X (width).
    u: (f64, f64),
    /// Unit vector along local +Y (depth).
    v: (f64, f64),
    z_min_mm: f64,
    z_max_mm: f64,
    /// `0` for rectangular box; `>= 8` for inscribed round/elliptical polygon
    /// matching the parametric mesh & plan outline segment count.
    round_segments: usize,
}

impl OrientedBox {
    fn from_pose(
        center: Point,
        width_mm: f64,
        depth_mm: f64,
        rotation_deg: f64,
        elevation_mm: f64,
        height_mm: f64,
    ) -> Option<Self> {
        if !center.is_within_bounds()
            || !width_mm.is_finite()
            || width_mm <= 0.0
            || width_mm > DIMENSION_CAP_MM
            || !depth_mm.is_finite()
            || depth_mm <= 0.0
            || depth_mm > DIMENSION_CAP_MM
            || !rotation_deg.is_finite()
            || !elevation_mm.is_finite()
            || elevation_mm.abs() > COORD_BOUND_MM
            || !height_mm.is_finite()
            || height_mm <= 0.0
            || height_mm > DIMENSION_CAP_MM
        {
            return None;
        }
        let (sin, cos) = rotation_deg.rem_euclid(360.0).to_radians().sin_cos();
        Some(Self {
            center,
            half_w: width_mm / 2.0,
            half_d: depth_mm / 2.0,
            u: (cos, sin),
            v: (-sin, cos),
            z_min_mm: elevation_mm,
            z_max_mm: elevation_mm + height_mm,
            round_segments: 0,
        })
    }

    fn with_round_segments(mut self, segs: usize) -> Self {
        self.round_segments = if segs >= 8 { segs } else { 0 };
        self
    }

    #[inline]
    fn is_round(&self) -> bool {
        self.round_segments >= 8
    }

    /// World-space CCW footprint boundary vertices: 4 corners for a box, or
    /// `round_segments` vertices inscribed in the ellipse for round furniture.
    fn footprint_vertices(&self) -> Vec<Point> {
        if !self.is_round() {
            return self.corners().to_vec();
        }
        let n = self.round_segments;
        let mut pts = Vec::with_capacity(n);
        for i in 0..n {
            let a = std::f64::consts::TAU * (i as f64) / (n as f64);
            let lx = self.half_w * a.cos();
            let ly = self.half_d * a.sin();
            pts.push(Point::new(
                self.center.x + self.u.0 * lx + self.v.0 * ly,
                self.center.y + self.u.1 * lx + self.v.1 * ly,
            ));
        }
        pts
    }

    #[inline]
    fn aabb(&self) -> Aabb {
        let ex = self.half_w * self.u.0.abs() + self.half_d * self.v.0.abs();
        let ey = self.half_w * self.u.1.abs() + self.half_d * self.v.1.abs();
        Aabb {
            min_x: self.center.x - ex,
            min_y: self.center.y - ey,
            max_x: self.center.x + ex,
            max_y: self.center.y + ey,
        }
    }

    /// Four corners in counter-clockwise order.
    fn corners(&self) -> [Point; 4] {
        let wx = self.u.0 * self.half_w;
        let wy = self.u.1 * self.half_w;
        let dx = self.v.0 * self.half_d;
        let dy = self.v.1 * self.half_d;
        [
            Point::new(self.center.x - wx - dx, self.center.y - wy - dy),
            Point::new(self.center.x + wx - dx, self.center.y + wy - dy),
            Point::new(self.center.x + wx + dx, self.center.y + wy + dy),
            Point::new(self.center.x - wx + dx, self.center.y - wy + dy),
        ]
    }

    fn edges(&self) -> [(Point, Point); 4] {
        let c = self.corners();
        [(c[0], c[1]), (c[1], c[2]), (c[2], c[3]), (c[3], c[0])]
    }

    fn contains_point(&self, p: Point) -> bool {
        if self.is_round() {
            let verts = self.footprint_vertices();
            let n = verts.len();
            for i in 0..n {
                let a = verts[i];
                let b = verts[(i + 1) % n];
                let dx = b.x - a.x;
                let dy = b.y - a.y;
                let len = dx.hypot(dy);
                let cross = dx * (p.y - a.y) - dy * (p.x - a.x);
                if cross < -1e-6 * len {
                    return false;
                }
            }
            return true;
        }
        let rx = p.x - self.center.x;
        let ry = p.y - self.center.y;
        let lx = rx * self.u.0 + ry * self.u.1;
        let ly = rx * self.v.0 + ry * self.v.1;
        lx.abs() <= self.half_w + 1e-6 && ly.abs() <= self.half_d + 1e-6
    }

    fn strictly_contains_point(&self, p: Point) -> bool {
        if self.is_round() {
            let verts = self.footprint_vertices();
            let n = verts.len();
            for i in 0..n {
                let a = verts[i];
                let b = verts[(i + 1) % n];
                let dx = b.x - a.x;
                let dy = b.y - a.y;
                let len = dx.hypot(dy);
                let cross = dx * (p.y - a.y) - dy * (p.x - a.x);
                if cross <= PENETRATION_EPS_MM * len {
                    return false;
                }
            }
            return true;
        }
        let rx = p.x - self.center.x;
        let ry = p.y - self.center.y;
        let lx = rx * self.u.0 + ry * self.u.1;
        let ly = rx * self.v.0 + ry * self.v.1;
        lx.abs() < self.half_w - PENETRATION_EPS_MM && ly.abs() < self.half_d - PENETRATION_EPS_MM
    }

    fn closest_point(&self, p: Point) -> Point {
        if self.is_round() {
            if self.contains_point(p) {
                return p;
            }
            let verts = self.footprint_vertices();
            let n = verts.len();
            let mut best = self.center;
            let mut best_d2 = f64::INFINITY;
            for i in 0..n {
                let q = closest_point_on_segment(p, verts[i], verts[(i + 1) % n]);
                let d2 = dist2(p, q);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best = q;
                }
            }
            return best;
        }
        let rx = p.x - self.center.x;
        let ry = p.y - self.center.y;
        let lx = (rx * self.u.0 + ry * self.u.1).clamp(-self.half_w, self.half_w);
        let ly = (rx * self.v.0 + ry * self.v.1).clamp(-self.half_d, self.half_d);
        Point::new(
            self.center.x + self.u.0 * lx + self.v.0 * ly,
            self.center.y + self.u.1 * lx + self.v.1 * ly,
        )
    }

    #[inline]
    fn overlaps_vertically(&self, other_min: f64, other_max: f64) -> bool {
        if other_max <= other_min + VERTICAL_TOUCH_EPS_MM {
            return false;
        }
        self.z_min_mm < other_max - VERTICAL_TOUCH_EPS_MM
            && other_min < self.z_max_mm - VERTICAL_TOUCH_EPS_MM
    }

    #[inline]
    fn project_interval(&self, axis: (f64, f64)) -> (f64, f64) {
        if self.is_round() {
            let verts = self.footprint_vertices();
            let mut min_p = f64::INFINITY;
            let mut max_p = f64::NEG_INFINITY;
            for pt in verts {
                let v = pt.x * axis.0 + pt.y * axis.1;
                if v < min_p {
                    min_p = v;
                }
                if v > max_p {
                    max_p = v;
                }
            }
            return (min_p, max_p);
        }
        let c = self.center.x * axis.0 + self.center.y * axis.1;
        let r = self.half_w * (self.u.0 * axis.0 + self.u.1 * axis.1).abs()
            + self.half_d * (self.v.0 * axis.0 + self.v.1 * axis.1).abs();
        (c - r, c + r)
    }

    /// Returns the boundary support feature (either a single corner or a full
    /// edge `[p0, p1]`) maximizing `p · dir`, along with `max_proj`.
    fn support_feature(&self, dir: (f64, f64)) -> (f64, Point, Point) {
        if self.is_round() {
            let verts = self.footprint_vertices();
            let mut max_p = f64::NEG_INFINITY;
            for &pt in &verts {
                let v = pt.x * dir.0 + pt.y * dir.1;
                if v > max_p {
                    max_p = v;
                }
            }
            let tangent = (-dir.1, dir.0);
            let mut min_t = f64::INFINITY;
            let mut max_t = f64::NEG_INFINITY;
            let mut p_min = self.center;
            let mut p_max = self.center;
            for &pt in &verts {
                let v = pt.x * dir.0 + pt.y * dir.1;
                if v >= max_p - 1e-6 {
                    let tv = pt.x * tangent.0 + pt.y * tangent.1;
                    if tv < min_t {
                        min_t = tv;
                        p_min = pt;
                    }
                    if tv > max_t {
                        max_t = tv;
                        p_max = pt;
                    }
                }
            }
            return (max_p, p_min, p_max);
        }
        let corners = self.corners();
        let projs = corners.map(|c| c.x * dir.0 + c.y * dir.1);
        let max_p = projs.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let mut p0: Option<Point> = None;
        let mut p1: Option<Point> = None;
        for (c, p) in corners.into_iter().zip(projs) {
            if p >= max_p - 1e-6 {
                if p0.is_none() {
                    p0 = Some(c);
                } else {
                    p1 = Some(c);
                }
            }
        }
        let first = p0.unwrap_or(self.center);
        (max_p, first, p1.unwrap_or(first))
    }
}

/// Circular sector swept by a hinged door opening.
#[derive(Debug, Clone, Copy)]
struct DoorSector {
    hinge: Point,
    free: Point,
    tip: Point,
    radius_mm: f64,
    /// Angle of `hinge -> free` in radians.
    start_angle: f64,
    /// Signed sweep in radians (`!= 0.0`).
    sweep_rad: f64,
    z_min_mm: f64,
    z_max_mm: f64,
}

impl DoorSector {
    fn from_opening(wall: &Wall, opening: &Opening) -> Option<Self> {
        if opening.kind != OpeningKind::Door
            || opening.effective_mechanism() != OpeningMechanism::DoorHinged
            || !opening.swing_deg.is_finite()
            || opening.swing_deg <= 0.0
        {
            return None;
        }
        let len = wall.length_mm();
        let (s0, s1) = opening.span(len)?;
        let a = Point::new(
            wall.start().x + (wall.end().x - wall.start().x) * s0,
            wall.start().y + (wall.end().y - wall.start().y) * s0,
        );
        let b = Point::new(
            wall.start().x + (wall.end().x - wall.start().x) * s1,
            wall.start().y + (wall.end().y - wall.start().y) * s1,
        );
        let (hinge, tip) = walls::leaf_endpoints(opening, a, b);
        let free = match opening.hinge {
            Hinge::NearStart => b,
            Hinge::NearEnd => a,
        };
        let radius_mm = hinge.distance_to(free);
        if !radius_mm.is_finite() || radius_mm <= 0.0 {
            return None;
        }
        let toward: f64 = match opening.opens_toward {
            Side::Left => 1.0,
            Side::Right => -1.0,
        };
        let from_hinge: f64 = match opening.hinge {
            Hinge::NearStart => 1.0,
            Hinge::NearEnd => -1.0,
        };
        let sweep_rad = toward * from_hinge * opening.swing_deg.to_radians();
        let start_angle = (free.y - hinge.y).atan2(free.x - hinge.x);
        Some(Self {
            hinge,
            free,
            tip,
            radius_mm,
            start_angle,
            sweep_rad,
            z_min_mm: opening.sill_mm,
            z_max_mm: opening.sill_mm + opening.height_mm,
        })
    }

    fn aabb(&self) -> Aabb {
        // Conservative tight AABB enclosed by the hinge disk.
        Aabb {
            min_x: self.hinge.x - self.radius_mm,
            min_y: self.hinge.y - self.radius_mm,
            max_x: self.hinge.x + self.radius_mm,
            max_y: self.hinge.y + self.radius_mm,
        }
    }

    /// True when angle `theta` lies inside the closed angular sweep `[start_angle, start_angle + sweep_rad]`.
    fn angle_in_sweep(&self, theta: f64, eps: f64) -> bool {
        let two_pi = std::f64::consts::TAU;
        if self.sweep_rad > 0.0 {
            let rel = (theta - self.start_angle).rem_euclid(two_pi);
            rel <= self.sweep_rad + eps || rel >= two_pi - eps
        } else {
            let rel = (self.start_angle - theta).rem_euclid(two_pi);
            rel <= (-self.sweep_rad) + eps || rel >= two_pi - eps
        }
    }

    /// Exact support feature `(max_proj, p0, p1)` of a convex circular sector
    /// (`|sweep_rad| <= pi`) in unit direction `dir`.
    ///
    /// Selects the minimum and maximum tangent projections across ALL
    /// qualifying supporting points so full diameters on 180° semicircles
    /// (where `hinge`, `free`, and `tip` are collinear) span both endpoints.
    fn support_feature_convex(&self, dir: (f64, f64)) -> (f64, Point, Point) {
        let mut pts = [self.hinge, self.free, self.tip, self.hinge];
        let mut count = 3usize;
        let theta = dir.1.atan2(dir.0);
        if self.angle_in_sweep(theta, 1e-9) {
            pts[3] = Point::new(
                self.hinge.x + self.radius_mm * dir.0,
                self.hinge.y + self.radius_mm * dir.1,
            );
            count = 4;
        }
        let mut max_p = f64::NEG_INFINITY;
        for &p in &pts[..count] {
            let v = p.x * dir.0 + p.y * dir.1;
            if v > max_p {
                max_p = v;
            }
        }
        let tangent = (-dir.1, dir.0);
        let mut min_t = f64::INFINITY;
        let mut max_t = f64::NEG_INFINITY;
        let mut p_min = self.hinge;
        let mut p_max = self.hinge;
        for &p in &pts[..count] {
            let v = p.x * dir.0 + p.y * dir.1;
            if v >= max_p - 1e-6 {
                let tv = p.x * tangent.0 + p.y * tangent.1;
                if tv < min_t {
                    min_t = tv;
                    p_min = p;
                }
                if tv > max_t {
                    max_t = tv;
                    p_max = p;
                }
            }
        }
        (max_p, p_min, p_max)
    }

    /// Exact projection interval `[min, max]` of a convex circular sector onto unit `axis`.
    fn project_interval_convex(&self, axis: (f64, f64)) -> (f64, f64) {
        let (max_p, _, _) = self.support_feature_convex(axis);
        let (neg_min, _, _) = self.support_feature_convex((-axis.0, -axis.1));
        (-neg_min, max_p)
    }

    /// Analytical minimum translation separation/penetration between a convex
    /// circular sector (`|sweep_rad| <= pi`) and `obb`.
    ///
    /// Returns `Some((exact_mtv_penetration_mm, target_pt, sector_pt))` iff
    /// `int(obb) ∩ int(sector)` is non-empty beyond `PENETRATION_EPS_MM`.
    fn check_collision_convex(&self, obb: &OrientedBox) -> Option<(f64, Point, Point)> {
        let verts = obb.footprint_vertices();
        let mut axes: Vec<(f64, f64)> = Vec::with_capacity(verts.len() * 4 + 4);
        let mut push_axis = |dx: f64, dy: f64| {
            let len = dx.hypot(dy);
            if len > 1e-9 {
                axes.push((dx / len, dy / len));
            }
        };

        // 1. Footprint face normals.
        if obb.is_round() {
            let n = verts.len();
            for i in 0..n {
                let a = verts[i];
                let b = verts[(i + 1) % n];
                push_axis(b.y - a.y, -(b.x - a.x));
            }
        } else {
            push_axis(obb.u.0, obb.u.1);
            push_axis(obb.v.0, obb.v.1);
        }

        // 2. Sector radial edge normals.
        push_axis(-(self.free.y - self.hinge.y), self.free.x - self.hinge.x);
        push_axis(-(self.tip.y - self.hinge.y), self.tip.x - self.hinge.x);

        // 3. Footprint vertex to sector vertex/center axes (covers arc normals and
        //    all possible vertex-vertex separating axes).
        for c in verts {
            push_axis(c.x - self.hinge.x, c.y - self.hinge.y);
            push_axis(c.x - self.free.x, c.y - self.free.y);
            push_axis(c.x - self.tip.x, c.y - self.tip.y);
        }

        let mut min_overlap = f64::INFINITY;
        // Unit axis oriented from OBB toward sector: moving OBB along `-best_n`
        // by `min_overlap` separates OBB from sector.
        let mut best_n = obb.u;

        for axis in axes {
            let (b_min, b_max) = obb.project_interval(axis);
            let (s_min, s_max) = self.project_interval_convex(axis);
            let overlap_pos = b_max - s_min; // OBB moves along `-axis`
            let overlap_neg = s_max - b_min; // OBB moves along `+axis`
            if overlap_pos <= PENETRATION_EPS_MM || overlap_neg <= PENETRATION_EPS_MM {
                return None;
            }
            if overlap_pos < min_overlap {
                min_overlap = overlap_pos;
                best_n = axis;
            }
            if overlap_neg < min_overlap {
                min_overlap = overlap_neg;
                best_n = (-axis.0, -axis.1);
            }
        }

        // Reconstruct exact clipped support contact points on `obb` and `sector`.
        let (b_proj, b0, b1) = obb.support_feature(best_n);
        let (s_neg_proj, s0, s1) = self.support_feature_convex((-best_n.0, -best_n.1));
        let s_proj = -s_neg_proj;
        let (p_target, p_obs) = clip_support_features(best_n, b_proj, b0, b1, s_proj, s0, s1);
        Some((min_overlap, p_target, p_obs))
    }

    /// Tests whether `obb` strictly intersects the interior of this door swing
    /// sector. For non-convex swings (`|sweep_rad| > pi`), splits into two
    /// convex half-sectors and returns the deepest exact analytical penetration.
    fn check_collision(&self, obb: &OrientedBox) -> Option<(f64, Point, Point)> {
        if self.sweep_rad.abs() <= std::f64::consts::PI + 1e-9 {
            return self.check_collision_convex(obb);
        }
        let half_sweep = self.sweep_rad * 0.5;
        let mid_angle = self.start_angle + half_sweep;
        let (ms, mc) = mid_angle.sin_cos();
        let mid_pt = Point::new(
            self.hinge.x + self.radius_mm * mc,
            self.hinge.y + self.radius_mm * ms,
        );
        let first = Self {
            hinge: self.hinge,
            free: self.free,
            tip: mid_pt,
            radius_mm: self.radius_mm,
            start_angle: self.start_angle,
            sweep_rad: half_sweep,
            z_min_mm: self.z_min_mm,
            z_max_mm: self.z_max_mm,
        };
        let second = Self {
            hinge: self.hinge,
            free: mid_pt,
            tip: self.tip,
            radius_mm: self.radius_mm,
            start_angle: mid_angle,
            sweep_rad: half_sweep,
            z_min_mm: self.z_min_mm,
            z_max_mm: self.z_max_mm,
        };
        match (
            first.check_collision_convex(obb),
            second.check_collision_convex(obb),
        ) {
            (Some(a), Some(b)) => Some(if a.0 >= b.0 { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

/// Returns whether `asset` is excluded from walking-height obstacles
/// (flat floor coverings like rugs/mats and ceiling-mounted fixtures).
pub fn is_excluded_from_walking_height(asset: &AssetInstance) -> bool {
    matches!(
        asset.attachment,
        Some(AssetAttachment::FloorSurface { .. } | AssetAttachment::Ceiling { .. })
    ) || matches!(asset.role, Some(AssetRole::Rug | AssetRole::LampCeiling))
}

/// Returns whether `asset` is a walking-height floor-standing item evaluated
/// by [`level_clearance_report`].
pub fn is_floor_standing_walking_asset(
    doc: &Document,
    asset: &AssetInstance,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> bool {
    if is_excluded_from_walking_height(asset) {
        return false;
    }
    if !matches!(asset.attachment, None | Some(AssetAttachment::Floor)) {
        return false;
    }
    resolve_asset_box(doc, asset, dims_overrides).is_some_and(|b| b.z_min_mm < WALKING_HEADROOM_MM)
}

/// Resolves an asset's unscaled `(width, depth, height)` and whether EITHER
/// footprint OR height fell back to approximate placeholder defaults.
fn resolve_asset_dimensions(
    asset: &AssetInstance,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> (f64, f64, f64, bool) {
    if let Some(d) = dims_overrides
        .and_then(|m| m.get(&asset.id))
        .copied()
        .filter(|d| d.is_valid())
    {
        return (d.width_mm, d.depth_mm, d.height_mm, d.approximate);
    }
    let resolved = domowik_format::layout::resolve_asset_dimensions(
        asset,
        None,
        DEFAULT_ASSET_FOOTPRINT_MM,
        Some(DEFAULT_ASSET_HEIGHT_MM),
    );
    (
        resolved.unscaled_mm[0],
        resolved.unscaled_mm[1],
        resolved.unscaled_mm[2],
        resolved.is_approximate(),
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_asset_boxes_at(
    asset: &AssetInstance,
    center: Point,
    rotation_deg: f64,
    elevation_mm: f64,
    w: f64,
    d: f64,
    h: f64,
    scale: f64,
) -> Vec<OrientedBox> {
    if let Some(spec) = asset.parametric() {
        let local_boxes = spec.footprint_boxes_local_mm();
        if local_boxes.len() > 1 {
            let (sin, cos) = rotation_deg.rem_euclid(360.0).to_radians().sin_cos();
            let mut out = Vec::with_capacity(local_boxes.len());
            for lb in local_boxes {
                let lx = lb.center_mm[0] * scale;
                let ly = lb.center_mm[1] * scale;
                let world_center = Point::new(
                    center.x + (cos * lx - sin * ly),
                    center.y + (sin * lx + cos * ly),
                );
                if let Some(obb) = OrientedBox::from_pose(
                    world_center,
                    lb.width_mm * scale,
                    lb.depth_mm * scale,
                    rotation_deg,
                    elevation_mm,
                    h * scale,
                ) {
                    out.push(obb);
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    let round_segs = asset
        .parametric()
        .filter(|s| s.is_round_horizontal())
        .map(domowik_format::ParametricAsset::round_footprint_segments)
        .unwrap_or(0);
    OrientedBox::from_pose(
        center,
        w * scale,
        d * scale,
        rotation_deg,
        elevation_mm,
        h * scale,
    )
    .map(|b| b.with_round_segments(round_segs))
    .into_iter()
    .collect()
}

fn resolve_asset_boxes(
    doc: &Document,
    asset: &AssetInstance,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> Vec<OrientedBox> {
    let (w, d, h, _) = resolve_asset_dimensions(asset, dims_overrides);
    let scale = if asset.transform.scale_uniform.is_finite() && asset.transform.scale_uniform > 0.0
    {
        asset.transform.scale_uniform
    } else {
        return Vec::new();
    };
    let pose = resolve_asset_pose(doc, asset, d, h);
    resolve_asset_boxes_at(
        asset,
        Point::from(pose.translation_mm),
        pose.rotation_deg,
        pose.elevation_mm,
        w,
        d,
        h,
        scale,
    )
}

fn resolve_asset_box(
    doc: &Document,
    asset: &AssetInstance,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> Option<OrientedBox> {
    let (w, d, h, _) = resolve_asset_dimensions(asset, dims_overrides);
    let scale = if asset.transform.scale_uniform.is_finite() && asset.transform.scale_uniform > 0.0
    {
        asset.transform.scale_uniform
    } else {
        return None;
    };
    let pose = resolve_asset_pose(doc, asset, d, h);
    OrientedBox::from_pose(
        Point::from(pose.translation_mm),
        w * scale,
        d * scale,
        pose.rotation_deg,
        pose.elevation_mm,
        h * scale,
    )
}

fn asset_label(asset: &AssetInstance) -> String {
    if let Some(name) = asset.display_name.as_deref() {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    if let Some(role) = asset.role {
        return role.as_str().to_owned();
    }
    let hex = asset.id.simple().to_string();
    format!("Asset #{}", &hex[hex.len() - 6..])
}

// ------------------------------------------------------------------ Provenance

fn asset_own_provenance(
    asset: &AssetInstance,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> MeasurementProvenance {
    let mut prov = asset_provenance_hint(asset)
        .and_then(MeasurementProvenance::parse)
        .unwrap_or(MeasurementProvenance::Manual);
    let (_, _, _, used_fallback) = resolve_asset_dimensions(asset, dims_overrides);
    let placeholder_without_explicit_dims = asset.is_placeholder()
        && editor_footprint_mm(asset).is_none()
        && dims_overrides
            .and_then(|m| m.get(&asset.id))
            .is_none_or(|d| !d.is_valid() || d.approximate);
    if used_fallback || placeholder_without_explicit_dims {
        prov = prov.worst(MeasurementProvenance::CatalogApprox);
    }
    prov
}

#[allow(clippy::too_many_arguments)]
fn derive_provenance_for_point(
    doc: &Document,
    level_rooms: &LevelRooms,
    level_id: Uuid,
    point: Option<Point>,
    target_asset: Option<&AssetInstance>,
    ignore_obstacle_id: Option<Uuid>,
    target_approximate: bool,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> MeasurementProvenance {
    let mut prov = MeasurementProvenance::Manual;
    let observe = |prov: &mut MeasurementProvenance, hint: Option<&'static str>| {
        if let Some(p) = hint.and_then(MeasurementProvenance::parse) {
            *prov = prov.worst(p);
        }
    };

    observe(&mut prov, document_provenance_hint(doc));
    if let Some(level) = doc.level(level_id) {
        observe(&mut prov, level_provenance_hint(level));
    }
    for wall in doc.walls_on_level(level_id) {
        observe(&mut prov, wall_provenance_hint(wall));
    }

    if let Some(asset) = target_asset {
        prov = prov.worst(asset_own_provenance(asset, dims_overrides));
    }
    if target_approximate {
        prov = prov.worst(MeasurementProvenance::CatalogApprox);
    }

    // Propagate worst provenance across all participating obstacle assets on
    // the level (including missing footprints/heights, which can mask overlaps).
    for obstacle in doc.asset_instances_on_level(level_id) {
        if Some(obstacle.id) == ignore_obstacle_id
            || target_asset.is_some_and(|t| t.id == obstacle.id)
            || is_excluded_from_walking_height(obstacle)
        {
            continue;
        }
        prov = prov.worst(asset_own_provenance(obstacle, dims_overrides));
    }

    // Check containing room record if a query point sits inside a room face;
    // fall back to scanning all level room records if outside any face or none given.
    let mut matched_face = false;
    if let Some(pt) = point {
        for (idx, face) in level_rooms.faces.iter().enumerate() {
            if polygon_contains(pt, face) != Containment::Outside {
                matched_face = true;
                if let Some(rec_id) = level_rooms.effective_record(idx) {
                    if let Some(rec) = doc.room_record(rec_id) {
                        observe(&mut prov, room_provenance_hint(rec));
                    }
                }
            }
        }
    }
    if !matched_face {
        for rec in doc.room_records_on_level(level_id) {
            observe(&mut prov, room_provenance_hint(rec));
        }
    }

    prov
}

/// Derives truthful [`MeasurementProvenance`] for a level or target asset
/// without requiring `.domo` schema changes.
///
/// Reads recognized hints from preserved `unknown` maps via
/// [`domowik_format::layout::measurement_provenance_hint`].
///
/// # Precedence (conservative — lowest trust wins across ALL contributing geometry)
///
/// 1. If any governing scope (document, level, containing/level room record,
///    level wall, target asset, or any participating obstacle asset) attests
///    `UncalibratedScan`, returns `UncalibratedScan`.
/// 2. If the target asset or any participating obstacle asset indicates
///    `CatalogApprox` or relies on fallback default footprint or height,
///    returns `CatalogApprox`.
/// 3. If any governing scope attests `CalibratedScan`, returns `CalibratedScan`.
/// 4. Otherwise returns `Manual`.
pub fn derive_provenance(
    doc: &Document,
    level_rooms: &LevelRooms,
    level_id: Uuid,
    target_asset: Option<&AssetInstance>,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> MeasurementProvenance {
    let pt = target_asset
        .and_then(|a| resolve_asset_box(doc, a, dims_overrides))
        .map(|b| b.center);
    derive_provenance_for_point(
        doc,
        level_rooms,
        level_id,
        pt,
        target_asset,
        None,
        false,
        dims_overrides,
    )
}

// ------------------------------------------------------------------ Level Context

struct WallOpeningEntry {
    aperture: Aperture,
    z_min_mm: f64,
    z_max_mm: f64,
}

struct WallEntry {
    solid: WallSolid,
    height_mm: f64,
    openings: Vec<WallOpeningEntry>,
}

struct JoinEntry {
    members: Vec<(usize, Endpoint)>,
}

struct DoorEntry {
    id: Uuid,
    sector: DoorSector,
    aabb: Aabb,
}

struct ObstacleAssetEntry {
    id: Uuid,
    label: String,
    obb: OrientedBox,
    aabb: Aabb,
}

/// Precomputed per-level obstacle index shared across single and whole-level queries.
struct LevelContext {
    walls: Vec<WallEntry>,
    wall_index: HashMap<Uuid, usize>,
    joins: Vec<JoinEntry>,
    doors: Vec<DoorEntry>,
    /// Walking-height obstacle assets sorted by `aabb.min_x` (tie-broken by UUID).
    assets_by_x: Vec<ObstacleAssetEntry>,
    /// Running prefix max of `aabb.max_x` over `assets_by_x` for O(log N) sweep pruning.
    prefix_max_x: Vec<f64>,
}

impl LevelContext {
    fn build(
        doc: &Document,
        level_id: Uuid,
        dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
    ) -> Self {
        let mut raw_walls: Vec<&Wall> = doc.walls_on_level(level_id).collect();
        raw_walls.sort_by_key(|w| w.id);

        let mut wall_index = HashMap::with_capacity(raw_walls.len());
        let mut walls_vec = Vec::with_capacity(raw_walls.len());
        for (idx, w) in raw_walls.iter().enumerate() {
            wall_index.insert(w.id, idx);
            let solid = WallSolid::new(w.start(), w.end(), w.thickness_mm);
            let mut openings = Vec::new();
            for op in doc.openings_on_wall(w.id) {
                if let Some(aperture) = Aperture::of(op, idx, &solid) {
                    openings.push(WallOpeningEntry {
                        aperture,
                        z_min_mm: op.sill_mm,
                        z_max_mm: op.sill_mm + op.height_mm,
                    });
                }
            }
            walls_vec.push(WallEntry {
                solid,
                height_mm: w.height_mm,
                openings,
            });
        }

        let mut joins = Vec::new();
        for j in doc.joins_on_level(level_id) {
            let members: Vec<(usize, Endpoint)> = j
                .members
                .iter()
                .filter_map(|m| {
                    wall_index.get(&m.wall_id).map(|&wi| {
                        (
                            wi,
                            match m.role {
                                Role::Start => Endpoint::Start,
                                Role::End => Endpoint::End,
                            },
                        )
                    })
                })
                .collect();
            if members.len() >= 2 {
                joins.push(JoinEntry { members });
            }
        }

        let mut raw_doors: Vec<&Opening> = doc
            .openings
            .iter()
            .filter(|o| o.kind == OpeningKind::Door && wall_index.contains_key(&o.host_wall_id))
            .collect();
        raw_doors.sort_by_key(|o| o.id);
        let mut doors = Vec::with_capacity(raw_doors.len());
        for door in raw_doors {
            let wall = raw_walls[wall_index[&door.host_wall_id]];
            if let Some(sector) = DoorSector::from_opening(wall, door) {
                doors.push(DoorEntry {
                    id: door.id,
                    aabb: sector.aabb(),
                    sector,
                });
            }
        }

        let mut assets_by_x: Vec<ObstacleAssetEntry> = doc
            .asset_instances_on_level(level_id)
            .filter(|a| !is_excluded_from_walking_height(a))
            .flat_map(|a| {
                let label = asset_label(a);
                let id = a.id;
                resolve_asset_boxes(doc, a, dims_overrides)
                    .into_iter()
                    .map(move |obb| ObstacleAssetEntry {
                        id,
                        label: label.clone(),
                        aabb: obb.aabb(),
                        obb,
                    })
            })
            .collect();
        assets_by_x.sort_by(|a, b| a.aabb.min_x.total_cmp(&b.aabb.min_x).then(a.id.cmp(&b.id)));

        let mut prefix_max_x = Vec::with_capacity(assets_by_x.len());
        let mut running = f64::NEG_INFINITY;
        for entry in &assets_by_x {
            running = running.max(entry.aabb.max_x);
            prefix_max_x.push(running);
        }

        Self {
            walls: walls_vec,
            wall_index,
            joins,
            doors,
            assets_by_x,
            prefix_max_x,
        }
    }
}

// ------------------------------------------------------------------ Public API

/// Measures spatial clearances for one placed [`AssetInstance`] against its
/// level's physical walls, hinged door swings, and other vertically overlapping
/// walking-height assets.
///
/// Returns `None` if `level_id` does not exist, `asset_id` is not on
/// `level_id`, `threshold_mm` is not finite/positive, or the asset's geometry
/// is degenerate/out-of-bounds.
pub fn measure_asset_clearances(
    doc: &Document,
    level_rooms: &LevelRooms,
    level_id: Uuid,
    asset_id: Uuid,
    threshold_mm: f64,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> Option<AssetClearanceReport> {
    if !threshold_mm.is_finite() || threshold_mm <= 0.0 || threshold_mm > DIMENSION_CAP_MM {
        return None;
    }
    doc.level(level_id)?;
    let asset = doc.asset_instance(asset_id)?;
    if asset.level_id != level_id {
        return None;
    }
    let target_boxes = resolve_asset_boxes(doc, asset, dims_overrides);
    if target_boxes.is_empty() {
        return None;
    }
    let host_wall_id = asset
        .attachment
        .as_ref()
        .and_then(AssetAttachment::host_wall_id);
    let provenance = derive_provenance_for_point(
        doc,
        level_rooms,
        level_id,
        Some(target_boxes[0].center),
        Some(asset),
        Some(asset.id),
        false,
        dims_overrides,
    );
    let ctx = LevelContext::build(doc, level_id, dims_overrides);
    Some(evaluate_boxes(
        &ctx,
        &target_boxes,
        Some(asset.id),
        Some(asset_label(asset)),
        Some(asset.id),
        host_wall_id,
        threshold_mm,
        provenance,
        MAX_SINGLE_NEIGHBOR_CHECKS,
        MAX_LEVEL_WITNESSES,
    ))
}

/// Evaluates an existing [`AssetInstance`] at a proposed interactive pose
/// (e.g. during live drag preview) without mutating `doc`, preserving the
/// asset's uniform scale, resolved dimensions, attachment, and provenance.
pub fn check_asset_proposed_pose(
    doc: &Document,
    level_rooms: &LevelRooms,
    level_id: Uuid,
    asset_id: Uuid,
    proposed: &ProposedAssetPose,
    threshold_mm: f64,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> Option<AssetClearanceReport> {
    if !threshold_mm.is_finite() || threshold_mm <= 0.0 || threshold_mm > DIMENSION_CAP_MM {
        return None;
    }
    doc.level(level_id)?;
    let asset = doc.asset_instance(asset_id)?;
    if asset.level_id != level_id {
        return None;
    }
    let (w, d, h, _) = resolve_asset_dimensions(asset, dims_overrides);
    let scale = if asset.transform.scale_uniform.is_finite() && asset.transform.scale_uniform > 0.0
    {
        asset.transform.scale_uniform
    } else {
        return None;
    };
    let base_pose = resolve_asset_pose(doc, asset, d, h);
    let rotation_deg = proposed.rotation_deg.unwrap_or(base_pose.rotation_deg);
    let elevation_mm = proposed.elevation_mm.unwrap_or(base_pose.elevation_mm);
    let target_boxes = resolve_asset_boxes_at(
        asset,
        proposed.center_mm,
        rotation_deg,
        elevation_mm,
        w,
        d,
        h,
        scale,
    );
    if target_boxes.is_empty() {
        return None;
    }
    let host_wall_id = asset
        .attachment
        .as_ref()
        .and_then(AssetAttachment::host_wall_id);
    let provenance = derive_provenance_for_point(
        doc,
        level_rooms,
        level_id,
        Some(proposed.center_mm),
        Some(asset),
        Some(asset.id),
        false,
        dims_overrides,
    );
    let ctx = LevelContext::build(doc, level_id, dims_overrides);
    Some(evaluate_boxes(
        &ctx,
        &target_boxes,
        Some(asset.id),
        Some(asset_label(asset)),
        Some(asset.id),
        host_wall_id,
        threshold_mm,
        provenance,
        MAX_SINGLE_NEIGHBOR_CHECKS,
        MAX_LEVEL_WITNESSES,
    ))
}

/// Evaluates a hypothetical candidate placement rectangle against `level_id`
/// without mutating `doc`.
///
/// Returns `None` if `level_id` does not exist or `candidate`
/// dimensions/coordinates/threshold are non-finite or out of bounds.
pub fn check_candidate_placement(
    doc: &Document,
    level_rooms: &LevelRooms,
    level_id: Uuid,
    candidate: &CandidatePlacement,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> Option<AssetClearanceReport> {
    check_candidate_placement_with_approximation(
        doc,
        level_rooms,
        level_id,
        candidate,
        false,
        dims_overrides,
    )
}

/// Like [`check_candidate_placement`], allowing callers (such as ABI 28 when
/// `heightMm` was omitted) to flag that the candidate's own dimensions relied
/// on approximate defaults.
pub fn check_candidate_placement_with_approximation(
    doc: &Document,
    level_rooms: &LevelRooms,
    level_id: Uuid,
    candidate: &CandidatePlacement,
    candidate_approximate: bool,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> Option<AssetClearanceReport> {
    if !candidate.threshold_mm.is_finite()
        || candidate.threshold_mm <= 0.0
        || candidate.threshold_mm > DIMENSION_CAP_MM
    {
        return None;
    }
    doc.level(level_id)?;
    let target_box = OrientedBox::from_pose(
        candidate.center_mm,
        candidate.width_mm,
        candidate.depth_mm,
        candidate.rotation_deg,
        candidate.elevation_mm,
        candidate.height_mm,
    )?;
    let provenance = derive_provenance_for_point(
        doc,
        level_rooms,
        level_id,
        Some(target_box.center),
        None,
        candidate.ignore_asset_id,
        candidate_approximate,
        dims_overrides,
    );
    let ctx = LevelContext::build(doc, level_id, dims_overrides);
    Some(evaluate_boxes(
        &ctx,
        &[target_box],
        None,
        None,
        candidate.ignore_asset_id,
        None,
        candidate.threshold_mm,
        provenance,
        MAX_SINGLE_NEIGHBOR_CHECKS,
        MAX_LEVEL_WITNESSES,
    ))
}

/// Evaluates walking-height floor-standing assets on `level_id` in stable
/// UUID order, using AABB sweep-and-prune broad-phase filtering and bounded
/// witness aggregation so dense plans remain safe in native and WASM.
pub fn level_clearance_report(
    doc: &Document,
    level_rooms: &LevelRooms,
    level_id: Uuid,
    threshold_mm: f64,
    dims_overrides: Option<&HashMap<Uuid, AssetDimensions>>,
) -> LevelClearanceReport {
    let safe_threshold =
        if threshold_mm.is_finite() && threshold_mm > 0.0 && threshold_mm <= DIMENSION_CAP_MM {
            threshold_mm
        } else {
            DEFAULT_WALKWAY_THRESHOLD_MM
        };

    let ctx = LevelContext::build(doc, level_id, dims_overrides);

    let mut eligible_assets: Vec<&AssetInstance> = doc
        .asset_instances_on_level(level_id)
        .filter(|a| is_floor_standing_walking_asset(doc, a, dims_overrides))
        .collect();
    eligible_assets.sort_by_key(|a| a.id);

    let mut truncated = false;
    if eligible_assets.len() > MAX_LEVEL_CLEARANCE_ASSETS {
        eligible_assets.truncate(MAX_LEVEL_CLEARANCE_ASSETS);
        truncated = true;
    }

    let overall_prov = derive_provenance_for_point(
        doc,
        level_rooms,
        level_id,
        None,
        None,
        None,
        false,
        dims_overrides,
    );

    let mut reports = Vec::with_capacity(eligible_assets.len());
    let mut pass_count = 0usize;
    let mut tight_count = 0usize;
    let mut blocked_count = 0usize;
    let mut door_swing_collisions = 0usize;
    let mut overall_status = ClearanceStatus::Pass;
    let mut nearest_overall: Option<ClearanceWitness> = None;
    let mut level_witnesses: Vec<ClearanceWitness> = Vec::new();
    let mut seen_asset_pairs: HashSet<(Uuid, Uuid)> = HashSet::new();

    for asset in eligible_assets {
        let target_boxes = resolve_asset_boxes(doc, asset, dims_overrides);
        if target_boxes.is_empty() {
            continue;
        }
        let host_wall_id = asset
            .attachment
            .as_ref()
            .and_then(AssetAttachment::host_wall_id);
        let rep = evaluate_boxes(
            &ctx,
            &target_boxes,
            Some(asset.id),
            Some(asset_label(asset)),
            Some(asset.id),
            host_wall_id,
            safe_threshold,
            overall_prov,
            MAX_LEVEL_NEIGHBOR_CHECKS_PER_ASSET,
            MAX_WITNESSES_PER_ASSET,
        );
        if rep.truncated {
            truncated = true;
        }
        match rep.status {
            ClearanceStatus::Pass => pass_count += 1,
            ClearanceStatus::Tight => tight_count += 1,
            ClearanceStatus::Blocked => blocked_count += 1,
        }
        door_swing_collisions += rep.door_swing_collision_count;
        overall_status = overall_status.worst(rep.status);

        if let Some(nw) = &rep.nearest_witness {
            if nearest_overall
                .as_ref()
                .is_none_or(|cur| compare_witnesses(nw, cur) == Ordering::Less)
            {
                nearest_overall = Some(nw.clone());
            }
        }

        for issue in &rep.issues {
            // Deduplicate symmetric asset-to-asset pairs (A<->B) in whole-level output.
            if let (Some(a_id), ObstacleKind::Asset(b_id)) =
                (issue.target_asset_id, issue.obstacle_kind)
            {
                let pair = if a_id <= b_id {
                    (a_id, b_id)
                } else {
                    (b_id, a_id)
                };
                if !seen_asset_pairs.insert(pair) {
                    continue;
                }
            }
            if insert_bounded_witness(&mut level_witnesses, issue.clone(), MAX_LEVEL_WITNESSES) {
                truncated = true;
            }
        }

        reports.push(rep);
    }

    level_witnesses.sort_by(compare_witnesses);

    LevelClearanceReport {
        level_id,
        threshold_mm: safe_threshold,
        status: overall_status,
        provenance: overall_prov,
        checked_assets: reports.len(),
        pass_count,
        tight_count,
        blocked_count,
        door_swing_collisions,
        nearest_witness: nearest_overall,
        witnesses: level_witnesses,
        assets: reports,
        truncated,
    }
}

/// Inserts `witness` into a bounded witness list of at most `cap` items,
/// keeping the worst/closest witnesses under [`compare_witnesses`].
/// Returns `true` if a witness had to be dropped (truncation occurred).
fn insert_bounded_witness(
    list: &mut Vec<ClearanceWitness>,
    witness: ClearanceWitness,
    cap: usize,
) -> bool {
    if list.len() < cap {
        list.push(witness);
        return false;
    }
    if cap == 0 {
        return true;
    }
    // Find current least-severe/farthest witness in `list`.
    let mut worst_idx = 0usize;
    for i in 1..list.len() {
        if compare_witnesses(&list[i], &list[worst_idx]) == Ordering::Greater {
            worst_idx = i;
        }
    }
    if compare_witnesses(&witness, &list[worst_idx]) == Ordering::Less {
        list[worst_idx] = witness;
    }
    true
}

fn insert_or_improve_witness(
    list: &mut Vec<ClearanceWitness>,
    witness: ClearanceWitness,
    cap: usize,
) -> bool {
    if let Some(existing) = list
        .iter_mut()
        .find(|w| w.obstacle_kind == witness.obstacle_kind)
    {
        if compare_witnesses(&witness, existing) == Ordering::Less {
            *existing = witness;
        }
        return false;
    }
    insert_bounded_witness(list, witness, cap)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_boxes(
    ctx: &LevelContext,
    target_boxes: &[OrientedBox],
    target_asset_id: Option<Uuid>,
    asset_label_opt: Option<String>,
    ignore_asset_id: Option<Uuid>,
    skip_host_wall_id: Option<Uuid>,
    threshold_mm: f64,
    provenance: MeasurementProvenance,
    max_neighbor_checks: usize,
    max_issues: usize,
) -> AssetClearanceReport {
    if target_boxes.len() == 1 {
        let mut hit_doors = HashSet::new();
        return evaluate_box_with_door_ids(
            ctx,
            target_boxes[0],
            target_asset_id,
            asset_label_opt,
            ignore_asset_id,
            skip_host_wall_id,
            threshold_mm,
            provenance,
            max_neighbor_checks,
            max_issues,
            &mut hit_doors,
        );
    }
    let mut nearest_witness: Option<ClearanceWitness> = None;
    let mut issues: Vec<ClearanceWitness> = Vec::new();
    let mut door_swing_collisions: Vec<ClearanceWitness> = Vec::new();
    let mut hit_doors: HashSet<Uuid> = HashSet::new();
    let mut truncated = false;
    for &tb in target_boxes {
        let rep = evaluate_box_with_door_ids(
            ctx,
            tb,
            target_asset_id,
            asset_label_opt.clone(),
            ignore_asset_id,
            skip_host_wall_id,
            threshold_mm,
            provenance,
            max_neighbor_checks,
            max_issues,
            &mut hit_doors,
        );
        if rep.truncated {
            truncated = true;
        }
        if let Some(nw) = rep.nearest_witness {
            if nearest_witness
                .as_ref()
                .is_none_or(|cur| compare_witnesses(&nw, cur) == Ordering::Less)
            {
                nearest_witness = Some(nw);
            }
        }
        for w in rep.issues {
            if insert_or_improve_witness(&mut issues, w, max_issues) {
                truncated = true;
            }
        }
        for d in rep.door_swing_collisions {
            if insert_or_improve_witness(&mut door_swing_collisions, d, MAX_WITNESSES_PER_ASSET) {
                truncated = true;
            }
        }
    }
    issues.sort_by(compare_witnesses);
    door_swing_collisions.sort_by(compare_witnesses);
    let status = issues
        .iter()
        .fold(ClearanceStatus::Pass, |acc, w| acc.worst(w.status));
    let door_swing_collision_count = hit_doors.len();
    AssetClearanceReport {
        asset_id: target_asset_id,
        asset_label: asset_label_opt,
        threshold_mm,
        status,
        provenance,
        nearest_witness,
        issues,
        door_swing_collisions,
        door_swing_collision_count,
        truncated,
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_box_with_door_ids(
    ctx: &LevelContext,
    target_box: OrientedBox,
    target_asset_id: Option<Uuid>,
    asset_label_opt: Option<String>,
    ignore_asset_id: Option<Uuid>,
    skip_host_wall_id: Option<Uuid>,
    threshold_mm: f64,
    provenance: MeasurementProvenance,
    max_neighbor_checks: usize,
    max_issues: usize,
    hit_doors: &mut HashSet<Uuid>,
) -> AssetClearanceReport {
    let target_aabb = target_box.aabb();
    let mut issues: Vec<ClearanceWitness> = Vec::new();
    let mut door_swing_collisions: Vec<ClearanceWitness> = Vec::new();
    let mut door_swing_collision_count = 0usize;
    let mut nearest_witness: Option<ClearanceWitness> = None;
    let mut truncated = false;

    let record_witness = |w: ClearanceWitness,
                          issues: &mut Vec<ClearanceWitness>,
                          nearest: &mut Option<ClearanceWitness>,
                          truncated: &mut bool| {
        if nearest
            .as_ref()
            .is_none_or(|cur| compare_witnesses(&w, cur) == Ordering::Less)
        {
            *nearest = Some(w.clone());
        }
        if w.status != ClearanceStatus::Pass && insert_or_improve_witness(issues, w, max_issues) {
            *truncated = true;
        }
    };

    // 1. Physical wall pieces & wall solid penetration (individual heights & open apertures).
    let mut wall_witnesses = Vec::new();
    collect_wall_witnesses(
        ctx,
        &target_box,
        &target_aabb,
        target_asset_id,
        skip_host_wall_id,
        threshold_mm,
        &mut wall_witnesses,
    );
    for w in wall_witnesses {
        record_witness(w, &mut issues, &mut nearest_witness, &mut truncated);
    }

    // 2. Other walking-height assets on the same level using AABB sweep-and-prune.
    if !ctx.assets_by_x.is_empty() {
        // 2a. Issue sweep: only assets whose AABB lies within `threshold_mm` along X & Y.
        let min_x_bound = target_aabb.min_x - threshold_mm;
        let max_x_bound = target_aabb.max_x + threshold_mm;
        let start_idx = ctx
            .prefix_max_x
            .partition_point(|&mx| mx < min_x_bound - 1e-6);
        let end_idx = ctx
            .assets_by_x
            .partition_point(|e| e.aabb.min_x <= max_x_bound + 1e-6);

        let mut neighbor_checks = 0usize;
        for entry in &ctx.assets_by_x[start_idx..end_idx] {
            if Some(entry.id) == ignore_asset_id {
                continue;
            }
            if entry.aabb.max_x < min_x_bound - 1e-6
                || entry.aabb.min_y > target_aabb.max_y + threshold_mm + 1e-6
                || entry.aabb.max_y < target_aabb.min_y - threshold_mm - 1e-6
            {
                continue;
            }
            if !target_box.overlaps_vertically(entry.obb.z_min_mm, entry.obb.z_max_mm) {
                continue;
            }
            if target_aabb.min_distance_to(&entry.aabb) >= threshold_mm + 1e-6 {
                continue;
            }
            if neighbor_checks >= max_neighbor_checks {
                truncated = true;
                break;
            }
            neighbor_checks += 1;
            let (dist, p_target, p_obs) = obb_signed_distance(&target_box, &entry.obb);
            let status = classify_distance(dist, threshold_mm);
            let witness = ClearanceWitness {
                target_asset_id,
                obstacle_kind: ObstacleKind::Asset(entry.id),
                obstacle_label: Some(entry.label.clone()),
                min_distance_mm: dist,
                target_point_mm: p_target,
                obstacle_point_mm: p_obs,
                threshold_mm,
                status,
            };
            record_witness(witness, &mut issues, &mut nearest_witness, &mut truncated);
        }

        // 2b. If no issue was found (currently passing), check whether a further
        //     asset is closer than the current passing nearest witness. Sort
        //     eligible candidates by AABB-to-target lower bound first so we can
        //     safely early-exit once `lb > best_dist`, and mark `truncated` if
        //     the neighbor budget runs out while closer candidates remain.
        if issues.is_empty() {
            let mut best_dist = nearest_witness
                .as_ref()
                .map_or(f64::INFINITY, |w| w.min_distance_mm);
            let mut candidates: Vec<(f64, usize)> = Vec::new();
            for (idx, entry) in ctx.assets_by_x.iter().enumerate() {
                if Some(entry.id) == ignore_asset_id {
                    continue;
                }
                if entry.aabb.min_x - target_aabb.max_x > best_dist + 1e-6 {
                    break;
                }
                let lb = target_aabb.min_distance_to(&entry.aabb);
                if lb > best_dist + 1e-6 {
                    continue;
                }
                if !target_box.overlaps_vertically(entry.obb.z_min_mm, entry.obb.z_max_mm) {
                    continue;
                }
                candidates.push((lb, idx));
            }
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

            let mut best_asset_witness: Option<ClearanceWitness> = None;
            for (pass_checks, (lb, idx)) in candidates.into_iter().enumerate() {
                if lb > best_dist + 1e-6 {
                    break;
                }
                if pass_checks >= max_neighbor_checks {
                    truncated = true;
                    break;
                }
                let entry = &ctx.assets_by_x[idx];
                let (dist, p_target, p_obs) = obb_signed_distance(&target_box, &entry.obb);
                let witness = ClearanceWitness {
                    target_asset_id,
                    obstacle_kind: ObstacleKind::Asset(entry.id),
                    obstacle_label: Some(entry.label.clone()),
                    min_distance_mm: dist,
                    target_point_mm: p_target,
                    obstacle_point_mm: p_obs,
                    threshold_mm,
                    status: classify_distance(dist, threshold_mm),
                };
                if dist < best_dist - 1e-6
                    || (best_asset_witness.as_ref().is_some_and(|cur| {
                        (dist - cur.min_distance_mm).abs() <= 1e-6
                            && compare_witnesses(&witness, cur) == Ordering::Less
                    }))
                {
                    best_dist = dist;
                    best_asset_witness = Some(witness);
                }
            }
            if let Some(w) = best_asset_witness {
                record_witness(w, &mut issues, &mut nearest_witness, &mut truncated);
            }
        }
    }

    // 3. Hinged door swing sectors on the same level (stable UUID order + AABB pre-filter).
    for door in &ctx.doors {
        if !target_aabb.overlaps(&door.aabb) {
            continue;
        }
        if !target_box.overlaps_vertically(door.sector.z_min_mm, door.sector.z_max_mm) {
            continue;
        }
        if let Some((depth, p_target, p_obs)) = door.sector.check_collision(&target_box) {
            let witness = ClearanceWitness {
                target_asset_id,
                obstacle_kind: ObstacleKind::DoorSwing(door.id),
                obstacle_label: Some("Door swing".to_owned()),
                min_distance_mm: -depth,
                target_point_mm: p_target,
                obstacle_point_mm: p_obs,
                threshold_mm,
                status: ClearanceStatus::Blocked,
            };
            hit_doors.insert(door.id);
            door_swing_collision_count += 1;
            if insert_bounded_witness(
                &mut door_swing_collisions,
                witness.clone(),
                MAX_WITNESSES_PER_ASSET,
            ) {
                truncated = true;
            }
            record_witness(witness, &mut issues, &mut nearest_witness, &mut truncated);
        }
    }

    issues.sort_by(compare_witnesses);
    door_swing_collisions.sort_by(compare_witnesses);

    let status = issues
        .iter()
        .fold(ClearanceStatus::Pass, |acc, w| acc.worst(w.status));

    AssetClearanceReport {
        asset_id: target_asset_id,
        asset_label: asset_label_opt,
        threshold_mm,
        status,
        provenance,
        nearest_witness,
        issues,
        door_swing_collisions,
        door_swing_collision_count,
        truncated,
    }
}

/// Computes physical wall solid pieces for `target_box`'s exact vertical interval
/// `[z_min, z_max]`:
/// - walls whose `[0, height_mm]` does not overlap `target_box` vertically are ignored;
/// - open apertures (doorways, openings, and window cutouts whose vertical clear
///   span `[sill_mm, sill_mm + height_mm]` clears `target_box`) are subtracted
///   from their host wall via [`cuts::wall_pieces`].
#[allow(clippy::too_many_arguments)]
fn collect_wall_witnesses(
    ctx: &LevelContext,
    target_box: &OrientedBox,
    target_aabb: &Aabb,
    target_asset_id: Option<Uuid>,
    skip_host_wall_id: Option<Uuid>,
    threshold_mm: f64,
    out: &mut Vec<ClearanceWitness>,
) {
    if ctx.walls.is_empty() {
        return;
    }

    let skip_host_idx = skip_host_wall_id.and_then(|id| ctx.wall_index.get(&id).copied());
    let skip_host_solid = skip_host_idx.map(|i| ctx.walls[i].solid);

    // 1. Build active physical wall pieces per wall vertically overlapping `target_box`.
    let mut active_wall_flags = vec![false; ctx.walls.len()];
    let mut wall_pieces_list: Vec<(usize, Polygon, Aabb)> = Vec::new();
    let mut active_solids: Vec<WallSolid> = Vec::with_capacity(ctx.walls.len());
    for (idx, w) in ctx.walls.iter().enumerate() {
        active_solids.push(w.solid);
        if !target_box.overlaps_vertically(0.0, w.height_mm) {
            continue;
        }
        active_wall_flags[idx] = true;
        if Some(idx) == skip_host_idx {
            continue;
        }
        let active_cuts: Vec<Aperture> = w
            .openings
            .iter()
            .filter(|op| {
                !target_box.overlaps_vertically(0.0, op.z_min_mm)
                    && !target_box.overlaps_vertically(op.z_max_mm, w.height_mm)
            })
            .map(|op| op.aperture)
            .collect();
        for ring in cuts::wall_pieces(&w.solid, &active_cuts) {
            if ring.len() >= 3 {
                if let Some(aabb) = Aabb::from_points(&ring) {
                    wall_pieces_list.push((idx, Polygon::new(ring), aabb));
                }
            }
        }
    }

    // 2. Build active join patches from member walls that vertically overlap `target_box`.
    let mut join_patches: Vec<(Vec<usize>, Polygon, Aabb)> = Vec::new();
    for join in &ctx.joins {
        let active_members: Vec<JoinMember> = join
            .members
            .iter()
            .filter(|(wi, _)| active_wall_flags[*wi])
            .map(|&(wall, endpoint)| JoinMember { wall, endpoint })
            .collect();
        if active_members.len() < 2 {
            continue;
        }
        if active_members.iter().all(|m| Some(m.wall) == skip_host_idx) {
            continue;
        }
        let spec = JoinSpec {
            members: active_members,
        };
        let hull = walls::join_patch(&active_solids, &spec);
        if hull.len() >= 3 {
            if let Some(aabb) = Aabb::from_points(&hull) {
                let member_ids = spec.members.iter().map(|m| m.wall).collect();
                join_patches.push((member_ids, Polygon::new(hull), aabb));
            }
        }
    }

    // 3. Check strict penetration into any active physical wall piece or join patch.
    let mut best_penetration: Option<(f64, Point, Point)> = None;
    for (_, poly, aabb) in &wall_pieces_list {
        if !target_aabb.overlaps(aabb) {
            continue;
        }
        if let Some((depth, p_target, p_wall)) = obb_polygon_penetration(target_box, poly) {
            if best_penetration.is_none_or(|(best, _, _)| depth > best) {
                best_penetration = Some((depth, p_target, p_wall));
            }
        }
    }
    for (_, poly, aabb) in &join_patches {
        if !target_aabb.overlaps(aabb) {
            continue;
        }
        if let Some((depth, p_target, p_wall)) = obb_polygon_penetration(target_box, poly) {
            if skip_host_solid.is_some_and(|w| point_near_wall_solid_band(p_wall, &w, 2.0)) {
                continue;
            }
            if best_penetration.is_none_or(|(best, _, _)| depth > best) {
                best_penetration = Some((depth, p_target, p_wall));
            }
        }
    }
    if let Some((depth, p_target, p_wall)) = best_penetration {
        out.push(ClearanceWitness {
            target_asset_id,
            obstacle_kind: ObstacleKind::WallFace,
            obstacle_label: Some("Wall".to_owned()),
            min_distance_mm: -depth,
            target_point_mm: p_target,
            obstacle_point_mm: p_wall,
            threshold_mm,
            status: ClearanceStatus::Blocked,
        });
        return;
    }

    // 4. Separated distance: take the single closest boundary edge per physical
    //    wall piece (never reporting a wall's back/outer face as a duplicate
    //    tight witness), then deduplicate collinear faces by quantized line key.
    let mut wall_min_dist: Vec<f64> = vec![f64::INFINITY; ctx.walls.len()];
    let mut per_line: BTreeMap<(i64, i64, i64), (f64, Point, Point)> = BTreeMap::new();

    let mut record_face = |dist: f64, p_target: Point, p_wall: Point, a: Point, b: Point| {
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len = dx.hypot(dy);
        if len <= 1e-6 {
            return;
        }
        let (mut nx, mut ny) = (-dy / len, dx / len);
        if nx < -1e-6 || (nx.abs() <= 1e-6 && ny < 0.0) {
            nx = -nx;
            ny = -ny;
        }
        let offset = nx * a.x + ny * a.y;
        let key = (
            (nx * 1000.0).round() as i64,
            (ny * 1000.0).round() as i64,
            (offset / 2.0).round() as i64,
        );
        per_line
            .entry(key)
            .and_modify(|cur| {
                if dist < cur.0 {
                    *cur = (dist, p_target, p_wall);
                }
            })
            .or_insert((dist, p_target, p_wall));
    };

    for (wall_idx, poly, _) in &wall_pieces_list {
        if let Some((dist, p_target, p_wall, a, b)) = obb_polygon_closest_edge(target_box, poly) {
            if dist < wall_min_dist[*wall_idx] {
                wall_min_dist[*wall_idx] = dist;
            }
            record_face(dist, p_target, p_wall, a, b);
        }
    }

    // Include join patch bevels only when strictly closer than all member walls
    // (handles protruding reflex corners without duplicating interior 90-degree corners).
    for (member_ids, poly, _) in &join_patches {
        if let Some((dist, p_target, p_wall, a, b)) = obb_polygon_closest_edge(target_box, poly) {
            if skip_host_solid.is_some_and(|w| point_near_wall_solid_band(p_wall, &w, 2.0)) {
                continue;
            }
            let min_member = member_ids
                .iter()
                .map(|&wi| wall_min_dist[wi])
                .fold(f64::INFINITY, f64::min);
            if dist + 1e-3 < min_member {
                record_face(dist, p_target, p_wall, a, b);
            }
        }
    }

    let mut best_pass: Option<(f64, Point, Point)> = None;
    for (dist, p_target, p_wall) in per_line.into_values() {
        let status = classify_distance(dist, threshold_mm);
        if status == ClearanceStatus::Pass {
            if best_pass.is_none_or(|(best, _, _)| dist < best) {
                best_pass = Some((dist, p_target, p_wall));
            }
        } else {
            out.push(ClearanceWitness {
                target_asset_id,
                obstacle_kind: ObstacleKind::WallFace,
                obstacle_label: Some("Wall".to_owned()),
                min_distance_mm: dist,
                target_point_mm: p_target,
                obstacle_point_mm: p_wall,
                threshold_mm,
                status,
            });
        }
    }
    if let Some((dist, p_target, p_wall)) = best_pass {
        out.push(ClearanceWitness {
            target_asset_id,
            obstacle_kind: ObstacleKind::WallFace,
            obstacle_label: Some("Wall".to_owned()),
            min_distance_mm: dist,
            target_point_mm: p_target,
            obstacle_point_mm: p_wall,
            threshold_mm,
            status: ClearanceStatus::Pass,
        });
    }
}

fn point_near_wall_solid_band(p: Point, wall: &WallSolid, slack_mm: f64) -> bool {
    let a = wall.start;
    let b = wall.end;
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if len <= 0.0 {
        return false;
    }
    let rx = p.x - a.x;
    let ry = p.y - a.y;
    let along = (rx * dx + ry * dy) / len;
    let perp = (-rx * dy + ry * dx).abs() / len;
    along >= -slack_mm && along <= len + slack_mm && perp <= wall.thickness_mm * 0.5 + slack_mm
}

fn classify_distance(dist_mm: f64, threshold_mm: f64) -> ClearanceStatus {
    if dist_mm < -PENETRATION_EPS_MM {
        ClearanceStatus::Blocked
    } else if dist_mm < threshold_mm - 1e-6 {
        ClearanceStatus::Tight
    } else {
        ClearanceStatus::Pass
    }
}

/// Canonical total ordering for clearance witnesses: worst severity first,
/// then smallest signed distance, then deterministic entity/coordinate ties.
pub fn compare_witnesses(a: &ClearanceWitness, b: &ClearanceWitness) -> Ordering {
    a.status
        .severity_rank()
        .cmp(&b.status.severity_rank())
        .then_with(|| a.min_distance_mm.total_cmp(&b.min_distance_mm))
        .then_with(|| a.obstacle_kind.sort_key().cmp(&b.obstacle_kind.sort_key()))
        .then_with(|| a.target_asset_id.cmp(&b.target_asset_id))
        .then_with(|| a.target_point_mm.x.total_cmp(&b.target_point_mm.x))
        .then_with(|| a.target_point_mm.y.total_cmp(&b.target_point_mm.y))
        .then_with(|| a.obstacle_point_mm.x.total_cmp(&b.obstacle_point_mm.x))
        .then_with(|| a.obstacle_point_mm.y.total_cmp(&b.obstacle_point_mm.y))
}

// ------------------------------------------------------------------ 2D Primitives

#[inline]
fn dist2(a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    dx * dx + dy * dy
}

fn closest_point_on_segment(p: Point, a: Point, b: Point) -> Point {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len2 = dx * dx + dy * dy;
    if len2 <= 0.0 {
        return a;
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    Point::new(a.x + dx * t, a.y + dy * t)
}

fn segment_intersection_params(a1: Point, b1: Point, a2: Point, b2: Point) -> Option<(f64, f64)> {
    let d1x = b1.x - a1.x;
    let d1y = b1.y - a1.y;
    let d2x = b2.x - a2.x;
    let d2y = b2.y - a2.y;
    let denom = d1x * d2y - d1y * d2x;
    if denom.abs() <= 1e-12 {
        return None;
    }
    let rx = a2.x - a1.x;
    let ry = a2.y - a1.y;
    let t = (rx * d2y - ry * d2x) / denom;
    let u = (rx * d1y - ry * d1x) / denom;
    if (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u) {
        Some((t.clamp(0.0, 1.0), u.clamp(0.0, 1.0)))
    } else {
        None
    }
}

fn segments_intersect_point(a1: Point, b1: Point, a2: Point, b2: Point) -> Option<Point> {
    let o1 = orientation(a1, b1, a2);
    let o2 = orientation(a1, b1, b2);
    let o3 = orientation(a2, b2, a1);
    let o4 = orientation(a2, b2, b1);

    if o1 != o2 && o3 != o4 {
        if let Some((t, _)) = segment_intersection_params(a1, b1, a2, b2) {
            return Some(Point::new(
                a1.x + (b1.x - a1.x) * t,
                a1.y + (b1.y - a1.y) * t,
            ));
        }
    }
    let on_seg = |a: Point, b: Point, p: Point| {
        p.x >= a.x.min(b.x) - 1e-9
            && p.x <= a.x.max(b.x) + 1e-9
            && p.y >= a.y.min(b.y) - 1e-9
            && p.y <= a.y.max(b.y) + 1e-9
    };
    if o1 == Orientation::Collinear && on_seg(a1, b1, a2) {
        return Some(a2);
    }
    if o2 == Orientation::Collinear && on_seg(a1, b1, b2) {
        return Some(b2);
    }
    if o3 == Orientation::Collinear && on_seg(a2, b2, a1) {
        return Some(a1);
    }
    if o4 == Orientation::Collinear && on_seg(a2, b2, b1) {
        return Some(b1);
    }
    None
}

fn segment_to_segment_distance(a1: Point, b1: Point, a2: Point, b2: Point) -> (f64, Point, Point) {
    if let Some(p) = segments_intersect_point(a1, b1, a2, b2) {
        return (0.0, p, p);
    }
    let candidates = [
        (a1, closest_point_on_segment(a1, a2, b2)),
        (b1, closest_point_on_segment(b1, a2, b2)),
        (closest_point_on_segment(a2, a1, b1), a2),
        (closest_point_on_segment(b2, a1, b1), b2),
    ];
    let mut best = candidates[0];
    let mut best_d2 = dist2(best.0, best.1);
    for c in candidates.into_iter().skip(1) {
        let d2 = dist2(c.0, c.1);
        if d2 < best_d2 {
            best_d2 = d2;
            best = c;
        }
    }
    (best_d2.sqrt(), best.0, best.1)
}

/// Minimum non-negative Euclidean distance between `obb` and segment `a -> b`.
fn obb_segment_distance(obb: &OrientedBox, a: Point, b: Point) -> (f64, Point, Point) {
    if obb.contains_point(a) {
        return (0.0, a, a);
    }
    if obb.contains_point(b) {
        return (0.0, b, b);
    }
    let mut best_d = f64::INFINITY;
    let mut best_p = obb.center;
    let mut best_q = a;
    if obb.is_round() {
        let verts = obb.footprint_vertices();
        let n = verts.len();
        for i in 0..n {
            let (d, p, q) = segment_to_segment_distance(verts[i], verts[(i + 1) % n], a, b);
            if d < best_d {
                best_d = d;
                best_p = p;
                best_q = q;
                if best_d == 0.0 {
                    break;
                }
            }
        }
    } else {
        for (e0, e1) in obb.edges() {
            let (d, p, q) = segment_to_segment_distance(e0, e1, a, b);
            if d < best_d {
                best_d = d;
                best_p = p;
                best_q = q;
                if best_d == 0.0 {
                    break;
                }
            }
        }
    }
    (best_d, best_p, best_q)
}

/// Returns `(min_dist, target_pt, poly_pt, edge_a, edge_b)` for the single
/// closest boundary edge of `poly` to `obb`.
fn obb_polygon_closest_edge(
    obb: &OrientedBox,
    poly: &Polygon,
) -> Option<(f64, Point, Point, Point, Point)> {
    let mut best: Option<(f64, Point, Point, Point, Point)> = None;
    for ring in std::iter::once(&poly.outer).chain(poly.holes.iter()) {
        if ring.len() < 2 {
            continue;
        }
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            if a.distance_to(b) <= 1e-6 {
                continue;
            }
            let (d, p_target, p_edge) = obb_segment_distance(obb, a, b);
            if best.is_none_or(|cur| d < cur.0) {
                best = Some((d, p_target, p_edge, a, b));
            }
        }
    }
    best
}

/// Clips two support features `(a0..a1)` at projection `a_proj` and `(b0..b1)`
/// at projection `b_proj` along unit axis `n` (oriented from target toward
/// obstacle) using tangential axis `t = (-n.1, n.0)`.
///
/// Guarantees:
/// - `p_target` lies on segment `[a0, a1]` (on target's boundary),
/// - `p_obs` lies on segment `[b0, b1]` (on obstacle's boundary),
/// - `(p_obs - p_target) · n == b_proj - a_proj == -min_overlap`.
fn clip_support_features(
    n: (f64, f64),
    a_proj: f64,
    a0: Point,
    a1: Point,
    b_proj: f64,
    b0: Point,
    b1: Point,
) -> (Point, Point) {
    let t = (-n.1, n.0);
    let ta0 = a0.x * t.0 + a0.y * t.1;
    let ta1 = a1.x * t.0 + a1.y * t.1;
    let (ta_min, ta_max) = if ta0 <= ta1 { (ta0, ta1) } else { (ta1, ta0) };

    let tb0 = b0.x * t.0 + b0.y * t.1;
    let tb1 = b1.x * t.0 + b1.y * t.1;
    let (tb_min, tb_max) = if tb0 <= tb1 { (tb0, tb1) } else { (tb1, tb0) };

    let (t_target, t_obs) = if ta_min <= tb_max && tb_min <= ta_max {
        let mid = (ta_min.max(tb_min) + ta_max.min(tb_max)) * 0.5;
        (mid, mid)
    } else if ta_max < tb_min {
        (ta_max, tb_min)
    } else {
        (ta_min, tb_max)
    };

    let p_target = Point::new(n.0 * a_proj + t.0 * t_target, n.1 * a_proj + t.1 * t_target);
    let p_obs = Point::new(n.0 * b_proj + t.0 * t_obs, n.1 * b_proj + t.1 * t_obs);
    (p_target, p_obs)
}

/// Signed distance between two oriented 2D shapes (boxes or round convex polygons):
/// - positive gap with exact closest boundary witness points when separated;
/// - `0.0` when flush-touching;
/// - negative minimum penetration depth (`-overlap_mm`) with exact clipped
///   support contact points lying on the respective facing boundaries of `a`
///   and `b` when strictly overlapping (including full containment).
fn obb_signed_distance(a: &OrientedBox, b: &OrientedBox) -> (f64, Point, Point) {
    if a.is_round() || b.is_round() {
        return convex_footprint_signed_distance(a, b);
    }
    let axes = [a.u, a.v, b.u, b.v];
    let dx = b.center.x - a.center.x;
    let dy = b.center.y - a.center.y;

    let mut min_overlap = f64::INFINITY;
    let mut min_axis = a.u;
    let mut separated = false;

    for (ax, ay) in axes {
        let proj = (dx * ax + dy * ay).abs();
        let ra =
            a.half_w * (a.u.0 * ax + a.u.1 * ay).abs() + a.half_d * (a.v.0 * ax + a.v.1 * ay).abs();
        let rb =
            b.half_w * (b.u.0 * ax + b.u.1 * ay).abs() + b.half_d * (b.v.0 * ax + b.v.1 * ay).abs();
        let overlap = (ra + rb) - proj;
        if overlap <= PENETRATION_EPS_MM {
            separated = true;
            break;
        }
        if overlap < min_overlap {
            min_overlap = overlap;
            min_axis = (ax, ay);
        }
    }

    if separated {
        let mut best_d = f64::INFINITY;
        let mut best_pa = a.center;
        let mut best_pb = b.center;
        for (a0, a1) in a.edges() {
            for (b0, b1) in b.edges() {
                let (d, pa, pb) = segment_to_segment_distance(a0, a1, b0, b1);
                if d < best_d {
                    best_d = d;
                    best_pa = pa;
                    best_pb = pb;
                }
            }
        }
        return (best_d, best_pa, best_pb);
    }

    // Orient MTV axis `n` from target `a` toward obstacle `b`.
    let n = if dx * min_axis.0 + dy * min_axis.1 >= 0.0 {
        min_axis
    } else {
        (-min_axis.0, -min_axis.1)
    };
    let (a_max, a0, a1) = a.support_feature(n);
    let (b_neg_min, b0, b1) = b.support_feature((-n.0, -n.1));
    let b_min = -b_neg_min;
    let (p_target, p_obs) = clip_support_features(n, a_max, a0, a1, b_min, b0, b1);
    (-min_overlap, p_target, p_obs)
}

/// Exact SAT + separation signed distance when at least one operand is a round
/// convex polygon (`round_segments >= 8`).
fn convex_footprint_signed_distance(a: &OrientedBox, b: &OrientedBox) -> (f64, Point, Point) {
    let va = a.footprint_vertices();
    let vb = b.footprint_vertices();
    let mut axes: Vec<(f64, f64)> = Vec::with_capacity(va.len() + vb.len());
    let mut push_poly_normals = |verts: &[Point]| {
        let n = verts.len();
        for i in 0..n {
            let p0 = verts[i];
            let p1 = verts[(i + 1) % n];
            let nx = p1.y - p0.y;
            let ny = -(p1.x - p0.x);
            let len = nx.hypot(ny);
            if len > 1e-9 {
                axes.push((nx / len, ny / len));
            }
        }
    };
    push_poly_normals(&va);
    push_poly_normals(&vb);

    let mut min_overlap = f64::INFINITY;
    let mut best_n = a.u;
    let mut separated = false;

    for axis in axes {
        let (a_min, a_max) = a.project_interval(axis);
        let (b_min, b_max) = b.project_interval(axis);
        let overlap_pos = a_max - b_min; // move `a` along `-axis`
        let overlap_neg = b_max - a_min; // move `a` along `+axis`
        if overlap_pos <= PENETRATION_EPS_MM || overlap_neg <= PENETRATION_EPS_MM {
            separated = true;
            break;
        }
        if overlap_pos < min_overlap {
            min_overlap = overlap_pos;
            best_n = axis;
        }
        if overlap_neg < min_overlap {
            min_overlap = overlap_neg;
            best_n = (-axis.0, -axis.1);
        }
    }

    if separated {
        let mut best_d = f64::INFINITY;
        let mut best_pa = a.center;
        let mut best_pb = b.center;
        let na = va.len();
        let nb = vb.len();
        for i in 0..na {
            let a0 = va[i];
            let a1 = va[(i + 1) % na];
            for j in 0..nb {
                let (d, pa, pb) = segment_to_segment_distance(a0, a1, vb[j], vb[(j + 1) % nb]);
                if d < best_d {
                    best_d = d;
                    best_pa = pa;
                    best_pb = pb;
                }
            }
        }
        return (best_d, best_pa, best_pb);
    }

    let (a_max, a0, a1) = a.support_feature(best_n);
    let (b_neg_min, b0, b1) = b.support_feature((-best_n.0, -best_n.1));
    let b_min = -b_neg_min;
    let (p_target, p_obs) = clip_support_features(best_n, a_max, a0, a1, b_min, b0, b1);
    (-min_overlap, p_target, p_obs)
}

fn polygon_contains(p: Point, poly: &Polygon) -> Containment {
    match classify_point(p, &poly.outer) {
        Containment::Outside => Containment::Outside,
        Containment::Boundary => Containment::Boundary,
        Containment::Inside => {
            for hole in &poly.holes {
                match classify_point(p, hole) {
                    Containment::Boundary => return Containment::Boundary,
                    Containment::Inside => return Containment::Outside,
                    Containment::Outside => {}
                }
            }
            Containment::Inside
        }
    }
}

fn nearest_point_on_polygon_boundary(p: Point, poly: &Polygon) -> (f64, Point) {
    let mut best_d2 = f64::INFINITY;
    let mut best_pt = p;
    for ring in std::iter::once(&poly.outer).chain(poly.holes.iter()) {
        for i in 0..ring.len() {
            let q = closest_point_on_segment(p, ring[i], ring[(i + 1) % ring.len()]);
            let d2 = dist2(p, q);
            if d2 < best_d2 {
                best_d2 = d2;
                best_pt = q;
            }
        }
    }
    (best_d2.sqrt(), best_pt)
}

/// Checks if `obb` strictly penetrates `poly` (a wall solid polygon).
/// Returns `Some((penetration_depth_mm, target_pt, wall_boundary_pt))` when
/// overlapping with positive depth.
fn obb_polygon_penetration(obb: &OrientedBox, poly: &Polygon) -> Option<(f64, Point, Point)> {
    let mut deepest: Option<(f64, Point, Point)> = None;

    let mut test_point_in_poly = |p: Point| {
        if polygon_contains(p, poly) == Containment::Inside {
            let (d, wall_pt) = nearest_point_on_polygon_boundary(p, poly);
            if d > PENETRATION_EPS_MM && deepest.is_none_or(|(best, _, _)| d > best) {
                deepest = Some((d, p, wall_pt));
            }
        }
    };

    let verts = obb.footprint_vertices();
    let nv = verts.len();
    for &c in &verts {
        test_point_in_poly(c);
    }
    test_point_in_poly(obb.center);

    // Check edge intersections to catch an OBB/polygon crossing straight through a thin wall
    // even when all vertices lie outside the wall solid.
    for i in 0..nv {
        let e0 = verts[i];
        let e1 = verts[(i + 1) % nv];
        let mut ts = vec![0.0, 1.0];
        for ring in std::iter::once(&poly.outer).chain(poly.holes.iter()) {
            for j in 0..ring.len() {
                let a = ring[j];
                let b = ring[(j + 1) % ring.len()];
                if let Some((t, _)) = segment_intersection_params(e0, e1, a, b) {
                    if t > 0.0 && t < 1.0 {
                        ts.push(t);
                    }
                }
            }
        }
        ts.sort_by(|x, y| x.total_cmp(y));
        for w in ts.windows(2) {
            let tm = (w[0] + w[1]) * 0.5;
            let mid = Point::new(e0.x + (e1.x - e0.x) * tm, e0.y + (e1.y - e0.y) * tm);
            test_point_in_poly(mid);
        }
    }

    // Also check polygon vertices strictly inside the footprint (e.g. an L-corner protruding in).
    for ring in std::iter::once(&poly.outer).chain(poly.holes.iter()) {
        for &v in ring {
            if obb.strictly_contains_point(v) {
                let target_pt = obb.closest_point(v);
                let mut edge_d = f64::INFINITY;
                let mut edge_pt = target_pt;
                for i in 0..nv {
                    let q = closest_point_on_segment(v, verts[i], verts[(i + 1) % nv]);
                    let d = v.distance_to(q);
                    if d < edge_d {
                        edge_d = d;
                        edge_pt = q;
                    }
                }
                if edge_d > PENETRATION_EPS_MM && deepest.is_none_or(|(best, _, _)| edge_d > best) {
                    deepest = Some((edge_d, edge_pt, v));
                }
            }
        }
    }

    deepest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rooms;
    use domowik_format::{
        AssetInstance, Document, InstanceTransform, JoinMember, Level, Opening, Role, Wall,
        WallJoin,
    };

    fn dummy_digest() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    /// 4000 x 3000 closed room with 200 mm walls -> clear interior [100, 3900] x [100, 2900].
    fn sample_room() -> (Document, Uuid, Vec<Uuid>) {
        let mut doc = Document::new();
        let level = Level::new("Ground");
        let level_id = level.id;
        doc.levels.push(level);
        let corners = [
            (0.0, 0.0),
            (4000.0, 0.0),
            (4000.0, 3000.0),
            (0.0, 3000.0),
            (0.0, 0.0),
        ];
        let mut wall_ids = Vec::new();
        for pair in corners.windows(2) {
            let wall = Wall::new(
                level_id,
                Point::new(pair[0].0, pair[0].1),
                Point::new(pair[1].0, pair[1].1),
                200.0,
                2500.0,
            );
            wall_ids.push(wall.id);
            doc.walls.push(wall);
        }
        for i in 0..4 {
            doc.joins.push(WallJoin::new(vec![
                JoinMember::new(wall_ids[i], Role::End),
                JoinMember::new(wall_ids[(i + 1) % 4], Role::Start),
            ]));
        }
        (doc, level_id, wall_ids)
    }

    fn make_asset(
        level_id: Uuid,
        name: &str,
        pos: [f64; 2],
        footprint: [f64; 2],
        height_mm: f64,
        rotation_deg: f64,
        dims: &mut HashMap<Uuid, AssetDimensions>,
    ) -> AssetInstance {
        let id = Uuid::now_v7();
        dims.insert(
            id,
            AssetDimensions::exact(footprint[0], footprint[1], height_mm),
        );
        AssetInstance {
            id,
            level_id,
            source: domowik_format::AssetSource::from_legacy_digest(dummy_digest()),
            transform: InstanceTransform {
                translation_mm: pos,
                scale_uniform: 1.0,
                rotation_deg,
                unknown: Default::default(),
            },
            display_name: Some(name.to_owned()),
            attachment: Some(AssetAttachment::Floor),
            role: Some(AssetRole::Furniture),
            unknown: Default::default(),
        }
    }

    #[test]
    fn clear_walkway_passes_with_exact_wall_witness() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let table = make_asset(
            level_id,
            "Table",
            [2000.0, 1500.0],
            [1000.0, 800.0],
            750.0,
            0.0,
            &mut dims,
        );
        let id = table.id;
        doc.asset_instances.push(table);

        let level_rooms = rooms::project_level(&doc, level_id);
        let report = measure_asset_clearances(
            &doc,
            &level_rooms,
            level_id,
            id,
            DEFAULT_WALKWAY_THRESHOLD_MM,
            Some(&dims),
        )
        .expect("report");

        assert_eq!(report.status, ClearanceStatus::Pass);
        assert_eq!(report.provenance, MeasurementProvenance::Manual);
        assert!(report.issues.is_empty());
        assert!(report.door_swing_collisions.is_empty());
        let w = report.nearest_witness.expect("nearest witness");
        assert_eq!(w.obstacle_kind, ObstacleKind::WallFace);
        assert!(
            (w.min_distance_mm - 1000.0).abs() < 1e-3,
            "got {}",
            w.min_distance_mm
        );
    }

    #[test]
    fn tight_walkway_is_classified_as_tight() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let table = make_asset(
            level_id,
            "Table",
            [2000.0, 1110.0],
            [1000.0, 800.0],
            750.0,
            0.0,
            &mut dims,
        );
        let id = table.id;
        doc.asset_instances.push(table);

        let level_rooms = rooms::project_level(&doc, level_id);
        let report = measure_asset_clearances(&doc, &level_rooms, level_id, id, 800.0, Some(&dims))
            .expect("report");

        assert_eq!(report.status, ClearanceStatus::Tight);
        assert_eq!(report.issues.len(), 1);
        let w = &report.issues[0];
        assert_eq!(w.obstacle_kind, ObstacleKind::WallFace);
        assert_eq!(w.status, ClearanceStatus::Tight);
        assert!(
            (w.min_distance_mm - 610.0).abs() < 1e-3,
            "got {}",
            w.min_distance_mm
        );
    }

    #[test]
    fn overlapping_furniture_is_blocked_with_negative_distance() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let sofa = make_asset(
            level_id,
            "Sofa",
            [2000.0, 1500.0],
            [1200.0, 800.0],
            850.0,
            0.0,
            &mut dims,
        );
        let chair = make_asset(
            level_id,
            "Chair",
            [2450.0, 1500.0],
            [600.0, 600.0],
            800.0,
            0.0,
            &mut dims,
        );
        let sofa_id = sofa.id;
        let chair_id = chair.id;
        doc.asset_instances.push(sofa);
        doc.asset_instances.push(chair);

        let level_rooms = rooms::project_level(&doc, level_id);
        let report =
            measure_asset_clearances(&doc, &level_rooms, level_id, sofa_id, 800.0, Some(&dims))
                .expect("report");

        assert_eq!(report.status, ClearanceStatus::Blocked);
        let hit = report
            .issues
            .iter()
            .find(|w| w.obstacle_kind == ObstacleKind::Asset(chair_id))
            .expect("asset overlap witness");
        assert_eq!(hit.status, ClearanceStatus::Blocked);
        assert!(
            (hit.min_distance_mm - (-450.0)).abs() < 1e-3,
            "got {}",
            hit.min_distance_mm
        );
    }

    #[test]
    fn door_swing_collision_is_blocked_and_clear_door_does_not_flag() {
        let (mut doc, level_id, wall_ids) = sample_room();
        let mut dims = HashMap::new();
        let door = Opening::door(wall_ids[0], 0.5, 900.0, 2100.0, 200.0);
        let door_id = door.id;
        doc.openings.push(door);

        let blocking = make_asset(
            level_id,
            "Shoe Rack",
            [1900.0, 600.0],
            [600.0, 400.0],
            700.0,
            0.0,
            &mut dims,
        );
        let blocking_id = blocking.id;
        doc.asset_instances.push(blocking);

        let level_rooms = rooms::project_level(&doc, level_id);
        let report = measure_asset_clearances(
            &doc,
            &level_rooms,
            level_id,
            blocking_id,
            800.0,
            Some(&dims),
        )
        .expect("report");
        assert_eq!(report.status, ClearanceStatus::Blocked);
        assert_eq!(report.door_swing_collisions.len(), 1);
        assert_eq!(
            report.door_swing_collisions[0].obstacle_kind,
            ObstacleKind::DoorSwing(door_id)
        );
        assert!(report.door_swing_collisions[0].min_distance_mm < 0.0);

        doc.asset_instances[0].transform.translation_mm = [2000.0, 1800.0];
        let clear_rep = measure_asset_clearances(
            &doc,
            &level_rooms,
            level_id,
            blocking_id,
            800.0,
            Some(&dims),
        )
        .expect("report");
        assert!(clear_rep.door_swing_collisions.is_empty());
        assert_eq!(clear_rep.status, ClearanceStatus::Pass);
    }

    #[test]
    fn rug_and_ceiling_fixtures_are_excluded_from_walking_obstacles() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let table = make_asset(
            level_id,
            "Table",
            [2000.0, 1500.0],
            [1000.0, 800.0],
            750.0,
            0.0,
            &mut dims,
        );
        let table_id = table.id;
        doc.asset_instances.push(table);

        let mut rug = make_asset(
            level_id,
            "Area Rug",
            [2000.0, 1500.0],
            [2400.0, 1800.0],
            10.0,
            0.0,
            &mut dims,
        );
        rug.attachment = Some(AssetAttachment::FloorSurface { thickness_mm: 10.0 });
        rug.role = Some(AssetRole::Rug);
        doc.asset_instances.push(rug);

        let mut lamp = make_asset(
            level_id,
            "Pendant",
            [2000.0, 1500.0],
            [500.0, 500.0],
            350.0,
            0.0,
            &mut dims,
        );
        lamp.attachment = Some(AssetAttachment::Ceiling {
            drop_mm: 200.0,
            ceiling_height_mm: None,
        });
        lamp.role = Some(AssetRole::LampCeiling);
        doc.asset_instances.push(lamp);

        let level_rooms = rooms::project_level(&doc, level_id);
        let report =
            measure_asset_clearances(&doc, &level_rooms, level_id, table_id, 800.0, Some(&dims))
                .expect("report");
        assert_eq!(report.status, ClearanceStatus::Pass);
        assert!(report.issues.is_empty());

        let lvl = level_clearance_report(&doc, &level_rooms, level_id, 800.0, Some(&dims));
        assert_eq!(lvl.checked_assets, 1);
        assert_eq!(lvl.pass_count, 1);
        assert!(
            lvl.nearest_witness.is_some(),
            "passing level retains nearest witness"
        );
    }

    #[test]
    fn wall_mounted_upper_cabinet_does_not_collide_with_counter_below() {
        let (mut doc, level_id, wall_ids) = sample_room();
        let mut dims = HashMap::new();
        let counter = make_asset(
            level_id,
            "Counter",
            [2000.0, 400.0],
            [1200.0, 600.0],
            850.0,
            0.0,
            &mut dims,
        );
        let counter_id = counter.id;
        doc.asset_instances.push(counter);

        let mut upper = make_asset(
            level_id,
            "Upper Cabinet",
            [2000.0, 400.0],
            [1200.0, 350.0],
            700.0,
            0.0,
            &mut dims,
        );
        upper.attachment = Some(AssetAttachment::Wall {
            host_wall_id: wall_ids[0],
            side: Side::Left,
            u: 0.5,
            elevation_mm: 1500.0,
            inset_mm: 0.0,
        });
        let upper_id = upper.id;
        doc.asset_instances.push(upper);

        let level_rooms = rooms::project_level(&doc, level_id);
        let rep =
            measure_asset_clearances(&doc, &level_rooms, level_id, counter_id, 800.0, Some(&dims))
                .expect("report");
        assert!(
            !rep.issues
                .iter()
                .any(|w| w.obstacle_kind == ObstacleKind::Asset(upper_id)),
            "vertically separated upper cabinet must not collide with counter"
        );
    }

    #[test]
    fn rotated_obb_to_obb_and_wall_distances_are_accurate() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let sq1 = make_asset(
            level_id,
            "Square 1",
            [2000.0, 1500.0],
            [1000.0, 1000.0],
            750.0,
            45.0,
            &mut dims,
        );
        let sq1_id = sq1.id;
        doc.asset_instances.push(sq1);

        let level_rooms = rooms::project_level(&doc, level_id);
        let rep =
            measure_asset_clearances(&doc, &level_rooms, level_id, sq1_id, 800.0, Some(&dims))
                .expect("report");
        let expected_wall_gap = 1400.0 - 500.0 * std::f64::consts::SQRT_2;
        assert_eq!(rep.status, ClearanceStatus::Tight);
        let w = rep.nearest_witness.expect("nearest");
        assert!(
            (w.min_distance_mm - expected_wall_gap).abs() < 1e-2,
            "expected {expected_wall_gap}, got {}",
            w.min_distance_mm
        );

        let cx2 = 2000.0 + 1000.0 * std::f64::consts::SQRT_2 + 300.0;
        let sq2 = make_asset(
            level_id,
            "Square 2",
            [cx2, 1500.0],
            [1000.0, 1000.0],
            750.0,
            45.0,
            &mut dims,
        );
        let sq2_id = sq2.id;
        doc.asset_instances.push(sq2);

        let rep2 =
            measure_asset_clearances(&doc, &level_rooms, level_id, sq1_id, 800.0, Some(&dims))
                .expect("report");
        let box_w = rep2
            .issues
            .iter()
            .find(|w| w.obstacle_kind == ObstacleKind::Asset(sq2_id))
            .expect("box-to-box witness");
        assert!(
            (box_w.min_distance_mm - 300.0).abs() < 1e-2,
            "expected 300.0, got {}",
            box_w.min_distance_mm
        );
    }

    #[test]
    fn candidate_placement_checks_without_mutating_document() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let existing = make_asset(
            level_id,
            "Existing",
            [1200.0, 1500.0],
            [800.0, 800.0],
            800.0,
            0.0,
            &mut dims,
        );
        doc.asset_instances.push(existing);

        let level_rooms = rooms::project_level(&doc, level_id);
        let before = doc.clone();

        let cand = CandidatePlacement {
            center_mm: Point::new(2500.0, 1500.0),
            width_mm: 800.0,
            depth_mm: 800.0,
            rotation_deg: 0.0,
            elevation_mm: 0.0,
            height_mm: 800.0,
            threshold_mm: 800.0,
            ignore_asset_id: None,
        };
        let rep = check_candidate_placement(&doc, &level_rooms, level_id, &cand, Some(&dims))
            .expect("candidate report");
        assert_eq!(doc, before, "document must not be mutated");
        assert_eq!(rep.asset_id, None);
        assert_eq!(rep.status, ClearanceStatus::Tight);
        let nearest = rep.nearest_witness.expect("nearest");
        assert!((nearest.min_distance_mm - 500.0).abs() < 1e-3);
    }

    #[test]
    fn fallback_dimensions_yield_catalog_approx_provenance() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let asset = make_asset(
            level_id,
            "Desk",
            [2000.0, 1500.0],
            [1000.0, 600.0],
            750.0,
            0.0,
            &mut dims,
        );
        let asset_id = asset.id;
        doc.asset_instances.push(asset);

        let level_rooms = rooms::project_level(&doc, level_id);
        assert_eq!(
            derive_provenance(
                &doc,
                &level_rooms,
                level_id,
                doc.asset_instance(asset_id),
                Some(&dims),
            ),
            MeasurementProvenance::Manual
        );
        assert_eq!(
            derive_provenance(
                &doc,
                &level_rooms,
                level_id,
                doc.asset_instance(asset_id),
                None
            ),
            MeasurementProvenance::CatalogApprox
        );
    }

    // ---------------- P1.1: Provenance propagation across obstacles & missing heights

    #[test]
    fn obstacle_with_fallback_dimensions_or_approximate_dims_downgrades_provenance() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        // Manually measured sofa with explicit exact dimensions.
        let sofa = make_asset(
            level_id,
            "Manual Sofa",
            [1200.0, 1500.0],
            [1000.0, 800.0],
            850.0,
            0.0,
            &mut dims,
        );
        let sofa_id = sofa.id;
        doc.asset_instances.push(sofa);

        // Neighboring cabinet missing dimensions (omitted from dims & unknown -> CatalogApprox).
        let cabinet_no_fp = AssetInstance {
            id: Uuid::now_v7(),
            level_id,
            source: domowik_format::AssetSource::from_legacy_digest(dummy_digest()),
            transform: InstanceTransform {
                translation_mm: [3050.0, 1500.0],
                scale_uniform: 1.0,
                rotation_deg: 0.0,
                unknown: Default::default(),
            },
            display_name: Some("Unmeasured Cabinet".into()),
            attachment: Some(AssetAttachment::Floor),
            role: Some(AssetRole::Furniture),
            unknown: Default::default(),
        };
        doc.asset_instances.push(cabinet_no_fp);

        let level_rooms = rooms::project_level(&doc, level_id);
        let asset_rep =
            measure_asset_clearances(&doc, &level_rooms, level_id, sofa_id, 800.0, Some(&dims))
                .expect("asset report");
        assert_eq!(
            asset_rep.provenance,
            MeasurementProvenance::CatalogApprox,
            "manual sofa next to unmeasured cabinet must NOT report Manual provenance"
        );

        // Candidate query against the same level must also downgrade to CatalogApprox!
        let cand = CandidatePlacement {
            center_mm: Point::new(1200.0, 1500.0),
            width_mm: 1000.0,
            depth_mm: 800.0,
            rotation_deg: 0.0,
            elevation_mm: 0.0,
            height_mm: 850.0,
            threshold_mm: 800.0,
            ignore_asset_id: Some(sofa_id),
        };
        let cand_rep = check_candidate_placement(&doc, &level_rooms, level_id, &cand, Some(&dims))
            .expect("candidate report");
        assert_eq!(cand_rep.provenance, MeasurementProvenance::CatalogApprox);

        // Remove the cabinet and mark sofa's override as approximate -> still CatalogApprox.
        doc.asset_instances.pop();
        dims.insert(sofa_id, AssetDimensions::approximate(1000.0, 800.0, 900.0));
        let approx_rep =
            measure_asset_clearances(&doc, &level_rooms, level_id, sofa_id, 800.0, Some(&dims))
                .expect("approx report");
        assert_eq!(approx_rep.provenance, MeasurementProvenance::CatalogApprox);
    }

    // ---------------- P1.3: Dense-plan broad-phase & bounded witnesses

    #[test]
    fn dense_overlapping_plan_is_bounded_and_reports_truncation() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        for i in 0..2_000 {
            let x = 1500.0 + (i % 10) as f64 * 10.0;
            let y = 1200.0 + ((i / 10) % 10) as f64 * 10.0;
            let a = make_asset(
                level_id,
                &format!("Item {i}"),
                [x, y],
                [600.0, 600.0],
                800.0,
                0.0,
                &mut dims,
            );
            doc.asset_instances.push(a);
        }

        let level_rooms = rooms::project_level(&doc, level_id);
        let rep = level_clearance_report(&doc, &level_rooms, level_id, 800.0, Some(&dims));
        assert!(
            rep.truncated,
            "2000 overlapping assets must flag truncation"
        );
        assert_eq!(rep.checked_assets, MAX_LEVEL_CLEARANCE_ASSETS);
        assert!(
            rep.witnesses.len() <= MAX_LEVEL_WITNESSES,
            "level witnesses {} exceeded cap {MAX_LEVEL_WITNESSES}",
            rep.witnesses.len()
        );
        assert_eq!(rep.status, ClearanceStatus::Blocked);
        assert!(rep.nearest_witness.is_some());
    }

    // ---------------- P1.4: Open apertures & individual wall heights

    #[test]
    fn candidate_passing_through_open_doorway_is_not_blocked_by_wall_mass() {
        let (mut doc, level_id, wall_ids) = sample_room();
        // Sliding door (no hinged swing sector) spanning 1400 mm centered on south wall (x in [1300, 2700]).
        let mut door = Opening::door(wall_ids[0], 0.5, 1400.0, 2100.0, 200.0);
        door.mechanism = Some(OpeningMechanism::DoorSliding);
        doc.openings.push(door);

        let level_rooms = rooms::project_level(&doc, level_id);
        // 500x600 cart positioned straight through the doorway at (2000, 0), height 800 mm.
        let cand = CandidatePlacement {
            center_mm: Point::new(2000.0, 0.0),
            width_mm: 500.0,
            depth_mm: 600.0,
            rotation_deg: 0.0,
            elevation_mm: 0.0,
            height_mm: 800.0,
            threshold_mm: 400.0,
            ignore_asset_id: None,
        };
        let rep = check_candidate_placement(&doc, &level_rooms, level_id, &cand, None)
            .expect("candidate report");
        assert_ne!(
            rep.status,
            ClearanceStatus::Blocked,
            "candidate inside open doorway aperture must not be blocked by wall solid: {:?}",
            rep.issues
        );
        assert_eq!(rep.status, ClearanceStatus::Pass);
        let nearest = rep.nearest_witness.expect("jamb witness");
        // Jambs at x=1300 and x=2700; cart spans x in [1750, 2250] -> exact 450 mm gap to jamb!
        assert!(
            (nearest.min_distance_mm - 450.0).abs() < 1e-2,
            "expected 450 mm gap to door jamb, got {}",
            nearest.min_distance_mm
        );

        // Tall 2300 mm wardrobe in the same 2100 mm doorway MUST hit the wall header!
        let tall = CandidatePlacement {
            height_mm: 2300.0,
            ..cand
        };
        let tall_rep = check_candidate_placement(&doc, &level_rooms, level_id, &tall, None)
            .expect("tall report");
        assert_eq!(tall_rep.status, ClearanceStatus::Blocked);
    }

    #[test]
    fn shelf_above_half_wall_clears_even_when_other_walls_are_full_height() {
        let (mut doc, level_id, _) = sample_room();
        // Add an interior 900 mm half-wall bisecting the room along x=2000, y in [100, 2900].
        let half_wall = Wall::new(
            level_id,
            Point::new(2000.0, 100.0),
            Point::new(2000.0, 2900.0),
            120.0,
            900.0,
        );
        doc.walls.push(half_wall);

        let level_rooms = rooms::project_level(&doc, level_id);
        // Shelf at z in [1200, 1500] directly over the 900 mm half-wall, well clear of the 2500 mm outer walls.
        let shelf = CandidatePlacement {
            center_mm: Point::new(2000.0, 1500.0),
            width_mm: 800.0,
            depth_mm: 400.0,
            rotation_deg: 0.0,
            elevation_mm: 1200.0,
            height_mm: 300.0,
            threshold_mm: 800.0,
            ignore_asset_id: None,
        };
        let rep = check_candidate_placement(&doc, &level_rooms, level_id, &shelf, None)
            .expect("shelf report");
        assert_eq!(
            rep.status,
            ClearanceStatus::Pass,
            "shelf at 1200mm above 900mm half-wall should pass: {:?}",
            rep.issues
        );
        let nearest = rep.nearest_witness.expect("outer wall witness");
        // Nearest 2500 mm outer wall is at y=100 / y=2900 -> 1400 - 200 = 1200 mm!
        assert!(
            (nearest.min_distance_mm - 1200.0).abs() < 1e-2,
            "expected 1200 mm to outer full-height walls, got {}",
            nearest.min_distance_mm
        );
    }

    #[test]
    fn window_aperture_clears_object_within_window_span_but_blocks_at_sill() {
        let (mut doc, level_id, wall_ids) = sample_room();
        let win = Opening::window(wall_ids[0], 0.5, 1600.0, 1200.0, 900.0, 200.0);
        doc.openings.push(win);
        let level_rooms = rooms::project_level(&doc, level_id);

        // Object strictly inside window [900, 2100] -> z in [1000, 1800] passes through opening.
        let in_win = CandidatePlacement {
            center_mm: Point::new(2000.0, 0.0),
            width_mm: 400.0,
            depth_mm: 400.0,
            rotation_deg: 0.0,
            elevation_mm: 1000.0,
            height_mm: 800.0,
            threshold_mm: 400.0,
            ignore_asset_id: None,
        };
        let rep_ok = check_candidate_placement(&doc, &level_rooms, level_id, &in_win, None)
            .expect("window cutout report");
        assert_eq!(rep_ok.status, ClearanceStatus::Pass);

        // Same XY at floor height [0, 750] hits the 900 mm sill wall below the window.
        let below_sill = CandidatePlacement {
            elevation_mm: 0.0,
            height_mm: 750.0,
            ..in_win
        };
        let rep_blocked =
            check_candidate_placement(&doc, &level_rooms, level_id, &below_sill, None)
                .expect("sill report");
        assert_eq!(rep_blocked.status, ClearanceStatus::Blocked);
    }

    // ---------------- P1.5: Scaled asset proposed pose matches committed query

    #[test]
    fn proposed_pose_preserves_uniform_scale_matching_committed_query() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();
        let mut table = make_asset(
            level_id,
            "Scaled Table",
            [2000.0, 1500.0],
            [1000.0, 600.0],
            750.0,
            0.0,
            &mut dims,
        );
        table.transform.scale_uniform = 2.0; // Effective footprint 2000 x 1200!
        let id = table.id;
        doc.asset_instances.push(table);
        let level_rooms = rooms::project_level(&doc, level_id);

        // Move toward South wall (y=100) to center y=600 -> scaled half_d = 600 -> penetrates y=100 by 100mm!
        let proposed = ProposedAssetPose {
            center_mm: Point::new(2000.0, 600.0),
            rotation_deg: None,
            elevation_mm: None,
        };
        let preview = check_asset_proposed_pose(
            &doc,
            &level_rooms,
            level_id,
            id,
            &proposed,
            800.0,
            Some(&dims),
        )
        .expect("preview report");
        assert_eq!(preview.status, ClearanceStatus::Blocked);

        // Commit the exact same pose and verify identical status & distance.
        doc.asset_instances[0].transform.translation_mm = [2000.0, 600.0];
        let committed =
            measure_asset_clearances(&doc, &level_rooms, level_id, id, 800.0, Some(&dims))
                .expect("committed report");
        assert_eq!(committed.status, preview.status);
        assert!(
            (committed.nearest_witness.unwrap().min_distance_mm
                - preview.nearest_witness.unwrap().min_distance_mm)
                .abs()
                < 1e-6
        );
    }

    // ---------------- P2.6: SAT overlap witness contact points

    #[test]
    fn sat_overlap_witness_points_lie_on_facing_boundaries_including_containment() {
        // Review counterexample: target [0, 100], obstacle [80, 180] -> penetration 20 mm.
        let a =
            OrientedBox::from_pose(Point::new(50.0, 50.0), 100.0, 100.0, 0.0, 0.0, 500.0).unwrap();
        let b =
            OrientedBox::from_pose(Point::new(130.0, 50.0), 100.0, 100.0, 0.0, 0.0, 500.0).unwrap();
        let (dist, p_target, p_obs) = obb_signed_distance(&a, &b);
        assert!((dist - (-20.0)).abs() < 1e-6, "got {dist}");
        assert!((p_target.x - 100.0).abs() < 1e-6, "target x={}", p_target.x);
        assert!((p_obs.x - 80.0).abs() < 1e-6, "obs x={}", p_obs.x);
        assert!(a.contains_point(p_target));
        assert!(b.contains_point(p_obs));

        // Full containment: small target [60, 120]^2 inside large obstacle [0, 200]^2.
        let inner =
            OrientedBox::from_pose(Point::new(90.0, 90.0), 60.0, 60.0, 0.0, 0.0, 500.0).unwrap();
        let outer = OrientedBox::from_pose(Point::new(100.0, 100.0), 200.0, 200.0, 0.0, 0.0, 500.0)
            .unwrap();
        let (cdist, pt_in, pt_out) = obb_signed_distance(&inner, &outer);
        assert!((cdist - (-120.0)).abs() < 1e-6, "containment dist={cdist}");
        assert!(
            inner.contains_point(pt_in),
            "target witness {pt_in:?} must lie on/in inner box"
        );
        assert!(
            outer.contains_point(pt_out),
            "obstacle witness {pt_out:?} must lie on/in outer box"
        );
        assert!(
            (pt_in.distance_to(pt_out) - 120.0).abs() < 1e-3,
            "separation mismatch"
        );

        // Rotated overlapping boxes: witness points must stay inside their respective boxes.
        let r1 =
            OrientedBox::from_pose(Point::new(0.0, 0.0), 1000.0, 400.0, 30.0, 0.0, 500.0).unwrap();
        let r2 = OrientedBox::from_pose(Point::new(400.0, 100.0), 800.0, 400.0, -20.0, 0.0, 500.0)
            .unwrap();
        let (rdist, pr1, pr2) = obb_signed_distance(&r1, &r2);
        assert!(rdist < 0.0);
        assert!(r1.contains_point(pr1), "pr1={pr1:?} not in r1");
        assert!(r2.contains_point(pr2), "pr2={pr2:?} not in r2");
    }

    // ---------------- P2.7: Analytical door-swing collision & penetration tests

    #[test]
    fn door_swing_analytical_penetration_covers_hinges_sides_rotation_grazing_containment_and_thin_crossing(
    ) {
        let level_id = Uuid::now_v7();
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            200.0,
            2500.0,
        );

        // Test all 4 (Hinge x Side) combinations.
        for hinge in [Hinge::NearStart, Hinge::NearEnd] {
            for side in [Side::Left, Side::Right] {
                let mut op = Opening::door(wall.id, 0.5, 900.0, 2100.0, 200.0);
                op.hinge = hinge;
                op.opens_toward = side;
                let sector = DoorSector::from_opening(&wall, &op).expect("sector");

                // Point well inside the swing quadrant (+Y for Left, -Y for Right).
                let y_in = if side == Side::Left { 400.0 } else { -400.0 };
                let x_in = if hinge == Hinge::NearStart {
                    1850.0
                } else {
                    2150.0
                };
                let inside =
                    OrientedBox::from_pose(Point::new(x_in, y_in), 300.0, 300.0, 25.0, 0.0, 800.0)
                        .unwrap();
                let hit = sector.check_collision(&inside);
                assert!(
                    hit.is_some(),
                    "expected collision for hinge={hinge:?} side={side:?}"
                );
                let (depth, p_target, _) = hit.unwrap();
                assert!(depth > 0.0);
                assert!(inside.contains_point(p_target));

                // Same box mirrored to the opposite side of the wall must NOT collide.
                let outside =
                    OrientedBox::from_pose(Point::new(x_in, -y_in), 300.0, 300.0, 25.0, 0.0, 800.0)
                        .unwrap();
                assert!(
                    sector.check_collision(&outside).is_none(),
                    "opposite side must not collide for hinge={hinge:?} side={side:?}"
                );
            }
        }

        // Standard Left/NearStart door: hinge at (1550, 0), radius 900, spans [1550, 2450] x [0, 900].
        let door = Opening::door(wall.id, 0.5, 900.0, 2100.0, 200.0);
        let sector = DoorSector::from_opening(&wall, &door).expect("sector");

        // Grazing contact at y = 900 (box y in [900, 1500]) must NOT collide.
        let grazing =
            OrientedBox::from_pose(Point::new(1750.0, 1200.0), 400.0, 600.0, 0.0, 0.0, 800.0)
                .unwrap();
        assert!(
            sector.check_collision(&grazing).is_none(),
            "grazing contact at radius boundary must not collide"
        );

        // Thin crossing of 5 mm past arc boundary (x in [2445, 2845], y in [0, 200]) -> exact ~5 mm.
        let thin = OrientedBox::from_pose(Point::new(2645.0, 100.0), 400.0, 200.0, 0.0, 0.0, 800.0)
            .unwrap();
        let (thin_depth, pt, _) = sector
            .check_collision(&thin)
            .expect("5mm thin crossing must collide");
        assert!(
            (thin_depth - 5.0).abs() < 1e-2,
            "expected exact 5.0 mm thin penetration, got {thin_depth}"
        );
        assert!(thin.contains_point(pt));

        // Full sector containment: box [1350, 2750] x [-200, 1200] encloses the entire
        // 900 mm quarter-disk [1550, 2450] x [0, 900]. Minimum translation pushes box
        // along +x or +y by 1100 mm (from min_x=1350 to 2450, or min_y=-200 to 900).
        let containing =
            OrientedBox::from_pose(Point::new(2050.0, 500.0), 1400.0, 1400.0, 0.0, 0.0, 800.0)
                .unwrap();
        let (contain_depth, p_t, _) = sector
            .check_collision(&containing)
            .expect("full sector containment must collide");
        assert!(
            (contain_depth - 1100.0).abs() < 1e-2,
            "expected exact 1100.0 mm containment MTV, got {contain_depth}"
        );
        assert!(containing.contains_point(p_t));
    }

    // ---------------- P2.8: Level nearest_witness picks worst severity regardless of UUID order

    #[test]
    fn level_nearest_witness_selects_blocked_over_earlier_uuid_tight_witness() {
        let (mut doc, level_id, _) = sample_room();
        let mut dims = HashMap::new();

        // Force deterministic UUIDs: tight_asset has SMALLER UUID than blocked_a / blocked_b!
        let tight_id = Uuid::from_u128(1);
        let blocked_a_id = Uuid::from_u128(2);
        let blocked_b_id = Uuid::from_u128(3);

        dims.insert(tight_id, AssetDimensions::exact(400.0, 400.0, 750.0));
        dims.insert(blocked_a_id, AssetDimensions::exact(600.0, 600.0, 750.0));
        dims.insert(blocked_b_id, AssetDimensions::exact(600.0, 600.0, 750.0));

        let push = |id: Uuid, name: &str, pos: [f64; 2]| AssetInstance {
            id,
            level_id,
            source: domowik_format::AssetSource::from_legacy_digest(dummy_digest()),
            transform: InstanceTransform {
                translation_mm: pos,
                scale_uniform: 1.0,
                rotation_deg: 0.0,
                unknown: Default::default(),
            },
            display_name: Some(name.into()),
            attachment: Some(AssetAttachment::Floor),
            role: Some(AssetRole::Furniture),
            unknown: Default::default(),
        };

        // Earlier UUID: tight (500 mm from South wall y=100 -> center y=800, half=200 -> gap 500 mm).
        doc.asset_instances
            .push(push(tight_id, "Tight", [700.0, 800.0]));
        // Later UUIDs: deeply overlapping pair (300 mm penetration).
        doc.asset_instances
            .push(push(blocked_a_id, "BlockA", [2500.0, 1800.0]));
        doc.asset_instances
            .push(push(blocked_b_id, "BlockB", [2800.0, 1800.0]));

        let level_rooms = rooms::project_level(&doc, level_id);
        let rep = level_clearance_report(&doc, &level_rooms, level_id, 800.0, Some(&dims));
        assert_eq!(rep.status, ClearanceStatus::Blocked);
        let nw = rep.nearest_witness.expect("nearest witness");
        assert_eq!(
            nw.status,
            ClearanceStatus::Blocked,
            "nearest_witness must pick Blocked over earlier-UUID Tight"
        );
        assert!((nw.min_distance_mm - (-300.0)).abs() < 1e-2);
        // Symmetric pair (BlockA <-> BlockB) must be deduplicated in rep.witnesses.
        let asset_pair_witnesses: Vec<_> = rep
            .witnesses
            .iter()
            .filter(|w| matches!(w.obstacle_kind, ObstacleKind::Asset(_)))
            .collect();
        assert_eq!(
            asset_pair_witnesses.len(),
            1,
            "symmetric asset-asset overlap must be deduplicated in level witnesses"
        );
    }

    #[test]
    fn semicircle_180_door_swing_witnesses_cover_both_sides_of_hinge() {
        let level_id = Uuid::now_v7();
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            200.0,
            2500.0,
        );
        // 180-degree semicircle door centered at hinge (1550, 0), radius 900 mm:
        // flat diameter spans x in [650, 2450] at y = 0, arc rises into +Y up to y = 900.
        let mut door = Opening::door(wall.id, 0.5, 900.0, 2100.0, 200.0);
        door.swing_deg = 180.0;
        let sector = DoorSector::from_opening(&wall, &door).expect("180 deg sector");

        // Box on the LEFT side of the hinge (x < 1550), penetrating diameter y=0 by 40 mm.
        let left_box =
            OrientedBox::from_pose(Point::new(1100.0, -160.0), 400.0, 400.0, 0.0, 0.0, 800.0)
                .unwrap();
        let (d_left, pt_left, po_left) = sector
            .check_collision(&left_box)
            .expect("left side of 180 deg door must collide");
        assert!(
            (d_left - 40.0).abs() < 1e-2,
            "expected 40 mm penetration on left side, got {d_left}"
        );
        assert!(left_box.contains_point(pt_left));
        assert!(
            (po_left.y - 0.0).abs() < 1e-2 && (900.0..=1300.0).contains(&po_left.x),
            "left witness obstacle point {po_left:?} must lie on the left half of the diameter"
        );

        // Box on the RIGHT side of the hinge (x > 1550), penetrating diameter y=0 by 40 mm.
        let right_box =
            OrientedBox::from_pose(Point::new(2000.0, -160.0), 400.0, 400.0, 0.0, 0.0, 800.0)
                .unwrap();
        let (d_right, pt_right, po_right) = sector
            .check_collision(&right_box)
            .expect("right side of 180 deg door must collide");
        assert!(
            (d_right - 40.0).abs() < 1e-2,
            "expected 40 mm penetration on right side, got {d_right}"
        );
        assert!(right_box.contains_point(pt_right));
        assert!(
            (po_right.y - 0.0).abs() < 1e-2 && (1800.0..=2200.0).contains(&po_right.x),
            "right witness obstacle point {po_right:?} must lie on the right half of the diameter"
        );
    }

    #[test]
    fn passing_nearest_witness_orders_by_aabb_distance_and_flags_budget_truncation() {
        let mut doc = Document::new();
        let level = Level::new("Open Hall");
        let level_id = level.id;
        doc.levels.push(level);
        let mut dims = HashMap::new();

        // Target at (10000, 10000), 400x400, threshold 800 mm (all obstacles > 800 mm away).
        let target = make_asset(
            level_id,
            "Target",
            [10_000.0, 10_000.0],
            [400.0, 400.0],
            800.0,
            0.0,
            &mut dims,
        );
        let target_id = target.id;
        doc.asset_instances.push(target);

        // Place 70 obstacles at SMALLER X (x = 7000..7700) that are ~3000 mm away.
        for i in 0..70 {
            let obs = make_asset(
                level_id,
                &format!("Far {i}"),
                [7_000.0 + i as f64 * 10.0, 10_000.0 + (i % 5) as f64 * 500.0],
                [200.0, 200.0],
                800.0,
                0.0,
                &mut dims,
            );
            doc.asset_instances.push(obs);
        }

        // Place the 71st obstacle at LARGER X (x = 11_300 -> exact gap 1000 mm, closer than all 70!).
        let closest = make_asset(
            level_id,
            "Closest65thPlus",
            [11_300.0, 10_000.0],
            [200.0, 200.0],
            800.0,
            0.0,
            &mut dims,
        );
        let closest_id = closest.id;
        doc.asset_instances.push(closest);

        let level_rooms = rooms::project_level(&doc, level_id);
        let lvl = level_clearance_report(&doc, &level_rooms, level_id, 800.0, Some(&dims));
        let target_rep = lvl
            .assets
            .iter()
            .find(|a| a.asset_id == Some(target_id))
            .expect("target asset report");
        assert_eq!(target_rep.status, ClearanceStatus::Pass);
        let nw = target_rep
            .nearest_witness
            .as_ref()
            .expect("nearest witness");
        assert_eq!(
            nw.obstacle_kind,
            ObstacleKind::Asset(closest_id),
            "distance-ordered passing search must find closer 71st obstacle beyond first 64 X-entries"
        );
        assert!((nw.min_distance_mm - 1000.0).abs() < 1e-2);
        assert!(
            !target_rep.truncated,
            "exact early-exit beyond best_dist must NOT falsely mark truncated"
        );

        // Now place 70 rotated obstacles all with identical AABB lower bound (900 mm)
        // around a fresh target so exhausting the 64-check budget MUST flag truncated=true.
        let mut doc2 = Document::new();
        let lvl2 = Level::new("Ring");
        let lvl2_id = lvl2.id;
        doc2.levels.push(lvl2);
        let mut dims2 = HashMap::new();
        let center_asset = make_asset(
            lvl2_id,
            "Center",
            [5000.0, 5000.0],
            [400.0, 400.0],
            800.0,
            0.0,
            &mut dims2,
        );
        let center_id = center_asset.id;
        doc2.asset_instances.push(center_asset);
        // 70 rotated 400x400 boxes at 45 deg positioned so their AABB is 900 mm from
        // center's AABB, while actual OBB distance is > 900 mm (so remaining candidates
        // still have `lb <= best_dist` when pass_checks hits 64!).
        let half_diag = 200.0 * std::f64::consts::SQRT_2;
        let x_pos = 5000.0 + 200.0 + 900.0 + half_diag;
        for i in 0..70 {
            let obs = make_asset(
                lvl2_id,
                &format!("Rot {i}"),
                [x_pos, 5000.0 + (i as f64 - 35.0) * 1.0],
                [400.0, 400.0],
                800.0,
                45.0,
                &mut dims2,
            );
            doc2.asset_instances.push(obs);
        }
        let lr2 = rooms::project_level(&doc2, lvl2_id);
        let rep2 = level_clearance_report(&doc2, &lr2, lvl2_id, 800.0, Some(&dims2));
        let center_rep = rep2
            .assets
            .iter()
            .find(|a| a.asset_id == Some(center_id))
            .expect("center report");
        assert!(
            center_rep.truncated,
            "exhausting passing check budget with remaining lb <= best_dist must set truncated=true"
        );
        assert!(rep2.truncated);
    }

    #[test]
    fn door_swing_collisions_vector_is_bounded_while_count_stays_exact() {
        let mut doc = Document::new();
        let level = Level::new("Door Hall");
        let level_id = level.id;
        doc.levels.push(level);
        let mut dims = HashMap::new();

        // Create 80 stacked walls along y=0 each hosting an inward-swinging door
        // sweeping into the same box at (2000, 400).
        for _ in 0..80 {
            let w = Wall::new(
                level_id,
                Point::new(0.0, 0.0),
                Point::new(4000.0, 0.0),
                200.0,
                2500.0,
            );
            let wid = w.id;
            doc.walls.push(w);
            doc.openings
                .push(Opening::door(wid, 0.5, 900.0, 2100.0, 200.0));
        }

        let target = make_asset(
            level_id,
            "Blocked Box",
            [1900.0, 500.0],
            [400.0, 400.0],
            800.0,
            0.0,
            &mut dims,
        );
        let tid = target.id;
        doc.asset_instances.push(target);

        let lr = rooms::project_level(&doc, level_id);
        let rep =
            measure_asset_clearances(&doc, &lr, level_id, tid, 800.0, Some(&dims)).expect("report");
        assert_eq!(rep.door_swing_collision_count, 80);
        assert_eq!(rep.door_swing_collisions.len(), MAX_WITNESSES_PER_ASSET);
        assert!(rep.truncated);
    }

    #[test]
    fn garage_door_does_not_emit_hinged_swing_collision() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(6000.0, 0.0),
            200.0,
            2700.0,
        );
        let wall_id = wall.id;
        doc.walls.push(wall);
        let mut garage = Opening::door(wall_id, 0.5, 4800.0, 2150.0, 200.0);
        garage.mechanism = Some(OpeningMechanism::DoorGarage);
        garage.swing_deg = 0.0;
        doc.openings.push(garage);

        let mut dims = HashMap::new();
        let workbench = make_asset(
            level_id,
            "Parked Cart",
            [3000.0, 1500.0],
            [800.0, 600.0],
            900.0,
            0.0,
            &mut dims,
        );
        let wid = workbench.id;
        doc.asset_instances.push(workbench);

        let lr = rooms::project_level(&doc, level_id);
        let rep =
            measure_asset_clearances(&doc, &lr, level_id, wid, 800.0, Some(&dims)).expect("report");
        assert_eq!(rep.door_swing_collision_count, 0);
        assert!(rep.door_swing_collisions.is_empty());
    }

    #[test]
    fn parametric_l_sectional_cutout_does_not_falsely_collide_with_coffee_table() {
        let mut doc = Document::new();
        let level = Level::new("Living");
        let level_id = level.id;
        doc.levels.push(level);

        // Left-chaise sectional centered at (2000, 2000), W=2600 (x in [700, 3300]),
        // D=1600 (y in [1200, 2800]); main run along back y in [1200, ~2128],
        // left chaise extends forward to y=2800 at x in [700, ~1584].
        // Open cutout is on the front-right: x in [1584, 3300], y in [2128, 2800]!
        let sofa_spec =
            domowik_format::ParametricAsset::from_archetype("sofa", Some("left-sectional"))
                .unwrap();
        let sofa_id = Uuid::now_v7();
        let sofa = AssetInstance::from_parametric(
            sofa_id,
            level_id,
            sofa_spec,
            [2000.0, 2000.0],
            0.0,
            Some("Sectional".into()),
            None,
            None,
        );
        doc.asset_instances.push(sofa);

        // Coffee table tucked cleanly inside the open front-right cutout at (2550, 2550), 500x400:
        // x in [2300, 2800], y in [2350, 2750] -> >200 mm clear of both the main run and chaise!
        let table_spec =
            domowik_format::ParametricAsset::from_archetype("table", Some("side-table")).unwrap();
        let table_id = Uuid::now_v7();
        let table = AssetInstance::from_parametric(
            table_id,
            level_id,
            table_spec,
            [2550.0, 2550.0],
            0.0,
            Some("Coffee Table".into()),
            None,
            None,
        );
        doc.asset_instances.push(table);

        let lr = rooms::project_level(&doc, level_id);
        let rep = measure_asset_clearances(&doc, &lr, level_id, table_id, 150.0, None).unwrap();
        assert_eq!(
            rep.status,
            ClearanceStatus::Pass,
            "table inside L-sectional cutout must NOT collide: {rep:?}"
        );
        assert!(rep.nearest_witness.as_ref().unwrap().min_distance_mm > 150.0);

        // Moving the same table onto the left chaise wing at (1100, 2550) MUST be Blocked!
        let proposed = ProposedAssetPose {
            center_mm: Point::new(1100.0, 2550.0),
            rotation_deg: None,
            elevation_mm: None,
        };
        let blocked =
            check_asset_proposed_pose(&doc, &lr, level_id, table_id, &proposed, 150.0, None)
                .unwrap();
        assert_eq!(blocked.status, ClearanceStatus::Blocked);
        assert!(blocked.nearest_witness.as_ref().unwrap().min_distance_mm < 0.0);
    }

    #[test]
    fn round_table_uses_inscribed_polygon_not_bounding_rectangle_for_clearance() {
        let mut doc = Document::new();
        let level = Level::new("Dining");
        let level_id = level.id;
        doc.levels.push(level);

        let mut table_spec =
            domowik_format::ParametricAsset::from_archetype("table", Some("round-dining-table"))
                .unwrap();
        table_spec.set_dimensions_mm(1000.0, 1000.0, 750.0);
        let table = AssetInstance::from_parametric(
            Uuid::now_v7(),
            level_id,
            table_spec,
            [0.0, 0.0],
            0.0,
            Some("Round Table".into()),
            None,
            None,
        );
        doc.asset_instances.push(table);

        let lr = rooms::project_level(&doc, level_id);
        // A 20 mm × 20 mm candidate at local (430, 430) sits inside the 1,000 mm
        // bounding square ([-500, 500]^2) but clears the 1,000 mm round table mesh!
        let cand = CandidatePlacement {
            center_mm: Point::new(430.0, 430.0),
            width_mm: 20.0,
            depth_mm: 20.0,
            height_mm: 750.0,
            rotation_deg: 0.0,
            elevation_mm: 0.0,
            threshold_mm: 50.0,
            ignore_asset_id: None,
        };
        let rep = check_candidate_placement(&doc, &lr, level_id, &cand, None).unwrap();
        assert_eq!(
            rep.status,
            ClearanceStatus::Pass,
            "corner outside round table must pass clearance: {rep:?}"
        );
        assert!(rep.nearest_witness.as_ref().unwrap().min_distance_mm > 50.0);

        // Moving the candidate inside the circle at (300, 300) MUST still be Blocked!
        let inside = CandidatePlacement {
            center_mm: Point::new(300.0, 300.0),
            ..cand
        };
        let blocked = check_candidate_placement(&doc, &lr, level_id, &inside, None).unwrap();
        assert_eq!(blocked.status, ClearanceStatus::Blocked);
    }

    #[test]
    fn l_sectional_reports_exact_unbounded_door_swing_collision_count_past_cap() {
        let mut doc = Document::new();
        let level = Level::new("Hall");
        let level_id = level.id;
        doc.levels.push(level);

        // Long wall along y=0 with 72 hinged doors swinging into +Y where the
        // L-sectional main run sits, so >64 doors collide with the multi-box asset.
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(80000.0, 0.0),
            200.0,
            2700.0,
        );
        let wall_id = wall.id;
        doc.walls.push(wall);
        for i in 0..72 {
            let u = (2000.0 + (i as f64) * 30.0) / 80000.0;
            let mut door = Opening::door(wall_id, u, 900.0, 2100.0, 200.0);
            door.opens_toward = Side::Left;
            door.swing_deg = 90.0;
            doc.openings.push(door);
        }

        let sofa_spec =
            domowik_format::ParametricAsset::from_archetype("sofa", Some("left-sectional"))
                .unwrap();
        let sofa_id = Uuid::now_v7();
        let sofa = AssetInstance::from_parametric(
            sofa_id,
            level_id,
            sofa_spec,
            [3100.0, 1000.0],
            0.0,
            Some("Sectional".into()),
            None,
            None,
        );
        doc.asset_instances.push(sofa);

        let lr = rooms::project_level(&doc, level_id);
        let rep = measure_asset_clearances(&doc, &lr, level_id, sofa_id, 800.0, None).unwrap();
        assert_eq!(rep.door_swing_collision_count, 72);
        assert_eq!(rep.door_swing_collisions.len(), MAX_WITNESSES_PER_ASSET);
        assert!(rep.truncated);
    }
}
