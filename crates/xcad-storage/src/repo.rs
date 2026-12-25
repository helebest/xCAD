use crate::pack::{PackStore, VolumeKind};
use crate::telemetry::DbTelemetry;
use crate::StorageError;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use unicode_normalization::UnicodeNormalization;
use xxhash_rust::xxh3::xxh3_64;

/// Current SQLite WAL schema version for xCAD (`v2`: progressive tiles, search index, and rasters).
pub const XCAD_SCHEMA_VERSION: i64 = 2;

/// Current XCF geometric encoder version (`13`: `ProxyGraphics` `0x26 Text2Unicode` GDI
/// TrueType `typeface`/`bold`/`italic` metadata propagation across all AEC/MEP proxy paths,
/// source-aware TrueType vs SHX detection with conservative extensionless mainstream family
/// coverage, Tier-2 calibrated `unitsPerEm / capHeight` ratios and 95-entry printable ASCII
/// per-mille advance tables for `Microsoft YaHei`, `Microsoft YaHei Light`, `DengXian`,
/// `DengXian Light`, and `Arial Narrow`; `12`: scale-invariant block text layout removing
/// `1e-4`/`1e-6` local text height floors, unified `STYLE.fixed_height` C1->C2->C3 inheritance
/// across DXF/DWG/ProxyGraphics/vectorizer, `MTEXT` `\A1`/`\A2` inline vertical alignment,
/// micro-scale `\p` auto-unit disambiguation, and relative local tolerances for `Aligned`/`Fit`,
/// tabs, and decorations; `11`: full 54-class standard ODA AEC/MEP parametric
/// coverage adding G1 Standalone Arch (9), G1 Dual-Mode MEP (6), G2 Shared-Kernel Derived (12)
/// including `CircleWall`/`PolyWall` opening cutouts, and G3 Non-Graphical Shells (7 ->
/// `EmptyBySpec`, zero extents pollution); `10`: 54-class `StandardAecClassKind` registry,
/// `$O(k)` `has_drawable_proxy_graphics` hybrid fast-path gate, non-obfuscated standard ODA
/// 3-stream zero-remainder kernel + Core 20 Arch/MEP parametric decoders, and multi-port
/// sub-reader `PipeFitting` support; `9`: pure-Rust `OLE2FRAME` `[MS-CFB]`/`[MS-WMF]`/
/// `[MS-EMF]`/`"WMFC"`/DIB-to-BMP offline rendering engine, `XCF1` Bit-7 `LITERAL_COLOR`
/// three-theme color protection, and automatic `VolumeKind::RASTER` embedded raster persistence;
/// `8` added keyhole inverted `SPATIAL_FILTER` unwrapping and finite `$XCLIPFRAME` isolation,
/// `HATCH flag = 33` multi-cycle extraction and open-gap rejection, `MTEXT` `\px`/`\p` paragraph
/// indent and tab-stop disambiguation, `AecMText` `align_mode 10..12` baseline anchoring and
/// exact `line_gap` spacing, and 5-port `PipeFitting` cross-flange/riser geometry; `7` added
/// `Sheet` schedule-table style-aware per-line cell text advance fitting after `%%` decoding,
/// `snapshot_doc.style_meta` propagation, and `Sheet` `EmHeight` text registration; `6` added
/// `MTEXT` inline `\F` / `primary,bigfont` SHX pair resolution without TrueType Cap-Height
/// inflation and Tier-2 standard Chinese BigFont compact fullwidth punctuation `80/127 H`
/// alignment; `5` added world-scale adaptive `SPLINE`/`CIRCLE`/`ARC`/`ELLIPSE` tessellation
/// with `$INSUNITS` mm scaling, block spline caching, `2000`-period dash guard, and Stage 8
/// post-`f32` RTE sliver elision with isolated `1-ULP` micro-entity nudging; `4` added
/// CJK/BigFont/GB-narrow & TrueType Cap-Height typography metrics).
pub const CURRENT_XCF_ENCODER_VERSION: i64 = 13;

/// Default number of read-only SQLite WAL connections in `StorageRepo`'s read pool.
pub const DEFAULT_READ_POOL_SIZE: usize = 16;

const PREPARED_STMT_CACHE_CAPACITY: usize = 64;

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
    source_raw_len INTEGER,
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

const SCHEMA_M4_COLLAB_TABLES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS xcad_review_snapshots (
    snapshot_hash64 INTEGER PRIMARY KEY,
    mime_type TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    vol_seq INTEGER NOT NULL,
    offset INTEGER NOT NULL,
    stored_len INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS xcad_doc_snapshot_access (
    doc_id TEXT NOT NULL REFERENCES xcad_documents(doc_id) ON DELETE CASCADE,
    snapshot_hash64 INTEGER NOT NULL REFERENCES xcad_review_snapshots(snapshot_hash64),
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY(doc_id, snapshot_hash64)
);

CREATE TABLE IF NOT EXISTS xcad_annotations (
    annotation_id TEXT PRIMARY KEY,
    doc_id TEXT NOT NULL REFERENCES xcad_documents(doc_id) ON DELETE CASCADE,
    created_rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
    anchored_rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
    layout_name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN (
        'text', 'leader-arrow', 'leader-ortho',
        'rev-cloud-rect', 'rev-cloud-poly', 'rev-cloud-leader',
        'line', 'arrow', 'polyline',
        'rect', 'circle', 'ellipse', 'polygon',
        'highlighter', 'freehand', 'stamp', 'photo-pin'
    )),
    anchor_mode TEXT NOT NULL CHECK (anchor_mode IN ('entity', 'manual_wcs')),
    entity_handle INTEGER NOT NULL DEFAULT 0,
    viewport_id INTEGER NOT NULL DEFAULT 0,
    entity_geom_hash32 INTEGER NOT NULL DEFAULT 0,
    entity_bbox_wcs_json TEXT,
    anchor_wcs_json TEXT NOT NULL,
    geometry_json TEXT NOT NULL,
    style_json TEXT NOT NULL,
    content_text TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN ('open', 'replied', 'resolved', 'closed', 'reopened')),
    severity TEXT NOT NULL CHECK (severity IN ('info', 'minor', 'major', 'critical')),
    assignee TEXT NOT NULL DEFAULT '',
    author_sub TEXT NOT NULL,
    author_name TEXT NOT NULL,
    author_role TEXT NOT NULL,
    snapshot_hash64 INTEGER REFERENCES xcad_review_snapshots(snapshot_hash64),
    item_rev INTEGER NOT NULL DEFAULT 1,
    field_revs_json TEXT NOT NULL,
    deleted_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    attachments_json TEXT NOT NULL DEFAULT '[]',
    CHECK (anchor_mode != 'entity' OR entity_handle != 0)
);

CREATE INDEX IF NOT EXISTS idx_xcad_annotations_doc_layout
    ON xcad_annotations(doc_id, layout_name, deleted_at_ms);

CREATE INDEX IF NOT EXISTS idx_xcad_annotations_doc_created
    ON xcad_annotations(doc_id, deleted_at_ms, created_at_ms ASC, annotation_id ASC);

CREATE TABLE IF NOT EXISTS xcad_annotation_replies (
    reply_id TEXT PRIMARY KEY,
    annotation_id TEXT NOT NULL REFERENCES xcad_annotations(annotation_id) ON DELETE CASCADE,
    author_sub TEXT NOT NULL,
    author_name TEXT NOT NULL,
    author_role TEXT NOT NULL,
    body TEXT NOT NULL,
    status_transition TEXT CHECK (
        status_transition IS NULL
        OR status_transition IN ('open', 'replied', 'resolved', 'closed', 'reopened')
    ),
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_xcad_annotation_replies_ann_time
    ON xcad_annotation_replies(annotation_id, created_at_ms ASC, reply_id ASC);

CREATE TABLE IF NOT EXISTS xcad_bookmarks (
    bookmark_id TEXT PRIMARY KEY,
    doc_id TEXT NOT NULL REFERENCES xcad_documents(doc_id) ON DELETE CASCADE,
    layout_name TEXT NOT NULL,
    title TEXT NOT NULL,
    bbox_wcs_json TEXT NOT NULL,
    author_name TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_xcad_bookmarks_doc_layout
    ON xcad_bookmarks(doc_id, layout_name, created_at_ms DESC, bookmark_id ASC);
"#;

const SCHEMA_CONVERSIONS_TABLES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS xcad_conversion_jobs (
    job_id TEXT PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed')),
    scope TEXT NOT NULL CHECK (scope IN ('single', 'all')),
    requested_layout TEXT,
    include_search INTEGER NOT NULL DEFAULT 1,
    notify_url TEXT,
    ext_data TEXT,
    source_filename TEXT NOT NULL,
    source_format TEXT NOT NULL DEFAULT '',
    source_vol_seq INTEGER NOT NULL DEFAULT 0,
    source_offset INTEGER NOT NULL DEFAULT 0,
    source_stored_len INTEGER NOT NULL DEFAULT 0,
    error_message TEXT,
    created_at_ms INTEGER NOT NULL,
    started_at_ms INTEGER,
    finished_at_ms INTEGER
);

CREATE TABLE IF NOT EXISTS xcad_conversion_artifacts (
    artifact_id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES xcad_conversion_jobs(job_id) ON DELETE CASCADE,
    layout_index INTEGER NOT NULL,
    layout_nick_name TEXT NOT NULL,
    layout_global_name TEXT NOT NULL,
    layout_handle_hex TEXT NOT NULL,
    is_paper INTEGER NOT NULL DEFAULT 0,
    xcf_mode TEXT NOT NULL,
    encoder_version INTEGER NOT NULL,
    prim_count INTEGER NOT NULL DEFAULT 0,
    tile_count INTEGER NOT NULL DEFAULT 0,
    inline_raster_count INTEGER NOT NULL DEFAULT 0,
    search_run_count INTEGER NOT NULL DEFAULT 0,
    byte_len INTEGER NOT NULL,
    etag TEXT NOT NULL,
    pack_vol_seq INTEGER NOT NULL,
    pack_offset INTEGER NOT NULL,
    pack_stored_len INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(job_id, layout_index)
);

CREATE INDEX IF NOT EXISTS idx_xcad_conversion_artifacts_job
    ON xcad_conversion_artifacts(job_id, layout_index ASC);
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

/// Normalizes a CAD layout name using Unicode NFC + outer whitespace trimming.
#[must_use]
pub fn normalize_layout_name(raw: &str) -> String {
    raw.trim().nfc().collect()
}

/// Formats a 64-bit unsigned integer (handle or XXH3-64 hash) as a fixed 16-char lowercase hex string.
#[must_use]
pub fn format_u64_hex(val: u64) -> String {
    format!("{val:016x}")
}

/// Parses a 1..=16 character hexadecimal string into a `u64`.
#[must_use]
pub fn parse_u64_hex(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(trimmed, 16).ok()
}

/// Stable cursor-paginated page of documents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPage {
    pub items: Vec<DocumentSummary>,
    pub next_cursor: Option<String>,
}

/// Content-addressed review snapshot stored in `VolumeKind::ReviewMedia (vol=3)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewSnapshotRecord {
    pub snapshot_hash64: u64,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub vol_seq: u32,
    pub offset: u64,
    pub stored_len: u64,
}

/// Persisted viewport bookmark (`xcad_bookmarks`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkRecord {
    pub bookmark_id: String,
    pub doc_id: String,
    pub layout_name: String,
    pub title: String,
    pub bbox_wcs_json: String,
    pub author_name: String,
    pub created_at_ms: i64,
}

/// Input payload for creating a viewport bookmark.
#[derive(Clone, Debug)]
pub struct NewBookmarkInput {
    pub bookmark_id: String,
    pub doc_id: String,
    pub layout_name: String,
    pub title: String,
    pub bbox_wcs_json: String,
    pub author_name: String,
    pub created_at_ms: i64,
}

/// Strictly 17 canonical parametric annotation kinds supported by xCAD.
pub const ANNOTATION_KINDS: [&str; 17] = [
    "text",
    "leader-arrow",
    "leader-ortho",
    "rev-cloud-rect",
    "rev-cloud-poly",
    "rev-cloud-leader",
    "line",
    "arrow",
    "polyline",
    "rect",
    "circle",
    "ellipse",
    "polygon",
    "highlighter",
    "freehand",
    "stamp",
    "photo-pin",
];

/// Per-field-group revision vector for 7-group optimistic concurrency merging (`P-15`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationFieldRevs {
    pub geometry: i64,
    pub style: i64,
    pub content_text: i64,
    pub status: i64,
    pub severity: i64,
    pub assignee: i64,
    pub snapshot: i64,
}

impl AnnotationFieldRevs {
    #[must_use]
    pub const fn initial(rev: i64) -> Self {
        Self {
            geometry: rev,
            style: rev,
            content_text: rev,
            status: rev,
            severity: rev,
            assignee: rev,
            snapshot: rev,
        }
    }
}

/// Atomic same-revision encoder upgrade migration for an entity-anchored annotation.
#[derive(Clone, Debug)]
pub struct AnnotationEncoderMigration {
    pub annotation_id: String,
    pub anchored_rev_id: String,
    pub expected_item_rev: i64,
    pub new_geom_hash32: u32,
    pub new_bbox_wcs_json: String,
}

/// Persisted CAD review annotation (`xcad_annotations`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationRecord {
    pub annotation_id: String,
    pub doc_id: String,
    pub created_rev_id: String,
    pub anchored_rev_id: String,
    pub layout_name: String,
    pub kind: String,
    pub anchor_mode: String,
    pub entity_handle: u64,
    pub viewport_id: u8,
    pub entity_geom_hash32: u32,
    pub entity_bbox_wcs_json: Option<String>,
    pub anchor_wcs_json: String,
    pub geometry_json: String,
    pub style_json: String,
    pub content_text: String,
    pub status: String,
    pub severity: String,
    pub assignee: String,
    pub author_sub: String,
    pub author_name: String,
    pub author_role: String,
    pub snapshot_hash64: Option<u64>,
    pub attachments_json: String,
    pub item_rev: i64,
    pub field_revs: AnnotationFieldRevs,
    pub deleted_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Persisted reply on an annotation thread (`xcad_annotation_replies`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationReplyRecord {
    pub reply_id: String,
    pub annotation_id: String,
    pub author_sub: String,
    pub author_name: String,
    pub author_role: String,
    pub body: String,
    pub status_transition: Option<String>,
    pub created_at_ms: i64,
}

/// Input payload for creating a new annotation.
#[derive(Clone, Debug)]
pub struct NewAnnotationInput {
    pub annotation_id: String,
    pub doc_id: String,
    pub created_rev_id: String,
    pub layout_name: String,
    pub kind: String,
    pub anchor_mode: String,
    pub entity_handle: u64,
    pub viewport_id: u8,
    pub entity_geom_hash32: u32,
    pub entity_bbox_wcs_json: Option<String>,
    pub anchor_wcs_json: String,
    pub geometry_json: String,
    pub style_json: String,
    pub content_text: String,
    pub status: String,
    pub severity: String,
    pub assignee: String,
    pub author_sub: String,
    pub author_name: String,
    pub author_role: String,
    pub snapshot_hash64: Option<u64>,
    pub attachments_json: String,
    pub created_at_ms: i64,
}

/// Field-level partial patch for `patch_annotation_optimistic`.
#[derive(Clone, Debug, Default)]
pub struct AnnotationPatchInput {
    pub geometry_json: Option<String>,
    pub anchor_wcs_json: Option<String>,
    pub entity_bbox_wcs_json: Option<Option<String>>,
    pub style_json: Option<String>,
    pub content_text: Option<String>,
    pub status: Option<String>,
    pub severity: Option<String>,
    pub assignee: Option<String>,
    pub snapshot_hash64: Option<Option<u64>>,
    pub attachments_json: Option<String>,
}

/// Input payload for appending a reply (with optional atomic status transition).
#[derive(Clone, Debug)]
pub struct NewAnnotationReplyInput {
    pub reply_id: String,
    pub author_sub: String,
    pub author_name: String,
    pub author_role: String,
    pub body: String,
    pub status_transition: Option<String>,
    pub base_rev: Option<i64>,
    pub created_at_ms: i64,
}

/// Outcome of an optimistic annotation mutation (`PATCH`, `reanchor`, or `soft_delete`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnnotationMutationOutcome {
    Updated(AnnotationRecord),
    NotFound,
    Deleted {
        latest: AnnotationRecord,
    },
    Conflict {
        latest: AnnotationRecord,
        conflicting_fields: Vec<String>,
    },
}

/// Persisted asynchronous external conversion job (`xcad_conversion_jobs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionJobRecord {
    pub job_id: String,
    pub status: String,
    pub scope: String,
    pub requested_layout: Option<String>,
    pub include_search: bool,
    pub notify_url: Option<String>,
    pub ext_data: Option<String>,
    pub source_filename: String,
    pub source_format: String,
    pub source_vol_seq: u32,
    pub source_offset: u64,
    pub source_stored_len: u64,
    pub error_message: Option<String>,
    pub created_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
}

/// Input payload for inserting a queued external conversion job.
#[derive(Clone, Debug)]
pub struct NewConversionJobInput {
    pub job_id: String,
    pub scope: String,
    pub requested_layout: Option<String>,
    pub include_search: bool,
    pub notify_url: Option<String>,
    pub ext_data: Option<String>,
    pub source_filename: String,
    pub source_format: String,
    pub source_vol_seq: u32,
    pub source_offset: u64,
    pub source_stored_len: u64,
    pub created_at_ms: i64,
}

/// Persisted standalone `.xcf` artifact generated by an async conversion job (`xcad_conversion_artifacts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionArtifactRecord {
    pub artifact_id: String,
    pub job_id: String,
    pub layout_index: i64,
    pub layout_nick_name: String,
    pub layout_global_name: String,
    pub layout_handle_hex: String,
    pub is_paper: bool,
    pub xcf_mode: String,
    pub encoder_version: i64,
    pub prim_count: u32,
    pub tile_count: u32,
    pub inline_raster_count: u32,
    pub search_run_count: u32,
    pub byte_len: u64,
    pub etag: String,
    pub pack_vol_seq: u32,
    pub pack_offset: u64,
    pub pack_stored_len: u64,
    pub created_at_ms: i64,
}

/// Input payload for inserting a generated conversion artifact.
#[derive(Clone, Debug)]
pub struct NewConversionArtifactInput {
    pub artifact_id: String,
    pub job_id: String,
    pub layout_index: i64,
    pub layout_nick_name: String,
    pub layout_global_name: String,
    pub layout_handle_hex: String,
    pub is_paper: bool,
    pub xcf_mode: String,
    pub encoder_version: i64,
    pub prim_count: u32,
    pub tile_count: u32,
    pub inline_raster_count: u32,
    pub search_run_count: u32,
    pub byte_len: u64,
    pub etag: String,
    pub pack_vol_seq: u32,
    pub pack_offset: u64,
    pub pack_stored_len: u64,
    pub created_at_ms: i64,
}

/// Complete job record paired with its ordered artifacts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionJobDetail {
    pub job: ConversionJobRecord,
    pub artifacts: Vec<ConversionArtifactRecord>,
}

/// Outcome of appending an annotation reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyMutationOutcome {
    Added {
        annotation: AnnotationRecord,
        reply: AnnotationReplyRecord,
    },
    NotFound,
    Deleted {
        latest: AnnotationRecord,
    },
    Conflict {
        latest: AnnotationRecord,
        conflicting_fields: Vec<String>,
    },
}

/// Outcome of safely rolling back / deleting a single revision of a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteRevisionOutcome {
    Deleted,
    NotFound,
    LastRevision,
    ReferencedByAnnotations,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSummary {
    pub doc_id: String,
    pub title: String,
    pub latest_rev_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub thumbnail_hash64: Option<u64>,
    pub file_size_bytes: Option<u64>,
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
    pub file_size_bytes: Option<u64>,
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
    pub source_raw_len: Option<u64>,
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

/// Persisted `vol=2` slice locator for a single tile inside `mark_tiles_ready_batch_for_gen`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileReadySliceInput {
    pub tile_id: u16,
    pub vol_seq: u32,
    pub offset: u64,
    pub stored_len: u64,
    pub raw_len: u64,
    pub etag_xxh3: u64,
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

struct ReadPool {
    conns: Mutex<Vec<Connection>>,
    available: Condvar,
    capacity: usize,
}

impl ReadPool {
    fn checkout<'a>(
        &'a self,
        telemetry: &'a DbTelemetry,
    ) -> Result<ReadConnGuard<'a>, StorageError> {
        let wait_start = Instant::now();
        let mut guard = self
            .conns
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_read_pool"))?;
        let conn = loop {
            if let Some(c) = guard.pop() {
                break c;
            }
            guard = self
                .available
                .wait(guard)
                .map_err(|_| StorageError::LockPoisoned("sqlite_read_pool"))?;
        };
        drop(guard);
        let wait_us = u64::try_from(wait_start.elapsed().as_micros()).unwrap_or(u64::MAX);
        telemetry.read_lock_wait_us.record_us(wait_us);
        Ok(ReadConnGuard::Pooled {
            conn: Some(conn),
            pool: self,
            telemetry,
            exec_start: Instant::now(),
        })
    }
}

