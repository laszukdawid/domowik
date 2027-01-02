//! Criterion benchmarks for rigid multi-floor level alignment (WP-2.2) and
//! non-warping loop-closure aperture discrepancy detection (WP-2.3).
//!
//! `scripts/verify.sh` compiles this bench target on every run so it stays green
//! alongside the rest of the workspace. Timings are host-dependent and are not a
//! pass/fail gate (ED-0070).

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use domowik_edit::level_align::{
    align_level_operations, preview_align_level, AlignLevelCorrespondence, AlignLevelRequest,
};
use domowik_edit::room_placement::{
    detect_loop_closure_discrepancies, place_room_operations, FragmentOpening, FragmentWall,
    PlacementAnchor, RoomFragment, RoomPlacementMode, RoomPlacementRequest, ROOM_FRAGMENT_VERSION,
};
use domowik_format::{
    Anchor, AssetInstance, AssetSource, BackgroundImage, Document, InstanceTransform, Level,
    OpeningKind, Point, RoomRecord, Wall,
};
use domowik_geometry::rooms;
use domowik_scene::pick::{frame_entity, mesh_bounds, FrameHints, MeshView};
use std::collections::HashSet;
use uuid::Uuid;

fn synthetic_two_storey_house() -> (Document, AlignLevelRequest) {
    let mut doc = Document::with_ground_floor();
    let ground_id = doc.levels[0].id;
    let mut upper = Level::new("Upper");
    upper.elevation_mm = 2700.0;
    upper.background_images.push(BackgroundImage {
        digest: "sha256:0000000000000000000000000000000000000000000000000000000000000000".into(),
        anchor: Anchor {
            translation_mm: [1200.0, -800.0],
            scale_uniform: 1.0,
            rotation_deg: 28.0,
            unknown: Default::default(),
        },
        stack_ordinal: 0,
        unknown: Default::default(),
    });
    let upper_id = upper.id;
    doc.levels.push(upper);

    // 4x2 grid of rooms on both floors (24 walls per floor, rotated +28° on Upper).
    let theta = 28.0_f64.to_radians();
    let rot = |p: [f64; 2]| -> [f64; 2] {
        [
            p[0] * theta.cos() - p[1] * theta.sin() + 1850.0,
            p[0] * theta.sin() + p[1] * theta.cos() - 940.0,
        ]
    };
    for gx in 0..4 {
        for gy in 0..2 {
            let x0 = f64::from(gx) * 3500.0;
            let y0 = f64::from(gy) * 3200.0;
            let pts = [
                [x0, y0],
                [x0 + 3500.0, y0],
                [x0 + 3500.0, y0 + 3200.0],
                [x0, y0 + 3200.0],
            ];
            for e in 0..4 {
                if gy > 0 && e == 0 {
                    continue;
                }
                if gx > 0 && e == 3 {
                    continue;
                }
                doc.walls.push(Wall::new(
                    ground_id,
                    pts[e].into(),
                    pts[(e + 1) % 4].into(),
                    150.0,
                    2500.0,
                ));
                doc.walls.push(Wall::new(
                    upper_id,
                    rot(pts[e]).into(),
                    rot(pts[(e + 1) % 4]).into(),
                    150.0,
                    2500.0,
                ));
            }
            doc.room_records.push(RoomRecord::new(
                Uuid::now_v7(),
                upper_id,
                rot([x0 + 1750.0, y0 + 1600.0]).into(),
            ));
            doc.asset_instances.push(AssetInstance {
                id: Uuid::now_v7(),
                level_id: upper_id,
                source: AssetSource::Placeholder,
                transform: InstanceTransform {
                    translation_mm: rot([x0 + 1200.0, y0 + 1000.0]),
                    scale_uniform: 1.0,
                    rotation_deg: 28.0,
                    unknown: Default::default(),
                },
                display_name: Some("Fixture".into()),
                attachment: None,
                role: None,
                unknown: Default::default(),
            });
        }
    }

    let req = AlignLevelRequest {
        moving_level_id: upper_id,
        reference_level_id: ground_id,
        correspondence: AlignLevelCorrespondence::TwoPoint {
            moving_a_mm: rot([0.0, 0.0]),
            moving_b_mm: rot([14_000.0, 0.0]),
            reference_a_mm: [0.0, 0.0],
            reference_b_mm: [14_000.0, 0.0],
        },
        elevation_delta_mm: Some(2750.0),
    };
    (doc, req)
}

