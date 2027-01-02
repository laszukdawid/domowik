//! Contract tests for exact-within-budget GLB mesh decoding, source-normal
//! preservation across transforms, named LOD budget tiers, and bounded
//! simplification fallback above budget.
mod support;

use domowik_models::{
    inspect_glb, mesh, mesh_for_budget, mesh_with_budget, MeshLodBudget, MeshLodMethod,
    DETAILED_TRIANGLE_BUDGET, INTERACTIVE_TRIANGLE_BUDGET, MIN_TRIANGLE_BUDGET,
    VALIDATION_TRIANGLE_BUDGET,
};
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

fn push_quad(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    uvs: &mut Vec<[f32; 2]>,
    indices: &mut Vec<u32>,
    pts: [[f32; 3]; 4],
    n: [f32; 3],
    uv: [[f32; 2]; 4],
) {
    let base = positions.len() as u32;
    positions.extend_from_slice(&pts);
    normals.extend_from_slice(&[n; 4]);
    uvs.extend_from_slice(&uv);
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn push_box(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    uvs: &mut Vec<[f32; 2]>,
    indices: &mut Vec<u32>,
    lo: [f32; 3],
    hi: [f32; 3],
    uv_rect: [[f32; 2]; 4],
) {
    let [x0, y0, z0] = lo;
    let [x1, y1, z1] = hi;
    // -Z (front)
    push_quad(
        positions,
        normals,
        uvs,
        indices,
        [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
        [0., 0., -1.],
        uv_rect,
    );
    // +Z (back)
    push_quad(
        positions,
        normals,
        uvs,
        indices,
        [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
        [0., 0., 1.],
        uv_rect,
    );
    // -X (left)
    push_quad(
        positions,
        normals,
        uvs,
        indices,
        [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
        [-1., 0., 0.],
        uv_rect,
    );
    // +X (right)
    push_quad(
        positions,
        normals,
        uvs,
        indices,
        [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]],
        [1., 0., 0.],
        uv_rect,
    );
    // +Y (top)
    push_quad(
        positions,
        normals,
        uvs,
        indices,
        [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]],
        [0., 1., 0.],
        uv_rect,
    );
    // -Y (bottom)
    push_quad(
        positions,
        normals,
        uvs,
        indices,
        [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
        [0., -1., 0.],
        uv_rect,
    );
}

fn encode_png_4x4() -> Vec<u8> {
    let pixels = image::RgbaImage::from_fn(4, 4, |x, y| {
        image::Rgba([
            if x < 2 { 200 } else { 140 },
            if y < 2 { 170 } else { 120 },
            95,
            255,
        ])
    });
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(pixels)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn make_grid_glb(nx: usize, nz: usize, copyright: Option<&str>) -> Vec<u8> {
    let mut positions = Vec::with_capacity((nx + 1) * (nz + 1));
    for iz in 0..=nz {
        for ix in 0..=nx {
            let x = ix as f32 / nx as f32 * 2.0;
            let z = iz as f32 / nz as f32 * 1.5;
            let y = 0.25 * (x * std::f32::consts::PI).sin() * (z * std::f32::consts::PI).cos();
            positions.push([x, y, z]);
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
    let mut asset = json!({"version": "2.0"});
    if let Some(copy) = copyright {
        asset["copyright"] = copy.into();
    }
    let j = json!({
        "asset": asset,
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos_acc}, "indices": idx_acc}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    support::pack(&j, &b.bin)
}

#[test]
fn shaker_cabinet_with_5mm_reveal_thin_handle_and_uv_seam_preserves_exact_geometry() {
    // 1800 mm x 2100 mm x 800 mm cabinet.
    // On an 800 mm deep / 1800 mm wide cabinet:
    // - 5 mm shaker panel reveal = 0.00625 of depth (< 1/128 = 0.0078125)
    // - 6 mm thin handle bar     = 0.00333 of width (< 1/128 = 0.0078125)
    // Both were previously destroyed or collapsed by unconditional 128^3 clustering.
    let width = 1.800f32;
    let height = 2.100f32;
    let depth = 0.800f32;
    let door_z = 0.024f32;
    let reveal_z = 0.029f32; // exact 5 mm shaker step from door_z

    let mut cab_pos = Vec::new();
    let mut cab_nrm = Vec::new();
    let mut cab_uv = Vec::new();
    let mut cab_idx = Vec::new();

    // Carcass box behind door.
    push_box(
        &mut cab_pos,
        &mut cab_nrm,
        &mut cab_uv,
        &mut cab_idx,
        [0.0, 0.0, 0.044],
        [width, height, depth],
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
    );

    // Shaker left stile (vertical grain UV [0.0..0.25]) and top rail
    // (horizontal grain UV [0.75..1.0]) sharing geometric seam edge at
    // (x = 0.10, y ∈ [1.95, 2.05], z = door_z).
    push_quad(
        &mut cab_pos,
        &mut cab_nrm,
        &mut cab_uv,
        &mut cab_idx,
        [
            [0.10, 0.05, door_z],
            [0.00, 0.05, door_z],
            [0.00, 2.05, door_z],
            [0.10, 2.05, door_z],
        ],
        [0.0, 0.0, -1.0],
        [[0.25, 0.0], [0.0, 0.0], [0.0, 1.0], [0.25, 1.0]],
    );
    push_quad(
        &mut cab_pos,
        &mut cab_nrm,
        &mut cab_uv,
        &mut cab_idx,
        [
            [1.70, 1.95, door_z],
            [0.10, 1.95, door_z],
            [0.10, 2.05, door_z],
            [1.70, 2.05, door_z],
        ],
        [0.0, 0.0, -1.0],
        [[1.0, 0.2], [0.75, 0.2], [0.75, 0.8], [1.0, 0.8]],
    );

    // 5 mm recessed shaker center panel at z = reveal_z (0.029 m).
    push_quad(
        &mut cab_pos,
        &mut cab_nrm,
        &mut cab_uv,
        &mut cab_idx,
        [
            [1.70, 0.15, reveal_z],
            [0.10, 0.15, reveal_z],
            [0.10, 1.95, reveal_z],
            [1.70, 1.95, reveal_z],
        ],
        [0.0, 0.0, -1.0],
        [[0.6, 0.1], [0.3, 0.1], [0.3, 0.9], [0.6, 0.9]],
    );

    // 5 mm shaker reveal inner bevel step along left inner edge (x = 0.10, z ∈ [door_z, reveal_z]).
    push_quad(
        &mut cab_pos,
        &mut cab_nrm,
        &mut cab_uv,
        &mut cab_idx,
        [
            [0.10, 0.15, reveal_z],
            [0.10, 0.15, door_z],
            [0.10, 1.95, door_z],
            [0.10, 1.95, reveal_z],
        ],
        [1.0, 0.0, 0.0],
        [[0.26, 0.1], [0.25, 0.1], [0.25, 0.9], [0.26, 0.9]],
    );

    // Thin 6 mm x 160 mm x 6 mm metal bar handle proud of the door (z ∈ [0.000, 0.006]).
    let mut hdl_pos = Vec::new();
    let mut hdl_nrm = Vec::new();
    let mut hdl_uv = Vec::new();
    let mut hdl_idx = Vec::new();
    push_box(
        &mut hdl_pos,
        &mut hdl_nrm,
        &mut hdl_uv,
        &mut hdl_idx,
        [1.650, 0.970, 0.000],
        [1.656, 1.130, 0.006],
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
    );

    let mut b = GlbBuilder::new();
    let cab_pos_acc = b.push_vec3_f32(&cab_pos);
    let cab_nrm_acc = b.push_vec3_f32(&cab_nrm);
    let cab_uv_acc = b.push_vec2_f32(&cab_uv);
    let cab_idx_acc = b.push_indices_u32(&cab_idx);

    let hdl_pos_acc = b.push_vec3_f32(&hdl_pos);
    let hdl_nrm_acc = b.push_vec3_f32(&hdl_nrm);
    let hdl_idx_acc = b.push_indices_u32(&hdl_idx);

    let png = encode_png_4x4();
    let img_view = b.push_bytes(&png);

    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "images": [{"mimeType": "image/png", "bufferView": img_view}],
        "textures": [{"source": 0}],
        "materials": [
            {
                "name": "CabinetWood",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
                    "baseColorTexture": {"index": 0}
                }
            },
            {
                "name": "MetalHandle",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.15, 0.15, 0.18, 1.0]
                }
            }
        ],
        "meshes": [{
            "primitives": [
                {
                    "material": 0,
                    "attributes": {
                        "POSITION": cab_pos_acc,
                        "NORMAL": cab_nrm_acc,
                        "TEXCOORD_0": cab_uv_acc
                    },
                    "indices": cab_idx_acc
                },
                {
                    "material": 1,
                    "attributes": {
                        "POSITION": hdl_pos_acc,
                        "NORMAL": hdl_nrm_acc
                    },
                    "indices": hdl_idx_acc
                }
            ]
        }],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let glb = support::pack(&j, &b.bin);

    let m = mesh(&glb).expect("cabinet decodes cleanly");
    assert_eq!(m.lod_method, MeshLodMethod::Exact);
    let expected_cab_tris = cab_idx.len() / 3;
    let expected_hdl_tris = hdl_idx.len() / 3;
    assert_eq!(m.source_triangles, expected_cab_tris + expected_hdl_tris);
    assert_eq!(
        m.triangles, m.source_triangles,
        "no triangles dropped on exact path"
    );
    assert_eq!(m.materials.len(), 2);
    assert_eq!(m.materials[0].key, "gltf:0");
    assert_eq!(m.materials[1].key, "gltf:1");

    // Material boundary preservation: exact triangle count per material and
    // texture layer (-1 for untextured handle, 0 for textured cabinet).
    let tex = m.texture.as_ref().expect("cabinet has base-color texture");
    let mut mat0_tris = 0usize;
    let mut mat1_tris = 0usize;
    for (ti, &mat_idx) in m.triangle_materials.iter().enumerate() {
        let layer = tex.coordinates[ti * 15 + 2];
        if mat_idx == 0 {
            mat0_tris += 1;
            assert_eq!(layer, 0.0);
        } else {
            mat1_tris += 1;
            assert_eq!(layer, -1.0);
        }
    }
    assert_eq!(mat0_tris, expected_cab_tris);
    assert_eq!(mat1_tris, expected_hdl_tris);

    // Verify exact 5 mm reveal step in normalized Z coordinates.
    let expected_door_nz = (door_z as f64 / depth as f64) - 0.5;
    let expected_reveal_nz = (reveal_z as f64 / depth as f64) - 0.5;
    let mut saw_door_z = false;
    let mut saw_reveal_z = false;
    let mut saw_reveal_bevel_normal = false;
    for v in m.vertices.as_chunks::<10>().0 {
        let z = v[2] as f64;
        if (z - expected_door_nz).abs() < 1e-5 {
            saw_door_z = true;
        }
        if (z - expected_reveal_nz).abs() < 1e-5 {
            saw_reveal_z = true;
            // Reveal inner step carries +X normal (1, 0, 0).
            if (v[3] - 1.0).abs() < 1e-5 && v[4].abs() < 1e-5 && v[5].abs() < 1e-5 {
                saw_reveal_bevel_normal = true;
            }
        }
    }
    assert!(saw_door_z, "outer shaker frame Z coordinate preserved");
    assert!(saw_reveal_z, "5 mm recessed panel Z coordinate preserved");
    assert!(
        saw_reveal_bevel_normal,
        "5 mm shaker reveal side bevel triangles survived with exact normal"
    );

    // Verify thin 6 mm handle bar width and depth preserved exactly.
    let expected_hdl_x0 = (1.650 / width as f64) - 0.5;
    let expected_hdl_x1 = (1.656 / width as f64) - 0.5;
    let mut hdl_min_x = f64::INFINITY;
    let mut hdl_max_x = f64::NEG_INFINITY;
    let mut hdl_min_z = f64::INFINITY;
    let mut hdl_max_z = f64::NEG_INFINITY;
    for (ti, tri) in m.vertices.as_chunks::<30>().0.iter().enumerate() {
        if m.triangle_materials[ti] == 1 {
            for v in tri.as_chunks::<10>().0 {
                hdl_min_x = hdl_min_x.min(v[0] as f64);
                hdl_max_x = hdl_max_x.max(v[0] as f64);
                hdl_min_z = hdl_min_z.min(v[2] as f64);
                hdl_max_z = hdl_max_z.max(v[2] as f64);
            }
        }
    }
    assert!((hdl_min_x - expected_hdl_x0).abs() < 1e-5);
    assert!((hdl_max_x - expected_hdl_x1).abs() < 1e-5);
    assert!(
        ((hdl_max_x - hdl_min_x) - (0.006 / width as f64)).abs() < 1e-5,
        "6 mm handle width preserved"
    );
    assert!((hdl_min_z - (-0.5)).abs() < 1e-5);
    assert!(
        ((hdl_max_z - hdl_min_z) - (0.006 / depth as f64)).abs() < 1e-5,
        "6 mm handle depth preserved"
    );

    // Verify UV seam preserved at the shared corner (x = 0.10, y = 2.05, z = door_z):
    // stile uses u=0.25, v=1.0; top rail uses u=0.75, v=0.8.
    let seam_nx = (0.10 / width as f64) - 0.5;
    let seam_ny = 2.05 / width as f64;
    let mut seam_uvs = Vec::new();
    for (vi, v) in m.vertices.as_chunks::<10>().0.iter().enumerate() {
        if (v[0] as f64 - seam_nx).abs() < 1e-5
            && (v[1] as f64 - seam_ny).abs() < 1e-5
            && (v[2] as f64 - expected_door_nz).abs() < 1e-5
        {
            let uv = &tex.coordinates[vi * 5..vi * 5 + 2];
            seam_uvs.push((uv[0], uv[1]));
        }
    }
    assert!(
        seam_uvs
            .iter()
            .any(|&(u, v)| (u - 0.25).abs() < 1e-5 && (v - 1.0).abs() < 1e-5),
        "stile UV at seam preserved: {seam_uvs:?}"
    );
    assert!(
        seam_uvs
            .iter()
            .any(|&(u, v)| (u - 0.75).abs() < 1e-5 && (v - 0.8).abs() < 1e-5),
        "rail UV at seam preserved: {seam_uvs:?}"
    );
}

#[test]
fn source_normals_preserve_smooth_curves_and_hard_box_corners_through_nonuniform_transforms() {
    // Part A: smooth curved vertical arc with analytical radial normals under
    // nonuniform scale + Y rotation + translation.
    let segments = 12usize;
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for i in 0..=segments {
        let theta = (i as f64 / segments as f64) * std::f64::consts::FRAC_PI_2;
        let (s, c) = theta.sin_cos();
        positions.push([c as f32, 0.0, s as f32]);
        normals.push([c as f32, 0.0, s as f32]);
        positions.push([c as f32, 1.0, s as f32]);
        normals.push([c as f32, 0.0, s as f32]);
    }
    for i in 0..segments {
        let a = (i * 2) as u32;
        indices.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
    }

    let angle = 35.0f64.to_radians();
    let half = angle * 0.5;
    let quat = [0.0, half.sin(), 0.0, half.cos()];
    let scale = [2.0f64, 0.5, 1.5];
    let translation = [10.0, 5.0, -3.0];

    let mut b = GlbBuilder::new();
    let pos_acc = b.push_vec3_f32(&positions);
    let nrm_acc = b.push_vec3_f32(&normals);
    let idx_acc = b.push_indices_u32(&indices);
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": pos_acc, "NORMAL": nrm_acc},
            "indices": idx_acc
        }]}],
        "nodes": [{
            "mesh": 0,
            "rotation": quat,
            "scale": scale,
            "translation": translation
        }],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let glb = support::pack(&j, &b.bin);
    let m = mesh(&glb).expect("smooth curved GLB decodes");
    let dims = domowik_models::dimensions(&glb).unwrap();
    let extent_x = dims.dimensions_mm[0] / 1000.0;
    let extent_z = dims.dimensions_mm[1] / 1000.0;
    assert_eq!(m.lod_method, MeshLodMethod::Exact);
    assert_eq!(m.triangles, segments * 2);

    // For M = R_y(angle) * diag(sx, sy, sz), (M^-1)^T = R_y(angle) * diag(1/sx, 1/sy, 1/sz).
    let (sa, ca) = angle.sin_cos();
    let mut smooth_differs_from_face = 0usize;
    for (ti, tri) in m.vertices.as_chunks::<30>().0.iter().enumerate() {
        let p = [
            [tri[0] as f64, tri[1] as f64, tri[2] as f64],
            [tri[10] as f64, tri[11] as f64, tri[12] as f64],
            [tri[20] as f64, tri[21] as f64, tri[22] as f64],
        ];
        let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let fn_raw = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let fn_len = fn_raw[0].hypot(fn_raw[1]).hypot(fn_raw[2]);
        let face_n = [fn_raw[0] / fn_len, fn_raw[1] / fn_len, fn_raw[2] / fn_len];

        for k in 0..3 {
            let src_idx = indices[ti * 3 + k] as usize;
            let n0 = normals[src_idx];
            // World-space analytical normal: R_y(angle) * (n0 / scale).
            let sx = n0[0] as f64 / scale[0];
            let sy = n0[1] as f64 / scale[1];
            let sz = n0[2] as f64 / scale[2];
            let wn = [ca * sx + sa * sz, sy, -sa * sx + ca * sz];
            let wn_len = wn[0].hypot(wn[1]).hypot(wn[2]);
            let wn = [wn[0] / wn_len, wn[1] / wn_len, wn[2] / wn_len];

            // Emitted mesh normal is in normalized space: normalize(diag(ex, ex, ez) * wn).
            let en_raw = [wn[0] * extent_x, wn[1] * extent_x, wn[2] * extent_z];
            let en_len = en_raw[0].hypot(en_raw[1]).hypot(en_raw[2]);
            let expected = [en_raw[0] / en_len, en_raw[1] / en_len, en_raw[2] / en_len];

            let actual = [
                tri[k * 10 + 3] as f64,
                tri[k * 10 + 4] as f64,
                tri[k * 10 + 5] as f64,
            ];
            let dot_expected =
                actual[0] * expected[0] + actual[1] * expected[1] + actual[2] * expected[2];
            assert!(
                dot_expected > 0.9999,
                "tri {ti} v{k}: actual {actual:?} vs expected {expected:?} (dot={dot_expected})"
            );

            // Round-trip back through renderer normal matrix diag(1/ex, 1/ex, 1/ez).
            let rt_raw = [
                actual[0] / extent_x,
                actual[1] / extent_x,
                actual[2] / extent_z,
            ];
            let rt_len = rt_raw[0].hypot(rt_raw[1]).hypot(rt_raw[2]);
            let rt = [rt_raw[0] / rt_len, rt_raw[1] / rt_len, rt_raw[2] / rt_len];
            let dot_world = rt[0] * wn[0] + rt[1] * wn[1] + rt[2] * wn[2];
            assert!(
                dot_world > 0.9999,
                "renderer round-trip normal mismatch: {rt:?} vs {wn:?}"
            );

            let dot_face =
                (actual[0] * face_n[0] + actual[1] * face_n[1] + actual[2] * face_n[2]).abs();
            if dot_face < 0.999 {
                smooth_differs_from_face += 1;
            }
        }
    }
    assert!(
        smooth_differs_from_face > segments,
        "smooth vertex normals must not be flattened to triangle face normals"
    );

    // Part B: hard-edge split-vertex box under nonuniform scale retains 3
    // distinct orthogonal normals at shared corner coordinates (no smearing).
    let mut box_pos = Vec::new();
    let mut box_nrm = Vec::new();
    let mut box_uv = Vec::new();
    let mut box_idx = Vec::new();
    push_box(
        &mut box_pos,
        &mut box_nrm,
        &mut box_uv,
        &mut box_idx,
        [0.0, 0.0, 0.0],
        [1.0, 1.0, 1.0],
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
    );
    let mut bb = GlbBuilder::new();
    let bpos = bb.push_vec3_f32(&box_pos);
    let bnrm = bb.push_vec3_f32(&box_nrm);
    let bidx = bb.push_indices_u32(&box_idx);
    let bj = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bb.bin.len()}],
        "bufferViews": bb.views,
        "accessors": bb.accessors,
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": bpos, "NORMAL": bnrm},
            "indices": bidx
        }]}],
        "nodes": [{"mesh": 0, "scale": [3.0, 1.2, 0.7]}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let box_mesh = mesh(&support::pack(&bj, &bb.bin)).unwrap();
    assert_eq!(box_mesh.lod_method, MeshLodMethod::Exact);
    // At corner (+0.5, height_ratio, +0.5), three orthogonal faces meet with
    // exact axis normals (+1,0,0), (0,+1,0), (0,0,+1) — never averaged!
    let mut corner_normals: Vec<[i32; 3]> = Vec::new();
    for v in box_mesh.vertices.as_chunks::<10>().0 {
        if (v[0] - 0.5).abs() < 1e-5
            && (v[1] as f64 - box_mesh.height_ratio).abs() < 1e-5
            && (v[2] - 0.5).abs() < 1e-5
        {
            corner_normals.push([
                v[3].round() as i32,
                v[4].round() as i32,
                v[5].round() as i32,
            ]);
            // Must be strictly axis-aligned (no diagonal averaged normal).
            let max_c = v[3].abs().max(v[4].abs()).max(v[5].abs());
            assert!(
                (max_c - 1.0).abs() < 1e-5,
                "hard box corner normal was smeared: {:?}",
                &v[3..6]
            );
        }
    }
    corner_normals.sort();
    corner_normals.dedup();
    assert_eq!(corner_normals, vec![[0, 0, 1], [0, 1, 0], [1, 0, 0]]);

    // Part C: mirrored node (negative scale determinant) preserves outward
    // source normals and flips triangle winding so face normals agree.
    let mut mirrored = bj.clone();
    mirrored["nodes"][0]["scale"] = json!([-1.5, 1.0, 0.8]);
    let mirrored_mesh = mesh(&support::pack(&mirrored, &bb.bin)).unwrap();
    assert_eq!(mirrored_mesh.lod_method, MeshLodMethod::Exact);
    for tri in mirrored_mesh.vertices.as_chunks::<30>().0 {
        let p = [
            [tri[0] as f64, tri[1] as f64, tri[2] as f64],
            [tri[10] as f64, tri[11] as f64, tri[12] as f64],
            [tri[20] as f64, tri[21] as f64, tri[22] as f64],
        ];
        let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let fn_raw = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let fn_len = fn_raw[0].hypot(fn_raw[1]).hypot(fn_raw[2]);
        let face_n = [fn_raw[0] / fn_len, fn_raw[1] / fn_len, fn_raw[2] / fn_len];
        for k in 0..3 {
            let n = [
                tri[k * 10 + 3] as f64,
                tri[k * 10 + 4] as f64,
                tri[k * 10 + 5] as f64,
            ];
            let dot = n[0] * face_n[0] + n[1] * face_n[1] + n[2] * face_n[2];
            assert!(
                dot > 0.999,
                "mirrored node normal {n:?} must match flipped CCW outward face normal {face_n:?}"
            );
        }
    }

    // Part D: general 4x4 matrix with shear transforms normals by the exact
    // inverse-transpose so transformed normals stay orthogonal to sheared faces.
    let mut sheared = bj;
    sheared["nodes"][0] = json!({
        "mesh": 0,
        // Column-major 4x4: X' = X + 0.75*Y, Y' = Y, Z' = 0.5*Z.
        "matrix": [
            1.0, 0.0, 0.0, 0.0,
            0.75, 1.0, 0.0, 0.0,
            0.0, 0.0, 0.5, 0.0,
            0.0, 0.0, 0.0, 1.0
        ]
    });
    let sheared_mesh = mesh(&support::pack(&sheared, &bb.bin)).unwrap();
    assert_eq!(sheared_mesh.lod_method, MeshLodMethod::Exact);
    for tri in sheared_mesh.vertices.as_chunks::<30>().0 {
        let p = [
            [tri[0] as f64, tri[1] as f64, tri[2] as f64],
            [tri[10] as f64, tri[11] as f64, tri[12] as f64],
            [tri[20] as f64, tri[21] as f64, tri[22] as f64],
        ];
        let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let fn_raw = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let fn_len = fn_raw[0].hypot(fn_raw[1]).hypot(fn_raw[2]);
        let face_n = [fn_raw[0] / fn_len, fn_raw[1] / fn_len, fn_raw[2] / fn_len];
        for k in 0..3 {
            let n = [
                tri[k * 10 + 3] as f64,
                tri[k * 10 + 4] as f64,
                tri[k * 10 + 5] as f64,
            ];
            let dot = n[0] * face_n[0] + n[1] * face_n[1] + n[2] * face_n[2];
            assert!(
                dot > 0.9999,
                "sheared normal {n:?} must stay orthogonal to sheared face (face_n={face_n:?}, dot={dot})"
            );
        }
    }
}

