import Iroha.Isi.Governance.EconomicPlan

/-! Replay precedes the qualification gate. All cash movements precede publication. -/

namespace Iroha.Isi.Governance.Economic

def allowed : Effects :=
  { fam := true, moves := true, mints := true, burns := true, registers := true }

def settle : List Change → Prog State Unit
  | [] => pure ()
  | leg :: rest => do
    ledger leg.event
    settle rest

theorem settle_ok (cs : List Change) (w w' : World State) (u : Unit) :
    (settle cs).run w = .ok (u, w') ↔
      ∃ l, replay (cs.map Change.event) w.ledger = .ok l ∧ w' = { w with ledger := l } := by
  induction cs generalizing w with
  | nil =>
    simp only [settle, List.map_nil, replay, pure_ok_iff, true_and, Except.ok.injEq, exists_eq_left']
  | cons c cs ih =>
    simp only [settle, bind_ok_iff, ledger_ok_iff, List.map_cons]
    constructor
    · rintro ⟨_, _, ⟨l, hl, rfl⟩, hr⟩
      obtain ⟨l', hl', rfl⟩ := (ih _).1 hr
      exact ⟨l', by rw [replay, hl]; exact hl', rfl⟩
    · rintro ⟨l', h, rfl⟩
      obtain ⟨l, hl, hl'⟩ := replay_cons_ok h
      exact ⟨(), _, ⟨l, hl, rfl⟩, (ih _).2 ⟨l', hl', rfl⟩⟩

theorem settle_within (cs : List Change) : (settle cs).Within allowed := by
  induction cs with
  | nil => exact Prog.Within.pure _
  | cons c cs ih =>
    exact Prog.Within.bind (Prog.Within.ledger c.event (by cases c <;> rfl)) (fun _ => ih)

def framed (e : Env) (r : Request) : Bool :=
  e.global && e.selectedModule && e.installedStorage && !e.protocol r.signer &&
    (e.canonical r).any (fun n => decide (0 < n ∧ n ≤ 32768)) &&
    r.facility != 0 && r.mandate != 0 && r.business != 0 && (r.operation != 0 && e.receiptReadable r.operation)

def fresh (e : Env) (r : Request) (w : World State) : Prog State Unit := do
  require e.qualification.isSome .unauthorized
  require (actor e r w.fam) .unauthorized
  let d ← expect (prepare e r w) .policy
  require (e.encodable r (publish r w.fam d)) .malformed
  settle d.changes
  let after ← view
  require (d.balanced after.ledger) .policy
  setFam (publish r w.fam d)

def execute (e : Env) (r : Request) : Prog State Unit :=
  .view fun w =>
    if framed e r then
      match w.fam.receipts r.operation with
      | some prior => require (prior == r) .alreadyExists
      | none => fresh e r w
    else fail .invalidParameter

def Fresh (e : Env) (r : Request) (w w' : World State) : Prop :=
  e.qualification.isSome = true ∧ actor e r w.fam = true ∧
  ∃ d l, prepare e r w = some d ∧ e.encodable r (publish r w.fam d) = true ∧
    replay (d.changes.map Change.event) w.ledger = .ok l ∧ d.balanced l = true ∧
    w' = ⟨l, w.authz, publish r w.fam d⟩

def Accepted (e : Env) (r : Request) (w w' : World State) : Prop :=
  framed e r = true ∧
    match w.fam.receipts r.operation with
    | some prior => prior = r ∧ w' = w
    | none => Fresh e r w w'

theorem fresh_ok (e : Env) (r : Request) (w w' : World State) :
    (fresh e r w).run w = .ok ((), w') ↔ Fresh e r w w' := by
  simp only [fresh, bind_ok_iff, require_ok_iff, expect_ok_iff, settle_ok, view_ok_iff, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨hq, rfl⟩, _, _, ⟨ha, rfl⟩, d, _, ⟨hd, rfl⟩, _, _, ⟨he, rfl⟩,
      _, _, ⟨l, hl, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨hb, rfl⟩, rfl⟩
    exact ⟨hq, ha, d, l, hd, he, hl, hb, rfl⟩
  · rintro ⟨hq, ha, d, l, hd, he, hl, hb, rfl⟩
    exact ⟨(), _, ⟨hq, rfl⟩, (), _, ⟨ha, rfl⟩, d, _, ⟨hd, rfl⟩, (), _, ⟨he, rfl⟩,
      (), _, ⟨l, hl, rfl⟩, _, _, ⟨rfl, rfl⟩, (), _, ⟨hb, rfl⟩, rfl⟩

theorem ok_iff (e : Env) (r : Request) (w w' : World State) :
    (execute e r).run w = .ok ((), w') ↔ Accepted e r w w' := by
  simp only [execute, Prog.run, Accepted]
  cases hf : framed e r with
  | false => simp only [Bool.false_eq_true, if_false, fail_ok_iff, false_and]
  | true =>
    simp only [if_true, true_and]
    cases w.fam.receipts r.operation with
    | none => exact fresh_ok ..
    | some old => simp only [require_ok_iff, beq_iff_eq]

theorem within (e : Env) (r : Request) : (execute e r).Within allowed := by
  intro w
  split
  · dsimp only
    split
    · exact Prog.Within.require _ _
    · unfold fresh
      effects [settle_within]
  · exact Prog.Within.fail _

def Authorized (e : Env) (r : Request) (s : State) : Prop :=
  e.global = true ∧ e.selectedModule = true ∧ e.installedStorage = true ∧
    e.protocol r.signer = false ∧
    (s.receipts r.operation = some r ∨
      (s.receipts r.operation = none ∧ e.qualification.isSome = true ∧ actor e r s = true))

theorem authority {e r w w'} (h : (execute e r).run w = .ok ((), w')) :
    Authorized e r w.fam := by
  obtain ⟨hf, hs⟩ := (ok_iff ..).1 h
  simp only [framed, Bool.and_eq_true, Bool.not_eq_true'] at hf
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨hg, hm⟩, ht⟩, hp⟩, _⟩, _⟩, _⟩, _⟩, _⟩ := hf
  refine ⟨hg, hm, ht, hp, ?_⟩
  cases hr : w.fam.receipts r.operation with
  | some prior =>
    rw [hr] at hs
    exact Or.inl (congrArg some hs.1)
  | none =>
    rw [hr] at hs
    exact Or.inr ⟨rfl, hs.1, hs.2.1⟩

def Recorded (r : Request) (w w' : World State) : Prop :=
  w'.authz = w.authz ∧ w'.fam.mandates = w.fam.mandates ∧
    w'.fam.receipts r.operation = some r ∧
    (∀ id, id ≠ r.operation → w'.fam.receipts id = w.fam.receipts id) ∧
    ((w.fam.receipts r.operation).isSome = true → w' = w)

theorem recorded {e r w w'} (h : (execute e r).run w = .ok ((), w')) : Recorded r w w' := by
  have hs := ((ok_iff ..).1 h).2
  cases hr : w.fam.receipts r.operation with
  | some prior =>
    rw [hr] at hs
    obtain ⟨rfl, rfl⟩ := hs
    exact ⟨rfl, rfl, hr, fun _ _ => rfl, fun _ => rfl⟩
  | none =>
    rw [hr] at hs
    obtain ⟨_, _, d, l, _, _, _, _, rfl⟩ := hs
    exact ⟨rfl, rfl, put_same .., fun _ hne => put_ne _ _ hne, by simp [hr]⟩

/-- With no independently qualified ballot this instruction cannot change even one row. -/
theorem unqualified {e r w w'} (h : (execute e r).run w = .ok ((), w'))
    (absent : e.qualification = none) : w.fam.receipts r.operation = some r ∧ w' = w := by
  rcases (authority h).2.2.2.2 with old | ⟨_, present, _⟩
  · exact ⟨old, (recorded h).2.2.2.2 (by simp [old])⟩
  · simp [absent] at present

end Iroha.Isi.Governance.Economic
