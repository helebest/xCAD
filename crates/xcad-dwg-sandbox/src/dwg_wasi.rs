//! Wasmtime WASI memory- and time-bounded sandbox for LibreDWG (`libredwg_wasi.wasm`).
//!
//! Compliance & isolation guarantees:
//! - Loads `libredwg_wasi.wasm` dynamically from disk at runtime (never statically embedded)
//!   via `XCAD_LIBREDWG_WASM_PATH` or relative workspace/executable lookup.
//! - Zero filesystem / env / network WASI capabilities (only minimal `clock_time_get` & bounded `fd_write`).
//! - Global shared `Engine` with background epoch ticker thread (`epoch_interruption(true)`, default 30s timeout).
//! - Private `.cwasm` AOT cache keyed by `(wasm_sha256, wasmtime_version, engine_config_hash, target_triple)`
//!   written atomically via temp file + rename.
//! - Configurable per-instance linear memory cap (default `512 MiB`, up to `1024 MiB`).
//! - Host-side `encoding_rs` decoding of pre-R2007 `BITCODE_TV` strings using `HEADER.DWGCODEPAGE` (`GB18030/CP936`).

use crate::dxf::{encoding_from_dwg_codepage_num, encoding_from_dwgcodepage};
use crate::ir::{
    chain_hatch_loop_edges, finalize_user_defined_hatch_deflines, CadBlock, CadColor,
    CadComplexLinetypeElement, CadCustomEntity, CadDocument, CadEntity, CadEntityCommon,
    CadEntityKind, CadHatchDefLine, CadHatchLoop, CadLayer, CadLayout, CadLinetype,
    CadLinetypeElement, CadLineweight, CadPolylineVertex, CadRasterImage, CadSpatialFilter,
    CadTextStyle, CadTextStyleMeta, CadViewport, SandboxError,
};
use encoding_rs::{Encoding, WINDOWS_1252};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wasmtime::{
    Caller, Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap,
};

/// Default per-instance WASI linear memory limit (`512 MiB`).
pub const DEFAULT_WASM_MEMORY_CAP_BYTES: usize = 512 * 1024 * 1024;
/// Adaptive per-instance WASI linear memory floor for large DWG files (`> 32 MiB`) (`768 MiB`).
pub const LARGE_DWG_WASM_MEMORY_CAP_BYTES: usize = 768 * 1024 * 1024;
/// Maximum configurable per-instance WASI linear memory limit (`1024 MiB`).
pub const MAX_WASM_MEMORY_CAP_BYTES: usize = 1024 * 1024 * 1024;
/// Source DWG size threshold (`32 MiB`) that activates adaptive large-drawing budgets.
pub const LARGE_DWG_THRESHOLD_BYTES: usize = 32 * 1024 * 1024;
/// Default execution timeout fuse (`30s`).
pub const DEFAULT_WASM_TIMEOUT: Duration = Duration::from_secs(30);
/// Adaptive execution timeout fuse (`60s`) for large DWG files (`> 32 MiB`).
pub const LARGE_DWG_WASM_TIMEOUT: Duration = Duration::from_secs(60);
/// Epoch tick interval (`250 ms` -> 4 ticks/sec).
const EPOCH_TICK_MS: u64 = 250;

const XDW_MAGIC: &[u8; 4] = b"XDW1";
const XDW_MIN_VERSION: u16 = 4;
const XDW_VERSION: u16 = 5;
const ENGINE_CONFIG_SALT: &str = "xcad-wasi-v1:cranelift:epoch=true:bulk-memory=true";
/// Hard upper bound on XDW1 payload read back from WASI linear memory (`256 MiB`).
pub const MAX_XDW_HOST_BYTES: usize = 256 * 1024 * 1024;
/// Upper bound on any single `Vec::with_capacity` preallocation while decoding XDW1.
const MAX_XDW_PREALLOC: usize = 65_536;
/// Upper bound on single custom/proxy binary blob (`4 MiB`).
const MAX_CUSTOM_BLOB_BYTES: usize = 4 * 1024 * 1024;

/// Computes the effective WASI linear memory cap and timeout for a given input DWG size.
///
/// For drawings larger than `32 MiB`, upgrades default budgets (`512 MiB` -> `768 MiB`,
/// `30s` -> `60s`) while strictly preserving any explicit caller-configured overrides.
#[must_use]
pub fn effective_sandbox_budget(config: &DwgSandboxConfig, dwg_len: usize) -> (usize, Duration) {
    let raw_mem = if dwg_len > LARGE_DWG_THRESHOLD_BYTES
        && config.max_memory_bytes == DEFAULT_WASM_MEMORY_CAP_BYTES
    {
        LARGE_DWG_WASM_MEMORY_CAP_BYTES
    } else {
        config.max_memory_bytes
    };
    let mem = raw_mem.clamp(16 * 1024 * 1024, MAX_WASM_MEMORY_CAP_BYTES);
    let timeout = if dwg_len > LARGE_DWG_THRESHOLD_BYTES && config.timeout == DEFAULT_WASM_TIMEOUT {
        LARGE_DWG_WASM_TIMEOUT
    } else {
        config.timeout
    };
    (mem, timeout)
}

/// Configuration for the Wasmtime WASI DWG sandbox.
#[derive(Clone, Debug)]
pub struct DwgSandboxConfig {
    /// Explicit path to `libredwg_wasi.wasm`. If `None`, resolves via `XCAD_LIBREDWG_WASM_PATH` and default lookup.
    pub wasm_path: Option<PathBuf>,
    /// Private directory for storing AOT-compiled `.cwasm` artifacts.
    pub cache_dir: Option<PathBuf>,
    /// Per-instance WASI linear memory cap in bytes (default `512 MiB`, clamped to `<= 1024 MiB`).
    pub max_memory_bytes: usize,
    /// Per-call execution timeout enforced via Wasmtime `epoch_interruption`.
    pub timeout: Duration,
}

impl Default for DwgSandboxConfig {
    fn default() -> Self {
        Self {
            wasm_path: None,
            cache_dir: None,
            max_memory_bytes: DEFAULT_WASM_MEMORY_CAP_BYTES,
            timeout: DEFAULT_WASM_TIMEOUT,
        }
    }
}

struct SharedEngineState {
    engine: Engine,
    engine_config_hash: String,
    modules: Mutex<HashMap<PathBuf, Arc<Module>>>,
}

static SHARED_ENGINE: OnceLock<Result<SharedEngineState, String>> = OnceLock::new();
static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn shared_engine() -> Result<&'static SharedEngineState, SandboxError> {
    let res = SHARED_ENGINE.get_or_init(|| {
        let mut cfg = Config::new();
        cfg.epoch_interruption(true);
        cfg.wasm_bulk_memory(true);
        cfg.wasm_multi_memory(false);
        let engine =
            Engine::new(&cfg).map_err(|e| format!("failed to create Wasmtime engine: {e}"))?;

        let engine_for_thread = engine.clone();
        std::thread::Builder::new()
            .name("xcad-wasm-epoch-ticker".to_string())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_millis(EPOCH_TICK_MS));
                engine_for_thread.increment_epoch();
            })
            .map_err(|e| format!("failed to spawn epoch ticker thread: {e}"))?;

        let mut hasher = Sha256::new();
        hasher.update(ENGINE_CONFIG_SALT.as_bytes());
        let engine_config_hash = hex::encode(&hasher.finalize()[..8]);

        Ok(SharedEngineState {
            engine,
            engine_config_hash,
            modules: Mutex::new(HashMap::new()),
        })
    });

    match res {
        Ok(state) => Ok(state),
        Err(msg) => Err(SandboxError::WasmRuntime(msg.clone())),
    }
}

fn target_triple() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

fn wasmtime_version_tag() -> &'static str {
    "wasmtime-51"
}

/// Resolves `libredwg_wasi.wasm` dynamically on disk (never statically embedded).
pub fn resolve_libredwg_wasm_path(explicit: Option<&Path>) -> Result<PathBuf, SandboxError> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        return Err(SandboxError::WasmNotFound(format!(
            "configured wasm path does not exist: {}",
            p.display()
        )));
    }

    if let Ok(env_path) = std::env::var("XCAD_LIBREDWG_WASM_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Ok(p);
            }
            return Err(SandboxError::WasmNotFound(format!(
                "XCAD_LIBREDWG_WASM_PATH does not exist: {}",
                p.display()
            )));
        }
    }

    let rel = Path::new("third_party")
        .join("libredwg-wasi")
        .join("bin")
        .join("libredwg_wasi.wasm");

    let mut search_roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        search_roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            search_roots.push(dir.to_path_buf());
        }
    }
    search_roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));

    for root in search_roots {
        let mut cur = Some(root.as_path());
        for _ in 0..6 {
            let Some(dir) = cur else {
                break;
            };
            let cand = dir.join(&rel);
            if cand.is_file() {
                return Ok(cand);
            }
            cur = dir.parent();
        }
    }

    Err(SandboxError::WasmNotFound(
        "could not locate third_party/libredwg-wasi/bin/libredwg_wasi.wasm; set XCAD_LIBREDWG_WASM_PATH"
            .to_string(),
    ))
}

fn default_cache_dir() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("XCAD_WASM_CACHE_DIR") {
        if !env_dir.trim().is_empty() {
            return Some(PathBuf::from(env_dir));
        }
    }
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return Some(PathBuf::from(local).join("xCAD").join("wasm-cache"));
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.trim().is_empty() {
                return Some(
                    PathBuf::from(profile)
                        .join(".cache")
                        .join("xcad")
                        .join("wasm-cache"),
                );
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
            if !xdg.trim().is_empty() {
                return Some(PathBuf::from(xdg).join("xcad").join("wasm-cache"));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return Some(
                    PathBuf::from(home)
                        .join(".cache")
                        .join("xcad")
                        .join("wasm-cache"),
                );
            }
        }
        None
    }
}