#[test]
fn degenerate_missing_and_singular_normals_fall_back_safely_per_vertex() {
    // Two horizontal triangles on y = 0 with unit square footprint (extent = [1, 0, 1]),
    // so norm_scale = [1, 1, 1] and geometric face normal is (0, +1, 0).
    let positions = [
        [0.0f32, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
    ];
    let normals = [
        [0.6f32, 0.8, 0.0],      // valid tilted normal
        [0.0, 0.0, 0.0],         // degenerate zero -> fallback to face normal (0, 1, 0)
        [1e-20, 0.0, 0.0],       // sub-threshold -> fallback to face normal (0, 1, 0)
        [0.0, 0.8, 0.6],         // valid tilted normal
        [f32::NAN, 1.0, 0.0],    // non-finite -> fallback to face normal (0, 1, 0)
        [f32::INFINITY, 0., 0.], // non-finite -> fallback to face normal (0, 1, 0)
    ];

    let mut b = GlbBuilder::new();
    let pos_acc = b.push_vec3_f32(&positions);
    let nrm_acc = b.push_vec3_f32(&normals);
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos_acc, "NORMAL": nrm_acc}}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let m = mesh(&support::pack(&j, &b.bin)).expect("degenerate normals fall back cleanly");
    assert_eq!(m.lod_method, MeshLodMethod::Exact);
    assert_eq!(m.triangles, 2);
    assert!(m.vertices.iter().all(|v| v.is_finite()));

    let verts: Vec<&[f32]> = m
        .vertices
        .as_chunks::<10>()
        .0
        .iter()
        .map(|v| &v[..])
        .collect();
    // Triangle 0: v0 preserves (0.6, 0.8, 0.0); v1 and v2 fall back to (0, 1, 0).
    assert!((verts[0][3] - 0.6).abs() < 1e-5 && (verts[0][4] - 0.8).abs() < 1e-5);
    for vi in [1, 2, 4, 5] {
        assert!(
            verts[vi][3].abs() < 1e-5
                && (verts[vi][4] - 1.0).abs() < 1e-5
                && verts[vi][5].abs() < 1e-5,
            "vertex {vi} should fall back to face normal (0,1,0), got {:?}",
            &verts[vi][3..6]
        );
    }
    // Triangle 1: v3 preserves (0.0, 0.8, 0.6).
    assert!((verts[3][4] - 0.8).abs() < 1e-5 && (verts[3][5] - 0.6).abs() < 1e-5);

    // Singular node transform (scale Y = 0) falls back cleanly to face normals.
    let mut singular = j.clone();
    singular["nodes"][0]["scale"] = json!([1.0, 0.0, 1.0]);
    let sm = mesh(&support::pack(&singular, &b.bin)).expect("singular transform falls back");
    assert!(sm.vertices.iter().all(|v| v.is_finite()));
    for v in sm.vertices.as_chunks::<10>().0 {
        let len = (v[3] * v[3] + v[4] * v[4] + v[5] * v[5]).sqrt();
        assert!((len - 1.0).abs() < 1e-5);
        assert!((v[4].abs() - 1.0).abs() < 1e-5);
    }
}

