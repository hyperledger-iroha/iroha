//! CUDA Zstd is distributed separately. Its search includes the parent
//! of Cargo's examples directory and the OS loader's restricted search.
use std::ffi::c_void;

use super::{Backend, CompressFn, DecompressFn};
use crate::accelerator::Library;

#[cfg(unix)]
fn candidates() -> Vec<std::path::PathBuf> {
    const NAMES: &[&str] = &[
        #[cfg(target_os = "macos")]
        "libgpuzstd_cuda.dylib",
        "libgpuzstd_cuda.so",
    ];
    let mut paths = crate::accelerator::paths_near_exe(NAMES, &["", "..", "../lib", "../../lib"]);
    paths.extend(NAMES.iter().map(std::path::PathBuf::from));
    paths
}

pub(super) fn load() -> Option<Backend> {
    #[cfg(unix)]
    let library = candidates().iter().find_map(|path| Library::open(path))?;
    #[cfg(windows)]
    let library = Library::open(std::path::Path::new("gpuzstd_cuda.dll"))?;

    let compress = library.symbol(c"gpu_zstd_compress")?;
    let decompress = library.symbol(c"gpu_zstd_decompress")?;
    // SAFETY: The exports use the workspace gpuzstd_cuda C ABI. Keep the
    // library alive for both the parity checks and all subsequent calls.
    let mut backend = unsafe {
        Backend::new(
            std::mem::transmute::<*mut c_void, CompressFn>(compress),
            std::mem::transmute::<*mut c_void, DecompressFn>(decompress),
        )
    };
    backend._library = Some(library);
    backend.verified("CUDA")
}

#[cfg(all(test, unix))]
#[test]
fn search_starts_with_executable_and_parent_and_ends_with_cuda_names() {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    let paths = candidates();
    let name = paths[0].file_name().unwrap();
    assert_eq!(paths[0], dir.join(name));
    assert_eq!(paths[1], dir.join("..").join(name));
    assert!(paths.iter().all(|path| {
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("libgpuzstd_cuda.")
    }));
    assert_eq!(
        paths.last().unwrap(),
        std::path::Path::new("libgpuzstd_cuda.so")
    );
}
