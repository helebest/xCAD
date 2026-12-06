//! Full-pipeline DWG/DXF viewing parity regression suite (`R01`–`R13`) exercising
//! `xcad-server` HTTP upload, DXF parsing, AEC custom-entity expansion, vectorization,
//! `PackStore` persistence, SQLite `encoder_version` upgrade, `XCF1` decoding, and
//! `search.xcf` (`SRH0` / `CHR0`) verification.

use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
    Router,
};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tower::ServiceExt;
use xcad_core::{
    unpack_order_flags, XcfCompression, XcfMode, XcfScene, XcfSearchRun, LAYER_FLAG_PLOTTABLE,
    LINE_FLAG_GLYPH_STROKE, LINE_FLAG_HATCH_PATTERN, LINE_FLAG_LINETYPE_DASH, MAX_DRAW_ORDER,
};
use xcad_dwg_sandbox::AecClassKind;
use xcad_server::{
    build_app_router_with_config, build_app_router_with_state,
    converter::SandboxVectorizerConverter, AppState, ServerConfig,
};
use xcad_storage::{
    NewDocumentInput, NewLayoutV2Input, NewRevisionInput, PackStore, StorageRepo, VolumeKind,
    CURRENT_XCF_ENCODER_VERSION,
};

// ============================================================================
// Shared HTTP, DXF & R2007 Bitstream Helpers
// ============================================================================

fn build_multipart_body(
    boundary: &str,
    field_name: &str,
    filename: &str,
    content: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

struct UploadedDrawing {
    doc_id: String,
    layouts: Vec<(String, String, bool)>,
}

async fn upload_dxf(app: &Router, filename: &str, dxf: &str) -> UploadedDrawing {
    let boundary = "xcad-reg-boundary-2026";
    let mp = build_multipart_body(boundary, "file", filename, dxf.as_bytes());
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "upload of {filename} failed"
    );
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    let doc_id = json["docId"].as_str().unwrap().to_string();
    let layouts = json["layouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["layoutId"].as_str().unwrap().to_string(),
                l["name"].as_str().unwrap().to_string(),
                l["isPaper"].as_bool().unwrap_or(false),
            )
        })
        .collect();
    UploadedDrawing { doc_id, layouts }
}

async fn fetch_layout_xcf(app: &Router, doc_id: &str, layout_id: &str) -> XcfScene {
    let uri = format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header(header::ACCEPT_ENCODING, "identity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        if resp.status() == StatusCode::ACCEPTED && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        assert_eq!(resp.status(), StatusCode::OK, "GET {uri} failed");
        let bytes = to_bytes(resp.into_body(), 16 * 1024 * 1024).await.unwrap();
        let (_hdr, scene, _analytic) = XcfScene::decode_with_analytic(&bytes).unwrap();
        return scene;
    }
}

async fn fetch_layout_search(app: &Router, doc_id: &str, layout_id: &str) -> XcfScene {
    let uri = format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/search.xcf");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header(header::ACCEPT_ENCODING, "identity")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        if resp.status() == StatusCode::ACCEPTED && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        assert_eq!(resp.status(), StatusCode::OK, "GET {uri} failed");
        let bytes = to_bytes(resp.into_body(), 16 * 1024 * 1024).await.unwrap();
        let (hdr, scene) = XcfScene::decode(&bytes).unwrap();
        assert_eq!(hdr.mode().unwrap(), XcfMode::SearchIndex);
        return scene;
    }
}

fn run_text<'a>(scene: &'a XcfScene, run: &XcfSearchRun) -> &'a str {
    let start = run.text_off as usize;
    let end = start + run.text_len as usize;
    std::str::from_utf8(&scene.strings[start..end]).unwrap_or("")
}

fn run_wcs_bbox(scene: &XcfScene, run: &XcfSearchRun) -> [f64; 4] {
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];
    [
        f64::from(run.bbox_rte[0]) + ox,
        f64::from(run.bbox_rte[1]) + oy,
        f64::from(run.bbox_rte[2]) + ox,
        f64::from(run.bbox_rte[3]) + oy,
    ]
}

struct DwgBitWriter {
    data_buf: Vec<u8>,
    data_bits: usize,
    str_buf: Vec<u8>,
    str_bits: usize,
    handles: Vec<u64>,
}

impl DwgBitWriter {
    fn new() -> Self {
        Self {
            data_buf: Vec::new(),
            data_bits: 0,
            str_buf: Vec::new(),
            str_bits: 0,
            handles: Vec::new(),
        }
    }

    fn push_bit_to(buf: &mut Vec<u8>, bit_len: &mut usize, bit: u8) {
        if (*bit_len).is_multiple_of(8) {
            buf.push(0);
        }
        if (bit & 1) != 0 {
            let idx = *bit_len >> 3;
            let shift = 7 - (*bit_len & 7);
            buf[idx] |= 1u8 << shift;
        }
        *bit_len += 1;
    }

    fn push_bits_to(buf: &mut Vec<u8>, bit_len: &mut usize, val: u32, n: usize) {
        for i in (0..n).rev() {
            Self::push_bit_to(buf, bit_len, ((val >> i) & 1) as u8);
        }
    }

