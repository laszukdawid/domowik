//! Shared atomic edit builders for parametric furniture placement,
//! customization, and source replacement (parametric ↔ imported GLB/USD/OBJ).
//!
//! Pure, caller-owned operation builders with no I/O or global mutation.
//! Every edit validates bounds up front and emits one atomic operation batch
//! suitable for `Session::commit`, preserving full undo/redo fidelity.

use domowik_document::operation::Operation;
use domowik_format::{
    layout::{resolve_asset_dimensions, resolve_asset_pose_with_dims},
    AssetAttachment, AssetDigest, AssetInstance, AssetRole, AssetSource, AutoCount, Document,
    Entity, ParametricAsset, ParametricKind, Side, COORD_BOUND_MM, DIMENSION_CAP_MM,
    DISPLAY_STRING_CAP_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

/// Sizing policy when replacing an existing instance with an imported 3D model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplaceSizingMode {
    /// Keep the instance's current effective physical W × D × H.
    #[default]
    KeepCurrent,
    /// Adopt the imported model's natural measured physical dimensions.
    UseModelSize,
    /// Fit the imported model proportionally inside the current instance's W × D × H box.
    FitWithinCurrent,
}

/// Target content source for an atomic [`replace_asset_source`] operation.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplaceSourceTarget {
    /// Replace with an imported/static model blob (`sha256:...`).
    Model {
        digest: AssetDigest,
        /// Natural physical dimensions `[width, depth, height]` in mm of the target model.
        model_dimensions_mm: [f64; 3],
        sizing: ReplaceSizingMode,
        /// Optional yaw adjustment (e.g. `90.0`, `180.0`, `-90.0`) for third-party
        /// models authored with a different front-facing axis.
        rotation_delta_deg: f64,
        display_name: Option<String>,
    },
    /// Replace with a parametric furniture specification.
    Parametric {
        spec: ParametricAsset,
        rotation_delta_deg: f64,
        display_name: Option<String>,
    },
}

/// Builds a single atomic batch placing a new parametric furniture instance on `level_id`.
#[allow(clippy::too_many_arguments)]
pub fn place_parametric(
    doc: &Document,
    level_id: Uuid,
    spec: ParametricAsset,
    translation_mm: [f64; 2],
    rotation_deg: f64,
    display_name: Option<String>,
    attachment: Option<AssetAttachment>,
    role: Option<AssetRole>,
) -> Result<(Uuid, Vec<Operation>), String> {
    if doc.level(level_id).is_none() {
        return Err("unknown target level".into());
    }
    spec.validate()?;
    if !translation_mm
        .iter()
        .all(|v| v.is_finite() && v.abs() <= COORD_BOUND_MM)
    {
        return Err("position is outside the supported coordinate range".into());
    }
    if !rotation_deg.is_finite() {
        return Err("rotation must be finite".into());
    }
    if let Some(ref name) = display_name {
        if name.len() > DISPLAY_STRING_CAP_BYTES {
            return Err("display name exceeds byte limit".into());
        }
    }
    let id = Uuid::now_v7();
    let mut instance = AssetInstance::from_parametric(
        id,
        level_id,
        spec,
        translation_mm,
        rotation_deg,
        display_name,
        attachment.clone(),
        role,
    );
    if matches!(attachment, Some(AssetAttachment::Wall { .. })) {
        let dims = resolve_asset_dimensions(&instance, None, [1000.0, 1000.0], Some(1000.0));
        let pose = resolve_asset_pose_with_dims(doc, &instance, dims);
        instance.transform.translation_mm = pose.translation_mm;
        instance.transform.rotation_deg = pose.rotation_deg;
    }
    Ok((id, vec![Operation::create(Entity::AssetInstance(instance))]))
}

