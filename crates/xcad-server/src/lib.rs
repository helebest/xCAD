pub mod annotations;
pub mod auth;
pub mod collab;
pub mod conversions;
pub mod converter;
pub mod drift;
pub mod openapi;
pub mod raster;
pub mod scheduler;
pub mod sso;
pub mod ssrf;
pub mod static_host;

use crate::auth::{
    authorize_request_identity, now_unix_secs, AuthError, AuthMode, SessionIdentity,
};
use crate::collab::CollabHub;
use crate::converter::{
    ConvertError, ConvertedLayoutBundle, ConvertedTile, DrawingConverter, ParsedDrawing,
    SandboxVectorizerConverter,
};
use crate::raster::{
    has_supported_raster_magic, is_supported_raster_extension, normalize_raster_upload,
    NormalizedRaster, RasterError, MAX_COMPANION_IMAGES, MAX_COMPANION_IMAGE_BYTES,
};
use crate::scheduler::{ConversionScheduler, SubTaskToken, TaskKey, TaskToken};
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Extension, Multipart, Path as AxumPath, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use flate2::{write::GzEncoder, Compression};
use image::{GenericImageView, ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tempfile::{NamedTempFile, TempDir};
use uuid::Uuid;
use xcad_core::{XcfMode, XCF_PROTOCOL_VERSION};
use xcad_dwg_sandbox::CadDocument;
use xcad_storage::{
    DeleteRevisionOutcome, IncompleteLayoutRecord, LayoutRecord, Log2Histogram, NewDocumentInput,
    NewLayoutTileInput, NewLayoutV3Input, NewRevisionInput, OutdatedRevisionRecord, PackStore,
    RasterAssetRecord, RollbackDocumentOutcome, StorageError, StorageRepo, TileReadySliceInput,
    VolumeKind, XcpkCodec, CURRENT_XCF_ENCODER_VERSION,
};
use xcad_vectorizer::{collect_referenced_rasters, VectorizeOptions};

/// Short Git commit SHA captured at build time via `build.rs` (`XCAD_GIT_SHA` or `git rev-parse`).
pub const BUILD_GIT_SHA: &str = env!("XCAD_BUILD_GIT_SHA");

/// Maximum multipart HTTP request body size (256 MiB to support 1 CAD drawing + companion rasters).
pub const MAX_MULTIPART_BODY_BYTES: usize = 256 * 1024 * 1024;
/// Maximum allowed uploaded drawing file size (100 MiB).
pub const MAX_UPLOAD_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// Maximum allowed uploaded drawing thumbnail size (2 MiB).
const MAX_THUMBNAIL_BYTES: usize = 2 * 1024 * 1024;
/// Maximum allowed drawing thumbnail width/height in pixels.
const MAX_THUMBNAIL_DIM: u32 = 2_048;
/// Maximum memory allocation allowed when decoding a thumbnail PNG.
const MAX_THUMBNAIL_ALLOC: u64 = 32 * 1024 * 1024;
/// Default concurrency limit for drawing conversion tasks.
pub const DEFAULT_MAX_CONCURRENCY: usize = 4;
/// Maximum interactive boost wait budget before returning `202 Accepted`.
const INTERACTIVE_WAIT_BUDGET: Duration = Duration::from_millis(250);
/// Number of progressive Hilbert tiles grouped per background pack + SQLite commit batch.
const BG_TILE_WRITE_BATCH_SIZE: usize = 16;
/// Maximum duration a sibling `pack.append_zstd` may block before already-appended tiles
/// in the same micro-batch are flushed to SQLite so readers never wait on a stalled sibling.
const BG_TILE_STALL_FLUSH_DELAY: Duration = Duration::from_millis(60);

struct ReadyTilePendingCommit {
    slice: TileReadySliceInput,
    token: SubTaskToken,
}

struct FailedTilePendingCommit {
    tile_id: u16,
    token: SubTaskToken,
}

struct InFlightTileAppend {
    tile_id: u16,
    started_at: Instant,
    token: SubTaskToken,
}

struct TileBatchInner {
    pending_jobs: VecDeque<(PendingBgTile, SubTaskToken)>,
    ready_unflushed: Vec<ReadyTilePendingCommit>,
    failed_unflushed: Vec<FailedTilePendingCommit>,
    in_flight_append: Option<InFlightTileAppend>,
    worker_active: bool,
    last_step_at: Instant,
    commit_in_progress: bool,
}

struct InFlightTileBatch {
    layout_id: String,
    expected_generation: i64,
    stall_flush_delay: Duration,
    inner: std::sync::Mutex<TileBatchInner>,
    commit_mutex: std::sync::Mutex<()>,
    progress_notify: tokio::sync::Notify,
}

type InFlightTileBatchMap = Arc<std::sync::Mutex<HashMap<String, Vec<Arc<InFlightTileBatch>>>>>;

/// Configuration for building an `xcad-server` application instance.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub data_dir: PathBuf,
    pub auth_mode: AuthMode,
    pub max_concurrent_conversions: usize,
    pub max_upload_bytes: u64,
    /// Primitive threshold above which layouts switch from `Compact` to `LOD0 + Hilbert Tiles`.
    /// Defaults to `xcad_vectorizer::COMPACT_PRIMITIVE_THRESHOLD` (`300_000`).
    pub progressive_threshold_prims: usize,
    /// Maximum duration a sibling tile append may block before already-appended tiles in the
    /// same micro-batch are flushed to SQLite (`BG_TILE_STALL_FLUSH_DELAY` = `60 ms`).
    pub tile_stall_flush_delay: Duration,
    /// Forces non-bypassable dynamic watermarking across preview/capture/print (`XCAD_WATERMARK_FORCE`).
    pub watermark_force: bool,
    /// Explicit parent origins permitted to embed xCAD via `iframe` (`XCAD_EMBED_ALLOWED_ORIGINS`).
    pub embed_allowed_origins: Vec<String>,
    /// Explicit web origins permitted to make cross-origin API/WebSocket requests (`XCAD_CORS_ALLOWED_ORIGINS`).
    /// Merged with `embed_allowed_origins`. Empty by default (denies cross-origin API reads/mutations).
    pub cors_allowed_origins: Vec<String>,
    /// Explicit opt-in (`XCAD_ALLOW_INSECURE_OPEN=1`) allowing `AuthMode::Open` on non-loopback
    /// wildcard listeners (`0.0.0.0` / `[::]`) and permitting non-loopback literal IP `Host` headers
    /// while still strictly rejecting unallowlisted domain names and loopback port mismatches.
    pub allow_insecure_open: bool,
    /// Optional explicit `Host` header allowlist (`XCAD_ALLOWED_HOSTS`, comma-separated `host` or `host:port`).
    pub allowed_hosts: Vec<String>,
    /// Optional canonical public origin (`XCAD_PUBLIC_ORIGIN`, e.g. `https://cad.example.com`)
    /// used for reverse-proxy scheme matching and `Host` validation.
    pub public_origin: Option<String>,
    /// Bound local listener socket address (populated by `main.rs` after `TcpListener::bind`).
    pub listen_addr: Option<std::net::SocketAddr>,
    /// Optional static frontend bundle directory (`XCAD_STATIC_DIR` or `./web-dist`, `S-01`).
    pub static_dir: Option<PathBuf>,
    /// Optional explicit path to single-file standalone `XCadSDK.js` UMD bundle (`XCAD_SDK_UMD_PATH`).
    pub sdk_umd_path: Option<PathBuf>,
    /// Outbound webhook SSRF policy for `/openapi/v1/conversions` `notifyUrl`.
    pub ssrf_policy: ssrf::SsrfPolicy,
    /// Dual-mode Enterprise IAM SSO configuration (built-in OIDC or external SSO bridge).
    pub sso: sso::SsoConfig,
}

impl ServerConfig {
    /// Constructs a low-level `ServerConfig` (used by unit/integration tests and as the base
    /// builder in `main.rs`, where the server binary applies `AuthMode::from_env()` defaulting
    /// to `Bearer` and `SsrfPolicy::from_env()` defaulting to private-network blocked).
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            auth_mode: AuthMode::Open,
            max_concurrent_conversions: DEFAULT_MAX_CONCURRENCY,
            max_upload_bytes: MAX_UPLOAD_FILE_BYTES,
            progressive_threshold_prims: xcad_vectorizer::COMPACT_PRIMITIVE_THRESHOLD,
            tile_stall_flush_delay: BG_TILE_STALL_FLUSH_DELAY,
            watermark_force: false,
            embed_allowed_origins: Vec::new(),
            cors_allowed_origins: Vec::new(),
            allow_insecure_open: false,
            allowed_hosts: Vec::new(),
            public_origin: None,
            listen_addr: None,
            static_dir: None,
            sdk_umd_path: None,
            ssrf_policy: ssrf::SsrfPolicy::default(),
            sso: sso::SsoConfig::default(),
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self::new(PathBuf::from("./data"))
    }
}

/// Lock-free in-memory server stage latency histograms and counters exported at `/api/v1/metrics`.
#[derive(Default)]
pub struct ServerTelemetry {
    pub upload_parse_us: Log2Histogram,
    pub upload_vectorize_us: Log2Histogram,
    pub upload_pack_us: Log2Histogram,
    pub xcf_pack_read_us: Log2Histogram,
    pub scheduler_boost_wait_us: Log2Histogram,
    pub http_202_building_total: AtomicU64,
    pub bg_errors_total: AtomicU64,
}

impl ServerTelemetry {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            upload_parse_us: Log2Histogram::new(),
            upload_vectorize_us: Log2Histogram::new(),
            upload_pack_us: Log2Histogram::new(),
            xcf_pack_read_us: Log2Histogram::new(),
            scheduler_boost_wait_us: Log2Histogram::new(),
            http_202_building_total: AtomicU64::new(0),
            bg_errors_total: AtomicU64::new(0),
        }
    }

    /// Records a sanitized system-level background error (never logging drawing titles,
    /// user identities, or markup bodies) to `stderr` and increments `bg_errors_total`.
    pub fn record_bg_error(&self, stage: &str, target_id: &str, reason: &str) {
        self.bg_errors_total.fetch_add(1, AtomicOrdering::Relaxed);
        let ts_ms = now_epoch_ms();
        let clean_reason: String = reason
            .chars()
            .map(|c| if c.is_control() || c == '"' { ' ' } else { c })
            .take(256)
            .collect();
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(
            stderr,
            "[xcad-server][ERROR] ts_ms={ts_ms} stage={stage} target={target_id} error=\"{clean_reason}\""
        );
    }

    #[must_use]
    pub fn render_prometheus(&self, repo: &StorageRepo) -> String {
        use std::fmt::Write as _;
        let mut out = String::with_capacity(4096);
        self.upload_parse_us.write_prometheus(
            &mut out,
            "xcad_server_upload_parse_us",
            "Microseconds spent parsing uploaded CAD containers (native Rust DWG or DXF).",
        );
        self.upload_vectorize_us.write_prometheus(
            &mut out,
            "xcad_server_upload_vectorize_us",
            "Microseconds spent vectorizing primary layout during upload.",
        );
        self.upload_pack_us.write_prometheus(
            &mut out,
            "xcad_server_upload_pack_us",
            "Microseconds spent compressing and writing source/XCF slices to XCPK packs.",
        );
        self.xcf_pack_read_us.write_prometheus(
            &mut out,
            "xcad_server_xcf_pack_read_us",
            "Microseconds spent reading and transcoding XCF slices from XCPK packs.",
        );
        self.scheduler_boost_wait_us.write_prometheus(
            &mut out,
            "xcad_server_scheduler_boost_wait_us",
            "Microseconds foreground GET requests waited on ConversionScheduler boost.",
        );
        let c202 = self.http_202_building_total.load(AtomicOrdering::Relaxed);
        let bg_err = self.bg_errors_total.load(AtomicOrdering::Relaxed);
        let _ = writeln!(
            out,
            "# HELP xcad_server_http_202_building_total Total 202 Accepted building responses."
        );
        let _ = writeln!(out, "# TYPE xcad_server_http_202_building_total counter");
        let _ = writeln!(out, "xcad_server_http_202_building_total {c202}");
        let _ = writeln!(
            out,
            "# HELP xcad_server_bg_errors_total Total sanitized background conversion/storage errors."
        );
        let _ = writeln!(out, "# TYPE xcad_server_bg_errors_total counter");
        let _ = writeln!(out, "xcad_server_bg_errors_total {bg_err}");
        repo.telemetry().write_prometheus(&mut out);
        out
    }
}

/// Shared runtime state for `xcad-server` handlers.
#[derive(Clone)]
pub struct AppState {
    pub repo: Arc<StorageRepo>,
    pub pack: Arc<PackStore>,
    pub converter: Arc<dyn DrawingConverter>,
    pub scheduler: Arc<ConversionScheduler>,
    pub collab: Arc<CollabHub>,
    pub telemetry: Arc<ServerTelemetry>,
    pub auth_mode: AuthMode,
    pub max_upload_bytes: u64,
    pub progressive_threshold_prims: usize,
    pub tile_stall_flush_delay: Duration,
    pub watermark_force: bool,
    pub embed_allowed_origins: Arc<Vec<String>>,
    pub cors_allowed_origins: Arc<Vec<String>>,
    pub allow_insecure_open: bool,
    pub allowed_hosts: Arc<Vec<String>>,
    pub public_origin: Option<Arc<String>>,
    pub listen_addr: Option<std::net::SocketAddr>,
    pub static_root: Option<Arc<PathBuf>>,
    pub sdk_umd_path: Option<Arc<PathBuf>>,
    pub ssrf_policy: Arc<ssrf::SsrfPolicy>,
    pub sso: Arc<sso::SsoConfig>,
    in_flight_tile_batches: InFlightTileBatchMap,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    _ephemeral_dir: Option<Arc<TempDir>>,
}

impl AppState {
    /// Initializes storage, converter, preemptive scheduler, and triggers atomic startup
    /// crash recovery for any layouts stuck in `'building'` state.
    pub fn from_config(
        config: ServerConfig,
        converter: Arc<dyn DrawingConverter>,
    ) -> Result<Self, StorageError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let db_path = config.data_dir.join("xcad_meta.sqlite3");
        let pack_dir = config.data_dir.join("packs");
        let repo = Arc::new(StorageRepo::open(db_path)?);
        let pack = Arc::new(PackStore::open(pack_dir)?);
        let _ = repo.backfill_missing_source_raw_len(&pack);
        let scheduler = Arc::new(ConversionScheduler::new(config.max_concurrent_conversions));
        let collab = Arc::new(CollabHub::new());
        let embed_allowed_origins =
            static_host::sanitize_embed_allowed_origins(&config.embed_allowed_origins);
        let mut combined_cors_origins = config.cors_allowed_origins.clone();
        combined_cors_origins.extend(embed_allowed_origins.iter().cloned());
        let cors_allowed_origins =
            static_host::sanitize_embed_allowed_origins(&combined_cors_origins);
        let allowed_hosts: Vec<String> = config
            .allowed_hosts
            .iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| parse_host_header_strict(h).is_some())
            .collect();
        let public_origin = config
            .public_origin
            .as_ref()
            .and_then(|o| {
                static_host::sanitize_embed_allowed_origins(std::slice::from_ref(o))
                    .into_iter()
                    .next()
            })
            .map(Arc::new);
        let static_root = match config.static_dir {
            Some(dir) if dir.is_dir() => std::fs::canonicalize(&dir).ok().map(Arc::new),
            _ => None,
        };
        let sdk_umd_path = config.sdk_umd_path.map(Arc::new);

        let state = Self {
            repo,
            pack,
            converter,
            scheduler,
            collab,
            telemetry: Arc::new(ServerTelemetry::new()),
            auth_mode: config.auth_mode,
            max_upload_bytes: config.max_upload_bytes,
            progressive_threshold_prims: config.progressive_threshold_prims,
            tile_stall_flush_delay: config.tile_stall_flush_delay,
            watermark_force: config.watermark_force,
            embed_allowed_origins: Arc::new(embed_allowed_origins),
            cors_allowed_origins: Arc::new(cors_allowed_origins),
            allow_insecure_open: config.allow_insecure_open,
            allowed_hosts: Arc::new(allowed_hosts),
            public_origin,
            listen_addr: config.listen_addr,
            static_root,
            sdk_umd_path,
            ssrf_policy: Arc::new(config.ssrf_policy),
            sso: Arc::new(config.sso),
            in_flight_tile_batches: Arc::new(std::sync::Mutex::new(HashMap::new())),
            clock: Arc::new(now_unix_secs),
            _ephemeral_dir: None,
        };

        state.trigger_startup_encoder_upgrades()?;
        state.trigger_startup_recovery()?;
        let _ = state.repo.fail_incomplete_conversion_jobs(
            "server restarted before conversion completed",
            now_epoch_ms(),
        )?;
        Ok(state)
    }

    /// Replaces the UNIX-seconds clock used by auth/WebSocket expiry checks (for deterministic tests).
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    /// Returns the current UNIX epoch seconds from the active clock.
    #[must_use]
    pub fn current_unix_secs(&self) -> u64 {
        (self.clock)()
    }

    fn trigger_startup_encoder_upgrades(&self) -> Result<(), StorageError> {
        let outdated = self
            .repo
            .list_outdated_encoder_revisions(CURRENT_XCF_ENCODER_VERSION)?;
        for rev_item in outdated {
            self.schedule_revision_upgrade_if_needed(rev_item);
        }
        Ok(())
    }

    fn schedule_revision_upgrade_if_needed(&self, rev_item: OutdatedRevisionRecord) {
        if rev_item.source_format.eq_ignore_ascii_case("xcf") {
            // Passthrough XCF frames are never re-parsed; bump encoder_version preserving existing slices.
            let _ = self.repo.mark_revision_layouts_encoder_version_if_valid(
                &rev_item.rev_id,
                CURRENT_XCF_ENCODER_VERSION,
            );
            return;
        }
        let mut keys = Vec::with_capacity(1 + rev_item.layouts.len() * 2);
        keys.push(TaskKey::RevisionUpgrade(rev_item.rev_id.clone()));
        for lay in &rev_item.layouts {
            keys.push(TaskKey::Layout(lay.layout_id.clone()));
            keys.push(TaskKey::Search(lay.layout_id.clone()));
        }
        let Some(token) = self.scheduler.try_register_task(keys) else {
            return;
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let state = self.clone();
            handle.spawn(async move {
                let Ok(_permit) = state.scheduler.acquire_for_task(&token).await else {
                    token.finish();
                    return;
                };
                let st_blocking = state.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    upgrade_revision_blocking(&st_blocking, &rev_item);
                })
                .await;
                token.finish();
            });
        } else {
            upgrade_revision_blocking(self, &rev_item);
            token.finish();
        }
    }

    fn trigger_startup_recovery(&self) -> Result<(), StorageError> {
        let incomplete = self.repo.list_incomplete_layouts()?;
        if incomplete.is_empty() {
            return Ok(());
        }

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            for item in incomplete {
                let Some(token) = self.scheduler.try_register_task(vec![
                    TaskKey::Layout(item.layout_id.clone()),
                    TaskKey::Search(item.layout_id.clone()),
                ]) else {
                    continue;
                };
                let state = self.clone();
                handle.spawn(async move {
                    let _permit = match state.scheduler.acquire_for_task(&token).await {
                        Ok(p) => p,
                        Err(_) => {
                            let _ = state.repo.mark_layout_failed(&item.layout_id);
                            token.finish();
                            return;
                        }
                    };
                    let state_blocking = state.clone();
                    let item_c = item.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        recover_single_layout_blocking(&state_blocking, &item_c);
                    })
                    .await;
                    token.finish();
                });
            }
        } else {
            for item in incomplete {
                recover_single_layout_blocking(self, &item);
            }
        }
        Ok(())
    }
}