    fn push_rc_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u8) {
        Self::push_bits_to(buf, bit_len, u32::from(v), 8);
    }

    fn push_rs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        let [lo, hi] = v.to_le_bytes();
        Self::push_rc_to(buf, bit_len, lo);
        Self::push_rc_to(buf, bit_len, hi);
    }

    fn push_bs_to(buf: &mut Vec<u8>, bit_len: &mut usize, v: u16) {
        if v == 0 {
            Self::push_bits_to(buf, bit_len, 2, 2);
        } else if v == 256 {
            Self::push_bits_to(buf, bit_len, 3, 2);
        } else if v < 256 {
            Self::push_bits_to(buf, bit_len, 1, 2);
            Self::push_rc_to(buf, bit_len, v as u8);
        } else {
            Self::push_bits_to(buf, bit_len, 0, 2);
            Self::push_rs_to(buf, bit_len, v);
        }
    }

    fn write_bit(&mut self, b: u8) {
        Self::push_bit_to(&mut self.data_buf, &mut self.data_bits, b);
    }

    fn write_bits(&mut self, val: u32, n: usize) {
        Self::push_bits_to(&mut self.data_buf, &mut self.data_bits, val, n);
    }

    fn write_rc(&mut self, v: u8) {
        Self::push_rc_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_rs(&mut self, v: u16) {
        Self::push_rs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_rl(&mut self, v: u32) {
        self.write_rs((v & 0xFFFF) as u16);
        self.write_rs((v >> 16) as u16);
    }

    fn write_rd(&mut self, v: f64) {
        for b in v.to_le_bytes() {
            self.write_rc(b);
        }
    }

    fn write_bs(&mut self, v: u16) {
        Self::push_bs_to(&mut self.data_buf, &mut self.data_bits, v);
    }

    fn write_bl(&mut self, v: i32) {
        if v == 0 {
            self.write_bits(2, 2);
        } else if (0..256).contains(&v) {
            self.write_bits(1, 2);
            self.write_rc(v as u8);
        } else {
            self.write_bits(0, 2);
            self.write_rl(v as u32);
        }
    }

    fn write_bd(&mut self, v: f64) {
        if v == 0.0 && v.to_bits() == 0 {
            self.write_bits(2, 2);
        } else if v == 1.0 {
            self.write_bits(1, 2);
        } else {
            self.write_bits(0, 2);
            self.write_rd(v);
        }
    }

    fn write_2rd(&mut self, p: [f64; 2]) {
        self.write_rd(p[0]);
        self.write_rd(p[1]);
    }

    fn write_3bd(&mut self, p: [f64; 3]) {
        self.write_bd(p[0]);
        self.write_bd(p[1]);
        self.write_bd(p[2]);
    }

    fn write_string(&mut self, s: &str) {
        let mut units: Vec<u16> = s.encode_utf16().collect();
        units.push(0);
        Self::push_bs_to(&mut self.str_buf, &mut self.str_bits, units.len() as u16);
        for u in units {
            Self::push_rs_to(&mut self.str_buf, &mut self.str_bits, u);
        }
    }

    fn push_handle(&mut self, h: u64) {
        self.handles.push(h);
    }

    fn write_basic_header(&mut self, unit_scale: f64) {
        self.write_rc(2); // kernel_ver = 2
        self.write_bd(unit_scale);
    }

    fn write_curve_loop_2d(&mut self, is_closed: bool, verts: &[([f64; 2], f64)]) {
        self.write_rc(u8::from(is_closed));
        self.write_bs(verts.len() as u16);
        for &(pt, bulge) in verts {
            self.write_2rd(pt);
            self.write_bd(bulge);
        }
    }

    /// Serializes this bitstream as an ASCII DXF `ACAD_PROXY_ENTITY` (R2007 format, group 95 = 27).
    fn to_dxf_proxy(&self, handle_hex: &str, layer: &str, class_id: i32) -> String {
        let mut combined = self.data_buf.clone();
        let mut total_bits = self.data_bits;

        if self.str_bits > 0 {
            let str_start = total_bits;
            for bit_idx in 0..self.str_bits {
                let b = (self.str_buf[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1;
                Self::push_bit_to(&mut combined, &mut total_bits, b);
            }
            let len_bits = (total_bits - str_start) as u32;
            if len_bits < 0x8000 {
                Self::push_rs_to(&mut combined, &mut total_bits, len_bits as u16);
            } else {
                let hi = ((len_bits >> 15) & 0x7FFF) as u16;
                let lo = ((len_bits & 0x7FFF) | 0x8000) as u16;
                Self::push_rs_to(&mut combined, &mut total_bits, hi);
                Self::push_rs_to(&mut combined, &mut total_bits, lo);
            }
            Self::push_bit_to(&mut combined, &mut total_bits, 1);
        }

        let mut out = format!(
            "0\r\nACAD_PROXY_ENTITY\r\n5\r\n{handle_hex}\r\n100\r\nAcDbEntity\r\n8\r\n{layer}\r\n\
             100\r\nAcDbProxyEntity\r\n90\r\n498\r\n91\r\n{class_id}\r\n95\r\n27\r\n70\r\n0\r\n\
             93\r\n{total_bits}\r\n"
        );
        for chunk in combined.chunks(120) {
            out.push_str("310\r\n");
            for b in chunk {
                out.push_str(&format!("{b:02X}"));
            }
            out.push_str("\r\n");
        }
        for &h in &self.handles {
            out.push_str(&format!("340\r\n{h:X}\r\n"));
        }
        out.push_str("94\r\n0\r\n");
        out
    }
}

enum PropVal<'a> {
    I32(i32),
    F64(f64),
    Pt3([f64; 3]),
    #[allow(dead_code)]
    Str(&'a str),
}

fn write_prop_map_header(w: &mut DwgBitWriter, props: &[(&str, PropVal<'_>)]) {
    w.write_rc(6); // kernel_ver = 6
    w.write_bd(100.0);
    w.write_bd(0.0);
    w.write_rc(0);
    w.write_bl(0);
    w.write_string("TDBXDATAMAP_BLOCK_BEGIN_");
    for (k, v) in props {
        w.write_string(k);
        match v {
            PropVal::I32(x) => {
                w.write_bl(3);
                w.write_bl(*x);
            }
            PropVal::F64(x) => {
                w.write_bl(5);
                w.write_bd(*x);
            }
            PropVal::Str(s) => {
                w.write_bl(8);
                w.write_string(s);
            }
            PropVal::Pt3(p) => {
                w.write_bl(0x4005);
                w.write_3bd(*p);
            }
        }
    }
    w.write_string("TDBXDATAMAP_BLOCK_END_");
}

fn write_empty_pipe_base(w: &mut DwgBitWriter) {
    w.write_bs(1);
    w.push_handle(0);
    w.push_handle(0);
    w.write_bs(2);
    w.write_bl(0);
    w.write_bl(0);
}

fn classes_section(kinds: &[AecClassKind]) -> String {
    let mut s = String::from("0\r\nSECTION\r\n2\r\nCLASSES\r\n");
    for kind in kinds {
        s.push_str(&format!(
            "0\r\nCLASS\r\n1\r\n{}\r\n91\r\n1\r\n",
            kind.canonical_dxf_name()
        ));
    }
    s.push_str("0\r\nENDSEC\r\n");
    s
}

fn dashed_drain_tables_dxf() -> &'static str {
    "0\r\nSECTION\r\n2\r\nTABLES\r\n\
     0\r\nTABLE\r\n2\r\nLTYPE\r\n\
     0\r\nLTYPE\r\n2\r\nCONTINUOUS\r\n70\r\n0\r\n3\r\nSolid\r\n72\r\n65\r\n73\r\n0\r\n40\r\n0.0\r\n\
     0\r\nLTYPE\r\n2\r\nDASH\r\n70\r\n0\r\n3\r\nDash\r\n72\r\n65\r\n73\r\n2\r\n40\r\n175.0\r\n49\r\n125.0\r\n74\r\n0\r\n49\r\n-50.0\r\n74\r\n0\r\n\
     0\r\nENDTAB\r\n\
     0\r\nTABLE\r\n2\r\nLAYER\r\n\
     0\r\nLAYER\r\n5\r\n10\r\n2\r\n0\r\n70\r\n0\r\n62\r\n7\r\n6\r\nCONTINUOUS\r\n\
     0\r\nLAYER\r\n5\r\n11\r\n2\r\nP-DRAIN\r\n70\r\n0\r\n62\r\n3\r\n6\r\nDASH\r\n\
     0\r\nENDTAB\r\n\
     0\r\nTABLE\r\n2\r\nSTYLE\r\n\
     0\r\nSTYLE\r\n5\r\n701\r\n2\r\nLeaderStyle\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.70\r\n50\r\n0.0\r\n3\r\nxcad-simplex.shx\r\n4\r\n\r\n\
     0\r\nENDTAB\r\n\
     0\r\nENDSEC\r\n"
}

fn seed_stale_v1_layout(data_dir: &Path, doc_id: &str, rev_id: &str, dxf_bytes: &[u8]) {
    let repo = StorageRepo::open(data_dir.join("xcad_meta.sqlite3")).unwrap();
    let pack = PackStore::open(data_dir.join("packs")).unwrap();
    let src_slice = pack.append_raw(VolumeKind::Source, dxf_bytes).unwrap();
    let empty_xcf = XcfScene::empty_model()
        .encode(XcfMode::Compact, XcfCompression::Raw)
        .unwrap();
    let xcf_slice = pack.append_zstd(VolumeKind::Xcf2d, &empty_xcf, 3).unwrap();
    let search_slice = pack
        .append_zstd(
            VolumeKind::Xcf2d,
            &XcfScene::empty_model()
                .encode(XcfMode::SearchIndex, XcfCompression::Raw)
                .unwrap(),
            3,
        )
        .unwrap();

    let doc = NewDocumentInput {
        doc_id: doc_id.into(),
        title: format!("{doc_id}.dxf"),
        created_at_ms: 1_700_000_000_000,
    };
    let rev = NewRevisionInput {
        rev_id: rev_id.into(),
        doc_id: doc_id.into(),
        rev_no: 1,
        source_sha256: format!("sha-{rev_id}"),
        source_format: "dxf".into(),
        source_vol_seq: src_slice.vol_seq,
        source_offset: src_slice.offset,
        source_stored_len: src_slice.stored_len,
        status: "ready".into(),
        created_at_ms: 1_700_000_000_000,
    };
    let layout = NewLayoutV2Input {
        layout_id: "lay-r01".into(),
        rev_id: rev_id.into(),
        layout_index: 0,
        name: "Model".into(),
        is_paper: false,
        xcf_vol_seq: xcf_slice.vol_seq,
        xcf_offset: xcf_slice.offset,
        xcf_stored_len: xcf_slice.stored_len,
        xcf_raw_len: xcf_slice.raw_len,
        etag: format!("{:016x}", xcf_slice.checksum_xxh3),
        prim_count: 0,
        xcf_mode: XcfMode::Compact as u8,
        tile_count: 0,
        conversion_state: "ready".into(),
        layout_generation: 1,
        search_vol_seq: search_slice.vol_seq,
        search_offset: search_slice.offset,
        search_stored_len: search_slice.stored_len,
        search_raw_len: search_slice.raw_len,
        search_etag: format!("{:016x}", search_slice.checksum_xxh3),
    };
    repo.insert_document_bundle_v2(&doc, &rev, &[layout], &[], &[], &[], &[])
        .unwrap();
}

// ============================================================================
// R01 - R13 Full-Pipeline Regression Tests
// ============================================================================

#[tokio::test]
async fn r01_outlier_block_excluded_from_model_extents_and_stale_encoder_v1_auto_upgrades() {
    let dir = TempDir::new().unwrap();

    // Main plan: 80 horizontal grid lines in [100_000..400_000] x [100_000..300_000]
    // plus one stray outlier block INSERT at 2.62e9!
    let mut ents = String::new();
    for i in 0..80 {
        let y = 100_000.0 + (i as f64) * 2500.0;
        ents.push_str(&format!(
            "0\r\nLINE\r\n8\r\n0\r\n10\r\n100000.0\r\n20\r\n{y}\r\n11\r\n400000.0\r\n21\r\n{y}\r\n"
        ));
    }
    ents.push_str(
        "0\r\nINSERT\r\n8\r\n0\r\n2\r\nOUTLIER_BLK\r\n10\r\n2620000000.0\r\n20\r\n-2620000000.0\r\n30\r\n0.0\r\n",
    );

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
         0\r\nBLOCK\r\n8\r\n0\r\n2\r\nOUTLIER_BLK\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n500\r\n21\r\n500\r\n\
         0\r\nENDBLK\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n{ents}0\r\nENDSEC\r\n0\r\nEOF\r\n"
    );

    // Start AppState & router FIRST so startup sweep cannot pre-upgrade the drawing,
    // THEN seed the stale encoder_version = 1 layout pointing to an empty XCF slice.
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);
    seed_stale_v1_layout(dir.path(), "doc-r01", "rev-r01", dxf.as_bytes());

    // Accessing /xcf must trigger request-driven auto-upgrade of encoder_version = 1 -> CURRENT_XCF_ENCODER_VERSION
    // and return the freshly encoded drawing with robust Model wcsExtents excluding 2.62e9!
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_version = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r01", "lay-r01").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r01")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(detail_resp.status(), StatusCode::OK);
        let detail_json: Value =
            serde_json::from_slice(&to_bytes(detail_resp.into_body(), 65536).await.unwrap())
                .unwrap();
        let ver = detail_json["layouts"][0]["encoderVersion"].as_i64();
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && candidate.lines.len() >= 80 {
            upgraded_scene = Some(candidate);
            upgraded_version = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(
        upgraded_version,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R01 stale encoder_version = 1 must upgrade to CURRENT_XCF_ENCODER_VERSION on request"
    );
    let scene = upgraded_scene.expect("R01 upgraded layout must contain >= 80 vectorized lines");
    let ext = scene.head.wcs_extents;
    let w = ext[2] - ext[0];
    let h = ext[3] - ext[1];
    assert!(
        w > 200_000.0 && w < 1_200_000.0 && h > 150_000.0 && h < 1_000_000.0,
        "R01 Model wcsExtents must reject 2.62e9 outlier block, got ext={ext:?} (w={w}, h={h})"
    );
}

#[tokio::test]
async fn r02_nested_xclip_zero_gap_leak_in_xcf_and_srh0_and_xclipframe_modes() {
    let ident_40 = "40\r\n1.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n\
                    40\r\n0.0\r\n40\r\n1.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n\
                    40\r\n0.0\r\n40\r\n0.0\r\n40\r\n1.0\r\n40\r\n0.0\r\n";

    let build_dxf = |xclipframe: u8| -> String {
        format!(
            "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
             9\r\n$XCLIPFRAME\r\n280\r\n{xclipframe}\r\n0\r\nENDSEC\r\n\
             0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
             0\r\nBLOCK\r\n8\r\n0\r\n2\r\nINNER_PLAN\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
             0\r\nLINE\r\n8\r\n0\r\n10\r\n500\r\n20\r\n0\r\n11\r\n500\r\n21\r\n3000\r\n\
             0\r\nLINE\r\n8\r\n0\r\n10\r\n50\r\n20\r\n100\r\n11\r\n50\r\n21\r\n900\r\n\
             0\r\nSOLID\r\n8\r\n0\r\n10\r\n200\r\n20\r\n1200\r\n11\r\n800\r\n21\r\n1200\r\n12\r\n200\r\n22\r\n1800\r\n13\r\n800\r\n23\r\n1800\r\n\
             0\r\nTEXT\r\n8\r\n0\r\n10\r\n300\r\n20\r\n1500\r\n40\r\n80\r\n1\r\nGAP_LEAK_TEXT\r\n\
             0\r\nTEXT\r\n8\r\n0\r\n10\r\n10\r\n20\r\n500\r\n40\r\n5\r\n1\r\nOUTER_SIDE_LEAK\r\n\
             0\r\nTEXT\r\n8\r\n0\r\n10\r\n200\r\n20\r\n400\r\n40\r\n40\r\n1\r\nLOWER_KEEP\r\n\
             0\r\nTEXT\r\n8\r\n0\r\n10\r\n200\r\n20\r\n2400\r\n40\r\n40\r\n1\r\nUPPER_KEEP\r\n\
             0\r\nENDBLK\r\n\
             0\r\nBLOCK\r\n8\r\n0\r\n2\r\nOUTER_WRAP\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
             0\r\nINSERT\r\n5\r\n210\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n211\r\n102\r\n}}\r\n8\r\n0\r\n2\r\nINNER_PLAN\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
             0\r\nINSERT\r\n5\r\n220\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n221\r\n102\r\n}}\r\n8\r\n0\r\n2\r\nINNER_PLAN\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
             0\r\nENDBLK\r\n\
             0\r\nENDSEC\r\n\
             0\r\nSECTION\r\n2\r\nENTITIES\r\n\
             0\r\nINSERT\r\n5\r\n200\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n201\r\n102\r\n}}\r\n8\r\n0\r\n2\r\nOUTER_WRAP\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
             0\r\nENDSEC\r\n\
             0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
             0\r\nDICTIONARY\r\n5\r\n201\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n350\r\n202\r\n\
             0\r\nDICTIONARY\r\n5\r\n202\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n350\r\n203\r\n\
             0\r\nSPATIAL_FILTER\r\n5\r\n203\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
             70\r\n2\r\n10\r\n100.0\r\n20\r\n0.0\r\n10\r\n900.0\r\n20\r\n3000.0\r\n71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n{ident_40}{ident_40}290\r\n0\r\n\
             0\r\nDICTIONARY\r\n5\r\n211\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n350\r\n212\r\n\
             0\r\nDICTIONARY\r\n5\r\n212\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n350\r\n213\r\n\
             0\r\nSPATIAL_FILTER\r\n5\r\n213\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
             70\r\n2\r\n10\r\n0.0\r\n20\r\n0.0\r\n10\r\n1000.0\r\n20\r\n1000.0\r\n71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n{ident_40}{ident_40}290\r\n0\r\n\
             0\r\nDICTIONARY\r\n5\r\n221\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n350\r\n222\r\n\
             0\r\nDICTIONARY\r\n5\r\n222\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n350\r\n223\r\n\
             0\r\nSPATIAL_FILTER\r\n5\r\n223\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
             70\r\n2\r\n10\r\n0.0\r\n20\r\n2000.0\r\n10\r\n1000.0\r\n20\r\n3000.0\r\n71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n{ident_40}{ident_40}290\r\n0\r\n\
             0\r\nENDSEC\r\n0\r\nEOF\r\n"
        )
    };

    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // $XCLIPFRAME = 0: zero leaked lines, tris, texts, or SRH0 runs inside child gap band y in (1005..1995)
    // AND zero leaked side lines/texts outside outer parent clip x in [100..900]!
    let up0 = upload_dxf(&app, "r02_f0.dxf", &build_dxf(0)).await;
    let scene0 = fetch_layout_xcf(&app, &up0.doc_id, &up0.layouts[0].0).await;
    let search0 = fetch_layout_search(&app, &up0.doc_id, &up0.layouts[0].0).await;
    let ox0 = scene0.head.origin_f64[0];
    let oy0 = scene0.head.origin_f64[1];

    let gap_lines = scene0
        .lines
        .iter()
        .filter(|l| {
            let y0 = f64::from(l.p0[1]) + oy0;
            let y1 = f64::from(l.p1[1]) + oy0;
            y0.max(y1) > 1005.0 && y0.min(y1) < 1995.0
        })
        .count();
    assert_eq!(
        gap_lines, 0,
        "R02 gap band y=(1005..1995) must have 0 lines"
    );
    let side_leak_lines = scene0
        .lines
        .iter()
        .filter(|l| {
            let x0 = f64::from(l.p0[0]) + ox0;
            let x1 = f64::from(l.p1[0]) + ox0;
            x0.min(x1) < 95.0
        })
        .count();
    assert_eq!(
        side_leak_lines, 0,
        "R02 outer parent XCLIP [100..900] must cull X=50 side line inside child clip"
    );
    assert_eq!(
        scene0.tris.len(),
        0,
        "R02 solid inside clipped-out gap band must be culled"
    );
    assert!(
        search0
            .search_runs
            .iter()
            .all(|r| run_text(&search0, r) != "GAP_LEAK_TEXT"),
        "R02 clipped-out gap text must not appear in SRH0"
    );
    assert!(
        search0
            .search_runs
            .iter()
            .all(|r| run_text(&search0, r) != "OUTER_SIDE_LEAK"),
        "R02 outer parent XCLIP [100..900] must cull OUTER_SIDE_LEAK text inside child clip"
    );
    assert!(
        search0
            .search_runs
            .iter()
            .any(|r| run_text(&search0, r) == "LOWER_KEEP")
            && search0
                .search_runs
                .iter()
                .any(|r| run_text(&search0, r) == "UPPER_KEEP"),
        "R02 inside clipped texts must remain searchable"
    );

    // $XCLIPFRAME = 1 & 2: outer [100..900, 0..3000] (4 edges) + 2 inner filters clipped against outer
    // (2 horizontal edges each along y=0/1000 and y=2000/3000 within x=[100..900]) = +8 clip-frame edges.
    // Verify the exact layer_id of all 8 newly added clip-frame LIN0 edges carries
    // LAYER_FLAG_PLOTTABLE in scene1 (XCLIPFRAME=1) and omits it in scene2 (XCLIPFRAME=2).
    fn collect_frame_lines(sc: &XcfScene) -> Vec<&xcad_core::XcfLineRecord> {
        let ox = sc.head.origin_f64[0];
        let oy = sc.head.origin_f64[1];
        sc.lines
            .iter()
            .filter(|l| {
                let x0 = f64::from(l.p0[0]) + ox;
                let y0 = f64::from(l.p0[1]) + oy;
                let x1 = f64::from(l.p1[0]) + ox;
                let y1 = f64::from(l.p1[1]) + oy;
                let is_vert_border = (x0 - x1).abs() < 1e-3
                    && ((x0 - 100.0).abs() < 1e-3 || (x0 - 900.0).abs() < 1e-3);
                let is_horiz_border = (y0 - y1).abs() < 1e-3
                    && ((y0 - 0.0).abs() < 1e-3
                        || (y0 - 1000.0).abs() < 1e-3
                        || (y0 - 2000.0).abs() < 1e-3
                        || (y0 - 3000.0).abs() < 1e-3)
                    && (x1 - x0).abs() > 750.0;
                is_vert_border || is_horiz_border
            })
            .collect()
    }

    assert_eq!(
        collect_frame_lines(&scene0).len(),
        0,
        "R02 XCLIPFRAME=0 must emit 0 clip-frame border edges"
    );

    let up1 = upload_dxf(&app, "r02_f1.dxf", &build_dxf(1)).await;
    let scene1 = fetch_layout_xcf(&app, &up1.doc_id, &up1.layouts[0].0).await;
    assert_eq!(
        scene1.lines.len(),
        scene0.lines.len() + 8,
        "R02 XCLIPFRAME=1 must add 8 clip-frame border edges"
    );
    let frame1 = collect_frame_lines(&scene1);
    assert_eq!(
        frame1.len(),
        8,
        "R02 expected 8 clip-frame border lines in scene1"
    );
    for l in &frame1 {
        let layer = &scene1.layers[usize::from(l.layer_id)];
        assert_ne!(
            layer.flags & LAYER_FLAG_PLOTTABLE,
            0,
            "R02 XCLIPFRAME=1 clip-frame line layer_id={} must be plottable",
            l.layer_id
        );
    }

    let up2 = upload_dxf(&app, "r02_f2.dxf", &build_dxf(2)).await;
    let scene2 = fetch_layout_xcf(&app, &up2.doc_id, &up2.layouts[0].0).await;
    assert_eq!(
        scene2.lines.len(),
        scene0.lines.len() + 8,
        "R02 XCLIPFRAME=2 must add 8 display-only clip-frame border edges"
    );
    let frame2 = collect_frame_lines(&scene2);
    assert_eq!(
        frame2.len(),
        8,
        "R02 expected 8 clip-frame border lines in scene2"
    );
    for l in &frame2 {
        let layer = &scene2.layers[usize::from(l.layer_id)];
        assert_eq!(
            layer.flags & LAYER_FLAG_PLOTTABLE,
            0,
            "R02 XCLIPFRAME=2 clip-frame line layer_id={} must be non-plottable",
            l.layer_id
        );
    }
}

