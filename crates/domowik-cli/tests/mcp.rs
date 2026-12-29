//! End-to-end tests for the local stdio MCP server (`domowik mcp`).

use domowik_cli::mcp::{handle_line, run_stdio, McpConfig};
use serde_json::{json, Value};
use std::io::{BufReader, Cursor, Write};
use std::process::{Command, Stdio};
use tempfile::tempdir;

fn send(config: &McpConfig, req: Value) -> Value {
    let line = serde_json::to_string(&req).expect("serialize request");
    let resp = handle_line(config, &line).expect("expected JSON-RPC response");
    serde_json::to_value(resp).expect("serialize response")
}

fn call_tool(config: &McpConfig, id: i64, name: &str, arguments: Value) -> Value {
    let resp = send(
        config,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
            }
        }),
    );
    assert!(
        resp.get("error").is_none(),
        "unexpected JSON-RPC error for {name}: {resp}"
    );
    resp["result"].clone()
}

fn tool_text_json(result: &Value) -> Value {
    let text = result["content"][0]["text"]
        .as_str()
        .expect("first content block is text");
    serde_json::from_str(text).unwrap_or_else(|e| panic!("expected JSON text, got {text:?}: {e}"))
}

#[test]
fn protocol_lifecycle_tool_catalog_prompts_and_resources() {
    let dir = tempdir().unwrap();
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), None).unwrap();

    // Initialize negotiation.
    let init = send(
        &cfg,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "0.1" }
            }
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "domowik");
    assert!(init["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("domowik://guide/commands"));

    // Notification produces no response.
    assert!(handle_line(
        &cfg,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .is_none());

    // Ping succeeds.
    assert_eq!(
        send(&cfg, json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }))["result"],
        json!({})
    );

    // JSON-RPC error code classification.
    let parse_err = serde_json::to_value(handle_line(&cfg, "{not valid json").unwrap()).unwrap();
    assert_eq!(parse_err["error"]["code"], -32700);
    assert_eq!(parse_err["id"], Value::Null);

    let invalid_req =
        serde_json::to_value(handle_line(&cfg, r#"{"jsonrpc":"2.0","id":7}"#).unwrap()).unwrap();
    assert_eq!(invalid_req["error"]["code"], -32600);
    assert_eq!(invalid_req["id"], 7);

    let non_obj = serde_json::to_value(handle_line(&cfg, "[]").unwrap()).unwrap();
    assert_eq!(non_obj["error"]["code"], -32600);

    let bad_id = serde_json::to_value(
        handle_line(&cfg, r#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#).unwrap(),
    )
    .unwrap();
    assert_eq!(bad_id["error"]["code"], -32600);

    let null_id = serde_json::to_value(
        handle_line(&cfg, r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#)
            .expect("explicit null id must return -32600, not be dropped"),
    )
    .unwrap();
    assert_eq!(null_id["error"]["code"], -32600);

    // Unknown method & unknown tool.
    assert_eq!(
        send(
            &cfg,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "nope/method" })
        )["error"]["code"],
        -32601
    );
    assert_eq!(
        send(
            &cfg,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "no_such_tool", "arguments": {} }
            })
        )["error"]["code"],
        -32602
    );

    // Compact 10-tool catalog and conservative annotations.
    let listed = send(
        &cfg,
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" }),
    );
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 10, "expected exactly 10 compact tools");
    let find_tool = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("missing tool {name}"))
    };

    assert_eq!(
        find_tool("plan_inspect")["annotations"]["readOnlyHint"],
        true
    );
    assert_eq!(
        find_tool("plan_clearance")["annotations"]["readOnlyHint"],
        true
    );
    let render_png = find_tool("plan_render_png");
    assert_eq!(render_png["annotations"]["readOnlyHint"], true);
    assert!(render_png["inputSchema"]["properties"]
        .get("out_path")
        .is_none());
    assert_eq!(
        find_tool("wall_edit")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find_tool("furniture_edit")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find_tool("plan_edit")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find_tool("plan_edit")["annotations"]["idempotentHint"],
        false
    );
    assert_eq!(
        find_tool("plan_place_room")["annotations"]["readOnlyHint"],
        false
    );
    assert_eq!(
        find_tool("plan_new")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find_tool("plan_undo")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find_tool("plan_undo")["annotations"]["idempotentHint"],
        false
    );
    assert_eq!(
        find_tool("plan_export")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find_tool("plan_export")["annotations"]["idempotentHint"],
        true
    );

    // Prompts & resources (including zero-cost command reference).
    let prompts = send(
        &cfg,
        json!({ "jsonrpc": "2.0", "id": 6, "method": "prompts/list" }),
    );
    assert_eq!(prompts["result"]["prompts"][0]["name"], "draft_floor_plan");

    let prompt = send(
        &cfg,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "prompts/get",
            "params": { "name": "draft_floor_plan", "arguments": { "plan_path": "flat.domo" } }
        }),
    );
    assert!(prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("flat.domo"));

    let resources = send(
        &cfg,
        json!({ "jsonrpc": "2.0", "id": 8, "method": "resources/list" }),
    );
    let uris: Vec<&str> = resources["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert!(uris.contains(&"domowik://guide/drafting"));
    assert!(uris.contains(&"domowik://guide/commands"));

    let cmd_ref = send(
        &cfg,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "resources/read",
            "params": { "uri": "domowik://guide/commands" }
        }),
    );
    assert!(cmd_ref["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("stair.from_room"));
}

#[test]
fn full_flat_drafting_inspect_render_png_and_safe_exports() {
    let dir = tempdir().unwrap();
    let plan_path = dir.path().join("flat.domo");
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), Some(plan_path.clone())).unwrap();

    // 1. Create plan (omitting `path` uses --plan).
    let created = call_tool(&cfg, 1, "plan_new", json!({}));
    assert!(
        created.get("isError").is_none(),
        "plan_new failed: {created}"
    );

    // 2. Draft the 9x7 m flat in ONE atomic `plan_edit` call.
    let batch = call_tool(
        &cfg,
        2,
        "plan_edit",
        json!({
            "commands": [
                { "type": "wall.add", "startMm": [0, 0], "endMm": [9000, 0], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [9000, 0], "endMm": [9000, 7000], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [9000, 7000], "endMm": [0, 7000], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [0, 7000], "endMm": [0, 0], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [5000, 0], "endMm": [5000, 7000], "thicknessMm": 120 },
                { "type": "wall.add", "startMm": [5000, 2500], "endMm": [9000, 2500], "thicknessMm": 120 },
                { "type": "opening.add", "wall": "7000,0", "kind": "door", "widthMm": 1000 },
                { "type": "opening.add", "wall": "6000,2500", "kind": "door", "widthMm": 800 },
                { "type": "opening.add", "wall": "5000,1250", "kind": "door", "widthMm": 800 },
                { "type": "opening.add", "wall": "0,3500", "kind": "window", "widthMm": 1500 },
                { "type": "opening.add", "wall": "7000,7000", "kind": "window", "widthMm": 1200 },
                { "type": "room.add", "seedMm": [2500, 3500], "name": "Living room" },
                { "type": "room.add", "seedMm": [7000, 1250], "name": "Hallway" },
                { "type": "room.add", "seedMm": [7000, 4750], "name": "Bedroom" }
            ]
        }),
    );
    assert!(batch.get("isError").is_none(), "plan_edit failed: {batch}");
    let batch_json = tool_text_json(&batch);
    assert_eq!(batch_json["saved"], true);
    assert_eq!(batch_json["succeeded"], 14);
    assert_eq!(batch_json["applied"], 14);

    // 3. Dedicated `wall_edit` moves the hallway wall from y=2500 to y=2000.
    let moved = call_tool(
        &cfg,
        3,
        "wall_edit",
        json!({
            "action": "set",
            "wall": "6000,2500",
            "start_mm": [5000, 2000],
            "end_mm": [9000, 2000]
        }),
    );
    assert!(moved.get("isError").is_none(), "wall_edit failed: {moved}");

    // 4. Inspect info, check, and validate via `plan_inspect`.
    let info = tool_text_json(&call_tool(
        &cfg,
        4,
        "plan_inspect",
        json!({ "kind": "info" }),
    ));
    let level0 = &info["levels"][0];
    let total_openings: usize = level0["walls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["openings"].as_array().unwrap().len())
        .sum();
    assert_eq!(total_openings, 5);
    assert_eq!(level0["rooms"].as_array().unwrap().len(), 3);

    let checked = tool_text_json(&call_tool(
        &cfg,
        5,
        "plan_inspect",
        json!({ "kind": "check" }),
    ));
    let warnings = checked["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["severity"] == "warning")
        .count();
    assert_eq!(warnings, 0, "expected zero warnings: {checked}");

    let validated = call_tool(&cfg, 6, "plan_inspect", json!({ "kind": "validate" }));
    assert!(validated.get("isError").is_none());

    // 5. Inline read-only PNG review render.
    let rendered = call_tool(&cfg, 7, "plan_render_png", json!({ "review": true }));
    assert!(
        rendered.get("isError").is_none(),
        "render failed: {rendered}"
    );
    let blocks = rendered["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["mimeType"], "image/png");
    assert!(blocks[1]["data"]
        .as_str()
        .unwrap()
        .starts_with("iVBORw0KGgo"));

    // 6. Export PNG, SVG, USDZ and verify source-plan overwrite protection.
    for (id, fmt, out) in [
        (8, "png", "review.png"),
        (9, "svg", "flat.svg"),
        (10, "usdz", "flat.usdz"),
    ] {
        let res = call_tool(
            &cfg,
            id,
            "plan_export",
            json!({ "format": fmt, "review": true, "out_path": out }),
        );
        assert!(res.get("isError").is_none(), "{fmt} export failed: {res}");
        assert!(dir.path().join(out).exists());
    }

    let before_bytes = std::fs::read(&plan_path).unwrap();
    let self_overwrite = call_tool(
        &cfg,
        11,
        "plan_export",
        json!({ "format": "png", "out_path": "flat.domo" }),
    );
    assert_eq!(self_overwrite["isError"], true);
    assert_eq!(std::fs::read(&plan_path).unwrap(), before_bytes);

    #[cfg(unix)]
    {
        let alias = dir.path().join("alias.domo");
        std::os::unix::fs::symlink(&plan_path, &alias).unwrap();
        let via_alias = call_tool(
            &cfg,
            12,
            "plan_export",
            json!({ "format": "svg", "out_path": "alias.domo" }),
        );
        assert_eq!(via_alias["isError"], true);
        assert_eq!(std::fs::read(&plan_path).unwrap(), before_bytes);

        let hardlink = dir.path().join("hardlink.domo");
        std::fs::hard_link(&plan_path, &hardlink).unwrap();
        let via_hardlink = call_tool(
            &cfg,
            13,
            "plan_export",
            json!({ "format": "usdz", "out_path": "hardlink.domo" }),
        );
        assert_eq!(via_hardlink["isError"], true);
        assert_eq!(std::fs::read(&plan_path).unwrap(), before_bytes);
    }

    // 7. Live default-plan resource.
    let info_res = send(
        &cfg,
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "resources/read",
            "params": { "uri": "domowik://plan/info" }
        }),
    );
    let parsed_info: Value =
        serde_json::from_str(info_res["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        parsed_info["levels"][0]["rooms"].as_array().unwrap().len(),
        3
    );
}

#[test]
fn furniture_edit_place_move_wall_attach_and_remove() {
    let dir = tempdir().unwrap();
    let plan_path = dir.path().join("furnished.domo");
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), Some(plan_path.clone())).unwrap();

    call_tool(&cfg, 1, "plan_new", json!({}));
    call_tool(
        &cfg,
        2,
        "plan_edit",
        json!({
            "commands": [
                { "type": "wall.add", "startMm": [0, 0], "endMm": [4000, 0], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [4000, 0], "endMm": [4000, 3000], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [4000, 3000], "endMm": [0, 3000], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [0, 3000], "endMm": [0, 0], "thicknessMm": 200 }
            ]
        }),
    );

    // Embed a real GLB model from the welcome-home example, plus a non-model blob
    // to verify non-model digests are rejected by furniture placement.
    let example_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/welcome-home/welcome-home.domo");
    let example_pkg = domowik_container::read_package(&example_src).unwrap();
    let (digest, glb_bytes) = example_pkg
        .assets
        .iter()
        .find(|(_, b)| domowik_models::dimensions(b).is_ok())
        .map(|(d, b)| (d.clone(), b.clone()))
        .expect("welcome-home has a decodable GLB model");
    let non_model_bytes = b"not-a-3d-model-just-png-or-text".to_vec();
    let non_model_digest = domowik_container::digest_of(&non_model_bytes);
    let mut plan = domowik_cli::Plan::open(&plan_path).unwrap();
    plan.assets.insert(digest.clone(), glb_bytes);
    plan.assets
        .insert(non_model_digest.clone(), non_model_bytes);
    plan.save().unwrap();

    // Non-model embedded digest is refused.
    let bad_blob = call_tool(
        &cfg,
        29,
        "furniture_edit",
        json!({
            "action": "place",
            "digest": non_model_digest,
            "position_mm": [2000, 1500]
        }),
    );
    assert_eq!(bad_blob["isError"], true);

    // Unknown digest is refused.
    let bad_digest = call_tool(
        &cfg,
        3,
        "furniture_edit",
        json!({
            "action": "place",
            "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "position_mm": [2000, 1500]
        }),
    );
    assert_eq!(bad_digest["isError"], true);

    // Place a sofa.
    let placed = call_tool(
        &cfg,
        4,
        "furniture_edit",
        json!({
            "action": "place",
            "digest": digest,
            "position_mm": [2000, 1500],
            "rotation_deg": 90,
            "scale": 1.0,
            "name": "Sofa",
            "role": "furniture"
        }),
    );
    assert!(placed.get("isError").is_none(), "place failed: {placed}");
    let placed_json = tool_text_json(&placed);
    let short_id = placed_json["shortId"].as_str().unwrap().to_owned();

    // Verify the placed asset digest was registered in manifest.asset_root.
    let reloaded = domowik_cli::Plan::open(&plan_path).unwrap();
    assert!(
        reloaded
            .manifest
            .asset_root
            .iter()
            .any(|r| r.digest == digest),
        "placed furniture digest must be registered in manifest.asset_root"
    );

    // Placing via model_path must write the unified furniture-model descriptor
    // contract (purpose = "furniture-model", accurate mediaType, encoding = "identity", optional).
    let glb_file = dir.path().join("imported-chair.glb");
    std::fs::write(&glb_file, example_pkg.assets.get(&digest).unwrap()).unwrap();
    let mut path_plan_path = dir.path().join("mcp-model-import.domo");
    let path_cfg =
        McpConfig::new(Some(dir.path().to_path_buf()), Some(path_plan_path.clone())).unwrap();
    call_tool(&path_cfg, 100, "plan_new", json!({}));
    let by_path = call_tool(
        &path_cfg,
        101,
        "furniture_edit",
        json!({
            "action": "place",
            "model_path": glb_file.to_string_lossy(),
            "position_mm": [1000, 1000],
            "name": "Imported Chair"
        }),
    );
    assert!(
        by_path.get("isError").is_none(),
        "place by model_path failed: {by_path}"
    );
    let path_pkg = domowik_container::read_package(&path_plan_path).unwrap();
    let desc = path_pkg
        .descriptors
        .get(&digest)
        .expect("descriptor written for MCP model_path import");
    assert_eq!(desc["purpose"], "furniture-model");
    assert_eq!(desc["mediaType"], "model/gltf-binary");
    assert_eq!(desc["encoding"], "identity");
    assert_eq!(desc["requirement"], "optional");
    let _ = &mut path_plan_path;

    // Inspect furniture lists both the instance and the embedded asset.
    let furn = tool_text_json(&call_tool(
        &cfg,
        5,
        "plan_inspect",
        json!({ "kind": "furniture" }),
    ));
    assert_eq!(furn["instances"].as_array().unwrap().len(), 1);
    assert_eq!(furn["instances"][0]["name"], "Sofa");
    assert_eq!(furn["embeddedAssets"].as_array().unwrap().len(), 1);

    // Move and rotate the sofa by name.
    let moved = call_tool(
        &cfg,
        6,
        "furniture_edit",
        json!({
            "action": "move",
            "instance": "Sofa",
            "position_mm": [1800, 1200],
            "rotation_deg": 180,
            "name": "Main Sofa"
        }),
    );
    assert!(moved.get("isError").is_none(), "move failed: {moved}");
    let moved_json = tool_text_json(&moved);
    assert_eq!(moved_json["translationMm"], json!([1800.0, 1200.0]));
    assert_eq!(moved_json["rotationDeg"], 180.0);
    assert_eq!(moved_json["name"], "Main Sofa");

    // Mount onto the south wall (2000,0) as a wall-mounted fixture.
    let attached = call_tool(
        &cfg,
        7,
        "furniture_edit",
        json!({
            "action": "attach",
            "instance": short_id,
            "mount": "wall",
            "wall": "2000,0",
            "side": "left",
            "elevation_mm": 1200
        }),
    );
    assert!(
        attached.get("isError").is_none(),
        "attach failed: {attached}"
    );
    let attached_json = tool_text_json(&attached);
    let u = attached_json["attachment"]["u"]
        .as_f64()
        .expect("wall attachment u");
    assert!(
        (u - 0.5).abs() < 1e-6,
        "midpoint 2000,0 on 4000mm wall must normalize to u=0.5, got {u}"
    );

    // Free-moving a wall-mounted item is refused so attachment never desyncs.
    let blocked_move = call_tool(
        &cfg,
        8,
        "furniture_edit",
        json!({
            "action": "move",
            "instance": short_id,
            "position_mm": [1000, 1000]
        }),
    );
    assert_eq!(blocked_move["isError"], true);

    // Scaling a wall-mounted item applies uniform scale ONCE and returns the
    // updated resolved translationMm (not the stale fallback transform).
    let scaled_wall = call_tool(
        &cfg,
        85,
        "furniture_edit",
        json!({
            "action": "move",
            "instance": short_id,
            "scale": 2.0
        }),
    );
    assert!(
        scaled_wall.get("isError").is_none(),
        "scaling wall-mounted item failed: {scaled_wall}"
    );
    let scaled_json = tool_text_json(&scaled_wall);
    let scaled_y = scaled_json["translationMm"][1].as_f64().unwrap();
    let scaled_depth = scaled_json["footprintMm"][1].as_f64().unwrap();
    // South wall y=0, thickness=200 (left face at y=+100), center = 100 + scaled_depth/2.
    assert!(
        (scaled_y - (100.0 + scaled_depth / 2.0)).abs() < 1e-3,
        "expected wall-mounted center y={}, got {scaled_y} (scaled_depth={scaled_depth})",
        100.0 + scaled_depth / 2.0
    );

    // Detach to floor, then remove.
    let detached = call_tool(
        &cfg,
        9,
        "furniture_edit",
        json!({ "action": "attach", "instance": short_id, "mount": "floor" }),
    );
    assert!(detached.get("isError").is_none());

    let removed = call_tool(
        &cfg,
        10,
        "furniture_edit",
        json!({ "action": "remove", "instance": short_id }),
    );
    assert!(removed.get("isError").is_none());

    let after = tool_text_json(&call_tool(
        &cfg,
        11,
        "plan_inspect",
        json!({ "kind": "furniture" }),
    ));
    assert_eq!(after["instances"].as_array().unwrap().len(), 0);
}

