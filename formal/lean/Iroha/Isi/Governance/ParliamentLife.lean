import Iroha.Isi.Governance.ParliamentExec

/-! Every reducer step needs an active attempt, keeps its identity, and only moves it forward. -/

namespace Iroha.Isi.Governance.Parliament

/-- What no step may change or lower. -/
structure Core (a b : Attempt) : Prop where
  id : b.id = a.id
  content : b.content = a.content
  sequence : b.sequence = a.sequence
  risk : a.risk ≤ b.risk
  cert : a.certificate.isSome = true → b.certificate = a.certificate
  status : b.status = a.status ∨ b.status = .rejected ∨ b.status = .certified

theorem Core.refl (a : Attempt) : Core a a :=
  ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩

theorem Core.trans {a b c : Attempt} (h : Core a b) (k : Core b c) : Core a c where
  id := k.id.trans h.id
  content := k.content.trans h.content
  sequence := k.sequence.trans h.sequence
  risk := Nat.le_trans h.risk k.risk
  cert hs := by
    have := h.cert hs
    exact (k.cert (by rw [this]; exact hs)).trans this
  status := by
    rcases k.status with e | e | e
    · rw [e]; exact h.status
    · exact .inr (.inl e)
    · exact .inr (.inr e)

theorem core_supersede (a : Attempt) (b : Body) : Core a (supersede a b) := by
  unfold supersede
  dsimp only
  split <;> split <;> exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩

theorem core_registerOne (a : Attempt) (r : Request) (s : List AccountId) :
    Core a (registerOne a r s) := by
  refine (core_supersede a r.body).trans ?_
  exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩

theorem core_capacityOne (a : Attempt) (r : Request) (s : List AccountId) :
    Core a (capacityOne a r s) := by
  refine (core_supersede a r.body).trans ?_
  exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩

theorem core_registerAll (small : Bool) (s : List AccountId) : ∀ (rs : List Request) (a : Attempt),
    Core a (registerAll small s a rs).2
  | [], a => Core.refl a
  | r :: rs, a => by
    simp only [registerAll]
    refine Core.trans ?_ (core_registerAll small s rs _)
    split
    · exact core_capacityOne ..
    · exact core_registerOne ..

theorem core_status (a b : Attempt) (h : Core a b) (c : Bool) :
    Core a (if c = true then { b with status := .rejected } else b) := by
  split
  · exact ⟨h.id, h.content, h.sequence, h.risk, h.cert, .inr (.inl rfl)⟩
  · exact h

theorem core_sortition (env a id rs cs) : Core a (sortition env a id rs cs).2 := by
  unfold sortition
  exact core_status _ _ (core_registerAll _ _ _ _) _

/-- A step's checks hold only for the active attempt of this identifier. -/
def Gated (a : Attempt) (id : Nat) (gs : List (Bool × Err)) : Prop :=
  (∀ g ∈ gs, g.1 = true) → a.isActive id = true

theorem gated_of {a : Attempt} {id : Nat} {gs : List (Bool × Err)} (h : (a.isActive id, Err.policy) ∈ gs) :
    Gated a id gs := fun hc => hc _ h

theorem gated_missing (a : Attempt) (id : Nat) : Gated a id (Step.missing a).1 := fun h => by
  have := h (false, .notFound) (by simp [Step.missing]); cases this

/-- Steps on one election or one body. -/
theorem step_election {a : Attempt} {id e : Nat} {f : Election → Step}
    (h : ∀ x, Gated a id (f x).1 ∧ Core a (f x).2) :
    Gated a id (withElection a e f).1 ∧ Core a (withElection a e f).2 := by
  unfold withElection
  cases a.elections.get e with
  | none => exact ⟨gated_missing a id, Core.refl a⟩
  | some x => exact h x

theorem step_body {a : Attempt} {id i : Nat} {f : BodyState → Step}
    (h : ∀ x, Gated a id (f x).1 ∧ Core a (f x).2) :
    Gated a id (withBody a i f).1 ∧ Core a (withBody a i f).2 := by
  unfold withBody
  cases a.bodies.get i with
  | none => exact ⟨gated_missing a id, Core.refl a⟩
  | some x => exact h x

theorem step_ballot {a : Attempt} {id i : Nat} {f : Ballot → BodyState → VStep}
    (h : ∀ b x, Gated a id (f b x).1 ∧ Core a (f b x).2.1) :
    Gated a id (withBallot a i f).1 ∧ Core a (withBallot a i f).2.1 := by
  unfold withBallot
  cases a.ballots.get i with
  | none => exact ⟨gated_missing a id, Core.refl a⟩
  | some b =>
    dsimp only
    cases a.bodies.get b.body with
    | none => exact ⟨gated_missing a id, Core.refl a⟩
    | some x => exact h b x

