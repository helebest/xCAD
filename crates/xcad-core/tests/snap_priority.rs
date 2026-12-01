use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI, TAU};

use xcad_core::snap::{SnapKind, SnapPackBuilder, SnapQuery, SnapScene, SNAP_ALL};
use xcad_core::{XcfArcRecord, ARC_FLAG_FULL_CIRCLE};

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
