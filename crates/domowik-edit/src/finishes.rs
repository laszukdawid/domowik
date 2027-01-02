//! Pure edit builders for native floor finish zones (`RoomRecord`) and wall
//! finish regions (`Wall`), plus authoritative wall-mutation preservation
//! helpers (reversal, splitting, shortening).
//!
//! No I/O, no UI state, no hidden cascades: every effect is returned as
//! ordinary `Operation` entries committed in one atomic, undoable batch.

use crate::set_field;
use domowik_document::operation::Operation;
use domowik_format::finishes::{
    floor_finish_zones_overlap, room_floor_finish_zones, wall_finish_regions,
    wall_finish_regions_overlap, FloorFinishZone, WallFinishRegion, WallSide,
    FLOOR_FINISH_ZONES_FIELD, WALL_FINISH_REGIONS_FIELD,
};
use domowik_format::{Document, Wall};
use serde_json::{json, Value};
use uuid::Uuid;

fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

fn flip_side(side: WallSide) -> WallSide {
    match side {
        WallSide::Left => WallSide::Right,
        WallSide::Right => WallSide::Left,
    }
}

// ------------------------------------------------------ Floor finish zones

/// Adds a non-overlapping [`FloorFinishZone`] to `room_id`.
///
/// Validates simple polygon geometry, finish spec, ID uniqueness, and
/// non-overlap with existing zones on the same room. Preserves authored
/// coordinates independently of current room enclosure/topology so zones
/// survive temporary wall edits cleanly.
pub fn add_floor_finish_zone(
    doc: &Document,
    room_id: Uuid,
    zone: FloorFinishZone,
) -> Result<Vec<Operation>, String> {
    let room = doc
        .room_record(room_id)
        .ok_or_else(|| format!("unknown room record {room_id}"))?;
    let canonical = zone.canonicalized()?;
    let mut zones = room_floor_finish_zones(room)?;
    if zones.iter().any(|z| z.id == canonical.id) {
        return Err(format!(
            "room {} already has floor finish zone {}",
            room_id, canonical.id
        ));
    }
    if let Some(conflict) = zones
        .iter()
        .find(|existing| floor_finish_zones_overlap(&existing.vertices_mm, &canonical.vertices_mm))
    {
        return Err(format!(
            "floor finish zone {} overlaps existing zone {}",
            canonical.id, conflict.id
        ));
    }
    zones.push(canonical);
    Ok(vec![set_field(
        room_id,
        FLOOR_FINISH_ZONES_FIELD,
        json!(zones),
    )])
}

/// Replaces an existing [`FloorFinishZone`] (matched by `zone.id`) on `room_id`.
///
/// Returns an empty vector when the canonicalized zone is identical to what is
/// already stored. Rejects overlaps with any other zone on the same room.
pub fn update_floor_finish_zone(
    doc: &Document,
    room_id: Uuid,
    zone: FloorFinishZone,
) -> Result<Vec<Operation>, String> {
    let room = doc
        .room_record(room_id)
        .ok_or_else(|| format!("unknown room record {room_id}"))?;
    let canonical = zone.canonicalized()?;
    let mut zones = room_floor_finish_zones(room)?;
    let Some(idx) = zones.iter().position(|z| z.id == canonical.id) else {
        return Err(format!(
            "room {} has no floor finish zone {}",
            room_id, canonical.id
        ));
    };
    if zones[idx] == canonical {
        return Ok(Vec::new());
    }
    if let Some(conflict) = zones.iter().enumerate().find(|(i, existing)| {
        *i != idx && floor_finish_zones_overlap(&existing.vertices_mm, &canonical.vertices_mm)
    }) {
        return Err(format!(
            "floor finish zone {} overlaps existing zone {}",
            canonical.id, conflict.1.id
        ));
    }
    zones[idx] = canonical;
    Ok(vec![set_field(
        room_id,
        FLOOR_FINISH_ZONES_FIELD,
        json!(zones),
    )])
}

