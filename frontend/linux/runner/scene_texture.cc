// Original native GPU texture experiment, ADR 0010 / issue 0078, P1.1 scalar
// PBR GGX, P1.2 cached directional shadow map, P1.3/P1.4 explicit procedural
// surface finishes, PERF-05 persistent VAOs/VBOs with geometric growth.
#include "scene_texture.h"
#include <epoxy/gl.h>
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <limits>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <utility>
#include <vector>

namespace {
using Clock = std::chrono::steady_clock;
constexpr int kShadowMapSize = 1024;
constexpr size_t kMaxInstanceFloats = 20000 * 29;

struct SurfaceFinish {
  // 0 = none/legacy, 1 = solid, 2 = ceramic-tile, 3 = mosaic-linear,
  // 4 = granite-speckled, 5 = wood-plank.
  int pattern = 0;
  std::array<float, 2> module_m{1.f, 1.f};
  float grout_m = 0.f;
  std::array<float, 3> grout_color{0.7f, 0.7f, 0.7f};
  bool has_secondary = false;
  std::array<float, 3> secondary_color{0.f, 0.f, 0.f};
  float rotation_rad = 0.f;
  float roughness = 0.78f;
  uint32_t seed = 0;
  bool floor_top_only = false;
  std::array<float, 3> uv_origin{0.f, 0.f, 0.f};
  std::array<float, 3> uv_u_axis{1.f, 0.f, 0.f};
  std::array<float, 3> uv_v_axis{0.f, 0.f, -1.f};

  bool operator==(const SurfaceFinish& o) const {
    return pattern == o.pattern && module_m == o.module_m &&
           grout_m == o.grout_m && grout_color == o.grout_color &&
           has_secondary == o.has_secondary &&
           secondary_color == o.secondary_color &&
           rotation_rad == o.rotation_rad && roughness == o.roughness &&
           seed == o.seed && floor_top_only == o.floor_top_only &&
           uv_origin == o.uv_origin && uv_u_axis == o.uv_u_axis &&
           uv_v_axis == o.uv_v_axis;
  }
  bool operator!=(const SurfaceFinish& o) const { return !(*this == o); }
};

float srgb_to_linear_channel(float c) {
  c = std::clamp(c, 0.f, 1.f);
  return c <= 0.04045f ? c / 12.92f : std::pow((c + 0.055f) / 1.055f, 2.4f);
}

void pack_finish_uniforms(const SurfaceFinish& f, float out[16]) {
  if (f.pattern == 0) {
    std::fill_n(out, 16, 0.f);
    return;
  }
  out[0] = static_cast<float>(f.pattern);
  out[1] = std::max(f.module_m[0], 1e-3f);
  out[2] = std::max(f.module_m[1], 1e-3f);
  out[3] = std::max(f.grout_m, 0.f);
  out[4] = srgb_to_linear_channel(f.grout_color[0]);
  out[5] = srgb_to_linear_channel(f.grout_color[1]);
  out[6] = srgb_to_linear_channel(f.grout_color[2]);
  out[7] = f.rotation_rad;
  out[8] = std::clamp(f.roughness, 0.04f, 1.f);
  out[9] = static_cast<float>(f.seed % 65536u);
  out[10] = f.has_secondary ? 1.f : 0.f;
  out[11] = f.floor_top_only ? 1.f : 0.f;
  out[12] = f.has_secondary ? srgb_to_linear_channel(f.secondary_color[0]) : 0.f;
  out[13] = f.has_secondary ? srgb_to_linear_channel(f.secondary_color[1]) : 0.f;
  out[14] = f.has_secondary ? srgb_to_linear_channel(f.secondary_color[2]) : 0.f;
  out[15] = 0.f;
}

uint64_t fnv1a_bytes(uint64_t h, const void* data, size_t len) {
  const auto* p = static_cast<const uint8_t*>(data);
  for (size_t i = 0; i < len; ++i) {
    h ^= static_cast<uint64_t>(p[i]);
    h *= 1099511628211ull;
  }
  return h;
}

struct Mesh {
  // CPU payload is immutable after publication. Only GL handles change on the
  // render thread, so shared snapshots can compare payloads without its lock.
  std::vector<float> vertices;
  GLuint buffer = 0;
  std::vector<float> coordinates;
  std::vector<uint8_t> rgba;
  std::vector<uint8_t> materials;
  SurfaceFinish finish;
  int width = 1, height = 1, layers = 1;
  GLuint uv_buffer = 0, image = 0;
  bool has_bounds = false;
  std::array<float, 3> bounds_low{0.f, 0.f, 0.f};
  std::array<float, 3> bounds_high{0.f, 0.f, 0.f};
  uint64_t geom_hash = 0;

  Mesh(std::vector<float> v = {}, GLuint b = 0)
      : vertices(std::move(v)), buffer(b) {
    recompute_bounds();
  }

  void recompute_bounds() {
    has_bounds = false;
    bounds_low = {std::numeric_limits<float>::infinity(),
                  std::numeric_limits<float>::infinity(),
                  std::numeric_limits<float>::infinity()};
    bounds_high = {-std::numeric_limits<float>::infinity(),
                   -std::numeric_limits<float>::infinity(),
                   -std::numeric_limits<float>::infinity()};
    for (size_t i = 0; i + 9 < vertices.size(); i += 10) {
      for (int k = 0; k < 3; ++k) {
        bounds_low[k] = std::min(bounds_low[k], vertices[i + k]);
        bounds_high[k] = std::max(bounds_high[k], vertices[i + k]);
      }
      has_bounds = true;
    }
    geom_hash = 14695981039346656037ull;
    if (!vertices.empty()) {
      geom_hash = fnv1a_bytes(geom_hash, vertices.data(),
                              vertices.size() * sizeof(float));
    }
  }
};

struct Group {
  std::string mesh;
  bool transparent = false;
  std::vector<float> instances;
  GLuint vao = 0, buffer = 0;
};

using GroupKey = std::pair<std::string, bool>;

// Persistent GPU VAO + dynamically-grown instance VBO retained across scene
// refreshes by (meshKey, transparent) (PERF-05).
struct PersistentGroupGl {
  GLuint vao = 0;
  GLuint vbo = 0;
  size_t capacity_floats = 0;
  GLuint bound_mesh_buffer = 0;
  GLuint bound_uv_buffer = 0;
  std::vector<float> last_uploaded;
};

constexpr std::array<float, 16> kIdentityMat4 = {
    1.f, 0.f, 0.f, 0.f, 0.f, 1.f, 0.f, 0.f,
    0.f, 0.f, 1.f, 0.f, 0.f, 0.f, 0.f, 1.f,
};

struct Renderer {
  std::mutex mutex;
  std::mutex camera_mutex;
  std::map<std::string, std::shared_ptr<Mesh>> meshes;
  uint64_t mesh_revision = 0;
  std::vector<Group> groups;
  std::map<GroupKey, PersistentGroupGl> group_gl;
  std::vector<PersistentGroupGl> retired_group_gl;
  std::array<float, 16> camera = kIdentityMat4;
  std::array<float, 16> light_clip_from_world = kIdentityMat4;
  GLuint program = 0, shadow_program = 0;
  GLuint texture = 0, framebuffer = 0, depth = 0;
  GLuint dummy_shadow_tex = 0, shadow_tex = 0, shadow_fbo = 0;
  int width = 800, height = 600, allocated_width = 0, allocated_height = 0;
  int requested_width = 800, requested_height = 600;
  bool shadows_enabled = false;
  int finish_detail = 1;
  bool specular_enabled = true;
  bool requested_shadows_enabled = false;
  int requested_finish_detail = 1;
  bool requested_specular_enabled = true;
  bool scene_dirty = true;
  bool shadow_dirty = true;
  bool has_shadow_casters = false;
  uint64_t shadow_caster_hash = 0;
  uint64_t rendered_shadow_hash = 0;
  uint64_t frames = 0, mesh_uploads = 0, instance_uploads = 0;
  uint64_t vao_allocations = 0, instance_subdata_updates = 0;
  uint64_t shadow_passes = 0;
  std::atomic<uint64_t> camera_updates{0};
  uint64_t scene_updates = 0, triangles = 0, draw_calls = 0;
  double render_us = 0;
  std::string driver, error;
  GdkGLContext* context = nullptr; // identity only, not an owning context reference
  bool diagnostic_readback = false;
  uint64_t diagnostic_pixels = 0;
  uint64_t orientation_top_red = 0, orientation_bottom_blue = 0;
};
std::mutex retired_mutex;
std::vector<Renderer*> retired;

void delete_group_gl(PersistentGroupGl& gl) {
  if (gl.vbo) glDeleteBuffers(1, &gl.vbo);
  if (gl.vao) glDeleteVertexArrays(1, &gl.vao);
  gl.vbo = gl.vao = 0;
  gl.capacity_floats = 0;
  gl.bound_mesh_buffer = gl.bound_uv_buffer = 0;
  gl.last_uploaded.clear();
}

void clear_gpu(Renderer* r) {
  for (auto& [_, mesh] : r->meshes) {
    auto& m = *mesh;
    if (m.buffer) glDeleteBuffers(1, &m.buffer);
    if (m.uv_buffer) glDeleteBuffers(1, &m.uv_buffer);
    if (m.image) glDeleteTextures(1, &m.image);
    m.buffer = m.uv_buffer = m.image = 0;
  }
  for (auto& g : r->groups) {
    if (g.buffer) glDeleteBuffers(1, &g.buffer);
    if (g.vao) glDeleteVertexArrays(1, &g.vao);
    g.buffer = g.vao = 0;
  }
  for (auto& [_, gl] : r->group_gl) delete_group_gl(gl);
  r->group_gl.clear();
  for (auto& gl : r->retired_group_gl) delete_group_gl(gl);
  r->retired_group_gl.clear();
  if (r->program) glDeleteProgram(r->program);
  if (r->shadow_program) glDeleteProgram(r->shadow_program);
  if (r->texture) glDeleteTextures(1, &r->texture);
  if (r->framebuffer) glDeleteFramebuffers(1, &r->framebuffer);
  if (r->depth) glDeleteRenderbuffers(1, &r->depth);
  if (r->dummy_shadow_tex) glDeleteTextures(1, &r->dummy_shadow_tex);
  if (r->shadow_tex) glDeleteTextures(1, &r->shadow_tex);
  if (r->shadow_fbo) glDeleteFramebuffers(1, &r->shadow_fbo);
  r->program = r->shadow_program = 0;
  r->texture = r->framebuffer = r->depth = 0;
  r->dummy_shadow_tex = r->shadow_tex = r->shadow_fbo = 0;
  r->allocated_width = 0;
  r->shadow_dirty = true;
  r->rendered_shadow_hash = 0;
}

GLuint shader(GLenum kind, const std::string& text, std::string& error) {
  GLuint s = glCreateShader(kind);
  const char* source = text.c_str();
  glShaderSource(s, 1, &source, nullptr);
  glCompileShader(s);
  GLint good = 0;
  glGetShaderiv(s, GL_COMPILE_STATUS, &good);
  if (!good) {
    char log[4096];
    GLsizei length = 0;
    glGetShaderInfoLog(s, sizeof(log), &length, log);
    error.assign(log, length);
    glDeleteShader(s);
    return 0;
  }
  return s;
}

// Computes a stabilized texel-snapped orthographic light-space matrix in GL
// clip Z [-1, 1], matching frontend/renderer/src/lib.rs
// compute_directional_shadow_matrix(..., true).
std::array<float, 16> compute_directional_shadow_matrix_gl(
    const std::array<float, 3>& low, const std::array<float, 3>& high) {
  auto norm = [](std::array<double, 3> v) -> std::array<double, 3> {
    const double len = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
    if (len > 1e-12) return {v[0] / len, v[1] / len, v[2] / len};
    return {0.0, 1.0, 0.0};
  };
  auto dot = [](const std::array<double, 3>& a, const std::array<double, 3>& b) {
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  };
  auto cross = [](const std::array<double, 3>& a,
                  const std::array<double, 3>& b) -> std::array<double, 3> {
    return {a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0]};
  };
  const auto l = norm({0.58, 0.72, 0.38});
  const auto right = norm(cross({0.0, 1.0, 0.0}, l));
  const auto up = norm(cross(l, right));
  const std::array<double, 3> center = {
      (static_cast<double>(low[0]) + static_cast<double>(high[0])) * 0.5,
      (static_cast<double>(low[1]) + static_cast<double>(high[1])) * 0.5,
      (static_cast<double>(low[2]) + static_cast<double>(high[2])) * 0.5,
  };
  const std::array<double, 3> half = {
      std::max(0.0, static_cast<double>(high[0]) - static_cast<double>(low[0])) * 0.5,
      std::max(0.0, static_cast<double>(high[1]) - static_cast<double>(low[1])) * 0.5,
      std::max(0.0, static_cast<double>(high[2]) - static_cast<double>(low[2])) * 0.5,
  };
  const double radius = std::clamp(
      std::sqrt(half[0] * half[0] + half[1] * half[1] + half[2] * half[2]) * 1.05,
      1.0, 200.0);
  const double cx = dot(center, right);
  const double cy = dot(center, up);
  const double cz = dot(center, l);
  const double texel_world = (2.0 * radius) / static_cast<double>(kShadowMapSize);
  const double snapped_cx = std::floor(cx / texel_world) * texel_world;
  const double snapped_cy = std::floor(cy / texel_world) * texel_world;
  const double inv_r = 1.0 / radius;
  const double d_max = cz + radius * 1.5;
  const double d_min = cz - radius * 1.5;
  const double inv_depth = 1.0 / (d_max - d_min);
  const double z_scale = -2.0 * inv_depth;
  const double z_bias = 2.0 * d_max * inv_depth - 1.0;
  return {
      static_cast<float>(right[0] * inv_r), static_cast<float>(up[0] * inv_r),
      static_cast<float>(l[0] * z_scale),   0.f,
      static_cast<float>(right[1] * inv_r), static_cast<float>(up[1] * inv_r),
      static_cast<float>(l[1] * z_scale),   0.f,
      static_cast<float>(right[2] * inv_r), static_cast<float>(up[2] * inv_r),
      static_cast<float>(l[2] * z_scale),   0.f,
      static_cast<float>(-snapped_cx * inv_r),
      static_cast<float>(-snapped_cy * inv_r),
      static_cast<float>(z_bias),
      1.f,
  };
}

