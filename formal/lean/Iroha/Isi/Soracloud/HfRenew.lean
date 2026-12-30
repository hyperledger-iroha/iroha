import Iroha.Isi.Soracloud.HfLeave

/-! # `RenewSoracloudHfSharedLease` -/

namespace Iroha.Isi.Soracloud.Hf.Renew
open Hf

/-! ## Sponsoring the next window of an open pool -/

def sponsorRow (m : Member) (now paid fee : Nat) : Member :=
  { m with updatedAt := now, paid := paid, lastCharge := fee }

def queuedWindow (p : Pool) (x : Args) (a : AccountId) (now : Nat) : Queued :=
  { sponsor := a, asset := x.asset, fee := x.fee, sponsoredAt := now, started := p.expires
    expires := min (p.expires + x.term) maxU64, service := x.service, apartment := x.apartment }

def sponsoredPool (p : Pool) (x : Args) (a : AccountId) (now : Nat) : Pool :=
  { p with queued := some (queuedWindow p x a now) }

def sponsored (s v : State) (a : AccountId) (x : Args) (p : Pool) (src : Source) (m : Member)
    (paid n : Nat) : State :=
  (((v.putSource { src with updatedAt := s.env.nowMs }).putMember
    (sponsorRow m s.env.nowMs paid x.fee)).putPool (sponsoredPool p x a s.env.nowMs)).logHf
    ⟨n, .renew, p.id, a, s.env.nowMs, p.members, x.fee⟩

def sponsor (a : AccountId) (x : Args) (p : Pool) (src : Source) : Prog State Unit := do
  let w ← view
  require p.queued.isNone .policy
  let m ← expect (getMember w.fam.hf.members x.pool a) .notFound
  require m.active .policy
  require ({ src with updatedAt := w.fam.env.nowMs } : Source).valid .malformed
  let fp ← expect w.fam.env.feePolicy .policy
  pay a x.asset x.fee fp.2
  let v ← view
  let paid ← expect (checkedAdd m.paid x.fee) .arithmetic
  require (sponsorRow m w.fam.env.nowMs paid x.fee).valid .malformed
  require (sponsoredPool p x a w.fam.env.nowMs).valid .malformed
  let n ← expect v.fam.next .policy
  setFam (sponsored w.fam v.fam a x p src m paid n)