fn upgrade_revision_blocking(state: &AppState, rev_item: &OutdatedRevisionRecord) {
    if rev_item.source_format.eq_ignore_ascii_case("xcf") {
        let _ = state.repo.mark_revision_layouts_encoder_version_if_valid(
            &rev_item.rev_id,
            CURRENT_XCF_ENCODER_VERSION,
        );
        return;
    }

    // Transient pack I/O error: preserve existing v1 slices and keep encoder_version = 1 for safe retry.
    let Ok(source_bytes) = state.pack.read_slice_decoded(
        VolumeKind::Source,
        rev_item.source_vol_seq,
        rev_item.source_offset,
    ) else {
        return;
    };

    let parsed = match state
        .converter
        .parse_source_bytes(&rev_item.title, &source_bytes)
    {
        Ok(p) => p,
        Err(ConvertError::BadInput(_)) => {
            // Deterministic bad input (e.g., synthetic legacy stub): keep valid v1 slices and stop retrying.
            let _ = state.repo.mark_revision_layouts_encoder_version_if_valid(
                &rev_item.rev_id,
                CURRENT_XCF_ENCODER_VERSION,
            );
            return;
        }
        Err(ConvertError::Internal(_)) => {
            // Transient sandbox timeout / internal failure: keep encoder_version = 1 for retry.
            return;
        }
    };

    match parsed {
        ParsedDrawing::Cad(doc) => {
            let mut raster_hashes: HashMap<String, u64> = state
                .repo
                .get_raster_bindings_for_revision(&rev_item.rev_id)
                .unwrap_or_default()
                .into_iter()
                .collect();
            if let Err(err) = ensure_embedded_rasters_bound_blocking(
                &state.pack,
                &state.repo,
                &rev_item.rev_id,
                &doc,
                &mut raster_hashes,
            ) {
                // Transient storage failure: abort upgrade without stamping encoder_version = 9
                // so the next access retries and persists embedded OLE rasters cleanly.
                state.telemetry.record_bg_error(
                    "encoder_upgrade_embedded_rasters",
                    &rev_item.rev_id,
                    &err.message,
                );
                return;
            }
            let opts = VectorizeOptions {
                progressive_threshold_prims: state.progressive_threshold_prims,
                raster_hashes,
            };
            for lay in &rev_item.layouts {
                let idx = usize::try_from(lay.layout_index).unwrap_or(0);
                match state.converter.vectorize_layout(&doc, idx, &opts) {
                    Ok(bundle) => {
                        let _ = persist_and_replace_layout_blocking(
                            &state.pack,
                            &state.repo,
                            &rev_item.rev_id,
                            &lay.layout_id,
                            lay.layout_index,
                            bundle,
                            true,
                        );
                    }
                    Err(ConvertError::BadInput(_)) => {
                        if lay.xcf_stored_len > 0 {
                            let _ = state.repo.set_layout_encoder_version(
                                &lay.layout_id,
                                CURRENT_XCF_ENCODER_VERSION,
                            );
                        }
                    }
                    Err(ConvertError::Internal(_)) => {
                        // Leave encoder_version untouched for retry.
                    }
                }
            }
        }
        ParsedDrawing::PreConverted {
            source_format,
            layouts,
            ..
        } => {
            if source_format.eq_ignore_ascii_case("xcf") {
                let _ = state.repo.mark_revision_layouts_encoder_version_if_valid(
                    &rev_item.rev_id,
                    CURRENT_XCF_ENCODER_VERSION,
                );
                return;
            }
            for lay in &rev_item.layouts {
                let idx = usize::try_from(lay.layout_index).unwrap_or(0);
                if let Some(bundle) = layouts.get(idx).cloned() {
                    let _ = persist_and_replace_layout_blocking(
                        &state.pack,
                        &state.repo,
                        &rev_item.rev_id,
                        &lay.layout_id,
                        lay.layout_index,
                        bundle,
                        true,
                    );
                } else if lay.xcf_stored_len > 0 {
                    let _ = state
                        .repo
                        .set_layout_encoder_version(&lay.layout_id, CURRENT_XCF_ENCODER_VERSION);
                }
            }
        }
    }
}

fn recover_single_layout_blocking(state: &AppState, item: &IncompleteLayoutRecord) {
    let source_bytes = match state.pack.read_slice_decoded(
        VolumeKind::Source,
        item.source_vol_seq,
        item.source_offset,
    ) {
        Ok(bytes) => bytes,
        Err(err) => {
            state.telemetry.record_bg_error(
                "startup_recovery_read_source",
                &item.layout_id,
                &err.to_string(),
            );
            let _ = state.repo.mark_layout_failed(&item.layout_id);
            return;
        }
    };

    let parsed = match state
        .converter
        .parse_source_bytes(&item.title, &source_bytes)
    {
        Ok(p) => p,
        Err(err) => {
            state.telemetry.record_bg_error(
                "startup_recovery_parse",
                &item.layout_id,
                "source parse failed during startup recovery",
            );
            let _ = err;
            let _ = state.repo.mark_layout_failed(&item.layout_id);
            return;
        }
    };

    let bundle = match parsed {
        ParsedDrawing::Cad(doc) => {
            let mut raster_hashes: HashMap<String, u64> = state
                .repo
                .get_raster_bindings_for_revision(&item.rev_id)
                .unwrap_or_default()
                .into_iter()
                .collect();
            if let Err(err) = ensure_embedded_rasters_bound_blocking(
                &state.pack,
                &state.repo,
                &item.rev_id,
                &doc,
                &mut raster_hashes,
            ) {
                state.telemetry.record_bg_error(
                    "startup_recovery_embedded_rasters",
                    &item.layout_id,
                    &err.message,
                );
                let _ = state.repo.mark_layout_failed(&item.layout_id);
                return;
            }
            let opts = VectorizeOptions {
                progressive_threshold_prims: state.progressive_threshold_prims,
                raster_hashes,
            };
            let idx = usize::try_from(item.layout_index).unwrap_or(0);
            match state.converter.vectorize_layout(&doc, idx, &opts) {
                Ok(b) => b,
                Err(err) => {
                    state.telemetry.record_bg_error(
                        "startup_recovery_vectorize",
                        &item.layout_id,
                        "layout vectorization failed during startup recovery",
                    );
                    let _ = err;
                    let _ = state.repo.mark_layout_failed(&item.layout_id);
                    return;
                }
            }
        }
        ParsedDrawing::PreConverted { mut layouts, .. } => {
            let idx = usize::try_from(item.layout_index).unwrap_or(0);
            if idx < layouts.len() {
                layouts.swap_remove(idx)
            } else if let Some(first) = layouts.into_iter().next() {
                first
            } else {
                state.telemetry.record_bg_error(
                    "startup_recovery_empty_preconverted",
                    &item.layout_id,
                    "pre-converted container contained zero layouts",
                );
                let _ = state.repo.mark_layout_failed(&item.layout_id);
                return;
            }
        }
    };

    if let Err(err) = persist_and_replace_layout_blocking(
        &state.pack,
        &state.repo,
        &item.rev_id,
        &item.layout_id,
        item.layout_index,
        bundle,
        true,
    ) {
        state
            .telemetry
            .record_bg_error("startup_recovery_persist", &item.layout_id, &err.message);
        let _ = state.repo.mark_layout_failed(&item.layout_id);
    }
}

fn persist_and_replace_layout_blocking(
    pack: &PackStore,
    repo: &StorageRepo,
    rev_id: &str,
    layout_id: &str,
    layout_index: i64,
    bundle: ConvertedLayoutBundle,
    increment_generation: bool,
) -> Result<i64, ApiError> {
    // During an in-place encoder upgrade rebuild (`increment_generation == true`), prepare
    // `item_rev`-guarded atomic hash + bbox migrations for any existing annotations anchored on
    // this exact revision/layout so unchanged curves stay `Intact` across encoder upgrades.
    let annotation_migrations: Vec<xcad_storage::AnnotationEncoderMigration> =
        if increment_generation {
            match repo.list_entity_annotations_for_anchored_layout(rev_id, &bundle.name) {
                Ok(anns) if !anns.is_empty() => {
                    if let Ok((origin_f64, primary_items)) =
                        crate::drift::extract_entity_snapshots_with_origin_and_kinds(
                            &bundle.primary_xcf_raw_bytes,
                        )
                    {
                        let mut snaps = Vec::with_capacity(primary_items.len());
                        let mut curve_entities = std::collections::HashSet::new();
                        for (snap, kind) in primary_items {
                            if matches!(kind, 3..=6) {
                                curve_entities.insert((snap.viewport_id, snap.handle));
                            }
                            snaps.push(snap);
                        }
                        for tile in &bundle.tiles {
                            if let Ok((_, t_items)) =
                                crate::drift::extract_entity_snapshots_with_origin_and_kinds(
                                    &tile.xcf_raw_bytes,
                                )
                            {
                                for (snap, kind) in t_items {
                                    if matches!(kind, 3..=6) {
                                        curve_entities.insert((snap.viewport_id, snap.handle));
                                    }
                                    snaps.push(snap);
                                }
                            }
                        }
                        let index = crate::drift::build_entity_index(snaps);
                        anns.iter()
                            .filter_map(|ann| {
                                crate::drift::match_upgraded_entity_migration(
                                    ann,
                                    origin_f64,
                                    &index,
                                    &curve_entities,
                                )
                            })
                            .collect()
                    } else {
                        Vec::new()
                    }
                }
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };

    let primary_slice = pack
        .append_zstd(VolumeKind::Xcf2d, &bundle.primary_xcf_raw_bytes, 3)
        .map_err(|e| ApiError::internal(format!("failed persisting primary XCF slice: {e}")))?;
    let primary_etag = format!("{:016x}", primary_slice.checksum_xxh3);

    let (search_vol_seq, search_offset, search_stored_len, search_raw_len, search_etag) =
        if let Some(ref search_bytes) = bundle.search_xcf_raw_bytes {
            let s_slice = pack
                .append_zstd(VolumeKind::Xcf2d, search_bytes, 3)
                .map_err(|e| {
                    ApiError::internal(format!("failed persisting search.xcf slice: {e}"))
                })?;
            (
                s_slice.vol_seq,
                s_slice.offset,
                s_slice.stored_len,
                s_slice.raw_len,
                format!("{:016x}", s_slice.checksum_xxh3),
            )
        } else {
            (0, 0, 0, 0, String::new())
        };

    let mut tile_inputs = Vec::with_capacity(bundle.tiles.len());
    for tile in bundle.tiles {
        let t_slice = pack
            .append_zstd(VolumeKind::Xcf2d, &tile.xcf_raw_bytes, 3)
            .map_err(|e| ApiError::internal(format!("failed persisting tile XCF slice: {e}")))?;
        tile_inputs.push(NewLayoutTileInput {
            layout_id: layout_id.to_string(),
            tile_id: tile.tile_id,
            rev_id: rev_id.to_string(),
            hilbert_code: tile.hilbert_code,
            bbox_rte: tile.bbox_rte,
            xcf_vol_seq: t_slice.vol_seq,
            xcf_offset: t_slice.offset,
            xcf_stored_len: t_slice.stored_len,
            xcf_raw_len: t_slice.raw_len,
            etag_xxh3: tile.etag_xxh3,
            prim_count: tile.prim_count,
            state: "ready".to_string(),
        });
    }

    let layout_input = NewLayoutV3Input {
        layout_id: layout_id.to_string(),
        rev_id: rev_id.to_string(),
        layout_index,
        name: bundle.name,
        is_paper: bundle.is_paper,
        xcf_vol_seq: primary_slice.vol_seq,
        xcf_offset: primary_slice.offset,
        xcf_stored_len: primary_slice.stored_len,
        xcf_raw_len: primary_slice.raw_len,
        etag: primary_etag,
        prim_count: bundle.prim_count,
        xcf_mode: bundle.primary_mode,
        tile_count: u32::try_from(tile_inputs.len()).unwrap_or(u32::MAX),
        conversion_state: "ready".to_string(),
        layout_generation: 1,
        search_vol_seq,
        search_offset,
        search_stored_len,
        search_raw_len,
        search_etag,
        encoder_version: CURRENT_XCF_ENCODER_VERSION,
    };

    repo.replace_layout_v3_with_annotation_migrations(
        &layout_input,
        &tile_inputs,
        increment_generation,
        &annotation_migrations,
    )
    .map_err(|e| ApiError::internal(format!("failed committing atomic layout replacement: {e}")))
}

async fn metrics_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
) -> Result<Response, ApiError> {
    if matches!(state.auth_mode, AuthMode::Bearer { .. }) && !identity.is_system_admin() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let body = state.telemetry.render_prometheus(&state.repo);
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )
        .body(Body::from(body))
        .map_err(|e| ApiError::internal(format!("failed building metrics response: {e}")))
}

/// JSON payload returned by `GET /healthz` and `GET /api/v1/health`.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: &'static str,
    pub engine: &'static str,
    pub xcf_version: u16,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutDto {
    pub layout_id: String,
    pub layout_index: i64,
    pub name: String,
    pub is_paper: bool,
    pub prim_count: u32,
    pub xcf_raw_len: u64,
    pub xcf_stored_len: u64,
    pub etag: String,
    pub xcf_url: String,
    pub xcf_mode: u8,
    pub tile_count: u32,
    pub conversion_state: String,
    pub layout_generation: i64,
    pub encoder_version: i64,
    pub tiles_url: String,
    pub search_url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingSummaryDto {
    pub doc_id: String,
    pub title: String,
    pub latest_rev_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionSummaryDto {
    pub rev_id: String,
    pub doc_id: String,
    pub rev_no: i64,
    pub source_sha256: String,
    pub source_format: String,
    pub status: String,
    pub created_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size_bytes: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OptionalRevQuery {
    rev_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingDetailDto {
    pub doc_id: String,
    pub title: String,
    pub rev_id: Option<String>,
    pub rev_no: Option<i64>,
    pub source_sha256: Option<String>,
    pub source_format: Option<String>,
    pub status: Option<String>,
    pub created_at_ms: i64,
    pub layouts: Vec<LayoutDto>,
    pub missing_images: Vec<String>,
    pub raster_bindings: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rollback_token: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingThumbnailUploadDto {
    pub doc_id: String,
    pub thumbnail_hash_hex: String,
    pub thumbnail_url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TileManifestEntryDto {
    pub tile_id: u16,
    pub hilbert_code: u32,
    pub bbox_rte: [f32; 4],
    pub prim_count: u32,
    pub xcf_raw_len: u64,
    pub xcf_stored_len: u64,
    pub etag_xxh3: String,
    pub state: String,
    pub xcf_url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutTilesManifestDto {
    pub doc_id: String,
    pub layout_id: String,
    pub xcf_mode: u8,
    pub conversion_state: String,
    pub layout_generation: i64,
    pub encoder_version: i64,
    pub search_state: String,
    pub search_etag: String,
    pub search_url: String,
    pub tile_count: u32,
    pub tiles: Vec<TileManifestEntryDto>,
}

#[derive(Serialize)]
struct ApiErrorBody {
    error: &'static str,
    message: String,
}

pub(crate) struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: "bad_request",
            message: message.into(),
        }
    }

    pub(crate) fn ssrf_blocked(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: "ssrf_blocked",
            message: message.into(),
        }
    }

    pub(crate) fn range_not_satisfiable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::RANGE_NOT_SATISFIABLE,
            code: "range_not_satisfiable",
            message: message.into(),
        }
    }

    pub(crate) fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "forbidden",
            message: message.into(),
        }
    }

    pub(crate) fn payload_too_large(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: "payload_too_large",
            message: message.into(),
        }
    }

    pub(crate) fn unsupported_media_type(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: "unsupported_media_type",
            message: message.into(),
        }
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code: "not_found",
            message: message.into(),
        }
    }

    pub(crate) fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code: "conflict",
            message: message.into(),
        }
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            message: message.into(),
        }
    }
}

impl From<AuthError> for ApiError {
    fn from(value: AuthError) -> Self {
        match value {
            AuthError::ForbiddenScope => Self::forbidden("Bearer token lacks required doc scope"),
            AuthError::ForbiddenCapability => {
                Self::forbidden("Current session lacks required capability")
            }
            AuthError::MissingHeader
            | AuthError::MalformedHeader
            | AuthError::InvalidSignature
            | AuthError::Expired => Self {
                status: StatusCode::UNAUTHORIZED,
                code: "unauthorized",
                message: "Authentication required".to_string(),
            },
        }
    }
}

impl From<RasterError> for ApiError {
    fn from(value: RasterError) -> Self {
        match value {
            RasterError::BadRequest(msg) => Self::bad_request(msg),
            RasterError::PayloadTooLarge(msg) => Self::payload_too_large(msg),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: self.code,
                message: self.message,
            }),
        )
            .into_response()
    }
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn format_hash64_hex(hash64: u64) -> String {
    format!("{hash64:016x}")
}

pub(crate) fn format_thumbnail_url(doc_id: &str, thumbnail_hash64: Option<u64>) -> Option<String> {
    thumbnail_hash64.map(|hash| format!("/api/v1/drawings/{doc_id}/thumbnail?v={hash:016x}"))
}

fn format_raster_bindings(bindings: &BTreeMap<String, u64>) -> BTreeMap<String, String> {
    bindings
        .iter()
        .map(|(k, v)| (k.clone(), format_hash64_hex(*v)))
        .collect()
}

fn compute_missing_images(expected: &[String], bindings: &BTreeMap<String, u64>) -> Vec<String> {
    expected
        .iter()
        .filter(|name| !bindings.contains_key(*name))
        .cloned()
        .collect()
}

fn layout_record_to_dto(doc_id: &str, l: LayoutRecord) -> LayoutDto {
    let xcf_url = format!("/api/v1/drawings/{doc_id}/layouts/{}/xcf", l.layout_id);
    let tiles_url = format!("/api/v1/drawings/{doc_id}/layouts/{}/tiles", l.layout_id);
    let search_url = format!(
        "/api/v1/drawings/{doc_id}/layouts/{}/search.xcf",
        l.layout_id
    );
    LayoutDto {
        layout_id: l.layout_id,
        layout_index: l.layout_index,
        name: l.name,
        is_paper: l.is_paper,
        prim_count: l.prim_count,
        xcf_raw_len: l.xcf_raw_len,
        xcf_stored_len: l.xcf_stored_len,
        etag: l.etag,
        xcf_url,
        xcf_mode: l.xcf_mode,
        tile_count: l.tile_count,
        conversion_state: l.conversion_state,
        layout_generation: l.layout_generation,
        encoder_version: l.encoder_version,
        tiles_url,
        search_url,
    }
}

fn build_drawing_detail_dto(
    repo: &StorageRepo,
    detail: xcad_storage::DocumentDetail,
) -> Result<DrawingDetailDto, StorageError> {
    let (missing_images, raster_bindings) = if let Some(ref rev) = detail.revision {
        let bindings = repo.get_raster_bindings_for_revision(&rev.rev_id)?;
        let expected = repo.get_expected_rasters_for_revision(&rev.rev_id)?;
        let missing = compute_missing_images(&expected, &bindings);
        (missing, format_raster_bindings(&bindings))
    } else {
        (Vec::new(), BTreeMap::new())
    };

    let layouts = detail
        .layouts
        .into_iter()
        .map(|l| layout_record_to_dto(&detail.document.doc_id, l))
        .collect();

    let file_size_bytes = match detail.revision.as_ref() {
        Some(rev) => rev.file_size_bytes,
        None => detail.document.file_size_bytes,
    };
    let thumbnail_url =
        format_thumbnail_url(&detail.document.doc_id, detail.document.thumbnail_hash64);
    Ok(DrawingDetailDto {
        doc_id: detail.document.doc_id,
        title: detail.document.title,
        rev_id: detail.revision.as_ref().map(|r| r.rev_id.clone()),
        rev_no: detail.revision.as_ref().map(|r| r.rev_no),
        source_sha256: detail.revision.as_ref().map(|r| r.source_sha256.clone()),
        source_format: detail.revision.as_ref().map(|r| r.source_format.clone()),
        status: detail.revision.as_ref().map(|r| r.status.clone()),
        created_at_ms: detail.document.created_at_ms,
        layouts,
        missing_images,
        raster_bindings,
        file_size_bytes,
        thumbnail_url,
        rollback_token: None,
    })
}

fn load_drawing_detail_dto(
    repo: &StorageRepo,
    doc_id: &str,
) -> Result<Option<DrawingDetailDto>, StorageError> {
    let Some(detail) = repo.get_document_detail(doc_id)? else {
        return Ok(None);
    };
    build_drawing_detail_dto(repo, detail).map(Some)
}

fn load_drawing_revision_detail_dto(
    repo: &StorageRepo,
    doc_id: &str,
    rev_id: &str,
) -> Result<Option<DrawingDetailDto>, StorageError> {
    let Some(detail) = repo.get_document_revision_detail(doc_id, rev_id)? else {
        return Ok(None);
    };
    build_drawing_detail_dto(repo, detail).map(Some)
}

