# Isolated low-memory Android prover

This is an offline overlay for the [experimental wallet](../README.md) only.
It targets exactly qp-plonky2 1.6.0 and the wallet's fixed proof profile.
It changes prover storage, evaluation and the joint sampling of leaf salts.
In the default build the verifier, circuit, hash functions, signatures, blinding,
query count and expanded proof layout stay the same. Both wallets use the same
compact decoder. The stock prover samples independent salts. The mobile prover
uses one secret per opened index across the three private trees. The stock
verifier can authenticate the result but cannot establish its hiding properties.

The [monetary study](monetary/README.md) adds an opt-in routed transition,
two private reductions and a separate balance commitment check. It verifies
three transfers under a new experimental pin. The optional sizing build
measures the two parent query computations. Both still require FRI.

The [point study](point/README.md) converts the remaining private linear
read into a single evaluation and checks it locally. Its two-parent
sizing build also measures the fixed wiring computation. The opening
is still missing and the wallet retains the full FRI verifier.

The [column study](columns/README.md) checks a path-free response to
this evaluation in a separate process. Its sizing test uses the exact
verified parent proofs to select the two response transcripts. The
opening exceeds the byte limit. FRI remains mandatory.

The [coefficient study](gap/README.md) uses two univariate tests
without an aggregate response. It checks the polynomial product
privately and derives both outstanding targets in a separate process.
The paired circuit includes all 18 projection minors per slot. It still
needs authenticated openings and retains the pinned FRI proofs.

The [shifted quotient study](quotient/README.md) reduces all six
evaluation claims and their degree limits to two joint linear equations
on equal-width polynomials. It also tests a four-block table with no
individual evaluation messages. Both sizing circuits include the actual
Receive transition. Authenticating the table reads remains open. Only
the original FRI proofs authorize payments.

The [routing study](route/README.md) rebuilds both parents from
diagnostic bytes, expected statements and the fixed wiring table.
The sender seals an early table including the offsets and pads, then
seals both late vectors. Each parent derives four scalars after the
192-byte packet and checks the target in two ways. The public weights
now include the required zeros of the early table and two endpoints
of the late product in the same linear claim over all three vectors.
The sender now reduces that sum to five polynomials at a common point.
Both slots derive its public weights. The 48-byte seal of the product
halves leaves 258 bytes in the monetary model. The sender alone checks
the five evaluations. Authentication under all three seals is open.
Only the pinned FRI proof authorizes the wallet.

The [two-point study](twin/README.md) derives both queries in a
separate process from the approved setup and bounded transcript. Its
sizing test keeps both parent transcripts private and applies the
reduction to the linked Receive itself. The private remainder identity
still requires a hiding public opening against both commitments.

The optional [tensor build](tensor/README.md) changes the verifier,
gate set, transcript and circuit pin in an isolated copy. It is mutually
exclusive with the other studies. Its two parents can be verified again
at the same geometry. It retains FRI and exceeds the payment budget.

The separate [hiding study](hiding/README.md) stages that same circuit
with an additional host measurement of Plonky3 hiding WHIR. The four
external openings cover only the first Send. They play no role in payment
acceptance or the Android comparison.

Two further builds share [root-pair constraints](root-pairs.patch)
across queries within each tree. The [joint study](joint/README.md)
uses `--joint-study` for a signed WHIR record on each Send. The
[fold study](fold/README.md) uses `--fold-study` to discharge the
reduced claim against the original FRI commitments in both parents.
Each has a distinct pin and requires a fresh setup, column cache,
binary and benchmark. The studies are mutually exclusive.

The [wire mask study](mask/README.md) adds a host verification command
to the rotated profile using its original setup and cache. It checks a
linear masking model on public transfers. The [formal models](proof/README.md)
cover the full table identity, coefficient folds, finite mask distributions
and a conditional ancestry bound. Run `bash proof/check.sh` from this
directory to replay the complete set.

The [packed study](packed/README.md) uses `--packed-study` to compare
two independently signed packed Sends and a terminal return credit
against the same authorized states in the rotated wallet. It retains
the query schedule and checks both parents inside the Receive circuit.

The [cyclic study](cycle/README.md) uses `--cycle-study` for a full
three-leg chain. The [padded study](padded/README.md) adds a masked
column sumcheck via `--padded-study`. The [functional study](functional/README.md)
uses `--functional-study` to compare a separate opening of one scalar
against the first verified Send. The [joint parent commitment](sealed/README.md)
uses `--sealed-study` to check a private opening of both ordered parent
records inside every child. These isolated builds reconstruct the public
circuit locally and have no setup-file argument.

The [affine study](affine/README.md) uses `--affine-study` to combine both
PLONK identities and all ten tensor evaluations per parent. It retains
the sealed wallet's source authentication through a new FRI composition.

