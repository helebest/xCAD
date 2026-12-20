//! Procedural parametric 2D engineering markup geometry, grip handles, and hit-testing (`A-01`..`A-13`).
//!
//! Zero external geometry dependencies — designed to run identically natively (for Phase 2
//! DWG/DXF write-back and vector PDF export) and inside `wasm32-unknown-unknown` within the
//! `< 256 KiB` total WASM bundle budget.

use core::f64::consts::{PI, TAU};

const EPS: f64 = 1.0e-9;

/// Strict `1..=17` parametric markup kinds shared 1:1 across Rust core, WASM, SDK, and server.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkupKind {
    Text = 1,
    LeaderArrow = 2,
    LeaderOrtho = 3,
    RevCloudRect = 4,
    RevCloudPoly = 5,
    RevCloudLeader = 6,
    Line = 7,
    Arrow = 8,
    Polyline = 9,
    Rect = 10,
    Circle = 11,
    Ellipse = 12,
    Polygon = 13,
    Highlighter = 14,
    Freehand = 15,
    Stamp = 16,
    PhotoPin = 17,
}

impl MarkupKind {
    pub const ALL: [Self; 17] = [
        Self::Text,
        Self::LeaderArrow,
        Self::LeaderOrtho,
        Self::RevCloudRect,
        Self::RevCloudPoly,
        Self::RevCloudLeader,
        Self::Line,
        Self::Arrow,
        Self::Polyline,
        Self::Rect,
        Self::Circle,
        Self::Ellipse,
        Self::Polygon,
        Self::Highlighter,
        Self::Freehand,
        Self::Stamp,
        Self::PhotoPin,
    ];

    #[must_use]
    pub const fn from_u8(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Text),
            2 => Some(Self::LeaderArrow),
            3 => Some(Self::LeaderOrtho),
            4 => Some(Self::RevCloudRect),
            5 => Some(Self::RevCloudPoly),
            6 => Some(Self::RevCloudLeader),
            7 => Some(Self::Line),
            8 => Some(Self::Arrow),
            9 => Some(Self::Polyline),
            10 => Some(Self::Rect),
            11 => Some(Self::Circle),
            12 => Some(Self::Ellipse),
            13 => Some(Self::Polygon),
            14 => Some(Self::Highlighter),
            15 => Some(Self::Freehand),
            16 => Some(Self::Stamp),
            17 => Some(Self::PhotoPin),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::LeaderArrow => "leader-arrow",
            Self::LeaderOrtho => "leader-ortho",
            Self::RevCloudRect => "rev-cloud-rect",
            Self::RevCloudPoly => "rev-cloud-poly",
            Self::RevCloudLeader => "rev-cloud-leader",
            Self::Line => "line",
            Self::Arrow => "arrow",
            Self::Polyline => "polyline",
            Self::Rect => "rect",
            Self::Circle => "circle",
            Self::Ellipse => "ellipse",
            Self::Polygon => "polygon",
            Self::Highlighter => "highlighter",
            Self::Freehand => "freehand",
            Self::Stamp => "stamp",
            Self::PhotoPin => "photo-pin",
        }
    }

    #[must_use]
    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "text" => Some(Self::Text),
            "leader-arrow" => Some(Self::LeaderArrow),
            "leader-ortho" => Some(Self::LeaderOrtho),
            "rev-cloud-rect" => Some(Self::RevCloudRect),
            "rev-cloud-poly" => Some(Self::RevCloudPoly),
            "rev-cloud-leader" => Some(Self::RevCloudLeader),
            "line" => Some(Self::Line),
            "arrow" => Some(Self::Arrow),
            "polyline" => Some(Self::Polyline),
            "rect" => Some(Self::Rect),
            "circle" => Some(Self::Circle),
            "ellipse" => Some(Self::Ellipse),
            "polygon" => Some(Self::Polygon),
            "highlighter" => Some(Self::Highlighter),
            "freehand" => Some(Self::Freehand),
            "stamp" => Some(Self::Stamp),
            "photo-pin" => Some(Self::PhotoPin),
            _ => None,
        }
    }
}

impl core::str::FromStr for MarkupKind {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_str(s).ok_or(())
    }
}

/// Built-in engineering stamp presets (`preset_id` 0..=4) plus custom (`5`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StampPreset {
    Approved = 0,
    Revise = 1,
    Urgent = 2,
    Void = 3,
    Countersign = 4,
    Custom = 5,
}

impl StampPreset {
    #[must_use]
    pub const fn from_u8(id: u8) -> Self {
        match id {
            0 => Self::Approved,
            1 => Self::Revise,
            2 => Self::Urgent,
            3 => Self::Void,
            4 => Self::Countersign,
            _ => Self::Custom,
        }
    }
}

/// Semantic role of a blue interactive Grip handle.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GripKind {
    Vertex = 0,
    CornerResize = 1,
    EdgeResize = 2,
    Radius = 3,
    RotateScale = 4,
    Move = 5,
}

/// Single interactive control grip handle in Layout World coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkupGrip {
    pub id: u32,
    pub pos: [f64; 2],
    pub kind: GripKind,
}

/// Reusable procedural tessellation output buffers (zero allocations across frames when reused).
#[derive(Clone, Debug, Default)]
pub struct MarkupTessellation {
    /// Flat line segments: `[x0, y0, x1, y1, ...]` (4 `f64` per segment).
    pub lines: Vec<f64>,
    /// Flat filled triangles: `[x0, y0, x1, y1, x2, y2, ...]` (6 `f64` per triangle).
    pub fills: Vec<f64>,
    /// Flat control grips: `[x, y, grip_id, grip_kind, ...]` (4 `f64` per grip).
    pub grips: Vec<f64>,
}

impl MarkupTessellation {
    pub fn clear(&mut self) {
        self.lines.clear();
        self.fills.clear();
        self.grips.clear();
    }

    #[inline]
    pub fn push_line(&mut self, a: [f64; 2], b: [f64; 2]) {
        self.lines.extend_from_slice(&[a[0], a[1], b[0], b[1]]);
    }

    #[inline]
    pub fn push_tri(&mut self, a: [f64; 2], b: [f64; 2], c: [f64; 2]) {
        self.fills
            .extend_from_slice(&[a[0], a[1], b[0], b[1], c[0], c[1]]);
    }

    #[inline]
    pub fn push_grip(&mut self, id: u32, pos: [f64; 2], kind: GripKind) {
        self.grips
            .extend_from_slice(&[pos[0], pos[1], f64::from(id), f64::from(kind as u8)]);
    }
}

/// Result of hit-testing a markup against a Layout World pick coordinate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarkupHit {
    Grip { grip_id: u32, dist: f64 },
    Body { dist: f64 },
}

#[inline]
fn all_finite(params: &[f64]) -> bool {
    params.iter().all(|v| v.is_finite())
}

