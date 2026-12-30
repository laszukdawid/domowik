//! Procedural storage furniture generators (wardrobes, cabinets, dressers, shelving).
//!
//! All dimensions are overall exterior extents in metres (`width × depth × height`):
//! `X ∈ [-w/2, w/2]`, `Y ∈ [0, h]`, `Z ∈ [-d/2, d/2]`, with the front face on `-Z`.

use super::primitives::{front_projection_m, handle_projection_m, MeshBuilder, PullPlacement};
use domowik_format::{
    BookcaseParams, CubeShelfParams, DetailLevel, DoorMechanism, DresserParams, NightstandParams,
    SideboardLayout, SideboardParams, WardrobeParams,
};

// Default architectural finishes (overridable non-destructively via `materialColors`).
const OAK: [f64; 4] = [0.66, 0.48, 0.32, 1.0];
const WALNUT: [f64; 4] = [0.44, 0.30, 0.19, 1.0];
const DOOR_LIGHT: [f64; 4] = [0.93, 0.91, 0.87, 1.0];
const DOOR_RECESS: [f64; 4] = [0.87, 0.85, 0.80, 1.0];
const DRAWER_LIGHT: [f64; 4] = [0.91, 0.89, 0.84, 1.0];
const SHELF_LIGHT: [f64; 4] = [0.86, 0.82, 0.75, 1.0];
const METAL: [f64; 4] = [0.72, 0.74, 0.76, 1.0];
const TRACK_DARK: [f64; 4] = [0.24, 0.26, 0.28, 1.0];
const BOOK_COLORS: [[f64; 4]; 6] = [
    [0.24, 0.37, 0.50, 1.0],
    [0.64, 0.33, 0.25, 1.0],
    [0.32, 0.46, 0.35, 1.0],
    [0.28, 0.27, 0.26, 1.0],
    [0.72, 0.56, 0.34, 1.0],
    [0.52, 0.46, 0.42, 1.0],
];