#[test]
fn draco_glb_preserves_exact_geometry_and_source_normals() {
    let positions = [[0f32, 0., 0.], [0., 0., 1.], [1., 0., 0.], [1., 0., 1.]];
    // Deliberately tilted smooth normals distinct from the flat (0, 1, 0) face normal.
    let normals = [
        [-0.6f32, 0.8, 0.0],
        [-0.6, 0.8, 0.0],
        [0.6, 0.8, 0.0],
        [0.6, 0.8, 0.0],
    ];
    let mut dmesh = draco_core::Mesh::new();
    for (kind, data) in [
        (
            draco_core::GeometryAttributeType::Position,
            positions.iter().flatten().copied().collect::<Vec<_>>(),
        ),
        (
            draco_core::GeometryAttributeType::Normal,
            normals.iter().flatten().copied().collect::<Vec<_>>(),
        ),
    ] {
        let mut attr = draco_core::PointAttribute::new();
        attr.init(kind, 3, draco_core::DataType::Float32, false, 4);
        for (i, v) in data.iter().enumerate() {
            attr.buffer_mut().write(i * 4, &v.to_le_bytes());
        }
        dmesh.add_attribute(attr);
    }
    dmesh.set_num_faces(2);
    dmesh.set_face(
        draco_core::FaceIndex(0),
        [0u32.into(), 1u32.into(), 2u32.into()],
    );
    dmesh.set_face(
        draco_core::FaceIndex(1),
        [2u32.into(), 1u32.into(), 3u32.into()],
    );
    let mut encoder = draco_core::MeshEncoder::new();
    encoder.set_mesh(dmesh);
    let mut encoded = draco_core::EncoderBuffer::new();
    let mut options = draco_core::EncoderOptions::new();
    options.set_global_int("encoding_speed", 10);
    encoder.encode(&options, &mut encoded).unwrap();

    let mut b = GlbBuilder::new();
    let view = b.push_bytes(encoded.data());
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": [
            {"componentType": 5126, "type": "VEC3", "count": 4},
            {"componentType": 5126, "type": "VEC3", "count": 4}
        ],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1},
            "extensions": {
                "KHR_draco_mesh_compression": {
                    "bufferView": view,
                    "attributes": {"POSITION": 0, "NORMAL": 1}
                }
            }
        }]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let m = mesh(&support::pack(&j, &b.bin)).expect("Draco GLB with normals decodes");
    assert_eq!(m.lod_method, MeshLodMethod::Exact);
    assert_eq!(m.triangles, 2);
    for v in m.vertices.as_chunks::<10>().0 {
        // Left edge vertices (-0.5) carry nx = -0.6; right edge (+0.5) carry nx = +0.6.
        let expected_nx = if v[0] < 0.0 { -0.6 } else { 0.6 };
        assert!(
            (v[3] - expected_nx).abs() < 1e-4 && (v[4] - 0.8).abs() < 1e-4,
            "Draco source normal mismatch at x={}: {:?}",
            v[0],
            &v[3..6]
        );
    }
}

