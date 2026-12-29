//! Procedural storage furniture generators (wardrobes, cabinets, dressers, shelving).
//!
//! All dimensions are overall exterior extents in metres (`width × depth × height`):
//! `X ∈ [-w/2, w/2]`, `Y ∈ [0, h]`, `Z ∈ [-d/2, d/2]`, with the front face on `-Z`.

use super::primitives::{front_projection_m, handle_projection_m, MeshBuilder, PullPlacement};
use domowik_format::{DetailLevel, DoorMechanism, WardrobeParams};

// Default architectural finishes (overridable non-destructively via `materialColors`).
const OAK: [f64; 4] = [0.66, 0.48, 0.32, 1.0];
const WALNUT: [f64; 4] = [0.44, 0.30, 0.19, 1.0];
const DOOR_LIGHT: [f64; 4] = [0.93, 0.91, 0.87, 1.0];
const DOOR_RECESS: [f64; 4] = [0.87, 0.85, 0.80, 1.0];
const DRAWER_LIGHT: [f64; 4] = [0.91, 0.89, 0.84, 1.0];
const METAL: [f64; 4] = [0.72, 0.74, 0.76, 1.0];
const TRACK_DARK: [f64; 4] = [0.24, 0.26, 0.28, 1.0];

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
    let front_slab_t = 0.018;
    let sliding_offset = if p.door_mechanism == DoorMechanism::Sliding {
        0.022
    } else {
        0.0
    };
    let front_reserve = handle_proj + front_relief + front_slab_t + sliding_offset;
    let body_d = (d - front_reserve).max(0.18);
    // Keep carcass flush with back (+d/2) and reserve front space so relief
    // trim and handles land at or behind -d/2, honoring overall exterior depth.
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
    let top_d = (d - handle_proj - front_relief).max(body_d);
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