def Sponsored (a : AccountId) (x : Args) (p : Pool) (src : Source) (w w' : W) : Prop :=
  p.queued.isNone = true ∧ ∃ m, getMember w.fam.hf.members x.pool a = some m ∧ m.active = true ∧
  ({ src with updatedAt := w.fam.env.nowMs } : Source).valid = true ∧
  ∃ fp, w.fam.env.feePolicy = some fp ∧ ∃ v, Paid a x.asset x.fee fp.2 w v ∧
  ∃ paid, checkedAdd m.paid x.fee = some paid ∧
  (sponsorRow m w.fam.env.nowMs paid x.fee).valid = true ∧
  (sponsoredPool p x a w.fam.env.nowMs).valid = true ∧ ∃ n, v.fam.next = some n ∧
  w' = { v with fam := sponsored w.fam v.fam a x p src m paid n }

theorem sponsor_ok (a x p src) (w w' : W) {u : Unit} :
    (sponsor a x p src).run w = .ok (u, w') ↔ Sponsored a x p src w w' := by
  isi_ok [sponsor, Sponsored, pay_ok]

/-! ## Restarting a pool without an open window -/

def restartedPool (p : Pool) (x : Args) (now : Nat) : Pool :=
  { p with asset := x.asset, fee := x.fee, started := now, expires := min (now + x.term) maxU64
           members := 1, status := .active, queued := none }

def restarted (s v : State) (a : AccountId) (x : Args) (p : Pool) (old : Option Member)
    (paid n : Nat) : State :=
  opened v a .renew (openedRow old a x s.env.nowMs paid) (restartedPool p x s.env.nowMs) x.fee n

def restart (a : AccountId) (x : Args) (p : Pool) (src : Source) : Prog State Unit := do
  let w ← view
  let old := getMember w.fam.hf.members x.pool a
  let s ← expect (expireMembers w.fam p.id none w.fam.env.nowMs) .policy
  require ({ src with updatedAt := w.fam.env.nowMs } : Source).valid .malformed
  setFam (s.putSource { src with updatedAt := w.fam.env.nowMs })
  let fp ← expect w.fam.env.feePolicy .policy
  pay a x.asset x.fee fp.2
  let v ← view
  require (restartedPool p x w.fam.env.nowMs).valid .malformed
  let paid ← expect (checkedAdd ((old.map (·.paid)).getD 0) x.fee) .arithmetic
  require (openedRow old a x w.fam.env.nowMs paid).valid .malformed
  let n ← expect v.fam.next .policy
  setFam (restarted w.fam v.fam a x p old paid n)

def Restarted (a : AccountId) (x : Args) (p : Pool) (src : Source) (w w' : W) : Prop :=
  ∃ s, expireMembers w.fam p.id none w.fam.env.nowMs = some s ∧
  ({ src with updatedAt := w.fam.env.nowMs } : Source).valid = true ∧
  ∃ fp, w.fam.env.feePolicy = some fp ∧
  ∃ v, Paid a x.asset x.fee fp.2
    { w with fam := s.putSource { src with updatedAt := w.fam.env.nowMs } } v ∧
  (restartedPool p x w.fam.env.nowMs).valid = true ∧
  ∃ paid, checkedAdd (((getMember w.fam.hf.members x.pool a).map (·.paid)).getD 0) x.fee = some paid ∧
  (openedRow (getMember w.fam.hf.members x.pool a) a x w.fam.env.nowMs paid).valid = true ∧
  ∃ n, v.fam.next = some n ∧
  w' = { v with fam := restarted w.fam v.fam a x p (getMember w.fam.hf.members x.pool a) paid n }

theorem restart_ok (a x p src) (w w' : W) {u : Unit} :
    (restart a x p src).run w = .ok (u, w') ↔ Restarted a x p src w w' := by
  isi_ok [restart, Restarted, pay_ok]

theorem sponsor_within (a x p s) : (sponsor a x p s).Within Effects.transfers := by
  unfold sponsor; effects [pay_within]
theorem restart_within (a x p s) : (restart a x p s).Within Effects.transfers := by
  unfold restart; effects [pay_within]

/-! ## The instruction -/

def branch (a : AccountId) (x : Args) (now : Nat) (p : Pool) (src : Source) : Prog State Unit :=
  if openNow p now then sponsor a x p src else restart a x p src

def Branch (a : AccountId) (x : Args) (now : Nat) (p : Pool) (src : Source) (w w' : W) : Prop :=
  if openNow p now then Sponsored a x p src w w' else Restarted a x p src w w'

theorem branch_ok (a x now p src) (w w' : W) {u : Unit} :
    (branch a x now p src).run w = .ok (u, w') ↔ Branch a x now p src w w' := by
  unfold branch Branch
  split
  · exact sponsor_ok ..
  · exact restart_ok ..

theorem branch_within (a x now p s) : (branch a x now p s).Within Effects.transfers := by
  unfold branch
  split
  · exact sponsor_within _ _ _ _
  · exact restart_within _ _ _ _

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.fmtOk && decide (0 < x.term) && decide (0 < x.fee)) .malformed
  require (x.signed a) .verification
  let w ← view
  let src ← expect (w.fam.hf.sources x.source) .notFound
  let p ← expect (w.fam.hf.pools x.pool) .notFound
  require (p.asset == x.asset) .policy
  let q ← expect (settle w.fam p src) .policy
  setFam q.1
  branch a x q.1.env.nowMs q.2 src

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ 0 < x.term ∧ 0 < x.fee ∧ x.signed a = true ∧
  ∃ src, w.fam.hf.sources x.source = some src ∧ ∃ p, w.fam.hf.pools x.pool = some p ∧
  p.asset = x.asset ∧ ∃ q, settle w.fam p src = some q ∧
  Branch a x q.1.env.nowMs q.2 src { w with fam := q.1 } w'

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, branch_ok]
theorem within (a x) : (exec a x).Within Effects.transfers := by
  unfold exec; effects [branch_within]
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.2.2.1⟩
theorem conservation {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within a x).supply_eq rfl rfl rfl h

end Iroha.Isi.Soracloud.Hf.Renew