#[test]
fn lod_budget_tiers_preserve_10k_meshes_and_simplify_cleanly_over_budget() {
    assert_eq!(
        MeshLodBudget::Validation.max_triangles(),
        VALIDATION_TRIANGLE_BUDGET
    );
    assert_eq!(
        MeshLodBudget::Interactive.max_triangles(),
        INTERACTIVE_TRIANGLE_BUDGET
    );
    assert_eq!(
        MeshLodBudget::Detailed.max_triangles(),
        DETAILED_TRIANGLE_BUDGET
    );
    assert_eq!(
        MeshLodBudget::Custom(1).max_triangles(),
        MIN_TRIANGLE_BUDGET
    );
    assert_eq!(
        MeshLodBudget::Custom(10_000_000).max_triangles(),
        DETAILED_TRIANGLE_BUDGET
    );

    // 10,000-triangle furniture-scale GLB: passes inspect_glb and renders exact
    // under Interactive budget (not silently crushed to 5,000).
    let glb_10k = make_grid_glb(100, 50, Some("Domowik Test"));
    let asset = inspect_glb(&glb_10k).expect("10k-tri GLB passes inspect_glb");
    assert_eq!(asset["copyright"], "Domowik Test");

    let interactive_10k = mesh(&glb_10k).expect("10k-tri GLB decodes");
    assert_eq!(interactive_10k.source_triangles, 10_000);
    assert_eq!(interactive_10k.triangles, 10_000);
    assert_eq!(interactive_10k.lod_method, MeshLodMethod::Exact);

    // Requesting a tighter custom budget simplifies cleanly and never exceeds it.
    let compact_10k =
        mesh_for_budget(&glb_10k, MeshLodBudget::Custom(1_000)).expect("10k simplifies to <= 1k");
    assert_eq!(compact_10k.source_triangles, 10_000);
    assert_eq!(compact_10k.lod_method, MeshLodMethod::Simplified);
    assert!(compact_10k.triangles > 0 && compact_10k.triangles <= 1_000);

    // 24,200-triangle GLB (above Interactive 20k, below Detailed 50k):
    // - inspect_glb succeeds cleanly
    // - Interactive simplifies to <= 20,000
    // - Detailed preserves exact 24,200 triangles
    let glb_24k = make_grid_glb(110, 110, None);
    assert!(inspect_glb(&glb_24k).is_ok());

    let interactive_24k =
        mesh_for_budget(&glb_24k, MeshLodBudget::Interactive).expect("24k interactive simplifies");
    assert_eq!(interactive_24k.source_triangles, 24_200);
    assert_eq!(interactive_24k.lod_method, MeshLodMethod::Simplified);
    assert!(
        interactive_24k.triangles > 0 && interactive_24k.triangles <= INTERACTIVE_TRIANGLE_BUDGET
    );

    let detailed_24k =
        mesh_for_budget(&glb_24k, MeshLodBudget::Detailed).expect("24k detailed stays exact");
    assert_eq!(detailed_24k.source_triangles, 24_200);
    assert_eq!(detailed_24k.triangles, 24_200);
    assert_eq!(detailed_24k.lod_method, MeshLodMethod::Exact);

    // 56,000-triangle GLB (exceeds Detailed 50k ceiling):
    // even a huge requested budget is clamped to DETAILED_TRIANGLE_BUDGET and
    // simplifies cleanly within bounded memory.
    let glb_56k = make_grid_glb(140, 200, None);
    let capped = mesh_with_budget(&glb_56k, 1_000_000).expect("56k simplifies to detailed ceiling");
    assert_eq!(capped.source_triangles, 56_000);
    assert_eq!(capped.lod_method, MeshLodMethod::Simplified);
    assert!(capped.triangles > 0 && capped.triangles <= DETAILED_TRIANGLE_BUDGET);
}