void update_shadow_caster_state(Renderer* r) {
  uint64_t h = 14695981039346656037ull;
  std::array<float, 3> low = {std::numeric_limits<float>::infinity(),
                              std::numeric_limits<float>::infinity(),
                              std::numeric_limits<float>::infinity()};
  std::array<float, 3> high = {-std::numeric_limits<float>::infinity(),
                               -std::numeric_limits<float>::infinity(),
                               -std::numeric_limits<float>::infinity()};
  bool any = false;
  for (const auto& g : r->groups) {
    if (g.transparent || g.instances.empty()) continue;
    auto it = r->meshes.find(g.mesh);
    if (it == r->meshes.end()) continue;
    auto& m = *it->second;
    if (m.vertices.empty()) continue;
    if (!m.has_bounds) m.recompute_bounds();
    if (!m.has_bounds) continue;
    h = fnv1a_bytes(h, g.mesh.data(), g.mesh.size());
    h = fnv1a_bytes(h, &m.geom_hash, sizeof(m.geom_hash));
    const size_t count = g.instances.size() / 29;
    h = fnv1a_bytes(h, &count, sizeof(count));
    for (size_t idx = 0; idx < count; ++idx) {
      const float* mat = &g.instances[idx * 29];
      // Hash only the 4x4 transform matrix (ignoring tint/colour so selection
      // highlight changes never invalidate the cached shadow map).
      h = fnv1a_bytes(h, mat, 16 * sizeof(float));
      for (int c = 0; c < 8; ++c) {
        const float px = (c & 1) ? m.bounds_high[0] : m.bounds_low[0];
        const float py = (c & 2) ? m.bounds_high[1] : m.bounds_low[1];
        const float pz = (c & 4) ? m.bounds_high[2] : m.bounds_low[2];
        const float wx = mat[0] * px + mat[4] * py + mat[8] * pz + mat[12];
        const float wy = mat[1] * px + mat[5] * py + mat[9] * pz + mat[13];
        const float wz = mat[2] * px + mat[6] * py + mat[10] * pz + mat[14];
        low[0] = std::min(low[0], wx);
        low[1] = std::min(low[1], wy);
        low[2] = std::min(low[2], wz);
        high[0] = std::max(high[0], wx);
        high[1] = std::max(high[1], wy);
        high[2] = std::max(high[2], wz);
        any = true;
      }
    }
  }
  if (!any) {
    r->has_shadow_casters = false;
    r->shadow_dirty = false;
    r->shadow_caster_hash = 0;
    r->rendered_shadow_hash = 0;
    r->light_clip_from_world = kIdentityMat4;
  } else {
    r->light_clip_from_world = compute_directional_shadow_matrix_gl(low, high);
    if (!r->has_shadow_casters || h != r->rendered_shadow_hash) {
      r->shadow_dirty = true;
    }
    r->shadow_caster_hash = h;
    r->has_shadow_casters = true;
  }
}

// Derives camera world position (perspective: w=1) or unit world view
// direction toward the viewer (orthographic: w=0) from a column-major clip
// matrix, matching frontend/renderer/src/lib.rs camera_world_pos.
std::array<float, 4> camera_world_pos(const std::array<float, 16>& camera) {
  double a[4][5]{};
  for (int r = 0; r < 4; ++r) {
    for (int c = 0; c < 4; ++c) a[r][c] = static_cast<double>(camera[c * 4 + r]);
    a[r][4] = (r == 2) ? 1.0 : 0.0;
  }
  for (int col = 0; col < 4; ++col) {
    int pivot = col;
    double best = std::abs(a[col][col]);
    for (int r = col + 1; r < 4; ++r) {
      const double v = std::abs(a[r][col]);
      if (v > best) {
        best = v;
        pivot = r;
      }
    }
    if (!std::isfinite(best) || best <= 1e-18) return {0.f, 0.f, 1.f, 0.f};
    if (pivot != col) {
      for (int c = col; c < 5; ++c) std::swap(a[col][c], a[pivot][c]);
    }
    const double diag = a[col][col];
    for (int r = col + 1; r < 4; ++r) {
      const double factor = a[r][col] / diag;
      a[r][col] = 0.0;
      for (int c = col + 1; c < 5; ++c) a[r][c] -= factor * a[col][c];
    }
  }
  double x[4]{};
  for (int r = 3; r >= 0; --r) {
    double sum = a[r][4];
    for (int c = r + 1; c < 4; ++c) sum -= a[r][c] * x[c];
    x[r] = sum / a[r][r];
    if (!std::isfinite(x[r])) return {0.f, 0.f, 1.f, 0.f};
  }
  const double max_xyz = std::max({std::abs(x[0]), std::abs(x[1]), std::abs(x[2])});
  if (std::abs(x[3]) > 1e-6 * std::max(max_xyz, 1.0)) {
    const float px = static_cast<float>(x[0] / x[3]);
    const float py = static_cast<float>(x[1] / x[3]);
    const float pz = static_cast<float>(x[2] / x[3]);
    if (std::isfinite(px) && std::isfinite(py) && std::isfinite(pz)) {
      return {px, py, pz, 1.f};
    }
  } else {
    const double dx = -x[0], dy = -x[1], dz = -x[2];
    const double len = std::sqrt(dx * dx + dy * dy + dz * dz);
    if (std::isfinite(len) && len > 1e-12) {
      return {static_cast<float>(dx / len), static_cast<float>(dy / len),
              static_cast<float>(dz / len), 0.f};
    }
  }
  return {0.f, 0.f, 1.f, 0.f};
}

constexpr const char* kMainVertexSource = R"(
in vec3 aPosition; in vec3 aNormal; in vec4 aColor;
in vec3 aUvLayer; in vec2 aWrap;
in vec4 aMatPbr; in vec4 aMatEmissive;
out vec2 vUv; flat out int vLayer; flat out vec2 vWrap;
out vec2 vMatPbr; out vec3 vMatEmissive; flat out int vMatFlags;
in vec4 iM0; in vec4 iM1; in vec4 iM2; in vec4 iM3;
in vec3 iN0; in vec3 iN1; in vec3 iN2; in vec4 iColor;
uniform mat4 uCamera; out vec3 vNormal; out vec4 vColor; out vec3 vWorldPos;
// OpenGL framebuffer rows are bottom-origin; Flutter samples this external
// texture with top-origin presentation. Reflect clip Y, not world/camera data.
void main(){
  mat4 m=mat4(iM0,iM1,iM2,iM3);
  vec4 world=m*vec4(aPosition,1.0);
  gl_Position=uCamera*world;
  gl_Position.y=-gl_Position.y;
  vNormal=mat3(iN0,iN1,iN2)*aNormal;
  vColor=aColor*iColor;
  vUv=aUvLayer.xy;
  vLayer=int(aUvLayer.z);
  vWrap=aWrap;
  vWorldPos=world.xyz;
  vMatPbr=aMatPbr.xy;
  vMatEmissive=aMatEmissive.rgb;
  vMatFlags=int(floor(aMatPbr.w*255.0+0.5));
}
)";

