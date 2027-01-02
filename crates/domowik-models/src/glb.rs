use super::*;
use serde_json::Value;
type Matrix = [f64; 16];
type Images = std::collections::BTreeMap<usize, std::sync::Arc<texture::Image>>;
const IDENTITY: Matrix = [
    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
];

fn integer(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| "Invalid glTF integer".into())
}
fn offset(v: &Value) -> Result<usize, String> {
    if v.is_null() {
        Ok(0)
    } else {
        integer(v)
    }
}
fn at<'a>(root: &'a Value, key: &str, i: usize) -> Result<&'a Value, String> {
    root[key]
        .as_array()
        .and_then(|a| a.get(i))
        .ok_or_else(|| format!("Invalid glTF {key} reference"))
}
fn u32_at(bytes: &[u8], i: usize) -> Result<u32, String> {
    Ok(u32::from_le_bytes(
        bytes
            .get(i..i + 4)
            .ok_or("Truncated GLB")?
            .try_into()
            .map_err(|_| "Truncated GLB")?,
    ))
}
fn view<'a>(j: &Value, bin: &'a [u8], i: usize) -> Result<&'a [u8], String> {
    let v = at(j, "bufferViews", i)?;
    if integer(&v["buffer"])? != 0 {
        return Err("External glTF buffers are not fetched".into());
    }
    let start = offset(&v["byteOffset"])?;
    let len = integer(&v["byteLength"])?;
    bin.get(start..start.checked_add(len).ok_or("GLB buffer range overflow")?)
        .ok_or_else(|| "GLB buffer view is truncated".into())
}

fn accessor(j: &Value, bin: &[u8], id: usize, positions: bool) -> Result<Vec<f64>, String> {
    let a = at(j, "accessors", id)?;
    if !a["sparse"].is_null() {
        return Err("Sparse glTF accessors are not supported".into());
    }
    let count = integer(&a["count"])?;
    if count
        > if positions {
            MAX_VERTICES
        } else {
            MAX_VERTICES * 3
        }
    {
        return Err("glTF accessor exceeds the preview budget".into());
    }
    let components = if positions { 3 } else { 1 };
    if a["type"] != if positions { "VEC3" } else { "SCALAR" } {
        return Err("Invalid glTF accessor shape".into());
    }
    let kind = integer(&a["componentType"])?;
    if positions && kind != 5126 {
        return Err("glTF positions must be float32".into());
    }
    let size = match kind {
        5121 => 1,
        5123 => 2,
        5125 | 5126 => 4,
        _ => return Err("Unsupported glTF component type".into()),
    };
    let v = at(j, "bufferViews", integer(&a["bufferView"])?)?;
    let bytes = view(j, bin, integer(&a["bufferView"])?)?;
    let stride = if v["byteStride"].is_null() {
        size * components
    } else {
        integer(&v["byteStride"])?
    };
    if stride < size * components || stride > 256 {
        return Err("Invalid glTF accessor stride".into());
    }
    let start = offset(&a["byteOffset"])?;
    let needed = count
        .saturating_sub(1)
        .checked_mul(stride)
        .and_then(|n| n.checked_add(size * components))
        .and_then(|n| n.checked_add(start))
        .ok_or("glTF accessor range overflow")?;
    if count == 0 || needed > bytes.len() {
        return Err("Truncated glTF accessor".into());
    }
    let mut values = Vec::with_capacity(count * components);
    for i in 0..count {
        for c in 0..components {
            let p = start + i * stride + c * size;
            let value = match kind {
                5121 => bytes[p] as f64,
                5123 => u16::from_le_bytes([bytes[p], bytes[p + 1]]) as f64,
                5125 => u32_at(bytes, p)? as f64,
                _ => f32::from_le_bytes(
                    bytes[p..p + 4]
                        .try_into()
                        .map_err(|_| "Truncated position")?,
                ) as f64,
            };
            if !value.is_finite() {
                return Err("Non-finite glTF position".into());
            }
            values.push(value);
        }
    }
    Ok(values)
}

