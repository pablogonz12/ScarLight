//! Opt-in, bounded-by-frame CPU timeline.
use std::io::{self, Write};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;

struct Event {
    name: &'static str,
    frame: u64,
    tid: String,
    thread: String,
    start: u64,
    duration: u64,
}
type Buffer = Arc<Mutex<Vec<Event>>>;
static BUFFERS: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());
static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());
static FRAME: AtomicU64 = AtomicU64::new(1);
static START: OnceLock<Instant> = OnceLock::new();
static RANGE: OnceLock<Option<(u64, u64)>> = OnceLock::new();

thread_local! {
    static BUFFER: Buffer = {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        BUFFERS.lock().unwrap_or_else(|e| e.into_inner()).push(buffer.clone());
        buffer
    };
}

fn range() -> Option<(u64, u64)> {
    *RANGE.get_or_init(|| {
        let value = std::env::var("VICTORY_TRACE_FRAMES").ok()?;
        let (first, last) = value.split_once('-')?;
        let (first, last) = (first.parse().ok()?, last.parse().ok()?);
        (first <= last).then_some((first, last))
    })
}

pub(crate) struct Span {
    name: &'static str,
    frame: u64,
    start: Option<Instant>,
}

pub(crate) fn span(name: &'static str) -> Span {
    let frame = FRAME.load(Ordering::Relaxed);
    let enabled = range().is_some_and(|(first, last)| (first..=last).contains(&frame));
    if enabled {
        START.get_or_init(Instant::now);
    }
    Span {
        name,
        frame,
        start: enabled.then(Instant::now),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(start) = self.start else { return };
        let thread = std::thread::current();
        let event = Event {
            name: self.name,
            frame: self.frame,
            tid: format!("{:?}", thread.id()),
            thread: thread.name().unwrap_or("unnamed").to_owned(),
            start: start.duration_since(*START.get().unwrap()).as_micros() as u64,
            duration: start.elapsed().as_micros() as u64,
        };
        BUFFER.with(|buffer| buffer.lock().unwrap_or_else(|e| e.into_inner()).push(event));
    }
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn write_json(mut out: impl Write, events: &[Event]) -> io::Result<()> {
    write!(out, "{{\"traceEvents\":[")?;
    for (i, e) in events.iter().enumerate() {
        if i != 0 {
            write!(out, ",")?;
        }
        write!(
            out,
            "{{\"name\":{},\"ph\":\"X\",\"ts\":{},\"dur\":{},\"pid\":1,\"tid\":{},\"args\":{{\"frame\":{},\"thread\":{}}}}}",
            quote(e.name),
            e.start,
            e.duration,
            quote(&e.tid),
            e.frame,
            quote(&e.thread)
        )?;
    }
    write!(out, "]}}")
}

fn write_trace(dir: &std::path::Path, events: &[Event]) -> (std::path::PathBuf, io::Result<()>) {
    // The unnumbered name remains the first choice; never replace an earlier report.
    for n in 0..128 {
        let name = if n == 0 {
            "victory-frame-trace.json".to_owned()
        } else {
            format!("victory-frame-trace-{n}.json")
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return (path, write_json(file, events)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && n < 127 => continue,
            Err(error) => return (path, Err(error)),
        }
    }
    unreachable!("the final attempt always returns")
}

pub(crate) fn frame_end(frame: u64) {
    FRAME.store(frame.saturating_add(1), Ordering::Relaxed);
    let Some((first, last)) = range() else { return };
    if frame < first || frame > last {
        return;
    }
    let mut events = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    for buffer in BUFFERS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        events.append(&mut buffer.lock().unwrap_or_else(|e| e.into_inner()));
    }
    if frame == last {
        let dir = std::env::current_dir().unwrap_or_default();
        let (path, result) = write_trace(&dir, &events);
        match result {
            Ok(()) => tracing::info!(path = %path.display(), "frame trace written"),
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "frame trace could not be written")
            }
        }
    }
}

pub(crate) struct FrameEnd(pub u64);
impl Drop for FrameEnd {
    fn drop(&mut self) {
        frame_end(self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_report_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("victory-frame-trace.json");
        std::fs::write(&old, b"previous report").unwrap();
        let (path, result) = write_trace(dir.path(), &[]);
        result.unwrap();
        assert_ne!(path, old);
        assert_eq!(std::fs::read(old).unwrap(), b"previous report");
        assert_eq!(std::fs::read(path).unwrap(), b"{\"traceEvents\":[]}");
    }

    #[test]
    fn fresh_report_uses_default_name() {
        let dir = tempfile::tempdir().unwrap();
        let (path, result) = write_trace(dir.path(), &[]);
        result.unwrap();
        assert_eq!(path, dir.path().join("victory-frame-trace.json"));
        assert_eq!(std::fs::read(path).unwrap(), b"{\"traceEvents\":[]}");
    }

    #[test]
    fn collisions_are_skipped_without_touching_existing_reports() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["victory-frame-trace.json", "victory-frame-trace-1.json"] {
            std::fs::write(dir.path().join(name), b"previous").unwrap();
        }
        let (path, result) = write_trace(dir.path(), &[]);
        result.unwrap();
        assert_eq!(path, dir.path().join("victory-frame-trace-2.json"));
        for name in ["victory-frame-trace.json", "victory-frame-trace-1.json"] {
            assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), b"previous");
        }
    }

    #[test]
    fn concurrent_reports_get_distinct_files() {
        let dir = tempfile::tempdir().unwrap();
        let barrier = std::sync::Barrier::new(8);
        let paths = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        let (path, result) = write_trace(dir.path(), &[]);
                        result.unwrap();
                        path
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|job| job.join().unwrap())
                .collect::<std::collections::HashSet<_>>()
        });
        assert_eq!(paths.len(), 8);
        for path in paths {
            assert_eq!(std::fs::read(path).unwrap(), b"{\"traceEvents\":[]}");
        }
    }

    #[test]
    fn exhausted_names_return_collision_error() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..128 {
            let name = if n == 0 {
                "victory-frame-trace.json".to_owned()
            } else {
                format!("victory-frame-trace-{n}.json")
            };
            std::fs::write(dir.path().join(name), b"previous").unwrap();
        }
        let (path, result) = write_trace(dir.path(), &[]);
        assert_eq!(path, dir.path().join("victory-frame-trace-127.json"));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(path).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 128);
    }

    #[test]
    fn other_io_errors_are_returned() {
        let dir = tempfile::tempdir().unwrap();
        let (path, result) = write_trace(&dir.path().join("missing"), &[]);
        assert_eq!(path.file_name().unwrap(), "victory-frame-trace.json");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn json_escapes_and_writes_event() {
        let events = [Event {
            name: "a\"b",
            frame: 3,
            tid: "ThreadId(1)".into(),
            thread: "test\nthread".into(),
            start: 12,
            duration: 5,
        }];
        let mut output = Vec::new();
        write_json(&mut output, &events).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("\"name\":\"a\\\"b\""));
        assert!(output.contains("\"frame\":3"));
        assert!(output.contains("\"thread\":\"test\\u000athread\""));
    }
}
