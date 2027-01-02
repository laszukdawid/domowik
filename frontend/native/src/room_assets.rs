//! `placeRoom` with item models (ABI 27).
//!
//! The editor fetches a room's item models and sends them base64-encoded in
//! the request's `assets` object, keyed by `sha256:<hex>` digest. The shared
//! `domowik_commands::room_assets` path checks them, falls back to the
//! placeholder for anything unusable, and commits models and placement
//! together. Nothing here fetches.

use crate::Plan;
use domowik_commands::room_assets::{
    commit_room_assets, prepare_room_assets_with_options, RoomAssetReport, RoomAssetSource,
};
use domowik_edit::room_placement::{
    place_room_operations_with_options, RoomPlacementOptions, RoomPlacementRequest,
};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Places `request` with the models in `assets`, or changes nothing.
///
/// Errors are the refusal text for `last_error`. On success returns the
/// committed batch and each item's model outcome.
pub(crate) fn place_room(
    plan: &mut Plan,
    request: RoomPlacementRequest,
    assets: &BTreeMap<String, String>,
    prefer_parametric: bool,
) -> Result<(Uuid, RoomAssetReport), String> {
    // The editability gate first, so a read-only plan decodes no models.
    plan.session_mut().map_err(|e| e.to_string())?;
    let mut resolve = |digest: &str| match assets.get(digest) {
        Some(encoded) => {
            decode_base64(encoded).ok_or_else(|| "the editor sent malformed base64".to_owned())
        }
        None => Err("the editor sent no bytes for it".to_owned()),
    };
    let embedded = |digest: &str| {
        plan.file
            .as_ref()
            .is_some_and(|f| f.assets.contains_key(digest))
    };
    let prepared = prepare_room_assets_with_options(
        request.fragment,
        &embedded,
        Some(RoomAssetSource {
            resolve: &mut resolve,
            inspect: &domowik_models::inspect_glb,
        }),
        prefer_parametric,
    )
    .map_err(|e| e.message)?;
    let request = RoomPlacementRequest {
        fragment: prepared.fragment,
        ..request
    };
    let operations = place_room_operations_with_options(
        plan.session().document(),
        &request,
        RoomPlacementOptions { prefer_parametric },
    )
    .map_err(|e| e.to_string())?
    .operations;
    let rejected = |detail: String| {
        format!(
            "command rejected: {}",
            detail.trim_start_matches("command rejected: ")
        )
    };
    if prepared.blobs.is_empty() {
        // Nothing to store: commit exactly as any other edit does.
        let session = plan.session_mut().map_err(|e| e.to_string())?;
        let batch = session
            .commit(operations)
            .map_err(|e| rejected(e.to_string()))?;
        return Ok((batch, prepared.report));
    }
    let batch = commit_room_assets(plan.ensure_file(), operations, prepared.blobs)
        .map_err(|e| rejected(e.message))?;
    // As for an imported model: the bytes and descriptors are package content
    // no batch records, and resolution caches must see them.
    plan.asset_revision += 1;
    plan.metadata_dirty = true;
    plan.metadata_changes += 1;
    Ok((batch, prepared.report))
}