#[inline]
fn dist_pt(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[inline]
fn point_seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    if len2 <= EPS * EPS {
        return dist_pt(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    let proj = [a[0] + t * dx, a[1] + t * dy];
    dist_pt(p, proj)
}

#[inline]
fn point_in_tri(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> bool {
    let cross = |u: [f64; 2], v: [f64; 2], w: [f64; 2]| {
        (v[0] - u[0]) * (w[1] - u[1]) - (v[1] - u[1]) * (w[0] - u[0])
    };
    if cross(a, b, c).abs() <= EPS * EPS {
        return false;
    }
    let d1 = cross(a, b, p);
    let d2 = cross(b, c, p);
    let d3 = cross(c, a, p);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn push_arrowhead(out: &mut MarkupTessellation, tip: [f64; 2], from: [f64; 2], size: f64) {
    let dx = tip[0] - from[0];
    let dy = tip[1] - from[1];
    let len = dx.hypot(dy);
    if len <= EPS || size <= EPS {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let s = size.min(len * 0.9);
    let half_w = s * 0.34;
    let base = [tip[0] - ux * s, tip[1] - uy * s];
    let left = [base[0] - uy * half_w, base[1] + ux * half_w];
    let right = [base[0] + uy * half_w, base[1] - ux * half_w];
    out.push_tri(tip, left, right);
}

fn push_rect_edges(out: &mut MarkupTessellation, min_x: f64, min_y: f64, max_x: f64, max_y: f64) {
    let bl = [min_x, min_y];
    let br = [max_x, min_y];
    let tr = [max_x, max_y];
    let tl = [min_x, max_y];
    out.push_line(bl, br);
    out.push_line(br, tr);
    out.push_line(tr, tl);
    out.push_line(tl, bl);
}

fn push_rect_grips_8way(
    out: &mut MarkupTessellation,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) {
    let cx = 0.5 * (min_x + max_x);
    let cy = 0.5 * (min_y + max_y);
    out.push_grip(0, [min_x, min_y], GripKind::CornerResize);
    out.push_grip(1, [max_x, min_y], GripKind::CornerResize);
    out.push_grip(2, [max_x, max_y], GripKind::CornerResize);
    out.push_grip(3, [min_x, max_y], GripKind::CornerResize);
    out.push_grip(4, [cx, min_y], GripKind::EdgeResize);
    out.push_grip(5, [max_x, cy], GripKind::EdgeResize);
    out.push_grip(6, [cx, max_y], GripKind::EdgeResize);
    out.push_grip(7, [min_x, cy], GripKind::EdgeResize);
    out.push_grip(8, [cx, cy], GripKind::Move);
}

fn apply_rect_8way_drag(
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    grip_id: u32,
    target: [f64; 2],
) -> [f64; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (min_x, min_y, max_x, max_y);
    match grip_id {
        0 => {
            x0 = target[0];
            y0 = target[1];
        }
        1 => {
            x1 = target[0];
            y0 = target[1];
        }
        2 => {
            x1 = target[0];
            y1 = target[1];
        }
        3 => {
            x0 = target[0];
            y1 = target[1];
        }
        4 => {
            y0 = target[1];
        }
        5 => {
            x1 = target[0];
        }
        6 => {
            y1 = target[1];
        }
        7 => {
            x0 = target[0];
        }
        8 => {
            let dx = target[0] - 0.5 * (min_x + max_x);
            let dy = target[1] - 0.5 * (min_y + max_y);
            x0 += dx;
            x1 += dx;
            y0 += dy;
            y1 += dy;
        }
        _ => {}
    }
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

/// Iterative Ramer-Douglas-Peucker polyline simplification (stack-safe for long strokes).
#[must_use]
pub fn rdp_simplify(pts: &[[f64; 2]], epsilon: f64) -> Vec<[f64; 2]> {
    if pts.len() <= 2 || !epsilon.is_finite() || epsilon <= 0.0 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let a = pts[start];
        let b = pts[end];
        let mut max_d = -1.0;
        let mut max_idx = start;
        for (i, &p) in pts.iter().enumerate().take(end).skip(start + 1) {
            let d = point_seg_dist(p, a, b);
            if d > max_d {
                max_d = d;
                max_idx = i;
            }
        }
        if max_d > epsilon && max_idx > start && max_idx < end {
            keep[max_idx] = true;
            stack.push((start, max_idx));
            stack.push((max_idx, end));
        }
    }
    pts.iter()
        .enumerate()
        .filter_map(|(i, &p)| if keep[i] { Some(p) } else { None })
        .collect()
}

/// Centripetal Catmull-Rom (`alpha = 0.5`) spline sampling for cusp-free freehand smoothing.
#[must_use]
pub fn centripetal_catmull_rom(pts: &[[f64; 2]], steps_per_span: usize) -> Vec<[f64; 2]> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let steps = steps_per_span.clamp(2, 16);
    let n = pts.len();
    let mut out = Vec::with_capacity((n - 1) * steps + 1);
    out.push(pts[0]);

    let lerp2 = |a: [f64; 2], b: [f64; 2], t: f64| -> [f64; 2] {
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    };

    for i in 0..(n - 1) {
        let p0 = if i == 0 {
            [2.0 * pts[0][0] - pts[1][0], 2.0 * pts[0][1] - pts[1][1]]
        } else {
            pts[i - 1]
        };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 >= n {
            [
                2.0 * pts[n - 1][0] - pts[n - 2][0],
                2.0 * pts[n - 1][1] - pts[n - 2][1],
            ]
        } else {
            pts[i + 2]
        };

        let dt01 = dist_pt(p0, p1).sqrt().max(1.0e-5);
        let dt12 = dist_pt(p1, p2).sqrt().max(1.0e-5);
        let dt23 = dist_pt(p2, p3).sqrt().max(1.0e-5);

        let t0 = 0.0;
        let t1 = t0 + dt01;
        let t2 = t1 + dt12;
        let t3 = t2 + dt23;

        for s in 1..=steps {
            if s == steps {
                out.push(p2);
                continue;
            }
            let t = t1 + (t2 - t1) * (s as f64) / (steps as f64);
            let a1 = lerp2(p0, p1, (t - t0) / (t1 - t0));
            let a2 = lerp2(p1, p2, (t - t1) / (t2 - t1));
            let a3 = lerp2(p2, p3, (t - t2) / (t3 - t2));
            let b1 = lerp2(a1, a2, (t - t0) / (t2 - t0));
            let b2 = lerp2(a2, a3, (t - t1) / (t3 - t1));
            let c = lerp2(b1, b2, (t - t1) / (t2 - t1));
            out.push(c);
        }
    }
    out
}

fn push_disc_fan(out: &mut MarkupTessellation, center: [f64; 2], radius: f64, segs: usize) {
    if radius <= EPS {
        return;
    }
    let n = segs.max(8);
    let mut prev = [center[0] + radius, center[1]];
    for i in 1..=n {
        let ang = TAU * (i as f64) / (n as f64);
        let cur = [
            center[0] + radius * ang.cos(),
            center[1] + radius * ang.sin(),
        ];
        out.push_tri(center, prev, cur);
        prev = cur;
    }
}

fn push_round_cap_ribbon(out: &mut MarkupTessellation, pts: &[[f64; 2]], width: f64) {
    let half_w = 0.5 * width.abs();
    for w in pts.windows(2) {
        let a = w[0];
        let b = w[1];
        out.push_line(a, b);
        if half_w > EPS {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            if len > EPS {
                let nx = -dy / len * half_w;
                let ny = dx / len * half_w;
                let a_l = [a[0] + nx, a[1] + ny];
                let a_r = [a[0] - nx, a[1] - ny];
                let b_l = [b[0] + nx, b[1] + ny];
                let b_r = [b[0] - nx, b[1] - ny];
                out.push_tri(a_l, a_r, b_r);
                out.push_tri(a_l, b_r, b_l);
            }
        }
    }
    if half_w > EPS {
        for &p in pts {
            push_disc_fan(out, p, half_w, 10);
        }
    }
}

fn push_bbox_move_grips(out: &mut MarkupTessellation, pts: &[[f64; 2]]) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &p in pts {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    if !min_x.is_finite() {
        return;
    }
    out.push_grip(0, [min_x, min_y], GripKind::CornerResize);
    out.push_grip(1, [max_x, min_y], GripKind::CornerResize);
    out.push_grip(2, [max_x, max_y], GripKind::CornerResize);
    out.push_grip(3, [min_x, max_y], GripKind::CornerResize);
    out.push_grip(
        4,
        [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)],
        GripKind::Move,
    );
}

fn apply_stroke_bbox_drag(params: &mut [f64], start: usize, grip_id: u32, target: [f64; 2]) {
    if params.len() <= start {
        return;
    }
    let n = (params.len() - start) / 2;
    if n == 0 {
        return;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for i in 0..n {
        let x = params[start + i * 2];
        let y = params[start + i * 2 + 1];
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    if grip_id == 4 {
        let dx = target[0] - 0.5 * (min_x + max_x);
        let dy = target[1] - 0.5 * (min_y + max_y);
        for i in 0..n {
            params[start + i * 2] += dx;
            params[start + i * 2 + 1] += dy;
        }
        return;
    }
    if grip_id > 3 {
        return;
    }
    let old_w = max_x - min_x;
    let old_h = max_y - min_y;
    let [nx0, ny0, nx1, ny1] = apply_rect_8way_drag(min_x, min_y, max_x, max_y, grip_id, target);
    let new_w = nx1 - nx0;
    let new_h = ny1 - ny0;
    for i in 0..n {
        let ux = if old_w > EPS {
            (params[start + i * 2] - min_x) / old_w
        } else {
            0.5
        };
        let uy = if old_h > EPS {
            (params[start + i * 2 + 1] - min_y) / old_h
        } else {
            0.5
        };
        params[start + i * 2] = nx0 + ux * new_w;
        params[start + i * 2 + 1] = ny0 + uy * new_h;
    }
}

fn push_engineering_stamp(
    out: &mut MarkupTessellation,
    cx: f64,
    cy: f64,
    radius: f64,
    rotation_rad: f64,
    preset: StampPreset,
) {
    let inner_r = radius * 0.86;
    push_ellipse_loop(out, cx, cy, radius, radius, 48);
    push_ellipse_loop(out, cx, cy, inner_r, inner_r, 48);

    let cos_r = rotation_rad.cos();
    let sin_r = rotation_rad.sin();
    let xform = |lx: f64, ly: f64| -> [f64; 2] {
        [cx + lx * cos_r - ly * sin_r, cy + lx * sin_r + ly * cos_r]
    };

    // Horizontal central title banner dividers clipped cleanly to the inner ring.
    let band_y = radius * 0.26;
    let chord_half_x = (inner_r * inner_r - band_y * band_y).max(0.0).sqrt();
    out.push_line(xform(-chord_half_x, band_y), xform(chord_half_x, band_y));
    out.push_line(xform(-chord_half_x, -band_y), xform(chord_half_x, -band_y));

    // Emblem at top inner arch: 5-pointed star for built-in engineering presets, diamond for custom.
    let emblem_cy = radius * 0.54;
    let emblem_center = xform(0.0, emblem_cy);
    if preset == StampPreset::Custom {
        let d = radius * 0.12;
        let top = xform(0.0, emblem_cy + d);
        let right = xform(d, emblem_cy);
        let bottom = xform(0.0, emblem_cy - d);
        let left = xform(-d, emblem_cy);
        out.push_tri(emblem_center, top, right);
        out.push_tri(emblem_center, right, bottom);
        out.push_tri(emblem_center, bottom, left);
        out.push_tri(emblem_center, left, top);
        out.push_line(top, right);
        out.push_line(right, bottom);
        out.push_line(bottom, left);
        out.push_line(left, top);
    } else {
        let outer_sr = radius * 0.15;
        let inner_sr = radius * 0.062;
        let mut star = [[0.0; 2]; 10];
        for (i, slot) in star.iter_mut().enumerate() {
            let ang = PI * 0.5 + (i as f64) * (PI / 5.0);
            let sr = if i % 2 == 0 { outer_sr } else { inner_sr };
            *slot = xform(sr * ang.cos(), emblem_cy + sr * ang.sin());
        }
        for i in 0..10 {
            let a = star[i];
            let b = star[(i + 1) % 10];
            out.push_tri(emblem_center, a, b);
            out.push_line(a, b);
        }
    }

    // Grips: 0 = center move, 1 = rotate + uniform scale, 2 = uniform scale along local +Y.
    out.push_grip(0, [cx, cy], GripKind::Move);
    out.push_grip(1, xform(radius, 0.0), GripKind::RotateScale);
    out.push_grip(2, xform(0.0, radius), GripKind::Radius);
}

fn signed_polygon_area(pts: &[[f64; 2]]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let origin = pts[0];
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let ax = a[0] - origin[0];
        let ay = a[1] - origin[1];
        let bx = b[0] - origin[0];
        let by = b[1] - origin[1];
        sum += ax * by - bx * ay;
    }
    0.5 * sum
}

fn push_rev_cloud_path(
    out: &mut MarkupTessellation,
    pts: &[[f64; 2]],
    chord_len: f64,
    closed: bool,
    leader_target: Option<[f64; 2]>,
) -> (bool, Option<[f64; 2]>) {
    let mut clean: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in pts {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        if clean.last().is_none_or(|&prev| dist_pt(prev, p) > EPS) {
            clean.push(p);
        }
    }
    if closed {
        while clean.len() > 1
            && clean
                .last()
                .is_some_and(|&last| dist_pt(clean[0], last) <= EPS)
        {
            clean.pop();
        }
        if clean.len() < 3 {
            return (false, None);
        }
    } else if clean.len() < 2 {
        return (false, None);
    }

    let mut start_idx = 0usize;
    let normal_sign = if closed {
        // Ensure CCW winding so right-hand normal (uy, -ux) always points outward.
        if signed_polygon_area(&clean) < 0.0 {
            clean.reverse();
        }
        // Canonical start index (min x, then min y) without slice::rotate codegen.
        for i in 1..clean.len() {
            let a = clean[i];
            let b = clean[start_idx];
            if a[0] < b[0] || (a[0] == b[0] && a[1] < b[1]) {
                start_idx = i;
            }
        }
        1.0
    } else {
        let area = signed_polygon_area(&clean);
        if area < -EPS {
            -1.0
        } else if area > EPS {
            1.0
        } else {
            // Nearly collinear open stroke: fall back to cumulative signed turn angle.
            let mut turn_sum = 0.0;
            for w in clean.windows(3) {
                let d1x = w[1][0] - w[0][0];
                let d1y = w[1][1] - w[0][1];
                let d2x = w[2][0] - w[1][0];
                let d2y = w[2][1] - w[1][1];
                let cross = d1x * d2y - d1y * d2x;
                let dot = d1x * d2x + d1y * d2y;
                if cross.abs() > EPS || dot.abs() > EPS {
                    turn_sum += cross.atan2(dot);
                }
            }
            if turn_sum < -EPS {
                -1.0
            } else {
                1.0
            }
        }
    };

    let target_chord = chord_len.abs().max(1.0e-4);
    let n = clean.len();
    let edge_cnt = if closed { n } else { n - 1 };
    let mut needs_resample = false;
    let mut total_len = 0.0;
    let edge_threshold = 0.75 * target_chord;
    for i in 0..edge_cnt {
        let a = clean[(start_idx + i) % n];
        let b = clean[(start_idx + i + 1) % n];
        let d = dist_pt(a, b);
        total_len += d;
        if d < edge_threshold {
            needs_resample = true;
        }
    }
    if (closed && n <= 6) || (!closed && n <= 2) {
        needs_resample = false;
    }

    let mut sampled: Vec<[f64; 2]> = Vec::new();
    let (work, offset): (&[[f64; 2]], usize) = if needs_resample && total_len > EPS {
        let (step, tail_guard, max_pts) = if closed {
            let m = ((total_len / target_chord).round() as usize).clamp(3, 512);
            (total_len / (m as f64), 0.0, m)
        } else {
            (target_chord, 0.35 * target_chord, 512)
        };
        sampled.push(clean[start_idx]);
        let mut rem = step;
        let mut traversed = 0.0;
        for i in 0..edge_cnt {
            let mut cur = clean[(start_idx + i) % n];
            let end = clean[(start_idx + i + 1) % n];
            let mut seg = dist_pt(cur, end);
            while seg >= rem
                && sampled.len() < max_pts
                && (closed || total_len - (traversed + rem) >= tail_guard)
            {
                let t = rem / seg;
                cur = [
                    cur[0] + (end[0] - cur[0]) * t,
                    cur[1] + (end[1] - cur[1]) * t,
                ];
                sampled.push(cur);
                traversed += rem;
                seg -= rem;
                rem = step;
            }
            traversed += seg;
            rem -= seg;
        }
        if !closed {
            sampled.push(clean[n - 1]);
        }
        (&sampled, 0)
    } else {
        (&clean, start_idx)
    };

    let wn = work.len();
    if (closed && wn < 3) || (!closed && wn < 2) {
        return (false, None);
    }

    let lines_before = out.lines.len();
    const BULGE: f64 = 0.45;
    const ARC_STEPS: usize = 8;
    let half_angle = 2.0 * BULGE.atan();
    let seg_count = if closed { wn } else { wn - 1 };

    for i in 0..seg_count {
        let a = work[(offset + i) % wn];
        let b = work[(offset + i + 1) % wn];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let edge_len = dx.hypot(dy);
        if edge_len <= EPS {
            continue;
        }
        let ux = dx / edge_len;
        let uy = dy / edge_len;
        let nx = uy * normal_sign;
        let ny = -ux * normal_sign;

        let lobe_count = ((edge_len / target_chord).round() as usize).clamp(1, 256);
        let c = edge_len / (lobe_count as f64);
        let half_c = 0.5 * c;
        let h = BULGE * half_c;
        let radius = (half_c * half_c + h * h) / (2.0 * h);
        let offset_in = radius - h;

        for k in 0..lobe_count {
            let t0 = (k as f64) / (lobe_count as f64);
            let t1 = ((k + 1) as f64) / (lobe_count as f64);
            let p0 = [a[0] + dx * t0, a[1] + dy * t0];
            let p1 = [a[0] + dx * t1, a[1] + dy * t1];
            let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];

            let mut prev = p0;
            for step in 1..=ARC_STEPS {
                let pt = if step == ARC_STEPS {
                    p1
                } else {
                    let frac = (step as f64) / (ARC_STEPS as f64);
                    let ang = -half_angle + frac * (2.0 * half_angle);
                    let lu = radius * ang.sin();
                    let ln = radius * ang.cos() - offset_in;
                    [mid[0] + ux * lu + nx * ln, mid[1] + uy * lu + ny * ln]
                };
                out.push_line(prev, pt);
                prev = pt;
            }
        }
    }
    if out.lines.len() == lines_before {
        return (false, None);
    }
    let attach = leader_target.map(|t| closest_point_on_polygon_perimeter(work, t));
    (true, attach)
}

/// Tessellates an open or closed revision cloud draft path into `out.lines`
/// (`[x0, y0, x1, y1, ...]`), normalizing both CW and CCW paths to bulge outward.
pub fn tessellate_rev_cloud_draft(
    chord_len: f64,
    pts: &[[f64; 2]],
    closed: bool,
    out: &mut MarkupTessellation,
) -> bool {
    out.clear();
    if !chord_len.is_finite() || pts.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
        return false;
    }
    if (closed && pts.len() < 3) || (!closed && pts.len() < 2) {
        return false;
    }
    push_rev_cloud_path(out, pts, chord_len, closed, None).0
}

fn closest_points_seg_seg(
    p0: [f64; 2],
    p1: [f64; 2],
    q0: [f64; 2],
    q1: [f64; 2],
) -> ([f64; 2], [f64; 2], f64) {
    let d1 = [p1[0] - p0[0], p1[1] - p0[1]];
    let d2 = [q1[0] - q0[0], q1[1] - q0[1]];
    let r = [p0[0] - q0[0], p0[1] - q0[1]];
    let a = d1[0] * d1[0] + d1[1] * d1[1];
    let e = d2[0] * d2[0] + d2[1] * d2[1];
    let f = d2[0] * r[0] + d2[1] * r[1];

    let (s, t) = if a <= EPS * EPS && e <= EPS * EPS {
        (0.0, 0.0)
    } else if a <= EPS * EPS {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1[0] * r[0] + d1[1] * r[1];
        if e <= EPS * EPS {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1[0] * d2[0] + d1[1] * d2[1];
            let denom = a * e - b * b;
            let mut s_val = if denom.abs() > EPS * EPS * a * e {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                // Parallel segments: project midpoint of Q onto P and clamp to overlap interval,
                // biasing toward midpoint s = 0.5 of P (text box edge center) for crisp centered leaders.
                let s_q0 = ((q0[0] - p0[0]) * d1[0] + (q0[1] - p0[1]) * d1[1]) / a;
                let s_q1 = ((q1[0] - p0[0]) * d1[0] + (q1[1] - p0[1]) * d1[1]) / a;
                let lo = s_q0.min(s_q1).clamp(0.0, 1.0);
                let hi = s_q0.max(s_q1).clamp(0.0, 1.0);
                0.5_f64.max(lo).min(hi)
            };
            let mut t_val = (b * s_val + f) / e;
            if t_val < 0.0 {
                t_val = 0.0;
                s_val = (-c / a).clamp(0.0, 1.0);
            } else if t_val > 1.0 {
                t_val = 1.0;
                s_val = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s_val, t_val)
        }
    };

    let cp = [p0[0] + d1[0] * s, p0[1] + d1[1] * s];
    let cq = [q0[0] + d2[0] * t, q0[1] + d2[1] * t];
    (cp, cq, dist_pt(cp, cq))
}

fn closest_box_edge_to_lines(
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    lines: &[f64],
) -> Option<([f64; 2], [f64; 2], f64)> {
    if lines.len() < 4 {
        return None;
    }
    let edges = [
        ([min_x, min_y], [max_x, min_y]), // bottom
        ([max_x, min_y], [max_x, max_y]), // right
        ([max_x, max_y], [min_x, max_y]), // top
        ([min_x, max_y], [min_x, min_y]), // left
    ];
    let tb_center = [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)];
    let mut best: Option<([f64; 2], [f64; 2], f64, f64)> = None;
    for &(e0, e1) in &edges {
        for seg in lines.as_chunks::<4>().0 {
            let q0 = [seg[0], seg[1]];
            let q1 = [seg[2], seg[3]];
            let (cp, cq, d) = closest_points_seg_seg(e0, e1, q0, q1);
            let tie_d = dist_pt(cp, tb_center);
            let replace = match best {
                None => true,
                Some((_, _, bd, btie)) => {
                    d + 1.0e-6 < bd || ((d - bd).abs() <= 1.0e-6 && tie_d < btie)
                }
            };
            if replace {
                best = Some((cp, cq, d, tie_d));
            }
        }
    }
    best.map(|(cp, cq, d, _)| (cp, cq, d))
}

fn closest_point_on_polygon_perimeter(pts: &[[f64; 2]], target: [f64; 2]) -> [f64; 2] {
    if pts.is_empty() {
        return target;
    }
    let mut best_pt = pts[0];
    let mut best_d = f64::INFINITY;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len2 = dx * dx + dy * dy;
        let t = if len2 <= EPS * EPS {
            0.0
        } else {
            (((target[0] - a[0]) * dx + (target[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        };
        let proj = [a[0] + t * dx, a[1] + t * dy];
        let d = dist_pt(target, proj);
        if d < best_d {
            best_d = d;
            best_pt = proj;
        }
    }
    best_pt
}

fn push_ellipse_loop(
    out: &mut MarkupTessellation,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    segs: usize,
) {
    let n = segs.max(16);
    let mut prev = [cx + rx, cy];
    for i in 1..=n {
        let theta = TAU * (i as f64) / (n as f64);
        let cur = [cx + rx * theta.cos(), cy + ry * theta.sin()];
        out.push_line(prev, cur);
        prev = cur;
    }
}

fn push_vertex_grips_with_move(out: &mut MarkupTessellation, pts: &[[f64; 2]]) {
    let mut sx = 0.0;
    let mut sy = 0.0;
    for (i, &p) in pts.iter().enumerate() {
        out.push_grip(i as u32, p, GripKind::Vertex);
        sx += p[0];
        sy += p[1];
    }
    if !pts.is_empty() {
        let inv = 1.0 / (pts.len() as f64);
        out.push_grip(pts.len() as u32, [sx * inv, sy * inv], GripKind::Move);
    }
}

fn read_points_from(params: &[f64], start: usize) -> Vec<[f64; 2]> {
    if params.len() <= start {
        return Vec::new();
    }
    let slice = &params[start..];
    let n = slice.len() / 2;
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        pts.push([slice[i * 2], slice[i * 2 + 1]]);
    }
    pts
}

fn apply_poly_vertex_drag(params: &mut [f64], start: usize, grip_id: u32, target: [f64; 2]) {
    if params.len() <= start {
        return;
    }
    let n = (params.len() - start) / 2;
    let gid = grip_id as usize;
    if gid < n {
        params[start + gid * 2] = target[0];
        params[start + gid * 2 + 1] = target[1];
    } else if gid == n && n > 0 {
        let mut sx = 0.0;
        let mut sy = 0.0;
        for i in 0..n {
            sx += params[start + i * 2];
            sy += params[start + i * 2 + 1];
        }
        let dx = target[0] - sx / (n as f64);
        let dy = target[1] - sy / (n as f64);
        for i in 0..n {
            params[start + i * 2] += dx;
            params[start + i * 2 + 1] += dy;
        }
    }
}

/// Tessellates a parametric markup into `out` (`lines`, `fills`, `grips`).
pub fn tessellate_markup(kind: MarkupKind, params: &[f64], out: &mut MarkupTessellation) -> bool {
    let _ = (PI, TAU);
    out.clear();
    if !all_finite(params) {
        return false;
    }
    match kind {
        MarkupKind::Text => {
            if params.len() < 5 {
                return false;
            }
            let (x0, y0, x1, y1) = (params[0], params[1], params[2], params[3]);
            let bordered = params[4] != 0.0;
            let min_x = x0.min(x1);
            let max_x = x0.max(x1);
            let min_y = y0.min(y1);
            let max_y = y0.max(y1);
            if bordered {
                push_rect_edges(out, min_x, min_y, max_x, max_y);
                let bl = [min_x, min_y];
                let br = [max_x, min_y];
                let tr = [max_x, max_y];
                let tl = [min_x, max_y];
                out.push_tri(bl, br, tr);
                out.push_tri(bl, tr, tl);
            }
            out.push_grip(0, [x0, y0], GripKind::CornerResize);
            out.push_grip(1, [x1, y1], GripKind::CornerResize);
            out.push_grip(2, [0.5 * (x0 + x1), 0.5 * (y0 + y1)], GripKind::Move);
            true
        }
        MarkupKind::LeaderArrow => {
            if params.len() < 6 {
                return false;
            }
            let arrow_size = params[0].abs();
            let shoulder_len = params[1].abs();
            let pts = read_points_from(params, 2);
            if pts.len() < 2 {
                return false;
            }
            for w in pts.windows(2) {
                out.push_line(w[0], w[1]);
            }
            push_arrowhead(out, pts[0], pts[1], arrow_size);
            let last = pts[pts.len() - 1];
            let prev = pts[pts.len() - 2];
            let dir_x = if last[0] >= prev[0] { 1.0 } else { -1.0 };
            if shoulder_len > EPS {
                out.push_line(last, [last[0] + dir_x * shoulder_len, last[1]]);
            }
            push_vertex_grips_with_move(out, &pts);
            true
        }
        MarkupKind::LeaderOrtho => {
            if params.len() < 6 {
                return false;
            }
            let arrow_size = params[0].abs();
            let shoulder_len = params[1].abs();
            let p0 = [params[2], params[3]];
            let p1 = [params[4], params[5]];
            let dx = p1[0] - p0[0];
            let dy = p1[1] - p0[1];
            if dx.abs() > EPS && dy.abs() > EPS {
                // Vertical stem (90 deg) -> Horizontal landing (0 deg)
                let elbow = [p0[0], p1[1]];
                out.push_line(p0, elbow);
                out.push_line(elbow, p1);
                push_arrowhead(out, p0, elbow, arrow_size);
            } else if dx.abs() > EPS || dy.abs() > EPS {
                out.push_line(p0, p1);
                push_arrowhead(out, p0, p1, arrow_size);
            }
            let dir_x = if p1[0] >= p0[0] { 1.0 } else { -1.0 };
            if shoulder_len > EPS {
                out.push_line(p1, [p1[0] + dir_x * shoulder_len, p1[1]]);
            }
            push_vertex_grips_with_move(out, &[p0, p1]);
            true
        }
        MarkupKind::RevCloudRect => {
            if params.len() < 5 {
                return false;
            }
            let chord_len = params[0].abs();
            let min_x = params[1].min(params[3]);
            let min_y = params[2].min(params[4]);
            let max_x = params[1].max(params[3]);
            let max_y = params[2].max(params[4]);
            if (max_x - min_x) <= EPS || (max_y - min_y) <= EPS {
                return false;
            }
            let corners = [
                [min_x, min_y],
                [max_x, min_y],
                [max_x, max_y],
                [min_x, max_y],
            ];
            if !push_rev_cloud_path(out, &corners, chord_len, true, None).0 {
                out.clear();
                return false;
            }
            push_rect_grips_8way(out, min_x, min_y, max_x, max_y);
            true
        }
        MarkupKind::RevCloudPoly => {
            if params.len() < 5 {
                return false;
            }
            let closed = params[0] >= 0.0;
            let chord_len = params[0].abs();
            let pts = read_points_from(params, 1);
            if (closed && pts.len() < 3) || (!closed && pts.len() < 2) {
                return false;
            }
            if !push_rev_cloud_path(out, &pts, chord_len, closed, None).0 {
                out.clear();
                return false;
            }
            if pts.len() <= 12 {
                push_vertex_grips_with_move(out, &pts);
            } else {
                push_bbox_move_grips(out, &pts);
            }
            true
        }
        MarkupKind::RevCloudLeader => {
            // Extended v2 even-length layout (>= 12):
            // [chord_len, arrow_size, shape_code, border_code, tb_x0, tb_y0, tb_x1, tb_y1, ...region]
            // shape_code: 1=rect-cloud, 2=freehand-cloud(closed), 3=freehand-cloud(open), 4=rect, 5=ellipse, 6=circle
            if params.len() >= 12 && params.len().is_multiple_of(2) {
                let chord_len = params[0].abs();
                let arrow_size = params[1].abs();
                let shape_code = params[2].round() as i32;
                let tb_min_x = params[4].min(params[6]);
                let tb_min_y = params[5].min(params[7]);
                let tb_max_x = params[4].max(params[6]);
                let tb_max_y = params[5].max(params[7]);
                let tb_cx = 0.5 * (tb_min_x + tb_max_x);
                let tb_cy = 0.5 * (tb_min_y + tb_max_y);

                let region_ok = match shape_code {
                    1 | 4 => {
                        if params.len() < 12 {
                            false
                        } else {
                            let min_x = params[8].min(params[10]);
                            let min_y = params[9].min(params[11]);
                            let max_x = params[8].max(params[10]);
                            let max_y = params[9].max(params[11]);
                            if (max_x - min_x) <= EPS || (max_y - min_y) <= EPS {
                                false
                            } else if shape_code == 1 {
                                let corners = [
                                    [min_x, min_y],
                                    [max_x, min_y],
                                    [max_x, max_y],
                                    [min_x, max_y],
                                ];
                                push_rev_cloud_path(out, &corners, chord_len, true, None).0
                            } else {
                                push_rect_edges(out, min_x, min_y, max_x, max_y);
                                true
                            }
                        }
                    }
                    2 | 3 => {
                        let closed = shape_code == 2;
                        let pts = read_points_from(params, 8);
                        if (closed && pts.len() < 3) || (!closed && pts.len() < 2) {
                            false
                        } else {
                            push_rev_cloud_path(out, &pts, chord_len, closed, None).0
                        }
                    }
                    5 | 6 => {
                        if params.len() < 12 {
                            false
                        } else {
                            let cx = params[8];
                            let cy = params[9];
                            let rx = params[10].abs();
                            let ry = if shape_code == 6 {
                                rx
                            } else {
                                params[11].abs()
                            };
                            if rx <= EPS || ry <= EPS {
                                false
                            } else {
                                push_ellipse_loop(out, cx, cy, rx, ry, 48);
                                true
                            }
                        }
                    }
                    _ => false,
                };
                if !region_ok {
                    out.clear();
                    return false;
                }

                // Single-segment straight arrow leader from nearest point on the 4 edges of the
                // text box rectangle to the nearest point on the rendered region boundary curve.
                if let Some((p_box, p_region, d)) =
                    closest_box_edge_to_lines(tb_min_x, tb_min_y, tb_max_x, tb_max_y, &out.lines)
                {
                    if d > EPS {
                        out.push_line(p_box, p_region);
                        push_arrowhead(out, p_region, p_box, arrow_size);
                    }
                }

                // Grips by shape_code; last grip is always text box center Move/Vertex handle.
                match shape_code {
                    1 | 4 => {
                        let min_x = params[8].min(params[10]);
                        let min_y = params[9].min(params[11]);
                        let max_x = params[8].max(params[10]);
                        let max_y = params[9].max(params[11]);
                        out.push_grip(0, [min_x, min_y], GripKind::CornerResize);
                        out.push_grip(1, [max_x, min_y], GripKind::CornerResize);
                        out.push_grip(2, [max_x, max_y], GripKind::CornerResize);
                        out.push_grip(3, [min_x, max_y], GripKind::CornerResize);
                        out.push_grip(
                            4,
                            [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)],
                            GripKind::Move,
                        );
                        out.push_grip(5, [tb_cx, tb_cy], GripKind::Vertex);
                    }
                    5 | 6 => {
                        let cx = params[8];
                        let cy = params[9];
                        let rx = params[10].abs();
                        let ry = if shape_code == 6 {
                            rx
                        } else {
                            params[11].abs()
                        };
                        out.push_grip(0, [cx, cy], GripKind::Move);
                        out.push_grip(1, [cx + rx, cy], GripKind::Radius);
                        out.push_grip(2, [cx, cy + ry], GripKind::Radius);
                        out.push_grip(3, [cx - rx, cy], GripKind::Radius);
                        out.push_grip(4, [cx, cy - ry], GripKind::Radius);
                        out.push_grip(5, [tb_cx, tb_cy], GripKind::Vertex);
                    }
                    _ => {
                        let pts = read_points_from(params, 8);
                        if pts.len() <= 12 {
                            push_vertex_grips_with_move(out, &pts);
                            out.push_grip((pts.len() + 1) as u32, [tb_cx, tb_cy], GripKind::Vertex);
                        } else {
                            push_bbox_move_grips(out, &pts);
                            out.push_grip(5, [tb_cx, tb_cy], GripKind::Vertex);
                        }
                    }
                }
                return true;
            }

            let is_rect = params.len() == 9;
            let is_poly = params.len() >= 11 && (params.len() - 5).is_multiple_of(2);
            if !is_rect && !is_poly {
                return false;
            }
            let chord_len = params[0].abs();
            let arrow_size = params[1].abs();
            let shoulder_len = params[2].abs();
            let (land, cloud_pts) = if is_rect {
                let min_x = params[3].min(params[5]);
                let min_y = params[4].min(params[6]);
                let max_x = params[3].max(params[5]);
                let max_y = params[4].max(params[6]);
                if (max_x - min_x) <= EPS || (max_y - min_y) <= EPS {
                    return false;
                }
                (
                    [params[7], params[8]],
                    vec![
                        [min_x, min_y],
                        [max_x, min_y],
                        [max_x, max_y],
                        [min_x, max_y],
                    ],
                )
            } else {
                ([params[3], params[4]], read_points_from(params, 5))
            };
            let (emitted, Some(attach)) =
                push_rev_cloud_path(out, &cloud_pts, chord_len, true, Some(land))
            else {
                out.clear();
                return false;
            };
            if !emitted {
                out.clear();
                return false;
            }
            out.push_line(attach, land);
            push_arrowhead(out, attach, land, arrow_size);
            let inv_n = 1.0 / (cloud_pts.len() as f64);
            let cx = cloud_pts.iter().map(|p| p[0]).sum::<f64>() * inv_n;
            let cy = cloud_pts.iter().map(|p| p[1]).sum::<f64>() * inv_n;
            let dir_x = if land[0] >= cx { 1.0 } else { -1.0 };
            if shoulder_len > EPS {
                out.push_line(land, [land[0] + dir_x * shoulder_len, land[1]]);
            }
            if is_rect {
                for (i, &c) in cloud_pts.iter().enumerate() {
                    out.push_grip(i as u32, c, GripKind::CornerResize);
                }
                out.push_grip(4, [cx, cy], GripKind::Move);
                out.push_grip(5, land, GripKind::Vertex);
            } else {
                push_vertex_grips_with_move(out, &cloud_pts);
                out.push_grip((cloud_pts.len() + 1) as u32, land, GripKind::Vertex);
            }
            true
        }
        MarkupKind::Line => {
            if params.len() < 4 {
                return false;
            }
            let p0 = [params[0], params[1]];
            let p1 = [params[2], params[3]];
            out.push_line(p0, p1);
            out.push_grip(0, p0, GripKind::Vertex);
            out.push_grip(1, p1, GripKind::Vertex);
            out.push_grip(
                2,
                [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])],
                GripKind::Move,
            );
            true
        }
        MarkupKind::Arrow => {
            if params.len() < 5 {
                return false;
            }
            let arrow_size = params[0].abs();
            let p0 = [params[1], params[2]];
            let p1 = [params[3], params[4]];
            out.push_line(p0, p1);
            push_arrowhead(out, p1, p0, arrow_size);
            out.push_grip(0, p0, GripKind::Vertex);
            out.push_grip(1, p1, GripKind::Vertex);
            out.push_grip(
                2,
                [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])],
                GripKind::Move,
            );
            true
        }
        MarkupKind::Polyline => {
            let pts = read_points_from(params, 0);
            if pts.len() < 2 {
                return false;
            }
            for w in pts.windows(2) {
                out.push_line(w[0], w[1]);
            }
            push_vertex_grips_with_move(out, &pts);
            true
        }
        MarkupKind::Rect => {
            if params.len() < 4 {
                return false;
            }
            let min_x = params[0].min(params[2]);
            let min_y = params[1].min(params[3]);
            let max_x = params[0].max(params[2]);
            let max_y = params[1].max(params[3]);
            push_rect_edges(out, min_x, min_y, max_x, max_y);
            push_rect_grips_8way(out, min_x, min_y, max_x, max_y);
            true
        }
        MarkupKind::Circle => {
            if params.len() < 3 {
                return false;
            }
            let cx = params[0];
            let cy = params[1];
            let r = params[2].abs();
            if r <= EPS {
                return false;
            }
            push_ellipse_loop(out, cx, cy, r, r, 48);
            out.push_grip(0, [cx, cy], GripKind::Move);
            out.push_grip(1, [cx + r, cy], GripKind::Radius);
            out.push_grip(2, [cx, cy + r], GripKind::Radius);
            out.push_grip(3, [cx - r, cy], GripKind::Radius);
            out.push_grip(4, [cx, cy - r], GripKind::Radius);
            true
        }
        MarkupKind::Ellipse => {
            if params.len() < 4 {
                return false;
            }
            let cx = params[0];
            let cy = params[1];
            let rx = params[2].abs();
            let ry = params[3].abs();
            if rx <= EPS || ry <= EPS {
                return false;
            }
            push_ellipse_loop(out, cx, cy, rx, ry, 48);
            out.push_grip(0, [cx, cy], GripKind::Move);
            out.push_grip(1, [cx + rx, cy], GripKind::Radius);
            out.push_grip(2, [cx, cy + ry], GripKind::Radius);
            out.push_grip(3, [cx - rx, cy], GripKind::Radius);
            out.push_grip(4, [cx, cy - ry], GripKind::Radius);
            true
        }
        MarkupKind::Polygon => {
            let pts = read_points_from(params, 0);
            if pts.len() < 3 {
                return false;
            }
            for i in 0..pts.len() {
                out.push_line(pts[i], pts[(i + 1) % pts.len()]);
            }
            push_vertex_grips_with_move(out, &pts);
            true
        }
        MarkupKind::Highlighter => {
            if params.len() < 5 {
                return false;
            }
            let width = params[0].abs();
            let pts = read_points_from(params, 1);
            if pts.len() < 2 {
                return false;
            }
            push_round_cap_ribbon(out, &pts, width);
            if pts.len() <= 10 {
                push_vertex_grips_with_move(out, &pts);
            } else {
                push_bbox_move_grips(out, &pts);
            }
            true
        }
        MarkupKind::Freehand => {
            if params.len() < 5 {
                return false;
            }
            let rdp_eps = params[0].max(0.0);
            let raw_pts = read_points_from(params, 1);
            if raw_pts.len() < 2 {
                return false;
            }
            let simplified = rdp_simplify(&raw_pts, rdp_eps);
            let smooth = centripetal_catmull_rom(&simplified, 5);
            for w in smooth.windows(2) {
                out.push_line(w[0], w[1]);
            }
            push_bbox_move_grips(out, &raw_pts);
            true
        }
        MarkupKind::Stamp => {
            if params.len() < 5 {
                return false;
            }
            let cx = params[0];
            let cy = params[1];
            let radius = params[2].abs();
            let rotation_rad = params[3];
            let preset = StampPreset::from_u8(params[4].round().clamp(0.0, 255.0) as u8);
            if radius <= EPS {
                return false;
            }
            push_engineering_stamp(out, cx, cy, radius, rotation_rad, preset);
            true
        }
        MarkupKind::PhotoPin => {
            if params.len() < 3 {
                return false;
            }
            let ax = params[0];
            let ay = params[1];
            let r = params[2].abs().max(1.0e-4);
            let tip = [ax, ay];
            let head = [ax, ay + 1.8 * r];
            // Exact tangent angle from tip (0,0) to head circle centered at (0, 1.8r) of radius r:
            // sin(theta) = -r / (1.8r) = -1 / 1.8.
            let theta_right = (-1.0_f64 / 1.8).asin();
            let theta_left = PI - theta_right;
            const DOME_SEGS: usize = 24;
            let q_right = [
                head[0] + r * theta_right.cos(),
                head[1] + r * theta_right.sin(),
            ];
            let q_left = [
                head[0] + r * theta_left.cos(),
                head[1] + r * theta_left.sin(),
            ];
            let mut prev = q_right;
            for i in 1..=DOME_SEGS {
                let frac = (i as f64) / (DOME_SEGS as f64);
                let ang = theta_right + frac * (theta_left - theta_right);
                let cur = [head[0] + r * ang.cos(), head[1] + r * ang.sin()];
                out.push_line(prev, cur);
                prev = cur;
            }
            out.push_line(q_left, tip);
            out.push_line(tip, q_right);
            // Inner camera lens circle + small center focus dot.
            push_ellipse_loop(out, head[0], head[1], 0.42 * r, 0.42 * r, 16);
            let dot_r = 0.16 * r;
            const DOT_SEGS: usize = 10;
            for i in 0..DOT_SEGS {
                let a0 = TAU * (i as f64) / (DOT_SEGS as f64);
                let a1 = TAU * ((i + 1) as f64) / (DOT_SEGS as f64);
                out.push_tri(
                    head,
                    [head[0] + dot_r * a0.cos(), head[1] + dot_r * a0.sin()],
                    [head[0] + dot_r * a1.cos(), head[1] + dot_r * a1.sin()],
                );
            }
            out.push_grip(0, tip, GripKind::Move);
            true
        }
    }
}

