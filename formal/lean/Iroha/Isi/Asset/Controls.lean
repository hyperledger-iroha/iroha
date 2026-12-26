import Iroha.Isi.Asset.ControlsSettle

/-! Native transfer control setters over the conserved retail-settlement domain documented in
ControlsSettle. Availability, blacklist, outbound limits, and holding limit share a store. Settlement
uses the previous control record. The post-settlement reload/revalidation is a separate step.
Account metadata insertion/removal events are omitted. -/
namespace Iroha.Isi.Asset.Controls
abbrev W := World Maintenance.State

def persisted (w : W) (a : AccountId) (r : Record) : Except Err Maintenance.State := do
  check (w.ledger.account a) .notFound
  let store ← decodeStore (w.fam.controls.raw a)
  let next := update store r
  check (next.isEmpty || canonical next)
  let raw := replace w.fam.controls.raw a (.ok (if next.isEmpty then none else some next))
  return {w.fam with controls := {w.fam.controls with raw}}

def exec (c : Change) (actor a : AccountId) (d : AssetDefId) : Prog Maintenance.State Unit := do
  let w ← view
  let _ ← readResult (authority (Maintenance.controlWorld w) c actor a d)
  let r ← readResult (prepare (Maintenance.controlWorld w) a d c)
  Maintenance.settle (w.fam.amx.paymentAsset a d)
  let m ← view
  let s ← readResult (persisted m a r)
  setFam s

def authorized (w : W) (c : Change) (actor a : AccountId) (d : AssetDefId) :=
  authority (Maintenance.controlWorld w) c actor a d = .ok ()

