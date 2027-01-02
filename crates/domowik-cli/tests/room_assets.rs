//! `domowik place-room --assets`: item models are embedded with the room and
//! reopen with their licence and attribution. Synthetic fixtures only.

use std::path::Path;
use std::process::Command;

use domowik_assets::DescriptorTable;
use domowik_container::Plan;
use serde_json::{json, Value};
use tempfile::tempdir;

/// A one-triangle GLB in the layout of the repository's other Rust test
/// builders, with `asset` as its glTF `asset` object.
fn glb(asset: Value) -> Vec<u8> {
    let bin: Vec<u8> = [[0f32, 0., 0.], [0.8, 0., 0.], [0., 0.9, 0.5]]
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let root = json!({"asset": asset, "buffers":[{"byteLength":bin.len()}],
        "bufferViews":[{"buffer":0,"byteLength":bin.len()}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0});
    let mut text = serde_json::to_vec(&root).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    for value in [
        2u32,
        (28 + text.len() + bin.len()) as u32,
        text.len() as u32,
        0x4e4f534a,
    ] {
        out.extend(value.to_le_bytes());
    }
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004e4942u32.to_le_bytes());
    out.extend(bin);
    out
}

fn item(name: &str, digest: Option<&str>, x: f64) -> Value {
    let mut item = json!({
        "name": name,
        "dimensionsMm": [800.0, 850.0, 900.0],
        "placement": {"kind": "floor", "positionMm": [x, 1500.0], "rotationDeg": 0.0}
    });
    if let Some(digest) = digest {
        item["digest"] = json!(digest);
    }
    item
}

fn fragment(items: Vec<Value>) -> Value {
    json!({
        "schemaVersion": 2,
        "name": "Den",
        "ceilingHeightMm": 2600.0,
        "verticesMm": [[0.0, 0.0], [4000.0, 0.0], [4000.0, 3000.0], [0.0, 3000.0]],
        "walls": [
            {"thicknessMm": 120.0}, {"thicknessMm": 120.0},
            {"thicknessMm": 120.0}, {"thicknessMm": 120.0}
        ],
        "items": items
    })
}

