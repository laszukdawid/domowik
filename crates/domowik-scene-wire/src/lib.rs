//! Byte transport for one derived 3D scene (issue 0088).
//!
//! In the browser the document core and the GPU renderer are separate
//! WebAssembly modules with separate memories, so a scene the core derives
//! must cross as bytes. This crate is that format, encoder and decoder
//! together, so the two sides cannot drift. It knows nothing about documents
//! or GPUs: meshes are opaque `f32` vertex arrays and instances are matrices.
//!
//! # Layout (little-endian, versions 1, 2 and 3)
//!
//! | Bytes | Content |
//! |---|---|
//! | 4 | magic `DSW1` (colour-only), `DSW2` (textured), or `DSW3` (material-bearing) |
//! | 4 | `u32` header length `h` |
//! | `h` | UTF-8 JSON [`Header`] |
//! | 0-3 | zero padding to a multiple of 4 |
//! | `4 * Σ meshFloats` | each mesh's `f32` vertices, in header order |
//! | `INSTANCE_BYTES * instances` | each instance: `u32` mesh index, `u32` flags (bit 0 transparent), then [`INSTANCE_FLOATS`] `f32`s: matrix (16), normal matrix (9), colour (4) |
//!
//! DSW1 ends at the instance table. DSW2 appends the bounded texture/UV
//! payloads described by [`TextureHeader`]. DSW3 appends optional textures
//! followed by optional packed per-vertex PBR material payloads described by
//! [`MaterialHeader`] (`8 * vertex_count` bytes per mesh: two `Unorm8x4`
//! records `[metallic, roughness, 0, flags, emissive_r, emissive_g,
//! emissive_b, 0]`). [`decode`] rejects a wrong magic, a malformed header, a
//! mesh index out of range, a non-finite float, a length that disagrees with
//! the header, duplicate descriptors, and trailing bytes; it never panics on
//! input. The vertex layout inside a mesh is the renderer's concern.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The four bytes every colour-only frame begins with.
pub const MAGIC: [u8; 4] = *b"DSW1";
/// Texture-bearing frames (without PBR materials) use DSW2; DSW1 is unchanged.
pub const TEXTURED_MAGIC: [u8; 4] = *b"DSW2";
/// Material-bearing frames (with or without textures) use DSW3; DSW1/DSW2 are unchanged.
pub const MATERIAL_MAGIC: [u8; 4] = *b"DSW3";
/// Packed PBR material bytes per vertex (`2 × Unorm8x4`).
pub const MATERIAL_BYTES_PER_VERTEX: usize = 8;
/// Maximum total material bytes permitted in one decoded/encoded frame.
pub const MAX_SCENE_MATERIAL_BYTES: usize = 64 * 1024 * 1024;

/// Derived, top-row-first sRGB RGBA8 array and five floats per vertex:
/// UV, layer (-1 for untextured), wrap S/T (0 repeat, 1 clamp, 2 mirror).
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub rgba: Vec<u8>,
    pub coordinates: Vec<f32>,
}

/// DSW2/DSW3 texture payload descriptor. After the instance table, each
/// descriptor carries `coordinate_floats * 4` little-endian float bytes then
/// `width * height * layers * 4` RGBA bytes. Both are naturally four-byte aligned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextureHeader {
    pub mesh: String,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub coordinate_floats: u64,
}

/// DSW3 material payload descriptor. Follows any texture payloads and carries
/// `byte_length == vertex_count * 8` raw bytes (naturally eight-byte aligned).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialHeader {
    pub mesh: String,
    pub byte_length: u64,
}

fn texture_size(w: u32, h: u32, layers: u32) -> Result<usize, String> {
    if w == 0 || h == 0 || w > 2048 || h > 2048 || layers == 0 || layers > 16 {
        return Err("Invalid scene texture dimensions".into());
    }
    let n = u64::from(w) * u64::from(h) * u64::from(layers) * 4;
    if n > 64 * 1024 * 1024 {
        return Err("Scene texture exceeds 64 MiB".into());
    }
    Ok(n as usize)
}
/// Floats per instance after its two `u32` words.
pub const INSTANCE_FLOATS: usize = 29;
/// Bytes per instance record.
pub const INSTANCE_BYTES: usize = 8 + 4 * INSTANCE_FLOATS;

/// Explicit procedural surface pattern vocabulary carried in DSW frame headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SurfaceFinishPattern {
    Solid,
    CeramicTile,
    MosaicLinear,
    GraniteSpeckled,
    WoodPlank,
}

/// Compact explicit procedural surface finish metadata for a single mesh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceFinish {
    pub pattern: SurfaceFinishPattern,
    pub module_m: [f32; 2],
    pub grout_m: f32,
    pub grout_color: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_color: Option<[f32; 3]>,
    pub rotation_rad: f32,
    pub roughness: f32,
    pub seed: u32,
    pub floor_top_only: bool,
    pub uv_origin: [f32; 3],
    pub uv_u_axis: [f32; 3],
    pub uv_v_axis: [f32; 3],
}

impl SurfaceFinish {
    /// Validates finiteness and physical ranges of all procedural finish parameters.
    pub fn validate(&self) -> Result<(), String> {
        if !self.module_m.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err("Invalid surface finish module dimensions".into());
        }
        if !self.grout_m.is_finite() || self.grout_m < 0.0 {
            return Err("Invalid surface finish grout width".into());
        }
        if !self
            .grout_color
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err("Invalid surface finish grout colour".into());
        }
        if let Some(sec) = self.secondary_color {
            if !sec.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) {
                return Err("Invalid surface finish secondary colour".into());
            }
        }
        if !self.rotation_rad.is_finite() {
            return Err("Invalid surface finish rotation".into());
        }
        if !self.roughness.is_finite() || !(0.0..=1.0).contains(&self.roughness) {
            return Err("Invalid surface finish roughness".into());
        }
        if !self
            .uv_origin
            .iter()
            .chain(&self.uv_u_axis)
            .chain(&self.uv_v_axis)
            .all(|v| v.is_finite())
        {
            return Err("Invalid surface finish UV basis".into());
        }
        Ok(())
    }
}

