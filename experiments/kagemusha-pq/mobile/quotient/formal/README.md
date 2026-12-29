# Shifted two-point division

Run `./replay.sh` with Lean 4.30.0 and its bundled standard library.
The script reads `Gap.lean` and `Roots.lean` from
[`../../gap/formal`](../../gap/formal). In a standalone staging area,
pass the path to the gap formal directory as the only argument. The
script checks every module with warnings as errors, runs `leanchecker`
and reports the axioms of the main results.

## All three claims use the same quotient width

Let u and v be distinct nonzero field elements. For a polynomial H,
let I be the affine polynomial interpolating the claimed values a and b
at u and v. Set Z = (T − u)(T − v). Write D for a strict degree cap,
with D ≥ 2. For any nonnegative h and L satisfying h + D = L + 2,
[`Claim.shifted_iff`](Shifted.lean) proves

```text
degree H < D, H(u) = a and H(v) = b
    iff
there exists Qbar of degree < L with T^h (H − I) = Z Qbar.
```

The equality is coefficientwise, even when a list repeats exponents.
[Degree](Degree.lean) constructs a canonical representative and relates
formal degree to shifts. [Division](Division.lean) proves that a monic
linear factor raises a strict degree bound by exactly one, in both
directions. Applying division twice removes the two roots. Nonzero u
and v let the verifier cancel their powers when reasoning backwards.

| Input H | D | h | L | Compact quotient length |
|---|---:|---:|---:|---:|
| F | 1,048,584 | 1,048,570 | 2,097,152 | 1,048,582 |
| A or B | 1,048,579 | 1,048,575 | 2,097,152 | 1,048,577 |

[Divider](Divider.lean) also proves the equivalence with Qbar represented
as T^h Q for a quotient Q of degree below D − 2. The descending update is

```text
Q[k] = H[k+2] + (u+v) Q[k+1] − uv Q[k+2].
```

The two low coefficients give the remainder. `finite_recurrence` extends
the D − 2 iterations to every index using the source and quotient widths.
`remainder_matches` proves the shifted identity if this recurrence holds
and the remainder takes the claimed values. This direction describes
the prover's compact representation. The reverse direction in
`Claim.shifted_iff` only assumes the width of Qbar.

## Counting post-commitment tests

Write R for T^h(H − I) − Z Qbar for each of F, A and B. At a fresh
triple (α, β, t) the test is

```text
R_F(t) + α R_A(t) + β R_B(t) = 0.
```

[`Family.read_iff`](Tests.lean) equates this test with the sum of
six weighted reads and the public interpolant target. [Batch](Batch.lean)
and [Tests](Tests.lean) count accepted draws from any list of N distinct
field elements. The argument takes the following hypotheses.

1. The six polynomials and the claims are fixed before drawing the triples.
   All six have degree below L. The three quotient vectors have width L.
2. At least one claim has a wrong value or violates its smaller degree cap.
3. Every accepted triple passes the read equation for that same family.

At least one residual has a nonzero coefficient. Its degree is at most
d = 3,145,726, from max(L + h − 1, L + 1) over the three shifts. At most
d choices of t can be roots. For each remaining t at most N pairs (α, β)
pass, by solving the linear equation in a variable with nonzero
coefficient or observing that the equation is a nonzero constant.
`Family.count_one` gives the upper bound (d + 1) N² on accepted triples.
`Family.count_two` gives its square on ordered pairs of accepted triples,
excluding repeated t. Additional per-triple rejections can be included
in the acceptance predicate.

For two independent uniform triples with abort on rejection, the sample
space has size N⁶, giving an upper bound ((d + 1)/N)² on this conditional
algebraic event. The result does not cover retries or biased draws.

## What remains assumed

The model assumes fixed, authenticated polynomials, a common width and
verified reads. It supplies no commitment or opening protocol and makes
no claim about hiding additional evaluations. It does not model a hash,
Fiat–Shamir sampling, Rust execution, recursive circuit wiring or a payment
verifier. The count is conditional on these algebraic inputs. Combining
it with earlier stages requires their own assumptions and error bounds.