/// Builds a parametric wardrobe (hinged or sliding doors, optional bottom drawers,
/// shaker/flat/louvered fronts, plinth/legs/floor base, progressive detail level).
pub fn build_wardrobe(p: &WardrobeParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Frame", OAK)?;
    let doors_mat = b.material("doors", "Doors", DOOR_LIGHT)?;
    let recess_mat = b.material("doors", "Doors", DOOR_RECESS)?;
    let drawers_mat = b.material("drawers", "Drawers", DRAWER_LIGHT)?;
    let top_mat = b.material("top", "Top / Crown", OAK)?;
    let base_mat = b.material("base", "Base / Legs", WALNUT)?;
    let handle_mat = b.material("handles", "Handles", METAL)?;
    let track_mat = b.material("handles", "Handles", TRACK_DARK)?;

    let handle_proj = handle_projection_m(p.handle_style);
    let front_relief = front_projection_m(p.front_style);
    let front_protrusion = handle_proj.max(front_relief);
    let front_slab_t = 0.018;
    let sliding_offset = if p.door_mechanism == DoorMechanism::Sliding {
        0.022
    } else {
        0.0
    };
    let front_reserve = front_protrusion + front_slab_t + sliding_offset;
    let body_d = (d - front_reserve).max(0.18);
    // Keep carcass flush with back (+d/2) and reserve front space so relief
    // trim and handles land at -d/2, honoring exact overall exterior depth.
    let body_cz = d * 0.5 - body_d * 0.5;
    let body_front_z = body_cz - body_d * 0.5;

    // 1. Base support (plinth / legs / flush floor)
    let base_h = b.add_cabinet_base(w, body_d, body_cz, p.base_style, p.detail, &base_mat)?;

    // 2. Top cap / crown molding
    let crown_h = match p.detail {
        DetailLevel::Simple => 0.022,
        DetailLevel::Standard => 0.028,
        DetailLevel::Detailed => 0.040,
    };
    let top_d = (d - front_protrusion).max(body_d);
    let top_cz = d * 0.5 - top_d * 0.5;
    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, h - crown_h * 0.5, top_cz, w, crown_h, top_d, &top_mat)?;
    } else {
        b.add_bevel_box(
            0.0,
            h - crown_h * 0.5,
            top_cz,
            w,
            crown_h,
            top_d,
            0.006,
            0.005,
            &top_mat,
        )?;
        if p.detail == DetailLevel::Detailed {
            // Subtle stepped cornice under-trim
            b.add_box(
                0.0,
                h - crown_h - 0.008,
                top_cz + 0.004,
                (w - 0.014).max(0.1),
                0.016,
                (top_d - 0.008).max(0.1),
                &frame_mat,
            )?;
        }
    }

    // 3. Main carcass box (recessed behind doors)
    let body_h = (h - base_h - crown_h).max(0.20);
    let body_cy = base_h + body_h * 0.5;
    let side_t = 0.022;
    let back_t = 0.014;
    // Left & right side panels extending toward front reveal
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - side_t * 0.5),
            body_cy,
            body_cz,
            side_t,
            body_h,
            body_d,
            &frame_mat,
        )?;
    }
    // Back panel + interior body core
    b.add_box(
        0.0,
        body_cy,
        d * 0.5 - back_t * 0.5,
        (w - 2.0 * side_t).max(0.05),
        body_h,
        back_t,
        &frame_mat,
    )?;
    // Bottom & top inner carcass decks
    b.add_box(
        0.0,
        base_h + 0.011,
        body_cz,
        (w - 2.0 * side_t).max(0.05),
        0.022,
        body_d,
        &frame_mat,
    )?;
    b.add_box(
        0.0,
        base_h + body_h - 0.011,
        body_cz,
        (w - 2.0 * side_t).max(0.05),
        0.022,
        body_d,
        &frame_mat,
    )?;

    // 4. Optional bottom drawers
    let gap = 0.006;
    let drawer_zone_h = if p.bottom_drawers > 0 {
        let row_h = (body_h * 0.15).clamp(0.15, 0.21);
        let total = (row_h * f64::from(p.bottom_drawers)).min(body_h * 0.45);
        let actual_row_h = total / f64::from(p.bottom_drawers);
        let cols: usize = if w >= 1.15 { 2 } else { 1 };
        let inner_w = w - 2.0 * gap;
        let col_w = (inner_w - gap * ((cols - 1) as f64)) / (cols as f64);
        let drawer_z = body_front_z - front_slab_t * 0.5;
        // Solid drawer box core behind fronts
        b.add_box(
            0.0,
            base_h + total * 0.5,
            body_cz,
            (w - 2.0 * side_t).max(0.05),
            total,
            body_d - 0.010,
            &frame_mat,
        )?;
        for row in 0..usize::from(p.bottom_drawers) {
            let ry = base_h + (row as f64 + 0.5) * actual_row_h;
            for col in 0..cols {
                let rx = -inner_w * 0.5 + col_w * 0.5 + (col as f64) * (col_w + gap);
                b.add_front_panel(
                    rx,
                    ry,
                    drawer_z,
                    (col_w - 0.004).max(0.06),
                    (actual_row_h - gap).max(0.06),
                    p.front_style,
                    p.handle_style,
                    PullPlacement::CenterHorizontal,
                    p.detail,
                    &drawers_mat,
                    &recess_mat,
                    &handle_mat,
                )?;
            }
        }
        // Horizontal divider rail above drawer bank
        b.add_box(
            0.0,
            base_h + total + 0.008,
            body_cz,
            (w - 2.0 * side_t).max(0.05),
            0.016,
            body_d,
            &frame_mat,
        )?;
        total + 0.016
    } else {
        0.0
    };

    // 5. Upper door bay(s)
    let door_y0 = base_h + drawer_zone_h + gap;
    let door_h = (h - crown_h - door_y0 - gap).max(0.18);
    let door_cy = door_y0 + door_h * 0.5;
    let doors = usize::from(p.resolved_doors());
    let inner_w = w - 2.0 * gap;

    // Interior recessed dark shadow backing so door gaps read crisply in 3D
    b.add_box(
        0.0,
        door_cy,
        body_front_z + 0.014,
        (w - 2.0 * side_t - 0.004).max(0.05),
        door_h - 0.004,
        0.012,
        &track_mat,
    )?;

    match p.door_mechanism {
        DoorMechanism::Hinged => {
            let door_w = (inner_w - gap * ((doors - 1) as f64)) / (doors as f64);
            let door_z = body_front_z - front_slab_t * 0.5;
            for i in 0..doors {
                let dx = -inner_w * 0.5 + door_w * 0.5 + (i as f64) * (door_w + gap);
                // Natural wardrobe handle pairing: left/right pairs meet at center seams
                let pull = if doors == 1 || i % 2 == 0 {
                    PullPlacement::RightEdge
                } else {
                    PullPlacement::LeftEdge
                };
                b.add_front_panel(
                    dx,
                    door_cy,
                    door_z,
                    (door_w - 0.002).max(0.08),
                    door_h,
                    p.front_style,
                    p.handle_style,
                    pull,
                    p.detail,
                    &doors_mat,
                    &recess_mat,
                    &handle_mat,
                )?;
                if p.detail == DetailLevel::Detailed && i + 1 < doors {
                    // Subtle vertical cabinet mullion behind the door reveal
                    let seam_x = dx + door_w * 0.5 + gap * 0.5;
                    b.add_box(
                        seam_x,
                        door_cy,
                        body_front_z + 0.025,
                        0.016,
                        door_h,
                        0.04,
                        &frame_mat,
                    )?;
                }
            }
        }
        DoorMechanism::Sliding => {
            // Top & bottom sliding tracks
            let track_z = body_front_z - sliding_offset * 0.5 - front_slab_t * 0.5;
            b.add_box(
                0.0,
                door_y0 - 0.004,
                track_z,
                inner_w,
                0.012,
                sliding_offset + front_slab_t,
                &track_mat,
            )?;
            b.add_box(
                0.0,
                door_y0 + door_h + 0.004,
                track_z,
                inner_w,
                0.012,
                sliding_offset + front_slab_t,
                &track_mat,
            )?;

            // Overlapping staggered sliding panels
            let overlap = 0.024;
            let panel_w = (inner_w + overlap * ((doors - 1) as f64)) / (doors as f64);
            let step_x = (inner_w - panel_w) / ((doors - 1).max(1) as f64);
            for i in 0..doors {
                let dx = -inner_w * 0.5 + panel_w * 0.5 + (i as f64) * step_x;
                let z = if i % 2 == 0 {
                    body_front_z - front_slab_t * 0.5 - sliding_offset
                } else {
                    body_front_z - front_slab_t * 0.5
                };
                let pull = if i == 0 {
                    PullPlacement::LeftEdge
                } else if i + 1 == doors {
                    PullPlacement::RightEdge
                } else {
                    PullPlacement::CenterVertical
                };
                b.add_front_panel(
                    dx,
                    door_cy,
                    z,
                    panel_w,
                    (door_h - 0.014).max(0.14),
                    p.front_style,
                    p.handle_style,
                    pull,
                    p.detail,
                    &doors_mat,
                    &recess_mat,
                    &handle_mat,
                )?;
            }
        }
    }

    Ok(())
}

