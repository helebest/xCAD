use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use xcad_core::{
    pack_order_and_flags, XcfCompression, XcfEntityRecord, XcfLayerRecord, XcfLayoutEntry,
    XcfLineRecord, XcfMode, XcfScene, XcfSceneHead, XcfStringPool, LAYER_FLAG_ACI7,
    LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE, LINE_FLAG_ACI7,
};
use xcad_storage::{
    NewDocumentInput, NewLayoutInput, NewRevisionInput, PackStore, StorageRepo, VolumeKind,
};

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
    };
    let xcf_raw = scene.encode(XcfMode::Compact, XcfCompression::Raw)?;
    let xcf_ref = pack.append_zstd(VolumeKind::Xcf2d, &xcf_raw, 3)?;
    let source_sha256 = hex::encode(Sha256::digest(source_dxf));

    let db_path = fixture_dir.join("xcad_v1.sqlite3");
    {
        let repo = StorageRepo::open(&db_path)?;
        let doc = NewDocumentInput {
            doc_id: "doc-v1-compat-0001".to_string(),
            title: "compat-sample.dxf".to_string(),
            created_at_ms: 1_700_000_000_000,
        };
        let rev = NewRevisionInput {
            rev_id: "rev-v1-compat-0001".to_string(),
            doc_id: "doc-v1-compat-0001".to_string(),
            rev_no: 1,
            source_sha256,
            source_format: "dxf".to_string(),
            source_vol_seq: src_ref.vol_seq,
            source_offset: src_ref.offset,
            source_stored_len: src_ref.stored_len,
            status: "ready".to_string(),
            created_at_ms: 1_700_000_000_000,
        };
        let layout = NewLayoutInput {
            layout_id: "lay-v1-compat-model".to_string(),
            rev_id: "rev-v1-compat-0001".to_string(),
            layout_index: 0,
            name: "Model".to_string(),
            is_paper: false,
            xcf_vol_seq: xcf_ref.vol_seq,
            xcf_offset: xcf_ref.offset,
            xcf_stored_len: xcf_ref.stored_len,
            xcf_raw_len: xcf_ref.raw_len,
            etag: format!("{:016x}", xcf_ref.checksum_xxh3),
            prim_count: 1,
        };
        repo.insert_document_bundle(&doc, &rev, &[layout])?;
    }

    // Flush WAL into main .sqlite3 file and switch to DELETE journal mode for clean Git storage.
    {
        let conn = Connection::open(&db_path)?;
        conn.execute(
            "UPDATE xcad_schema_migrations SET applied_at_ms = 1700000000000 WHERE version = 1",
            [],
        )?;
        conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE);
             PRAGMA journal_mode = DELETE;",
        )?;
    }

    println!(
        "Generated deterministic v1 compat fixtures in {}",
        fixture_dir.display()
    );
    Ok(())
}