/// Header descriptor attaching a [`SurfaceFinish`] to a named mesh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishHeader {
    pub mesh: String,
    #[serde(flatten)]
    pub finish: SurfaceFinish,
}

/// Optional encoding controls for [`encode_frame`].
#[derive(Clone, Debug, Default)]
pub struct EncodeOptions<'a> {
    /// Mesh keys the receiver already holds resident. Matching meshes remain
    /// listed in `header.meshes` (keeping instance indices valid) with
    /// `mesh_floats == 0`, are recorded in `header.resident_meshes`, and have
    /// their vertex, texture, material, and finish payloads omitted.
    pub resident_meshes: Option<&'a BTreeSet<String>>,
    /// Explicit procedural surface finishes keyed by mesh name.
    pub finishes: Option<&'a BTreeMap<String, SurfaceFinish>>,
}

/// Scene-level facts, carried as JSON because they are small and varied.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub textures: Vec<TextureHeader>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<MaterialHeader>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finishes: Vec<FinishHeader>,
    /// Mesh keys whose binary payloads were omitted because the receiver
    /// already holds them resident. Empty on full frames.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resident_meshes: Vec<String>,
    /// Plan millimetres of the world origin the geometry was rebased to.
    pub origin_mm: [f64; 2],
    /// Bounding-sphere centre in world metres.
    pub center: [f32; 3],
    /// Bounding-sphere radius in world metres.
    pub radius: f32,
    /// Non-blocking derivation diagnostics, for display.
    pub diagnostics: Vec<String>,
    /// Mesh keys, in data order.
    pub meshes: Vec<String>,
    /// Float count of each mesh, parallel to `meshes`.
    pub mesh_floats: Vec<u64>,
    /// Number of instance records.
    pub instances: u64,
    /// Producer extras (for example model-decode counters); opaque here.
    #[serde(default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// One placed mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    /// Index into the frame's meshes.
    pub mesh: u32,
    pub transparent: bool,
    pub matrix: [f32; 16],
    pub normal_matrix: [f32; 9],
    pub color: [f32; 4],
}

/// A decoded frame. Mesh data is copied out of the input.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub header: Header,
    /// `(key, vertices)`, in header order. Resident meshes carry empty vertex arrays.
    pub meshes: Vec<(String, Vec<f32>)>,
    pub instances: Vec<Instance>,
    pub textures: BTreeMap<String, Texture>,
    /// Optional packed per-vertex PBR material streams (`8 * vertex_count` bytes).
    pub materials: BTreeMap<String, Vec<u8>>,
    /// Optional explicit procedural surface finishes keyed by mesh name.
    pub finishes: BTreeMap<String, SurfaceFinish>,
    /// Mesh keys omitted from this frame because the receiver holds them resident.
    pub resident_meshes: BTreeSet<String>,
}

impl Frame {
    /// True when the frame carries transform-only instance updates against a
    /// matching `sceneToken` baseline (`extra.instanceOnly == true`).
    pub fn is_instance_only(&self) -> bool {
        self.header.extra.get("instanceOnly") == Some(&serde_json::Value::Bool(true))
    }

    /// Iterates only non-resident `(key, vertices)` pairs carrying geometry to
    /// upload (skipping both `instanceOnly` frames and meshes omitted via
    /// `resident_meshes`).
    pub fn incoming_meshes(&self) -> impl Iterator<Item = (&str, &[f32])> {
        let instance_only = self.is_instance_only();
        self.meshes.iter().filter_map(move |(k, v)| {
            if instance_only || self.resident_meshes.contains(k) {
                None
            } else {
                Some((k.as_str(), v.as_slice()))
            }
        })
    }

    /// Validates that every mesh required to be resident on the receiver is
    /// present in `available_resident`. Fails closed with the sorted list of
    /// missing mesh keys so the caller can recover cleanly with a full frame.
    pub fn validate_resident_keys(
        &self,
        available_resident: &BTreeSet<String>,
    ) -> Result<(), Vec<String>> {
        let mut missing = BTreeSet::new();
        if self.is_instance_only() {
            for inst in &self.instances {
                let key = &self.meshes[inst.mesh as usize].0;
                if !available_resident.contains(key) {
                    missing.insert(key.clone());
                }
            }
        } else {
            for key in &self.resident_meshes {
                if !available_resident.contains(key) {
                    missing.insert(key.clone());
                }
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(missing.into_iter().collect())
        }
    }
}

/// Encodes a frame. `header.meshes`, `header.mesh_floats` and
/// `header.instances` are overwritten from `meshes` and `instances`.
///
/// Fails only if a mesh index is out of range or the header is too large for
/// its `u32` length field; floats are written as given.
pub fn encode<'a>(
    header: Header,
    meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
    instances: &[Instance],
) -> Result<Vec<u8>, String> {
    encode_with_materials(
        header,
        meshes,
        instances,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
}

/// Encode a scene including bounded texture arrays. Old readers reject the
/// DSW2 magic, rather than silently dropping textures. No document format or
/// C ABI change. Texture bytes are copied; callers retain ownership.
pub fn encode_textured<'a>(
    header: Header,
    meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
    instances: &[Instance],
    textures: &BTreeMap<String, Texture>,
) -> Result<Vec<u8>, String> {
    encode_with_materials(header, meshes, instances, textures, &BTreeMap::new())
}