def transition (w w' : W) (c : Change) (a : AccountId) (d : AssetDefId) :=
  ∃ r m s, prepare (Maintenance.controlWorld w) a d c = .ok r ∧
    (Maintenance.settle (w.fam.amx.paymentAsset a d)).run w = .ok ((),m) ∧
    persisted m a r = .ok s ∧ w' = {m with fam := s}

theorem ok_iff (c actor a d w w') :
    (exec c actor a d).run w = .ok ((),w') ↔ authorized w c actor a d ∧ transition w w' c a d := by
  isi_ok [exec, readResult_ok, authorized, transition]
  grind

theorem within (c actor a d) : (exec c actor a d).Within Effects.transfers := by
  unfold exec
  effects [readResult_within, Maintenance.settle_within]

theorem conservation (c actor a d w w') (h : (exec c actor a d).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (within ..).supply_eq rfl rfl rfl h

theorem authority_cases (c actor a d w w') (h : (exec c actor a d).run w = .ok ((),w')) :
    w.fam.controls.genesis ∨ w.fam.controls.owner d = some actor ∨
      ∃ p, scopedPerm (Maintenance.controlWorld w) a d c = .ok p ∧ holds (Maintenance.controlWorld w) actor p := by
  have ha := ((ok_iff ..).mp h).1
  change authority (Maintenance.controlWorld w) c actor a d = .ok () at ha
  cases hs : ownerShape (Maintenance.controlWorld w) c actor d <;>
    simp [authority, hs, Bind.bind, Except.bind] at ha
  cases hd : w.fam.controls.owner d <;>
    simp [Maintenance.controlWorld, hd, lookup, Option.elim] at ha
  rename_i owner
  by_cases hg : w.fam.controls.genesis
  · exact Or.inl hg
  by_cases ho : owner = actor
  · exact Or.inr (Or.inl (by simp [ho]))
  right; right
  cases hp : scopedPerm (Maintenance.controlWorld w) a d c with
  | error e =>
    simp [Maintenance.controlWorld] at hp
    simp [hg,ho,hp] at ha
  | ok p =>
    refine ⟨p,rfl,?_⟩
    simp [Maintenance.controlWorld] at hp
    simp [hg,ho,hp,check] at ha
    exact ha

/-- Every finite sequence of successful policy changes preserves each definition's total. -/
inductive Reach (w₀ : W) : W → Prop
  | start : Reach w₀ w₀
  | step {w w'} (prev : Reach w₀ w) (c actor a d) (ok : (exec c actor a d).run w = .ok ((),w')) :
    Reach w₀ w'

theorem Reach.supply {w₀ w} (h : Reach w₀ w) : w.ledger.supply = w₀.ledger.supply := by
  induction h with
  | start => rfl
  | step _ _ _ _ _ h ih => exact (conservation _ _ _ _ _ _ h).trans ih

namespace Availability

def run (expected : UInt64) (incoming outgoing : Bool) (reason : Option String) (actor a : AccountId) (d : AssetDefId) : Prog Maintenance.State Unit :=
  exec (.availability expected incoming outgoing reason) actor a d

theorem characterization (expected incoming outgoing reason actor a d w w') :
    (run expected incoming outgoing reason actor a d).run w = .ok ((),w') ↔
    authorized w (.availability expected incoming outgoing reason) actor a d ∧ transition w w' (.availability expected incoming outgoing reason) a d := ok_iff ..

theorem effect (expected incoming outgoing reason actor a d) : (run expected incoming outgoing reason actor a d).Within Effects.transfers := within _ _ _ _

theorem auth (expected incoming outgoing reason actor a d w w') (h : (run expected incoming outgoing reason actor a d).run w = .ok ((),w')) :
    w.fam.controls.genesis ∨ w.fam.controls.owner d = some actor ∨
    ∃ p, scopedPerm (Maintenance.controlWorld w) a d (.availability expected incoming outgoing reason) = .ok p ∧
      holds (Maintenance.controlWorld w) actor p := authority_cases _ _ _ _ _ _ h

theorem supply (expected incoming outgoing reason actor a d w w') (h : (run expected incoming outgoing reason actor a d).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := conservation _ _ _ _ _ _ h

isi "iroha.asset.transfer.availability.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for SetAssetTransferAvailability",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_asset_transfer_control_authority(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn active_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn update_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn load_asset_transfer_control_store_with_world(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn persist_asset_transfer_control_store(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn settle_until("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [auth]
  conservation := [supply]

end Availability

namespace Blacklist

def run (flag : Bool) (actor a : AccountId) (d : AssetDefId) : Prog Maintenance.State Unit :=
  exec (.blacklist flag) actor a d

theorem characterization (flag actor a d w w') :
    (run flag actor a d).run w = .ok ((),w') ↔
    authorized w (.blacklist flag) actor a d ∧ transition w w' (.blacklist flag) a d := ok_iff ..

theorem effect (flag actor a d) : (run flag actor a d).Within Effects.transfers := within _ _ _ _

theorem auth (flag actor a d w w') (h : (run flag actor a d).run w = .ok ((),w')) :
    w.fam.controls.genesis ∨ w.fam.controls.owner d = some actor ∨
    ∃ p, scopedPerm (Maintenance.controlWorld w) a d (.blacklist flag) = .ok p ∧
      holds (Maintenance.controlWorld w) actor p := authority_cases _ _ _ _ _ _ h

theorem supply (flag actor a d w w') (h : (run flag actor a d).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := conservation _ _ _ _ _ _ h

isi "iroha.asset.transfer.blacklist.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for SetAssetTransferBlacklist",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_asset_transfer_control_authority(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn active_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn update_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn load_asset_transfer_control_store_with_world(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn persist_asset_transfer_control_store(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn settle_until("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [auth]
  conservation := [supply]

end Blacklist

namespace Limits

def run (ls : List Limit) (actor a : AccountId) (d : AssetDefId) : Prog Maintenance.State Unit :=
  exec (.limits ls) actor a d

theorem characterization (ls actor a d w w') :
    (run ls actor a d).run w = .ok ((),w') ↔
    authorized w (.limits ls) actor a d ∧ transition w w' (.limits ls) a d := ok_iff ..

theorem effect (ls actor a d) : (run ls actor a d).Within Effects.transfers := within _ _ _ _

theorem auth (ls actor a d w w') (h : (run ls actor a d).run w = .ok ((),w')) :
    w.fam.controls.genesis ∨ w.fam.controls.owner d = some actor ∨
    ∃ p, scopedPerm (Maintenance.controlWorld w) a d (.limits ls) = .ok p ∧
      holds (Maintenance.controlWorld w) actor p := authority_cases _ _ _ _ _ _ h

theorem supply (ls actor a d w w') (h : (run ls actor a d).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := conservation _ _ _ _ _ _ h

isi "iroha.asset.transfer.control.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for SetAssetTransferControl",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_asset_transfer_control_authority(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_account_alias(",
    "crates/iroha_core/src/sns.rs::pub fn active_account_alias_owner(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn active_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn update_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn load_asset_transfer_control_store_with_world(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn persist_asset_transfer_control_store(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn settle_until("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [auth]
  conservation := [supply]

end Limits

namespace Holding

def run (lim : Option Nat) (actor a : AccountId) (d : AssetDefId) : Prog Maintenance.State Unit :=
  exec (.holding lim) actor a d

theorem characterization (lim actor a d w w') :
    (run lim actor a d).run w = .ok ((),w') ↔
    authorized w (.holding lim) actor a d ∧ transition w w' (.holding lim) a d := ok_iff ..

theorem effect (lim actor a d) : (run lim actor a d).Within Effects.transfers := within _ _ _ _

theorem auth (lim actor a d w w') (h : (run lim actor a d).run w = .ok ((),w')) :
    w.fam.controls.genesis ∨ w.fam.controls.owner d = some actor ∨
    ∃ p, scopedPerm (Maintenance.controlWorld w) a d (.holding lim) = .ok p ∧
      holds (Maintenance.controlWorld w) actor p := authority_cases _ _ _ _ _ _ h

theorem supply (lim actor a d w w') (h : (run lim actor a d).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := conservation _ _ _ _ _ _ h

isi "iroha.asset.holding_limit.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for SetAssetHoldingLimit",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_asset_transfer_control_authority(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn active_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn update_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn load_asset_transfer_control_store_with_world(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn persist_asset_transfer_control_store(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn settle_until("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [auth]
  conservation := [supply]

end Holding

end Iroha.Isi.Asset.Controls
