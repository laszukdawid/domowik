//! Spatial clearance query commands shared by CLI, MCP, and hosted services.
//!
//! Wraps [`domowik_geometry::clearance`] with reference resolution, stable JSON
//! serialization, and human-readable formatting.

use crate::error::{Candidate, CommandError, Result};
use crate::{levels, refs};
use domowik_format::{AssetInstance, Document, DIMENSION_CAP_MM};
use domowik_geometry::clearance::{
    self, AssetClearanceReport, CandidatePlacement, ClearanceStatus, ClearanceWitness,
    LevelClearanceReport, MeasurementProvenance, ObstacleKind, DEFAULT_WALKWAY_THRESHOLD_MM,
};
use domowik_geometry::rooms;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Wire-serializable clearance witness with exact plan coordinates in mm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearanceWitnessDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_asset_id: Option<Uuid>,
    pub obstacle_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obstacle_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obstacle_label: Option<String>,
    pub min_distance_mm: f64,
    pub target_point_mm: [f64; 2],
    pub obstacle_point_mm: [f64; 2],
    pub threshold_mm: f64,
    pub status: String,
}

impl From<&ClearanceWitness> for ClearanceWitnessDto {
    fn from(w: &ClearanceWitness) -> Self {
        Self {
            target_asset_id: w.target_asset_id,
            obstacle_kind: w.obstacle_kind.as_str().to_owned(),
            obstacle_id: w.obstacle_kind.entity_id(),
            obstacle_label: w.obstacle_label.clone(),
            min_distance_mm: w.min_distance_mm,
            target_point_mm: [w.target_point_mm.x, w.target_point_mm.y],
            obstacle_point_mm: [w.obstacle_point_mm.x, w.obstacle_point_mm.y],
            threshold_mm: w.threshold_mm,
            status: w.status.as_str().to_owned(),
        }
    }
}

/// Summary counts and minimum clearance for a clearance query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearanceSummaryDto {
    pub status: String,
    pub checked_assets: usize,
    pub pass_count: usize,
    pub tight_count: usize,
    pub blocked_count: usize,
    pub door_swing_collisions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_clearance_mm: Option<f64>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Unified response payload for `domowik clearance --json` and MCP `plan_clearance`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearanceReport {
    /// Query mode: `"level"`, `"asset"`, or `"candidate"`.
    pub mode: String,
    pub level_id: Uuid,
    pub level_name: String,
    /// Measurement provenance: `"manual"`, `"calibrated-scan"`, `"uncalibrated-scan"`, or `"catalog-approx"`.
    pub provenance: String,
    pub threshold_mm: f64,
    pub summary: ClearanceSummaryDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nearest_witness: Option<ClearanceWitnessDto>,
    pub witnesses: Vec<ClearanceWitnessDto>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

fn validate_threshold(threshold_mm: f64) -> Result<f64> {
    if !threshold_mm.is_finite() || threshold_mm <= 0.0 || threshold_mm > DIMENSION_CAP_MM {
        return Err(CommandError::usage(format!(
            "min-walkway-mm must be finite and in (0, {DIMENSION_CAP_MM}]"
        )));
    }
    Ok(threshold_mm)
}

/// Resolves an asset instance reference by UUID, short-ID hex suffix (4+ hex
/// chars, optional `#`), or unique display name (optional level filter).
pub fn resolve_asset<'a>(
    doc: &'a Document,
    reference: &str,
    level_filter: Option<Uuid>,
    plan_label: &str,
) -> Result<&'a AssetInstance> {
    let trimmed = reference.trim();
    if trimmed.is_empty() {
        return Err(CommandError::usage("asset reference must not be empty"));
    }
    let pool: Vec<&AssetInstance> = doc
        .asset_instances
        .iter()
        .filter(|a| level_filter.is_none_or(|lvl| a.level_id == lvl))
        .collect();

    if let Ok(id) = Uuid::parse_str(trimmed) {
        if let Some(a) = pool.iter().copied().find(|a| a.id == id) {
            return Ok(a);
        }
        return Err(CommandError::not_found(format!(
            "asset {trimmed} not found in {plan_label}"
        )));
    }

    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() >= 4 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let lower = hex.to_ascii_lowercase();
        let matches: Vec<&AssetInstance> = pool
            .iter()
            .copied()
            .filter(|a| a.id.simple().to_string().ends_with(&lower))
            .collect();
        match matches.as_slice() {
            [only] => return Ok(only),
            many if many.len() > 1 => {
                return Err(CommandError::ambiguous(
                    format!("asset reference {reference:?} matches multiple instances; use a longer ID or UUID"),
                    many.iter()
                        .map(|a| Candidate {
                            id: a.id,
                            label: a
                                .display_name
                                .clone()
                                .unwrap_or_else(|| refs::short_id(a.id)),
                            level: doc.level(a.level_id).map(|l| l.name.clone()),
                        })
                        .collect(),
                ));
            }
            _ => {}
        }
    }

    // Exact display name match, then case-insensitive fallback.
    let exact: Vec<&AssetInstance> = pool
        .iter()
        .copied()
        .filter(|a| a.display_name.as_deref() == Some(trimmed))
        .collect();
    let matches = if !exact.is_empty() {
        exact
    } else {
        pool.iter()
            .copied()
            .filter(|a| {
                a.display_name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(trimmed))
            })
            .collect()
    };
    match matches.as_slice() {
        [only] => Ok(only),
        [] => Err(CommandError::not_found(format!(
            "asset {reference:?} not found in {plan_label}"
        ))),
        many => Err(CommandError::ambiguous(
            format!("asset name {reference:?} is ambiguous; use its short ID or UUID"),
            many.iter()
                .map(|a| Candidate {
                    id: a.id,
                    label: a
                        .display_name
                        .clone()
                        .unwrap_or_else(|| refs::short_id(a.id)),
                    level: doc.level(a.level_id).map(|l| l.name.clone()),
                })
                .collect(),
        )),
    }
}

