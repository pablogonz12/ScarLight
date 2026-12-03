//! Page-span planning for submission write watch. Addresses are never dereferenced.

/// The runtime tracks 64 KiB blocks rather than separate kernel pages.
pub(crate) const PAGE: usize = 64 << 10;
/// Keep the existing batching distance for buffer copies.
pub(crate) const COPY_GAP: usize = (8 << 20) / PAGE;
/// Large texture spans favor walking fewer pages over combining distant asks.
pub(crate) const TEXTURE_GAP: usize = (256 << 10) / PAGE;
/// Limit the answer buffer for a group. A range larger than this stays alone.
const MAX_GROUP_PAGES: usize = (1 << 30) / PAGE;

pub(crate) fn texture_gap_pages(kib: u64) -> usize {
    (kib / (PAGE / 1024) as u64).min(MAX_GROUP_PAGES as u64) as usize
}

/// Convert nonempty byte ranges to sorted, exclusive-end page ranges.
pub(crate) fn page_pieces(ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut pieces: Vec<_> = ranges
        .iter()
        .filter(|&&(start, end)| start < end)
        .map(|&(start, end)| (start / PAGE, end.div_ceil(PAGE)))
        .collect();
    pieces.sort_unstable();
    pieces
}

/// Group sorted pieces, retaining each piece so a failed ask can split the group.
pub(crate) fn groups(
    mut pieces: &[(usize, usize)],
    gap: usize,
) -> impl Iterator<Item = &[(usize, usize)]> {
    std::iter::from_fn(move || {
        let &(first, mut last) = pieces.first()?;
        let mut count = 1;
        for &(start, end) in &pieces[1..] {
            let joined_end = last.max(end);
            if gap == 0 || start > last + gap || joined_end - first > MAX_GROUP_PAGES {
                break;
            }
            last = joined_end;
            count += 1;
        }
        let (group, rest) = pieces.split_at(count);
        pieces = rest;
        Some(group)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        COPY_GAP, MAX_GROUP_PAGES, PAGE, TEXTURE_GAP, groups, page_pieces, texture_gap_pages,
    };

    #[test]
    fn byte_spans_round_outward_and_sort_in_page_order() {
        let pieces = page_pieces(&[(8 * PAGE + 5, 9 * PAGE), (3 * PAGE - 2, 3 * PAGE + 5)]);
        assert_eq!(pieces, [(2, 4), (8, 9)]);
    }

    #[test]
    fn two_distant_textures_keep_their_own_page_spans() {
        let pieces = page_pieces(&[(108 * PAGE, 116 * PAGE), (8 * PAGE, 16 * PAGE)]);
        let copy_groups: Vec<_> = groups(&pieces, COPY_GAP).collect();
        let texture_groups: Vec<_> = groups(&pieces, TEXTURE_GAP).collect();

        assert_eq!(copy_groups, [&[(8, 16), (108, 116)][..]]);
        assert_eq!(texture_groups, [&[(8, 16)][..], &[(108, 116)][..]]);
    }

    #[test]
    fn texture_gap_override_can_keep_touching_spans_separate() {
        let pieces = [(8, 10), (10, 12)];
        let grouped: Vec<_> = groups(&pieces, texture_gap_pages(256)).collect();
        let separate: Vec<_> = groups(&pieces, texture_gap_pages(0)).collect();

        assert_eq!(texture_gap_pages(256), TEXTURE_GAP);
        assert_eq!(grouped, [&pieces[..]]);
        assert_eq!(separate, [&pieces[..1], &pieces[1..]]);
    }

    #[test]
    fn texture_group_uses_the_furthest_end_and_keeps_a_singleton() {
        let pieces = [(8, 20), (9, 10), (24, 25), (30, 31)];
        let planned: Vec<_> = groups(&pieces, TEXTURE_GAP).collect();

        assert_eq!(planned, [&pieces[..3], &pieces[3..]]);
    }

    #[test]
    fn a_group_can_reach_the_span_limit_but_cannot_grow_past_it() {
        let pieces = [
            (8, 10),
            (10, MAX_GROUP_PAGES + 8),
            (MAX_GROUP_PAGES + 8, MAX_GROUP_PAGES + 9),
        ];
        let planned: Vec<_> = groups(&pieces, COPY_GAP).collect();

        assert_eq!(planned, [&pieces[..2], &pieces[2..]]);
    }
}
