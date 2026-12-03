//! The ranges a submission's copies took, as the ranges themselves.
//!
//! A submission records the same big buffer many times, in small pieces: the
//! heap's ready list alone adds some 4,100 copies. Merging them into one
//! `start..end` per copy (what this module replaces) made every refresh ask
//! the write watch, and read the title, over the gaps between the pieces: a
//! 4 MiB window asked for a few KiB of vertices walked its whole 4 MiB in
//! the kernel, and pages between the pieces the copy had never taken were
//! copied whole. The bytes the title asked for, and the bytes that reach the
//! copy, are the same either way; only the span walked changes.

use std::sync::OnceLock;

/// Converts an address and byte count to a nonempty exclusive-end range.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn byte_range(address: usize, len: usize) -> Option<(usize, usize)> {
    if len == 0 {
        return None;
    }
    address.checked_add(len).map(|end| (address, end))
}

/// Whether refreshes are the ranges a copy took rather than one span over
/// them (`VICTORY_REFRESH_RUNS`, on by default; `=0` is the old shape).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_REFRESH_RUNS").is_none_or(|v| v != "0"))
}

/// The most runs one copy keeps: past this the pieces are merged into the
/// span over them (the title asks for a buffer in thousands of pieces in a
/// bad frame, and a run each would cost more than the span).
pub(crate) const MOST_RUNS: usize = 64;

/// Adds `[from, to)` to a copy's runs, merging it with the runs it touches.
pub(crate) fn add(runs: &mut Vec<(usize, usize)>, from: usize, to: usize) {
    // Runs stay sorted and disjoint. A range at or beyond the last run's
    // start is common for ordered submissions and need not search the prefix.
    let at = match runs.last_mut() {
        Some(last) if from >= last.0 => {
            if from <= last.1 {
                last.1 = last.1.max(to);
                return;
            }
            runs.len()
        }
        _ => runs.partition_point(|&(_, end)| end < from),
    };
    let touching = runs[at..].partition_point(|&(start, _)| start <= to);
    if touching != 0 {
        // All touching runs are contiguous. Move the surviving tail once,
        // not once for every run the new interval joins.
        let end = runs[at + touching - 1].1.max(to);
        runs[at] = (runs[at].0.min(from), end);
        if touching > 1 {
            runs.drain(at + 1..at + touching);
        }
    } else if runs.len() == MOST_RUNS {
        // This disjoint range would immediately collapse the list. Fold it
        // in directly without allocating space for a transient 65th item.
        let span = (from.min(runs[0].0), to.max(runs[MOST_RUNS - 1].1));
        runs.truncate(1);
        runs[0] = span;
    } else {
        runs.insert(at, (from, to));
    }
}

#[cfg(test)]
mod tests {
    use super::{add, byte_range, MOST_RUNS};

    #[test]
    fn byte_range_converts_address_and_length_to_exclusive_end() {
        assert_eq!(byte_range(0x1000, 0x200), Some((0x1000, 0x1200)));
        assert_eq!(byte_range(0, 1), Some((0, 1)));
        assert_eq!(byte_range(usize::MAX - 1, 1), Some((usize::MAX - 1, usize::MAX)));
    }

    #[test]
    fn byte_range_skips_empty_and_overflowing_ranges() {
        assert_eq!(byte_range(0x1000, 0), None);
        assert_eq!(byte_range(usize::MAX, 0), None);
        assert_eq!(byte_range(usize::MAX, 1), None);
        assert_eq!(byte_range(usize::MAX - 1, 2), None);
    }

    #[test]
    fn pieces_of_one_copy_are_runs_not_the_span_between_them() {
        // A 4 MiB window asked for 8 KiB at each end: the old shape made one
        // 4 MiB refresh (it walked the gap in the kernel and copied it).
        let mut runs = Vec::new();
        add(&mut runs, 0, 0x2000);
        add(&mut runs, 0x3ff000, 0x400000);
        assert_eq!(runs, vec![(0, 0x2000), (0x3ff000, 0x400000)]);
        // The shape this replaces: `Batch::add` kept one span per copy.
        assert_ne!(runs, vec![(0, 0x400000)]);
        // Adjacent and overlapping pieces are one run.
        add(&mut runs, 0x2000, 0x3000);
        assert_eq!(runs, vec![(0, 0x3000), (0x3ff000, 0x400000)]);
        add(&mut runs, 0x2fff, 0x4000);
        assert_eq!(runs, vec![(0, 0x4000), (0x3ff000, 0x400000)]);
        add(&mut runs, 0x3f000, 0x3ff100);
        assert_eq!(runs, vec![(0, 0x4000), (0x3f000, 0x400000)]);
    }

    #[test]
    fn a_copy_with_too_many_pieces_falls_back_to_the_span_over_them() {
        let mut runs = Vec::new();
        for i in 0..=MOST_RUNS {
            add(&mut runs, i * 0x10_0000, i * 0x10_0000 + 0x1000);
        }
        assert_eq!(runs, vec![(0, MOST_RUNS * 0x10_0000 + 0x1000)]);
    }
    #[test]
    fn separate_copy_groups_keep_their_requested_bytes_and_gaps() {
        let sources: [[u8; 64]; 2] = std::array::from_fn(|group| {
            std::array::from_fn(|i| (1 + group * 64 + i) as u8)
        });
        let mut expected = [[0; 64]; 2];
        let mut plans = [Vec::new(), Vec::new()];
        // Appends, out-of-order inserts, a bridge joining several runs,
        // a contained range, repeats, and exact adjacency in the other group.
        let requests = [
            (0, 4, 8), (1, 32, 36), (0, 12, 16), (0, 24, 28),
            (1, 36, 40), (0, 32, 36), (0, 8, 25), (0, 14, 16),
            (1, 3, 7), (0, 4, 8), (1, 8, 11), (1, 7, 8),
        ];
        for (group, from, to) in requests {
            expected[group][from..to].copy_from_slice(&sources[group][from..to]);
            add(&mut plans[group], from, to);
        }
        assert_eq!(plans[0], [(4, 28), (32, 36)]);
        assert_eq!(plans[1], [(3, 11), (32, 40)]);
        let mut actual = [[0; 64]; 2];
        for (group, runs) in plans.iter().enumerate() {
            for &(from, to) in runs {
                actual[group][from..to].copy_from_slice(&sources[group][from..to]);
            }
        }
        assert_eq!(actual, expected);
    }

    #[test]
    fn disjoint_piece_at_capacity_collapses_without_growing_the_vector() {
        // Exercise a piece before, between and after the existing ranges.
        for extra in [1, 34, MOST_RUNS * 4 + 8] {
            let mut runs: Vec<_> = (0..MOST_RUNS)
                .map(|i| (4 + 4 * i, 5 + 4 * i))
                .collect::<Box<[_]>>()
                .into_vec();
            let reserved = runs.capacity();
            add(&mut runs, extra, extra + 1);
            assert_eq!(runs, [(4.min(extra), (1 + 4 * MOST_RUNS).max(extra + 1))]);
            assert_eq!(runs.capacity(), reserved);
        }
    }

}
