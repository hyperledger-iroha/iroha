import Sumeragi.BodyRetention

/-!
# An exclusion certificate for §15 Q2 (proposed rule only)

One instance, epoch, height and committee. The timeout high is still the maximum
authenticated PrepareQC view. No signer forgets a lock or lowers a timeout report.
A separate domain-separated quorum statement through e can cover an old high.
Each honest author checked a TC at e with no high, or with a high covered by a
strictly earlier quorum statement. A receiver needs a single exact quorum.
Authentication and signing discipline are premises. No such domain or release
authority exists in the node.

An override for view e+1 uses a statement through at most e. This rules
out retrospective use of a statement from view e+1 or later. It does not
model receipt, verification time, persistence or availability before signing.
This alternative uses a separate quorum statement instead of the second
ordinary TC of HonestRules.justified. The proofs
reuse signing, checked locks, persistence and quorum intersection. In particular
they do not assume agreement or that a TC excludes a PrepareQC.
-/

namespace Sumeragi.Exclusion

open BodyRetention
variable {C : Committee} {H : History C} {v w : Nat} {x y : Value}

/-- The original signatures in the new domain, indexed by signer and inclusive view. -/
def Certificate (C : Committee) (votes : Nat → Nat → Prop) (e : Nat) : Prop :=
  ∃ q : Quorum C, ∀ p ∈ q, votes p e

/-- The statement covers the TC high only if it covers its actual certified view. -/
def Covered (C : Committee) (votes : Nat → Nat → Prop) (u : Nat) : Prop :=
  ∃ z, u ≤ z ∧ Certificate C votes z

/-- The vote for e cannot depend on a certificate for e or a future view. -/
structure Rules (H : History C) (votes : Nat → Nat → Prop) : Prop where
  signing : ∀ p, C.Honest p → Signer.Follows (H.events p)
  learned : ∀ p, C.Honest p → ∀ t u a, H.events p t = .learn u a → PrepareQC H u a
  issue : ∀ p, C.Honest p → ∀ e, votes p e →
    ∃ tc : TimeoutCert H e, ∀ u a, tc.high = some (u, a) →
      ∃ z, u ≤ z ∧ z < e ∧ Certificate C votes z
  /-- A proposal can override only with evidence through the preceding view or earlier. -/
  justified : ∀ p, C.Honest p → ∀ t e a, H.events p t = .prepare (e+1) a →
    ∃ tc : TimeoutCert H e, ∀ u b, tc.high = some (u, b) →
      a = b ∨ ∃ z, u ≤ z ∧ z ≤ e ∧ Certificate C votes z

variable {votes : Nat → Nat → Prop}

/-- This holds even for a hidden commit disclosed only after publication or restart. -/
theorem excludesCommit (r : Rules H votes) (commit : CommitQC H v x)
    (le : v ≤ w) (cert : Certificate C votes w) : False := by
  induction w using Nat.strongRecOn with
  | ind e ih =>
    obtain ⟨q, signed⟩ := cert
    obtain ⟨p, hp, honest⟩ := q.honestSigner
    obtain ⟨tc, earlier⟩ := r.issue p honest e (signed p hp)
    obtain ⟨u, a, high, lower, _, _⟩ := tc.carriedFromSigning r.signing commit le
    obtain ⟨z, covers, strict, prior⟩ := earlier u a high
    exact ih z strict (Nat.le_trans lower covers) prior

/-- No high required by a commit can be overridden by a verified statement. -/
theorem preparedAfter (r : Rules H votes) (commit : CommitQC H v x)
    (le : v ≤ w) (prepare : PrepareQC H w y) : x = y := by
  induction w using Nat.strongRecOn generalizing y with
  | ind w ih =>
    by_cases same : v = w
    · subst w
      exact prepareAgreementFromSigning r.signing
        (commit.prepareFromSigning r.signing r.learned) prepare
    cases w with
    | zero => omega
    | succ e =>
      obtain ⟨p, honest, t, signed⟩ := prepare.honestVote
      obtain ⟨tc, rule⟩ := r.justified p honest t e y signed
      obtain ⟨u, a, high, lower, upper, qc⟩ :=
        tc.carriedFromSigning r.signing commit (by omega)
      rcases rule u a high with eq | ⟨z, covers, _, proof⟩
      · exact (ih u (by omega) lower qc).trans eq.symm
      · exact (excludesCommit r commit (Nat.le_trans lower covers) proof).elim

