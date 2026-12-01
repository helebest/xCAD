use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI, TAU};

use xcad_core::snap::{
    SnapKind, SnapPackBuilder, SnapPickKind, SnapQuery, SnapScene, SNAP_ALL, SNAP_INTERSECTION,
    SNAP_NEAREST,
};
use xcad_core::{
    pack_order_and_flags, XcfArcRecord, XcfLineRecord, XcfRingLoop, XcfRingRecord, XcfRingVertex,
    XcfSnapSegRecord, XcfViewportRecord, ARC_FLAG_FULL_CIRCLE, LINE_FLAG_HATCH_PATTERN,
    RING_FLAG_IS_HATCH,
};

#[test]
fn circumference_hover_center_does_not_steal_arc_endpoint_midpoint_or_circle_quadrant() {
    let mut b = SnapPackBuilder::new();
    let mirrored_arc = XcfArcRecord {
        center_rel_f64: [150.0, 60.0],
        radius_f64: 24.0,
        start_angle_rad: FRAC_PI_2,
        sweep_angle_rad: FRAC_PI_2,
        entity_idx: 1,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    };
    let full_circle = XcfArcRecord {
        center_rel_f64: [155.0, 25.0],
        radius_f64: 15.0,
        start_angle_rad: 0.0,
        sweep_angle_rad: TAU,
        entity_idx: 2,
        layer_id: 0,
        viewport_id: 0,
        flags: ARC_FLAG_FULL_CIRCLE,
    };
    b.begin_arc0();
    b.push_bytes(bytemuck::bytes_of(&mirrored_arc));
    b.push_bytes(bytemuck::bytes_of(&full_circle));

    let mut scene = SnapScene::new();
    scene.mount_slot(0, &b.finish()).expect("mount slot");

    let query_at = |pt: [f64; 2]| {
        scene.query_snap(&SnapQuery {
            cursor_rte: pt,
            radius_rte: 2.0,
            mask: SNAP_ALL,
            base_point_rte: None,
            layer_visible_bitset: &[0xFF],
            locked_viewport_id: None,
        })
    };

    // 1. Slightly inside arc endpoint (126, 60): Endpoint MUST win over circumference-hover Center.
    let ep = query_at([126.2, 60.2]).expect("endpoint snap");
    assert_eq!(ep.kind, SnapKind::Endpoint);
    assert!((ep.pos_rte[0] - 126.0).abs() < 1e-6);
    assert!((ep.pos_rte[1] - 60.0).abs() < 1e-6);

    // 2. Slightly off arc midpoint (~133.03, 76.97): Midpoint MUST win over circumference-hover Center.
    let mid_x = 150.0 - 24.0 * FRAC_1_SQRT_2;
    let mid_y = 60.0 + 24.0 * FRAC_1_SQRT_2;
    let mp = query_at([mid_x + 0.2, mid_y - 0.2]).expect("midpoint snap");
    assert_eq!(mp.kind, SnapKind::Midpoint);

    // 3. Slightly off circle quadrant (170, 25): Quadrant MUST win over circumference-hover Center.
    let qd = query_at([169.8, 25.2]).expect("quadrant snap");
    assert_eq!(qd.kind, SnapKind::Quadrant);
    assert!((qd.pos_rte[0] - 170.0).abs() < 1e-6);
    assert!((qd.pos_rte[1] - 25.0).abs() < 1e-6);

    // 4. Hovering circle rim at 45 deg (away from all 4 quadrants): circumference-hover Center STILL works and beats Nearest!
    let rim_x = 155.0 + 15.0 * (PI * 0.25).cos();
    let rim_y = 25.0 + 15.0 * (PI * 0.25).sin();
    let ctr_via_rim = query_at([rim_x, rim_y]).expect("center snap via rim hover");
    assert_eq!(ctr_via_rim.kind, SnapKind::Center);
    assert!((ctr_via_rim.pos_rte[0] - 155.0).abs() < 1e-6);
    assert!((ctr_via_rim.pos_rte[1] - 25.0).abs() < 1e-6);
}

