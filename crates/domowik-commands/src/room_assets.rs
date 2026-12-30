//! Model bytes for the items of a placed room fragment.
//!
//! A v2 [`RoomFragment`] item may name a GLB by content digest. Placing the
//! fragment embeds those bytes in the plan so it renders real models and
//! reopens offline. Two steps, shared by the CLI and the editor bridge:
//!
//! 1. [`prepare_room_assets`] gathers each unique digest's bytes from a
//!    caller-supplied resolver, checks them, reads their licence and
//!    attribution into an [`AssetDescriptor`], and rewrites every item whose
//!    model cannot be used to [`FRAGMENT_PLACEHOLDER_DIGEST`]. It never
//!    mutates the plan, so previews and dry runs stay read-only.
//! 2. [`commit_room_assets`] stores the bytes and descriptors and commits the
//!    placement batch together: if the batch is refused, nothing is stored.
//!
//! Embedded bytes are package content, not operations. Undoing the placement
//! leaves them in the plan's model library, unreferenced, so redo needs no
//! second fetch; this matches an explicit model import.
//!
//! Limits are bytes: at most [`MAX_ROOM_ASSET_BYTES`] per model,
//! [`MAX_ROOM_ASSETS_TOTAL_BYTES`] of newly embedded models per fragment and
//! [`MAX_ROOM_ASSET_DIGESTS`] unique digests. A digest over a limit falls back
//! to the placeholder; the placement itself is never refused for a model.

use crate::error::Result;
use domowik_assets::{AssetDescriptor, Provenance, Requirement};
use domowik_container::Plan;
use domowik_document::operation::Operation;
use domowik_edit::room_placement::{
    resolve_parametric_fragment_item, validate_room_fragment, RoomFragment,
    FRAGMENT_PLACEHOLDER_DIGEST,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

/// Largest model accepted for one fragment item, in bytes.
pub const MAX_ROOM_ASSET_BYTES: usize = 2 * 1024 * 1024;
/// Largest total of newly embedded model bytes for one fragment.
pub const MAX_ROOM_ASSETS_TOTAL_BYTES: usize = 8 * 1024 * 1024;
/// Most unique model digests one fragment may resolve.
pub const MAX_ROOM_ASSET_DIGESTS: usize = 256;
/// Media type of every model this module embeds.
pub const ROOM_ASSET_MEDIA_TYPE: &str = "model/gltf-binary";
/// Descriptor purpose shared with models imported into the editor library.
pub const ROOM_ASSET_PURPOSE: &str = "furniture-model";
/// Source description when the model names no `sourceUrl`.
const DEFAULT_SOURCE: &str = "room fragment item model";

/// Where model bytes come from, and how they are checked.
pub struct RoomAssetSource<'a> {
    /// The bytes stored under a `sha256:<hex>` digest, or why there are none.
    /// Called at most once per digest. Should stop reading past
    /// [`MAX_ROOM_ASSET_BYTES`] + 1 bytes; longer answers are refused anyway.
    pub resolve: &'a mut dyn FnMut(&str) -> std::result::Result<Vec<u8>, String>,
    /// Validates GLB bytes and returns their glTF `asset` object, for example
    /// `domowik_models::inspect_glb`. Injected so this crate stays free of
    /// model decoders.
    pub inspect: &'a dyn Fn(&[u8]) -> std::result::Result<Value, String>,
}

/// What happened to one item's model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum ItemAssetOutcome {
    /// The item named no model; it stays a parametric placeholder box.
    Placeholder,
    /// Recognized first-party `catalogId` converted to native Rust parametric furniture
    /// at exact measured dimensions (no GLB fetch or embedding required).
    Parametric { archetype: String },
    /// The model's bytes are embedded by this placement.
    Embedded,
    /// The plan already embedded these bytes.
    Reused,
    /// The model could not be used; the item became a placeholder.
    Fallback { reason: String },
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

/// One item's model outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemAssetReport {
    pub item_index: usize,
    pub name: String,
    /// The digest the fragment asked for, when it named a model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(flatten)]
    pub outcome: ItemAssetOutcome,
}

/// Per-item outcomes and their counts. Counts are items, except
/// `new_models`, which counts unique models newly embedded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomAssetReport {
    pub embedded: usize,
    pub reused: usize,
    pub fallback: usize,
    pub placeholder: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub parametric: usize,
    pub new_models: usize,
    pub items: Vec<ItemAssetReport>,
}

