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

/// Scene-level facts, carried as JSON because they are small and varied.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub textures: Vec<TextureHeader>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<MaterialHeader>,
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
    /// `(key, vertices)`, in header order.
    pub meshes: Vec<(String, Vec<f32>)>,
    pub instances: Vec<Instance>,
    pub textures: BTreeMap<String, Texture>,
    /// Optional packed per-vertex PBR material streams (`8 * vertex_count` bytes).
    pub materials: BTreeMap<String, Vec<u8>>,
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
    mut header: Header,
    meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
    instances: &[Instance],
    textures: &BTreeMap<String, Texture>,
    materials: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let meshes: Vec<(&str, &[f32])> = meshes.into_iter().collect();
    let mut seen_meshes = BTreeSet::new();
    for (k, _) in &meshes {
        if !seen_meshes.insert(*k) {
            return Err(format!("Duplicate scene mesh key {k}"));
        }
    }
    header.textures.clear();
    header.materials.clear();
    let mut total_textures: usize = 0;
    let mut texture_payload_bytes: usize = 0;
    for (key, t) in textures {
        let mesh = meshes
            .iter()
            .find(|(k, _)| *k == key)
            .ok_or("Texture references missing mesh")?;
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
    }
    let mut total_materials: usize = 0;
    for (key, bytes) in materials {
        let mesh = meshes
            .iter()
            .find(|(k, _)| *k == key)
            .ok_or("Material references missing mesh")?;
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
    }
    header.meshes = meshes.iter().map(|(k, _)| (*k).to_owned()).collect();
    header.mesh_floats = meshes.iter().map(|(_, v)| v.len() as u64).collect();
    header.instances = instances.len() as u64;
    if let Some(bad) = instances.iter().find(|i| i.mesh as usize >= meshes.len()) {
        return Err(format!("instance mesh index {} is out of range", bad.mesh));
    }
    let json = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    let json_len = u32::try_from(json.len()).map_err(|_| "scene header is too large")?;
    let mut floats: usize = 0;
    for (_, v) in &meshes {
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
    let magic = if !materials.is_empty() {
        &MATERIAL_MAGIC
    } else if !textures.is_empty() {
        &TEXTURED_MAGIC
    } else {
        &MAGIC
    };
    out.extend_from_slice(magic);
    out.extend_from_slice(&json_len.to_le_bytes());
    out.extend_from_slice(&json);
    out.resize(out.len().next_multiple_of(4), 0);
    for (_, vertices) in &meshes {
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
    for t in textures.values() {
        for v in &t.coordinates {
            out.extend(v.to_le_bytes());
        }
        out.extend(&t.rgba);
    }
    for m in materials.values() {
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
}