#[test]
fn plan_edit_atomicity_noop_handling_and_strict_argument_checks() {
    let dir = tempdir().unwrap();
    let plan_path = dir.path().join("atomic.domo");
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), Some(plan_path.clone())).unwrap();

    call_tool(&cfg, 1, "plan_new", json!({}));
    call_tool(
        &cfg,
        2,
        "plan_edit",
        json!({
            "commands": [
                { "type": "wall.add", "startMm": [0, 0], "endMm": [4000, 0] },
                { "type": "wall.add", "startMm": [4000, 0], "endMm": [4000, 3000] }
            ]
        }),
    );

    let before_bytes = std::fs::read(&plan_path).unwrap();

    // Ambiguous junction point aborts atomically and returns candidates.
    let failed_batch = call_tool(
        &cfg,
        3,
        "plan_edit",
        json!({
            "commands": [
                { "type": "wall.add", "startMm": [0, 0], "endMm": [0, 3000] },
                { "type": "opening.add", "wall": "4000,0", "kind": "door" }
            ],
            "stop_on_error": true
        }),
    );
    assert_eq!(failed_batch["isError"], true);
    let body = tool_text_json(&failed_batch);
    assert_eq!(body["saved"], false);
    assert_eq!(body["failedAt"], 1);
    assert!(body["steps"][1]["candidates"]
        .as_array()
        .is_some_and(|c| c.len() == 2));
    assert_eq!(std::fs::read(&plan_path).unwrap(), before_bytes);

    // Empty-stack undo inside plan_edit reports applied=false, saved=false.
    let noop_batch = call_tool(
        &cfg,
        4,
        "plan_edit",
        json!({ "commands": [{ "type": "undo" }] }),
    );
    assert!(noop_batch.get("isError").is_none());
    let noop_body = tool_text_json(&noop_batch);
    assert_eq!(noop_body["saved"], false);
    assert_eq!(noop_body["applied"], 0);
    assert_eq!(noop_body["steps"][0]["applied"], false);
    assert_eq!(std::fs::read(&plan_path).unwrap(), before_bytes);

    // Explicit whitespace path, null path, null arguments, and leading-space path checks.
    assert_eq!(
        call_tool(&cfg, 5, "plan_new", json!({ "path": "   ", "force": true }))["isError"],
        true
    );
    assert_eq!(
        send(
            &cfg,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "plan_new", "arguments": { "path": null, "force": true } }
            })
        )["error"]["code"],
        -32602
    );
    assert_eq!(
        send(
            &cfg,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": { "name": "plan_undo", "arguments": null }
            })
        )["error"]["code"],
        -32602
    );
    assert_eq!(
        call_tool(&cfg, 8, "plan_inspect", json!({ "path": " atomic.domo" }))["isError"],
        true
    );
    assert_eq!(std::fs::read(&plan_path).unwrap(), before_bytes);
}

