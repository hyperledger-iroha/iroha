# SM syscall consolidation inventory

The opening source is the 1,455-line `crates/ivm/tests/sm_syscalls.rs` at
revision `1db922ca891cf0f1ec8c8487b0975bc6a875c141`, SHA-256
`a3e691006c4d6e0d073ab5213e8a7e3632e32f04304e73bb173cd68947b6314d`.
Its 33 ordered test names and attributes are pinned in
`sm_syscalls_inventory.v1.tsv`.

The audited 1,043-line consolidation has SHA-256
`35afbfab5b57f608466a7b227f38da4d4f0cc75194239f9dad1ee083d3a54b4d`.
It preserves all SM2, SM3, SM4-GCM, and SM4-CCM positive, malformed-input,
feature-gating, byte-gas, custom-distinguishing-ID, and WSV-host assertions.
Only concrete test setup is shared; the current `common::payload_for_type` TLV
path remains intact, and no crypto, syscall, ABI, or deterministic output code
changed.
