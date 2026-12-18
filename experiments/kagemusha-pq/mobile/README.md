# Isolated low-memory Android prover

This is an offline overlay for the [experimental wallet](../README.md) only.
It targets exactly qp-plonky2 1.6.0 and the wallet's fixed proof profile.
It changes prover storage, evaluation and the joint sampling of leaf salts.
The backend verifier, circuit, hash functions, signatures, witness blinding,
query count and expanded proof layout stay the same. Both wallets use the same
compact decoder. The stock prover samples independent salts. The mobile prover
uses one secret per opened index across the three private trees. The stock
verifier can authenticate the result but cannot establish its hiding properties.

The mobile Poseidon2 permutation uses the gate implementation's deferred
Goldilocks reductions for the linear layers. It combines seven sets of
external round constants with the preceding matrix outputs. A row has
weight seven, and each combined output uses four rows plus one constant.
The bound of 29 times the largest 64-bit word fits the 96-bit reduction.
The internal linear layer still uses the full 128-bit reduction.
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
  several stripes. For stripes of at least four leaves and cap
  subtrees of at least eight, combine each consecutive group of four leaves
  into one root. Build the upper tree from these roots in leaf order, across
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
  digests. Four independent Horner chains in `x^4` evaluate the coefficient
  classes modulo four. The four points of the group share this fourth power.
  Recombine at each point to regenerate the leaf and the three neighbors,
  restoring the two omitted path levels. Rayon uses indexed collection to
  preserve ordering.
* **Public columns.** Both builds omit the unsalted constant and permutation
  rows, paths and openings at ζ from the transport. A standalone verifier
  rebuilds the public commitment or loads independently approved columns.
  Include the rebuild or installation in cold verification measurements.
  A prover shares the existing tree. Both builds restore all public
  evaluations before deriving FRI queries and check the same signed histories.

The fixed profile has `n = 32768`, `R = 64`, cap height 0 and equal public
and trace degrees. The root covers all 64 stripes. Retaining the
upper tree removes 96 MiB of digests per full commitment. Generating one
stripe of salts at a time avoids retaining a 64 MiB salt table for each
blinded commitment. The verifier's public column cache uses the same
grouping without salts. The overlay assumes the std, parallel, chacha and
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
reconstructed. A singular interpolation matrix can still require eight
more extension values independently of this score. The stock verifier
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

## Direct masked opening on the monetary circuit

The optional `--direct-study` build measures a terminal proof with no FRI
rounds. It is incompatible with the two other studies. The regular payment
and credit still use FRI. Each direct measurement starts from the same
assigned monetary inputs and parent proofs, reruns the random generators,
and commits again under a separate challenge domain. Both parent verifiers
in the existing circuit still use FRI. A direct proof cannot be forwarded
as a parent or used to move funds.

```sh
python3 -B mobile.py "$OUT/direct" --direct-study
(
  cd "$OUT/direct/wallet"
  export CARGO_TARGET_DIR="$OUT/direct-target"
  cargo test --locked --release --lib -- --nocapture
  cargo ndk -t arm64-v8a --platform 26 build --release --locked --bin kagemusha-pq-recursive
)
```

Use the same strip and USB procedure above with the separate executable
and an unused output directory. Use only fresh test identities. Each
`direct role=` line measures an in-memory Norito frame signed with a new
ML-DSA-65 test key outside the grant. The verifier reconstructs the statement
from the original request or the actual cyclic payment. It uses only the
decoded frame and local verification parameters for the proof check. The
measurement also requires the cyclic reader to reject the direct proof.
The cyclic reader rejects it at its length bound, before circuit verification.
A failed diagnostic stops the staged transfer. Only the standard records
are exported. Timings for the surrounding wallet
stages include two provers plus negative checks and cannot qualify latency.
The `send_us` field covers fresh PLONK generation, direct opening, signing
and packing for that role. It excludes witness assignment, authorization
and key generation. The `verify_us` field covers frame decoding, signature
verification and the native proof check.

### Protocol under test

For the pinned 32,768-row circuit, commit the 53 wires, 10 permutation
columns and 16 quotient chunks in their original challenge order. Retain
all 79 evaluations at z and the two shifted Z evaluations. The verifier
replays the challenges, evaluates the fixed columns from its pinned setup
and checks both PLONK quotient identities. No public column is supplied
by the sender.

For shift s, write each committed column as
`f(X) = sum_r X^r p_r(X^4 / s^3)` for r from 0 through 3.
Every p has at most 8,192 coefficients. Before drawing any batching weights,
commit the two base-field components of a fresh random extension polynomial
M of that length in a fourth salted tree. The signed response includes the
coefficients of a single polynomial Q. It is the sum of M, an independently
weighted sum of all p, and one independently weighted term for each claim
`f(a) = y`. Each such term before weighting is

```text
(sum_r a^r p_r(T) - y) / (T - a^4 / s^3)
```

The prover checks the remainder. The verifier rejects base-field division
points. After absorbing Q, draw 64 indices and open each distinct quartet
once, in sorted order. The four rows at u, -u, iu and -iu recover the
values of p at `T = u^4 / s^3`. The verifier checks the identity there
and authenticates the quartets and mask against four distinct roots.
The product and quotient salts derive from the wire salt at that position.
Each tree transmits only the siblings outside the queried subtree.
All field words are canonical little-endian Goldilocks values. The fixed
`KPDIR001` transcript contains four roots and 81 extension claims. The
opening contains Q, then 338 words per distinct query, then the four
bottom-up Merkle frontiers in commitment order.

This is a size and implementation experiment. The 64 draws have no assigned
security level. The response mask and original blinding schedule require
a joint hiding analysis for these disclosures. Proximity, Fiat–Shamir
soundness and a cyclic verifier for this format remain open. Never export
the direct transcript or use it to authorize a transfer.

### Size check before another split

For this family of encodings let R be the number of residue classes, N the
trace length, and q the number of distinct cosets opened. With the entire
masked response sent at quadratic-extension width, and one base-field word
per residue of each of 79 private columns at each coset, the payload costs
at least `16 ceil(N / R) + 8 q R × 79` bytes. This omits the signature,
headers, salts, mask rows and authentication. Even allowing splits that
the power-of-two domain cannot realize gives the following minima.

```python
n = 32768
for q in [1, 22, 64]:
    print(q, min((16 * ((n+r-1)//r) + 8*q*r*79, r) for r in range(1, n+1)))
```

One coset costs at least 36,408 bytes at R = 29 in this relaxation.
For 64 distinct cosets the minimum is 292,864 bytes at R = 4.
This calculation only applies when sending both the full response and
the sampled residue values. A new protocol must change one of those costs.

Repeated draws are collapsed to a local sorted set *before* collecting
paths. There is no peer-supplied position list. This implementation calls
the striped backend's single-row API for each member of a quartet. The
backend recomputes the quartet on each call, so the measured opening time
includes that work. Coalescing those calls could reduce prover time without
changing the bytes or the gate counts.