#[test]
fn room_fragment_sills_colors_and_stairs_via_plan_edit() {
    let dir = tempdir().unwrap();
    let plan_path = dir.path().join("house.domo");
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), Some(plan_path)).unwrap();

    call_tool(&cfg, 1, "plan_new", json!({}));

    let fragment = json!({
        "schemaVersion": 1,
        "name": "Studio",
        "verticesMm": [[0, 0], [4000, 0], [4000, 3000], [0, 3000]],
        "walls": [
            { "thicknessMm": 200 },
            { "thicknessMm": 200 },
            { "thicknessMm": 200 },
            { "thicknessMm": 200 }
        ],
        "openings": [
            { "wallIndex": 0, "kind": "door", "nearJambMm": 1550, "widthMm": 900, "heightMm": 2100 },
            { "wallIndex": 2, "kind": "window", "nearJambMm": 1400, "widthMm": 1200, "heightMm": 1200, "sillMm": 900 }
        ]
    });

    let dry = call_tool(
        &cfg,
        2,
        "plan_place_room",
        json!({ "fragment": fragment, "x_mm": 2000, "y_mm": 1500, "dry_run": true }),
    );
    assert!(dry.get("isError").is_none(), "dry_run failed: {dry}");
    assert_eq!(tool_text_json(&dry)["dryRun"], true);

    let placed = call_tool(
        &cfg,
        3,
        "plan_place_room",
        json!({ "fragment": fragment, "x_mm": 2000, "y_mm": 1500, "dry_run": false }),
    );
    assert!(placed.get("isError").is_none(), "place failed: {placed}");

    let info = tool_text_json(&call_tool(
        &cfg,
        4,
        "plan_inspect",
        json!({ "kind": "info" }),
    ));
    let ground_name = info["levels"][0]["name"].as_str().unwrap().to_owned();
    let openings: Vec<&Value> = info["levels"][0]["walls"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|w| w["openings"].as_array().unwrap().iter())
        .collect();
    let door_id = openings.iter().find(|o| o["kind"] == "door").unwrap()["shortId"]
        .as_str()
        .unwrap()
        .to_owned();
    let window_id = openings.iter().find(|o| o["kind"] == "window").unwrap()["shortId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Window sill, door glass style, room paint, upper level, level order, and staircase in ONE atomic plan_edit!
    let edit_res = call_tool(
        &cfg,
        5,
        "plan_edit",
        json!({
            "commands": [
                { "type": "window_sill.set", "window": window_id, "leftMm": 60, "rightMm": 40, "color": "#EFECE6" },
                { "type": "color.door", "door": door_id, "color": "#F2F0E8", "style": "glass" },
                { "type": "color.room", "room": "Studio", "color": "#D8CDB7" },
                { "type": "level.add", "name": "Upper", "elevationMm": 2800 },
                { "type": "level.order", "levels": ["Upper", ground_name.clone()] },
                {
                    "type": "stair.add",
                    "name": "Main Stairs",
                    "lowerLevel": ground_name,
                    "upperLevel": "Upper",
                    "lowerMm": [1000, 1000],
                    "upperMm": [3600, 1000],
                    "widthMm": 1000,
                    "risers": 14,
                    "guardHeightMm": 900,
                    "cutUpperFloor": true
                },
                { "type": "stair.set", "staircase": "Main Stairs", "widthMm": 1100 },
                { "type": "stair.remove", "staircase": "Main Stairs" }
            ]
        }),
    );
    assert!(
        edit_res.get("isError").is_none(),
        "plan_edit failed: {edit_res}"
    );

    let colors = tool_text_json(&call_tool(
        &cfg,
        6,
        "plan_inspect",
        json!({ "kind": "colors" }),
    ));
    assert_eq!(colors["doors"][0]["doorStyle"], "glass");
}