The [power study](power/README.md) uses `--power-study` to check a masked
sum over every Poseidon2 substitution in all three Send trees. After
33 rounds the prover expresses the linear query as 14 matrix products.
Four more rounds reduce these to one private bilinear evaluation. Seven
passes check the arithmetic without sending the trace. Both parents and
the offline recipient still require FRI.

The [line study](line/README.md) uses `--line-study` to reduce both
points to one 23-variable evaluation of the original coefficient table.
A two-round masked sumcheck reduces that value and a degree test to
one linear query. The private check streams all 64 cosets per tree with
no Merkle paths. Both parent verifiers and the recipient still need FRI.
The [phase model](phases/README.md) describes the conditional privacy
result for the three contributions.

The [rank-two study](rank-two/README.md) uses `--rank-two-study` to
verify the masked two-point calculation inside both parents. Its
authentication backend still requires a complete FRI proof.

The [public setup study](setup/README.md) uses `--setup-study` to replace
the fixed-column FRI openings with a two-parent sumcheck and public
recomputation. It also checks a masked reduction of the ten targets inside
the prover. Private source authentication still uses FRI.

The [coefficient study](coefficients/README.md) extends the sealed circuit.
Both parent transcripts absorb lattice commitments to the original columns.
A separate host verifier checks batched openings for two signed Sends.
The recursive verifier still authenticates its columns through FRI.

The [Lean model](Terminal.lean) proves algebraic identities for the
weighted projections, round coefficients, adjacent-bit folds, explicit
multilinear sum, rotation, normalization, split FRI forms and shared
Merkle orientation. It assumes field operations and constrained bits.
It does not prove Rust correspondence or any cryptographic property.
From this directory, use the repository's pinned Lean 4.30.0 with Std.

```sh
scratch=$(mktemp -d)
cp Terminal.lean "$scratch/"
(cd "$scratch" && lean -DwarningAsError=true -o Terminal.olean Terminal.lean &&
  LEAN_PATH="$scratch" leanchecker -v Terminal)
```

The mobile Poseidon2 permutation uses the gate implementation's deferred
Goldilocks reductions for the linear layers. It combines seven sets of
external round constants with the preceding external matrix outputs.
On AArch64 the remaining set enters the final internal mix. A row has
weight seven, and each combined output uses four rows plus one constant.
The bound of 29 times the largest 64-bit word fits the 96-bit reduction.
In the AArch64 S-box and internal mix the staged backend reduces 128-bit
products using the Goldilocks identity B² = B − 1 with B = 2³². For
a high word a + B b, the correction to the low word is B a − a − b.
Carry and borrow are combined before a single correction by B − 1. The
internal matrix diagonal is loaded outside the round loop. On AArch64 the
last initial matrix multiplication adds the first internal constant.
Each following internal mix adds the next round's constants before the
128-bit reduction. Summing the other 11 lanes can proceed independently
of the lane-zero S-box. Other targets use the pinned scalar S-box and
internal mix.
Constants, rounds, sponge modes and leaf lengths stay fixed. The staged tests compare every output
lane to the pinned permutation, including noncanonical state words, then
compare salted leaves and parents. The host verifier uses the stock backend.

## Reproduce

Start in `experiments/kagemusha-pq`. Use a fresh absolute output path outside
all checkouts and a local Cargo cache containing the locked dependencies.
The commands below assume a Rust toolchain with the Android arm64 target,
cargo-ndk, and an Android NDK with its LLVM programs on PATH. Set
`ANDROID_NDK_HOME` for that NDK.

```sh
set -eu
OUT="$(mktemp -d)"
export RUSTUP_TOOLCHAIN=1.99.1
export CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216
export CARGO_TARGET_DIR="$OUT/reference"
cargo build --release --locked
REF="$CARGO_TARGET_DIR/release/kagemusha-pq-recursive"
"$REF" pin
cargo test --release --locked --example settlement
```

Check the host pin against the approved circuit. The regression test binds
the current profile to `7807752b31e0ec9440fb8cc436b3a07e639f35771aba99be7cece81144246233`.
Preserve the host's separate setup digest for the exact file you prepared.

