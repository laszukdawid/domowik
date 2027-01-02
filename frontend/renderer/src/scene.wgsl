// Domowik 3D scene shader (issue 0101, P1.1 scalar PBR GGX, P1.2 directional
// shadow map, P1.3/P1.4 explicit procedural architectural surface finishes).
// Shared architectural miniature lighting + clean-room GGX metallic-roughness
// BRDF + procedural surface finishes matching the Linux GL presenter
// (`scene_texture.cc`).
//
// World coordinates are metres, +Y up. Clip space is WebGPU's: depth in
// [0, 1], framebuffer row 0 at the top, which is also Flutter's texture row
// order, so no Y reflection is applied here.

const PI: f32 = 3.14159265;

struct Camera {
    clip_from_world: mat4x4<f32>,
    // Perspective: xyz = world eye position (m), w = 1.0.
    // Orthographic: xyz = unit world view direction toward viewer, w = 0.0.
    camera_world_pos: vec4<f32>,
    // Stabilized orthographic light-space clip matrix for the optional
    // cached 1024^2 directional shadow map (WebGPU depth [0, 1]).
    light_clip_from_world: mat4x4<f32>,
    // x = shadows_enabled (0.0 or 1.0; 1.0 only in Realistic settled mode)
    // y = finish_detail (0.0 = Fast, 1.0 = Standard, 2.0 = Realistic)
    // z = specular_enabled (0.0 in Fast, 1.0 in Standard/Realistic)
    // w = shadow_texel_size (1.0 / 1024.0)
    render_params: vec4<f32>,
};

struct SurfaceFinish {
    // x = pattern (0 = none/legacy, 1 = solid, 2 = ceramic-tile, 3 = mosaic-linear,
    //              4 = granite-speckled, 5 = wood-plank)
    // y = module_x_m (> 0), z = module_y_m (> 0), w = grout_m (>= 0)
    params0: vec4<f32>,
    // xyz = grout_color_linear (linear RGB), w = rotation_rad
    params1: vec4<f32>,
    // x = roughness [0.04..1.0], y = seed (f32), z = has_secondary (0 or 1), w = floor_top_only (0 or 1)
    params2: vec4<f32>,
    // xyz = secondary_color_linear (linear RGB), w = reserved (0.0)
    params3: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(1) @binding(0) var base_color: texture_2d_array<f32>;
@group(1) @binding(1) var base_sampler: sampler;
@group(1) @binding(2) var<uniform> surface_finish: SurfaceFinish;

struct ShadowVertexIn {
    @location(0) position: vec3<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
};

@vertex
fn vs_shadow(v: ShadowVertexIn) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(v.m0, v.m1, v.m2, v.m3);
    let world = model * vec4<f32>(v.position, 1.0);
    return camera.light_clip_from_world * world;
}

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
    // Packed scalar PBR bytes (Unorm8x4):
    // mat_pbr = [metallic, roughness, reserved_0, flags / 255.0]
    // mat_emissive = [emissive_r, emissive_g, emissive_b, reserved_0]
    @location(13) mat_pbr: vec4<f32>,
    @location(14) mat_emissive: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) layer: i32,
    @location(4) @interpolate(flat) wrap: vec2<f32>,
    @location(5) world_pos: vec3<f32>,
    @location(6) mat_pbr: vec2<f32>,
    @location(7) mat_emissive: vec3<f32>,
    @location(8) @interpolate(flat) mat_flags: i32,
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
    out.world_pos = world.xyz;
    out.mat_pbr = v.mat_pbr.xy;
    out.mat_emissive = v.mat_emissive.rgb;
    out.mat_flags = i32(floor(v.mat_pbr.w * 255.0 + 0.5));
    return out;
}

// Trig-free deterministic 2D -> [0, 1) hash matching scene_texture.cc identically.
fn hash21(p_in: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p_in.x, p_in.y, p_in.x) * 0.1031);
    p3 += vec3<f32>(dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + vec3<f32>(33.33)));
    return fract((p3.x + p3.y) * p3.z);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let one_minus = clamp(1.0 - cos_theta, 0.0, 1.0);
    let m2 = one_minus * one_minus;
    let m5 = m2 * m2 * one_minus;
    return f0 + (vec3<f32>(1.0) - f0) * m5;
}