fn resolve_target_level(
    doc: &Document,
    level_name: Option<&str>,
    plan_label: &str,
) -> Result<(Uuid, String)> {
    let level_id = match level_name {
        Some(name) => levels::resolve_level(doc, Some(name), plan_label)?,
        None => levels::resolve_level(doc, None, plan_label)?,
    };
    let name = doc
        .level(level_id)
        .map(|l| l.name.clone())
        .unwrap_or_else(|| level_id.to_string());
    Ok((level_id, name))
}

fn from_single_report(
    mode: &'static str,
    level_id: Uuid,
    level_name: String,
    report: AssetClearanceReport,
) -> ClearanceReport {
    let (pass_count, tight_count, blocked_count) = match report.status {
        ClearanceStatus::Pass => (1, 0, 0),
        ClearanceStatus::Tight => (0, 1, 0),
        ClearanceStatus::Blocked => (0, 0, 1),
    };
    let min_clearance_mm = report.nearest_witness.as_ref().map(|w| w.min_distance_mm);
    let nearest_witness = report
        .nearest_witness
        .as_ref()
        .map(ClearanceWitnessDto::from);
    let witnesses: Vec<ClearanceWitnessDto> = if report.issues.is_empty() {
        nearest_witness.iter().cloned().collect()
    } else {
        report
            .issues
            .iter()
            .map(ClearanceWitnessDto::from)
            .collect()
    };
    ClearanceReport {
        mode: mode.to_owned(),
        level_id,
        level_name,
        provenance: report.provenance.as_str().to_owned(),
        threshold_mm: report.threshold_mm,
        summary: ClearanceSummaryDto {
            status: report.status.as_str().to_owned(),
            checked_assets: 1,
            pass_count,
            tight_count,
            blocked_count,
            door_swing_collisions: report.door_swing_collision_count,
            min_clearance_mm,
        },
        asset_id: report.asset_id,
        asset_label: report.asset_label,
        nearest_witness,
        witnesses,
        truncated: report.truncated,
    }
}

fn from_level_report(level_name: String, report: LevelClearanceReport) -> ClearanceReport {
    let min_clearance_mm = report.nearest_witness.as_ref().map(|w| w.min_distance_mm);
    let nearest_witness = report
        .nearest_witness
        .as_ref()
        .map(ClearanceWitnessDto::from);
    let witnesses: Vec<ClearanceWitnessDto> = report
        .witnesses
        .iter()
        .map(ClearanceWitnessDto::from)
        .collect();

    ClearanceReport {
        mode: "level".to_owned(),
        level_id: report.level_id,
        level_name,
        provenance: report.provenance.as_str().to_owned(),
        threshold_mm: report.threshold_mm,
        summary: ClearanceSummaryDto {
            status: report.status.as_str().to_owned(),
            checked_assets: report.checked_assets,
            pass_count: report.pass_count,
            tight_count: report.tight_count,
            blocked_count: report.blocked_count,
            door_swing_collisions: report.door_swing_collisions,
            min_clearance_mm,
        },
        asset_id: None,
        asset_label: None,
        nearest_witness,
        witnesses,
        truncated: report.truncated,
    }
}