async fn health_handler() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        engine: "xcad",
        xcf_version: XCF_PROTOCOL_VERSION,
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUserDto {
    pub sub: String,
    pub display_name: String,
    pub role_label: Option<String>,
    pub capabilities: Vec<crate::auth::Capability>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionResponseDto {
    pub auth_mode: &'static str,
    pub user: SessionUserDto,
    pub watermark_enforced: bool,
    pub doc_scope: Option<String>,
    pub embed_allowed_origins: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbedConfigDto {
    pub auth_mode: &'static str,
    pub watermark_enforced: bool,
    pub embed_allowed_origins: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sso_mode: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sso_login_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sso_logout_url: Option<String>,
}

async fn embed_config_handler(State(state): State<AppState>) -> Json<EmbedConfigDto> {
    let auth_mode = match state.auth_mode {
        AuthMode::Open => "open",
        AuthMode::Bearer { .. } => "bearer",
    };
    let (sso_mode, sso_login_url, sso_logout_url) = state.sso.embed_config_fields(&state.auth_mode);
    Json(EmbedConfigDto {
        auth_mode,
        watermark_enforced: state.watermark_force,
        embed_allowed_origins: (*state.embed_allowed_origins).clone(),
        sso_mode,
        sso_login_url,
        sso_logout_url,
    })
}

async fn session_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
) -> Json<SessionResponseDto> {
    Json(SessionResponseDto {
        auth_mode: identity.auth_mode,
        user: SessionUserDto {
            sub: identity.sub,
            display_name: identity.display_name,
            role_label: identity.role_label,
            capabilities: identity.capabilities.to_vec(),
        },
        watermark_enforced: identity.watermark_enforced,
        doc_scope: identity.doc_scope,
        embed_allowed_origins: (*state.embed_allowed_origins).clone(),
    })
}

async fn auth_middleware(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let method = req.method();
    if method == Method::OPTIONS {
        return next.run(req).await;
    }

    // Strictly scope auth interception to `/api/v1/*` (exempt `/api/v1/health`, `/api/v1/embed/config`,
    // `/api/v1/auth/sso/login`, and `/api/v1/auth/sso/callback`) and `/openapi/v1/*` (exempt
    // `GET`/`HEAD` `/openapi/v1/openapi.json` and `GET`/`HEAD`
    // `/openapi/v1/conversions/{job_id}/artifacts/{artifact_id}`, which performs dual Bearer-header /
    // `?exp=&sig=` HMAC verification inside its handler).
    // `/ws/v1/collab`, `/healthz`, and static routes pass through untouched.
    let requires_api_auth = (path.starts_with("/api/v1/")
        && path != "/api/v1/health"
        && path != "/api/v1/embed/config"
        && path != "/api/v1/auth/sso/login"
        && path != "/api/v1/auth/sso/callback")
        || (path.starts_with("/openapi/v1/")
            && !(matches!(*method, Method::GET | Method::HEAD)
                && path == "/openapi/v1/openapi.json")
            && !(matches!(*method, Method::GET | Method::HEAD)
                && conversions::is_conversion_artifact_download_path(path)));
    if !requires_api_auth {
        return next.run(req).await;
    }

    let identity = match authorize_request_identity(
        &state.auth_mode,
        req.headers(),
        state.watermark_force,
        state.current_unix_secs(),
    ) {
        Ok(id) => id,
        Err(err) => return err.into_response(),
    };

    req.extensions_mut().insert(identity);
    next.run(req).await
}

fn parse_origin_authority(origin: &str) -> Option<(&'static str, &str, u16)> {
    let trimmed = origin.trim().trim_end_matches('/');
    let (scheme, default_port, rest) = if trimmed
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
    {
        ("https", 443u16, &trimmed[8..])
    } else if trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
    {
        ("http", 80u16, &trimmed[7..])
    } else {
        return None;
    };
    if rest.is_empty()
        || rest.contains('/')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
        || rest.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return None;
    }
    let (host, port_opt) = parse_host_header_strict(rest)?;
    Some((scheme, host, port_opt.unwrap_or(default_port)))
}

fn parse_host_header_strict(authority: &str) -> Option<(&str, Option<u16>)> {
    let trimmed = authority.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| {
            b <= 0x20 || b == 0x7f || matches!(b, b'/' | b'\\' | b'@' | b'?' | b'#' | b';' | b',')
        })
    {
        return None;
    }
    if let Some(after_open) = trimmed.strip_prefix('[') {
        let (ipv6_host, rest) = after_open.split_once(']')?;
        if ipv6_host.is_empty()
            || !ipv6_host
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        let port_opt = if rest.is_empty() {
            None
        } else {
            let p = rest.strip_prefix(':')?.parse::<u16>().ok()?;
            if p == 0 {
                return None;
            }
            Some(p)
        };
        return Some((ipv6_host, port_opt));
    }
    if let Some((h, p_str)) = trimmed.rsplit_once(':') {
        if h.is_empty() || h.contains(':') {
            return None;
        }
        let p = p_str.parse::<u16>().ok()?;
        if p == 0 {
            return None;
        }
        Some((h, Some(p)))
    } else {
        Some((trimmed, None))
    }
}

fn normalize_ip_addr(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip {
        std::net::IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(std::net::IpAddr::V4)
            .unwrap_or(std::net::IpAddr::V6(v6)),
        other => other,
    }
}

fn is_loopback_host(host: &str) -> bool {
    let clean = host.trim_end_matches('.');
    clean.eq_ignore_ascii_case("localhost")
        || clean
            .parse::<std::net::IpAddr>()
            .map(normalize_ip_addr)
            .is_ok_and(|ip| ip.is_loopback())
}

fn should_enforce_host_validation(state: &AppState) -> bool {
    state.auth_mode == AuthMode::Open || !state.allowed_hosts.is_empty()
}

/// Extracts the request's `Host` header (HTTP/1.1) or URI `:authority` (HTTP/2).
/// Returns `None` when neither is present, `Some(Err(()))` on non-UTF-8 `Host`, or `Some(Ok(authority))`.
fn extract_request_host<'a>(
    headers: &'a HeaderMap,
    uri: &'a axum::http::Uri,
) -> Option<Result<&'a str, ()>> {
    if let Some(val) = headers.get(header::HOST) {
        return Some(val.to_str().map_err(|_| ()));
    }
    uri.authority().map(|a| Ok(a.as_str()))
}

fn is_host_header_allowed(host_header: &str, state: &AppState) -> bool {
    let Some((raw_req_host, req_port_opt)) = parse_host_header_strict(host_header) else {
        return false;
    };
    let req_host = raw_req_host.trim_end_matches('.');
    if req_host.is_empty() {
        return false;
    }

    // 1. Loopback authorities (localhost, 127.0.0.0/8, [::1]), pinned to bound port when known.
    if is_loopback_host(req_host) {
        if let Some(bound) = state.listen_addr {
            if bound.port() == 0
                || req_port_opt == Some(bound.port())
                || (req_port_opt.is_none() && matches!(bound.port(), 80 | 443))
            {
                return true;
            }
        } else {
            return true;
        }
    }

    // 2. Exact bound non-loopback listener IP + port (e.g. LAN interface).
    if let Some(bound) = state.listen_addr {
        let bound_norm = normalize_ip_addr(bound.ip());
        if !bound_norm.is_loopback()
            && !bound_norm.is_unspecified()
            && req_host
                .parse::<std::net::IpAddr>()
                .map(normalize_ip_addr)
                .ok()
                == Some(bound_norm)
            && (bound.port() == 0
                || req_port_opt == Some(bound.port())
                || (req_port_opt.is_none() && matches!(bound.port(), 80 | 443)))
        {
            return true;
        }
    }

    // 2b. Out-of-the-box LAN / Docker open mode (`XCAD_AUTH_MODE=open` + `XCAD_ALLOW_INSECURE_OPEN=1`)
    //     on an unspecified wildcard listener (`0.0.0.0` / `[::]`): allow non-loopback literal IP
    //     `Host` headers regardless of external mapped port. Normalize IPv4-mapped IPv6 addresses
    //     first so `[::ffff:127.0.0.1]:9999` never bypasses the loopback port-match check.
    if state.auth_mode == AuthMode::Open
        && state.allow_insecure_open
        && state.listen_addr.is_some_and(|b| b.ip().is_unspecified())
        && req_host
            .parse::<std::net::IpAddr>()
            .map(normalize_ip_addr)
            .is_ok_and(|ip| !ip.is_loopback())
    {
        return true;
    }

    // 3. Authorities from configured CORS/embed origins and optional XCAD_PUBLIC_ORIGIN.
    let origin_iter = state
        .cors_allowed_origins
        .iter()
        .map(String::as_str)
        .chain(state.public_origin.as_deref().map(String::as_str));
    for origin in origin_iter {
        if let Some((scheme, orig_host, orig_port)) = parse_origin_authority(origin) {
            let default_port = if scheme == "https" { 443 } else { 80 };
            if req_host.eq_ignore_ascii_case(orig_host.trim_end_matches('.'))
                && req_port_opt.unwrap_or(default_port) == orig_port
            {
                return true;
            }
        }
    }

    // 4. Explicit XCAD_ALLOWED_HOSTS entries (`host` or `host:port`, allowing omitted default ports 80/443).
    for entry in state.allowed_hosts.iter() {
        if let Some((entry_host, entry_port_opt)) = parse_host_header_strict(entry) {
            let port_matches = match (entry_port_opt, req_port_opt) {
                (None, _) => true,
                (Some(ep), Some(rp)) => ep == rp,
                (Some(80 | 443), None) => true,
                (Some(_), None) => false,
            };
            if req_host.eq_ignore_ascii_case(entry_host.trim_end_matches('.')) && port_matches {
                return true;
            }
        }
    }

    false
}

/// Resolves the known external request scheme in strict priority order:
/// 1. Configured `XCAD_PUBLIC_ORIGIN` (unforgeable operator setting, highest priority)
/// 2. Rightmost proxy-appended `X-Forwarded-Proto` or RFC 7239 `Forwarded` `proto=` parameter
/// 3. `None` when neither is present (unknown — e.g. TLS proxy omitting `X-Forwarded-Proto`).
fn known_request_scheme(headers: &HeaderMap, state: &AppState) -> Option<&'static str> {
    if let Some(ref pub_origin) = state.public_origin {
        if let Some((scheme, _, _)) = parse_origin_authority(pub_origin) {
            return Some(scheme);
        }
    }
    if let Some(proto_raw) = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
    {
        if let Some(last) = proto_raw.rsplit(',').next() {
            let norm = last.trim();
            if norm.eq_ignore_ascii_case("https") {
                return Some("https");
            }
            if norm.eq_ignore_ascii_case("http") {
                return Some("http");
            }
        }
    }
    if let Some(fwd_raw) = headers.get("forwarded").and_then(|v| v.to_str().ok()) {
        if let Some(last_elem) = fwd_raw.rsplit(',').next() {
            for param in last_elem.split(';') {
                if let Some((k, v)) = param.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("proto") {
                        let val = v.trim().trim_matches('"');
                        if val.eq_ignore_ascii_case("https") {
                            return Some("https");
                        }
                        if val.eq_ignore_ascii_case("http") {
                            return Some("http");
                        }
                    }
                }
            }
        }
    }
    None
}

fn is_sec_fetch_site_cross_origin(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| {
            let norm = raw.trim().to_ascii_lowercase();
            norm != "same-origin" && norm != "none"
        })
}

fn is_origin_same_as_request(headers: &HeaderMap, uri: &axum::http::Uri, state: &AppState) -> bool {
    let Some(origin_str) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if is_sec_fetch_site_cross_origin(headers) {
        return false;
    }
    let Some(Ok(host_header)) = extract_request_host(headers, uri) else {
        return false;
    };
    if should_enforce_host_validation(state) && !is_host_header_allowed(host_header, state) {
        return false;
    }
    let Some((orig_scheme, orig_host, orig_port)) = parse_origin_authority(origin_str) else {
        return false;
    };
    let Some((req_host, req_port_opt)) = parse_host_header_strict(host_header) else {
        return false;
    };
    if !orig_host
        .trim_end_matches('.')
        .eq_ignore_ascii_case(req_host.trim_end_matches('.'))
    {
        return false;
    }

    match known_request_scheme(headers, state) {
        Some(req_scheme) => {
            if orig_scheme != req_scheme {
                return false;
            }
            let req_default_port = if req_scheme == "https" { 443 } else { 80 };
            orig_port == req_port_opt.unwrap_or(req_default_port)
        }
        None => {
            // Effective scheme is unknown (e.g. TLS proxy omitting X-Forwarded-Proto and no
            // XCAD_PUBLIC_ORIGIN). Sec-Fetch-Site was already checked above (rejecting same-site
            // cross-scheme browser requests); verify port consistency against Origin's scheme.
            let default_port = if orig_scheme == "https" { 443 } else { 80 };
            orig_port == req_port_opt.unwrap_or(default_port)
        }
    }
}

fn find_allowed_cors_origin<'a>(
    headers: &'a HeaderMap,
    allowed_origins: &[String],
) -> Option<&'a str> {
    let raw_origin = headers.get(header::ORIGIN)?.to_str().ok()?;
    let norm_origin = raw_origin.trim().trim_end_matches('/');
    let (req_scheme, req_host, req_port) = parse_origin_authority(norm_origin)?;
    let is_allowed = allowed_origins.iter().any(|allowed| {
        parse_origin_authority(allowed).is_some_and(|(s, h, p)| {
            s == req_scheme
                && h.trim_end_matches('.')
                    .eq_ignore_ascii_case(req_host.trim_end_matches('.'))
                && p == req_port
        })
    });
    if is_allowed {
        Some(norm_origin)
    } else {
        None
    }
}

/// Returns `true` if the request has no `Origin` header, or if `Origin` is either explicitly
/// allowlisted or strictly same-origin (matching scheme, validated `Host`/`:authority`, port, and `Sec-Fetch-Site`).
pub(crate) fn is_request_origin_allowed(
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    state: &AppState,
) -> bool {
    if !headers.contains_key(header::ORIGIN) {
        return true;
    }
    if find_allowed_cors_origin(headers, &state.cors_allowed_origins).is_some() {
        return true;
    }
    is_origin_same_as_request(headers, uri, state)
}

fn is_capability_signed_artifact_request(
    state: &AppState,
    path: &str,
    query: Option<&str>,
) -> bool {
    let AuthMode::Bearer { ref secret } = state.auth_mode else {
        return false;
    };
    let Some((job_id, artifact_id)) = conversions::parse_conversion_artifact_download_path(path)
    else {
        return false;
    };
    let Some(raw_query) = query else {
        return false;
    };
    let mut exp_opt: Option<u64> = None;
    let mut sig_opt: Option<&str> = None;
    for pair in raw_query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "exp" {
                exp_opt = v.parse::<u64>().ok();
            } else if k == "sig" && !v.is_empty() {
                sig_opt = Some(v);
            }
        }
    }
    let (Some(exp), Some(sig)) = (exp_opt, sig_opt) else {
        return false;
    };
    crate::auth::verify_artifact_download_sig(
        secret,
        job_id,
        artifact_id,
        exp,
        sig,
        state.current_unix_secs(),
    )
    .is_ok()
}

fn is_public_wildcard_cors_route(
    state: &AppState,
    method: &Method,
    path: &str,
    query: Option<&str>,
) -> bool {
    matches!(
        path,
        "/healthz"
            | "/api/v1/health"
            | "/statics/XCadSDK.js"
            | "/statics/XCadSDK.js.LEGAL.txt"
            | "/THIRD_PARTY_NOTICES.txt"
            | "/openapi/v1/openapi.json"
    ) || (matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
        && is_capability_signed_artifact_request(state, path, query))
}

fn append_vary_origin(headers: &mut HeaderMap) {
    match headers.get(header::VARY).and_then(|v| v.to_str().ok()) {
        None => {
            headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
        Some(existing) => {
            let already = existing
                .split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("origin"));
            if !already {
                let merged = format!("{existing}, Origin");
                if let Ok(val) = HeaderValue::from_str(&merged) {
                    headers.insert(header::VARY, val);
                }
            }
        }
    }
}

async fn public_health_cors_layer(req: Request, next: Next) -> Response {
    let mut response = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response
}

async fn cors_layer(State(state): State<AppState>, req: Request, next: Next) -> Response {
    // 1. DNS rebinding protection: validate the Host / HTTP/2 :authority header in open mode
    //    or whenever XCAD_ALLOWED_HOSTS is explicitly configured. Reject missing Host headers on
    //    bound listeners (e.g. raw HTTP/1.0) or when XCAD_ALLOWED_HOSTS is explicitly configured.
    if should_enforce_host_validation(&state) {
        let host_opt = extract_request_host(req.headers(), req.uri());
        let reject_host = match host_opt {
            Some(Ok(h)) => !is_host_header_allowed(h, &state),
            Some(Err(())) => true,
            None => state.listen_addr.is_some() || !state.allowed_hosts.is_empty(),
        };
        if reject_host {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "error": "forbidden_host",
                    "message": "Request Host header is missing or not permitted"
                })),
            )
                .into_response();
        }
    }

    let path = req.uri().path().to_string();
    let query = req.uri().query().map(str::to_string);
    let method = req.method().clone();
    let is_layout_route = path.contains("/layouts/");
    let is_conversion_route = path.starts_with("/openapi/v1/conversions");
    let is_public_wildcard =
        is_public_wildcard_cors_route(&state, &method, &path, query.as_deref());
    let has_origin_header = req.headers().contains_key(header::ORIGIN);
    let is_cross_site_fetch = is_sec_fetch_site_cross_origin(req.headers());
    let has_cors_allowlist = !state.cors_allowed_origins.is_empty();
    let matched_allowlist_origin =
        find_allowed_cors_origin(req.headers(), &state.cors_allowed_origins).map(str::to_string);

    // 2. Block cross-origin browser CSRF mutations (e.g. simple multipart POSTs without preflight)
    //    and cross-site WebSocket upgrades from disallowed origins before reaching any route handler.
    let is_state_changing = matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    let is_api_route = path.starts_with("/api/v1/") || path.starts_with("/openapi/v1/");
    let is_ws_route = path.starts_with("/ws/");
    if ((is_state_changing && is_api_route) || is_ws_route)
        && has_origin_header
        && !is_request_origin_allowed(req.headers(), req.uri(), &state)
    {
        let mut resp = (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "forbidden_origin",
                "message": if is_ws_route {
                    "WebSocket upgrade from disallowed Origin"
                } else {
                    "Cross-origin state-changing request from disallowed Origin"
                }
            })),
        )
            .into_response();
        append_vary_origin(resp.headers_mut());
        return resp;
    }

    let mut response = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };

    let expose_retry = is_layout_route || response.headers().contains_key(header::RETRY_AFTER);
    let has_server_timing = response.headers().contains_key("server-timing");
    let headers = response.headers_mut();
    if has_server_timing {
        if is_public_wildcard {
            headers.insert("timing-allow-origin", HeaderValue::from_static("*"));
        } else if let Some(ref origin) = matched_allowlist_origin {
            if let Ok(val) = HeaderValue::from_str(origin) {
                headers.insert("timing-allow-origin", val);
            }
        } else if !has_origin_header && !is_cross_site_fetch {
            headers.insert("timing-allow-origin", HeaderValue::from_static("*"));
        }
    }
    if is_public_wildcard {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    } else {
        if has_cors_allowlist || has_origin_header {
            append_vary_origin(headers);
        }
        if let Some(ref origin) = matched_allowlist_origin {
            if let Ok(val) = HeaderValue::from_str(origin) {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
            }
        }
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        if is_conversion_route {
            HeaderValue::from_static(
                "Authorization, Content-Type, If-None-Match, Range, Accept, X-XCad-User-Sub, X-XCad-User-Name, X-XCad-Confirm-Clear, X-XCad-Rollback-Token",
            )
        } else {
            HeaderValue::from_static(
                "Authorization, Content-Type, If-None-Match, Accept, X-XCad-User-Sub, X-XCad-User-Name, X-XCad-Confirm-Clear, X-XCad-Rollback-Token",
            )
        },
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        if is_conversion_route {
            HeaderValue::from_static("ETag, Accept-Ranges, Content-Range, Content-Length")
        } else if expose_retry {
            HeaderValue::from_static("ETag, Retry-After")
        } else {
            HeaderValue::from_static("ETag")
        },
    );
    response
}

fn map_multipart_error(err: axum::extract::multipart::MultipartError, context: &str) -> ApiError {
    if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::payload_too_large(format!("{context}: {err}"))
    } else {
        ApiError::bad_request(format!("{context}: {err}"))
    }
}

struct PendingBgTile {
    layout_id: String,
    expected_generation: i64,
    tile: ConvertedTile,
}