fn place_room(plan: &Path, fragment: &Path, extra: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_domowik"))
        .arg("place-room")
        .arg(plan)
        .arg(fragment)
        .args(extra)
        .output()
        .expect("run domowik");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[test]
fn place_room_with_assets_embeds_models_that_reopen_with_their_licence() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("house.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");

    let chair = glb(json!({
        "version": "2.0",
        "copyright": "2026 A. Maker",
        "extras": {
            "license": "CC-BY-4.0",
            "author": "A. Maker",
            "credit": "Armchair by A. Maker",
            "sourceUrl": "https://example.org/armchair",
            "changes": "Rescaled to the measured size",
            "notice": "Licensed under CC BY 4.0"
        }
    }));
    let chair_digest = domowik_container::digest_of(&chair);
    let missing_digest = domowik_container::digest_of(b"not in the directory");
    let assets = tmp.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    let hex = chair_digest.strip_prefix("sha256:").unwrap();
    std::fs::write(assets.join(format!("{hex}.glb")), &chair).unwrap();
    // Only `<hex>.glb` is looked up: a file under any other name is ignored.
    std::fs::write(assets.join("lamp.glb"), &chair).unwrap();

    let fragment_path = tmp.path().join("den.domo-room.json");
    std::fs::write(
        &fragment_path,
        serde_json::to_vec(&fragment(vec![
            item("Armchair", Some(&chair_digest), 1000.0),
            item("Second armchair", Some(&chair_digest), 2000.0),
            item("Lamp", Some(&missing_digest), 3000.0),
            item("Box", None, 3500.0),
        ]))
        .unwrap(),
    )
    .unwrap();
    let assets_arg = assets.to_str().unwrap();

    // A dry run reports the outcome and leaves the file untouched.
    let before = std::fs::read(&plan_path).unwrap();
    let (ok, out) = place_room(
        &plan_path,
        &fragment_path,
        &["--assets", assets_arg, "--dry-run"],
    );
    assert!(ok, "{out}");
    assert!(out.contains("2 embedded (1 new)"), "{out}");
    assert_eq!(std::fs::read(&plan_path).unwrap(), before);

    let (ok, out) = place_room(&plan_path, &fragment_path, &["--assets", assets_arg]);
    assert!(ok, "{out}");
    assert!(
        out.contains("2 embedded (1 new), 0 reused, 1 placeholder fallback(s), 1 without a model"),
        "{out}"
    );
    assert!(out.contains("\"Lamp\": placeholder (unavailable:"), "{out}");

    let plan = Plan::open(&plan_path).expect("reopen");
    assert_eq!(plan.assets.get(&chair_digest), Some(&chair));
    assert_eq!(plan.assets.len(), 1);
    domowik_models::inspect_glb(&plan.assets[&chair_digest]).expect("embedded model decodes");
    let model_count = plan
        .document()
        .asset_instances
        .iter()
        .filter(|a| a.model_digest() == Some(chair_digest.as_str()))
        .count();
    let placeholder_count = plan
        .document()
        .asset_instances
        .iter()
        .filter(|a| a.is_placeholder())
        .count();
    assert_eq!(model_count, 2);
    assert_eq!(placeholder_count, 2);
    assert!(!plan
        .document()
        .asset_instances
        .iter()
        .any(|a| a.model_digest() == Some(missing_digest.as_str())));

    let (table, faults) = DescriptorTable::from_object(plan.descriptors());
    assert!(faults.is_empty(), "{faults:?}");
    let descriptor = table.get(&chair_digest).expect("descriptor saved");
    assert_eq!(descriptor.media_type, "model/gltf-binary");
    assert_eq!(descriptor.purpose, "furniture-model");
    assert_eq!(descriptor.provenance.author.as_deref(), Some("A. Maker"));
    assert_eq!(
        descriptor.provenance.source_description.as_deref(),
        Some("https://example.org/armchair")
    );
    let license = descriptor.license.as_ref().expect("licence saved");
    assert_eq!(license.expression, "CC-BY-4.0");
    assert_eq!(license.copyright.as_deref(), Some("2026 A. Maker"));
    assert_eq!(license.credit.as_deref(), Some("Armchair by A. Maker"));
    assert_eq!(
        license.changes.as_deref(),
        Some("Rescaled to the measured size")
    );
    assert_eq!(license.notice.as_deref(), Some("Licensed under CC BY 4.0"));

    // Placing the room again elsewhere reuses the embedded model.
    let (ok, out) = place_room(&plan_path, &fragment_path, &["--x", "20000", "--json"]);
    assert!(ok, "{out}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["assets"]["reused"], 2);
    assert_eq!(report["assets"]["fallback"], 1);
    assert_eq!(report["assets"]["items"][0]["outcome"], "reused");
}

#[test]
fn place_room_refuses_an_assets_path_that_is_not_a_directory() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("house.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");
    let fragment_path = tmp.path().join("den.domo-room.json");
    std::fs::write(
        &fragment_path,
        serde_json::to_vec(&fragment(vec![])).unwrap(),
    )
    .unwrap();
    let (ok, out) = place_room(
        &plan_path,
        &fragment_path,
        &["--assets", fragment_path.to_str().unwrap()],
    );
    assert!(!ok);
    assert!(out.contains("is not a directory"), "{out}");
}

fn pack_glb(root: &Value, bin: &[u8]) -> Vec<u8> {
    let mut text = serde_json::to_vec(root).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut bin_padded = bin.to_vec();
    bin_padded.resize(bin_padded.len().next_multiple_of(4), 0);
    let mut out = b"glTF".to_vec();
    for v in [
        2u32,
        (28 + text.len() + bin_padded.len()) as u32,
        text.len() as u32,
        0x4e4f534a,
    ] {
        out.extend(v.to_le_bytes());
    }
    out.extend(text);
    out.extend((bin_padded.len() as u32).to_le_bytes());
    out.extend(0x004e4942u32.to_le_bytes());
    out.extend(bin_padded);
    out
}

