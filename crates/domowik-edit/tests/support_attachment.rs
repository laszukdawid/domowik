//! Integration tests for horizontal object-to-object support attachment,
//! multi-level deterministic transform propagation, height/footprint resizing,
//! overhang advisories, safe host deletion, and transactional undo/redo.

use domowik_document::session::Session;
use domowik_edit::furniture::{
    place_parametric, resize_parametric_edge, update_parametric, ResizeEdge,
};
use domowik_edit::layout::set_asset_attachment;
use domowik_edit::support::{
    attach_supported_asset, attach_supported_asset_with_options, delete_asset_operations,
    detach_supported_asset, resize_asset_operations, set_asset_pose_operations,
    validate_support_after_resize, AttachSupportOptions,
};
use domowik_edit::{remove_wall_operations, set_wall_operations, translate_selection_operations};
use domowik_format::{
    AssetAttachment, AssetInstance, AssetRole, Document, InstanceTransform, Level, ParametricAsset,
    Point, Side, SupportSurface, Wall,
};
use serde_json::json;
use uuid::Uuid;

fn sample_digest() -> String {
    format!("sha256:{}", "d".repeat(64))
}

fn make_asset(
    level_id: Uuid,
    name: &str,
    pos: [f64; 2],
    rot: f64,
    fp: [f64; 2],
    height: f64,
) -> AssetInstance {
    let mut unknown = serde_json::Map::new();
    unknown.insert("editorFootprintMm".into(), json!(fp));
    unknown.insert("editorHeightMm".into(), json!(height));
    AssetInstance::from_model_digest(
        Uuid::now_v7(),
        level_id,
        sample_digest(),
        InstanceTransform {
            translation_mm: pos,
            scale_uniform: 1.0,
            rotation_deg: rot,
            unknown: Default::default(),
        },
        Some(name.into()),
        None,
        Some(AssetRole::Furniture),
        unknown,
    )
}

fn open_session(doc: Document) -> Session {
    Session::open_snapshot(Uuid::now_v7(), doc, &Default::default(), &[], vec![])
        .expect("session opens")
}

/// Compares two documents semantically (per FORMAT-SPEC §2.2 C1, collection
/// order is non-semantic: undoing a delete recreates an entity at the end of
/// its collection with identical fields).
fn assert_doc_semantically_eq(actual: &Document, expected: &Document) {
    let mut a = actual.clone();
    let mut b = expected.clone();
    a.asset_instances.sort_by_key(|x| x.id);
    b.asset_instances.sort_by_key(|x| x.id);
    a.walls.sort_by_key(|x| x.id);
    b.walls.sort_by_key(|x| x.id);
    assert_eq!(a, b);
}

/// Builds a 2-level chain: `base_cabinet -> countertop -> coffee_maker`.
/// - `base_cabinet`: center `[1000, 500]`, rot `0°`, `1200 × 600 × 850`, elev `0` (top `850`).
/// - `countertop`:   center `[1000, 500]`, rot `0°`, `1200 × 600 × 40`,  elev `850` (top `890`).
/// - `coffee_maker`: center `[1300, 550]`, rot `15°`, `250 × 300 × 320`, elev `895` (`clearance = 5`).
fn kitchen_chain_session() -> (Session, Uuid, Uuid, Uuid) {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let cabinet = make_asset(
        level_id,
        "Base Cabinet",
        [1000.0, 500.0],
        0.0,
        [1200.0, 600.0],
        850.0,
    );
    let countertop = make_asset(
        level_id,
        "Countertop",
        [1000.0, 500.0],
        0.0,
        [1200.0, 600.0],
        40.0,
    );
    let coffee = make_asset(
        level_id,
        "Coffee Maker",
        [1300.0, 550.0],
        15.0,
        [250.0, 300.0],
        320.0,
    );
    let (cab_id, top_id, cof_id) = (cabinet.id, countertop.id, coffee.id);
    doc.asset_instances.extend([cabinet, countertop, coffee]);

    let mut session = open_session(doc);
    let ops1 = attach_supported_asset(session.document(), top_id, cab_id, SupportSurface::Top, 0.0)
        .expect("attach countertop");
    session.commit(ops1).expect("commit countertop attach");

    let ops2 = attach_supported_asset(session.document(), cof_id, top_id, SupportSurface::Top, 5.0)
        .expect("attach coffee maker");
    session.commit(ops2).expect("commit coffee attach");

    assert_eq!(session.document().validate(), vec![]);
    (session, cab_id, top_id, cof_id)
}

