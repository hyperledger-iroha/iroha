# Changelog

## v0.1.0 (unreleased)
- Revalidated parity after the Rust Norito JSON parser now caps array/object
  nesting at 128 levels (`norito::json::MAX_VALUE_NESTING_DEPTH`) instead of
  recursing until the thread stack overflows. The one limit covers `Value`
  parsing, typed decoding and skipped values; Kotlin bindings required no
  implementation changes beyond rerunning the parity suite because this is an
  internal Rust-side safety check.
