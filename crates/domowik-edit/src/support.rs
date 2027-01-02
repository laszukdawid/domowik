//! Atomic edit builders, deterministic transform propagation, safe host
//! deletion, and post-resize overhang diagnostics for horizontal
//! object-to-object support attachment (`supportedBy`).
//!
//! Pure, caller-owned operation builders with no I/O or global mutation.
//! Every edit validates invariants up front and emits one atomic operation
//! batch suitable for `Session::commit`, so single undo/redo restores host and
//! every transitive supported descendant together.

use domowik_document::operation::Operation;
use domowik_format::{
    editor_footprint_mm, editor_height_mm, host_local_to_world, normalize_angle_deg,
    normalize_zero, resolve_asset_dimensions, resolve_asset_pose_with_dims, sin_cos_deg,
    world_to_host_local, AssetAttachment, AssetInstance, Document, ResolvedAssetDimensions,
    ResolvedAssetPose, SupportAttachment, SupportSurface, COORD_BOUND_MM, DIMENSION_CAP_MM,
    EDITOR_ELEVATION_FIELD, SUPPORTED_BY_FIELD,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Optional per-asset measured physical dimensions `[width_mm, depth_mm, height_mm]`
/// supplied by callers holding decoded 3D model bounds.
///
/// Parametric assets and instances carrying explicit `editorFootprintMm` /
/// `editorHeightMm` resolve exact dimensions without entries in this map.
pub type MeasuredDimensions = HashMap<Uuid, [f64; 3]>;

/// Floating-point tolerance in millimetres for no-op pose comparisons.
const POSE_EPS_MM: f64 = 1e-9;

/// Floating-point tolerance in millimetres for footprint overhang checks so
/// flush placements never trigger spurious diagnostics from 1-ULP rounding.
const OVERHANG_EPS_MM: f64 = 1e-6;

/// Optional explicit host-local pose overrides for [`attach_supported_asset_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AttachSupportOptions {
    /// Explicit host-local `[x_mm, y_mm]` offset; `None` derives from current world poses.
    pub local_position_mm: Option<[f64; 2]>,
    /// Explicit host-relative yaw in degrees; `None` derives from current world rotations.
    pub local_rotation_deg: Option<f64>,
}

/// Non-blocking advisory emitted by [`validate_support_after_resize`] when a
/// supported child's oriented horizontal footprint overhangs its host's top
/// surface footprint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportOverhangAdvisory {
    pub host_asset_id: Uuid,
    pub child_asset_id: Uuid,
    /// Maximum protrusion past the host's X/Y footprint boundary in mm (`> 0`).
    pub max_overhang_mm: f64,
    /// Protrusion past the host's local X (`width`) bounds in mm (`>= 0`).
    pub overhang_x_mm: f64,
    /// Protrusion past the host's local Y (`depth`) bounds in mm (`>= 0`).
    pub overhang_y_mm: f64,
    /// True when the child's centre point itself lies outside the host footprint.
    pub center_outside_host: bool,
    /// True when either host or child footprint relied on fallback defaults.
    pub approximate_footprint: bool,
    /// Human-readable diagnostic summary.
    pub message: String,
}

fn asset_dims(
    asset: &AssetInstance,
    measured: Option<&MeasuredDimensions>,
) -> ResolvedAssetDimensions {
    let m = measured.and_then(|map| map.get(&asset.id).copied());
    resolve_asset_dimensions(asset, m, [1000.0, 1000.0], None)
}

fn asset_world_pose(
    doc: &Document,
    asset: &AssetInstance,
    measured: Option<&MeasuredDimensions>,
) -> (ResolvedAssetPose, ResolvedAssetDimensions) {
    let dims = asset_dims(asset, measured);
    let pose = resolve_asset_pose_with_dims(doc, asset, dims);
    (pose, dims)
}

fn asset_top_elevation_mm(pose: &ResolvedAssetPose, dims: &ResolvedAssetDimensions) -> f64 {
    normalize_zero(pose.elevation_mm + dims.scaled_mm[2])
}

fn check_coord_pair(p: [f64; 2], label: &str) -> Result<(), String> {
    if !p.iter().all(|v| v.is_finite() && v.abs() <= COORD_BOUND_MM) {
        return Err(format!("{label} is outside the supported coordinate range"));
    }
    Ok(())
}

