//! View-only queries over a built [`Scene`]: which plan entity a node draws,
//! what a camera ray hits first, and the bounds of chosen entities.
//!
//! Units are the scene's origin-rebased metres (+Y up, plan (x,y) → (x,-z)).
//! These answer "what is under the cursor" for presentation only, in `f64`
//! with a relative tolerance; they are not document predicates and never feed
//! joining, splitting or persistence. Results are deterministic for the same
//! nodes and meshes: ties keep the earlier node. Inputs that are not finite,
//! zero directions and singular node matrices produce no hit rather than an
//! error. Each query is linear in nodes, plus triangles of AABB-hit meshes.

use crate::Node;
use std::collections::HashSet;
use uuid::Uuid;

/// Default elevated 3/4 architectural dollhouse azimuth (radians), matching `Camera3D.defaultYaw`.
pub const DEFAULT_FRAME_YAW_RAD: f64 = 0.62;
/// Default elevated 3/4 architectural dollhouse elevation (radians), matching `Camera3D.defaultPitch`.
pub const DEFAULT_FRAME_PITCH_RAD: f64 = 0.62;
const MIN_FRAME_PITCH_RAD: f64 = 0.05;
const MAX_FRAME_PITCH_RAD: f64 = 1.45;

/// What a scene node depicts in the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityKind {
    Wall,
    Opening,
    Asset,
    /// Floor slabs and wall-join patches: occluders with no selectable entity.
    Structure,
}

impl EntityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EntityKind::Wall => "wall",
            EntityKind::Opening => "opening",
            EntityKind::Asset => "asset",
            EntityKind::Structure => "structure",
        }
    }
}

/// The entity a node id produced by [`crate::build`] depicts. Structure nodes
/// return their level id; unknown id shapes return `None`.
pub fn node_entity(id: &str) -> Option<(EntityKind, Uuid)> {
    let mut parts = id.split(':');
    let first = parts.next()?;
    let Some(second) = parts.next() else {
        return Uuid::parse_str(first).ok().map(|u| (EntityKind::Asset, u));
    };
    let kind = match first {
        "wall" => EntityKind::Wall,
        "frame" | "door" | "window" | "lintel" | "recess" => EntityKind::Opening,
        "floor" | "join" => EntityKind::Structure,
        _ => return None,
    };
    Uuid::parse_str(second).ok().map(|u| (kind, u))
}

/// Selection tint mixed into highlighted nodes' colour.
pub const HIGHLIGHT_RGB: [f32; 3] = [0.18, 0.48, 1.0];

/// Tints every wall, opening and model node whose entity is in `selected`,
/// keeping alpha so transparency and ghosting are unchanged. Linear in nodes.
pub fn highlight(nodes: &mut [Node], selected: &std::collections::HashSet<Uuid>) {
    if selected.is_empty() {
        return;
    }
    for node in nodes {
        let chosen = node_entity(&node.id)
            .is_some_and(|(kind, id)| kind != EntityKind::Structure && selected.contains(&id));
        if chosen {
            for (channel, tint) in node.color.iter_mut().zip(HIGHLIGHT_RGB) {
                *channel = *channel * 0.45 + tint * 0.55;
            }
        }
    }
}

/// The nearest ray intersection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Index into the queried node slice.
    pub node: usize,
    /// Distance along the normalized ray, metres.
    pub distance: f64,
    pub point: [f64; 3],
    /// Unit world-space surface normal of the hit triangle, oriented to face
    /// against the incoming ray direction (`dot(normal, direction) <= 0`).
    pub normal: [f64; 3],
}

/// Mesh-local axis-aligned box: `(low, high)` in mesh units.
pub type Bounds = ([f64; 3], [f64; 3]);

/// A mesh as the queries need it: triangle-list vertices and their
/// precomputed [`mesh_bounds`]. Callers cache bounds with the mesh so a query
/// never rescans vertices to reject a node.
#[derive(Clone, Copy)]
pub struct MeshView<'a> {
    pub vertices: &'a [f32],
    pub bounds: Bounds,
}

/// Axis-aligned bounds of a vertex buffer in mesh-local space. Linear in
/// vertices; compute once per mesh, not per query.
pub fn mesh_bounds(vertices: &[f32]) -> Option<Bounds> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for v in vertices.as_chunks::<{ crate::VERTEX_FLOATS }>().0 {
        for k in 0..3 {
            low[k] = low[k].min(f64::from(v[k]));
            high[k] = high[k].max(f64::from(v[k]));
        }
    }
    low[0].is_finite().then_some((low, high))
}

fn transform(m: &[f32; 16], p: [f64; 3], w: f64) -> [f64; 3] {
    std::array::from_fn(|r| {
        f64::from(m[r]) * p[0]
            + f64::from(m[4 + r]) * p[1]
            + f64::from(m[8 + r]) * p[2]
            + f64::from(m[12 + r]) * w
    })
}

