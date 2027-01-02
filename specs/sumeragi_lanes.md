---
title: Sumeragi multilane and autoscale lanes
sidebar_label: Multilane
description: Lanes as independent Sumeragi instances merged by the global chain, and deterministic lane autoscaling.
---

# Sumeragi multilane and autoscale lanes

Status: design, 2026-09-28; normative once implemented (goal S5 for lanes). Data spaces with their
own state and atomicity across data spaces are specified in `sumeragi.md` §11 (goal S6).

## 0. Summary

**Data spaces and lanes are distinct.** The data space catalog defines the
environments for data, authority, and policy. The lane catalog defines lanes,
each referencing one data space; several lanes may reference the same data space.
`DataSpaceId` identifies the data space and `LaneId` identifies its processing
lane. This specification describes lane certification and global execution.
Independent data space execution and local finality belong to `sumeragi.md` §11.
An institutional environment should be called a data space in articles and
diagrams; introducing its lanes does not replace that environment or identity.

A **lane** adds dissemination and certification capacity to the one global world state. Every lane
incarnation is a separate Sumeragi core instance with its own committee, pinned at creation. A
lane block is an ordered batch of transactions that the lane committee has checked for
*admission* (network, signature, deduplication) against a committed global block, its **anchor**;
a lane never mutates world state. The global chain `G` **merges** certified lane blocks by
reference: a `G` block names, per lane, the next contiguous certified lane heights, and executing
the `G` block executes those transactions against the world state in one canonical order. `G` is
the only place state changes, so transactions on different lanes need no cross-lane protocol:
their atomicity and ordering are those of the `G` block that merges them.

**Scaling contract.** The global chain is a bounded-committee shared ledger with one serial
global order and a committed per-block ceiling. Every
global validator executes every merged transaction, serially in the canonical order of §4.3,
against the one World. Public lanes therefore distribute admission, dissemination and
certification; they add no execution capacity. The global chain's ceiling is its committed
per-block work budget per block cadence: `capacity` input slots per `G` block (the transaction
cap bounded by the FASTPQ network-input capacity; a merged frame costs
`max(transactions, ⌈bytes / slot_bytes⌉)` slots so the executed block stays within
`max_executed_wire_bytes`, §4.2), the block gas limit, and one block per `block_cadence_ms`.
Adding lanes never raises this ceiling, and lane count is not a capacity measure: the global
chain's load is the work its committed blocks execute (`sumeragi_global_work_*`, §8). Execution
scales horizontally only through independently signed data space roots (`sumeragi.md` §11): a
root executes its own State with local finality; root-local transactions cost `G` nothing, and
each cross-root AMX transaction costs `G` a `Begin`, one proof verification per participant and
a `Decision`. A catalog entry, or a lane that references a data space, does not create such a
root. Open for independent roots: managed lifecycle qualification, complete outbound proof
custody, durable validator relaying and whole-network qualification.

**Autoscale** is a deterministic rule in `G`'s execution. From committed load samples it opens a
new elastic lane (a fresh incarnation with a pinned committee, active two `G` heights later) or
closes the highest one. The committed closing height `c` and **freshness bound** `A` make
every lane block anchored before `c` stale by `G` height `c + A`. A stale merge can still
advance the certified frontier without executing its inputs. The last eligible carrier
is `c + A + 1`, when the lane is due for retirement.
A registered private-settlement bundle can hold its incarnation beyond that height (§6.3).

Why this shape:

- The core is reused unchanged: a lane is just another instance (`I`, committee, parameters), so
  lane safety and liveness are the core's (`sumeragi.md` §7–§8).
- One world state, one execution order: no merge QC, merge leader, sidecar custody, relay
  settlement or drain certificate is needed, because `G`'s own CommitQC orders the merge.
- Every node follows every public lane (member or observer), so the bodies `G` executes are in
  every node's local lane stores through ordinary core sync.

## 1. Terms

- `G` — the global instance: the node's existing Sumeragi instance, height `h`.
- Lane `ℓ` — a `LaneId` of the committed lane catalog. Lane `0` (the anchor lane) is sequenced by
  `G` itself and has no instance. Every other active lane has one instance per incarnation.
- Incarnation `ι` — `H("iroha/sumeragi/lane/incarnation/v1" ‖ network_id ‖ be32(ℓ) ‖
  be64(dataspace) ‖ be64(creation_height) ‖ be64(creation_counter))`; the counter is the number
  of incarnations the chain has created, so `ι` is never reused.
- Lane instance id `I_ℓ,ι` — the core instance id (`sumeragi.md` §3.5) of kind `Lane` and index
  `ℓ` over the lane genesis hash (§2.3).
