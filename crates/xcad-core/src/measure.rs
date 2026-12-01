//! Cross-space true-scale precision measurement engine (`M-01`..`M-08`).
//!
//! Zero external geometry dependencies — designed to run identically natively and inside
//! `wasm32-unknown-unknown` within the `< 256 KiB` total WASM bundle budget.

use crate::math::ViewportProjection;
use crate::snap::point_in_viewport_clip;
use crate::xcf::{XcfClipVertex, XcfViewportRecord};
use core::f64::consts::{PI, TAU};

const PLANAR_WZ_MIN: f64 = 1.0 - 1.0e-6;

/// Measurement coordinate space locked on first pick (`P0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeasureSpace {
    ModelSpace,
    PaperSheet,
    PaperViewport(u8),
}

impl MeasureSpace {
    /// Encodes `MeasureSpace` into a compact integer for flat WASM boundaries:
    /// `-1` = `ModelSpace`, `0` = `PaperSheet`, `1..=255` = `PaperViewport(k)`.
    #[must_use]
    pub const fn to_i32(self) -> i32 {
        match self {
            Self::ModelSpace => -1,
            Self::PaperSheet => 0,
            Self::PaperViewport(k) => k as i32,
        }
    }

    /// Decodes a compact integer back into `MeasureSpace`.
    #[must_use]
    pub const fn from_i32(code: i32) -> Self {
        if code < 0 {
            Self::ModelSpace
        } else if code == 0 {
            Self::PaperSheet
        } else if code <= 255 {
            Self::PaperViewport(code as u8)
        } else {
            Self::PaperSheet
        }
    }
}

/// Resolves the locked measurement space for the first pick `p0_rte`.
///
/// - Model space always locks to `MeasureSpace::ModelSpace`.
/// - Paper space with a snapped/picked primitive locks directly to its `viewport_id`
///   (`0 -> PaperSheet`, `k > 0 -> PaperViewport(k)`), preventing an overlaying titleblock
///   or leader from accidentally locking to an underlying viewport.
/// - Paper space free-space clicks test `VPT0` viewports in reverse draw order using
///   `point_in_viewport_clip`.
#[must_use]
pub fn resolve_first_pick_space(
    is_paper_layout: bool,
    p0_rte: [f64; 2],
    picked_viewport_id: Option<u8>,
    viewports: &[XcfViewportRecord],
    clip_verts: &[XcfClipVertex],
) -> MeasureSpace {
    if !is_paper_layout {
        return MeasureSpace::ModelSpace;
    }
    if let Some(vp_id) = picked_viewport_id {
        return if vp_id == 0 {
            MeasureSpace::PaperSheet
        } else {
            MeasureSpace::PaperViewport(vp_id)
        };
    }
    for vp in viewports.iter().rev() {
        if vp.viewport_id != 0 && point_in_viewport_clip(p0_rte, vp, clip_verts) {
            return MeasureSpace::PaperViewport(vp.viewport_id);
        }
    }
    MeasureSpace::PaperSheet
}

/// Active coordinate unprojection operator for a locked `MeasureSpace`.
#[derive(Clone, Copy, Debug)]
pub struct SpaceTransform {
    pub space: MeasureSpace,
    pub origin_f64: [f64; 2],
    pub projection: Option<ViewportProjection>,
    pub viewport_scale_f64: f64,
    pub linear_scale: f64,
    pub is_tilted_3d_projection: bool,
}

impl SpaceTransform {
    #[must_use]
    pub fn from_space(
        space: MeasureSpace,
        origin_f64: [f64; 2],
        viewports: &[XcfViewportRecord],
    ) -> Self {
        if let MeasureSpace::PaperViewport(vp_id) = space {
            if let Some(vp) = viewports.iter().find(|v| v.viewport_id == vp_id) {
                let proj = ViewportProjection::from_record(vp, origin_f64);
                let is_planar = proj.axis_w[2].abs() >= PLANAR_WZ_MIN;
                let linear_scale = 1.0 / proj.scale_f64.abs();
                return Self {
                    space,
                    origin_f64,
                    projection: Some(proj),
                    viewport_scale_f64: proj.scale_f64,
                    linear_scale,
                    is_tilted_3d_projection: !is_planar,
                };
            }
        }
        Self {
            space,
            origin_f64,
            projection: None,
            viewport_scale_f64: 1.0,
            linear_scale: 1.0,
            is_tilted_3d_projection: false,
        }
    }

    /// Maps an RTE layout point into true 2D measurement coordinates:
    /// - `ModelSpace` / `PaperSheet`: `origin_f64 + p_rte`
    /// - Planar `PaperViewport`: exact WCS XY via `ViewportProjection::layout_to_wcs`
    /// - Tilted 3D `PaperViewport`: DCS view-plane coordinates at `1 / |scale_f64|`
    #[must_use]
    pub fn unproject_point_rte(&self, p_rte: [f64; 2]) -> [f64; 2] {
        let p_layout = [self.origin_f64[0] + p_rte[0], self.origin_f64[1] + p_rte[1]];
        match self.projection {
            Some(proj) if !self.is_tilted_3d_projection => {
                let wcs = proj.layout_to_wcs(p_layout);
                [wcs[0], wcs[1]]
            }
            Some(proj) => proj.paper_to_dcs(p_layout),
            None => p_layout,
        }
    }

    /// Maps an RTE layout point to its 3D WCS coordinate on the `dcs_z = 0` plane.
    #[must_use]
    pub fn unproject_point_wcs3(&self, p_rte: [f64; 2]) -> [f64; 3] {
        let p_layout = [self.origin_f64[0] + p_rte[0], self.origin_f64[1] + p_rte[1]];
        match self.projection {
            Some(proj) => proj.layout_to_wcs(p_layout),
            None => [p_layout[0], p_layout[1], 0.0],
        }
    }
}

/// Target display unit for live lossless measurement conversion (`M-08`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DisplayUnit {
    Mm = 0,
    Cm = 1,
    M = 2,
    In = 3,
    Ft = 4,
}

impl DisplayUnit {
    #[must_use]
    pub const fn mm_per_unit(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Cm => 10.0,
            Self::M => 1_000.0,
            Self::In => 25.4,
            Self::Ft => 304.8,
        }
    }
}

/// Exact millimeters-per-unit table for DXF `$INSUNITS` codes `1..=24` (index `0` is unused/unitless).
const INSUNITS_MM_TABLE: [f64; 25] = [
    1.0,                          // 0: Unitless (resolved via HEAD.measurement)
    25.4,                         // 1: Inches
    304.8,                        // 2: Feet
    1_609_344.0,                  // 3: Miles
    1.0,                          // 4: Millimeters
    10.0,                         // 5: Centimeters
    1_000.0,                      // 6: Meters
    1_000_000.0,                  // 7: Kilometers
    25.4e-6,                      // 8: Microinches
    0.0254,                       // 9: Mils
    914.4,                        // 10: Yards
    1.0e-7,                       // 11: Angstroms
    1.0e-6,                       // 12: Nanometers
    1.0e-3,                       // 13: Microns
    100.0,                        // 14: Decimeters
    10_000.0,                     // 15: Decameters
    100_000.0,                    // 16: Hectometers
    1.0e12,                       // 17: Gigameters
    149_597_870_700_000.0,        // 18: Astronomical Units (IAU 2012 exact)
    9_460_730_472_580_800_000.0,  // 19: Light Years (IAU exact)
    30_856_775_814_913_673_000.0, // 20: Parsecs (648000/pi * AU)
    1_200_000.0 / 3937.0,         // 21: US Survey Feet
    100_000.0 / 3937.0,           // 22: US Survey Inches
    3_600_000.0 / 3937.0,         // 23: US Survey Yards
    6_336_000_000.0 / 3937.0,     // 24: US Survey Miles
];

/// Returns millimeters per drawing unit for all DXF `$INSUNITS` codes `0..=24`
/// (with `0=Unitless` resolved via `HEAD.measurement` and safe fallback for `> 24`).
#[must_use]
pub const fn insunits_to_mm(insunits: u16, measurement: u8, source_override: Option<u16>) -> f64 {
    let code = match source_override {
        Some(ov) => ov,
        None => insunits,
    };
    if code == 0 || code > 24 {
        if measurement == 0 {
            25.4
        } else {
            1.0
        }
    } else {
        INSUNITS_MM_TABLE[code as usize]
    }
}

/// Resolves source millimeters-per-unit for a specific `MeasureSpace`.
///
/// - Explicit `source_override` always takes precedence.
/// - `PaperSheet` defaults to 1:1 paper mm (`measurement != 0`) or paper inches (`measurement == 0`).
/// - `ModelSpace` and `PaperViewport(_)` resolve via `insunits_to_mm`.
#[must_use]
pub const fn source_mm_for_space(
    space: MeasureSpace,
    insunits: u16,
    measurement: u8,
    source_override: Option<u16>,
) -> f64 {
    if source_override.is_some() {
        return insunits_to_mm(insunits, measurement, source_override);
    }
    match space {
        MeasureSpace::PaperSheet => {
            if measurement == 0 {
                25.4
            } else {
                1.0
            }
        }
        MeasureSpace::ModelSpace | MeasureSpace::PaperViewport(_) => {
            insunits_to_mm(insunits, measurement, None)
        }
    }
}

/// Losslessly converts a raw unscaled length into `target` display units using calibration `k_cal`.
#[must_use]
pub fn convert_length(raw_len: f64, source_mm: f64, k_cal: f64, target: DisplayUnit) -> f64 {
    raw_len * k_cal * source_mm / target.mm_per_unit()
}

/// Losslessly converts a raw unscaled area into squared `target` display units using `k_cal^2`.
#[must_use]
pub fn convert_area(raw_area: f64, source_mm: f64, k_cal: f64, target: DisplayUnit) -> f64 {
    let s = k_cal * source_mm / target.mm_per_unit();
    raw_area * s * s
}

