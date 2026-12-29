# Kotodama List consolidation inventory

The opening source is the 849-line `crates/ivm/tests/kotodama_lists.rs` at
revision `1db922ca891cf0f1ec8c8487b0975bc6a875c141`, SHA-256
`a3cf4b0b3a776a493ff8a92df7082555b361a4aba376a82a8f6a8c243ebdbc69`.
Its 16 ordered test names and attributes are pinned in
`kotodama_lists_inventory.v1.tsv`, SHA-256
`0e4731ae225468a6fcadb323637c358f5969c0252eb696ffb0c1f213406c37b9`.

The audited 749-line consolidation has SHA-256
`7d3bf319b404b1d7b90597fee69679cb621702796d0fd7855687113240df8ae2`.
It preserves every current wrapper, assertion, gas comparison, transactional
failure, arbitrary-width index, nested aggregate, resource-element rejection,
and zero-sized-element diagnostic. No compiler, ABI, syscall, or runtime code
changed.

Seven exact Kotodama source literals moved to package-local `.ko` fixtures.
Each fixture is its opening raw-string preimage plus one transport newline;
`exact_fixture` removes that one byte before compilation, so compiler input is
byte-for-byte identical. Their ordered catalog is
`kotodama_lists_assets.v1.tsv`, SHA-256
`97c4e795c7ccd6ed6ff43fa8c3f04b87c24522fc2d2f9627f6dde46f199ae77b`.
The assets contain 4,302 bytes in total, and the SHA-256 of each UTF-8 filename,
a NUL byte, and its bytes in catalog order is
`98e79a19231c6d3a624abc866f93aaef59353b3b1604d40deed48cbeb757837f`.
Every asset has exactly one `include_str!` consumer.
