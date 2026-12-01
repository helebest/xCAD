use core::mem::{align_of, offset_of, size_of};
use proptest::prelude::*;
use xcad_core::{
    compute_xcf_checksum, pack_order_and_flags, xcf_align8, XcfAnalyticChunks, XcfArcRecord,
    XcfChunkHeader, XcfCompression, XcfError, XcfHeader, XcfLineRecord, XcfMode, XcfRingLoop,
    XcfRingRecord, XcfRingVertex, XcfScene, XcfSnapSegRecord, XcfStreamValidator,
    ARC_FLAG_FULL_CIRCLE, LINE_FLAG_ARC_TESSELLATION, LINE_FLAG_LINETYPE_DASH, RING_FLAG_HAS_HOLES,
    RING_FLAG_IS_HATCH, TAG_ARC0, TAG_HEAD, TAG_RNG0, TAG_RNL0, TAG_RNV0, TAG_SEG0,
};

fn build_raw_frame(mode: XcfMode, chunks: &[([u8; 4], &[u8])]) -> Vec<u8> {
    let mut raw = Vec::new();
    for &(tag, payload) in chunks {
        let hdr = XcfChunkHeader {
            tag,
            payload_len: payload.len() as u32,
        };
        raw.extend_from_slice(bytemuck::bytes_of(&hdr));
        raw.extend_from_slice(payload);
        let pad = xcf_align8(payload.len()) - payload.len();
        if pad > 0 {
            raw.extend_from_slice(&[0u8; 8][..pad]);
        }
    }
    let flags = XcfHeader::pack_mode_flags(mode, XcfCompression::Raw);
    let mut hdr = XcfHeader::new(flags, chunks.len() as u32, raw.len() as u32, 0);
    hdr.checksum_xxh3 = compute_xcf_checksum(&hdr, &raw);
    let mut frame = Vec::with_capacity(32 + raw.len());
    frame.extend_from_slice(bytemuck::bytes_of(&hdr));
    frame.extend_from_slice(&raw);
    frame
}

fn validate_stream_with_chunk_size(frame: &[u8], chunk_size: usize) -> Result<(), XcfError> {
    let mut v = XcfStreamValidator::new();
    let step = chunk_size.max(1);
    for slice in frame.chunks(step) {
        v.push(slice)?;
    }
    v.finish().map(|_| ())
}

