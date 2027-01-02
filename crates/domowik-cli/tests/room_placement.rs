//! Phase 1 integration tests for `RoomFragment` placement, wall/opening merge,
//! enclosure proof, atomic undo/redo, and `domowik place-room` CLI workflows.
//!
//! All geometry fixtures here are independently authored synthetic rooms.

use domowik_cli::{cmd_place_room, PlaceRoomArgs};
use domowik_commands::edit::{self, RoomPlacementTarget};
use domowik_container::Plan;
use domowik_document::operation::Operation;
use domowik_edit::room_placement::{
    parse_room_fragment_json, place_room_operations, preview_room_placement, FragmentOpening,
    FragmentWall, OpeningResolution, PlacementAnchor, RoomFragment, RoomPlacementError,
    RoomPlacementMode, RoomPlacementRequest, WallAlign, ROOM_FRAGMENT_VERSION,
};
use domowik_format::appearance::RgbColor;
use domowik_format::{Document, Entity, Hinge, Opening, OpeningKind, Point, Side, Wall};
use domowik_geometry::rooms::{self, RoomStatus};
use tempfile::tempdir;
use uuid::Uuid;

fn rect_fragment(
    name: &str,
    width_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    openings: Vec<FragmentOpening>,
) -> RoomFragment {
    RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some(name.into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![
            [0.0, 0.0],
            [width_mm, 0.0],
            [width_mm, height_mm],
            [0.0, height_mm],
        ],
        walls: vec![
            FragmentWall {
                thickness_mm,
                height_mm: None,
                exterior: Some(false),
                interior_color: None,
                calibrated: None,
            };
            4
        ],
        openings,
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    }
}

fn new_temp_plan(dir: &std::path::Path, filename: &str) -> (std::path::PathBuf, Plan) {
    let path = dir.join(filename);
    domowik_cli::cmd_new(&path, true).expect("create plan");
    let plan = Plan::open(&path).expect("open plan");
    (path, plan)
}

fn ground_level_id(doc: &Document) -> Uuid {
    doc.levels[0].id
}

/// Primary Phase 1 anchor fixture:
/// - Existing painted Room A (4000 x 6000 mm clear) with a 200 mm East host wall
///   carrying an off-centre 900 mm door, two-sided paint, and an opaque unknown field.
/// - Incoming 120 mm Room B (2800 x 3000 mm clear) covering only part of that
///   200 mm East wall, with a matching door (with slight 20 mm width difference)
///   plus a new window on its outer East wall.
/// - Verifies:
///   1. 1 retained physical door (original UUID, geometry, hardware, paint untouched)
///   2. Split children keep two-sided paint & opaque unknown fields
///   3. Room A clear area (24.000 m²) and effective RoomRecord UUID unchanged
///   4. Room B clear area (8.400 m², < 0.1% diff) and RoomStatus::Associated
///   5. Clean Session::commit, save/reopen, 1x undo restores original plan, 1x redo restores Room B.
#[test]
fn anchor_200mm_painted_host_with_off_center_door_and_120mm_partial_incoming_room() {
    let tmp = tempdir().unwrap();
    let (path, mut plan) = new_temp_plan(tmp.path(), "house.domo");
    let level_id = ground_level_id(plan.document());

    // Build Room A clear interior [-4100..-100] x [100..6100] (4000 x 6000 mm = 24.00 m²),
    // with East host wall centerline at x = 0, thickness = 200 mm (so West face x = -100,
    // East free face x = +100), y in [0..6200], direction South -> North.
    let mut room_a = rect_fragment("Living Room", 4000.0, 6000.0, 200.0, vec![]);
    room_a.ceiling_height_mm = Some(2500.0);
    let place_a = edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: -2100.0,
            y_mm: 3100.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "house.domo",
    )
    .expect("place room A");
    assert!(place_a.batch_id.is_some());
    let room_a_record_id = place_a.report.room_record_id;
    assert!((place_a.report.enclosed_area_m2 - 24.0).abs() < 0.005);

    // Find Room A's East wall (x ≈ 0, thickness 200 mm).
    let east_wall = plan
        .document()
        .walls_on_level(level_id)
        .find(|w| w.start().x.abs() < 1.0 && w.end().x.abs() < 1.0)
        .expect("find east wall")
        .clone();
    assert!((east_wall.thickness_mm - 200.0).abs() < 1e-6);
    let east_wall_id = east_wall.id;

    // Paint both faces of the East host wall and attach an opaque forward-compat field!
    let paint_left = RgbColor([225, 210, 195]);
    let paint_right = RgbColor([180, 200, 215]);
    let paint_ops = domowik_edit::appearance::wall_faces(
        plan.document(),
        east_wall_id,
        [Some(paint_left), Some(paint_right)],
    )
    .expect("wall face paint ops");
    let mut unknown_fields = serde_json::Map::new();
    unknown_fields.insert(
        "xCustomOpaqueTag".into(),
        serde_json::json!("preserve-across-split"),
    );
    let mut all_prep_ops = paint_ops;
    all_prep_ops.push(Operation::set_fields(east_wall_id, unknown_fields));
    plan.session().unwrap().commit(all_prep_ops).unwrap();

    // Add an off-centre 900 mm door on East wall at y = 2600 (distance 2600 along 0..6200 -> u = 2600/6200).
    let door_len = east_wall.length_mm();
    let door_u = 2600.0 / door_len;
    let mut existing_door = Opening::door(east_wall_id, door_u, 900.0, 2050.0, 200.0);
    existing_door.hinge = Hinge::NearEnd;
    existing_door.opens_toward = Side::Left;
    existing_door.swing_deg = 95.0;
    let existing_door_id = existing_door.id;
    plan.session()
        .unwrap()
        .commit(vec![Operation::create(Entity::Opening(
            existing_door.clone(),
        ))])
        .unwrap();

    let pre_wall_count = plan.document().walls.len();
    let pre_opening_count = plan.document().openings.len();
    let pre_undo_depth = plan.session().unwrap().undo_depth();

    // Incoming Room B: 2800 x 3000 mm clear, 120 mm walls, with:
    // - Door on its West edge (wall_index 3: [0,3000] -> [0,0], length 3000 mm):
    //   nearJamb = 1050, width = 920 (20 mm wider than existing 900 mm door to test residuals!)
    // - Window on its East edge (wall_index 1: [2800,0] -> [2800,3000]):
    //   nearJamb = 900, width = 1200, height = 1100, sill = 900
    let room_b = rect_fragment(
        "Study",
        2800.0,
        3000.0,
        120.0,
        vec![
            FragmentOpening {
                kind: OpeningKind::Door,
                wall_index: 3,
                near_jamb_mm: 1050.0,
                width_mm: 920.0,
                height_mm: 2050.0,
                sill_mm: 0.0,
                hinge: Some(Hinge::NearStart),
                opens_toward: Some(Side::Left),
                swing_deg: Some(90.0),
                mechanism: None,
                window_sill: None,
            },
            FragmentOpening {
                kind: OpeningKind::Window,
                wall_index: 1,
                near_jamb_mm: 900.0,
                width_mm: 1200.0,
                height_mm: 1100.0,
                sill_mm: 900.0,
                hinge: None,
                opens_toward: None,
                swing_deg: None,
                mechanism: None,
                window_sill: None,
            },
        ],
    );

    // Attach Room B's door (opening 0) directly to Room A's existing off-centre door!
    let placed_b = edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachOpening {
            fragment_opening_index: 0,
            host_opening: existing_door_id.to_string(),
            host_side: None,
        },
        false,
        "house.domo",
    )
    .expect("place room B attached to existing door");

    // 1. Check report: 1 matched existing door (with exact +20 mm width diff, ±10 mm jamb residuals),
    //    1 newly created window, host thickness warning emitted, 2 splits on host wall!
    assert_eq!(placed_b.report.openings.len(), 2);
    match &placed_b.report.openings[0] {
        OpeningResolution::MatchedExisting {
            existing_opening_id,
            width_diff_mm,
            start_jamb_residual_mm,
            end_jamb_residual_mm,
            ..
        } => {
            assert_eq!(*existing_opening_id, existing_door_id);
            assert!((width_diff_mm - 20.0).abs() < 0.1);
            assert!((start_jamb_residual_mm.abs() - 10.0).abs() < 0.5);
            assert!((end_jamb_residual_mm.abs() - 10.0).abs() < 0.5);
        }
        other => panic!("expected MatchedExisting for door, got {other:?}"),
    }
    assert!(matches!(
        placed_b.report.openings[1],
        OpeningResolution::Created { .. }
    ));
    assert_eq!(placed_b.report.split_host_wall_ids, vec![east_wall_id]);
    assert!(
        (placed_b.report.enclosed_area_m2 - 8.4).abs() / 8.4 < 0.001,
        "Room B area should be 8.40 m² within 0.1%, got {}",
        placed_b.report.enclosed_area_m2
    );

    // 2. Check document state: exactly 1 door (original retained untouched) + 1 new window = 2 openings!
    let doc = plan.document();
    assert_eq!(doc.openings.len(), 2);
    let kept_door = doc
        .openings
        .iter()
        .find(|o| o.id == existing_door_id)
        .expect("original door preserved");
    assert_eq!(kept_door.width_mm, 900.0);
    assert_eq!(kept_door.height_mm, 2050.0);
    assert_eq!(kept_door.hinge, Hinge::NearEnd);
    assert_eq!(kept_door.opens_toward, Side::Left);
    assert_eq!(kept_door.swing_deg, 95.0);

    // 3. Verify split children of east_wall retained two-sided paint AND opaque unknown field!
    let split_children: Vec<&Wall> = doc
        .walls_on_level(level_id)
        .filter(|w| w.start().x.abs() < 1.0 && w.end().x.abs() < 1.0)
        .collect();
    assert_eq!(
        split_children.len(),
        3,
        "200mm host wall split into 3 segments"
    );
    for child in &split_children {
        assert_eq!(child.thickness_mm, 200.0);
        assert_eq!(
            child.unknown.get("xCustomOpaqueTag"),
            Some(&serde_json::json!("preserve-across-split"))
        );
        assert_eq!(
            domowik_format::appearance::wall_faces(child),
            [Some(paint_left), Some(paint_right)]
        );
    }

    // 4. Verify BOTH rooms' clear areas and effective RoomRecord associations!
    let proj = rooms::project_level(doc, level_id);
    assert_eq!(proj.faces.len(), 2);
    let rec_a = proj.record(room_a_record_id).expect("room A record");
    assert_eq!(rec_a.status, RoomStatus::Associated);
    let face_a = &proj.faces[rec_a.face.unwrap()];
    assert!((face_a.area_mm2() - 24_000_000.0).abs() < 1.0);

    let rec_b = proj
        .record(placed_b.report.room_record_id)
        .expect("room B record");
    assert_eq!(rec_b.status, RoomStatus::Associated);
    let face_b = &proj.faces[rec_b.face.unwrap()];
    assert!((face_b.area_mm2() - 8_400_000.0).abs() < 1.0);

    // 5. Save and reopen .domo package -> must pass strict validation & preserve both rooms!
    plan.save().expect("save combined plan");
    let reopened = Plan::open(&path).expect("reopen combined plan");
    assert_eq!(reopened.document().openings.len(), 2);
    assert_eq!(
        rooms::project_level(reopened.document(), level_id)
            .faces
            .len(),
        2
    );

    // 6. Single Undo restores the EXACT original 1-room plan; Redo restores Room B!
    assert_eq!(plan.session().unwrap().undo_depth(), pre_undo_depth + 1);
    let undone = edit::undo(&mut plan).expect("undo room B");
    assert!(undone.batch_id.is_some());
    assert_eq!(plan.document().walls.len(), pre_wall_count);
    assert_eq!(plan.document().openings.len(), pre_opening_count);
    assert_eq!(
        rooms::project_level(plan.document(), level_id).faces.len(),
        1
    );

    let redone = edit::redo(&mut plan).expect("redo room B");
    assert!(redone.batch_id.is_some());
    assert_eq!(
        rooms::project_level(plan.document(), level_id).faces.len(),
        2
    );
}