/// Ensures `cache_dir` exists with private directory permissions (on Unix, `0o700` and
/// not group/world writable). Returns `false` if private ownership/mode cannot be ensured.
fn ensure_private_cache_dir(cache_dir: &Path) -> bool {
    #[cfg(not(unix))]
    {
        fs::create_dir_all(cache_dir).is_ok()
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::create_dir_all(cache_dir).is_err() {
            return false;
        }
        let Ok(meta) = fs::metadata(cache_dir) else {
            return false;
        };
        let mode = meta.permissions().mode() & 0o777;
        if (mode & 0o022) != 0 {
            let _ = fs::set_permissions(cache_dir, fs::Permissions::from_mode(0o700));
        }
        fs::metadata(cache_dir)
            .map(|m| (m.permissions().mode() & 0o022) == 0)
            .unwrap_or(false)
    }
}

/// Clears the process-local in-memory `Module` cache (used in tests to verify real `.cwasm`
/// disk deserialization via `Module::deserialize_file`).
#[cfg(test)]
pub(crate) fn clear_in_memory_module_cache() {
    if let Ok(state) = shared_engine() {
        if let Ok(mut guard) = state.modules.lock() {
            guard.clear();
        }
    }
}

/// Computes the deterministic `.cwasm` cache filename keyed by
/// `(wasm_sha256, wasmtime_version, engine_config_hash, target_triple)`.
#[must_use]
pub fn compute_cwasm_cache_key(wasm_sha256: &str, engine_config_hash: &str) -> String {
    format!(
        "libredwg_{}_{}_{}_{}.cwasm",
        wasm_sha256,
        wasmtime_version_tag(),
        engine_config_hash,
        target_triple()
    )
}

fn load_or_compile_module(
    state: &SharedEngineState,
    wasm_path: &Path,
    cache_dir: Option<&Path>,
) -> Result<Arc<Module>, SandboxError> {
    let canonical = fs::canonicalize(wasm_path).unwrap_or_else(|_| wasm_path.to_path_buf());
    if let Ok(guard) = state.modules.lock() {
        if let Some(m) = guard.get(&canonical) {
            return Ok(Arc::clone(m));
        }
    }

    let wasm_bytes = fs::read(&canonical)
        .map_err(|e| SandboxError::Io(format!("failed reading {}: {e}", canonical.display())))?;
    let wasm_sha256 = hex::encode(Sha256::digest(&wasm_bytes));
    let cache_name = compute_cwasm_cache_key(&wasm_sha256, &state.engine_config_hash);

    let private_dir = cache_dir.filter(|dir| ensure_private_cache_dir(dir));
    let cwasm_path = private_dir.map(|dir| dir.join(&cache_name));

    // Try loading precompiled AOT `.cwasm` from private cache directory first.
    if let Some(ref cwasm) = cwasm_path {
        if cwasm.is_file() {
            // SAFETY: `cwasm` resides in a user-private cache directory verified by
            // `ensure_private_cache_dir` and is keyed by exact
            // `(wasm_sha256, wasmtime_version, engine_config_hash, target_triple)`.
            let loaded = unsafe { Module::deserialize_file(&state.engine, cwasm) };
            if let Ok(module) = loaded {
                let arc = Arc::new(module);
                if let Ok(mut guard) = state.modules.lock() {
                    guard.insert(canonical, Arc::clone(&arc));
                }
                return Ok(arc);
            }
            // Corrupted or stale cache artifact: remove and recompile cleanly.
            let _ = fs::remove_file(cwasm);
        }
    }

    let module = Module::new(&state.engine, &wasm_bytes)
        .map_err(|e| SandboxError::WasmRuntime(format!("failed compiling WASI module: {e}")))?;

    // Persist `.cwasm` atomically via temp file + rename inside the private cache dir.
    if let (Some(dir), Some(cwasm)) = (private_dir, cwasm_path) {
        if let Ok(serialized) = module.serialize() {
            let unique = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let tmp_path = dir.join(format!(".cwasm.tmp.{}.{}", std::process::id(), unique));
            if let Ok(mut f) = fs::File::create(&tmp_path) {
                if f.write_all(&serialized).is_ok() && f.sync_all().is_ok() {
                    drop(f);
                    if fs::rename(&tmp_path, &cwasm).is_err() {
                        // On Windows, rename over an existing file written concurrently fails; ignore if destination exists.
                        let _ = fs::remove_file(&tmp_path);
                    }
                } else {
                    let _ = fs::remove_file(&tmp_path);
                }
            }
        }
    }

    let arc = Arc::new(module);
    if let Ok(mut guard) = state.modules.lock() {
        guard.insert(canonical, Arc::clone(&arc));
    }
    Ok(arc)
}

struct SandboxStoreData {
    limits: StoreLimits,
    stderr_buf: Vec<u8>,
}

/// Memory- and time-bounded Wasmtime WASI DWG parser.
#[derive(Clone, Debug, Default)]
pub struct WasiDwgSandbox {
    config: DwgSandboxConfig,
}

impl WasiDwgSandbox {
    #[must_use]
    pub fn new(config: DwgSandboxConfig) -> Self {
        Self { config }
    }

    /// Executes the Wasmtime WASI DWG decoder and returns the raw `XDW1` stream bytes.
    pub fn parse_dwg_to_xdw_stream(&self, dwg_bytes: &[u8]) -> Result<Vec<u8>, SandboxError> {
        if dwg_bytes.len() < 6 || &dwg_bytes[0..4] != b"AC10" {
            return Err(SandboxError::MalformedInput(
                "input does not start with valid AC10xx DWG magic".to_string(),
            ));
        }

        let engine_state = shared_engine()?;
        let wasm_path = resolve_libredwg_wasm_path(self.config.wasm_path.as_deref())?;
        let cache_dir = self.config.cache_dir.clone().or_else(default_cache_dir);
        let module = load_or_compile_module(engine_state, &wasm_path, cache_dir.as_deref())?;

        let (mem_cap, effective_timeout) = effective_sandbox_budget(&self.config, dwg_bytes.len());
        let limits = StoreLimitsBuilder::new()
            .memory_size(mem_cap)
            .instances(1)
            .tables(4)
            .memories(1)
            .build();

        let mut store = Store::new(
            &engine_state.engine,
            SandboxStoreData {
                limits,
                stderr_buf: Vec::new(),
            },
        );
        store.limiter(|data| &mut data.limits);

        let timeout_ms = effective_timeout.as_millis().max(EPOCH_TICK_MS as u128);
        let deadline_ticks = timeout_ms
            .div_ceil(EPOCH_TICK_MS as u128)
            .min(u64::MAX as u128) as u64;
        store.set_epoch_deadline(deadline_ticks.max(1));

        let mut linker = Linker::new(&engine_state.engine);
        register_minimal_wasi_p1(&mut linker)?;

        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(|e| map_wasm_error(e, "instantiation"))?;

        // Initialize WASI reactor runtime if `_initialize` is exported.
        if let Ok(init_fn) = instance.get_typed_func::<(), ()>(&mut store, "_initialize") {
            init_fn
                .call(&mut store, ())
                .map_err(|e| map_wasm_error(e, "_initialize"))?;
        }

        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| SandboxError::WasmRuntime("WASI module missing memory export".into()))?;
        let alloc_fn = instance
            .get_typed_func::<u32, u32>(&mut store, "xcad_alloc")
            .map_err(|e| SandboxError::WasmRuntime(format!("missing xcad_alloc: {e}")))?;
        let free_fn = instance
            .get_typed_func::<u32, ()>(&mut store, "xcad_free")
            .map_err(|e| SandboxError::WasmRuntime(format!("missing xcad_free: {e}")))?;
        let parse_fn = instance
            .get_typed_func::<(u32, u32, u32, u32), i32>(&mut store, "xcad_parse_dwg")
            .map_err(|e| SandboxError::WasmRuntime(format!("missing xcad_parse_dwg: {e}")))?;

        let dwg_len = u32::try_from(dwg_bytes.len())
            .map_err(|_| SandboxError::MalformedInput("DWG input exceeds 4 GiB".into()))?;
        // Allocate `dwg_len + 1` with trailing NUL guard byte expected by LibreDWG (`dwg.c:386`).
        let alloc_len = dwg_len
            .checked_add(1)
            .ok_or_else(|| SandboxError::MalformedInput("DWG input size overflow".into()))?;
        let in_ptr = alloc_fn
            .call(&mut store, alloc_len)
            .map_err(|e| map_wasm_error(e, "xcad_alloc(input)"))?;
        if in_ptr == 0 {
            return Err(SandboxError::MemoryLimitExceeded(
                "WASI sandbox refused input buffer allocation".into(),
            ));
        }

        let out_meta_ptr = alloc_fn
            .call(&mut store, 8)
            .map_err(|e| map_wasm_error(e, "xcad_alloc(meta)"))?;
        if out_meta_ptr == 0 {
            let _ = free_fn.call(&mut store, in_ptr);
            return Err(SandboxError::MemoryLimitExceeded(
                "WASI sandbox refused metadata allocation".into(),
            ));
        }

        memory
            .write(&mut store, in_ptr as usize, dwg_bytes)
            .map_err(|e| SandboxError::WasmRuntime(format!("failed writing DWG input: {e}")))?;
        memory
            .write(&mut store, (in_ptr as usize) + (dwg_len as usize), &[0u8])
            .map_err(|e| SandboxError::WasmRuntime(format!("failed writing NUL guard: {e}")))?;
        memory
            .write(&mut store, out_meta_ptr as usize, &[0u8; 8])
            .map_err(|e| SandboxError::WasmRuntime(format!("failed zeroing meta slots: {e}")))?;

        let rc = parse_fn
            .call(
                &mut store,
                (in_ptr, dwg_len, out_meta_ptr, out_meta_ptr + 4),
            )
            .map_err(|e| map_wasm_error(e, "xcad_parse_dwg"))?;

        let _ = free_fn.call(&mut store, in_ptr);

        let mut meta_bytes = [0u8; 8];
        memory
            .read(&store, out_meta_ptr as usize, &mut meta_bytes)
            .map_err(|e| SandboxError::WasmRuntime(format!("failed reading out metadata: {e}")))?;
        let _ = free_fn.call(&mut store, out_meta_ptr);

        let out_ptr =
            u32::from_le_bytes([meta_bytes[0], meta_bytes[1], meta_bytes[2], meta_bytes[3]]);
        let out_len =
            u32::from_le_bytes([meta_bytes[4], meta_bytes[5], meta_bytes[6], meta_bytes[7]]);

