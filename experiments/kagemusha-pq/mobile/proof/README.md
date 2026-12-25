# Algebra and ancestry of the two-parent experiment

Run `bash mobile/proof/check.sh` from the experiment with Lean 4.30.0,
Std and `leanchecker` on PATH. The script compiles all modules in a
fresh temporary directory, replays their declarations in the kernel
and checks the [axiom reports](Axioms.lean). It allows only the usual
Lean axioms `propext`, `Classical.choice` and `Quot.sound`.

## What a joint opening checks

[Terminal](../Terminal.lean) defines the weighted projection and fold.
[Basis](Basis.lean), [Selector](Selector.lean) and [Identity](Identity.lean)
expand the 22-axis residual as a formal polynomial in z and seven selector
coordinates r. A cell at row k and column j occupies k + 32,768j. For a
joint table P and a reference table Q, the residual is

```text
Δ(z,r) = Σⱼ eq(r,j) Σₖ (Pⱼₖ − Qⱼₖ) zᵏ.
```

[Wallet](Wallet.lean) places the four oracle groups in 47 + 53 + 10 + 16
slots. For the two final slots, coefficient k of product column 100 or
101 is multiplied by gᵏ, giving evaluations at gz. With zᴺ ≠ 1 and
the assumed authenticated openings, `Joint.wallet_check` identifies
the scaled difference between the joint answer and the ten-target
reduction with Δ(z,r). This checks one evaluation.

[Injectivity](Injectivity.lean) and `Joint.wallet_cells` show that
equality of all formal coefficients is equivalent to agreement on
the entire 4,194,304-cell table. One passing evaluation cannot establish
this equality by itself. The [joint profile](../joint/README.md)
checks the WHIR proof natively. The [rotated profile](../fold/README.md)
discharges the terminal against the original FRI commitments in both
parents. These have different verifier obligations.

## What a mask calculation checks

* [Series](Series.lean), [Radix](Radix.lean), [Interpolation](Interpolation.lean)
  and [Closed](Closed.lean) prove the divided difference, coefficient
  folding at widths 32,768 → 2,048 → 128 and interpolation uniqueness
  on the prescribed distinct nodes. The [Rust calculation](../mask/coverage.rs)
  checks the two matrix minors on actual parameters.
* [Uniform](Uniform.lean) counts preimages of a surjective additive map
  applied to uniform finite masks, including independent extra draws.
  [Quadratic](Quadratic.lean) proves the basis changes and reconstruction
  at two conjugate points.
* [Adaptive](Adaptive.lean) uses a public decision tree. A single mask
  is sampled before the first response. A proposed answer list determines
  the visited rows and stopping decision. [Paths](Paths.lean) proves
  that the transcript event equals a simultaneous affine system on
  that original mask. Joint surjectivity for one path gives equal
  probability for that path across private inputs. `Strategy.selected`
  covers specified paths and `Strategy.complete` requires coverage of
  all possible paths. [Example](Example.lean) checks a two-response system
  whose second slope depends on the first response.

These results do not assume that a mask stays uniform after a transcript
is fixed. Applying the adaptive theorem requires proving the event
equivalence and coverage hypotheses. The [wire experiment](../mask/README.md)
only checks a fixed linear map. The full proof includes additional
observations and nonlinear dependencies.

## Why the active ancestry is finite

[Ancestry](Ancestry.lean) models the [history union](../../src/history.rs)
and the active-parent selectors in the [relation](../../src/relation.rs).
The rank is the count of occupied cells across four wallets with eight
cells each. Every active parent contributes all its occupied heads
unchanged. The current index is empty in both parents and receives
a nonempty head. The same strict increase therefore holds for either
parent, including when the parents share a prefix. Inactive verifier
inputs are outside the ancestry.

`Ancestry.path_bound` preserves the key, grant and all inherited heads.
`edge_limit` bounds any path ending at a valid step by 31 active edges.
`no_cycle` rules out a positive-length cycle and `leaf` identifies
Bootstrap. `finite_ancestry` turns one-step extraction into a finite
derivation by induction on rank. The extraction premise must give
the full monetary and authorization relation and checked active
parents. This is a statement about the existing bounded policy.

These modules model field arithmetic, public data and predicates.
They leave Rust conformance, commitment binding and hiding, extraction,
quantum soundness, sampling and end-to-end privacy to separate arguments.
