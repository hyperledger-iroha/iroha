# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to a community-maintained versioning scheme:
releases continue the upstream Iroha 1 version line (`1.6.x`), with
package versions derived from `git describe` (e.g. `1.6.0.29.g<sha>`
for commits after the `1.6.0` tag, `1.6.1` for the tagged release).

## [Unreleased]

## [1.6.1] - 2026-12-05

### Added

- `iroha-lib`: standalone CMake build for the C++ client library
- `iroha-lib`: 9 C++ examples ported from `iroha-python` (transactions,
  queries, pagination, ordering, blocks, streaming, atomic exchange,
  MST, TLS)
- `iroha-lib`: streaming APIs (`TxStatusStream`, `BlocksStream`),
  `BlocksQuery`/`FetchCommits`, transaction ordering, pending
  transactions
- `iroha-lib`: TLS transport via `TlsOptions` (one-way TLS, optional
  mutual TLS)
- `iroha-lib`: utilities for key files, genesis block generation and
  peer list parsing
- `iroha-lib`: `Tx::callEngine` / `Query::getEngineReceipts` and
  `CallEngineExample` — end-to-end Burrow (EVM) contract
  deploy/call/receipts flow through the C++ client library
- `iroha-lib`: `rocksdb_burrow_storage_test` unit test for the
  RocksDB Burrow storage backend
- `iroha-cli`: ported to `iroha-lib` transport and model builders;
  `--tls_root_cert` for JSON transaction/query mode
- Unit tests for `iroha-lib` model API (`Tx`, `Query`, `TxBatch`)
- Integration tests for examples, CLI and TLS against a live node
- Packaging: `shepherd` AppImage alongside `irohad`/`iroha-cli`, and a
  dedicated `iroha_lib_sdk` .deb package (headers + `libiroha_all.a`)

### Changed

- Build modernized for GCC 14 / Ubuntu 24.04, C++23
- vcpkg baseline bumped to November 2026 (protobuf, gRPC, Boost,
  OpenSSL 3.x, soci 4.x)
- CI: GitHub Actions updated (Node 24 runners, `$GITHUB_OUTPUT`,
  disk-space cleanup before CPack, shared vcpkg deps job)
- Previously dead configuration options are now wired: `mst_enable`
  toggles multisignature transaction (MST) support in the ordering
  service (disabled → under-signed batches get `MST_EXPIRED`
  immediately), `mst_expiration_time` controls the MST expiration
  (previously hardcoded to 24h), and `max_rounds_delay` is honored as
  a deprecated fallback for `proposal_creation_timeout`

### Removed

- `snap/` packaging (could not build against modern dependencies)
- `housekeeping/` scripts (targeted defunct Soramitsu CI)
- `utils/` scripts (superseded by the `iroha1-python` fork;
  genesis parsing moved there as `iroha.genesis`)

### Fixed

- `SinglePointerCache` is now actually thread-safe: `insert`/`get`/`release` are guarded by a mutex. The unsynchronized `shared_ptr` access raced between consensus and block_loader threads (`ConsensusResultCache`) and crashed CI with "double free or corruption"
- `USE_LIBURSA` build repaired for OpenSSL 3.x: the pinned Ursa
  commit pulled `openssl-sys 0.9.48`, which cannot parse OpenSSL 3's
  function-like `OPENSSL_VERSION_NUMBER` macro. Ursa is now pinned to
  the final archived commit (`c29fdaa`, `openssl-sys 0.9.80`) and the
  build targets the `libursa/` subcrate explicitly (the repo was
  reorganized into a sharing-only root package); the two renamed FFI
  free functions (`ursa_bytebuffer_free`, `ursa_string_free`) are
  updated in `crypto_provider.cpp` and `bm_ursa_ed25519.cpp`, and
  `ursa_crypto_encryption.h` is now copied into the imported include
  dir (the new `ursa_crypto.h` includes it unconditionally)
- Postgres query executor performance (upstream issue
  `hyperledger-iroha/iroha#1882`): removed a redundant `DISTINCT`
  that forced an extra full sort of the transaction-history result
  set (~17% faster on accounts with 50k transactions);
  consolidated three identical role-permission scans into a single
  aggregate; transaction-history and get-transactions queries now
  batch-fetch referenced blocks (`BlockStorage::fetchBlocks`) instead
  of one storage round-trip per block
- `iroha_wsv_diff` tool updated for the Iroha 1.6 WSV layout: it no
  longer crashes (`assert(0)`) on sync peers (`n/l/` RocksDB keys /
  `sync_peer` Postgres table) and Burrow/CallEngine state
  (`w/E/` keys / `engine_calls` + `burrow_*` Postgres tables), and
  the hardcoded `1#4#0` schema-version assert is replaced by a
  warning for non-1.x versions (upstream issue
  `hyperledger-iroha/iroha#1839`)
- `GET /healthcheck` no longer crashes the node on `std::optional`
  dereference before the first status update (assertion failure in
  debug builds, UB in release)
- Torii query cache-hit path now includes `query_hash` in the
  response (previously aborted in debug builds)
- RocksDB command executor now rejects `SetSettingValue` outside
  genesis when `do_validation` is set, matching the Postgres
  executor
- RocksDB `CompareAndSetAccountDetail` permission check aligned
  with Postgres: detail-read permission is always required and
  write permission (`kSetDetail` role, `kSetMyAccountDetail`
  grantable or self-target) is required for non-self targets —
  previously a read permission alone authorized the write
- Synchronizing nodes no longer hit assertion failures / infinite
  resync loops: `yac_gate_impl`, `synchronizer_impl` and
  `proposal_cache` tolerate out-of-order and multi-round block
  downloads, and `downloadAndCommitMissingBlocks` resumes from the
  actual committed height
- `mst_expiration_time` configuration value now reaches
  `BatchesCache` (was parsed but ignored — expiry was hardcoded to
  24h)
- ametsuchi honors `kMustNotExist` on `kPut` operations
- `compare_and_set_account_detail` acceptance test coverage
  (Postgres + RocksDB)
- Burrow (EVM) integration fixes under modern toolchains:
  `vmCaller` Go code compiles with Go ≥1.21 (`char_buffer.go`
  method-on-C-type removal, `-mod=mod` for stale `go.sum`), the
  protobuf runtime was bumped to v1.28.0, and string arguments
  decoded by Burrow's ABI layer are sanitized for trailing NUL
  padding before building Iroha commands
- `engine_call_test` gained a multi-command contract scenario
  (`MultiOpCalls`: delegatecall to Iroha native methods
  `addAssetQuantity` + `transferAsset` inside one EVM call)

### Tests

- Acceptance tests: `compare_and_set_account_detail`,
  `set_account_detail`, role append/detach, `set_setting_value`
- `healthcheck_test` — first coverage of the gRPC `Healthcheck` RPC
  and the HTTP `/healthcheck` endpoint
- `multi_node_test` — real 2/3/4/5/7-node clusters including fault
  tolerance (phantom peers) and late-joiner synchronization
- `restart_test` — node restart with `StartupWsvDataPolicy::kReuse`
  recovers committed state
- `mst_expiration_test` — MST batch expiry honors configured
  expiration range
- Numerous unit/converter test modernizations

## Notes

This is a community-maintained fork. Iroha 1 itself is a mature
project with real-world deployments; this fork contains build,
dependency and tooling updates but **no production or commercial-use
guarantee** — see the disclaimer in `README.md` and the documentation.
