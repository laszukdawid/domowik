//! Procedural kitchen cabinetry, corner units, countertops with constructive
//! face-generated cutouts, and standalone/integrated kitchen sinks.
//!
//! All geometry rests grounded at `Y = 0` with exact overall exterior extents
//! `X ∈ [-w/2, w/2]`, `Y ∈ [0, h]`, `Z ∈ [-d/2, d/2]`, and local front facing
//! `-Z` (matching Domowik plan `+Y`). Zero external mesh-boolean dependencies.

use super::primitives::{MeshBuilder, PullPlacement};
use crate::appearance::ModelMaterial;
use domowik_format::{
    CornerCabinetMount, CornerCabinetParams, CornerCabinetStyle, CountertopCutout,
    CountertopEdgeProfile, CountertopParams, DetailLevel, FaucetStyle, FrontStyle, Handing,
    HandleStyle, KitchenCabinetParams, KitchenCabinetVariant, KitchenFrontStyle,
    KitchenHandleStyle, KitchenSinkParams, SinkBowlConfig, SinkMountStyle,
};
use std::f64::consts::PI;
use std::sync::Arc;

// Curated architectural kitchen finishes (all overridable via `materialColors`).
const CARCASS_WARM: [f64; 4] = [0.87, 0.85, 0.81, 1.0];
const FRONT_SATIN: [f64; 4] = [0.95, 0.94, 0.91, 1.0];
const WORKTOP_STONE: [f64; 4] = [0.80, 0.78, 0.74, 1.0];
const HARDWARE_STEEL: [f64; 4] = [0.66, 0.68, 0.71, 1.0];
const SINK_STEEL: [f64; 4] = [0.76, 0.78, 0.81, 1.0];
const FAUCET_CHROME: [f64; 4] = [0.62, 0.65, 0.69, 1.0];

fn to_front_style(style: KitchenFrontStyle) -> FrontStyle {
    match style {
        KitchenFrontStyle::Shaker => FrontStyle::Shaker,
        KitchenFrontStyle::Flat => FrontStyle::Flat,
    }
}

fn to_handle_style(style: KitchenHandleStyle) -> HandleStyle {
    match style {
        KitchenHandleStyle::Bar => HandleStyle::Bar,
        KitchenHandleStyle::Knob => HandleStyle::Knob,
        KitchenHandleStyle::None => HandleStyle::None,
    }
}

fn kitchen_handle_projection_m(style: KitchenHandleStyle) -> f64 {
    match style {
        KitchenHandleStyle::Bar => 0.018,
        KitchenHandleStyle::Knob => 0.016,
        KitchenHandleStyle::None => 0.0,
    }
}

fn kitchen_front_relief_m(style: KitchenFrontStyle) -> f64 {
    match style {
        KitchenFrontStyle::Flat => 0.0,
        KitchenFrontStyle::Shaker => 0.001,
    }
}

// ===========================================================================
// 1. KitchenCabinet (`Base`, `Upper`, `Tall`, `SinkBase`, `Island`)
// ===========================================================================

