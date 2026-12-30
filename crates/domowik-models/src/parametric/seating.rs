//! Procedural generators for Sofas & L-Sectionals, Chairs, Benches, Stools, and Ottomans.
//!
//! All geometry rests at `Y = 0` and respects exact overall exterior bounds
//! `[-w/2, w/2] × [0, h] × [-d/2, d/2]`.

use super::primitives::MeshBuilder;
use domowik_format::{
    BaseStyle, BenchParams, BenchStyle, ChairParams, ChairStyle, ChaiseSide, DetailLevel,
    FootprintShape, OttomanParams, SofaArmStyle, SofaParams, StoolParams, StoolStyle,
};
use std::f64::consts::PI;

const FABRIC_MAIN: [f64; 4] = [0.68, 0.65, 0.61, 1.0];
const CUSHION_LIGHT: [f64; 4] = [0.76, 0.73, 0.69, 1.0];
const OAK: [f64; 4] = [0.78, 0.65, 0.49, 1.0];
const WALNUT: [f64; 4] = [0.54, 0.40, 0.28, 1.0];
const DARK_BASE: [f64; 4] = [0.28, 0.26, 0.24, 1.0];
const METAL: [f64; 4] = [0.40, 0.42, 0.45, 1.0];

pub(crate) fn build_sofa(p: &SofaParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let uph_mat = b.material("upholstery", "Upholstery", FABRIC_MAIN)?;
    let cush_mat = b.material("cushions", "Cushions", CUSHION_LIGHT)?;
    let base_mat = b.material("base", "Base & Legs", WALNUT)?;
    let frame_mat = b.material("frame", "Under-Frame", DARK_BASE)?;

    let seat_h = (h * 0.52).clamp(0.36, 0.46);
    let leg_h = match p.base_style {
        BaseStyle::Legs => {
            if h < 0.72 {
                0.08
            } else {
                0.12
            }
        }
        BaseStyle::Plinth => 0.06,
        BaseStyle::Floor => 0.0,
    };
    let deck_h = 0.10_f64.min((seat_h - leg_h) * 0.45).max(0.05);
    let deck_top = leg_h + deck_h;
    let cush_h = (seat_h - deck_top).max(0.09);

    let arm_w = p.arm_width_mm() / 1000.0;
    let arm_h = (seat_h + 0.20).min(h * 0.78).max(seat_h + 0.08);
    let back_t = (d * 0.14).clamp(0.11, 0.16);

    let is_sectional = p.chaise != ChaiseSide::None;
    let main_d = p.resolved_main_depth_mm() / 1000.0;
    let main_cz = d * 0.5 - main_d * 0.5;

    // Base support under main run
    match p.base_style {
        BaseStyle::Legs => {
            b.add_four_tapered_legs(
                0.0, main_cz, w, main_d, leg_h, 0.016, 0.026, 0.075, 0.075, 8, &base_mat,
            )?;
        }
        BaseStyle::Plinth => {
            b.add_box(
                0.0,
                leg_h * 0.5,
                main_cz,
                (w - 0.08).max(0.2),
                leg_h,
                (main_d - 0.08).max(0.2),
                &base_mat,
            )?;
        }
        BaseStyle::Floor => {}
    }

    // Recessed deck frame
    let deck_w = if p.arm_style == SofaArmStyle::Armless {
        w
    } else {
        (w - 0.02).max(0.2)
    };
    b.add_box(
        0.0,
        leg_h + deck_h * 0.5,
        main_cz,
        deck_w,
        deck_h,
        (main_d - 0.04).max(0.2),
        &frame_mat,
    )?;

    // Back shell at +Z (reaches +d/2)
    let shell_h = (h - leg_h - 0.04).max(0.18);
    b.add_box(
        0.0,
        leg_h + shell_h * 0.5,
        d * 0.5 - back_t * 0.5,
        w,
        shell_h,
        back_t,
        &uph_mat,
    )?;

    // Armrests flush with ±w/2
    if arm_w > 1e-4 {
        for sx in [-1.0, 1.0] {
            let ax = sx * (w * 0.5 - arm_w * 0.5);
            match p.arm_style {
                SofaArmStyle::Track => {
                    let body_h = (arm_h - leg_h).max(0.08);
                    if p.detail == DetailLevel::Simple {
                        b.add_box(
                            ax,
                            leg_h + body_h * 0.5,
                            main_cz,
                            arm_w,
                            body_h,
                            main_d,
                            &uph_mat,
                        )?;
                    } else {
                        b.add_bevel_box(
                            ax,
                            leg_h + body_h * 0.5,
                            main_cz,
                            arm_w,
                            body_h,
                            main_d,
                            0.012,
                            0.012,
                            &uph_mat,
                        )?;
                    }
                }
                SofaArmStyle::Rolled => {
                    let arm_r = arm_w * 0.5;
                    let body_h = (arm_h - arm_r - leg_h).max(0.06);
                    b.add_box(
                        ax,
                        leg_h + body_h * 0.5,
                        main_cz,
                        arm_w,
                        body_h,
                        main_d,
                        &uph_mat,
                    )?;
                    b.add_hcyl(
                        ax,
                        arm_h - arm_r,
                        main_cz,
                        arm_r,
                        main_d,
                        false,
                        12,
                        &uph_mat,
                    )?;
                }
                SofaArmStyle::Armless => {}
            }
        }
    }

    // Seat & back cushions across inner seating width
    let inner_w = (w - 2.0 * arm_w).max(0.32);
    let n_seats = usize::from(p.resolved_seats());
    let gap = 0.014;
    let cw = (inner_w - gap * (n_seats as f64 + 1.0)) / (n_seats as f64);
    let seat_d = (main_d - back_t).max(0.24);
    let seat_cz = d * 0.5 - back_t - seat_d * 0.5;
    let bc_h = (h - seat_h).max(0.16);
    let bc_d = (main_d * 0.20).clamp(0.12, 0.20);
    let bc_cz = d * 0.5 - back_t - bc_d * 0.5 + 0.01;

    for i in 0..n_seats {
        let cx = -inner_w * 0.5 + gap + cw * 0.5 + (i as f64) * (cw + gap);
        if p.detail == DetailLevel::Simple {
            b.add_box(
                cx,
                deck_top + cush_h * 0.5,
                seat_cz,
                cw,
                cush_h,
                seat_d,
                &cush_mat,
            )?;
            b.add_box(
                cx,
                seat_h + bc_h * 0.5,
                bc_cz,
                cw * 0.98,
                bc_h,
                bc_d,
                &cush_mat,
            )?;
        } else {
            b.add_bevel_box(
                cx,
                deck_top + cush_h * 0.5,
                seat_cz,
                cw,
                cush_h,
                seat_d,
                0.010,
                0.020,
                &cush_mat,
            )?;
            b.add_bevel_box(
                cx,
                seat_h + bc_h * 0.5,
                bc_cz,
                cw * 0.98,
                bc_h,
                bc_d,
                0.012,
                0.022,
                &cush_mat,
            )?;
        }
    }

    // Chaise wing for Left/Right L-sectionals (extends strictly to -d/2)
    if is_sectional {
        let side = if p.chaise == ChaiseSide::Left {
            -1.0
        } else {
            1.0
        };
        let chaise_w = p.resolved_chaise_width_mm() / 1000.0;
        let chaise_d = (d - main_d).max(0.10);
        let chaise_cx = side * (w * 0.5 - chaise_w * 0.5);
        let chaise_cz = -d * 0.5 + chaise_d * 0.5;

        match p.base_style {
            BaseStyle::Legs => {
                // Two front legs under chaise extension
                let fx = (chaise_w * 0.5 - 0.075).max(0.04);
                let fz = -d * 0.5 + 0.075;
                for sx in [-1.0, 1.0] {
                    b.add_cyl(
                        chaise_cx + sx * fx,
                        leg_h * 0.5,
                        fz,
                        0.016,
                        0.026,
                        leg_h,
                        8,
                        &base_mat,
                    )?;
                }
            }
            BaseStyle::Plinth => {
                b.add_box(
                    chaise_cx,
                    leg_h * 0.5,
                    chaise_cz,
                    (chaise_w - 0.06).max(0.16),
                    leg_h,
                    (chaise_d - 0.04).max(0.08),
                    &base_mat,
                )?;
            }
            BaseStyle::Floor => {}
        }

        b.add_box(
            chaise_cx,
            leg_h + deck_h * 0.5,
            chaise_cz,
            (chaise_w - 0.02).max(0.16),
            deck_h,
            chaise_d,
            &frame_mat,
        )?;
        if p.detail == DetailLevel::Simple {
            b.add_box(
                chaise_cx,
                deck_top + cush_h * 0.5,
                chaise_cz,
                chaise_w,
                cush_h,
                chaise_d,
                &cush_mat,
            )?;
        } else {
            b.add_bevel_box(
                chaise_cx,
                deck_top + cush_h * 0.5,
                chaise_cz,
                chaise_w,
                cush_h,
                chaise_d,
                0.012,
                0.020,
                &cush_mat,
            )?;
        }
    }

    Ok(())
}

