//! Deterministic invariants for the synthetic dense-kitchen benchmark fixture:
//! geometry/validation counts, DSW1/DSW2 round-trip fidelity, pose-only wire
//! payload reduction, and zero-mesh-upload work counters.

#[path = "../benches/fixtures/dense_kitchen.rs"]
mod dense_kitchen;

use std::collections::BTreeSet;

#[test]
fn dense_kitchen_fixture_matches_documented_scale_and_validates() {
    let fixture = dense_kitchen::build_fixture();
    assert_eq!(fixture.doc.walls.len(), dense_kitchen::EXPECTED_WALLS);
    assert_eq!(fixture.doc.openings.len(), dense_kitchen::EXPECTED_OPENINGS);
    assert_eq!(
        fixture.doc.asset_instances.len(),
        dense_kitchen::EXPECTED_FURNITURE_INSTANCES
    );
    assert_eq!(
        fixture.floors[&fixture.level_id].len(),
        dense_kitchen::EXPECTED_ROOMS
    );
    let errors = fixture.doc.validate();
    assert!(
        errors.is_empty(),
        "dense-kitchen fixture failed validation: {errors:?}"
    );
    assert_eq!(fixture.parametric_meshes_generated, 6);
    assert_eq!(fixture.synthetic_model_decodes, 4);
    assert_eq!(fixture.cache_hits, 40);
}

#[test]
fn dense_kitchen_dsw_round_trip_and_pose_only_invariants() {
    let fixture = dense_kitchen::build_fixture();
    let scene = domowik_scene::build_with_floors(
        &fixture.doc,
        &[fixture.level_id],
        &BTreeSet::new(),
        &fixture.model_heights,
        &fixture.floors,
    )
    .expect("scene build succeeds");
    assert!(
        scene.diagnostics.is_empty(),
        "all fixture assets should resolve without diagnostics: {:?}",
        scene.diagnostics
    );

    let full_counters = dense_kitchen::full_build_work_counters(&fixture, &scene);
    assert_eq!(full_counters.full_scene_builds, 1);
    assert_eq!(full_counters.pose_only_updates, 0);
    assert_eq!(full_counters.model_decodes, 4);
    assert_eq!(full_counters.parametric_meshes_generated, 6);
    assert!(full_counters.mesh_upload_bytes > 0);
    assert!(full_counters.texture_upload_bytes > 0);
    assert!(full_counters.instance_upload_bytes > 0);
    assert_eq!(full_counters.shadow_map_draws, 50);
    assert_eq!(full_counters.pending_asset_queue_depth, 0);

    let dsw1_full =
        dense_kitchen::encode_dsw_full(&scene, &fixture.asset_meshes, false).expect("DSW1 encode");
    let dsw2_full = dense_kitchen::encode_dsw_full(&scene, &fixture.asset_meshes, true)
        .expect("DSW2 textured encode");
    assert_eq!(&dsw1_full[..4], &domowik_scene_wire::MAGIC);
    assert_eq!(&dsw2_full[..4], &domowik_scene_wire::TEXTURED_MAGIC);

    let decoded_dsw1 = domowik_scene_wire::decode(&dsw1_full).expect("DSW1 decode");
    let decoded_dsw2 = domowik_scene_wire::decode(&dsw2_full).expect("DSW2 decode");
    assert_eq!(decoded_dsw1.instances.len(), scene.nodes.len());
    assert_eq!(decoded_dsw2.instances.len(), scene.nodes.len());
    assert!(decoded_dsw1.textures.is_empty());
    assert_eq!(decoded_dsw2.textures.len(), 4);

    let mut posed_nodes = scene.nodes.clone();
    let updated = dense_kitchen::apply_pose_only_update(
        &fixture,
        &mut posed_nodes,
        scene.origin_mm,
        &fixture.dragged_asset_ids[..1],
        [150.0, -75.0],
    );
    assert_eq!(updated, 1);

    let dsw1_pose =
        dense_kitchen::encode_dsw_pose_only(&scene, &posed_nodes, 7).expect("DSW1 pose encode");
    let decoded_pose = domowik_scene_wire::decode(&dsw1_pose).expect("DSW1 pose decode");
    assert_eq!(decoded_pose.header.extra["instanceOnly"], true);
    assert_eq!(decoded_pose.header.extra["poseVersion"], 7);
    assert!(decoded_pose.meshes.iter().all(|(_, v)| v.is_empty()));
    assert_eq!(decoded_pose.instances.len(), scene.nodes.len());

    // Pose-only wire frames must be dramatically smaller than full frames.
    assert!(
        dsw1_pose.len() * 10 < dsw1_full.len(),
        "expected pose-only DSW1 ({} B) to be <10% of full DSW1 ({} B)",
        dsw1_pose.len(),
        dsw1_full.len()
    );
    assert!(dsw1_full.len() < dsw2_full.len());

    let pose_counters = dense_kitchen::pose_only_work_counters(&posed_nodes);
    assert_eq!(pose_counters.full_scene_builds, 0);
    assert_eq!(pose_counters.pose_only_updates, 1);
    assert_eq!(pose_counters.model_decodes, 0);
    assert_eq!(pose_counters.parametric_meshes_generated, 0);
    assert_eq!(pose_counters.mesh_upload_bytes, 0);
    assert_eq!(pose_counters.texture_upload_bytes, 0);
    assert_eq!(pose_counters.pending_asset_queue_depth, 0);
}
