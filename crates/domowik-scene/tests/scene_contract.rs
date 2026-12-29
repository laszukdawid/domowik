use domowik_format::{AssetInstance, Document, InstanceTransform, Level, Point, Wall};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[test]
fn door_style_changes_only_leaf_finish_and_preserves_frames_geometry_and_picking() {
    use domowik_format::{Opening, OpeningMechanism};
    let mut doc = Document::with_ground_floor();
    let level = doc.levels[0].id;
    let wall = Wall::new(
        level,
        Point::new(0., 0.),
        Point::new(6000., 0.),
        200.,
        3000.,
    );
    let door = Opening::door(wall.id, 0.5, 900., 2100., 200.);
    let id = format!("door:{}", door.id);
    doc.walls.push(wall);
    doc.openings.push(door);
    for mechanism in [
        OpeningMechanism::DoorHinged,
        OpeningMechanism::DoorSliding,
        OpeningMechanism::DoorGarage,
    ] {
        doc.openings[0].mechanism = Some(mechanism);
        doc.openings[0].unknown.clear();
        let before =
            domowik_scene::build(&doc, &[level], &BTreeSet::new(), &BTreeMap::new()).unwrap();
        doc.openings[0]
            .unknown
            .insert("doorStyle".into(), serde_json::json!("glass"));
        doc.openings[0]
            .unknown
            .insert("color".into(), serde_json::json!("#DCC8B4"));
        for ghosted in [false, true] {
            let ghost = if ghosted {
                BTreeSet::from([level])
            } else {
                BTreeSet::new()
            };
            let after = domowik_scene::build(&doc, &[level], &ghost, &BTreeMap::new()).unwrap();
            assert_eq!(before.meshes, after.meshes);
            for (old, new) in before.nodes.iter().zip(&after.nodes) {
                assert_eq!(old.id, new.id);
                assert_eq!(old.matrix, new.matrix);
                assert_eq!(old.normal_matrix, new.normal_matrix);
                assert_eq!(old.mesh, new.mesh);
                if new.id == id {
                    assert!(new.transparent);
                    assert_eq!(&new.color[..3], &[220. / 255., 200. / 255., 180. / 255.]);
                    assert!((new.color[3] - if ghosted { 0.075 } else { 0.25 }).abs() < 1e-6);
                    assert_eq!(
                        domowik_scene::pick::node_entity(&new.id),
                        domowik_scene::pick::node_entity(&old.id)
                    );
                    // Shoot through the leaf's local centre along its normal:
                    // opacity changes must not make the door unselectable.
                    let m = new.matrix.map(f64::from);
                    let origin = [
                        m[12] + m[8] * 50.,
                        m[13] + m[5] * 0.5 + m[9] * 50.,
                        m[14] + m[10] * 50.,
                    ];
                    let direction = [-m[8], -m[9], -m[10]];
                    let hit = domowik_scene::pick::pick(
                        &after.nodes,
                        origin,
                        direction,
                        [0., 100.],
                        |key| {
                            let vertices = after.meshes.get(key)?;
                            Some(domowik_scene::pick::MeshView {
                                vertices,
                                bounds: domowik_scene::pick::mesh_bounds(vertices)?,
                            })
                        },
                        |node| node.id != id,
                    );
                    assert_eq!(
                        after.nodes[hit.expect("glass leaf remains pickable").node].id,
                        id
                    );
                } else {
                    assert_eq!(&old.color[..3], &new.color[..3]);
                }
            }
        }
        doc.openings[0]
            .unknown
            .insert("doorStyle".into(), serde_json::json!("solid"));
        let solid =
            domowik_scene::build(&doc, &[level], &BTreeSet::new(), &BTreeMap::new()).unwrap();
        let leaf = solid.nodes.iter().find(|n| n.id == id).unwrap();
        assert!(!leaf.transparent);
        assert_eq!(leaf.color, [220. / 255., 200. / 255., 180. / 255., 1.]);
    }
}