```sh
PIN=7807752b31e0ec9440fb8cc436b3a07e639f35771aba99be7cece81144246233
SETUP="$OUT/setup.norito"
"$REF" prepare "$PIN" "$SETUP" > "$OUT/prepare.log"
SETUP_SHA384="$(awk -F'[ =]' '/^setup_sha384=/{print $2}' "$OUT/prepare.log")"
test "${#SETUP_SHA384}" -eq 96
COLUMNS="$OUT/columns.norito"
"$REF" columns "$PIN" "$SETUP" "$SETUP_SHA384" "$COLUMNS" > "$OUT/columns.log"
COLUMNS_SHA384="$(awk -F'[ =]' '/^columns_sha384=/{print $2}' "$OUT/columns.log")"
test "${#COLUMNS_SHA384}" -eq 96
python3 -B mobile.py "$OUT/mobile"
export CARGO_TARGET_DIR="$OUT/target"
(
  cd "$OUT/mobile/wallet"
  cargo test --release --locked -- --test-threads=1
  cargo test --release --locked --example settlement
  cargo ndk -t arm64-v8a --platform 26 build --release --locked
)
llvm-strip --strip-unneeded -o "$OUT/arm64" \
  "$CARGO_TARGET_DIR/aarch64-linux-android/release/kagemusha-pq-recursive"
```

The staging script authenticates the cached crate archive with the SHA-256 in
the wallet lockfile. Select a specific copy with `--archive PATH` if needed.
It applies [backend.patch](backend.patch) and [cache.patch](cache.patch)
to an extracted copy and adds [striped.rs](striped.rs) to that backend.
The [mobile CLI overlay](prover.patch) applies only to the staged wallet. Only the staged manifest uses the
path override. The staged lock changes just the backend source and checksum.
The original registry and Iroha workspaces are untouched.

On a separately authorized USB Pixel 6, the following runs real payments and
then replays the public records on the host with the stock backend.

```sh
python3 -B pixel.py "$OUT/arm64" "$OUT/phone" --pin "$PIN" --rounds 3 \
  --setup "$SETUP" --setup-sha384 "$SETUP_SHA384" \
  --columns "$COLUMNS" --columns-sha384 "$COLUMNS_SHA384" --peak-limit-mib 512
"$REF" verify "$PIN" "$OUT/phone/public" "$SETUP" "$SETUP_SHA384"
```

Add `--prover-columns` to both `pixel.py` and `compare.py` to reuse these
same approved public columns for proving. This requires both pinned files.
The staged CLI takes `run PIN ROUNDS NEW_DIR SETUP SHA384 COLUMNS COLUMNS_SHA384`.
The `build_prover` timer includes reading the cache, checking the file
hash, geometry, root and setup binding, rebuilding the local circuit,
and checking all constant and permutation coefficients. The prover
skips the public extension and tree construction, then checks the
complete verifier key and common data. A mismatch aborts the command.
The verifier still authenticates every proof. Private tables and salts
are generated locally. Keep cached and uncached runs separate.

The phone first runs the prover. A fresh process then verifies the public
export with only the setup. A second fresh process verifies the same files
with the separately pinned public columns. Both processes must succeed.
Omit both column arguments from the runner and comparator to skip the
second verifier. Never accept a cache or hash supplied by a payer.
For an independent reconstruction, omit both setup arguments from the last
command. For a matched dense control, build the unmodified wallet directory
with the same Android target and flags and a fresh target directory. Keep the
same setup file, pins, workers and number of rounds. Use a separate output
path and record the dense peak even when it exceeds the mobile budget.

## Memory and equivalence

* **Copy constraints.** After path compression the builder records the last
  routed wire of each class, indexed by the representative, including virtual
  representatives. A second row-major pass writes the successor's field value
  at the previous wire's column-major location. The first visit closes each
  cycle and a singleton points to itself. This removes per-class vectors and
  the full wire-neighbor hash table.
* **Commitments.** Let `n` be the trace length, `R` the expansion factor,
  `g` the coset shift and `w` a primitive root of order `nR`. At position
  `i = r + R*j`, evaluate the polynomial at `(g*w^r)*(w^R)^j`. Split each
  length-`m` polynomial as `a(x) + x^(m/2)*b(x)`. On the even and odd
  subcosets the multiplier is constant with opposite signs. Split by the
  low exponent bit first to produce bit-reversed rows directly. One table
  of multipliers incorporates the shift for every column in the stripe.
  Each worker reads rows and salts in leaf order and reuses a row buffer.
  Process stripes in bit-reversed residue order so a cap subtree can span
  several stripes. For blinded commitments with at least 64 leaves
  per stripe and 128 per cap subtree, hash consecutive groups of 64
  leaves into subtree roots. Otherwise use groups of four when the stripe
  and subtree have at least four and eight leaves respectively, and one
  leaf for smaller geometries. Build the upper tree in leaf order across
  stripe boundaries. No wallet witness file is written.
