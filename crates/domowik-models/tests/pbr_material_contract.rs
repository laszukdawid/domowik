//! Contract tests for glTF scalar PBR material retention (`metallicFactor`,
//! `roughnessFactor`, `emissiveFactor`), legacy matte defaults, packed
//! `Unorm8x4` per-vertex transport bytes, multi-material preservation, clamping,
//! and LOD fallback parity.
mod support;

use domowik_format::appearance::{MaterialColors, RgbColor};
use domowik_models::appearance::{
    LEGACY_DEFAULT_MATERIAL_BYTES, MATERIAL_BYTES_PER_VERTEX, MATERIAL_FLAG_PBR,
};
use domowik_models::{mesh, mesh_with_budget, MeshLodMethod};
use serde_json::{json, Value};

struct GlbBuilder {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl GlbBuilder {
    fn new() -> Self {
        Self {
            bin: Vec::new(),
            views: Vec::new(),
            accessors: Vec::new(),
        }
    }

    fn push_bytes(&mut self, data: &[u8]) -> usize {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let id = self.views.len();
        self.views.push(json!({
            "buffer": 0,
            "byteOffset": self.bin.len(),
            "byteLength": data.len(),
        }));
        self.bin.extend_from_slice(data);
        id
    }

    fn push_vec3_f32(&mut self, values: &[[f32; 3]]) -> usize {
        let bytes: Vec<u8> = values
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let view = self.push_bytes(&bytes);
        let id = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": 5126,
            "type": "VEC3",
            "count": values.len(),
        }));
        id
    }

    fn push_indices_u32(&mut self, indices: &[u32]) -> usize {
        let bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
        let view = self.push_bytes(&bytes);
        let id = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": 5125,
            "type": "SCALAR",
            "count": indices.len(),
        }));
        id
    }
}

fn single_triangle_glb(materials: Value, prim_material: Option<usize>) -> Vec<u8> {
    let mut b = GlbBuilder::new();
    let pos = b.push_vec3_f32(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 1.0]]);
    let idx = b.push_indices_u32(&[0, 1, 2]);
    let mut prim = json!({
        "attributes": {"POSITION": pos},
        "indices": idx,
    });
    if let Some(m) = prim_material {
        prim["material"] = json!(m);
    }
    let mut j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [prim]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    if !materials.is_null() {
        j["materials"] = materials;
    }
    support::pack(&j, &b.bin)
}

#[test]
fn gltf_explicit_and_omitted_pbr_factors_pack_to_exact_unorm8x4_bytes() {
    // Explicit chrome + warm emissive.
    let chrome_glb = single_triangle_glb(
        json!([{
            "name": "BrushedChrome",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.85, 0.85, 0.88, 1.0],
                "metallicFactor": 0.96,
                "roughnessFactor": 0.13
            },
            "emissiveFactor": [0.2, 0.4, 0.8]
        }]),
        Some(0),
    );
    let m = mesh(&chrome_glb).expect("chrome GLB decodes");
    assert_eq!(m.triangles, 1);
    assert_eq!(m.lod_method, MeshLodMethod::Exact);
    let mat_bytes = m
        .material_bytes
        .as_ref()
        .expect("authored glTF carries material_bytes");
    assert_eq!(mat_bytes.len(), 3 * MATERIAL_BYTES_PER_VERTEX);
    let expected = [
        (0.96f64 * 255.0).round() as u8, // 245
        (0.13f64 * 255.0).round() as u8, // 33
        0,
        MATERIAL_FLAG_PBR,
        (0.2f64 * 255.0).round() as u8, // 51
        (0.4f64 * 255.0).round() as u8, // 102
        (0.8f64 * 255.0).round() as u8, // 204
        0,
    ];
    for v in 0..3 {
        assert_eq!(&mat_bytes[v * 8..(v + 1) * 8], &expected);
    }
    let pbr = m.materials[0]
        .pbr
        .expect("ModelMaterial carries PbrMaterial");
    assert!((pbr.metallic_factor - 0.96).abs() < 1e-12);
    assert!((pbr.roughness_factor - 0.13).abs() < 1e-12);
    assert_eq!(pbr.emissive_factor, [0.2, 0.4, 0.8]);
    assert!(pbr.pbr_enabled);

    // Omitted metallicFactor/roughnessFactor/emissiveFactor follow glTF 2.0
    // defaults (1.0, 1.0, [0, 0, 0]) both when pbrMetallicRoughness is empty
    // and when pbrMetallicRoughness itself is omitted.
    for mats in [
        json!([{"name": "EmptyPbr", "pbrMetallicRoughness": {}}]),
        json!([{"name": "BareMaterial"}]),
    ] {
        let omitted_glb = single_triangle_glb(mats, Some(0));
        let omitted = mesh(&omitted_glb).expect("omitted defaults decode");
        let pbr = omitted.materials[0].pbr.expect("pbr present");
        assert_eq!(pbr.metallic_factor, 1.0);
        assert_eq!(pbr.roughness_factor, 1.0);
        assert_eq!(pbr.emissive_factor, [0.0, 0.0, 0.0]);
        assert!(pbr.pbr_enabled);
        let bytes = omitted.material_bytes.as_ref().expect("material bytes");
        assert_eq!(&bytes[..8], &[255, 255, 0, MATERIAL_FLAG_PBR, 0, 0, 0, 0]);
    }
}