#[test]
fn wall_color_replaces_rgb_and_keeps_ghost_alpha_and_default_neighbors() {
    let mut doc = Document::with_ground_floor();
    let level = doc.levels[0].id;
    let mut wall = Wall::new(
        level,
        Point::new(0., 0.),
        Point::new(4000., 0.),
        120.,
        2500.,
    );
    wall.unknown
        .insert("color".into(), serde_json::json!("#D8CDB7"));
    let colored = wall.id;
    doc.walls.push(wall);
    doc.walls.push(Wall::new(
        level,
        Point::new(0., 1000.),
        Point::new(4000., 1000.),
        120.,
        2500.,
    ));
    let scene =
        domowik_scene::build(&doc, &[level], &BTreeSet::from([level]), &BTreeMap::new()).unwrap();
    for node in &scene.nodes {
        if node.id.starts_with(&format!("wall:{colored}")) {
            assert_eq!(node.color, [216. / 255., 205. / 255., 183. / 255., 0.3]);
        } else if node.id.starts_with("wall:") {
            assert_eq!(node.color, [232. / 255., 220. / 255., 196. / 255., 0.3]);
        }
    }
}

#[test]
fn explicit_height_resizes_y_without_changing_width_depth_or_legacy_instances() {
    let mut doc = Document::new();
    doc.levels.push(Level::new("Ground"));
    let level = doc.levels[0].id;
    let digest = format!("sha256:{}", "1".repeat(64));
    let asset = AssetInstance {
        id: Uuid::now_v7(),
        level_id: level,
        source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
        transform: InstanceTransform {
            scale_uniform: 2.,
            ..Default::default()
        },
        display_name: None,
        attachment: None,
        role: None,
        unknown: serde_json::Map::from_iter([
            ("editorFootprintMm".into(), serde_json::json!([1200., 600.])),
            ("editorHeightMm".into(), serde_json::json!(900.)),
        ]),
    };
    doc.asset_instances.push(asset.clone());
    let mut legacy = asset;
    legacy.id = Uuid::now_v7();
    legacy.unknown.remove("editorHeightMm");
    doc.asset_instances.push(legacy);
    let scene = domowik_scene::build(
        &doc,
        &[level],
        &BTreeSet::new(),
        &BTreeMap::from([(digest, 0.5)]),
    )
    .unwrap();
    assert!((scene.nodes[0].matrix[0] - 2.4).abs() < 1e-6);
    assert!((scene.nodes[0].matrix[5] - 3.6).abs() < 1e-6);
    assert!((scene.nodes[0].matrix[10] - 1.2).abs() < 1e-6);
    assert!((scene.nodes[1].matrix[5] - 2.4).abs() < 1e-6);
    let fallback =
        domowik_scene::build(&doc, &[level], &BTreeSet::new(), &BTreeMap::new()).unwrap();
    assert!((fallback.nodes[0].matrix[5] - 1.8).abs() < 1e-6);
    let thin = domowik_scene::build(
        &doc,
        &[level],
        &BTreeSet::new(),
        &BTreeMap::from([(
            doc.asset_instances[0].model_digest().unwrap().to_owned(),
            0.0005,
        )]),
    )
    .unwrap();
    assert!((thin.nodes[0].matrix[5] * 0.0005 - 1.8).abs() < 1e-6);
}

#[test]
fn furniture_is_instanced_grounded_and_rebased_at_real_level_elevation() {
    let mut doc = Document::new();
    doc.levels.push(Level::new("Ground"));
    let level = doc.levels[0].id;
    doc.levels[0].elevation_mm = 3000.;
    let digest = format!("sha256:{}", "1".repeat(64));
    for i in 0..25 {
        doc.asset_instances.push(AssetInstance {
            id: Uuid::now_v7(),
            level_id: level,
            source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
            transform: InstanceTransform {
                translation_mm: [1e9 - 10000. + i as f64 * 200., 2e8],
                rotation_deg: 90.,
                ..Default::default()
            },
            display_name: Some("Original model".into()),
            attachment: None,
            role: None,
            unknown: serde_json::Map::from_iter([(
                "editorFootprintMm".into(),
                serde_json::json!([1200, 600]),
            )]),
        });
    }
    let before = doc.clone();
    let scene = domowik_scene::build(
        &doc,
        &[level],
        &BTreeSet::new(),
        &BTreeMap::from([(digest.clone(), 2.)]),
    )
    .unwrap();
    assert_eq!(doc, before, "scene generation cannot edit the document");
    assert_eq!(
        scene.required_models.as_slice(),
        std::slice::from_ref(&digest)
    );
    let asset_nodes: Vec<_> = scene
        .nodes
        .iter()
        .filter(|n| !n.id.starts_with("shadow:"))
        .collect();
    let shadow_nodes: Vec<_> = scene
        .nodes
        .iter()
        .filter(|n| n.id.starts_with("shadow:"))
        .collect();
    assert_eq!(asset_nodes.len(), 25);
    assert_eq!(shadow_nodes.len(), 25);
    assert!(
        scene
            .meshes
            .keys()
            .all(|k| k == "builtin:cube" || k == domowik_scene::CONTACT_SHADOW_MESH),
        "furniture vertices are not resent in scene snapshots: {:?}",
        scene.meshes.keys().collect::<Vec<_>>()
    );
    for node in &asset_nodes {
        assert_eq!(node.mesh, digest);
        assert_eq!(node.matrix[13], 3.);
        assert!(node.matrix[12].abs() < 10.);
        assert!(node.matrix[0].abs() < 1e-6);
        assert!((node.matrix[2] + 1.2).abs() < 1e-6);
    }
    for shadow in &shadow_nodes {
        assert_eq!(shadow.mesh, domowik_scene::CONTACT_SHADOW_MESH);
        assert!(shadow.transparent);
        assert!((f64::from(shadow.matrix[13]) - 3.0015).abs() < 1e-5);
    }
    assert!(scene.center.iter().all(|v| v.is_finite()));
}

