import Iroha.Isi.Soracloud.HfJoinParts

/-! # `JoinSoracloudHfSharedLease` -/

namespace Iroha.Isi.Soracloud.Hf.Join
open Hf

/-- The joiner's path after the elapsed window was settled. -/
def branch (a : AccountId) (x : Args) (s : State) (po : Option Pool) : Prog State Unit :=
  match po.filter (openNow · s.env.nowMs), getMember s.hf.members x.pool a with
  | some p, some m => if m.active = true then rebind a x p m else buyIn a x p (some m)
  | some p, none => buyIn a x p none
  | none, old => openWindow a x old

def Branch (a : AccountId) (x : Args) (s : State) (po : Option Pool) (w w' : W) : Prop :=
  match po.filter (openNow · s.env.nowMs), getMember s.hf.members x.pool a with
  | some p, some m => if m.active = true then Rebound a x p m w w' else BoughtIn a x p (some m) w w'
  | some p, none => BoughtIn a x p none w w'
  | none, old => Opened a x old w w'

theorem branch_ok (a x s po) (w w' : W) {u : Unit} :
    (branch a x s po).run w = .ok (u, w') ↔ Branch a x s po w w' := by
  unfold branch Branch
  split
  · split
    · exact rebind_ok ..
    · exact buyIn_ok ..
  · exact buyIn_ok ..
  · exact openWindow_ok ..

theorem branch_within (a x s po) : (branch a x s po).Within Effects.transfers := by
  unfold branch
  split
  · split
    · exact rebind_within _ _ _ _
    · exact buyIn_within _ _ _ _
  · exact buyIn_within _ _ _ _
  · exact openWindow_within _ _ _

/-- The source row a join writes first. -/
def sourceRow (s : State) (x : Args) : Source :=
  match s.hf.sources x.source with
  | some r => { r with updatedAt := s.env.nowMs }
  | none => ⟨x.source, s.env.nowMs, s.env.nowMs⟩

/-- A queued window is about to be reconciled, which consumes one more sequence. -/
def reconciles (s : State) (po : Option Pool) : Bool :=
  match po with
  | some p => decide (p.expires ≤ s.env.nowMs) && p.status != .expired && p.queued.isSome
  | none => false

/-- Settle the elapsed window of an existing pool. -/
def settled (s : State) (x : Args) (po : Option Pool) : Option (State × Option Pool) :=
  match po with
  | none => some (s, none)
  | some p => (settle s p (sourceRow s x)).map fun r => (r.1, some r.2)

def preOk (s : State) (x : Args) : Bool :=
  (match s.hf.pools x.pool with | some p => p.asset == x.asset | none => true) &&
  (addMax maxU64 s.seq (if reconciles s (s.hf.pools x.pool) then 2 else 1)).isSome &&
  (sourceRow s x).valid

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.fmtOk && decide (0 < x.term) && decide (0 < x.fee)) .malformed
  require (x.signed a) .verification
  let w ← view
  require (preOk w.fam x) .policy
  let q ← expect (settled (w.fam.putSource (sourceRow w.fam x)) x (w.fam.hf.pools x.pool)) .policy
  setFam q.1
  branch a x q.1 q.2

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ 0 < x.term ∧ 0 < x.fee ∧ x.signed a = true ∧
  preOk w.fam x = true ∧
  ∃ q, settled (w.fam.putSource (sourceRow w.fam x)) x (w.fam.hf.pools x.pool) = some q ∧
  Branch a x q.1 q.2 { w with fam := q.1 } w'

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, branch_ok]

theorem within (a x) : (exec a x).Within Effects.transfers := by
  unfold exec; effects [branch_within]

theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.2.2.1⟩

/-- A join only moves value: no definition total changes. -/
theorem conservation {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within a x).supply_eq rfl rfl rfl h

/-- The refunds of a join plan sum exactly to the joiner's fee, and the fee never exceeds the base
fee while the remaining time is within the term. -/
theorem plan_exact {s : State} {x : Args} {p : Pool} {sp : NumericSpec} {fee : Nat}
    {l : List (Member × Nat)}
    (h : joinPlan s x p sp = some (fee, l)) (hc : 0 < count s.hf.members x.pool) :
    (l.map (·.2)).sum = fee ∧ (fee = 0 ∨ l.map (·.1) = ordered s.hf.members x.pool) ∧
      (p.expires - s.env.nowMs ≤ x.term → fee ≤ x.fee) := by
  unfold joinPlan at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq,
    Prod.mk.injEq] at h
  obtain ⟨rem, hr, fee', hf, rs, hrs, rfl, rfl⟩ := h
  have hlen : (ordered s.hf.members x.pool).length = count s.hf.members x.pool := ordered_length _ _
  have hle : fee' ≤ rem := by
    obtain ⟨hp, _, hm⟩ := rounded_spec hf
    exact Nat.le_trans (Nat.le_mul_of_pos_right _ hp) hm
  unfold plannedRefunds at hrs
  refine ⟨?_, ?_, fun ht => Nat.le_trans hle (prorate_le hr ht)⟩
  · split at hrs
    · rename_i hz
      cases hrs
      simp only [List.zip_nil_right, List.map_nil, List.sum_nil]
      rcases hz with hz | hz
      · omega
      · exact hz.symm
    · obtain ⟨h1, h2, _⟩ := refunds_exact hrs
      rw [List.map_snd_zip]
      · exact h1
      · exact Nat.le_of_eq h2
  · split at hrs
    · rename_i hz
      rcases hz with hz | hz
      · omega
      · exact Or.inl hz
    · obtain ⟨_, h2, _⟩ := refunds_exact hrs
      exact Or.inr (List.map_fst_zip (Nat.le_of_eq h2.symm))

/-- The settlement asset admits the fee and every refund of a join plan, whatever its precision. -/
theorem plan_admitted {s : State} {x : Args} {p : Pool} {sp : NumericSpec} {fee : Nat}
    {l : List (Member × Nat)} (h : joinPlan s x p sp = some (fee, l)) :
    sp.admits fee = true ∧ ∀ y ∈ l, sp.admits y.2 = true := by
  unfold joinPlan at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq,
    Prod.mk.injEq] at h
  obtain ⟨rem, _, fee', hf, rs, hrs, rfl, rfl⟩ := h
  refine ⟨admits_share (fee := x.fee) ?_, fun y hy => admits_share (fee := x.fee) ?_⟩
  · rw [(rounded_spec hf).2.1]; exact roundDown_dvd _ _ _
  · have hy := (List.of_mem_zip (b := y.2) hy).2
    unfold plannedRefunds at hrs
    split at hrs
    · cases hrs; cases hy
    · exact (refunds_exact hrs).2.2 _ hy

end Iroha.Isi.Soracloud.Hf.Join
