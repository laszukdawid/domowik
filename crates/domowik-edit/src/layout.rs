//! Realistic layout edit builders shared by editor and CLI: window sills,
//! room floor finishes, and typed asset attachments/roles.
//!
//! Pure, caller-owned operation builders with no I/O or global mutation.

use domowik_document::operation::Operation;
use domowik_format::{
    layout::{
        resolve_asset_dimensions, resolve_asset_pose_with_dims, AssetAttachment, AssetRole,
        WindowSill,
    },
    Document, OpeningKind, Point, Side,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

/// Sets or clears (`None`) a parametric physical window sill on a window opening.
/// Refuses unknown targets, doors, or out-of-bounds sill dimensions.
pub fn set_window_sill(
    doc: &Document,
    opening_id: Uuid,
    sill: Option<WindowSill>,
) -> Result<Vec<Operation>, String> {
    let opening = doc
        .openings
        .iter()
        .find(|o| o.id == opening_id)
        .ok_or("unknown opening")?;
    if opening.kind != OpeningKind::Window {
        return Err("window sill is only valid on window openings".into());
    }
    if let Some(ref s) = sill {
        if !s.is_valid() {
            return Err("invalid window sill dimensions".into());
        }
    }
    if opening.window_sill == sill {
        return Ok(vec![]);
    }
    let val = match sill {
        Some(s) => serde_json::to_value(s).map_err(|e| e.to_string())?,
        None => Value::Null,
    };
    Ok(vec![Operation::set_fields(
        opening_id,
        Map::from_iter([("windowSill".into(), val)]),
    )])
}

/// Sets or clears (`None`) a room record's `floorStyleRef` (built-in preset ID,
/// `#RRGGBB` hex colour, or non-empty opaque style token).
pub fn set_room_floor_finish(
    doc: &Document,
    room_id: Uuid,
    floor_style_ref: Option<String>,
) -> Result<Vec<Operation>, String> {
    let record = doc.room_record(room_id).ok_or("unknown room")?;
    if let Some(ref token) = floor_style_ref {
        if token.is_empty() {
            return Err("floor style reference must be non-empty (use null to clear)".into());
        }
        if token.len() > domowik_format::DISPLAY_STRING_CAP_BYTES {
            return Err("floor style reference exceeds display string cap".into());
        }
    }
    if record.floor_style_ref == floor_style_ref {
        return Ok(vec![]);
    }
    let val = match floor_style_ref {
        Some(s) => Value::String(s),
        None => Value::Null,
    };
    Ok(vec![Operation::set_fields(
        room_id,
        Map::from_iter([("floorStyleRef".into(), val)]),
    )])
}

/// Sets or clears (`None`) an asset instance's authoritative [`AssetAttachment`].
///
/// Validates host wall existence, same-level constraint, and numeric bounds.
/// When attaching to a wall, also synchronizes the fallback `transform` cache
/// (`translationMm`, `rotationDeg`) so non-attachment consumers stay coherent.
pub fn set_asset_attachment(
    doc: &Document,
    asset_id: Uuid,
    attachment: Option<AssetAttachment>,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    if asset.supported_by_host().is_some()
        && matches!(
            attachment,
            Some(AssetAttachment::Wall { .. } | AssetAttachment::Ceiling { .. })
        )
    {
        return Err(
            "cannot attach a supported asset to a wall or ceiling; detach its support first".into(),
        );
    }
    if let Some(ref att) = attachment {
        match att {
            AssetAttachment::Floor => {}
            AssetAttachment::FloorSurface { thickness_mm } => {
                if !thickness_mm.is_finite()
                    || *thickness_mm <= 0.0
                    || *thickness_mm > domowik_format::DIMENSION_CAP_MM
                {
                    return Err(
                        "floorSurface thicknessMm must be positive and within bounds".into(),
                    );
                }
            }
            AssetAttachment::Wall {
                host_wall_id,
                u,
                elevation_mm,
                inset_mm,
                ..
            } => {
                let wall = doc
                    .wall(*host_wall_id)
                    .ok_or("wall attachment references unknown hostWallId")?;
                if wall.level_id != asset.level_id {
                    return Err("wall attachment hostWallId must be on the asset's level".into());
                }
                if !u.is_finite() || !(0.0..=1.0).contains(u) {
                    return Err("wall attachment u must be finite and in [0, 1]".into());
                }
                if !elevation_mm.is_finite() || elevation_mm.abs() > domowik_format::COORD_BOUND_MM
                {
                    return Err("wall attachment elevationMm out of bounds".into());
                }
                if !inset_mm.is_finite() || inset_mm.abs() > domowik_format::DIMENSION_CAP_MM {
                    return Err("wall attachment insetMm out of bounds".into());
                }
            }
            AssetAttachment::Ceiling {
                drop_mm,
                ceiling_height_mm,
            } => {
                if !drop_mm.is_finite()
                    || *drop_mm < 0.0
                    || *drop_mm > domowik_format::DIMENSION_CAP_MM
                {
                    return Err(
                        "ceiling attachment dropMm must be non-negative and within bounds".into(),
                    );
                }
                if let Some(h) = ceiling_height_mm {
                    if !h.is_finite() || *h <= 0.0 || *h > domowik_format::DIMENSION_CAP_MM {
                        return Err(
                            "ceiling attachment ceilingHeightMm must be positive and within bounds"
                                .into(),
                        );
                    }
                }
            }
        }
    }
    if asset.attachment == attachment {
        return Ok(vec![]);
    }
    let mut fields = Map::new();
    let val = match &attachment {
        Some(a) => serde_json::to_value(a).map_err(|e| e.to_string())?,
        None => Value::Null,
    };
    fields.insert("attachment".into(), val);

    // Keep fallback transform coherent when attaching to a wall OR detaching
    // from a wall/ceiling mount so detaching never snaps back to an obsolete pose.
    // Match `domowik-scene`'s 1000 mm default footprint/height when an older asset
    // carries no explicit stored dimensions.
    let asset_dims = |a: &domowik_format::AssetInstance| {
        resolve_asset_dimensions(a, None, [1000.0, 1000.0], Some(1000.0))
    };
    if matches!(attachment, Some(AssetAttachment::Wall { .. })) {
        let mut preview = asset.clone();
        preview.attachment = attachment;
        let pose = resolve_asset_pose_with_dims(doc, &preview, asset_dims(&preview));
        let mut t = asset.transform.clone();
        t.translation_mm = pose.translation_mm;
        t.rotation_deg = pose.rotation_deg;
        fields.insert(
            "transform".into(),
            serde_json::to_value(&t).map_err(|e| e.to_string())?,
        );
    } else if matches!(
        asset.attachment,
        Some(AssetAttachment::Wall { .. } | AssetAttachment::Ceiling { .. })
    ) {
        let pose = resolve_asset_pose_with_dims(doc, asset, asset_dims(asset));
        let mut t = asset.transform.clone();
        t.translation_mm = pose.translation_mm;
        t.rotation_deg = pose.rotation_deg;
        fields.insert(
            "transform".into(),
            serde_json::to_value(&t).map_err(|e| e.to_string())?,
        );
        if matches!(attachment, None | Some(AssetAttachment::Floor)) {
            fields.insert("editorElevationMm".into(), json!(pose.elevation_mm));
        }
    }

    let mut ops = vec![Operation::set_fields(asset_id, fields)];
    crate::support::append_support_propagation(doc, &mut ops, &[asset_id], None)?;
    Ok(ops)
}

/// Sets or clears (`None`) an asset instance's semantic [`AssetRole`].
pub fn set_asset_role(
    doc: &Document,
    asset_id: Uuid,
    role: Option<AssetRole>,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    if asset.role == role {
        return Ok(vec![]);
    }
    let val = match role {
        Some(r) => json!(r),
        None => Value::Null,
    };
    Ok(vec![Operation::set_fields(
        asset_id,
        Map::from_iter([("role".into(), val)]),
    )])
}

/// Projects a plan point onto the nearest wall face on `level_id` within
/// `max_distance_mm` of the wall's finished face, producing a wall attachment.
///
/// Deterministic tie-breaking by ascending wall UUID. Useful for interactive
/// wall-mounted item placement (switches, outlets, sconces, radiators) and
/// room-fragment snapping.
pub fn snap_point_to_wall_attachment(
    doc: &Document,
    level_id: Uuid,
    point: Point,
    max_distance_mm: f64,
    elevation_mm: f64,
    inset_mm: f64,
) -> Option<AssetAttachment> {
    if !point.is_within_bounds() || !max_distance_mm.is_finite() || max_distance_mm <= 0.0 {
        return None;
    }
    let mut best: Option<(f64, Uuid, Side, f64)> = None;
    for wall in doc.walls_on_level(level_id) {
        if !wall.height_mm.is_finite() || elevation_mm >= wall.height_mm {
            continue;
        }
        let a = wall.start();
        let b = wall.end();
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len = dx.hypot(dy);
        if len <= 1e-6 || !len.is_finite() {
            continue;
        }
        let tx = dx / len;
        let ty = dy / len;
        let rel_x = point.x - a.x;
        let rel_y = point.y - a.y;
        let along = rel_x * tx + rel_y * ty;
        if along < 0.0 || along > len {
            continue;
        }
        // Signed perpendicular distance toward Left (+n̂ = (-ty, tx)).
        let signed_perp = rel_x * (-ty) + rel_y * tx;
        let side = if signed_perp >= 0.0 {
            Side::Left
        } else {
            Side::Right
        };
        let dist = (signed_perp.abs() - wall.thickness_mm / 2.0).abs();
        if dist > max_distance_mm {
            continue;
        }
        let u = (along / len).clamp(0.0, 1.0);
        let better = match best {
            None => true,
            Some((best_d, best_id, _, _)) => {
                dist < best_d - 1e-6 || ((dist - best_d).abs() <= 1e-6 && wall.id < best_id)
            }
        };
        if better {
            best = Some((dist, wall.id, side, u));
        }
    }
    best.map(|(_, host_wall_id, side, u)| AssetAttachment::Wall {
        host_wall_id,
        side,
        u,
        elevation_mm,
        inset_mm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{remove_wall_operations, reverse_wall_operations, split_operations};
    use domowik_document::session::Session;
    use domowik_format::layout::resolve_asset_pose;
    use domowik_format::{AssetInstance, InstanceTransform, Opening, Wall};

    fn sample_digest() -> String {
        format!("sha256:{}", "b".repeat(64))
    }

    fn doc_with_wall_and_switch() -> (Session, Uuid, Uuid) {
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
        let mut win = Opening::window(wall_id, 0.7, 1000.0, 1200.0, 900.0, 200.0);
        win.window_sill = Some(WindowSill {
            left_projection_mm: 120.0,
            right_projection_mm: 20.0,
            overhang_mm: 30.0,
            thickness_mm: 30.0,
            color: None,
        });
        let switch_id = Uuid::now_v7();
        let mut switch = AssetInstance {
            id: switch_id,
            level_id,
            source: domowik_format::AssetSource::from_legacy_digest(sample_digest()),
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
        };
        switch
            .unknown
            .insert("editorFootprintMm".into(), serde_json::json!([80.0, 20.0]));
        doc.walls.push(wall);
        doc.openings.push(win);
        doc.asset_instances.push(switch);
        let session = Session::open_snapshot(
            Uuid::now_v7(),
            doc,
            &std::collections::BTreeMap::new(),
            &[],
            vec![],
        )
        .unwrap();
        (session, wall_id, switch_id)
    }

    #[test]
    fn wall_reversal_preserves_attached_asset_world_pose_and_flips_sill() {
        let (mut session, wall_id, switch_id) = doc_with_wall_and_switch();
        let before_pose = resolve_asset_pose(
            session.document(),
            session.document().asset_instance(switch_id).unwrap(),
            20.0,
            80.0,
        );
        let edit = reverse_wall_operations(session.document(), wall_id);
        session.commit(edit.operations).unwrap();

        let after_asset = session.document().asset_instance(switch_id).unwrap();
        let after_pose = resolve_asset_pose(session.document(), after_asset, 20.0, 80.0);
        assert!((before_pose.translation_mm[0] - after_pose.translation_mm[0]).abs() < 1e-6);
        assert!((before_pose.translation_mm[1] - after_pose.translation_mm[1]).abs() < 1e-6);
        assert!((before_pose.rotation_deg - after_pose.rotation_deg).abs() < 1e-6);
        assert_eq!(before_pose.elevation_mm, after_pose.elevation_mm);

        let sill = session.document().openings[0].window_sill.as_ref().unwrap();
        assert_eq!(sill.left_projection_mm, 20.0);
        assert_eq!(sill.right_projection_mm, 120.0);
    }

    #[test]
    fn wall_split_remaps_attached_asset_to_child_segment_preserving_pose() {
        let (mut session, wall_id, switch_id) = doc_with_wall_and_switch();
        let before_pose = resolve_asset_pose(
            session.document(),
            session.document().asset_instance(switch_id).unwrap(),
            20.0,
            80.0,
        );
        // Split at x=2000 (switch at x=1000 stays on first child, window at x=2800 moves to second).
        let ops =
            split_operations(session.document(), wall_id, &[Point::new(2000.0, 0.0)]).unwrap();
        session.commit(ops).unwrap();

        let after_asset = session.document().asset_instance(switch_id).unwrap();
        let after_pose = resolve_asset_pose(session.document(), after_asset, 20.0, 80.0);
        assert!((before_pose.translation_mm[0] - after_pose.translation_mm[0]).abs() < 1e-6);
        assert!((before_pose.translation_mm[1] - after_pose.translation_mm[1]).abs() < 1e-6);
        assert!(session.document().validate().is_empty());
    }

    #[test]
    fn wall_delete_cascades_attached_asset_and_undo_restores_both() {
        let (mut session, wall_id, switch_id) = doc_with_wall_and_switch();
        let edit = remove_wall_operations(session.document(), wall_id);
        session.commit(edit.operations).unwrap();
        assert!(session.document().wall(wall_id).is_none());
        assert!(session.document().asset_instance(switch_id).is_none());
        assert!(session.document().validate().is_empty());

        session.undo().unwrap();
        assert!(session.document().wall(wall_id).is_some());
        assert!(session.document().asset_instance(switch_id).is_some());
        assert!(session.document().validate().is_empty());
    }

    #[test]
    fn snap_point_picks_nearest_wall_face_and_side() {
        let (session, wall_id, _) = doc_with_wall_and_switch();
        let level_id = session.document().levels[0].id;
        let att = snap_point_to_wall_attachment(
            session.document(),
            level_id,
            Point::new(1500.0, 150.0),
            200.0,
            300.0,
            0.0,
        )
        .expect("should snap");
        assert_eq!(
            att,
            AssetAttachment::Wall {
                host_wall_id: wall_id,
                side: Side::Left,
                u: 0.375,
                elevation_mm: 300.0,
                inset_mm: 0.0,
            }
        );
    }
}
