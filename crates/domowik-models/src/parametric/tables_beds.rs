//! Procedural generators for Tables, Desks (including L-return), and Beds.
//!
//! All geometry rests at `Y = 0` and respects exact overall exterior bounds
//! `[-w/2, w/2] × [0, h] × [-d/2, d/2]`.

use super::primitives::{front_projection_m, handle_projection_m, MeshBuilder, PullPlacement};
use domowik_format::{
    BedParams, BedStyle, DeskParams, DeskStyle, DetailLevel, FootprintShape, FrontStyle, Handing,
    HandleStyle, HeadboardStyle, TableLegStyle, TableParams,
};
use std::f64::consts::PI;

const OAK: [f64; 4] = [0.78, 0.65, 0.49, 1.0];
const WALNUT: [f64; 4] = [0.54, 0.40, 0.28, 1.0];
const WHITE_FRAME: [f64; 4] = [0.92, 0.90, 0.87, 1.0];
const DARK_STEEL: [f64; 4] = [0.27, 0.29, 0.32, 1.0];
const HANDLE_METAL: [f64; 4] = [0.35, 0.36, 0.38, 1.0];
const MATTRESS: [f64; 4] = [0.95, 0.94, 0.91, 1.0];
const BEDDING: [f64; 4] = [0.74, 0.78, 0.82, 1.0];
const PILLOW: [f64; 4] = [0.97, 0.96, 0.94, 1.0];
const FABRIC_HEADBOARD: [f64; 4] = [0.68, 0.65, 0.61, 1.0];