#[test]
fn malformed_normal_accessors_fail_closed() {
    let positions = [[0f32, 0., 0.], [1., 0., 0.], [0., 0., 1.]];
    let normals = [[0f32, 1., 0.], [0., 1., 0.], [0., 1., 0.]];
    let mut b = GlbBuilder::new();
    let pos_acc = b.push_vec3_f32(&positions);
    let nrm_acc = b.push_vec3_f32(&normals);
    let base = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos_acc, "NORMAL": nrm_acc}}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    assert!(mesh(&support::pack(&base, &b.bin)).is_ok());

    let mut wrong_count = base.clone();
    wrong_count["accessors"][nrm_acc]["count"] = 2.into();
    assert!(mesh(&support::pack(&wrong_count, &b.bin)).is_err());

    let mut truncated = base.clone();
    truncated["bufferViews"][nrm_acc]["byteLength"] = 12.into();
    assert!(mesh(&support::pack(&truncated, &b.bin)).is_err());

    let mut sparse = base.clone();
    sparse["accessors"][nrm_acc]["sparse"] = json!({"count": 1});
    assert!(mesh(&support::pack(&sparse, &b.bin)).is_err());

    let mut unnormalized_i8 = base;
    unnormalized_i8["accessors"][nrm_acc]["componentType"] = 5120.into();
    assert!(mesh(&support::pack(&unnormalized_i8, &b.bin)).is_err());
}