enum ReadConnGuard<'a> {
    Pooled {
        conn: Option<Connection>,
        pool: &'a ReadPool,
        telemetry: &'a DbTelemetry,
        exec_start: Instant,
    },
    WriterFallback {
        guard: MutexGuard<'a, Connection>,
        telemetry: &'a DbTelemetry,
        exec_start: Instant,
    },
}

impl Deref for ReadConnGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Pooled { conn, .. } => conn.as_ref().expect("pooled SQLite connection active"),
            Self::WriterFallback { guard, .. } => guard,
        }
    }
}

impl DerefMut for ReadConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Pooled { conn, .. } => conn.as_mut().expect("pooled SQLite connection active"),
            Self::WriterFallback { guard, .. } => guard,
        }
    }
}

impl Drop for ReadConnGuard<'_> {
    fn drop(&mut self) {
        match self {
            Self::Pooled {
                conn,
                pool,
                telemetry,
                exec_start,
            } => {
                let exec_us = u64::try_from(exec_start.elapsed().as_micros()).unwrap_or(u64::MAX);
                telemetry.read_exec_us.record_us(exec_us);
                if let Some(c) = conn.take() {
                    let mut guard = pool
                        .conns
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard.push(c);
                    drop(guard);
                    pool.available.notify_one();
                }
            }
            Self::WriterFallback {
                telemetry,
                exec_start,
                ..
            } => {
                let exec_us = u64::try_from(exec_start.elapsed().as_micros()).unwrap_or(u64::MAX);
                telemetry.read_exec_us.record_us(exec_us);
            }
        }
    }
}

struct WriteConnGuard<'a> {
    guard: MutexGuard<'a, Connection>,
    telemetry: &'a DbTelemetry,
    exec_start: Instant,
}

impl Deref for WriteConnGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl DerefMut for WriteConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

impl Drop for WriteConnGuard<'_> {
    fn drop(&mut self) {
        let exec_us = u64::try_from(self.exec_start.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.telemetry.write_exec_us.record_us(exec_us);
    }
}

/// Thread-safe SQLite WAL metadata repository with a dedicated writer connection and
/// concurrent read-only WAL connection pool.
type TileBatchWriteHook = Arc<dyn Fn() + Send + Sync>;

pub struct StorageRepo {
    // Declared before `writer` so all read-only WAL handles close prior to the writer handle
    // when dropped (ensures clean `-wal`/`-shm` file release on Windows).
    readers: Option<ReadPool>,
    writer: Mutex<Connection>,
    telemetry: Arc<DbTelemetry>,
    tile_batch_write_hook: Mutex<Option<TileBatchWriteHook>>,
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

    // Idempotently ensure `source_raw_len` exists on pre-existing `xcad_revisions` tables
    // while keeping `XCAD_SCHEMA_VERSION == 2` frozen for backward compatibility.
    {
        let mut has_source_raw_len = false;
        let mut stmt = tx.prepare("PRAGMA table_info(xcad_revisions)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for col in rows {
            if col? == "source_raw_len" {
                has_source_raw_len = true;
                break;
            }
        }
        drop(stmt);
        if !has_source_raw_len {
            tx.execute(
                "ALTER TABLE xcad_revisions ADD COLUMN source_raw_len INTEGER",
                [],
            )?;
        }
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

    // Idempotently ensure M4 collaboration tables exist while keeping `XCAD_SCHEMA_VERSION == 2`.
    tx.execute_batch(SCHEMA_M4_COLLAB_TABLES_SQL)?;
    // Idempotently ensure `thumbnail_hash64` exists on `xcad_documents` while keeping `XCAD_SCHEMA_VERSION == 2`.
    {
        let mut has_thumbnail_hash = false;
        let mut stmt = tx.prepare("PRAGMA table_info(xcad_documents)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for col in rows {
            if col? == "thumbnail_hash64" {
                has_thumbnail_hash = true;
                break;
            }
        }
        drop(stmt);
        if !has_thumbnail_hash {
            tx.execute(
                "ALTER TABLE xcad_documents ADD COLUMN thumbnail_hash64 INTEGER REFERENCES xcad_review_snapshots(snapshot_hash64)",
                [],
            )?;
        }
    }
    // Idempotently ensure `attachments_json` exists on pre-existing `xcad_annotations` tables.
    {
        let mut has_attachments = false;
        let mut stmt = tx.prepare("PRAGMA table_info(xcad_annotations)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for col in rows {
            if col? == "attachments_json" {
                has_attachments = true;
                break;
            }
        }
        drop(stmt);
        if !has_attachments {
            tx.execute(
                "ALTER TABLE xcad_annotations ADD COLUMN attachments_json TEXT NOT NULL DEFAULT '[]'",
                [],
            )?;
        }
    }
    // Idempotently ensure external async conversion job tables exist while keeping `XCAD_SCHEMA_VERSION == 2`.
    tx.execute_batch(SCHEMA_CONVERSIONS_TABLES_SQL)?;

    tx.commit()?;

    // Upgrade pre-existing 16-kind `CHECK (kind IN (...))` constraint on `xcad_annotations`
    // to allow the 17th kind (`photo-pin`) without bumping `XCAD_SCHEMA_VERSION`.
    let annotations_ddl: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'xcad_annotations'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(ddl) = annotations_ddl {
        if !ddl.contains("'photo-pin'") {
            conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
            let rebuild_res = (|| -> rusqlite::Result<()> {
                let rtx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                rtx.execute_batch(
                    "CREATE TABLE xcad_annotations_v17 (
                        annotation_id TEXT PRIMARY KEY,
                        doc_id TEXT NOT NULL REFERENCES xcad_documents(doc_id) ON DELETE CASCADE,
                        created_rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
                        anchored_rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
                        layout_name TEXT NOT NULL,
                        kind TEXT NOT NULL CHECK (kind IN (
                            'text', 'leader-arrow', 'leader-ortho',
                            'rev-cloud-rect', 'rev-cloud-poly', 'rev-cloud-leader',
                            'line', 'arrow', 'polyline',
                            'rect', 'circle', 'ellipse', 'polygon',
                            'highlighter', 'freehand', 'stamp', 'photo-pin'
                        )),
                        anchor_mode TEXT NOT NULL CHECK (anchor_mode IN ('entity', 'manual_wcs')),
                        entity_handle INTEGER NOT NULL DEFAULT 0,
                        viewport_id INTEGER NOT NULL DEFAULT 0,
                        entity_geom_hash32 INTEGER NOT NULL DEFAULT 0,
                        entity_bbox_wcs_json TEXT,
                        anchor_wcs_json TEXT NOT NULL,
                        geometry_json TEXT NOT NULL,
                        style_json TEXT NOT NULL,
                        content_text TEXT NOT NULL DEFAULT '',
                        status TEXT NOT NULL CHECK (status IN ('open', 'replied', 'resolved', 'closed', 'reopened')),
                        severity TEXT NOT NULL CHECK (severity IN ('info', 'minor', 'major', 'critical')),
                        assignee TEXT NOT NULL DEFAULT '',
                        author_sub TEXT NOT NULL,
                        author_name TEXT NOT NULL,
                        author_role TEXT NOT NULL,
                        snapshot_hash64 INTEGER REFERENCES xcad_review_snapshots(snapshot_hash64),
                        item_rev INTEGER NOT NULL DEFAULT 1,
                        field_revs_json TEXT NOT NULL,
                        deleted_at_ms INTEGER,
                        created_at_ms INTEGER NOT NULL,
                        updated_at_ms INTEGER NOT NULL,
                        attachments_json TEXT NOT NULL DEFAULT '[]',
                        CHECK (anchor_mode != 'entity' OR entity_handle != 0)
                    );
                    INSERT INTO xcad_annotations_v17 (
                        annotation_id, doc_id, created_rev_id, anchored_rev_id, layout_name,
                        kind, anchor_mode, entity_handle, viewport_id, entity_geom_hash32,
                        entity_bbox_wcs_json, anchor_wcs_json, geometry_json, style_json,
                        content_text, status, severity, assignee,
                        author_sub, author_name, author_role,
                        snapshot_hash64, item_rev, field_revs_json,
                        deleted_at_ms, created_at_ms, updated_at_ms, attachments_json
                    )
                    SELECT
                        annotation_id, doc_id, created_rev_id, anchored_rev_id, layout_name,
                        kind, anchor_mode, entity_handle, viewport_id, entity_geom_hash32,
                        entity_bbox_wcs_json, anchor_wcs_json, geometry_json, style_json,
                        content_text, status, severity, assignee,
                        author_sub, author_name, author_role,
                        snapshot_hash64, item_rev, field_revs_json,
                        deleted_at_ms, created_at_ms, updated_at_ms, attachments_json
                    FROM xcad_annotations;
                    DROP TABLE xcad_annotations;
                    ALTER TABLE xcad_annotations_v17 RENAME TO xcad_annotations;
                    CREATE INDEX IF NOT EXISTS idx_xcad_annotations_doc_layout
                        ON xcad_annotations(doc_id, layout_name, deleted_at_ms);
                    CREATE INDEX IF NOT EXISTS idx_xcad_annotations_doc_created
                        ON xcad_annotations(doc_id, deleted_at_ms, created_at_ms ASC, annotation_id ASC);",
                )?;
                rtx.commit()?;
                Ok(())
            })();
            let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
            rebuild_res?;
        }
    }
    Ok(())
}

enum ReaderOpenSpec<'a> {
    FilePath(&'a Path),
    Uri(std::path::PathBuf),
}

struct ClassifiedSqliteTarget<'a> {
    ensure_parent_dir: Option<std::path::PathBuf>,
    reader_target: Option<ReaderOpenSpec<'a>>,
}

fn split_once_byte(slice: &[u8], delim: u8) -> Option<(&[u8], &[u8])> {
    let pos = slice.iter().position(|&b| b == delim)?;
    Some((&slice[..pos], &slice[pos + 1..]))
}

fn percent_decode_uri_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%' && idx + 2 < bytes.len() {
            let hi = (bytes[idx + 1] as char).to_digit(16);
            let lo = (bytes[idx + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                let value = ((h << 4) | l) as u8;
                if value == 0 {
                    // SQLite ignores the rest of this URI component after %00.
                    break;
                }
                out.push(value);
                idx += 3;
                continue;
            }
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    out
}

fn path_raw_uri_bytes(path: &Path) -> Option<&[u8]> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(path.as_os_str().as_bytes())
    }
    #[cfg(not(unix))]
    {
        path.to_str().map(str::as_bytes)
    }
}

fn bytes_to_path_buf(bytes: Vec<u8>) -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(std::path::PathBuf::from(OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes).ok().map(std::path::PathBuf::from)
    }
}

fn connection_has_backing_file(conn: &Connection) -> bool {
    let Ok(mut stmt) = conn.prepare("PRAGMA database_list;") else {
        return false;
    };
    let Ok(mut rows) = stmt.query([]) else {
        return false;
    };
    while let Ok(Some(row)) = rows.next() {
        let is_main = row
            .get_ref(1)
            .ok()
            .and_then(|v| v.as_bytes().ok())
            .is_some_and(|name| name == b"main");
        if is_main {
            return row
                .get_ref(2)
                .ok()
                .and_then(|v| v.as_bytes().ok())
                .is_some_and(|file_bytes| !file_bytes.is_empty());
        }
    }
    false
}

fn classify_sqlite_open_target(path: &Path) -> ClassifiedSqliteTarget<'_> {
    if path.as_os_str().is_empty() || path.as_os_str() == ":memory:" {
        return ClassifiedSqliteTarget {
            ensure_parent_dir: None,
            reader_target: None,
        };
    }

    if let Some(after_scheme) = path_raw_uri_bytes(path).and_then(|b| b.strip_prefix(b"file:")) {
        let (before_frag, frag_opt) = match split_once_byte(after_scheme, b'#') {
            Some((b, f)) => (b, Some(f)),
            None => (after_scheme, None),
        };
        let (uri_path, query_opt) = match split_once_byte(before_frag, b'?') {
            Some((p, q)) => (p, Some(q)),
            None => (before_frag, None),
        };
        let last_mode = query_opt.and_then(|q| {
            q.rsplit(|&b| b == b'&').find_map(|kv| {
                let (key, value) = split_once_byte(kv, b'=')?;
                (percent_decode_uri_bytes(key) == b"mode").then(|| percent_decode_uri_bytes(value))
            })
        });
        if uri_path.is_empty()
            || percent_decode_uri_bytes(uri_path) == b":memory:"
            || last_mode.as_deref() == Some(b"memory")
        {
            return ClassifiedSqliteTarget {
                ensure_parent_dir: None,
                reader_target: None,
            };
        }

        // SQLite recognizes the authority before it decodes percent escapes in the path.
        let local_uri_path = match uri_path.strip_prefix(b"//") {
            Some(rest) => {
                let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
                matches!(&rest[..end], b"" | b"localhost").then_some(&rest[end..])
            }
            None => Some(uri_path),
        };
        let ensure_parent_dir = local_uri_path
            .and_then(|raw| {
                let mut decoded = percent_decode_uri_bytes(raw);
                if cfg!(windows) && decoded.starts_with(b"/") && decoded.get(2) == Some(&b':') {
                    decoded.remove(0);
                }
                bytes_to_path_buf(decoded)
            })
            .and_then(|lp| {
                lp.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_path_buf)
            });

        let mut ro_uri = Vec::with_capacity(after_scheme.len() + 24);
        ro_uri.extend_from_slice(b"file:");
        ro_uri.extend_from_slice(uri_path);
        if let Some(q) = query_opt {
            ro_uri.push(b'?');
            for (idx, param) in q.split(|&b| b == b'&').enumerate() {
                if idx > 0 {
                    ro_uri.push(b'&');
                }
                match split_once_byte(param, b'=') {
                    Some((raw_k, raw_v)) => {
                        let k = percent_decode_uri_bytes(raw_k);
                        let v = percent_decode_uri_bytes(raw_v);
                        if k == b"mode" {
                            ro_uri.extend_from_slice(b"mode=ro");
                        } else if k == b"cache" && v == b"shared" {
                            // Open pooled WAL readers in private cache so an uncommitted write
                            // on a shared-cache writer never raises table-level SQLITE_LOCKED.
                            ro_uri.extend_from_slice(b"cache=private");
                        } else {
                            ro_uri.extend_from_slice(param);
                        }
                    }
                    None => ro_uri.extend_from_slice(param),
                }
            }
        }
        if let Some(frag) = frag_opt {
            ro_uri.push(b'#');
            ro_uri.extend_from_slice(frag);
        }

        return ClassifiedSqliteTarget {
            ensure_parent_dir,
            reader_target: bytes_to_path_buf(ro_uri).map(ReaderOpenSpec::Uri),
        };
    }

    let ensure_parent_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf);
    ClassifiedSqliteTarget {
        ensure_parent_dir,
        reader_target: Some(ReaderOpenSpec::FilePath(path)),
    }
}

/// Outcome of atomically rolling back a newly staged document under a rollback token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackDocumentOutcome {
    Deleted,
    NotFound,
    Conflict,
}

