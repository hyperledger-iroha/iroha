# Kotodama integration sources v1

This package contains the audited multiline Kotodama programs consumed by
`crates/ivm/tests/kotodama.rs`. They replace Rust raw-string storage only; they
do not change the Kotodama grammar, compiler mode, IVM bytecode, syscall ABI,
or test assertions.

The source preimage is
`1db922ca891cf0f1ec8c8487b0975bc6a875c141:crates/ivm/tests/kotodama.rs`
(SHA-256 `985f413dd73d40302c91d585f503b7122d0bfdbad41b7dc8e777d4f45933f388`).
The 72 selected raw literals occupy 18,192 preimage bytes. Each asset is formed
by dedenting its raw literal, removing leading whitespace, and normalizing its
terminal whitespace to one newline; the resulting package occupies 14,464 bytes.
Kotodama ignores the adjusted outer whitespace. The catalog pins every raw
literal and asset by test owner, source order, literal index, byte length, and
SHA-256, and requires exactly one `include_str!` consumer per asset.

The same catalog pins the complete opening inventory of 142 logical tests.
Sixty-eight original wrappers remain unchanged, including the
two names referenced outside this test source; 74 internal names are represented
by 88 stable typed-registry case IDs and six concrete registry runners. The
static guard rejects missing mappings, attribute drift, duplicate IDs, asset or
consumer mutation, and extra package files.

Run the non-Cargo verification with:

```text
python3 scripts/check_ivm_kotodama_integration_assets.py
pytest -q scripts/tests/check_ivm_kotodama_integration_assets_test.py
```

These files are checked in and are never generated during a build. A missing
asset therefore fails closed at Rust compilation through `include_str!`.