/// Updates an existing parametric instance's specification (dimensions, doors,
/// shelves, drawers, styles, detail) in one atomic undoable batch.
///
/// Enforces `scaleUniform == 1.0`, clears any legacy `editorFootprintMm` /
/// `editorHeightMm` overrides, and recomputes fallback transform coordinates
/// when wall-attached so the front/back stays flush against the host wall.
pub fn update_parametric(
    doc: &Document,
    asset_id: Uuid,
    spec: ParametricAsset,
    display_name: Option<String>,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    if !asset.is_parametric() {
        return Err("asset instance is not parametric; use replace to convert its source".into());
    }
    spec.validate()?;
    if let Some(ref name) = display_name {
        if name.len() > DISPLAY_STRING_CAP_BYTES {
            return Err("display name exceeds byte limit".into());
        }
    }

    if asset.parametric() == Some(&spec)
        && (display_name.is_none() || asset.display_name == display_name)
        && (asset.transform.scale_uniform - 1.0).abs() <= 1e-9
    {
        return Ok(Vec::new());
    }

    let mut preview = asset.clone();
    preview.source = AssetSource::Parametric {
        spec: Box::new(spec.clone()),
    };
    preview.transform.scale_uniform = 1.0;

    let mut fields = Map::new();
    fields.insert(
        "source".into(),
        serde_json::to_value(domowik_format::AssetSourceWire::Parametric {
            spec: Box::new(spec),
        })
        .map_err(|e| e.to_string())?,
    );
    if asset.unknown.contains_key("editorFootprintMm") {
        fields.insert("editorFootprintMm".into(), Value::Null);
    }
    if asset.unknown.contains_key("editorHeightMm") {
        fields.insert("editorHeightMm".into(), Value::Null);
    }
    if let Some(name) = display_name {
        fields.insert("displayName".into(), Value::String(name));
    }

    let mut next_transform = preview.transform.clone();
    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
        let dims = resolve_asset_dimensions(&preview, None, [1000.0, 1000.0], Some(1000.0));
        let pose = resolve_asset_pose_with_dims(doc, &preview, dims);
        next_transform.translation_mm = pose.translation_mm;
        next_transform.rotation_deg = pose.rotation_deg;
    }
    if next_transform != asset.transform {
        fields.insert(
            "transform".into(),
            serde_json::to_value(&next_transform).map_err(|e| e.to_string())?,
        );
    }
    Ok(vec![Operation::set_fields(asset_id, fields)])
}

