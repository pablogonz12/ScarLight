//! Notification-aware partial-read decision (adapted from commit 2b199b046).

pub(crate) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PARTIAL_TOLD").is_some_and(|v| v == "1"))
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
