# Sumeragi Localnet Throughput Harness

The seven-validator `Log` regression measures approved transactions and consensus
latency. The four-validator payment benchmark measures successful, independently
signed asset transfers through authenticated finality against the 20,000 TPS
and one-second p95 targets. Both have explicit Kagami localnet profiles.

## Perf Profiles (Kagami Localnet)

For one-second blocks, generate a four-validator permissioned network with
`kagami localnet generate --peers 4 --perf-profile 20k-transfers-1s --out-dir ./transfer-1s`.
Genesis signs a 1,000 ms cadence, a 20,000-transaction limit and a matching
FASTPQ source policy with one pipeline trigger per event. At exactly one commit
per second every slot must produce a successful transfer to sustain 20,000 TPS.
The 50 µs/transfer allowance is the **whole** second divided by 20,000. If
other serial stages cost `d` ms per block, execution has at most
`(1,000 − d) / 20` µs per transfer. The proposer can have a shorter execution
budget. The four-validator defaults use a 2,000 ms base view timeout and
a 4,000 ms execution ceiling. The fresh proposal hint is the smaller of
the ceiling and one quarter of the base timeout, or 500 ms. A full block
therefore has **25 µs per transfer** before the local sizing rule reduces
the next estimate. Check the proposal and executed wire sizes separately, including
the 32 MiB block limit for authenticated finality proofs.

Both transfer profiles set two node memory limits for their load.
`kura.transaction_history_bytes` is 2 GiB. The node keeps the hash of every
committed transaction in memory (about 217 bytes each) and releases none, so
the default 256 MiB is used up after about 62 full blocks and the next block
cannot execute. 2 GiB lasts about 490 full blocks, or eight minutes at 20,000
transfers per second. `kura.blocks_in_memory` is 64: a full block takes about
62 MiB in its decoded form, and the default of 1,024 blocks would take about
62 GiB for each validator. Neither value makes a longer run possible; that
needs the durable membership history (`crates/iroha_core/src/kura/membership_storage.md`).

For short blocks, generate a four-validator permissioned network with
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

For a fresh proposal the native proposer sizes optional queue work using
the execution-time hint in Sumeragi §9.1. Publication has priority. Fresh
selection waits for the applied parent and completion of pending publication.
In a replacement view, or while this worker retains competing execution work,
the proposer can back off but does not probe for growth.

The local cold limit is one input per two milliseconds of hint, clamped to
1–256 inputs. With the default 500 ms hint it starts at 250. An affordable
readiness singleton leaves this ceiling intact. For a 1–3 ms hint the cold
ceiling itself is one, so with demand and measured spare time the worker
can probe two inputs. A first affordable multi-input
rotation seeds the limit from the total observed service rate, at least the
largest size served but bounded by the greater of the cold limit and twice
that size. Only complete queue-only speculative executions contribute, including
work as a follower. A selection consumes its observations once.

With hint `B`, a rotation of `k` observations serving `N` inputs in time
`T` supports `floor(N × B / T)` inputs, with a minimum of one. A sample
taking at least twice the hint immediately limits proposals to the rate of
the slowest sample or the current cap, whichever is smaller. An aggregate
overrun also prevents growth. If every attempt at the largest size misses
the hint, its fastest rate and the aggregate rate both constrain the cap.
With backlog and no competing work, the worker can then adopt a size
two other executions in that rotation served within budget. Every miss
bounds growth by its own rate. When the rotation exceeds eight observations,
every evicted call must have met the hint. The retained history must include
two positive-duration successes and the latest must have served more than
the current cap in less than the hint. Recovery is bounded by the latest
batch and by the rate obtained by charging its entire duration to the
old cap. A longer rotation permits no extra probe on this evidence.

After at least 16 positive-duration calls, a follower may have served
twice its stale proposal limit throughout the last eight calls. In the
larger-miss case it may confirm that doubling when every earlier call
finished below the hint, the last eight averaged below the hint, at least
one of those eight took less than three quarters of the hint and both
latest calls finished below it. Demand, competing work, aggregate pressure
and each missed rate still constrain the result. None of this evidence
can be reused on the next turn.

A rotating leader can repeatedly see two affordable executions at its own
cap followed by a larger miss. If the second largest affordable size equals
the learned cap and the rotation has spare time, two positive-duration
multi-input samples at or above the cap and strictly below the hint can
support a probe. Take the smaller of their second highest rate and every
missed rate. Add one eighth of the positive headroom above the cap,
rounded down and limited to one eighth of the cap. The aggregate, largest
batch and recent saturation ceilings still apply. A cold start, competing
work or an overrun at twice the hint precludes this probe.

A warm rotation with spare aggregate time and a larger miss can also
confirm a size across turns. This needs backlog, no competing work and
two positive-duration multi-input samples at or above the cap and below
the hint in this rotation. Take the smaller of the largest such size and
the largest earlier size served in positive time below the hint in the
eight-sample history. Cap this adoption by twice the current limit, the
second highest current qualifying rate and every earlier rate at or over
the hint. It can improve on the ordinary probe but supplies no additional
probe headroom. All current miss, aggregate, recent pressure and slowdown
bounds still apply.

Small first batches can make setup look like a high per-input cost. For
the first multi-input estimate under backlog, the worker can also use the
fastest singleton duration `s` in its eight-sample history. This approximates
setup plus one input. The remaining `N − k` inputs took `T − k × s`, giving
an estimate of `1 + floor((N − k) × (B − s) / (T − k × s))`. This estimate
can raise the initial rate only up to twice the largest served batch. It
requires a nonzero `s < B`, more than half the elapsed time left after
subtracting `k × s`, every current sample below the hint and demand above
the cold limit. Replacement and competing work still prevent a probe.

For a healthy rotation with more pending work than the learned cap, a full
batch or repeated follower service can justify growth from the aggregate
rate. The proposer also fits `elapsed = F + m × inputs` to its last eight
samples. It needs at least five multi-input observations and at least as many
unequal-size pairs. It takes the upper median pairwise slope (Theil–Sen),
clipped at zero and rounded up in nanoseconds, then the upper median residual.
Clipping `F` to the shortest fitted and current duration gives `f`. The
setup-adjusted estimate is `floor(N × (B − f) / (T − k × f))`. With positive
measured variable work and slope, the proposer also projects capacity using
`m` and the greater of `F` and the current mean residual. These estimates
can support a probe only with remaining time in the rotation. If at least
two multi-input samples in the history missed the hint at sizes no larger
than the aggregate rate supports, a single fast run may overstate headroom.
In that case the fit can exceed the aggregate rate only up to the second
highest rate from multi-input samples with positive duration below the hint.
The same restriction applies when all eight samples are multi-input
batches taking at least three quarters of the hint and two misses fall
at or below the proposed fit. This catches nearly flat slopes that would
otherwise extrapolate across repeated misses above the aggregate estimate.
If the fitted size reaches a recent multi-input sample that took more than
125% of the hint, the fitted projection is also capped at 125% of the
aggregate rate. Both bounds preserve the directly observed aggregate rate.

The last three multi-input services can identify a recent cost change.
In increasing batch-size order, both elapsed time and size must strictly
increase. Round each adjacent slope up to nanoseconds per input. The
larger slope `m` must be at most 9/8 of the smaller. If the full fit lacks
observations and the rotation and all three services met the hint, use
the largest observed batch `n` and duration `t` to probe up to
`n + floor((B − t) / m)` under the growth bounds below. With a learned
cap and a miss below twice the hint, two saturated observations can
reduce the next size further toward `n − ceil((t − B) / m)`, by at most
one additional halving. A remembered miss at the very next count
suppresses an unsupported rounding-only increment above a multi-input cap.

A probe can at most double its starting size or the largest batch in the
rotation, whichever is smaller. The starting size is the learned cap.
When the last rotation fits in the eight-sample history and every batch
met the hint, the worker can first adopt a size two executions actually
served, up to twice the learned cap. Any growth beyond twice that old cap
must stay within the largest size already served on this worker. This
allows at most two doubling steps, even after many follower executions.

To damp alternating fast and slow service, the worker considers the last
four observations with sizes from the probe's starting size to twice that
size, excluding singletons. If at least two of these reached or exceeded
the hint, their second-lowest rate limits growth. Two consecutive multi-input
batches below the hint release this bound.

For a single service at the old cap the worker also checks for a continuing
slowdown. The last three service rates must strictly decline, their durations
must stay within one eighth of the hint, and each count must equal the preceding
count or decrease by no more than 20%. The worker then caps the estimate
at the most recent rate minus the most recent drop, with that deduction
limited to one eighth of the latest rate.

Mandatory merged inputs take priority. A continuous sequence of merges
would never supply a queue-only observation. When the merges consume the
entire local estimate, the worker allows one additional queue slot for
that selection. The committed transaction and FASTPQ caps, available
bytes and eligibility checks can still leave zero usable slots. This
allowance never raises the estimate for the next turn.
Every validator still executes and validates each received block under the
committed limits. Benchmark results should report actual signed block sizes
alongside elapsed service time and the number of superseded proposals.
If even one input takes longer than the hint, the fresh optional input count
can stay at one. Per-block preparation and publication then recur for every
payment. Report steady-window completions together with the number of payments
scheduled in those windows that reached authenticated finality by the drain.

The `10k-permissioned` and `10k-npos` presets use the same reservation formula
with 1,024 signed inputs per 100 ms, for a nominal 10,240 inputs per second.
The proposer captures up to 4,096 queue identities for small blocks. For larger
blocks the scan grows with usable input slots up to 32,768. The global
proposer applies the local execution hint and reserves merged transactions
before sizing the window. If the remaining FIFO suffix is shorter than the
available slots, it adds distinct entries from the front in admission order,
within the scan ceiling. Only the original suffix advances the retry cursor.
The lease has the same hard ceiling. For an entire window of external
single asset transfers under an unmetered codec root, the proposer initially
checks one identity per usable slot, up to the captured window length.
Skips resume the same window in groups of up to 256 identities. The handle
buffer still reserves space for the first refill before eligibility checks.
Each group of at most 256 checks the original admission incarnations under
the Queue mutation fence and releases it before routing. Mixed windows
retain the full scan, including ballot, exemption and newest keepalive
selection. Expiry, replay, byte budgets and committed input policies
still govern selection. Shared handles carry the selected inputs through
lease capture. The owning block builder copies the accepted inputs.
Torii checks the incoming count and minimum retained bytes against the
ordinary queue. Once the resident ledger is installed, these checks and
ordinary watch updates can use its counters without walking the FIFO.
Rich status, telemetry and enabled diagnostic snapshots still read age.
The precheck grants no capacity. Enqueue initializes or checks the ledger
and admits the exact resident charge under one writer lock, then unlocks
before publishing the watch. Ballot capacity remains separate.

The inbound worker borrows each routing plan from the retained message.
The queue can reuse a peer frame digest only for the same immutable byte
allocation. A different allocation requires hashing the accepted frame
again, even when the bytes compare equal. Admission, signature verification,
replay and routing checks use their original inputs.

When retiring a committed batch, the queue retains at most one unmetered
Norito JSON encoding of a lane headroom warning. Every removal updates the
indexes, reservations, gauges and counters in order. Each warning still reads
the current snapshot and dispatches separately. All fields must match for
reuse. A changed snapshot or a metered call encodes the complete payload.
Failed encodings are reported and never retained.

Transaction gossip stores a single peer ID and expiry on the first changed
key of each target batch. Every marker, including a replaced one awaiting
its turn, still occupies one ring position against the receive budget.
Expiry looks up the peer once per group and checks the latest expiry of
each key independently. An extended frame keeps the surviving keys in
order, placing the group header on the first survivor. The same frame
sizes and ticks govern resends and the same peer and hash pairs remain
suppressed.