constexpr const char* kMainFragmentSource = R"(
const float PI=3.14159265;
in vec3 vNormal; in vec4 vColor; in vec3 vWorldPos; out vec4 color;
in vec2 vUv; flat in int vLayer; flat in vec2 vWrap;
in vec2 vMatPbr; in vec3 vMatEmissive; flat in int vMatFlags;
uniform highp sampler2DArray uBaseColor;
uniform highp sampler2DShadow uShadowMap;
uniform vec4 uCameraWorldPos;
uniform mat4 uLightClipFromWorld;
uniform vec4 uRenderParams;
uniform vec4 uFinish0;
uniform vec4 uFinish1;
uniform vec4 uFinish2;
uniform vec4 uFinish3;
float hash21(vec2 pIn){
  vec3 p3=fract(vec3(pIn.x,pIn.y,pIn.x)*0.1031);
  p3+=vec3(dot(p3,vec3(p3.y,p3.z,p3.x)+vec3(33.33)));
  return fract((p3.x+p3.y)*p3.z);
}
vec3 fresnelSchlick(float cosTheta,vec3 f0){
  float oneMinus=clamp(1.0-cosTheta,0.0,1.0);
  float m2=oneMinus*oneMinus;
  float m5=m2*m2*oneMinus;
  return f0+(vec3(1.0)-f0)*m5;
}
vec3 fresnelSchlickRoughness(float cosTheta,vec3 f0,float roughness){
  float oneMinus=clamp(1.0-cosTheta,0.0,1.0);
  float m2=oneMinus*oneMinus;
  float m5=m2*m2*oneMinus;
  vec3 fMax=max(vec3(1.0-roughness),f0);
  return f0+(fMax-f0)*m5;
}
vec3 evalDirectGgx(vec3 n,vec3 v,vec3 l,vec3 radiance,vec3 albedo,vec3 f0,float metallic,float a2,float ndotv){
  float ndotl=max(dot(n,l),0.0);
  vec3 hRaw=v+l;
  float hLen=length(hRaw);
  if(ndotl<=0.0||hLen<=1e-6)return vec3(0.0);
  vec3 h=hRaw/hLen;
  float ndoth=max(dot(n,h),0.0);
  float vdoth=max(dot(v,h),0.0);
  float denomD=ndoth*ndoth*(a2-1.0)+1.0;
  float ndf=a2/(PI*denomD*denomD);
  float visV=ndotl*sqrt(ndotv*ndotv*(1.0-a2)+a2);
  float visL=ndotv*sqrt(ndotl*ndotl*(1.0-a2)+a2);
  float vis=0.5/max(visV+visL,1e-6);
  vec3 f=fresnelSchlick(vdoth,f0);
  vec3 kd=(vec3(1.0)-f)*(1.0-metallic);
  vec3 diffuse=kd*albedo*(1.0/PI);
  vec3 specular=f*(ndf*vis);
  return (diffuse+specular)*radiance*ndotl;
}
vec3 envSpecularRadiance(vec3 r,vec3 n,float roughness,vec3 keyDir,vec3 fillDir){
  vec3 mixed=mix(r,n,roughness*roughness*0.65);
  float mLen=length(mixed);
  vec3 dir=mLen>1e-6?(mixed/mLen):n;
  float up=clamp(dir.y,-1.0,1.0);
  float sharpT=smoothstep(-0.35-0.55*roughness,0.45+0.45*roughness,up);
  vec3 ground=vec3(0.28,0.25,0.21);
  vec3 sky=vec3(0.54,0.60,0.69);
  vec3 env=mix(ground,sky,sharpT);
  float horizonBand=exp(-abs(up)*mix(5.5,1.4,roughness))*(1.0-0.55*roughness);
  env+=vec3(0.26,0.24,0.21)*horizonBand;
  float kd=dot(dir,keyDir);
  if(kd>0.0)env+=vec3(0.42,0.40,0.36)*pow(kd,mix(18.0,2.0,roughness))*(1.0-0.65*roughness);
  float fd=dot(dir,fillDir);
  if(fd>0.0)env+=vec3(0.18,0.20,0.24)*pow(fd,mix(10.0,2.0,roughness))*(1.0-0.65*roughness);
  return env;
}
vec4 evalSurfaceFinish(vec3 baseLinear,vec2 uvIn,vec2 uvFw,int pattern,float finishDetail){
  vec2 moduleM=max(uFinish0.yz,vec2(1e-3));
  float groutM=max(uFinish0.w,0.0);
  vec3 groutLinear=uFinish1.xyz;
  float rot=uFinish1.w;
  float baseRough=clamp(uFinish2.x,0.04,1.0);
  float seedF=uFinish2.y;
  bool hasSecondary=uFinish2.z>0.5;
  vec3 secondaryLinear=uFinish3.xyz;
  bool fastMode=finishDetail<0.5;
  float c=cos(rot);
  float s=sin(rot);
  vec2 p=vec2(c*uvIn.x-s*uvIn.y,s*uvIn.x+c*uvIn.y);
  float fwX=max(abs(c)*uvFw.x+abs(s)*uvFw.y,1e-5);
  float fwY=max(abs(s)*uvFw.x+abs(c)*uvFw.y,1e-5);
  if(pattern==1){
    return vec4(baseLinear,baseRough);
  }
  if(pattern==2){
    vec2 cellCoord=p/moduleM;
    vec2 cellId=floor(cellCoord);
    vec2 cellUv=fract(cellCoord);
    float distX=min(cellUv.x,1.0-cellUv.x)*moduleM.x;
    float distY=min(cellUv.y,1.0-cellUv.y)*moduleM.y;
    float halfG=groutM*0.5;
    float fadeX=1.0-smoothstep(moduleM.x*0.25,moduleM.x*0.65,fwX);
    float fadeY=1.0-smoothstep(moduleM.y*0.25,moduleM.y*0.65,fwY);
    float aaX=fwX*0.75;
    float aaY=fwY*0.75;
    float gx=groutM>0.0?(1.0-smoothstep(max(halfG-aaX,0.0),halfG+aaX,distX))*fadeX:0.0;
    float gy=groutM>0.0?(1.0-smoothstep(max(halfG-aaY,0.0),halfG+aaY,distY))*fadeY:0.0;
    float groutT=max(gx,gy);
    vec3 tileCol=baseLinear;
    if(!fastMode){
      float fade=min(fadeX,fadeY);
      float h=hash21(cellId+vec2(seedF*0.137,seedF*0.293));
      tileCol=baseLinear*(1.0+(h-0.5)*0.055*fade);
      if(hasSecondary)tileCol=mix(tileCol,secondaryLinear,h*0.18*fade);
    }
    return vec4(mix(tileCol,groutLinear,groutT),mix(baseRough,0.90,groutT));
  }
  if(pattern==3){
    float row=floor(p.y/moduleM.y);
    float parity=row-2.0*floor(row*0.5);
    float px=p.x+parity*0.5*moduleM.x;
    float col=floor(px/moduleM.x);
    float u=fract(px/moduleM.x);
    float v=fract(p.y/moduleM.y);
    float distX=min(u,1.0-u)*moduleM.x;
    float distY=min(v,1.0-v)*moduleM.y;
    float halfG=groutM*0.5;
    float fadeX=1.0-smoothstep(moduleM.x*0.25,moduleM.x*0.65,fwX);
    float fadeY=1.0-smoothstep(moduleM.y*0.25,moduleM.y*0.65,fwY);
    float aaX=fwX*0.75;
    float aaY=fwY*0.75;
    float gx=groutM>0.0?(1.0-smoothstep(max(halfG-aaX,0.0),halfG+aaX,distX))*fadeX:0.0;
    float gy=groutM>0.0?(1.0-smoothstep(max(halfG-aaY,0.0),halfG+aaY,distY))*fadeY:0.0;
    float groutT=max(gx,gy);
    vec3 stripCol=baseLinear;
    if(!fastMode){
      float fade=min(fadeX,fadeY);
      float h=hash21(vec2(col,row)+vec2(seedF*0.193,seedF*0.419));
      stripCol=baseLinear*(1.0+(h-0.5)*0.09*fade);
      if(hasSecondary)stripCol=mix(stripCol,secondaryLinear,h*0.35*fade);
    }
    return vec4(mix(stripCol,groutLinear,groutT),mix(baseRough,0.90,groutT));
  }
  if(pattern==4){
    vec2 s1=1.0/moduleM;
    vec2 c1=floor(p*s1);
    float fade1=1.0-smoothstep(0.20,0.65,max(fwX*s1.x,fwY*s1.y));
    float h1=hash21(c1+vec2(seedF*0.173,seedF*0.311));
    float speckle1=(h1-0.5)*0.14*fade1;
    if(fastMode)return vec4(baseLinear*(1.0+speckle1),baseRough);
    vec2 s2=3.2/moduleM;
    vec2 c2=floor(p*s2);
    float fade2=1.0-smoothstep(0.20,0.65,max(fwX*s2.x,fwY*s2.y));
    float h2=hash21(c2+vec2(seedF*0.521+11.3,seedF*0.733+5.7));
    float darkFleck=step(0.86,h2)*fade2;
    float brightFleck=step(0.92,fract(h2*7.13))*fade2;
    vec3 mineral=baseLinear*(1.0+speckle1);
    if(hasSecondary)mineral=mix(mineral,secondaryLinear,smoothstep(0.35,0.75,h1)*0.35*fade1);
    vec3 col=mix(mineral,mineral*0.58,darkFleck*0.75)+vec3(0.08)*brightFleck;
    float rough=clamp(baseRough+(darkFleck-brightFleck)*0.12,0.04,1.0);
    return vec4(col,rough);
  }
  float row=floor(p.y/moduleM.y);
  float rowOff=hash21(vec2(row,seedF*0.17+13.7))*moduleM.x;
  float px=p.x+rowOff;
  float col=floor(px/moduleM.x);
  float u=fract(px/moduleM.x);
  float v=fract(p.y/moduleM.y);
  float distX=min(u,1.0-u)*moduleM.x;
  float distY=min(v,1.0-v)*moduleM.y;
  float halfG=groutM*0.5;
  float fadeX=1.0-smoothstep(moduleM.x*0.25,moduleM.x*0.65,fwX);
  float fadeY=1.0-smoothstep(moduleM.y*0.25,moduleM.y*0.65,fwY);
  float aaX=fwX*0.75;
  float aaY=fwY*0.75;
  float gx=groutM>0.0?(1.0-smoothstep(max(halfG-aaX,0.0),halfG+aaX,distX))*fadeX:0.0;
  float gy=groutM>0.0?(1.0-smoothstep(max(halfG-aaY,0.0),halfG+aaY,distY))*fadeY:0.0;
  float seam=max(gy,gx*0.85);
  vec3 plankCol=baseLinear;
  if(!fastMode){
    float plankH=hash21(vec2(col,row)+vec2(seedF*0.37,seedF*0.71));
    float grainFade=1.0-smoothstep(0.004,0.020,fwY);
    float grain=sin(p.y*(18.0/max(moduleM.y,0.05))+sin(p.x*2.8+plankH*6.2831853)*1.8)*0.024*grainFade;
    if(hasSecondary)plankCol=mix(plankCol,secondaryLinear,plankH*0.42*fadeY);
    plankCol=plankCol*(1.0+(plankH-0.5)*0.08*fadeY+grain);
  }
  return vec4(mix(plankCol,groutLinear,seam*0.88),mix(baseRough,0.85,seam));
}
void main(){
  vec2 uv=vUv;
  vec2 halfTexel=0.5/vec2(textureSize(uBaseColor,0).xy);
  for(int i=0;i<2;i++){
    if(vWrap[i]==1.0)uv[i]=clamp(uv[i],halfTexel[i],1.0-halfTexel[i]);
    if(vWrap[i]==2.0)uv[i]=clamp(1.0-abs(mod(uv[i],2.0)-1.0),halfTexel[i],1.0-halfTexel[i]);
  }
  vec4 texel=texture(uBaseColor,vec3(uv,float(max(vLayer,0))));
  vec2 uvFw=fwidth(vUv);
  float nLen=length(vNormal);
  vec3 n=nLen>1e-6?(vNormal/nLen):vec3(0.0,1.0,0.0);
  if(!gl_FrontFacing)n=-n;
  vec3 keyDir=normalize(vec3(0.58,0.72,0.38));
  vec3 fillDir=normalize(vec3(-0.32,0.34,-0.88));
  float ndotlKey=max(dot(n,keyDir),0.0);
  float texelStep=uRenderParams.w;
  float normalBias=0.012+0.018*(1.0-ndotlKey);
  vec4 shadowClip=uLightClipFromWorld*vec4(vWorldPos+n*normalBias,1.0);
  vec3 shadowProj=shadowClip.xyz*0.5+0.5;
  float depthBias=max(0.0022*(1.0-ndotlKey),0.0005);
  float shadowDepth=clamp(shadowProj.z-depthBias,0.0,1.0);
  float pcfOff=texelStep*0.5;
  float s00=texture(uShadowMap,vec3(shadowProj.xy+vec2(-pcfOff,-pcfOff),shadowDepth));
  float s10=texture(uShadowMap,vec3(shadowProj.xy+vec2(pcfOff,-pcfOff),shadowDepth));
  float s01=texture(uShadowMap,vec3(shadowProj.xy+vec2(-pcfOff,pcfOff),shadowDepth));
  float s11=texture(uShadowMap,vec3(shadowProj.xy+vec2(pcfOff,pcfOff),shadowDepth));
  bool inShadowBounds=shadowProj.x>0.002&&shadowProj.x<0.998&&shadowProj.y>0.002&&shadowProj.y<0.998&&shadowProj.z>0.0&&shadowProj.z<1.0;
  float rawShadow=inShadowBounds?(s00+s10+s01+s11)*0.25:1.0;
  float keyShadow=uRenderParams.x>0.5?rawShadow:1.0;
  vec4 base=vColor;
  // Decode display colours once; sRGB texture sampling already returns linear RGB.
  vec3 linear=mix(pow((base.rgb+0.055)/1.055,vec3(2.4)),base.rgb/12.92,lessThanEqual(base.rgb,vec3(0.04045)));
  if(vLayer>=0){linear*=texel.rgb;base.a*=texel.a;}
  if(base.a<0.01)discard;
  int finishPattern=int(floor(uFinish0.x+0.5));
  bool floorTopOnly=uFinish2.w>0.5;
  bool applyFinish=finishPattern>0&&(!floorTopOnly||n.y>0.5);
  bool usePbr=(vMatFlags&1)!=0;
  float metallic=clamp(vMatPbr.x,0.0,1.0);
  float roughness=clamp(vMatPbr.y,0.04,1.0);
  vec3 emissive=vMatEmissive;
  if(applyFinish){
    vec4 fin=evalSurfaceFinish(linear,vUv,uvFw,finishPattern,uRenderParams.y);
    linear=fin.rgb;
    roughness=fin.a;
    metallic=0.0;
    emissive=vec3(0.0);
    usePbr=true;
  }else if(finishPattern==0){
    // Procedural floor finish shading on upward floor slab surfaces (vLayer == -2),
    // matching scene.wgsl across WebGPU/Metal and Linux OpenGL.
    if(vLayer==-2&&n.y>0.95){
      vec2 p=vWorldPos.xz;
      float warmth=base.r-base.b;
      if(warmth>0.10){
        float plankW=0.18;float plankL=1.20;
        float row=floor(p.y/plankW);
        float rowHash=fract(sin(row*127.1)*43758.5453);
        float px=p.x+rowHash*plankL;
        float col=floor(px/plankL);
        float plankH=fract(sin(row*127.1+col*311.7)*43758.5453);
        float grain=sin(p.y*95.0+sin(p.x*3.5+plankH*6.2831853)*1.6)*0.018;
        float uRow=fract(p.y/plankW);
        float edgeRow=min(uRow,1.0-uRow);
        float seamRow=1.0-smoothstep(0.0,0.032,edgeRow);
        float uCol=fract(px/plankL);
        float edgeCol=min(uCol,1.0-uCol);
        float seamCol=1.0-smoothstep(0.0,0.0055,edgeCol);
        float seam=max(seamRow,seamCol*0.75);
        float plankFactor=(1.0+(plankH-0.5)*0.09+grain)*(1.0-0.11*seam);
        linear*=plankFactor;
      }else{
        float tilePitch=0.45;
        vec2 ti=floor(p/tilePitch);
        vec2 tu=fract(p/tilePitch);
        float edge=min(min(tu.x,1.0-tu.x),min(tu.y,1.0-tu.y));
        float grout=1.0-smoothstep(0.0,0.016,edge);
        float tileH=fract(sin(dot(ti,vec2(127.1,311.7)))*43758.5453);
        float tileFactor=(1.0+(tileH-0.5)*0.045)*(1.0-0.13*grout);
        linear*=tileFactor;
      }
    }
    // Crisp foamcore architectural cut-cap brightening on horizontal wall tops (vLayer == -3).
    if(vLayer==-3&&n.y>0.95){
      linear=mix(linear,vec3(0.96,0.95,0.93),0.24)*1.08;
    }
  }
  // Shared architectural lighting rig in linear RGB (+Y up), matching scene.wgsl.
  float hemiT=n.y*0.5+0.5;
  vec3 hemi=mix(vec3(0.24,0.21,0.18),vec3(0.37,0.41,0.47),hemiT);
  float groundProx=1.0-smoothstep(0.0,0.55,abs(vWorldPos.y));
  float groundAo=1.0-0.14*groundProx*(1.0-max(n.y,0.0));
  bool specularEnabled=uRenderParams.z>0.5;
  if(usePbr&&specularEnabled){
    float alpha=roughness*roughness;
    float a2=alpha*alpha;
    vec3 f0=mix(vec3(0.04),linear,metallic);
    vec3 viewVec=uCameraWorldPos.w>0.5?(uCameraWorldPos.xyz-vWorldPos):uCameraWorldPos.xyz;
    float vLen=length(viewVec);
    vec3 v=vLen>1e-6?(viewVec/vLen):vec3(0.0,0.0,1.0);
    float ndotv=max(dot(n,v),1e-4);
    vec3 keyRadiance=vec3(1.0,0.95,0.86)*(0.68*PI);
    vec3 fillRadiance=vec3(0.84,0.91,1.0)*(0.18*PI);
    vec3 directKey=evalDirectGgx(n,v,keyDir,keyRadiance,linear,f0,metallic,a2,ndotv)*keyShadow;
    vec3 directFill=evalDirectGgx(n,v,fillDir,fillRadiance,linear,f0,metallic,a2,ndotv);
    vec3 fEnv=fresnelSchlickRoughness(ndotv,f0,roughness);
    vec3 kdEnv=(vec3(1.0)-fEnv)*(1.0-metallic);
    vec3 ambientDiff=kdEnv*linear*hemi;
    vec3 refl=reflect(-v,n);
    vec3 envSpec=envSpecularRadiance(refl,n,roughness,keyDir,fillDir);
    vec3 ambientSpec=fEnv*envSpec*mix(1.0,0.72,roughness*roughness);
    vec3 lit=directKey+directFill+(ambientDiff+ambientSpec)*groundAo+emissive;
    linear=clamp(lit,vec3(0.0),vec3(1.0));
  }else{
    vec3 key=vec3(1.0,0.95,0.86)*(0.68*ndotlKey*keyShadow);
    vec3 fill=vec3(0.84,0.91,1.0)*(0.18*max(dot(n,fillDir),0.0));
    linear=clamp(linear*((hemi+key+fill)*groundAo)+emissive,vec3(0.0),vec3(1.0));
  }
  color=vec4(mix(1.055*pow(linear,vec3(1.0/2.4))-0.055,linear*12.92,lessThanEqual(linear,vec3(0.0031308))),base.a);
}
)";