/// Atomically replaces an instance's content source (parametric <-> imported GLB/USD/OBJ
/// or model <-> model) while preserving instance UUID, level, compatible attachment,
/// and intended location.
///
/// Pass `current_model_dimensions_mm` (measured from the existing model blob when
/// model-backed) so `KeepCurrent` and `FitWithinCurrent` preserve the exact displayed
/// height of legacy models without `editorHeightMm`.
///
/// Clears source-specific `materialColors` keys (restorable via undo) so
/// incompatible material IDs never silently corrupt appearance.
pub fn replace_asset_source(
    doc: &Document,
    asset_id: Uuid,
    current_model_dimensions_mm: Option<[f64; 3]>,
    target: ReplaceSourceTarget,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    let current_dims =
        resolve_asset_dimensions(asset, current_model_dimensions_mm, [1000.0, 1000.0], None);

    let mut fields = Map::new();
    let mut preview = asset.clone();
    // Always clear incompatible material color overrides; undo restores prior palette.
    if asset.unknown.contains_key("materialColors") {
        fields.insert("materialColors".into(), Value::Null);
        preview.unknown.remove("materialColors");
    }

    let req_rot_delta = match &target {
        ReplaceSourceTarget::Model {
            rotation_delta_deg, ..
        }
        | ReplaceSourceTarget::Parametric {
            rotation_delta_deg, ..
        } => *rotation_delta_deg,
    };
    if !req_rot_delta.is_finite() {
        return Err("rotation delta must be finite".into());
    }
    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. }))
        && req_rot_delta.rem_euclid(360.0).abs() > 1e-9
        && (360.0 - req_rot_delta.rem_euclid(360.0)).abs() > 1e-9
    {
        return Err(
            "cannot apply a rotation delta to a wall-attached item; detach it from the wall first"
                .into(),
        );
    }

    match target {
        ReplaceSourceTarget::Model {
            digest,
            model_dimensions_mm,
            sizing,
            rotation_delta_deg,
            display_name,
        } => {
            if !digest.is_valid() {
                return Err("replacement model digest is malformed".into());
            }
            if !model_dimensions_mm
                .iter()
                .all(|v| v.is_finite() && *v > 0.0 && *v <= DIMENSION_CAP_MM)
            {
                return Err("replacement model dimensions are out of bounds".into());
            }
            if !rotation_delta_deg.is_finite() {
                return Err("rotation delta must be finite".into());
            }
            if let Some(ref name) = display_name {
                if name.len() > DISPLAY_STRING_CAP_BYTES {
                    return Err("display name exceeds byte limit".into());
                }
            }

            let target_dims = match sizing {
                ReplaceSizingMode::KeepCurrent => current_dims.scaled_mm,
                ReplaceSizingMode::UseModelSize => model_dimensions_mm,
                ReplaceSizingMode::FitWithinCurrent => {
                    let cur = current_dims.scaled_mm;
                    let ratio = (cur[0] / model_dimensions_mm[0])
                        .min(cur[1] / model_dimensions_mm[1])
                        .min(cur[2] / model_dimensions_mm[2]);
                    [
                        (model_dimensions_mm[0] * ratio).clamp(1.0, DIMENSION_CAP_MM),
                        (model_dimensions_mm[1] * ratio).clamp(1.0, DIMENSION_CAP_MM),
                        (model_dimensions_mm[2] * ratio).clamp(1.0, DIMENSION_CAP_MM),
                    ]
                }
            };

            fields.insert("source".into(), Value::Null);
            fields.insert("digest".into(), Value::String(digest.as_str().to_owned()));
            fields.insert(
                "editorFootprintMm".into(),
                json!([target_dims[0], target_dims[1]]),
            );
            fields.insert("editorHeightMm".into(), json!(target_dims[2]));
            if let Some(name) = display_name {
                fields.insert("displayName".into(), Value::String(name));
            }

            preview.source = AssetSource::Model { digest };
            preview.unknown.insert(
                "editorFootprintMm".into(),
                json!([target_dims[0], target_dims[1]]),
            );
            preview
                .unknown
                .insert("editorHeightMm".into(), json!(target_dims[2]));
            preview.transform.scale_uniform = 1.0;
            preview.transform.rotation_deg =
                (asset.transform.rotation_deg + rotation_delta_deg).rem_euclid(360.0);
        }
        ReplaceSourceTarget::Parametric {
            spec,
            rotation_delta_deg,
            display_name,
        } => {
            spec.validate()?;
            if !rotation_delta_deg.is_finite() {
                return Err("rotation delta must be finite".into());
            }
            if let Some(ref name) = display_name {
                if name.len() > DISPLAY_STRING_CAP_BYTES {
                    return Err("display name exceeds byte limit".into());
                }
            }

            fields.insert("digest".into(), Value::Null);
            fields.insert(
                "source".into(),
                serde_json::to_value(domowik_format::AssetSourceWire::Parametric {
                    spec: Box::new(spec.clone()),
                })
                .map_err(|e| e.to_string())?,
            );
            fields.insert("editorFootprintMm".into(), Value::Null);
            fields.insert("editorHeightMm".into(), Value::Null);
            if let Some(name) = display_name {
                fields.insert("displayName".into(), Value::String(name));
            }
            // Replacing a flat floor-surface rug with standing furniture (e.g. a
            // wardrobe) must convert the attachment to Floor and reset the Rug role
            // so the furniture is never flattened to rug thickness.
            if matches!(asset.attachment, Some(AssetAttachment::FloorSurface { .. }))
                && !spec.default_attachment().is_floor_surface()
            {
                let next_att = spec.default_attachment();
                fields.insert(
                    "attachment".into(),
                    serde_json::to_value(&next_att).map_err(|e| e.to_string())?,
                );
                preview.attachment = Some(next_att);
            }
            if asset.role == Some(AssetRole::Rug) && !spec.default_role().is_floor_surface() {
                let next_role = spec.default_role();
                fields.insert(
                    "role".into(),
                    serde_json::to_value(next_role).map_err(|e| e.to_string())?,
                );
                preview.role = Some(next_role);
            }

            preview.source = AssetSource::Parametric {
                spec: Box::new(spec),
            };
            preview.unknown.remove("editorFootprintMm");
            preview.unknown.remove("editorHeightMm");
            preview.transform.scale_uniform = 1.0;
            preview.transform.rotation_deg =
                (asset.transform.rotation_deg + rotation_delta_deg).rem_euclid(360.0);
        }
    }

    if matches!(asset.attachment, Some(AssetAttachment::Wall { .. })) {
        let dims = resolve_asset_dimensions(&preview, None, [1000.0, 1000.0], Some(1000.0));
        let pose = resolve_asset_pose_with_dims(doc, &preview, dims);
        preview.transform.translation_mm = pose.translation_mm;
        preview.transform.rotation_deg = pose.rotation_deg;
    }
    fields.insert(
        "transform".into(),
        serde_json::to_value(&preview.transform).map_err(|e| e.to_string())?,
    );

    Ok(vec![Operation::set_fields(asset_id, fields)])
}

