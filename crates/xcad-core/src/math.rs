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

/// Minimum pair span (`||delta|| > 1e-9`) required for 2-point 2D similarity registration.
pub const SIMILARITY_DEGENERATE_EPS: f64 = 1.0e-9;

/// Double-precision 2D similarity transform `p_A = scale * R(rotation_rad) * p_B + translation_wcs`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Similarity2d {
    pub scale: f64,
    pub rotation_rad: f64,
    pub translation_wcs: [f64; 2],
}

impl Similarity2d {
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            scale: 1.0,
            rotation_rad: 0.0,
            translation_wcs: [0.0, 0.0],
        }
    }

    /// Maps a 2D WCS point from Sheet B into Sheet A WCS coordinates.
    #[must_use]
    pub fn transform_point_wcs(self, p_b: [f64; 2]) -> [f64; 2] {
        let (sin_t, cos_t) = self.rotation_rad.sin_cos();
        let rx = cos_t * p_b[0] - sin_t * p_b[1];
        let ry = sin_t * p_b[0] + cos_t * p_b[1];
        [
            self.scale * rx + self.translation_wcs[0],
            self.scale * ry + self.translation_wcs[1],
        ]
    }

    /// Maps a 2D WCS point from Sheet A back into Sheet B WCS coordinates (`T_align^{-1}`).
    #[must_use]
    pub fn inverse_transform_point_wcs(self, p_a: [f64; 2]) -> Option<[f64; 2]> {
        if !self.scale.is_finite() || self.scale.abs() <= SIMILARITY_DEGENERATE_EPS {
            return None;
        }
        let dx = p_a[0] - self.translation_wcs[0];
        let dy = p_a[1] - self.translation_wcs[1];
        let inv_s = 1.0 / self.scale;
        let (sin_t, cos_t) = self.rotation_rad.sin_cos();
        Some([
            (cos_t * dx + sin_t * dy) * inv_s,
            (-sin_t * dx + cos_t * dy) * inv_s,
        ])
    }

    /// Computes the CPU `f64` RTE residual `delta_{kA} = s * R(theta) * O_k + t_wcs - O_A`
    /// so subsequent local-to-base RTE GPU transforms avoid `f32` geodetic cancellation.
    #[must_use]
    pub fn rte_residual_f64(self, origin_a: [f64; 2], origin_b: [f64; 2]) -> [f64; 2] {
        let mapped_origin_b = self.transform_point_wcs(origin_b);
        [
            mapped_origin_b[0] - origin_a[0],
            mapped_origin_b[1] - origin_a[1],
        ]
    }

    /// Builds the `Mat3d` mapping Sheet B local RTE coordinates directly to Sheet A local RTE coordinates.
    #[must_use]
    pub fn rte_to_base_rte_mat3(self, origin_a: [f64; 2], origin_b: [f64; 2]) -> Mat3d {
        let (sin_t, cos_t) = self.rotation_rad.sin_cos();
        let sc = self.scale * cos_t;
        let ss = self.scale * sin_t;
        let delta = self.rte_residual_f64(origin_a, origin_b);
        Mat3d::from_rows([[sc, -ss, delta[0]], [ss, sc, delta[1]], [0.0, 0.0, 1.0]])
    }
}