Transaction gossip can select 500 queue entries per poll. Kagami and the
payment harness take both transfer profiles' settings from
`benchmark_paid_transfer_gossip`. It fits the five batches of a short block
into half the 100 ms cadence, leaving equal headroom for repair, so it polls
every 10 ms and resends after 10 polls. That is 50,000 candidate slots per
second before frame caps, retries and fanout. The one-second profile needs
40 batches. It polls every 12 ms and resends after nine polls.
The 10k profiles poll every
33 ms (three batches) and resend after four polls. Resends wait at least
100 ms and target selection reshuffles every 100 ms. These limits describe
queue selection; neither the timer nor the candidate slots measure remote
queue acceptance. Successful relay also depends on usable frame bytes, peer
backpressure and the share of new entries in each batch. An earlier pilot
measured a 23.77 ms median interval between empty dispatches at a 20 ms
setting, so the delivered poll rate can fall short of the configured one.
The payment harness submits through one asynchronous stream per validator
with up to 100 requests in flight per validator. The short-block qualification
uses 51 transfers per request and the one-second diagnostic uses 50.
The seven-validator `Log` harness uses this 10k profile and measures approved
transactions. The four-validator transfer harness below measures authenticated
payments and reconciles fee receipts and balances. The ordinary localnet
continues to use its bootstrap FASTPQ allowance of 11 inputs and a one-second
default cadence. FASTPQ and execution-output capacity are immutable after genesis.

## Seven-validator consensus thresholds

The test fails when the steady-state window exceeds one of these limits. The
view-change rate is a per-peer maximum. Nothing compares the measured rate with
the 10,000 transactions per second in the test names: the rate is a measurement,
not a gate.

| Mode | Commit p95 (ms) | Commit p99 (ms) | View-change rate (per sec) | Queue saturation fraction |
| ---- | -------------- | -------------- | -------------------------- | ------------------------- |
| Permissioned | <= 1500 | <= 2000 | <= 0.10 | <= 0.20 |
| NPoS | <= 2000 | <= 3000 | <= 0.20 | <= 0.30 |

Override via environment variables:
`IROHA_THROUGHPUT_SLO_P95_MS`, `IROHA_THROUGHPUT_SLO_P99_MS`,
`IROHA_THROUGHPUT_SLO_VIEW_CHANGE_RATE`, `IROHA_THROUGHPUT_SLO_QUEUE_SAT_FRAC`.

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

The wrapper builds `iroha3d` in the selected profile with Cargo, which rebuilds it
when a source changed, and passes that path to the test. A
`TEST_NETWORK_BIN_IROHAD` set by the caller is measured as it is; the wrapper
reports that its profile and sources were not checked. It sets
`IROHA_TEST_REQUIRE_NETWORK=1`, so refused sockets fail the run, prints the
measured rates and fails when the test printed none. Add `--target-dir <dir>` to
pin `CARGO_TARGET_DIR` for repeated runs.

Manual command, after building the release `iroha3d`:

```bash
IROHA_TEST_REQUIRE_NETWORK=1 \
  TEST_NETWORK_BIN_IROHAD="$PWD/target/release/iroha3d" \
  IROHA_THROUGHPUT_ARTIFACT_DIR=./artifacts/localnet-throughput \
  cargo test -p integration_tests --release \
  --test consensus_and_da \
  sumeragi_localnet_smoke::permissioned_localnet_throughput_10k_tps \
  -- --ignored --exact --nocapture
```

NPoS run:

