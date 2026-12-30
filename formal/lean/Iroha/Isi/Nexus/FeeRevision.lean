import Iroha.Isi.Nexus.FeeLifecycle

/-! Immutable revisions: staging and activation. Identifiers keep their canonical order as numeric
order. All validation failures are the same instruction error (`InvalidParameter`). -/

namespace Iroha.Isi.Nexus.Fee

/-- `windows(2).all(a < b)`. -/
def ascending : List Nat → Bool
  | a :: b :: t => decide (a < b) && ascending (b :: t)
  | _ => true

def distinct {α : Type} [DecidableEq α] : List α → Bool
  | [] => true
  | x :: t => !t.contains x && distinct t

def Selector.canonical : Selector → Bool
  | .native _ blank trimmed _ => trimmed && !blank
  | .multisig ops accounts => !ops.isEmpty && ascending ops && !accounts.isEmpty && ascending accounts
  | .contract _ _ _ es => !es.isEmpty && es.all (fun e => !e.2.1 && e.2.2) && ascending (es.map (·.1))
  | .ivm _ _ => true

def Budget.positive (b : Budget) : Bool :=
  b.perTx != 0 && b.perBlock != 0 && b.perProgram != 0 && b.perBeneficiary != 0

/-- `FeeSponsorProgramRevision::validate`. -/
def Revision.validate (r : Revision) : Bool :=
  r.number != 0 && !r.rules.isEmpty && r.rules.any (·.allow) && distinct (r.rules.map (·.id)) &&
  r.rules.all (fun u => !u.selectors.isEmpty && distinct u.selectors && u.selectors.all (·.canonical)) &&
  !r.budgets.isEmpty && ascending (r.budgets.map (·.asset.id)) &&
  r.budgets.all (fun b => b.positive && decide (b.perTx ≤ b.perBlock ∧ b.perBlock ≤ b.perProgram ∧
    b.perBeneficiary ≤ b.perProgram))

/-- Stateful part of `validate_fee_sponsor_revision` for one selector. -/
def Selector.live (w : W) : Selector → Bool
  | .native wire blank _ asset => !blank && w.fam.wires.contains wire &&
      asset.all (fun d => (w.ledger.spec d).isSome)
  | .contract _ addr code es => w.fam.contracts addr == some code && es.all (fun e => !e.2.1)
  | _ => true

def Budget.live (w : W) (b : Budget) : Bool :=
  (w.ledger.spec b.asset).isSome && w.fam.global b.asset && b.positive &&
    decide (b.perTx ≤ b.perBlock ∧ b.perTx ≤ b.perProgram ∧ b.perTx ≤ b.perBeneficiary ∧
      b.perBeneficiary ≤ b.perProgram)

def Revision.live (w : W) (r : Revision) : Bool :=
  r.validate && r.rules.all (fun u => u.selectors.all (·.live w)) && r.budgets.all (·.live w)

/-! ## Stage -/

def Stage.guards (w : W) (r : Revision) (p : Program) : Guards :=
  [(p.lifecycle != .closing && p.lifecycle != .closed, .policy),
   (p.staged.isNone && p.scheduled.isNone, .policy),
   ((w.fam.revisions.get (r.program, r.number)).isNone, .alreadyExists),
   (p.active.all (fun n => decide (n < r.number)), .policy),
   (r.live w, .malformed)]

def Stage.after (s : State) (r : Revision) (p : Program) : State :=
  { s with
    revisions := s.revisions.put (r.program, r.number) r
    programs := s.programs.put r.program { p with staged := some r.number } }

/-- `StageFeeSponsorProgramRevision`. -/
def Stage.exec (a : AccountId) (r : Revision) : Prog State Unit := do
  let w ← view
  require (manages w a r.program) .unauthorized
  let p ← expect (w.fam.programs.get r.program) .notFound
  checkAll (Stage.guards w r p)
  setFam (Stage.after w.fam r p)

