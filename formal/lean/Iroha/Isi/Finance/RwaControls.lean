import Iroha.Isi.Finance.RwaLocal

/-! Box registration for controls, redemption and metadata changes. -/
namespace Iroha.Isi.Finance.Rwa

namespace Freeze

def exec (a : AccountId) (id : Id) : Prog Tables Unit := (Local.freeze true).exec a id

theorem ok (a id) (w w' : World Tables) :
    (exec a id).run w = .ok ((),w') ↔ Passed ((Local.freeze true).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.freeze true).guards w.authz a r) ∧
        w' = {w with fam := (Local.freeze true).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id) : (exec a id).Within Effects.tables := Local.within _ _ _

theorem authority (a id) {w w' : World Tables} (h : (exec a id).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ controller w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id) {w w' : World Tables} (h : (exec a id).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

isi "iroha.rwa" / "Freeze" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for FreezeRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_controller_enabled(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_rwa_frozen_index("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]

end Freeze

namespace Unfreeze

def exec (a : AccountId) (id : Id) : Prog Tables Unit := (Local.freeze false).exec a id

theorem ok (a id) (w w' : World Tables) :
    (exec a id).run w = .ok ((),w') ↔ Passed ((Local.freeze false).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.freeze false).guards w.authz a r) ∧
        w' = {w with fam := (Local.freeze false).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id) : (exec a id).Within Effects.tables := Local.within _ _ _

theorem authority (a id) {w w' : World Tables} (h : (exec a id).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ controller w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id) {w w' : World Tables} (h : (exec a id).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

isi "iroha.rwa" / "Unfreeze" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for UnfreezeRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_controller_enabled(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_rwa_frozen_index("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]

end Unfreeze

namespace Hold

def exec (a : AccountId) (id : Id) (q : Quantity) : Prog Tables Unit := (Local.hold q).exec a id

theorem ok (a id q) (w w' : World Tables) :
    (exec a id q).run w = .ok ((),w') ↔ Passed ((Local.hold q).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.hold q).guards w.authz a r) ∧
        w' = {w with fam := (Local.hold q).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id q) : (exec a id q).Within Effects.tables := Local.within _ _ _

theorem authority (a id q) {w w' : World Tables} (h : (exec a id q).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ controller w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id q) {w w' : World Tables} (h : (exec a id q).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

isi "iroha.rwa" / "Hold" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for HoldRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_controller_enabled(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_matches_spec("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]

end Hold

namespace Release

def exec (a : AccountId) (id : Id) (q : Quantity) : Prog Tables Unit := (Local.release q).exec a id

theorem ok (a id q) (w w' : World Tables) :
    (exec a id q).run w = .ok ((),w') ↔ Passed ((Local.release q).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.release q).guards w.authz a r) ∧
        w' = {w with fam := (Local.release q).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id q) : (exec a id q).Within Effects.tables := Local.within _ _ _

theorem authority (a id q) {w w' : World Tables} (h : (exec a id q).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ controller w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id q) {w w' : World Tables} (h : (exec a id q).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

isi "iroha.rwa" / "Release" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for ReleaseRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_controller_enabled(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_matches_spec("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]

end Release

namespace Redeem

def exec (a : AccountId) (id : Id) (q : Quantity) : Prog Tables Unit := (Local.redeem q).exec a id

theorem ok (a id q) (w w' : World Tables) :
    (exec a id q).run w = .ok ((),w') ↔ Passed ((Local.redeem q).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.redeem q).guards w.authz a r) ∧
        w' = {w with fam := (Local.redeem q).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id q) : (exec a id q).Within Effects.tables := Local.within _ _ _

theorem authority (a id q) {w w' : World Tables} (h : (exec a id q).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ authorized w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id q) {w w' : World Tables} (h : (exec a id q).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

theorem exact_debit (a id q) {w w' : World Tables} (h : (exec a id q).run w = .ok ((),w')) :
    ∃ r r', w.fam.rows id = some r ∧ w'.fam.rows id = some r' ∧
      r'.quantity + q.val = r.quantity ∧ r'.held = r.held ∧ thawed w.authz a r = true :=
  Local.redeem_exact _ _ _ h

isi "iroha.rwa" / "Redeem" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for RedeemRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_owner_or_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_matches_spec(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_available(",
    "crates/iroha_data_model/src/rwa.rs::pub fn available_quantity("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]
  conservation := [exact_debit]

end Redeem

namespace SetControls

def exec (a : AccountId) (id : Id) (c : Controls) : Prog Tables Unit := (Local.controls c).exec a id

theorem ok (a id c) (w w' : World Tables) :
    (exec a id c).run w = .ok ((),w') ↔ Passed ((Local.controls c).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.controls c).guards w.authz a r) ∧
        w' = {w with fam := (Local.controls c).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id c) : (exec a id c).Within Effects.tables := Local.within _ _ _

theorem authority (a id c) {w w' : World Tables} (h : (exec a id c).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ authorized w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id c) {w w' : World Tables} (h : (exec a id c).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

isi "iroha.rwa" / "SetControls" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for SetRwaControls {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_owner_or_controller("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]

end SetControls

namespace SetKeyValue

def exec (a : AccountId) (id : Id) (k v : String) : Prog Tables Unit := (Local.setField k v).exec a id

theorem ok (a id k v) (w w' : World Tables) :
    (exec a id k v).run w = .ok ((),w') ↔ Passed ((Local.setField k v).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.setField k v).guards w.authz a r) ∧
        w' = {w with fam := (Local.setField k v).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id k v) : (exec a id k v).Within Effects.tables := Local.within _ _ _

theorem authority (a id k v) {w w' : World Tables} (h : (exec a id k v).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ authorized w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id k v) {w w' : World Tables} (h : (exec a id k v).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

isi "iroha.rwa" / "SetKeyValue" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for SetKeyValue<Rwa> {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_owner_or_controller(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]

end SetKeyValue

namespace RemoveKeyValue

def exec (a : AccountId) (id : Id) (k : String) : Prog Tables Unit := (Local.removeField k).exec a id

theorem ok (a id k) (w w' : World Tables) :
    (exec a id k).run w = .ok ((),w') ↔ Passed ((Local.removeField k).before w.fam) ∧
      ∃ r, w.fam.rows id = some r ∧ Passed ((Local.removeField k).guards w.authz a r) ∧
        w' = {w with fam := (Local.removeField k).after w.fam id r} := Local.ok _ _ _ _ _

theorem effect (a id k) : (exec a id k).Within Effects.tables := Local.within _ _ _

theorem authority (a id k) {w w' : World Tables} (h : (exec a id k).run w = .ok ((),w')) :
    ∃ r, w.fam.rows id = some r ∧ authorized w.authz a r = true :=
  Local.authority _ _ _ h

theorem covered (a id k) {w w' : World Tables} (h : (exec a id k).run w = .ok ((),w')) :
    HeldCovered w.fam → HeldCovered w'.fam := Local.covered _ _ _ h

isi "iroha.rwa" / "RemoveKeyValue" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for RemoveKeyValue<Rwa> {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_owner_or_controller("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  invariant := [covered]

end RemoveKeyValue

end Iroha.Isi.Finance.Rwa