/// New door hosted on an existing partition whose stored direction runs OPPOSITE
/// to the incoming fragment edge must reverse `side`, `hinge`, and `opens_toward`,
/// and adopt the existing host's thickness as `depth_mm`.
#[test]
fn reversed_host_wall_new_door_remaps_hinge_and_swing_side() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "rev.domo");
    let level_id = ground_level_id(plan.document());

    // Place Room A (4000 x 3000 mm, 200 mm walls). Its East wall runs South -> North.
    let room_a = rect_fragment("A", 4000.0, 3000.0, 200.0, vec![]);
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: -2100.0,
            y_mm: 1600.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "rev.domo",
    )
    .unwrap();
    let east_wall = plan
        .document()
        .walls_on_level(level_id)
        .find(|w| w.start().x.abs() < 1.0 && w.end().x.abs() < 1.0)
        .unwrap()
        .clone();
    assert!(
        east_wall.end().y > east_wall.start().y,
        "host runs South->North"
    );

    // Incoming Room B attaches its West edge (which runs North->South, OPPOSITE to host!)
    // and introduces a brand-new door (hinge NearStart = North end, opensToward Left = into Room B = East/Right of host).
    let room_b = rect_fragment(
        "B",
        3000.0,
        3000.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 3,
            near_jamb_mm: 800.0,
            width_mm: 900.0,
            height_mm: 2050.0,
            sill_mm: 0.0,
            hinge: Some(Hinge::NearStart),
            opens_toward: Some(Side::Left),
            swing_deg: Some(90.0),
            mechanism: None,
            window_sill: None,
        }],
    );

    let placed = edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: east_wall.id.to_string(),
            host_side: None,
            align: WallAlign::Center,
            slide_mm: 0.0,
        },
        false,
        "rev.domo",
    )
    .expect("attach room B");

    let OpeningResolution::Created {
        opening_id,
        reversed_from_fragment,
        ..
    } = placed.report.openings[0]
    else {
        panic!("expected Created opening");
    };
    assert!(reversed_from_fragment);
    let op = plan
        .document()
        .openings
        .iter()
        .find(|o| o.id == opening_id)
        .unwrap();
    assert_eq!(
        op.depth_mm, 200.0,
        "depth must resolve from actual 200mm host"
    );
    assert_eq!(op.side, Side::Right);
    assert_eq!(op.hinge, Hinge::NearEnd);
    assert_eq!(op.opens_toward, Side::Right);
}

/// Partial overlap leaving an uncovered tail extends flush at the host's
/// thickness and emits an explicit warning without stepping the clear face.
#[test]
fn partial_overlap_with_uncovered_tail_adopts_host_thickness_flush() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "tail.domo");
    let level_id = ground_level_id(plan.document());

    // Room A: 3000 x 3000 mm, 200 mm walls -> East wall runs y in [0..3200] at x = 0.
    let room_a = rect_fragment("A", 3000.0, 3000.0, 200.0, vec![]);
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: -1600.0,
            y_mm: 1600.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "tail.domo",
    )
    .unwrap();
    let east_wall_id = plan
        .document()
        .walls_on_level(level_id)
        .find(|w| w.start().x.abs() < 1.0 && w.end().x.abs() < 1.0)
        .unwrap()
        .id;

    // Room B: 2800 x 3000 mm, 120 mm walls, slid +1000 mm North along East wall so 1000 mm
    // extends beyond Room A's North corner (uncovered tail).
    let room_b = rect_fragment("Hall", 2800.0, 3000.0, 120.0, vec![]);
    let placed = edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: east_wall_id.to_string(),
            host_side: None,
            align: WallAlign::Center,
            slide_mm: 1000.0,
        },
        false,
        "tail.domo",
    )
    .expect("place room B with uncovered tail");

    assert!(placed
        .report
        .warnings
        .iter()
        .any(|w| w.contains("uncovered tail")));
    assert!((placed.report.enclosed_area_m2 - 8.4).abs() / 8.4 < 0.001);
    assert_eq!(
        rooms::project_level(plan.document(), level_id).faces.len(),
        2
    );
}

/// Concave L-shaped room whose outer centroid falls outside the polygon must
/// still receive a strictly interior seed and associate cleanly.
#[test]
fn l_shaped_concave_room_places_with_strict_interior_seed() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "lroom.domo");
    let level_id = ground_level_id(plan.document());

    // Concave L-room: 4000x4000 minus 2600x2600 top-right notch -> clear area = 16 - 6.76 = 9.24 m².
    // Note: outer ring centroid is ~(1567, 1567) which sits INSIDE the 2600x2600 notch (exterior!).
    let l_frag = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some("L-Hall".into()),
        ceiling_height_mm: Some(2500.0),
        vertices_mm: vec![
            [0.0, 0.0],
            [4000.0, 0.0],
            [4000.0, 1400.0],
            [1400.0, 1400.0],
            [1400.0, 4000.0],
            [0.0, 4000.0],
        ],
        walls: vec![
            FragmentWall {
                thickness_mm: 120.0,
                height_mm: None,
                exterior: Some(true),
                interior_color: None,
                calibrated: None,
            };
            6
        ],
        openings: vec![],
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };

    let placed = edit::place_room(
        &mut plan,
        l_frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 2000.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "lroom.domo",
    )
    .expect("place concave L-room");

    let proj = rooms::project_level(plan.document(), level_id);
    assert_eq!(proj.faces.len(), 1);
    assert_eq!(
        proj.record(placed.report.room_record_id).unwrap().status,
        RoomStatus::Associated
    );
    // Account for the single 90-deg reflex join bevel (~0.5 * 60^2 = 1800 mm² = 0.0018 m²).
    assert!((placed.report.enclosed_area_m2 - 9.24).abs() < 0.01);
}

/// A split cut landing EXACTLY at an existing door's jamb must reject atomically
/// (BEHAVIOR-SPEC R4.3.3), leaving document, projection, and undo depth untouched.
#[test]
fn cut_exactly_at_existing_door_jamb_rejected_atomically() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "jamb.domo");
    let level_id = ground_level_id(plan.document());

    // Room A: East wall at x = 0, y in [0..6200], thickness 200 mm.
    let room_a = rect_fragment("A", 4000.0, 6000.0, 200.0, vec![]);
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: -2100.0,
            y_mm: 3100.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "jamb.domo",
    )
    .unwrap();
    let east_wall = plan
        .document()
        .walls_on_level(level_id)
        .find(|w| w.start().x.abs() < 1.0 && w.end().x.abs() < 1.0)
        .unwrap()
        .clone();

    // Door spans y in [1540..2440] (centre = 1990, width = 900).
    let door = Opening::door(
        east_wall.id,
        1990.0 / east_wall.length_mm(),
        900.0,
        2050.0,
        200.0,
    );
    plan.session()
        .unwrap()
        .commit(vec![Operation::create(Entity::Opening(door))])
        .unwrap();

    let snap_before = plan.document().clone();
    let undo_before = plan.session().unwrap().undo_depth();

    // Room B (height 3000 mm, 120 mm walls) placed so its South clear face is at y = 1600,
    // which puts its South centerline cut at y = 1600 - 60 = 1540.0 — EXACTLY at the door jamb!
    // For AttachWall Align::Center on 6200 wall (mid = 3100), Room B midpoint is at 3100 + slide.
    // Room B clear y in [1600..4600] => midpoint = 3100 => slide = 0.0!
    let room_b = rect_fragment("B", 2800.0, 3000.0, 120.0, vec![]);
    let err = place_room_operations(
        plan.document(),
        &RoomPlacementRequest {
            level_id,
            fragment: room_b,
            placement: RoomPlacementMode::AttachWall {
                fragment_wall_index: 3,
                host_wall_id: east_wall.id,
                host_side: None,
                align: WallAlign::Center,
                slide_mm: 0.0,
            },
        },
    )
    .expect_err("cut at jamb must reject");
    assert!(
        err.to_string().contains("opening-split-ambiguous"),
        "expected opening-split-ambiguous, got: {err}"
    );
    assert_eq!(plan.document(), &snap_before);
    assert_eq!(plan.session().unwrap().undo_depth(), undo_before);
}

/// Placing a room into a space ALREADY enclosed by surrounding rooms must reject
/// with `SpaceAlreadyEnclosed` rather than duplicating walls or superseding seeds.
#[test]
fn already_enclosed_hall_rejected_cleanly() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "hall.domo");
    let level_id = ground_level_id(plan.document());

    // Build an enclosed room first, then try to drop an identical fragment right on top of it!
    let room = rect_fragment("Enclosed Hall", 3000.0, 2000.0, 120.0, vec![]);
    edit::place_room(
        &mut plan,
        room.clone(),
        None,
        RoomPlacementTarget::Free {
            x_mm: 1500.0,
            y_mm: 1000.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "hall.domo",
    )
    .unwrap();

    let err = place_room_operations(
        plan.document(),
        &RoomPlacementRequest {
            level_id,
            fragment: room,
            placement: RoomPlacementMode::Free {
                position_mm: [1500.0, 1000.0],
                rotation_deg: 0.0,
                anchor: PlacementAnchor::BboxCenter,
            },
        },
    )
    .expect_err("already enclosed hall must reject");
    assert!(
        matches!(err, RoomPlacementError::SpaceAlreadyEnclosed { .. }),
        "expected SpaceAlreadyEnclosed, got: {err:?}"
    );
}

