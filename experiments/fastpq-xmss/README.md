# FASTPQ leanXMSS aggregation for Sumeragi

`xmss-stark` produces one transparent proof for a batch of synthetic
CommitQCs. The online verifier consumes only the proof and a trusted
statement containing the vote count and a 32-byte root. There is no
per-vote header. Deriving that statement from a new batch still takes
linear work. An independently authenticated statement can be reused.
Never accept a root supplied solely by the prover.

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
   `01 00 || left[32] || right[32]`. The transcript binds the root and
   big-endian 64-bit count. Ordinal bits determine each path to that root.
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
   local equations and the shared edges across votes. The maximum degree comes from seven chain
   bits, two step bits, a digest and a prefix weight. The verifier computes
   the latter in one pass over the count bits. After binding the terminal
   projections, 11 fresh field challenges mix them for a
   [quadratic sumcheck](src/stark/wiring/slots.rs) over nine physical slot
   variables. This yields weighted evaluations of the input and output
   bits at a common Keccak instance point.
6. Batched Keccak GKR and a joint ring-switched WHIR opening at log
   inverse rate 2 check the claims against the same commitment. The
   [standalone kernel](kernel/src/lib.rs) calls the wiring verifier,
   projects input weights onto the 25 raw state lanes and checks the
   transcript to exhaustion. [Its build script](kernel/prepare.py)
   extracts and adapts the pinned verifier arithmetic.
   The vendored notices are in `kernel/`.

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

### Physical trace

| Local slots | Purpose |
| --- | --- |
| 0 | Message hash |
| 1–80 | Active WOTS+C steps |
| 81–93 | WOTS public-key sponge |
| 94–125 | Owned XMSS parents, then unused path slots |
| 126 | Addition carries |
| 127–140 | Public leaf and up to 13 public Merkle parents |
| 141–148 | Original WOTS openings, ten per state |
| 149–159 | Unused |

For `N` votes, let `B` be the next power of two at least
`max(2, ceil(N / 3))`. The trace has 512 columns of `B` states. A vote's
high two ordinal bits select the group and its low bits select the
position within each column. Group zero comes first. Groups one and
two interleave their columns, putting their authentication paths last.
[The column mapping](src/stark.rs) is fixed even when a late signer
needs all 32 levels. The fourth group is virtual and has zero projections.

The prover scans for the last nonzero state. The Keccak prover can
reuse a single padding block for all complete zero blocks after that
point. The commitment and the two sumchecks still cover the full domain,
including the actual value of Keccak(0). The verifier applies the same
column mapping at one random point, with no scan over votes or paths.
The domain sizes remain 4,096, 65,536, 262,144 and 1,048,576 states.
The measured change includes path sharing, this layout, reuse of padding
and reduced interpolation work on inactive rows.

[Tests](src/stark/tests.rs) bypass the input checks to exercise a changed
retiring subtree, altered destination, invalid local links, reordered
votes, duplicated chain steps and unused path rows. Other tests cover
all merge depths, irregular signer schedules, the prefix selectors and
the exact bit evaluations of mixed and all-padding groups.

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

[Shared paths](stark.csv), [the previous packed-chain prover](stark-packed.csv)
and [the upstream leanVM control](leanvm-release.csv) use identical
prefixes of one 5,376-signature corpus. Both FASTPQ layouts pack only
active WOTS+C steps. The prior prover hashes all 32 XMSS parents for
every signature. Earlier [fixed-layout](stark-fixed.csv) and
[header-based](stark-headers.csv) runs are outside this comparison.

The benchmark used Rust 1.99.1 on a shared Apple M2 Ultra with default CPU
flags, 16 codegen units, no LTO and 23 native prover workers. Both FASTPQ
drivers used `rustc -C opt-level=3` with their standalone development
relation source and cached release libraries for Sumeragi, leanXMSS, the
proof kernel, arithmetic and instrumentation. The Cargo recipe builds
the same relation through the full FASTPQ development interface.

