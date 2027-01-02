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
    BedStyle, BenchStyle, ChairStyle, ChaiseSide, CurtainPanels, DeskStyle, DetailLevel,
    DoorMechanism, FootprintShape, FrontStyle, Handing, HandleStyle, HeadboardStyle,
    KitchenFrontStyle, KitchenHandleStyle, ParametricAsset, ParametricKind, ReceptacleStyle,
    SideboardLayout, SofaArmStyle, StoolStyle, SwitchStyle, TableLegStyle, WallDecorStyle,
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
    pub bays: Option<AutoCount>,
    pub layout: Option<SideboardLayout>,
    pub rows: Option<AutoCount>,
    pub columns: Option<AutoCount>,
    pub drawers: Option<AutoCount>,
    pub open_shelf: Option<bool>,
    pub shelves: Option<AutoCount>,
    pub back_panel: Option<bool>,
    pub decor: Option<bool>,
    pub front_style: Option<FrontStyle>,
    pub handle_style: Option<HandleStyle>,
    pub base_style: Option<BaseStyle>,
    pub bottom_drawers: Option<u8>,
    pub detail: Option<DetailLevel>,
    // Phase 3 families (tables, desks, beds, sofas, seating, decor)
    pub shape: Option<FootprintShape>,
    pub leg_style: Option<TableLegStyle>,
    pub lower_shelf: Option<bool>,
    pub desk_style: Option<DeskStyle>,
    pub handing: Option<Handing>,
    pub pedestal_drawers: Option<bool>,
    pub bed_style: Option<BedStyle>,
    pub headboard: Option<HeadboardStyle>,
    pub storage_drawers: Option<bool>,
    pub seats: Option<AutoCount>,
    pub chaise: Option<ChaiseSide>,
    pub arm_style: Option<SofaArmStyle>,
    pub chair_style: Option<ChairStyle>,
    pub bench_style: Option<BenchStyle>,
    pub stool_style: Option<StoolStyle>,
    pub tufted: Option<bool>,
    pub border: Option<bool>,
    pub panels: Option<CurtainPanels>,
    pub wall_decor_style: Option<WallDecorStyle>,
    pub switch_style: Option<SwitchStyle>,
    pub receptacle_style: Option<ReceptacleStyle>,
    pub gangs: Option<AutoCount>,
}

impl ParametricPatch {
    /// True when any non-preset field is overridden.
    pub fn has_overrides(&self) -> bool {
        self.width_mm.is_some()
            || self.depth_mm.is_some()
            || self.height_mm.is_some()
            || self.doors.is_some()
            || self.door_mechanism.is_some()
            || self.bays.is_some()
            || self.layout.is_some()
            || self.rows.is_some()
            || self.columns.is_some()
            || self.drawers.is_some()
            || self.open_shelf.is_some()
            || self.shelves.is_some()
            || self.back_panel.is_some()
            || self.decor.is_some()
            || self.front_style.is_some()
            || self.handle_style.is_some()
            || self.base_style.is_some()
            || self.bottom_drawers.is_some()
            || self.detail.is_some()
            || self.shape.is_some()
            || self.leg_style.is_some()
            || self.lower_shelf.is_some()
            || self.desk_style.is_some()
            || self.handing.is_some()
            || self.pedestal_drawers.is_some()
            || self.bed_style.is_some()
            || self.headboard.is_some()
            || self.storage_drawers.is_some()
            || self.seats.is_some()
            || self.chaise.is_some()
            || self.arm_style.is_some()
            || self.chair_style.is_some()
            || self.bench_style.is_some()
            || self.stool_style.is_some()
            || self.tufted.is_some()
            || self.border.is_some()
            || self.panels.is_some()
            || self.wall_decor_style.is_some()
            || self.switch_style.is_some()
            || self.receptacle_style.is_some()
            || self.gangs.is_some()
    }

    /// True when neither `preset` nor any parameter override is set.
    pub fn is_empty(&self) -> bool {
        self.preset.is_none() && !self.has_overrides()
    }
}

fn reject_unused(archetype: &str, name: &str, present: bool) -> Result<()> {
    if present {
        return Err(CliError::Usage(format!(
            "parameter `{name}` is not applicable to parametric archetype `{archetype}`"
        )));
    }
    Ok(())
}

