# Sumeragi Localnet Throughput Harness

The seven-validator `Log` regression measures approved transactions and consensus
latency. The four-validator payment benchmark measures successful, independently
signed asset transfers through authenticated finality against the 20,000 TPS
and one-second p95 targets. Both have explicit Kagami localnet profiles.

## Perf Profiles (Kagami Localnet)

For a new four-validator permissioned transfer benchmark, generate a localnet with
`kagami localnet generate --peers 4 --perf-profile 20k-transfers --out-dir ./transfer-localnet`.
Genesis signs a 100 ms cadence and all three capacity limits. The block count and
FASTPQ source policy each allow 2,048 independently signed network inputs. The
execution-output policy allows one registered pipeline trigger per event, including
the final block event. It retains 512 time invocations, 64 native-maintenance
entries, 64 mandatory obligations and the bootstrap per-entry source limits.
The resulting nominal capacity is 20,480 inputs per second. At the 20,000 TPS
target, even full blocks must average 102.4 ms or less between commits. The
payment gate measures the observed rate and time to authenticated results.
At a 100 ms commit interval each block must average 2,000 successful payments,
or 97.66% of the 2,048 available slots. An explicit `--block-cadence-ms`
changes the nominal rate.

For a fresh proposal the native proposer estimates how many optional queue inputs
fit the execution-time hint in Sumeragi §9.1. It times complete speculative
executions of queue-only blocks and uses the longest observation since its last
fresh selection. When a block takes longer than the hint, the next estimate is
its input count multiplied by the ratio of the hint to its elapsed time. A
block that fills the estimate within budget allows the proposer to probe upward.
Mandatory merged inputs take priority. The estimate affects local packing only.
Every validator still executes and validates each received block under the
committed limits. Benchmark results should report actual signed block sizes
alongside elapsed service time and the number of superseded proposals.
If even one input takes longer than the hint, the fresh optional input count
can stay at one. Per-block preparation and publication then recur for every
payment. Report steady-window completions together with the number of payments
scheduled in those windows that reached authenticated finality by the drain.

The `10k-permissioned` and `10k-npos` presets use the same reservation formula
with 1,024 signed inputs per 100 ms, for a nominal 10,240 inputs per second.
Both benchmark envelopes fit within the proposer's 4,096-candidate queue scan.
Transaction gossip can select 500 queue entries per poll. Kagami and the
payment harness both take the 20k profile's setting from
`benchmark_paid_transfer_gossip`. It fits the five batches of a full block
into half the 100 ms cadence, leaving equal headroom for repair, so it polls
every 10 ms and resends after 10 polls. That is 50,000 candidate slots per
second before frame caps, retries and fanout. The 10k profiles poll every
33 ms (three batches) and resend after four polls. Resends wait at least
100 ms and target selection reshuffles every 100 ms. These limits describe
queue selection; neither the timer nor the candidate slots measure remote
queue acceptance. Successful relay also depends on usable frame bytes, peer
backpressure and the share of new entries in each batch. An earlier pilot
measured a 23.77 ms median interval between empty dispatches at a 20 ms
setting, so the delivered poll rate can fall short of the configured one.
The payment harness submits through one asynchronous stream per validator
with up to 100 requests of 51 transfers in flight per validator.
The seven-validator `Log` harness uses this 10k profile and measures approved
transactions. The four-validator transfer harness below measures authenticated
payments and reconciles fee receipts and balances. The ordinary localnet
continues to use its bootstrap FASTPQ allowance of 11 inputs and a one-second
default cadence. FASTPQ and execution-output capacity are immutable after genesis.

## Seven-validator consensus thresholds

Targets are evaluated during the steady-state window. View-change and
backpressure rates are per-peer maxima.

| Mode | Commit p95 (ms) | Commit p99 (ms) | View-change rate (per sec) | Backpressure rate (per sec) | Queue saturation fraction |
| ---- | -------------- | -------------- | -------------------------- | --------------------------- | ------------------------- |
| Permissioned | <= 1500 | <= 2000 | <= 0.10 | <= 2.0 | <= 0.20 |
| NPoS | <= 2000 | <= 3000 | <= 0.20 | <= 3.0 | <= 0.30 |

