//! Pipeline timing summaries.

#[derive(Default)]
struct Interval {
    queued: u64,
    finished: u64,
    first: u64,
    not_ready: u64,
    p50: u64,
    p99: u64,
    max: u64,
    wait_max: u64,
}

fn interval_line(s: &Interval) -> String {
    format!("pipeline-timing: queued={} finished={} first_bound={} not_ready={} build_ms_p50/p99/max={}/{}/{} first_wait_max_ms={}",
        s.queued, s.finished, s.first, s.not_ready, s.p50, s.p99, s.max, s.wait_max)
}

fn slow_line(key: &str, kind: &str, origin: &str, queue_ms: &str, build_ms: u64) -> String {
    format!("pipeline-slow: key={key} kind={kind} origin={origin} queue_ms={queue_ms} build_ms={build_ms} disk_cache=unknown")
}

#[cfg(feature = "diagnostics")]
mod counters {
    use super::*;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    const BOUNDS: [u64; 17] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, u64::MAX];
    static QUEUED: AtomicU64 = AtomicU64::new(0);
    static FINISHED: AtomicU64 = AtomicU64::new(0);
    static FIRST: AtomicU64 = AtomicU64::new(0);
    static NOT_READY: AtomicU64 = AtomicU64::new(0);
    static MAX: AtomicU64 = AtomicU64::new(0);
    static WAIT: AtomicU64 = AtomicU64::new(0);
    static BUCKETS: [AtomicU64; BOUNDS.len()] = [const { AtomicU64::new(0) }; BOUNDS.len()];

    fn ms(d: Duration) -> u64 { d.as_millis().min(u64::MAX as u128) as u64 }

    fn start_reporter() {
        static REPORTER: OnceLock<()> = OnceLock::new();
        REPORTER.get_or_init(|| {
            std::thread::spawn(|| loop {
                std::thread::sleep(Duration::from_secs(5));
                let counts = BUCKETS.each_ref().map(|v| v.swap(0, Ordering::Relaxed));
                let max = MAX.swap(0, Ordering::Relaxed);
                let percentile = |percent: u64| {
                    let total: u64 = counts.iter().sum();
                    let rank = (total * percent).div_ceil(100);
                    if rank == 0 { return 0; }
                    let mut seen = 0;
                    for (count, bound) in counts.iter().zip(BOUNDS) {
                        seen += count;
                        if seen >= rank { return bound.min(max); }
                    }
                    max
                };
                let s = Interval {
                    queued: QUEUED.swap(0, Ordering::Relaxed),
                    finished: FINISHED.swap(0, Ordering::Relaxed),
                    first: FIRST.swap(0, Ordering::Relaxed),
                    not_ready: NOT_READY.swap(0, Ordering::Relaxed),
                    p50: percentile(50), p99: percentile(99), max,
                    wait_max: WAIT.swap(0, Ordering::Relaxed),
                };
                tracing::info!("{}", interval_line(&s));
            });
        });
    }

    pub(in crate::pipeline::make) fn queued() {
        crate::event_timeline::point(crate::event_timeline::Stage::PipelineQueued);
        start_reporter();
        QUEUED.fetch_add(1, Ordering::Relaxed);
    }

    pub(in crate::pipeline::make) fn first_bound(not_ready: bool) {
        FIRST.fetch_add(1, Ordering::Relaxed);
        if not_ready { NOT_READY.fetch_add(1, Ordering::Relaxed); }
    }

    pub(in crate::pipeline::make) fn first_wait(wait: Duration) {
        WAIT.fetch_max(ms(wait), Ordering::Relaxed);
    }

    pub(in crate::pipeline::make) fn finished(key: &str, kind: &str, origin: &str, queue: Option<Duration>, build: Duration, total: Option<Duration>) {
        crate::event_timeline::point(crate::event_timeline::Stage::PipelineFinished);
        start_reporter();
        FINISHED.fetch_add(1, Ordering::Relaxed);
        if let Some(total) = total {
            let total_ms = ms(total);
            let bucket = BOUNDS.iter().position(|b| total_ms <= *b).unwrap_or(BOUNDS.len() - 1);
            BUCKETS[bucket].fetch_add(1, Ordering::Relaxed);
            MAX.fetch_max(total_ms, Ordering::Relaxed);
        }
        if build > Duration::from_millis(250) {
            let queue_ms = queue.map_or_else(|| "unknown".to_owned(), |v| ms(v).to_string());
            tracing::info!("{}", slow_line(key, kind, origin, &queue_ms, ms(build)));
        }
    }
}

#[cfg(feature = "diagnostics")]
pub(super) use counters::{finished, first_bound, first_wait, queued};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_timing_lines() {
        let interval = interval_line(&Interval { queued: 3, finished: 2, first: 1, not_ready: 1, p50: 8, p99: 30, max: 30, wait_max: 7 });
        let slow = slow_line("abc", "compute", "creation", "12", 300);
        println!("{interval}");
        println!("{slow}");
        assert_eq!(interval, "pipeline-timing: queued=3 finished=2 first_bound=1 not_ready=1 build_ms_p50/p99/max=8/30/30 first_wait_max_ms=7");
        assert_eq!(slow, "pipeline-slow: key=abc kind=compute origin=creation queue_ms=12 build_ms=300 disk_cache=unknown");
    }
}