fn check_elevation(v: f64, label: &str) -> Result<(), String> {
    if !v.is_finite() || v.abs() > COORD_BOUND_MM {
        return Err(format!("{label} is outside the supported coordinate range"));
    }
    Ok(())
}

/// Attaches `child_id` to `host_id`'s horizontal `surface` with vertical
/// `clearance_mm`, deriving host-local `(local_position_mm, local_rotation_deg)`
/// from their current world poses and snapping the child's `editorElevationMm`
/// to `host_top_elevation_mm + clearance_mm`.
///
/// Validates host/child existence, same-level consistency, single authoritative
/// transform parent (refuses wall/ceiling-mounted children), non-negative finite
/// clearance, and cycle-free DAG invariants. If `child_id` already supports
/// descendants of its own, their world poses propagate in the same atomic batch.
pub fn attach_supported_asset(
    doc: &Document,
    child_id: Uuid,
    host_id: Uuid,
    surface: SupportSurface,
    clearance_mm: f64,
) -> Result<Vec<Operation>, String> {
    attach_supported_asset_with_options(
        doc,
        child_id,
        host_id,
        surface,
        clearance_mm,
        AttachSupportOptions::default(),
        None,
    )
}

/// Like [`attach_supported_asset`], allowing explicit host-local coordinates /
/// yaw overrides and optional caller-measured model dimensions.
pub fn attach_supported_asset_with_options(
    doc: &Document,
    child_id: Uuid,
    host_id: Uuid,
    surface: SupportSurface,
    clearance_mm: f64,
    options: AttachSupportOptions,
    measured: Option<&MeasuredDimensions>,
) -> Result<Vec<Operation>, String> {
    let child = doc
        .asset_instance(child_id)
        .ok_or("unknown child asset instance")?;
    let host = doc
        .asset_instance(host_id)
        .ok_or("unknown host asset instance")?;

    if child_id == host_id {
        return Err("an asset cannot be supported by itself".into());
    }
    if child.level_id != host.level_id {
        return Err("child and host assets must be on the same level".into());
    }
    if matches!(
        child.attachment,
        Some(AssetAttachment::Wall { .. } | AssetAttachment::Ceiling { .. })
    ) {
        return Err(
            "cannot attach a wall- or ceiling-mounted asset to a support host; detach it first"
                .into(),
        );
    }
    if !clearance_mm.is_finite() || clearance_mm < 0.0 || clearance_mm > DIMENSION_CAP_MM {
        return Err(format!(
            "clearanceMm must be finite and in [0, {DIMENSION_CAP_MM}]"
        ));
    }

    // Cycle check: walking support ancestors from `host_id` must never reach `child_id`.
    let mut cursor = Some(host_id);
    let mut visited = HashSet::new();
    while let Some(cur) = cursor {
        if cur == child_id {
            return Err(
                "attaching to this host would create a cycle in the support hierarchy".into(),
            );
        }
        if !visited.insert(cur) {
            return Err("host belongs to an existing cycle in the support hierarchy".into());
        }
        cursor = doc
            .asset_instance(cur)
            .and_then(AssetInstance::supported_by_host);
    }

    let (host_pose, host_dims) = asset_world_pose(doc, host, measured);
    let host_top_mm = asset_top_elevation_mm(&host_pose, &host_dims);
    let (child_pose, _) = asset_world_pose(doc, child, measured);

    let (derived_local_pos, derived_local_rot) = world_to_host_local(
        host_pose.translation_mm,
        host_pose.rotation_deg,
        child_pose.translation_mm,
        child_pose.rotation_deg,
    );
    let local_position_mm = options.local_position_mm.unwrap_or(derived_local_pos);
    let local_rotation_deg = options.local_rotation_deg.unwrap_or(derived_local_rot);

    let support = SupportAttachment {
        host_asset_id: host_id,
        surface,
        local_position_mm,
        clearance_mm,
        local_rotation_deg,
    }
    .normalized();
    support.validate_fields()?;

    let target_pose = host_local_to_world(
        host_pose.translation_mm,
        host_pose.rotation_deg,
        host_top_mm,
        &support,
    );
    check_coord_pair(target_pose.translation_mm, "supported child position")?;
    check_elevation(target_pose.elevation_mm, "supported child elevation")?;

    let mut fields = Map::new();
    let current_support = child.support_attachment().ok().flatten();
    if current_support.as_ref() != Some(&support) || !child.unknown.contains_key(SUPPORTED_BY_FIELD)
    {
        fields.insert(
            SUPPORTED_BY_FIELD.into(),
            serde_json::to_value(&support).map_err(|e| e.to_string())?,
        );
    }

    let mut next_transform = child.transform.clone();
    next_transform.translation_mm = target_pose.translation_mm;
    next_transform.rotation_deg = target_pose.rotation_deg;
    let transform_changed =
        (next_transform.translation_mm[0] - child.transform.translation_mm[0]).abs() > POSE_EPS_MM
            || (next_transform.translation_mm[1] - child.transform.translation_mm[1]).abs()
                > POSE_EPS_MM
            || (next_transform.rotation_deg - child.transform.rotation_deg).abs() > POSE_EPS_MM;
    if transform_changed {
        fields.insert(
            "transform".into(),
            serde_json::to_value(&next_transform).map_err(|e| e.to_string())?,
        );
    }

    let elev_changed = match child.editor_elevation_mm() {
        Some(cur) => (cur - target_pose.elevation_mm).abs() > POSE_EPS_MM,
        None => true,
    };
    if elev_changed {
        fields.insert(
            EDITOR_ELEVATION_FIELD.into(),
            json!(target_pose.elevation_mm),
        );
    }

    if fields.is_empty() {
        return Ok(Vec::new());
    }

    let mut ops = vec![Operation::set_fields(child_id, fields)];
    append_support_propagation(doc, &mut ops, &[child_id], measured)?;
    Ok(ops)
}