struct PendingBgSearch {
    layout_id: String,
    expected_generation: i64,
    search_bytes: Vec<u8>,
}

struct PendingSecondaryLayout {
    rev_id: String,
    layout_id: String,
    layout_index: i64,
    doc: Arc<CadDocument>,
    raster_hashes: HashMap<String, u64>,
}

struct UploadCommitResult {
    detail: DrawingDetailDto,
    bg_tiles: Vec<PendingBgTile>,
    bg_search: Option<PendingBgSearch>,
    bg_secondary_layouts: Vec<PendingSecondaryLayout>,
    server_timing: String,
}

struct PersistedRasters {
    assets: Vec<RasterAssetRecord>,
    refs: Vec<(String, u64)>,
}

fn filter_expected_rasters(
    rasters: Vec<NormalizedRaster>,
    expected_rasters: &[String],
) -> (
    Vec<NormalizedRaster>,
    HashMap<String, u64>,
    BTreeMap<String, u64>,
) {
    let expected_set: std::collections::HashSet<&str> =
        expected_rasters.iter().map(String::as_str).collect();
    let mut filtered = Vec::with_capacity(rasters.len());
    let mut hashes = HashMap::new();
    let mut bindings = BTreeMap::new();
    for r in rasters {
        if expected_set.contains(r.normalized_basename.as_str()) {
            hashes.insert(r.normalized_basename.clone(), r.asset_hash64);
            bindings.insert(r.normalized_basename.clone(), r.asset_hash64);
            filtered.push(r);
        }
    }
    (filtered, hashes, bindings)
}

fn persist_rasters_dedup(
    pack: &PackStore,
    repo: &StorageRepo,
    rasters: &[NormalizedRaster],
) -> Result<PersistedRasters, ApiError> {
    let mut assets = Vec::with_capacity(rasters.len());
    let mut refs = Vec::with_capacity(rasters.len());
    let mut seen_hashes: HashMap<u64, RasterAssetRecord> = HashMap::new();

    for r in rasters {
        let asset_rec = if let Some(existing) = seen_hashes.get(&r.asset_hash64) {
            existing.clone()
        } else if let Some(existing_db) = repo
            .get_raster_asset_by_hash(r.asset_hash64)
            .map_err(|e| ApiError::internal(format!("failed checking raster dedup: {e}")))?
        {
            seen_hashes.insert(r.asset_hash64, existing_db.clone());
            existing_db
        } else {
            let slice = pack
                .append_raw(VolumeKind::RASTER, &r.stored_bytes)
                .map_err(|e| ApiError::internal(format!("failed persisting raster pack: {e}")))?;
            let rec = RasterAssetRecord {
                asset_hash64: r.asset_hash64,
                mime_type: r.mime_type.to_string(),
                width: r.width,
                height: r.height,
                vol_seq: slice.vol_seq,
                offset: slice.offset,
                stored_len: slice.stored_len,
            };
            seen_hashes.insert(r.asset_hash64, rec.clone());
            rec
        };
        assets.push(asset_rec);
        refs.push((r.normalized_basename.clone(), r.asset_hash64));
    }
    Ok(PersistedRasters { assets, refs })
}

/// Normalizes, deduplicates, persists to `VolumeKind::RASTER`, and binds any `OLE2FRAME`
/// embedded rasters from `doc` that are not yet present in `raster_hashes` for `rev_id`
/// (used during `v8 -> v9` background encoder upgrades and startup recovery).
///
/// Returns `Err` on any `PackStore` or SQLite persistence failure so callers leave
/// `encoder_version < CURRENT_XCF_ENCODER_VERSION` for safe retry instead of stamping `v9`
/// with unbound `asset_hash64 == 0` images.
fn ensure_embedded_rasters_bound_blocking(
    pack: &PackStore,
    repo: &StorageRepo,
    rev_id: &str,
    doc: &CadDocument,
    raster_hashes: &mut HashMap<String, u64>,
) -> Result<(), ApiError> {
    if doc.embedded_rasters.is_empty() {
        return Ok(());
    }
    let mut pending = Vec::new();
    for er in &doc.embedded_rasters {
        let norm = crate::raster::normalize_basename(&er.virtual_name);
        if norm.is_empty() || raster_hashes.contains_key(&norm) {
            continue;
        }
        if let Ok(nr) = normalize_raster_upload(&er.virtual_name, &er.raw_bytes) {
            pending.push(nr);
        }
    }
    if pending.is_empty() {
        return Ok(());
    }
    let PersistedRasters { assets, refs } = persist_rasters_dedup(pack, repo, &pending)?;
    if !refs.is_empty() {
        repo.upsert_raster_assets_and_refs(rev_id, &assets, &refs)
            .map_err(|e| {
                ApiError::internal(format!(
                    "failed persisting embedded OLE raster bindings for {rev_id}: {e}"
                ))
            })?;
        for (name, hash) in refs {
            raster_hashes.insert(name, hash);
        }
    }
    Ok(())
}

async fn read_companion_image_field(
    field: &mut axum::extract::multipart::Field<'_>,
    filename: &str,
) -> Result<Vec<u8>, ApiError> {
    let mut raw = Vec::new();
    let mut total_bytes: u64 = 0;
    while let Some(chunk) = field
        .chunk()
        .await
        .map_err(|e| map_multipart_error(e, "failed reading companion image chunk"))?
    {
        total_bytes = total_bytes
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| ApiError::payload_too_large("companion image size overflow"))?;
        if total_bytes > MAX_COMPANION_IMAGE_BYTES {
            return Err(ApiError::payload_too_large(format!(
                "companion image '{filename}' exceeds 32 MiB limit"
            )));
        }
        raw.extend_from_slice(&chunk);
    }
    if raw.is_empty() {
        return Err(ApiError::bad_request(format!(
            "companion image '{filename}' is empty"
        )));
    }
    Ok(raw)
}

async fn upload_drawing_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    multipart: Multipart,
) -> Result<Response, ApiError> {
    if !identity.can_upload_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    if identity.doc_scope.is_some() {
        return Err(AuthError::ForbiddenScope.into());
    }
    ingest_drawing_multipart(state, identity, None, multipart).await
}

async fn upload_revision_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    multipart: Multipart,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_upload_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    ingest_drawing_multipart(state, identity, Some(doc_id), multipart).await
}

