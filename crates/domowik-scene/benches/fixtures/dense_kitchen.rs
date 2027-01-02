//! Pure synthetic Apache-2.0 procedural dense-kitchen benchmark fixture.
//!
//! Represents an interactive multi-room kitchen floor plan (18 walls, 7 openings,
//! 3 enclosed rooms, 50 furniture/appliance instances mixing parametric and
//! textured model geometry) generated entirely from deterministic code with
//! zero personal plans or third-party assets.

#![allow(dead_code)]

use domowik_format::{
    AssetInstance, AssetRole, AssetSource, Document, InstanceTransform, JoinMember, Level, Opening,
    ParametricAsset, Point, Role, Wall, WallJoin,
};
use domowik_geometry::{polygon::Polygon, walls};
use domowik_scene::{
    asset_base_mesh_key, asset_pose, contact_shadow_matrices, should_emit_contact_shadow, Node,
    Scene, VERTEX_FLOATS,
};
use domowik_scene_wire::{self as wire, Header, Instance as WireInstance, Texture as WireTexture};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

pub const EXPECTED_WALLS: usize = 18;
pub const EXPECTED_OPENINGS: usize = 7;
pub const EXPECTED_ROOMS: usize = 3;
pub const EXPECTED_FURNITURE_INSTANCES: usize = 50;

/// Deterministic work counters mirroring `frontend/lib/benchmark_stats.dart`
/// (`WorkCounters`) for headless CI invariant checks and benchmark summaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkCounters {
    pub full_scene_builds: u64,
    pub pose_only_updates: u64,
    pub model_decodes: u64,
    pub parametric_meshes_generated: u64,
    pub mesh_upload_bytes: u64,
    pub texture_upload_bytes: u64,
    pub instance_upload_bytes: u64,
    pub shadow_map_draws: u64,
    pub cache_hits: u64,
    pub cache_evictions: u64,
    pub pending_asset_queue_depth: u64,
}

/// One synthetic model mesh (normalized to `[-0.5, 0.5]` in X/Z and
/// `[0, height_ratio]` in Y) plus an optional procedural RGBA8 texture array.
#[derive(Clone, Debug)]
pub struct FixtureMesh {
    pub vertices: Vec<f32>,
    pub height_ratio: f64,
    pub texture: Option<WireTexture>,
}

/// Complete deterministic dense-kitchen benchmark fixture and precomputed caches.
pub struct DenseKitchenFixture {
    pub doc: Document,
    pub level_id: Uuid,
    pub floors: BTreeMap<Uuid, Vec<Polygon>>,
    pub model_heights: BTreeMap<String, f64>,
    pub asset_meshes: BTreeMap<String, FixtureMesh>,
    pub parametric_meshes_generated: u64,
    pub synthetic_model_decodes: u64,
    pub cache_hits: u64,
    pub dragged_asset_ids: Vec<Uuid>,
}

/// Deterministic UUIDv7 generator (fixed sequence, zero wall-clock reads).
struct DeterministicIds {
    seq: u64,
    state: u64,
}

impl DeterministicIds {
    fn new(seed: u64) -> Self {
        Self {
            seq: 1,
            state: seed ^ 0x9e37_79b9_7f4a_7c15,
        }
    }

    fn next_u32(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.state >> 32) as u32
    }

    fn mint(&mut self) -> Uuid {
        let seq = self.seq;
        self.seq += 1;
        let mut b = [0u8; 16];
        b[0] = (seq >> 40) as u8;
        b[1] = (seq >> 32) as u8;
        b[2] = (seq >> 24) as u8;
        b[3] = (seq >> 16) as u8;
        b[4] = (seq >> 8) as u8;
        b[5] = seq as u8;
        let r = self.next_u32();
        b[6] = 0x70 | ((r >> 24) as u8 & 0x0f);
        b[7] = (r >> 16) as u8;
        b[8] = 0x80 | ((r >> 8) as u8 & 0x3f);
        b[9] = r as u8;
        for byte in b.iter_mut().skip(10) {
            *byte = self.next_u32() as u8;
        }
        Uuid::from_bytes(b)
    }
}

