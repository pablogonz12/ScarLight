use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::Converter;

/// Identifies one conversion result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(blake3::Hash);

impl CacheKey {
    pub fn new(converter: &dyn Converter, input: &[u8]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(converter.id().as_bytes());
        h.update(&[0]);
        h.update(&converter.version().to_le_bytes());
        h.update(input);
        CacheKey(h.finalize())
    }

    pub fn to_hex(&self) -> String {
        self.0.to_hex().to_string()
    }
}

/// Content-addressed store under the user's cache directory.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
    active_misses: Arc<Mutex<HashMap<CacheKey, Arc<Mutex<()>>>>>,
}

/// A caller keeps the per-key lock alive until publication or failure.
struct CacheMiss<'a> {
    cache: &'a Cache,
    key: CacheKey,
    turn: Option<Arc<Mutex<()>>>,
}

impl Drop for CacheMiss<'_> {
    fn drop(&mut self) {
        let mut active = self
            .cache
            .active_misses
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Drop this ticket while holding the registry lock, so the final
        // caller observes the map as the only remaining owner.
        drop(self.turn.take());
        if active.get(&self.key).is_some_and(|gate| Arc::strong_count(gate) == 1) {
            active.remove(&self.key);
        }
    }
}

impl Cache {
    /// Opens (creating) a cache at `root`. Refuses locations inside the repo.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        victory_core::ensure_outside_repo(&root)?;
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(Cache {
            root,
            active_misses: Arc::default(),
        })
    }

    pub fn path_for(&self, key: &CacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    fn begin_miss(&self, key: CacheKey) -> CacheMiss<'_> {
        let mut active = self.active_misses.lock().unwrap_or_else(|e| e.into_inner());
        let turn = Arc::clone(active.entry(key).or_default());
        CacheMiss {
            cache: self,
            key,
            turn: Some(turn),
        }
    }

    /// Returns the cached output for `input`, converting it first if needed.
    pub fn get_or_convert(&self, converter: &dyn Converter, input: &[u8]) -> Result<PathBuf> {
        let key = CacheKey::new(converter, input);
        let path = self.path_for(&key);
        if path.is_file() {
            tracing::trace!(converter = converter.id(), key = %key.to_hex(), "cache hit");
            return Ok(path);
        }
        let miss = self.begin_miss(key);
        let _turn = miss.turn.as_ref().unwrap().lock().unwrap_or_else(|e| e.into_inner());
        if path.is_file() {
            return Ok(path);
        }
        let output = converter
            .convert(input)
            .with_context(|| format!("converter {} v{}", converter.id(), converter.version()))?;
        let dir = path.parent().expect("hashed path has a parent");
        std::fs::create_dir_all(dir)?;
        // Write-then-rename so readers never see partial output.
        let tmp = tempfile_in(dir);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let written = file.write_all(&output);
        drop(file);
        let published = written.and_then(|()| std::fs::rename(&tmp, &path));
        if published.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        published?;
        Ok(path)
    }
}

