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
        source_raw_len: Some(src_slice.raw_len),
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

    // 2. Half-width ASCII width of standard TEXT "2400*5300" (h=500, wf=0.7, SimHei Cap Height
    //    256/178) is ~2265 mm — strictly inside a 2400 mm bay (vs SHX ~2992 mm spillover).
    let bay_run = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "2400*5300")
        .expect("R04 expected 2400*5300 in SRH0");
    let bay_bb = run_wcs_bbox(&search, bay_run);
    let bay_w = bay_bb[2] - bay_bb[0];
    assert!(
        bay_w > 2150.0 && bay_w < 2380.0,
        "R04 TrueType CJK standard TEXT Cap-Height '2400*5300' must fit inside 2400mm bay (~2265mm), got width={bay_w}"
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

fn build_r14_synthetic_ac1024_dwg(include_model_space: bool) -> Vec<u8> {
    use xcad_dwg_sandbox::dwg::container_r2004::unmask_r2004_header;
    use xcad_dwg_sandbox::dwg::header_classes::dwg_crc16;

    fn encode_lz77_literals(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(raw.len() + 8);
        if raw.len() <= 18 {
            out.push((raw.len() - 3) as u8);
        } else {
            out.push(0x00);
            let mut rem = raw.len() - 18;
            while rem > 0xFF {
                out.push(0x00);
                rem -= 0xFF;
            }
            out.push(rem as u8);
        }
        out.extend_from_slice(raw);
        out.push(0x11);
        out
    }

    struct Bw {
        buf: Vec<u8>,
        bits: usize,
    }
    impl Bw {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bits: 0,
            }
        }
        fn bit(&mut self, b: bool) {
            if self.bits.is_multiple_of(8) {
                self.buf.push(0);
            }
            if b {
                self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
            }
            self.bits += 1;
        }
        fn u(&mut self, v: u64, n: usize) {
            for i in (0..n).rev() {
                self.bit(((v >> i) & 1) != 0);
            }
        }
        fn rc(&mut self, v: u8) {
            self.u(u64::from(v), 8);
        }
        fn rs(&mut self, v: u16) {
            for b in v.to_le_bytes() {
                self.rc(b);
            }
        }
        fn bs(&mut self, v: u16) {
            if v == 0 {
                self.u(2, 2);
            } else if v == 256 {
                self.u(3, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.rs(v);
            }
        }
        fn bl(&mut self, v: u32) {
            if v == 0 {
                self.u(2, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
        }
        fn bd(&mut self, v: f64) {
            if v == 0.0 {
                self.u(2, 2);
            } else if v == 1.0 {
                self.u(1, 2);
            } else {
                self.u(0, 2);
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
        }
        fn rd(&mut self, v: f64) {
            for b in v.to_le_bytes() {
                self.rc(b);
            }
        }
        fn bot(&mut self, v: u16) {
            self.u(0, 2);
            self.rc(v as u8);
        }
        fn tu(&mut self, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            self.bs(units.len() as u16);
            for u in units {
                self.rs(u);
            }
        }
        fn append_bits(&mut self, other: &Bw) {
            for i in 0..other.bits {
                let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                self.bit(b != 0);
            }
        }
    }
    let pack_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
        let mut body = Bw::new();
        body.append_bits(dat);
        if let Some(sb) = str_opt {
            body.append_bits(sb);
            body.rs(sb.bits as u16);
            body.bit(true);
        } else {
            body.bit(false);
        }
        let bitsize = body.bits;
        body.append_bits(hdl);
        let total_bytes = body.bits.div_ceil(8);
        let hdl_bits = total_bytes * 8 - bitsize;
        let mut raw = body.buf;
        raw.resize(total_bytes, 0);
        let mut out = Vec::new();
        out.extend_from_slice(&(total_bytes as u16).to_le_bytes());
        out.push(hdl_bits as u8);
        out.extend_from_slice(&raw);
        out
    };
    let make_bh = |handle: u8, name: &str, owned: &[u8]| -> Vec<u8> {
        let mut d = Bw::new();
        d.bot(49);
        d.rc(0x01);
        d.rc(handle);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(owned.len() as u32);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu(name);
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.rc(0x41);
        h.rc(0x01);
        h.rc(0x00);
        h.rc(0x00);
        for &oh in owned {
            h.rc(0x41);
            h.rc(oh);
        }
        h.rc(0x00);
        h.rc(0x00);
        pack_obj(&d, Some(&s), &h)
    };
    let make_line = |handle: u8, x1: f64, y1: f64, x2: f64, y2: f64| -> Vec<u8> {
        let mut d = Bw::new();
        d.bot(19);
        d.rc(0x01);
        d.rc(handle);
        d.bs(0);
        d.bit(false);
        d.u(2, 2);
        d.bl(0);
        d.bit(true);
        d.bs(256);
        d.bd(1.0);
        d.u(0, 2);
        d.u(0, 2);
        d.u(0, 2);
        d.rc(0);
        d.bit(false);
        d.bit(false);
        d.bit(false);
        d.bs(0);
        d.rc(29);
        d.bit(true);
        d.rd(x1);
        d.u(3, 2);
        d.rd(x2);
        d.rd(y1);
        d.u(3, 2);
        d.rd(y2);
        d.bit(true);
        d.bit(true);
        let mut h = Bw::new();
        h.rc(0x41);
        h.rc(0x10);
        pack_obj(&d, None, &h)
    };
    let encode_mc = |v: i64| -> Vec<u8> {
        let neg = v < 0;
        let mut mag = v.unsigned_abs();
        let mut out = Vec::new();
        loop {
            if mag < 0x40 {
                out.push((mag as u8) | if neg { 0x40 } else { 0 });
                break;
            }
            out.push(((mag & 0x7F) as u8) | 0x80);
            mag >>= 7;
        }
        out
    };
    let push_hblk = |dst: &mut Vec<u8>, body: &[u8]| {
        let start = dst.len();
        let bsz = (2 + body.len()) as u16;
        dst.extend_from_slice(&bsz.to_be_bytes());
        dst.extend_from_slice(body);
        let crc = dwg_crc16(&dst[start..], 0xC0C1);
        dst.extend_from_slice(&crc.to_be_bytes());
    };

    let mut objs = Vec::new();
    let mut hdls = Vec::new();
    if include_model_space {
        let ms = make_bh(0x20, "*Model_Space", &[0x30]);
        let ps = make_bh(0x21, "*Paper_Space", &[]);
        let old_line = make_line(0x30, 0.0, 0.0, 10.0, 0.0);
        let new_line = make_line(0x30, 10.0, 20.0, 110.0, 80.0);
        objs.extend_from_slice(&ms);
        let ps_off = objs.len() as i64;
        objs.extend_from_slice(&ps);
        let old_off = objs.len() as i64;
        objs.extend_from_slice(&old_line);
        let new_off = objs.len() as i64;
        objs.extend_from_slice(&new_line);

        // Microblock 1 with 0x00 tail padding + microblock 2 overwriting 0x30 offset.
        let mut b1 = Vec::new();
        b1.push(0x20);
        b1.push(0x00);
        b1.push(0x01);
        b1.extend_from_slice(&encode_mc(ps_off));
        b1.push(0x0F);
        b1.extend_from_slice(&encode_mc(old_off - ps_off));
        b1.extend_from_slice(&[0x00, 0x00]);
        push_hblk(&mut hdls, &b1);

        let mut b2 = Vec::new();
        b2.push(0x30);
        b2.extend_from_slice(&encode_mc(new_off));
        push_hblk(&mut hdls, &b2);
        push_hblk(&mut hdls, &[]);
    } else {
        let ps = make_bh(0x21, "*Paper_Space0", &[]);
        objs.extend_from_slice(&ps);
        push_hblk(&mut hdls, &[0x21, 0x00]);
        push_hblk(&mut hdls, &[]);
    }

    let hdr_sec = b"NO_HEADER_SENTINEL".to_vec();
    let prev_sec = vec![0x5Au8; 31_744];
    let sections: Vec<(&str, Vec<u8>, u32)> = vec![
        ("AcDb:Header", hdr_sec.clone(), hdr_sec.len() as u32),
        ("AcDb:Handles", hdls.clone(), hdls.len() as u32),
        ("AcDb:AcDbObjects", objs.clone(), objs.len() as u32),
        ("AcDb:Preview", prev_sec, 31_744),
    ];

    let mut file = vec![0u8; 0x100];
    file[0..6].copy_from_slice(b"AC1024");
    file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes());

    let mut page_map_raw = Vec::new();
    let mut info_raw = Vec::new();
    info_raw.extend_from_slice(&(sections.len() as u32).to_le_bytes());
    info_raw.extend_from_slice(&[0u8; 16]);

    // 10 negative free-space gaps before incremental pages with page numbers > sectionArraySize.
    for g in 1..=10i32 {
        let gsz = 0x20u32;
        file.extend_from_slice(&vec![0xCCu8; gsz as usize]);
        page_map_raw.extend_from_slice(&(-g).to_le_bytes());
        page_map_raw.extend_from_slice(&gsz.to_le_bytes());
        page_map_raw.extend_from_slice(&[0u8; 16]);
    }

    let mut next_pid = 80i32;
    for (idx, (name, payload, max_decomp)) in sections.iter().enumerate() {
        let comp = encode_lz77_literals(payload);
        let addr = file.len() as u32;
        let pid = next_pid;
        next_pid += 1;
        let sec_mask = 0x4164_536Bu32 ^ addr;
        let hdr_words: [u32; 8] = [
            0x4163_043B,
            (idx + 1) as u32,
            comp.len() as u32,
            payload.len() as u32,
            9999, // deliberately stale 32-bit hdr[4] start_offset!
            0,
            0,
            0,
        ];
        for w in hdr_words {
            file.extend_from_slice(&(w ^ sec_mask).to_le_bytes());
        }
        file.extend_from_slice(&comp);
        page_map_raw.extend_from_slice(&pid.to_le_bytes());
        page_map_raw.extend_from_slice(&((32 + comp.len()) as u32).to_le_bytes());

        info_raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        info_raw.extend_from_slice(&1u32.to_le_bytes());
        info_raw.extend_from_slice(&max_decomp.to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        info_raw.extend_from_slice(&2u32.to_le_bytes());
        info_raw.extend_from_slice(&((idx + 1) as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        let mut nb = [0u8; 64];
        nb[..name.len()].copy_from_slice(name.as_bytes());
        info_raw.extend_from_slice(&nb);
        info_raw.extend_from_slice(&pid.to_le_bytes());
        info_raw.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&0u64.to_le_bytes()); // authoritative 64-bit startOffset = 0
    }

    let info_pid = next_pid;
    let map_pid = next_pid + 1;
    let info_comp = encode_lz77_literals(&info_raw);
    file.extend_from_slice(&0x4163_003Bu32.to_le_bytes());
    file.extend_from_slice(&(info_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(info_comp.len() as u32).to_le_bytes());
    file.extend_from_slice(&2u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&info_comp);
    page_map_raw.extend_from_slice(&info_pid.to_le_bytes());
    page_map_raw.extend_from_slice(&((20 + info_comp.len()) as u32).to_le_bytes());

    let map_addr = file.len() as u64;
    let map_comp = encode_lz77_literals(&page_map_raw);
    file.extend_from_slice(&0x4163_0E3Bu32.to_le_bytes());
    file.extend_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
    file.extend_from_slice(&(map_comp.len() as u32).to_le_bytes());
    file.extend_from_slice(&2u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&map_comp);

    let mut plain_hdr = vec![0u8; 0x80];
    plain_hdr[0..11].copy_from_slice(b"AcFssFcAJMB");
    plain_hdr[0x28..0x2C].copy_from_slice(&5u32.to_le_bytes()); // lastSectionId < sectionMapId
    plain_hdr[0x50..0x54].copy_from_slice(&map_pid.to_le_bytes());
    plain_hdr[0x54..0x5C].copy_from_slice(&(map_addr - 0x100).to_le_bytes());
    plain_hdr[0x5C..0x60].copy_from_slice(&info_pid.to_le_bytes());
    plain_hdr[0x60..0x64].copy_from_slice(&4u32.to_le_bytes()); // sectionArraySize < page numbers
    let masked = unmask_r2004_header(&plain_hdr);
    file[0x80..0x100].copy_from_slice(&masked);
    file
}

#[tokio::test]
async fn r14_incremental_r2004_dwg_uploads_cleanly_and_missing_model_returns_400() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // 1. Valid incremental AC1024 DWG returns 201 with complete overwritten Model entity + Paper layout.
    let valid_dwg = build_r14_synthetic_ac1024_dwg(true);
    let boundary = "xcad-r14-boundary";
    let mp = build_multipart_body(boundary, "file", "r14_incremental.dwg", &valid_dwg);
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
    assert_eq!(resp.status(), StatusCode::CREATED);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    let doc_id = json["docId"].as_str().unwrap();
    let layouts = json["layouts"].as_array().unwrap();
    assert!(
        layouts.len() >= 2,
        "R14 expected Model + Paper layout, got {layouts:?}"
    );
    let model_id = layouts[0]["layoutId"].as_str().unwrap();
    let scene = fetch_layout_xcf(&app, doc_id, model_id).await;
    assert_eq!(scene.lines.len(), 1);
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];
    let x0 = ox + f64::from(scene.lines[0].p0[0]);
    let y0 = oy + f64::from(scene.lines[0].p0[1]);
    let x1 = ox + f64::from(scene.lines[0].p1[0]);
    let y1 = oy + f64::from(scene.lines[0].p1[1]);
    assert!(
        (x0 - 10.0).abs() < 1e-2
            && (y0 - 20.0).abs() < 1e-2
            && (x1 - 110.0).abs() < 1e-2
            && (y1 - 80.0).abs() < 1e-2,
        "R14 expected overwritten LINE (10,20)->(110,80), got ({x0},{y0})->({x1},{y1})"
    );

    // 2. Corrupt AC1024 container missing *Model_Space must fail closed with 400 Bad Request.
    let bad_dwg = build_r14_synthetic_ac1024_dwg(false);
    let mp_bad = build_multipart_body(boundary, "file", "r14_missing_model.dwg", &bad_dwg);
    let resp_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(mp_bad))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp_bad.status(),
        StatusCode::BAD_REQUEST,
        "R14 container missing *Model_Space must return 400 Bad Request"
    );
}

fn seed_stale_v2_layout(
    data_dir: &Path,
    doc_id: &str,
    rev_id: &str,
    layout_id: &str,
    dxf_bytes: &[u8],
) {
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
        source_raw_len: Some(src_slice.raw_len),
        status: "ready".into(),
        created_at_ms: 1_700_000_000_000,
    };
    let layout = NewLayoutV2Input {
        layout_id: layout_id.into(),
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
    // Explicitly seed stale encoder_version = 2 (pre-PR-1) so requesting /xcf must auto-upgrade to 3.
    repo.set_layout_encoder_version(layout_id, 2).unwrap();
}

#[tokio::test]
async fn r15_nested_block_dimension_positions_lines_and_search_inside_plan() {
    let dir = TempDir::new().unwrap();

    // Includes both LINE (LIN0) and CJK TEXT (TXT0 + SRH0) inside anonymous *D63 block so
    // we verify LIN0, TXT0, and SRH0 all close inside plan WCS [216k..222k, 14.5k..16.5k]
    // with zero stray out-of-frame geometry after stale encoder_version 2 -> 3 auto-upgrade.
    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\n*D63\r\n70\r\n1\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n7550.648538\r\n20\r\n-9702.406035\r\n11\r\n10550.648538\r\n21\r\n-9702.406035\r\n\
0\r\nTEXT\r\n8\r\n0\r\n10\r\n8800.648538\r\n20\r\n-9602.406035\r\n40\r\n250.0\r\n1\r\n标注3000\r\n\
0\r\nENDBLK\r\n8\r\n0\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\nPLAN_UNIT\r\n70\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nDIMENSION\r\n5\r\n439\r\n8\r\n0\r\n2\r\n*D63\r\n\
12\r\n-16850.648538\r\n22\r\n12202.406535\r\n32\r\n0.0\r\n\
42\r\n3000.0\r\n54\r\n0.0\r\n\
0\r\nENDBLK\r\n8\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nINSERT\r\n8\r\n0\r\n2\r\nPLAN_UNIT\r\n10\r\n225924.0\r\n20\r\n12827.0\r\n30\r\n0.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);
    seed_stale_v2_layout(dir.path(), "doc-r15", "rev-r15", "lay-r15", dxf.as_bytes());

    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 3) };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_version = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r15", "lay-r15").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r15")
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
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.lines.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_version = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(
        upgraded_version,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R15 stale encoder_version = 2 must auto-upgrade to CURRENT_XCF_ENCODER_VERSION (3) on request"
    );
    let scene = upgraded_scene.expect("R15 upgraded scene must contain vectorized LIN0");
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];

    // 1. LIN0: every single line segment must close inside plan bounds [216k..222k, 14.5k..16.5k] (0 stray lines outside!).
    assert!(!scene.lines.is_empty(), "R15 expected non-empty LIN0");
    let x_range = 216_000.0..=222_000.0;
    let y_range = 14_500.0..=16_500.0;
    for l in &scene.lines {
        let x0 = ox + f64::from(l.p0[0]);
        let y0 = oy + f64::from(l.p0[1]);
        let x1 = ox + f64::from(l.p1[0]);
        let y1 = oy + f64::from(l.p1[1]);
        assert!(
            x_range.contains(&x0)
                && x_range.contains(&x1)
                && y_range.contains(&y0)
                && y_range.contains(&y1),
            "R15 stray out-of-frame LIN0 detected: ({x0},{y0})->({x1},{y1})"
        );
    }

    // 2. TXT0: CJK dimension text records must all sit inside plan bounds [216k..222k, 14.5k..16.5k].
    assert!(
        !scene.texts.is_empty(),
        "R15 expected non-empty TXT0 for CJK dimension text"
    );
    for t in &scene.texts {
        let tx = ox + f64::from(t.anchor_rte[0]);
        let ty = oy + f64::from(t.anchor_rte[1]);
        assert!(
            x_range.contains(&tx) && y_range.contains(&ty),
            "R15 stray out-of-frame TXT0 anchor detected: ({tx},{ty})"
        );
    }

    // 3. SRH0: searchable run "标注3000" must sit inside plan bounds.
    let search = fetch_layout_search(&app, "doc-r15", "lay-r15").await;
    let run = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "标注3000")
        .expect("R15 expected '标注3000' in SRH0");
    let bb = run_wcs_bbox(&search, run);
    assert!(
        bb[0] >= 216_000.0 && bb[2] <= 222_000.0 && bb[1] >= 14_500.0 && bb[3] <= 16_500.0,
        "R15 '标注3000' must sit inside plan WCS [216k..222k, 14.5k..16.5k], got {bb:?}"
    );
}

#[tokio::test]
async fn r16_uninitialized_paper_layout_normalizes_imperial_sheet_and_synthesizes_viewport() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
9\r\n$TILEMODE\r\n70\r\n1\r\n\
9\r\n$PEXTMIN\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
9\r\n$PEXTMAX\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n5\r\n70\r\n330\r\n71\r\n8\r\n0\r\n2\r\n*Paper_Space\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
0\r\nENDBLK\r\n8\r\n0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n10000.0\r\n21\r\n0.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n10000.0\r\n20\r\n0.0\r\n11\r\n10000.0\r\n21\r\n6000.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n10000.0\r\n20\r\n6000.0\r\n11\r\n0.0\r\n21\r\n6000.0\r\n\
0\r\nLINE\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n6000.0\r\n11\r\n0.0\r\n21\r\n0.0\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
0\r\nLAYOUT\r\n5\r\n80\r\n\
100\r\nAcDbPlotSettings\r\n72\r\n0\r\n\
100\r\nAcDbLayout\r\n1\r\nSheetAuto\r\n71\r\n1\r\n\
10\r\n0.0\r\n20\r\n0.0\r\n11\r\n12.0\r\n21\r\n9.0\r\n\
330\r\n71\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let up = upload_dxf(&app, "r16_uninit_paper.dxf", dxf).await;
    let paper = up
        .layouts
        .iter()
        .find(|(_, name, is_paper)| *is_paper && name == "SheetAuto")
        .expect("R16 expected Paper layout SheetAuto");
    let scene = fetch_layout_xcf(&app, &up.doc_id, &paper.0).await;
    assert_eq!(
        scene.viewports.len(),
        1,
        "R16 must synthesize 1 default viewport"
    );
    assert_eq!(
        scene.lines.len(),
        4,
        "R16 synthesized viewport must project all 4 Model lines"
    );
    let ext = scene.head.wcs_extents;
    assert!(
        (ext[2] - ext[0] - 304.8).abs() < 1.0 && (ext[3] - ext[1] - 228.6).abs() < 1.0,
        "R16 Imperial 12x9 in paper limits must normalize to 304.8x228.6 mm, got {ext:?}"
    );
}

