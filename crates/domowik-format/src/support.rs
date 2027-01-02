//! Generic horizontal object-to-object support attachment (`supportedBy`).
//!
//! Allows an [`AssetInstance`] (e.g. a coffee maker or bowl) to declare an
//! optional authoritative horizontal support relationship on a host
//! [`AssetInstance`] (e.g. a countertop or table) without introducing any
//! inventory or domain-specific coupling.
//!
//! # Storage & Compatibility
//!
//! Serialized as the optional top-level `"supportedBy"` field on an
//! `assetInstance` via its preserved `unknown` map (FORMAT-SPEC §8 U2).
//! Existing `.domo` plans without `"supportedBy"` load and serialize
//! identically, no schema version bump or required feature is introduced, and
//! older readers preserve the field verbatim.
//!
//! # Units & Coordinate Conventions
//!
//! - Plan-plane offsets (`localPositionMm`) and vertical clearance
//!   (`clearanceMm`) are in millimetres, bounded by [`COORD_BOUND_MM`] and
//!   [`DIMENSION_CAP_MM`] respectively.
//! - Angles (`localRotationDeg`) are finite degrees counter-clockwise in the
//!   right-handed plan plane (FORMAT-SPEC §3).
//! - Cardinal host angles (`0°`, `90°`, `180°`, `270°`) evaluate exact sine and
//!   cosine values so orthogonal placements remain bit-exact without trig drift.
//! - All outputs are deterministic binary64 values with `-0.0` normalized to
//!   `+0.0` (FORMAT-SPEC §3.2).

use crate::{
    layout::{AssetAttachment, ResolvedAssetPose},
    AssetInstance, Document, ValidationError, COORD_BOUND_MM, DIMENSION_CAP_MM,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Top-level serialized field name on `assetInstance` for horizontal support.
pub const SUPPORTED_BY_FIELD: &str = "supportedBy";

/// Top-level serialized field name on `assetInstance` for bottom elevation
/// above the host level's finished floor, in millimetres (issue 0109).
pub const EDITOR_ELEVATION_FIELD: &str = "editorElevationMm";

/// Horizontal support surface on a host [`AssetInstance`].
///
/// Scoped initially to `Top` (the horizontal top surface of the host object).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupportSurface {
    /// Horizontal top plane of the host asset (`host_elevation_mm + host_height_mm`).
    #[default]
    Top,
}

/// Optional horizontal object-to-object support relationship (`supportedBy`).
///
/// Stores the child's pose in the host asset's local plan frame so moving,
/// rotating, elevating, or resizing the host deterministically propagates
/// world transforms to every transitive supported descendant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupportAttachment {
    /// Stable UUID of the supporting host [`AssetInstance`].
    pub host_asset_id: Uuid,
    /// Host horizontal surface carrying this asset (defaults to [`SupportSurface::Top`]).
    #[serde(default)]
    pub surface: SupportSurface,
    /// Offset `[local_x_mm, local_y_mm]` from the host's centre in the host's
    /// plan-plane frame (rotated by the host's world yaw), in millimetres.
    pub local_position_mm: [f64; 2],
    /// Vertical clearance above the host's top surface in millimetres (`>= 0.0`).
    #[serde(default)]
    pub clearance_mm: f64,
    /// Counter-clockwise yaw offset relative to the host's world yaw, in degrees.
    #[serde(default)]
    pub local_rotation_deg: f64,
}

/// Normalizes `-0.0` to `+0.0` per FORMAT-SPEC §3.2.
#[inline]
pub fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Normalizes a finite angle in degrees into `[0.0, 360.0)` with `-0.0` mapped
/// to `+0.0`.
#[inline]
pub fn normalize_angle_deg(deg: f64) -> f64 {
    let mut r = deg.rem_euclid(360.0);
    if r >= 360.0 || r == 0.0 {
        r = 0.0;
    }
    r
}

/// Exact `(sin, cos)` at cardinal degrees (`0°`, `90°`, `180°`, `270°`), and
/// standard IEEE-754 `sin_cos` otherwise.
#[inline]
pub fn sin_cos_deg(deg: f64) -> (f64, f64) {
    let norm = normalize_angle_deg(deg);
    if norm == 0.0 {
        (0.0, 1.0)
    } else if norm == 90.0 {
        (1.0, 0.0)
    } else if norm == 180.0 {
        (0.0, -1.0)
    } else if norm == 270.0 {
        (-1.0, 0.0)
    } else {
        norm.to_radians().sin_cos()
    }
}