/// Closed-form `f64` 2D similarity solver mapping `(b1, b2) -> (a1, a2)`.
/// Rejects non-finite inputs or degenerate pairs (`||a2 - a1|| <= 1e-9` or `||b2 - b1|| <= 1e-9`).
#[must_use]
pub fn solve_similarity_2pt(
    a1: [f64; 2],
    a2: [f64; 2],
    b1: [f64; 2],
    b2: [f64; 2],
) -> Option<Similarity2d> {
    if !(a1[0].is_finite()
        && a1[1].is_finite()
        && a2[0].is_finite()
        && a2[1].is_finite()
        && b1[0].is_finite()
        && b1[1].is_finite()
        && b2[0].is_finite()
        && b2[1].is_finite())
    {
        return None;
    }

    let da_x = a2[0] - a1[0];
    let da_y = a2[1] - a1[1];
    let db_x = b2[0] - b1[0];
    let db_y = b2[1] - b1[1];
    let hypot2 = |x: f64, y: f64| -> f64 {
        let ax = x.abs();
        let ay = y.abs();
        let m = ax.max(ay);
        if m == 0.0 {
            0.0
        } else {
            let rx = ax / m;
            let ry = ay / m;
            m * (rx * rx + ry * ry).sqrt()
        }
    };
    let len_a = hypot2(da_x, da_y);
    let len_b = hypot2(db_x, db_y);
    if !len_a.is_finite()
        || !len_b.is_finite()
        || len_a <= SIMILARITY_DEGENERATE_EPS
        || len_b <= SIMILARITY_DEGENERATE_EPS
    {
        return None;
    }

    let scale = len_a / len_b;
    let dot = db_x * da_x + db_y * da_y;
    let cross = db_x * da_y - db_y * da_x;
    let rotation_rad = cross.atan2(dot);
    let (sin_t, cos_t) = rotation_rad.sin_cos();

    let tx = a1[0] - scale * (cos_t * b1[0] - sin_t * b1[1]);
    let ty = a1[1] - scale * (sin_t * b1[0] + cos_t * b1[1]);
    if !(scale.is_finite() && rotation_rad.is_finite() && tx.is_finite() && ty.is_finite()) {
        return None;
    }

    Some(Similarity2d {
        scale,
        rotation_rad,
        translation_wcs: [tx, ty],
    })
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

    #[test]
    fn solve_similarity_2pt_maps_pairs_and_rejects_degenerate_inputs() {
        let b1 = [10.0, 20.0];
        let b2 = [30.0, 20.0];
        // Scale 2.5, rotate +90 deg, translate (100, -50):
        // R(90) * [10,20] = [-20,10] * 2.5 = [-50, 25] + [100, -50] = [50, -25]
        // R(90) * [30,20] = [-20,30] * 2.5 = [-50, 75] + [100, -50] = [50, 25]
        let a1 = [50.0, -25.0];
        let a2 = [50.0, 25.0];
        let sim = solve_similarity_2pt(a1, a2, b1, b2).expect("valid 2-point pair must solve");
        assert!((sim.scale - 2.5).abs() < 1e-12);
        assert!((sim.rotation_rad - core::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert!((sim.translation_wcs[0] - 100.0).abs() < 1e-12);
        assert!((sim.translation_wcs[1] - (-50.0)).abs() < 1e-12);

        let mapped1 = sim.transform_point_wcs(b1);
        let mapped2 = sim.transform_point_wcs(b2);
        assert!((mapped1[0] - a1[0]).abs() < 1e-12);
        assert!((mapped1[1] - a1[1]).abs() < 1e-12);
        assert!((mapped2[0] - a2[0]).abs() < 1e-12);
        assert!((mapped2[1] - a2[1]).abs() < 1e-12);

        // Degenerate A or B pairs (||delta|| <= 1e-9) and non-finite coordinates must return None.
        assert!(solve_similarity_2pt(a1, [a1[0] + 1e-10, a1[1]], b1, b2).is_none());
        assert!(solve_similarity_2pt(a1, a2, b1, [b1[0], b1[1] + 5e-10]).is_none());
        assert!(solve_similarity_2pt([f64::NAN, 0.0], a2, b1, b2).is_none());
        assert!(solve_similarity_2pt(a1, a2, b1, [f64::INFINITY, 0.0]).is_none());
    }

    // P-14: [-1e7, 1e7]^2 geodetic coordinates with arbitrary rotation, scale, and translation
    // solve cleanly via `solve_similarity_2pt` and reconstruct via `rte_to_base_rte_mat3` with error < 1e-6.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn p14_geodetic_similarity_2pt_and_rte_residual_precision(
            oa_x in -1.0e7f64..1.0e7f64,
            oa_y in -1.0e7f64..1.0e7f64,
            ob_x in -1.0e7f64..1.0e7f64,
            ob_y in -1.0e7f64..1.0e7f64,
            b1_lx in -5.0e3f64..5.0e3f64,
            b1_ly in -5.0e3f64..5.0e3f64,
            dx_b in 1.0f64..5.0e3f64,
            dy_b in -5.0e3f64..5.0e3f64,
            scale in 0.01f64..100.0f64,
            theta in -core::f64::consts::PI..core::f64::consts::PI,
            shift_lx in -2.0e3f64..2.0e3f64,
            shift_ly in -2.0e3f64..2.0e3f64,
            probe_lx in -5.0e3f64..5.0e3f64,
            probe_ly in -5.0e3f64..5.0e3f64,
        ) {
            let origin_a = [oa_x.round(), oa_y.round()];
            let origin_b = [ob_x.round(), ob_y.round()];

            let (sin_t, cos_t) = theta.sin_cos();
            let b1_rte = [b1_lx, b1_ly];
            let b2_rte = [b1_lx + dx_b, b1_ly + dy_b];
            let probe_b_rte = [probe_lx, probe_ly];

            let map_local_to_a_rte = |p_b_rte: [f64; 2]| -> [f64; 2] {
                let rx = cos_t * p_b_rte[0] - sin_t * p_b_rte[1];
                let ry = sin_t * p_b_rte[0] + cos_t * p_b_rte[1];
                [scale * rx + shift_lx, scale * ry + shift_ly]
            };

            let a1_rte_true = map_local_to_a_rte(b1_rte);
            let a2_rte_true = map_local_to_a_rte(b2_rte);
            let probe_a_rte_true = map_local_to_a_rte(probe_b_rte);

            let a1_wcs = [origin_a[0] + a1_rte_true[0], origin_a[1] + a1_rte_true[1]];
            let a2_wcs = [origin_a[0] + a2_rte_true[0], origin_a[1] + a2_rte_true[1]];
            let b1_wcs = [origin_b[0] + b1_rte[0], origin_b[1] + b1_rte[1]];
            let b2_wcs = [origin_b[0] + b2_rte[0], origin_b[1] + b2_rte[1]];

            let solved = solve_similarity_2pt(a1_wcs, a2_wcs, b1_wcs, b2_wcs)
                .expect("non-degenerate geodetic pair must solve");

            prop_assert!((solved.scale - scale).abs() / scale.max(1.0) < 1.0e-6);

            // Check strict < 1e-6 absolute precision on `rte_to_base_rte_mat3` for the exact similarity transform.
            let true_sim = Similarity2d {
                scale,
                rotation_rad: theta,
                translation_wcs: [
                    origin_a[0] + shift_lx - scale * (cos_t * origin_b[0] - sin_t * origin_b[1]),
                    origin_a[1] + shift_ly - scale * (sin_t * origin_b[0] + cos_t * origin_b[1]),
                ],
            };
            let true_recon = true_sim
                .rte_to_base_rte_mat3(origin_a, origin_b)
                .transform_point2(probe_b_rte);
            let true_err_x = (true_recon[0] - probe_a_rte_true[0]).abs();
            let true_err_y = (true_recon[1] - probe_a_rte_true[1]).abs();
            prop_assert!(
                true_err_x < 1.0e-6 && true_err_y < 1.0e-6,
                "exact rte_to_base_rte_mat3 error ({}, {}) >= 1e-6 (true={:?}, recon={:?})",
                true_err_x,
                true_err_y,
                probe_a_rte_true,
                true_recon
            );

            // Check solved 2-point RTE reconstruction with leverage-aware f64 input-quantization bound.
            let m_b_to_a = solved.rte_to_base_rte_mat3(origin_a, origin_b);
            let recon_a_rte = m_b_to_a.transform_point2(probe_b_rte);
            let err_x = (recon_a_rte[0] - probe_a_rte_true[0]).abs();
            let err_y = (recon_a_rte[1] - probe_a_rte_true[1]).abs();
            let probe_mag = probe_a_rte_true[0].hypot(probe_a_rte_true[1]);
            let recon_tol = 1.0e-6f64.max(probe_mag * 1.0e-9);
            prop_assert!(
                err_x < recon_tol && err_y < recon_tol,
                "solved RTE reconstruction error ({}, {}) >= {} (true={:?}, recon={:?})",
                err_x,
                err_y,
                recon_tol,
                probe_a_rte_true,
                recon_a_rte
            );

            // Check inverse WCS round-trip for cross-sheet OSnap.
            let probe_a_wcs = [origin_a[0] + probe_a_rte_true[0], origin_a[1] + probe_a_rte_true[1]];
            let inv_b_wcs = solved
                .inverse_transform_point_wcs(probe_a_wcs)
                .expect("valid similarity must invert");
            let probe_b_wcs = [origin_b[0] + probe_b_rte[0], origin_b[1] + probe_b_rte[1]];
            prop_assert!(
                (inv_b_wcs[0] - probe_b_wcs[0]).abs() < 1.0e-6
                    && (inv_b_wcs[1] - probe_b_wcs[1]).abs() < 1.0e-6,
                "inverse WCS error exceeded 1e-6: expected {:?}, got {:?}",
                probe_b_wcs,
                inv_b_wcs
            );
        }
    }
}