#[test]
fn hidden_levels_are_absent_and_ghosting_changes_only_render_alpha() {
    let mut doc = Document::new();
    doc.levels.push(Level::new("Ground"));
    let active = doc.levels[0].id;
    let second = Level::new("Upper");
    let other = second.id;
    doc.levels.push(second);
    for level in [active, other] {
        doc.walls.push(Wall::new(
            level,
            Point::new(0., 0.),
            Point::new(5000., 0.),
            200.,
            2500.,
        ));
    }
    let scene = domowik_scene::build(
        &doc,
        &[active],
        &BTreeSet::from([active]),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(scene.nodes.len(), 1);
    assert!(scene.nodes[0].transparent);
    assert_eq!(scene.nodes[0].color[3], 0.3);
}

#[test]
fn room_floors_are_closed_slabs_and_walls_use_stored_height() {
    let mut doc = Document::new();
    doc.levels.push(Level::new("Ground"));
    let level = doc.levels[0].id;
    let points = [
        Point::new(0., 0.),
        Point::new(6000., 0.),
        Point::new(6000., 4000.),
        Point::new(0., 4000.),
    ];
    for i in 0..4 {
        doc.walls.push(Wall::new(
            level,
            points[i],
            points[(i + 1) % 4],
            200.,
            2700.,
        ));
    }
    let scene =
        domowik_scene::build(&doc, &[level], &Default::default(), &Default::default()).unwrap();
    let floor = scene
        .meshes
        .iter()
        .find(|(id, _)| id.starts_with("geometry:floor"))
        .unwrap()
        .1;
    assert!(floor.as_chunks::<10>().0.iter().any(|v| v[1] == -0.2));
    assert!(floor.as_chunks::<10>().0.iter().any(|v| v[1] == 0.));
    for n in scene.nodes.iter().filter(|n| n.id.starts_with("wall:")) {
        assert!((n.matrix[5] - 2.7).abs() < 1e-6);
    }
}

#[test]
fn doors_and_windows_cut_real_vertical_openings_and_preserve_the_leaf_orientation() {
    let mut doc = Document::new();
    doc.levels.push(Level::new("Ground"));
    let level = doc.levels[0].id;
    let wall = Wall::new(
        level,
        Point::new(0., 0.),
        Point::new(6000., 0.),
        200.,
        3000.,
    );
    let id = wall.id;
    doc.walls.push(wall);
    let door = domowik_format::Opening::door(id, 0.25, 900., 2100., 200.);
    let door_id = door.id;
    let window = domowik_format::Opening::window(id, 0.7, 1200., 1200., 1000., 200.);
    let window_id = window.id;
    doc.openings.extend([door, window]);
    let scene =
        domowik_scene::build(&doc, &[level], &Default::default(), &Default::default()).unwrap();
    let door_header = scene
        .nodes
        .iter()
        .find(|n| n.id.starts_with("wall:") && (n.matrix[12] + 1.5).abs() < 1e-6)
        .unwrap();
    assert!((door_header.matrix[13] - 2.1).abs() < 1e-6);
    assert!((door_header.matrix[5] - 0.9).abs() < 1e-6);
    let leaf = scene
        .nodes
        .iter()
        .find(|n| n.id == format!("door:{door_id}"))
        .unwrap();
    assert!(leaf.matrix[0].abs() < 1e-6);
    assert!((leaf.matrix[2] + 0.9).abs() < 1e-6);
    assert!(
        scene
            .nodes
            .iter()
            .find(|n| n.id == format!("window:{window_id}"))
            .unwrap()
            .transparent
    );
}

/// Floors supplied from a retained `LevelGeometry` give the same scene as the
/// one-shot builder after every edit of a sequence that splits, merges and
/// nests rooms (issue 0013); a requested level without an entry is an error.
#[test]
fn retained_floors_build_the_same_scene_as_the_one_shot_builder() {
    use domowik_geometry::incremental::LevelGeometry;
    use domowik_geometry::walls;

    let mut doc = Document::new();
    doc.levels.push(Level::new("Ground"));
    let level = doc.levels[0].id;
    let wall = |a: (f64, f64), b: (f64, f64), t: f64| {
        Wall::new(level, Point::new(a.0, a.1), Point::new(b.0, b.1), t, 2500.)
    };
    let square = |x0: f64, y0: f64, x1: f64, y1: f64, t: f64| {
        vec![
            wall((x0, y0), (x1, y0), t),
            wall((x1, y0), (x1, y1), t),
            wall((x1, y1), (x0, y1), t),
            wall((x0, y1), (x0, y0), t),
        ]
    };
    let mut retained = LevelGeometry::new();
    let check = |doc: &Document, retained: &mut LevelGeometry, rooms: usize| {
        retained.sync(&walls::level_solids(doc, level));
        let floors = BTreeMap::from([(level, retained.rooms())]);
        let none = BTreeSet::new();
        let models = BTreeMap::new();
        let ours =
            domowik_scene::build_with_floors(doc, &[level], &none, &models, &floors).unwrap();
        let oracle = domowik_scene::build(doc, &[level], &none, &models).unwrap();
        assert_eq!(
            serde_json::to_value(&ours).unwrap(),
            serde_json::to_value(&oracle).unwrap()
        );
        let floor_nodes = ours
            .nodes
            .iter()
            .filter(|n| n.id.starts_with("floor:"))
            .count();
        assert_eq!(floor_nodes, rooms);
    };

    check(&doc, &mut retained, 0);
    doc.walls.extend(square(0., 0., 6000., 4000., 200.));
    check(&doc, &mut retained, 1);
    let divider = wall((3000., 0.), (3000., 4000.), 100.);
    let divider_id = divider.id;
    doc.walls.push(divider);
    check(&doc, &mut retained, 2);
    // An island room inside the left room: the floor around it has a hole.
    doc.walls.extend(square(1000., 1000., 2000., 2000., 100.));
    check(&doc, &mut retained, 3);
    doc.walls.retain(|w| w.id != divider_id);
    check(&doc, &mut retained, 2);

    let err = domowik_scene::build_with_floors(
        &doc,
        &[level],
        &BTreeSet::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .err()
    .unwrap();
    assert!(err.contains("no floor geometry"), "{err}");
}

#[test]
fn differing_faces_split_walls_and_corners_while_equal_faces_stay_whole() {
    let mut doc = Document::with_ground_floor();
    let level = doc.levels[0].id;
    let mut a = Wall::new(
        level,
        Point::new(0., 0.),
        Point::new(4000., 0.),
        120.,
        2500.,
    );
    let mut b = Wall::new(
        level,
        Point::new(4000., 0.),
        Point::new(4000., 3000.),
        120.,
        2500.,
    );
    for w in [&mut a, &mut b] {
        w.unknown
            .insert("colorLeft".into(), serde_json::json!("#B77964"));
    }
    let (a_id, b_id) = (a.id, b.id);
    doc.joins.push(domowik_format::WallJoin::new(vec![
        domowik_format::JoinMember::new(a_id, domowik_format::Role::End),
        domowik_format::JoinMember::new(b_id, domowik_format::Role::Start),
    ]));
    doc.walls.extend([a, b]);
    let red = [183. / 255., 121. / 255., 100. / 255., 1.];
    let beige = [232. / 255., 220. / 255., 196. / 255., 1.];
    let scene = domowik_scene::build(&doc, &[level], &BTreeSet::new(), &BTreeMap::new()).unwrap();
    let node = |id: String| scene.nodes.iter().find(|n| n.id == id).unwrap();
    let (left, right) = (
        node(format!("wall:{a_id}:0:0:L")),
        node(format!("wall:{a_id}:0:0:R")),
    );
    assert_eq!((left.color, right.color), (red, beige));
    // Each half is half the thickness, its centre a quarter-thickness off axis.
    for half in [left, right] {
        assert!((half.matrix[10] - 0.06).abs() < 1e-6, "{:?}", half.matrix);
    }
    let gap = (left.matrix[14] - right.matrix[14]).abs();
    assert!((gap - 0.06).abs() < 1e-6, "{gap}");
    // The corner splits into its inner (red, both Left faces) and outer wedges.
    let joins: Vec<_> = scene
        .nodes
        .iter()
        .filter(|n| n.id.starts_with("join:"))
        .collect();
    assert!(
        joins.len() >= 2,
        "{:?}",
        joins.iter().map(|n| &n.id).collect::<Vec<_>>()
    );
    assert!(joins.iter().any(|n| n.color == red) && joins.iter().any(|n| n.color == beige));
    assert!(domowik_scene::pick::node_entity(&left.id).is_some());

    for w in &mut doc.walls {
        w.unknown.remove("colorLeft");
        w.unknown
            .insert("color".into(), serde_json::json!("#B77964"));
    }
    let whole = domowik_scene::build(&doc, &[level], &BTreeSet::new(), &BTreeMap::new()).unwrap();
    assert!(whole
        .nodes
        .iter()
        .all(|n| !n.id.ends_with(":L") && !n.id.ends_with(":R")));
    assert_eq!(
        whole
            .nodes
            .iter()
            .filter(|n| n.id.starts_with("join:"))
            .count(),
        1
    );
}

#[test]
fn stacked_door_and_transom_cut_both_vertical_apertures_from_wall_slabs() {
    let mut doc = Document::with_ground_floor();
    let level = doc.levels[0].id;
    let wall = Wall::new(
        level,
        Point::new(0., 0.),
        Point::new(4000., 0.),
        200.,
        2800.,
    );
    let wall_id = wall.id;
    doc.walls.push(wall);

    // Door [0, 2100] and transom [2100, 2500] share the same horizontal span on a 2800 mm wall:
    // only the lintel [2500, 2800] should remain solid above them (height = 0.3 m, y_bottom = 2.5 m).
    let door = domowik_format::Opening::door(wall_id, 0.5, 1000., 2100., 200.);
    let transom = domowik_format::Opening::window(wall_id, 0.5, 1000., 400., 2100., 200.);
    doc.openings.push(door);
    doc.openings.push(transom);

    let scene = domowik_scene::build(&doc, &[level], &BTreeSet::new(), &BTreeMap::new()).unwrap();
    let mid_slabs: Vec<_> = scene
        .nodes
        .iter()
        .filter(|n| n.id.starts_with(&format!("wall:{wall_id}:1:")))
        .collect();
    assert_eq!(
        mid_slabs.len(),
        1,
        "only the top lintel [2500, 2800] should remain solid above the stacked door + transom; got {:?}",
        mid_slabs.iter().map(|n| &n.id).collect::<Vec<_>>()
    );
    // Column-major 4x4 matrix: `builtin:cube` sits with Y=0 at its base, so column 1 is Y scale
    // (height in m) and column 3 row 1 (`matrix[13]`) is the slab's bottom elevation in metres.
    let slab = mid_slabs[0];
    let height_m =
        (slab.matrix[4].powi(2) + slab.matrix[5].powi(2) + slab.matrix[6].powi(2)).sqrt();
    let bottom_y_m = slab.matrix[13];
    assert!(
        (height_m - 0.3).abs() < 1e-4,
        "expected 0.3 m lintel height, got {height_m}"
    );
    assert!(
        (bottom_y_m - 2.5).abs() < 1e-4,
        "expected lintel bottom at 2.5 m, got {bottom_y_m}"
    );

    // Also test a gap between two stacked windows: [300, 1000] and [1400, 2200] on 2800 mm wall
    // should leave 3 solid slabs: [0, 300], [1000, 1400], [2200, 2800].
    doc.openings.clear();
    doc.openings.push(domowik_format::Opening::window(
        wall_id, 0.5, 1000., 700., 300., 200.,
    ));
    doc.openings.push(domowik_format::Opening::window(
        wall_id, 0.5, 1000., 800., 1400., 200.,
    ));
    let scene2 = domowik_scene::build(&doc, &[level], &BTreeSet::new(), &BTreeMap::new()).unwrap();
    let mid_slabs2: Vec<_> = scene2
        .nodes
        .iter()
        .filter(|n| n.id.starts_with(&format!("wall:{wall_id}:1:")))
        .collect();
    assert_eq!(
        mid_slabs2.len(),
        3,
        "expected 3 solid vertical slabs around two separated stacked windows"
    );
    let spans: Vec<(f32, f32)> = mid_slabs2
        .iter()
        .map(|s| {
            let h = (s.matrix[4].powi(2) + s.matrix[5].powi(2) + s.matrix[6].powi(2)).sqrt();
            (s.matrix[13], s.matrix[13] + h)
        })
        .collect();
    for ((got_lo, got_hi), (exp_lo, exp_hi)) in
        spans.iter().zip([(0.0_f32, 0.3), (1.0, 1.4), (2.2, 2.8)])
    {
        assert!(
            (got_lo - exp_lo).abs() < 1e-4 && (got_hi - exp_hi).abs() < 1e-4,
            "expected slab [{exp_lo}, {exp_hi}], got [{got_lo}, {got_hi}]"
        );
    }
}

#[test]
fn window_sill_floor_finish_ceilings_and_attachments_derive_in_3d_scene() {
    let mut doc = Document::with_ground_floor();
    let level = doc.levels[0].id;
    let pts = [
        Point::new(0., 0.),
        Point::new(5000., 0.),
        Point::new(5000., 4000.),
        Point::new(0., 4000.),
    ];
    for i in 0..4 {
        doc.walls
            .push(Wall::new(level, pts[i], pts[(i + 1) % 4], 200., 2600.));
    }
    let wall_id = doc.walls[0].id;
    let mut win = domowik_format::Opening::window(wall_id, 0.5, 1200., 1200., 900., 200.);
    win.window_sill = Some(domowik_format::WindowSill {
        left_projection_mm: 100.,
        right_projection_mm: 20.,
        overhang_mm: 40.,
        thickness_mm: 30.,
        color: Some(domowik_format::appearance::RgbColor([240, 236, 228])),
    });
    let win_id = win.id;
    doc.openings.push(win);

    let mut room = domowik_format::RoomRecord::new(Uuid::now_v7(), level, Point::new(2500., 2000.));
    room.floor_style_ref = Some("wood-oak".into());
    doc.room_records.push(room);

    let digest = format!("sha256:{}", "c".repeat(64));
    let switch_id = Uuid::now_v7();
    let mut sw = AssetInstance {
        id: switch_id,
        level_id: level,
        source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
        transform: InstanceTransform::default(),
        display_name: Some("Switch".into()),
        attachment: Some(domowik_format::AssetAttachment::Wall {
            host_wall_id: wall_id,
            side: domowik_format::Side::Left,
            u: 0.2,
            elevation_mm: 1100.,
            inset_mm: 0.,
        }),
        role: Some(domowik_format::AssetRole::Switch),
        unknown: serde_json::Map::from_iter([
            ("editorFootprintMm".into(), serde_json::json!([80., 20.])),
            ("editorHeightMm".into(), serde_json::json!(80.)),
        ]),
    };
    sw.transform.translation_mm = [0., 0.];
    doc.asset_instances.push(sw);

    let lamp_id = Uuid::now_v7();
    doc.asset_instances.push(AssetInstance {
        id: lamp_id,
        level_id: level,
        source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
        transform: InstanceTransform {
            translation_mm: [2500., 2000.],
            ..Default::default()
        },
        display_name: Some("Ceiling lamp".into()),
        attachment: Some(domowik_format::AssetAttachment::Ceiling {
            drop_mm: 100.,
            ceiling_height_mm: None,
        }),
        role: Some(domowik_format::AssetRole::LampCeiling),
        unknown: serde_json::Map::from_iter([
            ("editorFootprintMm".into(), serde_json::json!([400., 400.])),
            ("editorHeightMm".into(), serde_json::json!(300.)),
        ]),
    });

    let models = BTreeMap::from([(digest, 1.0)]);
    let scene = domowik_scene::build_with_options(
        &doc,
        &[level],
        &BTreeSet::new(),
        &models,
        domowik_scene::BuildOptions {
            show_ceilings: true,
        },
    )
    .unwrap();

    // Window sill node exists with overhang width 1.28 m and total depth 0.32 m.
    let sill = scene
        .nodes
        .iter()
        .find(|n| n.id == format!("sill:{win_id}"))
        .expect("window sill node");
    assert!((sill.matrix[0] - 1.28).abs() < 1e-4);
    assert!((sill.matrix[5] - 0.03).abs() < 1e-4);
    assert!((sill.matrix[10] - 0.32).abs() < 1e-4);
    assert!((sill.matrix[13] - 0.87).abs() < 1e-4);

    // Floor node resolves wood-oak color (#C6A072).
    let floor = scene
        .nodes
        .iter()
        .find(|n| n.id == format!("floor:{level}:0"))
        .expect("floor node");
    let oak = domowik_format::layout::FloorFinish::resolve("wood-oak")
        .unwrap()
        .color
        .rgb();
    assert!((floor.color[0] - oak[0]).abs() < 1e-4);

    // Ceiling node exists when show_ceilings is true.
    assert!(scene
        .nodes
        .iter()
        .any(|n| n.id == format!("ceiling:{level}:0")));

    // Wall-attached switch sits at elevation 1.10 m and flush on wall Left face (y=110mm).
    let sw_node = scene
        .nodes
        .iter()
        .find(|n| n.id == switch_id.to_string())
        .expect("switch node");
    assert!((sw_node.matrix[13] - 1.1).abs() < 1e-4);

    // Ceiling-attached lamp sits at default_ceiling_height(2500) - drop(100) - height(300) = 2.10 m.
    let lamp_node = scene
        .nodes
        .iter()
        .find(|n| n.id == lamp_id.to_string())
        .expect("ceiling lamp node");
    assert!((lamp_node.matrix[13] - 2.1).abs() < 1e-4);
}

#[test]
fn contact_shadow_mesh_has_valid_winding_bounds_and_radial_alpha_falloff() {
    let vertices = domowik_scene::contact_shadow();
    assert_eq!(vertices.len() % (domowik_scene::VERTEX_FLOATS * 3), 0);
    assert!(vertices.iter().all(|v| v.is_finite()));
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    let mut max_alpha = 0.0_f32;
    let mut min_alpha = 1.0_f32;
    for tri in vertices
        .as_chunks::<{ domowik_scene::VERTEX_FLOATS * 3 }>()
        .0
    {
        let p = |i: usize| [tri[i * 10], tri[i * 10 + 1], tri[i * 10 + 2]];
        let n = |i: usize| [tri[i * 10 + 3], tri[i * 10 + 4], tri[i * 10 + 5]];
        let a = |i: usize| tri[i * 10 + 9];
        for i in 0..3 {
            let pt = p(i);
            assert_eq!(pt[1], 0.0, "shadow vertices lie on y = 0 plane");
            assert_eq!(n(i), [0.0, 1.0, 0.0], "shadow normals point +Y");
            min_x = min_x.min(pt[0]);
            max_x = max_x.max(pt[0]);
            min_z = min_z.min(pt[2]);
            max_z = max_z.max(pt[2]);
            let alpha = a(i);
            assert!((0.0..=1.0).contains(&alpha));
            max_alpha = max_alpha.max(alpha);
            min_alpha = min_alpha.min(alpha);
            if pt[0].abs() >= 0.499 || pt[2].abs() >= 0.499 {
                assert_eq!(alpha, 0.0, "outer feather perimeter must fade to 0 alpha");
            }
        }
        let (p0, p1, p2) = (p(0), p(1), p(2));
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let cross_y = e1[2] * e2[0] - e1[0] * e2[2];
        assert!(
            cross_y > 0.0,
            "triangle must wind CCW viewed from +Y, got cross_y={cross_y}"
        );
    }
    assert!((min_x + 0.5).abs() < 1e-6 && (max_x - 0.5).abs() < 1e-6);
    assert!((min_z + 0.5).abs() < 1e-6 && (max_z - 0.5).abs() < 1e-6);
    assert!((max_alpha - 1.0).abs() < 1e-6);
    assert_eq!(min_alpha, 0.0);
}

#[test]
fn contact_shadows_ground_floor_assets_and_skip_rugs_ceiling_and_elevated_wall_items() {
    use domowik_format::{AssetAttachment, AssetRole};
    let mut doc = Document::with_ground_floor();
    let level = doc.levels[0].id;
    doc.levels[0].elevation_mm = 1500.0;
    let wall = Wall::new(
        level,
        Point::new(0., 0.),
        Point::new(5000., 0.),
        200.,
        2600.,
    );
    let wall_id = wall.id;
    doc.walls.push(wall);
    let digest = format!("sha256:{}", "a".repeat(64));

    let make_asset = |x: f64,
                      y: f64,
                      footprint: [f64; 2],
                      height: f64,
                      attachment: Option<AssetAttachment>,
                      role: Option<AssetRole>,
                      extra_elev: Option<f64>| {
        let mut unknown = serde_json::Map::from_iter([
            ("editorFootprintMm".into(), serde_json::json!(footprint)),
            ("editorHeightMm".into(), serde_json::json!(height)),
        ]);
        if let Some(e) = extra_elev {
            unknown.insert("editorElevationMm".into(), serde_json::json!(e));
        }
        AssetInstance {
            id: Uuid::now_v7(),
            level_id: level,
            source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
            transform: InstanceTransform {
                translation_mm: [x, y],
                rotation_deg: 0.0,
                ..Default::default()
            },
            display_name: None,
            attachment,
            role,
            unknown,
        }
    };

    let sofa = make_asset(
        2000.,
        2000.,
        [2200., 900.],
        850.,
        Some(AssetAttachment::Floor),
        Some(AssetRole::Furniture),
        None,
    );
    let sofa_id = sofa.id;
    let rug = make_asset(
        2000.,
        2000.,
        [2800., 2000.],
        10.,
        Some(AssetAttachment::FloorSurface { thickness_mm: 10. }),
        Some(AssetRole::Rug),
        None,
    );
    let rug_id = rug.id;
    let pendant = make_asset(
        2500.,
        2000.,
        [360., 360.],
        620.,
        Some(AssetAttachment::Ceiling {
            drop_mm: 0.,
            ceiling_height_mm: None,
        }),
        Some(AssetRole::LampCeiling),
        None,
    );
    let pendant_id = pendant.id;
    let sconce = make_asset(
        0.,
        0.,
        [140., 160.],
        260.,
        Some(AssetAttachment::Wall {
            host_wall_id: wall_id,
            side: domowik_format::Side::Left,
            u: 0.5,
            elevation_mm: 1800.,
            inset_mm: 0.,
        }),
        Some(AssetRole::LampWall),
        None,
    );
    let sconce_id = sconce.id;
    let table_lamp = make_asset(
        3500.,
        2000.,
        [240., 240.],
        420.,
        Some(AssetAttachment::Floor),
        Some(AssetRole::LampTable),
        Some(750.),
    );
    let table_lamp_id = table_lamp.id;

    doc.asset_instances
        .extend([sofa, rug, pendant, sconce, table_lamp]);

    let scene = domowik_scene::build(
        &doc,
        &[level],
        &BTreeSet::new(),
        &BTreeMap::from([(digest, 0.5)]),
    )
    .unwrap();

    // Sofa gets a soft contact shadow at floor_y + 0.0015 m expanded beyond 2.2 x 0.9 m.
    let shadow = scene
        .nodes
        .iter()
        .find(|n| n.id == format!("shadow:{sofa_id}"))
        .expect("floor-standing sofa must emit a contact shadow");
    assert_eq!(shadow.mesh, domowik_scene::CONTACT_SHADOW_MESH);
    assert!(shadow.transparent);
    assert!((f64::from(shadow.matrix[13]) - (1.5 + 0.0015)).abs() < 1e-6);
    assert!(shadow.matrix[0] > 2.2 && shadow.matrix[0] < 2.6);
    assert!(shadow.matrix[10] > 0.9 && shadow.matrix[10] < 1.3);
    assert!(shadow.color[3] > 0.0 && shadow.color[3] < 0.5);
    assert!(scene
        .meshes
        .contains_key(domowik_scene::CONTACT_SHADOW_MESH));

    // Rugs, ceiling lamps, wall-mounted items above floor, and tabletop items get no floor shadow.
    for skipped in [rug_id, pendant_id, sconce_id, table_lamp_id] {
        assert!(
            scene
                .nodes
                .iter()
                .all(|n| n.id != format!("shadow:{skipped}")),
            "expected no contact shadow for {skipped}"
        );
    }

    // Wall slab uses builtin:wall for architectural cut-top shading.
    let wall_node = scene
        .nodes
        .iter()
        .find(|n| n.id.starts_with(&format!("wall:{wall_id}")))
        .expect("wall node");
    assert_eq!(wall_node.mesh, domowik_scene::WALL_MESH);
}
