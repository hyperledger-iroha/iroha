# Compiler test sources

These `.ko` files are byte-for-byte extractions of standalone multiline
Kotodama literals from the `compiler.rs` test modules. Leading blank lines,
indentation, and final newlines are intentional because `include_str!` exposes
those bytes directly to parser and compiler tests.

The numeric prefix preserves source order and the short stem identifies the
owning Rust test or helper. Interpolated `format!` and `concat!` templates,
dynamically assembled fragments, and literals with significant non-newline
trailing bytes stay inline so extraction cannot alter their semantics.

At extraction, the 187 `.ko` files contain 35,300 bytes in numeric order; the
concatenated SHA-256 is `111393ee4b80d1dafd93a217fe5deae6e5312ee65b559333a31d6741d8ac4a26`.