Override via environment variables:
`IROHA_THROUGHPUT_SLO_P95_MS`, `IROHA_THROUGHPUT_SLO_P99_MS`,
`IROHA_THROUGHPUT_SLO_VIEW_CHANGE_RATE`, `IROHA_THROUGHPUT_SLO_BACKPRESSURE_RATE`,
`IROHA_THROUGHPUT_SLO_QUEUE_SAT_FRAC`.

## Measurement Windows

- Warmup blocks: 100 (default)
- Steady-state blocks: 300 (default)
- Stall timeout (no height advance): 60s
- Sample interval: 2s

Override with `IROHA_THROUGHPUT_WARMUP_BLOCKS`, `IROHA_THROUGHPUT_STEADY_BLOCKS`,
and `IROHA_THROUGHPUT_TARGET_BLOCKS`.

## Deterministic Load Recipe

Defaults used by the integration test:

- Peers: 7
- Tx type: `Log` instruction (INFO)
- Payload size: 512 bytes (`IROHA_THROUGHPUT_PAYLOAD_BYTES`)
- RNG seed: `0x49524f4841` (`IROHA_THROUGHPUT_RNG_SEED`)
- Submit batch: 512 (`IROHA_THROUGHPUT_SUBMIT_BATCH`)
- Submit parallelism: 128 (`IROHA_THROUGHPUT_PARALLELISM`)
- Queue soft limit: 20_000 (`IROHA_THROUGHPUT_QUEUE_SOFT_LIMIT`)
- Signed block and FASTPQ source limits: 1,024 inputs
- Signed block cadence: 100 ms

## Required Telemetry/Status Fields

### `/status`
- `blocks_non_empty`
- `queue_size`
- `txs_approved`
- `commit_time_ms`
- `sumeragi.tx_queue_depth`
- `sumeragi.tx_queue_capacity`
- `sumeragi.tx_queue_retained_bytes`
- `sumeragi.tx_queue_max_retained_bytes`
- `sumeragi.tx_queue_saturated`
- `sumeragi.tx_queue_saturated_by_count`
- `sumeragi.tx_queue_saturated_by_bytes`
- `sumeragi.tx_queue_saturated_by_age`
- `sumeragi.tx_queue_oldest_queued_age_ms`

### `/v1/sumeragi/status` (diagnostic projection)
- `view_change_install_total`
- `tx_queue_depth`
- `tx_queue_capacity`
- `tx_queue_retained_bytes`
- `tx_queue_max_retained_bytes`
- `tx_queue_saturated`
- `tx_queue_saturated_by_count`
- `tx_queue_saturated_by_bytes`
- `tx_queue_saturated_by_age`
- `tx_queue_oldest_queued_age_ms`
- `commit_qc.height`

### `/metrics` (Prometheus)
- `commit_time_ms_bucket`
- `commit_time_ms_sum`
- `commit_time_ms_count`

Use `/status` plus committed-height observations for pass/fail decisions. The
diagnostic projection supplements artifacts but does not override signed
consensus context.

## Running the Harness

Recommended wrapper:

```bash
scripts/run_localnet_throughput.sh --release --artifact-dir ./artifacts/localnet-throughput
```

For repeated local runs, add `--target-dir <dir>` to pin `CARGO_TARGET_DIR`.
When an `iroha3d` binary already exists under that target root, the wrapper now
reuses it and auto-sets `IROHA_TEST_SKIP_BUILD=1`; pass `--no-skip-build` to
force the legacy nested-build path.

Manual command:

```bash
IROHA_THROUGHPUT_ARTIFACT_DIR=./artifacts/localnet-throughput \
  cargo test -p integration_tests --release \
  --test consensus_and_da \
  sumeragi_localnet_smoke::permissioned_localnet_throughput_10k_tps \
  -- --ignored --exact --nocapture
```

