use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use std::collections::{BTreeSet, HashSet};

mod fixtures {
    pub mod dense_kitchen;
}
fn bench(c: &mut Criterion) {
    c.bench_function("3D asset pose / projection and matrices", |b| {
        b.iter(|| {
            let angles = black_box([100., 10., 30.]);
            (
                domowik_scene::asset_pose::matrices([0.; 3], [1.2, 0.05, 0.7], angles, 1.),
                domowik_scene::asset_pose::projected_dimensions(
                    [1200., 700., 50.],
                    [angles[0], angles[1]],
                ),
            )
        })
    });
    let mut doc = domowik_format::Document::new();
    doc.levels.push(domowik_format::Level::new("Ground"));
    c.bench_function("3D scene / empty baseline", |b| {
        b.iter(|| {
            domowik_scene::build(
                black_box(&doc),
                &[],
                &Default::default(),
                &Default::default(),
            )
            .unwrap()
        })
    });
    let level = doc.levels[0].id;
    let digest = format!("sha256:{}", "1".repeat(64));
    for i in 0..1000 {
        doc.asset_instances.push(domowik_format::AssetInstance {
            id: uuid::Uuid::now_v7(),
            level_id: level,
            source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
            transform: domowik_format::InstanceTransform {
                translation_mm: [(i % 50) as f64 * 1000., (i / 50) as f64 * 1000.],
                ..Default::default()
            },
            display_name: None,
            attachment: None,
            role: None,
            unknown: Default::default(),
        });
    }
    let models = std::collections::BTreeMap::from([(digest, 1.5)]);
    c.bench_function("3D scene / 1000 shared furniture instances", |b| {
        b.iter(|| {
            domowik_scene::build(black_box(&doc), &[level], &Default::default(), &models).unwrap()
        })
    });
    // Picking: all 1000 nodes share one 5000-triangle model inside the unit
    // box. A low diagonal ray crosses the 50 × 20 grid, so many boxes and some
    // full meshes are tested; a ray into the sky is rejected by boxes alone.
    let scene = domowik_scene::build(&doc, &[level], &Default::default(), &models).unwrap();
    let model: Vec<f32> = (0..5000 * 3)
        .flat_map(|i| {
            let t = i as f32 * 0.618_034;
            let p = [
                t.fract() - 0.5,
                (t * 0.37).fract() * 1.5,
                (t * 0.71).fract() - 0.5,
            ];
            [p[0], p[1], p[2], 0., 1., 0., 1., 1., 1., 1.]
        })
        .collect();
    let view = domowik_scene::pick::MeshView {
        vertices: &model,
        bounds: domowik_scene::pick::mesh_bounds(&model).unwrap(),
    };
    for (name, origin, direction) in [
        ("ray across", [-30., 0.5, 20.], [1., -0.01, -0.7]),
        ("ray into the sky over", [0., 5., 0.], [0.2, 1., -0.3]),
    ] {
        c.bench_function(&format!("3D pick / {name} 1000 5k-triangle nodes"), |b| {
            b.iter(|| {
                domowik_scene::pick::pick(
                    black_box(&scene.nodes),
                    origin,
                    direction,
                    [0., f64::INFINITY],
                    |_| Some(view),
                    |_| false,
                )
            })
        });
    }
    c.bench_function("3D frame / bounds of 1000 5k-triangle nodes", |b| {
        b.iter(|| domowik_scene::pick::world_bounds(black_box(&scene.nodes), |_| Some(view.bounds)))
    });
    let selected = doc.asset_instances.iter().map(|a| a.id).collect();
    c.bench_function("3D highlight / tint 1000 selected nodes", |b| {
        b.iter_batched_ref(
            || scene.nodes.clone(),
            |nodes| domowik_scene::pick::highlight(nodes, black_box(&selected)),
            criterion::BatchSize::SmallInput,
        )
    });
}