#[test]
fn root_sandbox_blocks_traversal_symlinks_and_outside_paths() {
    let outer = tempdir().unwrap();
    let root = outer.path().join("sandbox");
    std::fs::create_dir(&root).unwrap();
    let outside_file = outer.path().join("outside.domo");

    let cfg = McpConfig::new(Some(root.clone()), None).unwrap();

    assert_eq!(
        call_tool(&cfg, 1, "plan_new", json!({ "path": "../outside.domo" }))["isError"],
        true
    );
    assert!(!outside_file.exists());

    assert_eq!(
        call_tool(
            &cfg,
            2,
            "plan_new",
            json!({ "path": outside_file.to_str().unwrap() })
        )["isError"],
        true
    );
    assert!(!outside_file.exists());

    #[cfg(unix)]
    {
        let link = root.join("escape_link");
        std::os::unix::fs::symlink(outer.path(), &link).unwrap();
        assert_eq!(
            call_tool(
                &cfg,
                3,
                "plan_new",
                json!({ "path": "escape_link/outside.domo" })
            )["isError"],
            true
        );
        assert!(!outside_file.exists());

        // Dangling symlink refused on create and export.
        let dangling_plan = root.join("dangling.domo");
        let dangling_target = outer.path().join("pwn.domo");
        std::os::unix::fs::symlink(&dangling_target, &dangling_plan).unwrap();
        assert_eq!(
            call_tool(&cfg, 31, "plan_new", json!({ "path": "dangling.domo" }))["isError"],
            true
        );
        assert!(!dangling_target.exists());

        assert!(
            call_tool(&cfg, 32, "plan_new", json!({ "path": "src.domo" }))
                .get("isError")
                .is_none()
        );
        let dangling_png = root.join("dangling.png");
        let outside_png = outer.path().join("escaped.png");
        std::os::unix::fs::symlink(&outside_png, &dangling_png).unwrap();
        assert_eq!(
            call_tool(
                &cfg,
                33,
                "plan_export",
                json!({ "path": "src.domo", "format": "png", "out_path": "dangling.png" })
            )["isError"],
            true
        );
        assert!(!outside_png.exists());

        // Exporting onto "." (sandbox root dir) must fail without writing to parent dir.
        let before_outer: Vec<_> = std::fs::read_dir(outer.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            call_tool(
                &cfg,
                331,
                "plan_export",
                json!({ "path": "src.domo", "format": "svg", "out_path": "." })
            )["isError"],
            true
        );
        let after_outer: Vec<_> = std::fs::read_dir(outer.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(before_outer, after_outer);

        // In-root symlink save targets are rejected per FORMAT-SPEC S0.
        let src_bytes = std::fs::read(root.join("src.domo")).unwrap();
        let in_root_link = root.join("link_to_src.domo");
        std::os::unix::fs::symlink(root.join("src.domo"), &in_root_link).unwrap();
        assert_eq!(
            call_tool(
                &cfg,
                332,
                "plan_new",
                json!({ "path": "link_to_src.domo", "force": true })
            )["isError"],
            true
        );
        assert_eq!(
            call_tool(
                &cfg,
                333,
                "wall_edit",
                json!({
                    "path": "link_to_src.domo",
                    "action": "add",
                    "start_mm": [0, 0],
                    "end_mm": [3000, 0]
                })
            )["isError"],
            true
        );
        assert_eq!(std::fs::read(root.join("src.domo")).unwrap(), src_bytes);

        // Post-startup symlink swap on default --plan caught on tools & resources.
        let default_plan = root.join("default.domo");
        let cfg_with_plan = McpConfig::new(Some(root.clone()), Some(default_plan.clone())).unwrap();
        assert!(call_tool(&cfg_with_plan, 34, "plan_new", json!({}))
            .get("isError")
            .is_none());
        let secret_outside = outer.path().join("secret.domo");
        std::fs::copy(&default_plan, &secret_outside).unwrap();
        std::fs::remove_file(&default_plan).unwrap();
        std::os::unix::fs::symlink(&secret_outside, &default_plan).unwrap();

        assert_eq!(
            call_tool(&cfg_with_plan, 35, "plan_inspect", json!({}))["isError"],
            true
        );
        assert!(send(
            &cfg_with_plan,
            json!({
                "jsonrpc": "2.0",
                "id": 36,
                "method": "resources/read",
                "params": { "uri": "domowik://plan/info" }
            })
        )
        .get("error")
        .is_some());
        assert!(send(
            &cfg_with_plan,
            json!({
                "jsonrpc": "2.0",
                "id": 37,
                "method": "resources/read",
                "params": { "uri": "domowik://plan/check" }
            })
        )
        .get("error")
        .is_some());
    }

    assert!(call_tool(&cfg, 4, "plan_new", json!({ "path": "ok.domo" }))
        .get("isError")
        .is_none());
    assert!(root.join("ok.domo").exists());
}

#[test]
fn stdio_loop_respects_protocol_version_for_jsonrpc_batches() {
    let dir = tempdir().unwrap();
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), None).unwrap();

    // Under 2025-03-26, JSON-RPC batch arrays are supported; empty arrays fail with -32600.
    let input = concat!(
        "\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"[{"jsonrpc":"2.0","id":2,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/cancelled"},{"jsonrpc":"2.0","id":3,"method":"ping"}]"#,
        "\n",
        "[]\n"
    );
    let mut output = Vec::new();
    run_stdio(
        &cfg,
        BufReader::new(Cursor::new(input.as_bytes())),
        &mut output,
    )
    .unwrap();
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
    let batch = lines[1].as_array().expect("batch response array");
    assert_eq!(batch.len(), 2);
    assert_eq!(lines[2]["error"]["code"], -32600);

    // Under 2025-06-18 (where batching was removed), arrays are rejected with -32600.
    let v2025_06 = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        "\n",
        r#"[{"jsonrpc":"2.0","id":2,"method":"ping"}]"#,
        "\n"
    );
    let mut out2 = Vec::new();
    run_stdio(
        &cfg,
        BufReader::new(Cursor::new(v2025_06.as_bytes())),
        &mut out2,
    )
    .unwrap();
    let lines2: Vec<Value> = String::from_utf8(out2)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines2.len(), 2);
    assert_eq!(lines2[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(lines2[1]["error"]["code"], -32600);
}

#[test]
fn subprocess_domowik_mcp_binary_end_to_end() {
    let dir = tempdir().unwrap();
    let plan = dir.path().join("cli-mcp.domo");
    let bin = env!("CARGO_BIN_EXE_domowik");

    let mut child = Command::new(bin)
        .args([
            "mcp",
            "--root",
            dir.path().to_str().unwrap(),
            "--plan",
            plan.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn domowik mcp");

    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-06-18"}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"plan_new","arguments":{{}}}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"wall_edit","arguments":{{"action":"add","start_mm":[0,0],"end_mm":[4000,0],"thickness_mm":200}}}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"plan_inspect","arguments":{{"kind":"info"}}}}}}"#
        )
        .unwrap();
    }

    let out = child.wait_with_output().expect("wait for domowik mcp");
    assert!(
        out.status.success(),
        "domowik mcp failed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "expected clean stderr, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid JSON-RPC line"))
        .collect();
    assert_eq!(lines.len(), 4);
    let info: Value =
        serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(info["levels"][0]["walls"].as_array().unwrap().len(), 1);
    assert_eq!(info["levels"][0]["walls"][0]["lengthMm"], 4000.0);
}

#[test]
fn exhaustive_furniture_png_rendering_model_import_color_asset_and_all_remaining_actions() {
    let dir = tempdir().unwrap();
    let example_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/welcome-home/welcome-home.domo");
    let furnished_path = dir.path().join("welcome-home.domo");
    std::fs::copy(&example_src, &furnished_path).expect("copy welcome-home example");

    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), None).unwrap();

    // 1. Real furnished plan: plan_inspect(kind:'furniture') reports real footprints and decoded model dimensions.
    let furn = tool_text_json(&call_tool(
        &cfg,
        1,
        "plan_inspect",
        json!({ "path": "welcome-home.domo", "kind": "furniture" }),
    ));
    let instances = furn["instances"].as_array().unwrap();
    assert!(!instances.is_empty(), "expected furniture in welcome-home");
    let first = &instances[0];
    let first_id = first["shortId"].as_str().unwrap().to_owned();
    let fp = first["footprintMm"].as_array().unwrap();
    assert!(fp[0].as_f64().unwrap() > 0.0 && fp[1].as_f64().unwrap() > 0.0);
    assert!(first["heightMm"].as_f64().unwrap() > 0.0);
    let embedded = furn["embeddedAssets"].as_array().unwrap();
    assert!(
        embedded
            .iter()
            .any(|a| a["dimensionsMm"].as_array().is_some()),
        "expected decoded dimensionsMm on embedded GLB models"
    );

    // 2. plan_render_png renders furniture footprints visibly: moving an item changes the rendered PNG bytes!
    let png_before = call_tool(
        &cfg,
        2,
        "plan_render_png",
        json!({ "path": "welcome-home.domo", "review": true }),
    );
    let b64_before = png_before["content"][1]["data"]
        .as_str()
        .unwrap()
        .to_owned();

    let pos = first["translationMm"].as_array().unwrap();
    let moved = call_tool(
        &cfg,
        3,
        "furniture_edit",
        json!({
            "path": "welcome-home.domo",
            "action": "move",
            "instance": first_id,
            "position_mm": [pos[0].as_f64().unwrap() + 400.0, pos[1].as_f64().unwrap()],
            "rotation_deg": 45.0
        }),
    );
    assert!(moved.get("isError").is_none(), "move failed: {moved}");

    let png_after = call_tool(
        &cfg,
        4,
        "plan_render_png",
        json!({ "path": "welcome-home.domo", "review": true }),
    );
    let b64_after = png_after["content"][1]["data"].as_str().unwrap().to_owned();
    assert_ne!(
        b64_before, b64_after,
        "moving furniture must visibly change plan_render_png output"
    );

    // 3. Extract a real GLB model from welcome-home and import+place it on a brand-new plan via `model_path`.
    let pkg = domowik_container::read_package(&furnished_path).unwrap();
    let (sample_digest, sample_bytes) = pkg
        .assets
        .iter()
        .find(|(_, b)| domowik_models::dimensions(b).is_ok())
        .expect("welcome-home contains at least one decodable GLB");
    let model_file = dir.path().join("imported-piece.glb");
    std::fs::write(&model_file, sample_bytes).unwrap();

    call_tool(&cfg, 5, "plan_new", json!({ "path": "fresh.domo" }));
    let imported = call_tool(
        &cfg,
        6,
        "furniture_edit",
        json!({
            "path": "fresh.domo",
            "action": "place",
            "model_path": "imported-piece.glb",
            "position_mm": [1500, 1500],
            "rotation_deg": 30,
            "role": "furniture"
        }),
    );
    assert!(
        imported.get("isError").is_none(),
        "model_path import failed: {imported}"
    );
    let imported_json = tool_text_json(&imported);
    assert_eq!(imported_json["digest"], sample_digest.as_str());
    let imported_short_id = imported_json["shortId"].as_str().unwrap().to_owned();

    // Validate the plan after import and verify color.asset works on a real glTF material key!
    let valid_after_import = call_tool(
        &cfg,
        7,
        "plan_inspect",
        json!({ "path": "fresh.domo", "kind": "validate" }),
    );
    assert!(
        valid_after_import.get("isError").is_none(),
        "imported plan must validate cleanly: {valid_after_import}"
    );
    let color_info = tool_text_json(&call_tool(
        &cfg,
        8,
        "plan_inspect",
        json!({ "path": "fresh.domo", "kind": "colors" }),
    ));
    let mat_key = color_info["assets"][0]["materials"][0]["key"]
        .as_str()
        .expect("real GLB has at least one material key")
        .to_owned();
    let recolor = call_tool(
        &cfg,
        9,
        "plan_edit",
        json!({
            "path": "fresh.domo",
            "commands": [{
                "type": "color.asset",
                "asset": imported_short_id,
                "materials": [format!("{mat_key}=#336699")]
            }]
        }),
    );
    assert!(
        recolor.get("isError").is_none(),
        "color.asset failed: {recolor}"
    );

    // 4. Test all 5 wall_edit actions (add, set, reverse, detach, remove) + plan_undo.
    call_tool(&cfg, 10, "plan_new", json!({ "path": "walls.domo" }));
    assert!(call_tool(
        &cfg,
        11,
        "wall_edit",
        json!({ "path": "walls.domo", "action": "add", "start_mm": [0, 0], "end_mm": [4000, 0] })
    )
    .get("isError")
    .is_none());
    assert!(call_tool(
        &cfg,
        12,
        "wall_edit",
        json!({ "path": "walls.domo", "action": "add", "start_mm": [4000, 0], "end_mm": [4000, 3000] })
    )
    .get("isError")
    .is_none());
    assert!(call_tool(
        &cfg,
        13,
        "wall_edit",
        json!({ "path": "walls.domo", "action": "reverse", "wall": "2000,0" })
    )
    .get("isError")
    .is_none());
    assert!(call_tool(
        &cfg,
        14,
        "wall_edit",
        json!({ "path": "walls.domo", "action": "detach", "wall": "2000,0", "end": "start" })
    )
    .get("isError")
    .is_none());
    assert!(call_tool(
        &cfg,
        15,
        "wall_edit",
        json!({ "path": "walls.domo", "action": "remove", "wall": "2000,0" })
    )
    .get("isError")
    .is_none());
    let undone = call_tool(&cfg, 16, "plan_undo", json!({ "path": "walls.domo" }));
    assert!(
        undone.get("isError").is_none(),
        "plan_undo failed: {undone}"
    );
    let after_undo = tool_text_json(&call_tool(
        &cfg,
        17,
        "plan_inspect",
        json!({ "path": "walls.domo", "kind": "info" }),
    ));
    assert_eq!(
        after_undo["levels"][0]["walls"].as_array().unwrap().len(),
        2
    );

    // 5. Test plan_place_room via fragment_path + attach_wall + attach_opening.
    call_tool(&cfg, 18, "plan_new", json!({ "path": "snap.domo" }));
    let frag_a = json!({
        "schemaVersion": 1,
        "name": "RoomA",
        "verticesMm": [[0, 0], [4000, 0], [4000, 3000], [0, 3000]],
        "walls": [{ "thicknessMm": 200 }, { "thicknessMm": 200 }, { "thicknessMm": 200 }, { "thicknessMm": 200 }],
        "openings": [{ "wallIndex": 1, "kind": "door", "nearJambMm": 1050, "widthMm": 900, "heightMm": 2100 }]
    });
    let frag_b = json!({
        "schemaVersion": 1,
        "name": "RoomB",
        "verticesMm": [[0, 0], [3000, 0], [3000, 3000], [0, 3000]],
        "walls": [{ "thicknessMm": 200 }, { "thicknessMm": 200 }, { "thicknessMm": 200 }, { "thicknessMm": 200 }],
        "openings": [{ "wallIndex": 3, "kind": "door", "nearJambMm": 1050, "widthMm": 900, "heightMm": 2100 }]
    });
    std::fs::write(
        dir.path().join("room_a.domo-room.json"),
        serde_json::to_vec(&frag_a).unwrap(),
    )
    .unwrap();
    assert!(call_tool(
        &cfg,
        19,
        "plan_place_room",
        json!({
            "path": "snap.domo",
            "fragment_path": "room_a.domo-room.json",
            "x_mm": 2000,
            "y_mm": 1500
        })
    )
    .get("isError")
    .is_none());

    let snap_info = tool_text_json(&call_tool(
        &cfg,
        20,
        "plan_inspect",
        json!({ "path": "snap.domo", "kind": "info" }),
    ));
    let door_a = snap_info["levels"][0]["walls"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|w| w["openings"].as_array().unwrap().iter())
        .next()
        .unwrap()["shortId"]
        .as_str()
        .unwrap()
        .to_owned();
    let snapped = call_tool(
        &cfg,
        21,
        "plan_place_room",
        json!({
            "path": "snap.domo",
            "fragment": frag_b,
            "attach_opening": door_a,
            "fragment_opening_index": 0
        }),
    );
    assert!(
        snapped.get("isError").is_none(),
        "attach_opening failed: {snapped}"
    );

    // 6. Test stair.from_room via plan_edit.
    call_tool(&cfg, 22, "plan_new", json!({ "path": "stairs.domo" }));
    let stair_res = call_tool(
        &cfg,
        23,
        "plan_edit",
        json!({
            "path": "stairs.domo",
            "commands": [
                { "type": "level.add", "name": "Upper", "elevationMm": 2800 },
                { "type": "wall.add", "startMm": [0, 0], "endMm": [3000, 0], "level": "Upper" },
                { "type": "wall.add", "startMm": [3000, 0], "endMm": [3000, 1200], "level": "Upper" },
                { "type": "wall.add", "startMm": [3000, 1200], "endMm": [0, 1200], "level": "Upper" },
                { "type": "wall.add", "startMm": [0, 1200], "endMm": [0, 0], "level": "Upper" },
                { "type": "room.add", "seedMm": [1500, 600], "name": "Stairwell", "level": "Upper" },
                {
                    "type": "stair.from_room",
                    "room": "Stairwell",
                    "lowerLevel": "Level 1",
                    "upperEdge": "east",
                    "goingMm": 260,
                    "risers": 14,
                    "guardHeightMm": 900
                }
            ]
        }),
    );
    assert!(
        stair_res.get("isError").is_none(),
        "stair.from_room failed: {stair_res}"
    );
}