/// Clears `supportedBy` on `child_id` while preserving its exact current world
/// position, rotation, and `editorElevationMm`.
///
/// Returns an empty vector when `child_id` is not currently supported.
pub fn detach_supported_asset(doc: &Document, child_id: Uuid) -> Result<Vec<Operation>, String> {
    let child = doc
        .asset_instance(child_id)
        .ok_or("unknown asset instance")?;
    if !child.unknown.contains_key(SUPPORTED_BY_FIELD) {
        return Ok(Vec::new());
    }
    Ok(vec![Operation::set_fields(
        child_id,
        Map::from_iter([(SUPPORTED_BY_FIELD.into(), Value::Null)]),
    )])
}

/// Computes deterministic `setFields` operations updating world `transform`
/// (`translationMm`, `rotationDeg`) and `editorElevationMm` for every
/// transitive supported descendant of `changed_host_ids` in topological
/// parent-before-child order.
///
/// `projected_doc` must already reflect the new poses and dimensions of every
/// host in `changed_host_ids`.
pub fn propagate_support_transforms(
    projected_doc: &Document,
    changed_host_ids: &[Uuid],
) -> Result<Vec<Operation>, String> {
    propagate_support_transforms_with_dimensions(projected_doc, changed_host_ids, None)
}

/// Like [`propagate_support_transforms`], accepting optional caller-measured
/// model dimensions.
pub fn propagate_support_transforms_with_dimensions(
    projected_doc: &Document,
    changed_host_ids: &[Uuid],
    measured: Option<&MeasuredDimensions>,
) -> Result<Vec<Operation>, String> {
    let descendants = projected_doc.supported_descendants_topological(changed_host_ids);
    if descendants.is_empty() {
        return Ok(Vec::new());
    }

    let mut working = projected_doc.clone();
    let mut ops = Vec::new();

    for child_id in descendants {
        let Some(child) = working.asset_instance(child_id).cloned() else {
            continue;
        };
        let Ok(Some(support)) = child.support_attachment() else {
            continue;
        };
        let Some(host) = working.asset_instance(support.host_asset_id) else {
            continue;
        };

        let (host_pose, host_dims) = asset_world_pose(&working, host, measured);
        let host_top_mm = asset_top_elevation_mm(&host_pose, &host_dims);
        let target_pose = host_local_to_world(
            host_pose.translation_mm,
            host_pose.rotation_deg,
            host_top_mm,
            &support,
        );
        check_coord_pair(target_pose.translation_mm, "propagated child position")?;
        check_elevation(target_pose.elevation_mm, "propagated child elevation")?;

        let mut fields = Map::new();
        let mut next_transform = child.transform.clone();
        next_transform.translation_mm = target_pose.translation_mm;
        next_transform.rotation_deg = target_pose.rotation_deg;

        let transform_changed =
            (next_transform.translation_mm[0] - child.transform.translation_mm[0]).abs()
                > POSE_EPS_MM
                || (next_transform.translation_mm[1] - child.transform.translation_mm[1]).abs()
                    > POSE_EPS_MM
                || (next_transform.rotation_deg - child.transform.rotation_deg).abs() > POSE_EPS_MM;
        if transform_changed {
            fields.insert(
                "transform".into(),
                serde_json::to_value(&next_transform).map_err(|e| e.to_string())?,
            );
        }

        let elev_changed = match child.editor_elevation_mm() {
            Some(cur) => (cur - target_pose.elevation_mm).abs() > POSE_EPS_MM,
            None => target_pose.elevation_mm.abs() > POSE_EPS_MM,
        };
        if elev_changed {
            fields.insert(
                EDITOR_ELEVATION_FIELD.into(),
                json!(target_pose.elevation_mm),
            );
        }

        if !fields.is_empty() {
            let op = Operation::set_fields(child_id, fields);
            crate::apply_preview(&mut working, &op);
            ops.push(op);
        }
    }

    Ok(ops)
}

