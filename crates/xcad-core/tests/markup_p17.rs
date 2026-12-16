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
