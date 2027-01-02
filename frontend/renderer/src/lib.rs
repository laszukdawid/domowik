//! Shared GPU renderer for the editor's 3D view (issue 0101).
//!
//! One `wgpu` renderer and one WGSL shader serve every platform presenter:
//! Metal through an IOSurface-backed texture on macOS, WebGPU through a page
//! canvas in the browser (issue 0088, `frontend/web-renderer`). The presenter
//! owns the colour target; this crate owns the device, pipelines, depth
//! target, meshes and instances.
//!
//! # Conventions
//!
//! - World space is `domowik-scene`'s: metres, +Y up, origin-rebased.
//! - Vertices are [`VERTEX_FLOATS`] `f32`s: position xyz, normal xyz, rgba.
//!   Optional parallel UV/layer/wrap attributes and sRGB pixels arrive as
//!   [`TextureData`]; untextured geometry retains its colour-only layout.
//! - The camera is a column-major clip-from-world matrix with WebGPU depth in
//!   `[0, 1]`. A GL-convention matrix (depth `[-1, 1]`) goes through
//!   [`gl_to_webgpu_depth`] first.
//! - Colour targets are [`COLOR_FORMAT`] natively, or the format a browser
//!   canvas prefers ([`Renderer::with_device`]); always non-sRGB, written
//!   with the same values the legacy GL renderer writes; row 0 is the top row.
//!
//! # Threading and errors
//!
//! A [`Renderer`] is `Send` but not shared: callers serialize access (the
//! macOS presenter holds it behind one mutex). No method blocks on the GPU
//! except [`Renderer::wait`] and the explicit diagnostic readback, and neither
//! is meant for a UI or raster thread. Invalid input is refused with an error
//! string before any GPU work; GPU validation errors surface through `wgpu`'s
//! device error callback, which this crate records in [`Stats::error`].

use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::Hasher;
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

#[cfg(target_vendor = "apple")]
pub mod metal;

/// Floats per vertex: position (3), normal (3), colour (4).
pub const VERTEX_FLOATS: usize = 10;
/// Floats per instance: model matrix (16), normal matrix (9), tint (4).
pub const INSTANCE_FLOATS: usize = 29;
/// Packed PBR material bytes per vertex (`2 × Unorm8x4`).
pub const MATERIAL_BYTES_PER_VERTEX: usize = 8;
/// Stride in bytes of the auxiliary per-vertex GPU buffer:
/// `uv_layer` (12 B) + `wrap` (8 B) + `mat_pbr` (4 B) + `mat_emissive` (4 B).
pub const AUX_VERTEX_BYTES: usize = 28;
/// Legacy/architectural matte dielectric default bytes (`metallic=0`,
/// `roughness=217 (~0.85)`, `reserved=0`, `flags=0`, `emissive=(0,0,0,0)`).
pub const DEFAULT_MATERIAL_BYTES: [u8; MATERIAL_BYTES_PER_VERTEX] = [0, 217, 0, 0, 0, 0, 0, 0];
/// The colour target format every presenter must supply.
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Warm architectural studio backdrop (`#EAE5DC`), matching the Linux GL
/// presenter and `PlannerColors.stage3d`.
pub const CLEAR_SRGB_U8: [u8; 3] = [234, 229, 220];
const CLEAR: wgpu::Color = wgpu::Color {
    r: CLEAR_SRGB_U8[0] as f64 / 255.0,
    g: CLEAR_SRGB_U8[1] as f64 / 255.0,
    b: CLEAR_SRGB_U8[2] as f64 / 255.0,
    a: 1.0,
};
/// Largest accepted target edge, matching the Dart camera clamp.
pub const MAX_EDGE: u32 = 4096;
/// Largest accepted instance count per scene, matching the Linux channel.
pub const MAX_INSTANCES: usize = 20_000;

/// One placed mesh instance, as `domowik-scene` derives it.
#[derive(Clone, Debug)]
pub struct Instance {
    pub mesh: String,
    pub matrix: [f32; 16],
    pub normal_matrix: [f32; 9],
    pub color: [f32; 4],
    pub transparent: bool,
}

/// Counters for probes and benchmarks. Upload counters only move when scene
/// data changes, so navigation can be checked to perform no uploads.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub frames: u64,
    pub mesh_uploads: u64,
    pub instance_uploads: u64,
    pub scene_updates: u64,
    pub triangles: u64,
    pub draw_calls: u64,
    /// CPU time to encode and submit the last frame; not GPU time. Zero in
    /// the browser, whose presenter times frames itself.
    pub submit_us: f64,
    pub adapter: String,
    pub error: String,
}

struct Mesh {
    buffer: wgpu::Buffer,
    coordinates: wgpu::Buffer,
    texture: wgpu::BindGroup,
    texture_bytes: usize,
    material_bytes: usize,
    #[cfg(test)]
    texture_plan: TextureArrayPlan,
    vertices: u32,
    hash: u64,
}

struct Group {
    mesh: String,
    transparent: bool,
    buffer: wgpu::Buffer,
    count: u32,
    data: Vec<f32>,
}

/// The GPU renderer. See the crate documentation for its contract.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    opaque: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
    camera: wgpu::Buffer,
    bind: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    meshes: HashMap<String, Mesh>,
    groups: Vec<Group>,
    depth: Option<(u32, u32, wgpu::TextureView)>,
    stats: Stats,
    errors: Arc<Mutex<DeviceErrors>>,
}

/// Borrowed model texture array. RGBA8 is sRGB, rows top-first; five floats per
/// vertex: UV, layer (-1 untextured), wrap S/T (0 repeat, 1 clamp, 2 mirror).
/// Borrowed only for scene upload, copied into renderer-owned GPU resources.
pub struct TextureData<'a> {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub rgba: &'a [u8],
    pub coordinates: &'a [f32],
}

const MAX_SCENE_TEXTURE_BYTES: usize = 128 * 1024 * 1024;
const MAX_SCENE_MATERIAL_BYTES: usize = 64 * 1024 * 1024;
const WHITE_FALLBACK_RGBA: [u8; 4] = [255, 255, 255, 255];

/// Returns the physical `depth_or_array_layers` required so `wgpu`'s
/// WebGL2/GLES backend always allocates `GL_TEXTURE_2D_ARRAY`.
///
/// `wgpu-hal`'s GLES backend selects the GL texture target at creation time
/// from `(width, height, depth_or_array_layers)` alone: `1` layer becomes
/// `GL_TEXTURE_2D`, and square multiples of `6` (`6`, `12`, ...) become
/// `GL_TEXTURE_CUBE_MAP` / `GL_TEXTURE_CUBE_MAP_ARRAY`. Neither binds to the
/// `GL_TEXTURE_2D_ARRAY` target that `scene.wgsl`'s `texture_2d_array<f32>`
/// samples, which otherwise leaves a previous mesh's array texture bound.
fn allocated_array_layers(width: u32, height: u32, logical_layers: u32) -> u32 {
    let layers = logical_layers.max(2);
    if width == height && layers.is_multiple_of(6) {
        layers + 1
    } else {
        layers
    }
}

/// Physical GPU allocation and upload plan for a base-colour `D2Array` texture.
///
/// Keeps `logical_layers` (validated against vertex layer indices and matching
/// the caller's tightly packed RGBA payload) distinct from `allocated_layers`
/// (the physical GPU array depth required for WebGL2/GLES target parity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TextureArrayPlan {
    width: u32,
    height: u32,
    logical_layers: u32,
    allocated_layers: u32,
    /// Resident logical texture budget contribution (`0` for the synthetic
    /// white fallback used by untextured meshes).
    resident_bytes: usize,
}

impl TextureArrayPlan {
    fn for_texture(t: &TextureData<'_>) -> Self {
        Self {
            width: t.width,
            height: t.height,
            logical_layers: t.layers,
            allocated_layers: allocated_array_layers(t.width, t.height, t.layers),
            resident_bytes: t.rgba.len(),
        }
    }

    fn fallback() -> Self {
        Self {
            width: 1,
            height: 1,
            logical_layers: 1,
            allocated_layers: allocated_array_layers(1, 1, 1),
            resident_bytes: 0,
        }
    }

    fn texture_size(self) -> wgpu::Extent3d {
        wgpu::Extent3d {
            width: self.width,
            height: self.height,
            depth_or_array_layers: self.allocated_layers,
        }
    }

    fn upload_extent(self) -> wgpu::Extent3d {
        wgpu::Extent3d {
            width: self.width,
            height: self.height,
            depth_or_array_layers: self.logical_layers,
        }
    }

    fn padding_extent(self) -> wgpu::Extent3d {
        wgpu::Extent3d {
            width: self.width,
            height: self.height,
            depth_or_array_layers: 1,
        }
    }

    fn layer_bytes(self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    fn padding_layers(self) -> std::ops::Range<u32> {
        self.logical_layers..self.allocated_layers
    }

    fn copy_layout(self) -> wgpu::TexelCopyBufferLayout {
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(self.width * 4),
            rows_per_image: Some(self.height),
        }
    }
}

fn mesh_digest(
    vertices: &[f32],
    texture: Option<&TextureData<'_>>,
    materials: Option<&[u8]>,
) -> u64 {
    let mut h = DefaultHasher::new();
    h.write_u64(digest(vertices));
    h.write_u8(u8::from(texture.is_some()));
    if let Some(t) = texture {
        h.write_u32(t.width);
        h.write_u32(t.height);
        h.write_u32(t.layers);
        h.write(t.rgba);
        h.write(bytes(t.coordinates));
    }
    h.write_u8(u8::from(materials.is_some()));
    if let Some(m) = materials {
        h.write(m);
    }
    h.finish()
}

fn validate_materials(materials: &[u8], vertex_floats: usize) -> Result<(), String> {
    let expected = (vertex_floats / VERTEX_FLOATS)
        .checked_mul(MATERIAL_BYTES_PER_VERTEX)
        .ok_or("Material payload size overflow")?;
    if materials.len() != expected || materials.len() > MAX_SCENE_MATERIAL_BYTES {
        return Err("Invalid per-vertex material payload".into());
    }
    Ok(())
}

fn pack_aux_vertex_buffer(
    vertex_count: usize,
    surface_layer: f32,
    coordinates: Option<&[f32]>,
    materials: Option<&[u8]>,
) -> Vec<u8> {
    let mut aux = Vec::with_capacity(vertex_count * AUX_VERTEX_BYTES);
    let default_coord = [0.0f32, 0.0, surface_layer, 0.0, 0.0];
    for v in 0..vertex_count {
        let coord = match coordinates {
            Some(c) => &c[v * 5..v * 5 + 5],
            None => &default_coord,
        };
        for &f in coord {
            aux.extend_from_slice(&f.to_le_bytes());
        }
        let mat = match materials {
            Some(m) => &m[v * MATERIAL_BYTES_PER_VERTEX..(v + 1) * MATERIAL_BYTES_PER_VERTEX],
            None => &DEFAULT_MATERIAL_BYTES,
        };
        aux.extend_from_slice(mat);
    }
    aux
}

fn compute_resident_texture_bytes<'a>(
    used: &std::collections::HashSet<&'a str>,
    incoming: &HashMap<&'a str, (&'a [f32], u64)>,
    textures: &HashMap<&'a str, TextureData<'a>>,
    resident_bytes_for_mesh: impl Fn(&str) -> usize,
) -> usize {
    used.iter()
        .map(|key| {
            if incoming.contains_key(key) {
                textures
                    .get(key)
                    .map_or(0, |t| TextureArrayPlan::for_texture(t).resident_bytes)
            } else {
                resident_bytes_for_mesh(key)
            }
        })
        .sum()
}

fn validate_texture(t: &TextureData<'_>, vertices: usize) -> Result<(), String> {
    if t.width == 0
        || t.height == 0
        || t.width > 2048
        || t.height > 2048
        || t.layers == 0
        || t.layers > 16
    {
        return Err("Invalid texture array dimensions".into());
    }
    let size = u64::from(t.width) * u64::from(t.height) * u64::from(t.layers) * 4;
    if size > 64 * 1024 * 1024
        || size != t.rgba.len() as u64
        || t.coordinates.len() != vertices / VERTEX_FLOATS * 5
    {
        return Err("Invalid texture array payload".into());
    }
    for c in t.coordinates.as_chunks::<5>().0 {
        if c.iter().any(|v| !v.is_finite())
            || c[0].abs() > 1e6
            || c[1].abs() > 1e6
            || c[2] < -1.
            || c[2] >= t.layers as f32
            || c[2].fract() != 0.
            || c[3..].iter().any(|v| *v < 0. || *v > 2. || v.fract() != 0.)
        {
            return Err("Invalid texture coordinates/layer/wrap".into());
        }
    }
    Ok(())
}

