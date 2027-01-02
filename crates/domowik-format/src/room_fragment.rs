//! Portable, versioned single-room fragment wire format (`RoomFragment` v1–v3)
//! and explicit v3 → v2 downgrade reporting.
//!
//! A [`RoomFragment`] describes one room in clear interior right-handed XY
//! millimetres (`+X` east, `+Y` north; `+Z` up from finished floor):
//!
//! - **v1 (`schemaVersion: 1`):** Room shell (`verticesMm`, `walls`), optional
//!   `ceilingHeightMm`, `openings`, and calibration hints.
//! - **v2 (`schemaVersion: 2`):** Adds optional room `floorFinish`, wall
//!   `interiorColor`, window `windowSill`, and room `items` (floor, floor
//!   surface, ceiling, and wall-hosted fixtures).
//! - **v3 (`schemaVersion: 3`):** Adds native floor finish override polygons
//!   (`floorFinishZones`), wall finish regions (`wallFinishRegions`),
//!   architectural construction bodies (`constructionBodies`, supporting both
//!   explicit `bottomOffsetsMm` + `thicknessMm` and ceiling-relative `dropMm`),
//!   and item-level fragment-local `id`, explicit `parametric` specs,
//!   fragment-local `supportedBy` references, and generic `presentation` hints.
//!
//! Every wire struct uses `#[serde(deny_unknown_fields)]` so unsupported or
//! external metadata is refused rather than silently ignored. Callers targeting
//! v2-only consumers can convert any v3 fragment explicitly via
//! [`RoomFragment::downgrade_to_v2`], receiving both a valid v2 fragment (with
//! supported items' poses baked into elevated floor placements) and a
//! structured [`DowngradeReport`] listing every omitted or flattened feature.

use crate::appearance::{MaterialColors, RgbColor};
use crate::architecture::{BodyRole, RectFootprint};
use crate::finishes::{SurfaceFinishSpec, WallSide};
use crate::layout::{
    AssetRole, WindowSill, DEFAULT_FLOOR_SURFACE_THICKNESS_MM, PLACEHOLDER_ASSET_DIGEST,
};
use crate::parametric::ParametricAsset;
use crate::support::{
    host_local_to_world, normalize_angle_deg, normalize_zero, world_to_host_local,
    SupportAttachment, SupportSurface,
};
use crate::{Hinge, OpeningKind, OpeningMechanism, Side, COORD_BOUND_MM, DIMENSION_CAP_MM};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;

/// Baseline version of the [`RoomFragment`] wire format (shell + openings).
pub const ROOM_FRAGMENT_VERSION: u32 = 1;
/// Extended version of [`RoomFragment`] adding finishes, window sills, and placed items.
pub const ROOM_FRAGMENT_V2_VERSION: u32 = 2;
/// Native-capabilities version of [`RoomFragment`] adding floor finish zones,
/// wall finish regions, construction bodies, explicit parametric specs,
/// fragment-local item IDs, horizontal `supportedBy` links, and presentation hints.
pub const ROOM_FRAGMENT_V3_VERSION: u32 = 3;

/// Upper bound on vertices in one imported room fragment (or one floor finish zone).
pub const MAX_FRAGMENT_VERTICES: usize = 256;
/// Upper bound on openings in one imported room fragment.
pub const MAX_FRAGMENT_OPENINGS: usize = 256;
/// Upper bound on items in one imported v2/v3 room fragment.
pub const MAX_FRAGMENT_ITEMS: usize = 256;
/// Upper bound on floor finish zones in one imported v3 room fragment.
pub const MAX_FRAGMENT_FLOOR_FINISH_ZONES: usize = 64;
/// Upper bound on wall finish regions in one imported v3 room fragment.
pub const MAX_FRAGMENT_WALL_FINISH_REGIONS: usize = 256;
/// Upper bound on construction bodies in one imported v3 room fragment.
pub const MAX_FRAGMENT_CONSTRUCTION_BODIES: usize = 64;
/// Upper bound on serialized fragment JSON size (512 KiB).
pub const MAX_FRAGMENT_JSON_BYTES: usize = 512 * 1024;
/// Deterministic well-formed placeholder digest used when a fragment item
/// references a catalog item or parametric box without embedded model bytes.
pub const FRAGMENT_PLACEHOLDER_DIGEST: &str = PLACEHOLDER_ASSET_DIGEST;

fn default_fragment_rug_thickness_mm() -> f64 {
    DEFAULT_FLOOR_SURFACE_THICKNESS_MM
}

fn default_interior_wall_side() -> WallSide {
    Side::Left
}

fn default_construction_body_role() -> BodyRole {
    BodyRole::Beam
}