/// Runs a whole-level spatial clearance report across all walking-height floor-standing assets.
pub fn query_level(
    doc: &Document,
    level_name: Option<&str>,
    threshold_mm: f64,
    plan_label: &str,
) -> Result<ClearanceReport> {
    let threshold = validate_threshold(threshold_mm)?;
    let (level_id, resolved_name) = resolve_target_level(doc, level_name, plan_label)?;
    let level_rooms = rooms::project_level(doc, level_id);
    let rep = clearance::level_clearance_report(doc, &level_rooms, level_id, threshold, None);
    Ok(from_level_report(resolved_name, rep))
}

/// Inspects spatial clearances for one placed asset instance.
pub fn query_asset(
    doc: &Document,
    asset_ref: &str,
    level_name: Option<&str>,
    threshold_mm: f64,
    plan_label: &str,
) -> Result<ClearanceReport> {
    let threshold = validate_threshold(threshold_mm)?;
    let level_filter = match level_name {
        Some(name) => Some(levels::resolve_level(doc, Some(name), plan_label)?),
        None => None,
    };
    let asset = resolve_asset(doc, asset_ref, level_filter, plan_label)?;
    let level_id = asset.level_id;
    let level_label = doc
        .level(level_id)
        .map(|l| l.name.clone())
        .unwrap_or_else(|| level_id.to_string());
    let level_rooms = rooms::project_level(doc, level_id);
    let rep =
        clearance::measure_asset_clearances(doc, &level_rooms, level_id, asset.id, threshold, None)
            .ok_or_else(|| {
                CommandError::refused(format!(
                    "could not evaluate clearance for asset #{}",
                    refs::short_id(asset.id)
                ))
            })?;
    Ok(from_single_report("asset", level_id, level_label, rep))
}

/// Evaluates a hypothetical candidate placement rectangle without mutating `doc`.
pub fn query_candidate(
    doc: &Document,
    level_name: Option<&str>,
    candidate: &CandidatePlacement,
    plan_label: &str,
) -> Result<ClearanceReport> {
    query_candidate_with_approximation(doc, level_name, candidate, false, plan_label)
}

/// Like [`query_candidate`], allowing callers (such as MCP `plan_clearance`
/// when `height_mm` is omitted) to flag that the candidate's own dimensions
/// relied on approximate defaults.
pub fn query_candidate_with_approximation(
    doc: &Document,
    level_name: Option<&str>,
    candidate: &CandidatePlacement,
    candidate_approximate: bool,
    plan_label: &str,
) -> Result<ClearanceReport> {
    validate_threshold(candidate.threshold_mm)?;
    let (level_id, resolved_name) = resolve_target_level(doc, level_name, plan_label)?;
    let level_rooms = rooms::project_level(doc, level_id);
    let rep = clearance::check_candidate_placement_with_approximation(
        doc,
        &level_rooms,
        level_id,
        candidate,
        candidate_approximate,
        None,
    )
    .ok_or_else(|| {
        CommandError::usage(
            "candidate placement dimensions, coordinates, elevation, or rotation are invalid or out of bounds",
        )
    })?;
    Ok(from_single_report(
        "candidate",
        level_id,
        resolved_name,
        rep,
    ))
}

