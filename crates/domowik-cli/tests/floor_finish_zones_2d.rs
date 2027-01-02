use domowik_cli::view_preset::{ExportViewOptions, PlanViewPreset};
use domowik_cli::{png, svg};
use domowik_format::finishes::{
    FloorFinishZone, SurfaceFinishPattern, SurfaceFinishSpec, FLOOR_FINISH_ZONES_FIELD,
};
use domowik_format::{
    Document, HostedOpening, OpeningHost, Point, RectFootprint, RoomRecord, Wall,
};
use std::collections::BTreeMap;
use uuid::Uuid;

fn open_plan_multi_finish_doc() -> (Document, Uuid, Uuid) {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let pts = [
        Point::new(0.0, 0.0),
        Point::new(6000.0, 0.0),
        Point::new(6000.0, 4000.0),
        Point::new(0.0, 4000.0),
    ];
    for i in 0..4 {
        doc.walls
            .push(Wall::new(level_id, pts[i], pts[(i + 1) % 4], 200.0, 2600.0));
    }

    // One continuous room: walnut wood base + slate ceramic tile kitchen zone on the west half.
    let mut room = RoomRecord::new(Uuid::now_v7(), level_id, Point::new(3000.0, 2000.0));
    room.name = Some("Kitchen & Dining".to_owned());
    room.floor_style_ref = Some("wood-walnut".to_owned());

    let kitchen_tile = SurfaceFinishSpec {
        pattern: SurfaceFinishPattern::CeramicTile,
        base_color: "#4B6B8A".to_owned(), // distinct cool slate blue for clear 2D verification
        module_mm: Some([600.0, 600.0]),
        grout_mm: Some(3.0),
        grout_color: Some("#334B61".to_owned()),
        rotation_deg: 0.0,
        roughness: Some(0.35),
        seed: 0,
        palette: Vec::new(),
    };
    let zone = FloorFinishZone::new(
        vec![[0.0, 0.0], [3000.0, 0.0], [3000.0, 4000.0], [0.0, 4000.0]],
        kitchen_tile,
    );
    let zone_id = zone.id;
    room.unknown.insert(
        FLOOR_FINISH_ZONES_FIELD.to_owned(),
        serde_json::to_value(vec![zone]).unwrap(),
    );
    doc.room_records.push(room);

    // Add a 1 m x 1 m floor opening on the east dining half to verify opening subtraction.
    doc.hosted_openings.push(HostedOpening {
        id: Uuid::now_v7(),
        host: OpeningHost::LevelFloor(level_id),
        name: "Stairwell".to_owned(),
        footprint: RectFootprint {
            start_mm: [4200.0, 2000.0],
            end_mm: [5200.0, 2000.0],
            width_mm: 1000.0,
        },
        unknown: Default::default(),
    });

    (doc, level_id, zone_id)
}

#[test]
fn svg_and_png_render_clipped_multi_zone_floor_finishes_in_single_room() {
    let (doc, level_id, zone_id) = open_plan_multi_finish_doc();
    let assets = BTreeMap::new();

    // Expected blended tints (25% color with 75% white):
    // Kitchen tile #4B6B8A (75, 107, 138) -> (210, 218, 226) -> #d2dae2
    // Walnut base  #7C583B (124, 88, 59)  -> (222, 213, 206) -> #ded5ce
    let expected_zone_hex = "#d2dae2";
    let expected_base_hex = "#ded5ce";

    // 1. Default plain SVG + Furnished preset SVG both emit the clipped zone & remainder.
    let plain_svg = svg::render_level(&doc, level_id);
    assert!(
        plain_svg.contains(&format!(r#"data-floor-zone="{zone_id}""#)),
        "plain SVG must tag clipped floor finish zone"
    );
    assert!(plain_svg.contains(&format!(r#"fill="{expected_zone_hex}""#)));
    assert!(plain_svg.contains(&format!(r#"fill="{expected_base_hex}""#)));

    let furnished_opts = ExportViewOptions {
        preset: Some(PlanViewPreset::Furnished),
        ..Default::default()
    };
    let furnished_svg = svg::render_level_with_options(&doc, level_id, &assets, &furnished_opts);
    assert!(furnished_svg
        .svg
        .contains(&format!(r#"data-floor-zone="{zone_id}""#)));
    assert!(furnished_svg
        .svg
        .contains(&format!(r#"fill="{expected_zone_hex}""#)));
    assert!(furnished_svg
        .svg
        .contains(&format!(r#"fill="{expected_base_hex}""#)));

    // Architecture preset keeps clean white technical floors without zone fills.
    let arch_opts = ExportViewOptions {
        preset: Some(PlanViewPreset::Architecture),
        ..Default::default()
    };
    let arch_svg = svg::render_level_with_options(&doc, level_id, &assets, &arch_opts);
    assert!(!arch_svg.svg.contains("data-floor-zone="));
    assert!(!arch_svg
        .svg
        .contains(&format!(r#"fill="{expected_zone_hex}""#)));

    // 2. PNG raster (both default and Furnished preset) renders distinct pixel
    //    colours for the kitchen tile zone, walnut dining remainder, and floor cut.
    for raster in [
        png::render_level(&doc, level_id, 0.05).expect("plain PNG renders"),
        png::render_level_with_options(&doc, level_id, 0.05, &assets, false, &furnished_opts)
            .expect("furnished PNG renders"),
    ] {
        let pixmap = tiny_skia::Pixmap::decode_png(&raster.png).expect("valid PNG");
        let sample_plan = |x_mm: f64, y_mm: f64| -> [u8; 3] {
            let px = ((x_mm - raster.origin_mm[0]) * raster.scale).round() as u32;
            let py = ((raster.origin_mm[1] - y_mm) * raster.scale).round() as u32;
            let idx = ((py * pixmap.width() + px) * 4) as usize;
            [
                pixmap.data()[idx],
                pixmap.data()[idx + 1],
                pixmap.data()[idx + 2],
            ]
        };
        // Kitchen zone interior (x=1500, y=1000) -> cool slate tint (210, 218, 226)
        let kitchen_px = sample_plan(1500.0, 1000.0);
        // Dining remainder interior (x=4000, y=1000) -> warm walnut tint (222, 213, 206)
        let dining_px = sample_plan(4000.0, 1000.0);
        // Inside floor opening (x=4700, y=2000) -> background colour (247, 246, 243)
        let opening_px = sample_plan(4700.0, 2000.0);

        assert_eq!(kitchen_px, [210, 218, 226], "kitchen zone pixel mismatch");
        assert_eq!(dining_px, [222, 213, 206], "dining base pixel mismatch");
        assert_eq!(opening_px, [247, 246, 243], "floor opening must remain cut");
        assert_ne!(kitchen_px, dining_px);
    }
}
