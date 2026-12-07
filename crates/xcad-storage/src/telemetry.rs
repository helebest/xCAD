//! Lock-free microsecond latency histograms and database telemetry.
//!
//! Uses fixed-size `AtomicU64` power-of-two microsecond buckets (`Ordering::Relaxed`,
//! zero mutexes on the recording path, `< 2 KiB` resident memory) with direct
//! Prometheus `0.0.4` text exposition.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

/// Number of power-of-two microsecond buckets:
/// - bucket `0`: `<= 1 µs`
/// - bucket `k` (`1..23`): `(2^(k-1), 2^k] µs` (up to `4,194,304 µs` = `4.19s`)
/// - bucket `23`: `> 4,194,304 µs` (`+Inf`)
pub const HIST_BUCKETS: usize = 24;

/// Upper bound in microseconds for finite bucket `idx` (`0..23`).
#[inline]
#[must_use]
pub const fn bucket_upper_bound_us(idx: usize) -> u64 {
    if idx == 0 {
        1
    } else if idx < HIST_BUCKETS - 1 {
        1u64 << idx
    } else {
        u64::MAX
    }
}

#[inline]
const fn bucket_index_for_us(us: u64) -> usize {
    if us <= 1 {
        0
    } else {
        let ceil_log2 = 64usize.saturating_sub((us - 1).leading_zeros() as usize);
        if ceil_log2 >= HIST_BUCKETS - 1 {
            HIST_BUCKETS - 1
        } else {
            ceil_log2
        }
    }
}

/// Point-in-time summary of a [`Log2Histogram`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistogramSnapshot {
    pub count: u64,
    pub sum_us: u64,
    pub avg_us: u64,
    pub max_us: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub buckets: [u64; HIST_BUCKETS],
}

/// Lock-free base-2 logarithmic latency histogram in microseconds.
pub struct Log2Histogram {
    sum_us: AtomicU64,
    max_us: AtomicU64,
    buckets: [AtomicU64; HIST_BUCKETS],
}

impl Default for Log2Histogram {
    fn default() -> Self {
        Self::new()
    }
}

impl Log2Histogram {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sum_us: AtomicU64::new(0),
            max_us: AtomicU64::new(0),
            buckets: [
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
            ],
        }
    }

    /// Records a latency sample in microseconds without acquiring any lock.
    #[inline]
    pub fn record_us(&self, us: u64) {
        let idx = bucket_index_for_us(us);
        self.buckets[idx].fetch_add(1, Ordering::Relaxed);
        self.sum_us.fetch_add(us, Ordering::Relaxed);
        self.max_us.fetch_max(us, Ordering::Relaxed);
    }

    /// Resets all counters and buckets to zero.
    pub fn reset(&self) {
        self.sum_us.store(0, Ordering::Relaxed);
        self.max_us.store(0, Ordering::Relaxed);
        for b in &self.buckets {
            b.store(0, Ordering::Relaxed);
        }
    }

    /// Captures a point-in-time [`HistogramSnapshot`] including P50, P95, and P99 estimates.
    ///
    /// `count` is derived directly from `buckets` so `count == buckets.iter().sum()` and
    /// Prometheus `_bucket{le="+Inf"} == _count` always hold even under concurrent writers.
    #[must_use]
    pub fn snapshot(&self) -> HistogramSnapshot {
        let mut buckets = [0u64; HIST_BUCKETS];
        let mut count = 0u64;
        for (i, b) in self.buckets.iter().enumerate() {
            let v = b.load(Ordering::Relaxed);
            buckets[i] = v;
            count = count.saturating_add(v);
        }
        if count == 0 {
            return HistogramSnapshot::default();
        }
        let sum_us = self.sum_us.load(Ordering::Relaxed);
        let max_us = self.max_us.load(Ordering::Relaxed);
        let avg_us = sum_us / count;
        let p50_us = percentile_from_buckets(&buckets, count, 50, max_us);
        let p95_us = percentile_from_buckets(&buckets, count, 95, max_us);
        let p99_us = percentile_from_buckets(&buckets, count, 99, max_us);
        HistogramSnapshot {
            count,
            sum_us,
            avg_us,
            max_us,
            p50_us,
            p95_us,
            p99_us,
            buckets,
        }
    }

    /// Formats this histogram as a Prometheus `histogram` metric family (in microseconds).
    pub fn write_prometheus(&self, out: &mut String, metric_name: &str, help: &str) {
        let snap = self.snapshot();
        let _ = writeln!(out, "# HELP {metric_name} {help}");
        let _ = writeln!(out, "# TYPE {metric_name} histogram");
        let mut cumulative = 0u64;
        for (i, &cnt) in snap.buckets.iter().enumerate() {
            cumulative = cumulative.saturating_add(cnt);
            if i < HIST_BUCKETS - 1 {
                let le = bucket_upper_bound_us(i);
                let _ = writeln!(out, "{metric_name}_bucket{{le=\"{le}\"}} {cumulative}");
            } else {
                let _ = writeln!(out, "{metric_name}_bucket{{le=\"+Inf\"}} {cumulative}");
            }
        }
        let _ = writeln!(out, "{metric_name}_sum {}", snap.sum_us);
        let _ = writeln!(out, "{metric_name}_count {}", cumulative);
    }
}