/// A portable, versioned single-room description in clear interior coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomFragment {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional surveyed ceiling height in millimetres. Used to supply wall
    /// height for newly created walls that omit `heightMm`; never modifies
    /// existing host walls or the destination level's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling_height_mm: Option<f64>,
    /// Clear interior polygon vertices in right-handed XY millimetres, CCW.
    pub vertices_mm: Vec<[f64; 2]>,
    /// Per-edge wall specifications, 1:1 with edges `i -> (i + 1) % n`.
    pub walls: Vec<FragmentWall>,
    /// Openings along the clear interior edges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub openings: Vec<FragmentOpening>,
    /// Optional room floor finish token (`wood-oak`, `#RRGGBB`, etc.; v2+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_finish: Option<String>,
    /// Optional furniture, rugs, lighting, and wall-mounted fixtures (v2+).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<FragmentItem>,
    /// Optional provenance hint marking whether the room scale was tape-calibrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated: Option<bool>,
    /// Optional floor finish override polygons in fragment-local mm (v3 only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floor_finish_zones: Vec<FragmentFloorFinishZone>,
    /// Optional rectangular finish regions hosted on fragment walls (v3 only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wall_finish_regions: Vec<FragmentWallFinishRegion>,
    /// Optional architectural construction bodies (bulkheads, soffits, slabs,
    /// beams, columns, platforms) in fragment-local mm (v3 only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub construction_bodies: Vec<FragmentConstructionBody>,
}

/// Per-edge wall metadata in a [`RoomFragment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FragmentWall {
    pub thickness_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_mm: Option<f64>,
    /// Optional input hint only; Domowik `Wall` has no exterior flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exterior: Option<bool>,
    /// Optional interior face solid color (`#RRGGBB`, v2+). Applied only to
    /// newly created walls so reused partition finishes stay untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interior_color: Option<RgbColor>,
    /// Optional provenance hint marking whether this edge's length was calibrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated: Option<bool>,
}

/// One door or window in a [`RoomFragment`], anchored on clear edge `wall_index`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FragmentOpening {
    pub kind: OpeningKind,
    pub wall_index: usize,
    /// Distance from `vertices_mm[wall_index]` to the near jamb along the
    /// clear interior edge, in millimetres.
    pub near_jamb_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    #[serde(default)]
    pub sill_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hinge: Option<Hinge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens_toward: Option<Side>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swing_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanism: Option<OpeningMechanism>,
    /// Optional physical window sill board (valid on windows in v2+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_sill: Option<WindowSill>,
}

/// Floor finish override polygon in fragment-local plan millimetres (v3 only).
///
/// Transformed rigidly into placed world coordinates and stored on the newly
/// created [`crate::RoomRecord`] via `floorFinishZones` without splitting the room.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FragmentFloorFinishZone {
    /// Open ring of simple polygon vertices in fragment-local millimetres (`>= 3`).
    pub vertices_mm: Vec<[f64; 2]>,
    /// Explicit procedural surface finish specification.
    pub finish: SurfaceFinishSpec,
}

/// Rectangular finish region hosted on one clear edge of a v3 [`RoomFragment`].
///
/// Horizontal coordinates (`start_mm`, `end_mm`) are measured along the clear
/// interior edge from `vertices_mm[wall_index]` toward
/// `vertices_mm[(wall_index + 1) % n]`. Because clear rings run CCW,
/// [`Side::Left`] (the default) is the interior face of the room and
/// [`Side::Right`] is the opposite face.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FragmentWallFinishRegion {
    pub wall_index: usize,
    #[serde(default = "default_interior_wall_side")]
    pub side: WallSide,
    pub start_mm: f64,
    pub end_mm: f64,
    pub bottom_mm: f64,
    pub top_mm: f64,
    pub finish: SurfaceFinishSpec,
}

/// Architectural construction body (bulkhead/soffit, slab, beam, column,
/// platform, guard) in fragment-local coordinates (v3 only).
///
/// Supports two mutually exclusive vertical specifications:
/// 1. **Explicit:** both `bottom_offsets_mm` and `thickness_mm` set (`drop_mm`
///    and `ceiling_height_mm` omitted).
/// 2. **Ceiling-relative bulkhead/soffit preset:** `drop_mm` set (with optional
///    `ceiling_height_mm`, falling back to `fragment.ceiling_height_mm` then
///    the target level's `default_ceiling_height_mm`; `bottom_offsets_mm` and
///    `thickness_mm` omitted).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FragmentConstructionBody {
    pub name: String,
    #[serde(default = "default_construction_body_role")]
    pub role: BodyRole,
    pub footprint: RectFootprint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_offsets_mm: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling_height_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<RgbColor>,
}

/// Fragment-local horizontal object-to-object support reference on a v3
/// [`FragmentItem`].
///
/// References another item in the same fragment by its fragment-local `id`
/// (`host_item_id`). Mapped deterministically to the host's newly allocated
/// [`crate::AssetInstance`] UUID during placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FragmentSupportRef {
    pub host_item_id: String,
    #[serde(default)]
    pub surface: SupportSurface,
    #[serde(default)]
    pub clearance_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_position_mm: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_rotation_deg: Option<f64>,
}

/// Generic visual-emphasis hint for a v3 [`FragmentItem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FragmentPresentationHint {
    Primary,
    Secondary,
    Staging,
}