/-- Agreement includes the execution result, even with different exclusion proofs. -/
theorem agreement (r : Rules H votes) (a : CommitQC H v x) (b : CommitQC H w y) :
    x = y := by
  rcases Nat.le_total v w with le | le
  · exact preparedAfter r a le (b.prepareFromSigning r.signing r.learned)
  · exact (preparedAfter r b le (a.prepareFromSigning r.signing r.learned)).symm

/-- Only an authenticated upper bound authorizes the new branch. The keep set and
both certified pins still win. Unknown provenance cannot supply a finite bound. -/
def canDrop (cut : Option Nat) (d : Decision) (b : Nat) : Bool :=
  releasable d b ||
    (!names d.lock b && !names d.tcHigh b && !d.keep b &&
      (d.signed b).any fun s => cut.any fun z => decide (s ≤ z))

/-- If a signed Prepare could still be needed, either its body remains or a strictly
higher genuine PrepareQC for another block exists. This also covers hidden PrepareQCs. -/
theorem remainsOrHigher {d : Decision} {cut : Option Nat}
    (auth : ∀ z, cut = some z → Certificate C votes z)
    (checked : LockChecked H d) (tracked : Tracked d v x) (needed : ¬ Covered C votes v)
    (dropped : canDrop cut d x.blockHash = true) :
    ∃ u a, v < u ∧ d.lock = some (u, a) ∧ PrepareQC H u a ∧ a.blockHash ≠ x.blockHash := by
  obtain ⟨s, hs, lower⟩ := tracked
  rcases Bool.or_eq_true_iff.mp dropped with old | fresh
  · obtain ⟨u, a, lock, later, other⟩ := releaseNeedsHigherLock old hs
    exact ⟨u, a, by omega, lock, checked u a lock, other⟩
  · cases cut with
    | none => simp [hs] at fresh
    | some z =>
      have h : ¬ s ≤ z := fun sz => needed ⟨z, Nat.le_trans lower sz, auth z rfl⟩
      simp [hs, h] at fresh

open Availability.Broadcast in
/-- An honest Prepare signer in any live quorum had custody and cannot release the
committed body under either authority, including after restoring a conservative ceiling. -/
theorem liveHolder (r : Rules H votes) (commit : CommitQC H v x)
    {log : Persistence} (gate : PrepareGate H log) (live : Quorum C)
    (decision : Nat → Decision) (cut : Nat → Option Nat)
    (auth : ∀ p, C.Honest p → ∀ z, cut p = some z → Certificate C votes z)
    (checked : ∀ p, C.Honest p → LockChecked H (decision p))
    (tracks : ∀ p, C.Honest p → ∀ t, H.events p t = .prepare v x → Tracked (decision p) v x) :
    ∃ p, p ∈ live ∧ C.Honest p ∧ HadCustody log p x.blockHash ∧
      canDrop (cut p) (decision p) x.blockHash = false := by
  obtain ⟨q, signed⟩ := commit.prepareFromSigning r.signing r.learned
  obtain ⟨p, signer, member, honest⟩ := q.honestIntersection live
  obtain ⟨t, vote⟩ := signed p signer
  obtain ⟨i, body, prior⟩ := gate.storeBeforeRecord honest vote
  refine ⟨p, member, honest, ⟨t, i, body, Nat.le_trans prior (gate.releaseAfterRecord honest vote)⟩, ?_⟩
  have needed : ¬ Covered C votes v := by
    rintro ⟨z, lower, proof⟩
    exact excludesCommit r commit lower proof
  apply Bool.eq_false_iff.mpr
  intro dropped
  obtain ⟨u, a, above, _, qc, other⟩ :=
    remainsOrHigher (auth p honest) (checked p honest) (tracks p honest t vote) needed dropped
  exact other (congrArg Value.blockHash (preparedAfter r commit (Nat.le_of_lt above) qc).symm)