* **Leaf salts.** [The private prover](leaf.patch) shares a fresh OS-seeded
  ChaCha20 source across the wire, product and quotient commitments of
  exactly one proof. Witness blinding and standalone commitments use
  independent sources. Partition the Merkle leaves in order into runs of
  up to 256 leaves, capped at the polynomial length. Use the run index as
  stream number and draw four field elements per leaf with the backend
  sampler. Replay the complete run when opening to reproduce the wire salt
  through rejection sampling. The source and stream state stay out of
  proofs, setup and caches.
  Each wire salt is a separate [leaf key](../src/multiproof/leaf.rs) of
  four canonical little-endian 64-bit words. Set the ChaCha20 counter
  to zero. Stream bytes are the absolute Merkle index as LE32 followed by
  phase (2 for products or 3 for quotient), 1, 0x50 and 0x4b. Keep the
  first four LE64 draws strictly below the field order. Exhausting 16
  draws returns a commitment or decoding error. Each private tree receives all four salt words.
  Only queried wire salts leave the prover. This relies on opening all
  three rows at exactly the same indices. Never expose an entire run
  or reuse the source for another proof. TODO: review hiding with the
  correlated salts, generator assumptions and sensitive state in memory.
  This implementation cannot guarantee erasure of all temporary keys.
* **FRI evaluation.** The first folded polynomial has extension-field
  coefficients. The domain and shift lie in the base field, so the prover
  evaluates each coordinate separately with short FFTs, sharing one root
  table. It restores natural order before the existing bit reversal. For a
  singleton or a polynomial with a nonzero high coefficient it uses the
  ordinary full transform.
* **Quotient.** Regenerate the columns for one residue and restore
  natural row order by bit reversal. Its next trace
  point is row `(j+1) mod n` in that same block. Restore the natural index
  for each quotient value before interpolation. The denominator and
  vanishing constraints still use the original evaluation indices.
* **Queries.** After transcript sampling, evaluate the requested rows from
  coefficients, regenerate the salts, and recover paths from retained
  digests. For a group of 64, evaluate the 64 coefficient classes
  modulo 64 by Horner's method at the shared point `x^64`. A shifted
  64-point FFT restores the bit-reversed values. Hash the same rows and
  salts to recover the six omitted sibling levels. The four-leaf case
  uses four Horner chains in `x^4` and restores two levels. Indexed
  parallel collection preserves ordering.
* **Public columns.** Both builds omit the unsalted constant and permutation
  rows, paths and openings at ζ from the transport. A standalone verifier
  rebuilds the public commitment or loads independently approved columns.
  Include the rebuild or installation in cold verification measurements.
  A prover shares the existing tree. Both builds restore all public
  evaluations before deriving FRI queries and check the same signed histories.

The fixed profile has `n = 32768`, `R = 64`, cap height 0 and equal public
and trace degrees. The root covers all 64 stripes. At 2²¹ leaves the retained digest
array has `2 × (2²¹ / group_size − 1)` entries of 32 bytes. The private
array uses 2,097,088 bytes, 30 MiB less per tree than grouping by four.
The unsalted public column cache keeps groups of four. These counts
exclude scratch buffers, roots and allocator costs. Generating one stripe
of salts at a time avoids keeping a 64 MiB salt table per blinded
commitment. The overlay assumes the std, parallel, chacha and
randomness features selected here.
It changes an internal FRI call signature. A compact batch does not support
dense leaf access or serialization of prover tables. Public verifier export
is independent of that restriction. Do not use this overlay as a general
registry replacement.

[Integration tests](stripes_test.rs) compare commitments, FFT columns, opened
rows and authentication paths with dense evaluation, including salted and
unsalted leaves. The wallet test additionally checks the stock circuit pin
and generates recursive proofs after restoring the approved setup. Cross-build
verification checks the complete quotient and proof path. These checks do
not establish a quantum security bound or production wallet qualification.

## Compare complete exchanges

The log's `proof_bytes` is the expanded backend proof. Use the actual
`payment_bytes` of the signed Norito frame for transport decisions. Query
collisions and path sharing vary across rounds. The first exported frame
cannot represent the maximum over repeated payments.

The [comparison command](../compare.py) requires a complete prepared PQ
run and at least three separate matching Spartan captures. It reads files
without contacting a device. Set the three control paths to original logs
from the same model, Android API and MemTotal, with the same worker setting.
Keep capture provenance separately. Hashes alone cannot prove that a
device was used or that the timing log is authentic.

```sh
python3 -B compare.py "$OUT/phone" "$CONTROL1" "$CONTROL2" "$CONTROL3" \
  --model 'Pixel 6' --pin "$PIN" --executable "$OUT/arm64" \
  --setup "$SETUP" --setup-sha384 "$SETUP_SHA384" \
  --columns "$COLUMNS" --columns-sha384 "$COLUMNS_SHA384" --peak-limit-mib 512 --report-only
```