NPoS run:

```bash
IROHA_THROUGHPUT_ARTIFACT_DIR=./artifacts/localnet-throughput \
  cargo test -p integration_tests --release \
  --test consensus_and_da \
  sumeragi_localnet_smoke::npos_localnet_throughput_10k_tps \
  -- --ignored --exact --nocapture
```

## Artifacts

When `IROHA_THROUGHPUT_ARTIFACT_DIR` is set, each run writes:

- `summary.json` (run metadata + computed metrics)
- `status_samples.json` (per-sample status/sumeragi snapshots)
- `metrics/*.prom` (raw Prometheus snapshots, warmup + steady)

## Report Template

Use this template for each run:

```
Run Metadata
- Run ID:
- Timestamp:
- Git SHA:
- Hardware (CPU/cores/RAM):
- OS:
- Command:
- Config fingerprint:
- Artifact dir:
- Metrics dir:
- Peer log paths:

Recipe
- Mode:
- Peers:
- Block/commit time:
- Block max tx:
- Payload bytes + RNG seed:
- Submit batch/parallelism:
- Queue soft limit:
- Warmup/steady blocks:

Results
- Submitted TPS:
- Committed TPS:
- Commit p95/p99 (ms):
- View-change rate (avg/max):
- Backpressure rate (avg/max):
- Queue saturation fraction:
- Notes:
```

## Transaction input roots

The proposer and validator stream ordered entrypoint hashes into a Merkle
frontier. Each set bit in the running leaf count represents one completed
subtree. Appending a leaf combines equal-sized subtrees like a binary carry.
Folding the remaining subtrees from right to left preserves the canonical
promotion of an unpaired node. Static validation does this on the caller
after admission workers finish. Merging a lane suffix also streams the
combined inputs once, computing exactly `n - 1` internal hashes for `n > 0`
inputs. Commitments still bind the actual leaf count. Inclusion proofs
retain the full tree.

The output producer validates every proposal commitment before borrowing
the input root. It retains that root through the same immutable input borrow.
The execution commitment also reuses the verified root and counts the actual
inputs after checking the output cache or the exact sealed body. A new
attachment must pass validation again. Under codec accounting the original
traversals still run at their original comparison points.

## Transfer digest work

For an admitted single native Ed25519 payment, the executor can prepare the
canonical FASTPQ digest before applying balances. The sender, recipient, asset
definition, amount and execution call hash determine that digest. The pipeline
pool hashes packed words first. State then applies balances, fees and triggers
in the original execution order. Execution and sealing each
compare the complete packed preimage before using the prepared digest. A miss
takes the ordinary CPU path. Sealing also compares the supplied digest against
the computed value and rejects a mismatch.

The planner sorts the eligible prefixes as pairs of words. In each contiguous
group, the first and last prefix determine the common path in a compressed
radix tree. The planner absorbs that path once and passes its sponge state
to the workers for each distinct next pair. Even when a group spans workers,
each distinct prefix of complete pairs costs one permutation for its last
pair. The call hash, delimiter and final padding stay in each row's suffix.

A preimage of `w` words costs `floor(w / 2) + 1` rate-two Poseidon
permutations in isolation. The last five words cover the call hash and byte
delimiter, leaving `floor((w - 5) / 2)` complete pairs eligible for sharing.
For example, a 24-word payment costs 13 permutations. If `g` such payments
share their first nine pairs, the group costs `9 + 4g` permutations regardless
of worker count. Across groups, count each distinct nonempty prefix of
eligible pairs once and add each row's suffix and padding cost.

Each width-three permutation evaluates the 57 partial rounds with a
scaled Cayley–Hamilton recurrence. The two coordinates outside the S-box
follow a linear system of order two. Eliminating them leaves a four-term
dot product that can be evaluated independently of the current fifth power.
Including the final change of coordinates, mixing takes 234 field products
and 60 Montgomery reductions, down from 289 and 173 with sparse matrix
multiplication. These counts exclude the unchanged S-boxes and full rounds.
The constants come from the selected BN254 parameters. Tests compare all
three coordinates against the dense permutation and check independent
hash vectors.