constexpr const char* kShadowVertexSource = R"(
in vec3 aPosition;
in vec4 iM0; in vec4 iM1; in vec4 iM2; in vec4 iM3;
uniform mat4 uLightClipFromWorld;
void main(){
  mat4 m=mat4(iM0,iM1,iM2,iM3);
  vec4 world=m*vec4(aPosition,1.0);
  gl_Position=uLightClipFromWorld*world;
}
)";

constexpr const char* kShadowFragmentSource = R"(
void main(){}
)";

GLuint create_shadow_depth_texture(int size) {
  GLuint tex = 0;
  glGenTextures(1, &tex);
  glBindTexture(GL_TEXTURE_2D, tex);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_COMPARE_MODE, GL_COMPARE_REF_TO_TEXTURE);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_COMPARE_FUNC, GL_LEQUAL);
  glTexImage2D(GL_TEXTURE_2D, 0, GL_DEPTH_COMPONENT24, size, size, 0,
               GL_DEPTH_COMPONENT, GL_UNSIGNED_INT, nullptr);
  return tex;
}

bool initialize(Renderer* r) {
  const std::string prelude =
      epoxy_is_desktop_gl() ? "#version 150\n"
                            : "#version 300 es\nprecision highp float;\n";
  GLuint vertex = shader(GL_VERTEX_SHADER, prelude + kMainVertexSource, r->error);
  GLuint fragment =
      shader(GL_FRAGMENT_SHADER, prelude + kMainFragmentSource, r->error);
  if (!vertex || !fragment) {
    if (vertex) glDeleteShader(vertex);
    if (fragment) glDeleteShader(fragment);
    return false;
  }
  r->program = glCreateProgram();
  glAttachShader(r->program, vertex);
  glAttachShader(r->program, fragment);
  const char* attrs[] = {"aPosition",    "aNormal",  "aColor",  "iM0",
                         "iM1",          "iM2",      "iM3",     "iN0",
                         "iN1",          "iN2",      "iColor",  "aUvLayer",
                         "aWrap",        "aMatPbr",  "aMatEmissive"};
  for (GLuint i = 0; i < 15; i++) glBindAttribLocation(r->program, i, attrs[i]);
  glLinkProgram(r->program);
  glDeleteShader(vertex);
  glDeleteShader(fragment);
  GLint good = 0;
  glGetProgramiv(r->program, GL_LINK_STATUS, &good);
  if (!good) {
    char log[4096];
    GLsizei length = 0;
    glGetProgramInfoLog(r->program, sizeof(log), &length, log);
    r->error.assign(log, length);
    glDeleteProgram(r->program);
    r->program = 0;
    return false;
  }

  GLuint s_vert = shader(GL_VERTEX_SHADER, prelude + kShadowVertexSource, r->error);
  GLuint s_frag =
      shader(GL_FRAGMENT_SHADER, prelude + kShadowFragmentSource, r->error);
  if (!s_vert || !s_frag) {
    if (s_vert) glDeleteShader(s_vert);
    if (s_frag) glDeleteShader(s_frag);
    glDeleteProgram(r->program);
    r->program = 0;
    return false;
  }
  r->shadow_program = glCreateProgram();
  glAttachShader(r->shadow_program, s_vert);
  glAttachShader(r->shadow_program, s_frag);
  glBindAttribLocation(r->shadow_program, 0, "aPosition");
  glBindAttribLocation(r->shadow_program, 3, "iM0");
  glBindAttribLocation(r->shadow_program, 4, "iM1");
  glBindAttribLocation(r->shadow_program, 5, "iM2");
  glBindAttribLocation(r->shadow_program, 6, "iM3");
  glLinkProgram(r->shadow_program);
  glDeleteShader(s_vert);
  glDeleteShader(s_frag);
  glGetProgramiv(r->shadow_program, GL_LINK_STATUS, &good);
  if (!good) {
    char log[4096];
    GLsizei length = 0;
    glGetProgramInfoLog(r->shadow_program, sizeof(log), &length, log);
    r->error.assign(log, length);
    glDeleteProgram(r->shadow_program);
    glDeleteProgram(r->program);
    r->shadow_program = r->program = 0;
    return false;
  }

  // Allocate and clear a 1x1 depth=1.0 dummy shadow texture so unit 1 always
  // binds a complete sampler2DShadow when shadows are disabled (Fast/Standard).
  glActiveTexture(GL_TEXTURE1);
  r->dummy_shadow_tex = create_shadow_depth_texture(1);
  GLuint tmp_fbo = 0;
  glGenFramebuffers(1, &tmp_fbo);
  glBindFramebuffer(GL_FRAMEBUFFER, tmp_fbo);
  glFramebufferTexture2D(GL_FRAMEBUFFER, GL_DEPTH_ATTACHMENT, GL_TEXTURE_2D,
                         r->dummy_shadow_tex, 0);
  const GLenum none = GL_NONE;
  glDrawBuffers(1, &none);
  glReadBuffer(GL_NONE);
  glViewport(0, 0, 1, 1);
  glDepthMask(GL_TRUE);
  glClearDepthf(1.f);
  glClear(GL_DEPTH_BUFFER_BIT);
  glDeleteFramebuffers(1, &tmp_fbo);

  const auto* driver = glGetString(GL_RENDERER);
  r->driver = driver ? reinterpret_cast<const char*>(driver) : "unknown";
  return true;
}

bool ensure_shadow_map(Renderer* r) {
  if (r->shadow_fbo && r->shadow_tex) return true;
  glActiveTexture(GL_TEXTURE1);
  r->shadow_tex = create_shadow_depth_texture(kShadowMapSize);
  glGenFramebuffers(1, &r->shadow_fbo);
  glBindFramebuffer(GL_FRAMEBUFFER, r->shadow_fbo);
  glFramebufferTexture2D(GL_FRAMEBUFFER, GL_DEPTH_ATTACHMENT, GL_TEXTURE_2D,
                         r->shadow_tex, 0);
  const GLenum none = GL_NONE;
  glDrawBuffers(1, &none);
  glReadBuffer(GL_NONE);
  if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
    glDeleteFramebuffers(1, &r->shadow_fbo);
    glDeleteTextures(1, &r->shadow_tex);
    r->shadow_fbo = r->shadow_tex = 0;
    return false;
  }
  return true;
}

void bind_persistent_vao_attributes(GLuint vao, const Mesh& m, GLuint instance_vbo) {
  glBindVertexArray(vao);
  glBindBuffer(GL_ARRAY_BUFFER, m.buffer);
  for (GLuint i = 0; i < 3; i++) {
    glEnableVertexAttribArray(i);
    glVertexAttribPointer(i, i == 2 ? 4 : 3, GL_FLOAT, GL_FALSE,
                          10 * sizeof(float),
                          reinterpret_cast<void*>((i == 0 ? 0 : i == 1 ? 3 : 6) *
                                                  sizeof(float)));
  }
  glBindBuffer(GL_ARRAY_BUFFER, m.uv_buffer);
  glEnableVertexAttribArray(11);
  glVertexAttribPointer(11, 3, GL_FLOAT, GL_FALSE, 28, nullptr);
  glEnableVertexAttribArray(12);
  glVertexAttribPointer(12, 2, GL_FLOAT, GL_FALSE, 28, reinterpret_cast<void*>(12));
  glEnableVertexAttribArray(13);
  glVertexAttribPointer(13, 4, GL_UNSIGNED_BYTE, GL_TRUE, 28,
                        reinterpret_cast<void*>(20));
  glEnableVertexAttribArray(14);
  glVertexAttribPointer(14, 4, GL_UNSIGNED_BYTE, GL_TRUE, 28,
                        reinterpret_cast<void*>(24));
  glBindBuffer(GL_ARRAY_BUFFER, instance_vbo);
  for (GLuint i = 3; i < 11; i++) {
    const int offset = i < 7 ? (i - 3) * 4 : i < 10 ? 16 + (i - 7) * 3 : 25;
    glEnableVertexAttribArray(i);
    glVertexAttribPointer(i, i < 7 || i == 10 ? 4 : 3, GL_FLOAT, GL_FALSE,
                          29 * sizeof(float),
                          reinterpret_cast<void*>(offset * sizeof(float)));
    glVertexAttribDivisor(i, 1);
  }
}

