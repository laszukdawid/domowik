//! Bounded, derived model previews. See BEHAVIOR-SPEC §10.1/§10.2 and
//! docs/PROVENANCE.md for public-format provenance.
//!
//! Input is opaque user content, not authoritative plan geometry. No filesystem,
//! network, callbacks or global state. Coordinates are model-local and finite;
//! +Y is up, X/Z form the footprint. Raster coverage is approximate at pixel
//! resolution, never a topology predicate. Returned PNG bytes are caller-owned.

pub mod appearance;
mod glb;
pub mod inspect;
mod obj;
pub mod parametric;
mod texture;
mod usd;
pub use inspect::{
    inspect_asset, inspect_asset_with_budget, inspect_glb_detailed, AssetInspectionReport,
    LodReport,
};
use serde::Serialize;
pub use texture::ModelTexture;

pub(crate) const MAX_TRIANGLES: usize = 1_000_000;
pub(crate) const MAX_VERTICES: usize = 1_000_000;
pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_ZIP_ENTRIES: usize = 4096;
const SIZE: usize = 256;

/// Reads the ZIP end-of-central-directory declared entry count (including
/// Zip64 EOCD when saturated) BEFORE `zip::ZipArchive::new` parses every
/// central-directory header.
pub(crate) fn zip_declared_entry_count(bytes: &[u8]) -> Option<u64> {
    const EOCD_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const ZIP64_LOCATOR_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
    const ZIP64_EOCD_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
    const MAX_TRAILER: usize = 22 + 65_535;

    if bytes.len() < 22 {
        return None;
    }
    let start = bytes.len().saturating_sub(MAX_TRAILER);
    let tail = &bytes[start..];
    let eocd = (0..=tail.len().checked_sub(22)?)
        .rev()
        .find(|&i| tail[i..i + 4] == EOCD_SIGNATURE)?;
    let count16 = u16::from_le_bytes([tail[eocd + 10], tail[eocd + 11]]);
    if count16 != u16::MAX {
        return Some(u64::from(count16));
    }
    let locator = eocd.checked_sub(20)?;
    if tail[locator..locator + 4] != ZIP64_LOCATOR_SIGNATURE {
        return Some(u64::from(count16));
    }
    let zip64_offset = usize::try_from(u64::from_le_bytes(
        tail[locator + 8..locator + 16].try_into().ok()?,
    ))
    .ok()?;
    let record = bytes.get(zip64_offset..zip64_offset.checked_add(40)?)?;
    if record[..4] != ZIP64_EOCD_SIGNATURE {
        return Some(u64::from(count16));
    }
    Some(u64::from_le_bytes(record[32..40].try_into().ok()?))
}

#[derive(Clone)]
pub(crate) struct Triangle {
    pub points: [[f64; 3]; 3],
    /// Optional per-vertex source normals in Domowik model space (`[0.0; 3]`
    /// marks an individual missing or degenerate normal for face-normal fallback).
    pub normals: Option<[[f64; 3]; 3]>,
    pub color: [f64; 4],
    pub uv: [[f64; 2]; 3],
    pub texture: Option<texture::Surface>,
    pub material: std::sync::Arc<appearance::ModelMaterial>,
}

/// A rebuildable preview; model extents are in original model units, not mm.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub png: Vec<u8>,
    pub triangles: usize,
    pub covered_pixels: usize,
    pub model_extents: [f64; 3],
}

/// Decode a GLB, USD (`.usda`/`.usdc`/`.usdz`), OBJ or ZIP containing OBJ/MTL and render a 256-pixel square
/// transparent PNG. At most 64 MiB input/expanded relevant ZIP content, 4096
/// archive entries and one million vertices/triangles. Errors name unsupported
/// content or the exceeded budget; model bytes are never modified.
pub fn preview(bytes: &[u8]) -> Result<Preview, String> {
    render(&decode(bytes)?, false)
}

