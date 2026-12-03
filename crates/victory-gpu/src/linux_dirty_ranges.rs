use std::collections::BTreeMap;

/// Return the full registrations touched by the half-open range `[start, end)`.
pub(crate) fn overlapping_registrations(
    registrations: &BTreeMap<usize, usize>,
    start: usize,
    end: usize,
) -> Vec<(usize, usize)> {
    if start >= end {
        return Vec::new();
    }
    registrations
        .range(..end)
        .filter_map(|(&registered_start, &registered_end)| {
            (start < registered_end).then_some((registered_start, registered_end))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_range_inside_a_registration_touches_nothing() {
        let registrations = BTreeMap::from([(64, 128)]);
        assert!(overlapping_registrations(&registrations, 96, 96).is_empty());
    }

    #[test]
    fn adjacent_registrations_are_preserved() {
        let registrations = BTreeMap::from([(0, 64), (64, 128), (128, 192)]);
        assert_eq!(
            overlapping_registrations(&registrations, 64, 128),
            [(64, 128)]
        );
    }

    #[test]
    fn partial_overlaps_return_each_full_registration() {
        let registrations = BTreeMap::from([(0, 64), (128, 192), (192, 256)]);
        assert_eq!(
            overlapping_registrations(&registrations, 32, 160),
            [(0, 64), (128, 192)]
        );
    }
}
