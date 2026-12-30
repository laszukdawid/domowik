//! Strictly rigid multi-floor horizontal alignment and vertical elevation update (WP-2.2).
//!
//! Aligns all geometry on a `moving_level_id` to match a `reference_level_id` via an exact
//! 2D rigid Euclidean transform `(dx, dy, dYaw)` (zero scaling, zero shear, preserving every
//! wall length, wall thickness, and room area to `< 0.01 mm`) plus an optional confirmed
//! floor-to-floor elevation update, committed as one atomic undoable batch.

use crate::apply_preview;
use domowik_document::operation::Operation;
use domowik_document::session::Session;
use domowik_format::{
    Anchor, BackgroundImage, Document, InstanceTransform, LevelConnection, Point, RectFootprint,
    Role, Staircase, COORD_BOUND_MM,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

/// Minimum distance between correspondence anchor points (mm).
pub const MIN_ALIGN_ANCHOR_SPAN_MM: f64 = 50.0;
/// Relative span discrepancy threshold (%) triggering a scale consistency warning.
pub const SCALE_WARNING_REL_PCT: f64 = 3.0;
/// Absolute span discrepancy threshold (mm) triggering a scale consistency warning.
pub const SCALE_WARNING_ABS_MM: f64 = 50.0;
/// Minimum/maximum ergonomic stair riser height (mm) for vertical clearance diagnostics.
const MIN_RISER_HEIGHT_MM: f64 = 120.0;
const MAX_RISER_HEIGHT_MM: f64 = 240.0;
/// Minimum stair slab-opening horizontal clearance tolerance (mm) before warning.
const STAIR_OPENING_OVERHANG_TOL_MM: f64 = 25.0;
/// Minimum horizontal run change (mm) on a one-ended cross-level stair move before warning.
const STAIR_RUN_CHANGE_WARN_MM: f64 = 1.0;
/// Minimum flight heading shift (deg) on a one-ended cross-level stair move before warning.
const STAIR_HEADING_CHANGE_WARN_DEG: f64 = 0.25;

/// Correspondence defining the rigid 2D horizontal alignment of `moving_level_id`
/// against `reference_level_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AlignLevelCorrespondence {
    /// Matches anchor pair `moving_a_mm -> moving_b_mm` on the moving level to
    /// `reference_a_mm -> reference_b_mm` on the reference level (e.g., an exterior
    /// corner plus wall direction, or two shared column/stair corners).
    TwoPoint {
        moving_a_mm: [f64; 2],
        moving_b_mm: [f64; 2],
        reference_a_mm: [f64; 2],
        reference_b_mm: [f64; 2],
    },
    /// Matches a staircase's landing edge on the moving level (or full flight axis
    /// when both landings reside on the moving level) to either another staircase's
    /// landing edge on the reference level (which must not also connect to the
    /// moving level) or an explicit reference landing segment
    /// (`reference_start_mm -> reference_end_mm`).
    ///
    /// For a cross-level staircase with only one landing on `moving_level_id`,
    /// applying alignment moves only that landing (and any slab openings hosted on
    /// `moving_level_id`) rigidly with the floor while keeping the other floor's
    /// landing fixed. Post-commit residuals are recomputed from the proposed
    /// document and one-ended run/heading changes are reported in
    /// `stair_clearance_warnings`.
    Staircase {
        moving_stair_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference_stair_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference_start_mm: Option<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference_end_mm: Option<[f64; 2]>,
        #[serde(default)]
        reverse_direction: bool,
    },
}

/// Request for previewing or applying rigid multi-floor level alignment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AlignLevelRequest {
    pub moving_level_id: Uuid,
    pub reference_level_id: Uuid,
    pub correspondence: AlignLevelCorrespondence,
    /// Optional confirmed vertical offset (`moving.elevationMm - reference.elevationMm`).
    /// When omitted, the moving level's existing elevation is preserved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation_delta_mm: Option<f64>,
}

/// Entity counts affected by aligning `moving_level_id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignLevelAffectedCounts {
    pub walls: usize,
    pub room_records: usize,
    pub asset_instances: usize,
    pub labels: usize,
    pub dimensions: usize,
    pub construction_bodies: usize,
    pub hosted_openings: usize,
    pub level_connections: usize,
    pub background_images: usize,
}

/// Read-only preview diagnostics returned before committing a level alignment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignLevelPreview {
    pub valid: bool,
    pub moving_level_id: Uuid,
    pub reference_level_id: Uuid,
    pub dx_mm: f64,
    pub dy_mm: f64,
    pub rotation_deg: f64,
    pub anchor_a_residual_mm: f64,
    pub anchor_b_residual_mm: f64,
    pub max_anchor_residual_mm: f64,
    pub moving_span_mm: f64,
    pub reference_span_mm: f64,
    pub span_diff_mm: f64,
    pub span_diff_pct: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_mismatch_warning: Option<String>,
    pub current_elevation_mm: f64,
    pub reference_elevation_mm: f64,
    pub suggested_elevation_delta_mm: f64,
    pub applied_elevation_mm: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stair_clearance_warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_preservation_note: Option<String>,
    pub affected_counts: AlignLevelAffectedCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Exact rigid 2D Euclidean transform: `p' = R(yaw) * p + (dx, dy)`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rigid2D {
    cos: f64,
    sin: f64,
    dx_mm: f64,
    dy_mm: f64,
    rotation_deg: f64,
}

impl Rigid2D {
    fn from_anchors(
        moving_a: [f64; 2],
        moving_b: [f64; 2],
        ref_a: [f64; 2],
        ref_b: [f64; 2],
    ) -> Result<(Self, f64, f64), String> {
        for (pt, label) in [
            (moving_a, "moving anchor A"),
            (moving_b, "moving anchor B"),
            (ref_a, "reference anchor A"),
            (ref_b, "reference anchor B"),
        ] {
            check_point_in_bounds(pt, label)?;
        }
        let mvx = moving_b[0] - moving_a[0];
        let mvy = moving_b[1] - moving_a[1];
        let rvx = ref_b[0] - ref_a[0];
        let rvy = ref_b[1] - ref_a[1];
        let m_len = mvx.hypot(mvy);
        let r_len = rvx.hypot(rvy);
        if !m_len.is_finite() || !r_len.is_finite() {
            return Err("alignment anchor spans must be finite".into());
        }
        if m_len < MIN_ALIGN_ANCHOR_SPAN_MM {
            return Err(format!(
                "moving-level anchor span ({m_len:.1} mm) must be at least {MIN_ALIGN_ANCHOR_SPAN_MM:.0} mm"
            ));
        }
        if r_len < MIN_ALIGN_ANCHOR_SPAN_MM {
            return Err(format!(
                "reference-level anchor span ({r_len:.1} mm) must be at least {MIN_ALIGN_ANCHOR_SPAN_MM:.0} mm"
            ));
        }

        // Exact 2D Procrustes rigid rotation & translation (zero scaling):
        // align heading moving(A->B) to reference(A->B) and match midpoints so
        // any span difference splits symmetrically between A and B.
        let mut d_rad = rvy.atan2(rvx) - mvy.atan2(mvx);
        while d_rad > std::f64::consts::PI {
            d_rad -= std::f64::consts::TAU;
        }
        while d_rad <= -std::f64::consts::PI {
            d_rad += std::f64::consts::TAU;
        }
        let cos = d_rad.cos();
        let sin = d_rad.sin();
        let m_mid = [
            0.5 * (moving_a[0] + moving_b[0]),
            0.5 * (moving_a[1] + moving_b[1]),
        ];
        let r_mid = [0.5 * (ref_a[0] + ref_b[0]), 0.5 * (ref_a[1] + ref_b[1])];
        let rot_mid_x = m_mid[0] * cos - m_mid[1] * sin;
        let rot_mid_y = m_mid[0] * sin + m_mid[1] * cos;
        let dx_mm = r_mid[0] - rot_mid_x;
        let dy_mm = r_mid[1] - rot_mid_y;
        if !dx_mm.is_finite() || !dy_mm.is_finite() {
            return Err("computed rigid translation must be finite".into());
        }

        Ok((
            Self {
                cos,
                sin,
                dx_mm,
                dy_mm,
                rotation_deg: d_rad.to_degrees(),
            },
            m_len,
            r_len,
        ))
    }

    fn apply_point(&self, pt: [f64; 2]) -> [f64; 2] {
        [
            pt[0] * self.cos - pt[1] * self.sin + self.dx_mm,
            pt[0] * self.sin + pt[1] * self.cos + self.dy_mm,
        ]
    }