/// Builds a parametric sideboard, TV console, or slim shoe cabinet.
pub fn build_sideboard(p: &SideboardParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Frame", OAK)?;
    let doors_mat = b.material("doors", "Doors", DOOR_LIGHT)?;
    let recess_mat = b.material("doors", "Doors", DOOR_RECESS)?;
    let drawers_mat = b.material("drawers", "Drawers", DRAWER_LIGHT)?;
    let shelf_mat = b.material("shelves", "Shelves", SHELF_LIGHT)?;
    let top_mat = b.material("top", "Top", OAK)?;
    let base_mat = b.material("base", "Base / Legs", WALNUT)?;
    let handle_mat = b.material("handles", "Handles", METAL)?;
    let shadow_mat = b.material("frame", "Frame", TRACK_DARK)?;

    let handle_proj = handle_projection_m(p.handle_style);
    let front_relief = front_projection_m(p.front_style);
    let front_protrusion = handle_proj.max(front_relief);
    let front_slab_t = 0.018;
    let front_reserve = front_protrusion + front_slab_t;
    let body_d = (d - front_reserve).max(0.14);
    let body_cz = d * 0.5 - body_d * 0.5;
    let body_front_z = body_cz - body_d * 0.5;

    let base_h = b.add_cabinet_base(w, body_d, body_cz, p.base_style, p.detail, &base_mat)?;

    let top_h = match p.detail {
        DetailLevel::Simple => 0.020,
        DetailLevel::Standard => 0.024,
        DetailLevel::Detailed => 0.030,
    };
    let top_d = (d - front_protrusion).max(body_d);
    let top_cz = d * 0.5 - top_d * 0.5;
    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, h - top_h * 0.5, top_cz, w, top_h, top_d, &top_mat)?;
    } else {
        b.add_bevel_box(
            0.0,
            h - top_h * 0.5,
            top_cz,
            w,
            top_h,
            top_d,
            0.005,
            0.004,
            &top_mat,
        )?;
    }

    let body_h = (h - base_h - top_h).max(0.16);
    let body_cy = base_h + body_h * 0.5;
    let side_t = 0.020;
    let back_t = 0.014;
    // Carcass sides, back, and bottom deck
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - side_t * 0.5),
            body_cy,
            body_cz,
            side_t,
            body_h,
            body_d,
            &frame_mat,
        )?;
    }
    b.add_box(
        0.0,
        body_cy,
        d * 0.5 - back_t * 0.5,
        (w - 2.0 * side_t).max(0.06),
        body_h,
        back_t,
        &frame_mat,
    )?;
    b.add_box(
        0.0,
        base_h + 0.010,
        body_cz,
        (w - 2.0 * side_t).max(0.06),
        0.020,
        body_d,
        &frame_mat,
    )?;

    let bays = usize::from(p.resolved_bays());
    let inner_w = (w - 2.0 * side_t).max(0.16);
    let gap = 0.005;
    let bay_w = (inner_w - gap * ((bays - 1) as f64)) / (bays as f64);
    let front_z = body_front_z - front_slab_t * 0.5;
    let front_h = (body_h - 0.010).max(0.10);
    let inner_d = (body_d - back_t).max(0.08);
    let inner_cz = body_front_z + inner_d * 0.5;

    // Slim shoe cabinet layout: stacked tilt drawers across bays
    if p.layout == SideboardLayout::DrawersAndDoors && p.depth_mm <= 300.0 && bays <= 2 {
        let rows = ((body_h / 0.31).round() as usize).clamp(2, 4);
        let row_gap = 0.006;
        let row_h = (front_h - row_gap * ((rows - 1) as f64)) / (rows as f64);
        for bay in 0..bays {
            let bx = -inner_w * 0.5 + bay_w * 0.5 + (bay as f64) * (bay_w + gap);
            for r in 0..rows {
                let ry = base_h + 0.005 + row_h * 0.5 + (r as f64) * (row_h + row_gap);
                b.add_front_panel(
                    bx,
                    ry,
                    front_z,
                    (bay_w - 0.003).max(0.08),
                    row_h,
                    p.front_style,
                    p.handle_style,
                    PullPlacement::CenterHorizontal,
                    p.detail,
                    &drawers_mat,
                    &recess_mat,
                    &handle_mat,
                )?;
            }
        }
        return Ok(());
    }

    for bay in 0..bays {
        let bx = -inner_w * 0.5 + bay_w * 0.5 + (bay as f64) * (bay_w + gap);
        let is_center = bays >= 3 && bay > 0 && bay + 1 < bays;
        let is_open_bay = is_center || (bays == 2 && bay == 0);

        // Vertical bay divider between bays
        if bay + 1 < bays {
            let div_x = bx + bay_w * 0.5 + gap * 0.5;
            b.add_box(
                div_x,
                body_cy,
                inner_cz,
                0.016,
                (body_h - 0.022).max(0.08),
                inner_d,
                &frame_mat,
            )?;
        }

        match p.layout {
            SideboardLayout::CenterOpen if is_open_bay => {
                // Open media shelf bay with mid-shelf and cable grommet accent
                b.add_box(
                    bx,
                    body_cy,
                    inner_cz,
                    (bay_w - 0.012).max(0.06),
                    0.018,
                    (inner_d - 0.010).max(0.06),
                    &shelf_mat,
                )?;
                if p.detail != DetailLevel::Simple {
                    b.add_box(
                        bx,
                        body_cy + body_h * 0.18,
                        d * 0.5 - back_t - 0.004,
                        0.055,
                        0.026,
                        0.008,
                        &shadow_mat,
                    )?;
                }
            }
            SideboardLayout::DrawersAndDoors if is_center || (bays == 2 && bay == 1) => {
                let rows = ((body_h / 0.22).round() as usize).clamp(2, 4);
                let row_gap = 0.005;
                let row_h = (front_h - row_gap * ((rows - 1) as f64)) / (rows as f64);
                for r in 0..rows {
                    let ry = base_h + 0.005 + row_h * 0.5 + (r as f64) * (row_h + row_gap);
                    b.add_front_panel(
                        bx,
                        ry,
                        front_z,
                        (bay_w - 0.002).max(0.08),
                        row_h,
                        p.front_style,
                        p.handle_style,
                        PullPlacement::CenterHorizontal,
                        p.detail,
                        &drawers_mat,
                        &recess_mat,
                        &handle_mat,
                    )?;
                }
            }
            _ => {
                // Closed door bay
                let pull = if bay % 2 == 0 {
                    PullPlacement::RightEdge
                } else {
                    PullPlacement::LeftEdge
                };
                b.add_front_panel(
                    bx,
                    body_cy,
                    front_z,
                    (bay_w - 0.002).max(0.08),
                    front_h,
                    p.front_style,
                    p.handle_style,
                    pull,
                    p.detail,
                    &doors_mat,
                    &recess_mat,
                    &handle_mat,
                )?;
            }
        }
    }

    Ok(())
}

