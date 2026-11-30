//! Bounded submission history and fence deadline detection.
use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

#[derive(Clone, Default)]
pub(crate) struct Record {
    pub frame: u64,
    pub lists: usize,
    // These are process-wide totals sampled at submission, not per-list counts.
    pub draws_total: u64,
    pub dispatches_total: u64,
    pub pipelines: Vec<String>,
}

impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record")
            .field("frame", &self.frame)
            .field("lists", &self.lists)
            .field("draws_total", &self.draws_total)
            .field("dispatches_total", &self.dispatches_total)
            .field("pipelines", &self.pipelines)
            .finish()
    }
}

#[derive(Default)]
struct History(VecDeque<Record>);

impl History {
    fn push(&mut self, record: Record) {
        if self.0.len() == 16 {
            self.0.pop_front();
        }
        self.0.push_back(record);
    }
}

#[derive(Default)]
struct Deadlines {
    warned_3: bool,
    warned_8: bool,
}

impl Deadlines {
    fn check(&mut self, elapsed: Duration, completed: bool) -> Option<u8> {
        if completed {
            return None;
        }
        if elapsed >= Duration::from_secs(8) && !self.warned_8 {
            self.warned_3 = true;
            self.warned_8 = true;
            Some(8)
        } else if elapsed >= Duration::from_secs(3) && !self.warned_3 {
            self.warned_3 = true;
            Some(3)
        } else {
            None
        }
    }
}

#[cfg(any(windows, test))]
struct State<T> {
    history: History,
    pending: Vec<T>,
}

#[cfg(any(windows, test))]
impl<T> Default for State<T> {
    fn default() -> Self {
        Self { history: History::default(), pending: Vec::new() }
    }
}

#[cfg(any(windows, test))]
fn collect_pending<T>(state: &std::sync::Mutex<State<T>>, pending: &mut Vec<T>) {
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    pending.append(&mut state.pending);
}

#[cfg(windows)]
mod runtime {
    use super::*;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

    struct Pending {
        fence: ID3D12Fence,
        value: u64,
        since: Instant,
        deadlines: Deadlines,
    }

    static STATE: OnceLock<Mutex<State<Pending>>> = OnceLock::new();

    fn state() -> &'static Mutex<State<Pending>> {
        STATE.get_or_init(|| {
            std::thread::Builder::new()
                .name("gpu-hangdog".into())
                .spawn(watch)
                .expect("start GPU watchdog");
            Mutex::new(State::default())
        })
    }

    fn watch() {
        let mut pending_fences: Vec<Pending> = Vec::new();
        loop {
            std::thread::sleep(Duration::from_millis(250));
            collect_pending(state(), &mut pending_fences);
            let mut overdue = Vec::new();
            pending_fences.retain_mut(|pending| {
                // SAFETY: the COM fence is kept alive by Pending.
                let completed = unsafe { pending.fence.GetCompletedValue() };
                if completed == u64::MAX || completed >= pending.value {
                    return false;
                }
                if let Some(seconds) = pending.deadlines.check(pending.since.elapsed(), false) {
                    overdue.push((pending.value, seconds));
                }
                true
            });
            if !overdue.is_empty() {
                let history = {
                    let state = state().lock().unwrap_or_else(|e| e.into_inner());
                    state.history.0.iter().rev().cloned().collect::<Vec<_>>()
                };
                for (value, seconds) in overdue {
                    tracing::warn!("GPU fence overdue {seconds} s: value={value}, newest first: {:?}", history);
                }
            }
        }
    }

    pub(crate) fn record(record: Record) {
        state().lock().unwrap_or_else(|e| e.into_inner()).history.push(record);
    }

    pub(crate) fn fence_started(fence: &ID3D12Fence, value: u64) {
        state().lock().unwrap_or_else(|e| e.into_inner()).pending.push(Pending {
            fence: fence.clone(),
            value,
            since: Instant::now(),
            deadlines: Deadlines::default(),
        });
    }

    pub(crate) fn dump() {
        let history = {
            let state = state().lock().unwrap_or_else(|e| e.into_inner());
            state.history.0.iter().rev().cloned().collect::<Vec<_>>()
        };
        tracing::warn!("GPU fence overdue device removal: newest first: {:?}", history);
    }
}

#[cfg(windows)]
pub(crate) use runtime::{dump, fence_started, record};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_collected_before_poll_preserves_concurrent_submissions() {
        let state = std::sync::Mutex::new(State::<u64>::default());
        state.lock().unwrap().pending.push(1);
        let mut pending = Vec::new();
        collect_pending(&state, &mut pending);
        pending.retain_mut(|value| {
            // Simulate a submission during the external fence query.
            state.try_lock().expect("poll must not hold the submission lock").pending.push(2);
            *value != 1
        });
        collect_pending(&state, &mut pending);
        assert_eq!(pending, vec![2]);
    }

    #[test]
    fn ring_keeps_last_sixteen_newest_first() {
        let mut history = History::default();
        for frame in 0..20 {
            history.push(Record { frame, ..Default::default() });
        }
        let frames: Vec<_> = history.0.iter().rev().map(|r| r.frame).collect();
        assert_eq!(frames, (4..20).rev().collect::<Vec<_>>());
    }

    #[test]
    fn record_debug_includes_submission_details() {
        let record = Record {
            frame: 11,
            lists: 2,
            draws_total: 31,
            dispatches_total: 5,
            pipelines: vec!["example".into()],
        };
        assert_eq!(
            format!("{record:?}"),
            r#"Record { frame: 11, lists: 2, draws_total: 31, dispatches_total: 5, pipelines: ["example"] }"#,
        );
    }

    #[test]
    fn fake_fence_warns_once_per_deadline() {
        let mut deadlines = Deadlines::default();
        let check = |d: &mut Deadlines, secs, completed| d.check(Duration::from_secs(secs), completed);
        assert_eq!(check(&mut deadlines, 2, false), None);
        assert_eq!(check(&mut deadlines, 3, false), Some(3));
        assert_eq!(check(&mut deadlines, 4, false), None);
        assert_eq!(check(&mut deadlines, 8, false), Some(8));
        assert_eq!(check(&mut deadlines, 9, false), None);
        assert_eq!(check(&mut Deadlines::default(), 9, true), None);
    }
}
