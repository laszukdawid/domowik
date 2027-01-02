//! CLI integration tests for `domowik asset inspect`.

use serde_json::{json, Value};
use std::io::Cursor;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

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

fn make_clean_pbr_glb() -> Vec<u8> {
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.8, 0.0, 0.0], [0.0, 0.9, 0.5]];
    let normals: [[f32; 3]; 3] = [[0.0, 1.0, 0.0]; 3];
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
    let v_pos = push_view(&mut bin, &mut views, &pos_bytes);
    let v_nrm = push_view(&mut bin, &mut views, &nrm_bytes);
    let root = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views,
        "accessors": [
            {"bufferView": v_pos, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": v_nrm, "componentType": 5126, "count": 3, "type": "VEC3"}
        ],
        "materials": [{
            "name": "MatteOak",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.7, 0.5, 0.3, 1.0],
                "metallicFactor": 0.0,
                "roughnessFactor": 0.65
            }
        }],
        "meshes": [{"primitives": [{
            "material": 0,
            "attributes": {"POSITION": 0, "NORMAL": 1}
        }]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0
    });
    pack_glb(&root, &bin)
}

fn make_grid_glb(nx: usize, nz: usize) -> Vec<u8> {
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

fn make_unsupported_feature_glb() -> Vec<u8> {
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.8, 0.0, 0.0], [0.0, 0.9, 0.5]];
    let normals: [[f32; 3]; 3] = [[0.0, 1.0, 0.0]; 3];
    let uvs: [[f32; 2]; 3] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    // Minimal 2x2 PNG encoded with tiny_skia.
    let mut pix = tiny_skia::Pixmap::new(2, 2).unwrap();
    pix.fill(tiny_skia::Color::from_rgba8(128, 128, 255, 255));
    let png = pix.encode_png().unwrap();
    let _ = Cursor::new(&png);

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
            "name": "Lacquered",
            "normalTexture": {"index": 0},
            "pbrMetallicRoughness": {
                "baseColorTexture": {"index": 0},
                "metallicRoughnessTexture": {"index": 0}
            },
            "extensions": {
                "KHR_materials_clearcoat": {"clearcoatFactor": 1.0}
            }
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

fn run_inspect(path: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_domowik"))
        .args(["asset", "inspect"])
        .arg(path)
        .args(extra)
        .output()
        .expect("run domowik asset inspect")
}

#[test]
fn asset_inspect_clean_pbr_glb_with_normals_reports_exact_and_no_warnings() {
    let tmp = tempdir().unwrap();
    let glb_path = tmp.path().join("chair.glb");
    let bytes = make_clean_pbr_glb();
    std::fs::write(&glb_path, &bytes).unwrap();

    let out = run_inspect(&glb_path, &["--json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["sourceBytes"], bytes.len());
    assert_eq!(report["sourceTriangles"], 1);
    assert_eq!(report["textureLayers"], 0);
    assert!(report["textureDimensions"].is_null());
    assert_eq!(report["decodedTextureBytes"], 0);
    assert_eq!(report["materialCount"], 1);
    assert_eq!(report["hasNormals"], true);
    assert_eq!(report["hasPbrFactors"], true);
    assert_eq!(report["interactiveLod"]["requestedTriangles"], 20_000);
    assert_eq!(report["interactiveLod"]["retainedTriangles"], 1);
    assert_eq!(report["interactiveLod"]["method"], "exact");
    assert_eq!(report["unsupportedFeatures"], json!([]));
    assert_eq!(report["warnings"], json!([]));

    // Human-readable output summarizes key facts concisely.
    let human = run_inspect(&glb_path, &[]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("exact"), "{text}");
    assert!(text.contains("normals: yes"), "{text}");
    assert!(text.contains("warnings:     none"), "{text}");
}

#[test]
fn asset_inspect_over_budget_glb_reports_simplified_and_warning() {
    let tmp = tempdir().unwrap();
    let glb_path = tmp.path().join("dense.glb");
    let bytes = make_grid_glb(110, 110); // 24,200 triangles > default 20,000 budget
    std::fs::write(&glb_path, &bytes).unwrap();

    let out = run_inspect(&glb_path, &["--json"]);
    assert!(out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["sourceTriangles"], 24_200);
    assert_eq!(report["interactiveLod"]["requestedTriangles"], 20_000);
    assert_eq!(report["interactiveLod"]["method"], "simplified");
    assert!(
        report["interactiveLod"]["retainedTriangles"]
            .as_u64()
            .unwrap()
            <= 20_000
    );
    let warnings = report["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("simplified")),
        "{warnings:?}"
    );

    // Custom --budget flag works and rejects out-of-range values with exit 2.
    let small_path = tmp.path().join("medium.glb");
    std::fs::write(&small_path, make_grid_glb(12, 12)).unwrap(); // 288 triangles
    let custom = run_inspect(&small_path, &["--json", "--budget", "200"]);
    assert!(
        custom.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&custom.stderr)
    );
    let custom_report: Value = serde_json::from_slice(&custom.stdout).unwrap();
    assert_eq!(custom_report["interactiveLod"]["requestedTriangles"], 200);
    assert_eq!(custom_report["interactiveLod"]["method"], "simplified");

    let bad_budget = run_inspect(&small_path, &["--budget", "10"]);
    assert_eq!(bad_budget.status.code(), Some(2));
    assert!(bad_budget.stdout.is_empty());
}

#[test]
fn asset_inspect_reports_normal_texture_and_unsupported_extensions() {
    let tmp = tempdir().unwrap();
    let glb_path = tmp.path().join("clearcoat.glb");
    std::fs::write(&glb_path, make_unsupported_feature_glb()).unwrap();

    let out = run_inspect(&glb_path, &["--json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["textureLayers"], 1);
    assert_eq!(report["textureDimensions"], json!([2, 2]));
    assert_eq!(report["decodedTextureBytes"], 16);
    assert_eq!(
        report["unsupportedFeatures"],
        json!([
            "KHR_materials_clearcoat",
            "metallicRoughnessTexture",
            "normalTexture"
        ])
    );
}

#[test]
fn asset_inspect_fails_cleanly_on_invalid_input() {
    let tmp = tempdir().unwrap();
    let bad_path = tmp.path().join("broken.glb");
    std::fs::write(&bad_path, b"not a valid model").unwrap();

    let out = run_inspect(&bad_path, &["--json"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty());
}