#[tokio::test]
async fn r17_bigfont_space_gb_narrow_metrics_and_glyph_stroke_hairline() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nLAYER\r\n\
0\r\nLAYER\r\n2\r\nHEAVY_TXT\r\n70\r\n0\r\n62\r\n7\r\n6\r\nContinuous\r\n370\r\n50\r\n\
0\r\nENDTAB\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n2\r\nHZ_TITLE\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.8\r\n3\r\nsimplex.shx\r\n4\r\nhztxt.shx\r\n\
0\r\nSTYLE\r\n2\r\nGB_NARROW\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.7\r\n3\r\ngbenor.shx\r\n4\r\ngbcbig.shx\r\n\
0\r\nENDTAB\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nLINE\r\n8\r\nHEAVY_TXT\r\n10\r\n0.0\r\n20\r\n0.0\r\n11\r\n5000.0\r\n21\r\n0.0\r\n\
0\r\nTEXT\r\n8\r\nHEAVY_TXT\r\n7\r\nHZ_TITLE\r\n10\r\n100.0\r\n20\r\n100.0\r\n40\r\n3.5\r\n41\r\n0.8\r\n1\r\n审      定\r\n\
0\r\nTEXT\r\n8\r\nHEAVY_TXT\r\n7\r\nGB_NARROW\r\n10\r\n100.0\r\n20\r\n500.0\r\n40\r\n250.0\r\n41\r\n0.7\r\n1\r\n27/19\r\n\
0\r\nTEXT\r\n8\r\nHEAVY_TXT\r\n7\r\nGB_NARROW\r\n10\r\n650.0\r\n20\r\n500.0\r\n40\r\n250.0\r\n41\r\n0.7\r\n1\r\n℃\r\n\
0\r\nTEXT\r\n8\r\nHEAVY_TXT\r\n7\r\nGB_NARROW\r\n10\r\n100.0\r\n20\r\n1000.0\r\n40\r\n250.0\r\n41\r\n0.7\r\n1\r\n计算电流\r\n\
0\r\nTEXT\r\n8\r\nHEAVY_TXT\r\n7\r\nGB_NARROW\r\n10\r\n680.0\r\n20\r\n1000.0\r\n40\r\n250.0\r\n41\r\n0.7\r\n1\r\n300A\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let up = upload_dxf(&app, "r17_gb_narrow_and_hairline.dxf", dxf).await;
    let model = &up.layouts[0].0;
    let scene = fetch_layout_xcf(&app, &up.doc_id, model).await;
    let search = fetch_layout_search(&app, &up.doc_id, model).await;

    // 1. All glyph strokes on HEAVY_TXT (0.50 mm) must have lwt_01mm == 0 while the baseline LINE keeps 50.
    let mut glyph_lines = 0usize;
    let mut normal_lines = 0usize;
    for l in &scene.lines {
        if (((l.order_and_flags >> 24) as u8) & xcad_core::LINE_FLAG_GLYPH_STROKE) != 0 {
            glyph_lines += 1;
            assert_eq!(
                l.lwt_01mm, 0,
                "R17 glyph strokes must always emit hairline lwt_01mm == 0"
            );
        } else {
            normal_lines += 1;
            assert_eq!(l.lwt_01mm, 50, "R17 normal line must keep layer lineweight");
        }
    }
    assert!(glyph_lines > 0 && normal_lines == 1);

    // 2. TXT0 font_off/font_len must tag hztxt -> SimHei and gbcbig -> FangSong.
    let text_font = |needle: &str| -> String {
        let rec = scene
            .texts
            .iter()
            .find(|t| {
                let s = std::str::from_utf8(
                    &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
                )
                .unwrap();
                s.contains(needle)
            })
            .unwrap_or_else(|| panic!("R17 expected TXT0 containing {needle:?}"));
        std::str::from_utf8(
            &scene.strings[rec.font_off as usize..(rec.font_off + rec.font_len) as usize],
        )
        .unwrap()
        .to_string()
    };
    assert_eq!(text_font("审"), "SimHei");
    assert_eq!(text_font("计算电流"), "FangSong");
    assert_eq!(text_font("℃"), "FangSong");

    // 3. SRH0 geometry: BigFont space cell <= 18.0, "27/19" clears "℃", and "计算电流" clears "300A".
    let find_bbox = |needle: &str| {
        let run = search
            .search_runs
            .iter()
            .find(|r| run_text(&search, r) == needle)
            .unwrap_or_else(|| panic!("R17 expected SRH0 run {needle:?}"));
        run_wcs_bbox(&search, run)
    };
    let bb_cell = find_bbox("审      定");
    assert!(
        bb_cell[2] - bb_cell[0] <= 18.0,
        "R17 BigFont 0x20 space cell must fit <= 18.0 units, got {:.2}",
        bb_cell[2] - bb_cell[0]
    );
    let bb_num = find_bbox("27/19");
    let bb_deg = find_bbox("℃");
    assert!(
        bb_deg[0] - bb_num[2] > 10.0,
        "R17 gbenor '27/19' must clear '℃' cleanly (num_max={:.2}, deg_min={:.2})",
        bb_num[2],
        bb_deg[0]
    );
    let bb_curr = find_bbox("计算电流");
    let bb_300a = find_bbox("300A");
    assert!(
        bb_300a[0] - bb_curr[2] > 10.0,
        "R17 gbcbig '计算电流' must clear '300A' cleanly (curr_max={:.2}, 300a_min={:.2})",
        bb_curr[2],
        bb_300a[0]
    );
}

#[tokio::test]
async fn r18_truetype_cap_height_mtext_spacing_table_clearance_and_v3_to_v4_upgrade() {
    let dir = TempDir::new().unwrap();
    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n\
0\r\nSTYLE\r\n2\r\nHEI_BOLD\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n1.0\r\n3\r\n\r\n4\r\n\r\n\
1001\r\nAcadAnnotative\r\n1000\r\nAnnotativeData\r\n\
1001\r\nACAD\r\n1000\r\nSimHei\r\n1071\r\n33554432\r\n\
0\r\nSTYLE\r\n2\r\nSONG_NOTE\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n1.0\r\n3\r\n\r\n4\r\n\r\n\
1001\r\nACAD\r\n1000\r\nSimSun\r\n1071\r\n0\r\n\
0\r\nENDTAB\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nTEXT\r\n8\r\n0\r\n7\r\nHEI_BOLD\r\n10\r\n0.0\r\n20\r\n0.0\r\n40\r\n282.5208\r\n41\r\n1.2\r\n1\r\n二○二六年一月\r\n\
0\r\nMTEXT\r\n8\r\n0\r\n7\r\nSONG_NOTE\r\n10\r\n5000.0\r\n20\r\n10000.0\r\n40\r\n120.0\r\n41\r\n4000.0\r\n71\r\n1\r\n73\r\n1\r\n44\r\n1.0\r\n1\r\n表前说明第一行\\P表前说明第二行\\P\\P\\P\\P\\P{\\fSimHei|b1|i1;表后加粗斜体}\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    // Seed stale encoder_version = 3 cache row to verify automatic upgrade to the current encoder.
    seed_stale_v2_layout(dir.path(), "doc-r18", "rev-r18", "lay-r18", dxf.as_bytes());
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r18", 3).unwrap();
    }

    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 7) };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_version = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r18", "lay-r18").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r18")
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
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.texts.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_version = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(
        upgraded_version,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R18 stale encoder_version = 3 must auto-upgrade to CURRENT_XCF_ENCODER_VERSION"
    );
    let scene = upgraded_scene.expect("R18 upgraded scene must contain TXT0 runs");
    let search = fetch_layout_search(&app, "doc-r18", "lay-r18").await;

    // 1. SimHei bold date "二○二六年一月" closes to 3413 ± 25 mm, carries font="SimHei" & TEXT_DECOR_BOLD.
    let date_run = search
        .search_runs
        .iter()
        .find(|r| run_text(&search, r) == "二○二六年一月")
        .expect("R18 expected '二○二六年一月' in SRH0");
    let date_bb = run_wcs_bbox(&search, date_run);
    let date_w = date_bb[2] - date_bb[0];
    assert!(
        (date_w - 3413.11).abs() <= 25.0,
        "R18 SimHei date width must close to 3413 ± 25 mm, got {date_w:.2}"
    );
    let date_txt = scene
        .texts
        .iter()
        .find(|t| {
            std::str::from_utf8(
                &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
            )
            .unwrap()
                == "二○二六年一月"
        })
        .expect("R18 expected date in TXT0");
    let date_font = std::str::from_utf8(
        &scene.strings
            [date_txt.font_off as usize..(date_txt.font_off + date_txt.font_len) as usize],
    )
    .unwrap();
    assert_eq!(date_font, "SimHei");
    assert_eq!(
        date_txt.decor_flags & xcad_core::TEXT_DECOR_BOLD,
        xcad_core::TEXT_DECOR_BOLD
    );

    // 2. SimSun MTEXT with 4 blank rows clears embedded table band [8760..9600] (full glyph box) and inline \fSimHei|b1|i1; emits bold+italic.
    let oy = scene.head.origin_f64[1];
    let mut saw_inline_bold_italic = false;
    for t in &scene.texts {
        let s = std::str::from_utf8(
            &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
        )
        .unwrap();
        let fam = std::str::from_utf8(
            &scene.strings[t.font_off as usize..(t.font_off + t.font_len) as usize],
        )
        .unwrap();
        if s.contains("表前") || s.contains("表后") {
            let y0 = oy + f64::from(t.anchor_rte[1]);
            let y1 = y0 + f64::from(t.basis_v[1]);
            assert!(
                y1 <= 8_760.0 || y0 >= 9_600.0,
                "R18 MTEXT full glyph box [{y0:.2}..{y1:.2}] for {s:?} must clear table Y-band [8760..9600]"
            );
            if s.contains("表后加粗斜体") {
                saw_inline_bold_italic = true;
                assert_eq!(fam, "SimHei");
                assert_eq!(
                    t.decor_flags & (xcad_core::TEXT_DECOR_BOLD | xcad_core::TEXT_DECOR_ITALIC),
                    xcad_core::TEXT_DECOR_BOLD | xcad_core::TEXT_DECOR_ITALIC
                );
            } else {
                assert_eq!(fam, "SimSun");
            }
        }
    }
    assert!(saw_inline_bold_italic);
}

#[tokio::test]
async fn r19_derived_hatch_trimming_and_ucsicon_off_lay0_roundtrip() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();

    // Multi-layout DXF with:
    // 1. Model Space: derived flag=33 SOLID HATCH with asymmetric (+1.0 vs +6.0) overshooting edges
    //    around [0..100, 0..20] (true area = 2000.0) and $UCSICON = 1 (ON).
    // 2. Paper Space ("SheetNoUcs"): VIEWPORT(id=1) with 74=0 ($UCSICON OFF) -> LAY0 flag bit 0 set.
    let dxf = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
9\r\n$UCSICON\r\n70\r\n3\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nHATCH\r\n8\r\n0\r\n2\r\nSOLID\r\n70\r\n1\r\n71\r\n0\r\n91\r\n1\r\n\
92\r\n33\r\n93\r\n4\r\n\
72\r\n1\r\n10\r\n106.0\r\n20\r\n20.0\r\n11\r\n-1.0\r\n21\r\n20.0\r\n\
72\r\n1\r\n10\r\n0.0\r\n20\r\n-1.0\r\n11\r\n0.0\r\n21\r\n26.0\r\n\
72\r\n1\r\n10\r\n-1.0\r\n20\r\n0.0\r\n11\r\n106.0\r\n21\r\n0.0\r\n\
72\r\n1\r\n10\r\n100.0\r\n20\r\n26.0\r\n11\r\n100.0\r\n21\r\n-1.0\r\n\
97\r\n0\r\n75\r\n0\r\n76\r\n1\r\n98\r\n0\r\n\
0\r\nVIEWPORT\r\n5\r\n91\r\n67\r\n1\r\n410\r\nSheetNoUcs\r\n68\r\n1\r\n69\r\n1\r\n74\r\n0\r\n10\r\n100.0\r\n20\r\n75.0\r\n40\r\n200.0\r\n41\r\n150.0\r\n45\r\n150.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let up = upload_dxf(&app, "r19_hatch_trim_ucsicon.dxf", dxf).await;
    let model = up
        .layouts
        .iter()
        .find(|(_, _, is_paper)| !*is_paper)
        .expect("R19 Model layout");
    let paper = up
        .layouts
        .iter()
        .find(|(_, name, is_paper)| *is_paper && name == "SheetNoUcs")
        .expect("R19 Paper layout SheetNoUcs");

    let model_scene = fetch_layout_xcf(&app, &up.doc_id, &model.0).await;
    let paper_scene = fetch_layout_xcf(&app, &up.doc_id, &paper.0).await;

    // 1. Model HATCH area closes cleanly to 2000.0 (no overshoot spikes or bowtie hollowing).
    let mut tri_area = 0.0f64;
    for t in &model_scene.tris {
        let ax = f64::from(t.v0[0]);
        let ay = f64::from(t.v0[1]);
        let bx = f64::from(t.v1[0]);
        let by = f64::from(t.v1[1]);
        let cx = f64::from(t.v2[0]);
        let cy = f64::from(t.v2[1]);
        tri_area += 0.5 * ((bx - ax) * (cy - ay) - (cx - ax) * (by - ay)).abs();
    }
    assert!(
        (tri_area - 2000.0).abs() < 1.0,
        "R19 HTTP-uploaded derived HATCH must triangulate to exact 2000.0 area, got {tri_area:.2}"
    );
    let ox = model_scene.head.origin_f64[0];
    let oy = model_scene.head.origin_f64[1];
    for t in &model_scene.tris {
        for p in [t.v0, t.v1, t.v2] {
            let wx = ox + f64::from(p[0]);
            let wy = oy + f64::from(p[1]);
            assert!(
                (-0.01..=100.01).contains(&wx) && (-0.01..=20.01).contains(&wy),
                "R19 HATCH vertex leaked outside trimmed [0..100, 0..20]: ({wx:.2}, {wy:.2})"
            );
        }
    }

    // 2. LAY0 flags reflect $UCSICON ON on Model (0) and OFF on SheetNoUcs (LAYOUT_FLAG_UCSICON_OFF).
    assert_eq!(model_scene.layouts[0].flags, 0);
    assert_eq!(
        paper_scene.layouts[0].flags,
        xcad_core::LAYOUT_FLAG_UCSICON_OFF
    );
}

fn r20_r21_dxf() -> String {
    let mut blk = String::new();
    for k in 0..40 {
        let y = f64::from(k) * 3.0;
        let pts: [[f64; 2]; 4] = if k % 2 == 0 {
            [[0.0, y], [1.0, y], [2.0, y], [3.0, y]]
        } else {
            [[0.0, y], [0.01, y + 0.01], [0.03, y + 0.01], [0.04, y]]
        };
        blk.push_str(
            "0\r\nSPLINE\r\n8\r\n0\r\n70\r\n8\r\n71\r\n3\r\n72\r\n8\r\n73\r\n4\r\n74\r\n0\r\n",
        );
        for kv in [0, 0, 0, 0, 1, 1, 1, 1] {
            blk.push_str(&format!("40\r\n{kv}.0\r\n"));
        }
        for p in pts {
            blk.push_str(&format!(
                "10\r\n{}\r\n20\r\n{}\r\n30\r\n0.0\r\n",
                p[0], p[1]
            ));
        }
    }
    let mut ents = String::new();
    for i in 0..12 {
        ents.push_str(&format!(
            "0\r\nINSERT\r\n8\r\n0\r\n2\r\nSPLBLK\r\n10\r\n{}\r\n20\r\n0.0\r\n30\r\n0.0\r\n",
            f64::from(i) * 20.0
        ));
    }
    for (side, c) in [(1, -700_000.0f64), (2, 700_000.0f64)] {
        ents.push_str(&format!(
            "0\r\nLINE\r\n5\r\nA{side}1\r\n8\r\n0\r\n10\r\n{}\r\n20\r\n{}\r\n30\r\n0.0\r\n11\r\n{}\r\n21\r\n{}\r\n31\r\n0.0\r\n",
            c + 100.0, c + 100.0, c + 100.01, c + 100.0
        ));
        ents.push_str(&format!(
            "0\r\nPOINT\r\n5\r\nA{side}2\r\n8\r\n0\r\n10\r\n{}\r\n20\r\n{}\r\n30\r\n0.0\r\n",
            c + 10.0,
            c + 10.0
        ));
        ents.push_str(&format!(
            "0\r\nLINE\r\n5\r\nA{side}3\r\n8\r\n0\r\n10\r\n{c}\r\n20\r\n{c}\r\n30\r\n0.0\r\n11\r\n{}\r\n21\r\n{c}\r\n31\r\n0.0\r\n",
            c + 50.0
        ));
        ents.push_str(&format!(
            "0\r\nLINE\r\n5\r\nA{side}4\r\n8\r\n0\r\n10\r\n{}\r\n20\r\n{c}\r\n30\r\n0.0\r\n11\r\n{}\r\n21\r\n{c}\r\n31\r\n0.0\r\n",
            c + 50.0,
            c + 50.001
        ));
    }
    format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1021\r\n9\r\n$INSUNITS\r\n70\r\n4\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n0\r\nBLOCK\r\n8\r\n0\r\n2\r\nSPLBLK\r\n70\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n3\r\nSPLBLK\r\n\
{blk}0\r\nENDBLK\r\n8\r\n0\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n{ents}0\r\nENDSEC\r\n0\r\nEOF\r\n"
    )
}

#[tokio::test]
async fn r20_r21_adaptive_spline_block_compression_f32_sliver_elision_and_v4_to_v5_upgrade() {
    let dir = TempDir::new().unwrap();
    let dxf = r20_r21_dxf();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    // Seed a stale encoder_version = 4 cache row and require automatic upgrade to v5.
    seed_stale_v2_layout(dir.path(), "doc-r20", "rev-r20", "lay-r20", dxf.as_bytes());
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r20", 4).unwrap();
    }
    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 7) };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r20", "lay-r20").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r20")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let detail_json: Value =
            serde_json::from_slice(&to_bytes(detail_resp.into_body(), 65536).await.unwrap())
                .unwrap();
        if detail_json["layouts"][0]["encoderVersion"].as_i64() == Some(CURRENT_XCF_ENCODER_VERSION)
            && !candidate.lines.is_empty()
        {
            upgraded = Some(candidate);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let scene = upgraded.expect("R20 stale encoder_version = 4 must auto-upgrade to current");
    let o = scene.head.origin_f64;
    let wcs = |p: [f32; 2]| [o[0] + f64::from(p[0]), o[1] + f64::from(p[1])];

    // 1. 12x INSERT spline block (20 flat + 20 micro 4-point cubics): one segment per spline,
    //    > 85% below the legacy fixed `8 * n_ctrl = 32` segments per spline.
    let block_lines = scene
        .lines
        .iter()
        .filter(|l| {
            let a = wcs(l.p0);
            (-1.0..=300.0).contains(&a[0]) && (-1.0..=130.0).contains(&a[1])
        })
        .count();
    let legacy = 12 * 40 * 32;
    assert_eq!(
        block_lines,
        12 * 40,
        "every flat/micro block spline must emit 1 segment"
    );
    assert!(
        (block_lines as f64) < 0.15 * legacy as f64,
        "R20 spline block compression must exceed 85% ({block_lines} vs legacy {legacy})"
    );

    // 2. Zero non-dot collapsed f32 slivers at |x| = 700,000 mm (ULP = 0.0625 mm).
    let dot = xcad_core::LINE_FLAG_DOT_POINT;
    assert_eq!(
        scene
            .lines
            .iter()
            .filter(|l| (unpack_order_flags(l.order_and_flags) & dot) == 0 && l.p0 == l.p1)
            .count(),
        0,
        "R21 non-dot zero-length slivers must be elided"
    );
    let ent_lines = |handle: u64| -> Vec<&xcad_core::XcfLineRecord> {
        match scene.entities.iter().position(|e| e.handle == handle) {
            Some(idx) => scene
                .lines
                .iter()
                .filter(|l| l.entity_idx == idx as u32)
                .collect(),
            None => Vec::new(),
        }
    };
    for side in [1u64, 2u64] {
        // Isolated 0.01 mm LINE keeps exactly 1 hairline nudged by 1 f32 ULP.
        let micro = ent_lines(0xA01 + side * 0x10);
        assert_eq!(
            micro.len(),
            1,
            "R21 isolated micro LINE must keep 1 segment"
        );
        let l = micro[0];
        let du = (l.p1[0].to_bits() as i64 - l.p0[0].to_bits() as i64).abs()
            + (l.p1[1].to_bits() as i64 - l.p0[1].to_bits() as i64).abs();
        assert_eq!(du, 1, "R21 isolated micro LINE nudge must be exactly 1 ULP");
        // Explicit POINT stays a zero-length DOT record.
        let pt = ent_lines(0xA02 + side * 0x10);
        assert_eq!(pt.len(), 1);
        assert!(pt[0].p0 == pt[0].p1);
        assert_ne!(unpack_order_flags(pt[0].order_and_flags) & dot, 0);
        // Long LINE survives; its collinear 0.001 mm tail touching a surviving vertex is dropped.
        assert_eq!(ent_lines(0xA03 + side * 0x10).len(), 1);
        assert!(ent_lines(0xA04 + side * 0x10).is_empty());
    }
}

