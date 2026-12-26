import Iroha.Isi.Asset.ControlsSettle
import Iroha.Isi.Registry.MetadataFeePolicy
import Iroha.Isi.Account.AliasDirectory

/-! Retained retail wallet reopening after bare account registration. Uses the Maintenance
model's conserved collection domain. Wallet, policy and receipt codecs are shared with that
model; the validated registry is also the source of the settlement policy list. -/
namespace Iroha.Isi.Account.Reopen
open Iroha.Isi.Account.Alias (Check check need readResult readResult_ok readResult_within)
open Iroha.Isi.Asset.Maintenance

structure PolicySource where
  /-- Custom parameter ID and the result of decoding its canonical JSON. -/
  registry : Option (String × Option Iroha.Isi.Registry.Metadata.Retail.Registry)
  classifiers : Iroha.Isi.Registry.Metadata.Retail.Classifiers
  encodesWallet : Wallet → Bool
  height : Nat
  now : Nat

def registry (c : PolicySource) : Check Iroha.Isi.Registry.Metadata.Retail.Registry := do
  let (id,bytes) ← need c.registry .policy
  check (id == "iroha:validation_fee_policy_registry_v1") .malformed
  let reg ← need bytes .malformed
  check (reg.valid c.classifiers)
  pure reg

def price (p : Iroha.Isi.Registry.Metadata.Retail.Policy) : Policy :=
  ⟨p.effective.toNat,p.version.toNat,p.asset,p.treasury,p.included.toNat,p.overage.toNat,
   p.tiers.map (fun (a,b) => (a.toNat,b.toNat)),p.digest⟩

def update (r : Wallet) (now balance : Nat) : Check Wallet := do
  if r.closed.isNone then return r
  check (r.last ≤ now)
  let (start,stop) ← bounds now
  let mut s := r
  if start != r.start then
    check (r.active == 0)
    s := {s with start,stop,activeFrom := now, active := 0, weighted := 0, payments := 0}
  if s.active == 0 then s := {s with activeFrom := now}
  return {s with last := now, balance, closed := none}

def write (source : PolicySource) (r : Wallet) : Prog State Unit := do
  let w ← view
  let s ← readResult (writeWallet w.fam r)
  require (source.encodesWallet r) .malformed
  setFam s

/-- Same receipt and index writes as settlement, deriving its prices from the validated
parameter rather than accepting an independent registry copy. -/
def settleKnown (source : PolicySource) (policies : List Policy) (k : AssetKey) : Prog State Unit := do
  let w ← view
  let some p ← readResult (plan {w with fam := {w.fam with registry := .ok (some policies)}} k) | return
  applyReceipts k p.policies p.before.balance p.receipts
  if p.receipts.any (fun r => r.collected > 0) then
    let m ← view
    setFam {m.fam with indices := touched m.fam.indices m.ledger k (w.ledger.bal k).isSome p.after.balance}
  write source p.after

def exec (source : PolicySource) (a : AccountId) : Prog State Unit := do
  let w ← view
  let row ← readResult (w.fam.wallets a)
  if row.isSome then
    let reg ← readResult (registry source)
    let policy ← expect (reg.effective source.height source.now) .policy
    let k := w.fam.amx.paymentAsset a policy.asset
    settleKnown source (reg.prices.map price) k
    let m ← view
    let r ← expect (← readResult (m.fam.wallets a)) .policy
    let q := m.ledger.amount k
    require (q % minorUnit == 0 && q / minorUnit < 2^64) .arithmetic
    let next ← readResult (update r source.now (q / minorUnit))
    write source next

theorem write_within (c : PolicySource) (r : Wallet) : (write c r).Within Effects.transfers := by
  unfold write
  effects [readResult_within]

theorem settleKnown_within (c : PolicySource) (ps : List Policy) (k : AssetKey) :
    (settleKnown c ps k).Within Effects.transfers := by
  unfold settleKnown
  effects [readResult_within, applyReceipts_within, write_within]

theorem exec_within (c : PolicySource) (a : AccountId) : (exec c a).Within Effects.transfers := by
  unfold exec
  effects [readResult_within, settleKnown_within, write_within]

theorem absent (c : PolicySource) (a : AccountId) (w : World State)
    (h : w.fam.wallets a = .ok none) : (exec c a).run w = .ok ((),w) := by
  simp [exec,h,readResult]

theorem conserves (h : (exec c a).run w = .ok ((),z)) : z.ledger.supply = w.ledger.supply :=
  (exec_within c a).supply_eq rfl rfl rfl h

end Iroha.Isi.Account.Reopen