impl FragmentPresentationHint {
    /// Canonical camelCase wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::Staging => "staging",
        }
    }
}

/// One furniture piece, rug, lamp, or wall/ceiling fixture inside a v2/v3 [`RoomFragment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FragmentItem {
    /// Optional fragment-local identifier, unique within the fragment (v3 only).
    /// Mapped to the newly allocated [`crate::AssetInstance`] UUID on placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<AssetRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Measured physical `[widthMm, depthMm, heightMm]`, preserved independently
    /// of any matched catalog item's default dimensions.
    pub dimensions_mm: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_colors: Option<MaterialColors>,
    /// Optional explicit procedural specification (v3 only), validated with
    /// [`ParametricAsset::validate`] and placed directly without catalog ID
    /// heuristics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parametric: Option<ParametricAsset>,
    /// Optional fragment-local horizontal support link onto another item's top
    /// surface (v3 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_by: Option<FragmentSupportRef>,
    /// Optional generic presentation hint (v3 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<FragmentPresentationHint>,
    pub placement: FragmentItemPlacement,
}

/// Room-local placement of a [`FragmentItem`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FragmentItemPlacement {
    Floor {
        position_mm: [f64; 2],
        #[serde(default)]
        rotation_deg: f64,
        #[serde(default)]
        elevation_mm: f64,
    },
    FloorSurface {
        position_mm: [f64; 2],
        #[serde(default)]
        rotation_deg: f64,
        #[serde(default = "default_fragment_rug_thickness_mm")]
        thickness_mm: f64,
    },
    Ceiling {
        position_mm: [f64; 2],
        #[serde(default)]
        rotation_deg: f64,
        #[serde(default)]
        drop_mm: f64,
    },
    Wall {
        wall_index: usize,
        along_wall_mm: f64,
        elevation_mm: f64,
        #[serde(default)]
        inset_mm: f64,
    },
}

/// Structured audit report returned by [`RoomFragment::downgrade_to_v2`].
///
/// Records every v3 feature that was omitted or flattened into a v2 equivalent
/// so callers never lose room capabilities silently.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DowngradeReport {
    pub dropped_floor_finish_zones: usize,
    pub dropped_wall_finish_regions: usize,
    pub dropped_construction_bodies: usize,
    pub flattened_parametric_items: usize,
    pub flattened_support_links: usize,
    pub dropped_presentation_hints: usize,
    /// Human-readable audit log naming every omitted or flattened feature.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl DowngradeReport {
    /// True when no v3 features had to be dropped or flattened.
    pub fn is_lossless(&self) -> bool {
        self.total_changes() == 0
    }

    /// Total count of omitted or flattened v3 features.
    pub fn total_changes(&self) -> usize {
        self.dropped_floor_finish_zones
            + self.dropped_wall_finish_regions
            + self.dropped_construction_bodies
            + self.flattened_parametric_items
            + self.flattened_support_links
            + self.dropped_presentation_hints
    }
}

/// Resolved fragment-local pose and effective physical height of one
/// [`FragmentItem`], accounting for topological `supportedBy` chains.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedFragmentItemPose {
    pub position_mm: [f64; 2],
    pub rotation_deg: f64,
    pub elevation_mm: f64,
    pub height_mm: f64,
}

impl RoomFragment {
    /// Returns true if any v3-only field is populated on this fragment or its items.
    pub fn has_v3_features(&self) -> bool {
        !self.floor_finish_zones.is_empty()
            || !self.wall_finish_regions.is_empty()
            || !self.construction_bodies.is_empty()
            || self.items.iter().any(|item| {
                item.id.is_some()
                    || item.parametric.is_some()
                    || item.supported_by.is_some()
                    || item.presentation.is_some()
            })
    }