        if rc != 0 {
            if out_ptr != 0 {
                let _ = free_fn.call(&mut store, out_ptr);
            }
            return Err(SandboxError::MalformedInput(format!(
                "LibreDWG decoder returned error code 0x{rc:x}"
            )));
        }

        if out_ptr == 0 || out_len < 16 {
            return Err(SandboxError::MalformedInput(
                "WASI bridge returned empty XDW1 payload".into(),
            ));
        }

        let out_len_usize = out_len as usize;
        let out_ptr_usize = out_ptr as usize;
        let mem_size = memory.data_size(&store);
        if out_len_usize > MAX_XDW_HOST_BYTES
            || out_ptr_usize
                .checked_add(out_len_usize)
                .is_none_or(|end| end > mem_size)
        {
            let _ = free_fn.call(&mut store, out_ptr);
            return Err(SandboxError::MemoryLimitExceeded(format!(
                "WASI output ({out_len_usize} B at 0x{out_ptr_usize:x}) exceeds host/linear memory bounds ({mem_size} B)"
            )));
        }

        let mut xdw_buf = vec![0u8; out_len_usize];
        memory
            .read(&store, out_ptr_usize, &mut xdw_buf)
            .map_err(|e| SandboxError::WasmRuntime(format!("failed reading XDW1 output: {e}")))?;
        let _ = free_fn.call(&mut store, out_ptr);
        Ok(xdw_buf)
    }

    /// Parses binary DWG bytes inside an isolated Wasmtime WASI instance with
    /// memory limit and epoch timeout fuse.
    pub fn parse_dwg_bytes(&self, dwg_bytes: &[u8]) -> Result<CadDocument, SandboxError> {
        let xdw_buf = self.parse_dwg_to_xdw_stream(dwg_bytes)?;
        let dwg_ver_str = core::str::from_utf8(&dwg_bytes[0..6])
            .unwrap_or("AC1015")
            .to_string();
        decode_xdw1_stream(&xdw_buf, &dwg_ver_str)
    }
}

fn register_minimal_wasi_p1(linker: &mut Linker<SandboxStoreData>) -> Result<(), SandboxError> {
    // Minimal zero-capability WASI Preview 1 host imports:
    // 1. `clock_time_get(id: i32, precision: i64, out_ptr: i32) -> i32`
    linker
        .func_wrap(
            "wasi_snapshot_preview1",
            "clock_time_get",
            |mut caller: Caller<'_, SandboxStoreData>, _id: i32, _prec: i64, out_ptr: i32| -> i32 {
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0);
                if let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) {
                    if mem
                        .write(&mut caller, (out_ptr as u32) as usize, &nanos.to_le_bytes())
                        .is_ok()
                    {
                        return 0; // ESUCCESS
                    }
                }
                21 // EFAULT
            },
        )
        .map_err(|e| SandboxError::WasmRuntime(format!("failed linking clock_time_get: {e}")))?;

    // 2. `fd_write(fd: i32, iovs_ptr: i32, iovs_len: i32, nwritten_ptr: i32) -> i32`
    linker
        .func_wrap(
            "wasi_snapshot_preview1",
            "fd_write",
            |mut caller: Caller<'_, SandboxStoreData>,
             fd: i32,
             iovs_ptr: i32,
             iovs_len: i32,
             nwritten_ptr: i32|
             -> i32 {
                if fd != 1 && fd != 2 {
                    return 8; // EBADF (no arbitrary fd writes allowed)
                }
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return 21;
                };
                let count = (iovs_len.max(0) as usize).min(64);
                let iovs_base = (iovs_ptr as u32) as usize;
                let mut total_written: u32 = 0;
                for idx in 0..count {
                    let mut iov = [0u8; 8];
                    let off = iovs_base.saturating_add(idx * 8);
                    if mem.read(&caller, off, &mut iov).is_err() {
                        return 21;
                    }
                    let buf_ptr = u32::from_le_bytes([iov[0], iov[1], iov[2], iov[3]]) as usize;
                    let buf_len = u32::from_le_bytes([iov[4], iov[5], iov[6], iov[7]]) as usize;
                    let capture = buf_len.min(4096);
                    if capture > 0 && caller.data().stderr_buf.len() < 4096 {
                        let mut tmp = vec![0u8; capture];
                        if mem.read(&caller, buf_ptr, &mut tmp).is_ok() {
                            let rem = 4096 - caller.data().stderr_buf.len();
                            caller
                                .data_mut()
                                .stderr_buf
                                .extend_from_slice(&tmp[..capture.min(rem)]);
                        }
                    }
                    total_written = total_written.saturating_add(buf_len as u32);
                }
                let _ = mem.write(
                    &mut caller,
                    (nwritten_ptr as u32) as usize,
                    &total_written.to_le_bytes(),
                );
                0
            },
        )
        .map_err(|e| SandboxError::WasmRuntime(format!("failed linking fd_write: {e}")))?;

    Ok(())
}

fn map_wasm_error(err: wasmtime::Error, stage: &str) -> SandboxError {
    if let Some(trap) = err.downcast_ref::<Trap>() {
        if *trap == Trap::Interrupt {
            return SandboxError::Timeout(format!(
                "DWG WASI sandbox timed out during {stage} (epoch deadline reached)"
            ));
        }
    }
    let msg = format!("{err}");
    if msg.to_ascii_lowercase().contains("memory") && msg.to_ascii_lowercase().contains("limit") {
        return SandboxError::MemoryLimitExceeded(format!("{stage}: {msg}"));
    }
    SandboxError::WasmRuntime(format!("{stage}: {msg}"))
}

struct XdwReader<'a> {
    data: &'a [u8],
    pos: usize,
    legacy_encoding: &'static Encoding,
}