/-- Keep one authenticated proof with the greatest inclusive view. The decision
never combines signer sets and never copies a higher view onto older evidence. -/
def install (current : Option Nat) (incoming : Nat) : Nat :=
  match current with
  | none => incoming
  | some z => max z incoming

theorem installSound {cut : Option Nat}
    (old : ∀ z, cut = some z → Certificate C votes z)
    (new : Certificate C votes w) :
    Certificate C votes (install cut w) ∧ w ≤ install cut w ∧
      ∀ z, cut = some z → z ≤ install cut w := by
  cases cut with
  | none => simpa [install] using new
  | some z =>
    have first := old z rfl
    have valid : Certificate C votes (max z w) := by
      rcases Nat.le_total z w with h | h
      · rwa [Nat.max_eq_right h]
      · rwa [Nat.max_eq_left h]
    exact ⟨valid, Nat.le_max_right z w, by
      intro u eq
      cases eq
      exact Nat.le_max_left z w⟩

open Availability.Broadcast in
/-- The highest nonexcluded PrepareQC has an honest retrievable signer in
every live quorum. A higher lock would itself be nonexcluded. -/
theorem highestHolder (qc : PrepareQC H v x) (needed : ¬ Covered C votes v)
    (highest : ∀ u a, PrepareQC H u a → ¬ Covered C votes u → u ≤ v)
    {log : Persistence} (gate : PrepareGate H log) (live : Quorum C)
    (decision : Nat → Decision) (cut : Nat → Option Nat)
    (auth : ∀ p, C.Honest p → ∀ z, cut p = some z → Certificate C votes z)
    (checked : ∀ p, C.Honest p → LockChecked H (decision p))
    (tracks : ∀ p, C.Honest p → ∀ t, H.events p t = .prepare v x → Tracked (decision p) v x) :
    ∃ p, p ∈ live ∧ C.Honest p ∧ HadCustody log p x.blockHash ∧
      canDrop (cut p) (decision p) x.blockHash = false := by
  obtain ⟨q, signed⟩ := qc
  obtain ⟨p, signer, member, honest⟩ := q.honestIntersection live
  obtain ⟨t, vote⟩ := signed p signer
  obtain ⟨i, body, prior⟩ := gate.storeBeforeRecord honest vote
  refine ⟨p, member, honest, ⟨t, i, body, Nat.le_trans prior (gate.releaseAfterRecord honest vote)⟩, ?_⟩
  apply Bool.eq_false_iff.mpr
  intro dropped
  obtain ⟨u, a, above, _, later, _⟩ :=
    remainsOrHigher (auth p honest) (checked p honest) (tracks p honest t vote) needed dropped
  have still : ¬ Covered C votes u := by
    rintro ⟨z, le, proof⟩
    exact needed ⟨z, by omega, proof⟩
  exact Nat.not_le_of_lt above (highest u a later still)

/-- With an authenticated, durable exclusion and an upper bound for every
reservation, any finite unpinned prefix is reclaimable. No replay quorum of
the earlier Prepares is assumed. This does not guarantee proof formation. -/
theorem clearPrefix (d : Decision) (z : Nat) (bodies : List Nat)
    (unpinned : ∀ b ∈ bodies, names d.lock b = false ∧ names d.tcHigh b = false ∧ d.keep b = false)
    (bounded : ∀ b ∈ bodies, ∀ s, d.signed b = some s → s ≤ z) :
    bodies.filter (fun b => !canDrop (some z) d b) = [] := by
  apply List.filter_eq_nil_iff.mpr
  intro b hb
  obtain ⟨hl, ht, hk⟩ := unpinned b hb
  cases hs : d.signed b with
  | none => simp [canDrop, releasable, hl, ht, hk, hs]
  | some s => simp [canDrop, hl, ht, hk, hs, bounded b hb s hs]

private def full : Decision := ⟨none, none, (· == 3), fun b => some b⟩

-- Equal view, later reservation, live pin, and an absent proof.
example : canDrop (some 2) full 2 = true := by decide
example : canDrop (some 2) full 4 = false := by decide
example : canDrop (some 4) full 3 = false := by decide
example : canDrop none full 2 = false := by decide

end Sumeragi.Exclusion
