import Iroha.Isi.Custody.LockNativeBudget
import Iroha.Isi.Custody.LockNativeExpiry

/-! Native lock wire bindings on the composed numeric world. All eight bindings inherit the
Asset model's prepared-delta agreement with Core.move after repeated maintenance settlement.
Its external custody-registry readers accept validated decoded rows, and quantity proof witness
material is outside the modeled tables. The model does not establish these representation
conditions on unrestricted Rust states. Canonical hashes and codecs are parameters. Escrow
and transfer events, including telemetry, are omitted. -/
namespace Iroha.Isi.Custody.Locks.Native.OrdinaryOpen

def exec (a : AccountId) (i : OpenArgs) : Prog State Unit := openLock a i none

theorem ok {a i w v} : (exec a i).run w = .ok ((),v) ↔
    Opened a i none w v := Native.open_ok

theorem effects_ (a i) : (exec a i).Within Locks.openingEffects :=
  Native.open_within a i none

theorem conservation {a i w v} (h : (exec a i).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.open_supply h

theorem authority {a i w v} (h : (exec a i).run w = .ok ((),v)) :
    ∃ p, prepareOpen (lw w) a i none = some p ∧ p.row.seller = a := by
  obtain ⟨p,hp,hs,_⟩ := Native.open_authority h
  exact ⟨p,hp,hs⟩

theorem invariant {a i w v} (h : (exec a i).run w = .ok ((),v)) :
    ∃ r, rows w i.id = none ∧ r.id = i.id ∧ r.remaining = r.amount ∧
      rows v = Escrow.put (rows w) i.id (some r) := open_rows h

isi "iroha.instruction.v1::escrow::OpenAssetLock" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for OpenAssetLock {",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_open_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn ensure_custody_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_captured_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [authority]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.OrdinaryOpen

namespace Iroha.Isi.Custody.Locks.Native.ControlledOpen

def exec (a : AccountId) (i : OpenArgs) (o : ControlledOpen) : Prog State Unit := openLock a i (some o)

theorem ok {a i o w v} : (exec a i o).run w = .ok ((),v) ↔
    Opened a i (some o) w v := Native.open_ok

theorem effects_ (a i o) : (exec a i o).Within Locks.openingEffects :=
  Native.open_within a i (some o)

theorem conservation {a i o w v} (h : (exec a i o).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.open_supply h

theorem authority {a i o w v} (h : (exec a i o).run w = .ok ((),v)) :
    (∃ f, authenticate (lw w).fam.contract w.ledger a o.terms = some f ∧ f.subject = a) ∧
      canDebit w.ledger w.authz a o.source i.definition = true := by
  obtain ⟨_,_,_,auth⟩ := Native.open_authority h
  exact auth o rfl

theorem invariant {a i o w v} (h : (exec a i o).run w = .ok ((),v)) :
    ∃ r, rows w i.id = none ∧ r.id = i.id ∧ r.remaining = r.amount ∧
      rows v = Escrow.put (rows w) i.id (some r) := open_rows h

isi "iroha.asset.lock.controlled.open.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub fn execute_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn execute_open(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn authenticate<",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_open_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn ensure_custody_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_captured_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [authority]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.ControlledOpen

namespace Iroha.Isi.Custody.Locks.Native.OrdinaryDrawdown

def exec (a : AccountId) (id : Escrow.Id) (q expected : Nat) : Prog State Unit := mutate a .ordinary id (.draw q expected)

theorem ok {a id q expected w v} : (exec a id q expected).run w = .ok ((),v) ↔
    Mutated a .ordinary id (.draw q expected) w v := Native.mutate_ok

theorem effects_ (a id q expected) : (exec a id q expected).Within Effects.transfers :=
  Native.mutate_within a .ordinary id (.draw q expected)

theorem conservation {a id q expected w v} (h : (exec a id q expected).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.mutate_supply h

theorem authority {a id q expected w v} (h : (exec a id q expected).run w = .ok ((),v)) :
    ∃ p : Claim, rows w id = some p.row ∧ (p.row.releaseAuthority.orElse (fun _ => p.row.buyer)) = some a := by
  obtain ⟨p,hp,_,ha,_⟩ := Native.mutate_authority h
  exact ⟨p,hp,by simpa [mayMutate,ordinary] using ha⟩

theorem invariant {a id q expected w v} (h : (exec a id q expected).run w = .ok ((),v)) :
    ∃ prev next, rows w id = some prev ∧ prev.status = .locked ∧ next.id = prev.id ∧
      next.amount = prev.amount ∧ rows v = Escrow.put (rows w) prev.id (some next) ∧
      next.remaining + debit prev (.draw q expected) = prev.remaining := mutate_rows h

isi "iroha.instruction.v1::escrow::DrawdownAssetLock" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for DrawdownAssetLock {",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_drawdown_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_pinned_lock(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_lock_pinned_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [authority]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.OrdinaryDrawdown

namespace Iroha.Isi.Custody.Locks.Native.ControlledDrawdown

def exec (a : AccountId) (id : Escrow.Id) (pins : Option Pins) (q expected : Nat) : Prog State Unit := mutate a (.controlled pins) id (.draw q expected)

theorem ok {a id pins q expected w v} : (exec a id pins q expected).run w = .ok ((),v) ↔
    Mutated a (.controlled pins) id (.draw q expected) w v := Native.mutate_ok

theorem effects_ (a id pins q expected) : (exec a id pins q expected).Within Effects.transfers :=
  Native.mutate_within a (.controlled pins) id (.draw q expected)

theorem conservation {a id pins q expected w v} (h : (exec a id pins q expected).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.mutate_supply h

theorem authority {a id pins q expected w v} (h : (exec a id pins q expected).run w = .ok ((),v)) :
    ∃ t f, existing (lw w).fam id = some t ∧ authenticate (lw w).fam.contract w.ledger a t = some f ∧
      f.subject = a ∧ f.address = t.controller := by
  obtain ⟨_,_,_,_,auth⟩ := Native.mutate_authority h
  exact auth pins rfl

theorem invariant {a id pins q expected w v} (h : (exec a id pins q expected).run w = .ok ((),v)) :
    ∃ prev next, rows w id = some prev ∧ prev.status = .locked ∧ next.id = prev.id ∧
      next.amount = prev.amount ∧ rows v = Escrow.put (rows w) prev.id (some next) ∧
      next.remaining + debit prev (.draw q expected) = prev.remaining := mutate_rows h

isi "iroha.asset.lock.controlled.drawdown.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub fn execute_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn existing_control(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn authenticate<",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_drawdown_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_pinned_lock(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_lock_pinned_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled_waterfall.rs::pub(super) fn transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset/controlled_waterfall.rs::pub(in crate::smartcontracts::isi) fn execute_verified_controlled_waterfall_batch(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [authority]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.ControlledDrawdown

namespace Iroha.Isi.Custody.Locks.Native.OrdinaryCancel

def exec (a : AccountId) (id : Escrow.Id) (expected : Nat) : Prog State Unit := mutate a .ordinary id (.cancel expected)

theorem ok {a id expected w v} : (exec a id expected).run w = .ok ((),v) ↔
    Mutated a .ordinary id (.cancel expected) w v := Native.mutate_ok

theorem effects_ (a id expected) : (exec a id expected).Within Effects.transfers :=
  Native.mutate_within a .ordinary id (.cancel expected)

theorem conservation {a id expected w v} (h : (exec a id expected).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.mutate_supply h

theorem authority {a id expected w v} (h : (exec a id expected).run w = .ok ((),v)) :
    ∃ p : Claim, rows w id = some p.row ∧ p.row.seller = a := by
  obtain ⟨p,hp,_,ha,_⟩ := Native.mutate_authority h
  exact ⟨p,hp,by simpa [mayMutate,ordinary] using ha⟩

theorem invariant {a id expected w v} (h : (exec a id expected).run w = .ok ((),v)) :
    ∃ prev next, rows w id = some prev ∧ prev.status = .locked ∧ next.id = prev.id ∧
      next.amount = prev.amount ∧ rows v = Escrow.put (rows w) prev.id (some next) ∧
      next.remaining + debit prev (.cancel expected) = prev.remaining := mutate_rows h

isi "iroha.instruction.v1::escrow::CancelAssetLock" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for CancelAssetLock {",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_cancel_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_pinned_lock(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_lock_pinned_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [authority]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.OrdinaryCancel

namespace Iroha.Isi.Custody.Locks.Native.ControlledCancel

def exec (a : AccountId) (id : Escrow.Id) (pins : Option Pins) (expected : Nat) : Prog State Unit := mutate a (.controlled pins) id (.cancel expected)

theorem ok {a id pins expected w v} : (exec a id pins expected).run w = .ok ((),v) ↔
    Mutated a (.controlled pins) id (.cancel expected) w v := Native.mutate_ok

theorem effects_ (a id pins expected) : (exec a id pins expected).Within Effects.transfers :=
  Native.mutate_within a (.controlled pins) id (.cancel expected)

theorem conservation {a id pins expected w v} (h : (exec a id pins expected).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.mutate_supply h

theorem authority {a id pins expected w v} (h : (exec a id pins expected).run w = .ok ((),v)) :
    ∃ t f, existing (lw w).fam id = some t ∧ authenticate (lw w).fam.contract w.ledger a t = some f ∧
      f.subject = a ∧ f.address = t.controller := by
  obtain ⟨_,_,_,_,auth⟩ := Native.mutate_authority h
  exact auth pins rfl

theorem invariant {a id pins expected w v} (h : (exec a id pins expected).run w = .ok ((),v)) :
    ∃ prev next, rows w id = some prev ∧ prev.status = .locked ∧ next.id = prev.id ∧
      next.amount = prev.amount ∧ rows v = Escrow.put (rows w) prev.id (some next) ∧
      next.remaining + debit prev (.cancel expected) = prev.remaining := mutate_rows h

isi "iroha.asset.lock.controlled.cancel.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub fn execute_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn existing_control(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn authenticate<",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_cancel_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_pinned_lock(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_lock_pinned_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled_waterfall.rs::pub(super) fn transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset/controlled_waterfall.rs::pub(in crate::smartcontracts::isi) fn execute_verified_controlled_waterfall_batch(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [authority]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.ControlledCancel

namespace Iroha.Isi.Custody.Locks.Native.OrdinaryExpire

def exec (a : AccountId) (id : Escrow.Id) : Prog State Unit := mutate a .ordinary id .expire

theorem ok {a id w v} : (exec a id).run w = .ok ((),v) ↔
    Mutated a .ordinary id .expire w v := Native.mutate_ok

theorem effects_ (a id) : (exec a id).Within Effects.transfers :=
  Native.mutate_within a .ordinary id .expire

theorem conservation {a id w v} (h : (exec a id).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.mutate_supply h

theorem expire_permissionless (a : AccountId) (base : World State) :
    ∃ w v, w.authz.direct a = [] ∧ w.authz.roles a = [] ∧ (exec a 7).run w = .ok ((),v) ∧
      v.ledger.amount ⟨⟨1⟩,⟨0⟩,.global⟩ = 1 := Native.expire_permissionless a base

theorem signer_independent (a : AccountId) {b id w v} (h : (exec b id).run w = .ok ((),v)) :
    (exec a id).run w = .ok ((),v) := by
  change (mutate a .ordinary id .expire).run w = _
  rw [expire_signer_independent w a b id]
  exact h

theorem invariant {a id w v} (h : (exec a id).run w = .ok ((),v)) :
    ∃ prev next, rows w id = some prev ∧ prev.status = .locked ∧ next.id = prev.id ∧
      next.amount = prev.amount ∧ rows v = Escrow.put (rows w) prev.id (some next) ∧
      next.remaining + debit prev .expire = prev.remaining := mutate_rows h

isi "iroha.instruction.v1::escrow::ExpireAssetLock" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for ExpireAssetLock {",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_expire_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_pinned_lock(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_lock_pinned_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [expire_permissionless,signer_independent]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.OrdinaryExpire

namespace Iroha.Isi.Custody.Locks.Native.ControlledExpire

def exec (a : AccountId) (id : Escrow.Id) (pins : Option Pins) : Prog State Unit := mutate a (.controlled pins) id .expire

theorem ok {a id pins w v} : (exec a id pins).run w = .ok ((),v) ↔
    Mutated a (.controlled pins) id .expire w v := Native.mutate_ok

theorem effects_ (a id pins) : (exec a id pins).Within Effects.transfers :=
  Native.mutate_within a (.controlled pins) id .expire

theorem conservation {a id pins w v} (h : (exec a id pins).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Native.mutate_supply h

theorem authority {a id pins w v} (h : (exec a id pins).run w = .ok ((),v)) :
    ∃ t f, existing (lw w).fam id = some t ∧ authenticate (lw w).fam.contract w.ledger a t = some f ∧
      f.subject = a ∧ f.address = t.controller := by
  obtain ⟨_,_,_,_,auth⟩ := Native.mutate_authority h
  exact auth pins rfl

theorem invariant {a id pins w v} (h : (exec a id pins).run w = .ok ((),v)) :
    ∃ prev next, rows w id = some prev ∧ prev.status = .locked ∧ next.id = prev.id ∧
      next.amount = prev.amount ∧ rows v = Escrow.put (rows w) prev.id (some next) ∧
      next.remaining + debit prev .expire = prev.remaining := mutate_rows h

isi "iroha.asset.lock.controlled.expire.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub fn execute_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn existing_control(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn authenticate<",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn execute_expire_asset_lock(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_pinned_lock(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_lock_pinned_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled_waterfall.rs::pub(super) fn transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset/controlled_waterfall.rs::pub(in crate::smartcontracts::isi) fn execute_verified_controlled_waterfall_batch(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {"]
  model := exec
  characterization := [ok]
  effects := [effects_]
  authority := [authority]
  conservation := [conservation]
  invariant := [invariant]

end Iroha.Isi.Custody.Locks.Native.ControlledExpire