/// Uncaptured device errors: `pending` until a frame reports it, `last` for
/// statistics.
#[derive(Default)]
struct DeviceErrors {
    pending: Option<String>,
    last: String,
}

/// Derives the camera world position (perspective: `w = 1.0`) or unit world
/// view direction toward the viewer (orthographic: `w = 0.0`) from a column-major
/// clip-from-world matrix where smaller clip Z is nearer. Works identically for
/// GL (`[-1, 1]`) and WebGPU (`[0, 1]`) depth conventions without changing ABIs.
pub fn camera_world_pos(camera: &[f32; 16]) -> [f32; 4] {
    let mut a = [[0.0f64; 5]; 4];
    for r in 0..4 {
        for c in 0..4 {
            a[r][c] = f64::from(camera[c * 4 + r]);
        }
        a[r][4] = if r == 2 { 1.0 } else { 0.0 };
    }
    for col in 0..4 {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > best {
                best = v;
                pivot = r;
            }
        }
        if !best.is_finite() || best <= 1e-18 {
            return [0.0, 0.0, 1.0, 0.0];
        }
        if pivot != col {
            a.swap(col, pivot);
        }
        let diag = a[col][col];
        for r in (col + 1)..4 {
            let factor = a[r][col] / diag;
            a[r][col] = 0.0;
            for c in (col + 1)..5 {
                a[r][c] -= factor * a[col][c];
            }
        }
    }
    let mut x = [0.0f64; 4];
    for r in (0..4).rev() {
        let mut sum = a[r][4];
        for c in (r + 1)..4 {
            sum -= a[r][c] * x[c];
        }
        x[r] = sum / a[r][r];
    }
    if !x.iter().all(|v| v.is_finite()) {
        return [0.0, 0.0, 1.0, 0.0];
    }
    let max_xyz = x[0].abs().max(x[1].abs()).max(x[2].abs());
    if x[3].abs() > 1e-6 * max_xyz.max(1.0) {
        let pos = [x[0] / x[3], x[1] / x[3], x[2] / x[3]];
        if pos.iter().all(|v| v.is_finite() && (*v as f32).is_finite()) {
            return [pos[0] as f32, pos[1] as f32, pos[2] as f32, 1.0];
        }
    } else {
        let dir = [-x[0], -x[1], -x[2]];
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if len.is_finite() && len > 1e-12 {
            return [
                (dir[0] / len) as f32,
                (dir[1] / len) as f32,
                (dir[2] / len) as f32,
                0.0,
            ];
        }
    }
    [0.0, 0.0, 1.0, 0.0]
}

/// Converts a GL clip matrix (depth `[-1, 1]`) to WebGPU's `[0, 1]`:
/// `z' = (z + w) / 2`, applied to the matrix's third row.
pub fn gl_to_webgpu_depth(mut m: [f32; 16]) -> [f32; 16] {
    for c in 0..4 {
        m[c * 4 + 2] = 0.5 * m[c * 4 + 2] + 0.5 * m[c * 4 + 3];
    }
    m
}

#[cfg(not(target_arch = "wasm32"))]
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct Thread(std::thread::Thread);
    impl Wake for Thread {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Thread(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::park(),
        }
    }
}

fn bytes(values: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding or invalid bit patterns, u8 has alignment 1,
    // and the byte length is exactly the float slice's.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
}

fn digest(values: &[f32]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(bytes(values));
    h.finish()
}

/// Negative texture-layer sentinel assigned to untextured scene meshes so the
/// fragment shader can apply procedural floor finish patterns (`-2`) and crisp
/// wall cut-top caps (`-3`) without altering vertex/instance wire formats or
/// touching furniture tops, area rugs, or contact shadows (`-1`).
fn untextured_surface_layer(key: &str) -> f32 {
    if key.starts_with("geometry:floor:") {
        -2.0
    } else if key == "builtin:wall" || key.starts_with("geometry:join:") {
        -3.0
    } else {
        -1.0
    }
}

impl Renderer {
    /// Creates a renderer on the platform's primary backend (Metal on Apple).
    /// Fails, rather than panicking, when no backend is compiled in or no
    /// adapter exists, so headless hosts can report "no GPU". Native only: a
    /// browser cannot block on the adapter, so its presenter creates the
    /// device asynchronously and calls [`Renderer::with_device`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new() -> Result<Self, String> {
        if wgpu::Instance::enabled_backend_features().is_empty() {
            return Err("no GPU backend is enabled for this platform".into());
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("domowik-3d"),
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| format!("GPU device: {e}"))?;
        Ok(Self::with_device(
            device,
            queue,
            format!("{} ({:?})", info.name, info.backend),
            COLOR_FORMAT,
        ))
    }

    /// A renderer on a device the caller created, drawing into `color` targets.
    ///
    /// `color` must be a non-sRGB 8-bit RGBA or BGRA format; the browser
    /// presenter passes the canvas's preferred one. `adapter` names the
    /// adapter in [`Stats`].
    pub fn with_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter: String,
        color: wgpu::TextureFormat,
    ) -> Self {
        let errors = Arc::new(Mutex::new(DeviceErrors::default()));
        let sink = errors.clone();
        device.on_uncaptured_error(Arc::new(move |e| {
            let mut errors = sink.lock().unwrap_or_else(|p| p.into_inner());
            errors.last = e.to_string();
            errors.pending = Some(errors.last.clone());
        }));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("camera"),
            size: 80,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("base-colour texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let vertex_attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Float32x4
        ];
        let instance_attributes = wgpu::vertex_attr_array![
            3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
            7 => Float32x3, 8 => Float32x3, 9 => Float32x3, 10 => Float32x4
        ];
        let texture_attributes = wgpu::vertex_attr_array![
            11 => Float32x3,
            12 => Float32x2,
            13 => Unorm8x4,
            14 => Unorm8x4
        ];
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: (VERTEX_FLOATS * 4) as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attributes,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: (INSTANCE_FLOATS * 4) as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &instance_attributes,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: AUX_VERTEX_BYTES as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &texture_attributes,
            }),
        ];
        let pipeline = |transparent: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if transparent { "blended" } else { "opaque" }),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                // Two-sided lighting: nothing is culled and the fragment
                // stage flips back-face normals, as the GL renderer does.
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(!transparent),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color,
                        blend: transparent.then_some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::SrcAlpha,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let opaque = pipeline(false);
        let blended = pipeline(true);
        Self {
            opaque,
            blended,
            camera,
            bind,
            texture_layout,
            meshes: HashMap::new(),
            groups: Vec::new(),
            depth: None,
            stats: Stats {
                adapter,
                ..Default::default()
            },
            errors,
            device,
            queue,
        }
    }

    /// The device; presenters import their colour targets through it.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The queue; the browser presenter presents canvas frames through it.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Counters, with the latest recorded device error.
    pub fn stats(&self) -> Stats {
        let mut stats = self.stats.clone();
        stats.error = self
            .errors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .last
            .clone();
        stats
    }

    /// Releases all resident scene meshes, instance buffers and depth targets
    /// so switching plans or hiding 3D does not retain stale GPU allocations.
    pub fn reset(&mut self) {
        self.meshes.clear();
        self.groups.clear();
        self.depth = None;
        self.stats.triangles = 0;
        self.stats.draw_calls = 0;
    }

    /// Replaces the scene. Meshes whose bytes are unchanged are not
    /// re-uploaded; meshes no instance references are released. Every
    /// instance's mesh must be in `meshes` or already resident.
    ///
    /// Refuses, changing nothing, on a vertex buffer that is not whole
    /// triangles, a non-finite value, a missing mesh or too many instances.
    pub fn set_scene<'a>(
        &mut self,
        meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
        instances: &[Instance],
    ) -> Result<(), String> {
        self.set_scene_with_materials(meshes, instances, [], [])
    }

    /// Like [`Self::set_scene`], including embedded texture arrays. A complete
    /// replacement of a mesh without a texture removes its old texture. Warm
    /// pose updates omit both, retaining resident resources. Validation is
    /// atomic; no image decoding or texture upload occurs on camera updates.
    pub fn set_scene_textured<'a>(
        &mut self,
        meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
        instances: &[Instance],
        textures: impl IntoIterator<Item = (&'a str, TextureData<'a>)>,
    ) -> Result<(), String> {
        self.set_scene_with_materials(meshes, instances, textures, [])
    }

    /// Like [`Self::set_scene_textured`], including optional per-vertex packed
    /// scalar PBR material bytes (`8 * vertex_count` per mesh). Material bytes
    /// are interleaved into the existing auxiliary per-vertex GPU buffer
    /// (`28 B/vert`, attributes `13..14`), adding zero extra draw calls or bind
    /// groups. Meshes without material bytes receive legacy matte defaults.
    pub fn set_scene_with_materials<'a>(
        &mut self,
        meshes: impl IntoIterator<Item = (&'a str, &'a [f32])>,
        instances: &[Instance],
        textures: impl IntoIterator<Item = (&'a str, TextureData<'a>)>,
        materials: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Result<(), String> {
        let textures: HashMap<_, _> = textures.into_iter().collect();
        let materials: HashMap<_, _> = materials.into_iter().collect();
        if instances.len() > MAX_INSTANCES {
            return Err(format!(
                "{} instances exceed {MAX_INSTANCES}",
                instances.len()
            ));
        }
        let mut incoming: HashMap<&str, (&[f32], u64)> = HashMap::new();
        for (key, vertices) in meshes {
            if vertices.len() % (VERTEX_FLOATS * 3) != 0 {
                return Err(format!("mesh {key}: vertex buffer is not whole triangles"));
            }
            if !vertices.iter().all(|v| v.is_finite()) {
                return Err(format!("mesh {key}: non-finite vertex value"));
            }
            let texture = textures.get(key);
            if let Some(t) = texture {
                validate_texture(t, vertices.len())?;
            }
            let mat_bytes = materials.get(key).copied();
            if let Some(m) = mat_bytes {
                validate_materials(m, vertices.len())?;
            }
            incoming.insert(key, (vertices, mesh_digest(vertices, texture, mat_bytes)));
        }
        if textures.keys().any(|k| !incoming.contains_key(k)) {
            return Err("Texture references missing incoming mesh".into());
        }
        if materials.keys().any(|k| !incoming.contains_key(k)) {
            return Err("Material references missing incoming mesh".into());
        }
        if textures.values().map(|t| t.rgba.len()).sum::<usize>() > MAX_SCENE_TEXTURE_BYTES {
            return Err("Scene textures exceed 128 MiB".into());
        }
        if materials
            .values()
            .map(|m| m.len())
            .fold(0usize, usize::saturating_add)
            > MAX_SCENE_MATERIAL_BYTES
        {
            return Err("Scene materials exceed 64 MiB".into());
        }
        for i in instances {
            if !incoming.contains_key(i.mesh.as_str()) && !self.meshes.contains_key(&i.mesh) {
                return Err(format!("instance references unknown mesh {}", i.mesh));
            }
            if !i
                .matrix
                .iter()
                .chain(&i.normal_matrix)
                .chain(&i.color)
                .all(|v| v.is_finite())
            {
                return Err(format!("instance of {}: non-finite transform", i.mesh));
            }
        }
        let used: std::collections::HashSet<_> =
            instances.iter().map(|i| i.mesh.as_str()).collect();
        let resident_bytes = compute_resident_texture_bytes(&used, &incoming, &textures, |key| {
            self.meshes.get(key).map_or(0, |m| m.texture_bytes)
        });
        if resident_bytes > MAX_SCENE_TEXTURE_BYTES {
            return Err("Resident scene textures exceed 128 MiB".into());
        }
        let resident_material_bytes: usize = used
            .iter()
            .map(|key| {
                if incoming.contains_key(key) {
                    materials.get(key).map_or(0, |m| m.len())
                } else {
                    self.meshes.get(*key).map_or(0, |m| m.material_bytes)
                }
            })
            .fold(0usize, usize::saturating_add);
        if resident_material_bytes > MAX_SCENE_MATERIAL_BYTES {
            return Err("Resident scene materials exceed 64 MiB".into());
        }
        for (key, (vertices, hash)) in incoming {
            if self.meshes.get(key).is_some_and(|m| m.hash == hash) {
                continue;
            }
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh"),
                size: (vertices.len() * 4).max(4) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            if !vertices.is_empty() {
                self.queue.write_buffer(&buffer, 0, bytes(vertices));
            }
            let vertex_count = vertices.len() / VERTEX_FLOATS;
            let surface_layer = untextured_surface_layer(key);
            let (plan, rgba, coord_opt) = match textures.get(key) {
                Some(t) => (
                    TextureArrayPlan::for_texture(t),
                    t.rgba,
                    Some(t.coordinates),
                ),
                None => (
                    TextureArrayPlan::fallback(),
                    WHITE_FALLBACK_RGBA.as_slice(),
                    None,
                ),
            };
            let mat_opt = materials.get(key).copied();
            let aux = pack_aux_vertex_buffer(vertex_count, surface_layer, coord_opt, mat_opt);
            let coordinates = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vertex aux (uv + material)"),
                size: aux.len().max(4) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            if !aux.is_empty() {
                self.queue.write_buffer(&coordinates, 0, &aux);
            }
            let image = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("base-colour array"),
                size: plan.texture_size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let copy_layout = plan.copy_layout();
            self.queue.write_texture(
                image.as_image_copy(),
                rgba,
                copy_layout,
                plan.upload_extent(),
            );
            // Initialize any physical padding layers (layer 1 for 1-layer
            // textures and the white fallback, or the extra layer avoiding
            // square cube-map multiples of 6) by duplicating layer 0 so no
            // uninitialized GPU memory exists without extra CPU allocations.
            let layer0 = &rgba[..plan.layer_bytes()];
            for pad_layer in plan.padding_layers() {
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &image,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: pad_layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    layer0,
                    copy_layout,
                    plan.padding_extent(),
                );
            }
            let view = image.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            let texture = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("base-colour"),
                layout: &self.texture_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            self.meshes.insert(
                key.to_owned(),
                Mesh {
                    buffer,
                    coordinates,
                    texture,
                    texture_bytes: plan.resident_bytes,
                    material_bytes: mat_opt.map_or(0, <[u8]>::len),
                    #[cfg(test)]
                    texture_plan: plan,
                    vertices: vertex_count as u32,
                    hash,
                },
            );
            self.stats.mesh_uploads += 1;
        }
        // Transparent groups are ordered deterministically by semantic pass:
        // ghosted floors first, then contact shadows, then other translucent
        // geometry (preserving first-appearance order within each pass).
        // The Linux OpenGL presenter uses the exact same pass ordering.
        let mut order: Vec<(String, bool)> = Vec::new();
        let mut grouped: HashMap<(String, bool), Vec<f32>> = HashMap::new();
        for i in instances {
            let key = (i.mesh.clone(), i.transparent);
            let data = grouped.entry(key.clone()).or_insert_with(|| {
                order.push(key);
                Vec::new()
            });
            data.extend_from_slice(&i.matrix);
            data.extend_from_slice(&i.normal_matrix);
            data.extend_from_slice(&i.color);
        }
        sort_group_draw_order(&mut order);
        let mut previous = std::mem::take(&mut self.groups).into_iter();
        for key in order {
            let data = grouped.remove(&key).expect("grouped above");
            let old = previous.next().filter(|g| {
                g.mesh == key.0 && g.transparent == key.1 && g.data.len() == data.len()
            });
            if let Some(mut group) = old {
                if group.data != data {
                    self.queue.write_buffer(&group.buffer, 0, bytes(&data));
                    self.stats.instance_uploads += 1;
                    group.data = data;
                }
                self.groups.push(group);
            } else {
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instances"),
                    size: (data.len() * 4) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.queue.write_buffer(&buffer, 0, bytes(&data));
                self.stats.instance_uploads += 1;
                self.groups.push(Group {
                    count: (data.len() / INSTANCE_FLOATS) as u32,
                    mesh: key.0,
                    transparent: key.1,
                    buffer,
                    data,
                });
            }
        }
        let referenced: std::collections::HashSet<&str> =
            self.groups.iter().map(|g| g.mesh.as_str()).collect();
        self.meshes.retain(|k, _| referenced.contains(k.as_str()));
        self.stats.scene_updates += 1;
        Ok(())
    }

    /// Encodes and submits one frame into `target` (a view of `width` ×
    /// `height` in the renderer's colour format). Returns without waiting for the GPU; pass the
    /// result to [`Renderer::wait`] before handing `target` to a consumer.
    pub fn render(
        &mut self,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        camera: &[f32; 16],
    ) -> Result<wgpu::SubmissionIndex, String> {
        if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
            return Err(format!("target {width}x{height} is outside 1..={MAX_EDGE}"));
        }
        if !camera.iter().all(|v| v.is_finite()) {
            return Err("non-finite camera matrix".into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let start = Instant::now();
        if !matches!(&self.depth, Some((w, h, _)) if *w == width && *h == height) {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some((width, height, texture.create_view(&Default::default())));
        }
        let depth = &self.depth.as_ref().expect("depth target allocated above").2;
        let mut camera_uniform = [0.0f32; 20];
        camera_uniform[..16].copy_from_slice(camera);
        camera_uniform[16..20].copy_from_slice(&camera_world_pos(camera));
        self.queue
            .write_buffer(&self.camera, 0, bytes(&camera_uniform));
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        let (mut draws, mut triangles) = (0u64, 0u64);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(CLEAR),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind, &[]);
            for transparent in [false, true] {
                pass.set_pipeline(if transparent {
                    &self.blended
                } else {
                    &self.opaque
                });
                for g in self.groups.iter().filter(|g| g.transparent == transparent) {
                    let Some(mesh) = self.meshes.get(&g.mesh) else {
                        continue;
                    };
                    if mesh.vertices == 0 || g.count == 0 {
                        continue;
                    }
                    pass.set_vertex_buffer(0, mesh.buffer.slice(..));
                    pass.set_vertex_buffer(1, g.buffer.slice(..));
                    pass.set_vertex_buffer(2, mesh.coordinates.slice(..));
                    pass.set_bind_group(1, &mesh.texture, &[]);
                    pass.draw(0..mesh.vertices, 0..g.count);
                    draws += 1;
                    triangles += u64::from(mesh.vertices / 3) * u64::from(g.count);
                }
            }
        }
        let index = self.queue.submit([encoder.finish()]);
        self.stats.frames += 1;
        self.stats.draw_calls = draws;
        self.stats.triangles = triangles;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.stats.submit_us = start.elapsed().as_secs_f64() * 1e6;
        }
        Ok(index)
    }

    /// Blocks until `index` has executed. For render threads and tests only.
    ///
    /// Fails if the GPU did not finish within five seconds, or if `wgpu`
    /// reported a validation or device error since the last call: a frame
    /// that may be wrong is never reported as complete.
    pub fn wait(&self, index: wgpu::SubmissionIndex) -> Result<(), String> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(index),
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .map_err(|e| format!("GPU wait: {e}"))?;
        match self
            .errors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .take()
        {
            Some(e) => Err(format!("GPU error: {e}")),
            None => Ok(()),
        }
    }

    /// Diagnostic readback of a [`COLOR_FORMAT`] texture created with
    /// `COPY_SRC`, as tightly packed BGRA rows. Blocks; never on normal frames.
    pub fn read_pixels(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, String> {
        let (width, height) = (texture.width(), texture.height());
        let row = (width * 4).div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        let index = self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        self.wait(index)?;
        let mapped = buffer.get_mapped_range(..).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height as usize {
            let start = y * row as usize;
            out.extend_from_slice(&mapped[start..start + (width * 4) as usize]);
        }
        Ok(out)
    }

    /// An offscreen colour target for tests, benchmarks and headless probes.
    pub fn offscreen(&self, width: u32, height: u32) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }
}

