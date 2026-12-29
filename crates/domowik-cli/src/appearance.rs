//! Non-destructive solid colours, through shared edit builders and normal saves.
use crate::{CliError, Plan, Result};
use domowik_format::{
    appearance::{self, DoorStyle, RgbColor},
    AssetInstance, Document, Side,
};
use serde_json::json;
use std::path::Path;

fn instance<'a>(doc: &'a Document, reference: &str) -> Result<&'a AssetInstance> {
    let matches: Vec<_> = doc
        .asset_instances
        .iter()
        .filter(|a| {
            a.id.to_string() == reference
                || crate::refs::short_id(a.id) == reference
                || a.display_name.as_deref() == Some(reference)
        })
        .collect();
    match matches.as_slice() {
        [a] => Ok(a),
        _ => Err(CliError::Usage(format!(
            "asset {reference:?} is missing or ambiguous; use its UUID"
        ))),
    }
}

/// JSON inventory of walls and placed assets, including stable material keys and
/// original colours when model bytes are available. Read-only; decode failures
/// are explicit per-asset diagnostics, not an empty material list.
pub fn list(path: &Path) -> Result<String> {
    let plan = Plan::open(path)?;
    let mut assets = vec![];
    for a in &plan.document().asset_instances {
        let materials = match &a.source {
            domowik_format::AssetSource::Parametric { spec } => {
                domowik_models::parametric::materials(spec)
            }
            domowik_format::AssetSource::Model { digest } => plan
                .assets
                .get(digest.as_str())
                .ok_or_else(|| "model bytes unavailable".to_owned())
                .and_then(|bytes| domowik_models::appearance::materials(bytes)),
            domowik_format::AssetSource::Placeholder => Err("placeholder has no materials".into()),
        };
        assets.push(json!({"id":a.id,"shortId":crate::refs::short_id(a.id),"name":a.display_name,"levelId":a.level_id,"materialColors":appearance::material_colors(a).map_err(CliError::Usage)?,"materials":materials.as_ref().ok(),"diagnostic":materials.as_ref().err()}));
    }
    let doors: Vec<_> = plan.document().openings.iter()
        .filter(|o| o.kind == domowik_format::OpeningKind::Door)
        .map(|o| json!({"id":o.id,"shortId":crate::refs::short_id(o.id),"hostWallId":o.host_wall_id,"color":appearance::door_color(o).ok().flatten(),"doorStyle":appearance::door_style(o).ok()})).collect();
    Ok(serde_json::to_string_pretty(&json!({"walls":plan.document().walls.iter().map(|w| json!({"id":w.id,"shortId":crate::refs::short_id(w.id),"levelId":w.level_id,"color":appearance::wall_color(w).ok().flatten(),"colorLeft":appearance::wall_faces(w)[0],"colorRight":appearance::wall_faces(w)[1]})).collect::<Vec<_>>(),"doors":doors,"assets":assets})).expect("finite colours"))
}

/// Patches door color and/or style, retaining unspecified values. `reset` clears
/// both fields. All validation precedes the ordinary atomic save; no-ops do not save.
pub fn door(
    path: &Path,
    reference: &str,
    color: Option<&str>,
    style: Option<DoorStyle>,
    reset: bool,
) -> Result<String> {
    let mut plan = Plan::open(path)?;
    let opening = crate::refs::resolve_opening(plan.document(), reference, path)?;
    let color = if reset || color == Some("original") {
        None
    } else {
        color
            .map(RgbColor::parse)
            .transpose()
            .map_err(CliError::Usage)?
            .or(appearance::door_color(opening).map_err(CliError::Usage)?)
    };
    let style = if reset {
        DoorStyle::Solid
    } else {
        style.unwrap_or(appearance::door_style(opening).map_err(CliError::Usage)?)
    };
    let ops = domowik_edit::appearance::door(plan.document(), opening.id, color, style)
        .map_err(CliError::Usage)?;
    if ops.is_empty() {
        return Ok("Door appearance is unchanged.".into());
    }
    plan.commit_and_save(ops)?;
    Ok("Updated door appearance.".into())
}

