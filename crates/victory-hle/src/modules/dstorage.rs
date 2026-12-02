//! The console's DirectStorage (`XCRDAPI.dll`): a factory that opens files
//! and creates request queues and status arrays the title polls. Its
//! interfaces have grown since 2020 (new interface ids, new slots); the
//! slots here are the ones the title calls, read from its call
//! sites. Slots nobody has needed yet log their offset.
//!
//! A request starts once it is submitted, not before: the title maps the
//! pages a batch is read into, and fills in their page lists, in its own
//! submit (`submit`).
//!
//! Submitted requests of every queue run on one pool of workers, as the
//! console's hardware runs them: in parallel, started in queue order,
//! queues served by weighted round robin over their priorities (about 10x
//! per level, counted in bytes), with at most the staging buffer's worth of
//! compressed source in flight. Each request reads its source (memory, or a
//! file opened for overlapped reads, so the workers read one file in
//! parallel), inflates zlib data or copies it, and writes the destination
//! (an address, or physical pages). Without an explicitly installed provider,
//! BCPack requests return E_NOTIMPL before
//! reading their payload. Completion is what stays
//! in order: a status entry is written once every request enqueued before
//! it on its queue has finished, with the first failure (in queue order)
//! since the previous status entry, or success.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::os::windows::fs::FileExt;
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

use victory_formats::bcpack::{self, Tables};

#[path = "dstorage_route.rs"]
mod route;

use route::{BCPACK, MEMORY_SOURCE, PAGE_DESTINATION, ZLIB};

use super::xasync::{E_INVALIDARG, E_NOTIMPL, E_PENDING};
use super::xgameruntime::{Guid, HRESULT, Methods, Object, S_OK, add_ref, missing, put};
use crate::{HleModule, hle_export};

/// An internal decoder failed to decode the entire output.
#[derive(Debug)]
pub struct BcpackDecodeError;

/// Host-provided decoder; implementations must fill the entire output on
/// success. Calls may occur concurrently on DirectStorage workers.
pub trait BcpackDecoder: Send + Sync {
    fn decode(&self, kind: u8, input: &[u8], output: &mut [u8]) -> Result<(), BcpackDecodeError>;
}

enum BcpackProvider {
    Builtin,
    Tables(Box<Tables>),
    Decoder(Box<dyn BcpackDecoder>),
}

// The first request freezes the provider, including its absence.
static BCPACK_PROVIDER: OnceLock<Option<BcpackProvider>> = OnceLock::new();

/// Select the source-built decoder for ordinary launches.
pub fn install_builtin_bcpack() -> Result<(), &'static str> {
    BCPACK_PROVIDER.set(Some(BcpackProvider::Builtin))
        .map_err(|_| "BCPack provider already installed or frozen")
}

/// Install explicitly supplied, parsed tables before any storage request.
/// Returns an error if a provider was already installed or frozen.
pub fn install_bcpack_tables(tables: Tables) -> Result<(), &'static str> {
    BCPACK_PROVIDER.set(Some(BcpackProvider::Tables(Box::new(tables))))
        .map_err(|_| "BCPack provider already installed or frozen")
}

/// Install one host decoder before any storage request; no library is loaded.
pub fn install_bcpack_decoder(decoder: Box<dyn BcpackDecoder>) -> Result<(), &'static str> {
    BCPACK_PROVIDER.set(Some(BcpackProvider::Decoder(decoder)))
        .map_err(|_| "BCPack provider already installed or frozen")
}

/// The factory interface the title asks for.
const FACTORY: Guid = Guid::new(
    0x6295_9d11,
    0xd45f,
    0x4884,
    [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae],
);
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: HRESULT = 0x8007_0026_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a bad compressed stream.
const INVALID_DATA: HRESULT = 0x8007_000D_u32 as i32;

type Out = *mut *mut c_void;

static FACTORY_OBJECT: Object = Object::new("dstorage factory", &FACTORY_VTABLE);

pub extern "system" fn DStorageGetFactory(iid: *const Guid, out: Out) -> HRESULT {
    // SAFETY: the title passes a GUID (null tolerated).
    match unsafe { iid.as_ref() } {
        Some(&iid) if iid == FACTORY => {
            put(out, std::ptr::from_ref(&FACTORY_OBJECT).cast_mut().cast())
        }
        iid => {
            tracing::warn!(iid = ?iid.map(Guid::to_string), "DStorageGetFactory: unknown interface");
            E_NOINTERFACE
        }
    }
}

/// One of our objects with state: the runtime's object header (method
/// table first), a reference count, then `T`.
#[repr(C)]
struct Instance<T> {
    base: Object,
    refs: AtomicU32,
    state: T,
}

impl<T> Instance<T> {
    fn create(base: Object, state: T) -> *mut c_void {
        Box::into_raw(Box::new(Instance {
            base,
            refs: AtomicU32::new(1),
            state,
        }))
        .cast()
    }
}

extern "system" fn add_ref_instance<T>(this: *const Instance<T>) -> u32 {
    // SAFETY: an instance we created and the title still holds.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release<T>(this: *mut Instance<T>) -> u32 {
    release_with(this, |_| {})
}

fn release_with<T>(this: *mut Instance<T>, unpublish: impl FnOnce(&T)) -> u32 {
    // SAFETY: as above.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference; created by `Instance::create`.
        let owned = unsafe { Box::from_raw(this) };
        unpublish(&owned.state);
        drop(owned);
    }
    left
}

fn iid_text(iid: *const Guid) -> String {
    // SAFETY: the title passes a GUID (null tolerated).
    unsafe { iid.as_ref() }.map_or_else(|| "null".into(), Guid::to_string)
}

/// `HRESULT_FROM_WIN32` of a host error.
fn from_win32(error: &std::io::Error) -> HRESULT {
    error
        .raw_os_error()
        .map_or(E_INVALIDARG, |e| (0x8007_0000 | (e as u32 & 0xffff)) as i32)
}

// The factory.

type Factory = *const Object;

/// Opens `path` for reading; the file object owns the handle.
extern "system" fn open_file(_: Factory, path: *const u16, iid: *const Guid, out: Out) -> HRESULT {
    open_file_with_trace(path, iid, out, walls_trace() != 0)
}

fn open_file_with_trace(path: *const u16, iid: *const Guid, out: Out, trace: bool) -> HRESULT {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_EXISTING: u32 = 3;
    if path.is_null() {
        return E_INVALIDARG;
    }
    // Goes through `files`, so paths on our virtual drives work too.
    let handle = super::files::CreateFileW(
        path,
        GENERIC_READ,
        FILE_SHARE_READ,
        std::ptr::null(),
        OPEN_EXISTING,
        0,
        std::ptr::null_mut(),
    );
    // SAFETY: the title passes a NUL-terminated path.
    let name = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    };
    if handle as isize == -1 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(path = name, %error, "dstorage: opening a file failed");
        return from_win32(&error);
    }
    tracing::info!(path = name, iid = iid_text(iid), "dstorage: file opened");
    // SAFETY: a handle we just opened and nobody else owns.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let files = Files::new(file, Io::chosen());
    let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), File { files, trace });
    if stream_log::on() {
        stream_log::line(format_args!("F\t{:x}\t{name}", file as usize));
    }
    if trace {
        WALLS_FILES.lock().unwrap_or_else(|e| e.into_inner()).insert(file as usize, name);
    }
    put(out, file)
}

/// `(capacity, name, iid, out)`.
extern "system" fn create_status_array(
    _: Factory,
    capacity: u32,
    name: *const c_char,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    tracing::info!(
        capacity,
        name = text(name),
        iid = iid_text(iid),
        "dstorage: status array"
    );
    let entries = (0..capacity).map(|_| AtomicI32::new(S_OK)).collect();
    let written = (0..capacity).map(|_| AtomicU64::new(0)).collect();
    let array = Instance::create(
        Object::new("dstorage status array", &STATUS_VTABLE),
        StatusArray {
            entries,
            written,
            #[cfg(feature = "diagnostics")]
            published: (0..capacity).map(|_| AtomicU64::new(0)).collect(),
        },
    );
    put(out, array)
}

/// The queue's description: as in 2020 (source type, capacity, priority,
/// name), plus a field the title sets to 1.
#[repr(C)]
struct QueueDesc {
    source_type: u64,
    capacity: u16,
    priority: i8,
    name: *const c_char,
    unknown: u64,
}

extern "system" fn create_queue(
    _: Factory,
    desc: *const QueueDesc,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    // SAFETY: the title passes its description (null tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let name = text(desc.name);
    tracing::info!(
        source = desc.source_type,
        capacity = desc.capacity,
        priority = desc.priority,
        name,
        unknown = desc.unknown,
        iid = iid_text(iid),
        "dstorage: queue"
    );
    let Some(scheduler) = scheduler() else {
        return E_OUTOFMEMORY;
    };
    let mut lanes = scheduler.lock();
    let id = lanes.next_id;
    lanes.next_id += 1;
    let lane = Lane::new(desc.priority, desc.capacity);
    lanes.lanes.insert(id, lane);
    drop(lanes);
    put(
        out,
        Instance::create(Object::new("dstorage queue", &QUEUE_VTABLE), Queue { id }),
    )
}

/// The title asks for 32 MiB and stops if this fails.
///
/// `VICTORY_DSTORAGE_STAGING_MB=<n>`: at least that much (codec-d/cool_fox
/// 641835a4, which makes it 256 MiB by default, so multi-MB RPF chunks do
/// not starve the other cores); unset: what the title asks for.
extern "system" fn set_staging_buffer_size(_: Factory, size: u32) -> HRESULT {
    static FLOOR_MB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let floor = *FLOOR_MB.get_or_init(|| {
        std::env::var("VICTORY_DSTORAGE_STAGING_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0)
    }) << 20;
    tracing::info!(size, floor, "dstorage: staging buffer size");
    if let Some(scheduler) = scheduler() {
        scheduler.lock().staging = u64::from(size).max(floor);
    }
    S_OK
}

fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated name from the title.
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

static FACTORY_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),            // 0x18 (2020: queue creation)
    open_file as *const (),               // 0x20
    create_status_array as *const (),     // 0x28
    missing::<6> as *const (),            // 0x30 (2020: CPU affinity)
    missing::<7> as *const (),            // 0x38 (2020: debug flags)
    set_staging_buffer_size as *const (), // 0x40
    missing::<9> as *const (),
    create_queue as *const (), // 0x50
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

// Files.

struct File {
    files: Files,
    /// Whether this object has a live entry in the trace-name registry.
    trace: bool,
}

extern "system" fn release_file(this: *mut Instance<File>) -> u32 {
    release_with(this, |file| {
        if file.trace {
            WALLS_FILES.lock().unwrap_or_else(|e| e.into_inner()).remove(&(this as usize));
        }
    })
}

/// How files are read (`VICTORY_DSTORAGE_IO`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Io {
    /// `one`: all workers through the one handle, as before. The host does
    /// the reads of a handle one after the other.
    One,
    /// `handles`: a handle for each worker.
    Handles,
    /// `overlapped`: one handle, whose reads the host does side by side.
    Overlapped,
    /// `direct`: a handle for each worker, past the host's file cache.
    Direct,
}

impl Io {
    fn chosen() -> Io {
        static CHOSEN: OnceLock<Io> = OnceLock::new();
        *CHOSEN.get_or_init(|| {
            let io = match std::env::var("VICTORY_DSTORAGE_IO").as_deref().map(str::trim) {
                Ok("one") => Io::One,
                Ok("handles") => Io::Handles,
                Ok("overlapped") => Io::Overlapped,
                Ok("direct") => Io::Direct,
                _ => Io::DEFAULT,
            };
            tracing::info!(?io, "dstorage: how files are read (VICTORY_DSTORAGE_IO)");
            io
        })
    }

    const DEFAULT: Io = Io::Handles;
}

/// A file as the workers read it: the handle the title opened, and those
/// made from it when a worker first reads.
struct Files {
    first: std::fs::File,
    others: Box<[OnceLock<Option<std::fs::File>>]>,
    io: Io,
}

impl Files {
    fn new(first: std::fs::File, io: Io) -> Files {
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let others = match io {
            Io::One => 0,
            Io::Overlapped => 1,
            Io::Handles | Io::Direct => workers,
        };
        Files { first, others: (0..others).map(|_| OnceLock::new()).collect(), io }
    }

    #[cfg(test)]
    fn open_for_test(path: &str, io: Io) -> Files {
        Files::new(std::fs::File::open(path).unwrap(), io)
    }

    /// Reads at `offset`; as [`FileExt::seek_read`].
    fn read_at(&self, out: &mut [u8], offset: u64) -> std::io::Result<usize> {
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED};
        let flags = match self.io {
            Io::One | Io::Handles => 0,
            Io::Overlapped => FILE_FLAG_OVERLAPPED,
            Io::Direct => FILE_FLAG_OVERLAPPED | FILE_FLAG_NO_BUFFERING,
        };
        let other = match self.others.len() {
            0 => None,
            n => self.others[this_thread() % n].get_or_init(|| reopen(&self.first, flags)).as_ref(),
        };
        match (other, self.io) {
            (Some(file), Io::Overlapped) => read_overlapped(file, out, offset),
            (Some(file), Io::Direct) => read_direct(file, out, offset),
            (file, _) => file.unwrap_or(&self.first).seek_read(out, offset),
        }
    }
}

/// A number for this thread: 0 for the first that asks, and so on.
fn this_thread() -> usize {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    thread_local! {
        static NUMBER: usize = NEXT.fetch_add(1, Ordering::Relaxed) as usize;
    }
    NUMBER.with(|n| *n)
}

/// Another handle to `file`, for reading; `None` if the host gives none
/// (then the first one is used).
fn reopen(file: &std::fs::File, flags: u32) -> Option<std::fs::File> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, ReOpenFile};
    // SAFETY: a file we hold open.
    let handle = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, flags) };
    if handle == INVALID_HANDLE_VALUE {
        tracing::warn!(error = %std::io::Error::last_os_error(), flags, "dstorage: a file could not be opened again");
        return None;
    }
    // SAFETY: a handle just opened, ours alone.
    Some(unsafe { std::fs::File::from_raw_handle(handle) })
}

/// A read through a handle opened for overlapped reads, waited for.
fn read_overlapped(file: &std::fs::File, out: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_HANDLE_EOF, ERROR_IO_PENDING, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::CreateEventW;
    /// Set when this thread's read is done.
    struct Event(HANDLE);
    impl Drop for Event {
        fn drop(&mut self) {
            // SAFETY: our own event.
            unsafe { CloseHandle(self.0) };
        }
    }
    thread_local! {
        static DONE: Event =
            // SAFETY: a plain manual-reset event.
            Event(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) });
    }
    DONE.with(|done| {
        if done.0.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut overlapped = OVERLAPPED { hEvent: done.0, ..Default::default() };
        overlapped.Anonymous.Anonymous.Offset = offset as u32;
        overlapped.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
        let len = out.len().min(1 << 30) as u32;
        let mut n = 0;
        // SAFETY: `out` and `overlapped` stay until the read is done, which
        // is waited for.
        let mut read = unsafe {
            ReadFile(file.as_raw_handle(), out.as_mut_ptr(), len, std::ptr::null_mut(), &mut overlapped)
        } != 0;
        let mut error = std::io::Error::last_os_error();
        if read || error.raw_os_error() == Some(ERROR_IO_PENDING as i32) {
            // SAFETY: as above.
            read = unsafe { GetOverlappedResult(file.as_raw_handle(), &overlapped, &mut n, 1) } != 0;
            error = std::io::Error::last_os_error();
        }
        match error.raw_os_error() {
            _ if read => Ok(n as usize),
            Some(code) if code == ERROR_HANDLE_EOF as i32 => Ok(0),
            _ => Err(error),
        }
    })
}

/// A read past the file cache: of the whole sectors around the bytes, into
/// a buffer of this thread's, unless `out` takes them as they are.
fn read_direct(file: &std::fs::File, out: &mut [u8], offset: u64) -> std::io::Result<usize> {
    /// Every disk's sectors are at most this; offsets, sizes and addresses
    /// are multiples of it.
    const SECTOR: usize = 4096;
    /// Read at a time.
    const MOST: usize = 1 << 20;
    let sector = SECTOR as u64;
    if offset.is_multiple_of(sector) && out.len().is_multiple_of(SECTOR) && (out.as_ptr() as usize).is_multiple_of(SECTOR) {
        return read_overlapped(file, out, offset);
    }
    thread_local! {
        static BUFFER: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; MOST + SECTOR]);
    }
    BUFFER.with_borrow_mut(|buffer| {
        let skip = buffer.as_ptr().align_offset(SECTOR);
        let before = (offset % sector) as usize;
        let len = (before + out.len()).next_multiple_of(SECTOR).min(MOST);
        let aligned = &mut buffer[skip..skip + len];
        let read = read_overlapped(file, aligned, offset - before as u64)?;
        let n = read.saturating_sub(before).min(out.len());
        out[..n].copy_from_slice(&aligned[before..before + n]);
        Ok(n)
    })
}

static FILE_VTABLE: Methods<8> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<File> as *const (),
    release_file as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
]);

// Status arrays.

struct StatusArray {
    entries: Box<[AtomicI32]>,
    /// For the log: when each entry was written ([`stream_log::now`]); 0
    /// once the title has seen it.
    written: Box<[AtomicU64]>,
    /// When each entry was written ([`stats::now_us`]); 0 once the title
    /// has seen it.
    #[cfg(feature = "diagnostics")]
    published: Box<[AtomicU64]>,
}

type Array = *mut Instance<StatusArray>;

