//! Bounded best-effort diagnostics on the same monotonic clock as presents.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const CAPACITY: usize = 32768;
const OPEN: usize = 8192;
const BUSY: u64 = u64::MAX;
const NAMES: [&str; 20] = ["present", "mapped_lock", "mapped_probe", "mapped_fence", "storage_enqueue", "storage_submit", "storage_done", "storage_publish", "storage_submit_wait", "storage_work", "pipeline_queued", "pipeline_finished", "pipeline_first_wait", "copy_submit", "copy_fence_seen", "relay_handoff", "relay_seen", "storage_capacity_wait", "storage_unsubmitted_hold", "relay_flight_observed"];

#[derive(Clone, Copy)]
pub enum Stage { Present, MappedLock, MappedProbe, MappedFence, StorageEnqueue, StorageSubmit, StorageDone, StoragePublish, StorageSubmitWait, StorageWork, PipelineQueued, PipelineFinished, PipelineFirstWait, CopySubmit, CopyFenceSeen, RelayHandoff, RelaySeen, StorageCapacityWait, StorageUnsubmittedHold, RelayFlightObserved }

struct Slot { seq: AtomicU64, start: AtomicU64, end: AtomicU64, kind: AtomicU64 }
impl Slot {
    const fn new() -> Self { Self { seq: AtomicU64::new(0), start: AtomicU64::new(0), end: AtomicU64::new(0), kind: AtomicU64::new(0) } }
    fn read(&self) -> Option<Event> {
        let seq = self.seq.load(Ordering::Acquire);
        if seq == 0 || seq == BUSY { return None; }
        let event = Event { start: self.start.load(Ordering::Relaxed), end: self.end.load(Ordering::Relaxed), kind: self.kind.load(Ordering::Relaxed) as usize };
        (self.seq.load(Ordering::Acquire) == seq).then_some(event)
    }
}
#[derive(Clone, Copy)]
struct Event { start: u64, end: u64, kind: usize }
struct Ring { next: AtomicU64, lost: AtomicU64, slots: [Slot; CAPACITY], open_next: AtomicU64, open: [Slot; OPEN] }
impl Ring {
    const fn new() -> Self { Self { next: AtomicU64::new(0), lost: AtomicU64::new(0), slots: [const { Slot::new() }; CAPACITY], open_next: AtomicU64::new(0), open: [const { Slot::new() }; OPEN] } }
    fn record(&self, event: Event) {
        let seq = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let slot = &self.slots[(seq as usize - 1) % CAPACITY];
        let old = slot.seq.load(Ordering::Acquire);
        if old == BUSY || slot.seq.compare_exchange(old, BUSY, Ordering::Acquire, Ordering::Relaxed).is_err() { self.lost.fetch_add(1, Ordering::Relaxed); return; }
        if old != 0 { self.lost.fetch_add(1, Ordering::Relaxed); }
        slot.start.store(event.start, Ordering::Relaxed); slot.end.store(event.end, Ordering::Relaxed); slot.kind.store(event.kind as u64, Ordering::Relaxed);
        slot.seq.store(seq, Ordering::Release);
    }
    fn begin(&self, kind: Stage, start: u64) -> Option<(usize, u64)> {
        let seq = self.open_next.fetch_add(1, Ordering::Relaxed) + 1;
        for i in 0..8 {
            let index = (seq as usize + i) % OPEN;
            let slot = &self.open[index];
            if slot.seq.compare_exchange(0, BUSY, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                slot.start.store(start, Ordering::Relaxed); slot.end.store(start, Ordering::Relaxed); slot.kind.store(kind as u64, Ordering::Relaxed);
                slot.seq.store(seq, Ordering::Release); return Some((index, seq));
            }
        }
        self.lost.fetch_add(1, Ordering::Relaxed); None
    }
    fn end(&self, token: (usize, u64), end: u64) {
        let slot = &self.open[token.0];
        if slot.seq.compare_exchange(token.1, BUSY, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            let start = slot.start.load(Ordering::Relaxed);
            self.record(Event { start, end: end.max(start), kind: slot.kind.load(Ordering::Relaxed) as usize });
            slot.seq.store(0, Ordering::Release);
        }
    }
    fn summary(&self, start: u64, end: u64) -> String {
        let mut events: Vec<Event> = self.slots.iter().filter_map(Slot::read).filter(|e| e.start <= end && e.end >= start).collect();
        events.extend(self.open.iter().filter_map(Slot::read).filter(|e| e.start <= end).map(|mut e| { e.end = end; e }));
        format_summary(start, end, &events, self.lost.load(Ordering::Relaxed))
    }
}
fn format_summary(start: u64, end: u64, events: &[Event], lost: u64) -> String {
    let mut counts = [0u64; NAMES.len()]; let mut max = [0u64; NAMES.len()]; let mut top = Vec::new();
    for e in events.iter().filter(|e| e.start <= end && e.end >= start && e.kind < NAMES.len()) {
        let d = e.end.saturating_sub(e.start); counts[e.kind] += 1; max[e.kind] = max[e.kind].max(d); top.push((d, e.kind));
    }
    top.sort_unstable_by(|a, b| b.cmp(a));
    let stages = (0..NAMES.len()).filter(|&i| counts[i] != 0).map(|i| format!("{}:{}/{:.3}", NAMES[i], counts[i], max[i] as f64 / 1e6)).collect::<Vec<_>>().join(",");
    let longest = top.iter().take(5).map(|(d, i)| format!("{}:{:.3}", NAMES[*i], *d as f64 / 1e6)).collect::<Vec<_>>().join(",");
    format!("event-gap: gap_ms={:.3} lost_total={lost} stages=count/max_ms[{stages}] top_ms=[{longest}]", end.saturating_sub(start) as f64 / 1e6)
}
static RING: Ring = Ring::new();
fn enabled() -> bool { static ON: OnceLock<bool> = OnceLock::new(); *ON.get_or_init(|| std::env::var_os("VICTORY_EVENT_TIMELINE").is_none_or(|v| v != "0")) }
fn tick(at: Instant) -> u64 { static EPOCH: OnceLock<Instant> = OnceLock::new(); at.saturating_duration_since(*EPOCH.get_or_init(Instant::now)).as_nanos().min((u64::MAX - 1) as u128) as u64 }
pub fn point(kind: Stage) { point_at(kind, Instant::now()); }
pub fn point_at(kind: Stage, at: Instant) { if enabled() { let t = tick(at); RING.record(Event { start: t, end: t, kind: kind as usize }); } }
pub fn interval(kind: Stage, start: Instant, end: Instant) { if enabled() { RING.record(Event { start: tick(start), end: tick(end), kind: kind as usize }); } }
pub struct Span(Option<(usize, u64)>);
pub fn begin(kind: Stage) -> Span { Span(if enabled() { RING.begin(kind, tick(Instant::now())) } else { None }) }
#[derive(Clone, Copy)]
pub struct Token((usize, u64));
pub fn begin_token(kind: Stage) -> Option<Token> { if enabled() { RING.begin(kind, tick(Instant::now())).map(Token) } else { None } }
pub fn end_token(token: Option<Token>, at: Instant) { if let Some(token) = token { RING.end(token.0, tick(at)); } }
impl Drop for Span { fn drop(&mut self) { if let Some(token) = self.0.take() { RING.end(token, tick(Instant::now())); } } }
pub fn present(now: Instant, previous: Option<Instant>) {
    if !enabled() { return; }
    let t = tick(now); RING.record(Event { start: t, end: t, kind: Stage::Present as usize });
    if let Some(previous) = previous && now.saturating_duration_since(previous) > Duration::from_millis(250) {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let last = LAST.load(Ordering::Relaxed);
        if (last == 0 || t.saturating_sub(last) >= 5_000_000_000) && LAST.compare_exchange(last, t.max(1), Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            tracing::info!("{}", RING.summary(tick(previous), t));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn overlap_and_line() {
        let s = format_summary(100, 200, &[Event { start: 50, end: 150, kind: 1 }, Event { start: 201, end: 300, kind: 2 }], 3);
        println!("{s}"); assert_eq!(s, "event-gap: gap_ms=0.000 lost_total=3 stages=count/max_ms[mapped_lock:1/0.000] top_ms=[mapped_lock:0.000]");
    }
    #[test] fn overflow_and_open() {
        static RING_TEST: Ring = Ring::new();
        let ring = &RING_TEST;
        for i in 0..=CAPACITY { ring.record(Event { start: i as u64, end: i as u64, kind: 0 }); }
        assert_eq!(ring.lost.load(Ordering::Relaxed), 1);
        let token = ring.begin(Stage::MappedFence, 1).unwrap();
        assert!(ring.summary(2, 4).contains("mapped_fence:1/0.000")); ring.end(token, 5);
        let hold = ring.begin(Stage::StorageUnsubmittedHold, 100).unwrap();
        let wait = ring.begin(Stage::StorageCapacityWait, 120).unwrap();
        let open = ring.summary(150, 200);
        assert!(open.contains("storage_unsubmitted_hold:1/0.000"));
        assert!(open.contains("storage_capacity_wait:1/0.000"));
        ring.end(hold, 210); ring.end(wait, 220);
        assert!(ring.summary(150, 200).contains("storage_unsubmitted_hold:1/0.000"));
    }
    #[test] #[ignore] fn event_microbench() {
        static RING_BENCH: Ring = Ring::new();
        let ring = &RING_BENCH; let start = Instant::now();
        for i in 0..1_000_000 { ring.record(Event { start: i, end: i, kind: 0 }); }
        println!("event ns/op={:.1}", start.elapsed().as_nanos() as f64 / 1_000_000.0);
    }
}