fn push_view(bin: &mut Vec<u8>, views: &mut Vec<Value>, data: &[u8]) -> usize {
    bin.resize(bin.len().next_multiple_of(4), 0);
    let id = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": bin.len(),
        "byteLength": data.len()
    }));
    bin.extend_from_slice(data);
    id
}

fn clean_textured_pbr_glb(width: u32, height: u32) -> Vec<u8> {
    let positions: [[f32; 3]; 4] = [
        [0.0, 0.0, 0.0],
        [0.8, 0.0, 0.0],
        [0.0, 0.9, 0.5],
        [0.8, 0.9, 0.5],
    ];
    let normals: [[f32; 3]; 4] = [[0.0, 1.0, 0.0]; 4];
    let uvs: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
    let indices: [u16; 6] = [0, 2, 1, 1, 2, 3];
    let mut pix = tiny_skia::Pixmap::new(width, height).unwrap();
    pix.fill(tiny_skia::Color::from_rgba8(180, 140, 110, 255));
    let png = pix.encode_png().unwrap();

    let mut bin = Vec::new();
    let mut views = Vec::new();
    let pos_bytes: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let nrm_bytes: Vec<u8> = normals
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let uv_bytes: Vec<u8> = uvs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let v_pos = push_view(&mut bin, &mut views, &pos_bytes);
    let v_nrm = push_view(&mut bin, &mut views, &nrm_bytes);
    let v_uv = push_view(&mut bin, &mut views, &uv_bytes);
    let v_idx = push_view(&mut bin, &mut views, &idx_bytes);
    let v_png = push_view(&mut bin, &mut views, &png);

    let root = json!({
        "asset": {"version": "2.0", "copyright": "2027 Clean Author"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views,
        "accessors": [
            {"bufferView": v_pos, "componentType": 5126, "count": 4, "type": "VEC3"},
            {"bufferView": v_nrm, "componentType": 5126, "count": 4, "type": "VEC3"},
            {"bufferView": v_uv, "componentType": 5126, "count": 4, "type": "VEC2"},
            {"bufferView": v_idx, "componentType": 5123, "count": 6, "type": "SCALAR"}
        ],
        "images": [{"mimeType": "image/png", "bufferView": v_png}],
        "textures": [{"source": 0}],
        "materials": [{
            "name": "CleanWood",
            "pbrMetallicRoughness": {
                "baseColorTexture": {"index": 0},
                "metallicFactor": 0.0,
                "roughnessFactor": 0.6
            }
        }],
        "meshes": [{"primitives": [{
            "material": 0,
            "attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2},
            "indices": 3
        }]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    pack_glb(&root, &bin)
}

fn degraded_normal_map_glb() -> Vec<u8> {
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.8, 0.0, 0.0], [0.0, 0.9, 0.5]];
    let normals: [[f32; 3]; 3] = [[0.0, 1.0, 0.0]; 3];
    let uvs: [[f32; 2]; 3] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let mut pix = tiny_skia::Pixmap::new(4, 4).unwrap();
    pix.fill(tiny_skia::Color::from_rgba8(128, 128, 255, 255));
    let png = pix.encode_png().unwrap();

    let mut bin = Vec::new();
    let mut views = Vec::new();
    let pos_bytes: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let nrm_bytes: Vec<u8> = normals
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let uv_bytes: Vec<u8> = uvs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    let v_pos = push_view(&mut bin, &mut views, &pos_bytes);
    let v_nrm = push_view(&mut bin, &mut views, &nrm_bytes);
    let v_uv = push_view(&mut bin, &mut views, &uv_bytes);
    let v_png = push_view(&mut bin, &mut views, &png);

    let root = json!({
        "asset": {"version": "2.0"},
        "extensionsUsed": ["KHR_materials_clearcoat"],
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views,
        "accessors": [
            {"bufferView": v_pos, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": v_nrm, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": v_uv, "componentType": 5126, "count": 3, "type": "VEC2"}
        ],
        "images": [{"mimeType": "image/png", "bufferView": v_png}],
        "textures": [{"source": 0}],
        "materials": [{
            "name": "NormalMapped",
            "normalTexture": {"index": 0},
            "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}},
            "extensions": {"KHR_materials_clearcoat": {"clearcoatFactor": 0.7}}
        }],
        "meshes": [{"primitives": [{
            "material": 0,
            "attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}
        }]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    pack_glb(&root, &bin)
}

fn over_budget_grid_glb(nx: usize, nz: usize) -> Vec<u8> {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity((nx + 1) * (nz + 1));
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity((nx + 1) * (nz + 1));
    for iz in 0..=nz {
        for ix in 0..=nx {
            let x = ix as f32 / nx as f32 * 2.0;
            let z = iz as f32 / nz as f32 * 1.5;
            let y = 0.25 * (x * std::f32::consts::PI).sin() * (z * std::f32::consts::PI).cos();
            positions.push([x, y, z]);
            normals.push([0.0, 1.0, 0.0]);
        }
    }
    let mut indices = Vec::with_capacity(nx * nz * 6);
    let stride = (nx + 1) as u32;
    for iz in 0..nz {
        for ix in 0..nx {
            let i = iz as u32 * stride + ix as u32;
            indices.extend_from_slice(&[i, i + stride, i + 1, i + 1, i + stride, i + stride + 1]);
        }
    }
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let pos_bytes: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let nrm_bytes: Vec<u8> = normals
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let v_pos = push_view(&mut bin, &mut views, &pos_bytes);
    let v_nrm = push_view(&mut bin, &mut views, &nrm_bytes);
    let v_idx = push_view(&mut bin, &mut views, &idx_bytes);

    let root = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views,
        "accessors": [
            {"bufferView": v_pos, "componentType": 5126, "count": positions.len(), "type": "VEC3"},
            {"bufferView": v_nrm, "componentType": 5126, "count": normals.len(), "type": "VEC3"},
            {"bufferView": v_idx, "componentType": 5125, "count": indices.len(), "type": "SCALAR"}
        ],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1},
            "indices": 2
        }]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    pack_glb(&root, &bin)
}

fn write_asset(dir: &Path, bytes: &[u8]) -> String {
    let digest = domowik_container::digest_of(bytes);
    let hex = digest.strip_prefix("sha256:").unwrap();
    std::fs::write(dir.join(format!("{hex}.glb")), bytes).unwrap();
    digest
}

fn place_room_raw(plan: &Path, fragment: &Path, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_domowik"))
        .arg("place-room")
        .arg(plan)
        .arg(fragment)
        .args(extra)
        .output()
        .expect("run domowik place-room")
}

#[test]
fn place_room_dry_run_preflight_json_reports_exact_metrics_without_mutating_plan() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("house.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");

    let assets = tmp.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    let chair = clean_textured_pbr_glb(16, 16); // 2 tris, 16x16x4 = 1024 decoded texture bytes
    let chair_digest = write_asset(&assets, &chair);
    let lamp = degraded_normal_map_glb(); // 1 tri, 4x4x4 = 64 decoded texture bytes, normalTexture + clearcoat
    let lamp_digest = write_asset(&assets, &lamp);
    let missing_digest = domowik_container::digest_of(b"missing-item-model");

    let fragment_path = tmp.path().join("room.domo-room.json");
    std::fs::write(
        &fragment_path,
        serde_json::to_vec(&fragment(vec![
            item("Chair Left", Some(&chair_digest), 900.0),
            item("Chair Right", Some(&chair_digest), 1700.0),
            item("Clearcoat Lamp", Some(&lamp_digest), 2500.0),
            item("Missing Credenza", Some(&missing_digest), 3200.0),
        ]))
        .unwrap(),
    )
    .unwrap();

    let before = std::fs::read(&plan_path).unwrap();
    let out = place_room_raw(
        &plan_path,
        &fragment_path,
        &["--assets", assets.to_str().unwrap(), "--dry-run", "--json"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(&plan_path).unwrap(),
        before,
        "--dry-run must not mutate the target .domo file"
    );

    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["dryRun"], true);
    assert!(json["batchId"].is_null());

    // Backward-compatible existing `assets` fields preserved.
    assert_eq!(json["assets"]["embedded"], 3);
    assert_eq!(json["assets"]["newModels"], 2);
    assert_eq!(json["assets"]["fallback"], 1);

    // Rich preflight diagnostics.
    let preflight = &json["preflight"];
    assert_eq!(preflight["uniqueModelCount"], 2);
    assert_eq!(preflight["embeddedBytes"], chair.len() + lamp.len());
    assert_eq!(
        preflight["decodedTextureBytesEstimate"],
        16 * 16 * 4 + 4 * 4 * 4
    );
    // 2 chair instances * 2 tris + 1 lamp instance * 1 tri = 5 triangles.
    assert_eq!(preflight["totalSourceTriangles"], 5);
    assert_eq!(preflight["totalRetainedTriangles"], 5);
    assert_eq!(preflight["missingDigests"], json!([missing_digest]));

    let fallbacks = preflight["fallbackItems"].as_array().unwrap();
    assert_eq!(fallbacks.len(), 1);
    assert_eq!(fallbacks[0]["name"], "Missing Credenza");
    assert_eq!(fallbacks[0]["digest"], missing_digest);
    assert!(fallbacks[0]["itemId"].as_str().is_some());
    assert_eq!(fallbacks[0]["itemId"], json["report"]["placedItemIds"][3]);
    assert!(fallbacks[0]["reason"]
        .as_str()
        .unwrap()
        .starts_with("unavailable:"));

    let degraded = preflight["degradedModels"].as_array().unwrap();
    assert_eq!(degraded.len(), 1);
    assert_eq!(degraded[0]["digest"], lamp_digest);
    assert_eq!(
        degraded[0]["unsupportedFeatures"],
        json!(["KHR_materials_clearcoat", "normalTexture"])
    );

    let projected = &preflight["projectedSceneTotals"];
    assert_eq!(projected["uniqueModelCount"], 2);
    assert_eq!(projected["embeddedBytes"], chair.len() + lamp.len());
    assert_eq!(
        projected["decodedTextureBytesEstimate"],
        16 * 16 * 4 + 4 * 4 * 4
    );
    assert_eq!(projected["totalSourceTriangles"], 5);
    assert_eq!(projected["totalRetainedTriangles"], 5);
    assert_eq!(projected["totalModelInstances"], 3);
}

#[test]
fn place_room_strict_rejects_missing_and_degraded_models_and_accepts_clean_models() {
    let tmp = tempdir().unwrap();
    let plan_path = tmp.path().join("house.domo");
    domowik_cli::cmd_new(&plan_path, true).expect("create plan");

    let assets = tmp.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    let clean = clean_textured_pbr_glb(8, 8);
    let clean_digest = write_asset(&assets, &clean);
    let normal_mapped = degraded_normal_map_glb();
    let normal_mapped_digest = write_asset(&assets, &normal_mapped);
    let dense = over_budget_grid_glb(110, 110); // 24,200 triangles -> simplified!
    let dense_digest = write_asset(&assets, &dense);
    let missing_digest = domowik_container::digest_of(b"not-present-anywhere");

    let assets_arg = assets.to_str().unwrap();
    let before = std::fs::read(&plan_path).unwrap();

    // 1. Missing digest fails --strict (both with and without --dry-run) and never mutates .domo.
    let missing_frag = tmp.path().join("missing.domo-room.json");
    std::fs::write(
        &missing_frag,
        serde_json::to_vec(&fragment(vec![item(
            "Ghost Sofa",
            Some(&missing_digest),
            1500.0,
        )]))
        .unwrap(),
    )
    .unwrap();
    for extra in [
        &["--assets", assets_arg, "--dry-run", "--strict", "--json"][..],
        &["--assets", assets_arg, "--strict", "--json"][..],
    ] {
        let out = place_room_raw(&plan_path, &missing_frag, extra);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            std::fs::read(&plan_path).unwrap(),
            before,
            "--strict failure must not mutate the plan"
        );
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(report["batchId"].is_null());
        assert_eq!(
            report["preflight"]["missingDigests"],
            json!([missing_digest])
        );
    }

    // 2. Degraded model with unsupported normalTexture / extension fails --strict.
    let degraded_frag = tmp.path().join("degraded.domo-room.json");
    std::fs::write(
        &degraded_frag,
        serde_json::to_vec(&fragment(vec![item(
            "Clearcoat Lamp",
            Some(&normal_mapped_digest),
            1500.0,
        )]))
        .unwrap(),
    )
    .unwrap();
    let out = place_room_raw(
        &plan_path,
        &degraded_frag,
        &["--assets", assets_arg, "--dry-run", "--strict", "--json"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(std::fs::read(&plan_path).unwrap(), before);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        report["preflight"]["degradedModels"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 3. Over-budget simplified GLB (> 20,000 tris) fails --strict.
    let dense_frag = tmp.path().join("dense.domo-room.json");
    std::fs::write(
        &dense_frag,
        serde_json::to_vec(&fragment(vec![item(
            "Dense Sculpture",
            Some(&dense_digest),
            1500.0,
        )]))
        .unwrap(),
    )
    .unwrap();
    let out = place_room_raw(
        &plan_path,
        &dense_frag,
        &["--assets", assets_arg, "--dry-run", "--strict", "--json"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(std::fs::read(&plan_path).unwrap(), before);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        report["preflight"]["degradedModels"][0]["lodMethod"],
        "simplified"
    );

    // 4. Clean PBR GLB with normals passes --dry-run --strict (exit 0, plan untouched)
    //    AND commits cleanly with --strict (exit 0, batchId present).
    let clean_frag = tmp.path().join("clean.domo-room.json");
    std::fs::write(
        &clean_frag,
        serde_json::to_vec(&fragment(vec![item(
            "Clean Chair",
            Some(&clean_digest),
            1500.0,
        )]))
        .unwrap(),
    )
    .unwrap();
    let dry_ok = place_room_raw(
        &plan_path,
        &clean_frag,
        &["--assets", assets_arg, "--dry-run", "--strict", "--json"],
    );
    assert!(
        dry_ok.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&dry_ok.stdout),
        String::from_utf8_lossy(&dry_ok.stderr)
    );
    assert_eq!(std::fs::read(&plan_path).unwrap(), before);

    let commit_ok = place_room_raw(
        &plan_path,
        &clean_frag,
        &["--assets", assets_arg, "--strict", "--json"],
    );
    assert!(
        commit_ok.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&commit_ok.stdout),
        String::from_utf8_lossy(&commit_ok.stderr)
    );
    let committed: Value = serde_json::from_slice(&commit_ok.stdout).unwrap();
    assert!(committed["batchId"].as_str().is_some());
    assert_eq!(committed["preflight"]["uniqueModelCount"], 1);
    assert_eq!(committed["preflight"]["embeddedBytes"], clean.len());
    assert_eq!(
        committed["preflight"]["decodedTextureBytesEstimate"],
        8 * 8 * 4
    );
    assert_eq!(committed["preflight"]["degradedModels"], json!([]));
    assert_eq!(committed["preflight"]["missingDigests"], json!([]));
    assert_eq!(committed["preflight"]["fallbackItems"], json!([]));

    // 5. Placing a second room reusing that clean embedded model reports projected scene totals.
    let second_ok = place_room_raw(
        &plan_path,
        &clean_frag,
        &["--x", "15000", "--dry-run", "--strict", "--json"],
    );
    assert!(
        second_ok.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&second_ok.stdout),
        String::from_utf8_lossy(&second_ok.stderr)
    );
    let second: Value = serde_json::from_slice(&second_ok.stdout).unwrap();
    assert_eq!(second["assets"]["reused"], 1);
    assert_eq!(second["preflight"]["uniqueModelCount"], 1);
    assert_eq!(second["preflight"]["embeddedBytes"], 0);
    assert_eq!(
        second["preflight"]["projectedSceneTotals"]["uniqueModelCount"],
        1
    );
    assert_eq!(
        second["preflight"]["projectedSceneTotals"]["embeddedBytes"],
        clean.len()
    );
    assert_eq!(
        second["preflight"]["projectedSceneTotals"]["totalModelInstances"],
        2
    );
    assert_eq!(
        second["preflight"]["projectedSceneTotals"]["totalSourceTriangles"],
        4
    );
}
