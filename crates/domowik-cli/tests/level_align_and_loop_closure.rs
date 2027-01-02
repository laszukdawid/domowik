//! Integration tests for WP-2.2 rigid multi-floor alignment (CLI + MCP)
//! and WP-2.3 non-warping loop-closure discrepancy reporting.

use domowik_cli::mcp::{handle_line, McpConfig};
use domowik_cli::{cmd_align_level, cmd_new};
use domowik_commands::edit::{self, RoomPlacementTarget};
use domowik_container::Plan;
use domowik_document::operation::Operation;
use domowik_edit::room_placement::{
    preview_room_placement, CalibrationState, FragmentWall, PlacementAnchor, RoomFragment,
    RoomPlacementMode, RoomPlacementRequest, ROOM_FRAGMENT_VERSION,
};
use domowik_format::{Entity, Level, Point, Wall};
use serde_json::{json, Value};
use tempfile::tempdir;

fn rect_fragment(name: &str, w: f64, h: f64, calibrated: Option<bool>) -> RoomFragment {
    RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some(name.into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: Some(true),
                interior_color: None,
                calibrated,
            };
            4
        ],
        openings: Vec::new(),
        floor_finish: None,
        calibrated,
        items: Vec::new(),
        floor_finish_zones: Vec::new(),
        wall_finish_regions: Vec::new(),
        construction_bodies: Vec::new(),
    }
}

#[test]
fn cli_align_level_dry_run_apply_preserves_lengths_and_updates_elevation() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("two_storey.domo");
    cmd_new(&path, true).expect("create plan");

    let mut plan = Plan::open(&path).expect("open plan");
    let ground_id = plan.document().levels[0].id;
    let ground_name = plan.document().levels[0].name.clone();
    let mut upper = Level::new("Upper");
    upper.elevation_mm = 2700.0;
    let upper_id = upper.id;

    // Ground floor: south wall (0, 0) -> (6000, 0)
    // Upper floor: rotated 90 deg CCW and shifted (+3000, +2500): (3000, 2500) -> (3000, 8500)
    let w_g1 = Wall::new(
        ground_id,
        Point::new(0.0, 0.0),
        Point::new(6000.0, 0.0),
        200.0,
        2500.0,
    );
    let w_u1 = Wall::new(
        upper_id,
        Point::new(3000.0, 2500.0),
        Point::new(3000.0, 8500.0),
        200.0,
        2500.0,
    );
    let w_u2 = Wall::new(
        upper_id,
        Point::new(3000.0, 8500.0),
        Point::new(-1000.0, 8500.0),
        200.0,
        2500.0,
    );
    let u1_id = w_u1.id;
    let u2_id = w_u2.id;

    plan.commit_and_save(vec![
        Operation::create(Entity::Level(upper)),
        Operation::create(Entity::Wall(w_g1)),
        Operation::create(Entity::Wall(w_u1)),
        Operation::create(Entity::Wall(w_u2)),
    ])
    .unwrap();

    // 1. Dry-run JSON preview does not mutate the plan on disk.
    let preview_json = cmd_align_level(
        &path,
        "Upper",
        &ground_name,
        [3000.0, 2500.0],
        [3000.0, 8500.0],
        [0.0, 0.0],
        [6000.0, 0.0],
        Some(2850.0),
        true,
        true,
    )
    .expect("dry-run preview");
    let pv: Value = serde_json::from_str(&preview_json).expect("valid preview json");
    assert_eq!(pv["valid"], true);
    assert!((pv["rotationDeg"].as_f64().unwrap() + 90.0).abs() < 1e-3);
    assert!((pv["appliedElevationMm"].as_f64().unwrap() - 2850.0).abs() < 1e-3);

    let after_dry = Plan::open(&path).unwrap();
    let u1_before = after_dry.document().wall(u1_id).unwrap();
    assert!((u1_before.start().x - 3000.0).abs() < 1e-6);

    // 2. Apply alignment and verify exact rigid alignment & wall length invariance.
    let applied_json = cmd_align_level(
        &path,
        "Upper",
        &ground_name,
        [3000.0, 2500.0],
        [3000.0, 8500.0],
        [0.0, 0.0],
        [6000.0, 0.0],
        Some(2850.0),
        false,
        true,
    )
    .expect("apply alignment");
    let av: Value = serde_json::from_str(&applied_json).expect("valid applied json");
    assert_eq!(av["preview"]["valid"], true);

    let reloaded = Plan::open(&path).unwrap();
    let u1_after = reloaded.document().wall(u1_id).unwrap();
    let u2_after = reloaded.document().wall(u2_id).unwrap();
    assert!(u1_after.start().x.abs() < 1e-4 && u1_after.start().y.abs() < 1e-4);
    assert!((u1_after.end().x - 6000.0).abs() < 1e-4 && u1_after.end().y.abs() < 1e-4);
    // Rigid invariant: wall lengths unchanged to < 1e-6 mm.
    assert!((u1_after.length_mm() - 6000.0).abs() < 1e-6);
    assert!((u2_after.length_mm() - 4000.0).abs() < 1e-6);
    assert!((reloaded.document().level(upper_id).unwrap().elevation_mm - 2850.0).abs() < 1e-6);
}