theorem Stage.ok_iff (a : AccountId) (r : Revision) (w w' : W) :
    (Stage.exec a r).run w = .ok ((), w') ↔
    manages w a r.program = true ∧ ∃ p, w.fam.programs.get r.program = some p ∧
      (Stage.guards w r p).hold ∧ w' = { w with fam := Stage.after w.fam r p } := by
  isi_ok [Stage.exec, checkAll_ok]

theorem Stage.within (a : AccountId) (r : Revision) : (Stage.exec a r).Within Effects.tables := by
  unfold Stage.exec; effects [checkAll_within]

theorem Stage.authority {a r w w'} (h : (Stage.exec a r).run w = .ok ((), w')) :
    manages w a r.program = true := ((ok_iff ..).1 h).1

/-- A staged revision is larger than the active one, and it is new. -/
theorem Stage.monotone {a r w w'} (h : (Stage.exec a r).run w = .ok ((), w')) :
    w.fam.revisions.get (r.program, r.number) = none ∧
    ∃ p, w.fam.programs.get r.program = some p ∧ ∀ n, p.active = some n → n < r.number := by
  obtain ⟨_, p, hp, hg, _⟩ := (ok_iff ..).1 h
  refine ⟨Option.isNone_iff_eq_none.1 (hg.nth 2 rfl), p, hp, fun n hn => ?_⟩
  have := hg.nth 3 rfl
  simpa [hn] using this

/-- A recorded revision is never replaced by staging. -/
theorem Stage.immutable {a r w w'} (h : (Stage.exec a r).run w = .ok ((), w')) {k old}
    (hk : w.fam.revisions.get k = some old) : w'.fam.revisions.get k = some old := by
  have hn := (monotone h).1
  obtain ⟨_, p, _, _, rfl⟩ := (ok_iff ..).1 h
  have hne : (r.program, r.number) ≠ k := fun e => by rw [e, hk] at hn; cases hn
  simp [after, hne, hk]

/-- Every budget of a staged revision is positive and nested, on a registered global asset. -/
theorem Stage.budgets {a r w w'} (h : (Stage.exec a r).run w = .ok ((), w')) {b}
    (hb : b ∈ r.budgets) : b.perTx ≠ 0 ∧ b.perTx ≤ b.perBlock ∧ b.perBlock ≤ b.perProgram ∧
      b.perTx ≤ b.perBeneficiary ∧ b.perBeneficiary ≤ b.perProgram ∧
      (w.ledger.spec b.asset).isSome ∧ w.fam.global b.asset = true := by
  obtain ⟨_, p, _, hg, _⟩ := (ok_iff ..).1 h
  have hl := hg.nth 4 rfl
  simp only [Revision.live, Revision.validate, Bool.and_eq_true] at hl
  have h1 := List.all_eq_true.1 hl.2 b hb
  have h2 := List.all_eq_true.1 hl.1.1.2 b hb
  simp only [Budget.live, Budget.positive, Bool.and_eq_true, decide_eq_true_eq, bne_iff_ne] at h1 h2
  exact ⟨h2.1.1.1.1, h2.2.1, h2.2.2.1, h1.2.2.2.1, h2.2.2.2, h1.1.1.1, h1.1.1.2⟩

/-! ## Activate -/

/-- `fee_sponsor_revision_safe_activation_height`: past every live lease of an older revision. -/
def drain (p : ProgramId) (target height : Nat) :
    Table (ProgramId × AssetDefId × Nat) Alloc → Nat → Option Nat
  | [], h => some h
  | (_, r) :: t, h =>
    if r.program ≠ p ∨ target ≤ r.revision ∨ r.expires < height then drain p target height t h
    else if r.expires + 1 ≤ u64Max then drain p target height t (max h (r.expires + 1))
    else none

def State.safeHeight (s : State) (p : ProgramId) (target requested : Nat) : Option Nat :=
  drain p target s.height s.allocs (max requested s.height)

theorem drain_spec {p target height} : ∀ {t : Table (ProgramId × AssetDefId × Nat) Alloc} {h r},
    drain p target height t h = some r → h ≤ r ∧
      ∀ e ∈ t, e.2.program = p → e.2.revision < target → height ≤ e.2.expires → e.2.expires < r
  | [], h, r, hd => by cases hd; exact ⟨Nat.le_refl _, fun e he => by cases he⟩
  | (k, x) :: t, h, r, hd => by
    unfold drain at hd
    split at hd
    · rename_i hskip
      obtain ⟨h1, h2⟩ := drain_spec hd
      refine ⟨h1, fun e he hp ht hh => ?_⟩
      rcases List.mem_cons.1 he with rfl | he
      · simp only at hp ht hh
        rcases hskip with c | c | c
        · exact absurd hp c
        · omega
        · omega
      · exact h2 e he hp ht hh
    · split at hd
      · obtain ⟨h1, h2⟩ := drain_spec hd
        refine ⟨by omega, fun e he hp ht hh => ?_⟩
        rcases List.mem_cons.1 he with rfl | he
        · simp only; omega
        · exact h2 e he hp ht hh
      · cases hd