#[test]
fn two_level_chain_moves_and_rotates_transitively_with_single_atomic_undo() {
    let (mut session, cab_id, top_id, cof_id) = kitchen_chain_session();

    // Verify initial snapped elevations and local offsets.
    let top_before = session.document().asset_instance(top_id).unwrap().clone();
    let cof_before = session.document().asset_instance(cof_id).unwrap().clone();
    assert_eq!(top_before.editor_elevation_mm(), Some(850.0));
    assert_eq!(cof_before.editor_elevation_mm(), Some(895.0));
    assert_eq!(
        cof_before
            .support_attachment()
            .unwrap()
            .unwrap()
            .local_position_mm,
        [300.0, 50.0]
    );
    let doc_before = session.document().clone();

    // Move base cabinet to [2000, 1500] and rotate to 90° CCW in ONE transaction.
    // At 90° CCW, host-local [300, 50] maps to world [-50, 300] from host center:
    // coffee_maker -> [1950, 1800], rot = 90 + 15 = 105°.
    let move_ops = set_asset_pose_operations(
        session.document(),
        cab_id,
        Some([2000.0, 1500.0]),
        Some(90.0),
        Some(100.0),
    )
    .expect("move & rotate host");
    session.commit(move_ops).expect("commit move");

    let cab_after = session.document().asset_instance(cab_id).unwrap();
    let top_after = session.document().asset_instance(top_id).unwrap();
    let cof_after = session.document().asset_instance(cof_id).unwrap();

    assert_eq!(cab_after.transform.translation_mm, [2000.0, 1500.0]);
    assert_eq!(cab_after.transform.rotation_deg, 90.0);
    assert_eq!(cab_after.editor_elevation_mm(), Some(100.0));

    assert_eq!(top_after.transform.translation_mm, [2000.0, 1500.0]);
    assert_eq!(top_after.transform.rotation_deg, 90.0);
    assert_eq!(top_after.editor_elevation_mm(), Some(950.0));

    assert_eq!(cof_after.transform.translation_mm, [1950.0, 1800.0]);
    assert_eq!(cof_after.transform.rotation_deg, 105.0);
    assert_eq!(cof_after.editor_elevation_mm(), Some(995.0));
    assert_eq!(session.document().validate(), vec![]);

    let doc_after = session.document().clone();

    // Single undo restores host + countertop + coffee maker atomically!
    session.undo().expect("undo").expect("batch undone");
    assert_eq!(session.document(), &doc_before);
    assert_eq!(session.document().validate(), vec![]);

    // Single redo re-applies all three!
    session.redo().expect("redo").expect("batch redone");
    assert_eq!(session.document(), &doc_after);
    assert_eq!(session.document().validate(), vec![]);
}