/// Builds a synthetic procedural box-stack mesh with `segments` stacked/beveled
/// prisms (`segments * 12` triangles), normalized to X/Z in `[-0.5, 0.5]` and
/// Y in `[0, height_ratio]`, plus a deterministic `64x64` RGBA8 texture array.
fn procedural_textured_model(
    seed: u8,
    segments: usize,
    height_ratio: f64,
    base_rgb: [f32; 3],
) -> FixtureMesh {
    let mut vertices = Vec::with_capacity(segments * 12 * 3 * VERTEX_FLOATS);
    let mut coordinates = Vec::with_capacity(segments * 12 * 3 * 5);
    let h_step = height_ratio as f32 / segments as f32;
    for s in 0..segments {
        let inset = if s % 2 == 1 { 0.03 } else { 0.0 };
        let lo = -0.5 + inset;
        let hi = 0.5 - inset;
        let y0 = s as f32 * h_step;
        let y1 = (s + 1) as f32 * h_step;
        let p = [
            [lo, y0, lo],
            [hi, y0, lo],
            [hi, y1, lo],
            [lo, y1, lo],
            [lo, y0, hi],
            [hi, y0, hi],
            [hi, y1, hi],
            [lo, y1, hi],
        ];
        let faces = [
            ([0, 3, 2, 1], [0.0, 0.0, -1.0]),
            ([4, 5, 6, 7], [0.0, 0.0, 1.0]),
            ([0, 4, 7, 3], [-1.0, 0.0, 0.0]),
            ([1, 2, 6, 5], [1.0, 0.0, 0.0]),
            ([3, 7, 6, 2], [0.0, 1.0, 0.0]),
            ([0, 1, 5, 4], [0.0, -1.0, 0.0]),
        ];
        let quad_uvs = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        for (face, normal) in faces {
            for idx in [0usize, 1, 2, 0, 2, 3] {
                vertices.extend(p[face[idx]]);
                vertices.extend(normal);
                vertices.extend([base_rgb[0], base_rgb[1], base_rgb[2], 1.0]);
                let uv = quad_uvs[idx];
                coordinates.extend([uv[0], uv[1], 0.0, 0.0, 0.0]);
            }
        }
    }
    const TEX_EDGE: u32 = 64;
    let mut rgba = Vec::with_capacity((TEX_EDGE * TEX_EDGE * 4) as usize);
    for y in 0..TEX_EDGE {
        for x in 0..TEX_EDGE {
            let stripe = ((x / 8) ^ (y / 8)) & 1;
            let shade: u8 = if stripe == 0 { 220 } else { 196 };
            rgba.push(shade.saturating_sub(seed.wrapping_mul(7)));
            rgba.push(shade.saturating_sub(seed.wrapping_mul(5)));
            rgba.push(shade.saturating_sub(seed.wrapping_mul(3)));
            rgba.push(255);
        }
    }
    FixtureMesh {
        vertices,
        height_ratio,
        texture: Some(WireTexture {
            width: TEX_EDGE,
            height: TEX_EDGE,
            layers: 1,
            rgba,
            coordinates,
        }),
    }
}