#[test]
fn mcp_plan_edit_supports_level_align_dry_run_and_commit() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("mcp_align.domo");
    cmd_new(&path, true).unwrap();
    let mut plan = Plan::open(&path).unwrap();
    let g_id = plan.document().levels[0].id;
    let g_name = plan.document().levels[0].name.clone();
    let mut upper = Level::new("Second");
    upper.elevation_mm = 2700.0;
    let u_id = upper.id;
    let wg = Wall::new(
        g_id,
        Point::new(0.0, 0.0),
        Point::new(5000.0, 0.0),
        150.0,
        2500.0,
    );
    let wu = Wall::new(
        u_id,
        Point::new(1000.0, 1000.0),
        Point::new(6000.0, 1000.0),
        150.0,
        2500.0,
    );
    let wu_id = wu.id;
    plan.commit_and_save(vec![
        Operation::create(Entity::Level(upper)),
        Operation::create(Entity::Wall(wg)),
        Operation::create(Entity::Wall(wu)),
    ])
    .unwrap();

    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), None).unwrap();
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "plan_edit",
            "arguments": {
                "path": path.to_string_lossy(),
                "commands": [{
                    "type": "level.align",
                    "movingLevel": "Second",
                    "referenceLevel": g_name,
                    "correspondence": {
                        "kind": "twoPoint",
                        "movingAMm": [1000.0, 1000.0],
                        "movingBMm": [6000.0, 1000.0],
                        "referenceAMm": [0.0, 0.0],
                        "referenceBMm": [5000.0, 0.0]
                    },
                    "dryRun": false
                }]
            }
        }
    });
    let resp = handle_line(&cfg, &serde_json::to_string(&req).unwrap()).expect("response");
    let v = serde_json::to_value(resp).unwrap();
    assert!(v.get("error").is_none(), "MCP error: {v}");
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    let body: Value = serde_json::from_str(text).unwrap();
    assert_eq!(body["steps"][0]["type"], "level.align");
    assert_eq!(body["steps"][0]["result"]["preview"]["valid"], true);

    let reloaded = Plan::open(&path).unwrap();
    let moved = reloaded.document().wall(wu_id).unwrap();
    assert!(moved.start().x.abs() < 1e-4 && moved.start().y.abs() < 1e-4);
    assert!((moved.length_mm() - 5000.0).abs() < 1e-6);
}

#[test]
fn loop_closure_discrepancy_reports_45mm_gap_without_warping_wall_lengths() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("loop_closure.domo");
    cmd_new(&path, true).unwrap();
    let mut plan = Plan::open(&path).unwrap();
    let level_id = plan.document().levels[0].id;

    // Place calibrated Living Room at origin: walls 4000 x 3000 mm clear.
    let living = rect_fragment("Living Room", 4000.0, 3000.0, Some(true));
    edit::place_room(
        &mut plan,
        living,
        None,
        RoomPlacementTarget::Free {
            x_mm: 2000.0,
            y_mm: 1500.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::BboxCenter,
        },
        false,
        "loop_closure.domo",
    )
    .expect("place living");

    // Place estimated Hallway nearby with a 45 mm gap (free pose sits 45 mm east).
    // Living outer east face sits at x = 4000 + 150 = 4150 mm.
    // Hallway width 2000 + 150 thickness = outer half-width 1150 mm -> centre at 4150 + 45 + 1150 = 5345 mm.
    let hallway = rect_fragment("Hallway", 2000.0, 3000.0, Some(false));
    let report = preview_room_placement(
        plan.document(),
        &RoomPlacementRequest {
            level_id,
            fragment: hallway,
            placement: RoomPlacementMode::Free {
                position_mm: [5345.0, 1500.0],
                rotation_deg: 0.0,
                anchor: PlacementAnchor::BboxCenter,
            },
        },
    )
    .expect("preview should succeed");
    assert!(
        !report.loop_closure_discrepancies.is_empty(),
        "expected loop-closure discrepancy for 45 mm gap"
    );
    let d = &report.loop_closure_discrepancies[0];
    assert!(
        (d.gap_mm - 45.0).abs() < 2.0,
        "expected ~45 mm gap, got {}",
        d.gap_mm
    );
    assert_eq!(d.fragment_calibration, CalibrationState::Estimated);
    assert_eq!(d.host_calibration, CalibrationState::Calibrated);
    assert!(d.summary.contains("mm"));
    // Verify Hallway wall lengths were NOT silently stretched or warped!
    assert!((report.enclosed_area_m2 - 6.0).abs() < 0.01);
}

