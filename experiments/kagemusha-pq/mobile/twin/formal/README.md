# One quadratic algebra read for two tensor evaluations

Run `./replay.sh` with Lean 4.30.0 on PATH. The default inputs are
[`../../gap/formal`](../../gap/formal) and
[`../../quotient/tensor`](../../quotient/tensor). For isolated replay,
pass those two source directories as the first and second arguments.
The script builds from source using the bundled standard library,
checks warnings as errors, runs `leanchecker` on every module and prints
the axioms of the main theorems.

## What is preserved

Fix distinct evaluation points u and v in the original field E. Use
pairs (a,b) to represent a + bT modulo (T − u)(T − v). These are two
field coordinates. A single result in the quotient algebra carries the
two separate evaluations, with no random aggregation.

[QuadraticPair](QuadraticPair.lean) proves the multiplication law

```text
(a,b) · (c,d) = (ac − uvbd, ad + bc + (u+v)bd).
```

Evaluating a representative at either root respects this product.
`both_interpolate` and `interpolate_both` prove the two inverse
directions between remainder coordinates and evaluation coordinates.
`equal_iff` proves that equality of pairs is equivalent to equality at
both points. The algebra can have zero divisors. The proof uses field
inversion only for the nonzero field difference v − u in interpolation.

## Coefficient arrays and tensors

The input array starts with the constant term. Horner's rule processes
it from the highest index downwards. A step with coefficient c and state
(a,b) gives (c − uvb, a + (u+v)b). [HornerCoefficients](HornerCoefficients.lean)
constructs a quotient padded with high zeros. `division` checks every
coefficient of the identity

```text
P(T) = a + bT + (T − u)(T − v) Q(T).
```

`quotient_bound` proves that a length-n input needs at most n − 2
quotient coefficients, with truncated subtraction. `array_iff` checks
that the remainder agrees with an arbitrary target pair exactly when
both array evaluations agree with its two images.

[LinearRead](LinearRead.lean) preserves the four contiguous source
blocks F, C, A′, B′. For W = 2²¹ and H the shifted public product, the
read is the remainder of

```text
H(T) (F(T) + T^(W+1) C(T)) − A′(T) − T^(W+1) B′(T).
```

`linear` proves E-linearity in the input table for fixed points and
multiplier. `both_reads` identifies the two projections with the
original tensor reads at arbitrary block size 2ᵏ. `four_blocks`
specializes to the original padded source, public product, three
bounded blocks and target yT^W. It equates one remainder check to the
conjunction of the two original four-block checks.

## Scope

The formalization keeps the same table and claims for both points.
Distinctness is the only new algebraic condition used for recovering
the two coordinates, and the original protocol already requires it.
All existing sampling and admission restrictions remain in force.
This representation does not reduce the number of field coordinates.
The proofs establish arithmetic equivalence. Authentication, hiding,
recursive verification and correspondence with the Rust implementation
remain separate obligations.
