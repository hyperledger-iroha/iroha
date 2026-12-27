# One masked query for three Send commitments

The `--power-study` prover extends the [line study](../line/README.md).
It checks one private reduction for each active Send. It uses all three
original salted Poseidon2 trees and the joint claim for ten targets.
The diagnostic sends no rows, paths, masks or trace. **The recipient and
both recursive slots still verify FRI.** A successful reduction means
the prover checked its own data. There is no replacement proof format.

## What one query includes

[The patch](wallet.patch) branches from the state after the two
projection rounds. The final projection is a linear functional of base
words at the leaves. Its ordinary part is a common row factor multiplied
by each of the 36, 7 and 29 group weights. The mask part also uses the
first 112 words of the final blind column. Each quartet contributes
its mean to one of eight base coordinates. Salts enter the hashes with
zero coefficient in that readout. [LeafPads](LeafPads.lean),
[LeafQuery](LeafQuery.lean), [LeafKernel](LeafKernel.lean),
[LeafStream](LeafStream.lean) and [PhaseOrder](PhaseOrder.lean) derive
the weighted readout and its evaluation order.

[The tree pass](tree.rs) uses the original width-12 permutation, the
length tag and partial overwrite semantics. It adds four private
words (u, v, w, z) per seventh power. In the reader, the input x is
affine in leaf words and earlier z words. The reader takes each z from
the trace. The generator alone computes powers. In the private audit
it regenerates a page before the reader consumes it. For an honest page
the four words are x², x³, x⁴ and x⁷.

[The prover](power.rs) hashes fixed-size subtrees of the traversal in
deterministic order, including leaf words, salts and all four powers.
The SHA-384 digest of the ordered subdigests is sealed with a fresh
32-byte salt and all 68 private extension masks. The outer digest uses
eight 48-bit limbs. The branch reabsorbs its domain, the 12 root
coordinates, row point, degree challenges, both projection challenges,
72 weights, projected answer and digest before drawing t and 34
equality coordinates. A constant-size digest commits to data under a
hash assumption. It supplies no evaluation procedure.

For a substitution with Boolean-address equality weight e, form

    U = e (t² x + t u + v)
    V = 2t³ x − t v + w
    T = e (2t⁵ u + 2t⁴ v + t³ w + z).

[FourPowers](FourPowers.lean) gives the exact identity

    UV − T = e (2t⁵(x²−u) + 2t⁴(xu−v) + t³(xv−w)
                + t²(xw−uv) + t(uw−v²) + vw−z).

Over the odd-characteristic field the coefficients of degrees 5, 4,
3 and 0 suffice to impose all four powers, including x = 0. The weight
belongs on U and T before folding, so the round polynomial is quadratic.

Each row combines two adjacent substitutions as U₀V₀ + U₁V₁ − T₀ − T₁.
The low bit selects the lane. Six bits select a pair, four the address
within a tile, 19 the rest of a leaf or heap index and four the class.
Leaf classes 0–4, 5–6 and 7–11 cover 40, 11 and 33 words respectively.
Classes 12–14 cover the three binary trees at heap indices 1 through
2²³−1. The two all-ones U values are fresh pads in the unused class
15, where V and T vanish. [ProjectionAddress](ProjectionAddress.lean)
checks the low-to-high equality factorization.

## Masking and replay

In round i the prover adds aᵢ(X−½) + bᵢ(X²−½) with independent extension
masks. The earlier masks contribute their evaluated sum. The remaining
cube multiplies both contributions by 2^(32−i) for zero-based i. Send
the resulting constant and quadratic coefficients (c,d). Given prior
sum S, [replay](transcript.rs) evaluates c + r(S−2c−d) + r²d at the new
challenge r. After 33 rounds the prover supplies the two padded first
factors A and B. Draw 15 more mixing coordinates g only then.

Write R for the two first factors computed on the committed trace
followed by 12 recomputed root coordinates and the leaf readout. Write
P for (A,B), the original root coordinates and the projected answer.
Use m for the evaluated mask sum and T for the merged output. At the
terminal point the desired equation is

    m − T + A V₀ + B V₁ + ⟨g,R⟩ = S_final + ⟨g,P⟩.