/// A 256-pixel transparent, aspect-preserving angled library thumbnail.
/// Uses the same input/decode/raster-work limits and ownership as [`preview`].
/// The fixed orthographic camera looks down toward the origin from +X/+Y/+Z;
/// all model extents fit inside an eight-pixel margin. This is approximate
/// display geometry, never an authoritative footprint or physical measurement.
/// Deterministic for the same bytes; no I/O, state, callbacks or cancellation.
pub fn thumbnail(bytes: &[u8]) -> Result<Preview, String> {
    render(&decode(bytes)?, true)
}

/// Initial object size in millimetres, measured from decoded scene geometry.
/// GLB and USD (`metersPerUnit`, default 0.01) use defined units; OBJ/ZIP
/// proportions use a 1000 mm longest axis.
/// +Y is up, width/depth are X/Z. Flat Y extents receive a 1 mm minimum.
/// This is derived display sizing, not an exact geometry predicate or a claim
/// about the real size of a unitless model. No source bytes are modified.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDimensions {
    pub dimensions_mm: [f64; 3],
    pub physical_units: bool,
    pub height_ratio: f64,
}

/// Bounded decode under the same limits as [preview], without rasterization.
/// Static scene transforms are included. Missing/degenerate horizontal bounds
/// and invalid coordinates are errors; callers may explicitly label a fallback.
/// Output order is width, depth, height. Physical dimensions are not clamped.
/// Transformed coordinates must be finite and at most 1e12 model units in
/// magnitude. Bounds use deterministic binary64 evaluation, not exact predicates.
/// This pure, thread-safe call returns caller-owned data and has no callbacks.
pub fn dimensions(bytes: &[u8]) -> Result<ModelDimensions, String> {
    let triangles = decode(bytes)?;
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for t in &triangles {
        for p in t.points {
            for k in 0..3 {
                if !p[k].is_finite() || p[k].abs() > 1e12 {
                    return Err("Invalid model coordinate".into());
                }
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
    }
    let extent = std::array::from_fn::<_, 3, _>(|k| max[k] - min[k]);
    if extent.iter().any(|v| !v.is_finite()) || extent[0] <= 0. || extent[2] <= 0. {
        return Err("Model has no usable horizontal bounds".into());
    }
    let physical_units = bytes.starts_with(b"glTF") || usd::detect(bytes).is_some();
    let factor = if physical_units {
        1000.
    } else {
        1000. / extent.iter().copied().fold(0., f64::max)
    };
    let dimensions_mm = [
        extent[0] * factor,
        extent[2] * factor,
        (extent[1] * factor).max(1.),
    ];
    let height_ratio = extent[1] / extent[0];
    if !height_ratio.is_finite() || dimensions_mm.iter().any(|v| !v.is_finite() || *v <= 0.) {
        return Err("Model proportions exceed the supported numerical range".into());
    }
    Ok(ModelDimensions {
        dimensions_mm,
        physical_units,
        height_ratio,
    })
}

fn decode(bytes: &[u8]) -> Result<Vec<Triangle>, String> {
    if bytes.len() > MAX_BYTES {
        return Err("Model preview input exceeds 64 MiB".into());
    }
    let triangles = if bytes.starts_with(b"glTF") {
        glb::decode(bytes)?
    } else if let Some(kind) = usd::detect(bytes) {
        usd::decode(bytes, kind)?
    } else if bytes.starts_with(b"PK") {
        obj::archive(bytes)?
    } else {
        obj::decode(bytes, &Default::default())?
    };
    Ok(triangles)
}

/// Minimum triangle budget accepted by [`mesh_with_budget`].
pub const MIN_TRIANGLE_BUDGET: usize = 100;
/// Triangle budget used by [`inspect_glb`] and asset-resolution checks.
/// Matches [`INTERACTIVE_TRIANGLE_BUDGET`] so valid interactive furniture
/// models (including ~10k–20k triangle GLBs) pass inspection cleanly while
/// keeping peak validation memory tightly bounded.
pub const VALIDATION_TRIANGLE_BUDGET: usize = 20_000;
/// Default interactive 3D display budget per model (~2.6–3.8 MiB vertex/UV
/// payload at the ceiling). Models at or below this count take the exact
/// unquantized path and preserve vertex positions, UVs, material boundaries,
/// and valid source normals.
pub const INTERACTIVE_TRIANGLE_BUDGET: usize = 20_000;
/// Higher-detail triangle budget for hero or close-up inspection (~6.4–9.4 MiB
/// vertex/UV payload at the ceiling).
pub const DETAILED_TRIANGLE_BUDGET: usize = 50_000;

/// Named triangle-budget tiers for derived 3D meshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MeshLodBudget {
    /// Import / resolution validation tier ([`VALIDATION_TRIANGLE_BUDGET`]).
    Validation,
    /// Interactive 3D viewport tier ([`INTERACTIVE_TRIANGLE_BUDGET`]).
    Interactive,
    /// High-detail inspection tier ([`DETAILED_TRIANGLE_BUDGET`]).
    Detailed,
    /// Caller-specified triangle ceiling, clamped to
    /// [`MIN_TRIANGLE_BUDGET`]..=[`DETAILED_TRIANGLE_BUDGET`].
    Custom(usize),
}

impl MeshLodBudget {
    /// Resolves this tier to a clamped maximum triangle count.
    pub const fn max_triangles(self) -> usize {
        let raw = match self {
            Self::Validation => VALIDATION_TRIANGLE_BUDGET,
            Self::Interactive => INTERACTIVE_TRIANGLE_BUDGET,
            Self::Detailed => DETAILED_TRIANGLE_BUDGET,
            Self::Custom(n) => n,
        };
        if raw < MIN_TRIANGLE_BUDGET {
            MIN_TRIANGLE_BUDGET
        } else if raw > DETAILED_TRIANGLE_BUDGET {
            DETAILED_TRIANGLE_BUDGET
        } else {
            raw
        }
    }
}

/// How derived GPU display geometry in [`ModelMesh`] was produced from the
/// decoded source triangles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MeshLodMethod {
    /// Source triangles fit within the requested budget and were normalized
    /// directly without voxel clustering, preserving exact vertex positions,
    /// UVs, material boundaries, and valid source normals.
    Exact,
    /// Source triangles exceeded the requested budget and were reduced via
    /// bounded vertex-clustering simplification.
    Simplified,
}

