# FASTPQ leanXMSS aggregation for Sumeragi

`xmss-stark` produces one transparent proof for a batch of synthetic
CommitQCs. The online verifier consumes only the proof and a trusted
statement containing the vote count, a 32-byte root and 32 two-byte
counts of XMSS parents. The 104-byte statement has a fixed size. The
proof contains no per-vote header. Deriving that statement from a new
batch takes linear work. A receiver can reuse an authenticated statement.
Never accept a statement supplied solely by the prover.

The [dedicated relation](../../crates/fastpq_prover/src/backend/xmss_stark.rs)
is available through `fastpq_prover`'s development tools. The
[prover and verifier](src/stark.rs) use an experimental binary-field
multilinear STARK profile. They share [native arithmetic, Keccak GKR and
WHIR code](https://github.com/leanEthereum/leanVM/tree/9f8297c52c2e6c533b3d509dd311bb0dda394898/crates/prover)
with the leanVM control. FASTPQ runs the XMSS relation directly without
a guest or instruction trace. The production [Goldilocks q77 transfer
profile](../../crates/fastpq_prover/src/backend/deep_relation.rs) and
Sumeragi certificate admission are unchanged.

These proofs provide **no zero-knowledge guarantee**. Randomizers and
indices are witness inputs. The fixture's leaf reservation is predictable
from public heights. This prototype has no security audit or claimed
security level. Deployment would require independent review, authenticated
committee and statement sources, durable allocation of one-time leaves
across restarts and retries, and a bounded canonical certificate encoding.

## Packed chains and shared paths

1. [Statement preparation](src/stark/public.rs) checks the roster,
   exact quorum, signer order and contiguous heights. The fixture reserves
   index `2*(height-1)+1` for Commit. Each public leaf hashes
   `00 00 || key[40] || message[40] || index_be[4] || path_metadata[24]`
   with Keccak-256.
   Missing leaves are zero digests. Parents hash
   `01 00 || left[32] || right[32]`. The transcript binds the big-endian
   64-bit vote count, the root and 32 big-endian 16-bit level widths.
   The vote's rank determines each path to the public root.
   Leaf reservation is specific to this signing fixture.
2. The [witness](src/stark/witness.rs) hashes the private randomizer,
   key, domain, message and leaf index. It splits the digest into 80
   base-four digits. A balanced adder tree uses 232 carry bits and
   reconstructs the sum bits by XOR. The proof checks that the integer
   digit sum is 160, so the number of remaining steps is exactly
   `sum(3 - digit) = 240 - 160 = 80`.
3. The [local circuit](src/stark/wiring/circuit.rs) connects these 80
   steps to their openings and endpoints. Every digest carries an address
   `(chain, step)`. The opening enters at the signed digit. A permutation
   reads at its own step and writes at the next step. The WOTS public-key
   sponge consumes the endpoint at step three, including openings that
   already start there. The prover may reorder the 80 physical rows.
4. After commitment, independent transcript challenges weight the ten
   16-bit digest words and a presence marker. A nine-variable multilinear
   equality polynomial weights the addresses. At a given chain, matching
   the incoming and outgoing markers over the binary field forces an odd
   number of rows at each required step. Because exactly 80 are required
   and exactly 80 exist, each appears once. This rules out both duplicated
   steps and surplus chain IDs. Separate checks reject step three as a
   permutation input and any nonzero unused address bits. The digest
   terms check continuity even when endpoints straddle sponge blocks.
5. A [degree-eleven sumcheck](src/stark/wiring/votes.rs) binds the
   local equations and shared edges across votes. The maximum degree
   comes from seven chain bits, two step bits, a digest and a prefix weight.
   The verifier computes the weight in one pass over the count bits. After
   binding the terminal projections, 11 fresh challenges mix them for a
   [quadratic sumcheck](src/stark/wiring/slots.rs) over the virtual trace
   coordinates. This yields weighted evaluations of the input and output
   bits at a common Keccak instance point.
6. One WHIR opening at log inverse rate 2 binds both Keccak reductions.
   The prover commits to the joint stack before sampling its out-of-domain
   point and proving the common wiring. The [standalone kernel](kernel/src/lib.rs)
   checks the reductions in domain order, verifies the joint opening and
   requires exact transcript exhaustion. [Its build script](kernel/prepare.py)
   extracts and adapts pinned verifier arithmetic. The vendored notices are
   in `kernel/`.

### Sharing authentication paths across CommitQCs

For each validator, the [planner](src/stark/public.rs) walks the selected
odd leaves in increasing order. Each parent belongs to its leftmost
selected descendant. If both children are present, the right subtree
supplies its last digest to the left subtree and stops. Otherwise the
parent reads one external sibling from the authentication path. This
works across gaps in a validator's participation. Keys never share nodes.

Every vote owns at least its first parent. Only one vote per participating
key reaches level 32 and compares the result to the public XMSS root.
The public leaf binds a 32-bit mask of owned levels, a 32-bit mask of
merges, the vote ordinal and its destination ordinal. Bit zero denotes
the first parent. Masks are little-endian. Each ordinal uses four
little-endian 16-bit one-hot words, least significant nibble first.
The root owner uses destination zero. The receiver derives every field
from its own batch without reading a signature.

The local equations check each owned parent's address, padding and
primary child. An additional sum across real votes checks shared edges.
For each merge, the retiring vote's last output and the owner's right
input are weighted by the same receiving ordinal and parent level. These
two contributions cancel in the binary field when the digests agree.
Fresh transcript challenges compress the ten digest words and evaluate
the level and ordinal equality polynomials. Each ordinal costs four
linear projections and a product. The term has degree at most seven,
including the real-vote selector. This sum uses no per-vote random weight,
so the two sides can cancel. Both prefix selectors take logarithmic time
to evaluate. The prover also checks redundant upper siblings in the
original signatures against the retained paths.

| CommitQCs | Independent parents | Shared parents | External siblings | Fewer parent hashes |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 672 | 672 | 672 | 0.0% |
| 16 | 10,752 | 1,532 | 1,227 | 85.8% |
| 64 | 43,008 | 3,648 | 2,335 | 91.5% |
| 256 | 172,032 | 12,298 | 6,953 | 92.9% |

These are logical XMSS counts. The witness still includes one message
hash, 80 chain hashes and 13 sponge permutations per signature. The
public vote tree is separate from the shared XMSS paths.

### Dense Keccak trace

The [planner](src/stark/public.rs) uses stable counting sort to put the
longest paths first. Ties retain the original CommitQC and signer order.
The public leaf and the merge checks still refer to the original vote
ordinal. The Merkle path uses the sorted rank. As a result, the owners
of every authentication level occupy a prefix of the ranked votes.

The [layout](src/stark.rs) concatenates the active entries of each
logical row, without aligning the start of a row to a block boundary.
A missing entry has zero linear projections on both sides. No physical
permutation is allocated for it.

| Logical rows | Purpose | Entries per row |
| --- | --- | --- |
| 0 | Message hash | All votes |
| 1–80 | Active WOTS+C steps | All votes |
| 81–93 | WOTS public-key sponge | All votes |
| 94–125 | Shared XMSS parents | Owners at that level |
| 126 | Addition carries | All votes |
| 127 | Public leaf | All votes |
| 128–140 | Public Merkle parents | All votes up to the public tree depth |
| 141–148 | Original WOTS openings | All votes |
| 149–159 | Unused | Zero |

For `N` votes and `P` distinct parents the trace writes exactly
`N × (104 + ceil(log2 N)) + P` states. Each written block holds 512 states.
The [trace counts](trace.csv) distinguish written blocks from the total
capacity of the Keccak domains.

### Splitting the dense trace

The [domain planner](src/stark/domains.rs) derives the sizes from the
trusted statement. Let `V` be the next power of two covering the trace,
with a minimum of 1,024 states. The first domain can hold `V/2` states.
The second covers the remainder, rounded up to a power of two with a
floor of `max(1024, V/512)`. The prover uses a single domain of size `V`
whenever the split would save no space. It never splits an individual
CommitQC into separate proofs.

| CommitQCs | Active states | Written blocks | Dense domain | Split domains | Dense padding | Split padding |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,961 | 6 | 4,096 | 2,048 + 1,024 | 1,135 | 111 |
| 16 | 39,500 | 78 | 65,536 | 32,768 + 8,192 | 26,036 | 1,460 |
| 64 | 158,208 | 309 | 262,144 | 131,072 + 32,768 | 103,936 | 5,632 |
| 256 | 641,290 | 1,253 | 1,048,576 | 524,288 + 131,072 | 407,286 | 14,070 |

At 256 CommitQCs this removes 393,216 committed states, or 96.5% of the
padding and 37.5% of the capacity. The 12,298 XMSS parents and 1,253
written blocks are unchanged. The last written block contains 246 unused
slots. Every padded Keccak instance has a zero input and the actual
Keccak permutation of zero as output. In the uncommitted suffix of the
virtual domain both projections are zero.

The [opening sumcheck](src/stark/wiring/slots.rs) uses up to 512 columns.
It binds the offsets within each column, then folds adjacent columns
until each aligned domain has reduced to one pair of input and output
vectors. The prover saves these pairs as it goes. A logical row can cross
a domain boundary. Its rank selector is zero outside the row, and its
state projection covers each intersected column. The prover uses
[byte lookups](src/stark/wiring/byte_dot.rs) and the pinned SIMD bit
transpose with a portable fallback.

For a row starting at `s` with width `w`, the verifier evaluates
`sum(v < w, eq(vote_point, v) × eq(instance_point, s + v))`.
[Four accumulators](src/stark/wiring/offset.rs) track the carry in
`s + v` and the borrow in `v - w` one bit at a time. Each domain opens
on the low coordinates of the same instance point. The verifier weights
each local evaluation by the multilinear indicator of its fixed high
bits and checks their sum against the global wiring claim. The row count
is fixed, the offset calculation costs logarithmic work per row and
there are at most two Keccak reductions. The prepared verifier never
scans votes.

### One WHIR opening for both Keccak domains

The [stack layout](kernel/src/stack.rs) follows from the same trusted
domain sizes as the wiring. A depth-12 reduction needs 50 slots per
instance for two 25-lane states. Its multilinear evaluation spans 64
slots, including 14 spare slots. Let `H` and `T` be the larger and smaller
domain sizes. The larger block starts at word zero.

* When `T = H/2`, both blocks occupy separate aligned windows of a
  `128H`-word stack. The commitment omits trailing empty WHIR lanes.
* When `T = H/4`, the smaller block fits in the final quarter of the
  `64H`-word stack. Its window begins at slot 48 of the larger block.
  Reversing its 64 slots puts eight spare slots over the two occupied
  slots of the larger block. The two reductions read the same words
  there. Their active states never overlap. The smaller point complements
  its six slot coordinates and selects the final quarter with two high
  bits set to one. Instance coordinates keep their original order.
* Smaller tails fit in an aligned window after the 50 populated slots.
  A single domain uses its original slot order and stack size.

Both GKR reductions fold their complete local windows, including any
words in spare slots belonging to the other domain. Once all points
and bit slices are bound, the prover and verifier sample one ring map.
The [prover](src/stark.rs) passes the lifted points to the upstream
stacked WHIR opener. Distinct powers of one fresh challenge combine
the ring claims in order, followed by the out-of-domain evaluation.
The kernel checks that same weighted sum against one commitment.
The number of Keccak instances and the 104-byte statement are unchanged.

[Tests](src/stark/tests.rs) cover both sides of a crossing parent row,
damaged and truncated joint proofs, trailing bytes, both ways of placing
a smaller block inside the larger one, altered merge targets and changed
trusted widths. Layout tests check all supported pairs of sizes and
compare local and joint evaluations at non-Boolean points.

## Reproduce the proof benchmark

On a 64-bit host with Rust 1.99.1, Git, Python 3 and xxd, run from the
repository root. The isolated Cargo workspace keeps the pinned proving
libraries out of node builds. The kernel reads immutable Git blobs from
Cargo's checkout of the revision pinned in the experiment manifest.

```sh
cargo test --locked -p fastpq_prover --features dev-tools --lib backend::xmss_stark::tests
cd experiments/fastpq-xmss
cargo fetch --locked
cargo test --workspace --release --locked
cargo build --release --locked --bins
target/release/fastpq-xmss --vectors | xxd -r -p > public.bin
shasum -a 256 public.bin
target/release/xmss-stark --from-vectors public.bin > run.csv 2> samples.log
```

The expected SHA-256 is
`ba698ff3abc8e246eef3e8b38d49ef28168b86661a6dd9076f22b859363bd6ff`.
Each record is a 40-byte public key, 40-byte message and 2,264-byte signature.
The loader recreates the public committee and vote statements and checks
each signature before timing. Running `xmss-stark` without arguments
regenerates this fixture in memory. All seeds are public test data.

## Workload

* The four batches are prefixes of one synthetic epoch. Each height
  rotates an exact quorum of 21 out of 31 validators by one seat. Both
  verification paths check the roster, bitmap, quorum, contiguous heights
  and uniqueness of each key's leaf indices within the batch.
* Each vote signs a domain-separated 40-byte SHAKE256 digest of Sumeragi's
  [Commit preimage](../../crates/iroha_sumeragi/src/preimage.rs), including
  the instance, epoch with synthetic roster context, height, view, block
  and execution result. The verifier derives these messages from the supplied
  batch. This measures the signatures on synthetic certificates and excludes
  committee authentication, chain validation and network transport.
* [leanXMSS](https://github.com/leanEthereum/leanVM/tree/9f8297c52c2e6c533b3d509dd311bb0dda394898/crates/lean_xmss)
  uses pruned test keys with 512 available leaves and 32-level paths.
  Commit votes use odd leaf indices to reserve space for Prepare votes.
  The short contiguous range favors path sharing. Real skip patterns,
  retries and validator rotation can change the result.

## STARK versus direct verification and leanVM

[Batched FASTPQ](stark.csv), [two-opening FASTPQ](stark-split.csv)
and [upstream leanVM](leanvm-release.csv) use identical prefixes of one
5,376-signature corpus. Both FASTPQ versions share XMSS parents, pack
active WOTS+C steps and split the dense trace into the same Keccak
domains. Earlier measurements of the [dense](stark-dense.csv),
[shared](stark-shared.csv), [packed](stark-packed.csv),
[fixed](stark-fixed.csv) and [header](stark-headers.csv) layouts are
outside this comparison.

The benchmark used Rust 1.99.1 on a shared Apple M2 Ultra with default CPU
flags, 16 codegen units, no LTO and 23 native prover workers. Both FASTPQ
drivers used `rustc -C opt-level=3` with the standalone development
relation, the corresponding proof kernel and cached release libraries.
A separate Cargo release run through the full development interface
checked all four trace and proof sizes. It is excluded from the timings.

The external leanVM control uses upstream aggregation with `OutputClaims::All`,
log inverse rate 2 and no child proofs. The verifier receives independently
reconstructed sorted key and message pairs. Claim construction, decoding
and duplicate-leaf preflight are outside its timer. Its public claims bind
only keys and messages.

The [driver](src/prove.rs) measures direct verification with Sumeragi
message reconstruction and reserved-index checks, statement preparation alone,
proof verification from a prepared statement and the complete FASTPQ
receiver operation. Compare prepared verification with the leanVM verifier.
Use full verification when starting from a fresh batch. The benchmark
warms up verification and preparation, then takes nine samples of each.
Each prover runs once per batch size per process. Input loading, fixture
generation and preflight are outside the timers. The driver also checks
each proof against changed inputs and corrupted bytes.

The three runs rotated the order of the implementations. Each ran
first, second and last once. Each column reports the median of three
processes. Verification uses the median of three nine-sample medians.
Direct timings come from the batched driver. CPU time sums all threads.
The CSVs include both CPU and elapsed time in nanoseconds. Shared host
load varied substantially during the runs. Some builds ran concurrently.
Treat small differences and elapsed times with caution. We measured the
prepared and full checks independently. Noise can push the full median
below the prepared one.

### Verification CPU milliseconds per batch

| CommitQCs | Direct | Prepare | Two openings, prepared | Batched prepared | Two openings, full | Batched full | leanVM |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.886 | 0.094 | 12.444 | 9.203 | 12.670 | 10.325 | 15.238 |
| 16 | 9.016 | 0.261 | 10.636 | 9.652 | 12.012 | 10.945 | 14.736 |
| 64 | 35.050 | 0.637 | 13.528 | 11.267 | 11.633 | 12.599 | 13.780 |
| 256 | 133.858 | 2.429 | 14.198 | 12.534 | 13.772 | 13.931 | 16.367 |

Prepared verification took less CPU at all four sizes. At 256 CommitQCs
it fell by 11.7%. The full check took 1.2% more CPU than the two-opening
version at that size, and 10.4% of the direct verification CPU time.
Direct verification was cheaper at 1 and 16 CommitQCs. Only the
prepared check is sublinear. Preparing a fresh statement takes linear
work. Proving is a separate cost.

### Paired FASTPQ verification

The [paired run](stark-paired.csv) links both FASTPQ receivers in
one process. Each size uses the same fixture and one verified proof
per implementation. After four warmups, 64 pairs alternate which
receiver runs first, with equal counts in each order. Each mode has its
own pairs. The table gives median process CPU milliseconds for each
receiver. These measurements are separate from the three-run comparison.

| CommitQCs | Two openings, prepared | Batched prepared | Change | Two openings, full | Batched full | Change |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 11.721 | 10.383 | -11.4% | 11.716 | 10.405 | -11.2% |
| 16 | 13.477 | 11.772 | -12.7% | 12.373 | 12.680 | +2.5% |
| 64 | 12.194 | 11.656 | -4.4% | 12.761 | 12.441 | -2.5% |
| 256 | 13.043 | 9.853 | -24.5% | 14.128 | 13.239 | -6.3% |

At 256 CommitQCs, the batched verifier used less CPU in
50 of 64 prepared pairs and 43 of 64 full pairs.

### Cryptographic payload bytes

| CommitQCs | Signatures | Direct | Two openings | Batched | Reduction | leanVM |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 21 | 47,544 | 307,552 | 212,704 | 30.8% | 191,912 |
| 16 | 336 | 760,704 | 371,856 | 264,592 | 28.8% | 239,472 |
| 64 | 1,344 | 3,042,816 | 414,640 | 283,264 | 31.7% | 257,472 |
| 256 | 5,376 | 12,171,264 | 459,344 | 310,976 | 32.3% | 282,976 |

At 256 CommitQCs, batching saves 148,368 bytes. The resulting proof
is 28,000 bytes larger than leanVM's. Sizes exclude framing and
locally derived statements. Sending leanVM claims adds
430,105 bytes at 256 CommitQCs.

### Proving time per batch

| CommitQCs | Two openings CPU (s) | Batched CPU (s) | CPU change | leanVM CPU (s) | Two openings elapsed (s) | Batched elapsed (s) | leanVM elapsed (s) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.409 | 0.416 | +1.7% | 0.920 | 0.501 | 0.670 | 0.736 |
| 16 | 3.729 | 3.060 | -17.9% | 6.387 | 4.626 | 2.378 | 3.618 |
| 64 | 9.625 | 9.757 | +1.4% | 23.983 | 6.560 | 6.151 | 12.741 |
| 256 | 34.454 | 35.196 | +2.2% | 80.279 | 19.510 | 17.779 | 38.291 |

At 256 CommitQCs the three batched runs took 33.67–35.54 CPU seconds.
The median was 2.2% higher than the two-opening prover's and 56.2%
lower than leanVM's. Peak resident memory across the full processes was
6.50 GB for batched FASTPQ, 6.96 GB for two openings and 19.34 GB for leanVM.

## Earlier shared-path experiment

The separate `fastpq-xmss` binary combines authentication paths across
consecutive CommitQCs using the [FASTPQ multiproof planner](../../crates/fastpq_prover/src/backend/merkle_multiproof.rs).
Its verifier checks each WOTS+C signature. These earlier results have
their own direct baseline and measurement loop. To repeat them with the
same corpus, run `target/release/fastpq-xmss --from-vectors public.bin`.
The earlier native leanVM control with thin LTO is in
[leanvm-control.csv](leanvm-control.csv).

Median process CPU time per batch in milliseconds, from
[fastpq.csv](fastpq.csv). The payload counts are in bytes.

| QCs | Votes | Direct CPU | Pack CPU | Shared check CPU | Direct bytes | Shared bytes | Saved |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 21 | 0.504 | 0.037 | 0.562 | 47,544 | 47,544 | 0% |
| 16 | 336 | 9.336 | 0.226 | 6.995 | 760,704 | 570,204 | 25.0% |
| 64 | 1,344 | 33.928 | 0.575 | 23.475 | 3,042,816 | 2,229,356 | 26.7% |
| 256 | 5,376 | 125.012 | 2.416 | 84.246 | 12,171,264 | 8,869,684 | 27.1% |

One QC has no repeated key. At 256 QCs the proof retains 6,953 sibling
digests and the verifier computes 12,298 Merkle parents instead of 172,032.
All 5,376 WOTS+C checks remain. The main use case is a history batch
where the same validators sign many heights. A live single-QC verifier
has no paths to share across validators.

At 256 QCs the shared check used 32.6% less CPU. The nine direct samples
ranged from 116.5 to 135.8 ms and the shared samples from 77.8 to 90.6 ms.
The smaller batches had more variation relative to their sizes. Peak RSS
was 169 MB for the entire run including key generation.

For this run the driver was compiled with `rustc -C opt-level=3 --emit=obj`
and linked directly against the full release FASTPQ, Sumeragi, leanXMSS
and measurement libraries while Cargo rebuilt the unused data model.
The Cargo commands above use the same Rust sources and the normal Cargo
link step.

* Direct verification calls `lean_xmss::verify` on every vote. Packing starts
  with verified signatures and selects a minimal ordered set of siblings
  for each key. A collector starting with unchecked votes pays direct
  verification plus packing. Aggregate verification starts with only the
  public batch and the packed object. It reconstructs each WOTS+C leaf,
  checks each root and rejects missing or extra material.
* Each cryptographic payload counts fixed-width fields only. Direct bytes
  are `2264 × signatures`. Packed bytes are `1624 × signatures + 20 × siblings`.
  Both exclude common public inputs and framing. At most 640 bytes per
  vote can be removed by sharing paths alone.
* Fixture generation runs in parallel outside the timers. Both verifiers
  are single-threaded, with a warmup and nine samples in alternating order.
  Each sample repeats verification `ceil(32 / QCs)` times and packing
  `ceil(128 / QCs)` times to amortize clock overhead. CSV values are separate
  medians of process CPU and elapsed nanoseconds per batch. Measurements
  used Rust 1.99.1 on a shared Apple M2 Ultra. Concurrent builds introduce
  substantial wall-time variability.