/// Hit-tests a markup's grips first (priority), then its tessellated line/fill geometry.
#[must_use]
pub fn hit_test_markup(
    kind: MarkupKind,
    params: &[f64],
    point: [f64; 2],
    tol: f64,
) -> Option<MarkupHit> {
    if !point[0].is_finite() || !point[1].is_finite() || !tol.is_finite() || tol < 0.0 {
        return None;
    }
    let mut tess = MarkupTessellation::default();
    if !tessellate_markup(kind, params, &mut tess) {
        return None;
    }

    // 1. Check grips with priority (closest grip within tolerance wins).
    let mut best_grip: Option<(u32, f64)> = None;
    for chunk in tess.grips.as_chunks::<4>().0 {
        let d = dist_pt(point, [chunk[0], chunk[1]]);
        if d <= tol {
            let gid = chunk[2] as u32;
            if best_grip.is_none_or(|(_, bd)| d < bd) {
                best_grip = Some((gid, d));
            }
        }
    }
    if let Some((grip_id, dist)) = best_grip {
        return Some(MarkupHit::Grip { grip_id, dist });
    }

    // 2. Check text box interior even when unbordered so users can click text body easily.
    if kind == MarkupKind::Text && params.len() >= 5 {
        let min_x = params[0].min(params[2]) - tol;
        let max_x = params[0].max(params[2]) + tol;
        let min_y = params[1].min(params[3]) - tol;
        let max_y = params[1].max(params[3]) + tol;
        if point[0] >= min_x && point[0] <= max_x && point[1] >= min_y && point[1] <= max_y {
            let dx = if point[0] < params[0].min(params[2]) {
                params[0].min(params[2]) - point[0]
            } else if point[0] > params[0].max(params[2]) {
                point[0] - params[0].max(params[2])
            } else {
                0.0
            };
            let dy = if point[1] < params[1].min(params[3]) {
                params[1].min(params[3]) - point[1]
            } else if point[1] > params[1].max(params[3]) {
                point[1] - params[1].max(params[3])
            } else {
                0.0
            };
            return Some(MarkupHit::Body { dist: dx.hypot(dy) });
        }
    }

    // 2a. Check v2 RevCloudLeader text box interior so users can click the review text box directly.
    if kind == MarkupKind::RevCloudLeader && params.len() >= 12 && params.len().is_multiple_of(2) {
        let bx0 = params[4].min(params[6]);
        let bx1 = params[4].max(params[6]);
        let by0 = params[5].min(params[7]);
        let by1 = params[5].max(params[7]);
        if (bx1 - bx0) > EPS
            && (by1 - by0) > EPS
            && point[0] >= bx0 - tol
            && point[0] <= bx1 + tol
            && point[1] >= by0 - tol
            && point[1] <= by1 + tol
        {
            let dx = if point[0] < bx0 {
                bx0 - point[0]
            } else if point[0] > bx1 {
                point[0] - bx1
            } else {
                0.0
            };
            let dy = if point[1] < by0 {
                by0 - point[1]
            } else if point[1] > by1 {
                point[1] - by1
            } else {
                0.0
            };
            return Some(MarkupHit::Body { dist: dx.hypot(dy) });
        }
    }

    // 2b. Check photo-pin teardrop interior (circular head + lower pointer cone).
    if kind == MarkupKind::PhotoPin && params.len() >= 3 {
        let ax = params[0];
        let ay = params[1];
        let r = params[2].abs().max(1.0e-4);
        let tip = [ax, ay];
        let head = [ax, ay + 1.8 * r];
        let d_head = dist_pt(point, head);
        if d_head <= r + tol {
            return Some(MarkupHit::Body {
                dist: (d_head - r).max(0.0),
            });
        }
        let theta_right = (-1.0_f64 / 1.8).asin();
        let theta_left = PI - theta_right;
        let q_right = [
            head[0] + r * theta_right.cos(),
            head[1] + r * theta_right.sin(),
        ];
        let q_left = [
            head[0] + r * theta_left.cos(),
            head[1] + r * theta_left.sin(),
        ];
        if point_in_tri(point, q_left, tip, q_right) {
            return Some(MarkupHit::Body { dist: 0.0 });
        }
    }

    // 3. Check filled triangles (dist == 0 if strictly inside).
    for tri in tess.fills.as_chunks::<6>().0 {
        let a = [tri[0], tri[1]];
        let b = [tri[2], tri[3]];
        let c = [tri[4], tri[5]];
        if point_in_tri(point, a, b, c) {
            return Some(MarkupHit::Body { dist: 0.0 });
        }
    }

    // 4. Check line segments (closest segment within tol).
    let mut best_body: Option<f64> = None;
    for seg in tess.lines.as_chunks::<4>().0 {
        let d = point_seg_dist(point, [seg[0], seg[1]], [seg[2], seg[3]]);
        if d <= tol && best_body.is_none_or(|bd| d < bd) {
            best_body = Some(d);
        }
    }
    best_body.map(|dist| MarkupHit::Body { dist })
}