/// Local edge of a parametric furniture footprint being dragged in 2D.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResizeEdge {
    Left,
    Right,
    Front,
    Back,
}

/// Result of computing a Rust-authoritative 2D edge resize on a parametric instance.
#[derive(Debug, Clone, PartialEq)]
pub struct ParametricEdgeResizeResult {
    pub spec: ParametricAsset,
    pub preview_instance: AssetInstance,
    pub translation_mm: [f64; 2],
    pub rotation_deg: f64,
    pub dimensions_mm: [f64; 3],
    pub corners_mm: [[f64; 2]; 4],
    pub attachment: Option<AssetAttachment>,
    pub clamped: bool,
}

fn relax_spec_for_edge_resize(spec: &mut ParametricAsset, is_width: bool) {
    if spec.validate().is_ok() {
        return;
    }
    match &mut spec.kind {
        ParametricKind::Wardrobe(w) => {
            if is_width && !matches!(w.doors, AutoCount::Auto) {
                w.doors = AutoCount::Auto;
            }
            if w.validate().is_err() && w.door_mechanism == domowik_format::DoorMechanism::Sliding {
                let min_sliding_w = 2.0 * domowik_format::WardrobeParams::MIN_DOOR_WIDTH_MM + 40.0;
                if w.width_mm < min_sliding_w {
                    w.width_mm = min_sliding_w;
                }
            }
        }
        ParametricKind::Sideboard(s) => {
            if is_width && !matches!(s.bays, AutoCount::Auto) {
                s.bays = AutoCount::Auto;
            }
        }
        ParametricKind::Dresser(d) => {
            if is_width && !matches!(d.columns, AutoCount::Auto) {
                d.columns = AutoCount::Auto;
            }
        }
        ParametricKind::Bookcase(b) => {
            if is_width && !matches!(b.bays, AutoCount::Auto) {
                b.bays = AutoCount::Auto;
            }
        }
        ParametricKind::CubeShelf(c) => {
            if is_width && !matches!(c.columns, AutoCount::Auto) {
                c.columns = AutoCount::Auto;
            }
        }
        ParametricKind::Nightstand(_) => {}
    }
}

fn footprint_corners(
    center: [f64; 2],
    rotation_deg: f64,
    width_mm: f64,
    depth_mm: f64,
) -> [[f64; 2]; 4] {
    let (sin, cos) = rotation_deg.rem_euclid(360.0).to_radians().sin_cos();
    [
        [-width_mm * 0.5, -depth_mm * 0.5],
        [width_mm * 0.5, -depth_mm * 0.5],
        [width_mm * 0.5, depth_mm * 0.5],
        [-width_mm * 0.5, depth_mm * 0.5],
    ]
    .map(|[x, y]| {
        [
            center[0] + (cos * x - sin * y),
            center[1] + (sin * x + cos * y),
        ]
    })
}

