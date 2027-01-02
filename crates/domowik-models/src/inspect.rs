//! Actionable, deterministic preflight inspection for 3D model assets.
//!
//! Decodes a model once under the standard `domowik-models` safety limits and
//! reports exact source/retained geometry counts, LOD method (`exact` vs
//! `simplified`), uniform texture-array GPU memory estimates, normals, PBR
//! scalar factor presence, unsupported glTF features/extensions, and warnings.
//!
//! Pure and thread-safe: no filesystem, network, callbacks, or global state;
//! input bytes are never modified.

use crate::{
    build_mesh, decode, glb, texture, MeshLodMethod, Triangle, DETAILED_TRIANGLE_BUDGET,
    INTERACTIVE_TRIANGLE_BUDGET, MIN_TRIANGLE_BUDGET, VALIDATION_TRIANGLE_BUDGET,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Decoded RGBA8 texture array threshold (16 MiB) above which an oversized
/// texture-array warning is emitted.
pub const TEXTURE_ARRAY_WARNING_BYTES: usize = 16 * 1024 * 1024;

/// Logical single-layer texture byte threshold (8 MiB, i.e. 16+ MiB physical on
/// WebGL2 after 2-layer `TEXTURE_2D_ARRAY` padding) above which a single-layer
/// WebGL2 padding warning is emitted.
pub const SINGLE_LAYER_WEBGL_WARNING_BYTES: usize = 8 * 1024 * 1024;

/// Minimum wasted RGBA8 bytes (2 MiB) from mixed-resolution texture upscaling
/// in a multi-layer uniform texture array before emitting an inflation warning.
pub const MIXED_TEXTURE_WASTE_WARNING_BYTES: usize = 2 * 1024 * 1024;

/// glTF 2.0 extensions handled by `domowik-models`'s GLB decoder.
const SUPPORTED_GLTF_EXTENSIONS: &[&str] = &[
    "KHR_draco_mesh_compression",
    "EXT_texture_webp",
    "KHR_texture_transform",
];

/// Interactive LOD outcome for an inspected model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LodReport {
    /// Clamped triangle ceiling evaluated for this LOD pass.
    pub requested_triangles: usize,
    /// Triangles retained after exact normalization or bounded simplification.
    pub retained_triangles: usize,
    /// Whether exact source geometry was preserved or voxel simplification ran.
    pub method: MeshLodMethod,
}

/// Structured preflight diagnostics for one 3D model asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetInspectionReport {
    /// Raw input byte length.
    pub source_bytes: usize,
    /// Decoded source triangle count before LOD evaluation.
    pub source_triangles: usize,
    /// Number of base-colour texture array layers (`0` for untextured models).
    pub texture_layers: u32,
    /// Uniform `[width, height]` of the derived GPU texture array, when textured.
    pub texture_dimensions: Option<[u32; 2]>,
    /// Decoded sRGB RGBA8 GPU texture-array byte estimate
    /// (`width * height * 4 * texture_layers`, accounting for uniform layer sizing).
    pub decoded_texture_bytes: usize,
    /// Distinct used material count.
    pub material_count: usize,
    /// True when the decoded source mesh carries valid finite vertex normals.
    pub has_normals: bool,
    /// True when any used glTF material defines non-default metallic,
    /// roughness, or emissive scalar factors.
    pub has_pbr_factors: bool,
    /// Interactive-tier LOD report.
    pub interactive_lod: LodReport,
    /// Sorted, deduplicated glTF extensions or unmapped material channels
    /// ignored by the current decoder/renderer.
    pub unsupported_features: Vec<String>,
    /// Actionable quality or memory warnings (e.g. simplification, missing
    /// normals, oversized texture array, single-layer WebGL2 padding).
    pub warnings: Vec<String>,
}

/// Inspects a supported 3D model (`.glb`, `.usdz`/`.usd`, `.obj`, `.zip`) using
/// [`INTERACTIVE_TRIANGLE_BUDGET`].
pub fn inspect_asset(bytes: &[u8]) -> Result<AssetInspectionReport, String> {
    inspect_asset_with_budget(bytes, INTERACTIVE_TRIANGLE_BUDGET)
}

/// Inspects a supported 3D model using a triangle ceiling clamped to
/// [`MIN_TRIANGLE_BUDGET`]..=[`DETAILED_TRIANGLE_BUDGET`].
pub fn inspect_asset_with_budget(
    bytes: &[u8],
    budget: usize,
) -> Result<AssetInspectionReport, String> {
    let (_, report) = inspect_internal(bytes, budget, false)?;
    Ok(report)
}

