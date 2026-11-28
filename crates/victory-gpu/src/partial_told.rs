//! Notification-aware partial-read decision (adapted from commit 2b199b046).

pub(crate) fn enabled() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_BUDGET.with(|slot| slot.borrow().as_ref().map(|(_, _, on)| *on)) { return on; }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PARTIAL_TOLD").is_some_and(|v| v == "1"))
}

/// A conservative opt-in trial limit, not a bound on normal reads or copies.
const EARLY_BYTES: usize = 1024 * 1024;
const EARLY_FRAMES: u64 = 8;

pub(crate) struct Budget {
    cap: usize,
    state: std::sync::Mutex<(Option<u64>, usize)>,
}

impl Budget {
    const fn new(cap: usize) -> Self {
        Self { cap, state: std::sync::Mutex::new((None, 0)) }
    }

    fn admit(&self, frame: u64, size: usize) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.0.is_some_and(|epoch| frame < epoch) { return false; }
        if state.0 != Some(frame) { *state = (Some(frame), 0); }
        let Some(total) = state.1.checked_add(size) else { return false };
        if total > self.cap { return false; }
        state.1 = total;
        true
    }
}

static EARLY_BUDGET: Budget = Budget::new(EARLY_BYTES);

#[cfg(test)]
thread_local! {
    static TEST_BUDGET: std::cell::RefCell<Option<(std::sync::Arc<Budget>, std::sync::Arc<std::sync::atomic::AtomicU64>, bool)>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn frame() -> u64 {
    #[cfg(test)]
    if let Some(frame) = TEST_BUDGET.with(|slot| slot.borrow().as_ref().map(|(_, frame, _)| frame.load(std::sync::atomic::Ordering::Relaxed))) {
        return frame;
    }
    crate::frame::current()
}

/// Admit a notification-driven early read. The caller holds the texture's
/// lock and sets its early stamp only after this returns true. The budget lock
/// is released here, before any title memory is copied.
pub(crate) fn admit_early(last_early: Option<u64>, frame: u64, size: usize) -> bool {
    if last_early.is_some_and(|last| frame < last.saturating_add(EARLY_FRAMES)) { return false; }
    #[cfg(test)]
    if let Some(result) = TEST_BUDGET.with(|slot| slot.borrow().as_ref().map(|(budget, _, _)| budget.admit(frame, size))) {
        return result;
    }
    EARLY_BUDGET.admit(frame, size)
}

#[cfg(test)]
pub(crate) fn test_budget() -> std::sync::Arc<Budget> {
    std::sync::Arc::new(Budget::new(EARLY_BYTES))
}

#[cfg(test)]
pub(crate) fn test_scope(budget: std::sync::Arc<Budget>, frame: std::sync::Arc<std::sync::atomic::AtomicU64>) -> impl Drop {
    test_scope_switch(budget, frame, true)
}

#[cfg(test)]
pub(crate) fn test_scope_switch(budget: std::sync::Arc<Budget>, frame: std::sync::Arc<std::sync::atomic::AtomicU64>, on: bool) -> impl Drop {
    type Binding = (std::sync::Arc<Budget>, std::sync::Arc<std::sync::atomic::AtomicU64>, bool);
    struct Restore(Option<Binding>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_BUDGET.with(|slot| { slot.replace(self.0.take()); });
        }
    }
    Restore(TEST_BUDGET.with(|slot| slot.replace(Some((budget, frame, on)))))
}

/// A told change may bypass the 30-frame throttle, at most once per frame.
/// The caller retains an unconsumed notification until a read is performed.
pub(crate) fn waits(last: Option<u64>, frame: u64, told: bool, on: bool) -> bool {
    let within = last.is_some_and(|at| frame < at.saturating_add(30));
    within && (!(on && told) || last == Some(frame))
}

