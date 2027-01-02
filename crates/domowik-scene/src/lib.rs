//! Renderer-neutral 3D scene derived from the authoritative document.
//! World coordinates are metres, +Y vertical, plan (x,y) maps to world (x,-z).
//! Geometry is origin-rebased for float32 GPU precision. This crate owns no GPU,
//! platform, network or document session. Camera state never enters this API.
//! Imported geometry is supplied through a digest-keyed caller cache; missing
//! models receive diagnostic boxes. See BEHAVIOR-SPEC §11 and issue-0078 evidence.

use domowik_format::{Document, Point, Side};
use domowik_geometry::{polygon::Polygon, walls};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub mod asset_pose;
pub mod change_set;
pub mod pick;
pub mod usd;

pub use change_set::{
    classify_document_diff, classify_document_diff_with_origin, origin_within_envelope,
    SceneChangeSet, ORIGIN_REBASE_THRESHOLD_MM,
};

/// `f32`s per mesh vertex: position xyz, normal xyz, rgba.
pub const VERTEX_FLOATS: usize = 10;

/// Built-in mesh key for wall segments (same unit cube geometry as `builtin:cube`,
/// distinguished so renderers can shade horizontal architectural wall cut-tops).
pub const WALL_MESH: &str = "builtin:wall";
/// Built-in mesh key for soft planar floor contact shadows under floor-standing assets.
pub const CONTACT_SHADOW_MESH: &str = "builtin:contact_shadow";
/// Vertical lift of contact shadows above the supporting floor or host surface, in metres.
pub const CONTACT_SHADOW_LIFT_M: f64 = 0.0015;
/// Outward normal offset for wall finish region quads above the host wall face, in millimetres.
pub const WALL_FINISH_OFFSET_MM: f64 = 0.5;
/// Peak opacity multiplier for contact shadow nodes (multiplied by level alpha and vertex alpha).
pub const CONTACT_SHADOW_ALPHA: f32 = 0.28;

/// Display-space wall finish when no explicit per-wall colour is stored.
/// Light warm beige (#E8DCC4); the technical 2D plan keeps its own ink default.
const DEFAULT_WALL_COLOR: domowik_format::appearance::RgbColor =
    domowik_format::appearance::RgbColor([232, 220, 196]);
/// Display-space floor finish when no resolved room floor style is stored.
const DEFAULT_FLOOR_RGB: [f32; 3] = [0.72, 0.67, 0.57];
const DEFAULT_FLOOR_HEX: &str = "#B8AB91";
/// Display-space window sill finish when no explicit sill colour is stored.
const DEFAULT_SILL_RGB: [f32; 3] = [0.93, 0.92, 0.89];
/// Display-space ceiling finish when ceilings are enabled.
const DEFAULT_CEILING_RGB: [f32; 3] = [0.95, 0.95, 0.94];

/// Optional view switches for [`build_with_options`] / [`build_with_floors_and_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BuildOptions {
    /// Include room ceiling slabs at `level.elevation_mm + level.default_ceiling_height_mm`.
    pub show_ceilings: bool,
}

/// Explicit procedural surface finish descriptor attached to floor finish
/// zones and wall finish regions, replacing colour heuristics without
/// overloading negative texture-layer sentinels (`-2`/`-3`).
///
/// Surface-local coordinates in metres are defined deterministically from
/// mesh-local vertex positions via [`Self::uv_at`]:
/// - Floor finish zones: plan-space XZ in metres (`u = x`, `v = -z`).
/// - Wall finish regions: wall-local `(along_wall_m, height_m)` in metres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceFinishData {
    pub pattern: domowik_format::finishes::SurfaceFinishPattern,
    /// Physical `[width_m, height_m]` of a tile, plank, mosaic strip, or
    /// mineral speckle scale, in metres (finite and positive).
    pub module_m: [f32; 2],
    /// Joint / grout / bevel seam width in metres (`>= 0.0`).
    pub grout_m: f32,
    /// Display-space sRGB `[r, g, b]` in `[0.0, 1.0]` for grout/joints.
    pub grout_color: [f32; 3],
    /// Optional secondary display-space sRGB `[r, g, b]` for multi-tone
    /// patterns (`granite-speckled`, `wood-plank`, `mosaic-linear`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_color: Option<[f32; 3]>,
    /// Pattern orientation in radians counter-clockwise.
    pub rotation_rad: f32,
    /// Surface roughness in `[0.04, 1.0]`.
    pub roughness: f32,
    /// Deterministic visual variation seed.
    pub seed: u32,
    /// True for floor slabs (apply procedural pattern only on the upward top
    /// cap while keeping vertical slab edges solid); false for wall quads.
    pub floor_top_only: bool,
    /// Mesh-space UV origin in metres.
    pub uv_origin: [f32; 3],
    /// Unit mesh-space U axis (metres per unit U).
    pub uv_u_axis: [f32; 3],
    /// Unit mesh-space V axis (metres per unit V).
    pub uv_v_axis: [f32; 3],
}

impl SurfaceFinishData {
    /// Builds renderer-neutral finish metadata from an authoritative
    /// [`domowik_format::finishes::SurfaceFinishSpec`] and planar UV basis.
    pub fn from_spec(
        spec: &domowik_format::finishes::SurfaceFinishSpec,
        floor_top_only: bool,
        uv_origin: [f32; 3],
        uv_u_axis: [f32; 3],
        uv_v_axis: [f32; 3],
    ) -> Result<(Self, [f32; 3]), String> {
        use domowik_format::finishes::SurfaceFinishPattern;
        spec.validate()?;
        let base_rgb = spec.base_rgb()?.rgb();
        let default_module_m = match spec.pattern {
            SurfaceFinishPattern::Solid => [1.0_f32, 1.0],
            SurfaceFinishPattern::CeramicTile => [0.60, 0.60],
            SurfaceFinishPattern::MosaicLinear => [0.15, 0.05],
            SurfaceFinishPattern::GraniteSpeckled => [0.06, 0.06],
            SurfaceFinishPattern::WoodPlank => [1.20, 0.18],
        };
        let module_m = match spec.module_mm {
            Some([w, h]) => [
                ((w / 1000.0) as f32).max(1e-3),
                ((h / 1000.0) as f32).max(1e-3),
            ],
            None => default_module_m,
        };
        let default_grout_m = match spec.pattern {
            SurfaceFinishPattern::Solid | SurfaceFinishPattern::GraniteSpeckled => 0.0_f32,
            SurfaceFinishPattern::CeramicTile => 0.003,
            SurfaceFinishPattern::MosaicLinear => 0.002,
            SurfaceFinishPattern::WoodPlank => 0.0015,
        };
        let grout_m = spec
            .grout_mm
            .map(|g| ((g / 1000.0) as f32).max(0.0))
            .unwrap_or(default_grout_m);
        let grout_color = match spec.grout_rgb()? {
            Some(c) => c.rgb(),
            None => {
                let scale = if spec.pattern == SurfaceFinishPattern::WoodPlank {
                    0.62
                } else {
                    0.78
                };
                base_rgb.map(|c| (c * scale).clamp(0.0, 1.0))
            }
        };
        let secondary_color = spec.palette_rgb()?.first().map(|c| c.rgb());
        let default_roughness = match spec.pattern {
            SurfaceFinishPattern::Solid => 0.78_f32,
            SurfaceFinishPattern::CeramicTile => 0.34,
            SurfaceFinishPattern::MosaicLinear => 0.28,
            SurfaceFinishPattern::GraniteSpeckled => 0.50,
            SurfaceFinishPattern::WoodPlank => 0.54,
        };
        let roughness = spec
            .roughness
            .map(|r| (r as f32).clamp(0.04, 1.0))
            .unwrap_or(default_roughness);
        Ok((
            Self {
                pattern: spec.pattern,
                module_m,
                grout_m,
                grout_color,
                secondary_color,
                rotation_rad: spec.rotation_deg.to_radians() as f32,
                roughness,
                seed: spec.seed,
                floor_top_only,
                uv_origin,
                uv_u_axis,
                uv_v_axis,
            },
            base_rgb,
        ))
    }

    /// Evaluates the surface-local `(u_m, v_m)` coordinate in metres for a
    /// mesh-local vertex position.
    pub fn uv_at(&self, pos: [f32; 3]) -> [f32; 2] {
        let dx = pos[0] - self.uv_origin[0];
        let dy = pos[1] - self.uv_origin[1];
        let dz = pos[2] - self.uv_origin[2];
        [
            dx * self.uv_u_axis[0] + dy * self.uv_u_axis[1] + dz * self.uv_u_axis[2],
            dx * self.uv_v_axis[0] + dy * self.uv_v_axis[1] + dz * self.uv_v_axis[2],
        ]
    }
}

fn room_record_for_polygon<'a>(
    doc: &'a Document,
    level_id: Uuid,
    room: &Polygon,
) -> Option<&'a domowik_format::RoomRecord> {
    use domowik_geometry::arrangement::{classify_point, Containment};
    let mut records: Vec<_> = doc.room_records_on_level(level_id).collect();
    records.sort_by_key(|r| r.id);
    for record in records {
        let seed = record.seed();
        if classify_point(seed, &room.outer) == Containment::Inside
            && room
                .holes
                .iter()
                .all(|hole| classify_point(seed, hole) == Containment::Outside)
        {
            return Some(record);
        }
    }
    None
}

fn room_floor_rgb(doc: &Document, level_id: Uuid, room: &Polygon) -> [f32; 3] {
    if let Some(record) = room_record_for_polygon(doc, level_id, room) {
        if let Some(style_ref) = record.floor_style_ref.as_deref() {
            if let Some(finish) = domowik_format::layout::FloorFinish::resolve(style_ref) {
                return finish.color.rgb();
            }
        }
    }
    DEFAULT_FLOOR_RGB
}

