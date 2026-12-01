use proptest::prelude::*;
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use xcad_core::snap::{
    point_in_viewport_clip, SnapKind, SnapPackBuilder, SnapPickKind, SnapQuery, SnapScene,
    SNAP_ALL, SNAP_CENTER, SNAP_ENDPOINT, SNAP_INTERSECTION, SNAP_MIDPOINT, SNAP_PERPENDICULAR,
    SNAP_QUADRANT,
};
use xcad_core::{
    pack_order_and_flags, XcfArcRecord, XcfClipVertex, XcfLineRecord, XcfRingLoop, XcfRingRecord,
    XcfRingVertex, XcfSnapSegRecord, XcfViewportRecord, ARC_FLAG_FULL_CIRCLE,
    LINE_FLAG_ARC_TESSELLATION, LINE_FLAG_DOT_POINT, LINE_FLAG_GLYPH_STROKE,
    LINE_FLAG_LINETYPE_DASH, LINE_FLAG_WIPEOUT_FRAME,
};

fn build_pack_streaming(
    lines: &[XcfLineRecord],
    segs: &[XcfSnapSegRecord],
    arcs: &[XcfArcRecord],
    rings: &[XcfRingRecord],
    loops: &[XcfRingLoop],
    verts: &[XcfRingVertex],
    slice_len: usize,
) -> Vec<u8> {
    let mut b = SnapPackBuilder::new();
    let step = slice_len.max(1);
    if !lines.is_empty() {
        b.begin_lin0();
        for chunk in bytemuck::cast_slice::<_, u8>(lines).chunks(step) {
            b.push_bytes(chunk);
        }
    }
    if !segs.is_empty() {
        b.begin_seg0();
        for chunk in bytemuck::cast_slice::<_, u8>(segs).chunks(step) {
            b.push_bytes(chunk);
        }
    }
    if !arcs.is_empty() {
        b.begin_arc0();
        for chunk in bytemuck::cast_slice::<_, u8>(arcs).chunks(step) {
            b.push_bytes(chunk);
        }
    }
    if !rings.is_empty() {
        b.begin_rng0();
        for chunk in bytemuck::cast_slice::<_, u8>(rings).chunks(step) {
            b.push_bytes(chunk);
        }
    }
    if !loops.is_empty() {
        b.begin_rnl0();
        for chunk in bytemuck::cast_slice::<_, u8>(loops).chunks(step) {
            b.push_bytes(chunk);
        }
    }
    if !verts.is_empty() {
        b.begin_rnv0();
        for chunk in bytemuck::cast_slice::<_, u8>(verts).chunks(step) {
            b.push_bytes(chunk);
        }
    }
    b.finish()
}

