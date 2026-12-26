# Changelog

## v0.1.0 (unreleased)
- The Rust Norito JSON parser now limits array and object nesting to 128
  levels. This change leaves the binding implementation unchanged. JVM parity
  tests were skipped because the test host lacked a JDK.