/// The result of the requests before entry `index`: pending, the first
/// failure, or success.
extern "system" fn status_result(this: Array, index: u32) -> HRESULT {
    // SAFETY: an array we created and the title still holds.
    let entries = &unsafe { &*this }.state.entries;
    entries
        .get(index as usize)
        .map_or(E_INVALIDARG, |e| e.load(Ordering::Acquire))
}

/// The title polls this (entry 0, a `Sleep(1)` loop) and never
/// reads the result itself.
extern "system" fn is_complete(this: Array, index: u32) -> bool {
    let done = status_result(this, index) != E_PENDING;
    #[cfg(feature = "diagnostics")]
    stats::polled(this, index, done);
    if done && stream_log::on() {
        // SAFETY: as above.
        let written = &unsafe { &*this }.state.written;
        if let Some(at) = written.get(index as usize).map(|w| w.swap(0, Ordering::Relaxed)).filter(|&at| at != 0) {
            stream_log::line(format_args!("P\t{:x}\t{at}\t{}", this as usize, stream_log::now()));
        }
    }
    done
}

static STATUS_VTABLE: Methods<5> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<StatusArray> as *const (),
    release::<StatusArray> as *const (),
    is_complete as *const (),   // 0x18
    status_result as *const (), // 0x20
]);

// Queues.

/// A queue object: its lane in the scheduler.
struct Queue {
    id: u64,
}

impl Drop for Queue {
    fn drop(&mut self) {
        close_lane(self.id);
    }
}

type QueueRef = *const Instance<Queue>;

/// Every queue's requests, run by a pool of workers.
struct Scheduler {
    lanes: Mutex<Lanes>,
    /// Requests to start, or staging space freed.
    work: Condvar,
    /// A request finished (for full queues and `close`).
    finished: Condvar,
}

/// Priority weights per class (low, normal, high and real-time), as the
/// console's: about 10x per level, counted against request sizes.
const COST: [u64; 3] = [100, 10, 1];
/// The console's default staging buffer.
const STAGING: u64 = 32 << 20;

struct Lanes {
    lanes: HashMap<u64, Lane>,
    next_id: u64,
    /// Submission order over all queues.
    next_seq: u64,
    /// Bytes of staging held by running requests, and the limit.
    staged: u64,
    staging: u64,
    /// A start waited for staging space since the last finish.
    starved: bool,
    /// Weighted round robin: each class's virtual time (bytes × cost), and
    /// the time of the last start; within a class, the lane clock of the
    /// last start.
    clock: [u64; 3],
    now: u64,
    lane_now: [u64; 3],
    /// Since the last debug summary: requests, bytes written, time spent
    /// running them.
    done: (u64, u64, std::time::Duration),
    refused: u64,
    /// BCPack bytes written and time spent on them.
    bcpack: (u64, std::time::Duration),
    since: Option<std::time::Instant>,
}

#[cfg(feature = "diagnostics")]
mod stats {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use std::time::{Duration, Instant};
    use victory_gpu::stream_stats::Histogram;

    pub static ENQ: AtomicU64 = AtomicU64::new(0);
    pub static DONE: AtomicU64 = AtomicU64::new(0);
    pub static SUBMITS: AtomicU64 = AtomicU64::new(0);
    pub static DEPTH: AtomicU64 = AtomicU64::new(0);
    static MAX_DEPTH: AtomicU64 = AtomicU64::new(0);
    static READ_BYTES: AtomicU64 = AtomicU64::new(0);
    static OUT_BYTES: AtomicU64 = AtomicU64::new(0);
    pub static PAGE_WAITS: AtomicU64 = AtomicU64::new(0);
    pub static PAGE_MS: AtomicU64 = AtomicU64::new(0);
    pub static WAIT: Histogram = Histogram::new();
    pub static ENQUEUE_LOCK: Micros = Micros::new();
    pub static CAPACITY_WAIT: Micros = Micros::new();
    pub static UNSUBMITTED: Micros = Micros::new();
    pub static SUBMIT_LOCK: Micros = Micros::new();
    pub static TRAVERSAL: Micros = Micros::new();
    pub static CAPACITY_BLOCKED: AtomicU64 = AtomicU64::new(0);
    pub static FULL_ESCAPE: AtomicU64 = AtomicU64::new(0);
    static READ: Histogram = Histogram::new();
    pub static PUBLISH: Histogram = Histogram::new();
    pub static TOTAL: Histogram = Histogram::new();
    static PICK: Histogram = Histogram::new();
    static FILE: Histogram = Histogram::new();
    static INFLATE: Histogram = Histogram::new();
    static DEST: Histogram = Histogram::new();
    static STAGING: Histogram = Histogram::new();
    static SUM_US: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

    /// Microseconds in power-of-two buckets (2^i us), with their sum: the
    /// true resolution is a factor of two, the mean is exact.
    pub struct Micros { buckets: [AtomicU64; 32], sum: AtomicU64, max: AtomicU64 }
    impl Micros {
        pub const fn new() -> Self {
            Self { buckets: [const { AtomicU64::new(0) }; 32], sum: AtomicU64::new(0), max: AtomicU64::new(0) }
        }
        pub fn record(&self, d: Duration) { self.value(d.as_micros().min(u64::MAX as u128) as u64); }
        pub fn value(&self, v: u64) {
            let i = (64 - v.leading_zeros() as usize).min(31);
            self.buckets[i].fetch_add(1, Ordering::Relaxed);
            self.sum.fetch_add(v, Ordering::Relaxed);
            self.max.fetch_max(v, Ordering::Relaxed);
        }
        /// count, mean, p50, p95, max (percentiles as bucket upper bounds).
        pub(super) fn take(&self) -> (u64, u64, u64, u64, u64) {
            let counts = self.buckets.each_ref().map(|b| b.swap(0, Ordering::Relaxed));
            let (sum, max) = (self.sum.swap(0, Ordering::Relaxed), self.max.swap(0, Ordering::Relaxed));
            let n: u64 = counts.iter().sum();
            if n == 0 { return (0, 0, 0, 0, 0); }
            let at = |pct: u64| {
                let rank = (n * pct).div_ceil(100);
                let mut seen = 0;
                for (i, c) in counts.iter().enumerate() {
                    seen += c;
                    if seen >= rank { return ((1u64 << i) - 1).min(max); }
                }
                max
            };
            (n, sum / n, at(50), at(95), max)
        }
    }
    fn show(m: &Micros) -> String {
        let (n, mean, p50, p95, max) = m.take();
        format!("{n}:{mean}/{p50}/{p95}/{max}")
    }

    /// A batch: its first enqueue to its status written.
    static BATCH: Micros = Micros::new();
    /// A queue's status written to its next batch's first enqueue: what the
    /// title does in between (it builds a batch only after the last is done
    /// when it polls one status entry).
    pub static THINK: Micros = Micros::new();
    /// A status written to the title's first `is_complete` that saw it.
    static SEEN: Micros = Micros::new();
    static POLLS: AtomicU64 = AtomicU64::new(0);
    /// Requests in a Submit, and requests outstanding in every queue then.
    static PER_SUBMIT: Micros = Micros::new();
    static DEPTH_AT_SUBMIT: Micros = Micros::new();
    static ACTIVE_MAX: AtomicU64 = AtomicU64::new(0);
    static SUBMITTING: AtomicU64 = AtomicU64::new(0);

    pub fn now_us() -> u64 {
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
    }

    pub fn batch_published(status: &Status, start: Option<Instant>, now: Instant) {
        victory_gpu::event_timeline::point(victory_gpu::event_timeline::Stage::StoragePublish);
        if let Some(start) = start {
            BATCH.record(now.duration_since(start));
        }
        // SAFETY: we hold a reference; the index was checked when enqueued.
        if let Some(at) = unsafe { &*status.array }.state.published.get(status.index as usize) {
            at.store(now_us(), Ordering::Relaxed);
        }
    }

    pub fn polled(array: Array, index: u32, done: bool) {
        POLLS.fetch_add(1, Ordering::Relaxed);
        if !done {
            return;
        }
        // SAFETY: an array we created and the title still holds.
        if let Some(at) = unsafe { &*array }.state.published.get(index as usize) {
            let at = at.swap(0, Ordering::Relaxed);
            if at != 0 {
                SEEN.value(now_us().saturating_sub(at));
            }
        }
    }

    pub fn submitted(lanes: &Lanes, id: u64) {
        let reads = lanes.lanes.get(&id).map_or(0, |l| l.unsubmitted.iter().filter(|c| matches!(c, Command::Read(_))).count());
        PER_SUBMIT.value(reads as u64);
        let (mut depth, mut active) = (0, 0);
        for l in lanes.lanes.values() {
            let n = l.reads.len() + l.running.len();
            depth += n;
            active += u64::from(n > 0);
        }
        DEPTH_AT_SUBMIT.value(depth as u64);
        ACTIVE_MAX.fetch_max(active + u64::from(reads > 0 && lanes.lanes.get(&id).is_some_and(|l| l.reads.is_empty() && l.running.is_empty())), Ordering::Relaxed);
        if id < 64 {
            SUBMITTING.fetch_or(1 << id, Ordering::Relaxed);
        }
    }

    #[derive(Clone, Copy, Default)]
    pub struct Times {
        file: u64,
        inflate: u64,
        zlib: u64,
        bcpack: u64,
        dest: u64,
    }
    thread_local! { static TIMES: std::cell::Cell<Times> = std::cell::Cell::new(Times::default()); }
    pub fn reset() { TIMES.with(|t| t.set(Times::default())); }
    pub fn measure<T>(kind: u8, f: impl FnOnce() -> T) -> T {
        let before = TIMES.with(|t| t.get());
        let start = Instant::now();
        let result = f();
        let elapsed = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        TIMES.with(|t| {
            let mut now = t.get();
            match kind {
                0 => now.file += elapsed,
                1 => { now.inflate += elapsed; now.zlib += elapsed; }
                3 => { now.inflate += elapsed; now.bcpack += elapsed; }
                _ => now.dest += elapsed.saturating_sub(now.file - before.file + now.inflate - before.inflate),
            }
            t.set(now);
        });
        result
    }

    // Fixed atomic slots: workers never wait for the reporting thread. Each
    // slot retains a candidate until the next report, replacing its minimum.
    struct Slot { score: AtomicU64, data: [AtomicU64; 8] }
    const BUSY: u64 = u64::MAX;
    static SLOW: [Slot; 32] = [const { Slot { score: AtomicU64::new(0), data: [const { AtomicU64::new(0) }; 8] } }; 32];
    fn candidate(score: u64, data: [u64; 8]) {
        loop {
            let Some((old, slot)) = SLOW.iter().map(|s| (s.score.load(Ordering::Acquire), s))
                .filter(|(v, _)| *v != BUSY).min_by_key(|(v, _)| *v) else { return };
            if old >= score { return; }
            if slot.score.compare_exchange(old, BUSY, Ordering::Acquire, Ordering::Relaxed).is_err() { continue; }
            for (dst, value) in slot.data.iter().zip(data) { dst.store(value, Ordering::Relaxed); }
            slot.score.store(score, Ordering::Release);
            return;
        }
    }

    pub fn stages(job: &Job, picked: Instant, done: Instant) {
        let ms = |ns: u64| ns / 1_000_000;
        let times = TIMES.with(|t| t.get());
        let pick = job.note.ready.map_or(0, |s| picked.duration_since(s).as_millis() as u64);
        let pick_us = job.note.ready.map_or(0, |s| picked.duration_since(s).as_micros() as u64);
        for (sum, us) in SUM_US.iter().zip([pick_us, times.file / 1000, times.zlib / 1000, times.bcpack / 1000, times.dest / 1000]) {
            sum.fetch_add(us, Ordering::Relaxed);
        }
        let staging_ns = job.note.staging_ns + job.note.staging_since.map_or(0, |s| picked.duration_since(s).as_nanos() as u64);
        let staging = ms(staging_ns);
        let file = ms(times.file);
        let inflate = ms(times.inflate);
        let dest = ms(times.dest);
        PICK.record(pick); FILE.record(file); INFLATE.record(inflate); DEST.record(dest); STAGING.record(staging);
        let codec = match (job.request.options & ZLIB != 0, job.request.options & BCPACK != 0) {
            (true, true) => 3, (true, false) => 1, (false, true) => 2, _ => 0,
        };
        let score = job.note.submitted.map_or(1, |s| (done.duration_since(s).as_micros() as u64).saturating_add(1));
        candidate(score, [job.request.source_size as u64, job.request.destination_size as u64, codec, pick, file, inflate, dest, staging]);
    }

    pub fn enqueue() {
        static START: OnceLock<()> = OnceLock::new();
        START.get_or_init(|| {
            std::thread::spawn(|| loop {
                std::thread::sleep(Duration::from_secs(5));
                report();
            });
        });
        ENQ.fetch_add(1, Ordering::Relaxed);
        let depth = DEPTH.fetch_add(1, Ordering::Relaxed) + 1;
        MAX_DEPTH.fetch_max(depth, Ordering::Relaxed);
    }

    pub fn read_done(job: &Job, done: Instant, result: &Result<(), HRESULT>, lanes: &mut Lanes) {
        victory_gpu::event_timeline::point_at(victory_gpu::event_timeline::Stage::StorageDone, done);
        if let Some(submitted) = job.note.submitted { victory_gpu::event_timeline::interval(victory_gpu::event_timeline::Stage::StorageWork, submitted, done); }
        DEPTH.fetch_sub(1, Ordering::Relaxed);
        DONE.fetch_add(1, Ordering::Relaxed);
        if result.is_ok() {
            READ_BYTES.fetch_add(job.request.source_size as u64, Ordering::Relaxed);
            OUT_BYTES.fetch_add(job.request.destination_size as u64, Ordering::Relaxed);
        }
        if let Some(submitted) = job.note.submitted {
            READ.record(done.duration_since(submitted).as_millis() as u64);
        }
        if let Some(lane) = lanes.lanes.get_mut(&job.lane)
            && !lane.closed
        {
            lane.completed.insert(job.seq, (job.note, done));
        }
    }

    fn report() {
        let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
        let enq = take(&ENQ);
        let done = take(&DONE);
        let submits = take(&SUBMITS);
        let read = take(&READ_BYTES) as f64 / 1_000_000.0;
        let out = take(&OUT_BYTES) as f64 / 1_000_000.0;
        let depth = DEPTH.load(Ordering::Relaxed);
        let max = MAX_DEPTH.swap(depth, Ordering::Relaxed).max(depth);
        let wait = WAIT.take();
        let read_ms = READ.take();
        let publish = PUBLISH.take();
        let total = TOTAL.take();
        let page_waits = take(&PAGE_WAITS);
        let page_ms = take(&PAGE_MS);
        let pick = PICK.take(); let file = FILE.take(); let inflate = INFLATE.take();
        let dest = DEST.take(); let staging = STAGING.take();
        let sums = SUM_US.each_ref().map(|s| take(s) as f64 / 1000.0);
        let mut slow = Vec::new();
        for slot in &SLOW {
            let score = slot.score.load(Ordering::Acquire);
            if score == 0 || score == BUSY || slot.score.compare_exchange(score, BUSY, Ordering::Acquire, Ordering::Relaxed).is_err() { continue; }
            let data = slot.data.each_ref().map(|v| v.load(Ordering::Relaxed));
            slot.score.store(0, Ordering::Release);
            slow.push((score, data));
        }
        slow.sort_unstable_by_key(|(score, _)| std::cmp::Reverse(*score));
        if enq != 0 || done != 0 {
            tracing::info!("stream: enq={enq} done={done} submits={submits} read_mb={read:.1} out_mb={out:.1} depth={depth}/{max} wait_submit_ms={}/{}/{} read_ms={}/{}/{} publish_wait_ms={}/{}/{} total_ms={}/{}/{} pagelist_waits={page_waits}/{page_ms} pick_ms={}/{}/{} file_ms={}/{}/{} inflate_ms={}/{}/{} dest_ms={}/{}/{} staging_wait_ms={}/{}/{} sum_ms={:.3}/{:.3}/{:.3}/{:.3}/{:.3}",
                wait.0, wait.1, wait.2, read_ms.0, read_ms.1, read_ms.2,
                publish.0, publish.1, publish.2, total.0, total.1, total.2,
                pick.0, pick.1, pick.2, file.0, file.1, file.2, inflate.0, inflate.1, inflate.2,
                dest.0, dest.1, dest.2, staging.0, staging.1, staging.2,
                sums[0], sums[1], sums[2], sums[3], sums[4]);
            let entries = slow.iter().take(3).map(|(_, d)| format!("{:.1}/{:.1}/{}/{}/{}/{}/{}/{}",
                d[0] as f64 / 1024.0, d[1] as f64 / 1024.0,
                ["none", "zlib", "bcpack", "zlib+bcpack"][d[2] as usize],
                d[3], d[4], d[5], d[6], d[7])).collect::<Vec<_>>().join(" ");
            tracing::info!("stream-slow: {entries}");
            tracing::info!(
                "stream-batch: batch_us={} think_us={} seen_us={} polls={} per_submit={} depth_at_submit={} queues_busy_max={} queues_submitting={}",
                show(&BATCH), show(&THINK), show(&SEEN), take(&POLLS), show(&PER_SUBMIT), show(&DEPTH_AT_SUBMIT),
                ACTIVE_MAX.swap(0, Ordering::Relaxed), SUBMITTING.swap(0, Ordering::Relaxed).count_ones()
            );
            tracing::info!(
                "stream-submit-wait: enqueue_lock_us={} capacity_wait_us={} unsubmitted_us={} submit_lock_us={} traversal_us={} capacity_blocked={} full_escape={}",
                show(&ENQUEUE_LOCK), show(&CAPACITY_WAIT), show(&UNSUBMITTED),
                show(&SUBMIT_LOCK), show(&TRAVERSAL), take(&CAPACITY_BLOCKED), take(&FULL_ESCAPE)
            );
        }
    }
}

