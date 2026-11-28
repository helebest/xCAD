use crate::xcf::XcfViewportRecord;

const EPSILON: f64 = 1.0e-12;
const AAA_THRESHOLD: f64 = 1.0 / 64.0;

/// Double-precision 3x3 row-major matrix for 2D affine and 3D linear transforms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat3d {
    pub rows: [[f64; 3]; 3],
}

impl Mat3d {
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    #[must_use]
    pub const fn from_rows(rows: [[f64; 3]; 3]) -> Self {
        Self { rows }
    }

    #[must_use]
    pub const fn from_translation_2d(tx: f64, ty: f64) -> Self {
        Self {
            rows: [[1.0, 0.0, tx], [0.0, 1.0, ty], [0.0, 0.0, 1.0]],
        }
    }

    #[must_use]
    pub const fn from_scale_2d(sx: f64, sy: f64) -> Self {
        Self {
            rows: [[sx, 0.0, 0.0], [0.0, sy, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    #[must_use]
    pub fn from_rotation_2d(radians: f64) -> Self {
        let (s, c) = radians.sin_cos();
        Self {
            rows: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    #[must_use]
    pub fn mul_mat(self, rhs: Self) -> Self {
        let mut out = [[0.0; 3]; 3];
        for r in 0..3 {
            for c in 0..3 {
                out[r][c] = self.rows[r][0] * rhs.rows[0][c]
                    + self.rows[r][1] * rhs.rows[1][c]
                    + self.rows[r][2] * rhs.rows[2][c];
            }
        }
        Self { rows: out }
    }

    #[must_use]
    pub fn transpose(self) -> Self {
        let r = self.rows;
        Self {
            rows: [
                [r[0][0], r[1][0], r[2][0]],
                [r[0][1], r[1][1], r[2][1]],
                [r[0][2], r[1][2], r[2][2]],
            ],
        }
    }

    #[must_use]
    pub fn transform_point2(self, p: [f64; 2]) -> [f64; 2] {
        [
            self.rows[0][0] * p[0] + self.rows[0][1] * p[1] + self.rows[0][2],
            self.rows[1][0] * p[0] + self.rows[1][1] * p[1] + self.rows[1][2],
        ]
    }

    #[must_use]
    pub fn transform_vec3(self, v: [f64; 3]) -> [f64; 3] {
        [
            self.rows[0][0] * v[0] + self.rows[0][1] * v[1] + self.rows[0][2] * v[2],
            self.rows[1][0] * v[0] + self.rows[1][1] * v[1] + self.rows[1][2] * v[2],
            self.rows[2][0] * v[0] + self.rows[2][1] * v[1] + self.rows[2][2] * v[2],
        ]
    }

    #[must_use]
    pub fn determinant(self) -> f64 {
        let m = self.rows;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    #[must_use]
    pub fn try_inverse(self) -> Option<Self> {
        let m = self.rows;
        let det = self.determinant();
        let r0 = (m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2]).sqrt();
        let r1 = (m[1][0] * m[1][0] + m[1][1] * m[1][1] + m[1][2] * m[1][2]).sqrt();
        let r2 = (m[2][0] * m[2][0] + m[2][1] * m[2][1] + m[2][2] * m[2][2]).sqrt();
        let norm_bound = r0 * r1 * r2;
        if !det.is_finite()
            || !norm_bound.is_finite()
            || norm_bound == 0.0
            || det.abs() <= norm_bound * EPSILON
        {
            return None;
        }
        let inv_det = 1.0 / det;
        Some(Self {
            rows: [
                [
                    (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv_det,
                    (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
                    (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
                ],
                [
                    (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
                    (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
                    (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
                ],
                [
                    (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv_det,
                    (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
                    (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
                ],
            ],
        })
    }
}

/// Double-precision 4x4 row-major matrix for 3D affine transforms.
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

    #[must_use]
    pub const fn from_translation(tx: f64, ty: f64, tz: f64) -> Self {
        Self {
            rows: [
                [1.0, 0.0, 0.0, tx],
                [0.0, 1.0, 0.0, ty],
                [0.0, 0.0, 1.0, tz],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[must_use]
    pub const fn from_scale(sx: f64, sy: f64, sz: f64) -> Self {
        Self {
            rows: [
                [sx, 0.0, 0.0, 0.0],
                [0.0, sy, 0.0, 0.0],
                [0.0, 0.0, sz, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[must_use]
    pub fn from_rotation_z(radians: f64) -> Self {
        let (s, c) = radians.sin_cos();
        Self {
            rows: [
                [c, -s, 0.0, 0.0],
                [s, c, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[must_use]
    pub fn mul_mat(self, rhs: Self) -> Self {
        let mut out = [[0.0; 4]; 4];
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

    #[must_use]
    pub fn transform_point3(self, p: [f64; 3]) -> [f64; 3] {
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

    #[must_use]
    pub fn transform_vec3(self, v: [f64; 3]) -> [f64; 3] {
        [
            self.rows[0][0] * v[0] + self.rows[0][1] * v[1] + self.rows[0][2] * v[2],
            self.rows[1][0] * v[0] + self.rows[1][1] * v[1] + self.rows[1][2] * v[2],
            self.rows[2][0] * v[0] + self.rows[2][1] * v[1] + self.rows[2][2] * v[2],
        ]
    }

    /// Computes the inverse of a general 4x4 matrix via Gauss-Jordan elimination with partial pivoting.
    #[must_use]
    pub fn try_inverse(self) -> Option<Self> {
        let mut aug = [[0.0; 8]; 4];
        for r in 0..4 {
            for c in 0..4 {
                aug[r][c] = self.rows[r][c];
            }
            aug[r][4 + r] = 1.0;
        }

        for col in 0..4 {
            let mut pivot_row = col;
            let mut max_abs = aug[col][col].abs();
            for (r, row) in aug.iter().enumerate().skip(col + 1) {
                let candidate = row[col].abs();
                if candidate > max_abs {
                    max_abs = candidate;
                    pivot_row = r;
                }
            }
            if max_abs <= EPSILON || !max_abs.is_finite() {
                return None;
            }
            if pivot_row != col {
                aug.swap(pivot_row, col);
            }
            let pivot = aug[col][col];
            for entry in &mut aug[col] {
                *entry /= pivot;
            }
            for r in 0..4 {
                if r == col {
                    continue;
                }
                let factor = aug[r][col];
                if factor != 0.0 {
                    let pivot_vals = aug[col];
                    for c in 0..8 {
                        aug[r][c] -= factor * pivot_vals[c];
                    }
                }
            }
        }

        let mut inv = [[0.0; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                inv[r][c] = aug[r][4 + c];
            }
        }
        Some(Self { rows: inv })
    }
}

impl core::ops::Mul for Mat3d {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self::Output {
        self.mul_mat(rhs)
    }
}

impl core::ops::Mul for Mat4d {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self::Output {
        self.mul_mat(rhs)
    }
}

/// Computes an integer-rounded RTE origin centered on `[min_x, min_y, max_x, max_y]`.
/// Rounding to an exact integer eliminates low-bit drift when subtracting large geodetic coordinates.
#[must_use]
pub fn compute_rte_origin(extents: [f64; 4]) -> [f64; 2] {
    let cx = 0.5 * (extents[0] + extents[2]);
    let cy = 0.5 * (extents[1] + extents[3]);
    let ox = if cx.is_finite() { cx.round() } else { 0.0 };
    let oy = if cy.is_finite() { cy.round() } else { 0.0 };
    [ox, oy]
}

/// Converts a 2D double-precision WCS coordinate into single-precision RTE coordinates.
#[must_use]
pub fn wcs_to_rte(point_wcs: [f64; 2], origin_f64: [f64; 2]) -> [f32; 2] {
    [
        (point_wcs[0] - origin_f64[0]) as f32,
        (point_wcs[1] - origin_f64[1]) as f32,
    ]
}

/// Converts a 2D single-precision RTE coordinate back into double-precision WCS coordinates.
#[must_use]
pub fn rte_to_wcs(point_rte: [f32; 2], origin_f64: [f64; 2]) -> [f64; 2] {
    [
        origin_f64[0] + f64::from(point_rte[0]),
        origin_f64[1] + f64::from(point_rte[1]),
    ]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let len_sq = dot3(v, v);
    if len_sq <= EPSILON * EPSILON || !len_sq.is_finite() {
        return [0.0, 0.0, 1.0];
    }
    let inv = 1.0 / len_sq.sqrt();
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

/// AutoCAD Arbitrary Axis Algorithm (AAA): returns right-handed orthonormal `(ax, ay, az)`
/// where `az` is the unit vector along `normal`.
#[must_use]
pub fn arbitrary_axis_basis(normal: [f64; 3]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let az = normalize3(normal);
    let reference = if az[0].abs() < AAA_THRESHOLD && az[1].abs() < AAA_THRESHOLD {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let ax = normalize3(cross3(reference, az));
    let ay = normalize3(cross3(az, ax));
    (ax, ay, az)
}

/// Double-precision `WCS <-> DCS <-> Paper` projection solver for CAD paper-space viewports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportProjection {
    pub model_target_f64: [f64; 3],
    pub axis_u: [f64; 3],
    pub axis_v: [f64; 3],
    pub axis_w: [f64; 3],
    pub view_center_dcs: [f64; 2],
    pub view_twist_rad: f64,
    pub scale_f64: f64,
    pub paper_center_f64: [f64; 2],
}

impl ViewportProjection {
    /// Builds a projection solver from an `XcfViewportRecord` and the paper layout RTE origin.
    #[must_use]
    pub fn from_record(record: &XcfViewportRecord, paper_origin_f64: [f64; 2]) -> Self {
        Self::new(
            record.model_target_f64,
            record.view_dir_f64,
            record.view_center_dcs,
            record.view_twist_rad,
            record.scale_f64,
            rte_to_wcs(record.paper_center_rte, paper_origin_f64),
        )
    }

    /// Constructs a double-precision viewport projection directly from CAD parameters.
    #[must_use]
    pub fn new(
        model_target_f64: [f64; 3],
        view_dir_f64: [f64; 3],
        view_center_dcs: [f64; 2],
        view_twist_rad: f64,
        scale_f64: f64,
        paper_center_f64: [f64; 2],
    ) -> Self {
        let (ax, ay, az) = arbitrary_axis_basis(view_dir_f64);
        let safe_scale = if scale_f64.is_finite() && scale_f64.abs() > EPSILON {
            scale_f64
        } else {
            1.0
        };
        Self {
            model_target_f64,
            axis_u: ax,
            axis_v: ay,
            axis_w: az,
            view_center_dcs,
            view_twist_rad,
            scale_f64: safe_scale,
            paper_center_f64,
        }
    }

    /// Projects a 3D WCS point into Display Coordinate System (DCS) coordinates `[dx, dy, dz]`.
    #[must_use]
    pub fn wcs_to_dcs(&self, p_wcs: [f64; 3]) -> [f64; 3] {
        let rel = [
            p_wcs[0] - self.model_target_f64[0],
            p_wcs[1] - self.model_target_f64[1],
            p_wcs[2] - self.model_target_f64[2],
        ];
        let u0 = dot3(rel, self.axis_u);
        let v0 = dot3(rel, self.axis_v);
        let w = dot3(rel, self.axis_w);
        let (s, c) = self.view_twist_rad.sin_cos();
        let dx = u0 * c - v0 * s;
        let dy = u0 * s + v0 * c;
        [dx, dy, w]
    }

    /// Transforms a 3D DCS point `[dx, dy, dz]` back into 3D WCS coordinates.
    #[must_use]
    pub fn dcs_to_wcs(&self, p_dcs: [f64; 3]) -> [f64; 3] {
        let (s, c) = self.view_twist_rad.sin_cos();
        let u0 = p_dcs[0] * c + p_dcs[1] * s;
        let v0 = -p_dcs[0] * s + p_dcs[1] * c;
        let w = p_dcs[2];
        [
            self.model_target_f64[0]
                + u0 * self.axis_u[0]
                + v0 * self.axis_v[0]
                + w * self.axis_w[0],
            self.model_target_f64[1]
                + u0 * self.axis_u[1]
                + v0 * self.axis_v[1]
                + w * self.axis_w[1],
            self.model_target_f64[2]
                + u0 * self.axis_u[2]
                + v0 * self.axis_v[2]
                + w * self.axis_w[2],
        ]
    }

    /// Projects a 2D DCS point into Paper-space coordinates.
    #[must_use]
    pub fn dcs_to_paper(&self, p_dcs: [f64; 2]) -> [f64; 2] {
        [
            self.paper_center_f64[0] + (p_dcs[0] - self.view_center_dcs[0]) * self.scale_f64,
            self.paper_center_f64[1] + (p_dcs[1] - self.view_center_dcs[1]) * self.scale_f64,
        ]
    }

    /// Maps a 2D Paper-space point back into 2D DCS coordinates.
    #[must_use]
    pub fn paper_to_dcs(&self, p_paper: [f64; 2]) -> [f64; 2] {
        [
            self.view_center_dcs[0] + (p_paper[0] - self.paper_center_f64[0]) / self.scale_f64,
            self.view_center_dcs[1] + (p_paper[1] - self.paper_center_f64[1]) / self.scale_f64,
        ]
    }

    /// Projects a 3D WCS point into 2D Paper-space layout coordinates.
    #[must_use]
    pub fn wcs_to_layout(&self, p_wcs: [f64; 3]) -> [f64; 2] {
        let dcs = self.wcs_to_dcs(p_wcs);
        self.dcs_to_paper([dcs[0], dcs[1]])
    }

    /// Maps a 2D Paper-space coordinate back to 3D WCS on the `dcs_z = 0` plane passing through `model_target_f64`.
    #[must_use]
    pub fn layout_to_wcs(&self, p_paper: [f64; 2]) -> [f64; 3] {
        self.layout_to_wcs_at_dcs_z(p_paper, 0.0)
    }

    /// Maps a 2D Paper-space coordinate back to 3D WCS at the specified `dcs_z` depth.
    #[must_use]
    pub fn layout_to_wcs_at_dcs_z(&self, p_paper: [f64; 2], dcs_z: f64) -> [f64; 3] {
        let dcs2 = self.paper_to_dcs(p_paper);
        self.dcs_to_wcs([dcs2[0], dcs2[1], dcs_z])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn mat3_and_mat4_inverses_match_identity() {
        let m3 = Mat3d::from_translation_2d(15.5, -22.25)
            * Mat3d::from_rotation_2d(0.73)
            * Mat3d::from_scale_2d(2.5, 0.75);
        let inv3 = m3.try_inverse().unwrap();
        let p = [1234.5, -9876.25];
        let rt = inv3.transform_point2(m3.transform_point2(p));
        assert!((rt[0] - p[0]).abs() < 1e-9);
        assert!((rt[1] - p[1]).abs() < 1e-9);

        let m4 = Mat4d::from_translation(100.0, -200.0, 300.0)
            * Mat4d::from_rotation_z(-1.1)
            * Mat4d::from_scale(3.0, 2.0, 0.5);
        let inv4 = m4.try_inverse().unwrap();
        let p3 = [42.0, -17.5, 88.25];
        let rt3 = inv4.transform_point3(m4.transform_point3(p3));
        for i in 0..3 {
            assert!((rt3[i] - p3[i]).abs() < 1e-9);
        }

        // Small-scale transforms (det = 1e-14) must invert cleanly while singular matrices return None.
        let tiny_scale = Mat3d::from_scale_2d(1.0e-7, 1.0e-7);
        let tiny_inv = tiny_scale
            .try_inverse()
            .expect("small uniform scale matrix must be invertible");
        let p_tiny = [42.5, -19.25];
        let rt_tiny = tiny_inv.transform_point2(tiny_scale.transform_point2(p_tiny));
        assert!((rt_tiny[0] - p_tiny[0]).abs() < 1e-9);
        assert!((rt_tiny[1] - p_tiny[1]).abs() < 1e-9);

        let singular = Mat3d::from_rows([[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [0.0, 0.0, 1.0]]);
        assert!(singular.try_inverse().is_none());
        assert!(Mat3d::from_rows([[0.0; 3]; 3]).try_inverse().is_none());
    }

    #[test]
    fn aaa_handles_polar_and_general_normals() {
        for n in [
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [0.001, 0.002, 1.0],
            [1.0, 2.0, 3.0],
            [-4.0, 0.5, -2.0],
        ] {
            let (ax, ay, az) = arbitrary_axis_basis(n);
            assert!((dot3(ax, ax) - 1.0).abs() < 1e-12);
            assert!((dot3(ay, ay) - 1.0).abs() < 1e-12);
            assert!((dot3(az, az) - 1.0).abs() < 1e-12);
            assert!(dot3(ax, ay).abs() < 1e-12);
            assert!(dot3(ax, az).abs() < 1e-12);
            assert!(dot3(ay, az).abs() < 1e-12);
            let c = cross3(ax, ay);
            for i in 0..3 {
                assert!((c[i] - az[i]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn dcs_nonzero_view_center_and_rte_origin_rounding() {
        let origin = compute_rte_origin([39_500_000.25, 4_200_000.75, 39_501_000.25, 4_201_000.75]);
        assert_eq!(origin, [39_500_500.0, 4_200_501.0]);
        let rte = wcs_to_rte([39_500_512.5, 4_200_495.25], origin);
        let back = rte_to_wcs(rte, origin);
        assert!((back[0] - 39_500_512.5).abs() < 1e-4);
        assert!((back[1] - 4_200_495.25).abs() < 1e-4);

        let proj = ViewportProjection::new(
            [39_500_000.0, 4_200_000.0, 0.0],
            [0.0, 0.0, 1.0],
            [250.0, -125.0],
            core::f64::consts::FRAC_PI_4,
            0.02,
            [150.0, 100.0],
        );
        let p = [39_500_321.125, 4_200_654.875, 0.0];
        let paper = proj.wcs_to_layout(p);
        let recovered = proj.layout_to_wcs(paper);
        for i in 0..3 {
            let denom = p[i].abs().max(1.0);
            assert!((recovered[i] - p[i]).abs() / denom < 1e-12);
        }
    }

    // P-02: [-1e8, 1e8] geodetic coordinates with arbitrary view_center_dcs and rotated viewports
    // round-trip through wcs_to_layout / layout_to_wcs with relative error < 1e-9.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p02_geodetic_viewport_roundtrip_precision(
            px in -1.0e8f64..1.0e8f64,
            py in -1.0e8f64..1.0e8f64,
            tx in -1.0e8f64..1.0e8f64,
            ty in -1.0e8f64..1.0e8f64,
            vcx in -1.0e5f64..1.0e5f64,
            vcy in -1.0e5f64..1.0e5f64,
            twist in -core::f64::consts::TAU..core::f64::consts::TAU,
            scale in 1.0e-4f64..1.0e3f64,
            pcx in -1.0e4f64..1.0e4f64,
            pcy in -1.0e4f64..1.0e4f64,
            vx in -1.0f64..1.0f64,
            vy in -1.0f64..1.0f64,
            vz in 0.1f64..1.0f64,
        ) {
            let proj = ViewportProjection::new(
                [tx, ty, 0.0],
                [vx, vy, vz],
                [vcx, vcy],
                twist,
                scale,
                [pcx, pcy],
            );
            // Place test point on the viewport's view plane (dcs_z = 0) at arbitrary geodetic coordinates.
            let sample_wcs = [px, py, 0.0];
            let dcs = proj.wcs_to_dcs(sample_wcs);
            let on_plane_wcs = proj.dcs_to_wcs([dcs[0], dcs[1], 0.0]);

            let layout_pt = proj.wcs_to_layout(on_plane_wcs);
            let roundtrip_wcs = proj.layout_to_wcs(layout_pt);

            let scale_norm = (on_plane_wcs[0].abs()
                .max(on_plane_wcs[1].abs())
                .max(on_plane_wcs[2].abs())
                .max(tx.abs())
                .max(ty.abs()))
                .max(1.0);
            for i in 0..3 {
                let rel_err = (roundtrip_wcs[i] - on_plane_wcs[i]).abs() / scale_norm;
                prop_assert!(
                    rel_err < 1.0e-9,
                    "axis {} rel_err={} exceeded 1e-9 (orig={:?}, rt={:?})",
                    i,
                    rel_err,
                    on_plane_wcs,
                    roundtrip_wcs
                );
            }
        }
    }
}
