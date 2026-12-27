import Sumeragi.ExclusionFormation

/-!
# Recovery alternatives at a common report view (proposed §15 Q2)

The highest observed PrepareQC need not be highest in the history.
Take the maximum of it and the checked durable locks of the honest
responders at one set of decisions. An honest signer for that maximum
has historical custody and cannot drop it there. There is no upper
bound on hidden QCs.

The dichotomy concerns evidence and a single set of decisions. It
does not prove continued custody, delivery, a stable leader, or that
the maximum will still be current at the next observation.
-/

namespace Sumeragi.ExclusionRecovery

open Exclusion ExclusionFormation BodyRetention Availability.Broadcast

variable {C : Committee} {H : History C} {votes : Nat → Nat → Prop}
  {v e : Nat} {x : Value} {log : Persistence}

/-- Claims at a particular decision. An unsigned or abandoned
reservation need not come with a body. -/
structure Snapshot (H : History C) (votes : Nat → Nat → Prop) (log : Persistence) where
  gate : PrepareGate H log
  state : Nat → Decision
  cut : Nat → Option Nat
  auth : ∀ p, C.Honest p → ∀ z, cut p = some z → Certificate C votes z
  checked : ∀ p, C.Honest p → LockChecked H (state p)
  tracks : ∀ p, C.Honest p → ∀ t u a, H.events p t = .prepare u a → Tracked (state p) u a

variable (s : Snapshot H votes log) (live : Quorum C)

/-- The returned QC either equals the supplied one or is the checked
durable lock of an honest responder strictly above the supplied view. -/
def Source (v : Nat) (x : Value) (u : Nat) (a : Value) : Prop :=
  (u = v ∧ a = x) ∨
    (v < u ∧ ∃ p ∈ live, C.Honest p ∧ (s.state p).lock = some (u, a))

private theorem maximum :
    ∃ u a, Source s live v x u a ∧
      ∀ p ∈ live, C.Honest p → ∀ w b, (s.state p).lock = some (w,b) → w ≤ u := by
  let members := C.members.filter (fun p => live.bitmap p && !C.faulty p)
  have member (p : Nat) : p ∈ members ↔ p ∈ live ∧ C.Honest p := by
    change p ∈ C.members.filter _ ↔ (p ∈ C.members ∧ live.bitmap p = true) ∧ C.faulty p = false
    simp [and_assoc]
  obtain ⟨i, hi, honest⟩ := live.honestSigner
  have present := (member i).mpr ⟨hi, honest⟩
  let rank := fun p => Signer.rank ((s.state p).lock.map Prod.fst)
  let top := members.maxOn rank (List.ne_nil_of_mem present)
  have atTop := (member top).mp (show top ∈ members from List.maxOn_mem)
  have upper (p : Nat) (hp : p ∈ live) (good : C.Honest p)
      (w : Nat) (b : Value) (lock : (s.state p).lock = some (w, b)) : w+1 ≤ rank top := by
    have le : rank p ≤ rank top :=
      List.le_apply_maxOn_of_mem (f := rank) ((member p).mpr ⟨hp, good⟩)
    simpa [rank, lock, Signer.rank] using le
  by_cases low : rank top ≤ v+1
  · refine ⟨v, x, Or.inl ⟨rfl, rfl⟩, ?_⟩
    intro p hp good w b lock
    exact Nat.le_of_succ_le_succ (Nat.le_trans (upper p hp good w b lock) low)
  · cases h : (s.state top).lock with
    | none => simp [rank, h, Signer.rank] at low
    | some pair =>
      obtain ⟨u, a⟩ := pair
      have eq : rank top = u+1 := by simp [rank, h, Signer.rank]
      refine ⟨u, a, Or.inr ⟨by omega, top, atTop.1, atTop.2, h⟩, ?_⟩
      intro p hp good w b lock
      have := upper p hp good w b lock
      omega

