# Taikai ingest and playback

## Implemented path

A publisher opens an event stream with one fee-paying transaction through
`iroha --fee-payer authority app taikai open-stream --event-id EVENT --stream-id STREAM --da-lane LANE`.
The CLI requests an exact fee quote and requires a positive signed Nexus fee
limit before submitting. Its JSON result supplies the opening transaction
in `hash`.
Torii checks the committed execution result and fee, publisher identity and
signed media. Anyone may choose a name within their own stream. The signed
opening hash distinguishes streams with identical names. See the
[wire contract](taikai_segment_envelope.md) for the exact checks.

| Component | What it establishes |
| --- | --- |
| `iroha app taikai ingest edge` | Repeats a local payload to exercise fragment discovery and drift reporting. This is a rehearsal fixture. |
| `iroha app taikai ingest watch --source-dir DIR` | Consumes completed CMAF files, prepares a canonical manifest, CAR and envelope, and journals the DA sequence across renditions. |
| `--stream-transaction-hash HASH --operator-public-key KEY --publish-da` | Signs the media, authenticates the operator receipt and confirms the exact local pin. Without a transaction the watcher creates offline drafts. |
| `--mirror PUBLIC_KEY=ORIGIN` | Repeats the pin exchange with another Torii operator on the same network. Reuse the same opening and signed media for every copy. |
| `--checkpoint-segments COUNT --checkpoint-renditions main,low` | Seals a routing manifest after each named rendition finishes the same window. Without an explicit list, the window covers only the current rendition. |
| `/v1/da/ingest` and `/v1/da/ingest/parts` | Check the payment reference and authenticated owner. The final request binds all metadata, payload, SSM and optional TRM. |
| Anchor worker | Sends bounded batches, checks signed acknowledgements and seals complete routing windows. A receipt proves acknowledgement by the configured endpoint. |
| `taikai_viewer` | Reconstructs verified local media, checks replacement archives and emits HLS for aligned renditions with pinned initialization data. |

A failed publication retains its exact pending request. Resume it before
assigning the next DA nonce. All rendition watchers for one stream share the
journal selected by `--da-journal-dir` and use the same ordered Torii endpoints.
The journal persists each pin witness before the second HTTP submission.
It retains one payload and the proofs for completed targets. Each target must
acknowledge the same ticket, manifest, erasure layout, rent and retention.
Receipt keys and origins must be distinct. The watcher never forwards the
configured listener credentials to a different origin.
The watcher advances only after saving the completed artifacts and any
requested summary entry. Supply immutable filenames in increasing order.
Media sequence and presentation timestamps advance separately per rendition.

Mirroring is optional. Each additional target consumes a full copy's upload
and storage budget. A failed target stalls the next sequence until recovery.
Successful earlier pins can already be visible. The watcher makes no atomic
commit across operators. Separate signatures alone cannot establish physical
independence, continued availability or the negotiated SoraFS replica count.

Routing windows begin at media sequence zero and cover 1 to 120 consecutive
segments per rendition. Use one fixed list of up to 32 unique renditions
across all watchers. Each watcher waits at the boundary. The last fragment
to complete a window carries the routing manifest with every rendition's
latest manifest hash, CAR pointer and availability class. The publisher
signs that manifest as part of the outer request. Omitting checkpoints
leaves the stream available as individually signed segments.

For large fragments the DA PoR tree and SF-1 CAR may have different chunk
counts. Derive both from the same source bytes.

## Local source capacity

The source quota holds up to 4,096 tickets across all streams and other
DA users. Each rendition consumes a ticket per fragment. The default
4 GiB budget includes data, parity, staging and file overhead. At 30
fragments per second the ticket limit alone allows about 137 seconds
without reclamation, and one producer's share of three quarters allows about
102 seconds. The default hot profile retains sources for 14 days.
It cannot sustain that workload on one Torii instance.

Use [the capacity check](../scripts/taikai_capacity.py) with measured
fragment sizes and a bound on finalized clock lag. A shorter live cache
requires explicit matching retention in the publisher and both the
`taikai_segment` and `hot` entries of Torii's
`torii.da_ingest.replication_policy`. The [example override](../sdk/examples/taikai_publisher/live_cache.toml)
uses 20 seconds hot and 60 seconds cold. The `governance_tag` identifies a
storage policy. Anyone can open a stream by paying the transaction fee.

