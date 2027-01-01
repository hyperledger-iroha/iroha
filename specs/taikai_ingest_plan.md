# Taikai ingest and playback

## How a stream works

1. **Open.** One ordinary fee-paying transaction names an event, a stream and a DA lane
   (`iroha app taikai open-stream`). Its hash is the identity of the stream. Anyone may
   choose any name, and two streams with equal names stay distinct. Torii checks the
   committed result, the paid fee and the signer. See the
   [wire contract](taikai_segment_envelope.md) for the exact checks.
   Torii reads only this one transaction and its result, whatever else is in its block, and
   remembers a limited number of checked openings. If the block has so many transactions that
   even this read exceeds the limit of the node, Torii answers 413 for good.
2. **Sign.** `iroha app taikai ingest watch` takes each closed CMAF file, builds its DA
   manifest, CAR and envelope, signs them together with the initialization segment, and
   stores the request in a journal. All renditions share the journal and its DA sequence.
3. **Deliver.** One worker per operator sends the stored requests in order. Each operator
   returns a signed receipt. The publisher checks it, signs that operator's pin scope, and
   sends the same content again. `published` is the answer to the second request.
   Before it signs anything, the publisher compares its clock with the operators and stops if
   it differs by more than 50 seconds from all that answer.
4. **Play.** `taikai_viewer --operator URL` reads the stream from any operators that have
   it. The viewer trusts the publisher key and the opening hash. It checks signatures and
   every shard, repairs losses from parity, and writes HLS.

| Component | What it establishes |
| --- | --- |
| `--stream-transaction-hash HASH --operator-public-key KEY --publish-da` | Signs the media, authenticates the operator's receipt and confirms the exact local pin. Without a transaction the watcher writes unsigned drafts. |
| `--mirror PUBLIC_KEY=ORIGIN` | Stores the same signed fragments with another Torii operator on the same network. |
| `--min-operators N` | Continues while `N` operators hold each fragment. |
| `--checkpoint-segments COUNT --checkpoint-renditions main,low` | Seals a routing manifest after each named rendition finishes the same window. |
| `/v1/da/ingest`, `/v1/da/ingest/parts` | Accept a fragment, at once or in parts. |
| `/v1/taikai/streams/{transaction}/fragments` | Lists the published fragments that this operator still holds, with their manifests, envelopes and signatures. |
| `/v1/taikai/streams/{transaction}/fragments/{sequence}/shards/{index}` | Returns one data or parity shard. |
| Anchor worker | Optionally sends fragments and sealed windows to a configured endpoint and checks its signed acknowledgements. |
| `iroha app taikai ingest edge` | Repeats a local payload to exercise file discovery. This is a rehearsal fixture. |

## What survives which failure

| Failure | Effect |
| --- | --- |
| Publisher process stops | The journal holds every signed fragment. The same command continues with the same bytes. No fee is due again. |
| Encoder restarts or loses its clock | Numbering continues. Players restart decoding at that fragment. |
| One operator slow or down, all required | Media waits in the journal, up to `--max-backlog` fragments, and the watcher exits after `--retry-secs`. |
| A proxy answers 404 or with its own page while Torii is away | The publisher and the viewer treat it as an outage. Before an operator has accepted its first fragment the publisher stops at once, because a wrong address looks the same. |
| One operator slow or down, quorum set | The stream goes on. An operator that is a full backlog behind is dropped from the stream for good. |
| Operator lost after publication | Viewers use the other operators. |
| Shards missing or damaged | Viewers repair them from parity, combining the shards of all operators. |
| No operator answers | The viewer keeps its playlists open and goes on when one returns. Up to five minutes of such outages after the newest fragment do not count for `--exit-after-idle`. An operator that was silent for five minutes gets only an occasional request until it answers. |
| Rendition missing or late | The viewer waits up to twice the fragment length if an operator already lists it, and 1.25 times otherwise, but at least 2 seconds. Then the other tracks go on, and the late one shows a gap and joins again. After three gaps in a row the viewer stops fetching that track and tries it again after 8 slots, then 16, up to 64. |
| Two watchers for one rendition | The second one waits. The journal has one lease per rendition, so a watcher that outlived its parent cannot publish a fragment twice. |
| Torii restarts during publication | Startup finishes or drops the unfinished pin before it accepts new requests. |