/// Atomically moves, rotates, and/or updates the elevation of `asset_id` and
/// propagates updated world transforms to every transitive supported descendant
/// inside the same undoable batch.
///
/// When `asset_id` is itself supported by a host, its `supportedBy` local
/// offset/rotation (and `clearanceMm` when `elevation_mm` is supplied) are
/// updated to remain synchronized with its new world pose. Attempting to lower
/// a supported child below its host's top surface is refused.
pub fn set_asset_pose_operations(
    doc: &Document,
    asset_id: Uuid,
    translation_mm: Option<[f64; 2]>,
    rotation_deg: Option<f64>,
    elevation_mm: Option<f64>,
) -> Result<Vec<Operation>, String> {
    set_asset_pose_with_dimensions(
        doc,
        asset_id,
        translation_mm,
        rotation_deg,
        elevation_mm,
        None,
    )
}

/// Like [`set_asset_pose_operations`], accepting optional caller-measured model
/// dimensions.
pub fn set_asset_pose_with_dimensions(
    doc: &Document,
    asset_id: Uuid,
    translation_mm: Option<[f64; 2]>,
    rotation_deg: Option<f64>,
    elevation_mm: Option<f64>,
    measured: Option<&MeasuredDimensions>,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;

    if translation_mm.is_none() && rotation_deg.is_none() && elevation_mm.is_none() {
        return Ok(Vec::new());
    }
    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
        return Err(
            "cannot directly move or rotate a wall-attached asset; update its wall attachment or detach it first"
                .into(),
        );
    }
    if elevation_mm.is_some() && matches!(asset.attachment, Some(AssetAttachment::Ceiling { .. })) {
        return Err(
            "cannot directly change elevation of a ceiling-attached asset; update its ceiling dropMm or detach it first"
                .into(),
        );
    }

    if let Some(t) = translation_mm {
        check_coord_pair(t, "asset position")?;
    }
    if let Some(r) = rotation_deg {
        if !r.is_finite() {
            return Err("asset rotation must be finite".into());
        }
    }
    if let Some(e) = elevation_mm {
        check_elevation(e, "asset elevation")?;
    }

    let next_translation = translation_mm
        .map(|[x, y]| [normalize_zero(x), normalize_zero(y)])
        .unwrap_or(asset.transform.translation_mm);
    let next_rotation = rotation_deg
        .map(normalize_angle_deg)
        .unwrap_or(asset.transform.rotation_deg);
    let current_elev = asset.editor_elevation_mm().unwrap_or(0.0);
    let next_elev = elevation_mm.map(normalize_zero).unwrap_or(current_elev);

    let mut fields = Map::new();
    let mut next_transform = asset.transform.clone();
    next_transform.translation_mm = next_translation;
    next_transform.rotation_deg = next_rotation;
    let transform_changed =
        (next_transform.translation_mm[0] - asset.transform.translation_mm[0]).abs() > POSE_EPS_MM
            || (next_transform.translation_mm[1] - asset.transform.translation_mm[1]).abs()
                > POSE_EPS_MM
            || (next_transform.rotation_deg - asset.transform.rotation_deg).abs() > POSE_EPS_MM;
    if transform_changed {
        fields.insert(
            "transform".into(),
            serde_json::to_value(&next_transform).map_err(|e| e.to_string())?,
        );
    }

    if elevation_mm.is_some()
        && ((next_elev - current_elev).abs() > POSE_EPS_MM || asset.editor_elevation_mm().is_none())
    {
        fields.insert(EDITOR_ELEVATION_FIELD.into(), json!(next_elev));
    }

    // Keep `supportedBy` coherent if this asset is itself supported by a host.
    if let Some(support) = asset.support_attachment()? {
        let host = doc
            .asset_instance(support.host_asset_id)
            .ok_or("support host asset is missing from document")?;
        let (host_pose, host_dims) = asset_world_pose(doc, host, measured);
        let host_top_mm = asset_top_elevation_mm(&host_pose, &host_dims);
        let (local_pos, local_rot) = world_to_host_local(
            host_pose.translation_mm,
            host_pose.rotation_deg,
            next_translation,
            next_rotation,
        );
        let clearance_mm = if elevation_mm.is_some() {
            let diff = next_elev - host_top_mm;
            if diff < -POSE_EPS_MM {
                return Err(
                    "cannot lower a supported asset below its host's top surface; detach it first"
                        .into(),
                );
            }
            if diff <= 0.0 {
                0.0
            } else {
                diff
            }
        } else {
            support.clearance_mm
        };
        let updated = SupportAttachment {
            host_asset_id: support.host_asset_id,
            surface: support.surface,
            local_position_mm: local_pos,
            clearance_mm,
            local_rotation_deg: local_rot,
        }
        .normalized();
        updated.validate_fields()?;
        if updated != support {
            fields.insert(
                SUPPORTED_BY_FIELD.into(),
                serde_json::to_value(&updated).map_err(|e| e.to_string())?,
            );
        }
    }

    if fields.is_empty() {
        return Ok(Vec::new());
    }

    let mut ops = vec![Operation::set_fields(asset_id, fields)];
    append_support_propagation(doc, &mut ops, &[asset_id], measured)?;
    Ok(ops)
}