async fn ingest_drawing_multipart(
    state: AppState,
    identity: SessionIdentity,
    existing_doc_id: Option<String>,
    mut multipart: Multipart,
) -> Result<Response, ApiError> {
    let mut uploaded_file: Option<(String, NamedTempFile, String, u64)> = None;
    let mut raw_companion_images: Vec<(String, Vec<u8>)> = Vec::new();

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| map_multipart_error(e, "malformed multipart payload"))?
    {
        let field_name = field.name().unwrap_or("").to_string();
        let filename_opt = field
            .file_name()
            .map(ToOwned::to_owned)
            .filter(|s| !s.trim().is_empty());

        let is_explicit_image_field = matches!(
            field_name.as_str(),
            "image" | "images" | "raster" | "rasters"
        );
        let is_file_field = matches!(field_name.as_str(), "file" | "drawing" | "files");

        if !is_explicit_image_field && !is_file_field {
            continue;
        }

        let mut first_chunk: Option<bytes::Bytes> = None;
        let treat_as_image = if is_explicit_image_field {
            true
        } else if field_name != "drawing"
            && filename_opt
                .as_deref()
                .is_some_and(is_supported_raster_extension)
        {
            // Preserve magic-byte sniffing on `file`: only route a `.png/.jpg/...` part on `file`
            // into companion images when a primary drawing is already present OR its leading bytes
            // actually match a supported raster magic header (so a DWG/DXF/XCF named `wrong.png`
            // still reaches `SandboxVectorizerConverter`).
            let peek = field
                .chunk()
                .await
                .map_err(|e| map_multipart_error(e, "failed reading multipart chunk"))?;
            let is_raster_magic = peek.as_deref().is_some_and(has_supported_raster_magic);
            first_chunk = peek;
            uploaded_file.is_some() || is_raster_magic
        } else {
            false
        };

        if treat_as_image {
            if raw_companion_images.len() >= MAX_COMPANION_IMAGES {
                return Err(ApiError::bad_request(format!(
                    "at most {MAX_COMPANION_IMAGES} companion raster images are allowed per upload"
                )));
            }
            let img_name = filename_opt.ok_or_else(|| {
                ApiError::bad_request("companion image field must include a filename")
            })?;
            let mut raw = Vec::new();
            if let Some(first) = first_chunk {
                let mut total_bytes: u64 = first.len() as u64;
                if total_bytes > MAX_COMPANION_IMAGE_BYTES {
                    return Err(ApiError::payload_too_large(format!(
                        "companion image '{img_name}' exceeds 32 MiB limit"
                    )));
                }
                raw.extend_from_slice(&first);
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|e| map_multipart_error(e, "failed reading companion image chunk"))?
                {
                    total_bytes = total_bytes.checked_add(chunk.len() as u64).ok_or_else(|| {
                        ApiError::payload_too_large("companion image size overflow")
                    })?;
                    if total_bytes > MAX_COMPANION_IMAGE_BYTES {
                        return Err(ApiError::payload_too_large(format!(
                            "companion image '{img_name}' exceeds 32 MiB limit"
                        )));
                    }
                    raw.extend_from_slice(&chunk);
                }
                if raw.is_empty() {
                    return Err(ApiError::bad_request(format!(
                        "companion image '{img_name}' is empty"
                    )));
                }
            } else {
                raw = read_companion_image_field(&mut field, &img_name).await?;
            }
            raw_companion_images.push((img_name, raw));
            continue;
        }

        if uploaded_file.is_some() {
            return Err(ApiError::bad_request(
                "at most one CAD drawing file may be uploaded per request",
            ));
        }

        let filename = filename_opt.unwrap_or_else(|| "untitled.dxf".to_string());
        let mut tmp = NamedTempFile::new()
            .map_err(|e| ApiError::internal(format!("failed to create upload temp file: {e}")))?;
        let mut hasher = Sha256::new();
        let mut total_bytes: u64 = 0;

        if let Some(first) = first_chunk {
            total_bytes = first.len() as u64;
            if total_bytes > state.max_upload_bytes {
                return Err(ApiError::payload_too_large(format!(
                    "uploaded file exceeds limit of {} bytes",
                    state.max_upload_bytes
                )));
            }
            hasher.update(&first);
            tmp.write_all(&first)
                .map_err(|e| ApiError::internal(format!("failed writing upload temp file: {e}")))?;
        }

        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| map_multipart_error(e, "failed reading multipart chunk"))?
        {
            total_bytes = total_bytes
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| ApiError::payload_too_large("upload size overflow"))?;
            if total_bytes > state.max_upload_bytes {
                return Err(ApiError::payload_too_large(format!(
                    "uploaded file exceeds limit of {} bytes",
                    state.max_upload_bytes
                )));
            }
            hasher.update(&chunk);
            tmp.write_all(&chunk)
                .map_err(|e| ApiError::internal(format!("failed writing upload temp file: {e}")))?;
        }
        tmp.flush()
            .map_err(|e| ApiError::internal(format!("failed flushing upload temp file: {e}")))?;

        if total_bytes == 0 {
            return Err(ApiError::bad_request("uploaded file is empty"));
        }

        let sha256_hex = hex::encode(hasher.finalize());
        uploaded_file = Some((filename, tmp, sha256_hex, total_bytes));
    }

    let Some((filename, tmp_file, source_sha256, total_bytes)) = uploaded_file else {
        return Err(ApiError::bad_request(
            "multipart request must include a non-empty 'file' field",
        ));
    };

    let permit = state
        .scheduler
        .acquire_foreground()
        .await
        .map_err(ApiError::internal)?;

    let state_for_commit = state.clone();
    // Run commit + background task registration inside an uncancellable task so client
    // disconnect mid-upload never leaves committed `building` rows unscheduled.
    let detail = tokio::spawn(async move {
        let pack = Arc::clone(&state_for_commit.pack);
        let repo = Arc::clone(&state_for_commit.repo);
        let converter = Arc::clone(&state_for_commit.converter);
        let telemetry = Arc::clone(&state_for_commit.telemetry);
        let progressive_threshold = state_for_commit.progressive_threshold_prims;

        let existing_doc_id_c = existing_doc_id.clone();
        let commit_result =
            tokio::task::spawn_blocking(move || -> Result<UploadCommitResult, ApiError> {
                let _permit = permit;
                let src_path = tmp_file.path();

                let existing_doc_meta = if let Some(ref target_doc_id) = existing_doc_id_c {
                    let existing = repo
                        .get_document_detail(target_doc_id)
                        .map_err(|e| ApiError::internal(format!("failed checking drawing: {e}")))?
                        .ok_or_else(|| {
                            ApiError::not_found(format!("drawing '{target_doc_id}' not found"))
                        })?;
                    Some(existing.document)
                } else {
                    None
                };

                // 1. Validate & normalize all companion images in memory before touching disk packs.
                let mut normalized_rasters = Vec::with_capacity(raw_companion_images.len());
                for (img_name, raw_bytes) in &raw_companion_images {
                    normalized_rasters.push(normalize_raster_upload(img_name, raw_bytes)?);
                }

                // 2. Parse CAD drawing (or validate XCF passthrough) before persisting vol=1 / vol=4.
                let parse_t0 = Instant::now();
                let parsed = converter
                    .parse_source(&filename, src_path)
                    .map_err(|e| match e {
                        ConvertError::BadInput(msg) => ApiError::bad_request(msg),
                        ConvertError::Internal(msg) => ApiError::internal(msg),
                    })?;
                let parse_us = u64::try_from(parse_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                telemetry.upload_parse_us.record_us(parse_us);
                let mut vec_us = 0u64;
                let pack_us;

                let doc_id = existing_doc_meta
                    .as_ref()
                    .map(|d| d.doc_id.clone())
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                let doc_title = existing_doc_meta
                    .as_ref()
                    .map(|d| d.title.clone())
                    .unwrap_or_else(|| filename.clone());
                let now_ms = now_epoch_ms();
                let doc_created_at_ms = existing_doc_meta
                    .as_ref()
                    .map(|d| d.created_at_ms)
                    .unwrap_or(now_ms);
                let existing_thumbnail_hash64 =
                    existing_doc_meta.as_ref().and_then(|d| d.thumbnail_hash64);
                let rev_id = Uuid::new_v4().to_string();
                let async_progressive_enabled = progressive_threshold < usize::MAX;

                let mut layout_inputs: Vec<NewLayoutV3Input> = Vec::new();
                let mut layout_dtos: Vec<LayoutDto> = Vec::new();
                let mut tile_inputs: Vec<NewLayoutTileInput> = Vec::new();
                let mut bg_tiles: Vec<PendingBgTile> = Vec::new();
                let mut bg_search: Option<PendingBgSearch> = None;
                let mut bg_secondary_layouts: Vec<PendingSecondaryLayout> = Vec::new();

                let (source_format, expected_rasters, raster_bindings_u64, committed_rev_no) =
                    match parsed {
                        ParsedDrawing::PreConverted {
                            source_format,
                            layouts,
                            expected_rasters,
                        } => {
                            if layouts.is_empty() {
                                return Err(ApiError::internal("converter produced zero layouts"));
                            }
                            let (matched_rasters, _matched_hashes, raster_bindings_u64) =
                                filter_expected_rasters(normalized_rasters, &expected_rasters);
                            // Persist source & matched rasters only after validation succeeds.
                            let pack_t0 = Instant::now();
                            let src_slice = pack
                                .append_file_raw(VolumeKind::Source, src_path)
                                .map_err(|e| {
                                    ApiError::internal(format!(
                                        "failed persisting source pack: {e}"
                                    ))
                                })?;
                            let PersistedRasters {
                                assets: raster_assets,
                                refs: raster_refs,
                            } = persist_rasters_dedup(&pack, &repo, &matched_rasters)?;

                            for (idx, lay) in layouts.into_iter().enumerate() {
                                let xcf_slice = pack
                                    .append_zstd(VolumeKind::Xcf2d, &lay.primary_xcf_raw_bytes, 3)
                                    .map_err(|e| {
                                        ApiError::internal(format!(
                                            "failed persisting XCF pack: {e}"
                                        ))
                                    })?;
                                let layout_id = Uuid::new_v4().to_string();
                                let base_etag = format!("{:016x}", xcf_slice.checksum_xxh3);
                                let lay_in = NewLayoutV3Input {
                                    layout_id: layout_id.clone(),
                                    rev_id: rev_id.clone(),
                                    layout_index: idx as i64,
                                    name: lay.name.clone(),
                                    is_paper: lay.is_paper,
                                    xcf_vol_seq: xcf_slice.vol_seq,
                                    xcf_offset: xcf_slice.offset,
                                    xcf_stored_len: xcf_slice.stored_len,
                                    xcf_raw_len: xcf_slice.raw_len,
                                    etag: base_etag.clone(),
                                    prim_count: lay.prim_count,
                                    xcf_mode: lay.primary_mode,
                                    tile_count: 0,
                                    conversion_state: "ready".to_string(),
                                    layout_generation: 1,
                                    search_vol_seq: 0,
                                    search_offset: 0,
                                    search_stored_len: 0,
                                    search_raw_len: 0,
                                    search_etag: String::new(),
                                    encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                };
                                layout_dtos.push(LayoutDto {
                                    xcf_url: format!(
                                        "/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"
                                    ),
                                    tiles_url: format!(
                                        "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles"
                                    ),
                                    search_url: format!(
                                        "/api/v1/drawings/{doc_id}/layouts/{layout_id}/search.xcf"
                                    ),
                                    layout_id,
                                    layout_index: idx as i64,
                                    name: lay.name,
                                    is_paper: lay.is_paper,
                                    prim_count: lay.prim_count,
                                    xcf_raw_len: xcf_slice.raw_len,
                                    xcf_stored_len: xcf_slice.stored_len,
                                    etag: base_etag,
                                    xcf_mode: lay.primary_mode,
                                    tile_count: 0,
                                    conversion_state: "ready".to_string(),
                                    layout_generation: 1,
                                    encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                });
                                layout_inputs.push(lay_in);
                            }

                            pack_us =
                                u64::try_from(pack_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                            telemetry.upload_pack_us.record_us(pack_us);
                            let rev_input = NewRevisionInput {
                                rev_id: rev_id.clone(),
                                doc_id: doc_id.clone(),
                                rev_no: 1,
                                source_sha256: source_sha256.clone(),
                                source_format: source_format.clone(),
                                source_vol_seq: src_slice.vol_seq,
                                source_offset: src_slice.offset,
                                source_stored_len: src_slice.stored_len,
                                source_raw_len: Some(total_bytes),
                                status: "ready".to_string(),
                                created_at_ms: now_ms,
                            };
                            let committed_rev_no = if existing_doc_meta.is_some() {
                                repo.insert_revision_bundle_v3(
                                    &doc_id,
                                    &rev_input,
                                    &layout_inputs,
                                    &[],
                                    &expected_rasters,
                                    &raster_assets,
                                    &raster_refs,
                                )
                                .map_err(|e| {
                                    ApiError::internal(format!("failed persisting revision: {e}"))
                                })?
                                .ok_or_else(|| {
                                    ApiError::not_found(format!("drawing '{doc_id}' not found"))
                                })?
                            } else {
                                let doc_input = NewDocumentInput {
                                    doc_id: doc_id.clone(),
                                    title: doc_title.clone(),
                                    created_at_ms: now_ms,
                                };
                                repo.insert_document_bundle_v3(
                                    &doc_input,
                                    &rev_input,
                                    &layout_inputs,
                                    &[],
                                    &expected_rasters,
                                    &raster_assets,
                                    &raster_refs,
                                )
                                .map_err(|e| {
                                    ApiError::internal(format!("failed persisting metadata: {e}"))
                                })?;
                                1
                            };

                            let missing_images =
                                compute_missing_images(&expected_rasters, &raster_bindings_u64);
                            let st_hdr = format!(
                                "parse;dur={:.3}, vec;dur={:.3}, pack;dur={:.3}",
                                parse_us as f64 / 1000.0,
                                vec_us as f64 / 1000.0,
                                pack_us as f64 / 1000.0
                            );
                            let thumbnail_url =
                                format_thumbnail_url(&doc_id, existing_thumbnail_hash64);
                            return Ok(UploadCommitResult {
                                server_timing: st_hdr,
                                detail: DrawingDetailDto {
                                    doc_id,
                                    title: doc_title,
                                    rev_id: Some(rev_id),
                                    rev_no: Some(committed_rev_no),
                                    source_sha256: Some(source_sha256),
                                    source_format: Some(source_format),
                                    status: Some("ready".to_string()),
                                    created_at_ms: doc_created_at_ms,
                                    layouts: layout_dtos,
                                    missing_images,
                                    raster_bindings: format_raster_bindings(&raster_bindings_u64),
                                    file_size_bytes: Some(total_bytes),
                                    thumbnail_url,
                                    rollback_token: None,
                                },
                                bg_tiles,
                                bg_search,
                                bg_secondary_layouts,
                            });
                        }
                        ParsedDrawing::Cad(doc) => {
                            let expected_rasters = collect_referenced_rasters(&doc);
                            let mut combined_rasters = normalized_rasters;
                            for er in &doc.embedded_rasters {
                                if let Ok(nr) =
                                    normalize_raster_upload(&er.virtual_name, &er.raw_bytes)
                                {
                                    combined_rasters.push(nr);
                                }
                            }
                            let (matched_rasters, raster_hashes, raster_bindings_u64) =
                                filter_expected_rasters(combined_rasters, &expected_rasters);
                            let opts = VectorizeOptions {
                                progressive_threshold_prims: progressive_threshold,
                                raster_hashes: raster_hashes.clone(),
                            };

                            let total_layouts = doc.layouts.len().max(1);
                            let primary_idx =
                                doc.layouts.iter().position(|l| !l.is_paper).unwrap_or(0);

                            // Vectorize the primary layout synchronously first (validates budgets before vol=1 writes).
                            let vec_t0 = Instant::now();
                            let primary_bundle = converter
                                .vectorize_layout(&doc, primary_idx, &opts)
                                .map_err(|e| match e {
                                    ConvertError::BadInput(msg) => ApiError::bad_request(msg),
                                    ConvertError::Internal(msg) => ApiError::internal(msg),
                                })?;

                            // In M2c default Compact continuity mode, vectorize remaining layouts synchronously too.
                            let mut sync_secondary: HashMap<usize, ConvertedLayoutBundle> =
                                HashMap::new();
                            if !async_progressive_enabled {
                                for idx in 0..total_layouts {
                                    if idx == primary_idx {
                                        continue;
                                    }
                                    let b = converter.vectorize_layout(&doc, idx, &opts).map_err(
                                        |e| match e {
                                            ConvertError::BadInput(msg) => {
                                                ApiError::bad_request(msg)
                                            }
                                            ConvertError::Internal(msg) => ApiError::internal(msg),
                                        },
                                    )?;
                                    sync_secondary.insert(idx, b);
                                }
                            }

                            vec_us =
                                u64::try_from(vec_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                            telemetry.upload_vectorize_us.record_us(vec_us);
                            let pack_t0 = Instant::now();
                            // Persist source slice + companion rasters now that parsing & vectorization succeeded.
                            let src_slice = pack
                                .append_file_raw(VolumeKind::Source, src_path)
                                .map_err(|e| {
                                    ApiError::internal(format!(
                                        "failed persisting source pack: {e}"
                                    ))
                                })?;
                            let PersistedRasters {
                                assets: raster_assets,
                                refs: raster_refs,
                            } = persist_rasters_dedup(&pack, &repo, &matched_rasters)?;

                            let mut primary_bundle_opt = Some(primary_bundle);
                            for idx in 0..total_layouts {
                                let layout_id = Uuid::new_v4().to_string();
                                if idx == primary_idx {
                                    let lay = primary_bundle_opt.take().ok_or_else(|| {
                                        ApiError::internal("missing primary layout bundle")
                                    })?;
                                    let xcf_slice = pack
                                        .append_zstd(
                                            VolumeKind::Xcf2d,
                                            &lay.primary_xcf_raw_bytes,
                                            3,
                                        )
                                        .map_err(|e| {
                                            ApiError::internal(format!(
                                                "failed persisting XCF pack: {e}"
                                            ))
                                        })?;
                                    let base_etag = format!("{:016x}", xcf_slice.checksum_xxh3);
                                    let tile_count =
                                        u32::try_from(lay.tiles.len()).unwrap_or(u32::MAX);

                                    let (s_vol, s_off, s_slen, s_rlen, s_etag) =
                                        if async_progressive_enabled && !lay.tiles.is_empty() {
                                            // Defer search.xcf + K tile Zstd pack writes to background scheduler.
                                            if let Some(sb) = lay.search_xcf_raw_bytes {
                                                bg_search = Some(PendingBgSearch {
                                                    layout_id: layout_id.clone(),
                                                    expected_generation: 1,
                                                    search_bytes: sb,
                                                });
                                            }
                                            for tile in lay.tiles {
                                                tile_inputs.push(NewLayoutTileInput {
                                                    layout_id: layout_id.clone(),
                                                    tile_id: tile.tile_id,
                                                    rev_id: rev_id.clone(),
                                                    hilbert_code: tile.hilbert_code,
                                                    bbox_rte: tile.bbox_rte,
                                                    xcf_vol_seq: 0,
                                                    xcf_offset: 0,
                                                    xcf_stored_len: 0,
                                                    xcf_raw_len: 0,
                                                    etag_xxh3: tile.etag_xxh3,
                                                    prim_count: tile.prim_count,
                                                    state: "building".to_string(),
                                                });
                                                bg_tiles.push(PendingBgTile {
                                                    layout_id: layout_id.clone(),
                                                    expected_generation: 1,
                                                    tile,
                                                });
                                            }
                                            (0, 0, 0, 0, String::new())
                                        } else {
                                            // Compact layout: persist search.xcf synchronously alongside primary frame.
                                            if let Some(sb) = lay.search_xcf_raw_bytes {
                                                let ss = pack
                                                    .append_zstd(VolumeKind::Xcf2d, &sb, 3)
                                                    .map_err(|e| {
                                                        ApiError::internal(format!(
                                                        "failed persisting search.xcf pack: {e}"
                                                    ))
                                                    })?;
                                                (
                                                    ss.vol_seq,
                                                    ss.offset,
                                                    ss.stored_len,
                                                    ss.raw_len,
                                                    format!("{:016x}", ss.checksum_xxh3),
                                                )
                                            } else {
                                                (0, 0, 0, 0, String::new())
                                            }
                                        };

                                    layout_inputs.push(NewLayoutV3Input {
                                        layout_id: layout_id.clone(),
                                        rev_id: rev_id.clone(),
                                        layout_index: idx as i64,
                                        name: lay.name.clone(),
                                        is_paper: lay.is_paper,
                                        xcf_vol_seq: xcf_slice.vol_seq,
                                        xcf_offset: xcf_slice.offset,
                                        xcf_stored_len: xcf_slice.stored_len,
                                        xcf_raw_len: xcf_slice.raw_len,
                                        etag: base_etag.clone(),
                                        prim_count: lay.prim_count,
                                        xcf_mode: lay.primary_mode,
                                        tile_count,
                                        conversion_state: "ready".to_string(),
                                        layout_generation: 1,
                                        search_vol_seq: s_vol,
                                        search_offset: s_off,
                                        search_stored_len: s_slen,
                                        search_raw_len: s_rlen,
                                        search_etag: s_etag,
                                        encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                    });
                                    layout_dtos.push(LayoutDto {
                                        xcf_url: format!(
                                            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"
                                        ),
                                        tiles_url: format!(
                                            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles"
                                        ),
                                        search_url: format!(
                                        "/api/v1/drawings/{doc_id}/layouts/{layout_id}/search.xcf"
                                    ),
                                        layout_id,
                                        layout_index: idx as i64,
                                        name: lay.name,
                                        is_paper: lay.is_paper,
                                        prim_count: lay.prim_count,
                                        xcf_raw_len: xcf_slice.raw_len,
                                        xcf_stored_len: xcf_slice.stored_len,
                                        etag: base_etag,
                                        xcf_mode: lay.primary_mode,
                                        tile_count,
                                        conversion_state: "ready".to_string(),
                                        layout_generation: 1,
                                        encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                    });
                                } else if let Some(lay) = sync_secondary.remove(&idx) {
                                    let xcf_slice = pack
                                        .append_zstd(
                                            VolumeKind::Xcf2d,
                                            &lay.primary_xcf_raw_bytes,
                                            3,
                                        )
                                        .map_err(|e| {
                                            ApiError::internal(format!(
                                                "failed persisting XCF pack: {e}"
                                            ))
                                        })?;
                                    let base_etag = format!("{:016x}", xcf_slice.checksum_xxh3);
                                    let (s_vol, s_off, s_slen, s_rlen, s_etag) =
                                        if let Some(sb) = lay.search_xcf_raw_bytes {
                                            let ss = pack
                                                .append_zstd(VolumeKind::Xcf2d, &sb, 3)
                                                .map_err(|e| {
                                                    ApiError::internal(format!(
                                                        "failed persisting search.xcf pack: {e}"
                                                    ))
                                                })?;
                                            (
                                                ss.vol_seq,
                                                ss.offset,
                                                ss.stored_len,
                                                ss.raw_len,
                                                format!("{:016x}", ss.checksum_xxh3),
                                            )
                                        } else {
                                            (0, 0, 0, 0, String::new())
                                        };
                                    layout_inputs.push(NewLayoutV3Input {
                                        layout_id: layout_id.clone(),
                                        rev_id: rev_id.clone(),
                                        layout_index: idx as i64,
                                        name: lay.name.clone(),
                                        is_paper: lay.is_paper,
                                        xcf_vol_seq: xcf_slice.vol_seq,
                                        xcf_offset: xcf_slice.offset,
                                        xcf_stored_len: xcf_slice.stored_len,
                                        xcf_raw_len: xcf_slice.raw_len,
                                        etag: base_etag.clone(),
                                        prim_count: lay.prim_count,
                                        xcf_mode: lay.primary_mode,
                                        tile_count: 0,
                                        conversion_state: "ready".to_string(),
                                        layout_generation: 1,
                                        search_vol_seq: s_vol,
                                        search_offset: s_off,
                                        search_stored_len: s_slen,
                                        search_raw_len: s_rlen,
                                        search_etag: s_etag,
                                        encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                    });
                                    layout_dtos.push(LayoutDto {
                                        xcf_url: format!(
                                            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"
                                        ),
                                        tiles_url: format!(
                                            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles"
                                        ),
                                        search_url: format!(
                                        "/api/v1/drawings/{doc_id}/layouts/{layout_id}/search.xcf"
                                    ),
                                        layout_id,
                                        layout_index: idx as i64,
                                        name: lay.name,
                                        is_paper: lay.is_paper,
                                        prim_count: lay.prim_count,
                                        xcf_raw_len: xcf_slice.raw_len,
                                        xcf_stored_len: xcf_slice.stored_len,
                                        etag: base_etag,
                                        xcf_mode: lay.primary_mode,
                                        tile_count: 0,
                                        conversion_state: "ready".to_string(),
                                        layout_generation: 1,
                                        encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                    });
                                } else {
                                    // Async secondary layout: commit placeholder `building` row (0 offsets, empty etag)
                                    // and defer vectorization to background scheduler.
                                    let meta = &doc.layouts[idx];
                                    layout_inputs.push(NewLayoutV3Input {
                                        layout_id: layout_id.clone(),
                                        rev_id: rev_id.clone(),
                                        layout_index: idx as i64,
                                        name: meta.name.clone(),
                                        is_paper: meta.is_paper,
                                        xcf_vol_seq: 0,
                                        xcf_offset: 0,
                                        xcf_stored_len: 0,
                                        xcf_raw_len: 0,
                                        etag: String::new(),
                                        prim_count: 0,
                                        xcf_mode: XcfMode::Compact as u8,
                                        tile_count: 0,
                                        conversion_state: "building".to_string(),
                                        layout_generation: 1,
                                        search_vol_seq: 0,
                                        search_offset: 0,
                                        search_stored_len: 0,
                                        search_raw_len: 0,
                                        search_etag: String::new(),
                                        encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                    });
                                    layout_dtos.push(LayoutDto {
                                        xcf_url: format!(
                                            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf"
                                        ),
                                        tiles_url: format!(
                                            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles"
                                        ),
                                        search_url: format!(
                                        "/api/v1/drawings/{doc_id}/layouts/{layout_id}/search.xcf"
                                    ),
                                        layout_id: layout_id.clone(),
                                        layout_index: idx as i64,
                                        name: meta.name.clone(),
                                        is_paper: meta.is_paper,
                                        prim_count: 0,
                                        xcf_raw_len: 0,
                                        xcf_stored_len: 0,
                                        etag: String::new(),
                                        xcf_mode: XcfMode::Compact as u8,
                                        tile_count: 0,
                                        conversion_state: "building".to_string(),
                                        layout_generation: 1,
                                        encoder_version: CURRENT_XCF_ENCODER_VERSION,
                                    });
                                    bg_secondary_layouts.push(PendingSecondaryLayout {
                                        rev_id: rev_id.clone(),
                                        layout_id,
                                        layout_index: idx as i64,
                                        doc: Arc::clone(&doc),
                                        raster_hashes: raster_hashes.clone(),
                                    });
                                }
                            }

                            pack_us =
                                u64::try_from(pack_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                            telemetry.upload_pack_us.record_us(pack_us);
                            let rev_input = NewRevisionInput {
                                rev_id: rev_id.clone(),
                                doc_id: doc_id.clone(),
                                rev_no: 1,
                                source_sha256: source_sha256.clone(),
                                source_format: doc.source_format.clone(),
                                source_vol_seq: src_slice.vol_seq,
                                source_offset: src_slice.offset,
                                source_stored_len: src_slice.stored_len,
                                source_raw_len: Some(total_bytes),
                                status: "ready".to_string(),
                                created_at_ms: now_ms,
                            };

                            let committed_rev_no = if existing_doc_meta.is_some() {
                                repo.insert_revision_bundle_v3(
                                    &doc_id,
                                    &rev_input,
                                    &layout_inputs,
                                    &tile_inputs,
                                    &expected_rasters,
                                    &raster_assets,
                                    &raster_refs,
                                )
                                .map_err(|e| {
                                    ApiError::internal(format!("failed persisting revision: {e}"))
                                })?
                                .ok_or_else(|| {
                                    ApiError::not_found(format!("drawing '{doc_id}' not found"))
                                })?
                            } else {
                                let doc_input = NewDocumentInput {
                                    doc_id: doc_id.clone(),
                                    title: doc_title.clone(),
                                    created_at_ms: now_ms,
                                };
                                repo.insert_document_bundle_v3(
                                    &doc_input,
                                    &rev_input,
                                    &layout_inputs,
                                    &tile_inputs,
                                    &expected_rasters,
                                    &raster_assets,
                                    &raster_refs,
                                )
                                .map_err(|e| {
                                    ApiError::internal(format!("failed persisting metadata: {e}"))
                                })?;
                                1
                            };

                            (
                                doc.source_format.clone(),
                                expected_rasters,
                                raster_bindings_u64,
                                committed_rev_no,
                            )
                        }
                    };

                let missing_images =
                    compute_missing_images(&expected_rasters, &raster_bindings_u64);
                let thumbnail_url = format_thumbnail_url(&doc_id, existing_thumbnail_hash64);
                let detail = DrawingDetailDto {
                    doc_id,
                    title: doc_title,
                    rev_id: Some(rev_id),
                    rev_no: Some(committed_rev_no),
                    source_sha256: Some(source_sha256),
                    source_format: Some(source_format),
                    status: Some("ready".to_string()),
                    created_at_ms: doc_created_at_ms,
                    layouts: layout_dtos,
                    missing_images,
                    raster_bindings: format_raster_bindings(&raster_bindings_u64),
                    file_size_bytes: Some(total_bytes),
                    thumbnail_url,
                    rollback_token: None,
                };

                let st_hdr = format!(
                    "parse;dur={:.3}, vec;dur={:.3}, pack;dur={:.3}",
                    parse_us as f64 / 1000.0,
                    vec_us as f64 / 1000.0,
                    pack_us as f64 / 1000.0
                );
                Ok(UploadCommitResult {
                    detail,
                    bg_tiles,
                    bg_search,
                    bg_secondary_layouts,
                    server_timing: st_hdr,
                })
            })
            .await
            .map_err(|e| {
                ApiError::internal(format!("conversion worker panicked or cancelled: {e}"))
            })??;

        // Register & spawn all background tasks BEFORE returning 201 Created so immediate GETs can boost them.
        spawn_upload_background_tasks(
            &state_for_commit,
            commit_result.bg_search,
            commit_result.bg_tiles,
            commit_result.bg_secondary_layouts,
        );

        if existing_doc_id.is_some() {
            state_for_commit.collab.broadcast_doc_event(
                &commit_result.detail.doc_id,
                &serde_json::json!({
                    "type": "revision.uploaded",
                    "docId": commit_result.detail.doc_id,
                    "revId": commit_result.detail.rev_id,
                    "revNo": commit_result.detail.rev_no,
                }),
            );
        }

        let mut final_detail = commit_result.detail;
        final_detail.rollback_token = final_detail.rev_id.as_deref().and_then(|rev_id| {
            state_for_commit.auth_mode.issue_upload_rollback_token(
                &identity.sub,
                &final_detail.doc_id,
                rev_id,
                existing_doc_id.is_none(),
            )
        });

        Ok::<(DrawingDetailDto, String), ApiError>((final_detail, commit_result.server_timing))
    })
    .await
    .map_err(|e| ApiError::internal(format!("upload commit supervisor failed: {e}")))??;

    let mut resp = (StatusCode::CREATED, Json(detail.0)).into_response();
    if let Ok(hv) = HeaderValue::from_str(&detail.1) {
        resp.headers_mut().insert("server-timing", hv);
    }
    Ok(resp)
}

fn spawn_upload_background_tasks(
    state: &AppState,
    bg_search: Option<PendingBgSearch>,
    bg_tiles: Vec<PendingBgTile>,
    bg_secondary_layouts: Vec<PendingSecondaryLayout>,
) {
    if let Some(search_job) = bg_search {
        let token = state
            .scheduler
            .register_task(vec![TaskKey::Search(search_job.layout_id.clone())]);
        let st = state.clone();
        tokio::spawn(async move {
            run_bg_search_write(st, search_job, token).await;
        });
    }

    let mut current_batch: Vec<PendingBgTile> = Vec::new();
    for tile_job in bg_tiles {
        let same_group = current_batch.first().is_none_or(|first| {
            first.layout_id == tile_job.layout_id
                && first.expected_generation == tile_job.expected_generation
                && current_batch.len() < BG_TILE_WRITE_BATCH_SIZE
        });
        if !same_group {
            let batch = std::mem::take(&mut current_batch);
            spawn_single_tile_batch(state, batch);
        }
        current_batch.push(tile_job);
    }
    if !current_batch.is_empty() {
        spawn_single_tile_batch(state, current_batch);
    }

    for sec_job in bg_secondary_layouts {
        let token = state.scheduler.register_task(vec![
            TaskKey::Layout(sec_job.layout_id.clone()),
            TaskKey::Search(sec_job.layout_id.clone()),
        ]);
        let st = state.clone();
        tokio::spawn(async move {
            run_bg_secondary_layout(st, sec_job, token).await;
        });
    }
}

async fn run_bg_search_write(state: AppState, job: PendingBgSearch, token: TaskToken) {
    let expected_gen = job.expected_generation;
    let Ok(_permit) = state.scheduler.acquire_for_task(&token).await else {
        let _ = state
            .repo
            .mark_layout_search_failed_for_gen(&job.layout_id, expected_gen);
        token.finish();
        return;
    };
    let pack = Arc::clone(&state.pack);
    let repo = Arc::clone(&state.repo);
    let layout_id = job.layout_id.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<bool, StorageError> {
        let slice = pack.append_zstd(VolumeKind::Xcf2d, &job.search_bytes, 3)?;
        let etag = format!("{:016x}", slice.checksum_xxh3);
        repo.mark_layout_search_ready_for_gen(
            &job.layout_id,
            expected_gen,
            slice.vol_seq,
            slice.offset,
            slice.stored_len,
            slice.raw_len,
            &etag,
        )
    })
    .await;
    match res {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            state
                .telemetry
                .record_bg_error("bg_search_write", &layout_id, &err.to_string());
            let _ = state
                .repo
                .mark_layout_search_failed_for_gen(&layout_id, expected_gen);
        }
        Err(join_err) => {
            state.telemetry.record_bg_error(
                "bg_search_write_join",
                &layout_id,
                &join_err.to_string(),
            );
            let _ = state
                .repo
                .mark_layout_search_failed_for_gen(&layout_id, expected_gen);
        }
    }
    token.finish();
}

struct BatchRegistryGuard {
    registry: InFlightTileBatchMap,
    layout_id: String,
    batch: Arc<InFlightTileBatch>,
}

impl Drop for BatchRegistryGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.registry.lock() {
            if let Some(list) = map.get_mut(&self.layout_id) {
                list.retain(|item| !Arc::ptr_eq(item, &self.batch));
                if list.is_empty() {
                    map.remove(&self.layout_id);
                }
            }
        }
    }
}