#[inline]
fn stage<T>(kind: u8, f: impl FnOnce() -> T) -> T {
    #[cfg(feature = "diagnostics")]
    { stats::measure(kind, f) }
    #[cfg(not(feature = "diagnostics"))]
    { let _ = kind; f() }
}

/// A queue's requests in the scheduler.
struct Lane {
    class: usize,
    capacity: usize,
    /// Bytes started, for round robin among the lanes of a class.
    clock: u64,
    /// Enqueued, not yet submitted.
    unsubmitted: Vec<Command>,
    /// Submitted, by sequence number: reads not started, status entries
    /// not written, reads running, and failures not yet reported.
    reads: VecDeque<(u64, Read)>,
    statuses: VecDeque<(u64, Status)>,
    running: BTreeSet<u64>,
    failures: BTreeMap<u64, HRESULT>,
    #[cfg(feature = "diagnostics")]
    completed: BTreeMap<u64, (Note, std::time::Instant)>,
    closed: bool,
    /// When the batch being enqueued began, the start of each batch whose
    /// status is not written yet, and when the last status was written.
    #[cfg(feature = "diagnostics")]
    batch_start: Option<std::time::Instant>,
    #[cfg(feature = "diagnostics")]
    batch_starts: VecDeque<Option<std::time::Instant>>,
    #[cfg(feature = "diagnostics")]
    last_published: Option<std::time::Instant>,
    #[cfg(feature = "diagnostics")]
    submit_called: Option<std::time::Instant>,
}

// SAFETY: requests point into title memory and our own objects, which stay
// valid until the title has seen them complete; status arrays count their
// references atomically.
unsafe impl Send for Lane {}

/// A read a worker runs.
struct Job {
    lane: u64,
    seq: u64,
    request: Request,
    note: Note,
    staging: u64,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Job {}

/// The scheduler, with its workers started on first use; `None` if not
/// even one worker could start.
fn scheduler() -> Option<&'static Scheduler> {
    static SCHEDULER: OnceLock<Option<Scheduler>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let scheduler = SCHEDULER
        .get_or_init(|| {
            Some(Scheduler {
                lanes: Mutex::new(Lanes {
                    lanes: HashMap::new(),
                    next_id: 0,
                    next_seq: 0,
                    staged: 0,
                    staging: STAGING,
                    starved: false,
                    clock: [0; 3],
                    now: 0,
                    lane_now: [0; 3],
                    done: Default::default(),
                    refused: 0,
                    bcpack: Default::default(),
                    since: None,
                }),
                work: Condvar::new(),
                finished: Condvar::new(),
            })
        })
        .as_ref()?;
    STARTED.call_once(|| {
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let started = (0..workers)
            .filter(|i| {
                std::thread::Builder::new()
                    .name(format!("dstorage {i}"))
                    .spawn(|| work(scheduler))
                    .is_ok()
            })
            .count();
        tracing::info!(workers = started, "dstorage: workers");
    });
    Some(scheduler)
}

impl Scheduler {
    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The walls trace (`VICTORY_WALLS_TRACE`): 0 or unset: off; 1: a line for
/// every read request that fails, with its file; 2: for every request (the
/// list of a launch's reads, by file and offset, is what a launch with the
/// first room's walls and one without are compared by).
fn walls_trace() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("VICTORY_WALLS_TRACE").ok().and_then(|v| v.trim().parse::<u8>().ok()).unwrap_or(0)
    })
}

/// Only live, traced file objects. Remove the entry before freeing the
/// object, so reuse of its address cannot inherit a former file's name.
/// Keep lookups indirect: rejected requests can contain non-file sources.
static WALLS_FILES: std::sync::LazyLock<Mutex<HashMap<usize, String>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

fn walls_file_name(source: usize) -> Option<String> {
    let files = WALLS_FILES.lock().unwrap_or_else(|e| e.into_inner());
    files.get(&source).cloned()
}

/// The walls trace's line for a request that is done.
fn walls_request(request: &Request, result: &Result<(), HRESULT>, started: std::time::Instant) {
    let level = walls_trace();
    if level == 0 || (level == 1 && result.is_ok()) {
        return;
    }
    let file = if request.options & MEMORY_SOURCE != 0 {
        "memory".to_string()
    } else {
        walls_file_name(request.source as usize).unwrap_or_else(|| "?".to_string())
    };
    let hr = match result {
        Ok(()) => 0,
        Err(hr) => *hr as u32,
    };
    tracing::info!(
        file,
        offset = request.offset,
        source_size = request.source_size,
        destination_size = request.destination_size,
        to_pages = request.options & PAGE_DESTINATION != 0,
        options = format_args!("{:#x}", request.options),
        ms = started.elapsed().as_millis() as u64,
        ok = result.is_ok(),
        hr = format_args!("{hr:#010x}"),
        "walls trace: a read request is done"
    );
}

/// The streaming log (`VICTORY_DSTORAGE_LOG=<file>`): a line for every
/// request (`R`: queue, number, file, offset, source bytes, destination
/// bytes, options, when enqueued, submitted, started, done, result), every
/// status entry written (`S`: array, number, when enqueued, when written),
/// the title's first look at it after (`P`: array, when written, when
/// seen), every file opened (`F`), and each second what the title's mapping
/// calls cost (`M`, `xmem::map_costs`). Times are milliseconds since the
/// Unix epoch.
pub(crate) mod stream_log {
    use super::*;
    use std::io::Write;

    type Log = Mutex<std::io::BufWriter<std::fs::File>>;

    fn log() -> Option<&'static Log> {
        static LOG: OnceLock<Option<Log>> = OnceLock::new();
        LOG.get_or_init(|| {
            let path = std::env::var_os("VICTORY_DSTORAGE_LOG")?;
            let file = std::fs::File::create(&path).ok()?;
            std::thread::spawn(|| {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    if let Some(costs) = super::super::xmem::map_costs() {
                        line(format_args!("M\t{}\t{costs}", now()));
                    }
                    if let Some(log) = log() {
                        let _ = log.lock().unwrap_or_else(|e| e.into_inner()).flush();
                    }
                }
            });
            Some(Mutex::new(std::io::BufWriter::with_capacity(1 << 20, file)))
        })
        .as_ref()
    }

    pub(crate) fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("VICTORY_DSTORAGE_LOG").is_some())
    }

    /// Milliseconds since the Unix epoch.
    pub(super) fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_millis() as u64)
    }

    pub(super) fn line(text: std::fmt::Arguments) {
        if let Some(log) = log() {
            let _ = writeln!(log.lock().unwrap_or_else(|e| e.into_inner()), "{text}");
        }
    }

    pub(super) fn request(job: &Job, started: std::time::Instant, result: &Result<(), HRESULT>) {
        if !on() {
            return;
        }
        let now = now();
        let ago = |t: Option<std::time::Instant>| now - t.map_or(0, |t| t.elapsed().as_millis() as u64);
        let r = &job.request;
        line(format_args!(
            "R\t{}\t{}\t{:x}\t{}\t{}\t{}\t{:x}\t{}\t{}\t{}\t{now}\t{:x}",
            job.lane,
            job.seq,
            r.source as usize,
            r.offset,
            r.source_size,
            r.destination_size,
            r.options,
            ago(job.note.enqueued),
            ago(job.note.submitted),
            ago(Some(started)),
            result.err().unwrap_or(0)
        ));
    }
}

/// A worker: runs the next read of the most deserving queue.
fn work(scheduler: &'static Scheduler) {
    let mut lanes = scheduler.lock();
    loop {
        let Some(job) = lanes.start() else {
            lanes = scheduler.work.wait(lanes).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        drop(lanes);
        let started = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        stats::reset();
        let traced = Traced::start(&job);
        let reading = victory_gpu::timeline::span("streaming: a request");
        let result = execute(&job.request);
        #[cfg(feature = "diagnostics")]
        let read_done = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        stats::stages(&job, started, read_done);
        reading.end();
        walls_request(&job.request, &result, started);
        stream_log::request(&job, started, &result);
        if let Some(traced) = traced {
            traced.end(&job, &result);
        }
        lanes = scheduler.lock();
        #[cfg(feature = "diagnostics")]
        stats::read_done(&job, read_done, &result, &mut lanes);
        lanes.finish(&job, result);
        lanes.count(&job, started);
        if std::mem::take(&mut lanes.starved) {
            scheduler.work.notify_all();
        }
        scheduler.finished.notify_all();
    }
}

impl Lanes {
    /// Counts a finished request; every 5 s a debug line sums them up.
    fn count(&mut self, job: &Job, started: std::time::Instant) {
        let (requests, bytes, busy) = &mut self.done;
        *requests += 1;
        *bytes += u64::from(job.request.destination_size);
        *busy += started.elapsed();
        if job.request.options & BCPACK != 0 {
            self.bcpack.0 += u64::from(job.request.destination_size);
            self.bcpack.1 += started.elapsed();
        }
        let since = *self.since.get_or_insert(started);
        let elapsed = since.elapsed();
        if elapsed.as_secs() >= 5 {
            let waiting: usize = self.lanes.values().map(|l| l.reads.len()).sum();
            let reading = READING.swap(0, Ordering::Relaxed) as f64 / 1e9;
            tracing::debug!(
                requests = *requests,
                mb_per_s = format_args!("{:.1}", *bytes as f64 / elapsed.as_secs_f64() / 1e6),
                busy_workers = format_args!("{:.2}", busy.as_secs_f64() / elapsed.as_secs_f64()),
                reading_workers = format_args!("{:.2}", reading / elapsed.as_secs_f64()),
                staging_waits = std::mem::take(&mut self.refused),
                bcpack_mb = self.bcpack.0 / 1_000_000,
                bcpack_workers = format_args!("{:.2}", self.bcpack.1.as_secs_f64() / elapsed.as_secs_f64()),
                waiting,
                "dstorage: last {:.1} s",
                elapsed.as_secs_f64()
            );
            self.done = Default::default();
            self.bcpack = Default::default();
            self.since = None;
        }
    }

    /// Starts the next read of the class with the least virtual time, from
    /// its lane that has started the fewest bytes, if the staging buffer
    /// has room for it (or nothing else holds any).
    fn start(&mut self) -> Option<Job> {
        let busy = || self.lanes.iter().filter(|(_, l)| !l.reads.is_empty());
        let (_, class) = busy().map(|(_, l)| (self.clock[l.class], l.class)).min()?;
        let (_, _, id) = busy()
            .filter(|(_, l)| l.class == class)
            .filter_map(|(&id, l)| Some((l.clock, l.reads.front()?.0, id)))
            .min()?;
        let lane = self.lanes.get_mut(&id)?;
        let &(seq, Read { request, note }) = lane.reads.front()?;
        let staging = staging_bytes(&request);
        if self.staged > 0 && self.staged + staging > self.staging {
            #[cfg(feature = "diagnostics")]
            if let Some((_, read)) = lane.reads.front_mut() {
                read.note.staging_since.get_or_insert_with(std::time::Instant::now);
            }
            self.starved = true;
            self.refused += 1;
            return None;
        }
        lane.reads.pop_front();
        lane.running.insert(seq);
        self.staged += staging;
        let size = u64::from(request.destination_size.max(request.source_size)).max(1);
        self.now = self.clock[class];
        self.clock[class] += size * COST[class];
        self.lane_now[class] = lane.clock;
        lane.clock += size;
        Some(Job {
            lane: id,
            seq,
            request,
            note,
            staging,
        })
    }

    fn finish(&mut self, job: &Job, result: Result<(), HRESULT>) {
        self.staged -= job.staging;
        #[cfg(feature = "diagnostics")]
        for lane in self.lanes.values_mut() {
            if let Some((_, read)) = lane.reads.front_mut()
                && (self.staged == 0 || self.staged + staging_bytes(&read.request) <= self.staging)
                && let Some(since) = read.note.staging_since.take()
            {
                read.note.staging_ns += since.elapsed().as_nanos() as u64;
            }
        }
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            lane.running.remove(&job.seq);
            if let Err(hr) = result {
                lane.failures.insert(job.seq, hr);
            }
            lane.flush();
        }
    }

    /// Moves a queue's enqueued commands to the workers; `early` when the
    /// title has not asked for it ([`queue`]).
    fn submit(&mut self, id: u64, early: bool) {
        #[cfg(feature = "diagnostics")]
        stats::SUBMITS.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        stats::submitted(self, id);
        let Some(class) = self.lanes.get(&id).map(|l| l.class) else {
            return;
        };
        // A class that had nothing waiting starts from now, not from the
        // credit it left behind.
        if !self
            .lanes
            .values()
            .any(|l| l.class == class && !l.reads.is_empty())
        {
            self.clock[class] = self.clock[class].max(self.now);
        }
        let Some(lane) = self.lanes.get_mut(&id) else {
            return;
        };
        if lane.reads.is_empty() {
            lane.clock = lane.clock.max(self.lane_now[class]);
        }
        trace_batch(id, &lane.unsubmitted, early);
        #[cfg(feature = "diagnostics")]
        let previous_reads = lane.reads.len();
        #[cfg(feature = "diagnostics")]
        let (called, traversal) = (lane.submit_called.take(), std::time::Instant::now());
        for command in std::mem::take(&mut lane.unsubmitted) {
            let seq = self.next_seq;
            self.next_seq += 1;
            match command {
                Command::Read(mut read) => {
                    #[cfg(feature = "diagnostics")]
                    if let (Some(inserted), Some(called)) = (read.note.inserted, called) {
                        stats::UNSUBMITTED.record(called.saturating_duration_since(inserted));
                    }
                    #[cfg(feature = "diagnostics")]
                    victory_gpu::event_timeline::end_token(read.note.hold.take(), called.unwrap_or_else(std::time::Instant::now));
                    read.note.submitted(&read.request, early);
                    #[cfg(feature = "diagnostics")]
                    victory_gpu::event_timeline::point(victory_gpu::event_timeline::Stage::StorageSubmit);
                    #[cfg(feature = "diagnostics")]
                    if let (Some(enqueued), Some(submitted)) = (read.note.enqueued, read.note.submitted) {
                        victory_gpu::event_timeline::interval(victory_gpu::event_timeline::Stage::StorageSubmitWait, enqueued, submitted);
                        stats::WAIT.record(submitted.duration_since(enqueued).as_millis() as u64);
                    }
                    lane.reads.push_back((seq, read));
                }
                Command::Status(status) => lane.statuses.push_back((seq, status)),
            }
        }
        #[cfg(feature = "diagnostics")]
        stats::TRAVERSAL.record(traversal.elapsed());
        lane.flush();
        // Workers cannot acquire the lanes lock until the entire batch has
        // been submitted. Do not count its preparation as worker queue time.
        #[cfg(feature = "diagnostics")]
        {
            let ready = std::time::Instant::now();
            for (_, read) in lane.reads.iter_mut().skip(previous_reads) {
                read.note.ready = Some(ready);
            }
        }
    }
}

impl Lane {
    fn new(priority: i8, capacity: u16) -> Lane {
        Lane {
            class: priority.clamp(-1, 1).wrapping_add(1) as usize,
            capacity: usize::from(capacity),
            clock: 0,
            unsubmitted: Vec::new(),
            reads: VecDeque::new(),
            statuses: VecDeque::new(),
            running: BTreeSet::new(),
            failures: BTreeMap::new(),
            #[cfg(feature = "diagnostics")]
            completed: BTreeMap::new(),
            closed: false,
            #[cfg(feature = "diagnostics")]
            batch_start: None,
            #[cfg(feature = "diagnostics")]
            batch_starts: VecDeque::new(),
            #[cfg(feature = "diagnostics")]
            last_published: None,
            #[cfg(feature = "diagnostics")]
            submit_called: None,
        }
    }

    /// Requests and status entries held, submitted or not.
    fn entries(&self) -> usize {
        self.unsubmitted.len() + self.reads.len() + self.statuses.len() + self.running.len()
    }

    /// Writes the status entries whose earlier reads have all finished.
    fn flush(&mut self) {
        while let Some(&(seq, _)) = self.statuses.front() {
            let waiting = self.reads.front().map(|r| r.0);
            if waiting.into_iter().chain(self.running.first().copied()).any(|s| s < seq) {
                return;
            }
            let Some((_, status)) = self.statuses.pop_front() else {
                return;
            };
            let later = self.failures.split_off(&seq);
            let first = std::mem::replace(&mut self.failures, later)
                .into_values()
                .next();
            if stream_log::on() {
                let at = stream_log::now();
                stream_log::line(format_args!("S\t{:x}\t{seq}\t{}\t{at}", status.array as usize, status.enqueued));
                status.written().store(at, Ordering::Relaxed);
            }
            status
                .entry()
                .store(first.unwrap_or(S_OK), Ordering::Release);
            #[cfg(feature = "diagnostics")]
            {
                let now = std::time::Instant::now();
                stats::batch_published(&status, self.batch_starts.pop_front().flatten(), now);
                self.last_published = Some(now);
            }
            #[cfg(feature = "diagnostics")]
            {
                let later = self.completed.split_off(&seq);
                let completed = std::mem::replace(&mut self.completed, later);
                let published = std::time::Instant::now();
                for (_, (note, done)) in completed {
                    stats::PUBLISH.record(published.duration_since(done).as_millis() as u64);
                    if let Some(enqueued) = note.enqueued {
                        stats::TOTAL.record(published.duration_since(enqueued).as_millis() as u64);
                    }
                }
            }
        }
    }
}

