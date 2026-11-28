use crate::StorageError;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Frozen SQLite WAL schema version for xCAD M1a.
pub const XCAD_SCHEMA_VERSION: i64 = 1;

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

impl StorageRepo {
    /// Opens or creates the SQLite metadata database, configuring WAL mode and frozen `v1` schema.
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = db_path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute_batch(SCHEMA_V1_SQL)?;
        conn.execute(
            "INSERT OR IGNORE INTO xcad_schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![XCAD_SCHEMA_VERSION, now_epoch_ms()],
        )?;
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
                        xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len, etag, prim_count
                 FROM xcad_layouts
                 WHERE rev_id = ?1
                 ORDER BY layout_index ASC",
            )?;
            let rows = stmt.query_map(params![rev.rev_id], |row| {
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
                })
            })?;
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
                        l.etag, l.prim_count
                 FROM xcad_layouts l
                 INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
                 WHERE r.doc_id = ?1 AND l.layout_id = ?2",
                params![doc_id, layout_id],
                |row| {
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
                    })
                },
            )
            .optional()?;
        Ok(layout)
    }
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