/// Builds a parametric dresser / chest of drawers.
pub fn build_dresser(p: &DresserParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Frame", OAK)?;
    let drawers_mat = b.material("drawers", "Drawers", DRAWER_LIGHT)?;
    let recess_mat = b.material("drawers", "Drawers", DOOR_RECESS)?;
    let top_mat = b.material("top", "Top", OAK)?;
    let base_mat = b.material("base", "Base / Legs", WALNUT)?;
    let handle_mat = b.material("handles", "Handles", METAL)?;
    let reveal_mat = b.material("frame", "Frame", TRACK_DARK)?;

    let handle_proj = handle_projection_m(p.handle_style);
    let front_relief = front_projection_m(p.front_style);
    let front_protrusion = handle_proj.max(front_relief);
    let front_slab_t = 0.018;
    let front_reserve = front_protrusion + front_slab_t;
    let body_d = (d - front_reserve).max(0.18);
    let body_cz = d * 0.5 - body_d * 0.5;
    let body_front_z = body_cz - body_d * 0.5;

    let base_h = b.add_cabinet_base(w, body_d, body_cz, p.base_style, p.detail, &base_mat)?;
    let top_h = match p.detail {
        DetailLevel::Simple => 0.020,
        DetailLevel::Standard => 0.025,
        DetailLevel::Detailed => 0.032,
    };
    let top_d = (d - front_protrusion).max(body_d);
    let top_cz = d * 0.5 - top_d * 0.5;
    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, h - top_h * 0.5, top_cz, w, top_h, top_d, &top_mat)?;
    } else {
        b.add_bevel_box(
            0.0,
            h - top_h * 0.5,
            top_cz,
            w,
            top_h,
            top_d,
            0.006,
            0.004,
            &top_mat,
        )?;
    }

    let body_h = (h - base_h - top_h).max(0.20);
    let body_cy = base_h + body_h * 0.5;
    let side_t = 0.020;
    let back_t = 0.014;
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - side_t * 0.5),
            body_cy,
            body_cz,
            side_t,
            body_h,
            body_d,
            &frame_mat,
        )?;
    }
    b.add_box(
        0.0,
        body_cy,
        d * 0.5 - back_t * 0.5,
        (w - 2.0 * side_t).max(0.06),
        body_h,
        back_t,
        &frame_mat,
    )?;
    b.add_box(
        0.0,
        base_h + 0.010,
        body_cz,
        (w - 2.0 * side_t).max(0.06),
        0.020,
        body_d,
        &frame_mat,
    )?;
    // Subtle dark recessed backing behind drawer gaps
    b.add_box(
        0.0,
        body_cy,
        body_front_z + 0.012,
        (w - 2.0 * side_t - 0.006).max(0.06),
        (body_h - 0.012).max(0.08),
        0.012,
        &reveal_mat,
    )?;

    let rows = usize::from(p.resolved_rows());
    let cols = usize::from(p.resolved_columns());
    let inner_w = (w - 2.0 * side_t - 0.006).max(0.14);
    let inner_h = (body_h - 0.012).max(0.14);
    let gap_x = 0.008;
    let gap_y = 0.006;
    let col_w = (inner_w - gap_x * ((cols - 1) as f64)) / (cols as f64);
    let row_h = (inner_h - gap_y * ((rows - 1) as f64)) / (rows as f64);
    let front_z = body_front_z - front_slab_t * 0.5;

    for col in 0..cols {
        let cx = -inner_w * 0.5 + col_w * 0.5 + (col as f64) * (col_w + gap_x);
        if p.detail == DetailLevel::Detailed && col + 1 < cols {
            let seam_x = cx + col_w * 0.5 + gap_x * 0.5;
            b.add_box(
                seam_x,
                body_cy,
                body_front_z + 0.02,
                0.016,
                inner_h,
                0.036,
                &frame_mat,
            )?;
        }
        for row in 0..rows {
            let cy = base_h + 0.006 + row_h * 0.5 + (row as f64) * (row_h + gap_y);
            b.add_front_panel(
                cx,
                cy,
                front_z,
                (col_w - 0.002).max(0.08),
                (row_h - 0.002).max(0.06),
                p.front_style,
                p.handle_style,
                PullPlacement::CenterHorizontal,
                p.detail,
                &drawers_mat,
                &recess_mat,
                &handle_mat,
            )?;
        }
    }

    Ok(())
}