#[test]
fn analytic_chunk_structs_have_exact_zero_padding_layout_and_roundtrip() {
    assert_eq!(size_of::<XcfArcRecord>(), 48);
    assert_eq!(align_of::<XcfArcRecord>(), 8);
    assert_eq!(offset_of!(XcfArcRecord, center_rel_f64), 0);
    assert_eq!(offset_of!(XcfArcRecord, radius_f64), 16);
    assert_eq!(offset_of!(XcfArcRecord, start_angle_rad), 24);
    assert_eq!(offset_of!(XcfArcRecord, sweep_angle_rad), 32);
    assert_eq!(offset_of!(XcfArcRecord, entity_idx), 40);
    assert_eq!(offset_of!(XcfArcRecord, layer_id), 44);
    assert_eq!(offset_of!(XcfArcRecord, viewport_id), 46);
    assert_eq!(offset_of!(XcfArcRecord, flags), 47);

    assert_eq!(size_of::<XcfSnapSegRecord>(), 24);
    assert_eq!(align_of::<XcfSnapSegRecord>(), 4);
    assert_eq!(offset_of!(XcfSnapSegRecord, p0_rte), 0);
    assert_eq!(offset_of!(XcfSnapSegRecord, p1_rte), 8);
    assert_eq!(offset_of!(XcfSnapSegRecord, entity_idx), 16);
    assert_eq!(offset_of!(XcfSnapSegRecord, layer_id), 20);
    assert_eq!(offset_of!(XcfSnapSegRecord, viewport_id), 22);
    assert_eq!(offset_of!(XcfSnapSegRecord, flags), 23);

    assert_eq!(size_of::<XcfRingRecord>(), 56);
    assert_eq!(align_of::<XcfRingRecord>(), 8);
    assert_eq!(offset_of!(XcfRingRecord, bbox_rte), 0);
    assert_eq!(offset_of!(XcfRingRecord, area_f64), 16);
    assert_eq!(offset_of!(XcfRingRecord, perimeter_f64), 24);
    assert_eq!(offset_of!(XcfRingRecord, centroid_rte), 32);
    assert_eq!(offset_of!(XcfRingRecord, loop_start), 40);
    assert_eq!(offset_of!(XcfRingRecord, loop_count), 44);
    assert_eq!(offset_of!(XcfRingRecord, entity_idx), 48);
    assert_eq!(offset_of!(XcfRingRecord, layer_id), 52);
    assert_eq!(offset_of!(XcfRingRecord, viewport_id), 54);
    assert_eq!(offset_of!(XcfRingRecord, flags), 55);

    assert_eq!(size_of::<XcfRingLoop>(), 8);
    assert_eq!(align_of::<XcfRingLoop>(), 4);
    assert_eq!(offset_of!(XcfRingLoop, vert_start), 0);
    assert_eq!(offset_of!(XcfRingLoop, vert_count), 4);

    assert_eq!(size_of::<XcfRingVertex>(), 8);
    assert_eq!(align_of::<XcfRingVertex>(), 4);
    assert_eq!(offset_of!(XcfRingVertex, pos_rte), 0);

    assert_eq!(LINE_FLAG_ARC_TESSELLATION, 1 << 4);
    assert_eq!(LINE_FLAG_LINETYPE_DASH, 1 << 5);
    assert_eq!(ARC_FLAG_FULL_CIRCLE, 1 << 0);
    assert_eq!(RING_FLAG_HAS_HOLES, 1 << 0);
    assert_eq!(RING_FLAG_IS_HATCH, 1 << 1);

    let scene = XcfScene::empty_model();
    let analytic = XcfAnalyticChunks {
        arcs: vec![XcfArcRecord {
            center_rel_f64: [10.0, 20.0],
            radius_f64: 5.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: core::f64::consts::TAU,
            entity_idx: 1,
            layer_id: 0,
            viewport_id: 0,
            flags: ARC_FLAG_FULL_CIRCLE,
        }],
        segs: vec![XcfSnapSegRecord {
            p0_rte: [0.0, 0.0],
            p1_rte: [100.0, 0.0],
            entity_idx: 2,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        }],
        rings: vec![XcfRingRecord {
            bbox_rte: [0.0, 0.0, 10.0, 10.0],
            area_f64: 100.0,
            perimeter_f64: 40.0,
            centroid_rte: [5.0, 5.0],
            loop_start: 0,
            loop_count: 1,
            entity_idx: 3,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        }],
        ring_loops: vec![XcfRingLoop {
            vert_start: 0,
            vert_count: 4,
        }],
        ring_verts: vec![
            XcfRingVertex {
                pos_rte: [0.0, 0.0],
            },
            XcfRingVertex {
                pos_rte: [10.0, 0.0],
            },
            XcfRingVertex {
                pos_rte: [10.0, 10.0],
            },
            XcfRingVertex {
                pos_rte: [0.0, 10.0],
            },
        ],
    };

    let bytes = scene
        .encode_with_analytic(&analytic, XcfMode::Compact, XcfCompression::Raw)
        .expect("encode_with_analytic must succeed");
    let (_hdr, decoded_scene, decoded_analytic) =
        XcfScene::decode_with_analytic(&bytes).expect("decode_with_analytic must succeed");
    assert_eq!(decoded_scene, scene);
    assert_eq!(decoded_analytic, analytic);

    let (_hdr2, decoded_scene_only) =
        XcfScene::decode(&bytes).expect("XcfScene::decode must delegate cleanly");
    assert_eq!(decoded_scene_only, scene);
}

