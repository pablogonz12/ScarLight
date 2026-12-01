//! Explicit BCPack provider selection. A digest establishes identity, not origin.
use std::io::Read;
use std::path::PathBuf;

use anyhow::{Result, bail, ensure};
use victory_formats::bcpack::{TABLES_SIZE, Tables};

pub(crate) struct Options {
    pub path: Option<PathBuf>,
    pub digest: Option<String>,
    pub required: bool,
    pub dll_path: Option<PathBuf>,
    pub dll_digest: Option<String>,
    pub provider_required: bool,
}

pub(super) struct Selection {
    pub tables: Option<Tables>,
    #[cfg(windows)]
    pub dll: Option<super::bcpack_dll::VerifiedDll>,
}

/// Continue to startup only after selection and validation have succeeded.
pub(super) fn then<T>(
    options: Options,
    next: impl FnOnce(Selection) -> Result<T>,
) -> Result<T> {
    let dll_selected = options.dll_path.is_some() || options.dll_digest.is_some();
    ensure!(!dll_selected || (options.path.is_none() && options.digest.is_none() && !options.required),
        "BCPack table and DLL selections are mutually exclusive");
    ensure!(!options.provider_required || dll_selected || options.path.is_some() || options.digest.is_some(),
        "an explicit BCPack provider is required");
    #[cfg(windows)]
    let dll = match (options.dll_path.as_deref(), options.dll_digest.as_deref()) {
        (None, None) => None,
        (Some(path), Some(digest)) => Some(super::bcpack_dll::VerifiedDll::open(path, digest)?),
        _ => bail!("BCPack DLL requires both an absolute path and expected BLAKE3 digest"),
    };
    #[cfg(not(windows))]
    ensure!(!dll_selected, "BCPack DLL provider is only supported on Windows");
    let tables = load(options)?;
    next(Selection { tables, #[cfg(windows)] dll })
}

fn load(options: Options) -> Result<Option<Tables>> {
    let (path, digest) = match (options.path, options.digest) {
        (None, None) if !options.required => return Ok(None),
        (Some(path), Some(digest)) => (path, digest),
        _ => bail!("BCPack tables require both an absolute path and expected BLAKE3 digest"),
    };
    ensure!(path.is_absolute(), "BCPack table path must be absolute");
    // Do not accept UNC or device-namespace paths. A drive letter can still
    // be mapped remotely; the operator is responsible for choosing a local file.
    #[cfg(windows)]
    ensure!(
        matches!(path.components().next(), Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_))),
        "BCPack table path must be a local drive path"
    );
    let expected = blake3::Hash::from_hex(&digest)
        .map_err(|_| anyhow::anyhow!("invalid BCPack BLAKE3 digest"))?;
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    // Inspect the final component itself, not a symbolic link or reparse point.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        open.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = open.open(path)
        .map_err(|_| anyhow::anyhow!("cannot open BCPack tables"))?;
    let metadata = file.metadata()
        .map_err(|_| anyhow::anyhow!("cannot stat BCPack tables"))?;
    ensure!(metadata.is_file() && !metadata.file_type().is_symlink(), "BCPack tables must be a regular file");
    ensure!(metadata.len() == TABLES_SIZE as u64, "BCPack tables have the wrong size");
    let mut bytes = Vec::with_capacity(TABLES_SIZE + 1);
    file.take((TABLES_SIZE + 1) as u64).read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("cannot read BCPack tables"))?;
    ensure!(bytes.len() == TABLES_SIZE, "BCPack tables have the wrong size");
    ensure!(blake3::hash(&bytes) == expected, "BCPack table digest mismatch");
    let tables = Tables::parse(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid BCPack tables"))?;
    Ok(Some(tables))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn generated() -> Vec<u8> {
        let mut bytes = Vec::new();
        for m in 0..128 {
            let g = m / 16;
            for b in 0..9 {
                let f: u16 = if b < g + 2 { 1 << (15 - g) } else { 0 };
                bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        bytes.resize(TABLES_SIZE, 0);
        bytes
    }

    fn options(path: Option<PathBuf>, digest: Option<String>, required: bool) -> Options {
        Options { path, digest, required, dll_path: None, dll_digest: None, provider_required: false }
    }

    #[test]
    fn absent_and_partial_selection_is_fail_closed_when_required() {
        assert!(load(options(None, None, false)).unwrap().is_none());
        assert!(load(options(None, None, true)).is_err());
        assert!(load(options(Some("relative".into()), None, false)).is_err());
        assert!(load(options(None, Some("x".into()), false)).is_err());
        assert!(load(options(Some("relative".into()), Some("x".into()), false)).is_err());
    }

    #[test]
    fn absent_optional_provider_reaches_startup_without_decoder() {
        let called = Cell::new(false);
        then(options(None, None, false), |selection| {
            assert!(selection.tables.is_none());
            #[cfg(windows)]
            assert!(selection.dll.is_none());
            called.set(true);
            Ok(())
        }).unwrap();
        assert!(called.get());
    }

    #[test]
    fn provider_selection_fails_before_startup() {
        let called = Cell::new(false);
        let reject = |opts| {
            assert!(then(opts, |_| { called.set(true); Ok(()) }).is_err());
            assert!(!called.get());
        };
        let mut missing = options(None, None, false);
        missing.provider_required = true;
        reject(missing);
        let mut mixed = options(Some("table".into()), Some("hash".into()), false);
        mixed.dll_path = Some("dll".into());
        reject(mixed);
        let mut legacy_required = options(None, None, true);
        legacy_required.dll_path = Some("dll".into());
        legacy_required.dll_digest = Some("hash".into());
        reject(legacy_required);
        let mut partial = options(None, None, false);
        partial.dll_path = Some("dll".into());
        reject(partial);
    }

    #[test]
    fn generated_file_is_verified_and_invalid_input_never_reaches_startup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("generated");
        let bytes = generated();
        std::fs::write(&path, &bytes).unwrap();
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let called = Cell::new(false);
        then(options(Some(path.clone()), Some(hash.clone()), true), |selection| {
            assert!(selection.tables.is_some());
            called.set(true);
            Ok(())
        }).unwrap();
        assert!(called.replace(false));
        let reject = |opts| {
            assert!(then(opts, |_| { called.set(true); Ok(()) }).is_err());
            assert!(!called.get());
        };
        reject(options(None, None, true));
        reject(options(Some(path.clone()), Some("bad".into()), true));
        reject(options(Some(path.clone()), Some(blake3::hash(b"wrong").to_hex().to_string()), true));
        reject(options(Some(dir.path().to_path_buf()), Some(hash.clone()), true));
        reject(options(Some(dir.path().join("missing")), Some(hash.clone()), true));
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        reject(options(Some(path.clone()), Some(hash.clone()), true));
        let mut long = bytes.clone();
        long.push(0);
        std::fs::write(&path, &long).unwrap();
        reject(options(Some(path.clone()), Some(hash), true));
        let invalid = vec![0; TABLES_SIZE];
        std::fs::write(&path, &invalid).unwrap();
        reject(options(Some(path), Some(blake3::hash(&invalid).to_hex().to_string()), true));
    }
}
