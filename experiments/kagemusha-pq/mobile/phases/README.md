# Three masked phase evaluations

This model splits a 23-coordinate evaluation into its original wire,
product and quotient contributions. It proves a conditional distribution
identity for the algebraic messages. A verifier still needs an opening
against the three commitments.

## Coordinates

Keep the original 15 row coordinates, seven column coordinates r and
opposite-face selector τ. Let P pick one phase. Zero all other columns
on both faces **before** interpolating. If χ is the global equality
vector, the resulting projected row coefficients are

    C[P,i] = Σ_{j in P} χᵣ(j) ((1−τ) A[j,i] + τ M[j,i]).

A is the data face with the 49 public or unused slots zeroed. M is the
base-field mask face. Keep those 49 masks in the quotient phase. The
lane-zero blinds and two extra random groups lie outside these faces.
[Ownership](Ownership.lean) checks the phase address lists and six
concrete pivot addresses by kernel reduction.

| Phase | Columns on the mask face, before adding 128 | Occupied slots on both faces | Pair | Index after dropping bit 0 |
| --- | --- | ---: | --- | ---: |
| Wires | 47–99 | 106 | 48, 49 | 24 |
| Products | 100–109 | 20 | 100, 101 | 50 |
| Quotient | 0–46 and 110–127 | 81 | 110, 111 | 55 |

[The sum_pieces theorem](Joint.lean) shows that the three values add to the
original multilinear evaluation for **any** row point. If the total
is known, two extra extension words would suffice to specify all three
values. That would cost 32 bytes and leave 1,848 of 1,880 bytes for
authentication. A private check of the three values costs no wire bytes.

## Conditional privacy

Fix a common prefix, weights W and V, points z and b, and a common
scalar W·A(z) + V·A(b) for two data tables. There is no requirement
of separate pre-mask equality in each phase. Assume z, b have disjoint
conjugate pairs of size two and their conjugates have distinct fourth
powers. The [line reduction](../line/README.md) supplies the field
identities. Require the following for retained messages.

* τ is nonzero and the first challenge r₀ differs from its conjugate.
* The three global equality weights χ_{r[1..7]} at 24, 50 and 55 are
  nonzero. No weight is renormalized within a phase.
* The product of the 15 normalization factors at ρ is nonzero. Any
  additional protocol guards still apply.

The proof first interpolates a base-field cubic correction in each
mask column to preserve the blended evaluations at both endpoints.
For each phase separately, the remaining projected discrepancy vanishes
at z and b. Add (X−z)(X−b)(a+cX⁴) to give the
discrepancy two more zeros at the conjugate points.
This leaves the entire degree-15 line unchanged.

[The localize theorem](Pivot.lean) divides the corrected discrepancy by its
phase's higher-bit equality weight. Splitting each coefficient in the
basis (1−r₀, r₀) gives two base-field polynomials, each zero at z and b.
Place these polynomials in the indicated **mask** slots. [The repair theorem](Slice.lean)
proves equality of every phase line coefficient. The three disjoint
corrections join into a single mask translation in [the allPhase theorem](Joint.lean).
This preserves the original mask scalar, seven pairs, global line,
all three phase lines and all normalized phase evaluations.

[The events theorem](PhaseTape.lean) allows τ to depend on the mask
scalar, each column challenge to depend on earlier messages, and ρ
to depend on the complete original packet. Given one retained packet,
the translation is a permutation of all base-field mask tables. Equal
natural counts follow for every deterministic observation with one
common abort value. This covers the joint view of those messages over
a uniform list containing every base-field mask table once.

[CombinedTape](CombinedTape.lean) extends this equality to the two
additional projection rounds. At each earlier mask table, the pad permutation
makes the complete projection tape uniform. The raw pairs may depend on the
private table and earlier messages. They must be independent of the
fresh pads. The proof includes one common abort value. The ordered
composition lemma allows a second view to depend on the first if the
same distribution identity holds at every earlier public view. It
does not establish that premise for real parent proofs.

The theorem assumes this uniform distribution **after fixing the
prefix**. Real commitments depend on the masks. It does not cover
conditioning on real roots, seeded sampling, externally visible
failure prefixes, additional coset values, openings, mask reuse,
recursive soundness or quantum security. It makes no assertion that
a committed table is authentic or that the verifier can obtain these
evaluations at the required size. The correspondence to Rust is manual.

## Replay

With Lean 4.30.0 and leanchecker available, run from this directory.

~~~sh
bash replay.sh ../line
~~~

For a previously replayed line dependency tree, supply its directory
containing Reference.olean and NormalizedLine.olean using
`bash replay.sh --oleans DIR`. The script writes only to a fresh
temporary directory and checks each new module independently.
