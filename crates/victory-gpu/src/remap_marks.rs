//! Range bookkeeping shared by the write-watch journal and native tests.

use std::collections::BTreeMap;

/// Record a new generation only for the bytes actually remapped. Older
/// marks are disjoint; at most one can cross each end of the new range.
pub(crate) fn mark(
    map: &mut BTreeMap<usize, (usize, u64)>,
    from: usize,
    to: usize,
    generation: u64,
) {
    if to <= from {
        return;
    }
    if let Some((&s, &(e, g))) = map.range(..from).next_back()
        && e > from
    {
        map.insert(s, (from, g));
        if e > to {
            map.insert(to, (e, g));
        }
    }
    while let Some((&s, &(e, g))) = map.range(from..to).next() {
        map.remove(&s);
        if e > to {
            map.insert(to, (e, g));
        }
    }
    map.insert(from, (to, generation));
}

/// Take the marks of `[from, to)` no newer than `generation` out of the
/// map; the newer ones stay (a remap a copy did not read).
pub(crate) fn clear(
    map: &mut BTreeMap<usize, (usize, u64)>,
    from: usize,
    to: usize,
    generation: u64,
) {
    if to <= from {
        return;
    }
    // The one range that may start before `from`, then the ones that start
    // inside: nothing below them can overlap.
    let before = map
        .range(..=from)
        .next_back()
        .map(|(&s, &(e, g))| (s, e, g));
    let covered: Vec<(usize, usize, u64)> = before
        .filter(|&(_, e, _)| e > from)
        .into_iter()
        .chain(map.range(from..to).map(|(&s, &(e, g))| (s, e, g)))
        .collect();
    for (s, e, g) in covered {
        if g > generation {
            continue;
        }
        map.remove(&s);
        if s < from {
            map.insert(s, (from, g));
        }
        if e > to {
            map.insert(to, (e, g));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{clear, mark};
    use std::collections::BTreeMap;

    #[test]
    fn adjacent_remap_does_not_invalidate_an_already_read_range() {
        let mut marks = BTreeMap::new();
        mark(&mut marks, 100, 200, 1);
        let snapshot_generation = 1;
        mark(&mut marks, 200, 300, 2);
        clear(&mut marks, 100, 200, snapshot_generation);
        assert_eq!(marks, BTreeMap::from([(200, (300, 2))]));
    }

    #[test]
    fn overlapping_remap_keeps_only_the_newer_bytes_marked() {
        let mut marks = BTreeMap::new();
        mark(&mut marks, 100, 400, 1);
        let snapshot_generation = 1;
        mark(&mut marks, 175, 225, 2);
        clear(&mut marks, 100, 400, snapshot_generation);
        assert_eq!(marks, BTreeMap::from([(175, (225, 2))]));
        clear(&mut marks, 100, 400, 2);
        assert!(marks.is_empty());
    }

    #[test]
    fn remap_across_multiple_marks_preserves_both_boundaries() {
        let mut marks = BTreeMap::new();
        mark(&mut marks, 100, 200, 1);
        mark(&mut marks, 200, 250, 2);
        mark(&mut marks, 300, 400, 3);
        mark(&mut marks, 350, 350, 4);
        mark(&mut marks, 150, 350, 5);
        assert_eq!(
            marks,
            BTreeMap::from([(100, (150, 1)), (150, (350, 5)), (350, (400, 3))])
        );
        clear(&mut marks, 100, 400, 3);
        assert_eq!(marks, BTreeMap::from([(150, (350, 5))]));
    }
}