fn spawn_single_tile_batch(state: &AppState, jobs: Vec<PendingBgTile>) {
    let Some(first) = jobs.first() else {
        return;
    };
    let layout_id = first.layout_id.clone();
    let expected_generation = first.expected_generation;
    let keys: Vec<TaskKey> = jobs
        .iter()
        .map(|j| TaskKey::Tile(j.layout_id.clone(), j.tile.tile_id))
        .collect();
    let (group_token, sub_tokens) = state.scheduler.register_task_batch(keys);
    let pending_jobs: VecDeque<(PendingBgTile, SubTaskToken)> =
        jobs.into_iter().zip(sub_tokens).collect();

    let batch = Arc::new(InFlightTileBatch {
        layout_id: layout_id.clone(),
        expected_generation,
        stall_flush_delay: state.tile_stall_flush_delay,
        inner: std::sync::Mutex::new(TileBatchInner {
            pending_jobs,
            ready_unflushed: Vec::new(),
            failed_unflushed: Vec::new(),
            in_flight_append: None,
            worker_active: false,
            last_step_at: Instant::now(),
            commit_in_progress: false,
        }),
        commit_mutex: std::sync::Mutex::new(()),
        progress_notify: tokio::sync::Notify::new(),
    });

    if let Ok(mut map) = state.in_flight_tile_batches.lock() {
        map.entry(layout_id.clone())
            .or_default()
            .push(Arc::clone(&batch));
    }

    let reg_guard = BatchRegistryGuard {
        registry: Arc::clone(&state.in_flight_tile_batches),
        layout_id,
        batch: Arc::clone(&batch),
    };
    let st = state.clone();
    tokio::spawn(async move {
        run_bg_tile_batch_write(st, batch, group_token, reg_guard).await;
    });
}

/// Flushes staged ready and failed tile updates to SQLite.
///
/// Busy writers leave staged Pack locators available for retry.
/// If a terminal SQLite write fails, the affected tiles and their `SubTaskToken`s are
/// retained in `inner.failed_unflushed` rather than finished, keeping them retryable
/// on subsequent flushes while the server is running.
fn flush_tile_batch_blocking(
    repo: &StorageRepo,
    telemetry: &ServerTelemetry,
    batch: &InFlightTileBatch,
) {
    let Ok(_commit_guard) = batch.commit_mutex.lock() else {
        return;
    };
    let (ready_items, mut failed_items) = {
        let Ok(mut inner) = batch.inner.lock() else {
            return;
        };
        if inner.ready_unflushed.is_empty() && inner.failed_unflushed.is_empty() {
            return;
        }
        inner.commit_in_progress = true;
        (
            std::mem::take(&mut inner.ready_unflushed),
            std::mem::take(&mut inner.failed_unflushed),
        )
    };

    let mut retry_ready = Vec::new();
    let mut retry_failed = Vec::new();

    if !ready_items.is_empty() {
        let updates: Vec<TileReadySliceInput> = ready_items.iter().map(|item| item.slice).collect();
        match repo.mark_tiles_ready_batch_for_gen(
            &batch.layout_id,
            batch.expected_generation,
            &updates,
        ) {
            Ok(_) => {
                for item in ready_items {
                    item.token.finish();
                }
            }
            Err(err) if err.is_sqlite_busy() => {
                // The Pack slices are durable. Retry their original locators after the writer releases.
                retry_ready = ready_items;
            }
            Err(err) => {
                let target = format!("{}:tiles_batch", batch.layout_id);
                telemetry.record_bg_error("bg_tile_write", &target, &err.to_string());
                // Move into `failed_items` so the terminal `'failed'` write runs below and
                // retains tokens for retry if that write also fails.
                for item in ready_items {
                    failed_items.push(FailedTilePendingCommit {
                        tile_id: item.slice.tile_id,
                        token: item.token,
                    });
                }
            }
        }
    }

    if !failed_items.is_empty() {
        let fail_ids: Vec<u16> = failed_items.iter().map(|f| f.tile_id).collect();
        match repo.mark_tiles_failed_batch_for_gen(
            &batch.layout_id,
            batch.expected_generation,
            &fail_ids,
        ) {
            Ok(_) => {
                for item in failed_items {
                    item.token.finish();
                }
            }
            Err(err) => {
                let target = format!("{}:tiles_failed_batch", batch.layout_id);
                if !err.is_sqlite_busy() {
                    telemetry.record_bg_error("bg_tile_write_failed", &target, &err.to_string());
                }
                retry_failed = failed_items;
            }
        }
    }

    if let Ok(mut inner) = batch.inner.lock() {
        inner.ready_unflushed.extend(retry_ready);
        inner.failed_unflushed.extend(retry_failed);
        inner.commit_in_progress = false;
        inner.last_step_at = Instant::now();
    }
    batch.progress_notify.notify_waiters();
}

/// Captures any active in-flight tile append alongside unprocessed queued tiles into
/// `failed_unflushed`, preserving already-appended `ready_unflushed` slices so both buffers
/// flush with the generation guard.
fn fail_remaining_tile_batch_blocking(
    repo: &StorageRepo,
    telemetry: &ServerTelemetry,
    batch: &InFlightTileBatch,
) {
    {
        let Ok(mut inner) = batch.inner.lock() else {
            return;
        };
        inner.worker_active = false;
        if let Some(active) = inner.in_flight_append.take() {
            inner.failed_unflushed.push(FailedTilePendingCommit {
                tile_id: active.tile_id,
                token: active.token,
            });
        }
        for (job, tok) in std::mem::take(&mut inner.pending_jobs) {
            inner.failed_unflushed.push(FailedTilePendingCommit {
                tile_id: job.tile.tile_id,
                token: tok,
            });
        }
        inner.last_step_at = Instant::now();
    }
    flush_tile_batch_blocking(repo, telemetry, batch)
}

fn pop_next_tile_job(batch: &InFlightTileBatch, only_boosted: bool) -> Option<PendingBgTile> {
    let mut inner = batch.inner.lock().ok()?;
    let next = if let Some(idx) = inner
        .pending_jobs
        .iter()
        .position(|(_, tok)| tok.is_boosted())
    {
        inner.pending_jobs.remove(idx)
    } else if only_boosted {
        None
    } else {
        inner.pending_jobs.pop_front()
    };
    let now = Instant::now();
    inner.last_step_at = now;
    if let Some((job, token)) = next {
        inner.worker_active = true;
        inner.in_flight_append = Some(InFlightTileAppend {
            tile_id: job.tile.tile_id,
            started_at: now,
            token,
        });
        Some(job)
    } else {
        inner.in_flight_append = None;
        inner.worker_active = false;
        None
    }
}

fn batch_stall_wait_budget(batch: &InFlightTileBatch) -> Option<Duration> {
    let inner = batch.inner.lock().ok()?;
    let has_unflushed = !inner.ready_unflushed.is_empty() || !inner.failed_unflushed.is_empty();
    if !has_unflushed {
        return None;
    }
    if let Some(ref active) = inner.in_flight_append {
        return Some(
            batch
                .stall_flush_delay
                .saturating_sub(active.started_at.max(inner.last_step_at).elapsed()),
        );
    }
    if inner.worker_active || !inner.pending_jobs.is_empty() {
        // Inter-append gap or permit handoff while jobs remain: measure against stall threshold
        // rather than treating `in_flight_append == None` as end-of-batch.
        return Some(
            batch
                .stall_flush_delay
                .saturating_sub(inner.last_step_at.elapsed()),
        );
    }
    Some(Duration::ZERO)
}

async fn flush_batch_if_tile_already_appended(
    state: &AppState,
    layout_id: &str,
    tile_id: u16,
    wait_budget: Duration,
) -> bool {
    let batches: Vec<Arc<InFlightTileBatch>> = state
        .in_flight_tile_batches
        .lock()
        .ok()
        .and_then(|map| map.get(layout_id).cloned())
        .unwrap_or_default();

    for batch in batches {
        let already_appended = batch.inner.lock().is_ok_and(|inner| {
            inner
                .ready_unflushed
                .iter()
                .any(|r| r.slice.tile_id == tile_id)
                || inner.failed_unflushed.iter().any(|f| f.tile_id == tile_id)
        });
        if already_appended {
            let repo = Arc::clone(&state.repo);
            let telemetry = Arc::clone(&state.telemetry);
            let mut flush_fut = tokio::task::spawn_blocking(move || {
                flush_tile_batch_blocking(&repo, &telemetry, &batch);
            });
            let _ = tokio::time::timeout(wait_budget, &mut flush_fut).await;
            return true;
        }
    }
    false
}

async fn run_bg_tile_batch_write(
    state: AppState,
    batch: Arc<InFlightTileBatch>,
    group_token: TaskToken,
    _reg_guard: BatchRegistryGuard,
) {
    loop {
        let remaining_keys: Vec<TaskKey> = {
            let Ok(inner) = batch.inner.lock() else {
                break;
            };
            if inner.pending_jobs.is_empty() {
                break;
            }
            inner
                .pending_jobs
                .iter()
                .map(|(j, _)| TaskKey::Tile(j.layout_id.clone(), j.tile.tile_id))
                .collect()
        };
        state
            .scheduler
            .sync_batch_boost_state(&group_token, &remaining_keys);

        let Ok(permit) = state.scheduler.acquire_for_task(&group_token).await else {
            fail_remaining_tile_batch_blocking(&state.repo, &state.telemetry, &batch);
            break;
        };
        let only_boosted = permit.is_using_reserved_interactive_slot();

        let pack = Arc::clone(&state.pack);
        let repo = Arc::clone(&state.repo);
        let telemetry = Arc::clone(&state.telemetry);
        let batch_bg = Arc::clone(&batch);

        let blocking_handle = tokio::task::spawn_blocking(move || {
            while let Some(job) = pop_next_tile_job(&batch_bg, only_boosted) {
                let tid = job.tile.tile_id;
                let append_res = pack.append_zstd(VolumeKind::Xcf2d, &job.tile.xcf_raw_bytes, 3);

                let should_flush_immediately = {
                    let Ok(mut inner) = batch_bg.inner.lock() else {
                        break;
                    };
                    let Some(active) = inner.in_flight_append.take() else {
                        break;
                    };
                    inner.last_step_at = Instant::now();
                    match append_res {
                        Ok(slice) => {
                            inner.ready_unflushed.push(ReadyTilePendingCommit {
                                slice: TileReadySliceInput {
                                    tile_id: tid,
                                    vol_seq: slice.vol_seq,
                                    offset: slice.offset,
                                    stored_len: slice.stored_len,
                                    raw_len: slice.raw_len,
                                    etag_xxh3: job.tile.etag_xxh3,
                                },
                                token: active.token,
                            });
                        }
                        Err(err) => {
                            let target = format!("{}:tile_{tid}", batch_bg.layout_id);
                            telemetry.record_bg_error("bg_tile_write", &target, &err.to_string());
                            inner.failed_unflushed.push(FailedTilePendingCommit {
                                tile_id: tid,
                                token: active.token,
                            });
                        }
                    }
                    let batch_finished = inner.pending_jobs.is_empty();
                    if batch_finished {
                        inner.worker_active = false;
                    }
                    only_boosted
                        || batch_finished
                        || inner.ready_unflushed.iter().any(|r| r.token.is_boosted())
                        || inner.failed_unflushed.iter().any(|f| f.token.is_boosted())
                };

                batch_bg.progress_notify.notify_waiters();
                if should_flush_immediately {
                    flush_tile_batch_blocking(&repo, &telemetry, &batch_bg);
                }
            }
            if !only_boosted {
                flush_tile_batch_blocking(&repo, &telemetry, &batch_bg);
            }
        });

        tokio::pin!(blocking_handle);
        loop {
            let notified = batch.progress_notify.notified();
            tokio::pin!(notified);
            // Enable waiter BEFORE checking `batch_stall_wait_budget` so no `notify_waiters()` is lost.
            notified.as_mut().enable();
            let stall_wait = batch_stall_wait_budget(&batch);
            tokio::select! {
                res = &mut blocking_handle => {
                    if let Err(join_err) = res {
                        let target = format!("{}:tiles_batch", batch.layout_id);
                        state
                            .telemetry
                            .record_bg_error("bg_tile_write_join", &target, &join_err.to_string());
                        fail_remaining_tile_batch_blocking(
                            &state.repo,
                            &state.telemetry,
                            &batch,
                        );
                    }
                    break;
                }
                () = async {
                    match stall_wait {
                        Some(d) => tokio::time::sleep(d).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    if batch_stall_wait_budget(&batch) == Some(Duration::ZERO) {
                        let repo_f = Arc::clone(&state.repo);
                        let tel_f = Arc::clone(&state.telemetry);
                        let batch_f = Arc::clone(&batch);
                        let _ = tokio::task::spawn_blocking(move || {
                            flush_tile_batch_blocking(&repo_f, &tel_f, &batch_f);
                        })
                        .await;
                    }
                }
                () = &mut notified, if stall_wait.is_none() => {}
            }
        }

        // Release `permit` immediately at end of segment so a borrowed reserved interactive slot
        // returns to foreground capacity before unboosted siblings re-acquire `bg_sem`.
        drop(permit);
    }

    // Retry loop if any terminal-state SQLite write failed transiently so tiles remain
    // retryable and tokens stay active until rows reach `ready` or `failed`.
    // A concurrent flush can put its items back after a busy write. Keep their retry owner alive.
    let mut retry_delay = Duration::from_millis(50);
    loop {
        let waiter = batch.progress_notify.notified();
        tokio::pin!(waiter);
        waiter.as_mut().enable();
        let (has_unflushed, committing) = batch
            .inner
            .lock()
            .map(|inner| {
                (
                    !inner.ready_unflushed.is_empty() || !inner.failed_unflushed.is_empty(),
                    inner.commit_in_progress,
                )
            })
            .unwrap_or((false, false));
        if !has_unflushed && !committing {
            break;
        }
        if committing {
            let _ = waiter.await;
            continue;
        }
        tokio::time::sleep(retry_delay).await;
        retry_delay = (retry_delay * 2).min(Duration::from_millis(500));
        let repo_r = Arc::clone(&state.repo);
        let tel_r = Arc::clone(&state.telemetry);
        let batch_r = Arc::clone(&batch);
        let _ = tokio::task::spawn_blocking(move || {
            flush_tile_batch_blocking(&repo_r, &tel_r, &batch_r)
        })
        .await;
    }

    group_token.finish();
}

async fn run_bg_secondary_layout(state: AppState, job: PendingSecondaryLayout, token: TaskToken) {
    let Ok(_permit) = state.scheduler.acquire_for_task(&token).await else {
        let _ = state.repo.mark_layout_failed(&job.layout_id);
        token.finish();
        return;
    };
    let layout_id = job.layout_id.clone();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let opts = VectorizeOptions {
            progressive_threshold_prims: st.progressive_threshold_prims,
            raster_hashes: job.raster_hashes,
        };
        let idx = usize::try_from(job.layout_index).unwrap_or(0);
        let bundle = st
            .converter
            .vectorize_layout(&job.doc, idx, &opts)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        persist_and_replace_layout_blocking(
            &st.pack,
            &st.repo,
            &job.rev_id,
            &job.layout_id,
            job.layout_index,
            bundle,
            false,
        )?;
        Ok(())
    })
    .await;
    match res {
        Ok(Ok(())) => {}
        Ok(Err(_err)) => {
            state.telemetry.record_bg_error(
                "bg_secondary_layout",
                &layout_id,
                "secondary layout vectorization or persistence failed",
            );
            let _ = state.repo.mark_layout_failed(&layout_id);
        }
        Err(join_err) => {
            state.telemetry.record_bg_error(
                "bg_secondary_layout_join",
                &layout_id,
                &join_err.to_string(),
            );
            let _ = state.repo.mark_layout_failed(&layout_id);
        }
    }
    token.finish();
}

async fn upload_companion_images_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(rev_q): Query<OptionalRevQuery>,
    mut multipart: Multipart,
) -> Result<Json<DrawingDetailDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_upload_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo_check = Arc::clone(&state.repo);
    let doc_id_check = doc_id.clone();
    let requested_rev = rev_q.rev_id.clone();
    let existing = tokio::task::spawn_blocking(move || match requested_rev {
        Some(ref rid) => repo_check.get_document_revision_detail(&doc_id_check, rid),
        None => repo_check.get_document_detail(&doc_id_check),
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed loading drawing: {e}")))?;

    let Some(existing_detail) = existing else {
        return Err(ApiError::not_found(format!("drawing '{doc_id}' not found")));
    };
    let Some(rev) = existing_detail.revision else {
        return Err(ApiError::not_found(format!(
            "drawing '{doc_id}' has no revision"
        )));
    };

    let mut raw_images: Vec<(String, Vec<u8>)> = Vec::new();
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| map_multipart_error(e, "malformed multipart payload"))?
    {
        let field_name = field.name().unwrap_or("");
        if !matches!(
            field_name,
            "image" | "images" | "raster" | "rasters" | "file" | "files"
        ) {
            continue;
        }
        if raw_images.len() >= MAX_COMPANION_IMAGES {
            return Err(ApiError::bad_request(format!(
                "at most {MAX_COMPANION_IMAGES} companion raster images are allowed per upload"
            )));
        }
        let filename = field
            .file_name()
            .map(ToOwned::to_owned)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| ApiError::bad_request("companion image must include a filename"))?;
        let raw = read_companion_image_field(&mut field, &filename).await?;
        raw_images.push((filename, raw));
    }

    if raw_images.is_empty() {
        return Err(ApiError::bad_request(
            "multipart request must include at least one companion image",
        ));
    }

    let permit = state
        .scheduler
        .acquire_foreground()
        .await
        .map_err(ApiError::internal)?;

    let pack = Arc::clone(&state.pack);
    let repo = Arc::clone(&state.repo);
    let rev_id = rev.rev_id;
    let doc_id_c = doc_id.clone();

    let updated = tokio::task::spawn_blocking(move || -> Result<DrawingDetailDto, ApiError> {
        let _permit = permit;
        let mut normalized = Vec::with_capacity(raw_images.len());
        for (name, bytes) in &raw_images {
            normalized.push(normalize_raster_upload(name, bytes)?);
        }

        let expected_rasters = repo
            .get_expected_rasters_for_revision(&rev_id)
            .map_err(|e| ApiError::internal(format!("failed loading expected rasters: {e}")))?;
        let (matched_rasters, _, _) = filter_expected_rasters(normalized, &expected_rasters);

        // Persist matched rasters into vol=4 + upsert metadata ONLY — never rewrite any immutable XCF slice!
        let PersistedRasters { assets, refs } =
            persist_rasters_dedup(&pack, &repo, &matched_rasters)?;
        if !refs.is_empty() {
            repo.upsert_raster_assets_and_refs(&rev_id, &assets, &refs)
                .map_err(|e| ApiError::internal(format!("failed binding companion images: {e}")))?;
        }

        load_drawing_revision_detail_dto(&repo, &doc_id_c, &rev_id)
            .map_err(|e| ApiError::internal(format!("failed reloading drawing detail: {e}")))?
            .ok_or_else(|| ApiError::not_found(format!("drawing '{doc_id_c}' not found")))
    })
    .await
    .map_err(|e| ApiError::internal(format!("raster worker task failed: {e}")))??;

    Ok(Json(updated))
}