/// Constructs the deterministic Apache-2.0 dense-kitchen fixture:
/// - 18 walls joined into 3 enclosed rooms (main kitchen, pantry, breakfast nook)
///   plus non-enclosing architectural return/peninsula nib walls
/// - 7 openings (3 doors, 4 windows)
/// - 50 furniture/appliance instances (30 parametric across 6 archetypes +
///   20 synthetic textured model instances across 4 procedural models)
pub fn build_fixture() -> DenseKitchenFixture {
    let mut ids = DeterministicIds::new(0xD000_0050_0018_0007);
    let mut doc = Document::new();
    let level_id = ids.mint();
    let mut level = Level::new("Ground Floor");
    level.id = level_id;
    level.elevation_mm = 0.0;
    level.floor_thickness_mm = 200.0;
    level.default_wall_height_mm = 2700.0;
    level.default_ceiling_height_mm = 2700.0;
    doc.levels.push(level);

    // 18 walls forming 3 clean enclosed rooms:
    // - Kitchen:        [0, 6000] x [0, 6000] (with open alcove & peninsula nibs)
    // - Pantry:         [6000, 9000] x [0, 3000]
    // - Breakfast Nook: [6000, 9000] x [3000, 6000]
    const EXT: f64 = 200.0;
    const INT: f64 = 120.0;
    const H: f64 = 2700.0;
    struct WallSpec {
        start: (i64, i64),
        end: (i64, i64),
        thickness_mm: f64,
    }
    let wall_specs: [WallSpec; EXPECTED_WALLS] = [
        // Exterior perimeter (10 walls)
        WallSpec {
            start: (0, 0),
            end: (3000, 0),
            thickness_mm: EXT,
        }, // 0: kitchen south-west
        WallSpec {
            start: (3000, 0),
            end: (6000, 0),
            thickness_mm: EXT,
        }, // 1: kitchen south-east
        WallSpec {
            start: (6000, 0),
            end: (9000, 0),
            thickness_mm: EXT,
        }, // 2: pantry south
        WallSpec {
            start: (9000, 0),
            end: (9000, 3000),
            thickness_mm: EXT,
        }, // 3: pantry east
        WallSpec {
            start: (9000, 3000),
            end: (9000, 6000),
            thickness_mm: EXT,
        }, // 4: nook east
        WallSpec {
            start: (9000, 6000),
            end: (6000, 6000),
            thickness_mm: EXT,
        }, // 5: nook north
        WallSpec {
            start: (6000, 6000),
            end: (3000, 6000),
            thickness_mm: EXT,
        }, // 6: kitchen north-east
        WallSpec {
            start: (3000, 6000),
            end: (0, 6000),
            thickness_mm: EXT,
        }, // 7: kitchen north-west
        WallSpec {
            start: (0, 6000),
            end: (0, 3000),
            thickness_mm: EXT,
        }, // 8: kitchen west-north
        WallSpec {
            start: (0, 3000),
            end: (0, 0),
            thickness_mm: EXT,
        }, // 9: kitchen west-south
        // Room-dividing interior partitions (3 walls)
        WallSpec {
            start: (6000, 0),
            end: (6000, 3000),
            thickness_mm: INT,
        }, // 10: kitchen / pantry
        WallSpec {
            start: (6000, 3000),
            end: (6000, 6000),
            thickness_mm: INT,
        }, // 11: kitchen / nook
        WallSpec {
            start: (6000, 3000),
            end: (9000, 3000),
            thickness_mm: INT,
        }, // 12: pantry / nook
        // Non-enclosing kitchen architectural nib & peninsula walls (5 walls)
        WallSpec {
            start: (0, 3000),
            end: (900, 3000),
            thickness_mm: INT,
        }, // 13: appliance alcove return
        WallSpec {
            start: (900, 3000),
            end: (900, 3600),
            thickness_mm: INT,
        }, // 14: appliance alcove wing
        WallSpec {
            start: (3000, 0),
            end: (3000, 1400),
            thickness_mm: INT,
        }, // 15: cooking peninsula return
        WallSpec {
            start: (3000, 1400),
            end: (4200, 1400),
            thickness_mm: INT,
        }, // 16: cooking peninsula wing
        WallSpec {
            start: (3000, 6000),
            end: (3000, 5100),
            thickness_mm: INT,
        }, // 17: tall-cabinet enclosure nib
    ];

    let mut at_vertex: BTreeMap<(i64, i64), Vec<JoinMember>> = BTreeMap::new();
    let mut wall_ids = Vec::with_capacity(EXPECTED_WALLS);
    for spec in wall_specs {
        let id = ids.mint();
        wall_ids.push(id);
        let mut wall = Wall::new(
            level_id,
            Point::new(spec.start.0 as f64, spec.start.1 as f64),
            Point::new(spec.end.0 as f64, spec.end.1 as f64),
            spec.thickness_mm,
            H,
        );
        wall.id = id;
        doc.walls.push(wall);
        at_vertex
            .entry(spec.start)
            .or_default()
            .push(JoinMember::new(id, Role::Start));
        at_vertex
            .entry(spec.end)
            .or_default()
            .push(JoinMember::new(id, Role::End));
    }
    for members in at_vertex.into_values() {
        if members.len() >= 2 {
            let mut join = WallJoin::new(members);
            join.id = ids.mint();
            doc.joins.push(join);
        }
    }

    // 7 openings: 3 doors + 4 windows, centred on 3000 mm host segments.
    let opening_specs = [
        Opening::door(wall_ids[10], 0.5, 850.0, 2100.0, INT),
        Opening::door(wall_ids[11], 0.5, 1000.0, 2100.0, INT),
        Opening::door(wall_ids[9], 0.5, 900.0, 2100.0, EXT),
        Opening::window(wall_ids[0], 0.5, 1200.0, 1200.0, 1000.0, EXT),
        Opening::window(wall_ids[4], 0.5, 1400.0, 1300.0, 900.0, EXT),
        Opening::window(wall_ids[5], 0.5, 1400.0, 1300.0, 900.0, EXT),
        Opening::window(wall_ids[6], 0.5, 1300.0, 1200.0, 1000.0, EXT),
    ];
    for mut opening in opening_specs {
        opening.id = ids.mint();
        doc.openings.push(opening);
    }

    // 6 parametric furniture specs reused across 30 instances.
    let parametric_archetypes: [(&str, Option<&str>, [f64; 3]); 6] = [
        (
            "sideboard",
            Some("compact-sideboard"),
            [1200.0, 420.0, 800.0],
        ),
        ("dresser", None, [900.0, 480.0, 850.0]),
        ("bookcase", None, [800.0, 350.0, 2000.0]),
        ("table", None, [1400.0, 850.0, 750.0]),
        ("chair", None, [480.0, 500.0, 840.0]),
        ("stool", None, [380.0, 380.0, 680.0]),
    ];
    let parametric_specs: Vec<(ParametricAsset, [f64; 3])> = parametric_archetypes
        .iter()
        .map(|(arch, preset, dims)| {
            (
                ParametricAsset::from_archetype(arch, *preset)
                    .expect("synthetic archetype is valid"),
                *dims,
            )
        })
        .collect();

    struct SyntheticModelSpec {
        digest: String,
        segments: usize,
        height_ratio: f64,
        rgb: [f32; 3],
        dims_mm: [f64; 3],
    }

    // 4 synthetic procedural textured models reused across 20 instances.
    let synthetic_models = [
        SyntheticModelSpec {
            digest: format!("sha256:{}", "a1".repeat(32)),
            segments: 32, // 384 triangles
            height_ratio: 0.90,
            rgb: [0.86, 0.84, 0.80],
            dims_mm: [600.0, 600.0, 860.0],
        },
        SyntheticModelSpec {
            digest: format!("sha256:{}", "b2".repeat(32)),
            segments: 48, // 576 triangles
            height_ratio: 1.25,
            rgb: [0.78, 0.80, 0.82],
            dims_mm: [700.0, 650.0, 1850.0],
        },
        SyntheticModelSpec {
            digest: format!("sha256:{}", "c3".repeat(32)),
            segments: 40, // 480 triangles
            height_ratio: 0.85,
            rgb: [0.74, 0.72, 0.68],
            dims_mm: [900.0, 600.0, 900.0],
        },
        SyntheticModelSpec {
            digest: format!("sha256:{}", "d4".repeat(32)),
            segments: 24, // 288 triangles
            height_ratio: 0.75,
            rgb: [0.82, 0.76, 0.66],
            dims_mm: [800.0, 450.0, 720.0],
        },
    ];

    let mut asset_meshes: BTreeMap<String, FixtureMesh> = BTreeMap::new();
    let mut model_heights: BTreeMap<String, f64> = BTreeMap::new();
    let mut parametric_meshes_generated = 0u64;
    let mut synthetic_model_decodes = 0u64;

    for (spec, _) in &parametric_specs {
        let key = domowik_models::parametric::geometry_key(spec);
        let mesh = domowik_models::parametric::mesh(spec).expect("parametric synthesis succeeds");
        model_heights.insert(key.clone(), mesh.height_ratio);
        asset_meshes.insert(
            key,
            FixtureMesh {
                vertices: mesh.vertices,
                height_ratio: mesh.height_ratio,
                texture: None,
            },
        );
        parametric_meshes_generated += 1;
    }
    for (i, spec) in synthetic_models.iter().enumerate() {
        let mesh =
            procedural_textured_model((i + 1) as u8, spec.segments, spec.height_ratio, spec.rgb);
        model_heights.insert(spec.digest.clone(), mesh.height_ratio);
        asset_meshes.insert(spec.digest.clone(), mesh);
        synthetic_model_decodes += 1;
    }

    // Place 50 furniture & appliance instances deterministically across the 3 rooms:
    // - 30 in the main kitchen (perimeter cabinetry, island, appliances, stools)
    // - 10 in the pantry (shelving & storage units)
    // - 10 in the breakfast nook (dining table, chairs, sideboards)
    let mut dragged_asset_ids = Vec::with_capacity(10);
    let mut cache_hits = 0u64;
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();

    for i in 0..EXPECTED_FURNITURE_INSTANCES {
        let id = ids.mint();
        let (x, y, rot_deg) = if i < 30 {
            let col = (i % 6) as f64;
            let row = (i / 6) as f64;
            (
                1150.0 + col * 820.0,
                750.0 + row * 950.0,
                ((i % 4) * 90) as f64,
            )
        } else if i < 40 {
            let k = i - 30;
            let col = (k % 2) as f64;
            let row = (k / 2) as f64;
            (6650.0 + col * 1500.0, 550.0 + row * 470.0, 90.0)
        } else {
            let k = i - 40;
            let col = (k % 2) as f64;
            let row = (k / 2) as f64;
            (6700.0 + col * 1450.0, 3550.0 + row * 470.0, 0.0)
        };
        let (source, dims, label) = if i < 30 {
            let (ref spec, dims) = parametric_specs[i % parametric_specs.len()];
            (
                AssetSource::Parametric {
                    spec: Box::new(spec.clone()),
                },
                dims,
                format!("Synthetic Fixture P{:02}", i + 1),
            )
        } else {
            let spec = &synthetic_models[(i - 30) % synthetic_models.len()];
            (
                AssetSource::from_legacy_digest(spec.digest.clone()),
                spec.dims_mm,
                format!("Synthetic Appliance M{:02}", i - 29),
            )
        };
        let mut unknown = serde_json::Map::new();
        unknown.insert("editorDimensionsMm".to_owned(), json!(dims));
        let instance = AssetInstance {
            id,
            level_id,
            source,
            transform: InstanceTransform {
                translation_mm: [x, y],
                rotation_deg: rot_deg,
                scale_uniform: 1.0,
                ..Default::default()
            },
            display_name: Some(label),
            attachment: None,
            role: Some(AssetRole::Furniture),
            unknown,
        };
        if let Some(key) = asset_base_mesh_key(&instance) {
            if !seen_keys.insert(key) {
                cache_hits += 1;
            }
        }
        if i < 10 {
            dragged_asset_ids.push(id);
        }
        doc.asset_instances.push(instance);
    }

    let solids = walls::level_solids(&doc, level_id);
    let rooms = walls::plan(&solids.walls, &solids.joins).1;
    let floors = BTreeMap::from([(level_id, rooms)]);

    DenseKitchenFixture {
        doc,
        level_id,
        floors,
        model_heights,
        asset_meshes,
        parametric_meshes_generated,
        synthetic_model_decodes,
        cache_hits,
        dragged_asset_ids,
    }
}