```bash
IROHA_TEST_REQUIRE_NETWORK=1 \
  TEST_NETWORK_BIN_IROHAD="$PWD/target/release/iroha3d" \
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

An exclusive `OutputProposal` holds the signed payload from the first
commitment check through reservation, production and attachment. It lends
only shared references. For entirely external inputs, a successful check at
an unmetered codec root with no ambient decode flags covers later checks in
that same context on that borrow. Other input kinds retain each traversal.
In particular a sealed reveal re-encodes its signed transaction under the
current instruction registry on every outer hash. Every nested or metered check
runs at its original position. Consuming the owner ends reuse before
returning mutable access. A new attachment validates afresh.

After checking rows, transcripts, policy and byte limits, the scheduler
can build the tree for at least 256 simple successful network rows in its
retained breadth-first allocation. Each worker hashes the original row
at its index. A level completes before its parents read adjacent pairs.
Padding, promotion, retained capacity and the canonical tree match serial
collection. Worker codec scopes or unavailable resources keep the serial
traversal. The scheduler can run only the supplied job. The wire check
still validates every internal node.

For a batch of signed inputs, the preparation workers derive replay
identities on a local evidence miss only after the block's input gate has
covered that exact envelope. Each result stays with its original input.
The caller looks up committed heights in order, including the separate
carrier lookup for a reveal. Held refusals have no prepared owner.
Serial preparation leaves misses lazy, and active codec budgets keep
the work on the caller's thread.

Signed duplicate detection borrows the covered envelope hashes in a
preallocated membership index. The caller checks inputs in block order
and drops the index before building the entrypoint root.

## Network admission after block-start effects

The ordered executor repeats envelope admission against the actual block-start
network, clock drift, transaction limits, policy and carrier time. For at least
64 ordinary signed instruction inputs with no attachments or metadata, one
receipt per input and multiple workers, the pipeline pool checks immutable
envelopes into the already reserved source slots. Only the exact matching
signature receipt can save signature verification. A missing receipt vector,
genesis, a mixed entrypoint kind or an active caller codec budget keeps this
pass serial. A worker with a codec budget leaves its slot for the caller.

A successful frozen slot carries a borrow of the exact admitted entrypoint.
The block owns the source and its validation clock throughout execution.
This avoids reserving an owned transaction variant and six queue caches
per input. The serial owner takes each verdict once and checks the input
against its authenticated projection before executing it. Only genesis
reserves a separate vector of authenticated capabilities. Each capability
retains its original input ordinal, authority checks and signature validation.
The executor checks that the vector covers the entire genesis input set
and is absent from every successor before freezing execution order.

The caller visits the slots in source order. It checks the original physical
route first and propagates a local refusal before the creation-time and fraud
checks at that position. It installs routes and freezes reveal and quarantine
order only under the same checks as serial admission. No worker can authorize
a balance change, produce an output or commit a failed admission.

The producer reserves room for every possible output and a completion bit
for every Network input before execution. Consecutive results append directly
to their reserved positions. A reveal that runs ahead of an earlier input
leaves private placeholders in the skipped positions until their own inputs
resolve. Every invocation still owns its exact bounded terminal before any
business effects. No unresolved position may enter Pipeline, Time or sealing.

## Transfer digest work

For an admitted single native Ed25519 payment, the executor can prepare the
canonical FASTPQ digest before applying balances. The sender, recipient, asset
definition, amount and execution call hash determine that digest. The pipeline
pool hashes packed words. For an unmetered block in original input order with
at least 64 inputs and multiple workers, a first sorted run covers the
observation prefix (half the inputs rounded down, up to 128). Unless State
is observing repeated payments, it also covers one complete 1,024-input
window per 6,144 inputs. State executes the corresponding inputs in order
while workers hash and sort the remaining packed rows. State computes the
lead windows’ numerical commitments locally, including any resumed scan.
This avoids queuing synchronous work behind the remaining digests. Later
windows use the pool again. Eligibility filtering only moves a row earlier. The second run
stays private until the scoped join. A failed prefix still joins and drops
the second run. No State handle crosses threads. Shorter or reordered blocks
use one run. State applies balances, fees and triggers in the original order. Execution and sealing each
compare the complete packed preimage before using the prepared digest. A miss
takes the ordinary CPU path. Sealing also compares the supplied digest against
the computed value and rejects a mismatch.
For at least 256 transcript bundles and two pipeline workers, the seal can
verify prepared singletons in batches of up to 64 under an unmetered compact
codec. Each worker checks the call, live delta and supplied digest. Any miss
returns the entire map to ordered validation, preserving the first error and
the original handling of missing digests.

For a complete payment block of at least 256 inputs, State can pack both runs
while workers prepare the inputs during validation. The pool then hashes them
in batches of 64 rows during the remaining checks. The plan stays invisible
until execution confirms the same complete call sequence. State then finishes
the batches of the lead that no worker has claimed, and the rest before the
later windows. Another sequence, an unsupported input or a refused reservation
drops the plan and its charge before the ordinary path reserves any scratch.

For a recurring payer the charged account row can retain one compact Norito
prefix up to the call hash, including the partial last word. Reuse requires
the same source, destination, asset definition, unsigned 64-bit mantissa and
scale. Each use appends the actual call hash and delimiter. The original
packer handles other layouts, metered or nested calls and different fields.
The prefix contains no balance, authorization, transaction result or receipt.

The executing World block lends one empty packing buffer to each
transaction in turn. Singleton transfer preparation rebuilds the entire
live preimage including the call and delimiter before the existing exact
lookup. A miss uses the same scalar digest. The buffer returns empty,
retaining at most 40 words (320 bytes). An oversized allocation or an
unwinding packer leaves the block with an empty, unallocated slot. Apply
and rollback preserve the original source, quota and witness boundaries.

Preparation covers up to 32,768 eligible inputs within a separate 16 MiB
process-wide scratch pool. A plan requests at most the available number of
complete rows. Its backing still needs an exact allocation charge. Under
contention, uncovered calls use the same scalar calculation at execution
and sealing. Neither the plan nor its allocation can authorize a transfer.

Within each run the planner sorts the eligible prefixes as pairs of words. In each contiguous
group, the first and last prefix determine the common path in a compressed
radix tree. The planner absorbs that path once and passes its sponge state
to the workers for each distinct next pair. Even when a group spans workers,
each distinct prefix of complete pairs costs one permutation for its last
pair. The call hash, delimiter and final padding stay in each row's suffix.

For runs of at least 128 rows the planner can keep the rows in prefix
order and index calls in the same scratch budget. A two-byte prefix
chooses a starting slot. Each lookup checks the full call and the packed
preimage. Duplicate calls, more than 48 probes or unavailable index
storage select a full call sort and binary search for that run.

A preimage of `w` words costs `floor(w / 2) + 1` rate-two Poseidon
permutations in isolation. The last five words cover the call hash and byte
delimiter, leaving `floor((w - 5) / 2)` complete pairs eligible for sharing.
For example, a 24-word payment costs 13 permutations. If `g` such payments
in one run share their first nine pairs, the group costs `9 + 4g` permutations regardless
of worker count. Across groups, count each distinct nonempty prefix of
eligible pairs once per run and add each row's suffix and padding cost.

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

The 55 four-term recurrence steps and the 24 full-round matrix rows
have fixed coefficients. For radix `B = 2^64` and scalar modulus `q`,
expand each ordinary coefficient `a` once into four integers
`a B^(j+2) mod q` for `j = 0..3`. Multiplying these by the respective
limbs of the Montgomery input `x` gives a sum congruent to `a x B²`.
The four products sum to less than `4 q B < B^5`. Two low-limb
cancellations recover the Montgomery dot product. The weights add 21,984
bytes to the fixed parameters and save 158 cancellation steps per
width-three permutation.

The partial rounds keep the scaled first coordinate with its S-box
constant already added. For scaled shifts `s_i` and coefficients `a, b`
on the current and previous coordinates, the row gains a bias
`s_(i+1) − a s_i − b s_(i−1)`. Set the final shift to zero and remove
the penultimate shift in the exit matrix offsets. Store the bias times
`B²` modulo `q` in Montgomery form. These biases and the three initial
shifts replace 57 shifts at a net cost of 32 bytes. Even with this bias
the six-limb sum is below `(16B + 1)q`, leaving less than `1.01q`
after both cancellations.

The fifth power uses two symmetric squares. Each forms four diagonal
products and doubles six cross products. For a square `T` with low words
`t0, t1, t2`, set `R = B^4` and `K_i = B^(-i) mod q`. Then
`floor(T/B^3) + t0 K_3 + t1 K_2 + t2 K_1` is congruent to
`T/B^3` modulo the BN254 scalar modulus `q`. The three products are
independent. One Montgomery step cancels the last low word. For input
below `c q`, the output is below `(0.19 c^2 + 3.05) q` since
`q/R < 0.19` and `sum(K_i) < 2.05 q`. The two outputs are below
`3.24 q` and `5.05 q < R`.

For the final product `P` of the fourth power and original input, fold
its low words `p0, p1` into `floor(P/B²) + p0 K_2 + p1 K_1`. This is
below `(5.05 · 0.19 + 2/B) q B² < 0.96 q B²`. Two cancellations leave
a fifth power below `1.96q`, saving two steps for each of 81 S-boxes.
In each affine step the sum is below `3q < R`, so two conditional
subtractions normalize the next input. The two saved fifth powers feed
only limb weights until the final change of coordinates, where both
are normalized. The loop and its entry and exit together save 107
conditional subtractions per permutation.

For ordinary payment authorization, each frame that fits in 1 KiB supplies
its own eight-byte length delimiter. The quota includes the frame before
any bytes reach the digest. Larger frames use the streaming checksum pass.
FASTPQ source entries and effect hashes can also consume complete frames
from bounded scratch. Bare witness and intent hashes retain their own
projections. Encode and decode accounting scopes preserve the original
traversals and refusal order.

For a signed transaction containing a single concrete transfer, admission,
execution and the direct receipt can share one successful measurement of
the payload and authority witness. The byte count belongs to one immutable
borrow during one execution attempt. A new or missing instruction wire ID
requires a fresh measurement. Metered or nested encodings still
perform the full measurement. Each stage checks the current fee rules,
and the receipt validates its owner and billed byte count. A retry starts
with a fresh measurement.

The fee and FX registries and the block gas limit have fixed parameter
identifiers. Readers reuse those names and look up each value in the current
transaction or block. A missing, replaced or malformed value and any decode
refusal remain observable on that read.

Sibling transactions on a thread can reuse the most recent complete block
header hash after comparing every field. The public reserve digest retains
up to 256 full asset identifiers and digests in a 32 KiB per-thread budget.
Each lookup probes at most eight entries and requires complete key equality.
A hit still requires the live custody and uniqueness checks. Both optimizations require
an unmetered encoding root. Wallet reserve keys can encode the same asset
frame in a 256-byte buffer. Direct SoraFS operations check the instruction
type before encoding a pair of instructions for equality when unmetered.
A matching type still requires complete equality with the signed instruction.

For digest-keyed asset UID, enrollment and retail fee records, the first visible key
at or above the namespace prefix determines whether the namespace is empty.
String ordering makes all keys with that prefix contiguous. Each lookup
checks the current overlay's extrema first. If neither edge decides the
answer, the original lower bound locates the first possible match. If any
exist, execution still constructs and reads the exact canonical key. Retry
validation checks each recorded read in order, including absences. Custody
checks skip iterator construction only for empty live escrow, lease or
route tables. Even a closed escrow still blocks an ordinary debit.
For one movement, UID accounting keeps temporary rows inline after
reserving both original layouts. Comparing the two live asset keys once
gives their sorted slots for both the debit and credit. An exact self-transfer
uses the same slot twice, in that order. Both policy reads, holding limits,
calendar updates and the consumption check still run. Multiple legs use
the charged buffers and resolve each port in the shared sorted key set.

The quantity journal reserves physical parent backing before applying each
child. With sufficient headroom it doubles capacity, so 2,048 distinct payments
need 12 parent allocations. When the larger allocation is refused, it requests
the exact capacity required. At 128 or more network inputs an empty journal
can append directly into that backing. A scratch table holds one-based
positions and checks the complete key on every lookup. The table holds at
most 65,536 slots and stays at most half full. At freeze, the same table
holds a key-sorted permutation. Each cycle of length `k` requires
`k − 1` swaps without allocating or cloning any retained payload.

When the table reaches its limit or a probe exceeds 48 slots, the journal
orders all existing entries before inserting the new key. From then on, or
when no scratch table was admitted, it maintains three sorted runs.
New rows enter a short tail. After roughly `t` insertions it merges into
the middle run, which merges into the prefix after roughly `t²` insertions.
With spare backing, amortized row movement scales as `O(t + n/t²)` for `n`
rows. The implementation rounds the cube root up to a power of two with
a minimum of 16. Exact-capacity merges use rotations or an in-place sort.
Freezing restores a single key order on the original backing, independent
of allocation size. The optional tape counts the standalone frames
of newly appended effects and retains the measured byte total of its immutable
prefix. It measures the full statement separately.

During one signed execution, unmetered fee reads can share a validated
global scope while the exact current parameter version owns the captured
rate schedule. A whole fee representable as `u64` can be reused for the
same billed bytes, instruction count and gas. A changed parameter owner,
a private root or scoped accounting requires the full lookup. Each admission
checks funding. Each currency lookup checks the current NPoS XOR identity
or the protocol default on a global root without NPoS.

For a fresh batch, Torii can check for absence in the membership view
already held under the queue admission fence. Its publication sequence
must still match the even sequence captured with that view. An unexpired
hit, an in-progress publication or a changed sequence moves the input out
of the batch for a separate current replay check after releasing the fence.
An input containing any explicit threshold-key lifecycle instruction also
leaves the shared admission during preflight and dispatch. Its separate
checks authenticate the certificate and reject malformed or mixed envelopes.
This avoids waiting for a second reader while a writer needs that fence.

Torii can transfer the completed preflight worker's single compute permit to
the first local dispatch on that same limiter. A separate entry, remote
await or subsequent run receives no such permit. The original admission
deadline and per-entry outcomes still apply.

Within one ingress batch an unmetered first read can reuse one successful
root-scope decode for byte-identical metadata. Metered quotes retain their
original charge. Each input still runs its own routing, fee and reservation
checks. Each successful enqueue emits its own notification after unlocking.
Private roots check the fee definition's ownership and the debit's data space.
Balance, supply, issuer policy and scope checks borrow the stored definition in the current
overlay. They still reject conflicting home assignments and follow changes
and rollbacks without copying display metadata or resolving an alias.

Funding checks hold the two possible fee components inline. Charges against
the same scoped asset share one checked total. Distinct balances are checked
in asset order to preserve the first refusal. Queue quotes and gas rejection
tails still materialize the required reservation maps.

Direct authority admission borrows the charge and the currently spendable
balance from the active World overlay. Combining charges, deducting a
reserve and exporting a quote still produce owned quantities. Settlement
checks the actual debit against the signed asset and amount limit again.
For a single unsponsored Nexus debit, execution checks the signed limit
and live custody floor directly. A fully funded debit needs no reservation
quote or gas rejection tail. A funding shortfall still goes through the
applicable eligibility checks. A flat schedule uses the canonical base
amount after checking the byte and instruction counts.

For the four nonnegative Nexus fee terms, settlement can align the rates
to their greatest decimal scale and evaluate the dot product with counts
`[1, bytes, instructions, gas]` in checked `u128` arithmetic. Every partial
sum is at most the final aligned sum. If any step does not fit, the ordered
decimal operations determine the result and the first refusal. The final
quantity uses the canonical trailing-zero rules. Signed fee caps compare
mantissas directly at equal scales. At different scales the same checked
alignment is exact, with full-width comparison on overflow.

For an asset transfer outside codec accounting, the effect byte budget counts
the complete V1 instruction through its serializer. Only a successful count
within the remaining allowance advances the counter. A miss runs the bounded
writer to preserve the first refusal. Even an empty rejection tail goes
through the source entry frame check.

For public, unsponsored charges outside codec accounting, a thread may retain
the display text of up to 256 payer IDs and one asset. A hit requires the
complete ID in the same network and chain discriminant. Settlement still
checks the live fee policy, payer, balance, supply and burn on each input.

## Transfer execution costs

In the width-three payment digest, each full Poseidon round passes the
three fifth powers directly to the weighted matrix rows. The representatives
fit in four words, and the row bound accepts every four-word input. Only
the three output residues require normalization. This removes three
intermediate reductions per full round and keeps the canonical field result.

For partial-round sums below `3q`, the high limb selects the multiple of
the field modulus to subtract. A tie with the high limb of `q` or `2q`
uses both full comparisons. A packed 64-bit word enters Montgomery form
by multiplying by `B⁵ mod q` and cancelling one low limb for `B = 2⁶⁴`.
The result represents the word times `B⁴ mod q`.

Outside metered codec scopes, the BLS and Ed25519 batch passes use the
authority's curve only to skip impossible members. Each candidate must
still pass the full pre-signature checks before key use. For at least
128 inputs, the pipeline pool can prepare Ed25519 candidates in one
indexed pass. The caller compacts eligible positions in input order and
prepares positions whose workers had active codec scopes. Metered calls
and scratch allocation misses keep the serial checks.

For a multi-group block, workers can order missing Ed25519 equations by
public key to reuse fixed-base tables for interleaved signers. Each job borrows
only its original proof slot. Complete batch checks, input order, bisection
and the first refusal remain on the original groups. Short runs and failed
scratch reservations keep the original parallel walk.

The driver can start these equations as soon as the block gate covers every
input of an ordinary payment proposal, before the second wire comparison. The
pass that prepares the identities also returns each payload hash. The jobs
own a copy of every key, hash and signature, in batches of at least 64
equations per key where possible. A fixed process-wide budget admits the
copies and the proofs of a whole proposal before any worker starts. Without
it nothing starts early. State goes on with the remaining checks and
reads each verdict at its original position. A proof is evidence only: the
ordered groups match its key, message and signature again and verify whatever
is missing. An earlier refusal cancels the batches that have not started. A
held refusal, merged entrypoints, a metered codec scope or a block within one
signature group starts nothing early.

For runs of at least eight missing equations with the same key, a worker
tries to reserve a temporary table. If it cannot, the worker uses direct
multiplication. Each equation still derives its own challenge
and computes its own point. Groups of up to sixteen points share a field
inversion when converting projective coordinates to canonical encodings.
The product of their nonzero Z coordinates has an inverse. Multiplying
that inverse by the other factors gives each individual reciprocal.
Padding contributes Z = 1 and has no output. Only the matching canonical
encoding of an individual point can create its evidence.

For a Torii batch the latest ordinary queue watch can suppress insertion of
new local signature records while saturated. A hit still requires the
same node, policy and exact signed identities. A miss still requires the
same individual equation and batch checks. This snapshot never determines
a verdict, a route or queue admission. If pressure clears before dispatch,
a newly accepted input may require another verification at block time.

The individual Ed25519 verifier keeps 64 public keys per thread. A key
becomes eligible for a table after eight valid equations. In a full cache,
the least recently used key normally stays for 512 successful equations
since its last use. This lets a subset warm during a 128-signer rotation.
After eight further consecutive returns within 64 equations of the prior
use, the grace period falls to 64 so that a small, regularly recurring
set can turn over quickly. A longer gap restores the full grace period.
A local miss can borrow another worker's table for the exact 32-byte
public key. The process index has 64 banks of four entries. Lookups and
insertions skip a busy bank. One successful publisher keeps each listing
alive until eviction or thread exit. Removal waits only for the short index
operation and frees the last handle outside the lock. The key table and
its reference counter both use fallible allocation. A complete miss uses
the direct equation. Every signature is checked individually. Invalid
equations neither warm a key nor advance the clock.

The output attachment may borrow the bare payload field of the funded
proposal wire. This requires a complete canonical comparison against the live
unmerged proposal. The outer lengths, checksum, signatures, execution results
and executed identity are still computed from the candidate. A mismatch or
active codec accounting uses the typed payload. Output attachment and
separate wire measurement can use the same bounded parallel payload
comparison as ordinary reads. All original frame bytes, including the
certificate when present, remain subject to the canonical comparison.

A quantity tape can extend an immutable prefix using the measured context and
the appended standalone effect frames. Its compact sequence length follows by
inverting the strictly increasing function `n + varint_len(n)` and rechecking
the result. The census independently reconstructs and hashes the complete
tape. If its context, count and ordered chain exactly equal the live
journal, both final digests have identical inputs. Other inputs retain
the separate digest comparison. Active codec budgets and nested encodings
retain their ordinary work. For a single effect, the journal can reuse the
exact standalone frame length measured while hashing the same frozen effect
in unmetered compact scratch. Batch entries, ordinal mismatches and streaming
encodings still measure their own frames. At an unmetered compact root the
independent census can count a complete tape from the canonical effect
frames measured during its own ordered commitment replay. Missing
measurements, incompatible codec scopes and framing failures keep the
complete count and ordered replay.

The compact empty tape has two fixed framing sizes, one per route shape.
An unmetered root can reuse these codec measurements. During publication,
checking each pending baseline also determines whether its key adds a row.
The census counts explicit journal rows during verification, distinguishing
an explicitly empty entry from one with no stored row. At an unmetered
root it compares the next covered row directly when the full key matches
the inventory. It checks the complete live commitment and inventory entry.
A gap or reordered key uses the keyed lookup without advancing the cursor.

For at least 256 entries at an unmetered root, the census can seal
independent immutable tapes on the existing execution pool. The first
seal initializes the prepaid backing. Workers replace the remaining
positions in chunks of 64 and combine only checked nonnegative counts.
A refused pass discards its rows and replays in source order to report
the original first failure. Serial and parallel passes use the same
inventory order and allocation credit.

The recorder moves checked transcript bundles in key order into a private
owner. For at least 128 keys a worker copies the finalized map for State's
recorder during the census and the public seal. Otherwise State copies it
afterwards. The finalizer can bind that immutable copy to the
exact inventory that sealed it. First drain still checks recorder generation,
ordered keys, shapes, identities and occurrence counts under the lock.
It can reuse that public hash only at the same unmetered archive limit.
Mutable access, appends, replacements and overlay merges discard the
binding. A separately supplied map always runs the full seal check.
Synthetic State writes can edit only the ordinary witness. An
unmetered finish with the identical inventory can consume that check once.
A different inventory or active meter repeats bundle verification. A dense
sealed projection still compares all current data space bindings and the
transaction-set hash on every access. The census that matched every entry
with the capture of its own call establishes the rest, which cannot change
after sealing. A sparse projection repeats every lookup. The independent proof checks remain.

After Network execution the Pipeline phase checks both the baseline
and C10 trigger registries. With zero reserved candidates, no live
Pipeline candidates and an unmetered codec root it can omit event
construction. It still checks each signed input's source, output position
and route. A newly registered candidate requires the full event pass.

Before checking the original proposal commitments, the parent service can
prepare external entrypoint hashes on the execution pool. This requires
at least 128 plain transfers, a complete gate over those exact objects,
an unmetered codec root and at least two workers. Any merged entry,
attachment, metadata, foreign or missing gate decision disables this pass.
The caller installs each group of at most 512 identities only after the
workers finish and the caller checks the codec, registry and chain
discriminant again. The ordinary ordered commitment and certificate
checks still run.

After reserving the output plan, State can start the ordered transaction-set
digest on the pipeline pool alongside ordered execution. This requires an
exclusive checked proposal with at least 256 plain external transfers and
an unmetered root. Only the original proposal can use the result after the
finalizer. A different instruction registry, chain discriminant, active
codec scope or incomplete job uses the ordinary traversal at that point.
For single asset transfers the job can also compare the complete resultless
proposal against its pinned original frame. This requires an unmerged
proposal and an unmetered compact encoding. After building the output tree,
installation rechecks the codec profile, registry, chain and original slice
including its length. A miss compares the live proposal at installation.
Only the compared bare payload can be forwarded. Installation still validates
the rows, encodes the actual result and measures the complete executed frame.

Before sealing outputs, State independently remeasures the retained rows
against the producer's byte counter. At an unmetered root with at least 256
simple network successes, the pipeline pool can sum canonical lengths in
chunks of 64 without
allocating a second row array. The immutable count can overlap FASTPQ source
inventory finalization. State retains first refusal and joins the worker
before consuming its count. Rows with callbacks, failures or embedded
instructions stay on the caller. Any worker refusal or overflow replays the
measurement in row order. The attachment still checks every policy limit.

When a block's external execution contexts share the same lane, data space,
routing digest and ordered route legs, the compact encoder can stage one
canonical row in 256 bytes. It replaces the fixed-width entrypoint hash
for each row in order. The count and every row length remain in the wire.
A different route, a scratch miss, another layout or an active codec budget
uses the ordinary sequence traversal.

At an unmetered encoding root, FASTPQ prefix sizing reuses the fixed
transcript and statement lengths and a canonical zero quantity at maximum
scale. Each sizer still reserves its own exact frame. The empty fee evidence
proof also has a fixed length because the snapshot contains only fixed-width
values. The executor reads the current head before checking that length
and sizes every nonempty proof from its actual records. An absent protected
registry and an empty set of changed contract paths across this child and
its applied siblings prove there are no candidate records. The check still
reads the live receipt head at the validated fixed path. Any registry or
touch runs the complete ordered collector.

For a bare single transfer, signature receipt verification can encode the
complete signed envelope in 2 KiB of local scratch after the preceding
admission checks. The receipt must match the hash of those exact bytes,
including the signature and witness. Scratch misses and active accounting
scopes use the streaming typed hash. Prepared inputs keep their original
identity checks.

For a single network asset transfer with a direct Nexus limit, no gas
limit, no attachments and empty metadata, equal compact leaf widths
imply equal enclosing lengths. Each thread keeps one successful payload
measurement per amount width, from zero through nine bytes. Reuse
requires the same instruction form, registered wire ID
length, scope, nonce and lifetime presence, and signed widths of both
quantities. Registry replacement during measurement prevents caching.
A single Ed25519 witness with a 32-byte key can reuse a successful bare
length measurement at an unmetered compact codec root. Every key still
undergoes the ordinary structural, binding and signature checks. Other
witness shapes retain independent measurements.

Direct account burns with equal integer base and fee and three integer
zero rates can also reuse
measured receipt and output lengths by signed width. Payer, height,
source, asset, fee cap and metered bytes remain checked. Nested or
metered encodings perform the ordinary work.

Authored effect accounting can reuse the last measured compact boxed asset
transfer length on that thread. It binds the measurement to the current
registry wire ID, and compares its length, balance scope variant and signed
mantissa width for nonnegative values that fit a u64. A limit miss uses the
ordinary writer to preserve its first refusal.

For an unmerged proposal, the initial unmetered write can use the exact
wire length just measured during selection. The proposer rechecks the
archive and block limits before allocation. A retry without completed
bytes measures the source again. The encoder can write canonical fields and
patch lengths and checksum in the reserved destination. A size mismatch,
merged suffix or active codec budget uses the ordinary writer. This
preserves the original custody and availability checks.

The network proposal builder borrows the FIFO selection for its input
clock and Merkle root. It copies only the entrypoints into the unsigned
payload. Admission caches and queue retention handles stay with the queue.
The borrowed proposal prefix uses the same routing encoder as the full
execution context. When every route field matches, it encodes one row
and substitutes each entrypoint's original hash. A different route,
active codec budget or scratch miss keeps ordinary row serialization.

The output owner holds a single State transaction and its witness overlay.
Refusal or unwind before application drops both. Proof preverification in
an output child reads the block deduplication cache until its first edit.
Only a prepared apply hands that private version to the block. Ordinary
preverification outside the output owner retains its direct block scope.
Each child borrows the frozen FASTPQ context, AXT snapshot, AXT counter
projection and original header for the hash comparison. Replacing a local
header still requires hashing that replacement. Counter writes remain in
the World journal. Catalog preparation allocates a lifecycle record only
for a transaction staging a transition. Publication takes that prepared
record without allocating.

A State transaction borrows the block’s fixed fraud policy and transport
settings, settlement engine and optional compliance engine. The child cannot
replace these predecessor snapshots. It reads the block's pipeline, Nexus,
ZK and three lane
incarnation tables in place. The first mutable access stages a private copy.
Prepared catalog transitions supply their own replacements before publication.
Discard leaves every original intact. Apply promotes ZK edits and promotes
the Nexus configuration and lane tables only with a staged lifecycle transition.
Pipeline edits stay local. Rust callers replace an entire field through its
mutable dereference, for example `*transaction.nexus = updated`.

The World journal reserves a two-pointer slot for each ordinary map child.
World applies those slots in place in the original field order. Each slot
releases its parent or opened journal exactly once. A later failure leaves
the remaining children under normal rollback. Keeping the empty slots in
the aggregate avoids tracking a partial move for every successive field
during unwinding.
The release flag, execution phase and map admission fields are grouped
near the start of each parent to reduce cache traffic on wide traversals.
Only the in-memory layout changes. Publication and cleanup owners still
drop in their original order.
The attached writer pair records successful cursor and generation checks
in its state. An untouched sibling reads that state and the failure flag
without loading the writer payloads. Lending a mutable writer clears
that state before access. A closed loop may still apply buffered value
replacements directly to the checked pair. These untracked edits preserve
both generations and the first block preimage. An unwind poisons the parent
before another sibling can open. Materializing the journal, releasing,
suspending or publishing the pair always discards the check. Each child checks the parent failure flag and retains
exclusive use of its block. Shared reads, views and history iterators borrow
the original parent until the first mutable access opens the ordinary
journal with its cleanup and rollback guards. An unopened child has no
private touches. Applying it advances the checked parent counter exactly
once, including after read-only accesses. Failure of the parent takes
precedence over counter exhaustion at the original apply position.
The ten ordinary trigger stores
use the same slots. They retain independent preimages, the existing lifecycle
journal and reverse apply order.

A prepaid map still checks both writers and its original funding before
opening a child. It advances both generations in the same order. It saves
the root and buffer lengths on the first edit or before a nested checkpoint.
An untouched rollback restores the original tags. An untouched apply checks
and disarms each generation in its original slot before emptying that slot.
It retains the advances and counts one successful child. Only after consuming
both checkpoints and advancing the counter can it skip empty journal
cleanup. The first attempted edit installs the touch set
and cleanup guard before admission can refuse it. Counter exhaustion
poisons the parent even when both journals stayed unopened.
Ordinary maps retain the first key for each ordered equivalence class.
The first edit reserves three keys for the source, destination and fee
balance. Up to four keys fit in a sorted buffer. Larger journals move these
keys into a tree.
Both expose the same preimages and no-op touches. The guard covers key
cloning, promotion and destruction. Prepaid touches retain their original
funding.

On a read-only cell, apply can retire the borrow and flags without moving
the empty undo slot. An edited cell still hands its original value to the
block only if no earlier sibling already supplied the block preimage.

The balance and asset definition stores keep replacements for up to four
present rows per child in key order. The first edit reserves three entries
for the payer, recipient and fee debit. A fourth entry for a separate fee
recipient is reserved only when needed. An exclusive block borrow keeps both
original writers stable. Point and range reads see every earlier replacement,
including a debit against a balance credited in the same child. A fifth
distinct edit, insertion or removal first moves all private rows through
the ordinary checkpoints. Discard drops the private values. Apply hands
them to the block in key order, keeps the first block preimage across
siblings and advances the application counter once. A failed handoff
prevents capture and publication of the parent. The separate FASTPQ
quantity witness still consumes every individual permit in execution order.

The World block lends each of these two journals its own empty vector.
The loan spans a single exclusive transaction. Apply, discard and promotion
drop or move every key and value before the next child receives the backing.
No preimage, authorization or reservation can cross a sibling boundary in
this scratch space. The State child also keeps one successful FASTPQ source
inline. A distinct source or an error promotes the observations to the
ordered accumulator. The block checks each surviving source at apply.

After World apply moves external events to the block, a sibling can reuse
the empty external buffer and any drained internal event buffer. Only
buffers with capacity at most eight return to the block. Discard and
unwind drop the child's buffers along with its unpublished events.

Each worker can retain the canonical physical retail activation key for
recent asset definitions. Each policy read still checks the live contract
overlay and decodes the current value, including after a sibling rollback.

A child reads a matching World data space catalog in place. A different
effective catalog or the first edit stages a private copy. Only World apply
publishes that copy. A prepared catalog transition supplies the replacement
before publication. Directory refresh and expiry use the child's active
lane map and slot. For one active configured lane the child keeps the
height-filtered binding inline until a directory operation needs the map.
For a catalog containing only the target lane, execution checks that
lane's active data space at the current height and supplies the singleton
directly to manifest authority resolution. It still checks readiness,
rules and quorum. Other catalogs use the full eligible set. The native
AMX, game and escrow capture services each reuse the digest of their fixed
release definition. Each invocation checks the selected services profile.

A block's transfer digest plan can also retain up to 256 distinct source
identities, their authority digests and multisig lookup paths within the
same scratch budget. After preparing both runs, a plan with at least eight
identities can charge 1,024 bytes of remaining scratch for lookup hints.
A hit requires full account equality. Misses, collisions and insufficient
scratch use the sorted rows. It reads live account and contract state on every
use. A direct transfer can reuse its authorization digest only with the
same debit owner, authority, policies, purpose, resolved source and
destination IDs, mantissa and scale. The per-call hash, balance arithmetic,
intermediate writes, fees, events and rollback stay ordered even for a
shared recipient. Netting credits would lose the intermediate preimages.
The controller write quote is zero whenever the original record exists,
including conflicts. Execution still checks that record against the
bound witness. A single native asset transfer needs only the authority
record quote. It still reads the block gas limit and resolves the catalog
before checking that record. Transparent transfer policy reads the live
definition at the current height without copying its metadata or display
alias. Root-only account routing uses the directory keys directly.
An entry containing domains must still qualify all of them.

Each transfer precheck borrows the receiver account across its availability
and holding checks. It decodes each control at the original point, so a
refusal, a codec charge or a later change to the account remains observable.
Zero and credit-exempt legs retain their original debit-first checks.

For a present balance the write port uses one live read for physical
presence and the permit preimage. A first buffered replacement borrows
the parent value for that check and stores the new value directly.
Repeated replacements observe the latest private value. Each consumes the exact ordered
quantity transition before changing the journal. An absent balance leaves
the permit untouched until the zero creation event and holder indexes are
in place. A missing or mismatched permit latches a raw write and refuses
quantity export. The business write remains under the original rollback
guard.

Each admitted payer row can store two KAGEMUSHA reserve lookup keys,
so the principal and fee assets can each reuse a key. Both slots count
against the original preparation budget. The account, asset definition
and scope must match. A changed encoding layout, meter, unknown account
or additional asset uses the original derivation. Custody still reads
the current index and validates each registration.

Routing a direct top-level asset transfer can use a single live definition
and both account lookups for the concrete targets and coordinator decision.
Even a global asset must resolve both accounts and preserve any deferral.
A caller-owned codec meter retains individual reads. Multisig proposals
and native AMX reconciliation keep their own checks. The digest of a
single route depends solely on the fixed domain and the full lane and
data space IDs. A thread can reuse the last such digest after resolving
the current route. Native AMX plans retain their distinct encoding.

For a transactional moderation liability read, an empty current contract
map or a greatest key below the challenge prefix proves the inclusive scan
is empty. Every other case uses the complete range and existing decoders.

An authority-paid ordinary burn can reuse one digest per payer when its
resolved asset, scope, authority, amount and scale match the empty-binding
burn frame. Supply policy, custody, balance, fee and receipt checks run for
each operation. A burn can keep the subtraction from its first custody
check if the computed balance plus the debit still equals the live balance
after settlement. It rechecks the scope and reserves even on a match.
A mint, another purpose, changed binding or active codec
meter computes the frame from the original fields.

### Ordered numeric execution

For at least eight network inputs in unmodified source order, a prefix of
up to 128 inputs executes normally. In subsequent windows of up to 1,024
inputs, the executor reads the last 256 applied source positions. A prior
transfer and fee burn can seed a prediction for the same payer, asset,
destination and amount. Each global balance has one running value. The scan
debits principal, credits the recipient, then debits the fee and its supply
in order. Shared recipients, self-transfers and a common fee and principal
asset retain each intermediate value. This optimization covers inline
whole quantities and single-key Ed25519 accounts. A missing pattern or
arithmetic boundary stops the scan. After executing the gap, the executor
can resume once in the same window using up to 512 recent applied positions,
including standalone fee burns. It inspects at most 768 history positions
across both passes and computes at most 1,024 commitment pairs. A second
miss leaves the rest of the window to ordinary execution.

Only after observing the final history entry does the scan resolve each
payer's three balance positions. An intervening fee burn can shift earlier
positions. The ready prefix and worker suffix share one charged table of
keys, amounts and authorization digests. Each prediction carries its own
context, table index and four pairs of before and after quantities.
Workers borrow the unchanged fields from the table to encode both effects.
If the table cannot be funded, the caller computes the live commitments
without predictions.

Workers compute canonical effect frames and ordered commitment prefixes
from these values. With at least 32 positions and an available parallel
pool, State starts with the first sixteenth of the window rounded up.
Workers finish the remaining predictions while State executes that prefix.
The two pieces share the original row budget. The caller joins the workers
even on an error or unwind and installs the suffix only after success.
Only a live, authorized singleton effect matching the
input position, entry and source context, prior commitment, both digests,
operation, physical balances, incarnations, amounts and all before and after
values can consume the result. Execution still checks arithmetic, live
lifecycle, writes and reservation limits. Any miss uses the original
calculation. Each child keeps its own apply, rollback, fee and event boundary.
Within an authorized transfer, the two balance projections share a lookup
of their identical definition and incarnation. Account and scope stay
separate. UID accounting checks each debit and credit, including a credit
back to the debited bucket. Movement preparation reserves space for up to
two balances and one activity row per leg. It sorts the balance keys and
retains one running balance per distinct key through the last movement.
Membership and daily activity reads still occur in their original order.
For a singleton transfer the UID preflight uses the immediately preceding
checked debit and credit for the holding limit. A self-transfer contributes
only its final credited balance. Both scratch reservations still precede
the policy checks. Consumption reconstructs the movement from live balances.
The executor drops the window on success or error. A separate 16 MiB
process budget covers window backing and position indexes. Failure to
reserve that scratch leaves the original State admission path available.

Write plans keep up to two key and lifecycle index entries inline while
reserving the same layout charges as larger plans. Adjacent ports sharing
an asset definition and incarnation can share a post-state lifecycle check.
Retirement lookup uses the sorted port index. Each physical write still
has its own post-state check.

A transaction reserves one transcript slot for its first occurrence under
its own call hash. Further occurrences grow the vector geometrically.
An applied child moves the vector into a vacant block entry. Later
fragments append in call order. The recorder keeps an independent copy. Source capture checks the full context of a repeated call before
retaining its earliest fragment. A conflict still invalidates the capture.

The FASTPQ source ledger stores the first occurrence slot inside the
entry. Replacing a complete bundle updates that one slot, even when the
bundle contains many transcripts. A second independent slot creates the
ordered slot and maximum indexes. Undoing that insertion restores the
original inline slot and generation. All quota dimensions, the block
maximum and stale-handle checks remain in force.

The source ledger appends owners to pages of 32 in opening order. A handle
identifies the original ledger, context, row and generation. Undo pops
only the last matching owner. A reused row receives a fresh generation,
even after a full abort. A recent entry binding can avoid a second tree
lookup while the same owner remains live. Rollback invalidates the binding.
Small transactions can reuse empty undo and creation buffers. No usage,
eligibility decision or checkpoint crosses a transaction this way.

Native validation can project events before witness extraction from the
original measured attachment and a freshly checked execution seal. An
active codec meter, missing measurement or invalidated seal requires full
validation. Rejections retain the authenticated proposal check. Finishing
checks the execution seal independently.

At an unmetered compact V1 root the first single-delta occurrence with
empty witness paths can reuse its measured lengths by the sum of the
five signed mantissa widths. Each is at most nine bytes and has the same
single-byte length prefixes and fixed-width scale. The account, asset
and digest fields have fixed widths. Bound misses repeat the original
ordered checks. The fee budget uses the same exact guarded receipt count
as the output writer. Quantity tapes and write plans include a single
native bigint digit in the charged row backing. Wider copies still reserve
and retain their own allocation charges.

Native state keys use account text. The formatter converts each 50-byte ID
in 32-bit words using Horner's rule in radix `105^4`. Each update fits in a
`u64` because its maximum is `105^4 × 2^32 − 1`. Four-digit groups preserve
internal zeros. Leading zero bytes retain their own zero digits. State paths
made of allowed printable ASCII take one syntax pass before the NFC check.

The quantity write plan keeps up to two writes, their sorted key positions
and their lifecycle entries inline. One reservation retains the sum of
all three inline layouts through partial construction and final disposal.
Each heap allocation still carries its own charge. Two entries need one
key comparison, with ties retaining their execution order.

The quantity archive's optional append index stores a 16-bit hash tag and
a one-based position in each 32-bit slot. A tag mismatch skips a row read.
Every tag match requires full key equality. The original probe bound and
sorted projection still apply.

A single transfer resolves its borrowed balance inputs once for all journal
and tape passes over the same pre-state. The borrow ends before applying
the movement. Each of the commitment and tape journals sizes its two
rollback levels from the same key observations used to validate the update.
Only the current key can contribute to growth when the pending map is empty
or contains just that key. The callback still has to satisfy the original
permits and post-state checks. Within that immutable post-state, a verified
live definition and incarnation can serve another effect on the same asset.
Arithmetic, retirement and per-key balance checks still run independently.
Mint and burn capture borrow the live definition's total supply from the
transaction overlay. Whole quantities that fit in a `u64` can add or subtract
directly, with carries continuing through full decimal arithmetic. At a
shared scale, exact sum checks compare the mantissas one limb at a time
including any final carry. Differing scales retain full-width alignment.

The recorder retains one speculative transfer inline per overlay and appends
later transfers in call order. Commit moves those appends to the parent.
Rollback drops them. A complete synchronization replaces the whole sequence,
including any preceding materialized bundles. Before a checked drain the
owner groups any remaining appends by call under the recorder lock, preserving
each occurrence, digest and witness path. Validation precedes any digest
repair. The ordinary bundles then move unchanged into the witness.
With at least 256 bundles, the witness hash can consume consecutive groups
of eight in vector order. Each group includes every private path and element
length. The checked recorder drain can claim the original output writer's
groups once, only for the same inventory and unchanged private contents.
The witness still includes its own vector count, field frames and final D7
write. A replacement recorder, changed codec profile or incomplete group
leaves the original typed witness path in place. That path can still stage
the groups on pipeline workers. Metered calls use the ordinary encoder.
Later checks on the same immutable witness and inventory can reuse that
result. A different inventory, reconstructed wire or active codec budget
causes a fresh check.
Current State, allocation ownership, write order and the D7 manifest remain
independently checked.

For a dense source with one nonempty journal row per input, the statement
index equals the entry index. At 16,384 or more rows the pipeline pool can
compute the independent effect digests directly into the prepaid leaf slots
and check them again against the original journal. The State thread keeps
the source census and manifest in order. Sparse inventories, active codec
accounting and smaller blocks use the serial passes. A failed worker check
repeats the ordered pass to preserve the first error.

After the full ordered manifest check, at least 2,048 nonempty statement
leaves can use the pipeline pool for the statement root while State hashes
every execution entry in order. Each split has a perfect left subtree
and preserves promotion on the ragged right edge. Ranges of up to 512
leaves use the ordinary streaming frontier and the 2 KiB canonical leaf
cap. No second leaf vector or tree is retained. Missing jobs, incompatible
codec scopes or a changed archive limit discard both results and repeat
the serial traversal. Coverage still comes from the original journal.

A match of every prepared digest accepts only one transcript with one
delta under its own key. Any other block checks the shape of every bundle
before a digest is filled or sealed.

After transcript shape and digest checks, the public seal for at least
128 keys can run on the pipeline workers while the State owner checks call
identity, context and order. The seal is a local commitment that never
leaves the node: a root hash over the hashes of consecutive ranges of 256
keys. The map alone fixes the ranges, so any number of threads returns the
same seal. Every thread must be at an unmetered codec root. They
join even on failure and the ordered census retains first error priority.
Quota reconciliation and capture still follow both checks.
Reconciliation counts transcript keys during the unique inventory walk,
including present empty bundles. The count must equal the map length.
Removing the independently checked native and mandatory purposes from
that inventory leaves the exact set of ordinary calls to reconcile.
When every distinct execution call owns a nonempty bundle and both
protocol pools are empty, reconciliation can join the verified sorted
call set, transcript map and ordinary journal keys. Every bundle is
measured again. Workers can take that measurement in parts of 128 keys
while State runs the census. Their total counts only if it equals the
usage in the original journal. An unsuccessful join repeats the
measurement in execution order.

Each range of an unmetered public transcript seal collects complete canonical field
frames in 2 KiB of scratch. The last batch hash, recipient, asset,
amount, singleton count and each of the four balance positions can reuse
exact frames of up to 128 bytes within that pass. Each balance must match
its own previous value, including the canonical scale. Each occurrence still contributes its complete frame in
order. A simple successful network output can hash its full bare encoding
in 512 bytes of scratch, including the actual fee receipt. Larger values
and active codec budgets retain ordinary serialization.

The signed identity calculation frames nested payload fields directly in
the buffer used for all three hashes. On an immutable slice of transfer
instructions, the AXT digest can frame each complete V1 entrypoint once
in 2 KiB of reusable storage. Its domain, count, ordered lengths and
complete wires include every signature and witness. Any miss discards
the partial digest and runs the ordinary bounded passes. This also
preserves the first refusal for mixed inputs and exhausted wire budgets.
For closed transfers in a fully compared compact proposal, the digest
worker can read the bare entry bytes from that same immutable payload.
It checks the count, charges every V1 wire length against the remaining
limit and requires the exact end of the sequence. A miss uses the typed
writer. Registry, chain, codec and original wire checks still apply.

Publication frames each event in the World vector. The event Merkle
tree separately hashes the bare bytes of each leaf. Each traversal
can stage a small data or time event in one reusable buffer. Larger
events stream through the original encoder. Neither digest authorizes
the other. Active work, count or decode limits retain ordinary encoding.
For at least 2,048 events, workers can compute contiguous subtrees of the
bare event root. Each split has a perfect left subtree. Joining uses the
ordinary ordered pair hash and promotes an unmatched right child unchanged.
Any incomplete subtree restarts the serial traversal.
The workers can compute this root while State walks the World and checks the
execution output. An error of the State work is returned first. The hash of a
prepared witness wire can run on a worker in the same way while State builds the
proof context and the publication surface. Workers read only immutable events
and the finished wire.
For at least 256 events, a pool worker can hash the publication vector while
State retains the quantity witness. Reuse requires an unmetered encoding
root, the same archive limit and the same ordered data payloads and time
events. Any miss leaves the ordinary publication traversal in place.

The LtHash execution seal and its pre-tail World journal share the projected
post-state under one exclusive overlay borrow at an unmetered root. The
journal retains its own scratch reservation and checks the resulting root
and entry count against the execution commitment before accepting the cut.
Commitment errors keep precedence. Active codec meters require both
traversals. A retry must match the retained cut. The keyed execution seal
continues to retain its immutable execution version.

### Payment runs

A block can hold many payments by one payer under the same signed terms.
Such a payment is one signed `TransferAsset` with empty metadata and no
attachment or sponsor. State samples up to 64 inputs after the observation
prefix. It starts observing payments only if at least 32 match a payer and
terms in the prefix and the scratch reservation succeeds. The sample grants
no admission. The first payment of each payer executes ordinarily.
An audit then reads that finished child. It accepts the payer only if the
child changed nothing except the balances and supply of this payment and its
fee, staged only the payment's own evidence and used no executor, trigger,
fraud, lane or genesis input that a later payment could see differently.
The audit reads no stored policy, because a local decode refusal there would
defer the payment itself.

Later payments of an accepted payer can execute in runs of 32 to 4,096
consecutive inputs. Amounts may differ in any whole, positive quantity and
recipients may be any existing holders. One disposable child runs the
complete ordinary preparation for each new pair of payer and recipient,
including the pair of the audited payment. A local refusal ends the run.
Transfer controls, holding limits, usage policies, identity rules, retail
fees and custody floors have to hold for every amount a run can project,
otherwise that recipient ends the run.

The State thread projects balances and supplies in source order. All stay at
one unit or more, and the payer's fee balance has to cover the sum of its
signed limits. Workers borrow block facts to build each row, transcript,
event, quota entry and quantity record. They write no State. Output, quota,
quantity and capture bounds are checked for the whole run before any owner
changes. While the workers build the run, the State thread sorts its
calls, checks that no earlier entry used one of them and totals the fees.
One State child then writes the net balances and supplies. Rows, events and
fees are appended in source order. Quota entries, transcripts and captures
enter their ordered tables in call order. Rows, events, transcripts, fragment
indexes, quota usage and commitments equal those of individual execution.
Only the count of applied World children is lower.

Runs stay off while the root selects cross-space source receipts. Such a
receipt binds the State root before and after its own payment, which only
individual execution has.

A run fits inside the present backing of the quantity archive and of the
mandatory commitment journal. At a full table the run ends and the next
payment executes ordinarily, so every growth keeps its size, its order and
its refusal. The run's own tables share a separate process-wide ceiling of
64 MiB. It funds the balance ledger, every lookup map with its root, up to
256 retained payers and 32,768 simultaneous recipient decisions across all
payers, the rows of one run and its fee totals. A refusal halves the
run or leaves its payments to ordinary execution. Lists that publication
needs are allocated before the child is applied. The block's transcript
and capture maps then grow by one key at a time, as they do for each
ordinary payment.

While observing payments, State starts with ordinary windows of 32 inputs.
After a missed run it doubles the next window up to 1,024. When fewer
than 32 evidence slots remain, the window instead covers at most that many
inputs plus one so ordinary execution handles any growth. A successful run
resets the ordinary window to 32.

One worker measures the canonical fee input of a payment once and validates
its receipt against that measurement, while it holds the exact immutable
signed input under an unmetered codec profile and an unchanged instruction
registry. Received receipts keep their independent measurement. Workers fill
prepaid output and quantity slots directly. State checks that every slot is
complete before it applies the run, then publishes the checked quantity
records in source order.

An ordinary payment briefly holds a pending journal and archive row, a
shorter tape and its write permits beside what it retains. A run holds 1 MiB
of the execution pool free until its child is staged. It therefore declines
wherever that temporary demand could defer an ordinary payment or refuse its
archive row. The State thread also reserves the exact credit of every
quantity record before a worker builds it, so a dropped run refunds the
native attempt that paid for it.

Native execution numbers the transactions of a block and retains each UID
binding one of them reads. A payment that met a binding is never accepted,
and a recipient with one ends the run. The children of a run take no number.
Before its child is applied, a run passes over one number for each of its
payments, so a retry finds a retained binding at the same place even if it
divides the block differently. Passing over a retained binding, finished or
not, is a local inconsistency and abandons the pass without any effect.

A run declines by leaving every owner unchanged, and ordinary execution
decides the same inputs. This happens at an unknown payer or refused
recipient, other signed terms or authority witness, a possible empty
balance, a block limit, an active codec meter, an unavailable worker pool
or a refused allocation. A lane with privacy commitments declines every run
of the block, because ordinary admission charges a projection of them to
each transaction. Any other applied input and any rejection forget every
accepted payer. A block of distinct payers executes ordinarily.

## Durable publication

An ordinary unmetered framed block read checks the decoded block
directly against every byte of its canonical frame. A complete match
also proves the length. A mismatch keeps the original sizing error
precedence. Metered reads retain both the count and the comparison.
Prepared native reads still use their original funded decoder.

On a first unmetered prepared proposal or parent read, one spare parent
worker slot can decode the final routing context while the caller decodes
the entrypoints. The worker only follows the five intervening length
prefixes. The generated walk still frames every field. At the original
context position, adoption requires the same immutable slice, profile,
depth and sufficient remaining quotas for every element and byte charge.
A miss runs the ordinary owning leaf. Retries remain serial for this field.
No additional slots, instruction dispatch or new custody claims are involved.

During append, an unmerged signed transfer proposal can use the same
single process-wide comparison worker for its entrypoint suffix. The caller
compares signatures, the prefix, all remaining payload fields, both absent
options and the complete canonical frame. A suffix miss uses the original
typed entries. A lane merge or metered call keeps the ordinary proposal
projection. The worker joins before Kura acquires any publication locks.
The stored frame still includes this block's execution result and its current
certificate. An append of the same pinned payload can use the comparison made
when the outputs were installed instead.

For a capped store, Kura can pass the canonical frame used for disk quota
accounting directly to append. Reuse requires the same immutable block and
encoding context. A contended lock drops the frame before waiting. The
ordinary encoder then runs at append. Data, marker and directory sync
ordering and the recovery checks are unchanged.

Repeating prepare after a successful append can preserve Kura's measured
wire identity in the staging slot. This requires the same core hash, the
same immutable certified block allocation and an independently matching
prepared measurement. Restaging alone cannot create a receipt. An empty
slot, a replacement, a plain stage or a codec meter at restaging discards
the hint. Publication still checks the output seal, witness, authorization
and the durable block and certificate. The append and sync barriers remain.

The live query index marker has a 4 KiB journal. A new marker file requires
a synced temporary, rename and directory sync. On Unix, the same owner can
append consecutive hashed tips to that synced file while its binding and
contents still match. Each appended Norito frame receives a file sync.
On Apple platforms the file and directory syncs of a marker are `fsync(2)`:
the full flush that ends the same height's context publication persists it
before the height is acknowledged. The marker waits longer only if that
publication fails and is retried. A power failure before the flush can lose or
damage the last frame. Startup takes the indexed tip from the committed State
in either case, but after a damaged frame the complete `iroha_kura_resource_*`
export stays unavailable until the next restart.
Restart verifies complete frames and the sequence of heights. A short final
append with a matching header prefix supplies no new tip. A damaged complete
frame fails validation. Restart and rollover write a fresh single-frame file
on the next update. The existing disk accounting covers both names.

On Apple platforms, Linux and Android the native context archive promotes
the synced private stage by an exclusive rename. One directory sync covers
the new canonical name and removal of the staging name. A competing name
requires exact verification of the existing record. Other Unix targets
use a hard link followed by durable stage removal. Replay can finish an
interrupted publication from the original certified bytes.

For a packed context the writer and readback check share one digest of the
immutable original. Each shared piece supplies one digest for both file
names. The verifier still reads and compares the stored bytes through EOF.
Shared pieces and their directory are synced before the record is staged. On
Apple platforms each staged piece, record and intent file ends with a write
barrier, which orders every earlier file and name before its own name. The
directory syncs are `fsync(2)` calls. One flush at the end of the publication,
or of the commit around it, makes all of them durable.

Pruning a stored proposal body removes each retired height directory under
the custody lock. Its removal orders the unlink by syncing the retained
parent. The last successful removal covers that call's parent barrier.
A scan without a removal syncs the parent even if a previous attempt
already unlinked the name. The namespace rechecks and final durable commit
still precede success.

An immutable Kura carrier supplies one block hash for its unmetered
index construction. A new reverse height membership records the first
occurrence of each hash in the per-height removal list. Replacement drains
that list before rebuilding the height. Every signal position remains
distinct. Native context encoding writes
directly to charged storage. On the live path the optional FASTPQ record
cannot fit if the four mandatory 32-byte fields per leaf alone exceed its
cap. The original evidence and tape checks still run. For at least 8,192
rows the execution pool can check independent immutable archive rows.
A failed worker check repeats the ordered verification. Active codec
accounting and startup replay retain their original sequential paths.

For FASTPQ transport on Unix, new promotions and retries use one common
receipt check under the Kura storage locks. It binds the exact file and
bytes, syncs the file and directory chain, verifies the same descriptor
and bytes again and audits the inventory. The second read reuses the
buffer capacity, reads the contents afresh and checks EOF. A visible name alone cannot
produce a durability receipt. An existing canonical directory skips the
creation helper's extra parent sync. Each inventory scan binds its canonical
parent at both ends, checks the directory generation at every entry and
still verifies each regular file's canonical parent and link count.

An inline Kura append checks for a stale data availability sidecar under
the canonical block directory. Confirming absence under the same root
avoids creating an empty cache and syncing an unchanged parent. Removing
an existing sidecar still requires the parent barrier, a fresh lookup and
the cache directory sync. The block, index, hashes and commit marker keep
their existing durability order.

Torii supervises webhook ingestion even when its registry is empty.
It can advance past a burst only if the same empty registry revision
covers the full interval from subscription or a fully drained cursor.
It takes the new event cursor under the registry mutex before a creation
can publish. Each persisted update or reload replaces the revision,
including a create followed by a delete. A nonempty or uncertain interval
still fails closed on lag. Channel closure, existing delivery records and
per-registration generation checks retain their original treatment.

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
Each completion window reports successful warmup and measured arrivals
separately. Their sum is the original window count. Summing the measured
counts and adding `steady_arrivals_committed_in_drain` gives
`steady_arrivals_applied`. Use only `steady_arrivals_committed_per_window`
to count measured traffic authenticated during the measurement period.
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
When the SDK reports its typed activation evidence timeout and the original
read deadline has elapsed, the observer can fetch the same height again
within the remaining observation period. It never extends the deadline of
the discarded response. Verification errors still terminate the run even if
the clock has crossed the deadline.

The observer emits aggregate `proof_observer` counters and at most 64
numeric `proof_retry` records after observation. They distinguish status
polls from proof attempts, fetch, preparation and ordered admission retries, and
candidates consumed in order from discarded work. A typed timeout and
finishing after the shared deadline are distinct observations. Concurrent
attempt durations overlap and cannot be summed as elapsed block time.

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

In ordinary and prepared readers a compact sequence of at least 256
plain signed transfers occupying at least 128 KiB can split its canonical
comparison into eight consecutive parts. The owner compares the first part and
up to seven helpers compare the others. Seven process-wide slots bound these
helpers, and a busy slot leaves its part to the owner. Each part compares
every framed entry against the original bytes under the same registry. The
owner writes the count and first part in order and uses the original bytes of
a later part only on an exact match. A prepared reader charges each part
against its private counters at that position. On a miss the owner writes that
typed part. Enclosing codec budgets retain the ordinary comparison. Neither
the entry decoder nor the final frame check is skipped.

Before execution, the native header must match the complete proposal wire and
its payload hash. The wire comparison uses the same eight parts. For a payload
of at least 256 KiB, one State pool worker computes the hash during that
comparison. Execution starts only after both results are checked, and a
comparison error is still reported first.

A fresh, unmetered compact proposal of at least 256 eligible signed
transfers can measure and write four consecutive entrypoint ranges on the
pipeline workers. The complete canonical extent is admitted before any
write. Every range must fill its assigned extent, and Norito computes the
final frame checksum over the completed payload. A miss keeps the ordinary
traversal and refusal rules. Native authoring can retain the hash of
`sumeragi/payload` followed by the complete proposal wire in its immutable
admitted byte owner if the slot leaves its size and alignment unchanged.
The worker hashes cold or untrusted bytes independently. Reuse grants
no signature, availability or application authority.

When assembling a proposal, the funded parent verifier can use the State
worker pool for independent BLS availability rows. The original committee
keeps its admitted keys and scratch. Manifest verification precedes row
work. Up to 32 visitors claim consecutive rows from a window of at most
96 in fixed stack storage. A failed check stops new claims. The caller
joins all visitors and consumes the slots in order, checking any missing
row locally. The first error in index order ends the check. A successful
window empties every used slot before reuse. A nested Rayon job, a missing
pool or a single worker leaves the work on the caller. ML-DSA verification
stays sequential.
When serving a restored body, dissemination also checks the complete
funded codeword against the verified manifest using the existing ordered
row worker windows. The source, shape, allocation owner and signatures
are checked first. No row can be sent until the last digest passes.

For a large parent (at least 1 MiB), one process-wide worker may compute
provisional identities during ordinary or prepared strict decoding. These
identities are discarded unless the exact frame and registry pass their
original checks. A native history read at the same threshold can use
the same nonblocking slot while independently decoding its original
frame. It keeps no resident graph or cached frame from that projection.
An ordinary parent projection also computes the digest of the entire source. A fresh prepared reader can use that digest only when the
same registry is installed and every input byte matches the saved complete
ordinary frame. The digest belongs to one immutable input borrow. A retry
still authenticates its original bytes and retains its prepared children.

On a first ordinary or prepared read with a same-pool resident simple
transfer block, the reader may compare its complete result field against
the original input while decoding the payload. Only an exact result match
allows the worker to decode that owning field from the original bytes.
No resident result is installed. A prepared reader uses its initial resident
snapshot for both the reuse check and this comparison. A miss therefore
needs no second Kura lookup or header hash. The reader still checks the
independently decoded height and hash. An identical complete frame from
a prior ordinary read also permits the prepared result to run alongside
the payload. Both paths use the generated record walk, original field
decoder and final canonical frame comparison.

For a result of at least 512 KiB containing only simple successful network
rows and no AXT envelopes, the reader can compare its canonical compact
encoding with the entire original result slice while the caller compares
signatures and payload. Prepared reads admit the full codec charges at the
original field position. An ordinary read requires an unmetered root.
Both paths reserve a process slot for the comparison. An exact match
retains the reservation through the join and can supply those bytes.
On a miss the worker releases the slot as it returns and the caller uses
the original writer at the field. Earlier field errors take precedence.

Two process-wide slots each allow 64 MiB
of speculative codec charges. When more than 8 MiB follows the payload and
the remaining caller allocation quota exceeds one slot, the worker reserves
both slots atomically. A busy slot keeps this read serial. Both reservations
remain held through admission or discard. All caller ceilings still apply.
The reader checks the exact borrowed result slice, remaining limits and
cumulative charges at the
original field position before adopting it. Payload errors retain priority.
A busy worker, changed result or speculative refusal runs the original
serial leaf with its own remaining quotas.

These measurements stay with one immutable block. When the successor check
adopts the parent that the same attempt has already read, it can use both
measurements on that exact shared body. It still checks the storage owner,
slot, pool, State cut, root scope and parent linkage. The same attempt can
also offer the acquired signed genesis body to the successor. The successor
checks the original source, admission, codec limits and bytes and performs
its own signed genesis policy authentication. An independent read
always acquires the original bytes. For simple successful transfers it
can reuse a resident graph only after the same strict decoder mode has
accepted the identical complete frame under the same instruction registry.
It compares the entire graph to the current frame again and checks pool
ownership. The comparison of the graph is omitted only for a published
block, described below. After independent strict decodes, ordinary and prepared readers
can share the two hash projections for identical bytes and registry. Each
decoded graph retains its own pool and decoder-mode requirements.
A prepared read can carry its complete ordinary comparison through strict
decoding. Measurement can skip a second byte scan only for the same
immutable input span, registry and retained cache image. A replaced image
requires a fresh comparison including the certificate.
The height slots of all stores share a process-wide 128 MiB
ceiling for these optional frame copies and their shared controls. An
active reader can retain the charged image across slot replacement.
After reserving the full availability destination it can reframe the
checked signatures and payload there, provided the exact graph, registry,
length and unmetered codec context still match. A miss uses the original
proposal writer. The verifier still checks the signed manifest and rows.
The measurements
confer no certificate or ancestry authority. The reader checks both
lengths and hashes at their original verification points. A missing or
different image, a lane merge, codec accounting or a tight archive limit
uses the ordinary encoder. Requests for the actual proposal still fund and
capture its bytes. The history walk releases the source buffer before
reserving the receipt slots and reads every original again on a new walk.

During forward preparation the executor can offer a certified block with
at least 1,024 network entrypoints to one worker per store before staging.
This neither appends the block nor publishes State. The worker encodes the
immutable allocation and runs both strict decoders. An ordinary success
installs the image and releases ordinary readers. Prepared success marks
only that same image if it is still present. The slot keeps a handle on the
allocation. A later reader still acquires the durable bytes, compares all
of them with the saved frame and checks the registry installation, codec
scope, pool and funded children. If its resident is that same allocation,
the saved frame already is the resident's canonical encoding, so the reader
omits a second encoding. Every other resident is compared as before. A
reader of a block whose check is still running waits for its own mode. The
check moves two decodes off the State and assembly threads. It does not
remove them from the process, and it adds one encoding and one frame copy.
A restart, a historical replay, a smaller block or a busy worker leaves
the ordinary decoders in place. A reservation failure leaves any unchecked
mode to its reader. Dropping the store joins the worker.

A transaction sequence of at least 1 MiB can decode in eight consecutive
parts. This applies to a first unmetered prepared read and to the ordinary
read of a parent candidate. The caller charges the count, the framing and
the destination, then decodes the first part. Up to seven helpers decode the
others under private counters. The caller joins them all and admits each
part in wire order against its original quotas. A part that failed, lost
its slot or exceeds the remaining quota is decoded again by the caller at
that position, which returns the serial decoder's value or first error.

The native finality query can derive the stored, proposal and executed
identities of a closed successful transfer block from the original strict
decode. It retains the source budget and checks the installed registry.
Targets, intermediate heights and checkpoints still require their native
authority, certificate and source joins. A gap releases the raw buffer
before payload admission and re-encodes the required proposal from its
graph. A caller already under a codec budget retains the original walks.

State measures the certificate-free frame while sealing the actual execution
outputs. Attachment validates the proposal, output leaves and cached Merkle
nodes. With an exact proposal match and simple network successes, Norito can
encode the bare result once for the length, checksum and hash passes.
When at least 256 outputs and the same number of transcript keys are
present, Merkle workers can retain the exact output bytes they hash
and encode one transcript entry each. The result writer consumes outputs
in execution order and transcripts in sorted key order. It requires every
slot to be complete and bound to the original immutable collections.
The writer checks every cached Merkle parent before sharing the borrowed
leaf sequence across the length, checksum and hash passes.

When ordered validation and indexed tree construction succeed, unavailable
transcript storage or an oversized transcript entry releases the partial
column before ordinary result encoding reuses the completed tree. A refused
slot allocation still permits bounded indexed leaf hashing. All other
failures return to the ordinary setter before attachment.

For the original compared proposal, workers can build this tentative tree
while State checks the rows, AXT policy and output limits in order. Both
must finish before State lends the bare map entries to the witness writer.
State adds the compact vector element lengths while a scoped worker measures
and hashes the complete certificate-free wire, including the version byte,
header and checksum. The worker joins before the wire limits are checked
and the result is attached. A miss releases speculative backing before
the ordinary setter selects its first error. Metered calls retain the typed
traversal. All independent quantity-source checks still run.

Result scratch including metadata costs at most 1 KiB per row within the
remaining wire limit and the 32 MiB result pool. Witness scratch costs
6 KiB per group within its separate 16 MiB pool. On the profiled 64-bit
Mac, 20,000 rows and 2,500 groups occupy 20,480,000 and 15,360,000 bytes.
Overlapping their lifetimes raises peak scratch for one such block from
20,480,000 to 35,840,000 bytes. The process-wide pool limits are unchanged.
An early witness reservation miss runs the wire hash on State and leaves
the later witness reservation available. Neither pool draws execution credit.

The original validated block carries that length and hash until its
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

For a successful block of individual asset transfers without a merged
suffix, the append comparison can lend the bare payload field from the
original signed proposal to Kura. It compares the entire canonical
proposal including signatures, frame and checksum before lending any
bytes. The disk budget and write each check the same immutable execution
allocation, instruction registry installation, archive ceiling and
unmetered codec scope. A miss uses the ordinary graph encoder. The
comparison can also be the one made when the outputs were installed, if the
append receives the same pinned payload. In that case the stored frame can
use the result bytes encoded at installation, once. The signatures and
certificate are always encoded at append. In every case the writer computes
the complete stored checksum and length.
The compared writer may preallocate the next power of two above or equal
to the payload length. It skips this hint above the archive ceiling or
half the executed wire bound. A refused reservation leaves ordinary buffer
growth in place. The hint only controls the initial capacity of the same
canonical sink. All disk and wire checks use the resulting length.
The borrow ends within this call and grants no publication authority.

Kura's transaction index can use the successful append-time structure
check on that same prepared allocation. This requires the original output
tree witness, a successful whole-proposal comparison at installation or in
this append, and unchanged codec scope from validation through index insertion. The index rechecks the
allocation links after I/O. Without the structure check it validates the
rows and proposal again, and without a tree witness it also recomputes
the output tree. Reopen and independent store calls carry no such witness.
The append, synchronization, retry and State publication order is unchanged.

Under Kura's exclusive writer, an unstaged append can omit a post-flush
resize only when metadata from the same open regular file reports the
exact required data or index length. A stale tail, staged rewrite or
failed observation still calls `set_len`. A single unstaged hash write can
extend the same open regular file when it starts exactly at EOF. Other
hash writes retain pre-sizing. A failed extension attempts to restore the
aligned length and returns an error before writing the index. Disk quota,
sidecars, sync order, marker confirmation, recovery and publication barriers
are unchanged.

The reverse entrypoint index stores a single height inline. A second distinct
height promotes the entry to an ordered set. Removal collapses a singleton
back to its inline form. Sorted query output, signal positions and nested
association counts remain exact across replacement and truncation.

After durable append or exact durable retry, the Kura transaction index can
reuse the checked output tree only on that same immutable allocation for
simple successful network rows under the original unmetered codec conditions.
It repeats all structural, fee, proposal and policy checks. Public stores,
startup, other graphs and other row shapes validate the full tree. No file
write, sync, retry check or publication barrier depends on this optimization.

The startup replay worker drops its request copies of the signed body and
certificate before replying. A caller releasing its own copies can then
reuse the original pool without waiting for another worker request. The
exact completed replay receipt and any required retry custody stay with
their existing owners.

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

Within a single acquired view a batch can reuse the most recent lane
eligibility and manifest authority checks. Each input must match the lane,
data space and live immutable manifest registry owner. Changing the owner
invalidates that projection even within a batch. Governance, privacy,
proof and fee decisions still run per input. Local Torii batch dispatch
consumes the handler’s typed outcome directly. A single authority charge
can stage its bucket without copying the shard. It retains the original
refill clock, pin, eviction and cancellation rules.

Queue admission tracks live charges by payer or sponsor asset, budget window
and spend lease. It checks each new charge against a fresh capacity quote.
Ordinary fees use the sum for that resource. If a decimal sum can approach
the signed mantissa limit when aligned to the maximum scale, the queue checks
the original holds in transaction-hash order. Releasing a hold retires its
charges from all three indexes. Publishing a new state generation releases
the exact certified fee holds under the admission fence. This prevents charging
a newly visible debited balance for those same pending fees during archival.

Checking cached Queue limits compares the fallback and every lane's effective
limits against the committed catalog in lane ID order. The queue only needs
to construct a replacement map when it installs a new projection.

For one owner-signed asset transfer the router can select the universal
coordinator directly when the exact definition has global balances and
neither account needs a fallible alias or label lookup. An explicit AMX
policy, a scoped codec, delegation or missing proof of global placement
requires full resolution. Lane selection and physical policy checks still
run against the current State.

After genesis, ordered block execution can reuse decoded routing scope while the handshake
metadata bytes match. The first read of new bytes and reads under an active
codec budget run the original metadata decoder and validation.

Run the small functional trial with a matching local daemon and test binary.
For an intermediate comparison use `disjoint_pairs_diagnostic` and
`shared_recipient_diagnostic`. Both use 128 payers, the same six windows
and the one-second p95 limit. Each offers 204/s and requires 200/s, one
percent of the qualification rates. Passing these diagnostics leaves the
20,000 TPS target unverified.

For one-second blocks use `disjoint_pairs_one_second_full_load_diagnostic`
and `shared_recipient_one_second_full_load_diagnostic` with release binaries.
Each offers exactly 20,000/s, requires 100,000 authenticated successes in
each of six five-second windows after warmup and keeps the one-second p95
limit. Inspect measured intervals between consecutive committed heights
separately from latency starting at each scheduled arrival.

`disjoint_pairs_one_second_consecutive_heights` and
`shared_recipient_one_second_consecutive_heights` judge 100 fixed consecutive
heights after 32 warmup heights. Each height carries 20,000 authenticated paid
transfers. The signed creation times step by exactly 1,000 ms, and each of the
four validators certifies and applies a height within 1,000 ms of its signed
creation time. Neither rule has an allowance. The logger cuts times to
microseconds, so a record in the last microsecond of the limit fails too. All
validators and leaders read the system clock of one machine, so this comparison
does not hold for a network of several hosts. The run fails if that clock falls
more than 1 ms behind the monotonic clock between two 200 ms sweeps, because a
clock set back would hide a late record. Intervals between the local records of
one validator are printed without a verdict.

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
The separate `packing` series records successful fresh builds, including
attempts that can later be superseded. Compare available slots with queue
candidates, byte skips, initial selection and the count after wire fitting.
The candidate counter records eligible handles materialized, including
unused lookahead. An unresolved suffix of a transfer-only window contributes
no candidates. A count below the scan ceiling cannot establish an empty queue.
The pending counter is an approximate snapshot. Height and view alone cannot
identify a committed candidate. The `custody` series records each body's
arrival time, source, proposer and byte count.

The release qualification cases use the same commands with `--release` on both builds
and `disjoint_pairs_20000_committed_tps` or `shared_recipient_20000_committed_tps`
in place of `four_validator_transfer_throughput_smoke`.

```bash
scripts/cargo_fast.sh -- build -p irohad --bin iroha3d --bin iroha_test_runtime_provider_broker \
  --features test-network-disposable-broker
