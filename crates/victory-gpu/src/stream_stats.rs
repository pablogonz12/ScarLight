//! Lock-free, bounded latency histograms for streaming diagnostics.
use std::sync::atomic::{AtomicU64, Ordering};

/// Upper bounds in milliseconds. The last bucket includes larger values.
const BOUNDS: [u64; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, u64::MAX];

pub struct Histogram {
    buckets: [AtomicU64; BOUNDS.len()],
    max: AtomicU64,
}

impl Histogram {
    pub const fn new() -> Self {
        Self { buckets: [const { AtomicU64::new(0) }; BOUNDS.len()], max: AtomicU64::new(0) }
    }

    pub fn record(&self, ms: u64) {
        let bucket = BOUNDS.iter().position(|&bound| ms <= bound).unwrap_or(BOUNDS.len() - 1);
        self.buckets[bucket].fetch_add(1, Ordering::Relaxed);
        self.max.fetch_max(ms, Ordering::Relaxed);
    }

    /// Approximate percentile upper bounds and exact observed maximum.
    pub fn take(&self) -> (u64, u64, u64) {
        let counts = self.buckets.each_ref().map(|bucket| bucket.swap(0, Ordering::Relaxed));
        let max = self.max.swap(0, Ordering::Relaxed);
        (percentile(&counts, 50, max), percentile(&counts, 95, max), max)
    }
}

impl Default for Histogram {
    fn default() -> Self { Self::new() }
}

fn percentile(counts: &[u64; BOUNDS.len()], percent: u64, max: u64) -> u64 {
    let total: u64 = counts.iter().sum();
    if total == 0 { return 0; }
    let rank = (total * percent).div_ceil(100);
    let mut seen = 0;
    for (i, count) in counts.iter().enumerate() {
        seen += count;
        if seen >= rank { return BOUNDS[i].min(max); }
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_and_interval_reset() {
        let h = Histogram::new();
        assert_eq!(h.take(), (0, 0, 0));
        for _ in 0..95 { h.record(3); }
        for _ in 0..5 { h.record(9000); }
        assert_eq!(h.take(), (4, 4, 9000));
        assert_eq!(h.take(), (0, 0, 0));
        h.record(50_000);
        assert_eq!(h.take(), (50_000, 50_000, 50_000));
    }
}