/// Atomically resizes an asset instance's unscaled physical `[width_mm, depth_mm]`
/// and/or `height_mm` and propagates updated elevations (and wall-hosted poses)
/// to every transitive supported descendant in the same undoable batch.
///
/// Works uniformly for parametric furniture and model/placeholder instances.
/// Call [`validate_support_after_resize`] on the resulting document to inspect
/// non-blocking overhang advisories for supported children.
pub fn resize_asset_operations(
    doc: &Document,
    asset_id: Uuid,
    footprint_mm: Option<[f64; 2]>,
    height_mm: Option<f64>,
) -> Result<Vec<Operation>, String> {
    resize_asset_with_dimensions(doc, asset_id, footprint_mm, height_mm, None)
}

/// Like [`resize_asset_operations`], accepting optional caller-measured model
/// dimensions.
pub fn resize_asset_with_dimensions(
    doc: &Document,
    asset_id: Uuid,
    footprint_mm: Option<[f64; 2]>,
    height_mm: Option<f64>,
    measured: Option<&MeasuredDimensions>,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    if footprint_mm.is_none() && height_mm.is_none() {
        return Ok(Vec::new());
    }
    if let Some([w, d]) = footprint_mm {
        if !w.is_finite()
            || !d.is_finite()
            || w <= 0.0
            || d <= 0.0
            || w > DIMENSION_CAP_MM
            || d > DIMENSION_CAP_MM
        {
            return Err(format!(
                "footprint dimensions must be finite and in (0, {DIMENSION_CAP_MM}]"
            ));
        }
    }
    if let Some(h) = height_mm {
        if !h.is_finite() || h <= 0.0 || h > DIMENSION_CAP_MM {
            return Err(format!(
                "heightMm must be finite and in (0, {DIMENSION_CAP_MM}]"
            ));
        }
    }

    if let Some(existing_spec) = asset.parametric() {
        let mut next_spec = existing_spec.clone();
        let [cur_w, cur_d, cur_h] = next_spec.dimensions_mm();
        let [next_w, next_d] = footprint_mm.unwrap_or([cur_w, cur_d]);
        let next_h = height_mm.unwrap_or(cur_h);
        next_spec.set_dimensions_mm(next_w, next_d, next_h);
        let mut ops = crate::furniture::update_parametric(doc, asset_id, next_spec, None)?;
        // `update_parametric` already propagates without custom measured dims;
        // if caller supplied measured dims for non-parametric descendants, ensure
        // propagation uses them.
        if measured.is_some() && !ops.is_empty() {
            let host_op = ops.remove(0);
            ops.clear();
            ops.push(host_op);
            append_support_propagation(doc, &mut ops, &[asset_id], measured)?;
        }
        return Ok(ops);
    }

    let mut fields = Map::new();
    let mut preview = asset.clone();
    if let Some([w, d]) = footprint_mm {
        let fp = [normalize_zero(w), normalize_zero(d)];
        if editor_footprint_mm(asset) != Some(fp) {
            fields.insert("editorFootprintMm".into(), json!(fp));
            preview
                .unknown
                .insert("editorFootprintMm".into(), json!(fp));
        }
    }
    if let Some(h) = height_mm {
        let h = normalize_zero(h);
        if editor_height_mm(asset) != Some(h) {
            fields.insert("editorHeightMm".into(), json!(h));
            preview.unknown.insert("editorHeightMm".into(), json!(h));
        }
        if matches!(asset.attachment, Some(AssetAttachment::FloorSurface { .. })) {
            let next_att = AssetAttachment::FloorSurface { thickness_mm: h };
            if asset.attachment.as_ref() != Some(&next_att) {
                fields.insert(
                    "attachment".into(),
                    serde_json::to_value(&next_att).map_err(|e| e.to_string())?,
                );
                preview.attachment = Some(next_att);
            }
        }
    }
    if fields.is_empty() {
        return Ok(Vec::new());
    }

    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
        let dims = asset_dims(&preview, measured);
        let pose = resolve_asset_pose_with_dims(doc, &preview, dims);
        let mut next_tf = preview.transform.clone();
        next_tf.translation_mm = pose.translation_mm;
        next_tf.rotation_deg = pose.rotation_deg;
        if next_tf != asset.transform {
            fields.insert(
                "transform".into(),
                serde_json::to_value(&next_tf).map_err(|e| e.to_string())?,
            );
        }
    }

    let mut ops = vec![Operation::set_fields(asset_id, fields)];
    append_support_propagation(doc, &mut ops, &[asset_id], measured)?;
    Ok(ops)
}

