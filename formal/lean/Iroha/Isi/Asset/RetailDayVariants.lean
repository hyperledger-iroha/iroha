import Iroha.Isi.Asset.RetailDayNative

/-! Concrete monetary handlers share the underlying numeric, DAY and transcript state.
`exactPolicy` and `exactActivation` describe completed reads of their physical keys.
Local allocation refusals defer an attempt before it can consume an operation digest. -/
namespace Iroha.Isi.Asset.RetailDay

namespace MintToReserve

def run (a : AccountId) (d : AssetDefId) (r : Option AccountId) (amount digest : Nat) :
    Prog Numeric.State Unit := Native.run a ⟨d,.mintToReserve,r,amount,digest⟩

theorem ok_iff (a d r amount digest) (w v : Numeric.W) :
    (run a d r amount digest).run w = .ok ((),v) ↔
    ∃ args m, authorize w.fam.retail a ⟨d,.mintToReserve,r,amount,digest⟩ = .ok args ∧
      Native.Succeeded a .mintToReserve args.2 amount w m ∧
      v = {m with fam := Native.store m.fam ⟨d,.mintToReserve,r,amount,digest⟩} := Native.run_ok ..

theorem within_class (a d r amount digest) : (run a d r amount digest).Within (classFor .mintToReserve) :=
  Native.run_within a ⟨d,.mintToReserve,r,amount,digest⟩ 

