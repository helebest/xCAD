//! 2D spatial clipping (`XCLIP` / `SPATIAL_FILTER`) geometry engine for block instances.
//!
//! Supports arbitrary 4x4 affine block/clip transforms, 2-point rectangular and N-point
//! concave/convex polygonal clip boundaries, inverted hole clipping, and nested `ClipStack`
//! intersection for segments, triangles, text quads, and AABB pre-culling.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::FloatOverlay;
use xcad_core::Mat3d;

const DET_EPS: f64 = 1.0e-30;
const VERTEX_DEDUP_EPS_SQ: f64 = 1.0e-18;
const AREA_EPS: f64 = 1.0e-12;
const PARAM_EPS: f64 = 1.0e-10;
const ON_EDGE_EPS: f64 = 1.0e-9;

/// Row-major 4x4 double-precision affine transformation matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4d {
    pub rows: [[f64; 4]; 4],
}

impl Mat4d {
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            rows: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Converts a 3x4 row-major matrix (`12` doubles, implicit `[0, 0, 0, 1]` 4th row) into a 4x4 matrix.
    #[must_use]
    pub const fn from_row12(r: &[f64; 12]) -> Self {
        Self {
            rows: [
                [r[0], r[1], r[2], r[3]],
                [r[4], r[5], r[6], r[7]],
                [r[8], r[9], r[10], r[11]],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Embeds a 2D affine `Mat3d` into the XY plane of a 4x4 affine matrix (`z' = z`).
    #[must_use]
    pub const fn from_mat3d(m: Mat3d) -> Self {
        Self::from_mat3d_with_z(m, 1.0, 0.0)
    }

    /// Embeds a 2D affine `Mat3d` into a 4x4 affine matrix with explicit Z scale and offset
    /// (`z' = sz * z + tz`), preserving non-zero `INSERT` Z elevation and Z scale.
    #[must_use]
    pub const fn from_mat3d_with_z(m: Mat3d, sz: f64, tz: f64) -> Self {
        Self {
            rows: [
                [m.rows[0][0], m.rows[0][1], 0.0, m.rows[0][2]],
                [m.rows[1][0], m.rows[1][1], 0.0, m.rows[1][2]],
                [0.0, 0.0, sz, tz],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.rows
            .iter()
            .all(|row| row.iter().all(|v| v.is_finite()))
    }

    #[must_use]
    pub fn mul(&self, rhs: &Self) -> Self {
        let mut out = [[0.0_f64; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                out[r][c] = self.rows[r][0] * rhs.rows[0][c]
                    + self.rows[r][1] * rhs.rows[1][c]
                    + self.rows[r][2] * rhs.rows[2][c]
                    + self.rows[r][3] * rhs.rows[3][c];
            }
        }
        Self { rows: out }
    }

    /// Safe 4x4 affine inversion assuming bottom row `[0, 0, 0, 1]`.
    /// Returns `None` if non-finite or `|det3x3| <= 1e-30`.
    #[must_use]
    pub fn inverse_affine(&self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let m = &self.rows;
        let a00 = m[0][0];
        let a01 = m[0][1];
        let a02 = m[0][2];
        let a10 = m[1][0];
        let a11 = m[1][1];
        let a12 = m[1][2];
        let a20 = m[2][0];
        let a21 = m[2][1];
        let a22 = m[2][2];

        let c00 = a11 * a22 - a12 * a21;
        let c01 = -(a10 * a22 - a12 * a20);
        let c02 = a10 * a21 - a11 * a20;

        let det = a00 * c00 + a01 * c01 + a02 * c02;
        if !det.is_finite() || det.abs() <= DET_EPS {
            return None;
        }
        let inv_det = 1.0 / det;

        let i00 = c00 * inv_det;
        let i01 = -(a01 * a22 - a02 * a21) * inv_det;
        let i02 = (a01 * a12 - a02 * a11) * inv_det;

        let i10 = c01 * inv_det;
        let i11 = (a00 * a22 - a02 * a20) * inv_det;
        let i12 = -(a00 * a12 - a02 * a10) * inv_det;

        let i20 = c02 * inv_det;
        let i21 = -(a00 * a21 - a01 * a20) * inv_det;
        let i22 = (a00 * a11 - a01 * a10) * inv_det;

        let tx = m[0][3];
        let ty = m[1][3];
        let tz = m[2][3];

        let itx = -(i00 * tx + i01 * ty + i02 * tz);
        let ity = -(i10 * tx + i11 * ty + i12 * tz);
        let itz = -(i20 * tx + i21 * ty + i22 * tz);

        let inv = Self {
            rows: [
                [i00, i01, i02, itx],
                [i10, i11, i12, ity],
                [i20, i21, i22, itz],
                [0.0, 0.0, 0.0, 1.0],
            ],
        };
        if inv.is_finite() {
            Some(inv)
        } else {
            None
        }
    }

    #[inline]
    #[must_use]
    pub fn transform_pt2(&self, p: [f64; 2]) -> [f64; 2] {
        [
            self.rows[0][0] * p[0] + self.rows[0][1] * p[1] + self.rows[0][3],
            self.rows[1][0] * p[0] + self.rows[1][1] * p[1] + self.rows[1][3],
        ]
    }

    #[inline]
    #[must_use]
    pub fn transform_pt3_xy(&self, p: [f64; 3]) -> [f64; 2] {
        [
            self.rows[0][0] * p[0]
                + self.rows[0][1] * p[1]
                + self.rows[0][2] * p[2]
                + self.rows[0][3],
            self.rows[1][0] * p[0]
                + self.rows[1][1] * p[1]
                + self.rows[1][2] * p[2]
                + self.rows[1][3],
        ]
    }

    #[inline]
    #[must_use]
    pub fn transform_pt3(&self, p: [f64; 3]) -> [f64; 3] {
        [
            self.rows[0][0] * p[0]
                + self.rows[0][1] * p[1]
                + self.rows[0][2] * p[2]
                + self.rows[0][3],
            self.rows[1][0] * p[0]
                + self.rows[1][1] * p[1]
                + self.rows[1][2] * p[2]
                + self.rows[1][3],
            self.rows[2][0] * p[0]
                + self.rows[2][1] * p[1]
                + self.rows[2][2] * p[2]
                + self.rows[2][3],
        ]
    }
}

/// Active 2D spatial clip volume for an `INSERT` / `MINSERT` block instance.
#[derive(Clone, Debug)]
pub struct ClipVolume {
    boundary_ccw: Vec<[f64; 2]>,
    is_convex: bool,
    clip_aabb: [f64; 4],
    inverted: bool,
    wcs_to_clip: Mat4d,
    clip_to_wcs: Mat4d,
}

impl ClipVolume {
    /// Builds a validated 2D clip volume from a spatial filter definition and cumulative
    /// `world_ins` (`Block Def Space -> Current WCS/Output Space`).
    ///
    /// Returns `None` if the boundary is degenerate (`< 2` pts, `< 3` unique pts, `|area| < 1e-12`)
    /// or any involved transform matrix is singular / non-finite, allowing degenerate filters to
    /// bypass safely without NaN.
    #[must_use]
    pub fn new(
        raw_boundary: &[[f64; 2]],
        inverted: bool,
        inv_orig_blk_row12: &[f64; 12],
        to_clip_row12: &[f64; 12],
        world_ins: Mat4d,
    ) -> Option<Self> {
        let boundary_ccw = normalize_clip_boundary(raw_boundary)?;
        let m_inv_orig_blk = Mat4d::from_row12(inv_orig_blk_row12);
        let m_to_clip = Mat4d::from_row12(to_clip_row12);

        let inv_world_ins = world_ins.inverse_affine()?;
        let orig_blk = m_inv_orig_blk.inverse_affine()?;
        let inv_to_clip = m_to_clip.inverse_affine()?;

        let wcs_to_clip = m_to_clip.mul(&orig_blk).mul(&inv_world_ins);
        let clip_to_wcs = world_ins.mul(&m_inv_orig_blk).mul(&inv_to_clip);
        if !wcs_to_clip.is_finite() || !clip_to_wcs.is_finite() {
            return None;
        }

        let is_convex = is_ccw_polygon_convex(&boundary_ccw);
        let clip_aabb = polygon_aabb(&boundary_ccw);

        Some(Self {
            boundary_ccw,
            is_convex,
            clip_aabb,
            inverted,
            wcs_to_clip,
            clip_to_wcs,
        })
    }

    #[must_use]
    pub fn is_inverted(&self) -> bool {
        self.inverted
    }

    #[must_use]
    pub fn is_convex(&self) -> bool {
        self.is_convex
    }

    #[must_use]
    pub fn boundary_clip(&self) -> &[[f64; 2]] {
        &self.boundary_ccw
    }

    /// Returns the clip boundary polygon transformed into current WCS/output coordinates
    /// (used for `$XCLIPFRAME` border rendering).
    #[must_use]
    pub fn boundary_wcs(&self) -> Vec<[f64; 2]> {
        self.boundary_ccw
            .iter()
            .map(|&p| self.clip_to_wcs.transform_pt2(p))
            .collect()
    }

    /// Returns the clip boundary polygon transformed into 3D WCS coordinates `[wx, wy, wz]`
    /// (preserving 3D Z elevation and tilt for `$XCLIPFRAME` in side/3D viewports and ancestor clipping).
    #[must_use]
    pub fn boundary_wcs3(&self) -> Vec<[f64; 3]> {
        self.boundary_ccw
            .iter()
            .map(|&p| self.clip_to_wcs.transform_pt3([p[0], p[1], 0.0]))
            .collect()
    }

    /// Returns the clip boundary polygon projected back onto an entity's 3D WCS plane `z_plane`.
    #[must_use]
    pub fn boundary_wcs_on_plane(&self, z_plane: [f64; 3]) -> Vec<[f64; 2]> {
        let (_, inv) = self.plane_transforms_2d(z_plane);
        self.boundary_ccw
            .iter()
            .map(|&p| inv.transform_point2(p))
            .collect()
    }

    #[inline]
    fn keeps_clip_pt(&self, pt_clip: [f64; 2]) -> bool {
        if point_on_poly_boundary(pt_clip, &self.boundary_ccw) {
            return true;
        }
        let inside = point_in_poly_raycast(pt_clip, &self.boundary_ccw);
        if self.inverted {
            !inside
        } else {
            inside
        }
    }

    #[inline]
    #[must_use]
    pub fn keeps_wcs_pt(&self, pt_wcs: [f64; 2]) -> bool {
        self.keeps_clip_pt(self.wcs_to_clip.transform_pt2(pt_wcs))
    }

    #[inline]
    #[must_use]
    pub fn keeps_wcs_pt3(&self, pt_wcs: [f64; 3]) -> bool {
        self.keeps_clip_pt(self.wcs_to_clip.transform_pt3_xy(pt_wcs))
    }

    /// Computes exact 2D affine forward (`(x, y)` on entity plane `z = a*x + b*y + c` -> clip XY)
    /// and inverse (clip XY -> `(x, y)` on that same entity plane) matrices.
    ///
    /// When the entity plane is parallel to clip Z (singular 2D projection), falls back safely
    /// to `clip_to_wcs` XY projection.
    #[inline]
    fn plane_transforms_2d(&self, z_plane: [f64; 3]) -> (Mat3d, Mat3d) {
        let w = &self.wcs_to_clip.rows;
        let [pa, pb, pc] = z_plane;
        let m00 = w[0][0] + w[0][2] * pa;
        let m01 = w[0][1] + w[0][2] * pb;
        let m02 = w[0][3] + w[0][2] * pc;
        let m10 = w[1][0] + w[1][2] * pa;
        let m11 = w[1][1] + w[1][2] * pb;
        let m12 = w[1][3] + w[1][2] * pc;
        let fwd = Mat3d::from_rows([[m00, m01, m02], [m10, m11, m12], [0.0, 0.0, 1.0]]);
        let det = m00 * m11 - m01 * m10;
        let inv = if det.is_finite() && det.abs() > DET_EPS {
            let inv_det = 1.0 / det;
            let i00 = m11 * inv_det;
            let i01 = -m01 * inv_det;
            let i10 = -m10 * inv_det;
            let i11 = m00 * inv_det;
            let i02 = -(i00 * m02 + i01 * m12);
            let i12 = -(i10 * m02 + i11 * m12);
            Mat3d::from_rows([[i00, i01, i02], [i10, i11, i12], [0.0, 0.0, 1.0]])
        } else {
            let c = &self.clip_to_wcs.rows;
            Mat3d::from_rows([
                [c[0][0], c[0][1], c[0][3]],
                [c[1][0], c[1][1], c[1][3]],
                [0.0, 0.0, 1.0],
            ])
        };
        (fwd, inv)
    }

    #[inline]
    fn strictly_inside_hole_clip(&self, pt_clip: [f64; 2]) -> bool {
        self.inverted
            && !point_on_poly_boundary(pt_clip, &self.boundary_ccw)
            && point_in_poly_raycast(pt_clip, &self.boundary_ccw)
    }
}

/// Normalizes a raw 2D clip boundary (`N == 2` diagonal corners or `N >= 3` polygon) into a
/// non-degenerate CCW ring with `len >= 3` and `|area| >= 1e-12`.
#[must_use]
pub fn normalize_clip_boundary(raw: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
    if raw.len() == 2 {
        let p0 = raw[0];
        let p1 = raw[1];
        if !p0[0].is_finite() || !p0[1].is_finite() || !p1[0].is_finite() || !p1[1].is_finite() {
            return None;
        }
        let u_min = p0[0].min(p1[0]);
        let u_max = p0[0].max(p1[0]);
        let v_min = p0[1].min(p1[1]);
        let v_max = p0[1].max(p1[1]);
        let area = (u_max - u_min) * (v_max - v_min);
        if !area.is_finite() || area < AREA_EPS {
            return None;
        }
        return Some(vec![
            [u_min, v_min],
            [u_max, v_min],
            [u_max, v_max],
            [u_min, v_max],
        ]);
    }
    if raw.len() < 3 {
        return None;
    }

    let mut ring: Vec<[f64; 2]> = Vec::with_capacity(raw.len());
    for &p in raw {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        if let Some(&prev) = ring.last() {
            let dx = p[0] - prev[0];
            let dy = p[1] - prev[1];
            if dx * dx + dy * dy <= VERTEX_DEDUP_EPS_SQ {
                continue;
            }
        }
        ring.push(p);
    }
    while ring.len() >= 2 {
        let first = ring[0];
        let Some(&last) = ring.last() else {
            break;
        };
        let dx = last[0] - first[0];
        let dy = last[1] - first[1];
        if dx * dx + dy * dy <= VERTEX_DEDUP_EPS_SQ {
            ring.pop();
        } else {
            break;
        }
    }

    if ring.len() < 3 {
        return None;
    }
    let area = signed_area(&ring);
    if !area.is_finite() || area.abs() < AREA_EPS {
        return None;
    }
    if area < 0.0 {
        ring.reverse();
    }
    Some(ring)
}

fn signed_area(ring: &[[f64; 2]]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let ox = ring[0][0];
    let oy = ring[0][1];
    let mut sum = 0.0_f64;
    for i in 0..ring.len() {
        let a = [ring[i][0] - ox, ring[i][1] - oy];
        let b = [
            ring[(i + 1) % ring.len()][0] - ox,
            ring[(i + 1) % ring.len()][1] - oy,
        ];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn polygon_aabb(ring: &[[f64; 2]]) -> [f64; 4] {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &p in ring {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    [min_x, min_y, max_x, max_y]
}

fn is_ccw_polygon_convex(ring: &[[f64; 2]]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let c = ring[(i + 2) % n];
        let e1 = [b[0] - a[0], b[1] - a[1]];
        let e2 = [c[0] - b[0], c[1] - b[1]];
        let cross = e1[0] * e2[1] - e1[1] * e2[0];
        let scale = (e1[0] * e1[0] + e1[1] * e1[1]).sqrt() * (e2[0] * e2[0] + e2[1] * e2[1]).sqrt();
        if cross < -ON_EDGE_EPS * scale.max(1.0) {
            return false;
        }
    }
    true
}

fn point_to_seg_dist_sq(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1.0e-30 {
        let dx = p[0] - a[0];
        let dy = p[1] - a[1];
        return dx * dx + dy * dy;
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len_sq).clamp(0.0, 1.0);
    let qx = a[0] + t * abx;
    let qy = a[1] + t * aby;
    let dx = p[0] - qx;
    let dy = p[1] - qy;
    dx * dx + dy * dy
}

fn point_on_poly_boundary(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let n = ring.len();
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let len_sq = (b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2);
        let tol = (ON_EDGE_EPS * len_sq.sqrt().max(1.0)).max(ON_EDGE_EPS);
        if point_to_seg_dist_sq(p, a, b) <= tol * tol {
            return true;
        }
    }
    false
}

fn point_in_poly_raycast(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = ring.len();
    let mut j = n - 1;
    for i in 0..n {
        let pi = ring[i];
        let pj = ring[j];
        let intersects = ((pi[1] > p[1]) != (pj[1] > p[1]))
            && (p[0] < (pj[0] - pi[0]) * (p[1] - pi[1]) / (pj[1] - pi[1]) + pi[0]);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[inline]
fn aabb_disjoint(a: [f64; 4], b: [f64; 4]) -> bool {
    a[2] < b[0] - ON_EDGE_EPS
        || a[0] > b[2] + ON_EDGE_EPS
        || a[3] < b[1] - ON_EDGE_EPS
        || a[1] > b[3] + ON_EDGE_EPS
}

/// Clips a 3D WCS segment `(a, b)` sequentially across all active `ClipVolume`s in `clip_stack`,
/// returning kept parametric intervals `(t0, t1)` in `[0.0, 1.0]`.
#[must_use]
pub fn clip_segment_params_wcs3(
    a: [f64; 3],
    b: [f64; 3],
    clip_stack: &[ClipVolume],
) -> Vec<(f64, f64)> {
    if clip_stack.is_empty() {
        return vec![(0.0, 1.0)];
    }

    let dx_w = b[0] - a[0];
    let dy_w = b[1] - a[1];
    let dz_w = b[2] - a[2];
    let seg_len_sq = dx_w * dx_w + dy_w * dy_w + dz_w * dz_w;
    if seg_len_sq <= 1.0e-24 {
        return if clip_stack.iter().all(|v| v.keeps_wcs_pt3(a)) {
            vec![(0.0, 1.0)]
        } else {
            Vec::new()
        };
    }
    let seg_len = seg_len_sq.sqrt();
    let param_eps = (1.0e-9 / seg_len.max(1.0)).clamp(1.0e-15, 1.0e-7);

    let mut intervals: Vec<(f64, f64)> = vec![(0.0, 1.0)];
    let mut raw_hits: Vec<(f64, bool)> = Vec::new();
    let mut split_pts: Vec<(f64, bool)> = Vec::new();
    let mut next_intervals: Vec<(f64, f64)> = Vec::new();

    for vol in clip_stack {
        let ac = vol.wcs_to_clip.transform_pt3_xy(a);
        let bc = vol.wcs_to_clip.transform_pt3_xy(b);
        let seg_aabb = [
            ac[0].min(bc[0]),
            ac[1].min(bc[1]),
            ac[0].max(bc[0]),
            ac[1].max(bc[1]),
        ];
        if aabb_disjoint(seg_aabb, vol.clip_aabb) {
            if !vol.inverted {
                return Vec::new();
            }
            continue;
        }

        let dir = [bc[0] - ac[0], bc[1] - ac[1]];
        let dir_len_sq = dir[0] * dir[0] + dir[1] * dir[1];
        if dir_len_sq <= 1.0e-24 {
            if !vol.keeps_clip_pt(ac) {
                return Vec::new();
            }
            continue;
        }
        let dir_len = dir_len_sq.sqrt();

        // Fast O(V) Cyrus-Beck half-plane clipping for convex non-inverted clip volumes.
        if !vol.inverted && vol.is_convex {
            let mut t_enter = 0.0_f64;
            let mut t_leave = 1.0_f64;
            let n = vol.boundary_ccw.len();
            let mut rejected = false;
            for i in 0..n {
                let e0 = vol.boundary_ccw[i];
                let e1 = vol.boundary_ccw[(i + 1) % n];
                let ex = e1[0] - e0[0];
                let ey = e1[1] - e0[1];
                let edge_len = (ex * ex + ey * ey).sqrt().max(1.0);
                // Inward left normal for CCW edge e0 -> e1 is (-ey, ex).
                let num = ex * (ac[1] - e0[1]) - ey * (ac[0] - e0[0]);
                let den = ex * dir[1] - ey * dir[0];
                let par_tol = 1.0e-12 * edge_len * dir_len.max(1.0);
                if den.abs() <= par_tol {
                    if num < -ON_EDGE_EPS * edge_len {
                        rejected = true;
                        break;
                    }
                } else {
                    let t = -num / den;
                    if den > 0.0 {
                        if t > t_enter {
                            t_enter = t;
                        }
                    } else if t < t_leave {
                        t_leave = t;
                    }
                    if t_enter > t_leave + param_eps {
                        rejected = true;
                        break;
                    }
                }
            }
            if rejected || t_enter > t_leave + param_eps {
                return Vec::new();
            }
            let c_lo = t_enter.clamp(0.0, 1.0);
            let c_hi = t_leave.clamp(0.0, 1.0);
            next_intervals.clear();
            for &(s0, s1) in &intervals {
                let lo = s0.max(c_lo);
                let hi = s1.min(c_hi);
                if hi - lo > param_eps {
                    next_intervals.push((lo, hi));
                }
            }
            std::mem::swap(&mut intervals, &mut next_intervals);
            if intervals.is_empty() {
                return Vec::new();
            }
            continue;
        }

        // Concave or inverted polygon: single-sweep crossing parity O(V + K log K),
        // falling back to exact `keeps_clip_pt` only on vertex/collinear/multi-hit splits.
        const VERTEX_U_EPS: f64 = 1.0e-7;
        raw_hits.clear();
        let n = vol.boundary_ccw.len();
        for i in 0..n {
            let p0 = vol.boundary_ccw[i];
            let p1 = vol.boundary_ccw[(i + 1) % n];
            let edge = [p1[0] - p0[0], p1[1] - p0[1]];
            let denom = dir[0] * edge[1] - dir[1] * edge[0];
            let qmp = [p0[0] - ac[0], p0[1] - ac[1]];
            let scale = dir_len * (edge[0] * edge[0] + edge[1] * edge[1]).sqrt();
            if denom.abs() > 1.0e-12 * scale.max(1.0) {
                let t = (qmp[0] * edge[1] - qmp[1] * edge[0]) / denom;
                let u = (qmp[0] * dir[1] - qmp[1] * dir[0]) / denom;
                if (-param_eps..=1.0 + param_eps).contains(&t)
                    && (-PARAM_EPS..=1.0 + PARAM_EPS).contains(&u)
                {
                    let transversal = u > VERTEX_U_EPS && u < 1.0 - VERTEX_U_EPS;
                    raw_hits.push((t.clamp(0.0, 1.0), transversal));
                }
            } else {
                // Collinear or parallel: if collinear, project edge endpoints as non-transversal splits.
                let cross = qmp[0] * dir[1] - qmp[1] * dir[0];
                if cross.abs() <= ON_EDGE_EPS * dir_len.max(1.0) {
                    for &ep in &[p0, p1] {
                        let t = ((ep[0] - ac[0]) * dir[0] + (ep[1] - ac[1]) * dir[1]) / dir_len_sq;
                        if (-param_eps..=1.0 + param_eps).contains(&t) {
                            raw_hits.push((t.clamp(0.0, 1.0), false));
                        }
                    }
                }
            }
        }
        raw_hits.sort_by(|x, y| x.0.total_cmp(&y.0));

        // Collapse coincident splits within `param_eps`; any multi-hit cluster is non-transversal.
        split_pts.clear();
        for &(t, trans) in &raw_hits {
            if let Some(last) = split_pts.last_mut() {
                if (t - last.0).abs() <= param_eps {
                    last.1 = false;
                    continue;
                }
            }
            split_pts.push((t, trans));
        }

        next_intervals.clear();
        for &(t_start, t_end) in &intervals {
            let mut local_splits: Vec<(f64, bool)> = Vec::with_capacity(split_pts.len() + 2);
            local_splits.push((t_start, false));
            for &(t, trans) in &split_pts {
                if t > t_start + param_eps && t < t_end - param_eps {
                    local_splits.push((t, trans));
                }
            }
            local_splits.push((t_end, false));

            let mut inside_state: Option<bool> = None;
            for k in 0..(local_splits.len() - 1) {
                let (s0, entered_transversal) = local_splits[k];
                let s1 = local_splits[k + 1].0;
                if s1 - s0 <= param_eps {
                    inside_state = None;
                    continue;
                }
                let keep = if k > 0 && entered_transversal {
                    if let Some(prev) = inside_state {
                        !prev
                    } else {
                        let mid_t = 0.5 * (s0 + s1);
                        vol.keeps_clip_pt([ac[0] + mid_t * dir[0], ac[1] + mid_t * dir[1]])
                    }
                } else {
                    let mid_t = 0.5 * (s0 + s1);
                    vol.keeps_clip_pt([ac[0] + mid_t * dir[0], ac[1] + mid_t * dir[1]])
                };
                inside_state = Some(keep);
                if keep {
                    if let Some(last) = next_intervals.last_mut() {
                        if (s0 - last.1).abs() <= param_eps * 2.0 {
                            last.1 = s1;
                            continue;
                        }
                    }
                    next_intervals.push((s0, s1));
                }
            }
        }

        std::mem::swap(&mut intervals, &mut next_intervals);
        if intervals.is_empty() {
            return Vec::new();
        }
    }

    intervals
}

/// Clips a 2D WCS segment `(a, b)` on the `z = 0` plane across `clip_stack`, returning
/// kept parametric intervals `(t0, t1)` in `[0.0, 1.0]`.
#[must_use]
pub fn clip_segment_params_wcs(
    a: [f64; 2],
    b: [f64; 2],
    clip_stack: &[ClipVolume],
) -> Vec<(f64, f64)> {
    clip_segment_params_wcs3([a[0], a[1], 0.0], [b[0], b[1], 0.0], clip_stack)
}

/// Clips a 2D WCS segment `(a, b)` lying on entity plane `z(x, y) = p[0]*x + p[1]*y + p[2]`
/// sequentially across all active `ClipVolume`s in `clip_stack`.
#[must_use]
pub fn clip_segment_wcs_on_plane(
    a: [f64; 2],
    b: [f64; 2],
    z_plane: [f64; 3],
    clip_stack: &[ClipVolume],
) -> Vec<([f64; 2], [f64; 2])> {
    if clip_stack.is_empty() {
        return vec![(a, b)];
    }
    let za = z_plane[0] * a[0] + z_plane[1] * a[1] + z_plane[2];
    let zb = z_plane[0] * b[0] + z_plane[1] * b[1] + z_plane[2];
    let intervals = clip_segment_params_wcs3([a[0], a[1], za], [b[0], b[1], zb], clip_stack);
    if intervals.is_empty() {
        return Vec::new();
    }
    let dx_w = b[0] - a[0];
    let dy_w = b[1] - a[1];
    let dz_w = zb - za;
    let seg_len = (dx_w * dx_w + dy_w * dy_w + dz_w * dz_w).sqrt();
    let param_eps = (1.0e-9 / seg_len.max(1.0)).clamp(1.0e-15, 1.0e-7);
    let mut out = Vec::with_capacity(intervals.len());
    for (t0, t1) in intervals {
        if t0 <= param_eps && t1 >= 1.0 - param_eps {
            out.push((a, b));
        } else {
            let p0 = if t0 <= param_eps {
                a
            } else {
                [a[0] + t0 * dx_w, a[1] + t0 * dy_w]
            };
            let p1 = if t1 >= 1.0 - param_eps {
                b
            } else {
                [a[0] + t1 * dx_w, a[1] + t1 * dy_w]
            };
            out.push((p0, p1));
        }
    }
    out
}

/// Clips a 2D WCS/output segment `(a, b)` sequentially across all active `ClipVolume`s in `clip_stack`.
///
/// Full-keep `[0, 1]` returns exact `(a, b)` with zero rounding drift.
#[must_use]
pub fn clip_segment_wcs(
    a: [f64; 2],
    b: [f64; 2],
    clip_stack: &[ClipVolume],
) -> Vec<([f64; 2], [f64; 2])> {
    clip_segment_wcs_on_plane(a, b, [0.0, 0.0, 0.0], clip_stack)
}

/// Sutherland-Hodgman clipping of a polygon against a convex CCW clip polygon.
fn sutherland_hodgman_convex(subject: &[[f64; 2]], clip_ccw: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut poly: Vec<[f64; 2]> = subject.to_vec();
    let mut next: Vec<[f64; 2]> = Vec::new();
    let n = clip_ccw.len();
    for i in 0..n {
        if poly.len() < 3 {
            return Vec::new();
        }
        let e0 = clip_ccw[i];
        let e1 = clip_ccw[(i + 1) % n];
        let ex = e1[0] - e0[0];
        let ey = e1[1] - e0[1];
        let edge_len = (ex * ex + ey * ey).sqrt().max(1.0);
        let inside_tol = -ON_EDGE_EPS * edge_len;

        next.clear();
        let m = poly.len();
        let mut prev = poly[m - 1];
        let mut prev_side = ex * (prev[1] - e0[1]) - ey * (prev[0] - e0[0]);
        let mut prev_in = prev_side >= inside_tol;

        for &curr in &poly {
            let curr_side = ex * (curr[1] - e0[1]) - ey * (curr[0] - e0[0]);
            let curr_in = curr_side >= inside_tol;

            if curr_in {
                if !prev_in {
                    let denom = prev_side - curr_side;
                    if denom.abs() > 1.0e-30 {
                        let t = (prev_side / denom).clamp(0.0, 1.0);
                        next.push([
                            prev[0] + t * (curr[0] - prev[0]),
                            prev[1] + t * (curr[1] - prev[1]),
                        ]);
                    }
                }
                next.push(curr);
            } else if prev_in {
                let denom = prev_side - curr_side;
                if denom.abs() > 1.0e-30 {
                    let t = (prev_side / denom).clamp(0.0, 1.0);
                    next.push([
                        prev[0] + t * (curr[0] - prev[0]),
                        prev[1] + t * (curr[1] - prev[1]),
                    ]);
                }
            }

            prev = curr;
            prev_side = curr_side;
            prev_in = curr_in;
        }
        std::mem::swap(&mut poly, &mut next);
    }
    poly
}

fn clip_tri_general_overlay(
    tri_clip: [[f64; 2]; 3],
    boundary_ccw: &[[f64; 2]],
    inverted: bool,
) -> Vec<[[f64; 2]; 3]> {
    // Rebase near tri_clip[0] to retain full f64 precision at large coordinates.
    let origin = tri_clip[0];
    let subj = vec![
        [0.0, 0.0],
        [tri_clip[1][0] - origin[0], tri_clip[1][1] - origin[1]],
        [tri_clip[2][0] - origin[0], tri_clip[2][1] - origin[1]],
    ];
    let clip: Vec<[f64; 2]> = boundary_ccw
        .iter()
        .map(|&p| [p[0] - origin[0], p[1] - origin[1]])
        .collect();

    let rule = if inverted {
        OverlayRule::Difference
    } else {
        OverlayRule::Intersect
    };
    let mut overlay = FloatOverlay::with_subj_and_clip(&subj, &clip);
    let shapes = overlay.overlay(rule, FillRule::EvenOdd);

    let mut tris = Vec::new();
    for shape in shapes {
        if shape.is_empty() {
            continue;
        }
        let outer = &shape[0];
        if outer.len() < 3 {
            continue;
        }
        let holes = &shape[1..];
        let mut flat: Vec<f64> = Vec::new();
        let mut hole_indices: Vec<usize> = Vec::with_capacity(holes.len());
        let mut verts: Vec<[f64; 2]> = Vec::new();

        for &p in outer {
            flat.push(p[0]);
            flat.push(p[1]);
            verts.push([p[0] + origin[0], p[1] + origin[1]]);
        }
        for hole in holes {
            if hole.len() < 3 {
                continue;
            }
            hole_indices.push(verts.len());
            for &p in hole {
                flat.push(p[0]);
                flat.push(p[1]);
                verts.push([p[0] + origin[0], p[1] + origin[1]]);
            }
        }

        if let Ok(indices) = earcutr::earcut(&flat, &hole_indices, 2) {
            for &[i0, i1, i2] in indices.as_chunks::<3>().0 {
                let v0 = verts[i0];
                let v1 = verts[i1];
                let v2 = verts[i2];
                let area2 =
                    ((v1[0] - v0[0]) * (v2[1] - v0[1]) - (v2[0] - v0[0]) * (v1[1] - v0[1])).abs();
                if area2 > AREA_EPS {
                    tris.push([v0, v1, v2]);
                }
            }
        }
    }
    tris
}

/// Clips a 2D WCS triangle on entity plane `z(x, y) = p[0]*x + p[1]*y + p[2]` across `clip_stack`.
#[must_use]
pub fn clip_triangle_wcs_on_plane(
    tri: [[f64; 2]; 3],
    z_plane: [f64; 3],
    clip_stack: &[ClipVolume],
) -> Vec<[[f64; 2]; 3]> {
    if clip_stack.is_empty() {
        return vec![tri];
    }

    let mut current: Vec<[[f64; 2]; 3]> = vec![tri];
    let mut next: Vec<[[f64; 2]; 3]> = Vec::new();

    for vol in clip_stack {
        let (fwd, inv) = vol.plane_transforms_2d(z_plane);
        next.clear();
        for &t in &current {
            let tc = [
                fwd.transform_point2(t[0]),
                fwd.transform_point2(t[1]),
                fwd.transform_point2(t[2]),
            ];
            let tri_aabb = [
                tc[0][0].min(tc[1][0]).min(tc[2][0]),
                tc[0][1].min(tc[1][1]).min(tc[2][1]),
                tc[0][0].max(tc[1][0]).max(tc[2][0]),
                tc[0][1].max(tc[1][1]).max(tc[2][1]),
            ];

            if aabb_disjoint(tri_aabb, vol.clip_aabb) {
                if vol.inverted {
                    next.push(t);
                }
                continue;
            }

            if !vol.inverted && vol.is_convex {
                if tc.iter().all(|&p| vol.keeps_clip_pt(p)) {
                    next.push(t);
                    continue;
                }
                let clipped_poly = sutherland_hodgman_convex(&tc, &vol.boundary_ccw);
                if clipped_poly.len() >= 3 {
                    let v0 = inv.transform_point2(clipped_poly[0]);
                    for i in 1..(clipped_poly.len() - 1) {
                        let v1 = inv.transform_point2(clipped_poly[i]);
                        let v2 = inv.transform_point2(clipped_poly[i + 1]);
                        let area2 = ((v1[0] - v0[0]) * (v2[1] - v0[1])
                            - (v2[0] - v0[0]) * (v1[1] - v0[1]))
                            .abs();
                        if area2 > AREA_EPS {
                            next.push([v0, v1, v2]);
                        }
                    }
                }
                continue;
            }

            if vol.inverted && vol.is_convex && tc.iter().all(|&p| vol.strictly_inside_hole_clip(p))
            {
                continue;
            }

            for ct in clip_tri_general_overlay(tc, &vol.boundary_ccw, vol.inverted) {
                next.push([
                    inv.transform_point2(ct[0]),
                    inv.transform_point2(ct[1]),
                    inv.transform_point2(ct[2]),
                ]);
            }
        }
        std::mem::swap(&mut current, &mut next);
        if current.is_empty() {
            return Vec::new();
        }
    }

    current
}

/// Clips a 2D WCS/output triangle sequentially across all active `ClipVolume`s in `clip_stack`.
#[must_use]
pub fn clip_triangle_wcs(tri: [[f64; 2]; 3], clip_stack: &[ClipVolume]) -> Vec<[[f64; 2]; 3]> {
    clip_triangle_wcs_on_plane(tri, [0.0, 0.0, 0.0], clip_stack)
}

fn overlay_polygon_2d(
    subject: &[[f64; 2]],
    clip: &[[f64; 2]],
    rule: OverlayRule,
) -> Vec<Vec<[f64; 2]>> {
    let Some(subj_norm) = normalize_clip_boundary(subject) else {
        return Vec::new();
    };
    let Some(clip_norm) = normalize_clip_boundary(clip) else {
        return if matches!(rule, OverlayRule::Difference) {
            vec![subj_norm]
        } else {
            Vec::new()
        };
    };

    let origin = subj_norm[0];
    let subj_rel: Vec<[f64; 2]> = subj_norm
        .iter()
        .map(|&p| [p[0] - origin[0], p[1] - origin[1]])
        .collect();
    let clip_rel: Vec<[f64; 2]> = clip_norm
        .iter()
        .map(|&p| [p[0] - origin[0], p[1] - origin[1]])
        .collect();

    let mut overlay = FloatOverlay::with_subj_and_clip(&subj_rel, &clip_rel);
    let shapes = overlay.overlay(rule, FillRule::EvenOdd);

    let mut out_rings: Vec<Vec<[f64; 2]>> = Vec::new();
    for shape in shapes {
        if shape.is_empty() {
            continue;
        }
        let outer = &shape[0];
        if outer.len() < 3 {
            continue;
        }
        let holes = &shape[1..];
        if holes.iter().all(|h| h.len() < 3) {
            let ring: Vec<[f64; 2]> = outer
                .iter()
                .map(|&p| [p[0] + origin[0], p[1] + origin[1]])
                .collect();
            if let Some(norm) = normalize_clip_boundary(&ring) {
                out_rings.push(norm);
            }
            continue;
        }

        // Shape contains interior holes: decompose via earcut into simple CCW triangles so
        // callers needing hole-free simple clip rings (e.g. XCF raster images) preserve holes.
        let mut flat: Vec<f64> = Vec::new();
        let mut hole_indices: Vec<usize> = Vec::with_capacity(holes.len());
        let mut verts: Vec<[f64; 2]> = Vec::new();

        for &p in outer {
            flat.push(p[0]);
            flat.push(p[1]);
            verts.push([p[0] + origin[0], p[1] + origin[1]]);
        }
        for hole in holes {
            if hole.len() < 3 {
                continue;
            }
            hole_indices.push(verts.len());
            for &p in hole {
                flat.push(p[0]);
                flat.push(p[1]);
                verts.push([p[0] + origin[0], p[1] + origin[1]]);
            }
        }
        if let Ok(indices) = earcutr::earcut(&flat, &hole_indices, 2) {
            for &[i0, i1, i2] in indices.as_chunks::<3>().0 {
                let tri = [verts[i0], verts[i1], verts[i2]];
                if let Some(norm) = normalize_clip_boundary(&tri) {
                    out_rings.push(norm);
                }
            }
        }
    }
    out_rings
}

/// Exact 2D polygon intersection returning hole-free simple CCW rings.
#[must_use]
pub fn intersect_polygon_2d(subject: &[[f64; 2]], clip: &[[f64; 2]]) -> Vec<Vec<[f64; 2]>> {
    overlay_polygon_2d(subject, clip, OverlayRule::Intersect)
}

/// Exact 2D polygon subtraction (`subject \ hole`) returning hole-free simple CCW rings.
#[must_use]
pub fn subtract_polygon_2d(subject: &[[f64; 2]], hole: &[[f64; 2]]) -> Vec<Vec<[f64; 2]>> {
    overlay_polygon_2d(subject, hole, OverlayRule::Difference)
}

/// Clips a simple 2D WCS polygon on entity plane `z(x, y) = p[0]*x + p[1]*y + p[2]` across `clip_stack`.
#[must_use]
pub fn clip_polygon_wcs_on_plane(
    poly: &[[f64; 2]],
    z_plane: [f64; 3],
    clip_stack: &[ClipVolume],
) -> Vec<Vec<[f64; 2]>> {
    let Some(initial) = normalize_clip_boundary(poly) else {
        return Vec::new();
    };
    if clip_stack.is_empty() {
        return vec![initial];
    }

    let mut current: Vec<Vec<[f64; 2]>> = vec![initial];
    let mut next: Vec<Vec<[f64; 2]>> = Vec::new();

    for vol in clip_stack {
        let (fwd, inv) = vol.plane_transforms_2d(z_plane);
        next.clear();
        for ring in &current {
            let ring_clip: Vec<[f64; 2]> = ring.iter().map(|&p| fwd.transform_point2(p)).collect();
            let ring_aabb = polygon_aabb(&ring_clip);
            if aabb_disjoint(ring_aabb, vol.clip_aabb) {
                if vol.inverted {
                    next.push(ring.clone());
                }
                continue;
            }

            // Only use single-polygon Sutherland-Hodgman when BOTH clip and subject are convex
            // so concave U-shapes split into separate islands instead of bridging along the clip edge.
            if !vol.inverted && vol.is_convex && is_ccw_polygon_convex(&ring_clip) {
                let clipped = sutherland_hodgman_convex(&ring_clip, &vol.boundary_ccw);
                if let Some(norm_clip) = normalize_clip_boundary(&clipped) {
                    let ring_wcs: Vec<[f64; 2]> = norm_clip
                        .into_iter()
                        .map(|p| inv.transform_point2(p))
                        .collect();
                    if let Some(norm_wcs) = normalize_clip_boundary(&ring_wcs) {
                        next.push(norm_wcs);
                    }
                }
                continue;
            }

            let rule = if vol.inverted {
                OverlayRule::Difference
            } else {
                OverlayRule::Intersect
            };
            for piece_clip in overlay_polygon_2d(&ring_clip, &vol.boundary_ccw, rule) {
                let piece_wcs: Vec<[f64; 2]> = piece_clip
                    .into_iter()
                    .map(|p| inv.transform_point2(p))
                    .collect();
                if let Some(norm_wcs) = normalize_clip_boundary(&piece_wcs) {
                    next.push(norm_wcs);
                }
            }
        }
        std::mem::swap(&mut current, &mut next);
        if current.is_empty() {
            return Vec::new();
        }
    }

    current
}

/// Clips a simple 2D WCS polygon across non-inverted `clip_stack` volumes WITHOUT earcutting
/// holed shapes into triangle shards (returning only true simple CCW rings for `RNG0`).
#[must_use]
pub fn clip_simple_rings_no_earcut_on_plane(
    poly: &[[f64; 2]],
    z_plane: [f64; 3],
    clip_stack: &[ClipVolume],
) -> Vec<Vec<[f64; 2]>> {
    let Some(initial) = normalize_clip_boundary(poly) else {
        return Vec::new();
    };
    if clip_stack.is_empty() {
        return vec![initial];
    }

    let mut current: Vec<Vec<[f64; 2]>> = vec![initial];
    let mut next: Vec<Vec<[f64; 2]>> = Vec::new();

    for vol in clip_stack {
        if vol.inverted {
            return Vec::new();
        }
        let (fwd, inv) = vol.plane_transforms_2d(z_plane);
        next.clear();
        for ring in &current {
            let ring_clip: Vec<[f64; 2]> = ring.iter().map(|&p| fwd.transform_point2(p)).collect();
            let ring_aabb = polygon_aabb(&ring_clip);
            if aabb_disjoint(ring_aabb, vol.clip_aabb) {
                continue;
            }
            if vol.is_convex && is_ccw_polygon_convex(&ring_clip) {
                let clipped = sutherland_hodgman_convex(&ring_clip, &vol.boundary_ccw);
                if let Some(norm_clip) = normalize_clip_boundary(&clipped) {
                    let ring_wcs: Vec<[f64; 2]> = norm_clip
                        .into_iter()
                        .map(|p| inv.transform_point2(p))
                        .collect();
                    if let Some(norm_wcs) = normalize_clip_boundary(&ring_wcs) {
                        next.push(norm_wcs);
                    }
                }
                continue;
            }
            let Some(subj_norm) = normalize_clip_boundary(&ring_clip) else {
                continue;
            };
            let origin = subj_norm[0];
            let subj_rel: Vec<[f64; 2]> = subj_norm
                .iter()
                .map(|&p| [p[0] - origin[0], p[1] - origin[1]])
                .collect();
            let clip_rel: Vec<[f64; 2]> = vol
                .boundary_ccw
                .iter()
                .map(|&p| [p[0] - origin[0], p[1] - origin[1]])
                .collect();
            let mut overlay = FloatOverlay::with_subj_and_clip(&subj_rel, &clip_rel);
            let shapes = overlay.overlay(OverlayRule::Intersect, FillRule::EvenOdd);
            for shape in shapes {
                if shape.is_empty() || shape[0].len() < 3 {
                    continue;
                }
                // Never emit earcut triangle shards when a concave clip introduces an interior hole.
                if shape[1..].iter().any(|h| h.len() >= 3) {
                    continue;
                }
                let piece_wcs: Vec<[f64; 2]> = shape[0]
                    .iter()
                    .map(|&p| inv.transform_point2([p[0] + origin[0], p[1] + origin[1]]))
                    .collect();
                if let Some(norm_wcs) = normalize_clip_boundary(&piece_wcs) {
                    next.push(norm_wcs);
                }
            }
        }
        std::mem::swap(&mut current, &mut next);
        if current.is_empty() {
            return Vec::new();
        }
    }

    current
}

/// Returns `true` iff simple polygon `outer` strictly contains `inner` (every `inner` vertex is
/// strictly inside `outer`, no `outer` vertex lies inside/on `inner`, and no edges intersect).
#[must_use]
pub fn polygon_strictly_contains_polygon(outer: &[[f64; 2]], inner: &[[f64; 2]]) -> bool {
    let Some(o_ring) = normalize_clip_boundary(outer) else {
        return false;
    };
    let Some(i_ring) = normalize_clip_boundary(inner) else {
        return false;
    };
    for &p in &i_ring {
        if point_on_poly_boundary(p, &o_ring) || !point_in_poly_raycast(p, &o_ring) {
            return false;
        }
    }
    for &p in &o_ring {
        if point_on_poly_boundary(p, &i_ring) || point_in_poly_raycast(p, &i_ring) {
            return false;
        }
    }
    let no = o_ring.len();
    let ni = i_ring.len();
    for i in 0..no {
        let a0 = o_ring[i];
        let a1 = o_ring[(i + 1) % no];
        for j in 0..ni {
            let b0 = i_ring[j];
            let b1 = i_ring[(j + 1) % ni];
            if segments_intersect_2d(a0, a1, b0, b1) {
                return false;
            }
        }
    }
    true
}

/// Clips a simple 2D WCS polygon sequentially across all active `ClipVolume`s in `clip_stack`,
/// returning zero or more simple CCW rings in WCS.
#[must_use]
pub fn clip_polygon_wcs(poly: &[[f64; 2]], clip_stack: &[ClipVolume]) -> Vec<Vec<[f64; 2]>> {
    clip_polygon_wcs_on_plane(poly, [0.0, 0.0, 0.0], clip_stack)
}

/// Computes the exact clipped WCS bounding box `[min_x, min_y, max_x, max_y]` of a text quad
/// `corners = [bl, br, tl, tr]` on entity plane `z_plane` against `clip_stack`.
#[must_use]
pub fn clip_text_quad_bounds_wcs_on_plane(
    corners: [[f64; 2]; 4],
    z_plane: [f64; 3],
    clip_stack: &[ClipVolume],
) -> Option<[f64; 4]> {
    if clip_stack.is_empty() {
        return Some([
            corners[0][0]
                .min(corners[1][0])
                .min(corners[2][0])
                .min(corners[3][0]),
            corners[0][1]
                .min(corners[1][1])
                .min(corners[2][1])
                .min(corners[3][1]),
            corners[0][0]
                .max(corners[1][0])
                .max(corners[2][0])
                .max(corners[3][0]),
            corners[0][1]
                .max(corners[1][1])
                .max(corners[2][1])
                .max(corners[3][1]),
        ]);
    }

    let [c0, c1, c2, c3] = corners;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut include = |p: [f64; 2]| {
        if p[0].is_finite() && p[1].is_finite() {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
    };

    let area1 = ((c1[0] - c0[0]) * (c3[1] - c0[1]) - (c3[0] - c0[0]) * (c1[1] - c0[1])).abs();
    let area2 = ((c3[0] - c0[0]) * (c2[1] - c0[1]) - (c2[0] - c0[0]) * (c3[1] - c0[1])).abs();
    if area1 > AREA_EPS || area2 > AREA_EPS {
        if area1 > AREA_EPS {
            for tri in clip_triangle_wcs_on_plane([c0, c1, c3], z_plane, clip_stack) {
                for v in tri {
                    include(v);
                }
            }
        }
        if area2 > AREA_EPS {
            for tri in clip_triangle_wcs_on_plane([c0, c3, c2], z_plane, clip_stack) {
                for v in tri {
                    include(v);
                }
            }
        }
    } else {
        for (a, b) in [(c0, c3), (c1, c2), (c0, c1), (c0, c2)] {
            for (p0, p1) in clip_segment_wcs_on_plane(a, b, z_plane, clip_stack) {
                include(p0);
                include(p1);
            }
        }
    }

    if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}

/// Computes the exact clipped WCS bounding box `[min_x, min_y, max_x, max_y]` of a text quad
/// `corners = [bl, br, tl, tr]` against `clip_stack`.
#[must_use]
pub fn clip_text_quad_bounds_wcs(
    corners: [[f64; 2]; 4],
    clip_stack: &[ClipVolume],
) -> Option<[f64; 4]> {
    clip_text_quad_bounds_wcs_on_plane(corners, [0.0, 0.0, 0.0], clip_stack)
}

/// Tests whether a text box quad `corners = [bl, br, tl, tr]` intersects the visible region of
/// `clip_stack`.
#[must_use]
pub fn clip_text_quad_wcs(corners: [[f64; 2]; 4], clip_stack: &[ClipVolume]) -> bool {
    clip_text_quad_bounds_wcs(corners, clip_stack).is_some()
}

fn segments_intersect_2d(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> bool {
    let ax = a1[0] - a0[0];
    let ay = a1[1] - a0[1];
    let bx = b1[0] - b0[0];
    let by = b1[1] - b0[1];
    let denom = ax * by - ay * bx;
    let scale = (ax * ax + ay * ay).sqrt() * (bx * bx + by * by).sqrt();
    let qx = b0[0] - a0[0];
    let qy = b0[1] - a0[1];
    if denom.abs() > 1.0e-12 * scale.max(1.0) {
        let t = (qx * by - qy * bx) / denom;
        let u = (qx * ay - qy * ax) / denom;
        (-PARAM_EPS..=1.0 + PARAM_EPS).contains(&t) && (-PARAM_EPS..=1.0 + PARAM_EPS).contains(&u)
    } else {
        let a_len_sq = ax * ax + ay * ay;
        if a_len_sq <= 1.0e-24 {
            return point_to_seg_dist_sq(a0, b0, b1) <= ON_EDGE_EPS * ON_EDGE_EPS;
        }
        let cross = qx * ay - qy * ax;
        if cross.abs() > ON_EDGE_EPS * a_len_sq.sqrt().max(1.0) {
            return false;
        }
        let t0 = ((b0[0] - a0[0]) * ax + (b0[1] - a0[1]) * ay) / a_len_sq;
        let t1 = ((b1[0] - a0[0]) * ax + (b1[1] - a0[1]) * ay) / a_len_sq;
        let lo = t0.min(t1);
        let hi = t0.max(t1);
        hi >= -PARAM_EPS && lo <= 1.0 + PARAM_EPS
    }
}

/// Plane-aware version of `is_wcs_aabb_strictly_inside_clip` evaluating the AABB on
/// entity plane `z(x, y) = p[0]*x + p[1]*y + p[2]`.
#[must_use]
pub fn is_wcs_aabb_strictly_inside_clip_on_plane(
    aabb: [f64; 4],
    z_plane: [f64; 3],
    clip_stack: &[ClipVolume],
) -> bool {
    if clip_stack.is_empty() {
        return true;
    }
    let rect_wcs = [
        [aabb[0], aabb[1]],
        [aabb[2], aabb[1]],
        [aabb[2], aabb[3]],
        [aabb[0], aabb[3]],
    ];
    for vol in clip_stack {
        let (fwd, _) = vol.plane_transforms_2d(z_plane);
        let rect_clip = [
            fwd.transform_point2(rect_wcs[0]),
            fwd.transform_point2(rect_wcs[1]),
            fwd.transform_point2(rect_wcs[2]),
            fwd.transform_point2(rect_wcs[3]),
        ];
        let caabb = polygon_aabb(&rect_clip);
        if !vol.inverted {
            if aabb_disjoint(caabb, vol.clip_aabb) {
                return false;
            }
            if !rect_clip.iter().all(|&c| vol.keeps_clip_pt(c)) {
                return false;
            }
            if vol.is_convex {
                continue;
            }
            // Concave `!inverted`: verify all 4 quad edges stay 100% inside AND no clip vertex
            // lies inside the quad (which would indicate a concave notch cutting into the AABB).
            for i in 0..4 {
                let a = rect_wcs[i];
                let b = rect_wcs[(i + 1) % 4];
                let za = z_plane[0] * a[0] + z_plane[1] * a[1] + z_plane[2];
                let zb = z_plane[0] * b[0] + z_plane[1] * b[1] + z_plane[2];
                let kept = clip_segment_params_wcs3(
                    [a[0], a[1], za],
                    [b[0], b[1], zb],
                    std::slice::from_ref(vol),
                );
                if kept.len() != 1 || kept[0].0 > PARAM_EPS || kept[0].1 < 1.0 - PARAM_EPS {
                    return false;
                }
            }
            if let Some(quad_ring) = normalize_clip_boundary(&rect_clip) {
                for &v in &vol.boundary_ccw {
                    if point_in_poly_raycast(v, &quad_ring) {
                        return false;
                    }
                }
            }
        } else {
            // Inverted hole: AABB must be 100% disjoint from the hole interior/boundary.
            if aabb_disjoint(caabb, vol.clip_aabb) {
                continue;
            }
            if rect_clip.iter().any(|&c| {
                point_on_poly_boundary(c, &vol.boundary_ccw)
                    || point_in_poly_raycast(c, &vol.boundary_ccw)
            }) {
                return false;
            }
            if let Some(quad_ring) = normalize_clip_boundary(&rect_clip) {
                for &v in &vol.boundary_ccw {
                    if point_on_poly_boundary(v, &quad_ring) || point_in_poly_raycast(v, &quad_ring)
                    {
                        return false;
                    }
                }
            }
            let n = vol.boundary_ccw.len();
            for i in 0..4 {
                let a0 = rect_clip[i];
                let a1 = rect_clip[(i + 1) % 4];
                for j in 0..n {
                    let b0 = vol.boundary_ccw[j];
                    let b1 = vol.boundary_ccw[(j + 1) % n];
                    if segments_intersect_2d(a0, a1, b0, b1) {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// Returns `true` iff the entire WCS AABB `[min_x, min_y, max_x, max_y]` is guaranteed to lie
/// completely inside every `!inverted` clip volume AND completely outside every `inverted` hole.
#[must_use]
pub fn is_wcs_aabb_strictly_inside_clip(aabb: [f64; 4], clip_stack: &[ClipVolume]) -> bool {
    is_wcs_aabb_strictly_inside_clip_on_plane(aabb, [0.0, 0.0, 0.0], clip_stack)
}

/// Plane-aware fast WCS AABB pre-cull against `clip_stack`.
#[must_use]
pub fn is_wcs_aabb_culled_on_plane(
    aabb: [f64; 4],
    z_plane: [f64; 3],
    clip_stack: &[ClipVolume],
) -> bool {
    if clip_stack.is_empty() {
        return false;
    }
    let corners_wcs = [
        [aabb[0], aabb[1]],
        [aabb[2], aabb[1]],
        [aabb[2], aabb[3]],
        [aabb[0], aabb[3]],
    ];
    for vol in clip_stack {
        let (fwd, _) = vol.plane_transforms_2d(z_plane);
        let corners_clip = [
            fwd.transform_point2(corners_wcs[0]),
            fwd.transform_point2(corners_wcs[1]),
            fwd.transform_point2(corners_wcs[2]),
            fwd.transform_point2(corners_wcs[3]),
        ];
        let caabb = [
            corners_clip[0][0]
                .min(corners_clip[1][0])
                .min(corners_clip[2][0])
                .min(corners_clip[3][0]),
            corners_clip[0][1]
                .min(corners_clip[1][1])
                .min(corners_clip[2][1])
                .min(corners_clip[3][1]),
            corners_clip[0][0]
                .max(corners_clip[1][0])
                .max(corners_clip[2][0])
                .max(corners_clip[3][0]),
            corners_clip[0][1]
                .max(corners_clip[1][1])
                .max(corners_clip[2][1])
                .max(corners_clip[3][1]),
        ];
        if !vol.inverted {
            if aabb_disjoint(caabb, vol.clip_aabb) {
                return true;
            }
            if vol.is_convex {
                let n = vol.boundary_ccw.len();
                for i in 0..n {
                    let e0 = vol.boundary_ccw[i];
                    let e1 = vol.boundary_ccw[(i + 1) % n];
                    let ex = e1[0] - e0[0];
                    let ey = e1[1] - e0[1];
                    let edge_len = (ex * ex + ey * ey).sqrt().max(1.0);
                    let tol = -ON_EDGE_EPS * edge_len;
                    let all_outside = corners_clip
                        .iter()
                        .all(|&c| (ex * (c[1] - e0[1]) - ey * (c[0] - e0[0])) < tol);
                    if all_outside {
                        return true;
                    }
                }
            }
        } else if vol.is_convex
            && corners_clip
                .iter()
                .all(|&c| vol.strictly_inside_hole_clip(c))
        {
            return true;
        }
    }
    false
}

/// Fast WCS/output AABB pre-cull against `clip_stack`.
#[must_use]
pub fn is_wcs_aabb_culled(aabb: [f64; 4], clip_stack: &[ClipVolume]) -> bool {
    is_wcs_aabb_culled_on_plane(aabb, [0.0, 0.0, 0.0], clip_stack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    const IDENTITY_ROW12: [f64; 12] = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0,
    ];

    fn tri_total_area(tris: &[[[f64; 2]; 3]]) -> f64 {
        tris.iter()
            .map(|t| {
                0.5 * ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1])
                    - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]))
                    .abs()
            })
            .sum()
    }

    #[test]
    fn mat4_row12_inverse_roundtrip_and_singular_rejection() {
        let m = Mat4d::from_row12(&[
            2.0, 0.0, 0.0, 10.0, //
            0.0, 3.0, 0.0, -5.0, //
            0.0, 0.0, 4.0, 2.0,
        ]);
        let inv = m.inverse_affine().expect("invertible");
        let prod = m.mul(&inv);
        for (r, row) in prod.rows.iter().enumerate() {
            for (c, &val) in row.iter().enumerate() {
                let expected = if r == c { 1.0 } else { 0.0 };
                assert!((val - expected).abs() < 1e-12, "prod[{r}][{c}] = {val}");
            }
        }

        // Singular matrix returns None (safe bypass without NaN).
        let singular = Mat4d::from_row12(&[
            1.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0,
        ]);
        assert!(singular.inverse_affine().is_none());
    }

    #[test]
    fn clip_segment_rect_2pt_and_exact_full_keep() {
        let vol = ClipVolume::new(
            &[[10.0, 10.0], [0.0, 0.0]], // reversed 2-pt diagonal
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("valid rect");

        // Full keep: exact endpoints, zero rounding drift.
        let a = [1.23456789012345, 2.34567890123456];
        let b = [8.76543210987654, 9.12345678901234];
        let kept = clip_segment_wcs(a, b, std::slice::from_ref(&vol));
        assert_eq!(kept, vec![(a, b)]);

        // Partial crossing clip.
        let clipped = clip_segment_wcs([-5.0, 5.0], [15.0, 5.0], std::slice::from_ref(&vol));
        assert_eq!(clipped.len(), 1);
        assert!((clipped[0].0[0] - 0.0).abs() < 1e-9);
        assert!((clipped[0].0[1] - 5.0).abs() < 1e-9);
        assert!((clipped[0].1[0] - 10.0).abs() < 1e-9);
        assert!((clipped[0].1[1] - 5.0).abs() < 1e-9);

        // Completely outside -> empty.
        assert!(clip_segment_wcs([-10.0, -5.0], [20.0, -5.0], &[vol]).is_empty());
    }

    #[test]
    fn clip_segment_concave_l_shape_splits_into_two_pieces() {
        // U-shaped / C-shaped concave polygon: [0..10]x[0..10] minus [3..7]x[4..10]
        let u_poly = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [7.0, 10.0],
            [7.0, 4.0],
            [3.0, 4.0],
            [3.0, 10.0],
            [0.0, 10.0],
        ];
        let vol = ClipVolume::new(
            &u_poly,
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("concave U");
        assert!(!vol.is_convex());

        let segs = clip_segment_wcs([-2.0, 7.0], [12.0, 7.0], &[vol]);
        assert_eq!(segs.len(), 2);
        assert!((segs[0].0[0] - 0.0).abs() < 1e-9 && (segs[0].1[0] - 3.0).abs() < 1e-9);
        assert!((segs[1].0[0] - 7.0).abs() < 1e-9 && (segs[1].1[0] - 10.0).abs() < 1e-9);
    }

    #[test]
    fn clip_segment_inverted_punches_hole_and_nested_stack_intersects() {
        let outer = ClipVolume::new(
            &[[0.0, 0.0], [20.0, 10.0]],
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("outer");
        let hole = ClipVolume::new(
            &[[6.0, 2.0], [14.0, 8.0]],
            true,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("hole");

        let segs = clip_segment_wcs([-5.0, 5.0], [25.0, 5.0], &[outer, hole]);
        assert_eq!(segs.len(), 2);
        assert!((segs[0].0[0] - 0.0).abs() < 1e-9 && (segs[0].1[0] - 6.0).abs() < 1e-9);
        assert!((segs[1].0[0] - 14.0).abs() < 1e-9 && (segs[1].1[0] - 20.0).abs() < 1e-9);
    }

    #[test]
    fn clip_volume_tracks_moved_and_rotated_insert() {
        // Original INSERT was at (0,0), scale=1, rot=0; clip box [0..10]x[0..10] in original WCS.
        // Now INSERT moved to (100, 50) and rotated +90 deg CCW:
        // Block point (5, 2) moves to (100 - 2, 50 + 5) = (98, 55), which MUST stay inside!
        let world_ins = Mat4d::from_mat3d(
            Mat3d::from_translation_2d(100.0, 50.0) * Mat3d::from_rotation_2d(FRAC_PI_2),
        );
        let vol = ClipVolume::new(
            &[[0.0, 0.0], [10.0, 10.0]],
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            world_ins,
        )
        .expect("moved rotated");

        assert!(vol.keeps_wcs_pt([98.0, 55.0]));
        assert!(!vol.keeps_wcs_pt([5.0, 2.0]));
        let segs = clip_segment_wcs([95.0, 45.0], [95.0, 65.0], &[vol]);
        assert_eq!(segs.len(), 1);
        assert!((segs[0].0[1] - 50.0).abs() < 1e-9);
        assert!((segs[0].1[1] - 60.0).abs() < 1e-9);
    }

    #[test]
    fn clip_triangle_convex_concave_and_inverted_areas_match_exact() {
        // Large triangle covering [0..10]x[0..10] (area = 200)
        let tri = [[0.0, 0.0], [20.0, 0.0], [0.0, 20.0]];

        // 1. Convex clip [0..10]x[0..10]: intersection is full 10x10 square (area = 100)
        let convex_vol = ClipVolume::new(
            &[[0.0, 0.0], [10.0, 10.0]],
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("convex");
        let clipped_convex = clip_triangle_wcs(tri, &[convex_vol]);
        assert!((tri_total_area(&clipped_convex) - 100.0).abs() < 1e-6);

        // 2. Concave L-shape [0..10]x[0..10] minus [5..10]x[5..10] (area = 75)
        let l_poly = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 5.0],
            [5.0, 5.0],
            [5.0, 10.0],
            [0.0, 10.0],
        ];
        let concave_vol = ClipVolume::new(
            &l_poly,
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("concave");
        let clipped_concave = clip_triangle_wcs(tri, &[concave_vol]);
        assert!((tri_total_area(&clipped_concave) - 75.0).abs() < 1e-6);

        // 3. Inverted hole [2..6]x[2..6] (area = 16) punched out of tri (area = 200) -> 184
        let hole_vol = ClipVolume::new(
            &[[2.0, 2.0], [6.0, 6.0]],
            true,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("hole");
        let clipped_hole = clip_triangle_wcs(tri, &[hole_vol]);
        assert!((tri_total_area(&clipped_hole) - 184.0).abs() < 1e-6);
    }

    #[test]
    fn clip_text_quad_and_aabb_precull() {
        let vol = ClipVolume::new(
            &[[0.0, 0.0], [10.0, 10.0]],
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("rect");
        let inside_quad = [[2.0, 2.0], [8.0, 2.0], [2.0, 4.0], [8.0, 4.0]];
        let outside_quad = [[20.0, 2.0], [28.0, 2.0], [20.0, 4.0], [28.0, 4.0]];
        assert!(clip_text_quad_wcs(inside_quad, std::slice::from_ref(&vol)));
        assert!(!clip_text_quad_wcs(
            outside_quad,
            std::slice::from_ref(&vol)
        ));
        assert!(is_wcs_aabb_culled(
            [20.0, 0.0, 30.0, 10.0],
            std::slice::from_ref(&vol)
        ));
        assert!(!is_wcs_aabb_culled([5.0, 5.0, 15.0, 15.0], &[vol]));

        let hole = ClipVolume::new(
            &[[0.0, 0.0], [10.0, 10.0]],
            true,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("hole");
        assert!(!clip_text_quad_wcs(
            inside_quad,
            std::slice::from_ref(&hole)
        ));
        assert!(clip_text_quad_wcs(
            outside_quad,
            std::slice::from_ref(&hole)
        ));
        assert!(is_wcs_aabb_culled([2.0, 2.0, 8.0, 8.0], &[hole]));
    }

    #[test]
    fn clip_text_quad_narrow_slit_bounds_and_polygon_and_strict_aabb() {
        // Quad [0..80] x [0..10] in [bl, br, tl, tr] order; narrow slit [12..28] x [-2..25]
        // misses all 4 corners and center (40, 5), yet must return exact clipped bounds [12..28, 0..10].
        let slit = ClipVolume::new(
            &[[12.0, -2.0], [28.0, 25.0]],
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("slit");
        let quad = [[0.0, 0.0], [80.0, 0.0], [0.0, 10.0], [80.0, 10.0]];
        let bounds =
            clip_text_quad_bounds_wcs(quad, std::slice::from_ref(&slit)).expect("slit intersects");
        assert!((bounds[0] - 12.0).abs() < 1e-6);
        assert!((bounds[1] - 0.0).abs() < 1e-6);
        assert!((bounds[2] - 28.0).abs() < 1e-6);
        assert!((bounds[3] - 10.0).abs() < 1e-6);

        // Polygon clipping with convex volume and inverted interior hole.
        let rect = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let clipped_rect = clip_polygon_wcs(&rect, std::slice::from_ref(&slit));
        assert_eq!(clipped_rect.len(), 1);
        let poly_area: f64 = clipped_rect.iter().map(|r| signed_area(r).abs()).sum();
        assert!((poly_area - 16.0 * 25.0).abs() < 1e-6);

        let hole = ClipVolume::new(
            &[[20.0, 20.0], [40.0, 40.0]],
            true,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("hole");
        let punched = clip_polygon_wcs(&rect, std::slice::from_ref(&hole));
        let punched_area: f64 = punched.iter().map(|r| signed_area(r).abs()).sum();
        assert!(
            (punched_area - (10_000.0 - 400.0)).abs() < 1e-4,
            "punched area = {punched_area}"
        );

        // Strict AABB inside check for convex, concave notch, and inverted hole.
        assert!(is_wcs_aabb_strictly_inside_clip(
            [14.0, 0.0, 26.0, 10.0],
            std::slice::from_ref(&slit)
        ));
        assert!(!is_wcs_aabb_strictly_inside_clip(
            [10.0, 0.0, 26.0, 10.0],
            &[slit]
        ));
        // AABB surrounding an inverted hole is NOT strictly outside the hole!
        assert!(!is_wcs_aabb_strictly_inside_clip(
            [10.0, 10.0, 50.0, 50.0],
            std::slice::from_ref(&hole)
        ));
        assert!(is_wcs_aabb_strictly_inside_clip(
            [50.0, 50.0, 90.0, 90.0],
            &[hole]
        ));

        // Concave U-shape: AABB [1..9, 1..9] has all 4 corners inside U ([1,1],[9,1],[9,9],[1,9])
        // yet the U notch [3..7, 4..10] cuts into it -> MUST return false!
        let u_poly = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [7.0, 10.0],
            [7.0, 4.0],
            [3.0, 4.0],
            [3.0, 10.0],
            [0.0, 10.0],
        ];
        let u_vol = ClipVolume::new(
            &u_poly,
            false,
            &IDENTITY_ROW12,
            &IDENTITY_ROW12,
            Mat4d::identity(),
        )
        .expect("u");
        assert!(!is_wcs_aabb_strictly_inside_clip(
            [1.0, 1.0, 9.0, 9.0],
            std::slice::from_ref(&u_vol)
        ));
        assert!(is_wcs_aabb_strictly_inside_clip(
            [1.0, 1.0, 9.0, 3.0],
            &[u_vol]
        ));
    }
}
