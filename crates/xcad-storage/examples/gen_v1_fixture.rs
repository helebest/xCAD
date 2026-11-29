use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use xcad_core::{
    pack_order_and_flags, XcfCompression, XcfEntityRecord, XcfLayerRecord, XcfLayoutEntry,
    XcfLineRecord, XcfMode, XcfScene, XcfSceneHead, XcfStringPool, LAYER_FLAG_ACI7,
    LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE, LINE_FLAG_ACI7,
};
use xcad_storage::{PackStore, VolumeKind};

const FROZEN_V1_SCHEMA_SQL: &str = r#"
CREATE TABLE xcad_schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_ms INTEGER NOT NULL
);
CREATE TABLE xcad_documents (
    doc_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    latest_rev_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE xcad_revisions (
    rev_id TEXT PRIMARY KEY,
    doc_id TEXT NOT NULL REFERENCES xcad_documents(doc_id),
    rev_no INTEGER NOT NULL,
    source_sha256 TEXT NOT NULL,
    source_format TEXT NOT NULL,
    source_vol_seq INTEGER NOT NULL,
    source_offset INTEGER NOT NULL,
    source_stored_len INTEGER NOT NULL,
    status TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(doc_id, rev_no)
);
CREATE TABLE xcad_layouts (
    layout_id TEXT PRIMARY KEY,
    rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
    layout_index INTEGER NOT NULL,
    name TEXT NOT NULL,
    is_paper INTEGER NOT NULL,
    xcf_vol_seq INTEGER NOT NULL,
    xcf_offset INTEGER NOT NULL,
    xcf_stored_len INTEGER NOT NULL,
    xcf_raw_len INTEGER NOT NULL,
    etag TEXT NOT NULL,
    prim_count INTEGER NOT NULL,
    UNIQUE(rev_id, layout_index)
);
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("v1");
    if fixture_dir.exists() {
        fs::remove_dir_all(&fixture_dir)?;
    }
    fs::create_dir_all(&fixture_dir)?;

    let pack = PackStore::open(&fixture_dir)?;
    let source_dxf = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let src_ref = pack.append_raw(VolumeKind::Source, source_dxf)?;

    let mut pool = XcfStringPool::new();
    let (model_off, model_len) = pool.push("Model")?;
    let (layer_off, layer_len) = pool.push("0")?;
    let scene = XcfScene {
        head: XcfSceneHead {
            wcs_extents: [0.0, 0.0, 100.0, 100.0],
            origin_f64: [50.0, 50.0],
            ltscale: 1.0,
            ins_units: 4,
            measurement: 1,
            layout_kind: 0,
            psltscale: 1,
            bg_hint: 0,
            reserved: [0; 6],
        },
        strings: pool.into_bytes(),
        layouts: vec![XcfLayoutEntry {
            extents_f64: [0.0, 0.0, 100.0, 100.0],
            name_off: model_off,
            name_len: model_len,
            prim_count: 1,
            layout_id: 0,
            is_paper: 0,
            flags: 0,
        }],
        layers: vec![XcfLayerRecord {
            name_off: layer_off,
            name_len: layer_len,
            prim_count: 1,
            rgba: [255, 255, 255, 255],
            layer_id: 0,
            flags: LAYER_FLAG_VISIBLE | LAYER_FLAG_PLOTTABLE | LAYER_FLAG_ACI7,
            default_lwt_01mm: 25,
            aci_index: 7,
            reserved: [0; 2],
        }],
        viewports: Vec::new(),
        clip_verts: Vec::new(),
        lines: vec![XcfLineRecord {
            p0: [-50.0, -50.0],
            p1: [50.0, 50.0],
            rgba: [255, 255, 255, 255],
            layer_id: 0,
            viewport_id: 0,
            lwt_01mm: 25,
            order_and_flags: pack_order_and_flags(1, LINE_FLAG_ACI7),
            entity_idx: 0,
        }],
        tris: Vec::new(),
        texts: Vec::new(),
        entities: vec![XcfEntityRecord {
            handle: 0x100,
            bbox_rte: [-50.0, -50.0, 50.0, 50.0],
            geom_hash32: 0x1234_5678,
            layer_id: 0,
            entity_kind: 1,
            viewport_id: 0,
        }],
        images: Vec::new(),
        tiles: Vec::new(),
        search_runs: Vec::new(),
        char_boxes: Vec::new(),
    };
    let xcf_raw = scene.encode(XcfMode::Compact, XcfCompression::Raw)?;
    let xcf_ref = pack.append_zstd(VolumeKind::Xcf2d, &xcf_raw, 3)?;
    let source_sha256 = hex::encode(Sha256::digest(source_dxf));

    let db_path = fixture_dir.join("xcad_v1.sqlite3");
    {
        // Write frozen v1 schema directly so regenerating fixtures stays strictly at schema v1.
        let conn = Connection::open(&db_path)?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = DELETE;")?;
        conn.execute_batch(FROZEN_V1_SCHEMA_SQL)?;
        conn.execute(
            "INSERT INTO xcad_schema_migrations (version, applied_at_ms) VALUES (1, 1700000000000)",
            [],
        )?;
        conn.execute(
            "INSERT INTO xcad_documents (doc_id, title, latest_rev_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                "doc-v1-compat-0001",
                "compat-sample.dxf",
                "rev-v1-compat-0001",
                1_700_000_000_000i64,
                1_700_000_000_000i64,
            ],
        )?;
        conn.execute(
            "INSERT INTO xcad_revisions (
                rev_id, doc_id, rev_no, source_sha256, source_format,
                source_vol_seq, source_offset, source_stored_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                "rev-v1-compat-0001",
                "doc-v1-compat-0001",
                1i64,
                source_sha256,
                "dxf",
                i64::from(src_ref.vol_seq),
                i64::try_from(src_ref.offset).unwrap_or(i64::MAX),
                i64::try_from(src_ref.stored_len).unwrap_or(i64::MAX),
                "ready",
                1_700_000_000_000i64,
            ],
        )?;
        conn.execute(
            "INSERT INTO xcad_layouts (
                layout_id, rev_id, layout_index, name, is_paper,
                xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len, etag, prim_count
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                "lay-v1-compat-model",
                "rev-v1-compat-0001",
                0i64,
                "Model",
                0i64,
                i64::from(xcf_ref.vol_seq),
                i64::try_from(xcf_ref.offset).unwrap_or(i64::MAX),
                i64::try_from(xcf_ref.stored_len).unwrap_or(i64::MAX),
                i64::try_from(xcf_ref.raw_len).unwrap_or(i64::MAX),
                format!("{:016x}", xcf_ref.checksum_xxh3),
                1i64,
            ],
        )?;
    }

    println!(
        "Generated deterministic v1 compat fixtures in {}",
        fixture_dir.display()
    );
    Ok(())
}