fn room_base_finish_spec(
    record: &domowik_format::RoomRecord,
) -> domowik_format::finishes::SurfaceFinishSpec {
    use domowik_format::finishes::SurfaceFinishSpec;
    if let Some(style_ref) = record.floor_style_ref.as_deref() {
        if let Some(spec) = SurfaceFinishSpec::from_preset(style_ref) {
            return spec;
        }
        if let Some(finish) = domowik_format::layout::FloorFinish::resolve(style_ref) {
            return SurfaceFinishSpec::from_floor_finish(finish);
        }
    }
    SurfaceFinishSpec::solid(DEFAULT_FLOOR_HEX)
}

fn wall_faces_default(alpha: f32) -> [f32; 4] {
    let [r, g, b] = DEFAULT_WALL_COLOR.rgb();
    [r, g, b, alpha]
}

/// Display `[Left, Right]` face colours of a wall, defaults applied.
fn wall_faces(wall: &domowik_format::Wall, alpha: f32) -> [[f32; 4]; 2] {
    domowik_format::appearance::wall_faces(wall).map(|c| {
        let [r, g, b] = c.unwrap_or(DEFAULT_WALL_COLOR).rgb();
        [r, g, b, alpha]
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scene {
    /// Internal presenter update: mesh entries carry names only and must reuse
    /// resident geometry. Ordinary document-derived scenes always set false.
    pub instance_only: bool,
    /// Presenter baseline identity, assigned by the bridge (zero in pure builds).
    pub scene_token: u64,
    /// The bridge's pose-overlay version these node transforms reflect (zero in
    /// pure builds). View queries name it so they match what was drawn.
    pub pose_version: u64,
    pub origin_mm: [f64; 2],
    pub center: [f32; 3],
    pub radius: f32,
    pub nodes: Vec<Node>,
    pub meshes: BTreeMap<String, Vec<f32>>,
    /// Explicit procedural surface finishes keyed by mesh name for disjoint
    /// `floorFinishZones` slabs and opening-cut `wallFinishRegions` quads.
    /// Absent for legacy scenes so serialization stays byte-identical.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub finishes: BTreeMap<String, SurfaceFinishData>,
    pub required_models: Vec<String>,
    pub diagnostics: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub mesh: String,
    pub matrix: [f32; 16],
    pub normal_matrix: [f32; 9],
    pub color: [f32; 4],
    pub transparent: bool,
}

fn matrix(position: [f64; 3], scale: [f64; 3], yaw: f64) -> ([f32; 16], [f32; 9]) {
    let (s, c) = yaw.rem_euclid(360.).to_radians().sin_cos();
    let m = [
        c * scale[0],
        0.,
        -s * scale[0],
        0.,
        0.,
        scale[1],
        0.,
        0.,
        s * scale[2],
        0.,
        c * scale[2],
        0.,
        position[0],
        position[1],
        position[2],
        1.,
    ];
    let n = [
        c / scale[0],
        0.,
        -s / scale[0],
        0.,
        1. / scale[1],
        0.,
        s / scale[2],
        0.,
        c / scale[2],
    ];
    (m.map(|v| v as f32), n.map(|v| v as f32))
}

/// The unit `builtin:cube` mesh: X/Z in [-0.5, 0.5], Y in [0, 1].
pub fn cube() -> Vec<f32> {
    let p = [
        [-0.5, 0., -0.5],
        [0.5, 0., -0.5],
        [0.5, 1., -0.5],
        [-0.5, 1., -0.5],
        [-0.5, 0., 0.5],
        [0.5, 0., 0.5],
        [0.5, 1., 0.5],
        [-0.5, 1., 0.5],
    ];
    let faces = [
        ([0, 3, 2, 1], [0., 0., -1.]),
        ([4, 5, 6, 7], [0., 0., 1.]),
        ([0, 4, 7, 3], [-1., 0., 0.]),
        ([1, 2, 6, 5], [1., 0., 0.]),
        ([3, 7, 6, 2], [0., 1., 0.]),
        ([0, 1, 5, 4], [0., -1., 0.]),
    ];
    let mut out = Vec::new();
    for (f, n) in faces {
        for i in [0, 1, 2, 0, 2, 3] {
            out.extend(p[f[i]]);
            out.extend(n);
            out.extend([1.; 4]);
        }
    }
    out
}

/// Unit horizontal contact-shadow mesh on `Y = 0`, spanning `[-0.5, 0.5]` in X and Z.
///
/// Built from a 9-vertex chamfered inner core (full to high vertex alpha) plus an
/// 8-vertex outer soft feather ring (zero vertex alpha), giving smooth radial alpha
/// falloff across WebGPU, Metal, WebGL2, and OpenGL with zero extra textures.
/// All triangles wind CCW when viewed from `+Y` with normal `[0, 1, 0]`.
pub fn contact_shadow() -> Vec<f32> {
    const RGB: [f32; 3] = [0.06, 0.055, 0.05];
    const NORMAL: [f32; 3] = [0.0, 1.0, 0.0];
    // Chamfered inner core (alpha 0.78) and outer feather perimeter (alpha 0.0),
    // ordered CCW when viewed from +Y.
    const INNER: [[f32; 2]; 8] = [
        [-0.28, -0.36],
        [-0.36, -0.28],
        [-0.36, 0.28],
        [-0.28, 0.36],
        [0.28, 0.36],
        [0.36, 0.28],
        [0.36, -0.28],
        [0.28, -0.36],
    ];
    const OUTER: [[f32; 2]; 8] = [
        [-0.36, -0.50],
        [-0.50, -0.36],
        [-0.50, 0.36],
        [-0.36, 0.50],
        [0.36, 0.50],
        [0.50, 0.36],
        [0.50, -0.36],
        [0.36, -0.50],
    ];
    let mut out = Vec::with_capacity(24 * 3 * VERTEX_FLOATS);
    let mut push = |xz: [f32; 2], alpha: f32| {
        out.extend([xz[0], 0.0, xz[1]]);
        out.extend(NORMAL);
        out.extend([RGB[0], RGB[1], RGB[2], alpha]);
    };
    for i in 0..8 {
        let j = (i + 1) % 8;
        // Core fan triangle
        push([0.0, 0.0], 1.0);
        push(INNER[i], 0.78);
        push(INNER[j], 0.78);
        // Outer soft feather quad (2 triangles)
        push(INNER[i], 0.78);
        push(OUTER[i], 0.0);
        push(OUTER[j], 0.0);

        push(INNER[i], 0.78);
        push(OUTER[j], 0.0);
        push(INNER[j], 0.78);
    }
    out
}

/// Resolved supporting surface for an asset's planar contact shadow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactShadowReceiver {
    /// World-space elevation of the receiving floor or host top surface, in metres.
    pub elevation_m: f64,
    /// True when the shadow rests on an elevated supporting asset's top surface
    /// rather than the host level's floor slab.
    pub on_host_surface: bool,
}

fn contact_shadow_excluded(
    asset: &domowik_format::AssetInstance,
    pose: &asset_pose::Placement,
) -> bool {
    use domowik_format::{AssetAttachment, AssetRole};
    if matches!(
        asset.attachment,
        Some(AssetAttachment::FloorSurface { .. } | AssetAttachment::Ceiling { .. })
    ) {
        return true;
    }
    if matches!(asset.role, Some(AssetRole::Rug | AssetRole::LampCeiling)) {
        return true;
    }
    if let Some(AssetAttachment::Wall { elevation_mm, .. }) = asset.attachment {
        if elevation_mm > 25.0 {
            return true;
        }
    }
    !pose.position_m[1].is_finite()
        || !pose.scale_m[0].is_finite()
        || !pose.scale_m[2].is_finite()
        || pose.scale_m[0] <= 0.0
        || pose.scale_m[2] <= 0.0
}

/// Resolves whether a placed asset should receive a planar contact shadow and
/// the exact world-space elevation of its supporting surface:
///
/// 1. Explicit `supportedBy` attachment: projects onto the supporting host's
///    top surface (`host_top_y`), never onto the distant floor below.
/// 2. Floor-resting asset (within ±50 mm of `level_elevation_mm`): projects
///    onto the host level floor slab.
/// 3. Elevated floor placement (`attachment` is `None` or `Floor`) resting on
///    another asset's top surface on the same level (within `[-20, +50]` mm
///    vertically and within the host's oriented XZ footprint): projects onto
///    that supporting host's top surface.
/// 4. Floating/midair, rug, ceiling, or wall-mounted (>25 mm) assets: `None`.
pub fn resolve_contact_shadow_receiver(
    doc: &Document,
    asset: &domowik_format::AssetInstance,
    pose: &asset_pose::Placement,
    origin_mm: [f64; 2],
    level_elevation_mm: f64,
    height_ratio_for: impl Fn(&domowik_format::AssetInstance) -> f64,
) -> Option<ContactShadowReceiver> {
    use domowik_format::{AssetAttachment, AssetRole};
    if contact_shadow_excluded(asset, pose) {
        return None;
    }
    let host_pose_and_top =
        |host: &domowik_format::AssetInstance| -> Option<(asset_pose::Placement, f64)> {
            let ratio = height_ratio_for(host);
            let safe_ratio = if ratio.is_finite() && ratio > 0.0 {
                ratio
            } else {
                1.0
            };
            let hp =
                asset_pose::placement_in_doc(doc, host, origin_mm, level_elevation_mm, safe_ratio);
            let top_m = hp.position_m[1] + hp.scale_m[1] * safe_ratio;
            if top_m.is_finite() && hp.scale_m[0].is_finite() && hp.scale_m[2].is_finite() {
                Some((hp, top_m))
            } else {
                None
            }
        };

    // 1. Explicit horizontal support attachment (`supportedBy`).
    if let Ok(Some(support)) = asset.support_attachment() {
        let host = doc.asset_instance(support.host_asset_id)?;
        if host.level_id != asset.level_id {
            return None;
        }
        let (_, host_top_m) = host_pose_and_top(host)?;
        let gap_m = pose.position_m[1] - host_top_m;
        return (gap_m.is_finite() && (-0.02..=0.05).contains(&gap_m)).then_some(
            ContactShadowReceiver {
                elevation_m: host_top_m,
                on_host_surface: true,
            },
        );
    }

    // 2. Ordinary floor-resting asset.
    let floor_y_m = level_elevation_mm / 1000.0;
    let above_floor_m = pose.position_m[1] - floor_y_m;
    if above_floor_m.abs() <= 0.05 {
        return Some(ContactShadowReceiver {
            elevation_m: floor_y_m,
            on_host_surface: false,
        });
    }

    // 3. Elevated floor placement resting on a supporting host top surface.
    if matches!(asset.attachment, None | Some(AssetAttachment::Floor)) && above_floor_m > 0.05 {
        let mut best: Option<(f64, Uuid, f64)> = None;
        for cand in doc.asset_instances_on_level(asset.level_id) {
            if cand.id == asset.id
                || matches!(
                    cand.attachment,
                    Some(AssetAttachment::FloorSurface { .. } | AssetAttachment::Ceiling { .. })
                )
                || matches!(cand.role, Some(AssetRole::Rug | AssetRole::LampCeiling))
            {
                continue;
            }
            let Some((cp, cand_top_m)) = host_pose_and_top(cand) else {
                continue;
            };
            let gap_m = pose.position_m[1] - cand_top_m;
            if !gap_m.is_finite() || !(-0.02..=0.05).contains(&gap_m) {
                continue;
            }
            let dx = pose.position_m[0] - cp.position_m[0];
            let dz = pose.position_m[2] - cp.position_m[2];
            let (s, c) = cp.angles_deg[2].rem_euclid(360.0).to_radians().sin_cos();
            let local_x = dx * c - dz * s;
            let local_z = dx * s + dz * c;
            if local_x.abs() <= cp.scale_m[0] * 0.5 + 0.02
                && local_z.abs() <= cp.scale_m[2] * 0.5 + 0.02
            {
                let dist = gap_m.abs();
                let better = match best {
                    None => true,
                    Some((best_dist, best_id, _)) => {
                        dist < best_dist - 1e-6
                            || ((dist - best_dist).abs() <= 1e-6 && cand.id < best_id)
                    }
                };
                if better {
                    best = Some((dist, cand.id, cand_top_m));
                }
            }
        }
        if let Some((_, _, host_top_m)) = best {
            return Some(ContactShadowReceiver {
                elevation_m: host_top_m,
                on_host_surface: true,
            });
        }
    }

    None
}

/// Returns whether a placed asset should receive a planar floor contact shadow.
///
/// Skips floor-covering rugs (`FloorSurface` / `AssetRole::Rug`), ceiling fixtures,
/// wall-mounted items above floor level, and elevated items not resting on the floor.
pub fn should_emit_contact_shadow(
    asset: &domowik_format::AssetInstance,
    pose: &asset_pose::Placement,
    level_elevation_mm: f64,
) -> bool {
    if contact_shadow_excluded(asset, pose) {
        return false;
    }
    let above_floor_m = pose.position_m[1] - level_elevation_mm / 1000.0;
    above_floor_m.abs() <= 0.05
}

/// Model and normal matrices for an asset's planar contact shadow on a resolved
/// [`ContactShadowReceiver`] surface (`receiver.elevation_m + CONTACT_SHADOW_LIFT_M`).
pub fn contact_shadow_matrices_for_receiver(
    pose: &asset_pose::Placement,
    receiver: ContactShadowReceiver,
) -> ([f32; 16], [f32; 9]) {
    let w = pose.scale_m[0];
    let d = pose.scale_m[2];
    let pad = if receiver.on_host_surface {
        (w.min(d) * 0.16).clamp(0.015, 0.10)
    } else {
        (w.min(d) * 0.16).clamp(0.045, 0.16)
    };
    matrix(
        [
            pose.position_m[0],
            receiver.elevation_m + CONTACT_SHADOW_LIFT_M,
            pose.position_m[2],
        ],
        [w + 2.0 * pad, 1.0, d + 2.0 * pad],
        pose.angles_deg[2],
    )
}

/// Model and normal matrices for an asset's planar floor contact shadow at
/// `level_elevation_mm / 1000.0 + CONTACT_SHADOW_LIFT_M`, expanded slightly
/// beyond the asset's horizontal footprint.
pub fn contact_shadow_matrices(
    pose: &asset_pose::Placement,
    level_elevation_mm: f64,
) -> ([f32; 16], [f32; 9]) {
    contact_shadow_matrices_for_receiver(
        pose,
        ContactShadowReceiver {
            elevation_m: level_elevation_mm / 1000.0,
            on_host_surface: false,
        },
    )
}

/// Computed model/normal matrices and world-space AABB for one asset node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssetNodeTransform {
    pub matrix: [f32; 16],
    pub normal_matrix: [f32; 9],
    pub bounds_low: [f64; 3],
    pub bounds_high: [f64; 3],
}

/// Computes an asset node's model/normal matrices and world-space AABB in scene
/// metres, shared by full scene builds and incremental pose updates so both
/// paths produce bit-for-bit identical output.
///
/// Returns `None` if any scale component is non-finite or `<= 0.0`.
pub fn compute_asset_node_transform(
    pose: &asset_pose::Placement,
    height_ratio: f64,
) -> Option<AssetNodeTransform> {
    let pos = pose.position_m;
    let scale = pose.scale_m;
    let angles = pose.angles_deg;
    if scale.iter().any(|v| !v.is_finite() || *v <= 0.) {
        return None;
    }
    if angles[0] == 0. && angles[1] == 0. {
        let (matrix, normal_matrix) = matrix(pos, scale, angles[2]);
        let (bounds_low, bounds_high) = if height_ratio > 0. {
            let (s, c) = angles[2].to_radians().sin_cos();
            let rx = (c.abs() * scale[0] + s.abs() * scale[2]) / 2.;
            let rz = (s.abs() * scale[0] + c.abs() * scale[2]) / 2.;
            (
                [pos[0] - rx, pos[1], pos[2] - rz],
                [pos[0] + rx, pos[1] + scale[1] * height_ratio, pos[2] + rz],
            )
        } else {
            ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3])
        };
        return Some(AssetNodeTransform {
            matrix,
            normal_matrix,
            bounds_low,
            bounds_high,
        });
    }
    let (matrix, normal_matrix) = asset_pose::matrices(pos, scale, angles, height_ratio);
    let mut bounds_low = [f64::INFINITY; 3];
    let mut bounds_high = [f64::NEG_INFINITY; 3];
    for x in [-0.5, 0.5] {
        for y in [0., height_ratio] {
            for z in [-0.5, 0.5] {
                for row in 0..3 {
                    let v = f64::from(matrix[12 + row])
                        + x * f64::from(matrix[row])
                        + y * f64::from(matrix[4 + row])
                        + z * f64::from(matrix[8 + row]);
                    bounds_low[row] = bounds_low[row].min(v);
                    bounds_high[row] = bounds_high[row].max(v);
                }
            }
        }
    }
    Some(AssetNodeTransform {
        matrix,
        normal_matrix,
        bounds_low,
        bounds_high,
    })
}