void upload(Renderer* r) {
  // Release any group GL objects retired by scene commits on this GL thread.
  for (auto& old_gl : r->retired_group_gl) delete_group_gl(old_gl);
  r->retired_group_gl.clear();

  glActiveTexture(GL_TEXTURE0);
  glBindBuffer(GL_PIXEL_UNPACK_BUFFER, 0);
  glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
  glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
  glPixelStorei(GL_UNPACK_IMAGE_HEIGHT, 0);
  glPixelStorei(GL_UNPACK_SKIP_PIXELS, 0);
  glPixelStorei(GL_UNPACK_SKIP_ROWS, 0);
  glPixelStorei(GL_UNPACK_SKIP_IMAGES, 0);
  for (auto& [key, mesh] : r->meshes) {
    auto& m = *mesh;
    if (m.buffer == 0) {
      glGenBuffers(1, &m.buffer);
      glBindBuffer(GL_ARRAY_BUFFER, m.buffer);
      glBufferData(GL_ARRAY_BUFFER, m.vertices.size() * sizeof(float),
                   m.vertices.data(), GL_STATIC_DRAW);
      r->mesh_uploads++;
      const size_t vertex_count = m.vertices.size() / 10;
      const float surface_layer =
          m.finish.pattern > 0
              ? -1.f
              : (key.rfind("geometry:floor:", 0) == 0
                     ? -2.f
                     : (key == "builtin:wall" || key.rfind("geometry:join:", 0) == 0
                            ? -3.f
                            : -1.f));
      const uint8_t default_mat[8] = {0, 217, 0, 0, 0, 0, 0, 0};
      std::vector<uint8_t> aux(vertex_count * 28);
      for (size_t i = 0; i < vertex_count; ++i) {
        float coord[5];
        if (!m.coordinates.empty()) {
          std::copy_n(&m.coordinates[i * 5], 5, coord);
        } else if (m.finish.pattern > 0) {
          const float dx = m.vertices[i * 10 + 0] - m.finish.uv_origin[0];
          const float dy = m.vertices[i * 10 + 1] - m.finish.uv_origin[1];
          const float dz = m.vertices[i * 10 + 2] - m.finish.uv_origin[2];
          coord[0] = dx * m.finish.uv_u_axis[0] + dy * m.finish.uv_u_axis[1] +
                     dz * m.finish.uv_u_axis[2];
          coord[1] = dx * m.finish.uv_v_axis[0] + dy * m.finish.uv_v_axis[1] +
                     dz * m.finish.uv_v_axis[2];
          coord[2] = -1.f;
          coord[3] = 0.f;
          coord[4] = 0.f;
        } else {
          coord[0] = 0.f;
          coord[1] = 0.f;
          coord[2] = surface_layer;
          coord[3] = 0.f;
          coord[4] = 0.f;
        }
        std::memcpy(&aux[i * 28], coord, 20);
        const uint8_t* mat = !m.materials.empty() ? &m.materials[i * 8] : default_mat;
        std::memcpy(&aux[i * 28 + 20], mat, 8);
      }
      glGenBuffers(1, &m.uv_buffer);
      glBindBuffer(GL_ARRAY_BUFFER, m.uv_buffer);
      glBufferData(GL_ARRAY_BUFFER, aux.size(), aux.data(), GL_STATIC_DRAW);
      const uint8_t white[] = {255, 255, 255, 255};
      glGenTextures(1, &m.image);
      glBindTexture(GL_TEXTURE_2D_ARRAY, m.image);
      glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
      glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
      glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_WRAP_S, GL_REPEAT);
      glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_WRAP_T, GL_REPEAT);
      glTexImage3D(GL_TEXTURE_2D_ARRAY, 0, GL_SRGB8_ALPHA8, m.width, m.height,
                   m.layers, 0, GL_RGBA, GL_UNSIGNED_BYTE,
                   m.rgba.empty() ? white : m.rgba.data());
    }
  }
  if (!r->scene_dirty) return;

  // PERF-05: retain persistent VAOs and dynamically grown instance VBOs keyed
  // by (meshKey, transparent), using in-place glBufferSubData for changed
  // groups and skipping unchanged groups completely.
  std::set<GroupKey> active_keys;
  for (auto& g : r->groups) {
    auto mesh = r->meshes.find(g.mesh);
    if (mesh == r->meshes.end()) continue;
    const GroupKey key{g.mesh, g.transparent};
    active_keys.insert(key);
    auto& gl = r->group_gl[key];
    bool need_vao_setup = false;
    if (gl.vao == 0) {
      glGenVertexArrays(1, &gl.vao);
      r->vao_allocations++;
      need_vao_setup = true;
    }
    if (gl.vbo == 0) {
      glGenBuffers(1, &gl.vbo);
      gl.capacity_floats = 0;
      need_vao_setup = true;
    }
    if (need_vao_setup || gl.bound_mesh_buffer != mesh->second->buffer ||
        gl.bound_uv_buffer != mesh->second->uv_buffer) {
      bind_persistent_vao_attributes(gl.vao, *mesh->second, gl.vbo);
      gl.bound_mesh_buffer = mesh->second->buffer;
      gl.bound_uv_buffer = mesh->second->uv_buffer;
    }
    const size_t needed = g.instances.size();
    const bool unchanged =
        gl.capacity_floats >= needed && gl.last_uploaded == g.instances;
    if (!unchanged) {
      glBindBuffer(GL_ARRAY_BUFFER, gl.vbo);
      if (needed <= gl.capacity_floats && gl.capacity_floats > 0) {
        if (needed > 0) {
          glBufferSubData(GL_ARRAY_BUFFER, 0, needed * sizeof(float),
                          g.instances.data());
        }
        r->instance_uploads++;
        r->instance_subdata_updates++;
      } else {
        size_t next_cap =
            gl.capacity_floats == 0
                ? std::max<size_t>(needed, 29)
                : std::min(kMaxInstanceFloats,
                           std::max(needed, gl.capacity_floats * 2));
        glBufferData(GL_ARRAY_BUFFER, next_cap * sizeof(float), nullptr,
                     GL_DYNAMIC_DRAW);
        if (needed > 0) {
          glBufferSubData(GL_ARRAY_BUFFER, 0, needed * sizeof(float),
                          g.instances.data());
        }
        gl.capacity_floats = next_cap;
        r->instance_uploads++;
      }
      gl.last_uploaded = g.instances;
    }
    g.vao = gl.vao;
    g.buffer = gl.vbo;
  }
  for (auto it = r->group_gl.begin(); it != r->group_gl.end();) {
    if (active_keys.count(it->first)) {
      ++it;
    } else {
      delete_group_gl(it->second);
      it = r->group_gl.erase(it);
    }
  }
  update_shadow_caster_state(r);
  r->scene_dirty = false;
}

struct GlState {
  GLint fbo = 0, read_fbo = 0, program = 0, vao = 0, buffer = 0, renderbuffer = 0,
        viewport[4]{}, active = 0, texture = 0, depth_func = 0, blend_src = 0,
        blend_dst = 0, blend_src_alpha = 0, blend_dst_alpha = 0;
  GLboolean depth_test, blend, scissor, cull, stencil, polygon_offset_fill,
      depth_mask, color_mask[4]{};
  GLfloat clear_color[4]{}, clear_depth = 1.f, depth_range[2]{0.f, 1.f},
      polygon_offset_factor = 0.f, polygon_offset_units = 0.f;
  GlState() {
    glGetIntegerv(GL_FRAMEBUFFER_BINDING, &fbo);
    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &read_fbo);
    glGetIntegerv(GL_CURRENT_PROGRAM, &program);
    glGetIntegerv(GL_VERTEX_ARRAY_BINDING, &vao);
    glGetIntegerv(GL_ARRAY_BUFFER_BINDING, &buffer);
    glGetIntegerv(GL_RENDERBUFFER_BINDING, &renderbuffer);
    glGetIntegerv(GL_VIEWPORT, viewport);
    glGetIntegerv(GL_ACTIVE_TEXTURE, &active);
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &texture);
    glGetIntegerv(GL_DEPTH_FUNC, &depth_func);
    glGetIntegerv(GL_BLEND_SRC_RGB, &blend_src);
    glGetIntegerv(GL_BLEND_DST_RGB, &blend_dst);
    glGetIntegerv(GL_BLEND_SRC_ALPHA, &blend_src_alpha);
    glGetIntegerv(GL_BLEND_DST_ALPHA, &blend_dst_alpha);
    glGetBooleanv(GL_DEPTH_WRITEMASK, &depth_mask);
    glGetBooleanv(GL_COLOR_WRITEMASK, color_mask);
    glGetFloatv(GL_COLOR_CLEAR_VALUE, clear_color);
    glGetFloatv(GL_DEPTH_CLEAR_VALUE, &clear_depth);
    glGetFloatv(GL_DEPTH_RANGE, depth_range);
    glGetFloatv(GL_POLYGON_OFFSET_FACTOR, &polygon_offset_factor);
    glGetFloatv(GL_POLYGON_OFFSET_UNITS, &polygon_offset_units);
    depth_test = glIsEnabled(GL_DEPTH_TEST);
    blend = glIsEnabled(GL_BLEND);
    scissor = glIsEnabled(GL_SCISSOR_TEST);
    cull = glIsEnabled(GL_CULL_FACE);
    stencil = glIsEnabled(GL_STENCIL_TEST);
    polygon_offset_fill = glIsEnabled(GL_POLYGON_OFFSET_FILL);
  }
  ~GlState() {
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, fbo);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, read_fbo);
    glUseProgram(program);
    glBindVertexArray(vao);
    glBindBuffer(GL_ARRAY_BUFFER, buffer);
    glBindRenderbuffer(GL_RENDERBUFFER, renderbuffer);
    glViewport(viewport[0], viewport[1], viewport[2], viewport[3]);
    glActiveTexture(active);
    glBindTexture(GL_TEXTURE_2D, texture);
    glDepthFunc(depth_func);
    glDepthMask(depth_mask);
    glClearDepthf(clear_depth);
    glDepthRangef(depth_range[0], depth_range[1]);
    glPolygonOffset(polygon_offset_factor, polygon_offset_units);
    glColorMask(color_mask[0], color_mask[1], color_mask[2], color_mask[3]);
    glBlendFuncSeparate(blend_src, blend_dst, blend_src_alpha, blend_dst_alpha);
    glClearColor(clear_color[0], clear_color[1], clear_color[2], clear_color[3]);
    for (auto p : {std::pair<GLenum, GLboolean>{GL_DEPTH_TEST, depth_test},
                   {GL_BLEND, blend},
                   {GL_SCISSOR_TEST, scissor},
                   {GL_CULL_FACE, cull},
                   {GL_STENCIL_TEST, stencil},
                   {GL_POLYGON_OFFSET_FILL, polygon_offset_fill}}) {
      if (p.second) glEnable(p.first);
      else glDisable(p.first);
    }
  }
};

struct FrontFaceState {
  GLint previous = GL_CCW;
  // Clip-Y reflection reverses projected winding. Keep gl_FrontFacing aligned
  // with the unchanged world-space normals used for two-sided lighting.
  FrontFaceState() {
    glGetIntegerv(GL_FRONT_FACE, &previous);
    glFrontFace(GL_CW);
  }
  ~FrontFaceState() { glFrontFace(previous); }
};

// Flutter shares this GL context. Preserve texture unit 0 (2D array) and unit
// 1 (shadow 2D depth), samplers, and every pixel-unpack setting touched.
struct TextureState {
  GLint active = 0, array0 = 0, tex1 = 0, buffer = 0, sampler0 = 0, sampler1 = 0,
        values[6]{};
  const bool sampler_objects =
      !epoxy_is_desktop_gl() || epoxy_gl_version() >= 33 ||
      epoxy_has_gl_extension("GL_ARB_sampler_objects");
  const GLenum names[6] = {GL_UNPACK_ALIGNMENT,   GL_UNPACK_ROW_LENGTH,
                           GL_UNPACK_IMAGE_HEIGHT, GL_UNPACK_SKIP_PIXELS,
                           GL_UNPACK_SKIP_ROWS,   GL_UNPACK_SKIP_IMAGES};
  TextureState() {
    glGetIntegerv(GL_ACTIVE_TEXTURE, &active);
    glActiveTexture(GL_TEXTURE0);
    glGetIntegerv(GL_TEXTURE_BINDING_2D_ARRAY, &array0);
    if (sampler_objects) {
      glGetIntegerv(GL_SAMPLER_BINDING, &sampler0);
      glBindSampler(0, 0);
    }
    glActiveTexture(GL_TEXTURE1);
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &tex1);
    if (sampler_objects) {
      glGetIntegerv(GL_SAMPLER_BINDING, &sampler1);
      glBindSampler(1, 0);
    }
    glGetIntegerv(GL_PIXEL_UNPACK_BUFFER_BINDING, &buffer);
    for (int i = 0; i < 6; i++) glGetIntegerv(names[i], &values[i]);
    glActiveTexture(active);
  }
  ~TextureState() {
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_2D_ARRAY, array0);
    if (sampler_objects) glBindSampler(0, sampler0);
    glActiveTexture(GL_TEXTURE1);
    glBindTexture(GL_TEXTURE_2D, tex1);
    if (sampler_objects) glBindSampler(1, sampler1);
    glBindBuffer(GL_PIXEL_UNPACK_BUFFER, buffer);
    for (int i = 0; i < 6; i++) glPixelStorei(names[i], values[i]);
    glActiveTexture(active);
  }
};
} // namespace

typedef struct _DomowikSceneTexture {
  FlTextureGL parent;
  Renderer* renderer;
} DomowikSceneTexture;
typedef struct _DomowikSceneTextureClass {
  FlTextureGLClass parent;
} DomowikSceneTextureClass;
G_DEFINE_TYPE(DomowikSceneTexture, domowik_scene_texture, fl_texture_gl_get_type())