#[test]
fn dual_path_rejects_unreferenced_invalid_rnl0_rnv0_and_search_index_analytic_chunks() {
    let head = XcfScene::empty_model().head;
    let head_bytes = bytemuck::bytes_of(&head);

    // 1. Order-independent valid RNG0 -> RNL0 -> RNV0 (and reversed RNV0 -> RNL0 -> RNG0).
    let valid_ring = [XcfRingRecord {
        bbox_rte: [0.0, 0.0, 4.0, 4.0],
        area_f64: 16.0,
        perimeter_f64: 16.0,
        centroid_rte: [2.0, 2.0],
        loop_start: 0,
        loop_count: 1,
        entity_idx: 0,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    }];
    let valid_rnl = [XcfRingLoop {
        vert_start: 0,
        vert_count: 3,
    }];
    let valid_rnv = [
        XcfRingVertex {
            pos_rte: [0.0, 0.0],
        },
        XcfRingVertex {
            pos_rte: [4.0, 0.0],
        },
        XcfRingVertex {
            pos_rte: [0.0, 4.0],
        },
    ];
    let reordered = build_raw_frame(
        XcfMode::Compact,
        &[
            (TAG_HEAD, head_bytes),
            (TAG_RNG0, bytemuck::cast_slice(&valid_ring)),
            (TAG_RNL0, bytemuck::cast_slice(&valid_rnl)),
            (TAG_RNV0, bytemuck::cast_slice(&valid_rnv)),
        ],
    );
    assert!(XcfScene::decode_with_analytic(&reordered).is_ok());
    assert!(validate_stream_with_chunk_size(&reordered, 7).is_ok());

    // 2. Unreferenced RNL0 with vert_count < 3 (even when RNG0 is absent!).
    let bad_unreferenced_rnl = [XcfRingLoop {
        vert_start: 0,
        vert_count: 2,
    }];
    let frame_bad_rnl = build_raw_frame(
        XcfMode::Compact,
        &[
            (TAG_HEAD, head_bytes),
            (TAG_RNL0, bytemuck::cast_slice(&bad_unreferenced_rnl)),
            (TAG_RNV0, bytemuck::cast_slice(&valid_rnv)),
        ],
    );
    assert!(matches!(
        XcfScene::decode(&frame_bad_rnl),
        Err(XcfError::InvalidRingVertexRange { .. })
    ));
    assert!(matches!(
        validate_stream_with_chunk_size(&frame_bad_rnl, 5),
        Err(XcfError::InvalidRingVertexRange { .. })
    ));

    // 3. Unreferenced RNL0 out-of-bounds against RNV0 count.
    let oob_rnl = [XcfRingLoop {
        vert_start: 2,
        vert_count: 3,
    }];
    let frame_oob_rnl = build_raw_frame(
        XcfMode::Compact,
        &[
            (TAG_HEAD, head_bytes),
            (TAG_RNL0, bytemuck::cast_slice(&oob_rnl)),
            (TAG_RNV0, bytemuck::cast_slice(&valid_rnv)),
        ],
    );
    assert!(matches!(
        XcfScene::decode(&frame_oob_rnl),
        Err(XcfError::InvalidRingVertexRange { .. })
    ));
    assert!(matches!(
        validate_stream_with_chunk_size(&frame_oob_rnl, 11),
        Err(XcfError::InvalidRingVertexRange { .. })
    ));

    // 4. Unreferenced RNV0 containing NaN.
    let nan_rnv = [XcfRingVertex {
        pos_rte: [f32::NAN, 1.0],
    }];
    let frame_nan_rnv = build_raw_frame(
        XcfMode::Compact,
        &[
            (TAG_HEAD, head_bytes),
            (TAG_RNV0, bytemuck::cast_slice(&nan_rnv)),
        ],
    );
    assert!(matches!(
        XcfScene::decode(&frame_nan_rnv),
        Err(XcfError::InvalidAnalyticRecord(_))
    ));
    assert!(matches!(
        validate_stream_with_chunk_size(&frame_nan_rnv, 3),
        Err(XcfError::InvalidAnalyticRecord(_))
    ));

    // 5. SearchIndex MUST disallow all 5 analytic tags.
    let valid_arc = [XcfArcRecord {
        center_rel_f64: [0.0, 0.0],
        radius_f64: 1.0,
        start_angle_rad: 0.0,
        sweep_angle_rad: 1.0,
        entity_idx: 0,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    }];
    let valid_seg = [XcfSnapSegRecord {
        p0_rte: [0.0, 0.0],
        p1_rte: [1.0, 0.0],
        entity_idx: 0,
        layer_id: 0,
        viewport_id: 0,
        flags: 0,
    }];
    let disallowed_cases: &[([u8; 4], &[u8])] = &[
        (TAG_ARC0, bytemuck::cast_slice(&valid_arc)),
        (TAG_SEG0, bytemuck::cast_slice(&valid_seg)),
        (TAG_RNG0, bytemuck::cast_slice(&valid_ring)),
        (TAG_RNL0, bytemuck::cast_slice(&valid_rnl)),
        (TAG_RNV0, bytemuck::cast_slice(&valid_rnv)),
    ];
    for &(tag, payload) in disallowed_cases {
        let frame = build_raw_frame(
            XcfMode::SearchIndex,
            &[(TAG_HEAD, head_bytes), (tag, payload)],
        );
        assert!(matches!(
            XcfScene::decode_with_analytic(&frame),
            Err(XcfError::DisallowedChunkForMode { .. })
        ));
        assert!(matches!(
            validate_stream_with_chunk_size(&frame, 13),
            Err(XcfError::DisallowedChunkForMode { .. })
        ));
    }
}