fn array<const N: usize>(v: &Value, default: [f64; N]) -> Result<[f64; N], String> {
    if v.is_null() {
        return Ok(default);
    }
    let values = v
        .as_array()
        .filter(|a| a.len() == N)
        .ok_or("Invalid glTF transform")?;
    let mut out = default;
    for i in 0..N {
        out[i] = values[i]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or("Non-finite glTF transform")?;
    }
    Ok(out)
}
fn scalar_clamped(v: &Value, default: f64) -> Result<f64, String> {
    if v.is_null() {
        return Ok(default);
    }
    v.as_f64()
        .filter(|n| n.is_finite())
        .map(|n| n.clamp(0.0, 1.0))
        .ok_or_else(|| "Invalid glTF scalar material factor".into())
}
fn array_clamped<const N: usize>(v: &Value, default: [f64; N]) -> Result<[f64; N], String> {
    array(v, default).map(|values| values.map(|n| n.clamp(0.0, 1.0)))
}
fn local(node: &Value) -> Result<Matrix, String> {
    if !node["matrix"].is_null() {
        return array(&node["matrix"], IDENTITY);
    }
    let [x, y, z, w] = array(&node["rotation"], [0., 0., 0., 1.])?;
    let s = array(&node["scale"], [1., 1., 1.])?;
    let t = array(&node["translation"], [0., 0., 0.])?;
    Ok([
        (1. - 2. * (y * y + z * z)) * s[0],
        2. * (x * y + z * w) * s[0],
        2. * (x * z - y * w) * s[0],
        0.,
        2. * (x * y - z * w) * s[1],
        (1. - 2. * (x * x + z * z)) * s[1],
        2. * (y * z + x * w) * s[1],
        0.,
        2. * (x * z + y * w) * s[2],
        2. * (y * z - x * w) * s[2],
        (1. - 2. * (x * x + y * y)) * s[2],
        0.,
        t[0],
        t[1],
        t[2],
        1.,
    ])
}
fn multiply(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[(i / 4) * 4 + k]).sum())
}
fn transform(m: Matrix, p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| m[i] * p[0] + m[4 + i] * p[1] + m[8 + i] * p[2] + m[12 + i])
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
/// Returns `(normal_matrix_columns, flip_winding)` for the upper-left 3x3
/// linear part of `m`. Columns are scaled to preserve the exact inverse-
/// transpose direction and sign without overflow/underflow; singular transforms
/// return `(None, false)` so callers fall back to computed face normals.
fn normal_transform(m: Matrix) -> (Option<[[f64; 3]; 3]>, bool) {
    let raw = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
    let scale = raw.iter().flatten().fold(0.0f64, |acc, v| acc.max(v.abs()));
    if !scale.is_finite() || scale == 0.0 {
        return (None, false);
    }
    let c = raw.map(|col| col.map(|v| v / scale));
    let cof = [cross(c[1], c[2]), cross(c[2], c[0]), cross(c[0], c[1])];
    let det = dot(c[0], cof[0]);
    if !det.is_finite() || det.abs() <= 1e-12 {
        return (None, false);
    }
    let cols_max = cof.iter().flatten().fold(0.0f64, |acc, v| acc.max(v.abs()));
    if !cols_max.is_finite() || cols_max == 0.0 {
        return (None, false);
    }
    let inv = if det < 0.0 {
        -1.0 / cols_max
    } else {
        1.0 / cols_max
    };
    let cols = cof.map(|col| col.map(|v| v * inv));
    (Some(cols), det < 0.0)
}
fn transform_normal(cols: [[f64; 3]; 3], n: [f64; 3]) -> [f64; 3] {
    if !n.iter().all(|v| v.is_finite()) {
        return [0.0; 3];
    }
    let n_len = n[0].hypot(n[1]).hypot(n[2]);
    if !n_len.is_finite() || n_len <= 1e-12 {
        return [0.0; 3];
    }
    let u = [n[0] / n_len, n[1] / n_len, n[2] / n_len];
    let out = std::array::from_fn::<_, 3, _>(|i| {
        cols[0][i] * u[0] + cols[1][i] * u[1] + cols[2][i] * u[2]
    });
    let len = out[0].hypot(out[1]).hypot(out[2]);
    if !len.is_finite() || len <= 1e-15 {
        return [0.0; 3];
    }
    [out[0] / len, out[1] / len, out[2] / len]
}