/// Applies a warm pose-only update for `asset_ids` (moving each by `delta_mm`
/// and updating its matching `shadow:<id>` node) without rebuilding walls,
/// floors, or meshes. Mirrors `asset_library.rs` warm drag preview work.
pub fn apply_pose_only_update(
    fixture: &DenseKitchenFixture,
    nodes: &mut [Node],
    origin_mm: [f64; 2],
    asset_ids: &[Uuid],
    delta_mm: [f64; 2],
) -> usize {
    let level_elevation_mm = fixture
        .doc
        .level(fixture.level_id)
        .map_or(0.0, |l| l.elevation_mm);
    let mut updated = 0usize;
    for &id in asset_ids {
        let Some(orig) = fixture.doc.asset_instances.iter().find(|a| a.id == id) else {
            continue;
        };
        let mut moved = orig.clone();
        moved.transform.translation_mm[0] += delta_mm[0];
        moved.transform.translation_mm[1] += delta_mm[1];
        let id_str = id.to_string();
        let shadow_str = format!("shadow:{id_str}");
        let height_ratio = asset_base_mesh_key(&moved)
            .and_then(|k| fixture.model_heights.get(&k).copied())
            .filter(|h| *h > 0.0)
            .unwrap_or(1.0);
        let pose = asset_pose::placement_in_doc(
            &fixture.doc,
            &moved,
            origin_mm,
            level_elevation_mm,
            height_ratio,
        );
        let (mat, nmat) =
            asset_pose::matrices(pose.position_m, pose.scale_m, pose.angles_deg, height_ratio);
        for node in nodes.iter_mut() {
            if node.id == id_str {
                node.matrix = mat;
                node.normal_matrix = nmat;
                updated += 1;
            } else if node.id == shadow_str
                && should_emit_contact_shadow(&moved, &pose, level_elevation_mm)
            {
                let (smat, snmat) = contact_shadow_matrices(&pose, level_elevation_mm);
                node.matrix = smat;
                node.normal_matrix = snmat;
            }
        }
    }
    updated
}

