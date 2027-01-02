//! Conservative, deterministic document-diff classification for incremental 3D
//! scene updates.
//!
//! Units are plan millimetres (`f64`). Every function in this module is pure
//! and deterministic: identical `(prev, next)` inputs always produce identical
//! [`SceneChangeSet`] values with sorted, deduplicated UUID lists. Any
//! structural, topological, dimensional, material, source, shadow-eligibility,
//! or origin-envelope change conservatively sets
//! [`SceneChangeSet::full_rebuild_required`] to `true` so callers fall back
//! cleanly to the full scene builder.

use crate::{asset_pose, compute_origin_mm_for_set, resolve_contact_shadow_receiver};
use domowik_format::{AssetAttachment, AssetInstance, Document, Wall};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Maximum per-axis plan-plane distance (in millimetres) an entity or scene
/// centroid may drift from the cached scene origin before forcing a full
/// origin rebase.
///
/// Keeping rebased GPU coordinates within ±100 m guarantees `f32` ULP stays
/// under 10 µm, preserving planar contact-shadow lift (`1.5 mm`) without
/// z-fighting while avoiding full-scene rebases on ordinary edits.
pub const ORIGIN_REBASE_THRESHOLD_MM: f64 = 100_000.0;

/// Classification of 3D-relevant changes between two authoritative
/// [`Document`] revisions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SceneChangeSet {
    /// Asset instances whose 3D pose (plan translation, yaw, tilt, or
    /// shadow-preserving elevation/mount parameters) changed while geometry,
    /// source, dimensions, materials, and shadow eligibility stayed unchanged.
    pub changed_poses: Vec<Uuid>,
    /// Entities whose appearance or material palette changed.
    pub changed_materials: Vec<Uuid>,
    /// Entities whose geometry, source, dimensions, level assignment, or
    /// structural topology changed, plus newly added entities.
    pub changed_geometry: Vec<Uuid>,
    /// Entities present in the previous revision and absent in the next.
    pub removed_entities: Vec<Uuid>,
    /// Levels touched by any classified change.
    pub dirty_levels: Vec<Uuid>,
    /// Conservative fallback flag: `true` whenever a full scene rebuild is
    /// required (any structural edit, add/delete/resize, source/material
    /// change, shadow-eligibility flip, or origin-drift threshold exceeded).
    pub full_rebuild_required: bool,
}

impl SceneChangeSet {
    /// Returns `true` when no 3D-relevant changes occurred and no rebuild is
    /// required.
    pub fn is_empty(&self) -> bool {
        !self.full_rebuild_required
            && self.changed_poses.is_empty()
            && self.changed_materials.is_empty()
            && self.changed_geometry.is_empty()
            && self.removed_entities.is_empty()
            && self.dirty_levels.is_empty()
    }

    /// Returns `true` when the diff can be satisfied solely by updating the
    /// cached transforms, bounds, and contact shadows of [`Self::changed_poses`]
    /// in place.
    pub fn can_apply_incremental_poses(&self) -> bool {
        !self.full_rebuild_required
            && !self.changed_poses.is_empty()
            && self.changed_materials.is_empty()
            && self.changed_geometry.is_empty()
            && self.removed_entities.is_empty()
    }

    fn canonicalize(&mut self) {
        self.changed_poses.sort();
        self.changed_poses.dedup();
        self.changed_materials.sort();
        self.changed_materials.dedup();
        self.changed_geometry.sort();
        self.changed_geometry.dedup();
        self.removed_entities.sort();
        self.removed_entities.dedup();
        self.dirty_levels.sort();
        self.dirty_levels.dedup();
    }
}

