# AXT host-flow consolidation inventory

The opening source is the 2,634-line
`crates/ivm/tests/axt_host_flow.rs` at revision
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`, SHA-256
`fd7f6dc151516891b74530c67fa6a101a76d82e512ac1ab450aaff483d39bf31`.
It contains 38 ordered `#[test]` wrappers, recorded byte-for-byte in
`axt_host_flow_inventory.v1.tsv`.

The audited 1,781-line consolidation has SHA-256
`a03091aba5f22df5ddeadab0535540074ec5fd0039baddc6d022f8e264f9741d`.
It preserves all wrapper names and attributes while canonicalizing repeated
descriptor, touch-manifest, handle, spend-intent, policy, and host setup. The
current-only issuer context/signature fields and the current
`active_handle_era`/`next_handle_counter` policy vocabulary remain in the
shared typed fixtures. No production host, wire, or ABI code changed.