/// Inverse of an affine column-major matrix, or `None` when singular.
fn inverse_affine(m: &[f32; 16]) -> Option<[f64; 16]> {
    // a[r][c]: row r, column c of the linear part.
    let a: [[f64; 3]; 3] =
        std::array::from_fn(|r| std::array::from_fn(|c| f64::from(m[c * 4 + r])));
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if !det.is_finite() || det.abs() < 1e-18 {
        return None;
    }
    let mut out = [0.; 16];
    for r in 0..3 {
        for c in 0..3 {
            // Adjugate: inverse[r][c] is the cofactor of a[c][r] over det.
            let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
            let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
            out[c * 4 + r] = (a[c1][r1] * a[c2][r2] - a[c1][r2] * a[c2][r1]) / det;
        }
    }
    for r in 0..3 {
        out[12 + r] = -(0..3)
            .map(|k| out[k * 4 + r] * f64::from(m[12 + k]))
            .sum::<f64>();
    }
    out[15] = 1.;
    Some(out)
}

fn transform64(m: &[f64; 16], p: [f64; 3], w: f64) -> [f64; 3] {
    std::array::from_fn(|r| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r] * w)
}

/// Slab test; returns the entry parameter (clamped to 0) when the ray meets
/// the box at or before `limit`.
fn ray_box(o: [f64; 3], d: [f64; 3], low: [f64; 3], high: [f64; 3], limit: f64) -> Option<f64> {
    let (mut near, mut far) = (0f64, limit);
    for k in 0..3 {
        if d[k].abs() < 1e-300 {
            if o[k] < low[k] || o[k] > high[k] {
                return None;
            }
            continue;
        }
        let (mut t0, mut t1) = ((low[k] - o[k]) / d[k], (high[k] - o[k]) / d[k]);
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        near = near.max(t0);
        far = far.min(t1);
        if near > far {
            return None;
        }
    }
    Some(near)
}

/// Möller–Trumbore, two-sided. Returns the ray parameter.
fn ray_triangle(o: [f64; 3], d: [f64; 3], v: [[f64; 3]; 3]) -> Option<f64> {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (e1, e2) = (sub(v[1], v[0]), sub(v[2], v[0]));
    let p = cross(d, e2);
    let det = dot(e1, p);
    let scale = dot(e1, e1).max(dot(e2, e2)) * dot(d, d).sqrt();
    if det.abs() <= 1e-12 * scale.max(1e-300) {
        return None;
    }
    let s = sub(o, v[0]);
    let u = dot(s, p) / det;
    if !(-1e-9..=1. + 1e-9).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let w = dot(d, q) / det;
    if w < -1e-9 || u + w > 1. + 1e-9 {
        return None;
    }
    let t = dot(e2, q) / det;
    (t >= 0.).then_some(t)
}

/// The nearest node surface the ray from `origin` along `direction` meets.
///
/// `mesh` resolves a node's mesh key ([`crate::VERTEX_FLOATS`] floats per
/// vertex, triangle list); nodes whose mesh it cannot resolve are skipped, as
/// are nodes `skip` rejects. Only nodes whose box the ray reaches before the
/// best hit so far have their triangles tested. Only intersections whose
/// distance lies in `range` [near, far] count, so surfaces the camera clips
/// are transparent and the search continues behind them.
pub fn pick<'a>(
    nodes: &[Node],
    origin: [f64; 3],
    direction: [f64; 3],
    range: [f64; 2],
    mesh: impl Fn(&str) -> Option<MeshView<'a>>,
    skip: impl Fn(&Node) -> bool,
) -> Option<Hit> {
    let length = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
    let [near, far] = range;
    if !length.is_finite()
        || length == 0.
        || origin.iter().any(|v| !v.is_finite())
        || near.is_nan()
        || far.is_nan()
        || near > far
    {
        return None;
    }
    let d = direction.map(|v| v / length);
    let mut best: Option<Hit> = None;
    for (index, node) in nodes.iter().enumerate() {
        if skip(node) {
            continue;
        }
        let Some(MeshView {
            vertices,
            bounds: (low, high),
        }) = mesh(&node.mesh)
        else {
            continue;
        };
        let Some(inv) = inverse_affine(&node.matrix) else {
            continue;
        };
        // Local ray with an unnormalized direction keeps `t` in world metres.
        let (lo, ld) = (transform64(&inv, origin, 1.), transform64(&inv, d, 0.));
        let limit = best.map_or(far, |b| b.distance);
        if ray_box(lo, ld, low, high, limit).is_none() {
            continue;
        }
        let mut nearest = f64::INFINITY;
        let mut nearest_tri: Option<[[f64; 3]; 3]> = None;
        for tri in vertices.as_chunks::<{ crate::VERTEX_FLOATS * 3 }>().0 {
            let v = std::array::from_fn(|i| {
                std::array::from_fn(|k| f64::from(tri[i * crate::VERTEX_FLOATS + k]))
            });
            if let Some(t) = ray_triangle(lo, ld, v).filter(|t| *t >= near) {
                if t < nearest {
                    nearest = t;
                    nearest_tri = Some(v);
                }
            }
        }
        if nearest < limit {
            let normal = nearest_tri
                .and_then(|v| {
                    let w0 = transform(&node.matrix, v[0], 1.);
                    let w1 = transform(&node.matrix, v[1], 1.);
                    let w2 = transform(&node.matrix, v[2], 1.);
                    let e1 = [w1[0] - w0[0], w1[1] - w0[1], w1[2] - w0[2]];
                    let e2 = [w2[0] - w0[0], w2[1] - w0[1], w2[2] - w0[2]];
                    let c = [
                        e1[1] * e2[2] - e1[2] * e2[1],
                        e1[2] * e2[0] - e1[0] * e2[2],
                        e1[0] * e2[1] - e1[1] * e2[0],
                    ];
                    let len = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
                    if !len.is_finite() || len <= 1e-12 {
                        return None;
                    }
                    let mut unit = c.map(|x| x / len);
                    if unit[0] * d[0] + unit[1] * d[1] + unit[2] * d[2] > 0. {
                        unit = unit.map(|x| -x);
                    }
                    Some(unit)
                })
                .unwrap_or([0., 1., 0.]);
            best = Some(Hit {
                node: index,
                distance: nearest,
                point: std::array::from_fn(|k| origin[k] + d[k] * nearest),
                normal,
            });
        }
    }
    best
}