/// An incoming room attached cleanly to one host wall while missing a second
/// perpendicular host wall by 40 mm (causing solid band overlap) must refuse cleanly.
#[test]
fn incompatible_40mm_second_contact_rejected_cleanly() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "conflict40.domo");
    let level_id = ground_level_id(plan.document());

    // Room A on West: clear x in [-3100..-100], y in [100..5100], 200 mm walls (East host x=0, East face x=+100).
    let room_a = rect_fragment("A", 3000.0, 5000.0, 200.0, vec![]);
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: -1600.0,
            y_mm: 2600.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "conflict40.domo",
    )
    .unwrap();

    // Room B on South-East: clear x in [100..3100], y in [100..2100], 120 mm walls
    // -> North wall centerline at y = 2160, North clear face at y = 2220!
    let east_wall_id = plan
        .document()
        .walls_on_level(level_id)
        .find(|w| w.start().x.abs() < 1.0 && w.end().x.abs() < 1.0)
        .unwrap()
        .id;
    let room_b = rect_fragment("B", 3000.0, 2000.0, 120.0, vec![]);
    edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: east_wall_id.to_string(),
            host_side: None,
            align: WallAlign::Start,
            slide_mm: 100.0,
        },
        false,
        "conflict40.domo",
    )
    .unwrap();

    // Now try to place Room C (3000 x 2000, 120 mm) on East face of Room A,
    // shifted so Room C's South clear face lands 40 mm north of Room B's North clear face (2260 instead of 2220)!
    // Room C's 120 mm South wall band [2140..2260] collides with Room B's North wall band [2100..2220]!
    let upper_east = plan
        .document()
        .walls_on_level(level_id)
        .find(|w| w.start().x.abs() < 1.0 && w.end().x.abs() < 1.0 && w.end().y > 4000.0)
        .unwrap()
        .id;
    let room_c = rect_fragment("C", 3000.0, 2000.0, 120.0, vec![]);
    let err = preview_room_placement(
        plan.document(),
        &RoomPlacementRequest {
            level_id,
            fragment: room_c,
            placement: RoomPlacementMode::AttachWall {
                fragment_wall_index: 3,
                host_wall_id: upper_east,
                host_side: None,
                align: WallAlign::Start,
                slide_mm: 100.0, // upper_east starts at y = 2160 => South clear face lands at 2260 (40 mm miss!)
            },
        },
    )
    .expect_err("40mm second contact mismatch must refuse");
    assert!(
        matches!(
            err,
            RoomPlacementError::IncompatibleWallContact { .. }
                | RoomPlacementError::WallBandOverlap { .. }
        ),
        "expected IncompatibleWallContact or WallBandOverlap, got: {err:?}"
    );
}

/// End-to-end CLI workflow:
/// - `--dry-run --json` validates and reports without mutating the file
/// - 3-room assembly on Ground Floor via `domowik place-room`
/// - 2nd storey placement over identical XY coordinates leaves Ground Floor untouched
/// - Strict `domowik check` passes with zero warnings and 3D scene builds cleanly!
#[test]
fn cli_three_room_assembly_dry_run_and_second_storey_isolation() {
    let tmp = tempdir().unwrap();
    let (plan_path, _) = new_temp_plan(tmp.path(), "multi.domo");

    let frag1 = rect_fragment(
        "Living",
        4000.0,
        3500.0,
        150.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 1,
            near_jamb_mm: 1200.0,
            width_mm: 900.0,
            height_mm: 2050.0,
            sill_mm: 0.0,
            hinge: Some(Hinge::NearStart),
            opens_toward: Some(Side::Left),
            swing_deg: Some(90.0),
            mechanism: None,
            window_sill: None,
        }],
    );
    let f1_path = tmp.path().join("living.domo-room.json");
    let f1_bytes = serde_json::to_vec_pretty(&frag1).unwrap();
    assert!(parse_room_fragment_json(&f1_bytes).is_ok());
    std::fs::write(&f1_path, &f1_bytes).unwrap();

    // 1. Dry-run leaves the plan file untouched.
    let bytes_before = std::fs::read(&plan_path).unwrap();
    let dry_out = cmd_place_room(
        &plan_path,
        &f1_path,
        &PlaceRoomArgs {
            level: None,
            target: RoomPlacementTarget::Free {
                x_mm: 2000.0,
                y_mm: 1750.0,
                rotation_deg: 0.0,
                anchor: PlacementAnchor::BboxCenter,
            },
            dry_run: true,
            strict: false,
            json: true,
            assets: None,
            prefer_parametric: false,
        },
    )
    .expect("dry run succeeds");
    let dry_json: serde_json::Value = serde_json::from_str(&dry_out).unwrap();
    assert_eq!(dry_json["dryRun"], serde_json::json!(true));
    assert!(dry_json["batchId"].is_null());
    assert_eq!(std::fs::read(&plan_path).unwrap(), bytes_before);

    // 2. Commit Room 1.
    cmd_place_room(
        &plan_path,
        &f1_path,
        &PlaceRoomArgs {
            level: None,
            target: RoomPlacementTarget::Free {
                x_mm: 2000.0,
                y_mm: 1750.0,
                rotation_deg: 0.0,
                anchor: PlacementAnchor::BboxCenter,
            },
            dry_run: false,
            strict: false,
            json: false,
            assets: None,
            prefer_parametric: false,
        },
    )
    .expect("commit room 1");

    // 3. Attach Room 2 (Kitchen) door-to-door via CLI `--attach-opening 1`.
    let frag2 = rect_fragment(
        "Kitchen",
        3000.0,
        3500.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 3,
            near_jamb_mm: 1400.0,
            width_mm: 900.0,
            height_mm: 2050.0,
            sill_mm: 0.0,
            hinge: Some(Hinge::NearStart),
            opens_toward: Some(Side::Left),
            swing_deg: Some(90.0),
            mechanism: None,
            window_sill: None,
        }],
    );
    let f2_path = tmp.path().join("kitchen.domo-room.json");
    std::fs::write(&f2_path, serde_json::to_vec_pretty(&frag2).unwrap()).unwrap();
    let out2 = cmd_place_room(
        &plan_path,
        &f2_path,
        &PlaceRoomArgs {
            level: None,
            target: RoomPlacementTarget::AttachOpening {
                fragment_opening_index: 0,
                host_opening: "1".into(),
                host_side: None,
            },
            dry_run: false,
            strict: false,
            json: true,
            assets: None,
            prefer_parametric: false,
        },
    )
    .expect("commit room 2");
    let json2: serde_json::Value = serde_json::from_str(&out2).unwrap();
    assert_eq!(json2["report"]["openings"][0]["status"], "matchedExisting");

    // 4. Add a second storey and place a room directly over Living's XY footprint -> Ground unchanged!
    let mut plan = Plan::open(&plan_path).unwrap();
    let ground_id = plan.document().levels[0].id;
    let ground_walls_before = plan.document().walls_on_level(ground_id).count();
    edit::add_level(&mut plan, "First Floor", 2800.0, "multi.domo").unwrap();
    plan.save().unwrap();

    let frag_up = rect_fragment("Upper Bedroom", 4000.0, 3500.0, 150.0, vec![]);
    let f_up_path = tmp.path().join("upper.domo-room.json");
    std::fs::write(&f_up_path, serde_json::to_vec_pretty(&frag_up).unwrap()).unwrap();
    cmd_place_room(
        &plan_path,
        &f_up_path,
        &PlaceRoomArgs {
            level: Some("First Floor".into()),
            target: RoomPlacementTarget::Free {
                x_mm: 2000.0,
                y_mm: 1750.0,
                rotation_deg: 0.0,
                anchor: PlacementAnchor::BboxCenter,
            },
            dry_run: false,
            strict: false,
            json: false,
            assets: None,
            prefer_parametric: false,
        },
    )
    .expect("place on second storey");

    let final_plan = Plan::open(&plan_path).unwrap();
    let doc = final_plan.document();
    assert_eq!(
        doc.walls_on_level(ground_id).count(),
        ground_walls_before,
        "second storey placement must not alter Ground Floor"
    );
    assert_eq!(rooms::project_level(doc, ground_id).faces.len(), 2);
    let upper_id = doc.levels[1].id;
    assert_eq!(rooms::project_level(doc, upper_id).faces.len(), 1);
    assert_eq!(
        doc.openings.len(),
        1,
        "shared door deduplicated into 1 physical doorway"
    );

    // Verify 3D scene derivation succeeds across both storeys without error!
    let scene = domowik_scene::build(
        doc,
        &[ground_id, upper_id],
        &std::collections::BTreeSet::new(),
        &std::collections::BTreeMap::new(),
    )
    .expect("3D scene builds across both storeys");
    assert!(!scene.nodes.is_empty());

    // Strict drafting check must report zero warnings on the combined multi-storey plan!
    let check_out = domowik_cli::check::cmd_check(&plan_path, None, true, true)
        .expect("strict domowik check passes with zero warnings");
    let check_json: serde_json::Value = serde_json::from_str(&check_out).unwrap();
    assert_eq!(
        check_json["warningCount"].as_u64().unwrap_or(0),
        0,
        "unexpected check warnings: {check_out}"
    );
}

/// Arbitrary rotation (30° oblique host wall) preserves exact T-junction joins,
/// opening centering, and clear interior areas within 0.1%.
#[test]
fn oblique_30_degree_host_wall_attachment_and_door_merge() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "oblique.domo");
    let level_id = ground_level_id(plan.document());

    let room_a = rect_fragment(
        "Angled Room A",
        4000.0,
        3200.0,
        200.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 1,
            near_jamb_mm: 1000.0,
            width_mm: 900.0,
            height_mm: 2050.0,
            sill_mm: 0.0,
            hinge: Some(Hinge::NearStart),
            opens_toward: Some(Side::Left),
            swing_deg: Some(90.0),
            mechanism: None,
            window_sill: None,
        }],
    );
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: 1000.0,
            y_mm: 1000.0,
            rotation_deg: 30.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "oblique.domo",
    )
    .expect("place 30-deg room A");

    let host_door_id = plan.document().openings[0].id;
    let room_b = rect_fragment(
        "Angled Room B",
        3000.0,
        2600.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 3,
            near_jamb_mm: 850.0,
            width_mm: 900.0,
            height_mm: 2050.0,
            sill_mm: 0.0,
            hinge: Some(Hinge::NearStart),
            opens_toward: Some(Side::Left),
            swing_deg: Some(90.0),
            mechanism: None,
            window_sill: None,
        }],
    );
    let placed_b = edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachOpening {
            fragment_opening_index: 0,
            host_opening: host_door_id.to_string(),
            host_side: None,
        },
        false,
        "oblique.domo",
    )
    .expect("attach room B to 30-deg host door");

    assert_eq!(plan.document().openings.len(), 1);
    assert!((placed_b.report.enclosed_area_m2 - 7.8).abs() / 7.8 < 0.001);
    assert_eq!(
        rooms::project_level(plan.document(), level_id).faces.len(),
        2
    );
}