/// Encodes `scene` + resolved asset meshes into a DSW1 (untextured) or DSW2
/// (textured) byte frame, matching `frontend/native/src/asset_library.rs`.
pub fn encode_dsw_full(
    scene: &Scene,
    asset_meshes: &BTreeMap<String, FixtureMesh>,
    include_textures: bool,
) -> Result<Vec<u8>, String> {
    let meshes: Vec<(&str, &[f32])> = scene
        .meshes
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .chain(scene.required_models.iter().filter_map(|key| {
            asset_meshes
                .get(key)
                .map(|m| (key.as_str(), m.vertices.as_slice()))
        }))
        .collect();
    let index: HashMap<&str, u32> = meshes
        .iter()
        .enumerate()
        .map(|(i, (k, _))| (*k, i as u32))
        .collect();
    let instances: Vec<WireInstance> = scene
        .nodes
        .iter()
        .filter_map(|n| {
            Some(WireInstance {
                mesh: *index.get(n.mesh.as_str())?,
                transparent: n.transparent,
                matrix: n.matrix,
                normal_matrix: n.normal_matrix,
                color: n.color,
            })
        })
        .collect();
    let header = Header {
        origin_mm: scene.origin_mm,
        center: scene.center,
        radius: scene.radius,
        diagnostics: scene.diagnostics.clone(),
        extra: serde_json::Map::from_iter([
            ("instanceOnly".into(), json!(false)),
            ("sceneToken".into(), json!(1)),
            ("poseVersion".into(), json!(0)),
        ]),
        ..Default::default()
    };
    if !include_textures {
        return wire::encode(header, meshes, &instances);
    }
    let textures: BTreeMap<String, WireTexture> = asset_meshes
        .iter()
        .filter(|(k, _)| index.contains_key(k.as_str()))
        .filter_map(|(k, m)| m.texture.as_ref().map(|t| (k.clone(), t.clone())))
        .collect();
    wire::encode_textured(header, meshes, &instances, &textures)
}