#[tokio::test]
async fn r03_scaled_block_ocs_hatch_and_schedule_sheet_grid_symbols() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // Build 2x2 Sheet (mode=2 row/col grid inheritance + ^B{BLOCK=UnitEquipBox;FLAG=27;}{$TEXT$=ALE;})
    let mut w_sh = DwgBitWriter::new();
    w_sh.write_basic_header(150.0);
    w_sh.write_rc(4); // sheet_ver = 4
    w_sh.write_rc(1); // default CellAttr
    w_sh.write_rc(0);
    for _ in 0..3 {
        w_sh.write_rc(1);
        w_sh.write_rc(1); // visible table border/inner_h/inner_v
        w_sh.write_bs(0);
        w_sh.push_handle(0);
        w_sh.write_bd(0.0);
    }
    // TitleHeader (show=0)
    w_sh.write_rc(1);
    w_sh.write_rc(1);
    w_sh.write_rc(2);
    w_sh.write_rc(0);
    w_sh.write_bd(7.0);
    w_sh.write_rc(0);
    w_sh.write_rc(1);
    w_sh.write_bs(0);
    w_sh.write_rc(1);
    w_sh.write_rc(0);
    w_sh.write_string("");
    w_sh.write_rc(1);
    w_sh.write_rc(0);
    // 2 cols (12 mm -> 1800 mm), mode = 2 inherit
    w_sh.write_bs(2);
    for _ in 0..2 {
        w_sh.write_rc(1);
        w_sh.write_rc(1);
        w_sh.write_rc(0);
        w_sh.write_rc(1);
        w_sh.write_rc(2);
        w_sh.write_rc(0);
        w_sh.write_bd(12.0);
    }
    // 2 rows (7 mm -> 1050 mm), mode = 2 inherit
    w_sh.write_bs(2);
    for _ in 0..2 {
        w_sh.write_rc(1);
        w_sh.write_rc(1);
        w_sh.write_rc(2);
        w_sh.write_rc(0);
        w_sh.write_bd(7.0);
        w_sh.write_rc(0);
    }
    w_sh.write_bs(0); // n_merged = 0
    for txt in [
        "^B{BLOCK=UnitEquipBox;FLAG=27;}{$TEXT$=ALE;$TEXTSTYLE$=_TEL_ATTDEF;}",
        "PANEL-A",
        "QTY",
        "12",
    ] {
        w_sh.write_rc(1);
        w_sh.write_bs(0);
        w_sh.write_rc(1);
        w_sh.write_rc(0);
        w_sh.write_string(txt);
    }
    w_sh.write_bd(7.0);
    w_sh.write_rc(7);
    w_sh.write_3bd([5000.0, 0.0, 0.0]);
    w_sh.write_bd(0.0);
    w_sh.write_rc(0);

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}\
         0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
         0\r\nBLOCK\r\n5\r\n301\r\n330\r\n302\r\n8\r\n0\r\n2\r\nUnitEquipBox\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n-0.65\r\n20\r\n0\r\n11\r\n0.65\r\n21\r\n0\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n-0.65\r\n20\r\n0.65\r\n11\r\n0.65\r\n21\r\n0.65\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n-0.65\r\n20\r\n0\r\n11\r\n-0.65\r\n21\r\n0.65\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n0.65\r\n20\r\n0\r\n11\r\n0.65\r\n21\r\n0.65\r\n\
         0\r\nENDBLK\r\n\
         0\r\nBLOCK\r\n5\r\n303\r\n330\r\n304\r\n8\r\n0\r\n2\r\nSCALED_HATCH_BLK\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nHATCH\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n210\r\n0\r\n220\r\n0\r\n230\r\n1\r\n\
         2\r\nANSI31\r\n70\r\n0\r\n71\r\n0\r\n91\r\n1\r\n92\r\n2\r\n72\r\n0\r\n73\r\n1\r\n93\r\n4\r\n\
         10\r\n0\r\n20\r\n0\r\n10\r\n20\r\n20\r\n0\r\n10\r\n20\r\n20\r\n20\r\n10\r\n0\r\n20\r\n20\r\n\
         75\r\n0\r\n76\r\n1\r\n52\r\n0\r\n41\r\n1.0\r\n77\r\n0\r\n78\r\n1\r\n\
         53\r\n45.0\r\n43\r\n0.0\r\n44\r\n0.0\r\n45\r\n-2.0\r\n46\r\n2.0\r\n79\r\n0\r\n\
         0\r\nENDBLK\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         0\r\nINSERT\r\n8\r\n0\r\n2\r\nSCALED_HATCH_BLK\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n41\r\n100.0\r\n42\r\n100.0\r\n43\r\n1.0\r\n\
         {}\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::Sheet]),
        w_sh.to_dxf_proxy("310", "0", 500)
    );

    let up = upload_dxf(&app, "r03_hatch_sheet.dxf", &dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    // 1. Scaled block OCS HATCH must emit patterned hatch LIN0 strokes and NOT degrade to translucent washout TRI0!
    let hatch_lines = scene
        .lines
        .iter()
        .filter(|l| (unpack_order_flags(l.order_and_flags) & LINE_FLAG_HATCH_PATTERN) != 0)
        .count();
    assert!(
        hatch_lines >= 4,
        "R03 scaled block OCS HATCH must emit pattern strokes, got {hatch_lines}"
    );
    assert_eq!(
        scene.tris.len(),
        0,
        "R03 patterned HATCH must not degrade into solid washout triangles"
    );

    // 2. Sheet inner horizontal grid (y = 1050) and inner vertical grid (x = 5000 + 1800 = 6800) must exist.
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];
    let has_inner_h = scene.lines.iter().any(|l| {
        let x0 = f64::from(l.p0[0]) + ox;
        let y0 = f64::from(l.p0[1]) + oy;
        let x1 = f64::from(l.p1[0]) + ox;
        let y1 = f64::from(l.p1[1]) + oy;
        (y0 - 1050.0).abs() < 2.0 && (y1 - 1050.0).abs() < 2.0 && (x1 - x0).abs() > 3000.0
    });
    let has_inner_v = scene.lines.iter().any(|l| {
        let x0 = f64::from(l.p0[0]) + ox;
        let y0 = f64::from(l.p0[1]) + oy;
        let x1 = f64::from(l.p1[0]) + ox;
        let y1 = f64::from(l.p1[1]) + oy;
        (x0 - 6800.0).abs() < 2.0 && (x1 - 6800.0).abs() < 2.0 && (y1 - y0).abs() > 1800.0
    });
    assert!(
        has_inner_h && has_inner_v,
        "R03 Sheet mode==2 row/col inheritance must emit complete inner H & V grid lines"
    );

    // 3. ^B{BLOCK=UnitEquipBox;FLAG=27;}{$TEXT$=ALE;...} preserves "ALE" and excludes "_TEL_ATTDEF".
    assert!(
        search
            .search_runs
            .iter()
            .any(|r| run_text(&search, r) == "ALE"),
        "R03 Sheet symbol block must retain template text 'ALE'"
    );
    assert!(
        search
            .search_runs
            .iter()
            .all(|r| !run_text(&search, r).contains("_TEL_ATTDEF")),
        "R03 Sheet must filter out raw $TEXTSTYLE$ token '_TEL_ATTDEF'"
    );
}