pub(crate) fn build_chair(p: &ChairParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Frame", WALNUT)?;
    let uph_mat = b.material("upholstery", "Seat & Back", FABRIC_MAIN)?;
    let base_mat = b.material("base", "Base & Hardware", METAL)?;

    let seat_h = match p.style {
        ChairStyle::Bar => ((h * 0.68).min(0.82)).clamp(h * 0.52, (h - 0.10).max(h * 0.52)),
        ChairStyle::Lounge => (h * 0.44).clamp(0.22, (h - 0.18).clamp(0.22, 0.44)),
        _ => (h * 0.51).clamp(0.24, (h - 0.14).clamp(0.24, 0.48)),
    };

    match p.style {
        ChairStyle::Task => {
            // 5-star circular swivel base strictly inside [-w/2, w/2] × [-d/2, d/2]
            let star_h = 0.055_f64.min(seat_h * 0.25);
            let seat_t = 0.070_f64.min(seat_h * 0.32);
            let cyl_h = (seat_h - seat_t - star_h).max(0.04);
            let star_r = (w.min(d) * 0.45).min(0.32);
            let wheel_r = 0.018_f64.min(star_r * 0.22);
            let wheel_h = (wheel_r * 2.0).min(star_h * 0.85);
            let arm_t = 0.028_f64.min(star_r * 0.22);
            let arm_len = (star_r - wheel_r * 1.15).max(0.03);
            let wheel_orbit = (star_r - wheel_r).max(0.02);
            for k in 0..5 {
                let ang = (k as f64) * 2.0 * PI / 5.0;
                let lx = arm_len * 0.5 * ang.cos();
                let lz = arm_len * 0.5 * ang.sin();
                b.add_rot_box(
                    lx,
                    star_h * 0.5,
                    lz,
                    arm_len,
                    (star_h * 0.48).min(0.028),
                    arm_t,
                    0.0,
                    -ang.to_degrees(),
                    0.0,
                    &base_mat,
                )?;
                // Caster wheel strictly inside star_r
                let wx = wheel_orbit * ang.cos();
                let wz = wheel_orbit * ang.sin();
                b.add_cyl(
                    wx,
                    wheel_h * 0.5,
                    wz,
                    wheel_r,
                    wheel_r,
                    wheel_h,
                    8,
                    &base_mat,
                )?;
            }
            b.add_cyl(
                0.0,
                star_h + cyl_h * 0.5,
                0.0,
                0.026,
                0.022,
                cyl_h,
                10,
                &base_mat,
            )?;

            // Seat cushion spanning exact width/depth footprint via armrests & seat
            let arm_w = (w * 0.08).clamp(0.032, 0.055);
            let inner_w = (w - 2.0 * arm_w).max(w * 0.55);
            b.add_bevel_box(
                0.0,
                seat_h - seat_t * 0.5,
                -d * 0.04,
                inner_w,
                seat_t,
                d * 0.86,
                0.016_f64.min(inner_w * 0.1),
                0.014_f64.min(seat_t * 0.25),
                &uph_mat,
            )?;
            // Backrest spine + cushioned backrest flush to +d/2 and h
            let back_h = (h - seat_h).max(0.10);
            let back_d = 0.068_f64.min(d * 0.25);
            b.add_box(
                0.0,
                seat_h + back_h * 0.25,
                d * 0.5 - back_d * 0.5,
                0.055_f64.min(inner_w * 0.4),
                back_h * 0.5,
                0.030_f64.min(back_d),
                &base_mat,
            )?;
            b.add_bevel_box(
                0.0,
                seat_h + back_h * 0.5,
                d * 0.5 - back_d * 0.5,
                inner_w * 0.94,
                back_h,
                back_d,
                0.016_f64.min(inner_w * 0.1),
                0.014_f64.min(back_h * 0.18),
                &uph_mat,
            )?;
            // Task T-armrests reaching exact ±w/2 without exceeding h
            let arm_top = (seat_h + back_h * 0.42).min(h - 0.04);
            let arm_pad_h = 0.028_f64.min((arm_top - seat_h).max(0.014));
            let arm_post_bot = (seat_h - seat_t * 0.65).max(star_h);
            let arm_post_h = (arm_top - arm_post_bot).max(0.04);
            for sx in [-1.0, 1.0] {
                let ax = sx * (w * 0.5 - arm_w * 0.5);
                b.add_box(
                    ax,
                    arm_post_bot + arm_post_h * 0.5,
                    0.0,
                    0.028_f64.min(arm_w),
                    arm_post_h,
                    0.036_f64.min(d * 0.2),
                    &base_mat,
                )?;
                b.add_box(
                    ax,
                    arm_top - arm_pad_h * 0.5,
                    -d * 0.04,
                    arm_w,
                    arm_pad_h,
                    d * 0.54,
                    &base_mat,
                )?;
            }
            // Subtle front edge lip ensuring -d/2 exact extent
            let lip_d = 0.08_f64.min(d * 0.35);
            b.add_bevel_box(
                0.0,
                seat_h - seat_t * 0.5,
                -d * 0.5 + lip_d * 0.5,
                inner_w * 0.88,
                seat_t * 0.92,
                lip_d,
                0.012_f64.min(inner_w * 0.1),
                0.012_f64.min(seat_t * 0.22),
                &uph_mat,
            )?;
        }
        ChairStyle::Armchair | ChairStyle::Lounge => {
            let leg_h = (seat_h - 0.11).clamp(0.07, 0.34);
            let inset_x = 0.065_f64.min(w * 0.16);
            let inset_z = 0.065_f64.min(d * 0.16);
            b.add_four_tapered_legs(
                0.0, 0.0, w, d, leg_h, 0.015, 0.025, inset_x, inset_z, 8, &frame_mat,
            )?;
            let apron_h = 0.036_f64.min((seat_h - leg_h) * 0.4);
            b.add_box(
                0.0,
                leg_h + apron_h * 0.5,
                0.0,
                w * 0.88,
                apron_h,
                d * 0.88,
                &frame_mat,
            )?;

            let arm_w = (w * 0.13).clamp(0.045, 0.105);
            let inner_w = (w - 2.0 * arm_w).max(w * 0.56);
            let base_y = leg_h + apron_h * 0.7;
            let cush_h = (seat_h - base_y).max(0.05);
            let back_t = (d * 0.14).clamp(0.060, 0.12);
            let seat_d = (d - back_t).max(0.16);
            let seat_cz = -d * 0.5 + seat_d * 0.5;
            b.add_bevel_box(
                0.0,
                base_y + cush_h * 0.5,
                seat_cz,
                inner_w,
                cush_h,
                seat_d,
                0.018_f64.min(inner_w * 0.12),
                0.018_f64.min(cush_h * 0.25),
                &uph_mat,
            )?;

            let back_h = (h - base_y).max(0.12);
            b.add_bevel_box(
                0.0,
                base_y + back_h * 0.5,
                d * 0.5 - back_t * 0.5,
                w,
                back_h,
                back_t,
                0.016_f64.min(back_t * 0.22),
                0.016_f64.min(back_h * 0.15),
                &uph_mat,
            )?;

            let arm_top = (seat_h + (h - seat_h) * 0.44).min(h - 0.015);
            let arm_r = (arm_w * 0.5).min((arm_top - base_y) * 0.42).max(0.012);
            let arm_body_h = (arm_top - arm_r - base_y).max(0.02);
            for sx in [-1.0, 1.0] {
                let ax = sx * (w * 0.5 - arm_w * 0.5);
                b.add_box(
                    ax,
                    base_y + arm_body_h * 0.5,
                    0.0,
                    arm_w,
                    arm_body_h,
                    d * 0.92,
                    &uph_mat,
                )?;
                b.add_hcyl(
                    ax,
                    arm_top - arm_r,
                    0.0,
                    arm_r,
                    d * 0.92,
                    false,
                    10,
                    &uph_mat,
                )?;
            }
        }
        ChairStyle::Bar => {
            let seat_t = 0.066_f64.min(seat_h * 0.25);
            let leg_h = (seat_h - seat_t).max(0.16);
            let inset_x = 0.045_f64.min(w * 0.14);
            let inset_z = 0.045_f64.min(d * 0.14);
            b.add_four_tapered_legs(
                0.0, 0.0, w, d, leg_h, 0.014, 0.022, inset_x, inset_z, 8, &frame_mat,
            )?;
            let fy = leg_h * 0.38;
            let ix = (w * 0.5 - inset_x).max(0.05);
            let iz = (d * 0.5 - inset_z).max(0.05);
            for sz in [-1.0, 1.0] {
                b.add_hcyl(0.0, fy, sz * iz, 0.009, ix * 2.0, true, 8, &base_mat)?;
            }
            for sx in [-1.0, 1.0] {
                b.add_hcyl(sx * ix, fy, 0.0, 0.009, iz * 2.0, false, 8, &base_mat)?;
            }
            b.add_bevel_box(
                0.0,
                seat_h - seat_t * 0.5,
                0.0,
                w,
                seat_t,
                d,
                0.014,
                0.012,
                &uph_mat,
            )?;
            let back_h = (h - seat_h).max(0.06);
            b.add_bevel_box(
                0.0,
                seat_h + back_h * 0.5,
                d * 0.5 - 0.030,
                w * 0.94,
                back_h,
                0.060,
                0.012,
                0.010_f64.min(back_h * 0.25),
                &frame_mat,
            )?;
        }
        ChairStyle::Dining | ChairStyle::SlatBack | ChairStyle::Upholstered => {
            let seat_t = 0.072;
            let leg_h = (seat_h - seat_t).max(0.16);
            b.add_four_tapered_legs(
                0.0, 0.0, w, d, leg_h, 0.014, 0.022, 0.045, 0.045, 8, &frame_mat,
            )?;
            let seat_mat = if p.style == ChairStyle::Dining {
                &frame_mat
            } else {
                &uph_mat
            };
            b.add_bevel_box(
                0.0,
                seat_h - seat_t * 0.5,
                0.0,
                w,
                seat_t,
                d,
                0.014,
                0.012,
                seat_mat,
            )?;
            let back_h = (h - seat_h).max(0.14);
            let back_cz = d * 0.5 - 0.028;
            match p.style {
                ChairStyle::SlatBack => {
                    for sx in [-1.0, 1.0] {
                        b.add_box(
                            sx * (w * 0.5 - 0.024),
                            seat_h + back_h * 0.5,
                            back_cz,
                            0.048,
                            back_h,
                            0.048,
                            &frame_mat,
                        )?;
                    }
                    b.add_box(0.0, h - 0.034, back_cz, w, 0.068, 0.056, &frame_mat)?;
                    for frac in [-0.26, 0.0, 0.26] {
                        b.add_box(
                            frac * w,
                            seat_h + (back_h - 0.068) * 0.5,
                            back_cz,
                            0.038,
                            (back_h - 0.068).max(0.05),
                            0.030,
                            &frame_mat,
                        )?;
                    }
                }
                ChairStyle::Upholstered => {
                    b.add_bevel_box(
                        0.0,
                        seat_h + back_h * 0.5,
                        d * 0.5 - 0.034,
                        w,
                        back_h,
                        0.068,
                        0.014,
                        0.012,
                        &uph_mat,
                    )?;
                }
                _ => {
                    b.add_bevel_box(
                        0.0,
                        seat_h + back_h * 0.5,
                        d * 0.5 - 0.028,
                        w,
                        back_h,
                        0.056,
                        0.012,
                        0.010,
                        &frame_mat,
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn build_bench(p: &BenchParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_mat = b.material("frame", "Seat & Frame", OAK)?;
    let uph_mat = b.material("upholstery", "Cushion", FABRIC_MAIN)?;
    let leg_mat = b.material("legs", "Legs", WALNUT)?;

    let seat_h = if p.style == BenchStyle::Backrest {
        (h * 0.55).clamp(0.18, (h - 0.12).clamp(0.18, 0.48))
    } else {
        h
    };
    let seat_t = if p.style == BenchStyle::Upholstered {
        0.085_f64.min(seat_h * 0.35)
    } else {
        0.048_f64.min(seat_h * 0.28)
    };
    let leg_h = (seat_h - seat_t).max(0.08);
    let inset_x = 0.065_f64.min(w * 0.12);
    let inset_z = 0.055_f64.min(d * 0.16);

    b.add_four_tapered_legs(
        0.0, 0.0, w, d, leg_h, 0.017, 0.026, inset_x, inset_z, 8, &leg_mat,
    )?;
    // Apron rail
    b.add_box(
        0.0,
        leg_h - 0.024,
        0.0,
        (w - 2.0 * inset_x).max(0.2),
        0.048,
        (d - 2.0 * inset_z).max(0.14),
        &leg_mat,
    )?;

    let top_mat = if p.style == BenchStyle::Upholstered {
        &uph_mat
    } else {
        &frame_mat
    };
    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, seat_h - seat_t * 0.5, 0.0, w, seat_t, d, top_mat)?;
    } else {
        b.add_bevel_box(
            0.0,
            seat_h - seat_t * 0.5,
            0.0,
            w,
            seat_t,
            d,
            0.014,
            0.014,
            top_mat,
        )?;
    }

    if p.style == BenchStyle::Backrest {
        let back_h = (h - seat_h).max(0.08);
        let back_t = 0.048;
        let back_cz = d * 0.5 - back_t * 0.5;
        let top_slat_h = 0.080_f64.min(back_h * 0.48);
        let mid_slat_h = 0.075_f64.min(back_h * 0.42);
        // Backrest posts + horizontal slats strictly within [seat_h, h]
        for sx in [-1.0, 1.0] {
            b.add_box(
                sx * (w * 0.5 - 0.026),
                seat_h + back_h * 0.5,
                back_cz,
                0.052,
                back_h,
                back_t,
                &leg_mat,
            )?;
        }
        b.add_box(
            0.0,
            h - top_slat_h * 0.5,
            back_cz,
            w,
            top_slat_h,
            back_t,
            &frame_mat,
        )?;
        b.add_box(
            0.0,
            seat_h + back_h * 0.42,
            back_cz,
            w - 0.06,
            mid_slat_h,
            back_t * 0.8,
            &frame_mat,
        )?;
    }
    Ok(())
}

pub(crate) fn build_stool(p: &StoolParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let top_mat = b.material("top", "Seat", OAK)?;
    let uph_mat = b.material("upholstery", "Cushion", FABRIC_MAIN)?;
    let leg_mat = b.material("legs", "Legs", WALNUT)?;
    let frame_mat = b.material("frame", "Footrest", METAL)?;

    match p.style {
        StoolStyle::Footstool => {
            let leg_h = (h * 0.44).clamp(0.08, 0.24);
            b.add_four_tapered_legs(
                0.0, 0.0, w, d, leg_h, 0.014, 0.022, 0.045, 0.045, 8, &leg_mat,
            )?;
            let cush_h = (h - leg_h).max(0.08);
            b.add_bevel_box(
                0.0,
                leg_h + cush_h * 0.5,
                0.0,
                w,
                cush_h,
                d,
                0.018,
                0.016,
                &uph_mat,
            )?;
        }
        StoolStyle::Wood | StoolStyle::Counter => {
            let seat_h = 0.046;
            let leg_h = (h - seat_h).max(0.14);
            let segs = 16;
            // Elliptical seat matching exact ±w/2 and ±d/2
            b.add_ellipse_cyl(
                0.0,
                h - 0.015,
                0.0,
                w * 0.5,
                d * 0.5,
                (w * 0.5 - 0.010).max(0.05),
                (d * 0.5 - 0.010).max(0.05),
                0.030,
                segs,
                &top_mat,
            )?;
            b.add_ellipse_cyl(
                0.0,
                h - 0.038,
                0.0,
                (w * 0.5 - 0.020).max(0.05),
                (d * 0.5 - 0.020).max(0.05),
                w * 0.5,
                d * 0.5,
                0.016,
                segs,
                &leg_mat,
            )?;

            let rx = w * 0.34;
            let rz = d * 0.34;
            for k in 0..4 {
                let ang = PI * 0.25 + (k as f64) * PI * 0.5;
                b.add_cyl(
                    rx * ang.cos(),
                    leg_h * 0.5,
                    rz * ang.sin(),
                    0.013,
                    0.020,
                    leg_h,
                    8,
                    &leg_mat,
                )?;
            }
            if p.style == StoolStyle::Counter || h >= 0.52 {
                b.add_ring(0.0, h * 0.34, 0.0, rx, rz, 0.010, 12, 4, &frame_mat)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn build_ottoman(p: &OttomanParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let uph_mat = b.material("upholstery", "Upholstery", FABRIC_MAIN)?;
    let base_mat = b.material("base", "Base & Legs", WALNUT)?;

    match p.shape {
        FootprintShape::Round => {
            let leg_h = if p.tufted { 0.055 } else { 0.018 };
            let body_h = (h - leg_h).max(0.14);
            let segs = 20;
            // Recessed floor plinth / feet
            b.add_ellipse_cyl(
                0.0,
                leg_h * 0.5,
                0.0,
                w * 0.40,
                d * 0.40,
                w * 0.42,
                d * 0.42,
                leg_h,
                segs,
                &base_mat,
            )?;
            // Soft crowned pouf body hitting exact ±w/2, ±d/2, and h
            let crown_h = 0.028_f64.min(body_h * 0.22);
            let main_h = body_h - crown_h;
            b.add_ellipse_cyl(
                0.0,
                leg_h + main_h * 0.5,
                0.0,
                w * 0.48,
                d * 0.48,
                w * 0.5,
                d * 0.5,
                main_h,
                segs,
                &uph_mat,
            )?;
            b.add_ellipse_cyl(
                0.0,
                leg_h + main_h + crown_h * 0.5,
                0.0,
                w * 0.5,
                d * 0.5,
                w * 0.44,
                d * 0.44,
                crown_h,
                segs,
                &uph_mat,
            )?;
        }
        FootprintShape::Rectangular => {
            let leg_h = 0.065;
            let body_h = (h - leg_h).max(0.14);
            b.add_four_tapered_legs(
                0.0, 0.0, w, d, leg_h, 0.015, 0.024, 0.060, 0.060, 8, &base_mat,
            )?;
            b.add_bevel_box(
                0.0,
                leg_h + body_h * 0.5,
                0.0,
                w,
                body_h,
                d,
                0.022,
                0.020,
                &uph_mat,
            )?;
            if p.tufted && p.detail != DetailLevel::Simple {
                // Subtle center seam / button dimple trim flush at top
                let seam_y = h - 0.005;
                b.add_box(
                    0.0,
                    seam_y,
                    0.0,
                    (w - 0.08).max(0.10),
                    0.004,
                    0.010,
                    &base_mat,
                )?;
                b.add_box(
                    0.0,
                    seam_y,
                    0.0,
                    0.010,
                    0.004,
                    (d - 0.08).max(0.10),
                    &base_mat,
                )?;
            }
        }
    }
    Ok(())
}
