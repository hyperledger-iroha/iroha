# Kotodama IR test fixtures

The `i001.ko` through `i051.ko` sources are the exact package-local fixtures
consumed by `ir.rs`: 51 files, 21,912 bytes, aggregate SHA-256
`a612346799153e5cfcfe76890ac7e61234bfd7423f640be5379aa13ba439d244`.
The aggregate hashes each lexical filename, a NUL separator, then its exact
bytes; every asset has exactly one `include_str!` consumer.

The opening revision is `1db922ca891cf0f1ec8c8487b0975bc6a875c141`; its
12,383-line `ir.rs` preimage has SHA-256
`d06f57f74a70b8c8679f4c5baa735cfe65d57f7ac4d055ada7c6929e11efd4a8`.
`inventory.v1.tsv` maps all 95 opening test wrappers, attributes, and order to
retained wrappers or the stable alias-lowering registry IDs. The static guard
checks the exact inventory, asset package, bytes, hash, and consumer count.