- Lane height `x` — height in the lane instance; lane genesis is `x = 0` (§2.3).
- Anchor `a(B)` — the `G` height named by lane block `B` (§3.2).
- Lane policy — the governed custom chain parameter `sumeragi_lane_policy`
  (`SumeragiLanePolicy`): freshness bound, merge bound, stall window, the chain parameters pinned
  into new lanes, the fixed lanes with their committees, explicit routes and the autoscale
  settings. Without it the chain has lane `0` only. `SetParameter` validates it (structure,
  pinned parameters, every fixed member's BLS-normal key and proof of possession). Fixed committees
  must be strictly ascending by peer identity, and fixed and elastic committee sizes must be
  `3f + 1` for `1 <= f <= 10`; invalid input is rejected before the committed policy is
  installed, without reordering the signed input.
- `A` — freshness bound: the policy's `anchor_freshness` (default 16), **pinned into each
  incarnation** at creation, so a policy change never alters an existing lane's rules.

An additive native data space catalog transition also registers its fixed Sumeragi lane in
the same transaction. The admitted manifest's exact live committee and proofs of possession
are pinned at the lane's activation height; existing policy bounds, routes and autoscale
settings are preserved. For a chain's first lane, the model-owned `for_chain` constructor
sets freshness to 16 blocks, maximum merged blocks per lane to 16 and the stall window to
64 blocks, and copies the chain's governed consensus parameters. This is on-chain policy,
not node-local configuration. Aborting the transition discards both catalog and lane policy.

Concrete native instruction or contract-address data space targets take precedence over
account and instruction-type routing rules. A non-universal target selects its first
admitted fixed lane, in lane-ID order, with matching pinned data space and committee. A
missing, unresolved, closing or not-yet-active private route is rejected; it is never
executed as universal work. Transactions without a concrete data space target keep the
explicit/default routing rules below. Concrete universal application targets may use only
lanes pinned to universal. Sharing an owner does not merge data space routes. Complete
control-plane batches (`SetParameter`, universal alias-registry and SCCP instructions)
route to lane `0` before logical lane rules. In particular, catalog registration at `h`,
bootstrap at `h + 1` and `EnsureAlias` at `h + 2` can complete without an unrelated
transaction to advance the activation boundary. Application work enters the native lane
only after the global chain has applied `active_from`.

## 2. Lane lifecycle in `G`'s state

### 2.1 Lifecycle record

World holds one `SumeragiLaneState` cell: the lane records (lanes ascending), the autoscale
samples (§6.1), the height of the last autoscale transition, the incarnation counter and the
original staking obligations below. A lane record is

```text
SumeragiLaneRecord {
    lane: LaneId, dataspace: DataSpaceId, incarnation: [u8; 32],
    params: SumeragiParameters,           // the lane's chain parameters, pinned
    committee: Vec<{peer, pop}>,          // canonical order, pinned for the whole incarnation
    created_at: u64,                      // G height of the creating block
    active_from: u64,                     // created_at + 2
    closing: Option<u64>,                 // G close height c
    anchor_freshness: u64,                // A, pinned
    merged: {height, block_hash, result}, // highest merged lane block (lane genesis at first)
    merged_at: u64,                       // G height of the last frontier advance
    rescued: u64,                         // lane-routed transactions G executed directly since
}
```

The state is committed by the `G` block that writes it. A fixed lane is created when the policy
lists it (genesis, or the first block after a `SetParameter` that adds it); an elastic lane by
autoscale (§6). Lane `0` has no record.

#### Original staking obligations

On an NPoS chain, creation also pins a `SumeragiLaneCustody` row to the exact native
instance and incarnation. Its sparse, strictly increasing signer indices support the native
core representation of up to 1024 members, with indices `0..n-1`. This representation does not relax the separate
authenticated lane-state committee-size and canonical-order checks. Each monetary
binding commits the original canonical staking owner, universal account, activation height,
peer and exact retained escrow asset. It never resolves a later registration by public key.
Missing positive custody makes that original signer forensic-only. Elastic lanes pin global
validator custody; fixed lanes pin the canonical staking owner selected for their physical
data space at creation. A fixed committee alone grants no authority over a reused global key.
Sparse signer bindings use immutable shared storage: production pinning admits the exact
backing and control from the original State execution pool before allocation. Cell/World
overlay copies retain that owner without copying the signer table. Decoded bindings remain
untrusted until resource admission; admission itself grants no history or monetary authority.
Fresh State construction and snapshot current/undo handoffs admit both generations before
replacement. Refusal preserves the borrowed source and refunds partial copies; snapshot
retry rereads its unchanged canonical field. The outer whole-State constructor still consumes
its input on failure and does not return a partially built State.

The row uses global creation and retirement heights; native lane heights are not global
occurrence heights. Live incarnations retain their original registration and pending-unbond
custody. The actual removal height `r ≥ c + A + 1` accounts for registered settlement
holds (§6.3). Retirement admits reports through `r + evidence_horizon`
inclusively, and releases custody only after the mandatory penalty phase at
`r + evidence_horizon + slashing_delay`. The installed evidence horizon and slashing delay are immutable, as specified in
`sumeragi_evidence_api.md`; obligation finalization defensively keeps maximum stored fences
without authorizing policy extensions. Unresolved
committed evidence retains the monetary obligation. All retained evidence records, including
terminal replay fences, keep the provenance row until record pruning; terminal records alone
do not extend monetary withdrawal fences. No later account/key registration inherits it.

The row also retains the last globally merged native `(height, hash, R)` frontier. The final
merge in the retirement carrier is captured before removing the live lane record. A retained
frontier cannot regress or change hash/result at the same native height. Monetary attribution
must authenticate every required parent and demotion header backwards from that exact global
anchor; an independently certified local fork cannot select its own branch. Native subjects
whose parent is beyond the retained frontier remain pending or forensic-only until independent
anchored coverage exists. This coverage rule supplies no global occurrence height.

At most 4096 original incarnation rows are retained. Exhaustion defers new lane creation while
existing closing, retirement and ordinary block execution continue. Expired rows are reclaimed
before creation, and the complete table is included in the ordinary lane-state commitment.

Production historical lane-store authority captures its exact original State view, allocation
pool and native tip before releasing State guards and opening the archive. It retains the
original archive read job across local refusal, including its acquired file and partial bytes. The complete authenticated global prefix
must match the captured native tip's carrier, core hash and execution result. Genesis-created
lanes acquire authority only after the actual H2 successor authenticates genesis execution.
The installed schedule retains the original complete creation frame and its prepaid selected
committee/key/epoch graph; immutable record comparison uses a streaming identity rather than a
second lane-record clone. A cancelled request is completed or explicitly rejected before a new
request can replace that original acquisition.

One walk of the global prefix serves every lane. Each carrier commits the complete lane state, so
the walk selects every incarnation it meets and keeps its certificate cursor, one fixed-size row
per incarnation and the authenticated write root of each creation carrier. The next lookup, for
another lane or after new blocks, verifies only the later carriers up to its own captured tip. It
reads the creation and tip contexts from the archive again and checks them against those roots.
The kept prefix is local memory: it is never stored, sent or accepted from a peer, it is dropped
after every refused history, and a prefix of another chain or tip is not continued. Without it a
validator that restarts would walk the whole chain once per lane, and each block that arrives
during a walk would throw that walk away. The lane history thread advances the prefix in bounded
turns while the chain grows, so a lane that opens later needs only the last blocks. Such a turn
grants no authority. Before advancing its certificate cursor, this
reader acquires the exact signed availability table, result witness and canonical resultless
proposal in the original State pool. Partial backing and completed archive bytes survive local
refusal; the independent historical committee still verifies every QC and signed RS16 relation.
Prefix/result graphs, certificate metadata, RS16/BLS scratch and caches, and schedule-returned
configuration clones still require separate resource accounting. A borrowed scan of the
authenticated tip payload checks retained custody identity, immutable policy fences, original
sparse signer bindings and retirement against the original creation owner. A missing reclaimed
row grants historical storage authority only; it supplies no monetary authority.

The production lane observer prunes committed frames and refuses to requeue the same canonical
report. Distinct signed proofs for the same offence still meet the signer replay fence at
admission, including after restart. After verifying a single-signer lane proof
against a committed signer fence, the proposer releases the matching local
frame on the same State generation. Its bytes and original incarnation must
match. Same-batch overlaps, root and multi-signer reports, source failures and
unfinished reads cannot authorize this removal. The committed fence and its
penalty remain unchanged. Proposer selection and follower
admission use the same retained original-cut reader: authenticate the global creation and
admission-parent carriers, restore the signed native branch backwards from the globally merged
frontier, and keep the original payload and demotion-header owners until verification finishes.
The installed attribution records a distinct lane scope and the original creation-time signer
custody. Native lane heights remain native subject identifiers; global admission height starts
the immutable penalty delay. Monetary effects revalidate the exact original registration,
activation height, peer and escrow. An originally unbound member remains forensic-only even if
that key later registers stake. A retired routing owner may still owe its original retained
liability, while a later registration never inherits it.

Pending and terminal records are authenticated against their original admission carrier when
restoring an existing State. Live incarnations keep terminal replay fences; retired incarnations
admit through the inclusive retirement-plus-horizon deadline, and only terminal records strictly
past that deadline can be pruned. Unknown or reclaimed custody rows cannot reopen admission.
The canonical 124-record and 16 MiB proof caps impose deterministic backpressure without eviction;
this bound does not establish sufficient offence availability for every native committee.

Autoscale sample clones retain their original immutable backing. State construction and snapshot
admission charge exact sample backing and its shared control to the original State pool; both
current and predecessor generations must succeed before replacing either. A sample update
precharges only its actual retained suffix and appended row, with the existing positive-u32
window policy unchanged. Refusal leaves the original samples intact. Snapshot retry retains raw
source bytes and redecodes; it does not retain partial decoder progress. Outer lane/custody
vectors and Cell controls remain separate owners.

**Open H3 boundary:** complete decoded-proof and prefix/result graphs, header/QC metadata,
RS16/BLS scratch and caches, outer lane/custody vectors and Cell controls, output model graphs and other World copies still
require complete original-pool allocation ownership. Existing-State restoration retains its
reader across local refusal, but the outer whole-State deserializer still does not retain a
partially initialized State; authenticated accelerated startup restoration remains H4 work.
Nonempty snapshot caches remain prohibited as consensus initialization authority. The connected
component path and its focused checks do not establish the complete H3 or whole-node gate.

### 2.2 States

`Created (G height < active_from) → Active → Closing (c set) → Retired (record removed)`.

- **Active** from `G` height `active_from`: nodes start the lane instance when they apply that
  height (§4.1); the lag of two gives every node the record before the first lane block can be
  merged.
- **Closing** from the `G` block that sets `c` (autoscale scale-in, stall close §6.4, a policy
  that no longer lists a fixed lane or lists it with another committee or data space, or a chain
  without a policy). A fixed lane the policy still lists is recreated, as a new incarnation, once
  its closing incarnation retires. A block `h` that unlists a lane, scales it in or closes it for
  a stall sets `c = h + 1`. A block whose policy still lists the lane id under another role (fixed
  in place of elastic or the reverse), data space or committee sets `c = h`, so the successor
  policy, which routes from `h + 1` against anchor `h`, never sends work to an incarnation it does
  not describe. The role comes from the parent's policy, which routed block `h`; equal committees
  do not carry an incarnation across roles, because each role pins its own staking obligations.
- **Retired** when `G` removes the record at `c + A + 1` (§6.3) or, if a registered
  private-settlement bundle holds the incarnation, when the last hold ends.

Authenticated recovery admits at most `MAX_ACTIVE_EXECUTION_LANES` (1,024) records,
including created, active, closing and held incarnations. After retirement, each creation
consumes one free record slot and any required custody capacity. Fixed lanes take priority
over elastic scale-out. At capacity, closure and retirement continue. A deferred creation
consumes no incarnation number and starts no cooldown.

### 2.3 The lane instance's configuration

The core needs `C_{x}`, `ChainParams_x` for every lane height and an `Init` (§12 of the core
spec). For a lane they are constants of the record:

- `C_{ℓ,x} = committee` for all `x` (BLS-normal keys with the pinned proofs of possession).
- `ChainParams_x = params` for all `x`; `R_x` still commits them (they never change).
- Lane genesis `x = 0`: `block_hash_0 = H("iroha/sumeragi/lane/genesis/v1" ‖ network_id ‖
  be32(ℓ) ‖ ι)`, `R_0 = H("iroha/sumeragi/lane/genesis-result/v1" ‖ norito(the fields fixed at
  creation))`. The record's `merged` frontier starts at this genesis.

A committee therefore cannot change within an incarnation; replacing members means closing the
lane and creating a new incarnation. A pinned member that loses its key stalls only this
lane, and §6.4 closes a stalled lane.

## 3. Lane blocks

### 3.1 Payload

A lane block's payload is the canonical Norito encoding of

```text
LaneBatch { anchor_height: u64, anchor_hash: Hash, transactions: Vec<TransactionEntrypoint> }
```

Each element preserves its complete external, sealed-commitment or sealed-reveal entrypoint.
Lane admission, recent-input deduplication and `LaneResult.tx_hashes` use the canonical
`HashOf<TransactionEntrypoint>`. Merge moves this same carrier into global execution, where
sealed-reveal commitment, salt, deadline and replay checks remain mandatory.

The queue-backed lane selection budget counts each complete cached entrypoint frame,
including its enum envelope, commitment and salt. The inner signed/variant size used
for transaction admission is a separate limit. The lane builder still checks its
actual complete encoded batch against the pinned payload limit.
An unmetered fresh build reuses the final prefix's exact byte count within
that call. The writer checks the actual output length. Before creating signing
custody, the builder rechecks the original lease, clock and anchor hash.
The hash checks read the generation-bound published journal. An intervening
writer requires the regular State read before deciding whether a hash is absent.
The authenticated anchor time belongs to that hash and that attempt. A retry
reads the canonical anchor time again. Metered operations keep all traversals.

It is never empty (work-driven, `sumeragi.md` §6.10): the lane's payload builder answers `EMPTY`
when the lane queue partition (§5) has nothing admissible. Future-only queued work instead
returns a local clock retry, preserving the original queue entries so the driver timer can
resume without unrelated network traffic.

The lane's effective timestamp is
`max(authenticated_anchor.creation_time_ms, max(tx.creation_time_ms + 1))`, using saturating
arithmetic at the timestamp limit. It is derived from the original authenticated anchor and
signed external or revealed transaction bytes; a commitment has no creation timestamp and
contributes no input time floor. No new time field or time commitment is introduced. The proposer
waits while that timestamp exceeds its injected local Unix clock, including after completed
payload encoding and after a clock rewind. It retains the same original batch and funded
encoding across this wait.

### 3.2 Admission execution (execute-before-vote for lanes)

A lane member executes a lane block `B` at lane height `x` as follows; `Valid(R)` or `Invalid`:

1. The anchor is a committed `G` block the node has applied: `anchor_hash` is the hash of `G`
   height `anchor_height`. If the node has not applied that height yet, execution is **pending**
   (the executor answers when it has; the core allows execution to take time, §6.3). If the node
   applied that height with another hash, `Invalid`.
2. Monotone anchors: `anchor_height ≥` the anchor of lane block `x − 1` (from its `R` preimage).
3. The lane is active at the anchor: `active_from ≤ anchor_height` and not
   (`closing = Some(c)` with `anchor_height ≥ c`). A running worker reads `c` from the node's
   applied `G` record of its own incarnation, not from the record it pinned at startup. The `G`
   block that sets `c` is at most `c`, so once the anchor is applied a long-running worker and a
   restarted one reach the same verdict. A worker whose incarnation has retired gets no verdict.
   Cached execution and commit preparation recheck the same applied anchor and incarnation.
   A local refusal leaves the original charged admission in place. Once publication starts,
   its original owner completes the write under the retirement rules in §4.
4. Every entrypoint is for this network and its original signature verifies: the signed
   transaction for external/reveal inputs, or the signed commitment for a commitment.
   Limits, expiry and every
   state check belong to merge execution (§4.3), where `G`'s parameters of the merge height apply.
5. No transaction hash appears earlier in `B`, or in one of the last `W = 64` lane blocks
   (`LANE_DEDUP_WINDOW`) whose anchor is at least `a(B) − A` — a block `G` may still merge fresh
   together with `B`. Once every earlier carrier is stale for `B`, the transaction may be carried
   again: a stale carrier never executes it. Duplicates across lanes, or of transactions `G`
   already committed, are dropped at merge.

`R_x = H("iroha/sumeragi/lane/result/v1" ‖ norito(LaneResult))` with
`LaneResult { anchor_height, anchor_hash, tx_hashes, payload_bytes, next_committee_digest, next_params }`;
`next_*` are the pinned constants (§2.3), so the core's lag-2 rule holds trivially.

Admission is a pure function of the lane block, the lane's own chain (its previous anchor and the
last `W` blocks with their anchors) and permanent facts of `G` (the anchor block's hash and time,
and this lane's record fields, which never change once set),
so every honest lane member computes the same `R_x` whenever it executes. Before caching a
fresh `Valid`, the lane executor applies `sumeragi.md` CT1: with `certified = false`, it returns
local `Failed(ClockAhead)` while its effective timestamp exceeds the injected local Unix clock
plus `record.params.max_clock_drift_ms`. That allowance is bounded by CT4 and pinned for the
entire incarnation. It retains the original available body, one decoded batch and authenticated
admission facts, and rejoins the anchor identity on retry. This timing refusal is never `Invalid`.
A genuine certified re-proposal, CommitQC preparation and authenticated stored recovery bypass
the local guard; they reproduce the same deterministic result. Pure admission never reads
world state and never checks routing: routing is decided at merge (§4.3 step 3), where `G`'s
state is the single authority, so a lane's result cannot depend on how recent a node's view of
the lane set is.

## 4. Merging lanes into `G`

### 4.1 Nodes follow every lane

Every `G` node runs every active public lane's instance: as a member when its validator key is in
the pinned committee, otherwise as an observer (the core commits from CommitQCs and syncs bodies
as an observer, `sumeragi.md` §6.9). Lanes of restricted data spaces are followed by the nodes the
data space policy admits; `G` merges only lanes its validators follow (public lanes in the first
release). A node starts a lane instance when it applies `G` height `active_from` and stops it after
applying the retirement height.

For installation history (`sumeragi.md` §7.4 rule 2), the first possible signing height is
the incarnation's committed `active_from = created_at + 2`. A lane created after the node
started qualifies on that test. So does one created but still ineligible at the startup
bound, including a fixed genesis lane at global height 1. Using creation alone there
would leave every founding member unanchored at height 3. Neither a reused lane number nor
a zero merge frontier proves freshness. Closing retains the same incarnation and its history.

The check can withhold authority even before activation if a global signing record is
ahead of the applied tip. An import mark after global installation also bars automatic
initialization of future lanes for that key, even after id repair. Such members need R2
for each missing record. More than `f` members in that condition can stall a new committee
and require key replacement. This can accumulate across separate quarantines.

### 4.2 The `G` payload

A `G` block payload carries, besides its ordinary transactions (lane 0):

```text
LaneMerge { lane: LaneId, incarnation: [u8; 32], from: u64, to: u64, tip_hash: Hash, tip_result: Hash }
```

for each lane with new certified blocks: the next contiguous lane heights `from = merged + 1 ..= to`
that the leader's node has committed. The payload carries them in its execution context
(`SumeragiLaneMergeSection`), lanes in ascending `LaneId`. Limits: at most `max_merge_blocks`
(policy) lane blocks per lane, and the block's own transactions plus its fresh merged blocks fit
the block's **input slots**, so a `G` block's execution stays within its input budget and its
executed wire within `max_executed_wire_bytes`:

- The block has `capacity` slots: the on-chain transaction cap and the execution output's
  network input capacity, whichever is smaller.
- Each own transaction takes one slot. Its bytes are part of the proposal, which is at most the
  block's scheduled `max_block_bytes` (`M`).
- A fresh merged lane block with `n` transactions and authenticated lane payload length `b`
  (its header's `payload_len`) takes `max(n, ⌈(b + n·C_input) / slot_bytes⌉)` slots, where
  `slot_bytes = ⌊(W − M − O − C_fixed) / capacity⌋`, saturating at zero. `W` is the execution
  output's `max_executed_wire_bytes`, `O` its `max_total_output_bytes`, `C_input` is
  `MERGED_INPUT_OVERHEAD_BYTES` (1 KiB: the execution context and framing a merged input adds)
  and `C_fixed` is `EXECUTED_WIRE_FIXED_RESERVE_BYTES` (1 MiB: signatures, result framing and
  the AXT snapshot) plus 48 bytes per permitted output row for the output-merkle leaves. A stale
  or malformed merged block, and a block without transactions, takes no slot.
- A fresh merged block whose cost alone exceeds `capacity` fits no `G` block at this height (for
  example after a governed `max_block_bytes` increase, or from a Byzantine lane quorum). It takes
  no slot and is merged without effect, like a stale block (§4.3), so it never stalls its lane.
  A lane selects no more queued work than one `G` block merges at the next global height
  (`QueueLaneTransactions::candidates`), so honest frames fit under unchanged parameters.

Exceeding the slots makes the `G` block `Invalid`. The slots bound the merged bytes by
`W − M − O − C_fixed`, and the parameters keep that budget non-negative: genesis, every
governed parameter change and snapshot restore refuse a successor `max_block_bytes` with
`M + O + C_fixed > W` (`ExecutionOutputPolicyV1::validate_block_bytes`). FASTPQ transfer transcripts and AXT envelopes, which also grow with
executed inputs, are not yet inside `O` or `C_fixed` (a `TODO` with the resource owner).
The leader rotates the first certified lane by height. It budgets optional merges
alongside directly routed work and fills the remaining slots from the Global FIFO.
A block with merges and no
transactions of its own is work: lanes never wait for lane-0 traffic.

The Global builder may reuse the exact packed length once for the same
unmetered proposal and original allocation pool. A certified range with
`merged_count = 0` is already part of that proposal. The writer can fill
the exact funded destination directly, subject to the current archive limit
and full canonical length check. A nonzero count requires the ordinary
projection of the original prefix and header roots. A retry without completed
bytes measures again. A completed lend still requires the original ranges,
physical parent, admission and Queue checks.

When scanning a contiguous prefix, the proposer retains the last accepted
height, certified hash and result after accounting for the frame's slots
and time floor. It releases that decoded batch before reading the next one.
Execution independently authenticates and expands the selected ranges.

A fresh builder samples the number of verified ballot carriers in its local
admission index, capped at `b0 = min(B_work, floor(B_bytes / 425,984))` under the
parent's input policy. The global request runs the bounded expiry check before
sampling once and keeps the result on storage retries. A lane samples after
its bounded queue scan retires due entries, so that scan can use the released
slots. For a positive ballot count `d`, the reserved amount is at least `d + 1`.
The extra slot gives other direct work an opportunity.

With `L` lanes admitting the current anchor and at least two input slots, the
builder also counts ready direct inputs up to `ceil(capacity / (L + 1))`.
These include lane-0 work and transactions already eligible for rescue (§5.1).
Future timestamps and ballots do not count. The hint inspects at most four
block widths within the bounded FIFO page. Global samples the head without
advancing its selection cursor. Its final selection can wrap a lane-only suffix
within the same scan limit. An empty response ends that offer, so the next
request samples again even at the same height and view. Refusals retain the
original sample. The lane builder uses its current page. The larger of this count and the ballot
reservation reduces the optional merge and fresh frame target, down to zero.
With no demand the full capacity applies. One indivisible lane input may exceed
the ordinary target within the original ballot and wire limits. The hint confers
no admission, alters no expiry or rescue time and never changes certified cost.
The first positive-cost certified frame still has the full capacity. This can
temporarily reduce direct capacity. Zero-cost frames retain their original
treatment. A lane input that no longer fits stays queued under the existing
expiry and rescue rules (§5.1). No attempt, due index or pulse request enters
the calculation. Queue contents cannot trigger early rescue or change
lane validity.

Before taking a new Queue selection, a lane reads its own incarnation's merged
height and the applied Global anchor together. The Queue view must still be at
that anchor height before scanning. If Global advanced, the builder resamples
the frontier and rotation before taking any lease or moving its cursor. The
original publication fence covers changes during and after selection.
With `L` lanes in the next merge
rotation, it may build up to `min(LANE_DEDUP_WINDOW, max(1, floor(A / L)))`
heights ahead of that frontier. This keeps outstanding fresh frames within
the recovered duplicate window. Under the service assumptions of §4.4, those
rotations fit in the freshness interval when `A ≥ L`. A shorter interval still
permits the next frame. A full window leaves the original admissions queued.
When a merge or a shorter rotation raises the limit for the same live
incarnation, the runner signals that driver to check for work again. The
signal grants no authority. Each fresh selection, including after a new view
or restart, checks the committed frontier. The limit never invalidates
received frames, retained selections, certified re-proposals or replay.

Each certified frame requires authentication even when stale. In view zero the
local builder uses the full per-lane limit. In a later view `v`, a fresh build
additionally limits the total selected frames across lanes to
`max(1, floor(max_merge_blocks / 2^v))`. This bounds repeated verification
as the backlog grows. The rotating first lane still has the full transaction
capacity for its first readable frame. Empty lanes consume no frame allowance.
The same request keeps its bound through retries, and the next height starts
with the ordinary view-zero policy. This choice applies only to fresh proposals.
Locked proposals, incoming verification and replay keep the exact certified ranges.

The section also declares a **time floor**: one millisecond after the latest creation time among
the transactions of its fresh merged blocks. The block's canonical time is at least the floor
(besides the parent-plus-cadence rule and its own transactions), so every merged transaction
precedes the block that executes it, and the proposal alone still fixes the time. Execution
recomputes the floor from the lane blocks; a different declaration makes the block `Invalid`.

### 4.3 Merge execution

`G`'s executor, for a `G` block at height `h`, after its ordinary preamble:

1. For each `LaneMerge` in order, the node's lane store must hold committed heights
   `from ..= to` (the executor waits up to `E_max`; until then execution is pending and retried —
   lane sync fetches them, and a lane CommitQC for them exists, so bodies are available from the
   lane committee). A `LaneMerge` out of lane order, whose lane has no record, another
   incarnation, is not active (`h ≤ active_from`), whose `from` is not `merged + 1`, whose `to`
   block or result differs from the lane's committed block, or which violates a limit makes the
   `G` block `Invalid`. A certified lane block whose payload is not a lane batch (only a
   Byzantine lane quorum certifies one), or whose slot cost exceeds the block's capacity
   (§4.2), is merged without effect.
2. **Freshness:** a merged lane block is *stale* when `anchor_height < h − A`. A stale block is
   merged — the frontier moves past it, so a lane never stalls behind an old block — but its
   transactions are not executed; they stay pending in the queue and are proposed again. (Lane
   members refuse blocks anchored at or after a closing height `c`, so no merged block is.)
3. The transactions of the fresh merged lane blocks are executed in order — lanes ascending,
   lane heights ascending, transactions in batch order — after lane 0's transactions, exactly as
   if they were one ordered list in the `G` block: the executed block is the proposal with these
   entrypoints appended (`merged_count` records how many; removing them recovers the proposal).
   Parent-service QC and signer custody retain the checked original proposal-header identity
   across this expansion. They still require the same admitted QC allocation, allocation pool
   and native parent cut; expanded execution roots cannot replace that source identity.
   Native schedule continuation custody is prepared after authenticated expansion and before
   World acquisition, against the exact expanded execution header and the same State generation.
   Rollback retains that graph for the original attempt; retries reauthenticate the original
   proposal and recheck the expanded header, root, pulse and pristine schedule before lending it.
   Each transaction retains its complete `TransactionEntrypoint`: `External`, sealed
   commitment or sealed reveal. A merged transaction is dropped — no effect, no fee, not in
   the executed block — when `route(tx, state before h)` (§5.1) is not the lane that carried it
   (*misrouted*), the chain already committed its original carrier or the reveal's signed-work
   alias, or its work duplicates an earlier admitted entrypoint. External transactions and
   reveals with the same inner signed transaction are duplicates across the global prefix and
   all merged lanes; commitments are duplicates by commitment digest. A commitment's
   `reveal_after_height` must be strictly greater than `h`. Other stateless refusals are a
   signed creation time at or after the block time, or failure of the original network,
   signature, limit or expiry checks at that time. Commitments have no signed creation time.
   Dropping instead of invalidating keeps a lane committee from blocking `G` with a
   transaction `G` refuses. Every other original carrier executes and its outcome (accepted /
   rejected with reason, fees as usual) is committed in `R_h`. The original salt, reveal window
   and pending-commitment checks remain stateful execution checks; rejection retains the
   original carrier in the executed block. Admission at the lane does not guarantee acceptance:
   state may have changed since the anchor. Refusal of the original finite scratch budget
   defers the local merge for retry with the same source; it does not deterministically drop a
   transaction.
4. The **lane step** (in the execution output's finalizer, with the schedule step): the merged
   frontiers advance to `to` (`merged_at = h`, `rescued = 0`); the block's lane-0 transactions
   routed to another lane add to that lane's `rescued`; the load sample of §6.1 is recorded;
   lanes at their retirement height are removed, except an incarnation a registered
   private-settlement bundle references (§6.3); fixed lanes are reconciled with the policy;
   stalled lanes close (§6.4); at most one autoscale transition applies (§6.2–§6.3).

FASTPQ execution-source capture freezes these same committed native lane incarnations before
block-start effects. At height `h`, a nonzero lane uses its exact record only while it admits
anchor `h - 1`; lane 0 retains the global chain's original incarnation. Physical storage catalogs
do not grant execution-lane authority, and later lifecycle effects cannot change that frozen scope.

**Execution is serial.** Step 3 fixes both the result and the execution: every node runs the
merged transactions one after another in the canonical order (`iroha_core::state::output_network`).
Within a `G` block only stateless checks (signatures, Merkle roots) and transfer-digest
preparation run in parallel. No conflict scheduler runs in production, and lanes add no
execution parallelism (§0, Scaling contract). A deterministic parallel executor would shorten a
node's time to the same serial result without changing that ceiling; it is not implemented.

A lane block that is stale when merged, or that is still unmerged when its lane retires, has no
effect; its transactions stay in the nodes' queues (§5.3) and are proposed again.

### 4.4 Why this is safe

- `G`'s CommitQC fixes the merge set and order; every honest `G` node executes the same
  transactions in the same order (the lane blocks are fixed by their lane CommitQCs, and the tip
  hash and result bind them). World state therefore stays a deterministic function of `G`'s
  committed chain.
- A lane's safety (one block per lane height) comes from its own core instance; `G` validators
  check nothing about lane signatures beyond their own nodes' lane commits, which are the core's
  commits under the pinned committee.
- A Byzantine `G` leader can only choose *how much* of each lane to merge (not reorder or alter
  it). The builder respects both the per-lane merge limit and the remaining input slots.
  Given a stable rotation of `L` active lanes, a target `d` native heights ahead
  is reached within `d × L` committed global heights if the winning proposal follows the
  rotating builder at each needed first slot, each next certified frame is then readable
  and fits the full slot capacity, and the per-height consensus assumptions hold. Every
  readable frame fits: one whose cost exceeds the capacity is merged without effect. A locked
  re-proposal retains its original merge section. The [Lean proofs and assumptions](../formal/lean/README.md#public-multilane-consensus)
  cover certified range agreement, ordered replay and this conditional frontier bound.

### 4.5 Storage and sync

The node's Kura stores `G` blocks as today and, per lane incarnation, a lane block store with one
certified frame per lane height (the same `KuraBlockStore` shape, under the lane instance's
storage identity). A `G` frame is committed only after the lane frames it merges are durable
(append order), so replay after restart re-executes `G` blocks from local lane frames. A syncing
node syncs each lane instance alongside `G` and executes a `G` block once its lanes reach the
merged tips. Retired incarnations keep their frames throughout the governed `G` replay
interval and its undo and evidence dependencies as described below. Opening a lane store
enumerates its contiguous frames and
authenticates and synchronizes only the durable tip frame; every lower frame carries its own
CommitQC and availability evidence and is authenticated by the read that first uses it, so an
opening costs one frame whatever the lane's history.

Retirement releases the node's registry owners after stopping the driver and its recovery
job, including failed store openings that never started a driver. Their original funded
buffers and exclusive locks are released; outstanding authenticated readers keep their
ready-store ownership until finished. Historical openings after retirement keep their own
recovery progress across subsequent lifecycle checks. This owner cleanup does not delete
certified frames. A retired running driver's already-admitted publication stays with its
exact store and original allocation pool. Before any worker starts, that pool admits one fixed
completion control and one release registration for the driver's original joiner. That joiner
binds an unforgeable store owner and acknowledges readiness before the first append. Owner
admission checks the exact instance and allocation pool; concurrent, repeated or ended-owner
binding cannot replace the original. An ownerless or stopped append refuses before native I/O
or installation of retained write state. Each admitted append keeps an inline permit through
all its original I/O and refund guards. After explicit retirement, every append permit ends
and all original workers physically join before the same joiner continues the pending write;
no new worker, replacement body, certificate or authority is admitted. The move-only
refusal stays on that thread: actual capacity release enables its retry, and source-less
failures use the configured local backoff. The lifecycle retains the original driver,
excludes it from delivery/status, and prevents a new incarnation of the same lane from
starting until both joins and publication complete. A failed handoff or joiner unwind
retains the original store and does not advertise successful retirement. Ordinary startup
refusal closes its channels and physically joins every acquired worker and the original
joiner before reporting failure. An original worker or binding panic takes precedence over
a generated readiness diagnosis; its exact payload is propagated after cleanup. Drop during
an existing unwind performs cleanup without starting another panic. Stop before or during
binding cannot acknowledge live append readiness or lose its original completion wake.

Every continuation keeps the original nonblocking state-mutex probe and runs outside
registry/running maps. Materialized frames do not advance the durable tip before their
original synchronization succeeds. Final shutdown cancels further retries and joins
original work, including any native syscall and admitted append permit already in progress.
It rejects new permits and drains existing ones without another publication retry. It does not clear an
unfinished store write or claim it durable: the registry retains that original pending
store, whose ended owner cannot be rebound or revived by reconciliation. The store retains
only funded notification state, while coordinator and job retain store custody separately;
there is no ownership cycle. Its exact control charge remains until the final store owner
is released. Process exit does not make unflushed in-memory work recoverable; startup continues
to authenticate only available durable artifacts through the existing recovery path.

Runtime lane startup admits one fixed completion/control and original release registration
from the State allocation pool before starting its intended driver joiner. That same joiner
performs authenticated store opening, record installation, certified-history reads, retained
executor recovery and body-store opening. Resource retries retain the original prepared
inputs and refusal; they do not reconstruct a completed executor or clone its grants.
The lifecycle checks the exact current incarnation and applied activation height before
acknowledging worker creation, then checks current eligibility again before exposing ingress.
Unactivated, cancelling and terminally refused generations expose no live status/handle and
continue to exclude another incarnation of the same LaneId while that generation is current.
After committed retirement, only successful original physical joins and completion of
its already-admitted publication release that exclusion. The same startup joiner retains
that job before activation, through unexposed Ready, and after ordinary worker-creation
or readiness refusal. Every acquired prefix must join successfully before publication;
a worker panic retains its original failure and cannot authorize replacement. Final
shutdown instead stops the same prepaid job and preserves unfinished store custody.
Transferring Ready transfers its final-shutdown authority too: dropping the empty startup
observer cannot stop the running owner. Transfer and cancellation claim the worker owner
under one completion lock: a transferred owner always reaches its original joiner, while
cancellation takes untransferred workers for cleanup outside that lock.
Ready transfer also reissues the existing
coalesced transaction wake, covering arrivals before the new handle was exposed. No additional
physical worker, stack setting or resource limit is introduced. Initial control admission uses
the existing lifecycle cadence; admitted resource retries use the existing driver backoff.
Final shutdown can still wait for an in-flight syscall.

Read-only certified-frame inspection moves its exact retained read out of the short
selection mutex before I/O, decoding or final authority destruction. An inline in-flight
slot rejects concurrent or reentrant selection with `WouldBlock`; the original owner
restores that same selection after refusal or unwind without another allocation or authority
lookup. This changes no writer custody, certificate verification or history-deletion
authority.

Registry continuation only notifies the exact admitted original publication owner outside
its selection lock; it never begins publication I/O. Direct native publication callers must
also bind that original joiner before append. A retained write therefore keeps its already
admitted continuation owner even when no running or starting protocol driver is registered.
Final-stop owners remain terminal and require actual authenticated restart of durable frames.
Historical openings and authenticated reads are synchronous on their owning worker.
Production global merge selection, execution and replay call them on the existing serialized
State executor, whose request queue holds at most one waiting request. Runtime lane opening
runs on that lane's original startup joiner. Lifecycle reconciliation neither opens historical
stores nor advances their recovery; its bounded registry pass only notifies publication owners
and releases eligible runtime ownership. Each pass inspects at most its initial owner count;
new owners can wait for the next lifecycle check. Final shutdown waits for original native
operations to finish. Runtime owner retirement grants no additional history-deletion authority.

Proposal-tip discovery records only applied-incarnation interest, including a closing lane's
certified merge backlog on nodes with no active lane driver. A local refusal keeps the exact
opening until completion or committed incarnation retirement; an abandoned tip probe does not
create an independent historical reader. Explicit historical `store`, `wait_for` and `block`
consumers still preserve their original retry custody. Each original global build owns one
funded proposal-read scope, admitted lazily from its State pool and retained through resource
refusal and incidental State publication changes. The build parameters and actually applied
parent identify that request before payload assembly has a scope. Actual request replacement,
explicit matching discard/rejection, successful parent commit and final worker shutdown cancel
its proposal interest. No pending or refused commit cancels a still-owned request.
An incoming authenticated global candidate has a retained read request outside the signature
decoder and execution overlay. Fixed instance, height, view and block-hash coordinates select
cancellation interest; they grant no authority and duplicate no body/header/source metadata.
The original decoder retains and compares the complete available source before this handoff.
A candidate with actual lane references can move the same local request after scheduled
source/header and applied-parent checks; this transfers interest only, leaving native source,
height, schedule, QC and original-pool checks intact. A candidate without lane references
leaves local publication interest unchanged. Deferred execution and high-PQC keep entries
retain the exact incoming request; exclusion, matching rejection, authenticated replacement,
completed lane expansion and final worker shutdown retire it.

Incoming expansion uses the same explicitly scoped load algorithm for writable stores and
read-only replay sources. A read-only source gains no local proposal or tip authority. Its
short ownership mutex serializes cancellation with parking the original native operation;
I/O, authority destruction and refunds happen outside that mutex. Unfinished store openings
record runtime, historical and request interest independently. Request-only cancellation
releases an idle opening, and the last active recovery caller acknowledges cancellation after
releasing its progress guard and Arc. An independent historical join keeps that same recovery.

Ready read and batch slots retain their exact native job/body, source, schedule and request.
A same-height historical joining read independently promotes only that slot; proposal cancellation
cannot clear it. Another live proposal cannot consume the retained refusal. A cancelled request
may transfer only its exact compatible height to another proposal; a foreign pool or incompatible
height cannot acquire it. The existing global worker invokes bounded source cleanup at request
cancellation. It selects original store Arcs under the registry map, releases cancelled slots with
separate nonblocking probes, and drops all read/authority owners outside map and native guards.
A busy original native operation inherits cleanup at its own return, after releasing its guards.
Cleanup rechecks the same monotonic request control after unlocking; one bounded matching
retry closes cancellation during the original flag observation without revoking historical
promotion or a replacement request.
Only a physically idle Ready owner with no live driver/joiner/reader Arcs or pending work can leave
the registry, and only at its incarnation's retirement, an explicit release or final shutdown.
The node's single global worker serializes proposal source calls and cancellation; cancellation
releases cancelled read slots and request-only openings, never a Ready owner of an applied
incarnation: startup replay and nodes with no local lane driver merge from that same store block
after block, and a reopening would authenticate it again. An independent
live caller keeps the store lock until its existing explicit release or retirement boundary. Its
native completion guard releases cancelled read allocations, not registry ownership on behalf of
that caller. None of these runtime releases deletes certified disk history.

The registry map only selects or publishes a per-key owner. Directory establishment,
tip authentication, RS16 restoration and native synchronization run outside that shared
map. A busy same-key recovery returns WouldBlock and retains its exact original opening;
ready disjoint lanes remain available. In-flight opening Arcs pin runtime retirement until
the caller returns, while a historical join records its interest under the map before
attempting recovery. An idle runtime-only refusal can then be cancelled by reconciliation.
A caller that retained the opening before Ready publication joins that same completed
store, without creating a new native lock or source graph. Original-pool notifications
follow both the map and per-key recovery guards.

Direct evidence ancestry reads likewise retain the original instance directory and every
ancestor across all frame reads and local refusals. Each frame opens through those retained
descriptors; a late namespace refusal keeps the exact completed funded body and CommitQC for
same-owner retry, and completed evidence rejoins the directory before attribution. Independent
inspection and evidence readers hold a shared lock on the first immutable frame throughout
the read. A single-frame inspection checks the original file identity through the
last byte. A retry decoding or authenticating frame one keeps its funded bytes,
locked descriptor, original directory and schedule even if that file is renamed.
Higher frames still recheck the independent frame-one anchor. Store readers retain
the original writer lock, including delayed body reads.

An authenticated Global validator can miss an entire public incarnation while offline.
After retirement, a peer still applying a Global carrier may need its first lane
certificate to start catch-up. A separate read-only worker answers unrouted control
frames from the current Global committee. A live driver's decision takes precedence.
The worker checks the authenticated Global root, the original universal data space,
the serving member's original committee, the contiguous merged range and retirement
in certified history. Reusing a lane number grants no access to a different incarnation.
Neither a physical file nor a data space catalog entry establishes authority.

Each lookup retains a single funded archive scan across local refusals. It
processes one Global carrier per turn and rejoins the verified tip of its
original prefix to the committed journal. Later appends can proceed during
that scan. If Kura reports a missing carrier while its recent cache grows,
the reader retries the same index with the original scan. A stable absence
fails. The cache length cannot authorize a response or extend the captured
prefix. Only an authenticated retirement and positive merged frontier
qualify. The worker refreshes the reader set on publication and checks it
again after preparing each row, immediately before sending or retrying.
It releases an idle reader’s cached schedule after five seconds. The
per-peer serving budget, metadata and payload queue limits still apply.

For a Status at a missing height the worker sends the original CommitQC at that
height. A sync request can fetch one matching entry. A payload request must name
the exact block hash and receives the original manifest and actual signed RS16 rows.
The historical reader holds the first-frame lock through delivery. A read of
frame one must open the same file as the lock, even if a second file contains
identical signed bytes. Each admitted
request retains its own read, row cursor and transport receipt through local refusal.
Only admitted bytes consume the peer's serving credit. Committee changes invalidate
old recipients. The worker has no signing or voting path and creates no store.
Missing or reclaimed history cannot be synthesized from a successor incarnation.

Physical cleanup is confined to private startup after complete-State restoration authenticated
by the certified successor, replay, the archive barrier and cold verification. Genesis replay
retains every frame. The governed history boundary must already be covered by the restored
height and agree with Kura's original locked journal, genesis and durable boundary record.
The verifier walks the certified global prefix through the exact native execution result
and checks carrier hashes against the durable journal.
It releases only an original incarnation retired strictly before the floor's predecessor,
with no live record, retained custody (including evidence) or merge anywhere from that
predecessor through the durable tip. The certified poststate at `floor − 2` must already
exclude the original incarnation, even if its scheduled height passed earlier. A
replacement with the same lane number has its own
instance and storage.

Cleanup skips registered owners and requires nonblocking exclusive custody of both locks.
It checks the complete contiguous file namespace and authenticates each frame under the
original historical committee, exact commit certificate and signed availability before
unlinking its original private file. Deletion proceeds from the highest frame down, leaving
a contiguous prefix on interruption. A later verified startup repeats the checks. Missing
authority, changed paths, resource refusal and live readers retain the affected frames.
The custody lock, signing records, global carriers and context archive remain in place.

## 5. Routing and the queue

### 5.1 Routing function

`route(tx, state) -> LaneId` at global height `h` uses only committed state. A lane is
*admitted* at `h` when its record admits blocks anchored at `h − 1`, the tip a block at `h` is
built on — so a lane receives traffic only once the global chain has applied its activation
height (and its instances run), and none from the height after its closing height. The policy's
explicit routes come first (an account matcher and/or an instruction matcher; the target is lane
`0` or a fixed lane, and a target that is not admitted sends the transaction to lane `0`);
otherwise the default route is sharded over lane 0 and the admitted elastic lanes by
`H(tx.authority) mod k` (authority-based sharding keeps one account's transactions in one lane,
preserving their order). A node routes new transactions with its latest applied `G` state; `G`
re-evaluates the route at merge (§4.3 step 3), so a transaction routed just before a lane opened
or closed is dropped as misrouted without effect, stays pending in the queue and is re-routed.

**Application policy.** A native lane determines ordering and execution provenance; the
transaction's physical application profile is independently selected by the deterministic Nexus
routing policy over the current execution state. Queue admission applies that physical profile,
and merge execution resolves it again. The physical plan must contain exactly one route; the
current executor rejects multi-route plans. Its data space must equal the authenticated native
execution route's data space. Manifest readiness, governance hooks, privacy, compliance and fraud
checks use the exact physical profile, including when its numeric lane identifier collides with
a native lane identifier. Execution source identity and output custody retain the native lane
and incarnation. Neither a catalog-order choice nor a sibling lane in the same data space
substitutes for the selected application profile.

A private root executes contracts only through their exact address. Raw `Ivm` and `IvmProved`
name none, so `route` gives them no lane there and no proposer takes them. Queue admission
refuses raw `Ivm` from the same committed root scope with
`PRTRY:ADDRESS_BOUND_EXECUTION_REQUIRED`, at submission and for gossip, before it takes a queue
place or a fee reservation. `IvmProved` is refused earlier on every root. A block that still
carries such code commits
`NotPermitted("private roots require address-bound contract execution")`. A root scope that
could not be read defers the input and is no refusal.

A Global root that activates the `deployment_route_policy_v1` Parameter definition
installs the all-zero disabled value. A subsequent authorized parameter change can
bind one nonzero data space ID, restricted physical lane and SNS ownership generation.
At the first matching unscoped universal `smartcontract::deploy` rule only, the
physical planner specializes that rule for an all-native first-install batch whose
grant owner, active root lease and exact root `admin` account alias agree with the
authority at the ledger time. Every instruction must target that same data space.
Older selections, disabled values and other bodies keep the original ordered policy.
The native lane, committee, manifest, signature, namespace permissions and execution
checks remain independent. Clear the value before retiring the definition.

The configured genesis signature authenticates bootstrap inputs before execution. Each input
carries a private admission capability bound to its exact header, transaction hash and position,
usable only while committed history is empty. This capability exempts that input from runtime
fraud-assessment metadata, which the canonical genesis envelope cannot carry. Ordinary execution,
including an isolated component with a height-one header, retains the configured fraud policy.

**Rescue.** `G` does not enforce routes on its own transactions. A leader includes a transaction
routed to another lane once it is older than `2A` global block times (by its creation time
against the parent block's): a stalled lane cannot hold transactions, and each rescued
transaction is committed evidence of load the lane is not serving (§6.4). A transaction both
rescued and carried by a lane executes once; the later carrier's copy is a duplicate. A rescue
is packed within `G`'s own selection budget (`max_block_bytes(G)` less the proposer reserve). A
coherent committed policy requires the transaction cap plus the global proposer reserve to fit
`G`'s payload limit, so every admitted transaction fits the full global selection budget. A
smaller lane budget or the space remaining after other global proposal contents can defer a
queued input; rescue carries it only when enough space remains
(`specs/zk_resource_contract.json`, `stage_decisions`).

### 5.2 Queue partitions

The node retains one admission FIFO. Each lane worker scans it independently and derives
its partition from committed routing at selection time. A worker checks its exact incarnation
before selecting work. A replacement at the same lane ID cannot borrow the original worker's
lease. Admission, gossip limits, charges and expiry remain per node.

Within an unmetered FIFO scan, a builder may reuse the successful I105
conversion of an identical account pattern in the first eight route positions.
It compares the current authority on every match. Body, alias, instruction,
data space and activation checks still run for each input. No route decision,
refusal or parsed ID survives the scan. A metered read always pays its own
conversion cost.

For a fresh global fill the same FIFO has two indexes, one for verified Parliament
ballots and one for other residents. Each admission occupies exactly one of them.
When ballots are resident, their page takes at most 256 positions and at most half
the bounded scan rounded up. The remaining positions sample ordinary work. Each
partition visits entries in admission order. When a partition exceeds its page,
the oldest half of the page stays first on retries. The other half advances
past ineligible rows using an independent cursor that survives removals.
A finished partition revisits its oldest rows and samples later admissions
without restarting its sweep until both partitions finish. With zero direct
slots the global proposer leaves both cursors alone.
Ineligible candidates still count against the scan. Every retained handle must
match the original admission.

The proposer offers eligible ballots first, up to `b0` at the committed parent.
Each selected ballot takes one global input and reserves 263,168 bytes in the
transaction payload allowance, including its framing. It also consumes its full
proof reservation and actual verifier input bytes. Unused offers leave room for
ordinary work. A packed ballot consuming the last slot of the local execution
sizing hint preserves a single ordinary probe within the hard limits. An empty
offer, skipped ballot or ordinary input cannot enlarge the hint. Available
global wire, transaction, FASTPQ, execution and scan limits continue to bind.
These local rules do not guarantee inclusion during a certified backlog, under
unavailable leaders or when hard limits cannot fit both classes. The validation
of received and locked blocks is independent of these queue and packing choices.

Gossip keeps one FIFO position per scheduled admission. Duplicate notifications
keep the first position, so work deferred by a frame limit stays ahead of resends
from the same batch. Removing an admission releases its position
under the same index lock. A delayed admission notification cannot schedule a
later admission of the same hash. Each poll samples at most one maximum
gossip message of admission identities before resolving any routes. A
concurrent retry cannot fill a different admission's retired position.
Temporarily unroutable admissions move to the tail, so the next poll can
reach the remaining work without retaining the lifecycle view across polls.
Before each directed send or public broadcast, the sender checks every
sampled admission and its expiry under the Queue mutation fence. The same
stable State publication must span route, visibility and recipient selection
through this check. The fence is released before transport. A stale batch
receives no new send credit. Delayed retries store the original Queue
incarnations and resolve routes again when sampled. Removing an admission
and adding the same hash cannot transfer its retry to the new admission.

Each pass covers only admissions present when it starts. An entirely ineligible window with
more entries schedules the same worker's bounded retry, without advancing another builder's
cursor. Future inputs arm a clock retry only on their own route. An empty pass across a State
publication or Queue admission change retries from the front. This also covers a new view
when the old build received the admission wakeup. Successful selection restarts at the front
on the next build, so a capacity limit leaves the suffix available in FIFO order. The global builder
keeps its own scan and rescue policy (§5.1). These local cursors confer no consensus authority.

After sizing, the lane builder and its asynchronous first-signature task share the
same funded admission table. A refused allocation leaves the original builder and
encoded bytes available for retry. Before reserving a fresh view, Core probes that
same lease without blocking. After a busy Queue defers a nonempty build,
Core waits up to the shorter of the local build timeout and the chain payload
retry interval, even if the driver has already signaled readiness.
The builder retains the original admission, encoded bytes and charge while they
remain current. Before signing a fresh proposal the signer independently rechecks
the original Queue rows, their expiry and the State publication that authorized that
incarnation. Re-admission of identical bytes cannot revive a withdrawn selection.
A certified reproposal or recovery of an authenticated reservation remains bound to
its original body and authority without depending on the previous process's Queue.
Successful lane apply releases the local builder through the applied height, even
if another view won. Any outstanding signer keeps its own share charged until it
finishes. This does not remove the transaction from the Queue.

### 5.3 Retirement from the queue

A transaction leaves the queue when a `G` block that executed it (merged or directly) is applied.
It is not removed when a lane block containing it commits: until `G` merges that block the
transaction is still pending, and if the block is never merged it is proposed again. The lane
payload builder skips transactions already in committed-but-unmerged lane blocks of that lane.

## 6. Autoscale

All rules run in `G`'s execution with committed data only; every node computes the same decision.
Parameters are the policy's `autoscale` settings (elastic range `[min_lane, max_lane_exclusive)`,
data space, committee size, per-lane target throughput, window, scale-out and scale-in
utilization in per mille, cooldown); at most one autoscale transition per `G` block.

### 6.1 Samples

Each `G` block appends a sample `{height, time_ms, transactions, lanes}` — the transactions it
executed from lane 0 and the elastic lanes, and the number of default-route lanes (lane 0 plus
the admitted elastic lanes) — keeping the last `window + 1`. The sample describes the block as it
was routed: a lane counts when the parent's policy made it elastic and it is admitted at the
block's height (it admits anchor `h − 1`, §5.1), even if the block's own transactions replace
the policy or the lane step then closes the lane. Utilization over the window is

```text
Σ transactions / Σ (interval_ms × lanes × per_lane_target_tps / 1000)      (per mille)
```

over the last `window` sample intervals. Blocks are work-driven (no empty blocks), so a long
block interval means idle time, not saturation: latency is not a load signal, and utilization
already counts the idle time as unused capacity. `per_lane_target_tps` is a routing target, not
global capacity: the global chain executes at most `capacity` input slots per
`block_cadence_ms` whatever the lane count (§0), and scale-out never opens a lane whose target
would exceed it (§6.2).

### 6.2 Scale out

When utilization is at least `scale_out_permille`, the cooldown has expired and a free elastic id
exists, execution creates a lane record: the lowest free id, the autoscale data space, the
policy's lane parameters and `A`, a fresh incarnation, and a committee of `committee_size`
global validators live at `h` with their registered proofs of possession, ranked by
`H("iroha/sumeragi/lane/committee-rank/v1" ‖ ι ‖ key)` (so successive lanes spread over the
validator set) and stored in canonical order. If fewer validators are available, no lane is
created. Scale-out never exceeds the global execution ceiling (§0): no lane opens when lane 0,
the open elastic lanes and the new lane together would target more than
`⌊capacity × 1000 / (block_cadence_ms × per_lane_target_tps)⌋` lanes, `capacity` being the `G`
block's input slots (§4.2). More lanes than that add instance, certification and merge cost
but no throughput. The ceiling never blocks scale-in.

### 6.3 Scale in and retirement

When utilization is below `scale_in_permille` (strictly below `scale_out_permille`, so a
transition never immediately reverses) and the cooldown has expired, execution sets
`closing = Some(h + 1)` on the highest active, non-closing elastic lane. From `c`:
routing excludes the lane (§5.1), lane members refuse blocks anchored at or after `c` (§3.2
step 3), and `G` merges only its blocks anchored before `c` (§4.3). At `G` height `c + A` every
still-unmerged block of the lane is stale. At `c + A + 1` execution
removes the record and the lane retires, unless a registered private-settlement bundle
references the incarnation. Finalize continues on that exact incarnation
(`private_settlement.md`), so the record stays until Finalize, Abort or expiry releases the
last bundle. Expiry is at most `max_expiry_blocks` after registration. The carrier at
`c + A + 1` may still advance the certified frontier, with zero inputs from stale blocks.
A hold extends neither routing nor the merge window. Later carriers cannot propose or
accept references to that incarnation. Its original custody remains live until the same
Global step removes the record and sets `retired_at`. Historical readers verify this
removal in the certified poststate. Only `G` decides the frontier.

### 6.4 Stalled lanes

A lane with rescued load (`rescued > 0`, §5.1) whose frontier has not advanced for
`stall_window` `G` blocks (`h ≥ merged_at + stall_window`) is closed exactly like a scale-in
(fixed lanes too), so a lane whose pinned committee lost its quorum is replaced. A fixed lane is
then recreated with the committee the policy lists; governance replaces a broken committee by
changing the policy.

## 7. Fees and settlement

Lane transactions pay fees at merge execution like any transaction (the fee model of
`nexus_fee_model.md`). Fee admission uses the transaction's data space, which must agree between
the physical application policy and authenticated native execution route (§5.1). There are no
lane relay envelopes, settlement receipts or FASTPQ relay proofs: `G` executes the transactions
itself.

## 8. Status and telemetry

`/v1/sumeragi/status` stays the status of `G`'s instance. `/v1/sumeragi/lanes` serves one
`SumeragiLaneStatus` per lane of the committed state: its record (lane, data space, incarnation,
pinned committee and parameters, activation, closing, merged frontier, stall bookkeeping) and the
status of the node's instance of it (the same `SumeragiStatus` as `G`'s, or none before the
instance runs). Lane instances report through the node's log observer like `G`.

For public validator, stake and reward queries, the serving peer binds the
path selector and expected route to the same lane and data space. The State
view supplying the rows must authorize public visibility. A manifest lookup
across views also checks the original tip and lane incarnation before release.
An incoming proxy read requires an explicit single route. Restricted, missing
and mismatched assignments are indistinguishable to the caller. A successful
upstream response must carry one matching lane header, one matching data
space header and one `x-iroha-route-lane-incarnation` with the canonical
hash from the view serving the rows. The envelope and all rows must name
the selected lane. The requesting peer pins its assignment and incarnation
before dispatch and rechecks both before returning success. A remote 401,
403 or 404 yields the local missing-lane response without remote details.

For an ordinary external transaction, a pending status read can join a
committed replay-index miss to the exact unexpired Queue resident under
the mutation fence. The journal and membership readers release before
Queue acquisition. A changed publication, a busy index, a committed hit
or a carrier needing extra replay checks takes the full State path.
This observation grants no admission, signing or settlement authority.

With driver audit logging at DEBUG, `scripts/sumeragi_transfer_phases.py`
reports local Global builder attempts in `builds`. The six successive intervals
cover initial State and demand sampling, merge selection, parent and retained
source checks, FIFO selection, assembly including parent preparation, and
encoding through admission. A merge refusal stops the timer as selection
returns, before cleanup and refund callbacks. Other outcomes include cleanup
in the final stage. Skipped stages record zero. Merge work counts directory ancestry
walks and opens on the worker thread. `persistence` records body and safety
record write attempts separately. Neither series establishes a signature,
certificate or applied result.

After the four validators stop, the scaling gate prints numeric phase
summaries before it discards their private boot logs. The interval runs
from load command launch through return, including warmup and drain.
Each series reports the observation count, sum and nearest-rank p50 and
p95. The Global and lane series pool peer observations separately. Row
acquisition starts at the first admitted row observed for that process,
acquisition, instance, height, block and availability digest within one
boot. Both endpoints must fall in the interval. If a later safety record
repeats a proposal or vote first observed before launch, the repeated
statement cannot supply a new timing boundary. Build attempts are grouped
by outcome and are independent of applied blocks. These diagnostics are
outside the settlement ledger and do not affect either scaling verdict.
Missing or malformed logs, a boot log over 64 MiB or more than 50,000
relevant observations in one boot can make the summary unavailable.

Global work (`iroha_core::sumeragi::lanes::work::GlobalBlockWork`) is read from each committed
`G` block once, by the telemetry actor's classification of the committed chain, so speculative
execute-before-vote attempts never count: `sumeragi_global_work_inputs_total{lane}` (executed
inputs by carrying lane, `0` for the block's own), `sumeragi_global_work_merged_frames_total{lane}`
(merged lane blocks, stale and no-effect ones included), `sumeragi_global_work_block_inputs`
(inputs of the latest committed block) and `sumeragi_global_work_input_slots` (the block's input
slots, §4.2). Block inputs at the input slots mean the global chain is saturated; adding lanes
does not relieve it (§0).

`/v1/sumeragi/diagnostics` reports pressure from its live Queue owner, committed NPoS
parameters and physical lane governance. It does not retain synthetic lane/data space
commitment or pipeline snapshots from the retired driver. A missing Queue owner is
unavailable rather than an empty queue. Account data space summaries expose bindings,
portfolio counters and manifest state; native lane incarnation/frontier information
comes from `/v1/sumeragi/lanes`. These diagnostics do not qualify RS16 availability.

## 9. What lanes do not have

There is no lane-level vote on world state, no second (merge) quorum certificate, no merge leader,
no side-channel custody of lane bodies, no drain vote or certificate, no relay envelope or relay
settlement proof, and no per-transaction queue reservation protocol: `G`'s CommitQC orders the
merge, the lane instances' own commits make lane bodies available to every node, and the closing
height plus the freshness bound fix a closing lane's frontier. Cross-lane atomicity is that of the
`G` block; atomicity across data spaces with separate state is §11's two-phase commit. The lane and
data space catalogs, `LaneConfig` geometry (key prefixes, visibility, storage profile), routing
rules, the `nexus.autoscale` parameters, lane validator pools and committee selection, and the
Kura per-instance storage identity are the inputs this design builds on.

## 10. Implementation plan

Done (`crates/iroha_core/src/sumeragi/lanes/`, `crates/iroha_data_model/src/sumeragi_lanes.rs`):

- **Lifecycle state and policy:** `SumeragiLaneState` in World, the `sumeragi_lane_policy`
  parameter and its validation, lane identity and `Init`/configuration from the record.
- **Lane executor and payload builder:** `LaneBatch`, admission and `R`, the anchor-aware
  dedupe window, the durable per-incarnation block store, routing from committed state.
- **`G` merge:** the merge section, pending-until-committed execution with the node's lane
  stores (also during Kura replay), freshness, dropping rules, canonical execution order,
  capacity reservation, rescue.
- **Lane step:** frontiers, samples, retirement, fixed-lane reconciliation, stall close,
  autoscale with committee selection.

- **Node integration** runs a separate driver and availability owner for each active
  incarnation. Instance routing, lane status and queue selection follow applied policy.
  Public lane work executes on the global chain. Independent data space authority requires
  its own signed root and State.
- **Storage** releases idle runtime owners after retirement. Section 4.5 describes the
  narrower conditions for physical release.

Current-source qualification remains open for paid disjoint recovery, O9 isolation under
saturation, elastic drain and recreation across restarts, replay after physical release,
and the five matched pairs in `scripts/sumeragi_scaling_gate.py`. The ignored real-peer soak
exercises lifecycle transitions separately from its timed workload. At each
agreement check the authorized fixture reader streams each peer's Global
blocks from the pinned genesis through the common applied tip. It checks
the height and parent of every header, compares block hashes and live lane
records, and requires the tip to remain applied and committed during the read.
Before a planned stop, the timed soak excludes that peer from new requests
and waits up to one check window for its original calls to return. This wait
remains in the steady interval. Other peers continue taking submissions.
Concurrent submitters prefer the eligible peer with the fewest active calls,
breaking ties in their original rotating order. A restart window ends at
server startup. Replay counts toward the steady progress checks on all four
validators. The returning peer takes new requests only when its applied height
reaches both the highest live height observed on its return and the current
minimum of the other three peers. No further restart begins before that point.
Every restart must leave a complete progress window under load. If replay
is still in progress at the load deadline, the peer stays closed to ingress.
After the original calls finish, all four peers must reach one applied and
committed height within the existing 120-second agreement window. This
height must cover the highest live tip observed during recovery and every
commit observed while waiting for agreement. A failed call, a missing peer
or divergent history fails the soak before the lifecycle checks can begin.
Before the first stop the schedule reserves the planned downtime and one
progress window. For subsequent stops it reserves the longest observed
stop-to-start duration and both post-restart progress windows. It checks
the remaining time again after draining that ingress. When another restart
no longer fits, load continues to the deadline.
Every complete remaining window is checked for progress.
A client never resubmits an input. A volatile admission lost with its sole
ingress before dissemination is outside this managed restart guarantee.
The timed load can end during scale-in or before a new incarnation's first
merge. After the workers stop, the fixture finishes any existing close at
its committed boundary and proves a fresh merged input on the second shard.
Scale-out uses bursts of four distinct signed inputs, submitted once each.
All four must reach local State before the next burst. The last applied
height must carry the witnessed input in the certified merged suffix.
The regular four-validator test starts this phase with an unmerged lane and
a short signed closing interval. Both tests restart one validator during
closing, another after retirement and a third after the replacement merges.
The fixed and elastic fixtures check the successful input in the Global
merged suffix, its execution route, and the incarnation, hash and result
of the observed frontier. A rescued input at the same height cannot qualify.
Each controlled restart requires a successful exit of the original boot.
All four must still return the original transaction at its original applied
height without any further submissions. This test does not qualify the timed
workload or its latency and liveness bounds.

The disjoint fixture checks the execution context at each original paid input's
canonical index, the merged suffix, the fee receipt and both payer balances.
The stopped committee rejoins concurrently under individual readiness deadlines.
The payment retains its original expiry. The later all-seat restart remains serial.
Each stopped seat must report one successful terminal event for its original
boot. The separate N=3 read-only restart fixture checks the original settlement
and fee on all sixteen replacements without an idempotency submission.

For scaling, the four-validator fixture reads each genesis transaction's
`topology` and keeps each BLS-normal peer paired with its proof when sorting
the fixed committee. Before starting transport, the collector puts the offer
index, transaction hash and monotonic offset on the bounded journal queue.
The sole writer formats the Norito JSON row in order. A full or closed queue
or a missed deadline on either side of enqueue prevents submission.
Reanalysis checks the receipted collector journal against the planned account
selection, effect limit, submission lag, preparation bounds, concurrency limits
and polling interval. After the last scheduled drain sample and resource
finish, each scheduled request must have one final journal row in cohort
order. Its account, input, offer, acknowledgment and global application must
match the schedule and trace. The peer-local observation must report the same
applied height after the offer and within the original deadline (strictly
before measurement for warmup, through the drain endpoint for measurement).
Only the global observation contributes to measured latency.
Torii refreshes exported gauges asynchronously. Within the original startup
deadline, the gate reads all four validators' metrics until one round reports
the same positive input slot count. Only uninitialized zeroes permit another
round. These setup reads precede funding and provide no measurement evidence.
The recorded ceiling must match the input slots independently observed on
every validator at the collector's preflight and the recorded chain cadence.
Each sample must
meet the collector's timing bounds and retain the same four distinct process
identities and pinned executable across both sides of the observation.
All four validators share one host. The gate records the managed localnet
worker allocation once per campaign, dividing logical CPUs by four, rounding
down and clamping to 1 through 8. It applies the same scheduler, Rayon and
pipeline worker counts on all validators in every leg. Replay requires each
run's worker count to match the plan. The local pool sizes leave genesis,
committee membership, collector concurrency and execution limits unchanged.
The gate binds P2P and Torii to the probed loopback ports while retaining the
generated handshake parameters. Only an HTTP success establishes readiness
within the original startup deadline. The collector keeps its account and
observer SDK contexts and requests HTTP/1 connection closure after each
exchange. This avoids reusing an idle socket at Torii's next-header deadline
without repeating an observation or a signed submission.
For a cached `Queued` hint, Torii can use the Queue's full State check of the
exact uncommitted input and recheck the hint after that read. Stale hints
and committed outcomes still take the canonical path. A pending hint cannot
establish settlement.
The collector awaits the account-bound SDK's signed parameter and baseline
queries before starting its clock. When a signed request is due and both
submission and outstanding request capacity are available, the collector
checks the clock on wake and polls that submission before handling unrelated
acknowledgments, status results or later preparations. It starts one status
read at a time, rechecking the offer clock between starts. Pending Global and
local reads still share the same concurrent read limit. At capacity it processes
ready completions first. Dispatch checks the actual time against the original
slot and lag bound. After drain it reads each signer's account again, one at
a time, and compares the complete canonical account with the
expected effects. A failed read leaves the run unqualified.
The probe requests JSON from `/status` and `text/plain` from `/metrics`.
The exposition version parameter is optional on the renderer's response.
The probe checks the returned media type, body bounds and exact Kura projection.
During State publication, a fully framed HTTP 503 on `/status` with one
`x-iroha-reject-code: status_state_busy` permits another read of that same peer
within the original sample, up to 32 attempts. The absolute deadline, wire
budget and process identity bracket cover every attempt. Only a fresh success
can supply the queue size. A fully parsed HTTP 200 Kura projection reporting
`busy` allows up to six total reads of that peer's `/metrics` within the same
deadline, byte budget and process bracket. Delays triple from 5 through 405 ms.
The final body alone supplies that peer's inventory and provenance. An exhausted
refusal, any other HTTP failure or an unavailable final Kura observation leaves
the sample incomplete.
The probe syncs and reads back each captured body, then syncs their common
directory before creating the manifest. It syncs and reads back the manifest
and syncs the directory again before returning its reference. Both directory
syncs and every file operation share the original sample deadline. A failure
leaves the capture unqualified and the directory unavailable for reuse.

The restricted-route STARK fixture waits for execution of the original signed
hash within the submitter's transaction finality budget. Signed custody can
precede execution by several views. The separate public response checks begin
after the observer has applied the carrier. They require the exact proof record
or a complete absence response from all three routes.

The wrong-ingress fixture checks the proxy receipt signature and both request
hashes. For unauthorized manifest publication it requires the original signed
hash to reach a committed permission rejection within the submitter's finality
budget. Every validator and both ingress observers must apply that height before
the authorized reader checks for absence. The rejection details, applied-height
checks and routed read share a 45-second window capped by the original deadline.
