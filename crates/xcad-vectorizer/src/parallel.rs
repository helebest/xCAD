//! Bounded work-stealing thread pool and deterministic parallel primitives for `xcad-vectorizer`.
//!
//! On `wasm32-unknown-unknown` (and whenever `threads == 1`), all helpers execute sequentially
//! on the calling thread with zero pool overhead and zero `rayon` dependency.

/// Minimum slice length to dispatch parallel stable merge sort instead of sequential `sort_by_key`.
#[cfg(not(target_arch = "wasm32"))]
const PAR_SORT_THRESHOLD: usize = 2_048;

/// Upper safety bound on explicitly requested worker thread counts.
#[cfg(not(target_arch = "wasm32"))]
const MAX_EXPLICIT_THREADS: usize = 256;

/// Maximum number of non-default explicit thread pools retained in the bounded LRU cache.
#[cfg(not(target_arch = "wasm32"))]
const MAX_EXPLICIT_POOLS: usize = 4;

/// Resolves an explicit or environment-requested worker thread count:
/// - `wasm32`: always `Some(1)`;
/// - native: `explicit` -> `XCAD_VECTORIZE_THREADS` -> `None` (use default shared pool).
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
fn resolve_requested_threads(explicit: Option<usize>) -> Option<usize> {
    if let Some(n) = explicit {
        return Some(n.clamp(1, MAX_EXPLICIT_THREADS));
    }
    std::env::var("XCAD_VECTORIZE_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, MAX_EXPLICIT_THREADS))
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn default_hardware_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, MAX_EXPLICIT_THREADS)
}

#[cfg(not(target_arch = "wasm32"))]
fn build_pool(num_threads: usize) -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(num_threads)
        .thread_name(move |idx| format!("xcad-vec-{num_threads}-{idx}"))
        .build()
        .ok()
}

#[cfg(not(target_arch = "wasm32"))]
type ExplicitPoolCache =
    std::sync::Mutex<std::collections::VecDeque<(usize, std::sync::Arc<rayon::ThreadPool>)>>;

#[cfg(not(target_arch = "wasm32"))]
struct PoolRegistry {
    default_pool: std::sync::OnceLock<Option<rayon::ThreadPool>>,
    explicit_pools: std::sync::OnceLock<ExplicitPoolCache>,
}

#[cfg(not(target_arch = "wasm32"))]
impl PoolRegistry {
    const fn new() -> Self {
        Self {
            default_pool: std::sync::OnceLock::new(),
            explicit_pools: std::sync::OnceLock::new(),
        }
    }

    fn default_shared_pool(&self) -> Option<&rayon::ThreadPool> {
        self.default_pool
            .get_or_init(|| build_pool(default_hardware_threads()))
            .as_ref()
    }

    fn default_shared_pool_if_initialized(&self) -> Option<&rayon::ThreadPool> {
        self.default_pool.get().and_then(Option::as_ref)
    }

    fn pool_for_explicit_threads(
        &self,
        num_threads: usize,
    ) -> Option<std::sync::Arc<rayon::ThreadPool>> {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let cache_lock = self
            .explicit_pools
            .get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_EXPLICIT_POOLS)));

        // Fast path: check LRU hit, or evict oldest idle pool BEFORE spawning OS threads.
        let evicted = {
            let mut cache = cache_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(pos) = cache.iter().position(|(n, _)| *n == num_threads) {
                if let Some(entry) = cache.remove(pos) {
                    let pool = Arc::clone(&entry.1);
                    cache.push_back(entry);
                    return Some(pool);
                }
            }
            if cache.len() >= MAX_EXPLICIT_POOLS {
                cache
                    .iter()
                    .position(|(_, p)| Arc::strong_count(p) == 1)
                    .and_then(|pos| cache.remove(pos))
            } else {
                None
            }
        };
        // Drop evicted idle pool outside the lock so its worker threads terminate before replacement.
        drop(evicted);

        let built = Arc::new(build_pool(num_threads)?);
        let mut cache = cache_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pos) = cache.iter().position(|(n, _)| *n == num_threads) {
            if let Some(entry) = cache.remove(pos) {
                let pool = Arc::clone(&entry.1);
                cache.push_back(entry);
                drop(cache);
                drop(built);
                return Some(pool);
            }
        }
        // Only evict idle entries; keep in-flight (`strong_count > 1`) pools discoverable.
        while cache.len() >= MAX_EXPLICIT_POOLS {
            let Some(pos) = cache.iter().position(|(_, p)| Arc::strong_count(p) == 1) else {
                break;
            };
            let _ = cache.remove(pos);
        }
        cache.push_back((num_threads, Arc::clone(&built)));
        Some(built)
    }

    fn with_resolved_pool<R: Send>(
        &self,
        requested: Option<usize>,
        f: impl FnOnce(usize) -> R + Send,
    ) -> R {
        match requested {
            None => match self.default_shared_pool() {
                Some(pool) => {
                    let actual = pool.current_num_threads().max(1);
                    if actual <= 1 {
                        f(1)
                    } else {
                        pool.install(|| f(actual))
                    }
                }
                None => f(1),
            },
            Some(1) => f(1),
            Some(threads) => {
                if let Some(default_pool) = self.default_shared_pool_if_initialized() {
                    let default_n = default_pool.current_num_threads().max(1);
                    if threads == default_n {
                        return default_pool.install(|| f(default_n));
                    }
                }
                match self.pool_for_explicit_threads(threads) {
                    Some(pool) => {
                        let actual = pool.current_num_threads().max(1);
                        pool.install(|| f(actual))
                    }
                    None => f(1),
                }
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
static GLOBAL_POOLS: PoolRegistry = PoolRegistry::new();

/// Runs `f(effective_threads)` inside `xcad-vectorizer`'s dedicated bounded rayon pool.
///
/// - When `effective_threads <= 1` (or on `wasm32`, or if OS thread creation fails), executes
///   directly on the calling thread without panicking.
/// - When no explicit thread count or `XCAD_VECTORIZE_THREADS` override is active, reuses the
///   lock-free process-wide `OnceLock<Option<rayon::ThreadPool>>` so concurrent `xcad-server`
///   requests share a single bounded worker pool (`<= N` CPU cores) without oversubscription.
pub(crate) fn with_vectorizer_pool<R: Send>(
    explicit: Option<usize>,
    f: impl FnOnce(usize) -> R + Send,
) -> R {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = explicit;
        f(1)
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        GLOBAL_POOLS.with_resolved_pool(resolve_requested_threads(explicit), f)
    }
}

/// Executes two independent closures concurrently when `threads > 1`, or sequentially otherwise.
pub(crate) fn par_join<A, B>(
    threads: usize,
    op_a: impl FnOnce() -> A + Send,
    op_b: impl FnOnce() -> B + Send,
) -> (A, B)
where
    A: Send,
    B: Send,
{
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        (op_a(), op_b())
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if threads <= 1 {
            (op_a(), op_b())
        } else {
            rayon::join(op_a, op_b)
        }
    }
}

/// Deterministic **stable** sort matching `slice::sort_by_key` bit-for-bit.
/// Uses `rayon::slice::ParallelSliceMut::par_sort_by_key` (stable parallel merge sort) when
/// `threads > 1` and `slice.len() >= PAR_SORT_THRESHOLD`.
pub(crate) fn par_sort_by_key<T, K, F>(threads: usize, slice: &mut [T], key_fn: F)
where
    T: Send,
    K: Ord,
    F: Fn(&T) -> K + Sync,
{
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        slice.sort_by_key(key_fn);
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if threads <= 1 || slice.len() < PAR_SORT_THRESHOLD {
            slice.sort_by_key(key_fn);
        } else {
            use rayon::prelude::*;
            slice.par_sort_by_key(key_fn);
        }
    }
}