/// The asymmetric orientation fixture the Linux probe also draws: a red quad
/// at world +Y and a blue quad at world -Y under an identity camera.
pub fn orientation_fixture() -> (Vec<f32>, Vec<Instance>) {
    let mut vertices = Vec::new();
    for p in [
        [-0.3, -0.15, 0.],
        [0.3, -0.15, 0.],
        [0.3, 0.15, 0.],
        [-0.3, -0.15, 0.],
        [0.3, 0.15, 0.],
        [-0.3, 0.15, 0.],
    ] {
        vertices.extend_from_slice(&p);
        vertices.extend_from_slice(&[0., 0., 1., 1., 1., 1., 1.]);
    }
    let instances = [true, false]
        .map(|top| Instance {
            mesh: "diagnostic:orientation".into(),
            matrix: [
                1.,
                0.,
                0.,
                0.,
                0.,
                1.,
                0.,
                0.,
                0.,
                0.,
                1.,
                0.,
                0.,
                if top { 0.5 } else { -0.5 },
                0.5,
                1.,
            ],
            normal_matrix: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
            color: if top {
                [1., 0., 0., 1.]
            } else {
                [0., 0., 1., 1.]
            },
            transparent: false,
        })
        .to_vec();
    (vertices, instances)
}

/// Counts red pixels in the top half and blue pixels in the bottom half of a
/// BGRA image, the same classification the Linux probe applies.
pub fn orientation_counts(bgra: &[u8], width: u32) -> (u64, u64) {
    let (mut top_red, mut bottom_blue) = (0, 0);
    let height = bgra.len() / 4 / width as usize;
    for (i, px) in bgra.as_chunks::<4>().0.iter().enumerate() {
        let (b, g, r) = (u32::from(px[0]), u32::from(px[1]), u32::from(px[2]));
        let row = i / width as usize;
        if row < height / 2 && r > 80 && r > 2 * b && r > 2 * g {
            top_red += 1;
        }
        if row >= height / 2 && b > 80 && b > 2 * r && b > 2 * g {
            bottom_blue += 1;
        }
    }
    (top_red, bottom_blue)
}

/// Reference CPU evaluation of the architectural miniature linear-RGB
/// irradiance shared by `scene.wgsl` and the Linux GL presenter (`+Y` up).
pub fn architectural_irradiance(normal: [f32; 3], world_y: f32) -> [f32; 3] {
    let norm = |v: [f32; 3]| -> [f32; 3] {
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if len > 0.0 {
            [v[0] / len, v[1] / len, v[2] / len]
        } else {
            [0.0, 1.0, 0.0]
        }
    };
    let n = norm(normal);
    let key_dir = norm([0.58, 0.72, 0.38]);
    let fill_dir = norm([-0.32, 0.34, -0.88]);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let hemi_t = n[1] * 0.5 + 0.5;
    let ground = [0.24_f32, 0.21, 0.18];
    let sky = [0.37_f32, 0.41, 0.47];
    let key_ndotl = dot(n, key_dir).max(0.0);
    let fill_ndotl = dot(n, fill_dir).max(0.0);
    let key_color = [1.0_f32, 0.95, 0.86];
    let fill_color = [0.84_f32, 0.91, 1.0];
    let t = (world_y.abs() / 0.55).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    let ground_prox = 1.0 - smooth;
    let ground_ao = 1.0 - 0.14 * ground_prox * (1.0 - n[1].max(0.0));
    std::array::from_fn(|i| {
        let hemi = ground[i] + (sky[i] - ground[i]) * hemi_t;
        let key = key_color[i] * (0.68 * key_ndotl);
        let fill = fill_color[i] * (0.18 * fill_ndotl);
        (hemi + key + fill) * ground_ao
    })
}

