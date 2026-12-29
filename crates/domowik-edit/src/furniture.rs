//! Shared atomic edit builders for parametric furniture placement,
//! customization, and source replacement (parametric ↔ imported GLB/USD/OBJ).
//!
//! Pure, caller-owned operation builders with no I/O or global mutation.
//! Every edit validates bounds up front and emits one atomic operation batch
//! suitable for `Session::commit`, preserving full undo/redo fidelity.

use domowik_document::operation::Operation;
use domowik_format::{
    layout::{resolve_asset_dimensions, resolve_asset_pose_with_dims},
    AssetAttachment, AssetDigest, AssetInstance, AssetRole, AssetSource, Document, Entity,
    ParametricAsset, COORD_BOUND_MM, DIMENSION_CAP_MM, DISPLAY_STRING_CAP_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

/// Sizing policy when replacing an existing instance with an imported 3D model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplaceSizingMode {
    /// Keep the instance's current effective physical W × D × H.
    #[default]
    KeepCurrent,
    /// Adopt the imported model's natural measured physical dimensions.
    UseModelSize,
    /// Fit the imported model proportionally inside the current instance's W × D × H box.
    FitWithinCurrent,
}

/// Target content source for an atomic [`replace_asset_source`] operation.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplaceSourceTarget {
    /// Replace with an imported/static model blob (`sha256:...`).
    Model {
        digest: AssetDigest,
        /// Natural physical dimensions `[width, depth, height]` in mm of the target model.
        model_dimensions_mm: [f64; 3],
        sizing: ReplaceSizingMode,
        /// Optional yaw adjustment (e.g. `90.0`, `180.0`, `-90.0`) for third-party
        /// models authored with a different front-facing axis.
        rotation_delta_deg: f64,
        display_name: Option<String>,
    },
    /// Replace with a parametric furniture specification.
    Parametric {
        spec: ParametricAsset,
        rotation_delta_deg: f64,
        display_name: Option<String>,
    },
}

/// Builds a single atomic batch placing a new parametric furniture instance on `level_id`.
#[allow(clippy::too_many_arguments)]
pub fn place_parametric(
    doc: &Document,
    level_id: Uuid,
    spec: ParametricAsset,
    translation_mm: [f64; 2],
    rotation_deg: f64,
    display_name: Option<String>,
    attachment: Option<AssetAttachment>,
    role: Option<AssetRole>,
) -> Result<(Uuid, Vec<Operation>), String> {
    if doc.level(level_id).is_none() {
        return Err("unknown target level".into());
    }
    spec.validate()?;
    if !translation_mm
        .iter()
        .all(|v| v.is_finite() && v.abs() <= COORD_BOUND_MM)
    {
        return Err("position is outside the supported coordinate range".into());
    }
    if !rotation_deg.is_finite() {
        return Err("rotation must be finite".into());
    }
    if let Some(ref name) = display_name {
        if name.len() > DISPLAY_STRING_CAP_BYTES {
            return Err("display name exceeds byte limit".into());
        }
    }
    let id = Uuid::now_v7();
    let mut instance = AssetInstance::from_parametric(
        id,
        level_id,
        spec,
        translation_mm,
        rotation_deg,
        display_name,
        attachment.clone(),
        role,
    );
    if matches!(attachment, Some(AssetAttachment::Wall { .. })) {
        let dims = resolve_asset_dimensions(&instance, None, [1000.0, 1000.0], Some(1000.0));
        let pose = resolve_asset_pose_with_dims(doc, &instance, dims);
        instance.transform.translation_mm = pose.translation_mm;
        instance.transform.rotation_deg = pose.rotation_deg;
    }
    Ok((id, vec![Operation::create(Entity::AssetInstance(instance))]))
}