/// A first query establishes a watermark; historical journal entries are
/// not new notifications. Keep this separate from the read retry sentinel.
pub(crate) fn guard_notice(seen: &mut Option<u64>, now: u64, writes: &[(usize, u64)]) -> bool {
    let previous = *seen;
    *seen = Some(previous.map_or(now, |old| old.max(now)));
    previous.is_some_and(|old| writes.iter().any(|&(_, written)| written > old))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_told_bounded_parallel_stale_and_oversize() {
        use std::sync::{Arc, Barrier, mpsc};
        let budget = Arc::new(Budget::new(4));
        let barrier = Arc::new(Barrier::new(9));
        std::thread::scope(|scope| {
            let (resume, delayed) = mpsc::sync_channel::<()>(1);
            let old = budget.clone();
            let stale = scope.spawn(move || {
                delayed.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
                old.admit(17, 1)
            });
            let mut workers = Vec::new();
            for _ in 0..8 {
                let budget = budget.clone();
                let barrier = barrier.clone();
                workers.push(scope.spawn(move || {
                    barrier.wait();
                    let a = budget.admit(17, 1);
                    barrier.wait();
                    barrier.wait();
                    let b = budget.admit(18, 1);
                    barrier.wait();
                    (a, b)
                }));
            }
            barrier.wait();
            barrier.wait();
            assert_eq!(*budget.state.lock().unwrap(), (Some(17), 4));
            barrier.wait();
            barrier.wait();
            assert_eq!(*budget.state.lock().unwrap(), (Some(18), 4));
            resume.send(()).unwrap();
            assert!(!stale.join().unwrap());
            assert_eq!(*budget.state.lock().unwrap(), (Some(18), 4));
            let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
            assert_eq!(results.iter().filter(|r| r.0).count(), 4);
            assert_eq!(results.iter().filter(|r| r.1).count(), 4);
        });
        assert!(!budget.admit(19, 5));
        assert_eq!(*budget.state.lock().unwrap(), (Some(19), 0));
        assert!(!budget.admit(18, 1));
        let overflow = Budget::new(usize::MAX);
        assert!(overflow.admit(1, usize::MAX));
        assert!(!overflow.admit(1, 1));
        let _scope = test_scope(test_budget(), Arc::new(std::sync::atomic::AtomicU64::new(10)));
        assert!(!admit_early(Some(10), 17, 1));
        assert!(admit_early(Some(10), 18, 1));
    }

    #[test]
    fn partial_told_guard_notice_does_not_replay_old_journal_entries() {
        let mut seen = None;
        assert!(!guard_notice(&mut seen, 12, &[(0, 4), (1, 12)]));
        assert!(!guard_notice(&mut seen, 13, &[(0, 4), (1, 12)]));
        assert!(guard_notice(&mut seen, 14, &[(0, 14), (1, 12)]));
        assert!(!guard_notice(&mut seen, 12, &[(0, 4)]));
        assert!(!guard_notice(&mut seen, 15, &[(0, 14), (1, 12)]));
        assert!(guard_notice(&mut seen, 16, &[(1, 16)]));
    }

    // Synthetic seam: notifications and partially mapped bytes are supplied
    // here, not by the OS guard or the staging/detile/upload machinery.
    #[test]
    fn partial_told_synthetic_read_and_retry() {
        struct Probe {
            last: Option<u64>,
            pending: bool,
            image: Vec<u8>,
            reads: usize,
            changes: usize,
        }
        impl Probe {
            fn check(&mut self, frame: u64, notice: bool, on: bool, pages: &[Option<u8>]) {
                self.pending |= on && notice;
                if waits(self.last, frame, self.pending, on) { return; }
                self.pending = false;
                self.last = Some(frame);
                self.reads += 1;
                let bytes: Vec<_> = pages.iter().map(|b| b.unwrap_or(0)).collect();
                if self.image != bytes && bytes.iter().any(|&b| b != 0) {
                    self.image = bytes;
                    self.changes += 1;
                }
            }
        }
        let mut p = Probe { last: None, pending: false, image: vec![], reads: 0, changes: 0 };
        let old = [Some(7), None, Some(9)];
        let new = [Some(7), Some(42), Some(9)];
        p.check(10, false, true, &old);
        p.check(11, false, true, &new);
        assert_eq!((p.reads, p.changes), (1, 1));
        p.check(11, true, true, &new);
        assert_eq!(p.image, [7, 42, 9]);
        assert_eq!((p.reads, p.changes), (2, 2));
        for _ in 0..100 { p.check(11, true, true, &new); }
        assert_eq!((p.reads, p.changes), (2, 2));
        p.check(12, false, true, &new);
        assert_eq!((p.reads, p.changes), (3, 2));
        p.check(13, true, true, &new);
        assert_eq!((p.reads, p.changes), (4, 2));
        let mut off = Probe { last: None, pending: false, image: vec![], reads: 0, changes: 0 };
        off.check(10, false, false, &old);
        off.check(11, true, false, &new);
        assert_eq!((off.reads, off.changes, &off.image[..]), (1, 1, &[7, 0, 9][..]));
        off.check(40, false, false, &new);
        assert_eq!((off.reads, off.changes, &off.image[..]), (2, 2, &[7, 42, 9][..]));
        for frame in 0..70 {
            for told in [false, true] {
                assert_eq!(waits(Some(10), frame, told, false), frame < 40);
            }
        }
    }
}
