# Integration tests on seven validators

The [seven-peer consistency test](integration_tests/tests/extra_functional/seven_peer_consistency.rs)
starts seven local `iroha3d` processes. It registers a domain, a domainless
account and an asset definition, mints 500 units, then checks the balance
on every peer. Each submission includes a fee payment intent. The test waits
for the expected state even if the submitting client misses confirmation.

## Run the consistency test

Run from the workspace root. The test belongs to the
[`network_functional` harness](integration_tests/tests/network_functional.rs).
Set `IROHA_TEST_REQUIRE_NETWORK=1` so a sandbox that prevents network startup
fails the run.

```sh
cargo build --locked -p irohad --bin iroha3d
export TEST_NETWORK_BIN_IROHAD="$PWD/target/debug/iroha3d"
IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests \
  --test network_functional \
  extra_functional::seven_peer_consistency::seven_peer_cross_peer_consistency_basic \
  -- --exact --nocapture
```

The binary path assumes Cargo's default target directory and a Unix host.
See the [integration suite](integration_tests/README.md) for the other harnesses,
binary overrides and network concurrency limits.

## Harness behavior

- [`NetworkBuilder`](crates/iroha_test_network/src/lib.rs) uses
  `.with_peers(7)`, `.with_block_cadence(...)` and a genesis instruction
  limiting each block to one transaction. The harness allocates loopback ports
  and provisions the common signed genesis and bound manifest.
- The test waits for genesis and peer connectivity before submitting work.
  `peer.client()` returns an [`iroha::blocking::Client`](crates/iroha/src/blocking.rs).
  Use `submit_all` for setup and `submit` for the mint. The test reads the
  resulting asset with `FindAssetById` and retries only until its deadline.
- `network.torii_urls()` and `peer.torii_url()` expose the allocated HTTP
  endpoints. `network.ensure_blocks(height).await` waits for progress.
  An idle chain produces no empty blocks.
- Tests that use IVM samples resolve them through `iroha_test_samples`.
  Its [build script](crates/iroha_test_samples/build.rs) stages the checked-in
  [bytecode](integration_tests/fixtures/ivm/) under Cargo's `OUT_DIR`.

## Fault and recovery coverage

With seven validators, `f = 2` and an exact quorum is five votes. The balance
test checks agreement with all seven online. Separate tests cover recovery
and committee changes.

- [`validators_restart_one_and_all`](integration_tests/tests/sumeragi.rs)
  stops one of four validators, commits with the remaining three, checks
  catch-up, and then restarts the whole network.
- [`complete_real_xor_committee_rotates_four_to_seven_to_four`](integration_tests/tests/sumeragi_npos_committee_transition.rs)
  exercises a change in committee size.
- The [Sumeragi simulator](crates/iroha_sumeragi/src/sim/mod.rs) covers
  message loss, delays, partitions, crashes and Byzantine behavior with
  reproducible seeds.

```sh
IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests \
  --test sumeragi validators_restart_one_and_all -- --exact --nocapture
cargo test --locked -p iroha_sumeragi --features sim --lib -- sim::
```

For containerized networks, see the [Kagami swarm guide](crates/iroha_kagami/docs/swarm.md).
