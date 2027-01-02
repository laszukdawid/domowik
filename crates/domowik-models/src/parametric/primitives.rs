//! Reusable procedural geometry primitives for Rust-core parametric furniture.
//!
//! Coordinate convention matches glTF / `domowik-models`:
//! - Units are metres (`+Y` up, local front faces `-Z`, width along `X`, depth along `Z`).
//! - All geometry is emitted with explicit outward-facing normals and named
//!   semantic [`ModelMaterial`] slots for non-destructive appearance overrides.

use crate::appearance::ModelMaterial;
use crate::Triangle;
use domowik_format::{BaseStyle, DetailLevel, FrontStyle, HandleStyle};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::Arc;

/// Aggregate procedural safety bounds to prevent combinatorial blowup.
pub const MAX_PARAMETRIC_PARTS: usize = 512;
pub const MAX_PARAMETRIC_TRIANGLES: usize = 12_000;
pub const MAX_MATERIAL_SLOTS: usize = 16;

/// Pull placement on a door or drawer front face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullPlacement {
    None,
    CenterHorizontal,
    LeftEdge,
    RightEdge,
    CenterVertical,
}

/// Bounded accumulator of procedural triangles with named semantic materials.
pub struct MeshBuilder {
    triangles: Vec<Triangle>,
    parts: usize,
    materials: BTreeMap<&'static str, Arc<ModelMaterial>>,
}

impl MeshBuilder {
    pub fn new() -> Self {
        Self {
            triangles: Vec::with_capacity(256),
            parts: 0,
            materials: BTreeMap::new(),
        }
    }

    /// Registers or fetches a named semantic material slot.
    pub fn material(
        &mut self,
        key: &'static str,
        name: &'static str,
        rgba: [f64; 4],
    ) -> Result<Arc<ModelMaterial>, String> {
        if let Some(existing) = self.materials.get(key) {
            return Ok(existing.clone());
        }
        if self.materials.len() >= MAX_MATERIAL_SLOTS {
            return Err("Parametric furniture exceeded maximum material slot budget".into());
        }
        let mat = Arc::new(ModelMaterial::new(key.to_owned(), name.to_owned(), rgba));
        self.materials.insert(key, mat.clone());
        Ok(mat)
    }

    pub(crate) fn charge_part(&mut self, extra_tris: usize) -> Result<(), String> {
        self.parts += 1;
        if self.parts > MAX_PARAMETRIC_PARTS {
            return Err("Parametric furniture exceeded part budget".into());
        }
        if self.triangles.len() + extra_tris > MAX_PARAMETRIC_TRIANGLES {
            return Err("Parametric furniture exceeded triangle budget".into());
        }
        Ok(())
    }