#[tokio::test]
async fn r21_v4_to_v5_upgrade_keeps_unchanged_circle_annotation_intact_while_catching_edits() {
    let dir = TempDir::new().unwrap();
    let dxf_v1 = "\
0\r\nSECTION\r\n2\r\nHEADER\r\n\
9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
9\r\n$INSUNITS\r\n70\r\n4\r\n\
0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nCIRCLE\r\n5\r\n50\r\n8\r\n0\r\n10\r\n100.0\r\n20\r\n100.0\r\n30\r\n0.0\r\n40\r\n50.0\r\n\
0\r\nELLIPSE\r\n5\r\n52\r\n8\r\n0\r\n10\r\n200.0\r\n20\r\n200.0\r\n30\r\n0.0\r\n11\r\n2.5\r\n21\r\n0.0\r\n31\r\n0.0\r\n40\r\n0.5\r\n41\r\n0.0\r\n42\r\n6.283185307179586\r\n\
0\r\nTEXT\r\n5\r\n51\r\n8\r\n0\r\n10\r\n300.0\r\n20\r\n100.0\r\n30\r\n0.0\r\n40\r\n10.0\r\n1\r\nDN100\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    // 1. Seed a stale v4 layout and create an annotation anchored on the unchanged CIRCLE (0x50)
    //    carrying a legacy v4 tessellated hash (0xDEAD_BEE4) plus exact WCS bbox [50, 50, 150, 150].
    seed_stale_v2_layout(
        dir.path(),
        "doc-r21-drift",
        "rev-r21-v1",
        "lay-r21-v1",
        dxf_v1.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r21-v1", 4).unwrap();
    }
    let post_circle_ann = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings/doc-r21-drift/annotations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "revId": "rev-r21-v1",
                        "layoutName": "Model",
                        "kind": "leader-arrow",
                        "anchorMode": "entity",
                        "entityHandleHex": "0000000000000050",
                        "viewportId": 0,
                        "entityGeomHash32": 0xDEAD_BEE4u32,
                        "entityBboxWcs": [50.0, 50.0, 150.0, 150.0],
                        "anchorWcs": [100.0, 100.0],
                        "geometry": {"points": [[100.0, 100.0], [160.0, 160.0]]},
                        "style": {"color": "red"},
                        "contentText": "Check valve circle"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_circle_ann.status(), StatusCode::CREATED);

    // Also anchor an annotation on the 5x2.5 mm ELLIPSE (0x52) with a 0.047 mm chord-bbox shift
    // simulating 23->24 chord count change; same-revision upgrade must migrate BOTH hash & bbox.
    let post_ellipse_ann = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings/doc-r21-drift/annotations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "revId": "rev-r21-v1",
                        "layoutName": "Model",
                        "kind": "leader-arrow",
                        "anchorMode": "entity",
                        "entityHandleHex": "0000000000000052",
                        "viewportId": 0,
                        "entityGeomHash32": 0xDEAD_BEE5u32,
                        "entityBboxWcs": [197.547, 198.75, 202.5, 201.25],
                        "anchorWcs": [200.0, 200.0],
                        "geometry": {"points": [[200.0, 200.0], [210.0, 210.0]]},
                        "style": {"color": "red"},
                        "contentText": "Small ellipse chord shift"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_ellipse_ann.status(), StatusCode::CREATED);

    // 2. Trigger automatic v4 -> v5 rebuild of rev-r21-v1 and wait for encoderVersion == 5.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded = false;
    while Instant::now() < deadline {
        let _ = fetch_layout_xcf(&app, "doc-r21-drift", "lay-r21-v1").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r21-drift")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let detail_json: Value =
            serde_json::from_slice(&to_bytes(detail_resp.into_body(), 65536).await.unwrap())
                .unwrap();
        if detail_json["layouts"][0]["encoderVersion"].as_i64() == Some(CURRENT_XCF_ENCODER_VERSION)
        {
            upgraded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(upgraded, "rev-r21-v1 must upgrade to encoder_version = 5");

    // 3. Query drift on the rebuilt rev-r21-v1 -> circle annotation MUST stay `intact`!
    let list_v1 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings/doc-r21-drift/annotations?targetRevId=rev-r21-v1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_v1.status(), StatusCode::OK);
    let anns_v1: Value =
        serde_json::from_slice(&to_bytes(list_v1.into_body(), 65536).await.unwrap()).unwrap();
    let find_by_handle = |arr: &Value, handle_hex: &str| -> Value {
        arr.as_array()
            .unwrap()
            .iter()
            .find(|a| a["entityHandleHex"].as_str() == Some(handle_hex))
            .expect("annotation by handle")
            .clone()
    };
    let circle_v1 = find_by_handle(&anns_v1, "0000000000000050");
    let ellipse_v1 = find_by_handle(&anns_v1, "0000000000000052");
    assert_eq!(
        circle_v1["drift"]["state"], "intact",
        "unchanged circle annotation must stay intact after v4 -> v5 rebuild, got {:?}",
        circle_v1["drift"]
    );
    assert_eq!(
        ellipse_v1["drift"]["state"], "intact",
        "5x2.5mm ellipse with 0.047mm chord-bbox shift must migrate hash+bbox atomically, got {:?}",
        ellipse_v1["drift"]
    );

    // 4. Upload rev2 with the exact same unchanged CIRCLE (0x50) and an in-place edited TEXT
    //    (0x51: "DN100" -> "DN200"). Also verify cross-encoder fallback (rev1 temporarily marked v4
    //    with legacy circle hash vs v5 rev2) keeps unchanged circle `intact` while catching the
    //    in-place text edit as `reshaped`.
    let v1_scene = fetch_layout_xcf(&app, "doc-r21-drift", "lay-r21-v1").await;
    let text_ent = v1_scene
        .entities
        .iter()
        .find(|e| e.handle == 0x51)
        .expect("TEXT 0x51 in rev1");
    let ox = v1_scene.head.origin_f64[0];
    let oy = v1_scene.head.origin_f64[1];
    let text_bbox_wcs = [
        ox + f64::from(text_ent.bbox_rte[0]),
        oy + f64::from(text_ent.bbox_rte[1]),
        ox + f64::from(text_ent.bbox_rte[2]),
        oy + f64::from(text_ent.bbox_rte[3]),
    ];
    let post_text_ann = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings/doc-r21-drift/annotations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "revId": "rev-r21-v1",
                        "layoutName": "Model",
                        "kind": "leader-arrow",
                        "anchorMode": "entity",
                        "entityHandleHex": "0000000000000051",
                        "viewportId": 0,
                        "entityGeomHash32": text_ent.geom_hash32,
                        "entityBboxWcs": text_bbox_wcs,
                        "anchorWcs": [300.0, 100.0],
                        "geometry": {"points": [[300.0, 100.0], [340.0, 130.0]]},
                        "style": {"color": "red"},
                        "contentText": "Verify DN label"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_text_ann.status(), StatusCode::CREATED);

    let dxf_v2 = dxf_v1.replace("DN100", "DN200");
    let mp_v2 = build_multipart_body("r21-v2-boundary", "file", "r21_v2.dxf", dxf_v2.as_bytes());
    let upload_v2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/drawings/doc-r21-drift/revisions")
                .header(
                    header::CONTENT_TYPE,
                    "multipart/form-data; boundary=r21-v2-boundary",
                )
                .body(Body::from(mp_v2))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload_v2.status(), StatusCode::CREATED);
    let v2_json: Value =
        serde_json::from_slice(&to_bytes(upload_v2.into_body(), 65536).await.unwrap()).unwrap();
    let rev2_id = v2_json["revId"].as_str().unwrap().to_string();

    let list_v2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/doc-r21-drift/annotations?targetRevId={rev2_id}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_v2.status(), StatusCode::OK);
    let anns_v2: Value =
        serde_json::from_slice(&to_bytes(list_v2.into_body(), 65536).await.unwrap()).unwrap();
    let find_state = |arr: &Value, handle_hex: &str| -> String {
        arr.as_array()
            .unwrap()
            .iter()
            .find(|a| a["entityHandleHex"].as_str() == Some(handle_hex))
            .expect("annotation by handle")["drift"]["state"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        find_state(&anns_v2, "0000000000000050"),
        "intact",
        "unchanged circle must remain intact on rev2"
    );
    assert_eq!(
        find_state(&anns_v2, "0000000000000051"),
        "reshaped",
        "in-place edited text DN100 -> DN200 must still classify as reshaped"
    );

    // 5. Cross-encoder check (rev1 marked encoder_version=4 with stale circle hash vs v5 rev2):
    //    read-only GET shows unchanged circle `intact` & edited text `reshaped`, while `POST /reanchor`
    //    enforces strict `hash_eq` and rejects un-migrated cross-revision curve hashes with 400.
    let circle_ann_id = circle_v1["annotationId"].as_str().unwrap().to_string();
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r21-v1", 4).unwrap();
        repo.update_annotation_geom_hashes_batch(&[(circle_ann_id.clone(), 0xDEAD_BEE4u32)])
            .unwrap();
    }
    let list_cross = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/drawings/doc-r21-drift/annotations?targetRevId={rev2_id}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_cross.status(), StatusCode::OK);
    let anns_cross: Value =
        serde_json::from_slice(&to_bytes(list_cross.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(find_state(&anns_cross, "0000000000000050"), "intact");
    assert_eq!(find_state(&anns_cross, "0000000000000051"), "reshaped");

    let reanchor_cross = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/drawings/doc-r21-drift/annotations/{circle_ann_id}/reanchor"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "baseRev": 1,
                        "targetRevId": rev2_id,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        reanchor_cross.status(),
        StatusCode::BAD_REQUEST,
        "POST /reanchor across un-migrated encoder versions must require strict hash_eq"
    );
}

fn build_r22_authenticated_ac1024_dwg_bytes(relocate_over_256mib: bool) -> (Vec<u8>, usize) {
    use xcad_dwg_sandbox::dwg::container_r2004::{dwg_adler32, ieee_crc32, unmask_r2004_header};
    use xcad_dwg_sandbox::dwg::header_classes::dwg_crc16;

    struct Bw {
        buf: Vec<u8>,
        bits: usize,
    }
    impl Bw {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bits: 0,
            }
        }
        fn bit(&mut self, b: bool) {
            if self.bits.is_multiple_of(8) {
                self.buf.push(0);
            }
            if b {
                self.buf[self.bits >> 3] |= 1 << (7 - (self.bits & 7));
            }
            self.bits += 1;
        }
        fn u(&mut self, v: u64, n: usize) {
            for i in (0..n).rev() {
                self.bit(((v >> i) & 1) != 0);
            }
        }
        fn rc(&mut self, v: u8) {
            self.u(u64::from(v), 8);
        }
        fn rs(&mut self, v: u16) {
            for b in v.to_le_bytes() {
                self.rc(b);
            }
        }
        fn bs(&mut self, v: u16) {
            if v == 0 {
                self.u(2, 2);
            } else if v == 256 {
                self.u(3, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                self.rs(v);
            }
        }
        fn bl(&mut self, v: u32) {
            if v == 0 {
                self.u(2, 2);
            } else if v < 256 {
                self.u(1, 2);
                self.rc(v as u8);
            } else {
                self.u(0, 2);
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
        }
        fn bd(&mut self, v: f64) {
            if v == 0.0 {
                self.u(2, 2);
            } else if v == 1.0 {
                self.u(1, 2);
            } else {
                self.u(0, 2);
                for b in v.to_le_bytes() {
                    self.rc(b);
                }
            }
        }
        fn rd(&mut self, v: f64) {
            for b in v.to_le_bytes() {
                self.rc(b);
            }
        }
        fn bot(&mut self, v: u16) {
            self.u(0, 2);
            self.rc(v as u8);
        }
        fn tu(&mut self, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            self.bs(units.len() as u16);
            for u in units {
                self.rs(u);
            }
        }
        fn append_bits(&mut self, other: &Bw) {
            for i in 0..other.bits {
                let b = (other.buf[i >> 3] >> (7 - (i & 7))) & 1;
                self.bit(b != 0);
            }
        }
    }
    let pack_obj = |dat: &Bw, str_opt: Option<&Bw>, hdl: &Bw| -> Vec<u8> {
        let mut body = Bw::new();
        body.append_bits(dat);
        if let Some(sb) = str_opt {
            body.append_bits(sb);
            body.rs(sb.bits as u16);
            body.bit(true);
        } else {
            body.bit(false);
        }
        let bitsize = body.bits;
        body.append_bits(hdl);
        let total_bytes = body.bits.div_ceil(8);
        let hdl_bits = total_bytes * 8 - bitsize;
        let mut raw = body.buf;
        raw.resize(total_bytes, 0);
        let mut out = Vec::new();
        out.extend_from_slice(&(total_bytes as u16).to_le_bytes());
        out.push(hdl_bits as u8);
        out.extend_from_slice(&raw);
        let crc = dwg_crc16(&out, 0xC0C1);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    };
    let encode_mc = |v: i64| -> Vec<u8> {
        let neg = v < 0;
        let mut mag = v.unsigned_abs();
        let mut out = Vec::new();
        loop {
            if mag < 0x40 {
                out.push((mag as u8) | if neg { 0x40 } else { 0 });
                break;
            }
            out.push(((mag & 0x7F) as u8) | 0x80);
            mag >>= 7;
        }
        out
    };
    let encode_umc = |mut v: u64| -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            if v < 0x80 {
                out.push(v as u8);
                break;
            }
            out.push(((v & 0x7F) as u8) | 0x80);
            v >>= 7;
        }
        out
    };
    let encode_lz77_literals = |raw: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(raw.len() + 8);
        if raw.len() <= 18 {
            out.push((raw.len() - 3) as u8);
        } else {
            out.push(0x00);
            let mut rem = raw.len() - 18;
            while rem > 0xFF {
                out.push(0x00);
                rem -= 0xFF;
            }
            out.push(rem as u8);
        }
        out.extend_from_slice(raw);
        out.push(0x11);
        out
    };
    let encode_lz77_zero_page = |len: usize| -> Vec<u8> {
        let mut out = vec![0x01, 0x00, 0x00, 0x00, 0x00, 0x20];
        let mut extra = len - 4 - 33;
        while extra > 0xFF {
            out.push(0x00);
            extra -= 0xFF;
        }
        out.push(extra as u8);
        out.push(0x00);
        out.push(0x00);
        out.push(0x11);
        out
    };

    let make_block_header = |handle: u8, name: &str, owned: &[u8]| -> Vec<u8> {
        let mut d = Bw::new();
        d.bot(49);
        d.rc(0x01);
        d.rc(handle);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        for _ in 0..5 {
            d.bit(false);
        }
        d.bl(owned.len() as u32);
        d.bd(0.0);
        d.bd(0.0);
        d.bd(0.0);
        d.rc(0);
        d.bl(0);
        d.bs(0);
        d.bit(true);
        d.rc(0);
        let mut s = Bw::new();
        s.tu(name);
        s.tu("");
        s.tu("");
        let mut h = Bw::new();
        h.rc(0x41);
        h.rc(0x01);
        h.rc(0x00);
        h.rc(0x00);
        for &oh in owned {
            h.rc(0x41);
            h.rc(oh);
        }
        h.rc(0x00);
        h.rc(0x00);
        pack_obj(&d, Some(&s), &h)
    };
    let make_line = |handle: u8, x1: f64, y1: f64, x2: f64, y2: f64| -> Vec<u8> {
        let mut d = Bw::new();
        d.bot(19);
        d.rc(0x01);
        d.rc(handle);
        d.bs(0);
        d.bit(false);
        d.u(2, 2);
        d.bl(0);
        d.bit(true);
        d.bs(256);
        d.bd(1.0);
        d.u(0, 2);
        d.u(0, 2);
        d.u(0, 2);
        d.rc(0);
        d.bit(false);
        d.bit(false);
        d.bit(false);
        d.bs(0);
        d.rc(29);
        d.bit(true);
        d.rd(x1);
        d.u(3, 2);
        d.rd(x2);
        d.rd(y1);
        d.u(3, 2);
        d.rd(y2);
        d.bit(true);
        d.bit(true);
        let mut h = Bw::new();
        h.rc(0x41);
        h.rc(0x10);
        pack_obj(&d, None, &h)
    };
    let obj_bc = {
        let mut d = Bw::new();
        d.bot(48);
        d.rc(0x01);
        d.rc(0x01);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bl(0);
        let mut h = Bw::new();
        h.rc(0x00);
        h.rc(0x41);
        h.rc(0x1F);
        h.rc(0x41);
        h.rc(0x30);
        pack_obj(&d, None, &h)
    };
    let obj_lc = {
        let mut d = Bw::new();
        d.bot(50);
        d.rc(0x01);
        d.rc(0x02);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bl(1);
        let mut h = Bw::new();
        h.rc(0x00);
        h.rc(0x41);
        h.rc(0x10);
        pack_obj(&d, None, &h)
    };
    let obj_l0 = {
        let mut d = Bw::new();
        d.bot(51);
        d.rc(0x01);
        d.rc(0x10);
        d.bs(0);
        d.bl(0);
        d.bit(true);
        d.bs(0);
        d.bs(0x0010);
        d.bs(7);
        d.bl(0);
        d.rc(0);
        let mut s = Bw::new();
        s.tu("0");
        let mut h = Bw::new();
        h.rc(0x41);
        h.rc(0x02);
        h.rc(0x00);
        h.rc(0x00);
        h.rc(0x00);
        pack_obj(&d, Some(&s), &h)
    };
    let obj_ms = make_block_header(0x1F, "*Model_Space", &[0x40]);
    let obj_ps = make_block_header(0x30, "*Paper_Space", &[]);
    let obj_ln = make_line(0x40, 15.0, 25.0, 215.0, 125.0);

    const PAGE_SIZE: usize = 0x7400;
    let mut page0_raw = Vec::new();
    let mut tail_page_raw = Vec::new();
    let (off_bc, off_lc, off_l0, off_ms, off_ps, off_ln, total_obj_size): (
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        usize,
    );
    if relocate_over_256mib {
        off_lc = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_lc);
        off_l0 = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_l0);
        off_ps = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_ps);
        off_ln = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_ln);
        page0_raw.resize(PAGE_SIZE, 0);

        let tail_base = (9_939usize * PAGE_SIZE) as i64;
        tail_page_raw.extend_from_slice(&[0u8; 4]);
        off_bc = tail_base + tail_page_raw.len() as i64;
        tail_page_raw.extend_from_slice(&obj_bc);
        off_ms = tail_base + tail_page_raw.len() as i64;
        tail_page_raw.extend_from_slice(&obj_ms);
        tail_page_raw.resize(PAGE_SIZE, 0);
        total_obj_size = 9_940usize * PAGE_SIZE;
    } else {
        off_bc = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_bc);
        off_lc = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_lc);
        off_l0 = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_l0);
        off_ms = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_ms);
        off_ps = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_ps);
        off_ln = page0_raw.len() as i64;
        page0_raw.extend_from_slice(&obj_ln);
        total_obj_size = page0_raw.len();
    }

    let mut hbody = Vec::new();
    let pairs = [
        (0x01u64, off_bc),
        (0x02u64, off_lc),
        (0x10u64, off_l0),
        (0x1Fu64, off_ms),
        (0x30u64, off_ps),
        (0x40u64, off_ln),
    ];
    let mut prev_h = 0u64;
    let mut prev_o = 0i64;
    for (h, o) in pairs {
        hbody.extend_from_slice(&encode_umc(h - prev_h));
        hbody.extend_from_slice(&encode_mc(o - prev_o));
        prev_h = h;
        prev_o = o;
    }
    hbody.extend_from_slice(&[0x00, 0x00]);
    let mut hsec = Vec::new();
    hsec.extend_from_slice(&((2 + hbody.len()) as u16).to_be_bytes());
    hsec.extend_from_slice(&hbody);
    let hcrc = dwg_crc16(&hsec, 0xC0C1);
    hsec.extend_from_slice(&hcrc.to_be_bytes());
    let tstart = hsec.len();
    hsec.extend_from_slice(&2u16.to_be_bytes());
    let tcrc = dwg_crc16(&hsec[tstart..], 0xC0C1);
    hsec.extend_from_slice(&tcrc.to_be_bytes());

    let mut file = vec![0u8; 0x100];
    file[0..6].copy_from_slice(b"AC1024");
    file[0x13..0x15].copy_from_slice(&30u16.to_le_bytes());

    let mut page_map_raw = Vec::new();
    let mut info_raw = Vec::new();
    info_raw.extend_from_slice(&(if relocate_over_256mib { 4u32 } else { 3u32 }).to_le_bytes());
    info_raw.extend_from_slice(&[0u8; 16]);

    let mut next_pid: i32 = 1;
    let write_data_page = |file: &mut Vec<u8>,
                           page_map_raw: &mut Vec<u8>,
                           pid: i32,
                           sec_id: u32,
                           comp: &[u8],
                           data_crc: u32,
                           start_off: u64|
     -> usize {
        let addr = file.len();
        let mut hdr_words: [u32; 8] = [
            0x4163_043B,
            sec_id,
            comp.len() as u32,
            (32 + comp.len()) as u32,
            start_off as u32,
            (start_off >> 32) as u32,
            0,
            data_crc,
        ];
        let mut plain = [0u8; 32];
        for (k, w) in hdr_words.iter().enumerate() {
            plain[k * 4..(k + 1) * 4].copy_from_slice(&w.to_le_bytes());
        }
        hdr_words[6] = dwg_adler32(data_crc, &plain);
        let mask = 0x4164_536Bu32 ^ (addr as u32);
        for w in hdr_words {
            file.extend_from_slice(&(w ^ mask).to_le_bytes());
        }
        file.extend_from_slice(comp);
        page_map_raw.extend_from_slice(&pid.to_le_bytes());
        page_map_raw.extend_from_slice(&((32 + comp.len()) as u32).to_le_bytes());
        addr
    };
    let push_desc = |info_raw: &mut Vec<u8>,
                     name: &str,
                     sec_size: u64,
                     max_decomp: u32,
                     sec_id: u32,
                     pages: &[(i32, u32, u64)]| {
        info_raw.extend_from_slice(&sec_size.to_le_bytes());
        info_raw.extend_from_slice(&(pages.len() as u32).to_le_bytes());
        info_raw.extend_from_slice(&max_decomp.to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        info_raw.extend_from_slice(&2u32.to_le_bytes());
        info_raw.extend_from_slice(&sec_id.to_le_bytes());
        info_raw.extend_from_slice(&0u32.to_le_bytes());
        let mut nb = [0u8; 64];
        nb[..name.len()].copy_from_slice(name.as_bytes());
        info_raw.extend_from_slice(&nb);
        for &(pid, csz, soff) in pages {
            info_raw.extend_from_slice(&pid.to_le_bytes());
            info_raw.extend_from_slice(&csz.to_le_bytes());
            info_raw.extend_from_slice(&soff.to_le_bytes());
        }
    };

    let hdr_raw = b"NO_HEADER_SENTINEL_R22".to_vec();
    let hdr_comp = encode_lz77_literals(&hdr_raw);
    let hdr_pid = next_pid;
    next_pid += 1;
    write_data_page(
        &mut file,
        &mut page_map_raw,
        hdr_pid,
        1,
        &hdr_comp,
        dwg_adler32(0, &hdr_comp),
        0,
    );
    push_desc(
        &mut info_raw,
        "AcDb:Header",
        hdr_raw.len() as u64,
        hdr_raw.len() as u32,
        1,
        &[(hdr_pid, hdr_comp.len() as u32, 0)],
    );

    if relocate_over_256mib {
        file.extend_from_slice(&[0xDDu8; 0x20]);
        page_map_raw.extend_from_slice(&(-1i32).to_le_bytes());
        page_map_raw.extend_from_slice(&0x20u32.to_le_bytes());
        page_map_raw.extend_from_slice(&[0u8; 16]);
    }

    let hdl_comp = encode_lz77_literals(&hsec);
    let hdl_pid = next_pid;
    next_pid += 1;
    write_data_page(
        &mut file,
        &mut page_map_raw,
        hdl_pid,
        2,
        &hdl_comp,
        dwg_adler32(0, &hdl_comp),
        0,
    );
    push_desc(
        &mut info_raw,
        "AcDb:Handles",
        hsec.len() as u64,
        hsec.len() as u32,
        2,
        &[(hdl_pid, hdl_comp.len() as u32, 0)],
    );

    let mut obj_pages = Vec::new();
    let p0_comp = encode_lz77_literals(&page0_raw);
    let p0_pid = next_pid;
    next_pid += 1;
    let first_obj_page_addr = write_data_page(
        &mut file,
        &mut page_map_raw,
        p0_pid,
        3,
        &p0_comp,
        dwg_adler32(0, &p0_comp),
        0,
    );
    obj_pages.push((p0_pid, p0_comp.len() as u32, 0u64));

    if relocate_over_256mib {
        let zero_comp = encode_lz77_zero_page(PAGE_SIZE);
        let zero_crc = dwg_adler32(0, &zero_comp);
        for p_idx in 1..9_939usize {
            let pid = next_pid;
            next_pid += 1;
            let soff = (p_idx * PAGE_SIZE) as u64;
            write_data_page(
                &mut file,
                &mut page_map_raw,
                pid,
                3,
                &zero_comp,
                zero_crc,
                soff,
            );
            obj_pages.push((pid, zero_comp.len() as u32, soff));
        }
        let tail_comp = encode_lz77_literals(&tail_page_raw);
        let tail_pid = next_pid;
        next_pid += 1;
        let tail_soff = (9_939usize * PAGE_SIZE) as u64;
        write_data_page(
            &mut file,
            &mut page_map_raw,
            tail_pid,
            3,
            &tail_comp,
            dwg_adler32(0, &tail_comp),
            tail_soff,
        );
        obj_pages.push((tail_pid, tail_comp.len() as u32, tail_soff));
    }
    push_desc(
        &mut info_raw,
        "AcDb:AcDbObjects",
        total_obj_size as u64,
        if relocate_over_256mib {
            PAGE_SIZE as u32
        } else {
            total_obj_size as u32
        },
        3,
        &obj_pages,
    );

    if relocate_over_256mib {
        let prev_comp = encode_lz77_zero_page(31_744);
        let prev_pid = next_pid;
        next_pid += 1;
        write_data_page(
            &mut file,
            &mut page_map_raw,
            prev_pid,
            16,
            &prev_comp,
            dwg_adler32(0, &prev_comp),
            0,
        );
        push_desc(
            &mut info_raw,
            "AcDb:Preview",
            31_744,
            31_744,
            16,
            &[(prev_pid, prev_comp.len() as u32, 0)],
        );
    }

    let info_pid = next_pid;
    next_pid += 1;
    let info_comp = encode_lz77_literals(&info_raw);
    let mut info_hdr = [0u8; 20];
    info_hdr[0..4].copy_from_slice(&0x4163_003Bu32.to_le_bytes());
    info_hdr[4..8].copy_from_slice(&(info_raw.len() as u32).to_le_bytes());
    info_hdr[8..12].copy_from_slice(&(info_comp.len() as u32).to_le_bytes());
    info_hdr[12..16].copy_from_slice(&2u32.to_le_bytes());
    let info_crc = dwg_adler32(dwg_adler32(0, &info_hdr), &info_comp);
    info_hdr[16..20].copy_from_slice(&info_crc.to_le_bytes());
    file.extend_from_slice(&info_hdr);
    file.extend_from_slice(&info_comp);
    page_map_raw.extend_from_slice(&info_pid.to_le_bytes());
    page_map_raw.extend_from_slice(&((20 + info_comp.len()) as u32).to_le_bytes());

    let map_pid = next_pid;
    let map_addr = file.len() as u64;
    let map_comp = encode_lz77_literals(&page_map_raw);
    let mut map_hdr = [0u8; 20];
    map_hdr[0..4].copy_from_slice(&0x4163_0E3Bu32.to_le_bytes());
    map_hdr[4..8].copy_from_slice(&(page_map_raw.len() as u32).to_le_bytes());
    map_hdr[8..12].copy_from_slice(&(map_comp.len() as u32).to_le_bytes());
    map_hdr[12..16].copy_from_slice(&2u32.to_le_bytes());
    let map_crc = dwg_adler32(dwg_adler32(0, &map_hdr), &map_comp);
    map_hdr[16..20].copy_from_slice(&map_crc.to_le_bytes());
    file.extend_from_slice(&map_hdr);
    file.extend_from_slice(&map_comp);

    let mirror_addr = file.len() as u64;
    let mut plain_hdr = vec![0u8; 0x6C];
    plain_hdr[0..12].copy_from_slice(b"AcFssFcAJMB\0");
    plain_hdr[0x28..0x2C].copy_from_slice(&10u32.to_le_bytes());
    plain_hdr[0x34..0x3C].copy_from_slice(&mirror_addr.to_le_bytes());
    plain_hdr[0x50..0x54].copy_from_slice(&map_pid.to_le_bytes());
    plain_hdr[0x54..0x5C].copy_from_slice(&(map_addr - 0x100).to_le_bytes());
    plain_hdr[0x5C..0x60].copy_from_slice(&info_pid.to_le_bytes());
    plain_hdr[0x60..0x64].copy_from_slice(&4u32.to_le_bytes());
    let hdr_crc = ieee_crc32(&plain_hdr);
    plain_hdr[0x68..0x6C].copy_from_slice(&hdr_crc.to_le_bytes());
    let masked_108 = unmask_r2004_header(&plain_hdr);
    file[0x80..0xEC].copy_from_slice(&masked_108);
    file.extend_from_slice(&masked_108);

    (file, first_obj_page_addr)
}