async fn get_drawing_image_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, asset_hash)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let Ok(asset_hash64) = u64::from_str_radix(asset_hash.trim(), 16) else {
        return Err(ApiError::not_found("raster image not found"));
    };

    let repo = Arc::clone(&state.repo);
    let doc_id_c = doc_id.clone();
    let asset = tokio::task::spawn_blocking(move || {
        repo.get_raster_asset_for_document(&doc_id_c, asset_hash64)
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed querying raster asset: {e}")))?;

    let Some(asset) = asset else {
        return Err(ApiError::not_found(format!(
            "raster asset '{asset_hash}' not found for drawing '{doc_id}'"
        )));
    };

    let strong_etag = format!("\"{:016x}\"", asset.asset_hash64);
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    if if_none_match_matches(if_none_match, &strong_etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let h = resp.headers_mut();
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=31536000, immutable"),
        );
        h.insert(header::VARY, HeaderValue::from_static("Authorization"));
        if let Ok(etag_val) = HeaderValue::from_str(&strong_etag) {
            h.insert(header::ETAG, etag_val);
        }
        return Ok(resp);
    }

    let pack = Arc::clone(&state.pack);
    let vol_seq = asset.vol_seq;
    let offset = asset.offset;
    let payload = tokio::task::spawn_blocking(move || {
        pack.read_slice_decoded(VolumeKind::RASTER, vol_seq, offset)
            .map_err(|e| ApiError::internal(format!("failed reading raster pack slice: {e}")))
    })
    .await
    .map_err(|e| ApiError::internal(format!("raster pack reader failed: {e}")))??;

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, asset.mime_type)
        .header(
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        )
        .header(header::VARY, "Authorization")
        .header(header::ETAG, &strong_etag)
        .body(Body::from(payload))
        .map_err(|e| ApiError::internal(format!("failed constructing image HTTP response: {e}")))
}

async fn list_drawings_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
) -> Result<Json<Vec<DrawingSummaryDto>>, ApiError> {
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_scope = identity.doc_scope;
    let items =
        tokio::task::spawn_blocking(move || repo.list_documents_scoped(doc_scope.as_deref()))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed listing documents: {e}")))?;

    let dtos = items
        .into_iter()
        .map(|d| {
            let thumbnail_url = format_thumbnail_url(&d.doc_id, d.thumbnail_hash64);
            DrawingSummaryDto {
                doc_id: d.doc_id,
                title: d.title,
                latest_rev_id: d.latest_rev_id,
                created_at_ms: d.created_at_ms,
                updated_at_ms: d.updated_at_ms,
                file_size_bytes: d.file_size_bytes,
                thumbnail_url,
            }
        })
        .collect();
    Ok(Json(dtos))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollbackTokenQuery {
    rollback_token: Option<String>,
}

fn extract_rollback_token(headers: &HeaderMap, query: &RollbackTokenQuery) -> Option<String> {
    if let Some(hdr) = headers
        .get("x-xcad-rollback-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(hdr.to_string());
    }
    query
        .rollback_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

async fn delete_drawing_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(query): Query<RollbackTokenQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if identity.doc_scope.is_some() {
        return Err(AuthError::ForbiddenScope.into());
    }
    let rollback_expected_rev_id: Option<String> = if identity.can_delete_drawing() {
        None
    } else if identity.can_upload_drawing() {
        let Some(expected_rev_id) = extract_rollback_token(&headers, &query).and_then(|tok| {
            state
                .auth_mode
                .verify_doc_rollback_token(&tok, &identity.sub, &doc_id)
        }) else {
            return Err(AuthError::ForbiddenCapability.into());
        };
        Some(expected_rev_id)
    } else {
        return Err(AuthError::ForbiddenCapability.into());
    };
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    if let Some(expected_rev_id) = rollback_expected_rev_id {
        let outcome = tokio::task::spawn_blocking(move || {
            repo.rollback_staged_document(&doc_c, &expected_rev_id)
        })
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed rolling back staged drawing: {e}")))?;
        return match outcome {
            RollbackDocumentOutcome::Deleted => Ok(StatusCode::NO_CONTENT.into_response()),
            RollbackDocumentOutcome::NotFound => {
                Err(ApiError::not_found(format!("drawing '{doc_id}' not found")))
            }
            RollbackDocumentOutcome::Conflict => Err(ApiError::conflict(format!(
                "cannot roll back drawing '{doc_id}' because its revisions or annotations have changed"
            ))),
        };
    }
    let deleted = tokio::task::spawn_blocking(move || repo.delete_document(&doc_c))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed deleting drawing: {e}")))?;
    if !deleted {
        return Err(ApiError::not_found(format!("drawing '{doc_id}' not found")));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn put_drawing_thumbnail_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    req: Request,
) -> Result<Json<DrawingThumbnailUploadDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_upload_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }

    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let png_bytes: Vec<u8> =
        if content_type.starts_with("multipart/form-data") {
            let mut mp =
                <axum::extract::Multipart as axum::extract::FromRequest<AppState>>::from_request(
                    req, &state,
                )
                .await
                .map_err(|e| {
                    ApiError::bad_request(format!("invalid multipart thumbnail upload: {e}"))
                })?;
            let mut found: Option<Vec<u8>> = None;
            while let Some(mut field) = mp
                .next_field()
                .await
                .map_err(|e| ApiError::bad_request(format!("malformed multipart thumbnail: {e}")))?
            {
                let name = field.name().unwrap_or("");
                if matches!(name, "file" | "thumbnail" | "image" | "") {
                    let mut raw = Vec::new();
                    while let Some(chunk) = field.chunk().await.map_err(|e| {
                        ApiError::bad_request(format!("failed reading thumbnail: {e}"))
                    })? {
                        if raw.len().saturating_add(chunk.len()) > MAX_THUMBNAIL_BYTES {
                            return Err(ApiError::payload_too_large(
                                "thumbnail PNG exceeds 2 MiB limit",
                            ));
                        }
                        raw.extend_from_slice(&chunk);
                    }
                    found = Some(raw);
                    break;
                }
            }
            found.ok_or_else(|| ApiError::bad_request("missing PNG thumbnail field"))?
        } else {
            let body = axum::body::to_bytes(req.into_body(), MAX_THUMBNAIL_BYTES + 1)
                .await
                .map_err(|_| ApiError::payload_too_large("thumbnail PNG exceeds 2 MiB limit"))?;
            if body.len() > MAX_THUMBNAIL_BYTES {
                return Err(ApiError::payload_too_large(
                    "thumbnail PNG exceeds 2 MiB limit",
                ));
            }
            body.to_vec()
        };

    if png_bytes.is_empty() {
        return Err(ApiError::bad_request("thumbnail PNG payload is empty"));
    }
    if png_bytes.len() < 8 || &png_bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(ApiError::bad_request(
            "drawing thumbnail must be a valid PNG image",
        ));
    }

    let repo = Arc::clone(&state.repo);
    let pack = Arc::clone(&state.pack);
    let doc_c = doc_id.clone();

    let dto =
        tokio::task::spawn_blocking(move || -> Result<DrawingThumbnailUploadDto, ApiError> {
            let mut reader = ImageReader::new(Cursor::new(&png_bytes))
                .with_guessed_format()
                .map_err(|e| ApiError::bad_request(format!("invalid thumbnail image: {e}")))?;
            if reader.format() != Some(ImageFormat::Png) {
                return Err(ApiError::bad_request(
                    "drawing thumbnail must be a valid PNG image",
                ));
            }
            let mut limits = Limits::default();
            limits.max_image_width = Some(MAX_THUMBNAIL_DIM);
            limits.max_image_height = Some(MAX_THUMBNAIL_DIM);
            limits.max_alloc = Some(MAX_THUMBNAIL_ALLOC);
            reader.limits(limits);
            let decoded = reader.decode().map_err(|e| {
                ApiError::bad_request(format!("failed decoding PNG thumbnail: {e}"))
            })?;
            let (width, height) = decoded.dimensions();
            if width == 0 || height == 0 || width > MAX_THUMBNAIL_DIM || height > MAX_THUMBNAIL_DIM
            {
                return Err(ApiError::bad_request(
                    "thumbnail PNG dimensions must be within 1..=2048",
                ));
            }

            let Some(rec) = repo
                .set_document_thumbnail(&pack, &doc_c, &png_bytes, width, height, now_epoch_ms())
                .map_err(|e| {
                    ApiError::internal(format!("failed persisting drawing thumbnail: {e}"))
                })?
            else {
                return Err(ApiError::not_found(format!("drawing '{doc_c}' not found")));
            };

            let hash_hex = format_hash64_hex(rec.snapshot_hash64);
            let thumbnail_url = format!("/api/v1/drawings/{doc_c}/thumbnail?v={hash_hex}");
            Ok(DrawingThumbnailUploadDto {
                doc_id: doc_c,
                thumbnail_hash_hex: hash_hex,
                thumbnail_url,
            })
        })
        .await
        .map_err(|e| ApiError::internal(format!("thumbnail worker task failed: {e}")))??;

    Ok(Json(dto))
}

async fn get_drawing_thumbnail_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let rec = tokio::task::spawn_blocking(move || repo.get_document_thumbnail(&doc_c))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed fetching drawing thumbnail: {e}")))?;

    let Some(snap) = rec else {
        return Err(ApiError::not_found(format!(
            "thumbnail not found for drawing '{doc_id}'"
        )));
    };

    let strong_etag = format!("\"{}\"", format_hash64_hex(snap.snapshot_hash64));
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    if if_none_match_matches(if_none_match, &strong_etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let h = resp.headers_mut();
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=3600"),
        );
        h.insert(header::VARY, HeaderValue::from_static("Authorization"));
        if let Ok(etag_val) = HeaderValue::from_str(&strong_etag) {
            h.insert(header::ETAG, etag_val);
        }
        return Ok(resp);
    }

    let pack = Arc::clone(&state.pack);
    let vol_seq = snap.vol_seq;
    let offset = snap.offset;
    let payload = tokio::task::spawn_blocking(move || {
        pack.read_slice_decoded(VolumeKind::ReviewMedia, vol_seq, offset)
            .map_err(|e| ApiError::internal(format!("failed reading thumbnail pack slice: {e}")))
    })
    .await
    .map_err(|e| ApiError::internal(format!("thumbnail pack reader failed: {e}")))??;

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::VARY, "Authorization")
        .header(header::ETAG, &strong_etag)
        .body(Body::from(payload))
        .map_err(|e| ApiError::internal(format!("failed building thumbnail response: {e}")))
}

async fn get_drawing_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
    Query(rev_q): Query<OptionalRevQuery>,
) -> Result<Json<DrawingDetailDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_id_clone = doc_id.clone();
    let requested_rev = rev_q.rev_id;
    let detail = tokio::task::spawn_blocking(move || match requested_rev {
        Some(ref rid) if !rid.trim().is_empty() => {
            load_drawing_revision_detail_dto(&repo, &doc_id_clone, rid)
        }
        _ => load_drawing_detail_dto(&repo, &doc_id_clone),
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed fetching document: {e}")))?;

    let Some(detail) = detail else {
        return Err(ApiError::not_found(format!("drawing '{doc_id}' not found")));
    };

    Ok(Json(detail))
}

async fn list_revisions_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath(doc_id): AxumPath<String>,
) -> Result<Json<Vec<RevisionSummaryDto>>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let (exists, revs) = tokio::task::spawn_blocking(move || -> Result<_, StorageError> {
        let doc = repo.get_document_detail(&doc_c)?;
        if doc.is_none() {
            return Ok((false, Vec::new()));
        }
        let revs = repo.list_revisions_for_document(&doc_c)?;
        Ok((true, revs))
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed listing revisions: {e}")))?;

    if !exists {
        return Err(ApiError::not_found(format!("drawing '{doc_id}' not found")));
    }

    let dtos = revs
        .into_iter()
        .map(|r| RevisionSummaryDto {
            rev_id: r.rev_id,
            doc_id: r.doc_id,
            rev_no: r.rev_no,
            source_sha256: r.source_sha256,
            source_format: r.source_format,
            status: r.status,
            created_at_ms: r.created_at_ms,
            file_size_bytes: r.file_size_bytes,
        })
        .collect();
    Ok(Json(dtos))
}

async fn get_revision_detail_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, rev_id)): AxumPath<(String, String)>,
) -> Result<Json<DrawingDetailDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let rev_c = rev_id.clone();
    let detail = tokio::task::spawn_blocking(move || {
        load_drawing_revision_detail_dto(&repo, &doc_c, &rev_c)
    })
    .await
    .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
    .map_err(|e| ApiError::internal(format!("failed fetching revision: {e}")))?;

    let Some(detail) = detail else {
        return Err(ApiError::not_found(format!(
            "revision '{rev_id}' for drawing '{doc_id}' not found"
        )));
    };
    Ok(Json(detail))
}

async fn delete_revision_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, rev_id)): AxumPath<(String, String)>,
    Query(query): Query<RollbackTokenQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_delete_drawing() {
        let valid_rollback = identity.can_upload_drawing()
            && extract_rollback_token(&headers, &query).is_some_and(|tok| {
                state.auth_mode.verify_revision_rollback_token(
                    &tok,
                    &identity.sub,
                    &doc_id,
                    &rev_id,
                )
            });
        if !valid_rollback {
            return Err(AuthError::ForbiddenCapability.into());
        }
    }
    let repo = Arc::clone(&state.repo);
    let doc_c = doc_id.clone();
    let rev_c = rev_id.clone();
    let outcome = tokio::task::spawn_blocking(move || repo.delete_revision(&doc_c, &rev_c))
        .await
        .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
        .map_err(|e| ApiError::internal(format!("failed deleting revision: {e}")))?;

    match outcome {
        DeleteRevisionOutcome::Deleted => Ok(StatusCode::NO_CONTENT.into_response()),
        DeleteRevisionOutcome::NotFound => Err(ApiError::not_found(format!(
            "revision '{rev_id}' for drawing '{doc_id}' not found"
        ))),
        DeleteRevisionOutcome::LastRevision => Err(ApiError::conflict(format!(
            "cannot delete the only remaining revision '{rev_id}' of drawing '{doc_id}'"
        ))),
        DeleteRevisionOutcome::ReferencedByAnnotations => Err(ApiError::conflict(format!(
            "cannot delete revision '{rev_id}' because it is referenced by annotations"
        ))),
    }
}

fn resolve_search_state(
    layout: &LayoutRecord,
    any_tile_building: bool,
    scheduler: &ConversionScheduler,
) -> &'static str {
    if layout.conversion_state == "failed" || layout.search_etag == "failed" {
        return "failed";
    }
    if !layout.search_etag.is_empty() && layout.search_vol_seq > 0 && layout.search_stored_len > 0 {
        return "ready";
    }
    if layout.conversion_state == "building"
        || any_tile_building
        || scheduler.is_active(&TaskKey::Search(layout.layout_id.clone()))
        || scheduler.is_active(&TaskKey::Layout(layout.layout_id.clone()))
    {
        return "building";
    }
    "none"
}

async fn get_layout_tiles_manifest_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, layout_id)): AxumPath<(String, String)>,
) -> Result<Json<LayoutTilesManifestDto>, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let repo = Arc::clone(&state.repo);
    let doc_id_c = doc_id.clone();
    let layout_id_c = layout_id.clone();
    let result =
        tokio::task::spawn_blocking(move || repo.list_tiles_for_layout(&doc_id_c, &layout_id_c))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed loading tile manifest: {e}")))?;

    let Some((layout, tiles)) = result else {
        return Err(ApiError::not_found(format!(
            "layout '{layout_id}' for drawing '{doc_id}' not found"
        )));
    };

    let any_tile_building = tiles.iter().any(|t| t.state == "building");
    let search_state = resolve_search_state(&layout, any_tile_building, &state.scheduler);
    let tile_dtos = tiles
        .into_iter()
        .map(|t| TileManifestEntryDto {
            xcf_url: format!(
                "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles/{}/xcf",
                t.tile_id
            ),
            tile_id: t.tile_id,
            hilbert_code: t.hilbert_code,
            bbox_rte: t.bbox_rte,
            prim_count: t.prim_count,
            xcf_raw_len: t.xcf_raw_len,
            xcf_stored_len: t.xcf_stored_len,
            etag_xxh3: format_hash64_hex(t.etag_xxh3),
            state: t.state,
        })
        .collect();

    Ok(Json(LayoutTilesManifestDto {
        search_url: format!("/api/v1/drawings/{doc_id}/layouts/{layout_id}/search.xcf"),
        doc_id,
        layout_id,
        xcf_mode: layout.xcf_mode,
        conversion_state: layout.conversion_state,
        layout_generation: layout.layout_generation,
        encoder_version: layout.encoder_version,
        search_state: search_state.to_string(),
        search_etag: layout.search_etag,
        tile_count: layout.tile_count,
        tiles: tile_dtos,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NegotiatedEncoding {
    Zstd,
    Gzip,
    Identity,
}

impl NegotiatedEncoding {
    fn etag_suffix(self) -> &'static str {
        match self {
            Self::Zstd => "zstd",
            Self::Gzip => "gzip",
            Self::Identity => "raw",
        }
    }

    fn content_encoding(self) -> Option<&'static str> {
        match self {
            Self::Zstd => Some("zstd"),
            Self::Gzip => Some("gzip"),
            Self::Identity => None,
        }
    }
}

fn negotiate_encoding(accept_encoding: Option<&str>) -> NegotiatedEncoding {
    let Some(raw) = accept_encoding else {
        return NegotiatedEncoding::Identity;
    };
    let mut zstd_q: Option<f32> = None;
    let mut gzip_q: Option<f32> = None;

    for part in raw.split(',') {
        let mut segments = part.trim().split(';');
        let Some(name) = segments.next().map(|s| s.trim().to_ascii_lowercase()) else {
            continue;
        };
        let mut q = 1.0f32;
        for param in segments {
            let trimmed = param.trim();
            if let Some(val) = trimmed
                .strip_prefix("q=")
                .or_else(|| trimmed.strip_prefix("Q="))
            {
                if let Ok(parsed) = val.trim().parse::<f32>() {
                    q = parsed.clamp(0.0, 1.0);
                }
            }
        }
        match name.as_str() {
            "zstd" => zstd_q = Some(q),
            "gzip" => gzip_q = Some(q),
            _ => {}
        }
    }

    let zq = zstd_q.unwrap_or(0.0);
    let gq = gzip_q.unwrap_or(0.0);
    if zq > 0.0 && zq >= gq {
        NegotiatedEncoding::Zstd
    } else if gq > 0.0 {
        NegotiatedEncoding::Gzip
    } else {
        NegotiatedEncoding::Identity
    }
}

fn if_none_match_matches(header_val: Option<&str>, strong_etag: &str) -> bool {
    let Some(raw) = header_val else {
        return false;
    };
    let target = strong_etag.strip_prefix("W/").unwrap_or(strong_etag);
    raw.split(',').any(|candidate| {
        let trimmed = candidate.trim();
        trimmed == "*" || trimmed.strip_prefix("W/").unwrap_or(trimmed) == target
    })
}

fn building_202_response_tracked(telemetry: &ServerTelemetry) -> Response {
    telemetry
        .http_202_building_total
        .fetch_add(1, AtomicOrdering::Relaxed);
    building_202_response()
}

fn building_202_response() -> Response {
    Response::builder()
        .status(StatusCode::ACCEPTED)
        .header(header::RETRY_AFTER, "1")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"status":"building"}"#))
        .unwrap_or_else(|_| StatusCode::ACCEPTED.into_response())
}