impl StorageRepo {
    /// Opens or creates the SQLite metadata database with `DEFAULT_READ_POOL_SIZE` (`16`)
    /// concurrent WAL read-only connections and one serialized writer connection.
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with_pool_size(db_path, DEFAULT_READ_POOL_SIZE)
    }

    /// Opens or creates the SQLite metadata database with an explicit WAL read-only pool size.
    ///
    /// Connection-private or non-file targets (`""`, `":memory:"`, `file::memory:`, and
    /// `file:...?mode=memory` URIs) or `read_pool_size == 0` automatically fall back to sharing
    /// the serialized writer connection; disk `file:` URIs rewrite `mode=rwc`/`mode=rw` to
    /// `mode=ro` when opening pooled read-only connections.
    pub fn open_with_pool_size(
        db_path: impl AsRef<Path>,
        read_pool_size: usize,
    ) -> Result<Self, StorageError> {
        let path = db_path.as_ref();
        let target = classify_sqlite_open_target(path);

        if let Some(ref parent_dir) = target.ensure_parent_dir {
            if !parent_dir.as_os_str().is_empty() {
                std::fs::create_dir_all(parent_dir)?;
            }
        }

        let writer_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut writer = Connection::open_with_flags(path, writer_flags)?;
        writer.busy_timeout(std::time::Duration::from_millis(5000))?;
        writer.set_prepared_statement_cache_capacity(PREPARED_STMT_CACHE_CAPACITY);

        // SQLite can return SQLITE_BUSY immediately (bypassing busy_timeout) when multiple
        // connections concurrently transition a DELETE-mode database to WAL or enter the
        // initial v1->v2 migration transaction; retry briefly on transient lock contention.
        const MAX_INIT_ATTEMPTS: usize = 25;
        let mut last_err: Option<rusqlite::Error> = None;
        for attempt in 0..MAX_INIT_ATTEMPTS {
            match init_and_migrate_conn(&mut writer) {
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

        // Inspect raw `PRAGMA database_list` filename bytes rather than `writer.path()` (`to_str()`)
        // so non-UTF-8 Unix disk filenames still populate the WAL read pool while temporary (`""`)
        // and in-memory DBs report empty filename bytes and fall back to `writer`.
        let writer_has_backing_file = connection_has_backing_file(&writer);
        if writer_has_backing_file {
            if let Some(ref parent_dir) = target.ensure_parent_dir {
                let _ = auto_backfill_source_raw_len_from_dir(&mut writer, parent_dir);
            }
        }
        let writer_is_wal = writer
            .query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
            .is_ok_and(|mode| mode.eq_ignore_ascii_case("wal"));
        let readers = match target.reader_target {
            Some(ref reader_spec)
                if writer_has_backing_file && writer_is_wal && read_pool_size > 0 =>
            {
                let mut conns = Vec::with_capacity(read_pool_size);
                for _ in 0..read_pool_size {
                    let rconn = match reader_spec {
                        ReaderOpenSpec::FilePath(p) => Connection::open_with_flags(
                            p,
                            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                        )?,
                        ReaderOpenSpec::Uri(ro_uri) => Connection::open_with_flags(
                            ro_uri,
                            OpenFlags::SQLITE_OPEN_READ_ONLY
                                | OpenFlags::SQLITE_OPEN_URI
                                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                        )?,
                    };
                    rconn.busy_timeout(std::time::Duration::from_millis(5000))?;
                    rconn.set_prepared_statement_cache_capacity(PREPARED_STMT_CACHE_CAPACITY);
                    rconn.execute_batch("PRAGMA query_only = ON;")?;
                    conns.push(rconn);
                }
                Some(ReadPool {
                    conns: Mutex::new(conns),
                    available: Condvar::new(),
                    capacity: read_pool_size,
                })
            }
            _ => None,
        };

        Ok(Self {
            readers,
            writer: Mutex::new(writer),
            telemetry: Arc::new(DbTelemetry::new()),
            tile_batch_write_hook: Mutex::new(None),
        })
    }

    /// Installs or clears an optional test synchronization hook invoked inside
    /// `mark_tiles_ready_batch_for_gen` while its `BEGIN IMMEDIATE` WAL write transaction
    /// is open and `StorageRepo`'s writer mutex is held.
    #[doc(hidden)]
    pub fn set_tile_batch_write_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut guard) = self.tile_batch_write_hook.lock() {
            *guard = hook;
        }
    }

    /// Executes `f` while holding `StorageRepo`'s serialized writer mutex and an active
    /// `BEGIN IMMEDIATE` transaction (rolled back on return unless committed inside `f`).
    #[doc(hidden)]
    pub fn with_uncommitted_immediate_write<T, F>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&rusqlite::Transaction<'_>) -> Result<T, StorageError>,
    {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        f(&tx)
    }

    /// Returns the number of dedicated WAL read-only connections in the pool (`0` when in-memory).
    #[must_use]
    pub fn read_pool_size(&self) -> usize {
        self.readers.as_ref().map_or(0, |p| p.capacity)
    }

    /// Returns a shared handle to the lock-free database latency telemetry.
    #[must_use]
    pub fn telemetry(&self) -> &Arc<DbTelemetry> {
        &self.telemetry
    }

    fn lock_read(&self) -> Result<ReadConnGuard<'_>, StorageError> {
        if let Some(ref pool) = self.readers {
            return pool.checkout(&self.telemetry);
        }
        let wait_start = Instant::now();
        let guard = self
            .writer
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_writer"))?;
        let wait_us = u64::try_from(wait_start.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.telemetry.read_lock_wait_us.record_us(wait_us);
        Ok(ReadConnGuard::WriterFallback {
            guard,
            telemetry: &self.telemetry,
            exec_start: Instant::now(),
        })
    }

    fn lock_write(&self) -> Result<WriteConnGuard<'_>, StorageError> {
        let wait_start = Instant::now();
        let guard = self
            .writer
            .lock()
            .map_err(|_| StorageError::LockPoisoned("sqlite_writer"))?;
        let wait_us = u64::try_from(wait_start.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.telemetry.write_lock_wait_us.record_us(wait_us);
        Ok(WriteConnGuard {
            guard,
            telemetry: &self.telemetry,
            exec_start: Instant::now(),
        })
    }

    /// Returns the highest applied schema migration version.
    pub fn schema_version(&self) -> Result<i64, StorageError> {
        let conn = self.lock_read()?;
        let ver: Option<i64> = conn.query_row(
            "SELECT MAX(version) FROM xcad_schema_migrations",
            [],
            |row| row.get(0),
        )?;
        Ok(ver.unwrap_or(0))
    }

    /// Returns the active SQLite `journal_mode` pragma string (expected `"wal"`).
    pub fn journal_mode(&self) -> Result<String, StorageError> {
        let conn = self.lock_read()?;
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
        let mut conn = self.lock_write()?;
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
                source_vol_seq, source_offset, source_stored_len, source_raw_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                rev.rev_id,
                rev.doc_id,
                rev.rev_no,
                rev.source_sha256,
                rev.source_format,
                i64::from(rev.source_vol_seq),
                i64::try_from(rev.source_offset).unwrap_or(i64::MAX),
                i64::try_from(rev.source_stored_len).unwrap_or(i64::MAX),
                rev.source_raw_len
                    .map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                rev.status,
                rev.created_at_ms,
            ],
        )?;

        if !layouts.is_empty() {
            let mut lay_stmt = tx.prepare_cached(
                "INSERT INTO xcad_layouts (
                    layout_id, rev_id, layout_index, name, is_paper,
                    xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len, etag, prim_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for lay in layouts {
                lay_stmt.execute(params![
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
                ])?;
            }
        }

        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(())
    }

    /// Backfills `xcad_revisions.source_raw_len` for legacy rows where `source_raw_len IS NULL`
    /// by reading each revision's 32-byte `XcpkSliceHeader` from `pack`. Missing/unreadable pack
    /// slices (e.g. in synthetic tests) are silently skipped.
    pub fn backfill_missing_source_raw_len(&self, pack: &PackStore) -> Result<usize, StorageError> {
        let pending = {
            let conn = self.lock_read()?;
            query_revisions_missing_raw_len(&conn)?
        };
        if pending.is_empty() {
            return Ok(0);
        }
        let mut resolved: Vec<(String, i64)> = Vec::new();
        for (rev_id, vol_seq, offset) in pending {
            if vol_seq == 0 {
                continue;
            }
            if let Ok(header) = pack.read_slice_header_at(VolumeKind::Source, vol_seq, offset) {
                resolved.push((rev_id, i64::try_from(header.raw_len).unwrap_or(i64::MAX)));
            }
        }
        if resolved.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock_write()?;
        let updated = apply_source_raw_len_backfill(&mut conn, &resolved)?;
        if updated > 0 {
            self.telemetry.record_tx_commit();
        }
        Ok(updated)
    }

    /// Lists all documents ordered by newest first.
    pub fn list_documents(&self) -> Result<Vec<DocumentSummary>, StorageError> {
        self.list_documents_scoped(None)
    }

    /// Lists documents ordered by newest first, optionally filtered in SQLite by `doc_scope`.
    pub fn list_documents_scoped(
        &self,
        doc_scope: Option<&str>,
    ) -> Result<Vec<DocumentSummary>, StorageError> {
        let conn = self.lock_read()?;
        let mut out = Vec::new();
        if let Some(scope) = doc_scope {
            let mut stmt = conn.prepare_cached(
                "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                        d.thumbnail_hash64, r.source_raw_len
                 FROM xcad_documents d
                 LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                 WHERE d.doc_id = ?1
                 ORDER BY d.created_at_ms DESC, d.doc_id ASC",
            )?;
            let rows = stmt.query_map(params![scope], map_document_row)?;
            for item in rows {
                out.push(item?);
            }
        } else {
            let mut stmt = conn.prepare_cached(
                "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                        d.thumbnail_hash64, r.source_raw_len
                 FROM xcad_documents d
                 LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                 ORDER BY d.created_at_ms DESC, d.doc_id ASC",
            )?;
            let rows = stmt.query_map([], map_document_row)?;
            for item in rows {
                out.push(item?);
            }
        }
        Ok(out)
    }

    /// Fetches a document along with its latest revision and layouts.
    pub fn get_document_detail(
        &self,
        doc_id: &str,
    ) -> Result<Option<DocumentDetail>, StorageError> {
        let mut conn = self.lock_read()?;
        let tx = conn.transaction()?;

        let doc = tx
            .prepare_cached(
                "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                        d.thumbnail_hash64, r.source_raw_len
                 FROM xcad_documents d
                 LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                 WHERE d.doc_id = ?1",
            )?
            .query_row(params![doc_id], map_document_row)
            .optional()?;

        let Some(document) = doc else {
            return Ok(None);
        };

        let revision = if let Some(ref rev_id) = document.latest_rev_id {
            tx.prepare_cached(
                "SELECT rev_id, doc_id, rev_no, source_sha256, source_format,
                        source_vol_seq, source_offset, source_stored_len, source_raw_len,
                        status, created_at_ms
                 FROM xcad_revisions WHERE rev_id = ?1",
            )?
            .query_row(params![rev_id], map_revision_row)
            .optional()?
        } else {
            None
        };

        let mut layouts = Vec::new();
        if let Some(ref rev) = revision {
            let mut stmt = tx.prepare_cached(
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
        tx.commit()?;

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
        let conn = self.lock_read()?;
        let layout = conn
            .prepare_cached(
                "SELECT l.layout_id, l.rev_id, l.layout_index, l.name, l.is_paper,
                        l.xcf_vol_seq, l.xcf_offset, l.xcf_stored_len, l.xcf_raw_len,
                        l.etag, l.prim_count,
                        l.xcf_mode, l.tile_count, l.conversion_state, l.layout_generation,
                        l.search_vol_seq, l.search_offset, l.search_stored_len, l.search_raw_len,
                        l.search_etag, l.encoder_version
                 FROM xcad_layouts l
                 INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
                 WHERE r.doc_id = ?1 AND l.layout_id = ?2",
            )?
            .query_row(params![doc_id, layout_id], map_layout_row)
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
        let mut conn = self.lock_write()?;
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
                source_vol_seq, source_offset, source_stored_len, source_raw_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                rev.rev_id,
                rev.doc_id,
                rev.rev_no,
                rev.source_sha256,
                rev.source_format,
                i64::from(rev.source_vol_seq),
                i64::try_from(rev.source_offset).unwrap_or(i64::MAX),
                i64::try_from(rev.source_stored_len).unwrap_or(i64::MAX),
                rev.source_raw_len
                    .map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                rev.status,
                rev.created_at_ms,
            ],
        )?;

        if !layouts.is_empty() {
            let mut lay_stmt = tx.prepare_cached(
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
            )?;
            for lay in layouts {
                lay_stmt.execute(params![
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
                ])?;
            }
        }

        insert_tile_rows(&tx, tiles)?;
        insert_expected_raster_rows(&tx, &rev.rev_id, expected_rasters)?;
        insert_raster_asset_rows(&tx, raster_assets)?;
        insert_raster_ref_and_access_rows(&tx, &rev.rev_id, raster_refs)?;

        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(())
    }

    /// Writes a batch of tile metadata rows for `layout_id` inside a single SQLite transaction.
    pub fn upsert_layout_tiles(
        &self,
        layout_id: &str,
        tiles: &[NewLayoutTileInput],
    ) -> Result<(), StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM xcad_layout_tiles WHERE layout_id = ?1",
            params![layout_id],
        )?;
        insert_tile_rows(&tx, tiles)?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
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
        let conn = self.lock_write()?;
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
        self.telemetry.record_tx_commit();
        Ok(())
    }

    /// Marks a single tile as `'failed'`.
    pub fn mark_tile_failed(&self, layout_id: &str, tile_id: u16) -> Result<(), StorageError> {
        let conn = self.lock_write()?;
        conn.execute(
            "UPDATE xcad_layout_tiles SET state = 'failed' WHERE layout_id = ?1 AND tile_id = ?2",
            params![layout_id, i64::from(tile_id)],
        )?;
        self.telemetry.record_tx_commit();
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
        let conn = self.lock_write()?;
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
        self.telemetry.record_tx_commit();
        Ok(())
    }

    /// Marks a layout's background `search.xcf` persistence as failed using the `'failed'` sentinel.
    pub fn mark_layout_search_failed(&self, layout_id: &str) -> Result<(), StorageError> {
        let conn = self.lock_write()?;
        conn.execute(
            "UPDATE xcad_layouts
             SET search_vol_seq = 0, search_offset = 0, search_stored_len = 0,
                 search_raw_len = 0, search_etag = 'failed'
             WHERE layout_id = ?1",
            params![layout_id],
        )?;
        self.telemetry.record_tx_commit();
        Ok(())
    }

    /// Marks a layout and any incomplete tiles as `'failed'` inside a single transaction.
    pub fn mark_layout_failed(&self, layout_id: &str) -> Result<(), StorageError> {
        let mut conn = self.lock_write()?;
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
        self.telemetry.record_tx_commit();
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
        let mut conn = self.lock_write()?;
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
        insert_tile_rows(&tx, tiles)?;

        tx.commit()?;
        self.telemetry.record_tx_commit();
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
        let mut conn = self.lock_write()?;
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
                source_vol_seq, source_offset, source_stored_len, source_raw_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                rev.rev_id,
                rev.doc_id,
                rev.rev_no,
                rev.source_sha256,
                rev.source_format,
                i64::from(rev.source_vol_seq),
                i64::try_from(rev.source_offset).unwrap_or(i64::MAX),
                i64::try_from(rev.source_stored_len).unwrap_or(i64::MAX),
                rev.source_raw_len
                    .map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                rev.status,
                rev.created_at_ms,
            ],
        )?;

        insert_layout_v3_rows(&tx, layouts)?;
        insert_tile_rows(&tx, tiles)?;
        insert_expected_raster_rows(&tx, &rev.rev_id, expected_rasters)?;
        insert_raster_asset_rows(&tx, raster_assets)?;
        insert_raster_ref_and_access_rows(&tx, &rev.rev_id, raster_refs)?;

        tx.commit()?;
        self.telemetry.record_tx_commit();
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
        self.replace_layout_v3_with_annotation_migrations(layout, tiles, increment_generation, &[])
    }

    /// Atomically replaces a layout's primary/tile slices and (in the same `BEGIN IMMEDIATE`
    /// transaction) applies any `item_rev`-guarded annotation hash+bbox migrations for an
    /// in-place encoder upgrade of the same revision.
    pub fn replace_layout_v3_with_annotation_migrations(
        &self,
        layout: &NewLayoutV3Input,
        tiles: &[NewLayoutTileInput],
        increment_generation: bool,
        migrations: &[AnnotationEncoderMigration],
    ) -> Result<i64, StorageError> {
        let mut conn = self.lock_write()?;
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
        insert_tile_rows(&tx, tiles)?;

        if !migrations.is_empty() {
            let mut stmt = tx.prepare_cached(
                "UPDATE xcad_annotations
                 SET entity_geom_hash32 = ?1, entity_bbox_wcs_json = ?2
                 WHERE annotation_id = ?3 AND anchored_rev_id = ?4 AND item_rev = ?5
                   AND deleted_at_ms IS NULL",
            )?;
            for m in migrations {
                stmt.execute(params![
                    i64::from(m.new_geom_hash32),
                    m.new_bbox_wcs_json,
                    m.annotation_id,
                    m.anchored_rev_id,
                    m.expected_item_rev,
                ])?;
            }
        }

        tx.commit()?;
        self.telemetry.record_tx_commit();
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
        let changed = self.mark_tiles_ready_batch_for_gen(
            layout_id,
            expected_gen,
            &[TileReadySliceInput {
                tile_id,
                vol_seq,
                offset,
                stored_len,
                raw_len,
                etag_xxh3,
            }],
        )?;
        Ok(changed > 0)
    }

    /// Generation-guarded micro-batched tile ready commit: updates all `updates` inside a single
    /// `BEGIN IMMEDIATE` transaction iff `xcad_layouts.layout_generation == expected_gen`.
    /// Returns `Ok(0)` without committing if `updates` is empty or generation has drifted.
    pub fn mark_tiles_ready_batch_for_gen(
        &self,
        layout_id: &str,
        expected_gen: i64,
        updates: &[TileReadySliceInput],
    ) -> Result<usize, StorageError> {
        if updates.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_gen: Option<i64> = tx
            .prepare_cached("SELECT layout_generation FROM xcad_layouts WHERE layout_id = ?1")?
            .query_row(params![layout_id], |row| row.get(0))
            .optional()?;
        if current_gen != Some(expected_gen) {
            return Ok(0);
        }
        let mut changed_total = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE xcad_layout_tiles
                 SET xcf_vol_seq = ?1, xcf_offset = ?2, xcf_stored_len = ?3,
                     xcf_raw_len = ?4, etag_xxh3 = ?5, state = 'ready'
                 WHERE layout_id = ?6 AND tile_id = ?7",
            )?;
            for u in updates {
                changed_total += stmt.execute(params![
                    i64::from(u.vol_seq),
                    i64::try_from(u.offset).unwrap_or(i64::MAX),
                    i64::try_from(u.stored_len).unwrap_or(i64::MAX),
                    i64::try_from(u.raw_len).unwrap_or(i64::MAX),
                    u64_to_sql_i64(u.etag_xxh3),
                    layout_id,
                    i64::from(u.tile_id),
                ])?;
            }
        }
        let hook = self
            .tile_batch_write_hook
            .lock()
            .ok()
            .and_then(|g| g.clone());
        if let Some(hook) = hook {
            // A failing observer must roll back this transaction without poisoning the writer.
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hook())).map_err(|_| {
                StorageError::InvalidInput("tile batch write hook panicked".to_owned())
            })?;
        }
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(changed_total)
    }

    /// Generation-guarded tile failure update.
    pub fn mark_tile_failed_for_gen(
        &self,
        layout_id: &str,
        tile_id: u16,
        expected_gen: i64,
    ) -> Result<bool, StorageError> {
        let changed = self.mark_tiles_failed_batch_for_gen(layout_id, expected_gen, &[tile_id])?;
        Ok(changed > 0)
    }

    /// Generation-guarded micro-batched tile failure update inside a single transaction.
    pub fn mark_tiles_failed_batch_for_gen(
        &self,
        layout_id: &str,
        expected_gen: i64,
        tile_ids: &[u16],
    ) -> Result<usize, StorageError> {
        if tile_ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_gen: Option<i64> = tx
            .prepare_cached("SELECT layout_generation FROM xcad_layouts WHERE layout_id = ?1")?
            .query_row(params![layout_id], |row| row.get(0))
            .optional()?;
        if current_gen != Some(expected_gen) {
            return Ok(0);
        }
        let mut changed_total = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE xcad_layout_tiles SET state = 'failed' WHERE layout_id = ?1 AND tile_id = ?2",
            )?;
            for &tid in tile_ids {
                changed_total += stmt.execute(params![layout_id, i64::from(tid)])?;
            }
        }
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(changed_total)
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
        let conn = self.lock_write()?;
        let changed = conn
            .prepare_cached(
                "UPDATE xcad_layouts
                 SET search_vol_seq = ?1, search_offset = ?2, search_stored_len = ?3,
                     search_raw_len = ?4, search_etag = ?5
                 WHERE layout_id = ?6 AND layout_generation = ?7",
            )?
            .execute(params![
                i64::from(vol_seq),
                i64::try_from(offset).unwrap_or(i64::MAX),
                i64::try_from(stored_len).unwrap_or(i64::MAX),
                i64::try_from(raw_len).unwrap_or(i64::MAX),
                search_etag,
                layout_id,
                expected_gen,
            ])?;
        if changed > 0 {
            self.telemetry.record_tx_commit();
        }
        Ok(changed > 0)
    }

    /// Generation-guarded search failure update.
    pub fn mark_layout_search_failed_for_gen(
        &self,
        layout_id: &str,
        expected_gen: i64,
    ) -> Result<bool, StorageError> {
        let conn = self.lock_write()?;
        let changed = conn.execute(
            "UPDATE xcad_layouts
             SET search_vol_seq = 0, search_offset = 0, search_stored_len = 0,
                 search_raw_len = 0, search_etag = 'failed'
             WHERE layout_id = ?1 AND layout_generation = ?2",
            params![layout_id, expected_gen],
        )?;
        if changed > 0 {
            self.telemetry.record_tx_commit();
        }
        Ok(changed > 0)
    }

    /// Updates `encoder_version` for a single layout without modifying its slices.
    pub fn set_layout_encoder_version(
        &self,
        layout_id: &str,
        encoder_version: i64,
    ) -> Result<(), StorageError> {
        let conn = self.lock_write()?;
        conn.execute(
            "UPDATE xcad_layouts SET encoder_version = ?1 WHERE layout_id = ?2",
            params![encoder_version, layout_id],
        )?;
        self.telemetry.record_tx_commit();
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
        let conn = self.lock_write()?;
        let changed = conn.execute(
            "UPDATE xcad_layouts
             SET encoder_version = ?1
             WHERE rev_id = ?2 AND encoder_version < ?1 AND xcf_stored_len > 0",
            params![target_version, rev_id],
        )?;
        if changed > 0 {
            self.telemetry.record_tx_commit();
        }
        Ok(changed)
    }

    /// Lists revisions containing at least one `'ready'` layout with `encoder_version < target_version`,
    /// grouped by `rev_id` so the server parses each source drawing at most once.
    pub fn list_outdated_encoder_revisions(
        &self,
        target_version: i64,
    ) -> Result<Vec<OutdatedRevisionRecord>, StorageError> {
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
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
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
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
        let mut conn = self.lock_read()?;
        let tx = conn.transaction()?;
        let layout = tx
            .prepare_cached(
                "SELECT l.layout_id, l.rev_id, l.layout_index, l.name, l.is_paper,
                        l.xcf_vol_seq, l.xcf_offset, l.xcf_stored_len, l.xcf_raw_len,
                        l.etag, l.prim_count,
                        l.xcf_mode, l.tile_count, l.conversion_state, l.layout_generation,
                        l.search_vol_seq, l.search_offset, l.search_stored_len, l.search_raw_len,
                        l.search_etag, l.encoder_version
                 FROM xcad_layouts l
                 INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
                 WHERE r.doc_id = ?1 AND l.layout_id = ?2",
            )?
            .query_row(params![doc_id, layout_id], map_layout_row)
            .optional()?;
        let Some(layout) = layout else {
            return Ok(None);
        };

        let mut tiles = Vec::new();
        {
            let mut stmt = tx.prepare_cached(
                "SELECT layout_id, tile_id, rev_id, hilbert_code,
                        bbox_min_x, bbox_min_y, bbox_max_x, bbox_max_y,
                        xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len,
                        etag_xxh3, prim_count, state
                 FROM xcad_layout_tiles
                 WHERE layout_id = ?1
                 ORDER BY tile_id ASC",
            )?;
            let rows = stmt.query_map(params![layout_id], map_tile_row)?;
            for row in rows {
                tiles.push(row?);
            }
        }
        tx.commit()?;
        Ok(Some((layout, tiles)))
    }

    /// Fetches a single tile verifying ownership by `(doc_id, layout_id)`.
    pub fn get_tile_for_document(
        &self,
        doc_id: &str,
        layout_id: &str,
        tile_id: u16,
    ) -> Result<Option<(LayoutRecord, LayoutTileRecord)>, StorageError> {
        let mut conn = self.lock_read()?;
        let tx = conn.transaction()?;
        let layout = tx
            .prepare_cached(
                "SELECT l.layout_id, l.rev_id, l.layout_index, l.name, l.is_paper,
                        l.xcf_vol_seq, l.xcf_offset, l.xcf_stored_len, l.xcf_raw_len,
                        l.etag, l.prim_count,
                        l.xcf_mode, l.tile_count, l.conversion_state, l.layout_generation,
                        l.search_vol_seq, l.search_offset, l.search_stored_len, l.search_raw_len,
                        l.search_etag, l.encoder_version
                 FROM xcad_layouts l
                 INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
                 WHERE r.doc_id = ?1 AND l.layout_id = ?2",
            )?
            .query_row(params![doc_id, layout_id], map_layout_row)
            .optional()?;
        let Some(layout) = layout else {
            return Ok(None);
        };

        let tile = tx
            .prepare_cached(
                "SELECT layout_id, tile_id, rev_id, hilbert_code,
                        bbox_min_x, bbox_min_y, bbox_max_x, bbox_max_y,
                        xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len,
                        etag_xxh3, prim_count, state
                 FROM xcad_layout_tiles
                 WHERE layout_id = ?1 AND tile_id = ?2",
            )?
            .query_row(params![layout_id, i64::from(tile_id)], map_tile_row)
            .optional()?;
        tx.commit()?;
        Ok(tile.map(|t| (layout, t)))
    }

    /// Scans for layouts stuck in `conversion_state = 'building'` or carrying any `'building'` tile.
    pub fn list_incomplete_layouts(&self) -> Result<Vec<IncompleteLayoutRecord>, StorageError> {
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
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
        let conn = self.lock_read()?;
        let rec = conn
            .prepare_cached(
                "SELECT asset_hash64, mime_type, width, height, vol_seq, offset, stored_len
                 FROM xcad_raster_assets
                 WHERE asset_hash64 = ?1",
            )?
            .query_row(params![u64_to_sql_i64(asset_hash64)], map_raster_asset_row)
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
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_raster_asset_rows(&tx, assets)?;
        insert_raster_ref_and_access_rows(&tx, rev_id, refs)?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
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
        let conn = self.lock_read()?;
        let rec = conn
            .prepare_cached(
                "SELECT a.asset_hash64, a.mime_type, a.width, a.height,
                        a.vol_seq, a.offset, a.stored_len
                 FROM xcad_raster_assets a
                 INNER JOIN xcad_rev_raster_access ra ON ra.asset_hash64 = a.asset_hash64
                 INNER JOIN xcad_revisions r ON r.rev_id = ra.rev_id
                 WHERE r.doc_id = ?1 AND a.asset_hash64 = ?2
                 LIMIT 1",
            )?
            .query_row(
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
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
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
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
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

    /// Lists all revisions belonging to `doc_id`, ordered newest first (`rev_no DESC`).
    pub fn list_revisions_for_document(
        &self,
        doc_id: &str,
    ) -> Result<Vec<RevisionRecord>, StorageError> {
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
            "SELECT rev_id, doc_id, rev_no, source_sha256, source_format,
                    source_vol_seq, source_offset, source_stored_len, source_raw_len,
                    status, created_at_ms
             FROM xcad_revisions
             WHERE doc_id = ?1
             ORDER BY rev_no DESC",
        )?;
        let rows = stmt.query_map(params![doc_id], map_revision_row)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// Fetches a document along with a specific revision (`rev_id`) and that revision's layouts.
    pub fn get_document_revision_detail(
        &self,
        doc_id: &str,
        rev_id: &str,
    ) -> Result<Option<DocumentDetail>, StorageError> {
        let mut conn = self.lock_read()?;
        let tx = conn.transaction()?;
        let doc = tx
            .prepare_cached(
                "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                        d.thumbnail_hash64, r.source_raw_len
                 FROM xcad_documents d
                 LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                 WHERE d.doc_id = ?1",
            )?
            .query_row(params![doc_id], map_document_row)
            .optional()?;
        let Some(document) = doc else {
            return Ok(None);
        };
        let revision = tx
            .prepare_cached(
                "SELECT rev_id, doc_id, rev_no, source_sha256, source_format,
                        source_vol_seq, source_offset, source_stored_len, source_raw_len,
                        status, created_at_ms
                 FROM xcad_revisions
                 WHERE doc_id = ?1 AND rev_id = ?2",
            )?
            .query_row(params![doc_id, rev_id], map_revision_row)
            .optional()?;
        let Some(rev) = revision else {
            return Ok(None);
        };
        let mut layouts = Vec::new();
        {
            let mut stmt = tx.prepare_cached(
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
        tx.commit()?;
        Ok(Some(DocumentDetail {
            document,
            revision: Some(rev),
            layouts,
        }))
    }

    /// Looks up a layout belonging to `(doc_id, rev_id)` by NFC+trimmed `layout_name`.
    pub fn get_layout_by_revision_and_name(
        &self,
        doc_id: &str,
        rev_id: &str,
        layout_name: &str,
    ) -> Result<Option<LayoutRecord>, StorageError> {
        let target_norm = normalize_layout_name(layout_name);
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
            "SELECT l.layout_id, l.rev_id, l.layout_index, l.name, l.is_paper,
                    l.xcf_vol_seq, l.xcf_offset, l.xcf_stored_len, l.xcf_raw_len,
                    l.etag, l.prim_count,
                    l.xcf_mode, l.tile_count, l.conversion_state, l.layout_generation,
                    l.search_vol_seq, l.search_offset, l.search_stored_len, l.search_raw_len,
                    l.search_etag, l.encoder_version
             FROM xcad_layouts l
             INNER JOIN xcad_revisions r ON r.rev_id = l.rev_id
             WHERE r.doc_id = ?1 AND l.rev_id = ?2
             ORDER BY l.layout_index ASC",
        )?;
        let rows = stmt.query_map(params![doc_id, rev_id], map_layout_row)?;
        for item in rows {
            let lay = item?;
            if normalize_layout_name(&lay.name) == target_norm {
                return Ok(Some(lay));
            }
        }
        Ok(None)
    }

    /// Atomically appends a new revision (`rev_no = MAX(rev_no) + 1`) with its layouts, tiles,
    /// and companion rasters to an existing document, updating `latest_rev_id` and `updated_at_ms`.
    /// Returns `Ok(None)` if `doc_id` does not exist.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_revision_bundle_v3(
        &self,
        doc_id: &str,
        rev: &NewRevisionInput,
        layouts: &[NewLayoutV3Input],
        tiles: &[NewLayoutTileInput],
        expected_rasters: &[String],
        raster_assets: &[RasterAssetRecord],
        raster_refs: &[(String, u64)],
    ) -> Result<Option<i64>, StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let doc_exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM xcad_documents WHERE doc_id = ?1",
                params![doc_id],
                |row| row.get(0),
            )
            .optional()?;
        if doc_exists.is_none() {
            return Ok(None);
        }

        let next_rev_no: i64 = tx.query_row(
            "SELECT COALESCE(MAX(rev_no), 0) + 1 FROM xcad_revisions WHERE doc_id = ?1",
            params![doc_id],
            |row| row.get(0),
        )?;

        tx.execute(
            "INSERT INTO xcad_revisions (
                rev_id, doc_id, rev_no, source_sha256, source_format,
                source_vol_seq, source_offset, source_stored_len, source_raw_len, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                rev.rev_id,
                doc_id,
                next_rev_no,
                rev.source_sha256,
                rev.source_format,
                i64::from(rev.source_vol_seq),
                i64::try_from(rev.source_offset).unwrap_or(i64::MAX),
                i64::try_from(rev.source_stored_len).unwrap_or(i64::MAX),
                rev.source_raw_len
                    .map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                rev.status,
                rev.created_at_ms,
            ],
        )?;

        insert_layout_v3_rows(&tx, layouts)?;
        insert_tile_rows(&tx, tiles)?;
        insert_expected_raster_rows(&tx, &rev.rev_id, expected_rasters)?;
        insert_raster_asset_rows(&tx, raster_assets)?;
        insert_raster_ref_and_access_rows(&tx, &rev.rev_id, raster_refs)?;

        tx.execute(
            "UPDATE xcad_documents
             SET latest_rev_id = ?1, updated_at_ms = MAX(updated_at_ms, ?2)
             WHERE doc_id = ?3",
            params![rev.rev_id, rev.created_at_ms, doc_id],
        )?;

        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(Some(next_rev_no))
    }

    /// Safely deletes an unconfirmed / unreferenced revision of `doc_id` inside a single
    /// `BEGIN IMMEDIATE` transaction.
    ///
    /// Returns:
    /// - `DeleteRevisionOutcome::NotFound` if `(doc_id, rev_id)` does not exist;
    /// - `DeleteRevisionOutcome::LastRevision` if `rev_id` is the only revision of `doc_id`;
    /// - `DeleteRevisionOutcome::ReferencedByAnnotations` if any annotation references `rev_id`;
    /// - `DeleteRevisionOutcome::Deleted` after removing child layout/tile/raster rows, deleting
    ///   `rev_id`, and rolling back `xcad_documents.latest_rev_id` + `updated_at_ms` (when
    ///   `latest_rev_id` pointed to `rev_id`) to the highest remaining `rev_no`.
    pub fn delete_revision(
        &self,
        doc_id: &str,
        rev_id: &str,
    ) -> Result<DeleteRevisionOutcome, StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let rev_exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM xcad_revisions WHERE doc_id = ?1 AND rev_id = ?2",
                params![doc_id, rev_id],
                |row| row.get(0),
            )
            .optional()?;
        if rev_exists.is_none() {
            return Ok(DeleteRevisionOutcome::NotFound);
        }

        let rev_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM xcad_revisions WHERE doc_id = ?1",
            params![doc_id],
            |row| row.get(0),
        )?;
        if rev_count <= 1 {
            return Ok(DeleteRevisionOutcome::LastRevision);
        }

        let referenced_by_annotation: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM xcad_annotations
                 WHERE created_rev_id = ?1 OR anchored_rev_id = ?1
                 LIMIT 1",
                params![rev_id],
                |row| row.get(0),
            )
            .optional()?;
        if referenced_by_annotation.is_some() {
            return Ok(DeleteRevisionOutcome::ReferencedByAnnotations);
        }

        let fallback_rev: Option<(String, i64)> = tx
            .query_row(
                "SELECT rev_id, created_at_ms
                 FROM xcad_revisions
                 WHERE doc_id = ?1 AND rev_id != ?2
                 ORDER BY rev_no DESC
                 LIMIT 1",
                params![doc_id, rev_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((fallback_rev_id, fallback_created_at_ms)) = fallback_rev else {
            return Ok(DeleteRevisionOutcome::LastRevision);
        };

        let current_latest: Option<String> = tx
            .query_row(
                "SELECT latest_rev_id FROM xcad_documents WHERE doc_id = ?1",
                params![doc_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        if current_latest.as_deref() == Some(rev_id) {
            tx.execute(
                "UPDATE xcad_documents
                 SET latest_rev_id = ?1, updated_at_ms = MAX(created_at_ms, ?2)
                 WHERE doc_id = ?3",
                params![fallback_rev_id, fallback_created_at_ms, doc_id],
            )?;
        }

        tx.execute(
            "DELETE FROM xcad_layout_tiles
             WHERE rev_id = ?1
                OR layout_id IN (SELECT layout_id FROM xcad_layouts WHERE rev_id = ?1)",
            params![rev_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_rev_raster_refs WHERE rev_id = ?1",
            params![rev_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_rev_expected_rasters WHERE rev_id = ?1",
            params![rev_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_rev_raster_access WHERE rev_id = ?1",
            params![rev_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_layouts WHERE rev_id = ?1",
            params![rev_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_revisions WHERE doc_id = ?1 AND rev_id = ?2",
            params![doc_id, rev_id],
        )?;

        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(DeleteRevisionOutcome::Deleted)
    }

    /// Returns a stable cursor-paginated page of documents ordered by `created_at_ms DESC, doc_id ASC`.
    pub fn list_documents_page(
        &self,
        limit: usize,
        cursor: Option<&str>,
        doc_scope: Option<&str>,
    ) -> Result<DocumentPage, StorageError> {
        if limit == 0 {
            return Ok(DocumentPage {
                items: Vec::new(),
                next_cursor: None,
            });
        }
        let capped = limit.min(500);
        let fetch_limit = i64::try_from(capped + 1).unwrap_or(501);
        let parsed_cursor = match cursor {
            Some(raw) if !raw.trim().is_empty() => parse_doc_cursor(raw),
            _ => None,
        };

        let conn = self.lock_read()?;

        let mut items = Vec::with_capacity(capped + 1);
        match (doc_scope, parsed_cursor) {
            (Some(scope), Some((ts, id))) => {
                let mut stmt = conn.prepare_cached(
                    "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                            d.thumbnail_hash64, r.source_raw_len
                     FROM xcad_documents d
                     LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                     WHERE d.doc_id = ?1
                       AND (d.created_at_ms < ?2 OR (d.created_at_ms = ?2 AND d.doc_id > ?3))
                     ORDER BY d.created_at_ms DESC, d.doc_id ASC
                     LIMIT ?4",
                )?;
                let rows = stmt.query_map(params![scope, ts, id, fetch_limit], map_document_row)?;
                for row in rows {
                    items.push(row?);
                }
            }
            (Some(scope), None) => {
                let mut stmt = conn.prepare_cached(
                    "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                            d.thumbnail_hash64, r.source_raw_len
                     FROM xcad_documents d
                     LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                     WHERE d.doc_id = ?1
                     ORDER BY d.created_at_ms DESC, d.doc_id ASC
                     LIMIT ?2",
                )?;
                let rows = stmt.query_map(params![scope, fetch_limit], map_document_row)?;
                for row in rows {
                    items.push(row?);
                }
            }
            (None, Some((ts, id))) => {
                let mut stmt = conn.prepare_cached(
                    "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                            d.thumbnail_hash64, r.source_raw_len
                     FROM xcad_documents d
                     LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                     WHERE d.created_at_ms < ?1 OR (d.created_at_ms = ?1 AND d.doc_id > ?2)
                     ORDER BY d.created_at_ms DESC, d.doc_id ASC
                     LIMIT ?3",
                )?;
                let rows = stmt.query_map(params![ts, id, fetch_limit], map_document_row)?;
                for row in rows {
                    items.push(row?);
                }
            }
            (None, None) => {
                let mut stmt = conn.prepare_cached(
                    "SELECT d.doc_id, d.title, d.latest_rev_id, d.created_at_ms, d.updated_at_ms,
                            d.thumbnail_hash64, r.source_raw_len
                     FROM xcad_documents d
                     LEFT JOIN xcad_revisions r ON r.rev_id = d.latest_rev_id
                     ORDER BY d.created_at_ms DESC, d.doc_id ASC
                     LIMIT ?1",
                )?;
                let rows = stmt.query_map(params![fetch_limit], map_document_row)?;
                for row in rows {
                    items.push(row?);
                }
            }
        }

        let next_cursor = if items.len() > capped {
            items.truncate(capped);
            items
                .last()
                .map(|last| format_doc_cursor(last.created_at_ms, &last.doc_id))
        } else {
            None
        };

        Ok(DocumentPage { items, next_cursor })
    }

    /// Looks up a content-addressed review snapshot globally by `snapshot_hash64` (for dedup).
    pub fn get_review_snapshot_by_hash(
        &self,
        snapshot_hash64: u64,
    ) -> Result<Option<ReviewSnapshotRecord>, StorageError> {
        let conn = self.lock_read()?;
        let rec = conn
            .prepare_cached(
                "SELECT snapshot_hash64, mime_type, width, height, vol_seq, offset, stored_len
                 FROM xcad_review_snapshots
                 WHERE snapshot_hash64 = ?1",
            )?
            .query_row(
                params![u64_to_sql_i64(snapshot_hash64)],
                map_review_snapshot_row,
            )
            .optional()?;
        Ok(rec)
    }

    /// Atomically upserts a `vol=3` review snapshot row and grants access to `doc_id` via
    /// `xcad_doc_snapshot_access`. Returns `Ok(false)` if `doc_id` does not exist.
    pub fn upsert_review_snapshot_and_grant_access(
        &self,
        doc_id: &str,
        snapshot: &ReviewSnapshotRecord,
        created_at_ms: i64,
    ) -> Result<bool, StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let doc_exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM xcad_documents WHERE doc_id = ?1",
                params![doc_id],
                |row| row.get(0),
            )
            .optional()?;
        if doc_exists.is_none() {
            return Ok(false);
        }

        let hash_i64 = u64_to_sql_i64(snapshot.snapshot_hash64);
        tx.execute(
            "INSERT OR IGNORE INTO xcad_review_snapshots (
                snapshot_hash64, mime_type, width, height, vol_seq, offset, stored_len
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                hash_i64,
                snapshot.mime_type,
                i64::from(snapshot.width),
                i64::from(snapshot.height),
                i64::from(snapshot.vol_seq),
                i64::try_from(snapshot.offset).unwrap_or(i64::MAX),
                i64::try_from(snapshot.stored_len).unwrap_or(i64::MAX),
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO xcad_doc_snapshot_access (doc_id, snapshot_hash64, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params![doc_id, hash_i64, created_at_ms],
        )?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(true)
    }

    /// Atomically persists a deduplicated PNG thumbnail in `VolumeKind::ReviewMedia (vol=3)`,
    /// records it in `xcad_review_snapshots` + `xcad_doc_snapshot_access`, and binds
    /// `xcad_documents.thumbnail_hash64` without mutating `updated_at_ms`.
    /// Returns `Ok(None)` if `doc_id` does not exist (without writing to `pack`).
    pub fn set_document_thumbnail(
        &self,
        pack: &PackStore,
        doc_id: &str,
        png_bytes: &[u8],
        width: u32,
        height: u32,
        now_ms: i64,
    ) -> Result<Option<ReviewSnapshotRecord>, StorageError> {
        {
            let conn = self.lock_read()?;
            let exists: Option<i64> = conn
                .prepare_cached("SELECT 1 FROM xcad_documents WHERE doc_id = ?1")?
                .query_row(params![doc_id], |row| row.get(0))
                .optional()?;
            if exists.is_none() {
                return Ok(None);
            }
        }

        let hash64 = match xxh3_64(png_bytes) {
            0 => 1,
            h => h,
        };
        let rec = if let Some(existing) = self.get_review_snapshot_by_hash(hash64)? {
            existing
        } else {
            let slice = pack.append_raw(VolumeKind::ReviewMedia, png_bytes)?;
            ReviewSnapshotRecord {
                snapshot_hash64: hash64,
                mime_type: "image/png".to_string(),
                width,
                height,
                vol_seq: slice.vol_seq,
                offset: slice.offset,
                stored_len: slice.stored_len,
            }
        };

        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let doc_exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM xcad_documents WHERE doc_id = ?1",
                params![doc_id],
                |row| row.get(0),
            )
            .optional()?;
        if doc_exists.is_none() {
            return Ok(None);
        }

        let hash_i64 = u64_to_sql_i64(rec.snapshot_hash64);
        tx.execute(
            "INSERT OR IGNORE INTO xcad_review_snapshots (
                snapshot_hash64, mime_type, width, height, vol_seq, offset, stored_len
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                hash_i64,
                rec.mime_type,
                i64::from(rec.width),
                i64::from(rec.height),
                i64::from(rec.vol_seq),
                i64::try_from(rec.offset).unwrap_or(i64::MAX),
                i64::try_from(rec.stored_len).unwrap_or(i64::MAX),
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO xcad_doc_snapshot_access (doc_id, snapshot_hash64, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params![doc_id, hash_i64, now_ms],
        )?;
        tx.execute(
            "UPDATE xcad_documents SET thumbnail_hash64 = ?2 WHERE doc_id = ?1",
            params![doc_id, hash_i64],
        )?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(Some(rec))
    }

    /// Fetches the persisted thumbnail snapshot metadata/pack locator for `doc_id`, if any.
    pub fn get_document_thumbnail(
        &self,
        doc_id: &str,
    ) -> Result<Option<ReviewSnapshotRecord>, StorageError> {
        let conn = self.lock_read()?;
        let rec = conn
            .prepare_cached(
                "SELECT s.snapshot_hash64, s.mime_type, s.width, s.height,
                        s.vol_seq, s.offset, s.stored_len
                 FROM xcad_documents d
                 INNER JOIN xcad_review_snapshots s ON s.snapshot_hash64 = d.thumbnail_hash64
                 WHERE d.doc_id = ?1",
            )?
            .query_row(params![doc_id], map_review_snapshot_row)
            .optional()?;
        Ok(rec)
    }

    /// Atomically deletes a document and all dependent child rows in strict topological FK order
    /// inside a `BEGIN IMMEDIATE` transaction, then prunes any unreferenced orphan rows from
    /// `xcad_review_snapshots`. Returns `Ok(true)` if the document existed and was deleted.
    pub fn delete_document(&self, doc_id: &str) -> Result<bool, StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = Self::delete_document_in_tx(&tx, doc_id)?;
        if !deleted {
            return Ok(false);
        }
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(true)
    }

    /// Atomically rolls back a staged document inside a single `BEGIN IMMEDIATE` transaction ONLY
    /// when its sole remaining revision equals `expected_rev_id` and it has zero annotations.
    /// Prevents TOCTOU races with concurrent V2 uploads and prevents reusing an old V1 rollback
    /// token after V1 was replaced by a newer revision.
    pub fn rollback_staged_document(
        &self,
        doc_id: &str,
        expected_rev_id: &str,
    ) -> Result<RollbackDocumentOutcome, StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM xcad_documents WHERE doc_id = ?1",
                params![doc_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(RollbackDocumentOutcome::NotFound);
        }

        let mut rev_stmt =
            tx.prepare("SELECT rev_id FROM xcad_revisions WHERE doc_id = ?1 ORDER BY rev_no ASC")?;
        let rev_ids: Vec<String> = rev_stmt
            .query_map(params![doc_id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(rev_stmt);
        if rev_ids.len() != 1 || rev_ids[0] != expected_rev_id {
            return Ok(RollbackDocumentOutcome::Conflict);
        }

        let has_annotations: i64 = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM xcad_annotations WHERE doc_id = ?1)",
            params![doc_id],
            |row| row.get(0),
        )?;
        if has_annotations != 0 {
            return Ok(RollbackDocumentOutcome::Conflict);
        }

        let deleted = Self::delete_document_in_tx(&tx, doc_id)?;
        if !deleted {
            return Ok(RollbackDocumentOutcome::NotFound);
        }
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(RollbackDocumentOutcome::Deleted)
    }

    fn delete_document_in_tx(
        tx: &rusqlite::Transaction<'_>,
        doc_id: &str,
    ) -> Result<bool, StorageError> {
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM xcad_documents WHERE doc_id = ?1",
                params![doc_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }

        tx.execute(
            "DELETE FROM xcad_annotations WHERE doc_id = ?1",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_bookmarks WHERE doc_id = ?1",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_doc_snapshot_access WHERE doc_id = ?1",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_layout_tiles
             WHERE rev_id IN (SELECT rev_id FROM xcad_revisions WHERE doc_id = ?1)",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_rev_raster_refs
             WHERE rev_id IN (SELECT rev_id FROM xcad_revisions WHERE doc_id = ?1)",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_rev_expected_rasters
             WHERE rev_id IN (SELECT rev_id FROM xcad_revisions WHERE doc_id = ?1)",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_rev_raster_access
             WHERE rev_id IN (SELECT rev_id FROM xcad_revisions WHERE doc_id = ?1)",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_layouts
             WHERE rev_id IN (SELECT rev_id FROM xcad_revisions WHERE doc_id = ?1)",
            params![doc_id],
        )?;
        tx.execute(
            "UPDATE xcad_documents
             SET latest_rev_id = NULL, thumbnail_hash64 = NULL
             WHERE doc_id = ?1",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_revisions WHERE doc_id = ?1",
            params![doc_id],
        )?;
        let deleted = tx.execute(
            "DELETE FROM xcad_documents WHERE doc_id = ?1",
            params![doc_id],
        )?;
        tx.execute(
            "DELETE FROM xcad_review_snapshots
             WHERE snapshot_hash64 NOT IN (SELECT snapshot_hash64 FROM xcad_doc_snapshot_access)
               AND snapshot_hash64 NOT IN (
                   SELECT snapshot_hash64 FROM xcad_annotations WHERE snapshot_hash64 IS NOT NULL
               )
               AND snapshot_hash64 NOT IN (
                   SELECT thumbnail_hash64 FROM xcad_documents WHERE thumbnail_hash64 IS NOT NULL
               )",
            [],
        )?;
        Ok(deleted > 0)
    }

    /// Fetches a review snapshot ONLY if `doc_id` has an access row in `xcad_doc_snapshot_access`.
    pub fn get_review_snapshot_for_document(
        &self,
        doc_id: &str,
        snapshot_hash64: u64,
    ) -> Result<Option<ReviewSnapshotRecord>, StorageError> {
        let conn = self.lock_read()?;
        let rec = conn
            .prepare_cached(
                "SELECT s.snapshot_hash64, s.mime_type, s.width, s.height,
                        s.vol_seq, s.offset, s.stored_len
                 FROM xcad_review_snapshots s
                 INNER JOIN xcad_doc_snapshot_access a ON a.snapshot_hash64 = s.snapshot_hash64
                 WHERE a.doc_id = ?1 AND s.snapshot_hash64 = ?2",
            )?
            .query_row(
                params![doc_id, u64_to_sql_i64(snapshot_hash64)],
                map_review_snapshot_row,
            )
            .optional()?;
        Ok(rec)
    }

    /// Creates a viewport bookmark with NFC+trimmed `layout_name`.
    pub fn create_bookmark(
        &self,
        input: &NewBookmarkInput,
    ) -> Result<BookmarkRecord, StorageError> {
        let layout_name = normalize_layout_name(&input.layout_name);
        let conn = self.lock_write()?;
        conn.execute(
            "INSERT INTO xcad_bookmarks (
                bookmark_id, doc_id, layout_name, title, bbox_wcs_json, author_name, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                input.bookmark_id,
                input.doc_id,
                layout_name,
                input.title,
                input.bbox_wcs_json,
                input.author_name,
                input.created_at_ms,
            ],
        )?;
        self.telemetry.record_tx_commit();
        Ok(BookmarkRecord {
            bookmark_id: input.bookmark_id.clone(),
            doc_id: input.doc_id.clone(),
            layout_name,
            title: input.title.clone(),
            bbox_wcs_json: input.bbox_wcs_json.clone(),
            author_name: input.author_name.clone(),
            created_at_ms: input.created_at_ms,
        })
    }

    /// Lists bookmarks for `doc_id`, optionally filtered by NFC+trimmed `layout_name`.
    pub fn list_bookmarks(
        &self,
        doc_id: &str,
        layout_name: Option<&str>,
    ) -> Result<Vec<BookmarkRecord>, StorageError> {
        let conn = self.lock_read()?;
        let mut out = Vec::new();
        if let Some(raw_layout) = layout_name {
            let norm = normalize_layout_name(raw_layout);
            let mut stmt = conn.prepare_cached(
                "SELECT bookmark_id, doc_id, layout_name, title, bbox_wcs_json, author_name, created_at_ms
                 FROM xcad_bookmarks
                 WHERE doc_id = ?1 AND layout_name = ?2
                 ORDER BY created_at_ms DESC, bookmark_id ASC",
            )?;
            let rows = stmt.query_map(params![doc_id, norm], map_bookmark_row)?;
            for item in rows {
                out.push(item?);
            }
        } else {
            let mut stmt = conn.prepare_cached(
                "SELECT bookmark_id, doc_id, layout_name, title, bbox_wcs_json, author_name, created_at_ms
                 FROM xcad_bookmarks
                 WHERE doc_id = ?1
                 ORDER BY created_at_ms DESC, bookmark_id ASC",
            )?;
            let rows = stmt.query_map(params![doc_id], map_bookmark_row)?;
            for item in rows {
                out.push(item?);
            }
        }
        Ok(out)
    }

    /// Updates a bookmark's title and/or bbox if it belongs to `doc_id`.
    pub fn update_bookmark(
        &self,
        doc_id: &str,
        bookmark_id: &str,
        title: Option<&str>,
        bbox_wcs_json: Option<&str>,
    ) -> Result<Option<BookmarkRecord>, StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT bookmark_id, doc_id, layout_name, title, bbox_wcs_json, author_name, created_at_ms
                 FROM xcad_bookmarks
                 WHERE doc_id = ?1 AND bookmark_id = ?2",
                params![doc_id, bookmark_id],
                map_bookmark_row,
            )
            .optional()?;
        let Some(mut rec) = existing else {
            return Ok(None);
        };
        if let Some(t) = title {
            rec.title = t.to_string();
        }
        if let Some(b) = bbox_wcs_json {
            rec.bbox_wcs_json = b.to_string();
        }
        tx.execute(
            "UPDATE xcad_bookmarks SET title = ?1, bbox_wcs_json = ?2
             WHERE doc_id = ?3 AND bookmark_id = ?4",
            params![rec.title, rec.bbox_wcs_json, doc_id, bookmark_id],
        )?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(Some(rec))
    }

    /// Deletes a bookmark belonging to `doc_id`. Returns `true` if a row was deleted.
    pub fn delete_bookmark(&self, doc_id: &str, bookmark_id: &str) -> Result<bool, StorageError> {
        let conn = self.lock_write()?;
        let changed = conn.execute(
            "DELETE FROM xcad_bookmarks WHERE doc_id = ?1 AND bookmark_id = ?2",
            params![doc_id, bookmark_id],
        )?;
        if changed > 0 {
            self.telemetry.record_tx_commit();
        }
        Ok(changed > 0)
    }

    /// Creates a new annotation with `item_rev = 1` and all 7 `field_revs` initialized to `1`.
    pub fn create_annotation(
        &self,
        input: &NewAnnotationInput,
    ) -> Result<AnnotationRecord, StorageError> {
        let layout_name = normalize_layout_name(&input.layout_name);
        if input.anchor_mode == "entity" && input.entity_handle == 0 {
            return Err(StorageError::InvalidInput(
                "entity anchor mode requires non-zero entity_handle".to_string(),
            ));
        }

        let field_revs = AnnotationFieldRevs::initial(1);
        let field_revs_json = serde_json::to_string(&field_revs).map_err(|e| {
            StorageError::InvalidInput(format!("failed serializing field_revs: {e}"))
        })?;

        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        if let Some(snap_hash) = input.snapshot_hash64 {
            ensure_doc_snapshot_access(&tx, &input.doc_id, snap_hash)?;
        }

        let attachments_json = if input.attachments_json.trim().is_empty() {
            "[]".to_string()
        } else {
            input.attachments_json.clone()
        };

        tx.prepare_cached(
            "INSERT INTO xcad_annotations (
                annotation_id, doc_id, created_rev_id, anchored_rev_id, layout_name,
                kind, anchor_mode, entity_handle, viewport_id, entity_geom_hash32,
                entity_bbox_wcs_json, anchor_wcs_json, geometry_json, style_json,
                content_text, status, severity, assignee,
                author_sub, author_name, author_role,
                snapshot_hash64, item_rev, field_revs_json,
                deleted_at_ms, created_at_ms, updated_at_ms, attachments_json
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18,
                ?19, ?20, ?21,
                ?22, 1, ?23,
                NULL, ?24, ?24, ?25
             )",
        )?
        .execute(params![
            input.annotation_id,
            input.doc_id,
            input.created_rev_id,
            input.created_rev_id,
            layout_name,
            input.kind,
            input.anchor_mode,
            u64_to_sql_i64(input.entity_handle),
            i64::from(input.viewport_id),
            i64::from(input.entity_geom_hash32),
            input.entity_bbox_wcs_json,
            input.anchor_wcs_json,
            input.geometry_json,
            input.style_json,
            input.content_text,
            input.status,
            input.severity,
            input.assignee,
            input.author_sub,
            input.author_name,
            input.author_role,
            input.snapshot_hash64.map(u64_to_sql_i64),
            field_revs_json,
            input.created_at_ms,
            attachments_json,
        ])?;

        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(AnnotationRecord {
            annotation_id: input.annotation_id.clone(),
            doc_id: input.doc_id.clone(),
            created_rev_id: input.created_rev_id.clone(),
            anchored_rev_id: input.created_rev_id.clone(),
            layout_name,
            kind: input.kind.clone(),
            anchor_mode: input.anchor_mode.clone(),
            entity_handle: input.entity_handle,
            viewport_id: input.viewport_id,
            entity_geom_hash32: input.entity_geom_hash32,
            entity_bbox_wcs_json: input.entity_bbox_wcs_json.clone(),
            anchor_wcs_json: input.anchor_wcs_json.clone(),
            geometry_json: input.geometry_json.clone(),
            style_json: input.style_json.clone(),
            content_text: input.content_text.clone(),
            status: input.status.clone(),
            severity: input.severity.clone(),
            assignee: input.assignee.clone(),
            author_sub: input.author_sub.clone(),
            author_name: input.author_name.clone(),
            author_role: input.author_role.clone(),
            snapshot_hash64: input.snapshot_hash64,
            attachments_json,
            item_rev: 1,
            field_revs,
            deleted_at_ms: None,
            created_at_ms: input.created_at_ms,
            updated_at_ms: input.created_at_ms,
        })
    }

    /// Fetches a single active (`deleted_at_ms IS NULL`) annotation and its ordered replies.
    pub fn get_annotation(
        &self,
        doc_id: &str,
        annotation_id: &str,
    ) -> Result<Option<(AnnotationRecord, Vec<AnnotationReplyRecord>)>, StorageError> {
        let mut conn = self.lock_read()?;
        let tx = conn.transaction()?;
        let Some(ann) = query_annotation_row(&tx, doc_id, annotation_id)? else {
            return Ok(None);
        };
        if ann.deleted_at_ms.is_some() {
            return Ok(None);
        }
        let replies = query_replies_for_annotation(&tx, &ann.annotation_id)?;
        tx.commit()?;
        Ok(Some((ann, replies)))
    }

    /// Fetches a single annotation (including soft-deleted tombstones) and its ordered replies.
    pub fn get_annotation_raw(
        &self,
        doc_id: &str,
        annotation_id: &str,
    ) -> Result<Option<(AnnotationRecord, Vec<AnnotationReplyRecord>)>, StorageError> {
        let mut conn = self.lock_read()?;
        let tx = conn.transaction()?;
        let rec = query_annotation_row(&tx, doc_id, annotation_id)?;
        let Some(ann) = rec else {
            return Ok(None);
        };
        let replies = query_replies_for_annotation(&tx, &ann.annotation_id)?;
        tx.commit()?;
        Ok(Some((ann, replies)))
    }

    /// Lists all active (`deleted_at_ms IS NULL`) annotations for `doc_id`, optionally filtered
    /// by NFC+trimmed `layout_name`, along with each annotation's ordered reply list fetched in a
    /// single batched SQL query (no `N+1` queries).
    pub fn list_annotations(
        &self,
        doc_id: &str,
        layout_name: Option<&str>,
    ) -> Result<Vec<(AnnotationRecord, Vec<AnnotationReplyRecord>)>, StorageError> {
        let mut conn = self.lock_read()?;
        let tx = conn.transaction()?;
        let mut anns = Vec::new();
        let mut replies_by_ann: std::collections::HashMap<String, Vec<AnnotationReplyRecord>> =
            std::collections::HashMap::new();

        if let Some(raw_layout) = layout_name {
            let norm = normalize_layout_name(raw_layout);
            {
                let mut stmt = tx.prepare_cached(
                    "SELECT annotation_id, doc_id, created_rev_id, anchored_rev_id, layout_name,
                            kind, anchor_mode, entity_handle, viewport_id, entity_geom_hash32,
                            entity_bbox_wcs_json, anchor_wcs_json, geometry_json, style_json,
                            content_text, status, severity, assignee,
                            author_sub, author_name, author_role,
                            snapshot_hash64, item_rev, field_revs_json,
                            deleted_at_ms, created_at_ms, updated_at_ms, attachments_json
                     FROM xcad_annotations
                     WHERE doc_id = ?1 AND layout_name = ?2 AND deleted_at_ms IS NULL
                     ORDER BY created_at_ms ASC, annotation_id ASC",
                )?;
                let rows = stmt.query_map(params![doc_id, norm], map_annotation_row)?;
                for item in rows {
                    anns.push(item?);
                }
            }
            if !anns.is_empty() {
                let mut r_stmt = tx.prepare_cached(
                    "SELECT r.reply_id, r.annotation_id, r.author_sub, r.author_name,
                            r.author_role, r.body, r.status_transition, r.created_at_ms
                     FROM xcad_annotation_replies r
                     INNER JOIN xcad_annotations a ON a.annotation_id = r.annotation_id
                     WHERE a.doc_id = ?1 AND a.layout_name = ?2 AND a.deleted_at_ms IS NULL
                     ORDER BY r.created_at_ms ASC, r.reply_id ASC",
                )?;
                let r_rows = r_stmt.query_map(params![doc_id, norm], map_annotation_reply_row)?;
                for item in r_rows {
                    let rep = item?;
                    replies_by_ann
                        .entry(rep.annotation_id.clone())
                        .or_default()
                        .push(rep);
                }
            }
        } else {
            {
                let mut stmt = tx.prepare_cached(
                    "SELECT annotation_id, doc_id, created_rev_id, anchored_rev_id, layout_name,
                            kind, anchor_mode, entity_handle, viewport_id, entity_geom_hash32,
                            entity_bbox_wcs_json, anchor_wcs_json, geometry_json, style_json,
                            content_text, status, severity, assignee,
                            author_sub, author_name, author_role,
                            snapshot_hash64, item_rev, field_revs_json,
                            deleted_at_ms, created_at_ms, updated_at_ms, attachments_json
                     FROM xcad_annotations
                     WHERE doc_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY created_at_ms ASC, annotation_id ASC",
                )?;
                let rows = stmt.query_map(params![doc_id], map_annotation_row)?;
                for item in rows {
                    anns.push(item?);
                }
            }
            if !anns.is_empty() {
                let mut r_stmt = tx.prepare_cached(
                    "SELECT r.reply_id, r.annotation_id, r.author_sub, r.author_name,
                            r.author_role, r.body, r.status_transition, r.created_at_ms
                     FROM xcad_annotation_replies r
                     INNER JOIN xcad_annotations a ON a.annotation_id = r.annotation_id
                     WHERE a.doc_id = ?1 AND a.deleted_at_ms IS NULL
                     ORDER BY r.created_at_ms ASC, r.reply_id ASC",
                )?;
                let r_rows = r_stmt.query_map(params![doc_id], map_annotation_reply_row)?;
                for item in r_rows {
                    let rep = item?;
                    replies_by_ann
                        .entry(rep.annotation_id.clone())
                        .or_default()
                        .push(rep);
                }
            }
        }
        tx.commit()?;

        let mut out = Vec::with_capacity(anns.len());
        for ann in anns {
            let replies = replies_by_ann
                .remove(&ann.annotation_id)
                .unwrap_or_default();
            out.push((ann, replies));
        }
        Ok(out)
    }

    /// Transactionally applies a 7-field-group optimistic patch (`P-15`).
    /// Disjoint fields auto-merge cleanly; any modified field whose `field_revs[f] > base_rev`
    /// with a differing target value, or any future `base_rev > cur.item_rev`, rolls back and
    /// returns `Conflict`. Requires `base_rev >= 1`.
    pub fn patch_annotation_optimistic(
        &self,
        doc_id: &str,
        annotation_id: &str,
        base_rev: i64,
        patch: &AnnotationPatchInput,
        updated_at_ms: i64,
    ) -> Result<AnnotationMutationOutcome, StorageError> {
        if base_rev < 1 {
            return Err(StorageError::InvalidInput(
                "baseRev must be >= 1".to_string(),
            ));
        }
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let Some(mut cur) = query_annotation_row(&tx, doc_id, annotation_id)? else {
            return Ok(AnnotationMutationOutcome::NotFound);
        };
        if cur.deleted_at_ms.is_some() {
            return Ok(AnnotationMutationOutcome::Deleted { latest: cur });
        }

        let geom_changed = patch
            .geometry_json
            .as_ref()
            .is_some_and(|v| v != &cur.geometry_json)
            || patch
                .anchor_wcs_json
                .as_ref()
                .is_some_and(|v| v != &cur.anchor_wcs_json)
            || patch
                .entity_bbox_wcs_json
                .as_ref()
                .is_some_and(|v| v != &cur.entity_bbox_wcs_json);
        let style_changed = patch
            .style_json
            .as_ref()
            .is_some_and(|v| v != &cur.style_json);
        let content_changed = patch
            .content_text
            .as_ref()
            .is_some_and(|v| v != &cur.content_text);
        let status_changed = patch.status.as_ref().is_some_and(|v| v != &cur.status);
        let severity_changed = patch.severity.as_ref().is_some_and(|v| v != &cur.severity);
        let assignee_changed = patch.assignee.as_ref().is_some_and(|v| v != &cur.assignee);
        let snapshot_changed = patch
            .snapshot_hash64
            .is_some_and(|v| v != cur.snapshot_hash64);
        let attachments_changed = patch
            .attachments_json
            .as_ref()
            .is_some_and(|v| v != &cur.attachments_json);

        if base_rev > cur.item_rev {
            let mut fields = Vec::new();
            if geom_changed {
                fields.push("geometry".to_string());
            }
            if style_changed {
                fields.push("style".to_string());
            }
            if content_changed {
                fields.push("contentText".to_string());
            }
            if status_changed {
                fields.push("status".to_string());
            }
            if severity_changed {
                fields.push("severity".to_string());
            }
            if assignee_changed {
                fields.push("assignee".to_string());
            }
            if snapshot_changed {
                fields.push("snapshot".to_string());
            }
            if attachments_changed {
                fields.push("attachments".to_string());
            }
            if fields.is_empty() {
                fields.push("itemRev".to_string());
            }
            return Ok(AnnotationMutationOutcome::Conflict {
                latest: cur,
                conflicting_fields: fields,
            });
        }

        let mut conflicting_fields = Vec::new();
        if geom_changed && cur.field_revs.geometry > base_rev {
            conflicting_fields.push("geometry".to_string());
        }
        if style_changed && cur.field_revs.style > base_rev {
            conflicting_fields.push("style".to_string());
        }
        if content_changed && cur.field_revs.content_text > base_rev {
            conflicting_fields.push("contentText".to_string());
        }
        if status_changed && cur.field_revs.status > base_rev {
            conflicting_fields.push("status".to_string());
        }
        if severity_changed && cur.field_revs.severity > base_rev {
            conflicting_fields.push("severity".to_string());
        }
        if assignee_changed && cur.field_revs.assignee > base_rev {
            conflicting_fields.push("assignee".to_string());
        }
        if snapshot_changed && cur.field_revs.snapshot > base_rev {
            conflicting_fields.push("snapshot".to_string());
        }
        if attachments_changed && cur.field_revs.snapshot > base_rev {
            conflicting_fields.push("attachments".to_string());
        }

        if !conflicting_fields.is_empty() {
            return Ok(AnnotationMutationOutcome::Conflict {
                latest: cur,
                conflicting_fields,
            });
        }

        let any_change = geom_changed
            || style_changed
            || content_changed
            || status_changed
            || severity_changed
            || assignee_changed
            || snapshot_changed
            || attachments_changed;
        if !any_change {
            return Ok(AnnotationMutationOutcome::Updated(cur));
        }

        if let Some(Some(snap_hash)) = patch.snapshot_hash64 {
            ensure_doc_snapshot_access(&tx, doc_id, snap_hash)?;
        }

        let new_rev = cur.item_rev.saturating_add(1);
        if geom_changed {
            if let Some(ref g) = patch.geometry_json {
                cur.geometry_json = g.clone();
            }
            if let Some(ref a) = patch.anchor_wcs_json {
                cur.anchor_wcs_json = a.clone();
            }
            if let Some(ref b) = patch.entity_bbox_wcs_json {
                cur.entity_bbox_wcs_json = b.clone();
            }
            cur.field_revs.geometry = new_rev;
        }
        if style_changed {
            if let Some(ref s) = patch.style_json {
                cur.style_json = s.clone();
            }
            cur.field_revs.style = new_rev;
        }
        if content_changed {
            if let Some(ref c) = patch.content_text {
                cur.content_text = c.clone();
            }
            cur.field_revs.content_text = new_rev;
        }
        if status_changed {
            if let Some(ref st) = patch.status {
                cur.status = st.clone();
            }
            cur.field_revs.status = new_rev;
        }
        if severity_changed {
            if let Some(ref sev) = patch.severity {
                cur.severity = sev.clone();
            }
            cur.field_revs.severity = new_rev;
        }
        if assignee_changed {
            if let Some(ref a) = patch.assignee {
                cur.assignee = a.clone();
            }
            cur.field_revs.assignee = new_rev;
        }
        if snapshot_changed || attachments_changed {
            if let Some(sn) = patch.snapshot_hash64 {
                cur.snapshot_hash64 = sn;
            }
            if let Some(ref att) = patch.attachments_json {
                cur.attachments_json = att.clone();
            }
            cur.field_revs.snapshot = new_rev;
        }

        cur.item_rev = new_rev;
        cur.updated_at_ms = updated_at_ms;
        let field_revs_json = serde_json::to_string(&cur.field_revs).map_err(|e| {
            StorageError::InvalidInput(format!("failed serializing field_revs: {e}"))
        })?;

        tx.execute(
            "UPDATE xcad_annotations
             SET entity_bbox_wcs_json = ?1, anchor_wcs_json = ?2, geometry_json = ?3,
                 style_json = ?4, content_text = ?5, status = ?6, severity = ?7,
                 assignee = ?8, snapshot_hash64 = ?9, item_rev = ?10,
                 field_revs_json = ?11, updated_at_ms = ?12, attachments_json = ?13
             WHERE doc_id = ?14 AND annotation_id = ?15 AND deleted_at_ms IS NULL",
            params![
                cur.entity_bbox_wcs_json,
                cur.anchor_wcs_json,
                cur.geometry_json,
                cur.style_json,
                cur.content_text,
                cur.status,
                cur.severity,
                cur.assignee,
                cur.snapshot_hash64.map(u64_to_sql_i64),
                cur.item_rev,
                field_revs_json,
                cur.updated_at_ms,
                cur.attachments_json,
                doc_id,
                annotation_id,
            ],
        )?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(AnnotationMutationOutcome::Updated(cur))
    }

    /// Transactionally inserts a reply and (when `status_transition` is `Some`) checks optional
    /// `base_rev` optimistic concurrency against `field_revs.status` / `item_rev`, updates `status`,
    /// increments `item_rev`, and records `field_revs.status = new_item_rev`.
    pub fn add_annotation_reply(
        &self,
        doc_id: &str,
        annotation_id: &str,
        input: &NewAnnotationReplyInput,
    ) -> Result<ReplyMutationOutcome, StorageError> {
        if let Some(base_rev) = input.base_rev {
            if base_rev < 1 {
                return Err(StorageError::InvalidInput(
                    "baseRev must be >= 1".to_string(),
                ));
            }
        }
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let Some(mut cur) = query_annotation_row(&tx, doc_id, annotation_id)? else {
            return Ok(ReplyMutationOutcome::NotFound);
        };
        if cur.deleted_at_ms.is_some() {
            return Ok(ReplyMutationOutcome::Deleted { latest: cur });
        }

        if let (Some(ref new_status), Some(base_rev)) = (&input.status_transition, input.base_rev) {
            if base_rev > cur.item_rev
                || (cur.field_revs.status > base_rev && new_status != &cur.status)
            {
                return Ok(ReplyMutationOutcome::Conflict {
                    latest: cur,
                    conflicting_fields: vec!["status".to_string()],
                });
            }
        }

        tx.execute(
            "INSERT INTO xcad_annotation_replies (
                reply_id, annotation_id, author_sub, author_name, author_role,
                body, status_transition, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                input.reply_id,
                annotation_id,
                input.author_sub,
                input.author_name,
                input.author_role,
                input.body,
                input.status_transition,
                input.created_at_ms,
            ],
        )?;

        if let Some(ref new_status) = input.status_transition {
            let new_rev = cur.item_rev.saturating_add(1);
            cur.status = new_status.clone();
            cur.item_rev = new_rev;
            cur.field_revs.status = new_rev;
            cur.updated_at_ms = input.created_at_ms;
            let field_revs_json = serde_json::to_string(&cur.field_revs).map_err(|e| {
                StorageError::InvalidInput(format!("failed serializing field_revs: {e}"))
            })?;
            tx.execute(
                "UPDATE xcad_annotations
                 SET status = ?1, item_rev = ?2, field_revs_json = ?3, updated_at_ms = ?4
                 WHERE doc_id = ?5 AND annotation_id = ?6 AND deleted_at_ms IS NULL",
                params![
                    cur.status,
                    cur.item_rev,
                    field_revs_json,
                    cur.updated_at_ms,
                    doc_id,
                    annotation_id,
                ],
            )?;
        }

        tx.commit()?;
        self.telemetry.record_tx_commit();
        let reply = AnnotationReplyRecord {
            reply_id: input.reply_id.clone(),
            annotation_id: annotation_id.to_string(),
            author_sub: input.author_sub.clone(),
            author_name: input.author_name.clone(),
            author_role: input.author_role.clone(),
            body: input.body.clone(),
            status_transition: input.status_transition.clone(),
            created_at_ms: input.created_at_ms,
        };
        Ok(ReplyMutationOutcome::Added {
            annotation: cur,
            reply,
        })
    }

    /// Transactionally reanchors an entity-anchored annotation onto `target_rev_id`, translating
    /// geometry/anchor/bbox, updating `entity_geom_hash32` and `anchored_rev_id` while preserving
    /// immutable `created_rev_id`. Guarded by `base_rev` (`>= 1` and `<= item_rev`) on `geometry`.
    #[allow(clippy::too_many_arguments)]
    pub fn reanchor_annotation(
        &self,
        doc_id: &str,
        annotation_id: &str,
        base_rev: i64,
        target_rev_id: &str,
        new_geometry_json: &str,
        new_anchor_wcs_json: &str,
        new_entity_bbox_wcs_json: &str,
        new_geom_hash32: u32,
        updated_at_ms: i64,
    ) -> Result<AnnotationMutationOutcome, StorageError> {
        if base_rev < 1 {
            return Err(StorageError::InvalidInput(
                "baseRev must be >= 1".to_string(),
            ));
        }
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let Some(mut cur) = query_annotation_row(&tx, doc_id, annotation_id)? else {
            return Ok(AnnotationMutationOutcome::NotFound);
        };
        if cur.deleted_at_ms.is_some() {
            return Ok(AnnotationMutationOutcome::Deleted { latest: cur });
        }
        if base_rev > cur.item_rev || cur.field_revs.geometry > base_rev {
            return Ok(AnnotationMutationOutcome::Conflict {
                latest: cur,
                conflicting_fields: vec!["geometry".to_string()],
            });
        }

        let new_rev = cur.item_rev.saturating_add(1);
        cur.anchored_rev_id = target_rev_id.to_string();
        cur.geometry_json = new_geometry_json.to_string();
        cur.anchor_wcs_json = new_anchor_wcs_json.to_string();
        cur.entity_bbox_wcs_json = Some(new_entity_bbox_wcs_json.to_string());
        cur.entity_geom_hash32 = new_geom_hash32;
        cur.item_rev = new_rev;
        cur.field_revs.geometry = new_rev;
        cur.updated_at_ms = updated_at_ms;
        let field_revs_json = serde_json::to_string(&cur.field_revs).map_err(|e| {
            StorageError::InvalidInput(format!("failed serializing field_revs: {e}"))
        })?;

        tx.execute(
            "UPDATE xcad_annotations
             SET anchored_rev_id = ?1, entity_geom_hash32 = ?2, entity_bbox_wcs_json = ?3,
                 anchor_wcs_json = ?4, geometry_json = ?5, item_rev = ?6,
                 field_revs_json = ?7, updated_at_ms = ?8
             WHERE doc_id = ?9 AND annotation_id = ?10 AND deleted_at_ms IS NULL",
            params![
                cur.anchored_rev_id,
                i64::from(cur.entity_geom_hash32),
                cur.entity_bbox_wcs_json,
                cur.anchor_wcs_json,
                cur.geometry_json,
                cur.item_rev,
                field_revs_json,
                cur.updated_at_ms,
                doc_id,
                annotation_id,
            ],
        )?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(AnnotationMutationOutcome::Updated(cur))
    }

    /// Soft-deletes a single active annotation (`deleted_at_ms IS NULL`).
    pub fn soft_delete_annotation(
        &self,
        doc_id: &str,
        annotation_id: &str,
        deleted_at_ms: i64,
    ) -> Result<AnnotationMutationOutcome, StorageError> {
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let Some(mut cur) = query_annotation_row(&tx, doc_id, annotation_id)? else {
            return Ok(AnnotationMutationOutcome::NotFound);
        };
        if cur.deleted_at_ms.is_some() {
            return Ok(AnnotationMutationOutcome::Deleted { latest: cur });
        }

        cur.deleted_at_ms = Some(deleted_at_ms);
        cur.updated_at_ms = deleted_at_ms;
        cur.item_rev = cur.item_rev.saturating_add(1);

        tx.execute(
            "UPDATE xcad_annotations
             SET deleted_at_ms = ?1, updated_at_ms = ?1, item_rev = ?2
             WHERE doc_id = ?3 AND annotation_id = ?4 AND deleted_at_ms IS NULL",
            params![deleted_at_ms, cur.item_rev, doc_id, annotation_id],
        )?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(AnnotationMutationOutcome::Updated(cur))
    }

    /// Batch soft-deletes all active annotations on `(doc_id, layout_name)` (`A-09`).
    pub fn soft_delete_annotations_for_layout(
        &self,
        doc_id: &str,
        layout_name: &str,
        deleted_at_ms: i64,
    ) -> Result<usize, StorageError> {
        let norm = normalize_layout_name(layout_name);
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE xcad_annotations
             SET deleted_at_ms = ?1, updated_at_ms = ?1, item_rev = item_rev + 1
             WHERE doc_id = ?2 AND layout_name = ?3 AND deleted_at_ms IS NULL",
            params![deleted_at_ms, doc_id, norm],
        )?;
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(changed)
    }

    /// Lists active entity-anchored annotations anchored on `(anchored_rev_id, layout_name)`.
    pub fn list_entity_annotations_for_anchored_layout(
        &self,
        anchored_rev_id: &str,
        layout_name: &str,
    ) -> Result<Vec<AnnotationRecord>, StorageError> {
        let norm = normalize_layout_name(layout_name);
        let conn = self.lock_read()?;
        let mut stmt = conn.prepare_cached(
            "SELECT annotation_id, doc_id, created_rev_id, anchored_rev_id, layout_name,
                    kind, anchor_mode, entity_handle, viewport_id, entity_geom_hash32,
                    entity_bbox_wcs_json, anchor_wcs_json, geometry_json, style_json,
                    content_text, status, severity, assignee,
                    author_sub, author_name, author_role,
                    snapshot_hash64, item_rev, field_revs_json,
                    deleted_at_ms, created_at_ms, updated_at_ms, attachments_json
             FROM xcad_annotations
             WHERE anchored_rev_id = ?1 AND layout_name = ?2
               AND anchor_mode = 'entity' AND entity_handle != 0
               AND deleted_at_ms IS NULL",
        )?;
        let rows = stmt.query_map(params![anchored_rev_id, norm], map_annotation_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Updates cached `entity_geom_hash32` values after an in-place encoder upgrade rebuild of
    /// the same revision without altering `item_rev` or annotation geometry.
    pub fn update_annotation_geom_hashes_batch(
        &self,
        updates: &[(String, u32)],
    ) -> Result<usize, StorageError> {
        if updates.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock_write()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changed = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE xcad_annotations
                 SET entity_geom_hash32 = ?1
                 WHERE annotation_id = ?2 AND deleted_at_ms IS NULL",
            )?;
            for (annotation_id, new_hash) in updates {
                changed += stmt.execute(params![i64::from(*new_hash), annotation_id])?;
            }
        }
        tx.commit()?;
        self.telemetry.record_tx_commit();
        Ok(changed)
    }

    /// Checks whether `doc_id` is authorized to reference `snapshot_hash64`.
    pub fn has_doc_snapshot_access(
        &self,
        doc_id: &str,
        snapshot_hash64: u64,
    ) -> Result<bool, StorageError> {
        let conn = self.lock_read()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM xcad_doc_snapshot_access WHERE doc_id = ?1 AND snapshot_hash64 = ?2",
                params![doc_id, u64_to_sql_i64(snapshot_hash64)],
                |row| row.get(0),
            )
            .optional()?;
        Ok(exists.is_some())
    }
}