/// World bounds of `nodes` (their cached mesh boxes transformed), or `None`
/// when no node's mesh resolves. Constant work per node.
pub fn world_bounds<'a>(
    nodes: impl IntoIterator<Item = &'a Node>,
    bounds: impl Fn(&str) -> Option<Bounds>,
) -> Option<Bounds> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for node in nodes {
        let Some((a, b)) = bounds(&node.mesh) else {
            continue;
        };
        for corner in 0..8 {
            let p = [
                if corner & 1 == 0 { a[0] } else { b[0] },
                if corner & 2 == 0 { a[1] } else { b[1] },
                if corner & 4 == 0 { a[2] } else { b[2] },
            ];
            let w = transform(&node.matrix, p, 1.);
            for k in 0..3 {
                low[k] = low[k].min(w[k]);
                high[k] = high[k].max(w[k]);
            }
        }
    }
    low[0].is_finite().then_some((low, high))
}

/// Deterministic occlusion-scored 3D camera framing pose in scene metres (+Y up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FramePose {
    pub target_m: [f64; 3],
    pub extent_m: f64,
    pub yaw_rad: f64,
    pub pitch_rad: f64,
    pub distance_m: f64,
    pub occluded: bool,
    pub visible_probes: u8,
    pub total_probes: u8,
}

/// Contextual hints guiding candidate camera viewpoint generation for [`frame_entity`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameHints {
    /// Viewport aspect ratio (`width / height`). Non-finite or `<= 0` defaults to `1.0`.
    pub aspect: f64,
    /// Optional world-space horizontal vector `[fx, fz]` pointing out of the
    /// target's front face (for example, local `-Z` rotated by asset yaw).
    pub preferred_front_xz: Option<[f64; 2]>,
    /// Optional world-space horizontal `[cx, cz]` centroid of the host room interior.
    pub room_centroid_xz: Option<[f64; 2]>,
    /// Optional explicit world-space bounding box override (e.g., for framing a
    /// room polygon that has no single mesh node).
    pub target_bounds: Option<Bounds>,
}

/// Orbit distance that fits a bounding sphere of `extent_m` metres inside a
/// viewport of `aspect` (`width / height`) with 15% margin, matching
/// `Camera3D.framingDistance`.
pub fn framing_distance(extent_m: f64, aspect: f64) -> f64 {
    let half = std::f64::consts::FRAC_PI_6;
    let narrow = if aspect.is_finite() && aspect > 0.0 && aspect < 1.0 {
        (half.tan() * aspect).atan()
    } else {
        half
    };
    let eff = if extent_m.is_finite() {
        extent_m.max(0.25)
    } else {
        0.25
    };
    (eff * 1.15 / narrow.sin()).max(0.15)
}

/// Resolves the selectable entity UUID carried by a scene node id, including
/// architectural construction bodies (`body:<uuid>:*`) and staircases
/// (`stair:<uuid>:*`) in addition to walls, openings, and assets.
pub fn target_entity_id(id: &str) -> Option<Uuid> {
    if let Some((kind, uuid)) = node_entity(id) {
        return (kind != EntityKind::Structure).then_some(uuid);
    }
    let mut parts = id.split(':');
    let prefix = parts.next()?;
    let second = parts.next()?;
    if matches!(prefix, "body" | "stair") {
        return Uuid::parse_str(second).ok();
    }
    None
}

fn normalize_rad(mut angle: f64) -> f64 {
    while angle > std::f64::consts::PI {
        angle -= std::f64::consts::TAU;
    }
    while angle <= -std::f64::consts::PI {
        angle += std::f64::consts::TAU;
    }
    angle
}

fn angle_diff_abs(a: f64, b: f64) -> f64 {
    normalize_rad(a - b).abs()
}

fn unit_xz(v: [f64; 2]) -> Option<[f64; 2]> {
    if !v[0].is_finite() || !v[1].is_finite() {
        return None;
    }
    let len = v[0].hypot(v[1]);
    if !len.is_finite() || len <= 1e-6 {
        return None;
    }
    Some([v[0] / len, v[1] / len])
}

