//! Original material identities and non-destructive instance colour replacement.
use super::{ModelMesh, Preview, Triangle};
use domowik_format::appearance::MaterialColors;
use serde::Serialize;
use std::collections::BTreeMap;

/// Packed per-vertex PBR material record size in bytes (2 × `Unorm8x4`).
pub const MATERIAL_BYTES_PER_VERTEX: usize = 8;
/// `material_flags` bit 0: surface uses physically-based metallic-roughness
/// shading; unset (`0`) selects legacy architectural compatibility shading.
pub const MATERIAL_FLAG_PBR: u8 = 1;
/// Legacy/architectural matte dielectric default roughness (`0.85` -> `217/255`).
pub const LEGACY_DEFAULT_ROUGHNESS: f64 = 0.85;
/// Packed 8-byte default for legacy/architectural matte surfaces:
/// `[metallic=0, roughness=217 (~0.85), reserved=0, flags=0, emissive=(0,0,0), reserved=0]`.
pub const LEGACY_DEFAULT_MATERIAL_BYTES: [u8; MATERIAL_BYTES_PER_VERTEX] =
    [0, 217, 0, 0, 0, 0, 0, 0];

/// Scalar metallic-roughness PBR factors retained from a glTF material.
/// Factors are finite and clamped to `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PbrMaterial {
    pub metallic_factor: f64,
    pub roughness_factor: f64,
    pub emissive_factor: [f64; 3],
    pub pbr_enabled: bool,
}

impl PbrMaterial {
    pub fn new(
        metallic_factor: f64,
        roughness_factor: f64,
        emissive_factor: [f64; 3],
        pbr_enabled: bool,
    ) -> Self {
        let unit = |v: f64| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        Self {
            metallic_factor: unit(metallic_factor),
            roughness_factor: unit(roughness_factor),
            emissive_factor: emissive_factor.map(unit),
            pbr_enabled,
        }
    }

