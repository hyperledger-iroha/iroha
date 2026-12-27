//! Verification, per-backend library ownership and reset for GPU indexing.

use std::{
    cell::OnceCell,
    ffi::c_void,
    sync::{LazyLock, Mutex},
};

use super::{
    Stage1HelperFn, StructIndex, stage1_helper_self_test, try_build_struct_index_with_helper,
};
use crate::accelerator::{Library, helpers};

#[cfg(feature = "metal-stage1")]
pub(super) static METAL: Backend = Backend::new(&[
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    "libjsonstage1_metal.dylib",
]);
#[cfg(feature = "cuda-stage1")]
pub(super) static CUDA: Backend = Backend::new(&[
    #[cfg(target_os = "macos")]
    "libjsonstage1_cuda.dylib",
    #[cfg(unix)]
    "libjsonstage1_cuda.so",
    #[cfg(windows)]
    "jsonstage1_cuda.dll",
]);

pub(super) static MIN_BYTES: LazyLock<usize> =
    LazyLock::new(|| helpers::min_bytes("NORITO_STAGE1_GPU_MIN_BYTES"));

struct Helper {
    _library: Library,
    build: Stage1HelperFn,
}

impl Helper {
    fn verify(library: Library) -> Option<Self> {
        let symbol = library.symbol(c"json_stage1_build_tape")?;
        // SAFETY: Both workspace plugins export this C signature.
        // The owning handle stays alive for every call through it.
        let build = unsafe { std::mem::transmute::<*mut c_void, Stage1HelperFn>(symbol) };
        stage1_helper_self_test(build).then_some(Self {
            _library: library,
            build,
        })
    }
}

pub(super) struct Backend {
    names: &'static [&'static str],
    cache: Mutex<OnceCell<Option<Helper>>>,
}

impl Backend {
    const fn new(names: &'static [&'static str]) -> Self {
        Self {
            names,
            cache: Mutex::new(OnceCell::new()),
        }
    }

    fn load(&self) -> Option<Helper> {
        let paths = helpers::paths(self.names);
        let mut libraries = paths.iter().filter_map(|path| Library::open(path));
        // Unix selects the first library that opens. Windows can
        // continue through the local DLL locations after rejection.
        #[cfg(unix)]
        {
            Helper::verify(libraries.next()?)
        }
        #[cfg(not(unix))]
        {
            libraries.find_map(Helper::verify)
        }
    }

    pub(super) fn build(&self, input: &str) -> Option<StructIndex> {
        // Serialize access to each helper and keep reset from unloading
        // its library while a call is in progress. Cache misses too.
        let guard = self.cache.lock().expect("Stage-1 helper cache");
        let helper = guard.get_or_init(|| self.load()).as_ref()?;
        try_build_struct_index_with_helper(input, helper.build)
    }

    pub(super) fn reset(&self) {
        self.cache.lock().expect("Stage-1 helper cache").take();
    }
}

#[test]
fn stage1_helper_misses_are_cached_until_reset() {
    let backend = Backend::new(&[]);
    assert!(backend.build("[]").is_none());
    assert!(matches!(backend.cache.lock().unwrap().get(), Some(None)));
    backend.reset();
    assert!(backend.cache.lock().unwrap().get().is_none());
    assert!(backend.build("[]").is_none());
}

#[cfg(all(
    test,
    feature = "metal-stage1",
    not(all(target_os = "macos", target_arch = "aarch64"))
))]
#[test]
fn unsupported_metal_target_has_no_library_to_reset() {
    METAL.reset();
    assert!(METAL.build(r#"{"values":[1,"a\\\"b",null]}"#).is_none());
    METAL.reset();
}

#[cfg(all(
    test,
    feature = "metal-stage1",
    target_os = "macos",
    target_arch = "aarch64"
))]
#[test]
fn metal_stage1_helper_matches_scalar_across_reset_when_available() {
    let entry = r#"{"values":[1,"a\\\"b",null],"nested":{"ok":true}}"#;
    let input = format!("[{}]", vec![entry; 8_192].join(","));
    let Some(first) = METAL.build(&input) else {
        eprintln!("Metal Stage-1 helper unavailable, skipping parity check");
        return;
    };
    let expected = super::build_struct_index_scalar(&input).offsets;
    assert_eq!(first.offsets, expected);
    super::reset_stage1_backends();
    let next = METAL.build(&input).expect("reload Metal Stage-1 helper");
    assert_eq!(next.offsets, expected);
}