Payment authorization streams each canonical frame with its eight-byte
length delimiter. In ordinary execution the checksum pass measures the
length before the first write. This removes six counting passes per payment.
Encode and decode accounting scopes retain the separate length pass and
the original quota checks.

The quantity journal reserves physical parent backing before applying each
child. With sufficient headroom it doubles capacity, so 2,048 distinct payments
need 12 parent allocations. When the larger allocation is refused, it requests
the exact capacity required. Publishing one child inserts its row at the
sorted position. The resulting key order and complete effect commitments are
independent of allocation size. The optional tape counts the standalone frames
of newly appended effects and retains the measured byte total of its immutable
prefix. It measures the full statement separately.

Fee admission and fee charging each read the committed root scope once during
their respective fee calculations. Each reuses that scope while borrowing the
same World. The fee calculation checks the typed currency against the signed
NPoS XOR identity, or the protocol default on a global root without NPoS.
Private roots check the fee definition's ownership and the debit's data space.
Balance and supply checks borrow the numeric specification and total quantity
from the stored definition. These checks avoid copying display metadata or
resolving an alias for each movement and fee burn.

## Transfer execution costs

Ordinary storage children keep both checkpoint borrows from the start.
A first edit installs the touch set and cleanup guard before cloning a key.
An untouched child checks the parent and both cursors and confirms both
checkpoints remain deferred. Only then can it advance the applied count
without running the two empty rollback paths. Edited children retain
their cleanup and rollback guards.

The fee evidence check reads the current receipt head and encodes
the snapshot every time. When there are no records, the fixed sibling
path and key make the proof length depend only on the snapshot byte count
in the default layout. Reuse is disabled under codec limits.

Native state keys use account text. The formatter converts each 50-byte ID
in 32-bit words using Horner's rule in radix `105^4`. Each update fits in a
`u64` because its maximum is `105^4 × 2^32 − 1`. Four-digit groups preserve
internal zeros. Leading zero bytes retain their own zero digits. State paths
made of allowed printable ASCII take one syntax pass before the NFC check.

A single transfer resolves its borrowed balance inputs once for all journal
and tape passes over the same pre-state. The borrow ends before applying
the movement. The raw recorder and the resulting ordered witness bundles
each undergo full public transcript verification. Later checks on the
same immutable witness and inventory can reuse that result. A different
inventory, reconstructed wire or active codec budget causes a fresh check.
Current State, allocation ownership, write order and the D7 manifest remain
independently checked.

The signed identity calculation frames nested payload fields directly in
the buffer used for all three hashes. On an immutable slice of transfer
instructions, the AXT digest can frame each complete V1 entrypoint once
in 2 KiB of reusable storage. Its domain, count, ordered lengths and
complete wires include every signature and witness. Any miss discards
the partial digest and runs the ordinary bounded passes. This also
preserves the first refusal for mixed inputs and exhausted wire budgets.

Publication frames each event in the World vector. The event Merkle
tree separately hashes the bare bytes of each leaf. Each traversal
can stage a small data or time event in one reusable buffer. Larger
events stream through the original encoder. Neither digest authorizes
the other. Active work, count or decode limits retain ordinary encoding.

## Authenticated ordinary asset transfer gate

