//! Shared cancellation state for import and BPM worker threads.
use std::collections::{HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

/// Tracks registered imports. `false` means registered but not cancelled.
pub static CANCELLED_IMPORTS: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
/// Requests that arrive before an import registers its ID.
pub static EARLY_CANCELLATIONS: Mutex<VecDeque<(String, Instant)>> = Mutex::new(VecDeque::new());
pub(crate) const EARLY_CANCEL_TTL: Duration = Duration::from_secs(30);

thread_local! {
    pub static IMPORT_CONTEXT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    pub static BPM_CONTEXT: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) };
    pub(crate) static PREFETCH_CANCELLED: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

pub fn bpm_cancelled() -> bool {
    BPM_CONTEXT.with(|flag| {
        flag.borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    })
}

pub fn import_cancelled(job_id: &str) -> bool {
    let active = CANCELLED_IMPORTS
        .get_or_init(Default::default)
        .lock()
        .map(|jobs| jobs.get(job_id).copied().unwrap_or(false))
        .unwrap_or(false);
    active
        || EARLY_CANCELLATIONS
            .lock()
            .map(|mut pending| {
                pending.retain(|(_, time)| time.elapsed() < EARLY_CANCEL_TTL);
                pending.iter().any(|(id, _)| id == job_id)
            })
            .unwrap_or(false)
}

pub fn import_unmark_cancelled(job_id: &str) {
    if let Ok(mut jobs) = CANCELLED_IMPORTS.get_or_init(Default::default).lock() {
        jobs.remove(job_id);
    }
}

/// Check the current thread's job from shared parsing and analysis code.
/// A BPM cancellation takes precedence if both contexts are set.
pub fn check_cancelled() -> Result<(), String> {
    if bpm_cancelled() {
        return Err("BPM analysis cancelled".into());
    }
    if PREFETCH_CANCELLED.with(|flag| {
        flag.borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }) {
        return Err("audio prefetch cancelled".into());
    }
    if IMPORT_CONTEXT.with(|context| context.borrow().as_deref().is_some_and(import_cancelled)) {
        Err("import cancelled".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_contexts_are_thread_local_and_keep_error_priority() {
        let id = "core-cancellation-test";
        CANCELLED_IMPORTS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(id.into(), true);
        IMPORT_CONTEXT.with(|context| *context.borrow_mut() = Some(id.into()));
        assert_eq!(check_cancelled().unwrap_err(), "import cancelled");
        assert!(std::thread::spawn(check_cancelled).join().unwrap().is_ok());
        BPM_CONTEXT.with(|context| *context.borrow_mut() = Some(Arc::new(AtomicBool::new(true))));
        assert_eq!(check_cancelled().unwrap_err(), "BPM analysis cancelled");
        BPM_CONTEXT.with(|context| *context.borrow_mut() = None);
        IMPORT_CONTEXT.with(|context| *context.borrow_mut() = None);
        import_unmark_cancelled(id);
        assert!(check_cancelled().is_ok());
    }
}