    /// Computes a deterministic topological ordering of item indices
    /// (supporting hosts before supported children, tie-broken by original item
    /// index).
    ///
    /// Rejects duplicate/blank item IDs, dangling `hostItemId` references,
    /// self-support, and multi-hop cycles in `supportedBy`.
    pub fn topological_item_order(&self) -> Result<Vec<usize>, String> {
        let count = self.items.len();
        let mut id_to_idx: HashMap<&str, usize> = HashMap::new();
        for (idx, item) in self.items.iter().enumerate() {
            if let Some(ref raw_id) = item.id {
                if raw_id.is_empty()
                    || raw_id.trim() != raw_id
                    || raw_id.len() > 120
                    || raw_id.chars().any(char::is_control)
                {
                    return Err(format!(
                        "item {idx} id {raw_id:?} must be 1..=120 non-control bytes without leading/trailing whitespace"
                    ));
                }
                if let Some(prev) = id_to_idx.insert(raw_id.as_str(), idx) {
                    return Err(format!(
                        "duplicate fragment item id {raw_id:?} on items {prev} and {idx}"
                    ));
                }
            }
        }

        let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut in_degree: Vec<usize> = vec![0; count];

        for (idx, item) in self.items.iter().enumerate() {
            let Some(ref sup) = item.supported_by else {
                continue;
            };
            if sup.host_item_id.is_empty() {
                return Err(format!(
                    "item {idx} supportedBy.hostItemId must be non-empty"
                ));
            }
            let Some(&host_idx) = id_to_idx.get(sup.host_item_id.as_str()) else {
                return Err(format!(
                    "item {idx} supportedBy references unknown hostItemId {:?}",
                    sup.host_item_id
                ));
            };
            if host_idx == idx {
                return Err(format!(
                    "item {idx} ({:?}) cannot be supportedBy itself (support cycle)",
                    sup.host_item_id
                ));
            }
            children[host_idx].push(idx);
            in_degree[idx] += 1;
        }

        let mut ready: BTreeSet<usize> = (0..count).filter(|&i| in_degree[i] == 0).collect();
        let mut order = Vec::with_capacity(count);
        while let Some(u) = ready.pop_first() {
            order.push(u);
            for &v in &children[u] {
                in_degree[v] -= 1;
                if in_degree[v] == 0 {
                    ready.insert(v);
                }
            }
        }

        if order.len() != count {
            let cycle_nodes: Vec<String> = (0..count)
                .filter(|&i| in_degree[i] > 0)
                .map(|i| {
                    self.items[i]
                        .id
                        .as_deref()
                        .map_or_else(|| format!("#{i}"), ToOwned::to_owned)
                })
                .collect();
            return Err(format!(
                "supportedBy forms a cycle involving items [{}]",
                cycle_nodes.join(", ")
            ));
        }

        Ok(order)
    }

