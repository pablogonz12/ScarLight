//! Fences: a 64-bit value and the events waiting for it. Nothing runs on a
//! GPU yet, so only signals (the title's, later our queues') move one.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(any(windows, test))]
use std::sync::mpsc::{SyncSender, sync_channel};
#[cfg(any(windows, test))]
use std::time::{Duration, Instant};

use crate::object::{self, E_NOTIMPL, FENCE, HRESULT, Iid, Object, S_OK, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

pub(crate) const FENCE_IIDS: [Iid; 4] = [
    guid(
        0x0a753dcf,
        0xc4d8,
        0x4b91,
        [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
struct Fence {
    object: Object,
    /// Titles also read it straight from memory, at the fence's GPU
    /// address.
    value: AtomicU64,
    flags: u32,
    /// Events to set once the value reaches theirs (handles as integers).
    waiters: Mutex<Vec<(u64, usize)>>,
}

fn fence<'a>(this: This) -> &'a Fence {
    // SAFETY: called from fence methods only.
    unsafe { &*this.cast::<Fence>() }
}

pub(crate) extern "system" fn create(
    _: This,
    initial: u64,
    flags: u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    tracing::debug!(initial, flags, "fence");
    #[cfg(windows)]
    if block_ms() > 0 {
        // Initialize outside the blocking wait so it never pays thread
        // startup or waits for another caller to initialize the worker.
        PROGRESS.get_or_init(|| {
            start_progress_worker(|| {
                // Late flights can make held work due, and releasing that
                // work can create more flights with a signal behind them.
                crate::host::settle_for_fence();
                crate::queue::release_held(false);
                crate::host::settle_for_fence();
            })
            .map(|(send, _)| send)
            .inspect_err(|error| tracing::warn!(%error, "could not start fence progress worker"))
            .ok()
        });
    }
    let fence = Box::new(Fence {
        object: Object::new(&FUNCTIONS),
        value: AtomicU64::new(initial),
        flags,
        waiters: Mutex::new(Vec::new()),
    });
    object::hand_out(FENCE, fence, iid, &FENCE_IIDS, out)
}

fn set_event(event: usize) {
    #[cfg(windows)]
    // SAFETY: the title passed an event handle.
    unsafe {
        windows_sys::Win32::System::Threading::SetEvent(event as *mut c_void)
    };
    #[cfg(not(windows))]
    let _ = event;
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(
        FENCE,
        iid,
        object::is(iid, &FENCE_IIDS).then_some(this),
        out,
    )
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Fence>(this)
}
pub(crate) extern "system" fn completed(this: This) -> u64 {
    fence(this).value.load(Ordering::Acquire)
}
extern "system" fn set_event_on_completion(this: This, value: u64, event: *mut c_void) -> HRESULT {
    let fence = fence(this);
    if event.is_null() {
        if fence.value.load(Ordering::Acquire) >= value {
            return S_OK;
        }
        #[cfg(windows)]
        {
            let budget = Duration::from_millis(block_ms());
            if wait_for_value(
                &fence.value,
                value,
                budget,
                PROGRESS.get().and_then(Option::as_ref),
                |current, ms| {
                    // SAFETY: both addresses live for the call and refer to eight bytes.
                    unsafe {
                        windows_sys::Win32::System::Threading::WaitOnAddress(
                            (&raw const fence.value).cast(),
                            (&raw const current).cast(),
                            size_of::<u64>(),
                            ms,
                        );
                    }
                },
            ) {
                return S_OK;
            }
            if !budget.is_zero() {
                GAVE_UP.fetch_add(1, Ordering::Relaxed);
            }
        }
        tracing::warn!(value, "a blocking fence wait gave up");
        return E_NOTIMPL;
    }
    let mut waiters = fence.waiters.lock().unwrap_or_else(|e| e.into_inner());
    if fence.value.load(Ordering::Acquire) >= value {
        set_event(event as usize);
        return S_OK;
    }
    waiters.push((value, event as usize));
    S_OK
}

#[cfg(windows)]
static PROGRESS: std::sync::OnceLock<Option<SyncSender<()>>> = std::sync::OnceLock::new();

/// One running pass and at most one pending pass for all null-event waits.
#[cfg(any(windows, test))]
fn start_progress_worker(
    mut progress: impl FnMut() + Send + 'static,
) -> std::io::Result<(SyncSender<()>, std::thread::JoinHandle<()>)> {
    let (send, receive) = sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("victory-fence-progress".into())
        .spawn(move || {
            while receive.recv().is_ok() {
                progress();
            }
        })?;
    Ok((send, worker))
}

#[cfg(any(windows, test))]
fn wait_for_value(
    value: &AtomicU64,
    wanted: u64,
    budget: Duration,
    progress: Option<&SyncSender<()>>,
    mut sleep: impl FnMut(u64, u32),
) -> bool {
    let began = Instant::now();
    let current = value.load(Ordering::Acquire);
    if current >= wanted || budget.is_zero() {
        return current >= wanted;
    }
    if let Some(progress) = progress {
        // Only a unit request crosses to the worker. Waiting fence or stack
        // addresses cannot outlive the caller, and a full channel is fine.
        let _ = progress.try_send(());
    }
    loop {
        let current = value.load(Ordering::Acquire);
        if current >= wanted {
            return true;
        }
        let left = budget.saturating_sub(began.elapsed());
        if left.is_zero() {
            return false;
        }
        // Short slices also observe bottom-of-pipe writes that do not wake us.
        sleep(current, left.as_millis().clamp(1, 10) as u32);
    }
}

/// Keeps a fence live while it is held by a queue or a late submission.
#[cfg(windows)]
pub(crate) struct FenceRef(usize);

#[cfg(windows)]
impl FenceRef {
    pub(crate) fn new(this: This) -> Self {
        object::add_ref(this);
        Self(this as usize)
    }

    pub(crate) fn this(&self) -> This {
        self.0 as This
    }
}

#[cfg(windows)]
impl Drop for FenceRef {
    fn drop(&mut self) {
        release(self.this());
    }
}
/// Blocking waits on a fence's value that ran out of time (`tracing::warn`
/// at the time). One the signal wakes is not counted.
#[cfg(windows)]
pub(crate) static GAVE_UP: AtomicU64 = AtomicU64::new(0);

/// How long a null-event wait blocks before it fails instead of hanging
/// (`VICTORY_FENCE_BLOCK_MS`, 0: fail at once, as before).
#[cfg(windows)]
fn block_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("VICTORY_FENCE_BLOCK_MS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(250)
    })
}

/// Moves the fence to `value` and sets the events that waited for it.
pub(crate) fn set(this: This, value: u64) {
    let fence = fence(this);
    let mut waiters = fence.waiters.lock().unwrap_or_else(|e| e.into_inner());
    fence.value.store(value, Ordering::Release);
    waiters.retain(|&(wanted, event)| {
        let reached = wanted <= value;
        if reached {
            set_event(event);
        }
        !reached
    });
    drop(waiters);
    // A guest thread waiting on the value itself (no event) sleeps on this
    // address: it is woken here, and reads the new value.
    #[cfg(windows)]
    // SAFETY: the fence's value, which lives as long as the fence.
    unsafe {
        windows_sys::Win32::System::Threading::WakeByAddressAll((&raw const fence.value).cast());
    }
}
pub(crate) extern "system" fn signal(this: This, value: u64) -> HRESULT {
    set(this, value);
    // A queue may have waited for it: what it held runs now.
    #[cfg(windows)]
    crate::queue::release_held(false);
    S_OK
}

extern "system" fn creation_flags(this: This) -> u32 {
    fence(this).flags
}
/// Where the value lives (GPU addresses are CPU addresses).
extern "system" fn gpu_address(this: This) -> u64 {
    (&raw const fence(this).value) as u64
}

/// IUnknown 3, object 4, device child 1, fence 3, fence 1 (2, a console
/// one among them).
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<FENCE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    f[8] = completed as *const (); // 0x40
    f[9] = set_event_on_completion as *const (); // 0x48
    f[10] = signal as *const (); // 0x50
    f[11] = creation_flags as *const (); // 0x58
    f[12] = gpu_address as *const (); // 0x60
    Table(f)
};

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc::{RecvTimeoutError, TryRecvError, TrySendError};

    fn poll(_: u64, ms: u32) {
        std::thread::sleep(Duration::from_millis(u64::from(ms)));
    }

    #[test]
    fn satisfied_and_disabled_waits_do_not_request_progress() {
        let value = AtomicU64::new(5);
        let (send, receive) = sync_channel(1);
        let no_sleep = |_, _| panic!("fast path must return immediately");
        assert!(wait_for_value(
            &value,
            5,
            Duration::from_millis(20),
            Some(&send),
            no_sleep
        ));
        assert!(!wait_for_value(
            &value,
            6,
            Duration::ZERO,
            Some(&send),
            no_sleep
        ));
        assert_eq!(receive.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn held_work_can_signal_within_the_budget() {
        let value = Arc::new(AtomicU64::new(0));
        let worker_value = Arc::clone(&value);
        let (send, worker) = start_progress_worker(move || {
            worker_value.store(7, Ordering::Release);
        })
        .unwrap();

        assert!(wait_for_value(
            &value,
            7,
            Duration::from_secs(2),
            Some(&send),
            poll
        ));
        drop(send);
        worker.join().unwrap();
    }

    #[test]
    fn wait_can_time_out_while_ordered_work_remains_pending() {
        let value = Arc::new(AtomicU64::new(0));
        let worker_value = Arc::clone(&value);
        let (step, steps) = sync_channel(2);
        let (finish, finishing) = sync_channel(1);
        let mut queue = [3, 7].into_iter();
        let (send, worker) = start_progress_worker(move || {
            let Some(next) = queue.next() else { return };
            step.send(next).unwrap();
            if next == 3 {
                finishing.recv_timeout(Duration::from_secs(4)).unwrap();
            }
            worker_value.store(next, Ordering::Release);
        })
        .unwrap();

        send.try_send(()).unwrap();
        let started = steps.recv_timeout(Duration::from_secs(2));
        let budget = Duration::from_millis(25);
        let began = Instant::now();
        let result = wait_for_value(&value, 7, budget, Some(&send), poll);
        let elapsed = began.elapsed();
        let observed = value.load(Ordering::Acquire);
        let extra_request = send.try_send(());
        let _ = finish.try_send(());
        drop(send);
        worker.join().unwrap();

        assert_eq!(started, Ok(3));
        assert!(!result);
        assert!(elapsed >= budget);
        assert!(elapsed < Duration::from_secs(2), "wait took {elapsed:?}");
        assert_eq!(observed, 0);
        assert_eq!(extra_request, Err(TrySendError::Full(())));
        assert_eq!(steps.try_recv(), Ok(7));
        assert_eq!(
            steps.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Disconnected)
        );
        assert_eq!(value.load(Ordering::Acquire), 7);
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;
    use crate::object::slot;

    #[test]
    fn signals_set_waiting_events() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

        let mut f = std::ptr::null();
        assert_eq!(create(std::ptr::null(), 1, 0, &FENCE_IIDS[0], &mut f), S_OK);
        assert_eq!(slot::<extern "system" fn(This) -> u64>(f, 0x40)(f), 1);
        // SAFETY: plain auto-reset event.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        assert!(!event.is_null());
        let wait = slot::<extern "system" fn(This, u64, *mut c_void) -> HRESULT>(f, 0x48);
        let signal = slot::<extern "system" fn(This, u64) -> HRESULT>(f, 0x50);
        assert_eq!(wait(f, 5, event), S_OK);
        // SAFETY: a valid event.
        assert_ne!(unsafe { WaitForSingleObject(event, 0) }, WAIT_OBJECT_0);
        assert_eq!(signal(f, 5), S_OK);
        // SAFETY: as above.
        assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_OBJECT_0);
        assert_eq!(wait(f, 5, event), S_OK, "already reached");
        // SAFETY: as above.
        assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_OBJECT_0);
        assert_eq!(wait(f, 9, std::ptr::null_mut()), E_NOTIMPL);
        // The title reads the value at the fence's address.
        let at = slot::<extern "system" fn(This) -> u64>(f, 0x60)(f);
        // SAFETY: the fence's value.
        assert_eq!(unsafe { *(at as *const u64) }, 5);
        // SAFETY: ours.
        unsafe { CloseHandle(event) };
        assert_eq!(slot::<extern "system" fn(This) -> u32>(f, 0x10)(f), 0);
    }

    #[test]
    fn a_blocking_null_event_wait_is_woken_by_the_signal() {
        let mut f = std::ptr::null();
        assert_eq!(create(std::ptr::null(), 1, 0, &FENCE_IIDS[0], &mut f), S_OK);
        let signal = slot::<extern "system" fn(This, u64) -> HRESULT>(f, 0x50);
        let (tx, rx) = std::sync::mpsc::channel();
        let at = f as usize;
        let thread = std::thread::spawn(move || {
            // SAFETY: a live fence; the test holds it until the join.
            let wait =
                slot::<extern "system" fn(This, u64, *mut c_void) -> HRESULT>(at as This, 0x48);
            let _ = tx.send(wait(at as This, 5, std::ptr::null_mut()));
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(signal(f, 5), S_OK);
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(S_OK),
            "the signal woke the blocking wait, it did not run out of time"
        );
        thread.join().unwrap();
        assert_eq!(slot::<extern "system" fn(This) -> u32>(f, 0x10)(f), 0);
    }
}