    fn is_identity(&self) -> bool {
        // Guard against tiny rotations that still displace distant geometry inside
        // `[-COORD_BOUND_MM, +COORD_BOUND_MM]` by >= 1e-6 mm.
        self.dx_mm.abs() < 1e-6
            && self.dy_mm.abs() < 1e-6
            && self.rotation_deg.abs() < 1e-9
            && (self.rotation_deg.to_radians().abs() * COORD_BOUND_MM) < 1e-6
    }
}

fn normalize_deg(deg: f64) -> f64 {
    let m = deg % 360.0;
    if m < 0.0 {
        m + 360.0
    } else {
        m
    }
}

fn check_point_in_bounds(pt: [f64; 2], label: &str) -> Result<(), String> {
    if !pt[0].is_finite()
        || !pt[1].is_finite()
        || pt[0].abs() > COORD_BOUND_MM
        || pt[1].abs() > COORD_BOUND_MM
    {
        return Err(format!(
            "aligned {label} ({:.1}, {:.1}) exceeds supported coordinate bounds",
            pt[0], pt[1]
        ));
    }
    Ok(())
}

fn resolve_stair_and_conn(
    doc: &Document,
    stair_id: Uuid,
) -> Result<(&Staircase, &LevelConnection), String> {
    let stair = doc
        .staircase(stair_id)
        .ok_or_else(|| format!("unknown staircase {stair_id}"))?;
    let conn = doc
        .connection(stair.connection_id)
        .ok_or_else(|| format!("staircase {stair_id} is missing its level connection"))?;
    Ok((stair, conn))
}

/// Computes the raw derived anchors belonging strictly to `level_id` for `stair_id`
/// without clamping or enforcing `COORD_BOUND_MM` on the derived landing corners:
/// - When both landings live on `level_id`, returns `(from, to)`.
/// - When only one landing lives on `level_id` (cross-level stair), returns the
///   two corners of that landing edge (`p_on ± (width/2) * perp(flight_dir)`).
///
/// Used both during input correspondence validation (which then enforces coordinate
/// bounds) and during post-commit residual evaluation (so out-of-bounds derived
/// corners report their exact residual and fail validation instead of falling back
/// to the ideal rigid fit).
fn stair_level_anchors_raw(
    doc: &Document,
    stair_id: Uuid,
    level_id: Uuid,
) -> Result<([f64; 2], [f64; 2]), String> {
    let (stair, conn) = resolve_stair_and_conn(doc, stair_id)?;
    let from_on = conn.from.level_id == level_id;
    let to_on = conn.to.level_id == level_id;
    if !from_on && !to_on {
        return Err(format!(
            "staircase {stair_id} does not connect to level {level_id}"
        ));
    }
    if !conn.from.position_mm[0].is_finite()
        || !conn.from.position_mm[1].is_finite()
        || !conn.to.position_mm[0].is_finite()
        || !conn.to.position_mm[1].is_finite()
    {
        return Err(format!("staircase {stair_id} endpoints must be finite"));
    }
    if from_on && to_on {
        return Ok((conn.from.position_mm, conn.to.position_mm));
    }
    let vx = conn.to.position_mm[0] - conn.from.position_mm[0];
    let vy = conn.to.position_mm[1] - conn.from.position_mm[1];
    let run = vx.hypot(vy);
    if !run.is_finite() || run < 1e-6 {
        return Err(format!(
            "staircase {stair_id} has a degenerate horizontal run"
        ));
    }
    if !stair.width_mm.is_finite() || stair.width_mm < MIN_ALIGN_ANCHOR_SPAN_MM {
        return Err(format!(
            "staircase {stair_id} width ({:.1} mm) must be at least {MIN_ALIGN_ANCHOR_SPAN_MM:.0} mm",
            stair.width_mm
        ));
    }
    let ux = vx / run;
    let uy = vy / run;
    let px = -uy;
    let py = ux;
    let hw = stair.width_mm * 0.5;
    let p_on = if from_on {
        conn.from.position_mm
    } else {
        conn.to.position_mm
    };
    let edge_a = [p_on[0] - hw * px, p_on[1] - hw * py];
    let edge_b = [p_on[0] + hw * px, p_on[1] + hw * py];
    if !edge_a[0].is_finite()
        || !edge_a[1].is_finite()
        || !edge_b[0].is_finite()
        || !edge_b[1].is_finite()
    {
        return Err(format!(
            "staircase {stair_id} derived landing corners must be finite"
        ));
    }
    Ok((edge_a, edge_b))
}

/// Extracts and bounds-checks correspondence anchors belonging strictly to `level_id`.
fn resolve_stair_level_anchors(
    doc: &Document,
    stair_id: Uuid,
    level_id: Uuid,
) -> Result<([f64; 2], [f64; 2]), String> {
    let (_, conn) = resolve_stair_and_conn(doc, stair_id)?;
    check_point_in_bounds(conn.from.position_mm, "staircase start")?;
    check_point_in_bounds(conn.to.position_mm, "staircase end")?;
    let (edge_a, edge_b) = stair_level_anchors_raw(doc, stair_id, level_id)?;
    check_point_in_bounds(edge_a, "staircase landing corner A")?;
    check_point_in_bounds(edge_b, "staircase landing corner B")?;
    Ok((edge_a, edge_b))
}

type AnchorQuad = ([f64; 2], [f64; 2], [f64; 2], [f64; 2]);

fn resolve_correspondence_anchors(
    doc: &Document,
    request: &AlignLevelRequest,
) -> Result<AnchorQuad, String> {
    match &request.correspondence {
        AlignLevelCorrespondence::TwoPoint {
            moving_a_mm,
            moving_b_mm,
            reference_a_mm,
            reference_b_mm,
        } => Ok((*moving_a_mm, *moving_b_mm, *reference_a_mm, *reference_b_mm)),
        AlignLevelCorrespondence::Staircase {
            moving_stair_id,
            reference_stair_id,
            reference_start_mm,
            reference_end_mm,
            reverse_direction,
        } => {
            if reference_stair_id.is_some()
                && (reference_start_mm.is_some() || reference_end_mm.is_some())
            {
                return Err(
                    "staircase correspondence must specify either referenceStairId or referenceStartMm/referenceEndMm, not both"
                        .into(),
                );
            }
            let (m_start, m_end) =
                resolve_stair_level_anchors(doc, *moving_stair_id, request.moving_level_id)?;
            let (r_start, r_end) = if let Some(ref_stair_id) = reference_stair_id {
                if *ref_stair_id == *moving_stair_id {
                    return Err(
                        "movingStairId and referenceStairId must be distinct staircases".into(),
                    );
                }
                let (_, r_conn) = resolve_stair_and_conn(doc, *ref_stair_id)?;
                if r_conn.from.level_id == request.moving_level_id
                    || r_conn.to.level_id == request.moving_level_id
                {
                    return Err(format!(
                        "reference staircase {ref_stair_id} also connects to moving level {}; aligning the level would move the reference anchors",
                        request.moving_level_id
                    ));
                }
                resolve_stair_level_anchors(doc, *ref_stair_id, request.reference_level_id)?
            } else if let (Some(rs), Some(re)) = (reference_start_mm, reference_end_mm) {
                (*rs, *re)
            } else {
                return Err(
                    "staircase correspondence requires either referenceStairId or both referenceStartMm and referenceEndMm"
                        .into(),
                );
            };
            if *reverse_direction {
                Ok((m_start, m_end, r_end, r_start))
            } else {
                Ok((m_start, m_end, r_start, r_end))
            }
        }
    }
}

/// Computes rigidly transformed wall endpoints for all walls on `moving_level_id`.
///
/// Format invariant R3.3.4 / ED-0103 N-2 defines joined endpoints as coincident
/// iff they fall in the same half-open `1/1024 mm` (`JOIN_COINCIDENCE_MM`)
/// `topology_cell`. Two distinct coordinates in the same pre-alignment cell
/// (e.g. `0.0` and `0.0004 mm`) can straddle a cell boundary after a rigid
/// shift or rotation.
///
/// Policy:
/// - Every wall endpoint first receives its exact rigid Euclidean image `tf(p)`.
/// - Only for joins whose members ALL live on `moving_level_id` and ALREADY
///   agreed on a single `topology_cell` prior to alignment: if the exact rigid
///   images of a connected component of joined endpoints straddle a topology-cell
///   boundary, the straddling members are canonicalized to the deterministic
///   canonical member's exact rigidly transformed point (minimum `(wall_id, role)`).
/// - Because pre-valid joined endpoints are within `sqrt(2) * 1/1024 mm < 0.0014 mm`
///   of one another, this sub-micrometre cell preservation preserves every wall
///   length within `< 0.003 mm` without stretching walls or masking already-broken joins.
struct JoinPreservedEndpoints {
    endpoints: HashMap<(Uuid, Role), [f64; 2]>,
    adjusted_count: usize,
    max_snap_mm: f64,
    adjusted_pairs: Vec<([f64; 2], [f64; 2])>,
}