    /// Resolves effective fragment-local poses for every item in `topo_order`,
    /// propagating `supportedBy` host-local offsets and top-surface elevations
    /// deterministically across transitive support chains.
    ///
    /// Output is indexed 1:1 with `self.items`.
    pub fn resolve_fragment_local_item_poses(
        &self,
        topo_order: &[usize],
    ) -> Result<Vec<ResolvedFragmentItemPose>, String> {
        let count = self.items.len();
        if topo_order.len() != count {
            return Err("topological order length does not match fragment items length".into());
        }
        let mut id_to_idx: HashMap<&str, usize> = HashMap::new();
        for (idx, item) in self.items.iter().enumerate() {
            if let Some(ref id) = item.id {
                id_to_idx.insert(id.as_str(), idx);
            }
        }

        let mut resolved: Vec<Option<ResolvedFragmentItemPose>> = vec![None; count];
        let n = self.vertices_mm.len();

        for &idx in topo_order {
            let item = &self.items[idx];
            let effective_dims = item
                .parametric
                .as_ref()
                .map_or(item.dimensions_mm, ParametricAsset::dimensions_mm);
            let item_depth = effective_dims[1];
            let item_height = match item.placement {
                FragmentItemPlacement::FloorSurface { thickness_mm, .. } => thickness_mm,
                _ => effective_dims[2],
            };

            let base_pose = match item.placement {
                FragmentItemPlacement::Floor {
                    position_mm,
                    rotation_deg,
                    elevation_mm,
                } => ResolvedFragmentItemPose {
                    position_mm: [
                        normalize_zero(position_mm[0]),
                        normalize_zero(position_mm[1]),
                    ],
                    rotation_deg: normalize_angle_deg(rotation_deg),
                    elevation_mm: normalize_zero(elevation_mm),
                    height_mm: normalize_zero(item_height),
                },
                FragmentItemPlacement::FloorSurface {
                    position_mm,
                    rotation_deg,
                    thickness_mm,
                } => ResolvedFragmentItemPose {
                    position_mm: [
                        normalize_zero(position_mm[0]),
                        normalize_zero(position_mm[1]),
                    ],
                    rotation_deg: normalize_angle_deg(rotation_deg),
                    elevation_mm: 2.0,
                    height_mm: normalize_zero(thickness_mm),
                },
                FragmentItemPlacement::Ceiling {
                    position_mm,
                    rotation_deg,
                    drop_mm,
                } => {
                    let ceiling = self.ceiling_height_mm.unwrap_or(2500.0);
                    ResolvedFragmentItemPose {
                        position_mm: [
                            normalize_zero(position_mm[0]),
                            normalize_zero(position_mm[1]),
                        ],
                        rotation_deg: normalize_angle_deg(rotation_deg),
                        elevation_mm: normalize_zero(ceiling - drop_mm - item_height),
                        height_mm: normalize_zero(item_height),
                    }
                }
                FragmentItemPlacement::Wall {
                    wall_index,
                    along_wall_mm,
                    elevation_mm,
                    inset_mm,
                } => {
                    if wall_index >= n {
                        return Err(format!(
                            "item {idx} references out-of-range wallIndex {wall_index} (walls={n})"
                        ));
                    }
                    let p0 = self.vertices_mm[wall_index];
                    let p1 = self.vertices_mm[(wall_index + 1) % n];
                    let dx = p1[0] - p0[0];
                    let dy = p1[1] - p0[1];
                    let len = dx.hypot(dy);
                    if !len.is_finite() || len <= 1e-9 {
                        return Err(format!("degenerate fragment wall edge {wall_index}"));
                    }
                    let tx = dx / len;
                    let ty = dy / len;
                    // Clear ring is CCW, so interior face normal is Left = (-ty, tx).
                    let nx = -ty;
                    let ny = tx;
                    let offset = inset_mm + item_depth * 0.5;
                    let px = p0[0] + tx * along_wall_mm + nx * offset;
                    let py = p0[1] + ty * along_wall_mm + ny * offset;
                    let yaw_deg = normalize_angle_deg(dy.atan2(dx).to_degrees());
                    ResolvedFragmentItemPose {
                        position_mm: [normalize_zero(px), normalize_zero(py)],
                        rotation_deg: yaw_deg,
                        elevation_mm: normalize_zero(elevation_mm),
                        height_mm: normalize_zero(item_height),
                    }
                }
            };

            let final_pose = if let Some(ref sup) = item.supported_by {
                if matches!(
                    item.placement,
                    FragmentItemPlacement::Wall { .. } | FragmentItemPlacement::Ceiling { .. }
                ) {
                    return Err(format!(
                        "item {idx} cannot combine supportedBy with a wall or ceiling placement"
                    ));
                }
                if !sup.clearance_mm.is_finite()
                    || sup.clearance_mm < 0.0
                    || sup.clearance_mm > DIMENSION_CAP_MM
                {
                    return Err(format!(
                        "item {idx} supportedBy.clearanceMm must be finite and in [0, {DIMENSION_CAP_MM}]"
                    ));
                }
                if let Some([lx, ly]) = sup.local_position_mm {
                    if !lx.is_finite()
                        || !ly.is_finite()
                        || lx.abs() > COORD_BOUND_MM
                        || ly.abs() > COORD_BOUND_MM
                    {
                        return Err(format!(
                            "item {idx} supportedBy.localPositionMm must be finite and within ±{COORD_BOUND_MM} mm"
                        ));
                    }
                }
                if let Some(lr) = sup.local_rotation_deg {
                    if !lr.is_finite() {
                        return Err(format!(
                            "item {idx} supportedBy.localRotationDeg must be finite"
                        ));
                    }
                }
                let &host_idx = id_to_idx.get(sup.host_item_id.as_str()).ok_or_else(|| {
                    format!(
                        "item {idx} supportedBy references unknown hostItemId {:?}",
                        sup.host_item_id
                    )
                })?;
                let host_pose = resolved[host_idx].ok_or_else(|| {
                    format!(
                        "item {idx} supportedBy host {:?} was not resolved ahead of child",
                        sup.host_item_id
                    )
                })?;
                let host_top_mm = normalize_zero(host_pose.elevation_mm + host_pose.height_mm);
                let (derived_pos, derived_rot) = world_to_host_local(
                    host_pose.position_mm,
                    host_pose.rotation_deg,
                    base_pose.position_mm,
                    base_pose.rotation_deg,
                );
                let support = SupportAttachment {
                    host_asset_id: Uuid::nil(),
                    surface: sup.surface,
                    local_position_mm: sup.local_position_mm.unwrap_or(derived_pos),
                    clearance_mm: sup.clearance_mm,
                    local_rotation_deg: sup.local_rotation_deg.unwrap_or(derived_rot),
                }
                .normalized();
                support.validate_fields()?;
                let world_pose = host_local_to_world(
                    host_pose.position_mm,
                    host_pose.rotation_deg,
                    host_top_mm,
                    &support,
                );
                if !world_pose.translation_mm[0].is_finite()
                    || !world_pose.translation_mm[1].is_finite()
                    || world_pose.translation_mm[0].abs() > COORD_BOUND_MM
                    || world_pose.translation_mm[1].abs() > COORD_BOUND_MM
                    || !world_pose.elevation_mm.is_finite()
                    || world_pose.elevation_mm.abs() > COORD_BOUND_MM
                {
                    return Err(format!(
                        "item {idx} resolved supportedBy pose exceeds coordinate bounds"
                    ));
                }
                ResolvedFragmentItemPose {
                    position_mm: world_pose.translation_mm,
                    rotation_deg: world_pose.rotation_deg,
                    elevation_mm: world_pose.elevation_mm,
                    height_mm: base_pose.height_mm,
                }
            } else {
                base_pose
            };

            resolved[idx] = Some(final_pose);
        }

        Ok(resolved
            .into_iter()
            .map(|p| p.expect("every item resolved in topological order"))
            .collect())
    }