#[test]
fn gltf_out_of_range_factors_clamp_and_invalid_types_fail() {
    let clamped_glb = single_triangle_glb(
        json!([{
            "name": "Clamped",
            "pbrMetallicRoughness": {
                "metallicFactor": 1.85,
                "roughnessFactor": -0.3
            },
            "emissiveFactor": [2.5, -0.25, 0.5]
        }]),
        Some(0),
    );
    let m = mesh(&clamped_glb).expect("out-of-range finite factors clamp");
    let pbr = m.materials[0].pbr.expect("pbr");
    assert_eq!(pbr.metallic_factor, 1.0);
    assert_eq!(pbr.roughness_factor, 0.0);
    assert_eq!(pbr.emissive_factor, [1.0, 0.0, 0.5]);
    let bytes = m.material_bytes.as_ref().expect("material bytes");
    assert_eq!(&bytes[..8], &[255, 0, 0, MATERIAL_FLAG_PBR, 255, 0, 128, 0]);

    let bad_metallic = single_triangle_glb(
        json!([{"pbrMetallicRoughness": {"metallicFactor": "shiny"}}]),
        Some(0),
    );
    assert!(mesh(&bad_metallic).is_err());

    let bad_emissive = single_triangle_glb(json!([{"emissiveFactor": [1.0, 0.0]}]), Some(0));
    assert!(mesh(&bad_emissive).is_err());
}

#[test]
fn multi_material_primitives_and_unmaterialized_fallback_are_preserved() {
    let mut b = GlbBuilder::new();
    let p0 = b.push_vec3_f32(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.5, 1.0]]);
    let p1 = b.push_vec3_f32(&[[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 0.5, 1.0]]);
    let p2 = b.push_vec3_f32(&[[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 0.5, 1.0]]);
    let p3 = b.push_vec3_f32(&[[3.0, 0.0, 0.0], [4.0, 0.0, 0.0], [3.0, 0.5, 1.0]]);
    let idx = b.push_indices_u32(&[0, 1, 2]);
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "materials": [
            {
                "name": "Chrome",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.9, 0.9, 0.92, 1.0],
                    "metallicFactor": 0.96,
                    "roughnessFactor": 0.13
                }
            },
            {
                "name": "MatteOak",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.5, 0.35, 0.2, 1.0],
                    "metallicFactor": 0.0,
                    "roughnessFactor": 0.85
                }
            },
            {
                "name": "LampBulb",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.1, 0.1, 0.1, 1.0],
                    "metallicFactor": 0.0,
                    "roughnessFactor": 0.4
                },
                "emissiveFactor": [1.0, 0.8, 0.4]
            }
        ],
        "meshes": [{
            "primitives": [
                {"material": 0, "attributes": {"POSITION": p0}, "indices": idx},
                {"material": 1, "attributes": {"POSITION": p1}, "indices": idx},
                {"material": 2, "attributes": {"POSITION": p2}, "indices": idx},
                {"attributes": {"POSITION": p3}, "indices": idx}
            ]
        }],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let glb = support::pack(&j, &b.bin);
    let m = mesh(&glb).expect("multi-material GLB decodes");
    assert_eq!(m.triangles, 4);
    let mat_bytes = m.material_bytes.as_ref().expect("material bytes");
    assert_eq!(mat_bytes.len(), 4 * 3 * MATERIAL_BYTES_PER_VERTEX);

    // Triangle 0: Chrome
    assert_eq!(
        &mat_bytes[0..8],
        &[245, 33, 0, MATERIAL_FLAG_PBR, 0, 0, 0, 0]
    );
    // Triangle 1: MatteOak
    assert_eq!(
        &mat_bytes[24..32],
        &[0, 217, 0, MATERIAL_FLAG_PBR, 0, 0, 0, 0]
    );
    // Triangle 2: LampBulb
    assert_eq!(
        &mat_bytes[48..56],
        &[0, 102, 0, MATERIAL_FLAG_PBR, 255, 204, 102, 0]
    );
    // Triangle 3: unmaterialized primitive preserves legacy matte flags = 0
    assert_eq!(&mat_bytes[72..80], &LEGACY_DEFAULT_MATERIAL_BYTES);

    // Recoloring preserves per-vertex PBR material bytes and cache_bytes counts them.
    let before_cache = m.cache_bytes();
    let recolored = m.recolored(&MaterialColors::from([(
        "gltf:1".to_owned(),
        RgbColor([0x22, 0x44, 0x66]),
    )]));
    assert_eq!(recolored.material_bytes, m.material_bytes);
    assert_eq!(recolored.cache_bytes(), before_cache);
}