/// Builds a parametric kitchen cabinet with validated material slots
/// `("default", "front", "worktop", "handle")`.
pub(crate) fn build_kitchen_cabinet(
    p: &KitchenCabinetParams,
    b: &mut MeshBuilder,
) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let carcass_mat = b.material("default", "Carcass", CARCASS_WARM)?;
    let front_mat = b.material("front", "Fronts", FRONT_SATIN)?;
    let handle_mat = if p.handle_style != KitchenHandleStyle::None || p.sink_bowls.is_some() {
        Some(b.material("handle", "Handles", HARDWARE_STEEL)?)
    } else {
        None
    };

    let has_worktop = p.resolved_has_worktop();
    let worktop_mat = if has_worktop {
        Some(b.material("worktop", "Worktop", WORKTOP_STONE)?)
    } else {
        None
    };

    let toe_h = p.resolved_toe_kick_height_mm() / 1000.0;
    let toe_inset = p.resolved_toe_kick_inset_mm() / 1000.0;
    let handle_proj = kitchen_handle_projection_m(p.handle_style);
    let front_relief = kitchen_front_relief_m(p.front_style);
    let front_protrusion = handle_proj.max(front_relief);
    let slab_t = 0.018;
    let front_reserve = front_protrusion + slab_t;
    let front_style = to_front_style(p.front_style);
    let handle_style = to_handle_style(p.handle_style);
    let fallback_handle = handle_mat.as_ref().unwrap_or(&carcass_mat);

    let top_h = if has_worktop {
        0.040_f64.min((h - toe_h) * 0.14).max(0.024)
    } else {
        0.0
    };

    // Determine carcass depth and Z center so all fronts & handles stay inside [-d/2, d/2].
    let (body_d, body_cz) = match p.variant {
        KitchenCabinetVariant::Island => {
            // Working carcass sits toward front (-Z), leaving a seating overhang under the worktop on +Z.
            let max_body = (d - front_reserve).max(0.24);
            let target = if has_worktop {
                (d * 0.72).clamp(0.36, (d - 0.12).max(0.30)).min(max_body)
            } else {
                max_body
            };
            let front_edge = -d * 0.5 + front_reserve;
            (target, front_edge + target * 0.5)
        }
        KitchenCabinetVariant::Base | KitchenCabinetVariant::SinkBase if has_worktop => {
            // Overhanging worktop spans full [-d/2, d/2]; carcass aligns to +d/2 back wall.
            let overhang = front_reserve.max(0.028);
            let bd = (d - overhang).max(0.18);
            (bd, d * 0.5 - bd * 0.5)
        }
        _ => {
            let bd = (d - front_reserve).max(0.14);
            (bd, d * 0.5 - bd * 0.5)
        }
    };
    let body_front_z = body_cz - body_d * 0.5;
    let body_back_z = body_cz + body_d * 0.5;

    // 1. Recessed toe-kick plinth on floor-standing variants
    if toe_h > 1e-4 {
        let side_inset = if p.variant == KitchenCabinetVariant::Island {
            toe_inset.min(w * 0.12).min(0.040)
        } else {
            0.008_f64.min(w * 0.04)
        };
        let front_in = toe_inset.min(body_d * 0.35);
        let back_in = if p.variant == KitchenCabinetVariant::Island {
            toe_inset.min(body_d * 0.22)
        } else {
            0.012_f64.min(body_d * 0.10)
        };
        let tk_w = (w - 2.0 * side_inset).max(0.10);
        let tk_z0 = body_front_z + front_in;
        let tk_z1 = (body_back_z - back_in).max(tk_z0 + 0.06);
        let tk_d = tk_z1 - tk_z0;
        let tk_cz = 0.5 * (tk_z0 + tk_z1);
        b.add_box(0.0, toe_h * 0.5, tk_cz, tk_w, toe_h, tk_d, &carcass_mat)?;
    }

    // 2. Main carcass structure
    let side_t = 0.018_f64.min(w * 0.08);
    let back_t = 0.014;
    let deck_t = 0.018;
    let crown_h = match p.variant {
        KitchenCabinetVariant::Upper if !has_worktop => 0.022,
        KitchenCabinetVariant::Tall if !has_worktop => 0.026,
        _ => 0.0,
    };
    let body_y0 = toe_h;
    let body_y1 = (h - top_h - crown_h).max(body_y0 + 0.16);
    let body_h = body_y1 - body_y0;
    let body_cy = body_y0 + body_h * 0.5;
    let inner_w = (w - 2.0 * side_t).max(0.04);

    // Left & right side panels
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - side_t * 0.5),
            body_cy,
            body_cz,
            side_t,
            body_h,
            body_d,
            &carcass_mat,
        )?;
    }
    // Bottom carcass floor deck
    b.add_box(
        0.0,
        body_y0 + deck_t * 0.5,
        body_cz,
        inner_w,
        deck_t,
        body_d,
        &carcass_mat,
    )?;
    // Back panel
    b.add_box(
        0.0,
        body_cy,
        body_back_z - back_t * 0.5,
        inner_w,
        body_h,
        back_t,
        &carcass_mat,
    )?;

    // Top structural closure: SinkBase keeps an OPEN TOP CLEARANCE cavity for recessed sink bowls!
    if p.variant == KitchenCabinetVariant::SinkBase {
        let rail_d = (body_d * 0.11).clamp(0.036, 0.065);
        let rail_h = 0.024;
        // Narrow front & back structural stretchers ONLY (center sink bay remains completely open).
        b.add_box(
            0.0,
            body_y1 - rail_h * 0.5,
            body_front_z + rail_d * 0.5,
            inner_w,
            rail_h,
            rail_d,
            &carcass_mat,
        )?;
        b.add_box(
            0.0,
            body_y1 - rail_h * 0.5,
            body_back_z - back_t - rail_d * 0.5,
            inner_w,
            rail_h,
            rail_d,
            &carcass_mat,
        )?;
    } else {
        // Solid top carcass deck
        b.add_box(
            0.0,
            body_y1 - deck_t * 0.5,
            body_cz,
            inner_w,
            deck_t,
            body_d,
            &carcass_mat,
        )?;
    }

    // Optional upper/tall crown cap
    if crown_h > 1e-4 {
        let crown_d = (d - front_protrusion).max(body_d);
        let crown_cz = d * 0.5 - crown_d * 0.5;
        if p.detail == DetailLevel::Simple {
            b.add_box(
                0.0,
                h - crown_h * 0.5,
                crown_cz,
                w,
                crown_h,
                crown_d,
                &carcass_mat,
            )?;
        } else {
            b.add_bevel_box(
                0.0,
                h - crown_h * 0.5,
                crown_cz,
                w,
                crown_h,
                crown_d,
                0.005,
                0.004,
                &carcass_mat,
            )?;
        }
    }

    // 3. Worktop cap (or open-cutout perimeter worktop rim for SinkBase)
    if p.variant == KitchenCabinetVariant::SinkBase {
        let sink_cut_w = (w - 0.14).min(w * 0.74).min(inner_w - 0.02).max(0.16);
        let sink_cut_d = (body_d - 0.14).min(body_d * 0.70).max(0.16);
        let sink_cut_cz = body_cz - 0.01;
        let sink_z_f = (sink_cut_cz - sink_cut_d * 0.5).max(-d * 0.5 + 0.05);
        let sink_z_b = (sink_cut_cz + sink_cut_d * 0.5).min(d * 0.5 - 0.06);
        let sink_mid_d = (sink_z_b - sink_z_f).max(0.05);
        let sink_mid_cz = 0.5 * (sink_z_f + sink_z_b);

        if let Some(ref wt_mat) = worktop_mat {
            // Constructive 4-strip worktop rim framing a true open cutout for the recessed sink!
            let x_l = -sink_cut_w * 0.5;
            let x_r = sink_cut_w * 0.5;
            let wt_cy = h - top_h * 0.5;

            // Front worktop strip
            let front_strip_d = (sink_z_f - (-d * 0.5)).max(0.03);
            b.add_box(
                0.0,
                wt_cy,
                -d * 0.5 + front_strip_d * 0.5,
                w,
                top_h,
                front_strip_d,
                wt_mat,
            )?;
            // Rear worktop strip (faucet deck)
            let back_strip_d = (d * 0.5 - sink_z_b).max(0.04);
            b.add_box(
                0.0,
                wt_cy,
                d * 0.5 - back_strip_d * 0.5,
                w,
                top_h,
                back_strip_d,
                wt_mat,
            )?;
            // Left & right side worktop strips flanking the cutout
            let side_strip_w = (x_l - (-w * 0.5)).max(0.03);
            b.add_box(
                -w * 0.5 + side_strip_w * 0.5,
                wt_cy,
                sink_mid_cz,
                side_strip_w,
                top_h,
                sink_mid_d,
                wt_mat,
            )?;
            let right_strip_w = (w * 0.5 - x_r).max(0.03);
            b.add_box(
                w * 0.5 - right_strip_w * 0.5,
                wt_cy,
                sink_mid_cz,
                right_strip_w,
                top_h,
                sink_mid_d,
                wt_mat,
            )?;
        }

        // Optional integrated recessed sink bowl(s) & compact faucet strictly within [0, h]
        if let Some(bowls) = p.sink_bowls {
            let sink_w = (sink_cut_w + 0.030).min(w - 0.06);
            let sink_d = (sink_mid_d + 0.030).min(body_d - 0.04);
            let bowl_depth = (body_h * 0.24).clamp(0.14, 0.20).min(body_h - 0.08);
            let sink_y0 = (h - bowl_depth - 0.008).max(body_y0 + deck_t + 0.04);
            let sink_y1 = h;
            build_sink_assembly(
                b,
                0.0,
                sink_mid_cz,
                sink_w,
                sink_d,
                sink_y0,
                sink_y1,
                bowls,
                SinkMountStyle::TopMount,
                FaucetStyle::LowArc,
                false,
                true,
                p.detail,
                fallback_handle,
                fallback_handle,
            )?;
        }
    } else if let Some(ref wt_mat) = worktop_mat {
        if p.detail == DetailLevel::Simple {
            b.add_box(0.0, h - top_h * 0.5, 0.0, w, top_h, d, wt_mat)?;
        } else {
            b.add_bevel_box(0.0, h - top_h * 0.5, 0.0, w, top_h, d, 0.006, 0.005, wt_mat)?;
        }
    }

    // 4. Front doors, drawers, and reveals
    let gap = 0.005;
    let doors = usize::from(p.resolved_door_count());
    let drawers = usize::from(p.resolved_drawer_count());
    let face_w = (w - 2.0 * gap).max(0.08);
    let door_z = body_front_z - slab_t * 0.5;

    match p.variant {
        KitchenCabinetVariant::SinkBase => {
            // Top false apron front (no handle) concealing the recessed sink bowl
            let apron_h = (body_h * 0.22).clamp(0.11, 0.165);
            let apron_cy = body_y1 - gap - apron_h * 0.5;
            b.add_front_panel(
                0.0,
                apron_cy,
                door_z,
                face_w,
                (apron_h - gap).max(0.06),
                front_style,
                HandleStyle::None,
                PullPlacement::None,
                p.detail,
                &front_mat,
                &front_mat,
                fallback_handle,
            )?;
            let door_y0 = body_y0 + gap;
            let door_y1 = body_y1 - apron_h - 2.0 * gap;
            let door_h = (door_y1 - door_y0).max(0.12);
            let door_cy = door_y0 + door_h * 0.5;
            emit_door_row(
                b,
                face_w,
                door_cy,
                door_z,
                door_h,
                doors,
                gap,
                front_style,
                handle_style,
                false,
                p.detail,
                &front_mat,
                fallback_handle,
            )?;
        }
        KitchenCabinetVariant::Upper => {
            let door_h = (body_h - 2.0 * gap).max(0.12);
            let door_cy = body_y0 + body_h * 0.5;
            emit_door_row(
                b,
                face_w,
                door_cy,
                door_z,
                door_h,
                doors,
                gap,
                front_style,
                handle_style,
                true,
                p.detail,
                &front_mat,
                fallback_handle,
            )?;
        }
        KitchenCabinetVariant::Tall => {
            if drawers > 0 {
                // Lower drawer bank + upper pantry doors
                let drawer_zone = if doors == 0 {
                    body_h - 2.0 * gap
                } else {
                    (f64::from(drawers as u8) * 0.19).min(body_h * 0.45)
                };
                emit_drawer_stack(
                    b,
                    face_w,
                    body_y0 + gap,
                    drawer_zone,
                    door_z,
                    drawers,
                    if w >= 1.15 { 2 } else { 1 },
                    gap,
                    front_style,
                    handle_style,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
                if doors > 0 {
                    let door_y0 = body_y0 + gap + drawer_zone + gap;
                    let door_h = (body_y1 - gap - door_y0).max(0.20);
                    emit_door_row(
                        b,
                        face_w,
                        door_y0 + door_h * 0.5,
                        door_z,
                        door_h,
                        doors,
                        gap,
                        front_style,
                        handle_style,
                        false,
                        p.detail,
                        &front_mat,
                        fallback_handle,
                    )?;
                }
            } else {
                // Classic split tall pantry: lower door zone (~42%) + upper door zone (~58%)
                let lower_h = ((body_h - 3.0 * gap) * 0.42).max(0.20);
                let upper_h = (body_h - 3.0 * gap - lower_h).max(0.20);
                let lower_cy = body_y0 + gap + lower_h * 0.5;
                let upper_cy = body_y0 + 2.0 * gap + lower_h + upper_h * 0.5;
                emit_door_row(
                    b,
                    face_w,
                    lower_cy,
                    door_z,
                    lower_h,
                    doors,
                    gap,
                    front_style,
                    handle_style,
                    false,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
                emit_door_row(
                    b,
                    face_w,
                    upper_cy,
                    door_z,
                    upper_h,
                    doors,
                    gap,
                    front_style,
                    handle_style,
                    true,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
            }
        }
        KitchenCabinetVariant::Base | KitchenCabinetVariant::Island => {
            if drawers > 0 && doors > 0 {
                // Top drawer row(s) above lower door bays
                let drawer_zone = (f64::from(drawers as u8) * 0.165).min(body_h * 0.52);
                let drawer_y0 = body_y1 - gap - drawer_zone;
                let drawer_cols = if p.variant == KitchenCabinetVariant::Island {
                    doors.max(1)
                } else if w >= 1.15 && drawers == 1 {
                    doors.clamp(1, 3)
                } else {
                    1
                };
                emit_drawer_stack(
                    b,
                    face_w,
                    drawer_y0,
                    drawer_zone,
                    door_z,
                    drawers,
                    drawer_cols,
                    gap,
                    front_style,
                    handle_style,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
                let door_y0 = body_y0 + gap;
                let door_h = (drawer_y0 - gap - door_y0).max(0.14);
                emit_door_row(
                    b,
                    face_w,
                    door_y0 + door_h * 0.5,
                    door_z,
                    door_h,
                    doors,
                    gap,
                    front_style,
                    handle_style,
                    false,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
            } else if drawers > 0 {
                // Full-height drawer bank
                let drawer_cols = if w >= 1.40 { 2 } else { 1 };
                emit_drawer_stack(
                    b,
                    face_w,
                    body_y0 + gap,
                    (body_h - 2.0 * gap).max(0.14),
                    door_z,
                    drawers,
                    drawer_cols,
                    gap,
                    front_style,
                    handle_style,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
            } else {
                // Full-height doors
                let door_h = (body_h - 2.0 * gap).max(0.14);
                emit_door_row(
                    b,
                    face_w,
                    body_y0 + body_h * 0.5,
                    door_z,
                    door_h,
                    doors,
                    gap,
                    front_style,
                    handle_style,
                    false,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
            }

            // Seating-side decorative wainscot panel on Island (+Z back face of carcass)
            if p.variant == KitchenCabinetVariant::Island {
                let back_panel_z = body_back_z + slab_t * 0.5;
                if back_panel_z + slab_t * 0.5 <= d * 0.5 + 1e-4 {
                    add_oriented_front_panel(
                        b,
                        0.0,
                        body_cy,
                        back_panel_z,
                        (w - 0.04).max(0.20),
                        (body_h - 0.02).max(0.14),
                        180.0,
                        p.front_style,
                        KitchenHandleStyle::None,
                        PullPlacement::None,
                        false,
                        p.detail,
                        &front_mat,
                        fallback_handle,
                    )?;
                }
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_door_row(
    b: &mut MeshBuilder,
    face_w: f64,
    cy: f64,
    door_z: f64,
    door_h: f64,
    doors: usize,
    gap: f64,
    front_style: FrontStyle,
    handle_style: HandleStyle,
    low_pull: bool,
    detail: DetailLevel,
    front_mat: &Arc<ModelMaterial>,
    handle_mat: &Arc<ModelMaterial>,
) -> Result<(), String> {
    if doors == 0 {
        return Ok(());
    }
    let door_w = (face_w - gap * ((doors - 1) as f64)) / (doors as f64);
    for i in 0..doors {
        let dx = -face_w * 0.5 + door_w * 0.5 + (i as f64) * (door_w + gap);
        let pull = if doors == 1 || i % 2 == 0 {
            PullPlacement::RightEdge
        } else {
            PullPlacement::LeftEdge
        };
        if low_pull && handle_style != HandleStyle::None {
            // Emit panel without handle, then mount pull near the lower inside corner.
            b.add_front_panel(
                dx,
                cy,
                door_z,
                door_w.max(0.06),
                door_h,
                front_style,
                HandleStyle::None,
                PullPlacement::None,
                detail,
                front_mat,
                front_mat,
                handle_mat,
            )?;
            let edge_inset = (door_w * 0.14).clamp(0.026, 0.046);
            let hx = if pull == PullPlacement::RightEdge {
                dx + door_w * 0.5 - edge_inset
            } else {
                dx - door_w * 0.5 + edge_inset
            };
            let hy = cy - door_h * 0.5 + (door_h * 0.22).clamp(0.055, 0.12);
            let face_z = door_z - 0.009;
            emit_simple_handle(b, hx, hy, face_z, door_h, false, handle_style, handle_mat)?;
        } else {
            b.add_front_panel(
                dx,
                cy,
                door_z,
                door_w.max(0.06),
                door_h,
                front_style,
                handle_style,
                pull,
                detail,
                front_mat,
                front_mat,
                handle_mat,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_drawer_stack(
    b: &mut MeshBuilder,
    face_w: f64,
    y0: f64,
    total_h: f64,
    door_z: f64,
    rows: usize,
    cols: usize,
    gap: f64,
    front_style: FrontStyle,
    handle_style: HandleStyle,
    detail: DetailLevel,
    front_mat: &Arc<ModelMaterial>,
    handle_mat: &Arc<ModelMaterial>,
) -> Result<(), String> {
    if rows == 0 || cols == 0 {
        return Ok(());
    }
    let row_h = (total_h - gap * ((rows - 1) as f64)) / (rows as f64);
    let col_w = (face_w - gap * ((cols - 1) as f64)) / (cols as f64);
    for r in 0..rows {
        let ry = y0 + row_h * 0.5 + (r as f64) * (row_h + gap);
        for c in 0..cols {
            let rx = -face_w * 0.5 + col_w * 0.5 + (c as f64) * (col_w + gap);
            b.add_front_panel(
                rx,
                ry,
                door_z,
                col_w.max(0.06),
                row_h.max(0.05),
                front_style,
                handle_style,
                PullPlacement::CenterHorizontal,
                detail,
                front_mat,
                front_mat,
                handle_mat,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_simple_handle(
    b: &mut MeshBuilder,
    hx: f64,
    hy: f64,
    face_z: f64,
    span_ref: f64,
    horiz: bool,
    handle_style: HandleStyle,
    handle_mat: &Arc<ModelMaterial>,
) -> Result<(), String> {
    match handle_style {
        HandleStyle::Bar => {
            let len = (span_ref * 0.22).clamp(0.08, 0.18);
            let bar_z = face_z - 0.013;
            if horiz {
                b.add_box(hx, hy, bar_z, len, 0.010, 0.010, handle_mat)?;
                for sx in [-1.0, 1.0] {
                    b.add_box(
                        hx + sx * len * 0.36,
                        hy,
                        face_z - 0.006,
                        0.008,
                        0.008,
                        0.012,
                        handle_mat,
                    )?;
                }
            } else {
                b.add_box(hx, hy, bar_z, 0.010, len, 0.010, handle_mat)?;
                for sy in [-1.0, 1.0] {
                    b.add_box(
                        hx,
                        hy + sy * len * 0.36,
                        face_z - 0.006,
                        0.008,
                        0.008,
                        0.012,
                        handle_mat,
                    )?;
                }
            }
        }
        HandleStyle::Knob => {
            b.add_hcyl(hx, hy, face_z - 0.009, 0.011, 0.014, false, 8, handle_mat)?;
        }
        HandleStyle::Recessed | HandleStyle::None => {}
    }
    Ok(())
}

// ===========================================================================
// 2. CornerCabinet (`LCorner`, `Diagonal`; `Base` / `Upper`; `Left` / `Right`)
// ===========================================================================

/// Builds a parametric L-shaped or diagonal-front kitchen corner cabinet.
pub(crate) fn build_corner_cabinet(
    p: &CornerCabinetParams,
    b: &mut MeshBuilder,
) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;
    let run_d = p.resolved_run_depth_mm() / 1000.0;

    let carcass_mat = b.material("default", "Carcass", CARCASS_WARM)?;
    let front_mat = b.material("front", "Fronts", FRONT_SATIN)?;
    let handle_mat = if p.handle_style != KitchenHandleStyle::None {
        Some(b.material("handle", "Handles", HARDWARE_STEEL)?)
    } else {
        None
    };
    let has_worktop = p.resolved_has_worktop();
    let worktop_mat = if has_worktop {
        Some(b.material("worktop", "Worktop", WORKTOP_STONE)?)
    } else {
        None
    };
    let fallback_handle = handle_mat.as_ref().unwrap_or(&carcass_mat);

    let toe_h = p.resolved_toe_kick_height_mm() / 1000.0;
    let toe_inset = p.resolved_toe_kick_inset_mm() / 1000.0;
    let top_h = if has_worktop {
        0.040_f64.min((h - toe_h) * 0.14).max(0.024)
    } else {
        0.0
    };
    let crown_h = if !has_worktop && p.mount == CornerCabinetMount::Upper {
        0.022
    } else {
        0.0
    };
    let body_y0 = toe_h;
    let body_y1 = (h - top_h - crown_h).max(body_y0 + 0.16);
    let body_h = body_y1 - body_y0;
    let body_cy = body_y0 + body_h * 0.5;

    let slab_t = 0.018;
    let handle_proj = kitchen_handle_projection_m(p.handle_style);
    let front_relief = kitchen_front_relief_m(p.front_style);
    let door_reserve = slab_t + handle_proj.max(front_relief);
    let hw = w * 0.5;
    let hd = d * 0.5;

    match p.style {
        CornerCabinetStyle::LCorner => {
            // Outer 6-vertex CCW L-polygon in 2D plan space (+X right, +Y front = 3D -Z).
            let outer_poly = corner_l_polygon_m(w, d, run_d, p.handing);
            let carcass_run = (run_d - door_reserve).max(0.14);
            let carcass_poly = corner_l_polygon_m(w, d, carcass_run, p.handing);

            // Toe-kick recessed inward on the two inner-facing L edges
            if toe_h > 1e-4 {
                let tk_run = (carcass_run - toe_inset).max(0.10);
                let tk_poly = corner_l_polygon_m(w - 0.012, d - 0.012, tk_run, p.handing);
                extrude_slab_with_holes(
                    b,
                    &tk_poly,
                    &[],
                    0.0,
                    toe_h,
                    CountertopEdgeProfile::Square,
                    &carcass_mat,
                )?;
            }

            // Carcass body
            extrude_slab_with_holes(
                b,
                &carcass_poly,
                &[],
                body_y0,
                body_y1,
                CountertopEdgeProfile::Square,
                &carcass_mat,
            )?;

            // Top cap (worktop or upper crown)
            if let Some(ref wt_mat) = worktop_mat {
                let profile = if p.detail == DetailLevel::Simple {
                    CountertopEdgeProfile::Square
                } else {
                    CountertopEdgeProfile::Beveled
                };
                extrude_slab_with_holes(b, &outer_poly, &[], body_y1, h, profile, wt_mat)?;
            } else if crown_h > 1e-4 {
                extrude_slab_with_holes(
                    b,
                    &outer_poly,
                    &[],
                    body_y1,
                    h,
                    CountertopEdgeProfile::Square,
                    &carcass_mat,
                )?;
            }

            // Inner 90° corner filler post + two perpendicular shaker/flat doors meeting cleanly
            let filler = 0.028;
            let gap = 0.005;
            let door_h = (body_h - 2.0 * gap).max(0.12);
            let low_pull = p.mount == CornerCabinetMount::Upper;
            let iz_carcass = hd - carcass_run;

            match p.handing {
                Handing::Left => {
                    let ix_carcass = -hw + carcass_run;
                    // Vertical corner filler post inside the 90° corner
                    b.add_box(
                        ix_carcass + filler * 0.5,
                        body_cy,
                        iz_carcass - filler * 0.5,
                        filler,
                        body_h,
                        filler,
                        &carcass_mat,
                    )?;
                    // Door 1: faces -Z across X in [ix_carcass + filler + gap, hw - gap]
                    let d1_x0 = ix_carcass + filler + gap;
                    let d1_x1 = hw - gap;
                    let d1_w = (d1_x1 - d1_x0).max(0.08);
                    let d1_cx = 0.5 * (d1_x0 + d1_x1);
                    let d1_cz = iz_carcass - slab_t * 0.5;
                    add_oriented_front_panel(
                        b,
                        d1_cx,
                        body_cy,
                        d1_cz,
                        d1_w,
                        door_h,
                        0.0,
                        p.front_style,
                        p.handle_style,
                        PullPlacement::LeftEdge,
                        low_pull,
                        p.detail,
                        &front_mat,
                        fallback_handle,
                    )?;
                    // Door 2: faces +X (ry = -90°) across Z in [-hd + gap, iz_carcass - filler - gap]
                    let d2_z0 = -hd + gap;
                    let d2_z1 = iz_carcass - filler - gap;
                    let d2_w = (d2_z1 - d2_z0).max(0.08);
                    let d2_cz = 0.5 * (d2_z0 + d2_z1);
                    let d2_cx = ix_carcass + slab_t * 0.5;
                    add_oriented_front_panel(
                        b,
                        d2_cx,
                        body_cy,
                        d2_cz,
                        d2_w,
                        door_h,
                        -90.0,
                        p.front_style,
                        p.handle_style,
                        PullPlacement::RightEdge,
                        low_pull,
                        p.detail,
                        &front_mat,
                        fallback_handle,
                    )?;
                }
                Handing::Right => {
                    let ix_carcass = hw - carcass_run;
                    b.add_box(
                        ix_carcass - filler * 0.5,
                        body_cy,
                        iz_carcass - filler * 0.5,
                        filler,
                        body_h,
                        filler,
                        &carcass_mat,
                    )?;
                    // Door 1: faces -Z across X in [-hw + gap, ix_carcass - filler - gap]
                    let d1_x0 = -hw + gap;
                    let d1_x1 = ix_carcass - filler - gap;
                    let d1_w = (d1_x1 - d1_x0).max(0.08);
                    let d1_cx = 0.5 * (d1_x0 + d1_x1);
                    let d1_cz = iz_carcass - slab_t * 0.5;
                    add_oriented_front_panel(
                        b,
                        d1_cx,
                        body_cy,
                        d1_cz,
                        d1_w,
                        door_h,
                        0.0,
                        p.front_style,
                        p.handle_style,
                        PullPlacement::RightEdge,
                        low_pull,
                        p.detail,
                        &front_mat,
                        fallback_handle,
                    )?;
                    // Door 2: faces -X (ry = +90°) across Z in [-hd + gap, iz_carcass - filler - gap]
                    let d2_z0 = -hd + gap;
                    let d2_z1 = iz_carcass - filler - gap;
                    let d2_w = (d2_z1 - d2_z0).max(0.08);
                    let d2_cz = 0.5 * (d2_z0 + d2_z1);
                    let d2_cx = ix_carcass - slab_t * 0.5;
                    add_oriented_front_panel(
                        b,
                        d2_cx,
                        body_cy,
                        d2_cz,
                        d2_w,
                        door_h,
                        90.0,
                        p.front_style,
                        p.handle_style,
                        PullPlacement::LeftEdge,
                        low_pull,
                        p.detail,
                        &front_mat,
                        fallback_handle,
                    )?;
                }
            }
        }
        CornerCabinetStyle::Diagonal => {
            // Outer 5-vertex CCW pentagon in 2D plan space (+X right, +Y front = 3D -Z).
            let outer_poly = corner_diagonal_polygon_m(w, d, run_d, p.handing);
            let (carcass_poly, diag_a_2d, diag_b_2d) =
                corner_diagonal_recessed_m(w, d, run_d, door_reserve, p.handing);

            // Recessed pentagonal toe-kick
            if toe_h > 1e-4 {
                let (tk_poly, _, _) = corner_diagonal_recessed_m(
                    w - 0.012,
                    d - 0.012,
                    run_d,
                    door_reserve + toe_inset,
                    p.handing,
                );
                extrude_slab_with_holes(
                    b,
                    &tk_poly,
                    &[],
                    0.0,
                    toe_h,
                    CountertopEdgeProfile::Square,
                    &carcass_mat,
                )?;
            }

            // Pentagonal carcass body
            extrude_slab_with_holes(
                b,
                &carcass_poly,
                &[],
                body_y0,
                body_y1,
                CountertopEdgeProfile::Square,
                &carcass_mat,
            )?;

            // Pentagonal worktop or crown
            if let Some(ref wt_mat) = worktop_mat {
                let profile = if p.detail == DetailLevel::Simple {
                    CountertopEdgeProfile::Square
                } else {
                    CountertopEdgeProfile::Beveled
                };
                extrude_slab_with_holes(b, &outer_poly, &[], body_y1, h, profile, wt_mat)?;
            } else if crown_h > 1e-4 {
                extrude_slab_with_holes(
                    b,
                    &outer_poly,
                    &[],
                    body_y1,
                    h,
                    CountertopEdgeProfile::Square,
                    &carcass_mat,
                )?;
            }

            // Oriented 45° diagonal door mounted cleanly on the recessed diagonal front face!
            // Edge runs diag_a_2d -> diag_b_2d (CCW); outward normal in 2D is (dy, -dx).
            let dx2 = diag_b_2d[0] - diag_a_2d[0];
            let dy2 = diag_b_2d[1] - diag_a_2d[1];
            let diag_len = dx2.hypot(dy2);
            if diag_len > 0.08 {
                let tx2 = dx2 / diag_len;
                let ty2 = dy2 / diag_len;
                let n2x = dy2 / diag_len;
                let n2y = -dx2 / diag_len;
                // Trim door ends by exact miter setback so angled door corners stay strictly
                // inside the outer wing planes (±hw, +hd) for every width/depth aspect ratio.
                let d_out = slab_t + front_relief + 0.002;
                let ratio_a = (n2x.abs() / n2y.abs().max(0.25)).min(2.5);
                let ratio_b = (n2y.abs() / n2x.abs().max(0.25)).min(2.5);
                let (trim_a, trim_b) = match p.handing {
                    // Left: a is on x=+hw, b is on y=+hd
                    Handing::Left => (
                        (d_out * ratio_a).max(0.006) + 0.003,
                        (d_out * ratio_b).max(0.006) + 0.003,
                    ),
                    // Right: a is on y=+hd, b is on x=-hw
                    Handing::Right => (
                        (d_out * ratio_b).max(0.006) + 0.003,
                        (d_out * ratio_a).max(0.006) + 0.003,
                    ),
                };
                let max_trim = (diag_len - 0.08).max(0.0) * 0.5;
                let ta = trim_a.min(max_trim);
                let tb = trim_b.min(max_trim);
                let p0_2d = [diag_a_2d[0] + tx2 * ta, diag_a_2d[1] + ty2 * ta];
                let p1_2d = [diag_b_2d[0] - tx2 * tb, diag_b_2d[1] - ty2 * tb];
                let door_w = (p1_2d[0] - p0_2d[0]).hypot(p1_2d[1] - p0_2d[1]).max(0.08);
                // Convert 2D plan (x, y) to 3D (X = x, Z = -y)
                let nx3 = n2x;
                let nz3 = -n2y;
                let ry_deg = (-nx3).atan2(-nz3).to_degrees();
                let mid_x = 0.5 * (p0_2d[0] + p1_2d[0]) + nx3 * (slab_t * 0.5);
                let mid_z = -0.5 * (p0_2d[1] + p1_2d[1]) + nz3 * (slab_t * 0.5);
                let gap = 0.006;
                let door_h = (body_h - 2.0 * gap).max(0.12);
                let pull = match p.handing {
                    Handing::Left => PullPlacement::LeftEdge,
                    Handing::Right => PullPlacement::RightEdge,
                };
                add_oriented_front_panel(
                    b,
                    mid_x,
                    body_cy,
                    mid_z,
                    door_w,
                    door_h,
                    ry_deg,
                    p.front_style,
                    p.handle_style,
                    pull,
                    p.mount == CornerCabinetMount::Upper,
                    p.detail,
                    &front_mat,
                    fallback_handle,
                )?;
            }
        }
    }

    Ok(())
}

fn corner_l_polygon_m(w: f64, d: f64, run_d: f64, handing: Handing) -> Vec<[f64; 2]> {
    let hw = w * 0.5;
    let hd = d * 0.5;
    let iy = -hd + run_d;
    match handing {
        Handing::Left => {
            let ix = -hw + run_d;
            vec![
                [-hw, -hd],
                [hw, -hd],
                [hw, iy],
                [ix, iy],
                [ix, hd],
                [-hw, hd],
            ]
        }
        Handing::Right => {
            let ix = hw - run_d;
            vec![
                [-hw, -hd],
                [hw, -hd],
                [hw, hd],
                [ix, hd],
                [ix, iy],
                [-hw, iy],
            ]
        }
    }
}

fn corner_diagonal_polygon_m(w: f64, d: f64, run_d: f64, handing: Handing) -> Vec<[f64; 2]> {
    let hw = w * 0.5;
    let hd = d * 0.5;
    let iy = -hd + run_d;
    match handing {
        Handing::Left => {
            let ix = -hw + run_d;
            vec![[-hw, -hd], [hw, -hd], [hw, iy], [ix, hd], [-hw, hd]]
        }
        Handing::Right => {
            let ix = hw - run_d;
            vec![[-hw, -hd], [hw, -hd], [hw, hd], [ix, hd], [-hw, iy]]
        }
    }
}

/// Pushes ONLY the diagonal front face inward along its inward normal by `recess`
/// (intersecting the adjacent wing side lines) so the recessed diagonal face meets
/// neighboring straight cabinets flush while keeping the door + handle inside bounds.
fn corner_diagonal_recessed_m(
    w: f64,
    d: f64,
    run_d: f64,
    recess: f64,
    handing: Handing,
) -> (Vec<[f64; 2]>, [f64; 2], [f64; 2]) {
    let hw = w * 0.5;
    let hd = d * 0.5;
    let iy = -hd + run_d;
    match handing {
        Handing::Left => {
            let ix = -hw + run_d;
            // Outer diagonal edge runs (hw, iy) -> (ix, hd)
            let dx = ix - hw;
            let dy = hd - iy;
            let len = dx.hypot(dy).max(1e-6);
            // Outward unit normal in 2D: (dy/len, -dx/len), both positive for Left!
            let nx = dy / len;
            let ny = -dx / len;
            let shift_y = (recess / ny.max(0.25)).min((run_d - 0.12).max(0.0));
            let shift_x = (recess / nx.max(0.25)).min((run_d - 0.12).max(0.0));
            let a = [hw, iy - shift_y];
            let b_pt = [ix - shift_x, hd];
            (vec![[-hw, -hd], [hw, -hd], a, b_pt, [-hw, hd]], a, b_pt)
        }
        Handing::Right => {
            let ix = hw - run_d;
            // Outer diagonal edge runs (ix, hd) -> (-hw, iy)
            let dx = -hw - ix;
            let dy = iy - hd;
            let len = dx.hypot(dy).max(1e-6);
            // Outward unit normal in 2D: (dy/len, -dx/len) -> nx < 0, ny > 0!
            let nx = (-dy / len).max(0.25);
            let ny = (-dx / len).max(0.25);
            let shift_y = (recess / ny).min((run_d - 0.12).max(0.0));
            let shift_x = (recess / nx).min((run_d - 0.12).max(0.0));
            let a = [ix + shift_x, hd];
            let b_pt = [-hw, iy - shift_y];
            (vec![[-hw, -hd], [hw, -hd], [hw, hd], a, b_pt], a, b_pt)
        }
    }
}

/// Emits a shaker or flat front panel plus bar/knob handle rotated by `ry_deg`
/// around the vertical Y axis (matching `MeshBuilder::add_rot_box` convention,
/// where local `-Z` faces outward along `(-sin(ry), 0, -cos(ry))`).
#[allow(clippy::too_many_arguments)]
fn add_oriented_front_panel(
    b: &mut MeshBuilder,
    cx: f64,
    cy: f64,
    cz: f64,
    pw: f64,
    ph: f64,
    ry_deg: f64,
    front_style: KitchenFrontStyle,
    handle_style: KitchenHandleStyle,
    pull: PullPlacement,
    low_pull: bool,
    _detail: DetailLevel,
    panel_mat: &Arc<ModelMaterial>,
    handle_mat: &Arc<ModelMaterial>,
) -> Result<(), String> {
    let slab_t = 0.018;
    let (sy, cyr) = ry_deg.to_radians().sin_cos();
    let place = |lx: f64, ly: f64, lz: f64| -> (f64, f64, f64) {
        (cx + cyr * lx + sy * lz, cy + ly, cz - sy * lx + cyr * lz)
    };

    match front_style {
        KitchenFrontStyle::Flat => {
            b.add_rot_box(cx, cy, cz, pw, ph, slab_t, 0.0, ry_deg, 0.0, panel_mat)?;
        }
        KitchenFrontStyle::Shaker => {
            let stile = (pw * 0.14).min(ph * 0.20).clamp(0.024, 0.050);
            let inner_w = (pw - 2.0 * stile).max(0.02);
            let inner_h = (ph - 2.0 * stile).max(0.02);
            // Recessed center panel
            let (px, py, pz) = place(0.0, 0.0, 0.003);
            b.add_rot_box(
                px,
                py,
                pz,
                inner_w + 0.006,
                inner_h + 0.006,
                0.010,
                0.0,
                ry_deg,
                0.0,
                panel_mat,
            )?;
            // Top & bottom rails
            for sign in [-1.0, 1.0] {
                let (rx, ry, rz) = place(0.0, sign * (ph * 0.5 - stile * 0.5), -0.001);
                b.add_rot_box(rx, ry, rz, pw, stile, slab_t, 0.0, ry_deg, 0.0, panel_mat)?;
            }
            // Left & right stiles
            for sign in [-1.0, 1.0] {
                let (sx, sy_p, sz) = place(sign * (pw * 0.5 - stile * 0.5), 0.0, -0.001);
                b.add_rot_box(
                    sx, sy_p, sz, stile, inner_h, slab_t, 0.0, ry_deg, 0.0, panel_mat,
                )?;
            }
        }
    }

    if handle_style == KitchenHandleStyle::None || pull == PullPlacement::None {
        return Ok(());
    }

    let face_lz = -slab_t * 0.5;
    let edge_inset = (pw * 0.13).clamp(0.026, 0.048);
    let pull_y = if low_pull { -ph * 0.24 } else { ph * 0.18 };
    let (hlx, hly, horiz) = match pull {
        PullPlacement::CenterHorizontal => (0.0, 0.0, true),
        PullPlacement::LeftEdge => (-pw * 0.5 + edge_inset, pull_y, false),
        PullPlacement::RightEdge => (pw * 0.5 - edge_inset, pull_y, false),
        PullPlacement::CenterVertical => (0.0, 0.0, false),
        PullPlacement::None => return Ok(()),
    };

    match handle_style {
        KitchenHandleStyle::Bar => {
            let len = if horiz {
                (pw * 0.30).clamp(0.08, 0.18)
            } else {
                (ph * 0.18).clamp(0.10, 0.20)
            };
            let (bx, by, bz) = place(hlx, hly, face_lz - 0.013);
            if horiz {
                b.add_rot_box(bx, by, bz, len, 0.010, 0.010, 0.0, ry_deg, 0.0, handle_mat)?;
                for s in [-1.0, 1.0] {
                    let (sx, sy_p, sz) = place(hlx + s * len * 0.36, hly, face_lz - 0.006);
                    b.add_rot_box(
                        sx, sy_p, sz, 0.008, 0.008, 0.012, 0.0, ry_deg, 0.0, handle_mat,
                    )?;
                }
            } else {
                b.add_rot_box(bx, by, bz, 0.010, len, 0.010, 0.0, ry_deg, 0.0, handle_mat)?;
                for s in [-1.0, 1.0] {
                    let (sx, sy_p, sz) = place(hlx, hly + s * len * 0.36, face_lz - 0.006);
                    b.add_rot_box(
                        sx, sy_p, sz, 0.008, 0.008, 0.012, 0.0, ry_deg, 0.0, handle_mat,
                    )?;
                }
            }
        }
        KitchenHandleStyle::Knob => {
            let (kx, ky, kz) = place(hlx, hly, face_lz - 0.009);
            b.add_rot_box(
                kx, ky, kz, 0.020, 0.020, 0.014, 0.0, ry_deg, 0.0, handle_mat,
            )?;
        }
        KitchenHandleStyle::None => {}
    }
    Ok(())
}

// ===========================================================================
// 3. Countertop (Constructive Face Generation With Real Cutouts — Zero Booleans)
// ===========================================================================

/// Builds a parametric countertop slab with optional custom polygon outline,
/// edge profile (`Square`, `Beveled`, `Bullnose`), and constructive-face
/// rectangular or rounded-corner through-cutouts.
pub(crate) fn build_countertop(p: &CountertopParams, b: &mut MeshBuilder) -> Result<(), String> {
    let worktop_mat = b.material("worktop", "Worktop", WORKTOP_STONE)?;
    let (outer_mm, shift_mm) = p.centered_outline_mm()?;
    let outer_m: Vec<[f64; 2]> = outer_mm
        .iter()
        .map(|pt| [pt[0] / 1000.0, pt[1] / 1000.0])
        .collect();
    let thickness_m = p.thickness_mm / 1000.0;

    let corner_segs = match p.detail {
        DetailLevel::Simple => 3,
        DetailLevel::Standard => 4,
        DetailLevel::Detailed => 6,
    };

    let mut holes_cw: Vec<Vec<[f64; 2]>> = Vec::with_capacity(p.cutouts.len());
    for cutout in &p.cutouts {
        holes_cw.push(cutout_loop_cw_m(cutout, shift_mm, corner_segs));
    }

    extrude_slab_with_holes(
        b,
        &outer_m,
        &holes_cw,
        0.0,
        thickness_m,
        p.edge_profile,
        &worktop_mat,
    )
}

/// Builds a CW 2D hole loop (in metres, centered local plan coordinates) for a
/// rectangular or rounded-corner cutout.
fn cutout_loop_cw_m(
    cut: &CountertopCutout,
    shift_mm: [f64; 2],
    corner_segs: usize,
) -> Vec<[f64; 2]> {
    let cx = (cut.center_x_mm - shift_mm[0]) / 1000.0;
    let cy = (cut.center_y_mm - shift_mm[1]) / 1000.0;
    let hw = cut.width_mm / 2000.0;
    let hd = cut.depth_mm / 2000.0;
    let r = (cut.corner_radius_mm / 1000.0).clamp(0.0, hw.min(hd) * 0.96);

    if r <= 0.0005 {
        // CW rectangle in 2D plan (+X right, +Y front)
        return vec![
            [cx - hw, cy - hd],
            [cx - hw, cy + hd],
            [cx + hw, cy + hd],
            [cx + hw, cy - hd],
        ];
    }

    // Build CCW rounded rectangle, then reverse to CW.
    let segs = corner_segs.clamp(2, 8);
    let corners = [
        (cx + hw - r, cy - hd + r, -PI * 0.5, 0.0), // bottom-right
        (cx + hw - r, cy + hd - r, 0.0, PI * 0.5),  // top-right
        (cx - hw + r, cy + hd - r, PI * 0.5, PI),   // top-left
        (cx - hw + r, cy - hd + r, PI, PI * 1.5),   // bottom-left
    ];
    let mut pts = Vec::with_capacity(4 * (segs + 1));
    for (kx, ky, a0, a1) in corners {
        for s in 0..=segs {
            let a = a0 + (a1 - a0) * (s as f64) / (segs as f64);
            let pt = [kx + r * a.cos(), ky + r * a.sin()];
            if pts
                .last()
                .is_none_or(|prev: &[f64; 2]| (prev[0] - pt[0]).hypot(prev[1] - pt[1]) > 1e-6)
            {
                pts.push(pt);
            }
        }
    }
    if pts.len() > 2
        && (pts[0][0] - pts[pts.len() - 1][0]).hypot(pts[0][1] - pts[pts.len() - 1][1]) <= 1e-6
    {
        pts.pop();
    }
    // Reverse CCW -> CW for hole orientation
    pts.reverse();
    pts
}

// ===========================================================================
// 4. KitchenSink (Standalone & Shared Recessed Bowl + Rim + Faucet Helper)
// ===========================================================================

/// Builds a standalone parametric kitchen sink (single or double recessed bowl,
/// topmount/undermount/apron-front rim, optional grooved drainboard, and
/// gooseneck/low-arc/none faucet).
pub(crate) fn build_kitchen_sink(p: &KitchenSinkParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let basin_mat = b.material("basin", "Sink Basin", SINK_STEEL)?;
    let faucet_mat = b.material("faucet", "Faucet & Drain", FAUCET_CHROME)?;

    build_sink_assembly(
        b,
        0.0,
        0.0,
        w,
        d,
        0.0,
        h,
        p.bowls,
        p.mount_style,
        p.faucet_style,
        p.drainboard,
        false,
        p.detail,
        &basin_mat,
        &faucet_mat,
    )
}

/// Shared procedural recessed sink builder used by both standalone [`KitchenSinkParams`]
/// and integrated [`KitchenCabinetVariant::SinkBase`] units.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_sink_assembly(
    b: &mut MeshBuilder,
    cx: f64,
    cz: f64,
    w: f64,
    d: f64,
    y0: f64,
    y1: f64,
    bowls: SinkBowlConfig,
    mount_style: SinkMountStyle,
    faucet_style: FaucetStyle,
    drainboard: bool,
    integrated: bool,
    detail: DetailLevel,
    basin_mat: &Arc<ModelMaterial>,
    faucet_mat: &Arc<ModelMaterial>,
) -> Result<(), String> {
    let total_h = (y1 - y0).max(0.08);
    let has_faucet = faucet_style != FaucetStyle::None;
    let rim_h = match mount_style {
        SinkMountStyle::TopMount => 0.010,
        SinkMountStyle::Undermount => 0.006,
        SinkMountStyle::ApronFront => 0.012,
    };
    let deck_y = if integrated {
        // Integrated into SinkBase: rim sits just under top edge y1, faucet stays <= y1.
        y1 - if has_faucet { 0.024 } else { 0.0 }
    } else if has_faucet {
        let bowl_h = (total_h * 0.48).clamp(0.12, 0.23).min(total_h - 0.06);
        y0 + bowl_h
    } else {
        y1
    };

    let bowl_bottom_y = y0;
    let bowl_top_y = (deck_y - rim_h).max(bowl_bottom_y + 0.04);
    let bowl_wall_h = (bowl_top_y - bowl_bottom_y).max(0.04);
    let wall_t = 0.010;

    // Horizontal rim dimensions around the open recessed bowl(s)
    let rim_side = (w * 0.045).clamp(0.022, 0.042);
    let rim_front = match mount_style {
        SinkMountStyle::ApronFront => 0.030,
        _ => (d * 0.075).clamp(0.026, 0.048),
    };
    let rim_back = if has_faucet {
        (d * 0.17).clamp(0.060, 0.095)
    } else {
        (d * 0.08).clamp(0.026, 0.050)
    };

    let z_front = cz - d * 0.5;
    let z_back = cz + d * 0.5;
    let open_z0 = z_front + rim_front;
    let open_z1 = (z_back - rim_back).max(open_z0 + 0.12);
    let open_d = open_z1 - open_z0;
    let open_cz = 0.5 * (open_z0 + open_z1);

    // Optional right-side grooved drainboard
    let drain_w = if drainboard {
        (w * 0.34).clamp(0.18, 0.42)
    } else {
        0.0
    };
    let basin_x0 = cx - w * 0.5 + rim_side;
    let basin_x1 = (cx + w * 0.5 - rim_side - drain_w).max(basin_x0 + 0.16);
    let basin_span_w = basin_x1 - basin_x0;

    // Top perimeter rim strips (constructive frame around open bowl cavity — NEVER blocks interior!)
    let rim_cy = deck_y - rim_h * 0.5;
    // Front rim
    b.add_box(
        cx,
        rim_cy,
        z_front + rim_front * 0.5,
        w,
        rim_h,
        rim_front,
        basin_mat,
    )?;
    // Rear faucet deck rim
    b.add_box(
        cx,
        rim_cy,
        z_back - rim_back * 0.5,
        w,
        rim_h,
        rim_back,
        basin_mat,
    )?;
    // Left rim
    b.add_box(
        cx - w * 0.5 + rim_side * 0.5,
        rim_cy,
        open_cz,
        rim_side,
        rim_h,
        open_d,
        basin_mat,
    )?;
    // Right rim (or full drainboard deck on +X)
    let right_deck_w = rim_side + drain_w;
    b.add_box(
        cx + w * 0.5 - right_deck_w * 0.5,
        rim_cy,
        open_cz,
        right_deck_w,
        rim_h,
        open_d,
        basin_mat,
    )?;

    // Grooved ribs recessed flush into top of drainboard so overall height never exceeds deck_y
    if drainboard && drain_w > 0.12 {
        let ribs = if detail == DetailLevel::Simple { 3 } else { 5 };
        let rib_w = (drain_w - 0.04).max(0.08);
        let rib_cx = cx + w * 0.5 - rim_side - drain_w * 0.5;
        let rib_h = 0.002;
        for i in 0..ribs {
            let frac = (i as f64 + 0.5) / (ribs as f64);
            let rz = open_z0 + 0.03 + frac * (open_d - 0.06);
            b.add_box(
                rib_cx,
                deck_y - rib_h * 0.5,
                rz,
                rib_w,
                rib_h,
                0.008,
                faucet_mat,
            )?;
        }
    }

    // Farmhouse apron-front exposed fascia along -Z
    if mount_style == SinkMountStyle::ApronFront {
        let apron_t = 0.028;
        b.add_box(
            cx,
            bowl_bottom_y + bowl_wall_h * 0.5,
            z_front + apron_t * 0.5,
            w,
            bowl_wall_h,
            apron_t,
            basin_mat,
        )?;
    }

    // Construct open recessed bowl(s): floor + 4 surrounding walls + drain strainer
    let bowl_count = match bowls {
        SinkBowlConfig::Single => 1usize,
        SinkBowlConfig::Double => 2usize,
    };
    let divider_w = if bowl_count == 2 { 0.028 } else { 0.0 };
    if bowl_count == 2 {
        let div_cx = 0.5 * (basin_x0 + basin_x1);
        // Center bridge on top rim between bowls
        b.add_box(div_cx, rim_cy, open_cz, divider_w, rim_h, open_d, basin_mat)?;
    }
    let each_w = (basin_span_w - divider_w * ((bowl_count - 1) as f64)) / (bowl_count as f64);
    let drain_segs = if detail == DetailLevel::Simple { 8 } else { 12 };

    for i in 0..bowl_count {
        let bx0 = basin_x0 + (i as f64) * (each_w + divider_w);
        let bcx = bx0 + each_w * 0.5;
        let floor_t = 0.010;
        // Basin bottom plate
        b.add_box(
            bcx,
            bowl_bottom_y + floor_t * 0.5,
            open_cz,
            each_w + 2.0 * wall_t,
            floor_t,
            open_d + 2.0 * wall_t,
            basin_mat,
        )?;
        // Four basin walls forming a real open hollow basin
        let wall_cy = bowl_bottom_y + floor_t + (bowl_wall_h - floor_t) * 0.5;
        let wall_h = (bowl_wall_h - floor_t).max(0.02);
        // Left & right walls
        b.add_box(
            bx0 - wall_t * 0.5,
            wall_cy,
            open_cz,
            wall_t,
            wall_h,
            open_d + 2.0 * wall_t,
            basin_mat,
        )?;
        b.add_box(
            bx0 + each_w + wall_t * 0.5,
            wall_cy,
            open_cz,
            wall_t,
            wall_h,
            open_d + 2.0 * wall_t,
            basin_mat,
        )?;
        // Front & back walls
        b.add_box(
            bcx,
            wall_cy,
            open_z0 - wall_t * 0.5,
            each_w,
            wall_h,
            wall_t,
            basin_mat,
        )?;
        b.add_box(
            bcx,
            wall_cy,
            open_z1 + wall_t * 0.5,
            each_w,
            wall_h,
            wall_t,
            basin_mat,
        )?;
        // Drain strainer disc at basin bottom
        let drain_r = (each_w.min(open_d) * 0.13).clamp(0.024, 0.042);
        b.add_cyl(
            bcx,
            bowl_bottom_y + floor_t + 0.002,
            open_cz + open_d * 0.08,
            drain_r,
            drain_r,
            0.004,
            drain_segs,
            faucet_mat,
        )?;
    }

    // Faucet & mixer lever on rear deck ledge
    if has_faucet {
        let faucet_x = 0.5 * (basin_x0 + basin_x1);
        let faucet_z = z_back - rim_back * 0.5;
        let avail_h = (y1 - deck_y).max(0.018);
        let f_segs = if detail == DetailLevel::Simple { 6 } else { 8 };

        if integrated || avail_h < 0.055 {
            // Compact low-profile faucet strictly within exterior height y1 (for SinkBase)
            let base_h = (avail_h * 0.65).clamp(0.010, 0.018);
            b.add_cyl(
                faucet_x,
                deck_y + base_h * 0.5,
                faucet_z,
                0.018,
                0.014,
                base_h,
                f_segs,
                faucet_mat,
            )?;
            let spout_r = 0.0055;
            let spout_y = (y1 - spout_r - 0.001).max(deck_y + spout_r);
            let reach = (open_d * 0.36).clamp(0.06, 0.14);
            add_tube_segment(
                b,
                [faucet_x, spout_y, faucet_z],
                [faucet_x, spout_y, faucet_z - reach],
                spout_r,
                f_segs,
                faucet_mat,
            )?;
        } else {
            // Full standalone kitchen faucet rising from deck_y to exact y1!
            let base_r = 0.022;
            let pipe_r = 0.009_f64.min(avail_h * 0.14);
            let base_h = (avail_h * 0.22).clamp(0.014, 0.055).min(avail_h * 0.34);
            // Escutcheon & valve body
            b.add_cyl(
                faucet_x,
                deck_y + 0.004,
                faucet_z,
                base_r * 1.15,
                base_r,
                0.008,
                f_segs,
                faucet_mat,
            )?;
            b.add_cyl(
                faucet_x,
                deck_y + base_h * 0.5,
                faucet_z,
                base_r * 0.72,
                base_r * 0.65,
                base_h,
                f_segs,
                faucet_mat,
            )?;
            // Side mixer lever handle (kept strictly below y1)
            let lever_y = deck_y + base_h * 0.60;
            let lever_h = (avail_h * 0.28)
                .clamp(0.016, 0.048)
                .min((y1 - lever_y - 0.004).max(0.010));
            b.add_hcyl(
                faucet_x + base_r * 0.9,
                lever_y,
                faucet_z,
                0.005,
                0.032,
                true,
                f_segs,
                faucet_mat,
            )?;
            b.add_cyl(
                faucet_x + base_r * 1.3,
                lever_y + lever_h * 0.5,
                faucet_z,
                0.005,
                0.006,
                lever_h,
                f_segs,
                faucet_mat,
            )?;

            let max_reach = (faucet_z - (z_front + 0.05)).max(0.08);
            match faucet_style {
                FaucetStyle::Gooseneck => {
                    let max_arch_r =
                        ((avail_h - pipe_r - base_h).max(0.016) * 0.55).min(max_reach * 0.45);
                    let arch_r = (avail_h * 0.24).clamp(0.014, 0.080).min(max_arch_r);
                    let arch_center_y = (y1 - pipe_r - arch_r).max(deck_y + 0.008);
                    let arch_center_z = faucet_z - arch_r;
                    // Vertical riser up to arch spring line
                    let riser_h = (arch_center_y - deck_y).max(0.012);
                    b.add_cyl(
                        faucet_x,
                        deck_y + riser_h * 0.5,
                        faucet_z,
                        pipe_r,
                        pipe_r,
                        riser_h,
                        f_segs,
                        faucet_mat,
                    )?;
                    // Smooth curved gooseneck arc over basin (4-8 segments)
                    let arc_steps = match detail {
                        DetailLevel::Simple => 4,
                        DetailLevel::Standard => 6,
                        DetailLevel::Detailed => 8,
                    };
                    let mut prev = [faucet_x, arch_center_y, faucet_z];
                    for s in 1..=arc_steps {
                        let theta = PI * (s as f64) / (arc_steps as f64);
                        let py = arch_center_y + arch_r * theta.sin();
                        let pz = arch_center_z + arch_r * theta.cos();
                        let next = [faucet_x, py, pz];
                        add_tube_segment(b, prev, next, pipe_r, f_segs, faucet_mat)?;
                        prev = next;
                    }
                    // Downward aerator nozzle tip
                    let tip_len = (arch_r * 0.55).clamp(0.014, 0.042);
                    let tip_end = [faucet_x, (prev[1] - tip_len).max(deck_y + 0.016), prev[2]];
                    add_tube_segment(b, prev, tip_end, pipe_r * 1.12, f_segs, faucet_mat)?;
                }
                FaucetStyle::LowArc => {
                    let reach = (max_reach * 0.62).clamp(0.08, 0.19);
                    let top_y = (y1 - pipe_r).max(deck_y + base_h * 0.85 + 0.008);
                    let p0 = [faucet_x, deck_y + base_h * 0.85, faucet_z];
                    let p1 = [faucet_x, top_y, faucet_z - reach * 0.82];
                    let p2 = [
                        faucet_x,
                        (top_y - 0.018).max(deck_y + 0.016),
                        faucet_z - reach,
                    ];
                    add_tube_segment(b, p0, p1, pipe_r, f_segs, faucet_mat)?;
                    add_tube_segment(b, p1, p2, pipe_r * 1.08, f_segs, faucet_mat)?;
                }
                FaucetStyle::None => {}
            }
        }
    }

    Ok(())
}

/// Emits a closed cylindrical tube segment connecting arbitrary 3D points `p0` → `p1`
/// with strictly outward-facing radial and end-cap normals.
fn add_tube_segment(
    b: &mut MeshBuilder,
    p0: [f64; 3],
    p1: [f64; 3],
    radius: f64,
    segs: usize,
    mat: &Arc<ModelMaterial>,
) -> Result<(), String> {
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let dz = p1[2] - p0[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt();
    if len <= 1e-6 || radius <= 1e-6 {
        return Ok(());
    }
    let segs = segs.clamp(6, 16);
    b.charge_part(segs * 4)?;
    let axis = [dx / len, dy / len, dz / len];
    let helper = if axis[0].abs() < 0.8 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let ux = axis[1] * helper[2] - axis[2] * helper[1];
    let uy = axis[2] * helper[0] - axis[0] * helper[2];
    let uz = axis[0] * helper[1] - axis[1] * helper[0];
    let u_len = (ux * ux + uy * uy + uz * uz).sqrt().max(1e-12);
    let u = [ux / u_len, uy / u_len, uz / u_len];
    let v = [
        axis[1] * u[2] - axis[2] * u[1],
        axis[2] * u[0] - axis[0] * u[2],
        axis[0] * u[1] - axis[1] * u[0],
    ];

    let ring_pt = |base: [f64; 3], ang: f64| -> [f64; 3] {
        let (ca, sa) = (ang.cos(), ang.sin());
        [
            base[0] + radius * (ca * u[0] + sa * v[0]),
            base[1] + radius * (ca * u[1] + sa * v[1]),
            base[2] + radius * (ca * u[2] + sa * v[2]),
        ]
    };
    for i in 0..segs {
        let j = (i + 1) % segs;
        let a0 = 2.0 * PI * (i as f64) / (segs as f64);
        let a1 = 2.0 * PI * (j as f64) / (segs as f64);
        let q00 = ring_pt(p0, a0);
        let q01 = ring_pt(p0, a1);
        let q10 = ring_pt(p1, a0);
        let q11 = ring_pt(p1, a1);
        // Side faces (outward radial)
        b.push_tri(q00, q01, q11, mat);
        b.push_tri(q00, q11, q10, mat);
        // End caps
        b.push_tri(p1, q10, q11, mat);
        b.push_tri(p0, q01, q00, mat);
    }
    Ok(())
}

// ===========================================================================
// 5. Constructive Polygon-With-Holes Extrusion Engine (Pure Rust, Zero Booleans)
// ===========================================================================

/// Extrudes a CCW 2D plan polygon (`+X` right, `+Y` front -> 3D `Z = -y`) with
/// zero or more strictly interior CW hole loops from `y0` to `y1`, applying the
/// requested outer edge profile (`Square`, `Beveled`, `Bullnose`) while keeping
/// every inner cutout strictly open through the entire slab thickness.
fn extrude_slab_with_holes(
    b: &mut MeshBuilder,
    outer_ccw: &[[f64; 2]],
    holes_cw: &[Vec<[f64; 2]>],
    y0: f64,
    y1: f64,
    edge_profile: CountertopEdgeProfile,
    mat: &Arc<ModelMaterial>,
) -> Result<(), String> {
    let thickness = y1 - y0;
    if outer_ccw.len() < 3 || thickness <= 1e-6 {
        return Ok(());
    }

    // Build outer profile rings from bottom (y0) to top (y1).
    let rings: Vec<(f64, Vec<[f64; 2]>)> = match edge_profile {
        CountertopEdgeProfile::Square => {
            vec![(y0, outer_ccw.to_vec()), (y1, outer_ccw.to_vec())]
        }
        CountertopEdgeProfile::Beveled => {
            let bev = (thickness * 0.25).clamp(0.002, 0.006);
            let top_ring = offset_polygon_inward_ccw(outer_ccw, bev);
            vec![
                (y0, outer_ccw.to_vec()),
                (y1 - bev, outer_ccw.to_vec()),
                (y1, top_ring),
            ]
        }
        CountertopEdgeProfile::Bullnose => {
            let r = (thickness * 0.32).clamp(0.002, 0.008);
            let mid_inset = offset_polygon_inward_ccw(outer_ccw, r * 0.28);
            let cap_inset = offset_polygon_inward_ccw(outer_ccw, r);
            vec![
                (y0, cap_inset.clone()),
                (y0 + thickness * 0.16, mid_inset.clone()),
                (y0 + thickness * 0.50, outer_ccw.to_vec()),
                (y1 - thickness * 0.16, mid_inset),
                (y1, cap_inset),
            ]
        }
    };

    let (bot_y, ref bot_outer) = rings[0];
    let (top_y, ref top_outer) = rings[rings.len() - 1];

    // Constructive 2D triangulation for bottom face (y0) and top face (y1) with holes!
    let (bot_pts, bot_tris) = triangulate_polygon_with_holes(bot_outer, holes_cw)?;
    let (top_pts, top_tris) = if top_outer == bot_outer {
        (bot_pts.clone(), bot_tris.clone())
    } else {
        triangulate_polygon_with_holes(top_outer, holes_cw)?
    };

    let hole_edges: usize = holes_cw.iter().map(Vec::len).sum();
    let outer_bands = rings.len() - 1;
    let est_tris =
        bot_tris.len() + top_tris.len() + outer_bands * outer_ccw.len() * 2 + hole_edges * 2;
    b.charge_part(est_tris)?;

    let to_3d = |p: [f64; 2], y: f64| -> [f64; 3] { [p[0], y, -p[1]] };

    // Top face (+Y outward normal): CCW 2D triangle maps directly to +Y normal in 3D (X=x, Z=-y).
    for [i0, i1, i2] in &top_tris {
        b.push_tri(
            to_3d(top_pts[*i0], top_y),
            to_3d(top_pts[*i1], top_y),
            to_3d(top_pts[*i2], top_y),
            mat,
        );
    }
    // Bottom face (-Y outward normal): reverse winding.
    for [i0, i1, i2] in &bot_tris {
        b.push_tri(
            to_3d(bot_pts[*i0], bot_y),
            to_3d(bot_pts[*i2], bot_y),
            to_3d(bot_pts[*i1], bot_y),
            mat,
        );
    }

    // Outer perimeter wall bands (strictly outward normals)
    let m = outer_ccw.len();
    for band in 0..outer_bands {
        let (ya, ref pa) = rings[band];
        let (yb, ref pb) = rings[band + 1];
        for i in 0..m {
            let j = (i + 1) % m;
            let b0 = to_3d(pa[i], ya);
            let b1 = to_3d(pa[j], ya);
            let t0 = to_3d(pb[i], yb);
            let t1 = to_3d(pb[j], yb);
            b.push_tri(b0, b1, t1, mat);
            b.push_tri(b0, t1, t0, mat);
        }
    }

    // Inner cutout vertical walls (holes are CW in 2D -> same quad winding faces INTO hole = OUTWARD from solid!)
    for hole in holes_cw {
        let hm = hole.len();
        for i in 0..hm {
            let j = (i + 1) % hm;
            let b0 = to_3d(hole[i], bot_y);
            let b1 = to_3d(hole[j], bot_y);
            let t0 = to_3d(hole[i], top_y);
            let t1 = to_3d(hole[j], top_y);
            b.push_tri(b0, b1, t1, mat);
            b.push_tri(b0, t1, t0, mat);
        }
    }

    Ok(())
}

/// Computes a safe inward parallel-offset polygon for a simple CCW 2D polygon
/// (handles both convex and concave reflex corners without miter blowup).
fn offset_polygon_inward_ccw(poly: &[[f64; 2]], inset: f64) -> Vec<[f64; 2]> {
    let n = poly.len();
    if n < 3 || inset <= 1e-7 {
        return poly.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let prev = poly[(i + n - 1) % n];
        let curr = poly[i];
        let next = poly[(i + 1) % n];
        let e1 = [curr[0] - prev[0], curr[1] - prev[1]];
        let e2 = [next[0] - curr[0], next[1] - curr[1]];
        let l1 = e1[0].hypot(e1[1]).max(1e-9);
        let l2 = e2[0].hypot(e2[1]).max(1e-9);
        let u1 = [e1[0] / l1, e1[1] / l1];
        let u2 = [e2[0] / l2, e2[1] / l2];
        // Left-hand inward unit normals for CCW edges
        let n1 = [-u1[1], u1[0]];
        let n2 = [-u2[1], u2[0]];
        let bx = n1[0] + n2[0];
        let by = n1[1] + n2[1];
        let denom = (1.0 + n1[0] * n2[0] + n1[1] * n2[1]).max(0.25);
        let scale = (inset / denom).min(inset * 2.5);
        let mut ox = bx * scale;
        let mut oy = by * scale;
        let max_disp = 0.35 * l1.min(l2);
        let disp = ox.hypot(oy);
        if disp > max_disp && disp > 1e-9 {
            ox *= max_disp / disp;
            oy *= max_disp / disp;
        }
        out.push([curr[0] + ox, curr[1] + oy]);
    }
    out
}

type Triangulated2D = (Vec<[f64; 2]>, Vec<[usize; 3]>);

/// Triangulates a simple CCW outer polygon with zero or more disjoint strictly
/// interior CW hole polygons using Eberly's hole-bridging + ear-clipping.
/// Returns `(vertex_pool, ccw_triangle_indices)`.
fn triangulate_polygon_with_holes(
    outer_ccw: &[[f64; 2]],
    holes_cw: &[Vec<[f64; 2]>],
) -> Result<Triangulated2D, String> {
    let mut ring: Vec<[f64; 2]> = outer_ccw.to_vec();

    // Sort holes by maximum X descending so each rightward bridge ray only sees
    // the already-merged outer ring and never crosses an unmerged hole.
    let mut ordered_holes: Vec<(&[[f64; 2]], usize, f64)> = holes_cw
        .iter()
        .filter(|h| h.len() >= 3)
        .map(|h| {
            let (m_idx, m_pt) = h
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])))
                .unwrap();
            (h.as_slice(), m_idx, m_pt[0])
        })
        .collect();
    ordered_holes.sort_by(|a, b| b.2.total_cmp(&a.2));

    for (hole, m_idx, _) in ordered_holes {
        let m_pt = hole[m_idx];
        let bridge_idx = find_visible_bridge_vertex(&ring, m_pt)?;
        // Splice hole (already CW) into `ring` at `bridge_idx`:
        // ... ring[bridge_idx] -> hole[m_idx] -> hole[m_idx+1] -> ... -> hole[m_idx] -> ring[bridge_idx] ...
        let mut next_ring = Vec::with_capacity(ring.len() + hole.len() + 2);
        next_ring.extend_from_slice(&ring[..=bridge_idx]);
        for k in 0..=hole.len() {
            next_ring.push(hole[(m_idx + k) % hole.len()]);
        }
        next_ring.extend_from_slice(&ring[bridge_idx..]);
        ring = next_ring;
    }

    let tris = ear_clip_ccw(&ring)?;
    Ok((ring, tris))
}

fn orient_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// True when `query` lies within the interior angular sector of CCW polygon
/// vertex `ring[k]` (needed when a previous hole bridge duplicated a vertex).
fn in_interior_cone(ring: &[[f64; 2]], k: usize, query: [f64; 2]) -> bool {
    let n = ring.len();
    let prev = ring[(k + n - 1) % n];
    let curr = ring[k];
    let next = ring[(k + 1) % n];
    let eps = 1e-11;
    let turn = orient_2d(prev, curr, next);
    if turn >= -eps {
        // Convex (or straight) vertex: interior is left of both prev->curr and curr->next.
        orient_2d(prev, curr, query) >= -eps && orient_2d(curr, next, query) >= -eps
    } else {
        // Reflex vertex: interior is everything outside the exterior wedge.
        orient_2d(prev, curr, query) >= -eps || orient_2d(curr, next, query) >= -eps
    }
}

/// Finds a mutually visible vertex index in `ring` for the rightmost hole vertex `m`
/// via Eberly's horizontal +X ray intersection + reflex-vertex triangle test.
fn find_visible_bridge_vertex(ring: &[[f64; 2]], m: [f64; 2]) -> Result<usize, String> {
    let n = ring.len();
    let eps = 1e-10;

    // 1. Cast horizontal ray from `m` in +X direction against all edges of `ring`.
    let mut best_x = f64::INFINITY;
    let mut hit_edge: Option<(usize, usize)> = None;
    let mut exact_vertex: Option<usize> = None;

    for i in 0..n {
        let j = (i + 1) % n;
        let a = ring[i];
        let b_pt = ring[j];

        // Direct ray hit on vertex `a` strictly to the right of `m`.
        if (a[1] - m[1]).abs() <= eps
            && a[0] > m[0] + eps
            && a[0] < best_x - eps
            && in_interior_cone(ring, i, m)
        {
            best_x = a[0];
            exact_vertex = Some(i);
            hit_edge = None;
        }

        // Upward edge straddling m[1] (interior lies on -X side of edge for CCW ring).
        if a[1] <= m[1] + eps && b_pt[1] >= m[1] - eps && (b_pt[1] - a[1]) > eps {
            let t = ((m[1] - a[1]) / (b_pt[1] - a[1])).clamp(0.0, 1.0);
            let x_int = a[0] + t * (b_pt[0] - a[0]);
            if x_int > m[0] + eps && x_int < best_x - eps {
                best_x = x_int;
                hit_edge = Some((i, j));
                exact_vertex = None;
            }
        }
    }

    if let Some(v_idx) = exact_vertex {
        return Ok(v_idx);
    }

    let (e_i, e_j) = hit_edge.ok_or_else(|| {
        "countertop cutout could not locate visible outer boundary vertex".to_owned()
    })?;
    let a = ring[e_i];
    let b_pt = ring[e_j];
    let p_idx = if a[0] > b_pt[0] + eps {
        e_i
    } else if b_pt[0] > a[0] + eps {
        e_j
    } else if (a[1] - m[1]).abs() <= (b_pt[1] - m[1]).abs() {
        e_i
    } else {
        e_j
    };
    let p_pt = ring[p_idx];
    let i_pt = [best_x, m[1]];

    // 2. Check all reflex vertices of `ring` inside triangle (m, i_pt, p_pt).
    let mut best_reflex: Option<(usize, f64, f64)> = None;
    let tri_sign = orient_2d(m, i_pt, p_pt);

    if tri_sign.abs() > eps {
        for r_idx in 0..n {
            let r = ring[r_idx];
            if (r[0] - p_pt[0]).hypot(r[1] - p_pt[1]) <= eps
                || (r[0] - m[0]).hypot(r[1] - m[1]) <= eps
            {
                continue;
            }
            // Only reflex vertices can obstruct visibility of `p_pt`.
            let prev = ring[(r_idx + n - 1) % n];
            let next = ring[(r_idx + 1) % n];
            if orient_2d(prev, r, next) >= -eps {
                continue;
            }
            if !point_in_triangle_any_winding(r, m, i_pt, p_pt, eps) {
                continue;
            }
            if !in_interior_cone(ring, r_idx, m) {
                continue;
            }
            let dx = r[0] - m[0];
            let dy = r[1] - m[1];
            let dist = dx.hypot(dy);
            let angle = dy.abs().atan2(dx.max(0.0));
            let better = match best_reflex {
                None => true,
                Some((_, best_ang, best_dist)) => {
                    angle < best_ang - 1e-9
                        || ((angle - best_ang).abs() <= 1e-9 && dist < best_dist)
                }
            };
            if better {
                best_reflex = Some((r_idx, angle, dist));
            }
        }
    }

    if let Some((r_idx, _, _)) = best_reflex {
        return Ok(r_idx);
    }

    // Pick the occurrence of `p_pt` whose angular cone sees `m` (handles duplicate bridge vertices).
    if in_interior_cone(ring, p_idx, m) {
        return Ok(p_idx);
    }
    for (idx, pt) in ring.iter().enumerate() {
        if (pt[0] - p_pt[0]).hypot(pt[1] - p_pt[1]) <= eps && in_interior_cone(ring, idx, m) {
            return Ok(idx);
        }
    }
    Ok(p_idx)
}

fn point_in_triangle_any_winding(
    p: [f64; 2],
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    eps: f64,
) -> bool {
    let o1 = orient_2d(a, b, p);
    let o2 = orient_2d(b, c, p);
    let o3 = orient_2d(c, a, p);
    let has_neg = o1 < -eps || o2 < -eps || o3 < -eps;
    let has_pos = o1 > eps || o2 > eps || o3 > eps;
    !(has_neg && has_pos)
}

fn point_in_ccw_triangle(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2], eps: f64) -> bool {
    orient_2d(a, b, p) >= -eps && orient_2d(b, c, p) >= -eps && orient_2d(c, a, p) >= -eps
}

/// Ear-clips a weakly-simple CCW 2D polygon (including zero-width hole bridges)
/// into CCW triangles referencing indices in `pts`.
fn ear_clip_ccw(pts: &[[f64; 2]]) -> Result<Vec<[usize; 3]>, String> {
    let n = pts.len();
    if n < 3 {
        return Err("cannot triangulate polygon with fewer than 3 vertices".into());
    }
    let mut active: Vec<usize> = (0..n).collect();
    let mut tris = Vec::with_capacity(n - 2);
    let eps = 1e-11;
    let coord_eps = 1e-9;

    let mut guard = n * n + 16;
    while active.len() > 3 {
        if guard == 0 {
            return Err("countertop polygon triangulation failed to converge".into());
        }
        guard -= 1;

        let m = active.len();
        let mut clipped = false;

        // First prune zero-area collinear spikes (e.g. collapsed bridge tails)
        for i in 0..m {
            let i_prev = active[(i + m - 1) % m];
            let i_curr = active[i];
            let i_next = active[(i + 1) % m];
            let a = pts[i_prev];
            let b_pt = pts[i_curr];
            let c = pts[i_next];
            if (b_pt[0] - a[0]).hypot(b_pt[1] - a[1]) <= coord_eps
                || (c[0] - b_pt[0]).hypot(c[1] - b_pt[1]) <= coord_eps
                || (c[0] - a[0]).hypot(c[1] - a[1]) <= coord_eps
            {
                active.remove(i);
                clipped = true;
                break;
            }
        }
        if clipped {
            continue;
        }

        // Standard strict CCW ear pass
        for i in 0..m {
            let i_prev = active[(i + m - 1) % m];
            let i_curr = active[i];
            let i_next = active[(i + 1) % m];
            let a = pts[i_prev];
            let b_pt = pts[i_curr];
            let c = pts[i_next];
            if orient_2d(a, b_pt, c) <= eps {
                continue;
            }
            let mut contains_other = false;
            for &idx in &active {
                if idx == i_prev || idx == i_curr || idx == i_next {
                    continue;
                }
                let q = pts[idx];
                // Skip duplicate bridge vertex coordinates coinciding with triangle corners.
                if (q[0] - a[0]).hypot(q[1] - a[1]) <= coord_eps
                    || (q[0] - b_pt[0]).hypot(q[1] - b_pt[1]) <= coord_eps
                    || (q[0] - c[0]).hypot(q[1] - c[1]) <= coord_eps
                {
                    continue;
                }
                if point_in_ccw_triangle(q, a, b_pt, c, eps) {
                    contains_other = true;
                    break;
                }
            }
            if !contains_other {
                tris.push([i_prev, i_curr, i_next]);
                active.remove(i);
                clipped = true;
                break;
            }
        }

        // Fallback pass for near-collinear boundary vertices
        if !clipped {
            for i in 0..m {
                let i_prev = active[(i + m - 1) % m];
                let i_curr = active[i];
                let i_next = active[(i + 1) % m];
                if orient_2d(pts[i_prev], pts[i_curr], pts[i_next]) >= -1e-9 {
                    if orient_2d(pts[i_prev], pts[i_curr], pts[i_next]) > eps {
                        tris.push([i_prev, i_curr, i_next]);
                    }
                    active.remove(i);
                    clipped = true;
                    break;
                }
            }
        }
        if !clipped {
            return Err("countertop polygon triangulation encountered non-ear loop".into());
        }
    }

    if active.len() == 3 && orient_2d(pts[active[0]], pts[active[1]], pts[active[2]]) > eps {
        tris.push([active[0], active[1], active[2]]);
    }
    Ok(tris)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parametric::{build_triangles, materials, mesh, preview, thumbnail};
    use crate::Triangle;
    use domowik_format::{
        appearance::RgbColor, AutoCount, CutoutKind, ParametricAsset,
        CORNER_CABINET_MATERIAL_SLOTS, COUNTERTOP_MATERIAL_SLOTS, KITCHEN_CABINET_MATERIAL_SLOTS,
        KITCHEN_SINK_MATERIAL_SLOTS,
    };
    use std::collections::BTreeMap;

    /// Vertical ray-triangle intersection at horizontal point `(rx, rz)`.
    /// Returns `(hit_y, unit_normal)` when the ray hits the triangle.
    fn vertical_ray_hits_triangle(rx: f64, rz: f64, tri: &Triangle) -> Option<(f64, [f64; 3])> {
        let [a, b, c] = tri.points;
        // Project onto XZ plane for barycentric test
        let denom = (b[2] - c[2]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[2] - c[2]);
        if denom.abs() < 1e-12 {
            return None; // vertical wall triangle
        }
        let u = ((b[2] - c[2]) * (rx - c[0]) + (c[0] - b[0]) * (rz - c[2])) / denom;
        let v = ((c[2] - a[2]) * (rx - c[0]) + (a[0] - c[0]) * (rz - c[2])) / denom;
        let w = 1.0 - u - v;
        if u < -1e-7 || v < -1e-7 || w < -1e-7 {
            return None;
        }
        let y = u * a[1] + v * b[1] + w * c[1];
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        if len < 1e-12 {
            return None;
        }
        Some((y, [nx / len, ny / len, nz / len]))
    }

    fn vertical_hits(tris: &[Triangle], rx: f64, rz: f64) -> Vec<(f64, [f64; 3])> {
        tris.iter()
            .filter_map(|t| vertical_ray_hits_triangle(rx, rz, t))
            .collect()
    }

    fn signed_mesh_volume(tris: &[Triangle]) -> f64 {
        let mut vol6 = 0.0;
        for t in tris {
            let [a, b, c] = t.points;
            let cx = b[1] * c[2] - b[2] * c[1];
            let cy = b[2] * c[0] - b[0] * c[2];
            let cz = b[0] * c[1] - b[1] * c[0];
            vol6 += a[0] * cx + a[1] * cy + a[2] * cz;
        }
        vol6 / 6.0
    }

    #[test]
    fn countertop_cutouts_are_geometrically_open_through_slab_with_outward_normals() {
        // Test rectangular cooktop cutout, rounded sink cutout, dual cutouts, and
        // custom L-shaped polygon outline across Square / Beveled / Bullnose profiles.
        let cases = vec![
            (
                "single-rounded-sink-beveled",
                CountertopParams {
                    width_mm: 1800.0,
                    depth_mm: 620.0,
                    thickness_mm: 40.0,
                    outline_mm: None,
                    edge_profile: CountertopEdgeProfile::Beveled,
                    cutouts: vec![CountertopCutout {
                        kind: CutoutKind::Sink,
                        center_x_mm: 0.0,
                        center_y_mm: 0.0,
                        width_mm: 760.0,
                        depth_mm: 450.0,
                        corner_radius_mm: 35.0,
                    }],
                    detail: DetailLevel::Standard,
                },
                vec![[0.0, 0.0], [0.25, -0.10], [-0.25, 0.10]], // open interior sample points (x_m, z_m)
                vec![[-0.82, 0.0], [0.82, 0.0], [0.0, -0.28], [0.0, 0.28]], // solid rim points
            ),
            (
                "dual-sink-and-cooktop-bullnose",
                CountertopParams {
                    width_mm: 3000.0,
                    depth_mm: 650.0,
                    thickness_mm: 40.0,
                    outline_mm: None,
                    edge_profile: CountertopEdgeProfile::Bullnose,
                    cutouts: vec![
                        CountertopCutout {
                            kind: CutoutKind::Sink,
                            center_x_mm: -700.0,
                            center_y_mm: 0.0,
                            width_mm: 760.0,
                            depth_mm: 440.0,
                            corner_radius_mm: 25.0,
                        },
                        CountertopCutout {
                            kind: CutoutKind::Cooktop,
                            center_x_mm: 700.0,
                            center_y_mm: 0.0,
                            width_mm: 580.0,
                            depth_mm: 490.0,
                            corner_radius_mm: 0.0,
                        },
                    ],
                    detail: DetailLevel::Detailed,
                },
                vec![[-0.70, 0.0], [0.70, 0.0]],
                vec![[0.0, 0.0], [-1.42, 0.0], [1.42, 0.0]],
            ),
            (
                "custom-l-outline-with-sink-cutout",
                CountertopParams::from_outline(
                    vec![
                        [-1200.0, -900.0],
                        [1200.0, -900.0],
                        [1200.0, -280.0],
                        [-580.0, -280.0],
                        [-580.0, 900.0],
                        [-1200.0, 900.0],
                    ],
                    40.0,
                    CountertopEdgeProfile::Square,
                    vec![CountertopCutout {
                        kind: CutoutKind::Sink,
                        center_x_mm: 350.0,
                        center_y_mm: -590.0,
                        width_mm: 700.0,
                        depth_mm: 420.0,
                        corner_radius_mm: 24.0,
                    }],
                )
                .expect("valid L outline countertop"),
                // Plan (350, -590) -> 3D (0.35, +0.59); open L-notch (600, 400) -> 3D (0.60, -0.40)
                vec![[0.35, 0.59], [0.60, -0.40]],
                // Solid left wing (-890, 300) -> 3D (-0.89, -0.30); solid back-left (-900, -600) -> (-0.90, 0.60)
                vec![[-0.89, -0.30], [-0.90, 0.60]],
            ),
        ];

        for (label, params, open_pts, solid_pts) in cases {
            let spec = ParametricAsset::countertop(params.clone(), None);
            let tris = build_triangles(&spec).unwrap_or_else(|e| panic!("{label}: {e}"));
            assert!(
                tris.len() < 2000,
                "{label}: triangle budget exceeded ({})",
                tris.len()
            );
            // Strictly positive enclosed signed volume proves consistent outward normals!
            let vol = signed_mesh_volume(&tris);
            assert!(
                vol > 1e-4,
                "{label}: expected positive outward-normal volume, got {vol}"
            );

            // Every ray through a cutout (or L-notch) MUST pass cleanly through with ZERO hits!
            for [rx, rz] in open_pts {
                let hits = vertical_hits(&tris, rx, rz);
                assert!(
                    hits.is_empty(),
                    "{label}: expected open through-cutout at ({rx}, {rz}), got {hits:?}"
                );
            }

            // Every ray through the solid countertop rim MUST hit both top (+Y) and bottom (-Y)!
            let t_m = params.thickness_mm / 1000.0;
            for [rx, rz] in solid_pts {
                let hits = vertical_hits(&tris, rx, rz);
                let top_hit = hits
                    .iter()
                    .find(|(y, n)| (y - t_m).abs() < 1e-4 && n[1] > 0.99);
                let bot_hit = hits.iter().find(|(y, n)| y.abs() < 1e-4 && n[1] < -0.99);
                assert!(
                    top_hit.is_some() && bot_hit.is_some(),
                    "{label}: solid rim at ({rx}, {rz}) missing top/bottom hit: {hits:?}"
                );
            }

            // Check inner cutout wall normals point horizontally INWARD into the first cutout!
            let (_, shift) = params.centered_outline_mm().unwrap();
            let c0 = &params.cutouts[0];
            let cx = (c0.center_x_mm - shift[0]) / 1000.0;
            let cz = -(c0.center_y_mm - shift[1]) / 1000.0;
            let mut inner_wall_count = 0usize;
            for tri in &tris {
                let [a, b, c] = tri.points;
                let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let n = [
                    e1[1] * e2[2] - e1[2] * e2[1],
                    e1[2] * e2[0] - e1[0] * e2[2],
                    e1[0] * e2[1] - e1[1] * e2[0],
                ];
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                if len < 1e-12 || (n[1] / len).abs() > 0.1 {
                    continue; // not a vertical wall
                }
                let mid = [(a[0] + b[0] + c[0]) / 3.0, (a[2] + b[2] + c[2]) / 3.0];
                let dx = cx - mid[0];
                let dz = cz - mid[1];
                let hw = c0.width_mm / 2000.0 + 0.005;
                let hd = c0.depth_mm / 2000.0 + 0.005;
                if dx.abs() <= hw && dz.abs() <= hd {
                    // Dot of wall normal with vector toward cutout center must be POSITIVE!
                    let dot = (n[0] * dx + n[2] * dz) / len;
                    assert!(
                        dot > 0.0,
                        "{label}: inner cutout wall normal inverted at {mid:?}: n={n:?}"
                    );
                    inner_wall_count += 1;
                }
            }
            assert!(
                inner_wall_count >= 8,
                "{label}: expected >= 8 inner cutout wall triangles, got {inner_wall_count}"
            );

            let mats = materials(&spec).unwrap();
            assert_eq!(
                mats.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(),
                COUNTERTOP_MATERIAL_SLOTS
            );
        }
    }

    #[test]
    fn sink_base_has_open_top_clearance_and_kitchen_sink_has_hollow_recessed_bowls() {
        // 1. Bare SinkBase (sink_bowls = None) leaves the top sink cavity completely unobstructed!
        let bare_sink_base = ParametricAsset::kitchen_cabinet(
            KitchenCabinetParams {
                width_mm: 900.0,
                depth_mm: 600.0,
                height_mm: 900.0,
                variant: KitchenCabinetVariant::SinkBase,
                sink_bowls: None,
                ..Default::default()
            },
            None,
        );
        let tris = build_triangles(&bare_sink_base).unwrap();
        assert!(tris.len() < 2000);
        // Vertical ray through the center of the top sink cutout must NOT hit any top deck or worktop
        // above the bottom carcass floor deck (y ~= 0.118 m)!
        let center_hits = vertical_hits(&tris, 0.0, 0.0);
        assert!(
            center_hits.iter().all(|(y, _)| *y < 0.15),
            "SinkBase center cavity must have open top clearance, found hits: {center_hits:?}"
        );
        // Surrounding worktop rim at left side (-0.42, 0.0) hits y = 0.90 m!
        let rim_hits = vertical_hits(&tris, -0.42, 0.0);
        assert!(
            rim_hits
                .iter()
                .any(|(y, n)| (y - 0.90).abs() < 1e-3 && n[1] > 0.99),
            "SinkBase perimeter worktop rim missing at (-0.42, 0.0): {rim_hits:?}"
        );

        // 2. Standalone double-bowl KitchenSink has two genuinely hollow recessed bowls!
        let sink = ParametricAsset::kitchen_sink(
            KitchenSinkParams {
                width_mm: 860.0,
                depth_mm: 500.0,
                height_mm: 450.0,
                bowls: SinkBowlConfig::Double,
                mount_style: SinkMountStyle::TopMount,
                faucet_style: FaucetStyle::Gooseneck,
                drainboard: false,
                detail: DetailLevel::Standard,
            },
            None,
        );
        let sink_tris = build_triangles(&sink).unwrap();
        assert!(sink_tris.len() < 2000);
        assert!(signed_mesh_volume(&sink_tris) > 1e-5);
        // Inside left bowl (x = -0.18, z = -0.02): top surface hit is the RECESSED floor (~0.01 m), NOT rim (~0.21 m)!
        let left_bowl_hits = vertical_hits(&sink_tris, -0.18, -0.02);
        let max_bowl_y = left_bowl_hits
            .iter()
            .map(|(y, _)| *y)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            max_bowl_y > 0.005 && max_bowl_y < 0.04,
            "expected recessed hollow bowl floor near y=0.01 m, got max_y={max_bowl_y} ({left_bowl_hits:?})"
        );
        // Center divider bridge (x = 0.0, z = -0.02) sits up at rim deck height (~0.21 m)!
        let div_hits = vertical_hits(&sink_tris, 0.0, -0.02);
        assert!(
            div_hits.iter().any(|(y, _)| *y > 0.16 && *y < 0.25),
            "expected center divider rim between double bowls: {div_hits:?}"
        );
        let sink_mats: Vec<String> = materials(&sink)
            .unwrap()
            .into_iter()
            .map(|m| m.key)
            .collect();
        for key in &sink_mats {
            assert!(
                KITCHEN_SINK_MATERIAL_SLOTS.contains(&key.as_str()),
                "unexpected kitchen-sink material slot: {key}"
            );
        }
    }

    #[test]
    fn kitchen_archetypes_exhaustive_bounds_triangle_budget_and_material_slot_validation() {
        let mut cases: Vec<ParametricAsset> = Vec::new();
        for variant in [
            KitchenCabinetVariant::Base,
            KitchenCabinetVariant::Upper,
            KitchenCabinetVariant::Tall,
            KitchenCabinetVariant::SinkBase,
            KitchenCabinetVariant::Island,
        ] {
            let (wr, dr, hr) = KitchenCabinetParams {
                variant,
                ..Default::default()
            }
            .variant_bounds_mm();
            for front in [KitchenFrontStyle::Shaker, KitchenFrontStyle::Flat] {
                for handle in [
                    KitchenHandleStyle::Bar,
                    KitchenHandleStyle::Knob,
                    KitchenHandleStyle::None,
                ] {
                    for &(w, d, h) in &[
                        (wr[0], dr[0], hr[0]),
                        (
                            (wr[0] + wr[1]) * 0.5,
                            (dr[0] + dr[1]) * 0.5,
                            (hr[0] + hr[1]) * 0.5,
                        ),
                        (wr[1], dr[1], hr[1]),
                    ] {
                        let sink_bowls = if variant == KitchenCabinetVariant::SinkBase {
                            Some(SinkBowlConfig::Single)
                        } else {
                            None
                        };
                        cases.push(ParametricAsset::kitchen_cabinet(
                            KitchenCabinetParams {
                                width_mm: w,
                                depth_mm: d,
                                height_mm: h,
                                variant,
                                front_style: front,
                                door_count: AutoCount::Auto,
                                drawer_count: AutoCount::Auto,
                                toe_kick_height_mm: if variant == KitchenCabinetVariant::Upper {
                                    0.0
                                } else {
                                    100.0
                                },
                                toe_kick_inset_mm: if variant == KitchenCabinetVariant::Upper {
                                    0.0
                                } else {
                                    70.0
                                },
                                handle_style: handle,
                                has_worktop: None,
                                sink_bowls,
                                detail: DetailLevel::Standard,
                            },
                            None,
                        ));
                    }
                }
            }
        }
        // Corner cabinets: LCorner & Diagonal × Base & Upper × Left & Right × aspect ratios
        for style in [CornerCabinetStyle::LCorner, CornerCabinetStyle::Diagonal] {
            for mount in [CornerCabinetMount::Base, CornerCabinetMount::Upper] {
                for handing in [Handing::Left, Handing::Right] {
                    for front in [KitchenFrontStyle::Shaker, KitchenFrontStyle::Flat] {
                        for handle in [
                            KitchenHandleStyle::Bar,
                            KitchenHandleStyle::Knob,
                            KitchenHandleStyle::None,
                        ] {
                            let (w, d, h) = match mount {
                                CornerCabinetMount::Base => (1050.0, 900.0, 900.0),
                                CornerCabinetMount::Upper => (650.0, 600.0, 720.0),
                            };
                            cases.push(ParametricAsset::corner_cabinet(
                                CornerCabinetParams {
                                    width_mm: w,
                                    depth_mm: d,
                                    height_mm: h,
                                    style,
                                    mount,
                                    handing,
                                    run_depth_mm: None,
                                    front_style: front,
                                    handle_style: handle,
                                    toe_kick_height_mm: if mount == CornerCabinetMount::Upper {
                                        0.0
                                    } else {
                                        100.0
                                    },
                                    toe_kick_inset_mm: if mount == CornerCabinetMount::Upper {
                                        0.0
                                    } else {
                                        70.0
                                    },
                                    has_worktop: None,
                                    detail: DetailLevel::Standard,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
        // Kitchen sinks across bowls, mounts, faucets, drainboard, and min/max heights
        for bowls in [SinkBowlConfig::Single, SinkBowlConfig::Double] {
            for mount_style in [
                SinkMountStyle::TopMount,
                SinkMountStyle::Undermount,
                SinkMountStyle::ApronFront,
            ] {
                for faucet_style in [
                    FaucetStyle::Gooseneck,
                    FaucetStyle::LowArc,
                    FaucetStyle::None,
                ] {
                    for drainboard in [false, true] {
                        let min_w = KitchenSinkParams {
                            bowls,
                            drainboard,
                            ..Default::default()
                        }
                        .min_width_for_config();
                        for h in [150.0, 440.0, 700.0] {
                            cases.push(ParametricAsset::kitchen_sink(
                                KitchenSinkParams {
                                    width_mm: min_w,
                                    depth_mm: 500.0,
                                    height_mm: h,
                                    bowls,
                                    mount_style,
                                    faucet_style,
                                    drainboard,
                                    detail: DetailLevel::Standard,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }

        for spec in &cases {
            spec.validate()
                .unwrap_or_else(|e| panic!("invalid kitchen spec {spec:?}: {e}"));
            let [w_mm, d_mm, h_mm] = spec.dimensions_mm();
            let tris =
                build_triangles(spec).unwrap_or_else(|e| panic!("build failed for {spec:?}: {e}"));
            assert!(
                tris.len() < 2000,
                "exceeded <2k triangle budget ({}) for {spec:?}",
                tris.len()
            );
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for t in &tris {
                for pt in t.points {
                    for k in 0..3 {
                        lo[k] = lo[k].min(pt[k]);
                        hi[k] = hi[k].max(pt[k]);
                    }
                }
            }
            let (w_m, d_m, h_m) = (w_mm / 1000.0, d_mm / 1000.0, h_mm / 1000.0);
            assert!(
                lo[0] >= -w_m * 0.5 - 0.002 && hi[0] <= w_m * 0.5 + 0.002,
                "X out of bounds for {spec:?}: [{}, {}] vs +/-{}",
                lo[0],
                hi[0],
                w_m * 0.5
            );
            assert!(
                lo[1] >= -0.002 && hi[1] <= h_m + 0.002,
                "Y out of bounds for {spec:?}: [{}, {}] vs [0, {}]",
                lo[1],
                hi[1],
                h_m
            );
            assert!(
                lo[2] >= -d_m * 0.5 - 0.002 && hi[2] <= d_m * 0.5 + 0.002,
                "Z out of bounds for {spec:?}: [{}, {}] vs +/-{}",
                lo[2],
                hi[2],
                d_m * 0.5
            );

            // Validate every emitted material slot is in the archetype's validated slot list.
            let mats = materials(spec).unwrap();
            let allowed = match &spec.kind {
                domowik_format::ParametricKind::KitchenCabinet(_) => KITCHEN_CABINET_MATERIAL_SLOTS,
                domowik_format::ParametricKind::CornerCabinet(_) => CORNER_CABINET_MATERIAL_SLOTS,
                domowik_format::ParametricKind::Countertop(_) => COUNTERTOP_MATERIAL_SLOTS,
                domowik_format::ParametricKind::KitchenSink(_) => KITCHEN_SINK_MATERIAL_SLOTS,
                _ => unreachable!(),
            };
            for m in &mats {
                assert!(
                    allowed.contains(&m.key.as_str()),
                    "unvalidated material slot {:?} emitted by {spec:?}",
                    m.key
                );
            }
        }

        // Verify all 4 validated KitchenCabinet material slots recolor cleanly and render!
        let base_cab =
            ParametricAsset::from_archetype("kitchen-cabinet", Some("kitchen-base-cabinet"))
                .unwrap();
        let mats = materials(&base_cab).unwrap();
        let mut keys: Vec<&str> = mats.iter().map(|m| m.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["default", "front", "handle", "worktop"]);

        let colors = BTreeMap::from([
            ("default".to_owned(), RgbColor([0x22, 0x33, 0x44])),
            ("front".to_owned(), RgbColor([0x55, 0x66, 0x77])),
            ("worktop".to_owned(), RgbColor([0xEE, 0xDD, 0xCC])),
            ("handle".to_owned(), RgbColor([0xAA, 0x88, 0x33])),
        ]);
        let m = mesh(&base_cab).unwrap().recolored(&colors);
        for (i, tri) in m.vertices.as_chunks::<30>().0.iter().enumerate() {
            let key = &m.materials[m.triangle_materials[i]].key;
            let expected = colors[key].rgb();
            assert!((tri[6] - expected[0]).abs() < 1e-4);
            assert!((tri[7] - expected[1]).abs() < 1e-4);
            assert!((tri[8] - expected[2]).abs() < 1e-4);
        }
        assert!(preview(&base_cab, &colors).unwrap().covered_pixels > 50);
        assert!(thumbnail(&base_cab, &colors).unwrap().covered_pixels > 50);
    }
}
