# Arithmetic of the two-point reduction

Run `./replay.sh` with Lean 4.30.0 on `PATH`. It uses only the bundled
standard library, builds in a fresh temporary directory, runs `leanchecker` on
every module and reports the axioms of the main results. The theorems are
generic in the field and dimension. The files contain no evaluation data.

## What gets checked

* `Gap.lean` represents a polynomial as a list of monomials. Repeated
  exponents add and every stored exponent must respect the declared bound.
  Input words can be lifted into the evaluation field before applying the
  identities. For $n$ words, set $m=n+3$. Write
  $F=P+T^4 X+T^{m+1}Q$ and $G=\sum_i w_i T^{n-1-i}$.
  `separate` shows that the product consists of $PG$, $T^4 XG$ and
  $T^{m+1}QG$. Both pad products have degree below $m$ before shifting.
  `extracted` proves that the coefficient at $m$ is $\sum_i x_i w_i$.
  `correct` gives the two parts of degree below $m$ and the evaluation
  identity $FG=A+T^m y+T^{m+1}B$. The low part contains only the first
  pad product and the high part contains only the second pad product.
* `Weights.lean` uses $n=2^k$ and coordinate zero for the low bit.
  `sparse_eq` proves that the reversed weight polynomial evaluates as
  $\prod_{j<k}(r_j+(1-r_j)T^{2^j})$. `extract_mle` identifies the
  coefficient with the multilinear evaluation defined by recursive
  interpolation between the two halves. Taking $k=20$ gives
  $n=1,048,576$ and $m=1,048,579$.
* `bad_claim` in `Gap.lean` proves that a wrong value of $y$ leaves a
  nonzero coefficient at $m$ in the residual, with degree at most
  $d=2m$, given the stated degree bounds. `Roots.lean` proves the
  root count by explicit division by a linear factor. `wrong_two_tests`
  counts at most $d(d-1)$ accepted ordered pairs of distinct points.
  The second list may depend on the first point. Each list has no repeated
  elements, and the same polynomials and claim must be used for every pair.
* `Cubic.lean` assumes a quadratic basis with unique coordinates and
  $\omega^2=D$. For two nonbase points in distinct conjugacy classes,
  `Test.read_invert` and `Test.invert_read` show that evaluating a
  four-word cubic at the two points is a bijection. The inverse first
  interpolates a line through the first point and its conjugate, then
  adds another line multiplied by the first point’s monic quadratic.
* `View.lean` connects this calculation to the four transmitted extension
  words, grouped by point. `as_sent` derives the formula for each pair
  $(f,a)=(F(z),A(z))$. If $G(z)\ne 0$, first solve for $P(z)$ from the
  low part. Subtract the known data and first pad from $f$, then divide
  by $z^{m+1}$ to get $Q(z)$. `Test.unique_pads` proves that for fixed
  inputs and allowed points every view corresponds to exactly one pair of
  cubic pads. `recover_high` proves that $B(z)$ is determined by
  $(fg-a-z^m y)/z^{m+1}$ whenever the claimed evaluation identity holds.

## Scope

For fixed polynomials, a wrong claim and two independent uniform draws from
the full finite evaluation field, rejecting disallowed points gives the
counting bound $d(d-1)/|E|^2$ on acceptance. This uses the number of
ordered pairs before rejection. For another sampling rule divide the
count only by the appropriate sample size under a uniform law, or weight
each pair by its probability. The Lean result is the numerator bound.

For fixed admissible points independent of fresh uniform pad words, the
bijection gives uniformity of the four evaluation words for any fixed data
and weights. It does not establish joint hiding with pad-dependent seals
or challenges, correlations between records, or privacy under pad reuse.

The arithmetic assumes that the same source, split polynomials and degree
bounds are authenticated before the tests and that their evaluations are
verified. These files do not provide this authentication. They do not model
a hash, sampling implementation, Fiat–Shamir transformation, recursive
verifier, or any Rust program. The packet remains a reduction requiring an
opening proof.

## Combining the counts

[PrefixCount](PrefixCount.lean) takes a list of N earlier transcripts,
a list of Q distinct draws and two further draws from that same list.
For a prefix already marked bad it charges all Q² possibilities.
Otherwise the claim must be wrong, the polynomial degrees bounded
and each accepted pair distinct and consistent with the fixed product.
If Q times the number of bad prefixes is at most DN, the total
accepted count is at most N·(DQ + d(d−1)) with d = 2(n+3).

At n = 2²⁰ and Q = (2⁶⁴ − 2³² + 1)² the last term d(d−1) is below Q.
With independent uniform sampling before any rejection, D = 217 from
the conditional point calculation would therefore give a bound of
218/Q. Using a direct weighted read instead would require its own
prefix hypothesis, for example D = 177 for 178/Q. Neither value of
D is proved here. The assumptions include authentication of the same
polynomials for both checks. No retry policy or quantum random
oracle is modeled.

## Sharing factors in the paired circuit

[Scale](Scale.lean) proves that removing common factors from the
quotient of two products of nonzero field elements preserves their
ratio. It proves the high-only and binary recurrences for a node with
a deferred scale. The identification of Rust mask bits with the graph
axes and the generated wiring still relies on implementation checks.
