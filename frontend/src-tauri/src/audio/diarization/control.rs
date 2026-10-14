use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
    time::Duration,
};
use tokio::sync::{OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

static INFERENCE: OnceLock<Arc<Semaphore>> = OnceLock::new();
static ASR_WAITERS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static AUDIO_LOCKS: OnceLock<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();
static AUDIO_BLOCKS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
fn inference() -> Arc<Semaphore> {
    INFERENCE
        .get_or_init(|| Arc::new(Semaphore::new(1)))
        .clone()
}
struct Active {
    meeting: String,
    cancel: CancellationToken,
    done: CancellationToken,
    reason: Arc<Mutex<String>>,
}
pub struct ActiveGuard {
    pub cancel: CancellationToken,
    done: CancellationToken,
    reason: Arc<Mutex<String>>,
}
impl ActiveGuard {
    pub fn new(meeting: &str) -> Self {
        let guard = Self {
            cancel: CancellationToken::new(),
            done: CancellationToken::new(),
            reason: Arc::new(Mutex::new("cancelled".into())),
        };
        let previous = ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(Active {
                meeting: meeting.into(),
                cancel: guard.cancel.clone(),
                done: guard.done.clone(),
                reason: guard.reason.clone(),
            });
        if let Some(previous) = previous {
            previous.cancel.cancel();
        }
        // Registration precedes the barrier check: a concurrent deletion either
        // sees this registration or this check sees its already-published barrier.
        if audio_blocked(meeting) {
            guard.cancel.cancel();
        }
        guard
    }
    pub fn reason(&self) -> String {
        self.reason
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if active
            .as_ref()
            .is_some_and(|a| Arc::ptr_eq(&a.reason, &self.reason))
        {
            *active = None;
        }
        self.cancel.cancel();
        self.done.cancel();
    }
}
pub fn signal(meeting: Option<&str>, reason: &str) -> Option<CancellationToken> {
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = active
        .as_ref()
        .filter(|a| meeting.map_or(true, |m| m == a.meeting))
    {
        let mut existing = a.reason.lock().unwrap_or_else(|e| e.into_inner());
        // A resource preemption cannot undo an explicit cancellation or deletion.
        if !a.cancel.is_cancelled() || matches!(reason, "cancelled" | "missing_audio") {
            *existing = reason.into();
        }
        a.cancel.cancel();
        Some(a.done.clone())
    } else {
        None
    }
}
pub async fn cancel_and_wait(meeting: Option<&str>, reason: &str) -> Result<(), String> {
    if let Some(done) = signal(meeting, reason) {
        tokio::time::timeout(Duration::from_secs(5), done.cancelled())
            .await
            .map_err(|_| "cancellation_timeout")?;
    }
    Ok(())
}
pub async fn audio_lease(meeting: &str) -> OwnedMutexGuard<()> {
    let lock = {
        let mut locks = AUDIO_LOCKS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        locks.retain(|_, v| v.strong_count() > 0);
        if let Some(lock) = locks.get(meeting).and_then(Weak::upgrade) {
            lock
        } else {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            locks.insert(meeting.into(), Arc::downgrade(&lock));
            lock
        }
    };
    lock.lock_owned().await
}
pub fn audio_blocked(meeting: &str) -> bool {
    AUDIO_BLOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(meeting)
}
struct AudioBarrier(String);
impl AudioBarrier {
    fn new(meeting: &str) -> Self {
        let mut blocks = AUDIO_BLOCKS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *blocks.entry(meeting.into()).or_default() += 1;
        Self(meeting.into())
    }
}
impl Drop for AudioBarrier {
    fn drop(&mut self) {
        let mut blocks = AUDIO_BLOCKS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(count) = blocks.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                blocks.remove(&self.0);
            }
        }
    }
}
/// The field order releases the audio mutex before permitting another reader.
pub struct AudioMutationGuard {
    _lease: OwnedMutexGuard<()>,
    _barrier: AudioBarrier,
}
pub async fn audio_mutation_lease(
    meeting: &str,
    reason: &str,
) -> Result<AudioMutationGuard, String> {
    let barrier = AudioBarrier::new(meeting);
    let lease = tokio::time::timeout(Duration::from_secs(5), async {
        if let Some(done) = signal(Some(meeting), reason) {
            done.cancelled().await;
        }
        audio_lease(meeting).await
    })
    .await
    .map_err(|_| "cancellation_timeout")?;
    Ok(AudioMutationGuard {
        _lease: lease,
        _barrier: barrier,
    })
}
pub fn asr_pending() -> bool {
    ASR_WAITERS.load(Ordering::Acquire) > 0
}
pub struct AsrPermit {
    _permit: OwnedSemaphorePermit,
}
struct Waiting;
impl Drop for Waiting {
    fn drop(&mut self) {
        ASR_WAITERS.fetch_sub(1, Ordering::AcqRel);
    }
}
pub async fn acquire_asr() -> AsrPermit {
    ASR_WAITERS.fetch_add(1, Ordering::AcqRel);
    let waiting = Waiting;
    signal(None, "asr_priority");
    let permit = inference()
        .acquire_owned()
        .await
        .expect("inference semaphore never closed");
    drop(waiting);
    AsrPermit { _permit: permit }
}
pub fn try_diarization() -> Option<OwnedSemaphorePermit> {
    if asr_pending() {
        return None;
    }
    let permit = inference().try_acquire_owned().ok()?;
    // Close the check/acquire race when an ASR waiter registered concurrently.
    if asr_pending() {
        drop(permit);
        None
    } else {
        Some(permit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    #[tokio::test]
    async fn exclusive_audio_lease() {
        let a = audio_lease("test-a").await;
        assert!(
            tokio::time::timeout(Duration::from_millis(10), audio_lease("test-a"))
                .await
                .is_err()
        );
        drop(a);
        let _b = audio_lease("test-a").await;
    }
    #[tokio::test]
    async fn replacing_active_guard_cannot_erase_new_registration() {
        let _test = TEST_LOCK.lock().await;
        let old = ActiveGuard::new("old");
        let new = ActiveGuard::new("new");
        assert!(old.cancel.is_cancelled());
        drop(old);
        assert!(signal(Some("new"), "cancelled").is_some());
        assert!(new.cancel.is_cancelled());
        signal(Some("new"), "asr_priority");
        assert_eq!(new.reason(), "cancelled");
    }
    #[tokio::test]
    async fn deletion_barrier_catches_late_registration_and_clears_on_drop() {
        let _test = TEST_LOCK.lock().await;
        let mutation = audio_mutation_lease("late", "missing_audio").await.unwrap();
        assert!(audio_blocked("late"));
        let active = ActiveGuard::new("late");
        assert!(active.cancel.is_cancelled());
        drop(active);
        drop(mutation);
        assert!(!audio_blocked("late"));
    }
    #[tokio::test]
    async fn asr_waiters_preempt_and_abandoned_waiters_do_not_starve_diarization() {
        let _test = TEST_LOCK.lock().await;
        let held = try_diarization().unwrap();
        let active = ActiveGuard::new("asr");
        let waiting = tokio::spawn(acquire_asr());
        tokio::time::timeout(Duration::from_secs(1), active.cancel.cancelled())
            .await
            .unwrap();
        assert!(asr_pending());
        assert!(try_diarization().is_none());
        waiting.abort();
        let _ = waiting.await;
        assert!(!asr_pending());
        drop(held);
        drop(active);
        let asr = acquire_asr().await;
        assert!(try_diarization().is_none());
        drop(asr);
        assert!(try_diarization().is_some());
    }
}
