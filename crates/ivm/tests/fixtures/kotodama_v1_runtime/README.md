# Kotodama V1 runtime acceptance assets

These package-local `.ko` sources are byte-exact preimages of the accepted
program literals formerly embedded in `kotodama_v1_runtime_acceptance.rs`.
They are compile-time `include_str!` inputs: no build script, runtime parsing,
or hidden Rust generation is involved.

The pinned opening source is commit
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`, file SHA-256
`6a1becbaca8f370114de108365992680161963f0ba3e294084bf0c1313f5f174`,
713 Rust lines, and 14 tests. Its ordered test-name SHA-256 is
`ef5d667772943c4d0e627536505c7567846f881eab3190a81404b20a591b9c42`.
The current-only `Result` if-let case is retained as asset
`result_if_let_acceptance_e4865353.ko`; the other 14 assets exactly match
literals shared by the pinned current source and the audited donor design.

`inventory.v1.tsv` pins source order, stable case ID, owning test, file name,
byte length, SHA-256, and one compile-time consumer per asset. The 15 assets
contain 9,055 bytes. Hashing each lexically sorted file name, a NUL byte, its
eight-byte big-endian length, and its binary SHA-256 digest yields aggregate
SHA-256 `8fc759e8ff9d1860ce75d04a437addb44c18e801ef50ab3b781bf938e3aa1d69`.
The closing Rust source SHA-256 is
`33ffa21e17864f9679410c839d2b2752af99265e4d0478d94bffd84433aebe1e`,
and the inventory SHA-256 is
`dec6fa4ae881bfcb3a8eb164d617b79c4ab557a6d3643022f3bb325cd7a0fa07`.
