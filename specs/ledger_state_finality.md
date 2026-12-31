# Ledger State Finality

The two public ledger finality reads expose state authenticated by native Sumeragi finality:

- `GET /v1/ledger/state/{height}`
- `GET /v1/ledger/state-proof/{height}`

Both endpoints return the same closed `StateFinalityResponse` in JSON or
Norito (`crates/iroha_torii/src/ledger_state_finality.rs`). It contains exactly
`height`, `block_hash`, `witnessed_post_state_root`, `block_header`, and
`finality_proof`. The height must name a certified non-genesis execution
(at least 2): a signed genesis body does not authenticate its own result.

Torii takes one immutable State view, loads the block hash from State's
committed hash journal, and builds the `SumeragiFinalityProof` of that height
with `iroha_core::sumeragi::finality::build_proof`, which verifies the durable
Kura frames, the complete authenticated committee prefix and the application
attestations. Torii additionally requires the requested height, the State block
hash and the proof's header to agree.

The returned `witnessed_post_state_root` is always
`ExecutionCommitment.post_state_root` of the certified result in that proof:
the post-state root of the block's witnessed write set. It is not a complete
World or State root and proves no untouched value. The certified execution
result also carries `parent_world_state_root` and `world_state_root`.
The governed commitment profile determines how to interpret those two raw
digests. A reader of the GET response obtains them from the included finality
proof. Proofs for individual keys use the signed POST below.

Each read returns a complete executed block, so it pays the admission of the
bridge finality routes: the finality rate cost, one heavy-query permit held by
the worker that builds the proof, and the exact response bytes. A caller over
any of these limits receives `429` and can repeat the read later. A response
larger than the node's `torii.max_content_len` is never sent: like the bridge
finality routes, these reads then answer `500`, and repeating the request does
not help.

Missing finality returns no successful response. Malformed, forged,
wrong-height, or wrong-block evidence fails closed. The block result Merkle
root and retired QC projections are not state-root or state-proof authorities.
The retired `world.commit_qcs` snapshot field and tiered segment are not part of
the first-release schema; decoders reject either name as unknown rather than
defaulting, redacting, or migrating it.

## Selected State rows