/// Standard padded base64 (RFC 4648 §4), as Dart's `base64Encode` writes it.
/// `None` for anything else, including unpadded or whitespace-broken text.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let (quads, rest) = text.as_bytes().as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(quads.len() * 3);
    for (i, quad) in quads.iter().enumerate() {
        let padding = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if padding > 2 || (padding > 0 && i + 1 != quads.len()) {
            return None;
        }
        let mut n = 0u32;
        for &c in &quad[..4 - padding] {
            n = n << 6 | value(c)?;
        }
        n <<= 6 * padding as u32;
        let decoded = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&decoded[..3 - padding]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domowik_buffer_free, domowik_plan_assets, domowik_plan_close, domowik_plan_create_default,
        domowik_plan_edit, status, DomowikBuf,
    };
    use serde_json::{json, Value};

    /// Calls one buffer-returning entry point; the body is JSON or absent.
    fn call(f: impl FnOnce(*mut DomowikBuf) -> i32) -> (i32, Option<Value>) {
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code = f(&mut out);
        if code != status::OK {
            return (code, None);
        }
        let body = unsafe { std::slice::from_raw_parts(out.data, out.len as usize) }.to_vec();
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        (code, serde_json::from_slice(&body).ok())
    }

    fn plan_with_a_level() -> (u64, Uuid) {
        let mut h = 0;
        assert_eq!(unsafe { domowik_plan_create_default(&mut h) }, status::OK);
        let (plan, _lease) = crate::resolve(h).unwrap();
        let level = plan.lock().unwrap().session().document().levels[0].id;
        (h, level)
    }

    fn edit_json(h: u64, request: &Value) -> (i32, Option<Value>) {
        let bytes = serde_json::to_vec(request).unwrap();
        call(|out| unsafe { domowik_plan_edit(h, bytes.as_ptr(), bytes.len() as u64, out) })
    }

    fn last_error(h: u64) -> String {
        let (plan, _lease) = crate::resolve(h).unwrap();
        let error = plan.lock().unwrap().last_error.clone();
        error
    }

    #[test]
    fn base64_matches_the_rfc_4648_test_vectors() {
        for (encoded, plain) in [
            ("", ""),
            ("Zg==", "f"),
            ("Zm8=", "fo"),
            ("Zm9v", "foo"),
            ("Zm9vYg==", "foob"),
            ("Zm9vYmE=", "fooba"),
            ("Zm9vYmFy", "foobar"),
        ] {
            assert_eq!(decode_base64(encoded).as_deref(), Some(plain.as_bytes()));
        }
        assert_eq!(decode_base64("+/+/").unwrap(), [0xfb, 0xff, 0xbf]);
        for bad in ["Zg", "Zg=", "Z===", "Zg==Zg==", "Zm9v\n", "Zm9-"] {
            assert_eq!(decode_base64(bad), None, "{bad:?}");
        }
    }

    /// Standard padded base64, for the requests these tests send.
    fn encode_base64(bytes: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
            for i in 0..4 {
                out.push(if i <= chunk.len() {
                    T[(n >> (18 - 6 * i) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        out
    }

    fn glb() -> Vec<u8> {
        let bin: Vec<u8> = [[0f32, 0., 0.], [0.8, 0., 0.], [0., 0.9, 0.5]]
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let root = json!({"asset": {"version": "2.0", "copyright": "2026 A. Maker",
                "extras": {"license": "CC-BY-4.0", "credit": "Armchair by A. Maker"}},
            "buffers":[{"byteLength":bin.len()}],
            "bufferViews":[{"buffer":0,"byteLength":bin.len()}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0});
        crate::texture_fixture::pack(&root, &bin)
    }

    fn den(items: Value) -> Value {
        json!({
            "schemaVersion": 2,
            "name": "Den",
            "verticesMm": [[0.0, 0.0], [4000.0, 0.0], [4000.0, 3000.0], [0.0, 3000.0]],
            "walls": [
                {"thicknessMm": 120.0}, {"thicknessMm": 120.0},
                {"thicknessMm": 120.0}, {"thicknessMm": 120.0}
            ],
            "items": items
        })
    }

    fn chair(name: &str, digest: &str, x: f64) -> Value {
        json!({"name": name, "digest": digest, "dimensionsMm": [800.0, 850.0, 900.0],
            "placement": {"kind": "floor", "positionMm": [x, 1500.0]}})
    }

    fn place(level: Uuid, x: f64, items: Value, assets: Value) -> Value {
        json!({
            "kind": "placeRoom",
            "request": {
                "levelId": level,
                "fragment": den(items),
                "placement": {"mode": "free", "positionMm": [x, 0.0], "rotationDeg": 0.0}
            },
            "assets": assets
        })
    }

    fn library(h: u64) -> Value {
        let bytes = serde_json::to_vec(&json!({"kind": "list"})).unwrap();
        let (code, body) =
            call(|out| unsafe { domowik_plan_assets(h, bytes.as_ptr(), bytes.len() as u64, out) });
        assert_eq!(code, status::OK);
        body.unwrap()
    }

    #[test]
    fn place_room_embeds_supplied_models_and_falls_back_for_the_rest() {
        let (h, level) = plan_with_a_level();
        let bytes = glb();
        let digest = domowik_container::digest_of(&bytes);
        let missing = domowik_container::digest_of(b"never sent");
        let bad = domowik_container::digest_of(b"not a model");
        let (code, body) = edit_json(
            h,
            &place(
                level,
                0.0,
                json!([
                    chair("Armchair", &digest, 1000.0),
                    chair("Lamp", &missing, 2000.0),
                    chair("Broken", &bad, 3000.0)
                ]),
                json!({ digest.clone(): encode_base64(&bytes), bad.clone(): encode_base64(b"not a model") }),
            ),
        );
        assert_eq!(code, status::OK);
        let body = body.unwrap();
        let assets = &body["roomAssets"];
        assert_eq!(
            (assets["embedded"].as_u64(), assets["fallback"].as_u64()),
            (Some(1), Some(2))
        );
        assert_eq!(assets["items"][1]["outcome"], "fallback");
        assert!(assets["items"][2]["reason"]
            .as_str()
            .unwrap()
            .starts_with("invalid-model"));

        let listed = library(h);
        let model = listed["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["digest"] == digest.as_str())
            .expect("model in the library");
        assert_eq!(model["name"], "Armchair");
        let digests: Vec<&str> = listed["instances"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["digest"].as_str().unwrap())
            .collect();
        assert!(digests.contains(&digest.as_str()));
        assert!(!digests.contains(&missing.as_str()));
        assert!(!digests.contains(&bad.as_str()));

        // Embedded models resolve; fallbacks are optional boxes.
        {
            let (plan, _lease) = crate::resolve(h).unwrap();
            let mut plan = plan.lock().unwrap();
            for entry in plan.resolutions() {
                if entry.digest == digest {
                    assert!(!entry.state.is_degraded(), "{entry:?}");
                } else {
                    assert_eq!(entry.digest, domowik_format::PLACEHOLDER_ASSET_DIGEST);
                    assert!(!entry.requirement.blocks_editing(), "{entry:?}");
                }
            }
        }
        // Placeholder fallbacks must not lock the plan: the next edit works.
        let (code, _) = edit_json(h, &place(level, 10_000.0, json!([]), json!({})));
        assert_eq!(code, status::OK, "{}", last_error(h));
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn a_refused_placement_stores_no_models() {
        let (h, level) = plan_with_a_level();
        let bytes = glb();
        let digest = domowik_container::digest_of(&bytes);
        let (code, _) = edit_json(h, &place(level, 0.0, json!([]), json!({})));
        assert_eq!(code, status::OK);
        // The same footprint again is already enclosed: refused.
        let (code, _) = edit_json(
            h,
            &place(
                level,
                0.0,
                json!([chair("Armchair", &digest, 1000.0)]),
                json!({ digest.clone(): encode_base64(&bytes) }),
            ),
        );
        assert_eq!(code, status::REJECTED);
        assert!(library(h)["models"].as_array().unwrap().is_empty());
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn place_room_prefer_parametric_converts_catalog_items_and_keeps_private_glbs() {
        let (h, level) = plan_with_a_level();
        let private_bytes = glb();
        let private_digest = domowik_container::digest_of(&private_bytes);
        let catalog_digest = domowik_container::digest_of(b"unused-catalog-glb");

        let req = json!({
            "kind": "placeRoom",
            "preferParametric": true,
            "request": {
                "levelId": level,
                "fragment": den(json!([
                    {
                        "name": "Living Sectional",
                        "catalogId": "left-sectional",
                        "digest": catalog_digest,
                        "dimensionsMm": [2500.0, 1550.0, 860.0],
                        "placement": {"kind": "floor", "positionMm": [1800.0, 1500.0]}
                    },
                    chair("Private Armchair", &private_digest, 3100.0)
                ])),
                "placement": {"mode": "free", "positionMm": [0.0, 0.0], "rotationDeg": 0.0}
            },
            "assets": { private_digest.clone(): encode_base64(&private_bytes) }
        });
        let (code, body) = edit_json(h, &req);
        assert_eq!(code, status::OK, "{}", last_error(h));
        let body = body.unwrap();
        assert_eq!(body["roomAssets"]["parametric"], 1);
        assert_eq!(body["roomAssets"]["embedded"], 1);
        assert_eq!(body["roomAssets"]["fallback"], 0);

        let listed = library(h);
        let instances = listed["instances"].as_array().unwrap();
        let sofa = instances
            .iter()
            .find(|i| i["name"] == "Living Sectional")
            .unwrap();
        assert_eq!(sofa["sourceKind"], "parametric");
        assert_eq!(sofa["parametric"]["archetype"], "sofa");
        assert_eq!(sofa["dimensionsMm"], json!([2500.0, 1550.0]));
        assert!(sofa["planSymbol"]["outline"].as_array().unwrap().len() == 6);

        let private_inst = instances
            .iter()
            .find(|i| i["name"] == "Private Armchair")
            .unwrap();
        assert_eq!(private_inst["sourceKind"], "model");
        assert_eq!(private_inst["digest"], private_digest);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn place_room_v3_places_zones_regions_bulkheads_parametric_and_supported_items() {
        let (h, level) = plan_with_a_level();
        let req = json!({
            "kind": "placeRoom",
            "request": {
                "levelId": level,
                "fragment": {
                    "schemaVersion": 3,
                    "name": "Kitchen",
                    "ceilingHeightMm": 2600.0,
                    "verticesMm": [[0.0, 0.0], [4000.0, 0.0], [4000.0, 3000.0], [0.0, 3000.0]],
                    "walls": [
                        {"thicknessMm": 150.0}, {"thicknessMm": 150.0},
                        {"thicknessMm": 150.0}, {"thicknessMm": 150.0}
                    ],
                    "floorFinish": "wood-walnut",
                    "floorFinishZones": [{
                        "verticesMm": [[0.0, 0.0], [4000.0, 0.0], [4000.0, 1400.0], [0.0, 1400.0]],
                        "finish": {"pattern": "ceramic-tile", "baseColor": "#DCD8CE"}
                    }],
                    "wallFinishRegions": [{
                        "wallIndex": 0,
                        "side": "Left",
                        "startMm": 500.0,
                        "endMm": 2900.0,
                        "bottomMm": 900.0,
                        "topMm": 1500.0,
                        "finish": {"pattern": "mosaic-linear", "baseColor": "#E3E7EA"}
                    }],
                    "constructionBodies": [{
                        "name": "Kitchen Bulkhead",
                        "footprint": {"startMm": [500.0, 300.0], "endMm": [2900.0, 300.0], "widthMm": 600.0},
                        "dropMm": 350.0
                    }],
                    "items": [
                        {
                            "id": "counter-1",
                            "name": "Countertop",
                            "dimensionsMm": [2400.0, 620.0, 40.0],
                            "parametric": {
                                "revision": 1,
                                "archetype": "countertop",
                                "widthMm": 2400.0,
                                "depthMm": 620.0,
                                "heightMm": 40.0
                            },
                            "placement": {"kind": "floor", "positionMm": [1700.0, 310.0], "elevationMm": 860.0}
                        },
                        {
                            "id": "coffee-1",
                            "name": "Coffee Maker",
                            "dimensionsMm": [260.0, 300.0, 340.0],
                            "supportedBy": {
                                "hostItemId": "counter-1",
                                "surface": "top",
                                "clearanceMm": 0.0,
                                "localPositionMm": [300.0, 0.0]
                            },
                            "presentation": "staging",
                            "placement": {"kind": "floor", "positionMm": [1700.0, 310.0]}
                        }
                    ]
                },
                "placement": {"mode": "free", "positionMm": [0.0, 0.0], "rotationDeg": 0.0, "anchor": "origin"}
            },
            "assets": {}
        });
        let (code, body) = edit_json(h, &req);
        assert_eq!(code, status::OK, "{}", last_error(h));
        let body = body.unwrap();
        assert_eq!(body["roomAssets"]["parametric"], 1);
        assert_eq!(body["roomAssets"]["placeholder"], 1);

        {
            let (plan, _lease) = crate::resolve(h).unwrap();
            let guard = plan.lock().unwrap();
            let doc = guard.session().document();
            assert_eq!(doc.construction_bodies.len(), 1);
            assert_eq!(
                doc.construction_bodies[0].bottom_offsets_mm,
                [2250.0, 2250.0]
            );
            assert_eq!(
                domowik_format::finishes::room_floor_finish_zones(&doc.room_records[0])
                    .unwrap()
                    .len(),
                1
            );
            let coffee = doc
                .asset_instances
                .iter()
                .find(|a| a.display_name.as_deref() == Some("Coffee Maker"))
                .unwrap();
            let counter = doc
                .asset_instances
                .iter()
                .find(|a| a.display_name.as_deref() == Some("Countertop"))
                .unwrap();
            assert_eq!(coffee.supported_by_host(), Some(counter.id));
            assert_eq!(coffee.editor_elevation_mm(), Some(900.0));
        }
        assert_eq!(domowik_plan_close(h), status::OK);
    }
}
