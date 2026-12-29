//! `domowik furniture` CLI commands for parametric furniture discovery,
//! placement, customization, and atomic source replacement (parametric ↔ model).

use crate::{refs, CliError, Result};
use domowik_container::Plan;
use domowik_edit::furniture::{
    place_parametric, replace_asset_source, update_parametric, ReplaceSizingMode,
    ReplaceSourceTarget,
};
use domowik_format::{
    describe_parametric_archetype, parametric_archetypes, AssetDigest, AutoCount, BaseStyle,
    DetailLevel, DoorMechanism, FrontStyle, HandleStyle, ParametricAsset, ParametricKind,
};
use serde_json::json;
use std::io::Read;
use std::path::Path;

const MAX_MODEL_IMPORT_BYTES: u64 = 64 * 1024 * 1024;

/// Optional parameter overrides parsed from CLI flags or MCP requests.
#[derive(Debug, Clone, Default)]
pub struct ParametricPatch {
    pub preset: Option<String>,
    pub width_mm: Option<f64>,
    pub depth_mm: Option<f64>,
    pub height_mm: Option<f64>,
    pub doors: Option<AutoCount>,
    pub door_mechanism: Option<DoorMechanism>,
    pub front_style: Option<FrontStyle>,
    pub handle_style: Option<HandleStyle>,
    pub base_style: Option<BaseStyle>,
    pub bottom_drawers: Option<u8>,
    pub detail: Option<DetailLevel>,
}

/// Applies optional overrides onto an existing [`ParametricAsset`].
pub fn apply_patch(spec: &mut ParametricAsset, patch: &ParametricPatch) -> Result<()> {
    if let Some(ref preset) = patch.preset {
        spec.preset = Some(preset.clone());
    }
    match &mut spec.kind {
        ParametricKind::Wardrobe(w) => {
            if let Some(v) = patch.width_mm {
                w.width_mm = v;
            }
            if let Some(v) = patch.depth_mm {
                w.depth_mm = v;
            }
            if let Some(v) = patch.height_mm {
                w.height_mm = v;
            }
            if let Some(v) = patch.doors {
                w.doors = v;
            }
            if let Some(v) = patch.door_mechanism {
                w.door_mechanism = v;
            }
            if let Some(v) = patch.front_style {
                w.front_style = v;
            }
            if let Some(v) = patch.handle_style {
                w.handle_style = v;
            }
            if let Some(v) = patch.base_style {
                w.base_style = v;
            }
            if let Some(v) = patch.bottom_drawers {
                w.bottom_drawers = v;
            }
            if let Some(v) = patch.detail {
                w.detail = v;
            }
        }
    }
    spec.validate().map_err(CliError::Usage)
}

/// Lists all supported parametric furniture archetypes.
pub fn types(json_out: bool) -> Result<String> {
    let all = parametric_archetypes();
    if json_out {
        return Ok(serde_json::to_string_pretty(&json!({ "archetypes": all }))
            .expect("archetypes serialize"));
    }
    let mut out = String::from("Parametric furniture archetypes:\n");
    for a in all {
        let presets: Vec<&str> = a.presets.iter().map(|p| p.id).collect();
        out.push_str(&format!(
            "  {} ({}) — {} [presets: {}]\n",
            a.id,
            a.category,
            a.name,
            presets.join(", ")
        ));
    }
    Ok(out)
}

/// Describes one archetype's bounds, defaults, presets, and material slots.
pub fn describe(archetype: &str, json_out: bool) -> Result<String> {
    let Some(info) = describe_parametric_archetype(archetype) else {
        return Err(CliError::Usage(format!(
            "unknown parametric archetype {archetype:?}; run `domowik furniture types`"
        )));
    };
    let default_spec = ParametricAsset::from_archetype(archetype, None)
        .expect("registered archetype has default spec");
    let materials = domowik_models::parametric::materials(&default_spec).unwrap_or_default();
    if json_out {
        return Ok(serde_json::to_string_pretty(&json!({
            "archetype": info,
            "defaultSpec": default_spec,
            "resolved": default_spec.resolved_summary(),
            "materials": materials,
        }))
        .expect("describe serializes"));
    }
    let mut out = format!("{} ({}) — rev {}\n", info.name, info.id, info.revision);
    out.push_str(&format!(
        "  Width:  {:.0}..={:.0} mm\n  Depth:  {:.0}..={:.0} mm\n  Height: {:.0}..={:.0} mm\n",
        info.width_range_mm[0],
        info.width_range_mm[1],
        info.depth_range_mm[0],
        info.depth_range_mm[1],
        info.height_range_mm[0],
        info.height_range_mm[1],
    ));
    out.push_str(&format!(
        "  Material slots: {}\n",
        info.material_slots.join(", ")
    ));
    out.push_str("  Presets:\n");
    for p in info.presets {
        out.push_str(&format!(
            "    {:18} {:>4.0} × {:>4.0} × {:>4.0} mm ({})\n",
            p.id, p.width_mm, p.depth_mm, p.height_mm, p.label
        ));
    }
    Ok(out)
}

