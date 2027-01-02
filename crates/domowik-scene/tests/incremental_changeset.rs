//! Full-versus-incremental equivalence and conservative diff-classification
//! tests for `SceneChangeSet`, stable scene origins, and in-place pose updates.

#[path = "../benches/fixtures/dense_kitchen.rs"]
mod dense_kitchen;

use domowik_format::{
    AssetAttachment, AssetInstance, AssetRole, AssetSource, Document, InstanceTransform, Level,
    Opening, Point, RoomRecord, Side, Wall,
};
use domowik_scene::{
    apply_incremental_poses, build_indexed, build_with_floors_options_overrides_and_origin,
    build_with_origin, classify_document_diff, classify_document_diff_with_origin,
    origin_within_envelope, BuildOptions, IncrementalFallback, ORIGIN_REBASE_THRESHOLD_MM,
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn test_digest(byte: char) -> String {
    format!("sha256:{}", byte.to_string().repeat(64))
}

fn simple_room_doc() -> (Document, Uuid, Uuid, Uuid, Uuid) {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let w0 = Wall::new(
        level_id,
        Point::new(0., 0.),
        Point::new(6000., 0.),
        200.,
        2600.,
    );
    let w1 = Wall::new(
        level_id,
        Point::new(6000., 0.),
        Point::new(6000., 5000.),
        200.,
        2600.,
    );
    let w2 = Wall::new(
        level_id,
        Point::new(6000., 5000.),
        Point::new(0., 5000.),
        200.,
        2600.,
    );
    let w3 = Wall::new(
        level_id,
        Point::new(0., 5000.),
        Point::new(0., 0.),
        200.,
        2600.,
    );
    let wall_id = w0.id;
    let door = Opening::door(wall_id, 0.5, 900., 2100., 200.);
    let opening_id = door.id;
    doc.walls.extend([w0, w1, w2, w3]);
    doc.openings.push(door);

    let asset = AssetInstance {
        id: Uuid::now_v7(),
        level_id,
        source: AssetSource::from_legacy_digest(test_digest('a')),
        transform: InstanceTransform {
            translation_mm: [2000., 2000.],
            scale_uniform: 1.0,
            rotation_deg: 0.0,
            unknown: Default::default(),
        },
        display_name: Some("Dining Chair".into()),
        attachment: None,
        role: Some(AssetRole::Furniture),
        unknown: serde_json::Map::from_iter([
            ("editorFootprintMm".into(), serde_json::json!([600., 600.])),
            ("editorHeightMm".into(), serde_json::json!(850.)),
        ]),
    };
    let asset_id = asset.id;
    doc.asset_instances.push(asset);

    let room = RoomRecord::new(Uuid::now_v7(), level_id, Point::new(3000., 2500.));
    doc.room_records.push(room);

    (doc, level_id, wall_id, opening_id, asset_id)
}

#[test]
fn classify_document_diff_accepts_pose_only_edits_and_rejects_structural_changes() {
    let (prev, level_id, wall_id, opening_id, asset_id) = simple_room_doc();

    // 1. Identical documents produce an empty no-op change set.
    let same = classify_document_diff(&prev, &prev);
    assert!(same.is_empty());
    assert!(!same.full_rebuild_required);

    // 2. Single-asset XY translation is incremental.
    let mut moved = prev.clone();
    moved.asset_instances[0].transform.translation_mm = [3250., 2750.];
    let cs = classify_document_diff(&prev, &moved);
    assert!(!cs.full_rebuild_required);
    assert!(cs.can_apply_incremental_poses());
    assert_eq!(cs.changed_poses, vec![asset_id]);
    assert!(cs.changed_geometry.is_empty());
    assert!(cs.changed_materials.is_empty());
    assert!(cs.removed_entities.is_empty());
    assert_eq!(cs.dirty_levels, vec![level_id]);

    // 3. Rotation + X/Y tilt + shadow-preserving elevation nudge is incremental.
    let mut rotated = prev.clone();
    rotated.asset_instances[0].transform.rotation_deg = 135.0;
    rotated.asset_instances[0]
        .unknown
        .insert("editorRotationXDeg".into(), serde_json::json!(12.5));
    rotated.asset_instances[0]
        .unknown
        .insert("editorRotationYDeg".into(), serde_json::json!(-7.5));
    rotated.asset_instances[0]
        .unknown
        .insert("editorElevationMm".into(), serde_json::json!(10.0));
    let cs = classify_document_diff(&prev, &rotated);
    assert!(!cs.full_rebuild_required);
    assert!(cs.can_apply_incremental_poses());
    assert_eq!(cs.changed_poses, vec![asset_id]);

    // 4. Elevation change that flips contact-shadow eligibility (0 -> 1500 mm)
    //    conservatively requires a full rebuild because the shadow node disappears.
    let mut lifted = prev.clone();
    lifted.asset_instances[0]
        .unknown
        .insert("editorElevationMm".into(), serde_json::json!(1500.0));
    let cs = classify_document_diff(&prev, &lifted);
    assert!(cs.full_rebuild_required);

    // 5. Wall move conservatively sets full_rebuild_required.
    let mut wall_moved = prev.clone();
    wall_moved.walls[0].end_mm = [6500., 0.];
    let cs = classify_document_diff(&prev, &wall_moved);
    assert!(cs.full_rebuild_required);
    assert_eq!(cs.changed_geometry, vec![wall_id]);

    // 6. Opening edit conservatively sets full_rebuild_required.
    let mut opening_edited = prev.clone();
    opening_edited.openings[0].width_mm = 1000.;
    let cs = classify_document_diff(&prev, &opening_edited);
    assert!(cs.full_rebuild_required);
    assert_eq!(cs.changed_geometry, vec![opening_id]);

    // 7. Room record edit conservatively sets full_rebuild_required.
    let mut room_edited = prev.clone();
    room_edited.room_records[0].floor_style_ref = Some("wood-oak".into());
    let cs = classify_document_diff(&prev, &room_edited);
    assert!(cs.full_rebuild_required);

    // 8. Level edit conservatively sets full_rebuild_required.
    let mut level_edited = prev.clone();
    level_edited.levels[0].elevation_mm = 300.0;
    let cs = classify_document_diff(&prev, &level_edited);
    assert!(cs.full_rebuild_required);

    // 9. Asset add conservatively sets full_rebuild_required.
    let mut added = prev.clone();
    let new_asset_id = Uuid::now_v7();
    let mut extra = prev.asset_instances[0].clone();
    extra.id = new_asset_id;
    extra.transform.translation_mm = [4000., 3000.];
    added.asset_instances.push(extra);
    let cs = classify_document_diff(&prev, &added);
    assert!(cs.full_rebuild_required);
    assert_eq!(cs.changed_geometry, vec![new_asset_id]);

    // 10. Asset delete conservatively sets full_rebuild_required.
    let mut deleted = prev.clone();
    deleted.asset_instances.clear();
    let cs = classify_document_diff(&prev, &deleted);
    assert!(cs.full_rebuild_required);
    assert_eq!(cs.removed_entities, vec![asset_id]);

    // 11. Asset resize (scale_uniform, footprint, height) sets full_rebuild_required.
    let mut scaled = prev.clone();
    scaled.asset_instances[0].transform.scale_uniform = 1.25;
    assert!(classify_document_diff(&prev, &scaled).full_rebuild_required);

    let mut resized_fp = prev.clone();
    resized_fp.asset_instances[0]
        .unknown
        .insert("editorFootprintMm".into(), serde_json::json!([800., 600.]));
    assert!(classify_document_diff(&prev, &resized_fp).full_rebuild_required);

    let mut resized_h = prev.clone();
    resized_h.asset_instances[0]
        .unknown
        .insert("editorHeightMm".into(), serde_json::json!(950.));
    assert!(classify_document_diff(&prev, &resized_h).full_rebuild_required);

    // 12. Asset source swap and material color edits set full_rebuild_required.
    let mut swapped_source = prev.clone();
    swapped_source.asset_instances[0].source = AssetSource::from_legacy_digest(test_digest('b'));
    assert!(classify_document_diff(&prev, &swapped_source).full_rebuild_required);

    let mut recolored = prev.clone();
    recolored.asset_instances[0].unknown.insert(
        "materialColors".into(),
        serde_json::json!({"default": "#446688"}),
    );
    let cs = classify_document_diff(&prev, &recolored);
    assert!(cs.full_rebuild_required);
    assert_eq!(cs.changed_materials, vec![asset_id]);

    // 13. Origin drift beyond ORIGIN_REBASE_THRESHOLD_MM sets full_rebuild_required.
    let mut drifted = prev.clone();
    drifted.asset_instances[0].transform.translation_mm =
        [3000. + ORIGIN_REBASE_THRESHOLD_MM + 5000., 2000.];
    let cs = classify_document_diff(&prev, &drifted);
    assert!(
        cs.full_rebuild_required,
        "moving an asset past the 100 m origin envelope must force a full origin rebase"
    );
    assert!(!origin_within_envelope(
        &drifted,
        Some(&[level_id]),
        [3000., 2500.]
    ));

    // 14. Cumulative small drags against a fixed baseline origin eventually trip rebase.
    let baseline_origin = [3000.0, 2500.0];
    let mut step_prev = prev.clone();
    step_prev.asset_instances[0].transform.translation_mm = [98_000.0, 2500.0];
    let mut step_next = step_prev.clone();
    step_next.asset_instances[0].transform.translation_mm = [105_000.0, 2500.0];
    let cs = classify_document_diff_with_origin(
        &step_prev,
        &step_next,
        Some(&[level_id]),
        Some(baseline_origin),
    );
    assert!(
        cs.full_rebuild_required,
        "cumulative drift past 100 m from cached baseline origin must force rebase"
    );
}

#[test]
fn wall_and_ceiling_mounted_asset_pose_edits_classify_conservatively() {
    let (mut prev, level_id, wall_id, _, _) = simple_room_doc();
    let sconce = AssetInstance {
        id: Uuid::now_v7(),
        level_id,
        source: AssetSource::from_legacy_digest(test_digest('c')),
        transform: InstanceTransform::default(),
        display_name: Some("Wall Sconce".into()),
        attachment: Some(AssetAttachment::Wall {
            host_wall_id: wall_id,
            side: Side::Left,
            u: 0.25,
            elevation_mm: 1600.0,
            inset_mm: 0.0,
        }),
        role: Some(AssetRole::LampWall),
        unknown: serde_json::Map::from_iter([
            ("editorFootprintMm".into(), serde_json::json!([200., 120.])),
            ("editorHeightMm".into(), serde_json::json!(280.)),
        ]),
    };
    let sconce_id = sconce.id;
    prev.asset_instances.push(sconce);

    // Sliding along the host wall keeps shadow eligibility identical (both false).
    let mut slid = prev.clone();
    slid.asset_instances[1].attachment = Some(AssetAttachment::Wall {
        host_wall_id: wall_id,
        side: Side::Left,
        u: 0.75,
        elevation_mm: 1650.0,
        inset_mm: 10.0,
    });
    let cs = classify_document_diff(&prev, &slid);
    assert!(!cs.full_rebuild_required);
    assert_eq!(cs.changed_poses, vec![sconce_id]);

    // Switching attachment kind (Wall -> Floor) requires full rebuild.
    let mut detached = prev.clone();
    detached.asset_instances[1].attachment = Some(AssetAttachment::Floor);
    assert!(classify_document_diff(&prev, &detached).full_rebuild_required);
}

#[test]
fn build_with_origin_preserves_stable_origin_and_rejects_non_finite() {
    let (doc, level_id, _, _, _) = simple_room_doc();
    let custom_origin = [1234.5, -678.25];
    let scene = build_with_origin(
        &doc,
        &[level_id],
        &BTreeSet::new(),
        &BTreeMap::new(),
        Some(custom_origin),
    )
    .expect("finite origin override succeeds");
    assert_eq!(scene.origin_mm, custom_origin);

    let err = build_with_origin(
        &doc,
        &[level_id],
        &BTreeSet::new(),
        &BTreeMap::new(),
        Some([f64::NAN, 0.0]),
    );
    assert!(err.is_err());
}

#[test]
fn dense_50_asset_multi_room_incremental_updates_match_full_rebuild_bit_for_bit() {
    let fixture = dense_kitchen::build_fixture();
    assert_eq!(fixture.doc.asset_instances.len(), 50);

    let levels = [fixture.level_id];
    let ghosted = BTreeSet::new();
    let overrides = BTreeMap::new();

    // Build baseline scene + incremental index once.
    let (mut incremental_scene, mut incremental_index) = build_indexed(
        &fixture.doc,
        &levels,
        &ghosted,
        &fixture.model_heights,
        &fixture.floors,
        BuildOptions::default(),
        &overrides,
        None,
    )
    .expect("baseline dense-kitchen indexed build succeeds");
    let stable_origin = incremental_scene.origin_mm;

    let mut prev_doc = fixture.doc.clone();
    let mut next_doc = fixture.doc.clone();

    struct PoseEdit {
        index: usize,
        delta_mm: [f64; 2],
        delta_yaw_deg: f64,
        tilt_xy_deg: Option<[f64; 2]>,
    }

    // Sequence of realistic committed edits across floor-standing, rotated,
    // tilted, and multi-selected assets among all 50 instances.
    let edits: Vec<Vec<PoseEdit>> = vec![
        // Single-asset translation.
        vec![PoseEdit {
            index: 0,
            delta_mm: [320.0, -180.0],
            delta_yaw_deg: 0.0,
            tilt_xy_deg: None,
        }],
        // Single-asset rotation + translation.
        vec![PoseEdit {
            index: 12,
            delta_mm: [-140.0, 260.0],
            delta_yaw_deg: 45.0,
            tilt_xy_deg: None,
        }],
        // Multi-asset batch drag & rotation (5 assets simultaneously, including X/Y tilt).
        vec![
            PoseEdit {
                index: 3,
                delta_mm: [400.0, 120.0],
                delta_yaw_deg: 90.0,
                tilt_xy_deg: None,
            },
            PoseEdit {
                index: 17,
                delta_mm: [-250.0, -300.0],
                delta_yaw_deg: -30.0,
                tilt_xy_deg: Some([8.0, -5.0]),
            },
            PoseEdit {
                index: 24,
                delta_mm: [150.0, 500.0],
                delta_yaw_deg: 180.0,
                tilt_xy_deg: None,
            },
            PoseEdit {
                index: 37,
                delta_mm: [-420.0, 90.0],
                delta_yaw_deg: 270.0,
                tilt_xy_deg: None,
            },
            PoseEdit {
                index: 49,
                delta_mm: [610.0, -240.0],
                delta_yaw_deg: 15.5,
                tilt_xy_deg: Some([-4.0, 6.5]),
            },
        ],
        // Moving one asset far outside the room footprint (still inside ±100 m envelope)
        // so scene center & radius genuinely expand and must stay bit-exact!
        vec![PoseEdit {
            index: 4,
            delta_mm: [12_500.0, -8_400.0],
            delta_yaw_deg: 60.0,
            tilt_xy_deg: None,
        }],
    ];

    for (step, batch) in edits.into_iter().enumerate() {
        for edit in batch {
            let inst = &mut next_doc.asset_instances[edit.index];
            inst.transform.translation_mm[0] += edit.delta_mm[0];
            inst.transform.translation_mm[1] += edit.delta_mm[1];
            inst.transform.rotation_deg += edit.delta_yaw_deg;
            if let Some([rx, ry]) = edit.tilt_xy_deg {
                inst.unknown
                    .insert("editorRotationXDeg".into(), serde_json::json!(rx));
                inst.unknown
                    .insert("editorRotationYDeg".into(), serde_json::json!(ry));
            }
        }

        let change_set = classify_document_diff_with_origin(
            &prev_doc,
            &next_doc,
            Some(&levels),
            Some(stable_origin),
        );
        assert!(
            change_set.can_apply_incremental_poses(),
            "step {step}: expected incremental pose change set, got {change_set:?}"
        );

        let updated = apply_incremental_poses(
            &next_doc,
            &levels,
            &change_set,
            &mut incremental_scene,
            &mut incremental_index,
        )
        .expect("incremental pose apply succeeds");
        assert_eq!(updated, change_set.changed_poses.len());

        let full_scene = build_with_floors_options_overrides_and_origin(
            &next_doc,
            &levels,
            &ghosted,
            &fixture.model_heights,
            &fixture.floors,
            BuildOptions::default(),
            &overrides,
            Some(stable_origin),
        )
        .expect("full rebuild with stable origin succeeds");

        // Exact equivalence across origin, framing bounds, meshes, and every node + shadow!
        assert_eq!(
            incremental_scene.origin_mm, full_scene.origin_mm,
            "step {step}: origin mismatch"
        );
        assert_eq!(
            incremental_scene.center, full_scene.center,
            "step {step}: scene center mismatch"
        );
        assert_eq!(
            incremental_scene.radius, full_scene.radius,
            "step {step}: scene radius mismatch"
        );
        assert_eq!(
            incremental_scene.nodes.len(),
            full_scene.nodes.len(),
            "step {step}: node count mismatch"
        );
        assert_eq!(
            incremental_scene.meshes, full_scene.meshes,
            "step {step}: static meshes diverged"
        );

        for (inc_node, full_node) in incremental_scene.nodes.iter().zip(full_scene.nodes.iter()) {
            assert_eq!(inc_node.id, full_node.id, "step {step}: node id mismatch");
            assert_eq!(
                inc_node.mesh, full_node.mesh,
                "step {step}: node {} mesh mismatch",
                inc_node.id
            );
            assert_eq!(
                inc_node.matrix, full_node.matrix,
                "step {step}: node {} matrix mismatch",
                inc_node.id
            );
            assert_eq!(
                inc_node.normal_matrix, full_node.normal_matrix,
                "step {step}: node {} normal_matrix mismatch",
                inc_node.id
            );
            assert_eq!(
                inc_node.color, full_node.color,
                "step {step}: node {} color mismatch",
                inc_node.id
            );
            assert_eq!(
                inc_node.transparent, full_node.transparent,
                "step {step}: node {} transparent mismatch",
                inc_node.id
            );
        }

        prev_doc = next_doc.clone();
    }

    // Verify transactional safety: if a forced shadow-topology flip is passed,
    // apply_incremental_poses returns Err without mutating the scene.
    let mut bad_doc = next_doc.clone();
    let target_id = bad_doc.asset_instances[0].id;
    bad_doc.asset_instances[0]
        .unknown
        .insert("editorElevationMm".into(), serde_json::json!(1500.0));
    let snapshot_nodes = incremental_scene.nodes.clone();
    let snapshot_center = incremental_scene.center;
    let snapshot_radius = incremental_scene.radius;
    let synthetic_cs = domowik_scene::SceneChangeSet {
        changed_poses: vec![target_id],
        ..Default::default()
    };
    let res = apply_incremental_poses(
        &bad_doc,
        &levels,
        &synthetic_cs,
        &mut incremental_scene,
        &mut incremental_index,
    );
    assert_eq!(res, Err(IncrementalFallback::ShadowTopologyChanged));
    assert_eq!(incremental_scene.center, snapshot_center);
    assert_eq!(incremental_scene.radius, snapshot_radius);
    for (a, b) in incremental_scene.nodes.iter().zip(snapshot_nodes.iter()) {
        assert_eq!(a.matrix, b.matrix);
        assert_eq!(a.normal_matrix, b.normal_matrix);
    }
}

#[test]
fn hidden_level_asset_move_does_not_force_visible_level_origin_rebase() {
    let (mut prev, level_1, _, _, _) = simple_room_doc();
    let mut level_2 = Level::new("Level 2");
    level_2.elevation_mm = 3000.0;
    let level_2_id = level_2.id;
    prev.levels.push(level_2);
    let upstairs = AssetInstance {
        id: Uuid::now_v7(),
        level_id: level_2_id,
        source: AssetSource::from_legacy_digest(test_digest('d')),
        transform: InstanceTransform {
            translation_mm: [1000., 1000.],
            scale_uniform: 1.0,
            rotation_deg: 0.0,
            unknown: Default::default(),
        },
        display_name: Some("Upstairs Desk".into()),
        attachment: None,
        role: Some(AssetRole::Furniture),
        unknown: Default::default(),
    };
    prev.asset_instances.push(upstairs);

    let mut next = prev.clone();
    next.asset_instances[1].transform.translation_mm = [250_000., 1000.];

    // Viewing only level 1: upstairs move is out of scope, so no full rebuild needed.
    let cs_level1 =
        classify_document_diff_with_origin(&prev, &next, Some(&[level_1]), Some([3000., 2500.]));
    assert!(!cs_level1.full_rebuild_required);

    // Viewing both levels: upstairs move exceeds ±100 m envelope -> must rebase.
    let cs_both = classify_document_diff_with_origin(
        &prev,
        &next,
        Some(&[level_1, level_2_id]),
        Some([3000., 2500.]),
    );
    assert!(cs_both.full_rebuild_required);
}