/// Applies a blue Grip handle drag to `params` and returns the updated parameter vector.
#[must_use]
pub fn apply_grip_drag(
    kind: MarkupKind,
    params: &[f64],
    grip_id: u32,
    target: [f64; 2],
) -> Vec<f64> {
    if !all_finite(params) || !target[0].is_finite() || !target[1].is_finite() {
        return params.to_vec();
    }
    let mut out = params.to_vec();
    match kind {
        MarkupKind::Text if out.len() >= 5 => match grip_id {
            0 => {
                out[0] = target[0];
                out[1] = target[1];
            }
            1 => {
                out[2] = target[0];
                out[3] = target[1];
            }
            2 => {
                let dx = target[0] - 0.5 * (out[0] + out[2]);
                let dy = target[1] - 0.5 * (out[1] + out[3]);
                out[0] += dx;
                out[1] += dy;
                out[2] += dx;
                out[3] += dy;
            }
            _ => {}
        },
        MarkupKind::Line if out.len() >= 4 => match grip_id {
            0 => {
                out[0] = target[0];
                out[1] = target[1];
            }
            1 => {
                out[2] = target[0];
                out[3] = target[1];
            }
            2 => {
                let dx = target[0] - 0.5 * (out[0] + out[2]);
                let dy = target[1] - 0.5 * (out[1] + out[3]);
                out[0] += dx;
                out[1] += dy;
                out[2] += dx;
                out[3] += dy;
            }
            _ => {}
        },
        MarkupKind::Arrow if out.len() >= 5 => match grip_id {
            0 => {
                out[1] = target[0];
                out[2] = target[1];
            }
            1 => {
                out[3] = target[0];
                out[4] = target[1];
            }
            2 => {
                let dx = target[0] - 0.5 * (out[1] + out[3]);
                let dy = target[1] - 0.5 * (out[2] + out[4]);
                out[1] += dx;
                out[2] += dy;
                out[3] += dx;
                out[4] += dy;
            }
            _ => {}
        },
        MarkupKind::LeaderArrow | MarkupKind::LeaderOrtho if out.len() >= 6 => {
            apply_poly_vertex_drag(&mut out, 2, grip_id, target);
        }
        MarkupKind::RevCloudRect if out.len() >= 5 => {
            let min_x = out[1].min(out[3]);
            let min_y = out[2].min(out[4]);
            let max_x = out[1].max(out[3]);
            let max_y = out[2].max(out[4]);
            let r = apply_rect_8way_drag(min_x, min_y, max_x, max_y, grip_id, target);
            out[1] = r[0];
            out[2] = r[1];
            out[3] = r[2];
            out[4] = r[3];
        }
        MarkupKind::RevCloudPoly if out.len() >= 5 => {
            let n = (out.len() - 1) / 2;
            if n <= 12 {
                apply_poly_vertex_drag(&mut out, 1, grip_id, target);
            } else {
                apply_stroke_bbox_drag(&mut out, 1, grip_id, target);
            }
        }
        MarkupKind::RevCloudLeader if out.len() >= 12 && out.len().is_multiple_of(2) => {
            let shape_code = out[2].round() as i32;
            let shift_tb = |buf: &mut [f64], dx: f64, dy: f64| {
                buf[4] += dx;
                buf[5] += dy;
                buf[6] += dx;
                buf[7] += dy;
            };
            let move_tb_center = |buf: &mut [f64], tgt: [f64; 2]| {
                let dx = tgt[0] - 0.5 * (buf[4] + buf[6]);
                let dy = tgt[1] - 0.5 * (buf[5] + buf[7]);
                shift_tb(buf, dx, dy);
            };
            match shape_code {
                1 | 4 => {
                    let min_x = out[8].min(out[10]);
                    let min_y = out[9].min(out[11]);
                    let max_x = out[8].max(out[10]);
                    let max_y = out[9].max(out[11]);
                    match grip_id {
                        0..=3 => {
                            let r =
                                apply_rect_8way_drag(min_x, min_y, max_x, max_y, grip_id, target);
                            out[8] = r[0];
                            out[9] = r[1];
                            out[10] = r[2];
                            out[11] = r[3];
                        }
                        4 => {
                            let dx = target[0] - 0.5 * (min_x + max_x);
                            let dy = target[1] - 0.5 * (min_y + max_y);
                            out[8] += dx;
                            out[9] += dy;
                            out[10] += dx;
                            out[11] += dy;
                            shift_tb(&mut out, dx, dy);
                        }
                        5 => move_tb_center(&mut out, target),
                        _ => {}
                    }
                }
                5 | 6 => match grip_id {
                    0 => {
                        let dx = target[0] - out[8];
                        let dy = target[1] - out[9];
                        out[8] = target[0];
                        out[9] = target[1];
                        shift_tb(&mut out, dx, dy);
                    }
                    1 | 3 => {
                        let r = if shape_code == 6 {
                            dist_pt([out[8], out[9]], target).max(1.0e-6)
                        } else {
                            (target[0] - out[8]).abs().max(1.0e-6)
                        };
                        out[10] = r;
                        if shape_code == 6 {
                            out[11] = r;
                        }
                    }
                    2 | 4 => {
                        let r = if shape_code == 6 {
                            dist_pt([out[8], out[9]], target).max(1.0e-6)
                        } else {
                            (target[1] - out[9]).abs().max(1.0e-6)
                        };
                        if shape_code == 6 {
                            out[10] = r;
                        }
                        out[11] = r;
                    }
                    5 => move_tb_center(&mut out, target),
                    _ => {}
                },
                2 | 3 => {
                    let n = (out.len() - 8) / 2;
                    let gid = grip_id as usize;
                    if n <= 12 {
                        if gid < n {
                            out[8 + gid * 2] = target[0];
                            out[8 + gid * 2 + 1] = target[1];
                        } else if gid == n && n > 0 {
                            let mut sx = 0.0;
                            let mut sy = 0.0;
                            for i in 0..n {
                                sx += out[8 + i * 2];
                                sy += out[8 + i * 2 + 1];
                            }
                            let dx = target[0] - sx / (n as f64);
                            let dy = target[1] - sy / (n as f64);
                            for i in 0..n {
                                out[8 + i * 2] += dx;
                                out[8 + i * 2 + 1] += dy;
                            }
                            shift_tb(&mut out, dx, dy);
                        } else if gid == n + 1 {
                            move_tb_center(&mut out, target);
                        }
                    } else if gid == 5 {
                        move_tb_center(&mut out, target);
                    } else if gid == 4 && n > 0 {
                        let mut min_x = f64::INFINITY;
                        let mut min_y = f64::INFINITY;
                        let mut max_x = f64::NEG_INFINITY;
                        let mut max_y = f64::NEG_INFINITY;
                        for i in 0..n {
                            min_x = min_x.min(out[8 + i * 2]);
                            min_y = min_y.min(out[8 + i * 2 + 1]);
                            max_x = max_x.max(out[8 + i * 2]);
                            max_y = max_y.max(out[8 + i * 2 + 1]);
                        }
                        let dx = target[0] - 0.5 * (min_x + max_x);
                        let dy = target[1] - 0.5 * (min_y + max_y);
                        for i in 0..n {
                            out[8 + i * 2] += dx;
                            out[8 + i * 2 + 1] += dy;
                        }
                        shift_tb(&mut out, dx, dy);
                    } else {
                        apply_stroke_bbox_drag(&mut out, 8, grip_id, target);
                    }
                }
                _ => {}
            }
        }
        MarkupKind::RevCloudLeader if out.len() == 9 => {
            let min_x = out[3].min(out[5]);
            let min_y = out[4].min(out[6]);
            let max_x = out[3].max(out[5]);
            let max_y = out[4].max(out[6]);
            match grip_id {
                0..=3 => {
                    let r = apply_rect_8way_drag(min_x, min_y, max_x, max_y, grip_id, target);
                    out[3] = r[0];
                    out[4] = r[1];
                    out[5] = r[2];
                    out[6] = r[3];
                }
                4 => {
                    let dx = target[0] - 0.5 * (min_x + max_x);
                    let dy = target[1] - 0.5 * (min_y + max_y);
                    out[3] += dx;
                    out[4] += dy;
                    out[5] += dx;
                    out[6] += dy;
                    out[7] += dx;
                    out[8] += dy;
                }
                5 => {
                    out[7] = target[0];
                    out[8] = target[1];
                }
                _ => {}
            }
        }
        MarkupKind::RevCloudLeader if out.len() >= 11 && (out.len() - 5).is_multiple_of(2) => {
            let n = (out.len() - 5) / 2;
            let gid = grip_id as usize;
            if gid < n {
                out[5 + gid * 2] = target[0];
                out[5 + gid * 2 + 1] = target[1];
            } else if gid == n && n > 0 {
                let mut sx = 0.0;
                let mut sy = 0.0;
                for i in 0..n {
                    sx += out[5 + i * 2];
                    sy += out[5 + i * 2 + 1];
                }
                let dx = target[0] - sx / (n as f64);
                let dy = target[1] - sy / (n as f64);
                out[3] += dx;
                out[4] += dy;
                for i in 0..n {
                    out[5 + i * 2] += dx;
                    out[5 + i * 2 + 1] += dy;
                }
            } else if gid == n + 1 {
                out[3] = target[0];
                out[4] = target[1];
            }
        }
        MarkupKind::Polyline | MarkupKind::Polygon if out.len() >= 4 => {
            apply_poly_vertex_drag(&mut out, 0, grip_id, target);
        }
        MarkupKind::Rect if out.len() >= 4 => {
            let min_x = out[0].min(out[2]);
            let min_y = out[1].min(out[3]);
            let max_x = out[0].max(out[2]);
            let max_y = out[1].max(out[3]);
            let r = apply_rect_8way_drag(min_x, min_y, max_x, max_y, grip_id, target);
            out[0] = r[0];
            out[1] = r[1];
            out[2] = r[2];
            out[3] = r[3];
        }
        MarkupKind::Circle if out.len() >= 3 => match grip_id {
            0 => {
                out[0] = target[0];
                out[1] = target[1];
            }
            1..=4 => {
                let r = dist_pt([out[0], out[1]], target).max(1.0e-6);
                out[2] = r;
            }
            _ => {}
        },
        MarkupKind::Ellipse if out.len() >= 4 => match grip_id {
            0 => {
                out[0] = target[0];
                out[1] = target[1];
            }
            1 | 3 => {
                out[2] = (target[0] - out[0]).abs().max(1.0e-6);
            }
            2 | 4 => {
                out[3] = (target[1] - out[1]).abs().max(1.0e-6);
            }
            _ => {}
        },
        MarkupKind::Highlighter if out.len() >= 5 => {
            let n = (out.len() - 1) / 2;
            if n <= 10 {
                apply_poly_vertex_drag(&mut out, 1, grip_id, target);
            } else {
                apply_stroke_bbox_drag(&mut out, 1, grip_id, target);
            }
        }
        MarkupKind::Freehand if out.len() >= 5 => {
            apply_stroke_bbox_drag(&mut out, 1, grip_id, target);
        }
        MarkupKind::Stamp if out.len() >= 5 => match grip_id {
            0 => {
                out[0] = target[0];
                out[1] = target[1];
            }
            1 => {
                let dx = target[0] - out[0];
                let dy = target[1] - out[1];
                let r = dx.hypot(dy);
                if r > 1.0e-6 {
                    out[2] = r;
                    out[3] = dy.atan2(dx);
                }
            }
            2 => {
                let r = dist_pt([out[0], out[1]], target);
                if r > 1.0e-6 {
                    out[2] = r;
                }
            }
            _ => {}
        },
        MarkupKind::PhotoPin if out.len() >= 3 && grip_id == 0 => {
            out[0] = target[0];
            out[1] = target[1];
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_kind_all_17_roundtrip() {
        assert_eq!(MarkupKind::ALL.len(), 17);
        for (i, kind) in MarkupKind::ALL.iter().enumerate() {
            let code = (i + 1) as u8;
            assert_eq!(*kind as u8, code);
            assert_eq!(MarkupKind::from_u8(code), Some(*kind));
            assert_eq!(MarkupKind::parse_str(kind.as_str()), Some(*kind));
            assert_eq!(kind.as_str().parse::<MarkupKind>(), Ok(*kind));
        }
        assert_eq!(MarkupKind::from_u8(0), None);
        assert_eq!(MarkupKind::from_u8(18), None);
        assert_eq!(MarkupKind::PhotoPin.as_str(), "photo-pin");
    }

    #[test]
    fn photo_pin_tessellate_hit_and_drag() {
        let params = [100.0, 200.0, 12.0];
        let mut out = MarkupTessellation::default();
        assert!(tessellate_markup(MarkupKind::PhotoPin, &params, &mut out));
        // 24 dome + 2 tangent sides + 16 inner lens segments = 42 segments
        assert_eq!(out.lines.len(), 42 * 4);
        assert!(!out.fills.is_empty());
        assert_eq!(out.grips.len(), 4);
        assert_eq!(out.grips[0], 100.0);
        assert_eq!(out.grips[1], 200.0);
        assert_eq!(out.grips[2], 0.0);
        assert_eq!(out.grips[3], f64::from(GripKind::Move as u8));

        // Tip hits Grip 0
        assert!(matches!(
            hit_test_markup(MarkupKind::PhotoPin, &params, [100.1, 200.0], 0.5),
            Some(MarkupHit::Grip { grip_id: 0, .. })
        ));
        // Center of circular pin head hits Body with dist == 0
        assert_eq!(
            hit_test_markup(
                MarkupKind::PhotoPin,
                &params,
                [100.0, 200.0 + 1.8 * 12.0],
                0.5
            ),
            Some(MarkupHit::Body { dist: 0.0 })
        );
        // Far away misses
        assert_eq!(
            hit_test_markup(MarkupKind::PhotoPin, &params, [500.0, 500.0], 0.5),
            None
        );

        // Dragging grip 0 translates anchor while preserving pin_radius
        let moved = apply_grip_drag(MarkupKind::PhotoPin, &params, 0, [512000.5, 3450000.25]);
        assert_eq!(moved, vec![512000.5, 3450000.25, 12.0]);
    }

    #[test]
    fn line_and_arrow_tessellate_hit_and_drag() {
        let mut out = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::Line,
            &[0.0, 0.0, 10.0, 0.0],
            &mut out
        ));
        assert_eq!(out.lines, vec![0.0, 0.0, 10.0, 0.0]);
        assert!(out.fills.is_empty());
        assert_eq!(out.grips.len(), 3 * 4);

        assert_eq!(
            hit_test_markup(MarkupKind::Line, &[0.0, 0.0, 10.0, 0.0], [10.05, 0.0], 0.5),
            Some(MarkupHit::Grip {
                grip_id: 1,
                dist: 0.05000000000000071,
            })
        );
        let body_hit = hit_test_markup(MarkupKind::Line, &[0.0, 0.0, 10.0, 0.0], [3.0, 0.1], 0.5);
        assert!(matches!(body_hit, Some(MarkupHit::Body { dist }) if (dist - 0.1).abs() < 1e-9));

        let moved = apply_grip_drag(MarkupKind::Line, &[0.0, 0.0, 10.0, 0.0], 1, [20.0, 5.0]);
        assert_eq!(moved, vec![0.0, 0.0, 20.0, 5.0]);

        let shifted = apply_grip_drag(MarkupKind::Line, &[0.0, 0.0, 10.0, 0.0], 2, [15.0, 10.0]);
        assert_eq!(shifted, vec![10.0, 10.0, 20.0, 10.0]);

        assert!(tessellate_markup(
            MarkupKind::Arrow,
            &[2.0, 0.0, 0.0, 10.0, 0.0],
            &mut out
        ));
        assert_eq!(out.lines.len(), 4);
        assert_eq!(out.fills.len(), 6);
    }

    #[test]
    fn text_and_rect_bordered_and_8way_grips() {
        let mut out = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::Text,
            &[0.0, 0.0, 20.0, 10.0, 0.0],
            &mut out
        ));
        assert!(out.lines.is_empty());
        assert!(out.fills.is_empty());
        assert_eq!(out.grips.len(), 3 * 4);

        assert!(tessellate_markup(
            MarkupKind::Text,
            &[0.0, 0.0, 20.0, 10.0, 1.0],
            &mut out
        ));
        assert_eq!(out.lines.len(), 4 * 4);
        assert_eq!(out.fills.len(), 2 * 6);

        assert!(tessellate_markup(
            MarkupKind::Rect,
            &[0.0, 0.0, 10.0, 6.0],
            &mut out
        ));
        assert_eq!(out.lines.len(), 4 * 4);
        assert_eq!(out.grips.len(), 9 * 4);
        let resized = apply_grip_drag(MarkupKind::Rect, &[0.0, 0.0, 10.0, 6.0], 5, [14.0, 3.0]);
        assert_eq!(resized, vec![0.0, 0.0, 14.0, 6.0]);
    }

    #[test]
    fn leaders_auto_flip_shoulder_and_enforce_ortho_angles() {
        let mut out = MarkupTessellation::default();
        // LeaderArrow dragging right: shoulder extends +X
        assert!(tessellate_markup(
            MarkupKind::LeaderArrow,
            &[2.0, 5.0, 0.0, 0.0, 10.0, 10.0],
            &mut out
        ));
        assert_eq!(out.fills.len(), 6); // solid arrowhead at tip (0, 0)
                                        // Last segment is shoulder from (10, 10) -> (15, 10)
        let n = out.lines.len();
        assert_eq!(&out.lines[n - 4..n], &[10.0, 10.0, 15.0, 10.0]);

        // LeaderArrow dragging left: shoulder flips to -X: (-10, 10) -> (-15, 10)
        assert!(tessellate_markup(
            MarkupKind::LeaderArrow,
            &[2.0, 5.0, 0.0, 0.0, -10.0, 10.0],
            &mut out
        ));
        let n = out.lines.len();
        assert_eq!(&out.lines[n - 4..n], &[-10.0, 10.0, -15.0, 10.0]);

        // LeaderOrtho: every emitted line segment is strictly 0 or 90 degrees (dx == 0 || dy == 0)
        assert!(tessellate_markup(
            MarkupKind::LeaderOrtho,
            &[2.0, 6.0, 1.0, 2.0, 11.0, 12.0],
            &mut out
        ));
        assert!(out.lines.len() >= 12); // vertical stem + horizontal landing + shoulder
        for seg in out.lines.as_chunks::<4>().0 {
            let dx = (seg[2] - seg[0]).abs();
            let dy = (seg[3] - seg[1]).abs();
            assert!(
                dx <= 1e-9 || dy <= 1e-9,
                "LeaderOrtho segment not orthogonal: {:?}",
                seg
            );
        }
    }

    #[test]
    fn polyline_polygon_circle_ellipse_tessellate_and_drag() {
        let mut out = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::Polyline,
            &[0.0, 0.0, 10.0, 0.0, 10.0, 10.0],
            &mut out
        ));
        assert_eq!(out.lines.len(), 2 * 4);
        assert_eq!(out.grips.len(), 4 * 4); // 3 vertices + move

        assert!(tessellate_markup(
            MarkupKind::Polygon,
            &[0.0, 0.0, 10.0, 0.0, 5.0, 8.0],
            &mut out
        ));
        assert_eq!(out.lines.len(), 3 * 4); // closed triangle

        assert!(tessellate_markup(
            MarkupKind::Circle,
            &[5.0, 5.0, 10.0],
            &mut out
        ));
        assert!(out.lines.len() >= 32 * 4);
        assert_eq!(out.grips.len(), 5 * 4); // center + 4 quadrants
        let c_resized = apply_grip_drag(MarkupKind::Circle, &[5.0, 5.0, 10.0], 1, [25.0, 5.0]);
        assert!((c_resized[2] - 20.0).abs() < 1e-9);

        assert!(tessellate_markup(
            MarkupKind::Ellipse,
            &[0.0, 0.0, 12.0, 6.0],
            &mut out
        ));
        assert!(out.lines.len() >= 32 * 4);
        let e_resized =
            apply_grip_drag(MarkupKind::Ellipse, &[0.0, 0.0, 12.0, 6.0], 2, [0.0, 15.0]);
        assert!((e_resized[2] - 12.0).abs() < 1e-9);
        assert!((e_resized[3] - 15.0).abs() < 1e-9);
    }

    #[test]
    fn rev_cloud_rect_poly_and_leader_bulge_outward_consistently() {
        let mut out_rect = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::RevCloudRect,
            &[4.0, 0.0, 0.0, 20.0, 12.0],
            &mut out_rect
        ));
        // Arc lobes must bulge OUTSIDE [0, 20] x [0, 12]: min_x < 0, max_x > 20, min_y < 0, max_y > 12
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for seg in out_rect.lines.as_chunks::<4>().0 {
            for p in [[seg[0], seg[1]], [seg[2], seg[3]]] {
                min_x = min_x.min(p[0]);
                max_x = max_x.max(p[0]);
                min_y = min_y.min(p[1]);
                max_y = max_y.max(p[1]);
            }
        }
        assert!(min_x < -0.5 && max_x > 20.5 && min_y < -0.5 && max_y > 12.5);
        assert_eq!(out_rect.grips.len(), 9 * 4);

        // RevCloudPoly: CW and CCW input of the same triangle produce identical outward bounding envelope!
        let mut out_ccw = MarkupTessellation::default();
        let mut out_cw = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::RevCloudPoly,
            &[4.0, 0.0, 0.0, 20.0, 0.0, 10.0, 16.0],
            &mut out_ccw
        ));
        assert!(tessellate_markup(
            MarkupKind::RevCloudPoly,
            &[4.0, 0.0, 0.0, 10.0, 16.0, 20.0, 0.0],
            &mut out_cw
        ));
        let min_y_ccw = out_ccw
            .lines
            .as_chunks::<4>()
            .0
            .iter()
            .map(|s| s[1].min(s[3]))
            .fold(f64::INFINITY, f64::min);
        let min_y_cw = out_cw
            .lines
            .as_chunks::<4>()
            .0
            .iter()
            .map(|s| s[1].min(s[3]))
            .fold(f64::INFINITY, f64::min);
        assert!(
            min_y_ccw < -0.5,
            "CCW cloud must bulge outward below y=0, got {min_y_ccw}"
        );
        assert!(
            min_y_cw < -0.5,
            "CW cloud must normalize to CCW and bulge outward below y=0, got {min_y_cw}"
        );

        // RevCloudLeader: cloud arcs + arrow triangle + leader/shoulder segments
        let mut out_cl = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::RevCloudLeader,
            &[4.0, 2.0, 5.0, 0.0, 0.0, 16.0, 12.0, 30.0, 20.0],
            &mut out_cl
        ));
        assert_eq!(out_cl.fills.len(), 6); // leader arrowhead
        assert!(out_cl.lines.len() > out_rect.lines.len() / 2);
        assert_eq!(out_cl.grips.len(), 6 * 4); // 4 cloud corners + center move + leader landing
    }

    #[test]
    fn highlighter_freehand_rdp_catmull_rom_and_double_ring_stamp() {
        let mut out = MarkupTessellation::default();

        // Highlighter: emits centerline lines AND filled ribbon/round-cap triangles
        assert!(tessellate_markup(
            MarkupKind::Highlighter,
            &[4.0, 0.0, 0.0, 20.0, 0.0, 30.0, 10.0],
            &mut out
        ));
        assert_eq!(out.lines.len(), 2 * 4);
        assert!(out.fills.len() >= 4 * 6);
        // Point inside ribbon width (y = 1.5 <= half_w = 2.0) hits body with dist == 0
        assert_eq!(
            hit_test_markup(
                MarkupKind::Highlighter,
                &[4.0, 0.0, 0.0, 20.0, 0.0],
                [10.0, 1.5],
                0.2
            ),
            Some(MarkupHit::Body { dist: 0.0 })
        );

        // Freehand: RDP simplifies collinear noise, Catmull-Rom smooths remaining curve
        let simplified = rdp_simplify(
            &[
                [0.0, 0.0],
                [5.0, 0.02],
                [10.0, -0.01],
                [15.0, 0.01],
                [20.0, 0.0],
                [20.0, 10.0],
            ],
            0.2,
        );
        assert_eq!(simplified.len(), 3);
        assert!(tessellate_markup(
            MarkupKind::Freehand,
            &[0.1, 0.0, 0.0, 5.0, 4.0, 10.0, 0.0, 15.0, 4.0],
            &mut out
        ));
        // Catmull-Rom subdivides 3 spans into >= 12 smooth segments
        assert!(out.lines.len() >= 12 * 4);
        // Move freehand via center grip (last grip)
        let move_gid = (out.grips.len() / 4 - 1) as u32;
        let shifted = apply_grip_drag(
            MarkupKind::Freehand,
            &[0.1, 0.0, 0.0, 10.0, 0.0, 10.0, 10.0],
            move_gid,
            [15.0, 15.0],
        );
        assert!((shifted[1] - 10.0).abs() < 1e-6);

        // Stamp: double-ring circles + horizontal dividers + star emblem fills + rotate/scale grip
        for preset in 0..=5u8 {
            assert!(tessellate_markup(
                MarkupKind::Stamp,
                &[10.0, 20.0, 30.0, 0.25, f64::from(preset)],
                &mut out
            ));
            // 2 rings (each >= 32 segs) + 2 dividers + emblem outline
            assert!(out.lines.len() >= 66 * 4);
            assert!(!out.fills.is_empty());
            assert_eq!(out.grips.len(), 3 * 4);
        }
        // Drag rotate/scale grip 1 to (10, 80) -> radius=60, rotation=PI/2
        let rotated = apply_grip_drag(
            MarkupKind::Stamp,
            &[10.0, 20.0, 30.0, 0.0, 0.0],
            1,
            [10.0, 80.0],
        );
        assert!((rotated[2] - 60.0).abs() < 1e-9);
        assert!((rotated[3] - PI * 0.5).abs() < 1e-9);
    }

    #[test]
    fn degenerate_triangle_never_matches_and_geodetic_rev_cloud_preserves_outward_winding() {
        // Collapsed zero-area triangle must NOT match arbitrary distant points.
        assert!(!point_in_tri(
            [100.0, 100.0],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0]
        ));
        assert!(!point_in_tri(
            [50.0, 25.0],
            [0.0, 0.0],
            [10.0, 0.0],
            [20.0, 0.0]
        ));
        assert_eq!(
            hit_test_markup(
                MarkupKind::Text,
                &[0.0, 0.0, 0.0, 0.0, 1.0],
                [100.0, 100.0],
                0.5
            ),
            None
        );

        // Geodetic WCS (1e9, 1e9) tiny 0.05-unit polygons: unshifted shoelace loses all precision
        // (1e18 magnitude collapses area to 0.0), while rebased winding keeps both CW & CCW outward.
        let ox = 1.0e9_f64;
        let oy = 1.0e9_f64;
        let ccw = [0.02, ox, oy, ox + 0.05, oy, ox + 0.025, oy + 0.05];
        let cw = [0.02, ox, oy, ox + 0.025, oy + 0.05, ox + 0.05, oy];
        let mut t_ccw = MarkupTessellation::default();
        let mut t_cw = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::RevCloudPoly,
            &ccw,
            &mut t_ccw
        ));
        assert!(tessellate_markup(MarkupKind::RevCloudPoly, &cw, &mut t_cw));
        let min_y_ccw = t_ccw
            .lines
            .as_chunks::<4>()
            .0
            .iter()
            .map(|s| s[1].min(s[3]))
            .fold(f64::INFINITY, f64::min);
        let min_y_cw = t_cw
            .lines
            .as_chunks::<4>()
            .0
            .iter()
            .map(|s| s[1].min(s[3]))
            .fold(f64::INFINITY, f64::min);
        assert!(
            min_y_ccw < oy - 0.001,
            "CCW geodetic cloud must bulge outward (min_y={min_y_ccw}, oy={oy})"
        );
        assert!(
            min_y_cw < oy - 0.001,
            "CW geodetic cloud must normalize CCW and bulge outward (min_y={min_y_cw}, oy={oy})"
        );
    }

    #[test]
    fn open_rev_cloud_poly_bulges_outward_cw_and_ccw_without_closing_chord() {
        // CW arch: (0,0) -> (10,10) -> (20,0) and CCW reverse: (20,0) -> (10,10) -> (0,0)
        // Both open clouds (params[0] = -4.0) must bulge OUTWARD (above the arch, max_y > 10.5)
        // and must NOT emit a closing edge along y = 0 between (0,0) and (20,0).
        let cw_open = [-4.0, 0.0, 0.0, 10.0, 10.0, 20.0, 0.0];
        let ccw_open = [-4.0, 20.0, 0.0, 10.0, 10.0, 0.0, 0.0];
        let mut t_cw = MarkupTessellation::default();
        let mut t_ccw = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::RevCloudPoly,
            &cw_open,
            &mut t_cw
        ));
        assert!(tessellate_markup(
            MarkupKind::RevCloudPoly,
            &ccw_open,
            &mut t_ccw
        ));

        let min_y_cw = t_cw
            .lines
            .as_chunks::<4>()
            .0
            .iter()
            .map(|s| s[1].min(s[3]))
            .fold(f64::INFINITY, f64::min);
        let min_y_ccw = t_ccw
            .lines
            .as_chunks::<4>()
            .0
            .iter()
            .map(|s| s[1].min(s[3]))
            .fold(f64::INFINITY, f64::min);
        let outward_clearance = |tess: &MarkupTessellation| -> f64 {
            tess.lines
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|s| [[s[0], s[1]], [s[2], s[3]]])
                .filter(|p| p[0] >= 1.0 && p[0] <= 9.0)
                .map(|p| p[1] - p[0])
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let cw_out = outward_clearance(&t_cw);
        let ccw_out = outward_clearance(&t_ccw);
        assert!(
            cw_out > 0.4,
            "CW open cloud must bulge outward above left leg y=x, got max(y-x)={cw_out}"
        );
        assert!(
            ccw_out > 0.4,
            "CCW open cloud must bulge outward above left leg y=x, got max(y-x)={ccw_out}"
        );
        // No closing chord below y=0 (at y=0 midpoint x=10, hit-test must miss)
        assert!(
            min_y_cw >= -0.05,
            "Open cloud must not close back along bottom chord, got min_y={min_y_cw}"
        );
        assert!(
            min_y_ccw >= -0.05,
            "Open cloud must not close back along bottom chord, got min_y={min_y_ccw}"
        );
        assert_eq!(
            hit_test_markup(MarkupKind::RevCloudPoly, &cw_open, [10.0, 0.0], 0.5),
            None,
            "Open cloud must not hit on unclosed bottom chord"
        );

        // 2-vertex open cloud (params.len() == 5) is valid, hit-testable, and draggable while keeping negative chord_len
        let two_pt = [-4.0, 0.0, 0.0, 20.0, 0.0];
        let mut t2 = MarkupTessellation::default();
        assert!(tessellate_markup(
            MarkupKind::RevCloudPoly,
            &two_pt,
            &mut t2
        ));
        assert!(!t2.lines.is_empty());
        assert_eq!(t2.grips.len(), 3 * 4); // 2 vertices + 1 move grip
        assert!(matches!(
            hit_test_markup(MarkupKind::RevCloudPoly, &two_pt, [0.1, 0.0], 0.5),
            Some(MarkupHit::Grip { grip_id: 0, .. })
        ));
        let dragged = apply_grip_drag(MarkupKind::RevCloudPoly, &two_pt, 1, [30.0, 5.0]);
        assert_eq!(dragged, vec![-4.0, 0.0, 0.0, 30.0, 5.0]);
    }

    #[test]
    fn rev_cloud_leader_v2_supports_all_5_shapes_and_4_edge_nearest_boundary_leader() {
        // v2 even-length header: [chord_len, arrow_size, shape_code, border_code, tb_x0, tb_y0, tb_x1, tb_y1, ...region]
        // shape_code: 1=rect-cloud, 2=freehand-cloud(closed), 3=freehand-cloud(open), 4=rect, 5=ellipse, 6=circle
        let shapes: Vec<(&str, Vec<f64>)> = vec![
            (
                "rect-cloud",
                vec![
                    4.0, 2.0, 1.0, 0.0, 30.0, 4.0, 46.0, 12.0, 0.0, 0.0, 20.0, 16.0,
                ],
            ),
            (
                "freehand-cloud-closed",
                vec![
                    4.0, 2.0, 2.0, 0.0, 30.0, 4.0, 46.0, 12.0, 0.0, 0.0, 20.0, 0.0, 20.0, 16.0,
                    0.0, 16.0,
                ],
            ),
            (
                "freehand-cloud-open",
                vec![
                    4.0, 2.0, 3.0, 1.0, 30.0, 4.0, 46.0, 12.0, 0.0, 0.0, 10.0, 14.0, 20.0, 0.0,
                ],
            ),
            (
                "rect",
                vec![
                    4.0, 2.0, 4.0, 0.0, 30.0, 4.0, 46.0, 12.0, 0.0, 0.0, 20.0, 16.0,
                ],
            ),
            (
                "ellipse",
                vec![
                    4.0, 2.0, 5.0, 2.0, 30.0, 4.0, 46.0, 12.0, 10.0, 8.0, 10.0, 8.0,
                ],
            ),
            (
                "circle",
                vec![
                    4.0, 2.0, 6.0, 0.0, 30.0, 4.0, 46.0, 12.0, 10.0, 8.0, 8.0, 8.0,
                ],
            ),
        ];

        for (label, params) in &shapes {
            let mut out = MarkupTessellation::default();
            assert!(
                tessellate_markup(MarkupKind::RevCloudLeader, params, &mut out),
                "Failed to tessellate v2 RevCloudLeader shape {label}"
            );
            assert!(
                out.lines.len() >= 5 * 4,
                "Shape {label} must emit region + leader"
            );
            assert_eq!(
                out.fills.len(),
                6,
                "Shape {label} must emit single arrowhead"
            );
            assert!(
                out.grips.len() >= 5 * 4,
                "Shape {label} must emit region + text box grips"
            );

            // Last emitted line segment is the single-segment leader: [p_box_x, p_box_y, p_region_x, p_region_y]
            let n = out.lines.len();
            let leader = &out.lines[n - 4..n];
            let p_box = [leader[0], leader[1]];
            let p_region = [leader[2], leader[3]];
            // Text box is [30, 4]..[46, 12] to the RIGHT of region [0..20, 0..16], so p_box must lie on its LEFT edge x == 30!
            assert!(
                (p_box[0] - 30.0).abs() < 1e-6 && p_box[1] >= 4.0 - 1e-6 && p_box[1] <= 12.0 + 1e-6,
                "Shape {label}: expected p_box on LEFT edge x=30 of text box, got {p_box:?}"
            );
            assert!(
                p_region[0] < 24.0 && p_region[0] > 15.0,
                "Shape {label}: expected p_region near right boundary of region, got {p_region:?}"
            );

            // Off-center text box interior hits Body; text box center hits last grip
            assert_eq!(
                hit_test_markup(MarkupKind::RevCloudLeader, params, [33.0, 6.0], 0.5),
                Some(MarkupHit::Body { dist: 0.0 }),
                "Shape {label}: text box interior must hit Body"
            );
            assert!(
                matches!(
                    hit_test_markup(MarkupKind::RevCloudLeader, params, [38.0, 8.0], 0.5),
                    Some(MarkupHit::Grip { .. })
                ),
                "Shape {label}: text box center must hit move/vertex grip"
            );
        }

        // Verify all 4 cardinal positions (TOP, BOTTOM, LEFT, RIGHT) around rect [0..20, 0..16]
        let cardinal_cases = [
            // (name, tb_x0, tb_y0, tb_x1, tb_y1, expected_box_edge_x_opt, expected_box_edge_y_opt)
            ("top", 4.0, 26.0, 16.0, 32.0, None, Some(26.0)), // bottom edge of text box y=26
            ("bottom", 4.0, -16.0, 16.0, -10.0, None, Some(-10.0)), // top edge of text box y=-10
            ("left", -24.0, 4.0, -10.0, 12.0, Some(-10.0), None), // right edge of text box x=-10
            ("right", 30.0, 4.0, 44.0, 12.0, Some(30.0), None), // left edge of text box x=30
        ];
        for (dir, bx0, by0, bx1, by1, exp_x, exp_y) in cardinal_cases {
            let p = [4.0, 2.0, 4.0, 0.0, bx0, by0, bx1, by1, 0.0, 0.0, 20.0, 16.0];
            let mut out = MarkupTessellation::default();
            assert!(tessellate_markup(MarkupKind::RevCloudLeader, &p, &mut out));
            let n = out.lines.len();
            let p_box = [out.lines[n - 4], out.lines[n - 3]];
            if let Some(ex) = exp_x {
                assert!(
                    (p_box[0] - ex).abs() < 1e-6,
                    "Direction {dir}: expected p_box.x == {ex}, got {p_box:?}"
                );
            }
            if let Some(ey) = exp_y {
                assert!(
                    (p_box[1] - ey).abs() < 1e-6,
                    "Direction {dir}: expected p_box.y == {ey}, got {p_box:?}"
                );
            }
        }

        // Grip drag on text box center (last grip) translates ONLY text box; center move grip translates both.
        let rect_v2 = [
            4.0, 2.0, 4.0, 0.0, 30.0, 4.0, 46.0, 12.0, 0.0, 0.0, 20.0, 16.0,
        ];
        let moved_tb = apply_grip_drag(MarkupKind::RevCloudLeader, &rect_v2, 5, [50.0, 20.0]);
        // Center shifted from (38, 8) to (50, 20) -> dx=+12, dy=+12; region unchanged [0,0,20,16]
        assert_eq!(
            &moved_tb[4..12],
            &[42.0, 16.0, 58.0, 24.0, 0.0, 0.0, 20.0, 16.0]
        );
    }
}