/// `M-01` Length measurement result in true-scale space units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LengthMeasurement {
    pub length: f64,
    pub dx: f64,
    pub dy: f64,
    pub angle_rad: f64,
    pub angle_deg: f64,
    pub p0_true: [f64; 2],
    pub p1_true: [f64; 2],
    pub is_tilted_3d_projection: bool,
}

/// `M-02` Continuous polyline measurement result in true-scale space units.
#[derive(Clone, Debug, PartialEq)]
pub struct PolylineMeasurement {
    pub total_length: f64,
    pub segment_lengths: Vec<f64>,
    pub points_true: Vec<[f64; 2]>,
    pub is_tilted_3d_projection: bool,
}

/// `M-05` True-scale coordinate readout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoordinateMeasurement {
    pub x: f64,
    pub y: f64,
    pub wcs_3d: [f64; 3],
    pub space: MeasureSpace,
    pub viewport_scale_f64: f64,
    pub is_tilted_3d_projection: bool,
}

fn wrap_tau(a: f64) -> f64 {
    if !a.is_finite() || a.abs() > 1.0e15 {
        return 0.0;
    }
    let r = a - (a / TAU).floor() * TAU;
    if !(0.0..TAU).contains(&r) {
        0.0
    } else {
        r
    }
}

/// `M-01`: Computes true-scale distance, delta X/Y, and angle between two RTE picks.
#[must_use]
pub fn measure_length(
    p0_rte: [f64; 2],
    p1_rte: [f64; 2],
    xf: &SpaceTransform,
) -> LengthMeasurement {
    let p0_true = xf.unproject_point_rte(p0_rte);
    let p1_true = xf.unproject_point_rte(p1_rte);
    let dx = p1_true[0] - p0_true[0];
    let dy = p1_true[1] - p0_true[1];
    let length = norm2(dx, dy);
    let angle_rad = if length > 1.0e-12 {
        wrap_tau(dy.atan2(dx))
    } else {
        0.0
    };
    LengthMeasurement {
        length,
        dx,
        dy,
        angle_rad,
        angle_deg: angle_rad.to_degrees(),
        p0_true,
        p1_true,
        is_tilted_3d_projection: xf.is_tilted_3d_projection,
    }
}

/// `M-02`: Computes per-segment and cumulative true-scale lengths along a polyline.
#[must_use]
pub fn measure_polyline(points_rte: &[[f64; 2]], xf: &SpaceTransform) -> PolylineMeasurement {
    let mut points_true = Vec::with_capacity(points_rte.len());
    for &p in points_rte {
        points_true.push(xf.unproject_point_rte(p));
    }
    let seg_count = points_true.len().saturating_sub(1);
    let mut segment_lengths = Vec::with_capacity(seg_count);
    let mut total_length = 0.0;
    for i in 0..seg_count {
        let a = points_true[i];
        let b = points_true[i + 1];
        let seg = norm2(b[0] - a[0], b[1] - a[1]);
        segment_lengths.push(seg);
        total_length += seg;
    }
    PolylineMeasurement {
        total_length,
        segment_lengths,
        points_true,
        is_tilted_3d_projection: xf.is_tilted_3d_projection,
    }
}

/// `M-05`: Computes true-scale `(X, Y)` and 3D WCS coordinates for an RTE point.
#[must_use]
pub fn measure_coordinate(p_rte: [f64; 2], xf: &SpaceTransform) -> CoordinateMeasurement {
    let wcs_3d = xf.unproject_point_wcs3(p_rte);
    CoordinateMeasurement {
        x: wcs_3d[0],
        y: wcs_3d[1],
        wcs_3d,
        space: xf.space,
        viewport_scale_f64: xf.viewport_scale_f64,
        is_tilted_3d_projection: xf.is_tilted_3d_projection,
    }
}

/// `M-04` Angle measurement result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AngleMeasurement {
    pub angle_rad: f64,
    pub angle_deg: f64,
    pub supplementary_rad: f64,
    pub supplementary_deg: f64,
    pub vertex_true: [f64; 2],
    pub is_parallel: bool,
    pub ray1_angle_rad: f64,
    pub ray2_angle_rad: f64,
    pub is_tilted_3d_projection: bool,
}

/// `M-04` (2-line mode): Solves the extended intersection angle between two lines in true-scale space.
/// Guards parallel/collinear pairs (`|d1 x d2| <= 1e-9 |d1||d2|`) returning `0°` (`is_parallel = true`),
/// never `NaN`, and dynamically flips interior/supplementary sectors in `(0°, 180°]` based on cursor position.
#[must_use]
pub fn measure_angle_lines_true(
    a0: [f64; 2],
    a1: [f64; 2],
    b0: [f64; 2],
    b1: [f64; 2],
    cursor: Option<[f64; 2]>,
    is_tilted_3d_projection: bool,
) -> AngleMeasurement {
    let d1 = [a1[0] - a0[0], a1[1] - a0[1]];
    let d2 = [b1[0] - b0[0], b1[1] - b0[1]];
    let len1 = norm2(d1[0], d1[1]);
    let len2 = norm2(d2[0], d2[1]);
    let cross = d1[0] * d2[1] - d1[1] * d2[0];
    let scale = len1 * len2;
    let fallback_vertex = [
        0.25 * (a0[0] + a1[0] + b0[0] + b1[0]),
        0.25 * (a0[1] + a1[1] + b0[1] + b1[1]),
    ];

    if !scale.is_finite() || len1 <= 1.0e-12 || len2 <= 1.0e-12 || cross.abs() <= 1.0e-9 * scale {
        return AngleMeasurement {
            angle_rad: 0.0,
            angle_deg: 0.0,
            supplementary_rad: PI,
            supplementary_deg: 180.0,
            vertex_true: fallback_vertex,
            is_parallel: true,
            ray1_angle_rad: 0.0,
            ray2_angle_rad: 0.0,
            is_tilted_3d_projection,
        };
    }

    let rx = b0[0] - a0[0];
    let ry = b0[1] - a0[1];
    let t = (rx * d2[1] - ry * d2[0]) / cross;
    let vertex = [a0[0] + t * d1[0], a0[1] + t * d1[1]];

    let th1 = wrap_tau(d1[1].atan2(d1[0]));
    let th2 = wrap_tau(d2[1].atan2(d2[0]));
    let mut rays = [th1, wrap_tau(th1 + PI), th2, wrap_tau(th2 + PI)];
    insertion_sort_f64(&mut rays);

    let (ray1, ray2, angle_rad) = if let Some(c) = cursor {
        let vx = c[0] - vertex[0];
        let vy = c[1] - vertex[1];
        if vx * vx + vy * vy > 1.0e-18 {
            let tc = wrap_tau(vy.atan2(vx));
            let idx = if tc >= rays[0] && tc < rays[1] {
                0
            } else if tc >= rays[1] && tc < rays[2] {
                1
            } else if tc >= rays[2] && tc < rays[3] {
                2
            } else {
                3
            };
            let r_start = rays[idx];
            let r_end = if idx < 3 {
                rays[idx + 1]
            } else {
                rays[0] + TAU
            };
            (r_start, r_end, (r_end - r_start).clamp(0.0, PI))
        } else {
            let s0 = rays[1] - rays[0];
            let s1 = rays[2] - rays[1];
            if s0 <= s1 {
                (rays[0], rays[1], s0)
            } else {
                (rays[1], rays[2], s1)
            }
        }
    } else {
        let s0 = rays[1] - rays[0];
        let s1 = rays[2] - rays[1];
        if s0 <= s1 {
            (rays[0], rays[1], s0)
        } else {
            (rays[1], rays[2], s1)
        }
    };

    let supp = (PI - angle_rad).max(0.0);
    AngleMeasurement {
        angle_rad,
        angle_deg: angle_rad.to_degrees(),
        supplementary_rad: supp,
        supplementary_deg: supp.to_degrees(),
        vertex_true: vertex,
        is_parallel: false,
        ray1_angle_rad: ray1,
        ray2_angle_rad: ray2,
        is_tilted_3d_projection,
    }
}

/// `M-04` (2-line mode) from RTE coordinates under `SpaceTransform`.
#[must_use]
pub fn measure_angle_lines(
    a0_rte: [f64; 2],
    a1_rte: [f64; 2],
    b0_rte: [f64; 2],
    b1_rte: [f64; 2],
    cursor_rte: Option<[f64; 2]>,
    xf: &SpaceTransform,
) -> AngleMeasurement {
    measure_angle_lines_true(
        xf.unproject_point_rte(a0_rte),
        xf.unproject_point_rte(a1_rte),
        xf.unproject_point_rte(b0_rte),
        xf.unproject_point_rte(b1_rte),
        cursor_rte.map(|c| xf.unproject_point_rte(c)),
        xf.is_tilted_3d_projection,
    )
}

/// `M-04` (3-point mode: vertex `V -> A -> B`) in true-scale space.
#[must_use]
pub fn measure_angle_3pt_true(
    vertex: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    is_tilted_3d_projection: bool,
) -> AngleMeasurement {
    let va = [p1[0] - vertex[0], p1[1] - vertex[1]];
    let vb = [p2[0] - vertex[0], p2[1] - vertex[1]];
    let la = norm2(va[0], va[1]);
    let lb = norm2(vb[0], vb[1]);
    if la <= 1.0e-12 || lb <= 1.0e-12 {
        return AngleMeasurement {
            angle_rad: 0.0,
            angle_deg: 0.0,
            supplementary_rad: PI,
            supplementary_deg: 180.0,
            vertex_true: vertex,
            is_parallel: true,
            ray1_angle_rad: 0.0,
            ray2_angle_rad: 0.0,
            is_tilted_3d_projection,
        };
    }
    let cross = va[0] * vb[1] - va[1] * vb[0];
    let dot = va[0] * vb[0] + va[1] * vb[1];
    let angle_rad = cross.abs().atan2(dot);
    let is_parallel = cross.abs() <= 1.0e-9 * la * lb;
    let r1 = wrap_tau(va[1].atan2(va[0]));
    let r2 = wrap_tau(vb[1].atan2(vb[0]));
    let supp = (PI - angle_rad).max(0.0);
    AngleMeasurement {
        angle_rad,
        angle_deg: angle_rad.to_degrees(),
        supplementary_rad: supp,
        supplementary_deg: supp.to_degrees(),
        vertex_true: vertex,
        is_parallel,
        ray1_angle_rad: r1,
        ray2_angle_rad: r2,
        is_tilted_3d_projection,
    }
}