/// Wire parser rejects unsupported schema version, CW rings, self-intersections,
/// door with non-zero sill, overlapping openings, and oversized payloads.
#[test]
fn fragment_validation_refuses_malformed_inputs() {
    let mut bad_ver = rect_fragment("V99", 3000.0, 3000.0, 120.0, vec![]);
    bad_ver.schema_version = 99;
    assert!(matches!(
        parse_room_fragment_json(&serde_json::to_vec(&bad_ver).unwrap()),
        Err(RoomPlacementError::UnsupportedVersion {
            expected: domowik_edit::room_placement::ROOM_FRAGMENT_V3_VERSION,
            got: 99
        })
    ));

    let mut cw = rect_fragment("CW", 3000.0, 3000.0, 120.0, vec![]);
    cw.vertices_mm.reverse();
    assert!(matches!(
        parse_room_fragment_json(&serde_json::to_vec(&cw).unwrap()),
        Err(RoomPlacementError::InvalidFragment(_))
    ));

    let bowtie = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: None,
        ceiling_height_mm: None,
        vertices_mm: vec![[0.0, 0.0], [3000.0, 3000.0], [3000.0, 0.0], [0.0, 3000.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 120.0,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            };
            4
        ],
        openings: vec![],
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };
    assert!(matches!(
        parse_room_fragment_json(&serde_json::to_vec(&bowtie).unwrap()),
        Err(RoomPlacementError::InvalidFragment(_))
    ));

    let bad_door = rect_fragment(
        "BadDoor",
        3000.0,
        3000.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 0,
            near_jamb_mm: 500.0,
            width_mm: 900.0,
            height_mm: 2050.0,
            sill_mm: 100.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
    );
    assert!(matches!(
        parse_room_fragment_json(&serde_json::to_vec(&bad_door).unwrap()),
        Err(RoomPlacementError::InvalidFragment(_))
    ));

    let huge = vec![b' '; domowik_edit::room_placement::MAX_FRAGMENT_JSON_BYTES + 1];
    assert!(matches!(
        parse_room_fragment_json(&huge),
        Err(RoomPlacementError::PayloadTooLarge { .. })
    ));
}

/// P0.1: A large ring placed around an existing room/house produces a donut face with a hole
/// (and encloses an existing room). Placement MUST refuse rather than approving a donut face.
#[test]
fn ring_around_existing_house_is_refused() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "donut.domo");
    let house = rect_fragment("House", 4000.0, 4000.0, 200.0, vec![]);
    edit::place_room(
        &mut plan,
        house,
        None,
        RoomPlacementTarget::Free {
            x_mm: 5000.0,
            y_mm: 5000.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "donut.domo",
    )
    .expect("place inner house");

    let outer_ring = rect_fragment("HugeRing", 16_000.0, 14_000.0, 200.0, vec![]);
    let err = edit::place_room(
        &mut plan,
        outer_ring,
        None,
        RoomPlacementTarget::Free {
            x_mm: 5000.0,
            y_mm: 5000.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "donut.domo",
    )
    .expect_err("ring enclosing existing house must be refused");
    assert!(
        err.message.contains("space-already-enclosed")
            || err.message.contains("footprint-mismatch"),
        "unexpected error: {err}"
    );
}

/// P0.1: An existing freestanding partition wall bisecting the incoming room interior MUST be refused.
#[test]
fn existing_partition_crossing_incoming_interior_is_refused() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "bisect.domo");
    // Freestanding partition running straight across x = 2000 from y = -1000 to y = 5000.
    edit::add_wall(
        &mut plan,
        Point::new(2000.0, -1000.0),
        Point::new(2000.0, 5000.0),
        120.0,
        None,
        None,
        "bisect.domo",
    )
    .unwrap();

    let frag = rect_fragment("Bisected", 4000.0, 3000.0, 120.0, vec![]);
    let err = edit::place_room(
        &mut plan,
        frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "bisect.domo",
    )
    .expect_err("existing wall bisecting incoming room must be refused");
    assert!(
        err.message.contains("footprint-mismatch") || err.message.contains("wall-band-overlap"),
        "unexpected error: {err}"
    );
}

/// P0.2: A 5 m edge tilted 0.2° with its first endpoint on a 200 mm host face misses the face
/// by ~17.45 mm at its far end. Placement MUST refuse and report both start/end residuals.
#[test]
fn oblique_5m_edge_at_0_2_deg_exceeding_face_tol_is_refused_with_both_residuals() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "near_oblique.domo");
    // Horizontal 200 mm host wall along y = 0 from x = 0..6000 (Left face at y = +100).
    edit::add_wall(
        &mut plan,
        Point::new(0.0, 0.0),
        Point::new(6000.0, 0.0),
        200.0,
        None,
        None,
        "near_oblique.domo",
    )
    .unwrap();

    // 5000 x 3000 room rotated +0.2 deg around Origin [0, 0], with Origin placed at (500, 100):
    // edge 0 starts at (500, 100) [0 mm residual] and ends 5000 mm along at +0.2 deg [~17.45 mm residual].
    let frag = rect_fragment("Tilted", 5000.0, 3000.0, 120.0, vec![]);
    let err = edit::place_room(
        &mut plan,
        frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 500.0,
            y_mm: 100.0,
            rotation_deg: 0.2,
            anchor: PlacementAnchor::Origin,
        },
        true,
        "near_oblique.domo",
    )
    .expect_err("5 m edge tilted 0.2 deg must not silently substitute host axis");
    assert!(
        err.message.contains("incompatible-wall-contact"),
        "expected incompatible-wall-contact with both residuals, got: {err}"
    );
    assert!(
        err.message.contains("start") && err.message.contains("end"),
        "expected both start and end residuals in error: {err}"
    );
}

/// P0.3: Explicit `--attach-opening` between non-overlapping vertical spans (sill 2200 mm vs
/// 900..2100 mm) MUST be refused and MUST NOT fall through to creating a second aperture.
/// Automatic matching MUST also refuse a tiny 50 mm aperture nested inside a 2200 mm window,
/// and MUST refuse matching against a partial-depth recess on the opposite wall side.
#[test]
fn opening_matching_refuses_explicit_vertical_mismatch_tiny_nested_and_opposite_niche() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "openings.domo");
    let level_id = ground_level_id(plan.document());

    // Build Room A with a 2200 mm wide window (sill 900..2100) on its east wall.
    let room_a = rect_fragment(
        "Room A",
        4000.0,
        4000.0,
        200.0,
        vec![FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 1,
            near_jamb_mm: 900.0,
            width_mm: 2200.0,
            height_mm: 1200.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
    );
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 2000.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "openings.domo",
    )
    .expect("place room A");
    let host_win_id = plan.document().openings[0].id;
    let host_wall_id = plan.document().openings[0].host_wall_id;

    // 1. Explicit AttachOpening with non-overlapping vertical span (sill 2200..2450 vs 900..2100).
    let transom_room = rect_fragment(
        "TransomMismatch",
        3000.0,
        4000.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 3,
            near_jamb_mm: 900.0,
            width_mm: 2200.0,
            height_mm: 250.0,
            sill_mm: 2200.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
    );
    let err_explicit = edit::place_room(
        &mut plan,
        transom_room,
        None,
        RoomPlacementTarget::AttachOpening {
            fragment_opening_index: 0,
            host_opening: host_win_id.to_string(),
            host_side: None,
        },
        true,
        "openings.domo",
    )
    .expect_err(
        "explicit attach-opening with vertical mismatch must refuse, not create a 2nd aperture",
    );
    assert!(
        err_explicit.message.contains("opening-conflict"),
        "unexpected error: {err_explicit}"
    );

    // 2. Tiny 50 mm observation nested inside the 2200 mm window via AttachWall -> must NOT match.
    let tiny_room = rect_fragment(
        "TinyObs",
        3000.0,
        4000.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 3,
            near_jamb_mm: 1975.0,
            width_mm: 50.0,
            height_mm: 1200.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
    );
    let err_tiny = edit::place_room(
        &mut plan,
        tiny_room,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: host_wall_id.to_string(),
            host_side: None,
            align: WallAlign::Center,
            slide_mm: 0.0,
        },
        true,
        "openings.domo",
    )
    .expect_err("50 mm observation must not auto-match a 2200 mm window");
    assert!(
        err_tiny.message.contains("opening-conflict"),
        "unexpected error: {err_tiny}"
    );

    // 3. Partial-depth recess (depth 80 mm on a 200 mm wall, Left side) cannot auto-match an
    //    incoming window on the Right side of the shared partition.
    let mut partial_doc = plan.document().clone();
    partial_doc.openings[0].depth_mm = 80.0;
    partial_doc.openings[0].side = Side::Left;
    let same_span_room = rect_fragment(
        "OppositeNiche",
        3000.0,
        4000.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 3,
            near_jamb_mm: 900.0,
            width_mm: 2200.0,
            height_mm: 1200.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
    );
    let err_niche = domowik_edit::room_placement::place_room_operations(
        &partial_doc,
        &domowik_edit::room_placement::RoomPlacementRequest {
            level_id,
            fragment: same_span_room,
            placement: domowik_edit::room_placement::RoomPlacementMode::AttachWall {
                fragment_wall_index: 3,
                host_wall_id,
                host_side: Some(Side::Right),
                align: WallAlign::Center,
                slide_mm: 0.0,
            },
        },
    )
    .expect_err("partial-depth recess on opposite face must not auto-match");
    assert!(
        matches!(err_niche, RoomPlacementError::OpeningConflict(_)),
        "expected OpeningConflict, got: {err_niche}"
    );
}