/// Formats a [`ClearanceReport`] for terminal output.
pub fn render(report: &ClearanceReport) -> String {
    let mut out = String::new();
    let header_subject = match (&report.asset_label, report.asset_id) {
        (Some(label), Some(id)) => format!("{label} (#{})", refs::short_id(id)),
        (None, Some(id)) => format!("#{}", refs::short_id(id)),
        _ => format!(
            "{} ({} asset(s))",
            report.level_name, report.summary.checked_assets
        ),
    };
    out.push_str(&format!(
        "Clearance [{}]: {} — {} (threshold {:.0} mm, provenance: {})\n",
        report.mode, header_subject, report.summary.status, report.threshold_mm, report.provenance
    ));
    out.push_str(&format!(
        "  summary: {} pass, {} tight, {} blocked ({} door-swing collision(s))\n",
        report.summary.pass_count,
        report.summary.tight_count,
        report.summary.blocked_count,
        report.summary.door_swing_collisions
    ));
    if report.truncated {
        out.push_str(
            "  note: results truncated to resource limits (partial clearance evaluation)\n",
        );
    }
    let is_est = matches!(
        MeasurementProvenance::parse(&report.provenance),
        Some(MeasurementProvenance::UncalibratedScan | MeasurementProvenance::CatalogApprox)
    );
    let prefix = if is_est { "~" } else { "" };
    for w in &report.witnesses {
        let obs = match (&w.obstacle_label, w.obstacle_id) {
            (Some(label), Some(id)) => format!("{label} (#{})", refs::short_id(id)),
            (Some(label), None) => label.clone(),
            (None, Some(id)) => format!("{} (#{})", w.obstacle_kind, refs::short_id(id)),
            (None, None) => w.obstacle_kind.clone(),
        };
        let target_tag = w
            .target_asset_id
            .map(|id| format!("asset #{} -> ", refs::short_id(id)))
            .unwrap_or_default();
        if w.obstacle_kind == ObstacleKind::DoorSwing(Uuid::nil()).as_str() {
            out.push_str(&format!(
                "  [{}] {target_tag}{obs}: door swing blocked ({:.0} mm penetration)\n",
                w.status,
                w.min_distance_mm.abs()
            ));
        } else if w.min_distance_mm < 0.0 {
            out.push_str(&format!(
                "  [{}] {target_tag}{obs}: overlap by {:.0} mm\n",
                w.status,
                w.min_distance_mm.abs()
            ));
        } else {
            out.push_str(&format!(
                "  [{}] {target_tag}{obs}: {prefix}{:.0} mm ({prefix}{:.0} cm)\n",
                w.status,
                w.min_distance_mm,
                w.min_distance_mm / 10.0
            ));
        }
    }
    out
}