/// `M-04` (3-point mode) from RTE coordinates under `SpaceTransform`.
#[must_use]
pub fn measure_angle_3pt(
    vertex_rte: [f64; 2],
    p1_rte: [f64; 2],
    p2_rte: [f64; 2],
    xf: &SpaceTransform,
) -> AngleMeasurement {
    measure_angle_3pt_true(
        xf.unproject_point_rte(vertex_rte),
        xf.unproject_point_rte(p1_rte),
        xf.unproject_point_rte(p2_rte),
        xf.is_tilted_3d_projection,
    )
}

/// Error returned by degenerate or out-of-bounds geometric measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasureError {
    TooFewVertices,
    TooManyVertices,
    CollinearPoints,
}

/// `M-06` Arc length measurement result in true-scale space units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcMeasurement {
    pub arc_length: f64,
    pub radius: f64,
    pub chord_length: f64,
    pub central_angle_rad: f64,
    pub central_angle_deg: f64,
    pub center_true: [f64; 2],
    pub start_angle_rad: f64,
    pub sweep_angle_rad: f64,
    pub is_tilted_3d_projection: bool,
}

/// `M-06` (analytic `ARC0` mode): Exact double-precision arc length, radius, chord, and central angle.
#[must_use]
pub fn measure_arc_analytic(
    center_rel_f64: [f64; 2],
    radius_f64: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
    xf: &SpaceTransform,
) -> ArcMeasurement {
    let radius = radius_f64.abs() * xf.linear_scale;
    let abs_sweep = sweep_angle_rad.abs().min(TAU);
    let arc_length = radius * abs_sweep;
    let chord_length = 2.0 * radius * (0.5 * abs_sweep).sin();
    let center_true = xf.unproject_point_rte(center_rel_f64);
    ArcMeasurement {
        arc_length,
        radius,
        chord_length,
        central_angle_rad: abs_sweep,
        central_angle_deg: abs_sweep.to_degrees(),
        center_true,
        start_angle_rad,
        sweep_angle_rad,
        is_tilted_3d_projection: xf.is_tilted_3d_projection,
    }
}

/// `M-06` (3-point circumcircle fallback) in true-scale space.
pub fn measure_arc_3pt_true(
    p1: [f64; 2],
    p_mid: [f64; 2],
    p2: [f64; 2],
    is_tilted_3d_projection: bool,
) -> Result<ArcMeasurement, MeasureError> {
    let ax = p_mid[0] - p1[0];
    let ay = p_mid[1] - p1[1];
    let bx = p2[0] - p1[0];
    let by = p2[1] - p1[1];
    let la = norm2(ax, ay);
    let lb = norm2(bx, by);
    let lc = norm2(p2[0] - p_mid[0], p2[1] - p_mid[1]);
    let det = ax * by - ay * bx;
    let scale = la * lb;
    if !scale.is_finite()
        || la <= 1.0e-12
        || lb <= 1.0e-12
        || lc <= 1.0e-12
        || det.abs() <= 1.0e-9 * scale
    {
        return Err(MeasureError::CollinearPoints);
    }
    let denom = 2.0 * det;
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let ux = (by * a2 - ay * b2) / denom;
    let uy = (ax * b2 - bx * a2) / denom;
    let center = [p1[0] + ux, p1[1] + uy];
    let radius = norm2(ux, uy);
    if !radius.is_finite() || radius <= 1.0e-12 {
        return Err(MeasureError::CollinearPoints);
    }

    let th1 = wrap_tau((p1[1] - center[1]).atan2(p1[0] - center[0]));
    let thm = wrap_tau((p_mid[1] - center[1]).atan2(p_mid[0] - center[0]));
    let th2 = wrap_tau((p2[1] - center[1]).atan2(p2[0] - center[0]));

    let ccw_12 = wrap_tau(th2 - th1);
    let ccw_1m = wrap_tau(thm - th1);
    let sweep = if ccw_1m <= ccw_12 {
        ccw_12
    } else {
        -(TAU - ccw_12)
    };
    let abs_sweep = sweep.abs();
    let arc_length = radius * abs_sweep;
    let chord_length = lb;

    Ok(ArcMeasurement {
        arc_length,
        radius,
        chord_length,
        central_angle_rad: abs_sweep,
        central_angle_deg: abs_sweep.to_degrees(),
        center_true: center,
        start_angle_rad: th1,
        sweep_angle_rad: sweep,
        is_tilted_3d_projection,
    })
}

/// `M-06` (3-point circumcircle fallback) from RTE coordinates under `SpaceTransform`.
pub fn measure_arc_3pt(
    p1_rte: [f64; 2],
    p_mid_rte: [f64; 2],
    p2_rte: [f64; 2],
    xf: &SpaceTransform,
) -> Result<ArcMeasurement, MeasureError> {
    measure_arc_3pt_true(
        xf.unproject_point_rte(p1_rte),
        xf.unproject_point_rte(p_mid_rte),
        xf.unproject_point_rte(p2_rte),
        xf.is_tilted_3d_projection,
    )
}

/// Maximum vertices supported by `M-03 Mode B` manual polygon area solver.
pub const MAX_MANUAL_POLYGON_VERTICES: usize = 256;

/// `M-03` Area and perimeter measurement result in true-scale space units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaMeasurement {
    pub area: f64,
    pub perimeter: f64,
    pub is_self_intersecting: bool,
    pub is_tilted_3d_projection: bool,
}

/// `M-03` (Mode A): Converts a picked `RNG0` layout-space `area_f64` and `perimeter_f64`
/// into true-scale values via `1 / scale_f64^2` and `1 / |scale_f64|`.
#[must_use]
pub fn measure_ring_area(
    ring_area_layout: f64,
    ring_perimeter_layout: f64,
    xf: &SpaceTransform,
) -> AreaMeasurement {
    let s = xf.linear_scale;
    AreaMeasurement {
        area: ring_area_layout.max(0.0) * s * s,
        perimeter: ring_perimeter_layout.max(0.0) * s,
        is_self_intersecting: false,
        is_tilted_3d_projection: xf.is_tilted_3d_projection,
    }
}