TEST_NETWORK_BIN_IROHAD="$PWD/target/debug/iroha3d" \
  TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER="$PWD/target/debug/iroha_test_runtime_provider_broker" \
  IROHA_TEST_SKIP_BUILD=1 \
  scripts/cargo_fast.sh -- test -p integration_tests --test core_api \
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
`CertifiedTestChain`. There is no network, gossip, vote exchange or Core round.
Report CPU and elapsed time separately. Host contention can increase both.

The signed genesis uses `20k-transfers` (2,048 network inputs, 100 ms cadence)
by default. With `--one-second` it uses `20k-transfers-1s` (20,000 inputs,
1,000 ms cadence) and defaults to measuring a full 20,000-input block.
Cadence advances ledger time without pacing the host. Both profiles charge one unit of the
canonical fee asset, burned, with zero byte, instruction and gas rates. It registers and funds
128 payer/payee pairs derived from the seeds `transfer_throughput.rs` uses. The `disjoint`
workload has payer *i* pay payee *i*; the `shared` workload has all 128 payers pay payee 0.
Each block holds N signed `Transfer::asset_quantity` of one principal unit, each with a
one-unit Nexus fee limit. The
optional `mixed` workload varies the payer, payee and amount (1 to 5,000 units) of each
transfer from a fixed sequence. Payers rotate round-robin with increasing nonces. N defaults to
1, 64, 512 and 2,048 for short blocks, and every size runs for both workloads.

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
| `publish_ack` | The part of `publish` up to the executor's acknowledgement, before any receipt readback. |