    /// Packs scalar factors into the 8-byte per-vertex GPU/DSW3 layout
    /// (2 × `Unorm8x4`):
    /// - `[0..4]`: `[metallic_u8, roughness_u8, reserved_0, flags_u8]`
    /// - `[4..8]`: `[emissive_r_u8, emissive_g_u8, emissive_b_u8, reserved_0]`
    pub fn pack_bytes(self) -> [u8; MATERIAL_BYTES_PER_VERTEX] {
        let q = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [
            q(self.metallic_factor),
            q(self.roughness_factor),
            0,
            if self.pbr_enabled {
                MATERIAL_FLAG_PBR
            } else {
                0
            },
            q(self.emissive_factor[0]),
            q(self.emissive_factor[1]),
            q(self.emissive_factor[2]),
            0,
        ]
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMaterial {
    pub key: String,
    pub name: String,
    /// Original display-space sRGB plus opacity, in [0,1].
    pub color: [f64; 4],
    /// Scalar glTF PBR factors when authored on the source material;
    /// absent for legacy/architectural matte surfaces.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pbr: Option<PbrMaterial>,
}
impl ModelMaterial {
    pub fn new(key: String, name: String, color: [f64; 4]) -> Self {
        Self::with_pbr(key, name, color, None)
    }

    pub(crate) fn with_pbr(
        key: String,
        name: String,
        color: [f64; 4],
        pbr: Option<PbrMaterial>,
    ) -> Self {
        Self {
            key,
            name,
            color: color.map(|c| c.clamp(0., 1.)),
            pbr,
        }
    }

    /// Returns whether this material carries glTF-authored PBR shading.
    pub fn has_pbr(&self) -> bool {
        self.pbr.is_some_and(|p| p.pbr_enabled)
    }

    /// Packed 8-byte per-vertex material record for GPU and DSW3 transport.
    pub fn packed_bytes(&self) -> [u8; MATERIAL_BYTES_PER_VERTEX] {
        match self.pbr {
            Some(pbr) => pbr.pack_bytes(),
            None => LEGACY_DEFAULT_MATERIAL_BYTES,
        }
    }
}

pub(crate) fn collect(triangles: &[Triangle]) -> Vec<ModelMaterial> {
    let mut materials = BTreeMap::new();
    for t in triangles {
        materials
            .entry(&t.material.key)
            .or_insert_with(|| (*t.material).clone());
    }
    materials.into_values().collect()
}

/// Lists used materials, sorted by stable key, under the ordinary bounded model
/// decode limits. Pure/thread-safe, caller-owned result; no source bytes change.
pub fn materials(bytes: &[u8]) -> Result<Vec<ModelMaterial>, String> {
    Ok(collect(&super::decode(bytes)?))
}

/// An instance's plan preview. Solid overrides replace RGB (not multiply), retain
/// source opacity and suppress an existing base-colour texture only on that
/// material. Other materials and source bytes remain untouched.
pub fn preview(bytes: &[u8], colors: &MaterialColors) -> Result<Preview, String> {
    domowik_format::appearance::validate_material_colors(colors)?;
    let mut triangles = super::decode(bytes)?;
    for t in &mut triangles {
        if let Some(color) = colors.get(&t.material.key) {
            t.color[..3].copy_from_slice(&color.rgb().map(f64::from));
            t.texture = None;
        }
    }
    super::render(&triangles, false)
}

impl ModelMesh {
    /// Retained CPU payload size for the caller's bounded cache (allocator
    /// overhead excluded), excluding shared RGBA texture pixel storage so
    /// callers can deduplicate shared texture buffers across colour variants.
    pub fn cache_bytes_without_texture_pixels(&self) -> usize {
        self.vertices.len() * 4
            + self.triangle_materials.len() * std::mem::size_of::<usize>()
            + self
                .materials
                .iter()
                .map(|m| std::mem::size_of::<ModelMaterial>() + m.key.len() + m.name.len())
                .sum::<usize>()
            + self.texture.as_ref().map_or(0, |t| t.coordinates.len() * 4)
            + self.material_bytes.as_ref().map_or(0, Vec::len)
    }

    /// Allocation identity and byte size of this mesh's shared texture pixel
    /// buffer, if any, for deduplicated cache budget accounting.
    pub fn texture_pixel_allocation(&self) -> Option<(usize, usize)> {
        self.texture
            .as_ref()
            .map(|t| (t.rgba.ptr_id(), t.rgba.len()))
    }

    /// Retained CPU payload size for the caller's bounded cache (allocator
    /// overhead excluded). Includes material membership and labels as well as
    /// vertices and embedded texture/UV arrays.
    pub fn cache_bytes(&self) -> usize {
        self.cache_bytes_without_texture_pixels()
            + self.texture.as_ref().map_or(0, |t| t.rgba.len())
    }

    /// Reuses decoded geometry and material membership without another decode or
    /// LOD pass. Caller caches by model digest + canonical palette. Shared
    /// texture pixels are reference-counted (O(1), zero pixel copy), and when
    /// every textured face is overridden with a solid colour the unused texture
    /// array is dropped altogether.
    pub fn recolored(&self, colors: &MaterialColors) -> Self {
        let mut mesh = self.clone();
        let has_default_slot = self.materials.iter().any(|m| m.key == "default");
        for (i, triangle) in mesh.vertices.as_chunks_mut::<30>().0.iter_mut().enumerate() {
            let key = &self.materials[self.triangle_materials[i]].key;
            let resolved = colors.get(key).copied().or_else(|| {
                if !has_default_slot {
                    crate::parametric::resolve_slot_color(key, colors)
                } else {
                    None
                }
            });
            if let Some(color) = resolved {
                for vertex in triangle.as_chunks_mut::<10>().0 {
                    vertex[6..9].copy_from_slice(&color.rgb());
                }
                if let Some(texture) = &mut mesh.texture {
                    for uv in texture.coordinates[i * 15..i * 15 + 15]
                        .as_chunks_mut::<5>()
                        .0
                    {
                        uv[2] = -1.;
                    }
                }
            }
        }
        if let Some(texture) = &mesh.texture {
            let any_textured = texture
                .coordinates
                .as_chunks::<5>()
                .0
                .iter()
                .any(|uv| uv[2] >= 0.0);
            if !any_textured {
                mesh.texture = None;
            }
        }
        mesh
    }
}