With A and B fixed, the left side is affine in the committed data.
[JointQuery](JointQuery.lean) proves honest replay and counts matches
for any discrepancy fixed before g. The private audit recomputes the
digest, checks this equation and separately checks both U values, all
three roots and the leaf readout.

[PowerCount](PowerCount.lean), [PowerFold](PowerFold.lean) and
[PowerGame](PowerGame.lean) treat an interactive experiment with a fixed
table and exact authenticated access to it. Let Q be the extension
field order. Given a false substitution, the first 35 draws contribute
at most 39/Q, the adaptive quadratic rounds at most 66/Q and the final
mix at most 1/Q. The combined count is at most 106 Q⁸² among Q⁸³
unrestricted draws. A fixed root or leaf mismatch alone gives at most
Q⁸². Conditioning all 83 independent draws to avoid zero and one costs
at most 107/Q in total at Q = (2⁶⁴−2³²+1)². These statements concern
this reduction only. They assume the final linear comparison is exact.

[PowerTape](PowerTape.lean) proves a permutation of 68 independent
uniform masks at a common prefix, including the abort convention.
[ClassicalTable](ClassicalTable.lean), [SaltedPower](SaltedPower.lean)
and [PowerInput](PowerInput.lean) additionally model a single digest
and guarded tape in a finite classical random oracle. With a uniform
independent 32-byte salt, a frozen prior prefix, no other observations
of the private inputs and q adaptive classical table reads, the
difference of acceptance probabilities is at most 2q/2²⁵⁶. The
byte-domain lemma assumes an injective salt encoding. This result
does not cover the concrete hash, seeded sampler, timing, quantum
queries, the opening, multiple correlated tapes or recursion.
Correspondence between Lean and the Rust implementation is manual.

## Resources and remaining work

[PowerCost](PowerCost.lean) counts 125,829,117 permutations and
14,847,835,806 substitutions. The raw leaves and power words occupy
480,767,890,368 logical bytes before blinding. Six passes regenerate
the trace, with no persistent private file. The first binds the data.
[Sumcheck](sumcheck.rs) uses three passes with Gram matrices of sides
4, 8 and 32 to resolve the first 10 variables. Entry (i,j) sums
Uᵢ·Vⱼ − Tᵢ over suffixes. Interpolating both indices commutes with
folding because the right coefficients sum to one. [GramFold](GramFold.lean)
and [GramPacket](GramPacket.lean) check the recurrence and delayed pad
insertion. The fifth pass builds a 2²³ × 80-byte table (640 MiB) for the
remaining 23 variables. The sixth independently reads the final linear
form. The table size excludes tree layers, parallel scratch space and
the rest of the wallet.

| Width calculation | Bytes |
| --- | ---: |
| Available after the 1,864-byte control prefix, 240-byte line and 64-byte projection | 1,816 |
| SHA-384 digest | 48 |
| 33 pairs of quadratic-extension words | 1,056 |
| Two padded U claims | 32 |
| **Left for public authentication and any extra framing** | **680** |

The 1,136-byte subtotal minimizes 48 + 16(2d + l) over positive lane
counts l with one substitution per slot and l·2ᵈ sufficient slots.
This is a layout-specific count. At the full 1,816-byte allowance the
existing envelope would use 8,331 signed bytes with 28 live heads and
5,115 restored proof bytes at 29 heads including redemption. These are
projections. No payment carrying this proposed argument is emitted.

TODO: supply a hiding, independently verifiable opening for the affine
query on the same precommitted data, including masks. Establish binding,
knowledge soundness, quantum security and adaptive privacy for the
complete transcript. Verify that argument in both parent slots, measure
the new fixed point and qualify performance on physical hardware before
retiring FRI. Sending the sealed digest or the tape alone cannot do this.

## Replay

From the experiment directory run `python3.12 -B mobile.py --power-study DIR`
with a fresh absolute destination. In `DIR/wallet` use the pinned Rust
toolchain and `cargo test --release --locked --offline --lib power:: -- --test-threads=1`.
A full wallet run is substantially more expensive. Use only disposable
test identities. Run `bash mobile/power/replay.sh` with Lean 4.30.0 and
leanchecker to recompile the field models in a new temporary directory.
