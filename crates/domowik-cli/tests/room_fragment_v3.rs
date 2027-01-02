//! End-to-end tests for `RoomFragment v3` format, validation, placement
//! (floor finish zones, wall finish regions on new & reversed/reused walls,
//! explicit & ceiling-relative construction bodies, explicit parametric kitchen
//! specs, fragment-local `id` + `supportedBy` topological placement, generic
//! `presentation` hints), `domowik place-room --strict`, `domowik check --strict`,
//! and explicit v3 -> v2 downgrade (`downgrade_to_v2` + `DowngradeReport`).
//!
//! All geometry fixtures here are independently authored synthetic rooms.

use std::path::Path;
use std::process::Command;

use domowik_commands::edit::{self, RoomPlacementTarget};
use domowik_container::Plan;
use domowik_edit::room_placement::{
    parse_room_fragment_json, validate_room_fragment, DowngradeReport, FragmentConstructionBody,
    FragmentFloorFinishZone, FragmentItem, FragmentItemPlacement, FragmentOpening,
    FragmentPresentationHint, FragmentSupportRef, FragmentWall, FragmentWallFinishRegion,
    PlacementAnchor, RoomFragment, RoomPlacementError, WallAlign, ROOM_FRAGMENT_V2_VERSION,
    ROOM_FRAGMENT_V3_VERSION,
};
use domowik_edit::support::set_asset_pose_operations;
use domowik_format::appearance::{MaterialColors, RgbColor};
use domowik_format::finishes::{
    partition_room_floor_finishes, room_floor_finish_zones, wall_finish_regions, FinishPolygon,
    SurfaceFinishPattern, SurfaceFinishSpec, WallFinishRegion,
};
use domowik_format::parametric_kitchen::{
    CountertopCutout, CountertopEdgeProfile, CountertopParams, CutoutKind, KitchenCabinetParams,
    KitchenCabinetVariant, KitchenFrontStyle, KitchenHandleStyle,
};
use domowik_format::{
    AssetAttachment, AssetRole, AutoCount, BodyRole, DetailLevel, OpeningKind, ParametricAsset,
    ParametricKind, RectFootprint, Side, SupportSurface, WindowSill,
};
use domowik_geometry::rooms;
use serde_json::{json, Value};
use tempfile::tempdir;

