import Iroha.Isi.Soracloud.HfRefund

/-! # The three outcomes of joining a shared lease -/

namespace Iroha.Isi.Soracloud.Hf

structure Args where
  source : Nat
  pool : Nat
  service : Nat
  apartment : Option Nat
  term : Nat
  asset : AssetDefId
  fee : Nat
  signed : AccountId → Bool
  /-- Repository, revision and digest formats. -/
  fmtOk : Bool

/-- A pool whose window is open now. -/
def openNow (p : Pool) (now : Nat) : Bool := p.status == .active && decide (now < p.expires)

/-! ## Already an active member: add bindings, free of charge -/

def reboundRow (m : Member) (x : Args) (now : Nat) : Member :=
  { bindTargets m x.service x.apartment with updatedAt := now, lastCharge := 0 }

def rebound (s : State) (a : AccountId) (x : Args) (p : Pool) (m : Member) (n : Nat) : State :=
  (s.putMember (reboundRow m x s.env.nowMs)).logHf ⟨n, .join, x.pool, a, s.env.nowMs, p.members, 0⟩

def rebind (a : AccountId) (x : Args) (p : Pool) (m : Member) : Prog State Unit := do
  let w ← view
  require (p.fee == x.fee) .policy
  require (reboundRow m x w.fam.env.nowMs).valid .malformed
  let n ← expect w.fam.next .policy
  setFam (rebound w.fam a x p m n)