/// Conservative admission charge for temporary payload buffers. Memory
/// sources are borrowed, but decoding and scatter writes still need room.
/// Charge BCPack's output staging and native symbol allocation for any
/// provider selection (also bounds the legacy table decoder's records).
/// An external provider's private allocations are not visible here.
fn staging_bytes(request: &Request) -> u64 {
    let bc = ((request.options & BCPACK) >> 1) as u8;
    let zlib = request.options & ZLIB != 0;
    let source = u64::from(request.source_size);
    let destination = u64::from(request.destination_size);
    let compressed = zlib || bc != 0;
    let mut bytes = 0;
    if compressed && request.options & MEMORY_SOURCE == 0 {
        bytes += source;
    }
    if zlib && bc != 0 {
        bytes += u64::from(request.intermediate_size);
    }
    if bc != 0 {
        bytes += destination;
        bytes += victory_formats::bcpack_builtin::symbol_bytes(bc, destination).unwrap_or(0);
    }
    // A page destination may require a separate scatter buffer even for
    // a raw memory source, or while decoded BCPack output is still held.
    if request.options & PAGE_DESTINATION != 0 {
        bytes += if compressed { destination } else { source };
    }
    // All request sizes are u32, and the largest symbol charge is 4x
    // destination size, so the sum and concurrent worker charges fit u64.
    bytes
}

/// Ends a queue: what was not started is dropped, and this waits for the
/// reads already running (they write title memory).
fn close_lane(id: u64) {
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    let Some(lane) = lanes.lanes.get_mut(&id) else {
        return;
    };
    lane.closed = true;
    #[cfg(feature = "diagnostics")]
    stats::DEPTH.fetch_sub(
        (lane.unsubmitted.iter().filter(|c| matches!(c, Command::Read(_))).count() + lane.reads.len()) as u64,
        Ordering::Relaxed,
    );
    #[cfg(feature = "diagnostics")]
    for command in &lane.unsubmitted { if let Command::Read(read) = command { victory_gpu::event_timeline::end_token(read.note.hold, std::time::Instant::now()); } }
    lane.unsubmitted.clear();
    lane.reads.clear();
    lane.statuses.clear(); // releases their arrays
    #[cfg(feature = "diagnostics")]
    lane.batch_starts.clear();
    while lanes.lanes.get(&id).is_some_and(|l| !l.running.is_empty()) {
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    lanes.lanes.remove(&id);
    scheduler.finished.notify_all();
}

/// A read request as the title builds it, 0x48 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    options: u64,
    /// An address, or with `PAGE_DESTINATION` an array of 64 KiB page
    /// numbers.
    destination: *mut c_void,
    /// With `PAGE_DESTINATION`, the low 16 bits are where in the first page
    /// the destination starts.
    page_offset: u64,
    destination_size: u32,
    /// Our file object, or with `MEMORY_SOURCE` an address.
    source: *const c_void,
    offset: u64,
    source_size: u32,
    /// Compressed size between two decompression stages; unused here.
    intermediate_size: u32,
    /// Matched by cancellation; the title leaves it 0.
    tag: u64,
    name: *const c_char,
}

// Bits 5-20 select a further transform, bit 23 a source in physical pages;
// The title's packages need neither, so requests with them fail.

const PAGE: usize = 64 * 1024;

enum Command {
    Read(Read),
    Status(Status),
}

/// An enqueued request, and what the trace knows of it.
#[derive(Clone, Copy)]
struct Read {
    request: Request,
    note: Note,
}

/// The streaming trace (`VICTORY_DSTORAGE_TRACE`): 0 or unset: off; 1: a
/// line for every batch, and for every request whose page list, or whose
/// pages' mapping, changed when it should not have, or whose bytes another
/// running request writes too; 2: a line for every request.
fn trace() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("VICTORY_DSTORAGE_TRACE").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    })
}

/// When a request was enqueued and submitted, and what its page list held
/// then (a hash; 0 without a list). Only filled in for the trace, but for
/// `early`.
#[derive(Clone, Copy, Default)]
struct Note {
    enqueued: Option<std::time::Instant>,
    at_enqueue: u64,
    submitted: Option<std::time::Instant>,
    #[cfg(feature = "diagnostics")]
    ready: Option<std::time::Instant>,
    #[cfg(feature = "diagnostics")]
    inserted: Option<std::time::Instant>,
    #[cfg(feature = "diagnostics")]
    hold: Option<victory_gpu::event_timeline::Token>,
    at_submit: u64,
    /// Started before the title's submit.
    early: bool,
    #[cfg(feature = "diagnostics")]
    staging_since: Option<std::time::Instant>,
    #[cfg(feature = "diagnostics")]
    staging_ns: u64,
}

impl Note {
    fn enqueued(request: &Request) -> Note {
        #[cfg(feature = "diagnostics")]
        if trace() == 0 {
            return Note { enqueued: Some(std::time::Instant::now()), ..Note::default() };
        }
        match trace() {
            0 if stream_log::on() => Note { enqueued: Some(std::time::Instant::now()), ..Note::default() },
            0 => Note::default(),
            _ => Note {
                enqueued: Some(std::time::Instant::now()),
                at_enqueue: list_hash(request),
                ..Note::default()
            },
        }
    }

    fn submitted(&mut self, request: &Request, early: bool) {
        self.early = early;
        if cfg!(feature = "diagnostics") || trace() > 0 || stream_log::on() {
            self.submitted = Some(std::time::Instant::now());
        }
        if trace() > 0 {
            self.at_submit = list_hash(request);
        }
    }
}

/// A hash of the page numbers a request's list holds now; 0 without one.
fn list_hash(request: &Request) -> u64 {
    list_of(request).map_or(0, |pages| {
        // FNV-1a; never 0.
        pages.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &p| (h ^ p as u64).wrapping_mul(0x100_0000_01b3)) | 1
    })
}

/// The page numbers a request's list holds now.
fn list_of(request: &Request) -> Option<Vec<usize>> {
    (request.options & PAGE_DESTINATION != 0 && !request.destination.is_null()).then(|| {
        let (offset, len) = Traced::bytes(request);
        read_list(request.destination.cast(), offset, len)
    })
}

/// The trace's line for a batch: how much of it goes to pages, and how many
/// of those lists the title filled in since it enqueued them (its protocol:
/// most of them; a batch started `early` runs on what they held before).
fn trace_batch(queue: u64, commands: &[Command], early: bool) {
    if trace() == 0 {
        return;
    }
    let reads = || {
        commands.iter().filter_map(|c| match c {
            Command::Read(read) => Some(read),
            Command::Status(_) => None,
        })
    };
    let (mut to_pages, mut filled, mut empty) = (0, 0, 0);
    for read in reads().filter(|r| r.request.options & PAGE_DESTINATION != 0) {
        to_pages += 1;
        filled += usize::from(list_hash(&read.request) != read.note.at_enqueue);
        empty += usize::from(list_of(&read.request).is_some_and(|l| l.contains(&0)));
    }
    tracing::info!(
        queue,
        early,
        commands = commands.len(),
        to_pages,
        lists_filled_since_enqueued = filled,
        lists_not_filled = empty,
        oldest_ms = reads().next().and_then(|r| r.note.enqueued).map_or(0, |t| t.elapsed().as_millis() as u64),
        "dstorage trace: a batch"
    );
}

/// The bytes of pages that running requests write, for the trace: by page
/// number, the request and its bytes in the page.
type Writers = HashMap<usize, Vec<(u64, usize, usize)>>;
static WRITERS: Mutex<Option<Writers>> = Mutex::new(None);

/// A running request in the trace.
struct Traced {
    pages: Vec<usize>,
    at_start: u64,
    shown: Vec<(usize, usize)>,
}

impl Traced {
    fn start(job: &Job) -> Option<Traced> {
        if trace() == 0 {
            return None;
        }
        let at_start = list_hash(&job.request);
        let pages = list_of(&job.request).unwrap_or_default();
        let (offset, len) = Traced::bytes(&job.request);
        {
            let mut writers = WRITERS.lock().unwrap_or_else(|e| e.into_inner());
            let writers = writers.get_or_insert_with(Writers::new);
            for (i, &page) in pages.iter().enumerate().filter(|(_, p)| **p != 0) {
                let from = offset.max(i * PAGE) - i * PAGE;
                let to = (offset + len).min((i + 1) * PAGE) - i * PAGE;
                let others = writers.entry(page).or_default();
                for &(other, a, b) in others.iter().filter(|&&(_, a, b)| a < to && from < b) {
                    tracing::warn!(
                        page,
                        from,
                        to,
                        seq = job.seq,
                        other,
                        other_from = a,
                        other_to = b,
                        "dstorage trace: two running requests write the same bytes of a page"
                    );
                }
                others.push((job.seq, from, to));
            }
        }
        let shown = super::xmem::pages_shown(&pages, offset, len);
        Some(Traced { pages, at_start, shown })
    }

    /// Where in its first page a request's destination starts, and its size.
    fn bytes(request: &Request) -> (usize, usize) {
        ((request.page_offset & 0xffff) as usize, request.destination_size as usize)
    }

    fn end(self, job: &Job, result: &Result<(), HRESULT>) {
        let (offset, len) = Traced::bytes(&job.request);
        let at_end = list_hash(&job.request);
        let moved = super::xmem::pages_shown(&self.pages, offset, len) != self.shown;
        {
            let mut writers = WRITERS.lock().unwrap_or_else(|e| e.into_inner());
            let writers = writers.get_or_insert_with(Writers::new);
            for page in &self.pages {
                if let Some(others) = writers.get_mut(page) {
                    others.retain(|w| w.0 != job.seq);
                    if others.is_empty() {
                        writers.remove(page);
                    }
                }
            }
        }
        let note = &job.note;
        // A request of the title's submit: its list is filled in by then,
        // and stays.
        let late = note.at_submit != self.at_start || self.at_start != at_end;
        if trace() < 2 && !late && !moved && !note.early && result.is_ok() {
            return;
        }
        let since = |t: Option<std::time::Instant>| t.map_or(0, |t| t.elapsed().as_millis() as u64);
        tracing::info!(
            seq = job.seq,
            queue = job.lane,
            early = note.early,
            list = format_args!("{:p}", job.request.destination),
            page_offset = job.request.page_offset,
            size = len,
            enqueued_ms_ago = since(note.enqueued),
            submitted_ms_ago = since(note.submitted),
            at_enqueue = format_args!("{:016x}", note.at_enqueue),
            at_submit = format_args!("{:016x}", note.at_submit),
            at_start = format_args!("{:016x}", self.at_start),
            at_end = format_args!("{at_end:016x}"),
            list_changed_late = late,
            mapping_changed = moved,
            first_page = self.pages.first().copied().unwrap_or(0),
            ok = result.is_ok(),
            "dstorage trace: a request"
        );
    }
}

/// A status entry to write, holding a reference on its array.
struct Status {
    array: Array,
    index: u32,
    /// For the log.
    enqueued: u64,
}

impl Drop for Status {
    fn drop(&mut self) {
        release(self.array);
    }
}

impl Status {
    fn entry(&self) -> &AtomicI32 {
        // SAFETY: we hold a reference; the index was checked when enqueued.
        &unsafe { &*self.array }.state.entries[self.index as usize]
    }

    fn written(&self) -> &AtomicU64 {
        // SAFETY: as above.
        &unsafe { &*self.array }.state.written[self.index as usize]
    }
}

extern "system" fn enqueue_request(this: QueueRef, request: *const Request) {
    // SAFETY: the title passes its request (null tolerated).
    let Some(&request) = (unsafe { request.as_ref() }) else {
        return;
    };
    let note = Note::enqueued(&request);
    queue(this, Command::Read(Read { request, note }));
}

extern "system" fn enqueue_status(this: QueueRef, array: Array, index: u32) {
    // SAFETY: the title passes an array we created (null tolerated).
    let Some(entries) = (unsafe { array.as_ref() }).map(|a| &a.state.entries) else {
        return;
    };
    let Some(entry) = entries.get(index as usize) else {
        tracing::warn!(index, "dstorage: status entry out of range");
        return;
    };
    entry.store(E_PENDING, Ordering::Release);
    add_ref_instance(array);
    let enqueued = stream_log::now();
    queue(this, Command::Status(Status { array, index, enqueued }));
}

/// Whether a queue submits itself once half of it is enqueued
/// (`VICTORY_DSTORAGE_HALF=1`), as DirectStorage for the PC does and as ours
/// did. The title's batches (up to 4,095 requests, in queues of 4,159) hold
/// more than half now and then, and it maps the pages they go to and fills
/// in their page lists in its own submit, after it has enqueued them all
/// (image +0xe88f0: the batch's mapping list first, at +0xf2c470, which
/// writes the page lists at +0x55aa6a0; then the status entry; then our
/// submit). So 2,079 requests, three or four times a load, ran on lists of
/// page 0, or, worse, of the pages the addresses had shown before: their
/// data went into whatever those pages belonged to by then, and the pages it
/// was for stayed as they were.
fn half_submits() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_DSTORAGE_HALF").is_some_and(|v| v == "1"))
}

/// Adds a command to the queue; blocks while the queue is full. A queue
/// that is full of commands nobody submitted submits itself, since nothing
/// else could make room.
fn queue(this: QueueRef, command: Command) {
    // SAFETY: a queue we created and the title still holds.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    #[cfg(feature = "diagnostics")]
    let lock_start = std::time::Instant::now();
    let mut lanes = scheduler.lock();
    #[cfg(feature = "diagnostics")]
    {
        stats::ENQUEUE_LOCK.record(lock_start.elapsed());
    }
    #[cfg(feature = "diagnostics")]
    let mut capacity_wait = std::time::Duration::ZERO;
    #[cfg(feature = "diagnostics")]
    let mut blocked = false;
    loop {
        let Some(lane) = lanes.lanes.get(&id).filter(|l| !l.closed) else {
            return; // closed: dropped (a status releases its array)
        };
        // One slot stays free, as the console's count of empty slots says.
        if lane.entries() + 1 < lane.capacity.max(2) {
            break;
        }
        if !lane.unsubmitted.is_empty() && lane.reads.is_empty() && lane.running.is_empty() {
            #[cfg(feature = "diagnostics")]
            stats::FULL_ESCAPE.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                queue = id,
                commands = lane.unsubmitted.len(),
                "dstorage: a queue full of commands that are not submitted submits itself"
            );
            lanes.submit(id, true);
            scheduler.work.notify_all();
            continue;
        }
        #[cfg(feature = "diagnostics")]
        let wait_start = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        let capacity_timeline = victory_gpu::event_timeline::begin(victory_gpu::event_timeline::Stage::StorageCapacityWait);
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        {
            drop(capacity_timeline);
            blocked = true;
            capacity_wait += wait_start.elapsed();
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        stats::CAPACITY_WAIT.record(capacity_wait);
        if blocked {
            stats::CAPACITY_BLOCKED.fetch_add(1, Ordering::Relaxed);
        }
    }
    let Some(lane) = lanes.lanes.get_mut(&id) else {
        return;
    };
    #[cfg(feature = "diagnostics")]
    match &command {
        Command::Read(_) => {
            stats::enqueue();
            victory_gpu::event_timeline::point(victory_gpu::event_timeline::Stage::StorageEnqueue);
            if lane.batch_start.is_none() {
                let now = std::time::Instant::now();
                if let Some(published) = lane.last_published.take() {
                    stats::THINK.record(now.duration_since(published));
                }
                lane.batch_start = Some(now);
            }
        }
        Command::Status(_) => lane.batch_starts.push_back(lane.batch_start.take()),
    }
    #[cfg(feature = "diagnostics")]
    let mut command = command;
    #[cfg(feature = "diagnostics")]
    if let Command::Read(read) = &mut command {
        read.note.inserted = Some(std::time::Instant::now());
        read.note.hold = victory_gpu::event_timeline::begin_token(victory_gpu::event_timeline::Stage::StorageUnsubmittedHold);
    }
    lane.unsubmitted.push(command);
    if half_submits() && lane.unsubmitted.len() >= (lane.capacity / 2).max(1) {
        lanes.submit(id, true);
        scheduler.work.notify_all();
    }
}

/// The title's submit, where its page lists become valid ([`half_submits`]):
/// the pages are mapped just before, also those under addresses without a
/// list (memory only the CPU sees).
extern "system" fn submit(this: QueueRef) {
    #[cfg(feature = "diagnostics")]
    let called = std::time::Instant::now();
    let _called = victory_gpu::timeline::span("the title's DirectStorage Submit");
    // SAFETY: as above.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    #[cfg(feature = "diagnostics")]
    {
        stats::SUBMIT_LOCK.record(called.elapsed());
        if let Some(lane) = lanes.lanes.get_mut(&id) {
            lane.submit_called = Some(called);
        }
    }
    let pending = lanes.lanes.get(&id).map_or(0, |l| l.unsubmitted.len());
    tracing::debug!(commands = pending, "dstorage: submit");
    lanes.submit(id, false);
    scheduler.work.notify_all();
}

/// Ends the queue whatever its reference count: what was not started never
/// completes, and this returns once the reads already running have
/// finished. The title calls this, not `Release`.
extern "system" fn close(this: QueueRef) {
    // SAFETY: as above.
    close_lane(unsafe { &*this }.state.id);
}