fn point_in_poly_evenodd_f64(pt: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        if ((yi > pt[1]) != (yj > pt[1])) && (pt[0] < (xj - xi) * (pt[1] - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn signed_area_f64(poly: &[[f64; 2]]) -> f64 {
    let n = poly.len();
    if n < 3 {
        return 0.0;
    }
    let mut acc = 0.0;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        acc += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * acc
}

fn norm2(dx: f64, dy: f64) -> f64 {
    (dx * dx + dy * dy).sqrt()
}

fn insertion_sort_f64(slice: &mut [f64]) {
    for i in 1..slice.len() {
        let key = slice[i];
        let mut j = i;
        while j > 0 && slice[j - 1] > key {
            slice[j] = slice[j - 1];
            j -= 1;
        }
        slice[j] = key;
    }
}

/// Finds a strictly-interior point of a bounded simple face using horizontal slab scanlines.
fn find_face_interior_point(face: &[[f64; 2]], eps: f64) -> Option<[f64; 2]> {
    let n = face.len();
    if n < 3 {
        return None;
    }
    let mut ys: Vec<f64> = Vec::with_capacity(n);
    for p in face {
        ys.push(p[1]);
    }
    insertion_sort_f64(&mut ys);

    let mut xs: Vec<f64> = Vec::new();
    let mut best_pt: Option<[f64; 2]> = None;
    let mut best_score = 0.0;
    for k in 0..(n - 1) {
        let h = ys[k + 1] - ys[k];
        if h <= eps {
            continue;
        }
        let y_mid = 0.5 * (ys[k] + ys[k + 1]);
        xs.clear();
        for i in 0..n {
            let a = face[i];
            let b = face[(i + 1) % n];
            if (a[1] > y_mid) != (b[1] > y_mid) {
                xs.push(a[0] + (b[0] - a[0]) * (y_mid - a[1]) / (b[1] - a[1]));
            }
        }
        if xs.len() < 2 {
            continue;
        }
        insertion_sort_f64(&mut xs);
        let mut idx = 0;
        while idx + 1 < xs.len() {
            let span = xs[idx + 1] - xs[idx];
            if span > eps {
                let score = span.min(h);
                if score > best_score {
                    best_score = score;
                    best_pt = Some([0.5 * (xs[idx] + xs[idx + 1]), y_mid]);
                }
            }
            idx += 2;
        }
    }
    best_pt
}

/// Computes positive even-odd net area of a self-intersecting polygon via planar arrangement
/// segment splitting, angular half-edge minimal-face extraction, and interior-point parity testing.
fn planar_arrangement_evenodd_area(
    rel: &[[f64; 2]],
    split_edge: &mut [u32],
    split_t: &mut [f64],
    scale: f64,
) -> f64 {
    let n = rel.len();
    let eps_v_sq = (1.0e-8 * scale) * (1.0e-8 * scale);

    for i in 1..split_edge.len() {
        let ke = split_edge[i];
        let kt = split_t[i];
        let mut j = i;
        while j > 0 && (split_edge[j - 1] > ke || (split_edge[j - 1] == ke && split_t[j - 1] > kt))
        {
            split_edge[j] = split_edge[j - 1];
            split_t[j] = split_t[j - 1];
            j -= 1;
        }
        split_edge[j] = ke;
        split_t[j] = kt;
    }

    let mut verts: Vec<[f64; 2]> = Vec::with_capacity(n * 2);
    let mut intern_vertex = |pt: [f64; 2]| -> u32 {
        for (idx, v) in verts.iter().enumerate() {
            let dx = v[0] - pt[0];
            let dy = v[1] - pt[1];
            if dx * dx + dy * dy <= eps_v_sq {
                return idx as u32;
            }
        }
        let id = verts.len() as u32;
        verts.push(pt);
        id
    };

    // Flat stride-2 undirected edge buffer: half-edge `h` has `src = edges[h]`, `dst = edges[h ^ 1]`.
    let mut edges: Vec<u32> = Vec::new();
    let mut push_edge = |u: u32, v: u32| {
        if u == v {
            return;
        }
        let (a, b) = if u < v { (u, v) } else { (v, u) };
        let mut k = 0;
        while k < edges.len() {
            if edges[k] == a && edges[k + 1] == b {
                return;
            }
            k += 2;
        }
        edges.push(a);
        edges.push(b);
    };

    let mut sp_idx = 0usize;
    for i in 0..n {
        let a = rel[i];
        let b = rel[(i + 1) % n];
        let mut prev_t = 0.0;
        let mut prev_v = intern_vertex(a);
        while sp_idx < split_edge.len() && split_edge[sp_idx] as usize == i {
            let t = split_t[sp_idx];
            sp_idx += 1;
            if t - prev_t <= 1.0e-9 {
                continue;
            }
            let cur_v = intern_vertex([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            push_edge(prev_v, cur_v);
            prev_v = cur_v;
            prev_t = t;
        }
        if 1.0 - prev_t > 1.0e-9 {
            let cur_v = intern_vertex(b);
            push_edge(prev_v, cur_v);
        }
    }

    let he_count = edges.len();
    if he_count < 6 {
        return 0.0;
    }

    // Index outgoing half-edges per vertex (`head[v]` -> linked list via `next_out[h]`)
    // so face tracing visits only incident edges (`O(deg(v))` instead of `O(E)` per step).
    let mut head = vec![u32::MAX; verts.len()];
    let mut next_out = vec![u32::MAX; he_count];
    for (h, &src) in edges.iter().enumerate() {
        let s = src as usize;
        next_out[h] = head[s];
        head[s] = h as u32;
    }

    let mut visited = vec![0u8; he_count];
    let mut face_pts: Vec<[f64; 2]> = Vec::new();
    let mut net_area = 0.0;
    let min_face_area = 1.0e-12 * scale * scale;
    let scan_eps = 1.0e-10 * scale;

    for start_h in 0..he_count {
        if visited[start_h] != 0 {
            continue;
        }
        face_pts.clear();
        let mut cur = start_h;
        let mut steps = 0usize;
        let mut closed = false;
        while steps <= he_count {
            if visited[cur] != 0 {
                closed = cur == start_h;
                break;
            }
            visited[cur] = 1;
            let u = edges[cur] as usize;
            let v = edges[cur ^ 1] as usize;
            face_pts.push(verts[u]);

            // Choose the outgoing half-edge from `v` immediately clockwise from `twin` (u <- v),
            // which is the cyclic predecessor of `twin` in CCW polar order (left-hand minimal face).
            let pu = verts[u];
            let pv = verts[v];
            let back_ang = (pu[1] - pv[1]).atan2(pu[0] - pv[0]);
            let twin = cur ^ 1;
            let mut next_h = twin;
            let mut best_cw = f64::INFINITY;
            let mut cand_u32 = head[v];
            while cand_u32 != u32::MAX {
                let cand = cand_u32 as usize;
                cand_u32 = next_out[cand];
                if cand == twin {
                    continue;
                }
                let pw = verts[edges[cand ^ 1] as usize];
                let ang = (pw[1] - pv[1]).atan2(pw[0] - pv[0]);
                let mut cw = back_ang - ang;
                if cw <= 0.0 {
                    cw += TAU;
                }
                if cw < best_cw {
                    best_cw = cw;
                    next_h = cand;
                }
            }

            cur = next_h;
            steps += 1;
            if cur == start_h {
                closed = true;
                break;
            }
        }
        if !closed || face_pts.len() < 3 {
            continue;
        }
        let sa = signed_area_f64(&face_pts);
        if sa > min_face_area {
            if let Some(interior) = find_face_interior_point(&face_pts, scan_eps) {
                if point_in_poly_evenodd_f64(interior, rel) {
                    net_area += sa;
                }
            }
        }
    }

    net_area
}

/// `M-03` (Mode B): Computes exact positive even-odd net area and perimeter of a manual
/// polygon (`3 <= N <= 256`) in true-scale space using centroid-rebased Shoelace for simple
/// polygons and a pure-Rust planar arrangement half-edge face extractor when self-intersecting.
pub fn measure_polygon_area_true(
    points: &[[f64; 2]],
    is_tilted_3d_projection: bool,
) -> Result<AreaMeasurement, MeasureError> {
    if points.len() < 3 {
        return Err(MeasureError::TooFewVertices);
    }
    if points.len() > MAX_MANUAL_POLYGON_VERTICES {
        return Err(MeasureError::TooManyVertices);
    }

    let inv_n = 1.0 / (points.len() as f64);
    let mut cx = 0.0;
    let mut cy = 0.0;
    let mut perimeter = 0.0;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        cx += a[0] * inv_n;
        cy += a[1] * inv_n;
        perimeter += norm2(b[0] - a[0], b[1] - a[1]);
    }

    let mut max_coord = 0.0_f64;
    for p in points {
        max_coord = max_coord.max((p[0] - cx).abs()).max((p[1] - cy).abs());
    }
    if max_coord == 0.0 {
        return Ok(AreaMeasurement {
            area: 0.0,
            perimeter,
            is_self_intersecting: false,
            is_tilted_3d_projection,
        });
    }
    let dedup_eps_sq = (1.0e-12 * max_coord) * (1.0e-12 * max_coord);
    let mut rel: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for p in points {
        let rx = p[0] - cx;
        let ry = p[1] - cy;
        if let Some(&last) = rel.last() {
            let dx = rx - last[0];
            let dy = ry - last[1];
            if dx * dx + dy * dy <= dedup_eps_sq {
                continue;
            }
        }
        rel.push([rx, ry]);
    }
    if rel.len() > 1 {
        let first = rel[0];
        let last = rel[rel.len() - 1];
        if (first[0] - last[0]).powi(2) + (first[1] - last[1]).powi(2) <= dedup_eps_sq {
            rel.pop();
        }
    }

    let n = rel.len();
    if n < 3 {
        return Ok(AreaMeasurement {
            area: 0.0,
            perimeter,
            is_self_intersecting: false,
            is_tilted_3d_projection,
        });
    }

    let mut split_edge: Vec<u32> = Vec::new();
    let mut split_t: Vec<f64> = Vec::new();
    let mut has_intersection = false;
    let col_eps = 1.0e-9 * max_coord;

    for i in 0..n {
        let a0 = rel[i];
        let a1 = rel[(i + 1) % n];
        let dax = a1[0] - a0[0];
        let day = a1[1] - a0[1];
        let la = norm2(dax, day);
        if la <= 1.0e-12 * max_coord {
            continue;
        }
        let a_min_x = a0[0].min(a1[0]) - col_eps;
        let a_max_x = a0[0].max(a1[0]) + col_eps;
        let a_min_y = a0[1].min(a1[1]) - col_eps;
        let a_max_y = a0[1].max(a1[1]) + col_eps;

        for j in (i + 1)..n {
            let b0 = rel[j];
            let b1 = rel[(j + 1) % n];
            let dbx = b1[0] - b0[0];
            let dby = b1[1] - b0[1];
            let lb = norm2(dbx, dby);
            if lb <= 1.0e-12 * max_coord
                || b0[0].max(b1[0]) < a_min_x
                || b0[0].min(b1[0]) > a_max_x
                || b0[1].max(b1[1]) < a_min_y
                || b0[1].min(b1[1]) > a_max_y
            {
                continue;
            }
            let adjacent = (j == i + 1) || (i == 0 && j == n - 1);
            let cross = dax * dby - day * dbx;
            if cross.abs() > 1.0e-12 * la * lb {
                if adjacent {
                    continue;
                }
                let rx = b0[0] - a0[0];
                let ry = b0[1] - a0[1];
                let t = (rx * dby - ry * dbx) / cross;
                let u = (rx * day - ry * dax) / cross;
                if (-1.0e-9..=1.0 + 1.0e-9).contains(&t) && (-1.0e-9..=1.0 + 1.0e-9).contains(&u) {
                    has_intersection = true;
                    split_edge.push(i as u32);
                    split_t.push(t.clamp(0.0, 1.0));
                    split_edge.push(j as u32);
                    split_t.push(u.clamp(0.0, 1.0));
                }
            } else if ((b0[0] - a0[0]) * day - (b0[1] - a0[1]) * dax).abs() <= col_eps * la {
                let t0 = ((b0[0] - a0[0]) * dax + (b0[1] - a0[1]) * day) / (la * la);
                let t1 = ((b1[0] - a0[0]) * dax + (b1[1] - a0[1]) * day) / (la * la);
                let lo = t0.min(t1).max(0.0);
                let hi = t0.max(t1).min(1.0);
                if if adjacent {
                    hi - lo > 1.0e-9
                } else {
                    hi >= lo - 1.0e-9
                } {
                    has_intersection = true;
                    for (idx, param) in [
                        (i as u32, t0),
                        (i as u32, t1),
                        (
                            j as u32,
                            ((a0[0] - b0[0]) * dbx + (a0[1] - b0[1]) * dby) / (lb * lb),
                        ),
                        (
                            j as u32,
                            ((a1[0] - b0[0]) * dbx + (a1[1] - b0[1]) * dby) / (lb * lb),
                        ),
                    ] {
                        if (1.0e-9..1.0 - 1.0e-9).contains(&param) {
                            split_edge.push(idx);
                            split_t.push(param);
                        }
                    }
                }
            }
        }
    }

    let area = if has_intersection {
        planar_arrangement_evenodd_area(&rel, &mut split_edge, &mut split_t, max_coord)
    } else {
        signed_area_f64(&rel).abs()
    };

    Ok(AreaMeasurement {
        area,
        perimeter,
        is_self_intersecting: has_intersection,
        is_tilted_3d_projection,
    })
}

/// `M-03` (Mode B) from RTE coordinates under `SpaceTransform`.
pub fn measure_polygon_area(
    points_rte: &[[f64; 2]],
    xf: &SpaceTransform,
) -> Result<AreaMeasurement, MeasureError> {
    if points_rte.len() < 3 {
        return Err(MeasureError::TooFewVertices);
    }
    if points_rte.len() > MAX_MANUAL_POLYGON_VERTICES {
        return Err(MeasureError::TooManyVertices);
    }
    let mut pts_true = Vec::with_capacity(points_rte.len());
    for &p in points_rte {
        pts_true.push(xf.unproject_point_rte(p));
    }
    measure_polygon_area_true(&pts_true, xf.is_tilted_3d_projection)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rect_vp(id: u8, cx: f32, cy: f32, w: f32, h: f32) -> XcfViewportRecord {
        XcfViewportRecord {
            model_target_f64: [0.0, 0.0, 0.0],
            view_dir_f64: [0.0, 0.0, 1.0],
            view_center_dcs: [0.0, 0.0],
            view_twist_rad: 0.0,
            scale_f64: 0.01,
            paper_center_rte: [cx, cy],
            paper_size: [w, h],
            clip_vert_start: 0,
            clip_vert_count: 0,
            viewport_id: id,
            flags: 0,
            reserved: [0; 6],
        }
    }

    #[test]
    fn first_pick_space_locking_respects_primitive_vp_and_reverse_draw_order() {
        let mut vp1 = make_rect_vp(1, 100.0, 100.0, 100.0, 100.0); // [50..150, 50..150]
        let vp2 = make_rect_vp(2, 120.0, 120.0, 80.0, 80.0); // [80..160, 80..160] overlaps vp1 on top
                                                             // vp3 uses an L-shaped non-convex polygon clip in VPC0
        let clip_verts: Vec<XcfClipVertex> = vec![
            [200.0, 0.0],
            [260.0, 0.0],
            [260.0, 20.0],
            [220.0, 20.0],
            [220.0, 60.0],
            [200.0, 60.0],
        ];
        let mut vp3 = make_rect_vp(3, 230.0, 30.0, 60.0, 60.0);
        vp3.clip_vert_start = 0;
        vp3.clip_vert_count = clip_verts.len() as u32;
        vp1.scale_f64 = 0.01;

        let vps = [vp1, vp2, vp3];

        // Model space always locks to ModelSpace regardless of picked viewport or coords.
        assert_eq!(
            resolve_first_pick_space(false, [100.0, 100.0], Some(2), &vps, &clip_verts),
            MeasureSpace::ModelSpace
        );

        // Snapped/picked primitive at vp==0 locks to PaperSheet even when spatially over vp1 & vp2!
        assert_eq!(
            resolve_first_pick_space(true, [100.0, 100.0], Some(0), &vps, &clip_verts),
            MeasureSpace::PaperSheet
        );

        // Snapped/picked primitive at vp==1 locks directly to PaperViewport(1) even in overlap with vp2.
        assert_eq!(
            resolve_first_pick_space(true, [100.0, 100.0], Some(1), &vps, &clip_verts),
            MeasureSpace::PaperViewport(1)
        );

        // Free-space click in overlap of vp1 and vp2 chooses vp2 (reverse draw order).
        assert_eq!(
            resolve_first_pick_space(true, [100.0, 100.0], None, &vps, &clip_verts),
            MeasureSpace::PaperViewport(2)
        );

        // Free-space click inside vp1 only chooses vp1.
        assert_eq!(
            resolve_first_pick_space(true, [60.0, 60.0], None, &vps, &clip_verts),
            MeasureSpace::PaperViewport(1)
        );

        // Free-space click inside L-shaped vp3 arm hits vp3; click in concave cutout misses to PaperSheet.
        assert_eq!(
            resolve_first_pick_space(true, [210.0, 40.0], None, &vps, &clip_verts),
            MeasureSpace::PaperViewport(3)
        );
        assert_eq!(
            resolve_first_pick_space(true, [240.0, 40.0], None, &vps, &clip_verts),
            MeasureSpace::PaperSheet
        );

        // Free-space click outside all viewports locks to PaperSheet.
        assert_eq!(
            resolve_first_pick_space(true, [10.0, 10.0], None, &vps, &clip_verts),
            MeasureSpace::PaperSheet
        );
    }

    #[test]
    fn space_transform_unprojects_planar_viewports_and_flags_tilted_3d() {
        let paper_origin = [200.0, 150.0];
        let mut vp_planar = make_rect_vp(1, 50.0, 40.0, 200.0, 150.0);
        vp_planar.model_target_f64 = [500_000.0, 3_200_000.0, 0.0];
        vp_planar.view_dir_f64 = [0.0, 0.0, 1.0];
        vp_planar.view_center_dcs = [120.0, -85.0];
        vp_planar.view_twist_rad = 0.62;
        vp_planar.scale_f64 = 0.01; // 1:100

        let mut vp_bottom = vp_planar;
        vp_bottom.viewport_id = 2;
        vp_bottom.view_dir_f64 = [0.0, 0.0, -1.0];

        let mut vp_tilted = vp_planar;
        vp_tilted.viewport_id = 3;
        vp_tilted.view_dir_f64 = [1.0, 1.0, 1.0];
        vp_tilted.scale_f64 = 0.02; // 1:50

        let vps = [vp_planar, vp_bottom, vp_tilted];

        // Planar +Z viewport: unprojection recovers exact WCS XY with < 1e-6 relative error.
        let proj = ViewportProjection::from_record(&vp_planar, paper_origin);
        let p_a_wcs = [500_000.0 + 3450.0, 3_200_000.0 - 1200.0, 0.0];
        let p_b_wcs = [500_000.0 + 6450.0, 3_200_000.0 + 2800.0, 0.0];
        let p_a_paper = proj.wcs_to_layout(p_a_wcs);
        let p_b_paper = proj.wcs_to_layout(p_b_wcs);
        let p_a_rte = [
            p_a_paper[0] - paper_origin[0],
            p_a_paper[1] - paper_origin[1],
        ];
        let p_b_rte = [
            p_b_paper[0] - paper_origin[0],
            p_b_paper[1] - paper_origin[1],
        ];

        let xf = SpaceTransform::from_space(MeasureSpace::PaperViewport(1), paper_origin, &vps);
        assert!(!xf.is_tilted_3d_projection);
        assert!((xf.linear_scale - 100.0).abs() < 1e-9);
        let rec_a = xf.unproject_point_rte(p_a_rte);
        let rec_b = xf.unproject_point_rte(p_b_rte);
        let true_dist = (p_b_wcs[0] - p_a_wcs[0]).hypot(p_b_wcs[1] - p_a_wcs[1]);
        let meas_dist = (rec_b[0] - rec_a[0]).hypot(rec_b[1] - rec_a[1]);
        assert!((meas_dist - true_dist).abs() / true_dist < 1e-9);
        assert!((rec_a[0] - p_a_wcs[0]).abs() < 1e-6);
        assert!((rec_a[1] - p_a_wcs[1]).abs() < 1e-6);

        // Planar -Z (bottom view) is still planar WCS-XY (|wz| == 1.0).
        let xf_bot = SpaceTransform::from_space(MeasureSpace::PaperViewport(2), paper_origin, &vps);
        assert!(!xf_bot.is_tilted_3d_projection);

        // Tilted 3D viewport sets is_tilted_3d_projection = true and measures DCS-plane distance at 1/|scale|.
        let xf_3d = SpaceTransform::from_space(MeasureSpace::PaperViewport(3), paper_origin, &vps);
        assert!(xf_3d.is_tilted_3d_projection);
        assert!((xf_3d.linear_scale - 50.0).abs() < 1e-9);
        let q0 = xf_3d.unproject_point_rte([0.0, 0.0]);
        let q1 = xf_3d.unproject_point_rte([10.0, 0.0]);
        let d_dcs = (q1[0] - q0[0]).hypot(q1[1] - q0[1]);
        assert!((d_dcs - 500.0).abs() < 1e-9);
    }

    #[test]
    fn insunits_matrix_covers_0_through_24_and_lossless_conversions() {
        // 0 = Unitless uses HEAD.measurement: 0 -> inch (25.4), 1 -> mm (1.0)
        assert_eq!(insunits_to_mm(0, 0, None), 25.4);
        assert_eq!(insunits_to_mm(0, 1, None), 1.0);
        // User override supersedes unitless/header
        assert_eq!(insunits_to_mm(0, 1, Some(6)), 1_000.0);
        // Out-of-range > 24 falls back safely via measurement
        assert_eq!(insunits_to_mm(99, 0, None), 25.4);
        assert_eq!(insunits_to_mm(99, 1, None), 1.0);

        let expected: [(u16, f64); 24] = [
            (1, 25.4),
            (2, 304.8),
            (3, 1_609_344.0),
            (4, 1.0),
            (5, 10.0),
            (6, 1_000.0),
            (7, 1_000_000.0),
            (8, 25.4e-6),
            (9, 0.0254),
            (10, 914.4),
            (11, 1.0e-7),
            (12, 1.0e-6),
            (13, 1.0e-3),
            (14, 100.0),
            (15, 10_000.0),
            (16, 100_000.0),
            (17, 1.0e12),
            (18, 149_597_870_700_000.0),
            (19, 9_460_730_472_580_800_000.0),
            (20, 30_856_775_814_913_673_000.0),
            (21, 1_200_000.0 / 3937.0),
            (22, 100_000.0 / 3937.0),
            (23, 3_600_000.0 / 3937.0),
            (24, 6_336_000_000.0 / 3937.0),
        ];
        for (code, mm) in expected {
            let got = insunits_to_mm(code, 1, None);
            let rel = (got - mm).abs() / mm;
            assert!(rel < 1e-12, "code {code}: expected {mm}, got {got}");
        }

        // PaperSheet uses 1:1 paper mm (metric) / inch (imperial) unless explicitly overridden,
        // while PaperViewport(1) uses model $INSUNITS (e.g., meters = 6).
        assert_eq!(
            source_mm_for_space(MeasureSpace::PaperSheet, 6, 1, None),
            1.0
        );
        assert_eq!(
            source_mm_for_space(MeasureSpace::PaperSheet, 6, 0, None),
            25.4
        );
        assert_eq!(
            source_mm_for_space(MeasureSpace::PaperViewport(1), 6, 1, None),
            1_000.0
        );
        assert_eq!(
            source_mm_for_space(MeasureSpace::PaperSheet, 6, 1, Some(5)),
            10.0
        );

        // Lossless live length & area conversion across mm/cm/m/in/ft
        let len_m = convert_length(3048.0, 1.0, 1.0, DisplayUnit::M);
        let len_ft = convert_length(3048.0, 1.0, 1.0, DisplayUnit::Ft);
        assert!((len_m - 3.048).abs() < 1e-12);
        assert!((len_ft - 10.0).abs() < 1e-12);
        let area_m2 = convert_area(2_000_000.0, 1.0, 1.0, DisplayUnit::M);
        assert!((area_m2 - 2.0).abs() < 1e-12);
        let area_cal = convert_area(2.0, 1_000.0, 2.0, DisplayUnit::M);
        assert!((area_cal - 8.0).abs() < 1e-12);
    }

    #[test]
    fn length_polyline_and_coordinate_solvers_preserve_true_scale() {
        let mut vp = make_rect_vp(1, 0.0, 0.0, 400.0, 300.0);
        vp.model_target_f64 = [10_000.0, 20_000.0, 0.0];
        vp.scale_f64 = 0.02; // 1:50 => linear_scale = 50
        vp.view_twist_rad = core::f64::consts::FRAC_PI_2;
        let xf = SpaceTransform::from_space(MeasureSpace::PaperViewport(1), [0.0, 0.0], &[vp]);

        // Paper delta (30, 40) at 1:50 => true length 50 * 50 = 2500.
        let m = measure_length([0.0, 0.0], [30.0, 40.0], &xf);
        assert!((m.length - 2500.0).abs() < 1e-9);
        assert!((m.dx.hypot(m.dy) - 2500.0).abs() < 1e-9);
        assert!(m.angle_deg >= 0.0 && m.angle_deg < 360.0);
        assert!(!m.is_tilted_3d_projection);

        // Polyline 3-4-5 right path in paper => [1500, 2000], sum = 3500
        let poly = measure_polyline(&[[0.0, 0.0], [30.0, 0.0], [30.0, 40.0]], &xf);
        assert_eq!(poly.segment_lengths.len(), 2);
        assert!((poly.segment_lengths[0] - 1500.0).abs() < 1e-9);
        assert!((poly.segment_lengths[1] - 2000.0).abs() < 1e-9);
        assert!((poly.total_length - 3500.0).abs() < 1e-9);

        // Coordinate readout at viewport paper center recovers model_target_f64
        let c = measure_coordinate([0.0, 0.0], &xf);
        assert!((c.x - 10_000.0).abs() < 1e-9);
        assert!((c.y - 20_000.0).abs() < 1e-9);
        assert!((c.wcs_3d[0] - 10_000.0).abs() < 1e-9);
        assert_eq!(c.space, MeasureSpace::PaperViewport(1));
    }

    #[test]
    fn angle_solvers_handle_parallel_cursor_sectors_and_three_point_mode() {
        // Two non-touching segments whose extensions meet at (0, 0) at 60° / 120°.
        let s3 = 3.0_f64.sqrt();
        let a0 = [2.0, 0.0];
        let a1 = [10.0, 0.0];
        let b0 = [1.0, s3];
        let b1 = [5.0, 5.0 * s3];

        // Cursor in acute 60° sector (30° ray)
        let acute = measure_angle_lines_true(a0, a1, b0, b1, Some([5.0, 2.0]), false);
        assert!(!acute.is_parallel);
        assert!((acute.angle_deg - 60.0).abs() < 1e-9);
        assert!((acute.supplementary_deg - 120.0).abs() < 1e-9);
        assert!(acute.vertex_true[0].abs() < 1e-9 && acute.vertex_true[1].abs() < 1e-9);

        // Cursor in obtuse 120° sector (120° ray)
        let obtuse = measure_angle_lines_true(a0, a1, b0, b1, Some([-2.0, 5.0]), false);
        assert!(!obtuse.is_parallel);
        assert!((obtuse.angle_deg - 120.0).abs() < 1e-9);
        assert!((obtuse.supplementary_deg - 60.0).abs() < 1e-9);

        // Parallel and nearly-parallel lines return 0° with is_parallel = true, never NaN!
        let par = measure_angle_lines_true(
            [0.0, 0.0],
            [10.0, 0.0],
            [0.0, 5.0],
            [10.0, 5.0 + 1e-12],
            Some([5.0, 2.5]),
            false,
        );
        assert!(par.is_parallel);
        assert_eq!(par.angle_deg, 0.0);
        assert!(par.angle_rad.is_finite() && par.vertex_true[0].is_finite());

        // 3-point mode: right angle (90°) and straight angle (180°)
        let right = measure_angle_3pt_true([10.0, 10.0], [20.0, 10.0], [10.0, 20.0], false);
        assert!(!right.is_parallel);
        assert!((right.angle_deg - 90.0).abs() < 1e-9);

        let straight = measure_angle_3pt_true([0.0, 0.0], [5.0, 0.0], [-5.0, 0.0], false);
        assert!(straight.is_parallel);
        assert!((straight.angle_deg - 180.0).abs() < 1e-9);
    }

    #[test]
    fn arc_solvers_compute_analytic_and_three_point_circumcircle_with_collinear_guard() {
        let mut vp = make_rect_vp(1, 0.0, 0.0, 400.0, 300.0);
        vp.scale_f64 = 0.01; // 1:100 => linear_scale = 100
        let xf = SpaceTransform::from_space(MeasureSpace::PaperViewport(1), [0.0, 0.0], &[vp]);

        // Analytic ARC0: layout radius = 12.5 => true R = 1250, sweep = -PI/2 (mirrored CW arc!)
        let a = measure_arc_analytic([10.0, 20.0], 12.5, 0.0, -core::f64::consts::FRAC_PI_2, &xf);
        assert!((a.radius - 1250.0).abs() < 1e-9);
        assert!((a.arc_length - 1250.0 * core::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert!((a.chord_length - 1250.0 * core::f64::consts::SQRT_2).abs() < 1e-9);
        assert!((a.central_angle_deg - 90.0).abs() < 1e-9);

        // 3-point circumcircle: semicircle of radius 100 centered at (50, -30)
        // Going CW through bottom midpoint (50, -130): p1=(150,-30), pm=(50,-130), p2=(-50,-30)
        let cw = measure_arc_3pt_true([150.0, -30.0], [50.0, -130.0], [-50.0, -30.0], false)
            .expect("non-collinear 3-pt arc");
        assert!((cw.radius - 100.0).abs() < 1e-9);
        assert!((cw.center_true[0] - 50.0).abs() < 1e-9);
        assert!((cw.center_true[1] + 30.0).abs() < 1e-9);
        assert!((cw.arc_length - 100.0 * PI).abs() < 1e-9);
        assert!((cw.chord_length - 200.0).abs() < 1e-9);
        assert!((cw.central_angle_deg - 180.0).abs() < 1e-9);
        assert!(cw.sweep_angle_rad < 0.0);

        // Major arc (> 180°): p1=(10,0), pm=(-10,0), p2=(0,-10) -> 270° CCW arc!
        let major = measure_arc_3pt_true([10.0, 0.0], [-10.0, 0.0], [0.0, -10.0], false)
            .expect("270-deg major arc");
        assert!((major.radius - 10.0).abs() < 1e-9);
        assert!((major.central_angle_deg - 270.0).abs() < 1e-9);
        assert!((major.arc_length - 15.0 * PI).abs() < 1e-9);
        assert!(major.sweep_angle_rad > 0.0);

        // Collinear points return Err(CollinearPoints)
        assert_eq!(
            measure_arc_3pt_true([0.0, 0.0], [5.0, 5.0], [10.0, 10.0], false),
            Err(MeasureError::CollinearPoints)
        );
    }

    #[test]
    fn manual_polygon_area_handles_geodetic_simple_bowtie_pentagram_and_limits() {
        // 1. Geodetic simple rectangle (10 x 20 at +3.95e7, +4.2e6): centroid-rebased Shoelace stays exact.
        let ox = 39_500_000.0;
        let oy = 4_200_000.0;
        let rect = [
            [ox, oy],
            [ox + 10.0, oy],
            [ox + 10.0, oy + 20.0],
            [ox, oy + 20.0],
        ];
        let r = measure_polygon_area_true(&rect, false).expect("simple rect");
        assert!(!r.is_self_intersecting);
        assert!((r.area - 200.0).abs() < 1e-6, "got {}", r.area);
        assert!((r.perimeter - 60.0).abs() < 1e-9);

        // 2. Figure-8 bowtie: naive signed Shoelace cancels to 0, even-odd net area is 2 * 25 = 50.
        let bowtie = [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
        let b = measure_polygon_area_true(&bowtie, false).expect("bowtie");
        assert!(b.is_self_intersecting);
        assert!((b.area - 50.0).abs() < 1e-6, "got {}", b.area);
        let expected_perim = 20.0 + 20.0 * core::f64::consts::SQRT_2;
        assert!((b.perimeter - expected_perim).abs() < 1e-9);

        // 3. Regular 5-pointed star (pentagram, outer radius R=10):
        // Vertices at k * 4*PI/5 (step 2 around pentagon).
        // Under even-odd rule, the 5 outer spikes are odd-parity (inside) and the central pentagon is even-parity (hole)!
        // Inner pentagon radius r = R * cos(2*PI/5) / cos(PI/5).
        // Outer star total area (nonzero) = 5 * (0.5 * R * r * sin(PI/5) * 2) ... wait:
        // 10 triangles around center: 5 pairs of (R, r, angle PI/5) -> A_star_nonzero = 5 * R * r * sin(PI/5)
        // Central pentagon area = 5 * 0.5 * r^2 * sin(2*PI/5)
        // Even-odd net area = A_star_nonzero - A_inner_pentagon!
        let big_r = 10.0_f64;
        let mut star = Vec::with_capacity(5);
        for k in 0..5 {
            let ang = (k as f64) * 4.0 * PI / 5.0;
            star.push([big_r * ang.cos(), big_r * ang.sin()]);
        }
        let inner_r = big_r * (2.0 * PI / 5.0).cos() / (PI / 5.0).cos();
        let a_nonzero = 5.0 * big_r * inner_r * (PI / 5.0).sin();
        let a_center = 2.5 * inner_r * inner_r * (2.0 * PI / 5.0).sin();
        let expected_star_evenodd = a_nonzero - a_center;
        let s = measure_polygon_area_true(&star, false).expect("pentagram");
        assert!(s.is_self_intersecting);
        assert!(
            (s.area - expected_star_evenodd).abs() / expected_star_evenodd < 1e-9,
            "expected {expected_star_evenodd}, got {}",
            s.area
        );

        // 4. Guards on vertex counts
        assert_eq!(
            measure_polygon_area_true(&[[0.0, 0.0], [1.0, 0.0]], false),
            Err(MeasureError::TooFewVertices)
        );
        let too_many = vec![[0.0, 0.0]; MAX_MANUAL_POLYGON_VERTICES + 1];
        assert_eq!(
            measure_polygon_area_true(&too_many, false),
            Err(MeasureError::TooManyVertices)
        );
    }

    #[test]
    fn ring_arbitration_beats_a1_border_handles_paper_hatch_occlusion_and_curve_tiebreak() {
        use crate::snap::{SnapPackBuilder, SnapScene};
        use crate::xcf::{
            XcfRingLoop, XcfRingRecord, XcfRingVertex, RING_FLAG_HAS_HOLES, RING_FLAG_IS_HATCH,
        };

        let mut rings = Vec::new();
        let mut loops = Vec::new();
        let mut verts = Vec::new();

        let mut push_rect_ring = |x0: f32,
                                  y0: f32,
                                  x1: f32,
                                  y1: f32,
                                  hole: Option<[f32; 4]>,
                                  entity_idx: u32,
                                  layer_id: u16,
                                  viewport_id: u8,
                                  flags: u8| {
            let loop_start = loops.len() as u32;
            let vs0 = verts.len() as u32;
            verts.push(XcfRingVertex { pos_rte: [x0, y0] });
            verts.push(XcfRingVertex { pos_rte: [x1, y0] });
            verts.push(XcfRingVertex { pos_rte: [x1, y1] });
            verts.push(XcfRingVertex { pos_rte: [x0, y1] });
            loops.push(XcfRingLoop {
                vert_start: vs0,
                vert_count: 4,
            });
            let mut area = f64::from(x1 - x0) * f64::from(y1 - y0);
            let mut perim = 2.0 * (f64::from(x1 - x0) + f64::from(y1 - y0));
            let mut loop_count = 1u32;
            if let Some([hx0, hy0, hx1, hy1]) = hole {
                let vs1 = verts.len() as u32;
                verts.push(XcfRingVertex {
                    pos_rte: [hx0, hy0],
                });
                verts.push(XcfRingVertex {
                    pos_rte: [hx1, hy0],
                });
                verts.push(XcfRingVertex {
                    pos_rte: [hx1, hy1],
                });
                verts.push(XcfRingVertex {
                    pos_rte: [hx0, hy1],
                });
                loops.push(XcfRingLoop {
                    vert_start: vs1,
                    vert_count: 4,
                });
                area -= f64::from(hx1 - hx0) * f64::from(hy1 - hy0);
                perim += 2.0 * (f64::from(hx1 - hx0) + f64::from(hy1 - hy0));
                loop_count = 2;
            }
            rings.push(XcfRingRecord {
                bbox_rte: [x0, y0, x1, y1],
                area_f64: area,
                perimeter_f64: perim,
                centroid_rte: [0.5 * (x0 + x1), 0.5 * (y0 + y1)],
                loop_start,
                loop_count,
                entity_idx,
                layer_id,
                viewport_id,
                flags,
            });
        };

        // 1. Huge A1 paper border (vp=0, entity=100, area=841*594=499,554)
        push_rect_ring(0.0, 0.0, 841.0, 594.0, None, 100, 0, 0, 0);
        // 2. Viewport 1 room with hole (vp=1, entity=200, outer 100x80 at [100..200, 100..180], hole [140..160, 130..150])
        push_rect_ring(
            100.0,
            100.0,
            200.0,
            180.0,
            Some([140.0, 130.0, 160.0, 150.0]),
            200,
            0,
            1,
            RING_FLAG_HAS_HOLES,
        );
        // 3. Coincident HATCH on same room (vp=1, entity=201, near-equal area -> curve entity 200 must win!)
        push_rect_ring(
            100.0,
            100.0,
            200.0,
            180.0,
            Some([140.0, 130.0, 160.0, 150.0]),
            201,
            0,
            1,
            RING_FLAG_HAS_HOLES | RING_FLAG_IS_HATCH,
        );
        // 4. Opaque paper-space HATCH patch at [300..360, 100..160] (vp=0, entity=300) over a viewport room [290..370, 90..170] (vp=1, entity=301)
        push_rect_ring(
            300.0,
            100.0,
            360.0,
            160.0,
            None,
            300,
            0,
            0,
            RING_FLAG_IS_HATCH,
        );
        push_rect_ring(290.0, 90.0, 370.0, 170.0, None, 301, 0, 1, 0);
        // 5. Small viewport column inside [310..320, 110..120] (vp=1, entity=302, smaller area=100 than paper hatch=3600,
        //    but MUST be discarded because opaque vp=0 HATCH 300 visually occludes it!)
        push_rect_ring(310.0, 110.0, 320.0, 120.0, None, 302, 0, 1, 0);

        let mut builder = SnapPackBuilder::new();
        builder.begin_rng0();
        builder.push_bytes(bytemuck::cast_slice(&rings));
        builder.begin_rnl0();
        builder.push_bytes(bytemuck::cast_slice(&loops));
        builder.begin_rnv0();
        builder.push_bytes(bytemuck::cast_slice(&verts));
        let pack = builder.finish();

        let vp1 = make_rect_vp(1, 250.0, 150.0, 400.0, 200.0); // [50..450, 50..250]
        let mut scene = SnapScene::new();
        scene.set_viewports(&[vp1], &[]);
        scene.mount_slot(0, &pack).expect("mount slot 0");

        // A. Click inside viewport room (avoiding hole): small room (entity 200, curve) beats A1 border (100) AND hatch (201)!
        let hit_room = scene
            .query_pick_ring([115.0, 115.0], 2.0, &[1], None)
            .expect("should pick room ring");
        assert_eq!(hit_room.pick.entity_idx, 200);
        assert_eq!(hit_room.pick.viewport_id, 1);
        assert_eq!(hit_room.loops_rte.len(), 2); // outer + hole loop for evenodd highlight!

        // True-scale area at 1:100 (scale=0.01 => linear_scale=100): (8000 - 400) * 10000 = 76_000_000
        let xf = SpaceTransform::from_space(MeasureSpace::PaperViewport(1), [0.0, 0.0], &[vp1]);
        let area_m = measure_ring_area(hit_room.pick.area_f64, hit_room.pick.perimeter_f64, &xf);
        assert!((area_m.area - 76_000_000.0).abs() < 1e-6);

        // B. Click inside the hole [150, 140]: room 200 & 201 are excluded by evenodd, falls through to outer A1 border 100!
        let hit_hole = scene
            .query_pick_ring([150.0, 140.0], 2.0, &[1], None)
            .expect("hole falls through to A1 border");
        assert_eq!(hit_hole.pick.entity_idx, 100);
        assert_eq!(hit_hole.pick.viewport_id, 0);

        // C. Click inside opaque paper HATCH over smaller viewport column [315, 115]:
        //    viewport column 302 (area=100) is occluded by vp==0 HATCH 300 (area=3600), so 300 MUST win!
        let hit_occ = scene
            .query_pick_ring([315.0, 115.0], 1.0, &[1], None)
            .expect("paper hatch should win over occluded viewport column");
        assert_eq!(hit_occ.pick.entity_idx, 300);
        assert_eq!(hit_occ.pick.viewport_id, 0);

        // D. Boundary stroke hit on vp==0 ring edge (x=300, y=130) beats nearby vp==1 ring.
        let hit_edge = scene
            .query_pick_ring([300.0, 130.0], 2.0, &[1], None)
            .expect("boundary hit should succeed");
        assert_eq!(hit_edge.pick.entity_idx, 300);
        assert_eq!(hit_edge.pick.viewport_id, 0);
    }

    mod p13_proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(96))]

            // P-13a: Planar VPT0 unprojection (1:1..1:1000, arbitrary twist & view_center_dcs, +Z/-Z)
            // preserves length, angle, arc length/radius/chord, and ring area/perimeter within < 1e-6 relative error.
            #[test]
            fn p13_planar_viewport_unprojection_precision(
                tx in -1.0e5f64..1.0e5f64,
                ty in -1.0e5f64..1.0e5f64,
                vcx in -5.0e3f64..5.0e3f64,
                vcy in -5.0e3f64..5.0e3f64,
                twist in -TAU..TAU,
                scale in 1.0e-3f64..1.0f64,
                flip_z in prop::bool::ANY,
                dx1 in 10.0f64..5000.0f64,
                dy1 in -5000.0f64..5000.0f64,
                ang_delta in 0.08f64..(PI - 0.08),
                arc_r in 5.0f64..2000.0f64,
                arc_sweep in 0.1f64..(TAU - 0.1),
                ring_w in 50.0f64..2000.0f64,
                ring_h in 50.0f64..2000.0f64,
                hole_frac in 0.1f64..0.45f64,
            ) {
                let paper_origin = [250.0, 180.0];
                let vp = XcfViewportRecord {
                    model_target_f64: [tx, ty, 0.0],
                    view_dir_f64: [0.0, 0.0, if flip_z { -1.0 } else { 1.0 }],
                    view_center_dcs: [vcx, vcy],
                    view_twist_rad: twist,
                    scale_f64: scale,
                    paper_center_rte: [100.0, 80.0],
                    paper_size: [400.0, 300.0],
                    clip_vert_start: 0,
                    clip_vert_count: 0,
                    viewport_id: 1,
                    flags: 0,
                    reserved: [0; 6],
                };
                let proj = ViewportProjection::from_record(&vp, paper_origin);
                let xf = SpaceTransform::from_space(MeasureSpace::PaperViewport(1), paper_origin, &[vp]);
                prop_assert!(!xf.is_tilted_3d_projection);

                let to_rte = |p_wcs: [f64; 2]| -> [f64; 2] {
                    let pp = proj.wcs_to_layout([p_wcs[0], p_wcs[1], 0.0]);
                    [pp[0] - paper_origin[0], pp[1] - paper_origin[1]]
                };

                // Length & 3-point angle check
                let p0 = [tx + 123.0, ty - 456.0];
                let p1 = [p0[0] + dx1, p0[1] + dy1];
                let base_ang = dy1.atan2(dx1);
                let len1 = dx1.hypot(dy1);
                let p2 = [
                    p0[0] + len1 * (base_ang + ang_delta).cos(),
                    p0[1] + len1 * (base_ang + ang_delta).sin(),
                ];
                let m_len = measure_length(to_rte(p0), to_rte(p1), &xf);
                prop_assert!((m_len.length - len1).abs() / len1 < 1.0e-6);

                let m_ang = measure_angle_3pt(to_rte(p0), to_rte(p1), to_rte(p2), &xf);
                prop_assert!((m_ang.angle_rad - ang_delta).abs() / ang_delta < 1.0e-6);

                // Analytic ARC0 check (projected layout radius = arc_r * scale)
                let c_rte = to_rte(p0);
                let m_arc = measure_arc_analytic(c_rte, arc_r * scale, 0.3, arc_sweep, &xf);
                let exp_arc_len = arc_r * arc_sweep;
                let exp_chord = 2.0 * arc_r * (0.5 * arc_sweep).sin();
                prop_assert!((m_arc.radius - arc_r).abs() / arc_r < 1.0e-6);
                prop_assert!((m_arc.arc_length - exp_arc_len).abs() / exp_arc_len < 1.0e-6);
                prop_assert!((m_arc.chord_length - exp_chord).abs() / exp_chord < 1.0e-6);

                // Ring with hole check (layout area = true_area * scale^2, layout perim = true_perim * scale)
                let hole_w = ring_w * hole_frac;
                let hole_h = ring_h * hole_frac;
                let true_area = ring_w * ring_h - hole_w * hole_h;
                let true_perim = 2.0 * (ring_w + ring_h + hole_w + hole_h);
                let m_ring = measure_ring_area(true_area * scale * scale, true_perim * scale, &xf);
                prop_assert!((m_ring.area - true_area).abs() / true_area < 1.0e-6);
                prop_assert!((m_ring.perimeter - true_perim).abs() / true_perim < 1.0e-6);
            }

            // P-13b: Tilted 3D viewports flag is_tilted_3d_projection and measure DCS-plane scale.
            #[test]
            fn p13_tilted_3d_viewport_flags_projection_mode(
                vx in 0.2f64..2.0f64,
                vy in -2.0f64..2.0f64,
                vz in 0.1f64..2.0f64,
                scale in 1.0e-3f64..1.0f64,
                dx in 1.0f64..50.0f64,
                dy in -50.0f64..50.0f64,
            ) {
                let vp = XcfViewportRecord {
                    model_target_f64: [0.0, 0.0, 0.0],
                    view_dir_f64: [vx, vy, vz],
                    view_center_dcs: [0.0, 0.0],
                    view_twist_rad: 0.25,
                    scale_f64: scale,
                    paper_center_rte: [0.0, 0.0],
                    paper_size: [200.0, 200.0],
                    clip_vert_start: 0,
                    clip_vert_count: 0,
                    viewport_id: 2,
                    flags: 0,
                    reserved: [0; 6],
                };
                let xf = SpaceTransform::from_space(MeasureSpace::PaperViewport(2), [0.0, 0.0], &[vp]);
                prop_assert!(xf.is_tilted_3d_projection);
                let m = measure_length([0.0, 0.0], [dx, dy], &xf);
                let expected = dx.hypot(dy) / scale;
                prop_assert!((m.length - expected).abs() / expected < 1.0e-6);
            }

            // P-13c: Self-intersecting polygons yield strictly positive even-odd net area matching
            // stratified grid Monte-Carlo integration.
            #[test]
            fn p13_self_intersecting_polygon_matches_grid_monte_carlo(
                coords in prop::collection::vec((-10.0f64..10.0f64, -10.0f64..10.0f64), 4..=9),
            ) {
                let pts: Vec<[f64; 2]> = coords.into_iter().map(|(x, y)| [x, y]).collect();
                let res = measure_polygon_area_true(&pts, false).expect("valid polygon");
                prop_assert!(res.area >= 0.0 && res.area.is_finite());

                let mut min_x = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for p in &pts {
                    min_x = min_x.min(p[0]);
                    max_x = max_x.max(p[0]);
                    min_y = min_y.min(p[1]);
                    max_y = max_y.max(p[1]);
                }
                let span_x = max_x - min_x;
                let span_y = max_y - min_y;
                let bbox_area = span_x * span_y;
                if bbox_area > 1.0e-4 {
                    const GRID: usize = 96;
                    let step_x = span_x / (GRID as f64);
                    let step_y = span_y / (GRID as f64);
                    let mut inside_count = 0usize;
                    for gy in 0..GRID {
                        let y = min_y + (gy as f64 + 0.5) * step_y;
                        for gx in 0..GRID {
                            let x = min_x + (gx as f64 + 0.5) * step_x;
                            if point_in_poly_evenodd_f64([x, y], &pts) {
                                inside_count += 1;
                            }
                        }
                    }
                    let mc_area = bbox_area * (inside_count as f64) / ((GRID * GRID) as f64);
                    // Boundary error on an N x N grid is bounded by ~2 * perimeter * max(step_x, step_y).
                    let bound = (2.5 * res.perimeter * step_x.max(step_y)).max(0.03 * bbox_area);
                    prop_assert!(
                        (res.area - mc_area).abs() <= bound,
                        "exact={} vs mc={} (diff={}, bound={}, self_ix={}, pts={:?})",
                        res.area,
                        mc_area,
                        (res.area - mc_area).abs(),
                        bound,
                        res.is_self_intersecting,
                        pts
                    );
                }
            }
        }
    }

    #[test]
    fn hardening_subunit_bowtie_tilted_wcs_coord_and_bounded_wrap_tau() {
        // 1. Sub-unit (1e-6 wide) self-intersecting bowtie (area 5e-13 < old 1e-12 floor) must not be zeroed.
        let tiny_bowtie = [[0.0, 0.0], [1.0e-6, 1.0e-6], [1.0e-6, 0.0], [0.0, 1.0e-6]];
        let tiny_res = measure_polygon_area_true(&tiny_bowtie, false).expect("tiny bowtie");
        assert!(tiny_res.is_self_intersecting);
        // Exact area = 2 triangles of base 1e-6 and height 0.5e-6 => 5e-13
        assert!(
            (tiny_res.area - 0.5e-12).abs() < 1.0e-18,
            "area={}",
            tiny_res.area
        );

        // 2. Tilted 3D viewport M-05 coordinate reports WCS XY (not DCS (0, 0)) at viewport center.
        let tilted_vp = XcfViewportRecord {
            model_target_f64: [1234.5, 6789.25, 50.0],
            view_dir_f64: [1.0, 1.0, 1.0],
            view_center_dcs: [0.0, 0.0],
            view_twist_rad: 0.0,
            scale_f64: 0.01,
            paper_center_rte: [100.0, 80.0],
            paper_size: [100.0, 80.0],
            clip_vert_start: 0,
            clip_vert_count: 0,
            viewport_id: 1,
            flags: 0,
            reserved: [0; 6],
        };
        let xf =
            SpaceTransform::from_space(MeasureSpace::PaperViewport(1), [0.0, 0.0], &[tilted_vp]);
        assert!(xf.is_tilted_3d_projection);
        let coord = measure_coordinate([100.0, 80.0], &xf);
        assert!((coord.x - 1234.5).abs() < 1.0e-6, "x={}", coord.x);
        assert!((coord.y - 6789.25).abs() < 1.0e-6, "y={}", coord.y);

        // 3. Bounded O(1) wrap_tau never hangs on extreme or non-finite angles.
        assert_eq!(wrap_tau(f64::NAN), 0.0);
        assert_eq!(wrap_tau(f64::INFINITY), 0.0);
        assert_eq!(wrap_tau(f64::NEG_INFINITY), 0.0);
        let w = wrap_tau(1.0e12);
        assert!((0.0..TAU).contains(&w));
    }
}