/// Updates an existing parametric instance's specification (dimensions, doors,
/// shelves, drawers, styles, detail) in one atomic undoable batch.
///
/// Enforces `scaleUniform == 1.0`, clears any legacy `editorFootprintMm` /
/// `editorHeightMm` overrides, and recomputes fallback transform coordinates
/// when wall-attached so the front/back stays flush against the host wall.
pub fn update_parametric(
    doc: &Document,
    asset_id: Uuid,
    spec: ParametricAsset,
    display_name: Option<String>,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    if !asset.is_parametric() {
        return Err("asset instance is not parametric; use replace to convert its source".into());
    }
    spec.validate()?;
    if let Some(ref name) = display_name {
        if name.len() > DISPLAY_STRING_CAP_BYTES {
            return Err("display name exceeds byte limit".into());
        }
    }

    if asset.parametric() == Some(&spec)
        && (display_name.is_none() || asset.display_name == display_name)
        && (asset.transform.scale_uniform - 1.0).abs() <= 1e-9
    {
        return Ok(Vec::new());
    }

    let mut preview = asset.clone();
    preview.source = AssetSource::Parametric {
        spec: Box::new(spec.clone()),
    };
    preview.transform.scale_uniform = 1.0;

    let mut fields = Map::new();
    fields.insert(
        "source".into(),
        serde_json::to_value(domowik_format::AssetSourceWire::Parametric {
            spec: Box::new(spec),
        })
        .map_err(|e| e.to_string())?,
    );
    if asset.unknown.contains_key("editorFootprintMm") {
        fields.insert("editorFootprintMm".into(), Value::Null);
    }
    if asset.unknown.contains_key("editorHeightMm") {
        fields.insert("editorHeightMm".into(), Value::Null);
    }
    if let Some(name) = display_name {
        fields.insert("displayName".into(), Value::String(name));
    }

    let mut next_transform = preview.transform.clone();
    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
        let dims = resolve_asset_dimensions(&preview, None, [1000.0, 1000.0], Some(1000.0));
        let pose = resolve_asset_pose_with_dims(doc, &preview, dims);
        next_transform.translation_mm = pose.translation_mm;
        next_transform.rotation_deg = pose.rotation_deg;
    }
    if next_transform != asset.transform {
        fields.insert(
            "transform".into(),
            serde_json::to_value(&next_transform).map_err(|e| e.to_string())?,
        );
    }
    Ok(vec![Operation::set_fields(asset_id, fields)])
}