theorem step_life {s : State} {a : Attempt} {id i : Nat} {f : Lifecycle → VStep}
    (h : ∀ l, Gated a id (f l).1 ∧ Core a (f l).2.1) :
    Gated a id (withLife s a i f).1 ∧ Core a (withLife s a i f).2.1 := by
  unfold withLife
  cases s.lifecycles i with
  | none => exact ⟨gated_missing a id, Core.refl a⟩
  | some l => exact h l

/-- A record update that leaves identity, risk and certificate alone, with a legal status. -/
macro "core" : tactic => `(tactic|
  first
    | exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩
    | exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inr (.inl rfl)⟩
    | (split <;> first
        | exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩
        | exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inr (.inl rfl)⟩
        | (split <;> first
            | exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩
            | exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inr (.inl rfl)⟩)))

theorem life_escalate {a id t} (h : ∀ g ∈ (escalate a id t).1, g.1 = true) :
    a.isActive id = true ∧ Core a (escalate a id t).2 := by
  have h₁ := h (a.isActive id, .policy) (by simp [escalate])
  have h₂ := of_decide_eq_true (h (decide (a.risk ≤ t ∧ t ≤ 3), .policy) (by simp [escalate]))
  exact ⟨h₁, rfl, rfl, rfl, h₂.1, fun _ => rfl, .inl rfl⟩

theorem life_qualify (a id) : Gated a id (qualify a id).1 ∧ Core a (qualify a id).2 :=
  ⟨gated_of (by simp [qualify]), by unfold qualify; core⟩

theorem life_sortition (env a id rs cs) : Gated a id (sortition env a id rs cs).1 ∧
    Core a (sortition env a id rs cs).2 :=
  ⟨gated_of (by simp [sortition, batchChecks]), core_sortition _ _ _ _ _⟩

theorem life_initial (env make a id) : Gated a id (initialSortition env make a id).1 ∧
    Core a (initialSortition env make a id).2 :=
  ⟨gated_of (by simp [initialSortition]), core_sortition env a id _ _⟩

theorem life_retry (env a id rs) : Gated a id (retrySortition env a id rs).1 ∧
    Core a (retrySortition env a id rs).2 :=
  ⟨gated_of (by simp [retrySortition, sortition, batchChecks]), core_sortition env a id _ _⟩

theorem life_consume (env a id ids b h p) : Gated a id (consumePulse env a id ids b h p).1 ∧
    Core a (consumePulse env a id ids b h p).2 :=
  ⟨gated_of (by simp [consumePulse]), by unfold consumePulse; core⟩

theorem life_begin (env a id e) : Gated a id (beginInvitations env a id e).1 ∧
    Core a (beginInvitations env a id e).2 := by
  unfold beginInvitations
  exact step_election fun x => ⟨gated_of (by simp), by unfold putElection; core⟩

theorem life_respond (env a id e b who y) : Gated a id (respond env a id e b who y).1 ∧
    Core a (respond env a id e b who y).2 := by
  unfold respond
  exact step_election fun x => ⟨gated_of (by simp), by unfold putElection; core⟩

theorem life_fail (env a id e) : Gated a id (failElection env a id e).1 ∧
    Core a (failElection env a id e).2 := by
  unfold failElection
  exact step_election fun x => ⟨gated_of (by simp), by dsimp only [putElection]; core⟩

theorem life_seal (env a id e) : Gated a id (sealRoster env a id e).1 ∧
    Core a (sealRoster env a id e).2 := by
  unfold sealRoster
  exact step_election fun x => ⟨gated_of (by simp), by dsimp only [putElection]; core⟩

theorem life_phase (env a id i t) : Gated a id (advancePhase env a id i t).1 ∧
    Core a (advancePhase env a id i t).2 := by
  unfold advancePhase
  exact step_body fun x => ⟨gated_of (by simp), by dsimp only [putBody]; core⟩

theorem life_absence (env a id i k who) : Gated a id (absence env a id i k who).1 ∧
    Core a (absence env a id i k who).2 := by
  unfold absence
  exact step_body fun x => ⟨gated_of (by simp), by dsimp only [putBody]; core⟩

theorem life_endorse (env a id i r who) : Gated a id (endorse env a id i r who).1 ∧
    Core a (endorse env a id i r who).2 := by
  unfold endorse
  exact step_body fun x => ⟨gated_of (by simp), by dsimp only [putBody]; core⟩

theorem life_failFinding (env a id i) : Gated a id (failFinding env a id i).1 ∧
    Core a (failFinding env a id i).2 := by
  unfold failFinding
  exact step_body fun x => ⟨gated_of (by simp), by dsimp only [putBody]; core⟩

end Iroha.Isi.Governance.Parliament