/// Encode a scene including optional texture arrays and optional per-vertex
/// packed PBR material streams.
///
/// Emits `DSW3` whenever `materials` is non-empty (even for untextured PBR
/// meshes), `DSW2` when only `textures` is non-empty, and `DSW1` otherwise.
/// Old `DSW1`/`DSW2` readers explicitly reject `DSW3` rather than seeing
/// trailing bytes or silently dropping PBR materials.
pub fn encode_with_materials<'a>(
    header: Header,
    meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
    instances: &[Instance],
    textures: &BTreeMap<String, Texture>,
    materials: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>, String> {
    encode_frame(
        header,
        meshes,
        instances,
        textures,
        materials,
        &EncodeOptions::default(),
    )
}

/// Encodes a scene frame with optional textures, PBR materials, explicit
/// procedural surface finishes, and resident-resource omission (`PERF-05`).
///
/// Any mesh key listed in `options.resident_meshes` stays indexed in
/// `header.meshes` (with `mesh_floats == 0`) and is listed in
/// `header.resident_meshes`, while its vertex, texture, material, and finish
/// payloads are omitted from the wire bytes.
pub fn encode_frame<'a>(
    mut header: Header,
    meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
    instances: &[Instance],
    textures: &BTreeMap<String, Texture>,
    materials: &BTreeMap<String, Vec<u8>>,
    options: &EncodeOptions<'_>,
) -> Result<Vec<u8>, String> {
    let meshes: Vec<(&str, &[f32])> = meshes.into_iter().collect();
    let mut seen_meshes = BTreeSet::new();
    for (k, _) in &meshes {
        if !seen_meshes.insert(*k) {
            return Err(format!("Duplicate scene mesh key {k}"));
        }
    }
    let is_resident = |key: &str| options.resident_meshes.is_some_and(|set| set.contains(key));
    header.textures.clear();
    header.materials.clear();
    header.finishes.clear();
    header.resident_meshes.clear();
    for (key, _) in &meshes {
        if is_resident(key) {
            header.resident_meshes.push((*key).to_owned());
        }
    }
    let mut total_textures: usize = 0;
    let mut texture_payload_bytes: usize = 0;
    let mut encoded_textures: Vec<&Texture> = Vec::new();
    for (key, t) in textures {
        let mesh = meshes
            .iter()
            .find(|(k, _)| *k == key)
            .ok_or("Texture references missing mesh")?;
        if is_resident(key) {
            continue;
        }
        let size = texture_size(t.width, t.height, t.layers)?;
        total_textures = total_textures
            .checked_add(size)
            .ok_or("Scene textures overflow")?;
        let coord_bytes = t
            .coordinates
            .len()
            .checked_mul(4)
            .ok_or("Invalid scene texture payload")?;
        texture_payload_bytes = texture_payload_bytes
            .checked_add(coord_bytes)
            .and_then(|n| n.checked_add(size))
            .ok_or("Scene textures overflow")?;
        if total_textures > 128 * 1024 * 1024
            || t.rgba.len() != size
            || mesh.1.len() % 30 != 0
            || t.coordinates.len() != mesh.1.len() / 10 * 5
            || t.coordinates.iter().any(|v| !v.is_finite())
        {
            return Err("Invalid scene texture payload".into());
        }
        header.textures.push(TextureHeader {
            mesh: key.clone(),
            width: t.width,
            height: t.height,
            layers: t.layers,
            coordinate_floats: t.coordinates.len() as u64,
        });
        encoded_textures.push(t);
    }
    let mut total_materials: usize = 0;
    let mut encoded_materials: Vec<&[u8]> = Vec::new();
    for (key, bytes) in materials {
        let mesh = meshes
            .iter()
            .find(|(k, _)| *k == key)
            .ok_or("Material references missing mesh")?;
        if is_resident(key) {
            continue;
        }
        if mesh.1.len() % 30 != 0 {
            return Err("Invalid scene material mesh vertex layout".into());
        }
        let expected = (mesh.1.len() / 10)
            .checked_mul(MATERIAL_BYTES_PER_VERTEX)
            .ok_or("Scene material size overflow")?;
        if bytes.len() != expected {
            return Err("Invalid scene material payload".into());
        }
        total_materials = total_materials
            .checked_add(bytes.len())
            .ok_or("Scene materials overflow")?;
        if total_materials > MAX_SCENE_MATERIAL_BYTES {
            return Err("Scene materials exceed 64 MiB".into());
        }
        header.materials.push(MaterialHeader {
            mesh: key.clone(),
            byte_length: bytes.len() as u64,
        });
        encoded_materials.push(bytes.as_slice());
    }
    if let Some(finishes) = options.finishes {
        for (key, finish) in finishes {
            if !seen_meshes.contains(key.as_str()) {
                return Err("Surface finish references missing mesh".into());
            }
            if is_resident(key) {
                continue;
            }
            finish.validate()?;
            header.finishes.push(FinishHeader {
                mesh: key.clone(),
                finish: finish.clone(),
            });
        }
    }
    header.meshes = meshes.iter().map(|(k, _)| (*k).to_owned()).collect();
    header.mesh_floats = meshes
        .iter()
        .map(|(k, v)| if is_resident(k) { 0 } else { v.len() as u64 })
        .collect();
    header.instances = instances.len() as u64;
    if let Some(bad) = instances.iter().find(|i| i.mesh as usize >= meshes.len()) {
        return Err(format!("instance mesh index {} is out of range", bad.mesh));
    }
    let json = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    let json_len = u32::try_from(json.len()).map_err(|_| "scene header is too large")?;
    let mut floats: usize = 0;
    for (k, v) in &meshes {
        if is_resident(k) {
            continue;
        }
        floats = floats
            .checked_add(v.len())
            .ok_or("scene geometry is too large")?;
    }
    let geometry_bytes = floats.checked_mul(4).ok_or("scene geometry is too large")?;
    let instance_bytes = instances
        .len()
        .checked_mul(INSTANCE_BYTES)
        .ok_or("too many instances")?;
    let capacity = 8usize
        .checked_add(json.len())
        .and_then(|n| n.checked_add(3))
        .and_then(|n| n.checked_add(geometry_bytes))
        .and_then(|n| n.checked_add(instance_bytes))
        .and_then(|n| n.checked_add(texture_payload_bytes))
        .and_then(|n| n.checked_add(total_materials))
        .ok_or("scene frame is too large")?;
    let mut out = Vec::with_capacity(capacity);
    let magic = if !header.materials.is_empty() {
        &MATERIAL_MAGIC
    } else if !header.textures.is_empty() {
        &TEXTURED_MAGIC
    } else {
        &MAGIC
    };
    out.extend_from_slice(magic);
    out.extend_from_slice(&json_len.to_le_bytes());
    out.extend_from_slice(&json);
    out.resize(out.len().next_multiple_of(4), 0);
    for (k, vertices) in &meshes {
        if is_resident(k) {
            continue;
        }
        for v in *vertices {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    for i in instances {
        out.extend_from_slice(&i.mesh.to_le_bytes());
        out.extend_from_slice(&u32::from(i.transparent).to_le_bytes());
        for v in i.matrix.iter().chain(&i.normal_matrix).chain(&i.color) {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    for t in encoded_textures {
        for v in &t.coordinates {
            out.extend(v.to_le_bytes());
        }
        out.extend(&t.rgba);
    }
    for m in encoded_materials {
        out.extend_from_slice(m);
    }
    Ok(out)
}

/// Decodes and validates a frame. See the crate documentation for what is
/// rejected.
pub fn decode(bytes: &[u8]) -> Result<Frame, String> {
    let mut at = Reader { bytes, at: 0 };
    let magic = at.take(4)?;
    if magic != MAGIC && magic != TEXTURED_MAGIC && magic != MATERIAL_MAGIC {
        return Err("not a scene frame".into());
    }
    let json_len = at.u32()? as usize;
    if json_len > 16 * 1024 * 1024 {
        return Err("Scene header exceeds 16 MiB".into());
    }
    let header: Header =
        serde_json::from_slice(at.take(json_len)?).map_err(|e| format!("scene header: {e}"))?;
    at.take(at.at.next_multiple_of(4) - at.at)?;
    if header.meshes.len() != header.mesh_floats.len() {
        return Err("scene header mesh lists disagree".into());
    }
    if magic == MAGIC && !header.textures.is_empty() {
        return Err("Textures require DSW2 or DSW3".into());
    }
    if magic != MATERIAL_MAGIC && !header.materials.is_empty() {
        return Err("Materials require DSW3".into());
    }
    let mut meshes = Vec::with_capacity(header.meshes.len());
    let mut mesh_indices: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, (key, &count)) in header.meshes.iter().zip(&header.mesh_floats).enumerate() {
        if mesh_indices.insert(key.as_str(), idx).is_some() {
            return Err(format!("Duplicate scene mesh key {key}"));
        }
        let count = usize::try_from(count).map_err(|_| "mesh is too large")?;
        let raw = at.take(count.checked_mul(4).ok_or("mesh is too large")?)?;
        meshes.push((key.clone(), floats(raw)?));
    }
    let mut resident_meshes = BTreeSet::new();
    for key in &header.resident_meshes {
        let &mesh_idx = mesh_indices
            .get(key.as_str())
            .ok_or("Resident mesh reference not listed in header meshes")?;
        if !meshes[mesh_idx].1.is_empty() {
            return Err("Resident mesh must omit vertex payload (meshFloats must be 0)".into());
        }
        if !resident_meshes.insert(key.clone()) {
            return Err(format!("Duplicate resident mesh key {key}"));
        }
    }
    let count = usize::try_from(header.instances).map_err(|_| "too many instances")?;
    let table = at.take(
        count
            .checked_mul(INSTANCE_BYTES)
            .ok_or("too many instances")?,
    )?;
    let mut instances = Vec::with_capacity(count);
    for record in table.as_chunks::<INSTANCE_BYTES>().0 {
        let mesh = u32::from_le_bytes(record[0..4].try_into().expect("4 bytes"));
        if mesh as usize >= meshes.len() {
            return Err(format!("instance mesh index {mesh} is out of range"));
        }
        let flags = u32::from_le_bytes(record[4..8].try_into().expect("4 bytes"));
        let values = floats(&record[8..])?;
        instances.push(Instance {
            mesh,
            transparent: flags & 1 == 1,
            matrix: values[0..16].try_into().expect("16 floats"),
            normal_matrix: values[16..25].try_into().expect("9 floats"),
            color: values[25..29].try_into().expect("4 floats"),
        });
    }
    let mut textures = BTreeMap::new();
    let mut total_textures: usize = 0;
    for t in &header.textures {
        if resident_meshes.contains(&t.mesh) {
            return Err("Resident mesh must not attach texture payload".into());
        }
        let size = texture_size(t.width, t.height, t.layers)?;
        total_textures = total_textures
            .checked_add(size)
            .ok_or("Scene textures overflow")?;
        if total_textures > 128 * 1024 * 1024 {
            return Err("Scene textures exceed 128 MiB".into());
        }
        let &mesh_idx = mesh_indices
            .get(t.mesh.as_str())
            .ok_or("Texture references missing mesh")?;
        let vertices = &meshes[mesh_idx].1;
        let count = usize::try_from(t.coordinate_floats).map_err(|_| "Too many UV coordinates")?;
        if vertices.len() % 30 != 0 || count != vertices.len() / 10 * 5 {
            return Err("Texture coordinates disagree with mesh".into());
        }
        let coordinates = floats(at.take(count.checked_mul(4).ok_or("Too many UV coordinates")?)?)?;
        let rgba = at.take(size)?.to_vec();
        if textures
            .insert(
                t.mesh.clone(),
                Texture {
                    width: t.width,
                    height: t.height,
                    layers: t.layers,
                    coordinates,
                    rgba,
                },
            )
            .is_some()
        {
            return Err("Duplicate scene texture".into());
        }
    }
    let mut materials = BTreeMap::new();
    let mut total_materials: usize = 0;
    for m in &header.materials {
        if resident_meshes.contains(&m.mesh) {
            return Err("Resident mesh must not attach material payload".into());
        }
        let &mesh_idx = mesh_indices
            .get(m.mesh.as_str())
            .ok_or("Material references missing mesh")?;
        let vertices = &meshes[mesh_idx].1;
        let byte_length =
            usize::try_from(m.byte_length).map_err(|_| "Material payload too large")?;
        let expected = if vertices.len() % 30 == 0 {
            (vertices.len() / 10)
                .checked_mul(MATERIAL_BYTES_PER_VERTEX)
                .ok_or("Material payload size overflow")?
        } else {
            return Err("Material mesh vertex layout is not whole triangles".into());
        };
        if byte_length != expected {
            return Err("Material payload disagrees with mesh".into());
        }
        total_materials = total_materials
            .checked_add(byte_length)
            .ok_or("Scene materials overflow")?;
        if total_materials > MAX_SCENE_MATERIAL_BYTES {
            return Err("Scene materials exceed 64 MiB".into());
        }
        let payload = at.take(byte_length)?.to_vec();
        if materials.insert(m.mesh.clone(), payload).is_some() {
            return Err("Duplicate scene material".into());
        }
    }
    let mut finishes = BTreeMap::new();
    for f in &header.finishes {
        if !mesh_indices.contains_key(f.mesh.as_str()) {
            return Err("Surface finish references missing mesh".into());
        }
        if resident_meshes.contains(&f.mesh) {
            return Err("Resident mesh must not attach surface finish payload".into());
        }
        f.finish.validate()?;
        if finishes.insert(f.mesh.clone(), f.finish.clone()).is_some() {
            return Err("Duplicate scene surface finish".into());
        }
    }
    if at.at != bytes.len() {
        return Err(format!(
            "{} trailing bytes after the scene frame",
            bytes.len() - at.at
        ));
    }
    Ok(Frame {
        header,
        meshes,
        instances,
        textures,
        materials,
        finishes,
        resident_meshes,
    })
}

fn floats(raw: &[u8]) -> Result<Vec<f32>, String> {
    let values: Vec<f32> = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    if values.iter().any(|v| !v.is_finite()) {
        return Err("scene frame carries a non-finite float".into());
    }
    Ok(values)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let Some(end) = end else {
            return Err("scene frame is truncated".into());
        };
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_round_trip_and_truncations_or_invalid_shapes_are_refused() {
        let (header, meshes, instances) = sample();
        let texture = Texture {
            width: 2,
            height: 1,
            layers: 1,
            rgba: vec![255; 8],
            coordinates: [0.25, 0.5, 0., 1., 1.].repeat(3),
        };
        let mut textures = BTreeMap::from([("wall".into(), texture)]);
        let bytes = encode_textured(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &textures,
        )
        .unwrap();
        assert_eq!(&bytes[..4], &TEXTURED_MAGIC);
        assert_eq!(decode(&bytes).unwrap().textures, textures);
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end]).is_err());
        }
        let mut bad = bytes.clone();
        bad[..4].copy_from_slice(&MAGIC);
        assert!(decode(&bad).is_err());
        textures.get_mut("wall").unwrap().layers = 17;
        assert!(encode_textured(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &textures
        )
        .is_err());
        textures.get_mut("wall").unwrap().layers = 1;
        textures.get_mut("wall").unwrap().coordinates[0] = f32::NAN;
        assert!(encode_textured(
            header,
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &textures
        )
        .is_err());
    }

    type Meshes = Vec<(String, Vec<f32>)>;

    fn sample() -> (Header, Meshes, Vec<Instance>) {
        let header = Header {
            origin_mm: [1500.0, -250.5],
            center: [1.0, 1.25, -2.0],
            radius: 7.5,
            diagnostics: vec!["missing model".into()],
            extra: serde_json::Map::from_iter([("modelDecodes".into(), 3.into())]),
            ..Header::default()
        };
        let meshes = vec![
            ("wall".to_owned(), (0..30).map(|v| v as f32 * 0.5).collect()),
            ("empty".to_owned(), vec![]),
            ("sha256:ab".to_owned(), vec![-1.0; 10]),
        ];
        let mut matrix = [0.0; 16];
        matrix[0] = 1.0;
        matrix[15] = 1.0;
        let instances = vec![
            Instance {
                mesh: 0,
                transparent: false,
                matrix,
                normal_matrix: [0.5; 9],
                color: [1.0, 0.0, 0.0, 1.0],
            },
            Instance {
                mesh: 2,
                transparent: true,
                matrix,
                normal_matrix: [1.0; 9],
                color: [0.2, 0.3, 0.4, 0.5],
            },
        ];
        (header, meshes, instances)
    }

    fn encoded() -> (Vec<u8>, Header, Meshes, Vec<Instance>) {
        let (header, meshes, instances) = sample();
        let bytes = encode(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
        )
        .unwrap();
        (bytes, header, meshes, instances)
    }

    #[test]
    fn a_frame_round_trips_exactly() {
        let (bytes, header, meshes, instances) = encoded();
        let frame = decode(&bytes).unwrap();
        assert_eq!(frame.meshes, meshes);
        assert_eq!(frame.instances, instances);
        assert_eq!(frame.header.origin_mm, header.origin_mm);
        assert_eq!(frame.header.diagnostics, header.diagnostics);
        assert_eq!(frame.header.extra, header.extra);
        assert_eq!(frame.header.meshes, ["wall", "empty", "sha256:ab"]);
        assert_eq!(frame.header.mesh_floats, [30, 0, 10]);
        assert_eq!(bytes.len() % 4, 0);
    }

    #[test]
    fn every_truncation_and_any_extension_is_refused() {
        let (bytes, ..) = encoded();
        for len in 0..bytes.len() {
            assert!(
                decode(&bytes[..len]).is_err(),
                "prefix of {len} bytes accepted"
            );
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(decode(&longer).unwrap_err().contains("trailing"));
    }

    #[test]
    fn corrupt_fields_are_refused_without_panicking() {
        let (bytes, ..) = encoded();
        let mut magic = bytes.clone();
        magic[0] = b'X';
        assert!(decode(&magic).is_err());
        // The last instance's mesh index, then one of its floats.
        let record = bytes.len() - INSTANCE_BYTES;
        let mut index = bytes.clone();
        index[record..record + 4].copy_from_slice(&9u32.to_le_bytes());
        assert!(decode(&index).unwrap_err().contains("out of range"));
        let mut nan = bytes.clone();
        nan[record + 8..record + 12].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(decode(&nan).unwrap_err().contains("non-finite"));
        // Flip every byte in turn: refused or decoded, never a panic.
        for i in 0..bytes.len() {
            let mut flipped = bytes.clone();
            flipped[i] ^= 0xff;
            let _ = decode(&flipped);
        }
    }

    #[test]
    fn an_out_of_range_instance_is_not_encoded() {
        let (header, meshes, mut instances) = sample();
        instances[0].mesh = 3;
        let result = encode(
            header,
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
        );
        assert!(result.is_err());
    }

    #[test]
    fn dsw3_round_trips_with_and_without_textures_and_preserves_dsw1_dsw2() {
        let (header, meshes, instances) = sample();
        // DSW1 stays untouched when no textures/materials are supplied.
        let dsw1 = encode(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
        )
        .unwrap();
        assert_eq!(&dsw1[..4], &MAGIC);
        let decoded1 = decode(&dsw1).unwrap();
        assert!(decoded1.textures.is_empty());
        assert!(decoded1.materials.is_empty());

        // Untextured PBR mesh emits DSW3 (empty textures, non-empty materials).
        let chrome_vert: [u8; 8] = [245, 33, 0, 1, 0, 0, 0, 0];
        let wall_materials: Vec<u8> = chrome_vert.repeat(3);
        let materials = BTreeMap::from([("wall".to_owned(), wall_materials.clone())]);
        let dsw3_plain = encode_with_materials(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &materials,
        )
        .unwrap();
        assert_eq!(&dsw3_plain[..4], &MATERIAL_MAGIC);
        assert_eq!(dsw3_plain.len() % 4, 0);
        let decoded3_plain = decode(&dsw3_plain).unwrap();
        assert!(decoded3_plain.textures.is_empty());
        assert_eq!(decoded3_plain.materials, materials);
        assert_eq!(decoded3_plain.meshes, meshes);
        assert_eq!(decoded3_plain.instances, instances);

        // Textured + PBR mesh emits DSW3 with both sections intact.
        let texture = Texture {
            width: 2,
            height: 1,
            layers: 1,
            rgba: vec![255; 8],
            coordinates: [0.25, 0.5, 0., 1., 1.].repeat(3),
        };
        let textures = BTreeMap::from([("wall".to_owned(), texture)]);
        let dsw3_full = encode_with_materials(
            header,
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &textures,
            &materials,
        )
        .unwrap();
        assert_eq!(&dsw3_full[..4], &MATERIAL_MAGIC);
        let decoded3_full = decode(&dsw3_full).unwrap();
        assert_eq!(decoded3_full.textures, textures);
        assert_eq!(decoded3_full.materials, materials);
    }

    #[test]
    fn dsw3_rejects_truncations_trailing_bytes_magic_downgrade_and_invalid_materials() {
        let (header, meshes, instances) = sample();
        let materials =
            BTreeMap::from([("wall".to_owned(), [245, 33, 0, 1, 10, 20, 30, 0].repeat(3))]);
        let bytes = encode_with_materials(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &materials,
        )
        .unwrap();
        // Every prefix truncation refused.
        for end in 0..bytes.len() {
            assert!(
                decode(&bytes[..end]).is_err(),
                "DSW3 prefix of {end} bytes accepted"
            );
        }
        // Any trailing byte refused.
        let mut extended = bytes.clone();
        extended.push(0);
        assert!(decode(&extended).unwrap_err().contains("trailing"));

        // Downgrading magic to DSW1 or DSW2 when header declares materials is refused.
        for bad_magic in [MAGIC, TEXTURED_MAGIC] {
            let mut downgraded = bytes.clone();
            downgraded[..4].copy_from_slice(&bad_magic);
            assert!(decode(&downgraded).is_err());
        }

        // Wrong byte length refused by encoder.
        let bad_len = BTreeMap::from([("wall".to_owned(), vec![0u8; 16])]);
        assert!(encode_with_materials(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &bad_len,
        )
        .is_err());

        // Missing mesh reference refused by encoder.
        let missing = BTreeMap::from([("nonexistent".to_owned(), vec![0u8; 24])]);
        assert!(encode_with_materials(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &missing,
        )
        .is_err());

        // Non-triangle mesh ("sha256:ab" has 10 floats = 1 vertex) refused.
        let non_tri = BTreeMap::from([("sha256:ab".to_owned(), vec![0u8; 8])]);
        assert!(encode_with_materials(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &non_tri,
        )
        .is_err());

        // Duplicate mesh keys refused by encoder.
        assert!(encode_with_materials(
            header.clone(),
            [
                ("dup", meshes[0].1.as_slice()),
                ("dup", meshes[0].1.as_slice())
            ],
            &[],
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .is_err());

        // Crafted DSW3 with duplicate material descriptors in header is refused by decoder.
        let bad_header = Header {
            meshes: vec!["wall".into()],
            mesh_floats: vec![30],
            instances: 0,
            materials: vec![
                MaterialHeader {
                    mesh: "wall".into(),
                    byte_length: 24,
                },
                MaterialHeader {
                    mesh: "wall".into(),
                    byte_length: 24,
                },
            ],
            ..Header::default()
        };
        let json = serde_json::to_vec(&bad_header).unwrap();
        let mut crafted = Vec::new();
        crafted.extend_from_slice(&MATERIAL_MAGIC);
        crafted.extend_from_slice(&(json.len() as u32).to_le_bytes());
        crafted.extend_from_slice(&json);
        crafted.resize(crafted.len().next_multiple_of(4), 0);
        crafted.extend_from_slice(&[0u8; 30 * 4]);
        crafted.extend_from_slice(&[0u8; 48]);
        assert!(decode(&crafted).unwrap_err().contains("Duplicate"));

        // Crafted DSW3 with mismatched byteLength is refused by decoder.
        let bad_len_header = Header {
            meshes: vec!["wall".into()],
            mesh_floats: vec![30],
            instances: 0,
            materials: vec![MaterialHeader {
                mesh: "wall".into(),
                byte_length: 16,
            }],
            ..Header::default()
        };
        let json = serde_json::to_vec(&bad_len_header).unwrap();
        let mut crafted = Vec::new();
        crafted.extend_from_slice(&MATERIAL_MAGIC);
        crafted.extend_from_slice(&(json.len() as u32).to_le_bytes());
        crafted.extend_from_slice(&json);
        crafted.resize(crafted.len().next_multiple_of(4), 0);
        crafted.extend_from_slice(&[0u8; 30 * 4]);
        crafted.extend_from_slice(&[0u8; 16]);
        assert!(decode(&crafted).unwrap_err().contains("disagrees"));
    }

    #[test]
    fn resident_mesh_omission_shrinks_frame_and_validates_fail_closed() {
        let (header, meshes, instances) = sample();
        let texture = Texture {
            width: 2,
            height: 1,
            layers: 1,
            rgba: vec![200; 8],
            coordinates: [0.25, 0.5, 0., 1., 1.].repeat(3),
        };
        let wall_mat = [245u8, 33, 0, 1, 0, 0, 0, 0].repeat(3);
        let textures = BTreeMap::from([("wall".to_owned(), texture)]);
        let materials = BTreeMap::from([("wall".to_owned(), wall_mat)]);

        let full = encode_frame(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &textures,
            &materials,
            &EncodeOptions::default(),
        )
        .unwrap();

        // Omit "wall" as already resident on the receiver.
        let resident = BTreeSet::from(["wall".to_owned()]);
        let delta = encode_frame(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &textures,
            &materials,
            &EncodeOptions {
                resident_meshes: Some(&resident),
                finishes: None,
            },
        )
        .unwrap();
        assert!(
            delta.len() < full.len(),
            "resident omission must shrink frame ({} vs {})",
            delta.len(),
            full.len()
        );
        let decoded = decode(&delta).unwrap();
        assert_eq!(decoded.resident_meshes, resident);
        assert_eq!(decoded.instances, instances);
        assert!(decoded.textures.is_empty());
        assert!(decoded.materials.is_empty());
        // Mesh table retains original indices, with 0 floats on the omitted entry.
        assert_eq!(decoded.meshes[0], ("wall".to_owned(), vec![]));
        assert_eq!(decoded.meshes[2], meshes[2]);
        // incoming_meshes yields only non-resident payloads.
        let incoming: Vec<&str> = decoded.incoming_meshes().map(|(k, _)| k).collect();
        assert_eq!(incoming, vec!["empty", "sha256:ab"]);

        // Fail-closed resident validation: succeeds when receiver holds "wall",
        // rejects with missing keys after renderer reset (empty resident cache).
        let empty_resident = BTreeSet::new();
        assert!(decoded.validate_resident_keys(&resident).is_ok());
        let missing = decoded.validate_resident_keys(&empty_resident).unwrap_err();
        assert_eq!(missing, vec!["wall".to_owned()]);
        // Full frame recovers cleanly even with an empty receiver cache.
        let decoded_full = decode(&full).unwrap();
        assert!(decoded_full.resident_meshes.is_empty());
        assert!(decoded_full.validate_resident_keys(&empty_resident).is_ok());

        // Extra resident keys not present in the current scene are ignored cleanly by encode_frame...
        let extra_res = BTreeSet::from(["missing:mesh".to_owned()]);
        let ignoring_extra = encode_frame(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &EncodeOptions {
                resident_meshes: Some(&extra_res),
                finishes: None,
            },
        )
        .unwrap();
        assert!(decode(&ignoring_extra).unwrap().resident_meshes.is_empty());

        // ...while a crafted frame whose header.residentMeshes references a missing mesh is refused by decode.
        let missing_res_header = Header {
            meshes: vec!["wall".into()],
            mesh_floats: vec![30],
            instances: 0,
            resident_meshes: vec!["missing:mesh".into()],
            ..Header::default()
        };
        let json = serde_json::to_vec(&missing_res_header).unwrap();
        let mut missing_crafted = Vec::new();
        missing_crafted.extend_from_slice(&MAGIC);
        missing_crafted.extend_from_slice(&(json.len() as u32).to_le_bytes());
        missing_crafted.extend_from_slice(&json);
        missing_crafted.resize(missing_crafted.len().next_multiple_of(4), 0);
        missing_crafted.extend_from_slice(&[0u8; 30 * 4]);
        assert!(decode(&missing_crafted)
            .unwrap_err()
            .contains("not listed in header meshes"));

        // Decoder refuses crafted frame with non-zero floats on a resident mesh.
        let bad_header = Header {
            meshes: vec!["wall".into()],
            mesh_floats: vec![30],
            instances: 0,
            resident_meshes: vec!["wall".into()],
            ..Header::default()
        };
        let json = serde_json::to_vec(&bad_header).unwrap();
        let mut crafted = Vec::new();
        crafted.extend_from_slice(&MAGIC);
        crafted.extend_from_slice(&(json.len() as u32).to_le_bytes());
        crafted.extend_from_slice(&json);
        crafted.resize(crafted.len().next_multiple_of(4), 0);
        crafted.extend_from_slice(&[0u8; 30 * 4]);
        assert!(decode(&crafted)
            .unwrap_err()
            .contains("meshFloats must be 0"));

        // Decoder refuses duplicate resident mesh keys.
        let dup_header = Header {
            meshes: vec!["wall".into()],
            mesh_floats: vec![0],
            instances: 0,
            resident_meshes: vec!["wall".into(), "wall".into()],
            ..Header::default()
        };
        let json = serde_json::to_vec(&dup_header).unwrap();
        let mut dup_crafted = Vec::new();
        dup_crafted.extend_from_slice(&MAGIC);
        dup_crafted.extend_from_slice(&(json.len() as u32).to_le_bytes());
        dup_crafted.extend_from_slice(&json);
        dup_crafted.resize(dup_crafted.len().next_multiple_of(4), 0);
        assert!(decode(&dup_crafted).unwrap_err().contains("Duplicate"));
    }

    #[test]
    fn surface_finish_round_trips_and_rejects_invalid_or_resident_attached_finishes() {
        let (header, meshes, instances) = sample();
        let finish = SurfaceFinish {
            pattern: SurfaceFinishPattern::CeramicTile,
            module_m: [0.6, 0.6],
            grout_m: 0.003,
            grout_color: [0.72, 0.70, 0.66],
            secondary_color: Some([0.82, 0.79, 0.74]),
            rotation_rad: 0.25,
            roughness: 0.35,
            seed: 42,
            floor_top_only: true,
            uv_origin: [0.0, 0.0, 0.0],
            uv_u_axis: [1.0, 0.0, 0.0],
            uv_v_axis: [0.0, 0.0, -1.0],
        };
        let finishes = BTreeMap::from([("wall".to_owned(), finish.clone())]);
        let bytes = encode_frame(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &EncodeOptions {
                resident_meshes: None,
                finishes: Some(&finishes),
            },
        )
        .unwrap();
        // Finishes travel in header JSON without breaking DSW1 magic when no textures/materials exist.
        assert_eq!(&bytes[..4], &MAGIC);
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.finishes.get("wall"), Some(&finish));

        // Omitting "wall" as resident also omits its surface finish cleanly.
        let resident = BTreeSet::from(["wall".to_owned()]);
        let omitted = encode_frame(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &EncodeOptions {
                resident_meshes: Some(&resident),
                finishes: Some(&finishes),
            },
        )
        .unwrap();
        let decoded_omitted = decode(&omitted).unwrap();
        assert!(decoded_omitted.finishes.is_empty());

        // Invalid finish parameters (zero module, out-of-range roughness) are rejected.
        let mut bad_finish = finish.clone();
        bad_finish.module_m = [0.0, 0.6];
        let bad_map = BTreeMap::from([("wall".to_owned(), bad_finish)]);
        assert!(encode_frame(
            header.clone(),
            meshes.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
            &instances,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &EncodeOptions {
                resident_meshes: None,
                finishes: Some(&bad_map),
            },
        )
        .is_err());

        // Decoder rejects finish attached to a resident mesh.
        let bad_header = Header {
            meshes: vec!["wall".into()],
            mesh_floats: vec![0],
            instances: 0,
            resident_meshes: vec!["wall".into()],
            finishes: vec![FinishHeader {
                mesh: "wall".into(),
                finish,
            }],
            ..Header::default()
        };
        let json = serde_json::to_vec(&bad_header).unwrap();
        let mut crafted = Vec::new();
        crafted.extend_from_slice(&MAGIC);
        crafted.extend_from_slice(&(json.len() as u32).to_le_bytes());
        crafted.extend_from_slice(&json);
        crafted.resize(crafted.len().next_multiple_of(4), 0);
        assert!(decode(&crafted)
            .unwrap_err()
            .contains("must not attach surface finish"));
    }
}
