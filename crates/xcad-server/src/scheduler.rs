use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Notify, OwnedSemaphorePermit, Semaphore};

/// Unique key identifying an asynchronous conversion or pack-write work item.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TaskKey {
    Layout(String),
    Tile(String, u16),
    Search(String),
    RevisionUpgrade(String),
}

struct TaskEntry {
    boosted: Arc<AtomicBool>,
    boost_notify: Arc<Notify>,
    done_rx: watch::Receiver<bool>,
}

/// Decrements an `AtomicUsize` by `1` iff currently `> 0`. Returns `true` if decremented.
fn try_decrement_nonzero(counter: &AtomicUsize) -> bool {
    let mut cur = counter.load(Ordering::Acquire);
    while cur > 0 {
        match counter.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(observed) => cur = observed,
        }
    }
    false
}

/// RAII handle guarding concurrency permits acquired from `ConversionScheduler`.
///
/// Preserves the conservation invariant `available(bg_sem) + held_bg + owed_bg - boost_bg_debt == bg_permits`
/// so a boosted background task cannot release `bg_sem` to unboosted background tasks while it is still running.
pub struct PermitGuard {
    bg: Option<OwnedSemaphorePermit>,
    _total: OwnedSemaphorePermit,
    bg_sem: Arc<Semaphore>,
    boost_bg_debt: Arc<AtomicUsize>,
    owed_bg: bool,
}

impl Drop for PermitGuard {
    fn drop(&mut self) {
        if let Some(bg) = self.bg.take() {
            if try_decrement_nonzero(&self.boost_bg_debt) {
                // Transfer this bg_sem slot to an active boosted task so unboosted background work
                // cannot consume the second total_sem permit and starve foreground uploads.
                bg.forget();
            } else {
                drop(bg);
            }
        } else if self.owed_bg && !try_decrement_nonzero(&self.boost_bg_debt) {
            // An earlier background task already transferred its bg_sem permit via `bg.forget()`;
            // return that transferred permit now that this boosted task is finishing.
            self.bg_sem.add_permits(1);
        }
    }
}

/// RAII registration token for an in-flight background task. Automatically cleans up
/// registry entries and signals completion waiters when dropped.
pub struct TaskToken {
    scheduler: Arc<ConversionScheduler>,
    keys: Vec<TaskKey>,
    boosted: Arc<AtomicBool>,
    boost_notify: Arc<Notify>,
    done_tx: Option<watch::Sender<bool>>,
}

impl TaskToken {
    #[must_use]
    pub fn is_boosted(&self) -> bool {
        self.boosted.load(Ordering::Acquire)
    }

    pub fn finish(mut self) {
        self.complete_inner();
    }

    fn complete_inner(&mut self) {
        if let Some(tx) = self.done_tx.take() {
            if let Ok(mut guard) = self.scheduler.tasks.lock() {
                for key in &self.keys {
                    guard.remove(key);
                }
            }
            let _ = tx.send(true);
        }
    }
}

impl Drop for TaskToken {
    fn drop(&mut self) {
        self.complete_inner();
    }
}

/// Preemptive conversion scheduler with interactive permit reservation.
///
/// When `max_concurrent >= 2`, background tasks compete for at most `max_concurrent - 1`
/// permits (`bg_sem`), guaranteeing at least `1` permit in `total_sem` remains exclusively
/// available for foreground uploads and `Priority::Interactive`-boosted requests.
pub struct ConversionScheduler {
    max_concurrent: usize,
    bg_permits: usize,
    total_sem: Arc<Semaphore>,
    bg_sem: Arc<Semaphore>,
    boost_bg_debt: Arc<AtomicUsize>,
    tasks: Mutex<HashMap<TaskKey, TaskEntry>>,
}