/// Atomically deletes `asset_id` after explicitly detaching every direct
/// supported child while preserving each child's exact current world position,
/// rotation, and elevation.
///
/// Never silently deletes supported children and never leaves dangling
/// `supportedBy.hostAssetId` references. A single undo recreates the host
/// before re-attaching its children so [`Document::validate`] passes after both
/// deletion and undo.
pub fn delete_asset_operations(doc: &Document, asset_id: Uuid) -> Result<Vec<Operation>, String> {
    if doc.asset_instance(asset_id).is_none() {
        return Err("unknown asset instance".into());
    }
    let mut ops = detach_children_of_deleted_assets(doc, &[asset_id]);
    ops.push(Operation::delete(asset_id));
    Ok(ops)
}

/// Detaches all direct supported children of `deleting_asset_ids` (excluding
/// assets that are themselves in `deleting_asset_ids`), in deterministic
/// ascending child-UUID order, preserving each child's exact world pose.
pub(crate) fn detach_children_of_deleted_assets(
    doc: &Document,
    deleting_asset_ids: &[Uuid],
) -> Vec<Operation> {
    if deleting_asset_ids.is_empty() {
        return Vec::new();
    }
    let deleting: HashSet<Uuid> = deleting_asset_ids.iter().copied().collect();
    let mut child_ids: Vec<Uuid> = doc
        .asset_instances
        .iter()
        .filter(|a| {
            !deleting.contains(&a.id)
                && a.supported_by_host()
                    .is_some_and(|host_id| deleting.contains(&host_id))
        })
        .map(|a| a.id)
        .collect();
    child_ids.sort_unstable();
    child_ids.dedup();
    child_ids
        .into_iter()
        .map(|child_id| {
            Operation::set_fields(
                child_id,
                Map::from_iter([(SUPPORTED_BY_FIELD.into(), Value::Null)]),
            )
        })
        .collect()
}