#[test]
fn quantized_strided_normals_and_small_magnitude_normals_decode_accurately() {
    // Unit horizontal triangle on Y=0 with extent [1, 0, 1] so norm_scale = [1, 1, 1].
    let positions = [[0.0f32, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]];

    // Signed normalized BYTE (5120) with byteStride = 8 and byteOffset = 4.
    // Includes -128 (must clamp to -1.0 per glTF 2.0 §3.11) and tilted (0.6, 0.8, 0).
    let mut i8_buf = vec![0u8; 3 * 8];
    let i8_normals: [[i8; 3]; 3] = [
        [-128, 0, 0], // (-1, 0, 0)
        [76, 102, 0], // (~0.598, ~0.803, 0) -> unit (~0.598, ~0.802, 0)
        [0, 127, 0],  // (0, 1, 0)
    ];
    for (idx, n) in i8_normals.iter().enumerate() {
        let base = idx * 8 + 4;
        i8_buf[base] = n[0] as u8;
        i8_buf[base + 1] = n[1] as u8;
        i8_buf[base + 2] = n[2] as u8;
    }
    let mut b = GlbBuilder::new();
    let pos_acc = b.push_vec3_f32(&positions);
    let i8_view = b.push_bytes(&i8_buf);
    b.views[i8_view]["byteStride"] = 8.into();
    let i8_acc = b.accessors.len();
    b.accessors.push(json!({
        "bufferView": i8_view,
        "byteOffset": 4,
        "componentType": 5120,
        "normalized": true,
        "type": "VEC3",
        "count": 3,
    }));
    let j8 = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b.bin.len()}],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos_acc, "NORMAL": i8_acc}}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let m8 = mesh(&support::pack(&j8, &b.bin)).expect("normalized i8 normals decode");
    assert_eq!(m8.lod_method, MeshLodMethod::Exact);
    let v8: Vec<&[f32]> = m8
        .vertices
        .as_chunks::<10>()
        .0
        .iter()
        .map(|v| &v[..])
        .collect();
    assert!((v8[0][3] + 1.0).abs() < 1e-5 && v8[0][4].abs() < 1e-5);
    assert!((v8[1][3] - 0.6).abs() < 0.01 && (v8[1][4] - 0.8).abs() < 0.01);
    assert!(v8[2][3].abs() < 1e-5 && (v8[2][4] - 1.0).abs() < 1e-5);

    // Signed normalized SHORT (5122) with byteStride = 8 and byteOffset = 2.
    let mut i16_buf = vec![0u8; 3 * 8];
    let i16_normals: [[i16; 3]; 3] = [
        [0, 26214, 19660], // (~0, 0.8, 0.6)
        [-32768, 0, 0],    // clamped to (-1, 0, 0)
        [19660, 26214, 0], // (~0.6, 0.8, 0)
    ];
    for (idx, n) in i16_normals.iter().enumerate() {
        let base = idx * 8 + 2;
        for (c, &val) in n.iter().enumerate() {
            i16_buf[base + c * 2..base + c * 2 + 2].copy_from_slice(&val.to_le_bytes());
        }
    }
    let mut b16 = GlbBuilder::new();
    let pos_acc16 = b16.push_vec3_f32(&positions);
    let i16_view = b16.push_bytes(&i16_buf);
    b16.views[i16_view]["byteStride"] = 8.into();
    let i16_acc = b16.accessors.len();
    b16.accessors.push(json!({
        "bufferView": i16_view,
        "byteOffset": 2,
        "componentType": 5122,
        "normalized": true,
        "type": "VEC3",
        "count": 3,
    }));
    let j16 = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": b16.bin.len()}],
        "bufferViews": b16.views,
        "accessors": b16.accessors,
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos_acc16, "NORMAL": i16_acc}}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let m16 = mesh(&support::pack(&j16, &b16.bin)).expect("normalized i16 normals decode");
    assert_eq!(m16.lod_method, MeshLodMethod::Exact);
    let v16: Vec<&[f32]> = m16
        .vertices
        .as_chunks::<10>()
        .0
        .iter()
        .map(|v| &v[..])
        .collect();
    assert!((v16[0][4] - 0.8).abs() < 1e-3 && (v16[0][5] - 0.6).abs() < 1e-3);
    assert!((v16[1][3] + 1.0).abs() < 1e-5 && v16[1][4].abs() < 1e-5);
    assert!((v16[2][3] - 0.6).abs() < 1e-3 && (v16[2][4] - 0.8).abs() < 1e-3);

    // Small valid unnormalized source normal (1e-10) under strong anisotropic
    // node scale (1000, 1, 1) must normalize cleanly rather than underflow.
    let small_normals = [[1e-10f32, 0.0, 0.0]; 3];
    let mut bs = GlbBuilder::new();
    let spos = bs.push_vec3_f32(&positions);
    let snrm = bs.push_vec3_f32(&small_normals);
    let js = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bs.bin.len()}],
        "bufferViews": bs.views,
        "accessors": bs.accessors,
        "meshes": [{"primitives": [{"attributes": {"POSITION": spos, "NORMAL": snrm}}]}],
        "nodes": [{"mesh": 0, "scale": [1000.0, 1.0, 1.0]}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    let ms = mesh(&support::pack(&js, &bs.bin)).expect("small normal under anisotropic scale");
    assert_eq!(ms.lod_method, MeshLodMethod::Exact);
    for v in ms.vertices.as_chunks::<10>().0 {
        // Transformed world normal is (+1, 0, 0), NOT face normal (0, 1, 0).
        assert!((v[3] - 1.0).abs() < 1e-5 && v[4].abs() < 1e-5 && v[5].abs() < 1e-5);
    }
}