#[tokio::test]
async fn r04_truetype_cjk_ascii_width_mirrtext_upright_and_attmode_hidden_attrib() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
9\r\n$MIRRTEXT\r\n70\r\n0\r\n\
9\r\n$ATTMODE\r\n70\r\n1\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n5\r\n41\r\n2\r\nCJK_TTF\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.7\r\n50\r\n0.0\r\n3\r\nsimhei.ttf\r\n4\r\n\r\n\
1001\r\nACAD\r\n1000\r\nSimHei\r\n1071\r\n0\r\n\
0\r\nENDTAB\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\nBAY_BLK\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
0\r\nTEXT\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n40\r\n500.0\r\n41\r\n0.7\r\n7\r\nCJK_TTF\r\n1\r\n2400*5300\r\n\
0\r\nENDBLK\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\nTAG_BLK\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
0\r\nCIRCLE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n40\r\n100.0\r\n\
0\r\nENDBLK\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nINSERT\r\n8\r\n0\r\n2\r\nBAY_BLK\r\n10\r\n2000\r\n20\r\n0\r\n30\r\n0\r\n41\r\n-1.0\r\n42\r\n1.0\r\n43\r\n1.0\r\n\
0\r\nINSERT\r\n8\r\n0\r\n66\r\n1\r\n2\r\nTAG_BLK\r\n10\r\n6000\r\n20\r\n0\r\n30\r\n0\r\n\
0\r\nATTRIB\r\n8\r\n0\r\n10\r\n6000\r\n20\r\n300\r\n40\r\n250\r\n1\r\nVISIBLE_TAG\r\n2\r\nVIS\r\n70\r\n0\r\n\
0\r\nATTRIB\r\n8\r\n0\r\n10\r\n6000\r\n20\r\n-300\r\n40\r\n250\r\n1\r\nHIDDEN_SECRET\r\n2\r\nHID\r\n70\r\n1\r\n\
0\r\nSEQEND\r\n8\r\n0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let up = upload_dxf(&app, "r04_text_attrib.dxf", dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    // 1. $MIRRTEXT=0: all TXT0 quads must have positive determinant and upright basis.
    assert!(
        !scene.texts.is_empty(),
        "R04 expected TrueType TXT0 for 2400*5300"
    );
    for t in &scene.texts {
        let det = f64::from(t.basis_u[0]) * f64::from(t.basis_v[1])
            - f64::from(t.basis_u[1]) * f64::from(t.basis_v[0]);
        assert!(
            det > 0.0 && t.basis_u[0] > 0.0 && t.basis_v[1] > 0.0,
            "R04 MIRRTEXT=0 text must stay upright, got u={:?}, v={:?}, det={det}",
            t.basis_u,
            t.basis_v
        );
    }

    // 2. Half-width ASCII width of "2400*5300" (h=500, wf=0.7) must fit inside a 2400 mm bay (< 1800 mm).
    let bay_run = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "2400*5300")
        .expect("R04 expected 2400*5300 in SRH0");
    let bay_bb = run_wcs_bbox(&search, bay_run);
    let bay_w = bay_bb[2] - bay_bb[0];
    assert!(
        bay_w > 1200.0 && bay_w < 1900.0,
        "R04 TrueType CJK half-width ASCII '2400*5300' must fit inside 2400mm bay, got width={bay_w}"
    );

    // 3. $ATTMODE=1: hidden ATTRIB ("HIDDEN_SECRET", flags=1) excluded from TXT0 and SRH0;
    //    visible ATTRIB ("VISIBLE_TAG", flags=0) included!
    assert!(
        search
            .search_runs
            .iter()
            .all(|r| run_text(&search, r) != "HIDDEN_SECRET"),
        "R04 hidden ATTRIB under $ATTMODE=1 must be excluded from SRH0"
    );
    assert!(
        search
            .search_runs
            .iter()
            .any(|r| run_text(&search, r) == "VISIBLE_TAG"),
        "R04 visible ATTRIB under $ATTMODE=1 must remain in SRH0"
    );
}