/// Builds a parametric nightstand / bedside cabinet.
pub fn build_nightstand(p: &NightstandParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Frame", OAK)?;
    let drawers_mat = b.material("drawers", "Drawers", DRAWER_LIGHT)?;
    let recess_mat = b.material("drawers", "Drawers", DOOR_RECESS)?;
    let shelf_mat = b.material("shelves", "Shelves", SHELF_LIGHT)?;
    let top_mat = b.material("top", "Top", OAK)?;
    let base_mat = b.material("base", "Base / Legs", WALNUT)?;
    let handle_mat = b.material("handles", "Handles", METAL)?;

    let handle_proj = handle_projection_m(p.handle_style);
    let front_relief = front_projection_m(p.front_style);
    let front_protrusion = handle_proj.max(front_relief);
    let front_slab_t = 0.018;
    let front_reserve = front_protrusion + front_slab_t;
    let body_d = (d - front_reserve).max(0.16);
    let body_cz = d * 0.5 - body_d * 0.5;
    let body_front_z = body_cz - body_d * 0.5;

    let base_h = b.add_cabinet_base(w, body_d, body_cz, p.base_style, p.detail, &base_mat)?;
    let top_h = 0.020;
    let top_d = (d - front_protrusion).max(body_d);
    let top_cz = d * 0.5 - top_d * 0.5;
    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, h - top_h * 0.5, top_cz, w, top_h, top_d, &top_mat)?;
    } else {
        b.add_bevel_box(
            0.0,
            h - top_h * 0.5,
            top_cz,
            w,
            top_h,
            top_d,
            0.005,
            0.004,
            &top_mat,
        )?;
    }

    let body_h = (h - base_h - top_h).max(0.16);
    let body_cy = base_h + body_h * 0.5;
    let side_t = 0.018;
    let back_t = 0.014;
    let inner_w = (w - 2.0 * side_t).max(0.12);
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - side_t * 0.5),
            body_cy,
            body_cz,
            side_t,
            body_h,
            body_d,
            &frame_mat,
        )?;
    }
    b.add_box(
        0.0,
        body_cy,
        d * 0.5 - back_t * 0.5,
        inner_w,
        body_h,
        back_t,
        &frame_mat,
    )?;
    b.add_box(
        0.0,
        base_h + 0.009,
        body_cz,
        inner_w,
        0.018,
        body_d,
        &frame_mat,
    )?;

    let drawers = usize::from(p.resolved_drawers());
    let drawer_zone_h = if p.open_shelf {
        let shelf_y = base_h + body_h * 0.60;
        b.add_box(
            0.0,
            shelf_y,
            body_cz,
            inner_w,
            0.016,
            (body_d - back_t).max(0.08),
            &shelf_mat,
        )?;
        (body_h * 0.60 - 0.018).max(0.08)
    } else {
        (body_h - 0.012).max(0.10)
    };

    let gap_y = 0.005;
    let row_h = (drawer_zone_h - gap_y * ((drawers - 1) as f64)) / (drawers as f64);
    let front_z = body_front_z - front_slab_t * 0.5;
    for r in 0..drawers {
        let cy = base_h + 0.006 + row_h * 0.5 + (r as f64) * (row_h + gap_y);
        b.add_front_panel(
            0.0,
            cy,
            front_z,
            (inner_w - 0.004).max(0.08),
            (row_h - 0.002).max(0.05),
            p.front_style,
            p.handle_style,
            PullPlacement::CenterHorizontal,
            p.detail,
            &drawers_mat,
            &recess_mat,
            &handle_mat,
        )?;
    }

    Ok(())
}