pub(crate) fn build_table(p: &TableParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let top_mat = b.material("top", "Tabletop", OAK)?;
    let leg_mat = b.material("legs", "Legs", WALNUT)?;
    let frame_mat = b.material("frame", "Apron & Shelf", WALNUT)?;

    let top_h = (h * 0.06).clamp(0.028, 0.046);
    let leg_h = (h - top_h).max(0.05);
    let segs = match p.detail {
        DetailLevel::Simple => 12,
        DetailLevel::Standard => 16,
        DetailLevel::Detailed => 20,
    };

    // Tabletop
    match p.shape {
        FootprintShape::Round => {
            if p.detail == DetailLevel::Simple {
                b.add_ellipse_cyl(
                    0.0,
                    h - top_h * 0.5,
                    0.0,
                    w * 0.5,
                    d * 0.5,
                    w * 0.5,
                    d * 0.5,
                    top_h,
                    segs,
                    &top_mat,
                )?;
            } else {
                // Crisp beveled edge: upper lip + subtle under-chamfer hitting exact ±w/2, ±d/2.
                let upper_h = top_h * 0.68;
                let lower_h = top_h - upper_h;
                b.add_ellipse_cyl(
                    0.0,
                    h - upper_h * 0.5,
                    0.0,
                    w * 0.5,
                    d * 0.5,
                    (w * 0.5 - 0.008).max(0.04),
                    (d * 0.5 - 0.008).max(0.04),
                    upper_h,
                    segs,
                    &top_mat,
                )?;
                b.add_ellipse_cyl(
                    0.0,
                    h - upper_h - lower_h * 0.5,
                    0.0,
                    (w * 0.5 - 0.016).max(0.04),
                    (d * 0.5 - 0.016).max(0.04),
                    w * 0.5,
                    d * 0.5,
                    lower_h,
                    segs,
                    &top_mat,
                )?;
            }
        }
        FootprintShape::Rectangular => {
            if p.detail == DetailLevel::Simple {
                b.add_box(0.0, h - top_h * 0.5, 0.0, w, top_h, d, &top_mat)?;
            } else {
                let bevel = if p.detail == DetailLevel::Detailed {
                    0.014
                } else {
                    0.008
                };
                b.add_bevel_box(
                    0.0,
                    h - top_h * 0.5,
                    0.0,
                    w,
                    top_h,
                    d,
                    bevel,
                    0.007,
                    &top_mat,
                )?;
            }
        }
    }

    // Apron / under-frame
    let apron_h = (h * 0.08).clamp(0.032, 0.060).min(leg_h * 0.4);
    let apron_y = leg_h - apron_h * 0.5;
    if p.shape == FootprintShape::Rectangular && p.leg_style != TableLegStyle::Pedestal {
        let inset = 0.055_f64.min(w * 0.14).min(d * 0.14);
        let rail_t = 0.024;
        for sz in [-1.0, 1.0] {
            b.add_box(
                0.0,
                apron_y,
                sz * (d * 0.5 - inset),
                (w - 2.0 * inset).max(0.06),
                apron_h,
                rail_t,
                &frame_mat,
            )?;
        }
        for sx in [-1.0, 1.0] {
            b.add_box(
                sx * (w * 0.5 - inset),
                apron_y,
                0.0,
                rail_t,
                apron_h,
                (d - 2.0 * inset).max(0.06),
                &frame_mat,
            )?;
        }
    } else if p.shape == FootprintShape::Round && p.leg_style != TableLegStyle::Pedestal {
        b.add_ellipse_cyl(
            0.0,
            apron_y,
            0.0,
            w * 0.36,
            d * 0.36,
            w * 0.36,
            d * 0.36,
            apron_h,
            segs,
            &frame_mat,
        )?;
    }

    // Legs / pedestal / trestle
    let inset_x = 0.055_f64.min(w * 0.16);
    let inset_z = 0.055_f64.min(d * 0.16);
    match p.leg_style {
        TableLegStyle::Tapered => {
            if p.shape == FootprintShape::Round {
                let rx = w * 0.34;
                let rz = d * 0.34;
                for k in 0..4 {
                    let ang = PI * 0.25 + (k as f64) * PI * 0.5;
                    b.add_cyl(
                        rx * ang.cos(),
                        leg_h * 0.5,
                        rz * ang.sin(),
                        0.014,
                        0.024,
                        leg_h,
                        8,
                        &leg_mat,
                    )?;
                }
            } else {
                b.add_four_tapered_legs(
                    0.0, 0.0, w, d, leg_h, 0.016, 0.028, inset_x, inset_z, 8, &leg_mat,
                )?;
            }
        }
        TableLegStyle::Straight => {
            let lw = (w.min(d) * 0.07).clamp(0.036, 0.062);
            if p.shape == FootprintShape::Round {
                let rx = w * 0.32;
                let rz = d * 0.32;
                for k in 0..4 {
                    let ang = PI * 0.25 + (k as f64) * PI * 0.5;
                    b.add_box(
                        rx * ang.cos(),
                        leg_h * 0.5,
                        rz * ang.sin(),
                        lw,
                        leg_h,
                        lw,
                        &leg_mat,
                    )?;
                }
            } else {
                let ox = (w * 0.5 - inset_x - lw * 0.5).max(lw * 0.5);
                let oz = (d * 0.5 - inset_z - lw * 0.5).max(lw * 0.5);
                for sx in [-1.0, 1.0] {
                    for sz in [-1.0, 1.0] {
                        b.add_box(sx * ox, leg_h * 0.5, sz * oz, lw, leg_h, lw, &leg_mat)?;
                    }
                }
            }
        }
        TableLegStyle::Pedestal => {
            let base_h = 0.036_f64.min(leg_h * 0.22);
            let base_rx = (w * 0.28).clamp(0.11, 0.34);
            let base_rz = (d * 0.28).clamp(0.11, 0.34);
            let col_r = (w.min(d) * 0.09).clamp(0.045, 0.11);
            b.add_ellipse_cyl(
                0.0,
                base_h * 0.5,
                0.0,
                base_rx,
                base_rz,
                base_rx * 0.85,
                base_rz * 0.85,
                base_h,
                segs,
                &leg_mat,
            )?;
            let col_h = (leg_h - base_h).max(0.04);
            b.add_cyl(
                0.0,
                base_h + col_h * 0.5,
                0.0,
                col_r * 1.15,
                col_r * 0.9,
                col_h,
                12,
                &leg_mat,
            )?;
            // Mounting plate under top
            b.add_box(
                0.0,
                leg_h - 0.014,
                0.0,
                (w * 0.42).min(0.6),
                0.028,
                (d * 0.42).min(0.5),
                &frame_mat,
            )?;
        }
        TableLegStyle::Trestle => {
            let foot_h = 0.048_f64.min(leg_h * 0.2);
            let foot_w = 0.085_f64.min(w * 0.22);
            let trestle_x = if p.shape == FootprintShape::Round {
                (w * 0.28).min(w * 0.5 - foot_w * 0.5 - 0.01).max(0.05)
            } else {
                (w * 0.34).min(w * 0.5 - foot_w * 0.5 - 0.004).max(0.06)
            };
            let mut foot_d = (d * 0.78).max(0.16).min(d - 0.02);
            if p.shape == FootprintShape::Round {
                // Keep trestle foot corners strictly inside the inscribed polygon of
                // the elliptical tabletop (segs >= 12 -> cos(pi/12) ~= 0.966).
                let x_outer = trestle_x + foot_w * 0.5;
                let frac = (x_outer / (w * 0.5)).min(0.95);
                let chord_d = d * (1.0 - frac * frac).sqrt();
                foot_d = foot_d.min((chord_d * 0.92).max(0.06));
            }
            let post_w = 0.068_f64.min(foot_w);
            let post_d = 0.085_f64.min(foot_d);
            for sx in [-1.0, 1.0] {
                let tx = sx * trestle_x;
                b.add_box(tx, foot_h * 0.5, 0.0, foot_w, foot_h, foot_d, &leg_mat)?;
                b.add_box(
                    tx,
                    foot_h + (leg_h - foot_h) * 0.5,
                    0.0,
                    post_w,
                    leg_h - foot_h,
                    post_d,
                    &leg_mat,
                )?;
                b.add_box(
                    tx,
                    leg_h - 0.026,
                    0.0,
                    foot_w,
                    0.052_f64.min(leg_h * 0.35),
                    foot_d * 0.88,
                    &frame_mat,
                )?;
            }
            // Longitudinal stretcher beam
            b.add_box(
                0.0,
                leg_h * 0.28,
                0.0,
                trestle_x * 2.0,
                0.055_f64.min(leg_h * 0.35),
                0.048_f64.min(foot_d),
                &frame_mat,
            )?;
        }
    }

    // Optional lower shelf
    if p.lower_shelf && leg_h > 0.16 {
        let shelf_y = (h * 0.28).clamp(0.08, leg_h - 0.06);
        let shelf_t = 0.020;
        match p.shape {
            FootprintShape::Round => {
                b.add_ellipse_cyl(
                    0.0,
                    shelf_y,
                    0.0,
                    w * 0.36,
                    d * 0.36,
                    w * 0.36,
                    d * 0.36,
                    shelf_t,
                    segs,
                    &frame_mat,
                )?;
            }
            FootprintShape::Rectangular => {
                let sw = (w - 2.0 * inset_x).max(0.12);
                let sd = (d - 2.0 * inset_z).max(0.12);
                b.add_box(0.0, shelf_y, 0.0, sw, shelf_t, sd, &frame_mat)?;
            }
        }
    }

    Ok(())
}

