//! Contract tests for `domowik_models::inspect` asset preflight diagnostics.
mod support;

use domowik_models::{
    inspect_asset, inspect_asset_with_budget, inspect_glb, inspect_glb_detailed, MeshLodMethod,
    INTERACTIVE_TRIANGLE_BUDGET,
};
use image::ImageFormat;
use serde_json::{json, Value};
use std::io::Cursor;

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

    fn push_vec2_f32(&mut self, values: &[[f32; 2]]) -> usize {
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
            "type": "VEC2",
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

fn encode_solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn make_grid_glb(nx: usize, nz: usize, include_normals: bool) -> Vec<u8> {
    let mut positions = Vec::with_capacity((nx + 1) * (nz + 1));
    let mut normals = Vec::with_capacity((nx + 1) * (nz + 1));
    for iz in 0..=nz {
        for ix in 0..=nx {
            let x = ix as f32 / nx as f32 * 2.0;
            let z = iz as f32 / nz as f32 * 1.5;
            let y = 0.25 * (x * std::f32::consts::PI).sin() * (z * std::f32::consts::PI).cos();
            positions.push([x, y, z]);
            normals.push([0.0, 1.0, 0.0]);
        }
    }
    let mut indices = Vec::with_capacity(nx * nz * 6);
    let stride = (nx + 1) as u32;
    for iz in 0..nz {
        for ix in 0..nx {
            let i = iz as u32 * stride + ix as u32;
            indices.extend_from_slice(&[i, i + stride, i + 1, i + 1, i + stride, i + stride + 1]);
        }
    }
    let mut b = GlbBuilder::new();
    let pos_acc = b.push_vec3_f32(&positions);
    let idx_acc = b.push_indices_u32(&indices);
    let mut attrs = json!({"POSITION": pos_acc});
    if include_normals {
        let nrm_acc = b.push_vec3_f32(&normals);
        attrs["NORMAL"] = json!(nrm_acc);
    }
    let j = json!({
        "asset": {"version": "2.0", "copyright": "2027 Test Author"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [{"attributes": attrs, "indices": idx_acc}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    support::pack(&j, &b.bin)
}

fn make_clean_pbr_quad_glb(png_size: Option<(u32, u32)>) -> Vec<u8> {
    let mut b = GlbBuilder::new();
    let pos = b.push_vec3_f32(&[
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.5, 1.0],
        [1.0, 0.5, 1.0],
    ]);
    let nrm = b.push_vec3_f32(&[
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ]);
    let uv = b.push_vec2_f32(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
    let idx = b.push_indices_u32(&[0, 2, 1, 1, 2, 3]);

    let mut pbr = json!({
        "baseColorFactor": [0.9, 0.85, 0.8, 1.0],
        "metallicFactor": 0.15,
        "roughnessFactor": 0.55,
    });
    let mut images = Vec::new();
    let mut textures = Vec::new();
    if let Some((w, h)) = png_size {
        let png = encode_solid_png(w, h, [180, 150, 120, 255]);
        let img_view = b.push_bytes(&png);
        images.push(json!({"mimeType": "image/png", "bufferView": img_view}));
        textures.push(json!({"source": 0}));
        pbr["baseColorTexture"] = json!({"index": 0});
    }

    let mut root = json!({
        "asset": {"version": "2.0", "copyright": "2027 Clean Maker"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "materials": [{"name": "BrushedOak", "pbrMetallicRoughness": pbr}],
        "meshes": [{"primitives": [{
            "material": 0,
            "attributes": {"POSITION": pos, "NORMAL": nrm, "TEXCOORD_0": uv},
            "indices": idx,
        }]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    if !images.is_empty() {
        root["images"] = json!(images);
        root["textures"] = json!(textures);
    }
    support::pack(&root, &b.bin)
}

#[test]
fn clean_under_budget_pbr_glb_with_normals_reports_exact_and_no_warnings() {
    let bytes = make_clean_pbr_quad_glb(Some((16, 16)));
    let report = inspect_asset(&bytes).expect("clean PBR GLB inspects");
    assert_eq!(report.source_bytes, bytes.len());
    assert_eq!(report.source_triangles, 2);
    assert_eq!(report.texture_layers, 1);
    assert_eq!(report.texture_dimensions, Some([16, 16]));
    assert_eq!(report.decoded_texture_bytes, 16 * 16 * 4);
    assert_eq!(report.material_count, 1);
    assert!(report.has_normals);
    assert!(report.has_pbr_factors);
    assert_eq!(
        report.interactive_lod.requested_triangles,
        INTERACTIVE_TRIANGLE_BUDGET
    );
    assert_eq!(report.interactive_lod.retained_triangles, 2);
    assert_eq!(report.interactive_lod.method, MeshLodMethod::Exact);
    assert!(report.unsupported_features.is_empty());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    // Verify exact camelCase JSON schema.
    let v = serde_json::to_value(&report).unwrap();
    assert_eq!(v["sourceBytes"], bytes.len());
    assert_eq!(v["sourceTriangles"], 2);
    assert_eq!(v["textureLayers"], 1);
    assert_eq!(v["textureDimensions"], json!([16, 16]));
    assert_eq!(v["decodedTextureBytes"], 1024);
    assert_eq!(v["materialCount"], 1);
    assert_eq!(v["hasNormals"], true);
    assert_eq!(v["hasPbrFactors"], true);
    assert_eq!(v["interactiveLod"]["requestedTriangles"], 20_000);
    assert_eq!(v["interactiveLod"]["retainedTriangles"], 2);
    assert_eq!(v["interactiveLod"]["method"], "exact");
    assert_eq!(v["unsupportedFeatures"], json!([]));
    assert_eq!(v["warnings"], json!([]));
}

#[test]
fn over_budget_glb_reports_simplified_lod_and_emits_warning() {
    // 110x110 grid = 24,200 source triangles (> default 20,000 budget).
    let glb_24k = make_grid_glb(110, 110, true);
    let report = inspect_asset(&glb_24k).expect("24k GLB inspects");
    assert_eq!(report.source_triangles, 24_200);
    assert_eq!(report.interactive_lod.requested_triangles, 20_000);
    assert!(report.interactive_lod.retained_triangles <= 20_000);
    assert_eq!(report.interactive_lod.method, MeshLodMethod::Simplified);
    assert!(report.has_normals);
    assert!(
        report.warnings.iter().any(|w| w.contains("simplified")),
        "{:?}",
        report.warnings
    );

    // Smaller 288-triangle mesh at custom budget 200 also simplifies cleanly.
    let glb_288 = make_grid_glb(12, 12, true);
    let custom = inspect_asset_with_budget(&glb_288, 200).expect("custom budget inspects");
    assert_eq!(custom.source_triangles, 288);
    assert_eq!(custom.interactive_lod.requested_triangles, 200);
    assert!(custom.interactive_lod.retained_triangles <= 200);
    assert_eq!(custom.interactive_lod.method, MeshLodMethod::Simplified);
    assert!(custom.warnings.iter().any(|w| w.contains("simplified")));
}

#[test]
fn missing_and_partial_normals_emit_warnings() {
    let no_normals = make_grid_glb(4, 4, false);
    let report = inspect_asset(&no_normals).expect("mesh without normals inspects");
    assert!(!report.has_normals);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("no valid vertex normals")),
        "{:?}",
        report.warnings
    );

    // Two primitives: primitive 0 has normals, primitive 1 omits normals.
    let mut b = GlbBuilder::new();
    let pos = b.push_vec3_f32(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.5, 1.0]]);
    let nrm = b.push_vec3_f32(&[[0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0]]);
    let root = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [
            {"attributes": {"POSITION": pos, "NORMAL": nrm}},
            {"attributes": {"POSITION": pos}}
        ]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let partial = inspect_asset(&support::pack(&root, &b.bin)).unwrap();
    assert!(partial.has_normals);
    assert!(
        partial
            .warnings
            .iter()
            .any(|w| w.contains("1 of 2 triangles lack valid vertex normals")),
        "{:?}",
        partial.warnings
    );
}

#[test]
fn unmapped_texture_channels_and_unsupported_extensions_are_detected() {
    let mut b = GlbBuilder::new();
    let pos = b.push_vec3_f32(&[
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.5, 1.0],
        [1.0, 0.5, 1.0],
    ]);
    let nrm = b.push_vec3_f32(&[[0.0, 1.0, 0.0]; 4]);
    let uv = b.push_vec2_f32(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
    let idx = b.push_indices_u32(&[0, 2, 1, 1, 2, 3]);
    let png = encode_solid_png(8, 8, [128, 128, 255, 255]);
    let img_view = b.push_bytes(&png);

    let root = json!({
        "asset": {"version": "2.0"},
        "extensionsUsed": [
            "KHR_texture_transform",
            "KHR_materials_clearcoat",
            "KHR_materials_transmission"
        ],
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "images": [{"mimeType": "image/png", "bufferView": img_view}],
        "textures": [{"source": 0}],
        "materials": [{
            "name": "ComplexMaterial",
            "alphaMode": "MASK",
            "normalTexture": {"index": 0},
            "occlusionTexture": {"index": 0},
            "emissiveTexture": {"index": 0},
            "emissiveFactor": [0.2, 0.1, 0.0],
            "pbrMetallicRoughness": {
                "baseColorTexture": {
                    "index": 0,
                    "extensions": {"KHR_texture_transform": {"scale": [1.0, 1.0]}}
                },
                "metallicRoughnessTexture": {"index": 0}
            },
            "extensions": {
                "KHR_materials_clearcoat": {"clearcoatFactor": 0.5},
                "KHR_materials_sheen": {"sheenColorFactor": [0.3, 0.3, 0.3]}
            }
        }],
        "meshes": [{"primitives": [{
            "material": 0,
            "attributes": {"POSITION": pos, "NORMAL": nrm, "TEXCOORD_0": uv, "COLOR_0": nrm},
            "indices": idx
        }]}],
        "animations": [{"channels": [], "samplers": []}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });

    let report = inspect_asset(&support::pack(&root, &b.bin)).expect("inspects complex GLB");
    assert!(report.has_pbr_factors);
    assert!(report.has_normals);
    for expected in [
        "COLOR_0",
        "KHR_materials_clearcoat",
        "KHR_materials_sheen",
        "KHR_materials_transmission",
        "alphaMode:MASK",
        "animations",
        "emissiveTexture",
        "metallicRoughnessTexture",
        "normalTexture",
        "occlusionTexture",
    ] {
        assert!(
            report.unsupported_features.iter().any(|f| f == expected),
            "missing {expected} in {:?}",
            report.unsupported_features
        );
    }
    assert!(
        !report
            .unsupported_features
            .iter()
            .any(|f| f == "KHR_texture_transform"),
        "supported extension must not be flagged: {:?}",
        report.unsupported_features
    );
}

#[test]
fn supported_extensions_are_not_flagged_unsupported() {
    let (mut j, bin) = support::fixture(ImageFormat::WebP, true);
    j["extensionsUsed"] = json!([
        "KHR_draco_mesh_compression",
        "EXT_texture_webp",
        "KHR_texture_transform"
    ]);
    let report = inspect_asset(&support::pack(&j, &bin)).expect("supported extensions inspect");
    assert!(
        report.unsupported_features.is_empty(),
        "unexpected unsupported features: {:?}",
        report.unsupported_features
    );
}

#[test]
fn mixed_resolution_and_large_single_layer_textures_report_uniform_bytes_and_warnings() {
    // Part A: Mixed-resolution 2-layer array (1024x1024 + 64x64 -> uniform 1024x1024x2 = 8 MiB).
    let mut b = GlbBuilder::new();
    let pos = b.push_vec3_f32(&[
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.5, 1.0],
        [1.0, 0.5, 1.0],
    ]);
    let nrm = b.push_vec3_f32(&[[0.0, 1.0, 0.0]; 4]);
    let uv = b.push_vec2_f32(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
    let idx = b.push_indices_u32(&[0, 2, 1, 1, 2, 3]);
    let big_png = encode_solid_png(1024, 1024, [100, 120, 140, 255]);
    let small_png = encode_solid_png(64, 64, [200, 180, 160, 255]);
    let v_big = b.push_bytes(&big_png);
    let v_small = b.push_bytes(&small_png);

    let root = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "images": [
            {"mimeType": "image/png", "bufferView": v_big},
            {"mimeType": "image/png", "bufferView": v_small}
        ],
        "textures": [{"source": 0}, {"source": 1}],
        "materials": [
            {"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
            {"pbrMetallicRoughness": {"baseColorTexture": {"index": 1}}}
        ],
        "meshes": [{"primitives": [
            {"material": 0, "attributes": {"POSITION": pos, "NORMAL": nrm, "TEXCOORD_0": uv}, "indices": idx},
            {"material": 1, "attributes": {"POSITION": pos, "NORMAL": nrm, "TEXCOORD_0": uv}, "indices": idx}
        ]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let mixed = inspect_asset(&support::pack(&root, &b.bin)).expect("mixed texture GLB inspects");
    assert_eq!(mixed.texture_layers, 2);
    assert_eq!(mixed.texture_dimensions, Some([1024, 1024]));
    assert_eq!(mixed.decoded_texture_bytes, 1024 * 1024 * 4 * 2);
    assert!(
        mixed
            .warnings
            .iter()
            .any(|w| w.contains("mixed texture resolutions")),
        "{:?}",
        mixed.warnings
    );

    // Part B: 2048x2048 single-layer texture -> 16 MiB logical, 32 MiB WebGL2 padded.
    let large_single = make_clean_pbr_quad_glb(Some((2048, 2048)));
    let single = inspect_asset(&large_single).expect("2048 single-layer GLB inspects");
    assert_eq!(single.texture_layers, 1);
    assert_eq!(single.texture_dimensions, Some([2048, 2048]));
    assert_eq!(single.decoded_texture_bytes, 2048 * 2048 * 4);
    assert!(
        single
            .warnings
            .iter()
            .any(|w| w.contains("oversized texture array")),
        "{:?}",
        single.warnings
    );
    assert!(
        single.warnings.iter().any(|w| w.contains("single-layer")),
        "{:?}",
        single.warnings
    );
}

#[test]
fn default_pbr_factors_report_false_and_detailed_matches_inspect_glb() {
    let mut b = GlbBuilder::new();
    let pos = b.push_vec3_f32(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.5, 1.0]]);
    let nrm = b.push_vec3_f32(&[[0.0, 1.0, 0.0]; 3]);
    let root = json!({
        "asset": {"version": "2.0", "copyright": "2027 Default PBR"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "materials": [{
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.5, 0.5, 0.5, 1.0],
                "metallicFactor": 1.0,
                "roughnessFactor": 1.0
            },
            "emissiveFactor": [0.0, 0.0, 0.0]
        }],
        "meshes": [{"primitives": [{"material": 0, "attributes": {"POSITION": pos, "NORMAL": nrm}}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let bytes = support::pack(&root, &b.bin);
    let legacy_asset = inspect_glb(&bytes).unwrap();
    let (detailed_asset, report) = inspect_glb_detailed(&bytes).unwrap();
    assert_eq!(detailed_asset, legacy_asset);
    assert!(!report.has_pbr_factors);
    assert!(report.has_normals);
    assert!(report.warnings.is_empty());
    assert!(inspect_glb_detailed(b"not a glb").is_err());
}