fn transformed_wall_endpoints_preserving_joins(
    doc: &Document,
    moving_id: Uuid,
    tf: Rigid2D,
) -> Result<JoinPreservedEndpoints, String> {
    let mut orig_pts: HashMap<(Uuid, Role), [f64; 2]> = HashMap::new();
    let mut xformed_pts: HashMap<(Uuid, Role), [f64; 2]> = HashMap::new();

    let mut walls: Vec<_> = doc.walls_on_level(moving_id).collect();
    walls.sort_by_key(|w| w.id);
    for w in &walls {
        let s = tf.apply_point(w.start_mm);
        let e = tf.apply_point(w.end_mm);
        check_point_in_bounds(s, "wall start")?;
        check_point_in_bounds(e, "wall end")?;
        orig_pts.insert((w.id, Role::Start), w.start_mm);
        orig_pts.insert((w.id, Role::End), w.end_mm);
        xformed_pts.insert((w.id, Role::Start), s);
        xformed_pts.insert((w.id, Role::End), e);
    }

    // Union-find over joined endpoints belonging to pre-valid joins on `moving_id`.
    let role_ord = |r: Role| match r {
        Role::Start => 0u8,
        Role::End => 1u8,
    };
    let mut parent: BTreeMap<(Uuid, u8), (Uuid, u8)> = BTreeMap::new();
    let find = |parent: &mut BTreeMap<(Uuid, u8), (Uuid, u8)>, mut k: (Uuid, u8)| -> (Uuid, u8) {
        let mut root = k;
        while let Some(&p) = parent.get(&root) {
            if p == root {
                break;
            }
            root = p;
        }
        while let Some(&p) = parent.get(&k) {
            if p == root {
                break;
            }
            parent.insert(k, root);
            k = p;
        }
        root
    };

    let mut joins: Vec<_> = doc.joins.iter().collect();
    joins.sort_by_key(|j| j.id);
    for join in joins {
        if join.members.len() < 2 {
            continue;
        }
        let mut member_keys = Vec::with_capacity(join.members.len());
        let mut first_orig_cell = None;
        let mut all_valid_on_level = true;
        for m in &join.members {
            let Some(&orig) = orig_pts.get(&(m.wall_id, m.role)) else {
                all_valid_on_level = false;
                break;
            };
            if !orig[0].is_finite() || !orig[1].is_finite() {
                all_valid_on_level = false;
                break;
            }
            let cell = domowik_format::topology_cell(Point::from(orig));
            match first_orig_cell {
                None => first_orig_cell = Some(cell),
                Some(fc) if fc != cell => {
                    all_valid_on_level = false;
                    break;
                }
                _ => {}
            }
            member_keys.push((m.wall_id, role_ord(m.role)));
        }
        if !all_valid_on_level {
            continue;
        }
        for &k in &member_keys {
            parent.entry(k).or_insert(k);
        }
        let first_key = member_keys[0];
        for &k in &member_keys[1..] {
            let ra = find(&mut parent, first_key);
            let rb = find(&mut parent, k);
            if ra != rb {
                let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
                parent.insert(hi, lo);
            }
        }
    }

    let keys: Vec<(Uuid, u8)> = parent.keys().copied().collect();
    let mut components: BTreeMap<(Uuid, u8), Vec<(Uuid, Role)>> = BTreeMap::new();
    for k in keys {
        let root = find(&mut parent, k);
        let role = if k.1 == 0 { Role::Start } else { Role::End };
        components.entry(root).or_default().push((k.0, role));
    }

    let mut adjusted_count = 0usize;
    let mut max_snap_mm = 0.0_f64;
    let mut adjusted_pairs = Vec::new();
    for (canon_key, members) in components {
        if members.len() < 2 {
            continue;
        }
        let canon_role = if canon_key.1 == 0 {
            Role::Start
        } else {
            Role::End
        };
        let canon_pt = xformed_pts[&(canon_key.0, canon_role)];
        let canon_cell = domowik_format::topology_cell(Point::from(canon_pt));
        let straddles = members.iter().any(|m| {
            let pt = xformed_pts[m];
            domowik_format::topology_cell(Point::from(pt)) != canon_cell
        });
        if straddles {
            for m in members {
                let before_snap = xformed_pts[&m];
                let delta = Point::from(before_snap).distance_to(canon_pt.into());
                if delta > 0.0 {
                    adjusted_count += 1;
                    max_snap_mm = max_snap_mm.max(delta);
                    adjusted_pairs.push((orig_pts[&m], canon_pt));
                }
                xformed_pts.insert(m, canon_pt);
            }
        }
    }

    Ok(JoinPreservedEndpoints {
        endpoints: xformed_pts,
        adjusted_count,
        max_snap_mm,
        adjusted_pairs,
    })
}

struct RigidLevelBatch {
    ops: Vec<Operation>,
    counts: AlignLevelAffectedCounts,
    join_preservation_note: Option<String>,
    adjusted_pairs: Vec<([f64; 2], [f64; 2])>,
}