/// Builds a parametric architectural bookcase preserving cornice, recessed base,
/// distinct shelves, optional solid back, vertical bay dividers, and subtle book clusters.
pub fn build_bookcase(p: &BookcaseParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Frame", OAK)?;
    let shelf_mat = b.material("shelves", "Shelves", SHELF_LIGHT)?;
    let top_mat = b.material("top", "Top / Crown", OAK)?;
    let base_mat = b.material("base", "Base / Plinth", WALNUT)?;

    let side_t = (w * 0.045).min(d * 0.09).clamp(0.018, 0.028);
    let crown_h = match p.detail {
        DetailLevel::Simple => 0.020,
        DetailLevel::Standard => 0.026,
        DetailLevel::Detailed => 0.036,
    };
    let base_h = b.add_cabinet_base(w, d - 0.016, 0.008, p.base_style, p.detail, &base_mat)?;

    // Chamfered top cornice cap spanning exact overall exterior width & depth
    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, h - crown_h * 0.5, 0.0, w, crown_h, d, &top_mat)?;
    } else {
        b.add_bevel_box(
            0.0,
            h - crown_h * 0.5,
            0.0,
            w,
            crown_h,
            d,
            0.007,
            0.005,
            &top_mat,
        )?;
        if p.detail == DetailLevel::Detailed {
            b.add_box(
                0.0,
                h - crown_h - 0.007,
                0.003,
                (w - 0.012).max(0.1),
                0.014,
                (d - 0.008).max(0.1),
                &frame_mat,
            )?;
        }
    }

    let inner_h = (h - base_h - crown_h).max(0.20);
    let body_cy = base_h + inner_h * 0.5;
    let body_d = (d - 0.008).max(0.12);
    let body_cz = d * 0.5 - body_d * 0.5;
    let back_t = if p.back_panel { 0.016 } else { 0.0 };

    // Side stiles
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - side_t * 0.5),
            body_cy,
            body_cz,
            side_t,
            inner_h,
            body_d,
            &frame_mat,
        )?;
    }
    // Optional solid back panel
    if p.back_panel {
        b.add_box(
            0.0,
            body_cy,
            d * 0.5 - back_t * 0.5,
            (w - 2.0 * side_t).max(0.08),
            inner_h,
            back_t,
            &shelf_mat,
        )?;
    }

    let shelf_t = 0.022;
    let inner_w = (w - 2.0 * side_t).max(0.12);
    let shelf_d = (body_d - back_t - 0.006).max(0.08);
    let shelf_cz = d * 0.5 - back_t - shelf_d * 0.5 - 0.002;
    let shelves = usize::from(p.resolved_shelves());
    let bays = usize::from(p.resolved_bays());

    // Bottom deck + interior shelves
    b.add_box(
        0.0,
        base_h + shelf_t * 0.5,
        shelf_cz,
        inner_w,
        shelf_t,
        shelf_d,
        &frame_mat,
    )?;
    for i in 1..shelves {
        let sy = base_h + inner_h * (i as f64) / (shelves as f64);
        b.add_box(0.0, sy, shelf_cz, inner_w, shelf_t, shelf_d, &shelf_mat)?;
    }

    // Vertical bay dividers
    let div_t = 0.018;
    for bay in 1..bays {
        let x = -inner_w * 0.5 + inner_w * (bay as f64) / (bays as f64);
        b.add_box(
            x,
            body_cy,
            shelf_cz,
            div_t,
            inner_h - shelf_t,
            shelf_d,
            &frame_mat,
        )?;
    }

    // Tasteful book clusters inside shelf bays (always clamped inside exterior bounds)
    if p.decor && p.detail != DetailLevel::Simple {
        let bay_w = inner_w / (bays as f64) - div_t - 0.02;
        let comp_h = inner_h / (shelves as f64) - shelf_t;
        let book_d = (shelf_d * 0.72).clamp(0.06, 0.19);
        let book_cz = shelf_cz + (shelf_d - book_d) * 0.18;
        if bay_w > 0.16 && comp_h > 0.12 {
            for s in 0..shelves {
                let floor_y = base_h
                    + inner_h * (s as f64) / (shelves as f64)
                    + if s == 0 { shelf_t } else { shelf_t * 0.5 };
                for bay in 0..bays {
                    let bay_cx = -inner_w * 0.5 + inner_w * ((bay as f64) + 0.5) / (bays as f64);
                    let side = if (s + bay) % 2 == 0 { -1.0 } else { 1.0 };
                    let start_x = bay_cx + side * (bay_w * 0.34);
                    for k in 0..3 {
                        let bh =
                            (comp_h * (0.72 - 0.08 * (((s + k) % 3) as f64))).clamp(0.08, 0.23);
                        let bw = 0.026;
                        let bx = start_x - side * ((k as f64) * 0.030);
                        let color = BOOK_COLORS[(s * 3 + bay + k) % BOOK_COLORS.len()];
                        let mat = b.material("shelves", "Shelves", color)?;
                        b.add_box(bx, floor_y + bh * 0.5, book_cz, bw, bh, book_d, &mat)?;
                    }
                    if bay_w > 0.28 {
                        let lean_h = (comp_h * 0.62).clamp(0.08, 0.20);
                        let lean_x = start_x - side * 0.108;
                        let color = BOOK_COLORS[(s + bay + 4) % BOOK_COLORS.len()];
                        let mat = b.material("shelves", "Shelves", color)?;
                        b.add_rot_box(
                            lean_x,
                            floor_y + lean_h * 0.47,
                            book_cz,
                            0.022,
                            lean_h,
                            book_d * 0.92,
                            0.0,
                            0.0,
                            side * 13.0,
                            &mat,
                        )?;
                    }
                }
            }
        }
    }

    Ok(())
}

