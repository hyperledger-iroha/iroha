# Checking the independent wire mask model

This host diagnostic uses genuine public records from the [rotated FRI
wallet](../fold/README.md). It checks how much independent randomness
can reach a specified set of linear observations at fixed challenges.
It makes no changes to the proving relation, pin, wire format, query
count or verification requirements. The measured payments remain too
large. A successful check gives no wallet-level zero-knowledge guarantee.

## What the verifier checks

Stage a new private directory outside all checkouts. Supply the same
independently approved setup, public column cache, digest and SHA-384
pins used by the rotated wallet. The directory named by `public` holds
the ten public records of a two-leg export.

```sh
python3.12 -B mobile.py --mask-study "$stage"
cd "$stage/wallet"
export RUST_MIN_STACK=16777216 RAYON_NUM_THREADS=6
cargo test --release --locked --offline --lib recursive::coverage
cargo build --release --locked --offline
target/release/kagemusha-pq-recursive verify "$pin" "$public" "$setup" "$sha" "$columns" "$cache"
```

The staged CLI accepts only this verification command. It rebuilds the
active circuit with the constant inactive key, checks its public columns
and compares its common data and verifier key with the installed setup.
The [builder check](backend.patch) runs immediately before blinding.
The first full-width random row is 25,596, indexed from zero. All 53
wires have separate field draws in the next 2,356 rows. A further
2 × 2,358 rows supply copy-constrained values to the routed wires.
The calculation uses only the full-width rows.

[The diagnostic](coverage.rs) runs after expansion, cyclic verification
and statement parsing for each of the two exits, two payments and two
credits. Check the process exit status, both verified legs and the
settlement result. An individual matrix result never authorizes a
transfer. The diagnostic does not open private ancestor proofs again.

The verifier derives the challenges from the verified proof. It expands
both batches of projected expressions, including their two terminal
forms, to 128 weights. The 127 local expressions use increasing powers
starting at α³ and the three shifted expressions start at 1. The check
compares the resulting two divided differences with the authenticated
first FRI value at **every** query. The rotated slots use the same two
product columns evaluated at the query, with claims at gz.

## Fixed linear experiment

Work over the Goldilocks field F and its quadratic extension E. Fix z
outside F, all weights, fold challenges and indices externally. Assume
the 53 wire masks are uniform and independent. Fix every other polynomial
and treat every contribution independent of the selected masks as an
additive offset. These are hypotheses of this experiment. In a real
proof the masks can affect other oracles and challenges.

A unit change on a blind row h = gⁱ adds the subgroup Lagrange polynomial
Lₕ to the wire. With N = 32,768, define

```text
T(n,a,X) = Σ_{k=0}^{n−1} a^(n−1−k) X^k
Lₕ(X) = (h/N) T(N,h,X)
(Lₕ(X) − Lₕ(z))/(X − z) = h (T(N,z,X) − T(N,h,X)) / (N (z − h)).
```

Folding consecutive blocks of 16 coefficients by powers of β maps T to
T(16,a,β) T(n/16,a¹⁶,X). The finite sum includes the diagonal where the
usual geometric quotient would divide by zero. [The Lean
proofs](../proof/README.md) cover these identities and interpolation.
The Rust tests separately generate inverse DFT coefficients, divide
synthetically and check coefficient folding against backend interpolation.

Let sⱼ be the number of distinct query indices after shifting right 4j
bits. For each of the 53 wires the initial observation contains one
extension value at z and s₀ base values at the distinct query nodes. It
takes w = 2 + s₀ base coordinates. To describe the remaining observations
without counting any inferred value twice, use the following rows.

| Observation | Rows over E for a combined wire |
| --- | ---: |
| z, its conjugate and the initial query nodes | 2 + s₀ |
| Remaining positions of occupied first cosets | 16s₁ − s₀ |
| Remaining positions of occupied second cosets | 16s₂ − s₁ |
| Additional nodes to interpolate the entire degree-below-128 tail | 128 − s₂ |

The last row completes the s₂ points derived from the second cosets.
This determines every third coset and the final eight coefficients.
The total is r = 130 + 15(s₁ + s₂) ≤ 790. The matrix entries use the
closed expressions above. Exact elimination checks the first w blind
columns of the first w rows and the first r columns of all r rows.
The only parallel operations affect independent rows. A singular chosen
minor leaves the calculation uncertified.

### Why these two minors suffice

For the first 51 wires, impose the desired z value, its conjugate and
the base values. Conjugating the solution and swapping the first two
equations preserves the system. Uniqueness implies the solution lies
in F. Subtract these wires' fold contributions from the target.

Let a,b be the effective weights of wires 51 and 52. Neither wire
appears in the shifted batch. The checked 2 × 2 determinant over F
makes a,b a basis of E. Write M = aA + bB for their combination.
Each blind coefficient of M can now be any element of E. At a base
query point M uniquely specifies both base values. To impose A(z) = U
and B(z) = V, set the two extension rows to aU + bV and
a·conj(U) + b·conj(V). Conjugating the second equation gives the
second coefficient pair conj(a),conj(b). Its determinant with the first
pair is nonzero by the basis check. Thus solving the joint minor
specifies both original z values and all remaining fold coordinates.

The joint observation has **51w + 2r** independent base coordinates
under the model. A surjective additive map of uniform inputs is uniform
over its image, and a fixed translation leaves that law unchanged.

## Consequence for lossless encoding

When at least eight third cosets are available, the expanded view itself
determines the entire tail by interpolation. With 22 distinct queries
and s₁ = s₂ = 22 the model gives 2,804 base coordinates. Representing
every such view losslessly requires a worst-case capacity of at least
22,432 bytes even with fixed public inputs and challenges. For k = 2,804
and p = 2⁶⁴ − 2³² + 1, the number (256^(8k) − 1)/255 of byte strings
shorter than 8k is less than p^k. The wire observations alone give
1,272 coordinates and 10,176 bytes by the same calculation.

This counting result concerns a codec for **all independently masked
linear observations**. It gives no lower bound on a different proof
system, or on the support of full Fiat–Shamir proofs. The separate
[encoding bound](../fold/README.md) applies to the actual wire format.

## Remaining conditions

The maps here omit the dependence of the product and quotient oracles
on the witness and blinds. Roots, openings of other oracles, salt
sharing, commitments, grinding, signatures and private parent proofs
are outside the model. Observing a transcript and verifying its minor
does not justify conditioning the mask sampler on that transcript.
A wallet proof still needs a joint simulation or equivalent argument
for the full adaptive view, recursive knowledge soundness and
post-quantum security under explicit assumptions.