#[test]
fn mcp_plan_clearance_and_cli_clearance_end_to_end() {
    let dir = tempdir().unwrap();
    let cfg = McpConfig::new(Some(dir.path().to_path_buf()), None).unwrap();

    call_tool(&cfg, 1, "plan_new", json!({ "path": "room.domo" }));
    let built = call_tool(
        &cfg,
        2,
        "plan_edit",
        json!({
            "path": "room.domo",
            "commands": [
                { "type": "wall.add", "startMm": [0, 0], "endMm": [4000, 0], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [4000, 0], "endMm": [4000, 3000], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [4000, 3000], "endMm": [0, 3000], "thicknessMm": 200 },
                { "type": "wall.add", "startMm": [0, 3000], "endMm": [0, 0], "thicknessMm": 200 },
                { "type": "opening.add", "wall": "2000,0", "kind": "door", "widthMm": 900, "opensToward": "left", "hinge": "near-start", "swingDeg": 90 }
            ]
        }),
    );
    assert!(built.get("isError").is_none(), "room build failed: {built}");

    // Candidate check inside door swing (with explicit height_mm) -> blocked, manual provenance.
    let cand_blocked = call_tool(
        &cfg,
        3,
        "plan_clearance",
        json!({
            "path": "room.domo",
            "check_placement": {
                "width_mm": 600,
                "depth_mm": 400,
                "height_mm": 750,
                "x_mm": 1900,
                "y_mm": 600
            }
        }),
    );
    assert!(cand_blocked.get("isError").is_none());
    let cand_json = tool_text_json(&cand_blocked);
    assert_eq!(cand_json["mode"], "candidate");
    assert_eq!(cand_json["provenance"], "manual");
    assert_eq!(cand_json["thresholdMm"], 800.0);
    assert_eq!(cand_json["summary"]["status"], "blocked");
    assert_eq!(cand_json["summary"]["doorSwingCollisions"], 1);
    assert!(!cand_json["witnesses"].as_array().unwrap().is_empty());

    // Candidate check centered in room with omitted height_mm -> pass, catalog-approx provenance.
    let cand_pass = call_tool(
        &cfg,
        4,
        "plan_clearance",
        json!({
            "path": "room.domo",
            "check_placement": {
                "width_mm": 800,
                "depth_mm": 600,
                "x_mm": 2000,
                "y_mm": 1800
            }
        }),
    );
    assert!(cand_pass.get("isError").is_none());
    let pass_json = tool_text_json(&cand_pass);
    assert_eq!(pass_json["provenance"], "catalog-approx");
    assert_eq!(pass_json["summary"]["status"], "pass");
    assert_eq!(pass_json["summary"]["doorSwingCollisions"], 0);

    // CLI cmd_clearance and cmd_check --clearance work on the saved plan.
    let plan_path = dir.path().join("room.domo");
    let cli_json = domowik_cli::check::cmd_clearance(&plan_path, None, None, 800.0, true).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&cli_json).unwrap();
    assert_eq!(parsed["mode"], "level");
    assert_eq!(parsed["provenance"], "manual");

    let chk = domowik_cli::check::cmd_check_with_options(
        &plan_path,
        None,
        true,
        false,
        domowik_cli::check::CheckOptions {
            clearance: true,
            min_walkway_mm: 800.0,
        },
    )
    .unwrap();
    let chk_val: serde_json::Value = serde_json::from_str(&chk).unwrap();
    assert_eq!(chk_val["provenance"], "manual");
}
