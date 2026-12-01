import Iroha.Isi.Nexus.FeeRevision
import Iroha.Isi.Nexus.FeePaid

/-! Funding and withdrawing a program vault. A vault row is the program's claim on the pooled
custody balance; both instructions move exactly the amount by which the row changes. -/

namespace Iroha.Isi.Nexus.Fee

/-- `locked_fee_sponsor_vault_capacity`: unspent amount of every unexpired allocation. -/
def lockedRows (s : State) (p : ProgramId) (d : AssetDefId) :
    Table (ProgramId × AssetDefId × Nat) Alloc → Nat → Option Nat
  | [], acc => some acc
  | (_, r) :: t, acc =>
    if r.program ≠ p ∨ r.asset ≠ d ∨ r.expires < s.height then lockedRows s p d t acc
    else match checkedSub r.amount (max (s.executed r.lease) (s.settled r.lease)) with
      | none => none
      | some rem => match checkedAdd acc rem with
        | none => none
        | some acc' => lockedRows s p d t acc'

def State.locked (s : State) (p : ProgramId) (d : AssetDefId) : Option Nat :=
  lockedRows s p d s.allocs 0

def custodyKey (c : AccountId) (d : AssetDefId) : AssetKey := ⟨c, d, .global⟩

def State.setVault (s : State) (p : ProgramId) (d : AssetDefId) (q : Nat) : State :=
  { s with vaults := s.vaults.put (p, d) q }

/-! ## Fund -/

def Fund.source (s : State) (p : ProgramId) (d : AssetDefId) : AssetKey := ⟨p.sponsor, d, s.scope d⟩

/-- The transfer into custody: the sponsor's genesis bootstrap, or an ordinary user transfer. -/
def Fund.transfer (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat)
    (c : AccountId) : Prog State Unit := do
  let w ← view
  require (w.fam.genesis || spends w a (Fund.source w.fam p d)) .unauthorized
  pay K (if w.fam.genesis then .genesis a else .user a) (Fund.source w.fam p d) (custodyKey c d) q

def Fund.guards (w : W) (r : Program) (d : AssetDefId) : Guards :=
  [(r.lifecycle != .closing && r.lifecycle != .closed, .policy),
   ((w.ledger.spec d).isSome, .notFound), (w.fam.global d, .policy)]

/-- `FundFeeSponsorProgram`. -/
def Fund.exec (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat) :
    Prog State Unit := do
  let w ← view
  checkAll [(manages w a p, .unauthorized), (q != 0, .malformed)]
  let r ← expect (w.fam.programs.get p) .notFound
  checkAll (Fund.guards w r d)
  let c ← expect w.fam.custody .policy
  require (w.ledger.account c) .notFound
  Fund.transfer K a p d q c
  let m ← view
  let b ← expect (checkedAdd (m.fam.balance p d) q) .arithmetic
  setFam (m.fam.setVault p d b)

/-- The payment a successful funding makes. -/
def Fund.Moved (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat)
    (c : AccountId) (w : W) (l : Ledger) (t : Nat) : Prop :=
  (w.fam.genesis || spends w a (Fund.source w.fam p d)) = true ∧
    Paid K (if w.fam.genesis then .genesis a else .user a) (Fund.source w.fam p d)
      (custodyKey c d) q w.ledger w.fam.assetTables l t