#[tokio::test]
async fn r22_over_256mib_relocated_dwg_mirror_recovery_and_fail_closed_checksums() {
    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();
    let boundary = "xcad-r22-boundary";

    let upload_dwg = |filename: &str, bytes: &[u8]| {
        let mp = build_multipart_body(boundary, "file", filename, bytes);
        let router = app.clone();
        async move {
            router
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
                .unwrap()
        }
    };
    let fetch_raw_xcf = |doc_id: String, layout_id: String| {
        let router = app.clone();
        async move {
            let resp = router
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap()
        }
    };

    // 1. Compact baseline upload -> 201 Created.
    let (base_dwg, _) = build_r22_authenticated_ac1024_dwg_bytes(false);
    let resp_base = upload_dwg("r22_base.dwg", &base_dwg).await;
    assert_eq!(resp_base.status(), StatusCode::CREATED);
    let base_json: Value =
        serde_json::from_slice(&to_bytes(resp_base.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    let base_xcf = fetch_raw_xcf(
        base_json["docId"].as_str().unwrap().to_string(),
        base_json["layouts"][0]["layoutId"]
            .as_str()
            .unwrap()
            .to_string(),
    )
    .await;

    // 2. 295.18 MB (> 256 MiB) relocated-core-tables incremental DWG -> 201 Created & byte-identical XCF1!
    let (reloc_dwg, first_obj_page_addr) = build_r22_authenticated_ac1024_dwg_bytes(true);
    let resp_reloc = upload_dwg("r22_relocated_295mb.dwg", &reloc_dwg).await;
    assert_eq!(resp_reloc.status(), StatusCode::CREATED);
    let reloc_json: Value =
        serde_json::from_slice(&to_bytes(resp_reloc.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert!(reloc_json["layouts"].as_array().unwrap().len() >= 2);
    let reloc_xcf = fetch_raw_xcf(
        reloc_json["docId"].as_str().unwrap().to_string(),
        reloc_json["layouts"][0]["layoutId"]
            .as_str()
            .unwrap()
            .to_string(),
    )
    .await;
    assert_eq!(
        reloc_xcf.as_ref(),
        base_xcf.as_ref(),
        "295.18 MB relocated incremental DWG must produce byte-identical Model XCF1 vs compact baseline"
    );

    // 3. Primary-header-wiped DWG with valid secondHeaderAddr mirror -> 201 Created & byte-identical XCF1!
    let mut mirror_dwg = reloc_dwg.clone();
    mirror_dwg[0x80..0xEC].fill(0x55);
    let resp_mirror = upload_dwg("r22_mirror_recovery.dwg", &mirror_dwg).await;
    assert_eq!(resp_mirror.status(), StatusCode::CREATED);
    let mirror_json: Value = serde_json::from_slice(
        &to_bytes(resp_mirror.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let mirror_xcf = fetch_raw_xcf(
        mirror_json["docId"].as_str().unwrap().to_string(),
        mirror_json["layouts"][0]["layoutId"]
            .as_str()
            .unwrap()
            .to_string(),
    )
    .await;
    assert_eq!(mirror_xcf.as_ref(), base_xcf.as_ref());

    // 4. 1-bit literal-corrupted dataChecksum DWG -> 400 Bad Request with zero dirty DB/pack records!
    let lz77_hdr_len = 1 + (0x7400usize - 18).div_ceil(255);
    let mut bad_lit_dwg = reloc_dwg.clone();
    bad_lit_dwg[first_obj_page_addr + 32 + lz77_hdr_len + 8] ^= 0x01;
    let resp_bad = upload_dwg("r22_corrupt_data_crc.dwg", &bad_lit_dwg).await;
    assert_eq!(
        resp_bad.status(),
        StatusCode::BAD_REQUEST,
        "1-bit literal payload corruption must fail closed with 400 Bad Request"
    );
    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/drawings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: Value =
        serde_json::from_slice(&to_bytes(list_resp.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    let docs = list_json["items"]
        .as_array()
        .or_else(|| list_json.as_array())
        .expect("drawings list array");
    assert_eq!(
        docs.len(),
        3,
        "rejected corrupt upload must leave zero dirty DB records (expected only the 3 valid uploads)"
    );
}

fn r23_mtext_inline_shx_pair_dxf() -> String {
    let p1 =
        "1）暖通空调风管安装须严格按图施工：风口定位准确，支吊架间距合规，调试完成前严禁擅自改动。";
    let p9 = "9）冷冻水与冷却水主管按DN150及PN1.6设计，穿墙套管须依据GB50243规范预埋封堵，支吊架防锈涂装须满足设计要求，试压冲洗合格后方可绝热保温，竣工前须完成风量水力平衡调试验收。";
    let raw_mtext = format!(
        r"\A1;{{\Fgbenor,hztxt|c134;\C7;{p1}\P2）风机盘管及新风机组就位前应核查预留孔洞尺寸与标高。\P3）空调风管采用镀锌钢板制作，咬口严密且漏风量符合规范。\P4）防火阀与排烟防火阀距墙体表面不大于200mm并设独立吊架。\P5）冷水管道最低点设泄水阀，最高点设自动排气阀并引至排水沟。\P6）管道保温层接缝须错开粘接严密，防潮层完整无破损渗漏。\P7）风管穿过变形缝两侧应设防火软接头并留足伸缩余量。\P8）机房内设备基础减振器须按荷载均匀布置并调平固定。\P{p9}}}"
    );
    format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n\
         9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
         9\r\n$INSUNITS\r\n70\r\n4\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nTABLES\r\n\
         0\r\nTABLE\r\n2\r\nSTYLE\r\n\
         0\r\nSTYLE\r\n2\r\nPB-AC\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.8\r\n50\r\n0.0\r\n3\r\ngbeitc.shx\r\n4\r\nhztxt.shx\r\n\
         0\r\nENDTAB\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         0\r\nTEXT\r\n5\r\n2301\r\n8\r\n0\r\n7\r\nPB-AC\r\n10\r\n0.0\r\n20\r\n8600.0\r\n40\r\n169.229\r\n41\r\n0.8\r\n1\r\n一、暖通设计总说明\r\n\
         0\r\nMTEXT\r\n5\r\n2302\r\n8\r\n0\r\n7\r\nPB-AC\r\n10\r\n0.0\r\n20\r\n8309.13\r\n40\r\n169.229\r\n41\r\n5921.613\r\n71\r\n1\r\n73\r\n1\r\n44\r\n1.0\r\n1\r\n{raw_mtext}\r\n\
         0\r\nTEXT\r\n5\r\n2303\r\n8\r\n0\r\n7\r\nPB-AC\r\n10\r\n0.0\r\n20\r\n5213.22\r\n40\r\n169.229\r\n41\r\n0.8\r\n1\r\n二、主要空调设备参数表\r\n\
         0\r\nLINE\r\n5\r\n2304\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n5050.0\r\n11\r\n5921.613\r\n21\r\n5050.0\r\n\
         0\r\nLINE\r\n5\r\n2305\r\n8\r\n0\r\n10\r\n0.0\r\n20\r\n4400.0\r\n11\r\n5921.613\r\n21\r\n4400.0\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n"
    )
}

#[tokio::test]
async fn r23_mtext_inline_shx_pair_clears_section_and_v5_to_v6_auto_upgrades() {
    const {
        assert!(
            CURRENT_XCF_ENCODER_VERSION >= 7,
            "R23 stale v5 caches must auto-upgrade to CURRENT_XCF_ENCODER_VERSION (>= 7)"
        );
    }

    let dir = TempDir::new().unwrap();
    let dxf = r23_mtext_inline_shx_pair_dxf();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    let assert_r23_scene_and_search = |scene: &XcfScene, search: &XcfScene, tag: &str| {
        let oy = scene.head.origin_f64[1];
        let mtext_ent_idx = scene
            .entities
            .iter()
            .position(|e| e.handle == 0x2302)
            .expect("R23 MTEXT handle 0x2302") as u32;
        let mtext_texts: Vec<_> = scene
            .texts
            .iter()
            .filter(|t| t.entity_idx == mtext_ent_idx)
            .collect();
        assert!(!mtext_texts.is_empty(), "{tag}: MTEXT must emit TXT0 runs");

        let mut row_ys: Vec<f64> = Vec::new();
        for run in &mtext_texts {
            let bv_len = f64::from(run.basis_v[0]).hypot(f64::from(run.basis_v[1]));
            assert!(
                (bv_len - 169.229).abs() < 0.05,
                "{tag}: MTEXT |basis_v| must stay 169.23, got {bv_len:.3}"
            );
            let font_name = std::str::from_utf8(
                &scene.strings[run.font_off as usize..(run.font_off + run.font_len) as usize],
            )
            .unwrap();
            assert_eq!(font_name, "SimHei", "{tag}: expected SimHei BigFont hint");
            let wy = oy + f64::from(run.anchor_rte[1]);
            assert!(
                wy > 5400.0,
                "{tag}: MTEXT TXT0 baseline {wy:.2} leaked into [0..5400]"
            );
            if row_ys.iter().all(|&y| (y - wy).abs() > 1.0) {
                row_ys.push(wy);
            }
        }
        row_ys.sort_by(|a, b| b.total_cmp(a));
        assert_eq!(
            row_ys.len(),
            10,
            "{tag}: expected strictly 10 wrapped baseline rows, got {} ({row_ys:?})",
            row_ys.len()
        );
        let bottom_y = *row_ys.last().unwrap();
        assert!(
            (bottom_y - 5601.47).abs() < 0.5,
            "{tag}: 10th row baseline must land near 5601.47, got {bottom_y:.3}"
        );

        let srh_oy = search.head.origin_f64[1];
        let mut srh_chars = 0usize;
        for sr in &search.search_runs {
            if (sr.entity_ref & 0x00FF_FFFF) != mtext_ent_idx {
                continue;
            }
            let start = sr.chr_start as usize;
            let end = start + sr.chr_count as usize;
            for cb in &search.char_boxes[start..end] {
                srh_chars += 1;
                let min_y = (srh_oy + f64::from(cb.origin_rte[1]))
                    .min(srh_oy + f64::from(cb.origin_rte[1]) + f64::from(cb.height_v[1]));
                assert!(
                    min_y > 5400.0,
                    "{tag}: MTEXT SRH0 char box min_y={min_y:.2} overlapped [0..5400]"
                );
            }
        }
        assert!(srh_chars > 200, "{tag}: expected MTEXT SRH0 char boxes");
    };

    // 1. Fresh HTTP upload path -> immediate v6 XCF1 & search.xcf clearance.
    let up = upload_dxf(&app, "r23_mtext_inline_shx_pair.dxf", &dxf).await;
    let model_lay = &up.layouts[0].0;
    let fresh_scene = fetch_layout_xcf(&app, &up.doc_id, model_lay).await;
    let fresh_search = fetch_layout_search(&app, &up.doc_id, model_lay).await;
    assert_r23_scene_and_search(&fresh_scene, &fresh_search, "R23 fresh HTTP upload");

    // 2. Stale encoder_version = 5 cache row -> requesting /xcf auto-upgrades to v6.
    seed_stale_v2_layout(
        dir.path(),
        "doc-r23-stale",
        "rev-r23-stale",
        "lay-r23-stale",
        dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r23-stale", 5).unwrap();
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_version = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r23-stale", "lay-r23-stale").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r23-stale")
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
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.texts.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_version = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(
        upgraded_version,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R23 stale encoder_version = 5 must auto-upgrade to CURRENT_XCF_ENCODER_VERSION = 7"
    );
    let upgraded_scene = upgraded_scene.expect("R23 upgraded scene");
    let upgraded_search = fetch_layout_search(&app, "doc-r23-stale", "lay-r23-stale").await;
    assert_r23_scene_and_search(&upgraded_scene, &upgraded_search, "R23 v5->v6 auto-upgrade");
}

fn r24_sheet_cell_fit_dxf() -> String {
    let mut w = DwgBitWriter::new();
    w.write_basic_header(150.0);
    w.write_rc(4); // sheet_ver = 4
                   // default CellAttr ver=1: style_id (0x04) | align (0x10) | margin_ratio (0x20) | text_h (0x40) = 0x74
    w.write_rc(1);
    w.write_rc(0x74);
    w.push_handle(0x204E); // _TEL_DIM
    w.write_rc(5); // MC
    w.write_bd(0.20); // margin_ratio
    w.write_bd(5.0); // text_h_paper -> 750.0 world
    for _ in 0..3 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_bs(7);
        w.push_handle(0);
        w.write_bd(0.0);
    }
    // TitleHeader (show=0)
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(7.0);
    w.write_rc(0);
    w.write_rc(1);
    w.write_bs(0);
    w.write_rc(1);
    w.write_rc(0);
    w.write_string("");
    w.write_rc(1);
    w.write_rc(0);
    // 1 col (43.0 * 150 = 6450.0)
    w.write_bs(1);
    w.write_rc(1);
    w.write_rc(1);
    w.write_rc(0);
    w.write_rc(1);
    w.write_rc(2);
    w.write_rc(0);
    w.write_bd(43.0);
    // 5 rows (7.0 * 150 = 1050.0)
    w.write_bs(5);
    for _ in 0..5 {
        w.write_rc(1);
        w.write_rc(1);
        w.write_rc(2);
        w.write_rc(0);
        w.write_bd(7.0);
        w.write_rc(0);
    }
    w.write_bs(0); // n_merged = 0
    for (txt, style_ov) in [
        ("穿低压流体输送用焊接钢管(钢导管)敷设", None),
        ("280℃动作的常闭防烟阀", None),
        ("C-02A, 100X100 - 100X100", None),
        ("弯通", None),
        ("空调风管防烟防火阀联动控制", Some(0x204F)),
    ] {
        w.write_rc(1);
        w.write_bs(0);
        w.write_rc(1);
        if let Some(sid) = style_ov {
            w.write_rc(0x04);
            w.push_handle(sid);
        } else {
            w.write_rc(0);
        }
        w.write_string(txt);
    }
    w.write_bd(7.0);
    w.write_rc(7); // BottomLeft at [0, 0, 0] -> X=[0..6450]
    w.write_3bd([0.0, 0.0, 0.0]);
    w.write_bd(0.0);
    w.write_rc(0);

    format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n\
         9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
         9\r\n$DWGCODEPAGE\r\n3\r\nANSI_936\r\n\
         9\r\n$INSUNITS\r\n70\r\n4\r\n\
         0\r\nENDSEC\r\n\
         {}\
         0\r\nSECTION\r\n2\r\nTABLES\r\n\
         0\r\nTABLE\r\n2\r\nSTYLE\r\n\
         0\r\nSTYLE\r\n5\r\n204E\r\n2\r\n_TEL_DIM\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.8\r\n50\r\n0.0\r\n3\r\nSIMPLEX\r\n4\r\nHZTXT\r\n\
         0\r\nSTYLE\r\n5\r\n204F\r\n2\r\nTT_SIMHEI\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.8\r\n50\r\n0.0\r\n3\r\n\r\n4\r\n\r\n\
         1001\r\nACAD\r\n1000\r\nSimHei\r\n1071\r\n0\r\n\
         0\r\nENDTAB\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         {}\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::Sheet]),
        w.to_dxf_proxy("2401", "0", 500)
    )
}

#[tokio::test]
async fn r24_sheet_cell_text_fits_column_borders_and_v6_to_v7_auto_upgrades() {
    const {
        assert!(
            CURRENT_XCF_ENCODER_VERSION >= 7,
            "R24 requires CURRENT_XCF_ENCODER_VERSION >= 7 so stale v6 schedule-table caches auto-upgrade"
        );
    }

    let dir = TempDir::new().unwrap();
    let dxf = r24_sheet_cell_fit_dxf();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    let assert_r24_bounds = |scene: &XcfScene, search: &XcfScene, tag: &str| {
        let ox = scene.head.origin_f64[0];
        let min_x = 150.0 - 5.0;
        let max_x = 6300.0 + 5.0;

        assert!(!scene.texts.is_empty(), "{tag}: expected TXT0 runs");
        for run in &scene.texts {
            let bv_len = f64::from(run.basis_v[0]).hypot(f64::from(run.basis_v[1]));
            assert!(
                (bv_len - 750.0).abs() < 0.5,
                "{tag}: Sheet TXT0 |basis_v| must stay 750.0 (EmHeight), got {bv_len:.2}"
            );
        }
        let mut glyph_strokes = 0usize;
        for l in &scene.lines {
            if (unpack_order_flags(l.order_and_flags) & xcad_core::LINE_FLAG_GLYPH_STROKE) == 0 {
                continue;
            }
            glyph_strokes += 1;
            let x0 = ox + f64::from(l.p0[0]);
            let x1 = ox + f64::from(l.p1[0]);
            assert!(
                x0 >= min_x && x0 <= max_x && x1 >= min_x && x1 <= max_x,
                "{tag}: glyph stroke X [{x0:.2}, {x1:.2}] crossed padded bounds [{min_x:.2}..{max_x:.2}]"
            );
        }
        assert!(glyph_strokes > 20, "{tag}: expected SHX glyph strokes");

        assert_eq!(search.search_runs.len(), 5, "{tag}: expected 5 SRH0 cells");
        for sr in &search.search_runs {
            let text = run_text(search, sr);
            let bb = run_wcs_bbox(search, sr);
            assert!(
                bb[0] >= min_x && bb[2] <= max_x,
                "{tag}: SRH0 cell {text:?} X=[{:.2}..{:.2}] overflowed padded cell [{min_x:.2}..{max_x:.2}]",
                bb[0],
                bb[2]
            );
        }
    };

    // 1. Fresh HTTP upload -> immediate v7 bounds closure.
    let up = upload_dxf(&app, "r24_sheet_cell_fit.dxf", &dxf).await;
    let model_lay = &up.layouts[0].0;
    let fresh_scene = fetch_layout_xcf(&app, &up.doc_id, model_lay).await;
    let fresh_search = fetch_layout_search(&app, &up.doc_id, model_lay).await;
    assert_r24_bounds(&fresh_scene, &fresh_search, "R24 fresh HTTP upload");

    // 2. Stale encoder_version = 6 cache row -> /xcf auto-upgrades to v7.
    seed_stale_v2_layout(
        dir.path(),
        "doc-r24-stale",
        "rev-r24-stale",
        "lay-r24-stale",
        dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r24-stale", 6).unwrap();
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_version = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r24-stale", "lay-r24-stale").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r24-stale")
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
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.texts.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_version = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(
        upgraded_version,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R24 stale encoder_version = 6 must auto-upgrade to CURRENT_XCF_ENCODER_VERSION"
    );
    let upgraded_scene = upgraded_scene.expect("R24 upgraded scene");
    let upgraded_search = fetch_layout_search(&app, "doc-r24-stale", "lay-r24-stale").await;
    assert_r24_bounds(&upgraded_scene, &upgraded_search, "R24 v6->v7 auto-upgrade");
}

#[tokio::test]
async fn r25_keyhole_xclip_hatch_flag33_multi_island_and_v7_to_v8_auto_upgrade() {
    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 8) };

    let ident_40 = "40\r\n1.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n\
                    40\r\n0.0\r\n40\r\n1.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n\
                    40\r\n0.0\r\n40\r\n0.0\r\n40\r\n1.0\r\n40\r\n0.0\r\n";
    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n\
         9\r\n$ACADVER\r\n1\r\nAC1024\r\n\
         9\r\n$XCLIPFRAME\r\n280\r\n1\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
         0\r\nBLOCK\r\n8\r\n0\r\n2\r\nKEYHOLE_PLAN\r\n70\r\n0\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nLINE\r\n8\r\n0\r\n10\r\n0\r\n20\r\n500\r\n11\r\n1000\r\n21\r\n500\r\n\
         0\r\nTEXT\r\n8\r\n0\r\n10\r\n440\r\n20\r\n480\r\n40\r\n20\r\n1\r\nHOLE_CLIPPED\r\n\
         0\r\nTEXT\r\n8\r\n0\r\n10\r\n80\r\n20\r\n480\r\n40\r\n20\r\n1\r\nOUTER_KEPT\r\n\
         0\r\nENDBLK\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         0\r\nINSERT\r\n5\r\n400\r\n102\r\n{{ACAD_XDICTIONARY\r\n360\r\n401\r\n102\r\n}}\r\n8\r\n0\r\n2\r\nKEYHOLE_PLAN\r\n10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n\
         0\r\nHATCH\r\n8\r\n0\r\n2\r\nSOLID\r\n70\r\n1\r\n71\r\n0\r\n91\r\n1\r\n\
         92\r\n33\r\n93\r\n10\r\n\
         72\r\n1\r\n10\r\n1100\r\n20\r\n0\r\n11\r\n1300\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1300\r\n20\r\n0\r\n11\r\n1300\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1300\r\n20\r\n200\r\n11\r\n1100\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1100\r\n20\r\n200\r\n11\r\n1100\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1500\r\n20\r\n0\r\n11\r\n1700\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1700\r\n20\r\n0\r\n11\r\n1700\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1700\r\n20\r\n200\r\n11\r\n1500\r\n21\r\n200\r\n\
         72\r\n1\r\n10\r\n1500\r\n20\r\n200\r\n11\r\n1500\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n1900\r\n20\r\n0\r\n11\r\n2200\r\n21\r\n0\r\n\
         72\r\n1\r\n10\r\n2200\r\n20\r\n0\r\n11\r\n2200\r\n21\r\n300\r\n\
         97\r\n0\r\n75\r\n0\r\n76\r\n1\r\n98\r\n0\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nOBJECTS\r\n\
         0\r\nDICTIONARY\r\n5\r\n401\r\n100\r\nAcDbDictionary\r\n3\r\nACAD_FILTER\r\n350\r\n402\r\n\
         0\r\nDICTIONARY\r\n5\r\n402\r\n100\r\nAcDbDictionary\r\n3\r\nSPATIAL\r\n350\r\n403\r\n\
         0\r\nSPATIAL_FILTER\r\n5\r\n403\r\n100\r\nAcDbFilter\r\n100\r\nAcDbSpatialFilter\r\n\
         70\r\n10\r\n\
         10\r\n-1.0e10\r\n20\r\n-1.0e10\r\n\
         10\r\n1.0e10\r\n20\r\n-1.0e10\r\n\
         10\r\n1.0e10\r\n20\r\n1.0e10\r\n\
         10\r\n-1.0e10\r\n20\r\n1.0e10\r\n\
         10\r\n-1.0e10\r\n20\r\n-1.0e10\r\n\
         10\r\n400.0\r\n20\r\n400.0\r\n\
         10\r\n600.0\r\n20\r\n400.0\r\n\
         10\r\n600.0\r\n20\r\n600.0\r\n\
         10\r\n400.0\r\n20\r\n600.0\r\n\
         10\r\n400.0\r\n20\r\n400.0\r\n\
         71\r\n1\r\n72\r\n0\r\n73\r\n0\r\n{ident_40}{ident_40}290\r\n0\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n"
    );

    let dir = TempDir::new().unwrap();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    let assert_r25 = |scene: &XcfScene, search: &XcfScene, tag: &str| {
        let ext = scene.head.wcs_extents;
        assert!(
            ext.iter().all(|v| v.is_finite())
                && (ext[2] - ext[0]) < 3000.0
                && (ext[3] - ext[1]) < 3000.0,
            "{tag}: keyhole wcs_extents must stay finite & tight, got {ext:?}"
        );
        let texts: Vec<String> = search
            .search_runs
            .iter()
            .map(|r| run_text(search, r).to_string())
            .collect();
        assert!(
            texts.iter().any(|t| t == "OUTER_KEPT"),
            "{tag}: exterior text must remain in SRH0: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "HOLE_CLIPPED"),
            "{tag}: keyhole interior text must be clipped out of SRH0: {texts:?}"
        );
        let ox = scene.head.origin_f64[0];
        let mut i1 = 0usize;
        let mut i2 = 0usize;
        let mut dangling = 0usize;
        for t in &scene.tris {
            let cx = ox + (f64::from(t.v0[0]) + f64::from(t.v1[0]) + f64::from(t.v2[0])) / 3.0;
            if (1100.0..=1300.0).contains(&cx) {
                i1 += 1;
            } else if (1500.0..=1700.0).contains(&cx) {
                i2 += 1;
            } else if cx > 1850.0 {
                dangling += 1;
            }
        }
        assert!(
            i1 >= 2 && i2 >= 2,
            "{tag}: both hatch islands must triangulate ({i1}, {i2})"
        );
        assert_eq!(
            dangling, 0,
            "{tag}: dangling wall chain must emit 0 triangles"
        );
    };

    // 1. Fresh HTTP upload.
    let up = upload_dxf(&app, "r25_keyhole_hatch.dxf", &dxf).await;
    let model_lay = &up.layouts[0].0;
    let fresh_scene = fetch_layout_xcf(&app, &up.doc_id, model_lay).await;
    let fresh_search = fetch_layout_search(&app, &up.doc_id, model_lay).await;
    assert_r25(&fresh_scene, &fresh_search, "R25 fresh upload");

    // 2. Stale encoder_version = 7 cache -> auto-upgrades to v8.
    seed_stale_v2_layout(
        dir.path(),
        "doc-r25-stale",
        "rev-r25-stale",
        "lay-r25-stale",
        dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r25-stale", 7).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_version = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r25-stale", "lay-r25-stale").await;
        let detail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r25-stale")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let detail_json: Value =
            serde_json::from_slice(&to_bytes(detail_resp.into_body(), 65536).await.unwrap())
                .unwrap();
        let ver = detail_json["layouts"][0]["encoderVersion"].as_i64();
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.tris.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_version = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        upgraded_version,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R25 v7 cache must auto-upgrade to CURRENT_XCF_ENCODER_VERSION"
    );
    let upgraded_search = fetch_layout_search(&app, "doc-r25-stale", "lay-r25-stale").await;
    assert_r25(
        &upgraded_scene.unwrap(),
        &upgraded_search,
        "R25 v7->v8 upgrade",
    );
}

