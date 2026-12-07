//! End-to-end vectorization latency and byte-exact determinism baseline benchmark
//! for `xcad-vectorizer`.
//!
//! Environment overrides for full-scale benchmarking:
//!   - `XCAD_BENCH_BAYS`: number of synthetic 10.5m × 10.5m architectural hatch bays (default `16`)
//!   - `XCAD_BENCH_JSON_OUT`: optional file path to write structured JSON baseline summary

use std::f64::consts::FRAC_PI_4;
use std::time::Instant;
use xcad_dwg_sandbox::{
    CadDocument, CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine, CadHatchLoop,
    CadLayout, CadPolylineVertex,
};
use xcad_vectorizer::{vectorize_single_layout_bundle, VectorizeOptions};

fn rect_loop(x0: f64, y0: f64, x1: f64, y1: f64) -> CadHatchLoop {
    CadHatchLoop {
        closed: true,
        vertices: vec![
            CadPolylineVertex {
                x: x0,
                y: y0,
                bulge: 0.08,
            },
            CadPolylineVertex {
                x: x1,
                y: y0,
                bulge: 0.0,
            },
            CadPolylineVertex {
                x: x1,
                y: y1,
                bulge: 0.08,
            },
            CadPolylineVertex {
                x: x0,
                y: y1,
                bulge: 0.0,
            },
        ],
    }
}

fn build_synthetic_hatch_doc(num_bays: usize, line_pitch: f64) -> CadDocument {
    let mut doc = CadDocument::new("dxf");
    let mut entities = Vec::with_capacity(num_bays);

    for idx in 0..num_bays {
        let col = (idx % 10) as f64;
        let row = (idx / 10) as f64;
        let ox = 5_000_000.0 + col * 12_000.0;
        let oy = 3_000_000.0 + row * 12_000.0;

        let loops = vec![
            rect_loop(ox, oy, ox + 10_500.0, oy + 10_500.0),
            rect_loop(ox + 1_200.0, oy + 1_200.0, ox + 2_800.0, oy + 2_800.0),
            rect_loop(ox + 7_700.0, oy + 1_200.0, ox + 9_300.0, oy + 2_800.0),
            rect_loop(ox + 1_200.0, oy + 7_700.0, ox + 2_800.0, oy + 9_300.0),
            rect_loop(ox + 7_700.0, oy + 7_700.0, ox + 9_300.0, oy + 9_300.0),
        ];

        let def_lines = vec![
            CadHatchDefLine {
                angle_rad: FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, line_pitch],
                dashes: Vec::new(),
            },
            CadHatchDefLine {
                angle_rad: -FRAC_PI_4,
                base_pt: [0.0, 0.0],
                offset: [0.0, line_pitch],
                dashes: Vec::new(),
            },
        ];

        entities.push(CadEntity {
            common: CadEntityCommon {
                handle: 1000 + idx as u64,
                layer: "0".to_string(),
                ..CadEntityCommon::default()
            },
            kind: CadEntityKind::Hatch {
                is_solid: false,
                hatch_style: 0,
                elevation: 0.0,
                pattern_name: "USER".to_string(),
                loops,
                def_lines,
            },
        });
    }

    doc.layouts = vec![CadLayout {
        name: "Model".to_string(),
        block_name: "*Model_Space".to_string(),
        is_paper: false,
        tab_order: 0,
        entities,
    }];
    doc
}

#[test]
fn vectorization_baseline_preserves_byte_exact_determinism_and_reports_latency() {
    let bays = std::env::var("XCAD_BENCH_BAYS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(16);

    let opts = VectorizeOptions {
        progressive_threshold_prims: 50_000,
        ..VectorizeOptions::default()
    };
    let doc = build_synthetic_hatch_doc(bays, 12.0);

    // Warm up static font/pattern tables before measuring steady-state latency.
    let warmup_bundle =
        vectorize_single_layout_bundle(&doc, 0, &opts).expect("warmup vectorization");

    let t0 = Instant::now();
    let measured_bundle =
        vectorize_single_layout_bundle(&doc, 0, &opts).expect("measured vectorization");
    let total_us = u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX);

    assert_eq!(
        warmup_bundle.primary_xcf_raw_bytes,
        measured_bundle.primary_xcf_raw_bytes
    );
    assert_eq!(
        warmup_bundle.search_xcf_raw_bytes,
        measured_bundle.search_xcf_raw_bytes
    );
    assert_eq!(warmup_bundle.tiles.len(), measured_bundle.tiles.len());
    for (w_tile, m_tile) in warmup_bundle.tiles.iter().zip(measured_bundle.tiles.iter()) {
        assert_eq!(w_tile.etag_xxh3, m_tile.etag_xxh3);
        assert_eq!(w_tile.xcf_raw_bytes, m_tile.xcf_raw_bytes);
    }
    assert!(total_us > 0);

    println!(
        "\n[xcad-vectorizer baseline] bays={bays} prims={} tiles={} | steady_state_total={:.2}ms",
        measured_bundle.prim_count,
        measured_bundle.tiles.len(),
        total_us as f64 / 1000.0,
    );

    if let Ok(json_path) = std::env::var("XCAD_BENCH_JSON_OUT") {
        let payload = format!(
            "{{\"bays\":{bays},\"prim_count\":{},\"tiles\":{},\"total_us\":{total_us}}}\n",
            measured_bundle.prim_count,
            measured_bundle.tiles.len(),
        );
        if let Some(parent) = std::path::Path::new(&json_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(json_path, payload).expect("write XCAD_BENCH_JSON_OUT");
    }
}
