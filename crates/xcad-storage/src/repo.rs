use crate::StorageError;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Current SQLite WAL schema version for xCAD (`v2`: progressive tiles, search index, and rasters).
pub const XCAD_SCHEMA_VERSION: i64 = 2;

/// Current XCF geometric encoder version (`2`: includes `ARC0`, `SEG0`, `RNG0`/`RNL0`/`RNV0` analytic chunks).
pub const CURRENT_XCF_ENCODER_VERSION: i64 = 2;

const SCHEMA_V1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS xcad_schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS xcad_documents (
    doc_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    latest_rev_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS xcad_revisions (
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

CREATE TABLE IF NOT EXISTS xcad_layouts (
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

const SCHEMA_V2_TABLES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS xcad_layout_tiles (
    layout_id TEXT NOT NULL REFERENCES xcad_layouts(layout_id),
    tile_id INTEGER NOT NULL,
    rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
    hilbert_code INTEGER NOT NULL,
    bbox_min_x REAL NOT NULL,
    bbox_min_y REAL NOT NULL,
    bbox_max_x REAL NOT NULL,
    bbox_max_y REAL NOT NULL,
    xcf_vol_seq INTEGER NOT NULL,
    xcf_offset INTEGER NOT NULL,
    xcf_stored_len INTEGER NOT NULL,
    xcf_raw_len INTEGER NOT NULL,
    etag_xxh3 INTEGER NOT NULL,
    prim_count INTEGER NOT NULL,
    state TEXT NOT NULL,
    PRIMARY KEY(layout_id, tile_id)
);

CREATE TABLE IF NOT EXISTS xcad_raster_assets (
    asset_hash64 INTEGER PRIMARY KEY,
    mime_type TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    vol_seq INTEGER NOT NULL,
    offset INTEGER NOT NULL,
    stored_len INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS xcad_rev_raster_refs (
    rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
    normalized_basename TEXT NOT NULL,
    asset_hash64 INTEGER NOT NULL REFERENCES xcad_raster_assets(asset_hash64),
    PRIMARY KEY(rev_id, normalized_basename)
);

CREATE INDEX IF NOT EXISTS idx_xcad_rev_raster_refs_rev_hash
    ON xcad_rev_raster_refs(rev_id, asset_hash64);

CREATE TABLE IF NOT EXISTS xcad_rev_expected_rasters (
    rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
    normalized_basename TEXT NOT NULL,
    PRIMARY KEY(rev_id, normalized_basename)
);

CREATE TABLE IF NOT EXISTS xcad_rev_raster_access (
    rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
    asset_hash64 INTEGER NOT NULL REFERENCES xcad_raster_assets(asset_hash64),
    PRIMARY KEY(rev_id, asset_hash64)
);
"#;

const SCHEMA_V2_LAYOUT_ALTERS: &[(&str, &str)] = &[
    (
        "xcf_mode",
        "ALTER TABLE xcad_layouts ADD COLUMN xcf_mode INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "tile_count",
        "ALTER TABLE xcad_layouts ADD COLUMN tile_count INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "conversion_state",
        "ALTER TABLE xcad_layouts ADD COLUMN conversion_state TEXT NOT NULL DEFAULT 'ready'",
    ),
    (
        "layout_generation",
        "ALTER TABLE xcad_layouts ADD COLUMN layout_generation INTEGER NOT NULL DEFAULT 1",
    ),
    (
        "search_vol_seq",
        "ALTER TABLE xcad_layouts ADD COLUMN search_vol_seq INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "search_offset",
        "ALTER TABLE xcad_layouts ADD COLUMN search_offset INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "search_stored_len",
        "ALTER TABLE xcad_layouts ADD COLUMN search_stored_len INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "search_raw_len",
        "ALTER TABLE xcad_layouts ADD COLUMN search_raw_len INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "search_etag",
        "ALTER TABLE xcad_layouts ADD COLUMN search_etag TEXT NOT NULL DEFAULT ''",
    ),
];

/// Losslessly bit-casts an unsigned 64-bit hash (including values `> i64::MAX`) to SQLite `INTEGER`.
#[inline]
#[must_use]
pub const fn u64_to_sql_i64(val: u64) -> i64 {
    val as i64
}

/// Losslessly bit-casts a SQLite `INTEGER` back to an unsigned 64-bit hash.
#[inline]
#[must_use]
pub const fn sql_i64_to_u64(val: i64) -> u64 {
    val as u64
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSummary {
    pub doc_id: String,
    pub title: String,
    pub latest_rev_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionRecord {
    pub rev_id: String,
    pub doc_id: String,
    pub rev_no: i64,
    pub source_sha256: String,
    pub source_format: String,
    pub source_vol_seq: u32,
    pub source_offset: u64,
    pub source_stored_len: u64,
    pub status: String,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutRecord {
    pub layout_id: String,
    pub rev_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub xcf_vol_seq: u32,
    pub xcf_offset: u64,
    pub xcf_stored_len: u64,
    pub xcf_raw_len: u64,
    pub etag: String,
    pub prim_count: u32,
    pub xcf_mode: u8,
    pub tile_count: u32,
    pub conversion_state: String,
    pub layout_generation: i64,
    pub search_vol_seq: u32,
    pub search_offset: u64,
    pub search_stored_len: u64,
    pub search_raw_len: u64,
    pub search_etag: String,
    pub encoder_version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentDetail {
    pub document: DocumentSummary,
    pub revision: Option<RevisionRecord>,
    pub layouts: Vec<LayoutRecord>,
}

#[derive(Clone, Debug)]
pub struct NewDocumentInput {
    pub doc_id: String,
    pub title: String,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug)]
pub struct NewRevisionInput {
    pub rev_id: String,
    pub doc_id: String,
    pub rev_no: i64,
    pub source_sha256: String,
    pub source_format: String,
    pub source_vol_seq: u32,
    pub source_offset: u64,
    pub source_stored_len: u64,
    pub status: String,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug)]
pub struct NewLayoutInput {
    pub layout_id: String,
    pub rev_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub xcf_vol_seq: u32,
    pub xcf_offset: u64,
    pub xcf_stored_len: u64,
    pub xcf_raw_len: u64,
    pub etag: String,
    pub prim_count: u32,
}

#[derive(Clone, Debug)]
pub struct NewLayoutV2Input {
    pub layout_id: String,
    pub rev_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub xcf_vol_seq: u32,
    pub xcf_offset: u64,
    pub xcf_stored_len: u64,
    pub xcf_raw_len: u64,
    pub etag: String,
    pub prim_count: u32,
    pub xcf_mode: u8,
    pub tile_count: u32,
    pub conversion_state: String,
    pub layout_generation: i64,
    pub search_vol_seq: u32,
    pub search_offset: u64,
    pub search_stored_len: u64,
    pub search_raw_len: u64,
    pub search_etag: String,
}

#[derive(Clone, Debug)]
pub struct NewLayoutV3Input {
    pub layout_id: String,
    pub rev_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub xcf_vol_seq: u32,
    pub xcf_offset: u64,
    pub xcf_stored_len: u64,
    pub xcf_raw_len: u64,
    pub etag: String,
    pub prim_count: u32,
    pub xcf_mode: u8,
    pub tile_count: u32,
    pub conversion_state: String,
    pub layout_generation: i64,
    pub search_vol_seq: u32,
    pub search_offset: u64,
    pub search_stored_len: u64,
    pub search_raw_len: u64,
    pub search_etag: String,
    pub encoder_version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutdatedLayoutItem {
    pub layout_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub xcf_stored_len: u64,
    pub encoder_version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutdatedRevisionRecord {
    pub doc_id: String,
    pub rev_id: String,
    pub title: String,
    pub source_format: String,
    pub source_vol_seq: u32,
    pub source_offset: u64,
    pub source_stored_len: u64,
    pub layouts: Vec<OutdatedLayoutItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutTileRecord {
    pub layout_id: String,
    pub tile_id: u16,
    pub rev_id: String,
    pub hilbert_code: u32,
    pub bbox_rte: [f32; 4],
    pub xcf_vol_seq: u32,
    pub xcf_offset: u64,
    pub xcf_stored_len: u64,
    pub xcf_raw_len: u64,
    pub etag_xxh3: u64,
    pub prim_count: u32,
    pub state: String,
}

#[derive(Clone, Debug)]
pub struct NewLayoutTileInput {
    pub layout_id: String,
    pub tile_id: u16,
    pub rev_id: String,
    pub hilbert_code: u32,
    pub bbox_rte: [f32; 4],
    pub xcf_vol_seq: u32,
    pub xcf_offset: u64,
    pub xcf_stored_len: u64,
    pub xcf_raw_len: u64,
    pub etag_xxh3: u64,
    pub prim_count: u32,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterAssetRecord {
    pub asset_hash64: u64,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub vol_seq: u32,
    pub offset: u64,
    pub stored_len: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncompleteLayoutRecord {
    pub doc_id: String,
    pub rev_id: String,
    pub layout_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub source_vol_seq: u32,
    pub source_offset: u64,
    pub source_stored_len: u64,
    pub source_format: String,
    pub title: String,
}

/// Thread-safe SQLite WAL metadata repository for xCAD documents, revisions, and layouts.
pub struct StorageRepo {
    conn: Mutex<Connection>,
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn init_and_migrate_conn(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;",
    )?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA_V1_SQL)?;

    let current_ver: i64 = tx.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM xcad_schema_migrations",
        [],
        |row| row.get(0),
    )?;

    if current_ver < 1 {
        tx.execute(
            "INSERT OR IGNORE INTO xcad_schema_migrations (version, applied_at_ms) VALUES (1, ?1)",
            params![now_epoch_ms()],
        )?;
    }

    if current_ver < 2 {
        let mut existing_cols = std::collections::HashSet::new();
        {
            let mut stmt = tx.prepare("PRAGMA table_info(xcad_layouts)")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for col in rows {
                existing_cols.insert(col?);
            }
        }
        for (col_name, alter_sql) in SCHEMA_V2_LAYOUT_ALTERS {
            if !existing_cols.contains(*col_name) {
                tx.execute(alter_sql, [])?;
            }
        }
        tx.execute_batch(SCHEMA_V2_TABLES_SQL)?;
        tx.execute(
            "INSERT OR IGNORE INTO xcad_schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![XCAD_SCHEMA_VERSION, now_epoch_ms()],
        )?;
    }

    // Idempotently ensure `encoder_version` exists even on pre-existing v2 databases
    // while keeping `XCAD_SCHEMA_VERSION == 2` frozen for backward compatibility.
    {
        let mut has_encoder_version = false;
        let mut stmt = tx.prepare("PRAGMA table_info(xcad_layouts)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for col in rows {
            if col? == "encoder_version" {
                has_encoder_version = true;
                break;
            }
        }
        drop(stmt);
        if !has_encoder_version {
            tx.execute(
                "ALTER TABLE xcad_layouts ADD COLUMN encoder_version INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
    }

    tx.commit()?;
    Ok(())
}

impl StorageRepo {
    /// Opens or creates the SQLite metadata database, configuring WAL mode and idempotently
    /// migrating `v1 -> v2` inside an exclusive `BEGIN IMMEDIATE` transaction.
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = db_path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;

        // SQLite can return SQLITE_BUSY immediately (bypassing busy_timeout) when multiple
        // connections concurrently transition a DELETE-mode database to WAL or enter the
        // initial v1->v2 migration transaction; retry briefly on transient lock contention.
        const MAX_INIT_ATTEMPTS: usize = 25;
        let mut last_err: Option<rusqlite::Error> = None;
        for attempt in 0..MAX_INIT_ATTEMPTS {
            match init_and_migrate_conn(&mut conn) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(rusqlite::Error::SqliteFailure(err, msg))
                    if matches!(
                        err.code,
                        rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                    ) && attempt + 1 < MAX_INIT_ATTEMPTS =>
                {
                    last_err = Some(rusqlite::Error::SqliteFailure(err, msg));
                    let backoff_ms = ((attempt as u64 + 1) * 8).min(50);
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                }
                Err(e) => return Err(StorageError::Sqlite(e)),
            }
        }
        if let Some(err) = last_err {
            return Err(StorageError::Sqlite(err));
        }

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Returns the highest applied schema migration version.
    pub fn schema_version(&self) -> Result<i64, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let ver: Option<i64> = conn.query_row(
            "SELECT MAX(version) FROM xcad_schema_migrations",
            [],
            |row| row.get(0),
        )?;
        Ok(ver.unwrap_or(0))
    }

    /// Returns the active SQLite `journal_mode` pragma string (expected `"wal"`).
    pub fn journal_mode(&self) -> Result<String, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let mode: String = conn.query_row("PRAGMA journal_mode;", [], |row| row.get(0))?;
        Ok(mode)
    }

    /// Atomically inserts a document, its initial revision, and all converted layouts.
    pub fn insert_document_bundle(
        &self,
        doc: &NewDocumentInput,
        rev: &NewRevisionInput,
        layouts: &[NewLayoutInput],
    ) -> Result<(), StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction()?;

        tx.execute(
            "INSERT INTO xcad_documents (doc_id, title, latest_rev_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                doc.doc_id,
                doc.title,
                rev.rev_id,
                doc.created_at_ms,
                doc.created_at_ms
            ],
        )?;

        tx.execute(
            "INSERT INTO xcad_revisions (
                rev_id, doc_id, rev_no, source_sha256, source_format,
                source_vol_seq, source_offset, source_stored_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rev.rev_id,
                rev.doc_id,
                rev.rev_no,
                rev.source_sha256,
                rev.source_format,
                i64::from(rev.source_vol_seq),
                i64::try_from(rev.source_offset).unwrap_or(i64::MAX),
                i64::try_from(rev.source_stored_len).unwrap_or(i64::MAX),
                rev.status,
                rev.created_at_ms,
            ],
        )?;

        for lay in layouts {
            tx.execute(
                "INSERT INTO xcad_layouts (
                    layout_id, rev_id, layout_index, name, is_paper,
                    xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len, etag, prim_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    lay.layout_id,
                    lay.rev_id,
                    lay.layout_index,
                    lay.name,
                    if lay.is_paper { 1i64 } else { 0i64 },
                    i64::from(lay.xcf_vol_seq),
                    i64::try_from(lay.xcf_offset).unwrap_or(i64::MAX),
                    i64::try_from(lay.xcf_stored_len).unwrap_or(i64::MAX),
                    i64::try_from(lay.xcf_raw_len).unwrap_or(i64::MAX),
                    lay.etag,
                    i64::from(lay.prim_count),
                ],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Lists all documents ordered by newest first.
    pub fn list_documents(&self) -> Result<Vec<DocumentSummary>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let mut stmt = conn.prepare(
            "SELECT doc_id, title, latest_rev_id, created_at_ms, updated_at_ms
             FROM xcad_documents
             ORDER BY created_at_ms DESC, doc_id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(DocumentSummary {
                doc_id: row.get(0)?,
                title: row.get(1)?,
                latest_rev_id: row.get(2)?,
                created_at_ms: row.get(3)?,
                updated_at_ms: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// Fetches a document along with its latest revision and layouts.
    pub fn get_document_detail(
        &self,
        doc_id: &str,
    ) -> Result<Option<DocumentDetail>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;

        let doc = conn
            .query_row(
                "SELECT doc_id, title, latest_rev_id, created_at_ms, updated_at_ms
                 FROM xcad_documents WHERE doc_id = ?1",
                params![doc_id],
                |row| {
                    Ok(DocumentSummary {
                        doc_id: row.get(0)?,
                        title: row.get(1)?,
                        latest_rev_id: row.get(2)?,
                        created_at_ms: row.get(3)?,
                        updated_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()?;

        let Some(document) = doc else {
            return Ok(None);
        };

        let revision = if let Some(ref rev_id) = document.latest_rev_id {
            conn.query_row(
                "SELECT rev_id, doc_id, rev_no, source_sha256, source_format,
                        source_vol_seq, source_offset, source_stored_len, status, created_at_ms
                 FROM xcad_revisions WHERE rev_id = ?1",
                params![rev_id],
                |row| {
                    Ok(RevisionRecord {
                        rev_id: row.get(0)?,
                        doc_id: row.get(1)?,
                        rev_no: row.get(2)?,
                        source_sha256: row.get(3)?,
                        source_format: row.get(4)?,
                        source_vol_seq: row.get::<_, i64>(5)? as u32,
                        source_offset: row.get::<_, i64>(6)? as u64,
                        source_stored_len: row.get::<_, i64>(7)? as u64,
                        status: row.get(8)?,
                        created_at_ms: row.get(9)?,
                    })
                },
            )
            .optional()?
        } else {
            None
        };

        let mut layouts = Vec::new();
        if let Some(ref rev) = revision {
            let mut stmt = conn.prepare(
                "SELECT layout_id, rev_id, layout_index, name, is_paper,
                        xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len, etag, prim_count,
                        xcf_mode, tile_count, conversion_state, layout_generation,
                        search_vol_seq, search_offset, search_stored_len, search_raw_len, search_etag,
                        encoder_version
                 FROM xcad_layouts
                 WHERE rev_id = ?1
                 ORDER BY layout_index ASC",
            )?;
            let rows = stmt.query_map(params![rev.rev_id], map_layout_row)?;
            for item in rows {
                layouts.push(item?);
            }
        }

        Ok(Some(DocumentDetail {
            document,
            revision,
            layouts,
        }))
    }

    /// Fetches a specific layout ensuring it belongs to a revision of `doc_id`.
    pub fn get_layout_for_document(
        &self,
        doc_id: &str,
        layout_id: &str,
    ) -> Result<Option<LayoutRecord>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let layout = conn
            .query_row(
                "SELECT l.layout_id, l.rev_id, l.layout_index, l.name, l.is_paper,
                        l.xcf_vol_seq, l.xcf_offset, l.xcf_stored_len, l.xcf_raw_len,
                        l.etag, l.prim_count,
                        l.xcf_mode, l.tile_count, l.conversion_state, l.layout_generation,
                        l.search_vol_seq, l.search_offset, l.search_stored_len, l.search_raw_len,
                        l.search_etag, l.encoder_version
                 FROM xcad_layouts l
                 INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
                 WHERE r.doc_id = ?1 AND l.layout_id = ?2",
                params![doc_id, layout_id],
                map_layout_row,
            )
            .optional()?;
        Ok(layout)
    }

    /// Atomically inserts a `v2` document, revision, layouts, tile manifests, expected rasters,
    /// raster asset metadata, and revision-to-raster bindings inside a single SQLite transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_document_bundle_v2(
        &self,
        doc: &NewDocumentInput,
        rev: &NewRevisionInput,
        layouts: &[NewLayoutV2Input],
        tiles: &[NewLayoutTileInput],
        expected_rasters: &[String],
        raster_assets: &[RasterAssetRecord],
        raster_refs: &[(String, u64)],
    ) -> Result<(), StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        tx.execute(
            "INSERT INTO xcad_documents (doc_id, title, latest_rev_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                doc.doc_id,
                doc.title,
                rev.rev_id,
                doc.created_at_ms,
                doc.created_at_ms
            ],
        )?;

        tx.execute(
            "INSERT INTO xcad_revisions (
                rev_id, doc_id, rev_no, source_sha256, source_format,
                source_vol_seq, source_offset, source_stored_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rev.rev_id,
                rev.doc_id,
                rev.rev_no,
                rev.source_sha256,
                rev.source_format,
                i64::from(rev.source_vol_seq),
                i64::try_from(rev.source_offset).unwrap_or(i64::MAX),
                i64::try_from(rev.source_stored_len).unwrap_or(i64::MAX),
                rev.status,
                rev.created_at_ms,
            ],
        )?;

        for lay in layouts {
            tx.execute(
                "INSERT INTO xcad_layouts (
                    layout_id, rev_id, layout_index, name, is_paper,
                    xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len, etag, prim_count,
                    xcf_mode, tile_count, conversion_state, layout_generation,
                    search_vol_seq, search_offset, search_stored_len, search_raw_len, search_etag
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19, ?20
                 )",
                params![
                    lay.layout_id,
                    lay.rev_id,
                    lay.layout_index,
                    lay.name,
                    if lay.is_paper { 1i64 } else { 0i64 },
                    i64::from(lay.xcf_vol_seq),
                    i64::try_from(lay.xcf_offset).unwrap_or(i64::MAX),
                    i64::try_from(lay.xcf_stored_len).unwrap_or(i64::MAX),
                    i64::try_from(lay.xcf_raw_len).unwrap_or(i64::MAX),
                    lay.etag,
                    i64::from(lay.prim_count),
                    i64::from(lay.xcf_mode),
                    i64::from(lay.tile_count),
                    lay.conversion_state,
                    lay.layout_generation,
                    i64::from(lay.search_vol_seq),
                    i64::try_from(lay.search_offset).unwrap_or(i64::MAX),
                    i64::try_from(lay.search_stored_len).unwrap_or(i64::MAX),
                    i64::try_from(lay.search_raw_len).unwrap_or(i64::MAX),
                    lay.search_etag,
                ],
            )?;
        }

        for tile in tiles {
            insert_tile_row(&tx, tile)?;
        }

        for basename in expected_rasters {
            tx.execute(
                "INSERT OR IGNORE INTO xcad_rev_expected_rasters (rev_id, normalized_basename)
                 VALUES (?1, ?2)",
                params![rev.rev_id, basename],
            )?;
        }

        for asset in raster_assets {
            insert_raster_asset_row(&tx, asset)?;
        }

        for (basename, hash64) in raster_refs {
            let hash_i64 = u64_to_sql_i64(*hash64);
            tx.execute(
                "INSERT OR REPLACE INTO xcad_rev_raster_refs (rev_id, normalized_basename, asset_hash64)
                 VALUES (?1, ?2, ?3)",
                params![rev.rev_id, basename, hash_i64],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO xcad_rev_raster_access (rev_id, asset_hash64)
                 VALUES (?1, ?2)",
                params![rev.rev_id, hash_i64],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Writes a batch of tile metadata rows for `layout_id` inside a single SQLite transaction.
    pub fn upsert_layout_tiles(
        &self,
        layout_id: &str,
        tiles: &[NewLayoutTileInput],
    ) -> Result<(), StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM xcad_layout_tiles WHERE layout_id = ?1",
            params![layout_id],
        )?;
        for tile in tiles {
            insert_tile_row(&tx, tile)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Marks a single tile as `'ready'` with its persisted `vol=2` slice locator and `etag_xxh3`.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_tile_ready(
        &self,
        layout_id: &str,
        tile_id: u16,
        vol_seq: u32,
        offset: u64,
        stored_len: u64,
        raw_len: u64,
        etag_xxh3: u64,
    ) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        conn.execute(
            "UPDATE xcad_layout_tiles
             SET xcf_vol_seq = ?1, xcf_offset = ?2, xcf_stored_len = ?3,
                 xcf_raw_len = ?4, etag_xxh3 = ?5, state = 'ready'
             WHERE layout_id = ?6 AND tile_id = ?7",
            params![
                i64::from(vol_seq),
                i64::try_from(offset).unwrap_or(i64::MAX),
                i64::try_from(stored_len).unwrap_or(i64::MAX),
                i64::try_from(raw_len).unwrap_or(i64::MAX),
                u64_to_sql_i64(etag_xxh3),
                layout_id,
                i64::from(tile_id),
            ],
        )?;
        Ok(())
    }

    /// Marks a single tile as `'failed'`.
    pub fn mark_tile_failed(&self, layout_id: &str, tile_id: u16) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        conn.execute(
            "UPDATE xcad_layout_tiles SET state = 'failed' WHERE layout_id = ?1 AND tile_id = ?2",
            params![layout_id, i64::from(tile_id)],
        )?;
        Ok(())
    }

    /// Records the persisted `search.xcf` slice locator for a layout.
    pub fn mark_layout_search_ready(
        &self,
        layout_id: &str,
        vol_seq: u32,
        offset: u64,
        stored_len: u64,
        raw_len: u64,
        search_etag: &str,
    ) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        conn.execute(
            "UPDATE xcad_layouts
             SET search_vol_seq = ?1, search_offset = ?2, search_stored_len = ?3,
                 search_raw_len = ?4, search_etag = ?5
             WHERE layout_id = ?6",
            params![
                i64::from(vol_seq),
                i64::try_from(offset).unwrap_or(i64::MAX),
                i64::try_from(stored_len).unwrap_or(i64::MAX),
                i64::try_from(raw_len).unwrap_or(i64::MAX),
                search_etag,
                layout_id,
            ],
        )?;
        Ok(())
    }

    /// Marks a layout's background `search.xcf` persistence as failed using the `'failed'` sentinel.
    pub fn mark_layout_search_failed(&self, layout_id: &str) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        conn.execute(
            "UPDATE xcad_layouts
             SET search_vol_seq = 0, search_offset = 0, search_stored_len = 0,
                 search_raw_len = 0, search_etag = 'failed'
             WHERE layout_id = ?1",
            params![layout_id],
        )?;
        Ok(())
    }

    /// Marks a layout and any incomplete tiles as `'failed'` inside a single transaction.
    pub fn mark_layout_failed(&self, layout_id: &str) -> Result<(), StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE xcad_layouts
             SET conversion_state = 'failed'
             WHERE layout_id = ?1 AND conversion_state != 'ready'",
            params![layout_id],
        )?;
        tx.execute(
            "UPDATE xcad_layout_tiles
             SET state = 'failed'
             WHERE layout_id = ?1 AND state = 'building'",
            params![layout_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically replaces a layout's `LOD0`/`Compact`, `search.xcf`, and `TILE_0..K-1` rows
    /// in a single SQLite transaction, optionally incrementing `layout_generation`.
    pub fn replace_layout_atomically(
        &self,
        layout: &NewLayoutV2Input,
        tiles: &[NewLayoutTileInput],
        increment_generation: bool,
    ) -> Result<i64, StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let current_gen: i64 = tx.query_row(
            "SELECT layout_generation FROM xcad_layouts WHERE layout_id = ?1",
            params![layout.layout_id],
            |row| row.get(0),
        )?;
        let next_gen = if increment_generation {
            current_gen.saturating_add(1)
        } else {
            current_gen
        };

        tx.execute(
            "UPDATE xcad_layouts
             SET xcf_vol_seq = ?1, xcf_offset = ?2, xcf_stored_len = ?3, xcf_raw_len = ?4,
                 etag = ?5, prim_count = ?6, xcf_mode = ?7, tile_count = ?8,
                 conversion_state = ?9, layout_generation = ?10,
                 search_vol_seq = ?11, search_offset = ?12, search_stored_len = ?13,
                 search_raw_len = ?14, search_etag = ?15
             WHERE layout_id = ?16",
            params![
                i64::from(layout.xcf_vol_seq),
                i64::try_from(layout.xcf_offset).unwrap_or(i64::MAX),
                i64::try_from(layout.xcf_stored_len).unwrap_or(i64::MAX),
                i64::try_from(layout.xcf_raw_len).unwrap_or(i64::MAX),
                layout.etag,
                i64::from(layout.prim_count),
                i64::from(layout.xcf_mode),
                i64::from(layout.tile_count),
                layout.conversion_state,
                next_gen,
                i64::from(layout.search_vol_seq),
                i64::try_from(layout.search_offset).unwrap_or(i64::MAX),
                i64::try_from(layout.search_stored_len).unwrap_or(i64::MAX),
                i64::try_from(layout.search_raw_len).unwrap_or(i64::MAX),
                layout.search_etag,
                layout.layout_id,
            ],
        )?;

        tx.execute(
            "DELETE FROM xcad_layout_tiles WHERE layout_id = ?1",
            params![layout.layout_id],
        )?;
        for tile in tiles {
            insert_tile_row(&tx, tile)?;
        }

        tx.commit()?;
        Ok(next_gen)
    }

    /// Atomically inserts a document bundle recording explicit per-layout `encoder_version`.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_document_bundle_v3(
        &self,
        doc: &NewDocumentInput,
        rev: &NewRevisionInput,
        layouts: &[NewLayoutV3Input],
        tiles: &[NewLayoutTileInput],
        expected_rasters: &[String],
        raster_assets: &[RasterAssetRecord],
        raster_refs: &[(String, u64)],
    ) -> Result<(), StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        tx.execute(
            "INSERT INTO xcad_documents (doc_id, title, latest_rev_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                doc.doc_id,
                doc.title,
                rev.rev_id,
                doc.created_at_ms,
                doc.created_at_ms
            ],
        )?;

        tx.execute(
            "INSERT INTO xcad_revisions (
                rev_id, doc_id, rev_no, source_sha256, source_format,
                source_vol_seq, source_offset, source_stored_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rev.rev_id,
                rev.doc_id,
                rev.rev_no,
                rev.source_sha256,
                rev.source_format,
                i64::from(rev.source_vol_seq),
                i64::try_from(rev.source_offset).unwrap_or(i64::MAX),
                i64::try_from(rev.source_stored_len).unwrap_or(i64::MAX),
                rev.status,
                rev.created_at_ms,
            ],
        )?;

        for lay in layouts {
            tx.execute(
                "INSERT INTO xcad_layouts (
                    layout_id, rev_id, layout_index, name, is_paper,
                    xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len, etag, prim_count,
                    xcf_mode, tile_count, conversion_state, layout_generation,
                    search_vol_seq, search_offset, search_stored_len, search_raw_len, search_etag,
                    encoder_version
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19, ?20,
                    ?21
                 )",
                params![
                    lay.layout_id,
                    lay.rev_id,
                    lay.layout_index,
                    lay.name,
                    if lay.is_paper { 1i64 } else { 0i64 },
                    i64::from(lay.xcf_vol_seq),
                    i64::try_from(lay.xcf_offset).unwrap_or(i64::MAX),
                    i64::try_from(lay.xcf_stored_len).unwrap_or(i64::MAX),
                    i64::try_from(lay.xcf_raw_len).unwrap_or(i64::MAX),
                    lay.etag,
                    i64::from(lay.prim_count),
                    i64::from(lay.xcf_mode),
                    i64::from(lay.tile_count),
                    lay.conversion_state,
                    lay.layout_generation,
                    i64::from(lay.search_vol_seq),
                    i64::try_from(lay.search_offset).unwrap_or(i64::MAX),
                    i64::try_from(lay.search_stored_len).unwrap_or(i64::MAX),
                    i64::try_from(lay.search_raw_len).unwrap_or(i64::MAX),
                    lay.search_etag,
                    lay.encoder_version,
                ],
            )?;
        }

        for tile in tiles {
            insert_tile_row(&tx, tile)?;
        }

        for basename in expected_rasters {
            tx.execute(
                "INSERT OR IGNORE INTO xcad_rev_expected_rasters (rev_id, normalized_basename)
                 VALUES (?1, ?2)",
                params![rev.rev_id, basename],
            )?;
        }

        for asset in raster_assets {
            insert_raster_asset_row(&tx, asset)?;
        }

        for (basename, hash64) in raster_refs {
            let hash_i64 = u64_to_sql_i64(*hash64);
            tx.execute(
                "INSERT OR REPLACE INTO xcad_rev_raster_refs (rev_id, normalized_basename, asset_hash64)
                 VALUES (?1, ?2, ?3)",
                params![rev.rev_id, basename, hash_i64],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO xcad_rev_raster_access (rev_id, asset_hash64)
                 VALUES (?1, ?2)",
                params![rev.rev_id, hash_i64],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Atomically replaces a layout's slices, tiles, and `encoder_version`, optionally incrementing
    /// `layout_generation` (invalidating any in-flight stale generation tile/search writes).
    pub fn replace_layout_v3_atomically(
        &self,
        layout: &NewLayoutV3Input,
        tiles: &[NewLayoutTileInput],
        increment_generation: bool,
    ) -> Result<i64, StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let current_gen: i64 = tx.query_row(
            "SELECT layout_generation FROM xcad_layouts WHERE layout_id = ?1",
            params![layout.layout_id],
            |row| row.get(0),
        )?;
        let next_gen = if increment_generation {
            current_gen.saturating_add(1)
        } else {
            current_gen
        };

        tx.execute(
            "UPDATE xcad_layouts
             SET xcf_vol_seq = ?1, xcf_offset = ?2, xcf_stored_len = ?3, xcf_raw_len = ?4,
                 etag = ?5, prim_count = ?6, xcf_mode = ?7, tile_count = ?8,
                 conversion_state = ?9, layout_generation = ?10,
                 search_vol_seq = ?11, search_offset = ?12, search_stored_len = ?13,
                 search_raw_len = ?14, search_etag = ?15, encoder_version = ?16
             WHERE layout_id = ?17",
            params![
                i64::from(layout.xcf_vol_seq),
                i64::try_from(layout.xcf_offset).unwrap_or(i64::MAX),
                i64::try_from(layout.xcf_stored_len).unwrap_or(i64::MAX),
                i64::try_from(layout.xcf_raw_len).unwrap_or(i64::MAX),
                layout.etag,
                i64::from(layout.prim_count),
                i64::from(layout.xcf_mode),
                i64::from(layout.tile_count),
                layout.conversion_state,
                next_gen,
                i64::from(layout.search_vol_seq),
                i64::try_from(layout.search_offset).unwrap_or(i64::MAX),
                i64::try_from(layout.search_stored_len).unwrap_or(i64::MAX),
                i64::try_from(layout.search_raw_len).unwrap_or(i64::MAX),
                layout.search_etag,
                layout.encoder_version,
                layout.layout_id,
            ],
        )?;

        tx.execute(
            "DELETE FROM xcad_layout_tiles WHERE layout_id = ?1",
            params![layout.layout_id],
        )?;
        for tile in tiles {
            insert_tile_row(&tx, tile)?;
        }

        tx.commit()?;
        Ok(next_gen)
    }

    /// Generation-guarded tile ready commit: updates only if `xcad_layouts.layout_generation == expected_gen`.
    /// Returns `Ok(true)` if committed, `Ok(false)` if rejected due to generation drift.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_tile_ready_for_gen(
        &self,
        layout_id: &str,
        tile_id: u16,
        expected_gen: i64,
        vol_seq: u32,
        offset: u64,
        stored_len: u64,
        raw_len: u64,
        etag_xxh3: u64,
    ) -> Result<bool, StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_gen: Option<i64> = tx
            .query_row(
                "SELECT layout_generation FROM xcad_layouts WHERE layout_id = ?1",
                params![layout_id],
                |row| row.get(0),
            )
            .optional()?;
        if current_gen != Some(expected_gen) {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE xcad_layout_tiles
             SET xcf_vol_seq = ?1, xcf_offset = ?2, xcf_stored_len = ?3,
                 xcf_raw_len = ?4, etag_xxh3 = ?5, state = 'ready'
             WHERE layout_id = ?6 AND tile_id = ?7",
            params![
                i64::from(vol_seq),
                i64::try_from(offset).unwrap_or(i64::MAX),
                i64::try_from(stored_len).unwrap_or(i64::MAX),
                i64::try_from(raw_len).unwrap_or(i64::MAX),
                u64_to_sql_i64(etag_xxh3),
                layout_id,
                i64::from(tile_id),
            ],
        )?;
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Generation-guarded tile failure update.
    pub fn mark_tile_failed_for_gen(
        &self,
        layout_id: &str,
        tile_id: u16,
        expected_gen: i64,
    ) -> Result<bool, StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_gen: Option<i64> = tx
            .query_row(
                "SELECT layout_generation FROM xcad_layouts WHERE layout_id = ?1",
                params![layout_id],
                |row| row.get(0),
            )
            .optional()?;
        if current_gen != Some(expected_gen) {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE xcad_layout_tiles SET state = 'failed' WHERE layout_id = ?1 AND tile_id = ?2",
            params![layout_id, i64::from(tile_id)],
        )?;
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Generation-guarded search index commit: updates only if `layout_generation == expected_gen`.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_layout_search_ready_for_gen(
        &self,
        layout_id: &str,
        expected_gen: i64,
        vol_seq: u32,
        offset: u64,
        stored_len: u64,
        raw_len: u64,
        search_etag: &str,
    ) -> Result<bool, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let changed = conn.execute(
            "UPDATE xcad_layouts
             SET search_vol_seq = ?1, search_offset = ?2, search_stored_len = ?3,
                 search_raw_len = ?4, search_etag = ?5
             WHERE layout_id = ?6 AND layout_generation = ?7",
            params![
                i64::from(vol_seq),
                i64::try_from(offset).unwrap_or(i64::MAX),
                i64::try_from(stored_len).unwrap_or(i64::MAX),
                i64::try_from(raw_len).unwrap_or(i64::MAX),
                search_etag,
                layout_id,
                expected_gen,
            ],
        )?;
        Ok(changed > 0)
    }

    /// Generation-guarded search failure update.
    pub fn mark_layout_search_failed_for_gen(
        &self,
        layout_id: &str,
        expected_gen: i64,
    ) -> Result<bool, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let changed = conn.execute(
            "UPDATE xcad_layouts
             SET search_vol_seq = 0, search_offset = 0, search_stored_len = 0,
                 search_raw_len = 0, search_etag = 'failed'
             WHERE layout_id = ?1 AND layout_generation = ?2",
            params![layout_id, expected_gen],
        )?;
        Ok(changed > 0)
    }

    /// Updates `encoder_version` for a single layout without modifying its slices.
    pub fn set_layout_encoder_version(
        &self,
        layout_id: &str,
        encoder_version: i64,
    ) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        conn.execute(
            "UPDATE xcad_layouts SET encoder_version = ?1 WHERE layout_id = ?2",
            params![encoder_version, layout_id],
        )?;
        Ok(())
    }

    /// Marks all outdated layouts of `rev_id` that already possess a valid `xcf_stored_len > 0`
    /// slice with `encoder_version = target_version` (used when `source_format == "xcf"` or on
    /// deterministic `ConvertError::BadInput` for legacy synthetic fixtures).
    pub fn mark_revision_layouts_encoder_version_if_valid(
        &self,
        rev_id: &str,
        target_version: i64,
    ) -> Result<usize, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let changed = conn.execute(
            "UPDATE xcad_layouts
             SET encoder_version = ?1
             WHERE rev_id = ?2 AND encoder_version < ?1 AND xcf_stored_len > 0",
            params![target_version, rev_id],
        )?;
        Ok(changed)
    }

    /// Lists revisions containing at least one `'ready'` layout with `encoder_version < target_version`,
    /// grouped by `rev_id` so the server parses each source drawing at most once.
    pub fn list_outdated_encoder_revisions(
        &self,
        target_version: i64,
    ) -> Result<Vec<OutdatedRevisionRecord>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let mut stmt = conn.prepare(
            "SELECT r.doc_id, r.rev_id, d.title, r.source_format,
                    r.source_vol_seq, r.source_offset, r.source_stored_len,
                    l.layout_id, l.layout_index, l.name, l.is_paper,
                    l.xcf_stored_len, l.encoder_version
             FROM xcad_layouts l
             INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
             INNER JOIN xcad_documents d ON d.doc_id = r.doc_id
             WHERE l.conversion_state = 'ready' AND l.encoder_version < ?1
             ORDER BY d.created_at_ms ASC, r.rev_id ASC, l.layout_index ASC",
        )?;
        let rows = stmt.query_map(params![target_version], map_outdated_row)?;
        let out = collect_outdated_revisions(rows)?;
        Ok(out)
    }

    /// Fetches outdated `'ready'` layouts for a specific `rev_id` (`encoder_version < target_version`).
    pub fn get_outdated_encoder_revision(
        &self,
        rev_id: &str,
        target_version: i64,
    ) -> Result<Option<OutdatedRevisionRecord>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let mut stmt = conn.prepare(
            "SELECT r.doc_id, r.rev_id, d.title, r.source_format,
                    r.source_vol_seq, r.source_offset, r.source_stored_len,
                    l.layout_id, l.layout_index, l.name, l.is_paper,
                    l.xcf_stored_len, l.encoder_version
             FROM xcad_layouts l
             INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
             INNER JOIN xcad_documents d ON d.doc_id = r.doc_id
             WHERE r.rev_id = ?1 AND l.conversion_state = 'ready' AND l.encoder_version < ?2
             ORDER BY l.layout_index ASC",
        )?;
        let mut list = collect_outdated_revisions(
            stmt.query_map(params![rev_id, target_version], map_outdated_row)?,
        )?;
        Ok(list.pop())
    }

    /// Lists all tile records belonging to `(doc_id, layout_id)`, ordered by `tile_id ASC`.
    pub fn list_tiles_for_layout(
        &self,
        doc_id: &str,
        layout_id: &str,
    ) -> Result<Option<(LayoutRecord, Vec<LayoutTileRecord>)>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let layout = conn
            .query_row(
                "SELECT l.layout_id, l.rev_id, l.layout_index, l.name, l.is_paper,
                        l.xcf_vol_seq, l.xcf_offset, l.xcf_stored_len, l.xcf_raw_len,
                        l.etag, l.prim_count,
                        l.xcf_mode, l.tile_count, l.conversion_state, l.layout_generation,
                        l.search_vol_seq, l.search_offset, l.search_stored_len, l.search_raw_len,
                        l.search_etag, l.encoder_version
                 FROM xcad_layouts l
                 INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
                 WHERE r.doc_id = ?1 AND l.layout_id = ?2",
                params![doc_id, layout_id],
                map_layout_row,
            )
            .optional()?;
        let Some(layout) = layout else {
            return Ok(None);
        };

        let mut stmt = conn.prepare(
            "SELECT layout_id, tile_id, rev_id, hilbert_code,
                    bbox_min_x, bbox_min_y, bbox_max_x, bbox_max_y,
                    xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len,
                    etag_xxh3, prim_count, state
             FROM xcad_layout_tiles
             WHERE layout_id = ?1
             ORDER BY tile_id ASC",
        )?;
        let rows = stmt.query_map(params![layout_id], map_tile_row)?;
        let mut tiles = Vec::new();
        for row in rows {
            tiles.push(row?);
        }
        Ok(Some((layout, tiles)))
    }

    /// Fetches a single tile verifying ownership by `(doc_id, layout_id)`.
    pub fn get_tile_for_document(
        &self,
        doc_id: &str,
        layout_id: &str,
        tile_id: u16,
    ) -> Result<Option<(LayoutRecord, LayoutTileRecord)>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let layout = conn
            .query_row(
                "SELECT l.layout_id, l.rev_id, l.layout_index, l.name, l.is_paper,
                        l.xcf_vol_seq, l.xcf_offset, l.xcf_stored_len, l.xcf_raw_len,
                        l.etag, l.prim_count,
                        l.xcf_mode, l.tile_count, l.conversion_state, l.layout_generation,
                        l.search_vol_seq, l.search_offset, l.search_stored_len, l.search_raw_len,
                        l.search_etag, l.encoder_version
                 FROM xcad_layouts l
                 INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
                 WHERE r.doc_id = ?1 AND l.layout_id = ?2",
                params![doc_id, layout_id],
                map_layout_row,
            )
            .optional()?;
        let Some(layout) = layout else {
            return Ok(None);
        };

        let tile = conn
            .query_row(
                "SELECT layout_id, tile_id, rev_id, hilbert_code,
                        bbox_min_x, bbox_min_y, bbox_max_x, bbox_max_y,
                        xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len,
                        etag_xxh3, prim_count, state
                 FROM xcad_layout_tiles
                 WHERE layout_id = ?1 AND tile_id = ?2",
                params![layout_id, i64::from(tile_id)],
                map_tile_row,
            )
            .optional()?;
        Ok(tile.map(|t| (layout, t)))
    }

    /// Scans for layouts stuck in `conversion_state = 'building'` or carrying any `'building'` tile.
    pub fn list_incomplete_layouts(&self) -> Result<Vec<IncompleteLayoutRecord>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let mut stmt = conn.prepare(
            "SELECT r.doc_id, r.rev_id, l.layout_id, l.layout_index, l.name, l.is_paper,
                    r.source_vol_seq, r.source_offset, r.source_stored_len, r.source_format,
                    d.title
             FROM xcad_layouts l
             INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
             INNER JOIN xcad_documents d ON d.doc_id = r.doc_id
             WHERE l.conversion_state = 'building'
                OR EXISTS (
                    SELECT 1 FROM xcad_layout_tiles t
                    WHERE t.layout_id = l.layout_id AND t.state = 'building'
                )
                OR (
                    l.conversion_state = 'ready'
                    AND r.source_format != 'xcf'
                    AND l.search_vol_seq = 0
                    AND l.search_etag != 'failed'
                )
             ORDER BY d.created_at_ms ASC, l.layout_index ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(IncompleteLayoutRecord {
                doc_id: row.get(0)?,
                rev_id: row.get(1)?,
                layout_id: row.get(2)?,
                layout_index: row.get(3)?,
                name: row.get(4)?,
                is_paper: row.get::<_, i64>(5)? != 0,
                source_vol_seq: row.get::<_, i64>(6)? as u32,
                source_offset: row.get::<_, i64>(7)? as u64,
                source_stored_len: row.get::<_, i64>(8)? as u64,
                source_format: row.get(9)?,
                title: row.get(10)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Looks up a content-addressed raster asset globally by `asset_hash64` (used for storage dedup).
    pub fn get_raster_asset_by_hash(
        &self,
        asset_hash64: u64,
    ) -> Result<Option<RasterAssetRecord>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let rec = conn
            .query_row(
                "SELECT asset_hash64, mime_type, width, height, vol_seq, offset, stored_len
                 FROM xcad_raster_assets
                 WHERE asset_hash64 = ?1",
                params![u64_to_sql_i64(asset_hash64)],
                map_raster_asset_row,
            )
            .optional()?;
        Ok(rec)
    }

    /// Atomically upserts raster assets and binds `(rev_id, normalized_basename) -> asset_hash64`
    /// without mutating any layout or XCF slice metadata.
    pub fn upsert_raster_assets_and_refs(
        &self,
        rev_id: &str,
        assets: &[RasterAssetRecord],
        refs: &[(String, u64)],
    ) -> Result<(), StorageError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for asset in assets {
            insert_raster_asset_row(&tx, asset)?;
        }
        for (basename, hash64) in refs {
            let hash_i64 = u64_to_sql_i64(*hash64);
            tx.execute(
                "INSERT OR REPLACE INTO xcad_rev_raster_refs (rev_id, normalized_basename, asset_hash64)
                 VALUES (?1, ?2, ?3)",
                params![rev_id, basename, hash_i64],
            )?;
            // Append-only authorization set keeps previously embedded IMG0 hashes reachable
            // even after a basename is rebound to a newer image in Stage 2.
            tx.execute(
                "INSERT OR IGNORE INTO xcad_rev_raster_access (rev_id, asset_hash64)
                 VALUES (?1, ?2)",
                params![rev_id, hash_i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Fetches a raster asset ONLY if a revision of `doc_id` is authorized for `asset_hash64`
    /// via `xcad_rev_raster_access` (prevents cross-document IDOR enumeration while preserving
    /// access to immutable `IMG0.asset_hash64` hashes after basename rebinding).
    pub fn get_raster_asset_for_document(
        &self,
        doc_id: &str,
        asset_hash64: u64,
    ) -> Result<Option<RasterAssetRecord>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let rec = conn
            .query_row(
                "SELECT a.asset_hash64, a.mime_type, a.width, a.height,
                        a.vol_seq, a.offset, a.stored_len
                 FROM xcad_raster_assets a
                 INNER JOIN xcad_rev_raster_access ra ON ra.asset_hash64 = a.asset_hash64
                 INNER JOIN xcad_revisions r ON r.rev_id = ra.rev_id
                 WHERE r.doc_id = ?1 AND a.asset_hash64 = ?2
                 LIMIT 1",
                params![doc_id, u64_to_sql_i64(asset_hash64)],
                map_raster_asset_row,
            )
            .optional()?;
        Ok(rec)
    }

    /// Returns all `normalized_basename -> asset_hash64` bindings for a revision.
    pub fn get_raster_bindings_for_revision(
        &self,
        rev_id: &str,
    ) -> Result<BTreeMap<String, u64>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let mut stmt = conn.prepare(
            "SELECT normalized_basename, asset_hash64
             FROM xcad_rev_raster_refs
             WHERE rev_id = ?1
             ORDER BY normalized_basename ASC",
        )?;
        let rows = stmt.query_map(params![rev_id], |row| {
            let name: String = row.get(0)?;
            let raw_hash: i64 = row.get(1)?;
            Ok((name, sql_i64_to_u64(raw_hash)))
        })?;
        let mut map = BTreeMap::new();
        for item in rows {
            let (k, v) = item?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// Returns all sorted normalized raster basenames referenced by CAD `IMAGEDEF`s for a revision.
    pub fn get_expected_rasters_for_revision(
        &self,
        rev_id: &str,
    ) -> Result<Vec<String>, StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_conn"))?;
        let mut stmt = conn.prepare(
            "SELECT normalized_basename
             FROM xcad_rev_expected_rasters
             WHERE rev_id = ?1
             ORDER BY normalized_basename ASC",
        )?;
        let rows = stmt.query_map(params![rev_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }
}

fn insert_tile_row(
    tx: &rusqlite::Transaction<'_>,
    tile: &NewLayoutTileInput,
) -> Result<(), StorageError> {
    tx.execute(
        "INSERT OR REPLACE INTO xcad_layout_tiles (
            layout_id, tile_id, rev_id, hilbert_code,
            bbox_min_x, bbox_min_y, bbox_max_x, bbox_max_y,
            xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len,
            etag_xxh3, prim_count, state
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            tile.layout_id,
            i64::from(tile.tile_id),
            tile.rev_id,
            i64::from(tile.hilbert_code),
            f64::from(tile.bbox_rte[0]),
            f64::from(tile.bbox_rte[1]),
            f64::from(tile.bbox_rte[2]),
            f64::from(tile.bbox_rte[3]),
            i64::from(tile.xcf_vol_seq),
            i64::try_from(tile.xcf_offset).unwrap_or(i64::MAX),
            i64::try_from(tile.xcf_stored_len).unwrap_or(i64::MAX),
            i64::try_from(tile.xcf_raw_len).unwrap_or(i64::MAX),
            u64_to_sql_i64(tile.etag_xxh3),
            i64::from(tile.prim_count),
            tile.state,
        ],
    )?;
    Ok(())
}

fn insert_raster_asset_row(
    tx: &rusqlite::Transaction<'_>,
    asset: &RasterAssetRecord,
) -> Result<(), StorageError> {
    tx.execute(
        "INSERT OR IGNORE INTO xcad_raster_assets (
            asset_hash64, mime_type, width, height, vol_seq, offset, stored_len
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            u64_to_sql_i64(asset.asset_hash64),
            asset.mime_type,
            i64::from(asset.width),
            i64::from(asset.height),
            i64::from(asset.vol_seq),
            i64::try_from(asset.offset).unwrap_or(i64::MAX),
            i64::try_from(asset.stored_len).unwrap_or(i64::MAX),
        ],
    )?;
    Ok(())
}

fn map_tile_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LayoutTileRecord> {
    Ok(LayoutTileRecord {
        layout_id: row.get(0)?,
        tile_id: row.get::<_, i64>(1)? as u16,
        rev_id: row.get(2)?,
        hilbert_code: row.get::<_, i64>(3)? as u32,
        bbox_rte: [
            row.get::<_, f64>(4)? as f32,
            row.get::<_, f64>(5)? as f32,
            row.get::<_, f64>(6)? as f32,
            row.get::<_, f64>(7)? as f32,
        ],
        xcf_vol_seq: row.get::<_, i64>(8)? as u32,
        xcf_offset: row.get::<_, i64>(9)? as u64,
        xcf_stored_len: row.get::<_, i64>(10)? as u64,
        xcf_raw_len: row.get::<_, i64>(11)? as u64,
        etag_xxh3: sql_i64_to_u64(row.get::<_, i64>(12)?),
        prim_count: row.get::<_, i64>(13)? as u32,
        state: row.get(14)?,
    })
}

fn map_raster_asset_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RasterAssetRecord> {
    Ok(RasterAssetRecord {
        asset_hash64: sql_i64_to_u64(row.get::<_, i64>(0)?),
        mime_type: row.get(1)?,
        width: row.get::<_, i64>(2)? as u32,
        height: row.get::<_, i64>(3)? as u32,
        vol_seq: row.get::<_, i64>(4)? as u32,
        offset: row.get::<_, i64>(5)? as u64,
        stored_len: row.get::<_, i64>(6)? as u64,
    })
}

fn map_layout_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LayoutRecord> {
    Ok(LayoutRecord {
        layout_id: row.get(0)?,
        rev_id: row.get(1)?,
        layout_index: row.get(2)?,
        name: row.get(3)?,
        is_paper: row.get::<_, i64>(4)? != 0,
        xcf_vol_seq: row.get::<_, i64>(5)? as u32,
        xcf_offset: row.get::<_, i64>(6)? as u64,
        xcf_stored_len: row.get::<_, i64>(7)? as u64,
        xcf_raw_len: row.get::<_, i64>(8)? as u64,
        etag: row.get(9)?,
        prim_count: row.get::<_, i64>(10)? as u32,
        xcf_mode: row.get::<_, i64>(11)? as u8,
        tile_count: row.get::<_, i64>(12)? as u32,
        conversion_state: row.get(13)?,
        layout_generation: row.get(14)?,
        search_vol_seq: row.get::<_, i64>(15)? as u32,
        search_offset: row.get::<_, i64>(16)? as u64,
        search_stored_len: row.get::<_, i64>(17)? as u64,
        search_raw_len: row.get::<_, i64>(18)? as u64,
        search_etag: row.get(19)?,
        encoder_version: row.get(20)?,
    })
}

type OutdatedRowTuple = (
    String,
    String,
    String,
    String,
    u32,
    u64,
    u64,
    OutdatedLayoutItem,
);

fn map_outdated_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<OutdatedRowTuple> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get::<_, i64>(4)? as u32,
        row.get::<_, i64>(5)? as u64,
        row.get::<_, i64>(6)? as u64,
        OutdatedLayoutItem {
            layout_id: row.get(7)?,
            layout_index: row.get(8)?,
            name: row.get(9)?,
            is_paper: row.get::<_, i64>(10)? != 0,
            xcf_stored_len: row.get::<_, i64>(11)? as u64,
            encoder_version: row.get(12)?,
        },
    ))
}