impl ConversionScheduler {
    #[must_use]
    pub fn new(max_concurrent: usize) -> Self {
        let total = max_concurrent.max(1);
        let bg = if total >= 2 { total - 1 } else { 1 };
        Self {
            max_concurrent: total,
            bg_permits: bg,
            total_sem: Arc::new(Semaphore::new(total)),
            bg_sem: Arc::new(Semaphore::new(bg)),
            boost_bg_debt: Arc::new(AtomicUsize::new(0)),
            tasks: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent
    }

    #[must_use]
    pub fn background_permits(&self) -> usize {
        self.bg_permits
    }

    /// Acquires a foreground / interactive permit directly from `total_sem`
    /// (bypasses `bg_sem` so interactive work never starves behind background tasks).
    pub async fn acquire_foreground(&self) -> Result<PermitGuard, &'static str> {
        let total = self
            .total_sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "conversion concurrency limiter closed")?;
        Ok(PermitGuard {
            bg: None,
            _total: total,
            bg_sem: Arc::clone(&self.bg_sem),
            boost_bg_debt: Arc::clone(&self.boost_bg_debt),
            owed_bg: false,
        })
    }

    /// Acquires a permit for a background task boosted to `Priority::Interactive`.
    /// Immediately claims `total_sem` (never blocked behind unboosted `bg_sem` waiters),
    /// and accounts for a `bg_sem` slot (either immediately via `try_acquire_owned` or via
    /// `boost_bg_debt` transfer) so finishing unboosted tasks cannot hand `bg_sem` to other
    /// unboosted tasks and starve foreground uploads while this boosted task is still running.
    async fn acquire_boosted(&self) -> Result<PermitGuard, &'static str> {
        let total = self
            .total_sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "conversion concurrency limiter closed")?;

        // Increment debt BEFORE probing `bg_sem` so no concurrent `PermitGuard::drop` can race past us.
        self.boost_bg_debt.fetch_add(1, Ordering::AcqRel);
        let mut guard = PermitGuard {
            bg: None,
            _total: total,
            bg_sem: Arc::clone(&self.bg_sem),
            boost_bg_debt: Arc::clone(&self.boost_bg_debt),
            owed_bg: true,
        };

        if let Ok(bg) = self.bg_sem.clone().try_acquire_owned() {
            if try_decrement_nonzero(&self.boost_bg_debt) {
                guard.bg = Some(bg);
                guard.owed_bg = false;
            } else {
                // Another dropping guard already transferred its permit to cover our debt.
                drop(bg);
            }
        }
        Ok(guard)
    }

    /// Atomically registers an in-flight background job iff none of `keys` is already active.
    /// Returns `None` if a duplicate job is already running under any of `keys`.
    pub fn try_register_task(self: &Arc<Self>, keys: Vec<TaskKey>) -> Option<TaskToken> {
        let mut guard = self.tasks.lock().ok()?;
        if keys.iter().any(|k| guard.contains_key(k)) {
            return None;
        }
        let boosted = Arc::new(AtomicBool::new(false));
        let boost_notify = Arc::new(Notify::new());
        let (done_tx, done_rx) = watch::channel(false);
        for key in &keys {
            guard.insert(
                key.clone(),
                TaskEntry {
                    boosted: Arc::clone(&boosted),
                    boost_notify: Arc::clone(&boost_notify),
                    done_rx: done_rx.clone(),
                },
            );
        }
        Some(TaskToken {
            scheduler: Arc::clone(self),
            keys,
            boosted,
            boost_notify,
            done_tx: Some(done_tx),
        })
    }

    /// Registers an in-flight background job under one or more `TaskKey`s.
    pub fn register_task(self: &Arc<Self>, keys: Vec<TaskKey>) -> TaskToken {
        let boosted = Arc::new(AtomicBool::new(false));
        let boost_notify = Arc::new(Notify::new());
        let (done_tx, done_rx) = watch::channel(false);

        if let Ok(mut guard) = self.tasks.lock() {
            for key in &keys {
                guard.insert(
                    key.clone(),
                    TaskEntry {
                        boosted: Arc::clone(&boosted),
                        boost_notify: Arc::clone(&boost_notify),
                        done_rx: done_rx.clone(),
                    },
                );
            }
        }

        TaskToken {
            scheduler: Arc::clone(self),
            keys,
            boosted,
            boost_notify,
            done_tx: Some(done_tx),
        }
    }

    /// Acquires a background permit, or immediately bypasses `bg_sem` to take a
    /// reserved interactive permit if an HTTP request boosts this task to `Priority::Interactive`.
    pub async fn acquire_for_task(&self, token: &TaskToken) -> Result<PermitGuard, &'static str> {
        let boost_fut = token.boost_notify.notified();
        tokio::pin!(boost_fut);
        // Register waiter BEFORE checking `is_boosted()` to eliminate any lost-wakeup window.
        boost_fut.as_mut().enable();
        if token.is_boosted() {
            return self.acquire_boosted().await;
        }

        let bg_fut = self.bg_sem.clone().acquire_owned();
        tokio::pin!(bg_fut);

        tokio::select! {
            biased;
            () = &mut boost_fut => {
                self.acquire_boosted().await
            }
            bg_res = &mut bg_fut => {
                let bg = bg_res.map_err(|_| "background concurrency limiter closed")?;
                let total = self
                    .total_sem
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| "conversion concurrency limiter closed")?;
                Ok(PermitGuard {
                    bg: Some(bg),
                    _total: total,
                    bg_sem: Arc::clone(&self.bg_sem),
                    boost_bg_debt: Arc::clone(&self.boost_bg_debt),
                    owed_bg: false,
                })
            }
        }
    }

    /// Returns `true` if a task is currently registered for `key`.
    #[must_use]
    pub fn is_active(&self, key: &TaskKey) -> bool {
        self.tasks
            .lock()
            .map(|guard| guard.contains_key(key))
            .unwrap_or(false)
    }

    /// Boosts the task registered under `key` to `Priority::Interactive` and waits up to
    /// `wait_budget` for it to finish. Returns `true` if the task completed before timeout.
    pub async fn boost_and_wait(&self, key: &TaskKey, wait_budget: Duration) -> bool {
        let mut done_rx = {
            let Ok(guard) = self.tasks.lock() else {
                return false;
            };
            let Some(entry) = guard.get(key) else {
                return false;
            };
            entry.boosted.store(true, Ordering::Release);
            entry.boost_notify.notify_waiters();
            entry.done_rx.clone()
        };

        if *done_rx.borrow() {
            return true;
        }

        tokio::time::timeout(wait_budget, async move {
            while done_rx.changed().await.is_ok() {
                if *done_rx.borrow() {
                    return true;
                }
            }
            true
        })
        .await
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn reserves_interactive_permit_and_preempts_queued_background_task() {
        let sched = Arc::new(ConversionScheduler::new(2));
        assert_eq!(sched.max_concurrent(), 2);
        assert_eq!(sched.background_permits(), 1);

        // Saturate the single background permit with a long-running background task.
        let tok_blocker = sched.register_task(vec![TaskKey::Layout("bg-1".to_string())]);
        let _bg_guard = sched.acquire_for_task(&tok_blocker).await.unwrap();

        // Foreground upload must still acquire the reserved interactive permit immediately!
        let start = Instant::now();
        let fg_guard = tokio::time::timeout(Duration::from_millis(100), sched.acquire_foreground())
            .await
            .expect("foreground permit must not starve behind background work")
            .unwrap();
        assert!(start.elapsed() < Duration::from_millis(80));
        drop(fg_guard);

        // Queue a second background task that is blocked waiting on bg_sem.
        let sched2 = Arc::clone(&sched);
        let key_waiting = TaskKey::Tile("lay-1".to_string(), 0);
        let tok_waiting = sched.register_task(vec![key_waiting.clone()]);
        let worker = tokio::spawn(async move {
            let _guard = sched2.acquire_for_task(&tok_waiting).await.unwrap();
            tok_waiting.finish();
        });

        // Give the worker a moment to park on bg_sem.
        tokio::time::sleep(Duration::from_millis(15)).await;

        // Boosting key_waiting to Priority::Interactive must bypass bg_sem and finish well within 250ms!
        let completed = sched
            .boost_and_wait(&key_waiting, Duration::from_millis(250))
            .await;
        assert!(
            completed,
            "boosted tile task must preempt background queue via reserved permit"
        );
        worker.await.unwrap();
        tok_blocker.finish();
    }

    #[tokio::test]
    async fn boosted_blocked_task_transfers_bg_permit_and_never_starves_foreground() {
        let sched = Arc::new(ConversionScheduler::new(2));

        // 1. An unboosted background task holds bg_sem (1/1) and 1 total_sem permit.
        let tok_first_bg = sched.register_task(vec![TaskKey::Search("lay-0".to_string())]);
        let guard_first_bg = sched.acquire_for_task(&tok_first_bg).await.unwrap();

        // 2. A secondary layout task is queued on bg_sem, then boosted to Interactive while
        //    `tok_first_bg` still holds bg_sem, and stays blocked behind a gate.
        let boosted_key = TaskKey::Layout("paper-gated".to_string());
        let tok_boosted = sched.register_task(vec![boosted_key.clone()]);
        let boosted_started = Arc::new(Notify::new());
        let boosted_release = Arc::new(Notify::new());
        let sched_b = Arc::clone(&sched);
        let started_b = Arc::clone(&boosted_started);
        let release_b = Arc::clone(&boosted_release);
        let boosted_handle = tokio::spawn(async move {
            let _guard = sched_b.acquire_for_task(&tok_boosted).await.unwrap();
            started_b.notify_one();
            release_b.notified().await;
            tok_boosted.finish();
        });

        // 3. Queue N unboosted background tile tasks waiting on bg_sem.
        let mut tile_handles = Vec::new();
        for tile_id in 0..8u16 {
            let sched_t = Arc::clone(&sched);
            let tok_t = sched.register_task(vec![TaskKey::Tile("lay-0".to_string(), tile_id)]);
            tile_handles.push(tokio::spawn(async move {
                let _guard = sched_t.acquire_for_task(&tok_t).await.unwrap();
                tokio::time::sleep(Duration::from_millis(80)).await;
                tok_t.finish();
            }));
        }

        tokio::time::sleep(Duration::from_millis(15)).await;

        // Boost `paper-gated`: it immediately takes the 2nd total_sem permit via boost_bg_debt.
        let _ = sched
            .boost_and_wait(&boosted_key, Duration::from_millis(20))
            .await;
        tokio::time::timeout(Duration::from_millis(100), boosted_started.notified())
            .await
            .expect("boosted task must start immediately");

        // 4. Now `tok_first_bg` finishes and drops its PermitGuard!
        //    Its bg_sem permit MUST transfer to the blocked boosted task rather than waking
        //    the 8 queued unboosted tile tasks to consume the 2nd total_sem permit!
        drop(guard_first_bg);
        tok_first_bg.finish();
        tokio::time::sleep(Duration::from_millis(15)).await;

        // 5. Foreground upload MUST acquire its reserved permit in < 50 ms!
        let start = Instant::now();
        let fg_guard = tokio::time::timeout(Duration::from_millis(50), sched.acquire_foreground())
            .await
            .expect("foreground upload must not starve behind boosted + queued background tasks")
            .unwrap();
        assert!(start.elapsed() < Duration::from_millis(50));
        drop(fg_guard);

        // 6. Release the boosted task and verify all queued tile tasks finish cleanly and
        //    exact bg_sem + total_sem permit conservation holds afterward!
        boosted_release.notify_one();
        boosted_handle.await.unwrap();
        for h in tile_handles {
            h.await.unwrap();
        }
        assert_eq!(sched.bg_sem.available_permits(), 1);
        assert_eq!(sched.total_sem.available_permits(), 2);
        assert_eq!(sched.boost_bg_debt.load(Ordering::Acquire), 0);
    }
}