struct TextureInfo {
    surface: texture::Surface,
    attribute: String,
    scale: [f64; 2],
    offset: [f64; 2],
    rotation: f64,
}

fn texture_info(
    j: &Value,
    bin: &[u8],
    material: &Value,
    images: &mut Images,
) -> Result<Option<TextureInfo>, String> {
    let info = &material["pbrMetallicRoughness"]["baseColorTexture"];
    if info.is_null() {
        return Ok(None);
    }
    let t = at(j, "textures", integer(&info["index"])?)?;
    let source = if !t["extensions"]["EXT_texture_webp"].is_null() {
        integer(&t["extensions"]["EXT_texture_webp"]["source"])?
    } else {
        integer(&t["source"])?
    };
    if let std::collections::btree_map::Entry::Vacant(entry) = images.entry(source) {
        let image = at(j, "images", source)?;
        if !image["uri"].is_null() {
            return Err("External/base64 glTF images are not fetched".into());
        }
        let data = view(j, bin, integer(&image["bufferView"])?)?;
        let decoded = texture::decode(
            data,
            image["mimeType"]
                .as_str()
                .ok_or("Missing image MIME type")?,
        )?;
        entry.insert(decoded);
        if images.len() > texture::MAX_LAYERS
            || images.values().map(|i| i.rgba.len()).sum::<usize>() > texture::MAX_TEXTURE_BYTES
        {
            return Err("Decoded base-colour images exceed model budget".into());
        }
    }
    let sampler = if t["sampler"].is_null() {
        &Value::Null
    } else {
        at(j, "samplers", integer(&t["sampler"])?)?
    };
    let wrap = |v: &Value| -> Result<u8, String> {
        match v.as_u64() {
            None if v.is_null() => Ok(0),
            Some(10497) => Ok(0),
            Some(33071) => Ok(1),
            Some(33648) => Ok(2),
            _ => Err("Invalid glTF texture wrap mode".into()),
        }
    };
    let transform = &info["extensions"]["KHR_texture_transform"];
    let texcoord = if !transform["texCoord"].is_null() {
        offset(&transform["texCoord"])?
    } else {
        offset(&info["texCoord"])?
    };
    if texcoord > 1 {
        return Err("Only TEXCOORD_0 and TEXCOORD_1 are supported".into());
    }
    let rotation = if transform["rotation"].is_null() {
        0.
    } else {
        transform["rotation"]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or("Invalid texture rotation")?
    };
    Ok(Some(TextureInfo {
        surface: texture::Surface {
            image: images[&source].clone(),
            wrap: [wrap(&sampler["wrapS"])?, wrap(&sampler["wrapT"])?],
        },
        attribute: format!("TEXCOORD_{texcoord}"),
        scale: array(&transform["scale"], [1.; 2])?,
        offset: array(&transform["offset"], [0.; 2])?,
        rotation,
    }))
}

fn uv_accessor(j: &Value, bin: &[u8], id: usize, count: usize) -> Result<Vec<[f64; 2]>, String> {
    let a = at(j, "accessors", id)?;
    if a["type"] != "VEC2" || integer(&a["count"])? != count || !a["sparse"].is_null() {
        return Err("Invalid glTF UV accessor".into());
    }
    let kind = integer(&a["componentType"])?;
    let size = match kind {
        5126 => 4,
        5121 if a["normalized"] == true => 1,
        5123 if a["normalized"] == true => 2,
        _ => return Err("Unsupported glTF UV component type".into()),
    };
    let v = at(j, "bufferViews", integer(&a["bufferView"])?)?;
    let bytes = view(j, bin, integer(&a["bufferView"])?)?;
    let stride = if v["byteStride"].is_null() {
        size * 2
    } else {
        integer(&v["byteStride"])?
    };
    let start = offset(&a["byteOffset"])?;
    if stride < size * 2
        || stride > 256
        || count == 0
        || (count - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(start))
            .and_then(|n| n.checked_add(size * 2))
            .is_none_or(|n| n > bytes.len())
    {
        return Err("Truncated/invalid glTF UV accessor".into());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let mut uv = [0.; 2];
        for (c, value) in uv.iter_mut().enumerate() {
            let at = start + i * stride + c * size;
            *value = match kind {
                5121 => f64::from(bytes[at]) / 255.,
                5123 => f64::from(u16::from_le_bytes([bytes[at], bytes[at + 1]])) / 65535.,
                _ => f64::from(f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())),
            };
        }
        if uv.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
            return Err("Non-finite/oversized texture coordinates".into());
        }
        out.push(uv);
    }
    Ok(out)
}