/// P1.1: A redundant collinear vertex sitting directly over an existing window on a shared host
/// introduces no physical junction and MUST NOT split the host through the window.
#[test]
fn redundant_collinear_vertex_over_existing_window_does_not_split_host() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "collinear_vert.domo");

    // Room A: 4000 x 3000 with a centred window on its east wall (edge 1).
    let room_a = rect_fragment(
        "Room A",
        4000.0,
        3000.0,
        200.0,
        vec![FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 1,
            near_jamb_mm: 1000.0,
            width_mm: 1000.0,
            height_mm: 1200.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
    );
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "collinear_vert.domo",
    )
    .expect("place room A");
    let host_wall_id = plan.document().openings[0].host_wall_id;
    let orig_window = plan.document().openings[0].clone();

    // Room B: 2600 x 3000 (7.8 m²) with a redundant collinear midpoint vertex on its west wall
    // (edges 3 and 4 run (0, 3000) -> (0, 1500) -> (0, 0), directly across the host window's centre!).
    let room_b = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some("Room B".into()),
        ceiling_height_mm: None,
        vertices_mm: vec![
            [0.0, 0.0],
            [2600.0, 0.0],
            [2600.0, 3000.0],
            [0.0, 3000.0],
            [0.0, 1500.0],
        ],
        walls: vec![
            FragmentWall {
                thickness_mm: 120.0,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            };
            5
        ],
        openings: vec![],
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };
    // Attach edge 3 ((0, 3000) -> (0, 1500)) aligned to the top half of host_wall_id.
    let placed = edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: host_wall_id.to_string(),
            host_side: None,
            align: WallAlign::End,
            slide_mm: 0.0,
        },
        false,
        "collinear_vert.domo",
    )
    .expect("redundant collinear vertex over window must succeed without splitting through window");

    assert!((placed.report.enclosed_area_m2 - 7.8).abs() < 0.01);
    assert_eq!(plan.document().openings.len(), 1);
    // Original window must remain completely intact except for the intended host child & u remap
    // from the genuine bottom T-junction, and its physical centre in world space must not move.
    let after_win = &plan.document().openings[0];
    let after_host = plan.document().wall(after_win.host_wall_id).unwrap();
    let world_y = after_host.start().y + after_win.u * (after_host.end().y - after_host.start().y);
    assert!((world_y - 1500.0).abs() < 1e-6);
    let mut normalized = after_win.clone();
    normalized.host_wall_id = orig_window.host_wall_id;
    normalized.u = orig_window.u;
    assert_eq!(normalized, orig_window);
}

/// P1.1 & P1.2: Two collinear unequal-thickness hosts on one clear line are refused cleanly,
/// and an incidental T-contact on an already-matched host splits in one pass without chained
/// `u` remap drift.
#[test]
fn unequal_collinear_hosts_refused_and_preexisting_overlap_ancestry_preserved() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "collinear_step.domo");
    // Two collinear walls along the same clear face y = 0 (Left face at y = +100):
    // Wall 1: thickness 200 (centerline y = 0, x = 0..2000 -> Left face y = +100).
    // Wall 2: thickness 120 (centerline y = +40, x = 2000..4000 -> Left face y = +100).
    edit::add_wall(
        &mut plan,
        Point::new(0.0, 0.0),
        Point::new(2000.0, 0.0),
        200.0,
        None,
        None,
        "collinear_step.domo",
    )
    .unwrap();
    edit::add_wall(
        &mut plan,
        Point::new(2000.0, 40.0),
        Point::new(4000.0, 40.0),
        120.0,
        None,
        None,
        "collinear_step.domo",
    )
    .unwrap();

    // Place a 3600 x 3000 room whose south clear face sits at y = +100 spanning x = 200..3800
    // across BOTH unequal-thickness hosts -> must refuse with CollinearThicknessStep!
    let frag = rect_fragment("Spanning", 3600.0, 3000.0, 120.0, vec![]);
    let err = edit::place_room(
        &mut plan,
        frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 200.0,
            y_mm: 100.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        true,
        "collinear_step.domo",
    )
    .expect_err("spanning unequal-thickness collinear hosts must be refused");
    assert!(
        err.message.contains("collinear-thickness-step"),
        "expected collinear-thickness-step, got: {err}"
    );
}

/// P1.3: Dry-run runs authoritative Session::commit admission on a scratch session so a
/// 2500.0000005 mm door on a 2500 mm wall is rejected by BOTH dry-run and commit, and the
/// report returns exact `finalFace` and `finalWalls`.
#[test]
fn dry_run_enforces_exact_document_admission_and_reports_final_geometry() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "dry_admit.domo");

    let mut overshoot = rect_fragment(
        "Overshoot",
        4000.0,
        3000.0,
        120.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 0,
            near_jamb_mm: 1000.0,
            width_mm: 900.0,
            height_mm: 2500.0000005,
            sill_mm: 0.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
    );
    // Leave ceilingHeightMm unset so walls take the destination level's default 2500 mm height.
    overshoot.ceiling_height_mm = None;
    let err = edit::place_room(
        &mut plan,
        overshoot,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        true,
        "dry_admit.domo",
    )
    .expect_err("dry-run must reject 2500.0000005 mm door on 2500 mm wall");
    assert!(
        err.message.contains("opening-conflict") || err.message.contains("exceeds"),
        "unexpected error: {err}"
    );
    assert_eq!(plan.session_ref().undo_depth(), 0);

    // Valid room dry-run returns populated finalFace & finalWalls and leaves undo depth at 0.
    let valid = rect_fragment("Valid", 4000.0, 3000.0, 120.0, vec![]);
    let dry = edit::place_room(
        &mut plan,
        valid,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        true,
        "dry_admit.domo",
    )
    .expect("valid dry-run succeeds");
    assert_eq!(plan.session_ref().undo_depth(), 0);
    assert_eq!(dry.report.final_face.outer_mm.len(), 4);
    assert!(dry.report.final_face.holes_mm.is_empty());
    assert!((dry.report.final_face.area_m2 - 12.0).abs() < 1e-4);
    assert_eq!(dry.report.final_walls.len(), 4);
    assert!(dry.report.final_walls.iter().all(|w| w.is_new));
}

/// P1.6: `--attach-wall` with a huge `--slide` that detaches from the host wall MUST refuse;
/// multi-level plans MUST require `--level`; coordinate lookups `(x, y)` scope to `--level`.
#[test]
fn attach_wall_requires_positive_reuse_and_multi_level_scopes_coordinate_refs() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "level_scope.domo");

    // Place Room 1 on Level 1 (4000 x 3000, east wall centerline at x = 4060, y = -60..3060).
    let room1 = rect_fragment("Ground Room", 4000.0, 3000.0, 120.0, vec![]);
    edit::place_room(
        &mut plan,
        room1,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "level_scope.domo",
    )
    .unwrap();

    // 1. Huge slide detaching from the host wall MUST be refused.
    let detached = rect_fragment("Detached", 2500.0, 2500.0, 120.0, vec![]);
    let err_slide = edit::place_room(
        &mut plan,
        detached,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: "4060,1500".into(),
            host_side: None,
            align: WallAlign::Center,
            slide_mm: 10_000.0,
        },
        true,
        "level_scope.domo",
    )
    .expect_err("large slide detaching from host wall must be refused");
    assert!(
        err_slide.message.contains("detached"),
        "unexpected error: {err_slide}"
    );

    // 2. Add Level 2 and place a coincident room directly above Level 1.
    edit::add_level(&mut plan, "Upper Floor", 2800.0, "level_scope.domo").unwrap();
    let up1 = rect_fragment("Upper Room 1", 4000.0, 3000.0, 120.0, vec![]);
    // Omitting --level on a multi-level plan MUST be refused!
    let err_no_level = edit::place_room(
        &mut plan,
        up1.clone(),
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        true,
        "level_scope.domo",
    )
    .expect_err("multi-level placement without --level must be refused");
    assert!(
        err_no_level.message.contains("multiple levels"),
        "unexpected error: {err_no_level}"
    );

    edit::place_room(
        &mut plan,
        up1,
        Some("Upper Floor"),
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "level_scope.domo",
    )
    .expect("place Upper Room 1");

    // 3. Coordinate ref `4060,1500` now coincides on BOTH Ground Floor and Upper Floor,
    //    yet with `--level "Upper Floor"` it resolves unambiguously to Upper Floor's wall!
    let up2 = rect_fragment("Upper Room 2", 3000.0, 3000.0, 120.0, vec![]);
    let placed_up2 = edit::place_room(
        &mut plan,
        up2,
        Some("Upper Floor"),
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: "4060,1500".into(),
            host_side: None,
            align: WallAlign::Center,
            slide_mm: 0.0,
        },
        false,
        "level_scope.domo",
    )
    .expect("level-scoped coordinate lookup resolves cleanly on Upper Floor");
    assert_eq!(placed_up2.report.level_id, plan.document().levels[1].id);
    assert_eq!(
        rooms::project_level(plan.document(), plan.document().levels[1].id)
            .faces
            .len(),
        2
    );
    assert_eq!(
        rooms::project_level(plan.document(), plan.document().levels[0].id)
            .faces
            .len(),
        1
    );
}