/// Removes [`FloorFinishZone`] `zone_id` from `room_id`.
///
/// Clears the `floorFinishZones` field (`null`) when the last zone is removed.
pub fn remove_floor_finish_zone(
    doc: &Document,
    room_id: Uuid,
    zone_id: Uuid,
) -> Result<Vec<Operation>, String> {
    let room = doc
        .room_record(room_id)
        .ok_or_else(|| format!("unknown room record {room_id}"))?;
    let mut zones = room_floor_finish_zones(room)?;
    let Some(idx) = zones.iter().position(|z| z.id == zone_id) else {
        return Err(format!(
            "room {} has no floor finish zone {zone_id}",
            room_id
        ));
    };
    zones.remove(idx);
    let value = if zones.is_empty() {
        Value::Null
    } else {
        json!(zones)
    };
    Ok(vec![set_field(room_id, FLOOR_FINISH_ZONES_FIELD, value)])
}

// ------------------------------------------------------ Wall finish regions

/// Adds a [`WallFinishRegion`] to one oriented face of `wall_id`.
///
/// Validates host length/height bounds, finish spec, ID uniqueness, and
/// non-overlap on the same wall face. Opposite faces (`Left` vs `Right`) remain
/// completely independent.
pub fn add_wall_finish_region(
    doc: &Document,
    wall_id: Uuid,
    region: WallFinishRegion,
) -> Result<Vec<Operation>, String> {
    let wall = doc
        .wall(wall_id)
        .ok_or_else(|| format!("unknown wall {wall_id}"))?;
    let canonical = region.canonicalized_for_wall(wall.length_mm(), wall.height_mm)?;
    let mut regions = wall_finish_regions(wall)?;
    if regions.iter().any(|r| r.id == canonical.id) {
        return Err(format!(
            "wall {} already has wall finish region {}",
            wall_id, canonical.id
        ));
    }
    if let Some(conflict) = regions
        .iter()
        .find(|existing| wall_finish_regions_overlap(existing, &canonical))
    {
        return Err(format!(
            "wall finish region {} overlaps existing region {} on {:?} face",
            canonical.id, conflict.id, canonical.side
        ));
    }
    regions.push(canonical);
    Ok(vec![set_field(
        wall_id,
        WALL_FINISH_REGIONS_FIELD,
        json!(regions),
    )])
}

/// Replaces an existing [`WallFinishRegion`] (matched by `region.id`) on `wall_id`.
///
/// Returns an empty vector when unchanged. Rejects overlaps with any other
/// region on the same face.
pub fn update_wall_finish_region(
    doc: &Document,
    wall_id: Uuid,
    region: WallFinishRegion,
) -> Result<Vec<Operation>, String> {
    let wall = doc
        .wall(wall_id)
        .ok_or_else(|| format!("unknown wall {wall_id}"))?;
    let canonical = region.canonicalized_for_wall(wall.length_mm(), wall.height_mm)?;
    let mut regions = wall_finish_regions(wall)?;
    let Some(idx) = regions.iter().position(|r| r.id == canonical.id) else {
        return Err(format!(
            "wall {} has no wall finish region {}",
            wall_id, canonical.id
        ));
    };
    if regions[idx] == canonical {
        return Ok(Vec::new());
    }
    if let Some(conflict) = regions
        .iter()
        .enumerate()
        .find(|(i, existing)| *i != idx && wall_finish_regions_overlap(existing, &canonical))
    {
        return Err(format!(
            "wall finish region {} overlaps existing region {} on {:?} face",
            canonical.id, conflict.1.id, canonical.side
        ));
    }
    regions[idx] = canonical;
    Ok(vec![set_field(
        wall_id,
        WALL_FINISH_REGIONS_FIELD,
        json!(regions),
    )])
}

