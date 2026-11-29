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

use crate::dxf::encoding_from_dwgcodepage;
use crate::ir::{
    chain_hatch_loop_edges, finalize_user_defined_hatch_deflines, CadBlock, CadColor, CadDocument,
    CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine, CadHatchLoop, CadLayer, CadLayout,
    CadLinetype, CadLinetypeElement, CadLineweight, CadPolylineVertex, CadTextStyle, CadViewport,
    SandboxError,
};
use encoding_rs::{
    Encoding, BIG5, EUC_KR, GB18030, SHIFT_JIS, UTF_8, WINDOWS_1250, WINDOWS_1251, WINDOWS_1252,
    WINDOWS_1253, WINDOWS_1254, WINDOWS_1255, WINDOWS_1256, WINDOWS_1257, WINDOWS_1258,
    WINDOWS_874,
};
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
/// Maximum configurable per-instance WASI linear memory limit (`1024 MiB`).
pub const MAX_WASM_MEMORY_CAP_BYTES: usize = 1024 * 1024 * 1024;
/// Default execution timeout fuse (`30s`).
pub const DEFAULT_WASM_TIMEOUT: Duration = Duration::from_secs(30);
/// Epoch tick interval (`250 ms` -> 4 ticks/sec).
const EPOCH_TICK_MS: u64 = 250;

const XDW_MAGIC: &[u8; 4] = b"XDW1";
const XDW_VERSION: u16 = 3;
const ENGINE_CONFIG_SALT: &str = "xcad-wasi-v1:cranelift:epoch=true:bulk-memory=true";
/// Hard upper bound on XDW1 payload read back from WASI linear memory (`128 MiB`).
const MAX_XDW_HOST_BYTES: usize = 128 * 1024 * 1024;
/// Upper bound on any single `Vec::with_capacity` preallocation while decoding XDW1.
const MAX_XDW_PREALLOC: usize = 65_536;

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

    /// Parses binary DWG bytes inside an isolated Wasmtime WASI instance with
    /// memory limit and epoch timeout fuse.
    pub fn parse_dwg_bytes(&self, dwg_bytes: &[u8]) -> Result<CadDocument, SandboxError> {
        if dwg_bytes.len() < 6 || &dwg_bytes[0..4] != b"AC10" {
            return Err(SandboxError::MalformedInput(
                "input does not start with valid AC10xx DWG magic".to_string(),
            ));
        }

        let engine_state = shared_engine()?;
        let wasm_path = resolve_libredwg_wasm_path(self.config.wasm_path.as_deref())?;
        let cache_dir = self.config.cache_dir.clone().or_else(default_cache_dir);
        let module = load_or_compile_module(engine_state, &wasm_path, cache_dir.as_deref())?;

        let mem_cap = self
            .config
            .max_memory_bytes
            .clamp(16 * 1024 * 1024, MAX_WASM_MEMORY_CAP_BYTES);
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

        let timeout_ms = self.config.timeout.as_millis().max(EPOCH_TICK_MS as u128);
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

/// Maps numeric DWG binary header codepage (`header.codepage`) to `encoding_rs::Encoding`.
fn encoding_from_dwg_codepage_num(cp_num: u16) -> &'static Encoding {
    match cp_num {
        0 => UTF_8,
        22 | 38 => SHIFT_JIS,        // DOS CP932 / ANSI_932 (Japanese)
        24 | 41 => BIG5,             // BIG5 / ANSI_950 (Traditional Chinese)
        25 | 26 | 40 | 42 => EUC_KR, // CP949 / ANSI_949 / ANSI_1361 (Korean)
        28 => WINDOWS_1250,          // ANSI_1250
        29 => WINDOWS_1251,          // ANSI_1251
        30 => WINDOWS_1252,          // ANSI_1252
        31 | 39 => GB18030,          // GB2312 / ANSI_936 (Simplified Chinese CP936)
        32 => WINDOWS_1253,          // ANSI_1253
        33 => WINDOWS_1254,          // ANSI_1254
        34 => WINDOWS_1255,          // ANSI_1255
        35 => WINDOWS_1256,          // ANSI_1256
        36 => WINDOWS_1257,          // ANSI_1257
        37 => WINDOWS_874,           // ANSI_874
        44 => WINDOWS_1258,          // ANSI_1258
        _ => WINDOWS_1252,
    }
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
}

fn decode_xdw1_stream(bytes: &[u8], dwg_ver_str: &str) -> Result<CadDocument, SandboxError> {
    let mut r = XdwReader::new(bytes);
    let magic = r.read_exact(4)?;
    if magic != XDW_MAGIC {
        return Err(SandboxError::MalformedInput("invalid XDW1 magic".into()));
    }
    let version = r.u16()?;
    if version != XDW_VERSION {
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

    // 1. Layers
    let num_layers = r.u32()?;
    for _ in 0..num_layers {
        let _handle = r.u64()?;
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
        for _ in 0..num_dashes {
            let length = r.f64()?;
            let complex_flag = r.u16()?;
            elements.push(CadLinetypeElement {
                length,
                complex_flag,
            });
        }
        if !name.is_empty() {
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
        let _handle = r.u64()?;
        let name = r.read_string()?;
        let font_file = r.read_string()?;
        let bigfont_file = r.read_string()?;
        let width_factor = r.f64()?;
        let oblique_rad = r.f64()?;
        if !name.is_empty() {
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

    // 4. Blocks & Layouts
    let num_blocks = r.u32()?;
    for _ in 0..num_blocks {
        let _handle = r.u64()?;
        let blk_name = r.read_string()?;
        let base_pt = [r.f64()?, r.f64()?, r.f64()?];
        let is_layout = r.u8()? != 0;
        let layout_name = r.read_string()?;
        let is_paper = r.u8()? != 0;
        let tab_order = r.i16()?;
        let num_entities = r.u32()?;

        let mut entities = Vec::with_capacity(r.bounded_capacity(num_entities, 32));
        for _ in 0..num_entities {
            if let Some(ent) = read_xdw_entity(&mut r, is_paper, &blk_name, 0)? {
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

    Ok(doc)
}

fn read_xdw_entity(
    r: &mut XdwReader<'_>,
    in_paper_space: bool,
    owner_block: &str,
    depth: u8,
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

    let common = CadEntityCommon {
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
                if let Some(attr) = read_xdw_entity(r, in_paper_space, owner_block, depth + 1)? {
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
        _ => {
            return Err(SandboxError::MalformedInput(format!(
                "unknown XDW1 entity kind {kind_code}"
            )));
        }
    };

    Ok(Some(CadEntity { common, kind }))
}
