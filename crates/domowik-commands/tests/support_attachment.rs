//! Integration tests for support attachment commands, MCP batch commands,
//! and `.domo` archive save/load round-trips (including legacy compatibility).

use domowik_commands::edit::{
    attach_supported_asset, attach_supported_asset_with_options, detach_supported_asset, redo, undo,
};
use domowik_commands::mcp::{execute_batch_command, BatchCommand};
use domowik_container::Plan;
use domowik_document::session::Session;
use domowik_edit::support::AttachSupportOptions;
use domowik_format::{AssetInstance, AssetRole, Document, InstanceTransform, SupportSurface};
use serde_json::json;
use uuid::Uuid;

fn sample_digest() -> String {
    format!("sha256:{}", "e".repeat(64))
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

fn kitchen_plan() -> (Plan, Uuid, Uuid, Uuid) {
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
        [1200.0, 520.0],
        30.0,
        [250.0, 300.0],
        320.0,
    );
    let ids = (cabinet.id, countertop.id, coffee.id);
    doc.asset_instances.extend([cabinet, countertop, coffee]);
    let session = Session::open_snapshot(Uuid::now_v7(), doc, &Default::default(), &[], vec![])
        .expect("open session");
    (Plan::unsaved(session), ids.0, ids.1, ids.2)
}

#[test]
fn commands_attach_detach_undo_redo_and_domo_archive_round_trip() {
    let (mut plan, cab_id, top_id, cof_id) = kitchen_plan();

    // Legacy plan without supportedBy round-trips cleanly with zero supportedBy metadata.
    let legacy_bytes = plan.encode().expect("save legacy .domo");
    let legacy_reopened = Plan::open_bytes("legacy.domo", &legacy_bytes).expect("reopen legacy");
    assert_eq!(legacy_reopened.document().validate(), vec![]);
    for asset in &legacy_reopened.document().asset_instances {
        assert_eq!(asset.support_attachment().unwrap(), None);
        assert!(serde_json::to_value(asset)
            .unwrap()
            .get("supportedBy")
            .is_none());
    }

    // Attach via command layer using display names.
    let attached_top = attach_supported_asset(
        &mut plan,
        "Countertop",
        "Base Cabinet",
        SupportSurface::Top,
        0.0,
        "kitchen.domo",
    )
    .expect("attach countertop");
    assert!(attached_top.batch_id.is_some());
    assert_eq!(attached_top.child_id, top_id);
    assert_eq!(attached_top.host_id, cab_id);
    assert_eq!(attached_top.elevation_mm, 850.0);
    assert!(attached_top.overhang_advisories.is_empty());

    let attached_coffee = attach_supported_asset(
        &mut plan,
        "Coffee Maker",
        &top_id.to_string(),
        SupportSurface::Top,
        5.0,
        "kitchen.domo",
    )
    .expect("attach coffee maker");
    assert!(attached_coffee.batch_id.is_some());
    assert_eq!(attached_coffee.child_id, cof_id);
    assert_eq!(attached_coffee.elevation_mm, 895.0);
    assert_eq!(attached_coffee.support.local_position_mm, [200.0, 20.0]);
    assert_eq!(attached_coffee.support.local_rotation_deg, 30.0);

    // Repeating identical attach is a clean no-op (`batch_id == None`).
    let noop = attach_supported_asset(
        &mut plan,
        "Coffee Maker",
        "Countertop",
        SupportSurface::Top,
        5.0,
        "kitchen.domo",
    )
    .expect("idempotent attach");
    assert_eq!(noop.batch_id, None);

    // Save to `.domo` bytes and reopen: support hierarchy + elevations survive identically.
    let saved_bytes = plan.encode().expect("save .domo with support");
    let reopened = Plan::open_bytes("kitchen.domo", &saved_bytes).expect("reopen .domo");
    assert_eq!(reopened.document().validate(), vec![]);
    let reopened_top = reopened.document().asset_instance(top_id).unwrap();
    let reopened_coffee = reopened.document().asset_instance(cof_id).unwrap();
    assert_eq!(reopened_top.supported_by_host(), Some(cab_id));
    assert_eq!(reopened_top.editor_elevation_mm(), Some(850.0));
    assert_eq!(reopened_coffee.supported_by_host(), Some(top_id));
    assert_eq!(reopened_coffee.editor_elevation_mm(), Some(895.0));
    assert_eq!(
        reopened_coffee
            .support_attachment()
            .unwrap()
            .unwrap()
            .clearance_mm,
        5.0
    );

    // Detach via command layer preserves exact world pose; undo/redo toggle cleanly.
    let detached =
        detach_supported_asset(&mut plan, "Coffee Maker", "kitchen.domo").expect("detach");
    assert!(detached.batch_id.is_some());
    assert_eq!(detached.previous_host_id, Some(top_id));
    assert_eq!(detached.translation_mm, [1200.0, 520.0]);
    assert_eq!(detached.rotation_deg, 30.0);
    assert_eq!(detached.elevation_mm, 895.0);
    assert_eq!(
        plan.document()
            .asset_instance(cof_id)
            .unwrap()
            .support_attachment()
            .unwrap(),
        None
    );

    undo(&mut plan).expect("undo detach");
    assert_eq!(
        plan.document()
            .asset_instance(cof_id)
            .unwrap()
            .supported_by_host(),
        Some(top_id)
    );
    redo(&mut plan).expect("redo detach");
    assert_eq!(
        plan.document()
            .asset_instance(cof_id)
            .unwrap()
            .supported_by_host(),
        None
    );
}