/// One checked model, ready to store.
#[derive(Debug, Clone)]
pub struct PreparedBlob {
    pub digest: String,
    pub bytes: Vec<u8>,
    pub descriptor: AssetDescriptor,
}

/// The fragment to place, with unusable models replaced by the placeholder,
/// plus the models to store with it.
#[derive(Debug, Clone)]
pub struct PreparedRoomAssets {
    pub fragment: RoomFragment,
    /// Ascending by digest; none is already embedded in the plan.
    pub blobs: Vec<PreparedBlob>,
    pub report: RoomAssetReport,
}

/// Resolves and checks the models `fragment` names. Read-only.
///
/// `embedded` answers whether the plan already holds a digest's bytes; those
/// are reused without calling the resolver. With no `source`, every other
/// model falls back to the placeholder, so a placement never leaves a digest
/// the plan cannot resolve. Fails only when the fragment itself is invalid.
pub fn prepare_room_assets(
    fragment: RoomFragment,
    embedded: &dyn Fn(&str) -> bool,
    source: Option<RoomAssetSource<'_>>,
) -> Result<PreparedRoomAssets> {
    prepare_room_assets_with_options(fragment, embedded, source, false)
}

/// Like [`prepare_room_assets`], optionally converting recognized first-party
/// `catalogId` items to parametric furniture BEFORE resolving or fetching model
/// blobs (while always preserving private/custom GLBs without a recognized
/// first-party `catalogId` verbatim).
pub fn prepare_room_assets_with_options(
    mut fragment: RoomFragment,
    embedded: &dyn Fn(&str) -> bool,
    mut source: Option<RoomAssetSource<'_>>,
    prefer_parametric: bool,
) -> Result<PreparedRoomAssets> {
    validate_room_fragment(&fragment)?;

    let parametric_archetypes: Vec<Option<&'static str>> = fragment
        .items
        .iter()
        .map(|item| {
            if prefer_parametric {
                resolve_parametric_fragment_item(item).map(|spec| spec.archetype_id())
            } else {
                None
            }
        })
        .collect();

    let mut decided: BTreeMap<String, ItemAssetOutcome> = BTreeMap::new();
    let mut blobs: BTreeMap<String, PreparedBlob> = BTreeMap::new();
    let mut total = 0usize;
    for (item_index, item) in fragment.items.iter().enumerate() {
        if parametric_archetypes[item_index].is_some() {
            continue;
        }
        let Some(digest) = item
            .digest
            .as_deref()
            .filter(|d| *d != FRAGMENT_PLACEHOLDER_DIGEST)
        else {
            continue;
        };
        if decided.contains_key(digest) {
            continue;
        }
        let outcome = if embedded(digest) {
            ItemAssetOutcome::Reused
        } else if decided.len() >= MAX_ROOM_ASSET_DIGESTS {
            fallback(format!(
                "too-many-models: a fragment may name at most {MAX_ROOM_ASSET_DIGESTS} models"
            ))
        } else {
            match source.as_mut() {
                None => fallback("unavailable: no model source was given".into()),
                Some(source) => match load(source, digest, &item.name, total) {
                    Ok(blob) => {
                        total += blob.bytes.len();
                        blobs.insert(digest.to_owned(), blob);
                        ItemAssetOutcome::Embedded
                    }
                    Err(reason) => fallback(reason),
                },
            }
        };
        decided.insert(digest.to_owned(), outcome);
    }

    let mut report = RoomAssetReport {
        new_models: blobs.len(),
        ..Default::default()
    };
    for (item_index, item) in fragment.items.iter_mut().enumerate() {
        if let Some(archetype) = parametric_archetypes[item_index] {
            item.digest = None;
            report.parametric += 1;
            report.items.push(ItemAssetReport {
                item_index,
                name: item.name.clone(),
                digest: None,
                outcome: ItemAssetOutcome::Parametric {
                    archetype: archetype.to_owned(),
                },
            });
            continue;
        }
        let requested = item
            .digest
            .clone()
            .filter(|d| d != FRAGMENT_PLACEHOLDER_DIGEST);
        let outcome = match &requested {
            None => ItemAssetOutcome::Placeholder,
            Some(digest) => decided[digest].clone(),
        };
        match &outcome {
            ItemAssetOutcome::Placeholder => report.placeholder += 1,
            ItemAssetOutcome::Parametric { .. } => report.parametric += 1,
            ItemAssetOutcome::Embedded => report.embedded += 1,
            ItemAssetOutcome::Reused => report.reused += 1,
            ItemAssetOutcome::Fallback { .. } => {
                report.fallback += 1;
                item.digest = Some(FRAGMENT_PLACEHOLDER_DIGEST.to_owned());
            }
        }
        report.items.push(ItemAssetReport {
            item_index,
            name: item.name.clone(),
            digest: requested,
            outcome,
        });
    }

    Ok(PreparedRoomAssets {
        fragment,
        blobs: blobs.into_values().collect(),
        report,
    })
}