#[test]
fn dual_path_rejects_reserved_bits_and_invalid_numeric_fields() {
    let head = XcfScene::empty_model().head;
    let head_bytes = bytemuck::bytes_of(&head);

    let bad_arcs = [
        // reserved flag bit
        XcfArcRecord {
            center_rel_f64: [0.0, 0.0],
            radius_f64: 1.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: 1.0,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 1 << 1,
        },
        // radius <= 0
        XcfArcRecord {
            center_rel_f64: [0.0, 0.0],
            radius_f64: 0.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: 1.0,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        // sweep == 0
        XcfArcRecord {
            center_rel_f64: [0.0, 0.0],
            radius_f64: 1.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: 0.0,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        // sweep > TAU + 1e-12
        XcfArcRecord {
            center_rel_f64: [0.0, 0.0],
            radius_f64: 1.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: core::f64::consts::TAU + 1.0e-6,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        // start_angle < 0
        XcfArcRecord {
            center_rel_f64: [0.0, 0.0],
            radius_f64: 1.0,
            start_angle_rad: -0.01,
            sweep_angle_rad: 1.0,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        // NaN center
        XcfArcRecord {
            center_rel_f64: [f64::NAN, 0.0],
            radius_f64: 1.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: 1.0,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
    ];
    for arc in bad_arcs {
        let frame = build_raw_frame(
            XcfMode::Compact,
            &[(TAG_HEAD, head_bytes), (TAG_ARC0, bytemuck::bytes_of(&arc))],
        );
        let d_err = XcfScene::decode_with_analytic(&frame).unwrap_err();
        let s_err = validate_stream_with_chunk_size(&frame, 9).unwrap_err();
        assert_eq!(
            core::mem::discriminant(&d_err),
            core::mem::discriminant(&s_err),
            "arc error mismatch: decode={d_err:?}, stream={s_err:?}"
        );
    }

    let bad_segs = [
        XcfSnapSegRecord {
            p0_rte: [0.0, 0.0],
            p1_rte: [1.0, 1.0],
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 1,
        },
        XcfSnapSegRecord {
            p0_rte: [f32::INFINITY, 0.0],
            p1_rte: [1.0, 1.0],
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
    ];
    for seg in bad_segs {
        let frame = build_raw_frame(
            XcfMode::Compact,
            &[(TAG_HEAD, head_bytes), (TAG_SEG0, bytemuck::bytes_of(&seg))],
        );
        let d_err = XcfScene::decode_with_analytic(&frame).unwrap_err();
        let s_err = validate_stream_with_chunk_size(&frame, 7).unwrap_err();
        assert_eq!(
            core::mem::discriminant(&d_err),
            core::mem::discriminant(&s_err)
        );
    }

    let valid_rnl = [XcfRingLoop {
        vert_start: 0,
        vert_count: 3,
    }];
    let valid_rnv = [
        XcfRingVertex {
            pos_rte: [0.0, 0.0],
        },
        XcfRingVertex {
            pos_rte: [1.0, 0.0],
        },
        XcfRingVertex {
            pos_rte: [0.0, 1.0],
        },
    ];
    let bad_rings = [
        // reserved flag bit 2
        XcfRingRecord {
            bbox_rte: [0.0, 0.0, 1.0, 1.0],
            area_f64: 0.5,
            perimeter_f64: 3.4,
            centroid_rte: [0.3, 0.3],
            loop_start: 0,
            loop_count: 1,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 1 << 2,
        },
        // bbox min > max
        XcfRingRecord {
            bbox_rte: [2.0, 0.0, 1.0, 1.0],
            area_f64: 0.5,
            perimeter_f64: 3.4,
            centroid_rte: [0.3, 0.3],
            loop_start: 0,
            loop_count: 1,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        // negative area
        XcfRingRecord {
            bbox_rte: [0.0, 0.0, 1.0, 1.0],
            area_f64: -0.1,
            perimeter_f64: 3.4,
            centroid_rte: [0.3, 0.3],
            loop_start: 0,
            loop_count: 1,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
        // loop_count == 0
        XcfRingRecord {
            bbox_rte: [0.0, 0.0, 1.0, 1.0],
            area_f64: 0.5,
            perimeter_f64: 3.4,
            centroid_rte: [0.3, 0.3],
            loop_start: 0,
            loop_count: 0,
            entity_idx: 0,
            layer_id: 0,
            viewport_id: 0,
            flags: 0,
        },
    ];
    for ring in bad_rings {
        let frame = build_raw_frame(
            XcfMode::Compact,
            &[
                (TAG_HEAD, head_bytes),
                (TAG_RNG0, bytemuck::bytes_of(&ring)),
                (TAG_RNL0, bytemuck::cast_slice(&valid_rnl)),
                (TAG_RNV0, bytemuck::cast_slice(&valid_rnv)),
            ],
        );
        let d_err = XcfScene::decode_with_analytic(&frame).unwrap_err();
        let s_err = validate_stream_with_chunk_size(&frame, 17).unwrap_err();
        assert_eq!(
            core::mem::discriminant(&d_err),
            core::mem::discriminant(&s_err)
        );
    }
}

fn arb_arc() -> impl Strategy<Value = XcfArcRecord> {
    (
        -1e5f64..1e5f64,
        -1e5f64..1e5f64,
        0.001f64..1e4f64,
        0.0f64..=core::f64::consts::TAU,
        prop_oneof![
            (-core::f64::consts::TAU..-1e-6f64),
            (1e-6f64..core::f64::consts::TAU),
        ],
        any::<u32>(),
        any::<u16>(),
        any::<u8>(),
        prop_oneof![Just(0u8), Just(ARC_FLAG_FULL_CIRCLE)],
    )
        .prop_map(
            |(cx, cy, r, start, sweep, entity_idx, layer_id, viewport_id, flags)| XcfArcRecord {
                center_rel_f64: [cx, cy],
                radius_f64: r,
                start_angle_rad: start,
                sweep_angle_rad: sweep,
                entity_idx,
                layer_id,
                viewport_id,
                flags,
            },
        )
}

fn arb_seg() -> impl Strategy<Value = XcfSnapSegRecord> {
    (
        -1e4f32..1e4f32,
        -1e4f32..1e4f32,
        -1e4f32..1e4f32,
        -1e4f32..1e4f32,
        any::<u32>(),
        any::<u16>(),
        any::<u8>(),
    )
        .prop_map(
            |(x0, y0, x1, y1, entity_idx, layer_id, viewport_id)| XcfSnapSegRecord {
                p0_rte: [x0, y0],
                p1_rte: [x1, y1],
                entity_idx,
                layer_id,
                viewport_id,
                flags: 0,
            },
        )
}

proptest! {
    #[test]
    fn p11_analytic_xcf_decode_and_stream_validator_parity(
        mode_idx in 0u8..3u8,
        arcs in prop::collection::vec(arb_arc(), 0..8),
        segs in prop::collection::vec(arb_seg(), 0..8),
        ring_count in 0usize..4usize,
        chunk_size in 1usize..65536usize,
        use_deflate in any::<bool>(),
    ) {
        let mode = match mode_idx {
            0 => XcfMode::Compact,
            1 => XcfMode::ProgressiveLod0,
            _ => XcfMode::ProgressiveTile,
        };
        let mut scene = XcfScene::empty_model();
        scene.lines.push(XcfLineRecord {
            p0: [0.0, 0.0],
            p1: [10.0, 0.0],
            rgba: [255, 255, 255, 255],
            layer_id: 0,
            viewport_id: 0,
            lwt_01mm: 25,
            order_and_flags: pack_order_and_flags(
                1,
                LINE_FLAG_ARC_TESSELLATION | LINE_FLAG_LINETYPE_DASH,
            ),
            entity_idx: 0,
        });

        let mut rings = Vec::new();
        let mut ring_loops = Vec::new();
        let mut ring_verts = Vec::new();
        for i in 0..ring_count {
            let v_start = ring_verts.len() as u32;
            let base = (i as f32) * 20.0;
            ring_verts.push(XcfRingVertex { pos_rte: [base, base] });
            ring_verts.push(XcfRingVertex { pos_rte: [base + 10.0, base] });
            ring_verts.push(XcfRingVertex { pos_rte: [base + 10.0, base + 10.0] });
            ring_verts.push(XcfRingVertex { pos_rte: [base, base + 10.0] });
            let l_start = ring_loops.len() as u32;
            ring_loops.push(XcfRingLoop { vert_start: v_start, vert_count: 4 });
            rings.push(XcfRingRecord {
                bbox_rte: [base, base, base + 10.0, base + 10.0],
                area_f64: 100.0,
                perimeter_f64: 40.0,
                centroid_rte: [base + 5.0, base + 5.0],
                loop_start: l_start,
                loop_count: 1,
                entity_idx: i as u32,
                layer_id: 0,
                viewport_id: 0,
                flags: if i % 2 == 0 { RING_FLAG_IS_HATCH } else { RING_FLAG_HAS_HOLES },
            });
        }

        let analytic = XcfAnalyticChunks {
            arcs,
            segs,
            rings,
            ring_loops,
            ring_verts,
        };

        let compression = if use_deflate {
            XcfCompression::Deflate
        } else {
            XcfCompression::Raw
        };
        let encoded = scene.encode_with_analytic(&analytic, mode, compression)?;
        let (_hdr, dec_scene, dec_analytic) = XcfScene::decode_with_analytic(&encoded)?;
        prop_assert_eq!(dec_scene, scene);
        prop_assert_eq!(dec_analytic, analytic);

        let raw = if use_deflate {
            xcad_core::decompress_frame_to_raw(&encoded)?
        } else {
            encoded
        };
        prop_assert!(validate_stream_with_chunk_size(&raw, chunk_size).is_ok());
    }
}
