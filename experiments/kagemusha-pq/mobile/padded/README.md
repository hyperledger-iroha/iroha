# A masked column reduction in both parents

This [overlay](wallet.patch) adds an eight-round reduction to the
[cyclic wallet](../cycle/README.md). Both parent slots check it at every
step, including the transfer that spends the return credit. It retains
the original statement checks, ten projections, seven joint rounds,
polynomial identities, 22 queries, all salts and every FRI fold. The
independent verifier still receives the full claims and paths. **This
does not meet either byte limit or establish zero knowledge.**

## Reduction

Let Y contain the 126 local evaluations followed by the same two product
columns evaluated at the shifted point. Embed the two functionals for
each of the five blocks in 128 coordinates. The transcript selects ten
nonzero quadratic weights. Their weighted sum gives a vector W and a scalar
c with c = W·Y. Define M in 128 positions by placing the first 36 local
mask evaluations at positions (45j + 17) mod 128 and zero elsewhere.
The remaining shifted mask evaluation is still authenticated.

In the first coordinate put Y and M on opposite faces, with W and zero
on the corresponding weight faces. The only new scalar is d = W·M. At
the challenge t the first polynomial evaluates to

    (1 − t) ((1 − t)c + t d).

The verifier excludes zero and one. Normalize by 1 − t and continue with
W and (1 − t)Y + tM. In each of seven rounds, fold adjacent entries of
both vectors. For the sum of the products of their linear interpolations
write g(X) = a + bX + qX². Observe only a and q. The previous claim
determines b since g(0) + g(1) = 2a + b + q. Draw the next challenge
after absorbing both coefficients. The last weight must be nonzero.

[Native code](padding.rs) uses the final weight to recover one required
evaluation. It constructs the 128 multilinear basis coefficients directly
and compares against the authenticated data. The [circuit](pad_circuit.rs)
instead folds both inputs through the paired gates and checks the terminal
product. Both transcripts absorb the same final answer. The 15 messages
occupy 240 bytes as raw field values. They are derived in this build and
add zero wire bytes. Counting them as a proof would omit authentication.

## Conditional hiding

The motivation for random padding is [Sum-Checking SmallWood,
§5.1](https://opencryptology.org/2026/2880). The result here concerns
a different, explicitly limited linear observation problem.

With the challenges externally fixed, the 15 messages have the form
L(Y) + K(m), where m is the vector of 36 mask evaluations. For any change
h with W·h = 0, it suffices to find a mask adjustment δ with K(δ) = −L(h).
Translation by δ is a bijection. Under the hypothesis of independent
uniform masks it preserves the distribution of the 15 messages.

The [Lean proof](proof/README.md) establishes the conditional bijection.
The native diagnostic selects a nonzero pivot j of W and compares the
rank of K with the rank after adding L on the spanning set
eᵢ − eⱼ Wᵢ/Wⱼ. Equal ranks imply the required image containment for
that particular point. In the eight public proofs of the three-leg run,
both ranks were 14. The fifteenth observation is dependent. In the last
round with weights U,V and data x,y, set A = Ux, B = (V−U)(y−x)
and S = Ux + Vy. Then

    UV B = (V−U)(U S − (U+V) A).

The rank diagnostic is outside the acceptance rule. These identities
give no independence result for the actual mask values conditioned on
commitments, challenges, raw claims, opened rows or earlier proofs.
The experiment exposes mask evaluations to its public verifier. It needs
a joint adaptive argument and a separate knowledge and quantum security
review before any privacy or post-quantum security claim.

## Circuit and replay

Represent the upper three levels of each of seven trees once in the
private witness. Each lower path selects the frontier node by its three
high bits. The circuit recomputes every visited branch up to the root.
When converting full paths, the prover checks equality of duplicate
nodes. The public reader still verifies all full paths. Keeping a private
copy of every upper sibling exceeded the row budget. Sharing the nodes
reached a fixed point at 25,026 gates before finalization, 32,768 rows
after blinding and padding, and 155 public inputs.

Follow the [cycle commands](../cycle/README.md#reproduce) with
`--padded-study` in a fresh directory and derive its own pin. The 13
public files have the same sizes as in that study. In addition run
`bash mobile/padded/proof/recheck.sh` from the experiment directory with
Lean 4.30.0. The [functional experiment](../functional/README.md) tests
one direct way to authenticate the residual scalar.