To compare alternating runs, launch a new one-round PQ process for each
independent control. Pass the first PQ directory as above, then append
`--additional-run "$OUT/phone2" --additional-run "$OUT/phone3"` for the
next two. Keep directories and control logs in capture order. This mode
requires three to ten distinct allocations and the same number of controls.
It checks the device profile, approved inputs and proof dimensions for
every capture, and uses the largest process peak and frame across them all.
Keep a separate log of execution order. The parser cannot verify chronology.

For a real 4 GB trial, first verify the physical SKU and run `pixel.py`
with its exact model, `--max-mem-kib 4194304`, and three or more rounds.
Capture the signed-parameter native Spartan first-leg test on that device.
Retain the worker setting as `workers=4` immediately after the device line
and the verified SHA-256 of each test input. The parser expects the native
fixture's complete stage sequence including request issuance, witness work,
proof generation and credit-status verification. It rejects duplicate
controls and incomplete records. Use the same model with
`--confirmed-4gb-sku --require-envelope` in place of `--report-only`.
The command checks the median first exchange, the peak of each PQ process
against the same budget (768 MiB by default, 512 MiB above), and the
largest request, payment or credit across both directions and all rounds.
The production envelope cap is 10,034 B. The private payment target is
strictly smaller. The envelope gate also requires every signed payment
to be at most 10,033 bytes in both directions, even if the median fits.
Check the complete canonical monetary proof against 5,120 bytes separately.
The report lists prover preparation
and each fresh verifier's setup, optional cache installation and full audit
times separately from the first exchange. Report-only mode can exit
successfully even when the envelope fails. These checks do not qualify durable completion,
privacy, custody or the full set of production wallet operations.

## Path sharing experiment

This separate prover deliberately biases the distribution of Fiat–Shamir
queries. It has no security equivalence claim and is excluded from ordinary
builds. Never use it for production funds. Review grinding, hiding,
implementation fingerprinting and the recursive composition before
considering any use beyond this study.

```sh
python3 -B mobile.py "$OUT/paths" --path-study
(
  cd "$OUT/paths/wallet"
  cargo test --locked --release --test paths
  cargo ndk -t arm64-v8a --platform 26 build --locked --release
)
```

Use a separate target directory for that build. Run general tests in the
ordinary stage. The experimental prover rejects other circuit shapes,
including the small proof fixtures. The two studies are mutually exclusive.

The [search](paths.rs) observes only the public challenger after the
commitment phase. For nonces 0 through 32,767 it checks the ordinary
one-bit PoW, then draws all 22 indices. Keep only sets that reach 22
distinct leaves even after the last fold, with one through five indices
in each of eight equal top subtrees. Exhaustion aborts the study.
Select the fewest transmitted sibling hashes, breaking ties by lowest
nonce. Compute openings only once for the selected nonce.

For sorted distinct leaves of a height `h` binary tree the first path
costs `h` siblings. Each next leaf sharing `p` high bits with its
predecessor replaces one sibling with `h - p - 1` siblings. This applies
to three height-21 trees and one each at heights 17 and 13. The tail is
reconstructed from exactly 128 points including the prior fold outputs.
The stock verifier
derives the actual queries and checks the complete proof. It enforces
neither the search nor its extra filters. Report these measurements
separately from ordinary prover timings and sizes.

## Authenticated opening experiment

This optional build measures a second commitment opening during each Send
and Receive. Normal builds omit the hook. The standard monetary proof still
runs and is the only proof sent to a wallet. Use a fresh output directory
and the toolchain, setup, columns and pins from the build instructions.

```sh
python3 -B mobile.py "$OUT/study" --opening-study
(
  cd "$OUT/study/wallet"
  export CARGO_TARGET_DIR="$OUT/study-target"
  cargo test --release --locked --test opening
  cargo ndk -t arm64-v8a --platform 26 build --release --locked
  llvm-strip --strip-unneeded -o "$OUT/study-arm64" \
    "$CARGO_TARGET_DIR/aarch64-linux-android/release/kagemusha-pq-recursive"
)
python3 -B pixel.py "$OUT/study-arm64" "$OUT/checked" --pin "$PIN" --rounds 1 \
  --setup "$SETUP" --setup-sha384 "$SETUP_SHA384" \
  --columns "$COLUMNS" --columns-sha384 "$COLUMNS_SHA384" --peak-limit-mib 512
grep '^checked_opening ' "$OUT/checked/pixel.log"
"$REF" verify "$PIN" "$OUT/checked/public" "$SETUP" "$SETUP_SHA384" \
  "$COLUMNS" "$COLUMNS_SHA384"
```

The four extra log records exclude this build from the timing comparator.
The [hook](opening.patch) borrows the three real salted commitments after
the original PLONK openings. The independent transcript binds the profile,
oracle widths, caps, evaluation points and 81 claims. It never advances the
monetary transcript. The verifier receives the public inputs and in-memory
proof. Its API has no private table or prover challenger.

