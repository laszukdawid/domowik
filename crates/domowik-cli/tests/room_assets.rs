//! `domowik place-room --assets`: item models are embedded with the room and
//! reopen with their licence and attribution. Synthetic fixtures only.

use std::path::Path;
use std::process::Command;

use domowik_assets::DescriptorTable;
use domowik_container::Plan;
use domowik_edit::room_placement::FRAGMENT_PLACEHOLDER_DIGEST;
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
    let digests: Vec<&str> = plan
        .document()
        .asset_instances
        .iter()
        .map(|a| a.digest.as_str())
        .collect();
    assert_eq!(
        digests
            .iter()
            .filter(|d| **d == chair_digest.as_str())
            .count(),
        2
    );
    assert_eq!(
        digests
            .iter()
            .filter(|d| **d == FRAGMENT_PLACEHOLDER_DIGEST)
            .count(),
        2
    );
    assert!(!digests.contains(&missing_digest.as_str()));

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