fn fresnel_schlick_roughness(cos_theta: f32, f0: vec3<f32>, roughness: f32) -> vec3<f32> {
    let one_minus = clamp(1.0 - cos_theta, 0.0, 1.0);
    let m2 = one_minus * one_minus;
    let m5 = m2 * m2 * one_minus;
    let f_max = max(vec3<f32>(1.0 - roughness), f0);
    return f0 + (f_max - f0) * m5;
}

fn eval_direct_ggx(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    radiance: vec3<f32>,
    albedo: vec3<f32>,
    f0: vec3<f32>,
    metallic: f32,
    a2: f32,
    ndotv: f32,
) -> vec3<f32> {
    let ndotl = max(dot(n, l), 0.0);
    let h_raw = v + l;
    let h_len = length(h_raw);
    if (ndotl <= 0.0 || h_len <= 1e-6) {
        return vec3<f32>(0.0);
    }
    let h = h_raw / h_len;
    let ndoth = max(dot(n, h), 0.0);
    let vdoth = max(dot(v, h), 0.0);
    let denom_d = ndoth * ndoth * (a2 - 1.0) + 1.0;
    let ndf = a2 / (PI * denom_d * denom_d);
    let vis_v = ndotl * sqrt(ndotv * ndotv * (1.0 - a2) + a2);
    let vis_l = ndotv * sqrt(ndotl * ndotl * (1.0 - a2) + a2);
    let vis = 0.5 / max(vis_v + vis_l, 1e-6);
    let f = fresnel_schlick(vdoth, f0);
    let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    let diffuse = kd * albedo * (1.0 / PI);
    let specular = f * (ndf * vis);
    return (diffuse + specular) * radiance * ndotl;
}

// Restrained analytic architectural studio hemisphere environment for specular
// reflections so polished conductors read crisp and bright instead of black,
// while rough surfaces smoothly settle toward the ambient studio hemisphere.
fn env_specular_radiance(
    r: vec3<f32>,
    n: vec3<f32>,
    roughness: f32,
    key_dir: vec3<f32>,
    fill_dir: vec3<f32>,
) -> vec3<f32> {
    let mixed = mix(r, n, roughness * roughness * 0.65);
    let m_len = length(mixed);
    let dir = select(n, mixed / max(m_len, 1e-6), m_len > 1e-6);
    let up = clamp(dir.y, -1.0, 1.0);
    let sharp_t = smoothstep(-0.35 - 0.55 * roughness, 0.45 + 0.45 * roughness, up);
    let ground = vec3<f32>(0.28, 0.25, 0.21);
    let sky = vec3<f32>(0.54, 0.60, 0.69);
    var env = mix(ground, sky, sharp_t);
    let horizon_band = exp(-abs(up) * mix(5.5, 1.4, roughness)) * (1.0 - 0.55 * roughness);
    env += vec3<f32>(0.26, 0.24, 0.21) * horizon_band;
    let kd = dot(dir, key_dir);
    if (kd > 0.0) {
        env += vec3<f32>(0.42, 0.40, 0.36) * pow(kd, mix(18.0, 2.0, roughness)) * (1.0 - 0.65 * roughness);
    }
    let fd = dot(dir, fill_dir);
    if (fd > 0.0) {
        env += vec3<f32>(0.18, 0.20, 0.24) * pow(fd, mix(10.0, 2.0, roughness)) * (1.0 - 0.65 * roughness);
    }
    return env;
}