impl SupportAttachment {
    /// Returns a copy with negative zeros canonicalized to `+0.0`.
    pub fn normalized(mut self) -> Self {
        self.local_position_mm = [
            normalize_zero(self.local_position_mm[0]),
            normalize_zero(self.local_position_mm[1]),
        ];
        self.clearance_mm = normalize_zero(self.clearance_mm);
        self.local_rotation_deg = normalize_zero(self.local_rotation_deg);
        self
    }

    /// Validates numeric finiteness and magnitude bounds on this attachment.
    pub fn validate_fields(&self) -> Result<(), String> {
        let [lx, ly] = self.local_position_mm;
        if !lx.is_finite() || !ly.is_finite() {
            return Err("supportedBy localPositionMm must be finite".into());
        }
        if lx.abs() > COORD_BOUND_MM || ly.abs() > COORD_BOUND_MM {
            return Err(format!(
                "supportedBy localPositionMm exceeds coordinate bound ({COORD_BOUND_MM} mm)"
            ));
        }
        if !self.clearance_mm.is_finite()
            || self.clearance_mm < 0.0
            || self.clearance_mm > DIMENSION_CAP_MM
        {
            return Err(format!(
                "supportedBy clearanceMm must be finite and in [0, {DIMENSION_CAP_MM}]"
            ));
        }
        if !self.local_rotation_deg.is_finite() {
            return Err("supportedBy localRotationDeg must be finite".into());
        }
        Ok(())
    }
}

/// Converts a child's world plan pose into host-local `(local_position_mm,
/// local_rotation_deg)` relative to the host's world pose.
///
/// Uses the inverse 2D counter-clockwise rotation `R(-host_rotation_deg)`.
/// All returned values normalize `-0.0` to `+0.0` and wrap relative rotation
/// into `[0.0, 360.0)`.
pub fn world_to_host_local(
    host_translation_mm: [f64; 2],
    host_rotation_deg: f64,
    child_translation_mm: [f64; 2],
    child_rotation_deg: f64,
) -> ([f64; 2], f64) {
    let (sin, cos) = sin_cos_deg(host_rotation_deg);
    let dx = child_translation_mm[0] - host_translation_mm[0];
    let dy = child_translation_mm[1] - host_translation_mm[1];
    let lx = normalize_zero(cos * dx + sin * dy);
    let ly = normalize_zero(-sin * dx + cos * dy);
    let lrot = normalize_angle_deg(child_rotation_deg - host_rotation_deg);
    ([lx, ly], lrot)
}

/// Computes a supported child's world pose from its host's world pose, the
/// host's top surface elevation above the level floor, and `support`.
///
/// Deterministic binary64 geometry with exact cardinal-angle trig.
pub fn host_local_to_world(
    host_translation_mm: [f64; 2],
    host_rotation_deg: f64,
    host_top_elevation_mm: f64,
    support: &SupportAttachment,
) -> ResolvedAssetPose {
    let (sin, cos) = sin_cos_deg(host_rotation_deg);
    let [lx, ly] = support.local_position_mm;
    let wx = normalize_zero(host_translation_mm[0] + cos * lx - sin * ly);
    let wy = normalize_zero(host_translation_mm[1] + sin * lx + cos * ly);
    let wrot = normalize_angle_deg(host_rotation_deg + support.local_rotation_deg);
    let welev = match support.surface {
        SupportSurface::Top => normalize_zero(host_top_elevation_mm + support.clearance_mm),
    };
    ResolvedAssetPose {
        translation_mm: [wx, wy],
        rotation_deg: wrot,
        elevation_mm: welev,
    }
}