#[tokio::test]
async fn r26_mtext_px_world_p_aec_mtext_pipe_fitting_and_18_layouts() {
    // Build synthetic DXF with:
    // - \pxi-2,l3,t5; and \pi-1000,l1500,t500; MTEXT entities (H=500, rect_width=5000)
    // - AecMText (align_mode=10 Baseline-Left, line_gap=250, h=350)
    // - 5-port PipeFitting (4 horizontal + 5th vertical riser |dz|=1.0)
    // - 18 named paper layouts (Model + Layout01..Layout18 = 19 layouts)
    let mut w_mt = DwgBitWriter::new();
    w_mt.write_basic_header(100.0);
    w_mt.write_rc(2);
    w_mt.push_handle(0x260F); // NOTE_SONG TrueType style
    w_mt.write_string("AEC_ROW0\\PAEC_ROW1");
    w_mt.write_3bd([100.0, 200.0, 0.0]);
    w_mt.write_bd(3.5); // 3.5 * 100 = 350.0
    w_mt.write_bd(0.0);
    w_mt.write_rc(10); // Baseline-Left
    w_mt.write_rc(0);
    w_mt.write_rc(1);
    w_mt.write_bd(4000.0);
    w_mt.write_bd(250.0); // exact line_gap = 250 -> step = 600

    let mut w_pf = DwgBitWriter::new();
    w_pf.write_basic_header(100.0);
    for b in [1u8, 0, 1, 1, 6, 1, 0, 0] {
        w_pf.write_rc(b);
    }
    w_pf.write_bd(0.0);
    w_pf.write_3bd([8000.0, 2000.0, 0.0]);
    w_pf.write_bl(5);
    for dir in [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
    ] {
        w_pf.write_3bd(dir);
    }

    let mut extra_paper_ents = String::new();
    for idx in 1..=18u32 {
        extra_paper_ents.push_str(&format!(
            "0\r\nLINE\r\n8\r\n0\r\n67\r\n1\r\n410\r\nLayout{idx:02}\r\n10\r\n0\r\n20\r\n0\r\n11\r\n100\r\n21\r\n100\r\n"
        ));
    }

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n\
         9\r\n$ACADVER\r\n1\r\nAC1021\r\n\
         9\r\n$DWGCODEPAGE\r\n3\r\nANSI_936\r\n\
         0\r\nENDSEC\r\n\
         {}\
         0\r\nSECTION\r\n2\r\nTABLES\r\n\
         0\r\nTABLE\r\n2\r\nSTYLE\r\n\
         0\r\nSTYLE\r\n5\r\n260F\r\n2\r\nNOTE_SONG\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n1.0\r\n3\r\n\r\n4\r\n\r\n\
         1001\r\nACAD\r\n1000\r\nSimSun\r\n1071\r\n0\r\n\
         0\r\nENDTAB\r\n\
         0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         0\r\nMTEXT\r\n5\r\n2610\r\n8\r\n0\r\n7\r\nNOTE_SONG\r\n10\r\n0.0\r\n20\r\n10000.0\r\n40\r\n500.0\r\n41\r\n5000.0\r\n71\r\n1\r\n1\r\n\\pxi-2,l3,t5;1.^I结构总说明第一条段落测试\r\n\
         0\r\nMTEXT\r\n5\r\n2611\r\n8\r\n0\r\n7\r\nNOTE_SONG\r\n10\r\n0.0\r\n20\r\n5000.0\r\n40\r\n500.0\r\n41\r\n5000.0\r\n71\r\n1\r\n1\r\n\\pi-1000,l1500,t500;2.^I暖通总说明第二条段落测试\r\n\
         {}{}{}\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        classes_section(&[AecClassKind::AecMText, AecClassKind::PipeFitting]),
        w_mt.to_dxf_proxy("2612", "0", 500),
        w_pf.to_dxf_proxy("2613", "0", 501),
        extra_paper_ents
    );

    let dir = TempDir::new().unwrap();
    let app = build_app_router_with_config(ServerConfig::new(dir.path())).unwrap();
    let up = upload_dxf(&app, "r26_mtext_aec_18layouts.dxf", &dxf).await;
    assert_eq!(
        up.layouts.len(),
        19,
        "Model + 18 paper layouts must all be created"
    );

    let model_lay = &up.layouts[0].0;
    let scene = fetch_layout_xcf(&app, &up.doc_id, model_lay).await;
    let search = fetch_layout_search(&app, &up.doc_id, model_lay).await;
    let ox = scene.head.origin_f64[0];
    let oy = scene.head.origin_f64[1];

    // Verify SRH0 contains all searchable clauses.
    let srh_all: Vec<String> = search
        .search_runs
        .iter()
        .map(|r| run_text(&search, r).to_string())
        .collect();
    assert!(srh_all.iter().any(|s| s.contains("结构总说明")));
    assert!(srh_all.iter().any(|s| s.contains("暖通总说明")));
    assert!(srh_all.iter().any(|s| s.contains("AEC_ROW0")));
    assert!(srh_all.iter().any(|s| s.contains("AEC_ROW1")));

    // Verify AecMText baseline y=200 & exact line_gap step = 600 in TXT0.
    let mut aec_y0 = None;
    let mut aec_y1 = None;
    for t in &scene.texts {
        let s = std::str::from_utf8(
            &scene.strings[t.text_off as usize..(t.text_off + t.text_len) as usize],
        )
        .unwrap();
        let ay = oy + f64::from(t.anchor_rte[1]);
        if s.contains("AEC_ROW0") {
            aec_y0 = Some(ay);
        } else if s.contains("AEC_ROW1") {
            aec_y1 = Some(ay);
        }
    }
    let y0 = aec_y0.expect("AEC_ROW0 TXT0");
    let y1 = aec_y1.expect("AEC_ROW1 TXT0");
    assert!(
        (y0 - 200.0).abs() < 1.0,
        "AEC_ROW0 baseline expected 200.0, got {y0:.2}"
    );
    assert!(
        ((y0 - y1) - 600.0).abs() < 1.0,
        "AEC_ROW0 -> AEC_ROW1 step expected 600.0, got {:.2}",
        y0 - y1
    );

    // Verify 5-port PipeFitting emitted lines around (8000, 2000).
    let pf_lines = scene
        .lines
        .iter()
        .filter(|l| {
            let x0 = ox + f64::from(l.p0[0]);
            let y0 = oy + f64::from(l.p0[1]);
            (x0 - 8000.0).abs() <= 100.0 && (y0 - 2000.0).abs() <= 100.0
        })
        .count();
    assert!(
        pf_lines >= 12,
        "5-port PipeFitting (4 branches + 4 flanges + riser circle) must emit >= 12 LIN0 strokes near (8000,2000), got {pf_lines}"
    );
}