fn normal_accessor(
    j: &Value,
    bin: &[u8],
    id: usize,
    count: usize,
) -> Result<Vec<[f64; 3]>, String> {
    let a = at(j, "accessors", id)?;
    if a["type"] != "VEC3" || integer(&a["count"])? != count || !a["sparse"].is_null() {
        return Err("Invalid glTF normal accessor".into());
    }
    let kind = integer(&a["componentType"])?;
    let size = match kind {
        5126 => 4,
        5120 if a["normalized"] == true => 1,
        5122 if a["normalized"] == true => 2,
        _ => return Err("Unsupported glTF normal component type".into()),
    };
    let v = at(j, "bufferViews", integer(&a["bufferView"])?)?;
    let bytes = view(j, bin, integer(&a["bufferView"])?)?;
    let stride = if v["byteStride"].is_null() {
        size * 3
    } else {
        integer(&v["byteStride"])?
    };
    let start = offset(&a["byteOffset"])?;
    if stride < size * 3
        || stride > 256
        || count == 0
        || (count - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(start))
            .and_then(|n| n.checked_add(size * 3))
            .is_none_or(|n| n > bytes.len())
    {
        return Err("Truncated/invalid glTF normal accessor".into());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let mut n = [0.; 3];
        for (c, value) in n.iter_mut().enumerate() {
            let at = start + i * stride + c * size;
            *value = match kind {
                5120 => (f64::from(bytes[at] as i8) / 127.).max(-1.),
                5122 => {
                    (f64::from(i16::from_le_bytes([bytes[at], bytes[at + 1]])) / 32767.).max(-1.)
                }
                _ => f64::from(f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())),
            };
        }
        // Individual non-finite normals degrade cleanly to the zero sentinel
        // so the exact path falls back per-vertex to the computed face normal.
        out.push(if n.iter().all(|v| v.is_finite()) {
            n
        } else {
            [0.0; 3]
        });
    }
    Ok(out)
}