theorem Fund.transfer_ok {K a p d q c} {w w' : W} {u : Unit} :
    (Fund.transfer K a p d q c).run w = .ok (u, w') ↔ ∃ l t, Fund.Moved K a p d q c w l t ∧
      w' = { w with ledger := l, fam := (w.fam.withAssets t) } := by
  unfold Fund.transfer Fund.Moved
  simp only [bind_ok_iff, view_ok_iff, require_ok_iff, pay_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hs, rfl⟩, l, t, hp, rfl⟩; exact ⟨l, t, ⟨hs, hp⟩, rfl⟩
  · rintro ⟨l, t, ⟨hs, hp⟩, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hs, rfl⟩, l, t, hp, rfl⟩

theorem Fund.ok_iff (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat)
    (w w' : W) : (Fund.exec K a p d q).run w = .ok ((), w') ↔
    Guards.hold [(manages w a p, .unauthorized), (q != 0, .malformed)] ∧
    ∃ r, w.fam.programs.get p = some r ∧ (Fund.guards w r d).hold ∧
    ∃ c, w.fam.custody = some c ∧ w.ledger.account c = true ∧
    ∃ l t, Fund.Moved K a p d q c w l t ∧ ∃ b, checkedAdd (w.fam.balance p d) q = some b ∧
      w' = { w with ledger := l, fam := (w.fam.withAssets t).setVault p d b } := by
  isi_ok [Fund.exec, checkAll_ok, Fund.transfer_ok]
  constructor
  · rintro ⟨h1, r, hr, h2, c, hc, ha, _, ⟨l, t, hm, rfl⟩, b, hb, rfl⟩
    exact ⟨h1, r, hr, h2, c, hc, ha, l, t, hm, b, hb, rfl⟩
  · rintro ⟨h1, r, hr, h2, c, hc, ha, l, t, hm, b, hb, rfl⟩
    exact ⟨h1, r, hr, h2, c, hc, ha, _, ⟨l, t, hm, rfl⟩, b, hb, rfl⟩

theorem Fund.within (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat) :
    (Fund.exec K a p d q).Within Effects.transfers := by
  unfold Fund.exec Fund.transfer
  effects [checkAll_within, pay_within rfl rfl]

/-- Managing a program does not authorize spending: outside genesis the authority must own the
sponsor balance or hold an exact transfer permission on it. -/
theorem Fund.authority {K a p d q w w'} (h : (Fund.exec K a p d q).run w = .ok ((), w')) :
    manages w a p = true ∧ (w.fam.genesis = true ∨ spends w a (Fund.source w.fam p d) = true) := by
  obtain ⟨h1, _, _, _, _, _, _, _, _, hm, _⟩ := (ok_iff ..).1 h
  exact ⟨h1.nth 0 rfl, by simpa using hm.1⟩

/-- The vault row grows by exactly the amount; custody grows by at least that amount when the
sponsor is not itself the custody account. -/
theorem Fund.conserves {K a p d q w w'} (h : (Fund.exec K a p d q).run w = .ok ((), w')) :
    q ≠ 0 ∧ w'.fam.balance p d = w.fam.balance p d + q ∧ w'.ledger.supply = w.ledger.supply ∧
    ∃ c, w.fam.custody = some c ∧ (K.Spares (custodyKey c d) → p.sponsor ≠ c →
      w.ledger.amount (custodyKey c d) + q ≤ w'.ledger.amount (custodyKey c d)) := by
  refine ⟨?_, ?_, (within K a p d q).supply_eq rfl rfl rfl h, ?_⟩ <;>
    obtain ⟨h1, _, _, _, c, hc, _, l, t, hm, b, hb, rfl⟩ := (ok_iff ..).1 h
  · exact hm.2.1
  · obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hb
    simp [State.balance, State.setVault]
  · refine ⟨c, hc, fun hs hne => hm.2.credit hs ?_⟩
    intro he
    exact hne (congrArg AssetKey.account he)

/-! ## Withdraw -/

def Withdraw.guards (w : W) (r : Program) (d : AssetDefId) : Guards :=
  [(r.lifecycle == .paused || r.lifecycle == .closing, .policy), (r.scheduled.isNone, .policy),
   (w.ledger.account r.payout, .notFound), ((w.ledger.spec d).isSome, .notFound)]

def Withdraw.store (s : State) (p : ProgramId) (d : AssetDefId) (rem : Nat) : State :=
  if rem = 0 then { s with vaults := s.vaults.del (p, d) } else s.setVault p d rem

/-- `WithdrawFeeSponsorProgram` and `execute_verified_fee_sponsor_vault_withdrawal`. -/
def Withdraw.exec (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat) :
    Prog State Unit := do
  let w ← view
  checkAll [(a == p.sponsor, .unauthorized), (q != 0, .malformed)]
  let r ← expect (w.fam.programs.get p) .notFound
  checkAll (Withdraw.guards w r d)
  let v ← expect (w.fam.vaults.get (p, d)) .notFound
  let rem ← expect (checkedSub v q) .arithmetic
  let lk ← expect (w.fam.locked p d) .policy
  require (decide (lk ≤ rem)) .policy
  let c ← expect w.fam.custody .policy
  pay K (.sponsor a) ⟨c, d, w.fam.scope d⟩ ⟨r.payout, d, w.fam.scope d⟩ q
  modifyFam (fun s => Withdraw.store s p d rem)

theorem Withdraw.ok_iff (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat)
    (w w' : W) : (Withdraw.exec K a p d q).run w = .ok ((), w') ↔
    Guards.hold [(a == p.sponsor, .unauthorized), (q != 0, .malformed)] ∧
    ∃ r, w.fam.programs.get p = some r ∧ (Withdraw.guards w r d).hold ∧
    ∃ v, w.fam.vaults.get (p, d) = some v ∧ ∃ rem, checkedSub v q = some rem ∧
    ∃ lk, w.fam.locked p d = some lk ∧ lk ≤ rem ∧ ∃ c, w.fam.custody = some c ∧
    ∃ l t, Paid K (.sponsor a) ⟨c, d, w.fam.scope d⟩ ⟨r.payout, d, w.fam.scope d⟩ q
        w.ledger w.fam.assetTables l t ∧
      w' = { w with ledger := l, fam := Withdraw.store (w.fam.withAssets t) p d rem } := by
  isi_ok [Withdraw.exec, checkAll_ok, pay_ok]
  constructor
  · rintro ⟨h1, r, hr, h2, v, hv, rem, he, lk, hl, hle, c, hc, _, ⟨l, t, hp, rfl⟩, rfl⟩
    exact ⟨h1, r, hr, h2, v, hv, rem, he, lk, hl, hle, c, hc, l, t, hp, rfl⟩
  · rintro ⟨h1, r, hr, h2, v, hv, rem, he, lk, hl, hle, c, hc, l, t, hp, rfl⟩
    exact ⟨h1, r, hr, h2, v, hv, rem, he, lk, hl, hle, c, hc, _, ⟨l, t, hp, rfl⟩, rfl⟩

theorem Withdraw.within (K : Kernel) (a : AccountId) (p : ProgramId) (d : AssetDefId) (q : Nat) :
    (Withdraw.exec K a p d q).Within Effects.transfers := by
  unfold Withdraw.exec
  effects [checkAll_within, pay_within rfl rfl]

/-- Only the sponsor itself withdraws: neither genesis nor a delegated manager may. -/
theorem Withdraw.authority {K a p d q w w'} (h : (Withdraw.exec K a p d q).run w = .ok ((), w')) :
    a = p.sponsor := by
  have := ((ok_iff ..).1 h).1.nth 0 rfl
  simpa using this

theorem Withdraw.balance {s : State} {p d rem} : (Withdraw.store s p d rem).balance p d = rem := by
  unfold Withdraw.store State.setVault State.balance
  split <;> rename_i h <;> simp [h]

/-- A withdrawal never exceeds the vault row, keeps every live lease covered, pays the program's
fixed payout account and takes at most the withdrawn amount out of custody. -/
theorem Withdraw.conserves {K a p d q w w'} (h : (Withdraw.exec K a p d q).run w = .ok ((), w')) :
    w'.fam.balance p d + q = w.fam.balance p d ∧ w'.ledger.supply = w.ledger.supply ∧
    (∃ lk, w.fam.locked p d = some lk ∧ lk ≤ w'.fam.balance p d) ∧
    ∃ c, w.fam.custody = some c ∧ (K.Spares ⟨c, d, w.fam.scope d⟩ →
      w.ledger.amount ⟨c, d, w.fam.scope d⟩ ≤ w'.ledger.amount ⟨c, d, w.fam.scope d⟩ + q) := by
  refine ⟨?_, (within K a p d q).supply_eq rfl rfl rfl h, ?_, ?_⟩ <;>
    obtain ⟨_, r, _, _, v, hv, rem, he, lk, hl, hle, c, hc, l, t, hp, rfl⟩ := (ok_iff ..).1 h
  · obtain ⟨hq, _, rfl⟩ := checkedSub_eq_some.1 he
    rw [Withdraw.balance, State.balance, hv]
    simp only [Option.getD_some]
    omega
  · exact ⟨lk, hl, by rw [Withdraw.balance]; exact hle⟩
  · exact ⟨c, hc, fun hs => hp.debit hs⟩

end Iroha.Isi.Nexus.Fee