Derived values: `prepare_net = prepare − qc_probe`; `publish_worker = publish_ack`, measured
directly, because a node never reads its own receipt back and the difference of two readbacks
can be negative;
`V = assemble + availability + execute + qc_probe` (build start to certificate on one
validator, without network or vote latency); `D = prepare_net + append + publish_worker +
async_tail` (post-certificate preparation, durable append, publication and background work);
`block_path = V + D`. The serial ceiling is N divided by the `block_path` process CPU. The
summary also gives the ceiling with execution at its 50 µs/transfer budget (102.4 ms for 2,048
inputs). Admission is reported separately because ingress runs off the block path.

Each phase reports wall time, calling-thread CPU (`CLOCK_THREAD_CPUTIME_ID`), process CPU
(`CLOCK_PROCESS_CPUTIME_ID`) and, on macOS, per-thread CPU from Mach `thread_info`, grouped by
thread name. The JSON `threads` array includes every observed group with a positive CPU delta,
in descending order. Sum all `pipeline-worker-` groups to measure the pool. Thread snapshots
and process clocks have slightly different boundaries. Process CPU includes every thread in
the process, so a phase's process CPU is an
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
target/release/examples/transfer_pipeline_bench --one-second --warmup 20000 --reps 3 --json full.jsonl
```

Output is a table per block and a `JSON {...}` line per block (`"kind":"block"`), then a
summary table and a `"kind":"summary"` line. The summary gives the median per phase, size
and workload, least-squares fixed (ms per block) and marginal (µs per transfer) costs, V, D and
the ceilings. A single distinct size gives no slope or intercept. Compare
`execute` and the derived `block_path` by elapsed time per transfer and by
process CPU separately. `proposal_bytes` counts the resultless proposal and
`wire_bytes` counts the executed block. The benchmark verifies the authenticated
finality block size bound. `wire_hash` hashes the complete canonical block after
timing for comparison between runs with identical inputs. `--json PATH` appends the JSON lines to a file. `--help` lists the other flags.
No environment variable affects the result.

`--sample-dir DIR` runs `/usr/bin/sample` at a 10 ms interval during each selected phase of
the blocks at the profile's input limit by default and writes one call graph per phase. Sampling suspends the process, so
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

The comparison requires matching block sequences and `wire_hash` values within
each pair, including warmup. Independently of `--metric`, the final table and
`summary.json` field `budgets` use individual measured blocks. They report
median elapsed execution, State CPU and combined pipeline worker CPU in
µs/transfer, plus median elapsed `block_path` and `block_path − execute` in ms.
The subtraction is per block. Thread costs are unavailable if any State
snapshot is missing. The two counts track blocks that meet 50 µs/transfer
for execution and blocks whose full estimated path fits the signed cadence.
These counts include blocks whose background work did not settle before the
sampling deadline. The report gives their number separately as `unsettled`.
Smaller blocks can fit the cadence without carrying 20,000 transfers per second.

For `--one-second` runs at the full 20,000-input limit, `budgets[].full_block`
also reports the number of settled blocks, their maximum execution and
path times, and how many fit the default 500 ms fresh proposal hint. The
`within_hint_and_cadence` count requires the same settled block to fit
both the execution hint and the 1,000 ms path budget.

The benchmark does not measure ingress, gossip, queue selection, vote exchange, peer
validation of a received block, or the network's finality. It bounds what one validator's
serial block path permits. A four-validator run still decides qualification.