    /// Explicitly converts a v3 (or v1/v2) fragment into a valid v2
    /// [`RoomFragment`] plus a structured [`DowngradeReport`] listing every
    /// feature that had to be omitted or flattened.
    ///
    /// Preserves the room shell, openings, `floorFinish`, `interiorColor`,
    /// `windowSill`, elevated floor/wall/ceiling items, `materialColors`,
    /// `catalogId`/`digest`, and the exact fragment-local world poses &
    /// elevations of `supportedBy` items (baked in topological order).
    pub fn downgrade_to_v2(&self) -> Result<(RoomFragment, DowngradeReport), String> {
        let topo_order = self.topological_item_order()?;
        let resolved_poses = self.resolve_fragment_local_item_poses(&topo_order)?;

        let mut report = DowngradeReport::default();

        for (idx, zone) in self.floor_finish_zones.iter().enumerate() {
            report.dropped_floor_finish_zones += 1;
            report.notes.push(format!(
                "dropped floorFinishZone #{idx} ({} {})",
                zone.finish.pattern.as_str(),
                zone.finish.base_color
            ));
        }

        for (idx, region) in self.wall_finish_regions.iter().enumerate() {
            report.dropped_wall_finish_regions += 1;
            report.notes.push(format!(
                "dropped wallFinishRegion #{idx} on wallIndex {} ({} {})",
                region.wall_index,
                region.finish.pattern.as_str(),
                region.finish.base_color
            ));
        }

        for body in &self.construction_bodies {
            report.dropped_construction_bodies += 1;
            report.notes.push(format!(
                "dropped constructionBody {:?} (role: {:?})",
                body.name, body.role
            ));
        }

        let mut items = Vec::with_capacity(self.items.len());
        for (idx, item) in self.items.iter().enumerate() {
            let mut v2_item = item.clone();

            if let Some(ref sup) = item.supported_by {
                let pose = resolved_poses[idx];
                v2_item.placement = FragmentItemPlacement::Floor {
                    position_mm: pose.position_mm,
                    rotation_deg: pose.rotation_deg,
                    elevation_mm: pose.elevation_mm,
                };
                report.flattened_support_links += 1;
                report.notes.push(format!(
                    "flattened supportedBy link on item {:?} -> host {:?} (baked elevation {:.1} mm)",
                    item.name, sup.host_item_id, pose.elevation_mm
                ));
            }

            if let Some(ref spec) = item.parametric {
                v2_item.dimensions_mm = spec.dimensions_mm();
                if v2_item.role.is_none() {
                    v2_item.role = Some(spec.default_role());
                }
                report.flattened_parametric_items += 1;
                report.notes.push(format!(
                    "flattened parametric {} on item {:?}",
                    spec.archetype_id(),
                    item.name
                ));
            }

            if let Some(hint) = item.presentation {
                report.dropped_presentation_hints += 1;
                report.notes.push(format!(
                    "dropped presentation hint {:?} on item {:?}",
                    hint.as_str(),
                    item.name
                ));
            }

            v2_item.id = None;
            v2_item.parametric = None;
            v2_item.supported_by = None;
            v2_item.presentation = None;
            items.push(v2_item);
        }

        let downgraded = RoomFragment {
            schema_version: ROOM_FRAGMENT_V2_VERSION,
            name: self.name.clone(),
            ceiling_height_mm: self.ceiling_height_mm,
            vertices_mm: self.vertices_mm.clone(),
            walls: self.walls.clone(),
            openings: self.openings.clone(),
            floor_finish: self.floor_finish.clone(),
            items,
            calibrated: self.calibrated,
            floor_finish_zones: Vec::new(),
            wall_finish_regions: Vec::new(),
            construction_bodies: Vec::new(),
        };

        Ok((downgraded, report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finishes::SurfaceFinishPattern;
    use crate::parametric_kitchen::{
        CountertopCutout, CountertopEdgeProfile, CountertopParams, CutoutKind,
        KitchenCabinetParams, KitchenCabinetVariant, KitchenFrontStyle,
    };

    fn sample_v3_kitchen() -> RoomFragment {
        let base_cab = ParametricAsset::kitchen_cabinet(
            KitchenCabinetParams {
                width_mm: 2400.0,
                depth_mm: 600.0,
                height_mm: 860.0,
                variant: KitchenCabinetVariant::Base,
                front_style: KitchenFrontStyle::Shaker,
                has_worktop: Some(false),
                ..Default::default()
            },
            None,
        );
        let countertop = ParametricAsset::countertop(
            CountertopParams {
                width_mm: 2400.0,
                depth_mm: 620.0,
                thickness_mm: 40.0,
                outline_mm: None,
                edge_profile: CountertopEdgeProfile::Beveled,
                cutouts: vec![CountertopCutout {
                    kind: CutoutKind::Sink,
                    center_x_mm: -400.0,
                    center_y_mm: 0.0,
                    width_mm: 520.0,
                    depth_mm: 420.0,
                    corner_radius_mm: 16.0,
                }],
                detail: crate::DetailLevel::Standard,
            },
            None,
        );

        RoomFragment {
            schema_version: ROOM_FRAGMENT_V3_VERSION,
            name: Some("Kitchen".into()),
            ceiling_height_mm: Some(2600.0),
            vertices_mm: vec![[0.0, 0.0], [4200.0, 0.0], [4200.0, 3200.0], [0.0, 3200.0]],
            walls: vec![
                FragmentWall {
                    thickness_mm: 150.0,
                    height_mm: None,
                    exterior: Some(true),
                    interior_color: Some(RgbColor([244, 240, 232])),
                    calibrated: Some(true),
                };
                4
            ],
            openings: vec![],
            floor_finish: Some("wood-walnut".into()),
            calibrated: Some(true),
            floor_finish_zones: vec![FragmentFloorFinishZone {
                vertices_mm: vec![[0.0, 0.0], [4200.0, 0.0], [4200.0, 1400.0], [0.0, 1400.0]],
                finish: SurfaceFinishSpec {
                    pattern: SurfaceFinishPattern::CeramicTile,
                    base_color: "#DCD8CE".into(),
                    module_mm: Some([600.0, 600.0]),
                    grout_mm: Some(3.0),
                    grout_color: Some("#B8B4AA".into()),
                    rotation_deg: 0.0,
                    roughness: Some(0.32),
                    seed: 0,
                    palette: Vec::new(),
                },
            }],
            wall_finish_regions: vec![FragmentWallFinishRegion {
                wall_index: 0,
                side: Side::Left,
                start_mm: 600.0,
                end_mm: 3000.0,
                bottom_mm: 900.0,
                top_mm: 1500.0,
                finish: SurfaceFinishSpec {
                    pattern: SurfaceFinishPattern::MosaicLinear,
                    base_color: "#E4E8EA".into(),
                    module_mm: Some([120.0, 40.0]),
                    grout_mm: Some(2.0),
                    grout_color: Some("#C5CCD0".into()),
                    rotation_deg: 0.0,
                    roughness: Some(0.28),
                    seed: 1,
                    palette: vec!["#D6DCE0".into(), "#EEF1F2".into()],
                },
            }],
            construction_bodies: vec![FragmentConstructionBody {
                name: "Kitchen Soffit".into(),
                role: BodyRole::Beam,
                footprint: RectFootprint {
                    start_mm: [600.0, 300.0],
                    end_mm: [3000.0, 300.0],
                    width_mm: 600.0,
                },
                bottom_offsets_mm: None,
                thickness_mm: None,
                drop_mm: Some(350.0),
                ceiling_height_mm: None,
                color: Some(RgbColor([244, 240, 232])),
            }],
            items: vec![
                // Intentionally place child before host in the array to exercise topological sorting.
                FragmentItem {
                    id: Some("coffee-maker".into()),
                    name: "Espresso Machine".into(),
                    role: Some(AssetRole::Furniture),
                    catalog_id: Some("coffee-maker".into()),
                    digest: None,
                    dimensions_mm: [280.0, 320.0, 360.0],
                    material_colors: None,
                    parametric: None,
                    supported_by: Some(FragmentSupportRef {
                        host_item_id: "countertop-main".into(),
                        surface: SupportSurface::Top,
                        clearance_mm: 0.0,
                        local_position_mm: Some([500.0, 40.0]),
                        local_rotation_deg: Some(15.0),
                    }),
                    presentation: Some(FragmentPresentationHint::Staging),
                    placement: FragmentItemPlacement::Floor {
                        position_mm: [1800.0, 310.0],
                        rotation_deg: 0.0,
                        elevation_mm: 0.0,
                    },
                },
                FragmentItem {
                    id: Some("countertop-main".into()),
                    name: "Quartz Countertop".into(),
                    role: Some(AssetRole::Furniture),
                    catalog_id: None,
                    digest: None,
                    dimensions_mm: [2400.0, 620.0, 40.0],
                    material_colors: None,
                    parametric: Some(countertop),
                    supported_by: Some(FragmentSupportRef {
                        host_item_id: "base-cab-1".into(),
                        surface: SupportSurface::Top,
                        clearance_mm: 0.0,
                        local_position_mm: Some([0.0, 10.0]),
                        local_rotation_deg: Some(0.0),
                    }),
                    presentation: Some(FragmentPresentationHint::Primary),
                    placement: FragmentItemPlacement::Floor {
                        position_mm: [1800.0, 310.0],
                        rotation_deg: 0.0,
                        elevation_mm: 0.0,
                    },
                },
                FragmentItem {
                    id: Some("base-cab-1".into()),
                    name: "Base Cabinet Run".into(),
                    role: None,
                    catalog_id: Some("kitchen-base-cabinet".into()),
                    digest: None,
                    dimensions_mm: [2400.0, 600.0, 860.0],
                    material_colors: None,
                    parametric: Some(base_cab),
                    supported_by: None,
                    presentation: Some(FragmentPresentationHint::Primary),
                    placement: FragmentItemPlacement::Floor {
                        position_mm: [1800.0, 300.0],
                        rotation_deg: 0.0,
                        elevation_mm: 0.0,
                    },
                },
            ],
        }
    }

    #[test]
    fn downgrade_to_v2_bakes_transitive_support_poses_and_reports_exact_counts() {
        let v3 = sample_v3_kitchen();
        let (v2, report) = v3.downgrade_to_v2().expect("downgrade succeeds");

        assert_eq!(v2.schema_version, ROOM_FRAGMENT_V2_VERSION);
        assert!(!v2.has_v3_features());
        assert_eq!(v2.floor_finish.as_deref(), Some("wood-walnut"));
        assert_eq!(report.dropped_floor_finish_zones, 1);
        assert_eq!(report.dropped_wall_finish_regions, 1);
        assert_eq!(report.dropped_construction_bodies, 1);
        assert_eq!(report.flattened_parametric_items, 2);
        assert_eq!(report.flattened_support_links, 2);
        assert_eq!(report.dropped_presentation_hints, 3);
        assert_eq!(report.total_changes(), 10);
        assert!(!report.is_lossless());

        // Coffee maker (index 0) sits on countertop (top = 860 + 40 = 900) at [1800+500, 310+40], rot 15°.
        assert_eq!(
            v2.items[0].placement,
            FragmentItemPlacement::Floor {
                position_mm: [2300.0, 350.0],
                rotation_deg: 15.0,
                elevation_mm: 900.0,
            }
        );
        assert_eq!(v2.items[0].catalog_id.as_deref(), Some("coffee-maker"));
        // Countertop (index 1) sits on base cabinet (top = 860) at [1800, 310], rot 0°.
        assert_eq!(
            v2.items[1].placement,
            FragmentItemPlacement::Floor {
                position_mm: [1800.0, 310.0],
                rotation_deg: 0.0,
                elevation_mm: 860.0,
            }
        );
        // Base cabinet (index 2) keeps floor placement and acquires parametric default role.
        assert_eq!(v2.items[2].role, Some(AssetRole::Furniture));

        // Downgrading the resulting v2 again is lossless.
        let (v2_again, report2) = v2.downgrade_to_v2().expect("idempotent downgrade");
        assert_eq!(v2_again, v2);
        assert!(report2.is_lossless());
        assert!(report2.notes.is_empty());
    }

    #[test]
    fn v3_serde_rejects_unknown_fields_everywhere() {
        let v3 = sample_v3_kitchen();
        let val = serde_json::to_value(&v3).unwrap();
        let roundtrip: RoomFragment = serde_json::from_value(val.clone()).unwrap();
        assert_eq!(roundtrip, v3);

        // Top-level unknown field (e.g. private inventory / survey confidence).
        let mut top = val.clone();
        top["surveyConfidence"] = serde_json::json!(0.92);
        assert!(serde_json::from_value::<RoomFragment>(top).is_err());

        // Item-level unknown field.
        let mut item = val.clone();
        item["items"][0]["inventoryId"] = serde_json::json!("inv-123");
        assert!(serde_json::from_value::<RoomFragment>(item).is_err());

        // Parametric nested unknown field.
        let mut param = val.clone();
        param["items"][2]["parametric"]["surveyEvidence"] = serde_json::json!("photo-1");
        assert!(serde_json::from_value::<RoomFragment>(param).is_err());

        // SupportedBy nested unknown field.
        let mut sup = val.clone();
        sup["items"][0]["supportedBy"]["confidence"] = serde_json::json!(0.8);
        assert!(serde_json::from_value::<RoomFragment>(sup).is_err());

        // FloorFinishZone unknown field.
        let mut fz = val.clone();
        fz["floorFinishZones"][0]["sourceTag"] = serde_json::json!("scan");
        assert!(serde_json::from_value::<RoomFragment>(fz).is_err());

        // WallFinishRegion unknown field.
        let mut wr = val.clone();
        wr["wallFinishRegions"][0]["extra"] = serde_json::json!(true);
        assert!(serde_json::from_value::<RoomFragment>(wr).is_err());

        // ConstructionBody unknown field.
        let mut cb = val;
        cb["constructionBodies"][0]["internalId"] = serde_json::json!("b1");
        assert!(serde_json::from_value::<RoomFragment>(cb).is_err());
    }

    #[test]
    fn topological_item_order_rejects_cycles_and_dangling_hosts() {
        let mut v3 = sample_v3_kitchen();
        // Create a 2-hop cycle: base-cab-1 -> coffee-maker -> countertop-main -> base-cab-1.
        v3.items[2].supported_by = Some(FragmentSupportRef {
            host_item_id: "coffee-maker".into(),
            surface: SupportSurface::Top,
            clearance_mm: 0.0,
            local_position_mm: None,
            local_rotation_deg: None,
        });
        let err = v3.topological_item_order().unwrap_err();
        assert!(err.contains("cycle"), "{err}");
        assert!(v3.downgrade_to_v2().is_err());

        // Dangling host reference.
        let mut dangling = sample_v3_kitchen();
        dangling.items[0]
            .supported_by
            .as_mut()
            .unwrap()
            .host_item_id = "missing-host".into();
        let err = dangling.topological_item_order().unwrap_err();
        assert!(err.contains("unknown hostItemId"), "{err}");
    }
}