/// Returns `true` when `origin_mm` is finite and every visible entity
/// coordinate in `doc` (filtered to `levels`, or all levels when `None`) lies
/// within [`ORIGIN_REBASE_THRESHOLD_MM`] per axis of `origin_mm`.
pub fn origin_within_envelope(
    doc: &Document,
    levels: Option<&[Uuid]>,
    origin_mm: [f64; 2],
) -> bool {
    if !origin_mm[0].is_finite() || !origin_mm[1].is_finite() {
        return false;
    }
    let filter: Option<BTreeSet<Uuid>> = levels.map(|ls| ls.iter().copied().collect());
    let in_scope = |level_id: Uuid| match &filter {
        Some(ids) => ids.contains(&level_id),
        None => true,
    };
    let within = |p: [f64; 2]| {
        p[0].is_finite()
            && p[1].is_finite()
            && (p[0] - origin_mm[0]).abs() <= ORIGIN_REBASE_THRESHOLD_MM
            && (p[1] - origin_mm[1]).abs() <= ORIGIN_REBASE_THRESHOLD_MM
    };
    for w in &doc.walls {
        if in_scope(w.level_id) && (!within(w.start_mm) || !within(w.end_mm)) {
            return false;
        }
    }
    for a in &doc.asset_instances {
        if in_scope(a.level_id) && !within(a.transform.translation_mm) {
            return false;
        }
    }
    for b in &doc.construction_bodies {
        if in_scope(b.level_id) && !b.footprint.corners().into_iter().all(within) {
            return false;
        }
    }
    for s in &doc.staircases {
        if let Some(c) = doc.connection(s.connection_id) {
            if in_scope(c.from.level_id) || in_scope(c.to.level_id) {
                let fp = domowik_format::RectFootprint {
                    start_mm: c.from.position_mm,
                    end_mm: c.to.position_mm,
                    width_mm: s.width_mm,
                };
                if !fp.corners().into_iter().all(within) {
                    return false;
                }
            }
        }
    }
    true
}

/// Pure, conservative, deterministic classification of what changed between
/// two authoritative document revisions.
///
/// Uses `prev`'s document-wide centroid as the reference origin for the
/// [`ORIGIN_REBASE_THRESHOLD_MM`] drift check. Callers that retain a cached
/// visible-level baseline origin should use
/// [`classify_document_diff_with_origin`].
pub fn classify_document_diff(prev: &Document, next: &Document) -> SceneChangeSet {
    classify_document_diff_with_origin(prev, next, None, None)
}