#[tokio::test]
async fn r05_complex_linetype_upright_text_and_thin_wide_polyline_hairline_backup() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nLTYPE\r\n\
0\r\nLTYPE\r\n2\r\nWIRE_BC\r\n70\r\n0\r\n3\r\nWire BC\r\n72\r\n65\r\n73\r\n2\r\n40\r\n4000.0\r\n\
49\r\n2000.0\r\n74\r\n0\r\n\
49\r\n-2000.0\r\n74\r\n10\r\n75\r\n0\r\n340\r\n55\r\n46\r\n1.0\r\n50\r\n0.0\r\n44\r\n-500.0\r\n45\r\n-200.0\r\n9\r\nBC\r\n\
0\r\nENDTAB\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n5\r\n55\r\n2\r\nLtTTF\r\n70\r\n0\r\n40\r\n400.0\r\n41\r\n0.8\r\n50\r\n0.0\r\n3\r\nsimhei.ttf\r\n4\r\n\r\n\
1001\r\nACAD\r\n1000\r\nSimHei\r\n1071\r\n0\r\n\
0\r\nENDTAB\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n6\r\nWIRE_BC\r\n10\r\n20000\r\n20\r\n10000\r\n11\r\n0\r\n21\r\n10000\r\n\
0\r\nLWPOLYLINE\r\n8\r\n0\r\n62\r\n2\r\n70\r\n0\r\n90\r\n2\r\n43\r\n100.0\r\n\
10\r\n0\r\n20\r\n0\r\n10\r\n100000\r\n20\r\n0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n100000\r\n11\r\n100000\r\n21\r\n100000\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let up = upload_dxf(&app, "r05_ltype_wide_hairline.dxf", dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;

    // 1. Complex LTYPE upright embedded text "BC" on reversed (right-to-left) line must stay upright!
    assert!(
        scene.texts.len() >= 2,
        "R05 expected embedded upright BC text instances, got {}",
        scene.texts.len()
    );
    for t in &scene.texts {
        assert!(
            t.basis_u[0] > 0.0 && t.basis_v[1] > 0.0,
            "R05 upright complex LTYPE text must stay right-side-up, got u={:?}, v={:?}",
            t.basis_u,
            t.basis_v
        );
    }

    // 2. Thin yellow wide polyline (width=100 under 100,000 span) must emit BOTH TRI0 ribbon AND 1px LIN0 backup!
    let yellow_tris: Vec<_> = scene
        .tris
        .iter()
        .filter(|t| t.rgba == [255, 255, 0, 255])
        .collect();
    let yellow_lines: Vec<_> = scene
        .lines
        .iter()
        .filter(|l| l.rgba == [255, 255, 0, 255])
        .collect();
    assert!(!yellow_tris.is_empty(), "R05 thin wide ribbon TRI0 missing");
    assert_eq!(
        yellow_lines.len(),
        1,
        "R05 thin wide ribbon under 100k layout span must emit 1 hairline LIN0 backup"
    );
    assert_eq!(yellow_lines[0].lwt_01mm, 0);
    assert_ne!(
        unpack_order_flags(yellow_lines[0].order_and_flags) & LINE_FLAG_LINETYPE_DASH,
        0
    );
    assert_eq!(
        yellow_lines[0].order_and_flags & MAX_DRAW_ORDER,
        yellow_tris[0].order_and_flags & MAX_DRAW_ORDER
    );
}