/-- This value dominates all honest responder locks. The body supplier
need not be the responder that supplied the QC. -/
def Held (v : Nat) (x : Value) : Prop :=
  ∃ u a, Source s live v x u a ∧ PrepareQC H u a ∧ ¬ Covered C votes u ∧
    (∀ p ∈ live, C.Honest p → ∀ w b, (s.state p).lock = some (w,b) → w ≤ u) ∧
    ∃ p ∈ live, C.Honest p ∧ HadCustody log p a.blockHash ∧
      canDrop (s.cut p) (s.state p) a.blockHash = false

theorem observed (qc : PrepareQC H v x) (needed : ¬ Covered C votes v) :
    Held s live v x := by
  obtain ⟨u, a, source, upper⟩ := maximum (v := v) (x := x) s live
  have verified : PrepareQC H u a ∧ v ≤ u := by
    rcases source with ⟨rfl, rfl⟩ | ⟨lt, p, _, honest, lock⟩
    · exact ⟨qc, Nat.le_refl _⟩
    · exact ⟨s.checked p honest u a lock, Nat.le_of_lt lt⟩
  have uncovered : ¬ Covered C votes u := by
    rintro ⟨z, le, cert⟩
    exact needed ⟨z, Nat.le_trans verified.2 le, cert⟩
  obtain ⟨q, signed⟩ := verified.1
  obtain ⟨p, signer, member, honest⟩ := q.honestIntersection live
  obtain ⟨t, vote⟩ := signed p signer
  obtain ⟨i, body, prior⟩ := s.gate.storeBeforeRecord honest vote
  refine ⟨u, a, source, verified.1, uncovered, upper, p, member, honest,
    ⟨t, i, body, Nat.le_trans prior (s.gate.releaseAfterRecord honest vote)⟩, ?_⟩
  apply Bool.eq_false_iff.mpr
  intro dropped
  obtain ⟨w, b, above, lock, _, _⟩ :=
    remainsOrHigher (s.auth p honest) (s.checked p honest) (s.tracks p honest t u a vote)
      uncovered dropped
  exact Nat.not_le_of_lt above (upper p member honest w b lock)

/-- A round without an existing cut through e has two alternatives. Either
an exact issuance quorum can complete the cut, given retained matching
ballots, or its checked timeout high leads to a signed body protected at
this snapshot. The report quorum, body responders and issuers may differ. -/
theorem alternatives (old : Rules H votes) (pending : ¬ Covered C votes e)
    (r : Reports H e)
    (attachment : ∀ u, r.reported r.top = some u → ∃ a, PrepareQC H u a) :
    (r.supported votes ∧ ∀ (q : Quorum C) (step : Nat → Nat) (available : Nat → Nat → Prop),
      (∀ p ∈ q, ∀ t, step p ≤ t → votes p e ∨ available t p) →
      ∃ p ∈ q, ∀ t, step p ≤ t →
        Rules H (add C votes (available t) e) ∧ Certificate C (add C votes (available t) e) e)
    ∨ (∃ v x, r.reported r.top = some v ∧ PrepareQC H v x ∧
        ¬ Covered C votes v ∧ Held s live v x) := by
  by_cases ok : r.supported votes
  · exact Or.inl ⟨ok, afterLast old r ok⟩
  right
  cases h : r.reported r.top with
  | none =>
    exact False.elim (ok (by intro u eq; rw [h] at eq; contradiction))
  | some v =>
    obtain ⟨x, qc⟩ := attachment v h
    have needed : ¬ Covered C votes v := by
      rintro ⟨z, le, cert⟩
      have earlier : z < e := Nat.lt_of_not_ge fun late => pending ⟨z, late, cert⟩
      apply ok
      intro u eq
      rw [h] at eq
      cases eq
      exact ⟨⟨x, qc⟩, z, le, earlier, cert⟩
    exact ⟨v, x, rfl, qc, needed, observed s live qc needed⟩

end Sumeragi.ExclusionRecovery