pub(crate) fn build_desk(p: &DeskParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let top_mat = b.material("top", "Desktop", OAK)?;
    let leg_mat = b.material("legs", "Desk Frame", DARK_STEEL)?;
    let frame_mat = b.material("frame", "Pedestal Body", WHITE_FRAME)?;
    let drawer_mat = b.material("drawers", "Drawer Fronts", WHITE_FRAME)?;
    let handle_mat = b.material("handles", "Handles", HANDLE_METAL)?;

    let top_t = 0.032;
    let under_h = (h - top_t).max(0.2);

    match p.style {
        DeskStyle::LReturn => {
            // Main run at back (+Z: d/2 - main_d .. d/2), return wing extends forward to -d/2
            let main_d = p.resolved_main_depth_mm() / 1000.0;
            let wing_w = p.resolved_return_width_mm() / 1000.0;
            let wing_d = (d - main_d).max(0.05);
            let main_cz = d * 0.5 - main_d * 0.5;
            let side = match p.handing {
                Handing::Left => -1.0,
                Handing::Right => 1.0,
            };
            let wing_cx = side * (w * 0.5 - wing_w * 0.5);
            let wing_cz = -d * 0.5 + wing_d * 0.5;

            b.add_box(0.0, h - top_t * 0.5, main_cz, w, top_t, main_d, &top_mat)?;
            b.add_box(
                wing_cx,
                h - top_t * 0.5,
                wing_cz,
                wing_w,
                top_t,
                wing_d,
                &top_mat,
            )?;

            // Perimeter steel frame legs at outer corners of the L
            let leg_t = 0.044;
            let inset = 0.035;
            let outer_main_x = -side * (w * 0.5 - inset - leg_t * 0.5);
            let wing_outer_x = side * (w * 0.5 - inset - leg_t * 0.5);
            let wing_inner_x = side * (w * 0.5 - wing_w + inset + leg_t * 0.5);
            let back_z = d * 0.5 - inset - leg_t * 0.5;
            let main_front_z = d * 0.5 - main_d + inset + leg_t * 0.5;
            let wing_front_z = -d * 0.5 + inset + leg_t * 0.5;

            for (lx, lz) in [
                (outer_main_x, back_z),
                (outer_main_x, main_front_z),
                (wing_outer_x, back_z),
                (wing_outer_x, wing_front_z),
                (wing_inner_x, wing_front_z),
            ] {
                b.add_box(lx, under_h * 0.5, lz, leg_t, under_h, leg_t, &leg_mat)?;
            }
            // Under-top steel aprons
            b.add_box(
                0.0,
                under_h - 0.022,
                back_z,
                w - 2.0 * inset,
                0.044,
                0.03,
                &leg_mat,
            )?;
            b.add_box(
                wing_outer_x,
                under_h - 0.022,
                0.0,
                0.03,
                0.044,
                d - 2.0 * inset,
                &leg_mat,
            )?;

            // Optional drawer pedestal tucked under the far end of the main run
            if p.pedestal_drawers {
                let ped_w = (w - wing_w - 0.14).clamp(0.32, 0.44);
                let ped_d = (main_d - 0.08).max(0.34);
                let ped_h = (under_h - 0.04).clamp(0.38, 0.62);
                let ped_cx = -side * (w * 0.5 - inset - leg_t - ped_w * 0.5 - 0.01);
                let ped_cz = main_cz + 0.01;
                add_desk_pedestal(
                    b,
                    ped_cx,
                    under_h - ped_h,
                    ped_cz,
                    ped_w,
                    ped_h,
                    ped_d,
                    p.detail,
                    &frame_mat,
                    &drawer_mat,
                    &handle_mat,
                )?;
            }
        }
        DeskStyle::Standing => {
            if p.detail == DetailLevel::Simple {
                b.add_box(0.0, h - top_t * 0.5, 0.0, w, top_t, d, &top_mat)?;
            } else {
                b.add_bevel_box(
                    0.0,
                    h - top_t * 0.5,
                    0.0,
                    w,
                    top_t,
                    d,
                    0.010,
                    0.006,
                    &top_mat,
                )?;
            }
            // Dual telescopic steel T-columns + weighted feet + crossbar
            let col_x = (w * 0.36).max(0.18);
            let foot_h = 0.024;
            let foot_d = (d * 0.86).max(0.36);
            for sx in [-1.0, 1.0] {
                let x = sx * col_x;
                b.add_box(x, foot_h * 0.5, 0.0, 0.072, foot_h, foot_d, &leg_mat)?;
                // Lower outer sleeve
                let lower_h = (under_h - foot_h) * 0.56;
                b.add_box(
                    x,
                    foot_h + lower_h * 0.5,
                    0.0,
                    0.068,
                    lower_h,
                    0.082,
                    &leg_mat,
                )?;
                // Upper inner telescoping column
                let upper_h = under_h - foot_h - lower_h;
                b.add_box(
                    x,
                    foot_h + lower_h + upper_h * 0.5,
                    0.0,
                    0.054,
                    upper_h,
                    0.066,
                    &leg_mat,
                )?;
                // Top support bracket
                b.add_box(
                    x,
                    under_h - 0.018,
                    0.0,
                    0.055,
                    0.036,
                    foot_d * 0.85,
                    &leg_mat,
                )?;
            }
            // Under-top motor beam
            b.add_box(
                0.0,
                under_h - 0.028,
                0.0,
                col_x * 2.0,
                0.052,
                0.064,
                &leg_mat,
            )?;
            if p.pedestal_drawers {
                let ped_w = (w * 0.28).clamp(0.32, 0.42);
                let ped_d = (d - 0.10).max(0.34);
                let ped_h = (under_h * 0.52).clamp(0.38, 0.58);
                add_desk_pedestal(
                    b,
                    w * 0.5 - ped_w * 0.5 - 0.06,
                    0.02,
                    0.0,
                    ped_w,
                    ped_h,
                    ped_d,
                    p.detail,
                    &frame_mat,
                    &drawer_mat,
                    &handle_mat,
                )?;
            }
        }
        DeskStyle::Straight => {
            if p.detail == DetailLevel::Simple {
                b.add_box(0.0, h - top_t * 0.5, 0.0, w, top_t, d, &top_mat)?;
            } else {
                b.add_bevel_box(
                    0.0,
                    h - top_t * 0.5,
                    0.0,
                    w,
                    top_t,
                    d,
                    0.010,
                    0.006,
                    &top_mat,
                )?;
            }
            let leg_t = 0.044;
            let inset = 0.040_f64.min(w * 0.10).min(d * 0.12);
            let ox = (w * 0.5 - inset - leg_t * 0.5).max(0.08);
            let oz = (d * 0.5 - inset - leg_t * 0.5).max(0.08);
            for sx in [-1.0, 1.0] {
                for sz in [-1.0, 1.0] {
                    b.add_box(
                        sx * ox,
                        under_h * 0.5,
                        sz * oz,
                        leg_t,
                        under_h,
                        leg_t,
                        &leg_mat,
                    )?;
                }
                // Side end-frame crossrail
                b.add_box(
                    sx * ox,
                    under_h - 0.024,
                    0.0,
                    leg_t * 0.8,
                    0.044,
                    oz * 2.0,
                    &leg_mat,
                )?;
            }
            // Rear modesty / stretcher rail
            b.add_box(0.0, under_h - 0.032, oz, ox * 2.0, 0.060, 0.024, &leg_mat)?;

            if p.pedestal_drawers && w >= 0.90 {
                let ped_w = (w * 0.28).clamp(0.30, 0.42);
                let ped_d = (d - 0.08).max(0.34);
                let ped_h = (under_h - 0.05).clamp(0.38, 0.62);
                let ped_cx = ox - leg_t * 0.5 - ped_w * 0.5 - 0.008;
                add_desk_pedestal(
                    b,
                    ped_cx,
                    under_h - ped_h,
                    0.0,
                    ped_w,
                    ped_h,
                    ped_d,
                    p.detail,
                    &frame_mat,
                    &drawer_mat,
                    &handle_mat,
                )?;
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn add_desk_pedestal(
    b: &mut MeshBuilder,
    cx: f64,
    y_bot: f64,
    cz: f64,
    w: f64,
    h: f64,
    d: f64,
    detail: DetailLevel,
    frame_mat: &std::sync::Arc<crate::appearance::ModelMaterial>,
    drawer_mat: &std::sync::Arc<crate::appearance::ModelMaterial>,
    handle_mat: &std::sync::Arc<crate::appearance::ModelMaterial>,
) -> Result<(), String> {
    let front_proj =
        handle_projection_m(HandleStyle::Bar).max(front_projection_m(FrontStyle::Flat));
    let body_d = (d - front_proj - 0.018).max(0.16);
    let body_cz = cz + (front_proj + 0.018) * 0.5;
    b.add_box(cx, y_bot + h * 0.5, body_cz, w, h, body_d, frame_mat)?;
    let front_z = body_cz - body_d * 0.5;
    let rows = 3usize;
    let gap = 0.005;
    let row_h = (h - gap * (rows as f64 + 1.0)) / (rows as f64);
    for i in 0..rows {
        let cy = y_bot + gap + row_h * 0.5 + (i as f64) * (row_h + gap);
        b.add_front_panel(
            cx,
            cy,
            front_z,
            (w - 0.010).max(0.10),
            row_h,
            FrontStyle::Flat,
            HandleStyle::Bar,
            PullPlacement::CenterHorizontal,
            detail,
            drawer_mat,
            frame_mat,
            handle_mat,
        )?;
    }
    Ok(())
}

pub(crate) fn build_bed(p: &BedParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Bed Frame", WALNUT)?;
    let hb_color = match p.headboard {
        HeadboardStyle::Upholstered => FABRIC_HEADBOARD,
        _ => OAK,
    };
    let hb_mat = b.material("headboard", "Headboard", hb_color)?;
    let mattress_mat = b.material("mattress", "Mattress", MATTRESS)?;
    let bedding_mat = b.material("bedding", "Bedding", BEDDING)?;
    let pillow_mat = b.material("pillows", "Pillows", PILLOW)?;
    let handle_mat = b.material("handles", "Handles", HANDLE_METAL)?;

    let hb_t = if p.headboard == HeadboardStyle::None && p.style == BedStyle::Standard {
        0.032
    } else if p.headboard == HeadboardStyle::Upholstered {
        0.088
    } else {
        0.056
    };
    let side_t = 0.036;
    let foot_t = 0.036;

    // Platform base / bunk levels
    let deck_levels: Vec<f64> = match p.style {
        BedStyle::Bunk => vec![0.32, (h - 0.56).max(h * 0.62)],
        BedStyle::Standard | BedStyle::Daybed => vec![(h * 0.34).clamp(0.24, 0.38)],
    };
    let leg_h = if p.storage_drawers && p.style != BedStyle::Bunk {
        0.04
    } else {
        0.16_f64.min(deck_levels[0] * 0.6)
    };

    // Corner posts / legs reaching floor Y=0
    let post_w = 0.056;
    let foot_post_h = match p.style {
        BedStyle::Bunk => h,
        BedStyle::Daybed => h * 0.92,
        BedStyle::Standard => {
            if p.headboard == HeadboardStyle::None {
                h
            } else {
                (deck_levels[0] + 0.14).min(h * 0.6)
            }
        }
    };
    let head_post_h = h;
    for sx in [-1.0, 1.0] {
        let px = sx * (w * 0.5 - post_w * 0.5);
        // Back (headboard) posts
        b.add_box(
            px,
            head_post_h * 0.5,
            d * 0.5 - post_w * 0.5,
            post_w,
            head_post_h,
            post_w,
            &frame_mat,
        )?;
        // Front (footboard) posts
        b.add_box(
            px,
            foot_post_h * 0.5,
            -d * 0.5 + post_w * 0.5,
            post_w,
            foot_post_h,
            post_w,
            &frame_mat,
        )?;
    }

    // Headboard on +Z (back)
    let hb_cz = d * 0.5 - hb_t * 0.5;
    let hb_bot = leg_h;
    let hb_h = (h - hb_bot).max(0.12);
    match p.headboard {
        HeadboardStyle::Panel => {
            b.add_box(0.0, hb_bot + hb_h * 0.5, hb_cz, w, hb_h, hb_t, &hb_mat)?;
            if p.detail == DetailLevel::Detailed {
                b.add_box(0.0, h - 0.020, hb_cz, w, 0.040, hb_t, &frame_mat)?;
            }
        }
        HeadboardStyle::Upholstered => {
            if p.detail == DetailLevel::Simple {
                b.add_box(0.0, hb_bot + hb_h * 0.5, hb_cz, w, hb_h, hb_t, &hb_mat)?;
            } else {
                b.add_bevel_box(
                    0.0,
                    hb_bot + hb_h * 0.5,
                    hb_cz,
                    w,
                    hb_h,
                    hb_t,
                    0.018,
                    0.020,
                    &hb_mat,
                )?;
            }
        }
        HeadboardStyle::Slatted => {
            // Top & bottom rails + vertical slats
            b.add_box(0.0, h - 0.032, hb_cz, w, 0.064, hb_t, &frame_mat)?;
            b.add_box(0.0, hb_bot + 0.032, hb_cz, w, 0.064, hb_t, &frame_mat)?;
            let inner_w = (w - 2.0 * post_w).max(0.2);
            let slats = ((inner_w / 0.11).round() as usize).clamp(3, 16);
            let step = inner_w / (slats as f64 + 1.0);
            let slat_h = (hb_h - 0.128).max(0.05);
            for i in 1..=slats {
                let x = -inner_w * 0.5 + (i as f64) * step;
                b.add_box(
                    x,
                    hb_bot + 0.064 + slat_h * 0.5,
                    hb_cz,
                    0.036,
                    slat_h,
                    hb_t * 0.55,
                    &hb_mat,
                )?;
            }
        }
        HeadboardStyle::None => {
            // Low perimeter back rail only; frame reaches full specified height at corner posts / rail
            b.add_box(
                0.0,
                h * 0.5,
                hb_cz,
                w,
                (h - leg_h).max(0.1),
                hb_t,
                &frame_mat,
            )?;
        }
    }

    // Daybed & Bunk side panels / guard rails
    if p.style == BedStyle::Daybed {
        // Side arms along ±X and enclosed back rail
        let arm_h = (foot_post_h - leg_h).max(0.2);
        for sx in [-1.0, 1.0] {
            b.add_box(
                sx * (w * 0.5 - side_t * 0.5),
                leg_h + arm_h * 0.5,
                0.0,
                side_t,
                arm_h,
                d,
                &hb_mat,
            )?;
        }
    }

    // Each sleeping deck (1 for standard/daybed, 2 for bunk)
    let inner_w = (w - 2.0 * side_t).max(0.3);
    let inner_d = (d - hb_t - foot_t).max(0.6);
    let mat_cz = -d * 0.5 + foot_t + inner_d * 0.5;
    let mat_h = 0.19_f64.min((h - deck_levels[0]) * 0.65).max(0.10);

    for (deck_idx, &deck_y) in deck_levels.iter().enumerate() {
        let rail_h = (deck_y - leg_h).clamp(0.10, 0.22);
        let rail_y = deck_y - rail_h * 0.5;
        // Side rails & footboard rail
        for sx in [-1.0, 1.0] {
            b.add_box(
                sx * (w * 0.5 - side_t * 0.5),
                rail_y,
                0.0,
                side_t,
                rail_h,
                d,
                &frame_mat,
            )?;
        }
        b.add_box(
            0.0,
            rail_y,
            -d * 0.5 + foot_t * 0.5,
            w,
            rail_h,
            foot_t,
            &frame_mat,
        )?;
        // Mattress support deck
        b.add_box(
            0.0,
            deck_y - 0.02,
            mat_cz,
            inner_w,
            0.04,
            inner_d,
            &frame_mat,
        )?;

        // Mattress
        if p.detail == DetailLevel::Simple {
            b.add_box(
                0.0,
                deck_y + mat_h * 0.5,
                mat_cz,
                inner_w - 0.012,
                mat_h,
                inner_d - 0.012,
                &mattress_mat,
            )?;
        } else {
            b.add_bevel_box(
                0.0,
                deck_y + mat_h * 0.5,
                mat_cz,
                inner_w - 0.012,
                mat_h,
                inner_d - 0.012,
                0.018,
                0.016,
                &mattress_mat,
            )?;
        }

        // Folded blanket/duvet on lower two-thirds toward foot (-Z)
        let blanket_d = inner_d * 0.66;
        let blanket_cz = -d * 0.5 + foot_t + blanket_d * 0.5 + 0.008;
        let blanket_y = deck_y + mat_h + 0.018;
        if blanket_y + 0.02 <= h {
            b.add_bevel_box(
                0.0,
                blanket_y,
                blanket_cz,
                inner_w - 0.004,
                0.036,
                blanket_d,
                0.014,
                0.010,
                &bedding_mat,
            )?;
        }

        // Intelligent pillow count (1 for narrow, 2 for double/queen/king)
        let n_pillows = usize::from(p.resolved_pillows());
        let gap = 0.04;
        let pw = ((inner_w - 0.14 - gap * (n_pillows as f64 - 1.0)) / (n_pillows as f64))
            .clamp(0.28, 0.72);
        let pd = (inner_d * 0.21).clamp(0.26, 0.42);
        let ph = 0.10_f64.min((h - deck_y - mat_h - 0.02).max(0.04));
        let pz = d * 0.5 - hb_t - pd * 0.5 - 0.05;
        for i in 0..n_pillows {
            let total_pw = (n_pillows as f64) * pw + (n_pillows as f64 - 1.0) * gap;
            let px = -total_pw * 0.5 + pw * 0.5 + (i as f64) * (pw + gap);
            b.add_bevel_box(
                px,
                deck_y + mat_h + ph * 0.5,
                pz,
                pw,
                ph,
                pd,
                0.024,
                0.022,
                &pillow_mat,
            )?;
        }

        // Upper bunk guard rails & integrated front ladder (strictly inside bounds!)
        if p.style == BedStyle::Bunk && deck_idx == 1 {
            let guard_y = (deck_y + mat_h + 0.14).min(h - 0.03);
            for sx in [-1.0, 1.0] {
                b.add_box(
                    sx * (w * 0.5 - side_t * 0.5),
                    guard_y,
                    0.0,
                    side_t,
                    0.055,
                    d,
                    &frame_mat,
                )?;
            }
            // Front ladder on -Z face inset inside footboard post zone
            let lad_w = (w * 0.36).clamp(0.32, 0.46);
            let lad_cx = -w * 0.5 + post_w + lad_w * 0.5 + 0.04;
            let lad_z = -d * 0.5 + 0.018;
            let lad_h = (deck_y + 0.10).min(h);
            for sx in [-1.0, 1.0] {
                b.add_box(
                    lad_cx + sx * (lad_w * 0.5),
                    lad_h * 0.5,
                    lad_z,
                    0.032,
                    lad_h,
                    0.032,
                    &frame_mat,
                )?;
            }
            for rung in 1..=4 {
                let ry = lad_h * (rung as f64) / 5.0;
                b.add_box(lad_cx, ry, lad_z, lad_w, 0.024, 0.028, &hb_mat)?;
            }
        }
    }

    // Optional under-bed storage drawers (inset flush within ±w/2 so exterior bounds stay exact)
    if p.storage_drawers && p.style != BedStyle::Bunk {
        let dr_h = (deck_levels[0] - 0.06).clamp(0.12, 0.24);
        let dr_y = 0.02 + dr_h * 0.5;
        let dr_d = (d * 0.36).clamp(0.42, 0.72);
        for sx in [-1.0, 1.0] {
            let x = sx * (w * 0.5 - 0.014);
            for sz in [-0.22, 0.22] {
                let cz = sz * d;
                b.add_box(x, dr_y, cz, 0.020, dr_h, dr_d, &hb_mat)?;
                b.add_box(
                    sx * (w * 0.5 - 0.004),
                    dr_y + dr_h * 0.18,
                    cz,
                    0.008,
                    0.016,
                    0.11,
                    &handle_mat,
                )?;
            }
        }
    }

    Ok(())
}