fn synthetic_loop_closure_fixture() -> (Document, Uuid, rooms::LevelRooms, RoomFragment, Vec<Point>)
{
    let mut doc = Document::with_ground_floor();
    let level_id = doc.levels[0].id;
    for col in 0..3 {
        let mut frag = RoomFragment {
            schema_version: ROOM_FRAGMENT_VERSION,
            name: Some(format!("Room {}", col + 1)),
            ceiling_height_mm: Some(2600.0),
            vertices_mm: vec![[0.0, 0.0], [4000.0, 0.0], [4000.0, 3200.0], [0.0, 3200.0]],
            walls: vec![
                FragmentWall {
                    thickness_mm: 150.0,
                    height_mm: None,
                    exterior: None,
                    interior_color: None,
                    calibrated: Some(true),
                };
                4
            ],
            openings: vec![
                FragmentOpening {
                    kind: OpeningKind::Door,
                    wall_index: 0,
                    near_jamb_mm: 1000.0,
                    width_mm: 900.0,
                    height_mm: 2050.0,
                    sill_mm: 0.0,
                    hinge: None,
                    opens_toward: None,
                    swing_deg: None,
                    mechanism: None,
                    window_sill: None,
                },
                FragmentOpening {
                    kind: OpeningKind::Window,
                    wall_index: 2,
                    near_jamb_mm: 1200.0,
                    width_mm: 1200.0,
                    height_mm: 1200.0,
                    sill_mm: 900.0,
                    hinge: None,
                    opens_toward: None,
                    swing_deg: None,
                    mechanism: None,
                    window_sill: None,
                },
            ],
            floor_finish: None,
            items: vec![],
            calibrated: Some(true),
            floor_finish_zones: vec![],
            wall_finish_regions: vec![],
            construction_bodies: vec![],
        };
        if col > 0 {
            frag.openings[0].near_jamb_mm = 1100.0;
        }
        let edit = place_room_operations(
            &doc,
            &RoomPlacementRequest {
                level_id,
                fragment: frag,
                placement: RoomPlacementMode::Free {
                    position_mm: [f64::from(col) * 4150.0, 0.0],
                    rotation_deg: 0.0,
                    anchor: PlacementAnchor::Origin,
                },
            },
        )
        .expect("place benchmark room");
        for op in &edit.operations {
            domowik_edit::apply_preview(&mut doc, op);
        }
    }

    let before_rooms = rooms::project_level(&doc, level_id);
    let incoming = RoomFragment {
        schema_version: ROOM_FRAGMENT_VERSION,
        name: Some("Hallway".into()),
        ceiling_height_mm: Some(2600.0),
        vertices_mm: vec![
            [0.0, 0.0],
            [12_000.0, 0.0],
            [12_000.0, 1800.0],
            [0.0, 1800.0],
        ],
        walls: vec![
            FragmentWall {
                thickness_mm: 150.0,
                height_mm: None,
                exterior: None,
                interior_color: None,
                calibrated: Some(false),
            };
            4
        ],
        openings: vec![FragmentOpening {
            kind: OpeningKind::Door,
            wall_index: 2,
            near_jamb_mm: 10_145.0,
            width_mm: 900.0,
            height_mm: 2050.0,
            sill_mm: 0.0,
            hinge: None,
            opens_toward: None,
            swing_deg: None,
            mechanism: None,
            window_sill: None,
        }],
        floor_finish: None,
        items: vec![],
        calibrated: Some(false),
        floor_finish_zones: vec![],
        wall_finish_regions: vec![],
        construction_bodies: vec![],
    };
    let ring = vec![
        Point::new(0.0, -2015.0),
        Point::new(12_000.0, -2015.0),
        Point::new(12_000.0, -215.0),
        Point::new(0.0, -215.0),
    ];
    (doc, level_id, before_rooms, incoming, ring)
}

fn bench_multifloor(c: &mut Criterion) {
    let (doc, req) = synthetic_two_storey_house();
    let mut group = c.benchmark_group("level_align");
    group.bench_function("preview_24walls", |b| {
        b.iter(|| preview_align_level(black_box(&doc), black_box(&req)).unwrap())
    });
    group.bench_function("apply_ops_24walls", |b| {
        b.iter(|| align_level_operations(black_box(&doc), black_box(&req)).unwrap())
    });
    group.finish();

    let (lc_doc, lc_level, lc_rooms, lc_frag, lc_ring) = synthetic_loop_closure_fixture();
    let mut lc_group = c.benchmark_group("loop_closure");
    lc_group.bench_function("detect_apertures_3rooms", |b| {
        b.iter(|| {
            detect_loop_closure_discrepancies(
                black_box(&lc_doc),
                lc_level,
                black_box(&lc_rooms),
                black_box(&lc_frag),
                black_box(&lc_ring),
                &[],
            )
        })
    });
    lc_group.finish();

    // Benchmark WP-2.4 occlusion-scored 3D framing over a multi-room house scene.
    let level_ids: Vec<Uuid> = doc.levels.iter().map(|l| l.id).collect();
    let scene = domowik_scene::build(
        &doc,
        &level_ids,
        &std::collections::BTreeSet::new(),
        &std::collections::BTreeMap::new(),
    )
    .expect("build benchmark 3d scene");
    let bounds_map: std::collections::HashMap<String, domowik_scene::pick::Bounds> = scene
        .meshes
        .iter()
        .filter_map(|(k, v)| mesh_bounds(v).map(|b| (k.clone(), b)))
        .collect();
    let target_asset = doc.asset_instances[0].id;
    let target_set = HashSet::from([target_asset]);
    let mut frame_group = c.benchmark_group("frame3d");
    frame_group.bench_function("occlusion_scored_2floor", |b| {
        b.iter(|| {
            frame_entity(
                black_box(&scene.nodes),
                black_box(&target_set),
                FrameHints {
                    aspect: 16.0 / 9.0,
                    preferred_front_xz: Some([0.0, -1.0]),
                    room_centroid_xz: Some([1.5, -1.5]),
                    ..Default::default()
                },
                |k| {
                    scene.meshes.get(k).and_then(|v| {
                        bounds_map.get(k).copied().map(|bounds| MeshView {
                            vertices: v,
                            bounds,
                        })
                    })
                },
                |_| false,
            )
            .expect("framed")
        })
    });
    frame_group.finish();
}

criterion_group!(benches, bench_multifloor);
criterion_main!(benches);