/// Computes the exact resized parametric specification and anchored pose for a
/// 2D edge drag (`Left`, `Right`, `Front`, `Back`) without mutating `doc`.
///
/// Anchors the opposite edge cleanly in plan space (including under arbitrary
/// rotation), keeps wall-attached furniture flush against its host wall when
/// resizing depth, and shifts wall parameter `u` cleanly when resizing width.
pub fn compute_parametric_edge_resize(
    doc: &Document,
    asset_id: Uuid,
    edge: ResizeEdge,
    pointer_mm: [f64; 2],
    snap_mm: Option<f64>,
) -> Result<ParametricEdgeResizeResult, String> {
    if !pointer_mm
        .iter()
        .all(|v| v.is_finite() && v.abs() <= COORD_BOUND_MM)
    {
        return Err("pointer coordinates are outside the supported range".into());
    }
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    let existing_spec = asset
        .parametric()
        .ok_or("edge resize is only supported on parametric furniture")?;

    let is_wall_attached = matches!(asset.attachment, Some(AssetAttachment::Wall { .. }));
    if is_wall_attached && edge == ResizeEdge::Back {
        return Err(
            "cannot resize the back edge of a wall-attached item; drag the front edge instead"
                .into(),
        );
    }
    let is_tilted = asset
        .unknown
        .get("editorRotationXDeg")
        .and_then(Value::as_f64)
        .is_some_and(|v| v.abs() > 1e-6)
        || asset
            .unknown
            .get("editorRotationYDeg")
            .and_then(Value::as_f64)
            .is_some_and(|v| v.abs() > 1e-6);
    if is_tilted {
        return Err("cannot 2D edge-resize a tilted furniture item; reset tilt first".into());
    }

    let current_dims = resolve_asset_dimensions(asset, None, [1000.0, 1000.0], None);
    let current_pose = resolve_asset_pose_with_dims(doc, asset, current_dims);
    let [old_w, old_d, old_h] = current_dims.unscaled_mm;
    let (sin, cos) = current_pose
        .rotation_deg
        .rem_euclid(360.0)
        .to_radians()
        .sin_cos();
    let axis_x = [cos, sin];
    let axis_y = [-sin, cos];
    let (normal, old_span, is_width, sign) = match edge {
        ResizeEdge::Right => (axis_x, old_w, true, 1.0),
        ResizeEdge::Left => ([-axis_x[0], -axis_x[1]], old_w, true, -1.0),
        ResizeEdge::Front => (axis_y, old_d, false, 1.0),
        ResizeEdge::Back => ([-axis_y[0], -axis_y[1]], old_d, false, -1.0),
    };

    let anchor = [
        current_pose.translation_mm[0] - normal[0] * (old_span * 0.5),
        current_pose.translation_mm[1] - normal[1] * (old_span * 0.5),
    ];
    let raw_span =
        (pointer_mm[0] - anchor[0]) * normal[0] + (pointer_mm[1] - anchor[1]) * normal[1];
    let snapped_span =
        match snap_mm.filter(|s| s.is_finite() && *s >= 0.1 && *s <= DIMENSION_CAP_MM) {
            Some(step) => {
                let scaled = raw_span / step;
                if scaled.is_finite() {
                    scaled.round() * step
                } else {
                    raw_span.round()
                }
            }
            None => raw_span.round(),
        };

    let (w_range, d_range, _) = existing_spec.dimensions_bounds_mm();
    let (min_span, mut max_span) = if is_width {
        (w_range[0], w_range[1])
    } else {
        (d_range[0], d_range[1])
    };
    // For wall-attached width resize, cap the maximum reachable width so the
    // center's `u` stays within [0, 1] WITHOUT shifting the anchored opposite edge.
    if is_width {
        if let Some(AssetAttachment::Wall {
            host_wall_id,
            side,
            u,
            ..
        }) = asset.attachment
        {
            if let Some(wall) = doc.wall(host_wall_id) {
                let len = wall.length_mm();
                if len.is_finite() && len > 0.0 {
                    let wall_x_sign = match side {
                        Side::Left => 1.0,
                        Side::Right => -1.0,
                    };
                    let wall_dir = wall_x_sign * sign;
                    let room_along_wall = if wall_dir > 0.0 {
                        (1.0 - u).max(0.0) * len
                    } else {
                        u.max(0.0) * len
                    };
                    let reachable_w = (old_w + 2.0 * room_along_wall).max(min_span);
                    if reachable_w < max_span {
                        max_span = reachable_w;
                    }
                }
            }
        }
    }
    let clamped_span = snapped_span.clamp(min_span, max_span);
    let mut clamped = (clamped_span - snapped_span).abs() > 1e-6;

    let mut next_spec = existing_spec.clone();
    let (mut next_w, mut next_d) = if is_width {
        (clamped_span, old_d)
    } else {
        (old_w, clamped_span)
    };
    next_spec.set_dimensions_mm(next_w, next_d, old_h);
    relax_spec_for_edge_resize(&mut next_spec, is_width);
    let [validated_w, validated_d, validated_h] = next_spec.dimensions_mm();
    if (validated_w - next_w).abs() > 1e-6 || (validated_d - next_d).abs() > 1e-6 {
        clamped = true;
        next_w = validated_w;
        next_d = validated_d;
    }
    next_spec.validate()?;

    if (next_w - old_w).abs() > 1e-6 || (next_d - old_d).abs() > 1e-6 {
        next_spec.preset = None;
    }

    let mut preview = asset.clone();
    preview.source = AssetSource::Parametric {
        spec: Box::new(next_spec.clone()),
    };
    preview.transform.scale_uniform = 1.0;

    if let Some(AssetAttachment::Wall {
        host_wall_id,
        side,
        u,
        elevation_mm,
        inset_mm,
    }) = asset.attachment
    {
        let mut next_u = u;
        if is_width {
            if let Some(wall) = doc.wall(host_wall_id) {
                let len = wall.length_mm();
                if len.is_finite() && len > 0.0 {
                    let wall_x_sign = match side {
                        Side::Left => 1.0,
                        Side::Right => -1.0,
                    };
                    let delta_u = wall_x_sign * sign * (next_w - old_w) * 0.5 / len;
                    let candidate_u = u + delta_u;
                    next_u = candidate_u.clamp(0.0, 1.0);
                    if (next_u - candidate_u).abs() > 1e-9 {
                        clamped = true;
                    }
                }
            }
        }
        preview.attachment = Some(AssetAttachment::Wall {
            host_wall_id,
            side,
            u: next_u,
            elevation_mm,
            inset_mm,
        });
        let next_dims = resolve_asset_dimensions(&preview, None, [1000.0, 1000.0], None);
        let next_pose = resolve_asset_pose_with_dims(doc, &preview, next_dims);
        preview.transform.translation_mm = next_pose.translation_mm;
        preview.transform.rotation_deg = next_pose.rotation_deg;
    } else {
        let delta = if is_width {
            next_w - old_w
        } else {
            next_d - old_d
        };
        let next_center = [
            current_pose.translation_mm[0] + normal[0] * (delta * 0.5),
            current_pose.translation_mm[1] + normal[1] * (delta * 0.5),
        ];
        if !next_center
            .iter()
            .all(|v| v.is_finite() && v.abs() <= COORD_BOUND_MM)
        {
            return Err("resized furniture position exceeds coordinate bounds".into());
        }
        preview.transform.translation_mm = next_center;
        preview.transform.rotation_deg = current_pose.rotation_deg;
    }

    let final_dims = [next_w, next_d, validated_h];
    let final_center = preview.transform.translation_mm;
    let final_rot = preview.transform.rotation_deg;
    let corners_mm = footprint_corners(final_center, final_rot, next_w, next_d);
    let attachment = preview.attachment.clone();

    Ok(ParametricEdgeResizeResult {
        spec: next_spec,
        preview_instance: preview,
        translation_mm: final_center,
        rotation_deg: final_rot,
        dimensions_mm: final_dims,
        corners_mm,
        attachment,
        clamped,
    })
}

