//! Phase 1A end-to-end mixed-plan verification: parametric wardrobe alongside
//! imported GLB, OBJ, and USDZ models across CLI, MCP, color overrides,
//! bidirectional Replace model, undo/redo, schema 0.4 gating, compaction, and
//! SVG / PNG / USDZ exports.

use domowik_cli::furniture::{self, ParametricPatch};
use domowik_cli::mcp::{handle_line, McpConfig};
use domowik_container::{read_package, Plan};
use domowik_edit::furniture::ReplaceSizingMode;
use domowik_format::{AutoCount, BaseStyle, DetailLevel, DoorMechanism, FrontStyle, HandleStyle};
use serde_json::{json, Value};

fn minimal_glb() -> Vec<u8> {
    let verts: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.5]];
    let bin: Vec<u8> = verts
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let root = json!({
        "asset": { "version": "2.0", "copyright": "CC0 Test Author" },
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [{ "buffer": 0, "byteLength": bin.len() }],
        "accessors": [{
            "bufferView": 0,
            "componentType": 5126,
            "count": 3,
            "type": "VEC3"
        }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
        "nodes": [{ "mesh": 0 }],
        "scenes": [{ "nodes": [0] }],
        "scene": 0
    });
    let mut json_bytes = serde_json::to_vec(&root).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut padded_bin = bin;
    while !padded_bin.len().is_multiple_of(4) {
        padded_bin.push(0);
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + padded_bin.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(padded_bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes());
    out.extend_from_slice(&padded_bin);
    out
}

fn minimal_obj() -> Vec<u8> {
    b"o Table\n\
      v 0 0 0\n\
      v 1 0 0\n\
      v 1 0.8 0.6\n\
      v 0 0.8 0.6\n\
      f 1 2 3\n\
      f 1 3 4\n"
        .to_vec()
}

fn minimal_usda() -> Vec<u8> {
    b"#usda 1.0\n(\n    metersPerUnit = 1\n    upAxis = \"Y\"\n)\ndef Mesh \"Box\" {\n    point3f[] points = [(0, 0, 0), (0.8, 0, 0), (0.8, 1.2, 0.5), (0, 1.2, 0.5)]\n    int[] faceVertexCounts = [4]\n    int[] faceVertexIndices = [0, 1, 2, 3]\n}\n"
        .to_vec()
}

fn mcp_call(config: &McpConfig, tool: &str, args: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": args }
    });
    let resp = handle_line(config, &req.to_string()).expect("response");
    let v: Value = serde_json::to_value(resp).unwrap();
    let result = &v["result"];
    assert_ne!(
        result["isError"],
        json!(true),
        "tool {tool} failed: {result}"
    );
    let text = result["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

#[test]
fn mixed_plan_parametric_wardrobe_and_imported_models_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let plan_path = dir.path().join("room.domo");
    let glb_path = dir.path().join("custom_cabinet.glb");
    let obj_path = dir.path().join("side_table.obj");
    let usda_path = dir.path().join("accent_shelf.usda");
    std::fs::write(&glb_path, minimal_glb()).unwrap();
    std::fs::write(&obj_path, minimal_obj()).unwrap();
    std::fs::write(&usda_path, minimal_usda()).unwrap();

    // Create room with 4 walls.
    domowik_cli::cmd_new(&plan_path, false).unwrap();
    domowik_cli::cmd_add_wall(&plan_path, 0.0, 0.0, 5000.0, 0.0, 200.0, None, None).unwrap();
    domowik_cli::cmd_add_wall(&plan_path, 5000.0, 0.0, 5000.0, 4000.0, 200.0, None, None).unwrap();
    domowik_cli::cmd_add_wall(&plan_path, 5000.0, 4000.0, 0.0, 4000.0, 200.0, None, None).unwrap();
    domowik_cli::cmd_add_wall(&plan_path, 0.0, 4000.0, 0.0, 0.0, 200.0, None, None).unwrap();

    // Without parametric assets, schema stays 0.1.
    assert_eq!(
        read_package(&plan_path).unwrap().manifest.format_version,
        "0.1"
    );

    // Discovery via CLI.
    let types_json: Value = serde_json::from_str(&furniture::types(true).unwrap()).unwrap();
    assert!(types_json["archetypes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == "wardrobe"));
    let desc_json: Value =
        serde_json::from_str(&furniture::describe("wardrobe", true).unwrap()).unwrap();
    assert_eq!(desc_json["archetype"]["id"], "wardrobe");
    assert!(desc_json["materials"].as_array().unwrap().len() >= 3);

    // Place a parametric Wardrobe via CLI.
    let placed_raw = furniture::place(
        &plan_path,
        "wardrobe",
        [1200.0, 500.0],
        0.0,
        None,
        Some("Master Wardrobe".into()),
        &ParametricPatch {
            preset: Some("double".into()),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    let placed: Value = serde_json::from_str(&placed_raw).unwrap();
    let wardrobe_id = placed["instanceId"].as_str().unwrap().to_owned();
    assert_eq!(placed["resolved"]["resolvedDoors"], 2);

    // Package upgraded cleanly to schema 0.4.
    let pkg = read_package(&plan_path).unwrap();
    assert_eq!(pkg.manifest.format_version, "0.4");

    // Customize Wardrobe: widen to 2200 mm sliding -> auto doors becomes 3, plus 2 drawers + detailed.
    let updated_raw = furniture::update(
        &plan_path,
        &wardrobe_id,
        None,
        &ParametricPatch {
            width_mm: Some(2200.0),
            depth_mm: Some(650.0),
            height_mm: Some(2200.0),
            doors: Some(AutoCount::Auto),
            door_mechanism: Some(DoorMechanism::Sliding),
            front_style: Some(FrontStyle::Louvered),
            handle_style: Some(HandleStyle::Recessed),
            base_style: Some(BaseStyle::Legs),
            bottom_drawers: Some(2),
            detail: Some(DetailLevel::Detailed),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    let updated: Value = serde_json::from_str(&updated_raw).unwrap();
    assert_eq!(updated["resolved"]["resolvedDoors"], 3);

    // Recolor parametric Wardrobe material slots via CLI.
    domowik_cli::appearance::asset(
        &plan_path,
        &wardrobe_id,
        &["frame=#5D402C".into(), "doors=#704E36".into()],
        false,
    )
    .unwrap();

    // Place imported GLB, OBJ, and USDA models into the SAME plan via MCP.
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), Some(plan_path.clone())).unwrap();
    let glb_placed = mcp_call(
        &cfg,
        "furniture_edit",
        json!({
            "action": "place",
            "model_path": glb_path.to_str().unwrap(),
            "position_mm": [3200.0, 1200.0],
            "name": "Imported GLB"
        }),
    );
    let glb_id = glb_placed["instanceId"].as_str().unwrap().to_owned();
    let obj_placed = mcp_call(
        &cfg,
        "furniture_edit",
        json!({
            "action": "place",
            "model_path": obj_path.to_str().unwrap(),
            "position_mm": [3200.0, 2600.0],
            "name": "Imported OBJ"
        }),
    );
    assert!(obj_placed["instanceId"].is_string());
    let usda_placed = mcp_call(
        &cfg,
        "furniture_edit",
        json!({
            "action": "place",
            "model_path": usda_path.to_str().unwrap(),
            "position_mm": [1200.0, 2800.0],
            "name": "Imported USDA"
        }),
    );
    assert!(usda_placed["instanceId"].is_string());

    // Place a second parametric wardrobe via MCP.
    let mcp_param = mcp_call(
        &cfg,
        "furniture_edit",
        json!({
            "action": "place_parametric",
            "archetype": "wardrobe",
            "preset": "single",
            "position_mm": [2200.0, 3200.0],
            "name": "Guest Closet"
        }),
    );
    let guest_id = mcp_param["instanceId"].as_str().unwrap().to_owned();

    // Inspect mixed furniture list via MCP.
    let inspect = mcp_call(&cfg, "plan_inspect", json!({ "kind": "furniture" }));
    assert_eq!(inspect["instances"].as_array().unwrap().len(), 5);
    assert!(inspect["parametricArchetypes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == "wardrobe"));

    // Export mixed plan to SVG, PNG, and USDZ.
    let svg_path = dir.path().join("room.svg");
    let png_path = dir.path().join("room.png");
    let usdz_path = dir.path().join("room.usdz");
    domowik_cli::cmd_export_svg(&plan_path, &svg_path, None).unwrap();
    domowik_cli::cmd_export_png(&plan_path, &png_path, None, 0.2, false).unwrap();
    domowik_cli::cmd_export_usdz(&plan_path, &usdz_path).unwrap();
    let svg_text = std::fs::read_to_string(&svg_path).unwrap();
    assert!(
        svg_text.contains("Master Wardrobe") && svg_text.contains(&wardrobe_id),
        "SVG should contain parametric wardrobe footprint"
    );
    assert!(
        svg_text.contains("<line"),
        "SVG should include parametric schematic lines"
    );
    assert!(std::fs::metadata(&png_path).unwrap().len() > 200);
    assert!(std::fs::metadata(&usdz_path).unwrap().len() > 500);

    // Replace parametric Guest Closet -> imported GLB (KeepCurrent), then undo back to parametric!
    let replaced_to_model = furniture::replace(
        &plan_path,
        &guest_id,
        Some(&glb_path),
        None,
        None,
        &ParametricPatch::default(),
        ReplaceSizingMode::KeepCurrent,
        90.0,
        Some("Swapped Cabinet".into()),
        true,
    )
    .unwrap();
    let replaced_val: Value = serde_json::from_str(&replaced_to_model).unwrap();
    assert_eq!(replaced_val["isParametric"], false);
    assert!(replaced_val["digest"].is_string());

    // Undo restores the original parametric Guest Closet in one step.
    domowik_cli::cmd_undo(&plan_path).unwrap();
    let plan_after_undo = Plan::open(&plan_path).unwrap();
    let guest_inst = plan_after_undo
        .document()
        .asset_instance(uuid::Uuid::parse_str(&guest_id).unwrap())
        .unwrap();
    assert!(guest_inst.is_parametric());
    assert_eq!(
        guest_inst.parametric().unwrap().dimensions_mm(),
        [600.0, 600.0, 2000.0]
    );

    // Replace imported GLB -> parametric Wardrobe via MCP, then verify reopen & compaction!
    let swapped_to_param = mcp_call(
        &cfg,
        "furniture_edit",
        json!({
            "action": "replace",
            "instance": glb_id,
            "archetype": "wardrobe",
            "width_mm": 1500.0,
            "depth_mm": 600.0,
            "height_mm": 2100.0,
            "name": "Upgraded Wardrobe"
        }),
    );
    assert_eq!(swapped_to_param["isParametric"], true);

    // Compact and verify schema 0.4 plan still validates and reopens cleanly.
    domowik_cli::cmd_compact(
        &plan_path,
        domowik_cli::CompactOptions {
            dry_run: false,
            assert_local_only: true,
            json: false,
        },
    )
    .unwrap();
    domowik_cli::cmd_validate(&plan_path).unwrap();
    let reopened = read_package(&plan_path).unwrap();
    assert_eq!(reopened.manifest.format_version, "0.4");
    assert_eq!(reopened.snapshot.asset_instances.len(), 5);
}

#[test]
fn cli_binary_furniture_replace_help_and_default_tint_and_edge_regressions() {
    let dir = tempfile::tempdir().unwrap();
    let plan_path = dir.path().join("edge.domo");
    let glb_path = dir.path().join("box.glb");
    std::fs::write(&glb_path, minimal_glb()).unwrap();

    // Finding #1: `domowik furniture replace --help` must parse without clap panic.
    let bin = env!("CARGO_BIN_EXE_domowik");
    let help = std::process::Command::new(bin)
        .args(["furniture", "replace", "--help"])
        .output()
        .expect("run domowik binary");
    assert!(
        help.status.success(),
        "furniture replace --help failed: {}",
        String::from_utf8_lossy(&help.stderr)
    );

    // Create plan, place wardrobe, test CLI binary `furniture replace` and `default` tint.
    domowik_cli::cmd_new(&plan_path, false).unwrap();
    let placed_raw = furniture::place(
        &plan_path,
        "wardrobe",
        [1000.0, 1000.0],
        0.0,
        None,
        Some("Closet".into()),
        &ParametricPatch::default(),
        true,
    )
    .unwrap();
    let placed: Value = serde_json::from_str(&placed_raw).unwrap();
    let id = placed["instanceId"].as_str().unwrap().to_owned();

    // Finding #13: CLI and MCP accept `default=#RRGGBB` and `default=original` on parametric assets.
    domowik_cli::appearance::asset(&plan_path, &id, &["default=#334455".into()], false).unwrap();
    domowik_cli::appearance::asset(&plan_path, &id, &["default=original".into()], false).unwrap();

    // Execute real `domowik furniture replace` binary command.
    let rep = std::process::Command::new(bin)
        .args([
            "furniture",
            "replace",
            plan_path.to_str().unwrap(),
            &id,
            "--model",
            glb_path.to_str().unwrap(),
            "--sizing",
            "keep-current",
        ])
        .output()
        .expect("run domowik furniture replace");
    assert!(
        rep.status.success(),
        "furniture replace failed: {}",
        String::from_utf8_lossy(&rep.stderr)
    );

    // Finding #4: exact float dimensions near threshold produce distinct geometry keys.
    let a = domowik_format::ParametricAsset::wardrobe(
        domowik_format::WardrobeParams {
            width_mm: 1149.96,
            ..Default::default()
        },
        None,
    );
    let b = domowik_format::ParametricAsset::wardrobe(
        domowik_format::WardrobeParams {
            width_mm: 1150.0,
            ..Default::default()
        },
        None,
    );
    assert_ne!(a.geometry_key(), b.geometry_key());

    // Finding #3: legacy model with opaque `source` or `source: null` preserves unknown field,
    // while source-only placeholder without digest is rejected.
    let legacy_opaque: domowik_format::AssetInstance = serde_json::from_value(json!({
        "id": uuid::Uuid::now_v7(),
        "levelId": uuid::Uuid::now_v7(),
        "digest": format!("sha256:{}", "b".repeat(64)),
        "source": {"vendor": "legacy"},
        "transform": {"translationMm": [0.0, 0.0], "rotationDeg": 0.0, "scaleUniform": 1.0}
    }))
    .expect("legacy opaque source must deserialize");
    assert_eq!(
        legacy_opaque.unknown.get("source"),
        Some(&json!({"vendor": "legacy"}))
    );
    let legacy_null: domowik_format::AssetInstance = serde_json::from_value(json!({
        "id": uuid::Uuid::now_v7(),
        "levelId": uuid::Uuid::now_v7(),
        "digest": format!("sha256:{}", "b".repeat(64)),
        "source": null,
        "transform": {"translationMm": [0.0, 0.0], "rotationDeg": 0.0, "scaleUniform": 1.0}
    }))
    .expect("legacy null source must deserialize");
    assert_eq!(legacy_null.unknown.get("source"), Some(&Value::Null));
    assert!(
        serde_json::from_value::<domowik_format::AssetInstance>(json!({
            "id": uuid::Uuid::now_v7(),
            "levelId": uuid::Uuid::now_v7(),
            "source": {"kind": "placeholder"},
            "transform": {"translationMm": [0.0, 0.0], "rotationDeg": 0.0, "scaleUniform": 1.0}
        }))
        .is_err(),
        "source-only placeholder without digest must be rejected"
    );

    // Finding #8: replacing a FloorSurface rug with a Wardrobe restores standing Floor attachment.
    let mut doc = domowik_format::Document::with_ground_floor();
    let lvl = doc.levels[0].id;
    let rug_id = uuid::Uuid::now_v7();
    doc.asset_instances.push(domowik_format::AssetInstance {
        id: rug_id,
        level_id: lvl,
        source: domowik_format::AssetSource::from_legacy_digest(format!(
            "sha256:{}",
            "c".repeat(64)
        )),
        transform: domowik_format::InstanceTransform::default(),
        display_name: Some("Area Rug".into()),
        attachment: Some(domowik_format::AssetAttachment::FloorSurface { thickness_mm: 12.0 }),
        role: Some(domowik_format::AssetRole::Rug),
        unknown: Default::default(),
    });
    let mut session = domowik_document::session::Session::open_snapshot(
        uuid::Uuid::now_v7(),
        doc,
        &Default::default(),
        &[],
        vec![],
    )
    .unwrap();
    let ops = domowik_edit::furniture::replace_asset_source(
        session.document(),
        rug_id,
        None,
        domowik_edit::furniture::ReplaceSourceTarget::Parametric {
            spec: domowik_format::ParametricAsset::from_archetype("wardrobe", None).unwrap(),
            rotation_delta_deg: 0.0,
            display_name: Some("Wardrobe".into()),
        },
    )
    .unwrap();
    session.commit(ops).unwrap();
    let inst = session.document().asset_instance(rug_id).unwrap();
    assert_eq!(
        inst.attachment,
        Some(domowik_format::AssetAttachment::Floor)
    );
    assert_eq!(inst.role, Some(domowik_format::AssetRole::Furniture));
    let dims = domowik_format::layout::resolve_asset_dimensions(inst, None, [1000.0, 1000.0], None);
    assert_eq!(dims.scaled_mm[2], 2100.0);
}
