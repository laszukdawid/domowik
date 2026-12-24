// Domowik 3D scene shader (issue 0101). Shared architectural miniature
// lighting model matching the Linux GL presenter (`scene_texture.cc`).
//
// World coordinates are metres, +Y up. Clip space is WebGPU's: depth in
// [0, 1], framebuffer row 0 at the top, which is also Flutter's texture row
// order, so no Y reflection is applied here.

struct Camera {
    clip_from_world: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var base_color: texture_2d_array<f32>;
@group(1) @binding(1) var base_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    @location(7) n0: vec3<f32>,
    @location(8) n1: vec3<f32>,
    @location(9) n2: vec3<f32>,
    @location(10) tint: vec4<f32>,
    @location(11) uv_layer: vec3<f32>,
    @location(12) wrap: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) layer: i32,
    @location(4) @interpolate(flat) wrap: vec2<f32>,
    @location(5) world_y: f32,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    let model = mat4x4<f32>(v.m0, v.m1, v.m2, v.m3);
    let world = model * vec4<f32>(v.position, 1.0);
    var out: VertexOut;
    out.clip = camera.clip_from_world * world;
    out.normal = mat3x3<f32>(v.n0, v.n1, v.n2) * v.normal;
    out.color = v.color * v.tint;
    out.uv = v.uv_layer.xy;
    out.layer = i32(v.uv_layer.z);
    out.wrap = v.wrap;
    out.world_y = world.y;
    return out;
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var uv = in.uv;
    let half_texel = 0.5 / vec2<f32>(textureDimensions(base_color));
    for (var i = 0u; i < 2u; i++) {
        if (in.wrap[i] == 1.0) { uv[i] = clamp(uv[i], half_texel[i], 1.0 - half_texel[i]); }
        if (in.wrap[i] == 2.0) { uv[i] = clamp(1.0 - abs((uv[i] - 2.0 * floor(uv[i] / 2.0)) - 1.0), half_texel[i], 1.0 - half_texel[i]); }
    }
    let texel = textureSample(base_color, base_sampler, uv, max(in.layer, 0));
    var color = in.color;
    // Vertex/instance colours are sRGB; sampled sRGB textures are already
    // decoded by the GPU. Apply illumination before encoding for the UNORM
    // presentation target, not to display-encoded RGB (which crushes shadows).
    var linear = select(pow((color.rgb + 0.055) / 1.055, vec3<f32>(2.4)), color.rgb / 12.92, color.rgb <= vec3<f32>(0.04045));
    if (in.layer >= 0) {
        linear *= texel.rgb;
        color.a *= texel.a;
    }
    if (color.a < 0.01) {
        discard;
    }
    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    // Architectural miniature lighting in linear RGB (+Y up):
    // 1. Warm oblique sun key (asymmetric XZ separates orthogonal wall faces)
    // 2. Cool daylight sky / warm ground bounce hemisphere fill
    // 3. Soft cool opposite fill so shadow-side corners stay sculpted
    // 4. Subtle floor-proximity grounding on vertical/underside surfaces near y = 0
    let key_dir = normalize(vec3<f32>(0.58, 0.72, 0.38));
    let fill_dir = normalize(vec3<f32>(-0.32, 0.34, -0.88));
    let hemi_t = n.y * 0.5 + 0.5;
    let hemi = mix(vec3<f32>(0.24, 0.21, 0.18), vec3<f32>(0.37, 0.41, 0.47), hemi_t);
    let key = vec3<f32>(1.0, 0.95, 0.86) * (0.68 * max(dot(n, key_dir), 0.0));
    let fill = vec3<f32>(0.84, 0.91, 1.0) * (0.18 * max(dot(n, fill_dir), 0.0));
    let ground_prox = 1.0 - smoothstep(0.0, 0.55, abs(in.world_y));
    let ground_ao = 1.0 - 0.14 * ground_prox * (1.0 - max(n.y, 0.0));
    let irradiance = (hemi + key + fill) * ground_ao;
    linear = clamp(linear * irradiance, vec3<f32>(0.0), vec3<f32>(1.0));
    let srgb = select(1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055, linear * 12.92, linear <= vec3<f32>(0.0031308));
    return vec4<f32>(srgb, color.a);
}