fn minimal_glb() -> Vec<u8> {
    let bin: Vec<u8> = [[0f32, 0., 0.], [0.28, 0., 0.], [0., 0.32, 0.36]]
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let root = json!({
        "asset": {
            "version": "2.0",
            "copyright": "2026 Synthetic Fixture",
            "extras": {
                "license": "CC0-1.0",
                "author": "Synthetic",
                "credit": "Synthetic coffee maker fixture"
            }
        },
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    let mut text = serde_json::to_vec(&root).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    for v in [
        2u32,
        (28 + text.len() + bin.len()) as u32,
        text.len() as u32,
        0x4e4f534a,
    ] {
        out.extend(v.to_le_bytes());
    }
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004e4942u32.to_le_bytes());
    out.extend(bin);
    out
}

fn run_cli(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_domowik"))
        .args(args)
        .output()
        .expect("run domowik CLI");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn synthetic_v3_kitchen(coffee_digest: Option<String>) -> RoomFragment {
    let base_cabinet = ParametricAsset::kitchen_cabinet(
        KitchenCabinetParams {
            width_mm: 2400.0,
            depth_mm: 600.0,
            height_mm: 860.0,
            variant: KitchenCabinetVariant::Base,
            front_style: KitchenFrontStyle::Shaker,
            door_count: AutoCount::Fixed(4),
            drawer_count: AutoCount::Fixed(2),
            handle_style: KitchenHandleStyle::Bar,
            has_worktop: Some(false),
            detail: DetailLevel::Standard,
            ..Default::default()
        },
        None,
    );
    let upper_cabinet = ParametricAsset::kitchen_cabinet(
        KitchenCabinetParams {
            width_mm: 1200.0,
            depth_mm: 350.0,
            height_mm: 720.0,
            variant: KitchenCabinetVariant::Upper,
            front_style: KitchenFrontStyle::Shaker,
            door_count: AutoCount::Fixed(2),
            drawer_count: AutoCount::Fixed(0),
            handle_style: KitchenHandleStyle::Bar,
            has_worktop: Some(false),
            detail: DetailLevel::Standard,
            ..Default::default()
        },
        None,
    );
    let countertop = ParametricAsset::countertop(
        CountertopParams {
            width_mm: 2400.0,
            depth_mm: 620.0,
            thickness_mm: 40.0,
            outline_mm: None,
            edge_profile: CountertopEdgeProfile::Beveled,
            cutouts: vec![CountertopCutout {
                kind: CutoutKind::Sink,
                center_x_mm: -450.0,
                center_y_mm: 0.0,
                width_mm: 540.0,
                depth_mm: 420.0,
                corner_radius_mm: 20.0,
            }],
            detail: DetailLevel::Standard,
        },
        None,
    );

    let mut coffee_colors = MaterialColors::new();
    coffee_colors.insert("default".into(), RgbColor([42, 46, 52]));

    RoomFragment {
        schema_version: ROOM_FRAGMENT_V3_VERSION,
        name: Some("Chef Kitchen".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [4600.0, 0.0], [4600.0, 3600.0], [0.0, 3600.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: Some(true),
                interior_color: Some(RgbColor([245, 241, 234])),
                calibrated: Some(true),
            };
            4
        ],
        openings: vec![
            FragmentOpening {
                kind: OpeningKind::Door,
                wall_index: 2,
                near_jamb_mm: 600.0,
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
                wall_index: 1,
                near_jamb_mm: 1100.0,
                width_mm: 1400.0,
                height_mm: 1200.0,
                sill_mm: 950.0,
                hinge: None,
                opens_toward: None,
                swing_deg: None,
                mechanism: None,
                window_sill: Some(WindowSill::standard()),
            },
        ],
        floor_finish: Some("wood-walnut".into()),
        calibrated: Some(true),
        floor_finish_zones: vec![FragmentFloorFinishZone {
            vertices_mm: vec![[0.0, 0.0], [4600.0, 0.0], [4600.0, 1500.0], [0.0, 1500.0]],
            finish: SurfaceFinishSpec {
                pattern: SurfaceFinishPattern::CeramicTile,
                base_color: "#DCD8CE".into(),
                module_mm: Some([600.0, 600.0]),
                grout_mm: Some(3.0),
                grout_color: Some("#B8B4AA".into()),
                rotation_deg: 0.0,
                roughness: Some(0.32),
                seed: 0,
                palette: Vec::new(),
            },
        }],
        wall_finish_regions: vec![FragmentWallFinishRegion {
            wall_index: 0,
            side: Side::Left,
            start_mm: 600.0,
            end_mm: 3000.0,
            bottom_mm: 900.0,
            top_mm: 1500.0,
            finish: SurfaceFinishSpec {
                pattern: SurfaceFinishPattern::MosaicLinear,
                base_color: "#E3E7EA".into(),
                module_mm: Some([120.0, 40.0]),
                grout_mm: Some(2.0),
                grout_color: Some("#C0C8CE".into()),
                rotation_deg: 0.0,
                roughness: Some(0.28),
                seed: 4,
                palette: vec!["#D3DAE0".into(), "#EEF2F5".into()],
            },
        }],
        construction_bodies: vec![
            FragmentConstructionBody {
                name: "Kitchen Bulkhead".into(),
                role: BodyRole::Beam,
                footprint: RectFootprint {
                    start_mm: [600.0, 300.0],
                    end_mm: [3000.0, 300.0],
                    width_mm: 600.0,
                },
                bottom_offsets_mm: None,
                thickness_mm: None,
                drop_mm: Some(350.0),
                ceiling_height_mm: None,
                color: Some(RgbColor([236, 233, 226])),
            },
            FragmentConstructionBody {
                name: "Hearth Plinth".into(),
                role: BodyRole::Platform,
                footprint: RectFootprint {
                    start_mm: [3300.0, 300.0],
                    end_mm: [4300.0, 300.0],
                    width_mm: 600.0,
                },
                bottom_offsets_mm: Some([0.0, 0.0]),
                thickness_mm: Some(120.0),
                drop_mm: None,
                ceiling_height_mm: None,
                color: None,
            },
        ],
        items: vec![
            // Child placed BEFORE host in the fragment array to prove deterministic topological ordering.
            FragmentItem {
                id: Some("coffee-maker".into()),
                name: "Espresso Machine".into(),
                role: Some(AssetRole::Furniture),
                catalog_id: Some("espresso-machine".into()),
                digest: coffee_digest,
                dimensions_mm: [280.0, 320.0, 360.0],
                material_colors: Some(coffee_colors),
                parametric: None,
                supported_by: Some(FragmentSupportRef {
                    host_item_id: "countertop-main".into(),
                    surface: SupportSurface::Top,
                    clearance_mm: 0.0,
                    local_position_mm: Some([500.0, 40.0]),
                    local_rotation_deg: Some(15.0),
                }),
                presentation: Some(FragmentPresentationHint::Staging),
                placement: FragmentItemPlacement::Floor {
                    position_mm: [1800.0, 310.0],
                    rotation_deg: 0.0,
                    elevation_mm: 0.0,
                },
            },
            FragmentItem {
                id: Some("countertop-main".into()),
                name: "Quartz Countertop".into(),
                role: Some(AssetRole::Furniture),
                catalog_id: None,
                digest: None,
                dimensions_mm: [2400.0, 620.0, 40.0],
                material_colors: None,
                parametric: Some(countertop),
                supported_by: Some(FragmentSupportRef {
                    host_item_id: "base-cab-1".into(),
                    surface: SupportSurface::Top,
                    clearance_mm: 0.0,
                    local_position_mm: Some([0.0, 10.0]),
                    local_rotation_deg: Some(0.0),
                }),
                presentation: Some(FragmentPresentationHint::Primary),
                placement: FragmentItemPlacement::Floor {
                    position_mm: [1800.0, 310.0],
                    rotation_deg: 0.0,
                    elevation_mm: 0.0,
                },
            },
            FragmentItem {
                id: Some("base-cab-1".into()),
                name: "Shaker Base Run".into(),
                role: None,
                catalog_id: Some("kitchen-base-cabinet".into()),
                digest: None,
                dimensions_mm: [2400.0, 600.0, 860.0],
                material_colors: None,
                parametric: Some(base_cabinet),
                supported_by: None,
                presentation: Some(FragmentPresentationHint::Primary),
                placement: FragmentItemPlacement::Floor {
                    position_mm: [1800.0, 300.0],
                    rotation_deg: 0.0,
                    elevation_mm: 0.0,
                },
            },
            FragmentItem {
                id: Some("upper-cab-1".into()),
                name: "Shaker Wall Cabinet".into(),
                role: None,
                catalog_id: Some("kitchen-wall-cabinet".into()),
                digest: None,
                dimensions_mm: [1200.0, 350.0, 720.0],
                material_colors: None,
                parametric: Some(upper_cabinet),
                supported_by: None,
                presentation: Some(FragmentPresentationHint::Secondary),
                placement: FragmentItemPlacement::Wall {
                    wall_index: 0,
                    along_wall_mm: 2400.0,
                    elevation_mm: 1500.0,
                    inset_mm: 0.0,
                },
            },
            FragmentItem {
                id: Some("pendant-1".into()),
                name: "Kitchen Pendant".into(),
                role: Some(AssetRole::LampCeiling),
                catalog_id: Some("pendant-ceiling-lamp".into()),
                digest: None,
                dimensions_mm: [360.0, 360.0, 500.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: None,
                placement: FragmentItemPlacement::Ceiling {
                    position_mm: [2300.0, 2100.0],
                    rotation_deg: 0.0,
                    drop_mm: 250.0,
                },
            },
        ],
    }
}

#[test]
fn v3_kitchen_places_strict_passes_check_strict_reopens_and_propagates_support_moves() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("kitchen_v3.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");

    let glb_bytes = minimal_glb();
    let coffee_digest = domowik_container::digest_of(&glb_bytes);
    let assets_dir = tmp.path().join("assets");
    std::fs::create_dir(&assets_dir).unwrap();
    let hex = coffee_digest.strip_prefix("sha256:").unwrap();
    std::fs::write(assets_dir.join(format!("{hex}.glb")), &glb_bytes).unwrap();

    let frag_v3 = synthetic_v3_kitchen(Some(coffee_digest.clone()));
    let frag_path = tmp.path().join("kitchen.domo-room.json");
    let raw_json = serde_json::to_vec_pretty(&frag_v3).unwrap();
    // Round-trip through authoritative parser.
    assert_eq!(parse_room_fragment_json(&raw_json).unwrap(), frag_v3);
    std::fs::write(&frag_path, &raw_json).unwrap();

    let plan_str = plan_path.to_str().unwrap();
    let frag_str = frag_path.to_str().unwrap();
    let assets_str = assets_dir.to_str().unwrap();

    // 1. CLI --dry-run --strict succeeds and leaves the .domo untouched.
    let before_bytes = std::fs::read(&plan_path).unwrap();
    let (ok, stdout, stderr) = run_cli(&[
        "place-room",
        plan_str,
        frag_str,
        "--assets",
        assets_str,
        "--anchor",
        "origin",
        "--dry-run",
        "--strict",
        "--json",
    ]);
    assert!(ok, "dry-run failed:\nstdout={stdout}\nstderr={stderr}");
    assert_eq!(std::fs::read(&plan_path).unwrap(), before_bytes);
    let dry_json: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(dry_json["dryRun"], true);
    assert!(dry_json["batchId"].is_null());
    assert_eq!(dry_json["assets"]["parametric"], 3);
    assert_eq!(dry_json["assets"]["embedded"], 1);
    assert_eq!(dry_json["assets"]["fallback"], 0);
    assert_eq!(
        dry_json["report"]["placedFloorFinishZoneIds"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        dry_json["report"]["placedWallFinishRegionIds"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        dry_json["report"]["placedConstructionBodyIds"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 2. CLI real commit --strict succeeds without requiring --prefer-parametric.
    let (ok, stdout, stderr) = run_cli(&[
        "place-room",
        plan_str,
        frag_str,
        "--assets",
        assets_str,
        "--anchor",
        "origin",
        "--strict",
        "--json",
    ]);
    assert!(ok, "commit failed:\nstdout={stdout}\nstderr={stderr}");
    let placed_json: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(placed_json["dryRun"], false);
    assert!(placed_json["batchId"].is_string());

    // 3. `domowik check --strict` passes with ZERO warnings and ZERO errors!
    let (ok, check_out, check_err) = run_cli(&["check", plan_str, "--strict", "--json"]);
    assert!(
        ok,
        "domowik check --strict failed:\nstdout={check_out}\nstderr={check_err}"
    );
    let check_json: Value = serde_json::from_str(&check_out).unwrap();
    assert_eq!(check_json["warnings"], 0, "{check_out}");

    // 4. Re-open the saved `.domo` and verify every native v3 entity!
    let mut plan = Plan::open(&plan_path).expect("reopen saved plan");
    let doc = plan.document();
    assert!(doc.validate_plan().is_empty(), "{:?}", doc.validate_plan());
    assert_eq!(doc.room_records.len(), 1);
    let room = &doc.room_records[0];
    assert_eq!(room.name.as_deref(), Some("Chef Kitchen"));
    assert_eq!(room.floor_style_ref.as_deref(), Some("wood-walnut"));

    // Native FloorFinishZones on the single continuous room!
    let zones = room_floor_finish_zones(room).unwrap();
    assert_eq!(zones.len(), 1);
    assert_eq!(zones[0].finish.pattern, SurfaceFinishPattern::CeramicTile);
    assert_eq!(zones[0].finish.base_color, "#DCD8CE");
    let level_id = doc.levels[0].id;
    let level_rooms = rooms::project_level(doc, level_id);
    assert_eq!(level_rooms.faces.len(), 1);
    let room_outer: Vec<[f64; 2]> = level_rooms.faces[0]
        .outer
        .iter()
        .copied()
        .map(Into::into)
        .collect();
    let parts = partition_room_floor_finishes(&FinishPolygon::new(room_outer), &[], &zones);
    assert_eq!(parts.len(), 2, "ceramic zone + walnut remainder");

    // Native WallFinishRegion on wall 0 Left face!
    let wall_regions_found: Vec<WallFinishRegion> = doc
        .walls
        .iter()
        .flat_map(|w| wall_finish_regions(w).unwrap())
        .collect();
    assert_eq!(wall_regions_found.len(), 1);
    let backsplash = &wall_regions_found[0];
    assert_eq!(backsplash.side, Side::Left);
    assert_eq!(backsplash.bottom_mm, 900.0);
    assert_eq!(backsplash.top_mm, 1500.0);
    assert!(((backsplash.end_mm - backsplash.start_mm) - 2400.0).abs() < 1e-6);
    assert_eq!(
        backsplash.finish.pattern,
        SurfaceFinishPattern::MosaicLinear
    );

    // Native ConstructionBodies (ceiling-relative bulkhead + explicit platform)!
    assert_eq!(doc.construction_bodies.len(), 2);
    let bulkhead = doc
        .construction_bodies
        .iter()
        .find(|b| b.name == "Kitchen Bulkhead")
        .expect("bulkhead present");
    assert_eq!(bulkhead.role, BodyRole::Beam);
    assert_eq!(bulkhead.bottom_offsets_mm, [2250.0, 2250.0]);
    assert_eq!(bulkhead.thickness_mm, 350.0);
    assert_eq!(bulkhead.footprint.start_mm, [600.0, 300.0]);
    assert_eq!(bulkhead.footprint.end_mm, [3000.0, 300.0]);
    assert_eq!(bulkhead.footprint.width_mm, 600.0);
    assert_eq!(
        bulkhead.unknown.get("color"),
        Some(&json!("#ECE9E2")),
        "bulkhead color preserved"
    );
    let plinth = doc
        .construction_bodies
        .iter()
        .find(|b| b.name == "Hearth Plinth")
        .expect("explicit platform present");
    assert_eq!(plinth.role, BodyRole::Platform);
    assert_eq!(plinth.bottom_offsets_mm, [0.0, 0.0]);
    assert_eq!(plinth.thickness_mm, 120.0);

    // Native parametric KitchenCabinet, Countertop with sink cutout, and supportedBy!
    assert_eq!(doc.asset_instances.len(), 5);
    let base_id: uuid::Uuid = placed_json["report"]["placedItemIdMap"]["base-cab-1"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let counter_id: uuid::Uuid = placed_json["report"]["placedItemIdMap"]["countertop-main"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let coffee_id: uuid::Uuid = placed_json["report"]["placedItemIdMap"]["coffee-maker"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let upper_id: uuid::Uuid = placed_json["report"]["placedItemIdMap"]["upper-cab-1"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let base = doc.asset_instance(base_id).unwrap();
    match &base.parametric().unwrap().kind {
        ParametricKind::KitchenCabinet(kc) => {
            assert_eq!(kc.variant, KitchenCabinetVariant::Base);
            assert_eq!(kc.front_style, KitchenFrontStyle::Shaker);
            assert_eq!(kc.resolved_door_count(), 4);
            assert_eq!(kc.resolved_drawer_count(), 2);
            assert!(!kc.resolved_has_worktop());
        }
        other => panic!("expected KitchenCabinet, got {other:?}"),
    }

    let counter = doc.asset_instance(counter_id).unwrap();
    match &counter.parametric().unwrap().kind {
        ParametricKind::Countertop(ct) => {
            assert_eq!(ct.cutouts.len(), 1);
            assert_eq!(ct.cutouts[0].kind, CutoutKind::Sink);
            assert_eq!(ct.edge_profile, CountertopEdgeProfile::Beveled);
        }
        other => panic!("expected Countertop, got {other:?}"),
    }
    let counter_sup = counter.support_attachment().unwrap().unwrap();
    assert_eq!(counter_sup.host_asset_id, base_id);
    assert_eq!(counter.editor_elevation_mm(), Some(860.0));

    let upper = doc.asset_instance(upper_id).unwrap();
    assert!(matches!(
        upper.attachment,
        Some(AssetAttachment::Wall { .. })
    ));
    assert!(upper.is_parametric());

    let coffee = doc.asset_instance(coffee_id).unwrap();
    assert_eq!(coffee.model_digest(), Some(coffee_digest.as_str()));
    assert_eq!(
        coffee.unknown.get("presentation"),
        Some(&json!("staging")),
        "generic presentation hint preserved"
    );
    let coffee_sup = coffee.support_attachment().unwrap().unwrap();
    assert_eq!(coffee_sup.host_asset_id, counter_id);
    assert_eq!(coffee_sup.surface, SupportSurface::Top);
    assert_eq!(coffee_sup.local_position_mm, [500.0, 40.0]);
    assert_eq!(coffee_sup.local_rotation_deg, 15.0);
    assert_eq!(coffee.transform.translation_mm, [2300.0, 350.0]);
    assert_eq!(coffee.transform.rotation_deg, 15.0);
    assert_eq!(coffee.editor_elevation_mm(), Some(900.0));

    // 5. Moving the countertop moves the coffee maker automatically!
    let move_ops = set_asset_pose_operations(
        plan.document(),
        counter_id,
        Some([2100.0, 510.0]),
        None,
        None,
    )
    .expect("move countertop");
    plan.session()
        .unwrap()
        .commit(move_ops)
        .expect("commit countertop move");
    let moved_coffee = plan.document().asset_instance(coffee_id).unwrap();
    assert_eq!(moved_coffee.transform.translation_mm, [2600.0, 550.0]);
    assert_eq!(moved_coffee.transform.rotation_deg, 15.0);
    assert_eq!(moved_coffee.editor_elevation_mm(), Some(900.0));

    // Undo/redo the countertop move restores coffee maker pose atomically!
    plan.session().unwrap().undo().unwrap();
    assert_eq!(
        plan.document()
            .asset_instance(coffee_id)
            .unwrap()
            .transform
            .translation_mm,
        [2300.0, 350.0]
    );
    plan.session().unwrap().redo().unwrap();
    assert_eq!(
        plan.document()
            .asset_instance(coffee_id)
            .unwrap()
            .transform
            .translation_mm,
        [2600.0, 550.0]
    );

    // 6. Fresh live session: single atomic undo removes the entire v3 kitchen, single redo restores all!
    let undo_plan_path = tmp.path().join("undo_v3.domo");
    domowik_cli::cmd_new(&undo_plan_path, true).expect("create undo plan");
    let mut undo_plan = Plan::open(&undo_plan_path).unwrap();
    edit::place_room(
        &mut undo_plan,
        synthetic_v3_kitchen(None),
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "undo_v3.domo",
    )
    .expect("place v3 for undo test");
    assert_eq!(undo_plan.document().room_records.len(), 1);
    assert_eq!(undo_plan.document().construction_bodies.len(), 2);
    assert_eq!(undo_plan.document().asset_instances.len(), 5);

    undo_plan.session().unwrap().undo().unwrap();
    assert!(undo_plan.document().walls.is_empty());
    assert!(undo_plan.document().room_records.is_empty());
    assert!(undo_plan.document().construction_bodies.is_empty());
    assert!(undo_plan.document().asset_instances.is_empty());

    undo_plan.session().unwrap().redo().unwrap();
    assert_eq!(undo_plan.document().room_records.len(), 1);
    assert_eq!(undo_plan.document().construction_bodies.len(), 2);
    assert_eq!(undo_plan.document().asset_instances.len(), 5);
}

#[test]
fn v3_attach_wall_handles_reversed_split_shared_host_wall_and_rotation_cleanly() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("attached_v3.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");
    let mut plan = Plan::open(&plan_path).expect("open plan");

    // Place Room A (Living Room, 4000 x 6000) with a wallFinishRegion on its East wall (edge 1, South -> North).
    let room_a = RoomFragment {
        schema_version: ROOM_FRAGMENT_V3_VERSION,
        name: Some("Living Room".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [4000.0, 0.0], [4000.0, 6000.0], [0.0, 6000.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 200.0,
                height_mm: None,
                exterior: Some(false),
                interior_color: None,
                calibrated: Some(true),
            };
            4
        ],
        openings: vec![],
        floor_finish: Some("wood-oak".into()),
        items: vec![],
        calibrated: Some(true),
        floor_finish_zones: vec![],
        wall_finish_regions: vec![FragmentWallFinishRegion {
            wall_index: 1,
            side: Side::Left,
            start_mm: 1000.0,
            end_mm: 5000.0,
            bottom_mm: 0.0,
            top_mm: 1200.0,
            finish: SurfaceFinishSpec::solid("#C8B8A2"),
        }],
        construction_bodies: vec![],
    };
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "attached_v3.domo",
    )
    .expect("place room A");

    // Identify Room A's East wall (runs South -> North at x = 4100, carries Room A's Left-side region).
    let east_wall = plan
        .document()
        .walls
        .iter()
        .find(|w| !wall_finish_regions(w).unwrap().is_empty())
        .expect("east wall with finish region")
        .clone();
    assert_eq!(wall_finish_regions(&east_wall).unwrap()[0].side, Side::Left);

    // Attach shorter Room B (Kitchenette, 3000 x 3000) to the East wall using Room B's edge 3 (North -> South,
    // opposite direction to East wall -> reversed host wall + split host wall!).
    let room_b = RoomFragment {
        schema_version: ROOM_FRAGMENT_V3_VERSION,
        name: Some("Kitchenette".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [3000.0, 0.0], [3000.0, 3000.0], [0.0, 3000.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: Some(false),
                interior_color: None,
                calibrated: Some(true),
            };
            4
        ],
        openings: vec![],
        floor_finish: Some("wood-walnut".into()),
        calibrated: Some(true),
        floor_finish_zones: vec![FragmentFloorFinishZone {
            vertices_mm: vec![[0.0, 0.0], [1200.0, 0.0], [1200.0, 3000.0], [0.0, 3000.0]],
            finish: SurfaceFinishSpec {
                pattern: SurfaceFinishPattern::CeramicTile,
                base_color: "#DCD8CE".into(),
                module_mm: Some([300.0, 300.0]),
                grout_mm: Some(2.0),
                grout_color: Some("#B0ACA4".into()),
                rotation_deg: 0.0,
                roughness: Some(0.3),
                seed: 0,
                palette: Vec::new(),
            },
        }],
        wall_finish_regions: vec![FragmentWallFinishRegion {
            wall_index: 3,
            side: Side::Left,
            start_mm: 400.0,
            end_mm: 2400.0,
            bottom_mm: 900.0,
            top_mm: 1500.0,
            finish: SurfaceFinishSpec {
                pattern: SurfaceFinishPattern::MosaicLinear,
                base_color: "#E0E6EA".into(),
                module_mm: Some([100.0, 30.0]),
                grout_mm: Some(2.0),
                grout_color: Some("#BFC8CE".into()),
                rotation_deg: 0.0,
                roughness: Some(0.25),
                seed: 0,
                palette: Vec::new(),
            },
        }],
        construction_bodies: vec![FragmentConstructionBody {
            name: "Kitchenette Soffit".into(),
            role: BodyRole::Beam,
            footprint: RectFootprint {
                start_mm: [300.0, 400.0],
                end_mm: [300.0, 2400.0],
                width_mm: 600.0,
            },
            bottom_offsets_mm: None,
            thickness_mm: None,
            drop_mm: Some(300.0),
            ceiling_height_mm: None,
            color: None,
        }],
        items: vec![],
    };

    let placed_b = edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: east_wall.id.to_string(),
            host_side: Some(Side::Right),
            align: WallAlign::Center,
            slide_mm: 0.0,
        },
        false,
        "attached_v3.domo",
    )
    .expect("attach room B to east wall");
    assert_eq!(placed_b.report.placed_wall_finish_region_ids.len(), 1);
    assert_eq!(placed_b.report.placed_floor_finish_zone_ids.len(), 1);
    assert_eq!(placed_b.report.placed_construction_body_ids.len(), 1);

    // Find the shared split wall segment carrying BOTH Room A's Left finish AND Room B's Right backsplash!
    let shared_wall = plan
        .document()
        .walls
        .iter()
        .find(|w| {
            let regs = wall_finish_regions(w).unwrap();
            regs.iter().any(|r| r.side == Side::Left) && regs.iter().any(|r| r.side == Side::Right)
        })
        .expect("shared split wall should carry both Left (Room A) and Right (Room B) regions");

    let regs = wall_finish_regions(shared_wall).unwrap();
    let left_reg = regs.iter().find(|r| r.side == Side::Left).unwrap();
    let right_reg = regs.iter().find(|r| r.side == Side::Right).unwrap();
    assert_eq!(left_reg.finish.base_color, "#C8B8A2");
    assert_eq!(right_reg.finish.pattern, SurfaceFinishPattern::MosaicLinear);
    assert!(((right_reg.end_mm - right_reg.start_mm) - 2000.0).abs() < 1e-3);
    assert_eq!(right_reg.bottom_mm, 900.0);
    assert_eq!(right_reg.top_mm, 1500.0);

    // Save and confirm `domowik check --strict` passes cleanly!
    plan.save().unwrap();
    let (ok, check_out, check_err) = run_cli(&["check", plan_path.to_str().unwrap(), "--strict"]);
    assert!(ok, "check failed:\n{check_out}\n{check_err}");
}

#[test]
fn downgrade_to_v2_produces_strict_valid_v2_fragment_that_places_cleanly_with_exact_report() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("downgraded.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");

    let glb_bytes = minimal_glb();
    let coffee_digest = domowik_container::digest_of(&glb_bytes);
    let assets_dir = tmp.path().join("assets");
    std::fs::create_dir(&assets_dir).unwrap();
    std::fs::write(
        assets_dir.join(format!(
            "{}.glb",
            coffee_digest.strip_prefix("sha256:").unwrap()
        )),
        &glb_bytes,
    )
    .unwrap();

    let v3 = synthetic_v3_kitchen(Some(coffee_digest.clone()));
    let (v2, report): (RoomFragment, DowngradeReport) =
        v3.downgrade_to_v2().expect("downgrade succeeds");

    assert_eq!(v2.schema_version, ROOM_FRAGMENT_V2_VERSION);
    assert_eq!(report.dropped_floor_finish_zones, 1);
    assert_eq!(report.dropped_wall_finish_regions, 1);
    assert_eq!(report.dropped_construction_bodies, 2);
    assert_eq!(report.flattened_parametric_items, 3);
    assert_eq!(report.flattened_support_links, 2);
    assert_eq!(report.dropped_presentation_hints, 4);
    assert_eq!(report.notes.len(), 13);

    // Serialized v2 must parse cleanly under strict v2 validation (zero v3 fields leaked!).
    let v2_bytes = serde_json::to_vec_pretty(&v2).unwrap();
    let parsed_v2 = parse_room_fragment_json(&v2_bytes).expect("downgraded v2 parses cleanly");
    assert_eq!(parsed_v2, v2);

    // Place the downgraded v2 via CLI!
    let frag_path = tmp.path().join("kitchen_v2.domo-room.json");
    std::fs::write(&frag_path, &v2_bytes).unwrap();
    let (ok, stdout, stderr) = run_cli(&[
        "place-room",
        plan_path.to_str().unwrap(),
        frag_path.to_str().unwrap(),
        "--assets",
        assets_dir.to_str().unwrap(),
        "--anchor",
        "origin",
        "--strict",
    ]);
    assert!(ok, "v2 place-room failed:\n{stdout}\n{stderr}");

    // Verify reopened plan has room shell, walnut floor, openings + sill, and baked coffee maker elevation 900 mm!
    let plan = Plan::open(&plan_path).unwrap();
    let doc = plan.document();
    assert_eq!(doc.room_records.len(), 1);
    assert_eq!(
        doc.room_records[0].floor_style_ref.as_deref(),
        Some("wood-walnut")
    );
    assert!(room_floor_finish_zones(&doc.room_records[0])
        .unwrap()
        .is_empty());
    assert!(doc.construction_bodies.is_empty());
    assert_eq!(doc.openings.len(), 2);
    assert!(doc
        .openings
        .iter()
        .any(|o| o.kind == OpeningKind::Window && o.window_sill.is_some()));

    let coffee = doc
        .asset_instances
        .iter()
        .find(|a| a.display_name.as_deref() == Some("Espresso Machine"))
        .expect("coffee maker preserved");
    assert_eq!(coffee.model_digest(), Some(coffee_digest.as_str()));
    assert_eq!(coffee.support_attachment().unwrap(), None);
    assert_eq!(coffee.transform.translation_mm, [2300.0, 350.0]);
    assert_eq!(coffee.transform.rotation_deg, 15.0);
    assert_eq!(coffee.editor_elevation_mm(), Some(900.0));
    assert!(coffee.unknown.get("materialColors").is_some());
    assert!(coffee.unknown.get("presentation").is_none());
}

#[test]
fn validation_rejects_unknown_fields_version_leaks_cycles_overlaps_and_bad_specs() {
    let base_v3 = synthetic_v3_kitchen(None);
    let base_v3_json = serde_json::to_value(&base_v3).unwrap();

    // 1. Unknown fields in v2 and v3 (including HomeHero / survey confidence fields).
    let mut bad_v3_unknown = base_v3_json.clone();
    bad_v3_unknown["homeheroInventoryId"] = json!("hh-999");
    assert!(matches!(
        parse_room_fragment_json(&serde_json::to_vec(&bad_v3_unknown).unwrap()),
        Err(RoomPlacementError::MalformedJson(_))
    ));

    let mut bad_v2_unknown = serde_json::to_value(base_v3.downgrade_to_v2().unwrap().0).unwrap();
    bad_v2_unknown["confidence"] = json!(0.85);
    assert!(matches!(
        parse_room_fragment_json(&serde_json::to_vec(&bad_v2_unknown).unwrap()),
        Err(RoomPlacementError::MalformedJson(_))
    ));

    // 2. V3 keys (even empty arrays / null) are strictly rejected on schemaVersion 2.
    for key in [
        "floorFinishZones",
        "wallFinishRegions",
        "constructionBodies",
    ] {
        let mut bad_v2 = serde_json::to_value(base_v3.downgrade_to_v2().unwrap().0).unwrap();
        bad_v2[key] = json!([]);
        assert!(
            matches!(
                parse_room_fragment_json(&serde_json::to_vec(&bad_v2).unwrap()),
                Err(RoomPlacementError::InvalidFragment(_))
            ),
            "v2 should reject {key}"
        );
    }
    for item_key in ["id", "parametric", "supportedBy", "presentation"] {
        let mut bad_v2 = serde_json::to_value(base_v3.downgrade_to_v2().unwrap().0).unwrap();
        bad_v2["items"][0][item_key] = Value::Null;
        assert!(
            matches!(
                parse_room_fragment_json(&serde_json::to_vec(&bad_v2).unwrap()),
                Err(RoomPlacementError::InvalidFragment(_))
            ),
            "v2 should reject item.{item_key}"
        );
    }

    // 3. Dangling hostItemId in supportedBy.
    let mut dangling = base_v3.clone();
    dangling.items[0]
        .supported_by
        .as_mut()
        .unwrap()
        .host_item_id = "nonexistent-counter".into();
    assert!(matches!(
        validate_room_fragment(&dangling),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("unknown hostItemId")
    ));

    // 4. Cyclic supportedBy (3-hop cycle + self cycle).
    let mut cyclic = base_v3.clone();
    cyclic.items[2].supported_by = Some(FragmentSupportRef {
        host_item_id: "coffee-maker".into(),
        surface: SupportSurface::Top,
        clearance_mm: 0.0,
        local_position_mm: None,
        local_rotation_deg: None,
    });
    assert!(matches!(
        validate_room_fragment(&cyclic),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("cycle")
    ));

    let mut self_cycle = base_v3.clone();
    self_cycle.items[2].supported_by = Some(FragmentSupportRef {
        host_item_id: "base-cab-1".into(),
        surface: SupportSurface::Top,
        clearance_mm: 0.0,
        local_position_mm: None,
        local_rotation_deg: None,
    });
    assert!(matches!(
        validate_room_fragment(&self_cycle),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("itself")
    ));

    // 5. Wall/Ceiling placement cannot combine with supportedBy.
    let mut bad_parent = base_v3.clone();
    bad_parent.items[3].supported_by = Some(FragmentSupportRef {
        host_item_id: "base-cab-1".into(),
        surface: SupportSurface::Top,
        clearance_mm: 0.0,
        local_position_mm: None,
        local_rotation_deg: None,
    });
    assert!(matches!(
        validate_room_fragment(&bad_parent),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("wall or ceiling")
    ));

    // 6. Invalid wallIndex in wallFinishRegions & overlapping regions on same face.
    let mut bad_wall_idx = base_v3.clone();
    bad_wall_idx.wall_finish_regions[0].wall_index = 9;
    assert!(matches!(
        validate_room_fragment(&bad_wall_idx),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("out-of-range wallIndex")
    ));

    let mut overlap_wfr = base_v3.clone();
    let mut second = overlap_wfr.wall_finish_regions[0].clone();
    second.start_mm = 2500.0;
    second.end_mm = 3600.0;
    overlap_wfr.wall_finish_regions.push(second);
    assert!(matches!(
        validate_room_fragment(&overlap_wfr),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("overlap")
    ));

    // 7. Overlapping floorFinishZones.
    let mut overlap_ffz = base_v3.clone();
    overlap_ffz
        .floor_finish_zones
        .push(FragmentFloorFinishZone {
            vertices_mm: vec![
                [1000.0, 1000.0],
                [3000.0, 1000.0],
                [3000.0, 2500.0],
                [1000.0, 2500.0],
            ],
            finish: SurfaceFinishSpec::solid("#B0B4B8"),
        });
    assert!(matches!(
        validate_room_fragment(&overlap_ffz),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("overlap")
    ));

    // 8. Invalid parametric specs (cutout outside countertop outline; invalid door count).
    let mut bad_param = base_v3.clone();
    if let Some(ParametricAsset {
        kind: ParametricKind::Countertop(ref mut ct),
        ..
    }) = bad_param.items[1].parametric
    {
        ct.cutouts[0].center_x_mm = 2000.0;
    }
    assert!(matches!(
        validate_room_fragment(&bad_param),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("parametric")
    ));

    // 9. Invalid constructionBody (mixing dropMm and bottomOffsetsMm; dropMm >= ceilingHeightMm).
    let mut bad_cb_mix = base_v3.clone();
    bad_cb_mix.construction_bodies[0].bottom_offsets_mm = Some([2200.0, 2200.0]);
    bad_cb_mix.construction_bodies[0].thickness_mm = Some(350.0);
    assert!(matches!(
        validate_room_fragment(&bad_cb_mix),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("constructionBody")
    ));

    let mut bad_cb_drop = base_v3;
    bad_cb_drop.construction_bodies[0].drop_mm = Some(2700.0);
    assert!(matches!(
        validate_room_fragment(&bad_cb_drop),
        Err(RoomPlacementError::InvalidFragment(msg)) if msg.contains("dropMm")
    ));
}

#[test]
fn rotated_v3_room_transforms_zones_bulkheads_and_supported_poses_consistently() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("rotated_v3.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");
    let mut plan = Plan::open(&plan_path).expect("open plan");

    let frag = synthetic_v3_kitchen(None);
    let placed = edit::place_room(
        &mut plan,
        frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 5000.0,
            y_mm: 2000.0,
            rotation_deg: 90.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "rotated_v3.domo",
    )
    .expect("rotated 90 deg v3 placement succeeds");

    let doc = plan.document();
    assert!(doc.validate_plan().is_empty());

    // Floor finish zone rotated 90° CCW around origin + translated by (5000, 2000):
    // [4600, 1500] -> [5000 - 1500, 2000 + 4600] = [3500, 6600], and finish pattern rotated by 90°.
    let zones = room_floor_finish_zones(&doc.room_records[0]).unwrap();
    assert_eq!(zones.len(), 1);
    assert!((zones[0].vertices_mm[2][0] - 3500.0).abs() < 1e-6);
    assert!((zones[0].vertices_mm[2][1] - 6600.0).abs() < 1e-6);
    assert!((zones[0].finish.rotation_deg - 90.0).abs() < 1e-6);

    // Coffee maker world pose matches fragment-local [2300, 350], rot 15° rotated by +90° + (5000, 2000):
    // [5000 - 350, 2000 + 2300] = [4650, 4300], rot 105°, elevation 900 mm.
    let coffee_id = placed.report.placed_item_id_map["coffee-maker"];
    let coffee = doc.asset_instance(coffee_id).unwrap();
    assert!((coffee.transform.translation_mm[0] - 4650.0).abs() < 1e-6);
    assert!((coffee.transform.translation_mm[1] - 4300.0).abs() < 1e-6);
    assert!((coffee.transform.rotation_deg - 105.0).abs() < 1e-6);
    assert_eq!(coffee.editor_elevation_mm(), Some(900.0));

    // Bulkhead footprint rotated 90°: [600, 300] -> [4700, 2600], [3000, 300] -> [4700, 5000].
    let bulkhead = doc
        .construction_bodies
        .iter()
        .find(|b| b.name == "Kitchen Bulkhead")
        .unwrap();
    assert!((bulkhead.footprint.start_mm[0] - 4700.0).abs() < 1e-6);
    assert!((bulkhead.footprint.start_mm[1] - 2600.0).abs() < 1e-6);
    assert!((bulkhead.footprint.end_mm[0] - 4700.0).abs() < 1e-6);
    assert!((bulkhead.footprint.end_mm[1] - 5000.0).abs() < 1e-6);

    plan.save().unwrap();
    let _ = Path::new(&plan_path);
    let (ok, out, err) = run_cli(&["check", plan_path.to_str().unwrap(), "--strict"]);
    assert!(ok, "rotated v3 check failed:\n{out}\n{err}");
}

#[test]
fn v3_supported_by_implicit_local_pose_derives_correctly_under_rotation_and_downgrade() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("implicit_sup.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");
    let mut plan = Plan::open(&plan_path).expect("open plan");

    let frag = RoomFragment {
        schema_version: ROOM_FRAGMENT_V3_VERSION,
        name: Some("Dining".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [4000.0, 0.0], [4000.0, 3000.0], [0.0, 3000.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: Some(true),
                interior_color: None,
                calibrated: Some(true),
            };
            4
        ],
        openings: vec![],
        floor_finish: Some("wood-oak".into()),
        calibrated: Some(true),
        floor_finish_zones: vec![],
        wall_finish_regions: vec![],
        construction_bodies: vec![],
        items: vec![
            FragmentItem {
                id: Some("table-1".into()),
                name: "Dining Table".into(),
                role: Some(AssetRole::Furniture),
                catalog_id: None,
                digest: None,
                dimensions_mm: [1800.0, 900.0, 750.0],
                material_colors: None,
                parametric: None,
                supported_by: None,
                presentation: Some(FragmentPresentationHint::Primary),
                placement: FragmentItemPlacement::Floor {
                    position_mm: [2000.0, 1500.0],
                    rotation_deg: 90.0,
                    elevation_mm: 0.0,
                },
            },
            FragmentItem {
                id: Some("bowl-1".into()),
                name: "Fruit Bowl".into(),
                role: Some(AssetRole::Decor),
                catalog_id: None,
                digest: None,
                dimensions_mm: [300.0, 300.0, 140.0],
                material_colors: None,
                parametric: None,
                // Omit localPositionMm & localRotationDeg: derived from world poses!
                supported_by: Some(FragmentSupportRef {
                    host_item_id: "table-1".into(),
                    surface: SupportSurface::Top,
                    clearance_mm: 5.0,
                    local_position_mm: None,
                    local_rotation_deg: None,
                }),
                presentation: Some(FragmentPresentationHint::Staging),
                placement: FragmentItemPlacement::Floor {
                    position_mm: [2000.0, 1800.0],
                    rotation_deg: 135.0,
                    elevation_mm: 0.0,
                },
            },
        ],
    };

    // Downgrade preserves fragment-local world XY + yaw + baked elevation (750 + 5 = 755 mm).
    let (v2, report) = frag.downgrade_to_v2().expect("downgrade succeeds");
    assert_eq!(report.flattened_support_links, 1);
    assert_eq!(report.dropped_presentation_hints, 2);
    assert_eq!(
        v2.items[1].placement,
        FragmentItemPlacement::Floor {
            position_mm: [2000.0, 1800.0],
            rotation_deg: 135.0,
            elevation_mm: 755.0,
        }
    );

    // Place rotated 90° around origin at (4000, 1000).
    let placed = edit::place_room(
        &mut plan,
        frag,
        None,
        RoomPlacementTarget::Free {
            x_mm: 4000.0,
            y_mm: 1000.0,
            rotation_deg: 90.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "implicit_sup.domo",
    )
    .expect("place rotated implicit support");

    let doc = plan.document();
    let table_id = placed.report.placed_item_id_map["table-1"];
    let bowl_id = placed.report.placed_item_id_map["bowl-1"];
    let bowl = doc.asset_instance(bowl_id).unwrap();
    let sup = bowl.support_attachment().unwrap().unwrap();
    assert_eq!(sup.host_asset_id, table_id);
    // Table local frame rotated 90° (+Y local = -X world, +X local = +Y world):
    // fragment delta (0, +300) is (+300, 0) in table-local coords; yaw delta = 135 - 90 = 45°.
    assert!((sup.local_position_mm[0] - 300.0).abs() < 1e-6);
    assert!(sup.local_position_mm[1].abs() < 1e-6);
    assert!((sup.local_rotation_deg - 45.0).abs() < 1e-6);
    assert_eq!(sup.clearance_mm, 5.0);
    assert_eq!(bowl.editor_elevation_mm(), Some(755.0));
    // World pose of bowl: [4000 - 1800, 1000 + 2000] = [2200, 3000], rot = 225°.
    assert!((bowl.transform.translation_mm[0] - 2200.0).abs() < 1e-6);
    assert!((bowl.transform.translation_mm[1] - 3000.0).abs() < 1e-6);
    assert!((bowl.transform.rotation_deg - 225.0).abs() < 1e-6);
}

#[test]
fn v3_wall_finish_region_spanning_reused_host_and_new_tail_splits_cleanly() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("split_region.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");
    let mut plan = Plan::open(&plan_path).expect("open plan");

    // Room A: 3000 x 2500. East wall (edge 1) runs (3075, -75) -> (3075, 2575).
    let room_a = RoomFragment {
        schema_version: ROOM_FRAGMENT_V3_VERSION,
        name: Some("Pantry".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [3000.0, 0.0], [3000.0, 2500.0], [0.0, 2500.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: Some(false),
                interior_color: None,
                calibrated: Some(true),
            };
            4
        ],
        openings: vec![],
        floor_finish: None,
        items: vec![],
        calibrated: Some(true),
        floor_finish_zones: vec![],
        wall_finish_regions: vec![],
        construction_bodies: vec![],
    };
    edit::place_room(
        &mut plan,
        room_a,
        None,
        RoomPlacementTarget::Free {
            x_mm: 0.0,
            y_mm: 0.0,
            rotation_deg: 0.0,
            anchor: PlacementAnchor::Origin,
        },
        false,
        "split_region.domo",
    )
    .expect("place room A");
    let east_wall_id = plan
        .document()
        .walls
        .iter()
        .find(|w| (w.start().x - 3075.0).abs() < 1.0 && (w.end().x - 3075.0).abs() < 1.0)
        .unwrap()
        .id;

    // Room B: 3000 x 4500 attached flush along its West edge (edge 3, length 4500),
    // aligned to Start of East wall so edge 3 reuses East wall (~2500 mm) PLUS creates a new ~2000 mm tail!
    let room_b = RoomFragment {
        schema_version: ROOM_FRAGMENT_V3_VERSION,
        name: Some("Long Kitchen".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![[0.0, 0.0], [3000.0, 0.0], [3000.0, 4500.0], [0.0, 4500.0]],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: Some(false),
                interior_color: None,
                calibrated: Some(true),
            };
            4
        ],
        openings: vec![],
        floor_finish: None,
        items: vec![],
        calibrated: Some(true),
        floor_finish_zones: vec![],
        wall_finish_regions: vec![FragmentWallFinishRegion {
            wall_index: 3,
            side: Side::Left,
            start_mm: 500.0,
            end_mm: 4000.0,
            bottom_mm: 900.0,
            top_mm: 1500.0,
            finish: SurfaceFinishSpec::solid("#DCE4E8"),
        }],
        construction_bodies: vec![],
    };

    let placed = edit::place_room(
        &mut plan,
        room_b,
        None,
        RoomPlacementTarget::AttachWall {
            fragment_wall_index: 3,
            host_wall: east_wall_id.to_string(),
            host_side: Some(Side::Right),
            align: WallAlign::End,
            slide_mm: 0.0,
        },
        false,
        "split_region.domo",
    )
    .expect("place longer room B");
    assert_eq!(
        placed.report.placed_wall_finish_region_ids.len(),
        2,
        "region spanning reused host wall and new wall tail should split across both segments"
    );
    let total_region_len: f64 = plan
        .document()
        .walls
        .iter()
        .flat_map(|w| wall_finish_regions(w).unwrap())
        .map(|r| r.end_mm - r.start_mm)
        .sum();
    assert!(
        (total_region_len - 3500.0).abs() < 1e-3,
        "expected total region length 3500 mm, got {total_region_len}"
    );
    assert!(plan.document().validate_plan().is_empty());
}