/// Removes [`WallFinishRegion`] `region_id` from `wall_id`.
///
/// Clears the `wallFinishRegions` field (`null`) when the last region is removed.
pub fn remove_wall_finish_region(
    doc: &Document,
    wall_id: Uuid,
    region_id: Uuid,
) -> Result<Vec<Operation>, String> {
    let wall = doc
        .wall(wall_id)
        .ok_or_else(|| format!("unknown wall {wall_id}"))?;
    let mut regions = wall_finish_regions(wall)?;
    let Some(idx) = regions.iter().position(|r| r.id == region_id) else {
        return Err(format!(
            "wall {} has no wall finish region {region_id}",
            wall_id
        ));
    };
    regions.remove(idx);
    let value = if regions.is_empty() {
        Value::Null
    } else {
        json!(regions)
    };
    Ok(vec![set_field(wall_id, WALL_FINISH_REGIONS_FIELD, value)])
}

// ------------------------------------------------ Wall mutation preservation

/// Remaps every [`WallFinishRegion`] on `wall` across wall reversal
/// (`startMm <-> endMm`): flips `side` (`Left <-> Right`) and maps
/// `[start_mm, end_mm] -> [len - end_mm, len - start_mm]` so every region stays
/// on the exact same physical face and world interval.
pub(crate) fn reverse_wall_finish_regions(wall: &Wall) -> Option<Operation> {
    if !wall.unknown.contains_key(WALL_FINISH_REGIONS_FIELD) {
        return None;
    }
    let regions = wall_finish_regions(wall).ok()?;
    if regions.is_empty() {
        return None;
    }
    let len = wall.length_mm();
    if !len.is_finite() || len <= 0.0 {
        return None;
    }
    let remapped: Vec<WallFinishRegion> = regions
        .into_iter()
        .map(|mut r| {
            let new_start = normalize_zero((len - r.end_mm).clamp(0.0, len));
            let new_end = normalize_zero((len - r.start_mm).clamp(0.0, len));
            r.side = flip_side(r.side);
            r.start_mm = new_start;
            r.end_mm = new_end;
            r
        })
        .collect();
    Some(set_field(
        wall.id,
        WALL_FINISH_REGIONS_FIELD,
        json!(remapped),
    ))
}

/// Partitions `wall`'s finish regions across split child segments
/// `(child_id, parent_span_start_mm, parent_span_end_mm, child_length_mm)`.
///
/// Discards zero-length fragments cleanly. The first surviving fragment of a
/// region retains its original `id`; subsequent split fragments receive fresh
/// UUIDv7 identifiers.
pub(crate) fn split_wall_finish_regions(
    wall: &Wall,
    children: &[(Uuid, f64, f64, f64)],
) -> Option<Vec<(Uuid, Vec<WallFinishRegion>)>> {
    if !wall.unknown.contains_key(WALL_FINISH_REGIONS_FIELD) {
        return None;
    }
    let regions = wall_finish_regions(wall).ok()?;
    let mut per_child: Vec<(Uuid, Vec<WallFinishRegion>)> = children
        .iter()
        .map(|&(id, _, _, _)| (id, Vec::new()))
        .collect();

    for region in regions {
        let mut kept_original_id = false;
        for (idx, &(_, seg_start, seg_end, child_len)) in children.iter().enumerate() {
            let span = seg_end - seg_start;
            if !span.is_finite() || span <= 0.0 || !child_len.is_finite() || child_len <= 0.0 {
                continue;
            }
            let lo = region.start_mm.max(seg_start);
            let hi = region.end_mm.min(seg_end);
            if hi <= lo {
                continue;
            }
            let (raw_start, raw_end) = if span == child_len {
                (lo - seg_start, hi - seg_start)
            } else {
                (
                    (lo - seg_start) / span * child_len,
                    (hi - seg_start) / span * child_len,
                )
            };
            let new_start = normalize_zero(raw_start.clamp(0.0, child_len));
            let new_end = normalize_zero(raw_end.clamp(0.0, child_len));
            if new_end <= new_start {
                continue;
            }
            let mut piece = region.clone();
            if kept_original_id {
                piece.id = Uuid::now_v7();
            } else {
                kept_original_id = true;
            }
            piece.start_mm = new_start;
            piece.end_mm = new_end;
            per_child[idx].1.push(piece);
        }
    }

    Some(per_child)
}