/// Inspects every direct supported child of `host_id` and returns non-blocking
/// [`SupportOverhangAdvisory`] diagnostics for any child whose oriented
/// horizontal footprint extends past the host's top surface footprint.
///
/// Geometry stays valid and editable; advisories are sorted deterministically
/// by ascending `child_asset_id`.
pub fn validate_support_after_resize(
    doc: &Document,
    host_id: Uuid,
) -> Vec<SupportOverhangAdvisory> {
    validate_support_after_resize_with_dimensions(doc, host_id, None)
}

/// Like [`validate_support_after_resize`], accepting optional caller-measured
/// model dimensions.
pub fn validate_support_after_resize_with_dimensions(
    doc: &Document,
    host_id: Uuid,
    measured: Option<&MeasuredDimensions>,
) -> Vec<SupportOverhangAdvisory> {
    let Some(host) = doc.asset_instance(host_id) else {
        return Vec::new();
    };
    let host_dims = asset_dims(host, measured);
    let host_half_w = host_dims.scaled_mm[0] * 0.5;
    let host_half_d = host_dims.scaled_mm[1] * 0.5;

    let mut children: Vec<&AssetInstance> = doc.supported_children(host_id).collect();
    children.sort_by_key(|c| c.id);

    let mut advisories = Vec::new();
    for child in children {
        let Ok(Some(support)) = child.support_attachment() else {
            continue;
        };
        let child_dims = asset_dims(child, measured);
        let cw = child_dims.scaled_mm[0] * 0.5;
        let cd = child_dims.scaled_mm[1] * 0.5;
        let (sin, cos) = sin_cos_deg(support.local_rotation_deg);
        let [lx, ly] = support.local_position_mm;

        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for [sx, sy] in [[-cw, -cd], [cw, -cd], [cw, cd], [-cw, cd]] {
            let px = lx + cos * sx - sin * sy;
            let py = ly + sin * sx + cos * sy;
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
        }

        let overhang_x = (max_x - host_half_w).max(-host_half_w - min_x).max(0.0);
        let overhang_y = (max_y - host_half_d).max(-host_half_d - min_y).max(0.0);
        let max_overhang = overhang_x.max(overhang_y);
        if max_overhang > OVERHANG_EPS_MM {
            let center_outside_host = lx.abs() > host_half_w + OVERHANG_EPS_MM
                || ly.abs() > host_half_d + OVERHANG_EPS_MM;
            let child_label = child
                .display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| child.id.to_string());
            let host_label = host
                .display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| host.id.to_string());
            let message = if center_outside_host {
                format!(
                    "{child_label} overhangs {host_label} by {max_overhang:.1} mm (centre lies outside host footprint)"
                )
            } else {
                format!("{child_label} overhangs {host_label} by {max_overhang:.1} mm")
            };
            advisories.push(SupportOverhangAdvisory {
                host_asset_id: host_id,
                child_asset_id: child.id,
                max_overhang_mm: normalize_zero(max_overhang),
                overhang_x_mm: normalize_zero(overhang_x),
                overhang_y_mm: normalize_zero(overhang_y),
                center_outside_host,
                approximate_footprint: host_dims.footprint_approximate
                    || child_dims.footprint_approximate,
                message,
            });
        }
    }
    advisories
}

/// Applies `ops` to a preview clone of `doc` when `changed_hosts` has at least
/// one supported descendant, then appends deterministic transform propagation
/// operations for every transitive supported descendant.
pub(crate) fn append_support_propagation(
    doc: &Document,
    ops: &mut Vec<Operation>,
    changed_hosts: &[Uuid],
    measured: Option<&MeasuredDimensions>,
) -> Result<(), String> {
    if ops.is_empty() || changed_hosts.is_empty() {
        return Ok(());
    }
    if doc
        .supported_descendants_topological(changed_hosts)
        .is_empty()
    {
        return Ok(());
    }
    let mut projected = doc.clone();
    for op in ops.iter() {
        crate::apply_preview(&mut projected, op);
    }
    let prop_ops =
        propagate_support_transforms_with_dimensions(&projected, changed_hosts, measured)?;
    ops.extend(prop_ops);
    Ok(())
}