fn build_rigid_level_ops(
    doc: &Document,
    request: &AlignLevelRequest,
    tf: Rigid2D,
    applied_elevation_mm: f64,
    update_elevation: bool,
) -> Result<RigidLevelBatch, String> {
    let moving_id = request.moving_level_id;
    let moving_level = doc
        .level(moving_id)
        .ok_or_else(|| format!("unknown moving level {moving_id}"))?;
    let mut ops = Vec::new();
    let mut counts = AlignLevelAffectedCounts::default();

    let mut level_fields = Map::new();
    if update_elevation {
        level_fields.insert("elevationMm".into(), json!(applied_elevation_mm));
    }

    if !tf.is_identity() && !moving_level.background_images.is_empty() {
        let mut next_bgs = Vec::with_capacity(moving_level.background_images.len());
        for bg in &moving_level.background_images {
            let tr = tf.apply_point(bg.anchor.translation_mm);
            check_point_in_bounds(tr, "background image anchor")?;
            next_bgs.push(BackgroundImage {
                digest: bg.digest.clone(),
                anchor: Anchor {
                    translation_mm: tr,
                    scale_uniform: bg.anchor.scale_uniform,
                    rotation_deg: normalize_deg(bg.anchor.rotation_deg + tf.rotation_deg),
                    unknown: bg.anchor.unknown.clone(),
                },
                stack_ordinal: bg.stack_ordinal,
                unknown: bg.unknown.clone(),
            });
            counts.background_images += 1;
        }
        level_fields.insert(
            "backgroundImages".into(),
            serde_json::to_value(&next_bgs)
                .map_err(|e| format!("failed to serialize aligned background images: {e}"))?,
        );
    }

    if !level_fields.is_empty() {
        ops.push(Operation::set_fields(moving_id, level_fields));
    }

    if tf.is_identity() {
        return Ok(RigidLevelBatch {
            ops,
            counts,
            join_preservation_note: None,
            adjusted_pairs: Vec::new(),
        });
    }

    let preserved = transformed_wall_endpoints_preserving_joins(doc, moving_id, tf)?;
    let join_preservation_note = if preserved.adjusted_count > 0 {
        Some(format!(
            "Adjusted {} joined wall endpoint(s) by up to {:.4} mm (within the 1/1024 mm topology cell) to preserve existing wall joins.",
            preserved.adjusted_count, preserved.max_snap_mm
        ))
    } else {
        None
    };
    let mut walls: Vec<_> = doc.walls_on_level(moving_id).collect();
    walls.sort_by_key(|w| w.id);
    for w in walls {
        let s = preserved.endpoints[&(w.id, Role::Start)];
        let e = preserved.endpoints[&(w.id, Role::End)];
        let mut fields = Map::new();
        fields.insert("startMm".into(), json!(s));
        fields.insert("endMm".into(), json!(e));
        ops.push(Operation::set_fields(w.id, fields));
        counts.walls += 1;
    }

    let mut rooms: Vec<_> = doc.room_records_on_level(moving_id).collect();
    rooms.sort_by_key(|r| r.id);
    for r in rooms {
        let seed = tf.apply_point(r.seed_mm);
        check_point_in_bounds(seed, "room seed")?;
        let mut fields = Map::new();
        fields.insert("seedMm".into(), json!(seed));
        ops.push(Operation::set_fields(r.id, fields));
        counts.room_records += 1;
    }

    let mut labels: Vec<_> = doc
        .labels
        .iter()
        .filter(|l| l.level_id == moving_id)
        .collect();
    labels.sort_by_key(|l| l.id);
    for l in labels {
        let anchor = tf.apply_point(l.anchor_mm);
        check_point_in_bounds(anchor, "label anchor")?;
        let mut fields = Map::new();
        fields.insert("anchorMm".into(), json!(anchor));
        ops.push(Operation::set_fields(l.id, fields));
        counts.labels += 1;
    }

    let mut dims: Vec<_> = doc
        .dimensions
        .iter()
        .filter(|d| d.level_id == moving_id)
        .collect();
    dims.sort_by_key(|d| d.id);
    for d in dims {
        let s = tf.apply_point(d.start_mm);
        let e = tf.apply_point(d.end_mm);
        check_point_in_bounds(s, "dimension start")?;
        check_point_in_bounds(e, "dimension end")?;
        let mut fields = Map::new();
        fields.insert("startMm".into(), json!(s));
        fields.insert("endMm".into(), json!(e));
        ops.push(Operation::set_fields(d.id, fields));
        counts.dimensions += 1;
    }

    let mut assets: Vec<_> = doc
        .asset_instances
        .iter()
        .filter(|a| a.level_id == moving_id)
        .collect();
    assets.sort_by_key(|a| a.id);
    for a in assets {
        let tr = tf.apply_point(a.transform.translation_mm);
        check_point_in_bounds(tr, "asset position")?;
        let next_transform = InstanceTransform {
            translation_mm: tr,
            scale_uniform: a.transform.scale_uniform,
            rotation_deg: normalize_deg(a.transform.rotation_deg + tf.rotation_deg),
            unknown: a.transform.unknown.clone(),
        };
        let mut fields = Map::new();
        fields.insert(
            "transform".into(),
            serde_json::to_value(&next_transform)
                .map_err(|e| format!("failed to serialize aligned asset transform: {e}"))?,
        );
        ops.push(Operation::set_fields(a.id, fields));
        counts.asset_instances += 1;
    }

    let mut bodies: Vec<_> = doc
        .construction_bodies
        .iter()
        .filter(|b| b.level_id == moving_id)
        .collect();
    bodies.sort_by_key(|b| b.id);
    for b in bodies {
        let s = tf.apply_point(b.footprint.start_mm);
        let e = tf.apply_point(b.footprint.end_mm);
        check_point_in_bounds(s, "construction body start")?;
        check_point_in_bounds(e, "construction body end")?;
        let next_fp = RectFootprint {
            start_mm: s,
            end_mm: e,
            width_mm: b.footprint.width_mm,
        };
        let mut fields = Map::new();
        fields.insert(
            "footprint".into(),
            serde_json::to_value(&next_fp)
                .map_err(|e| format!("failed to serialize aligned construction footprint: {e}"))?,
        );
        ops.push(Operation::set_fields(b.id, fields));
        counts.construction_bodies += 1;
    }

    let mut hosted: Vec<_> = doc
        .hosted_openings
        .iter()
        .filter(|o| doc.opening_host_level(o.host) == Some(moving_id))
        .collect();
    hosted.sort_by_key(|o| o.id);
    for o in hosted {
        let s = tf.apply_point(o.footprint.start_mm);
        let e = tf.apply_point(o.footprint.end_mm);
        check_point_in_bounds(s, "hosted opening start")?;
        check_point_in_bounds(e, "hosted opening end")?;
        let next_fp = RectFootprint {
            start_mm: s,
            end_mm: e,
            width_mm: o.footprint.width_mm,
        };
        let mut fields = Map::new();
        fields.insert(
            "footprint".into(),
            serde_json::to_value(&next_fp)
                .map_err(|e| format!("failed to serialize aligned opening footprint: {e}"))?,
        );
        ops.push(Operation::set_fields(o.id, fields));
        counts.hosted_openings += 1;
    }

    let mut conns: Vec<_> = doc
        .level_connections
        .iter()
        .filter(|c| c.from.level_id == moving_id || c.to.level_id == moving_id)
        .collect();
    conns.sort_by_key(|c| c.id);
    for c in conns {
        let mut fields = Map::new();
        if c.from.level_id == moving_id {
            let mut next_from = c.from.clone();
            next_from.position_mm = tf.apply_point(c.from.position_mm);
            check_point_in_bounds(next_from.position_mm, "level connection start")?;
            fields.insert(
                "from".into(),
                serde_json::to_value(&next_from)
                    .map_err(|e| format!("failed to serialize level connection start: {e}"))?,
            );
        }
        if c.to.level_id == moving_id {
            let mut next_to = c.to.clone();
            next_to.position_mm = tf.apply_point(c.to.position_mm);
            check_point_in_bounds(next_to.position_mm, "level connection end")?;
            fields.insert(
                "to".into(),
                serde_json::to_value(&next_to)
                    .map_err(|e| format!("failed to serialize level connection end: {e}"))?,
            );
        }
        if !fields.is_empty() {
            ops.push(Operation::set_fields(c.id, fields));
            counts.level_connections += 1;
        }
    }

    Ok(RigidLevelBatch {
        ops,
        counts,
        join_preservation_note,
        adjusted_pairs: preserved.adjusted_pairs,
    })
}

fn point_to_rect_overhang_mm(pt: [f64; 2], rect: &RectFootprint) -> f64 {
    let [ax, ay] = rect.start_mm;
    let [bx, by] = rect.end_mm;
    let len = Point::from(rect.start_mm).distance_to(rect.end_mm.into());
    if !len.is_finite() || len <= 1e-6 {
        return f64::INFINITY;
    }
    let ux = (bx - ax) / len;
    let uy = (by - ay) / len;
    let nx = -uy;
    let ny = ux;
    let dx = pt[0] - ax;
    let dy = pt[1] - ay;
    let along = dx * ux + dy * uy;
    let across = (dx * nx + dy * ny).abs();
    let along_over = if along < 0.0 {
        -along
    } else if along > len {
        along - len
    } else {
        0.0
    };
    let across_over = (across - rect.width_mm * 0.5).max(0.0);
    along_over.hypot(across_over)
}

fn collect_stair_clearance_warnings(
    before_doc: &Document,
    after_doc: &Document,
    moving_level_id: Uuid,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut stairs: Vec<&Staircase> = after_doc.staircases.iter().collect();
    stairs.sort_by_key(|s| s.id);
    for s in stairs {
        let Some(conn) = after_doc.connection(s.connection_id) else {
            continue;
        };
        let from_on = conn.from.level_id == moving_level_id;
        let to_on = conn.to.level_id == moving_level_id;
        if !from_on && !to_on {
            continue;
        }
        if from_on != to_on {
            if let Some(before_conn) = before_doc.connection(s.connection_id) {
                let bvx = before_conn.to.position_mm[0] - before_conn.from.position_mm[0];
                let bvy = before_conn.to.position_mm[1] - before_conn.from.position_mm[1];
                let avx = conn.to.position_mm[0] - conn.from.position_mm[0];
                let avy = conn.to.position_mm[1] - conn.from.position_mm[1];
                let before_run = bvx.hypot(bvy);
                let after_run = avx.hypot(avy);
                let heading_shift_deg = if before_run > 1e-6 && after_run > 1e-6 {
                    let dot = ((bvx * avx + bvy * avy) / (before_run * after_run)).clamp(-1.0, 1.0);
                    dot.acos().to_degrees()
                } else {
                    0.0
                };
                if (after_run - before_run).abs() > STAIR_RUN_CHANGE_WARN_MM
                    || heading_shift_deg > STAIR_HEADING_CHANGE_WARN_DEG
                {
                    warnings.push(format!(
                        "Staircase {:?}: aligning only this floor moved one landing while keeping the other floor's landing fixed, changing horizontal run from {:.0} mm to {:.0} mm ({:.1}° heading shift). Slab openings hosted on this floor moved rigidly with the floor; review the flight and slab opening.",
                        s.name, before_run, after_run, heading_shift_deg
                    ));
                }
            }
        }
        let (Some(z_from), Some(z_to)) = (
            conn.from.elevation_mm(after_doc),
            conn.to.elevation_mm(after_doc),
        ) else {
            continue;
        };
        let rise = (z_to - z_from).abs();
        let riser_mm = rise / f64::from(s.risers.max(1));
        if riser_mm < MIN_RISER_HEIGHT_MM || riser_mm > MAX_RISER_HEIGHT_MM {
            warnings.push(format!(
                "Staircase {:?}: vertical rise {:.0} mm across {} risers gives {:.0} mm per riser (expected {:.0}–{:.0} mm).",
                s.name, rise, s.risers, riser_mm, MIN_RISER_HEIGHT_MM, MAX_RISER_HEIGHT_MM
            ));
        }
        let stair_fp = RectFootprint {
            start_mm: conn.from.position_mm,
            end_mm: conn.to.position_mm,
            width_mm: s.width_mm,
        };
        if !stair_fp.valid() {
            warnings.push(format!(
                "Staircase {:?}: aligned horizontal run is invalid or collapsed.",
                s.name
            ));
            continue;
        }
        let stair_corners = stair_fp.corners();
        for op_id in &s.opening_ids {
            let Some(op) = after_doc.hosted_openings.iter().find(|o| o.id == *op_id) else {
                continue;
            };
            let max_overhang = stair_corners
                .iter()
                .map(|c| point_to_rect_overhang_mm(*c, &op.footprint))
                .fold(0.0_f64, f64::max);
            if max_overhang > STAIR_OPENING_OVERHANG_TOL_MM {
                warnings.push(format!(
                    "Staircase {:?}: slab opening {:?} is offset from the aligned flight by {:.0} mm.",
                    s.name, op.name, max_overhang
                ));
            }
        }
    }
    warnings
}