/// Strict binary glTF 2.0 inspection returning both the verbatim glTF `asset`
/// provenance object and the structured [`AssetInspectionReport`] in a single
/// decode pass, evaluated at [`VALIDATION_TRIANGLE_BUDGET`].
pub fn inspect_glb_detailed(bytes: &[u8]) -> Result<(Value, AssetInspectionReport), String> {
    let (asset, report) = inspect_internal(bytes, VALIDATION_TRIANGLE_BUDGET, true)?;
    let asset = asset.ok_or_else(|| "Missing glTF asset object".to_owned())?;
    Ok((asset, report))
}

fn inspect_internal(
    bytes: &[u8],
    budget: usize,
    require_glb: bool,
) -> Result<(Option<Value>, AssetInspectionReport), String> {
    let is_glb = bytes.starts_with(b"glTF");
    if require_glb && !is_glb {
        return Err("Not a binary glTF (GLB) model".into());
    }

    let requested_triangles = budget.clamp(MIN_TRIANGLE_BUDGET, DETAILED_TRIANGLE_BUDGET);
    let triangles = decode(bytes)?;
    let (has_normals, triangles_missing_normals) = inspect_normals(&triangles);
    let raw_decoded_texture_bytes = raw_texture_bytes(&triangles);
    let mesh = build_mesh(&triangles, requested_triangles)?;

    let (asset_obj, has_pbr_factors, unsupported_features) = if is_glb {
        let mut root = glb::json(bytes)?;
        let used_materials: BTreeSet<usize> = mesh
            .materials
            .iter()
            .filter_map(|m| m.key.strip_prefix("gltf:")?.parse::<usize>().ok())
            .collect();
        let (has_pbr, unsupported) = inspect_gltf_json(&root, &used_materials);
        let asset_obj = match root.get_mut("asset").map(Value::take) {
            Some(asset @ Value::Object(_)) => Some(asset),
            _ if require_glb => return Err("Missing glTF asset object".into()),
            _ => None,
        };
        (asset_obj, has_pbr, unsupported)
    } else {
        (None, false, Vec::new())
    };

    let (texture_layers, texture_dimensions, decoded_texture_bytes) = match &mesh.texture {
        Some(t) => (t.layers, Some([t.width, t.height]), t.rgba.len()),
        None => (0, None, 0),
    };

    let mut warnings = Vec::new();
    if mesh.lod_method == MeshLodMethod::Simplified {
        warnings.push(format!(
            "geometry simplified from {} to {} triangles to fit budget {} (source normals and fine detail may be lost)",
            mesh.source_triangles, mesh.triangles, requested_triangles
        ));
    }
    if !has_normals {
        warnings.push(
            "model has no valid vertex normals; renderer will fall back to flat face normals"
                .to_owned(),
        );
    } else if triangles_missing_normals > 0 {
        warnings.push(format!(
            "{triangles_missing_normals} of {} triangles lack valid vertex normals and will fall back to flat face normals",
            triangles.len()
        ));
    }
    if let Some([w, h]) = texture_dimensions {
        if decoded_texture_bytes >= TEXTURE_ARRAY_WARNING_BYTES {
            warnings.push(format!(
                "oversized texture array: {decoded_texture_bytes} decoded bytes ({w}x{h} x {texture_layers} layer(s))"
            ));
        }
        if texture_layers == 1 && decoded_texture_bytes >= SINGLE_LAYER_WEBGL_WARNING_BYTES {
            warnings.push(format!(
                "single-layer {w}x{h} texture pads to 2 GPU array layers on WebGL2 ({} bytes physical GPU estimate)",
                decoded_texture_bytes.saturating_mul(2)
            ));
        }
        if texture_layers > 1
            && decoded_texture_bytes.saturating_sub(raw_decoded_texture_bytes)
                >= MIXED_TEXTURE_WASTE_WARNING_BYTES
        {
            warnings.push(format!(
                "mixed texture resolutions inflate uniform {w}x{h}x{texture_layers} texture array from {raw_decoded_texture_bytes} raw bytes to {decoded_texture_bytes} decoded bytes"
            ));
        }
    }

    let report = AssetInspectionReport {
        source_bytes: bytes.len(),
        source_triangles: mesh.source_triangles,
        texture_layers,
        texture_dimensions,
        decoded_texture_bytes,
        material_count: mesh.materials.len(),
        has_normals,
        has_pbr_factors,
        interactive_lod: LodReport {
            requested_triangles,
            retained_triangles: mesh.triangles,
            method: mesh.lod_method,
        },
        unsupported_features,
        warnings,
    };

    Ok((asset_obj, report))
}