/// If `asset_id` carries a valid `supportedBy` attachment, recomputes its
/// `local_position_mm` and `local_rotation_deg` relative to its current host
/// after an edit moved or rotated `asset_id` in world space.
pub(crate) fn sync_supported_local_after_pose_change(
    doc: &Document,
    asset_id: Uuid,
    new_translation_mm: [f64; 2],
    new_rotation_deg: f64,
    fields: &mut Map<String, Value>,
    measured: Option<&MeasuredDimensions>,
) -> Result<(), String> {
    let Some(asset) = doc.asset_instance(asset_id) else {
        return Ok(());
    };
    let Some(support) = asset.support_attachment()? else {
        return Ok(());
    };
    let Some(host) = doc.asset_instance(support.host_asset_id) else {
        return Ok(());
    };
    let (host_pose, _) = asset_world_pose(doc, host, measured);
    let (local_pos, local_rot) = world_to_host_local(
        host_pose.translation_mm,
        host_pose.rotation_deg,
        new_translation_mm,
        new_rotation_deg,
    );
    let updated = SupportAttachment {
        host_asset_id: support.host_asset_id,
        surface: support.surface,
        local_position_mm: local_pos,
        clearance_mm: support.clearance_mm,
        local_rotation_deg: local_rot,
    }
    .normalized();
    updated.validate_fields()?;
    if updated != support {
        fields.insert(
            SUPPORTED_BY_FIELD.into(),
            serde_json::to_value(&updated).map_err(|e| e.to_string())?,
        );
    }
    Ok(())
}

/// Returns wall-hosted asset IDs whose resolved pose changed between `before`
/// and `after` and that support at least one child asset.
pub(crate) fn moved_wall_hosted_support_roots(before: &Document, after: &Document) -> Vec<Uuid> {
    if after.asset_instances.is_empty() {
        return Vec::new();
    }
    let hosts_with_children: HashSet<Uuid> = after
        .asset_instances
        .iter()
        .filter_map(AssetInstance::supported_by_host)
        .collect();
    if hosts_with_children.is_empty() {
        return Vec::new();
    }

    let mut moved = Vec::new();
    for asset in &after.asset_instances {
        if !hosts_with_children.contains(&asset.id) {
            continue;
        }
        if !matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
            continue;
        }
        let Some(prev) = before.asset_instance(asset.id) else {
            continue;
        };
        let (prev_pose, _) = asset_world_pose(before, prev, None);
        let (next_pose, _) = asset_world_pose(after, asset, None);
        let changed = (prev_pose.translation_mm[0] - next_pose.translation_mm[0]).abs()
            > POSE_EPS_MM
            || (prev_pose.translation_mm[1] - next_pose.translation_mm[1]).abs() > POSE_EPS_MM
            || (prev_pose.rotation_deg - next_pose.rotation_deg).abs() > POSE_EPS_MM
            || (prev_pose.elevation_mm - next_pose.elevation_mm).abs() > POSE_EPS_MM;
        if changed {
            moved.push(asset.id);
        }
    }
    moved.sort_unstable();
    moved
}

/// Returns true when `asset_id` has `target_set` containing its own ID or any
/// strict support ancestor in `doc`.
pub(crate) fn has_support_ancestor_in(
    doc: &Document,
    asset_id: Uuid,
    target_set: &HashSet<Uuid>,
) -> bool {
    let mut cursor = doc
        .asset_instance(asset_id)
        .and_then(AssetInstance::supported_by_host);
    let mut visited = HashSet::from([asset_id]);
    while let Some(cur) = cursor {
        if target_set.contains(&cur) {
            return true;
        }
        if !visited.insert(cur) {
            break;
        }
        cursor = doc
            .asset_instance(cur)
            .and_then(AssetInstance::supported_by_host);
    }
    false
}
