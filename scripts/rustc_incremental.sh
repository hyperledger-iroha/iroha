#!/bin/sh
# Cargo fingerprints the outer wrapper, even when its value is the empty
# string. Give it a stable executable while suppressing configured sccache.
# On macOS, starting /bin/sh clears Cargo's dyld search path. Restore the
# selected Rust toolchain's library directory for rust-objcopy. A workspace
# wrapper, when present, is the first argument and rustc is the second.
case "${1-}" in
    /*/bin/rustc) compiler=$1 ;;
    *) compiler=${2-} ;;
esac
case "$compiler" in
    /*/bin/rustc)
        if [ -z "${DYLD_FALLBACK_LIBRARY_PATH:-}" ] && [ -f "${compiler%/bin/rustc}/lib/libLLVM.dylib" ]; then
            export DYLD_FALLBACK_LIBRARY_PATH="${compiler%/bin/rustc}/lib"
        fi
        ;;
esac
# Forward Cargo's complete invocation, including any workspace wrapper.
exec "$@"