fn primitive(
    j: &Value,
    bin: &[u8],
    p: &Value,
    matrix: Matrix,
    triangles: &mut Vec<Triangle>,
    images: &mut Images,
) -> Result<(), String> {
    let mut color = [0.8, 0.8, 0.8, 1.0];
    let mut texture = None;
    let mut key = "default".to_owned();
    let mut name = "Default".to_owned();
    let mut pbr = None;
    if !p["material"].is_null() {
        let index = integer(&p["material"])?;
        let m = at(j, "materials", index)?;
        key = format!("gltf:{index}");
        name = m["name"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Material {}", index + 1));
        texture = texture_info(j, bin, m, images)?;
        let pbr_mr = &m["pbrMetallicRoughness"];
        color = array(&pbr_mr["baseColorFactor"], [1., 1., 1., 1.])?;
        if color.iter().any(|c| !(0.0..=1.0).contains(c)) {
            return Err("glTF base-colour factor must be in 0..1".into());
        }
        for c in &mut color[..3] {
            *c = if *c <= 0.0031308 {
                *c * 12.92
            } else {
                1.055 * c.powf(1. / 2.4) - 0.055
            };
        }
        let metallic = scalar_clamped(&pbr_mr["metallicFactor"], 1.0)?;
        let roughness = scalar_clamped(&pbr_mr["roughnessFactor"], 1.0)?;
        let emissive = array_clamped(&m["emissiveFactor"], [0.0, 0.0, 0.0])?;
        pbr = Some(appearance::PbrMaterial::new(
            metallic, roughness, emissive, true,
        ));
    }
    let material = std::sync::Arc::new(appearance::ModelMaterial::with_pbr(key, name, color, pbr));
    let draco = &p["extensions"]["KHR_draco_mesh_compression"];
    let (vertices, indices, mut uvs, normals) = if !draco.is_null() {
        let bytes = view(j, bin, integer(&draco["bufferView"])?)?;
        let limits = draco_core::DecodeLimits::default()
            .with_max_points(MAX_VERTICES as u64)
            .with_max_faces(MAX_TRIANGLES as u64)
            .with_max_decoded_bytes(MAX_BYTES as u64);
        let mut buffer = draco_core::DecoderBuffer::new(bytes).with_limits(limits);
        let mut mesh = draco_core::Mesh::new();
        draco_core::MeshDecoder::new()
            .decode(&mut buffer, &mut mesh)
            .map_err(|e| format!("Draco decode: {e}"))?;
        if mesh.num_points() > MAX_VERTICES || mesh.num_faces() > MAX_TRIANGLES {
            return Err("Decoded Draco geometry exceeds the preview budget".into());
        }
        let attribute_id = u32::try_from(integer(&draco["attributes"]["POSITION"])?)
            .map_err(|_| "Invalid Draco attribute id")?;
        let attribute = mesh
            .attribute_by_unique_id(attribute_id)
            .ok_or("Missing Draco positions")?;
        let positions = attribute.read_f32s(mesh.num_points(), 3);
        let vertices = positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
            .collect::<Vec<_>>();
        let indices = (0..mesh.num_faces())
            .flat_map(|i| {
                mesh.face(draco_core::FaceIndex(i as u32))
                    .map(|p| p.0 as usize)
            })
            .collect::<Vec<_>>();
        let uvs = if let Some(t) = &texture {
            let accessor = at(j, "accessors", integer(&p["attributes"][&t.attribute])?)?;
            if accessor["type"] != "VEC2" {
                return Err("Invalid Draco UV accessor".into());
            }
            let divisor = match integer(&accessor["componentType"])? {
                5126 => 1.,
                5121 if accessor["normalized"] == true => 255.,
                5123 if accessor["normalized"] == true => 65535.,
                _ => return Err("Unsupported Draco UV component type".into()),
            };
            let id = u32::try_from(integer(&draco["attributes"][&t.attribute])?)
                .map_err(|_| "Invalid Draco UV id")?;
            let attr = mesh
                .attribute_by_unique_id(id)
                .ok_or("Missing Draco texture coordinates")?;
            if attr.num_components() != 2 {
                return Err("Draco UV attribute must have two components".into());
            }
            attr.read_f32s(mesh.num_points(), 2)
                .as_chunks::<2>()
                .0
                .iter()
                .map(|v| [f64::from(v[0]) / divisor, f64::from(v[1]) / divisor])
                .collect()
        } else {
            vec![[0.; 2]; vertices.len()]
        };
        let normals = if draco["attributes"]["NORMAL"].is_null() {
            None
        } else {
            let id = u32::try_from(integer(&draco["attributes"]["NORMAL"])?)
                .map_err(|_| "Invalid Draco normal id")?;
            let attr = mesh
                .attribute_by_unique_id(id)
                .ok_or("Missing Draco normals")?;
            if attr.num_components() != 3 {
                return Err("Draco normal attribute must have three components".into());
            }
            Some(
                attr.read_f32s(mesh.num_points(), 3)
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|v| {
                        let n = [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])];
                        if n.iter().all(|c| c.is_finite()) {
                            n
                        } else {
                            [0.0; 3]
                        }
                    })
                    .collect::<Vec<_>>(),
            )
        };
        (vertices, indices, uvs, normals)
    } else {
        let positions = accessor(j, bin, integer(&p["attributes"]["POSITION"])?, true)?;
        if positions.len() / 3 > MAX_VERTICES {
            return Err("glTF exceeds vertex budget".into());
        }
        let vertices = positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|v| [v[0], v[1], v[2]])
            .collect::<Vec<_>>();
        let indices = if p["indices"].is_null() {
            (0..vertices.len()).collect()
        } else {
            accessor(j, bin, integer(&p["indices"])?, false)?
                .iter()
                .map(|v| *v as usize)
                .collect()
        };
        let uvs = if let Some(t) = &texture {
            uv_accessor(
                j,
                bin,
                integer(&p["attributes"][&t.attribute])?,
                vertices.len(),
            )?
        } else {
            vec![[0.; 2]; vertices.len()]
        };
        let normals = if p["attributes"]["NORMAL"].is_null() {
            None
        } else {
            Some(normal_accessor(
                j,
                bin,
                integer(&p["attributes"]["NORMAL"])?,
                vertices.len(),
            )?)
        };
        (vertices, indices, uvs, normals)
    };
    if let Some(t) = &texture {
        let (s, c) = t.rotation.sin_cos();
        for uv in &mut uvs {
            let [u, v] = [uv[0] * t.scale[0], uv[1] * t.scale[1]];
            *uv = [t.offset[0] + c * u - s * v, t.offset[1] + s * u + c * v];
            if uv.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
                return Err("Non-finite/oversized transformed UV".into());
            }
        }
    }
    if indices.len() < 3 {
        return Err("glTF primitive has fewer than three indices".into());
    }
    let (normal_cols, flip_winding) = normal_transform(matrix);
    let transformed_normals = match (&normals, normal_cols) {
        (Some(raw), Some(cols)) => Some(
            raw.iter()
                .map(|&n| transform_normal(cols, n))
                .collect::<Vec<_>>(),
        ),
        _ => None,
    };
    let mode = if p["mode"].is_null() {
        4
    } else {
        integer(&p["mode"])?
    };
    let faces: Box<dyn Iterator<Item = [usize; 3]>> = match mode {
        4 => Box::new(indices.as_chunks::<3>().0.iter().copied()),
        5 => Box::new(indices.windows(3).enumerate().map(|(i, v)| {
            if i % 2 == 0 {
                [v[0], v[1], v[2]]
            } else {
                [v[1], v[0], v[2]]
            }
        })),
        6 => Box::new(indices[1..].windows(2).map(|v| [indices[0], v[0], v[1]])),
        _ => return Err("Unsupported non-triangle glTF primitive".into()),
    };
    for mut face in faces {
        if triangles.len() >= MAX_TRIANGLES {
            return Err("Model exceeds triangle budget".into());
        }
        if flip_winding {
            face.swap(1, 2);
        }
        let mut points = [[0.; 3]; 3];
        for i in 0..3 {
            points[i] = transform(
                matrix,
                *vertices.get(face[i]).ok_or("Invalid glTF vertex index")?,
            );
        }
        let uv = face.map(|i| uvs[i]);
        let tri_normals = transformed_normals
            .as_ref()
            .map(|ns| face.map(|i| ns.get(i).copied().unwrap_or([0.0; 3])));
        triangles.push(Triangle {
            points,
            normals: tri_normals,
            color,
            uv,
            texture: texture.as_ref().map(|t| t.surface.clone()),
            material: material.clone(),
        });
    }
    Ok(())
}

