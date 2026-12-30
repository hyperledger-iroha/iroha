import Iroha.Isi.Privacy.WalletNative

/-! The two payout classes use different immutable indexes and row encodings. Both bind
the same registered reserve and asset owner and use the same atomic settlement batch. -/
namespace Iroha.Isi.Privacy.Wallet.Native
open WorldChecks

def feeLens : Lens State Spartan.State where
  get s := {s.base with payouts := s.feePayouts}
  put s x := {s with feePayouts := x.payouts, base := {x with payouts := s.base.payouts}}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def bucket (fee : Bool) := if fee then feeLens else baseLens

def payoutCodec (c : Environment) (fee : Bool) : Spartan.Crypto :=
  if fee then {c.toCrypto with payoutFrame := c.feeFrame, movementBinding := c.feeBinding}
  else c.toCrypto

structure Admission where
  registration : Registration
  package : Package
  claim : Spartan.Unload

def projected (w : World State) (fee : Bool) : World Spartan.State :=
  ⟨w.ledger,w.authz,(bucket fee).get w.fam⟩

def charged (w : World State) (p : Package) : World State :=
  {w with fam := {w.fam with base := {w.fam.base with quota := charge w.fam.base.quota p}}}

def settle (c : Environment) (fee : Bool) (a : AccountId) (validation : World State → Checks)
    (admission : World State → Option Admission) : Prog State Unit := do
  let w ← view
  check (validation w)
  let u ← expect (admission w) .policy
  let codec := payoutCodec c fee
  setFam (charged w u.package).fam
  let p ← Asset.readResult (Spartan.plan codec (projected w fee) u.registration u.claim)
  (Spartan.pay codec a p).lift (bucket fee)

def Settled (c : Environment) (fee : Bool) (a : AccountId) (w v : World State) (p : Option Spartan.Payment) : Prop :=
  ∃ m, Spartan.Paid (payoutCodec c fee) a (projected w fee) m p ∧
    v = ⟨m.ledger,m.authz,(bucket fee).put w.fam m.fam⟩

theorem lifted_ok {c fee a w v p} :
    ((Spartan.pay (payoutCodec c fee) a p).lift (bucket fee)).run w = .ok ((),v) ↔
      Settled c fee a w v p := by
  unfold Settled projected
  rw [Prog.run_lift]
  simp only [← Spartan.pay_ok]
  cases hx : (Spartan.pay (payoutCodec c fee) a p).run ⟨w.ledger,w.authz,(bucket fee).get w.fam⟩ with
  | error e => simp
  | ok pair => obtain ⟨⟨⟩,m⟩ := pair; simp [eq_comm]

theorem settle_ok {c fee a g f w v} :
    (settle c fee a g f).run w = .ok ((),v) ↔ Pass (g w) ∧ ∃ u, f w = some u ∧ ∃ p,
      Spartan.plan (payoutCodec c fee) (projected w fee) u.registration u.claim = .ok p ∧
      Settled c fee a (charged w u.package) v p := by
  isi_ok [settle,check_ok,Asset.readResult_ok,lifted_ok,charged]

theorem settle_within (c fee a g f) : (settle c fee a g f).Within Effects.transfers := by
  unfold settle
  effects [check_within,Asset.readResult_within,fun p => Prog.Within.lift (bucket fee)
    (Spartan.pay_within (payoutCodec c fee) a p)]

theorem settled_retry (h : Settled c fee a w v none) : v.ledger = w.ledger := by
  obtain ⟨m,hp,rfl⟩ := h
  change m = projected w fee at hp
  rw [hp]
  rfl

end Iroha.Isi.Privacy.Wallet.Native