def Rebound (a : AccountId) (x : Args) (p : Pool) (m : Member) (w w' : W) : Prop :=
  p.fee = x.fee ∧ (reboundRow m x w.fam.env.nowMs).valid = true ∧ ∃ n, w.fam.next = some n ∧
  w' = { w with fam := rebound w.fam a x p m n }

theorem rebind_ok (a x p m) (w w' : W) {u : Unit} :
    (rebind a x p m).run w = .ok (u, w') ↔ Rebound a x p m w w' := by
  isi_ok [rebind, Rebound]

/-! ## Joining an open window: pay the prorated share to the members -/

def freshMember (a : AccountId) (x : Args) (now : Nat) : Member :=
  { pool := x.pool, source := x.source, account := a, active := false, joinedAt := now
    updatedAt := now, paid := 0, refunded := 0, lastCharge := 0, services := [], apartments := [] }

def joinedRow (m : Member) (x : Args) (now paid fee : Nat) : Member :=
  bindTargets { m with active := true, joinedAt := now, updatedAt := now, paid := paid
                       lastCharge := fee } x.service x.apartment

/-- Nothing is distributed without members or without a fee. -/
def plannedRefunds (fee n s : Nat) : Option (List Nat) :=
  if n = 0 ∨ fee = 0 then some [] else refunds fee n s

/-- The joiner's fee and its refund list, in shares that the settlement asset can move. -/
def joinPlan (s : State) (x : Args) (p : Pool) (sp : NumericSpec) :
    Option (Nat × List (Member × Nat)) := do
  let es := ordered s.hf.members x.pool
  let remaining ← prorate x.fee (p.expires - s.env.nowMs) x.term (feeScale sp x.fee)
  let fee ← perMember remaining (es.length + 1) (feeScale sp x.fee)
  let rs ← plannedRefunds fee es.length (feeScale sp x.fee)
  return (fee, es.zip rs)

def joinedPool (s : State) (x : Args) (p : Pool) : Pool :=
  { p with members := min (count s.hf.members x.pool + 1) maxU32 }

def joined (s : State) (a : AccountId) (m' : Member) (p' : Pool) (fee n : Nat) : State :=
  ((s.putMember m').putPool p').logHf ⟨n, .join, p'.id, a, s.env.nowMs, p'.members, fee⟩

/-- The joiner's new row, from its previous row if it has one. -/
def newRow (s : State) (a : AccountId) (x : Args) (old : Option Member) (paid fee : Nat) : Member :=
  joinedRow (old.getD (freshMember a x s.env.nowMs)) x s.env.nowMs paid fee

def buyIn (a : AccountId) (x : Args) (p : Pool) (old : Option Member) : Prog State Unit := do
  let w ← view
  require (p.fee == x.fee) .policy
  let sp ← expect (w.ledger.spec x.asset) .notFound
  let plan ← expect (joinPlan w.fam x p sp) .arithmetic
  refundAll a x.asset plan.2
  let v ← view
  let paid ← expect (checkedAdd (old.getD (freshMember a x w.fam.env.nowMs)).paid plan.1) .arithmetic
  require (newRow w.fam a x old paid plan.1).valid .malformed
  require (joinedPool w.fam x p).valid .malformed
  let n ← expect v.fam.next .policy
  setFam (joined v.fam a (newRow w.fam a x old paid plan.1) (joinedPool w.fam x p) plan.1 n)

def BoughtIn (a : AccountId) (x : Args) (p : Pool) (old : Option Member) (w w' : W) : Prop :=
  p.fee = x.fee ∧ ∃ sp, w.ledger.spec x.asset = some sp ∧
  ∃ plan, joinPlan w.fam x p sp = some plan ∧ ∃ v, Refunded a x.asset plan.2 w v ∧
  ∃ paid, checkedAdd (old.getD (freshMember a x w.fam.env.nowMs)).paid plan.1 = some paid ∧
  (newRow w.fam a x old paid plan.1).valid = true ∧ (joinedPool w.fam x p).valid = true ∧
  ∃ n, v.fam.next = some n ∧
  w' = { v with fam := joined v.fam a (newRow w.fam a x old paid plan.1) (joinedPool w.fam x p) plan.1 n }

theorem buyIn_ok (a x p old) (w w' : W) {u : Unit} :
    (buyIn a x p old).run w = .ok (u, w') ↔ BoughtIn a x p old w w' := by
  isi_ok [buyIn, BoughtIn, refundAll_ok]

/-! ## No open window: pay the full fee to the fee sink and start one -/

def openedRow (old : Option Member) (a : AccountId) (x : Args) (now paid : Nat) : Member :=
  bindTargets { pool := x.pool, source := x.source, account := a, active := true, joinedAt := now
                updatedAt := now, paid := paid, refunded := (old.map (·.refunded)).getD 0
                lastCharge := x.fee, services := [], apartments := [] } x.service x.apartment

def openedPool (x : Args) (now : Nat) : Pool :=
  { id := x.pool, source := x.source, asset := x.asset, fee := x.fee, term := x.term, started := now
    expires := min (now + x.term) maxU64, members := 1, status := .active, queued := none }

def opened (s : State) (a : AccountId) (act : HfAction) (m : Member) (p : Pool) (fee n : Nat) : State :=
  ((s.putPool p).putMember m).logHf ⟨n, act, p.id, a, s.env.nowMs, 1, fee⟩

def openedState (s v : State) (a : AccountId) (x : Args) (old : Option Member) (paid n : Nat) : State :=
  opened v a .createWindow (openedRow old a x s.env.nowMs paid) (openedPool x s.env.nowMs) x.fee n

def openWindow (a : AccountId) (x : Args) (old : Option Member) : Prog State Unit := do
  let w ← view
  let fp ← expect w.fam.env.feePolicy .policy
  pay a x.asset x.fee fp.2
  let v ← view
  let paid ← expect (checkedAdd ((old.map (·.paid)).getD 0) x.fee) .arithmetic
  require (openedPool x w.fam.env.nowMs).valid .malformed
  require (openedRow old a x w.fam.env.nowMs paid).valid .malformed
  let n ← expect v.fam.next .policy
  setFam (openedState w.fam v.fam a x old paid n)

def Opened (a : AccountId) (x : Args) (old : Option Member) (w w' : W) : Prop :=
  ∃ fp, w.fam.env.feePolicy = some fp ∧ ∃ v, Paid a x.asset x.fee fp.2 w v ∧
  ∃ paid, checkedAdd ((old.map (·.paid)).getD 0) x.fee = some paid ∧
  (openedPool x w.fam.env.nowMs).valid = true ∧
  (openedRow old a x w.fam.env.nowMs paid).valid = true ∧ ∃ n, v.fam.next = some n ∧
  w' = { v with fam := openedState w.fam v.fam a x old paid n }

theorem openWindow_ok (a x old) (w w' : W) {u : Unit} :
    (openWindow a x old).run w = .ok (u, w') ↔ Opened a x old w w' := by
  isi_ok [openWindow, Opened, pay_ok]

theorem rebind_within (a x p m) : (rebind a x p m).Within Effects.transfers := by
  unfold rebind; effects
theorem buyIn_within (a x p o) : (buyIn a x p o).Within Effects.transfers := by
  unfold buyIn; effects [refundAll_within]
theorem openWindow_within (a x o) : (openWindow a x o).Within Effects.transfers := by
  unfold openWindow; effects [pay_within]

end Iroha.Isi.Soracloud.Hf
