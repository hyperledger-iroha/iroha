import Iroha.Isi.Account.Reopen

/-! Retail settlement before balance relocation and wallet/receipt migration afterwards.
The shared maintenance program describes the conserved settlement domain documented in
ControlsSettle. Keys denote their protected typed paths. Opaque codec calls cover encoding and
path construction; closed-month and frontier checks are evaluated on the actual rows. -/
namespace Iroha.Isi.Account.Rekey.Retail
open Iroha.Isi.Account.Alias (Check check need put readResult readResult_ok readResult_within)
open Iroha.Isi.Asset.Maintenance (Wallet Head Policy Evidence frontierKey writeWallet writeHead)
abbrev M := Iroha.Isi.Asset.Maintenance.State

structure Codec where
  account : AccountId → Bool
  lineage : List AccountId → Bool
  headKey : AccountId → Bool
  head : Head → Bool
  marker : Bool

structure State where
  m : M
  retired : AccountId → Option (Option AccountId)
  previous : AccountId → Check (Option (List AccountId))

def maintenance : Lens State M where
  get := State.m
  put s m := {s with m}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def wallet (e : Evidence) (a : AccountId) : Check AccountId := do
  return (← e.walletId a).getD a

def head (c : Codec) (e : Evidence) (a : AccountId) : Check (Option Head) := do
  let w ← wallet e a
  check (c.headKey w) .malformed
  e.heads w

def preparePlan (c : Codec) (source : Reopen.PolicySource) (s : State) (old new : AccountId) :
    Check (Option (List Policy × AssetKey)) := do
  check (s.retired new).isNone
  check (!s.m.amx.retained old && !s.m.amx.retained new)
  check (← s.m.wallets new).isNone
  check (← head c s.m.evidence new).isNone
  if (← s.m.wallets old).isNone then return none
  let (id,raw) ← need source.registry .policy
  check (id == "iroha:validation_fee_policy_registry_v1") .malformed
  let reg ← need raw .malformed
  let p ← need reg.prices.getLast? .policy
  return some (reg.prices.map Reopen.price, s.m.amx.paymentAsset old p.asset)

def prepare (c : Codec) (source : Reopen.PolicySource) (old new : AccountId) : Prog State Unit := do
  let w ← view
  let some (ps,k) ← readResult (preparePlan c source w.fam old new) | return
  (Reopen.settleKnown source ps k).lift maintenance

def rename (c : Codec) (source : Reopen.PolicySource) (s : M) (old new : AccountId)
    (r : Wallet) : Check M := do
  let mut m := s
  if let some k := frontierKey r then
    check ((← s.frontier k) == some 1)
    check c.marker .malformed
    m := {m with frontier := put m.frontier k (.ok none)}
  m := {m with wallets := put m.wallets old (.ok none)}
  let row := {r with account := new}
  let prior := (← m.wallets new).bind frontierKey
  let next ← writeWallet m row
  if prior != frontierKey row then check c.marker .malformed
  check (source.encodesWallet row) .malformed
  return next

def finishPlan (c : Codec) (source : Reopen.PolicySource) (s : State) (old new : AccountId) :
    Check State := do
  let row ← s.m.wallets old
  let h ← head c s.m.evidence old
  if row.isNone && h.isNone then return s
  let root ← wallet s.m.evidence old
  let prev := (← s.previous old).getD [] ++ [old]
  let m ← match row with
    | none => pure s.m
    | some r => rename c source s.m old new r
  check (c.account new) .malformed
  check (c.lineage prev) .malformed
  check (c.account root) .malformed
  let ev := {m.evidence with walletId := put m.evidence.walletId new (.ok (some root))}
  let ev ← match h with
    | none => pure ev
    | some h => do
      let h := {h with account := new, height := m.height}
      check (c.headKey h.wallet) .malformed
      check (c.head h) .malformed
      writeHead m.hashes ev h
  return {m := {m with evidence := ev}, retired := put s.retired old (some (some new)),
          previous := put s.previous new (.ok (some prev))}

def finish (c : Codec) (source : Reopen.PolicySource) (old new : AccountId) : Prog State Unit := do
  let w ← view
  setFam (← readResult (finishPlan c source w.fam old new))

theorem prepare_within (c source old new) : (prepare c source old new).Within Effects.transfers := by
  unfold prepare
  effects [readResult_within, Prog.Within.lift, Reopen.settleKnown_within]

theorem finish_ok (c source old new) (w z : World State) :
    (finish c source old new).run w = .ok ((),z) ↔
    ∃ s, finishPlan c source w.fam old new = .ok s ∧ z = {w with fam := s} := by
  isi_ok [finish,readResult_ok]

theorem finish_within (c source old new) : (finish c source old new).Within Effects.tables := by
  unfold finish
  effects [readResult_within]

theorem prepare_conserves (h : (prepare c p old new).run w = .ok ((),z)) :
    z.ledger.supply = w.ledger.supply := (prepare_within c p old new).supply_eq rfl rfl rfl h

end Iroha.Isi.Account.Rekey.Retail