The [reduction](../tests/opening.rs) weights the 79 claims at ζ and the
two Z claims at gζ. It sums the product of two multilinears over seven
column bits and 15 coefficient bits. For column j and coefficient i the
second table contains `a[j] ζ^i + b[j] (gζ)^i`, with shifted weights only
on the two Z columns. The 79 columns are padded with zeros to 128. The
verifier reconstructs the linear term of each quadratic round from the
running sum. The 44 extension words and final value y cost 720 bytes.

For the [terminal check](../tests/opening/product.rs), let P be the
column-weighted polynomial of length N, and r the 15 row challenges.
The reversed equality weights are the coefficients of
`R(X) = ∏ᵢ (rᵢ + (1 − rᵢ) X^(2^i))`. The coefficient of degree N−1 in
P R must be y. This uses the [reversed-polynomial inner product](https://eprint.iacr.org/2025/419.pdf#page=21).
Two 2N-point FFTs and an inverse transform give the complete product.
Let a be its adjacent coefficient of degree N−2. Shift the identity by
two to keep the target coefficient above the lower polynomial's degree
even with one degree of slack. The verifier checks

```text
x² P(x) R(x) = A(x) + x^N (a + x (y + x H(x))).
```

The [opening prover](../tests/opening/public.rs) commits the base-field
components of A and H in a fourth independently salted batch. It binds the
terminal value, a and this cap before deriving x outside the base field.
It binds the three evaluations before proving their logical expressions
against all four caps using FRI. Every run also changes the openings in a way
that preserves the displayed identity and requires FRI verification to fail.

`terminal_bytes` counts the auxiliary cap, adjacent coefficient, three
evaluation claims, actual compressed initial rows and paths, fold values,
fold paths, FRI caps, final polynomial and grinding word. Counts use native
FRI path compression. They omit query indices, wallet-specific late-fold
projection, original caps and PLONK claims, framing, wrapping and the
720-byte reduction. Even the initial row values alone cost 792 bytes
per distinct query at this profile.

TODO: establish a hiding and soundness argument and a recursive verifier
for a design that fits the budget. The current blinding analysis cannot
be assumed to cover two sets of openings on the same witness. No extra
claims, witness values or proof bytes from this diagnostic leave memory.
Only counts and timings are reported.

## Batched opening on the monetary circuit

The optional `--direct-study` build measures a terminal proof with no FRI
rounds. It is incompatible with the two other studies. The regular payment
and credit still use FRI. Each direct measurement starts from the same
assigned monetary inputs and parent proofs, reruns the random generators,
and commits again under a separate challenge domain. Both parent verifiers
in the existing circuit still use FRI. The cyclic wallet rejects study
proofs as parents. They cannot move funds.

```sh
python3 -B mobile.py "$OUT/direct" --direct-study
(
  cd "$OUT/direct/wallet"
  export CARGO_TARGET_DIR="$OUT/direct-target"
  cargo test --locked --release --lib -- --nocapture
  cargo test --locked --release --lib prove_and_verify_batched_opening_in_circuit -- --ignored --nocapture
  cargo ndk -t arm64-v8a --platform 26 build --release --locked --bin kagemusha-pq-recursive
)
```

Use the same strip and USB procedure above with the separate executable
and an unused output directory. Use only fresh test identities. Each
`batched role=` line measures an in-memory Norito frame signed with a new
ML-DSA-65 test key outside the grant. The verifier reconstructs the statement
from the original request or the actual cyclic payment. It uses only the
decoded frame and local verification parameters for the proof check. The
measurement also requires the cyclic reader to reject the direct proof.
A failed diagnostic stops the staged transfer. Only the standard records
are exported. Timings for the surrounding wallet stages include two provers plus negative checks and cannot qualify latency.
The `send_us` field covers fresh PLONK generation, direct opening, signing
and packing for that role. It includes witness generators inside the prover
and excludes the initial input assignment, authorization and key generation.
The separate algebra check is excluded from both
opening and generation times. The `verify_us` field covers frame decoding, signature
verification and the native proof check.

### Batched hiding commitment experiment

The [prover split](direct-backend.patch) keeps the original polynomials
for PLONK arithmetic. Only the separate measurement commits masked
columns. Both sides use the same [transcript](direct/plonk.rs) and
reconstruct fixed columns from the approved verifier. No masked material
is needed to verify the ordinary exported proofs.

Let N = 32,768, g be the Nth root of unity used for the shift and t = 68.
Commit to 53 wire columns, ten product columns, and 16 quotient columns in
that order, preserving the intervening challenges. Each [source](direct/source.rs)
is B_j = f_j + X^N r_j, where r_j has t independently sampled base-field
coefficients. The third commitment includes two extra columns encoding

```text
M = L + X^N V,      length(L) = N − 1,    length(V) = t − 1.
```

L and V are independent random quadratic-extension polynomials. The
coefficient at N − 1 of M is zero. Pad to 2N for the FFT. All three
salted commitments use the same shifted domain of size 2^21. The
[striped prover](striped.rs) uses groups of 64 for the private trees and
recomputes bottom siblings when opening rows.

Absorb the three roots in their PLONK phases. At the resulting extension
point z, restore the leading evaluation of each eight-term PLONK
quotient group and check both identities. Absorb the full 79 local
claims, two claims on the same Z columns at gz and all public evaluations
at z in constants-then-sigmas order. Draw one extension weight per claim
in that order. Let A and C be the weighted sums of the original local
and shifted columns, a and c the corresponding sums of their tails. A
includes public columns with zero tails. Both sides combine those
columns locally from the pinned public oracle. Write y and w for the
weighted claimed evaluations at z and gz.

The [batch reduction](direct/projection.rs) computes a single low quotient
T and a high correction H. Here u = X − z and v = X − gz.

```text
T = L + (A − y) / u + (C − w) / v
H = uv V + v a + u c
```

Both divisions of the low coefficients must have zero remainder. T has
length N − 1, padded with one zero. H has length t + 1. The receiver
recovers M(x) from the sampled sums A' and C', the correction H and the
component evaluation T(x), with u and v evaluated at x.

```text
uv (T(x) − M(x)) + x^N H(x) = v (A'(x) − y) + u (C'(x) − w).
```

Both denominators are nonzero because z is outside the base field. The
two claims at the shifted point reuse the same source values as their
local counterparts.

### Projecting and authenticating the quotient

[Deinterleave](direct/chunks.rs) the padded T into R = 32 components
of length K = 1,024. With coset shift s, set P_j[i] = T[Ri+j] s^((R−1)i).
Then U = x^R / s^(R−1) gives T(x) = sum_j x^j P_j(U).
The last component has one fewer coefficient. Commit all 32 components
as 64 salted base columns on a domain of size 2^16. Absorb H and this
fourth root, then draw 33 independent extension weights.

```text
D(U) = sum_j rho_j P_j(U) + rho_32 U P_31(U).
```

The last term tests the shorter degree bound. Absorb the K coefficients
of D before drawing 64 indices with replacement from the low 21 bits
of canonical base-field challenges. The [opening](direct/rows.rs) contains
one salted source row per tree for each distinct index i and one partial
component row for each distinct i >> 5. The bit-reversed domain gives the
correct U. When rho_0 is nonzero the receiver recovers P_0 from
D(U) and the other 31 components. When it is zero the sender includes
P_0 and the receiver checks D(U) directly. For every source position,
including those sharing U, evaluate T(x) and recover both coordinates
of M(x) before hashing the salted quotient leaf. Four
[sparse frontiers](direct/paths.rs) authenticate the complete leaves.
The transcript fixes the lengths and ordering without a mode byte.

The tag is `KPBTQ001`. Four roots and 79 transmitted extension claims
give a 1,400-byte header including that tag. The opening sends 1,104
bytes for H, 16,384 for D, 91 base words per source position, 66 per
component position (68 if rho_0 is zero) and the frontier digests. D alone exceeds the signed payment
target. A rectangular split RK = N of this type with one recovered
component still sends at least 16(K + c(R−1)) bytes for D and the
component values at c distinct positions, excluding salts and paths.
Even for c = 1, minimizing K + R − 1 over the power-of-two divisors
of 32,768 gives 383 extension words. Those 6,128 bytes plus the header,
H and signature already take 11,941 bytes. Changing only R cannot fit
the payment target. This bound applies to this disclosure layout.

### Privacy and recursion limits

At fixed weights, points and unchanged claims, a change in one shared Z
column can be offset by a tail translation. Interpolate at up to 64
nonzero sample points and require the translation to vanish at z, gz
and their conjugates. Compensating changes to L and V leave T, H and
the sampled values invariant. The [coupling test](direct/coupling.rs)
checks this identity. H still determines the two weighted tail
evaluations at the opening points. The test does not establish hiding
with adaptive challenges or changed commitments. The [independent
coefficient check](direct/descent.rs) checks all 81 local and shifted
claims on each actual transfer. The verifier checks sampled equations. Coefficient and padding checks run locally on the prover.

The [component test](direct/cost.rs) measures a subset of the opening
constraints. The [linked circuit](direct/linked.rs) constrains canonical
query bits, domain points, both opening equations and authentication paths
on every draw. Its standalone test starts at the private opening.

### Signed parent and Receive tests

The [payment test](direct/payment.rs) issues a disposable grant, proves
two bootstraps and a load, then signs one batched Send with the enrolled
owner's key. A fresh process gets a bounded canonical Norito bundle on
stdin. A separate test pin binds all four authority keys and the public
setup and column cache digests. The harness fixes the wallet circuit ID,
scope and reserve. This provisioning establishes trust only for the test.

The child verifies the grant, request, owner signature and parent binding.
It reconstructs the parent witness from the decoded rows and sparse
frontiers, expanding repeated draws in transcript order. The pipe carries the
disclosed correction and response coefficients and public column cache.
It excludes private polynomial tables, prover trees, salt generators and
wallet secrets. The [PLONK
prefix](direct/prefix.rs) binds the statement and eight constant key words,
replays the challenges and checks both quotient identities. The native
reader evaluates the public columns locally. The circuit batches their
claimed evaluations with the private claims and authenticates each sampled
fixed row against the pinned constants and permutation root. The fixed
rows cost gates and no payment bytes. A separate FRI proof exposes only
the 147 statement words.

The [Receive test](direct/payment/receive.rs) uses the signed Send and a
freshly blinded batched proof of the recipient's exact prior Bootstrap
intent. That retry uses the same authorized Lamport message. The
[Receive circuit](direct/linked/receive.rs) takes both statements as
private inputs to the wallet relation, requires both parent selectors and
checks the event authorization. Native code checks ML-DSA-65 signatures.
The child rebuilds the outer verifier without a proof template or an
incoming key, checks the signed Credit against the payment and quote, and
verifies the outer proof. The cyclic reader must reject these records.
The test makes no durable debit, credit or settlement.

Run the following in the staged direct wallet. The optional export
directory must be private and fresh. Bundles include plaintext test terms
and provisioning data, so their sizes are separate from signed transfer
sizes. Leave the variable unset for pipe-only tests.

```sh
set -eu
umask 077
cd "$OUT/direct/wallet"
export CARGO_TARGET_DIR="$OUT/direct-target" RUST_MIN_STACK=16777216
export KAGEMUSHA_TEST_PUBLIC_DIR="$(mktemp -d)"
dir="$KAGEMUSHA_TEST_PUBLIC_DIR"
cargo test --release --locked --lib -- prove_batched_payment_parent_in_circuit --ignored --nocapture >"$dir/payment.log"
grep 'recipient_parent_verified=true' "$dir/payment.log"
cargo test --release --locked --lib -- prove_batched_receive_in_circuit --ignored --nocapture >"$dir/pair.log"
grep 'recipient_credit_verified=true' "$dir/pair.log"
```

The two runs create different authority keys. Use each trusted harness
log's own provisioning pin. Replaying the payment builds a single-parent
proof. Replaying the pair verifies the terminal Credit.

```sh
for record in payment pair; do
  pin=$(sed -n "s/^test_bundle=$record .*provision_sha384=//p" "$dir/$record.log")
  test "${#pin}" = 96
  export KAGEMUSHA_TEST_PARENT_PUBLIC_SHA384="$pin"
  cargo test --release --locked --lib -- --exact wallet::payment::verify_batched_records_from_stdin --ignored --nocapture <"$dir/$record.norito" >"$dir/$record.replay"
  grep 'test result: ok. 1 passed' "$dir/$record.replay"
done
```

### Multilinear evaluation check

The [test-only conversion](direct/tensor.rs) runs locally on the actual
committed batches, forking the challenger after the PLONK claims. For
`a = z` or `a = gz`, set `u_i = a^(2^i) / (1 + a^(2^i))` and
`S = ∏ᵢ (1 + a^(2^i))` for the 15 low row bits. Reject subgroup points.
The multilinear equality weight at index j is `a^j / S`. This selects
the first N coefficients, equivalent to setting the extra high row bit
of a padded column to zero. The two separate pad polynomials are excluded.
Unused column positions are zero. For the shifted product evaluations
only the low column bit varies, selecting the first two product columns.

For two sets of column challenges, a direct coefficient dot product
agrees with folding the claimed evaluations and dividing by S. The
circuit checks the same arithmetic and challenge derivation. This gives
ten evaluation targets over four tables at two row points. The arithmetic
test supplies the expected values locally. It does **not** bind a table
or its padding to a commitment. It sends no new messages, grants no
authority and leaves the full rectangular opening in every batched proof.

TODO: supply a succinct hiding terminal commitment with causal roots,
show binding, degree enforcement, proximity where applicable, adaptive
hiding and post-quantum knowledge soundness under composition. Both full
parent checks and the monetary step must fit one common circuit and key.
The current Receive uses 72,004 rows before padding to 131,072, compared
with the wallet's 32,768. Its terminal FRI proof cannot be spent again.