`native_payment_network::transfer_throughput` starts four permissioned validators using
signed benchmark block parameters. Before setup and again before starting the clock,
it polls each validator’s `/status/peers` until all four report three live remote
P2P connections. It records each count again at teardown. A connectivity timeout
occurs before the measured workload. Every offer is an independently signed
`Transfer::asset_quantity` paying one unit of the fee asset. The two release cases
cycle 128 disjoint funded payer/payee pairs or use the same 128 payers with one
shared payee. Genesis funds these accounts in four groups. Its signed funding policy
allows up to 64 implicit account creations per transaction. A paid setup transaction
restores ordinary account admission before measurement. The driver authenticates
its outcome and checks the restored policy on every validator before taking its
balance and supply snapshots. Each validator's local disk budget is 16 KiB per
scheduled transfer with a 1 GiB minimum. Its ordinary 35% Kura share allows
about 5,734 bytes per input. A certified 2,048-payment successor added
3,580,402 bytes to Kura, about 1,749 per input. Each case
precomputes the ordered input manifest and emits its SHA-256 commitment before
dispatch. HTTP batching preserves the individual signatures.

The schedule offers 20,400 transfers/s for 5 seconds of warmup and six consecutive
5-second measurement windows. Each window requires at least 100,000 authenticated
successful completions. The p95 for arrivals scheduled in the measurement windows
must be at most one second. Its clock starts at the original schedule time, including
any submitter delay, and stops after observing and authenticating the result.
This accounts for slow requests that delay later submissions.
[Gil Tene's explanation of scheduled-arrival latency](https://github.com/giltene/wrk2#readme)

A single observer checks each successor against independently pinned signed genesis,
matches each original signed carrier to its network output and verifies its paid
fee. It counts each offer once. The drain allows 30 seconds to reconcile outstanding
offers and contributes zero completions to the six windows. Missing offers, duplicate
execution, rejected receipts, and invalid proofs fail the gate. The report gives the
per-window counts of transfers dispatched, acknowledged in full HTTP batches,
acknowledged individually in partial batches, and authenticated successfully.
The partial count includes each HTTP 202 matched to its signed hash by the client.
Each stage uses its own observed clock. The report
also includes steady TPS, p95 and unresolved offers by scheduled arrival window.
After a failed run, each validator reports its final queue depth, retained bytes,
configured limits and saturation flags when operator diagnostics are available.
The p95 rank uses every steady arrival. It is unavailable if fewer than 95% of
those offers have authenticated successes by the deadline. Unresolved warmup
offers also fail the run. Per-block observations include
signed block creation time, elapsed observation time, input count, executed wire
bytes, proof fetch time, verifier time and the time to match exact signed inputs
and fee outcomes. After timing ends, the
gate reconciles all payer and recipient balances against their starting snapshots
and checks the burned fee supply on all four validators. Failed runs record each
validator’s terminal consensus status or status-read error before shutdown.

When more than one height is ready, the observer fetches and prepares up to
four consecutive candidates concurrently. A single ready height proceeds
immediately on the calling thread. Preparation checks the exact canonical
frame, execution commitments and candidate certificate. The observer admits
each height in order against the independently selected root, parent, schedule
and payload availability. A gap, failed check or expired original request
leaves that height unpublished. Later candidates in the batch are discarded.

Per-block timings separate HTTP fetch, independent preparation, waiting for
earlier heights, ordered admission and signed outcome matching. The reported
verification time adds preparation and admission. These times can overlap
across heights. The completion clock still runs through ordered authentication
and matching. For a single serial stage handling 2,048 payments per block,
20,000 payments/s allows 102.4 ms per block on average.

After strict decoding the portable reader can reuse unchanged fields of that
exact immutable frame to derive the certificate-free hash and proposal. A
merged proposal still reconstructs its original inputs and header. Both native
append and the portable reader check all proposal and output commitments
before reusing the input root with the observed leaf count. Enclosing codec
budgets retain their original traversals and refusal order.

Native history and parent-service readers also derive the proposal and
certificate-free execution identities while the source frame is available.
The history reader and the prepared parent reader use their strict
decoders' exact byte comparisons. The prepared reader holds the complete
charged input through the header and height check and moves the same
decoded graph into its reserved shell. A separately acquired block must
match the entire canonical frame, including the certificate, before either
measurement is used. The proposal retains
the first two length-prefixed fields and the execution retains the first
three. Norito emits each absent field and regenerates each header and
checksum. Only the proposal hash includes the Sumeragi payload domain.

These measurements stay with one immutable block. When the successor check
adopts the parent that the same attempt has already read, it can use both
measurements on that exact shared body. It still checks the storage owner,
slot, pool, State cut, root scope and parent linkage. An independent read
derives its own measurements from its original bytes. The measurements
confer no certificate or ancestry authority. The reader checks both
lengths and hashes at their original verification points. A missing or
different image, a lane merge, codec accounting or a tight archive limit
uses the ordinary encoder. Requests for the actual proposal still fund and
capture its bytes. The history walk releases the source buffer before
reserving the receipt slots and reads every original again on a new walk.

State measures the certificate-free frame while sealing the actual execution
outputs. Attachment validates the proposal, output leaves and cached Merkle
nodes. The original validated block carries that length and hash until its
first mutable borrow. Cloning the block discards the measurement. The recorder
also hashes the immutable witness during retention and binds that hash to the
output seal. A separately offered witness is hashed independently.

At commitment and again before certificate attachment, State checks the
measurement against its own seal and frozen limits. It rechecks the live
World delta, publication surface and source inventory. The commitment builder
borrows the verified block and original finality header together and rejects
certificates. Standalone commitments and calls under codec limits validate
the tree and stream the full frame.

After checking the captured witness, the executor moves the same execution through
certificate attachment into an immutable shared block. Kura can reuse the
measurement for that allocation when it checks the certified result preimage.
An independently staged block takes the ordinary wire validation path. A
successful fresh store records the checked identity on the staging slot while
it still holds the exact immutable block. Publication can use it when verifying
the State output seal and witness. Authorization keeps the shared block handle
through metadata finalization. A replacement graph, a missing measurement, an
active codec budget or an archive limit close to the measured length takes the
ordinary validation path. State still checks the durable header, certificate,
proposal, output tree and World delta before publication.

When reserving, opening or sealing the ordinary output plan, State validates the
proposal header against its actual entrypoints and auxiliary payloads. It can
use that checked header root on the same borrow at the input-root comparison.
Active codec scopes still charge the separate input traversal.

Run `cargo bench -p iroha_data_model --bench chain_wire -- chain_wire/block_identity`
to compare the original and revised hash traversals. The benchmark checks
the stored and executed identities against materialized canonical bytes
before timing. For a certified block without a lane merge the `receipt`
cases include strict decoding and compare both receipt identities with the
ordinary encoders. The default input is a checked-in history block. Set
the benchmark-only `IROHA_BENCH_SIGNED_BLOCK` to the absolute path of a
captured signed transfer block to measure a particular workload. Report
block size and input count alongside these component measurements.

For single submissions and ordered queue batches, State prepares the reader
notification records before taking the lane lifecycle lock. It acquires the
current view, validates routing and admits work under that lock. A busy view
releases the lock and delivers pending notifications before retrying. Only a
stable view can consume the submitted inputs. On success, rejection or unwind,
reader notifications run after the lock is released.

Queue admission tracks live charges by payer or sponsor asset, budget window
and spend lease. It checks each new charge against a fresh capacity quote.
Ordinary fees use the sum for that resource. If a decimal sum can approach
the signed mantissa limit when aligned to the maximum scale, the queue checks
the original holds in transaction-hash order. Releasing a hold retires its
charges from all three indexes. Publishing a new state generation releases
the exact certified fee holds under the admission fence. This prevents charging
a newly visible debited balance for those same pending fees during archival.

After genesis, ordered block execution can reuse decoded routing scope while the handshake
metadata bytes match. The first read of new bytes and reads under an active
codec budget run the original metadata decoder and validation.

Run the small functional trial with a matching local daemon and test binary.
For an intermediate comparison use `disjoint_pairs_diagnostic` and
`shared_recipient_diagnostic`. Both use 128 payers, the same six windows
and the one-second p95 limit. Each offers 204/s and requires 200/s, one
percent of the qualification rates. Passing these diagnostics leaves the
20,000 TPS target unverified.

These diagnostic runs enable JSON logging for the driver audit. The
`shared_recipient_full_load_phase_diagnostic` test enables the same audit
at the shared-recipient qualification load. For each validator, join locally
verified custody, durable votes, the queued commit certificate and the applied
block by instance, height and the full proposal hash. Each completed worker
call records its outcome and elapsed microseconds for execution, preparation,
Kura append or State publication. Include retries when attributing the elapsed
time. The gaps between calls can include scheduling, peer messages and durable
votes. A height can have multiple candidates across views.

To replay the timings, pass the directory containing each peer's
`run-*-stdout.log` to `python3 scripts/sumeragi_transfer_phases.py <network-dir>`.
The output retains peer identity, retries and incomplete candidates. The
authenticated-height line in the client log includes the candidate's
`core_hash` for joining validator timings to the paid-transfer count.

The release qualification cases use the same commands with `--release` on both builds
and `disjoint_pairs_20000_committed_tps` or `shared_recipient_20000_committed_tps`
in place of `four_validator_transfer_throughput_smoke`.

```bash
cargo iroha-fast -- build -p irohad --bin iroha3d --bin iroha_test_runtime_provider_broker \
  --features test-network-disposable-broker
TEST_NETWORK_BIN_IROHAD="$PWD/target/debug/iroha3d" \
  TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER="$PWD/target/debug/iroha_test_runtime_provider_broker" \
  IROHA_TEST_SKIP_BUILD=1 \
  cargo iroha-fast -- test -p integration_tests --test core_api \
  native_payment_network::transfer_throughput::four_validator_transfer_throughput_smoke \
  -- --exact --ignored --nocapture
```

Use both executables from `target/release` for a release run. Both submitters
and verifier need enough CPU on the shared host to keep up. A missed target here
measures observed client-to-authenticated-result performance of that entire setup.

## In-process pipeline benchmark

`integration_tests/examples/transfer_pipeline_bench.rs` measures the CPU one validator spends
in each phase of a block of independently signed, fee-paying transfers, and the serial
throughput ceiling that implies. It runs one validator's Core path in a single process on
`CertifiedTestChain`. There is no network, gossip, vote exchange or Core round. CPU time is
therefore comparable across host load; wall time is not.

The original signed genesis carries the `20k-transfers` block parameters (2,048 network inputs,
100 ms cadence) and the paid benchmark's root fee policy: a base fee of one unit of the
canonical fee asset, burned, with zero byte, instruction and gas rates. It registers and funds
128 payer/payee pairs derived from the seeds `transfer_throughput.rs` uses. The `disjoint`
workload has payer *i* pay payee *i*; the `shared` workload has all 128 payers pay payee 0.
Each block holds N signed `Transfer::asset_quantity` of one principal unit, each with a
one-unit Nexus fee limit. Payers rotate round-robin with increasing nonces. N defaults to
1, 64, 512 and 2,048, and every size runs for both workloads.

For every block the benchmark runs these phases in order:

| Phase | Work |
| --- | --- |
| `qc_probe` | The fixture's three BLS Commit signatures and aggregation for this height, over placeholder hashes. A measurement aid, subtracted from `prepare`. |
| `admission` | `AcceptedTransaction::accept_with_time_source` for each input: signature, limits and clock. Ingress work, reported but outside V and D. |
| `assemble` | The production payload assembler (`payload::assemble`) over the accepted inputs. The node's proposer additionally selects from the Queue, rechecks progress, captures the payload lease and reuses the worker's funded parent source. |
| `availability` | `author_proposal`: payload encoding and native RS16 availability authoring. |
| `execute` | The `StateExecutor` thread executes the available body: pre-execution block validation, then the input loop. |
| `prepare` | Commit certificate (fixture-signed) and certified preparation on the worker. |
| `append` | Durable Kura append on the calling thread. |
| `prepare_repeat` | The cached preparation that `publish` repeats. A measurement aid. |
| `publish` | State publication on the worker, then the fixture's canonical-history receipt readback. |
| `async_tail` | CPU of other threads after publication until every thread is idle. The calling thread's polling is excluded. |
| `readback` | A second `committed(height)`, timing the diagnostic receipt readback alone. |

Derived values: `prepare_net = prepare − qc_probe`; `publish_worker = publish − readback`
(approximate, because the second read can find warmer caches);
`V = assemble + availability + execute + qc_probe` (build start to certificate on one
validator, without network or vote latency); `D = prepare_net + append + publish_worker +
async_tail` (post-certificate preparation, durable append, publication and background work);
`block_path = V + D`. The serial ceiling is N divided by the `block_path` process CPU. The
summary also gives the ceiling with execution at its 50 µs/transfer budget (102.4 ms for 2,048
inputs). Admission is reported separately because ingress runs off the block path.

Each phase reports wall time, calling-thread CPU (`CLOCK_THREAD_CPUTIME_ID`), process CPU
(`CLOCK_PROCESS_CPUTIME_ID`) and, on macOS, per-thread CPU from Mach `thread_info`, grouped by
thread name. Process CPU includes every thread in the process, so a phase's process CPU is an
upper bound for its own work. Execution, preparation and publication run on the executor
thread; append and readback run on the calling thread. Other platforms report wall time only.
Each phase also reports the process's major and minor page faults. Each block records the
host's swap in use, free memory percentage and load. A block with at least 100 major faults
is flagged `PAGING`: on a swapping host, page-ins inflate CPU time as well as wall time.

After timing, the benchmark checks every block independently and panics on any mismatch:
every signed input appears exactly once and its signature verifies; every output succeeded
with a fee receipt for the input hash, height, fee asset, one unit, the payer's account and a
burn; the canonical-history readback has identical wire bytes, core hash and result; every
payer and payee balance, the fee supply after burns and the principal supply match an
independent ledger.

Build in release together with `iroha3d`, so feature unification matches the node:

```bash
cargo build --release -p irohad --bin iroha3d -p integration_tests --example transfer_pipeline_bench
target/release/examples/transfer_pipeline_bench --json bench.jsonl
```

Output is a table per block and a `JSON {...}` line per block (`"kind":"block"`), then a
summary table and a `"kind":"summary"` line. The summary gives the median per phase, size
and workload, least-squares fixed (ms per block) and marginal (µs per transfer) costs, V, D and
the ceilings. `--json PATH` appends the JSON lines to a file. `--help` lists the other flags.
No environment variable affects the result.

`--sample-dir DIR` runs `/usr/bin/sample` at a 10 ms interval during each selected phase of
the 2,048-input blocks and writes one call graph per phase. Sampling suspends the process, so
sampled runs are for attribution only. `scripts/transfer_pipeline_profile.py DIR` drops idle
stacks and attributes the remaining leaf samples to the deepest matching pipeline frame (fee
charging, transfer execution, quantity capture, events, Kura, ...) and to the leaf's mechanism
(allocation, copying, hashing, curve arithmetic, Norito, B-tree, ...). It also lists the top
self and inclusive frames. Inclusive shares overlap and do not predict the saving from removing
a frame.

`scripts/transfer_pipeline_ab.py --a BIN_A --b BIN_B [--pairs 7] [-- ARGS]` runs two prebuilt
benchmark binaries alternately, A then B and B then A, for at least seven pairs. For each
phase it reports the median and mean paired difference of the per-run median process CPU, the
relative change, how many pairs favoured each binary and the exact two-sided sign-test
p-value. Each run executes under `/usr/bin/time -l`. The report records its page faults and
swaps, together with the host's load, swap in use and free memory percentage before and after
the run. A run with at least 1,000 page faults is flagged `PAGING`.

The benchmark does not measure ingress, gossip, queue selection, vote exchange, peer
validation of a received block, or the network's finality. It bounds what one validator's
serial block path permits. A four-validator run still decides qualification.