impl<'a> XdwReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            legacy_encoding: WINDOWS_1252,
        }
    }

    fn remaining_bytes(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn bounded_capacity(&self, count: u32, min_item_bytes: usize) -> usize {
        let max_by_stream = self.remaining_bytes() / min_item_bytes.max(1);
        (count as usize).min(max_by_stream).min(MAX_XDW_PREALLOC)
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], SandboxError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| SandboxError::MalformedInput("XDW1 offset overflow".into()))?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| SandboxError::MalformedInput("truncated XDW1 stream".into()))?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, SandboxError> {
        Ok(self.read_exact(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, SandboxError> {
        let b = self.read_exact(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn i16(&mut self) -> Result<i16, SandboxError> {
        Ok(self.u16()? as i16)
    }

    fn u32(&mut self) -> Result<u32, SandboxError> {
        let b = self.read_exact(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, SandboxError> {
        let b = self.read_exact(8)?;
        Ok(u64::from_le_bytes(b.try_into().unwrap()))
    }

    fn f64(&mut self) -> Result<f64, SandboxError> {
        let bits = self.u64()?;
        let v = f64::from_bits(bits);
        Ok(if v.is_finite() { v } else { 0.0 })
    }

    fn read_string(&mut self) -> Result<String, SandboxError> {
        let enc_tag = self.u8()?;
        let len = self.u32()? as usize;
        let raw = self.read_exact(len)?;
        if raw.is_empty() {
            return Ok(String::new());
        }
        if enc_tag == 1 {
            Ok(String::from_utf8_lossy(raw).into_owned())
        } else {
            let (decoded, _, _) = self.legacy_encoding.decode(raw);
            Ok(decoded.into_owned())
        }
    }

    fn read_blob(&mut self, max_len: usize) -> Result<Vec<u8>, SandboxError> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err(SandboxError::MalformedInput(format!(
                "XDW1 binary blob length {len} exceeds cap {max_len}"
            )));
        }
        Ok(self.read_exact(len)?.to_vec())
    }
}

/// Locates the R2007+ string sub-stream `(has_string_stream, str_start_bit, str_end_bit)`
/// inside an MSB-first DWG custom/proxy entity bitstream.
#[must_use]
pub fn locate_r2007_string_stream(
    bits: &[u8],
    num_bits: u32,
    allow_proxy_trailer: bool,
) -> (bool, u32, u32) {
    fn get_bit(buf: &[u8], pos: u32) -> u8 {
        let byte_idx = (pos >> 3) as usize;
        buf.get(byte_idx).map_or(0, |&b| (b >> (7 - (pos & 7))) & 1)
    }

    fn get_u16_le(buf: &[u8], bit_pos: u32) -> u16 {
        let mut lo = 0u8;
        let mut hi = 0u8;
        for i in 0..8u32 {
            lo = (lo << 1) | get_bit(buf, bit_pos + i);
        }
        for i in 0..8u32 {
            hi = (hi << 1) | get_bit(buf, bit_pos + 8 + i);
        }
        u16::from(lo) | (u16::from(hi) << 8)
    }

    fn try_probe(buf: &[u8], flag_pos: u32) -> Option<(u32, u32)> {
        if flag_pos < 16 || get_bit(buf, flag_pos) == 0 {
            return None;
        }
        let mut size_start = flag_pos - 16;
        let lo = get_u16_le(buf, size_start);
        let mut total_bits = u32::from(lo & 0x7FFF);
        if (lo & 0x8000) != 0 {
            if size_start < 16 {
                return None;
            }
            size_start -= 16;
            let hi = get_u16_le(buf, size_start);
            total_bits |= u32::from(hi & 0x7FFF) << 15;
        }
        if total_bits == 0 || total_bits > size_start {
            return None;
        }
        Some((size_start - total_bits, size_start))
    }

    if bits.is_empty() || num_bits == 0 || (num_bits as usize) > bits.len().saturating_mul(8) {
        return (false, 0, 0);
    }
    if let Some((start, end)) = try_probe(bits, num_bits - 1) {
        return (true, start, end);
    }
    if allow_proxy_trailer && num_bits > 6 {
        if let Some((start, end)) = try_probe(bits, num_bits - 6) {
            return (true, start, end);
        }
    }
    (false, 0, 0)
}

/// Common entity header flags controlling leading handles in a DWG handle stream
/// (matches `common_entity_handle_data.spec` exactly).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommonEntityHandleFlags {
    /// Numeric DWG version code (`21=R14, 23=R2000, 25=R2004, 27=R2007, 29=R2010, 31=R2013, 33=R2018+`).
    pub dwg_version_code: u16,
    pub entmode: u8,
    pub num_reactors: u32,
    pub is_xdic_missing: bool,
    pub isbylayerlt: bool,
    pub nolinks: bool,
    pub color_flag: u16,
    pub ltype_flags: u8,
    pub material_flags: u8,
    pub shadow_flags: u8,
    pub plotstyle_flags: u8,
    pub has_full_visualstyle: bool,
    pub has_face_visualstyle: bool,
    pub has_edge_visualstyle: bool,
}

/// Counts leading common entity handles preceding custom entity handles in a DWG handle stream.
#[must_use]
pub fn count_common_entity_handles(f: &CommonEntityHandleFlags) -> usize {
    let mut skip = 0usize;
    if f.entmode == 0 {
        skip += 1;
    }
    skip += (f.num_reactors as usize).min(100_000);
    if !f.is_xdic_missing {
        skip += 1;
    }
    if f.dwg_version_code <= 21 {
        skip += 1; // layer
        if !f.isbylayerlt {
            skip += 1; // ltype
        }
    }
    if f.dwg_version_code <= 23 && !f.nolinks {
        skip += 2; // prev_entity, next_entity
    }
    if f.dwg_version_code >= 25 && (f.color_flag & 0x40) != 0 {
        skip += 1; // color.handle
    }
    if f.dwg_version_code >= 23 {
        skip += 1; // layer
        if f.ltype_flags == 3 {
            skip += 1; // ltype
        }
    }
    if f.dwg_version_code >= 27 {
        if f.material_flags == 3 {
            skip += 1; // material
        }
        if f.shadow_flags == 3 {
            skip += 1; // shadow
        }
    }
    if f.dwg_version_code >= 23 && f.plotstyle_flags == 3 {
        skip += 1; // plotstyle
    }
    if f.dwg_version_code >= 29 {
        if f.has_full_visualstyle {
            skip += 1;
        }
        if f.has_face_visualstyle {
            skip += 1;
        }
        if f.has_edge_visualstyle {
            skip += 1;
        }
    }
    skip
}

/// Skips the leading common entity handles inside an `UNKNOWN_ENT` raw handle bit-range
/// `[hdl_start_bit..total_bits)` and resolves the remaining custom handles to 64-bit absolute
/// handles (preserving `0` null slots).
#[must_use]
pub fn extract_unknown_entity_custom_handles(
    bits: &[u8],
    hdl_start_bit: usize,
    total_bits: usize,
    obj_handle: u64,
    flags: &CommonEntityHandleFlags,
) -> Vec<u64> {
    fn read_bits_u8(buf: &[u8], bit_pos: &mut usize, count: usize) -> Option<u8> {
        let mut out = 0u8;
        for _ in 0..count {
            let byte = *buf.get(*bit_pos >> 3)?;
            let b = (byte >> (7 - (*bit_pos & 7))) & 1;
            out = (out << 1) | b;
            *bit_pos += 1;
        }
        Some(out)
    }

    fn read_dwg_handle(
        buf: &[u8],
        bit_pos: &mut usize,
        limit_bits: usize,
    ) -> Option<(u8, u8, u64)> {
        if bit_pos.saturating_add(8) > limit_bits {
            return None;
        }
        let code = read_bits_u8(buf, bit_pos, 4)?;
        let size = read_bits_u8(buf, bit_pos, 4)?;
        if size > 8 || bit_pos.saturating_add(usize::from(size) * 8) > limit_bits {
            return None;
        }
        let mut val = 0u64;
        for _ in 0..size {
            let b = read_bits_u8(buf, bit_pos, 8)?;
            val = (val << 8) | u64::from(b);
        }
        Some((code, size, val))
    }

    let limit_bits = total_bits.min(bits.len().saturating_mul(8));
    if hdl_start_bit >= limit_bits {
        return Vec::new();
    }
    let mut pos = hdl_start_bit;
    let skip_common = count_common_entity_handles(flags);
    for _ in 0..skip_common {
        if read_dwg_handle(bits, &mut pos, limit_bits).is_none() {
            return Vec::new();
        }
    }

    let mut out = Vec::new();
    while pos.saturating_add(8) <= limit_bits && out.len() < 65_536 {
        let Some((code, size, val)) = read_dwg_handle(bits, &mut pos, limit_bits) else {
            break;
        };
        let abs = if size == 0 && code < 6 {
            0
        } else {
            match code {
                6 => obj_handle.saturating_add(1),
                8 => obj_handle.saturating_sub(1),
                10 => obj_handle.saturating_add(val),
                12 => obj_handle.saturating_sub(val),
                _ => val,
            }
        };
        out.push(abs);
    }
    out
}

/// Decodes an `XDW1` binary stream (v4 or v5) produced by the WASI bridge into a `CadDocument`.
pub fn decode_xdw1_stream(bytes: &[u8], dwg_ver_str: &str) -> Result<CadDocument, SandboxError> {
    let mut r = XdwReader::new(bytes);
    let magic = r.read_exact(4)?;
    if magic != XDW_MAGIC {
        return Err(SandboxError::MalformedInput("invalid XDW1 magic".into()));
    }
    let version = r.u16()?;
    if !(XDW_MIN_VERSION..=XDW_VERSION).contains(&version) {
        return Err(SandboxError::MalformedInput(format!(
            "unsupported XDW1 version {version}"
        )));
    }
    let _dwg_ver_enum = r.u16()?;
    let cp_num = r.u16()?;
    let _is_r2007 = r.u8()?;
    let psltscale = r.u8()? != 0;
    let measurement = r.u8()?;
    let _reserved = r.u8()?;
    let ins_units = r.u16()?;
    let ltscale = r.f64()?;
    let extmin = [r.f64()?, r.f64()?, r.f64()?];
    let extmax = [r.f64()?, r.f64()?, r.f64()?];
    let dwgcodepage_str = r.read_string()?;

    let (mirrtext, xclipframe, attmode, pextmin, pextmax) = if version >= 5 {
        let mt = if r.u8()? != 0 { 1u8 } else { 0u8 };
        let xcf = r.u8()?;
        let am = r.u8()?.min(2);
        let pmin = [r.f64()?, r.f64()?, r.f64()?];
        let pmax = [r.f64()?, r.f64()?, r.f64()?];
        let valid_pext = pmin.iter().all(|v| v.is_finite())
            && pmax.iter().all(|v| v.is_finite())
            && pmax[0] >= pmin[0]
            && pmax[1] >= pmin[1]
            && pmax[2] >= pmin[2]
            && pmin[0].abs() < 1.0e19
            && pmax[0].abs() < 1.0e19;
        if valid_pext {
            (mt, xcf, am, Some(pmin), Some(pmax))
        } else {
            (mt, xcf, am, None, None)
        }
    } else {
        (0u8, 0u8, 1u8, None, None)
    };

    // Select host-side legacy codepage decoder (e.g. ANSI_936 / codepage 30 -> GB18030).
    let legacy_enc = if !dwgcodepage_str.trim().is_empty() {
        encoding_from_dwgcodepage(&dwgcodepage_str)
    } else {
        encoding_from_dwg_codepage_num(cp_num)
    };
    r.legacy_encoding = legacy_enc;

    let mut doc = CadDocument::new("dwg");
    doc.layers.clear();
    doc.styles.clear();
    doc.header.version = dwg_ver_str.to_string();
    doc.header.codepage = if dwgcodepage_str.is_empty() {
        format!("CP_{cp_num}")
    } else {
        dwgcodepage_str
    };
    doc.header.ltscale = if ltscale > 0.0 { ltscale } else { 1.0 };
    doc.header.psltscale = psltscale;
    doc.header.ins_units = ins_units;
    doc.header.measurement = measurement;
    doc.header.extmin = extmin;
    doc.header.extmax = extmax;
    doc.header.mirrtext = mirrtext;
    doc.header.xclipframe = xclipframe;
    doc.header.attmode = attmode;
    doc.header.pextmin = pextmin;
    doc.header.pextmax = pextmax;

    // 1. Layers
    let num_layers = r.u32()?;
    for _ in 0..num_layers {
        let handle = r.u64()?;
        let name = r.read_string()?;
        let flags = r.u16()?;
        let aci = r.i16()?;
        let true_rgb_raw = r.u32()?;
        let linewt = r.i16()?;
        let linetype = r.read_string()?;
        let true_rgb = if (true_rgb_raw & 0x0100_0000) != 0 {
            Some(true_rgb_raw & 0x00FF_FFFF)
        } else {
            None
        };
        if !name.is_empty() {
            if handle != 0 {
                doc.layer_handle_names.insert(handle, name.clone());
            }
            doc.layers.push(CadLayer {
                name,
                visible: (flags & 1) == 0,
                frozen: (flags & 2) != 0,
                locked: (flags & 4) != 0,
                plottable: (flags & 8) != 0,
                color: CadColor::from_cad_values(aci, true_rgb),
                lineweight: CadLineweight::from_hundredths_mm(linewt),
                linetype: if linetype.is_empty() {
                    "CONTINUOUS".to_string()
                } else {
                    linetype
                },
            });
        }
    }
    if !doc.layers.iter().any(|l| l.name.eq_ignore_ascii_case("0")) {
        doc.layers.insert(0, CadLayer::default());
    }

    // 2. Linetypes
    let num_ltypes = r.u32()?;
    for _ in 0..num_ltypes {
        let _handle = r.u64()?;
        let name = r.read_string()?;
        let pattern_length = r.f64()?.abs();
        let num_dashes = r.u32()?;
        let mut elements = Vec::with_capacity(r.bounded_capacity(num_dashes, 10));
        let mut complex_elements: Vec<Option<CadComplexLinetypeElement>> = if version >= 5 {
            Vec::with_capacity(r.bounded_capacity(num_dashes, 11))
        } else {
            Vec::new()
        };
        let mut has_any_complex = false;
        for _ in 0..num_dashes {
            let length = r.f64()?;
            let complex_flag = r.u16()?;
            elements.push(CadLinetypeElement {
                length,
                complex_flag,
            });
            if version >= 5 {
                let has_complex = r.u8()? != 0;
                if has_complex {
                    let shape_number = r.u16()?;
                    let style_name = r.read_string()?;
                    let scale = r.f64()?;
                    let rotation_rad = r.f64()?;
                    let offset_x = r.f64()?;
                    let offset_y = r.f64()?;
                    let text = r.read_string()?;
                    has_any_complex = true;
                    complex_elements.push(Some(CadComplexLinetypeElement {
                        shape_number,
                        style_name,
                        scale: if scale > 0.0 { scale } else { 1.0 },
                        rotation_rad,
                        offset_x,
                        offset_y,
                        text,
                    }));
                } else {
                    complex_elements.push(None);
                }
            }
        }
        if !name.is_empty() {
            if has_any_complex {
                doc.linetype_complex_elements
                    .insert(name.to_ascii_uppercase(), complex_elements);
            }
            doc.linetypes.push(CadLinetype {
                name,
                pattern_length,
                elements,
            });
        }
    }

    // 3. Text styles
    let num_styles = r.u32()?;
    for _ in 0..num_styles {
        let handle = r.u64()?;
        let name = r.read_string()?;
        let font_file = r.read_string()?;
        let bigfont_file = r.read_string()?;
        let width_factor = r.f64()?;
        let oblique_rad = r.f64()?;
        let (fixed_height, ttf_family) = if version >= 5 {
            let fh = r.f64()?.max(0.0);
            let fam = r.read_string()?.trim().to_string();
            (fh, fam)
        } else {
            (0.0, String::new())
        };
        if !name.is_empty() {
            if handle != 0 {
                doc.style_handle_names.insert(handle, name.clone());
            }
            if fixed_height > 0.0 || !ttf_family.is_empty() {
                doc.style_meta.insert(
                    name.to_ascii_uppercase(),
                    CadTextStyleMeta {
                        fixed_height,
                        ttf_family,
                    },
                );
            }
            doc.styles.push(CadTextStyle {
                name,
                font_file,
                bigfont_file,
                width_factor: if width_factor > 0.0 {
                    width_factor
                } else {
                    1.0
                },
                oblique_rad,
            });
        }
    }
    if !doc
        .styles
        .iter()
        .any(|s| s.name.eq_ignore_ascii_case("Standard"))
    {
        doc.styles.insert(0, CadTextStyle::default());
    }

    // 4. 0-based Layer & Linetype symbol table order (XDW v4)
    let num_layer_order = r.u32()?;
    doc.layer_table_order = Vec::with_capacity(r.bounded_capacity(num_layer_order, 5));
    for _ in 0..num_layer_order {
        let name = r.read_string()?;
        doc.layer_table_order.push(if name.is_empty() {
            "0".to_string()
        } else {
            name
        });
    }
    if doc.layer_table_order.is_empty() {
        doc.layer_table_order = doc.layers.iter().map(|l| l.name.clone()).collect();
    }

    let num_ltype_order = r.u32()?;
    doc.linetype_table_order = Vec::with_capacity(r.bounded_capacity(num_ltype_order, 5));
    for _ in 0..num_ltype_order {
        let name = r.read_string()?;
        doc.linetype_table_order.push(if name.is_empty() {
            "BYLAYER".to_string()
        } else {
            name
        });
    }
    if doc.linetype_table_order.is_empty() {
        doc.linetype_table_order.push("BYBLOCK".to_string());
        doc.linetype_table_order.push("BYLAYER".to_string());
        for lt in &doc.linetypes {
            if !lt.name.eq_ignore_ascii_case("BYBLOCK") && !lt.name.eq_ignore_ascii_case("BYLAYER")
            {
                doc.linetype_table_order.push(lt.name.clone());
            }
        }
    }

    // 5. IMAGEDEF dictionary (handle -> file_path) (XDW v4)
    let num_image_defs = r.u32()?;
    for _ in 0..num_image_defs {
        let handle = r.u64()?;
        let file_path = r.read_string()?;
        if handle != 0 {
            doc.image_defs.insert(handle, file_path);
        }
    }

    // 6. Blocks & Layouts
    let num_blocks = r.u32()?;
    for _ in 0..num_blocks {
        let handle = r.u64()?;
        let blk_name = r.read_string()?;
        let base_pt = [r.f64()?, r.f64()?, r.f64()?];
        let is_layout = r.u8()? != 0;
        let layout_name = r.read_string()?;
        let is_paper = r.u8()? != 0;
        let tab_order = r.i16()?;
        let num_entities = r.u32()?;

        if handle != 0 && !blk_name.is_empty() {
            doc.block_handle_names.insert(handle, blk_name.clone());
        }

        let mut entities = Vec::with_capacity(r.bounded_capacity(num_entities, 32));
        for _ in 0..num_entities {
            if let Some(ent) = read_xdw_entity(
                &mut r,
                version,
                is_paper,
                &blk_name,
                0,
                &mut doc.polyline_vertex_widths,
            )? {
                entities.push(ent);
            }
        }

        let is_model_block = blk_name.eq_ignore_ascii_case("*Model_Space");
        let is_paper_block = blk_name.to_ascii_uppercase().starts_with("*PAPER_SPACE");
        if is_layout || is_model_block || is_paper_block {
            let final_name = if !layout_name.is_empty() {
                layout_name
            } else if is_model_block {
                "Model".to_string()
            } else {
                blk_name.clone()
            };
            let paper_flag = if is_model_block {
                false
            } else {
                is_paper || is_paper_block
            };
            doc.layouts.push(CadLayout {
                name: final_name,
                block_name: blk_name.clone(),
                is_paper: paper_flag,
                tab_order: if is_model_block { 0 } else { tab_order.max(1) },
                entities: entities.clone(),
            });
        }

        if !blk_name.is_empty() {
            doc.blocks.insert(
                blk_name.clone(),
                CadBlock {
                    name: blk_name,
                    base_pt,
                    entities,
                },
            );
        }
    }

    // 7. INSERT / MINSERT spatial filters (XDW v5)
    if version >= 5 {
        const MAX_TOTAL_SPATIAL_FILTER_VERTS: usize = 250_000;
        let num_sf = r.u32()?;
        let mut total_sf_verts: usize = 0;
        for _ in 0..num_sf {
            let ins_handle = r.u64()?;
            let clip_enabled = r.u8()? != 0;
            let inverted = r.u8()? != 0;
            let num_pts = r.u32()?;
            let next_total = total_sf_verts.saturating_add(num_pts as usize);
            if next_total > MAX_TOTAL_SPATIAL_FILTER_VERTS {
                break;
            }
            let mut boundary = Vec::with_capacity(r.bounded_capacity(num_pts, 16));
            for _ in 0..num_pts {
                boundary.push([r.f64()?, r.f64()?]);
            }
            let mut inv_orig_blk_row12 = [0.0f64; 12];
            for slot in &mut inv_orig_blk_row12 {
                *slot = r.f64()?;
            }
            let mut to_clip_row12 = [0.0f64; 12];
            for slot in &mut to_clip_row12 {
                *slot = r.f64()?;
            }
            if ins_handle != 0 {
                total_sf_verts = next_total;
                doc.insert_spatial_filters.insert(
                    ins_handle,
                    CadSpatialFilter {
                        boundary,
                        clip_enabled,
                        inverted,
                        inv_orig_blk_row12,
                        to_clip_row12,
                    },
                );
            }
        }
    }

    doc.layouts.sort_by_key(|l| (l.is_paper, l.tab_order));
    if doc.layouts.is_empty() {
        doc.layouts.push(CadLayout {
            name: "Model".to_string(),
            block_name: "*Model_Space".to_string(),
            is_paper: false,
            tab_order: 0,
            entities: Vec::new(),
        });
    }

    crate::aec::expand_document_custom_entities(&mut doc);
    Ok(doc)
}

fn read_xdw_entity(
    r: &mut XdwReader<'_>,
    version: u16,
    in_paper_space: bool,
    owner_block: &str,
    depth: u8,
    polyline_vertex_widths: &mut std::collections::BTreeMap<u64, Vec<[f64; 2]>>,
) -> Result<Option<CadEntity>, SandboxError> {
    if depth > 4 {
        return Err(SandboxError::MalformedInput(
            "XDW1 nested entity depth exceeded".into(),
        ));
    }
    let kind_code = r.u8()?;
    let handle = r.u64()?;
    let layer = r.read_string()?;
    let linetype = r.read_string()?;
    let aci = r.i16()?;
    let true_rgb_raw = r.u32()?;
    let alpha = r.u8()?;
    let linewt = r.i16()?;
    let ltscale = r.f64()?;
    let invisible = r.u8()? != 0;
    let extrusion = [r.f64()?, r.f64()?, r.f64()?];

    let true_rgb = if (true_rgb_raw & 0x0100_0000) != 0 {
        Some(true_rgb_raw & 0x00FF_FFFF)
    } else {
        None
    };

    let mut common = CadEntityCommon {
        handle,
        layer: if layer.is_empty() {
            "0".to_string()
        } else {
            layer
        },
        linetype: if linetype.is_empty() {
            "BYLAYER".to_string()
        } else {
            linetype
        },
        color: CadColor::from_cad_values(aci, true_rgb),
        alpha,
        alpha_by_block: false,
        lineweight: CadLineweight::from_hundredths_mm(linewt),
        ltscale: if ltscale > 0.0 { ltscale } else { 1.0 },
        invisible,
        extrusion,
        in_paper_space,
        owner_block: owner_block.to_string(),
        owner_handle: None,
        layout_name: String::new(),
        hatch_pattern_transform: None,
    };

    let kind = match kind_code {
        1 => CadEntityKind::Line {
            start: [r.f64()?, r.f64()?, r.f64()?],
            end: [r.f64()?, r.f64()?, r.f64()?],
        },
        2 => {
            // DWG LWPOLYLINE: 0x200 closed flag, 0x100 plinegen flag.
            let flag = r.u16()?;
            let elevation = r.f64()?;
            let const_width = r.f64()?;
            let n = r.u32()?;
            let mut vertices = Vec::with_capacity(r.bounded_capacity(n, 24));
            for _ in 0..n {
                vertices.push(CadPolylineVertex {
                    x: r.f64()?,
                    y: r.f64()?,
                    bulge: r.f64()?,
                });
            }
            if version >= 5 {
                let has_widths = r.u8()? != 0;
                if has_widths {
                    let mut widths = Vec::with_capacity(r.bounded_capacity(n, 16));
                    for _ in 0..n {
                        widths.push([r.f64()?.max(0.0), r.f64()?.max(0.0)]);
                    }
                    if handle != 0 && widths.iter().any(|w| w[0] > 0.0 || w[1] > 0.0) {
                        polyline_vertex_widths.insert(handle, widths);
                    }
                }
            }
            let (closed, plinegen) = CadDocument::decode_dwg_lwpolyline_flags(flag);
            CadEntityKind::LwPolyline {
                closed,
                plinegen,
                elevation,
                const_width,
                vertices,
            }
        }
        3 => {
            // POLYLINE_2D: bit 0 = closed, bit 7 = plinegen
            let flag = r.u16()?;
            let elevation = r.f64()?;
            let n = r.u32()?;
            let mut vertices = Vec::with_capacity(r.bounded_capacity(n, 24));
            for _ in 0..n {
                vertices.push(CadPolylineVertex {
                    x: r.f64()?,
                    y: r.f64()?,
                    bulge: r.f64()?,
                });
            }
            if version >= 5 {
                let has_widths = r.u8()? != 0;
                if has_widths {
                    let mut widths = Vec::with_capacity(r.bounded_capacity(n, 16));
                    for _ in 0..n {
                        widths.push([r.f64()?.max(0.0), r.f64()?.max(0.0)]);
                    }
                    if handle != 0 && widths.iter().any(|w| w[0] > 0.0 || w[1] > 0.0) {
                        polyline_vertex_widths.insert(handle, widths);
                    }
                }
            }
            CadEntityKind::LwPolyline {
                closed: (flag & 0x01) != 0,
                plinegen: (flag & 0x80) != 0,
                elevation,
                const_width: 0.0,
                vertices,
            }
        }
        4 => CadEntityKind::Circle {
            center: [r.f64()?, r.f64()?, r.f64()?],
            radius: r.f64()?.abs(),
        },
        5 => CadEntityKind::Arc {
            center: [r.f64()?, r.f64()?, r.f64()?],
            radius: r.f64()?.abs(),
            start_angle_rad: r.f64()?,
            end_angle_rad: r.f64()?,
        },
        6 => CadEntityKind::Ellipse {
            center: [r.f64()?, r.f64()?, r.f64()?],
            major_axis: [r.f64()?, r.f64()?, r.f64()?],
            axis_ratio: r.f64()?,
            start_param: r.f64()?,
            end_param: r.f64()?,
        },
        7 => {
            let degree = r.u16()?;
            let closed = r.u8()? != 0;
            let nk = r.u32()?;
            let mut knots = Vec::with_capacity(r.bounded_capacity(nk, 8));
            for _ in 0..nk {
                knots.push(r.f64()?);
            }
            let nc = r.u32()?;
            let mut control_points = Vec::with_capacity(r.bounded_capacity(nc, 32));
            for _ in 0..nc {
                control_points.push([r.f64()?, r.f64()?, r.f64()?, r.f64()?]);
            }
            let nf = r.u32()?;
            let mut fit_points = Vec::with_capacity(r.bounded_capacity(nf, 24));
            for _ in 0..nf {
                fit_points.push([r.f64()?, r.f64()?, r.f64()?]);
            }
            CadEntityKind::Spline {
                degree,
                closed,
                knots,
                control_points,
                fit_points,
            }
        }
        8 => {
            let ix = r.f64()?;
            let iy = r.f64()?;
            let ax = r.f64()?;
            let ay = r.f64()?;
            let elev = r.f64()?;
            let height = r.f64()?;
            let rotation_rad = r.f64()?;
            let width_factor = r.f64()?;
            let oblique_rad = r.f64()?;
            let horiz_align = r.u16()?;
            let vert_align = r.u16()?;
            let style = r.read_string()?;
            let raw_text = r.read_string()?;
            CadEntityKind::Text {
                ins_pt: [ix, iy, elev],
                align_pt: [ax, ay],
                height: if height > 0.0 { height } else { 2.5 },
                rotation_rad,
                width_factor: if width_factor > 0.0 {
                    width_factor
                } else {
                    1.0
                },
                oblique_rad,
                horiz_align,
                vert_align,
                style,
                raw_text,
            }
        }
        9 => {
            let ins_pt = [r.f64()?, r.f64()?, r.f64()?];
            let x_axis_dir = [r.f64()?, r.f64()?, r.f64()?];
            let height = r.f64()?;
            let rect_width = r.f64()?;
            let attachment = r.u16()?;
            let style = r.read_string()?;
            let raw_text = r.read_string()?;
            CadEntityKind::MText {
                ins_pt,
                x_axis_dir,
                height: if height > 0.0 { height } else { 2.5 },
                rect_width: rect_width.max(0.0),
                attachment,
                style,
                raw_text,
            }
        }
        10 | 11 => {
            let block_name = r.read_string()?;
            let ins_pt = [r.f64()?, r.f64()?, r.f64()?];
            let scale = [r.f64()?, r.f64()?, r.f64()?];
            let rotation_rad = r.f64()?;
            let num_cols = r.u16()?.max(1);
            let num_rows = r.u16()?.max(1);
            let col_spacing = r.f64()?;
            let row_spacing = r.f64()?;
            let num_attribs = r.u32()?;
            let mut attribs = Vec::with_capacity(r.bounded_capacity(num_attribs, 32));
            for _ in 0..num_attribs {
                if let Some(attr) = read_xdw_entity(
                    r,
                    version,
                    in_paper_space,
                    owner_block,
                    depth + 1,
                    polyline_vertex_widths,
                )? {
                    attribs.push(attr);
                }
            }
            CadEntityKind::Insert {
                block_name,
                ins_pt,
                scale,
                rotation_rad,
                num_cols,
                num_rows,
                col_spacing,
                row_spacing,
                attribs,
            }
        }
        12 => {
            let elevation = r.f64()?;
            let c1 = [r.f64()?, r.f64()?];
            let c2 = [r.f64()?, r.f64()?];
            let c3 = [r.f64()?, r.f64()?];
            let c4 = [r.f64()?, r.f64()?];
            CadEntityKind::Solid {
                elevation,
                corners: [c1, c2, c3, c4],
            }
        }
        13 => {
            let is_solid = r.u8()? != 0;
            let elevation = r.f64()?;
            let pattern_name = r.read_string()?;
            let np = r.u32()?;
            let mut loops = Vec::with_capacity(r.bounded_capacity(np, 6));
            for _ in 0..np {
                let is_poly = r.u8()? != 0;
                let closed = r.u8()? != 0;
                let vertices = if is_poly {
                    let nv = r.u32()?;
                    let mut verts = Vec::with_capacity(r.bounded_capacity(nv, 24));
                    for _ in 0..nv {
                        verts.push(CadPolylineVertex {
                            x: r.f64()?,
                            y: r.f64()?,
                            bulge: r.f64()?,
                        });
                    }
                    verts
                } else {
                    let ne = r.u32()?;
                    let mut edges: Vec<Vec<CadPolylineVertex>> =
                        Vec::with_capacity(r.bounded_capacity(ne, 4));
                    for _ in 0..ne {
                        let nv = r.u32()?;
                        let mut edge_pts = Vec::with_capacity(r.bounded_capacity(nv, 16));
                        for _ in 0..nv {
                            edge_pts.push(CadPolylineVertex {
                                x: r.f64()?,
                                y: r.f64()?,
                                bulge: 0.0,
                            });
                        }
                        if !edge_pts.is_empty() {
                            edges.push(edge_pts);
                        }
                    }
                    chain_hatch_loop_edges(edges)
                };
                loops.push(CadHatchLoop { closed, vertices });
            }
            let hatch_style = r.u8()?;
            let pattern_type = r.u8()?;
            let double_flag = r.u8()? != 0;
            let pattern_angle_rad = r.f64()?;
            let scale_spacing = r.f64()?;
            let nd = r.u32()?;
            let mut def_lines = Vec::with_capacity(r.bounded_capacity(nd, 44));
            for _ in 0..nd {
                let angle_rad = r.f64()?;
                let base_pt = [r.f64()?, r.f64()?];
                let offset = [r.f64()?, r.f64()?];
                let ndash = r.u32()?;
                let mut dashes = Vec::with_capacity(r.bounded_capacity(ndash, 8));
                for _ in 0..ndash {
                    dashes.push(r.f64()?);
                }
                def_lines.push(CadHatchDefLine {
                    angle_rad,
                    base_pt,
                    offset,
                    dashes,
                });
            }
            finalize_user_defined_hatch_deflines(
                is_solid,
                pattern_type,
                double_flag,
                pattern_angle_rad,
                scale_spacing,
                &mut def_lines,
            );
            if !is_solid && def_lines.is_empty() {
                common.hatch_pattern_transform = Some((scale_spacing, pattern_angle_rad));
            }
            CadEntityKind::Hatch {
                is_solid,
                hatch_style: if hatch_style <= 2 { hatch_style } else { 0 },
                elevation,
                pattern_name,
                loops,
                def_lines,
            }
        }
        14 => {
            let pt0 = [r.f64()?, r.f64()?, r.f64()?];
            let uvec = [r.f64()?, r.f64()?, r.f64()?];
            let vvec = [r.f64()?, r.f64()?, r.f64()?];
            let _img_sz = [r.f64()?, r.f64()?];
            let clip_type = r.u16()?;
            let nv = r.u32()?;
            let mut raw_verts = Vec::with_capacity(r.bounded_capacity(nv, 16));
            for _ in 0..nv {
                raw_verts.push([r.f64()?, r.f64()?]);
            }
            let verts = if clip_type == 1 && raw_verts.len() == 2 {
                let a = raw_verts[0];
                let b = raw_verts[1];
                vec![[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]]
            } else {
                raw_verts
            };
            let boundary = verts
                .into_iter()
                .map(|cv| {
                    let ux = cv[0] + 0.5;
                    let vy = 0.5 - cv[1];
                    [
                        pt0[0] + ux * uvec[0] + vy * vvec[0],
                        pt0[1] + ux * uvec[1] + vy * vvec[1],
                    ]
                })
                .collect();
            CadEntityKind::Wipeout {
                boundary,
                elevation: pt0[2],
            }
        }
        15 => {
            let id = r.i16()?;
            let on_off = r.i16()?;
            let status_flags = r.u32()?;
            let cx = r.f64()?;
            let cy = r.f64()?;
            let _cz = r.f64()?;
            let width = r.f64()?.abs();
            let height = r.f64()?.abs();
            let model_target = [r.f64()?, r.f64()?, r.f64()?];
            let view_dir = [r.f64()?, r.f64()?, r.f64()?];
            let view_center_dcs = [r.f64()?, r.f64()?];
            let view_twist_rad = r.f64()?;
            let view_height_dcs = r.f64()?;
            let nf = r.u32()?;
            let mut frozen_layers = Vec::with_capacity(r.bounded_capacity(nf, 5));
            for _ in 0..nf {
                frozen_layers.push(r.read_string()?);
            }
            let nc = r.u32()?;
            let mut clip_polygon = Vec::with_capacity(r.bounded_capacity(nc, 16));
            for _ in 0..nc {
                clip_polygon.push([r.f64()?, r.f64()?]);
            }
            CadEntityKind::Viewport(CadViewport {
                id,
                active: on_off > 0 && (status_flags & 0x20000) == 0,
                status_flags,
                paper_center: [cx, cy],
                paper_size: [width, height],
                model_target,
                view_dir,
                view_center_dcs,
                view_height_dcs: if view_height_dcs > 0.0 {
                    view_height_dcs
                } else {
                    height.max(1.0)
                },
                view_twist_rad,
                frozen_layers,
                clip_polygon,
            })
        }
        16 => CadEntityKind::Point {
            pos: [r.f64()?, r.f64()?, r.f64()?],
        },
        17 => {
            let dxf_class_name = r.read_string()?;
            let raw_dwg_version_code = r.u16()?;
            let dwg_version_code = if raw_dwg_version_code > 255 {
                raw_dwg_version_code & 0x00FF
            } else {
                raw_dwg_version_code
            };
            let original_data_format = r.u8()?;
            let proxy_graphics = r.read_blob(MAX_CUSTOM_BLOB_BYTES)?;
            let num_entity_bits = r.u32()?;
            let entity_bits = r.read_blob(MAX_CUSTOM_BLOB_BYTES)?;
            let has_string_stream = r.u8()? != 0;
            let str_start_bit = r.u32()?;
            let str_end_bit = r.u32()?;
            let num_handles = r.u32()?;
            let mut linked_handles = Vec::with_capacity(r.bounded_capacity(num_handles, 8));
            for _ in 0..num_handles {
                linked_handles.push(r.u64()?);
            }
            CadEntityKind::CustomProxy(CadCustomEntity {
                dxf_class_name,
                dwg_version_code,
                original_data_format,
                proxy_graphics,
                entity_bits,
                num_entity_bits,
                has_string_stream,
                str_start_bit,
                str_end_bit,
                linked_handles,
            })
        }
        18 => {
            let ins_pt = [r.f64()?, r.f64()?, r.f64()?];
            let u_vec = [r.f64()?, r.f64()?, r.f64()?];
            let v_vec = [r.f64()?, r.f64()?, r.f64()?];
            let image_size = [r.f64()?, r.f64()?];
            let imagedef_handle = r.u64()?;
            let display_flags = r.u16()?;
            let clipping_enabled = r.u8()? != 0;
            let clip_boundary_type = r.u8()?;
            let clip_inverted = r.u8()? != 0;
            let fade = r.u8()?;
            let nv = r.u32()?;
            let mut clip_verts = Vec::with_capacity(r.bounded_capacity(nv, 16));
            for _ in 0..nv {
                clip_verts.push([r.f64()?, r.f64()?]);
            }
            CadEntityKind::RasterImage(CadRasterImage {
                ins_pt,
                u_vec,
                v_vec,
                image_size,
                imagedef_handle,
                display_flags,
                clipping_enabled,
                clip_boundary_type,
                clip_inverted,
                fade,
                clip_verts,
            })
        }
        _ => {
            return Err(SandboxError::MalformedInput(format!(
                "unknown XDW1 entity kind {kind_code}"
            )));
        }
    };

    Ok(Some(CadEntity { common, kind }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.push(1); // ENC_UTF8
        buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    fn push_blob(buf: &mut Vec<u8>, data: &[u8]) {
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(data);
    }

    #[test]
    fn adaptive_wasi_budget_scales_for_large_dwg_files() {
        let cfg = DwgSandboxConfig::default();
        let (small_mem, small_to) = effective_sandbox_budget(&cfg, 10 * 1024 * 1024);
        assert_eq!(small_mem, DEFAULT_WASM_MEMORY_CAP_BYTES);
        assert_eq!(small_to, DEFAULT_WASM_TIMEOUT);

        let (large_mem, large_to) = effective_sandbox_budget(&cfg, LARGE_DWG_THRESHOLD_BYTES + 1);
        assert_eq!(large_mem, LARGE_DWG_WASM_MEMORY_CAP_BYTES);
        assert_eq!(large_to, LARGE_DWG_WASM_TIMEOUT);
        assert_eq!(MAX_XDW_HOST_BYTES, 256 * 1024 * 1024);
    }

    #[test]
    fn xdw_v4_decodes_symbol_table_order_handle_maps_custom_proxy_and_raster_image() {
        let mut xdw = Vec::new();
        xdw.extend_from_slice(b"XDW1");
        xdw.extend_from_slice(&4u16.to_le_bytes()); // version 4
        xdw.extend_from_slice(&27u16.to_le_bytes()); // dwg_ver_enum
        xdw.extend_from_slice(&30u16.to_le_bytes()); // cp_num
        xdw.push(1); // is_r2007
        xdw.push(1); // psltscale
        xdw.push(1); // measurement
        xdw.push(0); // reserved
        xdw.extend_from_slice(&4u16.to_le_bytes()); // insunits
        xdw.extend_from_slice(&1.0f64.to_le_bytes()); // ltscale
        for _ in 0..6 {
            xdw.extend_from_slice(&0.0f64.to_le_bytes()); // extmin/extmax
        }
        push_str(&mut xdw, "ANSI_936");

        // 1. Layers (2)
        xdw.extend_from_slice(&2u32.to_le_bytes());
        for (h, name) in [(0x10u64, "0"), (0x11u64, "WALL")] {
            xdw.extend_from_slice(&h.to_le_bytes());
            push_str(&mut xdw, name);
            xdw.extend_from_slice(&8u16.to_le_bytes()); // flags (plottable)
            xdw.extend_from_slice(&7i16.to_le_bytes()); // aci
            xdw.extend_from_slice(&0u32.to_le_bytes()); // true_rgb
            xdw.extend_from_slice(&(-3i16).to_le_bytes()); // default lw
            push_str(&mut xdw, "CONTINUOUS");
        }

        // 2. Linetypes (1)
        xdw.extend_from_slice(&1u32.to_le_bytes());
        xdw.extend_from_slice(&0x20u64.to_le_bytes());
        push_str(&mut xdw, "DASHED");
        xdw.extend_from_slice(&1.5f64.to_le_bytes());
        xdw.extend_from_slice(&0u32.to_le_bytes());

        // 3. Styles (1)
        xdw.extend_from_slice(&1u32.to_le_bytes());
        xdw.extend_from_slice(&0x30u64.to_le_bytes());
        push_str(&mut xdw, "EngStyle");
        push_str(&mut xdw, "simplex.shx");
        push_str(&mut xdw, "gbcbig.shx");
        xdw.extend_from_slice(&0.8f64.to_le_bytes());
        xdw.extend_from_slice(&0.0f64.to_le_bytes());

        // 4. 0-based layer_table_order with "0" placeholder at erased slot 1
        xdw.extend_from_slice(&3u32.to_le_bytes());
        push_str(&mut xdw, "0");
        push_str(&mut xdw, "0"); // erased slot preserved!
        push_str(&mut xdw, "WALL");

        // 5. 0-based linetype_table_order: ["BYBLOCK", "BYLAYER", "BYLAYER", "DASHED"]
        xdw.extend_from_slice(&4u32.to_le_bytes());
        push_str(&mut xdw, "BYBLOCK");
        push_str(&mut xdw, "BYLAYER");
        push_str(&mut xdw, "BYLAYER"); // erased slot preserved!
        push_str(&mut xdw, "DASHED");

        // 6. IMAGEDEF dictionary
        xdw.extend_from_slice(&1u32.to_le_bytes());
        xdw.extend_from_slice(&0x500u64.to_le_bytes());
        push_str(&mut xdw, "plans/site_overlay.png");

        // 7. Blocks (1: *Model_Space with CustomProxy + RasterImage)
        xdw.extend_from_slice(&1u32.to_le_bytes());
        xdw.extend_from_slice(&0x40u64.to_le_bytes());
        push_str(&mut xdw, "*Model_Space");
        for _ in 0..3 {
            xdw.extend_from_slice(&0.0f64.to_le_bytes());
        }
        xdw.push(1); // is_layout
        push_str(&mut xdw, "Model");
        xdw.push(0); // is_paper
        xdw.extend_from_slice(&0i16.to_le_bytes());
        xdw.extend_from_slice(&2u32.to_le_bytes()); // 2 entities

        // Entity 1: ENT_CUSTOM_PROXY (17)
        xdw.push(17);
        xdw.extend_from_slice(&0x101u64.to_le_bytes());
        push_str(&mut xdw, "WALL");
        push_str(&mut xdw, "BYLAYER");
        xdw.extend_from_slice(&256i16.to_le_bytes());
        xdw.extend_from_slice(&0u32.to_le_bytes());
        xdw.push(255);
        xdw.extend_from_slice(&(-1i16).to_le_bytes());
        xdw.extend_from_slice(&1.0f64.to_le_bytes());
        xdw.push(0);
        for v in [0.0f64, 0.0, 1.0] {
            xdw.extend_from_slice(&v.to_le_bytes());
        }
        push_str(&mut xdw, "XCAD_CUSTOM_PART");
        xdw.extend_from_slice(&29u16.to_le_bytes()); // R2010
        xdw.push(0); // DWG bitstream
        push_blob(
            &mut xdw,
            &[0x10, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0],
        );
        xdw.extend_from_slice(&24u32.to_le_bytes());
        push_blob(&mut xdw, &[0xAA, 0xBB, 0xCC]);
        xdw.push(1); // has_string_stream
        xdw.extend_from_slice(&4u32.to_le_bytes());
        xdw.extend_from_slice(&20u32.to_le_bytes());
        xdw.extend_from_slice(&3u32.to_le_bytes()); // linked_handles preserving 0
        xdw.extend_from_slice(&0x201u64.to_le_bytes());
        xdw.extend_from_slice(&0u64.to_le_bytes());
        xdw.extend_from_slice(&0x203u64.to_le_bytes());

        // Entity 2: ENT_RASTER_IMAGE (18)
        xdw.push(18);
        xdw.extend_from_slice(&0x102u64.to_le_bytes());
        push_str(&mut xdw, "0");
        push_str(&mut xdw, "BYLAYER");
        xdw.extend_from_slice(&256i16.to_le_bytes());
        xdw.extend_from_slice(&0u32.to_le_bytes());
        xdw.push(255);
        xdw.extend_from_slice(&(-1i16).to_le_bytes());
        xdw.extend_from_slice(&1.0f64.to_le_bytes());
        xdw.push(0);
        for v in [0.0f64, 0.0, 1.0] {
            xdw.extend_from_slice(&v.to_le_bytes());
        }
        for v in [
            10.0f64, 20.0, 0.0, // ins_pt
            1.0, 0.0, 0.0, // u_vec
            0.0, 1.0, 0.0, // v_vec
            800.0, 600.0, // image_size
        ] {
            xdw.extend_from_slice(&v.to_le_bytes());
        }
        xdw.extend_from_slice(&0x500u64.to_le_bytes()); // imagedef_handle
        xdw.extend_from_slice(&0x0Cu16.to_le_bytes()); // display_flags
        xdw.push(1); // clipping
        xdw.push(1); // rect
        xdw.push(0); // not inverted
        xdw.push(15); // fade
        xdw.extend_from_slice(&2u32.to_le_bytes());
        for v in [-0.5f64, -0.5, 799.5, 599.5] {
            xdw.extend_from_slice(&v.to_le_bytes());
        }

        let doc = decode_xdw1_stream(&xdw, "AC1024").expect("XDW v4 decode must succeed");
        assert_eq!(doc.layer_table_order, vec!["0", "0", "WALL"]);
        assert_eq!(
            doc.linetype_table_order,
            vec!["BYBLOCK", "BYLAYER", "BYLAYER", "DASHED"]
        );
        assert_eq!(
            doc.layer_handle_names.get(&0x11).map(String::as_str),
            Some("WALL")
        );
        assert_eq!(
            doc.style_handle_names.get(&0x30).map(String::as_str),
            Some("EngStyle")
        );
        assert_eq!(
            doc.block_handle_names.get(&0x40).map(String::as_str),
            Some("*Model_Space")
        );
        assert_eq!(
            doc.image_defs.get(&0x500).map(String::as_str),
            Some("plans/site_overlay.png")
        );

        let ents = &doc.layouts[0].entities;
        assert_eq!(ents.len(), 2);
        match &ents[0].kind {
            CadEntityKind::CustomProxy(p) => {
                assert_eq!(p.dxf_class_name, "XCAD_CUSTOM_PART");
                assert_eq!(p.dwg_version_code, 29);
                assert_eq!(p.original_data_format, 0);
                assert_eq!(p.proxy_graphics.len(), 16);
                assert_eq!(p.num_entity_bits, 24);
                assert_eq!(p.entity_bits, vec![0xAA, 0xBB, 0xCC]);
                assert!(p.has_string_stream);
                assert_eq!((p.str_start_bit, p.str_end_bit), (4, 20));
                assert_eq!(p.linked_handles, vec![0x201, 0, 0x203]);
            }
            other => panic!("expected CustomProxy, got {other:?}"),
        }
        match &ents[1].kind {
            CadEntityKind::RasterImage(img) => {
                assert_eq!(img.imagedef_handle, 0x500);
                assert_eq!(img.image_size, [800.0, 600.0]);
                assert!(img.clipping_enabled);
                assert_eq!(img.clip_boundary_type, 1);
                assert!(!img.clip_inverted);
                assert_eq!(img.fade, 15);
                assert_eq!(img.clip_verts, vec![[-0.5, -0.5], [799.5, 599.5]]);
            }
            other => panic!("expected RasterImage, got {other:?}"),
        }
    }

    #[test]
    fn unknown_entity_skips_exact_common_handles_and_pins_custom_slot_zero() {
        // Build a synthetic MSB-first DWG bitstream with 3 bits of custom data followed by
        // an unaligned handle stream:
        // Common entity handles for R2010 (ver=29):
        //   entmode=0 (owner: +1), num_reactors=2 (+2), is_xdic_missing=false (+1),
        //   color_flag=0x40 (+1), layer (+1), ltype_flags=3 (+1), material_flags=3 (+1),
        //   shadow_flags=0 (+0), plotstyle_flags=3 (+1), has_full_visualstyle=true (+1)
        //   => total 10 leading common handles!
        // Custom handles immediately after common handles:
        //   slot 0: abs 0x03A1 (code=5, size=2, val=0x03A1)
        //   slot 1: null 0x0000 (code=4, size=0) -- MUST preserve 0!
        //   slot 2: rel +1 (code=6, size=0) => obj_handle + 1 = 0x101
        //   slot 3: rel -1 (code=8, size=0) => obj_handle - 1 = 0x0FF
        //   slot 4: rel +0x10 (code=10, size=1, val=0x10) => 0x110
        //   slot 5: rel -0x05 (code=12, size=1, val=0x05) => 0x0FB
        let flags = CommonEntityHandleFlags {
            dwg_version_code: 29,
            entmode: 0,
            num_reactors: 2,
            is_xdic_missing: false,
            isbylayerlt: false,
            nolinks: true,
            color_flag: 0x40,
            ltype_flags: 3,
            material_flags: 3,
            shadow_flags: 0,
            plotstyle_flags: 3,
            has_full_visualstyle: true,
            has_face_visualstyle: false,
            has_edge_visualstyle: false,
        };
        assert_eq!(count_common_entity_handles(&flags), 10);

        struct BitWriter {
            buf: Vec<u8>,
            bit_len: usize,
        }
        impl BitWriter {
            fn push_bit(&mut self, b: u8) {
                if self.bit_len.is_multiple_of(8) {
                    self.buf.push(0);
                }
                if (b & 1) != 0 {
                    let byte_idx = self.bit_len >> 3;
                    let shift = 7 - (self.bit_len & 7);
                    self.buf[byte_idx] |= 1u8 << shift;
                }
                self.bit_len += 1;
            }
            fn push_bits(&mut self, val: u64, count: usize) {
                for i in (0..count).rev() {
                    self.push_bit(((val >> i) & 1) as u8);
                }
            }
            fn push_handle(&mut self, code: u8, bytes: &[u8]) {
                self.push_bits(u64::from(code), 4);
                self.push_bits(bytes.len() as u64, 4);
                for &b in bytes {
                    self.push_bits(u64::from(b), 8);
                }
            }
        }

        let mut bw = BitWriter {
            buf: Vec::new(),
            bit_len: 0,
        };
        // 3 bits of custom data so the handle stream is intentionally unaligned!
        bw.push_bits(0b101, 3);
        let hdl_start_bit = bw.bit_len;

        // 10 common handles (all distinct decoy values 0x90..0x99).
        for idx in 0u8..10u8 {
            bw.push_handle(5, &[0x90 + idx]);
        }
        // Custom handles starting at slot 0:
        bw.push_handle(5, &[0x03, 0xA1]); // slot 0: 0x03A1
        bw.push_handle(4, &[]); // slot 1: 0 (null preserved)
        bw.push_handle(6, &[]); // slot 2: obj + 1
        bw.push_handle(8, &[]); // slot 3: obj - 1
        bw.push_handle(10, &[0x10]); // slot 4: obj + 0x10
        bw.push_handle(12, &[0x05]); // slot 5: obj - 0x05
                                     // 5 trailing padding bits (< 8 bits -> must not be parsed as bogus handle).
        bw.push_bits(0b00000, 5);

        let extracted = extract_unknown_entity_custom_handles(
            &bw.buf,
            hdl_start_bit,
            bw.bit_len,
            0x100,
            &flags,
        );
        assert_eq!(
            extracted,
            vec![0x03A1, 0, 0x0101, 0x00FF, 0x0110, 0x00FB],
            "custom handle slot 0 must land exactly on 0x03A1 with zero shift"
        );
    }

    #[test]
    fn r2007_string_stream_locator_extracts_exact_bit_bounds() {
        // Construct a synthetic 49-bit R2007+ bitstream:
        // bits 0..16: entity payload (16 bits)
        // bits 16..32: string sub-stream (16 bits)
        // bits 32..48: u16 LE size = 16 (0x0010 -> lo=0x10, hi=0x00)
        // bit  48:     has_strings = 1
        let buf = vec![0xDE, 0xAD, 0x01, 0x00, 0x10, 0x00, 0x80];
        let (has_str, start, end) = locate_r2007_string_stream(&buf, 49, false);
        assert!(has_str);
        assert_eq!((start, end), (16, 32));
    }

    #[test]
    fn explicit_wasi_budget_override_is_preserved_for_large_dwg() {
        let strict_cfg = DwgSandboxConfig {
            max_memory_bytes: 128 * 1024 * 1024,
            timeout: Duration::from_secs(10),
            ..DwgSandboxConfig::default()
        };
        let (mem, to) = effective_sandbox_budget(&strict_cfg, LARGE_DWG_THRESHOLD_BYTES + 1024);
        assert_eq!(mem, 128 * 1024 * 1024);
        assert_eq!(to, Duration::from_secs(10));
    }
}
