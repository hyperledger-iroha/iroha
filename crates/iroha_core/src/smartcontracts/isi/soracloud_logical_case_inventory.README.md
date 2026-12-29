# SoraCloud logical-case inventory

`soracloud_logical_case_inventory.v1.tsv` records every logical test from the
live accepted SoraCloud preimage rooted at commit
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`. The opening family comprised
44,235 Rust lines: 44,094 in `soracloud.rs` and 141 in the existing finalize
tail include.

The inventory keeps the 125 names found by a whole-repository selector scan as
literal wrappers. The other 136 cases map in opening order to
`soracloud_case_0001` through `soracloud_case_0136`. Attribute, body-token, and
assertion-token hashes bind every mapping. The TSV is 77,328 bytes with
SHA-256 `496e530fa1cf66a8378797fb5ec6c18d031f91a33d4ea7f6f754f8db6dbb2cd0`
and has exactly one `include_str!` consumer in `soracloud.rs`.

The in-place result is 36,118 Rust lines. Its 14,571 gross deletions and 6,454
replacement lines produce an 8,117-line net reduction. Production code was not
changed by this registry migration. Run
`python3 scripts/check_core_soracloud_logical_registry.py` to authenticate the
source, inventory, stable IDs, external wrappers, hashes, and accounting.