fn collect_outdated_revisions<I>(rows: I) -> Result<Vec<OutdatedRevisionRecord>, StorageError>
where
    I: Iterator<Item = rusqlite::Result<OutdatedRowTuple>>,
{
    let mut out: Vec<OutdatedRevisionRecord> = Vec::new();
    for item in rows {
        let (doc_id, rev_id, title, source_format, vol_seq, offset, stored_len, lay) = item?;
        if let Some(last) = out.last_mut() {
            if last.rev_id == rev_id {
                last.layouts.push(lay);
                continue;
            }
        }
        out.push(OutdatedRevisionRecord {
            doc_id,
            rev_id,
            title,
            source_format,
            source_vol_seq: vol_seq,
            source_offset: offset,
            source_stored_len: stored_len,
            layouts: vec![lay],
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn initializes_wal_and_roundtrips_document_revision_layout() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("xcad_meta.sqlite3");
        let repo = StorageRepo::open(&db_path).unwrap();

        assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
        assert_eq!(repo.journal_mode().unwrap().to_lowercase(), "wal");

        let doc = NewDocumentInput {
            doc_id: "doc-001".to_string(),
            title: "floorplan.dxf".to_string(),
            created_at_ms: 1_700_000_000_000,
        };
        let rev = NewRevisionInput {
            rev_id: "rev-001".to_string(),
            doc_id: "doc-001".to_string(),
            rev_no: 1,
            source_sha256: "abc123".to_string(),
            source_format: "dxf".to_string(),
            source_vol_seq: 1,
            source_offset: 0,
            source_stored_len: 512,
            status: "ready".to_string(),
            created_at_ms: 1_700_000_000_000,
        };
        let lay = NewLayoutInput {
            layout_id: "lay-001".to_string(),
            rev_id: "rev-001".to_string(),
            layout_index: 0,
            name: "Model".to_string(),
            is_paper: false,
            xcf_vol_seq: 1,
            xcf_offset: 0,
            xcf_stored_len: 256,
            xcf_raw_len: 512,
            etag: "deadbeef".to_string(),
            prim_count: 12,
        };

        repo.insert_document_bundle(&doc, &rev, &[lay]).unwrap();

        let list = repo.list_documents().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].doc_id, "doc-001");

        let detail = repo.get_document_detail("doc-001").unwrap().unwrap();
        assert_eq!(detail.document.title, "floorplan.dxf");
        assert_eq!(detail.revision.as_ref().unwrap().rev_no, 1);
        assert_eq!(detail.layouts.len(), 1);
        assert_eq!(detail.layouts[0].name, "Model");

        let found = repo
            .get_layout_for_document("doc-001", "lay-001")
            .unwrap()
            .unwrap();
        assert_eq!(found.etag, "deadbeef");
        assert!(repo
            .get_layout_for_document("doc-other", "lay-001")
            .unwrap()
            .is_none());
    }
}
