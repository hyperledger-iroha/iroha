# Kotodama state-source assets

These six package-local `.ko` assets preserve the exact raw-string preimages
formerly embedded in `kotodama_state_scalar.rs` and
`kotodama_state_aggregate_literal_runtime.rs`. A single transport newline is
present in each file and is removed by `common::exact_fixture` before compiler
consumption, yielding byte-for-byte equality with the pinned Rust literals.
There is no build script, runtime file I/O, parsing change, or generated Rust.

The pinned opening revision is
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`. Opening source SHA-256 values are
`d0cfa3b7fb9acbfc05a9df0351d846792a3ad421d92d807cf7d5827f2eb9a463`
and `ad09a41aa6a9430d676e7f378972498de079193f40d7771975b10b6a8da4c826`.
Closing source SHA-256 values are
`e34570a6596eb1da252aeb137291988617cb68b0e4433e8763801470dec07fec`
and `cd565829e179cc920176f1626370a8577631328d2264bc365889f24db90e90e9`.

`inventory.v1.tsv` pins stable IDs, owners, preimage and packaged lengths and
hashes, source order, and exactly one consumer per asset. The packaged assets
contain 6,559 bytes; the sorted filename/NUL/u64-length/binary-SHA aggregate is
`8dcc470100f0abdf0b78a2f182dfc8c9754e916a3dd431ce811ead01a62fa4aa`.
The inventory SHA-256 is
`ec7cf092bc02b41800c2a687183194f1d04b01a17a6e1233dabfb94a264ba267`.
