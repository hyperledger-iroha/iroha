# Fixed-challenge padded sumcheck

Run `bash recheck.sh` with Lean 4.30.0 and its matching `leanchecker` on PATH. Only `Std` is imported. The script compiles with warnings as errors, replays the module in the kernel and audits the axiom dependencies of 14 declarations. The audit accepts only Lean's standard `propext`, `Classical.choice` and `Quot.sound`.

## What is proved

All identities hold over a commutative ring. A field, including an extension field, is a special case.

- `aggregate_claim` combines ten weighted 128-coordinate targets. Embed each target's weights into its prescribed slots, setting unused coordinates to zero. Write W for the aggregate weight vector, Y for the evaluated row and M for the 128-coordinate placement of 36 masks.
- `initial_claim`, `first_coordinate` and `first_sum` give the original dot product c = W·Y and the folded one (1−t)((1−t)c + td), where d = W·M. `first_factor` and `normalized_sum` identify the normalized claim c + t(d−c). The implementation excludes t = 1 before using this normalization.
- `position_injective` checks the 36 distinct slots (45j + 17) mod 128. `positions` supplies this placement as a matrix. The theorem allows any fixed 128 by 36 matrix.
- `round_polynomial` expands one subsequent low-bit fold. The view `observe` records d and seven pairs of constant and quadratic coefficients, using unscaled W after normalization. Index `none` denotes d. Index `some (i,false)` denotes gᵢ(0) and `some (i,true)` denotes its quadratic coefficient. This matches the message order of the experimental Rust `recursive/packed/padding.rs` function `messages`.
- Fix W, t and the seven later challenges. For Y and Z with the same c, `Corrects` requires one mask vector δ whose joint mask contribution equals the difference of the two unmasked views. `mask_bijection` proves that m ↦ m + δ, with inverse m ↦ m − δ, preserves c, the first polynomial at every evaluation point, and all fifteen reports. No full-rank assumption is used.

## Limits

The existence of δ is a hypothesis. A rank measurement on sampled challenges does not prove it for every challenge. This proof covers the stated linear observations with fixed challenges. It does not model the distribution of mask values, adaptive challenge derivation, the parent commitments, the complete transcript, implementation equivalence, hiding or proof-system soundness.