#[test]
fn cli_align_level_dry_run_surfaces_validation_refusal_in_text_and_json() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("legacy_overlap.domo");
    cmd_new(&path, true).expect("create plan");

    let mut plan = Plan::open(&path).expect("open plan");
    let ground_name = plan.document().levels[0].name.clone();
    let mut upper = Level::new("Upper");
    upper.elevation_mm = 2700.0;
    let upper_id = upper.id;

    // Create a legacy plan whose Upper level has two collinear overlapping walls
    // (loaded cleanly, but refused by Session::commit's changed-wall contact guard).
    plan.commit_and_save(vec![Operation::create(Entity::Level(upper))])
        .unwrap();
    let raw_doc = {
        let mut d = plan.document().clone();
        d.walls.push(Wall::new(
            upper_id,
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            150.0,
            2500.0,
        ));
        d.walls.push(Wall::new(
            upper_id,
            Point::new(1000.0, 0.0),
            Point::new(5000.0, 0.0),
            150.0,
            2500.0,
        ));
        d
    };
    let pkg = domowik_container::Package::new(raw_doc);
    domowik_container::write_package(&path, &pkg).unwrap();

    // Text dry-run must return Err(Failure) mentioning the refusal rather than printing a valid preview.
    let text_err = cmd_align_level(
        &path,
        "Upper",
        &ground_name,
        [0.0, 0.0],
        [4000.0, 0.0],
        [500.0, 200.0],
        [4500.0, 200.0],
        None,
        true,
        false,
    )
    .expect_err("text dry-run must fail on invalid alignment");
    assert_eq!(text_err.code(), domowik_cli::exit::FAILURE);

    // JSON dry-run must return Err(Report) with valid: false.
    let json_err = cmd_align_level(
        &path,
        "Upper",
        &ground_name,
        [0.0, 0.0],
        [4000.0, 0.0],
        [500.0, 200.0],
        [4500.0, 200.0],
        None,
        true,
        true,
    )
    .expect_err("json dry-run must fail with report on invalid alignment");
    assert_eq!(json_err.code(), domowik_cli::exit::FAILURE);
    if let domowik_cli::CliError::Report(body) = json_err {
        let parsed: Value = serde_json::from_str(&body).expect("valid json report");
        assert_eq!(parsed["valid"], false);
        assert!(parsed["error"].as_str().is_some());
    } else {
        panic!("expected CliError::Report, got {json_err:?}");
    }
}

#[test]
fn cli_binary_align_level_accepts_space_separated_negative_coordinates_and_elevation() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("signed_cli.domo");
    cmd_new(&path, true).expect("create plan");

    let mut plan = Plan::open(&path).expect("open plan");
    let ground_name = plan.document().levels[0].name.clone();
    let mut basement = Level::new("Basement");
    basement.elevation_mm = -2600.0;
    let basement_id = basement.id;
    let wb = Wall::new(
        basement_id,
        Point::new(-100.0, 0.0),
        Point::new(4900.0, 0.0),
        200.0,
        2400.0,
    );
    plan.commit_and_save(vec![
        Operation::create(Entity::Level(basement)),
        Operation::create(Entity::Wall(wb)),
    ])
    .unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_domowik"))
        .args([
            "align-level",
            path.to_str().unwrap(),
            "--moving",
            "Basement",
            "--reference",
            &ground_name,
            "--moving-a",
            "-100,0",
            "--moving-b",
            "4900,0",
            "--ref-a",
            "0,0",
            "--ref-b",
            "5000,0",
            "--elevation-delta",
            "-2700",
            "--dry-run",
            "--json",
        ])
        .output()
        .expect("run domowik binary");
    assert!(
        output.status.success(),
        "cli failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value =
        serde_json::from_slice(&output.stdout).expect("valid json from align-level");
    assert_eq!(parsed["valid"], true);
    assert!((parsed["dxMm"].as_f64().unwrap() - 100.0).abs() < 1e-4);
    assert!((parsed["appliedElevationMm"].as_f64().unwrap() + 2700.0).abs() < 1e-4);
}