A full spool returns HTTP 507 before recording a new media assignment.
Retry the same signed request when space becomes available. Existing
reservations keep their original deadlines. A stalled finalized clock also
stalls reclamation. Checkpoints allow acknowledged window evidence to be
reclaimed independently of the source lease. Budget separately for retained
manifests, receipts, replay records and pending anchor evidence.

## Qualification

- `integration_tests/tests/taikai_da.rs` opens a stream once on four peers.
  It submits invalid metadata at sequence zero, publishes two fragments
  and retries the first after the second. It also resumes a staged upload
  and checks that a different opening hash with the same replay epoch
  fails at both staging and completion.
- The restart fixture interrupts publication after the signed pin intent
  reaches disk. It checks that the peer restores the rendition before a
  client retry, rejects a checkpoint that omits it and refuses a late
  signature for a different rendition after the window closes.
- The two-operator fixture uses one paid opening and separate receipt keys
  and stores for three two-rendition checkpoints. It stops the first peer,
  fetches every manifest over HTTP from the second peer and withholds one
  data shard per fragment. It uses only the second peer's private shard
  directory for parity repair and compares the results with the signed inputs.
- The full-spool fixture shortens the example windows to one and three
  seconds. It fills a two-ticket quota with two renditions,
  checks refusal before finality and retries the identical signed request
  across two reclamation cycles. It checks local shard and marker removal
  and reads the retained manifests back through Torii.
- `crates/iroha_torii/src/da/tests/taikai_anchor_and_lineage.rs` covers HTTP
  delivery, replay and receipt handling. Window tests require every claimed
  media slot, matching rendition heads and coverage of all pinned renditions.
- The CAR and viewer tests cover chunk geometry, pinned media, recovery,
  discontinuities and archive gaps. `scripts/taikai_ingest_smoke.sh` exercises
  fixture bundling.

Build the daemon before starting the paid opening and local pin fixture.

```sh
cargo build --locked -p irohad --bin iroha3d
IROHA_TEST_REQUIRE_NETWORK=1 \
TEST_NETWORK_BIN_IROHAD="$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd)/iroha3d" \
  cargo test -p integration_tests --test consensus_and_da \
  taikai_da:: -- --nocapture
```

The network requirement makes a sandbox skip fail the test.

### Decode a mirrored stream after losing the first operator

The opt-in four-peer test requires Python with `pytest` and `blake3` and FFmpeg
with libx264, CMAF, HLS and framehash support. Build all three tools from the
same checkout. Run from the repository root.

```sh
cargo build --locked -p irohad --bin iroha3d -p iroha_cli --bin iroha \
  -p sorafs_orchestrator --bin taikai_viewer \
  --features sorafs_orchestrator/cli-orchestrator,sorafs_orchestrator/dev-tools
bin="$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd -P)"
PATH="$bin:$PATH" TEST_NETWORK_BIN_IROHAD="$bin/iroha3d" \
  IROHA_TEST_REQUIRE_NETWORK=1 IROHA_RUN_IGNORED=1 \
  cargo test --locked -p integration_tests --test consensus_and_da \
  taikai_da::taikai_mirrored_cmaf_playback_after_ingress_loss \
  -- --exact --ignored --nocapture --test-threads=1
```

Two CLI watchers publish 12 pre-encoded fragments across three checkpoints
under one opening. The test stops the first peer, checks both sets of
publisher witnesses and operator receipts, fetches manifests from the second
peer and copies only the shards needed for repair. It withholds one data
shard per fragment. After all peers stop, the viewer receives missing CAR
paths and the private snapshots. FFmpeg compares all 720 decoded frames
and presentation timestamps with the two source tracks. This checks media
integrity and recovery. It does not measure real-time capture or capacity.

### Anchor delivery

To measure fragment delivery separately, run
`cargo test -p iroha_torii --lib taikai_anchor_900_arrival_burst -- --ignored --nocapture`.
The loopback test starts with 900 ready fragments and a 10 ms receiver
delay. The first 16 requests fail twice. It checks that the other 884
complete, that only failed requests are retried with identical bytes, and
that receipt retention stays bounded. Timings exclude encoding, ingest
and the interval between polls.

Release qualification still requires sustained live encoder traffic at
the intended ladder and fragment cadence, bounded storage through stream
retirement, independent provider custody and readback, and player measurements
under network faults. A local pin, a seed-file replay or an anchor receipt
alone cannot establish those results.