/// Checks that `bytes` are a binary glTF 2.0 model the interactive renderer
/// accepts, and returns its glTF `asset` object verbatim.
///
/// The mesh check uses [`VALIDATION_TRIANGLE_BUDGET`] (matching
/// [`INTERACTIVE_TRIANGLE_BUDGET`]), so bytes accepted here never resolve as
/// undecodable later and ~10k–20k triangle models are neither falsely rejected
/// nor unnecessarily simplified during inspection. Callers read provenance
/// (`copyright`, `extras`) from the returned object; nothing in it is
/// interpreted here. Same input limits and thread safety as [`mesh`]; no I/O.
pub fn inspect_glb(bytes: &[u8]) -> Result<serde_json::Value, String> {
    if !bytes.starts_with(b"glTF") {
        return Err("Not a binary glTF (GLB) model".into());
    }
    mesh_with_budget(bytes, VALIDATION_TRIANGLE_BUDGET)?;
    glb::asset(bytes)
}

/// Shared GPU-ready model geometry, centered in X/Z and grounded at Y=0.
/// XYZ, normal XYZ, RGBA per vertex. Coordinates are normalized to original
/// width/depth, with height expressed as a ratio of the original width.
/// Models fitting within the requested triangle budget preserve exact vertex
/// positions, UVs, material boundaries, and valid source normals
/// ([`MeshLodMethod::Exact`]). Models exceeding the budget fall back to bounded
/// vertex clustering ([`MeshLodMethod::Simplified`]); original asset bytes are
/// never modified.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMesh {
    pub vertices: Vec<f32>,
    /// Embedded base-colour pixels and parallel UV/layer/wrap attributes.
    /// Absent for colour-only models. Not authoritative document content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<ModelTexture>,
    /// Packed per-vertex scalar PBR material bytes (`8 * vertex_count`,
    /// 2 × `Unorm8x4`: `[metallic_u8, roughness_u8, 0, flags_u8, emissive_r_u8,
    /// emissive_g_u8, emissive_b_u8, 0]`). Present when any primitive carries
    /// glTF-authored PBR factors; absent for legacy/matte models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material_bytes: Option<Vec<u8>>,
    pub height_ratio: f64,
    pub source_triangles: usize,
    pub triangles: usize,
    /// Whether this mesh kept exact source geometry or ran simplification.
    pub lod_method: MeshLodMethod,
    pub materials: Vec<appearance::ModelMaterial>,
    /// Material membership of each retained triangle; CPU-only derivation.
    #[serde(skip)]
    pub triangle_materials: Vec<usize>,
}