fn is_valid_normal(n: [f64; 3]) -> bool {
    if !n.iter().all(|v| v.is_finite()) {
        return false;
    }
    let len = n[0].hypot(n[1]).hypot(n[2]);
    len.is_finite() && len > 1e-12
}

fn inspect_normals(triangles: &[Triangle]) -> (bool, usize) {
    let mut any_valid = false;
    let mut missing_full_normals = 0usize;
    for t in triangles {
        match t.normals {
            Some(ns) => {
                let valid_count = ns.iter().filter(|&&n| is_valid_normal(n)).count();
                if valid_count > 0 {
                    any_valid = true;
                }
                if valid_count < 3 {
                    missing_full_normals += 1;
                }
            }
            None => {
                missing_full_normals += 1;
            }
        }
    }
    (any_valid, missing_full_normals)
}

fn raw_texture_bytes(triangles: &[Triangle]) -> usize {
    let mut images: Vec<Arc<texture::Image>> = Vec::new();
    for t in triangles {
        if let Some(surface) = &t.texture {
            if !images.iter().any(|i| Arc::ptr_eq(i, &surface.image)) {
                images.push(surface.image.clone());
            }
        }
    }
    images.iter().map(|i| i.rgba.len()).sum()
}

fn is_supported_extension(name: &str) -> bool {
    SUPPORTED_GLTF_EXTENSIONS.contains(&name)
}

fn collect_unsupported_extensions(val: &Value, unsupported: &mut BTreeSet<String>) {
    if let Some(ext) = val.get("extensions").and_then(Value::as_object) {
        for key in ext.keys() {
            if !is_supported_extension(key) {
                unsupported.insert(key.clone());
            }
        }
    }
}

fn collect_extension_list(val: &Value, key: &str, unsupported: &mut BTreeSet<String>) {
    if let Some(list) = val.get(key).and_then(Value::as_array) {
        for item in list {
            if let Some(name) = item.as_str() {
                if !is_supported_extension(name) {
                    unsupported.insert(name.to_owned());
                }
            }
        }
    }
}