/// Computes `(center, radius)` in scene metres from the union of static
/// structural bounds and per-asset world AABBs, matching [`build`] bit-for-bit.
pub fn compute_scene_framing(
    static_bounds: Option<([f64; 3], [f64; 3])>,
    asset_bounds: impl IntoIterator<Item = ([f64; 3], [f64; 3])>,
) -> ([f32; 3], f32) {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    if let Some((sl, sh)) = static_bounds {
        for k in 0..3 {
            low[k] = low[k].min(sl[k]);
            high[k] = high[k].max(sh[k]);
        }
    }
    for (al, ah) in asset_bounds {
        for k in 0..3 {
            low[k] = low[k].min(al[k]);
            high[k] = high[k].max(ah[k]);
        }
    }
    if low[0].is_finite() {
        let center = std::array::from_fn(|k| ((low[k] + high[k]) / 2.) as f32);
        let radius = ((high[0] - low[0])
            .hypot(high[1] - low[1])
            .hypot(high[2] - low[2])
            / 2.)
            .max(1.) as f32;
        (center, radius)
    } else {
        ([0.; 3], 5.)
    }
}

/// Slot metadata indexing one placed [`domowik_format::AssetInstance`] inside
/// a [`Scene`]'s node vector, enabling O(1) incremental pose, shadow, and
/// world-bounds updates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssetSceneSlot {
    /// Index of the asset's primary mesh node in [`Scene::nodes`].
    pub node_index: usize,
    /// Optional index of the asset's `shadow:<id>` node in [`Scene::nodes`].
    pub shadow_node_index: Option<usize>,
    /// Positive normalized mesh height ratio used when building the node.
    pub height_ratio: f64,
    /// World-space AABB `(low, high)` in scene metres contributed by this asset.
    pub world_bounds: ([f64; 3], [f64; 3]),
}

/// Incremental-update index produced alongside a [`Scene`] by [`build_indexed`].
#[derive(Debug, Clone, PartialEq)]
pub struct SceneIncrementalIndex {
    /// World-space AABB `(low, high)` in scene metres of all non-asset
    /// structural geometry (floors, ceilings, walls, openings, joins,
    /// construction bodies, staircases), or `None` when none exist.
    pub static_bounds: Option<([f64; 3], [f64; 3])>,
    /// Direct mapping from `AssetInstance::id` to its node slot(s) and cached
    /// world-space bounds.
    pub asset_slots: BTreeMap<Uuid, AssetSceneSlot>,
}