/// Atomically replaces an instance's content source (parametric <-> imported GLB/USD/OBJ
/// or model <-> model) while preserving instance UUID, level, compatible attachment,
/// and intended location.
///
/// Pass `current_model_dimensions_mm` (measured from the existing model blob when
/// model-backed) so `KeepCurrent` and `FitWithinCurrent` preserve the exact displayed
/// height of legacy models without `editorHeightMm`.
///
/// Clears source-specific `materialColors` keys (restorable via undo) so
/// incompatible material IDs never silently corrupt appearance.
pub fn replace_asset_source(
    doc: &Document,
    asset_id: Uuid,
    current_model_dimensions_mm: Option<[f64; 3]>,
    target: ReplaceSourceTarget,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    let current_dims =
        resolve_asset_dimensions(asset, current_model_dimensions_mm, [1000.0, 1000.0], None);

    let mut fields = Map::new();
    let mut preview = asset.clone();
    // Always clear incompatible material color overrides; undo restores prior palette.
    if asset.unknown.contains_key("materialColors") {
        fields.insert("materialColors".into(), Value::Null);
        preview.unknown.remove("materialColors");
    }

    let req_rot_delta = match &target {
        ReplaceSourceTarget::Model {
            rotation_delta_deg, ..
        }
        | ReplaceSourceTarget::Parametric {
            rotation_delta_deg, ..
        } => *rotation_delta_deg,
    };
    if !req_rot_delta.is_finite() {
        return Err("rotation delta must be finite".into());
    }
    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. }))
        && req_rot_delta.rem_euclid(360.0).abs() > 1e-9
        && (360.0 - req_rot_delta.rem_euclid(360.0)).abs() > 1e-9
    {
        return Err(
            "cannot apply a rotation delta to a wall-attached item; detach it from the wall first"
                .into(),
        );
    }

    match target {
        ReplaceSourceTarget::Model {
            digest,
            model_dimensions_mm,
            sizing,
            rotation_delta_deg,
            display_name,
        } => {
            if !digest.is_valid() {
                return Err("replacement model digest is malformed".into());
            }
            if !model_dimensions_mm
                .iter()
                .all(|v| v.is_finite() && *v > 0.0 && *v <= DIMENSION_CAP_MM)
            {
                return Err("replacement model dimensions are out of bounds".into());
            }
            if !rotation_delta_deg.is_finite() {
                return Err("rotation delta must be finite".into());
            }
            if let Some(ref name) = display_name {
                if name.len() > DISPLAY_STRING_CAP_BYTES {
                    return Err("display name exceeds byte limit".into());
                }
            }

            let target_dims = match sizing {
                ReplaceSizingMode::KeepCurrent => current_dims.scaled_mm,
                ReplaceSizingMode::UseModelSize => model_dimensions_mm,
                ReplaceSizingMode::FitWithinCurrent => {
                    let cur = current_dims.scaled_mm;
                    let ratio = (cur[0] / model_dimensions_mm[0])
                        .min(cur[1] / model_dimensions_mm[1])
                        .min(cur[2] / model_dimensions_mm[2]);
                    [
                        (model_dimensions_mm[0] * ratio).clamp(1.0, DIMENSION_CAP_MM),
                        (model_dimensions_mm[1] * ratio).clamp(1.0, DIMENSION_CAP_MM),
                        (model_dimensions_mm[2] * ratio).clamp(1.0, DIMENSION_CAP_MM),
                    ]
                }
            };

            fields.insert("source".into(), Value::Null);
            fields.insert("digest".into(), Value::String(digest.as_str().to_owned()));
            fields.insert(
                "editorFootprintMm".into(),
                json!([target_dims[0], target_dims[1]]),
            );
            fields.insert("editorHeightMm".into(), json!(target_dims[2]));
            if let Some(name) = display_name {
                fields.insert("displayName".into(), Value::String(name));
            }

            preview.source = AssetSource::Model { digest };
            preview.unknown.insert(
                "editorFootprintMm".into(),
                json!([target_dims[0], target_dims[1]]),
            );
            preview
                .unknown
                .insert("editorHeightMm".into(), json!(target_dims[2]));
            preview.transform.scale_uniform = 1.0;
            preview.transform.rotation_deg =
                (asset.transform.rotation_deg + rotation_delta_deg).rem_euclid(360.0);
        }
        ReplaceSourceTarget::Parametric {
            spec,
            rotation_delta_deg,
            display_name,
        } => {
            spec.validate()?;
            if !rotation_delta_deg.is_finite() {
                return Err("rotation delta must be finite".into());
            }
            if let Some(ref name) = display_name {
                if name.len() > DISPLAY_STRING_CAP_BYTES {
                    return Err("display name exceeds byte limit".into());
                }
            }

            fields.insert("digest".into(), Value::Null);
            fields.insert(
                "source".into(),
                serde_json::to_value(domowik_format::AssetSourceWire::Parametric {
                    spec: Box::new(spec.clone()),
                })
                .map_err(|e| e.to_string())?,
            );
            fields.insert("editorFootprintMm".into(), Value::Null);
            fields.insert("editorHeightMm".into(), Value::Null);
            if let Some(name) = display_name {
                fields.insert("displayName".into(), Value::String(name));
            }
            // Replacing a flat floor-surface rug with standing furniture (e.g. a
            // wardrobe) must convert the attachment to Floor and reset the Rug role
            // so the furniture is never flattened to rug thickness.
            if matches!(asset.attachment, Some(AssetAttachment::FloorSurface { .. }))
                && !spec.default_attachment().is_floor_surface()
            {
                let next_att = spec.default_attachment();
                fields.insert(
                    "attachment".into(),
                    serde_json::to_value(&next_att).map_err(|e| e.to_string())?,
                );
                preview.attachment = Some(next_att);
            }
            if asset.role == Some(AssetRole::Rug) && !spec.default_role().is_floor_surface() {
                let next_role = spec.default_role();
                fields.insert(
                    "role".into(),
                    serde_json::to_value(next_role).map_err(|e| e.to_string())?,
                );
                preview.role = Some(next_role);
            }

            preview.source = AssetSource::Parametric {
                spec: Box::new(spec),
            };
            preview.unknown.remove("editorFootprintMm");
            preview.unknown.remove("editorHeightMm");
            preview.transform.scale_uniform = 1.0;
            preview.transform.rotation_deg =
                (asset.transform.rotation_deg + rotation_delta_deg).rem_euclid(360.0);
        }
    }

    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
        let dims = resolve_asset_dimensions(&preview, None, [1000.0, 1000.0], Some(1000.0));
        let pose = resolve_asset_pose_with_dims(doc, &preview, dims);
        preview.transform.translation_mm = pose.translation_mm;
        preview.transform.rotation_deg = pose.rotation_deg;
    }
    fields.insert(
        "transform".into(),
        serde_json::to_value(&preview.transform).map_err(|e| e.to_string())?,
    );

    Ok(vec![Operation::set_fields(asset_id, fields)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_document::session::Session;

    #[test]
    fn parametric_place_update_replace_round_trip_with_full_undo_redo() {
        let doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let mut session =
            Session::open_snapshot(Uuid::now_v7(), doc, &Default::default(), &[], vec![]).unwrap();

        let spec = ParametricAsset::from_archetype("wardrobe", Some("triple")).unwrap();
        let (id, ops) = place_parametric(
            session.document(),
            level_id,
            spec.clone(),
            [1500.0, 800.0],
            0.0,
            Some("Bedroom Wardrobe".into()),
            None,
            None,
        )
        .unwrap();
        session.commit(ops).unwrap();
        assert!(session
            .document()
            .asset_instance(id)
            .unwrap()
            .is_parametric());

        // No-op update must emit zero operations so undo/redo stack stays untouched.
        let noop_ops = update_parametric(session.document(), id, spec.clone(), None).unwrap();
        assert!(noop_ops.is_empty());

        // Customize width & doors.
        let mut updated_spec = spec.clone();
        let domowik_format::ParametricKind::Wardrobe(ref mut w) = updated_spec.kind else {
            panic!("expected wardrobe");
        };
        w.width_mm = 2200.0;
        w.bottom_drawers = 2;
        let upd_ops =
            update_parametric(session.document(), id, updated_spec.clone(), None).unwrap();
        session.commit(upd_ops).unwrap();
        assert_eq!(
            session
                .document()
                .asset_instance(id)
                .unwrap()
                .parametric()
                .unwrap()
                .dimensions_mm(),
            [2200.0, 600.0, 2100.0]
        );

        // Replace parametric wardrobe with an imported GLB (fit proportionally).
        let digest = AssetDigest::new(format!("sha256:{}", "a".repeat(64))).unwrap();
        let rep_ops = replace_asset_source(
            session.document(),
            id,
            None,
            ReplaceSourceTarget::Model {
                digest: digest.clone(),
                model_dimensions_mm: [1750.0, 580.0, 2050.0],
                sizing: ReplaceSizingMode::UseModelSize,
                rotation_delta_deg: 90.0,
                display_name: Some("PAX Custom".into()),
            },
        )
        .unwrap();
        session.commit(rep_ops).unwrap();
        let after = session.document().asset_instance(id).unwrap();
        assert_eq!(after.model_digest(), Some(digest.as_str()));
        assert_eq!(after.transform.rotation_deg, 90.0);
        assert_eq!(after.display_name.as_deref(), Some("PAX Custom"));

        // Undo restores the parametric wardrobe cleanly!
        session.undo().unwrap();
        let undone = session.document().asset_instance(id).unwrap();
        assert_eq!(undone.parametric(), Some(&updated_spec));
        assert_eq!(undone.transform.rotation_deg, 0.0);
        assert_eq!(undone.display_name.as_deref(), Some("Bedroom Wardrobe"));

        // Redo restores the imported model cleanly!
        session.redo().unwrap();
        let redone = session.document().asset_instance(id).unwrap();
        assert_eq!(redone.model_digest(), Some(digest.as_str()));
    }
}
