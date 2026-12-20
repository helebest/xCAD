use proptest::prelude::*;
use xcad_core::{
    apply_grip_drag, hit_test_markup, tessellate_markup, xcad_markup_hit_test, MarkupHit,
    MarkupKind, MarkupTessellation, WasmMarkupEngine,
};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn prop_rev_cloud_rect_always_bulges_outward_with_finite_coords(
        x0 in -500.0f64..500.0,
        y0 in -500.0f64..500.0,
        w in 2.0f64..200.0,
        h in 2.0f64..200.0,
        chord in 0.5f64..40.0,
    ) {
        let params = [chord, x0, y0, x0 + w, y0 + h];
        let mut out = MarkupTessellation::default();
        prop_assert!(tessellate_markup(MarkupKind::RevCloudRect, &params, &mut out));
        prop_assert!(out.lines.len() >= 4 * 8 * 4);
        prop_assert!(out.lines.iter().all(|v| v.is_finite()));
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for seg in out.lines.as_chunks::<4>().0 {
            min_x = min_x.min(seg[0]).min(seg[2]);
            max_x = max_x.max(seg[0]).max(seg[2]);
            min_y = min_y.min(seg[1]).min(seg[3]);
            max_y = max_y.max(seg[1]).max(seg[3]);
        }
        prop_assert!(min_x < x0);
        prop_assert!(max_x > x0 + w);
        prop_assert!(min_y < y0);
        prop_assert!(max_y > y0 + h);
    }

    #[test]
    fn prop_rev_cloud_poly_cw_ccw_winding_equivalence(
        cx in -200.0f64..200.0,
        cy in -200.0f64..200.0,
        r in 5.0f64..100.0,
        chord in 1.0f64..20.0,
    ) {
        let p0 = [cx - r, cy - r];
        let p1 = [cx + r, cy - r];
        let p2 = [cx + r * 0.5, cy + r];
        let p3 = [cx - r * 0.8, cy + r * 0.6];
        let ccw = [chord, p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]];
        let cw = [chord, p0[0], p0[1], p3[0], p3[1], p2[0], p2[1], p1[0], p1[1]];
        let mut t_ccw = MarkupTessellation::default();
        let mut t_cw = MarkupTessellation::default();
        prop_assert!(tessellate_markup(MarkupKind::RevCloudPoly, &ccw, &mut t_ccw));
        prop_assert!(tessellate_markup(MarkupKind::RevCloudPoly, &cw, &mut t_cw));
        prop_assert_eq!(t_ccw.lines.len(), t_cw.lines.len());
        let min_y_ccw = t_ccw.lines.as_chunks::<4>().0.iter().map(|s| s[1].min(s[3])).fold(f64::INFINITY, f64::min);
        let min_y_cw = t_cw.lines.as_chunks::<4>().0.iter().map(|s| s[1].min(s[3])).fold(f64::INFINITY, f64::min);
        prop_assert!((min_y_ccw - min_y_cw).abs() < 1e-6);
        prop_assert!(min_y_ccw < cy - r);
    }

    #[test]
    fn prop_leader_ortho_strictly_axis_aligned(
        x0 in -500.0f64..500.0,
        y0 in -500.0f64..500.0,
        dx in -200.0f64..200.0,
        dy in -200.0f64..200.0,
        shoulder in 0.5f64..30.0,
    ) {
        let params = [2.0, shoulder, x0, y0, x0 + dx, y0 + dy];
        let mut out = MarkupTessellation::default();
        prop_assert!(tessellate_markup(MarkupKind::LeaderOrtho, &params, &mut out));
        for seg in out.lines.as_chunks::<4>().0 {
            let sdx = (seg[2] - seg[0]).abs();
            let sdy = (seg[3] - seg[1]).abs();
            prop_assert!(sdx <= 1e-9 || sdy <= 1e-9);
        }
    }

    #[test]
    fn prop_freehand_catmull_rom_rdp_finite_and_preserves_endpoints(
        pts in prop::collection::vec((-100.0f64..100.0, -100.0f64..100.0), 2..20),
        eps in 0.0f64..2.0,
    ) {
        let mut params = Vec::with_capacity(1 + pts.len() * 2);
        params.push(eps);
        for (x, y) in &pts {
            params.push(*x);
            params.push(*y);
        }
        let mut out = MarkupTessellation::default();
        prop_assert!(tessellate_markup(MarkupKind::Freehand, &params, &mut out));
        prop_assert!(!out.lines.is_empty());
        prop_assert!(out.lines.iter().all(|v| v.is_finite()));
        let first = [out.lines[0], out.lines[1]];
        let n = out.lines.len();
        let last = [out.lines[n - 2], out.lines[n - 1]];
        prop_assert!((first[0] - pts[0].0).abs() < 1e-9 && (first[1] - pts[0].1).abs() < 1e-9);
        let p_end = pts[pts.len() - 1];
        prop_assert!((last[0] - p_end.0).abs() < 1e-9 && (last[1] - p_end.1).abs() < 1e-9);
    }

    #[test]
    fn prop_stamp_rotate_scale_grip_roundtrip(
        cx in -300.0f64..300.0,
        cy in -300.0f64..300.0,
        r in 2.0f64..100.0,
        ang in -3.0f64..3.0,
        preset in 0u8..=5,
    ) {
        let params = [cx, cy, r, ang, f64::from(preset)];
        let mut engine = WasmMarkupEngine::new();
        prop_assert!(engine.tessellate(MarkupKind::Stamp as u8, &params));
        let grips = engine.take_grips();
        prop_assert_eq!(grips.len(), 12);
        // Grip 1 is at (cx + r*cos(ang), cy + r*sin(ang)); hitting it returns Grip 1.
        let gx = grips[4];
        let gy = grips[5];
        let hit = xcad_markup_hit_test(MarkupKind::Stamp as u8, &params, gx, gy, 0.5);
        prop_assert_eq!(hit.len(), 3);
        prop_assert_eq!(hit[0], 1.0);
        prop_assert_eq!(hit[1], 1.0);

        // Dragging grip 1 to a doubled radius keeps angle and doubles radius
        let nx = cx + (2.0 * r) * ang.cos();
        let ny = cy + (2.0 * r) * ang.sin();
        let updated = apply_grip_drag(MarkupKind::Stamp, &params, 1, [nx, ny]);
        prop_assert!((updated[2] - 2.0 * r).abs() < 1e-6);
    }
}