/// Like [`classify_document_diff`], evaluating origin drift against an
/// explicit `baseline_origin_mm` (when supplied) over the requested `levels`
/// (or all levels when `None`).
pub fn classify_document_diff_with_origin(
    prev: &Document,
    next: &Document,
    levels: Option<&[Uuid]>,
    baseline_origin_mm: Option<[f64; 2]>,
) -> SceneChangeSet {
    let mut cs = SceneChangeSet::default();

    if prev.document_id != next.document_id || prev.unknown != next.unknown {
        cs.full_rebuild_required = true;
    }

    diff_levels(prev, next, &mut cs);
    diff_walls(prev, next, &mut cs);
    diff_openings(prev, next, &mut cs);
    diff_joins(prev, next, &mut cs);
    diff_room_records(prev, next, &mut cs);
    diff_construction_bodies(prev, next, &mut cs);
    diff_hosted_openings(prev, next, &mut cs);
    diff_level_connections(prev, next, &mut cs);
    diff_staircases(prev, next, &mut cs);
    diff_assets(prev, next, &mut cs);

    let filter: Option<BTreeSet<Uuid>> = levels.map(|ls| ls.iter().copied().collect());
    if !cs.full_rebuild_required && !cs.changed_poses.is_empty() {
        let ref_origin =
            baseline_origin_mm.unwrap_or_else(|| compute_origin_mm_for_set(prev, filter.as_ref()));
        if !ref_origin[0].is_finite() || !ref_origin[1].is_finite() {
            cs.full_rebuild_required = true;
        } else {
            let within_origin = |p: [f64; 2]| {
                p[0].is_finite()
                    && p[1].is_finite()
                    && (p[0] - ref_origin[0]).abs() <= ORIGIN_REBASE_THRESHOLD_MM
                    && (p[1] - ref_origin[1]).abs() <= ORIGIN_REBASE_THRESHOLD_MM
            };
            let fresh_origin = compute_origin_mm_for_set(next, filter.as_ref());
            if !within_origin(fresh_origin) {
                cs.full_rebuild_required = true;
            } else {
                for &id in &cs.changed_poses {
                    let Some(asset) = next.asset_instance(id) else {
                        cs.full_rebuild_required = true;
                        break;
                    };
                    if let Some(ref ids) = filter {
                        if !ids.contains(&asset.level_id) {
                            continue;
                        }
                    }
                    if !within_origin(asset.transform.translation_mm) {
                        cs.full_rebuild_required = true;
                        break;
                    }
                    if asset.attachment.is_some() {
                        if let Some(level) = next.level(asset.level_id) {
                            let pose = asset_pose::placement_in_doc(
                                next,
                                asset,
                                [0.0, 0.0],
                                level.elevation_mm,
                                1.0,
                            );
                            let resolved_mm =
                                [pose.position_m[0] * 1000.0, -pose.position_m[2] * 1000.0];
                            if !within_origin(resolved_mm) {
                                cs.full_rebuild_required = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    cs.canonicalize();
    cs
}

fn diff_levels(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.levels == next.levels {
        return;
    }
    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.levels.iter().map(|l| (l.id, l)).collect();
    let next_map: BTreeMap<Uuid, _> = next.levels.iter().map(|l| (l.id, l)).collect();
    for (&id, &old_l) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                cs.dirty_levels.push(id);
            }
            Some(&new_l) if old_l != new_l => {
                cs.changed_geometry.push(id);
                cs.dirty_levels.push(id);
            }
            _ => {}
        }
    }
    for &id in next_map.keys() {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            cs.dirty_levels.push(id);
        }
    }
}

fn wall_diff_is_color_only(old_w: &Wall, new_w: &Wall) -> bool {
    if old_w.id != new_w.id
        || old_w.level_id != new_w.level_id
        || old_w.start_mm != new_w.start_mm
        || old_w.end_mm != new_w.end_mm
        || old_w.thickness_mm != new_w.thickness_mm
        || old_w.height_mm != new_w.height_mm
        || old_w.style_refs != new_w.style_refs
    {
        return false;
    }
    for key in old_w.unknown.keys().chain(new_w.unknown.keys()) {
        if old_w.unknown.get(key) == new_w.unknown.get(key) {
            continue;
        }
        if !matches!(key.as_str(), "color" | "colorLeft" | "colorRight") {
            return false;
        }
    }
    true
}

fn diff_walls(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.walls == next.walls {
        return;
    }
    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.walls.iter().map(|w| (w.id, w)).collect();
    let next_map: BTreeMap<Uuid, _> = next.walls.iter().map(|w| (w.id, w)).collect();
    for (&id, &old_w) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                cs.dirty_levels.push(old_w.level_id);
            }
            Some(&new_w) if old_w != new_w => {
                if wall_diff_is_color_only(old_w, new_w) {
                    cs.changed_materials.push(id);
                } else {
                    cs.changed_geometry.push(id);
                }
                cs.dirty_levels.push(old_w.level_id);
                cs.dirty_levels.push(new_w.level_id);
            }
            _ => {}
        }
    }
    for (&id, &new_w) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            cs.dirty_levels.push(new_w.level_id);
        }
    }
}

fn diff_openings(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.openings == next.openings {
        return;
    }
    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.openings.iter().map(|o| (o.id, o)).collect();
    let next_map: BTreeMap<Uuid, _> = next.openings.iter().map(|o| (o.id, o)).collect();
    for (&id, &old_o) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                if let Some(w) = prev.wall(old_o.host_wall_id) {
                    cs.dirty_levels.push(w.level_id);
                }
            }
            Some(&new_o) if old_o != new_o => {
                cs.changed_geometry.push(id);
                if let Some(w) = prev.wall(old_o.host_wall_id) {
                    cs.dirty_levels.push(w.level_id);
                }
                if let Some(w) = next.wall(new_o.host_wall_id) {
                    cs.dirty_levels.push(w.level_id);
                }
            }
            _ => {}
        }
    }
    for (&id, &new_o) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            if let Some(w) = next.wall(new_o.host_wall_id) {
                cs.dirty_levels.push(w.level_id);
            }
        }
    }
}