#[tokio::test]
async fn r27_ole2frame_wmfc_emf_aldus_wmf_24bit_dib_upload_and_v8_to_v9_upgrade() {
    use xcad_core::{
        LINE_FLAG_ACI7, LINE_FLAG_LITERAL_COLOR, TEXT_FLAG_ACI7, TEXT_FLAG_LITERAL_COLOR,
        TRI_FLAG_ACI7, TRI_FLAG_LITERAL_COLOR,
    };

    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 9) };

    fn build_cfb_v3_single(name: &str, payload: &[u8]) -> Vec<u8> {
        let sector_size = 512usize;
        let freese = 0xFFFF_FFFFu32;
        let eoc = 0xFFFF_FFFEu32;
        let fatsec = 0xFFFF_FFFDu32;
        let cutoff = 4096usize;
        let mut reg_sectors: Vec<[u8; 512]> = Vec::new();
        let mut fat: Vec<u32> = vec![fatsec, eoc];
        let (stream_start, mf_start, mf_cnt, root_start, root_size) = if payload.len() < cutoff {
            let n_mini = payload.len().div_ceil(64).max(1);
            let mut mini_data = vec![0u8; n_mini * 64];
            mini_data[..payload.len()].copy_from_slice(payload);
            let mut mf_bytes = Vec::with_capacity(n_mini * 4);
            for i in 0..n_mini {
                let nxt = if i + 1 < n_mini { (i + 1) as u32 } else { eoc };
                mf_bytes.extend_from_slice(&nxt.to_le_bytes());
            }
            let mf_s = (2 + reg_sectors.len()) as u32;
            let mut mf_sec = [0xFFu8; 512];
            mf_sec[..mf_bytes.len()].copy_from_slice(&mf_bytes);
            reg_sectors.push(mf_sec);
            fat.push(eoc);

            let ms_s = (2 + reg_sectors.len()) as u32;
            let n_ms = mini_data.len().div_ceil(sector_size);
            for i in 0..n_ms {
                let mut sec = [0u8; 512];
                let s = i * sector_size;
                let e = (s + sector_size).min(mini_data.len());
                sec[..e - s].copy_from_slice(&mini_data[s..e]);
                reg_sectors.push(sec);
                fat.push(if i + 1 < n_ms {
                    ms_s + i as u32 + 1
                } else {
                    eoc
                });
            }
            (0u32, mf_s, 1u32, ms_s, mini_data.len() as u32)
        } else {
            let st = (2 + reg_sectors.len()) as u32;
            let n_sec = payload.len().div_ceil(sector_size);
            for i in 0..n_sec {
                let mut sec = [0u8; 512];
                let s = i * sector_size;
                let e = (s + sector_size).min(payload.len());
                sec[..e - s].copy_from_slice(&payload[s..e]);
                reg_sectors.push(sec);
                fat.push(if i + 1 < n_sec {
                    st + i as u32 + 1
                } else {
                    eoc
                });
            }
            (st, eoc, 0u32, eoc, 0u32)
        };

        let mut hdr = [0u8; 512];
        hdr[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        hdr[0x18..0x1A].copy_from_slice(&0x003Eu16.to_le_bytes());
        hdr[0x1A..0x1C].copy_from_slice(&3u16.to_le_bytes());
        hdr[0x1C..0x1E].copy_from_slice(&0xFFFEu16.to_le_bytes());
        hdr[0x1E..0x20].copy_from_slice(&9u16.to_le_bytes());
        hdr[0x20..0x22].copy_from_slice(&6u16.to_le_bytes());
        hdr[0x2C..0x30].copy_from_slice(&1u32.to_le_bytes());
        hdr[0x30..0x34].copy_from_slice(&1u32.to_le_bytes());
        hdr[0x38..0x3C].copy_from_slice(&(cutoff as u32).to_le_bytes());
        hdr[0x3C..0x40].copy_from_slice(&mf_start.to_le_bytes());
        hdr[0x40..0x44].copy_from_slice(&mf_cnt.to_le_bytes());
        hdr[0x44..0x48].copy_from_slice(&eoc.to_le_bytes());
        hdr[0x4C..0x50].copy_from_slice(&0u32.to_le_bytes());
        for i in 1..109 {
            hdr[0x4C + i * 4..0x4C + (i + 1) * 4].copy_from_slice(&freese.to_le_bytes());
        }
        let mut fat_sec = [0xFFu8; 512];
        for (i, &v) in fat.iter().enumerate().take(128) {
            fat_sec[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        let mut dir_sec = [0u8; 512];
        let write_entry = |slot: &mut [u8], label: &str, kind: u8, start: u32, size: u32| {
            let mut u: Vec<u16> = label.encode_utf16().collect();
            u.push(0);
            for (i, cu) in u.iter().take(32).enumerate() {
                slot[i * 2..(i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
            }
            slot[0x40..0x42].copy_from_slice(&((u.len() * 2) as u16).to_le_bytes());
            slot[0x42] = kind;
            slot[0x43] = 1;
            slot[0x44..0x48].copy_from_slice(&freese.to_le_bytes());
            slot[0x48..0x4C].copy_from_slice(&freese.to_le_bytes());
            slot[0x4C..0x50].copy_from_slice(&freese.to_le_bytes());
            slot[0x74..0x78].copy_from_slice(&start.to_le_bytes());
            slot[0x78..0x7C].copy_from_slice(&size.to_le_bytes());
        };
        write_entry(&mut dir_sec[0..128], "Root Entry", 5, root_start, root_size);
        write_entry(
            &mut dir_sec[128..256],
            name,
            2,
            stream_start,
            payload.len() as u32,
        );

        let mut out = Vec::with_capacity((3 + reg_sectors.len()) * 512);
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&fat_sec);
        out.extend_from_slice(&dir_sec);
        for s in reg_sectors {
            out.extend_from_slice(&s);
        }
        out
    }

    fn wrap_ole_128b(corners: [[f64; 3]; 4], corner_off: usize, cfb: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[0..2].copy_from_slice(&0x5580u16.to_le_bytes());
        for (ci, pt) in corners.iter().enumerate() {
            let base = corner_off + ci * 24;
            for (axis, &v) in pt.iter().enumerate() {
                b[base + axis * 8..base + (axis + 1) * 8].copy_from_slice(&v.to_le_bytes());
            }
        }
        b.extend_from_slice(cfb);
        b
    }

    fn format_ole2frame_dxf(handle: &str, ul: [f64; 2], lr: [f64; 2], blob: &[u8]) -> String {
        let mut s = format!(
            "0\r\nOLE2FRAME\r\n5\r\n{handle}\r\n8\r\n0\r\n70\r\n2\r\n71\r\n2\r\n72\r\n1\r\n\
             10\r\n{}\r\n20\r\n{}\r\n30\r\n0.0\r\n11\r\n{}\r\n21\r\n{}\r\n31\r\n0.0\r\n90\r\n{}\r\n",
            ul[0],
            ul[1],
            lr[0],
            lr[1],
            blob.len()
        );
        for chunk in blob.chunks(127) {
            s.push_str("310\r\n");
            for &byte in chunk {
                use std::fmt::Write;
                let _ = write!(&mut s, "{byte:02X}");
            }
            s.push_str("\r\n");
        }
        s
    }

    // 1. Build EMF table (PATCOPY #DCE6F1 header + #000000 grid + UTF-16LE "OLE设备清单" / "R27_TABLE_OK")
    //    wrapped inside 2-chunk "WMFC" WMF container.
    let mut emf_recs: Vec<Vec<u8>> = Vec::new();
    let push_emf = |recs: &mut Vec<Vec<u8>>, rtype: u32, payload: &[u8]| {
        let padded = (8 + payload.len()).div_ceil(4) * 4;
        let mut r = vec![0u8; padded];
        r[0..4].copy_from_slice(&rtype.to_le_bytes());
        r[4..8].copy_from_slice(&(padded as u32).to_le_bytes());
        r[8..8 + payload.len()].copy_from_slice(payload);
        recs.push(r);
    };
    let mut b_pay = Vec::new();
    b_pay.extend_from_slice(&1u32.to_le_bytes());
    b_pay.extend_from_slice(&0u32.to_le_bytes());
    b_pay.extend_from_slice(&0x00F1_E6DCu32.to_le_bytes()); // #DCE6F1
    b_pay.extend_from_slice(&0u32.to_le_bytes());
    push_emf(&mut emf_recs, 39, &b_pay);
    push_emf(&mut emf_recs, 37, &1u32.to_le_bytes());
    let mut blt = vec![0u8; 92];
    blt[24..28].copy_from_slice(&400i32.to_le_bytes());
    blt[28..32].copy_from_slice(&50i32.to_le_bytes());
    blt[32..36].copy_from_slice(&0x00F0_0021u32.to_le_bytes()); // PATCOPY
    push_emf(&mut emf_recs, 76, &blt);
    let mut p_pay = Vec::new();
    p_pay.extend_from_slice(&2u32.to_le_bytes());
    p_pay.extend_from_slice(&0u32.to_le_bytes());
    p_pay.extend_from_slice(&1i32.to_le_bytes());
    p_pay.extend_from_slice(&0i32.to_le_bytes());
    p_pay.extend_from_slice(&0u32.to_le_bytes());
    push_emf(&mut emf_recs, 38, &p_pay);
    push_emf(&mut emf_recs, 37, &2u32.to_le_bytes());
    push_emf(&mut emf_recs, 37, &0x8000_0005u32.to_le_bytes());
    let mut rect_p = Vec::new();
    for v in [0i32, 0, 400, 200] {
        rect_p.extend_from_slice(&v.to_le_bytes());
    }
    push_emf(&mut emf_recs, 43, &rect_p);
    let mut f_pay = vec![0u8; 96];
    f_pay[0..4].copy_from_slice(&3u32.to_le_bytes());
    f_pay[4..8].copy_from_slice(&(-20i32).to_le_bytes());
    f_pay[20..24].copy_from_slice(&400i32.to_le_bytes());
    f_pay[27] = 134;
    for (i, cu) in "SimSun".encode_utf16().enumerate() {
        f_pay[32 + i * 2..32 + (i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
    }
    push_emf(&mut emf_recs, 82, &f_pay);
    push_emf(&mut emf_recs, 37, &3u32.to_le_bytes());
    push_emf(&mut emf_recs, 24, &0u32.to_le_bytes());
    for (x, y, txt) in [(20i32, 12i32, "OLE设备清单"), (20, 80, "R27_TABLE_OK")] {
        let u: Vec<u16> = txt.encode_utf16().collect();
        let mut tp = vec![0u8; 68 + u.len() * 2];
        tp[28..32].copy_from_slice(&x.to_le_bytes());
        tp[32..36].copy_from_slice(&y.to_le_bytes());
        tp[36..40].copy_from_slice(&(u.len() as u32).to_le_bytes());
        tp[40..44].copy_from_slice(&76u32.to_le_bytes());
        for (i, cu) in u.iter().enumerate() {
            tp[68 + i * 2..68 + (i + 1) * 2].copy_from_slice(&cu.to_le_bytes());
        }
        push_emf(&mut emf_recs, 84, &tp);
    }
    let mut eof_p = vec![0u8; 12];
    eof_p[8..12].copy_from_slice(&20u32.to_le_bytes());
    push_emf(&mut emf_recs, 14, &eof_p);
    let emf_body_len: usize = emf_recs.iter().map(Vec::len).sum();
    let mut emf_bytes = vec![0u8; 88];
    emf_bytes[0..4].copy_from_slice(&1u32.to_le_bytes());
    emf_bytes[4..8].copy_from_slice(&88u32.to_le_bytes());
    emf_bytes[16..20].copy_from_slice(&400i32.to_le_bytes());
    emf_bytes[20..24].copy_from_slice(&200i32.to_le_bytes());
    emf_bytes[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes());
    emf_bytes[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    emf_bytes[48..52].copy_from_slice(&((88 + emf_body_len) as u32).to_le_bytes());
    emf_bytes[52..56].copy_from_slice(&((1 + emf_recs.len()) as u32).to_le_bytes());
    emf_bytes[56..58].copy_from_slice(&8u16.to_le_bytes());
    for r in emf_recs {
        emf_bytes.extend_from_slice(&r);
    }
    // Wrap EMF across 3 [MS-WMF] 2.3.6.14 WMFC escape records (CurrentRecordSize at 32, TOTAL size at 40)
    let c1 = emf_bytes.len() / 3;
    let c2 = (emf_bytes.len() * 2) / 3;
    let wmfc_chunks = [&emf_bytes[..c1], &emf_bytes[c1..c2], &emf_bytes[c2..]];
    let mut wmfc_recs = Vec::new();
    let mut consumed = 0usize;
    for ch in wmfc_chunks {
        consumed += ch.len();
        let rem = emf_bytes.len().saturating_sub(consumed);
        let padded_len = ch.len() + (ch.len() & 1);
        let rb = 44 + padded_len;
        let mut r = vec![0u8; rb];
        r[0..4].copy_from_slice(&((rb / 2) as u32).to_le_bytes());
        r[4..6].copy_from_slice(&0x0626u16.to_le_bytes());
        r[6..8].copy_from_slice(&0x000Fu16.to_le_bytes());
        r[8..10].copy_from_slice(&((34 + ch.len()) as u16).to_le_bytes());
        r[10..14].copy_from_slice(&0x4346_4D57u32.to_le_bytes());
        r[14..18].copy_from_slice(&1u32.to_le_bytes());
        r[18..22].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        r[28..32].copy_from_slice(&(wmfc_chunks.len() as u32).to_le_bytes());
        r[32..36].copy_from_slice(&(ch.len() as u32).to_le_bytes()); // CurrentRecordSize
        r[36..40].copy_from_slice(&(rem as u32).to_le_bytes()); // RemainingBytes
        r[40..44].copy_from_slice(&(emf_bytes.len() as u32).to_le_bytes()); // EnhancedMetafileDataSize (TOTAL)
        r[44..44 + ch.len()].copy_from_slice(ch);
        wmfc_recs.push(r);
    }
    wmfc_recs.push(vec![3, 0, 0, 0, 0, 0]);
    let w_body: usize = wmfc_recs.iter().map(Vec::len).sum();
    let mut wmfc_wmf = Vec::with_capacity(18 + w_body);
    wmfc_wmf.extend_from_slice(&1u16.to_le_bytes());
    wmfc_wmf.extend_from_slice(&9u16.to_le_bytes());
    wmfc_wmf.extend_from_slice(&0x0300u16.to_le_bytes());
    wmfc_wmf.extend_from_slice(&(((18 + w_body) / 2) as u32).to_le_bytes());
    wmfc_wmf.extend_from_slice(&0u16.to_le_bytes());
    wmfc_wmf.extend_from_slice(&(((18 + w_body) / 2) as u32).to_le_bytes());
    wmfc_wmf.extend_from_slice(&0u16.to_le_bytes());
    for r in wmfc_recs {
        wmfc_wmf.extend_from_slice(&r);
    }
    let ole1_corners = [
        [0.0, 200.0, 0.0],
        [400.0, 200.0, 0.0],
        [400.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
    ];
    let ole1_blob = wrap_ole_128b(
        ole1_corners,
        0x02,
        &build_cfb_v3_single("CONTENTS", &wmfc_wmf),
    );

    // 2. Build headerless 24-bit orange DIB (32x24) inside CFB v3 with 0x10-aligned 128B header.
    let stride = (32usize * 3).div_ceil(4) * 4;
    let img_sz = stride * 24;
    let mut dib24 = Vec::with_capacity(40 + img_sz);
    dib24.extend_from_slice(&40u32.to_le_bytes());
    dib24.extend_from_slice(&32i32.to_le_bytes());
    dib24.extend_from_slice(&24i32.to_le_bytes());
    dib24.extend_from_slice(&1u16.to_le_bytes());
    dib24.extend_from_slice(&24u16.to_le_bytes());
    dib24.extend_from_slice(&0u32.to_le_bytes());
    dib24.extend_from_slice(&(img_sz as u32).to_le_bytes());
    dib24.extend_from_slice(&2835i32.to_le_bytes());
    dib24.extend_from_slice(&2835i32.to_le_bytes());
    dib24.extend_from_slice(&0u32.to_le_bytes());
    dib24.extend_from_slice(&0u32.to_le_bytes());
    for _ in 0..24 {
        let mut row = vec![0u8; stride];
        for x in 0..32 {
            row[x * 3] = 20; // B
            row[x * 3 + 1] = 120; // G
            row[x * 3 + 2] = 240; // R
        }
        dib24.extend_from_slice(&row);
    }
    let ole2_corners = [
        [450.0, 200.0, 0.0],
        [650.0, 200.0, 0.0],
        [650.0, 0.0, 0.0],
        [450.0, 0.0, 0.0],
    ];
    let ole2_blob = wrap_ole_128b(ole2_corners, 0x10, &build_cfb_v3_single("CONTENTS", &dib24));

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1024\r\n0\r\nENDSEC\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         {}\
         {}\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        format_ole2frame_dxf("2701", [0.0, 200.0], [400.0, 0.0], &ole1_blob),
        format_ole2frame_dxf("2702", [450.0, 200.0], [650.0, 0.0], &ole2_blob),
    );

    let dir = TempDir::new().unwrap();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    let assert_r27_scene = |scene: &XcfScene, search: &XcfScene, expected_hash: u64, tag: &str| {
        assert!(
            scene.tris.iter().any(|t| {
                t.rgba == [255, 255, 255, 255]
                    && (unpack_order_flags(t.order_and_flags) & TRI_FLAG_LITERAL_COLOR) != 0
                    && (unpack_order_flags(t.order_and_flags) & TRI_FLAG_ACI7) == 0
            }),
            "{tag}: white paper backing TRI0 must set Bit-7 LITERAL_COLOR and clear ACI7"
        );
        assert!(
            scene.tris.iter().any(|t| {
                t.rgba == [0xDC, 0xE6, 0xF1, 255]
                    && (unpack_order_flags(t.order_and_flags) & TRI_FLAG_LITERAL_COLOR) != 0
            }),
            "{tag}: PATCOPY header shading TRI0 must preserve exact #DCE6F1 literal color"
        );
        assert!(
            !scene.lines.is_empty()
                && scene.lines.iter().all(|l| {
                    let fl = unpack_order_flags(l.order_and_flags);
                    (fl & LINE_FLAG_LITERAL_COLOR) != 0 && (fl & LINE_FLAG_ACI7) == 0
                }),
            "{tag}: OLE gridlines must set LINE_FLAG_LITERAL_COLOR and never LINE_FLAG_ACI7"
        );
        assert!(
            !scene.texts.is_empty()
                && scene.texts.iter().all(|t| {
                    let fl = unpack_order_flags(t.order_and_flags);
                    (fl & TEXT_FLAG_LITERAL_COLOR) != 0 && (fl & TEXT_FLAG_ACI7) == 0
                }),
            "{tag}: OLE TXT0 runs must set TEXT_FLAG_LITERAL_COLOR and never TEXT_FLAG_ACI7"
        );
        let srh_texts: Vec<String> = search
            .search_runs
            .iter()
            .map(|r| run_text(search, r).to_string())
            .collect();
        assert!(
            srh_texts.iter().any(|s| s.contains("OLE设备清单")),
            "{tag}: SRH0 must contain CJK OLE text: {srh_texts:?}"
        );
        assert!(
            srh_texts.iter().any(|s| s.contains("R27_TABLE_OK")),
            "{tag}: SRH0 must contain ASCII OLE text: {srh_texts:?}"
        );
        assert_eq!(scene.images.len(), 1, "{tag}: expected 1 embedded DIB IMG0");
        assert_eq!(
            scene.images[0].asset_hash64, expected_hash,
            "{tag}: IMG0 asset_hash64 must match persisted VolumeKind::RASTER binding"
        );
    };

    // 1. Fresh HTTP upload path
    let up = upload_dxf(&app, "r27_ole2frame.dxf", &dxf).await;
    let detail_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{}", up.doc_id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(detail_resp.status(), StatusCode::OK);
    let detail_json: Value =
        serde_json::from_slice(&to_bytes(detail_resp.into_body(), 131_072).await.unwrap()).unwrap();
    assert_eq!(
        detail_json["missingImages"].as_array().map(Vec::len),
        Some(0),
        "R27 upload must have missingImages == []"
    );
    let bindings = detail_json["rasterBindings"]
        .as_object()
        .expect("rasterBindings map");
    assert_eq!(
        bindings.len(),
        1,
        "expected 1 auto-persisted OLE DIB binding"
    );
    let hash_hex = bindings
        .values()
        .next()
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    let hash_u64 = u64::from_str_radix(&hash_hex, 16).unwrap();

    // Fetch embedded BMP via authorized /images/:hash endpoint
    let img_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/{}/images/{hash_hex}", up.doc_id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(img_resp.status(), StatusCode::OK);
    let img_bytes = to_bytes(img_resp.into_body(), 262_144).await.unwrap();
    assert!(
        img_bytes.starts_with(b"BM"),
        "persisted embedded OLE DIB must serve valid BMP bytes"
    );

    let fresh_scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let fresh_search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;
    assert_r27_scene(&fresh_scene, &fresh_search, hash_u64, "R27 fresh upload");

    // 2. Stale v8 -> v9 background auto-upgrade path (with ZERO pre-bound raster refs!)
    seed_stale_v2_layout(
        dir.path(),
        "doc-r27-stale-v8",
        "rev-r27-stale-v8",
        "lay-r27-stale-v8",
        dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r27-stale-v8", 8)
            .unwrap();
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_version = None;
    let mut upgraded_hash = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r27-stale-v8", "lay-r27-stale-v8").await;
        let d_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r27-stale-v8")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let d_json: Value =
            serde_json::from_slice(&to_bytes(d_resp.into_body(), 131_072).await.unwrap()).unwrap();
        let ver = d_json["layouts"][0]["encoderVersion"].as_i64();
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.images.is_empty() {
            assert_eq!(
                d_json["missingImages"].as_array().map(Vec::len),
                Some(0),
                "R27 v8->v9 upgraded revision must have missingImages == []"
            );
            let h_hex = d_json["rasterBindings"]
                .as_object()
                .and_then(|m| m.values().next())
                .and_then(Value::as_str)
                .expect("R27 v8->v9 must bind embedded raster ref")
                .to_string();
            upgraded_hash = Some((h_hex.clone(), u64::from_str_radix(&h_hex, 16).unwrap()));
            upgraded_scene = Some(candidate);
            upgraded_version = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        upgraded_version,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R27 v8 cache must auto-upgrade to v9"
    );
    let (up_hex, up_hash) = upgraded_hash.expect("upgraded raster hash");
    let up_img_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/drawings/doc-r27-stale-v8/images/{up_hex}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        up_img_resp.status(),
        StatusCode::OK,
        "v8->v9 upgraded revision must serve auto-persisted OLE BMP via /images/:hash"
    );
    let upgraded_search = fetch_layout_search(&app, "doc-r27-stale-v8", "lay-r27-stale-v8").await;
    assert_r27_scene(
        &upgraded_scene.unwrap(),
        &upgraded_search,
        up_hash,
        "R27 v8->v9 auto-upgrade",
    );
}

fn format_std_proxy_dxf(
    handle_hex: &str,
    layer: &str,
    class_id: i32,
    custom: &xcad_dwg_sandbox::CadCustomEntity,
) -> String {
    let mut lines = vec![
        "0".to_string(),
        "ACAD_PROXY_ENTITY".to_string(),
        "5".to_string(),
        handle_hex.to_string(),
        "100".to_string(),
        "AcDbEntity".to_string(),
        "8".to_string(),
        layer.to_string(),
        "100".to_string(),
        "AcDbProxyEntity".to_string(),
        "90".to_string(),
        "498".to_string(),
        "91".to_string(),
        class_id.to_string(),
        "95".to_string(),
        custom.dwg_version_code.to_string(),
        "70".to_string(),
        custom.original_data_format.to_string(),
    ];
    if !custom.proxy_graphics.is_empty() {
        lines.push("92".to_string());
        lines.push(custom.proxy_graphics.len().to_string());
        for chunk in custom.proxy_graphics.chunks(120) {
            lines.push("310".to_string());
            let mut hex = String::with_capacity(chunk.len() * 2);
            for b in chunk {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{b:02X}");
            }
            lines.push(hex);
        }
    }
    lines.push("93".to_string());
    lines.push(custom.num_entity_bits.to_string());
    for chunk in custom.entity_bits.chunks(120) {
        lines.push("310".to_string());
        let mut hex = String::with_capacity(chunk.len() * 2);
        for b in chunk {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02X}");
        }
        lines.push(hex);
    }
    for &h in &custom.linked_handles {
        lines.push("330".to_string());
        lines.push(format!("{h:X}"));
    }
    lines.push("94".to_string());
    lines.push("0".to_string());
    lines.join("\r\n")
}

fn format_std_classes_dxf(kinds: &[xcad_dwg_sandbox::StandardAecClassKind]) -> String {
    let mut lines = vec![
        "0".to_string(),
        "SECTION".to_string(),
        "2".to_string(),
        "CLASSES".to_string(),
    ];
    for &kind in kinds {
        let wire = kind.canonical_std_dxf_name();
        lines.extend([
            "0".to_string(),
            "CLASS".to_string(),
            "1".to_string(),
            wire.to_string(),
            "2".to_string(),
            wire.to_string(),
            "3".to_string(),
            "XCAD_STD_TEST".to_string(),
            "90".to_string(),
            "0".to_string(),
            "91".to_string(),
            "1".to_string(),
            "280".to_string(),
            "0".to_string(),
            "281".to_string(),
            "1".to_string(),
        ]);
    }
    lines.extend(["0".to_string(), "ENDSEC".to_string()]);
    lines.join("\r\n")
}

#[tokio::test]
async fn r28_standard_aec_hybrid_proxy_gate_and_core_arch_dual_channel_zero_remainder() {
    use xcad_dwg_sandbox::{
        parse_dxf_bytes_with_options, AecExpandOptions, StandardAecBitWriter, StandardAecClassKind,
    };

    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 10) };

    // Build drawable 0x06 polyline proxy graphics (red fast-path) vs 0x13-only SelectionMarker shell.
    let mut drawable_pg = Vec::new();
    drawable_pg.extend_from_slice(&(8u32 + 60).to_le_bytes());
    drawable_pg.extend_from_slice(&1u32.to_le_bytes());
    drawable_pg.extend_from_slice(&60u32.to_le_bytes());
    drawable_pg.extend_from_slice(&6u32.to_le_bytes());
    drawable_pg.extend_from_slice(&2u32.to_le_bytes());
    for v in [1000.0_f64, 7000.0, 0.0, 2200.0, 7000.0, 0.0] {
        drawable_pg.extend_from_slice(&v.to_le_bytes());
    }
    let mut shell_pg = Vec::new();
    shell_pg.extend_from_slice(&20u32.to_le_bytes());
    shell_pg.extend_from_slice(&1u32.to_le_bytes());
    shell_pg.extend_from_slice(&12u32.to_le_bytes());
    shell_pg.extend_from_slice(&0x13u32.to_le_bytes());
    shell_pg.extend_from_slice(&1u32.to_le_bytes());

    let write_wall_payload = |x0: f64, x1: f64, y: f64, pg: Vec<u8>| {
        let mut w = StandardAecBitWriter::new(33, "ANSI_1252");
        w.write_entity_base(1, None, 100.0, 0.0);
        w.write_rc(3);
        w.write_bd(3000.0);
        w.write_rc(0);
        w.write_bd(0.0);
        w.write_id_array(&[]);
        w.write_id_array(&[]);
        w.write_id_array(&[]);
        w.write_sbl(0);
        w.write_t("CONCRETE");
        w.write_t("");
        w.write_rc(0);
        w.write_bl(0);
        w.write_rc(1);
        w.write_bd(120.0);
        w.write_bd(120.0);
        w.write_bd(0.0);
        w.write_bd(0.0);
        w.write_sbl(0);
        w.write_id_array(&[]);
        w.write_rc(0);
        w.write_3bd([x0, y, 0.0]);
        w.write_3bd([x1, y, 0.0]);
        w.write_bd(0.0);
        w.finish(StandardAecClassKind::Wall.canonical_std_dxf_name(), pg)
    };

    let fast_wall = write_wall_payload(1000.0, 2200.0, 7000.0, drawable_pg);
    let shell_wall = write_wall_payload(1000.0, 6000.0, 4000.0, shell_pg);

    // Hosted Opening clipping shell_wall (handle 0x2802)
    let mut w_op = StandardAecBitWriter::new(33, "ANSI_1252");
    w_op.write_entity_base(0, None, 100.0, 0.0);
    w_op.write_rc(0);
    w_op.write_bl(0);
    w_op.write_t("R28_DOOR_M1221");
    w_op.write_3bd([3500.0, 3600.0, 0.0]);
    w_op.write_h(0);
    w_op.write_bs(7);
    for d in [3.5, 0.0, 2100.0, 0.0, 240.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
        w_op.write_bd(d);
    }
    w_op.write_curve2d(false, &[]);
    for _ in 0..4 {
        w_op.write_h(0);
    }
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_rc(0);
    w_op.write_bl(0);
    w_op.write_h(0x2802);
    w_op.write_src(0);
    w_op.write_3bd([3500.0, 4000.0, 0.0]);
    w_op.write_bd(1200.0);
    w_op.write_bd(0.0);
    w_op.write_rc(0);
    w_op.write_h(0);
    w_op.write_h(0);
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_src(0);
    w_op.write_bd(0.0);
    let op_custom = w_op.finish(
        StandardAecClassKind::Opening.canonical_std_dxf_name(),
        Vec::new(),
    );

    // Zero-vertex Arrow shell -> EmptyBySpec (0 primitives!)
    let mut w_ar = StandardAecBitWriter::new(33, "ANSI_1252");
    w_ar.write_symb_base(100.0, 0);
    w_ar.write_rc(0);
    w_ar.write_t("");
    w_ar.write_3bd([0.0, 0.0, 0.0]);
    w_ar.write_t("");
    w_ar.write_3bd([0.0, 0.0, 0.0]);
    w_ar.write_bd(3.0);
    w_ar.write_curve2d(false, &[]);
    w_ar.write_rc(0);
    w_ar.write_rc(0);
    w_ar.write_bd(0.3);
    let arrow_empty = w_ar.finish(
        StandardAecClassKind::Arrow.canonical_std_dxf_name(),
        Vec::new(),
    );

    // Polymorphic Space with shoelace area
    let mut w_sp = StandardAecBitWriter::new(33, "ANSI_1252");
    w_sp.write_entity_base(2, Some(0), 100.0, 0.0);
    w_sp.write_rc(0);
    w_sp.write_3bd([8000.0, 2000.0, 0.0]);
    w_sp.write_t("S28");
    w_sp.write_t("R28_ROOM_OK");
    w_sp.write_curve2d(
        true,
        &[
            ([6000.0, 1000.0, 0.0], 0.0),
            ([10000.0, 1000.0, 0.0], 0.0),
            ([10000.0, 4000.0, 0.0], 0.0),
            ([6000.0, 4000.0, 0.0], 0.0),
        ],
    );
    w_sp.write_curve2d(false, &[]);
    w_sp.write_bl(0x02);
    w_sp.write_h(0);
    w_sp.write_bd(4.0);
    w_sp.write_bd(0.0);
    w_sp.write_bd(100.0);
    w_sp.write_id_array(&[]);
    w_sp.write_id_array(&[]);
    w_sp.write_src(0);
    w_sp.write_t("");
    w_sp.write_bs(0);
    w_sp.write_h(0);
    w_sp.write_bd(0.0);
    w_sp.write_bd(0.0);
    w_sp.write_rc(0);
    w_sp.write_t("");
    w_sp.write_bs(0);
    let space_custom = w_sp.finish(
        StandardAecClassKind::Space.canonical_std_dxf_name(),
        Vec::new(),
    );

    let classes = format_std_classes_dxf(&[
        StandardAecClassKind::Wall,
        StandardAecClassKind::Opening,
        StandardAecClassKind::Arrow,
        StandardAecClassKind::Space,
    ]);
    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1032\r\n0\r\nENDSEC\r\n\
         {classes}\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         {}\r\n{}\r\n{}\r\n{}\r\n{}\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        format_std_proxy_dxf("2801", "0", 500, &fast_wall),
        format_std_proxy_dxf("2802", "0", 500, &shell_wall),
        format_std_proxy_dxf("2803", "0", 501, &op_custom),
        format_std_proxy_dxf("2804", "0", 502, &arrow_empty),
        format_std_proxy_dxf("2805", "0", 503, &space_custom),
    );

    // 1. Verify hybrid vs force_parametric routing & exact 3-stream zero-remainder on DXF channel.
    let (_doc_h, tel_h) = parse_dxf_bytes_with_options(
        dxf.as_bytes(),
        &AecExpandOptions {
            force_parametric: false,
        },
    )
    .expect("R28 hybrid DXF parse");
    assert_eq!(
        tel_h.proxy_fastpath, 1,
        "drawable 0x06 Wall must take proxy fast-path"
    );
    assert_eq!(
        tel_h.native_parametric, 3,
        "0x13 shell Wall + Opening + Space must decode natively"
    );
    assert_eq!(
        tel_h.empty_by_spec, 1,
        "0-vertex Arrow must report EmptyBySpec"
    );
    assert_eq!(tel_h.std_decoded, 4);
    assert_eq!(
        tel_h.std_zero_rem, 4,
        "all decoded R28 entities must hit 0 bit remainder"
    );

    let (_doc_fp, tel_fp) = parse_dxf_bytes_with_options(
        dxf.as_bytes(),
        &AecExpandOptions {
            force_parametric: true,
        },
    )
    .expect("R28 force_parametric DXF parse");
    assert_eq!(tel_fp.proxy_fastpath, 0);
    assert_eq!(tel_fp.std_decoded, 5);
    assert_eq!(
        tel_fp.std_zero_rem, 5,
        "force_parametric must hit 5/5 0 bit remainder"
    );

    // 2. Full xcad-server HTTP upload -> XCF1 + SRH0 verification.
    let dir = TempDir::new().unwrap();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);
    let up = upload_dxf(&app, "r28_standard_arch.dxf", &dxf).await;
    let scene = fetch_layout_xcf(&app, &up.doc_id, &up.layouts[0].0).await;
    let search = fetch_layout_search(&app, &up.doc_id, &up.layouts[0].0).await;

    assert!(
        scene.lines.len() >= 10,
        "R28 must emit wall/door/proxy lines"
    );
    assert!(
        !scene.tris.is_empty(),
        "R28 concrete wall must emit solid fill TRI0"
    );
    let texts: Vec<String> = search
        .search_runs
        .iter()
        .map(|r| run_text(&search, r).to_string())
        .collect();
    assert!(
        texts.iter().any(|s| s.contains("R28_DOOR_M1221")),
        "R28 SRH0 must index Opening label: {texts:?}"
    );
    assert!(
        texts.iter().any(|s| s.contains("R28_ROOM_OK")),
        "R28 SRH0 must index Space label: {texts:?}"
    );
    assert!(
        texts.iter().any(|s| s.contains("12.00m²")),
        "R28 SRH0 must index Space shoelace area: {texts:?}"
    );
}

#[tokio::test]
async fn r29_standard_aec_core_mep_crossings_and_v9_to_v10_auto_upgrade() {
    use xcad_dwg_sandbox::{
        parse_dxf_bytes_with_options, AecExpandOptions, StandardAecBitWriter, StandardAecClassKind,
    };

    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 10) };

    // 1. Upper horizontal PlumbingPipe (z=1000) crossing lower horizontal PlumbingPipe (z=0) -> rstar break!
    let build_wt_pipe = |p1: [f64; 3], p2: [f64; 3], double_line: i8| {
        let mut w = StandardAecBitWriter::new(33, "ANSI_1252");
        w.write_pipe_base(0, 100.0, [0.0, 0.0, 1.0]);
        w.write_rc(0);
        w.write_t("J");
        w.write_t("DN100");
        w.write_bd(150.0);
        w.write_bl(0);
        w.write_bd(160.0);
        w.write_h(0);
        w.write_src(double_line);
        w.write_src(0);
        w.write_t("");
        w.write_bd(0.0);
        w.write_h(0);
        w.write_b(false);
        w.write_3bd(p1);
        w.write_3bd(p2);
        w.write_bd(0.0);
        w.write_bd(0.0);
        w.write_bd(0.0);
        w.write_bl(0);
        w.finish(
            StandardAecClassKind::PlumbingPipe.canonical_std_dxf_name(),
            Vec::new(),
        )
    };
    let pipe_upper = build_wt_pipe([2000.0, 0.0, 1000.0], [2000.0, 4000.0, 1000.0], 1);
    let pipe_lower = build_wt_pipe([0.0, 2000.0, 0.0], [4000.0, 2000.0, 0.0], 1);

    // 2. HvacPipeFitting imp=8 VRF refrigerant branch triangle
    let mut w_vrf = StandardAecBitWriter::new(33, "ANSI_1252");
    w_vrf.write_pipe_node_base(8, 100.0, [6000.0, 2000.0, 0.0]);
    w_vrf.write_rc(0);
    w_vrf.write_t("VRF");
    w_vrf.write_b(false);
    w_vrf.write_b(false);
    w_vrf.write_bd(0.0);
    w_vrf.write_t("");
    w_vrf.write_b(false);
    w_vrf.write_bd(0.0);
    for _ in 0..4 {
        w_vrf.write_rc(0);
        w_vrf.write_h(0);
        w_vrf.write_bd(0.0);
        w_vrf.write_bd(0.0);
    }
    w_vrf.write_bl(1);
    w_vrf.write_rc(0);
    w_vrf.write_bl(0);
    w_vrf.write_bd(150.0);
    w_vrf.write_bd(150.0);
    w_vrf.write_3bd([6000.0, 2000.0, 0.0]);
    w_vrf.write_3bd([1.0, 0.0, 0.0]);
    w_vrf.write_3bd([0.0, 0.0, 1.0]);
    w_vrf.write_bl(0);
    w_vrf.write_rc(0);
    w_vrf.write_b(false);
    w_vrf.write_bd(600.0);
    w_vrf.write_bd(250.0);
    w_vrf.write_bl(0);
    w_vrf.write_b(false);
    w_vrf.write_bl(0);
    w_vrf.write_bd(0.0);
    let vrf_custom = w_vrf.finish(
        StandardAecClassKind::HvacPipeFitting.canonical_std_dxf_name(),
        Vec::new(),
    );

    // 3. HvacLabel imp=0 duct callout
    let mut w_hl = StandardAecBitWriter::new(33, "ANSI_1252");
    w_hl.write_entity_base(2, Some(0), 100.0, 0.0);
    w_hl.write_rc(0);
    w_hl.write_bl(1);
    w_hl.write_rc(0);
    w_hl.write_t("R29_SA_800x500");
    w_hl.write_t("");
    w_hl.write_t("");
    w_hl.write_t("");
    w_hl.write_bl(0);
    w_hl.write_bl(0);
    w_hl.write_b(false);
    w_hl.write_t("");
    w_hl.write_bl(0);
    w_hl.write_bd(4.0);
    w_hl.write_h(0);
    for _ in 0..4 {
        w_hl.write_bd(0.0);
    }
    for _ in 0..3 {
        w_hl.write_h(0);
    }
    w_hl.write_bd(0.8);
    w_hl.write_b(false);
    w_hl.write_h(0);
    w_hl.write_3bd([2600.0, 3200.0, 0.0]);
    w_hl.write_3bd([2000.0, 2000.0, 0.0]);
    w_hl.write_3bd([2300.0, 2800.0, 0.0]);
    w_hl.write_bd(0.0);
    w_hl.write_bl(0);
    w_hl.write_bl(0);
    w_hl.write_bl(0);
    w_hl.write_bd(0.0);
    w_hl.write_b(false);
    let hl_custom = w_hl.finish(
        StandardAecClassKind::HvacLabel.canonical_std_dxf_name(),
        Vec::new(),
    );

    let classes = format_std_classes_dxf(&[
        StandardAecClassKind::PlumbingPipe,
        StandardAecClassKind::HvacPipeFitting,
        StandardAecClassKind::HvacLabel,
    ]);
    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1032\r\n0\r\nENDSEC\r\n\
         {classes}\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         {}\r\n{}\r\n{}\r\n{}\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        format_std_proxy_dxf("2901", "0", 500, &pipe_upper),
        format_std_proxy_dxf("2902", "0", 500, &pipe_lower),
        format_std_proxy_dxf("2903", "0", 501, &vrf_custom),
        format_std_proxy_dxf("2904", "0", 502, &hl_custom),
    );

    // 1. Verify 4/4 zero-remainder + rstar MEP crossing registered HIDDEN linetype!
    let (doc_mep, tel_mep) =
        parse_dxf_bytes_with_options(dxf.as_bytes(), &AecExpandOptions::default())
            .expect("R29 DXF parse");
    assert_eq!(tel_mep.std_decoded, 4);
    assert_eq!(tel_mep.std_zero_rem, 4);
    assert!(
        doc_mep
            .linetypes
            .iter()
            .any(|lt| lt.name.eq_ignore_ascii_case("HIDDEN")),
        "R29 crossing PlumbingPipes at |dZ|=1000 must auto-register HIDDEN linetype"
    );

    // 2. Verify stale v9 -> v10 auto-upgrade path on xcad-server!
    let dir = TempDir::new().unwrap();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    seed_stale_v2_layout(
        dir.path(),
        "doc-r29-stale-v9",
        "rev-r29-stale-v9",
        "lay-r29-stale-v9",
        dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r29-stale-v9", 9)
            .unwrap();
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_ver = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r29-stale-v9", "lay-r29-stale-v9").await;
        let d_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r29-stale-v9")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let d_json: Value =
            serde_json::from_slice(&to_bytes(d_resp.into_body(), 131_072).await.unwrap()).unwrap();
        let ver = d_json["layouts"][0]["encoderVersion"].as_i64();
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.lines.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_ver = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        upgraded_ver,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R29 stale v9 cache must auto-upgrade to v10"
    );
    let scene = upgraded_scene.unwrap();
    assert!(
        scene.lines.len() >= 15,
        "R29 must emit crossing pipe segments, VRF triangle/stubs, and callout leader"
    );
    let search = fetch_layout_search(&app, "doc-r29-stale-v9", "lay-r29-stale-v9").await;
    let texts: Vec<String> = search
        .search_runs
        .iter()
        .map(|r| run_text(&search, r).to_string())
        .collect();
    assert!(
        texts.iter().any(|s| s.contains("R29_SA_800x500")),
        "R29 SRH0 must index HvacLabel duct callout: {texts:?}"
    );
}