/// Parses and returns the GLB JSON chunk root object. Assumes the header was
/// already checked by [`decode`]; still bounds-checked, never panics.
pub(crate) fn json(bytes: &[u8]) -> Result<Value, String> {
    if !bytes.starts_with(b"glTF") || bytes.len() < 20 {
        return Err("Not a binary glTF (GLB) model".into());
    }
    let json_len = u32_at(bytes, 12)? as usize;
    if u32_at(bytes, 16)? != 0x4e4f534a || json_len > 16 * 1024 * 1024 {
        return Err("Invalid GLB JSON chunk".into());
    }
    let end = 20usize.checked_add(json_len).ok_or("GLB chunk overflow")?;
    serde_json::from_slice(bytes.get(20..end).ok_or("Truncated GLB JSON")?)
        .map_err(|e| e.to_string())
}

/// The JSON chunk's `asset` object. Assumes the header was already checked by
/// [`decode`]; still bounds-checked, never panics.
pub(crate) fn asset(bytes: &[u8]) -> Result<Value, String> {
    let mut j = json(bytes)?;
    match j.get_mut("asset").map(Value::take) {
        Some(asset @ Value::Object(_)) => Ok(asset),
        _ => Err("Missing glTF asset object".into()),
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<Triangle>, String> {
    if u32_at(bytes, 4)? != 2 || u32_at(bytes, 8)? as usize != bytes.len() {
        return Err("Invalid GLB 2.0 header".into());
    }
    let json_len = u32_at(bytes, 12)? as usize;
    if u32_at(bytes, 16)? != 0x4e4f534a || json_len > 16 * 1024 * 1024 {
        return Err("Invalid GLB JSON chunk".into());
    }
    let end = 20usize.checked_add(json_len).ok_or("GLB chunk overflow")?;
    let j: Value = serde_json::from_slice(bytes.get(20..end).ok_or("Truncated GLB JSON")?)
        .map_err(|e| e.to_string())?;
    if j["asset"]["version"] != "2.0" {
        return Err("Only glTF 2.0 is supported".into());
    }
    let bin_len = u32_at(bytes, end)? as usize;
    if u32_at(bytes, end + 4)? != 0x004e4942 {
        return Err("Missing GLB binary buffer".into());
    }
    let bin = bytes
        .get(end + 8..(end + 8).checked_add(bin_len).ok_or("GLB chunk overflow")?)
        .ok_or("Truncated GLB binary chunk")?;
    let mut triangles = Vec::new();
    let mut images = Images::new();
    let nodes = j["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if nodes.len() > 10000 {
        return Err("Too many glTF nodes".into());
    }
    let roots = if let Some(scenes) = j["scenes"].as_array().filter(|s| !s.is_empty()) {
        let scene = scenes
            .get(offset(&j["scene"])?)
            .ok_or("Invalid glTF scene")?;
        scene["nodes"]
            .as_array()
            .ok_or("Missing glTF scene nodes")?
            .iter()
            .map(integer)
            .collect::<Result<Vec<_>, _>>()?
    } else {
        let mut children = std::collections::BTreeSet::new();
        for node in nodes {
            if let Some(c) = node["children"].as_array() {
                for n in c {
                    children.insert(integer(n)?);
                }
            }
        }
        (0..nodes.len()).filter(|i| !children.contains(i)).collect()
    };
    let mut stack = roots
        .into_iter()
        .map(|i| (i, IDENTITY, 0usize))
        .collect::<Vec<_>>();
    let mut seen = std::collections::BTreeSet::new();
    while let Some((id, parent, depth)) = stack.pop() {
        if depth > 128 || !seen.insert(id) {
            return Err("Invalid cyclic/shared glTF node hierarchy".into());
        }
        let node = nodes.get(id).ok_or("Invalid glTF node")?;
        if !node["skin"].is_null() {
            return Err("Skinned model preview is unsupported".into());
        }
        let matrix = multiply(parent, local(node)?);
        if !node["mesh"].is_null() {
            let mesh = at(&j, "meshes", integer(&node["mesh"])?)?;
            for p in mesh["primitives"]
                .as_array()
                .ok_or("Missing glTF primitives")?
            {
                primitive(&j, bin, p, matrix, &mut triangles, &mut images)?;
            }
        }
        if let Some(children) = node["children"].as_array() {
            for child in children.iter().rev() {
                stack.push((integer(child)?, matrix, depth + 1));
            }
        }
    }
    if nodes.is_empty() {
        if let Some(meshes) = j["meshes"].as_array() {
            for mesh in meshes {
                for p in mesh["primitives"]
                    .as_array()
                    .ok_or("Missing glTF primitives")?
                {
                    primitive(&j, bin, p, IDENTITY, &mut triangles, &mut images)?;
                }
            }
        }
    }
    Ok(triangles)
}