struct Builder {
    scene: Scene,
    low: [f64; 3],
    high: [f64; 3],
    static_low: [f64; 3],
    static_high: [f64; 3],
    asset_slots: BTreeMap<Uuid, AssetSceneSlot>,
}
impl Builder {
    /// Render a reusable rectangular/sloped prism, with only its own cuts.
    fn construction(
        &mut self,
        doc: &Document,
        body: &domowik_format::ConstructionBody,
        id: &str,
        alpha: f32,
        cut: bool,
    ) -> Result<(), String> {
        use domowik_geometry::architecture::{cut_surfaces, rectangle};
        let surfaces = if cut {
            cut_surfaces(
                doc,
                domowik_format::OpeningHost::ConstructionBody(body.id),
                &[rectangle(&body.footprint)],
            )
        } else {
            vec![rectangle(&body.footprint)]
        };
        let level = doc
            .level(body.level_id)
            .ok_or("missing construction level")?;
        let [ax, ay] = body.footprint.start_mm;
        let [bx, by] = body.footprint.end_mm;
        let dx = bx - ax;
        let dy = by - ay;
        let len2 = dx * dx + dy * dy;
        let delta = body.bottom_offsets_mm[1] - body.bottom_offsets_mm[0];
        let gx = delta * dx / len2;
        let gz = -delta * dy / len2;
        for (i, p) in surfaces.iter().enumerate() {
            let id = format!("{id}:{i}");
            let color = match domowik_format::appearance::construction_body_color(body)
                .ok()
                .flatten()
            {
                Some(c) => {
                    let [r, g, b] = c.rgb();
                    [r, g, b, alpha]
                }
                None if body.role == domowik_format::BodyRole::Guard => [0.36, 0.4, 0.43, alpha],
                None => [0.65, 0.56, 0.43, alpha],
            };
            self.polygon(id.clone(), p, 0.0, body.thickness_mm, color)?;
            let key = format!("geometry:{id}");
            if let Some(vertices) = self.scene.meshes.get_mut(&key) {
                for v in vertices.as_chunks_mut::<10>().0 {
                    let x = f64::from(v[0]) * 1000.0 + self.scene.origin_mm[0];
                    let y = -f64::from(v[2]) * 1000.0 + self.scene.origin_mm[1];
                    let t = ((x - ax) * dx + (y - ay) * dy) / len2;
                    v[1] += ((level.elevation_mm + body.bottom_offsets_mm[0] + delta * t) / 1000.0)
                        as f32;
                    let n = [
                        f64::from(v[3]) - gx * f64::from(v[4]),
                        f64::from(v[4]),
                        f64::from(v[5]) - gz * f64::from(v[4]),
                    ];
                    let length = n[0].hypot(n[1]).hypot(n[2]);
                    for k in 0..3 {
                        v[k + 3] = (n[k] / length) as f32;
                    }
                    for (k, value) in v.iter().take(3).enumerate() {
                        let val = f64::from(*value);
                        self.low[k] = self.low[k].min(val);
                        self.high[k] = self.high[k].max(val);
                        self.static_low[k] = self.static_low[k].min(val);
                        self.static_high[k] = self.static_high[k].max(val);
                    }
                }
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn asset_node(
        &mut self,
        asset_id: Uuid,
        id: String,
        mesh: String,
        pose: &asset_pose::Placement,
        color: [f32; 4],
        height_ratio: f64,
    ) {
        let Some(tx) = compute_asset_node_transform(pose, height_ratio) else {
            return;
        };
        if tx.bounds_low[0].is_finite() {
            for k in 0..3 {
                self.low[k] = self.low[k].min(tx.bounds_low[k]);
                self.high[k] = self.high[k].max(tx.bounds_high[k]);
            }
        }
        let node_index = self.scene.nodes.len();
        self.scene.nodes.push(Node {
            id,
            mesh,
            matrix: tx.matrix,
            normal_matrix: tx.normal_matrix,
            color,
            transparent: color[3] < 0.99,
        });
        self.asset_slots.insert(
            asset_id,
            AssetSceneSlot {
                node_index,
                shadow_node_index: None,
                height_ratio,
                world_bounds: (tx.bounds_low, tx.bounds_high),
            },
        );
    }
    fn point(&self, p: Point, height: f64) -> [f64; 3] {
        [
            (p.x - self.scene.origin_mm[0]) / 1000.,
            height / 1000.,
            -(p.y - self.scene.origin_mm[1]) / 1000.,
        ]
    }
    fn see(&mut self, p: [f64; 3]) {
        for (k, value) in p.into_iter().enumerate() {
            self.low[k] = self.low[k].min(value);
            self.high[k] = self.high[k].max(value);
            self.static_low[k] = self.static_low[k].min(value);
            self.static_high[k] = self.static_high[k].max(value);
        }
    }
    #[allow(clippy::too_many_arguments)] // Named primitive dimensions keep units explicit.
    fn node(
        &mut self,
        id: String,
        mesh: String,
        pos: [f64; 3],
        scale: [f64; 3],
        yaw: f64,
        color: [f32; 4],
        height_ratio: f64,
    ) {
        if scale.iter().any(|v| !v.is_finite() || *v <= 0.) {
            return;
        }
        if height_ratio > 0. {
            let (s, c) = yaw.to_radians().sin_cos();
            let rx = (c.abs() * scale[0] + s.abs() * scale[2]) / 2.;
            let rz = (s.abs() * scale[0] + c.abs() * scale[2]) / 2.;
            self.see([pos[0] - rx, pos[1], pos[2] - rz]);
            self.see([pos[0] + rx, pos[1] + scale[1] * height_ratio, pos[2] + rz]);
        }
        let (matrix, normal_matrix) = matrix(pos, scale, yaw);
        self.scene.nodes.push(Node {
            id,
            mesh,
            matrix,
            normal_matrix,
            color,
            transparent: color[3] < 0.99,
        });
    }
    #[allow(clippy::too_many_arguments)] // Private prism builder: axis, elevation and dimensions.
    fn box_segment(
        &mut self,
        id: String,
        a: Point,
        b: Point,
        bottom: f64,
        height: f64,
        thickness: f64,
        color: [f32; 4],
    ) {
        self.box_segment_mesh(id, "builtin:cube", a, b, bottom, height, thickness, color);
    }
    #[allow(clippy::too_many_arguments)]
    fn box_segment_mesh(
        &mut self,
        id: String,
        mesh: &str,
        a: Point,
        b: Point,
        bottom: f64,
        height: f64,
        thickness: f64,
        color: [f32; 4],
    ) {
        if height <= 0. || thickness <= 0. {
            return;
        }
        let delta = Point::new(b.x - a.x, b.y - a.y);
        let length = delta.x.hypot(delta.y);
        if length <= 0. {
            return;
        }
        if mesh == WALL_MESH && !self.scene.meshes.contains_key(WALL_MESH) {
            self.scene.meshes.insert(WALL_MESH.into(), cube());
        }
        self.node(
            id,
            mesh.into(),
            self.point(Point::new((a.x + b.x) / 2., (a.y + b.y) / 2.), bottom),
            [length / 1000., height / 1000., thickness / 1000.],
            delta.y.atan2(delta.x).to_degrees(),
            color,
            1.,
        );
    }
    /// A wall slab across `[η0, η1]` of the thickness (`η` toward Left),
    /// split at the axis into `:L`/`:R` halves when the face colours differ.
    #[allow(clippy::too_many_arguments)]
    fn wall_slab(
        &mut self,
        id: String,
        a: Point,
        b: Point,
        bottom: f64,
        height: f64,
        (e0, e1): (f64, f64),
        [left, right]: [[f32; 4]; 2],
    ) {
        let mesh = if id.starts_with("wall:") || id.starts_with("recess:") {
            WALL_MESH
        } else {
            "builtin:cube"
        };
        let length = (b.x - a.x).hypot(b.y - a.y);
        if length <= 0. {
            return;
        }
        let n = Point::new(-(b.y - a.y) / length, (b.x - a.x) / length);
        let mut slab = |id: String, e0: f64, e1: f64, color| {
            let c = (e0 + e1) / 2.;
            self.box_segment_mesh(
                id,
                mesh,
                Point::new(a.x + n.x * c, a.y + n.y * c),
                Point::new(b.x + n.x * c, b.y + n.y * c),
                bottom,
                height,
                e1 - e0,
                color,
            );
        };
        if left == right || e0 >= 0. {
            slab(id, e0, e1, left);
        } else if e1 <= 0. {
            slab(id, e0, e1, right);
        } else {
            slab(format!("{id}:R"), e0, 0., right);
            slab(format!("{id}:L"), 0., e1, left);
        }
    }
    fn polygon(
        &mut self,
        id: String,
        p: &Polygon,
        bottom: f64,
        height: f64,
        color: [f32; 4],
    ) -> Result<(), String> {
        if p.outer.len() < 3 {
            return Ok(());
        }
        let mut coords = Vec::new();
        let mut holes = Vec::new();
        for (i, ring) in std::iter::once(&p.outer).chain(p.holes.iter()).enumerate() {
            if i > 0 {
                holes.push(coords.len() / 2);
            }
            for &v in ring {
                let v = self.point(v, bottom);
                coords.extend([v[0], v[2]]);
                self.see(v);
            }
        }
        if coords.len() > 200000 {
            return Err("Floor polygon exceeds scene vertex budget".into());
        }
        let triangles = earcutr::earcut(&coords, &holes, 2).map_err(|e| e.to_string())?;
        let mut vertices = Vec::new();
        for y in [bottom / 1000., (bottom + height) / 1000.] {
            let sign = if y == bottom / 1000. { -1. } else { 1. };
            let cap_indices: Vec<_> = triangles
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|t| if sign > 0. { [t[2], t[1], t[0]] } else { *t })
                .collect();
            for &i in &cap_indices {
                vertices.extend([
                    coords[i * 2] as f32,
                    y as f32,
                    coords[i * 2 + 1] as f32,
                    0.,
                    sign,
                    0.,
                    1.,
                    1.,
                    1.,
                    1.,
                ]);
            }
        }
        for ring in std::iter::once(&p.outer).chain(p.holes.iter()) {
            for i in 0..ring.len() {
                let a = self.point(ring[i], bottom);
                let b = self.point(ring[(i + 1) % ring.len()], bottom);
                let len = (b[0] - a[0]).hypot(b[2] - a[2]);
                if len == 0. {
                    continue;
                }
                let normal = [
                    ((b[2] - a[2]) / len) as f32,
                    0.,
                    (-(b[0] - a[0]) / len) as f32,
                ];
                for (v, up) in [
                    (a, false),
                    (b, false),
                    (b, true),
                    (a, false),
                    (b, true),
                    (a, true),
                ] {
                    vertices.extend([
                        v[0] as f32,
                        (v[1] + if up { height / 1000. } else { 0. }) as f32,
                        v[2] as f32,
                    ]);
                    vertices.extend(normal);
                    vertices.extend([1.; 4]);
                }
            }
        }
        let key = format!("geometry:{id}");
        self.scene.meshes.insert(key.clone(), vertices);
        self.node(id, key, [0.; 3], [1.; 3], 0., color, 0.);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_polygon(
        &mut self,
        node_id: String,
        mesh_key: String,
        p: &Polygon,
        bottom: f64,
        height: f64,
        color: [f32; 4],
        finish: SurfaceFinishData,
    ) -> Result<(), String> {
        if p.outer.len() < 3 {
            return Ok(());
        }
        let mut coords = Vec::new();
        let mut holes = Vec::new();
        for (i, ring) in std::iter::once(&p.outer).chain(p.holes.iter()).enumerate() {
            if i > 0 {
                holes.push(coords.len() / 2);
            }
            for &v in ring {
                let v = self.point(v, bottom);
                coords.extend([v[0], v[2]]);
                self.see(v);
            }
        }
        if coords.len() > 200000 {
            return Err("Floor polygon exceeds scene vertex budget".into());
        }
        let triangles = earcutr::earcut(&coords, &holes, 2).map_err(|e| e.to_string())?;
        let mut vertices = Vec::new();
        for y in [bottom / 1000., (bottom + height) / 1000.] {
            let sign = if y == bottom / 1000. { -1. } else { 1. };
            let cap_indices: Vec<_> = triangles
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|t| if sign > 0. { [t[2], t[1], t[0]] } else { *t })
                .collect();
            for &i in &cap_indices {
                vertices.extend([
                    coords[i * 2] as f32,
                    y as f32,
                    coords[i * 2 + 1] as f32,
                    0.,
                    sign,
                    0.,
                    1.,
                    1.,
                    1.,
                    1.,
                ]);
            }
        }
        for ring in std::iter::once(&p.outer).chain(p.holes.iter()) {
            for i in 0..ring.len() {
                let a = self.point(ring[i], bottom);
                let b = self.point(ring[(i + 1) % ring.len()], bottom);
                let len = (b[0] - a[0]).hypot(b[2] - a[2]);
                if len == 0. {
                    continue;
                }
                let normal = [
                    ((b[2] - a[2]) / len) as f32,
                    0.,
                    (-(b[0] - a[0]) / len) as f32,
                ];
                for (v, up) in [
                    (a, false),
                    (b, false),
                    (b, true),
                    (a, false),
                    (b, true),
                    (a, true),
                ] {
                    vertices.extend([
                        v[0] as f32,
                        (v[1] + if up { height / 1000. } else { 0. }) as f32,
                        v[2] as f32,
                    ]);
                    vertices.extend(normal);
                    vertices.extend([1.; 4]);
                }
            }
        }
        self.scene.meshes.insert(mesh_key.clone(), vertices);
        self.scene.finishes.insert(mesh_key.clone(), finish);
        self.node(node_id, mesh_key, [0.; 3], [1.; 3], 0., color, 0.);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn wall_finish_region_quads(
        &mut self,
        wall: &domowik_format::Wall,
        level_elevation_mm: f64,
        region: &domowik_format::finishes::WallFinishRegion,
        rects: &[domowik_format::finishes::WallSurfaceRect],
        alpha: f32,
    ) -> Result<(), String> {
        let a = wall.start();
        let z = wall.end();
        let length = (z.x - a.x).hypot(z.y - a.y);
        if length <= 0.0 || rects.is_empty() {
            return Ok(());
        }
        let tx = (z.x - a.x) / length;
        let ty = (z.y - a.y) / length;
        let left_n = (-ty, tx);
        let half = wall.thickness_mm / 2.0;
        let (eta, face_n_plan) = match region.side {
            Side::Left => (half + WALL_FINISH_OFFSET_MM, left_n),
            Side::Right => (-half - WALL_FINISH_OFFSET_MM, (-left_n.0, -left_n.1)),
        };
        let world_normal = [face_n_plan.0 as f32, 0.0, -face_n_plan.1 as f32];
        let uv_origin = self.point(a, level_elevation_mm).map(|v| v as f32);
        let uv_u_axis = [tx as f32, 0.0, -ty as f32];
        let uv_v_axis = [0.0, 1.0, 0.0];
        let (finish_data, base_rgb) =
            SurfaceFinishData::from_spec(&region.finish, false, uv_origin, uv_u_axis, uv_v_axis)?;
        let origin_mm = self.scene.origin_mm;
        let corner = |s_mm: f64, z_mm: f64| -> [f64; 3] {
            let x = a.x + tx * s_mm + left_n.0 * eta;
            let y = a.y + ty * s_mm + left_n.1 * eta;
            [
                (x - origin_mm[0]) / 1000.0,
                (level_elevation_mm + z_mm) / 1000.0,
                -(y - origin_mm[1]) / 1000.0,
            ]
        };
        let mut vertices = Vec::with_capacity(rects.len() * 6 * VERTEX_FLOATS);
        for rect in rects {
            let s0 = rect.start_mm.clamp(0.0, length);
            let s1 = rect.end_mm.clamp(0.0, length);
            let z0 = rect.bottom_mm.clamp(0.0, wall.height_mm);
            let z1 = rect.top_mm.clamp(0.0, wall.height_mm);
            if s1 <= s0 || z1 <= z0 {
                continue;
            }
            let p00 = corner(s0, z0);
            let p10 = corner(s1, z0);
            let p11 = corner(s1, z1);
            let p01 = corner(s0, z1);
            for p in [p00, p10, p11, p01] {
                self.see(p);
            }
            let quad_verts = match region.side {
                Side::Left => [p00, p01, p11, p00, p11, p10],
                Side::Right => [p00, p10, p11, p00, p11, p01],
            };
            for p in quad_verts {
                vertices.extend([p[0] as f32, p[1] as f32, p[2] as f32]);
                vertices.extend(world_normal);
                vertices.extend([1.0_f32; 4]);
            }
        }
        if vertices.is_empty() {
            return Ok(());
        }
        let node_id = format!("wall:{}:finish:{}", wall.id, region.id);
        let mesh_key = format!("geometry:finish:wall:{}:{}", wall.id, region.id);
        self.scene.meshes.insert(mesh_key.clone(), vertices);
        self.scene.finishes.insert(mesh_key.clone(), finish_data);
        self.node(
            node_id,
            mesh_key,
            [0.; 3],
            [1.; 3],
            0.,
            [base_rgb[0], base_rgb[1], base_rgb[2], alpha],
            0.,
        );
        Ok(())
    }
}

/// Build only when a document/visibility revision changes. Model `height_ratio`
/// describes normalized cached meshes; their vertices are requested separately
/// by the platform uploader, so a scene refresh does not resend furniture bytes.
///
/// Floors are each level's rooms from a one-shot `walls::plan`. A caller that
/// already retains them per level uses [`build_with_floors`] instead.
pub fn build(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
) -> Result<Scene, String> {
    build_with_options(doc, levels, ghosted, models, BuildOptions::default())
}

/// [`build`] with explicit view options (e.g., optional ceiling slabs).
pub fn build_with_options(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
    options: BuildOptions,
) -> Result<Scene, String> {
    let ids: BTreeSet<_> = levels.iter().copied().collect();
    let floors = doc
        .levels
        .iter()
        .filter(|level| ids.contains(&level.id))
        .map(|level| {
            let solids = walls::level_solids(doc, level.id);
            (level.id, walls::plan(&solids.walls, &solids.joins).1)
        })
        .collect();
    build_with_floors_and_options(doc, levels, ghosted, models, &floors, options)
}

/// [`build`] with each requested level's rooms supplied by the caller.
///
/// `floors` must hold, for every level of `doc` named in `levels`, exactly the
/// rooms `walls::plan` computes for that level of THIS `doc`, in its canonical
/// order (floor node ids use the room's ordinal). A level with no rooms needs
/// an explicit empty entry: a missing one is an error, never an empty floor.
/// Entries for other levels are ignored.
pub fn build_with_floors(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
    floors: &BTreeMap<Uuid, Vec<Polygon>>,
) -> Result<Scene, String> {
    build_with_floors_and_options(
        doc,
        levels,
        ghosted,
        models,
        floors,
        BuildOptions::default(),
    )
}

/// Resolves the base 3D mesh cache key for an [`domowik_format::AssetInstance`],
/// returning `None` for placeholders without mesh geometry.
pub fn asset_base_mesh_key(asset: &domowik_format::AssetInstance) -> Option<String> {
    match &asset.source {
        domowik_format::AssetSource::Model { digest } => Some(digest.as_str().to_owned()),
        domowik_format::AssetSource::Parametric { spec } => {
            Some(domowik_models::parametric::geometry_key(spec))
        }
        domowik_format::AssetSource::Placeholder => None,
    }
}

/// [`build_with_floors`] with explicit [`BuildOptions`].
pub fn build_with_floors_and_options(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
    floors: &BTreeMap<Uuid, Vec<Polygon>>,
    options: BuildOptions,
) -> Result<Scene, String> {
    build_with_floors_options_and_overrides(
        doc,
        levels,
        ghosted,
        models,
        floors,
        options,
        &BTreeMap::new(),
    )
}

/// Computes the default bounding-box centre origin (in plan millimetres) for
/// the visible `levels` of `doc`.
pub fn compute_origin_mm(doc: &Document, levels: &[Uuid]) -> [f64; 2] {
    let ids: BTreeSet<_> = levels.iter().copied().collect();
    compute_origin_mm_for_set(doc, Some(&ids))
}

pub(crate) fn compute_origin_mm_for_set(doc: &Document, ids: Option<&BTreeSet<Uuid>>) -> [f64; 2] {
    let in_scope = |level_id: Uuid| match ids {
        Some(set) => set.contains(&level_id),
        None => true,
    };
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for w in &doc.walls {
        if in_scope(w.level_id) {
            for p in [w.start(), w.end()] {
                for (k, v) in [p.x, p.y].into_iter().enumerate() {
                    low[k] = low[k].min(v);
                    high[k] = high[k].max(v);
                }
            }
        }
    }
    for a in &doc.asset_instances {
        if in_scope(a.level_id) {
            for (k, v) in a.transform.translation_mm.into_iter().enumerate() {
                low[k] = low[k].min(v);
                high[k] = high[k].max(v);
            }
        }
    }
    for f in doc
        .construction_bodies
        .iter()
        .filter(|b| in_scope(b.level_id))
        .map(|b| b.footprint.clone())
        .chain(doc.staircases.iter().filter_map(|s| {
            let c = doc.connection(s.connection_id)?;
            (in_scope(c.from.level_id) || in_scope(c.to.level_id)).then_some(
                domowik_format::RectFootprint {
                    start_mm: c.from.position_mm,
                    end_mm: c.to.position_mm,
                    width_mm: s.width_mm,
                },
            )
        }))
    {
        for p in f.corners() {
            for k in 0..2 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
        }
    }
    std::array::from_fn(|k| {
        if low[k].is_finite() {
            (low[k] + high[k]) / 2.
        } else {
            0.
        }
    })
}

/// [`build`] with an optional explicit `origin_override` (in plan millimetres)
/// so incremental updates and full-versus-incremental comparisons can preserve
/// a stable scene origin instead of recentering on every edit.
///
/// Fails with an error if `origin_override` contains non-finite coordinates.
pub fn build_with_origin(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
    origin_override: Option<[f64; 2]>,
) -> Result<Scene, String> {
    let ids: BTreeSet<_> = levels.iter().copied().collect();
    let floors = doc
        .levels
        .iter()
        .filter(|level| ids.contains(&level.id))
        .map(|level| {
            let solids = walls::level_solids(doc, level.id);
            (level.id, walls::plan(&solids.walls, &solids.joins).1)
        })
        .collect();
    build_with_floors_options_overrides_and_origin(
        doc,
        levels,
        ghosted,
        models,
        &floors,
        BuildOptions::default(),
        &BTreeMap::new(),
        origin_override,
    )
}

/// [`build_with_floors_and_options`] with optional per-instance mesh key
/// overrides (for example recolored appearance variants), keeping the document's
/// authoritative `AssetSource` untouched.
pub fn build_with_floors_options_and_overrides(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
    floors: &BTreeMap<Uuid, Vec<Polygon>>,
    options: BuildOptions,
    instance_mesh_overrides: &BTreeMap<Uuid, String>,
) -> Result<Scene, String> {
    build_with_floors_options_overrides_and_origin(
        doc,
        levels,
        ghosted,
        models,
        floors,
        options,
        instance_mesh_overrides,
        None,
    )
}

/// [`build_with_floors_options_and_overrides`] with an optional stable
/// `origin_override` in plan millimetres.
#[allow(clippy::too_many_arguments)]
pub fn build_with_floors_options_overrides_and_origin(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
    floors: &BTreeMap<Uuid, Vec<Polygon>>,
    options: BuildOptions,
    instance_mesh_overrides: &BTreeMap<Uuid, String>,
    origin_override: Option<[f64; 2]>,
) -> Result<Scene, String> {
    build_indexed(
        doc,
        levels,
        ghosted,
        models,
        floors,
        options,
        instance_mesh_overrides,
        origin_override,
    )
    .map(|(scene, _)| scene)
}

/// Builds a [`Scene`] together with its [`SceneIncrementalIndex`], recording
/// direct node/shadow slot indices and static/per-asset bounds for subsequent
/// O(1) incremental pose commits via [`apply_incremental_poses`].
#[allow(clippy::too_many_arguments)]
pub fn build_indexed(
    doc: &Document,
    levels: &[Uuid],
    ghosted: &BTreeSet<Uuid>,
    models: &BTreeMap<String, f64>,
    floors: &BTreeMap<Uuid, Vec<Polygon>>,
    options: BuildOptions,
    instance_mesh_overrides: &BTreeMap<Uuid, String>,
    origin_override: Option<[f64; 2]>,
) -> Result<(Scene, SceneIncrementalIndex), String> {
    let ids: BTreeSet<_> = levels.iter().copied().collect();
    let origin_mm = match origin_override {
        Some(origin) => {
            if !origin[0].is_finite() || !origin[1].is_finite() {
                return Err("Scene origin override must be finite".into());
            }
            origin
        }
        None => compute_origin_mm_for_set(doc, Some(&ids)),
    };
    let mut b = Builder {
        scene: Scene {
            instance_only: false,
            scene_token: 0,
            pose_version: 0,
            origin_mm,
            center: [0.; 3],
            radius: 5.,
            nodes: vec![],
            meshes: BTreeMap::from([("builtin:cube".into(), cube())]),
            finishes: BTreeMap::new(),
            required_models: vec![],
            diagnostics: vec![],
        },
        low: [f64::INFINITY; 3],
        high: [f64::NEG_INFINITY; 3],
        static_low: [f64::INFINITY; 3],
        static_high: [f64::NEG_INFINITY; 3],
        asset_slots: BTreeMap::new(),
    };
    let mut required = BTreeSet::new();
    for level in &doc.levels {
        if !ids.contains(&level.id) {
            continue;
        }
        let alpha = if ghosted.contains(&level.id) { 0.3 } else { 1. };
        let solids = walls::level_solids(doc, level.id);
        let rooms = floors
            .get(&level.id)
            .ok_or_else(|| format!("no floor geometry supplied for level {}", level.id))?;
        let floor_openings: Vec<domowik_format::finishes::FinishPolygon> = doc
            .hosted_openings
            .iter()
            .filter(|o| {
                o.host == domowik_format::OpeningHost::LevelFloor(level.id) && o.footprint.valid()
            })
            .map(|o| domowik_format::finishes::FinishPolygon::new(o.footprint.corners().to_vec()))
            .collect();
        for (i, room) in rooms.iter().enumerate() {
            let record = room_record_for_polygon(doc, level.id, room);
            let zones = match record {
                Some(rec) => domowik_format::finishes::room_floor_finish_zones(rec)?,
                None => Vec::new(),
            };
            if zones.is_empty() {
                let [fr, fg, fb] = room_floor_rgb(doc, level.id, room);
                for (part, p) in domowik_geometry::architecture::cut_surfaces(
                    doc,
                    domowik_format::OpeningHost::LevelFloor(level.id),
                    std::slice::from_ref(room),
                )
                .iter()
                .enumerate()
                {
                    b.polygon(
                        if part == 0 {
                            format!("floor:{}:{i}", level.id)
                        } else {
                            format!("floor:{}:{i}:{part}", level.id)
                        },
                        p,
                        level.elevation_mm - level.floor_thickness_mm,
                        level.floor_thickness_mm.max(1.),
                        [fr, fg, fb, alpha],
                    )?;
                }
            } else {
                let room_fp = domowik_format::finishes::FinishPolygon {
                    outer: room.outer.iter().map(|p| [p.x, p.y]).collect(),
                    holes: room
                        .holes
                        .iter()
                        .map(|h| h.iter().map(|p| [p.x, p.y]).collect())
                        .collect(),
                };
                let partitions = domowik_format::finishes::partition_room_floor_finishes(
                    &room_fp,
                    &floor_openings,
                    &zones,
                );
                let base_spec = record.map(room_base_finish_spec).unwrap_or_else(|| {
                    domowik_format::finishes::SurfaceFinishSpec::solid(DEFAULT_FLOOR_HEX)
                });
                for partition in partitions {
                    let spec = partition.finish.as_ref().unwrap_or(&base_spec);
                    let (finish_data, base_rgb) = SurfaceFinishData::from_spec(
                        spec,
                        true,
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 0.0, -1.0],
                    )?;
                    for (part, fp) in partition.polygons.iter().enumerate() {
                        let poly = Polygon {
                            outer: fp.outer.iter().copied().map(Point::from).collect(),
                            holes: fp
                                .holes
                                .iter()
                                .map(|h| h.iter().copied().map(Point::from).collect())
                                .collect(),
                        };
                        let suffix = match (partition.zone_id, part) {
                            (Some(zid), 0) => format!("{}:{i}:zone:{zid}", level.id),
                            (Some(zid), p) => format!("{}:{i}:zone:{zid}:{p}", level.id),
                            (None, 0) => format!("{}:{i}:base", level.id),
                            (None, p) => format!("{}:{i}:base:{p}", level.id),
                        };
                        b.finish_polygon(
                            format!("floor:{suffix}"),
                            format!("geometry:finish:floor:{suffix}"),
                            &poly,
                            level.elevation_mm - level.floor_thickness_mm,
                            level.floor_thickness_mm.max(1.),
                            [base_rgb[0], base_rgb[1], base_rgb[2], alpha],
                            finish_data.clone(),
                        )?;
                    }
                }
            }
            if options.show_ceilings && level.default_ceiling_height_mm > 0.0 {
                let [cr, cg, cb] = DEFAULT_CEILING_RGB;
                b.polygon(
                    format!("ceiling:{}:{i}", level.id),
                    room,
                    level.elevation_mm + level.default_ceiling_height_mm,
                    20.0,
                    [cr, cg, cb, alpha],
                )?;
            }
        }
        for body in doc
            .construction_bodies
            .iter()
            .filter(|body| body.level_id == level.id)
        {
            b.construction(doc, body, &format!("body:{}", body.id), alpha, true)?;
        }
        for w in doc.walls_on_level(level.id) {
            let faces = wall_faces(w, alpha);
            let half = w.thickness_mm / 2.;
            let a = w.start();
            let z = w.end();
            let length = (z.x - a.x).hypot(z.y - a.y);
            if length == 0. {
                continue;
            }
            let mut cuts = vec![0., length];
            let mut openings = Vec::new();
            for o in doc.openings_on_wall(w.id) {
                let x = o.u * length - o.width_mm / 2.;
                let y = o.u * length + o.width_mm / 2.;
                cuts.extend([x, y]);
                openings.push((x, y, o));
            }
            cuts.sort_by(f64::total_cmp);
            cuts.dedup();
            let at = |x: f64| {
                Point::new(
                    a.x + (z.x - a.x) * x / length,
                    a.y + (z.y - a.y) * x / length,
                )
            };
            for (i, span) in cuts.windows(2).enumerate() {
                let mid = (span[0] + span[1]) / 2.;
                let mut holes: Vec<(f64, f64)> = openings
                    .iter()
                    .filter(|(x, y, _)| mid > *x && mid < *y)
                    .map(|(_, _, o)| {
                        (
                            o.sill_mm.clamp(0., w.height_mm),
                            (o.sill_mm + o.height_mm).clamp(0., w.height_mm),
                        )
                    })
                    .filter(|(lo, hi)| hi > lo)
                    .collect();
                holes.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut intervals = Vec::new();
                let mut cursor = 0.;
                for (lo, hi) in holes {
                    if lo > cursor {
                        intervals.push((cursor, lo));
                    }
                    cursor = cursor.max(hi);
                }
                if w.height_mm > cursor {
                    intervals.push((cursor, w.height_mm));
                }
                for (j, (bottom, top)) in intervals.into_iter().enumerate() {
                    b.wall_slab(
                        format!("wall:{}:{i}:{j}", w.id),
                        at(span[0]),
                        at(span[1]),
                        level.elevation_mm + bottom,
                        top - bottom,
                        (-half, half),
                        faces,
                    );
                }
            }
            for (x, y, o) in openings {
                let left = at(x);
                let right = at(y);
                let bottom = level.elevation_mm + o.sill_mm;
                for (j, p) in [left, right].into_iter().enumerate() {
                    b.box_segment(
                        format!("frame:{}:{j}", o.id),
                        at(if j == 0 { x + 15. } else { y - 15. }),
                        at(if j == 0 { x + 45. } else { y - 45. }),
                        bottom,
                        o.height_mm,
                        w.thickness_mm + 20.,
                        [0.95, 0.95, 0.94, alpha],
                    );
                    let _ = p;
                }
                if o.kind == domowik_format::OpeningKind::Door {
                    let style = domowik_format::appearance::door_style(o)?;
                    let mech = o.effective_mechanism();
                    let explicit_color = domowik_format::appearance::door_color(o)?;
                    let [red, green, blue] = explicit_color.map(|c| c.rgb()).unwrap_or_else(|| {
                        if mech == domowik_format::OpeningMechanism::DoorGarage
                            && style == domowik_format::appearance::DoorStyle::Solid
                        {
                            [0.89, 0.88, 0.85]
                        } else {
                            style.color().rgb()
                        }
                    });
                    let (hinge, tip) = if matches!(
                        mech,
                        domowik_format::OpeningMechanism::DoorSliding
                            | domowik_format::OpeningMechanism::DoorGarage
                    ) {
                        (left, right)
                    } else {
                        walls::leaf_endpoints(o, left, right)
                    };
                    let leaf_thickness = if mech == domowik_format::OpeningMechanism::DoorGarage {
                        44.
                    } else {
                        35.
                    };
                    b.box_segment(
                        format!("door:{}", o.id),
                        hinge,
                        tip,
                        bottom,
                        o.height_mm,
                        leaf_thickness,
                        [red, green, blue, style.opacity() * alpha],
                    );
                    if mech == domowik_format::OpeningMechanism::DoorGarage && o.height_mm >= 800. {
                        let seam_color = [0.42, 0.43, 0.45, alpha];
                        for k in 1..=3 {
                            let seam_z = bottom + o.height_mm * (k as f64 / 4.0) - 6.0;
                            b.box_segment(
                                format!("door:{}:seam:{k}", o.id),
                                left,
                                right,
                                seam_z,
                                12.,
                                leaf_thickness + 6.,
                                seam_color,
                            );
                        }
                        b.box_segment(
                            format!("door:{}:seal", o.id),
                            left,
                            right,
                            bottom,
                            22.,
                            leaf_thickness + 4.,
                            [0.18, 0.19, 0.21, alpha],
                        );
                    }
                } else {
                    let (left, right) = if o.effective_mechanism()
                        == domowik_format::OpeningMechanism::WindowSideHung
                    {
                        walls::leaf_endpoints(o, left, right)
                    } else {
                        (left, right)
                    };
                    b.box_segment(
                        format!("window:{}", o.id),
                        left,
                        right,
                        bottom,
                        o.height_mm,
                        8.,
                        [0.5, 0.75, 0.9, 0.25 * alpha],
                    );
                    if let Some(ref sill) = o.window_sill {
                        let sill_h = sill.thickness_mm.min(o.sill_mm);
                        if sill_h > 0.0 {
                            let [sr, sg, sb] =
                                sill.color.map(|c| c.rgb()).unwrap_or(DEFAULT_SILL_RGB);
                            let sill_color = [sr, sg, sb, alpha];
                            let sill_bottom = level.elevation_mm + o.sill_mm - sill_h;
                            let sill_x0 = (x - sill.overhang_mm).clamp(0.0, length);
                            let sill_x1 = (y + sill.overhang_mm).clamp(0.0, length);
                            b.wall_slab(
                                format!("sill:{}", o.id),
                                at(sill_x0),
                                at(sill_x1),
                                sill_bottom,
                                sill_h,
                                (
                                    -half - sill.right_projection_mm,
                                    half + sill.left_projection_mm,
                                ),
                                [sill_color, sill_color],
                            );
                        }
                    }
                }
                b.box_segment(
                    format!("lintel:{}", o.id),
                    left,
                    right,
                    bottom + o.height_mm - 40.,
                    40.,
                    w.thickness_mm + 20.,
                    [0.95, 0.95, 0.94, alpha],
                );
                if o.depth_mm < w.thickness_mm {
                    let backing = if o.side == domowik_format::Side::Left {
                        (-half, half - o.depth_mm)
                    } else {
                        (-half + o.depth_mm, half)
                    };
                    b.wall_slab(
                        format!("recess:{}", o.id),
                        left,
                        right,
                        bottom,
                        o.height_mm,
                        backing,
                        faces,
                    );
                }
            }
            let wall_regions = domowik_format::finishes::wall_finish_regions(w)?;
            for region in wall_regions {
                let rects = domowik_format::finishes::wall_finish_region_rectangles_on_wall(
                    &region,
                    w,
                    &doc.openings,
                );
                b.wall_finish_region_quads(w, level.elevation_mm, &region, &rects, alpha)?;
            }
        }
        for (i, join) in solids.joins.iter().enumerate() {
            let members: Vec<_> = join
                .members
                .iter()
                .filter_map(|m| doc.wall(solids.ids[m.wall]))
                .collect();
            let height = members
                .iter()
                .map(|w| w.height_mm)
                .fold(f64::INFINITY, f64::min);
            if !height.is_finite() {
                continue;
            }
            // Each wedge between member axes takes the lower-UUID bounding
            // face; a join whose wedges agree stays one patch.
            let wedges: Vec<_> = walls::join_wedges(&solids.walls, join)
                .into_iter()
                .map(|wedge| {
                    let (wall, side) = *wedge
                        .faces
                        .iter()
                        .min_by_key(|(w, _)| solids.ids[*w])
                        .expect("two faces");
                    let color = doc
                        .wall(solids.ids[wall])
                        .map(|w| wall_faces(w, alpha)[usize::from(side == Side::Right)])
                        .unwrap_or(wall_faces_default(alpha));
                    (color, wedge.pieces)
                })
                .collect();
            let Some(first) = wedges.first() else {
                continue;
            };
            if wedges.iter().all(|(c, _)| *c == first.0) {
                let patch = walls::join_patch(&solids.walls, join);
                b.polygon(
                    format!("join:{}:{i}", level.id),
                    &Polygon {
                        outer: patch,
                        holes: vec![],
                    },
                    level.elevation_mm,
                    height,
                    first.0,
                )?;
                continue;
            }
            let mut k = 0;
            for (color, pieces) in wedges {
                for outer in pieces {
                    b.polygon(
                        format!("join:{}:{i}:{k}", level.id),
                        &Polygon {
                            outer,
                            holes: vec![],
                        },
                        level.elevation_mm,
                        height,
                        color,
                    )?;
                    k += 1;
                }
            }
        }
        let height_ratio_for = |inst: &domowik_format::AssetInstance| -> f64 {
            let mesh_key = instance_mesh_overrides
                .get(&inst.id)
                .cloned()
                .or_else(|| asset_base_mesh_key(inst));
            mesh_key
                .as_deref()
                .and_then(|k| models.get(k))
                .map(|&m| if m > 0. { m } else { 0.001 })
                .unwrap_or(1.0)
        };
        let mut pending_shadows: Vec<(Uuid, Node)> = Vec::new();
        for a in doc.asset_instances_on_level(level.id) {
            let is_placeholder = a.is_placeholder();
            let mesh_key = instance_mesh_overrides
                .get(&a.id)
                .cloned()
                .or_else(|| asset_base_mesh_key(a));
            let model = mesh_key.as_deref().and_then(|k| models.get(k));
            let (key, height_ratio, color) = if let (Some(mesh_key), Some(m)) = (mesh_key, model) {
                required.insert(mesh_key.clone());
                // Positive model proportions must remain exact even for thin
                // objects. A zero-height surface needs only a bounds divisor.
                (
                    mesh_key,
                    if *m > 0. { *m } else { 0.001 },
                    [1., 1., 1., alpha],
                )
            } else {
                if !is_placeholder {
                    b.scene.diagnostics.push(format!(
                        "{}: model unavailable for 3D",
                        a.display_name.as_deref().unwrap_or("Model")
                    ));
                }
                let tint = a
                    .unknown
                    .get("materialColors")
                    .and_then(|v| {
                        v.as_object()
                            .and_then(|m| m.get("default").or_else(|| m.values().next()))
                            .or_else(|| v.as_array().and_then(|arr| arr.first()))
                    })
                    .and_then(|v| v.as_str())
                    .and_then(|hex| domowik_format::appearance::RgbColor::parse(hex).ok())
                    .map(|rgb| {
                        [
                            rgb.0[0] as f32 / 255.0,
                            rgb.0[1] as f32 / 255.0,
                            rgb.0[2] as f32 / 255.0,
                            alpha,
                        ]
                    })
                    .unwrap_or([1., 1., 1., alpha]);
                ("builtin:cube".into(), 1., tint)
            };
            let pose = asset_pose::placement_in_doc(
                doc,
                a,
                b.scene.origin_mm,
                level.elevation_mm,
                height_ratio,
            );
            b.asset_node(
                a.id,
                a.id.to_string(),
                key,
                &pose,
                // Only the level fade marks a model transparent. Source material
                // opacity (USD glass, say) is kept in vertex alpha but drawn in
                // the opaque pass, so it shows solid. Splitting models into
                // opaque and blended parts is not worth it for current plans.
                color,
                height_ratio,
            );
            if let Some(receiver) = resolve_contact_shadow_receiver(
                doc,
                a,
                &pose,
                b.scene.origin_mm,
                level.elevation_mm,
                height_ratio_for,
            ) {
                let (matrix, normal_matrix) = contact_shadow_matrices_for_receiver(&pose, receiver);
                pending_shadows.push((
                    a.id,
                    Node {
                        id: format!("shadow:{}", a.id),
                        mesh: CONTACT_SHADOW_MESH.into(),
                        matrix,
                        normal_matrix,
                        color: [1.0, 1.0, 1.0, CONTACT_SHADOW_ALPHA * alpha],
                        transparent: true,
                    },
                ));
            }
        }
        if !pending_shadows.is_empty() {
            b.scene
                .meshes
                .entry(CONTACT_SHADOW_MESH.into())
                .or_insert_with(contact_shadow);
            for (asset_id, shadow_node) in pending_shadows {
                let shadow_index = b.scene.nodes.len();
                b.scene.nodes.push(shadow_node);
                if let Some(slot) = b.asset_slots.get_mut(&asset_id) {
                    slot.shadow_node_index = Some(shadow_index);
                }
            }
        }
    }
    for s in &doc.staircases {
        let Some(c) = doc.connection(s.connection_id) else {
            b.scene
                .diagnostics
                .push(domowik_geometry::architecture::stair_diagnostic(
                    s,
                    "missing stair connection",
                ));
            continue;
        };
        let visible: Vec<_> = [c.from.level_id, c.to.level_id]
            .into_iter()
            .filter(|id| ids.contains(id))
            .collect();
        if visible.is_empty() {
            continue;
        }
        let alpha = if visible.iter().all(|id| ghosted.contains(id)) {
            0.3
        } else {
            1.0
        };
        let geometry = match domowik_geometry::architecture::stair(doc, s) {
            Ok(geometry) => geometry,
            Err(error) => {
                b.scene
                    .diagnostics
                    .push(domowik_geometry::architecture::stair_diagnostic(s, &error));
                continue;
            }
        };
        for (i, body) in geometry.bodies.iter().enumerate() {
            b.construction(doc, body, &format!("stair:{}:{i}", s.id), alpha, false)?;
        }
    }
    if b.low[0].is_finite() {
        for k in 0..3 {
            b.scene.center[k] = ((b.low[k] + b.high[k]) / 2.) as f32;
        }
        b.scene.radius = ((b.high[0] - b.low[0])
            .hypot(b.high[1] - b.low[1])
            .hypot(b.high[2] - b.low[2])
            / 2.)
            .max(1.) as f32;
    }
    b.scene.required_models = required.into_iter().collect();
    if b.scene.nodes.len() > 20000
        || b.scene.meshes.values().map(Vec::len).sum::<usize>() > 10_000_000
    {
        return Err("Scene exceeds interactive geometry budget".into());
    }
    let static_bounds = b.static_low[0]
        .is_finite()
        .then_some((b.static_low, b.static_high));
    Ok((
        b.scene,
        SceneIncrementalIndex {
            static_bounds,
            asset_slots: b.asset_slots,
        },
    ))
}

/// Reason an incremental pose update declined to patch a cached scene in place
/// and requested a conservative fallback to a full scene rebuild.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncrementalFallback {
    FullRebuildRequired,
    NonFiniteOrigin,
    MissingAssetOrLevel,
    MissingSlot,
    InvalidTransform,
    ShadowTopologyChanged,
}

/// Applies a pose-only [`SceneChangeSet`] in place to a cached [`Scene`] and
/// its [`SceneIncrementalIndex`], preserving `scene.origin_mm`.
///
/// Updates ONLY the affected asset nodes, their contact shadows, and scene
/// framing (`center`/`radius`) in place. Returns `Ok(updated_visible_assets)`
/// on success, or `Err(reason)` without mutating `scene` or `index` if any
/// conservative precondition fails so the caller can fall back atomically to a
/// full rebuild.
pub fn apply_incremental_poses(
    doc: &Document,
    levels: &[Uuid],
    change_set: &SceneChangeSet,
    scene: &mut Scene,
    index: &mut SceneIncrementalIndex,
) -> Result<usize, IncrementalFallback> {
    apply_incremental_poses_to_nodes(
        doc,
        levels,
        change_set,
        scene.origin_mm,
        &mut scene.center,
        &mut scene.radius,
        &mut scene.nodes,
        index,
    )
}

/// Node-slice form of [`apply_incremental_poses`] for callers that store
/// committed scene nodes separately from a serialized [`Scene`].
#[allow(clippy::too_many_arguments)]
pub fn apply_incremental_poses_to_nodes(
    doc: &Document,
    levels: &[Uuid],
    change_set: &SceneChangeSet,
    origin_mm: [f64; 2],
    center: &mut [f32; 3],
    radius: &mut f32,
    nodes: &mut [Node],
    index: &mut SceneIncrementalIndex,
) -> Result<usize, IncrementalFallback> {
    if change_set.full_rebuild_required
        || !change_set.changed_materials.is_empty()
        || !change_set.changed_geometry.is_empty()
        || !change_set.removed_entities.is_empty()
    {
        return Err(IncrementalFallback::FullRebuildRequired);
    }
    if !origin_mm[0].is_finite() || !origin_mm[1].is_finite() {
        return Err(IncrementalFallback::NonFiniteOrigin);
    }
    if change_set.changed_poses.is_empty() {
        return Ok(0);
    }

    struct PendingAssetUpdate {
        id: Uuid,
        node_index: usize,
        tx: AssetNodeTransform,
        shadow: Option<(usize, [f32; 16], [f32; 9])>,
    }

    // Validate and compute every changed visible asset before mutating any state.
    let mut updates = Vec::with_capacity(change_set.changed_poses.len());
    for &id in &change_set.changed_poses {
        let asset = doc
            .asset_instance(id)
            .ok_or(IncrementalFallback::MissingAssetOrLevel)?;
        if !levels.contains(&asset.level_id) {
            continue;
        }
        let level = doc
            .level(asset.level_id)
            .ok_or(IncrementalFallback::MissingAssetOrLevel)?;
        let slot = index
            .asset_slots
            .get(&id)
            .copied()
            .ok_or(IncrementalFallback::MissingSlot)?;
        if slot.node_index >= nodes.len() {
            return Err(IncrementalFallback::MissingSlot);
        }
        let pose = asset_pose::placement_in_doc(
            doc,
            asset,
            origin_mm,
            level.elevation_mm,
            slot.height_ratio,
        );
        let tx = compute_asset_node_transform(&pose, slot.height_ratio)
            .ok_or(IncrementalFallback::InvalidTransform)?;
        let receiver = resolve_contact_shadow_receiver(
            doc,
            asset,
            &pose,
            origin_mm,
            level.elevation_mm,
            |host| {
                index
                    .asset_slots
                    .get(&host.id)
                    .map(|s| s.height_ratio)
                    .unwrap_or(1.0)
            },
        );
        let shadow = match (slot.shadow_node_index, receiver) {
            (Some(shadow_idx), Some(recv)) => {
                if shadow_idx >= nodes.len() {
                    return Err(IncrementalFallback::MissingSlot);
                }
                let (m, nm) = contact_shadow_matrices_for_receiver(&pose, recv);
                Some((shadow_idx, m, nm))
            }
            (None, None) => None,
            // Contact shadow added or removed: conservatively require full rebuild.
            _ => return Err(IncrementalFallback::ShadowTopologyChanged),
        };
        updates.push(PendingAssetUpdate {
            id,
            node_index: slot.node_index,
            tx,
            shadow,
        });
    }

    let updated_count = updates.len();
    for update in updates {
        let node = &mut nodes[update.node_index];
        node.matrix = update.tx.matrix;
        node.normal_matrix = update.tx.normal_matrix;
        if let Some((shadow_idx, m, nm)) = update.shadow {
            let shadow_node = &mut nodes[shadow_idx];
            shadow_node.matrix = m;
            shadow_node.normal_matrix = nm;
        }
        if let Some(slot) = index.asset_slots.get_mut(&update.id) {
            slot.world_bounds = (update.tx.bounds_low, update.tx.bounds_high);
        }
    }

    if updated_count > 0 {
        let (next_center, next_radius) = compute_scene_framing(
            index.static_bounds,
            index.asset_slots.values().map(|slot| slot.world_bounds),
        );
        *center = next_center;
        *radius = next_radius;
    }

    Ok(updated_count)
}