/// Places a parametric furniture instance onto a level and saves the plan.
#[allow(clippy::too_many_arguments)]
pub fn place(
    path: &Path,
    archetype: &str,
    position_mm: [f64; 2],
    rotation_deg: f64,
    level: Option<&str>,
    name: Option<String>,
    patch: &ParametricPatch,
    json_out: bool,
) -> Result<String> {
    let mut spec =
        ParametricAsset::from_archetype(archetype, patch.preset.as_deref()).ok_or_else(|| {
            CliError::Usage(format!(
                "unknown parametric archetype {archetype:?} or preset {:?}",
                patch.preset
            ))
        })?;
    apply_patch(&mut spec, patch)?;

    let mut plan = Plan::open(path)?;
    let label = crate::label(path);
    let level_id = domowik_commands::levels::resolve_level(plan.document(), level, &label)
        .map_err(|e| CliError::Usage(e.to_string()))?;
    let (id, ops) = place_parametric(
        plan.document(),
        level_id,
        spec.clone(),
        position_mm,
        rotation_deg,
        name,
        None,
        None,
    )
    .map_err(CliError::Usage)?;
    plan.commit_and_save(ops)?;
    if json_out {
        let inst = plan.document().asset_instance(id).expect("placed");
        return Ok(serde_json::to_string_pretty(&json!({
            "instanceId": id,
            "shortId": refs::short_id(id),
            "name": inst.display_name,
            "source": spec,
            "resolved": spec.resolved_summary(),
            "geometryKey": spec.geometry_key(),
        }))
        .expect("place serializes"));
    }
    let [w, d, h] = spec.dimensions_mm();
    Ok(format!(
        "Placed parametric {} #{} ({:.0} × {:.0} × {:.0} mm) at ({:.0}, {:.0}).",
        spec.archetype_id(),
        refs::short_id(id),
        w,
        d,
        h,
        position_mm[0],
        position_mm[1]
    ))
}

/// Updates an existing parametric furniture instance's parameters and saves.
pub fn update(
    path: &Path,
    reference: &str,
    name: Option<String>,
    patch: &ParametricPatch,
    json_out: bool,
) -> Result<String> {
    let mut plan = Plan::open(path)?;
    let inst = resolve_instance(plan.document(), reference)?;
    let id = inst.id;
    let mut spec = inst.parametric().cloned().ok_or_else(|| {
        CliError::Usage(format!(
            "asset #{} is not parametric; use `domowik furniture replace` to convert it",
            refs::short_id(id)
        ))
    })?;
    if let Some(ref preset) = patch.preset {
        if let Some(preset_spec) =
            ParametricAsset::from_archetype(spec.archetype_id(), Some(preset))
        {
            spec = preset_spec;
        } else {
            return Err(CliError::Usage(format!(
                "unknown preset {preset:?} for {}",
                spec.archetype_id()
            )));
        }
    }
    apply_patch(&mut spec, patch)?;
    let ops =
        update_parametric(plan.document(), id, spec.clone(), name).map_err(CliError::Usage)?;
    plan.commit_and_save(ops)?;
    if json_out {
        return Ok(serde_json::to_string_pretty(&json!({
            "instanceId": id,
            "shortId": refs::short_id(id),
            "source": spec,
            "resolved": spec.resolved_summary(),
            "geometryKey": spec.geometry_key(),
        }))
        .expect("update serializes"));
    }
    let [w, d, h] = spec.dimensions_mm();
    Ok(format!(
        "Updated parametric {} #{} ({:.0} × {:.0} × {:.0} mm).",
        spec.archetype_id(),
        refs::short_id(id),
        w,
        d,
        h
    ))
}