#[tokio::test]
async fn r06_dimension2_order_trough_cable_tray_efitting_and_meter_equipment() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // 1. Horizontal Dimension2: unit_scale=150, dim_angle=0, dim_line_dist=-15.0 -> y = -2250.0 (no origin fly-lines!)
    let mut w_dim = DwgBitWriter::new();
    w_dim.write_basic_header(150.0);
    w_dim.write_rc(1); // dim_ver = 1
    w_dim.write_3bd([5000.0, 5000.0, 0.0]);
    w_dim.write_bd(0.0); // dim_angle = 0 rad
    w_dim.write_bd(-15.0); // dim_line_dist paper mm -> -2250 mm -> y = 2750
    w_dim.push_handle(0);
    w_dim.write_bs(2);
    w_dim.write_bd(8400.0);
    w_dim.write_bd(8400.0);
    w_dim.write_bs(0);

    // 2. Trough CableTray (Style=0, SegShow=1 -> 0 rungs, only 2 side rails + 2 end caps)
    let mut w_tray = DwgBitWriter::new();
    write_prop_map_header(
        &mut w_tray,
        &[
            ("Start$point3d", PropVal::Pt3([5000.0, 10_000.0, 0.0])),
            ("End$point3d", PropVal::Pt3([7000.0, 10_000.0, 0.0])),
            ("B$double", PropVal::F64(300.0)),
            ("Style$int", PropVal::I32(0)),
            ("SegShow$int", PropVal::I32(1)),
            ("SegLen$double", PropVal::F64(500.0)),
        ],
    );
    write_empty_pipe_base(&mut w_tray);
    w_tray.write_bs(1);

    // 3. 3-port EFitting T-junction
    let mut w_ef = DwgBitWriter::new();
    write_prop_map_header(
        &mut w_ef,
        &[
            ("Mid$point3d", PropVal::Pt3([8000.0, 10_000.0, 0.0])),
            (
                "connectPoint1$point3d",
                PropVal::Pt3([9000.0, 10_000.0, 0.0]),
            ),
            (
                "connectPoint2$point3d",
                PropVal::Pt3([7000.0, 10_000.0, 0.0]),
            ),
            (
                "connectPoint3$point3d",
                PropVal::Pt3([8000.0, 11_000.0, 0.0]),
            ),
            ("MajBrB$double", PropVal::F64(400.0)),
            ("db3$double", PropVal::F64(200.0)),
        ],
    );

    // 4. Meter-unit Equipment (`unit_scale = 0.5 < 5.0`) linked to block handle 0x3001 inside a 1000x parent block!
    let mut w_eq = DwgBitWriter::new();
    w_eq.write_basic_header(0.5);
    w_eq.write_rc(1);
    w_eq.write_rc(1);
    w_eq.write_rc(1);
    for b in [1u8, 0, 1, 0, 0] {
        w_eq.write_rc(b);
    }
    w_eq.write_bd(0.0);
    w_eq.write_3bd([12.0, 8.0, 0.0]); // 12m, 8m -> 12000mm, 8000mm inside 1000x parent block
    w_eq.write_3bd([1.0, 0.0, 0.0]);
    w_eq.push_handle(0);
    w_eq.push_handle(0x3001);

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}\
         0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
         0\r\nBLOCK\r\n5\r\n3000\r\n330\r\n3001\r\n8\r\n0\r\n2\r\nEQUIP_SYM_MM\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nLINE\r\n8\r\n0\r\n62\r\n6\r\n10\r\n-250\r\n20\r\n0\r\n11\r\n250\r\n21\r\n0\r\n\
         0\r\nENDBLK\r\n\
         0\r\nBLOCK\r\n5\r\n3010\r\n330\r\n3011\r\n8\r\n0\r\n2\r\nMETER_HOST_BLK\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         {}\
         0\r\nENDBLK\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         {}{}{}\
         0\r\nINSERT\r\n8\r\n0\r\n2\r\nMETER_HOST_BLK\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n41\r\n1000.0\r\n42\r\n1000.0\r\n43\r\n1.0\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[
            AecClassKind::Dimension2,
            AecClassKind::CableTray,
            AecClassKind::EFitting,
            AecClassKind::Equipment,
        ]),
        w_eq.to_dxf_proxy("604", "0", 503),
        w_dim.to_dxf_proxy("601", "0", 500),
        w_tray.to_dxf_proxy("602", "0", 501),
        w_ef.to_dxf_proxy("603", "0", 502),
    );

    let up = upload_dxf(&app, "r06_dim_mep_equip.dxf", &dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];

    // 1. Dimension2 main line sits horizontally near y = 2750 (5000 - 2250), ZERO origin fly-lines near (0, 0).
    let has_dim_line = scene.lines.iter().any(|l| {
        let y0 = f64::from(l.p0[1]) + oy;
        let y1 = f64::from(l.p1[1]) + oy;
        let dx = (f64::from(l.p1[0]) - f64::from(l.p0[0])).abs();
        (y0 - 2750.0).abs() < 10.0 && (y1 - 2750.0).abs() < 10.0 && dx > 15_000.0
    });
    assert!(
        has_dim_line,
        "R06 Dimension2 must emit horizontal dim line at y=2750"
    );
    let has_origin_fly = scene.lines.iter().any(|l| {
        let x0 = f64::from(l.p0[0]) + ox;
        let y0 = f64::from(l.p0[1]) + oy;
        let x1 = f64::from(l.p1[0]) + ox;
        let y1 = f64::from(l.p1[1]) + oy;
        x0.hypot(y0) < 100.0 || x1.hypot(y1) < 100.0
    });
    assert!(
        !has_origin_fly,
        "R06 Dimension2 must never emit radial fly-lines to origin (0,0)"
    );

    // 2. Positive CableTray side-rail check (>= 2 horizontal rails) & positive EFitting segment check (>= 4)
    //    before asserting Style=0 trough CableTray emits 0 vertical interior rungs.
    let tray_rails = scene
        .lines
        .iter()
        .filter(|l| {
            let x0 = f64::from(l.p0[0]) + ox;
            let x1 = f64::from(l.p1[0]) + ox;
            let y0 = f64::from(l.p0[1]) + oy;
            let y1 = f64::from(l.p1[1]) + oy;
            (y0 - y1).abs() < 2.0
                && x0.min(x1) >= 4950.0
                && x0.max(x1) <= 7050.0
                && (x1 - x0).abs() > 1500.0
                && y0 > 9750.0
                && y0 < 10_250.0
        })
        .count();
    assert!(
        tray_rails >= 2,
        "R06 CableTray must emit >= 2 horizontal side rails, got {tray_rails}"
    );
    let efitting_lines = scene
        .lines
        .iter()
        .filter(|l| {
            let x0 = f64::from(l.p0[0]) + ox;
            let x1 = f64::from(l.p1[0]) + ox;
            let y0 = f64::from(l.p0[1]) + oy;
            let y1 = f64::from(l.p1[1]) + oy;
            let mx = 0.5 * (x0 + x1);
            let my = 0.5 * (y0 + y1);
            (6950.0..=9050.0).contains(&mx) && (9700.0..=11_100.0).contains(&my)
        })
        .count();
    assert!(
        efitting_lines >= 4,
        "R06 3-port EFitting must emit >= 4 fitting segments, got {efitting_lines}"
    );
    let tray_rungs = scene
        .lines
        .iter()
        .filter(|l| {
            let x0 = f64::from(l.p0[0]) + ox;
            let x1 = f64::from(l.p1[0]) + ox;
            let y0 = f64::from(l.p0[1]) + oy;
            let y1 = f64::from(l.p1[1]) + oy;
            (x0 - x1).abs() < 2.0
                && x0 > 5050.0
                && x0 < 6950.0
                && (y0 - y1).abs() > 200.0
                && y0.min(y1) > 9700.0
                && y0.max(y1) < 10_300.0
        })
        .count();
    assert_eq!(
        tray_rungs, 0,
        "R06 Style=0 trough CableTray must emit 0 interior rungs"
    );

    // 3. Meter-unit Equipment (`0.001x` * `1000x` parent block) produces a 500 mm magenta symbol at (12000, 8000) —
    //    NOT a 500,000 mm giant block!
    let eq_line = scene
        .lines
        .iter()
        .find(|l| l.rgba == [255, 0, 255, 255])
        .expect("R06 expected magenta meter-unit Equipment symbol line");
    let eq_len = (f64::from(eq_line.p1[0]) - f64::from(eq_line.p0[0]))
        .hypot(f64::from(eq_line.p1[1]) - f64::from(eq_line.p0[1]));
    assert!(
        (eq_len - 500.0).abs() < 5.0,
        "R06 meter-unit Equipment must scale by 0.001x inside 1000x parent -> 500mm, got {eq_len}"
    );
}

