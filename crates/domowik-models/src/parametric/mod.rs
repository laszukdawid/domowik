//! Pure-Rust parametric furniture geometry synthesis, exact unquantized
//! [`ModelMesh`] emission, previews, thumbnails, and 2D plan symbols.
//!
//! No I/O, no network, no global mutable state. Identical specifications always
//! emit byte-identical normalized vertices and deterministic cache keys.

mod primitives;
mod storage;

use crate::appearance::{self, ModelMaterial};
use crate::{ModelMesh, Preview, Triangle};
use domowik_format::appearance::MaterialColors;
use domowik_format::{DoorMechanism, ParametricAsset, ParametricKind};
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
    }
    let triangles = builder.finish();
    if triangles.is_empty() {
        return Err("Parametric generator emitted no triangles".into());
    }
    Ok(triangles)
}

/// Exact unquantized GPU-ready [`ModelMesh`] for a parametric specification.
///
/// Bypasses [`crate::mesh_with_budget`]'s 128-cell voxel clustering so thin door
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
        height_ratio,
        source_triangles: triangles.len(),
        triangles: tri_count,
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
        "frame" | "doors" | "drawers" | "top" | "shelves" | "upholstery" | "cushions" | "rug"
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
    for t in triangles {
        if let Some(color) = resolve_slot_color(&t.material.key, colors) {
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
pub fn thumbnail(spec: &ParametricAsset, colors: &MaterialColors) -> Result<Preview, String> {
    let mut triangles = build_triangles(spec)?;
    apply_colors(&mut triangles, colors)?;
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
    }
    PlanSymbol {
        lines,
        front_edge: true,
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
}