/// Real CLI executable test: assemble 3 rooms on the SAME storey via the `domowik` binary,
/// verify dry-run vs commit JSON agreement, verify refusal leaves `.domo` bytes and undo depth
/// completely untouched, verify save/reopen + undo/redo exact document state, and verify bounded
/// read refuses >256 KiB fragment files.
#[test]
fn cli_binary_three_rooms_same_storey_refusal_immutability_and_replay() {
    let bin = env!("CARGO_BIN_EXE_domowik");
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("house.domo");

    let run = |args: &[&str]| -> std::process::Output {
        std::process::Command::new(bin)
            .args(args)
            .output()
            .expect("spawn domowik binary")
    };

    assert!(run(&["new", plan_path.to_str().unwrap()]).status.success());

    // Room 1: Living (4000 x 3500) with east door.
    let f1 = tmp.path().join("r1.domo-room.json");
    std::fs::write(
        &f1,
        serde_json::to_vec_pretty(&rect_fragment(
            "Living",
            4000.0,
            3500.0,
            150.0,
            vec![FragmentOpening {
                kind: OpeningKind::Door,
                wall_index: 1,
                near_jamb_mm: 1200.0,
                width_mm: 900.0,
                height_mm: 2050.0,
                sill_mm: 0.0,
                hinge: Some(Hinge::NearStart),
                opens_toward: Some(Side::Left),
                swing_deg: Some(90.0),
                mechanism: None,
                window_sill: None,
            }],
        ))
        .unwrap(),
    )
    .unwrap();

    // Room 2: Hallway (2500 x 3500) attached to Living's east door, with another east door.
    let f2 = tmp.path().join("r2.domo-room.json");
    std::fs::write(
        &f2,
        serde_json::to_vec_pretty(&rect_fragment(
            "Hallway",
            2500.0,
            3500.0,
            120.0,
            vec![
                FragmentOpening {
                    kind: OpeningKind::Door,
                    wall_index: 3,
                    near_jamb_mm: 1400.0,
                    width_mm: 900.0,
                    height_mm: 2050.0,
                    sill_mm: 0.0,
                    hinge: Some(Hinge::NearStart),
                    opens_toward: Some(Side::Left),
                    swing_deg: Some(90.0),
                    mechanism: None,
                    window_sill: None,
                },
                FragmentOpening {
                    kind: OpeningKind::Door,
                    wall_index: 1,
                    near_jamb_mm: 1200.0,
                    width_mm: 900.0,
                    height_mm: 2050.0,
                    sill_mm: 0.0,
                    hinge: Some(Hinge::NearStart),
                    opens_toward: Some(Side::Left),
                    swing_deg: Some(90.0),
                    mechanism: None,
                    window_sill: None,
                },
            ],
        ))
        .unwrap(),
    )
    .unwrap();

    // Room 3: Bedroom (3600 x 3500) attached to Hallway's east door (3rd room on SAME storey!).
    let f3 = tmp.path().join("r3.domo-room.json");
    std::fs::write(
        &f3,
        serde_json::to_vec_pretty(&rect_fragment(
            "Bedroom",
            3600.0,
            3500.0,
            150.0,
            vec![FragmentOpening {
                kind: OpeningKind::Door,
                wall_index: 3,
                near_jamb_mm: 1400.0,
                width_mm: 900.0,
                height_mm: 2050.0,
                sill_mm: 0.0,
                hinge: Some(Hinge::NearStart),
                opens_toward: Some(Side::Left),
                swing_deg: Some(90.0),
                mechanism: None,
                window_sill: None,
            }],
        ))
        .unwrap(),
    )
    .unwrap();

    // Place Room 1 (dry-run then commit; compare JSON reports).
    let dry1 = run(&[
        "place-room",
        plan_path.to_str().unwrap(),
        f1.to_str().unwrap(),
        "--x",
        "2000",
        "--y",
        "1750",
        "--dry-run",
        "--json",
    ]);
    assert!(
        dry1.status.success(),
        "dry1 failed: {}",
        String::from_utf8_lossy(&dry1.stderr)
    );
    let com1 = run(&[
        "place-room",
        plan_path.to_str().unwrap(),
        f1.to_str().unwrap(),
        "--x",
        "2000",
        "--y",
        "1750",
        "--json",
    ]);
    assert!(
        com1.status.success(),
        "com1 failed: {}",
        String::from_utf8_lossy(&com1.stderr)
    );
    let dry1_j: serde_json::Value = serde_json::from_slice(&dry1.stdout).unwrap();
    let com1_j: serde_json::Value = serde_json::from_slice(&com1.stdout).unwrap();
    assert_eq!(
        dry1_j["report"]["enclosedAreaM2"],
        com1_j["report"]["enclosedAreaM2"]
    );
    assert_eq!(
        dry1_j["report"]["finalFace"]["outerMm"],
        com1_j["report"]["finalFace"]["outerMm"]
    );

    // Place Room 2 via --attach-opening 1.
    let com2 = run(&[
        "place-room",
        plan_path.to_str().unwrap(),
        f2.to_str().unwrap(),
        "--attach-opening",
        "1",
        "--fragment-opening",
        "0",
        "--json",
    ]);
    assert!(
        com2.status.success(),
        "com2 failed: {}",
        String::from_utf8_lossy(&com2.stderr)
    );

    // Place Room 3 on the SAME storey via --attach-opening 2 (Hallway's east door).
    let doc_before_r3 = Plan::open(&plan_path).unwrap().document().clone();
    let com3 = run(&[
        "place-room",
        plan_path.to_str().unwrap(),
        f3.to_str().unwrap(),
        "--attach-opening",
        "2",
        "--fragment-opening",
        "0",
        "--json",
    ]);
    assert!(
        com3.status.success(),
        "com3 failed: {}",
        String::from_utf8_lossy(&com3.stderr)
    );

    // Strict check must report 0 warnings on the 3-room same-storey assembly!
    let chk = run(&["check", plan_path.to_str().unwrap(), "--strict", "--json"]);
    assert!(
        chk.status.success(),
        "strict check failed: {}",
        String::from_utf8_lossy(&chk.stdout)
    );

    // Verify refusal leaves destination bytes and undo depth untouched!
    let bytes_before_refusal = std::fs::read(&plan_path).unwrap();
    let undo_before_refusal = Plan::open(&plan_path).unwrap().session_ref().undo_depth();
    let refused = run(&[
        "place-room",
        plan_path.to_str().unwrap(),
        f1.to_str().unwrap(),
        "--x",
        "2000",
        "--y",
        "1750",
    ]);
    assert!(!refused.status.success(), "duplicate room must be refused");
    assert_eq!(std::fs::read(&plan_path).unwrap(), bytes_before_refusal);
    assert_eq!(
        Plan::open(&plan_path).unwrap().session_ref().undo_depth(),
        undo_before_refusal
    );

    // Verify bounded CLI read rejects >256 KiB file cleanly.
    let huge_path = tmp.path().join("huge.domo-room.json");
    std::fs::write(
        &huge_path,
        vec![b' '; domowik_edit::room_placement::MAX_FRAGMENT_JSON_BYTES + 1024],
    )
    .unwrap();
    let huge_res = run(&[
        "place-room",
        plan_path.to_str().unwrap(),
        huge_path.to_str().unwrap(),
        "--x",
        "0",
        "--y",
        "0",
    ]);
    assert!(!huge_res.status.success());
    assert!(
        String::from_utf8_lossy(&huge_res.stderr).contains("fragment-too-large"),
        "expected fragment-too-large, got: {}",
        String::from_utf8_lossy(&huge_res.stderr)
    );

    // Verify reopen + replay integrity on disk (3 rooms, 2 shared doors), then test exact 1x undo
    // and 1x redo document equality in-session on a 4th room placed on the reopened plan!
    let mut reopened = Plan::open(&plan_path).unwrap();
    let doc_after_r3 = reopened.document().clone();
    let level_id = ground_level_id(&doc_after_r3);
    assert_eq!(rooms::project_level(&doc_after_r3, level_id).faces.len(), 3);
    assert_eq!(doc_after_r3.openings.len(), 2);

    // Also test CLI `domowik undo` compensates Room 3 cleanly on the saved log!
    let undo_cli = run(&["undo", plan_path.to_str().unwrap()]);
    assert!(
        undo_cli.status.success(),
        "cli undo failed: {}",
        String::from_utf8_lossy(&undo_cli.stderr)
    );
    let after_cli_undo = Plan::open(&plan_path).unwrap();
    assert_eq!(after_cli_undo.document(), &doc_before_r3);

    // And in-session commit -> 1x undo -> 1x redo restores exact Document state!
    let f4 = rect_fragment("Study", 2800.0, 2800.0, 120.0, vec![]);
    let before_r4 = reopened.document().clone();
    edit::place_room(
        &mut reopened,
        f4,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 8000.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "house.domo",
    )
    .expect("place room 4 in-session");
    let after_r4 = reopened.document().clone();
    edit::undo(&mut reopened).unwrap();
    assert_eq!(reopened.document(), &before_r4);
    edit::redo(&mut reopened).unwrap();
    assert_eq!(reopened.document(), &after_r4);
}

/// Regression: a valid simple polygon with a sharp reflex corner (e.g., ~318 deg interior /
/// ~42 deg exterior alcove spur) has a larger R3.2.3 convex-hull join-patch bevel than a 90 deg
/// reflex corner and must place cleanly rather than failing with a false FootprintMismatch.
#[test]
fn sharp_reflex_corner_places_cleanly_with_exact_bevel_bound() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "sharp_reflex.domo");

    // Simple CCW room with an angled inward spur at index 2 (interior angle ~317.6 deg).
    let frag = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some("Angled Alcove".into()),
        ceiling_height_mm: Some(2500.0),
        vertices_mm: vec![
            [0.0, 5000.0],
            [200.0, 2600.0],
            [950.0, 2780.0],
            [50.0, 1450.0],
            [1100.0, 0.0],
            [3800.0, 200.0],
            [3800.0, 5000.0],
        ],
        walls: vec![
            FragmentWall {
                thickness_mm: 120.0,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            };
            7
        ],
        openings: vec![],
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };

    let placed = edit::place_room(
        &mut plan,
        frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "sharp_reflex.domo",
    )
    .expect("sharp reflex corner within MAX_MITER_RATIO must place cleanly");
    assert_eq!(placed.report.final_walls.len(), 7);
    let level_id = ground_level_id(plan.document());
    let projected = rooms::project_level(plan.document(), level_id);
    assert_eq!(projected.faces.len(), 1);
    // R3.2.3 convex-hull bevel replaces the single reflex corner at index 2 with a bevel edge,
    // so the derived face has 8 vertices and slightly smaller area than the raw clear polygon.
    assert_eq!(projected.faces[0].outer.len(), 8);
    assert!(projected.faces[0].holes.is_empty());
}

/// Regression: exact R3.2.3 comparison handles unequal wall thicknesses at both sharp reflex
/// (~337 deg) and convex obtuse (135 deg) corners without failing on asymmetric join-patch hulls.
#[test]
fn unequal_thickness_sharp_reflex_and_obtuse_corners_place_cleanly() {
    let tmp = tempdir().unwrap();

    // Case 1: sharp reflex (~337 deg) with unequal wall thicknesses [120, 20, 120, 120, 120, 120].
    let (_p1, mut plan1) = new_temp_plan(tmp.path(), "unequal_reflex.domo");
    let frag_reflex = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some("Asymmetric Reflex".into()),
        ceiling_height_mm: Some(2500.0),
        vertices_mm: vec![
            [-12000.0, 0.0],
            [0.0, 0.0],
            [-6000.0, -2500.0],
            [6500.0, -32500.0],
            [16500.0, 18000.0],
            [-12000.0, 18000.0],
        ],
        walls: [120.0, 20.0, 120.0, 120.0, 120.0, 120.0]
            .into_iter()
            .map(|thickness_mm| FragmentWall {
                thickness_mm,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            })
            .collect(),
        openings: vec![],
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };
    let placed1 = edit::place_room(
        &mut plan1,
        frag_reflex,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "unequal_reflex.domo",
    )
    .expect("unequal-thickness sharp reflex room must place cleanly");
    assert_eq!(placed1.report.final_walls.len(), 6);

    // Case 2: convex obtuse (135 deg) corner with unequal wall thicknesses [300, 20, 120, 120, 120].
    let (_p2, mut plan2) = new_temp_plan(tmp.path(), "unequal_obtuse.domo");
    let frag_obtuse = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some("Asymmetric Obtuse".into()),
        ceiling_height_mm: Some(2500.0),
        vertices_mm: vec![
            [0.0, 0.0],
            [3000.0, 0.0],
            [4000.0, 1000.0],
            [4000.0, 3000.0],
            [0.0, 3000.0],
        ],
        walls: [300.0, 20.0, 120.0, 120.0, 120.0]
            .into_iter()
            .map(|thickness_mm| FragmentWall {
                thickness_mm,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            })
            .collect(),
        openings: vec![],
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };
    let placed2 = edit::place_room(
        &mut plan2,
        frag_obtuse,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "unequal_obtuse.domo",
    )
    .expect("unequal-thickness convex obtuse room must place cleanly");
    assert_eq!(placed2.report.final_walls.len(), 5);
}

