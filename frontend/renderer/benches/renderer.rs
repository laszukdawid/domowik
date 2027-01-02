//! Renderer upload, DSW wire transport, and frame-submission costs (issue 0101 /
//! PERF-01). Timings are host-dependent and never a pass/fail gate; deterministic
//! work-counter invariants and DSW wire checks always run even on headless hosts.

#[path = "../../../crates/domowik-scene/benches/fixtures/dense_kitchen.rs"]
mod dense_kitchen;

use domowik_renderer::{orientation_fixture, Instance, Renderer, TextureData};
use std::collections::BTreeSet;
use std::hint::black_box;
use std::time::{Duration, Instant};

/// Nearest-rank percentile (`ceil(p/100 * n) - 1`), matching
/// `docs/BENCHMARK-INTERACTION.md`.
fn percentile(sorted: &[Duration], p: f64) -> Duration {
    assert!(!sorted.is_empty());
    let rank = ((p / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted[rank.min(sorted.len()) - 1]
}

fn measure_cpu<R>(iterations: usize, warmup: usize, mut body: impl FnMut() -> R) -> Vec<Duration> {
    for _ in 0..warmup {
        black_box(body());
    }
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        black_box(body());
        samples.push(start.elapsed());
    }
    samples.sort();
    samples
}

fn print_dist(label: &str, sorted: &[Duration]) {
    println!(
        "{label}: n={} p50={:?} p95={:?} p99={:?} max={:?}",
        sorted.len(),
        percentile(sorted, 50.0),
        percentile(sorted, 95.0),
        percentile(sorted, 99.0),
        sorted.last().copied().unwrap_or_default(),
    );
}

fn wire_frame_to_renderer_instances(frame: &domowik_scene_wire::Frame) -> Vec<Instance> {
    frame
        .instances
        .iter()
        .map(|i| Instance {
            mesh: frame.meshes[i.mesh as usize].0.clone(),
            matrix: i.matrix,
            normal_matrix: i.normal_matrix,
            color: i.color,
            transparent: i.transparent,
        })
        .collect()
}

fn bench_dense_kitchen_cpu() -> (
    dense_kitchen::DenseKitchenFixture,
    domowik_scene::Scene,
    Vec<u8>,
    Vec<u8>,
) {
    let fixture = dense_kitchen::build_fixture();
    assert_eq!(fixture.doc.walls.len(), dense_kitchen::EXPECTED_WALLS);
    assert_eq!(fixture.doc.openings.len(), dense_kitchen::EXPECTED_OPENINGS);
    assert_eq!(
        fixture.doc.asset_instances.len(),
        dense_kitchen::EXPECTED_FURNITURE_INSTANCES
    );
    assert_eq!(
        fixture.floors[&fixture.level_id].len(),
        dense_kitchen::EXPECTED_ROOMS
    );

    let ghosted = BTreeSet::new();
    let baseline = domowik_scene::build_with_floors(
        &fixture.doc,
        &[fixture.level_id],
        &ghosted,
        &fixture.model_heights,
        &fixture.floors,
    )
    .expect("dense-kitchen scene builds");

    const ITERS: usize = 25;
    const WARMUP: usize = 3;

    let full_build = measure_cpu(ITERS, WARMUP, || {
        domowik_scene::build(
            black_box(&fixture.doc),
            &[fixture.level_id],
            &ghosted,
            &fixture.model_heights,
        )
        .unwrap()
    });
    let cached_floors_build = measure_cpu(ITERS, WARMUP, || {
        domowik_scene::build_with_floors(
            black_box(&fixture.doc),
            &[fixture.level_id],
            &ghosted,
            &fixture.model_heights,
            &fixture.floors,
        )
        .unwrap()
    });

    let single = &fixture.dragged_asset_ids[..1];
    let mut scratch_nodes = baseline.nodes.clone();
    let pose_single = measure_cpu(ITERS * 4, WARMUP, || {
        scratch_nodes.clone_from(&baseline.nodes);
        dense_kitchen::apply_pose_only_update(
            &fixture,
            &mut scratch_nodes,
            baseline.origin_mm,
            black_box(single),
            black_box([120.0, -80.0]),
        )
    });
    let pose_group = measure_cpu(ITERS * 4, WARMUP, || {
        scratch_nodes.clone_from(&baseline.nodes);
        dense_kitchen::apply_pose_only_update(
            &fixture,
            &mut scratch_nodes,
            baseline.origin_mm,
            black_box(&fixture.dragged_asset_ids),
            black_box([120.0, -80.0]),
        )
    });

    let dsw1_full =
        dense_kitchen::encode_dsw_full(&baseline, &fixture.asset_meshes, false).unwrap();
    let dsw2_full = dense_kitchen::encode_dsw_full(&baseline, &fixture.asset_meshes, true).unwrap();
    let mut posed_nodes = baseline.nodes.clone();
    dense_kitchen::apply_pose_only_update(
        &fixture,
        &mut posed_nodes,
        baseline.origin_mm,
        single,
        [120.0, -80.0],
    );
    let dsw1_pose = dense_kitchen::encode_dsw_pose_only(&baseline, &posed_nodes, 1).unwrap();

    let dsw1_enc = measure_cpu(ITERS, WARMUP, || {
        dense_kitchen::encode_dsw_full(
            black_box(&baseline),
            black_box(&fixture.asset_meshes),
            false,
        )
        .unwrap()
    });
    let dsw1_dec = measure_cpu(ITERS, WARMUP, || {
        domowik_scene_wire::decode(black_box(&dsw1_full)).unwrap()
    });
    let dsw2_enc = measure_cpu(ITERS, WARMUP, || {
        dense_kitchen::encode_dsw_full(black_box(&baseline), black_box(&fixture.asset_meshes), true)
            .unwrap()
    });
    let dsw2_dec = measure_cpu(ITERS, WARMUP, || {
        domowik_scene_wire::decode(black_box(&dsw2_full)).unwrap()
    });
    let pose_enc = measure_cpu(ITERS * 4, WARMUP, || {
        dense_kitchen::encode_dsw_pose_only(black_box(&baseline), black_box(&posed_nodes), 1)
            .unwrap()
    });
    let pose_dec = measure_cpu(ITERS * 4, WARMUP, || {
        domowik_scene_wire::decode(black_box(&dsw1_pose)).unwrap()
    });

    let full_counters = dense_kitchen::full_build_work_counters(&fixture, &baseline);
    let pose_counters = dense_kitchen::pose_only_work_counters(&posed_nodes);

    println!(
        "dense_kitchen fixture: {} walls, {} openings, {} rooms, {} assets, {} scene nodes",
        fixture.doc.walls.len(),
        fixture.doc.openings.len(),
        fixture.floors[&fixture.level_id].len(),
        fixture.doc.asset_instances.len(),
        baseline.nodes.len(),
    );
    println!(
        "dense_kitchen DSW sizes: dsw1_full={} B, dsw2_textured_full={} B, dsw1_pose_only={} B ({:.1}% of dsw1_full)",
        dsw1_full.len(),
        dsw2_full.len(),
        dsw1_pose.len(),
        dsw1_pose.len() as f64 * 100.0 / dsw1_full.len() as f64,
    );
    println!("dense_kitchen full_build counters: {full_counters:?}");
    println!("dense_kitchen pose_only counters: {pose_counters:?}");
    print_dist("dense_kitchen / full_scene_build", &full_build);
    print_dist(
        "dense_kitchen / full_scene_build_cached_floors",
        &cached_floors_build,
    );
    print_dist("dense_kitchen / pose_only_single_asset", &pose_single);
    print_dist("dense_kitchen / pose_only_group_10_assets", &pose_group);
    print_dist("dense_kitchen / dsw1_encode_full", &dsw1_enc);
    print_dist("dense_kitchen / dsw1_decode_full", &dsw1_dec);
    print_dist("dense_kitchen / dsw2_encode_textured_full", &dsw2_enc);
    print_dist("dense_kitchen / dsw2_decode_textured_full", &dsw2_dec);
    print_dist("dense_kitchen / dsw1_encode_pose_only", &pose_enc);
    print_dist("dense_kitchen / dsw1_decode_pose_only", &pose_dec);

    (fixture, baseline, dsw2_full, dsw1_pose)
}

fn main() {
    let (_fixture, _scene, dsw2_full, dsw1_pose) = bench_dense_kitchen_cpu();

    let mut r = match Renderer::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SKIPPED GPU stage: {e}");
            return;
        }
    };

    // Dense-kitchen GPU upload (cold full vs warm pose-only) and frame submit.
    let decoded_full = domowik_scene_wire::decode(&dsw2_full).expect("decode DSW2");
    let full_instances = wire_frame_to_renderer_instances(&decoded_full);
    let decoded_pose = domowik_scene_wire::decode(&dsw1_pose).expect("decode DSW1 pose");
    let pose_instances = wire_frame_to_renderer_instances(&decoded_pose);

    let start = Instant::now();
    r.set_scene_textured(
        decoded_full
            .meshes
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice())),
        &full_instances,
        decoded_full.textures.iter().map(|(k, t)| {
            (
                k.as_str(),
                TextureData {
                    width: t.width,
                    height: t.height,
                    layers: t.layers,
                    rgba: &t.rgba,
                    coordinates: &t.coordinates,
                },
            )
        }),
    )
    .expect("dense-kitchen GPU upload");
    println!(
        "GPU dense_kitchen cold set_scene_textured ({} meshes, {} textures, {} instances): {:?}",
        decoded_full.meshes.len(),
        decoded_full.textures.len(),
        full_instances.len(),
        start.elapsed()
    );
    let before_pose = r.stats();
    let pose_gpu_samples = measure_cpu(50, 5, || {
        r.set_scene(std::iter::empty::<(&str, &[f32])>(), &pose_instances)
            .expect("dense-kitchen pose-only update");
    });
    let after_pose = r.stats();
    assert_eq!(
        after_pose.mesh_uploads, before_pose.mesh_uploads,
        "pose-only GPU updates must not re-upload meshes"
    );
    print_dist("GPU dense_kitchen pose_only set_scene", &pose_gpu_samples);

    let target = r.offscreen(1920, 1080);
    let view = target.create_view(&Default::default());
    let camera = domowik_renderer::gl_to_webgpu_depth([
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., -1., -1., 0., 0., -0.2, 0.,
    ]);
    let mut kitchen_frames = Vec::with_capacity(100);
    for _ in 0..100 {
        let start = Instant::now();
        let index = r.render(&view, 1920, 1080, &camera).unwrap();
        r.wait(index).unwrap();
        kitchen_frames.push(start.elapsed());
    }
    kitchen_frames.sort();
    print_dist(
        "GPU dense_kitchen 1920x1080 submit-to-complete",
        &kitchen_frames,
    );
    println!("GPU dense_kitchen stats: {:?}", r.stats());

    // 1,000 shared instances: the representative-corpus scale of 0033.
    r.reset();
    let (mesh, base) = orientation_fixture();
    let instances: Vec<Instance> = (0..1000)
        .map(|k| {
            let mut i = base[k % 2].clone();
            i.matrix[12] = (k % 40) as f32 * 0.05 - 1.0;
            i.matrix[13] = (k / 40) as f32 * 0.08 - 1.0;
            i
        })
        .collect();
    let start = Instant::now();
    r.set_scene([("diagnostic:orientation", mesh.as_slice())], &instances)
        .unwrap();
    println!("set_scene (1 mesh, 1000 instances): {:?}", start.elapsed());
    let start = Instant::now();
    for _ in 0..100 {
        r.set_scene([("diagnostic:orientation", mesh.as_slice())], &instances)
            .unwrap();
    }
    println!(
        "set_scene unchanged mesh, mean: {:?}",
        start.elapsed() / 100
    );
    let mut samples = Vec::new();
    for _ in 0..200 {
        let start = Instant::now();
        let index = r.render(&view, 1920, 1080, &camera).unwrap();
        r.wait(index).unwrap();
        samples.push(start.elapsed());
    }
    samples.sort();
    print_dist("1920x1080 frame, submit to GPU complete", &samples);
}
