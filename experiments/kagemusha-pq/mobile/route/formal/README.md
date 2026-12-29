# Six-axis routing with two sequential batches

Run `./replay.sh` with Lean 4.30.0 on PATH. It reads `Gap.lean`,
`Roots.lean` and `Weights.lean` from [the gap model](../../gap/formal).
For staging, pass an explicit path to that directory. The script builds
with warnings as errors, runs `leanchecker` on every module and reports
the axioms of the main results.

## Claim and one round

An axis of size K carries one vector wⱼ for each term j. The model
enumerates all valid digit tuples. A tensor D can be sparse, with zero
on unused addresses. The same D is used by every term. The incoming
claim is

```text
Σⱼ cⱼ Σₓ D(x) ∏ₛ wⱼₛ[xₛ].
```

[Groups](Groups.lean) covers two fresh projections, each of which can
expand into many separately labeled products, and four existing D reads, two per slot.
For an existing read at u, the weight on axis s at digit i is uₛ^i.
[Routing](Routing.lean) proves that the resulting linear form is exactly
the original monomial evaluation. The labels can distinguish projections
with different local coefficients. Sharing D requires the same address
layout and source definition.

[Diagonal](Diagonal.lean) and [JointRound](JointRound.lean) form one
polynomial by summing the following product over suffixes y and terms j.

```text
cⱼ (∏ₛ>₀ wⱼₛ[yₛ]) (Σᵢ D(i,y) T^i) (Σᵢ wⱼ₀[i] T^(K−1−i)).
```

The model represents polynomials as finite lists and adds repeated
exponents when extracting coefficients. For K positive, the coefficient
at K − 1 equals the incoming claim and the degree is at most 2K − 2.
At the current challenge t the next claim uses the updates

```text
D′(y) = Σᵢ D(i,y) t^i
c′ⱼ   = cⱼ Σᵢ wⱼ₀[i] t^(K−1−i).
```

[Reconstruct](Reconstruct.lean) shows that the middle coefficient can
be supplied by the incoming claim. Each side then needs at most K − 1
coefficient slots. [Groups](Groups.lean) checks that axis sizes 128,
128, 128, 256, 64, 64 give 1,524 remaining slots per batch or 24,384
bytes at 16 bytes per slot. The count describes dense coefficients
before framing. It is independent of which messages stay private.

## Terminal value

Each successive round uses its own coordinate of u. The algebraic
identities hold for every vector, including vectors with zero entries.
After h rounds, the remaining tensor entry is

```text
D(u) = Σₓ D(x) ∏ₛ uₛ^(xₛ).
```

The final claim equals D(u) times the sum of the final coefficients.
Each final coefficient is its initial value times the product of the
reversed weight evaluations. `complete` proves acceptance of the honest
sequence with this terminal value. `honest_end` and `recover` state the
nonzero-multiplier condition required to isolate D(u) by division. The
multiplicative check itself does not divide.

## Scope of the count

[Adaptive](Adaptive.lean) considers a fixed incorrect incoming combined
claim. A deterministic sender may choose the next polynomial as a function
of the entire history before the current draw. Each branch enumerates the
same N distinct field elements. The terminal test uses the true folded
tensor entry. Invalid degrees, zero axis sizes and incorrect middle
coefficients are rejected. The number A of accepted sequences satisfies

```text
A · N ≤ N^h Σₛ 2(Kₛ − 1).
```

For the six sizes above, independent uniform coordinates from a
nonempty domain give the conditional bound 1,524/N after combination.

## One batch

[Mix](Mix.lean) enumerates two independent sets of 54 coefficients by
concatenating them into 108 coordinates. The list of possible field
elements has N distinct entries. In each slot the first 52 positions
represent fresh projections. When the slot has no fresh capture, their
discrepancies are set to zero. Positions 52 and 53 represent the two
inherited reads and remain eligible. Slot flags and discrepancies must
be fixed before the draws. At least one eligible discrepancy must be
nonzero.

Fixing all other coefficients leaves at most one value for a coefficient
at a nonzero discrepancy to cancel the mix. `difference` identifies the
mixed discrepancy with the difference of corresponding linear
combinations. `two_slots` bounds the number C of canceling choices by
C · N ≤ N¹⁰⁸, including the ignored draws of inactive slots.

[Composition](Composition.lean) allows the labels, weights, coefficients
and message strategy to depend on the full mix. For every assignment
the incoming claim minus the true linear form must equal the same fixed
discrepancy vector dotted with that assignment. The count charges all
six-round continuations when the mix cancels and uses the adaptive
bound otherwise. For A accepted sequences out of N¹¹⁴,

```text
A · N ≤ 1,525 · N¹¹⁴.
```

## Two sequential batches

[Sequential](Sequential.lean) records the mixing coefficients and
the history of each accepted path, with round coordinates newest
first. The second strategy can depend on that complete first history.
Each accepted first path gets its own full set of fresh second draws.
The same tensor D and the same fixed discrepancy vector must explain
both batches. The two terminal tests use the true folded entries.

For B pairs of accepted sequences out of N²²⁸, `two_slots_squared` gives

```text
B · N² ≤ 1,525² · N²²⁸.
```

With independent uniform interactive draws this gives 1,525/N for one
batch and (1,525/N)² for both. Immediate rejection of disallowed values
can only reduce the count with the same denominator. The proof does
not analyze retry policies or conditioned sampling. It assumes a fixed
tensor and correct terminal reads. It does not establish that a concrete
implementation produces the specified component discrepancies. Fiat–Shamir
sampling, sparse storage, address generation, masking, commitments,
recursive circuit wiring and Rust correspondence remain outside these
arithmetic results.

## Selector alignment and masks

[Selector](Selector.lean) shows that interpolating inside 256-row blocks
preserves a selector that is constant in each block. Multiplication by
that selector and summation preserve a strict degree bound of eight
on each gate line. The eighth coefficient therefore vanishes. This
assumes the individual gate degree bounds. It does not derive them from
Rust. The mask identity checks that both original pads receive the
weight of the first coefficient. For a fixed coefficient and a fixed
second pad, each masked value has a unique first pad. This algebra
alone does not prove hiding of the larger transcript.