#[test]
fn non_pbr_models_and_unmaterialized_glbs_omit_material_bytes() {
    let bare_glb = single_triangle_glb(Value::Null, None);
    let m = mesh(&bare_glb).expect("unmaterialized GLB");
    assert!(m.material_bytes.is_none());
    assert!(m.materials[0].pbr.is_none());
    assert_eq!(m.materials[0].packed_bytes(), LEGACY_DEFAULT_MATERIAL_BYTES);

    let obj = b"v 0 0 0\nv 1 0 0\nv 0 1 1\nf 1 2 3\n";
    let obj_mesh = mesh(obj).expect("OBJ");
    assert!(obj_mesh.material_bytes.is_none());
    assert!(obj_mesh.materials[0].pbr.is_none());
}

#[test]
fn simplified_lod_fallback_preserves_per_vertex_pbr_material_bytes() {
    // Build 140 distinct triangles across 2 PBR materials and force simplification
    // with budget = 100.
    let mut b = GlbBuilder::new();
    let mut pos0 = Vec::new();
    let mut idx0 = Vec::new();
    let mut pos1 = Vec::new();
    let mut idx1 = Vec::new();
    for i in 0..70u32 {
        let x = i as f32 * 0.1;
        let base = pos0.len() as u32;
        pos0.extend_from_slice(&[[x, 0.0, 0.0], [x + 0.08, 0.0, 0.0], [x + 0.04, 0.5, 0.5]]);
        idx0.extend_from_slice(&[base, base + 1, base + 2]);
        let base1 = pos1.len() as u32;
        pos1.extend_from_slice(&[[x, 0.0, 1.0], [x + 0.08, 0.0, 1.0], [x + 0.04, 0.5, 1.5]]);
        idx1.extend_from_slice(&[base1, base1 + 1, base1 + 2]);
    }
    let p0 = b.push_vec3_f32(&pos0);
    let i0 = b.push_indices_u32(&idx0);
    let p1 = b.push_vec3_f32(&pos1);
    let i1 = b.push_indices_u32(&idx1);
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "materials": [
            {"pbrMetallicRoughness": {"metallicFactor": 0.9, "roughnessFactor": 0.2}},
            {"pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 0.8}, "emissiveFactor": [0.5, 0.0, 0.0]}
        ],
        "meshes": [{
            "primitives": [
                {"material": 0, "attributes": {"POSITION": p0}, "indices": i0},
                {"material": 1, "attributes": {"POSITION": p1}, "indices": i1}
            ]
        }],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let glb = support::pack(&j, &b.bin);
    let m = mesh_with_budget(&glb, 100).expect("simplified PBR GLB");
    assert_eq!(m.lod_method, MeshLodMethod::Simplified);
    assert!(m.triangles > 0 && m.triangles <= 100);
    let mat_bytes = m
        .material_bytes
        .as_ref()
        .expect("simplified keeps PBR bytes");
    assert_eq!(mat_bytes.len(), m.triangles * 3 * MATERIAL_BYTES_PER_VERTEX);
    for (tri_idx, &mat_idx) in m.triangle_materials.iter().enumerate() {
        let expected = m.materials[mat_idx].packed_bytes();
        for v in 0..3 {
            let off = (tri_idx * 3 + v) * MATERIAL_BYTES_PER_VERTEX;
            assert_eq!(&mat_bytes[off..off + 8], &expected);
        }
    }
}
