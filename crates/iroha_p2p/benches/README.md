# Receive-credit measurements

```sh
scripts/cargo_fast.sh --target-slot perf-agents --stable-local-metadata -- \
  bench -p iroha_p2p --features bench --bench receive_credit
```

The target reports absolute Criterion measurements of the first-release record
path. It does not retain a retired implementation or an A/B baseline.

- `receive_credit_record/seal/B`: canonical header encoding, allocation of the
  single wire buffer, one plaintext copy and ChaCha20-Poly1305 sealing. Plaintext
  sizes are 256 B, 4 KiB, 64 KiB and 1 MiB. Keys and plaintext are prepared once.
- `receive_credit_record/write_contiguous/B` and `write_4k/B`: advance the
  production partial-write/flush loop over a pre-sealed record, with a sink that
  accepts either the complete remaining buffer or at most 4 KiB per call. This
  isolates writer overhead and includes entering the current-thread executor.
  The sink counts accepted bytes and calls; it performs no socket syscalls, TLS
  encryption or memory copying. Sealing and sink setup are outside timing.
- `receive_credit_release/waiters/N`: drop a real count/byte reservation and
  observe N registered Tokio notifications, for N = 0, 1, 8 or 64. A saturated
  Lane count partition makes each reservation retry fail before release. Timed
  work includes lease refunds, the production conditional `notify_waiters`, wake
  callbacks, readiness polls and waiter cleanup. Registration, initial polls and
  allocation happen before timing. This measures notification work, not scheduler
  latency across OS threads.

The byte-throughput figures describe plaintext bytes, not complete wire bytes.
The writer fixture verifies canonical decryption and the exact write/flush counts;
the release fixture verifies that every registered waiter is woken once and that
the next sample can reserve the same capacity:

```sh
scripts/cargo_fast.sh --target-slot perf --stable-local-metadata --incremental -- \
  test -p iroha_p2p --lib --features bench benchmark::tests
```

Use `-- --test` for an untimed smoke run. Defaults are 30 samples, one-second
warm-up and two-second measurement. Retain Criterion confidence intervals and
record machine/compiler/profile and competing workloads with any published
numbers. These component timings do not establish whole-node or network release
readiness.

## Four-peer authenticated TLS goodput

```sh
cargo test --release -p iroha_p2p --features bench --test mod four_peer_tls_goodput -- --ignored --nocapture
```

Every run uses the same four benchmark-only node and transport identities.
The peers bind available loopback ports and establish six fresh authenticated
TLS connections. After two warm-up rounds,
each peer sends one 256 KiB TxGossip payload to every other peer per round.
Timing covers 32 rounds from the first actor post through receipt and
verification of the final payload at the subscriber. The receivers check the
authenticated sender, destination, round and contents of every message. A run
must deliver 384 messages (96 MiB) to print an elapsed time. Payload preparation,
handshakes and shutdown occur outside the timed interval. Divide 96 MiB by the
reported elapsed seconds for aggregate application goodput. For an A/B run,
use this same test, dependency versions and profile on both revisions and
alternate run order across pairs.

The `four_peer_tls_streaming_goodput` test uses the same mesh and deliveries
with one round of prepared inputs (3 MiB) at a time. It sums the delivery
intervals for the 32 rounds. The original test prepares all 96 MiB before
timing. To measure peak process memory on macOS, build with `--no-run` and
invoke the resulting test executable under `/usr/bin/time -l` with the test
name and `--ignored --nocapture`. Record both maximum resident set size and
peak memory footprint. These cover the complete four-peer process lifetime.