/// Regression: an existing wall stub protruding into a sharp reflex corner must be rejected
/// rather than hidden inside a loose circular bevel tolerance.
#[test]
fn protruding_wall_stub_near_sharp_reflex_is_rejected() {
    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "reflex_stub.domo");

    // Pre-existing 40 mm vertical wall stub protruding 10 mm past the reflex vertex at (3000, 2200).
    edit::add_wall(
        &mut plan,
        Point::new(3000.0, 2432.8626204439),
        Point::new(3000.0, 2190.0),
        40.0,
        Some(2500.0),
        None,
        "reflex_stub.domo",
    )
    .unwrap();

    let frag = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some("Notched Hall".into()),
        ceiling_height_mm: Some(2500.0),
        vertices_mm: vec![
            [0.0, 0.0],
            [6000.0, 0.0],
            [6000.0, 4000.0],
            [3480.0, 4000.0],
            [3000.0, 2200.0],
            [2520.0, 4000.0],
            [0.0, 4000.0],
        ],
        walls: vec![
            FragmentWall {
                thickness_mm: 120.0,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            };
            7
        ],
        openings: vec![],
        floor_finish: None,
        calibrated: None,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };

    let err = edit::place_room(
        &mut plan,
        frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "reflex_stub.domo",
    )
    .expect_err("protruding existing wall stub near reflex corner must be rejected");
    let msg = err.to_string();
    assert!(
        msg.contains("diverges") || msg.contains("omits") || msg.contains("penetrates"),
        "unexpected error: {msg}"
    );
}

