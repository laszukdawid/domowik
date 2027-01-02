//! Integration tests for height-aware 2D visibility presets, dashed overhead
//! outlines, and deterministic collision-free label placement across SVG, PNG,
//! and CLI exports.

use domowik_cli::view_preset::{
    ElevationRange, ExportViewOptions, LabelKind, LabelMode, LabelPlacer, PlanViewPreset,
};
use domowik_cli::{png, svg};
use domowik_container::{write_package, Manifest, Package};
use domowik_format::{
    AssetAttachment, AssetInstance, AssetRole, AssetSource, BodyRole, ConstructionBody, Document,
    InstanceTransform, JoinMember, Opening, Point, RectFootprint, Role, RoomRecord, Side, Wall,
    WallJoin,
};
use std::collections::BTreeMap;
use std::process::Command;
use uuid::Uuid;

struct DenseKitchenFixture {
    doc: Document,
    level_id: Uuid,
    rug_id: Uuid,
    base_cabinet_ids: Vec<Uuid>,
    countertop_id: Uuid,
    sink_id: Uuid,
    cooktop_id: Uuid,
    fridge_id: Uuid,
    coffee_maker_id: Uuid,
    upper_cabinet_ids: Vec<Uuid>,
    range_hood_id: Uuid,
    ceiling_lamp_id: Uuid,
    bulkhead_id: Uuid,
    sofa_id: Uuid,
    tiny_prop_ids: Vec<Uuid>,
}

#[allow(clippy::too_many_arguments)]
fn placeholder_asset(
    level_id: Uuid,
    name: &str,
    pos: [f64; 2],
    fp: [f64; 2],
    height: f64,
    elev: f64,
    role: Option<AssetRole>,
    attachment: Option<AssetAttachment>,
) -> AssetInstance {
    let mut unknown = serde_json::Map::new();
    unknown.insert("editorFootprintMm".into(), serde_json::json!(fp));
    unknown.insert("editorHeightMm".into(), serde_json::json!(height));
    if attachment.is_none() && elev != 0.0 {
        unknown.insert("editorElevationMm".into(), serde_json::json!(elev));
    }
    AssetInstance {
        id: Uuid::now_v7(),
        level_id,
        source: AssetSource::Placeholder,
        transform: InstanceTransform {
            translation_mm: pos,
            scale_uniform: 1.0,
            rotation_deg: 0.0,
            unknown: Default::default(),
        },
        display_name: Some(name.to_owned()),
        attachment,
        role,
        unknown,
    }
}