Several receipts do not prove that the operators are independent, that they still hold the
media, or that the number of replicas negotiated for SoraFS exists. Independent SoraFS
storage needs finalized replication assignments, provider completion and readback. Live
publication does not order them, because a provider may take a day to complete an
assignment and live fragments expire after an hour. For lasting custody, save a
[recording](../sdk/examples/taikai_publisher/README.md#store-a-recording-with-independent-providers)
and publish it with `sorafs_cli deploy --replicas`, which obtains all three. The
`required_replicas` value in a manifest states a policy and is not a measurement.

The publisher bounds its own disk too. `--keep-media COUNT` keeps the newest media files, and
`--delete-source` removes an encoder file once its signed copy is in the journal. An encoder
must not delete files itself: a track that misses one shifts against the others.

Tracks need a common fragment length. 1.6 seconds is exactly 48 pictures at 30 fps and
75 AAC frames at 48 kHz. A DA tree and a CAR of the same fragment may have different chunk
counts. Derive both from the same source bytes.

## Storage and retirement

Torii charges each fragment for its data and parity shards and about 16 to 20 small evidence
files (`crates/iroha_torii/src/da/source_quota.rs`). Two budgets apply:
`source_storage_budget_bytes` for the operator (32 GiB) and `stream_storage_budget_bytes`
for one stream (6 GiB). All paid streams together use at most three quarters of the operator's
budget, so ordinary DA producers keep the rest. The streams of one account use at most half of
that part, or the budget of one stream if that is more. The number of fragments has no limit.
One fragment has at most 1024 data and parity shards, because each shard is a file of its own.
Torii also refuses paid media that would leave less than 2 GiB free on the file system. When
a limit is reached Torii answers HTTP 507, and publishers try the same request again.

A parity shard always has the full shard size. The publisher therefore picks the shard size
of each fragment, from 16 KiB to 256 KiB, so that its data fits one stripe. One hour of 720p,
480p and audio at 6 Mbit/s then costs about 4.7 GB. With fixed 256 KiB shards it would cost
more than 7 GB. [The capacity check](../scripts/taikai_capacity.py) sizes a ladder.

With the default limits two accounts with two full streams each fill an operator. Opening a
stream is open to anyone who pays the transaction fee, so an operator of a public service
sets a larger budget on a separate file system. One account uses at most three quarters of
the places for requests in progress and four of the sixteen upload sessions. Accounts that
wait get their turns one after the other. Accounts whose opening the node has not
authenticated wait in a line of their own, which gets every second turn, so they cannot hold
back known publishers. The publisher retries when Torii answers 429 or 503.

These shares count accounts, and a stream counts for its account once the node has served it
since its last start. Against somebody who pays the fees of many streams from many accounts
only the size of the budgets helps. The number of upload sessions is fixed. A request that
fits the body limit of Torii needs none.

A fragment expires at the end of its signed retention, one hour by default, measured in
finalized block time. A worker then releases its storage in this order:

1. The shards go as soon as the deadline has passed and no reader or writer uses them.
2. The evidence goes in DA order: manifest, receipt, pin records, envelope, signatures and
   the entry in the fragment list. Torii first saves the new start of the stream, so an old
   sequence number can never be used again, even after a crash in the middle.
3. If an anchor is configured, evidence that it has not acknowledged stays and keeps its
   charge. So does the evidence of each fragment in a window whose routing manifest is not
   acknowledged, because that delivery names all of them. Evidence of an unfinished window
   stays until its routing manifest arrives or the stream has been idle for
   `stream_idle_secs`. An anchor that is configured later receives complete windows only.
4. A stream without fragments for `stream_idle_secs` (one day) is retired with its replay
   window, routing history and saved start. Torii refuses further requests under an opening
   that is older than that and has no window, so a retired stream cannot start again from
   sequence zero. The publisher opens a new stream.

The deadline of a fragment never changes after it was assigned. If a request returns after
its deadline and Torii never issued a receipt for it, Torii assigns a new deadline. An idle chain produces no
blocks, and its finalized time stands still. Media then stays longer than its retention and
the budgets still hold. Do not raise `stream_idle_secs` while streams that were retired
under the lower value could return.

Paid streams use at most three quarters of `replay_cache_max_lane_epochs`, so they cannot
block ordinary DA lanes. One account holds at most a quarter of the places for paid streams,
but always four. After a restart of the node a stream counts for its account once it is used
again.

Torii exports `torii_da_custody_used` and `torii_da_custody_limit` for `all_bytes`,
`paid_bytes` and `paid_streams`. The alert `TaikaiCustodyNearlyFull` in
[`taikai_viewer_rules.yml`](../dashboards/alerts/taikai_viewer_rules.yml) fires at 80
percent, before publishers are refused. For `free_space` the two values are the 2 GiB that
paid media leaves free and the free bytes of the file system, so the same alert fires when
only 2.5 GiB is left.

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
- The full-spool fixture shortens the retention to three seconds and the
  budget to two fragments. It checks that storage is refused until finalized
  time passes the deadline, that shards and evidence then disappear without a
  request, that the identical signed request succeeds, and that expired
  sequences stay used. It repeats this twice.
- `crates/iroha_torii/src/da/tests.rs` and the modules beside it cover the
  ledger, interrupted reclamation, retirement of idle streams, the fragment
  list and shard reads. `crates/iroha_cli/src/commands/taikai/publication_tests.rs`
  covers the journal, slow and refusing operators, and interrupted deliveries.
- `crates/sorafs_orchestrator/src/bin/taikai_viewer/` tests playback against
  operators that serve wrong, missing or late shards.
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
with libx264, AAC, CMAF, HLS and framehash support. Build all three tools from the
same checkout. Run from the repository root.

```sh
cargo build --locked -p irohad --bin iroha3d -p iroha_cli --bin iroha \
  -p sorafs_orchestrator --bin taikai_viewer \
  --features sorafs_orchestrator/cli-orchestrator,sorafs_orchestrator/dev-tools
bin="$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd -P)"
PATH="$bin:$PATH" TEST_NETWORK_BIN_IROHAD="$bin/iroha3d" \
  IROHA_TEST_REQUIRE_NETWORK=1 \
  cargo test --locked -p integration_tests --test consensus_and_da \
  taikai_da::taikai_mirrored_cmaf_playback_after_ingress_loss \
  -- --exact --ignored --nocapture --test-threads=1
```

`go_live.py` publishes 18 fragments of two video tracks and one audio track across
three checkpoints under one opening. The test stops the first peer. The viewer
gets the URLs of both operators, records the stream from the remaining one and
follows it as a live stream. The test then checks both sets of publisher
witnesses and operator receipts, fetches manifests from the second peer and
copies only the shards needed for repair. It withholds one data shard per
fragment. After all peers stop, the viewer receives missing CAR paths and the
private snapshots. Each time FFmpeg compares all 576 decoded pictures, 450
sound frames and their presentation times with the encoder output. This checks
media integrity, recovery and synchronization. It does not measure real-time
capture or capacity.

### Live, crash and storage rehearsals

Five more opt-in tests use the same programs and command. Replace the test name with one of
these:

| Test in `taikai_da::` | What it disturbs |
| --- | --- |
| `taikai_live_stream_survives_operator_loss` | links and operators during a real-time stream |
| `taikai_publisher_survives_repeated_kills` | the publisher's processes |
| `taikai_operator_survives_repeated_kills` | one operator, while it stores media |
| `taikai_long_stream_keeps_storage_bounded_and_retires` | nothing; it outlasts the retention |
| `taikai_stream_survives_full_disks` | the disks of the operators and of the publisher |

The live rehearsal encodes a 720p, a 480p and a sound track in real time and publishes them
to two operators with a quorum of one. A viewer and an ordinary HLS player follow the stream
from its start. The mirror's link is cut for 4 seconds, the first operator is stopped, the
link becomes slow, and the first operator starts again. The test requires that

- the viewer shows every fragment without a gap and all tracks start together,
- the player decodes exactly the encoder's pictures and sound from its first fragment on. In a
  run of more than 200 fragments the encoder's files are gone by then, so the complete
  recording from the first operator is the reference for the player and the other recordings,
- a player that buffers three fragments would never have to stop, and publication never stands
  still or falls behind for as long as one fragment,
- each fragment is published once, in one gapless order and without another fee,
- each operator alone, also the one that was down, returns the complete stream,
- the mirror still returns it after one data shard of every fragment on its disk was deleted
  or changed, and
- the delay does not grow during the run.

It prints the delays from the encoder to the playlist, the backlog, stalls of a player that
buffers three fragments, and the memory, processor time and storage of every program. Every
rehearsal also reports the load and the swap of the computer. On an overloaded computer the
delays say little about the software.
`IROHA_TAIKAI_LIVE_SEGMENTS` sets the length (48 fragments by default, 1.6 seconds each).
About 3,000 are the most. The rehearsal sends no other transactions, so nothing expires, and a
longer stream runs into its storage budget.
With more than 200 it also deletes published media at the publisher. The storage rehearsal
below uses the same variable, with 75 fragments by default.
`IROHA_TAIKAI_REPORT_DIR` keeps the measurements.

The crash rehearsal kills all three watchers 25 times at random moments and cuts a link now
and then. The restarted commands must publish each fragment exactly once to both operators.
Then it kills `go_live.py` six times, half of them together with its watchers.

The operator rehearsal ends the second operator with SIGKILL up to 12 times while it stores a
real-time stream of 40 fragments per track. Both operators must then hold every fragment once, and
each must return the complete stream alone. `IROHA_TAIKAI_CRASH_SEED` selects other moments
for both crash rehearsals. Both fail if the kills hit fewer than three different moments of a
running publication.

The storage rehearsal publishes for two minutes with a retention of 20 seconds while a viewer
follows. The operators' storage must level off, and the publisher must keep only the newest
media files and at most 128 KiB of evidence per fragment. A stream counts as finished after two
idle minutes here. Both operators must then drop every file and the replay record of the stream,
and the operator must refuse the old opening with 410, also after a restart. The test submits
ordinary transactions meanwhile, because only finalized blocks move the retention clock. On a
chain without any transaction, expired media stays until the next block.

The disk rehearsal needs two small file systems and prints how to create them. The operators
must refuse media with 507 while less than 2 GiB is free, and accept the same requests once
there is room. The publisher must stop with the cause when its own disk is full. The same
command must then finish the stream without losing or repeating a fragment.

### Anchor delivery

To measure fragment delivery separately, run
`cargo test -p iroha_torii --lib taikai_anchor_900_arrival_burst -- --ignored --nocapture`.
The loopback test starts with 900 ready fragments and a 10 ms receiver
delay. The first 16 requests fail twice. It checks that the other 884
complete, that only failed requests are retried with identical bytes, and
that receipt retention stays bounded. Timings exclude encoding, ingest
and the interval between polls.

All of these peers share one machine and one disk. Release qualification still requires the
live rehearsal at the intended ladder and length on separate hosts, over real networks, and a
recording deployed to independent providers and read back from each of them. A local pin, a
seed-file replay or an anchor receipt alone cannot establish those results.