The external leanVM control uses upstream aggregation with `OutputClaims::All`,
log inverse rate 2 and no child proofs. The verifier receives independently
reconstructed sorted key and message pairs. Claim construction, decoding
and duplicate-leaf preflight are outside its timer. Its public claims bind
only keys and messages.

The [driver](src/prove.rs) measures direct verification with Sumeragi
message reconstruction and reserved-index checks, root preparation alone,
proof verification from a prepared statement and the complete FASTPQ
receiver operation. Compare prepared verification with the leanVM verifier.
Use full verification when starting from a fresh batch. Each timed operation
has a warmup and nine samples. Each prover runs once per batch size per
process. Input loading, fixture generation and preflight are outside the
timers. Each proof is also checked against changed inputs and corrupted bytes.

Each series contains three processes. The packed and leanVM controls
ran first, followed by the shared prover. Each column reports the median
of its three results. Verification uses the median of three nine-sample
medians. Process CPU sums all threads. Measurements are independent,
so a full verification can time below a prepared one under load. Wall
times on this busy host are especially sensitive to scheduling. The CSVs
record both clocks in nanoseconds.

### Proving time per batch

| CommitQCs | Packed CPU (s) | Shared CPU (s) | CPU change | leanVM CPU (s) | Packed elapsed (s) | Shared elapsed (s) | leanVM elapsed (s) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.473 | 0.398 | -15.8% | 0.907 | 0.31 | 0.33 | 0.33 |
| 16 | 3.905 | 4.018 | +2.9% | 5.811 | 1.30 | 2.14 | 1.75 |
| 64 | 13.448 | 12.497 | -7.1% | 21.445 | 3.92 | 4.93 | 7.26 |
| 256 | 51.340 | 43.997 | -14.3% | 78.678 | 12.92 | 14.93 | 22.91 |

At 256 CommitQCs, shared proving took 41.96–44.92 CPU seconds across the
three processes, versus 50.51–51.77 for the packed prover. Its median
elapsed time increased from 12.92 to 14.93 seconds. The 16-QC case used
more prover CPU. A single QC has no repeated signer, so the change at
one QC reflects layout, implementation and run variability. Peak resident
memory across the complete processes was 9.64 GB for shared FASTPQ,
11.70 GB for packed FASTPQ and 19.34 GB for leanVM.

### Verification CPU milliseconds per batch

| CommitQCs | Direct | Prepare | Shared prepared | Shared full | Packed prepared | Packed full | leanVM |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.599 | 0.098 | 7.351 | 5.235 | 4.557 | 5.369 | 13.402 |
| 16 | 9.772 | 0.264 | 6.370 | 7.010 | 6.653 | 8.022 | 11.793 |
| 64 | 36.190 | 0.524 | 6.583 | 7.089 | 4.639 | 9.802 | 11.893 |
| 256 | 140.580 | 1.713 | 6.114 | 8.855 | 7.169 | 7.510 | 13.565 |

Direct verification wins at one QC. At 256 CommitQCs, full verification
used 6.3% of direct verification CPU. It cost more than the prior
packed verifier. Verification with a trusted count and root used
45% of leanVM verifier CPU. Only this prepared path has sublinear
work. A fresh batch requires linear work to authenticate its contents
and derive its statement. These figures exclude the cost of proving.

### Cryptographic payload bytes

| CommitQCs | Signatures | Direct | Shared | Packed | leanVM |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 21 | 47,544 | 184,968 | 181,464 | 191,912 |
| 16 | 336 | 760,704 | 228,840 | 224,040 | 239,472 |
| 64 | 1,344 | 3,042,816 | 255,976 | 251,496 | 257,472 |
| 256 | 5,376 | 12,171,264 | 269,944 | 267,704 | 282,976 |

Both FASTPQ layouts send only the proof. The new path checks require
additional projections. At 256 QCs the proof grew by 2,240 bytes.
The figures exclude framing and public inputs. Sending leanVM claims
instead of reconstructing them locally adds 430,105 bytes at 256 QCs.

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