fn fallback(reason: String) -> ItemAssetOutcome {
    ItemAssetOutcome::Fallback { reason }
}

/// Fetches and checks one digest's model. `used` is the byte total already
/// accepted for this fragment.
fn load(
    source: &mut RoomAssetSource<'_>,
    digest: &str,
    name: &str,
    used: usize,
) -> std::result::Result<PreparedBlob, String> {
    let bytes = (source.resolve)(digest).map_err(|e| format!("unavailable: {e}"))?;
    if bytes.is_empty() || bytes.len() > MAX_ROOM_ASSET_BYTES {
        return Err(format!(
            "model-too-large: {} bytes; a model must be 1..={MAX_ROOM_ASSET_BYTES} bytes",
            bytes.len()
        ));
    }
    if used + bytes.len() > MAX_ROOM_ASSETS_TOTAL_BYTES {
        return Err(format!(
            "models-too-large: this fragment's models exceed {MAX_ROOM_ASSETS_TOTAL_BYTES} bytes"
        ));
    }
    let actual = domowik_container::digest_of(&bytes);
    if actual != digest {
        return Err(format!("digest-mismatch: the bytes hash to {actual}"));
    }
    let asset = (source.inspect)(&bytes).map_err(|e| format!("invalid-model: {e}"))?;
    let descriptor = descriptor_for(digest, bytes.len(), &asset, name);
    let faults = descriptor.validate();
    if !faults.is_empty() {
        let faults: Vec<String> = faults.iter().map(ToString::to_string).collect();
        return Err(format!("invalid-provenance: {}", faults.join("; ")));
    }
    Ok(PreparedBlob {
        digest: digest.to_owned(),
        bytes,
        descriptor,
    })
}

/// The descriptor for a checked GLB, carrying the licence and attribution
/// the model declares in `asset.copyright` and `asset.extras`.
///
/// When the model states attribution but no `license`, the expression is
/// SPDX `NOASSERTION` rather than a guess.
fn descriptor_for(digest: &str, byte_length: usize, asset: &Value, name: &str) -> AssetDescriptor {
    let (author, source_url, license) = domowik_assets::extract_glb_attribution(asset);
    AssetDescriptor {
        digest: digest.to_owned(),
        byte_length: byte_length as u64,
        media_type: ROOM_ASSET_MEDIA_TYPE.to_owned(),
        purpose: ROOM_ASSET_PURPOSE.to_owned(),
        encoding: "identity".to_owned(),
        requirement: Requirement::Optional,
        provenance: Provenance {
            display_name: Some(name.to_owned()),
            source_description: Some(source_url.unwrap_or_else(|| DEFAULT_SOURCE.into())),
            author,
            acquired_at: None,
        },
        license,
        placeholder_dimensions: None,
        hints: Vec::new(),
        unknown: Default::default(),
    }
}