/// Default walkway clearance threshold re-exported for callers.
pub const DEFAULT_THRESHOLD_MM: f64 = DEFAULT_WALKWAY_THRESHOLD_MM;

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_format::{
        AssetAttachment, AssetRole, InstanceTransform, JoinMember, Level, Opening, Point, Role,
        RoomRecord, Wall, WallJoin,
    };

    fn room_doc() -> (Document, Uuid, Uuid) {
        let mut doc = Document::new();
        let level = Level::new("Ground");
        let level_id = level.id;
        doc.levels.push(level);
        let pts = [
            (0.0, 0.0),
            (4000.0, 0.0),
            (4000.0, 3000.0),
            (0.0, 3000.0),
            (0.0, 0.0),
        ];
        let mut wids = Vec::new();
        for pair in pts.windows(2) {
            let w = Wall::new(
                level_id,
                Point::new(pair[0].0, pair[0].1),
                Point::new(pair[1].0, pair[1].1),
                200.0,
                2500.0,
            );
            wids.push(w.id);
            doc.walls.push(w);
        }
        for i in 0..4 {
            doc.joins.push(WallJoin::new(vec![
                JoinMember::new(wids[i], Role::End),
                JoinMember::new(wids[(i + 1) % 4], Role::Start),
            ]));
        }
        (doc, level_id, wids[0])
    }

    fn push_asset(
        doc: &mut Document,
        level_id: Uuid,
        name: &str,
        pos: [f64; 2],
        fp: [f64; 2],
    ) -> Uuid {
        let mut unknown = serde_json::Map::new();
        unknown.insert("editorFootprintMm".into(), serde_json::json!(fp));
        unknown.insert("editorHeightMm".into(), serde_json::json!(800.0));
        let asset = AssetInstance {
            id: Uuid::now_v7(),
            level_id,
            source: domowik_format::AssetSource::from_legacy_digest(format!(
                "sha256:{}",
                "b".repeat(64)
            )),
            transform: InstanceTransform {
                translation_mm: pos,
                scale_uniform: 1.0,
                rotation_deg: 0.0,
                unknown: Default::default(),
            },
            display_name: Some(name.to_owned()),
            attachment: Some(AssetAttachment::Floor),
            role: Some(AssetRole::Furniture),
            unknown,
        };
        let id = asset.id;
        doc.asset_instances.push(asset);
        id
    }

    #[test]
    fn provenance_reads_uncalibrated_and_calibrated_from_unknown_maps() {
        let (mut doc, level_id, _) = room_doc();
        let mut rec = RoomRecord::new(Uuid::now_v7(), level_id, Point::new(2000.0, 1500.0));
        rec.unknown.insert(
            "measurementProvenance".into(),
            serde_json::json!("calibrated-scan"),
        );
        doc.room_records.push(rec);
        let sofa_id = push_asset(
            &mut doc,
            level_id,
            "Sofa",
            [2000.0, 1500.0],
            [1000.0, 800.0],
        );

        let rep = query_asset(&doc, &sofa_id.to_string(), None, 800.0, "plan.domo").unwrap();
        assert_eq!(rep.provenance, "calibrated-scan");
        assert_eq!(rep.summary.status, "pass");

        // Uncalibrated scan on level overrides calibrated room conservatively.
        doc.levels[0]
            .unknown
            .insert("scanCalibrated".into(), serde_json::json!(false));
        let uncal = query_asset(&doc, "Sofa", None, 800.0, "plan.domo").unwrap();
        assert_eq!(uncal.provenance, "uncalibrated-scan");
        assert!(render(&uncal).contains("~1000 mm"));
    }

    #[test]
    fn level_and_candidate_queries_report_door_swing_and_tight_walkways() {
        let (mut doc, level_id, south_wall) = room_doc();
        doc.openings
            .push(Opening::door(south_wall, 0.5, 900.0, 2100.0, 200.0));
        push_asset(
            &mut doc,
            level_id,
            "Table",
            [2000.0, 1800.0],
            [800.0, 600.0],
        );

        let lvl = query_level(&doc, None, 800.0, "plan.domo").unwrap();
        assert_eq!(lvl.summary.checked_assets, 1);
        assert_eq!(lvl.summary.pass_count, 1);

        // Candidate inside door swing.
        let cand = CandidatePlacement {
            center_mm: Point::new(1900.0, 600.0),
            width_mm: 600.0,
            depth_mm: 400.0,
            rotation_deg: 0.0,
            elevation_mm: 0.0,
            height_mm: 750.0,
            threshold_mm: 800.0,
            ignore_asset_id: None,
        };
        let crep = query_candidate(&doc, None, &cand, "plan.domo").unwrap();
        assert_eq!(crep.mode, "candidate");
        assert_eq!(crep.summary.status, "blocked");
        assert_eq!(crep.summary.door_swing_collisions, 1);
    }

    #[test]
    fn missing_height_on_asset_or_neighbor_downgrades_provenance_to_catalog_approx() {
        let (mut doc, level_id, _) = room_doc();
        let sofa_id = push_asset(
            &mut doc,
            level_id,
            "Sofa",
            [1200.0, 1500.0],
            [1000.0, 800.0],
        );
        // Neighbor has footprint but NO editorHeightMm -> falls back to 900 mm.
        let mut unknown = serde_json::Map::new();
        unknown.insert(
            "editorFootprintMm".into(),
            serde_json::json!([800.0, 600.0]),
        );
        doc.asset_instances.push(AssetInstance {
            id: Uuid::now_v7(),
            level_id,
            source: domowik_format::AssetSource::from_legacy_digest(format!(
                "sha256:{}",
                "c".repeat(64)
            )),
            transform: InstanceTransform {
                translation_mm: [3000.0, 1500.0],
                scale_uniform: 1.0,
                rotation_deg: 0.0,
                unknown: Default::default(),
            },
            display_name: Some("CabinetNoHeight".into()),
            attachment: Some(AssetAttachment::Floor),
            role: Some(AssetRole::Furniture),
            unknown,
        });

        let rep = query_asset(&doc, &sofa_id.to_string(), None, 800.0, "plan.domo").unwrap();
        assert_eq!(rep.provenance, "catalog-approx");

        // Candidate query also sees neighbor missing height -> catalog-approx.
        let cand = CandidatePlacement {
            center_mm: Point::new(1200.0, 1500.0),
            width_mm: 1000.0,
            depth_mm: 800.0,
            rotation_deg: 0.0,
            elevation_mm: 0.0,
            height_mm: 800.0,
            threshold_mm: 800.0,
            ignore_asset_id: Some(sofa_id),
        };
        let crep = query_candidate(&doc, None, &cand, "plan.domo").unwrap();
        assert_eq!(crep.provenance, "catalog-approx");

        // Render surfaces truncation notice when truncated=true.
        let mut trunc_rep = crep;
        trunc_rep.truncated = true;
        assert!(render(&trunc_rep).contains("truncated"));
    }
}