fn tempfile_in(dir: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tmp-{}-{n}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Upper {
        version: u32,
        runs: AtomicUsize,
    }

    impl Converter for Upper {
        fn id(&self) -> &'static str {
            "test.upper"
        }
        fn version(&self) -> u32 {
            self.version
        }
        fn convert(&self, input: &[u8]) -> Result<Vec<u8>> {
            self.runs.fetch_add(1, Ordering::Relaxed);
            Ok(input.to_ascii_uppercase())
        }
    }

    #[test]
    fn converts_once_then_hits() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::open(tmp.path().join("cache")).unwrap();
        let conv = Upper {
            version: 1,
            runs: AtomicUsize::new(0),
        };
        let a = cache.get_or_convert(&conv, b"abc").unwrap();
        let b = cache.get_or_convert(&conv, b"abc").unwrap();
        assert_eq!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"ABC");
        assert_eq!(conv.runs.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn cloned_caches_share_a_miss_without_blocking_other_keys() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        struct Controlled {
            conversions: AtomicUsize,
            entered: mpsc::Sender<()>,
            finish: Mutex<mpsc::Receiver<()>>,
        }

        impl Converter for Controlled {
            fn id(&self) -> &'static str {
                "test.controlled"
            }
            fn version(&self) -> u32 {
                1
            }
            fn convert(&self, input: &[u8]) -> Result<Vec<u8>> {
                if input == b"same" && self.conversions.fetch_add(1, Ordering::Relaxed) == 0 {
                    self.entered.send(())?;
                    self.finish
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))?;
                }
                Ok(input.to_ascii_uppercase())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path().join("cache")).unwrap();
        let clone = cache.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let converter = Controlled {
            conversions: AtomicUsize::new(0),
            entered: entered_tx,
            finish: Mutex::new(finish_rx),
        };
        let key = CacheKey::new(&converter, b"same");
        std::thread::scope(|scope| {
            let first = scope.spawn(|| cache.get_or_convert(&converter, b"same"));
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let second = scope.spawn(|| clone.get_or_convert(&converter, b"same"));
            let limit = Instant::now() + Duration::from_secs(5);
            let joined_gate = loop {
                if cache
                    .active_misses
                    .lock()
                    .unwrap()
                    .get(&key)
                    .is_some_and(|gate| Arc::strong_count(gate) == 3)
                {
                    break true;
                }
                if Instant::now() >= limit {
                    break false;
                }
                std::thread::yield_now();
            };
            let (other_tx, other_rx) = mpsc::channel();
            let cache_ref = &cache;
            let converter_ref = &converter;
            scope.spawn(move || {
                let result = cache_ref.get_or_convert(converter_ref, b"other");
                let _ = other_tx.send(result);
            });
            let other = other_rx.recv_timeout(Duration::from_secs(5));
            // Release the first converter before asserting, even on failure.
            let _ = finish_tx.send(());
            assert!(
                joined_gate,
                "the second request must join the same-key gate"
            );
            assert_eq!(std::fs::read(other.unwrap().unwrap()).unwrap(), b"OTHER");
            let first = first.join().unwrap().unwrap();
            assert_eq!(first, second.join().unwrap().unwrap());
            assert_eq!(std::fs::read(first).unwrap(), b"SAME");
        });
        assert_eq!(converter.conversions.load(Ordering::Relaxed), 1);
        assert!(cache.active_misses.lock().unwrap().is_empty());
    }

    #[test]
    fn miss_tickets_keep_gate_until_last_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::open(tmp.path().join("cache")).unwrap();
        let conv = Upper { version: 1, runs: AtomicUsize::new(0) };
        let key = CacheKey::new(&conv, b"same");
        let first = cache.begin_miss(key);
        let second = cache.begin_miss(key);
        assert!(Arc::ptr_eq(first.turn.as_ref().unwrap(), second.turn.as_ref().unwrap()));
        drop(first);
        {
            let active = cache.active_misses.lock().unwrap();
            assert_eq!(Arc::strong_count(active.get(&key).unwrap()), 2);
        }
        drop(second);
        assert!(cache.active_misses.lock().unwrap().is_empty());
    }

    #[test]
    fn concurrent_ticket_drops_remove_gate() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::open(tmp.path().join("cache")).unwrap();
        let conv = Upper { version: 1, runs: AtomicUsize::new(0) };
        let key = CacheKey::new(&conv, b"same");
        for _ in 0..1000 {
            let first = cache.begin_miss(key);
            let second = cache.begin_miss(key);
            let barrier = std::sync::Barrier::new(3);
            std::thread::scope(|scope| {
                scope.spawn(|| { barrier.wait(); drop(first); });
                scope.spawn(|| { barrier.wait(); drop(second); });
                barrier.wait();
            });
            assert!(cache.active_misses.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn failed_publication_removes_the_staging_file() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::open(tmp.path().join("cache")).unwrap();
        let conv = Upper {
            version: 1,
            runs: AtomicUsize::new(0),
        };
        let path = cache.path_for(&CacheKey::new(&conv, b"abc"));
        std::fs::create_dir_all(&path).unwrap();

        assert!(cache.get_or_convert(&conv, b"abc").is_err());
        assert!(path.is_dir());
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
        assert!(cache.active_misses.lock().unwrap().is_empty());
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(cache.get_or_convert(&conv, b"abc").unwrap(), path);
        assert_eq!(std::fs::read(path).unwrap(), b"ABC");
        assert_eq!(conv.runs.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn version_bump_invalidates() {
        let v1 = Upper {
            version: 1,
            runs: AtomicUsize::new(0),
        };
        let v2 = Upper {
            version: 2,
            runs: AtomicUsize::new(0),
        };
        assert_ne!(CacheKey::new(&v1, b"x"), CacheKey::new(&v2, b"x"));
    }

    #[test]
    fn refuses_cache_inside_repo() {
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("cache");
        assert!(Cache::open(inside).is_err());
    }
}