theorem authorized {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    ∃ args, authorize w.fam.retail a ⟨d,.mintToReserve,r,amount,digest⟩ = .ok args ∧
      permitted args.1 .mintToReserve r a := Native.authorized h

theorem digest_consumed {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    v.fam.retail.rows (.operation d digest) = .stored (.operation ⟨d,.mintToReserve,r,amount,digest⟩) :=
  Native.stored h

theorem no_replay {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v))
    (b purpose retail amount' z) : (Native.run b ⟨d,purpose,retail,amount',digest⟩).run v ≠ .ok ((),z) :=
  Native.noReplay h rfl rfl


theorem conservation {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    ∃ (k : AssetKey) (m : Numeric.W), v.ledger.supply k.definition = w.ledger.supply k.definition + amount ∧
      v.ledger.amount k = m.ledger.amount k + amount ∧ ∀ d', d' ≠ k.definition → v.ledger.supply d' = w.ledger.supply d' := by
  obtain ⟨args,m,_,body,rfl⟩ := (ok_iff ..).1 h
  exact Native.issue_value (v := m) (a := a) (call := args.2) body

isi "iroha.asset.retail_day.monetary_movement.v1" / "MintToReserve" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/retail_daily_limit.rs::impl Execute for RetailMonetaryMovementV1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_retail_reserve_mint(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn exact_retail_reserve_policy(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn policy_for_exact_in_transaction(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_for_exact_with<",
    "crates/iroha_data_model/src/asset/retail_daily_limit.rs::pub fn retail_state_lookup_v1(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_digest(",
    "crates/iroha_core/src/state/canonical_text_digest.rs::impl<K, V: Clone> Recent<K, V> {",
    "crates/iroha_core/src/state/canonical_text_digest.rs::pub(super) fn retail_activation_lookup(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn activation_for_exact_attempt(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn monetary_operation_exists("]
  model := run
  characterization := [ok_iff]
  effects := [within_class]
  authority := [authorized]
  invariant := [digest_consumed,no_replay]
  conservation := [conservation]

end MintToReserve

namespace BurnReserve

def run (a : AccountId) (d : AssetDefId) (r : Option AccountId) (amount digest : Nat) :
    Prog Numeric.State Unit := Native.run a ⟨d,.burnReserve,r,amount,digest⟩

theorem ok_iff (a d r amount digest) (w v : Numeric.W) :
    (run a d r amount digest).run w = .ok ((),v) ↔
    ∃ args m, authorize w.fam.retail a ⟨d,.burnReserve,r,amount,digest⟩ = .ok args ∧
      Native.Succeeded a .burnReserve args.2 amount w m ∧
      v = {m with fam := Native.store m.fam ⟨d,.burnReserve,r,amount,digest⟩} := Native.run_ok ..

theorem within_class (a d r amount digest) : (run a d r amount digest).Within (classFor .burnReserve) :=
  Native.run_within a ⟨d,.burnReserve,r,amount,digest⟩ 

theorem authorized {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    ∃ args, authorize w.fam.retail a ⟨d,.burnReserve,r,amount,digest⟩ = .ok args ∧
      permitted args.1 .burnReserve r a := Native.authorized h

theorem digest_consumed {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    v.fam.retail.rows (.operation d digest) = .stored (.operation ⟨d,.burnReserve,r,amount,digest⟩) :=
  Native.stored h

theorem no_replay {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v))
    (b purpose retail amount' z) : (Native.run b ⟨d,purpose,retail,amount',digest⟩).run v ≠ .ok ((),z) :=
  Native.noReplay h rfl rfl


theorem conservation {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    ∃ (k : AssetKey) (m : Numeric.W), v.ledger.supply k.definition + amount = w.ledger.supply k.definition ∧
      v.ledger.amount k + amount = m.ledger.amount k ∧ ∀ d', d' ≠ k.definition → v.ledger.supply d' = w.ledger.supply d' := by
  obtain ⟨args,m,_,body,rfl⟩ := (ok_iff ..).1 h
  exact Native.retire_value (v := m) (a := a) (call := args.2) body

isi "iroha.asset.retail_day.monetary_movement.v1" / "BurnReserve" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/retail_daily_limit.rs::impl Execute for RetailMonetaryMovementV1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_retail_reserve_burn(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn exact_retail_reserve_policy(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn policy_for_exact_in_transaction(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_for_exact_with<",
    "crates/iroha_data_model/src/asset/retail_daily_limit.rs::pub fn retail_state_lookup_v1(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_digest(",
    "crates/iroha_core/src/state/canonical_text_digest.rs::impl<K, V: Clone> Recent<K, V> {",
    "crates/iroha_core/src/state/canonical_text_digest.rs::pub(super) fn retail_activation_lookup(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn activation_for_exact_attempt(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn monetary_operation_exists("]
  model := run
  characterization := [ok_iff]
  effects := [within_class]
  authority := [authorized]
  invariant := [digest_consumed,no_replay]
  conservation := [conservation]

end BurnReserve

namespace CreditRetail

def run (a : AccountId) (d : AssetDefId) (r : Option AccountId) (amount digest : Nat) :
    Prog Numeric.State Unit := Native.run a ⟨d,.creditRetail,r,amount,digest⟩

theorem ok_iff (a d r amount digest) (w v : Numeric.W) :
    (run a d r amount digest).run w = .ok ((),v) ↔
    ∃ args m, authorize w.fam.retail a ⟨d,.creditRetail,r,amount,digest⟩ = .ok args ∧
      Native.Succeeded a .creditRetail args.2 amount w m ∧
      v = {m with fam := Native.store m.fam ⟨d,.creditRetail,r,amount,digest⟩} := Native.run_ok ..

theorem within_class (a d r amount digest) : (run a d r amount digest).Within (classFor .creditRetail) :=
  Native.run_within a ⟨d,.creditRetail,r,amount,digest⟩ 

theorem authorized {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    ∃ args, authorize w.fam.retail a ⟨d,.creditRetail,r,amount,digest⟩ = .ok args ∧
      permitted args.1 .creditRetail r a := Native.authorized h

theorem digest_consumed {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    v.fam.retail.rows (.operation d digest) = .stored (.operation ⟨d,.creditRetail,r,amount,digest⟩) :=
  Native.stored h

theorem no_replay {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v))
    (b purpose retail amount' z) : (Native.run b ⟨d,purpose,retail,amount',digest⟩).run v ≠ .ok ((),z) :=
  Native.noReplay h rfl rfl


theorem conservation {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v))
    (ks : List AssetKey) (hn : ks.Nodup) (hk : ∀ k ∈ touchedKeys ((run a d r amount digest).trace w), k ∈ ks)
    (hb : w.ledger.Backed ks) (b : AssetDefId) :
    v.ledger.supply = w.ledger.supply ∧ v.ledger.total b ks = w.ledger.total b ks :=
  ⟨(within_class ..).supply_eq rfl rfl rfl h,(within_class ..).total_eq rfl rfl rfl h hn hk hb b⟩

isi "iroha.asset.retail_day.monetary_movement.v1" / "CreditRetail" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/retail_daily_limit.rs::impl Execute for RetailMonetaryMovementV1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_retail_monetary_transfer(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn policy_for_exact_in_transaction(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_for_exact_with<",
    "crates/iroha_data_model/src/asset/retail_daily_limit.rs::pub fn retail_state_lookup_v1(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_digest(",
    "crates/iroha_core/src/state/canonical_text_digest.rs::impl<K, V: Clone> Recent<K, V> {",
    "crates/iroha_core/src/state/canonical_text_digest.rs::pub(super) fn retail_activation_lookup(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn activation_for_exact_attempt(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn monetary_operation_exists("]
  model := run
  characterization := [ok_iff]
  effects := [within_class]
  authority := [authorized]
  invariant := [digest_consumed,no_replay]
  conservation := [conservation]

end CreditRetail

namespace DefundRetail

def run (a : AccountId) (d : AssetDefId) (r : Option AccountId) (amount digest : Nat) :
    Prog Numeric.State Unit := Native.run a ⟨d,.defundRetail,r,amount,digest⟩

theorem ok_iff (a d r amount digest) (w v : Numeric.W) :
    (run a d r amount digest).run w = .ok ((),v) ↔
    ∃ args m, authorize w.fam.retail a ⟨d,.defundRetail,r,amount,digest⟩ = .ok args ∧
      Native.Succeeded a .defundRetail args.2 amount w m ∧
      v = {m with fam := Native.store m.fam ⟨d,.defundRetail,r,amount,digest⟩} := Native.run_ok ..

theorem within_class (a d r amount digest) : (run a d r amount digest).Within (classFor .defundRetail) :=
  Native.run_within a ⟨d,.defundRetail,r,amount,digest⟩ 

theorem authorized {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    ∃ args, authorize w.fam.retail a ⟨d,.defundRetail,r,amount,digest⟩ = .ok args ∧
      permitted args.1 .defundRetail r a := Native.authorized h

theorem digest_consumed {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v)) :
    v.fam.retail.rows (.operation d digest) = .stored (.operation ⟨d,.defundRetail,r,amount,digest⟩) :=
  Native.stored h

theorem no_replay {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v))
    (b purpose retail amount' z) : (Native.run b ⟨d,purpose,retail,amount',digest⟩).run v ≠ .ok ((),z) :=
  Native.noReplay h rfl rfl


theorem conservation {a d r amount digest w v} (h : (run a d r amount digest).run w = .ok ((),v))
    (ks : List AssetKey) (hn : ks.Nodup) (hk : ∀ k ∈ touchedKeys ((run a d r amount digest).trace w), k ∈ ks)
    (hb : w.ledger.Backed ks) (b : AssetDefId) :
    v.ledger.supply = w.ledger.supply ∧ v.ledger.total b ks = w.ledger.total b ks :=
  ⟨(within_class ..).supply_eq rfl rfl rfl h,(within_class ..).total_eq rfl rfl rfl h hn hk hb b⟩

isi "iroha.asset.retail_day.monetary_movement.v1" / "DefundRetail" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/retail_daily_limit.rs::impl Execute for RetailMonetaryMovementV1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_retail_monetary_transfer(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn policy_for_exact_in_transaction(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_for_exact_with<",
    "crates/iroha_data_model/src/asset/retail_daily_limit.rs::pub fn retail_state_lookup_v1(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_digest(",
    "crates/iroha_core/src/state/canonical_text_digest.rs::impl<K, V: Clone> Recent<K, V> {",
    "crates/iroha_core/src/state/canonical_text_digest.rs::pub(super) fn retail_activation_lookup(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn activation_for_exact_attempt(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn monetary_operation_exists("]
  model := run
  characterization := [ok_iff]
  effects := [within_class]
  authority := [authorized]
  invariant := [digest_consumed,no_replay]
  conservation := [conservation]

end DefundRetail

end Iroha.Isi.Asset.RetailDay