    pub(crate) fn push_tri(
        &mut self,
        a: [f64; 3],
        b: [f64; 3],
        c: [f64; 3],
        mat: &Arc<ModelMaterial>,
    ) {
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];
        if (nx * nx + ny * ny + nz * nz) < 1e-18 {
            return;
        }
        self.triangles.push(Triangle {
            points: [a, b, c],
            normals: None,
            color: mat.color,
            uv: [[0.0, 0.0]; 3],
            texture: None,
            material: mat.clone(),
        });
    }

    /// Axis-aligned solid box centered at `(cx, cy, cz)` with extents `(w, h, d)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_box(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        w: f64,
        h: f64,
        d: f64,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if w <= 1e-6 || h <= 1e-6 || d <= 1e-6 {
            return Ok(());
        }
        self.charge_part(12)?;
        let (hx, hy, hz) = (w * 0.5, h * 0.5, d * 0.5);
        let (x0, x1) = (cx - hx, cx + hx);
        let (y0, y1) = (cy - hy, cy + hy);
        let (z0, z1) = (cz - hz, cz + hz);
        // +Z (back)
        self.push_tri([x0, y0, z1], [x1, y0, z1], [x1, y1, z1], mat);
        self.push_tri([x0, y0, z1], [x1, y1, z1], [x0, y1, z1], mat);
        // -Z (front)
        self.push_tri([x1, y0, z0], [x0, y0, z0], [x0, y1, z0], mat);
        self.push_tri([x1, y0, z0], [x0, y1, z0], [x1, y1, z0], mat);
        // +X (right)
        self.push_tri([x1, y0, z1], [x1, y0, z0], [x1, y1, z0], mat);
        self.push_tri([x1, y0, z1], [x1, y1, z0], [x1, y1, z1], mat);
        // -X (left)
        self.push_tri([x0, y0, z0], [x0, y0, z1], [x0, y1, z1], mat);
        self.push_tri([x0, y0, z0], [x0, y1, z1], [x0, y1, z0], mat);
        // +Y (top)
        self.push_tri([x0, y1, z1], [x1, y1, z1], [x1, y1, z0], mat);
        self.push_tri([x0, y1, z1], [x1, y1, z0], [x0, y1, z0], mat);
        // -Y (bottom)
        self.push_tri([x0, y0, z0], [x1, y0, z0], [x1, y0, z1], mat);
        self.push_tri([x0, y0, z0], [x1, y0, z1], [x0, y0, z1], mat);
        Ok(())
    }

    /// Chamfered/beveled axis-aligned solid centered at `(cx, cy, cz)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_bevel_box(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        w: f64,
        h: f64,
        d: f64,
        b_xz: f64,
        b_y: f64,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if w <= 1e-6 || h <= 1e-6 || d <= 1e-6 {
            return Ok(());
        }
        let (hx, hy, hz) = (w * 0.5, h * 0.5, d * 0.5);
        let by = b_y.clamp(0.0, hy * 0.45);
        let bxz = b_xz.clamp(0.0, (hx * 0.45).min(hz * 0.45));
        if by <= 1e-6 && bxz <= 1e-6 {
            return self.add_box(cx, cy, cz, w, h, d, mat);
        }

        let profile = |rx: f64, rz: f64, chamfer: f64| -> Vec<[f64; 2]> {
            if chamfer > 1e-6 {
                let c = chamfer.min(rx * 0.45).min(rz * 0.45);
                vec![
                    [-rx + c, -rz],
                    [-rx, -rz + c],
                    [-rx, rz - c],
                    [-rx + c, rz],
                    [rx - c, rz],
                    [rx, rz - c],
                    [rx, -rz + c],
                    [rx - c, -rz],
                ]
            } else {
                vec![[-rx, -rz], [-rx, rz], [rx, rz], [rx, -rz]]
            }
        };

        let rings: Vec<(f64, Vec<[f64; 2]>)> = if by > 1e-6 {
            let inset = by.min(hx * 0.4).min(hz * 0.4);
            let inner_ch = (bxz - inset * 0.4).max(0.0);
            vec![
                (cy - hy, profile(hx - inset, hz - inset, inner_ch)),
                (cy - hy + by, profile(hx, hz, bxz)),
                (cy + hy - by, profile(hx, hz, bxz)),
                (cy + hy, profile(hx - inset, hz - inset, inner_ch)),
            ]
        } else {
            let p = profile(hx, hz, bxz);
            vec![(cy - hy, p.clone()), (cy + hy, p)]
        };

        let m = rings[0].1.len();
        let tri_est = (rings.len() - 1) * m * 2 + m * 2;
        self.charge_part(tri_est)?;

        for k in 0..(rings.len() - 1) {
            let (ya, ref pa) = rings[k];
            let (yb, ref pb) = rings[k + 1];
            for i in 0..m {
                let j = (i + 1) % m;
                let a0 = [cx + pa[i][0], ya, cz + pa[i][1]];
                let a1 = [cx + pa[j][0], ya, cz + pa[j][1]];
                let b0 = [cx + pb[i][0], yb, cz + pb[i][1]];
                let b1 = [cx + pb[j][0], yb, cz + pb[j][1]];
                self.push_tri(a0, a1, b1, mat);
                self.push_tri(a0, b1, b0, mat);
            }
        }
        let (y_top, ref p_top) = rings[rings.len() - 1];
        let c_top = [cx, y_top, cz];
        for i in 0..m {
            let j = (i + 1) % m;
            self.push_tri(
                c_top,
                [cx + p_top[i][0], y_top, cz + p_top[i][1]],
                [cx + p_top[j][0], y_top, cz + p_top[j][1]],
                mat,
            );
        }
        let (y_bot, ref p_bot) = rings[0];
        let c_bot = [cx, y_bot, cz];
        for i in 0..m {
            let j = (i + 1) % m;
            self.push_tri(
                c_bot,
                [cx + p_bot[j][0], y_bot, cz + p_bot[j][1]],
                [cx + p_bot[i][0], y_bot, cz + p_bot[i][1]],
                mat,
            );
        }
        Ok(())
    }

    /// Vertical frustum / tapered cylinder centered at `(cx, cy, cz)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_cyl(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        r_bot: f64,
        r_top: f64,
        h: f64,
        segs: usize,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if h <= 1e-6 || (r_bot <= 1e-6 && r_top <= 1e-6) {
            return Ok(());
        }
        let segs = segs.clamp(6, 24);
        self.charge_part(segs * 4)?;
        let (y0, y1) = (cy - h * 0.5, cy + h * 0.5);
        for i in 0..segs {
            let j = (i + 1) % segs;
            let a0 = 2.0 * PI * (i as f64) / (segs as f64);
            let a1 = 2.0 * PI * (j as f64) / (segs as f64);
            let (c0, s0) = (a0.cos(), a0.sin());
            let (c1, s1) = (a1.cos(), a1.sin());
            let b0 = [cx + r_bot * c0, y0, cz + r_bot * s0];
            let b1 = [cx + r_bot * c1, y0, cz + r_bot * s1];
            let t0 = [cx + r_top * c0, y1, cz + r_top * s0];
            let t1 = [cx + r_top * c1, y1, cz + r_top * s1];
            if r_bot > 1e-6 {
                self.push_tri(b0, t0, b1, mat);
                self.push_tri([cx, y0, cz], b0, b1, mat);
            }
            if r_top > 1e-6 {
                self.push_tri(t0, t1, b1, mat);
                self.push_tri([cx, y1, cz], t1, t0, mat);
            }
        }
        Ok(())
    }

    /// Horizontal cylinder oriented along `'x'` or `'z'`, centered at `(cx, cy, cz)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_hcyl(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        radius: f64,
        length: f64,
        along_x: bool,
        segs: usize,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if length <= 1e-6 || radius <= 1e-6 {
            return Ok(());
        }
        let segs = segs.clamp(6, 20);
        self.charge_part(segs * 4)?;
        let half = length * 0.5;
        let pt = |along: f64, u: f64, v: f64| -> [f64; 3] {
            if along_x {
                [cx + along, cy + u, cz + v]
            } else {
                [cx + u, cy + v, cz + along]
            }
        };
        let c_neg = pt(-half, 0.0, 0.0);
        let c_pos = pt(half, 0.0, 0.0);
        for i in 0..segs {
            let j = (i + 1) % segs;
            let a0 = 2.0 * PI * (i as f64) / (segs as f64);
            let a1 = 2.0 * PI * (j as f64) / (segs as f64);
            let p0 = pt(-half, radius * a0.cos(), radius * a0.sin());
            let p1 = pt(-half, radius * a1.cos(), radius * a1.sin());
            let q0 = pt(half, radius * a0.cos(), radius * a0.sin());
            let q1 = pt(half, radius * a1.cos(), radius * a1.sin());
            self.push_tri(p0, p1, q1, mat);
            self.push_tri(p0, q1, q0, mat);
            self.push_tri(c_pos, q0, q1, mat);
            self.push_tri(c_neg, p1, p0, mat);
        }
        Ok(())
    }

    /// Oriented box rotated by `(rx_deg, ry_deg, rz_deg)` about its center.
    #[allow(clippy::too_many_arguments)]
    pub fn add_rot_box(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        w: f64,
        h: f64,
        d: f64,
        rx_deg: f64,
        ry_deg: f64,
        rz_deg: f64,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if w <= 1e-6 || h <= 1e-6 || d <= 1e-6 {
            return Ok(());
        }
        self.charge_part(12)?;
        let (sx, cxr) = rx_deg.to_radians().sin_cos();
        let (sy, cyr) = ry_deg.to_radians().sin_cos();
        let (sz, czr) = rz_deg.to_radians().sin_cos();
        let rot = |v: [f64; 3]| -> [f64; 3] {
            let (mut x, mut y, mut z) = (v[0], v[1], v[2]);
            (y, z) = (cxr * y - sx * z, sx * y + cxr * z);
            (x, z) = (cyr * x + sy * z, -sy * x + cyr * z);
            (x, y) = (czr * x - sz * y, sz * x + czr * y);
            [cx + x, cy + y, cz + z]
        };
        let (hx, hy, hz) = (w * 0.5, h * 0.5, d * 0.5);
        let c = [
            rot([-hx, -hy, -hz]),
            rot([hx, -hy, -hz]),
            rot([hx, hy, -hz]),
            rot([-hx, hy, -hz]),
            rot([-hx, -hy, hz]),
            rot([hx, -hy, hz]),
            rot([hx, hy, hz]),
            rot([-hx, hy, hz]),
        ];
        let faces = [
            [4, 5, 6, 7], // +Z
            [1, 0, 3, 2], // -Z
            [5, 1, 2, 6], // +X
            [0, 4, 7, 3], // -X
            [7, 6, 2, 3], // +Y
            [0, 1, 5, 4], // -Y
        ];
        for [i0, i1, i2, i3] in faces {
            self.push_tri(c[i0], c[i1], c[i2], mat);
            self.push_tri(c[i0], c[i2], c[i3], mat);
        }
        Ok(())
    }

    /// Adds a cabinet base (recessed plinth, 4 tapered legs, or flush floor rail).
    /// Returns the vertical height `base_h` occupied by the base (`Y` from `0` to `base_h`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_cabinet_base(
        &mut self,
        w: f64,
        body_d: f64,
        body_cz: f64,
        base_style: BaseStyle,
        detail: DetailLevel,
        base_mat: &Arc<ModelMaterial>,
    ) -> Result<f64, String> {
        match base_style {
            BaseStyle::Plinth => {
                let h = 0.085;
                let inset_front = 0.042;
                let inset_side = 0.018;
                let pw = (w - 2.0 * inset_side).max(0.08);
                let pd = (body_d - inset_front - 0.014).max(0.08);
                let pz = body_cz + (inset_front - 0.014) * 0.5;
                self.add_box(0.0, h * 0.5, pz, pw, h, pd, base_mat)?;
                if detail == DetailLevel::Detailed {
                    // Subtle top plinth bead trim
                    self.add_box(
                        0.0,
                        h - 0.008,
                        pz - 0.004,
                        pw + 0.008,
                        0.014,
                        pd + 0.008,
                        base_mat,
                    )?;
                }
                Ok(h)
            }
            BaseStyle::Legs => {
                let h = 0.11;
                let inset_x = (w * 0.12).clamp(0.045, 0.075);
                let inset_z = (body_d * 0.14).clamp(0.045, 0.070);
                let r_bot = 0.014;
                let r_top = 0.023;
                let segs = if detail == DetailLevel::Simple { 6 } else { 10 };
                for sx in [-1.0, 1.0] {
                    for sz in [-1.0, 1.0] {
                        self.add_cyl(
                            sx * (w * 0.5 - inset_x),
                            h * 0.5,
                            body_cz + sz * (body_d * 0.5 - inset_z),
                            r_bot,
                            r_top,
                            h,
                            segs,
                            base_mat,
                        )?;
                    }
                }
                // Extra center support leg on wide cabinets (>= 1.5 m)
                if w >= 1.5 {
                    self.add_cyl(0.0, h * 0.5, body_cz, r_bot, r_top, h, segs, base_mat)?;
                }
                // Under-frame apron connecting legs
                if detail != DetailLevel::Simple {
                    self.add_box(
                        0.0,
                        h - 0.014,
                        body_cz,
                        (w - 2.0 * inset_x).max(0.06),
                        0.024,
                        (body_d - 2.0 * inset_z).max(0.06),
                        base_mat,
                    )?;
                }
                Ok(h)
            }
            BaseStyle::Floor => {
                let h = 0.020;
                self.add_box(0.0, h * 0.5, body_cz, w, h, body_d, base_mat)?;
                Ok(h)
            }
        }
    }

    /// Adds a front door or drawer face centered at `(cx, cy)` on front plane `front_z`
    /// (facing `-Z`). Hardware projection stays within `handle_projection_m(handle_style)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_front_panel(
        &mut self,
        cx: f64,
        cy: f64,
        front_z: f64,
        pw: f64,
        ph: f64,
        front_style: FrontStyle,
        handle_style: HandleStyle,
        pull: PullPlacement,
        detail: DetailLevel,
        panel_mat: &Arc<ModelMaterial>,
        recess_mat: &Arc<ModelMaterial>,
        handle_mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        let slab_t = 0.018;
        match front_style {
            FrontStyle::Flat => {
                if detail == DetailLevel::Simple {
                    self.add_box(cx, cy, front_z, pw, ph, slab_t, panel_mat)?;
                } else {
                    self.add_bevel_box(cx, cy, front_z, pw, ph, slab_t, 0.003, 0.003, panel_mat)?;
                }
            }
            FrontStyle::Shaker => {
                let stile = (pw * 0.14).min(ph * 0.20).clamp(0.024, 0.052);
                let inner_w = (pw - 2.0 * stile).max(0.02);
                let inner_h = (ph - 2.0 * stile).max(0.02);
                // Recessed center panel
                self.add_box(
                    cx,
                    cy,
                    front_z + 0.003,
                    inner_w + 0.006,
                    inner_h + 0.006,
                    0.010,
                    recess_mat,
                )?;
                // Perimeter rails and stiles proud of center panel
                let fz = front_z - 0.001;
                self.add_box(
                    cx,
                    cy + ph * 0.5 - stile * 0.5,
                    fz,
                    pw,
                    stile,
                    slab_t,
                    panel_mat,
                )?;
                self.add_box(
                    cx,
                    cy - ph * 0.5 + stile * 0.5,
                    fz,
                    pw,
                    stile,
                    slab_t,
                    panel_mat,
                )?;
                self.add_box(
                    cx - pw * 0.5 + stile * 0.5,
                    cy,
                    fz,
                    stile,
                    inner_h,
                    slab_t,
                    panel_mat,
                )?;
                self.add_box(
                    cx + pw * 0.5 - stile * 0.5,
                    cy,
                    fz,
                    stile,
                    inner_h,
                    slab_t,
                    panel_mat,
                )?;
            }
            FrontStyle::Louvered => {
                let stile = (pw * 0.12).min(ph * 0.18).clamp(0.024, 0.044);
                let inner_w = (pw - 2.0 * stile).max(0.02);
                let inner_h = (ph - 2.0 * stile).max(0.02);
                // Solid backing panel behind louvers
                self.add_box(
                    cx,
                    cy,
                    front_z + 0.004,
                    inner_w + 0.004,
                    inner_h + 0.004,
                    0.008,
                    recess_mat,
                )?;
                let fz = front_z - 0.001;
                self.add_box(
                    cx,
                    cy + ph * 0.5 - stile * 0.5,
                    fz,
                    pw,
                    stile,
                    slab_t,
                    panel_mat,
                )?;
                self.add_box(
                    cx,
                    cy - ph * 0.5 + stile * 0.5,
                    fz,
                    pw,
                    stile,
                    slab_t,
                    panel_mat,
                )?;
                self.add_box(
                    cx - pw * 0.5 + stile * 0.5,
                    cy,
                    fz,
                    stile,
                    inner_h,
                    slab_t,
                    panel_mat,
                )?;
                self.add_box(
                    cx + pw * 0.5 - stile * 0.5,
                    cy,
                    fz,
                    stile,
                    inner_h,
                    slab_t,
                    panel_mat,
                )?;
                let max_slats = match detail {
                    DetailLevel::Simple => 5,
                    DetailLevel::Standard => 9,
                    DetailLevel::Detailed => 14,
                };
                let slats = ((inner_h / 0.055).round() as usize).clamp(3, max_slats);
                let step = inner_h / (slats as f64 + 0.5);
                for i in 0..slats {
                    let sy = cy - inner_h * 0.5 + step * (i as f64 + 0.75);
                    self.add_rot_box(
                        cx,
                        sy,
                        front_z - 0.002,
                        inner_w - 0.004,
                        0.014,
                        0.010,
                        22.0,
                        0.0,
                        0.0,
                        panel_mat,
                    )?;
                }
            }
        }

        if handle_style == HandleStyle::None || pull == PullPlacement::None {
            return Ok(());
        }

        let face_z = front_z - slab_t * 0.5;
        let edge_inset = (pw * 0.12).clamp(0.028, 0.048);
        let (hx, hy, horiz) = match pull {
            PullPlacement::CenterHorizontal => (cx, cy, true),
            PullPlacement::LeftEdge => (cx - pw * 0.5 + edge_inset, cy - ph * 0.04, false),
            PullPlacement::RightEdge => (cx + pw * 0.5 - edge_inset, cy - ph * 0.04, false),
            PullPlacement::CenterVertical => (cx, cy, false),
            PullPlacement::None => return Ok(()),
        };

        match handle_style {
            HandleStyle::Bar => {
                let len = if horiz {
                    (pw * 0.30).clamp(0.08, 0.20)
                } else {
                    (ph * 0.16).clamp(0.11, 0.24)
                };
                let bar_z = face_z - 0.013;
                if horiz {
                    self.add_box(hx, hy, bar_z, len, 0.011, 0.010, handle_mat)?;
                    for sx in [-1.0, 1.0] {
                        self.add_box(
                            hx + sx * len * 0.38,
                            hy,
                            face_z - 0.006,
                            0.009,
                            0.009,
                            0.012,
                            handle_mat,
                        )?;
                    }
                } else {
                    self.add_box(hx, hy, bar_z, 0.011, len, 0.010, handle_mat)?;
                    for sy in [-1.0, 1.0] {
                        self.add_box(
                            hx,
                            hy + sy * len * 0.38,
                            face_z - 0.006,
                            0.009,
                            0.009,
                            0.012,
                            handle_mat,
                        )?;
                    }
                }
            }
            HandleStyle::Knob => {
                self.add_hcyl(hx, hy, face_z - 0.009, 0.012, 0.014, false, 8, handle_mat)?;
            }
            HandleStyle::Recessed => {
                if horiz {
                    let len = (pw * 0.24).clamp(0.07, 0.15);
                    self.add_box(hx, hy, face_z - 0.001, len, 0.018, 0.004, handle_mat)?;
                } else {
                    let len = (ph * 0.12).clamp(0.08, 0.16);
                    self.add_box(hx, hy, face_z - 0.001, 0.016, len, 0.004, handle_mat)?;
                }
            }
            HandleStyle::None => {}
        }
        Ok(())
    }

    /// Vertical elliptical frustum centered at `(cx, cy, cz)`. Rounds segment
    /// count to a multiple of 4 so cardinal vertices hit exact `±rx` and `±rz`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_ellipse_cyl(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        rx_bot: f64,
        rz_bot: f64,
        rx_top: f64,
        rz_top: f64,
        h: f64,
        segs: usize,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if h <= 1e-6 || (rx_bot <= 1e-6 && rx_top <= 1e-6) || (rz_bot <= 1e-6 && rz_top <= 1e-6) {
            return Ok(());
        }
        let segs = (segs.div_ceil(4) * 4).clamp(8, 28);
        self.charge_part(segs * 4)?;
        let (y0, y1) = (cy - h * 0.5, cy + h * 0.5);
        for i in 0..segs {
            let j = (i + 1) % segs;
            let a0 = 2.0 * PI * (i as f64) / (segs as f64);
            let a1 = 2.0 * PI * (j as f64) / (segs as f64);
            let (c0, s0) = (a0.cos(), a0.sin());
            let (c1, s1) = (a1.cos(), a1.sin());
            let b0 = [cx + rx_bot * c0, y0, cz + rz_bot * s0];
            let b1 = [cx + rx_bot * c1, y0, cz + rz_bot * s1];
            let t0 = [cx + rx_top * c0, y1, cz + rz_top * s0];
            let t1 = [cx + rx_top * c1, y1, cz + rz_top * s1];
            if rx_bot > 1e-6 && rz_bot > 1e-6 {
                self.push_tri(b0, t0, b1, mat);
                self.push_tri([cx, y0, cz], b0, b1, mat);
            }
            if rx_top > 1e-6 && rz_top > 1e-6 {
                self.push_tri(t0, t1, b1, mat);
                self.push_tri([cx, y1, cz], t1, t0, mat);
            }
        }
        Ok(())
    }

    /// Vertical elliptical disc extruded along Z (`[cz - depth/2, cz + depth/2]`),
    /// centered at `(cx, cy, cz)`. Rounds segments to a multiple of 4 so cardinal
    /// vertices hit exact `±rx` and `±ry`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_ellipse_disc_z(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        rx: f64,
        ry: f64,
        depth: f64,
        segs: usize,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if depth <= 1e-6 || rx <= 1e-6 || ry <= 1e-6 {
            return Ok(());
        }
        let segs = (segs.div_ceil(4) * 4).clamp(8, 28);
        self.charge_part(segs * 4)?;
        let (z0, z1) = (cz - depth * 0.5, cz + depth * 0.5);
        for i in 0..segs {
            let j = (i + 1) % segs;
            let a0 = 2.0 * PI * (i as f64) / (segs as f64);
            let a1 = 2.0 * PI * (j as f64) / (segs as f64);
            let (c0, s0) = (a0.cos(), a0.sin());
            let (c1, s1) = (a1.cos(), a1.sin());
            let f0 = [cx + rx * c0, cy + ry * s0, z0];
            let f1 = [cx + rx * c1, cy + ry * s1, z0];
            let b0 = [cx + rx * c0, cy + ry * s0, z1];
            let b1 = [cx + rx * c1, cy + ry * s1, z1];
            // Side rim (outward radial normal)
            self.push_tri(f0, b1, b0, mat);
            self.push_tri(f0, f1, b1, mat);
            // Front cap (-Z)
            self.push_tri([cx, cy, z0], f1, f0, mat);
            // Back cap (+Z)
            self.push_tri([cx, cy, z1], b0, b1, mat);
        }
        Ok(())
    }

    /// Hollow elliptical frame ring extruded along Z (`[cz - depth/2, cz + depth/2]`),
    /// centered at `(cx, cy, cz)`, with strictly outward-facing normals on outer rim,
    /// inner bore, front bezel (`-Z`), and back face (`+Z`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_ellipse_annulus_z(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        rx_out: f64,
        ry_out: f64,
        rx_in: f64,
        ry_in: f64,
        depth: f64,
        segs: usize,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if depth <= 1e-6 || rx_out <= rx_in + 1e-5 || ry_out <= ry_in + 1e-5 {
            return self.add_ellipse_disc_z(cx, cy, cz, rx_out, ry_out, depth, segs, mat);
        }
        let segs = (segs.div_ceil(4) * 4).clamp(8, 28);
        self.charge_part(segs * 8)?;
        let (z0, z1) = (cz - depth * 0.5, cz + depth * 0.5);
        for i in 0..segs {
            let j = (i + 1) % segs;
            let a0 = 2.0 * PI * (i as f64) / (segs as f64);
            let a1 = 2.0 * PI * (j as f64) / (segs as f64);
            let (c0, s0) = (a0.cos(), a0.sin());
            let (c1, s1) = (a1.cos(), a1.sin());
            let of0 = [cx + rx_out * c0, cy + ry_out * s0, z0];
            let of1 = [cx + rx_out * c1, cy + ry_out * s1, z0];
            let ob0 = [cx + rx_out * c0, cy + ry_out * s0, z1];
            let ob1 = [cx + rx_out * c1, cy + ry_out * s1, z1];
            let if0 = [cx + rx_in * c0, cy + ry_in * s0, z0];
            let if1 = [cx + rx_in * c1, cy + ry_in * s1, z0];
            let ib0 = [cx + rx_in * c0, cy + ry_in * s0, z1];
            let ib1 = [cx + rx_in * c1, cy + ry_in * s1, z1];
            // Outer rim (outward radial)
            self.push_tri(of0, ob1, ob0, mat);
            self.push_tri(of0, of1, ob1, mat);
            // Inner bore (inward radial toward center)
            self.push_tri(if0, ib0, ib1, mat);
            self.push_tri(if0, ib1, if1, mat);
            // Front bezel (-Z)
            self.push_tri(of0, if0, if1, mat);
            self.push_tri(of0, if1, of1, mat);
            // Back bezel (+Z)
            self.push_tri(ob0, ib1, ib0, mat);
            self.push_tri(ob0, ob1, ib1, mat);
        }
        Ok(())
    }

    /// Horizontal elliptical torus ring centered at `(cx, cy, cz)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_ring(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        rx: f64,
        rz: f64,
        r_tube: f64,
        segs: usize,
        tube_segs: usize,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        if rx <= r_tube || rz <= r_tube || r_tube <= 1e-6 {
            return Ok(());
        }
        let segs = segs.clamp(8, 20);
        let tube_segs = tube_segs.clamp(4, 8);
        self.charge_part(segs * tube_segs * 2)?;
        let pt = |a: f64, b: f64| -> [f64; 3] {
            let (ca, sa) = (a.cos(), a.sin());
            let (cb, sb) = (b.cos(), b.sin());
            [
                cx + (rx + r_tube * cb) * ca,
                cy + r_tube * sb,
                cz + (rz + r_tube * cb) * sa,
            ]
        };
        for i in 0..segs {
            let a0 = 2.0 * PI * (i as f64) / (segs as f64);
            let a1 = 2.0 * PI * ((i + 1) % segs) as f64 / (segs as f64);
            for j in 0..tube_segs {
                let b0 = 2.0 * PI * (j as f64) / (tube_segs as f64);
                let b1 = 2.0 * PI * ((j + 1) % tube_segs) as f64 / (tube_segs as f64);
                let p00 = pt(a0, b0);
                let p10 = pt(a1, b0);
                let p11 = pt(a1, b1);
                let p01 = pt(a0, b1);
                self.push_tri(p00, p11, p10, mat);
                self.push_tri(p00, p01, p11, mat);
            }
        }
        Ok(())
    }

    /// Four tapered cylindrical legs positioned symmetrically around `(cx, cz)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_four_tapered_legs(
        &mut self,
        cx: f64,
        cz: f64,
        w: f64,
        d: f64,
        leg_h: f64,
        r_bot: f64,
        r_top: f64,
        inset_x: f64,
        inset_z: f64,
        segs: usize,
        mat: &Arc<ModelMaterial>,
    ) -> Result<(), String> {
        let ox = (w * 0.5 - inset_x).max(r_top);
        let oz = (d * 0.5 - inset_z).max(r_top);
        for sx in [-1.0, 1.0] {
            for sz in [-1.0, 1.0] {
                self.add_cyl(
                    cx + sx * ox,
                    leg_h * 0.5,
                    cz + sz * oz,
                    r_bot,
                    r_top,
                    leg_h,
                    segs,
                    mat,
                )?;
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Vec<Triangle> {
        self.triangles
    }
}

/// Forward handle projection in metres reserved inside overall exterior depth.
pub const fn handle_projection_m(style: HandleStyle) -> f64 {
    match style {
        HandleStyle::Bar => 0.018,
        HandleStyle::Knob => 0.016,
        HandleStyle::Recessed => 0.003,
        HandleStyle::None => 0.0,
    }
}

/// Forward Z relief projection (in metres) beyond the nominal slab face for a
/// given front style (Shaker stiles/rails and louvered frames sit 1 mm proud).
pub const fn front_projection_m(style: FrontStyle) -> f64 {
    match style {
        FrontStyle::Flat => 0.0,
        FrontStyle::Shaker | FrontStyle::Louvered => 0.001,
    }
}