async fn serve_ready_xcf_slice(
    telemetry: Arc<ServerTelemetry>,
    pack: Arc<PackStore>,
    vol_seq: u32,
    offset: u64,
    stored_len: u64,
    base_etag: &str,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    // Hard invariant: never attempt to read placeholder 0 offsets from PackStore.
    if vol_seq == 0 || stored_len == 0 || base_etag.is_empty() {
        return Err(ApiError::internal(
            "refusing to read uninitialized XCF pack slice locator",
        ));
    }

    let accept_encoding = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let encoding = negotiate_encoding(accept_encoding);
    let strong_etag = format!("\"{base_etag}-{}\"", encoding.etag_suffix());

    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    if if_none_match_matches(if_none_match, &strong_etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let h = resp.headers_mut();
        h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        if let Ok(etag_val) = HeaderValue::from_str(&strong_etag) {
            h.insert(header::ETAG, etag_val);
        }
        return Ok(resp);
    }

    let pack_read_t0 = Instant::now();
    let payload = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let (hdr, stored) = pack
            .read_slice_at(VolumeKind::Xcf2d, vol_seq, offset)
            .map_err(|e| ApiError::internal(format!("failed reading XCF pack slice: {e}")))?;
        let stored_codec = XcpkCodec::from_u8(hdr.codec)
            .map_err(|e| ApiError::internal(format!("invalid XCF pack codec: {e}")))?;

        match (encoding, stored_codec) {
            (NegotiatedEncoding::Zstd, XcpkCodec::Zstd) => Ok(stored),
            (NegotiatedEncoding::Zstd, XcpkCodec::Raw) => zstd::bulk::compress(&stored, 3)
                .map_err(|e| ApiError::internal(format!("zstd compress failed: {e}"))),
            (NegotiatedEncoding::Identity, XcpkCodec::Raw) => Ok(stored),
            (NegotiatedEncoding::Identity, XcpkCodec::Zstd) => {
                let raw_cap = usize::try_from(hdr.raw_len)
                    .map_err(|_| ApiError::internal("XCF raw length overflow"))?;
                zstd::bulk::decompress(&stored, raw_cap)
                    .map_err(|e| ApiError::internal(format!("zstd decompress failed: {e}")))
            }
            (NegotiatedEncoding::Gzip, _) => {
                let raw = match stored_codec {
                    XcpkCodec::Raw => stored,
                    XcpkCodec::Zstd => {
                        let raw_cap = usize::try_from(hdr.raw_len)
                            .map_err(|_| ApiError::internal("XCF raw length overflow"))?;
                        zstd::bulk::decompress(&stored, raw_cap).map_err(|e| {
                            ApiError::internal(format!("zstd decompress failed: {e}"))
                        })?
                    }
                };
                let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
                encoder
                    .write_all(&raw)
                    .map_err(|e| ApiError::internal(format!("gzip encode failed: {e}")))?;
                encoder
                    .finish()
                    .map_err(|e| ApiError::internal(format!("gzip finish failed: {e}")))
            }
        }
    })
    .await
    .map_err(|e| ApiError::internal(format!("pack reader task failed: {e}")))??;

    let pack_read_us = u64::try_from(pack_read_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
    telemetry.xcf_pack_read_us.record_us(pack_read_us);
    let st_val = format!("pack_read;dur={:.3}", pack_read_us as f64 / 1000.0);
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header("server-timing", st_val)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::VARY, "Accept-Encoding")
        .header(header::ETAG, &strong_etag)
        .header(header::CACHE_CONTROL, "private, max-age=0, must-revalidate");

    if let Some(ce) = encoding.content_encoding() {
        resp = resp.header(header::CONTENT_ENCODING, ce);
    }

    resp.body(Body::from(payload))
        .map_err(|e| ApiError::internal(format!("failed constructing HTTP response: {e}")))
}

async fn get_layout_xcf_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, layout_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let mut layout = {
        let repo = Arc::clone(&state.repo);
        let d = doc_id.clone();
        let l = layout_id.clone();
        tokio::task::spawn_blocking(move || repo.get_layout_for_document(&d, &l))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed loading layout metadata: {e}")))?
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "layout '{layout_id}' for drawing '{doc_id}' not found"
                ))
            })?
    };

    if layout.conversion_state == "building" {
        let boost_t0 = Instant::now();
        let _ = state
            .scheduler
            .boost_and_wait(&TaskKey::Layout(layout_id.clone()), INTERACTIVE_WAIT_BUDGET)
            .await;
        state
            .telemetry
            .scheduler_boost_wait_us
            .record_us(u64::try_from(boost_t0.elapsed().as_micros()).unwrap_or(u64::MAX));

        let repo = Arc::clone(&state.repo);
        let d = doc_id.clone();
        let l = layout_id.clone();
        layout = tokio::task::spawn_blocking(move || repo.get_layout_for_document(&d, &l))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed reloading layout metadata: {e}")))?
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "layout '{layout_id}' for drawing '{doc_id}' not found"
                ))
            })?;
    }

    if layout.conversion_state == "ready" && layout.encoder_version < CURRENT_XCF_ENCODER_VERSION {
        let rev_id = layout.rev_id.clone();
        let outdated_opt = {
            let repo = Arc::clone(&state.repo);
            let r = rev_id.clone();
            tokio::task::spawn_blocking(move || {
                repo.get_outdated_encoder_revision(&r, CURRENT_XCF_ENCODER_VERSION)
            })
            .await
            .ok()
            .and_then(|res| res.ok())
            .flatten()
        };
        if let Some(rev_item) = outdated_opt {
            state.schedule_revision_upgrade_if_needed(rev_item);
        }
        let boost_t0 = Instant::now();
        let _ = state
            .scheduler
            .boost_and_wait(&TaskKey::RevisionUpgrade(rev_id), INTERACTIVE_WAIT_BUDGET)
            .await;
        state
            .telemetry
            .scheduler_boost_wait_us
            .record_us(u64::try_from(boost_t0.elapsed().as_micros()).unwrap_or(u64::MAX));

        let repo = Arc::clone(&state.repo);
        let d = doc_id.clone();
        let l = layout_id.clone();
        if let Ok(Ok(Some(reloaded))) =
            tokio::task::spawn_blocking(move || repo.get_layout_for_document(&d, &l)).await
        {
            layout = reloaded;
        }
    }

    match layout.conversion_state.as_str() {
        "building" => Ok(building_202_response_tracked(&state.telemetry)),
        "failed" => Err(ApiError::internal(format!(
            "layout '{layout_id}' conversion failed"
        ))),
        "ready" => {
            serve_ready_xcf_slice(
                Arc::clone(&state.telemetry),
                Arc::clone(&state.pack),
                layout.xcf_vol_seq,
                layout.xcf_offset,
                layout.xcf_stored_len,
                &layout.etag,
                &headers,
            )
            .await
        }
        other => Err(ApiError::internal(format!(
            "unknown layout conversion state '{other}'"
        ))),
    }
}

async fn get_tile_xcf_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, layout_id, tile_id)): AxumPath<(String, String, u16)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let mut pair = {
        let repo = Arc::clone(&state.repo);
        let d = doc_id.clone();
        let l = layout_id.clone();
        tokio::task::spawn_blocking(move || repo.get_tile_for_document(&d, &l, tile_id))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed loading tile metadata: {e}")))?
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "tile '{tile_id}' of layout '{layout_id}' for drawing '{doc_id}' not found"
                ))
            })?
    };

    if pair.1.state == "building" {
        let wait_t0 = Instant::now();
        let flushed_ready = flush_batch_if_tile_already_appended(
            &state,
            &layout_id,
            tile_id,
            INTERACTIVE_WAIT_BUDGET,
        )
        .await;
        if !flushed_ready {
            let rem_budget = INTERACTIVE_WAIT_BUDGET.saturating_sub(wait_t0.elapsed());
            if !rem_budget.is_zero() {
                let key = if state
                    .scheduler
                    .is_active(&TaskKey::Tile(layout_id.clone(), tile_id))
                {
                    TaskKey::Tile(layout_id.clone(), tile_id)
                } else {
                    TaskKey::Layout(layout_id.clone())
                };
                let boost_t0 = Instant::now();
                let _ = state.scheduler.boost_and_wait(&key, rem_budget).await;
                state
                    .telemetry
                    .scheduler_boost_wait_us
                    .record_us(u64::try_from(boost_t0.elapsed().as_micros()).unwrap_or(u64::MAX));
            }
        }

        let repo = Arc::clone(&state.repo);
        let d = doc_id.clone();
        let l = layout_id.clone();
        pair = tokio::task::spawn_blocking(move || repo.get_tile_for_document(&d, &l, tile_id))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed reloading tile metadata: {e}")))?
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "tile '{tile_id}' of layout '{layout_id}' for drawing '{doc_id}' not found"
                ))
            })?;
    }

    let tile = pair.1;
    match tile.state.as_str() {
        "building" => Ok(building_202_response_tracked(&state.telemetry)),
        "failed" => Err(ApiError::internal(format!(
            "tile '{tile_id}' of layout '{layout_id}' failed"
        ))),
        "ready" => {
            let base_etag = format_hash64_hex(tile.etag_xxh3);
            serve_ready_xcf_slice(
                Arc::clone(&state.telemetry),
                Arc::clone(&state.pack),
                tile.xcf_vol_seq,
                tile.xcf_offset,
                tile.xcf_stored_len,
                &base_etag,
                &headers,
            )
            .await
        }
        other => Err(ApiError::internal(format!("unknown tile state '{other}'"))),
    }
}

async fn get_search_xcf_handler(
    State(state): State<AppState>,
    Extension(identity): Extension<SessionIdentity>,
    AxumPath((doc_id, layout_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    identity.check_doc_scope(&doc_id)?;
    if !identity.can_read_drawing() {
        return Err(AuthError::ForbiddenCapability.into());
    }
    let fetch_state = |repo: Arc<StorageRepo>, d: String, l: String| async move {
        let d_err = d.clone();
        let l_err = l.clone();
        tokio::task::spawn_blocking(move || repo.list_tiles_for_layout(&d, &l))
            .await
            .map_err(|e| ApiError::internal(format!("storage task join error: {e}")))?
            .map_err(|e| ApiError::internal(format!("failed loading search metadata: {e}")))?
            .ok_or_else(|| {
                ApiError::not_found(format!("layout '{l_err}' for drawing '{d_err}' not found"))
            })
    };

    let (mut layout, mut tiles) =
        fetch_state(Arc::clone(&state.repo), doc_id.clone(), layout_id.clone()).await?;
    let mut search_state = resolve_search_state(
        &layout,
        tiles.iter().any(|t| t.state == "building"),
        &state.scheduler,
    );

    if search_state == "building" {
        let key = if state
            .scheduler
            .is_active(&TaskKey::Search(layout_id.clone()))
        {
            TaskKey::Search(layout_id.clone())
        } else {
            TaskKey::Layout(layout_id.clone())
        };
        let boost_t0 = Instant::now();
        let _ = state
            .scheduler
            .boost_and_wait(&key, INTERACTIVE_WAIT_BUDGET)
            .await;
        state
            .telemetry
            .scheduler_boost_wait_us
            .record_us(u64::try_from(boost_t0.elapsed().as_micros()).unwrap_or(u64::MAX));

        let reloaded =
            fetch_state(Arc::clone(&state.repo), doc_id.clone(), layout_id.clone()).await?;
        layout = reloaded.0;
        tiles = reloaded.1;
        search_state = resolve_search_state(
            &layout,
            tiles.iter().any(|t| t.state == "building"),
            &state.scheduler,
        );
    }

    match search_state {
        "building" => Ok(building_202_response_tracked(&state.telemetry)),
        "failed" => Err(ApiError::internal(format!(
            "search index for layout '{layout_id}' failed"
        ))),
        "none" => Err(ApiError::not_found(format!(
            "search index not available for layout '{layout_id}'"
        ))),
        "ready" => {
            serve_ready_xcf_slice(
                Arc::clone(&state.telemetry),
                Arc::clone(&state.pack),
                layout.search_vol_seq,
                layout.search_offset,
                layout.search_stored_len,
                &layout.search_etag,
                &headers,
            )
            .await
        }
        other => Err(ApiError::internal(format!(
            "unknown search index state '{other}'"
        ))),
    }
}

/// Builds the Axum router with explicit `AppState`.
/// CORS middleware is mounted outermost (last `.layer(...)`) so `OPTIONS` preflight never hits auth `401`.
pub fn build_app_router_with_state(state: AppState) -> Router {
    let router = Router::new()
        .route("/healthz", get(health_handler))
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/metrics", get(metrics_handler))
        .route("/api/v1/embed/config", get(embed_config_handler))
        .route("/api/v1/auth/sso/login", get(sso::sso_login_handler))
        .route("/api/v1/auth/sso/callback", get(sso::sso_callback_handler))
        .route("/api/v1/session", get(session_handler))
        .route("/ws/v1/collab", get(collab::ws_collab_handler))
        .route(
            "/api/v1/drawings",
            get(list_drawings_handler).post(upload_drawing_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}",
            get(get_drawing_handler).delete(delete_drawing_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/thumbnail",
            get(get_drawing_thumbnail_handler).put(put_drawing_thumbnail_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/revisions",
            get(list_revisions_handler).post(upload_revision_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/revisions/{rev_id}",
            get(get_revision_detail_handler).delete(delete_revision_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/bookmarks",
            get(annotations::list_bookmarks_handler).post(annotations::create_bookmark_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/bookmarks/{bookmark_id}",
            patch(annotations::patch_bookmark_handler).delete(annotations::delete_bookmark_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/snapshots",
            post(annotations::upload_snapshot_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/snapshots/{snapshot_hash_hex}",
            get(annotations::get_snapshot_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/annotations",
            get(annotations::list_annotations_handler)
                .post(annotations::create_annotation_handler)
                .delete(annotations::clear_layout_annotations_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/annotations/{annotation_id}",
            get(annotations::get_annotation_handler)
                .patch(annotations::patch_annotation_handler)
                .delete(annotations::delete_annotation_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/annotations/{annotation_id}/replies",
            post(annotations::add_reply_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/annotations/{annotation_id}/reanchor",
            post(annotations::reanchor_annotation_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/images",
            post(upload_companion_images_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/images/{asset_hash}",
            get(get_drawing_image_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles",
            get(get_layout_tiles_manifest_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/xcf",
            get(get_layout_xcf_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/tiles/{tile_id}/xcf",
            get(get_tile_xcf_handler),
        )
        .route(
            "/api/v1/drawings/{doc_id}/layouts/{layout_id}/search.xcf",
            get(get_search_xcf_handler),
        )
        .route(
            "/statics/XCadSDK.js",
            get(static_host::serve_standalone_sdk_handler)
                .head(static_host::serve_standalone_sdk_handler),
        )
        .route(
            "/statics/XCadSDK.js.LEGAL.txt",
            get(static_host::serve_standalone_sdk_legal_handler)
                .head(static_host::serve_standalone_sdk_legal_handler),
        )
        .route(
            "/THIRD_PARTY_NOTICES.txt",
            get(static_host::serve_third_party_notices_handler)
                .head(static_host::serve_third_party_notices_handler),
        );
    let router = openapi::mount_openapi_routes(router);
    let router = if state.static_root.is_some() {
        router.fallback(static_host::static_fallback_handler)
    } else {
        router
    };
    router
        .layer(DefaultBodyLimit::max(MAX_MULTIPART_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), cors_layer))
        .with_state(state)
}

/// Performs a synchronous loopback TCP healthcheck against `/healthz` without external `curl`/`wget`.
///
/// When `explicit_url` is omitted, parses `addr_env` (defaulting to `127.0.0.1:8090`), mapping
/// wildcard bind addresses `0.0.0.0:P` -> `127.0.0.1:P` and `[::]:P` -> `[::1]:P`.
pub fn run_local_healthcheck(
    addr_env: Option<&str>,
    explicit_url: Option<&str>,
    timeout: Duration,
) -> Result<(), String> {
    use std::io::Read as _;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};

    let (target_addr, path): (SocketAddr, String) = if let Some(raw_url) =
        explicit_url.map(str::trim).filter(|s| !s.is_empty())
    {
        let rest = raw_url
            .strip_prefix("http://")
            .or_else(|| raw_url.strip_prefix("HTTP://"))
            .ok_or_else(|| format!("healthcheck URL must use http:// scheme, got '{raw_url}'"))?;
        let (authority, path_part) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/healthz"),
        };
        let (host, port_opt) = parse_host_header_strict(authority)
            .ok_or_else(|| format!("invalid healthcheck authority '{authority}'"))?;
        let port = port_opt.unwrap_or(80);
        let addr = if let Ok(ip) = host.parse::<IpAddr>() {
            let mapped = match ip {
                IpAddr::V4(v4) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(v6) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
                other => other,
            };
            SocketAddr::new(mapped, port)
        } else {
            (host, port)
                .to_socket_addrs()
                .map_err(|e| format!("failed resolving healthcheck host '{host}:{port}': {e}"))?
                .next()
                .ok_or_else(|| format!("no addresses resolved for '{host}:{port}'"))?
        };
        (addr, path_part.to_string())
    } else {
        let raw_addr = addr_env
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1:8090");
        let parsed: SocketAddr = raw_addr
            .parse()
            .map_err(|e| format!("invalid XCAD_ADDR '{raw_addr}': {e}"))?;
        let mapped_ip = match parsed.ip() {
            IpAddr::V4(v4) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(v6) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            other => other,
        };
        (
            SocketAddr::new(mapped_ip, parsed.port()),
            "/healthz".to_string(),
        )
    };

    let mut stream = TcpStream::connect_timeout(&target_addr, timeout)
        .map_err(|e| format!("TCP connect to {target_addr} failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let host_header = if target_addr.port() == 80 {
        "localhost".to_string()
    } else {
        format!("localhost:{}", target_addr.port())
    };
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("failed writing healthcheck request: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("failed flushing healthcheck request: {e}"))?;

    let mut resp_bytes = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    const MAX_HEALTH_RESP: usize = 64 * 1024;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remain = MAX_HEALTH_RESP.saturating_sub(resp_bytes.len());
                let take = n.min(remain);
                resp_bytes.extend_from_slice(&chunk[..take]);
                if resp_bytes.len() >= MAX_HEALTH_RESP {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) && !resp_bytes.is_empty() =>
            {
                break;
            }
            Err(e) => return Err(format!("failed reading healthcheck response: {e}")),
        }
    }

    let head_end = resp_bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response (missing header terminator)".to_string())?;
    let head = std::str::from_utf8(&resp_bytes[..head_end])
        .map_err(|_| "non-UTF-8 healthcheck response headers".to_string())?;
    let status_line = head
        .lines()
        .next()
        .ok_or_else(|| "empty healthcheck response".to_string())?;
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("malformed HTTP status line '{status_line}'"))?;
    if status_code != 200 {
        return Err(format!("healthcheck returned HTTP {status_code}"));
    }

    let body = std::str::from_utf8(&resp_bytes[head_end + 4..])
        .map_err(|_| "non-UTF-8 healthcheck response body".to_string())?;
    let body_ok = body.contains("\"status\":\"ok\"")
        || serde_json::from_str::<serde_json::Value>(body.trim())
            .ok()
            .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(|s| s == "ok"))
            .unwrap_or(false);
    if !body_ok {
        return Err("healthcheck response body missing \"status\":\"ok\"".to_string());
    }
    Ok(())
}

/// Builds the Axum router from `ServerConfig` using the real `SandboxVectorizerConverter`.
pub fn build_app_router_with_config(config: ServerConfig) -> Result<Router, StorageError> {
    let state = AppState::from_config(config, Arc::new(SandboxVectorizerConverter::default()))?;
    Ok(build_app_router_with_state(state))
}

/// Builds a default ephemeral `xcad-server` router in open mode (cleans up its temp directory on drop).
pub fn build_app_router() -> Router {
    let Ok(tmp_dir) = TempDir::new() else {
        return Router::new()
            .route("/healthz", get(health_handler))
            .route("/api/v1/health", get(health_handler))
            .layer(middleware::from_fn(public_health_cors_layer));
    };
    let config = ServerConfig::new(tmp_dir.path());
    match AppState::from_config(config, Arc::new(SandboxVectorizerConverter::default())) {
        Ok(mut state) => {
            state._ephemeral_dir = Some(Arc::new(tmp_dir));
            build_app_router_with_state(state)
        }
        Err(_) => Router::new()
            .route("/healthz", get(health_handler))
            .route("/api/v1/health", get(health_handler))
            .layer(middleware::from_fn(public_health_cors_layer)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_server_config_enables_300k_progressive_threshold() {
        let cfg_new = ServerConfig::new("./tmp-data");
        assert_eq!(cfg_new.progressive_threshold_prims, 300_000);
        assert_eq!(
            cfg_new.progressive_threshold_prims,
            xcad_vectorizer::COMPACT_PRIMITIVE_THRESHOLD
        );

        let cfg_default = ServerConfig::default();
        assert_eq!(cfg_default.progressive_threshold_prims, 300_000);
    }

    #[test]
    fn filter_expected_rasters_excludes_unreferenced_batch_images() {
        let rasters = vec![
            NormalizedRaster {
                normalized_basename: "a_only.png".to_string(),
                mime_type: "image/png",
                width: 16,
                height: 16,
                stored_bytes: vec![1, 2, 3],
                asset_hash64: 0x1111,
            },
            NormalizedRaster {
                normalized_basename: "shared.png".to_string(),
                mime_type: "image/png",
                width: 16,
                height: 16,
                stored_bytes: vec![4, 5, 6],
                asset_hash64: 0x2222,
            },
        ];

        // Drawing B only references `shared.png`: `a_only.png` MUST be filtered out!
        let expected_b = vec!["shared.png".to_string()];
        let (matched, hashes, bindings) = filter_expected_rasters(rasters, &expected_b);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].normalized_basename, "shared.png");
        assert!(hashes.contains_key("shared.png"));
        assert!(!hashes.contains_key("a_only.png"));
        assert_eq!(bindings.len(), 1);
        assert!(!bindings.contains_key("a_only.png"));
    }
}