static gboolean populate(FlTextureGL* base, uint32_t* target, uint32_t* name,
                         uint32_t* width, uint32_t* height, GError** error) {
  auto* r = reinterpret_cast<DomowikSceneTexture*>(base)->renderer;
  std::lock_guard<std::mutex> lock(r->mutex);
  GlState restore;
  FrontFaceState front_face;
  TextureState texture_state;
  std::array<float, 16> camera;
  {
    std::lock_guard<std::mutex> camera_lock(r->camera_mutex);
    camera = r->camera;
    r->width = r->requested_width;
    r->height = r->requested_height;
    r->shadows_enabled = r->requested_shadows_enabled;
    r->finish_detail = r->requested_finish_detail;
    r->specular_enabled = r->requested_specular_enabled;
  }
  GdkGLContext* current = gdk_gl_context_get_current();
  {
    std::lock_guard<std::mutex> retired_lock(retired_mutex);
    for (auto* old : retired) {
      if (old->context == current) clear_gpu(old);
      delete old;
    }
    retired.clear();
  }
  if (r->context != current) {
    r->context = current;
    r->program = r->shadow_program = 0;
    r->texture = r->framebuffer = r->depth = 0;
    r->dummy_shadow_tex = r->shadow_tex = r->shadow_fbo = 0;
    r->allocated_width = 0;
    for (auto& [_, m] : r->meshes) m->buffer = m->uv_buffer = m->image = 0;
    for (auto& g : r->groups) g.vao = g.buffer = 0;
    r->group_gl.clear();
    r->retired_group_gl.clear();
    r->scene_dirty = true;
    r->shadow_dirty = true;
    r->rendered_shadow_hash = 0;
  }
  const auto start = Clock::now();
  if (!r->program && !initialize(r)) {
    g_set_error_literal(error, g_quark_from_static_string("domowik-3d"), 1,
                        r->error.c_str());
    return FALSE;
  }
  if (r->allocated_width != r->width || r->allocated_height != r->height) {
    if (!r->texture) glGenTextures(1, &r->texture);
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_2D, r->texture);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, r->width, r->height, 0, GL_RGBA,
                 GL_UNSIGNED_BYTE, nullptr);
    if (!r->framebuffer) glGenFramebuffers(1, &r->framebuffer);
    glBindFramebuffer(GL_FRAMEBUFFER, r->framebuffer);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                           r->texture, 0);
    if (!r->depth) glGenRenderbuffers(1, &r->depth);
    glBindRenderbuffer(GL_RENDERBUFFER, r->depth);
    glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH_COMPONENT24, r->width,
                          r->height);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_ATTACHMENT,
                              GL_RENDERBUFFER, r->depth);
    if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
      r->error = "Incomplete 3D framebuffer";
      g_set_error_literal(error, g_quark_from_static_string("domowik-3d"), 2,
                          r->error.c_str());
      return FALSE;
    }
    r->allocated_width = r->width;
    r->allocated_height = r->height;
  }

  upload(r);

  // Optional cached 1024x1024 directional shadow pass (Realistic settled only).
  if (r->shadows_enabled && r->shadow_dirty && r->has_shadow_casters &&
      ensure_shadow_map(r)) {
    glBindFramebuffer(GL_FRAMEBUFFER, r->shadow_fbo);
    glViewport(0, 0, kShadowMapSize, kShadowMapSize);
    glDisable(GL_SCISSOR_TEST);
    glDisable(GL_STENCIL_TEST);
    glDisable(GL_BLEND);
    glDisable(GL_CULL_FACE);
    glEnable(GL_DEPTH_TEST);
    glDepthFunc(GL_LEQUAL);
    glDepthMask(GL_TRUE);
    glClearDepthf(1.f);
    glDepthRangef(0.f, 1.f);
    glEnable(GL_POLYGON_OFFSET_FILL);
    glPolygonOffset(2.f, 2.f);
    glClear(GL_DEPTH_BUFFER_BIT);
    glUseProgram(r->shadow_program);
    glUniformMatrix4fv(
        glGetUniformLocation(r->shadow_program, "uLightClipFromWorld"), 1,
        GL_FALSE, r->light_clip_from_world.data());
    for (auto& g : r->groups) {
      if (g.transparent) continue;
      auto m = r->meshes.find(g.mesh);
      if (m == r->meshes.end() || !g.vao || m->second->vertices.empty() ||
          g.instances.empty()) {
        continue;
      }
      glBindVertexArray(g.vao);
      glDrawArraysInstanced(GL_TRIANGLES, 0,
                            static_cast<GLsizei>(m->second->vertices.size() / 10),
                            static_cast<GLsizei>(g.instances.size() / 29));
    }
    glDisable(GL_POLYGON_OFFSET_FILL);
    r->shadow_dirty = false;
    r->rendered_shadow_hash = r->shadow_caster_hash;
    r->shadow_passes++;
  }

  const bool shadows_active =
      r->shadows_enabled && r->shadow_tex != 0 && r->has_shadow_casters;
  glBindFramebuffer(GL_FRAMEBUFFER, r->framebuffer);
  glViewport(0, 0, r->width, r->height);
  glDisable(GL_SCISSOR_TEST);
  glDisable(GL_STENCIL_TEST);
  glColorMask(GL_TRUE, GL_TRUE, GL_TRUE, GL_TRUE);
  glDisable(GL_CULL_FACE);
  glEnable(GL_DEPTH_TEST);
  glDepthFunc(GL_LEQUAL);
  glDepthMask(GL_TRUE);
  glClearDepthf(1.f);
  glDepthRangef(0.f, 1.f);
  glDisable(GL_BLEND);
  glClearColor(234.f / 255.f, 229.f / 255.f, 220.f / 255.f, 1.f);
  glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);

  const auto cam_pos = camera_world_pos(camera);
  glUseProgram(r->program);
  glUniformMatrix4fv(glGetUniformLocation(r->program, "uCamera"), 1, GL_FALSE,
                     camera.data());
  glUniform4fv(glGetUniformLocation(r->program, "uCameraWorldPos"), 1,
               cam_pos.data());
  glUniformMatrix4fv(glGetUniformLocation(r->program, "uLightClipFromWorld"), 1,
                     GL_FALSE, r->light_clip_from_world.data());
  const float render_params[4] = {
      shadows_active ? 1.f : 0.f,
      static_cast<float>(std::clamp(r->finish_detail, 0, 2)),
      r->specular_enabled ? 1.f : 0.f,
      1.f / static_cast<float>(kShadowMapSize),
  };
  glUniform4fv(glGetUniformLocation(r->program, "uRenderParams"), 1,
               render_params);
  glUniform1i(glGetUniformLocation(r->program, "uBaseColor"), 0);
  glUniform1i(glGetUniformLocation(r->program, "uShadowMap"), 1);
  glActiveTexture(GL_TEXTURE1);
  glBindTexture(GL_TEXTURE_2D,
                shadows_active ? r->shadow_tex : r->dummy_shadow_tex);
  glActiveTexture(GL_TEXTURE0);

  const GLint loc_f0 = glGetUniformLocation(r->program, "uFinish0");
  const GLint loc_f1 = glGetUniformLocation(r->program, "uFinish1");
  const GLint loc_f2 = glGetUniformLocation(r->program, "uFinish2");
  const GLint loc_f3 = glGetUniformLocation(r->program, "uFinish3");

  r->draw_calls = 0;
  r->triangles = 0;
  for (bool transparent : {false, true}) {
    if (transparent) {
      glEnable(GL_BLEND);
      glBlendFuncSeparate(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ONE,
                          GL_ONE_MINUS_SRC_ALPHA);
      glDepthMask(GL_FALSE);
    }
    for (auto& g : r->groups) {
      if (g.transparent != transparent) continue;
      auto m = r->meshes.find(g.mesh);
      if (m == r->meshes.end() || !g.vao) continue;
      float fin_u[16];
      pack_finish_uniforms(m->second->finish, fin_u);
      glUniform4fv(loc_f0, 1, fin_u);
      glUniform4fv(loc_f1, 1, fin_u + 4);
      glUniform4fv(loc_f2, 1, fin_u + 8);
      glUniform4fv(loc_f3, 1, fin_u + 12);
      glBindTexture(GL_TEXTURE_2D_ARRAY, m->second->image);
      glBindVertexArray(g.vao);
      glDrawArraysInstanced(GL_TRIANGLES, 0,
                            static_cast<GLsizei>(m->second->vertices.size() / 10),
                            static_cast<GLsizei>(g.instances.size() / 29));
      r->draw_calls++;
      r->triangles += m->second->vertices.size() / 30 * (g.instances.size() / 29);
    }
  }
  // Readback exists only for an explicit diagnostic probe, never normal frames.
  if (r->diagnostic_readback) {
    std::vector<uint8_t> pixels(r->width * r->height * 4);
    glReadPixels(0, 0, r->width, r->height, GL_RGBA, GL_UNSIGNED_BYTE,
                 pixels.data());
    r->diagnostic_pixels = 0;
    r->orientation_top_red = 0;
    r->orientation_bottom_blue = 0;
    for (size_t i = 0; i < pixels.size(); i += 4) {
      if (std::abs(int(pixels[i]) - 234) + std::abs(int(pixels[i + 1]) - 229) +
              std::abs(int(pixels[i + 2]) - 220) >
          20) {
        r->diagnostic_pixels++;
      }
      const size_t row = i / 4 / r->width;
      const bool red =
          pixels[i] > 80 && pixels[i] > 2 * pixels[i + 2] &&
          pixels[i] > 2 * pixels[i + 1];
      const bool blue =
          pixels[i + 2] > 80 && pixels[i + 2] > 2 * pixels[i] &&
          pixels[i + 2] > 2 * pixels[i + 1];
      if (row < static_cast<size_t>(r->height / 2) && red) r->orientation_top_red++;
      if (row >= static_cast<size_t>(r->height / 2) && blue) {
        r->orientation_bottom_blue++;
      }
    }
    r->diagnostic_readback = false;
  }
  r->frames++;
  r->render_us =
      std::chrono::duration<double, std::micro>(Clock::now() - start).count();
  *target = GL_TEXTURE_2D;
  *name = r->texture;
  *width = r->width;
  *height = r->height;
  return TRUE;
}

static void dispose_texture(GObject* object) {
  auto* texture = reinterpret_cast<DomowikSceneTexture*>(object);
  if (texture->renderer) {
    std::lock_guard<std::mutex> lock(retired_mutex);
    retired.push_back(texture->renderer);
    texture->renderer = nullptr;
  }
  G_OBJECT_CLASS(domowik_scene_texture_parent_class)->dispose(object);
}
static void domowik_scene_texture_class_init(DomowikSceneTextureClass* klass) {
  FL_TEXTURE_GL_CLASS(klass)->populate = populate;
  G_OBJECT_CLASS(klass)->dispose = dispose_texture;
}
static void domowik_scene_texture_init(DomowikSceneTexture* texture) {
  texture->renderer = new Renderer();
}