#[tokio::test]
async fn r30_standard_aec_full_54_g1_g2_g3_zero_extents_pollution_and_v10_to_v11_upgrade() {
    use xcad_dwg_sandbox::{
        parse_dxf_bytes_with_options, AecExpandOptions, StandardAecBitWriter, StandardAecClassKind,
    };

    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 11) };

    let mut shell_pg = Vec::new();
    shell_pg.extend_from_slice(&20u32.to_le_bytes());
    shell_pg.extend_from_slice(&1u32.to_le_bytes());
    shell_pg.extend_from_slice(&12u32.to_le_bytes());
    shell_pg.extend_from_slice(&0x13u32.to_le_bytes());
    shell_pg.extend_from_slice(&1u32.to_le_bytes());

    // G1 Arch: RectStair ("上R30"/"下R30"), DrawingIndex ("R30_IDX")
    let mut w_rs = StandardAecBitWriter::new(33, "ANSI_1252");
    w_rs.write_entity_base(0, None, 100.0, 0.0);
    w_rs.write_rc(0);
    w_rs.write_bl(0x400);
    w_rs.write_rc(1);
    for d in [0.0, 300.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
        w_rs.write_bd(d);
    }
    w_rs.write_sbs(0);
    w_rs.write_bd(0.0);
    w_rs.write_bd(0.0);
    w_rs.write_3bd([1000.0, 5800.0, 0.0]);
    w_rs.write_bd(3.5);
    w_rs.write_bd(0.0);
    w_rs.write_bd(0.0);
    w_rs.write_bs(1);
    for _ in 0..6 {
        w_rs.write_h(0);
    }
    w_rs.write_t("上R30");
    w_rs.write_t("下R30");
    w_rs.write_rc(1);
    w_rs.write_bd(1200.0);
    w_rs.write_bd(1200.0);
    w_rs.write_bs(8);
    w_rs.write_bs(8);
    w_rs.write_bd(2600.0);
    w_rs.write_rc(0);
    w_rs.write_rc(0);
    for _ in 0..6 {
        w_rs.write_bd(0.0);
    }
    let rect_stair = w_rs.finish(
        StandardAecClassKind::RectStair.canonical_std_dxf_name(),
        shell_pg.clone(),
    );

    let mut w_di = StandardAecBitWriter::new(33, "ANSI_1252");
    w_di.write_symb_base(100.0, 0);
    w_di.write_rc(0);
    w_di.write_3bd([5400.0, 8200.0, 0.0]);
    w_di.write_bd(5.0);
    w_di.write_bd(0.0);
    w_di.write_t("J-01");
    w_di.write_t("R30_IDX");
    w_di.write_rc(0);
    w_di.write_b(false);
    w_di.write_t("");
    w_di.write_bd(0.0);
    w_di.write_bd(0.0);
    w_di.write_h(0);
    w_di.write_rc(0);
    let draw_idx = w_di.finish(
        StandardAecClassKind::DrawingIndex.canonical_std_dxf_name(),
        shell_pg.clone(),
    );

    // G1 MEP: HvacDuctValve ("FD-R30")
    let mut w_dv = StandardAecBitWriter::new(33, "ANSI_1252");
    w_dv.write_pipe_node_base(0, 100.0, [13200.0, 8000.0, 0.0]);
    w_dv.write_rc(2);
    w_dv.write_bd(900.0);
    w_dv.write_bd(700.0);
    w_dv.write_bd(500.0);
    w_dv.write_t("FD");
    w_dv.write_bd(0.0);
    for _ in 0..5 {
        w_dv.write_h(0);
    }
    w_dv.write_bl(0);
    w_dv.write_t("SA");
    w_dv.write_b(true);
    w_dv.write_b(false);
    w_dv.write_t("FD-R30");
    w_dv.write_3bd([0.0, 650.0, 0.0]);
    let duct_valve = w_dv.finish(
        StandardAecClassKind::HvacDuctValve.canonical_std_dxf_name(),
        shell_pg.clone(),
    );

    // G2 Arch: CircleWall clipped by hosted Opening
    let mut w_cw = StandardAecBitWriter::new(33, "ANSI_1252");
    w_cw.write_entity_base(1, None, 100.0, 0.0);
    w_cw.write_rc(3);
    w_cw.write_bd(3000.0);
    w_cw.write_rc(0);
    w_cw.write_bd(0.0);
    w_cw.write_id_array(&[]);
    w_cw.write_id_array(&[]);
    w_cw.write_id_array(&[]);
    w_cw.write_sbl(0);
    w_cw.write_t("");
    w_cw.write_t("");
    w_cw.write_rc(0);
    w_cw.write_bl(0);
    w_cw.write_rc(0);
    w_cw.write_bd(180.0);
    w_cw.write_bd(180.0);
    w_cw.write_bd(0.0);
    w_cw.write_bd(0.0);
    w_cw.write_sbl(0);
    w_cw.write_id_array(&[]);
    w_cw.write_rc(0);
    w_cw.write_3bd([3200.0, 2800.0, 0.0]);
    w_cw.write_bd(1600.0);
    let circle_wall = w_cw.finish(
        StandardAecClassKind::CircleWall.canonical_std_dxf_name(),
        shell_pg.clone(),
    );

    let mut w_op = StandardAecBitWriter::new(33, "ANSI_1252");
    w_op.write_entity_base(0, None, 100.0, 0.0);
    w_op.write_rc(0);
    w_op.write_bl(0);
    w_op.write_t("");
    w_op.write_3bd([3200.0, 4400.0, 0.0]);
    w_op.write_h(0);
    w_op.write_bs(7);
    for d in [3.5, 0.0, 2100.0, 0.0, 360.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
        w_op.write_bd(d);
    }
    w_op.write_curve2d(false, &[]);
    for _ in 0..4 {
        w_op.write_h(0);
    }
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_rc(0);
    w_op.write_bl(0);
    w_op.write_h(0x3020);
    w_op.write_src(0);
    w_op.write_3bd([3200.0, 4400.0, 0.0]);
    w_op.write_bd(900.0);
    w_op.write_bd(0.0);
    w_op.write_rc(0);
    w_op.write_h(0);
    w_op.write_h(0);
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_bd(0.0);
    w_op.write_src(0);
    w_op.write_bd(0.0);
    let circle_op = w_op.finish(
        StandardAecClassKind::Opening.canonical_std_dxf_name(),
        shell_pg.clone(),
    );

    // G3 Shell: FloorDef at [1e7, 1e7, 0] -> MUST emit 0 primitives and 0 extents pollution!
    let mut w_fd = StandardAecBitWriter::new(33, "ANSI_1252");
    w_fd.write_entity_base(0, None, 100.0, 0.0);
    w_fd.write_rc(0);
    w_fd.write_t("F1_FAR");
    w_fd.write_bd(0.0);
    w_fd.write_3bd([1.0e7, 1.0e7, 0.0]);
    w_fd.write_bd(3600.0);
    w_fd.write_h(0);
    w_fd.write_bd(120.0);
    w_fd.write_bl(0);
    w_fd.write_b(true);
    w_fd.write_3bd([1.0e7, 1.0e7, 0.0]);
    w_fd.write_3bd([1.001e7, 1.001e7, 0.0]);
    let far_floor_def = w_fd.finish(
        StandardAecClassKind::FloorDef.canonical_std_dxf_name(),
        shell_pg.clone(),
    );

    // Unknown unregistered class with 0x13-only shell at [-1e7, -1e7, 0] -> 0 fake boxes!
    let mut w_unk = StandardAecBitWriter::new(33, "ANSI_1252");
    w_unk.write_entity_base(0, None, 100.0, 0.0);
    w_unk.write_3bd([-1.0e7, -1.0e7, 0.0]);
    let unknown_far = w_unk.finish("CUSTOM_UNKNOWN_R30_SHELL", shell_pg);

    let mut classes = format_std_classes_dxf(&[
        StandardAecClassKind::RectStair,
        StandardAecClassKind::DrawingIndex,
        StandardAecClassKind::HvacDuctValve,
        StandardAecClassKind::CircleWall,
        StandardAecClassKind::Opening,
        StandardAecClassKind::FloorDef,
    ]);
    // Insert the extra unregistered class right before ENDSEC (class_id 506).
    classes = classes.replace(
        "0\r\nENDSEC",
        "0\r\nCLASS\r\n1\r\nCUSTOM_UNKNOWN_R30_SHELL\r\n2\r\nCUSTOM_UNKNOWN_R30_SHELL\r\n3\r\nXCAD_TEST\r\n90\r\n0\r\n91\r\n1\r\n280\r\n0\r\n281\r\n1\r\n0\r\nENDSEC",
    );

    let dxf = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$ACADVER\r\n1\r\nAC1032\r\n0\r\nENDSEC\r\n\
         {classes}\r\n\
         0\r\nSECTION\r\n2\r\nENTITIES\r\n\
         {}\r\n{}\r\n{}\r\n{}\r\n{}\r\n{}\r\n{}\r\n\
         0\r\nENDSEC\r\n0\r\nEOF\r\n",
        format_std_proxy_dxf("3001", "0", 500, &rect_stair),
        format_std_proxy_dxf("3002", "0", 501, &draw_idx),
        format_std_proxy_dxf("3003", "0", 502, &duct_valve),
        format_std_proxy_dxf("3020", "0", 503, &circle_wall),
        format_std_proxy_dxf("3021", "0", 504, &circle_op),
        format_std_proxy_dxf("3022", "0", 505, &far_floor_def),
        format_std_proxy_dxf("3023", "0", 506, &unknown_far),
    );

    // 1. Verify 6/6 registered entities hit 0-bit remainder, FloorDef reports EmptyBySpec,
    //    and unknown no-proxy reports empty_no_proxy!
    let (_doc, tel) = parse_dxf_bytes_with_options(dxf.as_bytes(), &AecExpandOptions::default())
        .expect("R30 DXF parse");
    assert_eq!(tel.std_decoded, 6);
    assert_eq!(tel.std_zero_rem, 6);
    assert_eq!(tel.empty_by_spec, 1);
    assert_eq!(tel.empty_no_proxy, 1);

    // 2. Verify stale v10 -> v11 auto-upgrade + tight WCS extents (< 25000, zero ±1e7 pollution!)
    let dir = TempDir::new().unwrap();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    seed_stale_v2_layout(
        dir.path(),
        "doc-r30-stale-v10",
        "rev-r30-stale-v10",
        "lay-r30-stale-v10",
        dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r30-stale-v10", 10)
            .unwrap();
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_ver = None;
    while Instant::now() < deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r30-stale-v10", "lay-r30-stale-v10").await;
        let d_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r30-stale-v10")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let d_json: Value =
            serde_json::from_slice(&to_bytes(d_resp.into_body(), 131_072).await.unwrap()).unwrap();
        let ver = d_json["layouts"][0]["encoderVersion"].as_i64();
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.lines.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_ver = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        upgraded_ver,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "R30 stale v10 cache must auto-upgrade to v11"
    );
    let scene = upgraded_scene.unwrap();
    let ext = scene.head.wcs_extents;
    let span_x = (ext[2] - ext[0]).abs();
    let span_y = (ext[3] - ext[1]).abs();
    assert!(
        ext.iter().all(|v| v.is_finite()) && span_x < 25_000.0 && span_y < 25_000.0,
        "R30 WCS extents must exclude FloorDef (±1e7) and unknown no-proxy shells, got {ext:?}"
    );
    let search = fetch_layout_search(&app, "doc-r30-stale-v10", "lay-r30-stale-v10").await;
    let texts: Vec<String> = search
        .search_runs
        .iter()
        .map(|r| run_text(&search, r).to_string())
        .collect();
    for needle in ["R30_IDX", "FD-R30", "上R30"] {
        assert!(
            texts.iter().any(|s| s.contains(needle)),
            "R30 SRH0 must index {needle}: {texts:?}"
        );
    }
}