/// Encodes a warm pose-only DSW1 frame (`instanceOnly: true`), sending mesh
/// keys with empty vertex slices so receivers reuse resident GPU geometry.
pub fn encode_dsw_pose_only(
    scene: &Scene,
    nodes: &[Node],
    pose_version: u64,
) -> Result<Vec<u8>, String> {
    let keys: BTreeSet<&str> = nodes.iter().map(|n| n.mesh.as_str()).collect();
    let meshes: Vec<(&str, &[f32])> = keys.into_iter().map(|k| (k, &[][..])).collect();
    let index: HashMap<&str, u32> = meshes
        .iter()
        .enumerate()
        .map(|(i, (k, _))| (*k, i as u32))
        .collect();
    let instances: Vec<WireInstance> = nodes
        .iter()
        .filter_map(|n| {
            Some(WireInstance {
                mesh: *index.get(n.mesh.as_str())?,
                transparent: n.transparent,
                matrix: n.matrix,
                normal_matrix: n.normal_matrix,
                color: n.color,
            })
        })
        .collect();
    let header = Header {
        origin_mm: scene.origin_mm,
        center: scene.center,
        radius: scene.radius,
        diagnostics: scene.diagnostics.clone(),
        extra: serde_json::Map::from_iter([
            ("instanceOnly".into(), json!(true)),
            ("sceneToken".into(), json!(1)),
            ("poseVersion".into(), json!(pose_version)),
        ]),
        ..Default::default()
    };
    wire::encode(header, meshes, &instances)
}

