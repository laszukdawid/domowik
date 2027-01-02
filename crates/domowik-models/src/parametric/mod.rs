//! Pure-Rust parametric furniture geometry synthesis, exact unquantized
//! [`ModelMesh`] emission, previews, thumbnails, and 2D plan symbols.
//!
//! No I/O, no network, no global mutable state. Identical specifications always
//! emit byte-identical normalized vertices and deterministic cache keys.

mod decor;
mod kitchen;
mod primitives;
mod seating;
mod storage;
mod tables_beds;

use crate::appearance::{self, ModelMaterial};
use crate::{ModelMesh, Preview, Triangle};
use domowik_format::appearance::MaterialColors;
use domowik_format::{
    BenchStyle, ChaiseSide, CornerCabinetStyle, CurtainPanels, CutoutKind, DeskStyle,
    DoorMechanism, FootprintShape, Handing, KitchenCabinetVariant, ParametricAsset, ParametricKind,
    SinkBowlConfig, WallDecorStyle,
};
use serde::Serialize;
use std::collections::BTreeMap;

/// Normalized 2D architectural plan symbol for interactive 2D drawing and
/// SVG/PNG export. Coordinates lie in local `[-0.5, 0.5] × [-0.5, 0.5]` where
/// `+Y` is the front face (matching Domowik plan convention: local `-Z` → plan `+Y`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSymbol {
    /// Interior architectural schematic line segments `[[x1, y1], [x2, y2]]`.
    pub lines: Vec<[[f64; 2]; 2]>,
    /// True when the `+Y` edge represents an accessible front face (doors/drawers).
    pub front_edge: bool,
    /// Optional non-rectangular CCW perimeter polygon in normalized `[-0.5, 0.5]^2`
    /// coordinates (for L-sectionals, L-return desks, and round horizontal items).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<Vec<[f64; 2]>>,
}

/// Deterministic canonical geometry cache key for `spec`.
pub fn geometry_key(spec: &ParametricAsset) -> String {
    spec.geometry_key()
}

/// Two-level cache key combining canonical geometry key and sorted palette overrides.
pub fn appearance_key(spec: &ParametricAsset, colors: &MaterialColors) -> String {
    let base = geometry_key(spec);
    if colors.is_empty() {
        return base;
    }
    let mut out = format!("{base}|c:");
    for (i, (k, v)) in colors.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(&v.hex());
    }
    out
}

/// Builds raw physical-space triangles in metres (`+Y` up, `-Z` front).
pub(crate) fn build_triangles(spec: &ParametricAsset) -> Result<Vec<Triangle>, String> {
    spec.validate()?;
    let mut builder = primitives::MeshBuilder::new();
    match &spec.kind {
        ParametricKind::Wardrobe(w) => storage::build_wardrobe(w, &mut builder)?,
        ParametricKind::Sideboard(s) => storage::build_sideboard(s, &mut builder)?,
        ParametricKind::Dresser(d) => storage::build_dresser(d, &mut builder)?,
        ParametricKind::Nightstand(n) => storage::build_nightstand(n, &mut builder)?,
        ParametricKind::Bookcase(bk) => storage::build_bookcase(bk, &mut builder)?,
        ParametricKind::CubeShelf(cs) => storage::build_cube_shelf(cs, &mut builder)?,
        ParametricKind::Table(t) => tables_beds::build_table(t, &mut builder)?,
        ParametricKind::Desk(d) => tables_beds::build_desk(d, &mut builder)?,
        ParametricKind::Bed(bd) => tables_beds::build_bed(bd, &mut builder)?,
        ParametricKind::Sofa(s) => seating::build_sofa(s, &mut builder)?,
        ParametricKind::Chair(c) => seating::build_chair(c, &mut builder)?,
        ParametricKind::Bench(bn) => seating::build_bench(bn, &mut builder)?,
        ParametricKind::Stool(st) => seating::build_stool(st, &mut builder)?,
        ParametricKind::Ottoman(o) => seating::build_ottoman(o, &mut builder)?,
        ParametricKind::Rug(r) => decor::build_rug(r, &mut builder)?,
        ParametricKind::Curtain(ct) => decor::build_curtain(ct, &mut builder)?,
        ParametricKind::WallDecor(wd) => decor::build_wall_decor(wd, &mut builder)?,
        ParametricKind::LightSwitch(ls) => decor::build_light_switch(ls, &mut builder)?,
        ParametricKind::Receptacle(rc) => decor::build_receptacle(rc, &mut builder)?,
        ParametricKind::KitchenCabinet(kc) => kitchen::build_kitchen_cabinet(kc, &mut builder)?,
        ParametricKind::CornerCabinet(cc) => kitchen::build_corner_cabinet(cc, &mut builder)?,
        ParametricKind::Countertop(ct) => kitchen::build_countertop(ct, &mut builder)?,
        ParametricKind::KitchenSink(ks) => kitchen::build_kitchen_sink(ks, &mut builder)?,
    }
    let triangles = builder.finish();
    if triangles.is_empty() {
        return Err("Parametric generator emitted no triangles".into());
    }
    Ok(triangles)
}