fn ensure_doc_snapshot_access(
    tx: &rusqlite::Transaction<'_>,
    doc_id: &str,
    snapshot_hash64: u64,
) -> Result<(), StorageError> {
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM xcad_doc_snapshot_access WHERE doc_id = ?1 AND snapshot_hash64 = ?2",
            params![doc_id, u64_to_sql_i64(snapshot_hash64)],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(StorageError::InvalidInput(format!(
            "snapshot '{}' is not authorized for document '{doc_id}'",
            format_u64_hex(snapshot_hash64)
        )));
    }
    Ok(())
}

fn query_annotation_row(
    conn: &Connection,
    doc_id: &str,
    annotation_id: &str,
) -> Result<Option<AnnotationRecord>, StorageError> {
    let rec = conn
        .prepare_cached(
            "SELECT annotation_id, doc_id, created_rev_id, anchored_rev_id, layout_name,
                    kind, anchor_mode, entity_handle, viewport_id, entity_geom_hash32,
                    entity_bbox_wcs_json, anchor_wcs_json, geometry_json, style_json,
                    content_text, status, severity, assignee,
                    author_sub, author_name, author_role,
                    snapshot_hash64, item_rev, field_revs_json,
                    deleted_at_ms, created_at_ms, updated_at_ms, attachments_json
             FROM xcad_annotations
             WHERE doc_id = ?1 AND annotation_id = ?2",
        )?
        .query_row(params![doc_id, annotation_id], map_annotation_row)
        .optional()?;
    Ok(rec)
}