/// Reference CPU evaluation of the clean-room GGX metallic-roughness PBR path
/// shared by `scene.wgsl` and Linux GLSL (`scene_texture.cc`), in linear RGB.
#[allow(clippy::too_many_arguments)]
pub fn pbr_shaded_linear(
    base_linear: [f32; 3],
    normal: [f32; 3],
    view: [f32; 3],
    world_y: f32,
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
) -> [f32; 3] {
    use std::f32::consts::PI;
    let norm = |v: [f32; 3], fallback: [f32; 3]| -> [f32; 3] {
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if len > 1e-6 {
            [v[0] / len, v[1] / len, v[2] / len]
        } else {
            fallback
        }
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let mix3 = |a: [f32; 3], b: [f32; 3], t: f32| std::array::from_fn(|i| mix(a[i], b[i], t));
    let smoothstep = |e0: f32, e1: f32, x: f32| {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let fresnel_schlick = |cos_theta: f32, f0: [f32; 3]| -> [f32; 3] {
        let om = (1.0 - cos_theta).clamp(0.0, 1.0);
        let m5 = om * om * om * om * om;
        std::array::from_fn(|i| f0[i] + (1.0 - f0[i]) * m5)
    };
    let fresnel_roughness = |cos_theta: f32, f0: [f32; 3], r: f32| -> [f32; 3] {
        let om = (1.0 - cos_theta).clamp(0.0, 1.0);
        let m5 = om * om * om * om * om;
        std::array::from_fn(|i| {
            let f_max = (1.0 - r).max(f0[i]);
            f0[i] + (f_max - f0[i]) * m5
        })
    };

    let n = norm(normal, [0.0, 1.0, 0.0]);
    let v = norm(view, [0.0, 0.0, 1.0]);
    let key_dir = norm([0.58, 0.72, 0.38], [0.0, 1.0, 0.0]);
    let fill_dir = norm([-0.32, 0.34, -0.88], [0.0, 1.0, 0.0]);
    let hemi_t = n[1] * 0.5 + 0.5;
    let hemi = mix3([0.24, 0.21, 0.18], [0.37, 0.41, 0.47], hemi_t);
    let ground_prox = 1.0 - smoothstep(0.0, 0.55, world_y.abs());
    let ground_ao = 1.0 - 0.14 * ground_prox * (1.0 - n[1].max(0.0));

    let metallic = metallic.clamp(0.0, 1.0);
    let roughness = roughness.clamp(0.04, 1.0);
    let alpha = roughness * roughness;
    let a2 = alpha * alpha;
    let f0 = mix3([0.04, 0.04, 0.04], base_linear, metallic);
    let ndotv = dot(n, v).max(1e-4);

    let eval_direct = |l: [f32; 3], radiance: [f32; 3]| -> [f32; 3] {
        let ndotl = dot(n, l).max(0.0);
        let h_raw = [v[0] + l[0], v[1] + l[1], v[2] + l[2]];
        let h_len = (h_raw[0] * h_raw[0] + h_raw[1] * h_raw[1] + h_raw[2] * h_raw[2]).sqrt();
        if ndotl <= 0.0 || h_len <= 1e-6 {
            return [0.0; 3];
        }
        let h = [h_raw[0] / h_len, h_raw[1] / h_len, h_raw[2] / h_len];
        let ndoth = dot(n, h).max(0.0);
        let vdoth = dot(v, h).max(0.0);
        let denom_d = ndoth * ndoth * (a2 - 1.0) + 1.0;
        let ndf = a2 / (PI * denom_d * denom_d);
        let vis_v = ndotl * (ndotv * ndotv * (1.0 - a2) + a2).sqrt();
        let vis_l = ndotv * (ndotl * ndotl * (1.0 - a2) + a2).sqrt();
        let vis = 0.5 / (vis_v + vis_l).max(1e-6);
        let f = fresnel_schlick(vdoth, f0);
        std::array::from_fn(|i| {
            let kd = (1.0 - f[i]) * (1.0 - metallic);
            let diffuse = kd * base_linear[i] / PI;
            let specular = f[i] * (ndf * vis);
            (diffuse + specular) * radiance[i] * ndotl
        })
    };

    let key_radiance = [1.0 * 0.68 * PI, 0.95 * 0.68 * PI, 0.86 * 0.68 * PI];
    let fill_radiance = [0.84 * 0.18 * PI, 0.91 * 0.18 * PI, 1.0 * 0.18 * PI];
    let direct_key = eval_direct(key_dir, key_radiance);
    let direct_fill = eval_direct(fill_dir, fill_radiance);

    let f_env = fresnel_roughness(ndotv, f0, roughness);
    let ambient_diff: [f32; 3] =
        std::array::from_fn(|i| (1.0 - f_env[i]) * (1.0 - metallic) * base_linear[i] * hemi[i]);
    let ndotv_raw = dot(n, v);
    let refl = [
        2.0 * ndotv_raw * n[0] - v[0],
        2.0 * ndotv_raw * n[1] - v[1],
        2.0 * ndotv_raw * n[2] - v[2],
    ];
    let mixed = mix3(refl, n, roughness * roughness * 0.65);
    let dir = norm(mixed, n);
    let up = dir[1].clamp(-1.0, 1.0);
    let sharp_t = smoothstep(-0.35 - 0.55 * roughness, 0.45 + 0.45 * roughness, up);
    let mut env = mix3([0.28, 0.25, 0.21], [0.54, 0.60, 0.69], sharp_t);
    let horizon_band = (-up.abs() * mix(5.5, 1.4, roughness)).exp() * (1.0 - 0.55 * roughness);
    for (c, w) in env.iter_mut().zip([0.26, 0.24, 0.21]) {
        *c += w * horizon_band;
    }
    let kd = dot(dir, key_dir);
    if kd > 0.0 {
        let s = kd.powf(mix(18.0, 2.0, roughness)) * (1.0 - 0.65 * roughness);
        for (c, w) in env.iter_mut().zip([0.42, 0.40, 0.36]) {
            *c += w * s;
        }
    }
    let fd = dot(dir, fill_dir);
    if fd > 0.0 {
        let s = fd.powf(mix(10.0, 2.0, roughness)) * (1.0 - 0.65 * roughness);
        for (c, w) in env.iter_mut().zip([0.18, 0.20, 0.24]) {
            *c += w * s;
        }
    }
    let rough_att = mix(1.0, 0.72, roughness * roughness);
    let ambient_spec: [f32; 3] = std::array::from_fn(|i| f_env[i] * env[i] * rough_att);

    std::array::from_fn(|i| {
        (direct_key[i]
            + direct_fill[i]
            + (ambient_diff[i] + ambient_spec[i]) * ground_ao
            + emissive[i])
            .clamp(0.0, 1.0)
    })
}

/// Pixels that differ from the clear colour by more than the Linux probe's
/// threshold: evidence that geometry was rasterised.
pub fn non_background_pixels(bgra: &[u8]) -> u64 {
    bgra.as_chunks::<4>()
        .0
        .iter()
        .filter(|px| {
            (i32::from(px[2]) - i32::from(CLEAR_SRGB_U8[0])).abs()
                + (i32::from(px[1]) - i32::from(CLEAR_SRGB_U8[1])).abs()
                + (i32::from(px[0]) - i32::from(CLEAR_SRGB_U8[2])).abs()
                > 20
        })
        .count() as u64
}

fn transparent_pass_rank(mesh: &str) -> u8 {
    if mesh.starts_with("geometry:floor:") {
        0
    } else if mesh == "builtin:contact_shadow" {
        1
    } else {
        2
    }
}

fn sort_group_draw_order(order: &mut [(String, bool)]) {
    order.sort_by_key(|(mesh, transparent)| {
        (
            *transparent,
            if *transparent {
                transparent_pass_rank(mesh)
            } else {
                0
            },
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beige_in_shadow_is_lit_in_linear_space_for_plain_and_textured_surfaces() {
        let Some(mut r) = renderer() else { return };
        let (mut mesh, mut instances) = orientation_fixture();
        for vertex in mesh.as_chunks_mut::<10>().0 {
            vertex[3..6].copy_from_slice(&[0., 0., -1.]);
        }
        instances.truncate(1);
        instances[0].matrix[13] = 0.;
        instances[0].color = [232. / 255., 220. / 255., 196. / 255., 1.];
        let decode = |v: f64| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let encode = |v: f64| {
            if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            }
        };
        let coords = [0.5, 0.5, 0., 0., 0.].repeat(mesh.len() / 10);
        // Ordinary solid leaves, glass, and glass on a ghosted level all use
        // the same linear-light RGB, then the existing coverage blend pass.
        for alpha in [1., 0.25, 0.075] {
            instances[0].transparent = alpha < 1.;
            instances[0].color[3] = alpha;
            for textured in [false, true] {
                let textures = if textured {
                    vec![(
                        "diagnostic:orientation",
                        TextureData {
                            width: 1,
                            height: 1,
                            layers: 1,
                            rgba: &[128, 128, 128, 255],
                            coordinates: &coords,
                        },
                    )]
                } else {
                    vec![]
                };
                r.set_scene_textured(
                    [("diagnostic:orientation", mesh.as_slice())],
                    &instances,
                    textures,
                )
                .unwrap();
                let target = r.offscreen(32, 32);
                let frame = r
                    .render(&target.create_view(&Default::default()), 32, 32, &IDENTITY)
                    .unwrap();
                r.wait(frame).unwrap();
                let pixels = r.read_pixels(&target).unwrap();
                let pixel = &pixels[(16 * 32 + 16) * 4..][..4];
                let irradiance = architectural_irradiance([0., 0., -1.], 0.);
                let clear_rgb = [CLEAR.r, CLEAR.g, CLEAR.b];
                for ((actual, base), (irr, channel)) in [pixel[2], pixel[1], pixel[0]]
                    .into_iter()
                    .zip([232., 220., 196.])
                    .zip(irradiance.into_iter().zip(clear_rgb))
                {
                    let lit = encode(
                        (decode(base / 255.)
                            * if textured { decode(128. / 255.) } else { 1. }
                            * f64::from(irr))
                        .clamp(0., 1.),
                    );
                    let expected =
                        (lit * f64::from(alpha) + channel * (1. - f64::from(alpha))) * 255.;
                    assert!(
                        (f64::from(actual) - expected).abs() <= 2.,
                        "textured={textured}, actual={pixel:?}, expected channel={expected}"
                    );
                }
                assert_eq!(pixel[3], 255);
            }
        }
    }

    #[test]
    fn architectural_lighting_separates_orthogonal_walls_and_grounds_floor_bases() {
        let luma = |rgb: [f32; 3]| 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        // Upper wall height (y = 1.0 m) isolates directional + hemisphere modeling.
        let pos_x = architectural_irradiance([1., 0., 0.], 1.0);
        let pos_z = architectural_irradiance([0., 0., 1.], 1.0);
        let neg_z = architectural_irradiance([0., 0., -1.], 1.0);
        let neg_x = architectural_irradiance([-1., 0., 0.], 1.0);
        let up = architectural_irradiance([0., 1., 0.], 0.0);
        let down = architectural_irradiance([0., -1., 0.], 2.5);

        // Adjacent sunlit orthogonal walls (+X vs +Z) must separate cleanly.
        assert!(
            luma(pos_x) - luma(pos_z) > 0.10,
            "sunlit orthogonal walls too similar: +X={pos_x:?}, +Z={pos_z:?}"
        );
        // Adjacent shadow-side orthogonal walls (-Z vs -X) must also separate
        // and stay well above pitch black.
        assert!(
            luma(neg_z) - luma(neg_x) > 0.06,
            "shadow orthogonal walls too similar: -Z={neg_z:?}, -X={neg_x:?}"
        );
        assert!(luma(neg_x) > 0.30, "deep shadow too dark: {neg_x:?}");
        // Warm key side tilts warm (R > B); cool opposite fill tilts cool (B > R).
        assert!(pos_x[0] > pos_x[2], "key side should be warm: {pos_x:?}");
        assert!(neg_z[2] > neg_z[0], "fill side should be cool: {neg_z:?}");
        // Upward faces are brightest (without clipping); undersides keep warm bounce.
        assert!(luma(up) > luma(pos_x) && up.iter().all(|&c| c <= 1.0));
        assert!(luma(down) > 0.18 && down[0] > down[2]);

        // Floor-proximity contact grounding gently darkens vertical wall bases
        // near y = 0 without darkening flat floors, upper stories, or ceilings.
        let wall_base = architectural_irradiance([1., 0., 0.], 0.0);
        let wall_mid = architectural_irradiance([1., 0., 0.], 1.0);
        let upper_story_base = architectural_irradiance([1., 0., 0.], 2.6);
        let floor_at_zero = architectural_irradiance([0., 1., 0.], 0.0);
        let floor_elevated = architectural_irradiance([0., 1., 0.], 2.6);
        assert!(
            luma(wall_base) < luma(wall_mid) * 0.90 && luma(wall_base) > luma(wall_mid) * 0.80,
            "expected subtle ~14% base grounding: base={wall_base:?}, mid={wall_mid:?}"
        );
        assert_eq!(wall_mid, upper_story_base);
        assert_eq!(floor_at_zero, floor_elevated);
    }

    #[test]
    fn non_background_pixels_matches_warm_studio_clear_color() {
        let [r, g, b] = CLEAR_SRGB_U8;
        let bg = [b, g, r, 255, b, g, r, 255];
        assert_eq!(non_background_pixels(&bg), 0);
        let fg = [140, 170, 200, 255, b, g, r, 255];
        assert_eq!(non_background_pixels(&fg), 1);
    }

    #[test]
    fn wgsl_shader_includes_architectural_lighting_terms() {
        let wgsl = include_str!("scene.wgsl");
        for token in [
            "world_pos",
            "world_y",
            "key_dir",
            "fill_dir",
            "hemi",
            "ground_ao",
            "in.layer == -2",
            "in.layer == -3",
            "plank_factor",
            "tile_factor",
        ] {
            assert!(wgsl.contains(token), "missing {token} in scene.wgsl");
        }
    }

    #[test]
    fn untextured_surface_layer_tags_floors_and_walls_without_affecting_furniture() {
        assert_eq!(untextured_surface_layer("geometry:floor:lvl:0"), -2.0);
        assert_eq!(untextured_surface_layer("geometry:floor:lvl:0:1"), -2.0);
        assert_eq!(untextured_surface_layer("builtin:wall"), -3.0);
        assert_eq!(untextured_surface_layer("geometry:join:lvl:0"), -3.0);
        assert_eq!(untextured_surface_layer("builtin:cube"), -1.0);
        assert_eq!(untextured_surface_layer("builtin:contact_shadow"), -1.0);
        assert_eq!(untextured_surface_layer("geometry:ceiling:lvl:0"), -1.0);
        assert_eq!(untextured_surface_layer("sha256:abcdef"), -1.0);
    }

    #[test]
    fn texture_validation_is_bounded_without_a_gpu() {
        let coords = [0., 0., 0., 1., 1.].repeat(3);
        let mut t = TextureData {
            width: 1,
            height: 1,
            layers: 1,
            rgba: &[255; 4],
            coordinates: &coords,
        };
        assert!(validate_texture(&t, 30).is_ok());
        t.width = 4096;
        assert!(validate_texture(&t, 30).is_err());
        t.width = 1;
        t.layers = 17;
        assert!(validate_texture(&t, 30).is_err());
        t.layers = 1;
        t.coordinates = &[0.; 2];
        assert!(validate_texture(&t, 30).is_err());
    }

    #[test]
    fn embedded_texture_pixels_are_sampled_and_resources_reused() {
        let Some(mut r) = renderer() else { return };
        let (mut mesh, mut instances) = orientation_fixture();
        // Enlarge and centre one quad. Its left/right halves sample different
        // colours from ONE texture; uniform per-triangle tint cannot pass.
        for v in mesh.as_chunks_mut::<10>().0 {
            v[0] *= 3.;
            v[1] *= 5.;
        }
        instances.truncate(1);
        instances[0].matrix[13] = 0.;
        instances[0].color = [1.; 4];
        let coords: Vec<f32> = mesh
            .as_chunks::<10>()
            .0
            .iter()
            .flat_map(|v| [(v[0] / 1.8 + 0.5), 0.5, 0., 1., 1.])
            .collect();
        let pixels = [255, 0, 0, 255, 0, 0, 255, 255];
        let upload = |r: &mut Renderer, rgba: &[u8]| {
            r.set_scene_textured(
                [("diagnostic:orientation", mesh.as_slice())],
                &instances,
                [(
                    "diagnostic:orientation",
                    TextureData {
                        width: 2,
                        height: 1,
                        layers: 1,
                        rgba,
                        coordinates: &coords,
                    },
                )],
            )
        };
        upload(&mut r, &pixels).unwrap();
        upload(&mut r, &pixels).unwrap();
        assert_eq!(r.stats().mesh_uploads, 1);
        let target = r.offscreen(64, 64);
        let view = target.create_view(&Default::default());
        let frame = r.render(&view, 64, 64, &IDENTITY).unwrap();
        r.wait(frame).unwrap();
        let out = r.read_pixels(&target).unwrap();
        let left = &out[(32 * 64 + 10) * 4..][..4];
        let right = &out[(32 * 64 + 53) * 4..][..4];
        assert!(left[2] > 80 && left[0] < 10, "{left:?}");
        assert!(right[0] > 80 && right[2] < 10, "{right:?}");
        r.set_scene([], &instances).unwrap();
        assert_eq!(r.stats().mesh_uploads, 1);
        upload(&mut r, &[0, 255, 0, 255, 0, 255, 0, 255]).unwrap();
        assert_eq!(
            r.stats().mesh_uploads,
            2,
            "texture-only change invalidates upload"
        );
        assert_eq!(r.stats().error, "");
    }

    /// GPU tests need an adapter. A host without one skips, loudly, unless
    /// `DOMOWIK_REQUIRE_GPU=1` makes the absence a failure.
    fn renderer() -> Option<Renderer> {
        match Renderer::new() {
            Ok(r) => Some(r),
            Err(e) if std::env::var("DOMOWIK_REQUIRE_GPU").as_deref() != Ok("1") => {
                eprintln!("SKIPPED: {e}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    const IDENTITY: [f32; 16] = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];

    #[test]
    fn gl_depth_maps_near_and_far_planes_to_zero_and_one() {
        // A GL projection maps z_view = -near to z_ndc = -1 and -far to +1.
        let (near, far) = (0.5f32, 10.0f32);
        let mut p = [0f32; 16];
        p[0] = 1.;
        p[5] = 1.;
        p[10] = (far + near) / (near - far);
        p[11] = -1.;
        p[14] = 2. * far * near / (near - far);
        let m = gl_to_webgpu_depth(p);
        for (z, expected) in [(-near, 0.), (-far, 1.)] {
            let clip_z = m[10] * z + m[14];
            let clip_w = m[11] * z + m[15];
            assert!((clip_z / clip_w - expected).abs() < 1e-5, "{z}");
        }
    }

    #[test]
    fn world_up_is_the_top_of_the_image() {
        let Some(mut r) = renderer() else { return };
        let (mesh, instances) = orientation_fixture();
        r.set_scene([("diagnostic:orientation", mesh.as_slice())], &instances)
            .unwrap();
        let target = r.offscreen(64, 64);
        let view = target.create_view(&Default::default());
        let index = r.render(&view, 64, 64, &IDENTITY).unwrap();
        r.wait(index).unwrap();
        let pixels = r.read_pixels(&target).unwrap();
        let (top_red, bottom_blue) = orientation_counts(&pixels, 64);
        assert!(
            top_red > 150 && bottom_blue > 150,
            "{top_red} {bottom_blue}"
        );
        assert_eq!(r.stats().error, "");
    }

    #[test]
    fn nearer_geometry_hides_farther_geometry_regardless_of_draw_order() {
        let Some(mut r) = renderer() else { return };
        let (mesh, mut instances) = orientation_fixture();
        // Both quads centred; red drawn first but farther (z = 0.8), blue
        // second and nearer (z = 0.2). Depth must make blue win.
        for (i, z) in instances.iter_mut().zip([0.8f32, 0.2]) {
            i.matrix[13] = 0.;
            i.matrix[14] = z;
        }
        r.set_scene([("diagnostic:orientation", mesh.as_slice())], &instances)
            .unwrap();
        let target = r.offscreen(32, 32);
        let view = target.create_view(&Default::default());
        let index = r.render(&view, 32, 32, &IDENTITY).unwrap();
        r.wait(index).unwrap();
        let pixels = r.read_pixels(&target).unwrap();
        let centre = &pixels[(16 * 32 + 16) * 4..][..4];
        assert!(centre[0] > 100 && centre[2] < 50, "{centre:?}");
    }

    #[test]
    fn unchanged_meshes_are_not_uploaded_again_and_unused_ones_are_released() {
        let Some(mut r) = renderer() else { return };
        let (mesh, instances) = orientation_fixture();
        r.set_scene([("diagnostic:orientation", mesh.as_slice())], &instances)
            .unwrap();
        r.set_scene([("diagnostic:orientation", mesh.as_slice())], &instances)
            .unwrap();
        assert_eq!(r.stats().mesh_uploads, 1);
        assert_eq!(
            r.stats().instance_uploads,
            1,
            "unchanged groups reuse their resident data"
        );
        // Resident meshes may be referenced without resending their bytes.
        r.set_scene([], &instances).unwrap();
        assert_eq!(r.stats().mesh_uploads, 1);
        let mut moved = instances.clone();
        moved[0].matrix[12] += 0.25;
        r.set_scene([], &moved).unwrap();
        assert_eq!(
            r.stats().mesh_uploads,
            1,
            "pose updates never resend geometry"
        );
        assert_eq!(
            r.stats().instance_uploads,
            2,
            "only the changed group is uploaded"
        );
        r.set_scene([], &[]).unwrap();
        assert!(
            r.set_scene([], &instances).is_err(),
            "released mesh is gone"
        );
    }

    #[test]
    fn invalid_scenes_are_refused_without_changing_the_current_one() {
        let Some(mut r) = renderer() else { return };
        let (mesh, instances) = orientation_fixture();
        r.set_scene([("diagnostic:orientation", mesh.as_slice())], &instances)
            .unwrap();
        let before = r.stats();
        assert!(r.set_scene([("bad", &mesh[..7])], &[]).is_err());
        let mut nan = mesh.clone();
        nan[0] = f32::NAN;
        assert!(r.set_scene([("bad", nan.as_slice())], &[]).is_err());
        let mut far = instances.clone();
        far[0].matrix[12] = f32::INFINITY;
        assert!(r.set_scene([], &far).is_err());
        let after = r.stats();
        assert_eq!(before.scene_updates, after.scene_updates);
        assert_eq!(before.mesh_uploads, after.mesh_uploads);
        let target = r.offscreen(8, 8);
        let view = target.create_view(&Default::default());
        assert!(r.render(&view, 0, 8, &IDENTITY).is_err());
        let mut camera = IDENTITY;
        camera[0] = f32::NAN;
        assert!(r.render(&view, 8, 8, &camera).is_err());
    }

    #[test]
    fn transparent_draw_order_places_ghosted_floors_before_contact_shadows_and_other_translucents()
    {
        let mut order = vec![
            ("builtin:contact_shadow".to_owned(), true),
            ("builtin:wall".to_owned(), false),
            ("builtin:door_glass".to_owned(), true),
            ("geometry:floor:upper".to_owned(), true),
            ("geometry:floor:ground".to_owned(), false),
            ("geometry:floor:lower".to_owned(), true),
            ("builtin:window_pane".to_owned(), true),
        ];
        sort_group_draw_order(&mut order);
        let keys: Vec<(&str, bool)> = order.iter().map(|(m, t)| (m.as_str(), *t)).collect();
        assert_eq!(
            keys,
            vec![
                ("builtin:wall", false),
                ("geometry:floor:ground", false),
                ("geometry:floor:upper", true),
                ("geometry:floor:lower", true),
                ("builtin:contact_shadow", true),
                ("builtin:door_glass", true),
                ("builtin:window_pane", true),
            ]
        );
    }

    #[test]
    fn single_layer_and_fallback_texture_plans_allocate_at_least_two_layers_with_logical_upload_extent(
    ) {
        let coords = [0.5, 0.5, 0., 0., 0.].repeat(3);
        let single_rgba = vec![255u8; 4 * 2 * 4];
        let single = TextureData {
            width: 4,
            height: 2,
            layers: 1,
            rgba: &single_rgba,
            coordinates: &coords,
        };
        let single_plan = TextureArrayPlan::for_texture(&single);
        assert_eq!(single_plan.logical_layers, 1);
        assert_eq!(single_plan.allocated_layers, 2);
        assert!(single_plan.allocated_layers >= 2);
        assert_eq!(
            single_plan.texture_size(),
            wgpu::Extent3d {
                width: 4,
                height: 2,
                depth_or_array_layers: 2,
            }
        );
        assert_eq!(
            single_plan.upload_extent(),
            wgpu::Extent3d {
                width: 4,
                height: 2,
                depth_or_array_layers: 1,
            }
        );
        assert_eq!(single_plan.padding_layers(), 1..2);
        assert_eq!(
            single_plan.padding_extent(),
            wgpu::Extent3d {
                width: 4,
                height: 2,
                depth_or_array_layers: 1,
            }
        );
        assert_eq!(single_plan.layer_bytes(), 32);
        assert_eq!(single_plan.resident_bytes, 32);
        let layout = single_plan.copy_layout();
        assert_eq!(layout.offset, 0);
        assert_eq!(layout.bytes_per_row, Some(16));
        assert_eq!(layout.rows_per_image, Some(2));

        let fallback = TextureArrayPlan::fallback();
        assert_eq!(fallback.width, 1);
        assert_eq!(fallback.height, 1);
        assert_eq!(fallback.logical_layers, 1);
        assert!(fallback.allocated_layers >= 2);
        assert_eq!(
            fallback.texture_size(),
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 2,
            }
        );
        assert_eq!(
            fallback.upload_extent(),
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            }
        );
        assert_eq!(fallback.padding_layers(), 1..2);
        assert_eq!(fallback.layer_bytes(), WHITE_FALLBACK_RGBA.len());
        assert_eq!(fallback.resident_bytes, 0);

        // Multi-layer textures keep their exact logical depth unless a square
        // multiple of 6 would trigger wgpu-hal's GLES cube-map heuristic.
        for (w, h, layers, expected_allocated) in [
            (4, 4, 2, 2),
            (4, 4, 3, 3),
            (4, 4, 5, 5),
            (4, 4, 6, 7),
            (4, 2, 6, 6),
            (4, 4, 12, 13),
            (4, 2, 12, 12),
            (4, 4, 16, 16),
        ] {
            let rgba = vec![128u8; (w * h * layers * 4) as usize];
            let plan = TextureArrayPlan::for_texture(&TextureData {
                width: w,
                height: h,
                layers,
                rgba: &rgba,
                coordinates: &coords,
            });
            assert_eq!(plan.logical_layers, layers);
            assert_eq!(plan.allocated_layers, expected_allocated);
            assert_eq!(plan.upload_extent().depth_or_array_layers, layers);
            assert_eq!(
                plan.texture_size().depth_or_array_layers,
                expected_allocated
            );
            assert_eq!(plan.padding_layers(), layers..expected_allocated);
            assert_eq!(plan.resident_bytes, rgba.len());
        }

        // Exhaustive check across all valid layer counts: every allocated
        // texture avoids both GL_TEXTURE_2D (1) and GL_TEXTURE_CUBE_MAP*
        // (square multiples of 6).
        for layers in 1..=16 {
            for (w, h) in [(8, 8), (8, 4)] {
                let allocated = allocated_array_layers(w, h, layers);
                assert!(allocated >= 2 && allocated >= layers);
                assert!(
                    !(w == h && allocated.is_multiple_of(6)),
                    "square {w}x{h}x{layers} allocated cube-compatible depth {allocated}"
                );
            }
        }
    }

    #[test]
    fn texture_validation_enforces_logical_layers_not_allocated_layers() {
        let valid_single = [0.5, 0.5, 0., 0., 0.].repeat(3);
        let untextured_vert = [0.5, 0.5, -1., 0., 0.].repeat(3);
        let oob_single = [0.5, 0.5, 1., 0., 0.].repeat(3);
        for (coords, ok) in [
            (valid_single.as_slice(), true),
            (untextured_vert.as_slice(), true),
            (oob_single.as_slice(), false),
        ] {
            let t = TextureData {
                width: 1,
                height: 1,
                layers: 1,
                rgba: &[255; 4],
                coordinates: coords,
            };
            assert_eq!(validate_texture(&t, 30).is_ok(), ok, "layer={}", coords[2]);
        }

        // Passing 2 layers of RGBA for a 1-layer descriptor must still fail.
        let padded_payload = TextureData {
            width: 1,
            height: 1,
            layers: 1,
            rgba: &[255; 8],
            coordinates: &valid_single,
        };
        assert!(validate_texture(&padded_payload, 30).is_err());

        // Square 6-layer texture allocates 7 physical layers, but layer index 6
        // must still be refused.
        let six_rgba = vec![255u8; 2 * 2 * 6 * 4];
        let layer5 = [0.5, 0.5, 5., 0., 0.].repeat(3);
        let layer6 = [0.5, 0.5, 6., 0., 0.].repeat(3);
        assert!(validate_texture(
            &TextureData {
                width: 2,
                height: 2,
                layers: 6,
                rgba: &six_rgba,
                coordinates: &layer5,
            },
            30
        )
        .is_ok());
        assert!(validate_texture(
            &TextureData {
                width: 2,
                height: 2,
                layers: 6,
                rgba: &six_rgba,
                coordinates: &layer6,
            },
            30
        )
        .is_err());
    }

    #[test]
    fn resident_texture_bytes_matches_logical_bytes_for_single_layer_and_fallback_meshes() {
        let verts = [0.0f32; 30];
        let coords = [0.5, 0.5, 0., 0., 0.].repeat(3);
        let single_rgba = vec![255u8; 64];
        let multi_rgba = vec![128u8; 128];

        let mut incoming: HashMap<&str, (&[f32], u64)> = HashMap::new();
        incoming.insert("single", (&verts, 1));
        incoming.insert("multi", (&verts, 2));
        incoming.insert("plain", (&verts, 3));

        let mut textures: HashMap<&str, TextureData<'_>> = HashMap::new();
        textures.insert(
            "single",
            TextureData {
                width: 4,
                height: 4,
                layers: 1,
                rgba: &single_rgba,
                coordinates: &coords,
            },
        );
        textures.insert(
            "multi",
            TextureData {
                width: 4,
                height: 4,
                layers: 2,
                rgba: &multi_rgba,
                coordinates: &coords,
            },
        );

        let used_all: std::collections::HashSet<&str> =
            ["single", "multi", "plain"].into_iter().collect();
        let initial_bytes = compute_resident_texture_bytes(&used_all, &incoming, &textures, |_| 0);
        assert_eq!(initial_bytes, 64 + 128);

        // Resident table stores plan.resident_bytes: 0 for fallback, logical
        // bytes for textured meshes, matching warm pose updates identically.
        let mut resident: HashMap<&str, usize> = HashMap::new();
        resident.insert(
            "single",
            TextureArrayPlan::for_texture(&textures["single"]).resident_bytes,
        );
        resident.insert(
            "multi",
            TextureArrayPlan::for_texture(&textures["multi"]).resident_bytes,
        );
        resident.insert("plain", TextureArrayPlan::fallback().resident_bytes);
        assert_eq!(resident["plain"], 0);
        assert_eq!(resident["single"], 64);

        let empty_incoming = HashMap::new();
        let empty_textures = HashMap::new();
        let warm_bytes =
            compute_resident_texture_bytes(&used_all, &empty_incoming, &empty_textures, |k| {
                resident.get(k).copied().unwrap_or(0)
            });
        assert_eq!(warm_bytes, initial_bytes);

        // Evicting the 1-layer mesh drops residency by its exact logical size.
        let used_after_evict: std::collections::HashSet<&str> =
            ["multi", "plain"].into_iter().collect();
        let evicted_bytes = compute_resident_texture_bytes(
            &used_after_evict,
            &empty_incoming,
            &empty_textures,
            |k| resident.get(k).copied().unwrap_or(0),
        );
        assert_eq!(evicted_bytes, 128);

        // Eight 16 MiB 1-layer textures + an untextured mesh sit exactly on
        // the 128 MiB logical limit on both initial upload and warm pose update.
        let sixteen_mib = 16 * 1024 * 1024;
        let full_names = ["m0", "m1", "m2", "m3", "m4", "m5", "m6", "m7", "wall"];
        let used_full: std::collections::HashSet<&str> = full_names.into_iter().collect();
        let warm_full =
            compute_resident_texture_bytes(&used_full, &empty_incoming, &empty_textures, |k| {
                if k == "wall" {
                    0
                } else {
                    sixteen_mib
                }
            });
        assert_eq!(warm_full, MAX_SCENE_TEXTURE_BYTES);
    }

    #[test]
    fn mesh_digest_distinguishes_logical_layers_and_texture_presence() {
        let verts = [0.0f32; 30];
        let coords = [0.5, 0.5, 0., 0., 0.].repeat(3);
        let red_1 = [255, 0, 0, 255];
        let green_1 = [0, 255, 0, 255];
        let red_2 = [255, 0, 0, 255, 255, 0, 0, 255];

        let plain = mesh_digest(&verts, None, None);
        let single_red = mesh_digest(
            &verts,
            Some(&TextureData {
                width: 1,
                height: 1,
                layers: 1,
                rgba: &red_1,
                coordinates: &coords,
            }),
            None,
        );
        let single_green = mesh_digest(
            &verts,
            Some(&TextureData {
                width: 1,
                height: 1,
                layers: 1,
                rgba: &green_1,
                coordinates: &coords,
            }),
            None,
        );
        let double_red = mesh_digest(
            &verts,
            Some(&TextureData {
                width: 1,
                height: 1,
                layers: 2,
                rgba: &red_2,
                coordinates: &coords,
            }),
            None,
        );

        assert_ne!(plain, single_red);
        assert_ne!(single_red, single_green);
        assert_ne!(single_red, double_red);
    }

    #[test]
    fn mesh_digest_invalidates_on_material_only_changes() {
        let verts = [0.0f32; 30];
        let legacy = DEFAULT_MATERIAL_BYTES.repeat(3);
        let chrome = [245u8, 33, 0, 1, 0, 0, 0, 0].repeat(3);
        let matte = [0u8, 217, 0, 1, 0, 0, 0, 0].repeat(3);
        let emissive = [0u8, 217, 0, 1, 255, 128, 0, 0].repeat(3);

        let d_none = mesh_digest(&verts, None, None);
        let d_legacy = mesh_digest(&verts, None, Some(&legacy));
        let d_chrome = mesh_digest(&verts, None, Some(&chrome));
        let d_matte = mesh_digest(&verts, None, Some(&matte));
        let d_emissive = mesh_digest(&verts, None, Some(&emissive));

        let digests = [d_none, d_legacy, d_chrome, d_matte, d_emissive];
        for i in 0..digests.len() {
            for j in (i + 1)..digests.len() {
                assert_ne!(digests[i], digests[j], "collision between {i} and {j}");
            }
        }
    }

    #[test]
    fn aux_buffer_packing_and_material_validation_enforce_28_byte_stride() {
        let chrome = [245u8, 33, 0, 1, 10, 20, 30, 0];
        let mat_3 = chrome.repeat(3);
        assert!(validate_materials(&mat_3, 30).is_ok());
        assert!(validate_materials(&mat_3[..16], 30).is_err());

        let packed_default = pack_aux_vertex_buffer(3, -2.0, None, None);
        assert_eq!(packed_default.len(), 3 * AUX_VERTEX_BYTES);
        for v in 0..3 {
            let off = v * AUX_VERTEX_BYTES;
            let layer = f32::from_le_bytes(packed_default[off + 8..off + 12].try_into().unwrap());
            assert_eq!(layer, -2.0);
            assert_eq!(&packed_default[off + 20..off + 28], &DEFAULT_MATERIAL_BYTES);
        }

        let coords = [0.25f32, 0.75, 0.0, 1.0, 2.0].repeat(3);
        let packed_pbr = pack_aux_vertex_buffer(3, -1.0, Some(&coords), Some(&mat_3));
        assert_eq!(packed_pbr.len(), 3 * AUX_VERTEX_BYTES);
        for v in 0..3 {
            let off = v * AUX_VERTEX_BYTES;
            let u = f32::from_le_bytes(packed_pbr[off..off + 4].try_into().unwrap());
            assert_eq!(u, 0.25);
            assert_eq!(&packed_pbr[off + 20..off + 28], &chrome);
        }
    }

    #[test]
    fn camera_world_pos_recovers_perspective_eye_and_orthographic_view_direction() {
        // Identity camera: depth increases along +Z, so viewer is toward -Z.
        let id_pos = camera_world_pos(&IDENTITY);
        assert_eq!(id_pos[3], 0.0);
        assert!((id_pos[2] + 1.0).abs() < 1e-5, "{id_pos:?}");

        // Right-handed GL orthographic projection looking along -Z (viewer at +Z).
        let (near, far) = (0.1f32, 50.0f32);
        let mut gl_ortho = IDENTITY;
        gl_ortho[10] = -2.0 / (far - near);
        gl_ortho[14] = -(far + near) / (far - near);
        for cam in [gl_ortho, gl_to_webgpu_depth(gl_ortho)] {
            let pos = camera_world_pos(&cam);
            assert_eq!(pos[3], 0.0);
            assert!((pos[2] - 1.0).abs() < 1e-5, "{pos:?}");
        }

        // Perspective look-at camera matching Camera3D.matrix.
        let eye = [4.25f32, 3.1, -6.5];
        let target = [0.5f32, 0.8, 1.2];
        let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let cross = |a: [f32; 3], b: [f32; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let norm = |v: [f32; 3]| {
            let l = dot(v, v).sqrt();
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let z = norm(sub(eye, target));
        let x = norm(cross([0.0, 1.0, 0.0], z));
        let y = cross(z, x);
        let view = [
            x[0],
            y[0],
            z[0],
            0.0,
            x[1],
            y[1],
            z[1],
            0.0,
            x[2],
            y[2],
            z[2],
            0.0,
            -dot(x, eye),
            -dot(y, eye),
            -dot(z, eye),
            1.0,
        ];
        let f = 1.0 / (std::f32::consts::FRAC_PI_6).tan();
        let aspect = 16.0 / 9.0;
        let (n, far) = (0.025f32, 200.0f32);
        let proj = [
            f / aspect,
            0.0,
            0.0,
            0.0,
            0.0,
            f,
            0.0,
            0.0,
            0.0,
            0.0,
            (far + n) / (n - far),
            -1.0,
            0.0,
            0.0,
            2.0 * far * n / (n - far),
            0.0,
        ];
        let mut vp = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                vp[col * 4 + row] = (0..4).map(|k| proj[k * 4 + row] * view[col * 4 + k]).sum();
            }
        }
        for cam in [vp, gl_to_webgpu_depth(vp)] {
            let recovered = camera_world_pos(&cam);
            assert_eq!(recovered[3], 1.0);
            for k in 0..3 {
                assert!(
                    (recovered[k] - eye[k]).abs() < 1e-3,
                    "axis {k}: got {:?}, expected {eye:?}",
                    recovered
                );
            }
        }

        // Singular matrix returns finite fallback.
        let fallback = camera_world_pos(&[0.0; 16]);
        assert!(fallback.iter().all(|v| v.is_finite()));
        assert_eq!(fallback, [0.0, 0.0, 1.0, 0.0]);
    }

    #[test]
    fn pbr_ggx_model_renders_bright_chrome_harmonized_matte_and_emissive_without_nans() {
        let luma = |rgb: [f32; 3]| 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        // Polished chrome (metallic=0.96, roughness=0.13) facing away from key light
        // reflects the studio hemisphere instead of collapsing to black:
        // - downward-angled reflection samples warm studio floor bounce (linear > 0.22, sRGB > 0.50)
        // - horizontal reflection samples the bright studio horizon band (linear > 0.45)
        // - upward reflection samples the cool daylight sky dome (B > R)
        let chrome_floor_refl = pbr_shaded_linear(
            [0.85, 0.85, 0.88],
            [-1.0, 0.0, 0.0],
            [-0.7, 0.3, 0.65],
            1.0,
            0.96,
            0.13,
            [0.0; 3],
        );
        assert!(
            luma(chrome_floor_refl) > 0.22 && chrome_floor_refl[0] > chrome_floor_refl[2],
            "chrome reflecting studio floor should stay warm mid-silver: {chrome_floor_refl:?}"
        );
        let chrome_horizon_refl = pbr_shaded_linear(
            [0.85, 0.85, 0.88],
            [-1.0, 0.0, 0.0],
            [-0.7, 0.0, 0.7],
            1.0,
            0.96,
            0.13,
            [0.0; 3],
        );
        assert!(
            luma(chrome_horizon_refl) > 0.45,
            "chrome reflecting studio horizon should be bright silver: {chrome_horizon_refl:?}"
        );
        let chrome_sky_refl = pbr_shaded_linear(
            [0.85, 0.85, 0.88],
            [0.0, 1.0, 0.0],
            [0.0, 0.6, 0.8],
            1.0,
            0.96,
            0.13,
            [0.0; 3],
        );
        assert!(
            luma(chrome_sky_refl) > 0.40 && chrome_sky_refl[2] > chrome_sky_refl[0],
            "chrome reflecting sky dome should be cool bright silver: {chrome_sky_refl:?}"
        );

        // Specular highlight peak on polished chrome when half-vector aligns with normal.
        let chrome_peak = pbr_shaded_linear(
            [0.85, 0.85, 0.88],
            [0.58, 0.72, 0.38],
            [0.58, 0.72, 0.38],
            1.0,
            0.96,
            0.13,
            [0.0; 3],
        );
        assert!(
            luma(chrome_peak) > 0.90,
            "chrome specular peak should shine brightly: {chrome_peak:?}"
        );

        // Matte dielectric (metallic=0.0, roughness=0.85) matches architectural lighting exposure.
        let albedo = [0.65, 0.58, 0.48];
        let matte_pbr = pbr_shaded_linear(
            albedo,
            [0.0, 1.0, 0.0],
            [0.0, 0.6, 0.8],
            1.0,
            0.0,
            0.85,
            [0.0; 3],
        );
        let legacy_irr = architectural_irradiance([0.0, 1.0, 0.0], 1.0);
        let matte_legacy = std::array::from_fn(|i| (albedo[i] * legacy_irr[i]).clamp(0.0, 1.0));
        assert!(
            (luma(matte_pbr) - luma(matte_legacy)).abs() < 0.08,
            "matte PBR ({matte_pbr:?}) diverged from architectural exposure ({matte_legacy:?})"
        );

        // Emissive contribution shines even on a shadow-facing black surface.
        let lamp = pbr_shaded_linear(
            [0.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            1.0,
            0.0,
            0.5,
            [1.0, 0.7, 0.2],
        );
        assert!(
            lamp[0] >= 0.99 && lamp[1] >= 0.69 && lamp[2] >= 0.19,
            "{lamp:?}"
        );

        // Grazing / roughness=0 / opposite-view edge cases produce finite values.
        for (n, v, r, m) in [
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], 0.0, 1.0),
            ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 0.0, 0.0),
            ([0.58, 0.72, 0.38], [-0.58, -0.72, -0.38], 0.04, 0.96),
        ] {
            let out = pbr_shaded_linear([0.8, 0.8, 0.8], n, v, 0.0, m, r, [0.0; 3]);
            assert!(out.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)));
        }
    }

    #[test]
    fn wgsl_shader_includes_pbr_ggx_and_camera_world_pos_tokens() {
        let wgsl = include_str!("scene.wgsl");
        for token in [
            "camera_world_pos",
            "@location(13) mat_pbr",
            "@location(14) mat_emissive",
            "mat_flags",
            "fresnel_schlick",
            "eval_direct_ggx",
            "env_specular_radiance",
        ] {
            assert!(wgsl.contains(token), "missing {token} in scene.wgsl");
        }
    }

    #[test]
    fn wgsl_shader_parses_and_validates_cleanly_under_naga_webgl2_capabilities() {
        let wgsl = include_str!("scene.wgsl");
        let module = wgpu::naga::front::wgsl::parse_str(wgsl)
            .unwrap_or_else(|e| panic!("WGSL parse failed:\n{}", e.emit_to_string(wgsl)));
        let info = wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("WGSL validation failed:\n{}", e.emit_to_string(wgsl)));
        assert_eq!(module.entry_points.len(), 2);
        assert_eq!(module.entry_points[0].name, "vs_main");
        assert_eq!(module.entry_points[1].name, "fs_main");
        // Verify both entry points validate cleanly and Camera uniform is 80 bytes.
        let camera_type = module
            .types
            .iter()
            .find_map(|(_, ty)| (ty.name.as_deref() == Some("Camera")).then_some(ty))
            .expect("Camera struct in scene.wgsl");
        if let wgpu::naga::TypeInner::Struct { span, .. } = camera_type.inner {
            assert_eq!(span, 80, "Camera uniform must be 80 bytes (mat4 + vec4)");
        } else {
            panic!("Camera must be a struct");
        }
        let _ = info;
    }

    fn unit_quad(x_half: f32, y_min: f32, y_max: f32) -> Vec<f32> {
        let mut vertices = Vec::with_capacity(6 * VERTEX_FLOATS);
        for p in [
            [-x_half, y_min, 0.],
            [x_half, y_min, 0.],
            [x_half, y_max, 0.],
            [-x_half, y_min, 0.],
            [x_half, y_max, 0.],
            [-x_half, y_max, 0.],
        ] {
            vertices.extend_from_slice(&p);
            vertices.extend_from_slice(&[0., 0., 1., 1., 1., 1., 1.]);
        }
        vertices
    }

    fn translated_instance(mesh: &str, tx: f32) -> Instance {
        Instance {
            mesh: mesh.into(),
            matrix: [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., tx, 0., 0.5, 1.,
            ],
            normal_matrix: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
            color: [1., 1., 1., 1.],
            transparent: false,
        }
    }

    fn solid_layer_rgba(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        color
            .into_iter()
            .cycle()
            .take((width * height * 4) as usize)
            .collect()
    }

    fn pixel_at(bgra: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y * width + x) * 4) as usize;
        [bgra[idx], bgra[idx + 1], bgra[idx + 2], bgra[idx + 3]]
    }

    fn assert_red(px: [u8; 4], context: &str) {
        assert!(
            px[2] > 100 && px[1] < 20 && px[0] < 20,
            "{context}: expected red BGRA, got {px:?}"
        );
    }

    fn assert_green(px: [u8; 4], context: &str) {
        assert!(
            px[1] > 100 && px[2] < 20 && px[0] < 20,
            "{context}: expected green BGRA, got {px:?}"
        );
    }

    fn assert_blue(px: [u8; 4], context: &str) {
        assert!(
            px[0] > 100 && px[2] < 20 && px[1] < 20,
            "{context}: expected blue BGRA, got {px:?}"
        );
    }

    fn assert_yellow(px: [u8; 4], context: &str) {
        assert!(
            px[2] > 100 && px[1] > 100 && px[0] < 20,
            "{context}: expected yellow BGRA, got {px:?}"
        );
    }

    fn assert_neutral_white(px: [u8; 4], context: &str) {
        assert!(
            px[0] > 120
                && px[1] > 120
                && px[2] > 120
                && px[0].abs_diff(px[2]) < 20
                && non_background_pixels(&px) == 1,
            "{context}: expected non-background neutral lit white BGRA, got {px:?}"
        );
    }

    #[test]
    fn single_multi_and_untextured_meshes_render_distinct_colors_in_every_draw_order() {
        let Some(mut r) = renderer() else { return };

        let single_mesh = unit_quad(0.20, -0.8, 0.8);
        let single_coords = [0.5, 0.5, 0., 0., 0.].repeat(6);
        let single_red_rgba = solid_layer_rgba(2, 2, [255, 0, 0, 255]);
        let single_yellow_rgba = solid_layer_rgba(2, 2, [255, 255, 0, 255]);

        // Multi-layer mesh: top quad samples layer 0 (blue), bottom quad
        // samples layer 1 (green).
        let mut multi_mesh = unit_quad(0.20, 0.05, 0.8);
        multi_mesh.extend_from_slice(&unit_quad(0.20, -0.8, -0.05));
        let mut multi_coords = [0.5, 0.5, 0., 0., 0.].repeat(6);
        multi_coords.extend_from_slice(&[0.5, 0.5, 1., 0., 0.].repeat(6));
        let mut multi_rgba = solid_layer_rgba(2, 2, [0, 0, 255, 255]);
        multi_rgba.extend_from_slice(&solid_layer_rgba(2, 2, [0, 255, 0, 255]));

        // Square 6-layer mesh sampling layer 5 (yellow) to prove the cube-map
        // heuristic workaround also renders cleanly.
        let six_coords = [0.5, 0.5, 5., 0., 0.].repeat(6);
        let mut six_rgba = Vec::new();
        for layer in 0..6u8 {
            let c = if layer == 5 {
                [255, 255, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            six_rgba.extend_from_slice(&solid_layer_rgba(2, 2, c));
        }

        // Order 1: multi -> single -> untextured -> multi (4 distinct draw calls).
        let order1_instances = vec![
            translated_instance("multi_a", -0.75),
            translated_instance("single", -0.25),
            translated_instance("untextured", 0.25),
            translated_instance("multi_b", 0.75),
        ];
        r.set_scene_textured(
            [
                ("multi_a", multi_mesh.as_slice()),
                ("single", single_mesh.as_slice()),
                ("untextured", single_mesh.as_slice()),
                ("multi_b", multi_mesh.as_slice()),
            ],
            &order1_instances,
            [
                (
                    "multi_a",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 2,
                        rgba: &multi_rgba,
                        coordinates: &multi_coords,
                    },
                ),
                (
                    "single",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 1,
                        rgba: &single_red_rgba,
                        coordinates: &single_coords,
                    },
                ),
                (
                    "multi_b",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 2,
                        rgba: &multi_rgba,
                        coordinates: &multi_coords,
                    },
                ),
            ],
        )
        .unwrap();

        assert_eq!(r.meshes["single"].texture_plan.allocated_layers, 2);
        assert_eq!(
            r.meshes["single"]
                .texture_plan
                .upload_extent()
                .depth_or_array_layers,
            1
        );
        assert_eq!(r.meshes["untextured"].texture_plan.allocated_layers, 2);
        assert_eq!(r.meshes["untextured"].texture_bytes, 0);
        assert_eq!(r.meshes["multi_a"].texture_plan.allocated_layers, 2);

        let target1 = r.offscreen(128, 32);
        let frame1 = r
            .render(
                &target1.create_view(&Default::default()),
                128,
                32,
                &IDENTITY,
            )
            .unwrap();
        r.wait(frame1).unwrap();
        assert_eq!(r.stats().draw_calls, 4);
        assert_eq!(r.stats().error, "");

        let px1 = r.read_pixels(&target1).unwrap();
        assert_blue(pixel_at(&px1, 128, 16, 8), "order1 multi_a layer 0");
        assert_green(pixel_at(&px1, 128, 16, 24), "order1 multi_a layer 1");
        assert_red(pixel_at(&px1, 128, 48, 16), "order1 single after multi_a");
        assert_neutral_white(
            pixel_at(&px1, 128, 80, 16),
            "order1 untextured after single",
        );
        assert_blue(
            pixel_at(&px1, 128, 112, 8),
            "order1 multi_b layer 0 after untextured",
        );
        assert_green(
            pixel_at(&px1, 128, 112, 24),
            "order1 multi_b layer 1 after untextured",
        );

        // Order 2: single -> multi -> single (3 distinct draw calls) plus a
        // square 6-layer mesh in a 4th column.
        let order2_instances = vec![
            translated_instance("single_a", -0.75),
            translated_instance("multi", -0.25),
            translated_instance("single_b", 0.25),
            translated_instance("square_six", 0.75),
        ];
        r.set_scene_textured(
            [
                ("single_a", single_mesh.as_slice()),
                ("multi", multi_mesh.as_slice()),
                ("single_b", single_mesh.as_slice()),
                ("square_six", single_mesh.as_slice()),
            ],
            &order2_instances,
            [
                (
                    "single_a",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 1,
                        rgba: &single_red_rgba,
                        coordinates: &single_coords,
                    },
                ),
                (
                    "multi",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 2,
                        rgba: &multi_rgba,
                        coordinates: &multi_coords,
                    },
                ),
                (
                    "single_b",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 1,
                        rgba: &single_yellow_rgba,
                        coordinates: &single_coords,
                    },
                ),
                (
                    "square_six",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 6,
                        rgba: &six_rgba,
                        coordinates: &six_coords,
                    },
                ),
            ],
        )
        .unwrap();
        assert_eq!(r.meshes["square_six"].texture_plan.allocated_layers, 7);
        assert_eq!(
            r.meshes["square_six"]
                .texture_plan
                .upload_extent()
                .depth_or_array_layers,
            6
        );

        let target2 = r.offscreen(128, 32);
        let frame2 = r
            .render(
                &target2.create_view(&Default::default()),
                128,
                32,
                &IDENTITY,
            )
            .unwrap();
        r.wait(frame2).unwrap();
        assert_eq!(r.stats().draw_calls, 4);
        assert_eq!(r.stats().error, "");

        let px2 = r.read_pixels(&target2).unwrap();
        assert_red(pixel_at(&px2, 128, 16, 16), "order2 single_a");
        assert_blue(pixel_at(&px2, 128, 48, 8), "order2 multi layer 0");
        assert_green(pixel_at(&px2, 128, 48, 24), "order2 multi layer 1");
        assert_yellow(pixel_at(&px2, 128, 80, 16), "order2 single_b after multi");
        assert_yellow(
            pixel_at(&px2, 128, 112, 16),
            "order2 square_six layer 5 after single_b",
        );
    }

    #[test]
    fn single_layer_mesh_reload_and_cache_eviction_preserve_correct_pixels_and_residency() {
        let Some(mut r) = renderer() else { return };

        let quad = unit_quad(0.25, -0.8, 0.8);
        let coords = [0.5, 0.5, 0., 0., 0.].repeat(6);
        let red_rgba = solid_layer_rgba(2, 2, [255, 0, 0, 255]);
        let green_rgba = solid_layer_rgba(2, 2, [0, 255, 0, 255]);
        let yellow_rgba = solid_layer_rgba(2, 2, [255, 255, 0, 255]);
        let mut multi_rgba = solid_layer_rgba(2, 2, [0, 0, 255, 255]);
        multi_rgba.extend_from_slice(&solid_layer_rgba(2, 2, [0, 255, 0, 255]));

        let all_instances = vec![
            translated_instance("multi", -0.6),
            translated_instance("single", 0.0),
            translated_instance("plain", 0.6),
        ];
        r.set_scene_textured(
            [
                ("multi", quad.as_slice()),
                ("single", quad.as_slice()),
                ("plain", quad.as_slice()),
            ],
            &all_instances,
            [
                (
                    "multi",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 2,
                        rgba: &multi_rgba,
                        coordinates: &coords,
                    },
                ),
                (
                    "single",
                    TextureData {
                        width: 2,
                        height: 2,
                        layers: 1,
                        rgba: &red_rgba,
                        coordinates: &coords,
                    },
                ),
            ],
        )
        .unwrap();
        assert_eq!(r.stats().mesh_uploads, 3);
        let resident_total =
            |r: &Renderer| r.meshes.values().map(|m| m.texture_bytes).sum::<usize>();
        assert_eq!(resident_total(&r), red_rgba.len() + multi_rgba.len());
        assert_eq!(r.meshes["plain"].texture_bytes, 0);

        let target = r.offscreen(96, 32);
        let view = target.create_view(&Default::default());
        let frame = r.render(&view, 96, 32, &IDENTITY).unwrap();
        r.wait(frame).unwrap();
        let px = r.read_pixels(&target).unwrap();
        assert_red(pixel_at(&px, 96, 48, 16), "initial single-layer red");

        // Warm pose update reuses cached 1-layer and fallback resources.
        r.set_scene([], &all_instances).unwrap();
        assert_eq!(r.stats().mesh_uploads, 3);
        assert_eq!(resident_total(&r), red_rgba.len() + multi_rgba.len());

        // Reload 1-layer mesh with updated pixel bytes.
        r.set_scene_textured(
            [("single", quad.as_slice())],
            &all_instances,
            [(
                "single",
                TextureData {
                    width: 2,
                    height: 2,
                    layers: 1,
                    rgba: &green_rgba,
                    coordinates: &coords,
                },
            )],
        )
        .unwrap();
        assert_eq!(r.stats().mesh_uploads, 4);
        assert_eq!(r.meshes["single"].texture_plan.allocated_layers, 2);
        let frame = r.render(&view, 96, 32, &IDENTITY).unwrap();
        r.wait(frame).unwrap();
        let px = r.read_pixels(&target).unwrap();
        assert_green(pixel_at(&px, 96, 48, 16), "reloaded single-layer green");

        // Evict 1-layer mesh by omitting it from instances.
        let without_single = vec![
            translated_instance("multi", -0.6),
            translated_instance("plain", 0.6),
        ];
        r.set_scene([], &without_single).unwrap();
        assert!(!r.meshes.contains_key("single"));
        assert_eq!(resident_total(&r), multi_rgba.len());
        assert!(r.set_scene([], &all_instances).is_err());

        // Re-upload 1-layer mesh after eviction.
        r.set_scene_textured(
            [("single", quad.as_slice())],
            &all_instances,
            [(
                "single",
                TextureData {
                    width: 2,
                    height: 2,
                    layers: 1,
                    rgba: &yellow_rgba,
                    coordinates: &coords,
                },
            )],
        )
        .unwrap();
        assert_eq!(r.stats().mesh_uploads, 5);
        assert_eq!(r.meshes["single"].texture_plan.allocated_layers, 2);
        assert_eq!(resident_total(&r), yellow_rgba.len() + multi_rgba.len());
        let frame = r.render(&view, 96, 32, &IDENTITY).unwrap();
        r.wait(frame).unwrap();
        let px = r.read_pixels(&target).unwrap();
        assert_yellow(
            pixel_at(&px, 96, 48, 16),
            "re-uploaded single-layer yellow after eviction",
        );
        assert_eq!(r.stats().error, "");

        r.reset();
        assert!(r.meshes.is_empty());
        assert_eq!(resident_total(&r), 0);
    }

    #[test]
    fn pbr_materials_render_with_zero_extra_draw_calls_and_invalidate_on_material_only_change() {
        let Some(mut r) = renderer() else { return };
        let quad = unit_quad(0.25, -0.8, 0.8);
        let chrome = [245u8, 33, 0, 1, 0, 0, 0, 0].repeat(6);
        let emissive_red = [0u8, 128, 0, 1, 255, 0, 0, 0].repeat(6);
        let emissive_green = [0u8, 128, 0, 1, 0, 255, 0, 0].repeat(6);

        let instances = vec![
            translated_instance("chrome", -0.6),
            translated_instance("emissive", 0.0),
            translated_instance("legacy", 0.6),
        ];
        r.set_scene_with_materials(
            [
                ("chrome", quad.as_slice()),
                ("emissive", quad.as_slice()),
                ("legacy", quad.as_slice()),
            ],
            &instances,
            [],
            [
                ("chrome", chrome.as_slice()),
                ("emissive", emissive_red.as_slice()),
            ],
        )
        .unwrap();
        assert_eq!(r.stats().mesh_uploads, 3);

        let target = r.offscreen(96, 32);
        let view = target.create_view(&Default::default());
        let frame = r.render(&view, 96, 32, &IDENTITY).unwrap();
        r.wait(frame).unwrap();
        assert_eq!(r.stats().draw_calls, 3, "zero extra draw calls for PBR");
        assert_eq!(r.stats().error, "");
        let px = r.read_pixels(&target).unwrap();
        let chrome_px = pixel_at(&px, 96, 16, 16);
        assert!(
            chrome_px[0] > 80 && chrome_px[1] > 80 && chrome_px[2] > 80,
            "chrome quad should reflect bright studio environment: {chrome_px:?}"
        );
        assert_red(pixel_at(&px, 96, 48, 16), "emissive red quad");

        // Re-submitting identical material bytes uploads nothing.
        r.set_scene_with_materials(
            [("emissive", quad.as_slice())],
            &instances,
            [],
            [("emissive", emissive_red.as_slice())],
        )
        .unwrap();
        assert_eq!(r.stats().mesh_uploads, 3);

        // Material-only change invalidates cache and re-uploads.
        r.set_scene_with_materials(
            [("emissive", quad.as_slice())],
            &instances,
            [],
            [("emissive", emissive_green.as_slice())],
        )
        .unwrap();
        assert_eq!(
            r.stats().mesh_uploads,
            4,
            "material-only change must invalidate cached mesh"
        );
        let frame = r.render(&view, 96, 32, &IDENTITY).unwrap();
        r.wait(frame).unwrap();
        assert_eq!(r.stats().draw_calls, 3);
        let px = r.read_pixels(&target).unwrap();
        assert_green(pixel_at(&px, 96, 48, 16), "updated emissive green quad");
        assert_eq!(r.stats().error, "");
    }
}