fn validate_with_scratch_session(doc: &Document, ops: &[Operation]) -> Result<(), String> {
    if ops.is_empty() {
        return Ok(());
    }
    let mut scratch = Session::open_snapshot(
        Uuid::nil(),
        doc.clone(),
        &std::collections::BTreeMap::new(),
        &[],
        Vec::new(),
    )
    .map_err(|e| e.to_string())?;
    scratch.validate_commit(ops).map_err(|e| e.to_string())
}

fn evaluate_align_level_with_validator<F>(
    doc: &Document,
    request: &AlignLevelRequest,
    mut validate_commit: F,
) -> Result<(AlignLevelPreview, Vec<Operation>), String>
where
    F: FnMut(&[Operation]) -> Result<(), String>,
{
    if request.moving_level_id == request.reference_level_id {
        return Err("moving level and reference level must be distinct".into());
    }
    let moving_level = doc
        .level(request.moving_level_id)
        .ok_or_else(|| format!("unknown moving level {}", request.moving_level_id))?;
    let ref_level = doc
        .level(request.reference_level_id)
        .ok_or_else(|| format!("unknown reference level {}", request.reference_level_id))?;

    let (m_a, m_b, r_a, r_b) = resolve_correspondence_anchors(doc, request)?;
    let (tf, moving_span_mm, reference_span_mm) = Rigid2D::from_anchors(m_a, m_b, r_a, r_b)?;

    let span_diff_mm = (moving_span_mm - reference_span_mm).abs();
    let span_diff_pct = (span_diff_mm / reference_span_mm.max(1.0)) * 100.0;

    let scale_mismatch_warning = if span_diff_pct > SCALE_WARNING_REL_PCT
        || span_diff_mm > SCALE_WARNING_ABS_MM
    {
        Some(format!(
                "Matched spans differ by {:.0} mm ({:.1}%: moving {:.0} mm vs reference {:.0} mm). \
                 Keeping floors rigidly unstretched — calibrate a known wall length on one floor if needed.",
                span_diff_mm, span_diff_pct, moving_span_mm, reference_span_mm
            ))
    } else {
        None
    };

    let suggested_elevation_delta_mm = if moving_level.elevation_mm < ref_level.elevation_mm {
        -(moving_level.default_ceiling_height_mm + ref_level.floor_thickness_mm)
    } else {
        ref_level.default_ceiling_height_mm + moving_level.floor_thickness_mm
    };

    let (applied_elevation_mm, update_elevation) = match request.elevation_delta_mm {
        Some(delta) => {
            if !delta.is_finite() {
                return Err("elevationDeltaMm must be finite".into());
            }
            let next_elev = ref_level.elevation_mm + delta;
            if !next_elev.is_finite() || next_elev.abs() > COORD_BOUND_MM {
                return Err("resulting level elevation exceeds supported bounds".into());
            }
            let changed = (next_elev - moving_level.elevation_mm).abs() > 1e-6;
            (next_elev, changed)
        }
        None => (moving_level.elevation_mm, false),
    };

    let RigidLevelBatch {
        ops,
        counts,
        join_preservation_note,
        adjusted_pairs,
    } = build_rigid_level_ops(doc, request, tf, applied_elevation_mm, update_elevation)?;

    let mut preview_doc = doc.clone();
    for op in &ops {
        apply_preview(&mut preview_doc, op);
    }

    // Recompute post-commit anchors directly from the proposed document:
    // - For TwoPoint, reflect any sub-micrometre join-cell canonicalization on
    //   matching endpoints rather than hiding it behind the ideal transform.
    // - For Staircase, always evaluate the actual derived landing corners from
    //   `preview_doc` (never substituting the ideal fit) and reject if the
    //   derived corners collapse or exceed `COORD_BOUND_MM`.
    let mut post_anchor_err: Option<String> = None;
    let (a_aligned, b_aligned) = match &request.correspondence {
        AlignLevelCorrespondence::TwoPoint { .. } => {
            let resolve_pt = |orig: [f64; 2]| -> [f64; 2] {
                adjusted_pairs
                    .iter()
                    .find(|(before, _)| Point::from(*before).distance_to(orig.into()) <= 1e-6)
                    .map(|(_, after)| *after)
                    .unwrap_or_else(|| tf.apply_point(orig))
            };
            (resolve_pt(m_a), resolve_pt(m_b))
        }
        AlignLevelCorrespondence::Staircase {
            moving_stair_id, ..
        } => match stair_level_anchors_raw(&preview_doc, *moving_stair_id, request.moving_level_id)
        {
            Ok((a_after, b_after)) => {
                if let Err(e) = check_point_in_bounds(a_after, "aligned staircase landing corner A")
                    .and_then(|_| {
                        check_point_in_bounds(b_after, "aligned staircase landing corner B")
                    })
                {
                    post_anchor_err = Some(e);
                }
                (a_after, b_after)
            }
            Err(e) => {
                post_anchor_err = Some(e);
                // Fallback only to the actual committed landing endpoint on
                // `moving_level_id` (always finite, never the unskewed ideal fit)
                // so JSON diagnostics remain finite while `valid` is false.
                let landing_pt = resolve_stair_and_conn(&preview_doc, *moving_stair_id)
                    .map(|(_, c)| {
                        if c.from.level_id == request.moving_level_id {
                            c.from.position_mm
                        } else {
                            c.to.position_mm
                        }
                    })
                    .unwrap_or_else(|_| tf.apply_point(m_a));
                (landing_pt, landing_pt)
            }
        },
    };
    let anchor_a_residual_mm = Point::from(a_aligned).distance_to(r_a.into());
    let anchor_b_residual_mm = Point::from(b_aligned).distance_to(r_b.into());
    let max_anchor_residual_mm = anchor_a_residual_mm.max(anchor_b_residual_mm);

    let commit_err = post_anchor_err.or_else(|| validate_commit(&ops).err());
    let (valid, error) = if let Some(err) = commit_err {
        (false, Some(err))
    } else {
        let validation_errors = preview_doc.validate_plan();
        if validation_errors.is_empty() {
            (true, None)
        } else {
            (
                false,
                Some(
                    validation_errors
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
            )
        }
    };
    let stair_clearance_warnings =
        collect_stair_clearance_warnings(doc, &preview_doc, request.moving_level_id);

    let preview = AlignLevelPreview {
        valid,
        moving_level_id: request.moving_level_id,
        reference_level_id: request.reference_level_id,
        dx_mm: tf.dx_mm,
        dy_mm: tf.dy_mm,
        rotation_deg: tf.rotation_deg,
        anchor_a_residual_mm,
        anchor_b_residual_mm,
        max_anchor_residual_mm,
        moving_span_mm,
        reference_span_mm,
        span_diff_mm,
        span_diff_pct,
        scale_mismatch_warning,
        current_elevation_mm: moving_level.elevation_mm,
        reference_elevation_mm: ref_level.elevation_mm,
        suggested_elevation_delta_mm,
        applied_elevation_mm,
        stair_clearance_warnings,
        join_preservation_note,
        affected_counts: counts,
        error,
    };
    Ok((preview, ops))
}

/// Read-only preview of a rigid multi-floor level alignment validated through
/// the caller's authoritative commit preflight (e.g., `Session::validate_commit`).
/// Never mutates `doc`.
pub fn preview_align_level_with_validator<F>(
    doc: &Document,
    request: &AlignLevelRequest,
    validate_commit: F,
) -> Result<AlignLevelPreview, String>
where
    F: FnMut(&[Operation]) -> Result<(), String>,
{
    let (preview, _ops) = evaluate_align_level_with_validator(doc, request, validate_commit)?;
    Ok(preview)
}

/// Read-only preview of a rigid multi-floor level alignment with residual, scale,
/// and stair slab-opening diagnostics, preflight-checked through a scratch
/// `Session::validate_commit` (including changed-wall contact checks).
/// Never mutates `doc`.
pub fn preview_align_level(
    doc: &Document,
    request: &AlignLevelRequest,
) -> Result<AlignLevelPreview, String> {
    preview_align_level_with_validator(doc, request, |ops| validate_with_scratch_session(doc, ops))
}

/// Builds one atomic, undoable operation batch rigidly aligning `moving_level_id`
/// against `reference_level_id`, returning both the validated operations and
/// alignment diagnostics. Refuses whole if session admission or document validation fails.
pub fn align_level_operations(
    doc: &Document,
    request: &AlignLevelRequest,
) -> Result<(Vec<Operation>, AlignLevelPreview), String> {
    let (preview, ops) = evaluate_align_level_with_validator(doc, request, |ops| {
        validate_with_scratch_session(doc, ops)
    })?;
    if !preview.valid {
        return Err(preview
            .error
            .unwrap_or_else(|| "aligned level failed document validation".into()));
    }
    Ok((ops, preview))
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_format::{
        AssetDigest, AssetInstance, AssetSource, BodyRole, ConnectionEndpoint, ConstructionBody,
        Dimension, HostedOpening, Label, Level, OpeningHost, RoomRecord, Wall,
    };
    use domowik_geometry::rooms;

    fn sample_two_floor_doc() -> (Document, Uuid, Uuid) {
        let mut doc = Document::with_ground_floor();
        let l1 = doc.levels[0].id;
        let mut l2_entity = Level::new("Level 2");
        l2_entity.elevation_mm = 3000.0;
        let l2 = l2_entity.id;
        doc.levels.push(l2_entity);

        // Ground floor: 6000 x 4000 rectangle at origin
        let g_pts = [[0.0, 0.0], [6000.0, 0.0], [6000.0, 4000.0], [0.0, 4000.0]];
        for i in 0..4 {
            doc.walls.push(Wall::new(
                l1,
                g_pts[i].into(),
                g_pts[(i + 1) % 4].into(),
                120.0,
                2500.0,
            ));
        }

        // Level 2: same 6000 x 4000 room, rotated by +37° and translated by (1450, -820)
        let theta = 37.0_f64.to_radians();
        let rot = |p: [f64; 2]| -> [f64; 2] {
            [
                p[0] * theta.cos() - p[1] * theta.sin() + 1450.0,
                p[0] * theta.sin() + p[1] * theta.cos() - 820.0,
            ]
        };
        for i in 0..4 {
            doc.walls.push(Wall::new(
                l2,
                rot(g_pts[i]).into(),
                rot(g_pts[(i + 1) % 4]).into(),
                120.0,
                2500.0,
            ));
        }
        let mut bedroom = RoomRecord::new(Uuid::now_v7(), l2, rot([3000.0, 2000.0]).into());
        bedroom.name = Some("Bedroom".into());
        doc.room_records.push(bedroom);
        doc.labels.push(Label {
            id: Uuid::now_v7(),
            level_id: l2,
            anchor_mm: rot([1000.0, 1000.0]),
            name: Some("Note".into()),
            unknown: Default::default(),
        });
        doc.dimensions.push(Dimension {
            id: Uuid::now_v7(),
            level_id: l2,
            start_mm: rot([0.0, 0.0]),
            end_mm: rot([6000.0, 0.0]),
            label_override: None,
            unknown: Default::default(),
        });
        doc.asset_instances.push(AssetInstance {
            id: Uuid::now_v7(),
            level_id: l2,
            source: AssetSource::Model {
                digest: AssetDigest::new(
                    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                )
                .unwrap(),
            },
            transform: InstanceTransform {
                translation_mm: rot([2500.0, 1800.0]),
                scale_uniform: 1.0,
                rotation_deg: 37.0,
                unknown: Default::default(),
            },
            display_name: Some("Bed".into()),
            attachment: None,
            role: None,
            unknown: Default::default(),
        });
        doc.construction_bodies.push(ConstructionBody {
            id: Uuid::now_v7(),
            level_id: l2,
            name: "Platform".into(),
            role: BodyRole::Platform,
            footprint: RectFootprint {
                start_mm: rot([1000.0, 1000.0]),
                end_mm: rot([2000.0, 1000.0]),
                width_mm: 900.0,
            },
            bottom_offsets_mm: [0.0, 0.0],
            thickness_mm: 150.0,
            unknown: Default::default(),
        });
        doc.hosted_openings.push(HostedOpening {
            id: Uuid::now_v7(),
            name: "Stair well".into(),
            host: OpeningHost::LevelFloor(l2),
            footprint: RectFootprint {
                start_mm: rot([4000.0, 500.0]),
                end_mm: rot([4000.0, 3200.0]),
                width_mm: 950.0,
            },
            unknown: Default::default(),
        });
        (doc, l1, l2)
    }

    #[test]
    fn rigid_two_point_alignment_preserves_lengths_and_areas_within_submillimetre_precision() {
        let (doc, l1, l2) = sample_two_floor_doc();
        let before_lengths: Vec<f64> = doc
            .walls_on_level(l2)
            .map(|w| w.start().distance_to(w.end()))
            .collect();
        let before_areas: Vec<f64> = rooms::project_level(&doc, l2)
            .faces
            .iter()
            .map(|r| r.area_mm2())
            .collect();
        assert_eq!(before_areas.len(), 1);

        let w0 = doc.walls_on_level(l2).next().unwrap();
        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::TwoPoint {
                moving_a_mm: w0.start_mm,
                moving_b_mm: w0.end_mm,
                reference_a_mm: [0.0, 0.0],
                reference_b_mm: [6000.0, 0.0],
            },
            elevation_delta_mm: Some(2700.0),
        };

        let (ops, preview) = align_level_operations(&doc, &req).expect("valid rigid alignment");
        assert!(preview.valid);
        assert!(preview.max_anchor_residual_mm < 1e-6);
        assert!((preview.rotation_deg - (-37.0)).abs() < 1e-6);
        assert!(preview.scale_mismatch_warning.is_none());
        assert!((preview.applied_elevation_mm - 2700.0).abs() < 1e-6);
        assert_eq!(preview.affected_counts.walls, 4);
        assert_eq!(preview.affected_counts.room_records, 1);
        assert_eq!(preview.affected_counts.asset_instances, 1);
        assert_eq!(preview.affected_counts.labels, 1);
        assert_eq!(preview.affected_counts.dimensions, 1);
        assert_eq!(preview.affected_counts.construction_bodies, 1);
        assert_eq!(preview.affected_counts.hosted_openings, 1);

        let mut aligned = doc.clone();
        for op in &ops {
            apply_preview(&mut aligned, op);
        }
        assert!(aligned.validate_plan().is_empty());

        // Exact rigid invariance: wall lengths, thicknesses, and room areas preserved < 0.01 mm / mm².
        let after_lengths: Vec<f64> = aligned
            .walls_on_level(l2)
            .map(|w| w.start().distance_to(w.end()))
            .collect();
        for (b, a) in before_lengths.iter().zip(&after_lengths) {
            assert!((b - a).abs() < 1e-6, "wall length changed: {b} vs {a}");
        }
        let after_areas: Vec<f64> = rooms::project_level(&aligned, l2)
            .faces
            .iter()
            .map(|r| r.area_mm2())
            .collect();
        assert_eq!(after_areas.len(), 1);
        let rel_area_err = (before_areas[0] - after_areas[0]).abs() / before_areas[0].max(1.0);
        assert!(
            rel_area_err < 1e-6,
            "room area changed beyond numerical grid precision: {} vs {} (rel={})",
            before_areas[0],
            after_areas[0],
            rel_area_err
        );

        // Multi-angle rigid invariance sweep across 12 arbitrary angles & translations.
        for step in 1..=12 {
            let deg = (step as f64) * 29.0;
            let rad = deg.to_radians();
            let tx = (step as f64) * 310.0 - 1500.0;
            let ty = (step as f64) * -220.0 + 900.0;
            let xform = |p: [f64; 2]| -> [f64; 2] {
                [
                    p[0] * rad.cos() - p[1] * rad.sin() + tx,
                    p[0] * rad.sin() + p[1] * rad.cos() + ty,
                ]
            };
            let sweep_req = AlignLevelRequest {
                moving_level_id: l2,
                reference_level_id: l1,
                correspondence: AlignLevelCorrespondence::TwoPoint {
                    moving_a_mm: [0.0, 0.0],
                    moving_b_mm: [6000.0, 0.0],
                    reference_a_mm: xform([0.0, 0.0]),
                    reference_b_mm: xform([6000.0, 0.0]),
                },
                elevation_delta_mm: None,
            };
            let (sweep_ops, sweep_prev) =
                align_level_operations(&aligned, &sweep_req).expect("sweep align ok");
            assert!(sweep_prev.max_anchor_residual_mm < 1e-5);
            let mut swept = aligned.clone();
            for op in &sweep_ops {
                apply_preview(&mut swept, op);
            }
            for (orig, moved) in aligned.walls_on_level(l2).zip(swept.walls_on_level(l2)) {
                assert!(
                    (orig.start().distance_to(orig.end()) - moved.start().distance_to(moved.end()))
                        .abs()
                        < 1e-5
                );
                assert_eq!(orig.thickness_mm, moved.thickness_mm);
            }
        }

        // Moving wall 0 now coincides exactly with [0,0] -> [6000,0].
        let aligned_w0 = aligned.walls_on_level(l2).next().unwrap();
        assert!(aligned_w0.start().distance_to(Point::new(0.0, 0.0)) < 1e-6);
        assert!(aligned_w0.end().distance_to(Point::new(6000.0, 0.0)) < 1e-6);
        // Asset rotated back to ~0° and sits at (2500, 1800).
        let asset = &aligned.asset_instances[0];
        assert!(
            Point::from(asset.transform.translation_mm).distance_to(Point::new(2500.0, 1800.0))
                < 1e-5
        );
        let deg_err = (asset.transform.rotation_deg % 360.0)
            .min(360.0 - (asset.transform.rotation_deg % 360.0));
        assert!(deg_err < 1e-5);
        assert_eq!(aligned.level(l2).unwrap().elevation_mm, 2700.0);
    }

    #[test]
    fn scale_mismatch_warns_without_stretching_geometry() {
        let (doc, l1, l2) = sample_two_floor_doc();
        let w0 = doc.walls_on_level(l2).next().unwrap();
        let before_len = w0.start().distance_to(w0.end());

        // Reference span is 5700 mm vs 6000 mm moving span (+5.26% / 300 mm mismatch).
        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::TwoPoint {
                moving_a_mm: w0.start_mm,
                moving_b_mm: w0.end_mm,
                reference_a_mm: [0.0, 0.0],
                reference_b_mm: [5700.0, 0.0],
            },
            elevation_delta_mm: None,
        };
        let (ops, preview) = align_level_operations(&doc, &req).expect("rigid alignment succeeds");
        assert!(preview.valid);
        assert!(preview.scale_mismatch_warning.is_some());
        assert!((preview.span_diff_mm - 300.0).abs() < 1e-4);
        assert!((preview.max_anchor_residual_mm - 150.0).abs() < 1e-4);

        let mut aligned = doc.clone();
        for op in &ops {
            apply_preview(&mut aligned, op);
        }
        let after_len = aligned
            .walls_on_level(l2)
            .next()
            .unwrap()
            .start()
            .distance_to(aligned.walls_on_level(l2).next().unwrap().end());
        assert!((after_len - before_len).abs() < 1e-6);
    }

    #[test]
    fn staircase_correspondence_and_clearance_warning_work() {
        let (mut doc, l1, l2) = sample_two_floor_doc();
        let op_id = doc.hosted_openings[0].id;
        let conn_id = Uuid::now_v7();
        let stair_id = Uuid::now_v7();
        // Stair connecting l1 -> l2 with landing offset from the slab opening on l2
        doc.level_connections.push(LevelConnection {
            id: conn_id,
            name: "Main stairs".into(),
            from: ConnectionEndpoint {
                level_id: l1,
                position_mm: [4000.0, 500.0],
                offset_mm: 0.0,
            },
            to: ConnectionEndpoint {
                level_id: l2,
                position_mm: [4000.0, 3200.0],
                offset_mm: 0.0,
            },
            unknown: Default::default(),
        });
        doc.staircases.push(Staircase {
            id: stair_id,
            name: "Main stairs".into(),
            connection_id: conn_id,
            width_mm: 950.0,
            risers: 16,
            guard_height_mm: 1000.0,
            opening_ids: vec![op_id],
            unknown: Default::default(),
        });

        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::Staircase {
                moving_stair_id: stair_id,
                reference_stair_id: None,
                // Landing edge on l2 is [4000 +/- 475, 3200] shifted +250 mm along +X.
                reference_start_mm: Some([3775.0, 3200.0]),
                reference_end_mm: Some([4725.0, 3200.0]),
                reverse_direction: false,
            },
            elevation_delta_mm: Some(2700.0),
        };
        let preview = preview_align_level(&doc, &req).expect("stair preview");
        assert!(preview.valid);
        // One-ended move shifts the l2 landing by +250 mm while l1 stays at (4000, 500),
        // skewing the flight direction (~5.3°) and changing the run from 2700 -> ~2712 mm.
        // Post-commit residual must reflect that skew rather than reporting a false 0.0 mm!
        assert!(
            preview.max_anchor_residual_mm > 10.0,
            "expected non-zero post-commit residual for skewed one-ended flight, got {}",
            preview.max_anchor_residual_mm
        );
        assert!(
            preview
                .stair_clearance_warnings
                .iter()
                .any(|w| w.contains("moved one landing")),
            "expected one-ended flight run/heading warning, got {:?}",
            preview.stair_clearance_warnings
        );
        assert!(
            preview
                .stair_clearance_warnings
                .iter()
                .any(|w| w.contains("slab opening")),
            "expected slab opening overhang warning, got {:?}",
            preview.stair_clearance_warnings
        );

        // Reference staircase touching moving_level_id must be rejected.
        let bad_ref = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::Staircase {
                moving_stair_id: stair_id,
                reference_stair_id: Some(stair_id),
                reference_start_mm: None,
                reference_end_mm: None,
                reverse_direction: false,
            },
            elevation_delta_mm: None,
        };
        assert!(preview_align_level(&doc, &bad_ref).is_err());

        // Ambiguous request supplying BOTH referenceStairId and explicit segment must be rejected.
        let both_ref = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::Staircase {
                moving_stair_id: stair_id,
                reference_stair_id: Some(Uuid::now_v7()),
                reference_start_mm: Some([3525.0, 3200.0]),
                reference_end_mm: Some([4475.0, 3200.0]),
                reverse_direction: false,
            },
            elevation_delta_mm: None,
        };
        assert!(preview_align_level(&doc, &both_ref).is_err());
    }

    #[test]
    fn extreme_finite_anchors_exceeding_coord_bounds_are_rejected() {
        let (doc, l1, l2) = sample_two_floor_doc();
        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::TwoPoint {
                moving_a_mm: [-1e308, 0.0],
                moving_b_mm: [1e308, 0.0],
                reference_a_mm: [-1e308, 0.0],
                reference_b_mm: [1e308, 0.0],
            },
            elevation_delta_mm: None,
        };
        let err = preview_align_level(&doc, &req).unwrap_err();
        assert!(err.contains("coordinate bounds"), "unexpected err: {err}");
    }

    #[test]
    fn sub_micrometre_non_identical_joined_endpoints_survive_topology_cell_shift() {
        use domowik_format::{JoinMember, WallJoin};

        let mut doc = Document::with_ground_floor();
        let l1 = doc.levels[0].id;
        let mut l2_entity = Level::new("Upper");
        l2_entity.elevation_mm = 2700.0;
        let l2 = l2_entity.id;
        doc.levels.push(l2_entity);

        // Two joined walls on l2 whose joined endpoints differ by 0.0004 mm
        // (same topology_cell (0, 0) before alignment).
        let w1 = Wall::new(
            l2,
            Point::new(-3000.0, 0.0),
            Point::new(0.0, 0.0),
            150.0,
            2500.0,
        );
        let w2 = Wall::new(
            l2,
            Point::new(0.0004, 0.0),
            Point::new(0.0004, 3000.0),
            150.0,
            2500.0,
        );
        let w1_id = w1.id;
        let w2_id = w2.id;
        let join = WallJoin::new(vec![
            JoinMember::new(w1_id, Role::End),
            JoinMember::new(w2_id, Role::Start),
        ]);
        doc.walls.push(w1);
        doc.walls.push(w2);
        doc.joins.push(join);
        assert!(doc.validate_plan().is_empty());

        // Translate rigidly by (+0.0002, 0.0), which naively splits 0.0002 (cell 0)
        // and 0.0006 (cell 1) across the 1/1024 mm cell boundary.
        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::TwoPoint {
                moving_a_mm: [0.0, 0.0],
                moving_b_mm: [1000.0, 0.0],
                reference_a_mm: [0.0002, 0.0],
                reference_b_mm: [1000.0002, 0.0],
            },
            elevation_delta_mm: None,
        };
        let (ops, preview) = align_level_operations(&doc, &req).expect("sub-um shift succeeds");
        assert!(preview.valid);
        assert!(
            preview.join_preservation_note.is_some(),
            "sub-micrometre join canonicalization must be disclosed in diagnostics"
        );

        let mut session = Session::open_snapshot(
            Uuid::now_v7(),
            doc.clone(),
            &std::collections::BTreeMap::new(),
            &[],
            Vec::new(),
        )
        .unwrap();
        session.commit(ops).expect("session commits cleanly");
        let after = session.document();
        assert!(after.validate_plan().is_empty());
        let a_w1 = after.wall(w1_id).unwrap();
        let a_w2 = after.wall(w2_id).unwrap();
        assert_eq!(
            domowik_format::topology_cell(a_w1.end()),
            domowik_format::topology_cell(a_w2.start())
        );
        assert!((a_w1.length_mm() - 3000.0).abs() < 0.002);
        assert!((a_w2.length_mm() - 3000.0).abs() < 0.002);
    }

    #[test]
    fn preview_refuses_legacy_collinear_wall_overlap_matching_session_commit() {
        let mut doc = Document::with_ground_floor();
        let l1 = doc.levels[0].id;
        let mut l2_entity = Level::new("Upper");
        l2_entity.elevation_mm = 2700.0;
        let l2 = l2_entity.id;
        doc.levels.push(l2_entity);

        // Two collinear overlapping walls on l2 (valid per Document::validate_plan,
        // refused by Session::commit's changed-wall contact guard once moved).
        doc.walls.push(Wall::new(
            l2,
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            150.0,
            2500.0,
        ));
        doc.walls.push(Wall::new(
            l2,
            Point::new(1000.0, 0.0),
            Point::new(5000.0, 0.0),
            150.0,
            2500.0,
        ));
        assert!(doc.validate_plan().is_empty());

        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::TwoPoint {
                moving_a_mm: [0.0, 0.0],
                moving_b_mm: [4000.0, 0.0],
                reference_a_mm: [500.0, 200.0],
                reference_b_mm: [4500.0, 200.0],
            },
            elevation_delta_mm: None,
        };
        let preview = preview_align_level(&doc, &req).expect("preview returns structured refusal");
        assert!(
            !preview.valid,
            "preview must refuse collinear overlap just like Session::commit"
        );
        assert!(preview.error.is_some());
        assert!(align_level_operations(&doc, &req).is_err());
    }

    #[test]
    fn background_images_transform_rigidly_and_undo_cleanly() {
        let (mut doc, l1, l2) = sample_two_floor_doc();
        let mut bg_unknown = Map::new();
        bg_unknown.insert("opacity".into(), json!(0.6));
        let mut anchor_unknown = Map::new();
        anchor_unknown.insert("customTag".into(), json!("survey"));

        let theta = 37.0_f64.to_radians();
        let orig_tr = [
            1200.0 * theta.cos() - 800.0 * theta.sin() + 1450.0,
            1200.0 * theta.sin() + 800.0 * theta.cos() - 820.0,
        ];
        doc.levels
            .iter_mut()
            .find(|l| l.id == l2)
            .unwrap()
            .background_images
            .push(BackgroundImage {
                digest: "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                    .into(),
                anchor: Anchor {
                    translation_mm: orig_tr,
                    scale_uniform: 2.5,
                    rotation_deg: 37.0,
                    unknown: anchor_unknown.clone(),
                },
                stack_ordinal: 3,
                unknown: bg_unknown.clone(),
            });

        let w0 = doc.walls_on_level(l2).next().unwrap();
        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::TwoPoint {
                moving_a_mm: w0.start_mm,
                moving_b_mm: w0.end_mm,
                reference_a_mm: [0.0, 0.0],
                reference_b_mm: [6000.0, 0.0],
            },
            elevation_delta_mm: Some(2750.0),
        };
        let (ops, preview) = align_level_operations(&doc, &req).expect("align ok");
        assert_eq!(preview.affected_counts.background_images, 1);

        let mut session = Session::open_snapshot(
            Uuid::now_v7(),
            doc.clone(),
            &std::collections::BTreeMap::new(),
            &[],
            Vec::new(),
        )
        .unwrap();
        session.commit(ops).expect("commit ok");

        let bg_after = &session.document().level(l2).unwrap().background_images[0];
        assert!(
            Point::from(bg_after.anchor.translation_mm).distance_to(Point::new(1200.0, 800.0))
                < 1e-4
        );
        let deg_err = (bg_after.anchor.rotation_deg % 360.0)
            .min(360.0 - (bg_after.anchor.rotation_deg % 360.0));
        assert!(deg_err < 1e-4);
        assert_eq!(bg_after.anchor.scale_uniform, 2.5);
        assert_eq!(bg_after.stack_ordinal, 3);
        assert_eq!(bg_after.anchor.unknown, anchor_unknown);
        assert_eq!(bg_after.unknown, bg_unknown);

        session.undo().expect("undo ok");
        let bg_undone = &session.document().level(l2).unwrap().background_images[0];
        assert_eq!(bg_undone, &doc.level(l2).unwrap().background_images[0]);
    }

    #[test]
    fn staircase_derived_corner_exceeding_bounds_reports_real_residual_and_rejects() {
        let mut doc = Document::with_ground_floor();
        let l1 = doc.levels[0].id;
        let mut l2_entity = Level::new("Upper");
        l2_entity.elevation_mm = 2700.0;
        let l2 = l2_entity.id;
        doc.levels.push(l2_entity);

        let conn_id = Uuid::now_v7();
        let stair_id = Uuid::now_v7();
        doc.level_connections.push(LevelConnection {
            id: conn_id,
            name: "Boundary stairs".into(),
            from: ConnectionEndpoint {
                level_id: l1,
                position_mm: [9_999_500.0, -1000.0],
                offset_mm: 0.0,
            },
            to: ConnectionEndpoint {
                level_id: l2,
                position_mm: [9_999_500.0, 0.0],
                offset_mm: 0.0,
            },
            unknown: Default::default(),
        });
        doc.staircases.push(Staircase {
            id: stair_id,
            name: "Boundary stairs".into(),
            connection_id: conn_id,
            width_mm: 800.0,
            risers: 14,
            guard_height_mm: 1000.0,
            opening_ids: vec![],
            unknown: Default::default(),
        });

        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::Staircase {
                moving_stair_id: stair_id,
                reference_stair_id: None,
                reference_start_mm: Some([10_000_000.0, 400.0]),
                reference_end_mm: Some([10_000_000.0, -400.0]),
                reverse_direction: false,
            },
            elevation_delta_mm: None,
        };
        let preview = preview_align_level(&doc, &req).expect("preview returns structured refusal");
        assert!(
            !preview.valid,
            "preview must reject when a derived post-commit landing corner crosses COORD_BOUND_MM"
        );
        assert!(
            preview.max_anchor_residual_mm > 600.0,
            "must report real skewed landing corner residual (~680.5 mm), got {}",
            preview.max_anchor_residual_mm
        );
        assert!(align_level_operations(&doc, &req).is_err());
    }

    #[test]
    fn small_rotation_displacing_distant_wall_is_not_dropped_as_identity() {
        let mut doc = Document::with_ground_floor();
        let l1 = doc.levels[0].id;
        let mut l2_entity = Level::new("Upper");
        l2_entity.elevation_mm = 2700.0;
        let l2 = l2_entity.id;
        doc.levels.push(l2_entity);

        let w = Wall::new(
            l2,
            Point::new(9_000_000.0, 0.0),
            Point::new(9_001_000.0, 0.0),
            150.0,
            2500.0,
        );
        let w_id = w.id;
        doc.walls.push(w);

        let angle = 0.000_000_9_f64.to_radians();
        let req = AlignLevelRequest {
            moving_level_id: l2,
            reference_level_id: l1,
            correspondence: AlignLevelCorrespondence::TwoPoint {
                moving_a_mm: [0.0, 0.0],
                moving_b_mm: [1000.0, 0.0],
                reference_a_mm: [0.0, 0.0],
                reference_b_mm: [1000.0 * angle.cos(), 1000.0 * angle.sin()],
            },
            elevation_delta_mm: None,
        };
        let (ops, preview) = align_level_operations(&doc, &req).expect("small rotation applies");
        assert!(preview.valid);
        assert!(
            !ops.is_empty(),
            "9e-7 deg rotation moves distant wall by 0.141 mm and must not be dropped as no-op"
        );
        assert_eq!(preview.affected_counts.walls, 1);

        let mut aligned = doc.clone();
        for op in &ops {
            apply_preview(&mut aligned, op);
        }
        let moved = aligned.wall(w_id).unwrap();
        assert!(
            (moved.start().y - 9_000_000.0 * angle.sin()).abs() < 1e-6,
            "expected ~0.14137 mm shift, got {}",
            moved.start().y
        );
    }
}