/// Reads, inflates and/or unpacks, and writes one request.
fn execute(request: &Request) -> Result<(), HRESULT> {
    // Freeze provider selection before inspecting any payload.
    let provider = BCPACK_PROVIDER.get_or_init(|| None).as_ref();
    let options = request.options;
    route::dispatch(
        options,
        provider.is_some(),
        matches!(provider, Some(BcpackProvider::Builtin)),
        |reason| {
            static WARNED_TABLES: AtomicBool = AtomicBool::new(false);
            static WARNED_OPTIONS: AtomicBool = AtomicBool::new(false);
            static WARNED_CODEC: AtomicBool = AtomicBool::new(false);
            let (warned, why, hr) = match reason {
                route::Rejection::UnsupportedOptions => (&WARNED_OPTIONS, "unsupported options", E_NOTIMPL),
                route::Rejection::MissingTables => (&WARNED_TABLES, "missing BCPack provider", E_NOTIMPL),
                route::Rejection::UnsupportedCodec => (&WARNED_CODEC, "unsupported BCPack format", INVALID_DATA),
            };
            if !warned.load(Ordering::Relaxed) && !warned.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    options = format_args!("{options:#x}"),
                    hr = format_args!("{:#010x}", hr as u32),
                    "dstorage: request failed: {why}"
                );
            }
            hr
        },
        |zlib, bc| execute_supported(request, zlib, bc, provider),
    )
}

fn execute_supported(request: &Request, zlib: bool, bc: u8, provider: Option<&BcpackProvider>) -> Result<(), HRESULT> {
    let options = request.options;
    let fail = |hr: HRESULT, why: &str| {
        tracing::warn!(
            options = format_args!("{options:#x}"),
            offset = request.offset,
            source_size = request.source_size,
            destination_size = request.destination_size,
            intermediate_size = request.intermediate_size,
            tag = request.tag,
            name = text(request.name),
            hr = format_args!("{:#010x}", hr as u32),
            "dstorage: request failed: {why}"
        );
        hr
    };
    if request.source.is_null() || request.destination.is_null() {
        return Err(fail(E_INVALIDARG, "no source or destination"));
    }
    let size = request.destination_size as usize;
    if !zlib && bc == 0 {
        if request.source_size > request.destination_size {
            return Err(fail(E_INVALIDARG, "source larger than destination"));
        }
        let size = request.source_size as usize;
        return into_destination(request, size, |out| read_into(request, out).map(|()| size))
            .map_err(|hr| fail(hr, "copying"));
    }
    let source = read_source(request).map_err(|hr| fail(hr, "reading the source"))?;
    let source = if bc != 0 && zlib {
        let mut packed = vec![0; request.intermediate_size as usize];
        let n = inflate(&source, &mut packed).map_err(|hr| fail(hr, "zlib"))?;
        packed.truncate(n);
        Cow::Owned(packed)
    } else {
        source
    };
    if let Some(p @ (BcpackProvider::Builtin | BcpackProvider::Decoder(_))) = provider.filter(|_| bc != 0) {
        if matches!(p, BcpackProvider::Builtin)
            && (!victory_formats::bcpack_builtin::minimum_input_bytes(bc).is_some_and(|n| source.len() >= n)
                || victory_formats::bcpack_builtin::symbol_bytes(bc, size as u64).is_none())
        {
            return Err(fail(INVALID_DATA, "BCPack stream shape"));
        }
        let mut decoded = Vec::new();
        decoded.try_reserve_exact(size).map_err(|_| fail(E_OUTOFMEMORY, "allocating decoded output"))?;
        decoded.resize(size, 0);
        stage(3, || match p {
            BcpackProvider::Builtin => victory_formats::bcpack_builtin::decode(bc, &source, &mut decoded).map_err(|_| BcpackDecodeError),
            BcpackProvider::Decoder(decoder) => decoder.decode(bc, &source, &mut decoded),
            BcpackProvider::Tables(_) => unreachable!(),
        }).map_err(|_| fail(INVALID_DATA, "BCPack decoder"))?;
        into_destination(request, size, |out| {
            out.copy_from_slice(&decoded);
            Ok(out.len())
        })?;
    } else {
        into_destination(request, size, |out| match provider.filter(|_| bc != 0) {
            Some(BcpackProvider::Tables(tables)) => stage(3, || bcpack::decode(bc, &source, out, tables))
                .map(|()| out.len())
                .map_err(|e| fail(INVALID_DATA, &e.to_string())),
            Some(BcpackProvider::Builtin | BcpackProvider::Decoder(_)) => unreachable!(),
            None => inflate(&source, out).map_err(|hr| fail(hr, "zlib")),
        })?;
    }
    tracing::trace!(
        options = format_args!("{options:#x}"),
        offset = request.offset,
        size,
        "dstorage: request done"
    );
    Ok(())
}

/// Inflates a zlib stream into `out`, returning the bytes written. A stream
/// that ends short of `out` passes: the title's chunks fill it exactly, and
/// nothing says that is required.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    stage(1, || inflate_inner(source, out))
}

fn inflate_inner(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static INFLATE: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(true, 15));
    }
    INFLATE.with_borrow_mut(|state| {
        state.reset(true);
        // `Inflate::decompress` cannot distinguish a valid empty stream from
        // an insufficient buffer when `avail_out == 0`, so use a 1-byte scratch
        // destination and verify `written <= out_len` afterward.
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        let (mut in_pos, mut out_pos) = (0usize, 0usize);
        let status = loop {
            match state.decompress(
                &source[in_pos..],
                &mut dest[out_pos..],
                zlib_rs::InflateFlush::NoFlush,
            ) {
                Ok(zlib_rs::Status::StreamEnd) => break Ok(zlib_rs::Status::StreamEnd),
                Ok(zlib_rs::Status::Ok) => {
                    let next_in = state.total_in() as usize;
                    let next_out = state.total_out() as usize;
                    if next_in == in_pos && next_out == out_pos {
                        break Ok(zlib_rs::Status::BufError);
                    }
                    in_pos = next_in;
                    out_pos = next_out;
                }
                other => break other,
            }
        };
        let written = state.total_out() as usize;
        match status {
            Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// A compressed request's source: borrowed from memory, or read from the
/// file.
fn read_source(request: &Request) -> Result<Cow<'static, [u8]>, HRESULT> {
    let size = request.source_size as usize;
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast(), size) };
        return Ok(Cow::Borrowed(bytes));
    }
    let mut bytes = vec![0; size];
    read_into(request, &mut bytes)?;
    Ok(Cow::Owned(bytes))
}

/// Nanoseconds workers spent reading files, for the debug summary.
static READING: AtomicU64 = AtomicU64::new(0);

/// How often a read the host refuses is tried again (about 0.25 s in all).
const READ_RETRIES: u32 = 8;

/// Fills `out` (the source size) from the request's file or memory.
fn read_into(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `out.len()` bytes until completion.
        out.copy_from_slice(unsafe { std::slice::from_raw_parts(request.source.cast(), out.len()) });
        return Ok(());
    }
    stage(0, || read_file_into(request, out))
}

fn read_file_into(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    // SAFETY: a file object we created; the title keeps it open.
    let files = &unsafe { &*request.source.cast::<Instance<File>>() }
        .state
        .files;
    let started = std::time::Instant::now();
    let (mut done, mut tries) = (0, 0);
    let result = loop {
        if done == out.len() {
            break Ok(());
        }
        let error = match files.read_at(&mut out[done..], request.offset + done as u64) {
            Ok(0) => break Err(END_OF_FILE),
            Ok(n) => {
                done += n;
                continue;
            }
            Err(error) => error,
        };
        // Title memory the GPU side guards again in the moment between our
        // opening it and the kernel's write fails the read (and a busy host
        // can refuse one): opened again and tried again, since the title
        // never learns of a failed read.
        tracing::warn!(
            %error,
            offset = request.offset,
            size = out.len(),
            done,
            tries,
            "dstorage: a read of the file failed"
        );
        if tries == READ_RETRIES {
            break Err(from_win32(&error));
        }
        std::thread::sleep(std::time::Duration::from_millis(1 << tries));
        tries += 1;
        victory_gpu::kernel_will_write(out.as_ptr() as usize + done, out.len() - done);
    };
    READING.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    result
}