/// Decode once for an interactive 3D renderer using
/// [`INTERACTIVE_TRIANGLE_BUDGET`] (20,000 triangles). Cached by the caller's
/// content digest; camera movement should never call this function. Meshes at
/// or below the budget keep exact geometry and valid source normals; larger
/// meshes fall back to bounded LOD simplification.
pub fn mesh(bytes: &[u8]) -> Result<ModelMesh, String> {
    mesh_with_budget(bytes, INTERACTIVE_TRIANGLE_BUDGET)
}

/// Decode once using a named [`MeshLodBudget`] tier.
pub fn mesh_for_budget(bytes: &[u8], budget: MeshLodBudget) -> Result<ModelMesh, String> {
    mesh_with_budget(bytes, budget.max_triangles())
}

/// Fast interactive rendering can request a specific visual triangle budget.
/// The original bytes and 2D geometry are unaffected. Budgets are bounded to
/// [`MIN_TRIANGLE_BUDGET`]..=[`DETAILED_TRIANGLE_BUDGET`] (100..=50,000
/// triangles) and applied before GPU upload, never during navigation.
///
/// When the decoded triangle count is at or below `budget`, exact vertex
/// positions, UVs, material boundaries, and valid source normals are preserved
/// without vertex-clustering quantization ([`MeshLodMethod::Exact`]). Only
/// meshes exceeding `budget` run bounded simplification
/// ([`MeshLodMethod::Simplified`]).
pub fn mesh_with_budget(bytes: &[u8], budget: usize) -> Result<ModelMesh, String> {
    let triangles = decode(bytes)?;
    build_mesh(&triangles, budget)
}