/// Exact unquantized GPU-ready [`ModelMesh`] for a parametric specification.
///
/// Emits directly from procedural physical-space triangles so thin door
/// reveals, bevels, legs, and handles stay crisp while obeying the exact
/// normalized `ModelMesh` contract (centered X/Z, grounded at Y=0, width/depth
/// normalized to 1.0, height scaled to `extent_y / extent_x`).
pub fn mesh(spec: &ParametricAsset) -> Result<ModelMesh, String> {
    let triangles = build_triangles(spec)?;
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for t in &triangles {
        for p in t.points {
            for k in 0..3 {
                if !p[k].is_finite() || p[k].abs() > 1e12 {
                    return Err("Parametric geometry produced non-finite coordinate".into());
                }
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
    }
    let extent = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    if extent[0] <= 1e-6 || extent[2] <= 1e-6 {
        return Err("Parametric geometry has degenerate horizontal extent".into());
    }

    let materials = appearance::collect(&triangles);
    let material_indices: BTreeMap<&str, usize> = materials
        .iter()
        .enumerate()
        .map(|(i, m)| (m.key.as_str(), i))
        .collect();

    let height_ratio = (extent[1] / extent[0]).max(1e-6);
    let mut vertices = Vec::with_capacity(triangles.len() * 30);
    let mut triangle_materials = Vec::with_capacity(triangles.len());

    for t in &triangles {
        let p = t.points.map(|pt| {
            [
                (pt[0] - min[0]) / extent[0] - 0.5,
                if extent[1] > 1e-9 {
                    (pt[1] - min[1]) / extent[1] * height_ratio
                } else {
                    0.0
                },
                (pt[2] - min[2]) / extent[2] - 0.5,
            ]
        });
        let a = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let b = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let n = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let len = n[0].hypot(n[1]).hypot(n[2]);
        if len <= 1e-12 {
            continue;
        }
        let unit_n = [n[0] / len, n[1] / len, n[2] / len];
        triangle_materials.push(material_indices[t.material.key.as_str()]);
        for pt in p {
            vertices.extend(pt.map(|v| v as f32));
            vertices.extend(unit_n.map(|v| v as f32));
            vertices.extend(t.color.map(|c| c.clamp(0.0, 1.0) as f32));
        }
    }

    if vertices.is_empty() || vertices.iter().any(|v| !v.is_finite()) {
        return Err("Parametric geometry produced invalid GPU vertices".into());
    }
    let tri_count = vertices.len() / 30;
    Ok(ModelMesh {
        vertices,
        texture: None,
        material_bytes: None,
        height_ratio,
        source_triangles: triangles.len(),
        triangles: tri_count,
        lod_method: crate::MeshLodMethod::Exact,
        materials,
        triangle_materials,
    })
}

/// Lists sorted semantic material slots for a parametric asset.
pub fn materials(spec: &ParametricAsset) -> Result<Vec<ModelMaterial>, String> {
    Ok(appearance::collect(&build_triangles(spec)?))
}

/// Resolves effective color override for a semantic material slot, supporting
/// explicit per-slot overrides as well as `"default"` primary-body fallback
/// (used by Room Survey tinting).
pub fn resolve_slot_color(
    slot_key: &str,
    colors: &MaterialColors,
) -> Option<domowik_format::appearance::RgbColor> {
    if let Some(exact) = colors.get(slot_key) {
        return Some(*exact);
    }
    // Primary body/front slots inherit `"default"` tint when not explicitly overridden,
    // leaving metal handles/accents intact.
    if matches!(
        slot_key,
        "frame"
            | "doors"
            | "drawers"
            | "top"
            | "shelves"
            | "upholstery"
            | "cushions"
            | "rug"
            | "fabric"
            | "bedding"
            | "headboard"
            | "canvas"
            | "plate"
            | "switch"
            | "outlet"
            | "worktop"
            | "basin"
    ) {
        return colors.get("default").copied();
    }
    None
}

fn apply_colors(triangles: &mut [Triangle], colors: &MaterialColors) -> Result<(), String> {
    domowik_format::appearance::validate_material_colors(colors)?;
    if colors.is_empty() {
        return Ok(());
    }
    let has_default_slot = triangles.iter().any(|t| t.material.key == "default");
    for t in triangles {
        let resolved = colors.get(&t.material.key).copied().or_else(|| {
            if !has_default_slot {
                resolve_slot_color(&t.material.key, colors)
            } else {
                None
            }
        });
        if let Some(color) = resolved {
            t.color[..3].copy_from_slice(&color.rgb().map(f64::from));
            t.texture = None;
        }
    }
    Ok(())
}

/// Top-down 2D raster preview PNG for a parametric asset with optional color overrides.
pub fn preview(spec: &ParametricAsset, colors: &MaterialColors) -> Result<Preview, String> {
    let mut triangles = build_triangles(spec)?;
    apply_colors(&mut triangles, colors)?;
    crate::render(&triangles, false)
}

/// Angled 3D thumbnail PNG for Furnish drawer / preset cards.
///
/// Rotates parametric geometry 180 degrees around Y before projection because
/// parametric furniture faces local `-Z` while the isometric thumbnail camera
/// views from `(+1, +1, +1)` toward the origin; this displays the front doors,
/// drawers, shelves, rockers, and sockets instead of the back panel.
pub fn thumbnail(spec: &ParametricAsset, colors: &MaterialColors) -> Result<Preview, String> {
    let mut triangles = build_triangles(spec)?;
    apply_colors(&mut triangles, colors)?;
    for tri in &mut triangles {
        for pt in &mut tri.points {
            pt[0] = -pt[0];
            pt[2] = -pt[2];
        }
    }
    crate::render(&triangles, true)
}

/// Architectural 2D plan symbol lines in normalized local `[-0.5, 0.5]` coordinates
/// (`+Y` = front edge). Shared by interactive 2D painting and SVG/PNG exports.
pub fn plan_symbol(spec: &ParametricAsset) -> PlanSymbol {
    let mut lines = Vec::new();
    match &spec.kind {
        ParametricKind::Wardrobe(w) => {
            let doors = usize::from(w.resolved_doors());
            // Interior wardrobe hanging-rod dashed/center line
            lines.push([[-0.44, 0.0], [0.44, 0.0]]);
            // Front door separation ticks along +Y front edge
            for i in 1..doors {
                let x = -0.5 + (i as f64) / (doors as f64);
                lines.push([[x, 0.34], [x, 0.5]]);
            }
            if w.door_mechanism == DoorMechanism::Sliding {
                // Staggered double sliding-track bar near +Y front edge
                lines.push([[-0.46, 0.41], [0.04, 0.41]]);
                lines.push([[-0.04, 0.46], [0.46, 0.46]]);
            } else {
                // Subtle diagonal hanger/front orientation chevron at center front
                lines.push([[-0.08, 0.36], [0.0, 0.46]]);
                lines.push([[0.0, 0.46], [0.08, 0.36]]);
            }
        }
        ParametricKind::Sideboard(s) => {
            let bays = usize::from(s.resolved_bays());
            lines.push([[-0.46, 0.34], [0.46, 0.34]]);
            for i in 1..bays {
                let x = -0.5 + (i as f64) / (bays as f64);
                lines.push([[x, 0.34], [x, 0.5]]);
            }
        }
        ParametricKind::Dresser(d) => {
            let cols = usize::from(d.resolved_columns());
            // Drawer-pull band near +Y front
            lines.push([[-0.44, 0.36], [0.44, 0.36]]);
            for i in 1..cols {
                let x = -0.5 + (i as f64) / (cols as f64);
                lines.push([[x, -0.44], [x, 0.5]]);
            }
            // Centered front handle tick per column
            for i in 0..cols {
                let cx = -0.5 + ((i as f64) + 0.5) / (cols as f64);
                let hw = (0.14 / (cols as f64)).min(0.12);
                lines.push([[cx - hw, 0.44], [cx + hw, 0.44]]);
            }
        }
        ParametricKind::Nightstand(_) => {
            lines.push([[-0.38, 0.34], [0.38, 0.34]]);
            lines.push([[-0.12, 0.44], [0.12, 0.44]]);
        }
        ParametricKind::Bookcase(bk) => {
            let bays = usize::from(bk.resolved_bays());
            // Architectural shelf inset outline
            lines.push([[-0.44, -0.36], [0.44, -0.36]]);
            for i in 1..bays {
                let x = -0.5 + (i as f64) / (bays as f64);
                lines.push([[x, -0.48], [x, 0.48]]);
            }
        }
        ParametricKind::CubeShelf(cs) => {
            let cols = usize::from(cs.resolved_columns());
            lines.push([[-0.44, 0.34], [0.44, 0.34]]);
            for i in 1..cols {
                let x = -0.5 + (i as f64) / (cols as f64);
                lines.push([[x, -0.48], [x, 0.48]]);
            }
        }
        ParametricKind::Table(t) => {
            if t.shape == FootprintShape::Round {
                // Subtle center crosshair inside circular tabletop
                lines.push([[-0.18, 0.0], [0.18, 0.0]]);
                lines.push([[0.0, -0.18], [0.0, 0.18]]);
            } else {
                // Subtle inset tabletop bevel frame
                lines.push([[-0.42, -0.42], [0.42, -0.42]]);
                lines.push([[-0.42, 0.42], [0.42, 0.42]]);
            }
        }
        ParametricKind::Desk(d) => {
            if d.style == DeskStyle::LReturn {
                let my = -0.5 + (d.resolved_main_depth_mm() / d.depth_mm).clamp(0.1, 0.9);
                let wf = (d.resolved_return_width_mm() / d.width_mm).clamp(0.1, 0.9);
                let seam_x = match d.handing {
                    Handing::Left => -0.5 + wf,
                    Handing::Right => 0.5 - wf,
                };
                lines.push([[seam_x, -0.46], [seam_x, my]]);
            } else {
                // Front user-edge indicator & keyboard band
                lines.push([[-0.38, 0.34], [0.38, 0.34]]);
                if d.pedestal_drawers {
                    lines.push([[0.22, -0.44], [0.22, 0.44]]);
                }
            }
        }
        ParametricKind::Bed(bd) => {
            // Headboard line at back (-Y), pillows, and folded blanket line
            lines.push([[-0.46, -0.42], [0.46, -0.42]]);
            lines.push([[-0.46, -0.06], [0.46, -0.06]]);
            let pillows = usize::from(bd.resolved_pillows());
            if pillows == 2 {
                lines.push([[-0.42, -0.36], [-0.04, -0.36]]);
                lines.push([[-0.42, -0.18], [-0.04, -0.18]]);
                lines.push([[0.04, -0.36], [0.42, -0.36]]);
                lines.push([[0.04, -0.18], [0.42, -0.18]]);
            } else {
                lines.push([[-0.34, -0.36], [0.34, -0.36]]);
                lines.push([[-0.34, -0.18], [0.34, -0.18]]);
            }
        }
        ParametricKind::Sofa(s) => {
            let main_my = if s.chaise != ChaiseSide::None {
                -0.5 + (s.resolved_main_depth_mm() / s.depth_mm).clamp(0.1, 0.9)
            } else {
                0.5
            };
            // Back cushion line along -Y
            let back_y = -0.5 + (main_my + 0.5) * 0.28;
            lines.push([[-0.46, back_y], [0.46, back_y]]);
            // Seat cushion dividers
            let seats = usize::from(s.resolved_seats());
            for i in 1..seats {
                let x = -0.42 + 0.84 * (i as f64) / (seats as f64);
                lines.push([[x, back_y], [x, main_my - 0.02]]);
            }
            if s.chaise != ChaiseSide::None {
                let wf = (s.resolved_chaise_width_mm() / s.width_mm).clamp(0.1, 0.9);
                let cx = if s.chaise == ChaiseSide::Left {
                    -0.5 + wf
                } else {
                    0.5 - wf
                };
                lines.push([[cx, back_y], [cx, main_my]]);
            }
        }
        ParametricKind::Chair(_) => {
            // Backrest bar along -Y and front edge cue
            lines.push([[-0.42, -0.34], [0.42, -0.34]]);
            lines.push([[-0.36, 0.36], [0.36, 0.36]]);
        }
        ParametricKind::Bench(bn) => {
            if bn.style == BenchStyle::Backrest {
                lines.push([[-0.46, -0.34], [0.46, -0.34]]);
            }
            lines.push([[-0.42, 0.0], [0.42, 0.0]]);
        }
        ParametricKind::Stool(_) => {
            lines.push([[-0.20, 0.0], [0.20, 0.0]]);
            lines.push([[0.0, -0.20], [0.0, 0.20]]);
        }
        ParametricKind::Ottoman(o) => {
            if o.tufted {
                lines.push([[-0.32, 0.0], [0.32, 0.0]]);
                lines.push([[0.0, -0.32], [0.0, 0.32]]);
            } else {
                lines.push([[-0.24, 0.0], [0.24, 0.0]]);
            }
        }
        ParametricKind::Rug(r) => {
            if r.shape == FootprintShape::Rectangular {
                lines.push([[-0.40, -0.40], [0.40, -0.40]]);
                lines.push([[0.40, -0.40], [0.40, 0.40]]);
                lines.push([[0.40, 0.40], [-0.40, 0.40]]);
                lines.push([[-0.40, 0.40], [-0.40, -0.40]]);
            } else {
                lines.push([[-0.28, 0.0], [0.28, 0.0]]);
                lines.push([[0.0, -0.28], [0.0, 0.28]]);
            }
        }
        ParametricKind::Curtain(ct) => {
            // Rod line + gathered drapery pleats
            lines.push([[-0.48, 0.0], [0.48, 0.0]]);
            match ct.panels {
                CurtainPanels::Double => {
                    lines.push([[-0.44, -0.34], [-0.24, 0.34]]);
                    lines.push([[0.24, 0.34], [0.44, -0.34]]);
                }
                CurtainPanels::Single => {
                    lines.push([[-0.44, -0.34], [-0.10, 0.34]]);
                }
            }
        }
        ParametricKind::WallDecor(wd) => {
            lines.push([[-0.46, 0.0], [0.46, 0.0]]);
            if wd.style == WallDecorStyle::Mirror {
                lines.push([[-0.18, -0.32], [0.18, 0.32]]);
            }
        }
        ParametricKind::LightSwitch(ls) => {
            let gangs = usize::from(ls.resolved_gangs());
            lines.push([[-0.46, 0.0], [0.46, 0.0]]);
            for i in 0..gangs {
                let gx = -0.40 + 0.80 * ((i as f64) + 0.5) / (gangs as f64);
                lines.push([[gx, 0.0], [gx + 0.08, 0.42]]);
            }
        }
        ParametricKind::Receptacle(rc) => {
            let gangs = usize::from(rc.resolved_gangs());
            lines.push([[-0.46, 0.0], [0.46, 0.0]]);
            for i in 0..gangs {
                let gx = -0.40 + 0.80 * ((i as f64) + 0.5) / (gangs as f64);
                lines.push([[gx - 0.05, -0.35], [gx - 0.05, 0.35]]);
                lines.push([[gx + 0.05, -0.35], [gx + 0.05, 0.35]]);
            }
        }
        ParametricKind::KitchenCabinet(kc) => {
            let doors = usize::from(kc.resolved_door_count());
            // Front door/drawer reveal band along +Y front edge
            lines.push([[-0.46, 0.36], [0.46, 0.36]]);
            for i in 1..doors {
                let x = -0.5 + (i as f64) / (doors as f64);
                lines.push([[x, 0.36], [x, 0.5]]);
            }
            match kc.variant {
                KitchenCabinetVariant::Upper => {
                    // Architectural dashed-style inner shelf cue for upper wall cabinets
                    lines.push([[-0.42, -0.10], [-0.14, -0.10]]);
                    lines.push([[0.14, -0.10], [0.42, -0.10]]);
                }
                KitchenCabinetVariant::Tall => {
                    // Diagonal pantry cross-brace cue
                    lines.push([[-0.42, -0.42], [0.42, 0.30]]);
                    lines.push([[0.42, -0.42], [-0.42, 0.30]]);
                }
                KitchenCabinetVariant::SinkBase => {
                    // Recessed sink cutout & basin outline inside top view
                    lines.push([[-0.34, -0.30], [0.34, -0.30]]);
                    lines.push([[0.34, -0.30], [0.34, 0.24]]);
                    lines.push([[0.34, 0.24], [-0.34, 0.24]]);
                    lines.push([[-0.34, 0.24], [-0.34, -0.30]]);
                    // Faucet spout stem from back ledge
                    lines.push([[0.0, -0.42], [0.0, -0.18]]);
                }
                KitchenCabinetVariant::Island => {
                    // Seating overhang setback line along back (-Y)
                    lines.push([[-0.46, -0.22], [0.46, -0.22]]);
                }
                KitchenCabinetVariant::Base => {}
            }
        }
        ParametricKind::CornerCabinet(cc) => {
            let run_d = cc.resolved_run_depth_mm();
            let my = -0.5 + (run_d / cc.depth_mm).clamp(0.1, 0.9);
            let wf = (run_d / cc.width_mm).clamp(0.1, 0.9);
            match cc.style {
                CornerCabinetStyle::LCorner => {
                    let ix = match cc.handing {
                        Handing::Left => -0.5 + wf,
                        Handing::Right => 0.5 - wf,
                    };
                    lines.push([[ix, -0.46], [ix, my]]);
                    lines.push([[-0.46, my], [0.46, my]]);
                }
                CornerCabinetStyle::Diagonal => {
                    let (p0, p1) = match cc.handing {
                        Handing::Left => ([0.44, my - 0.04], [-0.5 + wf - 0.04, 0.44]),
                        Handing::Right => ([-0.44, my - 0.04], [0.5 - wf + 0.04, 0.44]),
                    };
                    lines.push([p0, p1]);
                }
            }
        }
        ParametricKind::Countertop(ct) => {
            // Inset edge cue + explicit schematic outlines for every cutout
            lines.push([[-0.46, 0.42], [0.46, 0.42]]);
            if let Ok((_, shift)) = ct.centered_outline_mm() {
                for cu in &ct.cutouts {
                    let cx = (cu.center_x_mm - shift[0]) / ct.width_mm;
                    let cy = (cu.center_y_mm - shift[1]) / ct.depth_mm;
                    let hw = (cu.width_mm / ct.width_mm) * 0.5;
                    let hd = (cu.depth_mm / ct.depth_mm) * 0.5;
                    let (x0, x1, y0, y1) = (cx - hw, cx + hw, cy - hd, cy + hd);
                    lines.push([[x0, y0], [x1, y0]]);
                    lines.push([[x1, y0], [x1, y1]]);
                    lines.push([[x1, y1], [x0, y1]]);
                    lines.push([[x0, y1], [x0, y0]]);
                    match cu.kind {
                        CutoutKind::Sink => {
                            lines.push([[cx - hw * 0.25, cy], [cx + hw * 0.25, cy]]);
                            lines.push([[cx, cy - hd * 0.25], [cx, cy + hd * 0.25]]);
                        }
                        CutoutKind::Cooktop => {
                            for bx in [-0.45, 0.45] {
                                for by in [-0.45, 0.45] {
                                    let px = cx + bx * hw;
                                    let py = cy + by * hd;
                                    lines.push([[px - hw * 0.14, py], [px + hw * 0.14, py]]);
                                    lines.push([[px, py - hd * 0.14], [px, py + hd * 0.14]]);
                                }
                            }
                        }
                        CutoutKind::Custom => {
                            lines.push([[x0, y0], [x1, y1]]);
                        }
                    }
                }
            }
        }
        ParametricKind::KitchenSink(ks) => {
            let x_end = if ks.drainboard { 0.14 } else { 0.42 };
            let draw_bowl = |lines: &mut Vec<[[f64; 2]; 2]>, x0: f64, x1: f64| {
                lines.push([[x0, -0.26], [x1, -0.26]]);
                lines.push([[x1, -0.26], [x1, 0.38]]);
                lines.push([[x1, 0.38], [x0, 0.38]]);
                lines.push([[x0, 0.38], [x0, -0.26]]);
                let mx = 0.5 * (x0 + x1);
                lines.push([[mx - 0.05, 0.06], [mx + 0.05, 0.06]]);
                lines.push([[mx, 0.01], [mx, 0.11]]);
            };
            match ks.bowls {
                SinkBowlConfig::Single => draw_bowl(&mut lines, -0.42, x_end),
                SinkBowlConfig::Double => {
                    let mid = 0.5 * (-0.42 + x_end);
                    draw_bowl(&mut lines, -0.42, mid - 0.03);
                    draw_bowl(&mut lines, mid + 0.03, x_end);
                }
            }
            if ks.drainboard {
                for r in 0..3 {
                    let ry = -0.18 + (r as f64) * 0.22;
                    lines.push([[0.20, ry], [0.42, ry]]);
                }
            }
            // Rear faucet spout indicator
            let fx = 0.5 * (-0.42 + x_end);
            lines.push([[fx, -0.44], [fx, -0.14]]);
        }
    }
    PlanSymbol {
        lines,
        front_edge: !matches!(
            spec.kind,
            ParametricKind::Table(_)
                | ParametricKind::Rug(_)
                | ParametricKind::Ottoman(_)
                | ParametricKind::Stool(_)
                | ParametricKind::Countertop(_)
        ),
        outline: spec.footprint_polygon_normalized(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_format::{
        appearance::RgbColor, AutoCount, BaseStyle, DetailLevel, DoorMechanism, FrontStyle,
        HandleStyle, WardrobeParams,
    };

    #[test]
    fn wardrobe_mesh_is_exact_grounded_centered_and_matches_exterior_extents() {
        for (mech, front, handle, base, detail, drawers) in [
            (
                DoorMechanism::Hinged,
                FrontStyle::Shaker,
                HandleStyle::Bar,
                BaseStyle::Plinth,
                DetailLevel::Standard,
                0,
            ),
            (
                DoorMechanism::Sliding,
                FrontStyle::Flat,
                HandleStyle::Recessed,
                BaseStyle::Legs,
                DetailLevel::Detailed,
                2,
            ),
            (
                DoorMechanism::Hinged,
                FrontStyle::Louvered,
                HandleStyle::Knob,
                BaseStyle::Floor,
                DetailLevel::Simple,
                1,
            ),
        ] {
            let spec = ParametricAsset::wardrobe(
                WardrobeParams {
                    width_mm: 1800.0,
                    depth_mm: 600.0,
                    height_mm: 2100.0,
                    doors: AutoCount::Auto,
                    door_mechanism: mech,
                    front_style: front,
                    handle_style: handle,
                    base_style: base,
                    bottom_drawers: drawers,
                    detail,
                },
                None,
            );
            let tris = build_triangles(&spec).expect("triangles");
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for t in &tris {
                for p in t.points {
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
            }
            // Grounded at Y=0 and within overall exterior W x H x D bounds.
            assert!(lo[1].abs() < 1e-4, "must rest on floor: y_min={}", lo[1]);
            assert!(((hi[0] - lo[0]) - 1.8).abs() < 0.01);
            assert!(((hi[1] - lo[1]) - 2.1).abs() < 0.01);
            assert!(
                (hi[2] - lo[2]) <= 0.605,
                "handles must stay within overall exterior depth: got {}",
                hi[2] - lo[2]
            );

            let m = mesh(&spec).expect("exact model mesh");
            assert!(m.triangles > 20);
            assert!((m.height_ratio - (2.1 / 1.8)).abs() < 0.02);
            assert!(!m.materials.is_empty());
            assert_eq!(m.triangle_materials.len(), m.triangles);

            let thumb = thumbnail(&spec, &BTreeMap::new()).expect("thumbnail");
            assert!(thumb.covered_pixels > 100);
            let top = preview(&spec, &BTreeMap::new()).expect("preview");
            assert!(top.covered_pixels > 100);
        }
    }

    #[test]
    fn default_color_fallback_tints_primary_slots_without_tinting_handles() {
        let spec = ParametricAsset::wardrobe(WardrobeParams::default(), None);
        let m = mesh(&spec).unwrap();
        let mut colors = BTreeMap::new();
        colors.insert("default".to_owned(), RgbColor([0x20, 0x40, 0x60]));
        let recolored = m.recolored(&colors);
        // Primary frame/door triangles change; handles keep metallic tint.
        let mut changed = 0;
        let mut kept_handles = 0;
        for (i, tri) in recolored.vertices.as_chunks::<30>().0.iter().enumerate() {
            let key = &recolored.materials[recolored.triangle_materials[i]].key;
            if key == "handles" {
                assert!((tri[6] - (0x20 as f32 / 255.0)).abs() > 0.05);
                kept_handles += 1;
            } else if key == "frame" || key == "doors" {
                assert!((tri[6] - (0x20 as f32 / 255.0)).abs() < 1e-4);
                changed += 1;
            }
        }
        assert!(changed > 0 && kept_handles > 0);
    }

    #[test]
    fn all_front_handle_and_door_combinations_stay_within_raw_exterior_depth() {
        for mech in [DoorMechanism::Hinged, DoorMechanism::Sliding] {
            for front in [FrontStyle::Flat, FrontStyle::Shaker, FrontStyle::Louvered] {
                for handle in [
                    HandleStyle::Bar,
                    HandleStyle::Knob,
                    HandleStyle::Recessed,
                    HandleStyle::None,
                ] {
                    let spec = ParametricAsset::wardrobe(
                        WardrobeParams {
                            width_mm: 1200.0,
                            depth_mm: 600.0,
                            height_mm: 2100.0,
                            door_mechanism: mech,
                            front_style: front,
                            handle_style: handle,
                            bottom_drawers: 1,
                            ..Default::default()
                        },
                        None,
                    );
                    let tris = build_triangles(&spec).unwrap();
                    let (mut z_min, mut z_max) = (f64::INFINITY, f64::NEG_INFINITY);
                    for t in &tris {
                        for p in t.points {
                            z_min = z_min.min(p[2]);
                            z_max = z_max.max(p[2]);
                        }
                    }
                    assert!(
                        z_min >= -0.300_001 && z_max <= 0.300_001,
                        "raw Z bounds exceeded [-0.3, 0.3] for {mech:?}/{front:?}/{handle:?}: [{z_min}, {z_max}]"
                    );
                    assert!(
                        (z_max - z_min - 0.600).abs() <= 0.002,
                        "raw depth drifted from 0.600 m for {mech:?}/{front:?}/{handle:?}: {} ([{z_min}, {z_max}])",
                        z_max - z_min
                    );
                }
            }
        }
    }

    #[test]
    fn all_storage_archetypes_and_presets_respect_exact_raw_bounds_and_render() {
        for arch in domowik_format::parametric_archetypes() {
            for preset in arch.presets {
                let spec = ParametricAsset::from_archetype(arch.id, Some(preset.id))
                    .expect("preset exists");
                let [w_mm, d_mm, h_mm] = spec.dimensions_mm();
                let tris = build_triangles(&spec)
                    .unwrap_or_else(|e| panic!("build failed for {}:{}: {e}", arch.id, preset.id));
                assert!(
                    tris.len() >= 12,
                    "{}:{} produced too few triangles",
                    arch.id,
                    preset.id
                );
                let mut lo = [f64::INFINITY; 3];
                let mut hi = [f64::NEG_INFINITY; 3];
                for t in &tris {
                    for p in t.points {
                        for k in 0..3 {
                            lo[k] = lo[k].min(p[k]);
                            hi[k] = hi[k].max(p[k]);
                        }
                    }
                }
                let w_m = w_mm / 1000.0;
                let d_m = d_mm / 1000.0;
                let h_m = h_mm / 1000.0;
                assert!(
                    lo[1].abs() < 1e-4,
                    "{}:{} not grounded: y_min={}",
                    arch.id,
                    preset.id,
                    lo[1]
                );
                assert!(
                    (hi[0] - lo[0] - w_m).abs() < 0.015,
                    "{}:{} width mismatch: got {} vs {}",
                    arch.id,
                    preset.id,
                    hi[0] - lo[0],
                    w_m
                );
                assert!(
                    (hi[1] - lo[1] - h_m).abs() < 0.015,
                    "{}:{} height mismatch: got {} vs {}",
                    arch.id,
                    preset.id,
                    hi[1] - lo[1],
                    h_m
                );
                assert!(
                    lo[2] >= -d_m * 0.5 - 1e-4 && hi[2] <= d_m * 0.5 + 1e-4,
                    "{}:{} exceeds raw depth [{}, {}]: got [{}, {}]",
                    arch.id,
                    preset.id,
                    -d_m * 0.5,
                    d_m * 0.5,
                    lo[2],
                    hi[2]
                );
                let m = mesh(&spec).expect("mesh");
                assert!(!m.materials.is_empty());
                let sym = plan_symbol(&spec);
                assert!(
                    !sym.lines.is_empty(),
                    "{}:{} plan_symbol empty",
                    arch.id,
                    preset.id
                );
                let prev = preview(&spec, &BTreeMap::new()).expect("preview");
                assert!(prev.covered_pixels > 20);
                let thumb = thumbnail(&spec, &BTreeMap::new()).expect("thumbnail");
                assert!(thumb.covered_pixels > 20);
            }
        }
    }

    #[test]
    fn all_storage_archetypes_stay_valid_and_within_raw_bounds_across_extremes_and_styles() {
        use domowik_format::{
            BookcaseParams, CubeShelfParams, DresserParams, NightstandParams, SideboardLayout,
            SideboardParams,
        };
        let mut cases: Vec<ParametricAsset> = Vec::new();
        for front in [FrontStyle::Flat, FrontStyle::Shaker, FrontStyle::Louvered] {
            for handle in [
                HandleStyle::Bar,
                HandleStyle::Knob,
                HandleStyle::Recessed,
                HandleStyle::None,
            ] {
                for base in [BaseStyle::Plinth, BaseStyle::Legs, BaseStyle::Floor] {
                    for detail in [
                        DetailLevel::Simple,
                        DetailLevel::Standard,
                        DetailLevel::Detailed,
                    ] {
                        for layout in [
                            SideboardLayout::Doors,
                            SideboardLayout::CenterOpen,
                            SideboardLayout::DrawersAndDoors,
                        ] {
                            cases.push(ParametricAsset::sideboard(
                                SideboardParams {
                                    width_mm: SideboardParams::MIN_WIDTH_MM,
                                    depth_mm: SideboardParams::MIN_DEPTH_MM,
                                    height_mm: SideboardParams::MIN_HEIGHT_MM,
                                    layout,
                                    front_style: front,
                                    handle_style: handle,
                                    base_style: base,
                                    detail,
                                    ..Default::default()
                                },
                                None,
                            ));
                        }
                        cases.push(ParametricAsset::dresser(
                            DresserParams {
                                width_mm: DresserParams::MIN_WIDTH_MM,
                                depth_mm: DresserParams::MIN_DEPTH_MM,
                                height_mm: DresserParams::MIN_HEIGHT_MM,
                                front_style: front,
                                handle_style: handle,
                                base_style: base,
                                detail,
                                ..Default::default()
                            },
                            None,
                        ));
                        cases.push(ParametricAsset::nightstand(
                            NightstandParams {
                                width_mm: NightstandParams::MIN_WIDTH_MM,
                                depth_mm: NightstandParams::MIN_DEPTH_MM,
                                height_mm: NightstandParams::MIN_HEIGHT_MM,
                                front_style: front,
                                handle_style: handle,
                                base_style: base,
                                detail,
                                ..Default::default()
                            },
                            None,
                        ));
                    }
                }
            }
        }
        for base in [BaseStyle::Plinth, BaseStyle::Legs, BaseStyle::Floor] {
            for detail in [
                DetailLevel::Simple,
                DetailLevel::Standard,
                DetailLevel::Detailed,
            ] {
                for back_panel in [false, true] {
                    cases.push(ParametricAsset::bookcase(
                        BookcaseParams {
                            width_mm: BookcaseParams::MIN_WIDTH_MM,
                            depth_mm: BookcaseParams::MIN_DEPTH_MM,
                            height_mm: BookcaseParams::MIN_HEIGHT_MM,
                            back_panel,
                            base_style: base,
                            decor: true,
                            detail,
                            ..Default::default()
                        },
                        None,
                    ));
                    cases.push(ParametricAsset::cube_shelf(
                        CubeShelfParams {
                            width_mm: CubeShelfParams::MIN_WIDTH_MM,
                            depth_mm: CubeShelfParams::MIN_DEPTH_MM,
                            height_mm: CubeShelfParams::MIN_HEIGHT_MM,
                            back_panel,
                            base_style: base,
                            detail,
                            ..Default::default()
                        },
                        None,
                    ));
                }
            }
        }
        for spec in cases {
            spec.validate()
                .unwrap_or_else(|e| panic!("auto spec invalid: {spec:?}: {e}"));
            let [w_mm, d_mm, h_mm] = spec.dimensions_mm();
            let tris = build_triangles(&spec).unwrap();
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for t in &tris {
                for p in t.points {
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
            }
            let w_m = w_mm / 1000.0;
            let d_m = d_mm / 1000.0;
            let h_m = h_mm / 1000.0;
            assert!(
                lo[0] >= -w_m * 0.5 - 1e-4 && hi[0] <= w_m * 0.5 + 1e-4,
                "X exceeded for {spec:?}: [{}, {}] vs +/-{}",
                lo[0],
                hi[0],
                w_m * 0.5
            );
            assert!(
                lo[1] >= -1e-4 && hi[1] <= h_m + 1e-4,
                "Y exceeded for {spec:?}: [{}, {}] vs [0, {}]",
                lo[1],
                hi[1],
                h_m
            );
            assert!(
                lo[2] >= -d_m * 0.5 - 1e-4 && hi[2] <= d_m * 0.5 + 1e-4,
                "Z exceeded for {spec:?}: [{}, {}] vs +/-{}",
                lo[2],
                hi[2],
                d_m * 0.5
            );
            assert!(
                (hi[2] - lo[2] - d_m).abs() <= 0.0025,
                "Z underfilled for {spec:?}: {} vs {}",
                hi[2] - lo[2],
                d_m
            );
        }
    }

    #[test]
    fn round_primitives_have_strictly_outward_normals_and_round_wall_decor_has_recessed_cavity() {
        let mut b = primitives::MeshBuilder::new();
        let mat = b.material("m", "M", [0.5, 0.5, 0.5, 1.0]).unwrap();
        b.add_ellipse_disc_z(0.0, 0.0, 0.0, 0.4, 0.3, 0.04, 16, &mat)
            .unwrap();
        let disc_tris = b.finish();
        for t in &disc_tris {
            let [p0, p1, p2] = t.points;
            let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let c = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
            let n = [
                a[1] * c[2] - a[2] * c[1],
                a[2] * c[0] - a[0] * c[2],
                a[0] * c[1] - a[1] * c[0],
            ];
            let mid = [
                (p0[0] + p1[0] + p2[0]) / 3.0,
                (p0[1] + p1[1] + p2[1]) / 3.0,
                (p0[2] + p1[2] + p2[2]) / 3.0,
            ];
            let dot = n[0] * mid[0] + n[1] * mid[1] + n[2] * mid[2];
            assert!(
                dot > 0.0,
                "disc triangle normal points inward: mid={mid:?} n={n:?}"
            );
        }

        // Torus ring: outward normal dots positively with vector from ring centerline.
        let mut rb = primitives::MeshBuilder::new();
        let rmat = rb.material("r", "R", [0.4, 0.4, 0.4, 1.0]).unwrap();
        rb.add_ring(0.0, 0.2, 0.0, 0.20, 0.20, 0.015, 12, 6, &rmat)
            .unwrap();
        for t in rb.finish() {
            let [p0, p1, p2] = t.points;
            let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let c = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
            let n = [
                a[1] * c[2] - a[2] * c[1],
                a[2] * c[0] - a[0] * c[2],
                a[0] * c[1] - a[1] * c[0],
            ];
            let mid = [
                (p0[0] + p1[0] + p2[0]) / 3.0,
                (p0[1] + p1[1] + p2[1]) / 3.0,
                (p0[2] + p1[2] + p2[2]) / 3.0,
            ];
            let ang = mid[2].atan2(mid[0]);
            let spine = [0.20 * ang.cos(), 0.2, 0.20 * ang.sin()];
            let radial = [mid[0] - spine[0], mid[1] - spine[1], mid[2] - spine[2]];
            let dot = n[0] * radial[0] + n[1] * radial[1] + n[2] * radial[2];
            assert!(
                dot > 0.0,
                "torus ring triangle normal points inward: mid={mid:?} n={n:?}"
            );
        }

        // Round framed art: canvas front face sits strictly behind front bezel (-d/2)
        // and no solid frame triangle covers center (0, h/2) at z = -d/2.
        let art = ParametricAsset::wall_decor(
            domowik_format::WallDecorParams {
                width_mm: 800.0,
                depth_mm: 40.0,
                height_mm: 800.0,
                style: WallDecorStyle::FramedArt,
                shape: FootprintShape::Round,
                detail: DetailLevel::Standard,
            },
            None,
        );
        let tris = build_triangles(&art).unwrap();
        let mut saw_canvas_front = false;
        for t in &tris {
            if t.material.key == "frame" {
                let all_front = t.points.iter().all(|p| (p[2] - (-0.020)).abs() < 1e-5);
                if all_front {
                    // Bezel vertices must never reach center (0, 0.4)
                    for p in t.points {
                        let r = p[0].hypot(p[1] - 0.4);
                        assert!(r > 0.2, "round frame bezel must be hollow, got r={r}");
                    }
                }
            }
            if t.material.key == "canvas" && t.points.iter().all(|p| p[2] < 0.0 && p[2] > -0.019) {
                saw_canvas_front = true;
            }
        }
        assert!(
            saw_canvas_front,
            "recessed round canvas must sit inside cavity"
        );
    }

    #[test]
    fn phase3_living_archetypes_exhaustive_raw_bounds_sweep() {
        use domowik_format::{
            BedParams, BedStyle, BenchParams, ChairParams, ChairStyle, CurtainParams, DeskParams,
            Handing, HeadboardStyle, LightSwitchParams, OttomanParams, ReceptacleParams,
            ReceptacleStyle, RugParams, SofaArmStyle, SofaParams, StoolParams, StoolStyle,
            SwitchStyle, TableLegStyle, TableParams, WallDecorParams,
        };
        let mut cases: Vec<ParametricAsset> = Vec::new();
        let vals = |lo: f64, hi: f64| [lo, (lo + hi) * 0.5, hi];

        for w in vals(TableParams::MIN_WIDTH_MM, TableParams::MAX_WIDTH_MM) {
            for d in vals(TableParams::MIN_DEPTH_MM, TableParams::MAX_DEPTH_MM) {
                for h in vals(TableParams::MIN_HEIGHT_MM, TableParams::MAX_HEIGHT_MM) {
                    for shape in [FootprintShape::Rectangular, FootprintShape::Round] {
                        for leg_style in [
                            TableLegStyle::Tapered,
                            TableLegStyle::Straight,
                            TableLegStyle::Pedestal,
                            TableLegStyle::Trestle,
                        ] {
                            for detail in [DetailLevel::Simple, DetailLevel::Standard] {
                                cases.push(ParametricAsset::table(
                                    TableParams {
                                        width_mm: w,
                                        depth_mm: d,
                                        height_mm: h,
                                        shape,
                                        leg_style,
                                        lower_shelf: true,
                                        detail,
                                    },
                                    None,
                                ));
                            }
                        }
                    }
                }
            }
        }
        for style in [DeskStyle::Straight, DeskStyle::Standing, DeskStyle::LReturn] {
            let min_w = if style == DeskStyle::LReturn {
                DeskParams::MIN_L_WIDTH_MM
            } else {
                DeskParams::MIN_WIDTH_MM
            };
            let min_d = if style == DeskStyle::LReturn {
                DeskParams::MIN_L_DEPTH_MM
            } else {
                DeskParams::MIN_DEPTH_MM
            };
            for w in vals(min_w, DeskParams::MAX_WIDTH_MM) {
                for d in vals(min_d, DeskParams::MAX_DEPTH_MM) {
                    for h in vals(DeskParams::MIN_HEIGHT_MM, DeskParams::MAX_HEIGHT_MM) {
                        let ped = !(style == DeskStyle::Straight && w < 900.0);
                        cases.push(ParametricAsset::desk(
                            DeskParams {
                                width_mm: w,
                                depth_mm: d,
                                height_mm: h,
                                style,
                                handing: Handing::Left,
                                main_depth_mm: None,
                                return_width_mm: None,
                                pedestal_drawers: ped,
                                detail: DetailLevel::Standard,
                            },
                            None,
                        ));
                    }
                }
            }
        }
        for style in [BedStyle::Standard, BedStyle::Daybed, BedStyle::Bunk] {
            let min_h = if style == BedStyle::Bunk {
                BedParams::MIN_BUNK_HEIGHT_MM
            } else {
                BedParams::MIN_HEIGHT_MM
            };
            for w in vals(BedParams::MIN_WIDTH_MM, BedParams::MAX_WIDTH_MM) {
                for d in vals(BedParams::MIN_DEPTH_MM, BedParams::MAX_DEPTH_MM) {
                    for h in vals(min_h, BedParams::MAX_HEIGHT_MM) {
                        for hb in [
                            HeadboardStyle::Panel,
                            HeadboardStyle::Slatted,
                            HeadboardStyle::Upholstered,
                            HeadboardStyle::None,
                        ] {
                            cases.push(ParametricAsset::bed(
                                BedParams {
                                    width_mm: w,
                                    depth_mm: d,
                                    height_mm: h,
                                    style,
                                    headboard: hb,
                                    storage_drawers: style != BedStyle::Bunk,
                                    detail: DetailLevel::Standard,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
        for chaise in [ChaiseSide::None, ChaiseSide::Left, ChaiseSide::Right] {
            let min_w = if chaise != ChaiseSide::None {
                SofaParams::MIN_SECTIONAL_WIDTH_MM
            } else {
                SofaParams::MIN_WIDTH_MM
            };
            let min_d = if chaise != ChaiseSide::None {
                SofaParams::MIN_SECTIONAL_DEPTH_MM
            } else {
                SofaParams::MIN_DEPTH_MM
            };
            for w in vals(min_w, SofaParams::MAX_WIDTH_MM) {
                for d in vals(min_d, SofaParams::MAX_DEPTH_MM) {
                    for h in vals(SofaParams::MIN_HEIGHT_MM, SofaParams::MAX_HEIGHT_MM) {
                        for arm_style in [
                            SofaArmStyle::Track,
                            SofaArmStyle::Rolled,
                            SofaArmStyle::Armless,
                        ] {
                            cases.push(ParametricAsset::sofa(
                                SofaParams {
                                    width_mm: w,
                                    depth_mm: d,
                                    height_mm: h,
                                    chaise,
                                    arm_style,
                                    ..Default::default()
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
        for style in [
            ChairStyle::Dining,
            ChairStyle::SlatBack,
            ChairStyle::Upholstered,
            ChairStyle::Armchair,
            ChairStyle::Lounge,
            ChairStyle::Bar,
            ChairStyle::Task,
        ] {
            for w in vals(ChairParams::MIN_WIDTH_MM, ChairParams::MAX_WIDTH_MM) {
                for d in vals(ChairParams::MIN_DEPTH_MM, ChairParams::MAX_DEPTH_MM) {
                    for h in vals(ChairParams::MIN_HEIGHT_MM, ChairParams::MAX_HEIGHT_MM) {
                        cases.push(ParametricAsset::chair(
                            ChairParams {
                                width_mm: w,
                                depth_mm: d,
                                height_mm: h,
                                style,
                                detail: DetailLevel::Standard,
                            },
                            None,
                        ));
                    }
                }
            }
        }
        for style in [
            BenchStyle::Plain,
            BenchStyle::Upholstered,
            BenchStyle::Backrest,
        ] {
            for w in vals(BenchParams::MIN_WIDTH_MM, BenchParams::MAX_WIDTH_MM) {
                for d in vals(BenchParams::MIN_DEPTH_MM, BenchParams::MAX_DEPTH_MM) {
                    for h in vals(BenchParams::MIN_HEIGHT_MM, BenchParams::MAX_HEIGHT_MM) {
                        cases.push(ParametricAsset::bench(
                            BenchParams {
                                width_mm: w,
                                depth_mm: d,
                                height_mm: h,
                                style,
                                detail: DetailLevel::Standard,
                            },
                            None,
                        ));
                    }
                }
            }
        }
        for style in [StoolStyle::Wood, StoolStyle::Counter, StoolStyle::Footstool] {
            for w in vals(StoolParams::MIN_WIDTH_MM, StoolParams::MAX_WIDTH_MM) {
                for d in vals(StoolParams::MIN_DEPTH_MM, StoolParams::MAX_DEPTH_MM) {
                    for h in vals(StoolParams::MIN_HEIGHT_MM, StoolParams::MAX_HEIGHT_MM) {
                        cases.push(ParametricAsset::stool(
                            StoolParams {
                                width_mm: w,
                                depth_mm: d,
                                height_mm: h,
                                style,
                                detail: DetailLevel::Standard,
                            },
                            None,
                        ));
                    }
                }
            }
        }
        for shape in [FootprintShape::Rectangular, FootprintShape::Round] {
            for w in vals(OttomanParams::MIN_WIDTH_MM, OttomanParams::MAX_WIDTH_MM) {
                for d in vals(OttomanParams::MIN_DEPTH_MM, OttomanParams::MAX_DEPTH_MM) {
                    for h in vals(OttomanParams::MIN_HEIGHT_MM, OttomanParams::MAX_HEIGHT_MM) {
                        cases.push(ParametricAsset::ottoman(
                            OttomanParams {
                                width_mm: w,
                                depth_mm: d,
                                height_mm: h,
                                shape,
                                tufted: true,
                                detail: DetailLevel::Standard,
                            },
                            None,
                        ));
                    }
                }
            }
            for w in vals(RugParams::MIN_WIDTH_MM, RugParams::MAX_WIDTH_MM) {
                for d in vals(RugParams::MIN_DEPTH_MM, RugParams::MAX_DEPTH_MM) {
                    for h in vals(RugParams::MIN_HEIGHT_MM, RugParams::MAX_HEIGHT_MM) {
                        cases.push(ParametricAsset::rug(
                            RugParams {
                                width_mm: w,
                                depth_mm: d,
                                height_mm: h,
                                shape,
                                border: true,
                                detail: DetailLevel::Standard,
                            },
                            None,
                        ));
                    }
                }
            }
            for style in [WallDecorStyle::FramedArt, WallDecorStyle::Mirror] {
                for w in vals(WallDecorParams::MIN_WIDTH_MM, WallDecorParams::MAX_WIDTH_MM) {
                    for d in vals(WallDecorParams::MIN_DEPTH_MM, WallDecorParams::MAX_DEPTH_MM) {
                        for h in vals(
                            WallDecorParams::MIN_HEIGHT_MM,
                            WallDecorParams::MAX_HEIGHT_MM,
                        ) {
                            cases.push(ParametricAsset::wall_decor(
                                WallDecorParams {
                                    width_mm: w,
                                    depth_mm: d,
                                    height_mm: h,
                                    style,
                                    shape,
                                    detail: DetailLevel::Standard,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
        for panels in [CurtainPanels::Double, CurtainPanels::Single] {
            for w in vals(CurtainParams::MIN_WIDTH_MM, CurtainParams::MAX_WIDTH_MM) {
                for d in vals(CurtainParams::MIN_DEPTH_MM, CurtainParams::MAX_DEPTH_MM) {
                    for h in vals(CurtainParams::MIN_HEIGHT_MM, CurtainParams::MAX_HEIGHT_MM) {
                        for detail in [DetailLevel::Simple, DetailLevel::Detailed] {
                            cases.push(ParametricAsset::curtain(
                                CurtainParams {
                                    width_mm: w,
                                    depth_mm: d,
                                    height_mm: h,
                                    panels,
                                    detail,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
        for style in [
            SwitchStyle::Decora,
            SwitchStyle::Toggle,
            SwitchStyle::EuRocker,
            SwitchStyle::Dimmer,
        ] {
            for w in vals(
                LightSwitchParams::MIN_WIDTH_MM,
                LightSwitchParams::MAX_WIDTH_MM,
            ) {
                for d in vals(
                    LightSwitchParams::MIN_DEPTH_MM,
                    LightSwitchParams::MAX_DEPTH_MM,
                ) {
                    for h in vals(
                        LightSwitchParams::MIN_HEIGHT_MM,
                        LightSwitchParams::MAX_HEIGHT_MM,
                    ) {
                        for detail in [DetailLevel::Simple, DetailLevel::Detailed] {
                            cases.push(ParametricAsset::light_switch(
                                LightSwitchParams {
                                    width_mm: w,
                                    depth_mm: d,
                                    height_mm: h,
                                    style,
                                    gangs: AutoCount::Auto,
                                    detail,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
        for style in [
            ReceptacleStyle::DuplexNa,
            ReceptacleStyle::GfciNa,
            ReceptacleStyle::SchukoEu,
            ReceptacleStyle::UsbNa,
        ] {
            for w in vals(
                ReceptacleParams::MIN_WIDTH_MM,
                ReceptacleParams::MAX_WIDTH_MM,
            ) {
                for d in vals(
                    ReceptacleParams::MIN_DEPTH_MM,
                    ReceptacleParams::MAX_DEPTH_MM,
                ) {
                    for h in vals(
                        ReceptacleParams::MIN_HEIGHT_MM,
                        ReceptacleParams::MAX_HEIGHT_MM,
                    ) {
                        for detail in [DetailLevel::Simple, DetailLevel::Detailed] {
                            cases.push(ParametricAsset::receptacle(
                                ReceptacleParams {
                                    width_mm: w,
                                    depth_mm: d,
                                    height_mm: h,
                                    style,
                                    gangs: AutoCount::Auto,
                                    detail,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
        // Explicit fixed gang counts at exact minimum gang widths (40 mm per gang)
        for gangs in 1u8..=4 {
            let min_w = (f64::from(gangs) * 40.0).max(LightSwitchParams::MIN_WIDTH_MM);
            for style in [
                SwitchStyle::Decora,
                SwitchStyle::Toggle,
                SwitchStyle::EuRocker,
                SwitchStyle::Dimmer,
            ] {
                cases.push(ParametricAsset::light_switch(
                    LightSwitchParams {
                        width_mm: min_w,
                        depth_mm: LightSwitchParams::MIN_DEPTH_MM,
                        height_mm: LightSwitchParams::MIN_HEIGHT_MM,
                        style,
                        gangs: AutoCount::Fixed(gangs),
                        detail: DetailLevel::Detailed,
                    },
                    None,
                ));
            }
            for style in [
                ReceptacleStyle::DuplexNa,
                ReceptacleStyle::GfciNa,
                ReceptacleStyle::SchukoEu,
                ReceptacleStyle::UsbNa,
            ] {
                cases.push(ParametricAsset::receptacle(
                    ReceptacleParams {
                        width_mm: min_w,
                        depth_mm: ReceptacleParams::MIN_DEPTH_MM,
                        height_mm: ReceptacleParams::MIN_HEIGHT_MM,
                        style,
                        gangs: AutoCount::Fixed(gangs),
                        detail: DetailLevel::Detailed,
                    },
                    None,
                ));
            }
        }

        assert!(cases.len() >= 1000, "expected >= 1000 sweep cases");
        for spec in cases {
            spec.validate()
                .unwrap_or_else(|e| panic!("sweep spec invalid: {spec:?}: {e}"));
            let [w_mm, d_mm, h_mm] = spec.dimensions_mm();
            let tris = build_triangles(&spec).unwrap();
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for t in &tris {
                for p in t.points {
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
            }
            let w_m = w_mm / 1000.0;
            let d_m = d_mm / 1000.0;
            let h_m = h_mm / 1000.0;
            assert!(
                lo[0] >= -w_m * 0.5 - 0.002 && hi[0] <= w_m * 0.5 + 0.002,
                "X exceeded for {spec:?}: [{}, {}] vs +/-{}",
                lo[0],
                hi[0],
                w_m * 0.5
            );
            assert!(
                lo[1] >= -0.002 && hi[1] <= h_m + 0.002,
                "Y exceeded for {spec:?}: [{}, {}] vs [0, {}]",
                lo[1],
                hi[1],
                h_m
            );
            assert!(
                lo[2] >= -d_m * 0.5 - 0.002 && hi[2] <= d_m * 0.5 + 0.002,
                "Z exceeded for {spec:?}: [{}, {}] vs +/-{}",
                lo[2],
                hi[2],
                d_m * 0.5
            );
            // Round tables must keep all feet strictly inside the ellipse!
            if let ParametricKind::Table(ref tp) = spec.kind {
                if tp.shape == FootprintShape::Round {
                    let rx = w_m * 0.5 + 0.002;
                    let rz = d_m * 0.5 + 0.002;
                    for t in &tris {
                        for p in t.points {
                            let r2 = (p[0] / rx).powi(2) + (p[2] / rz).powi(2);
                            assert!(
                                r2 <= 1.01,
                                "round table vertex protruded outside ellipse for {spec:?}: p={p:?} r2={r2}"
                            );
                        }
                    }
                }
            }
            // Light switches must keep actuators Z-connected to their bezel/rim (no floating paddles).
            if matches!(spec.kind, ParametricKind::LightSwitch(_)) {
                let mut switch_z_max = f64::NEG_INFINITY;
                let mut accent_z_min = f64::INFINITY;
                for t in &tris {
                    for p in t.points {
                        if t.material.key == "switch" {
                            switch_z_max = switch_z_max.max(p[2]);
                        } else if t.material.key == "accent" {
                            accent_z_min = accent_z_min.min(p[2]);
                        }
                    }
                }
                assert!(
                    switch_z_max >= accent_z_min - 1e-4,
                    "light-switch actuator floated in front of bezel for {spec:?}: switch_z_max={switch_z_max} accent_z_min={accent_z_min}"
                );
            }
        }
    }

    #[test]
    fn parametric_thumbnail_shows_front_facing_details() {
        // Tint front-only slots (doors/switch/outlet) bright red while leaving body/plate dark blue;
        // front-facing thumbnail must contain distinctly red pixels.
        let cases = [
            (
                ParametricAsset::from_archetype("wardrobe", Some("double-wardrobe")).unwrap(),
                "frame",
                "doors",
            ),
            (
                ParametricAsset::from_archetype("light-switch", Some("decora-light-switch"))
                    .unwrap(),
                "plate",
                "switch",
            ),
            (
                ParametricAsset::from_archetype("receptacle", Some("gfci-receptacle")).unwrap(),
                "plate",
                "outlet",
            ),
        ];
        for (spec, back_slot, front_slot) in cases {
            let mut colors = BTreeMap::new();
            colors.insert(back_slot.to_owned(), RgbColor([0x10, 0x20, 0xA0]));
            colors.insert(front_slot.to_owned(), RgbColor([0xF0, 0x20, 0x20]));
            let thumb = thumbnail(&spec, &colors).expect("thumbnail renders");
            let img = image::load_from_memory(&thumb.png)
                .expect("valid png")
                .to_rgba8();
            let red_pixels = img
                .pixels()
                .filter(|px| px[3] > 200 && px[0] > 140 && px[0] > px[2].saturating_add(60))
                .count();
            assert!(
                red_pixels > 20,
                "expected front slot `{front_slot}` visible in {} thumbnail, got {red_pixels} red px",
                spec.archetype_id()
            );
        }
    }
}