// Evaluates explicit clean-room procedural surface finish patterns in
// surface-local metre UVs using precomputed screen-space derivatives (`uv_fw`)
// for alias-free grout/seams and distance attenuation.
// Returns `vec4(albedo_linear.rgb, roughness)`.
fn eval_surface_finish(
    base_linear: vec3<f32>,
    uv: vec2<f32>,
    uv_fw: vec2<f32>,
    pattern: i32,
    finish_detail: f32,
) -> vec4<f32> {
    let module_m = max(surface_finish.params0.yz, vec2<f32>(1e-3));
    let grout_m = max(surface_finish.params0.w, 0.0);
    let grout_linear = surface_finish.params1.xyz;
    let rot = surface_finish.params1.w;
    let base_rough = clamp(surface_finish.params2.x, 0.04, 1.0);
    let seed_f = surface_finish.params2.y;
    let has_secondary = surface_finish.params2.z > 0.5;
    let secondary_linear = surface_finish.params3.xyz;
    let fast_mode = finish_detail < 0.5;

    let c = cos(rot);
    let s = sin(rot);
    let p = vec2<f32>(c * uv.x - s * uv.y, s * uv.x + c * uv.y);
    let fw_x = max(abs(c) * uv_fw.x + abs(s) * uv_fw.y, 1e-5);
    let fw_y = max(abs(s) * uv_fw.x + abs(c) * uv_fw.y, 1e-5);

    if (pattern == 1) {
        // Solid colour finish with explicit roughness.
        return vec4<f32>(base_linear, base_rough);
    }
    if (pattern == 2) {
        // Ceramic tile grid with derivative-antialiased grout and subtle per-tile variation.
        let cell_coord = p / module_m;
        let cell_id = floor(cell_coord);
        let cell_uv = fract(cell_coord);
        let dist_x = min(cell_uv.x, 1.0 - cell_uv.x) * module_m.x;
        let dist_y = min(cell_uv.y, 1.0 - cell_uv.y) * module_m.y;
        let half_g = grout_m * 0.5;
        let fade_x = 1.0 - smoothstep(module_m.x * 0.25, module_m.x * 0.65, fw_x);
        let fade_y = 1.0 - smoothstep(module_m.y * 0.25, module_m.y * 0.65, fw_y);
        let aa_x = fw_x * 0.75;
        let aa_y = fw_y * 0.75;
        let gx = select(
            0.0,
            (1.0 - smoothstep(max(half_g - aa_x, 0.0), half_g + aa_x, dist_x)) * fade_x,
            grout_m > 0.0,
        );
        let gy = select(
            0.0,
            (1.0 - smoothstep(max(half_g - aa_y, 0.0), half_g + aa_y, dist_y)) * fade_y,
            grout_m > 0.0,
        );
        let grout_t = max(gx, gy);
        var tile_col = base_linear;
        if (!fast_mode) {
            let fade = min(fade_x, fade_y);
            let h = hash21(cell_id + vec2<f32>(seed_f * 0.137, seed_f * 0.293));
            tile_col = base_linear * (1.0 + (h - 0.5) * 0.055 * fade);
            if (has_secondary) {
                tile_col = mix(tile_col, secondary_linear, h * 0.18 * fade);
            }
        }
        return vec4<f32>(mix(tile_col, grout_linear, grout_t), mix(base_rough, 0.90, grout_t));
    }
    if (pattern == 3) {
        // Linear running-bond mosaic strips (e.g. subway/backsplash tile).
        let row = floor(p.y / module_m.y);
        let parity = row - 2.0 * floor(row * 0.5);
        let px = p.x + parity * 0.5 * module_m.x;
        let col = floor(px / module_m.x);
        let u = fract(px / module_m.x);
        let v = fract(p.y / module_m.y);
        let dist_x = min(u, 1.0 - u) * module_m.x;
        let dist_y = min(v, 1.0 - v) * module_m.y;
        let half_g = grout_m * 0.5;
        let fade_x = 1.0 - smoothstep(module_m.x * 0.25, module_m.x * 0.65, fw_x);
        let fade_y = 1.0 - smoothstep(module_m.y * 0.25, module_m.y * 0.65, fw_y);
        let aa_x = fw_x * 0.75;
        let aa_y = fw_y * 0.75;
        let gx = select(
            0.0,
            (1.0 - smoothstep(max(half_g - aa_x, 0.0), half_g + aa_x, dist_x)) * fade_x,
            grout_m > 0.0,
        );
        let gy = select(
            0.0,
            (1.0 - smoothstep(max(half_g - aa_y, 0.0), half_g + aa_y, dist_y)) * fade_y,
            grout_m > 0.0,
        );
        let grout_t = max(gx, gy);
        var strip_col = base_linear;
        if (!fast_mode) {
            let fade = min(fade_x, fade_y);
            let h = hash21(vec2<f32>(col, row) + vec2<f32>(seed_f * 0.193, seed_f * 0.419));
            strip_col = base_linear * (1.0 + (h - 0.5) * 0.09 * fade);
            if (has_secondary) {
                strip_col = mix(strip_col, secondary_linear, h * 0.35 * fade);
            }
        }
        return vec4<f32>(mix(strip_col, grout_linear, grout_t), mix(base_rough, 0.90, grout_t));
    }
    if (pattern == 4) {
        // Granite / mineral-speckled stone or concrete with Nyquist distance attenuation.
        let s1 = 1.0 / module_m;
        let c1 = floor(p * s1);
        let fade1 = 1.0 - smoothstep(0.20, 0.65, max(fw_x * s1.x, fw_y * s1.y));
        let h1 = hash21(c1 + vec2<f32>(seed_f * 0.173, seed_f * 0.311));
        let speckle1 = (h1 - 0.5) * 0.14 * fade1;
        if (fast_mode) {
            return vec4<f32>(base_linear * (1.0 + speckle1), base_rough);
        }
        let s2 = 3.2 / module_m;
        let c2 = floor(p * s2);
        let fade2 = 1.0 - smoothstep(0.20, 0.65, max(fw_x * s2.x, fw_y * s2.y));
        let h2 = hash21(c2 + vec2<f32>(seed_f * 0.521 + 11.3, seed_f * 0.733 + 5.7));
        let dark_fleck = step(0.86, h2) * fade2;
        let bright_fleck = step(0.92, fract(h2 * 7.13)) * fade2;
        var mineral = base_linear * (1.0 + speckle1);
        if (has_secondary) {
            mineral = mix(mineral, secondary_linear, smoothstep(0.35, 0.75, h1) * 0.35 * fade1);
        }
        let col = mix(mineral, mineral * 0.58, dark_fleck * 0.75) + vec3<f32>(0.08) * bright_fleck;
        let rough = clamp(base_rough + (dark_fleck - bright_fleck) * 0.12, 0.04, 1.0);
        return vec4<f32>(col, rough);
    }
    // Pattern 5: staggered timber planks with anisotropic grain and micro-bevel joints.
    let row = floor(p.y / module_m.y);
    let row_off = hash21(vec2<f32>(row, seed_f * 0.17 + 13.7)) * module_m.x;
    let px = p.x + row_off;
    let col = floor(px / module_m.x);
    let u = fract(px / module_m.x);
    let v = fract(p.y / module_m.y);
    let dist_x = min(u, 1.0 - u) * module_m.x;
    let dist_y = min(v, 1.0 - v) * module_m.y;
    let half_g = grout_m * 0.5;
    let fade_x = 1.0 - smoothstep(module_m.x * 0.25, module_m.x * 0.65, fw_x);
    let fade_y = 1.0 - smoothstep(module_m.y * 0.25, module_m.y * 0.65, fw_y);
    let aa_x = fw_x * 0.75;
    let aa_y = fw_y * 0.75;
    let gx = select(
        0.0,
        (1.0 - smoothstep(max(half_g - aa_x, 0.0), half_g + aa_x, dist_x)) * fade_x,
        grout_m > 0.0,
    );
    let gy = select(
        0.0,
        (1.0 - smoothstep(max(half_g - aa_y, 0.0), half_g + aa_y, dist_y)) * fade_y,
        grout_m > 0.0,
    );
    let seam = max(gy, gx * 0.85);
    var plank_col = base_linear;
    if (!fast_mode) {
        let plank_h = hash21(vec2<f32>(col, row) + vec2<f32>(seed_f * 0.37, seed_f * 0.71));
        let grain_fade = 1.0 - smoothstep(0.004, 0.020, fw_y);
        let grain = sin(p.y * (18.0 / max(module_m.y, 0.05)) + sin(p.x * 2.8 + plank_h * 6.2831853) * 1.8)
            * 0.024 * grain_fade;
        if (has_secondary) {
            plank_col = mix(plank_col, secondary_linear, plank_h * 0.42 * fade_y);
        }
        plank_col = plank_col * (1.0 + (plank_h - 0.5) * 0.08 * fade_y + grain);
    }
    return vec4<f32>(mix(plank_col, grout_linear, seam * 0.88), mix(base_rough, 0.85, seam));
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // Evaluate all implicit-derivative operations (`textureSample`, `fwidth`,
    // `textureSampleCompare`) in uniform control flow before any `discard` or
    // per-fragment branch (WGSL uniformity requirement).
    var uv = in.uv;
    let half_texel = 0.5 / vec2<f32>(textureDimensions(base_color));
    for (var i = 0u; i < 2u; i++) {
        if (in.wrap[i] == 1.0) { uv[i] = clamp(uv[i], half_texel[i], 1.0 - half_texel[i]); }
        if (in.wrap[i] == 2.0) { uv[i] = clamp(1.0 - abs((uv[i] - 2.0 * floor(uv[i] / 2.0)) - 1.0), half_texel[i], 1.0 - half_texel[i]); }
    }
    let texel = textureSample(base_color, base_sampler, uv, max(in.layer, 0));
    let uv_fw = fwidth(in.uv);

    let n_len = length(in.normal);
    var n = select(vec3<f32>(0.0, 1.0, 0.0), in.normal / max(n_len, 1e-6), n_len > 1e-6);
    if (!front) {
        n = -n;
    }
    let key_dir = normalize(vec3<f32>(0.58, 0.72, 0.38));
    let fill_dir = normalize(vec3<f32>(-0.32, 0.34, -0.88));
    let ndotl_key = max(dot(n, key_dir), 0.0);

    // Optional cached directional key-light shadow map (PCF 2x2 with
    // slope-scaled normal offset + depth bias). Evaluated in uniform control
    // flow and multiplied only when `shadows_enabled` is active (Realistic settled).
    let texel_step = camera.render_params.w;
    let normal_bias = 0.012 + 0.018 * (1.0 - ndotl_key);
    let shadow_clip = camera.light_clip_from_world * vec4<f32>(in.world_pos + n * normal_bias, 1.0);
    let shadow_uv = vec2<f32>(shadow_clip.x * 0.5 + 0.5, 0.5 - shadow_clip.y * 0.5);
    let depth_bias = max(0.0022 * (1.0 - ndotl_key), 0.0005);
    let shadow_depth = clamp(shadow_clip.z - depth_bias, 0.0, 1.0);
    let pcf_off = texel_step * 0.5;
    let s00 = textureSampleCompare(shadow_map, shadow_sampler, shadow_uv + vec2<f32>(-pcf_off, -pcf_off), shadow_depth);
    let s10 = textureSampleCompare(shadow_map, shadow_sampler, shadow_uv + vec2<f32>(pcf_off, -pcf_off), shadow_depth);
    let s01 = textureSampleCompare(shadow_map, shadow_sampler, shadow_uv + vec2<f32>(-pcf_off, pcf_off), shadow_depth);
    let s11 = textureSampleCompare(shadow_map, shadow_sampler, shadow_uv + vec2<f32>(pcf_off, pcf_off), shadow_depth);
    let in_shadow_bounds =
        shadow_uv.x > 0.002 && shadow_uv.x < 0.998 &&
        shadow_uv.y > 0.002 && shadow_uv.y < 0.998 &&
        shadow_clip.z > 0.0 && shadow_clip.z < 1.0;
    let raw_shadow = select(1.0, (s00 + s10 + s01 + s11) * 0.25, in_shadow_bounds);
    let key_shadow = select(1.0, raw_shadow, camera.render_params.x > 0.5);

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

    let finish_pattern = i32(floor(surface_finish.params0.x + 0.5));
    let floor_top_only = surface_finish.params2.w > 0.5;
    let apply_finish = finish_pattern > 0 && (!floor_top_only || n.y > 0.5);
    var use_pbr = (in.mat_flags & 1) != 0;
    var metallic = clamp(in.mat_pbr.x, 0.0, 1.0);
    var roughness = clamp(in.mat_pbr.y, 0.04, 1.0);
    var emissive = in.mat_emissive;

    if (apply_finish) {
        let fin = eval_surface_finish(linear, in.uv, uv_fw, finish_pattern, camera.render_params.y);
        linear = fin.rgb;
        roughness = fin.a;
        metallic = 0.0;
        emissive = vec3<f32>(0.0);
        use_pbr = true;
    } else if (finish_pattern == 0) {
        // Legacy procedural floor finish shading on upward floor slab surfaces
        // (layer == -2), preserved intact for rooms without explicit zones.
        if (in.layer == -2 && n.y > 0.95) {
            let p = in.world_pos.xz;
            let warmth = color.r - color.b;
            if (warmth > 0.10) {
                let plank_w = 0.18;
                let plank_l = 1.20;
                let row = floor(p.y / plank_w);
                let row_hash = fract(sin(row * 127.1) * 43758.5453);
                let px = p.x + row_hash * plank_l;
                let col = floor(px / plank_l);
                let plank_h = fract(sin(row * 127.1 + col * 311.7) * 43758.5453);
                let grain = sin(p.y * 95.0 + sin(p.x * 3.5 + plank_h * 6.2831853) * 1.6) * 0.018;
                let u_row = fract(p.y / plank_w);
                let edge_row = min(u_row, 1.0 - u_row);
                let seam_row = 1.0 - smoothstep(0.0, 0.032, edge_row);
                let u_col = fract(px / plank_l);
                let edge_col = min(u_col, 1.0 - u_col);
                let seam_col = 1.0 - smoothstep(0.0, 0.0055, edge_col);
                let seam = max(seam_row, seam_col * 0.75);
                let plank_factor = (1.0 + (plank_h - 0.5) * 0.09 + grain) * (1.0 - 0.11 * seam);
                linear *= plank_factor;
            } else {
                let tile_pitch = 0.45;
                let ti = floor(p / tile_pitch);
                let tu = fract(p / tile_pitch);
                let edge = min(min(tu.x, 1.0 - tu.x), min(tu.y, 1.0 - tu.y));
                let grout = 1.0 - smoothstep(0.0, 0.016, edge);
                let tile_h = fract(sin(dot(ti, vec2<f32>(127.1, 311.7))) * 43758.5453);
                let tile_factor = (1.0 + (tile_h - 0.5) * 0.045) * (1.0 - 0.13 * grout);
                linear *= tile_factor;
            }
        }
        // Crisp foamcore architectural cut-cap brightening on horizontal wall tops (layer == -3).
        if (in.layer == -3 && n.y > 0.95) {
            linear = mix(linear, vec3<f32>(0.96, 0.95, 0.93), 0.24) * 1.08;
        }
    }

    // Shared architectural lighting rig in linear RGB (+Y up):
    // 1. Warm oblique sun key (asymmetric XZ separates orthogonal wall faces)
    // 2. Cool daylight sky / warm ground bounce hemisphere fill
    // 3. Soft cool opposite fill so shadow-side corners stay sculpted
    // 4. Subtle floor-proximity grounding on vertical/underside surfaces near y = 0
    let world_y = in.world_pos.y;
    let hemi_t = n.y * 0.5 + 0.5;
    let hemi = mix(vec3<f32>(0.24, 0.21, 0.18), vec3<f32>(0.37, 0.41, 0.47), hemi_t);
    let ground_prox = 1.0 - smoothstep(0.0, 0.55, abs(world_y));
    let ground_ao = 1.0 - 0.14 * ground_prox * (1.0 - max(n.y, 0.0));
    let specular_enabled = camera.render_params.z > 0.5;

    if (use_pbr && specular_enabled) {
        let alpha = roughness * roughness;
        let a2 = alpha * alpha;
        let f0 = mix(vec3<f32>(0.04), linear, metallic);

        let view_vec = select(
            camera.camera_world_pos.xyz,
            camera.camera_world_pos.xyz - in.world_pos,
            camera.camera_world_pos.w > 0.5,
        );
        let v_len = length(view_vec);
        let v = select(vec3<f32>(0.0, 0.0, 1.0), view_vec / max(v_len, 1e-6), v_len > 1e-6);
        let ndotv = max(dot(n, v), 1e-4);

        let key_radiance = vec3<f32>(1.0, 0.95, 0.86) * (0.68 * PI);
        let fill_radiance = vec3<f32>(0.84, 0.91, 1.0) * (0.18 * PI);
        let direct_key = eval_direct_ggx(n, v, key_dir, key_radiance, linear, f0, metallic, a2, ndotv) * key_shadow;
        let direct_fill = eval_direct_ggx(n, v, fill_dir, fill_radiance, linear, f0, metallic, a2, ndotv);

        let f_env = fresnel_schlick_roughness(ndotv, f0, roughness);
        let kd_env = (vec3<f32>(1.0) - f_env) * (1.0 - metallic);
        let ambient_diff = kd_env * linear * hemi;
        let refl = reflect(-v, n);
        let env_spec = env_specular_radiance(refl, n, roughness, key_dir, fill_dir);
        let ambient_spec = f_env * env_spec * mix(1.0, 0.72, roughness * roughness);

        let lit = direct_key + direct_fill + (ambient_diff + ambient_spec) * ground_ao + emissive;
        linear = clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        let key = vec3<f32>(1.0, 0.95, 0.86) * (0.68 * ndotl_key * key_shadow);
        let fill = vec3<f32>(0.84, 0.91, 1.0) * (0.18 * max(dot(n, fill_dir), 0.0));
        let irradiance = (hemi + key + fill) * ground_ao;
        linear = clamp(linear * irradiance + emissive, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let srgb = select(1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055, linear * 12.92, linear <= vec3<f32>(0.0031308));
    return vec4<f32>(srgb, color.a);
}