/// Selects a deterministic, occlusion-scored 3D orbit camera pose for
/// `target_ids` in `nodes`.
///
/// Generates ordered candidate viewpoints from:
/// 1. the target's front normal (`preferred_front_xz`),
/// 2. the vector toward the host room interior (`room_centroid_xz`),
/// 3. the architectural 3/4 default azimuth (`0.62 rad`) and 6 evenly spaced
///    azimuths across low under-stair/under-slab (`12°`), interior (`22°`, `32°`),
///    and high dollhouse (`45°`) elevations.
///
/// Each candidate is scored by raycasting from `target_m` outward (pulling the
/// camera inside compact rooms clear of walls when safe) and from the camera eye
/// back to 5 target visibility probes (center + 4 inset corners), skipping target
/// nodes, transparent glass/ghost surfaces, and `shadow:`/`ghost:` overlays.
///
/// When no unobstructed viewpoint exists (for example, an object sealed inside a
/// tight enclosed closet), returns the best fallback pose with `occluded: true`
/// so callers can fall back cleanly to 2D framing on the entity's level.
pub fn frame_entity<'a>(
    nodes: &[Node],
    target_ids: &HashSet<Uuid>,
    hints: FrameHints,
    mesh: impl Fn(&str) -> Option<MeshView<'a>>,
    skip_occluder: impl Fn(&Node) -> bool,
) -> Option<FramePose> {
    let (low, high) = match hints.target_bounds {
        Some((lo, hi))
            if lo.iter().all(|v| v.is_finite())
                && hi.iter().all(|v| v.is_finite())
                && (0..3).all(|k| lo[k] <= hi[k]) =>
        {
            (lo, hi)
        }
        Some(_) => return None,
        None => {
            if target_ids.is_empty() {
                return None;
            }
            let target_nodes = nodes.iter().filter(|n| {
                !n.id.starts_with("shadow:")
                    && !n.id.starts_with("ghost:")
                    && target_entity_id(&n.id).is_some_and(|id| target_ids.contains(&id))
            });
            world_bounds(target_nodes, |k| mesh(k).map(|m| m.bounds))?
        }
    };

    let target_m: [f64; 3] = std::array::from_fn(|k| (low[k] + high[k]) * 0.5);
    let half: [f64; 3] = std::array::from_fn(|k| ((high[k] - low[k]) * 0.5).max(0.0));
    let extent_m = (half[0] * half[0] + half[1] * half[1] + half[2] * half[2]).sqrt();
    if !extent_m.is_finite() || target_m.iter().any(|v| !v.is_finite()) {
        return None;
    }

    let aspect = if hints.aspect.is_finite() && hints.aspect > 0.0 {
        hints.aspect
    } else {
        1.0
    };
    let base_dist = framing_distance(extent_m, aspect);
    let min_safe_dist = (extent_m * 1.35).max(0.75).min(base_dist);

    // 5 visibility probes strictly inside the target AABB (center + 4 inset corners)
    // so probes never graze an adjacent wall or floor slab.
    let inset: [f64; 3] = std::array::from_fn(|k| half[k] * 0.6);
    let probes: [[f64; 3]; 5] = [
        target_m,
        [
            target_m[0] - inset[0],
            target_m[1] + inset[1],
            target_m[2] - inset[2],
        ],
        [
            target_m[0] + inset[0],
            target_m[1] + inset[1],
            target_m[2] + inset[2],
        ],
        [
            target_m[0] - inset[0],
            target_m[1] - inset[1],
            target_m[2] + inset[2],
        ],
        [
            target_m[0] + inset[0],
            target_m[1] - inset[1],
            target_m[2] - inset[2],
        ],
    ];

    let mut candidates: Vec<(f64, f64, f64)> = Vec::with_capacity(28);
    let mut push_cand = |yaw: f64, pitch: f64, bonus: f64| {
        let yaw = normalize_rad(yaw);
        let pitch = pitch.clamp(MIN_FRAME_PITCH_RAD, MAX_FRAME_PITCH_RAD);
        if !candidates
            .iter()
            .any(|&(cy, cp, _)| angle_diff_abs(cy, yaw) < 0.03 && (cp - pitch).abs() < 0.03)
        {
            candidates.push((yaw, pitch, bonus));
        }
    };

    // 1. Object front normal (-Z in local space) when known.
    let front_yaw = hints
        .preferred_front_xz
        .and_then(unit_xz)
        .map(|[fx, fz]| fx.atan2(fz));
    if let Some(fy) = front_yaw {
        push_cand(fy, 28.0_f64.to_radians(), 0.28);
        push_cand(fy, 20.0_f64.to_radians(), 0.26);
        push_cand(fy, 12.0_f64.to_radians(), 0.23);
        push_cand(fy, 38.0_f64.to_radians(), 0.20);
    }

    // 2. Host room interior centroid vector when clearly separated from target.
    let room_yaw = hints.room_centroid_xz.and_then(|[cx, cz]| {
        let dx = cx - target_m[0];
        let dz = cz - target_m[2];
        if dx.is_finite() && dz.is_finite() && dx.hypot(dz) > 0.15 {
            Some(dx.atan2(dz))
        } else {
            None
        }
    });
    if let Some(ry) = room_yaw {
        push_cand(ry, 30.0_f64.to_radians(), 0.25);
        push_cand(ry, 20.0_f64.to_radians(), 0.23);
        push_cand(ry, 12.0_f64.to_radians(), 0.20);
        push_cand(ry, 42.0_f64.to_radians(), 0.18);
    }

    // 3. Default architectural 3/4 view (preferred when open-space framing has no
    //    object front or room centroid hints).
    push_cand(DEFAULT_FRAME_YAW_RAD, DEFAULT_FRAME_PITCH_RAD, 0.12);

    // 4. Six evenly spaced azimuths across interior (30°, 20°) and low
    //    under-staircase/under-slab (12°) elevations.
    for step in 0..6 {
        let az = (step as f64) * (std::f64::consts::TAU / 6.0);
        push_cand(az, 30.0_f64.to_radians(), 0.06);
        push_cand(az, 20.0_f64.to_radians(), 0.05);
        push_cand(az, 12.0_f64.to_radians(), 0.03);
    }

    // 5. High dollhouse 45° viewpoints (and steeper 58° overhead views when framing
    //    an open room polygon so surrounding walls never block the room interior).
    push_cand(DEFAULT_FRAME_YAW_RAD, 45.0_f64.to_radians(), 0.04);
    if hints.target_bounds.is_some() {
        push_cand(DEFAULT_FRAME_YAW_RAD, 58.0_f64.to_radians(), 0.07);
        for step in 0..4 {
            let az = (step as f64) * std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_4;
            push_cand(az, 58.0_f64.to_radians(), 0.05);
        }
    }
    if let Some(fy) = front_yaw {
        push_cand(fy, 45.0_f64.to_radians(), 0.09);
    }
    if let Some(ry) = room_yaw {
        push_cand(ry, 45.0_f64.to_radians(), 0.08);
    }
    for step in 0..4 {
        let az = (step as f64) * std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_4;
        push_cand(az, 45.0_f64.to_radians(), 0.02);
    }

    let is_skipped_for_occlusion = |node: &Node| -> bool {
        if skip_occluder(node)
            || node.transparent
            || node.id.starts_with("shadow:")
            || node.id.starts_with("ghost:")
        {
            return true;
        }
        target_entity_id(&node.id).is_some_and(|id| target_ids.contains(&id))
    };

    let mut best: Option<(bool, f64, FramePose)> = None;
    for (yaw, pitch, bonus) in candidates {
        let dir_to_eye = [
            pitch.cos() * yaw.sin(),
            pitch.sin(),
            pitch.cos() * yaw.cos(),
        ];

        // Outward clearance check from target center toward desired eye position.
        // If an enclosing wall/slab sits closer than `base_dist`, pull inside the
        // room by 0.25 m clear of that surface whenever >= `min_safe_dist`.
        let outward_hit = pick(
            nodes,
            target_m,
            dir_to_eye,
            [0.02, base_dist + 0.15],
            &mesh,
            is_skipped_for_occlusion,
        );
        let (dist, eye_blocked) = match outward_hit {
            None => (base_dist, false),
            Some(hit) if hit.distance >= base_dist + 0.05 => (base_dist, false),
            Some(hit) => {
                // Keep at least 0.25 m perpendicular clearance from the hit wall/slab
                // so oblique corner angles never tuck the camera frustum into a corner.
                let cos_inc = (hit.normal[0] * dir_to_eye[0]
                    + hit.normal[1] * dir_to_eye[1]
                    + hit.normal[2] * dir_to_eye[2])
                    .abs()
                    .clamp(0.35, 1.0);
                let clearance_along_ray = 0.25 / cos_inc;
                let pulled = hit.distance - clearance_along_ray;
                if pulled >= min_safe_dist {
                    (pulled.min(base_dist), false)
                } else {
                    (base_dist, true)
                }
            }
        };

        let eye: [f64; 3] = std::array::from_fn(|k| target_m[k] + dist * dir_to_eye[k]);
        let mut visible_probes: u8 = 0;
        let mut center_visible = false;
        for (idx, probe) in probes.iter().enumerate() {
            let v: [f64; 3] = std::array::from_fn(|k| probe[k] - eye[k]);
            let d_probe = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if !d_probe.is_finite() || d_probe <= 0.05 {
                continue;
            }
            let max_t = (d_probe - 0.03).max(0.01);
            let blocked = pick(
                nodes,
                eye,
                v,
                [0.01, max_t],
                &mesh,
                is_skipped_for_occlusion,
            )
            .is_some();
            if !blocked {
                visible_probes += 1;
                if idx == 0 {
                    center_visible = true;
                }
            }
        }

        let unobstructed = !eye_blocked && center_visible && visible_probes >= 3;
        let pull_penalty = 0.35 * (1.0 - (dist / base_dist).clamp(0.0, 1.0));
        let score = if unobstructed {
            (f64::from(visible_probes) / 5.0) + bonus - pull_penalty
        } else {
            (if !eye_blocked { 0.5 } else { 0.0 }) + (f64::from(visible_probes) / 5.0) + bonus
        };

        let pose = FramePose {
            target_m,
            extent_m,
            yaw_rad: yaw,
            pitch_rad: pitch,
            distance_m: dist,
            occluded: !unobstructed,
            visible_probes,
            total_probes: 5,
        };
        let is_better = match best {
            None => true,
            Some((best_ok, best_score, _)) => {
                (unobstructed && !best_ok) || (unobstructed == best_ok && score > best_score)
            }
        };
        if is_better {
            best = Some((unobstructed, score, pose));
        }
    }

    best.map(|(_, _, pose)| pose)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [f64; 2] = [0., f64::INFINITY];

    fn cube_view(cube: &[f32]) -> MeshView<'_> {
        MeshView {
            vertices: cube,
            bounds: mesh_bounds(cube).unwrap(),
        }
    }

    fn cube_node(id: &str, at: [f32; 3], scale: [f32; 3]) -> Node {
        let mut matrix = [0f32; 16];
        matrix[0] = scale[0];
        matrix[5] = scale[1];
        matrix[10] = scale[2];
        matrix[12..15].copy_from_slice(&at);
        matrix[15] = 1.;
        Node {
            id: id.into(),
            mesh: "builtin:cube".into(),
            matrix,
            normal_matrix: [0.; 9],
            color: [1.; 4],
            transparent: false,
        }
    }

    #[test]
    fn node_ids_map_to_their_entities() {
        let id = Uuid::from_u128(7);
        assert_eq!(
            node_entity(&format!("wall:{id}:0:1")),
            Some((EntityKind::Wall, id))
        );
        for prefix in ["frame", "door", "window", "lintel", "recess"] {
            assert_eq!(
                node_entity(&format!("{prefix}:{id}:0")),
                Some((EntityKind::Opening, id))
            );
        }
        assert_eq!(node_entity(&id.to_string()), Some((EntityKind::Asset, id)));
        assert_eq!(
            node_entity(&format!("floor:{id}:3")),
            Some((EntityKind::Structure, id))
        );
        assert_eq!(node_entity("geometry:x"), None);
        assert_eq!(node_entity("nonsense"), None);
    }

    #[test]
    fn the_nearest_surface_wins_and_skipped_nodes_are_transparent_to_rays() {
        let cube = crate::cube();
        let view = cube_view(&cube);
        let mesh = |k: &str| (k == "builtin:cube").then_some(view);
        let nodes = [
            cube_node("far", [0., 0., -10.], [2., 2., 2.]),
            cube_node("near", [0., 0., -5.], [1., 3., 1.]),
        ];
        let hit = pick(&nodes, [0., 1., 0.], [0., 0., -1.], ALL, mesh, |_| false).unwrap();
        assert_eq!(hit.node, 1);
        assert!((hit.distance - 4.5).abs() < 1e-9);
        assert!((hit.point[2] + 4.5).abs() < 1e-9);
        let hit = pick(&nodes, [0., 1., 0.], [0., 0., -2.], ALL, mesh, |n| {
            n.id == "near"
        })
        .unwrap();
        assert_eq!(hit.node, 0);
        assert!((hit.distance - 9.).abs() < 1e-9, "direction is normalized");
        assert!(pick(&nodes, [5., 1., 0.], [0., 0., -1.], ALL, mesh, |_| false).is_none());
        assert!(pick(&nodes, [0., 1., 0.], [0., 0., 0.], ALL, mesh, |_| false).is_none());
        assert!(
            pick(&nodes, [f64::NAN, 1., 0.], [0., 0., -1.], ALL, mesh, |_| {
                false
            })
            .is_none()
        );
    }

    #[test]
    fn rotated_and_scaled_nodes_use_their_exact_triangles() {
        let cube = crate::cube();
        let view = cube_view(&cube);
        let mesh = |_: &str| Some(view);
        // A 4 m × 0.2 m wall turned 90° about Y: long along Z, thin along X.
        let (s, c) = (1f32, 0f32);
        let mut node = cube_node("wall", [0., 0., -6.], [1., 1., 1.]);
        node.matrix[..12].copy_from_slice(&[
            c * 4.,
            0.,
            -s * 4.,
            0.,
            0.,
            2.5,
            0.,
            0.,
            s * 0.2,
            0.,
            c * 0.2,
            0.,
        ]);
        let nodes = [node];
        assert!(pick(&nodes, [0.5, 1., 0.], [0., 0., -1.], ALL, mesh, |_| false).is_none());
        let hit = pick(&nodes, [0.05, 1., 0.], [0., 0., -1.], ALL, mesh, |_| false).unwrap();
        assert!((hit.distance - 4.).abs() < 1e-9);
        let (low, high) = world_bounds(&nodes, |_| Some(view.bounds)).unwrap();
        for (a, b) in low.into_iter().zip([-0.1, 0., -8.]) {
            assert!((a - b).abs() < 1e-6);
        }
        for (a, b) in high.into_iter().zip([0.1, 2.5, -4.]) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn the_inverse_round_trips_a_general_pose() {
        let (m, _) =
            crate::asset_pose::matrices([1.5, 0.3, -2.], [0.8, 1.2, 0.5], [10., 25., 70.], 1.3);
        let inv = inverse_affine(&m).unwrap();
        for p in [[0.3, -0.2, 0.9], [-1., 2., 0.], [0.; 3]] {
            let back = transform64(&inv, transform(&m, p, 1.), 1.);
            for k in 0..3 {
                assert!((back[k] - p[k]).abs() < 1e-5, "{back:?} vs {p:?}");
            }
        }
    }

    #[test]
    fn clipped_surfaces_are_transparent_and_the_search_continues_behind() {
        let cube = crate::cube();
        let view = cube_view(&cube);
        let nodes = [
            cube_node("near", [0., 0., -0.5], [0.2, 2., 0.01]),
            cube_node("far", [0., 0., -5.], [1., 2., 1.]),
        ];
        let hit = |range| {
            pick(
                &nodes,
                [0., 1., 0.],
                [0., 0., -1.],
                range,
                |_| Some(view),
                |_| false,
            )
        };
        assert_eq!(hit(ALL).unwrap().node, 0);
        // A near plane at 0.6 m clips the thin panel; the far box shows.
        let behind = hit([0.6, f64::INFINITY]).unwrap();
        assert_eq!(behind.node, 1);
        assert!((behind.distance - 4.5).abs() < 1e-9);
        // A far plane before the box hides it as well.
        assert!(hit([0.6, 4.]).is_none());
        assert!(hit([1., 0.5]).is_none(), "an empty range never hits");
    }

    #[test]
    fn singular_matrices_never_hit() {
        let cube = crate::cube();
        let nodes = [cube_node("flat", [0., 0., -5.], [1., 0., 1.])];
        assert!(pick(
            &nodes,
            [0., 0., 0.],
            [0., 0., -1.],
            ALL,
            |_| Some(cube_view(&cube)),
            |_| false
        )
        .is_none());
    }

    #[test]
    fn hit_normals_reflect_world_orientation_and_face_the_ray() {
        let cube = crate::cube();
        let view = cube_view(&cube);
        let mesh = |_: &str| Some(view);

        // Top face of a horizontal box: normal points +Y.
        let floor = [cube_node("floor", [0., -0.2, 0.], [4., 0.2, 4.])];
        let top = pick(&floor, [0., 3., 0.], [0., -1., 0.], ALL, mesh, |_| false).unwrap();
        assert!((top.normal[0]).abs() < 1e-6);
        assert!((top.normal[1] - 1.).abs() < 1e-6);
        assert!((top.normal[2]).abs() < 1e-6);

        // Front and back vertical faces of a wall rotated 90° about Y: normals +/-X.
        let mut wall = cube_node("wall", [0., 0., 0.], [1., 1., 1.]);
        wall.matrix[..12].copy_from_slice(&[0., 0., -4., 0., 0., 2.5, 0., 0., 0.2, 0., 0., 0.]);
        let nodes = [wall];
        let from_pos_x = pick(&nodes, [2., 1., 0.], [-1., 0., 0.], ALL, mesh, |_| false).unwrap();
        assert!((from_pos_x.normal[0] - 1.).abs() < 1e-6);
        assert!(from_pos_x.normal[1].abs() < 1e-6);
        assert!(from_pos_x.normal[2].abs() < 1e-6);

        let from_neg_x = pick(&nodes, [-2., 1., 0.], [1., 0., 0.], ALL, mesh, |_| false).unwrap();
        assert!((from_neg_x.normal[0] + 1.).abs() < 1e-6);
        assert!(from_neg_x.normal[1].abs() < 1e-6);
        assert!(from_neg_x.normal[2].abs() < 1e-6);
    }

    #[test]
    fn frame_entity_corner_appliance_picks_unobstructed_interior_view() {
        let cube = crate::cube();
        let view = cube_view(&cube);
        let mesh = |_: &str| Some(view);

        let fridge_id = Uuid::from_u128(101);
        let north_wall_id = Uuid::from_u128(102);
        let west_wall_id = Uuid::from_u128(103);
        let floor_id = Uuid::from_u128(104);

        // North wall along z = 0 (thickness 0.2 m, height 2.6 m, x in [0, 5]),
        // West wall along x = 0 (thickness 0.2 m, height 2.6 m, z in [0, 4]).
        // Fridge tucked in corner at x = 0.5, z = 0.45 (0.8 m x 1.8 m x 0.7 m)
        // facing into the room (+Z, so eye should sit in +X/+Z room interior!).
        let nodes = [
            cube_node(
                &format!("wall:{north_wall_id}:0:0"),
                [2.5, 0., 0.],
                [5., 2.6, 0.2],
            ),
            cube_node(
                &format!("wall:{west_wall_id}:0:0"),
                [0., 0., 2.0],
                [0.2, 2.6, 4.],
            ),
            cube_node(
                &format!("floor:{floor_id}:0"),
                [2.5, -0.2, 2.0],
                [5., 0.2, 4.],
            ),
            cube_node(&fridge_id.to_string(), [0.55, 0., 0.5], [0.8, 1.8, 0.7]),
        ];

        let target = HashSet::from([fridge_id]);
        let pose = frame_entity(
            &nodes,
            &target,
            FrameHints {
                aspect: 16.0 / 9.0,
                preferred_front_xz: Some([0.0, 1.0]), // facing +Z into room
                room_centroid_xz: Some([2.5, 2.0]),
                target_bounds: None,
            },
            mesh,
            |_| false,
        )
        .expect("pose computed");

        assert!(
            !pose.occluded,
            "corner fridge must have unobstructed interior pose"
        );
        assert!(pose.visible_probes >= 4);
        // Camera eye must sit strictly inside the +X/+Z interior (never behind north or west wall!).
        let eye = [
            pose.target_m[0] + pose.distance_m * pose.pitch_rad.cos() * pose.yaw_rad.sin(),
            pose.target_m[1] + pose.distance_m * pose.pitch_rad.sin(),
            pose.target_m[2] + pose.distance_m * pose.pitch_rad.cos() * pose.yaw_rad.cos(),
        ];
        assert!(eye[0] > 0.2, "eye landed behind west wall: eye={eye:?}");
        assert!(eye[2] > 0.2, "eye landed behind north wall: eye={eye:?}");

        // Ray from chosen camera eye to target center must hit the fridge itself, never a wall!
        let to_target = [
            pose.target_m[0] - eye[0],
            pose.target_m[1] - eye[1],
            pose.target_m[2] - eye[2],
        ];
        let first_hit = pick(&nodes, eye, to_target, ALL, mesh, |_| false).expect("hits target");
        assert_eq!(
            nodes[first_hit.node].id,
            fridge_id.to_string(),
            "first surface along view ray must be the target fridge, not an occluding wall"
        );
    }

    #[test]
    fn frame_entity_under_staircase_avoids_stair_soffit_occlusion() {
        let cube = crate::cube();
        let view = cube_view(&cube);
        let mesh = |_: &str| Some(view);

        let washer_id = Uuid::from_u128(201);
        let stair_id = Uuid::from_u128(202);
        let back_wall_id = Uuid::from_u128(203);

        // Washer (0.6 x 0.85 x 0.6 m) sitting underneath an overhead stair landing/soffit
        // at y in [1.08, 1.28] spanning x in [-1.5, 1.5], z in [-1.5, 1.5], plus a back wall at z = -0.6.
        // Any high 28°–45° orbit pose shoots straight through the stair slab above.
        let nodes = [
            cube_node(
                &format!("stair:{stair_id}:0:0"),
                [0., 1.08, 0.],
                [3.0, 0.2, 3.0],
            ),
            cube_node(
                &format!("wall:{back_wall_id}:0:0"),
                [0., 0., -0.6],
                [3.0, 2.5, 0.2],
            ),
            cube_node(&washer_id.to_string(), [0., 0., 0.], [0.6, 0.85, 0.6]),
        ];

        let target = HashSet::from([washer_id]);
        let pose = frame_entity(
            &nodes,
            &target,
            FrameHints {
                aspect: 4.0 / 3.0,
                preferred_front_xz: Some([0.0, 1.0]),
                room_centroid_xz: Some([0.0, 2.5]),
                target_bounds: None,
            },
            mesh,
            |_| false,
        )
        .expect("pose computed");

        assert!(
            !pose.occluded,
            "under-staircase washer must select a low unobstructed pose"
        );
        assert!(
            pose.pitch_rad < 25.0_f64.to_radians(),
            "expected low clearance pitch under stair slab, got {:.1}°",
            pose.pitch_rad.to_degrees()
        );
        let eye = [
            pose.target_m[0] + pose.distance_m * pose.pitch_rad.cos() * pose.yaw_rad.sin(),
            pose.target_m[1] + pose.distance_m * pose.pitch_rad.sin(),
            pose.target_m[2] + pose.distance_m * pose.pitch_rad.cos() * pose.yaw_rad.cos(),
        ];
        assert!(
            eye[2] > 0.2,
            "eye must stay in front of back wall: eye={eye:?}"
        );
        let to_target = [
            pose.target_m[0] - eye[0],
            pose.target_m[1] - eye[1],
            pose.target_m[2] - eye[2],
        ];
        let first_hit = pick(&nodes, eye, to_target, ALL, mesh, |_| false).expect("hits washer");
        assert_eq!(nodes[first_hit.node].id, washer_id.to_string());
    }

    #[test]
    fn frame_entity_sealed_closet_reports_occluded_for_2d_fallback() {
        let cube = crate::cube();
        let view = cube_view(&cube);
        let mesh = |_: &str| Some(view);

        let item_id = Uuid::from_u128(301);
        let w1 = Uuid::from_u128(302);
        let w2 = Uuid::from_u128(303);
        let w3 = Uuid::from_u128(304);
        let w4 = Uuid::from_u128(305);
        let ceil = Uuid::from_u128(306);

        // 0.9 m x 0.9 m sealed box surrounded by opaque walls + ceiling.
        let nodes = [
            cube_node(&format!("wall:{w1}:0:0"), [0., 0., -0.5], [1.2, 2.2, 0.1]),
            cube_node(&format!("wall:{w2}:0:0"), [0., 0., 0.5], [1.2, 2.2, 0.1]),
            cube_node(&format!("wall:{w3}:0:0"), [-0.5, 0., 0.], [0.1, 2.2, 1.2]),
            cube_node(&format!("wall:{w4}:0:0"), [0.5, 0., 0.], [0.1, 2.2, 1.2]),
            cube_node(&format!("ceiling:{ceil}:0"), [0., 1.8, 0.], [1.2, 0.1, 1.2]),
            cube_node(&item_id.to_string(), [0., 0., 0.], [0.5, 0.8, 0.5]),
        ];

        let target = HashSet::from([item_id]);
        let pose = frame_entity(
            &nodes,
            &target,
            FrameHints {
                aspect: 1.0,
                ..Default::default()
            },
            mesh,
            |_| false,
        )
        .expect("pose returned");
        assert!(
            pose.occluded,
            "sealed tight closet with no unobstructed 3D viewpoint must set occluded=true"
        );
    }
}