/// Reads and parses the optional `supportedBy` field on an [`AssetInstance`].
///
/// Returns `Ok(None)` when absent, `Ok(Some(att))` when structurally valid
/// JSON (call [`SupportAttachment::validate_fields`] for numeric bounds), or
/// `Err(message)` when malformed (including explicit JSON `null`).
pub fn support_attachment(asset: &AssetInstance) -> Result<Option<SupportAttachment>, String> {
    let Some(raw) = asset.unknown.get(SUPPORTED_BY_FIELD) else {
        return Ok(None);
    };
    let parsed: SupportAttachment =
        serde_json::from_value(raw.clone()).map_err(|e| format!("invalid supportedBy: {e}"))?;
    Ok(Some(parsed))
}

impl AssetInstance {
    /// Parses the optional `supportedBy` horizontal support attachment on this
    /// asset instance.
    pub fn support_attachment(&self) -> Result<Option<SupportAttachment>, String> {
        support_attachment(self)
    }

    /// Returns the host asset UUID when this asset carries a structurally
    /// valid `supportedBy` attachment.
    pub fn supported_by_host(&self) -> Option<Uuid> {
        self.support_attachment()
            .ok()
            .flatten()
            .map(|s| s.host_asset_id)
    }

    /// Sets or clears (`None`) the `supportedBy` field on this asset instance.
    ///
    /// Intended for direct struct construction and tests; interactive and
    /// command-driven edits should use `domowik_edit::support` operations so
    /// transforms, validation, and undo/redo stay atomic.
    pub fn set_support_attachment(&mut self, support: Option<SupportAttachment>) {
        match support {
            Some(att) => {
                let value = serde_json::to_value(att.normalized())
                    .expect("SupportAttachment serialises cleanly");
                self.unknown.insert(SUPPORTED_BY_FIELD.to_owned(), value);
            }
            None => {
                self.unknown.remove(SUPPORTED_BY_FIELD);
            }
        }
    }

    /// Reads finite `editorElevationMm` (relative to the host level's floor)
    /// from the preserved field map when present and within [`COORD_BOUND_MM`].
    pub fn editor_elevation_mm(&self) -> Option<f64> {
        self.unknown
            .get(EDITOR_ELEVATION_FIELD)
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && v.abs() <= COORD_BOUND_MM)
    }
}

impl Document {
    /// Direct child asset instances supported by `host_id`, in document order.
    pub fn supported_children(&self, host_id: Uuid) -> impl Iterator<Item = &AssetInstance> {
        self.asset_instances
            .iter()
            .filter(move |a| a.supported_by_host() == Some(host_id))
    }

    /// Returns all transitive supported descendants of `changed_host_ids` in
    /// deterministic topological parent-before-child order `(depth, uuid)`.
    ///
    /// An asset is included if and only if it has a strict support ancestor in
    /// `changed_host_ids`. Safe against cyclic/unvalidated graphs (terminates
    /// without infinite loops).
    pub fn supported_descendants_topological(&self, changed_host_ids: &[Uuid]) -> Vec<Uuid> {
        if changed_host_ids.is_empty() || self.asset_instances.is_empty() {
            return Vec::new();
        }
        let changed: HashSet<Uuid> = changed_host_ids.iter().copied().collect();
        let parent_of: HashMap<Uuid, Uuid> = self
            .asset_instances
            .iter()
            .filter_map(|a| a.supported_by_host().map(|host| (a.id, host)))
            .collect();
        if parent_of.is_empty() {
            return Vec::new();
        }

        let mut descendants: Vec<(usize, Uuid)> = Vec::new();
        let mut seen_nodes: HashSet<Uuid> = HashSet::new();
        for asset in &self.asset_instances {
            if !seen_nodes.insert(asset.id) {
                continue;
            }
            let Some(mut cursor) = parent_of.get(&asset.id).copied() else {
                continue;
            };
            let mut visited: HashSet<Uuid> = HashSet::from([asset.id]);
            let mut depth = 0usize;
            let mut has_changed_ancestor = false;
            while visited.insert(cursor) {
                depth += 1;
                if changed.contains(&cursor) {
                    has_changed_ancestor = true;
                }
                match parent_of.get(&cursor).copied() {
                    Some(next) => cursor = next,
                    None => break,
                }
            }
            if has_changed_ancestor {
                descendants.push((depth, asset.id));
            }
        }

        descendants.sort_unstable();
        descendants.into_iter().map(|(_, id)| id).collect()
    }