/// Stores `blobs` and commits `operations` as one batch, or changes nothing.
///
/// Bytes or descriptors the plan already holds are kept as they are. If the
/// batch is refused, everything this call added is removed again before the
/// error returns.
pub fn commit_room_assets(
    plan: &mut Plan,
    operations: Vec<Operation>,
    blobs: Vec<PreparedBlob>,
) -> Result<Uuid> {
    let mut added_bytes = Vec::new();
    let mut added_descriptors = Vec::new();
    let mut stored = Ok(());
    for blob in blobs {
        if !plan.descriptors().contains_key(&blob.digest) {
            let value = serde_json::to_value(&blob.descriptor).expect("a descriptor serialises");
            if let Err(e) = plan.insert_descriptor(&blob.digest, value) {
                stored = Err(e.into());
                break;
            }
            added_descriptors.push(blob.digest.clone());
        }
        if let std::collections::btree_map::Entry::Vacant(slot) =
            plan.assets.entry(blob.digest.clone())
        {
            slot.insert(blob.bytes);
            added_bytes.push(blob.digest);
        }
    }
    let committed = stored.and_then(|()| crate::edit::commit(plan, operations));
    if committed.is_err() {
        for digest in &added_bytes {
            plan.assets.remove(digest);
        }
        for digest in &added_descriptors {
            plan.remove_descriptor(digest);
        }
    }
    committed
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_document::session::Session;
    use domowik_edit::room_placement::{
        place_room_operations, FragmentItem, FragmentItemPlacement, FragmentWall, PlacementAnchor,
        RoomPlacementMode, RoomPlacementRequest, ROOM_FRAGMENT_V2_VERSION,
    };
    use domowik_format::{Entity, Level};
    use serde_json::json;

    /// A one-triangle GLB with horizontal extent, in the layout of the
    /// repository's other test builders; `asset` becomes its `asset` object.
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

    fn cc_by_glb() -> Vec<u8> {
        glb(json!({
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
        }))
    }

    fn item(name: &str, digest: Option<&str>, x: f64) -> FragmentItem {
        FragmentItem {
            name: name.into(),
            role: None,
            catalog_id: None,
            digest: digest.map(str::to_owned),
            dimensions_mm: [800.0, 900.0, 900.0],
            material_colors: None,
            placement: FragmentItemPlacement::Floor {
                position_mm: [x, 1500.0],
                rotation_deg: 0.0,
                elevation_mm: 0.0,
            },
        }
    }

    fn fragment(items: Vec<FragmentItem>) -> RoomFragment {
        RoomFragment {
            schema_version: ROOM_FRAGMENT_V2_VERSION,
            name: Some("Den".into()),
            ceiling_height_mm: Some(2600.0),
            vertices_mm: vec![[0.0, 0.0], [4000.0, 0.0], [4000.0, 3000.0], [0.0, 3000.0]],
            walls: vec![
                FragmentWall {
                    thickness_mm: 120.0,
                    height_mm: None,
                    exterior: None,
                    interior_color: None,
                    calibrated: None,
                };
                4
            ],
            openings: Vec::new(),
            floor_finish: None,
            calibrated: None,
            items,
        }
    }

    fn plan_with_level() -> (Plan, Uuid) {
        let mut session = Session::new();
        let level = Level::new("Ground");
        let level_id = level.id;
        session
            .commit(vec![Operation::create(Entity::Level(level))])
            .unwrap();
        (Plan::unsaved(session), level_id)
    }

    fn inspect(bytes: &[u8]) -> std::result::Result<Value, String> {
        domowik_models::inspect_glb(bytes)
    }

    /// Prepares `fragment` against `plan` with `store` as the only source.
    fn prepare(
        plan: &Plan,
        fragment: RoomFragment,
        store: &BTreeMap<String, Vec<u8>>,
        calls: &mut Vec<String>,
    ) -> PreparedRoomAssets {
        let mut resolve = |digest: &str| {
            calls.push(digest.to_owned());
            store
                .get(digest)
                .cloned()
                .ok_or_else(|| "not found".to_owned())
        };
        prepare_room_assets(
            fragment,
            &|d| plan.assets.contains_key(d),
            Some(RoomAssetSource {
                resolve: &mut resolve,
                inspect: &inspect,
            }),
        )
        .unwrap()
    }

    fn reason(report: &RoomAssetReport, index: usize) -> String {
        match &report.items[index].outcome {
            ItemAssetOutcome::Fallback { reason } => reason.clone(),
            other => panic!("item {index} did not fall back: {other:?}"),
        }
    }

    #[test]
    fn a_valid_model_is_embedded_with_its_licence_and_attribution() {
        let (plan, _) = plan_with_level();
        let bytes = cc_by_glb();
        let digest = domowik_container::digest_of(&bytes);
        let store = BTreeMap::from([(digest.clone(), bytes.clone())]);
        let prepared = prepare(
            &plan,
            fragment(vec![item("Armchair", Some(&digest), 1000.0)]),
            &store,
            &mut Vec::new(),
        );
        assert_eq!(prepared.report.embedded, 1);
        assert_eq!(prepared.report.new_models, 1);
        assert_eq!(prepared.fragment.items[0].digest.as_deref(), Some(&*digest));
        let blob = &prepared.blobs[0];
        assert_eq!(blob.bytes, bytes);
        let d = &blob.descriptor;
        assert_eq!(d.media_type, "model/gltf-binary");
        assert_eq!(d.purpose, "furniture-model");
        assert_eq!(d.requirement, Requirement::Optional);
        assert_eq!(d.provenance.display_name.as_deref(), Some("Armchair"));
        assert_eq!(d.provenance.author.as_deref(), Some("A. Maker"));
        assert_eq!(
            d.provenance.source_description.as_deref(),
            Some("https://example.org/armchair")
        );
        let license = d.license.as_ref().expect("licence recorded");
        assert_eq!(license.expression, "CC-BY-4.0");
        assert_eq!(license.copyright.as_deref(), Some("2026 A. Maker"));
        assert_eq!(license.credit.as_deref(), Some("Armchair by A. Maker"));
        assert_eq!(
            license.changes.as_deref(),
            Some("Rescaled to the measured size")
        );
        assert_eq!(license.notice.as_deref(), Some("Licensed under CC BY 4.0"));
        assert!(d.validate().is_empty());
    }

    #[test]
    fn mismatched_invalid_oversize_and_missing_models_fall_back() {
        let (plan, _) = plan_with_level();
        let good = cc_by_glb();
        let claimed = domowik_container::digest_of(b"some other bytes");
        let not_glb = b"solid cube\nendsolid".to_vec();
        let not_glb_digest = domowik_container::digest_of(&not_glb);
        let huge = vec![0u8; MAX_ROOM_ASSET_BYTES + 1];
        let huge_digest = domowik_container::digest_of(&huge);
        let missing = domowik_container::digest_of(b"never stored");
        let store = BTreeMap::from([
            (claimed.clone(), good),
            (not_glb_digest.clone(), not_glb),
            (huge_digest.clone(), huge),
        ]);
        let prepared = prepare(
            &plan,
            fragment(vec![
                item("Mismatch", Some(&claimed), 600.0),
                item("Not a model", Some(&not_glb_digest), 1400.0),
                item("Huge", Some(&huge_digest), 2200.0),
                item("Missing", Some(&missing), 3000.0),
                item("Box", None, 3400.0),
            ]),
            &store,
            &mut Vec::new(),
        );
        let r = &prepared.report;
        assert_eq!((r.fallback, r.placeholder, r.embedded), (4, 1, 0));
        assert!(
            reason(r, 0).starts_with("digest-mismatch"),
            "{}",
            reason(r, 0)
        );
        assert!(
            reason(r, 1).starts_with("invalid-model"),
            "{}",
            reason(r, 1)
        );
        assert!(
            reason(r, 2).starts_with("model-too-large"),
            "{}",
            reason(r, 2)
        );
        assert!(reason(r, 3).starts_with("unavailable"), "{}", reason(r, 3));
        assert!(prepared.blobs.is_empty());
        assert!(prepared.fragment.items.iter().all(|i| i
            .digest
            .as_deref()
            .unwrap_or(FRAGMENT_PLACEHOLDER_DIGEST)
            == FRAGMENT_PLACEHOLDER_DIGEST));
    }

    #[test]
    fn the_fragment_budget_caps_total_new_bytes() {
        let (plan, _) = plan_with_level();
        // Valid GLBs padded inside their JSON chunk to just under 2 MiB.
        let padded = |tag: &str| {
            glb(
                json!({"version": "2.0", "extras": {"pad": "x".repeat(MAX_ROOM_ASSET_BYTES - 1024), "tag": tag}}),
            )
        };
        let models: Vec<Vec<u8>> = (0..5).map(|i| padded(&i.to_string())).collect();
        let digests: Vec<String> = models
            .iter()
            .map(|m| domowik_container::digest_of(m))
            .collect();
        let store = digests.iter().cloned().zip(models).collect();
        let items = digests
            .iter()
            .enumerate()
            .map(|(i, d)| item(&format!("Item {i}"), Some(d), 500.0 + 600.0 * i as f64))
            .collect();
        let prepared = prepare(&plan, fragment(items), &store, &mut Vec::new());
        assert_eq!(prepared.report.embedded, 4);
        assert!(reason(&prepared.report, 4).starts_with("models-too-large"));
        let total: usize = prepared.blobs.iter().map(|b| b.bytes.len()).sum();
        assert!(total <= MAX_ROOM_ASSETS_TOTAL_BYTES);
    }

    #[test]
    fn one_digest_on_two_items_is_fetched_and_stored_once() {
        let (plan, _) = plan_with_level();
        let bytes = cc_by_glb();
        let digest = domowik_container::digest_of(&bytes);
        let store = BTreeMap::from([(digest.clone(), bytes)]);
        let mut calls = Vec::new();
        let prepared = prepare(
            &plan,
            fragment(vec![
                item("Left chair", Some(&digest), 1000.0),
                item("Right chair", Some(&digest), 3000.0),
            ]),
            &store,
            &mut calls,
        );
        assert_eq!(calls, vec![digest.clone()]);
        assert_eq!(prepared.report.embedded, 2);
        assert_eq!(prepared.report.new_models, 1);
        assert_eq!(prepared.blobs.len(), 1);
    }

    #[test]
    fn a_digest_already_in_the_plan_is_reused_without_fetching() {
        let (mut plan, _) = plan_with_level();
        let bytes = cc_by_glb();
        let digest = domowik_container::digest_of(&bytes);
        plan.assets.insert(digest.clone(), bytes);
        let mut calls = Vec::new();
        let prepared = prepare(
            &plan,
            fragment(vec![item("Chair", Some(&digest), 1000.0)]),
            &BTreeMap::new(),
            &mut calls,
        );
        assert!(calls.is_empty());
        assert_eq!(prepared.report.reused, 1);
        assert!(prepared.blobs.is_empty());
        assert_eq!(prepared.fragment.items[0].digest.as_deref(), Some(&*digest));
    }

    #[test]
    fn without_a_source_unknown_digests_become_placeholders() {
        let digest = domowik_container::digest_of(b"elsewhere");
        let prepared = prepare_room_assets(
            fragment(vec![item("Chair", Some(&digest), 1000.0)]),
            &|_| false,
            None,
        )
        .unwrap();
        assert_eq!(prepared.report.fallback, 1);
        assert_eq!(
            prepared.fragment.items[0].digest.as_deref(),
            Some(FRAGMENT_PLACEHOLDER_DIGEST)
        );
    }

    fn request(level_id: Uuid, fragment: RoomFragment, x: f64) -> RoomPlacementRequest {
        RoomPlacementRequest {
            level_id,
            fragment,
            placement: RoomPlacementMode::Free {
                position_mm: [x, 0.0],
                rotation_deg: 0.0,
                anchor: PlacementAnchor::BboxCenter,
            },
        }
    }

    #[test]
    fn commit_stores_models_with_the_batch_and_a_refused_batch_stores_nothing() {
        let (mut plan, level_id) = plan_with_level();
        let bytes = cc_by_glb();
        let digest = domowik_container::digest_of(&bytes);
        let store = BTreeMap::from([(digest.clone(), bytes.clone())]);
        let den = fragment(vec![item("Chair", Some(&digest), 1000.0)]);

        // A batch the session refuses: the room's operations replayed on a
        // plan that already holds them collide on entity identity.
        let prepared = prepare(&plan, den.clone(), &store, &mut Vec::new());
        let ops = place_room_operations(
            plan.document(),
            &request(level_id, prepared.fragment.clone(), 0.0),
        )
        .unwrap()
        .operations;
        crate::edit::commit(&mut plan, ops.clone()).unwrap();
        let depth = plan.session_ref().undo_depth();
        let refused = commit_room_assets(&mut plan, ops, prepared.blobs);
        assert!(refused.is_err());
        assert!(plan.assets.is_empty(), "a refused placement stored bytes");
        assert!(
            plan.descriptors().is_empty(),
            "a refused placement stored a descriptor"
        );
        assert_eq!(plan.session_ref().undo_depth(), depth);

        // The same models with an admissible batch are stored with it.
        let prepared = prepare(&plan, den, &store, &mut Vec::new());
        let ops = place_room_operations(
            plan.document(),
            &request(level_id, prepared.fragment.clone(), 10_000.0),
        )
        .unwrap()
        .operations;
        commit_room_assets(&mut plan, ops, prepared.blobs).unwrap();
        assert_eq!(plan.assets.get(&digest), Some(&bytes));
        let stored: AssetDescriptor =
            serde_json::from_value(plan.descriptors()[&digest].clone()).unwrap();
        assert_eq!(
            stored.license.unwrap().credit.as_deref(),
            Some("Armchair by A. Maker")
        );
        assert!(plan
            .document()
            .asset_instances
            .iter()
            .any(|a| a.model_digest() == Some(digest.as_str())));
    }

    #[test]
    fn prefer_parametric_converts_recognized_catalog_items_and_preserves_private_glbs() {
        use domowik_edit::room_placement::{
            place_room_operations_with_options, RoomPlacementOptions,
        };
        use domowik_format::appearance::RgbColor;

        let (mut plan, level_id) = plan_with_level();
        let private_glb = cc_by_glb();
        let private_digest = domowik_container::digest_of(&private_glb);
        let catalog_digest = domowik_container::digest_of(b"catalog-glb-not-fetched");

        let mut sofa_item = item("Living Sofa", Some(&catalog_digest), 1500.0);
        sofa_item.catalog_id = Some("left-sectional".into());
        sofa_item.dimensions_mm = [2450.0, 1520.0, 860.0];
        sofa_item.material_colors = Some(BTreeMap::from([(
            "default".to_owned(),
            RgbColor([0x40, 0x55, 0x6A]),
        )]));

        let mut oversized_item = item("Huge Custom Wardrobe", Some(&catalog_digest), 2500.0);
        oversized_item.catalog_id = Some("double-wardrobe".into());
        oversized_item.dimensions_mm = [9500.0, 600.0, 2100.0]; // outside parametric bounds

        let private_item = item("Custom Heirloom Chair", Some(&private_digest), 3200.0);

        let frag = fragment(vec![sofa_item, oversized_item, private_item]);
        let mut fetched = Vec::new();
        let mut resolve = |digest: &str| {
            fetched.push(digest.to_owned());
            if digest == private_digest {
                Ok(private_glb.clone())
            } else {
                Err("not in private store".into())
            }
        };
        let prepared = prepare_room_assets_with_options(
            frag,
            &|d| plan.assets.contains_key(d),
            Some(RoomAssetSource {
                resolve: &mut resolve,
                inspect: &domowik_models::inspect_glb,
            }),
            true,
        )
        .unwrap();

        // Recognized sectional converted to parametric (zero fetch for it),
        // oversized wardrobe fell back (preserving exact 9500 mm scan measurement),
        // private GLB without catalogId embedded verbatim!
        assert_eq!(prepared.report.parametric, 1);
        assert_eq!(prepared.report.embedded, 1);
        assert_eq!(prepared.report.fallback, 1);
        assert_eq!(
            prepared.report.items[0].outcome,
            ItemAssetOutcome::Parametric {
                archetype: "sofa".into()
            }
        );
        assert_eq!(prepared.report.items[2].outcome, ItemAssetOutcome::Embedded);

        let ops = place_room_operations_with_options(
            plan.document(),
            &request(level_id, prepared.fragment, 0.0),
            RoomPlacementOptions {
                prefer_parametric: true,
            },
        )
        .unwrap()
        .operations;
        commit_room_assets(&mut plan, ops, prepared.blobs).unwrap();

        // Saving and reopening exercises the 0.4 container schema gate and round-trip.
        let bytes = plan
            .encode()
            .expect("save 0.4 archive with parametric item");
        let reopened = Plan::open_bytes("room.domo", &bytes).expect("reopen 0.4 archive");
        let instances = &reopened.document().asset_instances;
        let sofa = instances
            .iter()
            .find(|a| a.display_name.as_deref() == Some("Living Sofa"))
            .unwrap();
        let spec = sofa
            .parametric()
            .expect("sectional converted to parametric");
        assert_eq!(spec.archetype_id(), "sofa");
        assert_eq!(spec.dimensions_mm(), [2450.0, 1520.0, 860.0]);
        assert_eq!(
            sofa.unknown.get("catalogId").and_then(Value::as_str),
            Some("left-sectional")
        );

        let heirloom = instances
            .iter()
            .find(|a| a.display_name.as_deref() == Some("Custom Heirloom Chair"))
            .unwrap();
        assert!(!heirloom.is_parametric());
        assert_eq!(heirloom.model_digest(), Some(private_digest.as_str()));

        let oversized = instances
            .iter()
            .find(|a| a.display_name.as_deref() == Some("Huge Custom Wardrobe"))
            .unwrap();
        assert!(!oversized.is_parametric());
        assert_eq!(
            oversized.unknown.get("editorFootprintMm"),
            Some(&json!([9500.0, 600.0]))
        );
    }

    #[test]
    fn prefer_parametric_respects_floor_surface_thickness_and_excludes_non_rug_surfaces() {
        use domowik_edit::room_placement::{
            place_room_operations_with_options, FragmentItemPlacement, RoomPlacementOptions,
        };

        let (mut plan, level_id) = plan_with_level();
        let catalog_digest = domowik_container::digest_of(b"catalog-glb-floor-surface");

        // 1. FloorSurface side-table (8 mm thick surface, 500 mm dimensionsMm[2]) MUST NOT convert
        //    into a 500 mm standing table.
        let mut table_surface = item("Side Table Mat", Some(&catalog_digest), 1200.0);
        table_surface.catalog_id = Some("side-table".into());
        table_surface.dimensions_mm = [500.0, 500.0, 500.0];
        table_surface.placement = FragmentItemPlacement::FloorSurface {
            position_mm: [1200.0, 1200.0],
            rotation_deg: 0.0,
            thickness_mm: 8.0,
        };

        // 2. FloorSurface rug with 100 mm thickness exceeds RugParams::MAX_HEIGHT_MM (40 mm)
        //    and MUST NOT bypass the max height.
        let mut thick_rug = item("Thick Platform Rug", Some(&catalog_digest), 2200.0);
        thick_rug.catalog_id = Some("rectangular-area-rug".into());
        thick_rug.dimensions_mm = [2000.0, 1400.0, 10.0];
        thick_rug.placement = FragmentItemPlacement::FloorSurface {
            position_mm: [2200.0, 1600.0],
            rotation_deg: 0.0,
            thickness_mm: 100.0,
        };

        // 3. FloorSurface rug with valid 18 mm thickness converts with height_mm == 18.0!
        let mut valid_rug = item("Living Rug", Some(&catalog_digest), 2600.0);
        valid_rug.catalog_id = Some("rectangular-area-rug".into());
        valid_rug.dimensions_mm = [2100.0, 1500.0, 12.0];
        valid_rug.placement = FragmentItemPlacement::FloorSurface {
            position_mm: [2600.0, 2200.0],
            rotation_deg: 0.0,
            thickness_mm: 18.0,
        };

        let frag = fragment(vec![table_surface, thick_rug, valid_rug]);
        let prepared = prepare_room_assets_with_options(frag, &|_| false, None, true).unwrap();
        assert_eq!(prepared.report.parametric, 1);
        assert_eq!(prepared.report.fallback, 2);
        assert_eq!(
            prepared.report.items[2].outcome,
            ItemAssetOutcome::Parametric {
                archetype: "rug".into()
            }
        );

        let ops = place_room_operations_with_options(
            plan.document(),
            &request(level_id, prepared.fragment, 0.0),
            RoomPlacementOptions {
                prefer_parametric: true,
            },
        )
        .unwrap()
        .operations;
        commit_room_assets(&mut plan, ops, prepared.blobs).unwrap();

        let instances = &plan.document().asset_instances;
        let placed_table = instances
            .iter()
            .find(|a| a.display_name.as_deref() == Some("Side Table Mat"))
            .unwrap();
        assert!(!placed_table.is_parametric());

        let placed_thick = instances
            .iter()
            .find(|a| a.display_name.as_deref() == Some("Thick Platform Rug"))
            .unwrap();
        assert!(!placed_thick.is_parametric());

        let placed_rug = instances
            .iter()
            .find(|a| a.display_name.as_deref() == Some("Living Rug"))
            .unwrap();
        let rug_spec = placed_rug.parametric().expect("valid rug converted");
        assert_eq!(rug_spec.dimensions_mm(), [2100.0, 1500.0, 18.0]);
    }
}
