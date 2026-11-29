//! Explicitly selected host decoder. A digest identifies bytes, not their origin.
//! The caller is responsible for using a trusted, ABI-compatible implementation.
use std::{ffi::c_void, fs::File, io::Read, os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle}, path::{Component, Path, Prefix}, sync::Mutex};
use anyhow::{Result, bail, ensure};
use victory_hle::modules::dstorage::{BcpackDecoder, BcpackDecodeError};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFinalPathNameByHandleW(file: *mut c_void, path: *mut u16, len: u32, flags: u32) -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

// Independent declaration of the observed Win64 C ABI. HRESULT success is >= 0.
type Decompress = unsafe extern "C" fn(usize, *mut c_void, usize, *const c_void, usize) -> i32;

pub(super) struct VerifiedDll {
    // Deny write/delete sharing until the module is no longer in use.
    file: File,
    path: Vec<u16>,
}

impl VerifiedDll {
    pub fn open(path: &Path, digest: &str) -> Result<Self> {
        ensure!(path.is_absolute() && matches!(path.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))),
            "BCPack DLL must use an absolute drive path");
        let expected = blake3::Hash::from_hex(digest).map_err(|_| anyhow::anyhow!("invalid BCPack DLL BLAKE3 digest"))?;
        let mut opts = std::fs::OpenOptions::new();
        // FILE_SHARE_READ only; OPEN_REPARSE_POINT rejects a final symlink.
        opts.read(true).share_mode(1).custom_flags(0x0020_0000);
        let mut file = opts.open(path).map_err(|_| anyhow::anyhow!("cannot open BCPack DLL"))?;
        let meta = file.metadata()?;
        ensure!(meta.is_file() && meta.file_attributes() & 0x400 == 0, "BCPack DLL must be a regular file, not a reparse point");
        const MAX_DLL: u64 = 128 * 1024 * 1024;
        ensure!(meta.len() > 0 && meta.len() <= MAX_DLL, "BCPack DLL size outside allowed range");
        let mut hasher = blake3::Hasher::new();
        let count = std::io::copy(&mut file.by_ref().take(MAX_DLL + 1), &mut hasher)?;
        ensure!(count == meta.len() && hasher.finalize() == expected, "BCPack DLL digest mismatch");
        // Resolve through the held handle, not a second path lookup. Restrict the
        // final volume to a fixed local drive; reject UNC and device namespaces.
        let mut final_path = vec![0u16; 32768];
        let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle().cast(), final_path.as_mut_ptr(), final_path.len() as u32, 0) } as usize;
        ensure!(n > 0 && n < final_path.len(), "cannot resolve BCPack DLL path");
        final_path.truncate(n);
        let p = &final_path;
        ensure!(p.len() >= 7 && p[0..4] == [92, 92, 63, 92] && ((65..=90).contains(&p[4]) || (97..=122).contains(&p[4])) && p[5..7] == [58, 92], "BCPack DLL must resolve to a local drive path");
        ensure!(!p[7..].contains(&58), "BCPack DLL must not be an alternate data stream");
        let root = [p[4], 58, 92, 0];
        ensure!(unsafe { GetDriveTypeW(root.as_ptr()) } == 3, "BCPack DLL must reside on a fixed local drive");
        final_path.push(0);
        Ok(Self { file, path: final_path })
    }

    pub fn load(self) -> Result<DllDecoder> {
        // Search dependencies only in System32, never alongside the DLL or cwd.
        let module = unsafe { LoadLibraryExW(self.path.as_ptr(), std::ptr::null_mut(), 0x0000_0800) };
        if module.is_null() { bail!("cannot load selected BCPack DLL"); }
        let symbol = unsafe { GetProcAddress(module, c"BCPackDecompress".as_ptr().cast()) };
        if symbol.is_null() {
            unsafe { FreeLibrary(module); }
            bail!("selected BCPack DLL does not export BCPackDecompress");
        }
        let function: Decompress = unsafe { std::mem::transmute(symbol) };
        Ok(DllDecoder { _file: self.file, state: Mutex::new(Module { module, function }) })
    }
}

struct Module {
    module: *mut c_void,
    function: Decompress,
}
// All access to the module and its function is serialized by the enclosing mutex.
unsafe impl Send for Module {}
impl Drop for Module {
    fn drop(&mut self) { unsafe { FreeLibrary(self.module); } }
}
pub(super) struct DllDecoder {
    state: Mutex<Module>,
    _file: File,
}
impl BcpackDecoder for DllDecoder {
    fn decode(&self, kind: u8, input: &[u8], output: &mut [u8]) -> std::result::Result<(), BcpackDecodeError> {
        if !matches!(kind, 1 | 3..=7) { return Err(BcpackDecodeError); }
        let module = self.state.lock().map_err(|_| BcpackDecodeError)?;
        let hr = unsafe { (module.function)(kind as usize, output.as_mut_ptr().cast(), output.len(), input.as_ptr().cast(), input.len()) };
        if hr < 0 { Err(BcpackDecodeError) } else { Ok(()) }
    }
}
