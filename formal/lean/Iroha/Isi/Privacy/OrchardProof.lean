import Iroha.Isi.Privacy.OrchardAction

/-! Success for a complete action consists of the compact-state and signed verifier checks,
the exact directed bridge subprogram when present, and publication of all replay/root rows.
A successful spend consumes each nullifier permanently in the chosen namespace. -/
namespace Iroha.Isi.Privacy.Orchard

def LegResult (c : Native) (a : AccountId) (d : Nat) (t : Option Reserve.Transfer) (w out : World State) : Prop :=
  match t with
  | none => out = w
  | some tr => ∃ v, (Bridge.exec c.reserveHash a d tr).run ⟨w.ledger,w.authz,w.fam.bridge⟩ = .ok ((),v) ∧
      out = ⟨v.ledger,v.authz,{w.fam with bridge := v.fam}⟩

theorem leg_ok (c a d t) (w out : World State) (u : Unit) :
    (publicLeg c a d t).run w = .ok (u,out) ↔ LegResult c a d t w out := by
  cases u
  cases t with
  | none => simp [LegResult,publicLeg,eq_comm]
  | some tr =>
    simp only [LegResult,publicLeg,Prog.run_lift,bridgeLens]
    cases h : (Bridge.exec c.reserveHash a d tr).run ⟨w.ledger,w.authz,w.fam.bridge⟩ with
    | error => simp
    | ok x => obtain ⟨⟨⟩,v⟩ := x; simp [eq_comm]

def Result (k : Pools.Kind) (c : Native) (a : AccountId) (e : Envelope) (w out : World State) :=
  (∀ g ∈ checks k c a e w, g.1 = true) ∧ ∃ m,
    LegResult c a e.statementDigest (transfer k a e w.fam) {w with fam := charged c e w.fam} m ∧
    out = {m with fam.tables := updated k c e w.fam}

theorem success (k c a e) (w out : World State) :
    (exec k c a e).run w = .ok ((),out) ↔ Result k c a e w out := by
  unfold Result
  isi_ok [exec,checkAll_ok,leg_ok]

theorem leg_within (c a d t) : (publicLeg c a d t).Within Effects.transfers := by
  cases t with
  | none => exact .pure _
  | some tr => exact .lift bridgeLens (Bridge.effects_bounded _ _ _ _)

theorem within (k c a e) : (exec k c a e).Within Effects.transfers := by
  unfold exec
  effects [checkAll_within,leg_within]

theorem authority (h : (exec k c a e).run w = .ok ((),out)) :
    ∃ b src, w.fam.runtime.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.runtime.directIndex = some src.instructionIndex :=
  Submission.bound_source (((success ..).1 h).1
    (Submission.bound w.fam.runtime a e.ctx.intent (c.signedHash e),.unauthorized) (by simp [checks,Submission.preflight]))

theorem conservation (h : (exec k c a e).run w = .ok ((),out)) : out.ledger.supply = w.ledger.supply :=
  (within ..).supply_eq rfl rfl rfl h

theorem fresh (h : (exec k c a e).run w = .ok ((),out)) {n} (member : n ∈ e.statement.actions.map Action.nullifier) :
    w.fam.tables.spent (group k e.statement.pool) n = none ∧
    (out.fam.tables.spent (group k e.statement.pool) n).isSome = true := by
  obtain ⟨hv,m,_,rfl⟩ := (success ..).1 h
  have hs := hv ((e.statement.actions.map Action.nullifier).all
    (fun n => (w.fam.tables.spent (group k e.statement.pool) n).isNone),.alreadyExists) (by simp [checks])
  exact ⟨by simpa using List.all_eq_true.mp hs n member, by simp [updated,putRow,List.mem_map.mp member]⟩

theorem retained_and_live (h : (exec k c a e).run w = .ok ((),out)) :
    retained w.fam.tables (group k e.statement.pool) e.statement.anchorEpoch e.statement.anchor = true ∧
    w.fam.runtime.ctx.height ≤ e.statement.expiry := by
  have hv := ((success ..).1 h).1
  have hr := hv (e.statement.scope == (previous w.fam k e).reserve.scope &&
    retained w.fam.tables (group k e.statement.pool) e.statement.anchorEpoch e.statement.anchor,.policy) (by simp [checks])
  simp only [Bool.and_eq_true] at hr
  exact ⟨hr.2,of_decide_eq_true (hv (decide (w.fam.runtime.ctx.height ≤ e.statement.expiry),.policy) (by simp [checks]))⟩

theorem permanent (h : (exec k c a e).run w = .ok ((),out)) (g n) :
    (w.fam.tables.spent g n).isSome → (out.fam.tables.spent g n).isSome := by
  obtain ⟨_,m,_,rfl⟩ := (success ..).1 h
  intro old
  by_cases hg : g = group k e.statement.pool
  · subst g
    by_cases hn : ∃ x ∈ e.statement.actions, x.nullifier = n
    · simp [updated,putRow,hn]
    · simpa [updated,putRow,hn] using old
  · simpa [updated,putRow,hg] using old

inductive Reachable (start : World State) : World State → Prop
  | initial : Reachable start start
  | step : Reachable start w → (exec k c a e).run w = .ok ((),out) → Reachable start out

theorem retained_spent (r : Reachable start w) (g n) (old : (start.fam.tables.spent g n).isSome) :
    (w.fam.tables.spent g n).isSome := by
  induction r with
  | initial => exact old
  | step _ hs ih => exact permanent hs g n ih

theorem no_reuse (hs : (exec k c a e).run w = .ok ((),out)) (member : n ∈ e.statement.actions.map Action.nullifier)
    (r : Reachable out before) (same : group k' e'.statement.pool = group k e.statement.pool)
    (again : n ∈ e'.statement.actions.map Action.nullifier) :
    (exec k' c' a' e').run before ≠ .ok ((),after) := by
  intro h
  have spent := retained_spent r _ _ (fresh hs member).2
  have absent := (fresh h again).1
  rw [same] at absent
  simp [absent] at spent

end Iroha.Isi.Privacy.Orchard