#[tokio::test]
async fn r07_paper_space_pext_extents_and_multi_viewport_clipping() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
9\r\n$PEXTMIN\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
9\r\n$PEXTMAX\r\n10\r\n420.0\r\n20\r\n297.0\r\n30\r\n0.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nSOLID\r\n8\r\n0\r\n62\r\n1\r\n10\r\n-500\r\n20\r\n-500\r\n11\r\n500\r\n21\r\n-500\r\n12\r\n-500\r\n22\r\n500\r\n13\r\n500\r\n23\r\n500\r\n\
0\r\nLWPOLYLINE\r\n5\r\nC1\r\n8\r\n0\r\n67\r\n1\r\n90\r\n3\r\n70\r\n1\r\n\
10\r\n240\r\n20\r\n50\r\n10\r\n360\r\n20\r\n50\r\n10\r\n300\r\n20\r\n200\r\n\
0\r\nVIEWPORT\r\n5\r\nA1\r\n8\r\n0\r\n67\r\n1\r\n68\r\n2\r\n69\r\n2\r\n\
10\r\n100\r\n20\r\n125\r\n40\r\n120\r\n41\r\n150\r\n12\r\n0\r\n22\r\n0\r\n45\r\n150\r\n\
0\r\nVIEWPORT\r\n5\r\nA2\r\n8\r\n0\r\n67\r\n1\r\n68\r\n2\r\n69\r\n3\r\n\
10\r\n300\r\n20\r\n125\r\n40\r\n120\r\n41\r\n150\r\n12\r\n0\r\n22\r\n0\r\n45\r\n150\r\n340\r\nC1\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let up = upload_dxf(&app, "r07_paper_multi_vp.dxf", dxf).await;
    let paper = up
        .layouts
        .iter()
        .find(|(_, _, is_paper)| *is_paper)
        .expect("R07 expected Paper Space layout");
    let paper_scene = fetch_layout_xcf(&app, &up.doc_id, &paper.0).await;

    assert!(
        paper_scene.viewports.len() >= 2,
        "R07 Paper layout must preserve >= 2 active viewports, got {}",
        paper_scene.viewports.len()
    );
    assert!(
        !paper_scene.clip_verts.is_empty(),
        "R07 non-rectangular viewport must emit VPC0 clip vertices"
    );
    let ext = paper_scene.head.wcs_extents;
    assert!(
        ext[0] >= -50.0 && ext[1] >= -50.0 && ext[2] <= 500.0 && ext[3] <= 350.0,
        "R07 Paper layout extents must remain bounded to sheet + viewports, got {ext:?}"
    );

    // Also verify $PEXTMIN/$PEXTMAX fallback on an empty Paper Space layout (0 entities).
    let empty_paper_dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
9\r\n$PEXTMIN\r\n10\r\n10.0\r\n20\r\n20.0\r\n30\r\n0.0\r\n\
9\r\n$PEXTMAX\r\n10\r\n430.0\r\n20\r\n317.0\r\n30\r\n0.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n5\r\n76F\r\n330\r\n770\r\n8\r\n0\r\n2\r\n*Paper_Space0\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
0\r\nENDBLK\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n0\r\n11\r\n100\r\n21\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nLAYOUT\r\n5\r\n771\r\n100\r\nAcDbLayout\r\n1\r\nEmptySheet\r\n71\r\n1\r\n330\r\n770\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let up_empty = upload_dxf(&app, "r07_empty_paper_pext.dxf", empty_paper_dxf).await;
    let empty_paper = up_empty
        .layouts
        .iter()
        .find(|(_, name, is_paper)| *is_paper && name == "EmptySheet")
        .expect("R07 expected empty Paper Space layout 'EmptySheet'");
    let empty_scene = fetch_layout_xcf(&app, &up_empty.doc_id, &empty_paper.0).await;
    assert_eq!(
        empty_scene.head.wcs_extents,
        [10.0, 20.0, 430.0, 317.0],
        "R07 empty Paper Space layout must fall back to $PEXTMIN/$PEXTMAX"
    );
}

#[tokio::test]
async fn r08_multileader_sentinel_tail_anchors_shelf_and_keeps_gap_band_empty() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let s = 100.0;
    let shelf_pt = [5000.0, 1000.0];
    let text_h = 3.5 * s;

    let mut w = DwgBitWriter::new();
    w.write_basic_header(s);
    w.write_rc(1);
    w.push_handle(0x701);
    w.write_bd(3.5);
    w.write_rc(3); // ml_ver = 3
    w.write_rc(0);
    w.write_2rd(shelf_pt);
    w.write_bd(45.0);
    w.write_rc(1); // arrow_type before top_str
    w.write_string("SUMP-PIPE");
    w.write_string("DRAIN-NOTE");
    w.write_rc(1);
    w.write_2rd([4200.0, 400.0]);
    w.write_bd(3.0);
    w.write_bd(-1000.0); // sentinel tail!
    w.write_rc(3);

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}{}\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n{}0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::MultiLeader]),
        dashed_drain_tables_dxf(),
        w.to_dxf_proxy("801", "0", 500)
    );

    let up = upload_dxf(&app, "r08_multileader_sentinel.dxf", &dxf).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    let mut seen_top = false;
    let mut seen_bot = false;
    for run in &search.search_runs {
        let txt = run_text(&search, run);
        let bb = run_wcs_bbox(&search, run);
        let cy = 0.5 * (bb[1] + bb[3]);
        assert!(
            !(cy >= shelf_pt[1] + 50.0 * s && cy <= shelf_pt[1] + 1500.0 * s),
            "R08 stray SRH0 run '{txt}' leaked into empty band at y={cy}"
        );
        if txt == "SUMP-PIPE" {
            seen_top = true;
            assert!(
                (cy - shelf_pt[1]).abs() < 3.0 * text_h,
                "R08 top text must stay on shelf_y={}, got cy={cy}",
                shelf_pt[1]
            );
        } else if txt == "DRAIN-NOTE" {
            seen_bot = true;
            assert!(
                (cy - shelf_pt[1]).abs() < 3.0 * text_h,
                "R08 bottom text must stay on shelf_y={}, got cy={cy}",
                shelf_pt[1]
            );
        }
    }
    assert!(
        seen_top && seen_bot,
        "R08 expected both SUMP-PIPE and DRAIN-NOTE in SRH0"
    );
}

#[tokio::test]
async fn r09_multileader_multiline_unicode_escape_and_solid_leader_on_dashed_layer() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let mut w = DwgBitWriter::new();
    w.write_basic_header(100.0);
    w.write_rc(1);
    w.push_handle(0x701);
    w.write_bd(3.0);
    w.write_rc(3);
    w.write_rc(0);
    w.write_2rd([10_000.0, 2000.0]);
    w.write_bd(40.0);
    w.write_rc(1);
    w.write_string("FAN-10");
    w.write_string("WALL FAN\r\nL:250m\\U+00B3/h\r\nP:180Pa");
    w.write_rc(1);
    w.write_2rd([8000.0, 500.0]);
    w.write_bd(1.5);
    w.write_bd(-1000.0);
    w.write_rc(3);

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}{}\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n{}0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::MultiLeader]),
        dashed_drain_tables_dxf(),
        w.to_dxf_proxy("901", "P-DRAIN", 500)
    );

    let up = upload_dxf(&app, "r09_ml_multiline.dxf", &dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    let lines_expected = ["WALL FAN", "L:250m\u{00B3}/h", "P:180Pa"];
    let mut ys = Vec::new();
    for needle in lines_expected {
        let run = search
            .search_runs
            .iter()
            .find(|r| run_text(&search, r) == needle)
            .unwrap_or_else(|| panic!("R09 missing SRH0 run '{needle}'"));
        let bb = run_wcs_bbox(&search, run);
        ys.push(0.5 * (bb[1] + bb[3]));
    }
    assert!(
        ys[0] > ys[1] + 150.0 && ys[1] > ys[2] + 150.0,
        "R09 stacked bottom lines must descend cleanly without overlap: {ys:?}"
    );
    assert!(
        scene.lines.iter().all(|l| {
            let f = unpack_order_flags(l.order_and_flags);
            (f & LINE_FLAG_GLYPH_STROKE) != 0 || (f & LINE_FLAG_LINETYPE_DASH) == 0
        }),
        "R09 leader/shelf lines on DASH layer must remain Continuous"
    );
}

#[tokio::test]
async fn r10_elevation_dual_separator_formatting_and_world_unit_height_guard() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let mut w1 = DwgBitWriter::new();
    w1.write_basic_header(100.0);
    w1.write_rc(1);
    w1.push_handle(0);
    w1.write_bd(3.0); // paper mm
    w1.write_rc(2);
    w1.write_rc(0);
    w1.write_2rd([1000.0, 2000.0]);
    w1.write_string("-5.800&218.500");
    w1.write_bd(-5.8);
    w1.write_bd(1000.0);

    let mut w2 = DwgBitWriter::new();
    w2.write_basic_header(100.0);
    w2.write_rc(1);
    w2.push_handle(0);
    w2.write_bd(350.0); // already world mm
    w2.write_rc(2);
    w2.write_rc(0);
    w2.write_2rd([1000.0, 5000.0]);
    w2.write_string("-5.700&=218.600");
    w2.write_bd(-5.7);
    w2.write_bd(1000.0);

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}{}\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n{}{}0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::Elevation]),
        dashed_drain_tables_dxf(),
        w1.to_dxf_proxy("A01", "P-DRAIN", 500),
        w2.to_dxf_proxy("A02", "0", 500),
    );

    let up = upload_dxf(&app, "r10_elevation_dual.dxf", &dxf).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    assert!(
        search
            .search_runs
            .iter()
            .all(|r| !run_text(&search, r).contains('&')),
        "R10 SRH0 must contain 0 raw '&' separators"
    );
    assert!(
        search
            .search_runs
            .iter()
            .any(|r| run_text(&search, r) == "-5.800 218.500"),
        "R10 expected '-5.800 218.500' in SRH0"
    );
    let r2 = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "-5.700 218.600")
        .expect("R10 expected '-5.700 218.600' in SRH0");
    let bb2 = run_wcs_bbox(&search, r2);
    let h2 = bb2[3] - bb2[1];
    assert!(
        h2 > 150.0 && h2 < 1200.0,
        "R10 world-unit text_height=350 must not double-scale, got bbox height={h2}"
    );
}