fn inspect_gltf_json(j: &Value, used_materials: &BTreeSet<usize>) -> (bool, Vec<String>) {
    let mut has_pbr_factors = false;
    let mut unsupported = BTreeSet::new();

    collect_extension_list(j, "extensionsUsed", &mut unsupported);
    collect_extension_list(j, "extensionsRequired", &mut unsupported);
    collect_unsupported_extensions(j, &mut unsupported);

    if j.get("animations")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        unsupported.insert("animations".to_owned());
    }

    // Inspect used materials for PBR scalar factors, unmapped texture channels,
    // alphaMode: MASK, and unsupported material extensions.
    if let Some(materials) = j.get("materials").and_then(Value::as_array) {
        for &idx in used_materials {
            let Some(mat) = materials.get(idx) else {
                continue;
            };
            collect_unsupported_extensions(mat, &mut unsupported);
            if mat.get("alphaMode").and_then(Value::as_str) == Some("MASK") {
                unsupported.insert("alphaMode:MASK".to_owned());
            }
            if !mat["normalTexture"].is_null() {
                unsupported.insert("normalTexture".to_owned());
            }
            if !mat["occlusionTexture"].is_null() {
                unsupported.insert("occlusionTexture".to_owned());
            }
            if !mat["emissiveTexture"].is_null() {
                unsupported.insert("emissiveTexture".to_owned());
            }
            if let Some(arr) = mat.get("emissiveFactor").and_then(Value::as_array) {
                if arr
                    .iter()
                    .any(|v| v.as_f64().is_some_and(|c| c.is_finite() && c.abs() > 1e-6))
                {
                    has_pbr_factors = true;
                }
            }
            if let Some(pbr) = mat.get("pbrMetallicRoughness") {
                collect_unsupported_extensions(pbr, &mut unsupported);
                if let Some(m) = pbr.get("metallicFactor").and_then(Value::as_f64) {
                    if m.is_finite() && (m - 1.0).abs() > 1e-6 {
                        has_pbr_factors = true;
                    }
                }
                if let Some(r) = pbr.get("roughnessFactor").and_then(Value::as_f64) {
                    if r.is_finite() && (r - 1.0).abs() > 1e-6 {
                        has_pbr_factors = true;
                    }
                }
                if !pbr["metallicRoughnessTexture"].is_null() {
                    unsupported.insert("metallicRoughnessTexture".to_owned());
                }
                if let Some(info) = pbr.get("baseColorTexture").filter(|v| !v.is_null()) {
                    collect_unsupported_extensions(info, &mut unsupported);
                    if let Some(tex_idx) = info
                        .get("index")
                        .and_then(Value::as_u64)
                        .and_then(|n| usize::try_from(n).ok())
                    {
                        if let Some(tex) = j
                            .get("textures")
                            .and_then(Value::as_array)
                            .and_then(|arr| arr.get(tex_idx))
                        {
                            collect_unsupported_extensions(tex, &mut unsupported);
                            if let Some(sampler_idx) = tex
                                .get("sampler")
                                .and_then(Value::as_u64)
                                .and_then(|n| usize::try_from(n).ok())
                            {
                                if let Some(sampler) = j
                                    .get("samplers")
                                    .and_then(Value::as_array)
                                    .and_then(|arr| arr.get(sampler_idx))
                                {
                                    collect_unsupported_extensions(sampler, &mut unsupported);
                                }
                            }
                            let img_idx = tex
                                .get("extensions")
                                .and_then(|e| e.get("EXT_texture_webp"))
                                .and_then(|e| e.get("source"))
                                .or_else(|| tex.get("source"))
                                .and_then(Value::as_u64)
                                .and_then(|n| usize::try_from(n).ok());
                            if let Some(img_idx) = img_idx {
                                if let Some(img) = j
                                    .get("images")
                                    .and_then(Value::as_array)
                                    .and_then(|arr| arr.get(img_idx))
                                {
                                    collect_unsupported_extensions(img, &mut unsupported);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Inspect active scene nodes, meshes, and primitives for morph targets,
    // vertex colors, and unsupported node/mesh/primitive extensions.
    let mut visited_meshes = BTreeSet::new();
    let nodes = j.get("nodes").and_then(Value::as_array);
    if let Some(nodes) = nodes.filter(|n| !n.is_empty()) {
        let roots: Vec<usize> = if let Some(scenes) = j
            .get("scenes")
            .and_then(Value::as_array)
            .filter(|s| !s.is_empty())
        {
            let scene_idx = j
                .get("scene")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0);
            scenes
                .get(scene_idx)
                .and_then(|s| s.get("nodes"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok()))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            let mut children = BTreeSet::new();
            for node in nodes {
                if let Some(c) = node.get("children").and_then(Value::as_array) {
                    for n in c {
                        if let Some(id) = n.as_u64().and_then(|v| usize::try_from(v).ok()) {
                            children.insert(id);
                        }
                    }
                }
            }
            (0..nodes.len()).filter(|i| !children.contains(i)).collect()
        };

        let mut stack = roots;
        let mut seen = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(node) = nodes.get(id) else {
                continue;
            };
            collect_unsupported_extensions(node, &mut unsupported);
            if let Some(mesh_idx) = node
                .get("mesh")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
            {
                visited_meshes.insert(mesh_idx);
            }
            if let Some(children) = node.get("children").and_then(Value::as_array) {
                for child in children {
                    if let Some(cid) = child.as_u64().and_then(|n| usize::try_from(n).ok()) {
                        stack.push(cid);
                    }
                }
            }
        }
    } else if let Some(meshes) = j.get("meshes").and_then(Value::as_array) {
        visited_meshes.extend(0..meshes.len());
    }

    if let Some(meshes) = j.get("meshes").and_then(Value::as_array) {
        for mesh_idx in visited_meshes {
            let Some(mesh) = meshes.get(mesh_idx) else {
                continue;
            };
            collect_unsupported_extensions(mesh, &mut unsupported);
            if let Some(primitives) = mesh.get("primitives").and_then(Value::as_array) {
                for p in primitives {
                    collect_unsupported_extensions(p, &mut unsupported);
                    if p.get("targets")
                        .and_then(Value::as_array)
                        .is_some_and(|t| !t.is_empty())
                    {
                        unsupported.insert("morphTargets".to_owned());
                    }
                    if let Some(attrs) = p.get("attributes").and_then(Value::as_object) {
                        for key in attrs.keys() {
                            if key == "COLOR_0" || key.starts_with("COLOR_") {
                                unsupported.insert(key.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    (has_pbr_factors, unsupported.into_iter().collect())
}