fn diff_joins(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.joins == next.joins {
        return;
    }
    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.joins.iter().map(|j| (j.id, j)).collect();
    let next_map: BTreeMap<Uuid, _> = next.joins.iter().map(|j| (j.id, j)).collect();
    let mark_join_levels =
        |doc: &Document, join: &domowik_format::WallJoin, out: &mut Vec<Uuid>| {
            for m in &join.members {
                if let Some(w) = doc.wall(m.wall_id) {
                    out.push(w.level_id);
                }
            }
        };
    for (&id, &old_j) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                mark_join_levels(prev, old_j, &mut cs.dirty_levels);
            }
            Some(&new_j) if old_j != new_j => {
                cs.changed_geometry.push(id);
                mark_join_levels(prev, old_j, &mut cs.dirty_levels);
                mark_join_levels(next, new_j, &mut cs.dirty_levels);
            }
            _ => {}
        }
    }
    for (&id, &new_j) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            mark_join_levels(next, new_j, &mut cs.dirty_levels);
        }
    }
}

fn diff_room_records(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.room_records == next.room_records {
        return;
    }
    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.room_records.iter().map(|r| (r.id, r)).collect();
    let next_map: BTreeMap<Uuid, _> = next.room_records.iter().map(|r| (r.id, r)).collect();
    for (&id, &old_r) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                cs.dirty_levels.push(old_r.level_id);
            }
            Some(&new_r) if old_r != new_r => {
                cs.changed_geometry.push(id);
                cs.dirty_levels.push(old_r.level_id);
                cs.dirty_levels.push(new_r.level_id);
            }
            _ => {}
        }
    }
    for (&id, &new_r) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            cs.dirty_levels.push(new_r.level_id);
        }
    }
}

fn diff_construction_bodies(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.construction_bodies == next.construction_bodies {
        return;
    }
    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.construction_bodies.iter().map(|b| (b.id, b)).collect();
    let next_map: BTreeMap<Uuid, _> = next.construction_bodies.iter().map(|b| (b.id, b)).collect();
    for (&id, &old_b) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                cs.dirty_levels.push(old_b.level_id);
            }
            Some(&new_b) if old_b != new_b => {
                cs.changed_geometry.push(id);
                cs.dirty_levels.push(old_b.level_id);
                cs.dirty_levels.push(new_b.level_id);
            }
            _ => {}
        }
    }
    for (&id, &new_b) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            cs.dirty_levels.push(new_b.level_id);
        }
    }
}

fn diff_hosted_openings(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.hosted_openings == next.hosted_openings {
        return;
    }
    cs.full_rebuild_required = true;
    let host_level = |doc: &Document, host: domowik_format::OpeningHost| -> Option<Uuid> {
        match host {
            domowik_format::OpeningHost::LevelFloor(level_id) => Some(level_id),
            domowik_format::OpeningHost::ConstructionBody(body_id) => doc
                .construction_bodies
                .iter()
                .find(|b| b.id == body_id)
                .map(|b| b.level_id),
        }
    };
    let prev_map: BTreeMap<Uuid, _> = prev.hosted_openings.iter().map(|o| (o.id, o)).collect();
    let next_map: BTreeMap<Uuid, _> = next.hosted_openings.iter().map(|o| (o.id, o)).collect();
    for (&id, &old_o) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                if let Some(level_id) = host_level(prev, old_o.host) {
                    cs.dirty_levels.push(level_id);
                }
            }
            Some(&new_o) if old_o != new_o => {
                cs.changed_geometry.push(id);
                if let Some(level_id) = host_level(prev, old_o.host) {
                    cs.dirty_levels.push(level_id);
                }
                if let Some(level_id) = host_level(next, new_o.host) {
                    cs.dirty_levels.push(level_id);
                }
            }
            _ => {}
        }
    }
    for (&id, &new_o) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            if let Some(level_id) = host_level(next, new_o.host) {
                cs.dirty_levels.push(level_id);
            }
        }
    }
}

fn diff_level_connections(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.level_connections == next.level_connections {
        return;
    }
    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.level_connections.iter().map(|c| (c.id, c)).collect();
    let next_map: BTreeMap<Uuid, _> = next.level_connections.iter().map(|c| (c.id, c)).collect();
    for (&id, &old_c) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                cs.dirty_levels.push(old_c.from.level_id);
                cs.dirty_levels.push(old_c.to.level_id);
            }
            Some(&new_c) if old_c != new_c => {
                cs.changed_geometry.push(id);
                cs.dirty_levels.push(old_c.from.level_id);
                cs.dirty_levels.push(old_c.to.level_id);
                cs.dirty_levels.push(new_c.from.level_id);
                cs.dirty_levels.push(new_c.to.level_id);
            }
            _ => {}
        }
    }
    for (&id, &new_c) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            cs.dirty_levels.push(new_c.from.level_id);
            cs.dirty_levels.push(new_c.to.level_id);
        }
    }
}

