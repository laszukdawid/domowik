//! Plan-local user models and original 2D footprint semantics (BEHAVIOR-SPEC
//! §10.1/§10.4). Original asset bytes are preserved. Independently implemented
//! format decoders derive size/art; no external application catalog is parsed.

use super::*;
use domowik_format::{AssetInstance, InstanceTransform};
use domowik_geometry::spatial::SpatialIndex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::Path;

/// Cached decoded model meshes by asset digest.
pub(crate) type SceneModels =
    std::collections::BTreeMap<String, std::sync::Arc<domowik_models::ModelMesh>>;

/// View-only 3D ghost preview for an armed model hovering over the 3D view.
/// Never persisted, never in history, never pickable.
#[derive(Clone, PartialEq)]
pub(crate) struct PlacementGhost {
    pub revision: ContentRevision,
    pub digest: Option<String>,
    pub parametric_spec: Option<domowik_format::ParametricAsset>,
    pub level_id: Uuid,
    pub position_mm: [f64; 2],
    pub elevation_mm: f64,
    pub rotation_deg: f64,
    pub dimensions_mm: [f64; 3],
}

impl PlacementGhost {
    pub(crate) fn mesh_key(&self) -> Option<String> {
        self.digest
            .clone()
            .or_else(|| self.parametric_spec.as_ref().map(|s| s.geometry_key()))
    }
}

/// A renderer-view baseline, keyed by document/content revision and visibility.
/// Stores nodes/framing and the scene's own small derived meshes (slabs, join
/// patches, the unit cube) for picking, never another copy of decoded model
/// vertices. Its nodes hold authoritative, untinted poses, so cancelling a
/// preview or changing selection restores them directly.
pub(super) struct CachedScene {
    token: u64,
    revision: ContentRevision,
    levels: Vec<Uuid>,
    ghosted: Vec<Uuid>,
    origin: [f64; 2],
    center: [f32; 3],
    radius: f32,
    diagnostics: Vec<String>,
    /// Authoritative committed document snapshot matching `revision` and
    /// `nodes`, patched in place for changed assets on incremental commits so
    /// ordinary edits never clone the full document.
    doc: Document,
    /// Direct `AssetInstance::id -> index into doc.asset_instances` for O(1)
    /// in-place baseline patching on incremental commits.
    asset_doc_index: HashMap<Uuid, usize>,
    /// Structural/per-asset bounds and O(1) node/shadow slot index from
    /// `domowik_scene::build_indexed`.
    incremental_index: domowik_scene::SceneIncrementalIndex,
    nodes: Vec<domowik_scene::Node>,
    meshes: BTreeMap<String, Vec<f32>>,
    mesh_bounds: HashMap<String, domowik_scene::pick::Bounds>,
    /// Mesh keys currently referenced by the last frame sent to the presenter,
    /// matching `Renderer` / `scene_texture` mesh retention so warm pose updates
    /// never reference a mesh that was retired.
    resident_meshes: HashSet<String>,
}

fn update_pose_node_with_ratio(
    doc: &Document,
    asset: &AssetInstance,
    origin: [f64; 2],
    height_ratio: f64,
    node: &mut domowik_scene::Node,
) -> Option<domowik_scene::AssetNodeTransform> {
    let level = doc.level(asset.level_id)?;
    let p = domowik_scene::asset_pose::placement_in_doc(
        doc,
        asset,
        origin,
        level.elevation_mm,
        height_ratio,
    );
    let tx = domowik_scene::compute_asset_node_transform(&p, height_ratio)?;
    node.matrix = tx.matrix;
    node.normal_matrix = tx.normal_matrix;
    Some(tx)
}

/// Total retained CPU cache bytes across `models`, deduplicating shared
/// [`domowik_models::texture::SharedBytes`] pixel buffers so colour variants on
/// the same textured model do not double-charge their texture pixels against
/// the 128 MiB cache budget (`PERF-05`).
#[cfg(test)]
fn scene_models_cache_bytes(models: &SceneModels) -> usize {
    let mut seen_textures = HashSet::new();
    let mut total = 0usize;
    for m in models.values() {
        total = total.saturating_add(m.cache_bytes_without_texture_pixels());
        if let Some((ptr_id, len)) = m.texture_pixel_allocation() {
            if seen_textures.insert(ptr_id) {
                total = total.saturating_add(len);
            }
        }
    }
    total
}

/// Like [`scene_models_cache_bytes`], projecting the deduplicated cache footprint
/// after adding `candidate`.
fn scene_models_cache_bytes_with(
    models: &SceneModels,
    candidate: &domowik_models::ModelMesh,
) -> usize {
    let mut seen_textures = HashSet::new();
    let mut total = 0usize;
    for m in models.values() {
        total = total.saturating_add(m.cache_bytes_without_texture_pixels());
        if let Some((ptr_id, len)) = m.texture_pixel_allocation() {
            if seen_textures.insert(ptr_id) {
                total = total.saturating_add(len);
            }
        }
    }
    total = total.saturating_add(candidate.cache_bytes_without_texture_pixels());
    if let Some((ptr_id, len)) = candidate.texture_pixel_allocation() {
        if seen_textures.insert(ptr_id) {
            total = total.saturating_add(len);
        }
    }
    total
}

fn update_shadow_node_with_ratio(
    doc: &Document,
    asset: &AssetInstance,
    origin: [f64; 2],
    height_ratio: f64,
    slots: &BTreeMap<Uuid, domowik_scene::AssetSceneSlot>,
    node: &mut domowik_scene::Node,
) {
    let Some(level) = doc.level(asset.level_id) else {
        return;
    };
    let p = domowik_scene::asset_pose::placement_in_doc(
        doc,
        asset,
        origin,
        level.elevation_mm,
        height_ratio,
    );
    let receiver = domowik_scene::resolve_contact_shadow_receiver(
        doc,
        asset,
        &p,
        origin,
        level.elevation_mm,
        |host| slots.get(&host.id).map(|s| s.height_ratio).unwrap_or(1.0),
    )
    .unwrap_or(domowik_scene::ContactShadowReceiver {
        elevation_m: level.elevation_mm / 1000.0,
        on_host_surface: false,
    });
    (node.matrix, node.normal_matrix) =
        domowik_scene::contact_shadow_matrices_for_receiver(&p, receiver);
}

fn placement_ghost_node(
    doc: &Document,
    ghost: &PlacementGhost,
    origin_mm: [f64; 2],
    models: &SceneModels,
) -> Option<(domowik_scene::Node, Option<String>)> {
    let level = doc.level(ghost.level_id)?;
    let [w, d, h] = ghost.dimensions_mm;
    if ![w, d, h].iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    let (mesh_key, height_ratio, required_mesh) = match ghost.mesh_key() {
        Some(key) if models.contains_key(&key) => {
            let ratio = models[&key].height_ratio;
            (
                key.clone(),
                if ratio > 0.0 { ratio } else { 0.001 },
                Some(key),
            )
        }
        _ => ("builtin:cube".to_owned(), 1.0, None),
    };
    let pos_m = [
        (ghost.position_mm[0] - origin_mm[0]) / 1000.0,
        (level.elevation_mm + ghost.elevation_mm) / 1000.0,
        -(ghost.position_mm[1] - origin_mm[1]) / 1000.0,
    ];
    let scale_m = [w / 1000.0, (h / height_ratio) / 1000.0, d / 1000.0];
    let (matrix, normal_matrix) = domowik_scene::asset_pose::matrices(
        pos_m,
        scale_m,
        [0.0, 0.0, ghost.rotation_deg],
        height_ratio,
    );
    let node = domowik_scene::Node {
        id: "ghost:placement".to_owned(),
        mesh: mesh_key,
        matrix,
        normal_matrix,
        // Subtle architectural emerald tint + 62% opacity: real geometry and
        // textures stay legible while clearly reading as an uncommitted preview.
        color: [0.84, 0.97, 0.92, 0.62],
        transparent: true,
    };
    Some((node, required_mesh))
}

fn cached_pose_scene(
    plan: &mut Plan,
    levels: &[Uuid],
    ghosted: &[Uuid],
    token: Option<u64>,
) -> Option<domowik_scene::Scene> {
    let rev = plan.content_revision();
    let ghost = plan
        .active_placement_ghost()
        .filter(|g| levels.contains(&g.level_id))
        .cloned();
    if let Some(ref g) = ghost {
        if let Some(key) = g.mesh_key() {
            if !plan.scene_models.contains_key(&key)
                && !plan.scene_model_errors.contains_key(&key)
                && !plan.scene_preview_over_budget.contains(&key)
            {
                // Decode or synthesize + upload the ghost model once through the full scene path.
                return None;
            }
        }
    }
    let (nodes, origin, center, radius, diagnostics, cache_token) = {
        let cache = plan.view_scene.as_ref()?;
        if token != Some(cache.token)
            || cache.revision != rev
            || cache.levels != levels
            || cache.ghosted != ghosted
        {
            return None;
        }
        let mut nodes = presented_nodes(plan, cache).into_owned();
        if let Some(ref g) = ghost {
            if let Some((g_node, _)) = placement_ghost_node(
                plan.session().document(),
                g,
                cache.origin,
                &plan.scene_models,
            ) {
                nodes.push(g_node);
            }
        }
        if !nodes
            .iter()
            .all(|n| cache.resident_meshes.contains(&n.mesh))
        {
            return None;
        }
        (
            nodes,
            cache.origin,
            cache.center,
            cache.radius,
            cache.diagnostics.clone(),
            cache.token,
        )
    };
    if let Some(cache) = plan.view_scene.as_mut() {
        cache.resident_meshes = nodes.iter().map(|n| n.mesh.clone()).collect();
    }
    // Names-only table: receivers must reuse resident mesh buffers. Keeping
    // names lets scene-wire retain its indexed-instance representation.
    let meshes = nodes.iter().map(|n| (n.mesh.clone(), Vec::new())).collect();
    Some(domowik_scene::Scene {
        instance_only: true,
        scene_token: cache_token,
        pose_version: plan.pose_version,
        origin_mm: origin,
        center,
        radius,
        diagnostics,
        nodes,
        meshes,
        finishes: BTreeMap::new(),
        required_models: vec![],
    })
}

/// Attempts to satisfy a committed document revision by updating only the
/// changed asset poses, contact shadows, and framing bounds in place using the
/// cached baseline's stable origin and direct entity-slot index.
///
/// Conservatively returns `None` (leaving the cached baseline untouched) on
/// any structural, material, geometry, removal, shadow-topology, asset-blob,
/// visibility, resident-mesh, or origin-envelope change so `derive_scene`
/// falls back cleanly to a full rebuild.
fn try_incremental_committed_scene(
    plan: &mut Plan,
    levels: &[Uuid],
    ghosted: &[Uuid],
    token: Option<u64>,
) -> Option<domowik_scene::Scene> {
    let req_token = token?;
    let rev = plan.content_revision();
    if plan.parametric_resize_override().is_some() {
        return None;
    }
    let ghost = plan
        .active_placement_ghost()
        .filter(|g| levels.contains(&g.level_id))
        .cloned();
    if let Some(ref g) = ghost {
        if let Some(key) = g.mesh_key() {
            if !plan.scene_models.contains_key(&key)
                && !plan.scene_model_errors.contains_key(&key)
                && !plan.scene_preview_over_budget.contains(&key)
            {
                return None;
            }
        }
    }

    // Validate preconditions and classify the document diff on read-only borrows
    // before mutating the cached baseline.
    let (change_set, ghost_node) = {
        let cache = plan.view_scene.as_ref()?;
        if cache.token != req_token
            || cache.levels != levels
            || cache.ghosted != ghosted
            || cache.revision.0 == rev.0
            || cache.revision.1 != rev.1
        {
            return None;
        }
        let current_doc = plan.session().document();
        let change_set = domowik_scene::classify_document_diff_with_origin(
            &cache.doc,
            current_doc,
            Some(levels),
            Some(cache.origin),
        );
        if change_set.full_rebuild_required
            || !change_set.changed_materials.is_empty()
            || !change_set.changed_geometry.is_empty()
            || !change_set.removed_entities.is_empty()
        {
            return None;
        }
        for id in &change_set.changed_poses {
            if !cache.asset_doc_index.contains_key(id) {
                return None;
            }
        }
        let ghost_node = ghost.as_ref().and_then(|g| {
            placement_ghost_node(current_doc, g, cache.origin, &plan.scene_models).map(|(n, _)| n)
        });
        if let Some(ref g_node) = ghost_node {
            if !cache.resident_meshes.contains(&g_node.mesh) {
                return None;
            }
        }
        if !cache
            .nodes
            .iter()
            .all(|n| cache.resident_meshes.contains(&n.mesh))
        {
            return None;
        }
        (change_set, ghost_node)
    };

    // Transactional in-place patch of only the affected asset nodes/shadows/bounds
    // and their entries in `cache.doc` (zero full-document cloning).
    {
        let (current_doc, view_scene) = plan.doc_and_view_scene_mut();
        let cache = view_scene.as_mut()?;
        domowik_scene::apply_incremental_poses_to_nodes(
            current_doc,
            levels,
            &change_set,
            cache.origin,
            &mut cache.center,
            &mut cache.radius,
            &mut cache.nodes,
            &mut cache.incremental_index,
        )
        .ok()?;
        for id in &change_set.changed_poses {
            if let (Some(&doc_idx), Some(updated)) = (
                cache.asset_doc_index.get(id),
                current_doc.asset_instance(*id),
            ) {
                if let Some(slot) = cache.doc.asset_instances.get_mut(doc_idx) {
                    if slot.id == *id {
                        *slot = updated.clone();
                    }
                }
            }
        }
        if change_set.changed_poses.is_empty() {
            if cache.doc.labels != current_doc.labels {
                cache.doc.labels = current_doc.labels.clone();
            }
            if cache.doc.dimensions != current_doc.dimensions {
                cache.doc.dimensions = current_doc.dimensions.clone();
            }
        }
        cache.revision = rev;
    }

    plan.next_scene_token += 1;
    let next_token = plan.next_scene_token;
    plan.incremental_commits += 1;
    if let Some(cache) = plan.view_scene.as_mut() {
        cache.token = next_token;
    }

    let (nodes, origin, center, radius, diagnostics) = {
        let cache = plan.view_scene.as_ref()?;
        let mut nodes = presented_nodes(plan, cache).into_owned();
        if let Some(g_node) = ghost_node {
            nodes.push(g_node);
        }
        (
            nodes,
            cache.origin,
            cache.center,
            cache.radius,
            cache.diagnostics.clone(),
        )
    };
    if let Some(cache) = plan.view_scene.as_mut() {
        cache.resident_meshes = nodes.iter().map(|n| n.mesh.clone()).collect();
    }
    let meshes = nodes.iter().map(|n| (n.mesh.clone(), Vec::new())).collect();
    Some(domowik_scene::Scene {
        instance_only: true,
        scene_token: next_token,
        pose_version: plan.pose_version,
        origin_mm: origin,
        center,
        radius,
        diagnostics,
        nodes,
        meshes,
        finishes: BTreeMap::new(),
        required_models: vec![],
    })
}

/// Plan entity ids among editor selection ids. Selection is a display hint:
/// ids that are not entities are ignored rather than refusing the request.
fn entity_set(ids: &[String]) -> HashSet<Uuid> {
    ids.iter()
        .filter_map(|id| Uuid::parse_str(id).ok())
        .collect()
}

/// The cached view scene when it still matches the presenter's baseline and
/// the presenter has drawn the current pose overlay.
fn current_view_scene<'a>(
    plan: &'a Plan,
    levels: &[Uuid],
    ghosted: &[Uuid],
    token: u64,
    pose_version: u64,
) -> Option<&'a CachedScene> {
    plan.view_scene.as_ref().filter(|cache| {
        pose_version == plan.pose_version
            && cache.token == token
            && cache.revision == plan.content_revision()
            && cache.levels == levels
            && cache.ghosted == ghosted
    })
}

/// The cached nodes as presented: committed poses with the live pose overlay
/// applied, so queries see what the last instance update drew. Borrowed
/// unless an overlay is active.
fn presented_nodes<'a>(
    plan: &Plan,
    cache: &'a CachedScene,
) -> std::borrow::Cow<'a, [domowik_scene::Node]> {
    let Some(previews) = plan.pose_previews().filter(|p| !p.is_empty()) else {
        return std::borrow::Cow::Borrowed(&cache.nodes);
    };
    let doc = plan.session().document();
    let mut nodes = cache.nodes.clone();
    for (id, preview) in previews {
        let Some(slot) = cache.incremental_index.asset_slots.get(id) else {
            continue;
        };
        if let Some(node) = nodes.get_mut(slot.node_index) {
            update_pose_node_with_ratio(doc, preview, cache.origin, slot.height_ratio, node);
        }
        if let Some(shadow_idx) = slot.shadow_node_index {
            if let Some(shadow_node) = nodes.get_mut(shadow_idx) {
                update_shadow_node_with_ratio(
                    doc,
                    preview,
                    cache.origin,
                    slot.height_ratio,
                    &cache.incremental_index.asset_slots,
                    shadow_node,
                );
            }
        }
    }
    std::borrow::Cow::Owned(nodes)
}

/// Local bounds for a node's mesh key: the scene's own meshes, else a model.
fn scene_bounds(
    plan: &Plan,
    cache: &CachedScene,
    key: &str,
) -> Option<domowik_scene::pick::Bounds> {
    cache
        .mesh_bounds
        .get(key)
        .or_else(|| plan.scene_model_bounds.get(key))
        .copied()
}

/// A node's mesh with its cached bounds: the scene's own, else a model.
fn scene_mesh<'a>(
    plan: &'a Plan,
    cache: &'a CachedScene,
    key: &str,
) -> Option<domowik_scene::pick::MeshView<'a>> {
    let vertices = cache
        .meshes
        .get(key)
        .or_else(|| plan.scene_models.get(key).map(|m| &m.vertices))?;
    Some(domowik_scene::pick::MeshView {
        vertices,
        bounds: scene_bounds(plan, cache, key)?,
    })
}

/// Internal ray pick result shared by `pick3d` and `placement3d`.
struct RawPick3d {
    hit: domowik_scene::pick::Hit,
    kind: domowik_scene::pick::EntityKind,
    surface: &'static str,
    entity_id: Uuid,
    level_id: Option<Uuid>,
}

fn pick_surface_name(node_id: &str, kind: domowik_scene::pick::EntityKind) -> &'static str {
    match kind {
        domowik_scene::pick::EntityKind::Wall => "wall",
        domowik_scene::pick::EntityKind::Opening => "opening",
        domowik_scene::pick::EntityKind::Asset => "asset",
        domowik_scene::pick::EntityKind::Structure => {
            if node_id.starts_with("floor:") {
                "floor"
            } else if node_id.starts_with("join:") {
                "join"
            } else {
                "structure"
            }
        }
    }
}

fn ray_pick_3d(
    plan: &Plan,
    cache: &CachedScene,
    ghosted: &[Uuid],
    range: [f64; 2],
    origin: [f64; 3],
    direction: [f64; 3],
) -> Option<RawPick3d> {
    use domowik_scene::pick::{self, EntityKind};
    let doc = plan.session().document();
    let ghosted_levels: HashSet<Uuid> = ghosted.iter().copied().collect();
    let mut hidden: HashSet<Uuid> = ghosted_levels.clone();
    let ghost_walls: HashSet<Uuid> = doc
        .walls
        .iter()
        .filter(|w| ghosted_levels.contains(&w.level_id))
        .map(|w| w.id)
        .collect();
    hidden.extend(&ghost_walls);
    hidden.extend(
        doc.openings
            .iter()
            .filter(|o| ghost_walls.contains(&o.host_wall_id))
            .map(|o| o.id),
    );
    hidden.extend(
        doc.asset_instances
            .iter()
            .filter(|a| ghosted_levels.contains(&a.level_id))
            .map(|a| a.id),
    );
    let nodes = presented_nodes(plan, cache);
    let hit = pick::pick(
        &nodes,
        origin,
        direction,
        range,
        |key| scene_mesh(plan, cache, key),
        |node| pick::node_entity(&node.id).is_none_or(|(_, id)| hidden.contains(&id)),
    )?;
    let node_id = &nodes[hit.node].id;
    let (kind, id) = pick::node_entity(node_id).expect("skip rejects unknown ids");
    let surface = pick_surface_name(node_id, kind);
    let level_id = match kind {
        EntityKind::Structure => Some(id),
        EntityKind::Wall => doc.wall(id).map(|w| w.level_id),
        EntityKind::Opening => doc
            .openings
            .iter()
            .find(|o| o.id == id)
            .and_then(|o| doc.wall(o.host_wall_id))
            .map(|w| w.level_id),
        EntityKind::Asset => doc.asset_instance(id).map(|a| a.level_id),
    };
    Some(RawPick3d {
        hit,
        kind,
        surface,
        entity_id: id,
        level_id,
    })
}

/// The first visible surface along a camera ray within `range` metres, in
/// the presented scene. Ghosted levels are transparent to picking.
/// `{"hit":null}` when the ray meets nothing.
fn pick_3d(
    plan: &Plan,
    cache: &CachedScene,
    ghosted: &[Uuid],
    range: [f64; 2],
    origin: [f64; 3],
    direction: [f64; 3],
) -> Value {
    use domowik_scene::pick::EntityKind;
    let Some(picked) = ray_pick_3d(plan, cache, ghosted, range, origin, direction) else {
        return json!({"hit": null});
    };
    json!({"hit": {
        "kind": picked.kind.as_str(),
        "surface": picked.surface,
        "entityId": (picked.kind != EntityKind::Structure).then_some(picked.entity_id),
        "levelId": picked.level_id,
        "pointM": picked.hit.point,
        "normalM": picked.hit.normal,
        "distanceM": picked.hit.distance,
    }})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlacementMode3d {
    WallOnly,
    Ceiling,
    FloorSurface,
    FloorOrSurface,
}

impl PlacementMode3d {
    fn from_query(q: &Placement3dQuery) -> Self {
        match q.default_attachment.as_deref() {
            Some("wall") => Self::WallOnly,
            Some("ceiling") => Self::Ceiling,
            Some("floorSurface") => Self::FloorSurface,
            _ if q.wall_mount => Self::WallOnly,
            _ => Self::FloorOrSurface,
        }
    }
}

struct WallFaceHit<'a> {
    wall: &'a domowik_format::Wall,
    level: &'a domowik_format::Level,
    side: domowik_format::Side,
    u: f64,
    outward_n: [f64; 2],
    yaw_deg: f64,
    is_vertical: bool,
    hit_elev_mm: f64,
}

enum WallHitSurface<'a> {
    Face(WallFaceHit<'a>),
    EndCap {
        wall: &'a domowik_format::Wall,
        level: &'a domowik_format::Level,
        point_plan: [f64; 2],
        outward_n: [f64; 2],
        yaw_deg: f64,
    },
}

struct ResolvedPlacement3d {
    surface: &'static str,
    level_id: Uuid,
    position_mm: [f64; 2],
    elevation_mm: f64,
    rotation_deg: f64,
    attachment: Option<domowik_format::AssetAttachment>,
    point_m: [f64; 3],
    normal_m: [f64; 3],
    preview_footprint_mm: Option<[f64; 3]>,
    preview_corners_m: Option<[[f64; 3]; 4]>,
    preview_front_m: Option<[f64; 3]>,
    preview_anchor_m: Option<[f64; 3]>,
}

fn world_point_from_plan(origin_mm: [f64; 2], plan_mm: [f64; 2], world_y_mm: f64) -> [f64; 3] {
    [
        (plan_mm[0] - origin_mm[0]) / 1000.0,
        world_y_mm / 1000.0,
        -(plan_mm[1] - origin_mm[1]) / 1000.0,
    ]
}

fn plan_from_world(origin_mm: [f64; 2], point_m: [f64; 3]) -> [f64; 2] {
    [
        origin_mm[0] + point_m[0] * 1000.0,
        origin_mm[1] - point_m[2] * 1000.0,
    ]
}

fn ray_horizontal_plane(
    origin_m: [f64; 3],
    direction: [f64; 3],
    range_m: [f64; 2],
    plane_y_m: f64,
    origin_mm: [f64; 2],
) -> Option<([f64; 3], [f64; 2])> {
    let len = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !len.is_finite()
        || len <= 1e-12
        || origin_m.iter().any(|v| !v.is_finite())
        || !plane_y_m.is_finite()
    {
        return None;
    }
    let d = direction.map(|v| v / len);
    if d[1].abs() <= 1e-5 {
        return None;
    }
    let t = (plane_y_m - origin_m[1]) / d[1];
    let [near, far] = range_m;
    if !t.is_finite() || t <= 0.0 || t < near || t > far {
        return None;
    }
    let point_m = std::array::from_fn(|k| origin_m[k] + d[k] * t);
    let plan_mm = plan_from_world(origin_mm, point_m);
    if plan_mm
        .iter()
        .any(|v| !v.is_finite() || v.abs() > domowik_format::COORD_BOUND_MM)
    {
        return None;
    }
    Some((point_m, plan_mm))
}

fn wall_surface_from_hit<'a>(
    doc: &'a Document,
    wall_id: Uuid,
    point_m: [f64; 3],
    normal_m: [f64; 3],
    origin_m: [f64; 3],
    origin_mm: [f64; 2],
) -> Option<WallHitSurface<'a>> {
    let wall = doc.wall(wall_id)?;
    let level = doc.level(wall.level_id)?;
    let a = wall.start();
    let b = wall.end();
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 1e-6 {
        return None;
    }
    let tx = dx / len;
    let ty = dy / len;
    let left_n = [-ty, tx];
    let plan = plan_from_world(origin_mm, point_m);
    let plan_n = [normal_m[0], -normal_m[2]];
    let is_vertical = normal_m[1].abs() < 0.5;
    let normal_dot = plan_n[0] * left_n[0] + plan_n[1] * left_n[1];
    // Exposed wall end caps (and opening jambs) have vertical normals aligned
    // along the wall tangent rather than ±left_n. Handle them explicitly so
    // clicks on a cap pin against that cap instead of jumping sideways onto a
    // longitudinal face.
    if is_vertical && normal_dot.abs() <= 0.25 {
        let pn_len = plan_n[0].hypot(plan_n[1]);
        if pn_len > 1e-4 {
            let outward_n = [plan_n[0] / pn_len, plan_n[1] / pn_len];
            let yaw_deg = (-outward_n[0])
                .atan2(outward_n[1])
                .to_degrees()
                .rem_euclid(360.0);
            return Some(WallHitSurface::EndCap {
                wall,
                level,
                point_plan: plan,
                outward_n,
                yaw_deg,
            });
        }
    }
    let side = if is_vertical && normal_dot.abs() > 0.25 {
        if normal_dot >= 0.0 {
            domowik_format::Side::Left
        } else {
            domowik_format::Side::Right
        }
    } else {
        let eye_plan = plan_from_world(origin_mm, origin_m);
        let eye_side = (eye_plan[0] - a.x) * left_n[0] + (eye_plan[1] - a.y) * left_n[1];
        if eye_side >= 0.0 {
            domowik_format::Side::Left
        } else {
            domowik_format::Side::Right
        }
    };
    let along = (plan[0] - a.x) * tx + (plan[1] - a.y) * ty;
    let u = (along / len).clamp(0.0, 1.0);
    let (outward_n, yaw_deg) = match side {
        domowik_format::Side::Left => (left_n, dy.atan2(dx).to_degrees().rem_euclid(360.0)),
        domowik_format::Side::Right => (
            [-left_n[0], -left_n[1]],
            (dy.atan2(dx).to_degrees() + 180.0).rem_euclid(360.0),
        ),
    };
    let hit_elev_mm = point_m[1] * 1000.0 - level.elevation_mm;
    Some(WallHitSurface::Face(WallFaceHit {
        wall,
        level,
        side,
        u,
        outward_n,
        yaw_deg,
        is_vertical,
        hit_elev_mm,
    }))
}

/// Resolves the storey beneath a downward-facing underside hit (e.g. looking up
/// at an upper storey's floor slab from the room below).
fn level_below_underside(
    doc: &Document,
    level_ids: &[Uuid],
    ghosted_ids: &[Uuid],
    hit_y_mm: f64,
    fallback: Uuid,
) -> Uuid {
    let best_in = |only_visible_unghosted: bool| -> Option<Uuid> {
        doc.levels
            .iter()
            .filter(|l| {
                l.elevation_mm < hit_y_mm - 1.0
                    && (!only_visible_unghosted
                        || (level_ids.contains(&l.id) && !ghosted_ids.contains(&l.id)))
            })
            .max_by(|a, b| a.elevation_mm.total_cmp(&b.elevation_mm))
            .map(|l| l.id)
    };
    best_in(true).or_else(|| best_in(false)).unwrap_or(fallback)
}

/// Support half-extent of a horizontal `[width, depth, _]` footprint rotated by
/// `yaw_deg` along unit plan normal `normal_plan = [nx, ny]`.
///
/// Local `+X` (width) maps to `(cos, sin)` and local `+Z` (depth) maps to
/// `(sin, -cos)`, matching `domowik_scene::matrix`.
fn rotated_footprint_half_extent(
    dims_mm: Option<[f64; 3]>,
    yaw_deg: f64,
    normal_plan: [f64; 2],
) -> f64 {
    let Some([w, d, _]) = dims_mm else {
        return 0.0;
    };
    let (s, c) = yaw_deg.rem_euclid(360.0).to_radians().sin_cos();
    let ux_dot = (c * normal_plan[0] + s * normal_plan[1]).abs();
    let uz_dot = (s * normal_plan[0] - c * normal_plan[1]).abs();
    (w / 2.0) * ux_dot + (d / 2.0) * uz_dot
}

fn horizontal_preview_geometry(
    origin_mm: [f64; 2],
    position_mm: [f64; 2],
    world_y_mm: f64,
    yaw_deg: f64,
    dims_mm: [f64; 3],
) -> ([[f64; 3]; 4], [f64; 3]) {
    let [w, d, _] = dims_mm;
    let (s, c) = yaw_deg.rem_euclid(360.0).to_radians().sin_cos();
    let local_to_world = |lx: f64, lz: f64| -> [f64; 3] {
        let px = position_mm[0] + c * lx + s * lz;
        let py = position_mm[1] + s * lx - c * lz;
        world_point_from_plan(origin_mm, [px, py], world_y_mm)
    };
    let corners = [
        local_to_world(-w / 2.0, d / 2.0),
        local_to_world(w / 2.0, d / 2.0),
        local_to_world(w / 2.0, -d / 2.0),
        local_to_world(-w / 2.0, -d / 2.0),
    ];
    let arrow_ext = (d * 0.25).clamp(80.0, 240.0);
    let front = local_to_world(0.0, -d / 2.0 - arrow_ext);
    (corners, front)
}

fn wall_preview_geometry(
    origin_mm: [f64; 2],
    wall: &domowik_format::Wall,
    level_elev_mm: f64,
    side: domowik_format::Side,
    u: f64,
    elev_mm: f64,
    dims_mm: [f64; 3],
) -> Option<([[f64; 3]; 4], [f64; 3])> {
    let a = wall.start();
    let b = wall.end();
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 1e-6 {
        return None;
    }
    let tx = dx / len;
    let ty = dy / len;
    let (nx, ny) = match side {
        domowik_format::Side::Left => (-ty, tx),
        domowik_format::Side::Right => (ty, -tx),
    };
    let [w, d, h] = dims_mm;
    let face_offset = wall.thickness_mm / 2.0 + 4.0;
    let fx = a.x + dx * u + nx * face_offset;
    let fy = a.y + dy * u + ny * face_offset;
    let y0 = level_elev_mm + elev_mm;
    let y1 = y0 + h;
    let corners = [
        world_point_from_plan(origin_mm, [fx - tx * w / 2.0, fy - ty * w / 2.0], y0),
        world_point_from_plan(origin_mm, [fx + tx * w / 2.0, fy + ty * w / 2.0], y0),
        world_point_from_plan(origin_mm, [fx + tx * w / 2.0, fy + ty * w / 2.0], y1),
        world_point_from_plan(origin_mm, [fx - tx * w / 2.0, fy - ty * w / 2.0], y1),
    ];
    let arrow_ext = d.clamp(80.0, 220.0);
    let front = world_point_from_plan(
        origin_mm,
        [fx + nx * arrow_ext, fy + ny * arrow_ext],
        (y0 + y1) / 2.0,
    );
    Some((corners, front))
}

fn resolve_wall_attachment_result(
    doc: &Document,
    origin_mm: [f64; 2],
    att: domowik_format::AssetAttachment,
    known_dims: Option<[f64; 3]>,
    fallback_point_m: [f64; 3],
    fallback_normal_m: [f64; 3],
) -> Result<ResolvedPlacement3d, String> {
    let domowik_format::AssetAttachment::Wall {
        host_wall_id,
        side,
        u,
        elevation_mm,
        inset_mm,
    } = att
    else {
        return Err("Expected wall attachment".into());
    };
    let wall = doc
        .wall(host_wall_id)
        .ok_or_else(|| "Wall host is no longer present".to_owned())?;
    let level = doc
        .level(wall.level_id)
        .ok_or_else(|| "Wall level is no longer present".to_owned())?;
    let depth_mm = known_dims.map_or(0.0, |d| d[1]);
    let height_mm = known_dims.map_or(0.0, |d| d[2]);
    let dummy = AssetInstance {
        id: Uuid::nil(),
        level_id: wall.level_id,
        source: domowik_format::AssetSource::Placeholder,
        transform: InstanceTransform::default(),
        display_name: None,
        attachment: Some(domowik_format::AssetAttachment::Wall {
            host_wall_id,
            side,
            u,
            elevation_mm,
            inset_mm,
        }),
        role: None,
        unknown: serde_json::Map::new(),
    };
    let pose = domowik_format::layout::resolve_asset_pose(doc, &dummy, depth_mm, height_mm);
    let a = wall.start();
    let b = wall.end();
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    let (point_m, normal_m) = if len.is_finite() && len > 1e-6 {
        let tx = dx / len;
        let ty = dy / len;
        let (nx, ny) = match side {
            domowik_format::Side::Left => (-ty, tx),
            domowik_format::Side::Right => (ty, -tx),
        };
        let fx = a.x + dx * u + nx * (wall.thickness_mm / 2.0);
        let fy = a.y + dy * u + ny * (wall.thickness_mm / 2.0);
        (
            world_point_from_plan(
                origin_mm,
                [fx, fy],
                level.elevation_mm + elevation_mm + height_mm / 2.0,
            ),
            [nx, 0.0, -ny],
        )
    } else {
        (fallback_point_m, fallback_normal_m)
    };
    let (preview_corners_m, preview_front_m) = known_dims
        .and_then(|dims| {
            wall_preview_geometry(
                origin_mm,
                wall,
                level.elevation_mm,
                side,
                u,
                elevation_mm,
                dims,
            )
        })
        .unzip();
    Ok(ResolvedPlacement3d {
        surface: "wall",
        level_id: wall.level_id,
        position_mm: [
            pose.translation_mm[0].round(),
            pose.translation_mm[1].round(),
        ],
        elevation_mm: pose.elevation_mm,
        rotation_deg: pose.rotation_deg,
        attachment: Some(domowik_format::AssetAttachment::Wall {
            host_wall_id,
            side,
            u,
            elevation_mm,
            inset_mm,
        }),
        point_m,
        normal_m,
        preview_footprint_mm: known_dims,
        preview_corners_m,
        preview_front_m,
        preview_anchor_m: None,
    })
}

fn apply_parametric_placement_defaults(
    query: &mut Placement3dQuery,
    spec: &domowik_format::ParametricAsset,
) {
    if query.default_attachment.is_none() {
        if let Some(wall_elev) = spec.default_wall_elevation_mm() {
            query.default_attachment = Some("wall".to_owned());
            if query.default_elevation_mm.is_none() {
                query.default_elevation_mm = Some(wall_elev);
            }
        } else if let domowik_format::AssetAttachment::FloorSurface { thickness_mm } =
            spec.default_attachment()
        {
            query.default_attachment = Some("floorSurface".to_owned());
            if query.floor_surface_thickness_mm.is_none() {
                query.floor_surface_thickness_mm = Some(thickness_mm);
            }
        }
    } else if query.default_attachment.as_deref() == Some("wall")
        && query.default_elevation_mm.is_none()
    {
        query.default_elevation_mm = spec.default_wall_elevation_mm();
    } else if query.default_attachment.as_deref() == Some("floorSurface")
        && query.floor_surface_thickness_mm.is_none()
    {
        if let domowik_format::AssetAttachment::FloorSurface { thickness_mm } =
            spec.default_attachment()
        {
            query.floor_surface_thickness_mm = Some(thickness_mm);
        }
    }
}

/// Resolves a 3D camera ray against the presented scene (and active level
/// ground/ceiling plane fallback) into an authoritative placement pose.
///
/// Pure view/geometry computation: never mutates the document. Shared by both
/// live hover previews (`placement3d`) and committing `place` requests.
fn resolve_placement_3d(
    plan: &Plan,
    cache: &CachedScene,
    query: &Placement3dQuery,
    explicit_dims: Option<[f64; 3]>,
) -> Result<ResolvedPlacement3d, String> {
    use domowik_scene::pick::EntityKind;
    let doc = plan.session().document();
    let active_level = doc
        .level(query.active_level_id)
        .ok_or_else(|| "Unknown active level".to_owned())?;
    let user_rotation_deg = if query.rotation_deg.is_finite() {
        query.rotation_deg.rem_euclid(360.0)
    } else {
        return Err("Placement rotation must be finite".into());
    };
    let known_dims = explicit_dims.or(query.dimensions_mm).filter(|d| {
        d.iter()
            .all(|v| v.is_finite() && *v > 0.0 && *v <= MAX_DIMENSION_MM)
    });
    let depth_for_offset = known_dims.map_or(0.0, |d| d[1]);
    let height_for_offset = known_dims.map_or(0.0, |d| d[2]);
    let mode = PlacementMode3d::from_query(query);
    let default_wall_elev = query
        .default_elevation_mm
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= domowik_format::COORD_BOUND_MM)
        .unwrap_or(1100.0);
    let range = query.range_m.unwrap_or([0.0, f64::INFINITY]);
    let picked = ray_pick_3d(
        plan,
        cache,
        &query.ghosted_ids,
        range,
        query.origin_m,
        query.direction,
    );

    let horizontal_result = |surface: &'static str,
                             level_id: Uuid,
                             position_mm: [f64; 2],
                             elevation_mm: f64,
                             rotation_deg: f64,
                             attachment: Option<domowik_format::AssetAttachment>,
                             normal_m: [f64; 3],
                             preview_anchor_m: Option<[f64; 3]>|
     -> Result<ResolvedPlacement3d, String> {
        let level = doc
            .level(level_id)
            .ok_or_else(|| "Unknown target level".to_owned())?;
        let pos = [position_mm[0].round(), position_mm[1].round()];
        if pos
            .iter()
            .any(|v| !v.is_finite() || v.abs() > domowik_format::COORD_BOUND_MM)
        {
            return Err("Target point is outside the supported coordinate range".into());
        }
        let effective_dims = known_dims.map(|[w, d, h]| {
            let effective_h = match attachment {
                Some(domowik_format::AssetAttachment::FloorSurface { thickness_mm })
                    if thickness_mm.is_finite() && thickness_mm > 0.0 =>
                {
                    thickness_mm
                }
                _ => h,
            };
            [w, d, effective_h]
        });
        let effective_height = effective_dims.map_or(height_for_offset, |d| d[2]);
        let resolved_elev = match attachment {
            Some(
                domowik_format::AssetAttachment::Ceiling { .. }
                | domowik_format::AssetAttachment::FloorSurface { .. },
            ) => {
                let dummy = AssetInstance {
                    id: Uuid::nil(),
                    level_id,
                    source: domowik_format::AssetSource::Placeholder,
                    transform: InstanceTransform {
                        translation_mm: pos,
                        rotation_deg,
                        ..Default::default()
                    },
                    display_name: None,
                    attachment: attachment.clone(),
                    role: None,
                    unknown: serde_json::Map::new(),
                };
                domowik_format::layout::resolve_asset_pose(
                    doc,
                    &dummy,
                    depth_for_offset,
                    effective_height,
                )
                .elevation_mm
            }
            _ => elevation_mm.round(),
        };
        let lift_mm = match attachment {
            Some(domowik_format::AssetAttachment::Ceiling { .. }) => 0.0,
            _ => 4.0,
        };
        let point_m = world_point_from_plan(cache.origin, pos, level.elevation_mm + resolved_elev);
        let (preview_corners_m, preview_front_m) = effective_dims
            .map(|dims| {
                horizontal_preview_geometry(
                    cache.origin,
                    pos,
                    level.elevation_mm + resolved_elev + lift_mm,
                    rotation_deg,
                    dims,
                )
            })
            .unzip();
        Ok(ResolvedPlacement3d {
            surface,
            level_id,
            position_mm: pos,
            elevation_mm: match attachment {
                Some(
                    domowik_format::AssetAttachment::Ceiling { .. }
                    | domowik_format::AssetAttachment::FloorSurface { .. },
                ) => resolved_elev,
                _ => elevation_mm.round(),
            },
            rotation_deg,
            attachment,
            point_m,
            normal_m,
            preview_footprint_mm: effective_dims,
            preview_corners_m,
            preview_front_m,
            preview_anchor_m,
        })
    };

    // Helper: resolve wall/opening hit into a longitudinal `Face` or `EndCap`.
    let wall_hit_for_pick = |p: &RawPick3d| -> Option<WallHitSurface<'_>> {
        let wall_id = match p.kind {
            EntityKind::Wall => Some(p.entity_id),
            EntityKind::Opening => doc
                .openings
                .iter()
                .find(|o| o.id == p.entity_id)
                .map(|o| o.host_wall_id),
            _ => None,
        }?;
        wall_surface_from_hit(
            doc,
            wall_id,
            p.hit.point,
            p.hit.normal,
            query.origin_m,
            cache.origin,
        )
    };

    match mode {
        PlacementMode3d::WallOnly => {
            if let Some(ref p) = picked {
                if let Some(hit) = wall_hit_for_pick(p) {
                    let WallHitSurface::Face(wf) = hit else {
                        return Err(
                            "Aim at a longitudinal wall face to place this wall-mounted item"
                                .into(),
                        );
                    };
                    let max_elev = (wf.wall.height_mm - height_for_offset).max(0.0);
                    let elev = if wf.is_vertical {
                        (wf.hit_elev_mm - height_for_offset / 2.0)
                            .clamp(0.0, max_elev)
                            .round()
                    } else {
                        default_wall_elev.clamp(0.0, max_elev).round()
                    };
                    let att = domowik_format::AssetAttachment::Wall {
                        host_wall_id: wf.wall.id,
                        side: wf.side,
                        u: wf.u,
                        elevation_mm: elev,
                        inset_mm: 0.0,
                    };
                    return resolve_wall_attachment_result(
                        doc,
                        cache.origin,
                        att,
                        known_dims,
                        p.hit.point,
                        p.hit.normal,
                    );
                }
                let level_id = p.level_id.unwrap_or(active_level.id);
                let level_elev = doc.level(level_id).map_or(0.0, |l| l.elevation_mm);
                let plan_pt = plan_from_world(cache.origin, p.hit.point);
                let elev_hint = if p.surface == "join" && p.hit.normal[1].abs() < 0.5 {
                    (p.hit.point[1] * 1000.0 - level_elev - height_for_offset / 2.0).max(0.0)
                } else {
                    default_wall_elev
                };
                if let Some(mut att) = domowik_edit::layout::snap_point_to_wall_attachment(
                    doc,
                    level_id,
                    domowik_format::Point::from(plan_pt),
                    500.0,
                    elev_hint.round(),
                    0.0,
                ) {
                    if let domowik_format::AssetAttachment::Wall {
                        host_wall_id,
                        ref mut elevation_mm,
                        ..
                    } = att
                    {
                        if let Some(w) = doc.wall(host_wall_id) {
                            let max_elev = (w.height_mm - height_for_offset).max(0.0);
                            *elevation_mm = elevation_mm.clamp(0.0, max_elev).round();
                        }
                    }
                    return resolve_wall_attachment_result(
                        doc,
                        cache.origin,
                        att,
                        known_dims,
                        p.hit.point,
                        p.hit.normal,
                    );
                }
                return Err("Aim at a wall to place this wall-mounted item".into());
            }
            if let Some((ground_pt, plan_mm)) = ray_horizontal_plane(
                query.origin_m,
                query.direction,
                range,
                active_level.elevation_mm / 1000.0,
                cache.origin,
            ) {
                if let Some(mut att) = domowik_edit::layout::snap_point_to_wall_attachment(
                    doc,
                    active_level.id,
                    domowik_format::Point::from(plan_mm),
                    500.0,
                    default_wall_elev.round(),
                    0.0,
                ) {
                    if let domowik_format::AssetAttachment::Wall {
                        host_wall_id,
                        ref mut elevation_mm,
                        ..
                    } = att
                    {
                        if let Some(w) = doc.wall(host_wall_id) {
                            let max_elev = (w.height_mm - height_for_offset).max(0.0);
                            *elevation_mm = elevation_mm.clamp(0.0, max_elev).round();
                        }
                    }
                    return resolve_wall_attachment_result(
                        doc,
                        cache.origin,
                        att,
                        known_dims,
                        ground_pt,
                        [0.0, 1.0, 0.0],
                    );
                }
            }
            Err("Aim at a wall to place this wall-mounted item".into())
        }
        PlacementMode3d::Ceiling => {
            let att = Some(domowik_format::AssetAttachment::Ceiling {
                drop_mm: 0.0,
                ceiling_height_mm: None,
            });
            if let Some(ref p) = picked {
                if let Some(hit) = wall_hit_for_pick(p) {
                    let (level_id, level_elev, pos, yaw_deg) = match hit {
                        WallHitSurface::Face(wf) => {
                            let a = wf.wall.start();
                            let b = wf.wall.end();
                            let px = a.x + (b.x - a.x) * wf.u;
                            let py = a.y + (b.y - a.y) * wf.u;
                            let offset = wf.wall.thickness_mm / 2.0 + depth_for_offset / 2.0;
                            (
                                wf.wall.level_id,
                                wf.level.elevation_mm,
                                [px + wf.outward_n[0] * offset, py + wf.outward_n[1] * offset],
                                wf.yaw_deg,
                            )
                        }
                        WallHitSurface::EndCap {
                            wall,
                            level,
                            point_plan,
                            outward_n,
                            yaw_deg,
                        } => {
                            let offset = depth_for_offset / 2.0;
                            (
                                wall.level_id,
                                level.elevation_mm,
                                [
                                    point_plan[0] + outward_n[0] * offset,
                                    point_plan[1] + outward_n[1] * offset,
                                ],
                                yaw_deg,
                            )
                        }
                    };
                    let anchor = world_point_from_plan(cache.origin, pos, level_elev);
                    return horizontal_result(
                        "ceiling",
                        level_id,
                        pos,
                        0.0,
                        yaw_deg,
                        att,
                        [0.0, -1.0, 0.0],
                        Some(anchor),
                    );
                }
                let fallback_level = p.level_id.unwrap_or(active_level.id);
                // Looking up at the underside of an upper floor slab hits with a
                // downward normal (`normal[1] < -0.5`): attach to the room below
                // rather than the upstairs storey's ceiling.
                let level_id = if p.hit.normal[1] < -0.5 {
                    level_below_underside(
                        doc,
                        &query.level_ids,
                        &query.ghosted_ids,
                        p.hit.point[1] * 1000.0,
                        fallback_level,
                    )
                } else {
                    fallback_level
                };
                let level_elev = doc
                    .level(level_id)
                    .map_or(active_level.elevation_mm, |l| l.elevation_mm);
                let pos = plan_from_world(cache.origin, p.hit.point);
                let anchor = world_point_from_plan(cache.origin, pos, level_elev);
                return horizontal_result(
                    "ceiling",
                    level_id,
                    pos,
                    0.0,
                    user_rotation_deg,
                    att,
                    [0.0, -1.0, 0.0],
                    Some(anchor),
                );
            }
            if let Some((ground_pt, plan_mm)) = ray_horizontal_plane(
                query.origin_m,
                query.direction,
                range,
                active_level.elevation_mm / 1000.0,
                cache.origin,
            ) {
                return horizontal_result(
                    "ceiling",
                    active_level.id,
                    plan_mm,
                    0.0,
                    user_rotation_deg,
                    att,
                    [0.0, -1.0, 0.0],
                    Some(ground_pt),
                );
            }
            let ceiling_y_m =
                (active_level.elevation_mm + active_level.default_ceiling_height_mm) / 1000.0;
            if let Some((_, plan_mm)) = ray_horizontal_plane(
                query.origin_m,
                query.direction,
                range,
                ceiling_y_m,
                cache.origin,
            ) {
                let anchor =
                    world_point_from_plan(cache.origin, plan_mm, active_level.elevation_mm);
                return horizontal_result(
                    "ceiling",
                    active_level.id,
                    plan_mm,
                    0.0,
                    user_rotation_deg,
                    att,
                    [0.0, -1.0, 0.0],
                    Some(anchor),
                );
            }
            Err("Aim at the floor or ceiling to place this fixture".into())
        }
        PlacementMode3d::FloorSurface => {
            let thickness_mm = query
                .floor_surface_thickness_mm
                .filter(|v| v.is_finite() && *v > 0.0 && *v <= MAX_DIMENSION_MM)
                .unwrap_or(10.0);
            let att = Some(domowik_format::AssetAttachment::FloorSurface { thickness_mm });
            if let Some(ref p) = picked {
                if let Some(hit) = wall_hit_for_pick(p) {
                    let (level_id, pos, yaw_deg) = match hit {
                        WallHitSurface::Face(wf) => {
                            let a = wf.wall.start();
                            let b = wf.wall.end();
                            let px = a.x + (b.x - a.x) * wf.u;
                            let py = a.y + (b.y - a.y) * wf.u;
                            let offset = wf.wall.thickness_mm / 2.0 + depth_for_offset / 2.0;
                            (
                                wf.wall.level_id,
                                [px + wf.outward_n[0] * offset, py + wf.outward_n[1] * offset],
                                wf.yaw_deg,
                            )
                        }
                        WallHitSurface::EndCap {
                            wall,
                            point_plan,
                            outward_n,
                            yaw_deg,
                            ..
                        } => {
                            let offset = depth_for_offset / 2.0;
                            (
                                wall.level_id,
                                [
                                    point_plan[0] + outward_n[0] * offset,
                                    point_plan[1] + outward_n[1] * offset,
                                ],
                                yaw_deg,
                            )
                        }
                    };
                    return horizontal_result(
                        "againstWall",
                        level_id,
                        pos,
                        0.0,
                        yaw_deg,
                        att,
                        [0.0, 1.0, 0.0],
                        None,
                    );
                }
                if p.hit.normal[1] < -0.5 {
                    return Err("Aim at the floor or a wall to place this item".into());
                }
                let level_id = p.level_id.unwrap_or(active_level.id);
                let pos = plan_from_world(cache.origin, p.hit.point);
                return horizontal_result(
                    "floor",
                    level_id,
                    pos,
                    0.0,
                    user_rotation_deg,
                    att,
                    [0.0, 1.0, 0.0],
                    None,
                );
            }
            if let Some((_, plan_mm)) = ray_horizontal_plane(
                query.origin_m,
                query.direction,
                range,
                active_level.elevation_mm / 1000.0,
                cache.origin,
            ) {
                return horizontal_result(
                    "ground",
                    active_level.id,
                    plan_mm,
                    0.0,
                    user_rotation_deg,
                    att,
                    [0.0, 1.0, 0.0],
                    None,
                );
            }
            Err("Aim at the floor or a wall to place this item".into())
        }
        PlacementMode3d::FloorOrSurface => {
            if let Some(ref p) = picked {
                if let Some(hit) = wall_hit_for_pick(p) {
                    let (level_id, pos, yaw_deg) = match hit {
                        WallHitSurface::Face(wf) => {
                            let a = wf.wall.start();
                            let b = wf.wall.end();
                            let px = a.x + (b.x - a.x) * wf.u;
                            let py = a.y + (b.y - a.y) * wf.u;
                            let offset = wf.wall.thickness_mm / 2.0 + depth_for_offset / 2.0;
                            (
                                wf.wall.level_id,
                                [px + wf.outward_n[0] * offset, py + wf.outward_n[1] * offset],
                                wf.yaw_deg,
                            )
                        }
                        WallHitSurface::EndCap {
                            wall,
                            point_plan,
                            outward_n,
                            yaw_deg,
                            ..
                        } => {
                            let offset = depth_for_offset / 2.0;
                            (
                                wall.level_id,
                                [
                                    point_plan[0] + outward_n[0] * offset,
                                    point_plan[1] + outward_n[1] * offset,
                                ],
                                yaw_deg,
                            )
                        }
                    };
                    return horizontal_result(
                        "againstWall",
                        level_id,
                        pos,
                        0.0,
                        yaw_deg,
                        None,
                        [0.0, 1.0, 0.0],
                        None,
                    );
                }
                match p.kind {
                    EntityKind::Structure => {
                        let level_id = p.level_id.unwrap_or(active_level.id);
                        let plan_pt = plan_from_world(cache.origin, p.hit.point);
                        if p.surface == "join" {
                            if let Some(domowik_format::AssetAttachment::Wall {
                                host_wall_id,
                                side,
                                u,
                                ..
                            }) = domowik_edit::layout::snap_point_to_wall_attachment(
                                doc,
                                level_id,
                                domowik_format::Point::from(plan_pt),
                                500.0,
                                0.0,
                                0.0,
                            ) {
                                if let Some(w) = doc.wall(host_wall_id) {
                                    let a = w.start();
                                    let b = w.end();
                                    let dx = b.x - a.x;
                                    let dy = b.y - a.y;
                                    let len = dx.hypot(dy);
                                    if len.is_finite() && len > 1e-6 {
                                        let tx = dx / len;
                                        let ty = dy / len;
                                        let (nx, ny, yaw_deg) = match side {
                                            domowik_format::Side::Left => (
                                                -ty,
                                                tx,
                                                dy.atan2(dx).to_degrees().rem_euclid(360.0),
                                            ),
                                            domowik_format::Side::Right => (
                                                ty,
                                                -tx,
                                                (dy.atan2(dx).to_degrees() + 180.0)
                                                    .rem_euclid(360.0),
                                            ),
                                        };
                                        let offset = w.thickness_mm / 2.0 + depth_for_offset / 2.0;
                                        let pos = [
                                            a.x + dx * u + nx * offset,
                                            a.y + dy * u + ny * offset,
                                        ];
                                        return horizontal_result(
                                            "againstWall",
                                            level_id,
                                            pos,
                                            0.0,
                                            yaw_deg,
                                            None,
                                            [0.0, 1.0, 0.0],
                                            None,
                                        );
                                    }
                                }
                            }
                            let hn_len = p.hit.normal[0].hypot(-p.hit.normal[2]);
                            let pos = if hn_len > 1e-4 {
                                let nx = p.hit.normal[0] / hn_len;
                                let ny = -p.hit.normal[2] / hn_len;
                                let extent = rotated_footprint_half_extent(
                                    known_dims,
                                    user_rotation_deg,
                                    [nx, ny],
                                );
                                [plan_pt[0] + nx * extent, plan_pt[1] + ny * extent]
                            } else {
                                plan_pt
                            };
                            return horizontal_result(
                                "againstWall",
                                level_id,
                                pos,
                                0.0,
                                user_rotation_deg,
                                None,
                                [0.0, 1.0, 0.0],
                                None,
                            );
                        }
                        if p.hit.normal[1] < -0.5 {
                            return Err(
                                "Aim at the floor, a wall, or a surface to place this item".into(),
                            );
                        }
                        return horizontal_result(
                            "floor",
                            level_id,
                            plan_pt,
                            0.0,
                            user_rotation_deg,
                            None,
                            [0.0, 1.0, 0.0],
                            None,
                        );
                    }
                    EntityKind::Asset => {
                        let level_id = p.level_id.unwrap_or(active_level.id);
                        let level_elev = doc
                            .level(level_id)
                            .map_or(active_level.elevation_mm, |l| l.elevation_mm);
                        let plan_pt = plan_from_world(cache.origin, p.hit.point);
                        let hit_is_rug = doc
                            .asset_instance(p.entity_id)
                            .is_some_and(is_floor_surface);
                        if hit_is_rug {
                            return horizontal_result(
                                "floor",
                                level_id,
                                plan_pt,
                                0.0,
                                user_rotation_deg,
                                None,
                                [0.0, 1.0, 0.0],
                                None,
                            );
                        }
                        if p.hit.normal[1] > 0.995 {
                            let elev = (p.hit.point[1] * 1000.0 - level_elev).max(0.0).round();
                            if elev <= 25.0 {
                                return horizontal_result(
                                    "floor",
                                    level_id,
                                    plan_pt,
                                    0.0,
                                    user_rotation_deg,
                                    None,
                                    [0.0, 1.0, 0.0],
                                    None,
                                );
                            }
                            return horizontal_result(
                                "assetTop",
                                level_id,
                                plan_pt,
                                elev,
                                user_rotation_deg,
                                None,
                                p.hit.normal,
                                None,
                            );
                        }
                        if p.hit.normal[1].abs() >= 0.3 {
                            return Err(
                                "Aim at a flat horizontal surface, wall, or floor to place this item"
                                    .into(),
                            );
                        }
                        let hn_len = p.hit.normal[0].hypot(-p.hit.normal[2]);
                        let pos = if hn_len > 1e-4 {
                            let nx = p.hit.normal[0] / hn_len;
                            let ny = -p.hit.normal[2] / hn_len;
                            let extent = rotated_footprint_half_extent(
                                known_dims,
                                user_rotation_deg,
                                [nx, ny],
                            );
                            [plan_pt[0] + nx * extent, plan_pt[1] + ny * extent]
                        } else {
                            plan_pt
                        };
                        return horizontal_result(
                            "assetSide",
                            level_id,
                            pos,
                            0.0,
                            user_rotation_deg,
                            None,
                            [0.0, 1.0, 0.0],
                            None,
                        );
                    }
                    EntityKind::Wall | EntityKind::Opening => unreachable!("handled above"),
                }
            }
            if let Some((_, plan_mm)) = ray_horizontal_plane(
                query.origin_m,
                query.direction,
                range,
                active_level.elevation_mm / 1000.0,
                cache.origin,
            ) {
                return horizontal_result(
                    "ground",
                    active_level.id,
                    plan_mm,
                    0.0,
                    user_rotation_deg,
                    None,
                    [0.0, 1.0, 0.0],
                    None,
                );
            }
            Err("Aim at the floor or a wall to place this item".into())
        }
    }
}

fn placement_3d_json(resolved: &ResolvedPlacement3d) -> Value {
    json!({
        "surface": resolved.surface,
        "levelId": resolved.level_id,
        "positionMm": resolved.position_mm,
        "elevationMm": resolved.elevation_mm,
        "rotationDeg": resolved.rotation_deg,
        "attachment": resolved.attachment,
        "pointM": resolved.point_m,
        "normalM": resolved.normal_m,
        "previewFootprintMm": resolved.preview_footprint_mm,
        "previewCornersM": resolved.preview_corners_m,
        "previewFrontM": resolved.preview_front_m,
        "previewAnchorM": resolved.preview_anchor_m,
    })
}

const DIRECTORIES: &str = "editorAssetDirectories";
const FOOTPRINT: &str = "editorFootprintMm";
const MAX_DIMENSION_MM: f64 = 1_000_000.0;
const MAX_PROVENANCE_TEXT_BYTES: usize = domowik_assets::descriptor::l19::DISPLAY_BYTES;

/// A plan-session clipboard of captured instances (issue 0113). The clones
/// keep their original levels and translations; paste rebases them so the
/// reference instance's origin lands at the pointer.
pub(crate) struct AssetClipboard {
    instances: Vec<AssetInstance>,
    reference: Uuid,
}

/// Like the wall hit cache, retain one active-level index per accepted revision.
pub(super) struct FootprintIndex {
    level: Uuid,
    revision: ContentRevision,
    instances: Vec<(AssetInstance, domowik_format::ResolvedAssetPose)>,
    spatial: SpatialIndex<usize>,
    /// The conservative bounds each indexed instance contributed to the tree,
    /// in index order — the axis-aligned envelope of the displayed corners.
    /// Marquee candidacy (issue 0111) reuses them verbatim rather than
    /// recomputing, so one revision has one footprint per instance.
    footprint_bounds: Vec<(Aabb, Uuid)>,
}

impl FootprintIndex {
    fn build(
        doc: &Document,
        level: Uuid,
        revision: ContentRevision,
        degraded: &std::collections::HashSet<Uuid>,
    ) -> Self {
        let instances: Vec<_> = doc
            .asset_instances_on_level(level)
            .filter(|a| !degraded.contains(&a.id))
            .map(|a| {
                let pose = resolved_pose_for(doc, a);
                (a.clone(), pose)
            })
            .collect();
        let mut footprint_bounds = Vec::new();
        let spatial =
            SpatialIndex::build(instances.iter().enumerate().filter_map(|(i, (a, pose))| {
                let points = corners_at(a, *pose);
                if points
                    .iter()
                    .flatten()
                    .any(|v| !v.is_finite() || v.abs() > DERIVED_COORD_BOUND_MM)
                {
                    return None;
                }
                let min_x = points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
                let min_y = points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
                let max_x = points
                    .iter()
                    .map(|p| p[0])
                    .fold(f64::NEG_INFINITY, f64::max);
                let max_y = points
                    .iter()
                    .map(|p| p[1])
                    .fold(f64::NEG_INFINITY, f64::max);
                let bounds = Aabb::from_corners(
                    domowik_format::Point::new(min_x, min_y),
                    domowik_format::Point::new(max_x, max_y),
                );
                footprint_bounds.push((bounds, a.id));
                Some((bounds, i))
            }));
        Self {
            level,
            revision,
            instances,
            spatial,
            footprint_bounds,
        }
    }

    /// Marquee candidacies for every indexed (resolved, non-degraded)
    /// instance on the built level (issue 0111): the conservative footprint
    /// bounds the tree was built from. Degraded instances never appear here;
    /// they keep their §9.6 placeholder candidacy in the geometry marquee.
    pub(super) fn footprints(&self) -> Vec<domowik_geometry::hit::AssetFootprint> {
        self.footprint_bounds
            .iter()
            .map(|&(bounds, instance)| domowik_geometry::hit::AssetFootprint { instance, bounds })
            .collect()
    }
}

/// Ensures `plan`'s footprint index matches `level` and the current content
/// revision — the issue-0012 reuse rule, shared by the `hit` request and the
/// marquee's asset candidacy (issue 0111) so both see one revision's verdicts.
pub(super) fn ensure_footprint_index(plan: &mut Plan, level_id: Uuid) {
    let revision = plan.content_revision();
    if !matches!(&plan.asset_hits, Some(index) if index.level == level_id && index.revision == revision)
    {
        let degraded = plan
            .resolutions()
            .iter()
            .filter(|e| e.state.is_degraded())
            .map(|e| e.instance_id)
            .collect();
        plan.asset_hits = Some(FootprintIndex::build(
            plan.session().document(),
            level_id,
            revision,
            &degraded,
        ));
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Placement3dQuery {
    level_ids: Vec<Uuid>,
    #[serde(default)]
    ghosted_ids: Vec<Uuid>,
    active_level_id: Uuid,
    scene_token: u64,
    pose_version: u64,
    #[serde(default)]
    range_m: Option<[f64; 2]>,
    origin_m: [f64; 3],
    direction: [f64; 3],
    #[serde(default)]
    default_attachment: Option<String>,
    #[serde(default)]
    default_elevation_mm: Option<f64>,
    #[serde(default)]
    floor_surface_thickness_mm: Option<f64>,
    #[serde(default)]
    wall_mount: bool,
    #[serde(default)]
    rotation_deg: f64,
    #[serde(default)]
    dimensions_mm: Option<[f64; 3]>,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    parametric_spec: Option<domowik_format::ParametricAsset>,
    #[serde(default)]
    preview: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Request {
    List,
    #[serde(rename_all = "camelCase")]
    Scene {
        level_ids: Vec<Uuid>,
        #[serde(default)]
        ghosted_ids: Vec<Uuid>,
        #[serde(default)]
        selected_ids: Vec<String>,
        #[serde(default)]
        pose_only: bool,
        #[serde(default)]
        scene_token: Option<u64>,
    },
    Mesh {
        digest: String,
    },
    #[serde(rename_all = "camelCase")]
    Preview {
        #[serde(default)]
        digest: Option<String>,
        #[serde(default)]
        instance_id: Option<Uuid>,
        #[serde(default)]
        spec: Option<domowik_format::ParametricAsset>,
        #[serde(default, rename = "materialColors")]
        material_colors: domowik_format::appearance::MaterialColors,
    },
    #[serde(rename_all = "camelCase")]
    Materials {
        #[serde(default)]
        digest: Option<String>,
        #[serde(default)]
        instance_id: Option<Uuid>,
        #[serde(default)]
        spec: Option<domowik_format::ParametricAsset>,
    },
    #[serde(rename_all = "camelCase")]
    Colors {
        instance_id: Uuid,
        material_colors: domowik_format::appearance::MaterialColors,
    },
    #[serde(rename_all = "camelCase")]
    Thumbnail {
        #[serde(default)]
        digest: Option<String>,
        #[serde(default)]
        file: Option<String>,
        #[serde(default)]
        source_directory: Option<String>,
        #[serde(default)]
        spec: Option<domowik_format::ParametricAsset>,
        #[serde(default, rename = "materialColors")]
        material_colors: domowik_format::appearance::MaterialColors,
    },
    #[serde(rename_all = "camelCase")]
    Size {
        #[serde(default)]
        digest: Option<String>,
        #[serde(default)]
        file: Option<String>,
        #[serde(default)]
        source_directory: Option<String>,
        #[serde(default)]
        instance_id: Option<Uuid>,
        #[serde(default)]
        spec: Option<domowik_format::ParametricAsset>,
    },
    ParametricCatalog,
    #[serde(rename_all = "camelCase")]
    PlaceParametric {
        #[serde(default)]
        archetype: Option<String>,
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        spec: Option<domowik_format::ParametricAsset>,
        level_id: Uuid,
        #[serde(default)]
        position_mm: [f64; 2],
        #[serde(default)]
        rotation_deg: Option<f64>,
        #[serde(default)]
        display_name: Option<String>,
        #[serde(default)]
        attachment: Option<domowik_format::AssetAttachment>,
        #[serde(default)]
        role: Option<domowik_format::AssetRole>,
        #[serde(default)]
        snap_to_wall_elevation_mm: Option<f64>,
        #[serde(default)]
        material_colors: Option<domowik_format::appearance::MaterialColors>,
        #[serde(default)]
        placement3d: Option<Box<Placement3dQuery>>,
    },
    #[serde(rename_all = "camelCase")]
    UpdateParametric {
        instance_id: Uuid,
        spec: domowik_format::ParametricAsset,
        #[serde(default)]
        display_name: Option<String>,
        #[serde(default)]
        position_mm: Option<[f64; 2]>,
        #[serde(default)]
        rotation_deg: Option<f64>,
        #[serde(default)]
        material_colors: Option<domowik_format::appearance::MaterialColors>,
    },
    #[serde(rename_all = "camelCase")]
    ResizeParametricPreview {
        instance_id: Uuid,
        edge: domowik_edit::furniture::ResizeEdge,
        pointer_mm: [f64; 2],
        #[serde(default)]
        snap_mm: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    ResizeParametricCommit {
        instance_id: Uuid,
        edge: domowik_edit::furniture::ResizeEdge,
        pointer_mm: [f64; 2],
        #[serde(default)]
        snap_mm: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    ReplaceSource {
        instance_id: Uuid,
        target_kind: String,
        #[serde(default)]
        digest: Option<String>,
        #[serde(default)]
        file: Option<String>,
        #[serde(default)]
        source_directory: Option<String>,
        #[serde(default)]
        spec: Option<domowik_format::ParametricAsset>,
        #[serde(default)]
        archetype: Option<String>,
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        sizing: Option<String>,
        #[serde(default)]
        rotation_delta_deg: Option<f64>,
        #[serde(default)]
        display_name: Option<String>,
    },
    Attach {
        directory: String,
    },
    #[serde(rename_all = "camelCase")]
    ReplaceDirectory {
        directory: String,
        previous_directory: String,
    },
    #[serde(rename_all = "camelCase")]
    Place {
        file: Option<String>,
        source_directory: Option<String>,
        digest: Option<String>,
        level_id: Uuid,
        #[serde(default)]
        position_mm: [f64; 2],
        dimensions_mm: Option<[f64; 2]>,
        #[serde(default)]
        rotation_deg: Option<f64>,
        #[serde(default)]
        elevation_mm: Option<f64>,
        #[serde(default)]
        attachment: Option<domowik_format::AssetAttachment>,
        #[serde(default)]
        role: Option<domowik_format::AssetRole>,
        /// When set (in mm), snaps a newly placed wall-mounted item onto the
        /// nearest wall face within 500 mm at this elevation above the floor.
        #[serde(default)]
        snap_to_wall_elevation_mm: Option<f64>,
        /// Optional 3D raycast surface placement query resolved using the
        /// model's exact measured dimensions.
        #[serde(default)]
        placement3d: Option<Box<Placement3dQuery>>,
    },
    #[serde(rename_all = "camelCase")]
    SetLayout {
        instance_id: Uuid,
        #[serde(default)]
        attachment: Option<domowik_format::AssetAttachment>,
        #[serde(default)]
        clear_attachment: bool,
        #[serde(default)]
        role: Option<domowik_format::AssetRole>,
        #[serde(default)]
        clear_role: bool,
    },
    #[serde(rename_all = "camelCase")]
    Set {
        instance_id: Uuid,
        position_mm: [f64; 2],
        dimensions_mm: [f64; 2],
        rotation_deg: f64,
        height_mm: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Pose {
        instance_id: Uuid,
        position_mm: [f64; 3],
        rotation_deg: [f64; 3],
        height_mm: Option<f64>,
        #[serde(default)]
        preview: bool,
    },
    #[serde(rename_all = "camelCase")]
    TranslatePreview {
        instance_ids: Vec<Uuid>,
        delta_mm: [f64; 2],
    },
    ClearPosePreview,
    #[serde(rename_all = "camelCase")]
    ClearPlacementPreview {
        #[serde(default)]
        if_seq: Option<u64>,
        #[serde(default)]
        keep_warm: bool,
    },
    #[serde(rename_all = "camelCase")]
    Pick3d {
        level_ids: Vec<Uuid>,
        #[serde(default)]
        ghosted_ids: Vec<Uuid>,
        scene_token: u64,
        pose_version: u64,
        #[serde(default)]
        range_m: Option<[f64; 2]>,
        origin_m: [f64; 3],
        direction: [f64; 3],
    },
    Placement3d(Box<Placement3dQuery>),
    #[serde(rename_all = "camelCase")]
    Bounds3d {
        level_ids: Vec<Uuid>,
        #[serde(default)]
        ghosted_ids: Vec<Uuid>,
        scene_token: u64,
        pose_version: u64,
        entity_ids: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    Frame3d {
        level_ids: Vec<Uuid>,
        #[serde(default)]
        ghosted_ids: Vec<Uuid>,
        scene_token: u64,
        pose_version: u64,
        entity_ids: Vec<String>,
        #[serde(default)]
        aspect: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Delete {
        instance_id: Uuid,
    },
    #[serde(rename_all = "camelCase")]
    Hit {
        level_id: Uuid,
        point_mm: [f64; 2],
        radius_mm: f64,
        #[serde(default)]
        visible_layers: Option<Vec<domowik_format::AssetLayer>>,
    },
    #[serde(rename_all = "camelCase")]
    Copy {
        instance_ids: Vec<Uuid>,
        reference_id: Uuid,
    },
    #[serde(rename_all = "camelCase")]
    Cut {
        instance_ids: Vec<Uuid>,
        reference_id: Uuid,
    },
    #[serde(rename_all = "camelCase")]
    Paste {
        level_id: Uuid,
        position_mm: [f64; 2],
    },
}

fn directories(plan: &Plan) -> Vec<String> {
    plan.file
        .as_ref()
        .and_then(|f| f.manifest.unknown.get(DIRECTORIES))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn dimensions(instance: &AssetInstance) -> [f64; 2] {
    let dims =
        domowik_format::layout::resolve_asset_dimensions(instance, None, [1000.0, 1000.0], None);
    [dims.unscaled_mm[0], dims.unscaled_mm[1]]
}

fn valid_dimensions(d: [f64; 2]) -> bool {
    d.iter()
        .all(|v| v.is_finite() && *v > 0.0 && *v <= MAX_DIMENSION_MM)
}

fn validate(position: [f64; 2], size: [f64; 2], rotation: f64) -> Result<(), String> {
    if !valid_dimensions(size) {
        return Err("Width and depth must be positive and at most 1,000,000 mm".into());
    }
    if !rotation.is_finite()
        || position
            .iter()
            .any(|v| !v.is_finite() || v.abs() > domowik_format::COORD_BOUND_MM)
    {
        return Err("Position or rotation is outside the supported coordinate range".into());
    }
    Ok(())
}

fn resolved_pose_for(
    doc: &Document,
    instance: &AssetInstance,
) -> domowik_format::ResolvedAssetPose {
    let dims = domowik_format::layout::resolve_asset_dimensions(
        instance,
        None,
        [1000.0, 1000.0],
        Some(0.0),
    );
    domowik_format::layout::resolve_asset_pose_with_dims(doc, instance, dims)
}

fn is_floor_surface(instance: &AssetInstance) -> bool {
    instance
        .attachment
        .as_ref()
        .is_some_and(domowik_format::AssetAttachment::is_floor_surface)
        || instance
            .role
            .is_some_and(domowik_format::AssetRole::is_floor_surface)
}

/// Centered, rotated corners in mm using a resolved pose. Stable corner order:
/// local lower left, lower right, upper right, upper left.
fn corners_at(instance: &AssetInstance, pose: domowik_format::ResolvedAssetPose) -> [[f64; 2]; 4] {
    let [w, d] = interaction_dimensions(instance);
    let scale = instance.transform.scale_uniform;
    let (sin, cos) = pose.rotation_deg.rem_euclid(360.0).to_radians().sin_cos();
    [
        [-w / 2.0, -d / 2.0],
        [w / 2.0, -d / 2.0],
        [w / 2.0, d / 2.0],
        [-w / 2.0, d / 2.0],
    ]
    .map(|[x, y]| {
        [
            pose.translation_mm[0] + scale * (cos * x - sin * y),
            pose.translation_mm[1] + scale * (sin * x + cos * y),
        ]
    })
}

fn closest_point_on_round_polygon(
    x: f64,
    y: f64,
    rx: f64,
    ry: f64,
    segs: usize,
) -> (f64, f64, f64) {
    if rx <= 1e-6 || ry <= 1e-6 || segs < 8 {
        return (0.0, 0.0, x.hypot(y));
    }
    let mut verts = Vec::with_capacity(segs);
    for i in 0..segs {
        let a = std::f64::consts::TAU * (i as f64) / (segs as f64);
        verts.push((rx * a.cos(), ry * a.sin()));
    }
    let mut inside = true;
    for i in 0..segs {
        let (ax, ay) = verts[i];
        let (bx, by) = verts[(i + 1) % segs];
        let cross = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
        if cross < 0.0 {
            inside = false;
            break;
        }
    }
    if inside {
        return (x, y, 0.0);
    }
    let mut best = (0.0, 0.0, f64::INFINITY);
    for i in 0..segs {
        let (ax, ay) = verts[i];
        let (bx, by) = verts[(i + 1) % segs];
        let dx = bx - ax;
        let dy = by - ay;
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((x - ax) * dx + (y - ay) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let px = ax + dx * t;
        let py = ay + dy * t;
        let dist = (x - px).hypot(y - py);
        if dist < best.2 {
            best = (px, py, dist);
        }
    }
    best
}

fn interaction_dimensions(instance: &AssetInstance) -> [f64; 2] {
    let dims =
        domowik_format::layout::resolve_asset_dimensions(instance, None, [1000.0, 1000.0], None);
    let [w, d, h] = dims.unscaled_mm;
    let [_, rx, ry] = domowik_scene::asset_pose::extra_pose(instance);
    if rx == 0. && ry == 0. {
        return [w, d];
    }
    let h = if dims.explicit_vertical { h } else { w };
    domowik_scene::asset_pose::projected_dimensions([w, d, h], [rx, ry])
}

fn list(plan: &mut Plan) -> Result<Value, String> {
    let levels: Vec<_> = plan
        .session()
        .document()
        .levels
        .iter()
        .map(|l| l.id)
        .collect();
    let mut placeholders = HashMap::new();
    for level in levels {
        let boxes = plan.placeholders(level)?;
        placeholders.extend(boxes.into_iter().map(|p| (p.instance, p.bounds)));
    }
    let models: Vec<Value> = plan
        .file
        .as_ref()
        .into_iter()
        .flat_map(|f| f.descriptors().iter())
        .filter(|(_, d)| {
            d["purpose"]
                .as_str()
                .is_some_and(domowik_assets::is_furniture_model_purpose)
        })
        .map(|(digest, d)| {
            json!({"digest": digest, "name": d["provenance"]["displayName"],
            "source": d["provenance"]["sourceDescription"]})
        })
        .collect();
    let doc = plan.session().document();
    let mut instances: Vec<Value> = doc.asset_instances.iter().map(|a| plan.display_asset(a)).map(|a| {
        let pose = resolved_pose_for(doc, a);
        let role = a.role.unwrap_or(domowik_format::AssetRole::Furniture);
        let mut pose3d = domowik_scene::asset_pose::extra_pose(a);
        pose3d[0] = pose.elevation_mm;
        let source_kind = match &a.source {
            domowik_format::AssetSource::Parametric { .. } => "parametric",
            domowik_format::AssetSource::Model { .. } => "model",
            domowik_format::AssetSource::Placeholder => "placeholder",
        };
        let render_key = domowik_scene::asset_base_mesh_key(a)
            .unwrap_or_else(|| domowik_format::PLACEHOLDER_ASSET_DIGEST.to_owned());
        let height_mm = if let Some(spec) = a.parametric() {
            Some(spec.dimensions_mm()[2])
        } else {
            a.unknown
                .get("editorHeightMm")
                .and_then(Value::as_f64)
                .filter(|h| h.is_finite() && *h > 0. && *h <= MAX_DIMENSION_MM)
        };
        json!({
        "id": a.id, "levelId": a.level_id,
        "digest": a.legacy_wire_digest(),
        "sourceKind": source_kind,
        "renderKey": render_key,
        "parametric": a.parametric(),
        "parametricSummary": a.parametric().map(|s| s.resolved_summary()),
        "planSymbol": a.parametric().map(domowik_models::parametric::plan_symbol),
        "name": a.display_name.as_deref().unwrap_or("Model"),
        "positionMm": pose.translation_mm, "rotationDeg": pose.rotation_deg,
        "pose3d": pose3d,
        "attachment": a.attachment,
        "role": a.role,
        "layer": role.layer(),
        "isFloorSurface": is_floor_surface(a),
        "materialColors": domowik_format::appearance::material_colors(a).unwrap_or_default(),
        "interactionDimensionsMm": interaction_dimensions(a),
        "scaleUniform": a.transform.scale_uniform, "dimensionsMm": dimensions(a), "cornersMm":
            placeholders.get(&a.id).map(|b| [[b.min_x,b.min_y],[b.max_x,b.min_y],[b.max_x,b.max_y],[b.min_x,b.max_y]]).unwrap_or_else(|| corners_at(a, pose)).into_iter().filter(|p| p.iter().all(|v| v.is_finite() && v.abs() <= DERIVED_COORD_BOUND_MM)).collect::<Vec<_>>(),
        "heightMm": height_mm
    })
    }).collect();
    instances.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    Ok(
        json!({"directories": directories(plan), "models": models, "instances": instances,
        "clipboardCount": plan.asset_clipboard.as_ref().map_or(0, |c| c.instances.len())}),
    )
}

/// The descriptor media type for a model file, from its extension.
fn model_media_type(path: &Path) -> Result<&'static str, String> {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "glb" => Ok("model/gltf-binary"),
        "obj" => Ok("model/obj"),
        "zip" => Ok("application/zip"),
        "usdz" => Ok("model/vnd.usdz+zip"),
        "usd" | "usda" | "usdc" => Ok("model/vnd.pixar.usd"),
        _ => Err("Supported model files: GLB, OBJ, ZIP and USD (.usd, .usda, .usdc, .usdz)".into()),
    }
}

/// The §7.4 furniture-model descriptor for `bytes`, keyed by their digest.
///
/// Uses the unified [`domowik_assets::AssetDescriptor::for_model_import`]
/// contract (content-sniffed media type first, matching CLI/MCP) and extracts
/// validated embedded glTF licence/provenance metadata when present.
fn model_descriptor(
    bytes: &[u8],
    file_name: Option<&str>,
    fallback_media: &str,
    name: &str,
    source: &str,
) -> (String, Value) {
    let digest = domowik_container::digest_of(bytes);
    let glb_asset = if bytes.starts_with(b"glTF") {
        domowik_models::inspect_glb(bytes).ok()
    } else {
        None
    };
    let build = |asset: Option<&serde_json::Value>| {
        domowik_assets::AssetDescriptor::for_model_import(
            digest.clone(),
            bytes,
            file_name,
            Some(name.to_owned()),
            Some(source.to_owned()),
            None,
            asset,
        )
        .unwrap_or_else(|| domowik_assets::AssetDescriptor {
            digest: digest.clone(),
            byte_length: bytes.len() as u64,
            media_type: fallback_media.to_owned(),
            purpose: domowik_assets::FURNITURE_MODEL_PURPOSE.to_owned(),
            encoding: "identity".to_owned(),
            requirement: domowik_assets::Requirement::Optional,
            provenance: domowik_assets::Provenance {
                display_name: Some(name.to_owned()),
                source_description: Some(source.to_owned()),
                author: None,
                acquired_at: None,
            },
            license: None,
            placeholder_dimensions: None,
            hints: Vec::new(),
            unknown: Default::default(),
        })
    };
    let mut descriptor = build(glb_asset.as_ref());
    if !descriptor.validate().is_empty() && glb_asset.is_some() {
        // Optional embedded GLB attribution exceeded §9.3 L19 descriptor caps;
        // drop unvalidatable extracted attribution rather than writing a faulty descriptor.
        descriptor = build(None);
    }
    let value = serde_json::to_value(&descriptor).expect("model descriptor serializes");
    (digest, value)
}

/// Embeds an uploaded model in the plan's library without placing it.
///
/// For hosts that receive a file's bytes rather than a path (the browser
/// editor, issue 0088). `file_name` may be a bare filename or a relative/
/// absolute source path; paths are retained in `provenance.sourceDescription`.
/// Applies the same media-type rule, L5 size bound and descriptor as a
/// directory placement. Re-importing identical bytes keeps the first
/// descriptor. Returns `{digest, name}`.
pub(crate) fn import_model(
    plan: &mut Plan,
    file_name: &str,
    bytes: &[u8],
) -> Result<Value, String> {
    plan.session_mut().map_err(|e| e.to_string())?;
    let path = Path::new(file_name);
    let media = model_media_type(path)?;
    if bytes.is_empty() || bytes.len() as u64 > domowik_container::Limits::MAX_ENTRY_BYTES {
        return Err("Model is empty or exceeds the per-blob byte limit".into());
    }
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Model")
        .to_owned();
    let source = if file_name.contains('/') || file_name.contains('\\') {
        file_name.to_owned()
    } else {
        format!("uploaded file {file_name}")
    };
    if name.len() > MAX_PROVENANCE_TEXT_BYTES {
        return Err("Model name exceeds the asset descriptor byte limit".into());
    }
    if source.len() > MAX_PROVENANCE_TEXT_BYTES {
        return Err("Import path exceeds the asset descriptor byte limit".into());
    }
    let (digest, descriptor) = model_descriptor(bytes, Some(file_name), media, &name, &source);
    let f = plan.ensure_file();
    let mut changed = false;
    let had_bytes = f.assets.contains_key(&digest);
    if !had_bytes {
        f.assets.insert(digest.clone(), bytes.to_vec());
        changed = true;
    }
    if !f.descriptors().contains_key(&digest) {
        f.insert_descriptor(&digest, descriptor)
            .expect("digest was computed from content");
        changed = true;
    }
    if changed {
        plan.metadata_dirty = true;
        plan.metadata_changes += 1;
        // The document revision does not move, yet the new bytes can resolve
        // an instance that was degraded for want of them: every cache keyed
        // on resolution must see a new key, and the editor reloads on it.
        if !had_bytes {
            plan.asset_revision += 1;
        }
    }
    let name = plan
        .file
        .as_ref()
        .and_then(|f| f.descriptors().get(&digest))
        .and_then(|d| d["provenance"]["displayName"].as_str().map(str::to_owned))
        .unwrap_or(name);
    Ok(json!({"digest": digest, "name": name}))
}

fn read_model(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err("Model is not a regular file or exceeds the per-blob byte limit".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err("Model is empty or exceeds the per-blob byte limit".into());
    }
    Ok(bytes)
}

fn update_directory(
    plan: &mut Plan,
    directory: &str,
    previous: Option<&str>,
) -> Result<(), String> {
    plan.session_mut().map_err(|e| e.to_string())?;
    let path = std::fs::canonicalize(directory).map_err(|e| e.to_string())?;
    if !path.is_dir() {
        return Err("Choose a directory containing models".into());
    }
    let path = path
        .to_str()
        .ok_or("Directory path is not UTF-8")?
        .to_owned();
    let mut dirs = directories(plan);
    let original = dirs.clone();
    if let Some(previous) = previous {
        let index = dirs
            .iter()
            .position(|d| d == previous)
            .ok_or("Directory is no longer attached to this plan")?;
        if previous == path {
            return Ok(());
        }
        if dirs.contains(&path) {
            dirs.remove(index);
        } else {
            dirs[index] = path;
        }
    } else if !dirs.contains(&path) {
        if dirs.len() >= 64 {
            return Err("At most 64 asset directories may be attached".into());
        }
        dirs.push(path);
    }
    if dirs != original {
        plan.ensure_file()
            .manifest
            .unknown
            .insert(DIRECTORIES.into(), json!(dirs));
        plan.metadata_dirty = true;
        plan.metadata_changes += 1;
    }
    Ok(())
}

fn run(plan: &mut Plan, request: Request) -> Result<Value, String> {
    match request {
        Request::ClearPosePreview => {
            plan.set_pose_preview(None);
        }
        Request::ClearPlacementPreview { if_seq, keep_warm } => {
            let changed = match if_seq {
                Some(seq) if plan.placement_ghost_seq != seq => false,
                _ => {
                    let cleared = plan.placement_ghost.take();
                    if keep_warm {
                        plan.retained_preview_mesh = cleared
                            .as_ref()
                            .and_then(PlacementGhost::mesh_key)
                            .map(|key| (plan.content_revision(), key));
                    } else {
                        plan.retained_preview_mesh = None;
                    }
                    cleared.is_some()
                }
            };
            return Ok(json!({"changed": changed}));
        }
        Request::Pick3d {
            level_ids,
            ghosted_ids,
            scene_token,
            pose_version,
            range_m,
            origin_m,
            direction,
        } => {
            let Some(cache) =
                current_view_scene(plan, &level_ids, &ghosted_ids, scene_token, pose_version)
            else {
                return Ok(json!({"stale": true}));
            };
            return Ok(pick_3d(
                plan,
                cache,
                &ghosted_ids,
                range_m.unwrap_or([0., f64::INFINITY]),
                origin_m,
                direction,
            ));
        }
        Request::Placement3d(mut query) => {
            let valid_parametric_spec = match &query.parametric_spec {
                Some(spec) => {
                    spec.validate()?;
                    Some(spec.clone())
                }
                None => None,
            };
            if let Some(ref spec) = valid_parametric_spec {
                apply_parametric_placement_defaults(&mut query, spec);
            }
            let explicit_dims = valid_parametric_spec
                .as_ref()
                .map(domowik_format::ParametricAsset::dimensions_mm);
            let resolved = {
                let Some(cache) = current_view_scene(
                    plan,
                    &query.level_ids,
                    &query.ghosted_ids,
                    query.scene_token,
                    query.pose_version,
                ) else {
                    return Ok(json!({"stale": true}));
                };
                resolve_placement_3d(plan, cache, &query, explicit_dims)
            };
            let (ghost_changed, ghost_seq) = if query.preview {
                let next_ghost = match &resolved {
                    Ok(res) => res.preview_footprint_mm.map(|dims| PlacementGhost {
                        revision: plan.content_revision(),
                        digest: query.digest.clone(),
                        parametric_spec: valid_parametric_spec.clone(),
                        level_id: res.level_id,
                        position_mm: res.position_mm,
                        elevation_mm: res.elevation_mm,
                        rotation_deg: res.rotation_deg,
                        dimensions_mm: dims,
                    }),
                    Err(_) => None,
                };
                let changed = plan.placement_ghost != next_ghost;
                let seq = if next_ghost.is_some() {
                    plan.placement_ghost_seq = plan.placement_ghost_seq.wrapping_add(1);
                    Some(plan.placement_ghost_seq)
                } else {
                    None
                };
                plan.retained_preview_mesh = None;
                plan.placement_ghost = next_ghost;
                (Some(changed), seq)
            } else {
                (None, None)
            };
            return Ok(match resolved {
                Ok(res) => {
                    let mut out = json!({"target": placement_3d_json(&res)});
                    if let Some(changed) = ghost_changed {
                        out["ghostChanged"] = json!(changed);
                    }
                    if let Some(seq) = ghost_seq {
                        out["ghostSeq"] = json!(seq);
                    }
                    out
                }
                Err(reason) => {
                    let mut out = json!({"target": null, "reason": reason});
                    if let Some(changed) = ghost_changed {
                        out["ghostChanged"] = json!(changed);
                    }
                    out
                }
            });
        }
        Request::Bounds3d {
            level_ids,
            ghosted_ids,
            scene_token,
            pose_version,
            entity_ids,
        } => {
            let Some(cache) =
                current_view_scene(plan, &level_ids, &ghosted_ids, scene_token, pose_version)
            else {
                return Ok(json!({"stale": true}));
            };
            let wanted = entity_set(&entity_ids);
            let presented = presented_nodes(plan, cache);
            let nodes = presented.iter().filter(|n| {
                domowik_scene::pick::node_entity(&n.id).is_some_and(|(kind, id)| {
                    kind != domowik_scene::pick::EntityKind::Structure && wanted.contains(&id)
                })
            });
            let bounds =
                domowik_scene::pick::world_bounds(nodes, |key| scene_bounds(plan, cache, key));
            return Ok(
                json!({"bounds": bounds.map(|(low, high)| json!({"lowM": low, "highM": high}))}),
            );
        }
        Request::Frame3d {
            level_ids,
            ghosted_ids,
            scene_token,
            pose_version,
            entity_ids,
            aspect,
        } => {
            let Some(cache) =
                current_view_scene(plan, &level_ids, &ghosted_ids, scene_token, pose_version)
            else {
                return Ok(json!({"stale": true}));
            };
            let doc = plan.session().document();
            let wanted = entity_set(&entity_ids);
            let ghosted_levels: HashSet<Uuid> = ghosted_ids.iter().copied().collect();
            let mut hidden: HashSet<Uuid> = ghosted_levels.clone();
            let ghost_walls: HashSet<Uuid> = doc
                .walls
                .iter()
                .filter(|w| ghosted_levels.contains(&w.level_id))
                .map(|w| w.id)
                .collect();
            hidden.extend(&ghost_walls);
            hidden.extend(
                doc.openings
                    .iter()
                    .filter(|o| ghost_walls.contains(&o.host_wall_id))
                    .map(|o| o.id),
            );
            hidden.extend(
                doc.asset_instances
                    .iter()
                    .filter(|a| ghosted_levels.contains(&a.level_id))
                    .map(|a| a.id),
            );
            hidden.extend(
                doc.construction_bodies
                    .iter()
                    .filter(|b| ghosted_levels.contains(&b.level_id))
                    .map(|b| b.id),
            );

            let mut hints = domowik_scene::pick::FrameHints {
                aspect: aspect.unwrap_or(1.0),
                ..Default::default()
            };

            if wanted.len() == 1 {
                let single_id = *wanted.iter().next().unwrap();
                let preview_asset = plan.pose_previews().and_then(|p| p.get(&single_id));
                if let Some(asset) = preview_asset.or_else(|| doc.asset_instance(single_id)) {
                    let ratio = domowik_scene::asset_base_mesh_key(asset)
                        .and_then(|k| plan.scene_models.get(&k))
                        .map(|m| {
                            if m.height_ratio > 0.0 {
                                m.height_ratio
                            } else {
                                0.001
                            }
                        })
                        .unwrap_or(1.0);
                    let level_elev = doc
                        .level(asset.level_id)
                        .map(|l| l.elevation_mm)
                        .unwrap_or(0.0);
                    let placement = domowik_scene::asset_pose::placement_in_doc(
                        doc,
                        asset,
                        cache.origin,
                        level_elev,
                        ratio,
                    );
                    let front =
                        domowik_scene::asset_pose::rotate([0.0, 0.0, -1.0], placement.angles_deg);
                    hints.preferred_front_xz = Some([front[0], front[2]]);

                    // Resolve host room interior centroid so camera prefers standing inside the room.
                    let plan_pt = domowik_format::Point::new(
                        cache.origin[0] + placement.position_m[0] * 1000.0,
                        cache.origin[1] - placement.position_m[2] * 1000.0,
                    );
                    let level_rooms = domowik_geometry::rooms::project_level(doc, asset.level_id);
                    if let Some(face) = level_rooms.faces.iter().find(|poly| {
                        domowik_geometry::arrangement::classify_point(plan_pt, &poly.outer)
                            == domowik_geometry::arrangement::Containment::Inside
                            && poly.holes.iter().all(|h| {
                                domowik_geometry::arrangement::classify_point(plan_pt, h)
                                    == domowik_geometry::arrangement::Containment::Outside
                            })
                    }) {
                        if let Some(anchor) = domowik_geometry::rooms::interior_point(face) {
                            hints.room_centroid_xz = Some([
                                (anchor.x - cache.origin[0]) / 1000.0,
                                -(anchor.y - cache.origin[1]) / 1000.0,
                            ]);
                        }
                    }
                } else if let Some(rec) = doc.room_record(single_id) {
                    // Only resolve room records whose level is included in the presented 3D scene.
                    if level_ids.contains(&rec.level_id) {
                        if let Some(level) = doc.level(rec.level_id) {
                            let level_rooms =
                                domowik_geometry::rooms::project_level(doc, rec.level_id);
                            if let Some((_, poly)) =
                                level_rooms.faces.iter().enumerate().find(|(idx, _)| {
                                    level_rooms.effective_record(*idx) == Some(rec.id)
                                })
                            {
                                let mut min_x = f64::INFINITY;
                                let mut max_x = f64::NEG_INFINITY;
                                let mut min_y = f64::INFINITY;
                                let mut max_y = f64::NEG_INFINITY;
                                for p in &poly.outer {
                                    min_x = min_x.min(p.x);
                                    max_x = max_x.max(p.x);
                                    min_y = min_y.min(p.y);
                                    max_y = max_y.max(p.y);
                                }
                                if min_x.is_finite() {
                                    let lo_m = [
                                        (min_x - cache.origin[0]) / 1000.0,
                                        level.elevation_mm / 1000.0,
                                        -(max_y - cache.origin[1]) / 1000.0,
                                    ];
                                    let hi_m = [
                                        (max_x - cache.origin[0]) / 1000.0,
                                        (level.elevation_mm + level.default_wall_height_mm)
                                            / 1000.0,
                                        -(min_y - cache.origin[1]) / 1000.0,
                                    ];
                                    hints.target_bounds = Some((lo_m, hi_m));

                                    // Sample visibility probes strictly inside `poly.outer` and
                                    // outside every `poly.holes` ring so concave/courtyard rooms
                                    // never probe exterior voids or solid islands.
                                    let is_strictly_inside = |pt: domowik_format::Point| -> bool {
                                        domowik_geometry::arrangement::classify_point(
                                            pt,
                                            &poly.outer,
                                        ) == domowik_geometry::arrangement::Containment::Inside
                                            && poly.holes.iter().all(|h| {
                                                domowik_geometry::arrangement::classify_point(pt, h)
                                                    == domowik_geometry::arrangement::Containment::Outside
                                            })
                                    };
                                    let probe_y_m = (level.elevation_mm
                                        + level.default_wall_height_mm * 0.35)
                                        / 1000.0;
                                    let mut accepted_plan: Vec<domowik_format::Point> =
                                        Vec::with_capacity(5);
                                    let mut try_push = |pt: domowik_format::Point| {
                                        if accepted_plan.len() >= 5 || !is_strictly_inside(pt) {
                                            return;
                                        }
                                        if accepted_plan.iter().all(|prev| {
                                            (prev.x - pt.x).hypot(prev.y - pt.y) >= 350.0
                                        }) {
                                            accepted_plan.push(pt);
                                        }
                                    };
                                    if let Some(anchor) =
                                        domowik_geometry::rooms::interior_point(poly)
                                    {
                                        try_push(anchor);
                                        for v in &poly.outer {
                                            try_push(domowik_format::Point::new(
                                                anchor.x + (v.x - anchor.x) * 0.5,
                                                anchor.y + (v.y - anchor.y) * 0.5,
                                            ));
                                        }
                                        for v in &poly.outer {
                                            try_push(domowik_format::Point::new(
                                                anchor.x + (v.x - anchor.x) * 0.25,
                                                anchor.y + (v.y - anchor.y) * 0.25,
                                            ));
                                        }
                                    }
                                    hints.target_probes = accepted_plan
                                        .into_iter()
                                        .map(|pt| {
                                            [
                                                (pt.x - cache.origin[0]) / 1000.0,
                                                probe_y_m,
                                                -(pt.y - cache.origin[1]) / 1000.0,
                                            ]
                                        })
                                        .collect();
                                }
                            }
                        }
                    }
                }
            }

            let presented = presented_nodes(plan, cache);
            let framed = domowik_scene::pick::frame_entity(
                &presented,
                &wanted,
                hints,
                |key| scene_mesh(plan, cache, key),
                |node| {
                    domowik_scene::pick::node_entity(&node.id)
                        .is_some_and(|(_, id)| hidden.contains(&id))
                        || domowik_scene::pick::target_entity_id(&node.id)
                            .is_some_and(|id| hidden.contains(&id))
                },
            );
            return Ok(json!({
                "frame": framed.map(|f| json!({
                    "targetM": f.target_m,
                    "extentM": f.extent_m,
                    "yawRad": f.yaw_rad,
                    "pitchRad": f.pitch_rad,
                    "distanceM": f.distance_m,
                    "occluded": f.occluded,
                    "visibleProbes": f.visible_probes,
                    "totalProbes": f.total_probes,
                }))
            }));
        }
        Request::TranslatePreview {
            instance_ids,
            delta_mm,
        } => {
            if delta_mm.iter().any(|v| !v.is_finite()) {
                return Err("Preview offset must be finite".into());
            }
            let degraded: std::collections::HashSet<Uuid> = plan
                .resolutions()
                .iter()
                .filter(|r| r.state.is_degraded())
                .map(|r| r.instance_id)
                .collect();
            let doc = plan.session().document();
            let mut previews = HashMap::with_capacity(instance_ids.len());
            for id in instance_ids {
                // Degraded models keep their committed pose until release.
                if degraded.contains(&id) {
                    continue;
                }
                let mut asset = doc
                    .asset_instance(id)
                    .ok_or("Unknown asset instance")?
                    .clone();
                let [x, y] = asset.transform.translation_mm;
                let moved = [x + delta_mm[0], y + delta_mm[1]];
                if moved
                    .iter()
                    .any(|v| v.abs() > domowik_format::COORD_BOUND_MM)
                {
                    return Err("Preview moves a model out of bounds".into());
                }
                asset.transform.translation_mm = moved;
                previews.insert(id, asset);
            }
            plan.set_pose_preview(Some((document_revision(plan.session()), previews)));
            return Ok(json!({}));
        }
        Request::Pose {
            instance_id,
            position_mm,
            rotation_deg,
            height_mm,
            preview,
        } => {
            if height_mm.is_some_and(|h| !h.is_finite() || h <= 0. || h > MAX_DIMENSION_MM) {
                return Err("Height must be positive and at most 1,000,000 mm".into());
            }
            if position_mm
                .iter()
                .any(|v| !v.is_finite() || v.abs() > domowik_format::COORD_BOUND_MM)
                || rotation_deg.iter().any(|v| !v.is_finite())
            {
                return Err("Pose requires bounded finite coordinates and finite angles".into());
            }
            if plan
                .resolutions()
                .iter()
                .any(|r| r.instance_id == instance_id && r.state.is_degraded())
            {
                return Err("Cannot position a degraded model".into());
            }
            let mut asset = plan
                .session()
                .document()
                .asset_instance(instance_id)
                .ok_or("Unknown asset instance")?
                .clone();
            asset.transform.translation_mm = [position_mm[0], position_mm[1]];
            asset.transform.rotation_deg = rotation_deg[2];
            if let Some(height) = height_mm {
                if !asset.is_parametric() {
                    asset.unknown.insert("editorHeightMm".into(), json!(height));
                }
            }
            for (key, value) in [
                "editorElevationMm",
                "editorRotationXDeg",
                "editorRotationYDeg",
            ]
            .into_iter()
            .zip([position_mm[2], rotation_deg[0], rotation_deg[1]])
            {
                asset.unknown.insert(key.into(), json!(value));
            }
            if preview {
                let revision = document_revision(plan.session());
                plan.set_pose_preview(Some((revision, HashMap::from([(instance_id, asset)]))));
            } else {
                let mut fields = serde_json::Map::from_iter([
                    ("transform".into(), json!(asset.transform)),
                    ("editorElevationMm".into(), json!(position_mm[2])),
                    ("editorRotationXDeg".into(), json!(rotation_deg[0])),
                    ("editorRotationYDeg".into(), json!(rotation_deg[1])),
                ]);
                if let Some(height) = height_mm {
                    if !asset.is_parametric() {
                        fields.insert("editorHeightMm".into(), json!(height));
                    }
                }
                plan.session_mut()
                    .map_err(|e| e.to_string())?
                    .commit(vec![Operation::set_fields(instance_id, fields)])
                    .map_err(|e| e.to_string())?;
                plan.set_pose_preview(None);
            }
        }
        Request::List => return list(plan),
        Request::ParametricCatalog => {
            return Ok(json!({
                "archetypes": domowik_format::parametric_archetypes(),
            }));
        }
        Request::Preview { .. }
        | Request::Size { .. }
        | Request::Thumbnail { .. }
        | Request::Materials { .. } => {
            return Err("Model decoding must run outside the plan lock".into())
        }
        Request::Scene { .. } | Request::Mesh { .. } => {
            return Err("Scene decoding must run outside the plan lock".into())
        }
        Request::Hit {
            level_id,
            point_mm: [x, y],
            radius_mm,
            visible_layers,
        } => {
            if !x.is_finite()
                || !y.is_finite()
                || !radius_mm.is_finite()
                || !(0.0..=MAX_HIT_RADIUS_MM).contains(&radius_mm)
            {
                return Err("Invalid footprint hit query".into());
            }
            ensure_footprint_index(plan, level_id);
            let index = plan.asset_hits.as_ref().expect("just ensured");
            let mut hits: Vec<_> = index.spatial.near(domowik_format::Point::new(x, y), radius_mm).into_iter().filter_map(|i| {
                let (a, pose) = &index.instances[i];
                let role = a.role.unwrap_or(domowik_format::AssetRole::Furniture);
                if let Some(ref layers) = visible_layers {
                    if !layers.contains(&role.layer()) {
                        return None;
                    }
                }
                let symbolic = matches!(
                    role,
                    domowik_format::AssetRole::Switch
                        | domowik_format::AssetRole::Receptacle
                        | domowik_format::AssetRole::LampCeiling
                        | domowik_format::AssetRole::LampWall
                        | domowik_format::AssetRole::Thermostat
                );
                let dx = x - pose.translation_mm[0];
                let dy = y - pose.translation_mm[1];
                if symbolic {
                    let dist = dx.hypot(dy);
                    return (dist <= radius_mm).then(|| (
                        false,
                        a.id,
                        json!({"class":"asset-footprint", "entityId": a.id,
                            "closestMm": [pose.translation_mm[0], pose.translation_mm[1]]}),
                    ));
                }
                let [w, d] = interaction_dimensions(a);
                let scale = a.transform.scale_uniform;
                let (sin, cos) = pose.rotation_deg.rem_euclid(360.0).to_radians().sin_cos();
                let local_x = cos * dx + sin * dy;
                let local_y = -sin * dx + cos * dy;
                let (cx, cy, distance) = if let Some(spec) = a.parametric() {
                    let boxes = spec.footprint_boxes_local_mm();
                    if boxes.len() > 1 {
                        let mut best = (0.0, 0.0, f64::INFINITY);
                        for b in boxes {
                            let bcx = b.center_mm[0] * scale;
                            let bcy = b.center_mm[1] * scale;
                            let hw = b.width_mm * scale * 0.5;
                            let hd = b.depth_mm * scale * 0.5;
                            let px = local_x.clamp(bcx - hw, bcx + hw);
                            let py = local_y.clamp(bcy - hd, bcy + hd);
                            let dist = (local_x - px).hypot(local_y - py);
                            if dist < best.2 {
                                best = (px, py, dist);
                            }
                        }
                        best
                    } else if spec.is_round_horizontal() {
                        closest_point_on_round_polygon(
                            local_x,
                            local_y,
                            w * scale * 0.5,
                            d * scale * 0.5,
                            spec.round_footprint_segments(),
                        )
                    } else {
                        let px = local_x.clamp(-w * scale / 2.0, w * scale / 2.0);
                        let py = local_y.clamp(-d * scale / 2.0, d * scale / 2.0);
                        (px, py, (local_x - px).hypot(local_y - py))
                    }
                } else {
                    let px = local_x.clamp(-w * scale / 2.0, w * scale / 2.0);
                    let py = local_y.clamp(-d * scale / 2.0, d * scale / 2.0);
                    (px, py, (local_x - px).hypot(local_y - py))
                };
                (distance <= radius_mm).then(|| (
                    is_floor_surface(a),
                    a.id,
                    json!({"class":"asset-footprint", "entityId": a.id,
                        "closestMm": [pose.translation_mm[0] + cos * cx - sin * cy, pose.translation_mm[1] + sin * cx + cos * cy]}),
                ))
            }).collect();
            // Standing furniture & wall/ceiling fixtures rank ahead of rugs/floor surfaces.
            hits.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.to_string().cmp(&b.1.to_string()))
            });
            let hits: Vec<Value> = hits.into_iter().map(|(_, _, v)| v).collect();
            return Ok(json!(hits));
        }
        Request::Attach { directory } => {
            update_directory(plan, &directory, None)?;
        }
        Request::ReplaceDirectory {
            directory,
            previous_directory,
        } => {
            update_directory(plan, &directory, Some(&previous_directory))?;
        }
        Request::Place {
            file,
            source_directory,
            digest,
            level_id,
            position_mm,
            dimensions_mm,
            rotation_deg,
            elevation_mm,
            attachment,
            role,
            snap_to_wall_elevation_mm,
            placement3d,
        } => {
            if let Some(size) = dimensions_mm {
                validate(position_mm, size, rotation_deg.unwrap_or(0.0))?;
            }
            if let Some(elev) = elevation_mm {
                if !elev.is_finite() || elev.abs() > domowik_format::COORD_BOUND_MM {
                    return Err("Elevation is outside the supported coordinate range".into());
                }
            }
            plan.session_mut().map_err(|e| e.to_string())?;
            if plan.session().document().level(level_id).is_none() {
                return Err("Unknown level".into());
            }
            let source = source_directory
                .map(|p| {
                    let root = std::fs::canonicalize(p).map_err(|e| e.to_string())?;
                    if !root.is_dir() {
                        return Err("Source library is not a directory".to_owned());
                    }
                    root.to_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "Source library path is not UTF-8".to_owned())
                })
                .transpose()?;
            if source
                .as_ref()
                .is_some_and(|p| !directories(plan).contains(p))
                && directories(plan).len() >= 64
            {
                return Err("Plan already has 64 asset directory locations".into());
            }
            let (digest, bytes, descriptor, name) = match (file, digest) {
                (Some(file), None) => {
                    let path = std::fs::canonicalize(&file).map_err(|e| e.to_string())?;
                    if !source
                        .as_ref()
                        .is_some_and(|root| path.starts_with(Path::new(root)))
                        && !directories(plan)
                            .iter()
                            .any(|d| path.starts_with(Path::new(d)))
                    {
                        return Err("Model must belong to an attached directory".into());
                    }
                    let media = model_media_type(&path)?;
                    let bytes = read_model(&path, domowik_container::Limits::MAX_ENTRY_BYTES)?;
                    let name = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Model")
                        .to_owned();
                    let (digest, descriptor) = model_descriptor(
                        &bytes,
                        path.file_name().and_then(|s| s.to_str()),
                        media,
                        &name,
                        &path.to_string_lossy(),
                    );
                    (digest, Some(bytes), Some(descriptor), name)
                }
                (None, Some(digest)) => {
                    let f = plan.file.as_ref().ok_or("No embedded model library")?;
                    if !f.assets.contains_key(&digest) {
                        return Err("Model bytes are unavailable; reattach its directory".into());
                    }
                    let d = f
                        .descriptors()
                        .get(&digest)
                        .ok_or("Missing model descriptor")?;
                    if !d["purpose"]
                        .as_str()
                        .is_some_and(domowik_assets::is_furniture_model_purpose)
                    {
                        return Err("Asset is not a furniture model".into());
                    }
                    let name = d["provenance"]["displayName"]
                        .as_str()
                        .unwrap_or("Model")
                        .to_owned();
                    (digest, None, None, name)
                }
                _ => return Err("Choose exactly one file or embedded model".into()),
            };
            let content = bytes
                .as_deref()
                .or_else(|| {
                    plan.file
                        .as_ref()
                        .and_then(|f| f.assets.get(&digest))
                        .map(Vec::as_slice)
                })
                .ok_or("Model bytes are unavailable")?;
            let (size, sizing_source, diagnostic) = match domowik_models::dimensions(content) {
                Ok(measured) => (
                    measured.dimensions_mm,
                    if measured.physical_units {
                        "physical"
                    } else {
                        "proportions"
                    },
                    None,
                ),
                Err(error) => ([1000.; 3], "fallback", Some(error)),
            };
            let footprint = dimensions_mm.unwrap_or([size[0], size[1]]);
            let height = if dimensions_mm.is_some() {
                // Legacy bridge callers may supply a footprint. Keep a uniform
                // vertical scale relative to its width, while new GUI placement
                // always uses the measured full size.
                size[2] * footprint[0] / size[0]
            } else {
                size[2]
            };
            if !height.is_finite() || height <= 0. || height > MAX_DIMENSION_MM {
                return Err("Model height exceeds the supported dimension range".into());
            }
            let (
                final_level_id,
                final_position_mm,
                final_rotation_deg,
                final_elevation_mm,
                resolved_attachment,
                placed_surface,
            ) = if let Some(ref query) = placement3d {
                let cache = current_view_scene(
                    plan,
                    &query.level_ids,
                    &query.ghosted_ids,
                    query.scene_token,
                    query.pose_version,
                )
                .ok_or_else(|| "3D scene updated; click again to place".to_owned())?;
                let resolved = resolve_placement_3d(
                    plan,
                    cache,
                    query,
                    Some([footprint[0], footprint[1], height]),
                )?;
                let elev = match resolved.attachment {
                    Some(
                        domowik_format::AssetAttachment::Wall { .. }
                        | domowik_format::AssetAttachment::Ceiling { .. }
                        | domowik_format::AssetAttachment::FloorSurface { .. },
                    ) => None,
                    _ if resolved.elevation_mm != 0.0 => Some(resolved.elevation_mm),
                    _ => None,
                };
                (
                    resolved.level_id,
                    resolved.position_mm,
                    resolved.rotation_deg,
                    elev,
                    resolved.attachment,
                    Some(resolved.surface),
                )
            } else {
                let resolved_att = if let Some(att) = attachment {
                    Some(att)
                } else if let Some(elev) = snap_to_wall_elevation_mm {
                    Some(
                        domowik_edit::layout::snap_point_to_wall_attachment(
                            plan.session().document(),
                            level_id,
                            domowik_format::Point::from(position_mm),
                            500.0,
                            elev,
                            0.0,
                        )
                        .ok_or_else(|| {
                            "Place wall-mounted items within 500 mm of a wall face".to_owned()
                        })?,
                    )
                } else {
                    None
                };
                (
                    level_id,
                    position_mm,
                    rotation_deg.unwrap_or(0.0).rem_euclid(360.0),
                    elevation_mm.filter(|v| *v != 0.0),
                    resolved_att,
                    None,
                )
            };
            validate(final_position_mm, footprint, final_rotation_deg)?;
            let id = Uuid::now_v7();
            let mut unknown = serde_json::Map::from_iter([
                (FOOTPRINT.into(), json!(footprint)),
                ("editorHeightMm".into(), json!(height)),
            ]);
            if let Some(elev) = final_elevation_mm {
                unknown.insert("editorElevationMm".into(), json!(elev));
            }
            let mut instance = AssetInstance {
                id,
                level_id: final_level_id,
                source: domowik_format::AssetSource::from_legacy_digest(digest.clone()),
                transform: InstanceTransform {
                    translation_mm: final_position_mm,
                    rotation_deg: final_rotation_deg,
                    ..Default::default()
                },
                display_name: Some(name),
                attachment: resolved_attachment,
                role,
                unknown,
            };
            if matches!(
                instance.attachment,
                Some(domowik_format::AssetAttachment::Wall { .. })
            ) {
                let pose = domowik_format::layout::resolve_asset_pose(
                    plan.session().document(),
                    &instance,
                    footprint[1],
                    height,
                );
                instance.transform.translation_mm = pose.translation_mm;
                instance.transform.rotation_deg = pose.rotation_deg;
            }
            // Commit first: failure leaves package metadata and content untouched.
            plan.placement_ghost = None;
            plan.retained_preview_mesh = None;
            plan.session_mut()
                .map_err(|e| e.to_string())?
                .commit(vec![Operation::create(Entity::AssetInstance(instance))])
                .map_err(|e| e.to_string())?;
            let f = plan.ensure_file();
            if let Some(source) = source {
                let mut dirs = f
                    .manifest
                    .unknown
                    .get(DIRECTORIES)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if !dirs.contains(&json!(source)) {
                    dirs.push(json!(source));
                    f.manifest.unknown.insert(DIRECTORIES.into(), json!(dirs));
                }
            }
            if let Some(bytes) = bytes {
                f.assets.entry(digest.clone()).or_insert(bytes);
            }
            if let Some(descriptor) = descriptor {
                if !f.descriptors().contains_key(&digest) {
                    f.insert_descriptor(&digest, descriptor)
                        .expect("digest was computed from content");
                }
            }
            return Ok(json!({
                "instanceId": id,
                "levelId": final_level_id,
                "surface": placed_surface,
                "sizingSource": sizing_source,
                "sizingDiagnostic": diagnostic,
            }));
        }
        Request::PlaceParametric {
            archetype,
            preset,
            spec,
            level_id,
            position_mm,
            rotation_deg,
            display_name,
            attachment,
            role,
            snap_to_wall_elevation_mm,
            material_colors,
            placement3d,
        } => {
            plan.session_mut().map_err(|e| e.to_string())?;
            if let Some(ref colors) = material_colors {
                domowik_format::appearance::validate_material_colors(colors)?;
            }
            let resolved_spec = if let Some(s) = spec {
                s.validate()?;
                s
            } else if let Some(arch) = archetype.as_deref() {
                domowik_format::ParametricAsset::from_archetype(arch, preset.as_deref())
                    .ok_or_else(|| format!("Unknown parametric archetype {arch:?}"))?
            } else {
                return Err("Specify either `spec` or `archetype`".into());
            };
            let (
                final_level_id,
                final_position_mm,
                final_rotation_deg,
                resolved_attachment,
                final_elevation_mm,
                placed_surface,
            ) = if let Some(query) = placement3d {
                let dims = resolved_spec.dimensions_mm();
                let mut effective_query = *query;
                apply_parametric_placement_defaults(&mut effective_query, &resolved_spec);
                let res = {
                    let Some(cache) = current_view_scene(
                        plan,
                        &effective_query.level_ids,
                        &effective_query.ghosted_ids,
                        effective_query.scene_token,
                        effective_query.pose_version,
                    ) else {
                        return Err(
                            "3D view updated before placement completed; please try again".into(),
                        );
                    };
                    resolve_placement_3d(plan, cache, &effective_query, Some(dims))?
                };
                let att = res.attachment;
                let elev = if res.elevation_mm > 0.0 && att.is_none() {
                    Some(res.elevation_mm)
                } else {
                    None
                };
                (
                    res.level_id,
                    res.position_mm,
                    res.rotation_deg,
                    att,
                    elev,
                    Some(res.surface),
                )
            } else {
                let att = if let Some(att) = attachment {
                    Some(att)
                } else if let Some(elev) = snap_to_wall_elevation_mm {
                    Some(
                        domowik_edit::layout::snap_point_to_wall_attachment(
                            plan.session().document(),
                            level_id,
                            domowik_format::Point::from(position_mm),
                            500.0,
                            elev,
                            0.0,
                        )
                        .ok_or_else(|| {
                            "Place wall-mounted items within 500 mm of a wall face".to_owned()
                        })?,
                    )
                } else if let Some(elev) = resolved_spec.default_wall_elevation_mm() {
                    // Opportunistically snap curtains / wall decor to a nearby wall face,
                    // falling back gracefully to floor-relative placement when dropped in open space.
                    domowik_edit::layout::snap_point_to_wall_attachment(
                        plan.session().document(),
                        level_id,
                        domowik_format::Point::from(position_mm),
                        500.0,
                        elev,
                        0.0,
                    )
                } else {
                    None
                };
                (
                    level_id,
                    position_mm,
                    rotation_deg.unwrap_or(0.0),
                    att,
                    None,
                    None,
                )
            };
            let (id, mut ops) = domowik_edit::furniture::place_parametric(
                plan.session().document(),
                final_level_id,
                resolved_spec,
                final_position_mm,
                final_rotation_deg,
                display_name,
                resolved_attachment,
                role,
            )?;
            for op in &mut ops {
                if let domowik_document::operation::OperationKind::CreateEntity {
                    entity: domowik_format::Entity::AssetInstance(inst),
                } = &mut op.kind
                {
                    if inst.id == id {
                        if let Some(elev) = final_elevation_mm {
                            inst.unknown.insert("editorElevationMm".into(), json!(elev));
                        }
                        if let Some(ref colors) = material_colors {
                            if !colors.is_empty() {
                                inst.unknown.insert("materialColors".into(), json!(colors));
                            }
                        }
                    }
                }
            }
            plan.placement_ghost = None;
            plan.retained_preview_mesh = None;
            plan.session_mut()
                .map_err(|e| e.to_string())?
                .commit(ops)
                .map_err(|e| e.to_string())?;
            let mut value = list(plan)?;
            value["instanceId"] = json!(id);
            value["levelId"] = json!(final_level_id);
            if let Some(surface) = placed_surface {
                value["surface"] = json!(surface);
            }
            return Ok(value);
        }
        Request::UpdateParametric {
            instance_id,
            spec,
            display_name,
            position_mm,
            rotation_deg,
            material_colors,
        } => {
            let mut ops = domowik_edit::furniture::update_parametric(
                plan.session().document(),
                instance_id,
                spec,
                display_name,
            )?;
            if let Some(ref colors) = material_colors {
                let color_ops = domowik_edit::appearance::asset(
                    plan.session().document(),
                    instance_id,
                    colors,
                )?;
                for color_op in color_ops {
                    if let (
                        Some(domowik_document::operation::Operation {
                            kind: domowik_document::operation::OperationKind::SetFields { fields },
                            ..
                        }),
                        domowik_document::operation::OperationKind::SetFields {
                            fields: color_fields,
                        },
                    ) = (ops.first_mut(), &color_op.kind)
                    {
                        fields.extend(color_fields.clone());
                    } else {
                        ops.push(color_op);
                    }
                }
            }
            if position_mm.is_some() || rotation_deg.is_some() {
                let a = plan
                    .session()
                    .document()
                    .asset_instance(instance_id)
                    .ok_or("Unknown asset instance")?;
                let pos = position_mm.unwrap_or(a.transform.translation_mm);
                let rot = rotation_deg.unwrap_or(a.transform.rotation_deg);
                if !rot.is_finite()
                    || pos
                        .iter()
                        .any(|v| !v.is_finite() || v.abs() > domowik_format::COORD_BOUND_MM)
                {
                    return Err(
                        "Position or rotation is outside the supported coordinate range".into(),
                    );
                }
                let mut transform = a.transform.clone();
                transform.translation_mm = pos;
                transform.rotation_deg = rot;
                let mut extra =
                    serde_json::Map::from_iter([("transform".into(), json!(transform))]);
                if let Some(domowik_format::AssetAttachment::Wall {
                    elevation_mm,
                    inset_mm,
                    ..
                }) = a.attachment
                {
                    let snapped = domowik_edit::layout::snap_point_to_wall_attachment(
                        plan.session().document(),
                        a.level_id,
                        domowik_format::Point::from(pos),
                        500.0,
                        elevation_mm,
                        inset_mm,
                    )
                    .ok_or_else(|| {
                        "Wall-mounted item must remain within 500 mm of a wall face".to_owned()
                    })?;
                    extra.insert("attachment".into(), json!(snapped));
                }
                if let Some(domowik_document::operation::Operation {
                    kind: domowik_document::operation::OperationKind::SetFields { fields },
                    ..
                }) = ops.first_mut()
                {
                    fields.extend(extra);
                } else {
                    ops.push(Operation::set_fields(instance_id, extra));
                }
            }
            if !ops.is_empty() {
                plan.session_mut()
                    .map_err(|e| e.to_string())?
                    .commit(ops)
                    .map_err(|e| e.to_string())?;
            }
        }
        Request::ResizeParametricPreview {
            instance_id,
            edge,
            pointer_mm,
            snap_mm,
        } => {
            let doc = plan.session().document();
            let committed = doc
                .asset_instance(instance_id)
                .ok_or("Unknown asset instance")?;
            let committed_key = committed
                .parametric()
                .map(domowik_format::ParametricAsset::geometry_key)
                .ok_or("Edge resize is only supported on parametric furniture")?;
            let res = domowik_edit::furniture::compute_parametric_edge_resize(
                doc,
                instance_id,
                edge,
                pointer_mm,
                snap_mm,
            )?;
            let revision = document_revision(plan.session());
            let summary = res.spec.resolved_summary();
            let outline = domowik_models::parametric::plan_symbol(&res.spec).outline;
            plan.parametric_resize_mesh_override = Some((revision, instance_id, committed_key));
            plan.set_pose_preview(Some((
                revision,
                HashMap::from([(instance_id, res.preview_instance)]),
            )));
            return Ok(json!({
                "instanceId": instance_id,
                "positionMm": res.translation_mm,
                "rotationDeg": res.rotation_deg,
                "dimensionsMm": res.dimensions_mm,
                "cornersMm": res.corners_mm,
                "outline": outline,
                "resolvedSummary": summary,
                "clamped": res.clamped,
            }));
        }
        Request::ResizeParametricCommit {
            instance_id,
            edge,
            pointer_mm,
            snap_mm,
        } => {
            plan.set_pose_preview(None);
            let ops = domowik_edit::furniture::resize_parametric_edge(
                plan.session().document(),
                instance_id,
                edge,
                pointer_mm,
                snap_mm,
            )?;
            if !ops.is_empty() {
                plan.session_mut()
                    .map_err(|e| e.to_string())?
                    .commit(ops)
                    .map_err(|e| e.to_string())?;
            }
        }
        Request::ReplaceSource {
            instance_id,
            target_kind,
            digest,
            file,
            source_directory,
            spec,
            archetype,
            preset,
            sizing,
            rotation_delta_deg,
            display_name,
        } => {
            plan.session_mut().map_err(|e| e.to_string())?;
            let sizing_mode = match sizing.as_deref() {
                None | Some("keepCurrent") | Some("keep_current") => {
                    domowik_edit::furniture::ReplaceSizingMode::KeepCurrent
                }
                Some("useModelSize") | Some("use_model_size") => {
                    domowik_edit::furniture::ReplaceSizingMode::UseModelSize
                }
                Some("fitWithinCurrent") | Some("fit_within_current") => {
                    domowik_edit::furniture::ReplaceSizingMode::FitWithinCurrent
                }
                Some(other) => return Err(format!("Unknown replacement sizing mode {other:?}")),
            };
            let rot_delta = rotation_delta_deg.unwrap_or(0.0);
            let mut new_bytes: Option<(String, Vec<u8>, Option<Value>)> = None;
            let target = match target_kind.as_str() {
                "model" => match (file, digest) {
                    (Some(file), None) => {
                        let source = source_directory
                            .map(|p| {
                                let root = std::fs::canonicalize(p).map_err(|e| e.to_string())?;
                                if !root.is_dir() {
                                    return Err("Source library is not a directory".to_owned());
                                }
                                root.to_str()
                                    .map(str::to_owned)
                                    .ok_or_else(|| "Source library path is not UTF-8".to_owned())
                            })
                            .transpose()?;
                        let path = std::fs::canonicalize(&file).map_err(|e| e.to_string())?;
                        if !source
                            .as_ref()
                            .is_some_and(|root| path.starts_with(Path::new(root)))
                            && !directories(plan)
                                .iter()
                                .any(|d| path.starts_with(Path::new(d)))
                        {
                            return Err("Model must belong to an attached directory".into());
                        }
                        let media = model_media_type(&path)?;
                        let bytes = read_model(&path, domowik_container::Limits::MAX_ENTRY_BYTES)?;
                        let measured = domowik_models::dimensions(&bytes)?;
                        let stem_name = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Model")
                            .to_owned();
                        let (dig, descriptor) = model_descriptor(
                            &bytes,
                            path.file_name().and_then(|s| s.to_str()),
                            media,
                            &stem_name,
                            &path.to_string_lossy(),
                        );
                        new_bytes = Some((dig.clone(), bytes, Some(descriptor)));
                        domowik_edit::furniture::ReplaceSourceTarget::Model {
                            digest: domowik_format::AssetDigest::new(dig)?,
                            model_dimensions_mm: measured.dimensions_mm,
                            sizing: sizing_mode,
                            rotation_delta_deg: rot_delta,
                            display_name: display_name.or(Some(stem_name)),
                        }
                    }
                    (None, Some(dig)) => {
                        let f = plan.file.as_ref().ok_or("No embedded model library")?;
                        let bytes = f
                            .assets
                            .get(&dig)
                            .ok_or("Model bytes are unavailable; import or reattach first")?;
                        let measured = domowik_models::dimensions(bytes)?;
                        let fallback_name = f
                            .descriptors()
                            .get(&dig)
                            .and_then(|d| d["provenance"]["displayName"].as_str())
                            .map(str::to_owned);
                        domowik_edit::furniture::ReplaceSourceTarget::Model {
                            digest: domowik_format::AssetDigest::new(dig)?,
                            model_dimensions_mm: measured.dimensions_mm,
                            sizing: sizing_mode,
                            rotation_delta_deg: rot_delta,
                            display_name: display_name.or(fallback_name),
                        }
                    }
                    _ => {
                        return Err(
                            "Specify either `file` or `digest` when replacing with a model".into(),
                        )
                    }
                },
                "parametric" => {
                    let resolved_spec = if let Some(s) = spec {
                        s.validate()?;
                        s
                    } else if let Some(arch) = archetype.as_deref() {
                        domowik_format::ParametricAsset::from_archetype(arch, preset.as_deref())
                            .ok_or_else(|| format!("Unknown parametric archetype {arch:?}"))?
                    } else {
                        return Err(
                            "Specify either `spec` or `archetype` when replacing with parametric furniture"
                                .into(),
                        );
                    };
                    domowik_edit::furniture::ReplaceSourceTarget::Parametric {
                        spec: resolved_spec,
                        rotation_delta_deg: rot_delta,
                        display_name,
                    }
                }
                other => {
                    return Err(format!(
                        "Unknown targetKind {other:?}; expected 'model' or 'parametric'"
                    ));
                }
            };
            let current_measured = plan
                .session()
                .document()
                .asset_instance(instance_id)
                .and_then(|a| a.model_digest())
                .and_then(|d| plan.file.as_ref().and_then(|f| f.assets.get(d)))
                .and_then(|bytes| domowik_models::dimensions(bytes).ok())
                .map(|m| m.dimensions_mm);
            let ops = domowik_edit::furniture::replace_asset_source(
                plan.session().document(),
                instance_id,
                current_measured,
                target,
            )?;
            plan.session_mut()
                .map_err(|e| e.to_string())?
                .commit(ops)
                .map_err(|e| e.to_string())?;
            if let Some((dig, bytes, descriptor)) = new_bytes {
                let f = plan.ensure_file();
                let had_bytes = f.assets.contains_key(&dig);
                f.assets.entry(dig.clone()).or_insert(bytes);
                if let Some(desc) = descriptor {
                    if !f.descriptors().contains_key(&dig) {
                        f.insert_descriptor(&dig, desc)
                            .expect("digest was computed from content");
                    }
                }
                if !had_bytes {
                    plan.asset_revision += 1;
                }
            }
        }
        Request::Set {
            instance_id,
            position_mm,
            dimensions_mm,
            rotation_deg,
            height_mm,
        } => {
            validate(position_mm, dimensions_mm, rotation_deg)?;
            if height_mm.is_some_and(|h| !h.is_finite() || h <= 0. || h > MAX_DIMENSION_MM) {
                return Err("Height must be positive and at most 1,000,000 mm".into());
            }
            let a = plan
                .session()
                .document()
                .asset_instance(instance_id)
                .ok_or("Unknown asset instance")?;
            let is_parametric = a.is_parametric();
            if let Some(spec) = a.parametric() {
                let [w, d, h] = spec.dimensions_mm();
                let dims_changed =
                    (dimensions_mm[0] - w).abs() > 0.01 || (dimensions_mm[1] - d).abs() > 0.01;
                let height_changed = height_mm.is_some_and(|nh| (nh - h).abs() > 0.01);
                if dims_changed || height_changed {
                    return Err(
                        "Resize parametric furniture via `updateParametric` rather than `set`"
                            .into(),
                    );
                }
            }
            let mut transform = a.transform.clone();
            transform.translation_mm = position_mm;
            transform.rotation_deg = rotation_deg;
            let mut fields = serde_json::Map::from_iter([("transform".into(), json!(transform))]);
            if !is_parametric {
                fields.insert(FOOTPRINT.into(), json!(dimensions_mm));
            }
            if let Some(domowik_format::AssetAttachment::Wall {
                elevation_mm,
                inset_mm,
                ..
            }) = a.attachment
            {
                let snapped = domowik_edit::layout::snap_point_to_wall_attachment(
                    plan.session().document(),
                    a.level_id,
                    domowik_format::Point::from(position_mm),
                    500.0,
                    elevation_mm,
                    inset_mm,
                )
                .ok_or_else(|| {
                    "Wall-mounted item must remain within 500 mm of a wall face".to_owned()
                })?;
                fields.insert("attachment".into(), json!(snapped));
            }
            if !is_parametric {
                if let Some(height) = height_mm {
                    fields.insert("editorHeightMm".into(), json!(height));
                }
            }
            plan.session_mut()
                .map_err(|e| e.to_string())?
                .commit(vec![Operation::set_fields(instance_id, fields)])
                .map_err(|e| e.to_string())?;
        }
        Request::Colors {
            instance_id,
            material_colors,
        } => {
            let operations = domowik_edit::appearance::asset(
                plan.session().document(),
                instance_id,
                &material_colors,
            )?;
            if !operations.is_empty() {
                plan.session_mut()
                    .map_err(|e| e.to_string())?
                    .commit(operations)
                    .map_err(|e| e.to_string())?;
            }
        }
        Request::Delete { instance_id } => {
            if plan
                .session()
                .document()
                .asset_instance(instance_id)
                .is_none()
            {
                return Err("Unknown asset instance".into());
            }
            plan.session_mut()
                .map_err(|e| e.to_string())?
                .commit(vec![Operation::delete(instance_id)])
                .map_err(|e| e.to_string())?;
        }
        Request::Copy {
            instance_ids,
            reference_id,
        } => {
            let instances = clipboard_snapshot(plan, &instance_ids, reference_id)?;
            plan.asset_clipboard = Some(AssetClipboard {
                instances,
                reference: reference_id,
            });
        }
        Request::Cut {
            instance_ids,
            reference_id,
        } => {
            // Capture first, delete second: a refused delete (required content
            // unresolved) must leave the clipboard exactly as it was, and the
            // snapshot must describe what existed BEFORE the batch.
            let instances = clipboard_snapshot(plan, &instance_ids, reference_id)?;
            let operations: Vec<Operation> = instances
                .iter()
                .map(|instance| Operation::delete(instance.id))
                .collect();
            plan.session_mut()
                .map_err(|e| e.to_string())?
                .commit(operations)
                .map_err(|e| e.to_string())?;
            plan.asset_clipboard = Some(AssetClipboard {
                instances,
                reference: reference_id,
            });
        }
        Request::SetLayout {
            instance_id,
            attachment,
            clear_attachment,
            role,
            clear_role,
        } => {
            let mut ops = Vec::new();
            if clear_attachment {
                ops.extend(domowik_edit::layout::set_asset_attachment(
                    plan.session().document(),
                    instance_id,
                    None,
                )?);
            } else if let Some(att) = attachment {
                ops.extend(domowik_edit::layout::set_asset_attachment(
                    plan.session().document(),
                    instance_id,
                    Some(att),
                )?);
            }
            if clear_role {
                ops.extend(domowik_edit::layout::set_asset_role(
                    plan.session().document(),
                    instance_id,
                    None,
                )?);
            } else if let Some(r) = role {
                ops.extend(domowik_edit::layout::set_asset_role(
                    plan.session().document(),
                    instance_id,
                    Some(r),
                )?);
            }
            if !ops.is_empty() {
                plan.session_mut()
                    .map_err(|e| e.to_string())?
                    .commit(ops)
                    .map_err(|e| e.to_string())?;
            }
        }
        Request::Paste {
            level_id,
            position_mm,
        } => {
            let (operations, reference) = paste_operations(plan, level_id, position_mm)?;
            plan.session_mut()
                .map_err(|e| e.to_string())?
                .commit(operations)
                .map_err(|e| e.to_string())?;
            let mut value = list(plan)?;
            value["instanceId"] = json!(reference);
            return Ok(value);
        }
    }
    list(plan)
}

/// Validates a copy/cut request and captures its instances in request order.
///
/// Every named instance must exist and the anchor must be one of them: one
/// unknown id refuses the whole request rather than copying a subset. Duplicate
/// ids collapse to their first occurrence. Instances are captured with their
/// ORIGINAL level and translation; only paste rebases them.
fn clipboard_snapshot(
    plan: &Plan,
    instance_ids: &[Uuid],
    reference_id: Uuid,
) -> Result<Vec<AssetInstance>, String> {
    if instance_ids.is_empty() {
        return Err("Nothing is selected to copy".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut instances = Vec::new();
    for id in instance_ids {
        if !seen.insert(*id) {
            continue;
        }
        let instance = plan
            .session()
            .document()
            .asset_instance(*id)
            .ok_or_else(|| format!("unknown asset instance {id}"))?;
        instances.push(instance.clone());
    }
    if !seen.contains(&reference_id) {
        return Err("The copy anchor must be one of the copied instances".into());
    }
    Ok(instances)
}

/// Builds the create operations for one paste (issue 0113).
///
/// Every captured instance is cloned with a fresh identity onto `level_id`,
/// translated so the clipboard anchor's origin lands at `position_mm`.
/// Relative arrangement, transform, resize metadata and pose are preserved
/// verbatim. Every captured digest must still have embedded bytes, so a paste
/// cannot silently degrade or duplicate an unresolved model. Returns the
/// operations and the new anchor id.
fn paste_operations(
    plan: &Plan,
    level_id: Uuid,
    position_mm: [f64; 2],
) -> Result<(Vec<Operation>, Uuid), String> {
    let clipboard = plan
        .asset_clipboard
        .as_ref()
        .ok_or("The clipboard is empty")?;
    if plan.session().document().level(level_id).is_none() {
        return Err("Unknown level".into());
    }
    if !position_mm
        .iter()
        .all(|v| v.is_finite() && v.abs() <= domowik_format::COORD_BOUND_MM)
    {
        return Err("Paste position is outside the supported coordinate range".into());
    }
    let reference = clipboard
        .instances
        .iter()
        .find(|a| a.id == clipboard.reference)
        .ok_or("The clipboard anchor is missing")?;
    let delta = [
        position_mm[0] - reference.transform.translation_mm[0],
        position_mm[1] - reference.transform.translation_mm[1],
    ];
    // Any model-backed digest must still resolve: placing by digest refuses the
    // same way, and a placeholder would not be the furniture the user copied.
    // Parametric instances are self-contained and require no embedded bytes.
    let needs_blob = clipboard
        .instances
        .iter()
        .any(|instance| instance.model_digest().is_some());
    if needs_blob {
        let file = plan.file.as_ref().ok_or("No embedded model library")?;
        for instance in &clipboard.instances {
            if let Some(digest) = instance.model_digest() {
                if !file.assets.contains_key(digest) {
                    return Err("Model bytes are unavailable; reattach its directory".into());
                }
            }
        }
    }
    let doc = plan.session().document();
    let mut operations = Vec::with_capacity(clipboard.instances.len());
    let mut new_reference = None;
    for instance in &clipboard.instances {
        let mut copy = instance.clone();
        copy.id = Uuid::now_v7();
        copy.level_id = level_id;
        copy.transform.translation_mm = [
            instance.transform.translation_mm[0] + delta[0],
            instance.transform.translation_mm[1] + delta[1],
        ];
        if copy.transform.translation_mm.iter().any(|v| !v.is_finite()) {
            return Err("Pasted position is outside the supported coordinate range".into());
        }
        // Wall-attached copies cannot keep a stale host wall/u from their source
        // location or level: re-snap to a nearby wall on `level_id`, or detach to
        // floor placement preserving the moved position and resolved yaw.
        if let Some(domowik_format::AssetAttachment::Wall {
            elevation_mm,
            inset_mm,
            ..
        }) = copy.attachment
        {
            if let Some(snapped) = domowik_edit::layout::snap_point_to_wall_attachment(
                doc,
                level_id,
                domowik_format::Point::from(copy.transform.translation_mm),
                500.0,
                elevation_mm,
                inset_mm,
            ) {
                copy.attachment = Some(snapped);
                let pose = resolved_pose_for(doc, &copy);
                copy.transform.translation_mm = pose.translation_mm;
                copy.transform.rotation_deg = pose.rotation_deg;
            } else {
                copy.attachment = Some(domowik_format::AssetAttachment::Floor);
            }
        }
        if instance.id == clipboard.reference {
            new_reference = Some(copy.id);
        }
        operations.push(Operation::create(Entity::AssetInstance(copy)));
    }
    Ok((
        operations,
        new_reference.expect("the clipboard anchor is a captured instance"),
    ))
}

/// Derives the renderer-neutral scene for `level_ids` from one revision of
/// `plan`, decoding and caching any models those levels need. Returns the
/// scene and every cached model mesh by digest. Shared by the JSON scene
/// request and the macOS renderer's direct load (issue 0101), so both see the
/// same document, floors and model cache. The caller holds the plan's lease;
/// the plan lock is taken only for short copies, never across decoding.
/// Evicts preview-only ghost meshes (GLB or procedural parametric) that are no
/// longer needed by the active placement ghost or any committed asset instance,
/// and promotes any preview mesh key that has since been committed to the document.
fn evict_unused_preview_models(
    plan: &mut Plan,
    keep_ghost: Option<&str>,
    allow_retained: bool,
) -> Vec<String> {
    let mut committed_models: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let mut committed_parametric: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    for a in &plan.session().document().asset_instances {
        if let Some(digest) = a.model_digest() {
            committed_models.insert(digest.to_owned());
        } else if let Some(spec) = a.parametric() {
            committed_parametric.insert(spec.geometry_key());
        }
    }
    let promoted: Vec<String> = plan
        .scene_preview_models
        .iter()
        .filter(|k| committed_models.contains(*k) || committed_parametric.contains(*k))
        .cloned()
        .collect();
    for key in promoted {
        plan.scene_preview_models.remove(&key);
        if committed_parametric.contains(&key) {
            plan.scene_parametric_keys.insert(key);
        }
    }
    let current_rev = plan.content_revision();
    let retained_key = if allow_retained {
        plan.retained_preview_mesh
            .as_ref()
            .filter(|(rev, _)| *rev == current_rev)
            .map(|(_, k)| k.as_str())
    } else {
        plan.retained_preview_mesh = None;
        None
    };
    let stale: Vec<String> = plan
        .scene_preview_models
        .iter()
        .filter(|k| keep_ghost != Some(k.as_str()) && retained_key != Some(k.as_str()))
        .cloned()
        .collect();
    if !stale.is_empty() {
        for key in &stale {
            plan.scene_preview_models.remove(key);
            plan.scene_models.remove(key);
            plan.scene_model_bounds.remove(key);
        }
        plan.scene_preview_over_budget.clear();
        plan.scene_model_over_budget.clear();
    }
    stale
}

pub(crate) fn derive_scene(
    plan: &Arc<Mutex<Plan>>,
    level_ids: &[Uuid],
    ghosted_ids: Vec<Uuid>,
    selected_ids: &[String],
    pose_only: bool,
    scene_token: Option<u64>,
) -> Result<(domowik_scene::Scene, SceneModels), String> {
    if level_ids.len() > 256 {
        return Err("Too many visible 3D levels".into());
    }
    let selected = entity_set(selected_ids);
    if pose_only || scene_token.is_some() {
        let mut locked = plan.lock().unwrap_or_else(|e| e.into_inner());
        let active_ghost_key = locked
            .active_placement_ghost()
            .filter(|g| level_ids.contains(&g.level_id))
            .and_then(PlacementGhost::mesh_key);
        evict_unused_preview_models(&mut locked, active_ghost_key.as_deref(), true);
        if pose_only {
            if let Some(mut scene) =
                cached_pose_scene(&mut locked, level_ids, &ghosted_ids, scene_token)
            {
                locked.pose_scene_updates += 1;
                domowik_scene::pick::highlight(&mut scene.nodes, &selected);
                return Ok((scene, SceneModels::new()));
            }
        }
        if let Some(mut scene) =
            try_incremental_committed_scene(&mut locked, level_ids, &ghosted_ids, scene_token)
        {
            domowik_scene::pick::highlight(&mut scene.nodes, &selected);
            return Ok((scene, SceneModels::new()));
        }
    }
    let variant = |asset: &AssetInstance| {
        let colors = domowik_format::appearance::material_colors(asset)?;
        if colors.is_empty() {
            return Ok(None);
        }
        let Some(base_key) = domowik_scene::asset_base_mesh_key(asset) else {
            return Ok(None);
        };
        let key = domowik_container::digest_of(
            &serde_json::to_vec(&("solid-colors-v1", &base_key, &colors))
                .map_err(|e| e.to_string())?,
        );
        Ok::<_, String>(Some((key, base_key, colors)))
    };
    // One lock acquisition captures the document, its retained per-level
    // floors and the model cache together, so all describe one revision.
    let (
        mut doc,
        floors,
        mut models,
        missing_models,
        preview_missing_model,
        missing_parametric,
        preview_missing_parametric,
        revision,
        (preview_ids, pose_version, ghost),
        resize_mesh_override,
    ) = {
        let mut guard = plan.lock().unwrap_or_else(|e| e.into_inner());
        let locked = &mut *guard;
        let resize_mesh_override = locked
            .parametric_resize_override()
            .map(|(id, key)| (id, key.to_owned()));
        // Evict stale color variants, unused parametric meshes, and unused
        // preview ghosts so interactive browsing never exhausts the 128 MiB budget.
        let used_variants: std::collections::BTreeSet<String> = locked
            .session()
            .document()
            .asset_instances
            .iter()
            // Invalid colours on another level must not fail this scene.
            .filter_map(|a| variant(a).ok().flatten().map(|(key, _, _)| key))
            .collect();
        let stale_variants: Vec<String> = locked
            .scene_color_variants
            .difference(&used_variants)
            .cloned()
            .collect();
        if !stale_variants.is_empty() {
            for key in stale_variants {
                locked.scene_color_variants.remove(&key);
                locked.scene_models.remove(&key);
                locked.scene_model_bounds.remove(&key);
            }
            locked.scene_preview_over_budget.clear();
            locked.scene_model_over_budget.clear();
        }
        let used_parametric: std::collections::BTreeSet<String> = locked
            .session()
            .document()
            .asset_instances
            .iter()
            .filter_map(|a| {
                a.parametric()
                    .map(domowik_format::ParametricAsset::geometry_key)
            })
            .collect();
        let stale_parametric: Vec<String> = locked
            .scene_parametric_keys
            .difference(&used_parametric)
            .cloned()
            .collect();
        if !stale_parametric.is_empty() {
            for key in stale_parametric {
                locked.scene_parametric_keys.remove(&key);
                locked.scene_models.remove(&key);
                locked.scene_model_bounds.remove(&key);
            }
            locked.scene_preview_over_budget.clear();
            locked.scene_model_over_budget.clear();
        }
        let ghost = locked
            .active_placement_ghost()
            .filter(|g| level_ids.contains(&g.level_id))
            .cloned();
        let active_ghost_key = ghost.as_ref().and_then(PlacementGhost::mesh_key);
        evict_unused_preview_models(locked, active_ghost_key.as_deref(), true);
        // Evict decoded GLB/USD models that no committed instance or active/retained
        // preview references so deleting heavy models frees the 128 MiB cache cleanly.
        let used_models: std::collections::BTreeSet<String> = locked
            .session()
            .document()
            .asset_instances
            .iter()
            .filter_map(|a| a.model_digest().map(str::to_owned))
            .collect();
        let stale_models: Vec<String> = locked
            .scene_models
            .keys()
            .filter(|k| {
                !used_models.contains(*k)
                    && !locked.scene_color_variants.contains(*k)
                    && !locked.scene_parametric_keys.contains(*k)
                    && !locked.scene_preview_models.contains(*k)
            })
            .cloned()
            .collect();
        if !stale_models.is_empty() {
            for key in stale_models {
                locked.scene_models.remove(&key);
                locked.scene_model_bounds.remove(&key);
            }
            locked.scene_preview_over_budget.clear();
            locked.scene_model_over_budget.clear();
        }
        let mut doc = locked.session().document().clone();
        let mut preview_ids = Vec::new();
        let pose_version = locked.pose_version;
        if let Some(previews) = locked.pose_previews() {
            for asset in &mut doc.asset_instances {
                if let Some(preview) = previews.get(&asset.id) {
                    *asset = preview.clone();
                    preview_ids.push(asset.id);
                }
            }
        }
        let floors: std::collections::BTreeMap<_, _> = doc
            .levels
            .iter()
            .filter(|l| level_ids.contains(&l.id))
            .map(|l| (l.id, locked.synced_snap(l.id).geometry().rooms()))
            .collect();
        let mut missing_models = std::collections::BTreeSet::new();
        let mut missing_parametric = std::collections::BTreeMap::new();
        for a in &doc.asset_instances {
            if !level_ids.contains(&a.level_id) {
                continue;
            }
            if let Some(spec) = a.parametric() {
                // During an active parametric edge-resize drag, reuse the committed
                // mesh via transform scaling (zero procedural mesh churn). On a cold
                // 3D cache miss during drag, build only the committed mesh key.
                if let Some((override_id, ref committed_key)) = resize_mesh_override {
                    if override_id == a.id {
                        if !locked.scene_models.contains_key(committed_key)
                            && !locked.scene_model_errors.contains_key(committed_key)
                            && !locked.scene_model_over_budget.contains(committed_key)
                        {
                            if let Some(committed_spec) = locked
                                .session()
                                .document()
                                .asset_instance(a.id)
                                .and_then(AssetInstance::parametric)
                            {
                                missing_parametric
                                    .entry(committed_key.clone())
                                    .or_insert_with(|| committed_spec.clone());
                            }
                        }
                        continue;
                    }
                }
                let key = spec.geometry_key();
                if !locked.scene_models.contains_key(&key)
                    && !locked.scene_model_errors.contains_key(&key)
                    && !locked.scene_model_over_budget.contains(&key)
                {
                    missing_parametric
                        .entry(key)
                        .or_insert_with(|| spec.clone());
                }
            } else if let Some(digest) = a.model_digest() {
                if !locked.scene_models.contains_key(digest)
                    && !locked.scene_model_errors.contains_key(digest)
                    && !locked.scene_model_over_budget.contains(digest)
                {
                    missing_models.insert(digest.to_owned());
                }
            }
        }
        let preview_missing_model = ghost
            .as_ref()
            .and_then(|g| g.digest.as_ref())
            .filter(|digest| {
                !missing_models.contains(*digest)
                    && !locked.scene_models.contains_key(*digest)
                    && !locked.scene_model_errors.contains_key(*digest)
                    && !locked.scene_preview_over_budget.contains(*digest)
            })
            .cloned();
        let preview_missing_parametric = ghost
            .as_ref()
            .filter(|g| g.digest.is_none())
            .and_then(|g| g.parametric_spec.as_ref())
            .and_then(|spec| {
                let key = spec.geometry_key();
                if !missing_parametric.contains_key(&key)
                    && !locked.scene_models.contains_key(&key)
                    && !locked.scene_model_errors.contains_key(&key)
                    && !locked.scene_preview_over_budget.contains(&key)
                {
                    Some((key, spec.clone()))
                } else {
                    None
                }
            });
        (
            doc,
            floors,
            locked.scene_models.clone(),
            missing_models,
            preview_missing_model,
            missing_parametric,
            preview_missing_parametric,
            locked.content_revision(),
            (preview_ids, pose_version, ghost),
            resize_mesh_override,
        )
    };
    const MODEL_CACHE_LIMIT_BYTES: usize = 128 * 1024 * 1024;
    let decode_queue = missing_models
        .into_iter()
        .map(|d| (d, false))
        .chain(preview_missing_model.into_iter().map(|d| (d, true)));
    for (digest, requested_for_preview) in decode_queue {
        let bytes = {
            let locked = plan.lock().unwrap_or_else(|e| e.into_inner());
            locked
                .file
                .as_ref()
                .and_then(|f| f.assets.get(&digest))
                .filter(|b| b.len() <= 64 * 1024 * 1024)
                .cloned()
        };
        if let Some(bytes) = bytes {
            match domowik_models::mesh_with_budget(
                &bytes,
                domowik_models::INTERACTIVE_TRIANGLE_BUDGET,
            ) {
                Ok(mesh) => {
                    let bounds = domowik_scene::pick::mesh_bounds(&mesh.vertices);
                    let mesh = std::sync::Arc::new(mesh);
                    let mut locked = plan.lock().unwrap_or_else(|e| e.into_inner());
                    let is_committed = !requested_for_preview
                        || locked
                            .session()
                            .document()
                            .asset_instances
                            .iter()
                            .any(|a| a.model_digest() == Some(digest.as_str()));
                    if !is_committed {
                        let still_active_ghost = locked
                            .active_placement_ghost()
                            .and_then(PlacementGhost::mesh_key)
                            .as_deref()
                            == Some(digest.as_str());
                        if !still_active_ghost {
                            // Ghost changed or cleared while decoding: do not retain in cache.
                            continue;
                        }
                        for evicted in
                            evict_unused_preview_models(&mut locked, Some(&digest), false)
                        {
                            models.remove(&evicted);
                        }
                    }
                    let mut total = scene_models_cache_bytes_with(&locked.scene_models, &mesh);
                    if is_committed && total > MODEL_CACHE_LIMIT_BYTES {
                        // Committed document assets always reclaim space from transient previews.
                        for evicted in evict_unused_preview_models(&mut locked, None, false) {
                            models.remove(&evicted);
                        }
                        total = scene_models_cache_bytes_with(&locked.scene_models, &mesh);
                    }
                    if total <= MODEL_CACHE_LIMIT_BYTES {
                        locked.scene_model_decodes += 1;
                        locked.scene_models.insert(digest.clone(), mesh.clone());
                        if let Some(bounds) = bounds {
                            locked.scene_model_bounds.insert(digest.clone(), bounds);
                        }
                        if is_committed {
                            locked.scene_preview_models.remove(&digest);
                            locked.scene_preview_over_budget.remove(&digest);
                            locked.scene_model_over_budget.remove(&digest);
                        } else {
                            locked.scene_preview_models.insert(digest.clone());
                        }
                        models.insert(digest, mesh);
                    } else if is_committed {
                        locked.scene_model_over_budget.insert(digest);
                    } else {
                        locked.scene_preview_over_budget.insert(digest);
                    }
                }
                Err(error) => {
                    plan.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .scene_model_errors
                        .insert(digest, error);
                }
            }
        }
    }
    let mut frame_extra_bounds: HashMap<String, domowik_scene::pick::Bounds> = HashMap::new();
    let parametric_queue = missing_parametric
        .into_iter()
        .map(|(k, s)| (k, s, false))
        .chain(
            preview_missing_parametric
                .into_iter()
                .map(|(k, s)| (k, s, true)),
        );
    for (key, spec, requested_for_preview) in parametric_queue {
        match domowik_models::parametric::mesh(&spec) {
            Ok(mesh) => {
                let bounds = domowik_scene::pick::mesh_bounds(&mesh.vertices);
                let mesh = std::sync::Arc::new(mesh);
                let mut locked = plan.lock().unwrap_or_else(|e| e.into_inner());
                if locked.content_revision() != revision {
                    if scene_models_cache_bytes_with(&models, &mesh) <= MODEL_CACHE_LIMIT_BYTES {
                        if let Some(b) = bounds {
                            frame_extra_bounds.insert(key.clone(), b);
                        }
                        models.insert(key, mesh);
                    }
                    continue;
                }
                if let Some(cached) = locked.scene_models.get(&key) {
                    models.insert(key, cached.clone());
                    continue;
                }
                let is_committed = !requested_for_preview
                    || locked
                        .session()
                        .document()
                        .asset_instances
                        .iter()
                        .any(|a| a.parametric().is_some_and(|p| p.geometry_key() == key));
                if !is_committed {
                    let still_active_ghost = locked
                        .active_placement_ghost()
                        .and_then(PlacementGhost::mesh_key)
                        .as_deref()
                        == Some(key.as_str());
                    if !still_active_ghost {
                        continue;
                    }
                    for evicted in evict_unused_preview_models(&mut locked, Some(&key), false) {
                        models.remove(&evicted);
                    }
                }
                let mut total = scene_models_cache_bytes_with(&locked.scene_models, &mesh);
                if is_committed && total > MODEL_CACHE_LIMIT_BYTES {
                    for evicted in evict_unused_preview_models(&mut locked, None, false) {
                        models.remove(&evicted);
                    }
                    total = scene_models_cache_bytes_with(&locked.scene_models, &mesh);
                }
                if total <= MODEL_CACHE_LIMIT_BYTES {
                    if is_committed {
                        locked.scene_preview_models.remove(&key);
                        locked.scene_preview_over_budget.remove(&key);
                        locked.scene_model_over_budget.remove(&key);
                        locked.scene_parametric_keys.insert(key.clone());
                    } else {
                        locked.scene_preview_models.insert(key.clone());
                    }
                    locked.scene_models.insert(key.clone(), mesh.clone());
                    if let Some(bounds) = bounds {
                        locked.scene_model_bounds.insert(key.clone(), bounds);
                    }
                    models.insert(key, mesh);
                } else if is_committed {
                    locked.scene_model_over_budget.insert(key);
                } else {
                    locked.scene_preview_over_budget.insert(key);
                }
            }
            Err(error) => {
                plan.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .scene_model_errors
                    .insert(key, error);
            }
        }
    }
    // Colour variants are immutable content-addressed meshes. Presenters never
    // replace a resident model's bytes under an existing key.
    let mut mesh_overrides: BTreeMap<Uuid, String> = BTreeMap::new();
    for asset in &doc.asset_instances {
        if !level_ids.contains(&asset.level_id) {
            continue;
        }
        let override_base_key = resize_mesh_override
            .as_ref()
            .filter(|(id, key)| *id == asset.id && models.contains_key(key))
            .map(|(_, key)| key.clone());
        let colors = domowik_format::appearance::material_colors(asset)?;
        if colors.is_empty() {
            if let Some(base_key) = override_base_key {
                mesh_overrides.insert(asset.id, base_key);
            }
            continue;
        }
        let Some(base_key) =
            override_base_key.or_else(|| domowik_scene::asset_base_mesh_key(asset))
        else {
            continue;
        };
        let key = domowik_container::digest_of(
            &serde_json::to_vec(&("solid-colors-v1", &base_key, &colors))
                .map_err(|e| e.to_string())?,
        );
        let Some(base) = models.get(&base_key).cloned() else {
            continue;
        };
        if !models.contains_key(&key) {
            let mesh = Arc::new(base.recolored(&colors));
            let mut locked = plan.lock().unwrap_or_else(|e| e.into_inner());
            // A stale derivation keeps its variant to itself: caching it would
            // spend the budget on a palette the document may no longer use.
            if locked.content_revision() != revision {
                models.insert(key.clone(), mesh);
                mesh_overrides.insert(asset.id, key);
                continue;
            }
            // A concurrent derivation of this revision may have cached it.
            if let Some(cached) = locked.scene_models.get(&key) {
                models.insert(key.clone(), cached.clone());
                mesh_overrides.insert(asset.id, key);
                continue;
            }
            // Texture pixels are reference-counted (SharedBytes) across variants
            // and dropped when all faces receive solid overrides (`PERF-05`),
            // so distinct palettes on the same model never clone texture bytes
            // against the 128 MiB cache budget.
            let mut total = scene_models_cache_bytes_with(&locked.scene_models, &mesh);
            if total > MODEL_CACHE_LIMIT_BYTES && !locked.scene_preview_models.is_empty() {
                for evicted in evict_unused_preview_models(&mut locked, None, false) {
                    models.remove(&evicted);
                }
                total = scene_models_cache_bytes_with(&locked.scene_models, &mesh);
            }
            if total > MODEL_CACHE_LIMIT_BYTES {
                return Err("Decoded 3D colour cache exceeds 128 MiB".into());
            }
            if let Some(bounds) = locked.scene_model_bounds.get(&base_key).copied() {
                locked.scene_model_bounds.insert(key.clone(), bounds);
            }
            locked.scene_color_variants.insert(key.clone());
            locked.scene_models.insert(key.clone(), mesh.clone());
            models.insert(key.clone(), mesh);
        }
        mesh_overrides.insert(asset.id, key);
    }
    let heights = models
        .iter()
        .map(|(d, m)| (d.clone(), m.height_ratio))
        .collect();
    let (mut scene, mut incremental_index) = domowik_scene::build_indexed(
        &doc,
        level_ids,
        &ghosted_ids.iter().copied().collect(),
        &heights,
        &floors,
        domowik_scene::BuildOptions::default(),
        &mesh_overrides,
        None,
    )?;
    // Slabs, join patches and the cube are small; bound them once per build,
    // plus any frame-local bounds not retained in `scene_model_bounds`.
    let mut mesh_bounds: HashMap<_, _> = scene
        .meshes
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), domowik_scene::pick::mesh_bounds(v)?)))
        .collect();
    mesh_bounds.extend(frame_extra_bounds);
    let ghost_overlay = ghost
        .as_ref()
        .and_then(|g| placement_ghost_node(&doc, g, scene.origin_mm, &models));
    {
        let mut locked = plan.lock().unwrap_or_else(|e| e.into_inner());
        if locked.content_revision() == revision {
            let preserve_token = pose_only
                && ghost_overlay.is_some()
                && locked.view_scene.as_ref().is_some_and(|prev| {
                    scene_token == Some(prev.token)
                        && prev.revision == revision
                        && prev.levels == level_ids
                        && prev.ghosted == ghosted_ids
                        && prev.origin == scene.origin_mm
                });
            let token = if preserve_token {
                locked.view_scene.as_ref().unwrap().token
            } else {
                locked.scene_builds += 1;
                locked.next_scene_token += 1;
                locked.next_scene_token
            };
            scene.scene_token = token;
            scene.pose_version = pose_version;
            let mut nodes = scene.nodes.clone();
            let mut cache_center = scene.center;
            let mut cache_radius = scene.radius;
            let asset_doc_index: HashMap<Uuid, usize> = doc
                .asset_instances
                .iter()
                .enumerate()
                .map(|(i, a)| (a.id, i))
                .collect();
            // The cache keeps committed poses and the committed document;
            // pose-only reads re-apply any active overlay on top.
            if !preview_ids.is_empty() {
                let committed_doc = locked.session().document();
                for id in preview_ids {
                    if let Some(asset) = committed_doc.asset_instance(id) {
                        if let Some(&doc_idx) = asset_doc_index.get(&id) {
                            doc.asset_instances[doc_idx] = asset.clone();
                        }
                        let slot_copy = incremental_index.asset_slots.get(&id).copied();
                        if let Some(slot) = slot_copy {
                            if let Some(node) = nodes.get_mut(slot.node_index) {
                                if let Some(tx) = update_pose_node_with_ratio(
                                    committed_doc,
                                    asset,
                                    scene.origin_mm,
                                    slot.height_ratio,
                                    node,
                                ) {
                                    if let Some(slot_mut) =
                                        incremental_index.asset_slots.get_mut(&id)
                                    {
                                        slot_mut.world_bounds = (tx.bounds_low, tx.bounds_high);
                                    }
                                }
                            }
                            if let Some(shadow_idx) = slot.shadow_node_index {
                                if let Some(shadow_node) = nodes.get_mut(shadow_idx) {
                                    update_shadow_node_with_ratio(
                                        committed_doc,
                                        asset,
                                        scene.origin_mm,
                                        slot.height_ratio,
                                        &incremental_index.asset_slots,
                                        shadow_node,
                                    );
                                }
                            }
                        }
                    }
                }
                (cache_center, cache_radius) = domowik_scene::compute_scene_framing(
                    incremental_index.static_bounds,
                    incremental_index
                        .asset_slots
                        .values()
                        .map(|slot| slot.world_bounds),
                );
            }
            let mut resident_meshes: HashSet<String> =
                scene.nodes.iter().map(|n| n.mesh.clone()).collect();
            if let Some((ref g_node, _)) = ghost_overlay {
                resident_meshes.insert(g_node.mesh.clone());
            }
            locked.view_scene = Some(CachedScene {
                token: scene.scene_token,
                revision,
                levels: level_ids.to_vec(),
                ghosted: ghosted_ids,
                origin: scene.origin_mm,
                center: cache_center,
                radius: cache_radius,
                diagnostics: scene.diagnostics.clone(),
                doc,
                asset_doc_index,
                incremental_index,
                nodes,
                meshes: scene.meshes.clone(),
                mesh_bounds,
                resident_meshes,
            });
        }
    }
    if let Some((g_node, required_digest)) = ghost_overlay {
        if let Some(digest) = required_digest {
            if !scene.required_models.contains(&digest) {
                scene.required_models.push(digest);
            }
        }
        scene.nodes.push(g_node);
    }
    domowik_scene::pick::highlight(&mut scene.nodes, &selected);
    Ok((scene, models))
}

/// JSON asset requests on one plan. Uses the same serialization lock, lease,
/// panic containment and buffer ownership as `domowik_plan_execute`. No callbacks
/// or network access; file reads are synchronous and bounded by L5. Cancellation
/// is not supported during this bounded import. Available on packaged bridge
/// platforms with filesystem access; directory permissions belong to the host.
/// `pose` accepts positionMm [plan-x, plan-y, elevation-offset] and rotationDeg
/// [plan-X, plan-Y, plan-Z] plus optional unscaled heightMm. With preview:true it
/// changes only view derivation; the document, save revision and undo are
/// untouched. `translatePreview` replaces the overlay with `instanceIds`
/// shifted by `deltaMm` [plan-x, plan-y] from their committed poses, skipping
/// degraded models; it is refused for unknown ids or out-of-bound results.
/// `clearPosePreview` discards that plan-local overlay. Preview is invalidated
/// by an accepted document revision and dies with the plan handle.
///
/// `pick3d`, `placement3d`, `bounds3d` and `frame3d` query the last presented
/// 3D scene identified by `levelIds`, `ghostedIds` and `sceneToken`, in that
/// scene's origin-rebased metres. `pick3d` casts `originM` along `direction`
/// and answers `{"hit":{kind,surface,entityId,levelId,pointM,normalM,distanceM}}`
/// (`entityId` is null for floors and join patches) or `{"hit":null}`; ghosted
/// levels are skipped, and optional `rangeM` [near, far] limits hits to the
/// camera's visible distances along the ray. `placement3d` resolves the same
/// ray (falling back to the active level's ground or ceiling plane) into a
/// surface-pinned placement target (floor, ground, wall, againstWall, assetTop,
/// assetSide, or ceiling) with preview quad vertices in world metres, or
/// `{"target":null,"reason":...}`. `bounds3d` answers
/// `{"bounds":{lowM,highM}}` for `entityIds`, or null. `frame3d` scores
/// deterministic camera viewpoints against scene geometry and answers
/// `{"frame":{targetM,extentM,yawRad,pitchRad,distanceM,occluded,visibleProbes,totalProbes}}`
/// (or `{"frame":null}` when no target resolves). All four name the
/// `poseVersion` of the last presented frame and answer `{"stale":true}` when
/// that scene, or the pose overlay it drew, is no longer current.
/// All four are view queries, linear in scene nodes, and never change the plan.
///
/// `copy`/`cut` capture asset instances into the plan-local clipboard (issue
/// 0113); `cut` also deletes them in one batch, refused atomically. `paste`
/// creates fresh-identity copies on a level, anchored at a point; it is
/// refused when the clipboard is empty or a digest's bytes are unavailable.
/// The clipboard is view state: not persisted, not in the operation log, never
/// restored by undo, and gone with the plan handle. `list` reports its size as
/// `clipboardCount`.
///
/// # Safety
/// `req` addresses `req_len` readable bytes for the call; `out` is writable.
/// Success transfers one token-owned buffer, released by `domowik_buffer_free`.
#[no_mangle]
pub unsafe extern "C" fn domowik_plan_assets(
    handle: u64,
    req: *const u8,
    req_len: u64,
    out: *mut DomowikBuf,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some((plan, _lease)) = resolve(handle) else {
            return status::UNKNOWN_HANDLE;
        };
        let Some(bytes) = borrow(req, req_len) else {
            return status::INVALID_ARGUMENT;
        };
        let request = match serde_json::from_slice(bytes) {
            Ok(r) => r,
            Err(e) => return fail(&plan, status::MALFORMED_REQUEST, e.to_string()),
        };
        let read_readonly_model_bytes = |digest: Option<String>,
                                         file: Option<String>,
                                         source_directory: Option<String>|
         -> Result<Vec<u8>, String> {
            let limit = domowik_container::Limits::MAX_ENTRY_BYTES.min(64 * 1024 * 1024);
            match (digest, file) {
                (Some(digest), None) if source_directory.is_none() => {
                    let locked = plan.lock().unwrap_or_else(|e| e.into_inner());
                    locked
                        .file
                        .as_ref()
                        .and_then(|f| f.assets.get(&digest))
                        .filter(|b| b.len() as u64 <= limit)
                        .cloned()
                        .ok_or_else(|| {
                            "Model bytes are unavailable or exceed the 64 MiB preview limit"
                                .to_owned()
                        })
                }
                (None, Some(file)) => {
                    let mut roots = {
                        let locked = plan.lock().unwrap_or_else(|e| e.into_inner());
                        directories(&locked)
                    };
                    if let Some(root) = source_directory {
                        roots.push(root);
                    }
                    let path = std::fs::canonicalize(file).map_err(|e| e.to_string())?;
                    model_media_type(&path)?;
                    if !roots
                        .iter()
                        .filter_map(|p| std::fs::canonicalize(p).ok())
                        .any(|root| root.is_dir() && path.starts_with(root))
                    {
                        return Err("Model must belong to a selected library directory".to_owned());
                    }
                    read_model(&path, limit)
                }
                _ => Err(
                    "Choose exactly one embedded model, library file, or parametric spec"
                        .to_owned(),
                ),
            }
        };
        if let Request::Thumbnail {
            digest,
            file,
            source_directory,
            spec,
            material_colors,
        } = request
        {
            if let Some(spec) = spec {
                let result = domowik_models::parametric::thumbnail(&spec, &material_colors)
                    .and_then(|preview| serde_json::to_vec(&preview).map_err(|e| e.to_string()));
                return match result {
                    Ok(bytes) => release(bytes, out),
                    Err(e) => fail(&plan, status::REJECTED, e),
                };
            }
            // Read-only: no ensure_file/import/commit or metadata updates. The
            // lease lasts through bounded I/O and decoding, but neither holds
            // the session lock. A configured root is borrowed for this request,
            // not attached to the plan just because someone browsed it.
            let result = read_readonly_model_bytes(digest, file, source_directory)
                .and_then(|bytes| domowik_models::thumbnail(&bytes))
                .and_then(|preview| serde_json::to_vec(&preview).map_err(|e| e.to_string()));
            return match result {
                Ok(bytes) => release(bytes, out),
                Err(e) => fail(&plan, status::REJECTED, e),
            };
        }
        if let Request::Size {
            ref digest,
            ref file,
            ref source_directory,
            instance_id,
            ref spec,
        } = request
        {
            if file.is_some() || source_directory.is_some() {
                if digest.is_some() || instance_id.is_some() || spec.is_some() {
                    return fail(
                        &plan,
                        status::REJECTED,
                        "Choose exactly one embedded model, library file, instance, or parametric spec",
                    );
                }
                let result =
                    read_readonly_model_bytes(None, file.clone(), source_directory.clone())
                        .and_then(|bytes| domowik_models::dimensions(&bytes))
                        .and_then(|dims| serde_json::to_vec(&dims).map_err(|e| e.to_string()));
                return match result {
                    Ok(bytes) => release(bytes, out),
                    Err(e) => fail(&plan, status::REJECTED, e),
                };
            }
        }
        if let Request::Mesh { ref digest } = request {
            let mesh = {
                let locked = plan.lock().unwrap_or_else(|e| e.into_inner());
                locked.scene_models.get(digest).cloned()
            };
            return match mesh.and_then(|m| serde_json::to_vec(m.as_ref()).ok()) {
                Some(bytes) => release(bytes, out),
                None => fail(
                    &plan,
                    status::REJECTED,
                    "Model mesh is not available; refresh the scene first",
                ),
            };
        }
        if let Request::Scene {
            level_ids,
            ghosted_ids,
            selected_ids,
            pose_only,
            scene_token,
        } = request
        {
            let scene = match derive_scene(
                &plan,
                &level_ids,
                ghosted_ids,
                &selected_ids,
                pose_only,
                scene_token,
            ) {
                Ok((scene, _)) => scene,
                Err(e) => return fail(&plan, status::REJECTED, e),
            };
            let mut value = serde_json::to_value(scene).expect("finite derived scene");
            let decodes = plan
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .scene_model_decodes;
            value["modelDecodes"] = serde_json::json!(decodes);
            return match serde_json::to_vec(&value) {
                Ok(bytes) => release(bytes, out),
                Err(e) => fail(&plan, status::REJECTED, e.to_string()),
            };
        }
        if let Request::Preview {
            ref digest,
            instance_id,
            ref spec,
            ..
        }
        | Request::Size {
            ref digest,
            file: None,
            source_directory: None,
            instance_id,
            ref spec,
        }
        | Request::Materials {
            ref digest,
            instance_id,
            ref spec,
        } = request
        {
            enum ResolvedInput {
                Parametric(domowik_format::ParametricAsset),
                ModelBytes(Vec<u8>),
                PlaceholderBox,
            }
            let is_materials_req = matches!(request, Request::Materials { .. });
            let input = if let Some(s) = spec {
                ResolvedInput::Parametric(s.clone())
            } else if let Some(id) = instance_id {
                let mut locked = plan.lock().unwrap_or_else(|e| e.into_inner());
                let lookup = match locked.session().document().asset_instance(id) {
                    None => {
                        drop(locked);
                        return fail(&plan, status::REJECTED, "Unknown asset instance");
                    }
                    Some(inst) => {
                        if let Some(s) = inst.parametric() {
                            Ok(ResolvedInput::Parametric(s.clone()))
                        } else if let Some(d) = inst.model_digest() {
                            Err(Some(d.to_owned()))
                        } else {
                            Err(None)
                        }
                    }
                };
                match lookup {
                    Ok(parametric) => parametric,
                    Err(Some(d)) => {
                        if let Some(bytes) = locked.file.as_ref().and_then(|f| f.assets.get(&d)) {
                            if bytes.len() > 64 * 1024 * 1024 {
                                drop(locked);
                                return fail(
                                    &plan,
                                    status::REJECTED,
                                    "Model preview input exceeds 64 MiB",
                                );
                            }
                            ResolvedInput::ModelBytes(bytes.clone())
                        } else if is_materials_req
                            && !locked.resolutions().iter().any(|e| {
                                e.digest == d
                                    && e.state.is_degraded()
                                    && e.requirement.blocks_editing()
                            })
                        {
                            // Missing non-blocking model bytes still render as a tintable
                            // placeholder cube in 3D via `materialColors["default"]`.
                            ResolvedInput::PlaceholderBox
                        } else {
                            drop(locked);
                            return fail(&plan, status::REJECTED, "Model bytes are unavailable");
                        }
                    }
                    Err(None) if is_materials_req => ResolvedInput::PlaceholderBox,
                    Err(None) => {
                        drop(locked);
                        return fail(&plan, status::REJECTED, "Model bytes are unavailable");
                    }
                }
            } else if let Some(digest) = digest {
                // Copy a bounded blob while locked, then release the session for
                // interaction while decoding. The call lease still brackets work.
                let locked = plan.lock().unwrap_or_else(|e| e.into_inner());
                let Some(bytes) = locked.file.as_ref().and_then(|f| f.assets.get(digest)) else {
                    drop(locked);
                    return fail(&plan, status::REJECTED, "Model bytes are unavailable");
                };
                if bytes.len() > 64 * 1024 * 1024 {
                    drop(locked);
                    return fail(
                        &plan,
                        status::REJECTED,
                        "Model preview input exceeds 64 MiB",
                    );
                }
                ResolvedInput::ModelBytes(bytes.clone())
            } else {
                return fail(
                    &plan,
                    status::MALFORMED_REQUEST,
                    "Specify `digest`, `instanceId`, or `spec`",
                );
            };
            let result = match input {
                ResolvedInput::PlaceholderBox => {
                    serde_json::to_vec(&vec![domowik_models::appearance::ModelMaterial::new(
                        "default".to_owned(),
                        "Placeholder color".to_owned(),
                        [0.85, 0.85, 0.85, 1.0],
                    )])
                    .map_err(|e| e.to_string())
                }
                ResolvedInput::Parametric(spec) => {
                    if matches!(request, Request::Materials { .. }) {
                        domowik_models::parametric::materials(&spec)
                            .and_then(|p| serde_json::to_vec(&p).map_err(|e| e.to_string()))
                    } else if matches!(request, Request::Size { .. }) {
                        let [w, d, h] = spec.dimensions_mm();
                        let dims = domowik_models::ModelDimensions {
                            dimensions_mm: [w, d, h],
                            physical_units: true,
                            height_ratio: h / w.max(1.0),
                        };
                        serde_json::to_vec(&dims).map_err(|e| e.to_string())
                    } else {
                        let Request::Preview {
                            material_colors, ..
                        } = &request
                        else {
                            unreachable!()
                        };
                        domowik_models::parametric::preview(&spec, material_colors)
                            .and_then(|p| serde_json::to_vec(&p).map_err(|e| e.to_string()))
                    }
                }
                ResolvedInput::ModelBytes(bytes) => {
                    if matches!(request, Request::Materials { .. }) {
                        domowik_models::appearance::materials(&bytes)
                            .and_then(|p| serde_json::to_vec(&p).map_err(|e| e.to_string()))
                    } else if matches!(request, Request::Size { .. }) {
                        domowik_models::dimensions(&bytes)
                            .and_then(|p| serde_json::to_vec(&p).map_err(|e| e.to_string()))
                    } else {
                        let Request::Preview {
                            material_colors, ..
                        } = &request
                        else {
                            unreachable!()
                        };
                        domowik_models::appearance::preview(&bytes, material_colors)
                            .and_then(|p| serde_json::to_vec(&p).map_err(|e| e.to_string()))
                    }
                }
            };
            return match result {
                Ok(bytes) => release(bytes, out),
                Err(e) => fail(&plan, status::REJECTED, e),
            };
        }
        let mut plan = plan.lock().unwrap_or_else(|e| e.into_inner());
        match run(&mut plan, request)
            .and_then(|v| serde_json::to_vec(&v).map_err(|e| e.to_string()))
        {
            Ok(bytes) => release(bytes, out),
            Err(e) => {
                plan.last_error = e;
                status::REJECTED
            }
        }
    })
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn physical_glb(scale: f64) -> Vec<u8> {
        let bin: Vec<u8> = [[0f32, 0., 0.], [2., 0., 0.], [0., 1., 1.]]
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let root = json!({"asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}],
            "bufferViews":[{"buffer":0,"byteLength":bin.len()}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[{"mesh":0,"scale":[scale,scale,scale]}],"scenes":[{"nodes":[0]}],"scene":0});
        let mut text = serde_json::to_vec(&root).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut bytes = b"glTF".to_vec();
        for value in [
            2u32,
            (28 + text.len() + bin.len()) as u32,
            text.len() as u32,
            0x4e4f534a,
        ] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(text);
        bytes.extend((bin.len() as u32).to_le_bytes());
        bytes.extend(0x004e4942u32.to_le_bytes());
        bytes.extend(bin);
        bytes
    }

    #[test]
    fn automatic_sizing_resize_history_and_persistence_are_atomic() {
        let root = std::env::temp_dir().join(format!("domowik-size-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        let mut ids = Vec::new();
        for (name, bytes, footprint, height, source) in [
            (
                "physical.glb",
                physical_glb(1.),
                [2000., 1000.],
                1000.,
                "physical",
            ),
            (
                "proportions.obj",
                b"v 0 0 0\nv 4 2 0\nv 0 0 1\nf 1 2 3\n".to_vec(),
                [1000., 250.],
                500.,
                "proportions",
            ),
            (
                "unknown.zip",
                b"opaque content".to_vec(),
                [1000., 1000.],
                1000.,
                "fallback",
            ),
        ] {
            let file = root.join(name);
            std::fs::write(&file, bytes).unwrap();
            let result = request(
                h,
                json!({"kind":"place", "file":file,
                "levelId":level,"positionMm":[0,0]}),
            )
            .unwrap();
            assert_eq!(result["sizingSource"], source);
            assert_eq!(result["sizingDiagnostic"].is_string(), source == "fallback");
            let id = result["instanceId"].clone();
            let state = request(h, json!({"kind":"list"})).unwrap();
            let instance = state["instances"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == id)
                .unwrap();
            assert_eq!(instance["dimensionsMm"], json!(footprint));
            assert_eq!(instance["heightMm"], height);
            ids.push(id);
        }
        let before = request(h, json!({"kind":"list"})).unwrap();
        let huge = root.join("huge.glb");
        std::fs::write(&huge, physical_glb(1_000_000.)).unwrap();
        assert_eq!(
            request(
                h,
                json!({"kind":"place", "file":huge,
            "levelId":level,"positionMm":[0,0]})
            ),
            Err(status::REJECTED)
        );
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), before);
        let edit = json!({"kind":"set", "instanceId":ids[0], "positionMm":[0,0],
            "dimensionsMm":[3000.,1200.], "heightMm":750., "rotationDeg":0});
        let mut invalid = edit.clone();
        invalid["heightMm"] = json!(-1);
        assert_eq!(request(h, invalid), Err(status::REJECTED));
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), before);
        let after = request(h, edit).unwrap();
        let (plan, lease) = resolve(h).unwrap();
        {
            let mut locked = plan.lock().unwrap();
            locked.session_mut().unwrap().undo().unwrap();
        }
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), before);
        plan.lock().unwrap().session_mut().unwrap().redo().unwrap();
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), after);
        let target = root.join("saved.domo");
        let path = CString::new(target.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { domowik_plan_save(h, path.as_ptr()) }, status::OK);
        drop(lease);
        assert_eq!(domowik_plan_close(h), status::OK);
        let mut reopened = 0;
        assert_eq!(
            unsafe { domowik_plan_open(path.as_ptr(), &mut reopened) },
            status::OK
        );
        assert_eq!(request(reopened, json!({"kind":"list"})).unwrap(), after);
        let digest = after["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == ids[0])
            .unwrap()["digest"]
            .clone();
        let reuse = request(
            reopened,
            json!({"kind":"place", "digest":digest,
            "levelId":level, "positionMm":[5000,0]}),
        )
        .unwrap();
        assert_eq!(reuse["sizingSource"], "physical");
        // Phase 0 invariant: saved packages enumerate furniture model blobs in
        // manifest.asset_root and emit unified identity descriptors.
        let saved_pkg = domowik_container::read_package(&target).unwrap();
        assert_eq!(
            saved_pkg.manifest.asset_root.len(),
            3,
            "all 3 placed models must be registered in manifest.asset_root"
        );
        assert_eq!(
            saved_pkg.manifest.profile,
            domowik_container::Profile::Portable
        );
        for d in saved_pkg.descriptors.values() {
            assert_eq!(d["purpose"], "furniture-model");
            assert_eq!(d["encoding"], "identity");
        }
        assert_eq!(domowik_plan_close(reopened), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn request(handle: u64, value: Value) -> Result<Value, i32> {
        let bytes = serde_json::to_vec(&value).unwrap();
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code =
            unsafe { domowik_plan_assets(handle, bytes.as_ptr(), bytes.len() as u64, &mut out) };
        if code != status::OK {
            return Err(code);
        }
        let result = unsafe {
            serde_json::from_slice(std::slice::from_raw_parts(out.data, out.len as usize)).unwrap()
        };
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        Ok(result)
    }

    fn create() -> (u64, Uuid) {
        let mut handle = 0;
        assert_eq!(
            unsafe { domowik_plan_create_default(&mut handle) },
            status::OK
        );
        let (plan, _lease) = resolve(handle).unwrap();
        let level = plan.lock().unwrap().session().document().levels[0].id;
        (handle, level)
    }

    #[test]
    fn instance_colors_share_source_bytes_but_not_appearance_and_survive_history_and_save() {
        let root = std::env::temp_dir().join(format!("domowik-colors-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("original.obj");
        let bytes = b"v 0 1 0\nv 2 1 0\nv 0 1 2\nv 2 1 2\nusemtl cabinet\nf 1 2 3\nusemtl counter\nf 2 4 3\n";
        std::fs::write(&file, bytes).unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach","directory":root})).unwrap();
        let first = request(
            h,
            json!({"kind":"place","file":file,"levelId":level,"positionMm":[0,0]}),
        )
        .unwrap()["instanceId"]
            .clone();
        let initial = request(h, json!({"kind":"list"})).unwrap();
        let digest = initial["instances"][0]["digest"].clone();
        let second = request(
            h,
            json!({"kind":"place","digest":digest,"levelId":level,"positionMm":[2000,0]}),
        )
        .unwrap()["instanceId"]
            .clone();
        let base_scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        let original_preview = request(h, json!({"kind":"preview","digest":digest})).unwrap();
        let materials = request(h, json!({"kind":"materials","digest":digest})).unwrap();
        assert_eq!(materials[0]["key"], "obj:cabinet");
        let before = state(h)["document_revision"].clone();
        let edit = json!({"kind":"colors","instanceId":first,"materialColors":{"obj:cabinet":"#F2F0E8","obj:counter":"#6B5A48"}});
        request(h, edit.clone()).unwrap();
        let changed = request(h, json!({"kind":"list"})).unwrap();
        let changed_scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        assert_eq!(
            changed_scene["modelDecodes"], base_scene["modelDecodes"],
            "recolor must not decode geometry again"
        );
        let nodes = changed_scene["nodes"].as_array().unwrap();
        let first_node = nodes.iter().find(|n| n["id"] == first).unwrap();
        let second_node = nodes.iter().find(|n| n["id"] == second).unwrap();
        assert_ne!(first_node["mesh"], second_node["mesh"]);
        assert_eq!(second_node["mesh"], digest);
        let mesh = request(h, json!({"kind":"mesh","digest":first_node["mesh"]})).unwrap();
        assert_ne!(
            mesh["vertices"],
            request(h, json!({"kind":"mesh","digest":digest})).unwrap()["vertices"]
        );
        let colored_preview = request(
            h,
            json!({"kind":"preview","digest":digest,"materialColors":edit["materialColors"]}),
        )
        .unwrap();
        assert_ne!(colored_preview["png"], original_preview["png"]);
        assert_eq!(
            request(h, json!({"kind":"preview","digest":digest})).unwrap(),
            original_preview
        );
        let revision = state(h)["document_revision"].clone();
        assert_ne!(revision, before);
        request(h, edit).unwrap();
        assert_eq!(
            state(h)["document_revision"],
            revision,
            "unchanged Apply is not a command"
        );
        assert!(request(
            h,
            json!({"kind":"colors","instanceId":first,"materialColors":{"obj:cabinet":"invalid"}})
        )
        .is_err());
        assert_eq!(state(h)["document_revision"], revision);
        undo(h).unwrap();
        assert_eq!(
            request(h, json!({"kind":"scene","levelIds":[level]})).unwrap()["nodes"],
            base_scene["nodes"]
        );
        redo(h).unwrap();
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), changed);
        let target = root.join("saved.domo");
        let path = CString::new(target.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { domowik_plan_save(h, path.as_ptr()) }, status::OK);
        assert_eq!(domowik_plan_close(h), status::OK);
        let saved = domowik_container::Plan::open(&target).unwrap();
        assert_eq!(saved.assets[digest.as_str().unwrap()], bytes);
        let mut reopened = 0;
        assert_eq!(
            unsafe { domowik_plan_open(path.as_ptr(), &mut reopened) },
            status::OK
        );
        assert_eq!(request(reopened, json!({"kind":"list"})).unwrap(), changed);
        assert_eq!(
            request(reopened, json!({"kind":"scene","levelIds":[level]})).unwrap()["nodes"],
            changed_scene["nodes"]
        );
        assert_eq!(domowik_plan_close(reopened), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn trying_colours_keeps_only_variants_the_document_uses() {
        let model = b"v 0 0 0\nv 1 0 0\nv 1 1 1\nv 0 1 1\nusemtl body\nf 1 2 3\nf 1 3 4\n";
        let (h, level) = create();
        let digest = import(h, "chair.obj", model).unwrap()["digest"].clone();
        let id = request(
            h,
            json!({"kind":"place","digest":digest,"levelId":level,"positionMm":[0,0]}),
        )
        .unwrap()["instanceId"]
            .clone();
        let cached = || {
            let (plan, _lease) = resolve(h).unwrap();
            let plan = plan.lock().unwrap();
            (plan.scene_models.len(), plan.scene_color_variants.len())
        };
        let base = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        for i in 0..20u32 {
            let color = format!("#{:06X}", 0x102030 + i);
            request(
                h,
                json!({"kind":"colors","instanceId":id,"materialColors":{"obj:body":color}}),
            )
            .unwrap();
            request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
            assert_eq!(cached(), (2, 1), "model plus the one palette in use");
        }
        // Undo to an evicted palette recolours again without decoding.
        undo(h).unwrap();
        let scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        assert_eq!(scene["modelDecodes"], base["modelDecodes"]);
        assert_eq!(cached(), (2, 1));
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn library_thumbnails_read_files_or_embedded_bytes_without_import_or_mutation() {
        let root = std::env::temp_dir().join(format!("domowik-thumbnails-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("original.obj");
        let model = b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n";
        std::fs::write(&file, model).unwrap();
        let (h, _) = create();
        let before = state(h);
        let library = request(h, json!({"kind":"list"})).unwrap();
        let preview = request(
            h,
            json!({"kind":"thumbnail","file":file,"sourceDirectory":root}),
        )
        .unwrap();
        assert!(preview["coveredPixels"].as_u64().unwrap() > 0);
        assert_eq!(preview["triangles"], 1);
        assert_eq!(state(h), before);
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), library);
        assert_eq!(std::fs::read(&file).unwrap(), model);

        request(h, json!({"kind":"attach","directory":root})).unwrap();
        let attached_state = state(h);
        assert_eq!(
            request(h, json!({"kind":"thumbnail","file":file})).unwrap(),
            preview
        );
        assert_eq!(state(h), attached_state);
        assert!(request(h, json!({"kind":"list"})).unwrap()["models"]
            .as_array()
            .unwrap()
            .is_empty());

        let digest = import(h, "original.obj", model).unwrap()["digest"].clone();
        std::fs::remove_file(&file).unwrap();
        let before = state(h);
        let library = request(h, json!({"kind":"list"})).unwrap();
        let embedded = request(h, json!({"kind":"thumbnail","digest":digest})).unwrap();
        assert_eq!(embedded, preview);
        assert_eq!(state(h), before);
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), library);
        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn library_thumbnail_refusals_and_symlink_escape_do_not_mutate_the_plan() {
        let root =
            std::env::temp_dir().join(format!("domowik-thumbnail-refusal-{}", Uuid::now_v7()));
        let library = root.join("library");
        std::fs::create_dir_all(&library).unwrap();
        let outside = root.join("outside.obj");
        std::fs::write(&outside, b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let malformed = library.join("broken.obj");
        std::fs::write(&malformed, b"not a model").unwrap();
        let oversized = library.join("oversized.obj");
        std::fs::File::create(&oversized)
            .unwrap()
            .set_len(64 * 1024 * 1024 + 1)
            .unwrap();
        let (h, _) = create();
        let before = state(h);
        for req in [
            json!({"kind":"thumbnail"}),
            json!({"kind":"thumbnail","file":outside,"digest":"sha256:missing","sourceDirectory":library}),
            json!({"kind":"thumbnail","file":outside,"sourceDirectory":library}),
            json!({"kind":"thumbnail","file":outside}),
            json!({"kind":"thumbnail","file":malformed,"sourceDirectory":library}),
            json!({"kind":"thumbnail","file":oversized,"sourceDirectory":library}),
            json!({"kind":"thumbnail","digest":"sha256:missing"}),
        ] {
            assert_eq!(request(h, req), Err(status::REJECTED));
        }
        #[cfg(unix)]
        {
            let link = library.join("escape.obj");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert_eq!(
                request(
                    h,
                    json!({"kind":"thumbnail","file":link,"sourceDirectory":library})
                ),
                Err(status::REJECTED)
            );
        }
        assert_eq!(state(h), before);
        let (plan, _lease) = resolve(h).unwrap();
        assert!(
            plan.lock().unwrap().file.is_none(),
            "Browsing must not create package metadata"
        );
        drop(_lease);
        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn marquee_ids(handle: u64, level: Uuid, a: [f64; 2], b: [f64; 2]) -> Vec<Value> {
        let req =
            serde_json::to_vec(&json!({"levelId":level,"corner1Mm":a,"corner2Mm":b})).unwrap();
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(
            unsafe { domowik_plan_marquee(handle, req.as_ptr(), req.len() as u64, &mut out) },
            status::OK
        );
        let reply: Value = serde_json::from_slice(unsafe {
            std::slice::from_raw_parts(out.data, out.len as usize)
        })
        .unwrap();
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        reply["entityIds"].as_array().unwrap().clone()
    }

    /// Issue 0111: the marquee selects RESOLVED instances, ordered with walls
    /// under the R7.3.2 key, without touching the document or history.
    #[test]
    fn marquee_selects_resolved_instances_ordered_with_walls() {
        let root = std::env::temp_dir().join(format!("domowik-marquee-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("sofa.obj");
        std::fs::write(&file, b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        // Two 600x400 footprints centered at (0,0) and (3000,0), plus a wall
        // whose ideal rectangle spans x ∈ [0,4000], y ∈ [-100,100].
        let first = request(
            h,
            json!({"kind":"place","file":file,"sourceDirectory":root,
            "levelId":level,"positionMm":[0,0],"dimensionsMm":[600,400]}),
        )
        .unwrap()["instanceId"]
            .clone();
        let second = request(
            h,
            json!({"kind":"place","file":file,"sourceDirectory":root,
            "levelId":level,"positionMm":[3000,0],"dimensionsMm":[600,400]}),
        )
        .unwrap()["instanceId"]
            .clone();

        // A wall through both models: built by the shared core edit builder.
        {
            let (plan, _lease) = resolve(h).unwrap();
            let wall = domowik_format::Wall::new(
                level,
                domowik_format::Point::new(0.0, 0.0),
                domowik_format::Point::new(4000.0, 0.0),
                200.0,
                2500.0,
            );
            let operations = domowik_edit::add_wall_operations(
                plan.lock().unwrap().session().document(),
                level,
                wall,
            )
            .unwrap()
            .operations;
            plan.lock()
                .unwrap()
                .session_mut()
                .unwrap()
                .commit(operations)
                .unwrap();
        }

        let (plan, _lease) = resolve(h).unwrap();
        let before = plan.lock().unwrap().session().document().clone();
        let depth = plan.lock().unwrap().session().undo_depth();
        drop(_lease);

        // Over both models and the wall: all three, ordered by min corner.
        let marquee = |a, b| marquee_ids(h, level, a, b);
        let wall_id = before.walls[0].id.to_string();
        let first_id = first.as_str().unwrap().to_string();
        let second_id = second.as_str().unwrap().to_string();
        // R7.3.2's key interleaves classes by position, never appends: the
        // first footprint's min corner (-300, -200) precedes the wall's
        // (0, -100), which precedes the second footprint's (2700, -200).
        assert_eq!(
            marquee([-1000.0, -1000.0], [5000.0, 1000.0]),
            vec![
                serde_json::json!(first_id.clone()),
                serde_json::json!(wall_id.clone()),
                serde_json::json!(second_id)
            ]
        );
        // Clear of both footprints and the wall: nothing.
        assert!(marquee([-4000.0, -4000.0], [-3000.0, -3000.0]).is_empty());
        // Tangent to the first footprint's left face: boundary contact selects.
        assert_eq!(
            marquee([-1000.0, -100.0], [-300.0, 100.0]),
            vec![serde_json::json!(first_id)]
        );

        // Read-only: no document change, no history entry.
        let (plan, _lease) = resolve(h).unwrap();
        assert_eq!(plan.lock().unwrap().session().document(), &before);
        assert_eq!(plan.lock().unwrap().session().undo_depth(), depth);
        drop(_lease);
        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_import_deduplicates_and_survives_source_removal_and_reopen() {
        let root = std::env::temp_dir().join(format!("domowik-library-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("original chair.obj");
        std::fs::write(&file, b"v 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n").unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        let (plan, _lease) = resolve(h).unwrap();
        assert!(plan.lock().unwrap().metadata_dirty);
        assert!(
            plan.lock().unwrap().ensure_file().assets.is_empty(),
            "browsing embeds nothing"
        );
        let place = json!({"kind":"place", "file":file, "levelId":level, "positionMm":[100,200], "dimensionsMm":[600,400]});
        let id = request(h, place.clone()).unwrap()["instanceId"].clone();
        request(h, place).unwrap();
        assert_eq!(plan.lock().unwrap().ensure_file().assets.len(), 1);
        let list = request(h, json!({"kind":"list"})).unwrap();
        let digest = list["models"][0]["digest"].clone();
        let baseline = list["instances"].clone();
        request(h, json!({"kind":"set", "instanceId":id, "positionMm":[1000,2000], "dimensionsMm":[800,500], "rotationDeg":90})).unwrap();
        let edited = request(h, json!({"kind":"list"})).unwrap()["instances"].clone();
        assert_ne!(baseline, edited);
        let changed = edited
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap();
        let corner = changed["cornersMm"][0].as_array().unwrap();
        assert!((corner[0].as_f64().unwrap() - 1250.0).abs() < 1e-9);
        assert!((corner[1].as_f64().unwrap() - 1600.0).abs() < 1e-9);
        let hit = request(
            h,
            json!({"kind":"hit", "levelId":level, "pointMm":[1000,2000], "radiusMm":0}),
        )
        .unwrap();
        assert_eq!(hit[0]["entityId"], id);
        let miss = request(
            h,
            json!({"kind":"hit", "levelId":level, "pointMm":[1400,2000], "radiusMm":0}),
        )
        .unwrap();
        assert!(
            miss.as_array().unwrap().is_empty(),
            "rotation changes interaction extent"
        );
        {
            let mut p = plan.lock().unwrap();
            p.session_mut().unwrap().undo().unwrap();
        }
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap()["instances"],
            baseline
        );
        plan.lock().unwrap().session_mut().unwrap().redo().unwrap();
        request(h, json!({"kind":"delete", "instanceId":id})).unwrap();
        plan.lock().unwrap().session_mut().unwrap().undo().unwrap();
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap()["instances"],
            edited
        );
        let output = root.with_extension("domo");
        let path = CString::new(output.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { domowik_plan_save(h, path.as_ptr()) }, status::OK);
        assert!(!plan.lock().unwrap().metadata_dirty);
        drop(_lease);
        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(&root).unwrap();
        let mut reopened = 0;
        assert_eq!(
            unsafe { domowik_plan_open(path.as_ptr(), &mut reopened) },
            status::OK
        );
        let persisted = request(reopened, json!({"kind":"list"})).unwrap();
        assert_eq!(persisted["instances"], edited);
        assert_eq!(persisted["directories"], list["directories"]);
        request(reopened, json!({"kind":"place", "digest":digest, "levelId":level, "positionMm":[0,0], "dimensionsMm":[600,400]})).unwrap();
        assert_eq!(
            request(reopened, json!({"kind":"list"})).unwrap()["instances"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(domowik_plan_close(reopened), status::OK);
        let (fresh, _) = create();
        assert_eq!(
            request(fresh, json!({"kind":"list"})).unwrap()["directories"],
            json!([])
        );
        assert_eq!(domowik_plan_close(fresh), status::OK);
        std::fs::remove_file(output).unwrap();
    }

    #[test]
    fn failed_placement_preserves_history_content_and_library_metadata() {
        let root = std::env::temp_dir().join(format!("domowik-bad-library-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("model.zip");
        std::fs::write(&file, b"original opaque archive bytes").unwrap();
        let (h, level) = create();
        assert_eq!(
            request(h, json!({"kind":"attach", "directory":root.join("absent")})),
            Err(status::REJECTED)
        );
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        let before = request(h, json!({"kind":"list"})).unwrap();
        let (plan, lease) = resolve(h).unwrap();
        let depth = plan.lock().unwrap().session().undo_depth();
        for (path, dims, id) in [
            (file.clone(), [0, 400], level),
            (root.join("absent.glb"), [600, 400], level),
            (file.clone(), [600, 400], Uuid::now_v7()),
        ] {
            assert_eq!(
                request(
                    h,
                    json!({"kind":"place", "file":path, "levelId":id, "positionMm":[0,0], "dimensionsMm":dims})
                ),
                Err(status::REJECTED)
            );
            assert_eq!(request(h, json!({"kind":"list"})).unwrap(), before);
            assert_eq!(plan.lock().unwrap().session().undo_depth(), depth);
            assert!(plan.lock().unwrap().ensure_file().assets.is_empty());
        }
        drop(lease);
        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_replacement_validates_deduplicates_and_preserves_embedded_models() {
        let root = std::env::temp_dir().join(format!("domowik-library-edit-{}", Uuid::now_v7()));
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir(&new).unwrap();
        let model = old.join("original.glb");
        std::fs::write(&model, b"original model for directory editing").unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":old})).unwrap();
        request(h, json!({"kind":"place", "file":model, "levelId":level, "positionMm":[0,0], "dimensionsMm":[600,400]})).unwrap();
        let before = request(h, json!({"kind":"list"})).unwrap();
        let old_path = before["directories"][0].clone();
        let output = root.join("plan.domo");
        let path = CString::new(output.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { domowik_plan_save(h, path.as_ptr()) }, status::OK);
        let (plan, lease) = resolve(h).unwrap();
        for invalid in [root.join("missing"), model.clone()] {
            assert_eq!(
                request(
                    h,
                    json!({"kind":"replaceDirectory", "previousDirectory":old_path,"directory":invalid})
                ),
                Err(status::REJECTED)
            );
            assert_eq!(request(h, json!({"kind":"list"})).unwrap(), before);
            assert!(!plan.lock().unwrap().metadata_dirty);
        }
        request(
            h,
            json!({"kind":"replaceDirectory", "previousDirectory":old_path,"directory":old}),
        )
        .unwrap();
        assert!(
            !plan.lock().unwrap().metadata_dirty,
            "unchanged path is clean"
        );
        request(
            h,
            json!({"kind":"replaceDirectory", "previousDirectory":old_path,"directory":new}),
        )
        .unwrap();
        let changed = request(h, json!({"kind":"list"})).unwrap();
        assert_eq!(
            changed["directories"],
            json!([std::fs::canonicalize(&new).unwrap()])
        );
        assert_eq!(changed["instances"], before["instances"]);
        assert_eq!(changed["models"], before["models"]);
        assert_eq!(plan.lock().unwrap().ensure_file().assets.len(), 1);
        assert!(plan.lock().unwrap().metadata_dirty);
        // Duplicate destination collapses only the edited library row.
        request(h, json!({"kind":"attach", "directory":old})).unwrap();
        request(
            h,
            json!({"kind":"replaceDirectory", "previousDirectory":old_path,"directory":new}),
        )
        .unwrap();
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), changed);
        assert_eq!(
            request(
                h,
                json!({"kind":"replaceDirectory", "previousDirectory":old_path,"directory":old})
            ),
            Err(status::REJECTED),
            "a stale edit cannot reattach the old row"
        );
        assert_eq!(unsafe { domowik_plan_save(h, path.as_ptr()) }, status::OK);
        drop(lease);
        assert_eq!(domowik_plan_close(h), status::OK);
        let mut reopened = 0;
        assert_eq!(
            unsafe { domowik_plan_open(path.as_ptr(), &mut reopened) },
            status::OK
        );
        assert_eq!(request(reopened, json!({"kind":"list"})).unwrap(), changed);
        assert_eq!(domowik_plan_close(reopened), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn global_library_placement_and_preview_survive_reopen_without_source() {
        let root = std::env::temp_dir().join(format!("domowik-preview-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("original.obj");
        std::fs::write(&file, b"v 0 1 0\nv 2 1 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let (h, level) = create();
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap()["directories"],
            json!([])
        );
        request(h,json!({"kind":"place","file":file,"sourceDirectory":root,"levelId":level,"positionMm":[0,0],"dimensionsMm":[600,400]})).unwrap();
        let before = request(h, json!({"kind":"list"})).unwrap();
        let digest = before["models"][0]["digest"].clone();
        let preview = request(h, json!({"kind":"preview","digest":digest})).unwrap();
        assert_eq!(preview["triangles"], 1);
        assert!(preview["coveredPixels"].as_u64().unwrap() > 10000);
        assert_eq!(preview["png"][0], 137);
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap(),
            before,
            "preview creates no document or metadata mutation"
        );
        let output = root.with_extension("domo");
        let path = CString::new(output.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { domowik_plan_save(h, path.as_ptr()) }, status::OK);
        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(&root).unwrap();
        let mut reopened = 0;
        assert_eq!(
            unsafe { domowik_plan_open(path.as_ptr(), &mut reopened) },
            status::OK
        );
        assert_eq!(
            request(reopened, json!({"kind":"preview","digest":digest})).unwrap(),
            preview
        );
        assert_eq!(domowik_plan_close(reopened), status::OK);
        std::fs::remove_file(output).unwrap();
    }

    #[test]
    fn repeated_3d_scene_reads_share_one_decoded_model_and_preserve_the_plan() {
        let root = std::env::temp_dir().join(format!("domowik-3d-model-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("original.obj");
        std::fs::write(&file, b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let (h, level) = create();
        for x in [0, 1000, 2000] {
            request(h,json!({"kind":"place","file":file,"sourceDirectory":root,"levelId":level,"positionMm":[x,0],"dimensionsMm":[600,400]})).unwrap();
        }
        let before = request(h, json!({"kind":"list"})).unwrap();
        let digest = before["models"][0]["digest"].clone();
        let scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        assert_eq!(scene["modelDecodes"], 1);
        let nodes = scene["nodes"].as_array().unwrap();
        assert_eq!(
            nodes
                .iter()
                .filter(|n| !n["id"].as_str().unwrap_or("").starts_with("shadow:"))
                .count(),
            3
        );
        assert_eq!(
            nodes
                .iter()
                .filter(|n| n["id"].as_str().unwrap_or("").starts_with("shadow:"))
                .count(),
            3
        );
        assert_eq!(scene["requiredModels"], json!([digest]));
        let mesh = request(h, json!({"kind":"mesh","digest":digest})).unwrap();
        assert!(mesh["triangles"].as_u64().unwrap() <= 20000);
        assert_eq!(
            request(h, json!({"kind":"scene","levelIds":[level]})).unwrap()["modelDecodes"],
            1
        );
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), before);
        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pose_preview_is_shared_by_views_but_never_enters_document_or_undo() {
        let (h, level) = create();
        let model = import(h, "tv.obj", b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let placed = request(
            h,
            json!({"kind":"place", "digest":model["digest"],
            "levelId":level,"positionMm":[0,0]}),
        )
        .unwrap();
        let id = placed["instanceId"].clone();
        request(
            h,
            json!({"kind":"set","instanceId":id,"positionMm":[0,0],
            "dimensionsMm":[1200,700],"heightMm":50,"rotationDeg":0}),
        )
        .unwrap();
        let (plan, _lease) = resolve(h).unwrap();
        let before = plan.lock().unwrap().session().document().clone();
        let depth = plan.lock().unwrap().session().undo_depth();
        let original_scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        let pose = json!({"kind":"pose","instanceId":id,"positionMm":[200,300,1500],
            "rotationDeg":[100,10,30],"preview":true});
        let preview = request(h, pose.clone()).unwrap();
        assert_eq!(preview["instances"][0]["pose3d"], json!([1500., 100., 10.]));
        let preview_scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        assert_ne!(
            preview_scene["nodes"][0]["matrix"],
            original_scene["nodes"][0]["matrix"]
        );
        assert_eq!(
            preview_scene["modelDecodes"], 1,
            "pose does not re-decode models"
        );
        assert_eq!(plan.lock().unwrap().session().document(), &before);
        assert_eq!(plan.lock().unwrap().session().undo_depth(), depth);
        request(h, json!({"kind":"clearPosePreview"})).unwrap();
        assert_eq!(
            request(h, json!({"kind":"scene","levelIds":[level]})).unwrap()["nodes"],
            original_scene["nodes"]
        );
        let mut commit = pose;
        commit["preview"] = json!(false);
        request(h, commit).unwrap();
        assert_eq!(plan.lock().unwrap().session().undo_depth(), depth + 1);
        assert_eq!(
            request(h, json!({"kind":"scene","levelIds":[level]})).unwrap()["nodes"],
            preview_scene["nodes"]
        );
        plan.lock().unwrap().session_mut().unwrap().undo().unwrap();
        assert_eq!(plan.lock().unwrap().session().document(), &before);
        plan.lock().unwrap().session_mut().unwrap().redo().unwrap();
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap()["instances"],
            preview["instances"]
        );
        drop(_lease);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn translate_preview_moves_several_models_without_rebuilding_or_committing() {
        let (h, level) = create();
        let model = import(h, "tv.obj", b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let mut ids = Vec::new();
        for x in [0, 2000] {
            let placed = request(
                h,
                json!({"kind":"place","digest":model["digest"],
                "levelId":level,"positionMm":[x,0]}),
            )
            .unwrap();
            let id = placed["instanceId"].clone();
            request(
                h,
                json!({"kind":"set","instanceId":id,"positionMm":[x,0],
                "dimensionsMm":[1200,700],"heightMm":50,"rotationDeg":0}),
            )
            .unwrap();
            ids.push(id);
        }
        let full = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        let token = full["sceneToken"].clone();
        let (plan, lease) = resolve(h).unwrap();
        let before = plan.lock().unwrap().session().document().clone();
        let depth = plan.lock().unwrap().session().undo_depth();
        let builds = plan.lock().unwrap().scene_builds;
        let warm = json!({"kind":"scene","levelIds":[level],"poseOnly":true,"sceneToken":token});

        request(
            h,
            json!({"kind":"translatePreview","instanceIds":ids,"deltaMm":[500,-250]}),
        )
        .unwrap();
        let fast = request(h, warm.clone()).unwrap();
        assert_eq!(fast["instanceOnly"], true);
        assert_eq!(plan.lock().unwrap().scene_builds, builds);
        for i in 0..2 {
            assert_ne!(fast["nodes"][i]["matrix"], full["nodes"][i]["matrix"]);
        }
        assert_eq!(plan.lock().unwrap().session().document(), &before);
        assert_eq!(plan.lock().unwrap().session().undo_depth(), depth);
        // A cold build of the overlay agrees with the warm transform path once
        // each scene's own origin is added back (cold builds recentre).
        let cold = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        let plan_xy = |scene: &Value, i: usize| {
            let m = &scene["nodes"][i]["matrix"];
            let o = &scene["originMm"];
            [
                o[0].as_f64().unwrap() + m[12].as_f64().unwrap() * 1000.,
                o[1].as_f64().unwrap() - m[14].as_f64().unwrap() * 1000.,
            ]
        };
        for i in 0..2 {
            let ([fx, fy], [cx, cy]) = (plan_xy(&fast, i), plan_xy(&cold, i));
            assert!((fx - cx).abs() < 0.01 && (fy - cy).abs() < 0.01);
        }

        for bad in [
            json!({"kind":"translatePreview","instanceIds":["00000000-0000-4000-8000-000000000001"],"deltaMm":[1,1]}),
            json!({"kind":"translatePreview","instanceIds":ids,"deltaMm":[1e300,0]}),
        ] {
            assert!(request(h, bad).is_err());
        }

        request(h, json!({"kind":"clearPosePreview"})).unwrap();
        assert_eq!(
            request(h, json!({"kind":"scene","levelIds":[level]})).unwrap()["nodes"],
            full["nodes"]
        );

        // Committing the same offset shows exactly what the preview showed.
        for (id, x) in ids.iter().zip([500, 2500]) {
            request(
                h,
                json!({"kind":"set","instanceId":id,"positionMm":[x,-250],
                "dimensionsMm":[1200,700],"heightMm":50,"rotationDeg":0}),
            )
            .unwrap();
        }
        assert_eq!(
            request(h, json!({"kind":"scene","levelIds":[level]})).unwrap()["nodes"],
            cold["nodes"]
        );
        drop(lease);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn picking_highlight_and_bounds_query_the_presented_scene_without_rebuilding() {
        let (h, level) = create();
        let wall = Uuid::now_v7();
        execute(
            h,
            json!({"operations":[{"kind":"createEntity","operationId":Uuid::now_v7(),
            "entityId":wall,"entity":{"type":"wall","id":wall,"levelId":level,
            "startMm":[-3000,3000],"endMm":[3000,3000],"thicknessMm":200,"heightMm":2500}}]}),
        )
        .unwrap();
        let model = import(h, "tv.obj", b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let asset = request(
            h,
            json!({"kind":"place","digest":model["digest"],"levelId":level,"positionMm":[0,0]}),
        )
        .unwrap()["instanceId"]
            .clone();
        request(
            h,
            json!({"kind":"set","instanceId":asset,"positionMm":[0,0],
            "dimensionsMm":[1200,700],"heightMm":800,"rotationDeg":0}),
        )
        .unwrap();
        let full = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        // Origin is the content centre: the wall lies at z=-1.5 m, the model at z=+1.5 m.
        assert_eq!(full["originMm"], json!([0.0, 1500.0]));
        let token = full["sceneToken"].as_u64().unwrap();
        let (plan, lease) = resolve(h).unwrap();
        let builds = plan.lock().unwrap().scene_builds;
        // The pose version of the last presented frame, as a presenter tracks it.
        let drawn = std::cell::Cell::new(full["poseVersion"].as_u64().unwrap());
        let pick = |origin: [f64; 3], direction: [f64; 3], ghosted: Value, token: u64| {
            request(
                h,
                json!({"kind":"pick3d","levelIds":[level],"ghostedIds":ghosted,
                "sceneToken":token,"poseVersion":drawn.get(),
                "originM":origin,"direction":direction}),
            )
            .unwrap()
        };
        let present = |token: u64| {
            let warm = request(
                h,
                json!({"kind":"scene","levelIds":[level],"poseOnly":true,"sceneToken":token}),
            )
            .unwrap();
            drawn.set(warm["poseVersion"].as_u64().unwrap());
        };

        let down = pick([0., 10., 1.5], [0., -1., 0.], json!([]), token);
        assert_eq!(down["hit"]["kind"], "asset");
        assert_eq!(down["hit"]["entityId"], asset);
        assert_eq!(down["hit"]["levelId"], json!(level));
        // A ray over the low model reaches the wall's near face.
        let across = pick([0., 1.5, 5.], [0., 0., -1.], json!([]), token);
        assert_eq!(across["hit"]["kind"], "wall");
        assert_eq!(across["hit"]["entityId"], json!(wall));
        assert!((across["hit"]["distanceM"].as_f64().unwrap() - 6.4).abs() < 1e-4);
        assert_eq!(
            pick([20., 1., 5.], [0., 0., -1.], json!([]), token)["hit"],
            Value::Null
        );
        assert_eq!(
            pick([0., 10., 1.5], [0., -1., 0.], json!([]), token + 7),
            json!({"stale": true})
        );

        let bounds = request(
            h,
            json!({"kind":"bounds3d","levelIds":[level],"sceneToken":token,"poseVersion":drawn.get(),"entityIds":[wall]}),
        )
        .unwrap();
        let close = |v: &Value, expected: [f64; 3]| {
            for (k, e) in expected.into_iter().enumerate() {
                assert!(
                    (v[k].as_f64().unwrap() - e).abs() < 1e-4,
                    "{v} vs {expected:?}"
                );
            }
        };
        close(&bounds["bounds"]["lowM"], [-3., 0., -1.6]);
        close(&bounds["bounds"]["highM"], [3., 2.5, -1.4]);

        // Picks and bounds follow the presented preview pose, not the
        // committed one, while the baseline token stays current.
        request(
            h,
            json!({"kind":"translatePreview","instanceIds":[asset],"deltaMm":[2000,0]}),
        )
        .unwrap();
        assert_eq!(
            pick([2., 10., 1.5], [0., -1., 0.], json!([]), token),
            json!({"stale": true}),
            "an overlay the presenter has not drawn yet is not queried"
        );
        present(token);
        assert_eq!(
            pick([0., 10., 1.5], [0., -1., 0.], json!([]), token)["hit"],
            Value::Null
        );
        assert_eq!(
            pick([2., 10., 1.5], [0., -1., 0.], json!([]), token)["hit"]["entityId"],
            asset
        );
        let moved = request(
            h,
            json!({"kind":"bounds3d","levelIds":[level],"sceneToken":token,"poseVersion":drawn.get(),"entityIds":[asset]}),
        )
        .unwrap();
        close(&moved["bounds"]["lowM"], [1.4, 0., 1.15]);
        close(&moved["bounds"]["highM"], [2.6, 0.8, 1.85]);
        request(h, json!({"kind":"clearPosePreview"})).unwrap();
        present(token);
        assert_eq!(
            pick([0., 10., 1.5], [0., -1., 0.], json!([]), token)["hit"]["entityId"],
            asset
        );
        // Picks honour the camera's visible range along the ray.
        let clipped = request(
            h,
            json!({"kind":"pick3d","levelIds":[level],"sceneToken":token,
            "poseVersion":drawn.get(),"rangeM":[0.,5.],
            "originM":[0.,1.5,5.],"direction":[0.,0.,-1.]}),
        )
        .unwrap();
        assert_eq!(
            clipped["hit"],
            Value::Null,
            "the wall at 6.4 m is beyond far"
        );

        // Selection tints through the warm path and never rebuilds or sticks.
        let warm = |selected: Value| {
            request(
                h,
                json!({"kind":"scene","levelIds":[level],"poseOnly":true,
                "sceneToken":token,"selectedIds":selected}),
            )
            .unwrap()
        };
        let color_of = |scene: &Value, id: &str| {
            scene["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["id"].as_str().unwrap().contains(id))
                .unwrap()["color"]
                .clone()
        };
        let tinted = warm(json!([asset]));
        assert_eq!(tinted["instanceOnly"], true);
        let asset_text = asset.as_str().unwrap();
        let wall_text = wall.to_string();
        assert_ne!(color_of(&tinted, asset_text), color_of(&full, asset_text));
        assert_eq!(color_of(&tinted, &wall_text), color_of(&full, &wall_text));
        assert_eq!(warm(json!([]))["nodes"], full["nodes"]);
        assert_eq!(
            warm(json!(["not-an-entity"]))["nodes"],
            full["nodes"],
            "ids that are not entities never refuse the scene"
        );
        assert_eq!(plan.lock().unwrap().scene_builds, builds);
        let cold = request(
            h,
            json!({"kind":"scene","levelIds":[level],"selectedIds":[wall]}),
        )
        .unwrap();
        assert_ne!(color_of(&cold, &wall_text), color_of(&full, &wall_text));
        let cold_token = cold["sceneToken"].as_u64().unwrap();
        assert_eq!(
            pick([0., 1.5, 5.], [0., 0., -1.], json!([]), cold_token)["hit"]["entityId"],
            json!(wall),
            "the cached baseline stays untinted and pickable"
        );

        // Ghosted levels are transparent to picking.
        let ghosted = request(
            h,
            json!({"kind":"scene","levelIds":[level],"ghostedIds":[level]}),
        )
        .unwrap();
        let ghost_token = ghosted["sceneToken"].as_u64().unwrap();
        assert_eq!(
            pick([0., 10., 1.5], [0., -1., 0.], json!([level]), ghost_token)["hit"],
            Value::Null
        );
        drop(lease);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn frame3d_resolves_pose_and_respects_stale_preview_and_room_record() {
        let (h, level) = create();
        let imported = import(
            h,
            "fridge.obj",
            b"v -0.35 0 -0.35\nv 0.35 0 -0.35\nv 0.35 1.8 0.35\nv -0.35 1.8 0.35\nf 1 2 3\nf 1 3 4\n",
        )
        .unwrap();

        // Build an enclosed 4 m x 4 m room with a named RoomRecord and a corner fridge.
        let w1 = Uuid::now_v7();
        let w2 = Uuid::now_v7();
        let w3 = Uuid::now_v7();
        let w4 = Uuid::now_v7();
        let room_rec = Uuid::now_v7();
        let setup = json!({"operations": [
            {"operationId": Uuid::now_v7(), "entityId": w1, "kind": "createEntity",
             "entity": {"type":"wall","id":w1,"levelId":level,"startMm":[0,0],"endMm":[4000,0],"thicknessMm":200,"heightMm":2500}},
            {"operationId": Uuid::now_v7(), "entityId": w2, "kind": "createEntity",
             "entity": {"type":"wall","id":w2,"levelId":level,"startMm":[4000,0],"endMm":[4000,4000],"thicknessMm":200,"heightMm":2500}},
            {"operationId": Uuid::now_v7(), "entityId": w3, "kind": "createEntity",
             "entity": {"type":"wall","id":w3,"levelId":level,"startMm":[4000,4000],"endMm":[0,4000],"thicknessMm":200,"heightMm":2500}},
            {"operationId": Uuid::now_v7(), "entityId": w4, "kind": "createEntity",
             "entity": {"type":"wall","id":w4,"levelId":level,"startMm":[0,4000],"endMm":[0,0],"thicknessMm":200,"heightMm":2500}},
            {"operationId": Uuid::now_v7(), "entityId": room_rec, "kind": "createEntity",
             "entity": {"type":"roomRecord","id":room_rec,"levelId":level,"seedMm":[2000,2000],"name":"Kitchen"}},
        ]});
        let setup_bytes = serde_json::to_vec(&setup).unwrap();
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(
            unsafe {
                crate::domowik_plan_execute(
                    h,
                    setup_bytes.as_ptr(),
                    setup_bytes.len() as u64,
                    &mut out,
                )
            },
            status::OK
        );
        assert_eq!(domowik_buffer_free(out.token), status::OK);

        let placed = request(
            h,
            json!({"kind":"place","digest":imported["digest"],"levelId":level,"positionMm":[700,700],"rotationDeg":0.0}),
        )
        .unwrap();
        let asset = placed["instanceId"].as_str().unwrap().to_string();

        let scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        let token = scene["sceneToken"].as_u64().unwrap();
        let pose_v = scene["poseVersion"].as_u64().unwrap();

        // Stale sceneToken returns {"stale": true}.
        assert_eq!(
            request(
                h,
                json!({"kind":"frame3d","levelIds":[level],"sceneToken":token + 99,"poseVersion":pose_v,"entityIds":[asset],"aspect":1.5})
            )
            .unwrap(),
            json!({"stale": true})
        );

        // Framing the corner fridge resolves an unobstructed interior pose.
        let framed = request(
            h,
            json!({"kind":"frame3d","levelIds":[level],"sceneToken":token,"poseVersion":pose_v,"entityIds":[asset],"aspect":1.5}),
        )
        .unwrap();
        let f = &framed["frame"];
        assert_eq!(f["occluded"], json!(false), "corner fridge frame: {framed}");
        assert!(f["visibleProbes"].as_u64().unwrap() >= 3);
        assert_eq!(f["totalProbes"], json!(5));
        assert!(f["distanceM"].as_f64().unwrap() > 0.5);

        // Framing the named RoomRecord resolves an unobstructed dollhouse room pose.
        let room_frame = request(
            h,
            json!({"kind":"frame3d","levelIds":[level],"sceneToken":token,"poseVersion":pose_v,"entityIds":[room_rec],"aspect":1.5}),
        )
        .unwrap();
        assert_eq!(
            room_frame["frame"]["occluded"],
            json!(false),
            "room frame: {room_frame}"
        );
        assert!(room_frame["frame"]["extentM"].as_f64().unwrap() > 2.0);

        // Framing an unknown entity returns {"frame": null}.
        let missing = request(
            h,
            json!({"kind":"frame3d","levelIds":[level],"sceneToken":token,"poseVersion":pose_v,"entityIds":[Uuid::now_v7()],"aspect":1.0}),
        )
        .unwrap();
        assert_eq!(missing["frame"], Value::Null);

        // Framing follows presented pose previews and reports stale before present.
        let before_x = f["targetM"][0].as_f64().unwrap();
        request(
            h,
            json!({"kind":"translatePreview","instanceIds":[asset],"deltaMm":[1000,0]}),
        )
        .unwrap();
        assert_eq!(
            request(
                h,
                json!({"kind":"frame3d","levelIds":[level],"sceneToken":token,"poseVersion":pose_v,"entityIds":[asset],"aspect":1.5})
            )
            .unwrap(),
            json!({"stale": true})
        );
        let warm = request(
            h,
            json!({"kind":"scene","levelIds":[level],"poseOnly":true,"sceneToken":token}),
        )
        .unwrap();
        let next_pose_v = warm["poseVersion"].as_u64().unwrap();
        let moved = request(
            h,
            json!({"kind":"frame3d","levelIds":[level],"sceneToken":token,"poseVersion":next_pose_v,"entityIds":[asset],"aspect":1.5}),
        )
        .unwrap();
        let after_x = moved["frame"]["targetM"][0].as_f64().unwrap();
        assert!(
            ((after_x - before_x) - 1.0).abs() < 1e-3,
            "expected +1.0 m preview shift: before={before_x}, after={after_x}"
        );

        // Framing a RoomRecord whose level is NOT in levelIds must return {"frame": null}.
        let hidden_level = Uuid::now_v7();
        let hidden_wall = Uuid::now_v7();
        let hidden_setup = json!({"operations": [
            {"operationId": Uuid::now_v7(), "entityId": hidden_level, "kind": "createEntity",
             "entity": {"type":"level","id":hidden_level,"name":"Upper","elevationMm":2700,"floorThicknessMm":200,"defaultWallHeightMm":2500,"defaultCeilingHeightMm":2500}},
            {"operationId": Uuid::now_v7(), "entityId": hidden_wall, "kind": "createEntity",
             "entity": {"type":"wall","id":hidden_wall,"levelId":hidden_level,"startMm":[0,0],"endMm":[3000,0],"thicknessMm":200,"heightMm":2500}},
        ]});
        let hidden_bytes = serde_json::to_vec(&hidden_setup).unwrap();
        let mut hidden_out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(
            unsafe {
                crate::domowik_plan_execute(
                    h,
                    hidden_bytes.as_ptr(),
                    hidden_bytes.len() as u64,
                    &mut hidden_out,
                )
            },
            status::OK
        );
        assert_eq!(domowik_buffer_free(hidden_out.token), status::OK);
        let upper_only_scene =
            request(h, json!({"kind":"scene","levelIds":[hidden_level]})).unwrap();
        let hidden_room_frame = request(
            h,
            json!({
                "kind":"frame3d",
                "levelIds":[hidden_level],
                "sceneToken":upper_only_scene["sceneToken"],
                "poseVersion":upper_only_scene["poseVersion"],
                "entityIds":[room_rec],
                "aspect":1.5
            }),
        )
        .unwrap();
        assert_eq!(
            hidden_room_frame["frame"],
            Value::Null,
            "room on hidden floor must not return a 3D framing pose: {hidden_room_frame}"
        );

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn warm_pose_updates_send_no_vertices_and_do_not_rebuild_scene_geometry() {
        let (h, level) = create();
        let imported = import(h, "tv.obj", b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let placed = request(
            h,
            json!({"kind":"place","digest":imported["digest"],
            "levelId":level,"positionMm":[0,0]}),
        )
        .unwrap();
        let id = placed["instanceId"].clone();
        let full = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        let token = full["sceneToken"].clone();
        let (plan, lease) = resolve(h).unwrap();
        let before = plan.lock().unwrap().session().document().clone();
        let depth = plan.lock().unwrap().session().undo_depth();
        let full_builds = plan.lock().unwrap().scene_builds;
        for angle in [10., 30., 70., 100.] {
            request(
                h,
                json!({"kind":"pose","instanceId":id,"positionMm":[0,0,1500],
                "rotationDeg":[angle,10,30],"preview":true}),
            )
            .unwrap();
            let fast = request(
                h,
                json!({"kind":"scene","levelIds":[level],
                "poseOnly":true,"sceneToken":token}),
            )
            .unwrap();
            assert_eq!(fast["instanceOnly"], true);
            assert!(fast["meshes"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.as_array().unwrap().is_empty()));
            assert!(fast["requiredModels"].as_array().unwrap().is_empty());
            assert_ne!(fast["nodes"], full["nodes"]);
            assert_eq!(plan.lock().unwrap().scene_builds, full_builds);
        }
        let frame = scene_frame_of(
            h,
            json!({"levelIds":[level],"poseOnly":true,"sceneToken":token}),
        )
        .unwrap();
        assert_eq!(frame.header.extra["instanceOnly"], true);
        assert_eq!(frame.instances.len(), 2); // placed asset + its planar contact shadow
        assert!(
            frame.meshes.iter().all(|(_, vertices)| vertices.is_empty()),
            "binary transport contains names, never model vertices"
        );
        assert_eq!(plan.lock().unwrap().session().document(), &before);
        assert_eq!(plan.lock().unwrap().session().undo_depth(), depth);
        request(h, json!({"kind":"clearPosePreview"})).unwrap();
        let cancelled = request(
            h,
            json!({"kind":"scene","levelIds":[level],
            "poseOnly":true,"sceneToken":token}),
        )
        .unwrap();
        assert_eq!(cancelled["nodes"], full["nodes"]);
        // Stale renderer baseline tokens and visibility changes force a full
        // frame, so resident buffers never get used with another origin/layout.
        let fallback = request(
            h,
            json!({"kind":"scene","levelIds":[level],
            "poseOnly":true,"sceneToken":0}),
        )
        .unwrap();
        assert_eq!(fallback["instanceOnly"], false);
        assert_ne!(fallback["sceneToken"], token);
        assert_eq!(plan.lock().unwrap().scene_builds, full_builds + 1);
        let ghosted = request(
            h,
            json!({"kind":"scene","levelIds":[level],"ghostedIds":[level],
            "poseOnly":true,"sceneToken":fallback["sceneToken"]}),
        )
        .unwrap();
        assert_eq!(ghosted["instanceOnly"], false);
        // Commit changes the document revision: a previously valid token must
        // no longer authorize instance-only data.
        request(
            h,
            json!({"kind":"pose","instanceId":id,"positionMm":[200,300,1500],
            "rotationDeg":[100,10,30]}),
        )
        .unwrap();
        let committed = scene_frame_of(
            h,
            json!({"levelIds":[level],"ghostedIds":[level],
            "poseOnly":true,"sceneToken":ghosted["sceneToken"]}),
        )
        .unwrap();
        assert_eq!(committed.header.extra["instanceOnly"], false);
        assert!(committed
            .meshes
            .iter()
            .any(|(_, vertices)| !vertices.is_empty()));
        drop(lease);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    fn import(handle: u64, name: &str, bytes: &[u8]) -> Result<Value, i32> {
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code = unsafe {
            domowik_plan_import_model(
                handle,
                name.as_ptr(),
                name.len() as u64,
                bytes.as_ptr(),
                bytes.len() as u64,
                &mut out,
            )
        };
        if code != status::OK {
            return Err(code);
        }
        let result = unsafe {
            serde_json::from_slice(std::slice::from_raw_parts(out.data, out.len as usize)).unwrap()
        };
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        Ok(result)
    }

    fn scene_frame_of(handle: u64, request: Value) -> Result<domowik_scene_wire::Frame, i32> {
        let bytes = serde_json::to_vec(&request).unwrap();
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code = unsafe {
            domowik_plan_scene_frame(handle, bytes.as_ptr(), bytes.len() as u64, &mut out)
        };
        if code != status::OK {
            return Err(code);
        }
        let frame = domowik_scene_wire::decode(unsafe {
            std::slice::from_raw_parts(out.data, out.len as usize)
        })
        .unwrap();
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        Ok(frame)
    }

    #[test]
    fn an_uploaded_model_joins_the_library_and_places_by_digest() {
        let model = b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n";
        let (h, level) = create();
        let state = |h| {
            let (plan, _lease) = resolve(h).unwrap();
            let plan = plan.lock().unwrap();
            (
                plan.session().is_dirty() || plan.metadata_dirty,
                plan.session().undo_depth(),
            )
        };
        let imported = import(h, "Chair.OBJ", model).unwrap();
        assert_eq!(imported["name"], "Chair");
        assert_eq!(imported["digest"], domowik_container::digest_of(model));
        assert_eq!(state(h), (true, 0), "an embed is unsaved but not undoable");
        let library = request(h, json!({"kind":"list"})).unwrap();
        assert_eq!(library["models"].as_array().unwrap().len(), 1);
        assert_eq!(library["models"][0]["source"], "uploaded file Chair.OBJ");
        // Identical bytes under another name keep the first descriptor.
        assert_eq!(import(h, "copy.obj", model).unwrap()["name"], "Chair");
        assert_eq!(request(h, json!({"kind":"list"})).unwrap(), library);
        let placed = request(
            h,
            json!({"kind":"place","digest":imported["digest"],
            "levelId":level,"positionMm":[0,0]}),
        )
        .unwrap();
        assert_eq!(placed["sizingSource"], "proportions");
        assert_eq!(state(h).1, 1);
        // Refusals: no extension, an unsupported one, no bytes.
        for (name, bytes) in [
            ("chair", &model[..]),
            ("chair.fbx", &model[..]),
            ("chair.obj", &b""[..]),
        ] {
            assert_eq!(import(h, name, bytes), Err(status::REJECTED), "{name}");
        }
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap()["models"],
            library["models"]
        );
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn usd_models_import_place_and_mesh_with_physical_units() {
        let model = br#"#usda 1.0
(
metersPerUnit = 1
)
def Mesh "Lamp" {
    int[] faceVertexCounts = [3, 3]
    int[] faceVertexIndices = [0, 1, 2, 0, 2, 3]
    point3f[] points = [(0, 0, 0), (0.5, 0, 0), (0.5, 2, 0.25), (0, 2, 0.25)]
}
"#;
        let (h, level) = create();
        let imported = import(h, "Lamp.usda", model).unwrap();
        assert_eq!(imported["name"], "Lamp");
        let placed = request(
            h,
            json!({"kind":"place","digest":imported["digest"],"levelId":level,"positionMm":[0,0]}),
        )
        .unwrap();
        let listed = request(h, json!({"kind":"list"})).unwrap();
        let instance = &listed["instances"][0];
        assert_eq!(instance["dimensionsMm"], json!([500.0, 250.0]), "{placed}");
        let digest = imported["digest"].as_str().unwrap();
        let frame = scene_frame_of(h, json!({"levelIds":[level]})).unwrap();
        assert!(
            frame
                .meshes
                .iter()
                .any(|(k, v)| k == digest && !v.is_empty()),
            "USD passes the media gate"
        );
        let mesh = request(h, json!({"kind":"mesh","digest":digest})).unwrap();
        assert_eq!(mesh["sourceTriangles"], 2);
        assert!(import(h, "Lamp.fbx", model).is_err());
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn embedded_textures_cross_json_and_scene_frames_and_warm_updates_reuse_them() {
        let (j, bin) = crate::texture_fixture::fixture(image::ImageFormat::WebP, true);
        let bytes = crate::texture_fixture::pack(&j, &bin);
        let (h, level) = create();
        let imported = import(h, "quadrants.glb", &bytes).unwrap();
        let placed = request(
            h,
            json!({"kind":"place","digest":imported["digest"],"levelId":level,"positionMm":[0,0]}),
        )
        .unwrap();
        let before = state(h);
        let frame = scene_frame_of(h, json!({"levelIds":[level]})).unwrap();
        let digest = imported["digest"].as_str().unwrap();
        let texture = &frame.textures[digest];
        assert_eq!((texture.width, texture.height, texture.layers), (8, 8, 1));
        assert_eq!(texture.rgba.len(), 256);
        let mesh = request(h, json!({"kind":"mesh","digest":digest})).unwrap();
        assert_eq!(mesh["texture"]["rgba"].as_array().unwrap().len(), 256);
        assert_eq!(
            mesh["texture"]["coordinates"].as_array().unwrap().len(),
            texture.coordinates.len()
        );
        request(h, json!({"kind":"pose","instanceId":placed["instanceId"],"positionMm":[10,20,0],"rotationDeg":[0,0,30],"preview":true})).unwrap();
        let warm = scene_frame_of(h, json!({"levelIds":[level],"poseOnly":true,"sceneToken":frame.header.extra["sceneToken"]})).unwrap();
        assert_eq!(warm.header.extra["instanceOnly"], true);
        assert!(warm.textures.is_empty());
        assert!(warm.materials.is_empty());
        assert_eq!(
            warm.header.extra["modelDecodes"],
            frame.header.extra["modelDecodes"]
        );
        assert_eq!(state(h)["document_revision"], before["document_revision"]);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn gltf_pbr_materials_cross_dsw3_scene_frames_and_linux_mesh_json() {
        let positions: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let indices: Vec<u8> = [0u32, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut bin = Vec::new();
        bin.extend_from_slice(&positions);
        let idx_offset = bin.len();
        bin.extend_from_slice(&indices);
        bin.resize(bin.len().next_multiple_of(4), 0);
        let j = json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": positions.len()},
                {"buffer": 0, "byteOffset": idx_offset, "byteLength": indices.len()}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "type": "VEC3", "count": 3},
                {"bufferView": 1, "componentType": 5125, "type": "SCALAR", "count": 3}
            ],
            "materials": [{
                "name": "ChromeLamp",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.9, 0.9, 0.92, 1.0],
                    "metallicFactor": 0.96,
                    "roughnessFactor": 0.13
                },
                "emissiveFactor": [0.2, 0.4, 0.6]
            }],
            "meshes": [{"primitives": [{"material": 0, "attributes": {"POSITION": 0}, "indices": 1}]}],
            "nodes": [{"mesh": 0}],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        });
        let bytes = crate::texture_fixture::pack(&j, &bin);
        let (h, level) = create();
        let imported = import(h, "chrome.glb", &bytes).unwrap();
        let placed = request(
            h,
            json!({"kind":"place","digest":imported["digest"],"levelId":level,"positionMm":[0,0]}),
        )
        .unwrap();
        let digest = imported["digest"].as_str().unwrap();

        // Untextured PBR model emits DSW3 with packed material bytes and no textures.
        let req_bytes = serde_json::to_vec(&json!({"levelIds":[level]})).unwrap();
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code = unsafe {
            domowik_plan_scene_frame(h, req_bytes.as_ptr(), req_bytes.len() as u64, &mut out)
        };
        assert_eq!(code, status::OK);
        let raw_frame = unsafe { std::slice::from_raw_parts(out.data, out.len as usize) }.to_vec();
        domowik_buffer_free(out.token);
        assert_eq!(&raw_frame[..4], &domowik_scene_wire::MATERIAL_MAGIC);
        let frame = domowik_scene_wire::decode(&raw_frame).unwrap();
        assert!(frame.textures.is_empty());
        let expected_vert = [245u8, 33, 0, 1, 51, 102, 153, 0];
        let expected_stream = expected_vert.repeat(3);
        assert_eq!(frame.materials[digest], expected_stream);

        // Linux mesh JSON exposes materialBytes matching the DSW3 payload.
        let mesh = request(h, json!({"kind":"mesh","digest":digest})).unwrap();
        let json_mat: Vec<u8> = mesh["materialBytes"]
            .as_array()
            .expect("materialBytes present")
            .iter()
            .map(|v| v.as_u64().unwrap() as u8)
            .collect();
        assert_eq!(json_mat, expected_stream);

        // Warm pose update reuses resident GPU meshes and omits materials.
        request(
            h,
            json!({"kind":"pose","instanceId":placed["instanceId"],"positionMm":[50,0,0],"rotationDeg":[0,0,30],"preview":true}),
        )
        .unwrap();
        let warm = scene_frame_of(
            h,
            json!({"levelIds":[level],"poseOnly":true,"sceneToken":frame.header.extra["sceneToken"]}),
        )
        .unwrap();
        assert_eq!(warm.header.extra["instanceOnly"], true);
        assert!(warm.materials.is_empty());
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn an_import_path_is_retained_as_asset_source_provenance() {
        let model = b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n";
        let (h, _) = create();
        let path = "/assets/furniture/living room/chair.obj";
        assert_eq!(import(h, path, model).unwrap()["name"], "chair");
        let library = request(h, json!({"kind":"list"})).unwrap();
        assert_eq!(library["models"][0]["source"], path);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn an_import_path_too_long_for_provenance_is_refused_without_mutation() {
        let model = b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n";
        let (h, _) = create();
        let before = state(h);
        let path = format!("{}/chair.obj", "a".repeat(MAX_PROVENANCE_TEXT_BYTES));
        assert_eq!(import(h, &path, model), Err(status::REJECTED));
        assert!(request(h, json!({"kind":"list"})).unwrap()["models"]
            .as_array()
            .unwrap()
            .is_empty());
        let after = state(h);
        assert_eq!(after["document_revision"], before["document_revision"]);
        assert_eq!(after["asset_revision"], before["asset_revision"]);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    fn state(handle: u64) -> Value {
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(unsafe { domowik_plan_state(handle, &mut out) }, status::OK);
        let value = serde_json::from_slice(unsafe {
            std::slice::from_raw_parts(out.data, out.len as usize)
        })
        .unwrap();
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        value
    }

    fn hit_classes(handle: u64, request: &Value) -> Vec<String> {
        let bytes = serde_json::to_vec(request).unwrap();
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code = unsafe {
            crate::domowik_plan_hit_test(handle, bytes.as_ptr(), bytes.len() as u64, &mut out)
        };
        assert_eq!(code, status::OK);
        let hits: Vec<Value> = serde_json::from_slice(unsafe {
            std::slice::from_raw_parts(out.data, out.len as usize)
        })
        .unwrap();
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        hits.iter()
            .map(|h| h["class"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn uploading_a_missing_model_refreshes_every_cache_keyed_on_it() {
        // A portable plan with one 4 m model, then the same plan without the
        // model's bytes: a valid thin package whose instance is a placeholder.
        let model = b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n";
        let (h, level) = create();
        let digest = import(h, "chair.obj", model).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        request(
            h,
            json!({"kind":"place","digest":digest,"levelId":level,
            "positionMm":[2000,0],"dimensionsMm":[4000,4000]}),
        )
        .unwrap();
        let bytes = {
            let (plan, _lease) = resolve(h).unwrap();
            let mut plan = plan.lock().unwrap();
            plan.ensure_file().encode().unwrap()
        };
        assert_eq!(domowik_plan_close(h), status::OK);
        let mut package =
            domowik_container::read_package_bytes("plan", &bytes, &Default::default()).unwrap();
        assert!(package.assets.remove(&digest).is_some());
        let thin = domowik_container::encode_package(&package).unwrap();
        let mut h = 0u64;
        assert_eq!(
            unsafe { crate::domowik_plan_open_bytes(thin.as_ptr(), thin.len() as u64, &mut h) },
            status::OK
        );

        // Warm the hit index, footprint index and resolutions on the
        // placeholder, as an editor that has drawn the plan has.
        let point = json!({"levelId":level,"pointMm":[2000,0],"radiusMm":0});
        let footprint = json!({"kind":"hit","levelId":level,"pointMm":[2000,0],"radiusMm":0});
        assert_eq!(hit_classes(h, &point), ["placeholder-box"]);
        assert_eq!(request(h, footprint.clone()).unwrap(), json!([]));
        let selected_missing = marquee_ids(h, level, [-1000., -3000.], [5000., 3000.]);
        assert_eq!(
            selected_missing.len(),
            1,
            "degraded instance appears only as a placeholder"
        );
        let before = state(h);

        import(h, "chair.obj", model).unwrap();
        let after = state(h);
        assert_eq!(after["document_revision"], before["document_revision"]);
        assert_eq!(
            after["asset_revision"].as_u64().unwrap(),
            before["asset_revision"].as_u64().unwrap() + 1,
            "restored bytes are a content change the editor must see"
        );
        assert!(hit_classes(h, &point).is_empty(), "the placeholder is gone");
        let hits = request(h, footprint.clone()).unwrap();
        assert_eq!(hits[0]["class"], "asset-footprint");
        assert_eq!(
            marquee_ids(h, level, [-1000., -3000.], [5000., 3000.]),
            selected_missing,
            "restoring bytes replaces placeholder candidacy; it never duplicates the instance"
        );

        // Bytes the plan already holds change nothing.
        import(h, "again.obj", model).unwrap();
        assert_eq!(state(h)["asset_revision"], after["asset_revision"]);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn the_scene_frame_carries_the_derived_scene_and_decoded_models() {
        let model = b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n";
        let (h, level) = create();
        let digest = import(h, "table.obj", model).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        for x in [0, 1500] {
            request(
                h,
                json!({"kind":"place","digest":digest,"levelId":level,"positionMm":[x,0]}),
            )
            .unwrap();
        }
        let json_scene = request(h, json!({"kind":"scene","levelIds":[level]})).unwrap();
        let frame = scene_frame_of(h, json!({"levelIds":[level]})).unwrap();
        assert_eq!(
            frame.instances.len(),
            json_scene["nodes"].as_array().unwrap().len()
        );
        assert_eq!(
            frame.header.radius as f64,
            json_scene["radius"].as_f64().unwrap()
        );
        assert_eq!(frame.header.extra["modelDecodes"], 1);
        let keys: Vec<&str> = frame.meshes.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&digest.as_str()));
        let model_index = keys.iter().position(|k| *k == digest).unwrap() as u32;
        assert_eq!(
            frame
                .instances
                .iter()
                .filter(|i| i.mesh == model_index)
                .count(),
            2
        );
        assert_eq!(
            scene_frame_of(h, json!({"levelIds":[level],"bogus":1})).unwrap_err(),
            status::MALFORMED_REQUEST
        );
        assert_eq!(
            scene_frame_of(0, json!({"levelIds":[]})).unwrap_err(),
            status::UNKNOWN_HANDLE
        );
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn read_is_bounded_and_rejects_empty_models() {
        let path = std::env::temp_dir().join(format!("domowik-model-{}.glb", Uuid::now_v7()));
        std::fs::write(&path, b"original inert model bytes").unwrap();
        assert!(read_model(&path, 4).is_err());
        assert_eq!(
            read_model(&path, 100).unwrap(),
            b"original inert model bytes"
        );
        std::fs::write(&path, []).unwrap();
        assert!(read_model(&path, 100).is_err());
        std::fs::remove_file(path).unwrap();
    }

    /// Raw operations through `domowik_plan_execute`, for state the asset
    /// requests do not create themselves (a second level, a dangling digest).
    fn execute(handle: u64, value: Value) -> Result<Value, i32> {
        let bytes = serde_json::to_vec(&value).unwrap();
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code =
            unsafe { domowik_plan_execute(handle, bytes.as_ptr(), bytes.len() as u64, &mut out) };
        if code != status::OK {
            return Err(code);
        }
        let result = unsafe {
            serde_json::from_slice(std::slice::from_raw_parts(out.data, out.len as usize)).unwrap()
        };
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        Ok(result)
    }

    fn undo(handle: u64) -> Result<Value, i32> {
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code = unsafe { domowik_plan_undo(handle, &mut out) };
        if code != status::OK {
            return Err(code);
        }
        let result = unsafe {
            serde_json::from_slice(std::slice::from_raw_parts(out.data, out.len as usize)).unwrap()
        };
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        Ok(result)
    }

    fn redo(handle: u64) -> Result<Value, i32> {
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        let code = unsafe { domowik_plan_redo(handle, &mut out) };
        if code != status::OK {
            return Err(code);
        }
        let result = unsafe {
            serde_json::from_slice(std::slice::from_raw_parts(out.data, out.len as usize)).unwrap()
        };
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        Ok(result)
    }

    fn add_level(handle: u64, level: Uuid) {
        execute(
            handle,
            json!({"operations":[{
                "operationId": Uuid::now_v7(), "entityId": level,
                "kind": "createEntity",
                "entity": {"type": "level", "id": level, "name": "Level 2",
                    "elevationMm": 3000.0, "floorThicknessMm": 200.0,
                    "defaultWallHeightMm": 2500.0, "defaultCeilingHeightMm": 2500.0}}]}),
        )
        .unwrap();
    }

    fn instance(list: &Value, id: &str) -> Value {
        list["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap_or_else(|| panic!("instance {id} missing from {list}"))
            .clone()
    }

    #[test]
    fn copy_and_paste_recreate_a_posed_model_on_another_level() {
        let root = std::env::temp_dir().join(format!("domowik-clipboard-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("sofa.glb");
        std::fs::write(&file, physical_glb(1.)).unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        let second = Uuid::now_v7();
        add_level(h, second);

        let placed = request(
            h,
            json!({"kind":"place", "file":file, "levelId":level,
                "positionMm":[100.0,200.0]}),
        )
        .unwrap();
        let id = placed["instanceId"].as_str().unwrap().to_string();
        request(
            h,
            json!({"kind":"set", "instanceId":id, "positionMm":[100.0,200.0],
                "dimensionsMm":[2000.0,800.0], "rotationDeg":90.0, "heightMm":600.0}),
        )
        .unwrap();
        request(
            h,
            json!({"kind":"pose", "instanceId":id, "positionMm":[100.0,200.0,1500.0],
                "rotationDeg":[100.0,10.0,30.0]}),
        )
        .unwrap();

        let copied = request(
            h,
            json!({"kind":"copy", "instanceIds":[id], "referenceId":id}),
        )
        .unwrap();
        assert_eq!(copied["clipboardCount"], 1);

        let pasted = request(
            h,
            json!({"kind":"paste", "levelId":second, "positionMm":[7000.0,8000.0]}),
        )
        .unwrap();
        let new_id = pasted["instanceId"].as_str().unwrap().to_string();
        assert_ne!(new_id, id, "paste mints a fresh identity");
        assert_eq!(pasted["clipboardCount"], 1, "paste keeps the clipboard");

        let original = instance(&pasted, &id);
        let copy = instance(&pasted, &new_id);
        assert_eq!(copy["levelId"], second.to_string());
        assert_eq!(copy["digest"], original["digest"]);
        assert_eq!(copy["name"], original["name"]);
        assert_eq!(copy["dimensionsMm"], original["dimensionsMm"]);
        assert_eq!(copy["heightMm"], original["heightMm"]);
        assert_eq!(copy["rotationDeg"], original["rotationDeg"]);
        assert_eq!(copy["pose3d"], original["pose3d"]);
        assert_eq!(copy["scaleUniform"], original["scaleUniform"]);
        assert_eq!(copy["positionMm"], json!([7000.0, 8000.0]));

        // The paste is one undoable batch; the clipboard is view state and
        // survives both directions of history.
        undo(h).unwrap();
        let after_undo = request(h, json!({"kind":"list"})).unwrap();
        assert_eq!(after_undo["instances"].as_array().unwrap().len(), 1);
        assert_eq!(after_undo["clipboardCount"], 1);
        redo(h).unwrap();
        let after_redo = request(h, json!({"kind":"list"})).unwrap();
        assert_eq!(after_redo["instances"].as_array().unwrap().len(), 2);

        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cut_is_one_undoable_batch_and_keeps_relative_arrangement() {
        let root = std::env::temp_dir().join(format!("domowik-cut-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("chair.obj");
        std::fs::write(&file, b"v 0 0 0\nv 2 0 0\nv 0 1 2\nf 1 2 3\n").unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        let second = Uuid::now_v7();
        add_level(h, second);

        let first = request(
            h,
            json!({"kind":"place", "file":file, "levelId":level,
                "positionMm":[1000.0,1000.0]}),
        )
        .unwrap()["instanceId"]
            .as_str()
            .unwrap()
            .to_string();
        let second_id = request(
            h,
            json!({"kind":"place", "file":file, "levelId":level,
                "positionMm":[2500.0,1000.0]}),
        )
        .unwrap()["instanceId"]
            .as_str()
            .unwrap()
            .to_string();

        request(
            h,
            json!({"kind":"cut", "instanceIds":[first, second_id],
                "referenceId":second_id}),
        )
        .unwrap();
        let cut_state = request(h, json!({"kind":"list"})).unwrap();
        assert!(cut_state["instances"].as_array().unwrap().is_empty());
        assert_eq!(cut_state["clipboardCount"], 2);

        // ONE undo restores both instances: the cut was a single batch.
        undo(h).unwrap();
        let restored = request(h, json!({"kind":"list"})).unwrap();
        assert_eq!(restored["instances"].as_array().unwrap().len(), 2);

        // Cut again, then paste the pair onto the other level: the anchor
        // (the second chair) lands at the pointer and the first keeps its
        // 1500 mm offset to the left.
        request(
            h,
            json!({"kind":"cut", "instanceIds":[first, second_id],
                "referenceId":second_id}),
        )
        .unwrap();
        let pasted = request(
            h,
            json!({"kind":"paste", "levelId":second, "positionMm":[5000.0,6000.0]}),
        )
        .unwrap();
        let anchor = pasted["instanceId"].as_str().unwrap();
        assert_eq!(
            instance(&pasted, anchor)["positionMm"],
            json!([5000.0, 6000.0])
        );
        let others: Vec<[f64; 2]> = pasted["instances"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["id"] != json!(anchor) && a["levelId"] == second.to_string())
            .map(|a| serde_json::from_value(a["positionMm"].clone()).unwrap())
            .collect();
        assert_eq!(others, vec![[3500.0, 6000.0]]);

        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copy_cut_and_paste_validate_their_targets_without_mutation() {
        let root = std::env::temp_dir().join(format!("domowik-clip-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("sofa.glb");
        std::fs::write(&file, physical_glb(1.)).unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        let id = request(
            h,
            json!({"kind":"place", "file":file, "levelId":level,
                "positionMm":[0.0,0.0]}),
        )
        .unwrap()["instanceId"]
            .as_str()
            .unwrap()
            .to_string();

        // Empty, unknown and anchor-less requests refuse whole; the clipboard
        // stays empty and the instance set is untouched.
        for bad in [
            json!({"kind":"copy", "instanceIds":[], "referenceId":id}),
            json!({"kind":"copy", "instanceIds":[Uuid::now_v7()], "referenceId":id}),
            json!({"kind":"copy", "instanceIds":[id], "referenceId":Uuid::now_v7()}),
            json!({"kind":"cut", "instanceIds":[id], "referenceId":Uuid::now_v7()}),
            json!({"kind":"paste", "levelId":level, "positionMm":[0.0,0.0]}),
        ] {
            let before = request(h, json!({"kind":"list"})).unwrap();
            assert_eq!(
                request(h, bad.clone()).unwrap_err(),
                status::REJECTED,
                "{bad}"
            );
            let after = request(h, json!({"kind":"list"})).unwrap();
            assert_eq!(after["instances"], before["instances"], "{bad}");
            assert_eq!(after["clipboardCount"], before["clipboardCount"], "{bad}");
        }

        // A paste with a clipboard but an unknown level or out-of-range
        // position refuses whole as well. JSON has no NaN, so a non-finite
        // coordinate arrives as `null` and is malformed, never rejected.
        request(
            h,
            json!({"kind":"copy", "instanceIds":[id], "referenceId":id}),
        )
        .unwrap();
        let before = request(h, json!({"kind":"list"})).unwrap();
        for bad in [
            json!({"kind":"paste", "levelId":Uuid::now_v7(), "positionMm":[0.0,0.0]}),
            json!({"kind":"paste", "levelId":level,
                "positionMm":[domowik_format::COORD_BOUND_MM + 1.0, 0.0]}),
        ] {
            assert_eq!(
                request(h, bad.clone()).unwrap_err(),
                status::REJECTED,
                "{bad}"
            );
        }
        assert_eq!(
            request(
                h,
                json!({"kind":"paste", "levelId":level, "positionMm":[f64::NAN, 0.0]})
            )
            .unwrap_err(),
            status::MALFORMED_REQUEST
        );
        let after = request(h, json!({"kind":"list"})).unwrap();
        assert_eq!(after["instances"], before["instances"]);
        // A valid paste after those refusals still works: refusals left the
        // clipboard intact.
        request(
            h,
            json!({"kind":"paste", "levelId":level, "positionMm":[1000.0,1000.0]}),
        )
        .unwrap();
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap()["instances"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn paste_refuses_a_digest_whose_bytes_are_not_embedded() {
        let root = std::env::temp_dir().join(format!("domowik-ghost-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("sofa.glb");
        std::fs::write(&file, physical_glb(1.)).unwrap();
        let (h, level) = create();
        request(h, json!({"kind":"attach", "directory":root})).unwrap();
        // Give the plan an embedded library first, then a dangling instance.
        request(
            h,
            json!({"kind":"place", "file":file, "levelId":level,
                "positionMm":[0.0,0.0]}),
        )
        .unwrap();
        let ghost = Uuid::now_v7();
        execute(
            h,
            json!({"operations":[{
                "operationId": Uuid::now_v7(), "entityId": ghost,
                "kind": "createEntity",
                "entity": {"type": "assetInstance", "id": ghost, "levelId": level,
                    "digest": format!("sha256:{}", "ab".repeat(32)),
                    "transform": {"translationMm":[2000.0,0.0],"scaleUniform":1.0,"rotationDeg":0.0},
                    "displayName": "Ghost"}}]}),
        )
        .unwrap();
        request(
            h,
            json!({"kind":"copy", "instanceIds":[ghost], "referenceId":ghost}),
        )
        .unwrap();
        assert_eq!(
            request(
                h,
                json!({"kind":"paste", "levelId":level, "positionMm":[3000.0,0.0]})
            )
            .unwrap_err(),
            status::REJECTED
        );
        assert_eq!(
            request(h, json!({"kind":"list"})).unwrap()["instances"]
                .as_array()
                .unwrap()
                .len(),
            2,
            "the refused paste created nothing"
        );

        assert_eq!(domowik_plan_close(h), status::OK);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn placement3d_and_place_pin_items_to_floor_ground_walls_tabletops_and_ceiling() {
        let (h, level) = create();
        // Build a closed 4 m × 4 m room so floor slab and four walls exist.
        for (start, end) in [
            ([0.0, 0.0], [4000.0, 0.0]),
            ([4000.0, 0.0], [4000.0, 4000.0]),
            ([4000.0, 4000.0], [0.0, 4000.0]),
            ([0.0, 4000.0], [0.0, 0.0]),
        ] {
            let edit = json!({
                "kind": "addWall",
                "levelId": level,
                "start": start,
                "end": end,
                "thicknessMm": 200.0,
                "heightMm": 2500.0
            });
            let text = serde_json::to_vec(&edit).unwrap();
            let mut buf = DomowikBuf {
                data: std::ptr::null_mut(),
                len: 0,
                token: 0,
            };
            assert_eq!(
                unsafe { domowik_plan_edit(h, text.as_ptr(), text.len() as u64, &mut buf) },
                status::OK
            );
            assert_eq!(domowik_buffer_free(buf.token), status::OK);
        }

        // Build a closed box GLB with real flat top and vertical side faces.
        let box_glb = |w: f32, d: f32, height: f32| -> Vec<u8> {
            let hw = w / 2.0;
            let hd = d / 2.0;
            let p = [
                [-hw, 0.0, -hd],
                [hw, 0.0, -hd],
                [hw, height, -hd],
                [-hw, height, -hd],
                [-hw, 0.0, hd],
                [hw, 0.0, hd],
                [hw, height, hd],
                [-hw, height, hd],
            ];
            let faces = [
                [0, 3, 2, 1],
                [4, 5, 6, 7],
                [0, 4, 7, 3],
                [1, 2, 6, 5],
                [3, 7, 6, 2],
                [0, 1, 5, 4],
            ];
            let mut verts = Vec::new();
            for f in faces {
                for i in [0, 1, 2, 0, 2, 3] {
                    verts.extend_from_slice(&p[f[i]]);
                }
            }
            let bin: Vec<u8> = verts.iter().flat_map(|v| v.to_le_bytes()).collect();
            let root = json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": bin.len()}],
                "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
                "accessors": [{"bufferView": 0, "componentType": 5126, "count": 36, "type": "VEC3"}],
                "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
                "nodes": [{"mesh": 0}],
                "scenes": [{"nodes": [0]}],
                "scene": 0
            });
            let mut text = serde_json::to_vec(&root).unwrap();
            while !text.len().is_multiple_of(4) {
                text.push(b' ');
            }
            let mut bytes = b"glTF".to_vec();
            for value in [
                2u32,
                (28 + text.len() + bin.len()) as u32,
                text.len() as u32,
                0x4e4f534a,
            ] {
                bytes.extend(value.to_le_bytes());
            }
            bytes.extend(text);
            bytes.extend((bin.len() as u32).to_le_bytes());
            bytes.extend(0x004e4942u32.to_le_bytes());
            bytes.extend(bin);
            bytes
        };

        // Import a 1.0 m × 0.5 m × 0.5 m box (sofa/table) and a 0.4 m × 0.2 m × 0.2 m box (art/lamp).
        let sofa_digest = import(h, "sofa.glb", &box_glb(1.0, 0.5, 0.5)).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let art_digest = import(h, "art.glb", &box_glb(0.4, 0.2, 0.2)).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let rug_digest = import(h, "rug.glb", &box_glb(1.6, 1.2, 0.01)).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();

        let refresh_scene = |h: u64| -> (u64, u64, [f64; 2]) {
            let s = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
            let origin = [
                s["originMm"][0].as_f64().unwrap(),
                s["originMm"][1].as_f64().unwrap(),
            ];
            (
                s["sceneToken"].as_u64().unwrap(),
                s["poseVersion"].as_u64().unwrap(),
                origin,
            )
        };

        let (token, pose_version, origin) = refresh_scene(h);
        // Room spans [0, 4000] × [0, 4000], so originMm is [2000, 2000].
        assert_eq!(origin, [2000.0, 2000.0]);

        // 1. pick3d reports world normal and surface kind on floor and wall.
        let floor_pick = request(
            h,
            json!({
                "kind": "pick3d",
                "levelIds": [level],
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
            }),
        )
        .unwrap();
        assert_eq!(floor_pick["hit"]["surface"], "floor");
        assert!((floor_pick["hit"]["normalM"][1].as_f64().unwrap() - 1.0).abs() < 1e-6);

        // 2. Floor hit places floor item cleanly on the room floor.
        let floor_preview = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "dimensionsMm": [1000.0, 500.0, 500.0],
                "rotationDeg": 90.0,
            }),
        )
        .unwrap();
        assert_eq!(floor_preview["target"]["surface"], "floor");
        assert_eq!(
            floor_preview["target"]["positionMm"],
            json!([2000.0, 2000.0])
        );
        assert_eq!(floor_preview["target"]["elevationMm"], 0.0);
        assert_eq!(floor_preview["target"]["rotationDeg"], 90.0);
        assert_eq!(
            floor_preview["target"]["previewCornersM"]
                .as_array()
                .unwrap()
                .len(),
            4
        );

        // 3. Empty space outside the room falls back to the active level ground plane.
        let ground_preview = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [5.0, 3.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "dimensionsMm": [1000.0, 500.0, 500.0],
            }),
        )
        .unwrap();
        assert_eq!(ground_preview["target"]["surface"], "ground");
        assert_eq!(
            ground_preview["target"]["positionMm"],
            json!([7000.0, 2000.0])
        );

        // 4. Aiming up into empty sky returns target: null with a helpful reason.
        let sky = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [0.0, 2.0, 0.0],
                "direction": [0.0, 1.0, 0.0],
            }),
        )
        .unwrap();
        assert!(sky["target"].is_null());
        assert!(sky["reason"].as_str().unwrap().contains("floor"));

        // 5. Clicking a vertical wall face with a floor item pins it flush against
        //    the wall on the floor, facing outward into the room.
        //    South wall runs (0,0)->(4000,0) (world z = +2.0 m); Left face is at y=+100 mm (world z=+1.9 m).
        let against_wall = request(
            h,
            json!({
                "kind": "place",
                "digest": sofa_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": token,
                    "poseVersion": pose_version,
                    "originM": [0.0, 1.2, 0.0],
                    "direction": [0.0, 0.0, 1.0],
                }
            }),
        )
        .unwrap();
        assert_eq!(against_wall["surface"], "againstWall");
        let sofa_id = against_wall["instanceId"].as_str().unwrap().to_owned();
        let list_after_sofa = request(h, json!({"kind": "list"})).unwrap();
        let sofa = list_after_sofa["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == sofa_id)
            .unwrap();
        // Wall thickness 200 (half=100) + sofa depth 500 (half=250) => y = 350 mm, facing +Y (yaw 0).
        assert_eq!(sofa["positionMm"], json!([2000.0, 350.0]));
        assert_eq!(sofa["rotationDeg"], 0.0);
        assert_eq!(sofa["pose3d"][0], 0.0);
        assert!(sofa["attachment"].is_null());

        // 6. Clicking a vertical wall face with a wall-mounted item pins it to the
        //    wall at the clicked vertical height (centered on hit Y).
        let (token, pose_version, _) = refresh_scene(h);
        // Aim at North wall (4000,4000)->(0,4000) (world z=-2.0m, inside face at y=3900mm => world z=-1.9m) at y=1.5m.
        let placed_art = request(
            h,
            json!({
                "kind": "place",
                "digest": art_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": token,
                    "poseVersion": pose_version,
                    "originM": [0.0, 1.5, 0.0],
                    "direction": [0.0, 0.0, -1.0],
                    "defaultAttachment": "wall",
                    "defaultElevationMm": 1100.0,
                }
            }),
        )
        .unwrap();
        assert_eq!(placed_art["surface"], "wall");
        let art_id = placed_art["instanceId"].as_str().unwrap().to_owned();
        let list_after_art = request(h, json!({"kind": "list"})).unwrap();
        let art = list_after_art["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == art_id)
            .unwrap();
        assert_eq!(art["attachment"]["kind"], "wall");
        // art height is 200 mm; click at 1500 mm centers bottom at 1400 mm.
        assert_eq!(art["attachment"]["elevationMm"], 1400.0);
        assert_eq!(art["pose3d"][0], 1400.0);

        // 7. Clicking with explicit wallMount:true on a non-wall item mounts it on the wall.
        let (token, pose_version, _) = refresh_scene(h);
        let wall_mounted_custom = request(
            h,
            json!({
                "kind": "place",
                "digest": art_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": token,
                    "poseVersion": pose_version,
                    "originM": [0.0, 2.48, 0.0],
                    "direction": [0.0, 0.0, -1.0],
                    "wallMount": true,
                }
            }),
        )
        .unwrap();
        assert_eq!(wall_mounted_custom["surface"], "wall");
        let custom_id = wall_mounted_custom["instanceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let list_after_custom = request(h, json!({"kind": "list"})).unwrap();
        let custom = list_after_custom["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == custom_id)
            .unwrap();
        // Click near top of 2500mm wall with 200mm tall item clamps bottom to 2300mm.
        assert_eq!(custom["attachment"]["kind"], "wall");
        assert_eq!(custom["attachment"]["elevationMm"], 2300.0);

        // 8. Clicking the top surface of an existing non-rug asset pins on top of it (`assetTop`).
        let (token, pose_version, _) = refresh_scene(h);
        // Sofa is at plan [2000, 350] => world [0.0, 0..0.5, +1.65]; shoot straight down at it.
        let on_top = request(
            h,
            json!({
                "kind": "place",
                "digest": art_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": token,
                    "poseVersion": pose_version,
                    "originM": [0.0, 2.0, 1.65],
                    "direction": [0.0, -1.0, 0.0],
                }
            }),
        )
        .unwrap();
        assert_eq!(on_top["surface"], "assetTop");
        let lamp_id = on_top["instanceId"].as_str().unwrap().to_owned();
        let list_after_lamp = request(h, json!({"kind": "list"})).unwrap();
        let lamp = list_after_lamp["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == lamp_id)
            .unwrap();
        assert!(
            (lamp["pose3d"][0].as_f64().unwrap() - 500.0).abs() <= 1.0,
            "expected tabletop elevation ~500 mm, got {}",
            lamp["pose3d"][0]
        );

        // 8b. Placing a rug (`floorSurface`) and then placing furniture onto the rug keeps
        //     the furniture grounded on the floor (`surface == "floor"`, elevation 0).
        let (token, pose_version, _) = refresh_scene(h);
        let placed_rug = request(
            h,
            json!({
                "kind": "place",
                "digest": rug_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": token,
                    "poseVersion": pose_version,
                    "originM": [0.0, 5.0, 0.0],
                    "direction": [0.0, -1.0, 0.0],
                    "defaultAttachment": "floorSurface",
                }
            }),
        )
        .unwrap();
        assert_eq!(placed_rug["surface"], "floor");
        let (token, pose_version, _) = refresh_scene(h);
        let on_rug = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "dimensionsMm": [400.0, 200.0, 200.0],
            }),
        )
        .unwrap();
        assert_eq!(on_rug["target"]["surface"], "floor");
        assert_eq!(on_rug["target"]["elevationMm"], 0.0);

        // 9. Ceiling fixture resolves Ceiling attachment with floor anchor.
        let (token, pose_version, _) = refresh_scene(h);
        let ceiling_preview = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "defaultAttachment": "ceiling",
                "dimensionsMm": [360.0, 360.0, 620.0],
            }),
        )
        .unwrap();
        assert_eq!(ceiling_preview["target"]["surface"], "ceiling");
        assert_eq!(ceiling_preview["target"]["attachment"]["kind"], "ceiling");
        assert!(ceiling_preview["target"]["previewAnchorM"].is_array());

        // 10. Stale sceneToken returns stale:true for placement3d and refuses place.
        let stale = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token + 99,
                "poseVersion": pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
            }),
        )
        .unwrap();
        assert_eq!(stale, json!({"stale": true}));

        // 11. Wall-only item aiming at floor far from walls refuses cleanly.
        let wall_miss = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "defaultAttachment": "wall",
            }),
        )
        .unwrap();
        assert!(wall_miss["target"].is_null());
        assert!(wall_miss["reason"].as_str().unwrap().contains("wall"));

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn placement3d_preview_renders_true_size_ghost_mesh_and_reuses_warm_updates() {
        let (h, level) = create();
        // Closed 4 m × 4 m room so floor slab and walls exist.
        for (start, end) in [
            ([0.0, 0.0], [4000.0, 0.0]),
            ([4000.0, 0.0], [4000.0, 4000.0]),
            ([4000.0, 4000.0], [0.0, 4000.0]),
            ([0.0, 4000.0], [0.0, 0.0]),
        ] {
            let edit = json!({
                "kind": "addWall",
                "levelId": level,
                "start": start,
                "end": end,
                "thicknessMm": 200.0,
                "heightMm": 2500.0
            });
            let text = serde_json::to_vec(&edit).unwrap();
            let mut buf = DomowikBuf {
                data: std::ptr::null_mut(),
                len: 0,
                token: 0,
            };
            assert_eq!(
                unsafe { domowik_plan_edit(h, text.as_ptr(), text.len() as u64, &mut buf) },
                status::OK
            );
            assert_eq!(domowik_buffer_free(buf.token), status::OK);
        }

        // Embed a 1.6 m × 0.8 m × 0.8 m physical GLB without placing it yet.
        let digest = import(h, "sofa.glb", &physical_glb(0.8)).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();

        let base = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let base_token = base["sceneToken"].as_u64().unwrap();
        let base_pose_version = base["poseVersion"].as_u64().unwrap();
        let base_origin = base["originMm"].clone();

        // 1. Hovering with preview:true installs the view-only 3D ghost mesh.
        let hover1 = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": base_token,
                "poseVersion": base_pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "dimensionsMm": [1600.0, 800.0, 800.0],
                "digest": digest,
                "preview": true,
            }),
        )
        .unwrap();
        assert_eq!(hover1["ghostChanged"], true);

        // First poseOnly refresh sees the ghost mesh isn't resident yet and upgrades
        // cleanly to a full scene carrying the real model mesh + translucent ghost node.
        let first_ghost_scene = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": true,
                "sceneToken": base_token,
            }),
        )
        .unwrap();
        assert_eq!(first_ghost_scene["instanceOnly"], false);
        assert_eq!(first_ghost_scene["originMm"], base_origin);
        assert!(first_ghost_scene["requiredModels"]
            .as_array()
            .unwrap()
            .contains(&json!(digest)));
        let ghost_node = first_ghost_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "ghost:placement")
            .expect("ghost node present");
        assert_eq!(ghost_node["mesh"], digest);
        assert_eq!(ghost_node["transparent"], true);
        let ghost_token = first_ghost_scene["sceneToken"].as_u64().unwrap();
        assert_eq!(
            ghost_token, base_token,
            "uploading a ghost mesh on the current baseline preserves sceneToken so clicks never go stale"
        );
        let ghost_pose_version = first_ghost_scene["poseVersion"].as_u64().unwrap();
        assert_eq!(ghost_pose_version, base_pose_version);
        let decodes_after_first = first_ghost_scene["modelDecodes"].as_u64().unwrap();
        assert_eq!(decodes_after_first, 1);

        // 2. Picking straight through the ghost still hits the floor underneath (ghost is unpickable).
        let pick_through = request(
            h,
            json!({
                "kind": "pick3d",
                "levelIds": [level],
                "sceneToken": ghost_token,
                "poseVersion": ghost_pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
            }),
        )
        .unwrap();
        assert_eq!(pick_through["hit"]["surface"], "floor");

        // 3. Moving hover to another spot updates the ghost on the warm instanceOnly path.
        let hover2 = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": ghost_token,
                "poseVersion": ghost_pose_version,
                "originM": [0.5, 5.0, -0.5],
                "direction": [0.0, -1.0, 0.0],
                "dimensionsMm": [1600.0, 800.0, 800.0],
                "digest": digest,
                "preview": true,
            }),
        )
        .unwrap();
        assert_eq!(hover2["ghostChanged"], true);
        let warm_ghost_scene = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": true,
                "sceneToken": ghost_token,
            }),
        )
        .unwrap();
        assert_eq!(warm_ghost_scene["instanceOnly"], true);
        assert_eq!(warm_ghost_scene["modelDecodes"], decodes_after_first);
        let moved_ghost = warm_ghost_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "ghost:placement")
            .expect("ghost node moved");
        assert_ne!(moved_ghost["matrix"], ghost_node["matrix"]);

        // 4. Clearing the placement preview removes the ghost via warm update, and
        //    re-hovering afterwards safely re-uploads the mesh rather than dangling.
        let cleared = request(h, json!({"kind": "clearPlacementPreview"})).unwrap();
        assert_eq!(cleared["changed"], true);
        let after_clear = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": true,
                "sceneToken": ghost_token,
            }),
        )
        .unwrap();
        assert_eq!(after_clear["instanceOnly"], true);
        assert!(after_clear["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["id"] != "ghost:placement"));

        let hover3 = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": ghost_token,
                "poseVersion": ghost_pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "dimensionsMm": [1600.0, 800.0, 800.0],
                "digest": digest,
                "preview": true,
            }),
        )
        .unwrap();
        assert_eq!(hover3["ghostChanged"], true);
        let reuploaded = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": true,
                "sceneToken": ghost_token,
            }),
        )
        .unwrap();
        // Ghost mesh was retired on clear, so re-hovering re-uploads via full scene.
        assert_eq!(reuploaded["instanceOnly"], false);
        assert!(reuploaded["requiredModels"]
            .as_array()
            .unwrap()
            .contains(&json!(digest)));
        // Preview-only model was evicted from the shared cache on clear so
        // cancelled previews cannot exhaust the 128 MiB budget; re-hovering
        // cleanly re-decodes and re-uploads via full scene.
        assert_eq!(reuploaded["modelDecodes"], decodes_after_first + 1);

        // 5. Scene wire frame (used by WebGPU/browser) also packs the ghost mesh cleanly.
        let frame = scene_frame_of(
            h,
            json!({
                "levelIds": [level],
                "poseOnly": true,
                "sceneToken": reuploaded["sceneToken"],
            }),
        )
        .unwrap();
        assert_eq!(frame.header.extra["instanceOnly"], json!(true));
        assert!(frame.meshes.iter().any(|(k, _)| k == &digest));

        // 6. Document still has 0 committed asset instances.
        assert!(request(h, json!({"kind": "list"})).unwrap()["instances"]
            .as_array()
            .unwrap()
            .is_empty());

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    fn test_box_glb(w: f32, d: f32, height: f32) -> Vec<u8> {
        let hw = w / 2.0;
        let hd = d / 2.0;
        let p = [
            [-hw, 0.0, -hd],
            [hw, 0.0, -hd],
            [hw, height, -hd],
            [-hw, height, -hd],
            [-hw, 0.0, hd],
            [hw, 0.0, hd],
            [hw, height, hd],
            [-hw, height, hd],
        ];
        let faces = [
            [0, 3, 2, 1],
            [4, 5, 6, 7],
            [0, 4, 7, 3],
            [1, 2, 6, 5],
            [3, 7, 6, 2],
            [0, 1, 5, 4],
        ];
        let mut verts = Vec::new();
        for f in faces {
            for i in [0, 1, 2, 0, 2, 3] {
                verts.extend_from_slice(&p[f[i]]);
            }
        }
        let bin: Vec<u8> = verts.iter().flat_map(|v| v.to_le_bytes()).collect();
        let root = json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 36, "type": "VEC3"}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "nodes": [{"mesh": 0}],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        });
        let mut text = serde_json::to_vec(&root).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut bytes = b"glTF".to_vec();
        for value in [
            2u32,
            (28 + text.len() + bin.len()) as u32,
            text.len() as u32,
            0x4e4f534a,
        ] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(text);
        bytes.extend((bin.len() as u32).to_le_bytes());
        bytes.extend(0x004e4942u32.to_le_bytes());
        bytes.extend(bin);
        bytes
    }

    #[test]
    fn placement3d_side_offset_uses_rotated_footprint_and_ceiling_matches_commit_and_file_size_is_readonly(
    ) {
        let (h, level) = create();
        let make_box_glb = test_box_glb;

        // 1. Place a 1000 × 500 × 600 host box centered at [0, 0] (right face at x = +500 mm).
        let host_digest = import(h, "host.glb", &make_box_glb(1.0, 0.5, 0.6)).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let host_id = request(
            h,
            json!({"kind": "place", "digest": host_digest, "levelId": level, "positionMm": [0.0, 0.0]}),
        )
        .unwrap()["instanceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let scene = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let token = scene["sceneToken"].as_u64().unwrap();
        let pose_version = scene["poseVersion"].as_u64().unwrap();

        // Hit the host's +X face (x = +0.5 m) with a 1000 × 500 × 600 box:
        // Unrotated (yaw 0): half-extent along +X is width/2 = 500 mm => center x = 1000 mm (zero overlap).
        let side_0 = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [3.0, 0.3, 0.0],
                "direction": [-1.0, 0.0, 0.0],
                "rotationDeg": 0.0,
                "dimensionsMm": [1000.0, 500.0, 600.0],
            }),
        )
        .unwrap();
        assert_eq!(side_0["target"]["surface"], "assetSide");
        assert_eq!(side_0["target"]["positionMm"], json!([1000.0, 0.0]));

        // Rotated 90°: half-extent along +X is depth/2 = 250 mm => center x = 750 mm (zero overlap).
        let side_90 = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [3.0, 0.3, 0.0],
                "direction": [-1.0, 0.0, 0.0],
                "rotationDeg": 90.0,
                "dimensionsMm": [1000.0, 500.0, 600.0],
            }),
        )
        .unwrap();
        assert_eq!(side_90["target"]["surface"], "assetSide");
        assert_eq!(side_90["target"]["positionMm"], json!([750.0, 0.0]));

        // 2. Ceiling fixture taller than default ceiling height (3000 mm under 2500 mm ceiling):
        //    preview elevation MUST match committed resolve_asset_pose (-500 mm).
        let tall_digest = import(h, "tall.glb", &make_box_glb(0.4, 0.4, 3.0)).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let scene = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let token = scene["sceneToken"].as_u64().unwrap();
        let pose_version = scene["poseVersion"].as_u64().unwrap();
        let ceiling_preview = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [2.0, 4.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "defaultAttachment": "ceiling",
                "dimensionsMm": [400.0, 400.0, 3000.0],
            }),
        )
        .unwrap();
        assert_eq!(ceiling_preview["target"]["elevationMm"], -500.0);
        let placed_tall = request(
            h,
            json!({
                "kind": "place",
                "digest": tall_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": token,
                    "poseVersion": pose_version,
                    "originM": [2.0, 4.0, 0.0],
                    "direction": [0.0, -1.0, 0.0],
                    "defaultAttachment": "ceiling",
                }
            }),
        )
        .unwrap();
        let tall_id = placed_tall["instanceId"].as_str().unwrap();
        let listed = request(h, json!({"kind": "list"})).unwrap();
        let tall_inst = listed["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == tall_id)
            .unwrap();
        assert_eq!(
            tall_inst["pose3d"][0],
            ceiling_preview["target"]["elevationMm"]
        );

        // 3. Read-only size request supports directory-backed files without mutating the plan,
        //    and refuses files outside any selected/attached library root.
        let root = std::env::temp_dir().join(format!("domowik-size-ro-{}", Uuid::now_v7()));
        let outside = std::env::temp_dir().join(format!("domowik-size-out-{}", Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let inside_file = root.join("lamp.glb");
        let outside_file = outside.join("secret.glb");
        std::fs::write(&inside_file, make_box_glb(0.4, 0.3, 0.5)).unwrap();
        std::fs::write(&outside_file, make_box_glb(0.4, 0.3, 0.5)).unwrap();

        let measured = request(
            h,
            json!({
                "kind": "size",
                "file": inside_file,
                "sourceDirectory": root,
            }),
        )
        .unwrap();
        let dims = measured["dimensionsMm"].as_array().unwrap();
        assert_eq!(dims.len(), 3);
        assert!((dims[0].as_f64().unwrap() - 400.0).abs() < 1e-3);
        assert!((dims[1].as_f64().unwrap() - 300.0).abs() < 1e-3);
        assert!((dims[2].as_f64().unwrap() - 500.0).abs() < 1e-3);
        assert_eq!(
            request(
                h,
                json!({
                    "kind": "size",
                    "file": outside_file,
                    "sourceDirectory": root,
                })
            )
            .unwrap_err(),
            status::REJECTED
        );
        // Must not attach the borrowed directory to the plan.
        assert!(request(h, json!({"kind": "list"})).unwrap()["directories"]
            .as_array()
            .unwrap()
            .is_empty());

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();

        // 4. Tilted / sloped support top (30° pitch) must be refused instead of
        //    placing a horizontal item embedded into the slope.
        request(
            h,
            json!({
                "kind": "pose",
                "instanceId": host_id,
                "positionMm": [0.0, 0.0, 200.0],
                "rotationDeg": [30.0, 0.0, 0.0],
            }),
        )
        .unwrap();
        let tilted_scene = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let t_origin = [
            tilted_scene["originMm"][0].as_f64().unwrap(),
            tilted_scene["originMm"][1].as_f64().unwrap(),
        ];
        let sloped = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": tilted_scene["sceneToken"],
                "poseVersion": tilted_scene["poseVersion"],
                "originM": [(0.0 - t_origin[0]) / 1000.0, 3.0, -(0.0 - t_origin[1]) / 1000.0],
                "direction": [0.0, -1.0, 0.0],
                "dimensionsMm": [400.0, 400.0, 300.0],
            }),
        )
        .unwrap();
        assert!(
            sloped["target"].is_null(),
            "sloped support must be refused, got {:?}",
            sloped
        );

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn placement3d_floor_surface_ghost_matches_committed_thickness_and_if_seq_guards_clear() {
        let (h, level) = create();
        // 1200x800x200 mm model placed as floorSurface (10 mm thickness override).
        let rug_glb = test_box_glb(1.2, 0.8, 0.2);
        let imported = import(h, "rug.glb", &rug_glb).unwrap();
        let digest = imported["digest"].as_str().unwrap().to_owned();

        let scene0 = request(
            h,
            json!({"kind": "scene", "levelIds": [level], "ghostedIds": []}),
        )
        .unwrap();
        let token = scene0["sceneToken"].as_u64().unwrap();
        let pose_version = scene0["poseVersion"].as_u64().unwrap();

        let preview = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [1.0, 3.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "defaultAttachment": "floorSurface",
                "dimensionsMm": [1200.0, 800.0, 200.0],
                "digest": digest,
                "preview": true,
            }),
        )
        .unwrap();
        let fp = preview["target"]["previewFootprintMm"].as_array().unwrap();
        assert!((fp[2].as_f64().unwrap() - 10.0).abs() < 1e-6);
        let seq = preview["ghostSeq"].as_u64().unwrap();
        assert!(seq > 0);

        let ghost_scene = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "ghostedIds": [],
                "poseOnly": true,
                "sceneToken": token,
            }),
        )
        .unwrap();
        let ghost_matrix: Vec<f64> = ghost_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "ghost:placement")
            .expect("ghost node present")["matrix"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();

        // Stale ifSeq does not clear the newer ghost; matching ifSeq does.
        let stale_clear = request(
            h,
            json!({"kind": "clearPlacementPreview", "ifSeq": seq.saturating_sub(1)}),
        )
        .unwrap();
        assert_eq!(stale_clear["changed"], json!(false));
        let good_clear =
            request(h, json!({"kind": "clearPlacementPreview", "ifSeq": seq})).unwrap();
        assert_eq!(good_clear["changed"], json!(true));

        // Commit the same floorSurface placement and verify ghost matrix matches
        // the committed renderer node (10 mm effective thickness, not 200 mm).
        let placed = request(
            h,
            json!({
                "kind": "place",
                "digest": digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": token,
                    "poseVersion": pose_version,
                    "originM": [1.0, 3.0, 0.0],
                    "direction": [0.0, -1.0, 0.0],
                    "defaultAttachment": "floorSurface",
                }
            }),
        )
        .unwrap();
        let placed_id = placed["instanceId"].as_str().unwrap();
        let final_scene = request(
            h,
            json!({"kind": "scene", "levelIds": [level], "ghostedIds": []}),
        )
        .unwrap();
        let ghost_origin = [
            ghost_scene["originMm"][0].as_f64().unwrap(),
            ghost_scene["originMm"][1].as_f64().unwrap(),
        ];
        let final_origin = [
            final_scene["originMm"][0].as_f64().unwrap(),
            final_scene["originMm"][1].as_f64().unwrap(),
        ];
        let committed_matrix: Vec<f64> = final_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == placed_id)
            .expect("committed asset node present")["matrix"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(ghost_matrix.len(), 16);
        assert_eq!(committed_matrix.len(), 16);
        // Basis/scale columns (including vertical 10 mm FloorSurface thickness) match bit-for-bit.
        for i in 0..12 {
            assert!(
                (ghost_matrix[i] - committed_matrix[i]).abs() < 1e-4,
                "matrix[{i}] mismatch: ghost={} committed={}",
                ghost_matrix[i],
                committed_matrix[i],
            );
        }
        // World position (plan mm + world Y) matches after accounting for scene origin rebasing.
        let ghost_plan_x = ghost_origin[0] + ghost_matrix[12] * 1000.0;
        let ghost_plan_y = ghost_origin[1] - ghost_matrix[14] * 1000.0;
        let final_plan_x = final_origin[0] + committed_matrix[12] * 1000.0;
        let final_plan_y = final_origin[1] - committed_matrix[14] * 1000.0;
        assert!((ghost_plan_x - final_plan_x).abs() < 1e-2);
        assert!((ghost_plan_y - final_plan_y).abs() < 1e-2);
        assert!((ghost_matrix[13] - committed_matrix[13]).abs() < 1e-4);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn placement3d_slab_underside_end_cap_and_preview_cache_eviction() {
        let (h, l0) = create();
        let add_wall = |level_id: Uuid, start: [f64; 2], end: [f64; 2]| {
            let edit = json!({
                "kind": "addWall",
                "levelId": level_id,
                "start": start,
                "end": end,
                "thicknessMm": 200.0,
                "heightMm": 2500.0,
            });
            let text = serde_json::to_vec(&edit).unwrap();
            let mut buf = DomowikBuf {
                data: std::ptr::null_mut(),
                len: 0,
                token: 0,
            };
            assert_eq!(
                unsafe { domowik_plan_edit(h, text.as_ptr(), text.len() as u64, &mut buf) },
                status::OK
            );
            assert_eq!(domowik_buffer_free(buf.token), status::OK);
        };

        // 1. Multi-storey ceiling placement: add upper storey L1 at 3000 mm with
        //    200 mm floor slab (underside at y = 2.8 m) above L0 (0 mm, ceiling 2500 mm).
        let l1 = Uuid::now_v7();
        let exec = json!({
            "operations": [{
                "operationId": Uuid::now_v7(),
                "entityId": l1,
                "kind": "createEntity",
                "entity": {
                    "type": "level",
                    "id": l1,
                    "name": "Upper",
                    "elevationMm": 3000.0,
                    "floorThicknessMm": 200.0,
                    "defaultWallHeightMm": 2500.0,
                    "defaultCeilingHeightMm": 2500.0,
                }
            }]
        });
        let exec_bytes = serde_json::to_vec(&exec).unwrap();
        let mut buf = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(
            unsafe {
                domowik_plan_execute(h, exec_bytes.as_ptr(), exec_bytes.len() as u64, &mut buf)
            },
            status::OK
        );
        assert_eq!(domowik_buffer_free(buf.token), status::OK);

        // Closed 4 m × 4 m room on L1 creates an upper floor slab at y = 2.8..3.0 m.
        for (a, b) in [
            ([0.0, 0.0], [4000.0, 0.0]),
            ([4000.0, 0.0], [4000.0, 4000.0]),
            ([4000.0, 4000.0], [0.0, 4000.0]),
            ([0.0, 4000.0], [0.0, 0.0]),
        ] {
            add_wall(l1, a, b);
        }

        // Single open wall on L0 ([0,0]->[4000,0]) to also test exposed +X end cap.
        add_wall(l0, [0.0, 0.0], [4000.0, 0.0]);

        let scene = request(
            h,
            json!({"kind": "scene", "levelIds": [l0, l1], "ghostedIds": []}),
        )
        .unwrap();
        let token = scene["sceneToken"].as_u64().unwrap();
        let pose_version = scene["poseVersion"].as_u64().unwrap();
        let origin = [
            scene["originMm"][0].as_f64().unwrap(),
            scene["originMm"][1].as_f64().unwrap(),
        ];
        // Center of L1 slab is plan [2000, 2000].
        let center_world_x = (2000.0 - origin[0]) / 1000.0;
        let center_world_z = -(2000.0 - origin[1]) / 1000.0;

        // Looking UP from L0 hits L1's slab underside at y = 2.8 m: must attach
        // to L0's ceiling (2.3 m for a 200 mm fixture), NOT L1's ceiling (5.3 m).
        let underside_ceil = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [l0, l1],
                "activeLevelId": l0,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [center_world_x, 1.5, center_world_z],
                "direction": [0.0, 1.0, 0.0],
                "defaultAttachment": "ceiling",
                "dimensionsMm": [400.0, 400.0, 200.0],
            }),
        )
        .unwrap();
        assert_eq!(underside_ceil["target"]["levelId"], json!(l0));
        assert!((underside_ceil["target"]["elevationMm"].as_f64().unwrap() - 2300.0).abs() < 1e-3);
        assert!((underside_ceil["target"]["pointM"][1].as_f64().unwrap() - 2.3).abs() < 1e-3);

        // Looking DOWN onto L1's floor top at y = 3.0 m still targets L1's ceiling (5.3 m).
        let top_ceil = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [l0, l1],
                "activeLevelId": l0,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [center_world_x, 4.5, center_world_z],
                "direction": [0.0, -1.0, 0.0],
                "defaultAttachment": "ceiling",
                "dimensionsMm": [400.0, 400.0, 200.0],
            }),
        )
        .unwrap();
        assert_eq!(top_ceil["target"]["levelId"], json!(l1));
        assert!((top_ceil["target"]["pointM"][1].as_f64().unwrap() - 5.3).abs() < 1e-3);

        // Looking UP at L1's slab underside in FloorOrSurface mode refuses rather
        // than teleporting furniture onto the upstairs floor.
        let underside_floor = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [l0, l1],
                "activeLevelId": l0,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [center_world_x, 1.5, center_world_z],
                "direction": [0.0, 1.0, 0.0],
                "dimensionsMm": [1000.0, 500.0, 600.0],
            }),
        )
        .unwrap();
        assert!(underside_floor["target"].is_null());

        // 2. Exposed wall end cap on L0 ([0,0]->[4000,0], +X cap at plan [4000, 0]):
        //    ray from slightly +Y side aimed directly into the +X end cap.
        let cap_ray_x = (6000.0 - origin[0]) / 1000.0;
        let cap_ray_z = -(20.0 - origin[1]) / 1000.0;
        let cap_furniture = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [l0, l1],
                "activeLevelId": l0,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [cap_ray_x, 1.0, cap_ray_z],
                "direction": [-1.0, 0.0, 0.0],
                "dimensionsMm": [1000.0, 500.0, 600.0],
            }),
        )
        .unwrap();
        assert_eq!(cap_furniture["target"]["surface"], "againstWall");
        let cap_pos = cap_furniture["target"]["positionMm"].as_array().unwrap();
        assert!(
            (cap_pos[0].as_f64().unwrap() - 4250.0).abs() <= 2.0,
            "expected +X cap offset at x=4250, got {:?}",
            cap_pos
        );
        assert!(
            (cap_pos[1].as_f64().unwrap() - 20.0).abs() <= 2.0,
            "must stay aligned with clicked cap instead of jumping sideways, got {:?}",
            cap_pos
        );
        assert!(
            (cap_furniture["target"]["rotationDeg"].as_f64().unwrap() - 270.0).abs() < 1e-3,
            "front must face +X away from the cap"
        );

        // Wall-mounted items refuse exposed end caps rather than silently
        // jumping onto a longitudinal side.
        let cap_wall_mount = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [l0, l1],
                "activeLevelId": l0,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [cap_ray_x, 1.0, cap_ray_z],
                "direction": [-1.0, 0.0, 0.0],
                "wallMount": true,
                "dimensionsMm": [600.0, 100.0, 400.0],
            }),
        )
        .unwrap();
        assert!(cap_wall_mount["target"].is_null());

        // 3. Preview-only decode cache eviction: hovering 9 distinct 2048x2048
        //    textured models (~16 MiB decoded each = >144 MiB total > 128 MiB
        //    budget) evicts previous preview meshes and never poisons
        //    scene_model_errors.
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2048,
            2048,
            image::Rgba([64, 128, 192, 255]),
        ))
        .write_to(&mut png_bytes, image::ImageFormat::Png)
        .unwrap();
        let png = png_bytes.into_inner();
        let make_textured_glb = |idx: usize| -> Vec<u8> {
            let w = 1.0 + idx as f32 * 0.02;
            let positions: [[f32; 3]; 4] = [
                [-w / 2.0, 0.0, -0.5],
                [w / 2.0, 0.0, -0.5],
                [w / 2.0, 0.5, 0.5],
                [-w / 2.0, 0.5, 0.5],
            ];
            let uvs: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
            let pos_bytes: Vec<u8> = positions
                .iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            let uv_bytes: Vec<u8> = uvs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
            let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
            let mut bin = Vec::new();
            let mut views = Vec::new();
            let mut push = |data: &[u8]| {
                bin.resize(bin.len().next_multiple_of(4), 0);
                let id = views.len();
                views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()}));
                bin.extend_from_slice(data);
                id
            };
            let v_pos = push(&pos_bytes);
            let v_uv = push(&uv_bytes);
            let v_idx = push(&idx_bytes);
            let v_img = push(&png);
            let j = json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": bin.len()}],
                "bufferViews": views,
                "accessors": [
                    {"bufferView": v_pos, "componentType": 5126, "count": 4, "type": "VEC3"},
                    {"bufferView": v_uv, "componentType": 5126, "count": 4, "type": "VEC2"},
                    {"bufferView": v_idx, "componentType": 5123, "count": 6, "type": "SCALAR"},
                ],
                "images": [{"bufferView": v_img, "mimeType": "image/png"}],
                "textures": [{"source": 0}],
                "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
                "meshes": [{"primitives": [{
                    "attributes": {"POSITION": 0, "TEXCOORD_0": 1},
                    "indices": 2,
                    "material": 0
                }]}],
                "nodes": [{"mesh": 0}],
                "scenes": [{"nodes": [0]}],
                "scene": 0,
            });
            crate::texture_fixture::pack(&j, &bin)
        };

        let mut digests = Vec::new();
        for i in 0..9 {
            let d = import(h, &format!("tex_{i}.glb"), &make_textured_glb(i)).unwrap()["digest"]
                .as_str()
                .unwrap()
                .to_owned();
            digests.push(d);
        }
        let s0 = request(
            h,
            json!({"kind": "scene", "levelIds": [l0], "ghostedIds": []}),
        )
        .unwrap();
        let mut tok = s0["sceneToken"].as_u64().unwrap();
        let pv = s0["poseVersion"].as_u64().unwrap();
        for digest in &digests {
            let _ = request(
                h,
                json!({
                    "kind": "placement3d",
                    "levelIds": [l0],
                    "activeLevelId": l0,
                    "sceneToken": tok,
                    "poseVersion": pv,
                    "originM": [0.0, 3.0, 2.0],
                    "direction": [0.0, -1.0, 0.0],
                    "dimensionsMm": [1000.0, 1000.0, 500.0],
                    "digest": digest,
                    "preview": true,
                }),
            )
            .unwrap();
            let gs = request(
                h,
                json!({
                    "kind": "scene",
                    "levelIds": [l0],
                    "ghostedIds": [],
                    "poseOnly": true,
                    "sceneToken": tok,
                }),
            )
            .unwrap();
            tok = gs["sceneToken"].as_u64().unwrap();
            let ghost_node = gs["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["id"] == "ghost:placement")
                .expect("ghost node rendered");
            assert_eq!(
                ghost_node["mesh"],
                json!(digest),
                "every sequential preview must render its real textured mesh"
            );
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            assert_eq!(locked.scene_models.len(), 1);
            assert_eq!(locked.scene_preview_models.len(), 1);
            assert!(locked.scene_model_errors.is_empty());
        }

        // Clearing preview + poseOnly scene evicts the last preview-only mesh.
        assert_eq!(
            request(h, json!({"kind": "clearPlacementPreview"})).unwrap()["changed"],
            json!(true)
        );
        let _ = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [l0],
                "ghostedIds": [],
                "poseOnly": true,
                "sceneToken": tok,
            }),
        )
        .unwrap();
        {
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            assert!(locked.scene_models.is_empty());
            assert!(locked.scene_preview_models.is_empty());
            assert!(locked.scene_model_errors.is_empty());
        }

        // Placing the 9th textured model afterwards renders its real mesh.
        let last_digest = digests.last().unwrap();
        let placed = request(
            h,
            json!({
                "kind": "place",
                "digest": last_digest,
                "levelId": l0,
                "positionMm": [1000.0, 2000.0],
            }),
        )
        .unwrap();
        let placed_id = placed["instanceId"].as_str().unwrap();
        let committed_scene = request(
            h,
            json!({"kind": "scene", "levelIds": [l0], "ghostedIds": []}),
        )
        .unwrap();
        let placed_node = committed_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == placed_id)
            .expect("committed node present");
        assert_eq!(placed_node["mesh"], json!(last_digest));
        {
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            assert_eq!(locked.scene_models.len(), 1);
            assert!(locked.scene_preview_models.is_empty());
            assert!(locked.scene_model_errors.is_empty());
        }

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn placement3d_places_microwave_and_monitor_on_parametric_cabinet_and_desk_with_parametric_ghost(
    ) {
        let (h, level) = create();
        // Closed 4 m × 4 m room so floor slab and walls exist.
        for (start, end) in [
            ([0.0, 0.0], [4000.0, 0.0]),
            ([4000.0, 0.0], [4000.0, 4000.0]),
            ([4000.0, 4000.0], [0.0, 4000.0]),
            ([0.0, 4000.0], [0.0, 0.0]),
        ] {
            let edit = json!({
                "kind": "addWall",
                "levelId": level,
                "start": start,
                "end": end,
                "thicknessMm": 200.0,
                "heightMm": 2500.0,
            });
            let text = serde_json::to_vec(&edit).unwrap();
            let mut buf = DomowikBuf {
                data: std::ptr::null_mut(),
                len: 0,
                token: 0,
            };
            assert_eq!(
                unsafe { domowik_plan_edit(h, text.as_ptr(), text.len() as u64, &mut buf) },
                status::OK
            );
            assert_eq!(domowik_buffer_free(buf.token), status::OK);
        }

        let base_scene = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let token = base_scene["sceneToken"].as_u64().unwrap();
        let pose_version = base_scene["poseVersion"].as_u64().unwrap();

        // 1. Hover a parametric counter/sideboard cabinet in 3D view: must render its true parametric mesh ghost!
        let mut cab_spec =
            domowik_format::ParametricAsset::from_archetype("sideboard", Some("compact-sideboard"))
                .unwrap();
        cab_spec.set_dimensions_mm(900.0, 600.0, 900.0);
        let cab_key = cab_spec.geometry_key();
        let cab_height = cab_spec.dimensions_mm()[2];
        let cab_spec_json = serde_json::to_value(&cab_spec).unwrap();
        let hover = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": token,
                "poseVersion": pose_version,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "parametricSpec": cab_spec_json,
                "preview": true,
            }),
        )
        .unwrap();
        assert_eq!(hover["ghostChanged"], true);
        let ghost_scene = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": true,
                "sceneToken": token,
            }),
        )
        .unwrap();
        let ghost_node = ghost_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "ghost:placement")
            .expect("parametric ghost node present");
        assert_eq!(ghost_node["mesh"], json!(cab_key));
        {
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            assert!(locked.scene_preview_models.contains(&cab_key));
            assert!(!locked.scene_parametric_keys.contains(&cab_key));
        }

        // 2. Commit placing the parametric cabinet via placement3d on the room center.
        let placed_cab = request(
            h,
            json!({
                "kind": "placeParametric",
                "spec": cab_spec_json,
                "levelId": level,
                "displayName": "Counter Cabinet",
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": ghost_scene["sceneToken"],
                    "poseVersion": ghost_scene["poseVersion"],
                    "originM": [0.0, 5.0, 0.0],
                    "direction": [0.0, -1.0, 0.0],
                }
            }),
        )
        .unwrap();
        assert_eq!(placed_cab["surface"], "floor");
        let cab_id = placed_cab["instanceId"].as_str().unwrap().to_owned();

        // 3. Place a parametric desk at plan [3000, 2000] (world x=+1.0, z=0.0).
        let desk_spec =
            domowik_format::ParametricAsset::from_archetype("desk", Some("standard-desk")).unwrap();
        let desk_height = desk_spec.dimensions_mm()[2];
        let desk_placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "spec": serde_json::to_value(&desk_spec).unwrap(),
                "levelId": level,
                "positionMm": [3000.0, 2000.0],
                "displayName": "Office Desk",
            }),
        )
        .unwrap();
        assert!(desk_placed["instanceId"].as_str().is_some());

        // 4. Import microwave & monitor GLBs, then refresh scene (promotes cab_key to
        //    scene_parametric_keys) and place them directly onto the parametric tops!
        let micro_digest = import(h, "microwave.glb", &test_box_glb(0.52, 0.40, 0.30)).unwrap()
            ["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let monitor_digest = import(h, "monitor.glb", &test_box_glb(0.61, 0.22, 0.45)).unwrap()
            ["digest"]
            .as_str()
            .unwrap()
            .to_owned();

        let scene = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        {
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            assert!(locked.scene_parametric_keys.contains(&cab_key));
            assert!(locked.scene_preview_models.is_empty());
        }
        let s_tok = scene["sceneToken"].as_u64().unwrap();
        let s_pv = scene["poseVersion"].as_u64().unwrap();
        let origin = [
            scene["originMm"][0].as_f64().unwrap(),
            scene["originMm"][1].as_f64().unwrap(),
        ];

        let cab_wx = (2000.0 - origin[0]) / 1000.0;
        let cab_wz = -(2000.0 - origin[1]) / 1000.0;
        let placed_micro = request(
            h,
            json!({
                "kind": "place",
                "digest": micro_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": s_tok,
                    "poseVersion": s_pv,
                    "originM": [cab_wx, 3.0, cab_wz],
                    "direction": [0.0, -1.0, 0.0],
                }
            }),
        )
        .unwrap();
        assert_eq!(placed_micro["surface"], "assetTop");
        let micro_id = placed_micro["instanceId"].as_str().unwrap().to_owned();

        let scene2 = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let s2_tok = scene2["sceneToken"].as_u64().unwrap();
        let s2_pv = scene2["poseVersion"].as_u64().unwrap();
        let o2 = [
            scene2["originMm"][0].as_f64().unwrap(),
            scene2["originMm"][1].as_f64().unwrap(),
        ];
        let desk_wx = (3000.0 - o2[0]) / 1000.0;
        let desk_wz = -(2000.0 - o2[1]) / 1000.0;
        let placed_monitor = request(
            h,
            json!({
                "kind": "place",
                "digest": monitor_digest,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": s2_tok,
                    "poseVersion": s2_pv,
                    "originM": [desk_wx, 3.0, desk_wz],
                    "direction": [0.0, -1.0, 0.0],
                }
            }),
        )
        .unwrap();
        assert_eq!(placed_monitor["surface"], "assetTop");
        let monitor_id = placed_monitor["instanceId"].as_str().unwrap().to_owned();

        let listed = request(h, json!({"kind": "list"})).unwrap();
        let find_elev = |id: &str| {
            listed["instances"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["id"] == id)
                .unwrap()["pose3d"][0]
                .as_f64()
                .unwrap()
        };
        assert!(
            (find_elev(&micro_id) - cab_height).abs() <= 2.0,
            "expected microwave on parametric cabinet top ({cab_height} mm), got {}",
            find_elev(&micro_id)
        );
        assert!(
            (find_elev(&monitor_id) - desk_height).abs() <= 2.0,
            "expected monitor on parametric desk top ({desk_height} mm), got {}",
            find_elev(&monitor_id)
        );

        // Save, reopen, and confirm exact elevations + undo cleanly remove the monitor.
        let path = std::env::temp_dir().join(format!("domowik-wp11-{}.domo", Uuid::now_v7()));
        let path_cstr = std::ffi::CString::new(path.to_string_lossy().as_ref()).unwrap();
        assert_eq!(
            unsafe { domowik_plan_save(h, path_cstr.as_ptr()) },
            status::OK
        );
        let mut reopened = 0u64;
        assert_eq!(
            unsafe { domowik_plan_open(path_cstr.as_ptr(), &mut reopened) },
            status::OK
        );
        let reopened_list = request(reopened, json!({"kind": "list"})).unwrap();
        let reopened_micro_elev = reopened_list["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == micro_id)
            .unwrap()["pose3d"][0]
            .as_f64()
            .unwrap();
        assert!((reopened_micro_elev - cab_height).abs() <= 2.0);
        assert!(reopened_list["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == cab_id));
        assert_eq!(domowik_plan_close(reopened), status::OK);
        let _ = std::fs::remove_file(&path);

        let mut undo_out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(unsafe { domowik_plan_undo(h, &mut undo_out) }, status::OK);
        assert_eq!(domowik_buffer_free(undo_out.token), status::OK);
        let after_undo = request(h, json!({"kind": "list"})).unwrap();
        assert!(after_undo["instances"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != monitor_id));

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn placement3d_parametric_defaults_rug_thickness_keep_warm_and_cache_recovery() {
        let (h, level) = create();
        // Closed 4 m × 4 m room.
        for (start, end) in [
            ([0.0, 0.0], [4000.0, 0.0]),
            ([4000.0, 0.0], [4000.0, 4000.0]),
            ([4000.0, 4000.0], [0.0, 4000.0]),
            ([0.0, 4000.0], [0.0, 0.0]),
        ] {
            let edit = json!({
                "kind": "addWall",
                "levelId": level,
                "start": start,
                "end": end,
                "thicknessMm": 200.0,
                "heightMm": 2500.0,
            });
            let text = serde_json::to_vec(&edit).unwrap();
            let mut buf = DomowikBuf {
                data: std::ptr::null_mut(),
                len: 0,
                token: 0,
            };
            assert_eq!(
                unsafe { domowik_plan_edit(h, text.as_ptr(), text.len() as u64, &mut buf) },
                status::OK
            );
            assert_eq!(domowik_buffer_free(buf.token), status::OK);
        }

        let s0 = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let tok0 = s0["sceneToken"].as_u64().unwrap();
        let pv0 = s0["poseVersion"].as_u64().unwrap();

        // 1. Curtain preview without explicit defaultAttachment MUST reject open ground
        //    just like commit (single Rust parametric default resolver).
        let curtain = domowik_format::ParametricAsset::from_archetype("curtain", None).unwrap();
        let curtain_json = serde_json::to_value(&curtain).unwrap();
        let curtain_ground = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": tok0,
                "poseVersion": pv0,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "parametricSpec": curtain_json,
            }),
        )
        .unwrap();
        assert!(
            curtain_ground["target"].is_null(),
            "curtain preview on open ground must reject identically to commit"
        );

        // 2. Parametric 40 mm rug previews and commits with exact 40 mm thickness.
        let mut rug = domowik_format::ParametricAsset::from_archetype("rug", None).unwrap();
        rug.set_dimensions_mm(2000.0, 1400.0, 40.0);
        let rug_json = serde_json::to_value(&rug).unwrap();
        let rug_prev = request(
            h,
            json!({
                "kind": "placement3d",
                "levelIds": [level],
                "activeLevelId": level,
                "sceneToken": tok0,
                "poseVersion": pv0,
                "originM": [0.0, 5.0, 0.0],
                "direction": [0.0, -1.0, 0.0],
                "parametricSpec": rug_json,
                "preview": true,
            }),
        )
        .unwrap();
        assert_eq!(rug_prev["target"]["attachment"]["thicknessMm"], json!(40.0));
        assert_eq!(rug_prev["target"]["previewFootprintMm"][2], json!(40.0));

        // 3. Flutter click sequence: clearPlacementPreview { keepWarm: true } hides the
        //    visible ghost immediately while keeping the warm parametric mesh resident
        //    across an intermediate poseOnly redraw until placeParametric promotes it.
        let ghost_scene = request(
            h,
            json!({"kind": "scene", "levelIds": [level], "poseOnly": true, "sceneToken": tok0}),
        )
        .unwrap();
        let rug_key = rug.geometry_key();
        let seq = rug_prev["ghostSeq"].as_u64().unwrap();
        assert_eq!(
            request(
                h,
                json!({"kind": "clearPlacementPreview", "ifSeq": seq, "keepWarm": true})
            )
            .unwrap()["changed"],
            json!(true)
        );
        let mid_scene = request(
            h,
            json!({"kind": "scene", "levelIds": [level], "poseOnly": true, "sceneToken": ghost_scene["sceneToken"]}),
        )
        .unwrap();
        assert!(mid_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["id"] != "ghost:placement"));
        {
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            assert!(
                locked.scene_models.contains_key(&rug_key),
                "keepWarm clear must keep mesh warm across pre-commit redraw"
            );
        }
        let placed_rug = request(
            h,
            json!({
                "kind": "placeParametric",
                "spec": rug_json,
                "levelId": level,
                "placement3d": {
                    "levelIds": [level],
                    "activeLevelId": level,
                    "sceneToken": ghost_scene["sceneToken"],
                    "poseVersion": ghost_scene["poseVersion"],
                    "originM": [0.0, 5.0, 0.0],
                    "direction": [0.0, -1.0, 0.0],
                }
            }),
        )
        .unwrap();
        let rug_id = placed_rug["instanceId"].as_str().unwrap().to_owned();
        let rug_inst = placed_rug["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == rug_id)
            .unwrap();
        assert_eq!(rug_inst["attachment"]["thicknessMm"], json!(40.0));
        let _ = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        {
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            assert!(locked.scene_parametric_keys.contains(&rug_key));
            assert!(locked.scene_preview_models.is_empty());
        }

        // 4. 128 MiB cache recovery: fill cache to within ~4 KiB of 128 MiB using
        //    textured GLBs, place a sideboard (budget miss -> placeholder cube),
        //    delete the heavy GLBs, and verify the next scene evicts the deleted
        //    GLBs and renders the real sideboard mesh.
        request(h, json!({"kind": "delete", "instanceId": rug_id})).unwrap();
        let make_png = |w: u32, h: u32| -> Vec<u8> {
            let mut png_bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                w,
                h,
                image::Rgba([80, 120, 160, 255]),
            ))
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();
            png_bytes.into_inner()
        };
        let png_full = make_png(2048, 2048);
        let png_tail = make_png(2048, 2047);
        let make_heavy_glb = |idx: usize, png: &[u8]| -> Vec<u8> {
            let w = 0.6 + idx as f32 * 0.02;
            let positions: [[f32; 3]; 4] = [
                [-w / 2.0, 0.0, -0.3],
                [w / 2.0, 0.0, -0.3],
                [w / 2.0, 0.4, 0.3],
                [-w / 2.0, 0.4, 0.3],
            ];
            let uvs: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
            let pos_b: Vec<u8> = positions
                .iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            let uv_b: Vec<u8> = uvs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
            let idx_b: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
            let mut bin = Vec::new();
            let mut views = Vec::new();
            let mut push = |data: &[u8]| {
                bin.resize(bin.len().next_multiple_of(4), 0);
                let id = views.len();
                views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()}));
                bin.extend_from_slice(data);
                id
            };
            let v_pos = push(&pos_b);
            let v_uv = push(&uv_b);
            let v_idx = push(&idx_b);
            let v_img = push(png);
            let j = json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": bin.len()}],
                "bufferViews": views,
                "accessors": [
                    {"bufferView": v_pos, "componentType": 5126, "count": 4, "type": "VEC3"},
                    {"bufferView": v_uv, "componentType": 5126, "count": 4, "type": "VEC2"},
                    {"bufferView": v_idx, "componentType": 5123, "count": 6, "type": "SCALAR"},
                ],
                "images": [{"bufferView": v_img, "mimeType": "image/png"}],
                "textures": [{"source": 0}],
                "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
                "meshes": [{"primitives": [{
                    "attributes": {"POSITION": 0, "TEXCOORD_0": 1},
                    "indices": 2,
                    "material": 0
                }]}],
                "nodes": [{"mesh": 0}],
                "scenes": [{"nodes": [0]}],
                "scene": 0,
            });
            crate::texture_fixture::pack(&j, &bin)
        };
        let mut heavy_ids = Vec::new();
        for i in 0..8 {
            let png_ref = if i < 7 { &png_full } else { &png_tail };
            let d = import(h, &format!("heavy_{i}.glb"), &make_heavy_glb(i, png_ref)).unwrap()
                ["digest"]
                .as_str()
                .unwrap()
                .to_owned();
            let placed = request(
                h,
                json!({
                    "kind": "place",
                    "digest": d,
                    "levelId": level,
                    "positionMm": [500.0 + (i as f64) * 300.0, 500.0],
                }),
            )
            .unwrap();
            heavy_ids.push(placed["instanceId"].as_str().unwrap().to_owned());
        }
        let _ = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();

        let sideboard =
            domowik_format::ParametricAsset::from_archetype("sideboard", Some("compact-sideboard"))
                .unwrap();
        let sb_key = sideboard.geometry_key();
        let sb_placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "spec": serde_json::to_value(&sideboard).unwrap(),
                "levelId": level,
                "positionMm": [2000.0, 3000.0],
            }),
        )
        .unwrap();
        let sb_id = sb_placed["instanceId"].as_str().unwrap().to_owned();
        let full_scene = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let full_sb_mesh = full_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == sb_id)
            .unwrap()["mesh"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(full_sb_mesh, "builtin:cube");

        // Delete all 8 heavy GLBs -> unused GLB meshes are evicted and sideboard recovers its real mesh!
        for hid in heavy_ids {
            request(h, json!({"kind": "delete", "instanceId": hid})).unwrap();
        }
        let recovered_scene = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        let recovered_sb_mesh = recovered_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == sb_id)
            .unwrap()["mesh"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            recovered_sb_mesh, sb_key,
            "sideboard must recover real parametric mesh once heavy GLBs are deleted"
        );

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn parametric_wardrobe_lifecycle_scene_eviction_copy_paste_and_replace_model() {
        let (h, level_id) = create();

        // Discover parametric catalog.
        let catalog = request(h, json!({"kind": "parametricCatalog"})).unwrap();
        assert!(catalog["archetypes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == "wardrobe"));

        // Place a double parametric wardrobe.
        let placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "archetype": "wardrobe",
                "preset": "double",
                "levelId": level_id,
                "positionMm": [1500.0, 900.0],
                "displayName": "Master Wardrobe"
            }),
        )
        .unwrap();
        let id = placed["instanceId"].as_str().unwrap().to_owned();
        let inst = placed["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == id)
            .unwrap();
        assert_eq!(inst["sourceKind"], "parametric");
        assert!(inst["digest"].is_null());
        assert!(inst["renderKey"]
            .as_str()
            .unwrap()
            .starts_with("parametric:"));
        assert_eq!(inst["dimensionsMm"], json!([1200.0, 600.0]));
        assert_eq!(inst["heightMm"], json!(2100.0));
        assert_eq!(inst["parametricSummary"]["resolvedDoors"], 2);
        assert!(!inst["planSymbol"]["lines"].as_array().unwrap().is_empty());

        // Materials, preview, thumbnail, and 3D scene all work natively on parametric assets.
        let mats = request(h, json!({"kind": "materials", "instanceId": id})).unwrap();
        assert!(mats.as_array().unwrap().len() >= 3);
        let prev = request(
            h,
            json!({"kind": "preview", "instanceId": id, "materialColors": {"doors": "#704E36"}}),
        )
        .unwrap();
        assert!(!prev["png"].as_array().unwrap().is_empty());
        let thumb = request(h, json!({"kind": "thumbnail", "spec": inst["parametric"]})).unwrap();
        assert!(!thumb["png"].as_array().unwrap().is_empty());
        let scene = request(h, json!({"kind": "scene", "levelIds": [level_id]})).unwrap();
        assert!(scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == id));

        // Update parametric width & sliding style -> old parametric geometry key is evicted on scene rebuild!
        let mut next_spec = inst["parametric"].clone();
        next_spec["widthMm"] = json!(2200.0);
        next_spec["doorMechanism"] = json!("sliding");
        next_spec["bottomDrawers"] = json!(2);
        let updated = request(
            h,
            json!({"kind": "updateParametric", "instanceId": id, "spec": next_spec}),
        )
        .unwrap();
        let upd_inst = updated["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == id)
            .unwrap();
        assert_eq!(upd_inst["dimensionsMm"], json!([2200.0, 600.0]));
        assert_eq!(upd_inst["parametricSummary"]["resolvedDoors"], 3);

        let _ = request(h, json!({"kind": "scene", "levelIds": [level_id]})).unwrap();
        {
            let (entry, _lease) = resolve(h).unwrap();
            let locked = entry.lock().unwrap();
            assert_eq!(
                locked.scene_parametric_keys.len(),
                1,
                "stale parametric mesh keys must be evicted after resize"
            );
        }

        // Copy & paste works on an unsaved plan with zero embedded blobs!
        request(
            h,
            json!({"kind": "copy", "instanceIds": [id], "referenceId": id}),
        )
        .unwrap();
        let pasted = request(
            h,
            json!({"kind": "paste", "levelId": level_id, "positionMm": [4000.0, 900.0]}),
        )
        .unwrap();
        assert_eq!(pasted["instances"].as_array().unwrap().len(), 2);

        // Import a GLB and replace the original parametric wardrobe with it, then undo back!
        let glb = physical_glb(1.0);
        let name = b"custom.glb";
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(
            unsafe {
                domowik_plan_import_model(
                    h,
                    name.as_ptr(),
                    name.len() as u64,
                    glb.as_ptr(),
                    glb.len() as u64,
                    &mut out,
                )
            },
            status::OK
        );
        let imported: Value = serde_json::from_slice(unsafe {
            std::slice::from_raw_parts(out.data, out.len as usize)
        })
        .unwrap();
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        let digest = imported["digest"].as_str().unwrap().to_owned();

        let replaced = request(
            h,
            json!({
                "kind": "replaceSource",
                "instanceId": id,
                "targetKind": "model",
                "digest": digest,
                "sizing": "keepCurrent",
                "rotationDeltaDeg": 90.0
            }),
        )
        .unwrap();
        let rep_inst = replaced["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == id)
            .unwrap();
        assert_eq!(rep_inst["sourceKind"], "model");
        assert_eq!(rep_inst["digest"], digest);
        assert_eq!(rep_inst["dimensionsMm"], json!([2200.0, 600.0]));

        // Single undo restores the parametric wardrobe verbatim.
        let mut undo_out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(unsafe { domowik_plan_undo(h, &mut undo_out) }, status::OK);
        assert_eq!(domowik_buffer_free(undo_out.token), status::OK);
        let after_undo = request(h, json!({"kind": "list"})).unwrap();
        let restored = after_undo["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == id)
            .unwrap();
        assert_eq!(restored["sourceKind"], "parametric");
        assert!(restored["digest"].is_null());

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn parametric_edge_resize_preview_transform_only_commit_and_undo() {
        let (h, level_id) = create();
        let placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "archetype": "wardrobe",
                "preset": "double-wardrobe",
                "levelId": level_id,
                "positionMm": [2000.0, 1500.0],
                "rotationDeg": 0.0,
            }),
        )
        .unwrap();
        let id = placed["instanceId"].as_str().unwrap().to_owned();

        // Prime baseline 3D scene cache.
        let base_scene = request(h, json!({"kind": "scene", "levelIds": [level_id]})).unwrap();
        let token = base_scene["sceneToken"].as_u64().unwrap();
        let (builds_before, keys_before) = {
            let (entry, _lease) = resolve(h).unwrap();
            let locked = entry.lock().unwrap();
            (locked.scene_builds, locked.scene_parametric_keys.len())
        };
        assert_eq!(keys_before, 1);

        // Drag Right edge out from x=2600 to x=3000 -> width 1200 -> 1600, center x=2200.
        let preview = request(
            h,
            json!({
                "kind": "resizeParametricPreview",
                "instanceId": id,
                "edge": "right",
                "pointerMm": [3000.0, 1500.0],
                "snapMm": 10.0,
            }),
        )
        .unwrap();
        assert_eq!(preview["dimensionsMm"], json!([1600.0, 600.0, 2100.0]));
        assert_eq!(preview["positionMm"], json!([2200.0, 1500.0]));

        // Transform-only 3D live preview must NOT rebuild the scene or generate extra parametric meshes!
        let pose_scene = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level_id],
                "poseOnly": true,
                "sceneToken": token,
            }),
        )
        .unwrap();
        assert_eq!(pose_scene["instanceOnly"], true);
        {
            let (entry, _lease) = resolve(h).unwrap();
            let locked = entry.lock().unwrap();
            assert_eq!(locked.scene_builds, builds_before);
            assert_eq!(locked.scene_parametric_keys.len(), 1);
            assert!(locked.pose_scene_updates >= 1);
        }

        // Clearing preview restores committed pose untouched.
        request(h, json!({"kind": "clearPosePreview"})).unwrap();
        let after_clear = request(h, json!({"kind": "list"})).unwrap();
        assert_eq!(
            after_clear["instances"][0]["dimensionsMm"],
            json!([1200.0, 600.0])
        );

        // Commit edge resize in one atomic undoable batch.
        let committed = request(
            h,
            json!({
                "kind": "resizeParametricCommit",
                "instanceId": id,
                "edge": "right",
                "pointerMm": [3000.0, 1500.0],
                "snapMm": 10.0,
            }),
        )
        .unwrap();
        assert_eq!(
            committed["instances"][0]["dimensionsMm"],
            json!([1600.0, 600.0])
        );
        assert_eq!(
            committed["instances"][0]["positionMm"],
            json!([2200.0, 1500.0])
        );
        assert_eq!(
            committed["instances"][0]["parametricSummary"]["resolvedDoors"],
            3
        );

        // Single undo reverts both dimensions and position.
        let mut undo_out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(unsafe { domowik_plan_undo(h, &mut undo_out) }, status::OK);
        assert_eq!(domowik_buffer_free(undo_out.token), status::OK);
        let after_undo = request(h, json!({"kind": "list"})).unwrap();
        assert_eq!(
            after_undo["instances"][0]["dimensionsMm"],
            json!([1200.0, 600.0])
        );
        assert_eq!(
            after_undo["instances"][0]["positionMm"],
            json!([2000.0, 1500.0])
        );

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn parametric_cold_resize_scene_restores_shadow_and_atomic_preset_colors() {
        let (h, level_id) = create();
        let placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "archetype": "wardrobe",
                "preset": "double-wardrobe",
                "levelId": level_id,
                "positionMm": [2000.0, 1500.0],
                "rotationDeg": 0.0,
                "materialColors": {"doors": "#704E36"},
            }),
        )
        .unwrap();
        let id = placed["instanceId"].as_str().unwrap().to_owned();
        assert_eq!(
            placed["instances"][0]["materialColors"],
            json!({"doors": "#704E36"})
        );
        let committed_key = placed["instances"][0]["renderKey"]
            .as_str()
            .unwrap()
            .to_owned();

        // Start drag BEFORE any 3D scene has been built (cold cache).
        request(
            h,
            json!({
                "kind": "resizeParametricPreview",
                "instanceId": id,
                "edge": "right",
                "pointerMm": [3000.0, 1500.0],
                "snapMm": 10.0,
            }),
        )
        .unwrap();

        // Build 3D scene cold during drag: must only cache committed_key (never preview key).
        let drag_scene = request(h, json!({"kind": "scene", "levelIds": [level_id]})).unwrap();
        let token = drag_scene["sceneToken"].as_u64().unwrap();
        {
            let (entry, _lease) = resolve(h).unwrap();
            let locked = entry.lock().unwrap();
            assert_eq!(locked.scene_parametric_keys.len(), 1);
            assert!(locked.scene_parametric_keys.contains(&committed_key));
        }

        // Cancel drag (Escape -> clearPosePreview) and fetch poseOnly scene.
        request(h, json!({"kind": "clearPosePreview"})).unwrap();
        let after_cancel_pose = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level_id],
                "poseOnly": true,
                "sceneToken": token,
            }),
        )
        .unwrap();
        // Force a fresh scene build to compare authoritative committed node + shadow matrices.
        let fresh_scene = request(h, json!({"kind": "scene", "levelIds": [level_id]})).unwrap();
        let shadow_id = format!("shadow:{id}");
        let find_node = |scene: &Value, nid: &str| {
            let origin = scene["originMm"].as_array().unwrap();
            let ox = origin[0].as_f64().unwrap() / 1000.0;
            let oy = origin[1].as_f64().unwrap() / 1000.0;
            let m: Vec<f64> = scene["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["id"] == nid)
                .unwrap()["matrix"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            // Compare rotation/scale basis and world-space translation (originMm + matrix translation).
            (
                m[0..12].to_vec(),
                ((ox + m[12]) * 1000.0).round() as i64,
                (m[13] * 1000.0).round() as i64,
                ((oy - m[14]) * 1000.0).round() as i64,
            )
        };
        assert_eq!(
            find_node(&after_cancel_pose, &id),
            find_node(&fresh_scene, &id)
        );
        assert_eq!(
            find_node(&after_cancel_pose, &shadow_id),
            find_node(&fresh_scene, &shadow_id)
        );

        // Apply a preset with empty colors in ONE atomic updateParametric request:
        // clears prior colors and updates spec in 1 undo step.
        let mut next_spec = placed["instances"][0]["parametric"].clone();
        next_spec["widthMm"] = json!(1600.0);
        let updated = request(
            h,
            json!({
                "kind": "updateParametric",
                "instanceId": id,
                "spec": next_spec,
                "materialColors": {},
            }),
        )
        .unwrap();
        assert_eq!(
            updated["instances"][0]["dimensionsMm"],
            json!([1600.0, 600.0])
        );
        assert_eq!(updated["instances"][0]["materialColors"], json!({}));

        // Single undo restores BOTH previous width AND previous doors color!
        let mut undo_out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(unsafe { domowik_plan_undo(h, &mut undo_out) }, status::OK);
        assert_eq!(domowik_buffer_free(undo_out.token), status::OK);
        let restored = request(h, json!({"kind": "list"})).unwrap();
        assert_eq!(
            restored["instances"][0]["dimensionsMm"],
            json!([1200.0, 600.0])
        );
        assert_eq!(
            restored["instances"][0]["materialColors"],
            json!({"doors": "#704E36"})
        );

        // One more single undo removes the placed colored wardrobe completely!
        assert_eq!(unsafe { domowik_plan_undo(h, &mut undo_out) }, status::OK);
        assert_eq!(domowik_buffer_free(undo_out.token), status::OK);
        let empty = request(h, json!({"kind": "list"})).unwrap();
        assert!(empty["instances"].as_array().unwrap().is_empty());

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn parametric_stress_cache_dedup_and_mixed_glb_budget() {
        let (h, level_id) = create();

        // Embed one static GLB model alongside parametric instances.
        let glb = physical_glb(1.0);
        let name = b"stress_imported.glb";
        let mut out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(
            unsafe {
                domowik_plan_import_model(
                    h,
                    name.as_ptr(),
                    name.len() as u64,
                    glb.as_ptr(),
                    glb.len() as u64,
                    &mut out,
                )
            },
            status::OK
        );
        let imported: Value = serde_json::from_slice(unsafe {
            std::slice::from_raw_parts(out.data, out.len as usize)
        })
        .unwrap();
        assert_eq!(domowik_buffer_free(out.token), status::OK);
        let digest = imported["digest"].as_str().unwrap().to_owned();

        // Batch-insert 200 identical wardrobes + 50 distinct bookcases + 5 imported GLBs directly.
        {
            let (entry, _lease) = resolve(h).unwrap();
            let mut locked = entry.lock().unwrap();
            let mut ops = Vec::with_capacity(255);
            let shared_spec = domowik_format::ParametricAsset::from_archetype(
                "wardrobe",
                Some("double-wardrobe"),
            )
            .unwrap();
            for i in 0..200 {
                let (_, mut one) = domowik_edit::furniture::place_parametric(
                    locked.session().document(),
                    level_id,
                    shared_spec.clone(),
                    [(i % 20) as f64 * 1500.0, (i / 20) as f64 * 1500.0],
                    0.0,
                    None,
                    None,
                    None,
                )
                .unwrap();
                ops.append(&mut one);
            }
            for i in 0..50 {
                let mut unique = domowik_format::ParametricAsset::from_archetype(
                    "bookcase",
                    Some("tall-bookcase"),
                )
                .unwrap();
                unique.set_dimensions_mm(600.0 + (i as f64) * 30.0, 320.0, 2000.0);
                let (_, mut one) = domowik_edit::furniture::place_parametric(
                    locked.session().document(),
                    level_id,
                    unique,
                    [
                        (i % 10) as f64 * 2500.0,
                        20_000.0 + (i / 10) as f64 * 1000.0,
                    ],
                    0.0,
                    None,
                    None,
                    None,
                )
                .unwrap();
                ops.append(&mut one);
            }
            let parsed_digest = domowik_format::AssetDigest::new(digest.clone()).unwrap();
            for i in 0..5 {
                let inst = AssetInstance {
                    id: Uuid::now_v7(),
                    level_id,
                    source: domowik_format::AssetSource::Model {
                        digest: parsed_digest.clone(),
                    },
                    transform: domowik_format::InstanceTransform {
                        translation_mm: [(i as f64) * 1500.0, 35_000.0],
                        scale_uniform: 1.0,
                        rotation_deg: 0.0,
                        unknown: Default::default(),
                    },
                    display_name: Some("Imported GLB".into()),
                    attachment: Some(domowik_format::AssetAttachment::Floor),
                    role: None,
                    unknown: Default::default(),
                };
                ops.push(Operation::create(Entity::AssetInstance(inst)));
            }
            locked.session_mut().unwrap().commit(ops).unwrap();
        }

        let scene = request(h, json!({"kind": "scene", "levelIds": [level_id]})).unwrap();
        assert!(scene["nodes"].as_array().unwrap().len() >= 255);
        {
            let (entry, _lease) = resolve(h).unwrap();
            let locked = entry.lock().unwrap();
            // 200 identical wardrobes share 1 key + 50 distinct bookcases = 51 parametric keys!
            assert_eq!(locked.scene_parametric_keys.len(), 51);
            let total_bytes: usize = locked.scene_models.values().map(|m| m.cache_bytes()).sum();
            assert!(
                total_bytes < 128 * 1024 * 1024,
                "mixed stress cache exceeded 128 MiB: {total_bytes} bytes"
            );
        }

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn parametric_pick_skips_l_sectional_cutout_round_corners_and_low_wall_snap() {
        let (h, level_id) = create();

        // Place a left-sectional rotated 37° at (3000, 3000).
        let placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "archetype": "sofa",
                "preset": "left-sectional",
                "levelId": level_id,
                "positionMm": [3000.0, 3000.0],
                "rotationDeg": 37.0,
            }),
        )
        .unwrap();
        let sofa_id = placed["instanceId"].as_str().unwrap().to_owned();
        let (sin, cos) = 37.0_f64.to_radians().sin_cos();
        let to_world =
            |lx: f64, ly: f64| [3000.0 + cos * lx - sin * ly, 3000.0 + sin * lx + cos * ly];

        // Point inside the open front-right cutout (local x=+600, y=+550) MUST NOT hit at radius 0.
        let cutout_pt = to_world(600.0, 550.0);
        let miss = request(
            h,
            json!({
                "kind": "hit",
                "levelId": level_id,
                "pointMm": cutout_pt,
                "radiusMm": 0.0,
            }),
        )
        .unwrap();
        assert!(
            miss.as_array().unwrap().is_empty(),
            "cutout must not register a hit: {miss}"
        );

        // Point on the left chaise wing (local x=-850, y=+550) MUST hit!
        let chaise_pt = to_world(-850.0, 550.0);
        let hit = request(
            h,
            json!({
                "kind": "hit",
                "levelId": level_id,
                "pointMm": chaise_pt,
                "radiusMm": 0.0,
            }),
        )
        .unwrap();
        assert_eq!(hit.as_array().unwrap().len(), 1);
        assert_eq!(hit[0]["entityId"], json!(sofa_id));

        // Round table (1000 mm diameter) at (7000, 3000): corner at (7430, 3430) MUST miss!
        let round_placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "archetype": "table",
                "preset": "round-dining-table",
                "levelId": level_id,
                "positionMm": [7000.0, 3000.0],
            }),
        )
        .unwrap();
        let table_id = round_placed["instanceId"].as_str().unwrap().to_owned();
        let mut table_spec =
            domowik_format::ParametricAsset::from_archetype("table", Some("round-dining-table"))
                .unwrap();
        table_spec.set_dimensions_mm(1000.0, 1000.0, 750.0);
        request(
            h,
            json!({
                "kind": "updateParametric",
                "instanceId": table_id,
                "spec": table_spec,
            }),
        )
        .unwrap();
        let corner_miss = request(
            h,
            json!({
                "kind": "hit",
                "levelId": level_id,
                "pointMm": [7430.0, 3430.0],
                "radiusMm": 0.0,
            }),
        )
        .unwrap();
        assert!(
            corner_miss.as_array().unwrap().is_empty(),
            "round table bounding corner must not hit: {corner_miss}"
        );
        let resize_preview = request(
            h,
            json!({
                "kind": "resizeParametricPreview",
                "instanceId": sofa_id,
                "edge": "right",
                "pointerMm": to_world(1500.0, 0.0),
                "snapMm": 10.0,
            }),
        )
        .unwrap();
        assert_eq!(resize_preview["outline"].as_array().unwrap().len(), 6);

        // Mirror dropped near a 900 mm low partition must NOT attach above the wall (1200 mm).
        {
            let (entry, _lease) = resolve(h).unwrap();
            let mut locked = entry.lock().unwrap();
            let low_wall = domowik_format::Wall::new(
                level_id,
                domowik_format::Point::new(0.0, 0.0),
                domowik_format::Point::new(3000.0, 0.0),
                120.0,
                900.0,
            );
            locked
                .session_mut()
                .unwrap()
                .commit(vec![Operation::create(Entity::Wall(low_wall))])
                .unwrap();
        }
        let mirror_placed = request(
            h,
            json!({
                "kind": "placeParametric",
                "archetype": "wall-decor",
                "preset": "wall-mirror",
                "levelId": level_id,
                "positionMm": [1500.0, 180.0],
            }),
        )
        .unwrap();
        let mirror_id = Uuid::parse_str(mirror_placed["instanceId"].as_str().unwrap()).unwrap();
        {
            let (entry, _lease) = resolve(h).unwrap();
            let locked = entry.lock().unwrap();
            let mirror = locked
                .session()
                .document()
                .asset_instance(mirror_id)
                .unwrap();
            assert!(
                !matches!(
                    mirror.attachment,
                    Some(domowik_format::AssetAttachment::Wall { .. })
                ),
                "mirror must not mount at 1200 mm on a 900 mm partition: {:?}",
                mirror.attachment
            );
        }
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn placeholder_instance_exposes_editable_default_color_material() {
        let (h, level_id) = create();
        let placeholder_id = Uuid::now_v7();
        {
            let (entry, _lease) = resolve(h).unwrap();
            let mut locked = entry.lock().unwrap();
            let inst = AssetInstance {
                id: placeholder_id,
                level_id,
                source: domowik_format::AssetSource::Placeholder,
                transform: domowik_format::InstanceTransform {
                    translation_mm: [1200.0, 1200.0],
                    scale_uniform: 1.0,
                    rotation_deg: 0.0,
                    unknown: Default::default(),
                },
                display_name: Some("Arc Floor Lamp".into()),
                attachment: Some(domowik_format::AssetAttachment::Floor),
                role: Some(domowik_format::AssetRole::LampFloor),
                unknown: serde_json::Map::from_iter([
                    ("editorFootprintMm".into(), json!([360.0, 360.0])),
                    ("editorHeightMm".into(), json!(1600.0)),
                ]),
            };
            locked
                .session_mut()
                .unwrap()
                .commit(vec![Operation::create(Entity::AssetInstance(inst))])
                .unwrap();
        }

        let mats = request(
            h,
            json!({
                "kind": "materials",
                "instanceId": placeholder_id,
            }),
        )
        .unwrap();
        let list = mats.as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["key"], "default");

        // Editing the placeholder's default color succeeds and persists!
        let colored = request(
            h,
            json!({
                "kind": "colors",
                "instanceId": placeholder_id,
                "materialColors": { "default": "#D4AF6A" },
            }),
        )
        .unwrap();
        assert_eq!(
            colored["instances"][0]["materialColors"],
            json!({ "default": "#D4AF6A" })
        );
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn committed_asset_move_and_rotate_uses_incremental_path_without_rebuilding_scene() {
        let (h, level) = create();
        // Build a closed 4-wall room with a door opening.
        let w0 = Uuid::now_v7();
        let w1 = Uuid::now_v7();
        let w2 = Uuid::now_v7();
        let w3 = Uuid::now_v7();
        let door = Uuid::now_v7();
        execute(
            h,
            json!({"operations":[
                {"kind":"createEntity","operationId":Uuid::now_v7(),"entityId":w0,
                 "entity":{"type":"wall","id":w0,"levelId":level,
                 "startMm":[0,0],"endMm":[6000,0],"thicknessMm":200,"heightMm":2600}},
                {"kind":"createEntity","operationId":Uuid::now_v7(),"entityId":w1,
                 "entity":{"type":"wall","id":w1,"levelId":level,
                 "startMm":[6000,0],"endMm":[6000,5000],"thicknessMm":200,"heightMm":2600}},
                {"kind":"createEntity","operationId":Uuid::now_v7(),"entityId":w2,
                 "entity":{"type":"wall","id":w2,"levelId":level,
                 "startMm":[6000,5000],"endMm":[0,5000],"thicknessMm":200,"heightMm":2600}},
                {"kind":"createEntity","operationId":Uuid::now_v7(),"entityId":w3,
                 "entity":{"type":"wall","id":w3,"levelId":level,
                 "startMm":[0,5000],"endMm":[0,0],"thicknessMm":200,"heightMm":2600}},
                {"kind":"createEntity","operationId":Uuid::now_v7(),"entityId":door,
                 "entity":{"type":"opening","id":door,"kind":"door","hostWallId":w0,
                 "u":0.5,"widthMm":900,"heightMm":2100,"sillMm":0,"depthMm":200,
                 "side":"Left","hinge":"nearStart","opensToward":"Left","swingDeg":90}}
            ]}),
        )
        .unwrap();

        let glb = test_box_glb(1.0, 0.8, 0.9);
        let imported = import(h, "chair.glb", &glb).unwrap();
        let placed = request(
            h,
            json!({
                "kind": "place",
                "digest": imported["digest"],
                "levelId": level,
                "positionMm": [1500.0, 1500.0],
            }),
        )
        .unwrap();
        let asset_id = placed["instanceId"].as_str().unwrap().to_owned();
        request(
            h,
            json!({
                "kind": "set",
                "instanceId": asset_id,
                "positionMm": [1500.0, 1500.0],
                "dimensionsMm": [1000.0, 800.0],
                "heightMm": 900.0,
                "rotationDeg": 0.0,
            }),
        )
        .unwrap();

        // Also place a parametric wardrobe in the same room.
        request(
            h,
            json!({
                "kind": "placeParametric",
                "archetype": "wardrobe",
                "preset": "double-wardrobe",
                "levelId": level,
                "positionMm": [4500.0, 3500.0],
                "rotationDeg": 0.0,
            }),
        )
        .unwrap();

        // Initial cold baseline scene build.
        let base = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        assert_eq!(base["instanceOnly"], false);
        let base_origin = base["originMm"].clone();
        let tok0 = base["sceneToken"].as_u64().unwrap();
        let decodes0 = base["modelDecodes"].as_u64().unwrap();
        assert_eq!(decodes0, 1);

        let (plan, lease) = resolve(h).unwrap();
        assert_eq!(plan.lock().unwrap().full_scene_rebuilds(), 1);
        assert_eq!(plan.lock().unwrap().incremental_commits(), 0);
        let parametric_keys_0 = plan.lock().unwrap().scene_parametric_keys.len();

        // 1. Commit a single-asset translation (matching a drag release commit).
        //    Request a scene with `poseOnly: false` and the resident `sceneToken`,
        //    just like `ThreeDView` sends when `revision` increments.
        request(
            h,
            json!({
                "kind": "set",
                "instanceId": asset_id,
                "positionMm": [3500.0, 2500.0],
                "dimensionsMm": [1000.0, 800.0],
                "heightMm": 900.0,
                "rotationDeg": 0.0,
            }),
        )
        .unwrap();
        let moved = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": false,
                "sceneToken": tok0,
            }),
        )
        .unwrap();
        assert_eq!(moved["instanceOnly"], true);
        assert_eq!(moved["originMm"], base_origin);
        assert_eq!(moved["modelDecodes"], decodes0);
        assert!(moved["requiredModels"].as_array().unwrap().is_empty());
        assert!(moved["meshes"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v.as_array().unwrap().is_empty()));
        let tok1 = moved["sceneToken"].as_u64().unwrap();
        assert_ne!(
            tok1, tok0,
            "committed incremental update advances sceneToken so stale picks are refused"
        );
        {
            let locked = plan.lock().unwrap();
            assert_eq!(locked.full_scene_rebuilds(), 1);
            assert_eq!(locked.incremental_commits(), 1);
            assert_eq!(locked.scene_parametric_keys.len(), parametric_keys_0);
        }

        // Old token is stale; new token picks the asset at its new committed position.
        let ox = base_origin[0].as_f64().unwrap();
        let oy = base_origin[1].as_f64().unwrap();
        let old_wx = (1500.0 - ox) / 1000.0;
        let old_wz = -(1500.0 - oy) / 1000.0;
        let new_wx = (3500.0 - ox) / 1000.0;
        let new_wz = -(2500.0 - oy) / 1000.0;
        let pv1 = moved["poseVersion"].as_u64().unwrap();
        assert_eq!(
            request(
                h,
                json!({
                    "kind": "pick3d",
                    "levelIds": [level],
                    "sceneToken": tok0,
                    "poseVersion": pv1,
                    "originM": [new_wx, 5.0, new_wz],
                    "direction": [0.0, -1.0, 0.0],
                }),
            )
            .unwrap(),
            json!({"stale": true})
        );
        let hit_new = request(
            h,
            json!({
                "kind": "pick3d",
                "levelIds": [level],
                "sceneToken": tok1,
                "poseVersion": pv1,
                "originM": [new_wx, 5.0, new_wz],
                "direction": [0.0, -1.0, 0.0],
            }),
        )
        .unwrap();
        assert_eq!(hit_new["hit"]["entityId"], asset_id);
        let hit_old = request(
            h,
            json!({
                "kind": "pick3d",
                "levelIds": [level],
                "sceneToken": tok1,
                "poseVersion": pv1,
                "originM": [old_wx, 5.0, old_wz],
                "direction": [0.0, -1.0, 0.0],
            }),
        )
        .unwrap();
        assert_ne!(hit_old["hit"]["entityId"], asset_id);

        // Verify incremental committed matrices, contact shadow, center, and radius
        // match a pure full rebuild using the same stable origin bit-for-bit.
        {
            let locked = plan.lock().unwrap();
            let heights: BTreeMap<String, f64> = locked
                .scene_models
                .iter()
                .map(|(k, m)| (k.clone(), m.height_ratio))
                .collect();
            let full_ref = domowik_scene::build_with_origin(
                locked.session().document(),
                &[level],
                &std::collections::BTreeSet::new(),
                &heights,
                Some([ox, oy]),
            )
            .unwrap();
            let full_val = serde_json::to_value(full_ref).unwrap();
            assert_eq!(moved["center"], full_val["center"]);
            assert_eq!(moved["radius"], full_val["radius"]);
            assert_eq!(moved["nodes"], full_val["nodes"]);
        }

        // 2. Commit a single-asset rotation and fetch via binary `scene_frame` (WASM/Web path).
        request(
            h,
            json!({
                "kind": "pose",
                "instanceId": asset_id,
                "positionMm": [3500.0, 2500.0, 0.0],
                "rotationDeg": [0.0, 0.0, 45.0],
            }),
        )
        .unwrap();
        let rotated_frame = scene_frame_of(
            h,
            json!({
                "levelIds": [level],
                "poseOnly": false,
                "sceneToken": tok1,
            }),
        )
        .unwrap();
        assert_eq!(rotated_frame.header.extra["instanceOnly"], true);
        assert_eq!(rotated_frame.header.extra["modelDecodes"], decodes0);
        assert!(rotated_frame.meshes.iter().all(|(_, v)| v.is_empty()));
        let tok2 = rotated_frame.header.extra["sceneToken"].as_u64().unwrap();
        assert_ne!(tok2, tok1);
        {
            let locked = plan.lock().unwrap();
            assert_eq!(locked.full_scene_rebuilds(), 1);
            assert_eq!(locked.incremental_commits(), 2);
        }

        // 3. Undoing the rotation also takes the incremental committed path.
        undo(h).unwrap();
        let undone = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": false,
                "sceneToken": tok2,
            }),
        )
        .unwrap();
        assert_eq!(undone["instanceOnly"], true);
        assert_eq!(undone["nodes"], moved["nodes"]);
        let tok3 = undone["sceneToken"].as_u64().unwrap();
        {
            let locked = plan.lock().unwrap();
            assert_eq!(locked.full_scene_rebuilds(), 1);
            assert_eq!(locked.incremental_commits(), 3);
        }

        // 4. Moving the asset outside the room bounds (still within ±100 m of
        //    `base_origin`) stays on the incremental path, preserves `base_origin`
        //    without recentering, and still matches a stable-origin full rebuild.
        request(
            h,
            json!({
                "kind": "set",
                "instanceId": asset_id,
                "positionMm": [15_000.0, 2500.0],
                "dimensionsMm": [1000.0, 800.0],
                "heightMm": 900.0,
                "rotationDeg": 0.0,
            }),
        )
        .unwrap();
        let extended = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": false,
                "sceneToken": tok3,
            }),
        )
        .unwrap();
        assert_eq!(extended["instanceOnly"], true);
        assert_eq!(
            extended["originMm"], base_origin,
            "ordinary pose commits must preserve the stable scene origin"
        );
        let tok4 = extended["sceneToken"].as_u64().unwrap();
        {
            let locked = plan.lock().unwrap();
            assert_eq!(locked.full_scene_rebuilds(), 1);
            assert_eq!(locked.incremental_commits(), 4);
            let heights: BTreeMap<String, f64> = locked
                .scene_models
                .iter()
                .map(|(k, m)| (k.clone(), m.height_ratio))
                .collect();
            let full_ref = domowik_scene::build_with_origin(
                locked.session().document(),
                &[level],
                &std::collections::BTreeSet::new(),
                &heights,
                Some([ox, oy]),
            )
            .unwrap();
            let full_val = serde_json::to_value(full_ref).unwrap();
            assert_eq!(extended["center"], full_val["center"]);
            assert_eq!(extended["radius"], full_val["radius"]);
            assert_eq!(extended["nodes"], full_val["nodes"]);
        }

        // 5. A structural wall edit conservatively triggers a full rebuild.
        let wall_edit = serde_json::to_vec(&json!({
            "kind": "setWall",
            "wallId": w0,
            "heightMm": 2800.0,
            "thicknessMm": 250.0,
        }))
        .unwrap();
        let mut wall_out = DomowikBuf {
            data: std::ptr::null_mut(),
            len: 0,
            token: 0,
        };
        assert_eq!(
            unsafe {
                domowik_plan_edit(h, wall_edit.as_ptr(), wall_edit.len() as u64, &mut wall_out)
            },
            status::OK
        );
        assert_eq!(domowik_buffer_free(wall_out.token), status::OK);
        let after_wall = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": false,
                "sceneToken": tok4,
            }),
        )
        .unwrap();
        assert_eq!(after_wall["instanceOnly"], false);
        let tok5 = after_wall["sceneToken"].as_u64().unwrap();
        let wall_origin = after_wall["originMm"].clone();
        {
            let locked = plan.lock().unwrap();
            assert_eq!(locked.full_scene_rebuilds(), 2);
            assert_eq!(locked.incremental_commits(), 4);
        }

        // 6. Moving an asset past the ±100 m origin envelope forces a full rebuild
        //    with a freshly rebased origin.
        request(
            h,
            json!({
                "kind": "set",
                "instanceId": asset_id,
                "positionMm": [150_000.0, 2500.0],
                "dimensionsMm": [1000.0, 800.0],
                "heightMm": 900.0,
                "rotationDeg": 0.0,
            }),
        )
        .unwrap();
        let rebased = request(
            h,
            json!({
                "kind": "scene",
                "levelIds": [level],
                "poseOnly": false,
                "sceneToken": tok5,
            }),
        )
        .unwrap();
        assert_eq!(rebased["instanceOnly"], false);
        assert_ne!(rebased["originMm"], wall_origin);
        {
            let locked = plan.lock().unwrap();
            assert_eq!(locked.full_scene_rebuilds(), 3);
            assert_eq!(locked.incremental_commits(), 4);
        }

        drop(lease);
        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn scene_frame_known_mesh_digests_omits_immutable_models_and_keeps_mutable_geometry() {
        let (h, level) = create();
        // Closed room so mutable geometry:floor and builtin:wall are present.
        for (start, end) in [
            ([0.0, 0.0], [4000.0, 0.0]),
            ([4000.0, 0.0], [4000.0, 4000.0]),
            ([4000.0, 4000.0], [0.0, 4000.0]),
            ([0.0, 4000.0], [0.0, 0.0]),
        ] {
            let edit = serde_json::to_vec(&json!({
                "kind": "addWall",
                "levelId": level,
                "start": start,
                "end": end,
                "thicknessMm": 200.0,
                "heightMm": 2500.0,
            }))
            .unwrap();
            let mut out = DomowikBuf {
                data: std::ptr::null_mut(),
                len: 0,
                token: 0,
            };
            assert_eq!(
                unsafe { domowik_plan_edit(h, edit.as_ptr(), edit.len() as u64, &mut out) },
                status::OK
            );
            assert_eq!(domowik_buffer_free(out.token), status::OK);
        }

        // Import and place a textured GLB so texture + mesh bytes are substantial.
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([180, 140, 100, 255]),
        ))
        .write_to(&mut png_bytes, image::ImageFormat::Png)
        .unwrap();
        let png = png_bytes.into_inner();
        let positions: [[f32; 3]; 4] = [
            [-0.4, 0.0, -0.4],
            [0.4, 0.0, -0.4],
            [0.4, 0.8, 0.4],
            [-0.4, 0.8, 0.4],
        ];
        let uvs: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let pos_bytes: Vec<u8> = positions
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let uv_bytes: Vec<u8> = uvs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut bin = Vec::new();
        let mut views = Vec::new();
        let mut push = |data: &[u8]| {
            bin.resize(bin.len().next_multiple_of(4), 0);
            let id = views.len();
            views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()}));
            bin.extend_from_slice(data);
            id
        };
        let v_pos = push(&pos_bytes);
        let v_uv = push(&uv_bytes);
        let v_idx = push(&idx_bytes);
        let v_img = push(&png);
        let glb = crate::texture_fixture::pack(
            &json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": bin.len()}],
                "bufferViews": views,
                "accessors": [
                    {"bufferView": v_pos, "componentType": 5126, "count": 4, "type": "VEC3"},
                    {"bufferView": v_uv, "componentType": 5126, "count": 4, "type": "VEC2"},
                    {"bufferView": v_idx, "componentType": 5123, "count": 6, "type": "SCALAR"},
                ],
                "images": [{"bufferView": v_img, "mimeType": "image/png"}],
                "textures": [{"source": 0}],
                "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
                "meshes": [{"primitives": [{
                    "attributes": {"POSITION": 0, "TEXCOORD_0": 1},
                    "indices": 2,
                    "material": 0
                }]}],
                "nodes": [{"mesh": 0}],
                "scenes": [{"nodes": [0]}],
                "scene": 0,
            }),
            &bin,
        );
        let digest = import(h, "crate.glb", &glb).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        request(
            h,
            json!({
                "kind": "place",
                "digest": digest,
                "levelId": level,
                "positionMm": [2000.0, 2000.0],
            }),
        )
        .unwrap();

        // 1. Initial full frame ships model vertices + texture + floor geometry.
        let full = scene_frame_of(h, json!({"levelIds": [level]})).unwrap();
        assert!(full.resident_meshes.is_empty());
        assert!(full.textures.contains_key(&digest));
        let floor_key = full
            .meshes
            .iter()
            .find(|(k, _)| k.starts_with("geometry:floor:"))
            .map(|(k, _)| k.clone())
            .expect("floor geometry mesh present");

        // 2. Second request passing ALL resident keys (including mutable geometry:floor)
        //    MUST omit the immutable model & builtins, while STILL shipping mutable geometry:floor!
        let known: Vec<String> = full.meshes.iter().map(|(k, _)| k.clone()).collect();
        let delta = scene_frame_of(
            h,
            json!({
                "levelIds": [level],
                "knownMeshDigests": known,
            }),
        )
        .unwrap();
        assert!(
            delta.resident_meshes.contains(&digest),
            "immutable model must be omitted via resident_meshes"
        );
        assert!(
            delta.resident_meshes.contains(domowik_scene::WALL_MESH),
            "immutable builtin:wall must be omitted"
        );
        assert!(
            !delta.resident_meshes.contains(&floor_key),
            "mutable geometry:* mesh must NEVER be omitted via knownMeshDigests"
        );
        assert!(
            !delta.textures.contains_key(&digest),
            "resident model texture bytes must be omitted"
        );
        let floor_verts = delta
            .meshes
            .iter()
            .find(|(k, _)| k == &floor_key)
            .map(|(_, v)| v.len())
            .unwrap();
        assert!(
            floor_verts > 0,
            "mutable floor mesh must still carry full vertices"
        );
        let model_verts = delta
            .meshes
            .iter()
            .find(|(k, _)| k == &digest)
            .map(|(_, v)| v.len())
            .unwrap();
        assert_eq!(model_verts, 0, "omitted resident model carries 0 floats");

        assert_eq!(domowik_plan_close(h), status::OK);
    }

    #[test]
    fn textured_model_color_variants_share_texture_bytes_without_inflating_cache_budget() {
        let (h, level) = create();
        // Two-material textured GLB: slot 0 ("top") + slot 1 ("legs") sharing one 256×256 texture (~256 KiB).
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            256,
            256,
            image::Rgba([200, 180, 150, 255]),
        ))
        .write_to(&mut png_bytes, image::ImageFormat::Png)
        .unwrap();
        let png = png_bytes.into_inner();
        let positions: [[f32; 3]; 8] = [
            [-0.5, 0.7, -0.5],
            [0.5, 0.7, -0.5],
            [0.5, 0.7, 0.5],
            [-0.5, 0.7, 0.5],
            [-0.4, 0.0, -0.4],
            [0.4, 0.0, -0.4],
            [0.4, 0.7, 0.4],
            [-0.4, 0.7, 0.4],
        ];
        let uvs: [[f32; 2]; 8] = [
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
        ];
        let idx0: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let idx1: [u16; 6] = [4, 5, 6, 4, 6, 7];
        let pos_bytes: Vec<u8> = positions
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let uv_bytes: Vec<u8> = uvs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        let idx0_bytes: Vec<u8> = idx0.iter().flat_map(|v| v.to_le_bytes()).collect();
        let idx1_bytes: Vec<u8> = idx1.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut bin = Vec::new();
        let mut views = Vec::new();
        let mut push = |data: &[u8]| {
            bin.resize(bin.len().next_multiple_of(4), 0);
            let id = views.len();
            views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()}));
            bin.extend_from_slice(data);
            id
        };
        let v_pos = push(&pos_bytes);
        let v_uv = push(&uv_bytes);
        let v_idx0 = push(&idx0_bytes);
        let v_idx1 = push(&idx1_bytes);
        let v_img = push(&png);
        let glb = crate::texture_fixture::pack(
            &json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": bin.len()}],
                "bufferViews": views,
                "accessors": [
                    {"bufferView": v_pos, "componentType": 5126, "count": 8, "type": "VEC3"},
                    {"bufferView": v_uv, "componentType": 5126, "count": 8, "type": "VEC2"},
                    {"bufferView": v_idx0, "componentType": 5123, "count": 6, "type": "SCALAR"},
                    {"bufferView": v_idx1, "componentType": 5123, "count": 6, "type": "SCALAR"},
                ],
                "images": [{"bufferView": v_img, "mimeType": "image/png"}],
                "textures": [{"source": 0}],
                "materials": [
                    {"name": "top", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
                    {"name": "legs", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
                ],
                "meshes": [{"primitives": [
                    {"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0},
                    {"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 3, "material": 1},
                ]}],
                "nodes": [{"mesh": 0}],
                "scenes": [{"nodes": [0]}],
                "scene": 0,
            }),
            &bin,
        );
        let digest = import(h, "table.glb", &glb).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();

        // Place 4 instances with distinct colours on slot 0 (leaving slot 1 textured)
        // plus 1 instance overriding BOTH slots (which should drop its texture entirely).
        let mut ids = Vec::new();
        for (i, hex) in ["#CC4433", "#3388CC", "#44AA55", "#DDAA22"]
            .iter()
            .enumerate()
        {
            let id = request(
                h,
                json!({
                    "kind": "place",
                    "digest": digest,
                    "levelId": level,
                    "positionMm": [1000.0 + i as f64 * 1200.0, 1000.0],
                }),
            )
            .unwrap()["instanceId"]
                .as_str()
                .unwrap()
                .to_owned();
            request(
                h,
                json!({
                    "kind": "colors",
                    "instanceId": id,
                    "materialColors": {"gltf:0": hex},
                }),
            )
            .unwrap();
            ids.push(id);
        }
        let all_override_id = request(
            h,
            json!({
                "kind": "place",
                "digest": digest,
                "levelId": level,
                "positionMm": [1000.0, 3000.0],
            }),
        )
        .unwrap()["instanceId"]
            .as_str()
            .unwrap()
            .to_owned();
        request(
            h,
            json!({
                "kind": "colors",
                "instanceId": all_override_id,
                "materialColors": {"gltf:0": "#222222", "gltf:1": "#EEEEEE"},
            }),
        )
        .unwrap();

        let _ = request(h, json!({"kind": "scene", "levelIds": [level]})).unwrap();
        {
            let (plan_arc, _lease) = resolve(h).unwrap();
            let locked = plan_arc.lock().unwrap();
            let base = locked.scene_models.get(&digest).expect("base model cached");
            let base_tex = base.texture.as_ref().expect("base has texture");
            assert_eq!(base_tex.rgba.len(), 256 * 256 * 4);

            // Every partially-recolored variant must share the EXACT same Arc<[u8]> pixels
            // as the base model (zero texture pixel clones), and the fully-overridden variant
            // drops its texture completely.
            let mut shared_count = 0usize;
            let mut dropped_count = 0usize;
            for (k, m) in &locked.scene_models {
                if k == &digest {
                    continue;
                }
                match m.texture.as_ref() {
                    Some(t) => {
                        assert!(
                            t.rgba.ptr_eq(&base_tex.rgba),
                            "variant {k} cloned texture pixels instead of sharing Arc<[u8]>"
                        );
                        shared_count += 1;
                    }
                    None => dropped_count += 1,
                }
            }
            assert_eq!(shared_count, 4);
            assert_eq!(dropped_count, 1);

            // Deduplicated cache accounting charges the 256 KiB texture ONCE, not 5x!
            let total_bytes = scene_models_cache_bytes(&locked.scene_models);
            assert!(
                total_bytes < 2 * base_tex.rgba.len(),
                "expected deduplicated texture accounting (< 2x one texture), got {total_bytes}"
            );
        }

        assert_eq!(domowik_plan_close(h), status::OK);
    }
}

/// Embeds an uploaded model file in the plan's library (ABI 16, issue 0088).
///
/// `name` is the file's UTF-8 name or source path. Its final component supplies
/// the media type and display name; a path is retained in asset provenance.
/// `bytes` are its contents. Both are borrowed for the call. Success writes JSON
/// `{"digest":…,"name":…}`; place it with `plan_assets` `place` by `digest`.
/// Refusals leave the plan unchanged and set the sticky last error.
///
/// # Safety
///
/// `name` and `bytes` must address `name_len` and `len` readable bytes for
/// the call; `out` must be a writable `domowik_buf*`.
#[no_mangle]
pub unsafe extern "C" fn domowik_plan_import_model(
    handle: u64,
    name: *const u8,
    name_len: u64,
    bytes: *const u8,
    len: u64,
    out: *mut DomowikBuf,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some((plan, _lease)) = resolve(handle) else {
            return status::UNKNOWN_HANDLE;
        };
        let (Some(name), Some(bytes)) = (borrow(name, name_len), borrow(bytes, len)) else {
            return status::INVALID_ARGUMENT;
        };
        let Ok(name) = std::str::from_utf8(name) else {
            return status::INVALID_ARGUMENT;
        };
        let mut plan = plan.lock().unwrap_or_else(|e| e.into_inner());
        match import_model(&mut plan, name, bytes)
            .and_then(|v| serde_json::to_vec(&v).map_err(|e| e.to_string()))
        {
            Ok(bytes) => release(bytes, out),
            Err(e) => {
                plan.last_error = e;
                status::REJECTED
            }
        }
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SceneFrameRequest {
    level_ids: Vec<Uuid>,
    #[serde(default)]
    ghosted_ids: Vec<Uuid>,
    #[serde(default)]
    selected_ids: Vec<String>,
    #[serde(default)]
    pose_only: bool,
    #[serde(default)]
    scene_token: Option<u64>,
    /// Optional manifest of immutable mesh digests/keys the receiver already
    /// holds resident on GPU (`PERF-05`). Unchanged immutable meshes and their
    /// textures/materials are omitted from the encoded DSW frame.
    #[serde(default)]
    known_mesh_digests: Vec<String>,
}

/// Derives the visible levels' 3D scene as one `domowik-scene-wire` frame
/// (ABI 16, issue 0088).
///
/// The browser's renderer is a separate module that cannot read this plan,
/// so the scene crosses as bytes: the same derivation as
/// `domowik_r3d_load_scene`, with imported models already resolved to their
/// decoded meshes. Request: `{"levelIds":[…],"ghostedIds":[…]}`. The header's
/// `extra.modelDecodes` is the plan's model-decode counter. Optional request
/// `poseOnly:true,sceneToken:<last installed token>` permits a warm transform
/// update without geometry derivation or model bytes. Such frames set
/// `extra.instanceOnly:true`: mesh entries carry names with zero vertices and
/// receivers MUST reuse resident buffers, not replace them. `extra.sceneToken`
/// identifies the baseline. Revision/visibility/token mismatch returns a full
/// frame with a fresh token. Omitting these request fields keeps full-frame
/// behavior for existing consumers. Preview framing/origin remains fixed.
/// Optional `selectedIds` tints the nodes of those walls, openings and models
/// in either kind of frame; selection never invalidates the baseline.
///
/// # Safety
///
/// `req` must address `req_len` readable bytes for the call; `out` must be a
/// writable `domowik_buf*`.
#[no_mangle]
pub unsafe extern "C" fn domowik_plan_scene_frame(
    handle: u64,
    req: *const u8,
    req_len: u64,
    out: *mut DomowikBuf,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some((plan, _lease)) = resolve(handle) else {
            return status::UNKNOWN_HANDLE;
        };
        let Some(bytes) = borrow(req, req_len) else {
            return status::INVALID_ARGUMENT;
        };
        let request: SceneFrameRequest = match serde_json::from_slice(bytes) {
            Ok(r) => r,
            Err(e) => return fail(&plan, status::MALFORMED_REQUEST, e.to_string()),
        };
        let (scene, models) = match derive_scene(
            &plan,
            &request.level_ids,
            request.ghosted_ids,
            &request.selected_ids,
            request.pose_only,
            request.scene_token,
        ) {
            Ok(v) => v,
            Err(e) => return fail(&plan, status::REJECTED, e),
        };
        let decodes = plan
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .scene_model_decodes;
        match scene_frame_with_known(&scene, &models, decodes, &request.known_mesh_digests) {
            Ok(bytes) => release(bytes, out),
            Err(e) => fail(&plan, status::REJECTED, e),
        }
    })
}

fn wire_surface_finish(f: &domowik_scene::SurfaceFinishData) -> domowik_scene_wire::SurfaceFinish {
    use domowik_format::finishes::SurfaceFinishPattern as FmtPat;
    use domowik_scene_wire::SurfaceFinishPattern as WirePat;
    domowik_scene_wire::SurfaceFinish {
        pattern: match f.pattern {
            FmtPat::Solid => WirePat::Solid,
            FmtPat::CeramicTile => WirePat::CeramicTile,
            FmtPat::MosaicLinear => WirePat::MosaicLinear,
            FmtPat::GraniteSpeckled => WirePat::GraniteSpeckled,
            FmtPat::WoodPlank => WirePat::WoodPlank,
        },
        module_m: f.module_m,
        grout_m: f.grout_m,
        grout_color: f.grout_color,
        secondary_color: f.secondary_color,
        rotation_rad: f.rotation_rad,
        roughness: f.roughness,
        seed: f.seed,
        floor_top_only: f.floor_top_only,
        uv_origin: f.uv_origin,
        uv_u_axis: f.uv_u_axis,
        uv_v_axis: f.uv_v_axis,
    }
}

fn is_immutable_mesh_key(key: &str, required_models: &HashSet<&str>) -> bool {
    required_models.contains(key)
        || matches!(
            key,
            "builtin:cube" | domowik_scene::WALL_MESH | domowik_scene::CONTACT_SHADOW_MESH
        )
}

/// Encodes `scene` with its resolved models (full frame, no resident omission).
#[allow(dead_code)]
pub(crate) fn scene_frame(
    scene: &domowik_scene::Scene,
    models: &SceneModels,
    model_decodes: u64,
) -> Result<Vec<u8>, String> {
    scene_frame_with_known(scene, models, model_decodes, &[])
}

/// Encodes `scene` with its resolved models, optionally omitting immutable
/// resident mesh/texture/material payloads listed in `known_mesh_digests`.
/// Mutable derived scene geometry (`geometry:*`) is never omitted via
/// `known_mesh_digests` (it omits only on `scene.instance_only == true`).
pub(crate) fn scene_frame_with_known(
    scene: &domowik_scene::Scene,
    models: &SceneModels,
    model_decodes: u64,
    known_mesh_digests: &[String],
) -> Result<Vec<u8>, String> {
    let meshes: Vec<(&str, &[f32])> = scene
        .meshes
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .chain(
            scene
                .required_models
                .iter()
                .filter_map(|d| models.get(d).map(|m| (d.as_str(), m.vertices.as_slice()))),
        )
        .collect();
    let index: HashMap<&str, u32> = meshes
        .iter()
        .enumerate()
        .map(|(i, (k, _))| (*k, i as u32))
        .collect();
    let required_set: HashSet<&str> = scene.required_models.iter().map(String::as_str).collect();
    let resident_meshes: std::collections::BTreeSet<String> = if scene.instance_only {
        std::collections::BTreeSet::new()
    } else {
        known_mesh_digests
            .iter()
            .filter(|k| {
                index.contains_key(k.as_str()) && is_immutable_mesh_key(k.as_str(), &required_set)
            })
            .cloned()
            .collect()
    };
    let instances: Vec<domowik_scene_wire::Instance> = scene
        .nodes
        .iter()
        .filter_map(|n| {
            Some(domowik_scene_wire::Instance {
                mesh: *index.get(n.mesh.as_str())?,
                transparent: n.transparent,
                matrix: n.matrix,
                normal_matrix: n.normal_matrix,
                color: n.color,
            })
        })
        .collect();
    let mut extra = serde_json::Map::from_iter([
        ("modelDecodes".into(), json!(model_decodes)),
        ("instanceOnly".into(), json!(scene.instance_only)),
        ("sceneToken".into(), json!(scene.scene_token)),
        ("poseVersion".into(), json!(scene.pose_version)),
    ]);
    if !resident_meshes.is_empty() {
        extra.insert("omittedResidentMeshes".into(), json!(resident_meshes.len()));
    }
    let header = domowik_scene_wire::Header {
        origin_mm: scene.origin_mm,
        center: scene.center,
        radius: scene.radius,
        diagnostics: scene.diagnostics.clone(),
        extra,
        ..Default::default()
    };
    let textures = if scene.instance_only {
        BTreeMap::new()
    } else {
        models
            .iter()
            .filter(|(d, _)| {
                index.contains_key(d.as_str()) && !resident_meshes.contains(d.as_str())
            })
            .filter_map(|(d, m)| {
                m.texture.as_ref().map(|t| {
                    (
                        d.clone(),
                        domowik_scene_wire::Texture {
                            width: t.width,
                            height: t.height,
                            layers: t.layers,
                            rgba: t.rgba.to_vec(),
                            coordinates: t.coordinates.clone(),
                        },
                    )
                })
            })
            .collect()
    };
    let materials = if scene.instance_only {
        BTreeMap::new()
    } else {
        models
            .iter()
            .filter(|(d, _)| {
                index.contains_key(d.as_str()) && !resident_meshes.contains(d.as_str())
            })
            .filter_map(|(d, m)| {
                m.material_bytes
                    .as_ref()
                    .map(|bytes| (d.clone(), bytes.clone()))
            })
            .collect()
    };
    let finishes: BTreeMap<String, domowik_scene_wire::SurfaceFinish> = if scene.instance_only {
        BTreeMap::new()
    } else {
        scene
            .finishes
            .iter()
            .filter(|(k, _)| {
                index.contains_key(k.as_str()) && !resident_meshes.contains(k.as_str())
            })
            .map(|(k, f)| (k.clone(), wire_surface_finish(f)))
            .collect()
    };
    let options = domowik_scene_wire::EncodeOptions {
        resident_meshes: (!resident_meshes.is_empty()).then_some(&resident_meshes),
        finishes: (!finishes.is_empty()).then_some(&finishes),
    };
    domowik_scene_wire::encode_frame(header, meshes, &instances, &textures, &materials, &options)
}