#[test]
fn host_height_resize_propagates_elevation_and_footprint_shrink_flags_overhang() {
    let (mut session, cab_id, top_id, cof_id) = kitchen_chain_session();
    let before = session.document().clone();

    // Initially coffee maker at local [300, 50] with size 250×300 fits inside 1200×600 countertop:
    // X span [175, 425] <= 600, Y span [-100, 200] <= 300.
    // Wait: coffee maker is rotated 15°! Let's check corners:
    // max |x| <= 300 + 125*cos15 + 150*sin15 ≈ 300 + 120.7 + 38.8 = 459.5 <= 600.
    // max |y| <= 50 + 125*sin15 + 150*cos15 ≈ 50 + 32.4 + 144.9 = 227.2 <= 300.
    assert!(validate_support_after_resize(session.document(), top_id).is_empty());
    assert!(validate_support_after_resize(session.document(), cab_id).is_empty());

    // Resize base cabinet height from 850 -> 920 mm:
    // countertop rises to 920, coffee maker rises to 965 in ONE atomic transaction.
    let resize_h = resize_asset_operations(session.document(), cab_id, None, Some(920.0))
        .expect("resize cabinet height");
    session.commit(resize_h).expect("commit height resize");

    assert_eq!(
        session
            .document()
            .asset_instance(top_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(920.0)
    );
    assert_eq!(
        session
            .document()
            .asset_instance(cof_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(965.0)
    );
    assert_eq!(session.document().validate(), vec![]);

    // Single undo restores both elevations.
    session.undo().unwrap().unwrap();
    assert_eq!(session.document(), &before);

    // Shrink countertop footprint from 1200×600 to 500×600 (half-width = 250).
    // Coffee maker center is at local X=300 (> 250) -> center outside host AND overhang > 200 mm!
    let shrink_ops =
        resize_asset_operations(session.document(), top_id, Some([500.0, 600.0]), Some(60.0))
            .expect("shrink countertop");
    session.commit(shrink_ops).expect("commit shrink");

    // Document remains valid and editable!
    assert_eq!(session.document().validate(), vec![]);
    // Height change 40 -> 60 still raised coffee maker from 895 -> 915.
    assert_eq!(
        session
            .document()
            .asset_instance(cof_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(915.0)
    );

    let advisories = validate_support_after_resize(session.document(), top_id);
    assert_eq!(advisories.len(), 1);
    let adv = &advisories[0];
    assert_eq!(adv.host_asset_id, top_id);
    assert_eq!(adv.child_asset_id, cof_id);
    assert!(adv.center_outside_host);
    assert!(adv.overhang_x_mm > 200.0);
    assert_eq!(adv.overhang_y_mm, 0.0);
    assert!((adv.max_overhang_mm - adv.overhang_x_mm).abs() < 1e-9);
    assert!(!adv.approximate_footprint);
}

#[test]
fn safe_host_deletion_detaches_children_preserving_world_pose_and_undo_reattaches() {
    let (mut session, cab_id, top_id, cof_id) = kitchen_chain_session();
    let doc_before_delete = session.document().clone();
    let cof_before = doc_before_delete.asset_instance(cof_id).unwrap().clone();

    // Delete middle host `countertop`: coffee maker must survive at exact world pose with supportedBy cleared.
    let del_ops = delete_asset_operations(session.document(), top_id).expect("delete countertop");
    session.commit(del_ops).expect("commit delete");

    assert!(session.document().asset_instance(top_id).is_none());
    assert!(session.document().asset_instance(cab_id).is_some());
    let cof_after = session
        .document()
        .asset_instance(cof_id)
        .expect("coffee maker must NOT be deleted");
    assert_eq!(cof_after.support_attachment().unwrap(), None);
    assert_eq!(cof_after.transform, cof_before.transform);
    assert_eq!(
        cof_after.editor_elevation_mm(),
        cof_before.editor_elevation_mm()
    );
    assert_eq!(session.document().validate(), vec![]);

    // Undo restores countertop AND re-attaches coffee maker cleanly!
    session.undo().expect("undo").expect("undone");
    assert_doc_semantically_eq(session.document(), &doc_before_delete);
    assert_eq!(session.document().validate(), vec![]);

    // Also test deleting root host `base_cabinet`: countertop detaches at elev 850,
    // coffee maker stays supported by countertop at elev 895!
    let del_root = delete_asset_operations(session.document(), cab_id).expect("delete cabinet");
    session.commit(del_root).expect("commit delete cabinet");
    assert!(session.document().asset_instance(cab_id).is_none());
    let top_detached = session.document().asset_instance(top_id).unwrap();
    assert_eq!(top_detached.support_attachment().unwrap(), None);
    assert_eq!(top_detached.editor_elevation_mm(), Some(850.0));
    let cof_still_on_top = session.document().asset_instance(cof_id).unwrap();
    assert_eq!(cof_still_on_top.supported_by_host(), Some(top_id));
    assert_eq!(cof_still_on_top.editor_elevation_mm(), Some(895.0));
    assert_eq!(session.document().validate(), vec![]);

    session.undo().expect("undo root delete").expect("undone");
    assert_doc_semantically_eq(session.document(), &doc_before_delete);
    assert_eq!(session.document().validate(), vec![]);
}

#[test]
fn group_translation_and_independent_child_sliding_keep_support_coherent() {
    let (mut session, cab_id, top_id, cof_id) = kitchen_chain_session();

    // 1. Group translate ONLY `base_cabinet` -> countertop & coffee maker follow.
    let ops =
        translate_selection_operations(session.document(), &[cab_id], Point::new(400.0, 200.0))
            .expect("translate cabinet");
    session.commit(ops).expect("commit translate cabinet");
    assert_eq!(
        session
            .document()
            .asset_instance(top_id)
            .unwrap()
            .transform
            .translation_mm,
        [1400.0, 700.0]
    );
    assert_eq!(
        session
            .document()
            .asset_instance(cof_id)
            .unwrap()
            .transform
            .translation_mm,
        [1700.0, 750.0]
    );

    // 2. Group translate BOTH `[cab_id, top_id]` -> no double move on countertop, coffee follows.
    let ops_both = translate_selection_operations(
        session.document(),
        &[cab_id, top_id],
        Point::new(-200.0, 100.0),
    )
    .expect("translate both");
    session.commit(ops_both).expect("commit both");
    assert_eq!(
        session
            .document()
            .asset_instance(top_id)
            .unwrap()
            .transform
            .translation_mm,
        [1200.0, 800.0]
    );
    assert_eq!(
        session
            .document()
            .asset_instance(cof_id)
            .unwrap()
            .transform
            .translation_mm,
        [1500.0, 850.0]
    );

    // 3. Slide ONLY `coffee_maker` on stationary countertop -> updates localPositionMm so
    //    subsequent host move preserves the coffee maker's new offset (no snap-back!).
    let before_slide = session.document().clone();
    let slide_ops =
        translate_selection_operations(session.document(), &[cof_id], Point::new(-100.0, 0.0))
            .expect("slide coffee maker");
    session.commit(slide_ops).expect("commit slide");
    let cof_slid = session.document().asset_instance(cof_id).unwrap();
    assert_eq!(cof_slid.transform.translation_mm, [1400.0, 850.0]);
    assert_eq!(
        cof_slid
            .support_attachment()
            .unwrap()
            .unwrap()
            .local_position_mm,
        [200.0, 50.0]
    );

    // Undo restores both transform and localPositionMm cleanly; redo re-applies.
    session.undo().unwrap().unwrap();
    assert_eq!(session.document(), &before_slide);
    session.redo().unwrap().unwrap();

    // Move host again -> coffee maker stays at local [200, 50]!
    let ops_again =
        translate_selection_operations(session.document(), &[cab_id], Point::new(100.0, 0.0))
            .expect("move host again");
    session.commit(ops_again).expect("commit move host again");
    assert_eq!(
        session
            .document()
            .asset_instance(cof_id)
            .unwrap()
            .transform
            .translation_mm,
        [1500.0, 850.0]
    );
    assert_eq!(session.document().validate(), vec![]);
}

#[test]
fn wall_attached_host_propagates_on_wall_move_and_detaches_children_on_wall_delete() {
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
    doc.walls.push(wall);

    let mut shelf = make_asset(
        level_id,
        "Wall Shelf",
        [2000.0, 250.0],
        0.0,
        [1000.0, 300.0],
        40.0,
    );
    shelf.attachment = Some(AssetAttachment::Wall {
        host_wall_id: wall_id,
        side: Side::Left,
        u: 0.5,
        elevation_mm: 1400.0,
        inset_mm: 0.0,
    });
    let vase = make_asset(
        level_id,
        "Vase",
        [2100.0, 250.0],
        0.0,
        [120.0, 120.0],
        220.0,
    );
    let (shelf_id, vase_id) = (shelf.id, vase.id);
    doc.asset_instances.extend([shelf, vase]);

    let mut session = open_session(doc);
    let attach = attach_supported_asset(
        session.document(),
        vase_id,
        shelf_id,
        SupportSurface::Top,
        0.0,
    )
    .expect("attach vase to wall shelf");
    session.commit(attach).expect("commit vase attach");
    assert_eq!(
        session
            .document()
            .asset_instance(vase_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(1440.0)
    );

    // Move wall north by +500 mm -> vase propagates +500 mm north with the wall shelf!
    let wall_move = set_wall_operations(
        session.document(),
        wall_id,
        Some(Point::new(0.0, 500.0)),
        Some(Point::new(4000.0, 500.0)),
        None,
        None,
    )
    .expect("move wall");
    session
        .commit(wall_move.operations)
        .expect("commit wall move");
    let vase_moved = session.document().asset_instance(vase_id).unwrap();
    assert!((vase_moved.transform.translation_mm[0] - 2100.0).abs() < 1e-6);
    assert!((vase_moved.transform.translation_mm[1] - 750.0).abs() < 1e-6);
    assert_eq!(vase_moved.editor_elevation_mm(), Some(1440.0));

    let before_wall_del = session.document().clone();

    // Delete wall -> cascades wall shelf, safely detaches vase preserving world pose!
    let wall_del = remove_wall_operations(session.document(), wall_id);
    session
        .commit(wall_del.operations)
        .expect("commit wall delete");
    assert!(session.document().wall(wall_id).is_none());
    assert!(session.document().asset_instance(shelf_id).is_none());
    let vase_after = session
        .document()
        .asset_instance(vase_id)
        .expect("vase survives wall deletion");
    assert_eq!(vase_after.support_attachment().unwrap(), None);
    assert!((vase_after.transform.translation_mm[0] - 2100.0).abs() < 1e-6);
    assert!((vase_after.transform.translation_mm[1] - 750.0).abs() < 1e-6);
    assert_eq!(vase_after.editor_elevation_mm(), Some(1440.0));
    assert_eq!(session.document().validate(), vec![]);

    // Undo restores wall, shelf, and vase attachment atomically!
    session.undo().unwrap().unwrap();
    assert_doc_semantically_eq(session.document(), &before_wall_del);
    assert_eq!(session.document().validate(), vec![]);
}

#[test]
fn attach_detach_rejects_cycles_cross_level_bad_clearance_and_conflicting_mounts() {
    let (mut session, cab_id, top_id, cof_id) = kitchen_chain_session();

    // Cycle rejections: self (A -> A), 2-hop (cab -> top), 3-hop (cab -> coffee).
    assert!(
        attach_supported_asset(session.document(), cab_id, cab_id, SupportSurface::Top, 0.0)
            .is_err()
    );
    assert!(
        attach_supported_asset(session.document(), cab_id, top_id, SupportSurface::Top, 0.0)
            .is_err()
    );
    assert!(
        attach_supported_asset(session.document(), cab_id, cof_id, SupportSurface::Top, 0.0)
            .is_err()
    );
    assert!(
        attach_supported_asset(session.document(), top_id, cof_id, SupportSurface::Top, 0.0)
            .is_err()
    );

    // Invalid clearance rejections.
    for bad_clearance in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(attach_supported_asset(
            session.document(),
            cof_id,
            cab_id,
            SupportSurface::Top,
            bad_clearance,
        )
        .is_err());
    }

    // Cannot lower supported coffee maker below countertop top (890 mm).
    assert!(
        set_asset_pose_operations(session.document(), cof_id, None, None, Some(800.0)).is_err()
    );

    // Raising supported coffee maker updates clearanceMm cleanly.
    let raise = set_asset_pose_operations(session.document(), cof_id, None, None, Some(910.0))
        .expect("raise coffee maker");
    session.commit(raise).unwrap();
    assert_eq!(
        session
            .document()
            .asset_instance(cof_id)
            .unwrap()
            .support_attachment()
            .unwrap()
            .unwrap()
            .clearance_mm,
        20.0
    );

    // Cannot attach supported coffee maker to ceiling via set_asset_attachment.
    assert!(set_asset_attachment(
        session.document(),
        cof_id,
        Some(AssetAttachment::Ceiling {
            drop_mm: 100.0,
            ceiling_height_mm: None,
        }),
    )
    .is_err());

    // Detach preserves exact world pose; repeating detach is a no-op; undo re-attaches.
    let pose_before_detach = session
        .document()
        .asset_instance(cof_id)
        .unwrap()
        .transform
        .clone();
    let detach_ops = detach_supported_asset(session.document(), cof_id).expect("detach");
    session.commit(detach_ops).unwrap();
    let detached = session.document().asset_instance(cof_id).unwrap();
    assert_eq!(detached.support_attachment().unwrap(), None);
    assert_eq!(detached.transform, pose_before_detach);
    assert_eq!(detached.editor_elevation_mm(), Some(910.0));
    assert!(detach_supported_asset(session.document(), cof_id)
        .unwrap()
        .is_empty());

    // Explicit local coordinates override on re-attach places coffee maker precisely.
    let explicit = attach_supported_asset_with_options(
        session.document(),
        cof_id,
        top_id,
        SupportSurface::Top,
        0.0,
        AttachSupportOptions {
            local_position_mm: Some([-100.0, 50.0]),
            local_rotation_deg: Some(45.0),
        },
        None,
    )
    .expect("explicit attach");
    session.commit(explicit).unwrap();
    let reattached = session.document().asset_instance(cof_id).unwrap();
    assert_eq!(reattached.transform.translation_mm, [900.0, 550.0]);
    assert_eq!(reattached.transform.rotation_deg, 45.0);
    assert_eq!(reattached.editor_elevation_mm(), Some(890.0));

    // Cross-level rejection.
    let mut doc = session.document().clone();
    let upper = Level::new("Upper");
    let upper_id = upper.id;
    doc.levels.push(upper);
    let upper_item = make_asset(
        upper_id,
        "Upper Bowl",
        [0.0, 0.0],
        0.0,
        [200.0, 200.0],
        100.0,
    );
    let upper_item_id = upper_item.id;
    doc.asset_instances.push(upper_item);
    assert!(attach_supported_asset(&doc, upper_item_id, top_id, SupportSurface::Top, 0.0).is_err());
}

#[test]
fn parametric_host_resize_and_rotated_child_overhang_and_subtree_attach() {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let tray = make_asset(
        level_id,
        "Tray",
        [1500.0, 1500.0],
        0.0,
        [300.0, 200.0],
        20.0,
    );
    let cup = make_asset(level_id, "Cup", [1550.0, 1500.0], 0.0, [80.0, 80.0], 100.0);
    let bowl = make_asset(
        level_id,
        "Bowl",
        [2040.0, 1500.0],
        45.0,
        [200.0, 200.0],
        90.0,
    );
    let (tray_id, cup_id, bowl_id) = (tray.id, cup.id, bowl.id);
    doc.asset_instances.extend([tray, cup, bowl]);

    let mut session = open_session(doc);

    // Place a parametric dining table (1200 × 800 × 750) at [1500, 1500].
    let mut table_spec = ParametricAsset::from_archetype("table", None).expect("table spec");
    table_spec.set_dimensions_mm(1200.0, 800.0, 750.0);
    let (table_id, place_ops) = place_parametric(
        session.document(),
        level_id,
        table_spec.clone(),
        [1500.0, 1500.0],
        0.0,
        Some("Dining Table".into()),
        None,
        None,
    )
    .expect("place parametric table");
    session.commit(place_ops).unwrap();

    // First attach cup -> tray (both on floor: tray top = 20, cup elev = 20).
    let ops_cup = attach_supported_asset(
        session.document(),
        cup_id,
        tray_id,
        SupportSurface::Top,
        0.0,
    )
    .expect("attach cup to tray");
    session.commit(ops_cup).unwrap();
    assert_eq!(
        session
            .document()
            .asset_instance(cup_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(20.0)
    );

    // Now attach tray -> table: BOTH tray (750) AND cup (770) rise in one atomic batch!
    let before_tray_attach = session.document().clone();
    let ops_tray = attach_supported_asset(
        session.document(),
        tray_id,
        table_id,
        SupportSurface::Top,
        0.0,
    )
    .expect("attach tray to table");
    session.commit(ops_tray).unwrap();
    assert_eq!(
        session
            .document()
            .asset_instance(tray_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(750.0)
    );
    assert_eq!(
        session
            .document()
            .asset_instance(cup_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(770.0)
    );

    // Single undo drops BOTH tray and cup back to pre-attach poses.
    session.undo().unwrap().unwrap();
    assert_eq!(session.document(), &before_tray_attach);
    session.redo().unwrap().unwrap();

    // Attach 45°-rotated 200×200 bowl at local X=+540 on 1200-wide table (half_w = 600).
    // Axis-aligned half-width is 100, so unrotated would reach 640; rotated 45° corner reaches
    // 540 + 100*sqrt(2) ≈ 681.42 -> overhangs by ≈ 81.42 mm while center (540 <= 600) is inside!
    let ops_bowl = attach_supported_asset(
        session.document(),
        bowl_id,
        table_id,
        SupportSurface::Top,
        0.0,
    )
    .expect("attach bowl");
    session.commit(ops_bowl).unwrap();
    let advs = validate_support_after_resize(session.document(), table_id);
    assert_eq!(advs.len(), 1);
    assert_eq!(advs[0].child_asset_id, bowl_id);
    assert!(!advs[0].center_outside_host);
    let expected_overhang = 540.0 + 100.0 * std::f64::consts::SQRT_2 - 600.0;
    assert!((advs[0].overhang_x_mm - expected_overhang).abs() < 1e-6);

    // Update parametric table height 750 -> 820 via `update_parametric`:
    // tray -> 820, cup -> 840, bowl -> 820 in ONE atomic batch!
    let mut taller = table_spec;
    taller.set_dimensions_mm(1200.0, 800.0, 820.0);
    let before_taller = session.document().clone();
    let tall_ops = update_parametric(session.document(), table_id, taller, None).unwrap();
    session.commit(tall_ops).unwrap();
    assert_eq!(
        session
            .document()
            .asset_instance(tray_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(820.0)
    );
    assert_eq!(
        session
            .document()
            .asset_instance(cup_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(840.0)
    );
    assert_eq!(
        session
            .document()
            .asset_instance(bowl_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(820.0)
    );

    // Single undo restores all three elevations.
    session.undo().unwrap().unwrap();
    assert_eq!(session.document(), &before_taller);

    // 2D edge resize dragging Right edge outward (+200 mm -> width 1400, center shifts +100 mm):
    // tray & cup follow table center (+100 mm) in one atomic batch, and bowl overhang clears!
    let edge_ops = resize_parametric_edge(
        session.document(),
        table_id,
        ResizeEdge::Right,
        [2300.0, 1500.0],
        Some(10.0),
    )
    .expect("edge resize table");
    session.commit(edge_ops).unwrap();
    assert!(
        (session
            .document()
            .asset_instance(table_id)
            .unwrap()
            .transform
            .translation_mm[0]
            - 1600.0)
            .abs()
            < 1e-6
    );
    assert!(
        (session
            .document()
            .asset_instance(tray_id)
            .unwrap()
            .transform
            .translation_mm[0]
            - 1600.0)
            .abs()
            < 1e-6
    );
    assert!(
        (session
            .document()
            .asset_instance(cup_id)
            .unwrap()
            .transform
            .translation_mm[0]
            - 1650.0)
            .abs()
            < 1e-6
    );
    // Table half_w is now 700 > 681.42 -> zero overhang advisories!
    assert!(validate_support_after_resize(session.document(), table_id).is_empty());

    // Direct re-attachment of cup from tray to table + single undo back to tray.
    let before_reattach = session.document().clone();
    let reattach = attach_supported_asset(
        session.document(),
        cup_id,
        table_id,
        SupportSurface::Top,
        0.0,
    )
    .expect("reattach cup directly to table");
    session.commit(reattach).unwrap();
    assert_eq!(
        session
            .document()
            .asset_instance(cup_id)
            .unwrap()
            .supported_by_host(),
        Some(table_id)
    );
    assert_eq!(
        session
            .document()
            .asset_instance(cup_id)
            .unwrap()
            .editor_elevation_mm(),
        Some(750.0)
    );
    session.undo().unwrap().unwrap();
    assert_eq!(session.document(), &before_reattach);
    assert_eq!(session.document().validate(), vec![]);
}

#[test]
fn non_cardinal_rotation_propagates_nested_offsets_and_yaws_accurately() {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let base = make_asset(
        level_id,
        "Island",
        [1000.0, 1000.0],
        0.0,
        [1600.0, 900.0],
        850.0,
    );
    let tray = make_asset(
        level_id,
        "Tray",
        [1300.0, 1100.0],
        20.0,
        [400.0, 300.0],
        20.0,
    );
    let mug = make_asset(level_id, "Mug", [1400.0, 1150.0], 50.0, [90.0, 90.0], 110.0);
    let (base_id, tray_id, mug_id) = (base.id, tray.id, mug.id);
    doc.asset_instances.extend([base, tray, mug]);

    let mut session = open_session(doc);
    let op1 = attach_supported_asset(
        session.document(),
        tray_id,
        base_id,
        SupportSurface::Top,
        0.0,
    )
    .unwrap();
    session.commit(op1).unwrap();
    let op2 = attach_supported_asset(
        session.document(),
        mug_id,
        tray_id,
        SupportSurface::Top,
        0.0,
    )
    .unwrap();
    session.commit(op2).unwrap();

    // Rotate island by arbitrary 37° CCW around its center [1000, 1000] and translate by [+250, -150].
    let before = session.document().clone();
    let move_ops = set_asset_pose_operations(
        session.document(),
        base_id,
        Some([1250.0, 850.0]),
        Some(37.0),
        None,
    )
    .unwrap();
    session.commit(move_ops).unwrap();

    // Verify mug moved rigidly by the exact same 2D transform around island center [1000, 1000]:
    // initial offset from island center = [400, 150].
    let (sin, cos) = 37.0_f64.to_radians().sin_cos();
    let expected_mug_x = 1250.0 + cos * 400.0 - sin * 150.0;
    let expected_mug_y = 850.0 + sin * 400.0 + cos * 150.0;
    let mug_after = session.document().asset_instance(mug_id).unwrap();
    assert!((mug_after.transform.translation_mm[0] - expected_mug_x).abs() < 1e-9);
    assert!((mug_after.transform.translation_mm[1] - expected_mug_y).abs() < 1e-9);
    assert!((mug_after.transform.rotation_deg - 87.0).abs() < 1e-9);
    assert_eq!(mug_after.editor_elevation_mm(), Some(870.0));

    // Single undo restores exact pre-rotation state.
    session.undo().unwrap().unwrap();
    assert_eq!(session.document(), &before);
}