fn diff_staircases(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    if prev.staircases == next.staircases {
        return;
    }
    cs.full_rebuild_required = true;
    let mark_stair_levels =
        |doc: &Document, stair: &domowik_format::Staircase, out: &mut Vec<Uuid>| {
            if let Some(c) = doc.connection(stair.connection_id) {
                out.push(c.from.level_id);
                out.push(c.to.level_id);
            }
        };
    let prev_map: BTreeMap<Uuid, _> = prev.staircases.iter().map(|s| (s.id, s)).collect();
    let next_map: BTreeMap<Uuid, _> = next.staircases.iter().map(|s| (s.id, s)).collect();
    for (&id, &old_s) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                mark_stair_levels(prev, old_s, &mut cs.dirty_levels);
            }
            Some(&new_s) if old_s != new_s => {
                cs.changed_geometry.push(id);
                mark_stair_levels(prev, old_s, &mut cs.dirty_levels);
                mark_stair_levels(next, new_s, &mut cs.dirty_levels);
            }
            _ => {}
        }
    }
    for (&id, &new_s) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            mark_stair_levels(next, new_s, &mut cs.dirty_levels);
        }
    }
}

fn shadow_eligible_for_diff(doc: &Document, asset: &AssetInstance) -> Option<bool> {
    let level = doc.level(asset.level_id)?;
    let pose = asset_pose::placement_in_doc(doc, asset, [0.0, 0.0], level.elevation_mm, 1.0);
    Some(
        resolve_contact_shadow_receiver(doc, asset, &pose, [0.0, 0.0], level.elevation_mm, |_| 1.0)
            .is_some(),
    )
}

fn pose_values_are_finite(asset: &AssetInstance) -> bool {
    if !asset.transform.translation_mm[0].is_finite()
        || !asset.transform.translation_mm[1].is_finite()
        || !asset.transform.rotation_deg.is_finite()
        || !asset.transform.scale_uniform.is_finite()
        || asset.transform.scale_uniform <= 0.0
    {
        return false;
    }
    match &asset.attachment {
        None | Some(AssetAttachment::Floor) => true,
        Some(AssetAttachment::FloorSurface { thickness_mm }) => {
            thickness_mm.is_finite() && *thickness_mm > 0.0
        }
        Some(AssetAttachment::Wall {
            u,
            elevation_mm,
            inset_mm,
            ..
        }) => u.is_finite() && elevation_mm.is_finite() && inset_mm.is_finite(),
        Some(AssetAttachment::Ceiling {
            drop_mm,
            ceiling_height_mm,
        }) => {
            drop_mm.is_finite()
                && ceiling_height_mm
                    .map(|h| h.is_finite() && h > 0.0)
                    .unwrap_or(true)
        }
    }
}

