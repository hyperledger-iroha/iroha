# Scope of the column equations

Run `bash replay.sh` with Lean 4.30.0 on PATH. The script uses only
Std, compiles from source in a temporary directory and invokes
`leanchecker`. Each module lists its axiom dependencies. The models
check mathematical implications. There is no Rust-to-Lean translation
or certification of the chosen parameters.

## What a response shows

[ColumnFold](ColumnFold.lean) proves both linear reconstruction equations.
[Radix](Radix.lean) derives the sixteen coefficients from the two bounded
words of λαᵢ. [Seven](Seven.lean) proves embedding and coefficient identities
for the independent private ring calculation.
[TwoCoins](TwoCoins.lean) fixes one admissible X with the specified image.
For two responses to distinct challenges with the same T and γ, it also
assumes the two derived masks mapping to each Tⱼ agree. Under these
hypotheses, subtracting the two scalar identities gives the claimed
evaluation. **Neither existence of an admissible X for arbitrary U nor
agreement of those masks has been proved.** This is not an extractor.

## Distribution for a fixed prefix

Fix the entire prefix s through U, the public messages, the point and y.
Consider an X satisfying both equations. All randomness here is ideal.
The shift δₓ(λ) is a sum of 1,024 products of two bytes, so each coordinate
lies in [0,J], with J = 66,585,600. The source masks lie in [−B−J,B+J)
and responses in [−B,B), where B = 2⁴⁷. [ResponseBox](ResponseBox.lean)
proves the translation bijection for a fixed shift.

For an adaptive draw, write H(r) = (T,γ). Write D for the deterministic
challenge derivation including failure, and R for the public reconstruction.
[Accepted](Accepted.lean) and [Residual](Residual.lean) show that the public
set

    Pₛ = { (λ,z) | z in range and D(R(λ,z)) = some λ }

has one preimage r = z − δₓ(λ) per pair for every satisfying X. The bounds
put r in the source box and R(λ,z) = H(r) recovers the same draw. This
also preserves the mask images. It does not require D to be independent
of r or imply that z is uniform conditional on λ.

Let V = (2B+2J)^149504. In one ideal attempt every pair has mass 1/V.
Draw failure has common mass fₛ because H depends on the prefix and r.
Range rejection has mass ρₛ = 1 − fₛ − |Pₛ|/V. With fresh independent
attempts, the probability of a given pair on attempt k is ρₛ^(k−1)/V.
The probability of failure is

    ρₛ^64 + fₛ Σ_{i=0}^{63} ρₛⁱ.

This follows by counting the fibers and summing over the first attempt
which does not reject on range. The retry calculation is outside Lean.
It includes failure and holds for empty Pₛ. It excludes timing, secret
diagnostics, rejected samples, entropy failures and side channels.

## A conditional statistical bound

This calculation concerns one classical transcript under ideal public
matrix sampling. The [finite sums](Counts.lean), [centered counts](Centered.lean),
[product bound](Hybrid.lean), [kernel](Kernel.lean) and [constants](Bounds.lean)
check integer inequalities with denominators cleared. Use full duplicate-free
enumerations and positive counts. Total variation equals half the sum of
absolute differences of normalized counts.

Suppose the blind part of A is a truly uniform matrix over F. Let N = 2⁹²¹⁶
be the number of byte tails, M = p¹²⁸ the number of possible images and
a the number of matrices. For each A let c(A,u) count tails mapping to u.
For distinct tails, [Translation](Translation.lean) shows that a nonzero difference coordinate lets one translate the
corresponding matrix column to shift the image difference by any desired
vector. Thus the fraction of matrices mapping their difference to zero is
1/M. Counting ordered pairs including the diagonal gives the collision
premise

    M Σ_{A,u} c(A,u)² ≤ a (M N + N² − N).

Cauchy–Schwarz bounds the average one-column variation from uniform
by ½√((M−1)/N) ≤ 2⁻⁵¹³. For each matrix the contribution of the data
bytes simply translates the image distribution. The same A can be
used for every column. Condition on all pre-blind state including all
shifts. The 1,024 tails must remain jointly independent and uniform.
Take products conditional on A before averaging the variation over A.
This bounds the change to uniform images by 2⁻⁵⁰³, including A in the
observation, without selecting a favorable matrix.

To apply the inequalities to the proof prefix, marginalize out the
tails. Retain the witness and all earlier masks for the comparison.
Replace the images by independent uniform images only in this marginal.
That step need not maintain the equation linking the tails to U.
In the ideal marginal assume the 438 earlier masks are jointly uniform
conditional on common public data, A and the replacement U. The
[point model](../../point/formal/README.md) requires a right inverse at
every retained path and common public guards. Under those conditions
each retained joint tape has probability p⁻⁴²⁴ with one common failure
outcome. Honest internal equality checks must always hold on valid tapes.
The ideal public prefix law is then common to two witnesses for the same
statement. By the triangle inequality their real prefix laws differ by
at most 2⁻⁵⁰² in total variation in this ideal-randomness model.

Each prefix supported by either real law admits a satisfying X, including
its tail bytes. Append the common response and failure distribution derived
above on the union of those supports. Extend that kernel arbitrarily but
identically elsewhere, with failure absorbing. A common kernel cannot
increase total variation. This last composition uses the earlier model's
hypotheses and a counting argument. The formal modules do not verify that
the actual protocol supplies these hypotheses.

There is no bound here for the particular deterministic SHA-384 matrix,
pseudorandom streams, conditioning on successful payments, correlated
openings across history or quantum adversaries. The calculation gives
neither an efficient simulator nor a post-quantum security theorem.

## Why a shorter lossless codec cannot rescue this response format

[Capacity](Capacity.lean) counts all byte strings shorter than k, including
empty strings. Set n = 149,504, w = 2⁴⁸, j = J and k = 6n = 897,024.
Every mask in [−B,B−J)ⁿ passes the range test for any successful draw.
Since 2nj ≤ w, (w−j)ⁿ ≥ wⁿ/2. If at most wⁿ/4 masks in that inner box
fail the draw, at least wⁿ/4 distinct pairs remain by the one-preimage
argument. But all strings of length below k number only (256ᵏ−1)/255.
So some pair needs at least k bytes, even granting a free image and fixed
statement. The count concerns lossless encodings of all such pairs and
the stated draw hypothesis. It says nothing about different arguments or
a sampler restricted to a small subset of that support.