fn percentile_from_buckets(
    buckets: &[u64; HIST_BUCKETS],
    total: u64,
    pct: u64,
    max_us: u64,
) -> u64 {
    if total == 0 {
        return 0;
    }
    let target = (total.saturating_mul(pct)).div_ceil(100).max(1);
    let mut cum = 0u64;
    for (i, &cnt) in buckets.iter().enumerate() {
        if cnt == 0 {
            continue;
        }
        let prev_cum = cum;
        cum = cum.saturating_add(cnt);
        if cum >= target {
            let lo = if i == 0 {
                0
            } else {
                bucket_upper_bound_us(i - 1)
            };
            let hi = if i < HIST_BUCKETS - 1 {
                bucket_upper_bound_us(i)
            } else {
                max_us.max(lo)
            };
            let rank_in_bucket = target.saturating_sub(prev_cum);
            let span = hi.saturating_sub(lo);
            let interp = lo.saturating_add(span.saturating_mul(rank_in_bucket) / cnt.max(1));
            return interp.min(max_us);
        }
    }
    max_us
}

/// Aggregated point-in-time snapshot of [`DbTelemetry`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DbTelemetrySnapshot {
    pub read_lock_wait: HistogramSnapshot,
    pub read_exec: HistogramSnapshot,
    pub write_lock_wait: HistogramSnapshot,
    pub write_exec: HistogramSnapshot,
    pub tx_commits_total: u64,
}

/// Lock-free database telemetry collector separating connection/lock acquisition wait time
/// from actual SQL statement/transaction execution time.
#[derive(Default)]
pub struct DbTelemetry {
    pub read_lock_wait_us: Log2Histogram,
    pub read_exec_us: Log2Histogram,
    pub write_lock_wait_us: Log2Histogram,
    pub write_exec_us: Log2Histogram,
    pub tx_commits_total: AtomicU64,
}

impl DbTelemetry {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            read_lock_wait_us: Log2Histogram::new(),
            read_exec_us: Log2Histogram::new(),
            write_lock_wait_us: Log2Histogram::new(),
            write_exec_us: Log2Histogram::new(),
            tx_commits_total: AtomicU64::new(0),
        }
    }

    /// Increments `tx_commits_total` after a database transaction or autocommit write succeeds.
    #[inline]
    pub fn record_tx_commit(&self) {
        self.tx_commits_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn reset(&self) {
        self.read_lock_wait_us.reset();
        self.read_exec_us.reset();
        self.write_lock_wait_us.reset();
        self.write_exec_us.reset();
        self.tx_commits_total.store(0, Ordering::Relaxed);
    }

    #[must_use]
    pub fn snapshot(&self) -> DbTelemetrySnapshot {
        DbTelemetrySnapshot {
            read_lock_wait: self.read_lock_wait_us.snapshot(),
            read_exec: self.read_exec_us.snapshot(),
            write_lock_wait: self.write_lock_wait_us.snapshot(),
            write_exec: self.write_exec_us.snapshot(),
            tx_commits_total: self.tx_commits_total.load(Ordering::Relaxed),
        }
    }

    pub fn write_prometheus(&self, out: &mut String) {
        self.read_lock_wait_us.write_prometheus(
            out,
            "xcad_db_read_lock_wait_us",
            "Microseconds spent waiting to acquire a database read connection/lock.",
        );
        self.read_exec_us.write_prometheus(
            out,
            "xcad_db_read_exec_us",
            "Microseconds spent executing read-only database queries.",
        );
        self.write_lock_wait_us.write_prometheus(
            out,
            "xcad_db_write_lock_wait_us",
            "Microseconds spent waiting to acquire a database write connection/lock.",
        );
        self.write_exec_us.write_prometheus(
            out,
            "xcad_db_write_exec_us",
            "Microseconds spent executing database write transactions/statements.",
        );
        let commits = self.tx_commits_total.load(Ordering::Relaxed);
        let _ = writeln!(
            out,
            "# HELP xcad_db_tx_commits_total Total successfully committed database write transactions."
        );
        let _ = writeln!(out, "# TYPE xcad_db_tx_commits_total counter");
        let _ = writeln!(out, "xcad_db_tx_commits_total {commits}");
    }
}
