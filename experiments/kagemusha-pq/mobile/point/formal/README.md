# Terminal product reduction

The model checks a reduction from an arbitrary public linear functional
of a padded private table to one multilinear evaluation of its encoding.
It assumes an exact terminal evaluation of the very same committed table.
Authentication of that evaluation remains open. The 39 extension
messages occupy 624 bytes before framing and the opening.

## Tables and challenges

Let F be the base field with p = 2⁶⁴ − 2³² + 1 elements. E denotes its
quadratic extension with Q = p² elements. The algebra works over abstract
fields. The model assumes additive embedding and injective, additive
two-coordinate extraction. It uses the low address bit first.

The Rust implementation in `point.rs` scatters 983,704 base words and
92 base pads into 2²⁰ positions, leaving 64,780 other positions unused.
The two anchors refer to original indices 983,702 and 983,703, before
scatter. Their public weights are C and ωC. A pad attached to one of
these anchors receives the same public weight and is subtracted there.
An unanchored pad has zero weight. A shared anchor may receive many
subtractions. Let f be the scattered, lifted original table with zeroes
at padding slots, X its masked version and W the public table.

* [TerminalSplit](TerminalSplit.lean) proves the general column identity
  and its composition. In an anchored direction the change is
  z W(slot) − z W(anchor) = 0. A zero-weight direction contributes
  nothing. Consequently ⟨X,W⟩ = ⟨f,W⟩ for every pad tape. The layout of
  the scattered original words and weights is an input to this proof.
* [Terminal](Terminal.lean) proves completeness for arbitrary length and
  specializes to 19 product rounds and one final linear round. With the
  current pairwise table entries X₀, X₁ and W₀, W₁ at each suffix,
  the two sent coefficients are c = Σ X₀W₀ and
  a = Σ (X₁ − X₀)(W₁ − W₀). The next state is

      y′ = (1 − r)c + r(y − c) + r(r − 1)a.

  Both tables fold with the same r. After the 19 rounds, only two
  entries remain in each table. The prover sends u = X₀ and the
  verifier reconstructs v = (y − W₀u)/W₁. The condition W₁ ≠ 0 makes
  that reconstruction unique. A final fresh t gives the claimed MLE
  (1 − t)u + tv. A zero W₁ must abort. The implementation imposes
  additional public guards.

## Conditional distribution of the 39 messages

Fix a common public prefix, public weights and a deterministic challenge
policy. The policy may choose its next challenge from the entire packet
history, including the packet just sent. Assume the 92 base masks are
jointly uniform conditional on that prefix.

1. [TerminalLinear](TerminalLinear.lean) flattens the 39 transmitted
   extension elements to 78 base coordinates. For any fixed path r,
   the vector is Aᵣ z + bᵣ(f). The matrix action is the tape for the
   patch alone. It is independent of f and additive in the masks.
2. [TerminalEffects](TerminalEffects.lean) proves the sparse computation
   used for the matrix. A perturbation u in the low cell contributes
   (uW₀, −u(W₁ − W₀)) and propagates as (1 − r)u. A high cell contributes
   (0, u(W₁ − W₀)) and propagates as ru. The remaining low bit selects
   the final scalar. The two signed impulses of an anchored column add.
3. [TerminalFibers](TerminalFibers.lean) uses the existence of a right
   inverse. For each pair of targets, a preimage of their difference
   translates one fiber bijectively to the other. Counting all 92-word
   tapes gives exactly p¹⁴ preimages for every 78-coordinate target.
4. [TerminalAdaptive](TerminalAdaptive.lean) proves the necessary
   fixed-point equivalence. An observed transcript m fixes its own
   challenge path r(m). Adaptive play produces m exactly when the
   fixed-path tape at r(m) equals m. The theorem `exact78` therefore
   gives p¹⁴ mask tapes per retained transcript and zero per discarded
   transcript, provided every retained path has a right inverse. Each
   retained transcript has unconditional probability p⁻⁷⁸ in this
   fixed-prefix experiment. The set of retained transcripts must be a
   common public predicate. The count covers deterministic recomputation
   of the terminal value for a common initial claim.