/// Builds a valid, dense 50-object kitchen + open-plan corner with stacked
/// base cabinets, countertop, appliances, coffee maker, upper wall cabinets,
/// ceiling pendant, ceiling bulkhead, rug, sofa, electrical fixtures, and
/// staging clutter props.
fn dense_kitchen() -> DenseKitchenFixture {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    doc.levels[0].default_ceiling_height_mm = 2600.0;

    let corners = [(0.0, 0.0), (5200.0, 0.0), (5200.0, 4200.0), (0.0, 4200.0)];
    let mut wall_ids = Vec::new();
    for i in 0..4 {
        let (x0, y0) = corners[i];
        let (x1, y1) = corners[(i + 1) % 4];
        let w = Wall::new(
            level_id,
            Point::new(x0, y0),
            Point::new(x1, y1),
            200.0,
            2600.0,
        );
        wall_ids.push(w.id);
        doc.walls.push(w);
    }
    for i in 0..4 {
        doc.joins.push(WallJoin::new(vec![
            JoinMember::new(wall_ids[i], Role::End),
            JoinMember::new(wall_ids[(i + 1) % 4], Role::Start),
        ]));
    }
    // Entry door on south wall and window on east wall.
    doc.openings
        .push(Opening::door(wall_ids[0], 0.25, 900.0, 2100.0, 200.0));
    doc.openings.push(Opening::window(
        wall_ids[1],
        0.5,
        1400.0,
        1200.0,
        900.0,
        200.0,
    ));

    let mut room = RoomRecord::new(Uuid::now_v7(), level_id, Point::new(2600.0, 2100.0));
    room.name = Some("Kitchen".to_owned());
    room.floor_style_ref = Some("wood-oak".to_owned());
    doc.room_records.push(room);

    // North wall runs from (5200, 4200) -> (0, 4200); Left (+n) points into -Y (room interior).
    let north_wall_id = wall_ids[2];

    // Ceiling bulkhead / soffit along the north wall (2200..2600 mm).
    let bulkhead = ConstructionBody {
        id: Uuid::now_v7(),
        level_id,
        name: "North Bulkhead".to_owned(),
        role: BodyRole::Beam,
        footprint: RectFootprint {
            start_mm: [200.0, 3900.0],
            end_mm: [4800.0, 3900.0],
            width_mm: 400.0,
        },
        bottom_offsets_mm: [2200.0, 2200.0],
        thickness_mm: 400.0,
        unknown: Default::default(),
    };
    let bulkhead_id = bulkhead.id;
    doc.construction_bodies.push(bulkhead);

    // Runner rug on floor.
    let rug = placeholder_asset(
        level_id,
        "Kitchen Runner Rug",
        [2400.0, 2850.0],
        [2600.0, 800.0],
        8.0,
        0.0,
        Some(AssetRole::Rug),
        Some(AssetAttachment::FloorSurface { thickness_mm: 8.0 }),
    );
    let rug_id = rug.id;
    doc.asset_instances.push(rug);

    // Tall refrigerator on far left of north run (0..2050 mm).
    let fridge = placeholder_asset(
        level_id,
        "Refrigerator",
        [600.0, 3750.0],
        [700.0, 700.0],
        2050.0,
        0.0,
        Some(AssetRole::Furniture),
        None,
    );
    let fridge_id = fridge.id;
    doc.asset_instances.push(fridge);

    // 6 stacked base cabinets along the north run (0..860 mm).
    let mut base_cabinet_ids = Vec::new();
    for i in 0..6 {
        let cx = 1300.0 + (i as f64) * 600.0;
        let cab = placeholder_asset(
            level_id,
            &format!("Base Cabinet {}", i + 1),
            [cx, 3800.0],
            [600.0, 600.0],
            860.0,
            0.0,
            Some(AssetRole::Furniture),
            None,
        );
        base_cabinet_ids.push(cab.id);
        doc.asset_instances.push(cab);
    }

    // Continuous countertop spanning all 6 base cabinets (860..900 mm).
    let countertop = placeholder_asset(
        level_id,
        "Quartz Countertop",
        [2800.0, 3790.0],
        [3600.0, 620.0],
        40.0,
        860.0,
        Some(AssetRole::Furniture),
        None,
    );
    let countertop_id = countertop.id;
    doc.asset_instances.push(countertop);

    // Inset kitchen sink and cooktop over base cabinets (860..920 mm).
    let sink = placeholder_asset(
        level_id,
        "Kitchen Sink",
        [1900.0, 3800.0],
        [760.0, 520.0],
        200.0,
        700.0,
        Some(AssetRole::Furniture),
        None,
    );
    let sink_id = sink.id;
    doc.asset_instances.push(sink);

    let cooktop = placeholder_asset(
        level_id,
        "Induction Cooktop",
        [3700.0, 3800.0],
        [600.0, 520.0],
        60.0,
        860.0,
        Some(AssetRole::Furniture),
        None,
    );
    let cooktop_id = cooktop.id;
    doc.asset_instances.push(cooktop);

    // Countertop coffee maker & toaster (900..1180 mm).
    let coffee_maker = placeholder_asset(
        level_id,
        "Coffee Maker",
        [1300.0, 3800.0],
        [280.0, 340.0],
        280.0,
        900.0,
        Some(AssetRole::Furniture),
        None,
    );
    let coffee_maker_id = coffee_maker.id;
    doc.asset_instances.push(coffee_maker);

    let toaster = placeholder_asset(
        level_id,
        "Toaster",
        [2500.0, 3820.0],
        [260.0, 190.0],
        200.0,
        900.0,
        Some(AssetRole::Furniture),
        None,
    );
    doc.asset_instances.push(toaster);

    // 4 upper wall cabinets mounted on north wall (1450..2170 mm) + range hood (1550..2050 mm).
    let mut upper_cabinet_ids = Vec::new();
    for (idx, u) in [0.75, 0.63, 0.51, 0.39].into_iter().enumerate() {
        let upper = placeholder_asset(
            level_id,
            &format!("Upper Wall Cabinet {}", idx + 1),
            [0.0, 0.0],
            [600.0, 350.0],
            720.0,
            1450.0,
            Some(AssetRole::Furniture),
            Some(AssetAttachment::Wall {
                host_wall_id: north_wall_id,
                side: Side::Left,
                u,
                elevation_mm: 1450.0,
                inset_mm: 0.0,
            }),
        );
        upper_cabinet_ids.push(upper.id);
        doc.asset_instances.push(upper);
    }

    let range_hood = placeholder_asset(
        level_id,
        "Range Hood",
        [0.0, 0.0],
        [600.0, 450.0],
        500.0,
        1550.0,
        Some(AssetRole::Furniture),
        Some(AssetAttachment::Wall {
            host_wall_id: north_wall_id,
            side: Side::Left,
            u: 0.28,
            elevation_mm: 1550.0,
            inset_mm: 0.0,
        }),
    );
    let range_hood_id = range_hood.id;
    doc.asset_instances.push(range_hood);

    // Ceiling pendant light near room center (2200..2450 mm).
    let ceiling_lamp = placeholder_asset(
        level_id,
        "Ceiling Pendant",
        [2600.0, 2250.0],
        [380.0, 380.0],
        250.0,
        0.0,
        Some(AssetRole::LampCeiling),
        Some(AssetAttachment::Ceiling {
            drop_mm: 150.0,
            ceiling_height_mm: None,
        }),
    );
    let ceiling_lamp_id = ceiling_lamp.id;
    doc.asset_instances.push(ceiling_lamp);

    // Wall switches and electrical receptacles.
    for u in [0.18, 0.45, 0.72] {
        doc.asset_instances.push(placeholder_asset(
            level_id,
            "Kitchen Receptacle",
            [0.0, 0.0],
            [110.0, 40.0],
            75.0,
            1050.0,
            Some(AssetRole::Receptacle),
            Some(AssetAttachment::Wall {
                host_wall_id: north_wall_id,
                side: Side::Left,
                u,
                elevation_mm: 1050.0,
                inset_mm: 0.0,
            }),
        ));
    }

    // Non-kitchen lounge sofa in south-east area (to verify `kitchen` preset filtering).
    let sofa = placeholder_asset(
        level_id,
        "Lounge Sofa",
        [3600.0, 900.0],
        [2000.0, 900.0],
        820.0,
        0.0,
        Some(AssetRole::Furniture),
        None,
    );
    let sofa_id = sofa.id;
    doc.asset_instances.push(sofa);

    // 30 tiny staging clutter props scattered along countertop & shelf (900..1100 mm).
    let prop_names = [
        ("Coffee Mug", [95.0, 95.0], Some(AssetRole::Decor)),
        ("Spice Jar", [80.0, 80.0], Some(AssetRole::Decor)),
        ("Fruit Bowl", [220.0, 220.0], Some(AssetRole::Decor)),
        ("Ceramic Vase", [140.0, 140.0], Some(AssetRole::Decor)),
        ("Cutting Board", [300.0, 220.0], Some(AssetRole::Furniture)),
        ("Olive Oil Bottle", [90.0, 90.0], None),
    ];
    let mut tiny_prop_ids = Vec::new();
    for i in 0..30 {
        let (name, fp, role) = prop_names[i % prop_names.len()];
        let cx = 1150.0 + ((i % 15) as f64) * 210.0;
        let cy = 3680.0 + ((i / 15) as f64) * 180.0;
        let prop = placeholder_asset(
            level_id,
            &format!("{name} {}", i + 1),
            [cx, cy],
            fp,
            130.0,
            900.0,
            role,
            None,
        );
        tiny_prop_ids.push(prop.id);
        doc.asset_instances.push(prop);
    }

    assert!(
        doc.asset_instances.len() >= 50,
        "expected dense 50+ object kitchen, got {}",
        doc.asset_instances.len()
    );
    assert!(
        doc.validate().is_empty(),
        "dense kitchen fixture must be valid: {:?}",
        doc.validate()
    );

    DenseKitchenFixture {
        doc,
        level_id,
        rug_id,
        base_cabinet_ids,
        countertop_id,
        sink_id,
        cooktop_id,
        fridge_id,
        coffee_maker_id,
        upper_cabinet_ids,
        range_hood_id,
        ceiling_lamp_id,
        bulkhead_id,
        sofa_id,
        tiny_prop_ids,
    }
}