fn query_replies_for_annotation(
    conn: &Connection,
    annotation_id: &str,
) -> Result<Vec<AnnotationReplyRecord>, StorageError> {
    let mut stmt = conn.prepare_cached(
        "SELECT reply_id, annotation_id, author_sub, author_name, author_role,
                body, status_transition, created_at_ms
         FROM xcad_annotation_replies
         WHERE annotation_id = ?1
         ORDER BY created_at_ms ASC, reply_id ASC",
    )?;
    let rows = stmt.query_map(params![annotation_id], map_annotation_reply_row)?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn map_annotation_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AnnotationRecord> {
    let item_rev: i64 = row.get(22)?;
    let field_revs_raw: String = row.get(23)?;
    let field_revs: AnnotationFieldRevs = serde_json::from_str(&field_revs_raw)
        .unwrap_or_else(|_| AnnotationFieldRevs::initial(item_rev));
    Ok(AnnotationRecord {
        annotation_id: row.get(0)?,
        doc_id: row.get(1)?,
        created_rev_id: row.get(2)?,
        anchored_rev_id: row.get(3)?,
        layout_name: row.get(4)?,
        kind: row.get(5)?,
        anchor_mode: row.get(6)?,
        entity_handle: sql_i64_to_u64(row.get::<_, i64>(7)?),
        viewport_id: row.get::<_, i64>(8)? as u8,
        entity_geom_hash32: row.get::<_, i64>(9)? as u32,
        entity_bbox_wcs_json: row.get(10)?,
        anchor_wcs_json: row.get(11)?,
        geometry_json: row.get(12)?,
        style_json: row.get(13)?,
        content_text: row.get(14)?,
        status: row.get(15)?,
        severity: row.get(16)?,
        assignee: row.get(17)?,
        author_sub: row.get(18)?,
        author_name: row.get(19)?,
        author_role: row.get(20)?,
        snapshot_hash64: row.get::<_, Option<i64>>(21)?.map(sql_i64_to_u64),
        attachments_json: row.get(27)?,
        item_rev,
        field_revs,
        deleted_at_ms: row.get(24)?,
        created_at_ms: row.get(25)?,
        updated_at_ms: row.get(26)?,
    })
}

fn map_annotation_reply_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AnnotationReplyRecord> {
    Ok(AnnotationReplyRecord {
        reply_id: row.get(0)?,
        annotation_id: row.get(1)?,
        author_sub: row.get(2)?,
        author_name: row.get(3)?,
        author_role: row.get(4)?,
        body: row.get(5)?,
        status_transition: row.get(6)?,
        created_at_ms: row.get(7)?,
    })
}

fn map_review_snapshot_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewSnapshotRecord> {
    Ok(ReviewSnapshotRecord {
        snapshot_hash64: sql_i64_to_u64(row.get::<_, i64>(0)?),
        mime_type: row.get(1)?,
        width: row.get::<_, i64>(2)? as u32,
        height: row.get::<_, i64>(3)? as u32,
        vol_seq: row.get::<_, i64>(4)? as u32,
        offset: row.get::<_, i64>(5)? as u64,
        stored_len: row.get::<_, i64>(6)? as u64,
    })
}

fn map_bookmark_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BookmarkRecord> {
    Ok(BookmarkRecord {
        bookmark_id: row.get(0)?,
        doc_id: row.get(1)?,
        layout_name: row.get(2)?,
        title: row.get(3)?,
        bbox_wcs_json: row.get(4)?,
        author_name: row.get(5)?,
        created_at_ms: row.get(6)?,
    })
}

fn format_doc_cursor(created_at_ms: i64, doc_id: &str) -> String {
    let mut hex_id = String::with_capacity(doc_id.len() * 2);
    for b in doc_id.as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex_id, "{b:02x}");
    }
    format!("{created_at_ms}:{hex_id}")
}

