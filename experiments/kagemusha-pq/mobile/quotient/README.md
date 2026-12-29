# Checking two evaluations and three degree bounds

**Experimental only.** Both versions end at public queries. The prover
can compare each answer against the full private vectors. The recipient
still lacks a hiding proof that those answers follow from the same
commitments. The wallet therefore continues to require both original
recursive FRI verifications. No diagnostic message enters a payment.

## Run the checks

From the experiment directory, use the [monetary run instructions](../monetary/README.md#running-the-experiment)
with `--quotient-study` and a fresh directory. Use the existing four-wallet,
eight-event policy and the approved monetary pin. The release binary
checks both shifted reads on each transition and passes a bounded request
to a separate `derive-gap` process. It discards the request and response.

Use a different fresh path for the two-parent test. Use Rust 1.99.1 with
the locked offline dependencies and Lean 4.30.0 with leanchecker.

```sh
umask 077
python3.12 -B mobile.py --quotient-sizing "$NEW_PATH"
bash mobile/quotient/replay.sh "$NEW_PATH/wallet"
bash mobile/quotient/formal/replay.sh
bash mobile/quotient/tensor/replay.sh
rustc --edition=2024 --test -Dwarnings -O -C overflow-checks=yes \
  mobile/quotient/power.rs -o "$NEW_PATH/power"
"$NEW_PATH/power" --test-threads=1
cd "$NEW_PATH/wallet"
export RUST_MIN_STACK=33554432
cargo test --release --locked --offline --lib recursive::whole:: -- --test-threads=1
cargo test --release --locked --offline --lib \
  wallet::tests::proved_payment_rejects_changed_ancestors_and_settlement_forks \
  -- --test-threads=1 --nocapture
```

Look for two `whole_pair checked=true` results, one for each encoding,
followed by `gap_parents verified_child=true exact_proofs=2`.

## Shared input and order

The [two-point calculation](../gap/README.md) fixes the padded source F
before the first monetary challenge. In the quadratic Goldilocks
extension, n = 2²⁰, m = n + 3 and y is the claimed masked evaluation.
G is the reversed weight polynomial derived from the 20 coordinates.
The honest split satisfies

    F G = A + T^m y + T^(m+1) B.

The eight outer pads, the interior masks and the entire source digest
are retained. A single salted SHA-384 digest fixes the split representation
before sampling the two evaluation points. These digests are local
bindings. Recomputing them requires private data. A public opening
must link to the same representation at each stage.

## Shifted division

The release study uses the [private divider](quotient.rs) and the
[bounded reader](wallet.patch). The reader recovers B(u) and B(v)
from the four supplied values of F and A. Write I for the line through
the two claims of one polynomial U and Z = (T − u)(T − v). Choose
a common vector width L = 2²¹. For each strict cap D, set h = L + 2 − D.

| U | D | h | Explicit private quotient length |
|---|---:|---:|---:|
| F | 1,048,584 | 1,048,570 | 1,048,582 |
| A or B | 1,048,579 | 1,048,575 | 1,048,577 |

The two evaluations and the degree bound hold exactly when some
polynomial V of degree below L satisfies

    T^h (U − I) = Z V.

Indeed the two distinct nonzero roots force both evaluations. The right
side has degree below L + 2, so the left side forces the cap. In the
other direction the prover divides U − I by Z exactly and shifts by h.
It checks both remainder coefficients. The prefix of h zero coefficients
is implicit. One fresh salt and a single digest bind the ordered three
quotients with their shifts.

The challenger continues after u and v. It absorbs a new domain, the
tuples (point, F, A, B) in order and the quotient digest. Each of two
fresh triples (α, β, t) yields weights λ = (1, α, β). Reject zero
weights, zero t, t in {u,v} and a repeated t. The outstanding equation is

    Σ λᵢ [t^hᵢ Uᵢ(t) − Z(t) Vᵢ(t)] = Σ λᵢ t^hᵢ Iᵢ(t).

The reader returns u, v, both B values, the two triples, twelve read
coefficients and two targets. These 384 local bytes are recomputed
from public data. There are no transmitted responses at t. The
[independent replay](replay.rs) checks the full lengths by successive
linear divisions and a direct sum over powers. The [Lean model](formal/README.md)
proves both directions and counts the accepted pairs of triples for a
false claim under fixed-vector and authenticated-read assumptions.

## Four blocks with a common width

The sizing test also runs a [direct alternative](boundary.rs) on the
same parent captures. Move the target coefficient to degree L by
setting δ = L − m and H = T^δ G. In order, the four L-word blocks
are F, C, A′ and B′. The honest layout uses C = 0, A′ = T^δ A, B′ = B.
The residual is

    H(F + T^(L+1) C) − A′ − T^(L+1) B′ − T^L y.

No entry in either high block reaches the target coefficient. A′
ends strictly below it by the width of its block. The coefficient at
L therefore equals the original masked evaluation minus y. This
requires that F represent exactly the originally committed source.

For each new t, contract the 23 axes from low bit to high bit using
(1, t^(2^i)) for i = 0 through 20, then (1, t^(L+1)), then (H(t), −1).
The target is t^L y. These are homogeneous linear weights. No inverse
of a sum of weights is needed. The two t values are sampled from a
separate domain over the statement, source, point, y and split digest.
Reject base-field points, repeated or conjugate points and zeros of G.
The transmitted diagnostic would need only the split digest in
addition to the preceding messages. The table, individual evaluations
and the shifted quotient digest are absent from this calculation.

The [second Lean model](tensor/README.md) proves the coefficient,
contraction and conditional count. The [standalone arithmetic test](power.rs)
folds all 8,388,608 entries and also exercises nonzero C. A backend
must bind the two table halves at different stages and prove both reads
against the same table. A later digest of a newly chosen table would
not establish this.

## Two-parent experiment

The [sizing harness](sizing.patch) starts after a genuine two-parent
Receive passes the pinned verifier. It looks up both parent captures
by exact proof bytes and all 155 public words. Each circuit runs the
real transition with the same borrowed opening, signature and step.
It requires both enable bits, connects each 147-word parent statement
to the corresponding reduction and binds its eight key words to the
child key. The expected child words come from the verified proof.
The [known columns](known.rs) use selector prefix differences and share
products in the sparse public and constant columns. Each reduction
retains the 18 determinant checks and host comparison of all 38 roots.

The harness proves and verifies each augmented diagnostic separately
with FRI and compares all public results. These outputs include internal
diagnostic values that must remain private in a recursive payment.
The original routing graph still includes both FRI verifiers and uses
the strided sizing layout. The new proof has a different statement
shape and does not verify itself.

## Byte limits and trust boundary

At 29 restored heads the existing carrier has 610 bytes after the
39 inline point messages. The split digest and four evaluations use
112. The shifted quotients add 48 bytes to those 112. That leaves
450 bytes inline, 398 with the 212-byte packet, or 346 if the point
messages are separately framed too. The four-block alternative uses
48 bytes inline for the split alone. The requested 498-byte limit
on authentication still applies. None of these sizes includes a
completed opening.

The fixed-input counting arguments assume uniform independent draws
with rejection counted as failure. They give no quantum Fiat–Shamir,
hiding, extraction or recursive composition theorem. The prior
fixed-point pad calculation does not prove joint privacy for correlated
messages or multiple payments. No release or mobile performance claim
follows from the circuit measurements.

TODO: supply a reviewed hiding authenticator for the original input
and both derived reads at their binding times. Include its verification
in both recursive slots, recompile until the relation is stable and
recheck signed sizes, privacy, offline settlement and physical hardware.