#[tokio::test]
async fn r11_vertical_arrow_upright_rotation_world_height_percent_escape_and_solid_shaft() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let mut w = DwgBitWriter::new();
    w.write_basic_header(100.0);
    w.write_rc(1);
    w.push_handle(0);
    w.write_bd(700.0); // already world units!
    w.write_rc(4); // ar_ver = 4
    w.write_rc(1);
    w.write_string("0.5%%%");
    w.write_3bd([5000.0, 2500.0, 0.0]);
    w.write_curve_loop_2d(false, &[([5000.0, 1000.0], 0.0), ([5000.0, 4000.0], 0.0)]);
    w.write_bd(3.0);
    w.write_rc(0);
    w.write_bd(0.005);
    w.write_bit(1);
    w.write_string("下");
    w.write_3bd([5000.0, 2500.0, 0.0]);

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}{}\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n{}0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::Arrow]),
        dashed_drain_tables_dxf(),
        w.to_dxf_proxy("B01", "P-DRAIN", 500)
    );

    let up = upload_dxf(&app, "r11_vertical_arrow.dxf", &dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    let top = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "0.5%")
        .expect("R11 expected normalized '0.5%' in SRH0");
    let bot = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "下")
        .expect("R11 expected '下' in SRH0");

    let top_chr = &search.char_boxes[top.chr_start as usize];
    assert!(
        top_chr.adv_u[1] > 0.0 && top_chr.adv_u[1].abs() > top_chr.adv_u[0].abs() * 5.0,
        "R11 vertical arrow label must rotate to +90 deg, got adv_u={:?}",
        top_chr.adv_u
    );
    let top_h = f64::from(top_chr.height_v[0]).hypot(f64::from(top_chr.height_v[1]));
    assert!(
        top_h > 300.0 && top_h < 1500.0,
        "R11 world-unit height=700 must not become 70,000, got {top_h}"
    );

    let top_bb = run_wcs_bbox(&search, top);
    let bot_bb = run_wcs_bbox(&search, bot);
    let sep = ((0.5 * (top_bb[0] + top_bb[2])) - (0.5 * (bot_bb[0] + bot_bb[2])))
        .hypot((0.5 * (top_bb[1] + top_bb[3])) - (0.5 * (bot_bb[1] + bot_bb[3])));
    assert!(
        sep >= 350.0,
        "R11 top and bottom labels must separate without overlap, sep={sep}"
    );

    let has_solid_shaft = scene.lines.iter().any(|l| {
        let f = unpack_order_flags(l.order_and_flags);
        let len = (f64::from(l.p1[0]) - f64::from(l.p0[0]))
            .hypot(f64::from(l.p1[1]) - f64::from(l.p0[1]));
        (f & LINE_FLAG_GLYPH_STROKE) == 0
            && (f & LINE_FLAG_LINETYPE_DASH) == 0
            && (len - 3000.0).abs() < 20.0
    });
    assert!(
        has_solid_shaft,
        "R11 Arrow shaft must stay Continuous on DASH layer"
    );
}

#[tokio::test]
async fn r12_vertical_wall_opening_block2d_and_explicit_room_side_horizontal_label() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let mut w_wall = DwgBitWriter::new();
    w_wall.write_basic_header(100.0);
    w_wall.write_rc(2);
    w_wall.write_3bd([10_000.0, 0.0, 0.0]);
    w_wall.write_3bd([10_000.0, 5000.0, 0.0]);
    w_wall.write_bd(0.0);
    w_wall.write_bl(0);
    w_wall.write_bd(100.0); // left_w
    w_wall.write_bd(100.0); // right_w -> wall x in [9900..10100]
    w_wall.write_bd(3000.0);
    for _ in 0..6 {
        w_wall.push_handle(0);
    }
    w_wall.write_rc(0);
    w_wall.write_bs(1);
    w_wall.push_handle(0xC02);
    w_wall.write_rc(0);
    w_wall.write_rc(0);

    let mut w_op = DwgBitWriter::new();
    w_op.write_basic_header(100.0);
    w_op.write_rc(4); // open_ver = 4
    w_op.write_3bd([10_000.0, 2500.0, 0.0]);
    w_op.write_bd(1500.0);
    w_op.write_bd(2200.0);
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_rc(0);
    w_op.write_rc(0);
    w_op.write_bd(0.5);
    w_op.write_string("FM-1522");
    w_op.push_handle(0x410E); // block2d_id -> DOOR_2D_DOUBLE
    w_op.push_handle(0);
    w_op.write_3bd([10_393.5, 2508.0, 0.0]); // explicit room-side dp (+393.5, +8.0)
    w_op.push_handle(0xC01); // host_wall_id
    w_op.write_bs(0); // open_flags
    w_op.write_bd(1.2); // label_h_paper -> 120mm
    for _ in 0..5 {
        w_op.push_handle(0);
    }
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_bd(0.0); // explicit 0.0 rad horizontal label angle
    w_op.write_bs(0);
    w_op.write_bl(0);
    w_op.write_bs(0);
    w_op.write_bit(0); // hide_label = false (show label)

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}\
         0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
         0\r\nBLOCK\r\n5\r\n410D\r\n330\r\n410E\r\n8\r\n0\r\n2\r\nDOOR_2D_DOUBLE\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nLINE\r\n8\r\n0\r\n62\r\n4\r\n10\r\n-0.5\r\n20\r\n0\r\n11\r\n-0.5\r\n21\r\n0.5\r\n\
         0\r\nLINE\r\n8\r\n0\r\n62\r\n4\r\n10\r\n0.5\r\n20\r\n0\r\n11\r\n0.5\r\n21\r\n0.5\r\n\
         0\r\nENDBLK\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n{}{}0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::Wall, AecClassKind::Opening]),
        w_wall.to_dxf_proxy("C01", "0", 500),
        w_op.to_dxf_proxy("C02", "0", 501),
    );

    let up = upload_dxf(&app, "r12_opening_door_label.dxf", &dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    // 1. Cyan door leaf lines from DOOR_2D_DOUBLE must be instantiated on the vertical wall.
    let cyan_door_lines = scene
        .lines
        .iter()
        .filter(|l| l.rgba == [0, 255, 255, 255])
        .count();
    assert!(
        cyan_door_lines >= 2,
        "R12 Opening must instantiate DOOR_2D_DOUBLE block lines, got {cyan_door_lines}"
    );

    // 2. "FM-1522" must sit horizontally (0 deg) at dp=(10393.5, 2508.0), clear of wall x=[9900..10100].
    let run = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "FM-1522")
        .expect("R12 expected 'FM-1522' in SRH0");
    let bb = run_wcs_bbox(&search, run);
    let cx = 0.5 * (bb[0] + bb[2]);
    let cy = 0.5 * (bb[1] + bb[3]);
    assert!(
        ((cx - 10_393.5).abs() < 150.0 || (bb[0] - 10_393.5).abs() < 150.0)
            && (cy - 2508.0).abs() < 150.0,
        "R12 'FM-1522' must sit at room-side dp=(10393.5, 2508), got bb={bb:?}"
    );
    assert!(
        bb[0] > 10_100.0,
        "R12 'FM-1522' must not overlap vertical wall x=[9900..10100], got bb={bb:?}"
    );
    let chr = &search.char_boxes[run.chr_start as usize];
    assert!(
        chr.adv_u[0] > 0.0 && chr.adv_u[1].abs() < chr.adv_u[0].abs() * 0.05,
        "R12 'FM-1522' must render horizontally (0 deg), got adv_u={:?}",
        chr.adv_u
    );
}

#[tokio::test]
async fn r13_wide_lwpolyline_on_dashed_layer_preserves_native_dashed_quads() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
         {}\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         0\r\nLWPOLYLINE\r\n8\r\nP-DRAIN\r\n70\r\n0\r\n90\r\n2\r\n43\r\n16.0\r\n\
         10\r\n0\r\n20\r\n0\r\n10\r\n2000\r\n20\r\n0\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        dashed_drain_tables_dxf()
    );

    let up = upload_dxf(&app, "r13_wide_dashed_poly.dxf", &dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;

    assert!(
        scene.tris.len() >= 18,
        "R13 wide LWPOLYLINE on DASH layer must emit multiple dashed TRI0 quads, got {}",
        scene.tris.len()
    );
    let total_area: f64 = scene
        .tris
        .iter()
        .map(|t| {
            0.5 * ((f64::from(t.v1[0]) - f64::from(t.v0[0]))
                * (f64::from(t.v2[1]) - f64::from(t.v0[1]))
                - (f64::from(t.v2[0]) - f64::from(t.v0[0]))
                    * (f64::from(t.v1[1]) - f64::from(t.v0[1])))
            .abs()
        })
        .sum();
    assert!(
        total_area > 18_000.0 && total_area < 28_000.0,
        "R13 dashed wide polyline must preserve hollow dash gaps (~22,857 vs solid 32,000), got {total_area}"
    );
}
