# One direct functional opening on the first Send

This is a separate measurement of an alternative evaluation argument.
The [padded wallet](../padded/README.md) still produces the signed payment,
credit, subsequent transfers and redemptions. The [additional argument](terminal.rs)
binds the same ten functionals to the same four commitments and uses a
separate transcript. It is outside the payment signature. Its verifier
obtains the roots, evaluation points, ten target values and weights from
the checked control. Only the padded wallet verifies recursive parents.

**Reject this layout on size.** The extra opening measures 123,869
bytes. It replaces the 165 raw evaluation claims inside this argument
with 15 masked messages and seven remainder coefficients. The signed
control still carries all original claims. The extra argument neither
proves the PLONK identities alone nor establishes that those claims
could be removed from the complete monetary proof.

## Algebra

For each source group write A(X) = Σᵢ XⁱPᵢ(X⁴) with i from 0 through 3.
Let Y denote the 128 local and shifted payload values. Pad by the same
36 local mask values M as in the cyclic reduction. Absorb the ordered
roots, z, gz, ten ordered block descriptions, weights and values before
drawing ten fresh aggregation coefficients. Replay the padded sumcheck
on that transcript. Let t be its first challenge, β the 128 multilinear
basis values for the seven remaining coordinates, and v the terminal.

Assign weight (1−t)βᵢ to payload slot i and t·β[(45j + 17) mod 128] to
mask j, using zero for missing lanes and the unused shifted mask. For
each group reverse its four weights in B(X) = b₃ + Xb₂ + X²b₁ + X³b₀.
The coefficient of degree three in AB modulo X⁴−z equals the weighted
sum of the four lane evaluations. Products of two cubics have degree at
most six, so the terms that wrap cannot contribute at degree three.

Build S₀ = Σⱼ Aⱼ Bⱼ for the 42 groups. Use S₁ = A₃₀ B₄₂ for the two
shifted claims. The latter reuses the product commitment. Divide S₀ by
X⁴−z and S₁ by X⁴−gz, giving quotients Q₀,Q₁ and cubic remainders R₀,R₁.
The required identity is

    R₀[3] + R₁[3] = v.

Send the four coefficients of R₀ and the first three of R₁. Derive
R₁[3] locally. Absorb both remainders before sampling the 42 nonzero
weights γ and an extension challenge λ outside the base field. The two
full mask groups have linearly independent γ weights over the base field.
Use the unchanged FRI geometry on

    Σⱼ γⱼ Aⱼ + Q₀ + λ Q₁.

For D = 131,072 the inputs have degree below D, each product has degree
at most D+2, and each quotient has degree at most D−2. The verifier
recomputes both rational evaluations at each of 22 authenticated
positions. [Lean](proof/README.md) checks the remainder identities,
including the unreduced polynomial lanes. It does not prove soundness,
hiding, or equivalence between accepting this opening and accepting the
monetary proof.

## Exact size

| Element | Bytes |
|---|---:|
| First mask message and seven coefficient pairs | 240 |
| Seven remainder coefficients | 112 |
| Four source rows per query including salts | 9,504 |
| Four source paths per query | 64,768 |
| FRI evaluations | 16,896 |
| FRI paths | 31,680 |
| FRI roots, final polynomial and nonce | 616 |
| Norito wrapper | 53 |
| **Auxiliary opening** | **123,869** |

The 15,477-word payload has no space for individually transmitted
evaluations. The public statement comes from a separate control. Even
without authentication paths the extra record would occupy 27,421 bytes.
One arity-16 FRI layer alone consumes 22 × 16 × 16 = 5,632 bytes in this
encoding. These are bounds on this design only.

## Run

Use the [cycle commands](../cycle/README.md#reproduce) with
`--functional-study`. Use one new process per run and verification.
The host harness retains the first outbound statement and measurement
in process-local one-shot cells. It selects slot 0 at sequence 2 in this
fixture. Only disposable experiments may expose two sets of openings on
the same commitments. No adaptive privacy argument covers these correlated
queries.

The `run` command also writes `functional.bin`. The `verify` command reads
the original 13 records and the additional frame. Look for
`functional_verified=true` after successful settlement. Run
`cargo test --offline --locked --release --lib recursive::packed::terminal`
from the staged wallet for the full-degree and layout checks. The proving
driver also checks seven canonically reframed mutations and one truncation.
Run `bash mobile/functional/proof/recheck.sh` from the experiment directory
with Lean 4.30.0.
