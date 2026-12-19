//! Native helper loading for CRC64, JSON indexing and CUDA compression.
//! Each caller owns its search policy, ABI and registration checks.

use std::{
    ffi::{CStr, c_void},
    path::Path,
    ptr::NonNull,
};

/// One loader reference. The caller must keep it alongside any function
/// pointers for as long as they can be invoked, including during reset.
pub(crate) struct Library(NonNull<c_void>);

// SAFETY: These are opaque handles owned by the OS loader. Its lookup and
// close operations can run on any thread. A lookup borrows the handle and
// only the unique owner can close it. Calls into the plugin have their own ABI.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    pub(crate) fn open(path: &Path) -> Option<Self> {
        if path.as_os_str().is_empty() {
            return None;
        }
        NonNull::new(platform::open(path)).map(Self)
    }

    pub(crate) fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: The handle is live and the symbol name is NUL-terminated.
        let address = unsafe { platform::symbol(self.0.as_ptr(), name.as_ptr().cast()) };
        (!address.is_null()).then_some(address)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: This handle was acquired once by open and is never copied.
        unsafe { platform::close(self.0.as_ptr()) };
    }
}

#[cfg(unix)]
mod platform {
    use std::{
        ffi::{CString, c_char, c_int, c_void},
        os::unix::ffi::OsStrExt,
        path::Path,
        ptr,
    };

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        #[link_name = "dlsym"]
        pub(super) fn symbol(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        #[link_name = "dlclose"]
        pub(super) fn close(handle: *mut c_void) -> c_int;
    }

    pub(super) fn open(path: &Path) -> *mut c_void {
        const RTLD_LAZY: c_int = 1;
        let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
            return ptr::null_mut();
        };
        // SAFETY: The helper path is NUL-terminated and live for the call.
        unsafe { dlopen(name.as_ptr(), RTLD_LAZY) }
    }
}

#[cfg(windows)]
mod platform {
    use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, path::Path, ptr, sync::OnceLock};

    unsafe extern "system" {
        fn SetDefaultDllDirectories(flags: u32) -> i32;
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        #[link_name = "GetProcAddress"]
        pub(super) fn symbol(handle: *mut c_void, name: *const u8) -> *mut c_void;
        #[link_name = "FreeLibrary"]
        pub(super) fn close(handle: *mut c_void) -> i32;
    }

    pub(super) fn open(path: &Path) -> *mut c_void {
        const DLL_LOAD_DIR: u32 = 0x0100;
        const SYSTEM32: u32 = 0x0800;
        const DEFAULT_DIRS: u32 = 0x1000;
        static SECURE_SEARCH: OnceLock<bool> = OnceLock::new();
        if !*SECURE_SEARCH.get_or_init(|| {
            let ok = unsafe { SetDefaultDllDirectories(DEFAULT_DIRS | SYSTEM32) } != 0;
            if !ok {
                eprintln!(
                    "[norito] SetDefaultDllDirectories failed: {}",
                    io::Error::last_os_error()
                );
            }
            ok
        }) {
            return ptr::null_mut();
        }

        // Only CUDA Zstd uses the restricted system search by bare name.
        let flags = if path.is_absolute() {
            DLL_LOAD_DIR | SYSTEM32
        } else if path == Path::new("gpuzstd_cuda.dll") {
            DEFAULT_DIRS | SYSTEM32
        } else {
            return ptr::null_mut();
        };
        let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return ptr::null_mut();
        }
        name.push(0);
        // SAFETY: The wide string is terminated and the reserved handle is null.
        unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), flags) }
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use std::{
        ffi::{c_char, c_void},
        path::Path,
        ptr,
    };

    pub(super) fn open(_: &Path) -> *mut c_void {
        ptr::null_mut()
    }
    pub(super) unsafe fn symbol(_: *mut c_void, _: *const c_char) -> *mut c_void {
        ptr::null_mut()
    }
    pub(super) unsafe fn close(_: *mut c_void) {}
}

/// Keep name preference ahead of directory preference.
#[cfg(any(
    unix,
    test,
    feature = "metal-stage1",
    feature = "cuda-stage1",
    feature = "metal-crc64",
    feature = "cuda-crc64"
))]
pub(crate) fn paths_near_exe(names: &[&str], dirs: &[&str]) -> Vec<std::path::PathBuf> {
    if names.is_empty() {
        return Vec::new();
    }
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    let Some(parent) = exe.parent() else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for name in names {
        for dir in dirs {
            paths.push(parent.join(dir).join(name));
        }
    }
    paths
}

#[cfg(any(
    test,
    feature = "metal-stage1",
    feature = "cuda-stage1",
    feature = "metal-crc64",
    feature = "cuda-crc64"
))]
pub(crate) mod helpers {
    pub(crate) const DEFAULT_MIN_BYTES: usize = 192 * 1024;

    pub(crate) fn paths(names: &[&str]) -> Vec<std::path::PathBuf> {
        super::paths_near_exe(names, &["", "../lib"])
    }

    pub(crate) fn min_bytes(variable: &str) -> usize {
        #[cfg(any(test, debug_assertions))]
        {
            parse_min_bytes(std::env::var(variable).ok().as_deref())
        }
        #[cfg(not(any(test, debug_assertions)))]
        {
            let _ = variable;
            DEFAULT_MIN_BYTES
        }
    }

    #[cfg(any(test, debug_assertions))]
    fn parse_min_bytes(configured: Option<&str>) -> usize {
        configured
            .and_then(|s| s.trim().parse().ok())
            .filter(|&n| n > 0)
            .unwrap_or(DEFAULT_MIN_BYTES)
    }

    #[test]
    fn gpu_min_len_defaults_and_env_override() {
        assert_eq!(min_bytes(""), DEFAULT_MIN_BYTES);
        for value in [None, Some(""), Some("0"), Some("-1"), Some("bad")] {
            assert_eq!(parse_min_bytes(value), 192 * 1024);
        }
        assert_eq!(parse_min_bytes(Some(" 1024 ")), 1024);
        assert_eq!(parse_min_bytes(Some("65536")), 65_536);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_search_never_adds_bare_names() {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        assert_eq!(
            helpers::paths(&["a", "b"]),
            [
                dir.join("a"),
                dir.join("../lib/a"),
                dir.join("b"),
                dir.join("../lib/b")
            ]
        );
    }

    #[test]
    fn rejects_empty_and_nul_library_paths() {
        assert!(Library::open(Path::new("")).is_none());
        assert!(Library::open(Path::new("invalid\0plugin")).is_none());
    }
}
