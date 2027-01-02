use domowik_format::finishes::{
    FloorFinishZone, SurfaceFinishPattern, SurfaceFinishSpec, WallFinishRegion,
    FLOOR_FINISH_ZONES_FIELD, WALL_FINISH_REGIONS_FIELD,
};
use domowik_format::{
    AssetInstance, AssetRole, AssetSource, Document, HostedOpening, InstanceTransform, Opening,
    OpeningHost, Point, RectFootprint, RoomRecord, Side, SupportAttachment, SupportSurface, Wall,
};
use domowik_scene::{
    apply_incremental_poses, build_indexed, build_with_floors_options_overrides_and_origin,
    classify_document_diff_with_origin, BuildOptions, CONTACT_SHADOW_LIFT_M, CONTACT_SHADOW_MESH,
    VERTEX_FLOATS, WALL_FINISH_OFFSET_MM,
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn rectangular_room_doc(width_mm: f64, depth_mm: f64) -> (Document, Uuid, [Uuid; 4]) {
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    let pts = [
        Point::new(0.0, 0.0),
        Point::new(width_mm, 0.0),
        Point::new(width_mm, depth_mm),
        Point::new(0.0, depth_mm),
    ];
    let mut wall_ids = [Uuid::nil(); 4];
    for i in 0..4 {
        let w = Wall::new(level_id, pts[i], pts[(i + 1) % 4], 200.0, 2700.0);
        wall_ids[i] = w.id;
        doc.walls.push(w);
    }
    (doc, level_id, wall_ids)
}

fn upward_mesh_area_m2(vertices: &[f32]) -> f64 {
    let mut area = 0.0;
    for tri in vertices.as_chunks::<{ VERTEX_FLOATS * 3 }>().0 {
        let n0y = tri[4];
        if n0y <= 0.9 {
            continue;
        }
        let a = [f64::from(tri[0]), f64::from(tri[1]), f64::from(tri[2])];
        let b = [f64::from(tri[10]), f64::from(tri[11]), f64::from(tri[12])];
        let c = [f64::from(tri[20]), f64::from(tri[21]), f64::from(tri[22])];
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cross = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        area += 0.5 * (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    }
    area
}

#[test]
fn disjoint_floor_finish_zones_emit_non_overlapping_meshes_with_plan_space_uvs() {
    // 6 m x 4 m open-plan room (interior spans [100..5900] x [100..3900] = 5.8 x 3.8 = 22.04 m²).
    let (mut doc, level_id, _) = rectangular_room_doc(6000.0, 4000.0);
    let mut room = RoomRecord::new(Uuid::now_v7(), level_id, Point::new(3000.0, 2000.0));
    room.floor_style_ref = Some("wood-walnut".to_owned());

    // Kitchen ceramic tile zone on the west half (x in [0, 3000], y in [0, 4000])
    // intentionally extending past the interior wall face to verify exact room clipping.
    let tile_spec = SurfaceFinishSpec {
        pattern: SurfaceFinishPattern::CeramicTile,
        base_color: "#DCD8CE".to_owned(),
        module_mm: Some([600.0, 600.0]),
        grout_mm: Some(3.0),
        grout_color: Some("#B8B4AA".to_owned()),
        rotation_deg: 45.0,
        roughness: Some(0.32),
        seed: 7,
        palette: Vec::new(),
    };
    let kitchen_zone = FloorFinishZone::new(
        vec![[0.0, 0.0], [3000.0, 0.0], [3000.0, 4000.0], [0.0, 4000.0]],
        tile_spec,
    );
    let zone_id = kitchen_zone.id;
    room.unknown.insert(
        FLOOR_FINISH_ZONES_FIELD.to_owned(),
        serde_json::to_value(vec![kitchen_zone]).unwrap(),
    );
    doc.room_records.push(room);

    // Add a 1 m x 1 m floor opening inside the dining remainder (x in [4000, 5000], y in [1500, 2500]).
    doc.hosted_openings.push(HostedOpening {
        id: Uuid::now_v7(),
        host: OpeningHost::LevelFloor(level_id),
        name: "Stairwell".to_owned(),
        footprint: RectFootprint {
            start_mm: [4000.0, 2000.0],
            end_mm: [5000.0, 2000.0],
            width_mm: 1000.0,
        },
        unknown: Default::default(),
    });

    let scene = domowik_scene::build(&doc, &[level_id], &BTreeSet::new(), &BTreeMap::new())
        .expect("scene builds cleanly");

    // Must emit explicit finish meshes (NOT legacy geometry:floor:<level>:0).
    let zone_key = scene
        .meshes
        .keys()
        .find(|k| k.contains(&format!(":zone:{zone_id}")))
        .expect("kitchen zone finish mesh present")
        .clone();
    let base_key = scene
        .meshes
        .keys()
        .find(|k| k.starts_with("geometry:finish:floor:") && k.contains(":base"))
        .expect("walnut dining remainder finish mesh present")
        .clone();
    assert!(
        !scene
            .meshes
            .keys()
            .any(|k| k.starts_with("geometry:floor:")),
        "zone-partitioned room must not emit overlapping legacy floor slab"
    );

    // Verify explicit procedural finish metadata (no -2/-3 sentinel overloading).
    let zone_finish = scene
        .finishes
        .get(&zone_key)
        .expect("zone carries explicit finish metadata");
    assert_eq!(zone_finish.pattern, SurfaceFinishPattern::CeramicTile);
    assert_eq!(zone_finish.module_m, [0.60, 0.60]);
    assert!((zone_finish.grout_m - 0.003).abs() < 1e-6);
    assert!((zone_finish.rotation_rad - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
    assert!((zone_finish.roughness - 0.32).abs() < 1e-5);
    assert_eq!(zone_finish.seed, 7);
    assert!(zone_finish.floor_top_only);

    let base_finish = scene
        .finishes
        .get(&base_key)
        .expect("dining remainder carries resolved wood-walnut finish metadata");
    assert_eq!(base_finish.pattern, SurfaceFinishPattern::WoodPlank);
    assert_eq!(base_finish.module_m, [1.20, 0.18]);
    assert!(base_finish.floor_top_only);

    // Exact disjoint area conservation:
    // Interior room = 5.8 * 3.8 = 22.04 m²
    // Kitchen zone (x in [100, 3000], y in [100, 3900]) = 2.9 * 3.8 = 11.02 m²
    // Dining remainder minus 1.0 m² floor cut = 2.9 * 3.8 - 1.0 = 10.02 m²
    let zone_area = upward_mesh_area_m2(&scene.meshes[&zone_key]);
    let base_area = upward_mesh_area_m2(&scene.meshes[&base_key]);
    assert!(
        (zone_area - 11.02).abs() < 1e-3,
        "expected clipped kitchen zone area 11.02 m², got {zone_area}"
    );
    assert!(
        (base_area - 10.02).abs() < 1e-3,
        "expected dining remainder minus opening 10.02 m², got {base_area}"
    );

    // Verify plan-space XZ UVs in metres match mesh coordinates (`u = x, v = -z`).
    let first_vert = &scene.meshes[&zone_key][0..3];
    let uv = zone_finish.uv_at([first_vert[0], first_vert[1], first_vert[2]]);
    assert!((uv[0] - first_vert[0]).abs() < 1e-6);
    assert!((uv[1] + first_vert[2]).abs() < 1e-6);
}

#[test]
fn wall_finish_regions_subtract_openings_offset_along_face_normal_and_use_wall_local_uvs() {
    let (mut doc, level_id, wall_ids) = rectangular_room_doc(6000.0, 4000.0);
    let south_wall_id = wall_ids[0]; // (0,0) -> (6000,0), Left normal = (0, +1) plan = (0, 0, -1) world.

    // Window centered at u = 0.5 (x in [2400, 3600]), sill 1000..2000 mm.
    let window = Opening::window(south_wall_id, 0.5, 1200.0, 1000.0, 1000.0, 200.0);
    doc.openings.push(window);

    // Backsplash spanning s in [1000, 5000] mm, z in [860, 1500] mm on Left face.
    // Overlaps the window across [2400, 3600] x [1000, 1500] (1.2 m * 0.5 m = 0.6 m² cut!).
    let mosaic_spec = SurfaceFinishSpec {
        pattern: SurfaceFinishPattern::MosaicLinear,
        base_color: "#E8E4DC".to_owned(),
        module_mm: Some([150.0, 50.0]),
        grout_mm: Some(2.0),
        grout_color: Some("#C5C0B6".to_owned()),
        rotation_deg: 0.0,
        roughness: Some(0.26),
        seed: 42,
        palette: vec!["#DDD8CE".to_owned()],
    };
    let region = WallFinishRegion::new(Side::Left, 1000.0, 5000.0, 860.0, 1500.0, mosaic_spec);
    let region_id = region.id;
    doc.walls[0].unknown.insert(
        WALL_FINISH_REGIONS_FIELD.to_owned(),
        serde_json::to_value(vec![region]).unwrap(),
    );

    let scene = domowik_scene::build(&doc, &[level_id], &BTreeSet::new(), &BTreeMap::new())
        .expect("scene with wall finish region builds cleanly");

    let mesh_key = format!("geometry:finish:wall:{south_wall_id}:{region_id}");
    let node_id = format!("wall:{south_wall_id}:finish:{region_id}");
    let verts = scene
        .meshes
        .get(&mesh_key)
        .expect("wall finish region mesh emitted");
    let finish = scene
        .finishes
        .get(&mesh_key)
        .expect("wall finish region carries explicit SurfaceFinishData");
    assert_eq!(finish.pattern, SurfaceFinishPattern::MosaicLinear);
    assert_eq!(finish.module_m, [0.15, 0.05]);
    assert!(!finish.floor_top_only);
    assert!(finish.secondary_color.is_some());

    // Node maps to the host wall for picking and selection highlighting.
    assert!(scene.nodes.iter().any(|n| n.id == node_id));
    assert_eq!(
        domowik_scene::pick::node_entity(&node_id),
        Some((domowik_scene::pick::EntityKind::Wall, south_wall_id))
    );

    // Every vertex must sit at wall_half + 0.5 mm along Left normal (+Y plan = -Z world).
    let expected_plan_y_mm = 100.0 + WALL_FINISH_OFFSET_MM;
    let expected_world_z = -(expected_plan_y_mm - scene.origin_mm[1]) / 1000.0;
    let mut total_area_m2 = 0.0;
    let mut min_u = f32::INFINITY;
    let mut max_u = f32::NEG_INFINITY;
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;

    for tri in verts.as_chunks::<{ VERTEX_FLOATS * 3 }>().0 {
        let mut p = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            let v = &tri[i * VERTEX_FLOATS..(i + 1) * VERTEX_FLOATS];
            p[i] = [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])];
            assert!(
                (p[i][2] - expected_world_z).abs() < 1e-5,
                "vertex Z {} must equal offset wall face {}",
                p[i][2],
                expected_world_z
            );
            // Outward normal for Left face of +X wall is (0, 0, -1).
            assert!((v[3]).abs() < 1e-5);
            assert!((v[4]).abs() < 1e-5);
            assert!((v[5] + 1.0).abs() < 1e-5);
            let uv = finish.uv_at([v[0], v[1], v[2]]);
            min_u = min_u.min(uv[0]);
            max_u = max_u.max(uv[0]);
            min_v = min_v.min(uv[1]);
            max_v = max_v.max(uv[1]);
        }
        // Verify triangle winding matches outward normal (0, 0, -1) and area.
        let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let cross = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        assert!(
            cross[2] < 0.0,
            "quad winding must point along Left normal -Z"
        );
        total_area_m2 +=
            0.5 * (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    }

    // Region gross = 4.0 * 0.64 = 2.56 m²; window overlap = 1.2 * 0.50 = 0.60 m² -> net 1.96 m².
    assert!(
        (total_area_m2 - 1.96).abs() < 1e-3,
        "expected opening-subtracted wall finish area 1.96 m², got {total_area_m2}"
    );
    // Wall-local UVs span [1.0, 5.0] m horizontally and [0.86, 1.50] m vertically.
    assert!((min_u - 1.0).abs() < 1e-4 && (max_u - 5.0).abs() < 1e-4);
    assert!((min_v - 0.86).abs() < 1e-4 && (max_v - 1.50).abs() < 1e-4);
}

#[test]
fn supported_by_and_elevated_countertop_assets_emit_contact_shadows_on_host_top_surface() {
    let mut doc = Document::with_ground_floor();
    doc.levels[0].elevation_mm = 3000.0; // Upper storey at +3.0 m.
    let level_id = doc.levels[0].id;

    // Countertop: 1800 x 600 x 900 mm resting on level floor (top at 3.90 m).
    let countertop = AssetInstance {
        id: Uuid::now_v7(),
        level_id,
        source: AssetSource::Placeholder,
        transform: InstanceTransform {
            translation_mm: [2000.0, 2000.0],
            scale_uniform: 1.0,
            rotation_deg: 0.0,
            unknown: Default::default(),
        },
        display_name: Some("Kitchen Countertop".into()),
        attachment: None,
        role: Some(AssetRole::Furniture),
        unknown: serde_json::Map::from_iter([
            (
                "editorFootprintMm".into(),
                serde_json::json!([1800.0, 600.0]),
            ),
            ("editorHeightMm".into(), serde_json::json!(900.0)),
        ]),
    };
    let countertop_id = countertop.id;

    // Coffee maker explicitly attached via `supportedBy` on top of countertop (elevation 900 mm).
    let mut coffee_maker = AssetInstance {
        id: Uuid::now_v7(),
        level_id,
        source: AssetSource::Placeholder,
        transform: InstanceTransform {
            translation_mm: [1700.0, 2000.0],
            scale_uniform: 1.0,
            rotation_deg: 0.0,
            unknown: Default::default(),
        },
        display_name: Some("Coffee Maker".into()),
        attachment: None,
        role: Some(AssetRole::Furniture),
        unknown: serde_json::Map::from_iter([
            (
                "editorFootprintMm".into(),
                serde_json::json!([240.0, 300.0]),
            ),
            ("editorHeightMm".into(), serde_json::json!(340.0)),
            ("editorElevationMm".into(), serde_json::json!(900.0)),
        ]),
    };
    coffee_maker.set_support_attachment(Some(SupportAttachment {
        host_asset_id: countertop_id,
        surface: SupportSurface::Top,
        local_position_mm: [-300.0, 0.0],
        clearance_mm: 0.0,
        local_rotation_deg: 0.0,
    }));
    let coffee_id = coffee_maker.id;

    // Fruit bowl resting manually on the countertop (no supportedBy, elevated at 900 mm).
    let bowl = AssetInstance {
        id: Uuid::now_v7(),
        level_id,
        source: AssetSource::Placeholder,
        transform: InstanceTransform {
            translation_mm: [2350.0, 2000.0],
            scale_uniform: 1.0,
            rotation_deg: 0.0,
            unknown: Default::default(),
        },
        display_name: Some("Fruit Bowl".into()),
        attachment: None,
        role: Some(AssetRole::Decor),
        unknown: serde_json::Map::from_iter([
            (
                "editorFootprintMm".into(),
                serde_json::json!([220.0, 220.0]),
            ),
            ("editorHeightMm".into(), serde_json::json!(110.0)),
            ("editorElevationMm".into(), serde_json::json!(900.0)),
        ]),
    };
    let bowl_id = bowl.id;

    // Floating object in midair (no host beneath) must NOT get a contact shadow.
    let floating = AssetInstance {
        id: Uuid::now_v7(),
        level_id,
        source: AssetSource::Placeholder,
        transform: InstanceTransform {
            translation_mm: [5000.0, 5000.0],
            scale_uniform: 1.0,
            rotation_deg: 0.0,
            unknown: Default::default(),
        },
        display_name: Some("Floating Prop".into()),
        attachment: None,
        role: Some(AssetRole::Decor),
        unknown: serde_json::Map::from_iter([
            (
                "editorFootprintMm".into(),
                serde_json::json!([200.0, 200.0]),
            ),
            ("editorHeightMm".into(), serde_json::json!(200.0)),
            ("editorElevationMm".into(), serde_json::json!(1500.0)),
        ]),
    };
    let floating_id = floating.id;

    doc.asset_instances
        .extend([countertop, coffee_maker, bowl, floating]);

    let floors = BTreeMap::from([(level_id, Vec::new())]);
    let (mut scene, mut index) = build_indexed(
        &doc,
        &[level_id],
        &BTreeSet::new(),
        &BTreeMap::new(),
        &floors,
        BuildOptions::default(),
        &BTreeMap::new(),
        None,
    )
    .expect("indexed scene builds cleanly");

    let shadow_y = |s: &domowik_scene::Scene, id: Uuid| -> Option<f64> {
        s.nodes
            .iter()
            .find(|n| n.id == format!("shadow:{id}") && n.mesh == CONTACT_SHADOW_MESH)
            .map(|n| f64::from(n.matrix[13]))
    };

    // Countertop rests on floor (3.0 m -> shadow at 3.0015 m).
    let ct_shadow = shadow_y(&scene, countertop_id).expect("countertop has floor shadow");
    assert!(
        (ct_shadow - (3.0 + CONTACT_SHADOW_LIFT_M)).abs() < 1e-5,
        "countertop shadow Y={ct_shadow}"
    );

    // Coffee maker (supportedBy countertop) emits shadow on countertop top (3.9015 m), NEVER on floor!
    let coffee_shadow = shadow_y(&scene, coffee_id)
        .expect("supportedBy coffee maker emits elevated contact shadow");
    assert!(
        (coffee_shadow - (3.90 + CONTACT_SHADOW_LIFT_M)).abs() < 1e-5,
        "expected coffee maker shadow at host top 3.9015 m, got {coffee_shadow}"
    );

    // Manually elevated bowl on countertop emits shadow on countertop top (3.9015 m).
    let bowl_shadow =
        shadow_y(&scene, bowl_id).expect("manually elevated bowl on countertop emits shadow");
    assert!(
        (bowl_shadow - (3.90 + CONTACT_SHADOW_LIFT_M)).abs() < 1e-5,
        "expected bowl shadow at host top 3.9015 m, got {bowl_shadow}"
    );

    // Floating prop with no host beneath emits NO contact shadow.
    assert!(shadow_y(&scene, floating_id).is_none());

    // Incremental pose move of countertop + supported coffee maker keeps elevated shadow bit-exact!
    let mut moved = doc.clone();
    moved.asset_instances[0].transform.translation_mm = [2400.0, 2200.0];
    moved.asset_instances[1].transform.translation_mm = [2100.0, 2200.0];
    moved.asset_instances[2].transform.translation_mm = [2750.0, 2200.0];
    let stable_origin = scene.origin_mm;
    let cs =
        classify_document_diff_with_origin(&doc, &moved, Some(&[level_id]), Some(stable_origin));
    assert!(cs.can_apply_incremental_poses());
    apply_incremental_poses(&moved, &[level_id], &cs, &mut scene, &mut index)
        .expect("incremental update preserves elevated contact shadows");

    let full = build_with_floors_options_overrides_and_origin(
        &moved,
        &[level_id],
        &BTreeSet::new(),
        &BTreeMap::new(),
        &floors,
        BuildOptions::default(),
        &BTreeMap::new(),
        Some(stable_origin),
    )
    .unwrap();
    assert_eq!(shadow_y(&scene, coffee_id), shadow_y(&full, coffee_id));
    assert!((shadow_y(&scene, coffee_id).unwrap() - (3.90 + CONTACT_SHADOW_LIFT_M)).abs() < 1e-5);
}