fn parse_doc_cursor(cursor: &str) -> Option<(i64, String)> {
    let (ts_str, hex_id) = cursor.trim().split_once(':')?;
    let ts = ts_str.parse::<i64>().ok()?;
    if !hex_id.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex_id.len() / 2);
    let (pairs, rem) = hex_id.as_bytes().as_chunks::<2>();
    if !rem.is_empty() {
        return None;
    }
    for pair in pairs {
        let s = std::str::from_utf8(pair).ok()?;
        let byte = u8::from_str_radix(s, 16).ok()?;
        bytes.push(byte);
    }
    let doc_id = String::from_utf8(bytes).ok()?;
    Some((ts, doc_id))
}

fn query_revisions_missing_raw_len(conn: &Connection) -> rusqlite::Result<Vec<(String, u32, u64)>> {
    let mut stmt = conn.prepare(
        "SELECT rev_id, source_vol_seq, source_offset
         FROM xcad_revisions
         WHERE source_raw_len IS NULL",
    )?;
    let rows = stmt.query_map([], |row| {
        let rev_id: String = row.get(0)?;
        let vol_seq = u32::try_from(row.get::<_, i64>(1)?).unwrap_or(0);
        let offset = u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0);
        Ok((rev_id, vol_seq, offset))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn apply_source_raw_len_backfill(
    conn: &mut Connection,
    updates: &[(String, i64)],
) -> rusqlite::Result<usize> {
    if updates.is_empty() {
        return Ok(0);
    }
    const MAX_ATTEMPTS: usize = 25;
    for attempt in 0..MAX_ATTEMPTS {
        let res = (|| -> rusqlite::Result<usize> {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut updated = 0usize;
            {
                let mut stmt = tx.prepare_cached(
                    "UPDATE xcad_revisions
                     SET source_raw_len = ?1
                     WHERE rev_id = ?2 AND source_raw_len IS NULL",
                )?;
                for (rev_id, raw_len) in updates {
                    updated += stmt.execute(params![raw_len, rev_id])?;
                }
            }
            tx.commit()?;
            Ok(updated)
        })();
        match res {
            Ok(count) => return Ok(count),
            Err(rusqlite::Error::SqliteFailure(err, _))
                if matches!(
                    err.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                ) && attempt + 1 < MAX_ATTEMPTS =>
            {
                let backoff_ms = ((attempt as u64 + 1) * 8).min(50);
                std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(0)
}

fn auto_backfill_source_raw_len_from_dir(
    conn: &mut Connection,
    db_parent_dir: &Path,
) -> Result<usize, StorageError> {
    let pending = query_revisions_missing_raw_len(conn)?;
    if pending.is_empty() {
        return Ok(0);
    }

    let packs_subdir = db_parent_dir.join("packs");
    let packs_store = if packs_subdir.is_dir() {
        PackStore::open(&packs_subdir).ok()
    } else {
        None
    };

    let mut flat_store: Option<PackStore> = None;
    let mut resolved: Vec<(String, i64)> = Vec::new();
    for (rev_id, vol_seq, offset) in pending {
        if vol_seq == 0 {
            continue;
        }
        if let Some(ref store) = packs_store {
            if let Ok(header) = store.read_slice_header_at(VolumeKind::Source, vol_seq, offset) {
                resolved.push((rev_id, i64::try_from(header.raw_len).unwrap_or(i64::MAX)));
                continue;
            }
        }
        let flat_vol_path = db_parent_dir.join(format!(
            "vol_{}_{:06}.xcpk",
            VolumeKind::Source.volume_id(),
            vol_seq
        ));
        if flat_vol_path.is_file() {
            if flat_store.is_none() {
                flat_store = PackStore::open(db_parent_dir).ok();
            }
            if let Some(ref store) = flat_store {
                if let Ok(header) = store.read_slice_header_at(VolumeKind::Source, vol_seq, offset)
                {
                    resolved.push((rev_id, i64::try_from(header.raw_len).unwrap_or(i64::MAX)));
                }
            }
        }
    }

    if resolved.is_empty() {
        return Ok(0);
    }
    let updated = apply_source_raw_len_backfill(conn, &resolved)?;
    Ok(updated)
}

fn map_document_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DocumentSummary> {
    Ok(DocumentSummary {
        doc_id: row.get(0)?,
        title: row.get(1)?,
        latest_rev_id: row.get(2)?,
        created_at_ms: row.get(3)?,
        updated_at_ms: row.get(4)?,
        thumbnail_hash64: row.get::<_, Option<i64>>(5)?.map(sql_i64_to_u64),
        file_size_bytes: row
            .get::<_, Option<i64>>(6)?
            .and_then(|v| u64::try_from(v).ok()),
    })
}

fn map_revision_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RevisionRecord> {
    Ok(RevisionRecord {
        rev_id: row.get(0)?,
        doc_id: row.get(1)?,
        rev_no: row.get(2)?,
        source_sha256: row.get(3)?,
        source_format: row.get(4)?,
        source_vol_seq: row.get::<_, i64>(5)? as u32,
        source_offset: row.get::<_, i64>(6)? as u64,
        source_stored_len: row.get::<_, i64>(7)? as u64,
        file_size_bytes: row
            .get::<_, Option<i64>>(8)?
            .and_then(|v| u64::try_from(v).ok()),
        status: row.get(9)?,
        created_at_ms: row.get(10)?,
    })
}

fn insert_layout_v3_rows(
    tx: &rusqlite::Transaction<'_>,
    layouts: &[NewLayoutV3Input],
) -> Result<(), StorageError> {
    if layouts.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached(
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
    )?;
    for lay in layouts {
        stmt.execute(params![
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
        ])?;
    }
    Ok(())
}

fn insert_tile_rows(
    tx: &rusqlite::Transaction<'_>,
    tiles: &[NewLayoutTileInput],
) -> Result<(), StorageError> {
    if tiles.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached(
        "INSERT OR REPLACE INTO xcad_layout_tiles (
            layout_id, tile_id, rev_id, hilbert_code,
            bbox_min_x, bbox_min_y, bbox_max_x, bbox_max_y,
            xcf_vol_seq, xcf_offset, xcf_stored_len, xcf_raw_len,
            etag_xxh3, prim_count, state
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?;
    for tile in tiles {
        stmt.execute(params![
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
        ])?;
    }
    Ok(())
}

fn insert_expected_raster_rows(
    tx: &rusqlite::Transaction<'_>,
    rev_id: &str,
    expected_rasters: &[String],
) -> Result<(), StorageError> {
    if expected_rasters.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached(
        "INSERT OR IGNORE INTO xcad_rev_expected_rasters (rev_id, normalized_basename)
         VALUES (?1, ?2)",
    )?;
    for basename in expected_rasters {
        stmt.execute(params![rev_id, basename])?;
    }
    Ok(())
}

fn insert_raster_asset_rows(
    tx: &rusqlite::Transaction<'_>,
    assets: &[RasterAssetRecord],
) -> Result<(), StorageError> {
    if assets.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached(
        "INSERT OR IGNORE INTO xcad_raster_assets (
            asset_hash64, mime_type, width, height, vol_seq, offset, stored_len
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for asset in assets {
        stmt.execute(params![
            u64_to_sql_i64(asset.asset_hash64),
            asset.mime_type,
            i64::from(asset.width),
            i64::from(asset.height),
            i64::from(asset.vol_seq),
            i64::try_from(asset.offset).unwrap_or(i64::MAX),
            i64::try_from(asset.stored_len).unwrap_or(i64::MAX),
        ])?;
    }
    Ok(())
}

fn insert_raster_ref_and_access_rows(
    tx: &rusqlite::Transaction<'_>,
    rev_id: &str,
    refs: &[(String, u64)],
) -> Result<(), StorageError> {
    if refs.is_empty() {
        return Ok(());
    }
    let mut upsert_ref_stmt = tx.prepare_cached(
        "INSERT OR REPLACE INTO xcad_rev_raster_refs (rev_id, normalized_basename, asset_hash64)
         VALUES (?1, ?2, ?3)",
    )?;
    // Append-only authorization set keeps previously embedded IMG0 hashes reachable
    // even after a basename is rebound to a newer image in Stage 2.
    let mut grant_access_stmt = tx.prepare_cached(
        "INSERT OR IGNORE INTO xcad_rev_raster_access (rev_id, asset_hash64)
         VALUES (?1, ?2)",
    )?;
    for (basename, hash64) in refs {
        let hash_i64 = u64_to_sql_i64(*hash64);
        upsert_ref_stmt.execute(params![rev_id, basename, hash_i64])?;
        grant_access_stmt.execute(params![rev_id, hash_i64])?;
    }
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

fn map_conversion_job_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversionJobRecord> {
    Ok(ConversionJobRecord {
        job_id: row.get(0)?,
        status: row.get(1)?,
        scope: row.get(2)?,
        requested_layout: row.get(3)?,
        include_search: row.get::<_, i64>(4)? != 0,
        notify_url: row.get(5)?,
        ext_data: row.get(6)?,
        source_filename: row.get(7)?,
        source_format: row.get(8)?,
        source_vol_seq: row.get::<_, i64>(9)? as u32,
        source_offset: row.get::<_, i64>(10)? as u64,
        source_stored_len: row.get::<_, i64>(11)? as u64,
        error_message: row.get(12)?,
        created_at_ms: row.get(13)?,
        started_at_ms: row.get(14)?,
        finished_at_ms: row.get(15)?,
    })
}

fn map_conversion_artifact_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ConversionArtifactRecord> {
    Ok(ConversionArtifactRecord {
        artifact_id: row.get(0)?,
        job_id: row.get(1)?,
        layout_index: row.get(2)?,
        layout_nick_name: row.get(3)?,
        layout_global_name: row.get(4)?,
        layout_handle_hex: row.get(5)?,
        is_paper: row.get::<_, i64>(6)? != 0,
        xcf_mode: row.get(7)?,
        encoder_version: row.get(8)?,
        prim_count: row.get::<_, i64>(9)? as u32,
        tile_count: row.get::<_, i64>(10)? as u32,
        inline_raster_count: row.get::<_, i64>(11)? as u32,
        search_run_count: row.get::<_, i64>(12)? as u32,
        byte_len: row.get::<_, i64>(13)? as u64,
        etag: row.get(14)?,
        pack_vol_seq: row.get::<_, i64>(15)? as u32,
        pack_offset: row.get::<_, i64>(16)? as u64,
        pack_stored_len: row.get::<_, i64>(17)? as u64,
        created_at_ms: row.get(18)?,
    })
}

impl StorageRepo {
    /// Inserts a newly queued external async conversion job.
    pub fn insert_conversion_job(&self, input: &NewConversionJobInput) -> Result<(), StorageError> {
        let writer = self.lock_write()?;
        writer.execute(
            "INSERT INTO xcad_conversion_jobs (
                job_id, status, scope, requested_layout, include_search,
                notify_url, ext_data, source_filename, source_format,
                source_vol_seq, source_offset, source_stored_len, created_at_ms
            ) VALUES (?1, 'queued', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                input.job_id,
                input.scope,
                input.requested_layout,
                i64::from(input.include_search),
                input.notify_url,
                input.ext_data,
                input.source_filename,
                input.source_format,
                i64::from(input.source_vol_seq),
                input.source_offset as i64,
                input.source_stored_len as i64,
                input.created_at_ms,
            ],
        )?;
        Ok(())
    }

    /// Transitions a conversion job from `'queued'` to `'running'`.
    pub fn mark_conversion_job_running(
        &self,
        job_id: &str,
        started_at_ms: i64,
    ) -> Result<(), StorageError> {
        let writer = self.lock_write()?;
        writer.execute(
            "UPDATE xcad_conversion_jobs SET status = 'running', started_at_ms = ?2 WHERE job_id = ?1",
            params![job_id, started_at_ms],
        )?;
        Ok(())
    }

    /// Atomically persists generated conversion artifacts and marks the job `'succeeded'`.
    pub fn complete_conversion_job_succeeded(
        &self,
        job_id: &str,
        source_format: &str,
        artifacts: &[NewConversionArtifactInput],
        finished_at_ms: i64,
    ) -> Result<(), StorageError> {
        let mut writer = self.lock_write()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO xcad_conversion_artifacts (
                    artifact_id, job_id, layout_index, layout_nick_name, layout_global_name,
                    layout_handle_hex, is_paper, xcf_mode, encoder_version,
                    prim_count, tile_count, inline_raster_count, search_run_count,
                    byte_len, etag, pack_vol_seq, pack_offset, pack_stored_len, created_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            )?;
            for a in artifacts {
                stmt.execute(params![
                    a.artifact_id,
                    a.job_id,
                    a.layout_index,
                    a.layout_nick_name,
                    a.layout_global_name,
                    a.layout_handle_hex,
                    i64::from(a.is_paper),
                    a.xcf_mode,
                    a.encoder_version,
                    i64::from(a.prim_count),
                    i64::from(a.tile_count),
                    i64::from(a.inline_raster_count),
                    i64::from(a.search_run_count),
                    a.byte_len as i64,
                    a.etag,
                    i64::from(a.pack_vol_seq),
                    a.pack_offset as i64,
                    a.pack_stored_len as i64,
                    a.created_at_ms,
                ])?;
            }
        }
        tx.execute(
            "UPDATE xcad_conversion_jobs
             SET status = 'succeeded', source_format = ?2, error_message = NULL, finished_at_ms = ?3
             WHERE job_id = ?1",
            params![job_id, source_format, finished_at_ms],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Marks a conversion job `'failed'` with a sanitized error message.
    pub fn mark_conversion_job_failed(
        &self,
        job_id: &str,
        error_message: &str,
        finished_at_ms: i64,
    ) -> Result<(), StorageError> {
        let writer = self.lock_write()?;
        writer.execute(
            "UPDATE xcad_conversion_jobs
             SET status = 'failed', error_message = ?2, finished_at_ms = ?3
             WHERE job_id = ?1",
            params![job_id, error_message, finished_at_ms],
        )?;
        Ok(())
    }

    /// Reconciles any conversion jobs left in `'queued'` or `'running'` across a server restart
    /// by marking them `'failed'` so callers never observe indefinitely stuck jobs.
    pub fn fail_incomplete_conversion_jobs(
        &self,
        reason: &str,
        finished_at_ms: i64,
    ) -> Result<usize, StorageError> {
        let writer = self.lock_write()?;
        let updated = writer.execute(
            "UPDATE xcad_conversion_jobs
             SET status = 'failed', error_message = ?1, finished_at_ms = ?2
             WHERE status IN ('queued', 'running')",
            params![reason, finished_at_ms],
        )?;
        Ok(updated)
    }

    /// Reads a conversion job along with its ordered artifacts.
    pub fn get_conversion_job(
        &self,
        job_id: &str,
    ) -> Result<Option<ConversionJobDetail>, StorageError> {
        let reader = self.lock_read()?;
        let job = reader
            .query_row(
                "SELECT job_id, status, scope, requested_layout, include_search,
                        notify_url, ext_data, source_filename, source_format,
                        source_vol_seq, source_offset, source_stored_len,
                        error_message, created_at_ms, started_at_ms, finished_at_ms
                 FROM xcad_conversion_jobs WHERE job_id = ?1",
                params![job_id],
                map_conversion_job_row,
            )
            .optional()?;
        let Some(job) = job else {
            return Ok(None);
        };
        let mut stmt = reader.prepare_cached(
            "SELECT artifact_id, job_id, layout_index, layout_nick_name, layout_global_name,
                    layout_handle_hex, is_paper, xcf_mode, encoder_version,
                    prim_count, tile_count, inline_raster_count, search_run_count,
                    byte_len, etag, pack_vol_seq, pack_offset, pack_stored_len, created_at_ms
             FROM xcad_conversion_artifacts
             WHERE job_id = ?1
             ORDER BY layout_index ASC",
        )?;
        let rows = stmt.query_map(params![job_id], map_conversion_artifact_row)?;
        let mut artifacts = Vec::new();
        for row in rows {
            artifacts.push(row?);
        }
        Ok(Some(ConversionJobDetail { job, artifacts }))
    }

    /// Reads a single conversion artifact scoped to `job_id`.
    pub fn get_conversion_artifact(
        &self,
        job_id: &str,
        artifact_id: &str,
    ) -> Result<Option<ConversionArtifactRecord>, StorageError> {
        let reader = self.lock_read()?;
        let artifact = reader
            .query_row(
                "SELECT artifact_id, job_id, layout_index, layout_nick_name, layout_global_name,
                        layout_handle_hex, is_paper, xcf_mode, encoder_version,
                        prim_count, tile_count, inline_raster_count, search_run_count,
                        byte_len, etag, pack_vol_seq, pack_offset, pack_stored_len, created_at_ms
                 FROM xcad_conversion_artifacts
                 WHERE job_id = ?1 AND artifact_id = ?2",
                params![job_id, artifact_id],
                map_conversion_artifact_row,
            )
            .optional()?;
        Ok(artifact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(unix)]
    #[test]
    fn uri_parent_distinguishes_literal_authority_from_escaped_slashes() {
        for (uri, parent) in [
            ("file://localhost/drawings/meta.db", "/drawings"),
            (
                "file:%2F%2Flocalhost/drawings/meta.db",
                "//localhost/drawings",
            ),
            ("file:drawings/meta.db%00unused/sub/file", "drawings"),
        ] {
            let target = classify_sqlite_open_target(Path::new(uri));
            assert_eq!(
                target.ensure_parent_dir.as_deref(),
                Some(Path::new(parent)),
                "{uri}"
            );
        }
    }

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
            source_raw_len: Some(512),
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

    #[test]
    fn conversion_jobs_and_artifacts_roundtrip_and_backward_compat_on_preexisting_db() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("xcad_meta.sqlite3");

        // Simulate a pre-existing v2 DB created before conversion tables existed.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SCHEMA_V1_SQL).unwrap();
            conn.execute_batch(SCHEMA_V2_TABLES_SQL).unwrap();
            for (_, alter) in SCHEMA_V2_LAYOUT_ALTERS {
                conn.execute(alter, []).unwrap();
            }
            conn.execute(
                "INSERT INTO xcad_schema_migrations (version, applied_at_ms) VALUES (2, 1000)",
                [],
            )
            .unwrap();
        }

        let repo = StorageRepo::open(&db_path).unwrap();
        assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);

        repo.insert_conversion_job(&NewConversionJobInput {
            job_id: "job-001".to_string(),
            scope: "all".to_string(),
            requested_layout: None,
            include_search: true,
            notify_url: Some("http://127.0.0.1:8095/webhook".to_string()),
            ext_data: Some("{\"bizId\":42}".to_string()),
            source_filename: "sample.dxf".to_string(),
            source_format: "dxf".to_string(),
            source_vol_seq: 1,
            source_offset: 0,
            source_stored_len: 128,
            created_at_ms: 10_000,
        })
        .unwrap();
        repo.mark_conversion_job_running("job-001", 10_010).unwrap();
        repo.complete_conversion_job_succeeded(
            "job-001",
            "dxf",
            &[NewConversionArtifactInput {
                artifact_id: "art-001".to_string(),
                job_id: "job-001".to_string(),
                layout_index: 0,
                layout_nick_name: "Model".to_string(),
                layout_global_name: "*Model_Space".to_string(),
                layout_handle_hex: "1F".to_string(),
                is_paper: false,
                xcf_mode: "compact".to_string(),
                encoder_version: CURRENT_XCF_ENCODER_VERSION,
                prim_count: 10,
                tile_count: 0,
                inline_raster_count: 1,
                search_run_count: 2,
                byte_len: 512,
                etag: "aabbccddeeff0011".to_string(),
                pack_vol_seq: 1,
                pack_offset: 0,
                pack_stored_len: 512,
                created_at_ms: 10_050,
            }],
            10_050,
        )
        .unwrap();

        let detail = repo.get_conversion_job("job-001").unwrap().unwrap();
        assert_eq!(detail.job.status, "succeeded");
        assert_eq!(detail.job.ext_data.as_deref(), Some("{\"bizId\":42}"));
        assert_eq!(detail.artifacts.len(), 1);
        assert_eq!(detail.artifacts[0].layout_global_name, "*Model_Space");

        let art = repo
            .get_conversion_artifact("job-001", "art-001")
            .unwrap()
            .unwrap();
        assert_eq!(art.etag, "aabbccddeeff0011");
        assert!(repo
            .get_conversion_artifact("job-other", "art-001")
            .unwrap()
            .is_none());
    }

    #[test]
    fn migrates_preexisting_db_thumbnail_column_and_persists_dedup_thumbnail_without_bumping_updated_at(
    ) {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("legacy_v2.sqlite3");
        let pack_dir = dir.path().join("packs");

        // Create a pre-existing v2 database without `thumbnail_hash64` on `xcad_documents`.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SCHEMA_V1_SQL).unwrap();
            conn.execute_batch(SCHEMA_V2_TABLES_SQL).unwrap();
            for (_, alter) in SCHEMA_V2_LAYOUT_ALTERS {
                conn.execute(alter, []).unwrap();
            }
            conn.execute(
                "INSERT INTO xcad_schema_migrations (version, applied_at_ms) VALUES (2, 1000)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO xcad_documents (doc_id, title, latest_rev_id, created_at_ms, updated_at_ms)
                 VALUES ('doc-legacy', 'legacy.dxf', NULL, 5000, 5000)",
                [],
            )
            .unwrap();
        }

        let repo = StorageRepo::open(&db_path).unwrap();
        assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
        let pack = crate::PackStore::open(&pack_dir).unwrap();

        // Initially thumbnail_hash64 is None.
        let initial_list = repo.list_documents().unwrap();
        assert_eq!(initial_list.len(), 1);
        assert_eq!(initial_list[0].thumbnail_hash64, None);
        assert_eq!(
            repo.get_document_detail("doc-legacy")
                .unwrap()
                .unwrap()
                .document
                .thumbnail_hash64,
            None
        );
        assert!(repo.get_document_thumbnail("doc-legacy").unwrap().is_none());

        // Missing doc returns Ok(None) without mutating pack.
        let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-payload-for-storage-test";
        assert!(repo
            .set_document_thumbnail(&pack, "doc-missing", png_bytes, 320, 200, 9999)
            .unwrap()
            .is_none());

        // Persist thumbnail for existing doc; updated_at_ms must NOT change.
        let snap1 = repo
            .set_document_thumbnail(&pack, "doc-legacy", png_bytes, 320, 200, 8888)
            .unwrap()
            .expect("thumbnail snapshot stored");
        assert_eq!(snap1.width, 320);
        assert_eq!(snap1.height, 200);
        assert_eq!(snap1.mime_type, "image/png");

        let detail = repo.get_document_detail("doc-legacy").unwrap().unwrap();
        assert_eq!(
            detail.document.thumbnail_hash64,
            Some(snap1.snapshot_hash64)
        );
        assert_eq!(detail.document.updated_at_ms, 5000);

        let list = repo.list_documents().unwrap();
        assert_eq!(list[0].thumbnail_hash64, Some(snap1.snapshot_hash64));

        let fetched = repo
            .get_document_thumbnail("doc-legacy")
            .unwrap()
            .expect("thumbnail record found");
        assert_eq!(fetched, snap1);

        // Re-setting identical PNG deduplicates to the exact same pack offset.
        let snap2 = repo
            .set_document_thumbnail(&pack, "doc-legacy", png_bytes, 320, 200, 9999)
            .unwrap()
            .expect("dedup thumbnail");
        assert_eq!(snap2, snap1);

        // Re-opening repo is idempotent.
        drop(repo);
        let reopened = StorageRepo::open(&db_path).unwrap();
        assert_eq!(
            reopened
                .get_document_thumbnail("doc-legacy")
                .unwrap()
                .unwrap()
                .snapshot_hash64,
            snap1.snapshot_hash64
        );
    }

    #[test]
    fn delete_document_cascades_all_children_and_cleans_orphan_snapshots_without_affecting_siblings(
    ) {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("delete_cascade.sqlite3");
        let pack_dir = dir.path().join("packs");
        let repo = StorageRepo::open(&db_path).unwrap();
        let pack = crate::PackStore::open(&pack_dir).unwrap();

        let shared_raster = RasterAssetRecord {
            asset_hash64: 0xABCD_EF01_2345_6789,
            mime_type: "image/png".to_string(),
            width: 64,
            height: 64,
            vol_seq: 1,
            offset: 0,
            stored_len: 128,
        };

        // Insert doc-del with rev-1, layout, tile, expected raster, raster ref/access.
        repo.insert_document_bundle_v3(
            &NewDocumentInput {
                doc_id: "doc-del".to_string(),
                title: "to-delete.dwg".to_string(),
                created_at_ms: 1_000,
            },
            &NewRevisionInput {
                rev_id: "rev-del-1".to_string(),
                doc_id: "doc-del".to_string(),
                rev_no: 1,
                source_sha256: "sha1".to_string(),
                source_format: "dwg".to_string(),
                source_vol_seq: 1,
                source_offset: 0,
                source_stored_len: 64,
                source_raw_len: Some(64),
                status: "ready".to_string(),
                created_at_ms: 1_000,
            },
            &[NewLayoutV3Input {
                layout_id: "lay-del-1".to_string(),
                rev_id: "rev-del-1".to_string(),
                layout_index: 0,
                name: "Model".to_string(),
                is_paper: false,
                xcf_vol_seq: 1,
                xcf_offset: 64,
                xcf_stored_len: 128,
                xcf_raw_len: 256,
                etag: "etag1".to_string(),
                prim_count: 10,
                xcf_mode: 1,
                tile_count: 1,
                conversion_state: "ready".to_string(),
                layout_generation: 1,
                search_vol_seq: 0,
                search_offset: 0,
                search_stored_len: 0,
                search_raw_len: 0,
                search_etag: String::new(),
                encoder_version: CURRENT_XCF_ENCODER_VERSION,
            }],
            &[NewLayoutTileInput {
                layout_id: "lay-del-1".to_string(),
                tile_id: 0,
                rev_id: "rev-del-1".to_string(),
                hilbert_code: 0,
                bbox_rte: [0.0, 0.0, 10.0, 10.0],
                xcf_vol_seq: 1,
                xcf_offset: 200,
                xcf_stored_len: 64,
                xcf_raw_len: 128,
                etag_xxh3: 0x1111,
                prim_count: 5,
                state: "ready".to_string(),
            }],
            &["logo.png".to_string()],
            std::slice::from_ref(&shared_raster),
            &[("logo.png".to_string(), shared_raster.asset_hash64)],
        )
        .unwrap();

        // Add rev-2 to doc-del.
        repo.insert_revision_bundle_v3(
            "doc-del",
            &NewRevisionInput {
                rev_id: "rev-del-2".to_string(),
                doc_id: "doc-del".to_string(),
                rev_no: 2,
                source_sha256: "sha2".to_string(),
                source_format: "dwg".to_string(),
                source_vol_seq: 1,
                source_offset: 300,
                source_stored_len: 64,
                source_raw_len: Some(64),
                status: "ready".to_string(),
                created_at_ms: 2_000,
            },
            &[NewLayoutV3Input {
                layout_id: "lay-del-2".to_string(),
                rev_id: "rev-del-2".to_string(),
                layout_index: 0,
                name: "Model".to_string(),
                is_paper: false,
                xcf_vol_seq: 1,
                xcf_offset: 400,
                xcf_stored_len: 128,
                xcf_raw_len: 256,
                etag: "etag2".to_string(),
                prim_count: 10,
                xcf_mode: 0,
                tile_count: 0,
                conversion_state: "ready".to_string(),
                layout_generation: 1,
                search_vol_seq: 0,
                search_offset: 0,
                search_stored_len: 0,
                search_raw_len: 0,
                search_etag: String::new(),
                encoder_version: CURRENT_XCF_ENCODER_VERSION,
            }],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();

        // Insert sibling doc-keep sharing raster and snapshot.
        repo.insert_document_bundle_v3(
            &NewDocumentInput {
                doc_id: "doc-keep".to_string(),
                title: "keep.dwg".to_string(),
                created_at_ms: 1_500,
            },
            &NewRevisionInput {
                rev_id: "rev-keep-1".to_string(),
                doc_id: "doc-keep".to_string(),
                rev_no: 1,
                source_sha256: "sha-keep".to_string(),
                source_format: "dwg".to_string(),
                source_vol_seq: 1,
                source_offset: 600,
                source_stored_len: 64,
                source_raw_len: Some(64),
                status: "ready".to_string(),
                created_at_ms: 1_500,
            },
            &[],
            &[],
            &["logo.png".to_string()],
            std::slice::from_ref(&shared_raster),
            &[("logo.png".to_string(), shared_raster.asset_hash64)],
        )
        .unwrap();

        // Unique thumbnail for doc-del + shared snapshot for both docs.
        let orphan_thumb = repo
            .set_document_thumbnail(
                &pack,
                "doc-del",
                b"\x89PNG\r\n\x1a\norphan-only",
                320,
                200,
                2_500,
            )
            .unwrap()
            .unwrap();
        let shared_snap = repo
            .set_document_thumbnail(
                &pack,
                "doc-keep",
                b"\x89PNG\r\n\x1a\nshared-snap",
                320,
                200,
                2_600,
            )
            .unwrap()
            .unwrap();
        assert!(repo
            .upsert_review_snapshot_and_grant_access("doc-del", &shared_snap, 2_700)
            .unwrap());

        // Add bookmark, annotation (pointing at orphan_thumb & rev-del-1), and reply on doc-del.
        repo.create_bookmark(&NewBookmarkInput {
            bookmark_id: "bm-1".to_string(),
            doc_id: "doc-del".to_string(),
            layout_name: "Model".to_string(),
            title: "View 1".to_string(),
            bbox_wcs_json: "[0,0,10,10]".to_string(),
            author_name: "Alice".to_string(),
            created_at_ms: 2_800,
        })
        .unwrap();
        repo.create_annotation(&NewAnnotationInput {
            annotation_id: "ann-1".to_string(),
            doc_id: "doc-del".to_string(),
            created_rev_id: "rev-del-1".to_string(),
            layout_name: "Model".to_string(),
            kind: "text".to_string(),
            anchor_mode: "manual_wcs".to_string(),
            entity_handle: 0,
            viewport_id: 0,
            entity_geom_hash32: 0,
            entity_bbox_wcs_json: None,
            anchor_wcs_json: "[1,2]".to_string(),
            geometry_json: "{}".to_string(),
            style_json: "{}".to_string(),
            content_text: "fix".to_string(),
            status: "open".to_string(),
            severity: "minor".to_string(),
            assignee: String::new(),
            author_sub: "u1".to_string(),
            author_name: "Alice".to_string(),
            author_role: "reviewer".to_string(),
            snapshot_hash64: Some(orphan_thumb.snapshot_hash64),
            attachments_json: "[]".to_string(),
            created_at_ms: 2_900,
        })
        .unwrap();
        repo.add_annotation_reply(
            "doc-del",
            "ann-1",
            &NewAnnotationReplyInput {
                reply_id: "rep-1".to_string(),
                author_sub: "u2".to_string(),
                author_name: "Bob".to_string(),
                author_role: "designer".to_string(),
                body: "done".to_string(),
                status_transition: Some("resolved".to_string()),
                base_rev: Some(1),
                created_at_ms: 3_000,
            },
        )
        .unwrap();

        // Missing doc -> Ok(false).
        assert!(!repo.delete_document("doc-does-not-exist").unwrap());

        // Delete doc-del -> Ok(true), idempotent second call -> Ok(false).
        assert!(repo.delete_document("doc-del").unwrap());
        assert!(!repo.delete_document("doc-del").unwrap());

        // doc-del and all children gone.
        assert!(repo.get_document_detail("doc-del").unwrap().is_none());
        assert!(repo
            .list_revisions_for_document("doc-del")
            .unwrap()
            .is_empty());
        assert!(repo.list_bookmarks("doc-del", None).unwrap().is_empty());
        assert!(repo.list_annotations("doc-del", None).unwrap().is_empty());
        assert!(repo.get_document_thumbnail("doc-del").unwrap().is_none());

        // Orphan snapshot removed; shared snapshot still referenced by doc-keep preserved.
        assert!(repo
            .get_review_snapshot_by_hash(orphan_thumb.snapshot_hash64)
            .unwrap()
            .is_none());
        assert!(repo
            .get_review_snapshot_by_hash(shared_snap.snapshot_hash64)
            .unwrap()
            .is_some());

        // Sibling doc-keep completely unaffected.
        let list = repo.list_documents().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].doc_id, "doc-keep");
        assert_eq!(list[0].thumbnail_hash64, Some(shared_snap.snapshot_hash64));
        assert!(repo
            .get_raster_asset_for_document("doc-keep", shared_raster.asset_hash64)
            .unwrap()
            .is_some());
    }

    #[test]
    fn legacy_db_migrates_source_raw_len_and_auto_backfills_from_pack_store() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("xcad_meta.sqlite3");
        let pack_dir = dir.path().join("packs");
        let pack = crate::PackStore::open(&pack_dir).unwrap();

        let real_cad_bytes = vec![0x41u8; 4_321];
        let src_slice = pack
            .append_raw(VolumeKind::Source, &real_cad_bytes)
            .unwrap();

        // Seed a legacy SQLite DB whose xcad_revisions table has NO `source_raw_len` column.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "PRAGMA foreign_keys = ON;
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
                 INSERT INTO xcad_schema_migrations (version, applied_at_ms) VALUES (1, 1000);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO xcad_documents (doc_id, title, latest_rev_id, created_at_ms, updated_at_ms)
                 VALUES ('doc-legacy', 'legacy.dwg', 'rev-legacy-1', 1000, 1000),
                        ('doc-missing-slice', 'ghost.dwg', 'rev-ghost-1', 2000, 2000)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO xcad_revisions (
                    rev_id, doc_id, rev_no, source_sha256, source_format,
                    source_vol_seq, source_offset, source_stored_len, status, created_at_ms
                 ) VALUES (?1, 'doc-legacy', 1, 'sha1', 'dwg', ?2, ?3, ?4, 'ready', 1000),
                          ('rev-ghost-1', 'doc-missing-slice', 1, 'sha2', 'dwg', 99, 0, 500, 'ready', 2000)",
                params![
                    "rev-legacy-1",
                    i64::from(src_slice.vol_seq),
                    i64::try_from(src_slice.offset).unwrap(),
                    i64::try_from(src_slice.stored_len).unwrap(),
                ],
            )
            .unwrap();
        }

        // Opening StorageRepo must idempotently add `source_raw_len` AND backfill from `packs/`
        // without failing on the missing-slice synthetic row.
        let repo = StorageRepo::open(&db_path).unwrap();
        assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);

        let docs = repo.list_documents().unwrap();
        assert_eq!(docs.len(), 2);
        let legacy_doc = docs.iter().find(|d| d.doc_id == "doc-legacy").unwrap();
        assert_eq!(legacy_doc.file_size_bytes, Some(4_321));
        let ghost_doc = docs
            .iter()
            .find(|d| d.doc_id == "doc-missing-slice")
            .unwrap();
        assert_eq!(ghost_doc.file_size_bytes, None);

        let page = repo.list_documents_page(10, None, None).unwrap();
        assert_eq!(
            page.items
                .iter()
                .find(|d| d.doc_id == "doc-legacy")
                .unwrap()
                .file_size_bytes,
            Some(4_321)
        );

        let detail = repo.get_document_detail("doc-legacy").unwrap().unwrap();
        assert_eq!(detail.document.file_size_bytes, Some(4_321));
        assert_eq!(detail.revision.unwrap().file_size_bytes, Some(4_321));

        // Pure SQLite dir without `packs/` must safely skip and never create a `packs/` folder.
        let sqlite_only = TempDir::new().unwrap();
        let solo_db = sqlite_only.path().join("solo.sqlite3");
        let solo_repo = StorageRepo::open(&solo_db).unwrap();
        solo_repo
            .insert_document_bundle_v3(
                &NewDocumentInput {
                    doc_id: "doc-solo".to_string(),
                    title: "solo.dxf".to_string(),
                    created_at_ms: 1000,
                },
                &NewRevisionInput {
                    rev_id: "rev-solo".to_string(),
                    doc_id: "doc-solo".to_string(),
                    rev_no: 1,
                    source_sha256: "sha".to_string(),
                    source_format: "dxf".to_string(),
                    source_vol_seq: 1,
                    source_offset: 0,
                    source_stored_len: 100,
                    source_raw_len: None,
                    status: "ready".to_string(),
                    created_at_ms: 1000,
                },
                &[],
                &[],
                &[],
                &[],
                &[],
            )
            .unwrap();
        drop(solo_repo);
        let reopened_solo = StorageRepo::open(&solo_db).unwrap();
        assert!(!sqlite_only.path().join("packs").exists());
        assert_eq!(
            reopened_solo
                .get_document_detail("doc-solo")
                .unwrap()
                .unwrap()
                .document
                .file_size_bytes,
            None
        );
    }

    #[test]
    fn delete_revision_enforces_guards_cleans_children_and_rolls_back_latest_rev() {
        let dir = TempDir::new().unwrap();
        let repo = StorageRepo::open(dir.path().join("rev_rollback.sqlite3")).unwrap();

        let shared_raster = RasterAssetRecord {
            asset_hash64: 0x1122_3344_5566_7788,
            mime_type: "image/png".to_string(),
            width: 32,
            height: 32,
            vol_seq: 1,
            offset: 0,
            stored_len: 64,
        };

        // Insert doc with V1 (file_size = 1000).
        repo.insert_document_bundle_v3(
            &NewDocumentInput {
                doc_id: "doc-rb".to_string(),
                title: "plan.dwg".to_string(),
                created_at_ms: 1_000,
            },
            &NewRevisionInput {
                rev_id: "rev-1".to_string(),
                doc_id: "doc-rb".to_string(),
                rev_no: 1,
                source_sha256: "sha1".to_string(),
                source_format: "dwg".to_string(),
                source_vol_seq: 1,
                source_offset: 0,
                source_stored_len: 1000,
                source_raw_len: Some(1_000),
                status: "ready".to_string(),
                created_at_ms: 1_000,
            },
            &[NewLayoutV3Input {
                layout_id: "lay-1".to_string(),
                rev_id: "rev-1".to_string(),
                layout_index: 0,
                name: "Model".to_string(),
                is_paper: false,
                xcf_vol_seq: 1,
                xcf_offset: 0,
                xcf_stored_len: 100,
                xcf_raw_len: 200,
                etag: "e1".to_string(),
                prim_count: 5,
                xcf_mode: 0,
                tile_count: 0,
                conversion_state: "ready".to_string(),
                layout_generation: 1,
                search_vol_seq: 0,
                search_offset: 0,
                search_stored_len: 0,
                search_raw_len: 0,
                search_etag: String::new(),
                encoder_version: CURRENT_XCF_ENCODER_VERSION,
            }],
            &[],
            &["bg.png".to_string()],
            std::slice::from_ref(&shared_raster),
            &[("bg.png".to_string(), shared_raster.asset_hash64)],
        )
        .unwrap();

        // Deleting missing rev or wrong doc -> NotFound.
        assert_eq!(
            repo.delete_revision("doc-rb", "rev-missing").unwrap(),
            DeleteRevisionOutcome::NotFound
        );
        assert_eq!(
            repo.delete_revision("doc-other", "rev-1").unwrap(),
            DeleteRevisionOutcome::NotFound
        );

        // Deleting the only revision -> LastRevision.
        assert_eq!(
            repo.delete_revision("doc-rb", "rev-1").unwrap(),
            DeleteRevisionOutcome::LastRevision
        );

        // Append V2 (file_size = 2500, with layout, tile, raster refs) -> latest_rev_id = rev-2, updated_at_ms = 2000.
        let v2_no = repo
            .insert_revision_bundle_v3(
                "doc-rb",
                &NewRevisionInput {
                    rev_id: "rev-2".to_string(),
                    doc_id: "doc-rb".to_string(),
                    rev_no: 2,
                    source_sha256: "sha2".to_string(),
                    source_format: "dwg".to_string(),
                    source_vol_seq: 1,
                    source_offset: 1024,
                    source_stored_len: 2500,
                    source_raw_len: Some(2_500),
                    status: "ready".to_string(),
                    created_at_ms: 2_000,
                },
                &[NewLayoutV3Input {
                    layout_id: "lay-2".to_string(),
                    rev_id: "rev-2".to_string(),
                    layout_index: 0,
                    name: "Model".to_string(),
                    is_paper: false,
                    xcf_vol_seq: 1,
                    xcf_offset: 200,
                    xcf_stored_len: 120,
                    xcf_raw_len: 240,
                    etag: "e2".to_string(),
                    prim_count: 8,
                    xcf_mode: 1,
                    tile_count: 1,
                    conversion_state: "ready".to_string(),
                    layout_generation: 1,
                    search_vol_seq: 0,
                    search_offset: 0,
                    search_stored_len: 0,
                    search_raw_len: 0,
                    search_etag: String::new(),
                    encoder_version: CURRENT_XCF_ENCODER_VERSION,
                }],
                &[NewLayoutTileInput {
                    layout_id: "lay-2".to_string(),
                    tile_id: 0,
                    rev_id: "rev-2".to_string(),
                    hilbert_code: 0,
                    bbox_rte: [0.0, 0.0, 10.0, 10.0],
                    xcf_vol_seq: 1,
                    xcf_offset: 400,
                    xcf_stored_len: 50,
                    xcf_raw_len: 100,
                    etag_xxh3: 0x9999,
                    prim_count: 4,
                    state: "ready".to_string(),
                }],
                &["bg.png".to_string()],
                std::slice::from_ref(&shared_raster),
                &[("bg.png".to_string(), shared_raster.asset_hash64)],
            )
            .unwrap();
        assert_eq!(v2_no, Some(2));
        let before_rb = repo.get_document_detail("doc-rb").unwrap().unwrap();
        assert_eq!(before_rb.document.latest_rev_id.as_deref(), Some("rev-2"));
        assert_eq!(before_rb.document.updated_at_ms, 2_000);
        assert_eq!(before_rb.document.file_size_bytes, Some(2_500));

        // Roll back V2 -> Deleted; latest_rev_id, updated_at_ms, and file_size_bytes revert to V1!
        assert_eq!(
            repo.delete_revision("doc-rb", "rev-2").unwrap(),
            DeleteRevisionOutcome::Deleted
        );
        assert_eq!(
            repo.delete_revision("doc-rb", "rev-2").unwrap(),
            DeleteRevisionOutcome::NotFound
        );
        let after_rb = repo.get_document_detail("doc-rb").unwrap().unwrap();
        assert_eq!(after_rb.document.latest_rev_id.as_deref(), Some("rev-1"));
        assert_eq!(after_rb.document.updated_at_ms, 1_000);
        assert_eq!(after_rb.document.file_size_bytes, Some(1_000));
        assert_eq!(after_rb.layouts.len(), 1);
        assert_eq!(after_rb.layouts[0].layout_id, "lay-1");
        assert!(repo
            .get_layout_for_document("doc-rb", "lay-2")
            .unwrap()
            .is_none());
        assert!(repo
            .list_tiles_for_layout("doc-rb", "lay-2")
            .unwrap()
            .is_none());
        assert!(repo
            .get_expected_rasters_for_revision("rev-2")
            .unwrap()
            .is_empty());
        assert!(repo
            .get_raster_bindings_for_revision("rev-2")
            .unwrap()
            .is_empty());
        // V1 raster binding & doc raster access remain intact.
        assert_eq!(
            repo.get_raster_bindings_for_revision("rev-1")
                .unwrap()
                .len(),
            1
        );
        assert!(repo
            .get_raster_asset_for_document("doc-rb", shared_raster.asset_hash64)
            .unwrap()
            .is_some());

        // Append V2' and attach an annotation referencing it -> ReferencedByAnnotations.
        repo.insert_revision_bundle_v3(
            "doc-rb",
            &NewRevisionInput {
                rev_id: "rev-2-ann".to_string(),
                doc_id: "doc-rb".to_string(),
                rev_no: 2,
                source_sha256: "sha2b".to_string(),
                source_format: "dwg".to_string(),
                source_vol_seq: 1,
                source_offset: 2048,
                source_stored_len: 3000,
                source_raw_len: Some(3_000),
                status: "ready".to_string(),
                created_at_ms: 3_000,
            },
            &[],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
        repo.create_annotation(&NewAnnotationInput {
            annotation_id: "ann-on-v2".to_string(),
            doc_id: "doc-rb".to_string(),
            created_rev_id: "rev-2-ann".to_string(),
            layout_name: "Model".to_string(),
            kind: "text".to_string(),
            anchor_mode: "manual_wcs".to_string(),
            entity_handle: 0,
            viewport_id: 0,
            entity_geom_hash32: 0,
            entity_bbox_wcs_json: None,
            anchor_wcs_json: "[0,0]".to_string(),
            geometry_json: "{}".to_string(),
            style_json: "{}".to_string(),
            content_text: "note".to_string(),
            status: "open".to_string(),
            severity: "minor".to_string(),
            assignee: String::new(),
            author_sub: "u1".to_string(),
            author_name: "Alice".to_string(),
            author_role: "reviewer".to_string(),
            snapshot_hash64: None,
            attachments_json: "[]".to_string(),
            created_at_ms: 3_100,
        })
        .unwrap();
        assert_eq!(
            repo.delete_revision("doc-rb", "rev-2-ann").unwrap(),
            DeleteRevisionOutcome::ReferencedByAnnotations
        );

        // Append V3 (latest); deleting unreferenced V1 leaves V3 as latest_rev_id!
        repo.insert_revision_bundle_v3(
            "doc-rb",
            &NewRevisionInput {
                rev_id: "rev-3".to_string(),
                doc_id: "doc-rb".to_string(),
                rev_no: 3,
                source_sha256: "sha3".to_string(),
                source_format: "dwg".to_string(),
                source_vol_seq: 1,
                source_offset: 5000,
                source_stored_len: 4000,
                source_raw_len: Some(4_000),
                status: "ready".to_string(),
                created_at_ms: 4_000,
            },
            &[],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
        assert_eq!(
            repo.delete_revision("doc-rb", "rev-1").unwrap(),
            DeleteRevisionOutcome::Deleted
        );
        let after_del_v1 = repo.get_document_detail("doc-rb").unwrap().unwrap();
        assert_eq!(
            after_del_v1.document.latest_rev_id.as_deref(),
            Some("rev-3")
        );
        assert_eq!(after_del_v1.document.updated_at_ms, 4_000);
        assert_eq!(after_del_v1.document.file_size_bytes, Some(4_000));
    }
}