/// Sets or resets both faces, or one face when `side` is given. No-ops do not save.
pub fn wall(
    path: &Path,
    reference: &str,
    side: Option<Side>,
    color: Option<&str>,
) -> Result<String> {
    let mut plan = Plan::open(path)?;
    let id = crate::refs::resolve_wall(plan.document(), reference, path)?.id;
    let color = color
        .map(RgbColor::parse)
        .transpose()
        .map_err(CliError::Usage)?;
    let ops = domowik_edit::appearance::walls(plan.document(), &[id], side, color)
        .map_err(CliError::Usage)?;
    if ops.is_empty() {
        return Ok("Wall color is unchanged.".into());
    }
    plan.commit_and_save(ops)?;
    Ok(format!(
        "Updated wall #{} color.",
        crate::refs::short_id(id)
    ))
}

/// Paints every wall face bounding a room (name, UUID or short ID) as one save.
pub fn room(path: &Path, reference: &str, color: Option<&str>) -> Result<String> {
    let mut plan = Plan::open(path)?;
    let records: Vec<_> = plan
        .document()
        .room_records
        .iter()
        .filter(|r| {
            r.name.as_deref() == Some(reference)
                || r.id.to_string() == reference
                || crate::refs::short_id(r.id) == reference
        })
        .collect();
    let [record] = records.as_slice() else {
        return Err(CliError::Usage(format!(
            "room {reference:?} is missing or ambiguous; use its UUID"
        )));
    };
    let id = record.id;
    let color = color
        .map(RgbColor::parse)
        .transpose()
        .map_err(CliError::Usage)?;
    let ops =
        domowik_edit::appearance::room(plan.document(), id, color).map_err(CliError::Usage)?;
    if ops.is_empty() {
        return Ok("Room wall colors are unchanged.".into());
    }
    let walls = ops.len();
    plan.commit_and_save(ops)?;
    Ok(format!("Updated {walls} wall(s) around the room."))
}

/// `KEY=#RRGGBB` entries patch the palette; `KEY=original` resets one material.
/// `reset` clears all overrides. Unknown new keys are refused before any save.
pub fn asset(path: &Path, reference: &str, entries: &[String], reset: bool) -> Result<String> {
    let mut plan = Plan::open(path)?;
    let a = instance(plan.document(), reference)?;
    let mut colors = appearance::material_colors(a).map_err(CliError::Usage)?;
    if reset {
        colors.clear();
    }
    if !entries.is_empty() {
        let materials = match &a.source {
            domowik_format::AssetSource::Parametric { spec } => {
                domowik_models::parametric::materials(spec).map_err(CliError::Failure)?
            }
            domowik_format::AssetSource::Model { digest } => {
                let bytes = plan
                    .assets
                    .get(digest.as_str())
                    .ok_or_else(|| CliError::Failure("model bytes unavailable".into()))?;
                domowik_models::appearance::materials(bytes).map_err(CliError::Failure)?
            }
            domowik_format::AssetSource::Placeholder => {
                return Err(CliError::Failure("placeholder has no materials".into()));
            }
        };
        let is_parametric = a.is_parametric();
        for entry in entries {
            let (key, value) = entry.rsplit_once('=').ok_or_else(|| {
                CliError::Usage("use --material 'KEY=#RRGGBB' or 'KEY=original'".into())
            })?;
            let valid_key =
                materials.iter().any(|m| m.key == key) || (is_parametric && key == "default");
            if !valid_key {
                return Err(CliError::Usage(format!(
                    "unknown material {key:?}; run color list"
                )));
            }
            if value == "original" {
                colors.remove(key);
            } else {
                colors.insert(
                    key.to_owned(),
                    RgbColor::parse(value).map_err(CliError::Usage)?,
                );
            }
        }
    }
    let id = a.id;
    let ops =
        domowik_edit::appearance::asset(plan.document(), id, &colors).map_err(CliError::Usage)?;
    if ops.is_empty() {
        return Ok("Model colors are unchanged.".into());
    }
    plan.commit_and_save(ops)?;
    Ok(format!(
        "Updated model #{} colors.",
        crate::refs::short_id(id)
    ))
}