The full-row-rank hypothesis is explicit. The separate placement
accounting, local inverse identities and inverse replay concern the
concrete layout.
This model does not translate the elimination code into Lean or infer a
right inverse solely from a return value of the Rust rank test.
The argument does not assume a challenge path independent of messages.
It does require fresh uniform masks conditional on the fixed prefix.
In particular it does not establish that assumption for an earlier
digest of the encoded vector or for any opening of the same vector.
Selective disclosure on failure or retry needs its own argument.

## Joint distribution with the monetary transcript

[TerminalJoint](TerminalJoint.lean) imports the outer `Weighted.fiber`
theorem. Fix the common public prefix, all verifier randomness and a
candidate pair of transmitted tapes (m,t). The explicit hypothesis
`UniformAtPrefix` requires that the conditional sample space contain
each pair of outer and inner masks exactly once. It has size p⁴³⁸ from
346 outer base coordinates and 92 inner ones.

For a retained outer message m, all 15 outer fold challenges must be
nonzero. The 120 masked coefficients and 53 padded wire evaluations then
determine exactly one outer mask bundle for each witness. The inner
public weights, mask placement, challenge policy and release predicate
can depend on m. The private inner table can also depend on the outer
masks. For that unique outer bundle, the 39 extension words t determine
their own challenge path. Under the right-inverse condition above, exactly
p¹⁴ of the inner mask tapes produce t.

The theorem `joint` therefore counts p¹⁴ preimages per retained pair,
giving probability p⁻⁴²⁴ in this conditional experiment, and zero for
a discarded pair. The theorem `independent` equates the counts for
different witnesses under the same public rules. This argument leaves
the actual commitment digest, opening and any private failure behavior
outside the observation. In particular the fixed-prefix uniformity
assumption has to be justified separately for any concrete protocol.

## Interactive counts with an exact terminal read

* [TerminalCount](TerminalCount.lean) allows arbitrary adaptive
  coefficient packets with each fixed before its draw. Starting from
  an incorrect y, a quadratic discrepancy vanishes at at most two
  points. If the last linear discrepancy vanishes at two points, both
  reconstructed values are correct, contradicting the incoming error.
  The theorem `sound20` bounds accepted challenge tuples by
  39 |D|¹⁹ over a duplicate-free alphabet D drawn independently
  20 times. This gives 39/Q for full-field draws.
* [TerminalGuards](TerminalGuards.lean) also counts a first draw from
  E outside F and 19 later draws excluding zero and one. With every
  additional public check treated as a possible abort, the bound is
  2/(Q − p) + 37/(Q − 2), at most 40/Q. The proof counts accepted
  tuples relative to the product space of these draws. It does not
  divide by the probability of a successful rank check. With full-field
  draws, aborting on excluded points only lowers the original 39/Q
  upper bound.

* [TerminalComposition](TerminalComposition.lean) gives a conditional
  bound of 217/Q for one outer check followed by this terminal check.
  The set of outer error prefixes must already satisfy the 177/Q bound.
  Every other prefix must fix an incorrect terminal claim before fresh
  terminal draws. The proof charges every possible continuation on the
  first set and applies the 40/Q bound separately on each remaining
  prefix. These hypotheses concern one fixed assignment and the same
  exact terminal read. They do not justify a recursive composition.

These are algebraic and ideal interactive results. They neither turn
the local equality test into an opening nor certify the implementation,
the hash-derived challenge process, post-quantum security, proof of
knowledge or recursive composition.

## Replay

Put Lean 4.30.0 on PATH with leanchecker installed in the same toolchain.
From this directory in the experiment, run

    bash replay.sh

The [runner](replay.sh) creates a fresh directory below TMPDIR, falling
back to /tmp. It copies 20 dependency modules from the experiment's
`mobile/setup`, `mobile/rank-two`, `mobile/line` and
`mobile/monetary/correspondence/weighted` folders. It checks
their [source hashes](libraries.sha256), rebuilds them and the ten new
modules with warnings denied, prints the axioms of all 71 local theorems
and runs the kernel checker. All compiler output stays in that temporary
directory. For relocation, pass the path to the experiment's `mobile`
directory as the first argument.