fn write_fixture_plan(doc: &Document, path: &std::path::Path) {
    write_package(
        path,
        &Package {
            manifest: Manifest::default(),
            snapshot: doc.clone(),
            frontier: Default::default(),
            tombstones: Vec::new(),
            snapshot_unknown: Default::default(),
            descriptors: Default::default(),
            batches: Vec::new(),
            assets: Default::default(),
        },
    )
    .expect("writes .domo fixture");
}

#[test]
fn furnished_auto_has_zero_overlapping_labels_dashed_overhead_and_no_tiny_clutter() {
    let f = dense_kitchen();
    let opts = ExportViewOptions {
        preset: Some(PlanViewPreset::Furnished),
        labels: Some(LabelMode::Auto),
        custom_range: None,
    };

    let svg_out = svg::render_level_with_options(&f.doc, f.level_id, &BTreeMap::new(), &opts);
    assert!(
        !LabelPlacer::has_any_overlap(&svg_out.placed_labels),
        "SVG furnished/auto produced overlapping label boxes: {:?}",
        svg_out.placed_labels
    );
    assert!(
        svg_out
            .placed_labels
            .iter()
            .any(|l| l.kind == LabelKind::Room && l.text.contains("Kitchen")),
        "room label must be reserved first"
    );
    assert!(
        svg_out
            .placed_labels
            .iter()
            .any(|l| l.kind == LabelKind::Asset),
        "major furniture/appliances should receive collision-free labels"
    );
    // Countertop overlapping base cabinets must NOT emit a competing countertop label.
    assert!(
        !svg_out
            .placed_labels
            .iter()
            .any(|l| l.entity_id == Some(f.countertop_id)),
        "overlapping countertop label should be suppressed"
    );

    // Overhead items (upper cabinets, range hood, ceiling pendant, bulkhead) render dashed.
    for overhead_id in f.upper_cabinet_ids.iter().copied().chain([
        f.range_hood_id,
        f.ceiling_lamp_id,
        f.bulkhead_id,
    ]) {
        let marker = format!(r#"data-entity="{overhead_id}" data-view-style="dashed-overhead""#);
        assert!(
            svg_out.svg.contains(&marker),
            "overhead entity {overhead_id} must render with dashed-overhead style"
        );
    }
    assert!(svg_out.svg.contains(r#"stroke-dasharray="60 45""#));

    // Tiny staging clutter props are suppressed completely in furnished view.
    for prop_id in &f.tiny_prop_ids {
        assert!(
            !svg_out.svg.contains(&format!(r#"data-entity="{prop_id}""#)),
            "tiny staging prop {prop_id} should be suppressed in furnished preset"
        );
    }

    // Main items, rug, fridge, base cabinets, countertop, sofa are present.
    for kept in [
        f.rug_id,
        f.fridge_id,
        f.base_cabinet_ids[0],
        f.countertop_id,
        f.sink_id,
        f.cooktop_id,
        f.coffee_maker_id,
        f.sofa_id,
    ] {
        assert!(
            svg_out.svg.contains(&format!(r#"data-entity="{kept}""#)),
            "expected entity {kept} in furnished SVG"
        );
    }

    // PNG parity: zero overlapping label boxes in plain furnished/auto and in review mode.
    let png_out =
        png::render_level_with_options(&f.doc, f.level_id, 0.2, &BTreeMap::new(), false, &opts)
            .expect("png furnished renders");
    assert!(
        !LabelPlacer::has_any_overlap(&png_out.placed_labels),
        "PNG furnished/auto produced overlapping label boxes"
    );

    let review_out = png::render_level_review(&f.doc, f.level_id, 0.2, &BTreeMap::new())
        .expect("png review renders");
    assert!(
        !LabelPlacer::has_any_overlap(&review_out.placed_labels),
        "PNG --review produced overlapping label boxes"
    );
}

#[test]
fn overhead_preset_emphasizes_upper_cabinets_ceiling_items_and_bulkheads() {
    let f = dense_kitchen();
    let opts = ExportViewOptions {
        preset: Some(PlanViewPreset::Overhead),
        labels: Some(LabelMode::Auto),
        custom_range: None,
    };

    let svg_out = svg::render_level_with_options(&f.doc, f.level_id, &BTreeMap::new(), &opts);
    assert!(!LabelPlacer::has_any_overlap(&svg_out.placed_labels));

    for upper_id in &f.upper_cabinet_ids {
        assert!(svg_out.svg.contains(&format!(
            r#"data-entity="{upper_id}" data-view-style="emphasized-elevated""#
        )));
    }
    assert!(svg_out.svg.contains(&format!(
        r#"data-entity="{}" data-view-style="emphasized-ceiling""#,
        f.ceiling_lamp_id
    )));
    assert!(svg_out.svg.contains(&format!(
        r#"data-entity="{}" data-view-style="emphasized-ceiling""#,
        f.bulkhead_id
    )));
    // Floor cabinetry/fridge render as dimmed reference outlines and are not labeled.
    assert!(svg_out.svg.contains(&format!(
        r#"data-entity="{}" data-view-style="dimmed-reference""#,
        f.fridge_id
    )));
    assert!(!svg_out
        .placed_labels
        .iter()
        .any(|l| l.entity_id == Some(f.fridge_id)));
    // Tiny props and rug are hidden in overhead view.
    assert!(!svg_out
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.rug_id)));
    assert!(!svg_out
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.tiny_prop_ids[0])));

    let png_overhead =
        png::render_level_with_options(&f.doc, f.level_id, 0.15, &BTreeMap::new(), false, &opts)
            .expect("overhead png");
    let png_furnished = png::render_level_with_options(
        &f.doc,
        f.level_id,
        0.15,
        &BTreeMap::new(),
        false,
        &ExportViewOptions {
            preset: Some(PlanViewPreset::Furnished),
            labels: Some(LabelMode::Auto),
            custom_range: None,
        },
    )
    .expect("furnished png");
    assert_ne!(png_overhead.png, png_furnished.png);
    assert!(!LabelPlacer::has_any_overlap(&png_overhead.placed_labels));
}

#[test]
fn architecture_preset_omits_all_furniture_and_props() {
    let f = dense_kitchen();
    let opts = ExportViewOptions {
        preset: Some(PlanViewPreset::Architecture),
        labels: Some(LabelMode::Auto),
        custom_range: None,
    };

    let svg_out = svg::render_level_with_options(&f.doc, f.level_id, &BTreeMap::new(), &opts);
    for inst in &f.doc.asset_instances {
        assert!(
            !svg_out
                .svg
                .contains(&format!(r#"data-entity="{}""#, inst.id)),
            "architecture view must omit asset {}",
            inst.id
        );
    }
    // Structural bulkhead and room label remain.
    assert!(svg_out
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.bulkhead_id)));
    assert!(svg_out
        .placed_labels
        .iter()
        .all(|l| l.kind != LabelKind::Asset));

    let png_arch =
        png::render_level_with_options(&f.doc, f.level_id, 0.15, &BTreeMap::new(), false, &opts)
            .expect("arch png");
    let png_furnished = png::render_level_with_options(
        &f.doc,
        f.level_id,
        0.15,
        &BTreeMap::new(),
        false,
        &ExportViewOptions {
            preset: Some(PlanViewPreset::Furnished),
            labels: Some(LabelMode::Auto),
            custom_range: None,
        },
    )
    .expect("furnished png");
    assert_ne!(png_arch.png, png_furnished.png);
}

#[test]
fn kitchen_detailed_custom_and_label_modes_behave_deterministically() {
    let f = dense_kitchen();

    // Kitchen preset: includes cabinetry/appliances/countertop, hides sofa/rug/tiny props,
    // suppresses competing countertop label and buried base-cabinet labels under sink/cooktop.
    let kitchen_svg = svg::render_level_with_options(
        &f.doc,
        f.level_id,
        &BTreeMap::new(),
        &ExportViewOptions {
            preset: Some(PlanViewPreset::Kitchen),
            labels: Some(LabelMode::Auto),
            custom_range: None,
        },
    );
    assert!(!LabelPlacer::has_any_overlap(&kitchen_svg.placed_labels));
    assert!(kitchen_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.fridge_id)));
    assert!(kitchen_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.base_cabinet_ids[0])));
    assert!(!kitchen_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.sofa_id)));
    assert!(!kitchen_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.rug_id)));
    assert!(!kitchen_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.tiny_prop_ids[0])));
    assert!(!kitchen_svg
        .placed_labels
        .iter()
        .any(|l| l.entity_id == Some(f.countertop_id)));

    // Detailed preset includes tiny staging props that furnished hid.
    let detailed_svg = svg::render_level_with_options(
        &f.doc,
        f.level_id,
        &BTreeMap::new(),
        &ExportViewOptions {
            preset: Some(PlanViewPreset::Detailed),
            labels: Some(LabelMode::Auto),
            custom_range: None,
        },
    );
    assert!(!LabelPlacer::has_any_overlap(&detailed_svg.placed_labels));
    assert!(detailed_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.tiny_prop_ids[0])));

    // Labels=none removes all placed labels.
    let no_labels_svg = svg::render_level_with_options(
        &f.doc,
        f.level_id,
        &BTreeMap::new(),
        &ExportViewOptions {
            preset: Some(PlanViewPreset::Furnished),
            labels: Some(LabelMode::None),
            custom_range: None,
        },
    );
    assert!(no_labels_svg.placed_labels.is_empty());
    assert!(!no_labels_svg.svg.contains("data-label-kind="));

    // Labels=all emits labels without collision rejection (more labels than auto in dense plan).
    let all_labels_svg = svg::render_level_with_options(
        &f.doc,
        f.level_id,
        &BTreeMap::new(),
        &ExportViewOptions {
            preset: Some(PlanViewPreset::Detailed),
            labels: Some(LabelMode::All),
            custom_range: None,
        },
    );
    assert!(all_labels_svg.placed_labels.len() > detailed_svg.placed_labels.len());

    // Custom cut-plane 1200..2100 mm includes upper wall cabinets & range hood,
    // excludes base cabinets (0..860), countertop (860..900), and bulkhead (2200..2600).
    let custom_svg = svg::render_level_with_options(
        &f.doc,
        f.level_id,
        &BTreeMap::new(),
        &ExportViewOptions {
            preset: Some(PlanViewPreset::Custom),
            labels: Some(LabelMode::Auto),
            custom_range: Some(ElevationRange::ELEVATED_BAND),
        },
    );
    assert!(custom_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.upper_cabinet_ids[0])));
    assert!(custom_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.range_hood_id)));
    assert!(!custom_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.base_cabinet_ids[0])));
    assert!(!custom_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.countertop_id)));
    assert!(!custom_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.bulkhead_id)));
    assert!(!custom_svg
        .svg
        .contains(&format!(r#"data-entity="{}""#, f.ceiling_lamp_id)));
}

#[test]
fn cli_export_svg_and_png_flags_and_legacy_default_parity() {
    let f = dense_kitchen();
    let dir = tempfile::tempdir().unwrap();
    let plan_path = dir.path().join("kitchen.domo");
    write_fixture_plan(&f.doc, &plan_path);

    let bin = env!("CARGO_BIN_EXE_domowik");
    let run = |args: &[&str]| Command::new(bin).args(args).output().expect("runs domowik");

    let svg_legacy = dir.path().join("legacy.svg");
    let svg_furnished_a = dir.path().join("furnished-a.svg");
    let svg_furnished_b = dir.path().join("furnished-b.svg");
    let svg_arch = dir.path().join("arch.svg");
    let png_furnished = dir.path().join("furnished.png");
    let png_overhead = dir.path().join("overhead.png");

    assert!(run(&[
        "export-svg",
        plan_path.to_str().unwrap(),
        svg_legacy.to_str().unwrap(),
    ])
    .status
    .success());
    assert!(run(&[
        "export-svg",
        plan_path.to_str().unwrap(),
        svg_furnished_a.to_str().unwrap(),
        "--view",
        "furnished",
        "--labels",
        "auto",
    ])
    .status
    .success());
    assert!(run(&[
        "export-svg",
        plan_path.to_str().unwrap(),
        svg_furnished_b.to_str().unwrap(),
        "--view",
        "furnished",
        "--labels",
        "auto",
    ])
    .status
    .success());
    assert!(run(&[
        "export-svg",
        plan_path.to_str().unwrap(),
        svg_arch.to_str().unwrap(),
        "--view",
        "architecture",
        "--labels",
        "none",
    ])
    .status
    .success());
    assert!(run(&[
        "export-png",
        plan_path.to_str().unwrap(),
        png_furnished.to_str().unwrap(),
        "--view",
        "furnished",
        "--labels",
        "auto",
    ])
    .status
    .success());
    assert!(run(&[
        "export-png",
        plan_path.to_str().unwrap(),
        png_overhead.to_str().unwrap(),
        "--view",
        "overhead",
        "--labels",
        "auto",
    ])
    .status
    .success());

    // Deterministic output across repeated CLI runs.
    let fa = std::fs::read_to_string(&svg_furnished_a).unwrap();
    let fb = std::fs::read_to_string(&svg_furnished_b).unwrap();
    assert_eq!(fa, fb);
    assert!(fa.contains(r#"data-view-preset="furnished""#));
    assert!(fa.contains(r#"stroke-dasharray="60 45""#));

    // Legacy plain SVG keeps exact legacy header without preset attributes.
    let leg = std::fs::read_to_string(&svg_legacy).unwrap();
    assert!(!leg.contains("data-view-preset="));
    assert_eq!(
        leg,
        svg::render_level(&f.doc, f.level_id),
        "omitting --view/--labels must preserve legacy SVG output verbatim"
    );

    // Architecture + labels=none omits all furniture and labels.
    let arch = std::fs::read_to_string(&svg_arch).unwrap();
    assert!(!arch.contains(&format!(r#"data-entity="{}""#, f.fridge_id)));
    assert!(!arch.contains("data-label-kind="));

    // PNG presets produce valid distinct PNGs.
    let pf = std::fs::read(&png_furnished).unwrap();
    let po = std::fs::read(&png_overhead).unwrap();
    assert_eq!(&pf[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&po[..8], b"\x89PNG\r\n\x1a\n");
    assert_ne!(pf, po);

    // Invalid elevation combination exits with usage code 2.
    let bad = run(&[
        "export-svg",
        plan_path.to_str().unwrap(),
        dir.path().join("bad.svg").to_str().unwrap(),
        "--view",
        "architecture",
        "--min-elevation",
        "1200",
    ]);
    assert_eq!(bad.status.code(), Some(2));
}