fn classify_asset_pair(
    prev_doc: &Document,
    next_doc: &Document,
    old_a: &AssetInstance,
    new_a: &AssetInstance,
    cs: &mut SceneChangeSet,
) {
    if old_a == new_a {
        return;
    }
    cs.dirty_levels.push(old_a.level_id);
    cs.dirty_levels.push(new_a.level_id);

    // Structural / source / dimensional / metadata changes require a full rebuild.
    if old_a.level_id != new_a.level_id
        || old_a.source != new_a.source
        || old_a.transform.scale_uniform != new_a.transform.scale_uniform
        || old_a.transform.unknown != new_a.transform.unknown
        || old_a.display_name != new_a.display_name
        || old_a.role != new_a.role
        || !pose_values_are_finite(new_a)
    {
        cs.changed_geometry.push(new_a.id);
        cs.full_rebuild_required = true;
        return;
    }

    let attachment_pose_only = match (&old_a.attachment, &new_a.attachment) {
        (a, b) if a == b => true,
        (Some(AssetAttachment::Wall { .. }), Some(AssetAttachment::Wall { .. })) => true,
        (Some(AssetAttachment::Ceiling { .. }), Some(AssetAttachment::Ceiling { .. })) => true,
        _ => false,
    };
    if !attachment_pose_only {
        cs.changed_geometry.push(new_a.id);
        cs.full_rebuild_required = true;
        return;
    }

    let mut material_changed = false;
    let mut pose_meta_changed = false;
    for key in old_a.unknown.keys().chain(new_a.unknown.keys()) {
        if old_a.unknown.get(key) == new_a.unknown.get(key) {
            continue;
        }
        match key.as_str() {
            "editorElevationMm" | "editorRotationXDeg" | "editorRotationYDeg" => {
                pose_meta_changed = true;
            }
            "materialColors" => {
                material_changed = true;
            }
            // Includes editorFootprintMm, editorHeightMm, and any unrecognized extension keys.
            _ => {
                cs.changed_geometry.push(new_a.id);
                cs.full_rebuild_required = true;
                return;
            }
        }
    }

    let pose_changed = old_a.transform.translation_mm != new_a.transform.translation_mm
        || old_a.transform.rotation_deg != new_a.transform.rotation_deg
        || old_a.attachment != new_a.attachment
        || pose_meta_changed;

    if material_changed {
        cs.changed_materials.push(new_a.id);
        if pose_changed {
            cs.changed_poses.push(new_a.id);
        }
        cs.full_rebuild_required = true;
        return;
    }

    // Adding or removing a planar floor contact shadow changes node topology and
    // potentially mesh residency (`builtin:contact_shadow`), so fall back cleanly.
    let old_shadow = shadow_eligible_for_diff(prev_doc, old_a);
    let new_shadow = shadow_eligible_for_diff(next_doc, new_a);
    if old_shadow.is_none() || old_shadow != new_shadow {
        cs.changed_geometry.push(new_a.id);
        cs.full_rebuild_required = true;
        return;
    }

    if pose_changed {
        cs.changed_poses.push(new_a.id);
    } else {
        // Defensive fallback if `old_a != new_a` via a non-pose field (e.g. NaN).
        cs.changed_geometry.push(new_a.id);
        cs.full_rebuild_required = true;
    }
}

fn diff_assets(prev: &Document, next: &Document, cs: &mut SceneChangeSet) {
    let same_order = prev.asset_instances.len() == next.asset_instances.len()
        && prev
            .asset_instances
            .iter()
            .zip(&next.asset_instances)
            .all(|(a, b)| a.id == b.id);

    if same_order {
        for (old_a, new_a) in prev.asset_instances.iter().zip(&next.asset_instances) {
            classify_asset_pair(prev, next, old_a, new_a, cs);
        }
        // Moving a host surface underneath an unmoved elevated asset can flip
        // that asset's receiver-aware contact shadow; fall back conservatively.
        if !cs.full_rebuild_required && !cs.changed_poses.is_empty() {
            let dirty: BTreeSet<Uuid> = cs.dirty_levels.iter().copied().collect();
            for (old_a, new_a) in prev.asset_instances.iter().zip(&next.asset_instances) {
                if old_a == new_a
                    && dirty.contains(&new_a.level_id)
                    && shadow_eligible_for_diff(prev, old_a)
                        != shadow_eligible_for_diff(next, new_a)
                {
                    cs.changed_geometry.push(new_a.id);
                    cs.full_rebuild_required = true;
                    break;
                }
            }
        }
        return;
    }

    cs.full_rebuild_required = true;
    let prev_map: BTreeMap<Uuid, _> = prev.asset_instances.iter().map(|a| (a.id, a)).collect();
    let next_map: BTreeMap<Uuid, _> = next.asset_instances.iter().map(|a| (a.id, a)).collect();
    for (&id, &old_a) in &prev_map {
        match next_map.get(&id) {
            None => {
                cs.removed_entities.push(id);
                cs.dirty_levels.push(old_a.level_id);
            }
            Some(&new_a) => {
                classify_asset_pair(prev, next, old_a, new_a, cs);
            }
        }
    }
    for (&id, &new_a) in &next_map {
        if !prev_map.contains_key(&id) {
            cs.changed_geometry.push(id);
            cs.dirty_levels.push(new_a.level_id);
        }
    }
}