/// Computes deterministic GPU upload byte counts for a full scene build.
pub fn full_build_work_counters(fixture: &DenseKitchenFixture, scene: &Scene) -> WorkCounters {
    let scene_mesh_floats: usize = scene.meshes.values().map(Vec::len).sum();
    let model_mesh_floats: usize = scene
        .required_models
        .iter()
        .filter_map(|k| fixture.asset_meshes.get(k))
        .map(|m| m.vertices.len())
        .sum();
    let texture_bytes: usize = scene
        .required_models
        .iter()
        .filter_map(|k| fixture.asset_meshes.get(k))
        .filter_map(|m| m.texture.as_ref())
        .map(|t| t.rgba.len() + t.coordinates.len() * 4)
        .sum();
    let instance_bytes = scene.nodes.len() * wire::INSTANCE_FLOATS * 4;
    let shadow_draws = scene
        .nodes
        .iter()
        .filter(|n| n.mesh == domowik_scene::CONTACT_SHADOW_MESH)
        .count() as u64;
    WorkCounters {
        full_scene_builds: 1,
        pose_only_updates: 0,
        model_decodes: fixture.synthetic_model_decodes,
        parametric_meshes_generated: fixture.parametric_meshes_generated,
        mesh_upload_bytes: ((scene_mesh_floats + model_mesh_floats) * 4) as u64,
        texture_upload_bytes: texture_bytes as u64,
        instance_upload_bytes: instance_bytes as u64,
        shadow_map_draws: shadow_draws,
        cache_hits: fixture.cache_hits,
        cache_evictions: 0,
        pending_asset_queue_depth: 0,
    }
}

/// Computes deterministic work counters for one warm pose-only update
/// (`updated_assets` moved plus their matching contact shadows).
pub fn pose_only_work_counters(nodes: &[Node]) -> WorkCounters {
    let instance_bytes = nodes.len() * wire::INSTANCE_FLOATS * 4;
    let shadow_draws = nodes
        .iter()
        .filter(|n| n.mesh == domowik_scene::CONTACT_SHADOW_MESH)
        .count() as u64;
    WorkCounters {
        full_scene_builds: 0,
        pose_only_updates: 1,
        model_decodes: 0,
        parametric_meshes_generated: 0,
        mesh_upload_bytes: 0,
        texture_upload_bytes: 0,
        instance_upload_bytes: instance_bytes as u64,
        shadow_map_draws: shadow_draws,
        cache_hits: nodes.len() as u64,
        cache_evictions: 0,
        pending_asset_queue_depth: 0,
    }
}