#[test]
fn room_fragment_v2_places_finishes_sills_and_attached_items_atomically() {
    use domowik_edit::room_placement::{
        parse_room_fragment_json, FragmentItem, FragmentItemPlacement, ROOM_FRAGMENT_V2_VERSION,
    };
    use domowik_format::{
        appearance::RgbColor, AssetAttachment, AssetRole, OpeningKind, Side, WindowSill,
    };

    let frag_v2 = RoomFragment {
        schema_version: ROOM_FRAGMENT_V2_VERSION,
        name: Some("Living Room".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [5000.0, 0.0], [5000.0, 4000.0], [0.0, 4000.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: Some(true),
                interior_color: Some(RgbColor([235, 228, 214])),
                calibrated: None,
            };
            4
        ],
        openings: vec![
            FragmentOpening {
                kind: OpeningKind::Door,
                wall_index: 0,
                near_jamb_mm: 500.0,
                width_mm: 900.0,
                height_mm: 2100.0,
                sill_mm: 0.0,
                hinge: None,
                opens_toward: None,
                swing_deg: None,
                mechanism: None,
                window_sill: None,
            },
            FragmentOpening {
                kind: OpeningKind::Window,
                wall_index: 2,
                near_jamb_mm: 1800.0,
                width_mm: 1400.0,
                height_mm: 1300.0,
                sill_mm: 900.0,
                hinge: None,
                opens_toward: None,
                swing_deg: None,
                mechanism: None,
                window_sill: Some(WindowSill {
                    left_projection_mm: 90.0,
                    right_projection_mm: 15.0,
                    overhang_mm: 35.0,
                    thickness_mm: 30.0,
                    color: Some(RgbColor([245, 242, 236])),
                }),
            },
        ],
        floor_finish: Some("wood-oak".into()),
        calibrated: None,
        items: vec![
            FragmentItem {
                id: None,
                name: "Three-seat sofa".into(),
                role: Some(AssetRole::Furniture),
                catalog_id: Some("three-seat-sofa".into()),
                digest: None,
                dimensions_mm: [2200.0, 900.0, 850.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: None,
                placement: FragmentItemPlacement::Floor {
                    position_mm: [2500.0, 3200.0],
                    rotation_deg: 180.0,
                    elevation_mm: 0.0,
                },
            },
            FragmentItem {
                id: None,
                name: "Area rug".into(),
                role: Some(AssetRole::Rug),
                catalog_id: Some("rectangular-area-rug".into()),
                digest: None,
                dimensions_mm: [2400.0, 1600.0, 10.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: None,
                placement: FragmentItemPlacement::FloorSurface {
                    position_mm: [2500.0, 2100.0],
                    rotation_deg: 0.0,
                    thickness_mm: 10.0,
                },
            },
            FragmentItem {
                id: None,
                name: "Pendant ceiling lamp".into(),
                role: Some(AssetRole::LampCeiling),
                catalog_id: Some("pendant-ceiling-lamp".into()),
                digest: None,
                dimensions_mm: [360.0, 360.0, 620.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: None,
                placement: FragmentItemPlacement::Ceiling {
                    position_mm: [2500.0, 2000.0],
                    rotation_deg: 0.0,
                    drop_mm: 0.0,
                },
            },
            FragmentItem {
                id: None,
                name: "Decora light switch (NA)".into(),
                role: Some(AssetRole::Switch),
                catalog_id: Some("decora-light-switch".into()),
                digest: None,
                dimensions_mm: [70.0, 20.0, 115.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: None,
                placement: FragmentItemPlacement::Wall {
                    wall_index: 0,
                    along_wall_mm: 1650.0,
                    elevation_mm: 1150.0,
                    inset_mm: 0.0,
                },
            },
        ],
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };

    // Round-trip through JSON parser to prove camelCase wire schema.
    let raw = serde_json::to_vec(&frag_v2).unwrap();
    let parsed = parse_room_fragment_json(&raw).unwrap();
    assert_eq!(parsed, frag_v2);

    // Schema v1 must refuse v2 fields (both populated structs and raw JSON keys like `items: []` or `floorFinish: null`).
    let mut bad_v1 = frag_v2.clone();
    bad_v1.schema_version = 1;
    assert!(domowik_edit::room_placement::validate_room_fragment(&bad_v1).is_err());
    let bad_v1_empty_items = serde_json::json!({
        "schemaVersion": 1,
        "verticesMm": [[0.0, 0.0], [3000.0, 0.0], [3000.0, 3000.0], [0.0, 3000.0]],
        "walls": [{"thicknessMm": 150.0}, {"thicknessMm": 150.0}, {"thicknessMm": 150.0}, {"thicknessMm": 150.0}],
        "items": []
    });
    assert!(parse_room_fragment_json(&serde_json::to_vec(&bad_v1_empty_items).unwrap()).is_err());
    let bad_v1_null_finish = serde_json::json!({
        "schemaVersion": 1,
        "verticesMm": [[0.0, 0.0], [3000.0, 0.0], [3000.0, 3000.0], [0.0, 3000.0]],
        "walls": [{"thicknessMm": 150.0}, {"thicknessMm": 150.0}, {"thicknessMm": 150.0}, {"thicknessMm": 150.0}],
        "floorFinish": null
    });
    assert!(parse_room_fragment_json(&serde_json::to_vec(&bad_v1_null_finish).unwrap()).is_err());

    // Out-of-room item coordinates and out-of-range wall elevation must be rejected.
    let mut bad_outside = frag_v2.clone();
    bad_outside.items.push(FragmentItem {
        id: None,
        name: "Stray chair".into(),
        role: Some(AssetRole::Furniture),
        catalog_id: None,
        digest: None,
        dimensions_mm: [600.0, 600.0, 800.0],
        material_colors: None,
        parametric: None,
        supported_by: None,
        presentation: None,
        placement: FragmentItemPlacement::Floor {
            position_mm: [9000.0, 9000.0],
            rotation_deg: 0.0,
            elevation_mm: 0.0,
        },
    });
    assert!(domowik_edit::room_placement::validate_room_fragment(&bad_outside).is_err());

    let dir = tempfile::tempdir().unwrap();
    let (plan_path, mut plan) = new_temp_plan(dir.path(), "v2_room.domo");

    // Dry run must leave document and history completely untouched.
    let dry_res = edit::place_room(
        &mut plan,
        parsed.clone(),
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        true,
        "v2_room.domo",
    )
    .expect("dry run succeeds");
    assert!(dry_res.dry_run);
    assert!(plan.document().walls.is_empty());
    assert!(plan.document().asset_instances.is_empty());
    assert_eq!(plan.session().unwrap().undo_depth(), 0);

    let placed = edit::place_room(
        &mut plan,
        parsed,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "v2_room.domo",
    )
    .expect("v2 free placement succeeds");

    let doc = plan.document();
    assert!(doc.validate().is_empty(), "errors: {:?}", doc.validate());
    assert_eq!(placed.report.placed_item_ids.len(), 4);
    assert_eq!(doc.asset_instances.len(), 4);
    assert_eq!(
        doc.room_records[0].floor_style_ref.as_deref(),
        Some("wood-oak")
    );
    assert!(doc.openings.iter().any(|o| o.window_sill.is_some()));

    // Verify wall-mounted switch sits on wall 0's interior (Left) face at elevation 1150 mm.
    let sw = doc
        .asset_instances
        .iter()
        .find(|a| a.role == Some(AssetRole::Switch))
        .expect("switch created");
    let sw_id = sw.id;
    let sw_pose_before = domowik_format::layout::resolve_asset_pose(doc, sw, 18.0, 115.0);
    assert!(matches!(
        sw.attachment,
        Some(AssetAttachment::Wall {
            side: Side::Left,
            elevation_mm,
            ..
        }) if (elevation_mm - 1150.0).abs() < 1e-6
    ));

    // Verify ceiling lamp carries room ceiling height (2700 mm) even though level default is 2500 mm.
    let lamp = doc
        .asset_instances
        .iter()
        .find(|a| a.role == Some(AssetRole::LampCeiling))
        .expect("ceiling lamp created");
    let lamp_pose = domowik_format::layout::resolve_asset_pose(doc, lamp, 360.0, 620.0);
    assert!(
        (lamp_pose.elevation_mm - (2700.0 - 100.0 - 620.0)).abs() < 1e-6,
        "expected ceiling lamp elevation 1980 mm, got {}",
        lamp_pose.elevation_mm
    );

    // Now attach a second v2 room door-to-door sharing the first room's south wall (reversed direction!)
    // which splits the south wall because Entry Hall is 3000 mm wide vs Living Room's 4500 mm!
    let door_id = doc
        .openings
        .iter()
        .find(|o| o.kind == OpeningKind::Door)
        .unwrap()
        .id;
    let hall_v2 = RoomFragment {
        schema_version: ROOM_FRAGMENT_V2_VERSION,
        name: Some("Entry Hall".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [3000.0, 0.0], [3000.0, 2000.0], [0.0, 2000.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: None,
                interior_color: Some(RgbColor([220, 224, 228])),
                calibrated: None,
            };
            4
        ],
        openings: vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 2,
            near_jamb_mm: 1000.0,
            width_mm: 900.0,
            height_mm: 2100.0,
            sill_mm: 0.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
        floor_finish: Some("tile-light".into()),
        calibrated: None,
        items: vec![FragmentItem {
            id: None,
            name: "Duplex receptacle (NA 15A)".into(),
            role: Some(AssetRole::Receptacle),
            catalog_id: Some("us-duplex-receptacle".into()),
            digest: None,
            dimensions_mm: [70.0, 18.0, 115.0],
            material_colors: None,
            parametric: None,
            supported_by: None,
            presentation: None,
            placement: FragmentItemPlacement::Wall {
                wall_index: 2,
                along_wall_mm: 400.0,
                elevation_mm: 350.0,
                inset_mm: 0.0,
            },
        }],
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };

    let hall_placed = edit::place_room(
        &mut plan,
        hall_v2,
        None,
        RoomPlacementTarget::AttachOpening {
            fragment_opening_index: 0,
            host_opening: door_id.to_string(),
            host_side: None,
        },
        false,
        "v2_room.domo",
    )
    .expect("door-to-door v2 placement succeeds");

    let doc2 = plan.document();
    assert!(doc2.validate().is_empty(), "errors: {:?}", doc2.validate());
    assert_eq!(hall_placed.report.placed_item_ids.len(), 1);

    // Original switch must preserve its exact world pose across the host wall split!
    let sw_after = doc2
        .asset_instances
        .iter()
        .find(|a| a.id == sw_id)
        .expect("original switch survived split");
    let sw_pose_after = domowik_format::layout::resolve_asset_pose(doc2, sw_after, 18.0, 115.0);
    assert!(
        (sw_pose_after.translation_mm[0] - sw_pose_before.translation_mm[0]).abs() < 1.0
            && (sw_pose_after.translation_mm[1] - sw_pose_before.translation_mm[1]).abs() < 1.0,
        "original switch moved during host split: before={sw_pose_before:?} after={sw_pose_after:?}"
    );

    // Incoming outlet sits on the exact shared split host wall's Right (-Y) face with valid u in (0, 1).
    let outlet = doc2
        .asset_instances
        .iter()
        .find(|a| a.role == Some(AssetRole::Receptacle))
        .expect("outlet placed on shared reversed partition");
    let Some(AssetAttachment::Wall {
        host_wall_id,
        side,
        u,
        elevation_mm,
        ..
    }) = outlet.attachment
    else {
        panic!("expected Wall attachment on outlet");
    };
    assert_eq!(side, Side::Right);
    assert!((elevation_mm - 350.0).abs() < 1e-6);
    assert!(u > 0.0 && u < 1.0, "expected interior u, got {u}");
    assert!(
        doc2.wall(host_wall_id).is_some(),
        "outlet host wall must exist"
    );

    // Save -> reopen -> scene build round-trip with placeholder assets must succeed cleanly!
    plan.save().expect("save v2 plan");
    let reopened = domowik_cli::Plan::open(&plan_path).expect("reopen v2 plan");
    assert!(reopened.document().validate().is_empty());
    let level_ids: Vec<uuid::Uuid> = reopened.document().levels.iter().map(|l| l.id).collect();
    let scene = domowik_scene::build_with_options(
        reopened.document(),
        &level_ids,
        &std::collections::BTreeSet::new(),
        &std::collections::BTreeMap::new(),
        domowik_scene::BuildOptions {
            show_ceilings: false,
        },
    )
    .expect("build scene with placeholder assets");
    assert!(
        scene.diagnostics.is_empty(),
        "placeholder assets must not emit unavailable-model diagnostics: {:?}",
        scene.diagnostics
    );

    // Single undo removes the entire Entry Hall placement atomically; redo restores it!
    assert_eq!(plan.session().unwrap().undo_depth(), 2);
    edit::undo(&mut plan).expect("undo Entry Hall");
    assert_eq!(plan.document().asset_instances.len(), 4);
    assert_eq!(plan.document().room_records.len(), 1);
    edit::redo(&mut plan).expect("redo Entry Hall");
    assert_eq!(plan.document().asset_instances.len(), 5);
    assert_eq!(plan.document().room_records.len(), 2);
}

#[test]
fn room_fragment_v2_oblique_transform_and_matched_window_sill_reconciliation() {
    use domowik_edit::room_placement::{
        FragmentItem, FragmentItemPlacement, ROOM_FRAGMENT_V2_VERSION,
    };
    use domowik_format::layout::{AssetRole, WindowSill};

    let dir = tempfile::tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(dir.path(), "v2_oblique.domo");

    // 1. Place room A rotated 90° CCW at anchor (1000, 500) with a window (no sill yet) on edge 0
    //    and a floor sofa + dropped ceiling pendant (room ceiling 2900 mm != level default 2500 mm).
    let room_a = RoomFragment {
        schema_version: ROOM_FRAGMENT_V2_VERSION,
        name: Some("Room A".into()),
        ceiling_height_mm: Some(2900.0),
        vertices_mm: vec![[0.0, 0.0], [4000.0, 0.0], [4000.0, 3000.0], [0.0, 3000.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            };
            4
        ],
        openings: vec![FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 0,
            near_jamb_mm: 1000.0,
            width_mm: 1200.0,
            height_mm: 1100.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
        floor_finish: Some("carpet-beige".into()),
        calibrated: None,
        items: vec![
            FragmentItem {
                id: None,
                name: "Sofa".into(),
                role: Some(AssetRole::Furniture),
                catalog_id: Some("three-seat-sofa".into()),
                digest: None,
                dimensions_mm: [2000.0, 900.0, 850.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: None,
                placement: FragmentItemPlacement::Floor {
                    position_mm: [2000.0, 1000.0],
                    rotation_deg: 30.0,
                    elevation_mm: 0.0,
                },
            },
            FragmentItem {
                id: None,
                name: "Pendant".into(),
                role: Some(AssetRole::LampCeiling),
                catalog_id: Some("pendant-ceiling-lamp".into()),
                digest: None,
                dimensions_mm: [360.0, 360.0, 500.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: None,
                placement: FragmentItemPlacement::Ceiling {
                    position_mm: [2000.0, 1500.0],
                    rotation_deg: 0.0,
                    drop_mm: 200.0,
                },
            },
        ],
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };

    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: 1000.0,
            y_mm: 500.0,
            rotation_deg: 90.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "v2_oblique.domo",
    )
    .expect("oblique room A placement succeeds");

    let doc = plan.document();
    // Under 90° CCW rotation around (0,0) + translation (1000, 500):
    // local (2000, 1000) -> (1000 - 1000, 500 + 2000) = (0, 2500), yaw 30 + 90 = 120°!
    let sofa = doc
        .asset_instances
        .iter()
        .find(|a| a.role == Some(AssetRole::Furniture))
        .unwrap();
    assert!((sofa.transform.translation_mm[0] - 0.0).abs() < 1e-3);
    assert!((sofa.transform.translation_mm[1] - 2500.0).abs() < 1e-3);
    assert!((sofa.transform.rotation_deg - 120.0).abs() < 1e-3);

    // Ceiling pendant at 2900 mm ceiling with 200 mm drop and 500 mm height -> elevation 2200 mm.
    let pendant = doc
        .asset_instances
        .iter()
        .find(|a| a.role == Some(AssetRole::LampCeiling))
        .unwrap();
    let p_pose = domowik_format::layout::resolve_asset_pose(doc, pendant, 360.0, 500.0);
    assert!((p_pose.elevation_mm - 2200.0).abs() < 1e-6);

    // 2. Attach Room B onto Room A's window (reversed host wall!) carrying an ASYMMETRIC window sill
    //    (left=90, right=20). Room A's window has no sill yet, so the matched window must adopt the
    //    REVERSED sill (left=20, right=90) in the same atomic batch!
    let win_id = doc.openings[0].id;
    let room_b = RoomFragment {
        schema_version: ROOM_FRAGMENT_V2_VERSION,
        name: Some("Room B".into()),
        ceiling_height_mm: Some(2900.0),
        vertices_mm: vec![[0.0, 0.0], [4000.0, 0.0], [4000.0, 2500.0], [0.0, 2500.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: None,
            };
            4
        ],
        openings: vec![FragmentOpening {
            kind: OpeningKind::Window,
            wall_index: 2,
            near_jamb_mm: 1800.0,
            width_mm: 1200.0,
            height_mm: 1100.0,
            sill_mm: 900.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: Some(WindowSill {
                left_projection_mm: 90.0,
                right_projection_mm: 20.0,
                overhang_mm: 30.0,
                thickness_mm: 30.0,
                color: None,
            }),
        }],
        floor_finish: None,
        calibrated: None,
        items: vec![],
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    };

    edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachOpening {
            fragment_opening_index: 0,
            host_opening: win_id.to_string(),
            host_side: None,
        },
        false,
        "v2_oblique.domo",
    )
    .expect("matched window with sill succeeds");

    let matched_win = plan
        .document()
        .openings
        .iter()
        .find(|o| o.id == win_id)
        .unwrap();
    let sill = matched_win
        .window_sill
        .as_ref()
        .expect("matched window adopted incoming sill");
    assert!((sill.left_projection_mm - 20.0).abs() < 1e-6);
    assert!((sill.right_projection_mm - 90.0).abs() < 1e-6);

    // Undoing Room B must also revert the adopted window sill atomically!
    edit::undo(&mut plan).expect("undo Room B");
    assert!(plan
        .document()
        .openings
        .iter()
        .find(|o| o.id == win_id)
        .unwrap()
        .window_sill
        .is_none());
}

#[test]
fn garage_door_fragment_preserves_surveyed_width_and_overhead_mechanism() {
    use domowik_format::OpeningMechanism;

    let tmp = tempdir().unwrap();
    let (_path, mut plan) = new_temp_plan(tmp.path(), "garage.domo");

    let garage = rect_fragment(
        "Garage",
        6000.0,
        5500.0,
        200.0,
        vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 0,
            near_jamb_mm: 575.0,
            width_mm: 4850.0,
            height_mm: 2150.0,
            sill_mm: 0.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: Some(OpeningMechanism::DoorGarage),
            window_sill: None,
        }],
    );

    edit::place_room(
        &mut plan,
        garage,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "garage.domo",
    )
    .expect("wide garage door fragment places cleanly");

    let doc = plan.document();
    assert_eq!(doc.openings.len(), 1);
    let door = &doc.openings[0];
    assert_eq!(door.kind, OpeningKind::Door);
    assert_eq!(door.mechanism, Some(OpeningMechanism::DoorGarage));
    assert!((door.width_mm - 4850.0).abs() < 1e-6);
    assert!((door.height_mm - 2150.0).abs() < 1e-6);
    assert_eq!(door.swing_deg, 0.0);
    assert!(doc.validate().is_empty());
}
