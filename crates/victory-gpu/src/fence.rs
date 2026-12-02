//! Fences: a 64-bit value and the events waiting for it. Nothing runs on a
//! GPU yet, so only signals (the title's, later our queues') move one.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::object::{self, E_NOTIMPL, FENCE, HRESULT, Iid, Object, S_OK, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

pub(crate) const FENCE_IIDS: [Iid; 5] = [
    guid(
        0x0a753dcf,
        0xc4d8,
        0x4b91,
        [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76],
    ),
    // ID3D12Fence1.
    guid(
        0x433685fe,
        0xe22b,
        0x4ca0,
        [0xa8, 0xdb, 0xb5, 0xb4, 0xf4, 0xdd, 0x0e, 0x4a],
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
/// The title's `GetCompletedValue`.
extern "system" fn completed_called(this: This) -> u64 {
    let value = completed(this);
    #[cfg(all(windows, feature = "diagnostics"))]
    crate::timeline::polled(this as usize, value);
    value
}
extern "system" fn set_event_on_completion(this: This, value: u64, event: *mut c_void) -> HRESULT {
    let fence = fence(this);
    // Null-event waits do not register a handle or hold the event list's
    // mutex while waiting. In particular, never submit or settle GPU work
    // on this thread: either operation can outlast the guest's deadline.
    if event.is_null() {
        if fence.value.load(Ordering::Acquire) >= value {
            return S_OK;
        }
        #[cfg(windows)]
        {
            let budget = std::time::Duration::from_millis(block_ms());
            if wait_for_value(fence, value, budget, request_progress) {
                return S_OK;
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
    #[cfg(all(windows, feature = "diagnostics"))]
    crate::timeline::told("an event asked for", this as usize, value);
    waiters.push((value, event as usize));
    S_OK
}

/// The title's bounded null-event wait. Zero preserves the fail-fast
/// option; no deadline addition can overflow for a large setting.
#[cfg(windows)]
fn block_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("VICTORY_FENCE_BLOCK_MS").ok()
        .and_then(|v| v.trim().parse().ok()).unwrap_or(250))
}

#[cfg(windows)]
fn wait_for_value(fence: &Fence, wanted: u64, budget: std::time::Duration, mut progress: impl FnMut()) -> bool {
    let began = std::time::Instant::now();
    loop {
        let current = fence.value.load(Ordering::Acquire);
        if current >= wanted {
            return true;
        }
        let left = budget.saturating_sub(began.elapsed());
        if left.is_zero() {
            return false;
        }
        // Nonblocking request, coalesced by a single progress worker.
        progress();
        let left = budget.saturating_sub(began.elapsed());
        if left.is_zero() {
            return fence.value.load(Ordering::Acquire) >= wanted;
        }
        // Some GPU bottom-of-pipe writes do not call Fence::set, so poll
        // in short slices as well as accepting WakeByAddressAll.
        let ms = left.as_millis().clamp(1, 10) as u32;
        // SAFETY: the caller retains this fence for the whole method.
        unsafe {
            windows_sys::Win32::System::Threading::WaitOnAddress(
                (&raw const fence.value).cast(), (&raw const current).cast(),
                size_of::<u64>(), ms);
        }
    }
}

/// One worker for all null-event waiters, not a thread per timeout.
/// Only a unit request crosses to it; no pointer to a waiting fence or
/// its stack is retained. The existing scheduler/host locks still own the
/// order and lifetime of work, including work that outlasts a timeout.
#[cfg(windows)]
fn request_progress() {
    use std::sync::{OnceLock, mpsc::{sync_channel, SyncSender}};
    static WORKER: OnceLock<Option<SyncSender<()>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (send, receive) = sync_channel(1);
        match std::thread::Builder::new().name("victory-fence-progress".into()).spawn(move || {
            while receive.recv().is_ok() {
                crate::queue::release_held(false);
                crate::queue::before_sync();
                crate::host::settle_for_fence();
            }
        }) {
            Ok(_) => Some(send),
            Err(e) => {
                tracing::warn!(error = %e, "no worker for blocking fence progress");
                None
            }
        }
    });
    if let Some(worker) = worker {
        // Full means progress is already queued. Never block on a GPU
        // wait or grow an unbounded queue when a device is stuck.
        let _ = worker.try_send(());
    }
}

/// A queued wait/signal owns the fence, not just its numeric address.
/// Acquisition requires a live reference; cloning is only from one.
#[cfg(windows)]
#[derive(Debug)]
pub(crate) struct FenceRef(usize);

#[cfg(windows)]
impl FenceRef {
    pub(crate) fn new(this: This) -> Self {
        object::add_ref(this);
        Self(this as usize)
    }

    pub(crate) fn this(&self) -> This { self.0 as This }
}

#[cfg(windows)]
impl Clone for FenceRef {
    fn clone(&self) -> Self { Self::new(self.this()) }
}

#[cfg(windows)]
impl Drop for FenceRef {
    fn drop(&mut self) { release(self.this()); }
}

/// Moves the fence to `value` and sets the events that waited for it.
pub(crate) fn set(this: This, value: u64) {
    let fence = fence(this);
    #[cfg(all(windows, feature = "diagnostics"))]
    crate::timeline::told("a fence set", this as usize, value);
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
    #[cfg(windows)]
    // SAFETY: the caller owns the fence whose value is being changed.
    unsafe {
        windows_sys::Win32::System::Threading::WakeByAddressAll((&raw const fence.value).cast());
    }
}
pub(crate) extern "system" fn signal(this: This, value: u64) -> HRESULT {
    let _called = crate::timeline::span("a fence set");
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
    f[8] = completed_called as *const (); // 0x40
    f[9] = set_event_on_completion as *const (); // 0x48
    f[10] = signal as *const (); // 0x50
    f[11] = creation_flags as *const (); // 0x58
    f[12] = gpu_address as *const (); // 0x60
    Table(f)
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::slot;

    /// A real later signal must satisfy a positive wait budget. Keep
    /// this fixture independent of the user's fail-fast environment.
    #[cfg(windows)]
    #[test]
    fn null_event_wait_accepts_a_later_signal() {
        use std::time::Duration;
        let mut f = std::ptr::null();
        assert_eq!(create(std::ptr::null(), 0, 0, &FENCE_IIDS[0], &mut f), S_OK);
        let at = f as usize;
        let (start, ready) = std::sync::mpsc::channel();
        let signaler = std::thread::spawn(move || {
            // Do not signal until the actual wait requests progress.
            if ready.recv().is_ok() {
                set(at as This, 7);
                true
            } else {
                false
            }
        });
        let mut start = Some(start);
        let result = wait_for_value(fence(f), 7, Duration::from_secs(2), || {
            if let Some(start) = start.take() {
                start.send(()).unwrap();
            }
        });
        drop(start);
        let signaled = signaler.join();
        let value = completed(f);
        let remaining = release(f);
        assert_eq!(remaining, 0);
        assert_eq!(value, 7);
        assert!(signaled.unwrap() && result, "positive null-event wait must accept a later signal");
    }

    /// Zero is a supported configuration, not a failed positive wait.
    #[cfg(windows)]
    #[test]
    fn null_event_wait_zero_budget_is_fail_fast() {
        let mut f = std::ptr::null();
        assert_eq!(create(std::ptr::null(), 0, 0, &FENCE_IIDS[0], &mut f), S_OK);
        let zero = std::time::Duration::ZERO;
        let unmet = wait_for_value(fence(f), 7, zero, || panic!("zero budget must not request progress"));
        if block_ms() == 0 {
            assert_eq!(set_event_on_completion(f, 7, std::ptr::null_mut()), E_NOTIMPL);
        }
        assert_eq!(completed(f), 0);
        set(f, 7);
        let met = wait_for_value(fence(f), 7, zero, || panic!("an already met wait needs no progress"));
        assert_eq!(set_event_on_completion(f, 7, std::ptr::null_mut()), S_OK);
        assert_eq!(release(f), 0);
        assert!(!unmet && met);
    }

    // Each case must have its own block_ms OnceLock and queue registry.
    #[cfg(windows)]
    fn public_null_wait_child(case: &str, budget: Option<&str>) {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "fence::tests::public_null_wait_child_entry", "--ignored", "--nocapture"])
            .env("VICTORY_TEST_FENCE_CHILD", case)
            .env("VICTORY_QUEUE_WAIT", "1")
            .env("VICTORY_ASYNC_SUBMIT", "0")
            .env("VICTORY_THIN", "0")
            .env("VICTORY_LATE_WAIT", "0");
        if let Some(budget) = budget {
            command.env("VICTORY_FENCE_BLOCK_MS", budget);
        } else {
            command.env_remove("VICTORY_FENCE_BLOCK_MS");
        }
        let output = command.output().expect("start isolated fence test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "child {case} failed: {}\n{}",
            stdout, String::from_utf8_lossy(&output.stderr));
        assert!(stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "child {case} did not execute exactly one test: {stdout}");
        println!("isolated child {case}: {stdout}");
    }

    #[cfg(windows)]
    #[test]
    fn public_null_wait_default_budget_requests_progress() {
        public_null_wait_child("default", None);
    }

    #[cfg(windows)]
    #[test]
    fn public_null_wait_explicit_budget_requests_progress() {
        public_null_wait_child("explicit", Some("2000"));
    }

    #[cfg(windows)]
    #[test]
    fn public_null_wait_zero_budget_and_already_met() {
        public_null_wait_child("zero", Some("0"));
    }

    #[cfg(windows)]
    struct OwnedTestObject(This);

    #[cfg(windows)]
    impl Drop for OwnedTestObject {
        fn drop(&mut self) {
            slot::<extern "system" fn(This) -> u32>(self.0, 0x10)(self.0);
        }
    }

    #[cfg(windows)]
    fn test_fence() -> OwnedTestObject {
        let mut f = std::ptr::null();
        assert_eq!(create(std::ptr::null(), 0, 0, &FENCE_IIDS[0], &mut f), S_OK);
        OwnedTestObject(f)
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "run only in an isolated configuration child"]
    fn public_null_wait_child_entry() {
        let case = std::env::var("VICTORY_TEST_FENCE_CHILD").expect("child case");
        let done = test_fence();
        let wait = slot::<extern "system" fn(This, u64, *mut c_void) -> HRESULT>(done.0, 0x48);
        if case == "zero" {
            assert_eq!(block_ms(), 0);
            assert_eq!(wait(done.0, 7, std::ptr::null_mut()), E_NOTIMPL);
            assert_eq!(completed(done.0), 0);
            set(done.0, 7);
            assert_eq!(wait(done.0, 7, std::ptr::null_mut()), S_OK);
            return;
        }
        assert_eq!(block_ms(), if case == "default" { 250 } else { 2000 });

        // A held queue signal is the handshake: it cannot complete until
        // the real public wait requests the real progress worker.
        let gate = test_fence();
        // SAFETY: QueueDesc contains only integer fields and zero is a valid description.
        let desc: crate::queue::QueueDesc = unsafe { std::mem::zeroed() };
        let mut q = std::ptr::null();
        assert_eq!(crate::queue::create(std::ptr::null(), &desc, &object::IUNKNOWN, &mut q), S_OK);
        let queue = OwnedTestObject(q);
        let shift = if crate::device::newer() { 0x10 } else { 0 };
        let queue_wait = slot::<extern "system" fn(This, This, u64) -> HRESULT>(queue.0, 0x78 + shift);
        let queue_signal = slot::<extern "system" fn(This, This, u64) -> HRESULT>(queue.0, 0x70 + shift);
        assert_eq!(queue_wait(queue.0, gate.0, 1), S_OK);
        assert_eq!(queue_signal(queue.0, done.0, 7), S_OK);
        assert_eq!(completed(done.0), 0, "signal must remain held");
        set(gate.0, 1); // Does not release the queue itself.
        assert_eq!(completed(done.0), 0, "signal must await a progress request");
        assert_eq!(wait(done.0, 7, std::ptr::null_mut()), S_OK);
        assert_eq!(completed(done.0), 7);
    }

    #[cfg(windows)]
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
    fn fence1_interface_is_created_and_queried() {
        const FENCE1_IID: Iid = guid(
            0x433685fe,
            0xe22b,
            0x4ca0,
            [0xa8, 0xdb, 0xb5, 0xb4, 0xf4, 0xdd, 0x0e, 0x4a],
        );
        type Query = extern "system" fn(This, *const Iid, *mut This) -> HRESULT;
        type Flags = extern "system" fn(This) -> u32;
        type Release = extern "system" fn(This) -> u32;

        // Direct creation as ID3D12Fence1, and GetCreationFlags at slot 0x58.
        let mut f1 = std::ptr::null();
        assert_eq!(create(std::ptr::null(), 3, 0x5, &FENCE1_IID, &mut f1), S_OK);
        assert!(!f1.is_null());
        assert_eq!(slot::<Flags>(f1, 0x58)(f1), 0x5);
        assert_eq!(slot::<Release>(f1, 0x10)(f1), 0);

        // QueryInterface from ID3D12Fence to ID3D12Fence1 returns the same object.
        let mut f = std::ptr::null();
        assert_eq!(
            create(std::ptr::null(), 0, 0x2, &FENCE_IIDS[0], &mut f),
            S_OK
        );
        let mut queried = std::ptr::null();
        assert_eq!(slot::<Query>(f, 0x00)(f, &FENCE1_IID, &mut queried), S_OK);
        assert_eq!(queried, f);
        assert_eq!(slot::<Flags>(queried, 0x58)(queried), 0x2);
        assert_eq!(slot::<Release>(queried, 0x10)(queried), 1);
        assert_eq!(slot::<Release>(f, 0x10)(f), 0);
    }
}
