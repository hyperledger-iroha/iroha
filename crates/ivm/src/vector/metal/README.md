# IVM vector Metal kernels

These sources are compiled at runtime by the macOS Metal backend in
`vector.rs`. They were extracted byte-for-byte from the former Rust raw string
literals so Rust builds no longer parse several hundred lines of Metal source.
Leading and trailing whitespace is intentional; keep the embedded bytes stable
unless the corresponding kernel behavior and parity tests are updated.