pub(crate) fn build_mesh(triangles: &[Triangle], budget: usize) -> Result<ModelMesh, String> {
    let budget = budget.clamp(MIN_TRIANGLE_BUDGET, DETAILED_TRIANGLE_BUDGET);
    if triangles.is_empty() {
        return Err("Model has no triangles".into());
    }
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for t in triangles {
        for p in t.points {
            for k in 0..3 {
                if !p[k].is_finite() || p[k].abs() > 1e12 {
                    return Err("Invalid model coordinate".into());
                }
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
    }
    let extent = std::array::from_fn::<_, 3, _>(|k| max[k] - min[k]);
    if !extent.iter().all(|v| v.is_finite()) || extent[0] <= 0. || extent[2] <= 0. {
        return Err("Model has no horizontal extent".into());
    }
    let height_ratio = extent[1] / extent[0];
    if !height_ratio.is_finite() {
        return Err("Model proportions exceed GPU coordinate range".into());
    }
    let materials = appearance::collect(triangles);
    let has_pbr = materials.iter().any(appearance::ModelMaterial::has_pbr);
    let material_indices: std::collections::BTreeMap<_, _> = materials
        .iter()
        .enumerate()
        .map(|(i, m)| (m.key.as_str(), i))
        .collect();
    let mut images: Vec<std::sync::Arc<texture::Image>> = Vec::new();
    for t in triangles {
        if let Some(surface) = &t.texture {
            if !images
                .iter()
                .any(|i| std::sync::Arc::ptr_eq(i, &surface.image))
            {
                images.push(surface.image.clone());
            }
        }
    }

    let (vertices, coordinates, material_bytes, triangle_materials, lod_method) =
        if triangles.len() <= budget {
            // Exact-geometry fast path: preserve unquantized vertex positions,
            // UV seams, material boundaries, and valid source normals.
            let mut vertices = Vec::with_capacity(triangles.len() * 30);
            let mut coordinates = if images.is_empty() {
                Vec::new()
            } else {
                Vec::with_capacity(triangles.len() * 15)
            };
            let mut material_bytes = if has_pbr {
                Vec::with_capacity(triangles.len() * 3 * appearance::MATERIAL_BYTES_PER_VERTEX)
            } else {
                Vec::new()
            };
            let mut triangle_materials = Vec::with_capacity(triangles.len());
            // Position normalization applies diag(1/extent_x, 1/extent_x, 1/extent_z),
            // whose inverse-transpose normal matrix is proportional to
            // diag(extent_x, extent_x, extent_z). Scale by max(extent_x, extent_z)
            // so normal mapping is invariant to absolute model scale.
            let extent_scale = extent[0].max(extent[2]);
            let norm_scale = [
                extent[0] / extent_scale,
                extent[0] / extent_scale,
                extent[2] / extent_scale,
            ];
            for t in triangles {
                let p = t.points.map(|pt| {
                    [
                        (pt[0] - min[0]) / extent[0] - 0.5,
                        (pt[1] - min[1]) / extent[0],
                        (pt[2] - min[2]) / extent[2] - 0.5,
                    ]
                });
                let a = std::array::from_fn::<_, 3, _>(|k| p[1][k] - p[0][k]);
                let b = std::array::from_fn::<_, 3, _>(|k| p[2][k] - p[0][k]);
                let face_n = [
                    a[1] * b[2] - a[2] * b[1],
                    a[2] * b[0] - a[0] * b[2],
                    a[0] * b[1] - a[1] * b[0],
                ];
                let face_len = face_n[0].hypot(face_n[1]).hypot(face_n[2]);
                if !face_len.is_finite() || face_len <= 1e-15 {
                    continue;
                }
                let unit_face_n = [
                    face_n[0] / face_len,
                    face_n[1] / face_len,
                    face_n[2] / face_len,
                ];
                let layer = t
                    .texture
                    .as_ref()
                    .map(|s| {
                        images
                            .iter()
                            .position(|i| std::sync::Arc::ptr_eq(i, &s.image))
                            .unwrap() as i32
                    })
                    .unwrap_or(-1);
                let wrap = t.texture.as_ref().map(|s| s.wrap).unwrap_or([0; 2]);
                let packed_mat = t.material.packed_bytes();
                triangle_materials.push(material_indices[t.material.key.as_str()]);
                for (i, pt) in p.into_iter().enumerate() {
                    let normal = t
                        .normals
                        .and_then(|ns| {
                            let sn = ns[i];
                            let sn_len = sn[0].hypot(sn[1]).hypot(sn[2]);
                            if !sn.iter().all(|v| v.is_finite())
                                || !sn_len.is_finite()
                                || sn_len <= 1e-12
                            {
                                return None;
                            }
                            let mapped = [
                                sn[0] / sn_len * norm_scale[0],
                                sn[1] / sn_len * norm_scale[1],
                                sn[2] / sn_len * norm_scale[2],
                            ];
                            let len = mapped[0].hypot(mapped[1]).hypot(mapped[2]);
                            if !len.is_finite() || len <= f64::MIN_POSITIVE {
                                return None;
                            }
                            let unit = [mapped[0] / len, mapped[1] / len, mapped[2] / len];
                            unit.iter().all(|v| (*v as f32).is_finite()).then_some(unit)
                        })
                        .unwrap_or(unit_face_n);
                    vertices.extend(pt.map(|v| v as f32));
                    vertices.extend(normal.map(|v| v as f32));
                    vertices.extend(t.color.map(|v| v.clamp(0., 1.) as f32));
                    if !images.is_empty() {
                        coordinates.extend([
                            t.uv[i][0] as f32,
                            t.uv[i][1] as f32,
                            layer as f32,
                            wrap[0] as f32,
                            wrap[1] as f32,
                        ]);
                    }
                    if has_pbr {
                        material_bytes.extend_from_slice(&packed_mat);
                    }
                }
            }
            if vertices.is_empty() {
                return Err("Model has no non-degenerate triangles".into());
            }
            (
                vertices,
                coordinates,
                material_bytes,
                triangle_materials,
                MeshLodMethod::Exact,
            )
        } else {
            // Bounded simplification path for meshes exceeding the triangle budget.
            // Aborts each grid pass as soon as it exceeds `budget` so peak working
            // allocations stay O(budget).
            let mut vertices = Vec::new();
            let mut coordinates = Vec::new();
            let mut material_bytes = Vec::new();
            let mut triangle_materials = Vec::new();
            let mut over_budget = true;
            for grid in [128., 64., 32., 16., 8.] {
                vertices.clear();
                coordinates.clear();
                material_bytes.clear();
                triangle_materials.clear();
                over_budget = false;
                let mut seen = std::collections::BTreeSet::new();
                let mut seen_plain = std::collections::BTreeSet::new();
                for t in triangles {
                    let keys = t.points.map(|p| {
                        std::array::from_fn::<_, 3, _>(|k| {
                            if extent[k] == 0. {
                                0i32
                            } else {
                                ((p[k] - min[k]) / extent[k] * grid).round() as i32
                            }
                        })
                    });
                    if keys[0] == keys[1] || keys[1] == keys[2] || keys[2] == keys[0] {
                        continue;
                    }
                    let p = keys.map(|p| {
                        [
                            (p[0] as f64 / grid) - 0.5,
                            p[1] as f64 / grid * height_ratio,
                            (p[2] as f64 / grid) - 0.5,
                        ]
                    });
                    let a = std::array::from_fn::<_, 3, _>(|k| p[1][k] - p[0][k]);
                    let b = std::array::from_fn::<_, 3, _>(|k| p[2][k] - p[0][k]);
                    let n = [
                        a[1] * b[2] - a[2] * b[1],
                        a[2] * b[0] - a[0] * b[2],
                        a[0] * b[1] - a[1] * b[0],
                    ];
                    let length = n[0].hypot(n[1]).hypot(n[2]);
                    if length <= 1e-12 {
                        continue;
                    }
                    let mut ordered = keys;
                    ordered.sort();
                    let color = t.color.map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
                    let layer = t
                        .texture
                        .as_ref()
                        .map(|s| {
                            images
                                .iter()
                                .position(|i| std::sync::Arc::ptr_eq(i, &s.image))
                                .unwrap() as i32
                        })
                        .unwrap_or(-1);
                    let uv_key = t.uv.map(|uv| uv.map(f64::to_bits));
                    let wrap = t.texture.as_ref().map(|s| s.wrap).unwrap_or([0; 2]);
                    let unique = if images.is_empty() {
                        // Colour-only models retain the compact pre-texture LOD key
                        // and do not allocate a redundant derived UV array.
                        seen_plain.insert((ordered, color, &t.material.key))
                    } else {
                        seen.insert((ordered, color, layer, uv_key, wrap, &t.material.key))
                    };
                    if !unique {
                        continue;
                    }
                    if triangle_materials.len() >= budget {
                        over_budget = true;
                        break;
                    }
                    let packed_mat = t.material.packed_bytes();
                    triangle_materials.push(material_indices[t.material.key.as_str()]);
                    for (i, p) in p.into_iter().enumerate() {
                        vertices.extend(p.map(|v| v as f32));
                        vertices.extend(n.map(|v| (v / length) as f32));
                        vertices.extend(t.color.map(|v| v.clamp(0., 1.) as f32));
                        if !images.is_empty() {
                            coordinates.extend([
                                t.uv[i][0] as f32,
                                t.uv[i][1] as f32,
                                layer as f32,
                                wrap[0] as f32,
                                wrap[1] as f32,
                            ]);
                        }
                        if has_pbr {
                            material_bytes.extend_from_slice(&packed_mat);
                        }
                    }
                }
                if !over_budget {
                    break;
                }
            }
            if over_budget {
                return Err("Model cannot fit the interactive LOD budget".into());
            }
            (
                vertices,
                coordinates,
                material_bytes,
                triangle_materials,
                MeshLodMethod::Simplified,
            )
        };
    if vertices.len() / 30 > budget || vertices.is_empty() {
        return Err("Model cannot fit the interactive LOD budget".into());
    }
    if vertices.iter().any(|v| !v.is_finite()) {
        return Err("Model proportions exceed GPU coordinate range".into());
    }
    Ok(ModelMesh {
        texture: texture::array(&images, coordinates)?,
        material_bytes: has_pbr.then_some(material_bytes),
        height_ratio,
        source_triangles: triangles.len(),
        triangles: vertices.len() / 30,
        lod_method,
        vertices,
        materials,
        triangle_materials,
    })
}

fn render(triangles: &[Triangle], angled: bool) -> Result<Preview, String> {
    if triangles.is_empty() {
        return Err("Model contains no supported triangle surfaces".into());
    }
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for t in triangles {
        for p in t.points {
            for k in 0..3 {
                if !p[k].is_finite() || p[k].abs() > 1e12 {
                    return Err("Model coordinate is non-finite or too large".into());
                }
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
    }
    let extent = std::array::from_fn(|k| max[k] - min[k]);
    if extent[0] <= 0.0 || extent[2] <= 0.0 {
        return Err("Model has no horizontal extent".into());
    }
    // An orthonormal camera basis. Keep coordinates centered before projection
    // so a model's large translation cannot dominate thumbnail precision.
    let center = std::array::from_fn::<_, 3, _>(|k| (min[k] + max[k]) * 0.5);
    let project = |v: [f64; 3]| {
        let [x, y, z] = std::array::from_fn::<_, 3, _>(|k| v[k] - center[k]);
        [
            (x - z) / 2f64.sqrt(),
            (x + z - 2.0 * y) / 6f64.sqrt(),
            (x + y + z) / 3f64.sqrt(),
        ]
    };
    let mut camera_min = [f64::INFINITY; 2];
    let mut camera_max = [f64::NEG_INFINITY; 2];
    if angled {
        for p in triangles.iter().flat_map(|t| t.points).map(project) {
            for k in 0..2 {
                camera_min[k] = camera_min[k].min(p[k]);
                camera_max[k] = camera_max[k].max(p[k]);
            }
        }
    }
    let camera_extent = [camera_max[0] - camera_min[0], camera_max[1] - camera_min[1]];
    if angled && camera_extent[0].max(camera_extent[1]) <= 0.0 {
        return Err("Model has no visible thumbnail extent".into());
    }
    let scale = (SIZE - 17) as f64 / camera_extent[0].max(camera_extent[1]);
    if angled && (!scale.is_finite() || scale <= 0.0) {
        return Err("Model thumbnail scale exceeds the numerical range".into());
    }
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    let mut depth = vec![f64::NEG_INFINITY; SIZE * SIZE];
    let mut work = 0usize;
    for t in triangles {
        if t.color[3] <= 0.01 {
            continue;
        }
        let p = t.points.map(|v| {
            if angled {
                let p = project(v);
                [
                    (p[0] - camera_min[0] - camera_extent[0] * 0.5) * scale
                        + (SIZE - 1) as f64 * 0.5,
                    (p[1] - camera_min[1] - camera_extent[1] * 0.5) * scale
                        + (SIZE - 1) as f64 * 0.5,
                    p[2],
                ]
            } else {
                [
                    (v[0] - min[0]) / extent[0] * (SIZE - 1) as f64,
                    (v[2] - min[2]) / extent[2] * (SIZE - 1) as f64,
                    v[1],
                ]
            }
        });
        let edge = |a: [f64; 3], b: [f64; 3], x: f64, y: f64| {
            (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
        };
        let area = edge(p[0], p[1], p[2][0], p[2][1]);
        if area.abs() < 1e-12 {
            continue;
        }
        let lo_x = p
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min)
            .floor()
            .max(0.0) as usize;
        let hi_x = p
            .iter()
            .map(|p| p[0])
            .fold(0.0, f64::max)
            .ceil()
            .min((SIZE - 1) as f64) as usize;
        let lo_y = p
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min)
            .floor()
            .max(0.0) as usize;
        let hi_y = p
            .iter()
            .map(|p| p[1])
            .fold(0.0, f64::max)
            .ceil()
            .min((SIZE - 1) as f64) as usize;
        work += (hi_x - lo_x + 1) * (hi_y - lo_y + 1);
        if work > 100_000_000 {
            return Err("Model preview exceeds the raster-work budget".into());
        }
        let a = std::array::from_fn::<_, 3, _>(|i| t.points[1][i] - t.points[0][i]);
        let b = std::array::from_fn::<_, 3, _>(|i| t.points[2][i] - t.points[0][i]);
        let n = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let length = n[0].hypot(n[1]).hypot(n[2]);
        let shade = if length > 0.0 {
            0.65 + 0.35 * n[1].abs() / length
        } else {
            1.0
        };
        for y in lo_y..=hi_y {
            for x in lo_x..=hi_x {
                let w = [
                    edge(p[1], p[2], x as f64 + 0.5, y as f64 + 0.5) / area,
                    edge(p[2], p[0], x as f64 + 0.5, y as f64 + 0.5) / area,
                ];
                let w2 = 1.0 - w[0] - w[1];
                if w[0] < -1e-9 || w[1] < -1e-9 || w2 < -1e-9 {
                    continue;
                }
                let z = w[0] * p[0][2] + w[1] * p[1][2] + w2 * p[2][2];
                let i = y * SIZE + x;
                if z < depth[i] {
                    continue;
                }
                let color = if let Some(surface) = &t.texture {
                    let uv = std::array::from_fn(|c| {
                        w[0] * t.uv[0][c] + w[1] * t.uv[1][c] + w2 * t.uv[2][c]
                    });
                    texture::sample(surface, uv, t.color)
                } else {
                    t.color
                };
                let alpha = color[3].clamp(0.0, 1.0);
                if alpha <= 0.01 {
                    continue;
                }
                depth[i] = z;
                for c in 0..3 {
                    pixels[i * 4 + c] =
                        (color[c].clamp(0.0, 1.0) * shade * alpha * 255.0).round() as u8;
                }
                pixels[i * 4 + 3] = (alpha * 255.0).round() as u8;
            }
        }
    }
    let covered_pixels = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] != 0)
        .count();
    if covered_pixels == 0 {
        return Err(if angled {
            "Model has no visible thumbnail surfaces"
        } else {
            "Model has no visible top-down surfaces"
        }
        .into());
    }
    let mut image =
        tiny_skia::Pixmap::new(SIZE as u32, SIZE as u32).ok_or("Preview allocation failed")?;
    image.data_mut().copy_from_slice(&pixels);
    Ok(Preview {
        png: image.encode_png().map_err(|e| e.to_string())?,
        triangles: triangles.len(),
        covered_pixels,
        model_extents: extent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_eocd_entry_count_precheck_rejects_excessive_declared_entries() {
        // Minimal crafted ZIP EOCD claiming 5,000 entries without central directory.
        let mut fake_zip = vec![b'P', b'K', 0x03, 0x04];
        let mut eocd = [0u8; 22];
        eocd[0..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        eocd[10..12].copy_from_slice(&(5000u16).to_le_bytes());
        fake_zip.extend_from_slice(&eocd);

        assert_eq!(zip_declared_entry_count(&fake_zip), Some(5000));
        let err = preview(&fake_zip)
            .err()
            .expect("excessive entries rejected");
        assert!(err.contains("too many entries"), "unexpected error: {err}");
    }
}