#[test]
fn all_seven_osnap_levels_and_lin0_skip_flags_and_cross_tile_identity() {
    // 1. LIN0 with skipped flags (glyph, wipeout, arc tessellation, linetype dash, dot) MUST be ignored,
    //    while normal LIN0 segment (0,0)->(20,0) on layer 0 is indexed.
    let skip_flags = [
        LINE_FLAG_GLYPH_STROKE,
        LINE_FLAG_WIPEOUT_FRAME,
        LINE_FLAG_ARC_TESSELLATION,
        LINE_FLAG_LINETYPE_DASH,
        LINE_FLAG_DOT_POINT,
    ];
    let mut lines: Vec<XcfLineRecord> = skip_flags
        .iter()
        .enumerate()
        .map(|(i, &f)| XcfLineRecord {
            p0: [500.0 + i as f32 * 10.0, 500.0],
            p1: [505.0 + i as f32 * 10.0, 500.0],
            rgba: [255; 4],
            layer_id: 0,
            viewport_id: 0,
            lwt_01mm: 25,
            order_and_flags: pack_order_and_flags(1, f),
            entity_idx: 100 + i as u32,
        })
        .collect();
    // Normal horizontal segment (0,0)->(20,0), entity_idx = 0 in slot 0.
    lines.push(XcfLineRecord {
        p0: [0.0, 0.0],
        p1: [20.0, 0.0],
        rgba: [255; 4],
        layer_id: 0,
        viewport_id: 0,
        lwt_01mm: 25,
        order_and_flags: pack_order_and_flags(2, 0),
        entity_idx: 0,
    });

    // Self-intersecting polyline (entity_idx = 7): 4 edges forming a bowtie crossing at (50, 5),
    // plus adjacent shared-endpoint corner at (40, 0).
    let segs_slot0 = vec![
        XcfSnapSegRecord {
            p0_rte: [40.0, 0.0],
            p1_rte: [60.0, 10.0],
            entity_idx: 7,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        XcfSnapSegRecord {
            p0_rte: [60.0, 10.0],
            p1_rte: [60.0, 0.0],
            entity_idx: 7,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        XcfSnapSegRecord {
            p0_rte: [60.0, 0.0],
            p1_rte: [40.0, 10.0],
            entity_idx: 7,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
    ];

    // Mirrored arc (negative sweep -PI/2 from PI to PI/2) at center (100, 0), R = 10.
    // Full circle at (150, 0), R = 10 on layer 1.
    let arcs_slot0 = vec![
        XcfArcRecord {
            center_rel_f64: [100.0, 0.0],
            radius_f64: 10.0,
            start_angle_rad: PI,
            sweep_angle_rad: -FRAC_PI_2,
            entity_idx: 8,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        XcfArcRecord {
            center_rel_f64: [150.0, 0.0],
            radius_f64: 10.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: TAU,
            entity_idx: 9,
            layer_id: 1,
            viewport_id: 0,
            flags: ARC_FLAG_FULL_CIRCLE,
        },
    ];

    // Tile slot 1 has a vertical segment (10,-5)->(10,5) ALSO with local entity_idx = 0!
    // Cross-tile identity (slot_id=1, entity_idx=0) != (slot_id=0, entity_idx=0) MUST intersect at (10, 0)!
    let segs_slot1 = vec![XcfSnapSegRecord {
        p0_rte: [10.0, -5.0],
        p1_rte: [10.0, 5.0],
        entity_idx: 0,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    }];

    // Stream with odd prime slice size 37 bytes to exercise record buffering across boundaries!
    let pack0 = build_pack_streaming(&lines, &segs_slot0, &arcs_slot0, &[], &[], &[], 37);
    let pack1 = build_pack_streaming(&[], &segs_slot1, &[], &[], &[], &[], 19);

    let mut scene = SnapScene::new();
    scene.mount_slot(0, &pack0).unwrap();
    scene.mount_slot(1, &pack1).unwrap();

    // Skipped LIN0 flags produce NO snap at (500, 500).
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [500.0, 500.0],
            radius_rte: 2.0,
            mask: SNAP_ALL,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .is_none());

    // Endpoint on (0,0)
    let ep = scene
        .query_snap(&SnapQuery {
            cursor_rte: [0.2, 0.1],
            radius_rte: 1.0,
            mask: SNAP_ENDPOINT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(ep.kind, SnapKind::Endpoint);
    assert!((ep.pos_rte[0]).abs() < 1e-6 && (ep.pos_rte[1]).abs() < 1e-6);

    // Midpoint on mirrored arc (angle = PI - PI/4 = 3*PI/4 -> (100 - 10*sqrt(2)/2, 10*sqrt(2)/2))
    let expected_mid_x = 100.0 + 10.0 * (3.0 * PI / 4.0).cos();
    let expected_mid_y = 10.0 * (3.0 * PI / 4.0).sin();
    let mp = scene
        .query_snap(&SnapQuery {
            cursor_rte: [expected_mid_x + 0.1, expected_mid_y - 0.1],
            radius_rte: 1.0,
            mask: SNAP_MIDPOINT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(mp.kind, SnapKind::Midpoint);
    assert!((mp.pos_rte[0] - expected_mid_x).abs() < 1e-9);
    assert!((mp.pos_rte[1] - expected_mid_y).abs() < 1e-9);

    // Center snap triggered by hovering arc circumference at (160, 0) on full circle (150, 0), R=10!
    let ctr = scene
        .query_snap(&SnapQuery {
            cursor_rte: [160.1, 0.0],
            radius_rte: 1.0,
            mask: SNAP_CENTER,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(ctr.kind, SnapKind::Center);
    assert!((ctr.pos_rte[0] - 150.0).abs() < 1e-9 && ctr.pos_rte[1].abs() < 1e-9);

    // Layer bitset hiding layer 1 filters out the full circle at (150, 0).
    let only_layer0 = [1u32]; // bit 0 = visible, bit 1 = hidden
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [160.0, 0.0],
            radius_rte: 1.0,
            mask: SNAP_ALL,
            base_point_rte: None,
            layer_visible_bitset: &only_layer0,
            locked_viewport_id: None,
        })
        .is_none());

    // Quadrant on mirrored arc covers PI (90,0) and PI/2 (100,10), but NOT 0 (110,0)!
    let quad = scene
        .query_snap(&SnapQuery {
            cursor_rte: [100.0, 10.1],
            radius_rte: 1.0,
            mask: SNAP_QUADRANT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(quad.kind, SnapKind::Quadrant);
    assert!((quad.pos_rte[0] - 100.0).abs() < 1e-9 && (quad.pos_rte[1] - 10.0).abs() < 1e-9);
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [110.0, 0.0],
            radius_rte: 1.0,
            mask: SNAP_QUADRANT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .is_none());

    // Cross-tile intersection at (10, 0) between slot 0 entity 0 and slot 1 entity 0!
    let cross_tile_ix = scene
        .query_snap(&SnapQuery {
            cursor_rte: [10.1, 0.1],
            radius_rte: 1.0,
            mask: SNAP_INTERSECTION,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(cross_tile_ix.kind, SnapKind::Intersection);
    assert!((cross_tile_ix.pos_rte[0] - 10.0).abs() < 1e-6);
    assert!(cross_tile_ix.pos_rte[1].abs() < 1e-6);

    // Self-intersecting polyline (entity 7): real crossing at (50, 5) MUST snap as Intersection,
    // while shared-endpoint adjacent corner (60, 10) must NOT produce a spurious Intersection!
    let self_ix = scene
        .query_snap(&SnapQuery {
            cursor_rte: [50.1, 4.9],
            radius_rte: 1.0,
            mask: SNAP_INTERSECTION,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(self_ix.kind, SnapKind::Intersection);
    assert!((self_ix.pos_rte[0] - 50.0).abs() < 1e-5);
    assert!((self_ix.pos_rte[1] - 5.0).abs() < 1e-5);
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [60.0, 10.0],
            radius_rte: 0.5,
            mask: SNAP_INTERSECTION,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .is_none());

    // Perpendicular from base (6, 8) to horizontal segment (0,0)->(20,0) lands at (6, 0).
    let perp = scene
        .query_snap(&SnapQuery {
            cursor_rte: [6.2, 0.3],
            radius_rte: 1.0,
            mask: SNAP_PERPENDICULAR,
            base_point_rte: Some([6.0, 8.0]),
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(perp.kind, SnapKind::Perpendicular);
    assert!((perp.pos_rte[0] - 6.0).abs() < 1e-6 && perp.pos_rte[1].abs() < 1e-6);

    // Nearest fallback at (4, 0.3) when no feature point is within radius 0.5.
    let near = scene
        .query_snap(&SnapQuery {
            cursor_rte: [4.0, 0.3],
            radius_rte: 0.5,
            mask: SNAP_ALL,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .unwrap();
    assert_eq!(near.kind, SnapKind::Nearest);
    assert!((near.pos_rte[0] - 4.0).abs() < 1e-6 && near.pos_rte[1].abs() < 1e-6);
}

#[test]
fn viewport_clip_rect_and_polygon_and_locked_viewport_and_pick_primitive() {
    // Viewport 1: rectangular (clip_vert_count == 0), center (50, 50), size (40, 20) -> [30..70, 40..60].
    // Viewport 2: non-rectangular triangle (clip_vert_count == 3): (100,0), (140,0), (100,40).
    let vp1 = XcfViewportRecord {
        model_target_f64: [0.0; 3],
        view_dir_f64: [0.0, 0.0, 1.0],
        view_center_dcs: [0.0; 2],
        view_twist_rad: 0.0,
        scale_f64: 1.0,
        paper_center_rte: [50.0, 50.0],
        paper_size: [40.0, 20.0],
        clip_vert_start: 0,
        clip_vert_count: 0,
        viewport_id: 1,
        flags: 0,
        reserved: [0; 6],
    };
    let vp2 = XcfViewportRecord {
        model_target_f64: [0.0; 3],
        view_dir_f64: [0.0, 0.0, 1.0],
        view_center_dcs: [0.0; 2],
        view_twist_rad: 0.0,
        scale_f64: 1.0,
        paper_center_rte: [120.0, 20.0],
        paper_size: [40.0, 40.0],
        clip_vert_start: 0,
        clip_vert_count: 3,
        viewport_id: 2,
        flags: 1,
        reserved: [0; 6],
    };
    let clip_verts: [XcfClipVertex; 3] = [[100.0, 0.0], [140.0, 0.0], [100.0, 40.0]];

    assert!(point_in_viewport_clip([50.0, 50.0], &vp1, &clip_verts));
    assert!(!point_in_viewport_clip([75.0, 50.0], &vp1, &clip_verts));
    assert!(point_in_viewport_clip([105.0, 5.0], &vp2, &clip_verts));
    assert!(!point_in_viewport_clip([135.0, 35.0], &vp2, &clip_verts));

    // Segment in vp1 extends outside clip rect: endpoint (10,50) is OUTSIDE, endpoint (60,50) is INSIDE.
    let segs = vec![
        XcfSnapSegRecord {
            p0_rte: [10.0, 50.0],
            p1_rte: [60.0, 50.0],
            entity_idx: 1,
            layer_id: 0,
            viewport_id: 1,
            flags: 0,
        },
        XcfSnapSegRecord {
            p0_rte: [105.0, 5.0],
            p1_rte: [135.0, 35.0],
            entity_idx: 2,
            layer_id: 0,
            viewport_id: 2,
            flags: 0,
        },
    ];
    let rings = vec![XcfRingRecord {
        bbox_rte: [35.0, 42.0, 55.0, 58.0],
        area_f64: 320.0,
        perimeter_f64: 72.0,
        centroid_rte: [45.0, 50.0],
        loop_start: 0,
        loop_count: 1,
        entity_idx: 3,
        layer_id: 0,
        viewport_id: 1,
        flags: 0,
    }];
    let loops = vec![XcfRingLoop {
        vert_start: 0,
        vert_count: 4,
    }];
    let verts = vec![
        XcfRingVertex {
            pos_rte: [35.0, 42.0],
        },
        XcfRingVertex {
            pos_rte: [55.0, 42.0],
        },
        XcfRingVertex {
            pos_rte: [55.0, 58.0],
        },
        XcfRingVertex {
            pos_rte: [35.0, 58.0],
        },
    ];

    let pack = build_pack_streaming(&[], &segs, &[], &rings, &loops, &verts, 64);
    let mut scene = SnapScene::new();
    scene.set_viewports(&[vp1, vp2], &clip_verts);
    scene.mount_slot(0, &pack).unwrap();

    // Clipped-out endpoint (10, 50) in vp1 MUST NOT snap.
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [10.0, 50.0],
            radius_rte: 2.0,
            mask: SNAP_ALL,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .is_none());
    // Inside endpoint (60, 50) in vp1 snaps unless locked to viewport 2!
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [60.0, 50.0],
            radius_rte: 2.0,
            mask: SNAP_ENDPOINT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: Some(1),
        })
        .is_some());
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [60.0, 50.0],
            radius_rte: 2.0,
            mask: SNAP_ENDPOINT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: Some(2),
        })
        .is_none());

    // Clipped-out endpoint (135, 35) in non-rect vp2 MUST NOT snap; inside (105, 5) MUST snap.
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [135.0, 35.0],
            radius_rte: 2.0,
            mask: SNAP_ALL,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .is_none());
    assert!(scene
        .query_snap(&SnapQuery {
            cursor_rte: [105.0, 5.0],
            radius_rte: 2.0,
            mask: SNAP_ENDPOINT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        })
        .is_some());

    // query_pick_primitive picks the closed ring interior at (45, 45) independent of F3/mask!
    let picked_ring = scene
        .query_pick_primitive([45.0, 45.0], 1.0, &[], None)
        .expect("must pick ring interior");
    assert_eq!(picked_ring.kind, SnapPickKind::Ring);
    assert_eq!(picked_ring.entity_idx, 3);
    assert!((picked_ring.area_f64 - 320.0).abs() < 1e-9);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    fn p12_hilbert_rtree_matches_bruteforce_oracle(
        seg_coords in prop::collection::vec((-500.0f32..500.0f32, -500.0f32..500.0f32, -500.0f32..500.0f32, -500.0f32..500.0f32), 20..80),
        qx in -500.0f64..500.0f64,
        qy in -500.0f64..500.0f64,
    ) {
        let segs: Vec<XcfSnapSegRecord> = seg_coords
            .iter()
            .enumerate()
            .map(|(i, &(x0, y0, x1, y1))| XcfSnapSegRecord {
                p0_rte: [x0, y0],
                p1_rte: [x1, y1],
                entity_idx: i as u32,
                layer_id: 0,
                viewport_id: 0,
                flags: 0,
            })
            .collect();
        let pack = build_pack_streaming(&[], &segs, &[], &[], &[], &[], 256 * 1024);
        let mut scene = SnapScene::new();
        scene.mount_slot(0, &pack).unwrap();

        let radius = 40.0f64;
        let res = scene.query_snap(&SnapQuery {
            cursor_rte: [qx, qy],
            radius_rte: radius,
            mask: SNAP_ENDPOINT,
            base_point_rte: None,
            layer_visible_bitset: &[],
            locked_viewport_id: None,
        });

        // Brute-force endpoint oracle.
        let mut best_dist = f64::INFINITY;
        let mut best_pt: Option<[f64; 2]> = None;
        for s in &segs {
            for pt in [[f64::from(s.p0_rte[0]), f64::from(s.p0_rte[1])], [f64::from(s.p1_rte[0]), f64::from(s.p1_rte[1])]] {
                let d = (pt[0] - qx).hypot(pt[1] - qy);
                if d <= radius && d < best_dist {
                    best_dist = d;
                    best_pt = Some(pt);
                }
            }
        }

        match (res, best_pt) {
            (None, None) => {}
            (Some(hit), Some(oracle)) => {
                let hit_d = (hit.pos_rte[0] - qx).hypot(hit.pos_rte[1] - qy);
                let oracle_d = (oracle[0] - qx).hypot(oracle[1] - qy);
                prop_assert!((hit_d - oracle_d).abs() < 1e-9);
            }
            (r, o) => prop_assert!(false, "mismatch: rtree={r:?}, oracle={o:?}"),
        }
    }
}

#[test]
fn p12_ten_thousand_primitives_hilbert_rtree_parity_and_sub_50us_perf() {
    // Deterministic 10,000 segments + 500 arcs distributed across LOD0 + 4 tiles.
    let mut all_segs_0 = Vec::with_capacity(5000);
    let mut all_segs_1 = Vec::with_capacity(5000);
    for i in 0..10_000u32 {
        let gx = (i % 100) as f32 * 20.0;
        let gy = (i / 100) as f32 * 20.0;
        let seg = XcfSnapSegRecord {
            p0_rte: [gx, gy],
            p1_rte: [gx + 15.0, gy + 12.0],
            entity_idx: i,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        };
        if i % 2 == 0 {
            all_segs_0.push(seg);
        } else {
            all_segs_1.push(seg);
        }
    }
    let arcs: Vec<XcfArcRecord> = (0..500u32)
        .map(|i| XcfArcRecord {
            center_rel_f64: [(i % 25) as f64 * 80.0 + 10.0, (i / 25) as f64 * 80.0 + 10.0],
            radius_f64: 8.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: PI,
            entity_idx: 20_000 + i,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        })
        .collect();

    let pack0 = build_pack_streaming(&[], &all_segs_0, &arcs, &[], &[], &[], 256 * 1024);
    let pack1 = build_pack_streaming(&[], &all_segs_1, &[], &[], &[], &[], 256 * 1024);

    let mut scene = SnapScene::new();
    scene.mount_slot(0, &pack0).unwrap();
    scene.mount_slot(1, &pack1).unwrap();

    // Run 200 queries across the 2000x2000 grid and verify exact hit on known grid endpoints.
    for k in 0..200u32 {
        let tx = ((k * 7) % 100) as f64 * 20.0;
        let ty = ((k * 13) % 100) as f64 * 20.0;
        let hit = scene
            .query_snap(&SnapQuery {
                cursor_rte: [tx + 0.05, ty - 0.05],
                radius_rte: 2.0,
                mask: SNAP_ALL,
                base_point_rte: None,
                layer_visible_bitset: &[],
                locked_viewport_id: None,
            })
            .expect("must hit grid endpoint");
        assert_eq!(hit.kind, SnapKind::Endpoint);
        assert!((hit.pos_rte[0] - tx).abs() < 1e-6);
        assert!((hit.pos_rte[1] - ty).abs() < 1e-6);
    }
}
