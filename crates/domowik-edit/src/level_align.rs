//! Strictly rigid multi-floor horizontal alignment and vertical elevation update (WP-2.2).
//!
//! Aligns all geometry on a `moving_level_id` to match a `reference_level_id` via an exact
//! 2D rigid Euclidean transform `(dx, dy, dYaw)` (zero scaling, zero shear, preserving every
//! wall length, wall thickness, and room area to `< 0.01 mm`) plus an optional confirmed
//! floor-to-floor elevation update, committed as one atomic undoable batch.

use crate::apply_preview;
use domowik_document::operation::Operation;
use domowik_format::{
    Document, InstanceTransform, LevelConnection, Point, RectFootprint, Staircase, COORD_BOUND_MM,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map};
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
    /// Matches a staircase's landing/flight axis on the moving level to either
    /// another staircase on the reference level or an explicit reference landing
    /// segment (`reference_start_mm -> reference_end_mm`).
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
        for pt in [moving_a, moving_b, ref_a, ref_b] {
            if !pt[0].is_finite() || !pt[1].is_finite() {
                return Err("alignment anchor coordinates must be finite".into());
            }
        }
        let mvx = moving_b[0] - moving_a[0];
        let mvy = moving_b[1] - moving_a[1];
        let rvx = ref_b[0] - ref_a[0];
        let rvy = ref_b[1] - ref_a[1];
        let m_len = mvx.hypot(mvy);
        let r_len = rvx.hypot(rvy);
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
            d_rad -= 2.0 * std::f64::consts::TAU / 2.0;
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
        self.dx_mm.abs() < 1e-6 && self.dy_mm.abs() < 1e-6 && self.rotation_deg.abs() < 1e-6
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

fn resolve_stair_endpoints(
    doc: &Document,
    stair_id: Uuid,
) -> Result<([f64; 2], [f64; 2], &LevelConnection), String> {
    let stair = doc
        .staircase(stair_id)
        .ok_or_else(|| format!("unknown staircase {stair_id}"))?;
    let conn = doc
        .connection(stair.connection_id)
        .ok_or_else(|| format!("staircase {stair_id} is missing its level connection"))?;
    Ok((conn.from.position_mm, conn.to.position_mm, conn))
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
            let (m_start, m_end, m_conn) = resolve_stair_endpoints(doc, *moving_stair_id)?;
            if m_conn.from.level_id != request.moving_level_id
                && m_conn.to.level_id != request.moving_level_id
            {
                return Err(format!(
                    "moving staircase {moving_stair_id} does not connect to moving level {}",
                    request.moving_level_id
                ));
            }
            let (r_start, r_end) = if let Some(ref_stair_id) = reference_stair_id {
                let (rs, re, r_conn) = resolve_stair_endpoints(doc, *ref_stair_id)?;
                if r_conn.from.level_id != request.reference_level_id
                    && r_conn.to.level_id != request.reference_level_id
                {
                    return Err(format!(
                        "reference staircase {ref_stair_id} does not connect to reference level {}",
                        request.reference_level_id
                    ));
                }
                (rs, re)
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

fn build_rigid_level_ops(
    doc: &Document,
    request: &AlignLevelRequest,
    tf: Rigid2D,
    applied_elevation_mm: f64,
    update_elevation: bool,
) -> Result<(Vec<Operation>, AlignLevelAffectedCounts), String> {
    let moving_id = request.moving_level_id;
    let mut ops = Vec::new();
    let mut counts = AlignLevelAffectedCounts::default();

    if update_elevation {
        let mut fields = Map::new();
        fields.insert("elevationMm".into(), json!(applied_elevation_mm));
        ops.push(Operation::set_fields(moving_id, fields));
    }

    if tf.is_identity() {
        return Ok((ops, counts));
    }

    let mut walls: Vec<_> = doc.walls_on_level(moving_id).collect();
    walls.sort_by_key(|w| w.id);
    for w in walls {
        let s = tf.apply_point(w.start_mm);
        let e = tf.apply_point(w.end_mm);
        check_point_in_bounds(s, "wall start")?;
        check_point_in_bounds(e, "wall end")?;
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

    Ok((ops, counts))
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

fn collect_stair_clearance_warnings(doc: &Document, moving_level_id: Uuid) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut stairs: Vec<&Staircase> = doc.staircases.iter().collect();
    stairs.sort_by_key(|s| s.id);
    for s in stairs {
        let Some(conn) = doc.connection(s.connection_id) else {
            continue;
        };
        if conn.from.level_id != moving_level_id && conn.to.level_id != moving_level_id {
            continue;
        }
        let (Some(z_from), Some(z_to)) = (conn.from.elevation_mm(doc), conn.to.elevation_mm(doc))
        else {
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
            let Some(op) = doc.hosted_openings.iter().find(|o| o.id == *op_id) else {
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

fn evaluate_align_level(
    doc: &Document,
    request: &AlignLevelRequest,
) -> Result<(AlignLevelPreview, Vec<Operation>), String> {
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

    let a_aligned = tf.apply_point(m_a);
    let b_aligned = tf.apply_point(m_b);
    let anchor_a_residual_mm = Point::from(a_aligned).distance_to(r_a.into());
    let anchor_b_residual_mm = Point::from(b_aligned).distance_to(r_b.into());
    let max_anchor_residual_mm = anchor_a_residual_mm.max(anchor_b_residual_mm);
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

    let (ops, counts) =
        build_rigid_level_ops(doc, request, tf, applied_elevation_mm, update_elevation)?;

    let mut preview_doc = doc.clone();
    for op in &ops {
        apply_preview(&mut preview_doc, op);
    }
    let validation_errors = preview_doc.validate_plan();
    let (valid, error) = if validation_errors.is_empty() {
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
    };
    let stair_clearance_warnings =
        collect_stair_clearance_warnings(&preview_doc, request.moving_level_id);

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
        affected_counts: counts,
        error,
    };
    Ok((preview, ops))
}

/// Read-only preview of a rigid multi-floor level alignment with residual, scale,
/// and stair slab-opening diagnostics. Never mutates `doc`.
pub fn preview_align_level(
    doc: &Document,
    request: &AlignLevelRequest,
) -> Result<AlignLevelPreview, String> {
    let (preview, _ops) = evaluate_align_level(doc, request)?;
    Ok(preview)
}

/// Builds one atomic, undoable operation batch rigidly aligning `moving_level_id`
/// against `reference_level_id`, returning both the validated operations and
/// alignment diagnostics. Refuses whole if validation fails.
pub fn align_level_operations(
    doc: &Document,
    request: &AlignLevelRequest,
) -> Result<(Vec<Operation>, AlignLevelPreview), String> {
    let (preview, ops) = evaluate_align_level(doc, request)?;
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
                reference_start_mm: Some([4000.0, 500.0]),
                reference_end_mm: Some([4000.0, 3200.0]),
                reverse_direction: false,
            },
            elevation_delta_mm: Some(2700.0),
        };
        let preview = preview_align_level(&doc, &req).expect("stair preview");
        assert!(preview.valid);
        assert!(preview.max_anchor_residual_mm < 1e-6);
        // Opening on l2 was rotated by 37° while stair connection endpoints were aligned to [4000,500]->[4000,3200],
        // so stair slab-opening offset must be flagged in stair_clearance_warnings!
        assert!(
            preview
                .stair_clearance_warnings
                .iter()
                .any(|w| w.contains("slab opening")),
            "expected slab opening overhang warning, got {:?}",
            preview.stair_clearance_warnings
        );
    }
}
