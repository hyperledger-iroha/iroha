# Receive-credit measurements

```sh
scripts/cargo_fast.sh --target-slot perf-agents --stable-local-metadata -- \
  bench -p iroha_p2p --features bench --bench receive_credit
```

The target reports Criterion measurements of the first-release record path.

- `receive_credit_record/seal/B`: canonical header encoding, allocation of the
  single wire buffer, one plaintext copy and ChaCha20-Poly1305 sealing. Plaintext
  sizes are 256 B, 4 KiB, 64 KiB and 1 MiB. Keys and plaintext are prepared once.
- `receive_credit_record/encode_in_place_and_seal/B` encodes a Norito byte
  vector directly into its final Data record and seals it with ChaCha20-Poly1305.
  The matching `encode_separately_and_seal/B` control encodes the same vector
  into a standalone exact-capacity buffer, then copies the bytes into its
  record. Both include header encoding, buffer allocation, serialization, nonce
  generation, sealing and output destruction. Input, encoded length and keys
  are prepared outside timing. The reported throughput counts input vector
  bytes. Neither case includes a grant round trip or socket I/O.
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

Throughput uses the size of the input byte vector. The fixture tests verify
canonical decryption for both encoding methods, exact write and flush counts,
one wake per registered waiter, and immediate reuse of released capacity.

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

Four loopback peers establish six TLS connections. After two warm-up rounds,
each peer sends one 256 KiB TxGossip payload to every other peer per round.
Timing covers 32 rounds from the first actor post through receipt and
verification of the final payload at the subscriber. The receivers check the
authenticated sender, destination, round and contents of every message. A run
must deliver 384 messages (96 MiB) to print an elapsed time. Payload preparation,
handshakes and shutdown occur outside the timed interval. Divide 96 MiB by the
reported elapsed seconds for aggregate application goodput. For an A/B run,
use this same test, dependency versions and profile on both revisions and
alternate run order across pairs.

To isolate the record cipher's contribution on x86-64 or AArch64 Linux or
macOS, build a second copy of the same revision with `--no-default-features
--features bench`. The default build uses AWS-LC for the inner
ChaCha20-Poly1305 record. The comparison build uses RustCrypto for that
record. Both runs establish the same authenticated TLS connections and check
the same application bytes.
