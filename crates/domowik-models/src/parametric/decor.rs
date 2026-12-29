//! Procedural generators for Rugs, Curtains, Wall Decor (Mirrors & Framed Art),
//! Light Switches, and Wall Receptacles.
//!
//! All geometry rests at `Y = 0` and respects exact overall exterior bounds
//! `[-w/2, w/2] × [0, h] × [-d/2, d/2]`.

use super::primitives::MeshBuilder;
use domowik_format::{
    CurtainPanels, CurtainParams, DetailLevel, FootprintShape, LightSwitchParams, ReceptacleParams,
    ReceptacleStyle, RugParams, SwitchStyle, WallDecorParams, WallDecorStyle,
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
const WALL_PLATE: [f64; 4] = [0.95, 0.94, 0.91, 1.0];
const ELECTRICAL_FACE: [f64; 4] = [0.89, 0.88, 0.85, 1.0];
const ELECTRICAL_ACCENT: [f64; 4] = [0.18, 0.19, 0.22, 1.0];
const GFCI_RESET: [f64; 4] = [0.76, 0.29, 0.25, 1.0];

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

pub(crate) fn build_light_switch(p: &LightSwitchParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let plate_mat = b.material("plate", "Wall Plate", WALL_PLATE)?;
    let switch_mat = b.material("switch", "Switch", ELECTRICAL_FACE)?;
    let accent_mat = b.material("accent", "Trim & Bezel", ELECTRICAL_ACCENT)?;

    let plate_frac = match p.style {
        SwitchStyle::Decora | SwitchStyle::EuRocker => 0.46,
        SwitchStyle::Toggle | SwitchStyle::Dimmer => 0.36,
    };
    let plate_t = d * plate_frac;
    let plate_cz = d * 0.5 - plate_t * 0.5;
    let plate_front_z = d * 0.5 - plate_t;
    let avail_d = d - plate_t;

    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, h * 0.5, plate_cz, w, h, plate_t, &plate_mat)?;
    } else {
        let bevel = (plate_t * 0.25).min(0.0025);
        b.add_bevel_box(
            0.0,
            h * 0.5,
            plate_cz,
            w,
            h,
            plate_t,
            bevel,
            bevel,
            &plate_mat,
        )?;
    }

    let gangs = usize::from(p.resolved_gangs());
    let margin_x = (w * 0.10).clamp(0.006, 0.016);
    let usable_w = (w - 2.0 * margin_x).max(0.024);
    let slot_w = usable_w / (gangs as f64);

    for i in 0..gangs {
        let gx = -usable_w * 0.5 + slot_w * (i as f64 + 0.5);
        match p.style {
            SwitchStyle::Decora => {
                let bezel_w = (slot_w * 0.68).clamp(0.016, 0.038);
                let bezel_h = (h * 0.56).clamp(0.028, 0.068);
                let pad_w = bezel_w * 0.84;
                let pad_h = bezel_h * 0.88;
                let pad_t = (avail_d * 0.36).clamp(0.0018, 0.006);
                let sin_a = ((avail_d * 0.85 - pad_t) / pad_h).clamp(0.01, 0.16);
                let cos_a = (1.0 - sin_a * sin_a).sqrt();
                let rx_deg = sin_a.asin().to_degrees();
                let z_half = 0.5 * (pad_h * sin_a + pad_t * cos_a);
                let pad_cz = -d * 0.5 + z_half;
                let pad_back_z = pad_cz + z_half;
                // Size bezel depth from plate front past the tilted paddle's back face
                // so the actuator never floats at deep/compact custom dimensions.
                let bezel_d =
                    (plate_front_z - pad_back_z + 0.001).clamp(avail_d * 0.48, avail_d * 0.92);
                b.add_box(
                    gx,
                    h * 0.5,
                    plate_front_z - bezel_d * 0.5,
                    bezel_w,
                    bezel_h,
                    bezel_d,
                    &accent_mat,
                )?;
                b.add_rot_box(
                    gx,
                    h * 0.5,
                    pad_cz,
                    pad_w,
                    pad_h,
                    pad_t,
                    rx_deg,
                    0.0,
                    0.0,
                    &switch_mat,
                )?;
                if p.detail != DetailLevel::Simple && h >= 0.080 {
                    let screw_dy = (bezel_h * 0.5 + (h - bezel_h) * 0.24).min(h * 0.44);
                    for sy in [-1.0, 1.0] {
                        b.add_box(
                            gx,
                            h * 0.5 + sy * screw_dy,
                            plate_front_z - 0.0008,
                            0.003,
                            0.003,
                            0.0016,
                            &accent_mat,
                        )?;
                    }
                }
            }
            SwitchStyle::Toggle => {
                let bezel_w = (slot_w * 0.34).clamp(0.010, 0.018);
                let bezel_h = (h * 0.24).clamp(0.015, 0.028);
                let bezel_d = avail_d * 0.24;
                b.add_box(
                    gx,
                    h * 0.5,
                    plate_front_z - bezel_d * 0.5,
                    bezel_w,
                    bezel_h,
                    bezel_d,
                    &accent_mat,
                )?;
                let bat_w = (bezel_w * 0.56).clamp(0.0045, 0.009);
                let bat_h = (bezel_h * 0.40).clamp(0.0055, 0.010);
                let ang = 18.0_f64.to_radians();
                let max_bat_d = ((d - bat_h * ang.sin()) / ang.cos()).max(0.003);
                let bat_d = (avail_d * 0.92).min(max_bat_d).max(0.003);
                let z_half = 0.5 * (bat_h * ang.sin() + bat_d * ang.cos());
                let bat_cz = -d * 0.5 + z_half;
                b.add_rot_box(
                    gx,
                    h * 0.5 + bat_h * 0.12,
                    bat_cz,
                    bat_w,
                    bat_h,
                    bat_d,
                    -18.0,
                    0.0,
                    0.0,
                    &switch_mat,
                )?;
                if p.detail != DetailLevel::Simple && h >= 0.075 {
                    let screw_dy = (bezel_h * 0.5 + (h - bezel_h) * 0.22).min(h * 0.44);
                    for sy in [-1.0, 1.0] {
                        b.add_box(
                            gx,
                            h * 0.5 + sy * screw_dy,
                            plate_front_z - 0.0008,
                            0.003,
                            0.003,
                            0.0016,
                            &accent_mat,
                        )?;
                    }
                }
            }
            SwitchStyle::EuRocker => {
                let outer_s = (slot_w * 0.78).min(h * 0.72).max(0.022);
                let rock_s = outer_s * 0.88;
                let rock_t = (avail_d * 0.42).clamp(0.002, 0.007);
                let sin_a = ((avail_d * 0.88 - rock_t) / rock_s).clamp(0.01, 0.14);
                let cos_a = (1.0 - sin_a * sin_a).sqrt();
                let rx_deg = sin_a.asin().to_degrees();
                let z_half = 0.5 * (rock_s * sin_a + rock_t * cos_a);
                let rock_cz = -d * 0.5 + z_half;
                let rock_back_z = rock_cz + z_half;
                let rim_d =
                    (plate_front_z - rock_back_z + 0.001).clamp(avail_d * 0.55, avail_d * 0.92);
                b.add_box(
                    gx,
                    h * 0.5,
                    plate_front_z - rim_d * 0.5,
                    outer_s,
                    outer_s,
                    rim_d,
                    &accent_mat,
                )?;
                b.add_rot_box(
                    gx,
                    h * 0.5,
                    rock_cz,
                    rock_s,
                    rock_s,
                    rock_t,
                    rx_deg,
                    0.0,
                    0.0,
                    &switch_mat,
                )?;
            }
            SwitchStyle::Dimmer => {
                let bezel_w = (slot_w * 0.72).clamp(0.018, 0.042);
                let bezel_h = (h * 0.58).clamp(0.028, 0.070);
                let bezel_d = avail_d * 0.22;
                b.add_box(
                    gx,
                    h * 0.5,
                    plate_front_z - bezel_d * 0.5,
                    bezel_w,
                    bezel_h,
                    bezel_d,
                    &accent_mat,
                )?;
                // Left Decora paddle
                let pad_w = bezel_w * 0.56;
                let pad_h = bezel_h * 0.88;
                let pad_d = avail_d * 0.52;
                let pad_cx = gx - bezel_w * 0.16;
                b.add_box(
                    pad_cx,
                    h * 0.5,
                    plate_front_z - pad_d * 0.5,
                    pad_w,
                    pad_h,
                    pad_d,
                    &switch_mat,
                )?;
                // Right dimmer slider channel + protruding thumb reaching exact -d/2
                let track_x = gx + bezel_w * 0.28;
                let track_w = (bezel_w * 0.16).clamp(0.0025, 0.005);
                b.add_box(
                    track_x,
                    h * 0.5,
                    plate_front_z - avail_d * 0.34,
                    track_w,
                    pad_h * 0.84,
                    avail_d * 0.30,
                    &accent_mat,
                )?;
                let knob_d = (avail_d * 0.72).max(0.0025);
                let knob_w = (bezel_w * 0.22).clamp(0.004, 0.009);
                let knob_h = (pad_h * 0.18).clamp(0.005, 0.011);
                b.add_box(
                    track_x,
                    h * 0.5 + pad_h * 0.16,
                    -d * 0.5 + knob_d * 0.5,
                    knob_w,
                    knob_h,
                    knob_d,
                    &switch_mat,
                )?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn add_na_outlet_slots(
    b: &mut MeshBuilder,
    cx: f64,
    cy: f64,
    front_z: f64,
    slot_d: f64,
    face_w: f64,
    face_h: f64,
    accent_mat: &std::sync::Arc<crate::appearance::ModelMaterial>,
) -> Result<(), String> {
    let cz = front_z + slot_d * 0.5;
    let blade_w = (face_w * 0.09).clamp(0.0018, 0.0030);
    let neutral_h = (face_h * 0.36).clamp(0.0050, 0.0095);
    let hot_h = neutral_h * 0.82;
    let blade_dx = (face_w * 0.22).clamp(0.0038, 0.0072);
    let blade_y = cy + face_h * 0.12;
    // Left neutral blade (taller)
    b.add_box(
        cx - blade_dx,
        blade_y,
        cz,
        blade_w,
        neutral_h,
        slot_d,
        accent_mat,
    )?;
    // Right hot blade
    b.add_box(
        cx + blade_dx,
        blade_y,
        cz,
        blade_w,
        hot_h,
        slot_d,
        accent_mat,
    )?;
    // Bottom center ground pin aperture
    let gnd_s = (face_w * 0.14).clamp(0.0026, 0.0044);
    b.add_box(cx, cy - face_h * 0.24, cz, gnd_s, gnd_s, slot_d, accent_mat)?;
    Ok(())
}

pub(crate) fn build_receptacle(p: &ReceptacleParams, b: &mut MeshBuilder) -> Result<(), String> {
    let w = p.width_mm / 1000.0;
    let d = p.depth_mm / 1000.0;
    let h = p.height_mm / 1000.0;

    let plate_mat = b.material("plate", "Wall Plate", WALL_PLATE)?;
    let outlet_mat = b.material("outlet", "Outlet Face", ELECTRICAL_FACE)?;
    let accent_mat = b.material("accent", "Slots & Contacts", ELECTRICAL_ACCENT)?;

    let plate_t = d * 0.52;
    let plate_cz = d * 0.5 - plate_t * 0.5;
    let plate_front_z = d * 0.5 - plate_t;
    let avail_d = d - plate_t;

    if p.detail == DetailLevel::Simple {
        b.add_box(0.0, h * 0.5, plate_cz, w, h, plate_t, &plate_mat)?;
    } else {
        let bevel = (plate_t * 0.25).min(0.0025);
        b.add_bevel_box(
            0.0,
            h * 0.5,
            plate_cz,
            w,
            h,
            plate_t,
            bevel,
            bevel,
            &plate_mat,
        )?;
    }

    let gangs = usize::from(p.resolved_gangs());
    let margin_x = (w * 0.10).clamp(0.006, 0.016);
    let usable_w = (w - 2.0 * margin_x).max(0.024);
    let slot_w = usable_w / (gangs as f64);

    let indicator_mat = if p.style == ReceptacleStyle::GfciNa {
        Some(b.material("indicator", "GFCI Reset", GFCI_RESET)?)
    } else {
        None
    };

    for i in 0..gangs {
        let gx = -usable_w * 0.5 + slot_w * (i as f64 + 0.5);
        match p.style {
            ReceptacleStyle::DuplexNa => {
                let sock_w = (slot_w * 0.64).clamp(0.018, 0.036);
                let sock_h = (h * 0.24).clamp(0.014, 0.030);
                let sock_dy = (h * 0.18).clamp(sock_h * 0.62, h * 0.24);
                let slot_relief = (avail_d * 0.22).clamp(0.0006, 0.0018);
                let body_d = (avail_d - slot_relief).max(0.002);
                let body_cz = plate_front_z - body_d * 0.5;
                for sy in [-1.0, 1.0] {
                    let cy = h * 0.5 + sy * sock_dy;
                    b.add_box(gx, cy, body_cz, sock_w, sock_h, body_d, &outlet_mat)?;
                    add_na_outlet_slots(
                        b,
                        gx,
                        cy,
                        -d * 0.5,
                        slot_relief,
                        sock_w,
                        sock_h,
                        &accent_mat,
                    )?;
                }
                if p.detail != DetailLevel::Simple {
                    b.add_box(
                        gx,
                        h * 0.5,
                        plate_front_z - 0.0008,
                        0.0032,
                        0.0032,
                        0.0016,
                        &accent_mat,
                    )?;
                }
            }
            ReceptacleStyle::GfciNa => {
                let face_w = (slot_w * 0.68).clamp(0.018, 0.038);
                let face_h = (h * 0.64).clamp(0.030, 0.076);
                let btn_relief = (avail_d * 0.30).clamp(0.0010, 0.0026);
                let body_d = (avail_d - btn_relief).max(0.002);
                let body_front_z = plate_front_z - body_d;
                b.add_box(
                    gx,
                    h * 0.5,
                    plate_front_z - body_d * 0.5,
                    face_w,
                    face_h,
                    body_d,
                    &outlet_mat,
                )?;
                let slot_d = (btn_relief * 0.55).max(0.0005);
                let sock_h = face_h * 0.32;
                for sy in [-1.0, 1.0] {
                    add_na_outlet_slots(
                        b,
                        gx,
                        h * 0.5 + sy * face_h * 0.32,
                        body_front_z - slot_d,
                        slot_d,
                        face_w * 0.88,
                        sock_h,
                        &accent_mat,
                    )?;
                }
                // Central TEST & RESET buttons proud to exact -d/2
                let btn_w = (face_w * 0.44).clamp(0.007, 0.016);
                let btn_h = (face_h * 0.095).clamp(0.0032, 0.0068);
                let btn_dy = btn_h * 0.72;
                let btn_cz = -d * 0.5 + btn_relief * 0.5;
                // Upper TEST button (dark charcoal)
                b.add_box(
                    gx,
                    h * 0.5 + btn_dy,
                    btn_cz,
                    btn_w,
                    btn_h,
                    btn_relief,
                    &accent_mat,
                )?;
                // Lower RESET button (distinct GFCI reset indicator color)
                b.add_box(
                    gx,
                    h * 0.5 - btn_dy,
                    btn_cz,
                    btn_w,
                    btn_h,
                    btn_relief,
                    indicator_mat.as_ref().expect("gfci reset material"),
                )?;
            }
            ReceptacleStyle::SchukoEu => {
                let r_out = (slot_w * 0.39).min(h * 0.37).max(0.012);
                let r_in = r_out * 0.70;
                let segs = match p.detail {
                    DetailLevel::Simple => 12,
                    DetailLevel::Standard => 16,
                    DetailLevel::Detailed => 20,
                };
                // Outer circular bezel ring reaching exact -d/2
                b.add_ellipse_annulus_z(
                    gx,
                    h * 0.5,
                    plate_front_z - avail_d * 0.5,
                    r_out,
                    r_out,
                    r_in,
                    r_in,
                    avail_d,
                    segs,
                    &outlet_mat,
                )?;
                // Recessed socket cavity floor
                let floor_d = avail_d * 0.30;
                let floor_front_z = plate_front_z - floor_d;
                b.add_ellipse_disc_z(
                    gx,
                    h * 0.5,
                    plate_front_z - floor_d * 0.5,
                    r_in,
                    r_in,
                    floor_d,
                    segs,
                    &outlet_mat,
                )?;
                // Two horizontal Schuko pin holes inside the well
                let pin_r = (r_in * 0.16).clamp(0.0018, 0.0032);
                let pin_dx = r_in * 0.44;
                let pin_d = avail_d * 0.18;
                for sx in [-1.0, 1.0] {
                    b.add_ellipse_disc_z(
                        gx + sx * pin_dx,
                        h * 0.5,
                        floor_front_z - pin_d * 0.5,
                        pin_r,
                        pin_r,
                        pin_d,
                        8,
                        &accent_mat,
                    )?;
                }
                // Top and bottom earth grounding clips
                let clip_w = (r_in * 0.24).clamp(0.0024, 0.0046);
                let clip_h = (r_in * 0.18).clamp(0.0020, 0.0036);
                let clip_d = avail_d * 0.55;
                for sy in [-1.0, 1.0] {
                    b.add_box(
                        gx,
                        h * 0.5 + sy * (r_in - clip_h * 0.5),
                        plate_front_z - floor_d - clip_d * 0.5,
                        clip_w,
                        clip_h,
                        clip_d,
                        &accent_mat,
                    )?;
                }
            }
            ReceptacleStyle::UsbNa => {
                let face_w = (slot_w * 0.70).clamp(0.020, 0.040);
                let face_h = (h * 0.64).clamp(0.030, 0.076);
                let slot_relief = (avail_d * 0.22).clamp(0.0006, 0.0018);
                let body_d = (avail_d - slot_relief).max(0.002);
                b.add_box(
                    gx,
                    h * 0.5,
                    plate_front_z - body_d * 0.5,
                    face_w,
                    face_h,
                    body_d,
                    &outlet_mat,
                )?;
                let sock_cx = gx - face_w * 0.14;
                let sock_w = face_w * 0.58;
                let sock_h = face_h * 0.34;
                for sy in [-1.0, 1.0] {
                    add_na_outlet_slots(
                        b,
                        sock_cx,
                        h * 0.5 + sy * face_h * 0.25,
                        -d * 0.5,
                        slot_relief,
                        sock_w,
                        sock_h,
                        &accent_mat,
                    )?;
                }
                // Dual stacked USB-A / USB-C ports on right side
                let usb_cx = gx + face_w * 0.28;
                let usb_w = (face_w * 0.14).clamp(0.0028, 0.0052);
                let usb_a_h = (face_h * 0.17).clamp(0.006, 0.013);
                let usb_c_h = (face_h * 0.11).clamp(0.004, 0.0085);
                b.add_box(
                    usb_cx,
                    h * 0.5 + face_h * 0.13,
                    -d * 0.5 + slot_relief * 0.5,
                    usb_w,
                    usb_a_h,
                    slot_relief,
                    &accent_mat,
                )?;
                b.add_box(
                    usb_cx,
                    h * 0.5 - face_h * 0.13,
                    -d * 0.5 + slot_relief * 0.5,
                    usb_w * 0.78,
                    usb_c_h,
                    slot_relief,
                    &accent_mat,
                )?;
            }
        }
    }
    Ok(())
}