/// Runs `fill` on the destination's first `len` bytes; `fill` returns how
/// many it produced. GPU-visible destinations are host memory like the
/// rest (GPU address = CPU address), so an address is written in place;
/// physical pages are too when they are consecutive pages of one
/// allocation, and otherwise go through a buffer.
fn into_destination(
    request: &Request,
    len: usize,
    fill: impl FnMut(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    stage(2, || into_destination_inner(request, len, fill))
}

fn into_destination_inner(
    request: &Request,
    len: usize,
    mut fill: impl FnMut(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    if request.options & PAGE_DESTINATION == 0 {
        // Raw reads land through the kernel, which does not fault into the
        // GPU side's guard on title buffers; open them first, and until the
        // bytes are there.
        let writing = victory_gpu::kernel_writing(request.destination as usize, len);
        // SAFETY: the title's destination holds `destination_size` bytes, at
        // least `len`, and nothing else writes it until completion.
        let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
        let filled = fill(out).map(drop);
        drop(writing);
        // Again now that the bytes are there: a texture looked at in between
        // was uploaded without them (`xmem::pages_written`).
        if super::xmem::stream_notice() {
            victory_gpu::kernel_will_write(request.destination as usize, len);
        } else {
            victory_gpu::title_memory_written(request.destination as usize, len, false);
        }
        return filled;
    }
    let offset = (request.page_offset & 0xffff) as usize;
    let list = request.destination.cast();
    let mut pages = page_list(list, offset, len);
    // The title sees its destination through the pages its list names: if
    // it names others by the time the data is written, they get it as well.
    // (Said aloud: by the title's protocol a submitted request's list stays
    // as it is.)
    for _ in 0..3 {
        into_pages(&pages, offset, len, &mut fill)?;
        let now = read_list(list, offset, len);
        if now == pages || !super::xmem::pages_known(&now, offset, len) {
            break;
        }
        tracing::warn!(
            list = format_args!("{list:p}"),
            offset,
            len,
            first = pages.first(),
            first_now = now.first(),
            "dstorage: a destination's page list changed during the write; written to its new pages too"
        );
        pages = now;
    }
    Ok(())
}

/// Runs `fill` on `len` bytes of `pages`, from `offset` into the first.
fn into_pages(
    pages: &[usize],
    offset: usize,
    len: usize,
    mut fill: impl FnMut(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    // Consecutive pages of one allocation (the usual case): written in
    // place through one view.
    if let Some(mut window) = super::xmem::page_window(pages, offset, len) {
        let filled = fill(window.bytes()).map(drop);
        super::xmem::pages_written(pages, offset, len);
        return filled;
    }
    let mut data = vec![0; len];
    let n = fill(&mut data)?;
    // A page the title has just made, or a view the host refuses for a moment (commit
    // or address space short while a load maps many at once), can come right a little
    // later: tried again before the request fails (`VICTORY_DSTORAGE_RETRIES`, default 12,
    // about 1.5 s in all).
    static RETRIES: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let retries = *RETRIES.get_or_init(|| {
        std::env::var("VICTORY_DSTORAGE_RETRIES").ok().and_then(|v| v.parse().ok()).unwrap_or(12)
    });
    let mut written = super::xmem::write_physical(pages, offset, &data[..n]);
    let mut tries = 0;
    while !written && tries < retries {
        std::thread::sleep(std::time::Duration::from_millis((2u64 << tries.min(6)).min(128)));
        tries += 1;
        written = super::xmem::write_physical(pages, offset, &data[..n]);
    }
    if written {
        super::xmem::pages_written(pages, offset, n);
        if tries > 0 {
            tracing::info!(offset, len, tries, "dstorage: a destination's physical pages written after a retry");
        }
        Ok(())
    } else {
        let known = super::xmem::pages_known(pages, offset, len);
        tracing::warn!(known, last_error = std::io::Error::last_os_error().raw_os_error(), "dstorage: retries used up");
        // Said aloud: the title never reads a request's result
        // (it only polls for completion), so a destination left unwritten
        // is a model or texture that silently holds whatever its pages
        // held before.
        tracing::warn!(
            offset,
            len,
            pages = pages.len(),
            "dstorage: a destination's physical pages could not be written (unknown page or a host failure); its request fails"
        );
        Err(E_INVALIDARG)
    }
}

/// The page numbers `list` holds now, one per 64 KiB of destination.
fn read_list(list: *const usize, offset: usize, len: usize) -> Vec<usize> {
    (0..(offset + len).div_ceil(PAGE))
        // SAFETY: the title passes a page number per 64 KiB of
        // destination, which holds at least `len` bytes from `offset`;
        // it may be writing them.
        .map(|i| unsafe { list.add(i).read_volatile() })
        .collect()
}

/// The request's page numbers. A list is the part of the title's own page
/// table (one number per 64 KiB of its address range) that describes the
/// destination, filled in when the title submits the batch, so it is valid
/// here. It is only ever overwritten: an address the title unmapped keeps
/// the number of the page it had, which the title maps elsewhere soon after,
/// so a number the title owns says nothing about whether it is the right
/// one ([`half_submits`]). Page 0 does (an address never mapped yet): a list
/// with a page the title does not own is read again for a while, up to
/// 1.5 s; what it holds then is used as it is.
fn page_list(list: *const usize, offset: usize, len: usize) -> Vec<usize> {
    let mut pages = read_list(list, offset, len);
    if super::xmem::pages_known(&pages, offset, len) {
        return pages;
    }
    // Timed from here: what took long before was the lock on the page table
    // (which the title's mapping calls hold), not the list.
    let started = std::time::Instant::now();
    let mut known = false;
    while !known && started.elapsed().as_millis() < 1500 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        pages = read_list(list, offset, len);
        known = super::xmem::pages_known(&pages, offset, len);
    }
    #[cfg(feature = "diagnostics")]
    {
        stats::PAGE_WAITS.fetch_add(1, Ordering::Relaxed);
        stats::PAGE_MS.fetch_add(started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    tracing::warn!(
        ms = started.elapsed().as_millis() as u64,
        known,
        "dstorage: a destination's page list was not filled in yet"
    );
    pages
}

/// Slots by the 2020 order, which the argument shapes at
/// the title's call sites match (0x18, 0x20, 0x30 and 0x40 are called).
static QUEUE_VTABLE: Methods<12> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<Queue> as *const (),
    release::<Queue> as *const (),
    enqueue_request as *const (), // 0x18
    enqueue_status as *const (),  // 0x20
    missing::<5> as *const (),    // 0x28 (2020: fence signal)
    submit as *const (),          // 0x30
    missing::<7> as *const (),    // 0x38 (2020: cancel by tag)
    close as *const (),           // 0x40
    missing::<9> as *const (),    // 0x48 (2020: error event)
    missing::<10> as *const (),   // 0x50 (2020: error record)
    missing::<11> as *const (),   // 0x58 (2020: queue info)
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dstorage",
        dlls: &["xcrdapi.dll"],
        exports: vec![hle_export!(DStorageGetFactory)],
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::modules::xgameruntime::method;

    fn call<F: Copy>(object: *mut c_void, slot: usize) -> F {
        // SAFETY: every object here starts with the runtime header.
        method(unsafe { &*object.cast::<Object>() }, slot)
    }

    fn factory() -> *mut c_void {
        let mut factory = std::ptr::null_mut();
        assert_eq!(DStorageGetFactory(&FACTORY, &mut factory), S_OK);
        factory
    }

    fn open(path: &std::path::Path) -> *mut c_void {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let open: extern "system" fn(*mut c_void, *const u16, *const Guid, Out) -> HRESULT =
            call(factory(), 0x20);
        let mut file = std::ptr::null_mut();
        assert_eq!(
            open(factory(), wide.as_ptr(), std::ptr::null(), &mut file),
            S_OK
        );
        file
    }

    fn status_array(capacity: u32) -> *mut c_void {
        let create: extern "system" fn(
            *mut c_void,
            u32,
            *const c_char,
            *const Guid,
            Out,
        ) -> HRESULT = call(factory(), 0x28);
        let mut array = std::ptr::null_mut();
        let name = c"test".as_ptr();
        assert_eq!(
            create(factory(), capacity, name, std::ptr::null(), &mut array),
            S_OK
        );
        array
    }

    fn new_queue(source_type: u64) -> *mut c_void {
        queue_with(0x80, 0, source_type)
    }

    fn queue_with(capacity: u16, priority: i8, source_type: u64) -> *mut c_void {
        let create: extern "system" fn(*mut c_void, *const QueueDesc, *const Guid, Out) -> HRESULT =
            call(factory(), 0x50);
        let desc = QueueDesc {
            source_type,
            capacity,
            priority,
            name: c"test".as_ptr(),
            unknown: 1,
        };
        let mut queue = std::ptr::null_mut();
        assert_eq!(create(factory(), &desc, std::ptr::null(), &mut queue), S_OK);
        queue
    }

    fn request(
        options: u64,
        destination: *mut c_void,
        destination_size: usize,
        source: *const c_void,
        offset: u64,
        source_size: usize,
    ) -> Request {
        Request {
            options,
            destination,
            page_offset: 0,
            destination_size: destination_size as u32,
            source,
            offset,
            source_size: source_size as u32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    fn enqueue(queue: *mut c_void, request: &Request) {
        let f: extern "system" fn(*mut c_void, *const Request) = call(queue, 0x18);
        f(queue, request);
    }

    fn enqueue_status(queue: *mut c_void, array: *mut c_void, index: u32) {
        let f: extern "system" fn(*mut c_void, *mut c_void, u32) = call(queue, 0x20);
        f(queue, array, index);
    }

    fn void(object: *mut c_void, slot: usize) {
        let f: extern "system" fn(*mut c_void) = call(object, slot);
        f(object);
    }

    fn result(array: *mut c_void, index: u32) -> HRESULT {
        let f: extern "system" fn(*mut c_void, u32) -> HRESULT = call(array, 0x20);
        f(array, index)
    }

    /// Polls as the title does, then returns the entry's result.
    fn wait(array: *mut c_void, index: u32) -> HRESULT {
        let done: extern "system" fn(*mut c_void, u32) -> bool = call(array, 0x18);
        let start = Instant::now();
        while !done(array, index) {
            assert!(start.elapsed() < Duration::from_secs(10), "never completed");
            std::thread::sleep(Duration::from_millis(1));
        }
        result(array, index)
    }

    fn file_with(bytes: &[u8]) -> (tempfile::TempDir, *mut c_void) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.bin");
        std::fs::write(&path, bytes).unwrap();
        let file = open(&path);
        (dir, file)
    }

    #[test]
    fn trace_file_names_follow_final_release_and_disabled_mode() {
        let dir = tempfile::tempdir().unwrap();
        let open_traced = |name: &str, trace: bool| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"generated").unwrap();
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let mut file = std::ptr::null_mut();
            assert_eq!(open_file_with_trace(wide.as_ptr(), std::ptr::null(), &mut file, trace), S_OK);
            (file, path.to_string_lossy().into_owned())
        };
        let (file, path) = open_traced("first.bin", true);
        let add_ref: extern "system" fn(*mut c_void) -> u32 = call(file, 0x08);
        let release: extern "system" fn(*mut c_void) -> u32 = call(file, 0x10);
        let address = file as usize;
        assert_eq!(walls_file_name(address).as_deref(), Some(path.as_str()));
        assert_eq!(add_ref(file), 2);
        assert_eq!(release(file), 1);
        assert_eq!(walls_file_name(address).as_deref(), Some(path.as_str()));
        assert_eq!(release(file), 0);
        assert_eq!(walls_file_name(address), None, "closed file must no longer have a trace name");

        let (file, path) = open_traced("second.bin", true);
        assert_eq!(walls_file_name(file as usize).as_deref(), Some(path.as_str()));
        assert_eq!(release(file), 0);
        assert_eq!(walls_file_name(file as usize), None);
        let (file, _) = open_traced("disabled.bin", false);
        assert_eq!(walls_file_name(file as usize), None, "disabled tracing must not register paths");
        assert_eq!(release(file), 0);
        assert_eq!(walls_file_name(0), None);
    }

    fn pattern(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    #[test]
    fn request_layout_is_the_titles() {
        assert_eq!(size_of::<Request>(), 0x48);
        assert_eq!(std::mem::offset_of!(Request, destination_size), 0x18);
        assert_eq!(std::mem::offset_of!(Request, source), 0x20);
        assert_eq!(std::mem::offset_of!(Request, source_size), 0x30);
        assert_eq!(std::mem::offset_of!(Request, name), 0x40);
        assert_eq!(std::mem::offset_of!(QueueDesc, unknown), 0x18);
    }

    fn compress_zlib(plain: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
        let (packed, rc) =
            zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(6));
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        packed.to_vec()
    }

    #[test]
    fn raw_and_zlib_reads_from_a_file() {
        let plain = pattern(300_000);
        let packed = compress_zlib(&plain);
        let mut contents = plain.clone();
        contents.extend_from_slice(&packed);
        let (_dir, file) = file_with(&contents);
        let (queue, array) = (new_queue(0), status_array(1));

        let mut raw = vec![0u8; 1000];
        let mut inflated = vec![0u8; plain.len()];
        let at = |b: &mut Vec<u8>| b.as_mut_ptr().cast();
        enqueue(queue, &request(0, at(&mut raw), 1000, file, 5000, 1000));
        let offset = plain.len() as u64;
        let zlib = request(
            ZLIB,
            at(&mut inflated),
            plain.len(),
            file,
            offset,
            packed.len(),
        );
        enqueue(queue, &zlib);
        enqueue_status(queue, array, 0);
        assert_eq!(result(array, 0), E_PENDING, "pending until done");
        void(queue, 0x30);
        assert_eq!(wait(array, 0), S_OK);
        assert_eq!(raw, plain[5000..6000]);
        assert_eq!(inflated, plain);
        void(queue, 0x40);
    }

    #[test]
    fn memory_sources_inflate_too() {
        let plain = pattern(70_000);
        let packed = compress_zlib(&plain);
        let (queue, array) = (new_queue(1), status_array(1));
        let mut out = vec![0u8; plain.len()];
        let options = ZLIB | MEMORY_SOURCE;
        let r = request(
            options,
            out.as_mut_ptr().cast(),
            out.len(),
            packed.as_ptr().cast(),
            0,
            packed.len(),
        );
        enqueue(queue, &r);
        enqueue_status(queue, array, 0);
        void(queue, 0x30);
        assert_eq!(wait(array, 0), S_OK);
        assert_eq!(out, plain);
    }

    #[test]
    fn statuses_complete_in_order_with_the_first_failure() {
        let contents = pattern(4096);
        let (_dir, file) = file_with(&contents);
        let (queue, array) = (new_queue(0), status_array(3));
        // Requests in flight together run in any order, so none of them
        // shares a destination (failed ones leave theirs undefined).
        let mut buffers = [[0u8; 16]; 5];
        let [failed, failed_too, out, other, bcpack] = buffers.each_mut().map(|b| b.as_mut_ptr().cast());

        // Segment 0: a read past the end, then a bad stream; the first wins.
        enqueue(queue, &request(0, failed, 16, file, 4090, 16));
        enqueue(queue, &request(ZLIB, failed_too, 16, file, 0, 16));
        enqueue_status(queue, array, 0);
        // Segment 1: two reads.
        enqueue(queue, &request(0, other, 16, file, 0, 16));
        enqueue(queue, &request(0, out, 16, file, 100, 16));
        enqueue_status(queue, array, 1);
        void(queue, 0x30);
        // Segment 2: a BCPack request (BC7) whose stream is empty fails.
        enqueue(queue, &request(7 << 1, bcpack, 16, file, 0, 0));
        enqueue_status(queue, array, 2);
        void(queue, 0x30);

        assert_eq!(wait(array, 2), E_NOTIMPL);
        assert_eq!(result(array, 0), END_OF_FILE);
        assert_eq!(result(array, 1), S_OK);
        assert_eq!(buffers[2], contents[100..116]);
        assert_eq!(buffers[3], contents[..16]);
    }

    #[test]
    fn half_a_queue_waits_for_the_submit() {
        use crate::modules::xmem;
        // Two pages the title owns: the one its list still names from
        // earlier, and the one it maps for this batch when it submits.
        let mut pages = [0usize; 2];
        let mut n = 2;
        assert_eq!(xmem::XMemAllocatePhysicalPages(0, &mut n, pages.as_mut_ptr()), 1);
        let [stale, right] = pages;
        let plain = pattern(64);
        let mut list = [stale];
        let (queue, array) = (new_queue(1), status_array(1));
        // More than half of the queue's 128.
        for i in 0..100 {
            let mut r = request(
                PAGE_DESTINATION | MEMORY_SOURCE,
                list.as_mut_ptr().cast(),
                plain.len(),
                plain.as_ptr().cast(),
                0,
                plain.len(),
            );
            r.page_offset = i * 64;
            enqueue(queue, &r);
        }
        std::thread::sleep(Duration::from_millis(50));
        // SAFETY: our own list, which a worker may be reading.
        unsafe { std::ptr::write_volatile(list.as_mut_ptr(), right) };
        enqueue_status(queue, array, 0);
        void(queue, 0x30);
        assert_eq!(wait(array, 0), S_OK);
        let bytes = |page: usize| -> Vec<u8> {
            xmem::page_window(&[page], 0, 6400).unwrap().bytes().to_vec()
        };
        assert!(bytes(stale) == [0; 6400], "written to the page the list named before");
        assert!(bytes(right) == plain.repeat(100), "not written to the page the list names");
    }

    #[test]
    fn a_full_queue_submits_itself() {
        let (_dir, file) = file_with(&pattern(64));
        let create: extern "system" fn(*mut c_void, *const QueueDesc, *const Guid, Out) -> HRESULT =
            call(factory(), 0x50);
        let desc = QueueDesc {
            source_type: 0,
            capacity: 4,
            priority: 1,
            name: c"small".as_ptr(),
            unknown: 1,
        };
        let mut queue = std::ptr::null_mut();
        assert_eq!(create(factory(), &desc, std::ptr::null(), &mut queue), S_OK);
        let array = status_array(1);
        let mut outs = [[0u8; 16]; 4];
        for out in &mut outs[..2] {
            enqueue(queue, &request(0, out.as_mut_ptr().cast(), 16, file, 8, 16));
        }
        enqueue_status(queue, array, 0);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(result(array, 0), E_PENDING, "three of four: not submitted");
        // One more than fits: would wait for good.
        for out in &mut outs[2..] {
            enqueue(queue, &request(0, out.as_mut_ptr().cast(), 16, file, 8, 16));
        }
        assert_eq!(wait(array, 0), S_OK);
        void(queue, 0x40);
        assert!(outs[..2].iter().all(|out| out[..] == pattern(64)[8..24]));
    }

    #[test]
    fn a_list_that_changes_during_the_write_has_its_new_pages_written() {
        use crate::modules::xmem;
        let mut pages = [0usize; 4];
        let mut n = 4;
        assert_eq!(xmem::XMemAllocatePhysicalPages(0, &mut n, pages.as_mut_ptr()), 1);
        // In place (consecutive pages) and through a buffer.
        for old in [[pages[0], pages[1]], [pages[1], pages[0]]] {
            let new = [pages[3], pages[2]];
            let mut list = old;
            let at = list.as_mut_ptr();
            let len = PAGE + 100;
            let r = request(PAGE_DESTINATION, at.cast(), len, std::ptr::null(), 0, len);
            let mut runs = 0;
            let written = into_destination(&r, len, |out| {
                runs += 1;
                out.fill(0xa5);
                // SAFETY: our own list.
                unsafe { at.cast::<[usize; 2]>().write_volatile(new) };
                Ok(out.len())
            });
            assert_eq!((written, runs), (Ok(()), 2));
            assert!(xmem::page_window(&new[..1], 0, PAGE).unwrap().bytes().iter().all(|&b| b == 0xa5));
            assert!(xmem::page_window(&new[1..], 0, 100).unwrap().bytes().iter().all(|&b| b == 0xa5));
            for page in new {
                xmem::page_window(&[page], 0, PAGE).unwrap().bytes().fill(0);
            }
        }
    }

    #[test]
    fn a_read_into_memory_guarded_for_a_moment_is_tried_again() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, PAGE_READONLY, VirtualAlloc, VirtualProtect,
        };
        let plain = pattern(3 * 4096);
        let (_dir, file) = file_with(&plain);
        // SAFETY: a fresh allocation; its middle page is read-only until the
        // thread opens it, as a guard of the GPU side's would be.
        let at = unsafe {
            VirtualAlloc(std::ptr::null(), plain.len(), MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
        } as usize;
        assert_ne!(at, 0);
        let protect = move |to| {
            let mut old = 0;
            // SAFETY: as above.
            unsafe { VirtualProtect((at + 4096) as *const _, 4096, to, &mut old) }
        };
        assert_ne!(protect(PAGE_READONLY), 0);
        let opener = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            protect(PAGE_READWRITE)
        });
        let r = request(0, at as *mut c_void, plain.len(), file, 0, plain.len());
        assert_eq!(execute(&r), Ok(()));
        assert_ne!(opener.join().unwrap(), 0);
        // SAFETY: as above, all of it readable.
        assert_eq!(unsafe { std::slice::from_raw_parts(at as *const u8, plain.len()) }, plain);
    }

    /// What ways of reading a file give, at `VICTORY_BENCH_FILE` (a file of
    /// the title's, only read): 24 threads, requests of 48 KiB at random,
    /// first from places nobody read lately, then the same once more.
    /// `VICTORY_BENCH_FILE=... cargo test --release -p victory-hle --lib
    /// read_bench -- --ignored --nocapture`
    #[test]
    #[ignore = "a benchmark"]
    fn read_bench() {
        const THREADS: usize = 24;
        const SIZE: usize = 48 << 10;
        const READS: usize = 12_000;
        let path = std::env::var("VICTORY_BENCH_FILE").expect("VICTORY_BENCH_FILE");
        let len = std::fs::metadata(&path).unwrap().len();
        let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64 | 1;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..2 {
            for mode in [Io::One, Io::Handles, Io::Overlapped, Io::Direct] {
                let file = Files::open_for_test(&path, mode);
                let at: Vec<u64> = (0..READS).map(|_| (random() % (len - SIZE as u64)) & !15).collect();
                for pass in ["cold", "again"] {
                    let next = std::sync::atomic::AtomicUsize::new(0);
                    let busy = AtomicU64::new(0);
                    let start = Instant::now();
                    std::thread::scope(|s| {
                        for _ in 0..THREADS {
                            s.spawn(|| {
                                let mut out = vec![0u8; SIZE];
                                while let Some(&at) = at.get(next.fetch_add(1, Ordering::Relaxed)) {
                                    let began = Instant::now();
                                    let mut done = 0;
                                    while done < SIZE {
                                        done += file.read_at(&mut out[done..], at + done as u64).unwrap();
                                    }
                                    busy.fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
                                }
                            });
                        }
                    });
                    let took = start.elapsed().as_secs_f64();
                    println!(
                        "{round} {mode:?} {pass}: {:.0} MB/s, {:.2} ms a read",
                        (READS * SIZE) as f64 / took / 1e6,
                        busy.load(Ordering::Relaxed) as f64 / READS as f64 / 1e3
                    );
                }
            }
        }
    }

    /// Every way of reading a file gives its bytes, also past its end.
    #[test]
    fn every_way_of_reading_gives_the_same_bytes() {
        let plain = pattern(300_001);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.bin");
        std::fs::write(&path, &plain).unwrap();
        for mode in [Io::One, Io::Handles, Io::Overlapped, Io::Direct] {
            let file = Files::open_for_test(path.to_str().unwrap(), mode);
            for (at, len) in [(0, 4096), (1, 100), (4095, 2), (8192, 200_000), (12_345, 250_000), (299_990, 11), (300_000, 1)] {
                let mut out = vec![0u8; len];
                let mut done = 0;
                while done < len {
                    let n = file.read_at(&mut out[done..], (at + done) as u64).unwrap();
                    assert_ne!(n, 0, "{mode:?} {at} {len}");
                    done += n;
                }
                assert!(out == plain[at..at + len], "{mode:?} {at} {len}");
            }
            let mut out = [0u8; 16];
            assert_eq!(file.read_at(&mut out, 299_999).unwrap(), 2, "{mode:?}");
            assert_eq!(file.read_at(&mut out, 300_001).unwrap(), 0, "{mode:?}");
            assert_eq!(file.read_at(&mut out, 400_000).unwrap(), 0, "{mode:?}");
        }
    }

    /// Lanes without workers: what `start` picks, and when statuses land.
    fn lanes(staging: u64) -> Lanes {
        Lanes {
            lanes: HashMap::new(),
            next_id: 0,
            next_seq: 0,
            staged: 0,
            staging,
            starved: false,
            clock: [0; 3],
            now: 0,
            lane_now: [0; 3],
            done: Default::default(),
            refused: 0,
            bcpack: Default::default(),
            since: None,
        }
    }

    fn read(lanes: &mut Lanes, id: u64, options: u64, size: u32) {
        let mut r = request(options, std::ptr::null_mut(), 0, std::ptr::null(), 0, 0);
        (r.destination_size, r.source_size) = (size, size);
        let lane = lanes.lanes.get_mut(&id).unwrap();
        let note = Note::default();
        lane.unsubmitted.push(Command::Read(Read { request: r, note }));
    }

    #[cfg(feature = "diagnostics")]
    #[test]
    #[ignore = "requires exclusive access to the process-wide staging scheduler"]
    fn public_queues_capacity_with_slow_staging() {
        use std::sync::atomic::Ordering;
        assert!(!half_submits(), "run without half submission");
        let sched = scheduler().unwrap();
        let queues = [queue_with(6, -1, 0), queue_with(6, 1, 0)];
        let arrays = [status_array(2), status_array(2)];
        let source = pattern(65536);
        let small = compress_zlib(&source[..4096]);
        let large = compress_zlib(&source);
        let mut contents = small.clone();
        contents.extend_from_slice(&large);
        let (_dir, file) = file_with(&contents);
        let mut output: Vec<Vec<Vec<u8>>> = (0..2).map(|_| {
            [4096, 65536, 4096, 65536].into_iter().map(|n| vec![0; n]).collect()
        }).collect();
        {
            let mut lanes = sched.lock();
            assert_eq!(lanes.staged, 0);
            // Model staging occupied by another slow job, then release it.
            lanes.staged = 1;
            lanes.staging = 1;
        }
        for id in 0..2 {
            for buffer in &mut output[id][..2] {
                let is_small = buffer.len() == 4096;
                let r = request(ZLIB, buffer.as_mut_ptr().cast(), buffer.len(), file,
                    if is_small { 0 } else { small.len() as u64 },
                    if is_small { small.len() } else { large.len() });
                enqueue(queues[id], &r);
            }
            enqueue_status(queues[id], arrays[id], 0);
            void(queues[id], 0x30);
        }
        let release = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(250));
            let scheduler = scheduler().unwrap();
            let mut lanes = scheduler.lock();
            lanes.staged = 0;
            lanes.staging = STAGING;
            scheduler.work.notify_all();
        });
        for id in 0..2 {
            for buffer in &mut output[id][2..] {
                let is_small = buffer.len() == 4096;
                let r = request(ZLIB, buffer.as_mut_ptr().cast(), buffer.len(), file,
                    if is_small { 0 } else { small.len() as u64 },
                    if is_small { small.len() } else { large.len() });
                enqueue(queues[id], &r);
            }
            enqueue_status(queues[id], arrays[id], 1);
            void(queues[id], 0x30);
        }
        release.join().unwrap();
        for id in 0..2 {
            assert_eq!(wait(arrays[id], 0), S_OK);
            assert_eq!(wait(arrays[id], 1), S_OK);
            for buffer in &output[id] {
                assert_eq!(buffer, &source[..buffer.len()]);
            }
            void(queues[id], 0x40);
        }
        println!("count:mean/p50/p95/max us: enqueue_lock={:?} capacity={:?} held={:?} submit_lock={:?} traversal={:?}; blocked={} escape={}",
            stats::ENQUEUE_LOCK.take(), stats::CAPACITY_WAIT.take(), stats::UNSUBMITTED.take(),
            stats::SUBMIT_LOCK.take(), stats::TRAVERSAL.take(),
            stats::CAPACITY_BLOCKED.load(Ordering::Relaxed), stats::FULL_ESCAPE.load(Ordering::Relaxed));
        assert!(stats::CAPACITY_BLOCKED.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn unsubmitted_burst_waits_for_caller() {
        use std::time::{Duration, Instant};

        let mut l = lanes(STAGING);
        l.lanes.insert(0, Lane::new(-1, 2048));
        l.lanes.insert(1, Lane::new(1, 2048));
        for id in 0..2 {
            for size in [4096, 1_048_576] {
                read(&mut l, id, 0, size);
            }
            l.submit(id, false);
        }
        while let Some(job) = l.start() {
            l.finish(&job, Ok(()));
        }
        let start = Instant::now();
        for id in 0..2 {
            for size in [4096, 1_048_576] {
                read(&mut l, id, 0, size);
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(l.start().is_none(), "unsubmitted work must not start");
        for id in 0..2 {
            l.submit(id, false);
        }
        let elapsed = start.elapsed();
        let mut count = 0;
        while let Some(job) = l.start() {
            l.finish(&job, Ok(()));
            count += 1;
        }
        println!("caller-held second burst: {} ms; {count} reads", elapsed.as_millis());
        assert_eq!(count, 4);
        assert!(elapsed >= Duration::from_millis(300));
    }

    #[test]
    fn burst_is_handed_to_workers_in_parallel() {
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let mut l = lanes(STAGING);
        l.lanes.insert(0, Lane::new(0, 2048));
        for _ in 0..1700 {
            read(&mut l, 0, 0, 4096);
        }
        l.submit(0, false);
        let l = Arc::new(Mutex::new(l));
        let start = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..24 {
                let l = Arc::clone(&l);
                scope.spawn(move || loop {
                    let job = l.lock().unwrap().start();
                    let Some(job) = job else { break };
                    std::thread::sleep(Duration::from_millis(1));
                    l.lock().unwrap().finish(&job, Ok(()));
                });
            }
        });
        let elapsed = start.elapsed();
        println!("1700 requests, 24 workers, 1 ms each: {elapsed:?}");
        assert!(l.lock().unwrap().lanes[&0].running.is_empty());
        assert!(l.lock().unwrap().lanes[&0].reads.is_empty());
        assert!(elapsed < Duration::from_secs(1), "burst took {elapsed:?}");
    }

    #[test]
    fn scheduler_load_measurement() {
        use std::sync::{Arc, Barrier, Condvar, Mutex};
        use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
        use std::time::{Duration, Instant};

        fn run(batches: usize, chained: bool) {
            const N: usize = 1700;
            let mut lanes = lanes(STAGING);
            lanes.lanes.insert(0, Lane::new(0, u16::MAX));
            let shared = Arc::new((Mutex::new(lanes), Condvar::new()));
            let barrier = Arc::new(Barrier::new(25));
            let stop = AtomicBool::new(false);
            let start = Instant::now();
            let finished: Vec<_> = (0..batches).map(|_| AtomicUsize::new(0)).collect();
            let released: Vec<_> = (0..batches).map(|_| AtomicU64::new(0)).collect();
            let latency: Vec<_> = (0..batches).map(|_| AtomicU64::new(0)).collect();
            let first_pick = AtomicU64::new(0);
            let active = AtomicUsize::new(0);
            let max_active = AtomicUsize::new(0);
            let sleep_us = AtomicU64::new(0);
            let mut holds = Vec::new();
            let mut enqueues = Vec::new();
            let pickers: Vec<_> = (0..10_000).map(|_| AtomicU64::new(0)).collect();
            std::thread::scope(|scope| {
                for worker in 0..24 {
                    let shared = Arc::clone(&shared);
                    let barrier = Arc::clone(&barrier);
                    let (finished, latency, stop, first_pick, active, max_active, sleep_us) =
                        (&finished, &latency, &stop, &first_pick, &active, &max_active, &sleep_us);
                    let pickers = &pickers;
                    scope.spawn(move || {
                        barrier.wait();
                        loop {
                            let mut l = shared.0.lock().unwrap();
                            let job = loop {
                                if let Some(job) = l.start() { break job; }
                                if stop.load(Ordering::Relaxed) { return; }
                                l = shared.1.wait(l).unwrap();
                            };
                            let pick = start.elapsed().as_micros() as u64 + 1;
                            if let Some(bucket) = pickers.get((pick / 1000) as usize) {
                                bucket.fetch_or(1 << worker, Ordering::Relaxed);
                            }
                            let _ = first_pick.compare_exchange(0, pick, Ordering::Relaxed, Ordering::Relaxed);
                            if chained { shared.1.notify_one(); }
                            drop(l);
                            let n = active.fetch_add(1, Ordering::Relaxed) + 1;
                            max_active.fetch_max(n, Ordering::Relaxed);
                            let before = Instant::now();
                            let delay = if batches > 1 && job.seq % 100 == 0 { 50 } else { 1 };
                            std::thread::sleep(Duration::from_millis(delay));
                            sleep_us.fetch_add(before.elapsed().as_micros() as u64, Ordering::Relaxed);
                            active.fetch_sub(1, Ordering::Relaxed);
                            let mut l = shared.0.lock().unwrap();
                            l.finish(&job, Ok(()));
                            let batch = job.seq as usize / N;
                            if finished[batch].fetch_add(1, Ordering::AcqRel) + 1 == N {
                                latency[batch].store(start.elapsed().as_micros() as u64 + 1, Ordering::Release);
                                shared.1.notify_all();
                            }
                            drop(l);
                        }
                    });
                }
                barrier.wait();
                for batch in 0..batches {
                    if batch > 0 {
                        let due = start + Duration::from_micros(
                            released[0].load(Ordering::Acquire) + 25_000 * batch as u64,
                        );
                        if let Some(wait) = due.checked_duration_since(Instant::now()) { std::thread::sleep(wait); }
                    }
                    let mut l = shared.0.lock().unwrap();
                    let enqueue_start = Instant::now();
                    for _ in 0..N { read(&mut l, 0, 0, 80_000); }
                    enqueues.push(enqueue_start.elapsed().as_micros());
                    let began = Instant::now();
                    l.submit(0, false);
                    holds.push(began.elapsed().as_micros());
                    released[batch].store(start.elapsed().as_micros() as u64 + 1, Ordering::Release);
                    if chained { shared.1.notify_one(); } else { shared.1.notify_all(); }
                }
                let mut l = shared.0.lock().unwrap();
                while finished.iter().any(|n| n.load(Ordering::Acquire) != N) {
                    l = shared.1.wait(l).unwrap();
                }
                stop.store(true, Ordering::Relaxed);
                shared.1.notify_all();
            });
            let total = start.elapsed().as_millis();
            let mut published = 0;
            let mut times: Vec<_> = latency.iter().zip(&released).map(|(done, release)| {
                published = published.max(done.load(Ordering::Acquire));
                published.saturating_sub(release.load(Ordering::Acquire))
            }).collect();
            times.sort_unstable();
            let p95 = times[(times.len() * 95).div_ceil(100) - 1];
            let first = first_pick.load(Ordering::Relaxed).saturating_sub(released[0].load(Ordering::Relaxed));
            println!("batches={batches} wake={} total_ms={total} batch_p95_us={p95} hold_avg_us={} hold_max_us={} enqueue_avg_us={} first_pick_us={first} max_active={} avg_sleep_us={} pickers_first_20ms={:?}",
                if chained { "chain" } else { "all" }, holds.iter().sum::<u128>() / batches as u128,
                holds.iter().max().unwrap(), enqueues.iter().sum::<u128>() / batches as u128,
                max_active.load(Ordering::Relaxed), sleep_us.load(Ordering::Relaxed) / (batches * N) as u64,
                pickers.iter().skip((released[0].load(Ordering::Relaxed) / 1000) as usize)
                    .take(20).map(|b| b.load(Ordering::Relaxed).count_ones()).collect::<Vec<_>>());
        }
        run(1, false);
        run(1, true);
        run(30, false);
        run(30, true);
    }

    #[test]
    fn priorities_share_by_bytes_about_tenfold() {
        let mut l = lanes(STAGING);
        l.lanes.insert(0, Lane::new(0, 4096));
        l.lanes.insert(1, Lane::new(1, 4096));
        l.lanes.insert(2, Lane::new(2, 4096)); // real-time: as high
        for _ in 0..400 {
            for id in 0..3 {
                read(&mut l, id, 0, 4096);
            }
        }
        (0..3).for_each(|id| l.submit(id, false));
        let mut started = [0u32; 3];
        for _ in 0..330 {
            let job = l.start().unwrap();
            started[job.lane as usize] += 1;
            l.finish(&job, Ok(()));
        }
        // Normal gets about a tenth of what high and real-time get together.
        assert_eq!(started[1] + started[2], 300, "{started:?}");
        assert_eq!(started[0], 30, "{started:?}");
        assert!(started[1].abs_diff(started[2]) <= 1, "{started:?}");
    }

    #[test]
    fn staging_charges_decode_scratch_for_memory_and_file_requests() {
        let mut l = lanes(320);
        l.lanes.insert(0, Lane::new(0, 64));
        // BC7 uses sixteen u16 lanes with output_size / 8 symbols per lane,
        // in addition to the output staging allocation. A memory source is
        // borrowed, but neither of those allocations is free.
        read(&mut l, 0, MEMORY_SOURCE | (7 << 1), 64);
        read(&mut l, 0, 7 << 1, 64);
        l.submit(0, false);
        let a = l.start().unwrap();
        assert_eq!(a.staging, 320, "charge BC7 symbols and output");
        assert!(l.start().is_none(), "another decode must wait for staging");
        l.finish(&a, Ok(()));
        let b = l.start().expect("oversized request runs alone");
        assert_eq!(b.staging, 384);
        l.finish(&b, Err(INVALID_DATA));
        assert_eq!(l.staged, 0, "a failed decode releases its budget");
    }

    #[test]
    fn staging_accounts_for_intermediate_and_scatter_buffers() {
        let mut r = request(0, std::ptr::null_mut(), 0, std::ptr::null(), 0, 0);
        r.source_size = 64;
        r.destination_size = 256;
        r.intermediate_size = 128;
        for (options, expected) in [
            (0, 0),
            (MEMORY_SOURCE, 0),
            (PAGE_DESTINATION, 64),
            (PAGE_DESTINATION | MEMORY_SOURCE, 64),
            (ZLIB, 64),
            (ZLIB | MEMORY_SOURCE, 0),
            (ZLIB | PAGE_DESTINATION, 320),
            (ZLIB | PAGE_DESTINATION | MEMORY_SOURCE, 256),
            (1 << 1, 64 + 256 + 768),
            (2 << 1, 64 + 256 + 960),
            ((7 << 1) | ZLIB | PAGE_DESTINATION, 64 + 128 + 256 + 1024 + 256),
            ((7 << 1) | ZLIB | PAGE_DESTINATION | MEMORY_SOURCE, 128 + 256 + 1024 + 256),
        ] {
            r.options = options;
            assert_eq!(staging_bytes(&r), expected, "options {options:#x}");
        }
    }

    #[test]
    fn staging_bounds_compressed_bytes_in_flight() {
        let mut l = lanes(100);
        l.lanes.insert(0, Lane::new(0, 64));
        read(&mut l, 0, ZLIB, 60);
        read(&mut l, 0, ZLIB, 60);
        read(&mut l, 0, 0, 1000); // raw: straight to its destination
        l.submit(0, false);
        let first = l.start().unwrap();
        assert!(l.start().is_none(), "60 + 60 > 100");
        l.finish(&first, Ok(()));
        let second = l.start().unwrap();
        let raw = l.start().unwrap();
        assert_eq!((second.staging, raw.staging), (60, 0));
        // Alone, a request larger than the buffer still runs.
        read(&mut l, 0, ZLIB, 500);
        l.submit(0, false);
        assert!(l.start().is_none());
        l.finish(&second, Ok(()));
        assert!(l.start().is_some());
    }

    #[test]
    fn a_status_waits_for_every_earlier_read() {
        let mut l = lanes(STAGING);
        l.lanes.insert(0, Lane::new(0, 64));
        let array = status_array(2).cast::<Instance<StatusArray>>();
        let status = |index| {
            add_ref_instance(array);
            Command::Status(Status { array, index, enqueued: 0 })
        };
        read(&mut l, 0, 0, 16);
        read(&mut l, 0, 0, 16);
        l.lanes.get_mut(&0).unwrap().unsubmitted.push(status(0));
        read(&mut l, 0, 0, 16);
        l.lanes.get_mut(&0).unwrap().unsubmitted.push(status(1));
        // SAFETY: an array we created.
        for entry in unsafe { &(*array).state.entries }.iter() {
            entry.store(E_PENDING, Ordering::Release);
        }
        l.submit(0, false);
        let jobs: Vec<Job> = (0..3).map(|_| l.start().unwrap()).collect();
        // The last read and the first finish; the second then fails.
        l.finish(&jobs[2], Ok(()));
        l.finish(&jobs[0], Ok(()));
        let results = || (result(array.cast(), 0), result(array.cast(), 1));
        assert_eq!(results(), (E_PENDING, E_PENDING));
        l.finish(&jobs[1], Err(INVALID_DATA));
        assert_eq!(results(), (INVALID_DATA, S_OK));
    }

    #[test]
    fn builtin_provider_decodes_without_external_configuration() {
        // The application selects the built-in provider before the first
        // request. Run this test in a fresh process because that choice is
        // deliberately process-global and frozen by the first request.
        const CHILD: &str = "VICTORY_TEST_BUILTIN_BCPACK_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "modules::dstorage::tests::builtin_provider_decodes_without_external_configuration", "--nocapture"])
                .env(CHILD, "1").output().unwrap();
            let out = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success() && out.contains("1 passed; 0 failed"), "{out}\n{}", String::from_utf8_lossy(&child.stderr));
            return;
        }
        mod synthetic {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../victory-formats/src/bcpack_builtin_fixtures.rs"));
            pub(super) fn fixtures() -> &'static [(u8, usize, &'static [u8], &'static [u8])] { FIXTURES }
        }
        assert!(install_builtin_bcpack().is_ok());
        for &(kind, _, packed, expected) in synthetic::fixtures() {
            for zlib in [false, true] {
                let input = if zlib { compress_zlib(packed) } else { packed.to_vec() };
                let mut output = vec![0xa5; expected.len()];
                let mut r = request(MEMORY_SOURCE | (kind as u64) << 1 | u64::from(zlib),
                    output.as_mut_ptr().cast(), output.len(), input.as_ptr().cast(), 0, input.len());
                r.intermediate_size = packed.len() as u32;
                assert_eq!(execute(&r), Ok(()), "kind {kind}, zlib {zlib}");
                assert_eq!(output, expected, "kind {kind}, zlib {zlib}");
                // A malformed stream cannot publish even partial decoded bytes.
                output.fill(0xa5);
                let mut invalid = packed.to_vec();
                invalid.push(0xff);
                let input = if zlib { compress_zlib(&invalid) } else { invalid.clone() };
                let mut r = request(MEMORY_SOURCE | (kind as u64) << 1 | u64::from(zlib),
                    output.as_mut_ptr().cast(), output.len(), input.as_ptr().cast(), 0, input.len());
                r.intermediate_size = invalid.len() as u32;
                assert_eq!(execute(&r), Err(INVALID_DATA));
                assert!(output.iter().all(|&v| v == 0xa5));
            }
        }
        assert!(install_builtin_bcpack().is_err());
    }

    #[test]
    fn bcpack_requests_are_rejected_before_payload_access() {
        let mut out = [0xa5u8; 16];
        // A non-null, invalid source must never be dereferenced for either option.
        for options in [4 << 1, ZLIB | 4 << 1] {
            let r = request(options | MEMORY_SOURCE, out.as_mut_ptr().cast(), 16,
                std::ptr::dangling::<u8>().cast(), 0, 16);
            assert_eq!(execute(&r), Err(E_NOTIMPL));
            assert_eq!(out, [0xa5; 16]);
        }
        assert!(install_bcpack_decoder(Box::new(SyntheticDecoder(Default::default()))).is_err());
    }

    fn generated_bc4_fixture() -> (Vec<u8>, [u8; 88], [u8; 16]) {
        // Synthetic models and stream, not a real table or compatibility test.
        let mut bytes = Vec::new();
        for m in 0..128 {
            let g = m / 16;
            for b in 0..9 {
                let f: u16 = if b < g + 2 { 1 << (15 - g) } else { 0 };
                bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        bytes.extend([0; 256 + 64 + 256]);
        bytes.extend((0..64u8).map(|v| (v & 7) | (v >> 3) << 4));
        bytes.resize(bcpack::TABLES_SIZE, 0);
        let stream: [u8; 88] = [
            0, 0, 0, 0, 0, 0, 0, 0, 5, 5, 5, 5, 4, 4, 4, 4, 1, 1, 1, 1, 0x10, 0x10, 0x10, 0x10, 2, 1,
            0, 0, 0, 0, 0, 0, 0, 0, 0x14, 5, 0x20, 0x68, 0xb0, 0xf8, 3, 3, 2, 2, 0x24, 0x24, 0x24,
            0x24, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 4, 4, 0x10, 0x10, 0x10, 0x10, 0, 0, 0, 0,
            0x20, 0x68, 0xb0, 0xf8, 0x24, 0x24, 0x24, 0x24, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        let code = [0u64, 2, 3, 4, 5, 6, 7, 1];
        let block = |e0: u64, e1: u64, add: usize| {
            let bits = (0..16).fold(0, |a, p| a | code[(p + add) & 7] << (16 + 3 * p));
            (e0 | e1 << 8 | bits).to_le_bytes()
        };
        let mut expected = [0; 16];
        expected[..8].copy_from_slice(&block(138, 125, 0));
        expected[8..].copy_from_slice(&block(139, 126, 1));
        (bytes, stream, expected)
    }

    struct SyntheticDecoder(std::sync::Arc<Mutex<Vec<(u8, Vec<u8>, usize)>>>);

    impl BcpackDecoder for SyntheticDecoder {
        fn decode(&self, kind: u8, input: &[u8], output: &mut [u8]) -> Result<(), BcpackDecodeError> {
            self.0.lock().unwrap().push((kind, input.to_vec(), output.len()));
            if input.first() == Some(&0xff) {
                if let Some(first) = output.first_mut() { *first = 0x99; }
                return Err(BcpackDecodeError);
            }
            output.fill(kind);
            Ok(())
        }
    }

    #[test]
    fn generated_bc4_direct_and_zlib_routes() {
        let (bytes, stream, expected) = generated_bc4_fixture();
        let provider = BcpackProvider::Tables(Box::new(Tables::parse(&bytes).unwrap()));
        for zlib in [false, true] {
            let input = if zlib { compress_zlib(&stream) } else { stream.to_vec() };
            let mut output = [0; 16];
            let mut r = request(MEMORY_SOURCE | 4 << 1 | u64::from(zlib), output.as_mut_ptr().cast(), 16,
                input.as_ptr().cast(), 0, input.len());
            r.intermediate_size = stream.len() as u32;
            assert_eq!(execute_supported(&r, zlib, 4, Some(&provider)), Ok(()));
            assert_eq!(output, expected);
        }
    }

    /// Process-global provider: run this test alone in a fresh process.
    #[test]
    #[ignore = "requires a fresh process and explicit exact selection"]
    fn generated_bc4_installed_provider_execute() {
        let (bytes, stream, expected) = generated_bc4_fixture();
        assert!(BCPACK_PROVIDER.get().is_none());
        assert!(install_bcpack_tables(Tables::parse(&bytes).unwrap()).is_ok());
        let installed = BCPACK_PROVIDER.get().unwrap().as_ref().unwrap() as *const BcpackProvider;

        let execute_fixture = |zlib| {
            let input = if zlib { compress_zlib(&stream) } else { stream.to_vec() };
            let mut output = [0; 16];
            let mut r = request(MEMORY_SOURCE | 4 << 1 | u64::from(zlib), output.as_mut_ptr().cast(), 16,
                input.as_ptr().cast(), 0, input.len());
            r.intermediate_size = stream.len() as u32;
            assert_eq!(execute(&r), Ok(()));
            assert_eq!(output, expected);
        };
        execute_fixture(false);
        let mut different = bytes;
        different[128 * 9 * 2 + 256 + 64 + 256] = 0x77;
        assert!(install_bcpack_tables(Tables::parse(&different).unwrap()).is_err());
        assert!(install_bcpack_decoder(Box::new(SyntheticDecoder(Default::default()))).is_err());
        assert_eq!(BCPACK_PROVIDER.get().unwrap().as_ref().unwrap() as *const BcpackProvider, installed);
        execute_fixture(false);
        execute_fixture(true);

        for bc in [2, 8, 9, 10, 11, 12, 13, 14, 15] {
            for zlib in [false, true] {
                let r = request(MEMORY_SOURCE | bc << 1 | u64::from(zlib),
                    std::ptr::dangling_mut::<u8>().cast(), 16,
                    std::ptr::dangling::<u8>().cast(), 0, 16);
                assert_eq!(execute(&r), Err(INVALID_DATA));
            }
        }

        let (queue, array) = (new_queue(1), status_array(2));
        let mut rejected = [0xa5u8; 16];
        let input = [0x37u8; 16];
        let mut output = [0u8; 16];
        enqueue(queue, &request(MEMORY_SOURCE | ZLIB | 2 << 1, rejected.as_mut_ptr().cast(), 16,
            std::ptr::dangling::<u8>().cast(), 0, 16));
        enqueue_status(queue, array, 0);
        enqueue(queue, &request(MEMORY_SOURCE, output.as_mut_ptr().cast(), 16,
            input.as_ptr().cast(), 0, 16));
        enqueue_status(queue, array, 1);
        void(queue, 0x30);
        assert_eq!(wait(array, 0), INVALID_DATA);
        assert_eq!(wait(array, 1), S_OK);
        assert_eq!(rejected, [0xa5; 16]);
        assert_eq!(output, input);
        void(queue, 0x40);
    }

    /// Process-global provider: run this test alone in a fresh process.
    #[test]
    #[ignore = "requires a fresh process and explicit exact selection"]
    fn generated_external_provider_is_staged_and_isolated() {
        let calls = std::sync::Arc::new(Mutex::new(Vec::new()));
        assert!(BCPACK_PROVIDER.get().is_none());
        assert!(install_bcpack_decoder(Box::new(SyntheticDecoder(calls.clone()))).is_ok());
        assert!(install_bcpack_decoder(Box::new(SyntheticDecoder(Default::default()))).is_err());
        let (bytes, _, _) = generated_bc4_fixture();
        assert!(install_bcpack_tables(Tables::parse(&bytes).unwrap()).is_err());

        let plain = [1u8, 2, 3, 4, 5];
        for kind in [1u8, 3, 4, 5, 6, 7] {
            for zlib in [false, true] {
                let input = if zlib { compress_zlib(&plain) } else { plain.to_vec() };
                let mut output = [0xa5u8; 16];
                let mut r = request(MEMORY_SOURCE | (kind as u64) << 1 | u64::from(zlib),
                    output.as_mut_ptr().cast(), output.len(), input.as_ptr().cast(), 0, input.len());
                r.intermediate_size = 64; // Must pass the actual inflated length, not this capacity.
                assert_eq!(execute(&r), Ok(()));
                assert_eq!(output, [kind; 16]);
            }
        }
        let failed = [0xffu8, 3, 2];
        let mut output = [0xa5u8; 16];
        let r = request(MEMORY_SOURCE | 4 << 1, output.as_mut_ptr().cast(), output.len(),
            failed.as_ptr().cast(), 0, failed.len());
        assert_eq!(execute(&r), Err(INVALID_DATA));
        assert_eq!(output, [0xa5; 16]);
        // The page-list pointer is intentionally invalid: a failed callback
        // must not inspect the page destination at all.
        let r = request(MEMORY_SOURCE | PAGE_DESTINATION | 4 << 1,
            std::ptr::dangling_mut::<u8>().cast(), 16, failed.as_ptr().cast(), 0, failed.len());
        assert_eq!(execute(&r), Err(INVALID_DATA));

        let mut page = [0usize; 1];
        let mut count = 1;
        assert_eq!(crate::modules::xmem::XMemAllocatePhysicalPages(0, &mut count, page.as_mut_ptr()), 1);
        crate::modules::xmem::page_window(&page, 0, 16).unwrap().bytes().fill(0xa5);
        let r = request(MEMORY_SOURCE | PAGE_DESTINATION | 4 << 1,
            page.as_mut_ptr().cast(), 16, failed.as_ptr().cast(), 0, failed.len());
        assert_eq!(execute(&r), Err(INVALID_DATA));
        assert_eq!(crate::modules::xmem::page_window(&page, 0, 16).unwrap().bytes(), &[0xa5; 16]);
        let r = request(MEMORY_SOURCE | PAGE_DESTINATION | 4 << 1,
            page.as_mut_ptr().cast(), 16, plain.as_ptr().cast(), 0, plain.len());
        assert_eq!(execute(&r), Ok(()));
        assert_eq!(crate::modules::xmem::page_window(&page, 0, 16).unwrap().bytes(), &[4; 16]);

        let before = calls.lock().unwrap().len();
        for kind in [2, 8, 9, 10, 11, 12, 13, 14, 15] {
            let r = request(MEMORY_SOURCE | kind << 1,
                std::ptr::dangling_mut::<u8>().cast(), 16,
                std::ptr::dangling::<u8>().cast(), 0, 16);
            assert_eq!(execute(&r), Err(INVALID_DATA));
        }
        let mut raw = [0; 5];
        let r = request(MEMORY_SOURCE, raw.as_mut_ptr().cast(), raw.len(), plain.as_ptr().cast(), 0, plain.len());
        assert_eq!(execute(&r), Ok(()));
        assert_eq!(raw, plain);
        let packed = compress_zlib(&plain);
        let mut inflated = [0u8; 5];
        let r = request(MEMORY_SOURCE | ZLIB, inflated.as_mut_ptr().cast(), inflated.len(),
            packed.as_ptr().cast(), 0, packed.len());
        assert_eq!(execute(&r), Ok(()));
        assert_eq!(inflated, plain);
        let (queue, array) = (new_queue(1), status_array(2));
        let mut rejected = [0xa5u8; 16];
        let mut copied = [0u8; 5];
        enqueue(queue, &request(MEMORY_SOURCE | 4 << 1, rejected.as_mut_ptr().cast(), rejected.len(),
            failed.as_ptr().cast(), 0, failed.len()));
        enqueue_status(queue, array, 0);
        enqueue(queue, &request(MEMORY_SOURCE, copied.as_mut_ptr().cast(), copied.len(),
            plain.as_ptr().cast(), 0, plain.len()));
        enqueue_status(queue, array, 1);
        void(queue, 0x30);
        assert_eq!(wait(array, 0), INVALID_DATA);
        assert_eq!(wait(array, 1), S_OK);
        assert_eq!(rejected, [0xa5; 16]);
        assert_eq!(copied, plain);
        void(queue, 0x40);
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1);
        for (i, (kind, input, size)) in calls[..12].iter().enumerate() {
            assert_eq!(*kind, [1, 3, 4, 5, 6, 7][i / 2]);
            assert_eq!(input, &plain);
            assert_eq!(*size, 16);
        }
    }

    #[test]
    fn a_closed_queue_completes_nothing() {
        let (_dir, file) = file_with(&pattern(64));
        let (queue, array) = (new_queue(0), status_array(1));
        let mut out = [0u8; 16];
        enqueue(queue, &request(0, out.as_mut_ptr().cast(), 16, file, 0, 16));
        enqueue_status(queue, array, 0);
        void(queue, 0x40);
        void(queue, 0x30);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(result(array, 0), E_PENDING);
        assert_eq!(out, [0; 16]);
    }

    #[test]
    fn physical_page_destinations() {
        use crate::modules::xmem;
        let mut pages = [0usize; 2];
        let mut n = 2;
        assert_eq!(
            xmem::XMemAllocatePhysicalPages(0, &mut n, pages.as_mut_ptr()),
            1
        );
        // Where the title would see them: a reservation of 64 KiB pages.
        let mapped = xmem::XMemVirtualAlloc(
            std::ptr::null_mut(),
            2 * PAGE,
            0x2000 | 0x2040_0000, // reserve, 64 KiB pages
            0,
            0x04,
        );
        assert!(!mapped.is_null());
        assert_eq!(
            xmem::XMemMapPhysicalPages(mapped, 2, pages.as_ptr()),
            mapped
        );

        let plain = pattern(100);
        let (queue, array) = (new_queue(1), status_array(1));
        let mut r = request(
            PAGE_DESTINATION | MEMORY_SOURCE,
            pages.as_mut_ptr().cast(),
            plain.len(),
            plain.as_ptr().cast(),
            0,
            plain.len(),
        );
        r.page_offset = (PAGE - 40) as u64; // across the page boundary
        enqueue(queue, &r);
        enqueue_status(queue, array, 0);
        void(queue, 0x30);
        assert_eq!(wait(array, 0), S_OK);
        // SAFETY: both pages are mapped read-write.
        let seen = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>().add(PAGE - 40), 100) };
        assert_eq!(seen, plain);
    }
    #[test]
    fn zlib_into_pages_in_place_and_across_allocations() {
        use crate::modules::xmem;
        let allocate = |n: usize| {
            let (mut pages, mut given) = (vec![0usize; n], n);
            assert_eq!(
                xmem::XMemAllocatePhysicalPages(0, &mut given, pages.as_mut_ptr()),
                1
            );
            pages
        };
        let (a, b) = (allocate(3), allocate(1));
        let plain = pattern(2 * PAGE + 100);
        let packed = compress_zlib(&plain);
        // One allocation's pages in order (one window), then pages of two
        // (through a buffer), both from 50 bytes into the first.
        let mut destinations = [a.clone(), vec![a[0], a[1], b[0]]];
        let (queue, array) = (new_queue(1), status_array(1));
        for pages in &mut destinations {
            let mut r = request(
                ZLIB | PAGE_DESTINATION | MEMORY_SOURCE,
                pages.as_mut_ptr().cast(),
                plain.len(),
                packed.as_ptr().cast(),
                0,
                packed.len(),
            );
            r.page_offset = 50;
            enqueue(queue, &r);
        }
        enqueue_status(queue, array, 0);
        void(queue, 0x30);
        assert_eq!(wait(array, 0), S_OK);
        for pages in &destinations {
            let mapped = xmem::XMemVirtualAlloc(
                std::ptr::null_mut(),
                3 * PAGE,
                0x2000 | 0x2040_0000, // reserve, 64 KiB pages
                0,
                0x04,
            );
            assert!(!mapped.is_null());
            assert_eq!(
                xmem::XMemMapPhysicalPages(mapped, 3, pages.as_ptr()),
                mapped
            );
            // SAFETY: all three pages are mapped read-write.
            let seen = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>(), 3 * PAGE) };
            assert!(seen[..50].iter().all(|&b| b == 0));
            assert_eq!(seen[50..50 + plain.len()], plain);
            assert_eq!(
                xmem::XMemMapPhysicalPages(mapped, 3, std::ptr::null()),
                mapped
            );
        }
        assert_eq!(xmem::XMemFreePhysicalPages(3, a.as_ptr()), 1);
        assert_eq!(xmem::XMemFreePhysicalPages(1, b.as_ptr()), 1);
    }

    #[test]
    fn zlib_inflate_handles_short_exact_empty_and_bad_streams() {
        let plain = pattern(65_537);
        let packed = compress_zlib(&plain);

        // Exact fit.
        let mut exact = vec![0u8; plain.len()];
        assert_eq!(inflate(&packed, &mut exact), Ok(plain.len()));
        assert_eq!(exact, plain);

        // Short stream into a larger buffer passes and returns bytes written;
        // guard bytes outside the slice passed to `inflate` stay untouched.
        let mut larger = vec![0xAA; plain.len() + 64];
        assert_eq!(
            inflate(&packed, &mut larger[..plain.len() + 32]),
            Ok(plain.len())
        );
        assert_eq!(&larger[..plain.len()], &plain[..]);
        assert!(larger[plain.len() + 32..].iter().all(|&b| b == 0xAA));

        // Empty valid stream passes for empty or non-empty destinations.
        let empty = compress_zlib(&[]);
        assert_eq!(inflate(&empty, &mut []), Ok(0));
        let mut scratch = [0x55u8; 4];
        assert_eq!(inflate(&empty, &mut scratch), Ok(0));

        // Oversized stream (destination too small, including empty) fails.
        let mut small = vec![0u8; plain.len() - 1];
        assert_eq!(inflate(&packed, &mut small), Err(INVALID_DATA));
        assert_eq!(inflate(&packed, &mut []), Err(INVALID_DATA));

        // Truncated stream (missing trailer or payload bytes) fails.
        let mut out = vec![0u8; plain.len()];
        assert_eq!(
            inflate(&packed[..packed.len() - 1], &mut out),
            Err(INVALID_DATA)
        );
        assert_eq!(
            inflate(&packed[..packed.len() / 2], &mut out),
            Err(INVALID_DATA)
        );
        assert_eq!(inflate(&[], &mut out), Err(INVALID_DATA));

        // Corrupt Adler-32 trailer fails.
        let mut bad_adler = packed.clone();
        *bad_adler.last_mut().unwrap() ^= 1;
        assert_eq!(inflate(&bad_adler, &mut out), Err(INVALID_DATA));

        // Corrupt header/payload fails, and subsequent valid inflate on the
        // same thread still succeeds (verifies thread-local state reset).
        let mut bad_body = packed.clone();
        bad_body[2] ^= 0xFF;
        assert_eq!(inflate(&bad_body, &mut out), Err(INVALID_DATA));
        assert_eq!(inflate(&packed, &mut out), Ok(plain.len()));
        assert_eq!(out, plain);
    }
}
