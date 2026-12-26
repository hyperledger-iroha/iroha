# Four-lane scalar residue identity

Run [`bash recheck.sh`](recheck.sh) using Lean 4.30.0 and its matching `leanchecker`. It imports only `Std`, compiles with two workers and warnings as errors, replays the Residue module and audits the dependencies of 13 theorems. The original `recheck.log` is outside the tracked checkout. The recorded replay used only Lean's standard axioms. The earlier ten-theorem replay and intermediate diagnostics predate the additional interleaving proof.

[Residue.lean](Residue.lean) works over any commutative ring with coefficients in ascending order.

- For cubics A and B with B's weights reversed, let C = AB. Its highest possible degree is six. Define Q from coefficients four through six and R from the first four coefficients with zQ added. `reconstruct` and `unique` prove the coefficient identities in both directions for C = R + (X⁴ − z)Q. `coefficient_three` gives R₃ = a₀b₀ + a₁b₁ + a₂b₂ + a₃b₃.
- `group_eval` and `group_coefficient` handle arbitrary finite sums of groups. `two_points` reduces the local and shifted sums separately at z and w. It adds the two degree-three coefficients while retaining both distinct quotient factors.
- `packed_product` connects the cubic calculation to four polynomial lanes of arbitrary finite lengths. With A(X) = ∑ Xⁱpᵢ(X⁴) for i from 0 through 3, the reduced coefficients are pᵢ(z). The full quotient adds the product of the reversed weight cubic and the interleaved lane quotients to the cubic calculation's high part. The proof uses polynomial identities without division, including at X⁴ = z.

These are algebraic identities. They establish no transcript, masking, degree-test, cryptographic or Rust conformance claim.