#[test]
fn mcp_batch_commands_and_overhang_advisory_work_end_to_end() {
    let (mut plan, _cab_id, top_id, cof_id) = kitchen_plan();

    // Attach coffee maker with explicit local coords hanging past the 1200×600 countertop edge.
    let cmd_attach: BatchCommand = serde_json::from_value(json!({
        "type": "asset.attach_support",
        "child": "Coffee Maker",
        "host": "Countertop",
        "surface": "top",
        "clearanceMm": 0.0,
        "localPositionMm": [550.0, 0.0],
        "localRotationDeg": 0.0
    }))
    .expect("parse attach command");
    let res = execute_batch_command(&mut plan, cmd_attach, "kitchen.domo")
        .expect("execute attach command");
    assert_eq!(res["childId"], json!(cof_id));
    assert_eq!(res["hostId"], json!(top_id));
    assert_eq!(res["elevationMm"], json!(40.0));
    // 550 + 125 = 675 > 600 => 75 mm overhang advisory surfaced cleanly!
    let advisories = res["overhangAdvisories"]
        .as_array()
        .expect("overhang advisories present");
    assert_eq!(advisories.len(), 1);
    assert!((advisories[0]["maxOverhangMm"].as_f64().unwrap() - 75.0).abs() < 1e-6);

    // Invalid surface name is rejected as usage error.
    let bad_surface: BatchCommand = serde_json::from_value(json!({
        "type": "asset.attach_support",
        "child": "Coffee Maker",
        "host": "Countertop",
        "surface": "side"
    }))
    .expect("parse bad surface");
    assert!(execute_batch_command(&mut plan, bad_surface, "kitchen.domo").is_err());

    // Detach via MCP batch command preserves world pose.
    let cmd_detach: BatchCommand = serde_json::from_value(json!({
        "type": "asset.detach_support",
        "child": "Coffee Maker"
    }))
    .expect("parse detach command");
    let det = execute_batch_command(&mut plan, cmd_detach, "kitchen.domo")
        .expect("execute detach command");
    assert_eq!(det["previousHostId"], json!(top_id));
    assert_eq!(det["translationMm"], json!([1550.0, 500.0]));
    assert_eq!(det["elevationMm"], json!(40.0));

    // Attach with options directly via edit module.
    let attached = attach_supported_asset_with_options(
        &mut plan,
        "Coffee Maker",
        "Countertop",
        SupportSurface::Top,
        10.0,
        AttachSupportOptions {
            local_position_mm: Some([0.0, 0.0]),
            local_rotation_deg: Some(90.0),
        },
        "kitchen.domo",
    )
    .expect("attach with options");
    assert!(attached.overhang_advisories.is_empty());
    assert_eq!(attached.translation_mm, [1000.0, 500.0]);
    assert_eq!(attached.rotation_deg, 90.0);
    assert_eq!(attached.elevation_mm, 50.0);
}
