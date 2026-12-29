//! Procedural generators for Rugs, Curtains, and Wall Decor (Mirrors & Framed Art).
//!
//! All geometry rests at `Y = 0` and respects exact overall exterior bounds
//! `[-w/2, w/2] × [0, h] × [-d/2, d/2]`.

use super::primitives::MeshBuilder;
use domowik_format::{
    CurtainPanels, CurtainParams, DetailLevel, FootprintShape, RugParams, WallDecorParams,
    WallDecorStyle,
};

const RUG_WARM: [f64; 4] = [0.76, 0.68, 0.58, 1.0];
const RUG_BORDER: [f64; 4] = [0.88, 0.84, 0.78, 1.0];
const CURTAIN_FABRIC: [f64; 4] = [0.86, 0.83, 0.79, 1.0];
const CURTAIN_ROD: [f64; 4] = [0.26, 0.25, 0.24, 1.0];
const CURTAIN_RING: [f64; 4] = [0.68, 0.57, 0.36, 1.0];
const ART_FRAME: [f64; 4] = [0.54, 0.40, 0.28, 1.0];
const MIRROR_FRAME: [f64; 4] = [0.25, 0.26, 0.28, 1.0];
const CANVAS: [f64; 4] = [0.79, 0.72, 0.64, 1.0];
const ART_MAT: [f64; 4] = [0.95, 0.94, 0.91, 1.0];
const MIRROR_GLASS: [f64; 4] = [0.76, 0.84, 0.88, 1.0];