    pub(crate) fn validate_support(&self, errors: &mut Vec<ValidationError>) {
        if self.asset_instances.is_empty() {
            return;
        }
        let mut fail = |id: Uuid, reason: String| {
            errors.push(ValidationError::Support { id, reason });
        };

        let mut asset_by_id: HashMap<Uuid, &AssetInstance> =
            HashMap::with_capacity(self.asset_instances.len());
        for asset in &self.asset_instances {
            asset_by_id.entry(asset.id).or_insert(asset);
        }

        // Valid parent edges (excluding self-edges, which are reported directly).
        let mut parent_of: HashMap<Uuid, Uuid> = HashMap::new();

        for asset in &self.asset_instances {
            if !asset.unknown.contains_key(SUPPORTED_BY_FIELD) {
                continue;
            }
            let support = match support_attachment(asset) {
                Ok(Some(s)) => s,
                Ok(None) => continue,
                Err(msg) => {
                    fail(asset.id, msg);
                    continue;
                }
            };

            if let Err(msg) = support.validate_fields() {
                fail(asset.id, msg);
            }

            if let Some(raw_elev) = asset.unknown.get(EDITOR_ELEVATION_FIELD) {
                match raw_elev.as_f64() {
                    Some(v) if v.is_finite() && v.abs() <= COORD_BOUND_MM => {}
                    _ => fail(
                        asset.id,
                        format!(
                            "editorElevationMm on a supported asset must be finite and within {COORD_BOUND_MM} mm"
                        ),
                    ),
                }
            }

            // One authoritative transform parent per supported asset: wall and
            // ceiling mounts already own the asset's authoritative pose.
            if matches!(
                asset.attachment,
                Some(AssetAttachment::Wall { .. } | AssetAttachment::Ceiling { .. })
            ) {
                fail(
                    asset.id,
                    "asset cannot combine supportedBy with a wall or ceiling attachment; at most one authoritative transform parent is permitted".into(),
                );
            }

            if support.host_asset_id == asset.id {
                fail(
                    asset.id,
                    "supportedBy cannot reference the asset itself (support cycle)".into(),
                );
                continue;
            }

            match asset_by_id.get(&support.host_asset_id) {
                None => fail(
                    asset.id,
                    format!(
                        "supportedBy references unknown host asset {}",
                        support.host_asset_id
                    ),
                ),
                Some(host) => {
                    if host.level_id != asset.level_id {
                        fail(
                            asset.id,
                            format!(
                                "supportedBy host asset {} must be on the same level as the supported asset",
                                support.host_asset_id
                            ),
                        );
                    }
                    parent_of.entry(asset.id).or_insert(support.host_asset_id);
                }
            }
        }

        if parent_of.is_empty() {
            return;
        }

        // O(N) cycle detection over the functional parent graph (out-degree <= 1).
        // state: 1 = resolved non-cycle, 2 = member of a multi-hop cycle.
        let mut state: HashMap<Uuid, u8> = HashMap::with_capacity(parent_of.len());
        for asset in &self.asset_instances {
            if state.contains_key(&asset.id) || !parent_of.contains_key(&asset.id) {
                continue;
            }
            let mut path: Vec<Uuid> = Vec::new();
            let mut pos: HashMap<Uuid, usize> = HashMap::new();
            let mut cur = asset.id;
            loop {
                if state.contains_key(&cur) {
                    for node in path {
                        state.insert(node, 1);
                    }
                    break;
                }
                if let Some(&cycle_start) = pos.get(&cur) {
                    for &node in &path[..cycle_start] {
                        state.insert(node, 1);
                    }
                    for &node in &path[cycle_start..] {
                        state.insert(node, 2);
                    }
                    break;
                }
                pos.insert(cur, path.len());
                path.push(cur);
                match parent_of.get(&cur).copied() {
                    Some(next) => cur = next,
                    None => {
                        for node in path {
                            state.insert(node, 1);
                        }
                        break;
                    }
                }
            }
        }

        let mut reported: HashSet<Uuid> = HashSet::new();
        for asset in &self.asset_instances {
            if state.get(&asset.id) == Some(&2) && reported.insert(asset.id) {
                fail(
                    asset.id,
                    "supportedBy forms a cycle in the support hierarchy".into(),
                );
            }
        }
    }
}