/// Applies optional overrides onto an existing [`ParametricAsset`].
pub fn apply_patch(spec: &mut ParametricAsset, patch: &ParametricPatch) -> Result<()> {
    // Preserve canonical preset IDs established by `ParametricAsset::from_archetype`,
    // and clear the preset hint whenever any dimension or style override diverges from it.
    if patch.has_overrides() {
        spec.preset = None;
    }
    let arch = spec.archetype_id();
    // Guard every optional parameter against archetypes that don't accept it.
    let allowed: &[&str] = match &spec.kind {
        ParametricKind::Wardrobe(_) => &[
            "doors",
            "door_mechanism",
            "front_style",
            "handle_style",
            "base_style",
            "bottom_drawers",
        ],
        ParametricKind::Sideboard(_) => &[
            "bays",
            "layout",
            "front_style",
            "handle_style",
            "base_style",
        ],
        ParametricKind::Dresser(_) => &[
            "rows",
            "columns",
            "front_style",
            "handle_style",
            "base_style",
        ],
        ParametricKind::Nightstand(_) => &[
            "drawers",
            "open_shelf",
            "front_style",
            "handle_style",
            "base_style",
        ],
        ParametricKind::Bookcase(_) => &["shelves", "bays", "back_panel", "base_style", "decor"],
        ParametricKind::CubeShelf(_) => &["columns", "rows", "back_panel", "base_style"],
        ParametricKind::Table(_) => &["shape", "leg_style", "lower_shelf"],
        ParametricKind::Desk(_) => &["desk_style", "handing", "pedestal_drawers"],
        ParametricKind::Bed(_) => &["bed_style", "headboard", "storage_drawers"],
        ParametricKind::Sofa(_) => &["seats", "chaise", "arm_style", "base_style"],
        ParametricKind::Chair(_) => &["chair_style"],
        ParametricKind::Bench(_) => &["bench_style"],
        ParametricKind::Stool(_) => &["stool_style"],
        ParametricKind::Ottoman(_) => &["shape", "tufted"],
        ParametricKind::Rug(_) => &["shape", "border"],
        ParametricKind::Curtain(_) => &["panels"],
        ParametricKind::WallDecor(_) => &["wall_decor_style", "shape"],
        ParametricKind::LightSwitch(_) => &["switch_style", "gangs"],
        ParametricKind::Receptacle(_) => &["receptacle_style", "gangs"],
        ParametricKind::KitchenCabinet(_) => &["doors", "drawers", "front_style", "handle_style"],
        ParametricKind::CornerCabinet(_) => &["handing", "front_style", "handle_style"],
        ParametricKind::Countertop(_) => &[],
        ParametricKind::KitchenSink(_) => &[],
    };
    let checks: [(&str, bool); 37] = [
        ("doors", patch.doors.is_some()),
        ("door_mechanism", patch.door_mechanism.is_some()),
        ("bays", patch.bays.is_some()),
        ("layout", patch.layout.is_some()),
        ("rows", patch.rows.is_some()),
        ("columns", patch.columns.is_some()),
        ("drawers", patch.drawers.is_some()),
        ("open_shelf", patch.open_shelf.is_some()),
        ("shelves", patch.shelves.is_some()),
        ("back_panel", patch.back_panel.is_some()),
        ("decor", patch.decor.is_some()),
        ("front_style", patch.front_style.is_some()),
        ("handle_style", patch.handle_style.is_some()),
        ("base_style", patch.base_style.is_some()),
        ("bottom_drawers", patch.bottom_drawers.is_some()),
        ("shape", patch.shape.is_some()),
        ("leg_style", patch.leg_style.is_some()),
        ("lower_shelf", patch.lower_shelf.is_some()),
        ("desk_style", patch.desk_style.is_some()),
        ("handing", patch.handing.is_some()),
        ("pedestal_drawers", patch.pedestal_drawers.is_some()),
        ("bed_style", patch.bed_style.is_some()),
        ("headboard", patch.headboard.is_some()),
        ("storage_drawers", patch.storage_drawers.is_some()),
        ("seats", patch.seats.is_some()),
        ("chaise", patch.chaise.is_some()),
        ("arm_style", patch.arm_style.is_some()),
        ("chair_style", patch.chair_style.is_some()),
        ("bench_style", patch.bench_style.is_some()),
        ("stool_style", patch.stool_style.is_some()),
        ("tufted", patch.tufted.is_some()),
        ("border", patch.border.is_some()),
        ("panels", patch.panels.is_some()),
        ("wall_decor_style", patch.wall_decor_style.is_some()),
        ("switch_style", patch.switch_style.is_some()),
        ("receptacle_style", patch.receptacle_style.is_some()),
        ("gangs", patch.gangs.is_some()),
    ];
    for (field, present) in checks {
        if present && !allowed.contains(&field) {
            reject_unused(arch, field, true)?;
        }
    }
    let [cur_w, cur_d, cur_h] = spec.dimensions_mm();
    spec.set_dimensions_mm(
        patch.width_mm.unwrap_or(cur_w),
        patch.depth_mm.unwrap_or(cur_d),
        patch.height_mm.unwrap_or(cur_h),
    );
    match &mut spec.kind {
        ParametricKind::Wardrobe(w) => {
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
        ParametricKind::Sideboard(s) => {
            if let Some(v) = patch.bays {
                s.bays = v;
            }
            if let Some(v) = patch.layout {
                s.layout = v;
            }
            if let Some(v) = patch.front_style {
                s.front_style = v;
            }
            if let Some(v) = patch.handle_style {
                s.handle_style = v;
            }
            if let Some(v) = patch.base_style {
                s.base_style = v;
            }
            if let Some(v) = patch.detail {
                s.detail = v;
            }
        }
        ParametricKind::Dresser(d) => {
            if let Some(v) = patch.rows {
                d.rows = v;
            }
            if let Some(v) = patch.columns {
                d.columns = v;
            }
            if let Some(v) = patch.front_style {
                d.front_style = v;
            }
            if let Some(v) = patch.handle_style {
                d.handle_style = v;
            }
            if let Some(v) = patch.base_style {
                d.base_style = v;
            }
            if let Some(v) = patch.detail {
                d.detail = v;
            }
        }
        ParametricKind::Nightstand(n) => {
            if let Some(v) = patch.drawers {
                n.drawers = v;
            }
            if let Some(v) = patch.open_shelf {
                n.open_shelf = v;
            }
            if let Some(v) = patch.front_style {
                n.front_style = v;
            }
            if let Some(v) = patch.handle_style {
                n.handle_style = v;
            }
            if let Some(v) = patch.base_style {
                n.base_style = v;
            }
            if let Some(v) = patch.detail {
                n.detail = v;
            }
        }
        ParametricKind::Bookcase(bk) => {
            if let Some(v) = patch.shelves {
                bk.shelves = v;
            }
            if let Some(v) = patch.bays {
                bk.bays = v;
            }
            if let Some(v) = patch.back_panel {
                bk.back_panel = v;
            }
            if let Some(v) = patch.base_style {
                bk.base_style = v;
            }
            if let Some(v) = patch.decor {
                bk.decor = v;
            }
            if let Some(v) = patch.detail {
                bk.detail = v;
            }
        }
        ParametricKind::CubeShelf(cs) => {
            if let Some(v) = patch.columns {
                cs.columns = v;
            }
            if let Some(v) = patch.rows {
                cs.rows = v;
            }
            if let Some(v) = patch.back_panel {
                cs.back_panel = v;
            }
            if let Some(v) = patch.base_style {
                cs.base_style = v;
            }
            if let Some(v) = patch.detail {
                cs.detail = v;
            }
        }
        ParametricKind::Table(t) => {
            if let Some(v) = patch.shape {
                t.shape = v;
            }
            if let Some(v) = patch.leg_style {
                t.leg_style = v;
            }
            if let Some(v) = patch.lower_shelf {
                t.lower_shelf = v;
            }
            if let Some(v) = patch.detail {
                t.detail = v;
            }
        }
        ParametricKind::Desk(d) => {
            if let Some(v) = patch.desk_style {
                d.style = v;
            }
            if let Some(v) = patch.handing {
                d.handing = v;
            }
            if let Some(v) = patch.pedestal_drawers {
                d.pedestal_drawers = v;
            }
            if let Some(v) = patch.detail {
                d.detail = v;
            }
        }
        ParametricKind::Bed(b) => {
            if let Some(v) = patch.bed_style {
                b.style = v;
            }
            if let Some(v) = patch.headboard {
                b.headboard = v;
            }
            if let Some(v) = patch.storage_drawers {
                b.storage_drawers = v;
            }
            if let Some(v) = patch.detail {
                b.detail = v;
            }
        }
        ParametricKind::Sofa(s) => {
            if let Some(v) = patch.seats {
                s.seats = v;
            }
            if let Some(v) = patch.chaise {
                s.chaise = v;
            }
            if let Some(v) = patch.arm_style {
                s.arm_style = v;
            }
            if let Some(v) = patch.base_style {
                s.base_style = v;
            }
            if let Some(v) = patch.detail {
                s.detail = v;
            }
        }
        ParametricKind::Chair(c) => {
            if let Some(v) = patch.chair_style {
                c.style = v;
            }
            if let Some(v) = patch.detail {
                c.detail = v;
            }
        }
        ParametricKind::Bench(b) => {
            if let Some(v) = patch.bench_style {
                b.style = v;
            }
            if let Some(v) = patch.detail {
                b.detail = v;
            }
        }
        ParametricKind::Stool(s) => {
            if let Some(v) = patch.stool_style {
                s.style = v;
            }
            if let Some(v) = patch.detail {
                s.detail = v;
            }
        }
        ParametricKind::Ottoman(o) => {
            if let Some(v) = patch.shape {
                o.shape = v;
            }
            if let Some(v) = patch.tufted {
                o.tufted = v;
            }
            if let Some(v) = patch.detail {
                o.detail = v;
            }
        }
        ParametricKind::Rug(r) => {
            if let Some(v) = patch.shape {
                r.shape = v;
            }
            if let Some(v) = patch.border {
                r.border = v;
            }
            if let Some(v) = patch.detail {
                r.detail = v;
            }
        }
        ParametricKind::Curtain(c) => {
            if let Some(v) = patch.panels {
                c.panels = v;
            }
            if let Some(v) = patch.detail {
                c.detail = v;
            }
        }
        ParametricKind::WallDecor(w) => {
            if let Some(v) = patch.wall_decor_style {
                w.style = v;
            }
            if let Some(v) = patch.shape {
                w.shape = v;
            }
            if let Some(v) = patch.detail {
                w.detail = v;
            }
        }
        ParametricKind::LightSwitch(s) => {
            if let Some(v) = patch.switch_style {
                s.style = v;
            }
            if let Some(v) = patch.gangs {
                s.gangs = v;
            }
            if let Some(v) = patch.detail {
                s.detail = v;
            }
        }
        ParametricKind::Receptacle(r) => {
            if let Some(v) = patch.receptacle_style {
                r.style = v;
            }
            if let Some(v) = patch.gangs {
                r.gangs = v;
            }
            if let Some(v) = patch.detail {
                r.detail = v;
            }
        }
        ParametricKind::KitchenCabinet(k) => {
            if let Some(v) = patch.doors {
                k.door_count = v;
            }
            if let Some(v) = patch.drawers {
                k.drawer_count = v;
            }
            if let Some(v) = patch.front_style {
                k.front_style = match v {
                    FrontStyle::Shaker => KitchenFrontStyle::Shaker,
                    FrontStyle::Flat => KitchenFrontStyle::Flat,
                    FrontStyle::Louvered => {
                        return Err(CliError::Usage(
                            "kitchen-cabinet front_style only supports `shaker` or `flat`".into(),
                        ))
                    }
                };
            }
            if let Some(v) = patch.handle_style {
                k.handle_style =
                    match v {
                        HandleStyle::Bar => KitchenHandleStyle::Bar,
                        HandleStyle::Knob => KitchenHandleStyle::Knob,
                        HandleStyle::None => KitchenHandleStyle::None,
                        HandleStyle::Recessed => return Err(CliError::Usage(
                            "kitchen-cabinet handle_style only supports `bar`, `knob`, or `none`"
                                .into(),
                        )),
                    };
            }
            if let Some(v) = patch.detail {
                k.detail = v;
            }
        }
        ParametricKind::CornerCabinet(c) => {
            if let Some(v) = patch.handing {
                c.handing = v;
            }
            if let Some(v) = patch.front_style {
                c.front_style = match v {
                    FrontStyle::Shaker => KitchenFrontStyle::Shaker,
                    FrontStyle::Flat => KitchenFrontStyle::Flat,
                    FrontStyle::Louvered => {
                        return Err(CliError::Usage(
                            "corner-cabinet front_style only supports `shaker` or `flat`".into(),
                        ))
                    }
                };
            }
            if let Some(v) = patch.handle_style {
                c.handle_style =
                    match v {
                        HandleStyle::Bar => KitchenHandleStyle::Bar,
                        HandleStyle::Knob => KitchenHandleStyle::Knob,
                        HandleStyle::None => KitchenHandleStyle::None,
                        HandleStyle::Recessed => return Err(CliError::Usage(
                            "corner-cabinet handle_style only supports `bar`, `knob`, or `none`"
                                .into(),
                        )),
                    };
            }
            if let Some(v) = patch.detail {
                c.detail = v;
            }
        }
        ParametricKind::Countertop(ct) => {
            if let Some(v) = patch.detail {
                ct.detail = v;
            }
        }
        ParametricKind::KitchenSink(ks) => {
            if let Some(v) = patch.detail {
                ks.detail = v;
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
    if !ops.is_empty() {
        plan.commit_and_save(ops)?;
    }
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
            if !patch.is_empty() {
                return Err(CliError::Usage(
                    "parametric options (--preset, --width, --rows, etc.) cannot be combined with --model"
                        .into(),
                ));
            }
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
            if !patch.is_empty() {
                return Err(CliError::Usage(
                    "parametric options (--preset, --width, --rows, etc.) cannot be combined with --digest"
                        .into(),
                ));
            }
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
