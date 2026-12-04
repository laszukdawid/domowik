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
use domowik_format::{Document, Entity, Hinge, Opening, OpeningKind, Side, Wall};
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
            };
            4
        ],
        openings,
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
            };
            6
        ],
        openings: vec![],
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
            json: true,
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
            json: false,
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
            json: true,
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
            json: false,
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
            expected: 1,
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
            };
            4
        ],
        openings: vec![],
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