namespace {
struct Channel {
  FlTextureRegistrar* registrar;
  DomowikSceneTexture* texture = nullptr;
  uint64_t session = 0;
};
std::atomic<uint64_t> next_session{1};
FlValue* field(FlValue* value, const char* name) {
  return value && fl_value_get_type(value) == FL_VALUE_TYPE_MAP
             ? fl_value_lookup_string(value, name)
             : nullptr;
}
bool floats(FlValue* value, size_t expected, std::vector<float>& out) {
  if (!value) return false;
  const auto type = fl_value_get_type(value);
  if (type != FL_VALUE_TYPE_FLOAT32_LIST && type != FL_VALUE_TYPE_FLOAT_LIST &&
      type != FL_VALUE_TYPE_LIST) {
    return false;
  }
  const size_t count = fl_value_get_length(value);
  if (expected && count != expected) return false;
  if (count > 10'000'000) return false;
  if (type == FL_VALUE_TYPE_FLOAT32_LIST) {
    const float* p = fl_value_get_float32_list(value);
    out.assign(p, p + count);
  } else if (type == FL_VALUE_TYPE_FLOAT_LIST) {
    const double* p = fl_value_get_float_list(value);
    out.assign(p, p + count);
  } else {
    out.resize(count);
    for (size_t i = 0; i < count; ++i) {
      FlValue* item = fl_value_get_list_value(value, i);
      const auto itype = fl_value_get_type(item);
      if (itype == FL_VALUE_TYPE_FLOAT) {
        out[i] = static_cast<float>(fl_value_get_float(item));
      } else if (itype == FL_VALUE_TYPE_INT) {
        out[i] = static_cast<float>(fl_value_get_int(item));
      } else {
        return false;
      }
    }
  }
  return std::all_of(out.begin(), out.end(),
                     [](float v) { return std::isfinite(v); });
}
bool scalar_float(FlValue* v, float& out) {
  if (!v) return false;
  const auto t = fl_value_get_type(v);
  if (t == FL_VALUE_TYPE_FLOAT) {
    out = static_cast<float>(fl_value_get_float(v));
  } else if (t == FL_VALUE_TYPE_INT) {
    out = static_cast<float>(fl_value_get_int(v));
  } else {
    return false;
  }
  return std::isfinite(out);
}
bool decode_finish(FlValue* fin, SurfaceFinish& out) {
  if (!fin || fl_value_get_type(fin) == FL_VALUE_TYPE_NULL) {
    out = SurfaceFinish{};
    return true;
  }
  if (fl_value_get_type(fin) != FL_VALUE_TYPE_MAP) return false;
  FlValue* pat = field(fin, "pattern");
  if (!pat || fl_value_get_type(pat) != FL_VALUE_TYPE_STRING) return false;
  const std::string pat_s = fl_value_get_string(pat);
  if (pat_s == "solid") out.pattern = 1;
  else if (pat_s == "ceramic-tile") out.pattern = 2;
  else if (pat_s == "mosaic-linear") out.pattern = 3;
  else if (pat_s == "granite-speckled") out.pattern = 4;
  else if (pat_s == "wood-plank") out.pattern = 5;
  else return false;

  std::vector<float> tmp;
  if (!floats(field(fin, "moduleM"), 2, tmp) || tmp[0] <= 0.f || tmp[1] <= 0.f) {
    return false;
  }
  out.module_m = {tmp[0], tmp[1]};
  if (!scalar_float(field(fin, "groutM"), out.grout_m) || out.grout_m < 0.f) {
    return false;
  }
  if (!floats(field(fin, "groutColor"), 3, tmp)) return false;
  for (float c : tmp) {
    if (c < 0.f || c > 1.f) return false;
  }
  out.grout_color = {tmp[0], tmp[1], tmp[2]};
  FlValue* sec = field(fin, "secondaryColor");
  if (sec && fl_value_get_type(sec) != FL_VALUE_TYPE_NULL) {
    if (!floats(sec, 3, tmp)) return false;
    for (float c : tmp) {
      if (c < 0.f || c > 1.f) return false;
    }
    out.has_secondary = true;
    out.secondary_color = {tmp[0], tmp[1], tmp[2]};
  } else {
    out.has_secondary = false;
    out.secondary_color = {0.f, 0.f, 0.f};
  }
  if (!scalar_float(field(fin, "rotationRad"), out.rotation_rad)) return false;
  if (!scalar_float(field(fin, "roughness"), out.roughness) ||
      out.roughness < 0.f || out.roughness > 1.f) {
    return false;
  }
  FlValue* seed = field(fin, "seed");
  if (seed && fl_value_get_type(seed) == FL_VALUE_TYPE_INT) {
    out.seed = static_cast<uint32_t>(fl_value_get_int(seed));
  } else {
    out.seed = 0;
  }
  FlValue* top_only = field(fin, "floorTopOnly");
  out.floor_top_only =
      top_only && fl_value_get_type(top_only) == FL_VALUE_TYPE_BOOL &&
      fl_value_get_bool(top_only);
  if (!floats(field(fin, "uvOrigin"), 3, tmp)) return false;
  out.uv_origin = {tmp[0], tmp[1], tmp[2]};
  if (!floats(field(fin, "uvUAxis"), 3, tmp)) return false;
  out.uv_u_axis = {tmp[0], tmp[1], tmp[2]};
  if (!floats(field(fin, "uvVAxis"), 3, tmp)) return false;
  out.uv_v_axis = {tmp[0], tmp[1], tmp[2]};
  return true;
}
bool decode_mesh(FlValue* args, Mesh& incoming) {
  if (!floats(field(args, "vertices"), 0, incoming.vertices) ||
      incoming.vertices.size() % 30) {
    return false;
  }
  incoming.recompute_bounds();
  if (!decode_finish(field(args, "finish"), incoming.finish)) return false;
  const size_t vertex_count = incoming.vertices.size() / 10;
  FlValue* mat = field(args, "materials");
  if (mat && fl_value_get_type(mat) != FL_VALUE_TYPE_NULL) {
    const size_t expected_mat = vertex_count * 8;
    if (fl_value_get_type(mat) != FL_VALUE_TYPE_UINT8_LIST ||
        expected_mat > 64 * 1024 * 1024 ||
        fl_value_get_length(mat) != expected_mat) {
      return false;
    }
    const auto* mat_bytes = fl_value_get_uint8_list(mat);
    incoming.materials.assign(mat_bytes, mat_bytes + expected_mat);
  }
  FlValue* t = field(args, "texture");
  if (!t) return true;
  auto dimension = [&](const char* key, int max) {
    FlValue* v = field(t, key);
    return v && fl_value_get_type(v) == FL_VALUE_TYPE_INT &&
                   fl_value_get_int(v) > 0 && fl_value_get_int(v) <= max
               ? static_cast<int>(fl_value_get_int(v))
               : 0;
  };
  incoming.width = dimension("width", 2048);
  incoming.height = dimension("height", 2048);
  incoming.layers = dimension("layers", 16);
  const uint64_t size =
      uint64_t(incoming.width) * incoming.height * incoming.layers * 4;
  FlValue* rgba = field(t, "rgba");
  if (!incoming.width || !incoming.height || !incoming.layers ||
      size > 64 * 1024 * 1024 || !rgba ||
      fl_value_get_type(rgba) != FL_VALUE_TYPE_UINT8_LIST ||
      fl_value_get_length(rgba) != size ||
      !floats(field(t, "coordinates"), vertex_count * 5, incoming.coordinates) ||
      incoming.coordinates.size() != vertex_count * 5) {
    return false;
  }
  for (size_t i = 0; i < incoming.coordinates.size(); i += 5) {
    const float* uv = &incoming.coordinates[i];
    if (std::abs(uv[0]) > 1e6f || std::abs(uv[1]) > 1e6f || uv[2] < -1 ||
        uv[2] >= incoming.layers || std::floor(uv[2]) != uv[2] || uv[3] < 0 ||
        uv[3] > 2 || std::floor(uv[3]) != uv[3] || uv[4] < 0 || uv[4] > 2 ||
        std::floor(uv[4]) != uv[4]) {
      return false;
    }
  }
  const auto* bytes = fl_value_get_uint8_list(rgba);
  incoming.rgba.assign(bytes, bytes + size);
  return true;
}
bool same_mesh(const Mesh& a, const Mesh& b) {
  return a.vertices == b.vertices && a.coordinates == b.coordinates &&
         a.rgba == b.rgba && a.materials == b.materials &&
         a.finish == b.finish && a.width == b.width && a.height == b.height &&
         a.layers == b.layers;
}
struct MeshSnapshot {
  uint64_t revision;
  std::map<std::string, std::shared_ptr<Mesh>> meshes;
};
MeshSnapshot snapshot_meshes(Renderer* r) {
  std::lock_guard<std::mutex> lock(r->mutex);
  return {r->mesh_revision, r->meshes};
}
// Matches frontend/renderer/src/lib.rs transparent_pass_rank so blended
// ghosted floors, contact shadows, and other translucent geometry draw in
// identical order across Linux OpenGL and WebGPU/Metal.
int transparent_pass_rank(const std::string& mesh) {
  if (mesh.rfind("geometry:floor:", 0) == 0 ||
      mesh.rfind("geometry:finish:floor:", 0) == 0) {
    return 0;
  }
  if (mesh == "builtin:contact_shadow") return 1;
  return 2;
}
struct PreparedScene {
  std::map<std::string, std::shared_ptr<Mesh>> meshes;
  std::vector<Group> groups;
  std::vector<float> camera;
  int width = 0, height = 0;
  bool has_render_options = false;
  bool shadows_enabled = false;
  int finish_detail = 1;
  bool specular_enabled = true;
};
void read_render_options(FlValue* args, bool& shadows_enabled,
                         int& finish_detail, bool& specular_enabled) {
  FlValue* sh = field(args, "shadowsEnabled");
  shadows_enabled =
      sh && fl_value_get_type(sh) == FL_VALUE_TYPE_BOOL && fl_value_get_bool(sh);
  FlValue* fd = field(args, "finishDetail");
  finish_detail = (fd && fl_value_get_type(fd) == FL_VALUE_TYPE_INT)
                      ? std::clamp<int>(static_cast<int>(fl_value_get_int(fd)), 0, 2)
                      : 1;
  FlValue* sp = field(args, "specularEnabled");
  specular_enabled =
      !(sp && fl_value_get_type(sp) == FL_VALUE_TYPE_BOOL && !fl_value_get_bool(sp));
}
// No renderer access or GPU calls: decoding, validation, allocation and full
// payload comparisons run against an owning snapshot outside the render lock.
bool prepare_scene(FlValue* args, const MeshSnapshot& snapshot,
                   PreparedScene& out, std::string& error) {
  auto fail = [&](const char* why) {
    error = why;
    return false;
  };
  FlValue* nodes = field(args, "nodes");
  if (!nodes || fl_value_get_type(nodes) != FL_VALUE_TYPE_LIST ||
      fl_value_get_length(nodes) > 20000) {
    return fail("Invalid scene instances");
  }
  FlValue* incoming = field(args, "meshes");
  if (incoming) {
    if (fl_value_get_type(incoming) != FL_VALUE_TYPE_MAP ||
        fl_value_get_length(incoming) > 20000) {
      return fail("Invalid scene meshes");
    }
    for (size_t i = 0; i < fl_value_get_length(incoming); i++) {
      FlValue* key = fl_value_get_map_key(incoming, i);
      auto mesh = std::make_shared<Mesh>();
      if (fl_value_get_type(key) != FL_VALUE_TYPE_STRING ||
          !decode_mesh(fl_value_get_map_value(incoming, i), *mesh)) {
        return fail("Invalid scene mesh or texture");
      }
      out.meshes.emplace(fl_value_get_string(key), std::move(mesh));
    }
  }
  uint64_t bytes = 0, mat_bytes = 0;
  for (const auto& [key, m] : snapshot.meshes) {
    if (!out.meshes.count(key)) {
      bytes += m->rgba.size();
      mat_bytes += m->materials.size();
    }
  }
  for (const auto& [_, m] : out.meshes) {
    bytes += m->rgba.size();
    mat_bytes += m->materials.size();
  }
  if (bytes > 128 * 1024 * 1024) return fail("Scene textures exceed 128 MiB");
  if (mat_bytes > 64 * 1024 * 1024) return fail("Scene materials exceed 64 MiB");
  FlValue* w = field(args, "width");
  FlValue* h = field(args, "height");
  const bool has_camera = field(args, "matrix") != nullptr;
  if (incoming && !has_camera) return fail("Scene meshes require a matching camera");
  if (has_camera) {
    if (!floats(field(args, "matrix"), 16, out.camera) || !w || !h ||
        fl_value_get_type(w) != FL_VALUE_TYPE_INT ||
        fl_value_get_type(h) != FL_VALUE_TYPE_INT) {
      return fail("Invalid scene camera");
    }
    out.width = std::clamp<int64_t>(fl_value_get_int(w), 32, 4096);
    out.height = std::clamp<int64_t>(fl_value_get_int(h), 32, 4096);
    out.has_render_options = true;
    read_render_options(args, out.shadows_enabled, out.finish_detail,
                        out.specular_enabled);
  }
  std::vector<GroupKey> order;
  std::map<GroupKey, std::vector<float>> grouped;
  for (size_t i = 0; i < fl_value_get_length(nodes); i++) {
    FlValue* node = fl_value_get_list_value(nodes, i);
    FlValue* id = field(node, "mesh");
    FlValue* transparent = field(node, "transparent");
    std::vector<float> matrix, normal, color;
    if (!id || fl_value_get_type(id) != FL_VALUE_TYPE_STRING ||
        !floats(field(node, "matrix"), 16, matrix) ||
        !floats(field(node, "normalMatrix"), 9, normal) ||
        !floats(field(node, "color"), 4, color)) {
      return fail("Invalid instance transform");
    }
    GroupKey key{fl_value_get_string(id),
                 transparent && fl_value_get_type(transparent) == FL_VALUE_TYPE_BOOL &&
                     fl_value_get_bool(transparent)};
    auto [it, inserted] = grouped.emplace(key, std::vector<float>{});
    if (inserted) order.push_back(key);
    auto& group = it->second;
    group.insert(group.end(), matrix.begin(), matrix.end());
    group.insert(group.end(), normal.begin(), normal.end());
    group.insert(group.end(), color.begin(), color.end());
  }
  std::stable_sort(order.begin(), order.end(), [](const auto& a, const auto& b) {
    if (a.second != b.second) return !a.second && b.second;
    if (!a.second) return false;
    return transparent_pass_rank(a.first) < transparent_pass_rank(b.first);
  });
  for (const auto& key : order) {
    if (!out.meshes.count(key.first) && !snapshot.meshes.count(key.first)) {
      return fail("Missing scene mesh");
    }
    out.groups.push_back(Group{key.first, key.second, std::move(grouped[key]), 0, 0});
  }
  for (auto it = out.meshes.begin(); it != out.meshes.end();) {
    auto existing = snapshot.meshes.find(it->first);
    if (existing != snapshot.meshes.end() &&
        same_mesh(*existing->second, *it->second)) {
      it = out.meshes.erase(it);
    } else {
      ++it;
    }
  }
  return true;
}
// The caller holds the scene mutex; all displaced GPU objects are retired on
// the GL thread. Unchanged mesh buffers remain resident across scene commits.
void install_mesh(Renderer* r, Renderer* old, const std::string& key,
                  std::shared_ptr<Mesh> incoming) {
  auto existing = r->meshes.find(key);
  if (existing == r->meshes.end()) {
    r->meshes.emplace(key, std::move(incoming));
    r->scene_dirty = true;
  } else {
    old->meshes.emplace(key, std::move(existing->second));
    existing->second = std::move(incoming);
    r->scene_dirty = true;
  }
  r->mesh_revision++;
}
// Installs a prepared scene under the scene mutex. Meshes it no longer
// references are retired first; persistent group_gl VAOs/VBOs for surviving
// (meshKey, transparent) keys stay resident in r->group_gl (PERF-05).
void commit_scene(Renderer* r, Renderer* old, PreparedScene& packet) {
  old->context = r->context;
  std::set<std::string> used_meshes;
  std::set<GroupKey> used_groups;
  for (const auto& g : packet.groups) {
    used_meshes.insert(g.mesh);
    used_groups.insert({g.mesh, g.transparent});
  }
  for (auto it = r->meshes.begin(); it != r->meshes.end();) {
    if (used_meshes.count(it->first)) {
      ++it;
      continue;
    }
    old->meshes.emplace(it->first, std::move(it->second));
    it = r->meshes.erase(it);
    r->mesh_revision++;
  }
  for (auto it = r->group_gl.begin(); it != r->group_gl.end();) {
    if (used_groups.count(it->first)) {
      ++it;
      continue;
    }
    old->retired_group_gl.push_back(std::move(it->second));
    it = r->group_gl.erase(it);
  }
  for (auto& [key, m] : packet.meshes) install_mesh(r, old, key, std::move(m));
  r->groups = std::move(packet.groups);
  update_shadow_caster_state(r);
  if (!packet.camera.empty()) {
    std::lock_guard<std::mutex> camera_lock(r->camera_mutex);
    std::copy(packet.camera.begin(), packet.camera.end(), r->camera.begin());
    r->requested_width = packet.width;
    r->requested_height = packet.height;
    if (packet.has_render_options) {
      r->requested_shadows_enabled = packet.shadows_enabled;
      r->requested_finish_detail = packet.finish_detail;
      r->requested_specular_enabled = packet.specular_enabled;
    }
    r->camera_updates++;
  }
  r->scene_dirty = true;
  r->scene_updates++;
}
void retire(Renderer* old) {
  if (old->meshes.empty() && old->groups.empty() && old->retired_group_gl.empty()) {
    delete old;
    return;
  }
  std::lock_guard<std::mutex> lock(retired_mutex);
  retired.push_back(old);
}
void success(FlMethodCall* call, FlValue* value = nullptr) {
  fl_method_call_respond_success(call, value, nullptr);
}
void reject(FlMethodCall* call, const char* message) {
  fl_method_call_respond_error(call, "3d-renderer", message, nullptr, nullptr);
}
void notify(Channel* c) {
  fl_texture_registrar_mark_texture_frame_available(c->registrar,
                                                  FL_TEXTURE(c->texture));
}
void method(FlMethodChannel*, FlMethodCall* call, gpointer data) {
  auto* c = static_cast<Channel*>(data);
  const char* name = fl_method_call_get_name(call);
  FlValue* args = fl_method_call_get_args(call);
  if (g_strcmp0(name, "create") == 0) {
    if (!c->texture) {
      c->texture = reinterpret_cast<DomowikSceneTexture*>(
          g_object_new(domowik_scene_texture_get_type(), nullptr));
      c->session = next_session.fetch_add(1);
      if (!fl_texture_registrar_register_texture(c->registrar,
                                                 FL_TEXTURE(c->texture))) {
        g_clear_object(&c->texture);
        reject(call, "Could not register GPU texture");
        return;
      }
    }
    g_autoptr(FlValue) result = fl_value_new_map();
    fl_value_set_string_take(
        result, "textureId",
        fl_value_new_int(fl_texture_get_id(FL_TEXTURE(c->texture))));
    fl_value_set_string_take(result, "session", fl_value_new_int(c->session));
    success(call, result);
    return;
  }
  FlValue* session = field(args, "session");
  if (!c->texture || !session ||
      fl_value_get_type(session) != FL_VALUE_TYPE_INT ||
      static_cast<uint64_t>(fl_value_get_int(session)) != c->session) {
    reject(call, "3D surface is closed or stale");
    return;
  }
  if (g_strcmp0(name, "destroy") == 0) {
    fl_texture_registrar_unregister_texture(c->registrar, FL_TEXTURE(c->texture));
    g_clear_object(&c->texture);
    success(call);
    return;
  }
  auto* r = c->texture->renderer;
  if (g_strcmp0(name, "camera") == 0) {
    std::vector<float> m;
    if (!floats(field(args, "matrix"), 16, m)) {
      reject(call, "Invalid camera matrix");
      return;
    }
    FlValue* w = field(args, "width");
    FlValue* h = field(args, "height");
    if (!w || !h || fl_value_get_type(w) != FL_VALUE_TYPE_INT ||
        fl_value_get_type(h) != FL_VALUE_TYPE_INT) {
      reject(call, "Invalid viewport");
      return;
    }
    {
      std::lock_guard<std::mutex> camera_lock(r->camera_mutex);
      r->requested_width = std::clamp<int64_t>(fl_value_get_int(w), 32, 4096);
      r->requested_height = std::clamp<int64_t>(fl_value_get_int(h), 32, 4096);
      read_render_options(args, r->requested_shadows_enabled,
                          r->requested_finish_detail,
                          r->requested_specular_enabled);
      std::copy(m.begin(), m.end(), r->camera.begin());
      r->camera_updates++;
    }
    notify(c);
    success(call);
    return;
  }
  if (g_strcmp0(name, "scene") == 0) {
    const auto snapshot = snapshot_meshes(r);
    PreparedScene packet;
    std::string error;
    if (!prepare_scene(args, snapshot, packet, error)) {
      reject(call, error.c_str());
      return;
    }
    auto* old = new Renderer();
    {
      std::lock_guard<std::mutex> lock(r->mutex);
      // Channel calls are serialized, but reject a stale preparation rather
      // than ever committing comparisons against a different mesh baseline.
      if (r->mesh_revision != snapshot.revision) {
        delete old;
        reject(call, "Scene mesh baseline changed");
        return;
      }
      commit_scene(r, old, packet);
    }
    retire(old);
    notify(c);
    success(call);
    return;
  }
  if (g_strcmp0(name, "mesh") == 0) {
    FlValue* id = field(args, "id");
    auto incoming = std::make_shared<Mesh>();
    if (!id || fl_value_get_type(id) != FL_VALUE_TYPE_STRING ||
        !decode_mesh(args, *incoming)) {
      reject(call, "Invalid triangle mesh or texture");
      return;
    }
    std::string key = fl_value_get_string(id);
    const auto snapshot = snapshot_meshes(r);
    uint64_t total = incoming->rgba.size(), total_mat = incoming->materials.size();
    for (const auto& [k, m] : snapshot.meshes) {
      if (k != key) {
        total += m->rgba.size();
        total_mat += m->materials.size();
      }
    }
    if (total > 128 * 1024 * 1024) {
      reject(call, "Scene textures exceed 128 MiB");
      return;
    }
    if (total_mat > 64 * 1024 * 1024) {
      reject(call, "Scene materials exceed 64 MiB");
      return;
    }
    auto existing = snapshot.meshes.find(key);
    const bool changed =
        existing == snapshot.meshes.end() || !same_mesh(*existing->second, *incoming);
    auto* old = new Renderer();
    {
      std::lock_guard<std::mutex> lock(r->mutex);
      if (r->mesh_revision != snapshot.revision) {
        delete old;
        reject(call, "Scene mesh baseline changed");
        return;
      }
      old->context = r->context;
      if (changed) install_mesh(r, old, key, std::move(incoming));
    }
    retire(old);
    notify(c);
    success(call);
    return;
  }
  std::lock_guard<std::mutex> lock(r->mutex);
  if (g_strcmp0(name, "orientationProbe") == 0) {
    // Original two-colour texture, world +Y red and -Y blue. White vertex and
    // instance colours mean ignoring UVs/images cannot pass this real-GL probe.
    auto* old = new Renderer();
    old->context = r->context;
    for (auto& [_, gl] : r->group_gl) old->retired_group_gl.push_back(std::move(gl));
    r->group_gl.clear();
    old->meshes = std::move(r->meshes);
    {
      std::lock_guard<std::mutex> retired_lock(retired_mutex);
      retired.push_back(old);
    }
    r->groups.clear();
    std::vector<float> vertices;
    std::vector<float> coordinates;
    for (auto p : {std::array<float, 3>{-0.8f, -0.8f, 0.f}, {0.8f, -0.8f, 0.f},
                   {0.8f, 0.8f, 0.f}, {-0.8f, -0.8f, 0.f}, {0.8f, 0.8f, 0.f},
                   {-0.8f, 0.8f, 0.f}}) {
      vertices.insert(vertices.end(), p.begin(), p.end());
      vertices.insert(vertices.end(), {0.f, 0.f, 1.f, 1.f, 1.f, 1.f, 1.f});
      coordinates.insert(coordinates.end(), {0.5f, 0.5f - p[1] / 1.6f, 0.f, 1.f, 1.f});
    }
    Mesh fixture{std::move(vertices), 0};
    fixture.coordinates = std::move(coordinates);
    fixture.width = 1;
    fixture.height = 2;
    fixture.rgba = {255, 0, 0, 255, 0, 0, 255, 255};
    r->meshes.emplace("diagnostic:orientation",
                      std::make_shared<Mesh>(std::move(fixture)));
    r->mesh_revision++;
    std::vector<float> instances = {
        1.f, 0.f, 0.f, 0.f, 0.f, 1.f, 0.f, 0.f, 0.f, 0.f, 1.f, 0.f, 0.f, 0.f, 0.f,
        1.f, 1.f, 0.f, 0.f, 0.f, 1.f, 0.f, 0.f, 0.f, 1.f, 1.f, 1.f, 1.f, 1.f};
    r->groups.push_back(
        Group{"diagnostic:orientation", false, std::move(instances), 0, 0});
    r->scene_dirty = true;
    {
      std::lock_guard<std::mutex> camera_lock(r->camera_mutex);
      r->camera = kIdentityMat4;
      r->requested_shadows_enabled = false;
    }
    r->diagnostic_readback = true;
    notify(c);
    success(call);
    return;
  }
  if (g_strcmp0(name, "reset") == 0) {
    auto* old = new Renderer();
    old->context = r->context;
    old->meshes = std::move(r->meshes);
    for (auto& [_, gl] : r->group_gl) old->retired_group_gl.push_back(std::move(gl));
    r->group_gl.clear();
    {
      std::lock_guard<std::mutex> retired_lock(retired_mutex);
      retired.push_back(old);
    }
    r->meshes.clear();
    r->mesh_revision++;
    r->groups.clear();
    r->scene_dirty = true;
    r->shadow_dirty = true;
    r->has_shadow_casters = false;
    r->rendered_shadow_hash = 0;
    notify(c);
    success(call);
    return;
  }
  if (g_strcmp0(name, "stats") == 0) {
    g_autoptr(FlValue) stats = fl_value_new_map();
    for (auto p : {std::pair<const char*, uint64_t>{"frames", r->frames},
                   {"meshUploads", r->mesh_uploads},
                   {"instanceUploads", r->instance_uploads},
                   {"vaoAllocations", r->vao_allocations},
                   {"instanceSubdataUpdates", r->instance_subdata_updates},
                   {"shadowPasses", r->shadow_passes},
                   {"cameraUpdates", r->camera_updates},
                   {"sceneUpdates", r->scene_updates},
                   {"triangles", r->triangles},
                   {"drawCalls", r->draw_calls},
                   {"diagnosticPixels", r->diagnostic_pixels}}) {
      fl_value_set_string_take(stats, p.first, fl_value_new_int(p.second));
    }
    fl_value_set_string_take(stats, "shadowMapDirty",
                             fl_value_new_bool(r->shadow_dirty && r->has_shadow_casters));
    fl_value_set_string_take(stats, "renderSubmitUs",
                             fl_value_new_float(r->render_us));
    fl_value_set_string_take(stats, "driver",
                             fl_value_new_string(r->driver.c_str()));
    fl_value_set_string_take(stats, "error",
                             fl_value_new_string(r->error.c_str()));
    success(call, stats);
    return;
  }
  if (g_strcmp0(name, "diagnosticCapture") == 0) {
    r->diagnostic_readback = true;
    notify(c);
    success(call);
    return;
  }
  if (g_strcmp0(name, "orientationStats") == 0) {
    g_autoptr(FlValue) result = fl_value_new_map();
    fl_value_set_string_take(result, "topRedPixels",
                             fl_value_new_int(r->orientation_top_red));
    fl_value_set_string_take(result, "bottomBluePixels",
                             fl_value_new_int(r->orientation_bottom_blue));
    success(call, result);
    return;
  }
  fl_method_call_respond_not_implemented(call, nullptr);
}
void release_channel(gpointer data) {
  auto* c = static_cast<Channel*>(data);
  if (c->texture) {
    fl_texture_registrar_unregister_texture(c->registrar, FL_TEXTURE(c->texture));
    g_clear_object(&c->texture);
  }
  g_object_unref(c->registrar);
  delete c;
}
} // namespace

void register_scene_texture(FlView* view) {
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  g_autoptr(FlMethodChannel) channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "invalid.domowik-spike/three-d", FL_METHOD_CODEC(codec));
  auto* data = new Channel{FL_TEXTURE_REGISTRAR(
      g_object_ref(fl_engine_get_texture_registrar(fl_view_get_engine(view))))};
  fl_method_channel_set_method_call_handler(channel, method, data,
                                            release_channel);
}
