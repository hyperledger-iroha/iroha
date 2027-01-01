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

## Packed chain verification

1. [Statement preparation](src/stark/public.rs) checks the roster,
   exact quorum, signer order and contiguous heights. The fixture reserves
   index `2*(height-1)+1` for Commit. Each public leaf hashes
   `00 00 || key[40] || message[40] || index_be[4]` with Keccak-256.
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
   equations across votes. The maximum degree comes from seven chain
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

### Physical trace

| Local slots | Purpose |
| --- | --- |
| 0 | Message hash |
| 1–80 | Active WOTS+C steps |
| 81–93 | WOTS public-key sponge |
| 94–125 | XMSS authentication path |
| 126 | Addition carries |
| 127–140 | Public leaf and up to 13 public Merkle parents |
| 141–148 | Original WOTS openings, ten per state |
| 149–159 | Unused |

For `N` votes, the prover allocates `B` blocks, the next power of two
at least `max(2, ceil(N/3))`. Vote `v` starts at
`512 * (v % B) + 160 * floor(v / B)`. This puts three votes in each
512-slot block with a 32-slot tail. The two high vote coordinates select a
group. A fourth, virtual group projects to zero and consumes no Keccak
slots. The prover pads unused physical slots
with zero inputs, whose permutation outputs need not be zero. The
corresponding votes have zero weight in the prefix check.
The verifier folds three copies of the local weights into its slot point,
without building a table over the votes. The exact reduction depends on
power-of-two rounding. At the four measured sizes with 21 votes per QC,
the packed layout uses one quarter of the previous padded trace.

[Tests](src/stark/tests.rs) exercise non-power-of-two batches, arbitrary
step order, omitted steps replaced by duplicates, corrupt addresses,
openings, sponge carry, tree parents, randomizers, indices and public
paths. They submit inconsistent traces directly to the proof generator
so signer-side preflight cannot hide a missing verifier check.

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

The [packed FASTPQ results](stark.csv), [previous fixed-layout rerun](stark-fixed.csv)
and [leanVM control](leanvm-release.csv) use the same 5,376 synthetic signatures.
The fixed layout reserved 240 step slots per vote and used one physical
block for each padded vote. The [earlier header-based results](stark-headers.csv)
used a different public statement and are excluded from this comparison.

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

Three runs rotate the order of leanVM, packed and fixed. Each reported
column is the median of the three per-run results. For verification this
is a median of three nine-sample medians. Independent timings do not add
exactly. Load and scheduling can make a full sample faster than a prepared
one. Process CPU time sums all threads. Wall times on this heavily shared
host are observations only. Both clocks are recorded in nanoseconds in
the CSVs.

### Proving time

| CommitQCs | Fixed CPU (s) | Packed CPU (s) | Fixed / packed | leanVM CPU (s) | Fixed elapsed (s) | Packed elapsed (s) | leanVM elapsed (s) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.955 | 0.468 | 2.04× | 0.794 | 0.61 | 0.34 | 0.47 |
| 16 | 10.042 | 4.171 | 2.41× | 5.658 | 4.08 | 2.11 | 3.31 |
| 64 | 33.581 | 14.329 | 2.34× | 20.531 | 11.08 | 6.33 | 12.67 |
| 256 | 139.825 | 50.011 | 2.80× | 74.606 | 52.07 | 14.82 | 31.15 |

At 256 CommitQCs, packing reduces the trace from 4,194,304 to 1,048,576
Keccak slots. Prover CPU fell by 64.2% against the fixed layout. Across
the three complete processes, maximum resident memory peaked at
11.70 GB for packed FASTPQ, 30.49 GB for fixed FASTPQ and 19.26 GB for leanVM.

### Verification CPU milliseconds per batch

| CommitQCs | Direct | Prepare | Packed prepared | Packed full | Fixed prepared | leanVM |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.505 | 0.116 | 5.249 | 5.279 | 4.441 | 13.229 |
| 16 | 10.573 | 0.197 | 6.513 | 6.405 | 6.125 | 11.554 |
| 64 | 34.377 | 0.481 | 5.923 | 7.460 | 6.076 | 16.437 |
| 256 | 130.575 | 1.638 | 6.383 | 9.076 | 7.398 | 15.661 |

At 256 CommitQCs, direct verification took 14.4 times the CPU of full packed
verification. Prepared verification used 41% of leanVM verifier CPU.
The root still takes linear work to derive. The proof verifier visits
one local circuit and a logarithmic number of vote coordinates.

### Cryptographic payload bytes

| CommitQCs | Signatures | Direct | Packed | Fixed | leanVM |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 21 | 47,544 | 181,464 | 188,096 | 191,912 |
| 16 | 336 | 760,704 | 224,040 | 230,448 | 239,472 |
| 64 | 1,344 | 3,042,816 | 251,496 | 246,416 | 257,472 |
| 256 | 5,376 | 12,171,264 | 267,704 | 273,056 | 282,976 |

These counts exclude framing and common public inputs. Both FASTPQ
layouts send only a proof. The leanVM column assumes locally reconstructed
claims. Shipping the claims adds 430,105 bytes at 256 QCs. Routing costs
extra field evaluations, so reducing the trace does not guarantee a
smaller proof at every size. The 64-QC packed proof grew by 5,080 bytes.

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
