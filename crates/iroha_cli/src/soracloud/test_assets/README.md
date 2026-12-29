# Soracloud test assets

These byte-exact scripts, snippets, and JSON documents drive the CLI's
Soracloud scaffold tests. They remain external to Rust so test compilation does
not tokenize thousands of lines of JavaScript and shell code. Tests load them
with `include_str!` and apply the same runtime substitutions as before.