/// A 10 x 10 grid of 4 m rooms (220 walls) with 200 placements of one
/// original 5,000-triangle model: the export a furnished house approaches.
fn export(c: &mut Criterion) {
    let mut doc = domowik_format::Document::with_ground_floor();
    let level = doc.levels[0].id;
    let p = |x: usize, y: usize| domowik_format::Point::new(x as f64 * 4000., y as f64 * 4000.);
    for i in 0..=10 {
        for j in 0..10 {
            for (a, b) in [(p(i, j), p(i, j + 1)), (p(j, i), p(j + 1, i))] {
                doc.walls
                    .push(domowik_format::Wall::new(level, a, b, 200., 2700.));
            }
        }
    }
    let mut obj = String::new();
    for i in 0..5000 {
        let t = i as f64 * 0.618_034;
        obj += &format!(
            "v {} {} {}\n",
            t.fract(),
            (t * 0.37).fract(),
            (t * 0.71).fract()
        );
    }
    for i in 1..=4998 {
        obj += &format!("f {i} {} {}\n", i + 1, i + 2);
    }
    let digest = format!("sha256:{}", "1".repeat(64));
    for i in 0..200 {
        doc.asset_instances.push(domowik_format::AssetInstance {
            id: uuid::Uuid::now_v7(),
            level_id: level,
            source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
            transform: domowik_format::InstanceTransform {
                translation_mm: [
                    (i % 20) as f64 * 2000. + 500.,
                    (i / 20) as f64 * 4000. + 500.,
                ],
                ..Default::default()
            },
            display_name: None,
            attachment: None,
            role: None,
            unknown: Default::default(),
        });
    }
    let assets = std::collections::BTreeMap::from([(digest, obj.into_bytes())]);
    let mut group = c.benchmark_group("USD export");
    group.sample_size(10);
    group.bench_function("usdz / 220 walls + 200 shared 5k-triangle models", |b| {
        b.iter(|| domowik_scene::usd::usdz(black_box(&doc), &assets).unwrap())
    });
    group.finish();
}
/// Synthetic dense-kitchen fixture (18 walls, 7 openings, 3 rooms, 50
/// furniture instances): full scene derivation vs cached-floor rebuild,
/// warm pose-only asset updates, and DSW1/DSW2 encode/decode latency.
fn dense_kitchen(c: &mut Criterion) {
    let fixture = fixtures::dense_kitchen::build_fixture();
    assert_eq!(
        fixture.doc.walls.len(),
        fixtures::dense_kitchen::EXPECTED_WALLS
    );
    assert_eq!(
        fixture.doc.openings.len(),
        fixtures::dense_kitchen::EXPECTED_OPENINGS
    );
    assert_eq!(
        fixture.doc.asset_instances.len(),
        fixtures::dense_kitchen::EXPECTED_FURNITURE_INSTANCES
    );
    assert_eq!(
        fixture.floors[&fixture.level_id].len(),
        fixtures::dense_kitchen::EXPECTED_ROOMS
    );
    assert!(
        fixture.doc.validate().is_empty(),
        "dense-kitchen fixture must be a valid document"
    );

    let ghosted = BTreeSet::new();
    let baseline_scene = domowik_scene::build_with_floors(
        &fixture.doc,
        &[fixture.level_id],
        &ghosted,
        &fixture.model_heights,
        &fixture.floors,
    )
    .expect("dense-kitchen scene builds");

    let mut group = c.benchmark_group("dense_kitchen");
    group.bench_function("full_scene_build", |b| {
        b.iter(|| {
            domowik_scene::build(
                black_box(&fixture.doc),
                &[fixture.level_id],
                &ghosted,
                &fixture.model_heights,
            )
            .unwrap()
        })
    });
    group.bench_function("full_scene_build_cached_floors", |b| {
        b.iter(|| {
            domowik_scene::build_with_floors(
                black_box(&fixture.doc),
                &[fixture.level_id],
                &ghosted,
                &fixture.model_heights,
                &fixture.floors,
            )
            .unwrap()
        })
    });

    let single_asset = &fixture.dragged_asset_ids[..1];
    group.bench_function("pose_only_single_asset_update", |b| {
        b.iter_batched_ref(
            || baseline_scene.nodes.clone(),
            |nodes| {
                fixtures::dense_kitchen::apply_pose_only_update(
                    &fixture,
                    nodes,
                    baseline_scene.origin_mm,
                    black_box(single_asset),
                    black_box([120.0, -80.0]),
                )
            },
            BatchSize::SmallInput,
        )
    });

    let selected_group: HashSet<_> = fixture.dragged_asset_ids.iter().copied().collect();
    group.bench_function("pose_only_group_10_assets_with_highlight", |b| {
        b.iter_batched_ref(
            || baseline_scene.nodes.clone(),
            |nodes| {
                let updated = fixtures::dense_kitchen::apply_pose_only_update(
                    &fixture,
                    nodes,
                    baseline_scene.origin_mm,
                    black_box(&fixture.dragged_asset_ids),
                    black_box([120.0, -80.0]),
                );
                domowik_scene::pick::highlight(nodes, black_box(&selected_group));
                updated
            },
            BatchSize::SmallInput,
        )
    });

    let dsw1_full =
        fixtures::dense_kitchen::encode_dsw_full(&baseline_scene, &fixture.asset_meshes, false)
            .expect("DSW1 full encode succeeds");
    let dsw2_full =
        fixtures::dense_kitchen::encode_dsw_full(&baseline_scene, &fixture.asset_meshes, true)
            .expect("DSW2 textured full encode succeeds");
    let mut posed_nodes = baseline_scene.nodes.clone();
    fixtures::dense_kitchen::apply_pose_only_update(
        &fixture,
        &mut posed_nodes,
        baseline_scene.origin_mm,
        single_asset,
        [120.0, -80.0],
    );
    let dsw1_pose = fixtures::dense_kitchen::encode_dsw_pose_only(&baseline_scene, &posed_nodes, 1)
        .expect("DSW1 pose-only encode succeeds");

    group.throughput(Throughput::Bytes(dsw1_full.len() as u64));
    group.bench_function("dsw1_encode_full_scene", |b| {
        b.iter(|| {
            fixtures::dense_kitchen::encode_dsw_full(
                black_box(&baseline_scene),
                black_box(&fixture.asset_meshes),
                false,
            )
            .unwrap()
        })
    });
    group.bench_function("dsw1_decode_full_scene", |b| {
        b.iter(|| domowik_scene_wire::decode(black_box(&dsw1_full)).unwrap())
    });

    group.throughput(Throughput::Bytes(dsw2_full.len() as u64));
    group.bench_function("dsw2_encode_textured_full_scene", |b| {
        b.iter(|| {
            fixtures::dense_kitchen::encode_dsw_full(
                black_box(&baseline_scene),
                black_box(&fixture.asset_meshes),
                true,
            )
            .unwrap()
        })
    });
    group.bench_function("dsw2_decode_textured_full_scene", |b| {
        b.iter(|| domowik_scene_wire::decode(black_box(&dsw2_full)).unwrap())
    });

    group.throughput(Throughput::Bytes(dsw1_pose.len() as u64));
    group.bench_function("dsw1_encode_pose_only_update", |b| {
        b.iter(|| {
            fixtures::dense_kitchen::encode_dsw_pose_only(
                black_box(&baseline_scene),
                black_box(&posed_nodes),
                1,
            )
            .unwrap()
        })
    });
    group.bench_function("dsw1_decode_pose_only_update", |b| {
        b.iter(|| domowik_scene_wire::decode(black_box(&dsw1_pose)).unwrap())
    });

    group.finish();
}

criterion_group!(benches, bench, dense_kitchen, export);
criterion_main!(benches);