/// Builds a single atomic undoable operation batch committing a 2D edge resize
/// on a parametric furniture instance. Returns an empty vector when unchanged.
pub fn resize_parametric_edge(
    doc: &Document,
    asset_id: Uuid,
    edge: ResizeEdge,
    pointer_mm: [f64; 2],
    snap_mm: Option<f64>,
) -> Result<Vec<Operation>, String> {
    let asset = doc
        .asset_instance(asset_id)
        .ok_or("unknown asset instance")?;
    let res = compute_parametric_edge_resize(doc, asset_id, edge, pointer_mm, snap_mm)?;
    if asset.parametric() == Some(&res.spec)
        && asset.transform == res.preview_instance.transform
        && asset.attachment == res.attachment
    {
        return Ok(Vec::new());
    }

    let mut fields = Map::new();
    fields.insert(
        "source".into(),
        serde_json::to_value(domowik_format::AssetSourceWire::Parametric {
            spec: Box::new(res.spec),
        })
        .map_err(|e| e.to_string())?,
    );
    if asset.unknown.contains_key("editorFootprintMm") {
        fields.insert("editorFootprintMm".into(), Value::Null);
    }
    if asset.unknown.contains_key("editorHeightMm") {
        fields.insert("editorHeightMm".into(), Value::Null);
    }
    if res.preview_instance.transform != asset.transform {
        fields.insert(
            "transform".into(),
            serde_json::to_value(&res.preview_instance.transform).map_err(|e| e.to_string())?,
        );
    }
    if res.attachment != asset.attachment {
        fields.insert(
            "attachment".into(),
            serde_json::to_value(&res.attachment).map_err(|e| e.to_string())?,
        );
    }
    Ok(vec![Operation::set_fields(asset_id, fields)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_document::session::Session;

    #[test]
    fn parametric_place_update_replace_round_trip_with_full_undo_redo() {
        let doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let mut session =
            Session::open_snapshot(Uuid::now_v7(), doc, &Default::default(), &[], vec![]).unwrap();

        let spec = ParametricAsset::from_archetype("wardrobe", Some("triple")).unwrap();
        let (id, ops) = place_parametric(
            session.document(),
            level_id,
            spec.clone(),
            [1500.0, 800.0],
            0.0,
            Some("Bedroom Wardrobe".into()),
            None,
            None,
        )
        .unwrap();
        session.commit(ops).unwrap();
        assert!(session
            .document()
            .asset_instance(id)
            .unwrap()
            .is_parametric());

        // No-op update must emit zero operations so undo/redo stack stays untouched.
        let noop_ops = update_parametric(session.document(), id, spec.clone(), None).unwrap();
        assert!(noop_ops.is_empty());

        // Customize width & doors.
        let mut updated_spec = spec.clone();
        let domowik_format::ParametricKind::Wardrobe(ref mut w) = updated_spec.kind else {
            panic!("expected wardrobe");
        };
        w.width_mm = 2200.0;
        w.bottom_drawers = 2;
        let upd_ops =
            update_parametric(session.document(), id, updated_spec.clone(), None).unwrap();
        session.commit(upd_ops).unwrap();
        assert_eq!(
            session
                .document()
                .asset_instance(id)
                .unwrap()
                .parametric()
                .unwrap()
                .dimensions_mm(),
            [2200.0, 600.0, 2100.0]
        );

        // Replace parametric wardrobe with an imported GLB (fit proportionally).
        let digest = AssetDigest::new(format!("sha256:{}", "a".repeat(64))).unwrap();
        let rep_ops = replace_asset_source(
            session.document(),
            id,
            None,
            ReplaceSourceTarget::Model {
                digest: digest.clone(),
                model_dimensions_mm: [1750.0, 580.0, 2050.0],
                sizing: ReplaceSizingMode::UseModelSize,
                rotation_delta_deg: 90.0,
                display_name: Some("PAX Custom".into()),
            },
        )
        .unwrap();
        session.commit(rep_ops).unwrap();
        let after = session.document().asset_instance(id).unwrap();
        assert_eq!(after.model_digest(), Some(digest.as_str()));
        assert_eq!(after.transform.rotation_deg, 90.0);
        assert_eq!(after.display_name.as_deref(), Some("PAX Custom"));

        // Undo restores the parametric wardrobe cleanly!
        session.undo().unwrap();
        let undone = session.document().asset_instance(id).unwrap();
        assert_eq!(undone.parametric(), Some(&updated_spec));
        assert_eq!(undone.transform.rotation_deg, 0.0);
        assert_eq!(undone.display_name.as_deref(), Some("Bedroom Wardrobe"));

        // Redo restores the imported model cleanly!
        session.redo().unwrap();
        let redone = session.document().asset_instance(id).unwrap();
        assert_eq!(redone.model_digest(), Some(digest.as_str()));
    }

    #[test]
    fn edge_resize_anchors_opposite_edge_under_rotation_and_keeps_wall_back_flush() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall_id = Uuid::now_v7();
        doc.walls.push(domowik_format::Wall {
            id: wall_id,
            level_id,
            start_mm: [0.0, 0.0],
            end_mm: [4000.0, 0.0],
            thickness_mm: 200.0,
            height_mm: 2700.0,
            style_refs: Default::default(),
            unknown: Default::default(),
        });
        let mut session =
            Session::open_snapshot(Uuid::now_v7(), doc, &Default::default(), &[], vec![]).unwrap();

        let spec = ParametricAsset::from_archetype("wardrobe", Some("double")).unwrap();
        let (free_id, ops) = place_parametric(
            session.document(),
            level_id,
            spec.clone(),
            [2000.0, 2000.0],
            90.0,
            Some("Rotated Wardrobe".into()),
            None,
            None,
        )
        .unwrap();
        session.commit(ops).unwrap();

        // At 90 deg, local +X points along +Y. Drag Right edge to y=3000 -> width 1200 -> 1600,
        // left edge stays anchored at y=1400, center shifts to y=2200.
        let res = compute_parametric_edge_resize(
            session.document(),
            free_id,
            ResizeEdge::Right,
            [2000.0, 3000.0],
            Some(10.0),
        )
        .unwrap();
        assert!((res.dimensions_mm[0] - 1600.0).abs() < 1e-6);
        assert!((res.translation_mm[0] - 2000.0).abs() < 1e-6);
        assert!((res.translation_mm[1] - 2200.0).abs() < 1e-6);

        let resize_ops = resize_parametric_edge(
            session.document(),
            free_id,
            ResizeEdge::Right,
            [2000.0, 3000.0],
            Some(10.0),
        )
        .unwrap();
        session.commit(resize_ops).unwrap();
        assert_eq!(
            session
                .document()
                .asset_instance(free_id)
                .unwrap()
                .parametric()
                .unwrap()
                .dimensions_mm()[0],
            1600.0
        );
        session.undo().unwrap();
        let undone = session.document().asset_instance(free_id).unwrap();
        assert_eq!(undone.parametric().unwrap().dimensions_mm()[0], 1200.0);
        assert!((undone.transform.translation_mm[1] - 2000.0).abs() < 1e-6);

        // Wall-attached wardrobe on Side::Left of wall y=0 (wall face at y=100, front at y=700).
        let wall_att = AssetAttachment::Wall {
            host_wall_id: wall_id,
            side: Side::Left,
            u: 0.5,
            elevation_mm: 0.0,
            inset_mm: 0.0,
        };
        let (wall_wardrobe_id, wops) = place_parametric(
            session.document(),
            level_id,
            spec,
            [2000.0, 400.0],
            0.0,
            Some("Wall Wardrobe".into()),
            Some(wall_att),
            None,
        )
        .unwrap();
        session.commit(wops).unwrap();

        assert!(compute_parametric_edge_resize(
            session.document(),
            wall_wardrobe_id,
            ResizeEdge::Back,
            [2000.0, 50.0],
            Some(10.0),
        )
        .is_err());

        let wall_front = compute_parametric_edge_resize(
            session.document(),
            wall_wardrobe_id,
            ResizeEdge::Front,
            [2000.0, 900.0],
            Some(10.0),
        )
        .unwrap();
        assert!((wall_front.dimensions_mm[1] - 800.0).abs() < 1e-6);
        assert!((wall_front.translation_mm[1] - 500.0).abs() < 1e-6);
        assert!((wall_front.corners_mm[0][1] - 100.0).abs() < 1e-6);
        assert!((wall_front.corners_mm[1][1] - 100.0).abs() < 1e-6);

        // Wall-end clamping keeps the opposite edge anchored rather than drifting!
        let near_start_att = AssetAttachment::Wall {
            host_wall_id: wall_id,
            side: Side::Left,
            u: 100.0 / 4000.0,
            elevation_mm: 0.0,
            inset_mm: 0.0,
        };
        let (near_start_id, ns_ops) = place_parametric(
            session.document(),
            level_id,
            ParametricAsset::from_archetype("wardrobe", Some("double")).unwrap(),
            [100.0, 400.0],
            0.0,
            None,
            Some(near_start_att),
            None,
        )
        .unwrap();
        session.commit(ns_ops).unwrap();
        // Fixed Right edge starts at x = 100 + 600 = 700. Dragging Left past wall start clamps width to 1400 (u=0)
        // so Right edge remains anchored at x = 700!
        let clamped_left = compute_parametric_edge_resize(
            session.document(),
            near_start_id,
            ResizeEdge::Left,
            [-900.0, 400.0],
            Some(10.0),
        )
        .unwrap();
        assert!(clamped_left.clamped);
        assert!((clamped_left.dimensions_mm[0] - 1400.0).abs() < 1e-6);
        assert!((clamped_left.translation_mm[0] - 0.0).abs() < 1e-6);
        assert!((clamped_left.corners_mm[1][0] - 700.0).abs() < 1e-6);
    }
}
