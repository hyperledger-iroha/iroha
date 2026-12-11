import Iroha.Isi.Custody.VpnState
import Iroha.Isi.Custody.Movement

/-! The VPN batch's exact capability binding and its numeric projection. Each leg must first
admit against the original ledger. The replay then evaluates it against all preceding legs.
The asset kernel's UID, reserve, retail and control-policy effects are outside this projection. -/
namespace Iroha.Isi.Custody.Vpn

structure Leg where
  src : AccountId
  dst : AccountId
  asset : AssetDefId
  amount : Nat
  deriving DecidableEq, Inhabited

inductive Purpose where
  | funding | settlement | refund
  deriving DecidableEq, Inhabited

inductive Binding where
  | funding (lease : Nat) (leg : Leg)
  | settlement (lease : Nat) (a : AccountId) (legs : List Leg) (fee : Nat) (status : Status)
  | refund (lease : Nat) (a : AccountId) (legs : List Leg) (deadline : Nat)

structure Context where
  crypto : Crypto
  kernel : Kernel
  network : Nat
  now : UInt64
  txHash : Option Nat
  encodeBinding : Binding → Option (List UInt8)
  /-- Crypto admission policy selected at genesis or from the pre-block parameters. -/
  allowedAlgorithms : Option (List Nat)
  ed25519 : Nat

def checkCapability (ctx : Context) (s : State) (p : Purpose) (lease : Nat) (a : AccountId)
    (legs : List Leg) : Except Err (List UInt8) := do
  let old := s.leases lease
  match p with
  | .funding =>
    let [leg] := legs | throw .policy
    check old.isNone .policy
    check (leg.src == a && leg.dst == ctx.crypto.custody ctx.network lease leg.asset && leg.amount != 0) .policy
    lookup (ctx.encodeBinding (.funding lease leg)) .malformed
  | .settlement =>
    let r ← lookup old
    let mut sum := 0
    for leg in legs do
      check (leg.src == r.custody && leg.asset == r.asset && (leg.dst == r.operator || leg.dst == r.client)) .policy
      sum ← lookup (checkedAdd sum leg.amount) .arithmetic
    check (a == r.operator && sum == r.fee && r.status == .active) .policy
    lookup (ctx.encodeBinding (.settlement lease a legs r.fee r.status)) .malformed
  | .refund =>
    let r ← lookup old
    check (legs == [⟨r.custody,r.client,r.asset,r.fee⟩] && r.status == .active && deadline r ≤ ctx.now.toNat) .policy
    lookup (ctx.encodeBinding (.refund lease a legs (deadline r))) .malformed

abbrev Move := AssetKey × AssetKey × Nat

def resolve (ctx : Context) (p : Purpose) (l : Ledger) (leg : Leg) : Except Err Move := do
  check (leg.amount != 0) .policy
  let (i,j) ← lookup (ctx.kernel.route leg.asset leg.src leg.dst) .policy
  let src := AssetKey.mk leg.src leg.asset i
  let dst := AssetKey.mk leg.dst leg.asset j
  let cls := if p = .funding then "vpn-funding" else "vpn-custody"
  check (ctx.kernel.admits cls src dst leg.amount) .policy
  let _ ← l.move src dst leg.amount
  return (src,dst,leg.amount)

def moves : List Move → Prog State Unit
  | [] => pure ()
  | (s,t,q)::xs => do move s t q; moves xs

def event (m : Move) : LedgerEvent := .move m.1 m.2.1 m.2.2

theorem moves_ok {xs : List Move} {w w' : World State} {u : Unit} :
    (moves xs).run w = .ok (u,w') ↔
      ∃ l, replay (xs.map event) w.ledger = .ok l ∧ w' = {w with ledger := l} := by
  cases u
  induction xs generalizing w with
  | nil => simp [moves, replay, eq_comm]
  | cons m xs ih =>
    rcases m with ⟨s,t,q⟩
    simp only [moves, bind_ok_iff, move_ok_iff, List.map_cons, replay, event, LedgerEvent.apply]
    cases hx : w.ledger.move s t q with
    | error e => simp
    | ok l => simp [ih]

theorem moves_within {c : Effects} (hc : c.moves = true) (xs : List Move) : (moves xs).Within c := by
  induction xs with
  | nil => exact Prog.Within.pure ()
  | cons m xs ih => rcases m with ⟨s,t,q⟩; exact Prog.Within.bind (Prog.Within.move _ _ _ hc) fun _ => ih

def batch (ctx : Context) (p : Purpose) (lease : Nat) (a : AccountId) (legs : List Leg) : Prog State Unit := do
  let w ← view
  let _ ← readResult (checkCapability ctx w.fam p lease a legs)
  let ms ← readResult (legs.mapM (resolve ctx p w.ledger))
  moves ms

def BatchResult (ctx : Context) (p : Purpose) (lease : Nat) (a : AccountId) (legs : List Leg)
    (w : World State) (l : Ledger) : Prop :=
  (∃ b, checkCapability ctx w.fam p lease a legs = .ok b) ∧
    ∃ ms, legs.mapM (resolve ctx p w.ledger) = .ok ms ∧ replay (ms.map event) w.ledger = .ok l

theorem batch_ok {ctx p lease a legs w w'} {u : Unit} :
    (batch ctx p lease a legs).run w = .ok (u,w') ↔
    ∃ l, BatchResult ctx p lease a legs w l ∧ w' = {w with ledger := l} := by
  isi_ok [batch, readResult_ok, moves_ok, BatchResult]; grind

theorem batch_within {ctx p lease a legs} {c : Effects} (hc : c.moves = true) :
    (batch ctx p lease a legs).Within c := by
  unfold batch; effects [readResult_within, moves_within hc]

end Iroha.Isi.Custody.Vpn