/// Clips `wall`'s finish regions to `[0, new_length_mm] × [0, new_height_mm]`,
/// dropping any region completely outside the shortened extent. Returns `None`
/// when no region changes.
pub(crate) fn clip_wall_finish_regions_for_resize(
    wall: &Wall,
    new_length_mm: f64,
    new_height_mm: f64,
) -> Option<Operation> {
    if !wall.unknown.contains_key(WALL_FINISH_REGIONS_FIELD) {
        return None;
    }
    let regions = wall_finish_regions(wall).ok()?;
    if !new_length_mm.is_finite()
        || new_length_mm <= 0.0
        || !new_height_mm.is_finite()
        || new_height_mm <= 0.0
    {
        return None;
    }
    let clipped: Vec<WallFinishRegion> = regions
        .iter()
        .filter_map(|r| {
            let start_mm = normalize_zero(r.start_mm.clamp(0.0, new_length_mm));
            let end_mm = normalize_zero(r.end_mm.clamp(0.0, new_length_mm));
            let bottom_mm = normalize_zero(r.bottom_mm.clamp(0.0, new_height_mm));
            let top_mm = normalize_zero(r.top_mm.clamp(0.0, new_height_mm));
            if end_mm <= start_mm || top_mm <= bottom_mm {
                return None;
            }
            let mut out = r.clone();
            out.start_mm = start_mm;
            out.end_mm = end_mm;
            out.bottom_mm = bottom_mm;
            out.top_mm = top_mm;
            Some(out)
        })
        .collect();
    if clipped == regions {
        return None;
    }
    let value = if clipped.is_empty() {
        Value::Null
    } else {
        json!(clipped)
    };
    Some(set_field(wall.id, WALL_FINISH_REGIONS_FIELD, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{reverse_wall_operations, set_wall_operations, split_operations};
    use domowik_document::session::Session;
    use domowik_format::finishes::{
        partition_room_floor_finishes, wall_finish_region_rectangles_on_wall, FinishPolygon,
        SurfaceFinishPattern, SurfaceFinishSpec,
    };
    use domowik_format::{JoinMember, Opening, Point, Role, RoomRecord, WallJoin};
    use domowik_geometry::rooms::project_level;

    fn mosaic_backsplash_spec() -> SurfaceFinishSpec {
        SurfaceFinishSpec {
            pattern: SurfaceFinishPattern::MosaicLinear,
            base_color: "#D9CFC1".into(),
            module_mm: Some([25.0, 100.0]),
            grout_mm: Some(2.0),
            grout_color: Some("#8C867C".into()),
            rotation_deg: 0.0,
            roughness: Some(0.35),
            seed: 11,
            palette: vec!["#C7BCA9".into(), "#E5DDD1".into()],
        }
    }

    fn open_session(doc: Document) -> Session {
        Session::open_snapshot(
            Uuid::now_v7(),
            doc,
            &std::collections::BTreeMap::new(),
            &[],
            vec![],
        )
        .unwrap()
    }

    fn open_plan_30_62_m2_doc() -> (Document, Uuid, Uuid) {
        // Interior clear dimensions: 6124 mm × 5000 mm = 30.62 m².
        // With 200 mm thick walls, centre-line rectangle is 6324 mm × 5200 mm
        // from (-100, -100) to (6224, 5100) -> interior face is [0, 6124] × [0, 5000].
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let corners = [
            Point::new(-100.0, -100.0),
            Point::new(6224.0, -100.0),
            Point::new(6224.0, 5100.0),
            Point::new(-100.0, 5100.0),
        ];
        let mut wids = Vec::new();
        for i in 0..4 {
            let w = Wall::new(level_id, corners[i], corners[(i + 1) % 4], 200.0, 2600.0);
            wids.push(w.id);
            doc.walls.push(w);
        }
        for i in 0..4 {
            doc.joins.push(WallJoin::new(vec![
                JoinMember::new(wids[i], Role::End),
                JoinMember::new(wids[(i + 1) % 4], Role::Start),
            ]));
        }
        let mut room = RoomRecord::new(Uuid::now_v7(), level_id, Point::new(3000.0, 2500.0));
        room.name = Some("Kitchen & Dining".into());
        room.floor_style_ref = Some("wood-walnut".into());
        let room_id = room.id;
        doc.room_records.push(room);
        (doc, level_id, room_id)
    }

    #[test]
    fn open_plan_floor_finish_zone_preserves_single_room_area_and_supports_crud_undo() {
        let (doc, level_id, room_id) = open_plan_30_62_m2_doc();
        let mut session = open_session(doc);

        let before_rooms = project_level(session.document(), level_id);
        assert_eq!(before_rooms.faces.len(), 1);
        assert!((before_rooms.faces[0].area_mm2() - 30_620_000.0).abs() < 1.0);

        let tile_spec = SurfaceFinishSpec::from_preset("tile-light").unwrap();
        let zone = FloorFinishZone::new(
            vec![[0.0, 0.0], [2400.0, 0.0], [2400.0, 3200.0], [0.0, 3200.0]],
            tile_spec.clone(),
        );
        let zone_id = zone.id;

        // Add zone
        let ops = add_floor_finish_zone(session.document(), room_id, zone.clone()).unwrap();
        session.commit(ops).unwrap();

        // Single room count and exact 30.62 m² area unchanged!
        let after_rooms = project_level(session.document(), level_id);
        assert_eq!(after_rooms.faces.len(), 1);
        assert!((after_rooms.faces[0].area_mm2() - 30_620_000.0).abs() < 1.0);

        // Partition clips cleanly with zero overlap.
        let room_poly = FinishPolygon {
            outer: after_rooms.faces[0]
                .outer
                .iter()
                .map(|p| [p.x, p.y])
                .collect(),
            holes: after_rooms.faces[0]
                .holes
                .iter()
                .map(|h| h.iter().map(|p| [p.x, p.y]).collect())
                .collect(),
        };
        let stored_zones =
            room_floor_finish_zones(session.document().room_record(room_id).unwrap()).unwrap();
        let parts = partition_room_floor_finishes(&room_poly, &[], &stored_zones);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].zone_id, Some(zone_id));
        assert!((parts[0].area_mm2() - 7_680_000.0).abs() < 1.0);
        assert!((parts[1].area_mm2() - 22_940_000.0).abs() < 1.0);

        // Reject overlapping second zone
        let overlapping = FloorFinishZone::new(
            vec![
                [2000.0, 0.0],
                [4000.0, 0.0],
                [4000.0, 2000.0],
                [2000.0, 2000.0],
            ],
            tile_spec.clone(),
        );
        assert!(add_floor_finish_zone(session.document(), room_id, overlapping).is_err());

        // Update zone
        let mut updated = zone.clone();
        updated.finish = SurfaceFinishSpec::from_preset("tile-slate").unwrap();
        let upd_ops = update_floor_finish_zone(session.document(), room_id, updated).unwrap();
        session.commit(upd_ops).unwrap();
        assert_eq!(
            room_floor_finish_zones(session.document().room_record(room_id).unwrap()).unwrap()[0]
                .finish
                .base_color,
            "#60666E"
        );

        // Remove zone -> field cleared cleanly -> undo restores!
        let rem_ops = remove_floor_finish_zone(session.document(), room_id, zone_id).unwrap();
        session.commit(rem_ops).unwrap();
        assert!(!session
            .document()
            .room_record(room_id)
            .unwrap()
            .unknown
            .contains_key(FLOOR_FINISH_ZONES_FIELD));

        session.undo().unwrap();
        assert_eq!(
            room_floor_finish_zones(session.document().room_record(room_id).unwrap())
                .unwrap()
                .len(),
            1
        );
        session.undo().unwrap();
        assert_eq!(
            room_floor_finish_zones(session.document().room_record(room_id).unwrap()).unwrap()[0]
                .finish
                .base_color,
            "#DCD8CE"
        );
        session.undo().unwrap();
        assert!(
            room_floor_finish_zones(session.document().room_record(room_id).unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn wall_backsplash_survives_reversal_split_shortening_and_undo() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(3500.0, 0.0),
            200.0,
            2600.0,
        );
        let wall_id = wall.id;
        let win = Opening::window(wall_id, 2100.0 / 3500.0, 800.0, 1100.0, 1100.0, 200.0);
        doc.walls.push(wall);
        doc.openings.push(win);
        let mut session = open_session(doc);

        let backsplash = WallFinishRegion::new(
            WallSide::Left,
            300.0,
            2850.0,
            915.0,
            1450.0,
            mosaic_backsplash_spec(),
        );
        let backsplash_id = backsplash.id;
        let ops = add_wall_finish_region(session.document(), wall_id, backsplash.clone()).unwrap();
        session.commit(ops).unwrap();

        // Opposite face on same shared partition wall is completely independent.
        let right_panel = WallFinishRegion::new(
            WallSide::Right,
            300.0,
            2850.0,
            0.0,
            2600.0,
            SurfaceFinishSpec::solid("#E8E4DC"),
        );
        let ops = add_wall_finish_region(session.document(), wall_id, right_panel.clone()).unwrap();
        session.commit(ops).unwrap();
        assert_eq!(
            wall_finish_regions(session.document().wall(wall_id).unwrap())
                .unwrap()
                .len(),
            2
        );

        // Verify window opening subtraction before mutations.
        let wall_ref = session.document().wall(wall_id).unwrap();
        let rects_before = wall_finish_region_rectangles_on_wall(
            &wall_finish_regions(wall_ref).unwrap()[0],
            wall_ref,
            &session.document().openings,
        );
        let area_before: f64 = rects_before.iter().map(|r| r.area_mm2()).sum();
        assert!((area_before - ((2850.0 - 300.0) * 535.0 - 800.0 * 350.0)).abs() < 1e-6);

        // 1. WALL REVERSAL: flips side Left <-> Right and remaps [300, 2850] -> [650, 3200].
        let rev_edit = reverse_wall_operations(session.document(), wall_id);
        session.commit(rev_edit.operations).unwrap();
        let reversed_regions =
            wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap();
        let rev_bs = reversed_regions
            .iter()
            .find(|r| r.id == backsplash_id)
            .unwrap();
        assert_eq!(rev_bs.side, WallSide::Right);
        assert!((rev_bs.start_mm - 650.0).abs() < 1e-6);
        assert!((rev_bs.end_mm - 3200.0).abs() < 1e-6);
        let rev_right = reversed_regions
            .iter()
            .find(|r| r.id == right_panel.id)
            .unwrap();
        assert_eq!(rev_right.side, WallSide::Left);
        // Undo reversal -> exact restoration.
        session.undo().unwrap();
        let restored = wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap();
        assert_eq!(restored[0].side, WallSide::Left);
        assert_eq!(restored[0].start_mm, 300.0);
        assert_eq!(restored[0].end_mm, 2850.0);

        // 2. WALL SPLITTING at x=1200 (clear of window [1700, 2500]):
        //    Child 0 [0, 1200] gets backsplash [300, 1200] (world [300, 1200]).
        //    Child 1 [1200, 3500] gets backsplash [0, 1650] (world [1200, 2850]).
        let split_ops =
            split_operations(session.document(), wall_id, &[Point::new(1200.0, 0.0)]).unwrap();
        session.commit(split_ops).unwrap();
        assert!(session.document().validate().is_empty());
        assert_eq!(session.document().walls.len(), 2);

        let w0 = session.document().wall(wall_id).unwrap();
        let w1 = session
            .document()
            .walls
            .iter()
            .find(|w| w.id != wall_id)
            .unwrap();
        let r0 = wall_finish_regions(w0).unwrap();
        let r1 = wall_finish_regions(w1).unwrap();
        let bs0 = r0.iter().find(|r| r.side == WallSide::Left).unwrap();
        let bs1 = r1.iter().find(|r| r.side == WallSide::Left).unwrap();
        assert_eq!(bs0.id, backsplash_id);
        assert_ne!(bs1.id, backsplash_id);
        assert!((bs0.start_mm - 300.0).abs() < 1e-6);
        assert!((bs0.end_mm - 1200.0).abs() < 1e-6);
        assert!((bs1.start_mm - 0.0).abs() < 1e-6);
        assert!((bs1.end_mm - 1650.0).abs() < 1e-6);
        // Exact world span conserved: (1200 - 300) + (1650 - 0) == 2850 - 300 == 2550 mm.
        assert!(((bs0.end_mm - bs0.start_mm) + (bs1.end_mm - bs1.start_mm) - 2550.0).abs() < 1e-6);

        // Single undo restores pre-split single wall + exact backsplash!
        session.undo().unwrap();
        assert_eq!(session.document().walls.len(), 1);
        let after_split_undo =
            wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap();
        assert_eq!(after_split_undo[0].start_mm, 300.0);
        assert_eq!(after_split_undo[0].end_mm, 2850.0);

        // 3. WALL SHORTENING: remove window first so we can shorten freely to 1500 mm, then to 200 mm.
        let win_id = session.document().openings[0].id;
        session.commit(vec![Operation::delete(win_id)]).unwrap();

        let shorten = set_wall_operations(
            session.document(),
            wall_id,
            None,
            Some(Point::new(1500.0, 0.0)),
            None,
            None,
        )
        .unwrap();
        session.commit(shorten.operations).unwrap();
        assert!(session.document().validate().is_empty());
        let clipped = wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap();
        assert_eq!(clipped.len(), 2);
        assert!((clipped[0].start_mm - 300.0).abs() < 1e-6);
        assert!((clipped[0].end_mm - 1500.0).abs() < 1e-6);

        // Shorten further to 200 mm -> regions [300, 1500] are completely outside -> removed!
        let shorten_more = set_wall_operations(
            session.document(),
            wall_id,
            None,
            Some(Point::new(200.0, 0.0)),
            None,
            None,
        )
        .unwrap();
        session.commit(shorten_more.operations).unwrap();
        assert!(session.document().validate().is_empty());
        assert!(
            wall_finish_regions(session.document().wall(wall_id).unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(!session
            .document()
            .wall(wall_id)
            .unwrap()
            .unknown
            .contains_key(WALL_FINISH_REGIONS_FIELD));

        // Undo twice -> restores exact original [300, 2850] extents!
        session.undo().unwrap();
        assert_eq!(
            wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap()[0].end_mm,
            1500.0
        );
        session.undo().unwrap();
        let exact_orig = wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap();
        assert_eq!(exact_orig[0].start_mm, 300.0);
        assert_eq!(exact_orig[0].end_mm, 2850.0);
    }

    #[test]
    fn wall_split_at_region_boundary_discards_zero_length_fragments() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(4000.0, 0.0),
            120.0,
            2500.0,
        );
        let wall_id = wall.id;
        doc.walls.push(wall);
        let mut session = open_session(doc);

        let region = WallFinishRegion::new(
            WallSide::Left,
            0.0,
            1500.0,
            900.0,
            1500.0,
            mosaic_backsplash_spec(),
        );
        let ops = add_wall_finish_region(session.document(), wall_id, region).unwrap();
        session.commit(ops).unwrap();

        // Split right at x=1500: first child keeps [0, 1500], second child has no regions!
        let split_ops =
            split_operations(session.document(), wall_id, &[Point::new(1500.0, 0.0)]).unwrap();
        session.commit(split_ops).unwrap();
        assert!(session.document().validate().is_empty());

        let w0 = session.document().wall(wall_id).unwrap();
        let w1 = session
            .document()
            .walls
            .iter()
            .find(|w| w.id != wall_id)
            .unwrap();
        assert_eq!(wall_finish_regions(w0).unwrap().len(), 1);
        assert!(wall_finish_regions(w1).unwrap().is_empty());
        assert!(!w1.unknown.contains_key(WALL_FINISH_REGIONS_FIELD));
    }

    #[test]
    fn floor_finish_zone_preserves_authored_coords_across_temporary_room_topology_changes() {
        use crate::{add_wall_operations, remove_wall_operations};
        use domowik_geometry::rooms::RoomStatus;

        let (doc, level_id, room_id) = open_plan_30_62_m2_doc();
        let east_wall = doc.walls[1].clone();
        let mut session = open_session(doc);

        let authored_verts = vec![[0.0, 0.0], [2500.0, 0.0], [2500.0, 3000.0], [0.0, 3000.0]];
        let zone = FloorFinishZone::new(
            authored_verts.clone(),
            SurfaceFinishSpec::from_preset("tile-light").unwrap(),
        );
        let ops = add_floor_finish_zone(session.document(), room_id, zone).unwrap();
        session.commit(ops).unwrap();

        // Break room enclosure by deleting the east wall -> room is temporarily exterior,
        // yet the authored floor finish zone stays completely intact and valid.
        let rm = remove_wall_operations(session.document(), east_wall.id);
        session.commit(rm.operations).unwrap();
        assert!(session.document().validate().is_empty());
        let proj_open = project_level(session.document(), level_id);
        assert_eq!(
            proj_open.record(room_id).unwrap().status,
            RoomStatus::SeedInExterior
        );
        assert_eq!(
            room_floor_finish_zones(session.document().room_record(room_id).unwrap()).unwrap()[0]
                .vertices_mm,
            authored_verts
        );

        // Restore the east wall (closing the room again) -> zone coords still identical!
        let restored_wall = Wall::new(
            level_id,
            east_wall.start(),
            east_wall.end(),
            east_wall.thickness_mm,
            east_wall.height_mm,
        );
        let add = add_wall_operations(session.document(), level_id, restored_wall).unwrap();
        session.commit(add.operations).unwrap();
        let proj_closed = project_level(session.document(), level_id);
        assert_eq!(
            proj_closed.record(room_id).unwrap().status,
            RoomStatus::Associated
        );
        assert_eq!(
            room_floor_finish_zones(session.document().room_record(room_id).unwrap()).unwrap()[0]
                .vertices_mm,
            authored_verts
        );
    }

    #[test]
    fn wall_height_reduction_clips_wall_finish_region_and_undo_restores() {
        let mut doc = Document::with_ground_floor();
        let level_id = doc.levels[0].id;
        let wall = Wall::new(
            level_id,
            Point::new(0.0, 0.0),
            Point::new(3000.0, 0.0),
            120.0,
            2600.0,
        );
        let wall_id = wall.id;
        doc.walls.push(wall);
        let mut session = open_session(doc);

        let region = WallFinishRegion::new(
            WallSide::Left,
            200.0,
            2600.0,
            900.0,
            2400.0,
            mosaic_backsplash_spec(),
        );
        let ops = add_wall_finish_region(session.document(), wall_id, region).unwrap();
        session.commit(ops).unwrap();

        let lower =
            set_wall_operations(session.document(), wall_id, None, None, None, Some(1800.0))
                .unwrap();
        session.commit(lower.operations).unwrap();
        assert!(session.document().validate().is_empty());
        let clipped = wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap();
        assert_eq!(clipped[0].bottom_mm, 900.0);
        assert_eq!(clipped[0].top_mm, 1800.0);

        session.undo().unwrap();
        let restored = wall_finish_regions(session.document().wall(wall_id).unwrap()).unwrap();
        assert_eq!(restored[0].top_mm, 2400.0);
    }
}
