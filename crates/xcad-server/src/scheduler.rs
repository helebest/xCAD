use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Notify, OwnedSemaphorePermit, Semaphore};

/// Unique key identifying an asynchronous conversion or pack-write work item.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TaskKey {
    Layout(String),
    Tile(String, u16),
    Search(String),
}

struct TaskEntry {
    boosted: Arc<AtomicBool>,
    boost_notify: Arc<Notify>,
    done_rx: watch::Receiver<bool>,
}

/// RAII handle guarding concurrency permits acquired from `ConversionScheduler`.
pub struct PermitGuard {
    _bg: Option<OwnedSemaphorePermit>,
    _total: OwnedSemaphorePermit,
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
            _bg: None,
            _total: total,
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
            return self.acquire_foreground().await;
        }

        let bg_fut = self.bg_sem.clone().acquire_owned();
        tokio::pin!(bg_fut);

        tokio::select! {
            biased;
            () = &mut boost_fut => {
                self.acquire_foreground().await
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
                    _bg: Some(bg),
                    _total: total,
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
}