/// Order-preserving parallel map over `items` (returns results in exact `0..items.len()` order).
pub(crate) fn par_map_indexed<T, R, F>(threads: usize, items: Vec<T>, f: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(usize, T) -> R + Sync,
{
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        items
            .into_iter()
            .enumerate()
            .map(|(i, item)| f(i, item))
            .collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if threads <= 1 || items.len() <= 1 {
            items
                .into_iter()
                .enumerate()
                .map(|(i, item)| f(i, item))
                .collect()
        } else {
            use rayon::prelude::*;
            items
                .into_par_iter()
                .enumerate()
                .map(|(i, item)| f(i, item))
                .collect()
        }
    }
}

/// Order-preserving fallible parallel map over `items`, collecting in exact `0..items.len()` order.
/// When running sequentially (`threads <= 1`, `items.len() <= 1`, or on `wasm32`), short-circuits
/// immediately on the first `Err`.
pub(crate) fn par_try_map_indexed<T, R, E, F>(
    threads: usize,
    items: Vec<T>,
    f: F,
) -> Result<Vec<R>, E>
where
    T: Send,
    R: Send,
    E: Send,
    F: Fn(usize, T) -> Result<R, E> + Sync,
{
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.into_iter().enumerate() {
            out.push(f(i, item)?);
        }
        Ok(out)
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if threads <= 1 || items.len() <= 1 {
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.into_iter().enumerate() {
                out.push(f(i, item)?);
            }
            return Ok(out);
        }
        let results = par_map_indexed(threads, items, f);
        let mut out = Vec::with_capacity(results.len());
        for res in results {
            out.push(res?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn par_try_map_indexed_short_circuits_sequential_on_first_err() {
        let calls = AtomicUsize::new(0);
        let res: Result<Vec<usize>, &'static str> =
            par_try_map_indexed(1, vec![0, 1, 2, 3], |i, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                if i == 1 {
                    Err("boom")
                } else {
                    Ok(i)
                }
            });
        assert_eq!(res, Err("boom"));
        assert_eq!(
            calls.load(Ordering::Relaxed),
            2,
            "sequential par_try_map_indexed must stop immediately on first Err"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn explicit_thread_pool_does_not_force_default_pool_init() {
        let reg = PoolRegistry::new();
        let actual = reg.with_resolved_pool(Some(2), |t| t);
        assert_eq!(actual, 2);
        assert!(
            reg.default_shared_pool_if_initialized().is_none(),
            "explicit thread request must not initialize DEFAULT_POOL"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn explicit_pool_cache_evicts_idle_and_retains_in_use_pools() {
        let reg = PoolRegistry::new();
        let p2 = reg.pool_for_explicit_threads(2).expect("pool 2");
        let _p3 = reg.pool_for_explicit_threads(3).expect("pool 3");
        let _p4 = reg.pool_for_explicit_threads(4).expect("pool 4");
        let _p5 = reg.pool_for_explicit_threads(5).expect("pool 5");
        // Drop `_p3`? Here `p2` is still held alive (`strong_count == 2`), while dropping a temporary
        // pool makes it idle. Requesting pool 6 must keep held `p2` discoverable!
        drop(_p3);
        let p6 = reg.pool_for_explicit_threads(6).expect("pool 6");
        assert_eq!(p6.current_num_threads(), 6);
        let p2_again = reg.pool_for_explicit_threads(2).expect("pool 2 reuse");
        assert!(
            std::sync::Arc::ptr_eq(&p2, &p2_again),
            "in-use explicit pool must remain discoverable in cache"
        );
    }
}