/// Builds a parametric modular cube shelf (Kallax-style perimeter frame + grid dividers).
pub fn build_cube_shelf(p: &CubeShelfParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Frame", DOOR_LIGHT)?;
    let shelf_mat = b.material("shelves", "Shelves", SHELF_LIGHT)?;
    let base_mat = b.material("base", "Base / Legs", WALNUT)?;

    let base_h = if p.base_style == domowik_format::BaseStyle::Floor {
        0.0
    } else {
        b.add_cabinet_base(w, d, 0.0, p.base_style, p.detail, &base_mat)?
    };
    let grid_h = (h - base_h).max(0.24);
    let outer_t = (w * 0.045).min(grid_h * 0.045).clamp(0.024, 0.036);
    let inner_t = 0.016;
    let cy = base_h + grid_h * 0.5;

    // Thick outer frame (top, bottom, left, right)
    if p.detail == DetailLevel::Detailed {
        b.add_bevel_box(
            0.0,
            h - outer_t * 0.5,
            0.0,
            w,
            outer_t,
            d,
            0.004,
            0.003,
            &frame_mat,
        )?;
        b.add_bevel_box(
            0.0,
            base_h + outer_t * 0.5,
            0.0,
            w,
            outer_t,
            d,
            0.004,
            0.003,
            &frame_mat,
        )?;
    } else {
        b.add_box(0.0, h - outer_t * 0.5, 0.0, w, outer_t, d, &frame_mat)?;
        b.add_box(0.0, base_h + outer_t * 0.5, 0.0, w, outer_t, d, &frame_mat)?;
    }
    let inner_h = (grid_h - 2.0 * outer_t).max(0.10);
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - outer_t * 0.5),
            cy,
            0.0,
            outer_t,
            inner_h,
            d,
            &frame_mat,
        )?;
    }

    let inner_w = (w - 2.0 * outer_t).max(0.10);
    let back_t = if p.back_panel { 0.012 } else { 0.0 };
    if p.back_panel {
        b.add_box(
            0.0,
            cy,
            d * 0.5 - back_t * 0.5,
            inner_w,
            inner_h,
            back_t,
            &shelf_mat,
        )?;
    }
    let div_d = (d - back_t - 0.004).max(0.08);
    let div_cz = d * 0.5 - back_t - div_d * 0.5 - 0.002;

    let cols = usize::from(p.resolved_columns());
    let rows = usize::from(p.resolved_rows());
    for c in 1..cols {
        let x = -inner_w * 0.5 + inner_w * (c as f64) / (cols as f64);
        b.add_box(x, cy, div_cz, inner_t, inner_h, div_d, &shelf_mat)?;
    }
    for r in 1..rows {
        let y = base_h + outer_t + inner_h * (r as f64) / (rows as f64);
        b.add_box(0.0, y, div_cz, inner_w, inner_t, div_d, &shelf_mat)?;
    }

    Ok(())
}