#[test]
fn wasm_engine_matches_native_across_all_17_kinds() {
    let samples: [(MarkupKind, Vec<f64>); 17] = [
        (MarkupKind::Text, vec![0.0, 0.0, 20.0, 10.0, 1.0]),
        (
            MarkupKind::LeaderArrow,
            vec![2.0, 5.0, 0.0, 0.0, 10.0, 10.0],
        ),
        (
            MarkupKind::LeaderOrtho,
            vec![2.0, 5.0, 0.0, 0.0, 10.0, 10.0],
        ),
        (MarkupKind::RevCloudRect, vec![4.0, 0.0, 0.0, 20.0, 12.0]),
        (
            MarkupKind::RevCloudPoly,
            vec![4.0, 0.0, 0.0, 20.0, 0.0, 10.0, 15.0],
        ),
        (
            MarkupKind::RevCloudLeader,
            vec![4.0, 2.0, 5.0, 0.0, 0.0, 16.0, 12.0, 28.0, 18.0],
        ),
        (MarkupKind::Line, vec![0.0, 0.0, 15.0, 5.0]),
        (MarkupKind::Arrow, vec![2.0, 0.0, 0.0, 15.0, 5.0]),
        (MarkupKind::Polyline, vec![0.0, 0.0, 10.0, 0.0, 10.0, 10.0]),
        (MarkupKind::Rect, vec![0.0, 0.0, 10.0, 8.0]),
        (MarkupKind::Circle, vec![5.0, 5.0, 8.0]),
        (MarkupKind::Ellipse, vec![5.0, 5.0, 10.0, 6.0]),
        (MarkupKind::Polygon, vec![0.0, 0.0, 10.0, 0.0, 5.0, 9.0]),
        (MarkupKind::Highlighter, vec![3.0, 0.0, 0.0, 15.0, 0.0]),
        (
            MarkupKind::Freehand,
            vec![0.1, 0.0, 0.0, 5.0, 3.0, 10.0, 1.0, 15.0, 4.0],
        ),
        (MarkupKind::Stamp, vec![10.0, 10.0, 20.0, 0.0, 0.0]),
        (MarkupKind::PhotoPin, vec![512000.0, 3450000.0, 16.0]),
    ];

    let mut engine = WasmMarkupEngine::new();
    let mut native = MarkupTessellation::default();

    for (kind, params) in &samples {
        assert!(tessellate_markup(*kind, params, &mut native));
        assert!(engine.tessellate(*kind as u8, params));
        assert_eq!(engine.take_lines(), native.lines);
        assert_eq!(engine.take_fills(), native.fills);
        assert_eq!(engine.take_grips(), native.grips);
        assert!(!native.grips.is_empty());

        // Hit-test first grip must succeed in both native and WASM exports
        let gx = native.grips[0];
        let gy = native.grips[1];
        let native_hit = hit_test_markup(*kind, params, [gx, gy], 0.5);
        assert!(matches!(
            native_hit,
            Some(MarkupHit::Grip { grip_id: 0, .. })
        ));
        let wasm_hit = xcad_markup_hit_test(*kind as u8, params, gx, gy, 0.5);
        assert_eq!(wasm_hit.len(), 3);
        assert_eq!(wasm_hit[0], 1.0);
        assert_eq!(wasm_hit[1], 0.0);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn prop_photo_pin_tessellate_hit_and_drag_preserves_radius(
        ax in -1_000_000.0f64..1_000_000.0,
        ay in -1_000_000.0f64..1_000_000.0,
        r in 0.5f64..200.0,
        dx in -500.0f64..500.0,
        dy in -500.0f64..500.0,
    ) {
        let params = [ax, ay, r];
        let mut engine = WasmMarkupEngine::new();
        prop_assert!(engine.tessellate(MarkupKind::PhotoPin as u8, &params));
        let lines = engine.take_lines();
        let grips = engine.take_grips();
        prop_assert_eq!(grips.len(), 4);
        prop_assert!(lines.iter().all(|v| v.is_finite()));
        // Head center hits Body
        let head_hit = xcad_markup_hit_test(MarkupKind::PhotoPin as u8, &params, ax, ay + 1.8 * r, 0.25);
        prop_assert_eq!(head_hit.len(), 3);
        prop_assert_eq!(head_hit[0], 2.0);
        // Dragging grip 0 translates anchor while preserving pin_radius
        let moved = engine.apply_grip_drag(MarkupKind::PhotoPin as u8, &params, 0, ax + dx, ay + dy);
        prop_assert_eq!(moved.len(), 3);
        prop_assert!((moved[0] - (ax + dx)).abs() < 1e-9);
        prop_assert!((moved[1] - (ay + dy)).abs() < 1e-9);
        prop_assert!((moved[2] - r).abs() < 1e-12);
    }
}

#[test]
fn rev_cloud_draft_open_cw_and_ccw_both_bulge_outward_and_resample_freehand() {
    let mut engine = WasmMarkupEngine::new();

    // Dense 3-sided open box drawn CCW vs CW at geodetic coordinates [512000, 3450000]:
    // Box is [ox, ox+40] x [oy, oy+30]
    // CCW open path: (ox, oy) -> (ox+40, oy) -> (ox+40, oy+30) -> (ox, oy+30)
    // CW  open path: (ox, oy) -> (ox, oy+30) -> (ox+40, oy+30) -> (ox+40, oy)
    let ox = 512_000.0;
    let oy = 3_450_000.0;
    let chord = 8.0;

    let mut ccw_dense = Vec::new();
    for i in 0..=20 {
        ccw_dense.push(ox + (i as f64) * 2.0);
        ccw_dense.push(oy);
    }
    for i in 1..=15 {
        ccw_dense.push(ox + 40.0);
        ccw_dense.push(oy + (i as f64) * 2.0);
    }
    for i in 1..=20 {
        ccw_dense.push(ox + 40.0 - (i as f64) * 2.0);
        ccw_dense.push(oy + 30.0);
    }

    let mut cw_dense = Vec::new();
    for i in 0..=15 {
        cw_dense.push(ox);
        cw_dense.push(oy + (i as f64) * 2.0);
    }
    for i in 1..=20 {
        cw_dense.push(ox + (i as f64) * 2.0);
        cw_dense.push(oy + 30.0);
    }
    for i in 1..=15 {
        cw_dense.push(ox + 40.0);
        cw_dense.push(oy + 30.0 - (i as f64) * 2.0);
    }

    let ccw_lines = engine.tessellate_rev_cloud_draft(chord, &ccw_dense, false);
    let cw_lines = engine.tessellate_rev_cloud_draft(chord, &cw_dense, false);

    assert!(!ccw_lines.is_empty());
    assert!(!cw_lines.is_empty());
    assert!(ccw_lines.iter().all(|v| v.is_finite()));
    assert!(cw_lines.iter().all(|v| v.is_finite()));

    // Dense 56-point input (~110 units total length) with chord=8.0 should resample to ~14 lobes
    // (~14 * 8 = 112 segments), NOT 55 spiky micro-lobes (~440 segments).
    let ccw_segs = ccw_lines.len() / 4;
    let cw_segs = cw_lines.len() / 4;
    assert!(
        (80..=180).contains(&ccw_segs),
        "expected resampled CCW draft segments in 80..=180, got {ccw_segs}"
    );
    assert!(
        (70..=170).contains(&cw_segs),
        "expected resampled CW draft segments in 70..=170, got {cw_segs}"
    );

    // CCW open path (bottom + right + top) must bulge OUTWARD below oy, right of ox+40, above oy+30.
    let mut ccw_min_y = f64::INFINITY;
    let mut ccw_max_x = f64::NEG_INFINITY;
    let mut ccw_max_y = f64::NEG_INFINITY;
    for seg in ccw_lines.as_chunks::<4>().0 {
        ccw_min_y = ccw_min_y.min(seg[1]).min(seg[3]);
        ccw_max_x = ccw_max_x.max(seg[0]).max(seg[2]);
        ccw_max_y = ccw_max_y.max(seg[1]).max(seg[3]);
    }
    assert!(
        ccw_min_y < oy - 0.8,
        "CCW bottom must bulge outward: {ccw_min_y}"
    );
    assert!(
        ccw_max_x > ox + 40.8,
        "CCW right must bulge outward: {ccw_max_x}"
    );
    assert!(
        ccw_max_y > oy + 30.8,
        "CCW top must bulge outward: {ccw_max_y}"
    );

    // CW open path (left + top + right) must ALSO bulge OUTWARD left of ox, above oy+30, right of ox+40.
    let mut cw_min_x = f64::INFINITY;
    let mut cw_max_x = f64::NEG_INFINITY;
    let mut cw_max_y = f64::NEG_INFINITY;
    for seg in cw_lines.as_chunks::<4>().0 {
        cw_min_x = cw_min_x.min(seg[0]).min(seg[2]);
        cw_max_x = cw_max_x.max(seg[0]).max(seg[2]);
        cw_max_y = cw_max_y.max(seg[1]).max(seg[3]);
    }
    assert!(
        cw_min_x < ox - 0.8,
        "CW left must bulge outward: {cw_min_x}"
    );
    assert!(
        cw_max_x > ox + 40.8,
        "CW right must bulge outward: {cw_max_x}"
    );
    assert!(
        cw_max_y > oy + 30.8,
        "CW top must bulge outward: {cw_max_y}"
    );

    // 2-point and collinear open drafts must work gracefully without NaN or panic.
    let two_pt = engine.tessellate_rev_cloud_draft(5.0, &[0.0, 0.0, 20.0, 0.0], false);
    assert!(!two_pt.is_empty());
    assert!(two_pt.iter().all(|v| v.is_finite()));

    let collinear =
        engine.tessellate_rev_cloud_draft(5.0, &[0.0, 0.0, 10.0, 0.0, 20.0, 0.0], false);
    assert!(!collinear.is_empty());
    assert!(collinear.iter().all(|v| v.is_finite()));

    // Closed draft with < 3 points returns empty gracefully.
    assert!(engine
        .tessellate_rev_cloud_draft(5.0, &[0.0, 0.0, 10.0, 0.0], true)
        .is_empty());
}

#[test]
fn rev_cloud_leader_polygonal_cw_ccw_hit_test_and_grip_drag() {
    let land_right = [30.0, 15.0];
    let ccw_params = [
        4.0,
        2.0,
        5.0,
        land_right[0],
        land_right[1],
        0.0,
        0.0,
        20.0,
        0.0,
        20.0,
        12.0,
        0.0,
        12.0,
    ];
    let cw_params = [
        4.0,
        2.0,
        5.0,
        land_right[0],
        land_right[1],
        0.0,
        0.0,
        0.0,
        12.0,
        20.0,
        12.0,
        20.0,
        0.0,
    ];

    let mut t_ccw = MarkupTessellation::default();
    let mut t_cw = MarkupTessellation::default();
    assert!(tessellate_markup(
        MarkupKind::RevCloudLeader,
        &ccw_params,
        &mut t_ccw
    ));
    assert!(tessellate_markup(
        MarkupKind::RevCloudLeader,
        &cw_params,
        &mut t_cw
    ));
    assert_eq!(t_ccw.lines.len(), t_cw.lines.len());
    assert_eq!(t_ccw.fills.len(), 6);
    assert_eq!(t_cw.fills.len(), 6);
    // 4 cloud vertices + 1 move grip + 1 landing grip = 6 grips
    assert_eq!(t_ccw.grips.len(), 6 * 4);
    assert_eq!(t_cw.grips.len(), 6 * 4);

    // Both CW and CCW clouds must bulge outward beyond [0, 20] x [0, 12]
    let min_x_cw = t_cw
        .lines
        .as_chunks::<4>()
        .0
        .iter()
        .map(|s| s[0].min(s[2]))
        .fold(f64::INFINITY, f64::min);
    let min_y_cw = t_cw
        .lines
        .as_chunks::<4>()
        .0
        .iter()
        .map(|s| s[1].min(s[3]))
        .fold(f64::INFINITY, f64::min);
    assert!(
        min_x_cw < -0.5,
        "CW polygonal cloud-leader must bulge left: {min_x_cw}"
    );
    assert!(
        min_y_cw < -0.5,
        "CW polygonal cloud-leader must bulge down: {min_y_cw}"
    );

    // Shoulder extends +X when land_x >= centroid_x (30 >= 10)
    let n = t_ccw.lines.len();
    assert_eq!(&t_ccw.lines[n - 4..n], &[30.0, 15.0, 35.0, 15.0]);

    // Shoulder flips to -X when land_x < centroid_x (-10 < 10)
    let mut left_params = ccw_params;
    left_params[3] = -10.0;
    left_params[4] = 6.0;
    let mut t_left = MarkupTessellation::default();
    assert!(tessellate_markup(
        MarkupKind::RevCloudLeader,
        &left_params,
        &mut t_left
    ));
    let nl = t_left.lines.len();
    assert_eq!(&t_left.lines[nl - 4..nl], &[-10.0, 6.0, -15.0, 6.0]);

    // Hit-test vertex grip 0, move grip 4 (centroid 10, 6), and landing grip 5 (30, 15)
    assert!(matches!(
        hit_test_markup(MarkupKind::RevCloudLeader, &ccw_params, [0.0, 0.0], 0.5),
        Some(MarkupHit::Grip { grip_id: 0, .. })
    ));
    assert!(matches!(
        hit_test_markup(MarkupKind::RevCloudLeader, &ccw_params, [10.0, 6.0], 0.5),
        Some(MarkupHit::Grip { grip_id: 4, .. })
    ));
    assert!(matches!(
        hit_test_markup(MarkupKind::RevCloudLeader, &ccw_params, [30.0, 15.0], 0.5),
        Some(MarkupHit::Grip { grip_id: 5, .. })
    ));
    // Hit-test leader line body midway between (20, 12) and (30, 15)
    assert!(matches!(
        hit_test_markup(MarkupKind::RevCloudLeader, &ccw_params, [25.0, 13.5], 0.5),
        Some(MarkupHit::Body { .. })
    ));

    // Grip drag 0 moves vertex 0 only
    let dragged_v0 = apply_grip_drag(MarkupKind::RevCloudLeader, &ccw_params, 0, [-2.0, -3.0]);
    assert_eq!(dragged_v0[5], -2.0);
    assert_eq!(dragged_v0[6], -3.0);
    assert_eq!(dragged_v0[3], 30.0);
    assert_eq!(dragged_v0[4], 15.0);

    // Grip drag 4 (Move) translates both cloud vertices and landing point by (+5, +7)
    let moved_all = apply_grip_drag(MarkupKind::RevCloudLeader, &ccw_params, 4, [15.0, 13.0]);
    assert!((moved_all[3] - 35.0).abs() < 1e-9);
    assert!((moved_all[4] - 22.0).abs() < 1e-9);
    assert!((moved_all[5] - 5.0).abs() < 1e-9);
    assert!((moved_all[6] - 7.0).abs() < 1e-9);
    assert!((moved_all[7] - 25.0).abs() < 1e-9);
    assert!((moved_all[8] - 7.0).abs() < 1e-9);

    // Grip drag 5 (Landing) moves landing point only
    let moved_land = apply_grip_drag(MarkupKind::RevCloudLeader, &ccw_params, 5, [42.0, 25.0]);
    assert_eq!(moved_land[3], 42.0);
    assert_eq!(moved_land[4], 25.0);
    assert_eq!(moved_land[5], 0.0);
    assert_eq!(moved_land[6], 0.0);

    // Invalid arity (len == 10 or len == 12) is rejected cleanly.
    assert!(!tessellate_markup(
        MarkupKind::RevCloudLeader,
        &[4.0, 2.0, 5.0, 0.0, 0.0, 10.0, 0.0, 10.0, 10.0, 0.0],
        &mut t_ccw
    ));
}

#[test]
fn rev_cloud_rejects_degenerate_zero_line_inputs_and_attaches_leader_to_resampled_perimeter() {
    let mut out = MarkupTessellation::default();

    // Zero-width and zero-height RevCloudRect must return false with 0 lines and 0 grips.
    assert!(!tessellate_markup(
        MarkupKind::RevCloudRect,
        &[4.0, 10.0, 0.0, 10.0, 20.0],
        &mut out
    ));
    assert!(out.lines.is_empty() && out.grips.is_empty());
    assert!(!tessellate_markup(
        MarkupKind::RevCloudRect,
        &[4.0, 0.0, 5.0, 20.0, 5.0],
        &mut out
    ));
    assert!(out.lines.is_empty() && out.grips.is_empty());

    // Collapsed 2-unique-point RevCloudPoly must return false with 0 lines and 0 grips.
    assert!(!tessellate_markup(
        MarkupKind::RevCloudPoly,
        &[4.0, 0.0, 0.0, 10.0, 0.0, 10.0, 0.0],
        &mut out
    ));
    assert!(out.lines.is_empty() && out.grips.is_empty());

    // Collapsed 9-param zero-width RevCloudLeader and 11-param collapsed RevCloudLeader return false.
    assert!(!tessellate_markup(
        MarkupKind::RevCloudLeader,
        &[4.0, 2.0, 5.0, 10.0, 0.0, 10.0, 20.0, 30.0, 15.0],
        &mut out
    ));
    assert!(out.lines.is_empty() && out.grips.is_empty());
    assert!(!tessellate_markup(
        MarkupKind::RevCloudLeader,
        &[4.0, 2.0, 5.0, 30.0, 15.0, 0.0, 0.0, 10.0, 0.0, 10.0, 0.0],
        &mut out
    ));
    assert!(out.lines.is_empty() && out.grips.is_empty());

    // Dense freehand RevCloudLeader: leader attachment must lie on the resampled cloud perimeter
    // (tested via a dense loop with a tiny narrow spike removed by arc-length resampling:
    // the leader attaches to the resampled chord instead of floating at the discarded spike tip).
    let mut dense = vec![12.0, 2.0, 5.0, 60.0, 10.0];
    // 20-point dense square [0, 20] x [0, 20] with a tiny 1-unit spike at (25, 10) whose
    // two legs are < 2 units each so resampling smooths across it.
    let loop_pts = [
        [0.0, 0.0],
        [4.0, 0.0],
        [8.0, 0.0],
        [12.0, 0.0],
        [16.0, 0.0],
        [20.0, 0.0],
        [20.0, 4.0],
        [20.0, 8.0],
        [20.0, 9.5],
        [23.0, 10.0],
        [20.0, 10.5],
        [20.0, 12.0],
        [20.0, 16.0],
        [20.0, 20.0],
        [16.0, 20.0],
        [12.0, 20.0],
        [8.0, 20.0],
        [4.0, 20.0],
        [0.0, 20.0],
        [0.0, 15.0],
        [0.0, 10.0],
        [0.0, 5.0],
    ];
    for p in loop_pts {
        dense.push(p[0]);
        dense.push(p[1]);
    }
    assert!(tessellate_markup(
        MarkupKind::RevCloudLeader,
        &dense,
        &mut out
    ));
    // Second-to-last segment is leader (attach -> land), last segment is shoulder (land -> land+dx).
    let n = out.lines.len();
    assert!(n >= 8);
    let attach = [out.lines[n - 8], out.lines[n - 7]];
    let land = [out.lines[n - 6], out.lines[n - 5]];
    assert!((land[0] - 60.0).abs() < 1e-9 && (land[1] - 10.0).abs() < 1e-9);
    // The discarded spike tip at x=23.0 was smoothed out by resampling; attach.x must be < 22.0
    // (on the rendered resampled perimeter, not floating out at x=23.0).
    assert!(
        attach[0] < 22.0,
        "leader attach should meet resampled cloud perimeter (not discarded spike x=23.0), got attach={attach:?}"
    );
}

#[test]
fn plain_text_borderless_emits_zero_lines_and_fills_while_preserving_hit_and_grips() {
    let params = [512_000.0, 3_450_000.0, 512_040.0, 3_450_016.0, 0.0];
    let mut out = MarkupTessellation::default();
    assert!(tessellate_markup(MarkupKind::Text, &params, &mut out));
    assert_eq!(
        out.lines.len(),
        0,
        "borderless text must emit 0 border lines"
    );
    assert_eq!(
        out.fills.len(),
        0,
        "borderless text must emit 0 fill triangles"
    );
    assert_eq!(out.grips.len(), 3 * 4, "borderless text must keep 3 grips");

    // WASM engine matches native
    let mut engine = WasmMarkupEngine::new();
    assert!(engine.tessellate(MarkupKind::Text as u8, &params));
    assert!(engine.take_lines().is_empty());
    assert!(engine.take_fills().is_empty());
    assert_eq!(engine.take_grips().len(), 3 * 4);

    // Interior box hit-test works even with 0 lines and 0 fills
    assert_eq!(
        hit_test_markup(MarkupKind::Text, &params, [512_010.0, 3_450_008.0], 0.5),
        Some(MarkupHit::Body { dist: 0.0 })
    );
    // Corner & move grips hit cleanly
    assert!(matches!(
        hit_test_markup(MarkupKind::Text, &params, [512_000.0, 3_450_000.0], 0.5),
        Some(MarkupHit::Grip { grip_id: 0, .. })
    ));
    assert!(matches!(
        hit_test_markup(MarkupKind::Text, &params, [512_020.0, 3_450_008.0], 0.5),
        Some(MarkupHit::Grip { grip_id: 2, .. })
    ));
    // Grip drag preserves params[4] == 0.0
    let moved = apply_grip_drag(MarkupKind::Text, &params, 2, [512_030.0, 3_450_018.0]);
    assert_eq!(moved[4], 0.0);
    assert!((moved[0] - 512_010.0).abs() < 1e-9);
    assert!((moved[1] - 3_450_010.0).abs() < 1e-9);

    // Historical bordered text (params[4] != 0.0) stays backward-compatible
    let bordered = [0.0, 0.0, 20.0, 10.0, 1.0];
    assert!(tessellate_markup(MarkupKind::Text, &bordered, &mut out));
    assert_eq!(out.lines.len(), 4 * 4);
    assert_eq!(out.fills.len(), 2 * 6);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn prop_dense_freehand_closed_cloud_cw_ccw_bulge_outward_equivalently(
        cx in -500.0f64..500.0,
        cy in -500.0f64..500.0,
        r in 20.0f64..120.0,
        chord in 6.0f64..20.0,
    ) {
        let count = 36usize;
        let mut ccw = Vec::with_capacity(1 + count * 2);
        let mut cw = Vec::with_capacity(1 + count * 2);
        ccw.push(chord);
        cw.push(chord);
        for i in 0..count {
            let ang = core::f64::consts::TAU * (i as f64) / (count as f64);
            ccw.push(cx + r * ang.cos());
            ccw.push(cy + r * ang.sin());
        }
        for i in (0..count).rev() {
            let ang = core::f64::consts::TAU * (i as f64) / (count as f64);
            cw.push(cx + r * ang.cos());
            cw.push(cy + r * ang.sin());
        }
        let mut t_ccw = MarkupTessellation::default();
        let mut t_cw = MarkupTessellation::default();
        prop_assert!(tessellate_markup(MarkupKind::RevCloudPoly, &ccw, &mut t_ccw));
        prop_assert!(tessellate_markup(MarkupKind::RevCloudPoly, &cw, &mut t_cw));
        prop_assert_eq!(t_ccw.lines.len(), t_cw.lines.len());
        let max_x_cw = t_cw.lines.as_chunks::<4>().0.iter().map(|s| s[0].max(s[2])).fold(f64::NEG_INFINITY, f64::max);
        let min_x_cw = t_cw.lines.as_chunks::<4>().0.iter().map(|s| s[0].min(s[2])).fold(f64::INFINITY, f64::min);
        let max_y_cw = t_cw.lines.as_chunks::<4>().0.iter().map(|s| s[1].max(s[3])).fold(f64::NEG_INFINITY, f64::max);
        let min_y_cw = t_cw.lines.as_chunks::<4>().0.iter().map(|s| s[1].min(s[3])).fold(f64::INFINITY, f64::min);
        prop_assert!(max_x_cw > cx + r);
        prop_assert!(min_x_cw < cx - r);
        prop_assert!(max_y_cw > cy + r);
        prop_assert!(min_y_cw < cy - r);
    }
}