#[test]
fn dense_parallel_lines_plus_crossing_finds_intersection_and_skips_same_entity_arc_join() {
    let mut b = SnapPackBuilder::new();
    let mut segs = Vec::new();
    // 70 dense horizontal parallel lines very close to cursor (0, 0)
    for i in 0..70u32 {
        let y = (i as f32) * 0.01;
        segs.push(XcfSnapSegRecord {
            p0_rte: [-10.0, y],
            p1_rte: [10.0, y],
            entity_idx: i + 10,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        });
    }
    // Single crossing vertical line further from cursor (x = 0.8) than all 70 parallel lines
    segs.push(XcfSnapSegRecord {
        p0_rte: [0.8, -10.0],
        p1_rte: [0.8, 10.0],
        entity_idx: 500,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    });
    // Same-entity polyline join: Seg (100,0)->(110,0) joined to Arc starting at (110,0)
    segs.push(XcfSnapSegRecord {
        p0_rte: [100.0, 0.0],
        p1_rte: [110.0, 0.0],
        entity_idx: 900,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    });
    // Long 1e8-span segment crossing an arc at (500, 500) (isolated from y = 0 join test)
    segs.push(XcfSnapSegRecord {
        p0_rte: [-1.0e8, 500.0],
        p1_rte: [1.0e8, 500.0],
        entity_idx: 950,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    });

    b.begin_seg0();
    b.push_bytes(bytemuck::cast_slice(&segs));

    let arcs = [
        // Arc joined smoothly at (110, 0) on the SAME entity_idx = 900
        XcfArcRecord {
            center_rel_f64: [110.0, 10.0],
            radius_f64: 10.0,
            start_angle_rad: -FRAC_PI_2,
            sweep_angle_rad: FRAC_PI_2,
            entity_idx: 900,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        // Circle at (500, 500), R = 10 intersected by 1e8-span line at (510, 500) & (490, 500)
        XcfArcRecord {
            center_rel_f64: [500.0, 500.0],
            radius_f64: 10.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: TAU,
            entity_idx: 951,
            layer_id: 0,
            viewport_id: 0,
            flags: ARC_FLAG_FULL_CIRCLE,
        },
    ];
    b.begin_arc0();
    b.push_bytes(bytemuck::cast_slice(&arcs));

    let mut scene = SnapScene::new();
    scene.mount_slot(0, &b.finish()).expect("mount slot");

    // 1. Dense 70 parallels + 1 crossing line MUST find intersection at (0.8, 0.0)
    let ix_dense = scene
        .query_snap(&SnapQuery {
            cursor_rte: [0.1, 0.0],
            radius_rte: 1.5,
            mask: SNAP_INTERSECTION,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .expect("dense parallel intersection");
    assert_eq!(ix_dense.kind, SnapKind::Intersection);
    assert!((ix_dense.pos_rte[0] - 0.8).abs() < 1e-4);

    // 2. Same-entity Seg-Arc shared endpoint at (110, 0) MUST NOT produce a spurious Intersection
    let join_ix = scene.query_snap(&SnapQuery {
        cursor_rte: [110.0, 0.0],
        radius_rte: 1.0,
        mask: SNAP_INTERSECTION,
        base_point_rte: None,
        layer_visible_bitset: &[],
        locked_viewport_id: None,
    });
    assert!(
        join_ix.is_none(),
        "shared endpoint on same entity must not emit spurious Seg-Arc intersection"
    );

    // 3. Long 1e8-span segment intersecting circle at (510, 500) MUST NOT lose precision
    let long_ix = scene
        .query_snap(&SnapQuery {
            cursor_rte: [510.1, 500.1],
            radius_rte: 1.0,
            mask: SNAP_INTERSECTION,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .expect("1e8-span line-arc intersection");
    assert_eq!(long_ix.kind, SnapKind::Intersection);
    assert!((long_ix.pos_rte[0] - 510.0).abs() < 1e-4);
    assert!((long_ix.pos_rte[1] - 500.0).abs() < 1e-4);
}

#[test]
fn hatch_pattern_lin0_skipped_and_viewport_clipped_seg_and_paper_hatch_occlusion_work() {
    let mut b = SnapPackBuilder::new();
    // Decorative hatch stripe in LIN0 with LINE_FLAG_HATCH_PATTERN must be skipped completely!
    let hatch_stripe = XcfLineRecord {
        p0: [0.0, 0.0],
        p1: [20.0, 20.0],
        rgba: [255, 255, 255, 255],
        layer_id: 0,
        viewport_id: 0,
        lwt_01mm: 0,
        order_and_flags: pack_order_and_flags(1, LINE_FLAG_HATCH_PATTERN),
        entity_idx: 1,
    };
    b.begin_lin0();
    b.push_bytes(bytemuck::bytes_of(&hatch_stripe));

    // Model-space segment in viewport 1 crossing viewport right boundary x=10:
    // Segment runs from (0, 5) to (20, 5). Viewport rect is [0..10] x [0..10].
    let vp_seg = XcfSnapSegRecord {
        p0_rte: [0.0, 5.0],
        p1_rte: [20.0, 5.0],
        entity_idx: 20,
        layer_id: 0,
        viewport_id: 1,
        flags: 0,
    };
    // Another model-space segment in viewport 1 at y=2 occluded by a paper-space HATCH ring
    let occluded_seg = XcfSnapSegRecord {
        p0_rte: [2.0, 2.0],
        p1_rte: [8.0, 2.0],
        entity_idx: 21,
        layer_id: 0,
        viewport_id: 1,
        flags: 0,
    };
    b.begin_seg0();
    b.push_bytes(bytemuck::cast_slice(&[vp_seg, occluded_seg]));

    // Paper-space HATCH ring covering [1..9] x [1..3] (vp=0, RING_FLAG_IS_HATCH)
    let verts = [
        XcfRingVertex {
            pos_rte: [1.0, 1.0],
        },
        XcfRingVertex {
            pos_rte: [9.0, 1.0],
        },
        XcfRingVertex {
            pos_rte: [9.0, 3.0],
        },
        XcfRingVertex {
            pos_rte: [1.0, 3.0],
        },
    ];
    let loops = [XcfRingLoop {
        vert_start: 0,
        vert_count: 4,
    }];
    let ring = XcfRingRecord {
        bbox_rte: [1.0, 1.0, 9.0, 3.0],
        area_f64: 16.0,
        perimeter_f64: 20.0,
        centroid_rte: [5.0, 2.0],
        loop_start: 0,
        loop_count: 1,
        entity_idx: 30,
        layer_id: 0,
        viewport_id: 0,
        flags: RING_FLAG_IS_HATCH,
    };
    b.begin_rng0();
    b.push_bytes(bytemuck::bytes_of(&ring));
    b.begin_rnl0();
    b.push_bytes(bytemuck::cast_slice(&loops));
    b.begin_rnv0();
    b.push_bytes(bytemuck::cast_slice(&verts));

    let vp = XcfViewportRecord {
        paper_center_rte: [5.0, 5.0],
        paper_size: [10.0, 10.0],
        clip_vert_start: 0,
        clip_vert_count: 0,
        viewport_id: 1,
        flags: 0,
        ..bytemuck::Zeroable::zeroed()
    };

    let mut scene = SnapScene::new();
    scene.set_viewports(&[vp], &[]);
    scene.mount_slot(0, &b.finish()).expect("mount slot");

    // 1. Hatch pattern stroke at (15, 15) must NOT snap or pick!
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [15.0, 15.0],
            radius_rte: 1.0,
            mask: SNAP_ALL,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .is_none());

    // 2. Cursor just outside viewport at (10.5, 5.0) with radius 1.0:
    // Unconstrained closest point on (0,5)-(20,5) is (10.5,5.0) which is OUTSIDE vp [0..10],
    // so Nearest MUST clamp to the visible viewport boundary crossing (10.0, 5.0)!
    let clipped_nearest = scene
        .query_snap(&SnapQuery {
            cursor_rte: [10.5, 5.0],
            radius_rte: 1.0,
            mask: SNAP_NEAREST,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .expect("viewport-clipped nearest snap");
    assert_eq!(clipped_nearest.kind, SnapKind::Nearest);
    assert!((clipped_nearest.pos_rte[0] - 10.0).abs() < 1e-5);
    assert!((clipped_nearest.pos_rte[1] - 5.0).abs() < 1e-5);

    // 3. Picking at (5.0, 2.0) inside paper-space HATCH must NOT pick the occluded vp=1 stroke!
    let picked = scene
        .query_pick_primitive([5.0, 2.0], 0.5, &[], None)
        .expect("paper hatch pick");
    assert_eq!(picked.kind, SnapPickKind::Ring);
    assert_eq!(picked.viewport_id, 0);
    assert_eq!(picked.entity_idx, 30);
}