/// Replaces an existing furniture instance's source (parametric ↔ imported GLB/USD/OBJ).
#[allow(clippy::too_many_arguments)]
pub fn replace(
    path: &Path,
    reference: &str,
    model_path: Option<&Path>,
    digest: Option<&str>,
    archetype: Option<&str>,
    patch: &ParametricPatch,
    sizing: ReplaceSizingMode,
    rotation_delta_deg: f64,
    name: Option<String>,
    json_out: bool,
) -> Result<String> {
    let mut plan = Plan::open(path)?;
    let inst = resolve_instance(plan.document(), reference)?.clone();
    let id = inst.id;

    let target = match (model_path, digest, archetype) {
        (Some(mpath), None, None) => {
            let file = std::fs::File::open(mpath).map_err(|e| {
                CliError::Usage(format!("cannot open model {}: {e}", mpath.display()))
            })?;
            let mut bytes = Vec::new();
            file.take(MAX_MODEL_IMPORT_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| {
                    CliError::Usage(format!("cannot read model {}: {e}", mpath.display()))
                })?;
            if bytes.is_empty() || bytes.len() as u64 > MAX_MODEL_IMPORT_BYTES {
                return Err(CliError::Usage(format!(
                    "model {} is empty or exceeds {MAX_MODEL_IMPORT_BYTES} bytes",
                    mpath.display()
                )));
            }
            let dims = domowik_models::dimensions(&bytes).map_err(|e| {
                CliError::Usage(format!("invalid 3D model {}: {e}", mpath.display()))
            })?;
            let dig = domowik_container::digest_of(&bytes);
            let file_name = mpath.file_name().map(|n| n.to_string_lossy().into_owned());
            let stem_name = mpath.file_stem().map(|n| n.to_string_lossy().into_owned());
            if !plan.descriptors().contains_key(&dig) {
                let glb_asset = domowik_models::inspect_glb(&bytes).ok();
                let desc = domowik_assets::AssetDescriptor::for_model_import(
                    dig.clone(),
                    &bytes,
                    file_name.as_deref(),
                    stem_name.clone().or(file_name.clone()),
                    Some("user import".to_owned()),
                    Some(crate::rfc3339_now()),
                    glb_asset.as_ref(),
                )
                .ok_or_else(|| {
                    CliError::Usage(format!("unsupported 3D model format: {}", mpath.display()))
                })?;
                let val = serde_json::to_value(&desc).expect("descriptor serializes");
                plan.insert_descriptor(&dig, val)?;
            }
            plan.assets.entry(dig.clone()).or_insert(bytes);
            if !plan.manifest.asset_root.iter().any(|r| r.digest == dig) {
                plan.manifest
                    .asset_root
                    .push(domowik_container::AssetRoot::new(dig.clone()));
                plan.manifest
                    .asset_root
                    .sort_by(|a, b| a.digest.cmp(&b.digest));
            }
            ReplaceSourceTarget::Model {
                digest: AssetDigest::new(dig).map_err(CliError::Usage)?,
                model_dimensions_mm: dims.dimensions_mm,
                sizing,
                rotation_delta_deg,
                display_name: name.or(stem_name),
            }
        }
        (None, Some(dig), None) => {
            let bytes = plan.assets.get(dig).ok_or_else(|| {
                CliError::Usage(format!(
                    "digest {dig:?} is not embedded in {}",
                    path.display()
                ))
            })?;
            let dims = domowik_models::dimensions(bytes)
                .map_err(|e| CliError::Usage(format!("embedded blob is not a 3D model: {e}")))?;
            ReplaceSourceTarget::Model {
                digest: AssetDigest::new(dig).map_err(CliError::Usage)?,
                model_dimensions_mm: dims.dimensions_mm,
                sizing,
                rotation_delta_deg,
                display_name: name,
            }
        }
        (None, None, Some(arch)) => {
            let mut spec = ParametricAsset::from_archetype(arch, patch.preset.as_deref())
                .ok_or_else(|| {
                    CliError::Usage(format!(
                        "unknown parametric archetype {arch:?} or preset {:?}",
                        patch.preset
                    ))
                })?;
            apply_patch(&mut spec, patch)?;
            ReplaceSourceTarget::Parametric {
                spec,
                rotation_delta_deg,
                display_name: name,
            }
        }
        _ => {
            return Err(CliError::Usage(
                "pass exactly one of --model <file>, --digest <sha256:...>, or --type <archetype>"
                    .into(),
            ));
        }
    };

    let current_measured = inst
        .model_digest()
        .and_then(|d| plan.assets.get(d))
        .and_then(|bytes| domowik_models::dimensions(bytes).ok())
        .map(|d| d.dimensions_mm);
    let ops = replace_asset_source(plan.document(), id, current_measured, target)
        .map_err(CliError::Usage)?;
    plan.commit_and_save(ops)?;
    let updated = plan.document().asset_instance(id).expect("updated");
    if json_out {
        return Ok(serde_json::to_string_pretty(&json!({
            "instanceId": id,
            "shortId": refs::short_id(id),
            "name": updated.display_name,
            "isParametric": updated.is_parametric(),
            "digest": updated.model_digest(),
            "parametric": updated.parametric(),
        }))
        .expect("replace serializes"));
    }
    Ok(format!(
        "Replaced source for asset #{} ({}).",
        refs::short_id(id),
        updated.display_name.as_deref().unwrap_or("Model")
    ))
}

fn resolve_instance<'a>(
    doc: &'a domowik_format::Document,
    reference: &str,
) -> Result<&'a domowik_format::AssetInstance> {
    let matches: Vec<_> = doc
        .asset_instances
        .iter()
        .filter(|a| {
            a.id.to_string() == reference
                || refs::short_id(a.id) == reference
                || a.display_name.as_deref() == Some(reference)
        })
        .collect();
    match matches.as_slice() {
        [a] => Ok(a),
        [] => Err(CliError::Usage(format!(
            "asset {reference:?} not found; run `domowik info`"
        ))),
        _ => Err(CliError::Usage(format!(
            "asset {reference:?} is ambiguous; use its short ID or UUID"
        ))),
    }
}