`POST /v1/ledger/state-proof/{height}` accepts a network-bound canonical
account signature over the exact request target and JSON body. The height
must be the present certified non-genesis Global tip or one of the
[recent heights](#recent-heights) that the node keeps. The request names
one to 32 distinct rows in ascending order by registry table name and bare
Norito key bytes. Each key uses lowercase hexadecimal. Cells use the empty key.

```json
{"rows":[{"table":"world.parameters","key_hex":""}]}
```

The reader needs `CanReadAllLedgerData` or a current direct grant for every
requested position. Rows of a typed Kaigi call need no grant for the people they are about
([Who may read a call](kaigi_sessions.md#who-may-read-a-call)). A position may use an exact `CanReadStateRow` grant or a
matching `CanReadStateScope` grant once its permission definition is active.
Escrow and claim scope checks verify ownership against the original value at
the certified cut (see [State read permissions](data_model_and_isi_spec.md)). Torii checks current grants before
source capture and again at egress. The complete batch succeeds or fails
together. A permission refusal reveals no row presence or absence. The old
`CanReadCertifiedOriginals` scope alone grants no access to generic row reads.

The portable `KeyedStateRowsV1` response carries the exact height, header
hash, schema digest and ordered positions. Each row carries original value
bytes or a witnessed absence and its own lookup proof. Verify the response
against independently authenticated finality, the original request and a
`SelectedStateSchemaV1` resolved from the selected immutable storage definitions.
Pin its digest independently. The verifier rejects undeclared tables and nonempty
cell keys even when a lookup witness for those bytes would match the root. Only
the governed keyed commitment can supply these witnesses. A root running LtHash,
an unavailable execution version or a height that the node does not keep cannot
serve this evidence.
Existing full-World snapshot projections require the LtHash profile. On a
keyed root, clients read individual rows through the signed POST. The request
body is bounded to 64 KiB, and the
response to the smaller of 32 MiB and the configured Torii response limit.

The lookup path reveals branch positions and sibling summaries. An absence
witness can also carry an adjacent leaf's key and value digests. These
deterministic digests can allow guessing low-entropy entries when the reader
has enough information about a neighboring subtree. The response omits
unrelated raw values and the full list of World hashes.

### Recent heights

A client asks for the newest block that it has verified. While its request
travels, the chain moves on. With a block every 100 ms, a client on a slow link
would never name the present height. Each Torii therefore keeps the certified
rows of up to 32 heights before the present one, which is about three seconds at
that rate. An earlier height goes ten seconds after it was replaced, also if no
further block commits.

**Who may read.** The present State decides at every height, before the read and
again at egress. Whoever lost access gets no earlier height either. For an earlier
height the reader must also have had the same grant, or the same place in the
Kaigi call, at that height. A value that was replaced before the reader got access
therefore stays closed. The present height follows the present State alone.

**Which heights are available.** A client does not need to ask. Every other height
gets the retryable refusal `state_rows_unavailable` (HTTP 503), and its message
names the first and the last height that the node keeps. The client then verifies
a newer block and asks for that one. The window belongs to one node and starts
empty after a restart, a State restore or a schema change, so another node can
answer differently. A reply for an earlier height proves the State of that height
and says nothing about later ones. A client that needs fresh rows bounds the age
of the block that it accepts.

**What it costs.** Block execution and publication do nothing for the window. The
State already keeps its present and its previous version. A Torii worker wakes
after each publication and copies a reference. Consecutive versions share every
tree node that a block did not change, so an earlier height costs the nodes that
the next block replaced. These nodes stay charged to the execution pool
(`pipeline.ivm_execution_max_bytes`). When more than half of that pool is in use,
the worker drops every earlier height, within 100 ms if no block commits. A block
whose execution needs that memory waits until the worker has freed it. A node whose
State alone fills half of the pool keeps no earlier height. The worker frees the
nodes on a thread of its own, never on the thread that commits.

The count, the age and the pool share are constants of the node software. They are
no protocol rules, and no block or certificate depends on them.

### HTTP comparison

The local four-validator Ironwood fixture measures the two signed reads needed
for first payment preparation, including request signing, Torii handling,
decoding and verification against an independently verified block. With one
warmup and seven measured iterations, the median was **45.981 ms** for both
reads together and the two responses totaled **5,144 bytes**. The full-World
reader at revision `b4525a5f6c` measured **75.486 ms** and **133,245 bytes**
in the same run. After the old endpoint was removed, the keyed reader measured
**41.915 ms** at the same response size. The fixture uses in-process HTTP on
this Mac. Remote network round-trip latency is additional.

To repeat the keyed measurement, run
`scripts/cargo_fast.sh -- test -p iroha_torii --lib measure_ironwood_payment_context_http -- --ignored --nocapture --test-threads=1`.

The paired Core fixture also times complete signed-block execution, certification
and publication, using 20 measured blocks per profile and reversing the run order.
With 1,024 existing 128-byte smart-contract rows, three runs measured median block
times of 334.799, 257.038 and 235.010 ms for LtHash, versus 255.552, 252.292 and
229.366 ms for keyed State, respectively. With no additional contract rows, a separate
comparison measured 286.274 ms and 280.644 ms. Timing varies with host
load. Reproduce the populated run with
`IROHA_STATE_TIMING_ROWS=1024 scripts/cargo_fast.sh -- test -p iroha_core --lib certified_ironwood_state_publication_and_read_timing -- --ignored --nocapture --test-threads=1`.
The additional memory retained by the radix index is measured in the
[commitment benchmark](zk_delivery_plan.md#g3-selected-state-commitment-and-publication).