#[tokio::test]
async fn v3_openapi_layouts_bbox_conversions_v12_and_stale_v11_auto_upgrade() {
    let v3_dxf = "\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n70\r\n1\r\n\
0\r\nSTYLE\r\n2\r\nXCAD_FIXED_35\r\n70\r\n0\r\n40\r\n0.0035\r\n41\r\n1.0\r\n50\r\n0.0\r\n71\r\n0\r\n42\r\n0.0035\r\n3\r\ntxt.shx\r\n4\r\n\r\n\
0\r\nENDTAB\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nBLOCKS\r\n\
0\r\nBLOCK\r\n8\r\n0\r\n2\r\nZERO_H_BLK\r\n70\r\n0\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n\
0\r\nTEXT\r\n8\r\n0\r\n7\r\nXCAD_FIXED_35\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n40\r\n0.0\r\n1\r\nV3-SRV\r\n\
0\r\nENDBLK\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nINSERT\r\n8\r\n0\r\n2\r\nZERO_H_BLK\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n41\r\n100000.0\r\n42\r\n100000.0\r\n43\r\n100000.0\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let dir = TempDir::new().unwrap();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    // 1. Upload V3 DXF and verify GET /openapi/v1/drawings/{doc_id}/layouts bboxWcs height in [300, 500].
    let uploaded = upload_dxf(&app, "v3_scale_invariant.dxf", v3_dxf).await;
    let lay_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/openapi/v1/drawings/{}/layouts", uploaded.doc_id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lay_resp.status(), StatusCode::OK);
    let lay_json: Value =
        serde_json::from_slice(&to_bytes(lay_resp.into_body(), 131_072).await.unwrap()).unwrap();
    let bbox = lay_json["layouts"][0]["bboxWcs"]
        .as_array()
        .expect("bboxWcs must be present for ready layout");
    assert_eq!(bbox.len(), 4);
    let bbox_h = (bbox[3].as_f64().unwrap() - bbox[1].as_f64().unwrap()).abs();
    assert!(
        (300.0..=500.0).contains(&bbox_h),
        "OpenAPI V3 bboxWcs height must be in [300, 500] (never 250,000), got {bbox_h:.2} bbox={bbox:?}"
    );

    // 2. Submit V3 DXF to POST /openapi/v1/conversions and verify artifact encoder_version == 12.
    let boundary = "xcad-v3-conv-boundary";
    let body = build_multipart_body(boundary, "file", "v3_conv.dxf", v3_dxf.as_bytes());
    let conv_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conv_resp.status(), StatusCode::ACCEPTED);
    let conv_json: Value =
        serde_json::from_slice(&to_bytes(conv_resp.into_body(), 131_072).await.unwrap()).unwrap();
    let job_id = conv_json["jobId"].as_str().expect("jobId must be present");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut succeeded_job = None;
    while Instant::now() < deadline {
        let poll_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{job_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(poll_resp.status(), StatusCode::OK);
        let poll_json: Value =
            serde_json::from_slice(&to_bytes(poll_resp.into_body(), 131_072).await.unwrap())
                .unwrap();
        if poll_json["status"].as_str() == Some("succeeded") {
            succeeded_job = Some(poll_json);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let job = succeeded_job.expect("V3 conversion job must succeed");
    let artifacts = job["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    const { assert!(CURRENT_XCF_ENCODER_VERSION >= 12) };
    assert_eq!(
        artifacts[0]["encoderVersion"].as_i64(),
        Some(CURRENT_XCF_ENCODER_VERSION),
        "standalone conversion artifact must report encoderVersion == CURRENT_XCF_ENCODER_VERSION"
    );
    let xcf_url = artifacts[0]["xcfUrl"].as_str().unwrap();
    let dl_resp = app
        .clone()
        .oneshot(Request::builder().uri(xcf_url).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    let xcf_bytes = to_bytes(dl_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let (_hdr, conv_scene, _, _) = XcfScene::decode_with_extras(&xcf_bytes).unwrap();
    assert_eq!(
        conv_scene.head.encoder_version(),
        CURRENT_XCF_ENCODER_VERSION as u16,
        "standalone .xcf HEAD encoder_version must match CURRENT_XCF_ENCODER_VERSION"
    );
    let conv_h = (conv_scene.head.wcs_extents[3] - conv_scene.head.wcs_extents[1]).abs();
    assert!(
        (300.0..=500.0).contains(&conv_h),
        "conversion .xcf wcs_extents height must be in [300, 500], got {conv_h:.2}"
    );

    // 3. Stale v11 -> CURRENT_XCF_ENCODER_VERSION request-driven auto-upgrade verification.
    seed_stale_v2_layout(
        dir.path(),
        "doc-v3-stale-v11",
        "rev-v3-stale-v11",
        "lay-v3-stale-v11",
        v3_dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-v3-stale-v11", 11)
            .unwrap();
    }

    let up_deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_ver = None;
    while Instant::now() < up_deadline {
        let candidate = fetch_layout_xcf(&app, "doc-v3-stale-v11", "lay-v3-stale-v11").await;
        let d_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-v3-stale-v11")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let d_json: Value =
            serde_json::from_slice(&to_bytes(d_resp.into_body(), 131_072).await.unwrap()).unwrap();
        let ver = d_json["layouts"][0]["encoderVersion"].as_i64();
        if ver == Some(CURRENT_XCF_ENCODER_VERSION) && !candidate.lines.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_ver = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        upgraded_ver,
        Some(CURRENT_XCF_ENCODER_VERSION),
        "stale v11 cache must auto-upgrade to CURRENT_XCF_ENCODER_VERSION on request"
    );
    let up_scene = upgraded_scene.unwrap();
    let up_h = (up_scene.head.wcs_extents[3] - up_scene.head.wcs_extents[1]).abs();
    assert!(
        (300.0..=500.0).contains(&up_h),
        "upgraded scene height must be in [300, 500], got {up_h:.2}"
    );
}

#[tokio::test]
async fn r32_proxy_truetype_metrics_encoder_v13_and_stale_v12_auto_upgrade() {
    assert_eq!(
        CURRENT_XCF_ENCODER_VERSION, 13,
        "R32 requires CURRENT_XCF_ENCODER_VERSION == 13"
    );
    assert_eq!(
        xcad_vectorizer::STANDALONE_DEFAULT_ENCODER_VERSION,
        13,
        "R32 requires STANDALONE_DEFAULT_ENCODER_VERSION == 13"
    );

    let dxf = "\
0\r\nSECTION\r\n2\r\nTABLES\r\n\
0\r\nTABLE\r\n2\r\nSTYLE\r\n70\r\n1\r\n\
0\r\nSTYLE\r\n2\r\nMSYHL_STYLE\r\n70\r\n0\r\n40\r\n0.0\r\n41\r\n0.6\r\n50\r\n0.0\r\n71\r\n0\r\n42\r\n100.0\r\n3\r\nmsyhl\r\n4\r\n\r\n\
0\r\nENDTAB\r\n0\r\nENDSEC\r\n\
0\r\nSECTION\r\n2\r\nENTITIES\r\n\
0\r\nTEXT\r\n8\r\n0\r\n7\r\nMSYHL_STYLE\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n40\r\n100.0\r\n41\r\n0.6\r\n1\r\n6F(\u{9152}\u{5E97}A)\r\n\
0\r\nENDSEC\r\n0\r\nEOF\r\n";

    let dir = TempDir::new().unwrap();
    let state = AppState::from_config(
        ServerConfig::new(dir.path()),
        Arc::new(SandboxVectorizerConverter::default()),
    )
    .unwrap();
    let app = build_app_router_with_state(state);

    // 1. Standalone conversion .xcf must stamp HEAD.encoder_version() == 13 and route TXT0 with
    //    "Microsoft YaHei Light".
    let boundary = "xcad-r32-conv-boundary";
    let body = build_multipart_body(boundary, "file", "r32_msyhl.dxf", dxf.as_bytes());
    let conv_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/openapi/v1/conversions")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conv_resp.status(), StatusCode::ACCEPTED);
    let conv_json: Value =
        serde_json::from_slice(&to_bytes(conv_resp.into_body(), 131_072).await.unwrap()).unwrap();
    let job_id = conv_json["jobId"].as_str().expect("jobId must be present");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut succeeded_job = None;
    while Instant::now() < deadline {
        let poll_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/openapi/v1/conversions/{job_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(poll_resp.status(), StatusCode::OK);
        let poll_json: Value =
            serde_json::from_slice(&to_bytes(poll_resp.into_body(), 131_072).await.unwrap())
                .unwrap();
        if poll_json["status"].as_str() == Some("succeeded") {
            succeeded_job = Some(poll_json);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let job = succeeded_job.expect("R32 conversion job must succeed");
    let artifacts = job["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["encoderVersion"].as_i64(), Some(13));
    let xcf_url = artifacts[0]["xcfUrl"].as_str().unwrap();
    let dl_resp = app
        .clone()
        .oneshot(Request::builder().uri(xcf_url).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    let xcf_bytes = to_bytes(dl_resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let (_hdr, conv_scene, _, _) = XcfScene::decode_with_extras(&xcf_bytes).unwrap();
    assert_eq!(
        conv_scene.head.encoder_version(),
        13,
        "R32 standalone .xcf HEAD.encoder_version() must be 13"
    );
    assert_eq!(conv_scene.lines.len(), 0);
    assert_eq!(conv_scene.texts.len(), 1);
    let font_name = std::str::from_utf8(
        &conv_scene.strings[conv_scene.texts[0].font_off as usize
            ..(conv_scene.texts[0].font_off + conv_scene.texts[0].font_len) as usize],
    )
    .unwrap();
    assert_eq!(font_name, "Microsoft YaHei Light");

    // 2. Stale encoder_version = 12 cache must auto-upgrade to 13 on /xcf request.
    seed_stale_v2_layout(
        dir.path(),
        "doc-r32-stale-v12",
        "rev-r32-stale-v12",
        "lay-r32-stale-v12",
        dxf.as_bytes(),
    );
    {
        let repo = StorageRepo::open(dir.path().join("xcad_meta.sqlite3")).unwrap();
        repo.set_layout_encoder_version("lay-r32-stale-v12", 12)
            .unwrap();
    }

    let up_deadline = Instant::now() + Duration::from_secs(10);
    let mut upgraded_scene = None;
    let mut upgraded_ver = None;
    while Instant::now() < up_deadline {
        let candidate = fetch_layout_xcf(&app, "doc-r32-stale-v12", "lay-r32-stale-v12").await;
        let d_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/drawings/doc-r32-stale-v12")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let d_json: Value =
            serde_json::from_slice(&to_bytes(d_resp.into_body(), 131_072).await.unwrap()).unwrap();
        let ver = d_json["layouts"][0]["encoderVersion"].as_i64();
        if ver == Some(13) && !candidate.texts.is_empty() {
            upgraded_scene = Some(candidate);
            upgraded_ver = ver;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        upgraded_ver,
        Some(13),
        "R32 stale v12 cache must auto-upgrade to encoder_version == 13 on /xcf request"
    );
    let up_scene = upgraded_scene.unwrap();
    assert_eq!(
        up_scene.head.encoder_version(),
        13,
        "R32 upgraded hosted /xcf HEAD.encoder_version() must be atomically stamped 13"
    );
    assert_eq!(up_scene.texts.len(), 1);
    assert_eq!(up_scene.lines.len(), 0);
}