pub(crate) fn build_rug(p: &RugParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let rug_mat = b.material("rug", "Rug Pile", RUG_WARM)?;
    let border_mat = b.material("border", "Border", RUG_BORDER)?;
    let segs = match p.detail {
        DetailLevel::Simple => 16,
        DetailLevel::Standard => 24,
        DetailLevel::Detailed => 28,
    };

    match p.shape {
        FootprintShape::Round => {
            if p.border {
                let base_h = h * 0.72;
                let inner_h = h;
                b.add_ellipse_cyl(
                    0.0,
                    base_h * 0.5,
                    0.0,
                    w * 0.5,
                    d * 0.5,
                    w * 0.5,
                    d * 0.5,
                    base_h,
                    segs,
                    &border_mat,
                )?;
                b.add_ellipse_cyl(
                    0.0,
                    inner_h * 0.5,
                    0.0,
                    w * 0.42,
                    d * 0.42,
                    w * 0.42,
                    d * 0.42,
                    inner_h,
                    segs,
                    &rug_mat,
                )?;
            } else {
                b.add_ellipse_cyl(
                    0.0,
                    h * 0.5,
                    0.0,
                    w * 0.5,
                    d * 0.5,
                    w * 0.5,
                    d * 0.5,
                    h,
                    segs,
                    &rug_mat,
                )?;
            }
        }
        FootprintShape::Rectangular => {
            if p.border {
                let base_h = h * 0.72;
                b.add_box(0.0, base_h * 0.5, 0.0, w, base_h, d, &border_mat)?;
                let border_w = (w.min(d) * 0.09).clamp(0.05, 0.16);
                b.add_box(
                    0.0,
                    h * 0.5,
                    0.0,
                    (w - 2.0 * border_w).max(0.1),
                    h,
                    (d - 2.0 * border_w).max(0.1),
                    &rug_mat,
                )?;
            } else {
                b.add_box(0.0, h * 0.5, 0.0, w, h, d, &rug_mat)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn build_curtain(p: &CurtainParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let fabric_mat = b.material("fabric", "Drapery", CURTAIN_FABRIC)?;
    let rod_mat = b.material("rod", "Curtain Rod", CURTAIN_ROD)?;
    let ring_mat = b.material("rings", "Rings & Finials", CURTAIN_RING)?;

    let rod_r = (d * 0.14).clamp(0.008, (d * 0.42).min(0.018));
    let rod_y = h - rod_r;
    // Curtain rod spanning full width ±w/2, plus end finials
    let finial_w = (rod_r * 2.0).min(w * 0.05);
    let rod_len = (w - 2.0 * finial_w).max(0.1);
    let bracket_h = (rod_r * 2.0).min(0.024);
    b.add_hcyl(0.0, rod_y, 0.0, rod_r, rod_len, true, 10, &rod_mat)?;
    for sx in [-1.0, 1.0] {
        b.add_box(
            sx * (w * 0.5 - finial_w * 0.5),
            rod_y,
            0.0,
            finial_w,
            rod_r * 2.0,
            rod_r * 2.0,
            &ring_mat,
        )?;
        // Wall bracket reaching back +d/2 without exceeding h
        b.add_box(
            sx * (w * 0.44),
            rod_y,
            d * 0.25,
            0.018,
            bracket_h,
            d * 0.5,
            &rod_mat,
        )?;
    }

    // Draped panel folds reaching Y=0 and full Z depth [-d/2, d/2]
    let drape_h = (rod_y - rod_r - 0.012).max(0.2);
    let drape_cy = drape_h * 0.5;
    let folds_per_panel = match p.detail {
        DetailLevel::Simple => 2usize,
        DetailLevel::Standard => 4usize,
        DetailLevel::Detailed => 6usize,
    };

    let panels: Vec<(f64, f64)> = match p.panels {
        CurtainPanels::Double => {
            let pw = (w * 0.26).clamp(0.14, 0.55);
            vec![
                (-w * 0.5 + pw * 0.5 + 0.02, pw),
                (w * 0.5 - pw * 0.5 - 0.02, pw),
            ]
        }
        CurtainPanels::Single => {
            let pw = (w * 0.38).clamp(0.18, 0.85);
            vec![(-w * 0.5 + pw * 0.5 + 0.02, pw)]
        }
    };

    for (pcx, pw) in panels {
        let fold_w = pw / (folds_per_panel as f64);
        for i in 0..folds_per_panel {
            let fx = pcx - pw * 0.5 + fold_w * 0.5 + (i as f64) * fold_w;
            let wave = if i % 2 == 0 { -1.0 } else { 1.0 };
            let fold_d = d * 0.62;
            let fz = wave * (d * 0.5 - fold_d * 0.5);
            b.add_box(
                fx,
                drape_cy,
                fz,
                fold_w * 0.96,
                drape_h,
                fold_d,
                &fabric_mat,
            )?;
            if p.detail != DetailLevel::Simple {
                // Curtain ring connecting fold top to rod strictly inside [0, h] × [-d/2, d/2]
                let ring_h = rod_r * 2.0;
                let ring_d = (rod_r * 2.0).min(d);
                b.add_box(
                    fx,
                    rod_y - rod_r * 0.2,
                    0.0,
                    0.012,
                    ring_h,
                    ring_d,
                    &ring_mat,
                )?;
            }
        }
    }

    Ok(())
}

pub(crate) fn build_wall_decor(p: &WallDecorParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let frame_col = match p.style {
        WallDecorStyle::FramedArt => ART_FRAME,
        WallDecorStyle::Mirror => MIRROR_FRAME,
    };
    let frame_mat = b.material("frame", "Frame", frame_col)?;
    let border_t = (w.min(h) * 0.075).clamp(0.020, 0.055);
    let back_d = d * 0.35;
    let rim_d = d;
    let segs = match p.detail {
        DetailLevel::Simple => 16,
        DetailLevel::Standard => 24,
        DetailLevel::Detailed => 28,
    };

    match p.shape {
        FootprintShape::Round => {
            // Solid backplate at +Z + hollow annular bezel spanning exact [-d/2, d/2]
            // so interior mirror glass or mat/artwork is cleanly recessed and visible.
            b.add_ellipse_disc_z(
                0.0,
                h * 0.5,
                d * 0.5 - back_d * 0.5,
                w * 0.5,
                h * 0.5,
                back_d,
                segs,
                &frame_mat,
            )?;
            let inner_rx = (w * 0.5 - border_t).max(0.04);
            let inner_ry = (h * 0.5 - border_t).max(0.04);
            b.add_ellipse_annulus_z(
                0.0,
                h * 0.5,
                0.0,
                w * 0.5,
                h * 0.5,
                inner_rx,
                inner_ry,
                rim_d,
                segs,
                &frame_mat,
            )?;
            let cavity_back_z = d * 0.5 - back_d;
            match p.style {
                WallDecorStyle::Mirror => {
                    let glass_mat = b.material("glass", "Mirror Glass", MIRROR_GLASS)?;
                    let glass_d = d * 0.25;
                    b.add_ellipse_disc_z(
                        0.0,
                        h * 0.5,
                        cavity_back_z - glass_d * 0.5,
                        inner_rx,
                        inner_ry,
                        glass_d,
                        segs,
                        &glass_mat,
                    )?;
                }
                WallDecorStyle::FramedArt => {
                    let mat_board = b.material("mat", "Mat Board", ART_MAT)?;
                    let canvas_mat = b.material("canvas", "Artwork", CANVAS)?;
                    let mat_d = d * 0.18;
                    let canvas_d = d * 0.16;
                    b.add_ellipse_disc_z(
                        0.0,
                        h * 0.5,
                        cavity_back_z - mat_d * 0.5,
                        inner_rx,
                        inner_ry,
                        mat_d,
                        segs,
                        &mat_board,
                    )?;
                    b.add_ellipse_disc_z(
                        0.0,
                        h * 0.5,
                        cavity_back_z - mat_d - canvas_d * 0.5,
                        inner_rx * 0.78,
                        inner_ry * 0.78,
                        canvas_d,
                        segs,
                        &canvas_mat,
                    )?;
                }
            }
        }
        FootprintShape::Rectangular => {
            // Backing panel at +Z
            b.add_box(
                0.0,
                h * 0.5,
                d * 0.5 - back_d * 0.5,
                w,
                h,
                back_d,
                &frame_mat,
            )?;
            // Four mitered frame rails reaching exact [-w/2, w/2] × [0, h] × [-d/2, d/2]
            b.add_box(0.0, h - border_t * 0.5, 0.0, w, border_t, rim_d, &frame_mat)?;
            b.add_box(0.0, border_t * 0.5, 0.0, w, border_t, rim_d, &frame_mat)?;
            let side_h = (h - 2.0 * border_t).max(0.04);
            for sx in [-1.0, 1.0] {
                b.add_box(
                    sx * (w * 0.5 - border_t * 0.5),
                    h * 0.5,
                    0.0,
                    border_t,
                    side_h,
                    rim_d,
                    &frame_mat,
                )?;
            }
            let inner_w = (w - 2.0 * border_t).max(0.04);
            let inner_h = side_h;
            match p.style {
                WallDecorStyle::Mirror => {
                    let glass_mat = b.material("glass", "Mirror Glass", MIRROR_GLASS)?;
                    b.add_box(
                        0.0,
                        h * 0.5,
                        -d * 0.08,
                        inner_w,
                        inner_h,
                        d * 0.45,
                        &glass_mat,
                    )?;
                }
                WallDecorStyle::FramedArt => {
                    let mat_board = b.material("mat", "Mat Board", ART_MAT)?;
                    let canvas_mat = b.material("canvas", "Artwork", CANVAS)?;
                    b.add_box(0.0, h * 0.5, 0.0, inner_w, inner_h, d * 0.35, &mat_board)?;
                    let inset = (inner_w.min(inner_h) * 0.12).clamp(0.015, 0.055);
                    b.add_box(
                        0.0,
                        h * 0.5,
                        -d * 0.10,
                        (inner_w - 2.0 * inset).max(0.02),
                        (inner_h - 2.0 * inset).max(0.02),
                        d * 0.32,
                        &canvas_mat,
                    )?;
                }
            }
        }
    }
    Ok(())
}