def State.balance (s : State) (p : ProgramId) (d : AssetDefId) : Nat := (s.vaults.get (p, d)).getD 0

def Budget.funded (s : State) (p : ProgramId) (b : Budget) : Bool :=
  match checkedAdd b.reserve b.perTx with
  | none => false
  | some m => decide (m ≤ s.balance p b.asset)

def Activate.guards (s : State) (p : ProgramId) (r : Revision) : Guards :=
  [(r.budgets.all (·.funded s p), .policy),
   (s.hasEnrollment p || (!r.enrolledOnly && s.routeDefaults.any (fun e => e.2 == p)), .policy)]

/-- The program once revision `n` becomes active at height `h`. -/
def Activate.next (s : State) (r : Program) (n h : Nat) : Program :=
  if h = s.height then { r with active := some n, staged := none, scheduled := none, lifecycle := .active }
  else { r with scheduled := some (n, h) }

/-- `ActivateFeeSponsorProgramRevision`. -/
def Activate.exec (a : AccountId) (p : ProgramId) (n requested : Nat) : Prog State Unit := do
  let w ← view
  require (manages w a p) .unauthorized
  let r ← expect (w.fam.programs.get p) .notFound
  require (r.staged == some n) .policy
  require (r.lifecycle != .closing && r.lifecycle != .closed) .policy
  let v ← expect (w.fam.revisions.get (p, n)) .notFound
  checkAll (Activate.guards w.fam p v)
  let h ← expect (w.fam.safeHeight p v.number requested) .policy
  setFam (w.fam.setProgram p (Activate.next w.fam r v.number h))

theorem Activate.ok_iff (a : AccountId) (p : ProgramId) (n requested : Nat) (w w' : W) :
    (Activate.exec a p n requested).run w = .ok ((), w') ↔
    manages w a p = true ∧ ∃ r, w.fam.programs.get p = some r ∧ r.staged = some n ∧
      (r.lifecycle != .closing) = true ∧ (r.lifecycle != .closed) = true ∧
      ∃ v, w.fam.revisions.get (p, n) = some v ∧ (Activate.guards w.fam p v).hold ∧
      ∃ h, w.fam.safeHeight p v.number requested = some h ∧
        w' = { w with fam := w.fam.setProgram p (Activate.next w.fam r v.number h) } := by
  isi_ok [Activate.exec, checkAll_ok]

theorem Activate.within (a : AccountId) (p : ProgramId) (n requested : Nat) :
    (Activate.exec a p n requested).Within Effects.tables := by
  unfold Activate.exec; effects [checkAll_within]

theorem Activate.authority {a p n q w w'} (h : (Activate.exec a p n q).run w = .ok ((), w')) :
    manages w a p = true := ((ok_iff ..).1 h).1

/-- Readiness: each budget's reserve plus one full transaction is in the vault. -/
theorem Activate.funded {a p n q w w'} (h : (Activate.exec a p n q).run w = .ok ((), w')) :
    ∃ v, w.fam.revisions.get (p, n) = some v ∧
      ∀ b ∈ v.budgets, b.reserve + b.perTx ≤ w.fam.balance p b.asset := by
  obtain ⟨_, _, _, _, _, _, v, hv, hg, _⟩ := (ok_iff ..).1 h
  refine ⟨v, hv, fun b hb => ?_⟩
  have := List.all_eq_true.1 (hg.nth 0 rfl) b hb
  unfold Budget.funded at this
  cases hc : checkedAdd b.reserve b.perTx with
  | none => rw [hc] at this; cases this
  | some m =>
    rw [hc] at this
    obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hc
    simpa using this

/-- The switch never happens while a lease of an older revision is live. -/
theorem Activate.drained {a p n q w w'} (h : (Activate.exec a p n q).run w = .ok ((), w')) :
    ∃ v, w.fam.revisions.get (p, n) = some v ∧ ∃ at_, w.fam.height ≤ at_ ∧ q ≤ at_ ∧
      (∃ r, w'.fam.programs.get p = some (Activate.next w.fam r v.number at_)) ∧
      ∀ e ∈ w.fam.allocs, e.2.program = p → e.2.revision < v.number →
        w.fam.height ≤ e.2.expires → e.2.expires < at_ := by
  obtain ⟨_, r, _, _, _, _, v, hv, _, k, hk, rfl⟩ := (ok_iff ..).1 h
  obtain ⟨h1, h2⟩ := drain_spec hk
  exact ⟨v, hv, k, by omega, by omega, ⟨r, by simp [State.setProgram]⟩, h2⟩

end Iroha.Isi.Nexus.Fee
