import Iroha.Isi.Asset.NumericState

/-! Supply retirement for the initial executor and its shared checked debit. Ordinary burn
accepts a zero amount, requires a stored source row, and removes a stored zero row.
The checked admission-fee burn additionally consumes outbound capacity.
The native frame projection reuses only a digest of an identical ordinary burn.
All policy, checked debit, supply, and event steps below still run per invocation. -/
namespace Iroha.Isi.Asset.Numeric

def routedSupply (w : W) (k : AssetKey) : Except Err AssetKey := do
  Routing.authoritative w.fam.routing w.ledger k.definition
  check (w.fam.custody.bonds k.definition).isNone
  let k ← Routing.resolve w.fam.routing w.ledger k
  ordinaryRetail w k
  return k

/-- `ensure_reward_custody_debit`: an absent balance reads as zero, and a debit beyond it is an
invariant violation ("insufficient fee custody balance"), not a numeric error. -/
def rewardDebit (w : W) (k : AssetKey) (q : Nat) : Except Err Unit := do
  let remaining ← lookup (checkedSub (w.ledger.amount k) q) .policy
  reserveFloor w.fam.custody w.ledger k remaining

def ordinaryBurnPre (w : W) (k : AssetKey) (q : Nat) : Except Err AssetKey := do
  let s ← routedSupply w k
  rewardDebit w s q
  let sp ← lookup (w.ledger.spec k.definition)
  check (sp.admits q) .spec
  usePolicy w k.definition [s] q
  noNative w.fam.custody s
  noFx w.fam.custody s
  noSora w.fam.custody s
  noKagemusha w.fam.custody s
  check (!w.fam.custody.sccpRoutes.contains s.account)
  return s

def debitChecks (w : W) (s : AssetKey) (q : Nat) : Except Err Nat := do
  let c := w.fam.custody
  check (c.games s.account).isNone
  let sp ← lookup (w.ledger.spec s.definition)
  check (sp.admits q) .spec
  noFx c s
  noSora c s
  noKagemusha c s
  let bal ← lookup (w.ledger.bal s)
  check (sp.admits bal) .spec
  let v ← lookup (checkedSub bal q) .arithmetic
  check (sp.admits v) .spec
  reserveFloor c w.ledger s v
  moderation c s v
  if v != 0 then check (w.ledger.account s.account) .notFound
  return v

def debit (s : AssetKey) (q : Nat) : Prog State Unit := do
  let k ← read fun w => do
    let k ← Routing.resolve w.fam.routing w.ledger s
    noPrivate w k
    return k
  settle k
  let v ← read fun w => debitChecks w k q
  let w ← view
  burn k q
  modifyFam (fun f => holdIndex f w.ledger k true v)
  observe k

theorem debit_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (hb : c.burns = true) (k q) :
    (debit k q).Within c := by
  unfold debit observe
  effects [read_within, settle_within c hf hm, mutate_within c hf, Prog.Within.modifyFam hf,
    fun k q => Prog.Within.burn (σ := State) (c := c) k q hb]

/-- The executor reads the definition's owner before it consults any permission
(`authority_owns_asset_definition`), so an unknown definition is refused as not found; a
permission lookup then reads the authority's account (`authority_has_direct_permission`), so an
unregistered authority that does not own the definition is refused as not found too. Genesis skips
the executor's check, and a burn by the holder of the balance never reaches either lookup. -/
def ownerKnown (w : W) (a : AccountId) (k : AssetKey) (issue : Bool) : Bool :=
  w.fam.maintenance.controls.genesis || (!issue && k.account == a) ||
    ((w.ledger.spec k.definition).isSome &&
      (w.fam.maintenance.controls.owner k.definition == some a || w.ledger.account a))

def Burn.exec (a : AccountId) (k : AssetKey) (q : Nat) : Prog State Unit := do
  let w ← view
  require (ownerKnown w a k false) .notFound
  require (supplyAuthority w a k false) .unauthorized
  let s ← readResult (ordinaryBurnPre w k q)
  debit s q

/-- At the balance/supply write the quantity is removed equally from both. -/
def DebitSuccess (s : AssetKey) (q : Nat) (w v : W) : Prop :=
  ∃ k m n l, (do
      let key ← Routing.resolve w.fam.routing w.ledger s
      noPrivate w key
      pure key) = Except.ok k ∧
    (settle k).run w = .ok ((),m) ∧ debitChecks m k q = .ok n ∧
    m.ledger.burn k q = .ok l ∧
    (observe k).run ⟨l,m.authz,holdIndex m.fam m.ledger k true n⟩ = .ok ((),v)

theorem debit_ok (s q w v) :
    (debit s q).run w = .ok ((),v) ↔ DebitSuccess s q w v := by
  isi_ok [debit, DebitSuccess, read_ok]
  grind

theorem Burn.ok (a k q w w') :
    (Burn.exec a k q).run w = .ok ((),w') ↔
    ownerKnown w a k false ∧ supplyAuthority w a k false ∧
      ∃ s, ordinaryBurnPre w k q = .ok s ∧ DebitSuccess s q w w' := by
  isi_ok [Burn.exec,readResult_ok,debit_ok]

def burnClass : Effects := {fam := true, moves := true, burns := true}

theorem Burn.within (a k q) : (Burn.exec a k q).Within burnClass := by
  unfold Burn.exec
  effects [readResult_within,debit_within burnClass rfl rfl rfl]

theorem Burn.authority (a k q w w') (h : (Burn.exec a k q).run w = .ok ((),w')) :
    supplyAuthority w a k false := ((Burn.ok ..).mp h).2.1

theorem Burn.conservation (a k q w w') (h : (Burn.exec a k q).run w = .ok ((),w')) :
    ∃ s k', ∃ m : W, ordinaryBurnPre w k q = .ok s ∧
      (do let key ← Routing.resolve w.fam.routing w.ledger s; noPrivate w key; pure key) = Except.ok k' ∧
      (settle k').run w = .ok ((),m) ∧ w'.ledger.supply k'.definition + q = w.ledger.supply k'.definition ∧
      w'.ledger.amount k' + q = m.ledger.amount k' ∧
      ∀ d, d ≠ k'.definition → w'.ledger.supply d = w.ledger.supply d := by
  obtain ⟨_,_,s,hpre,k',m,n,l,hresolve,hs,_,hb,ho⟩ := (Burn.ok ..).mp h
  have hs' := (settle_within Effects.transfers rfl rfl k').supply_eq rfl rfl rfl hs
  obtain ⟨_,_,rfl⟩ := mutate_ok.mp ho
  obtain ⟨hq,ht,_,_,_,_,supply,bal⟩ := Ledger.burn_ok hb
  refine ⟨s,k',m,hpre,hresolve,hs,?_,?_,?_⟩
  · change l.supply k'.definition + q = _
    rw [supply,if_pos rfl,Nat.sub_add_cancel ht,hs']
  · simp [bal,hq]
  · intro d hd; simp [supply,hd,hs']

/-- Zero burns still execute the native debit path, including any due maintenance. -/
theorem Burn.zero_supply {a k w v} (h : (Burn.exec a k 0).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := by
  obtain ⟨_,key,_,_,_,_,eq,_,rest⟩ := Burn.conservation _ _ _ _ _ h
  funext d
  by_cases same : d = key.definition
  · simpa [same] using eq
  · exact rest d same

isi "iroha.burn" / "Asset" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for Burn<Quantity, Asset>",
    "crates/iroha_core/src/state.rs::fn stored_asset_definition<'world>(",
    "crates/iroha_core/src/state.rs::pub(crate) fn asset_quantity_fields<'world>(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_burn_asset_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/validation_fee_rewards.rs::pub(crate) fn ensure_reward_custody_debit(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn precheck_numeric_asset_debit(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_debit_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_supply_quantity_candidate<T>(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn supply_frame_digest(",
    "crates/iroha_core/src/fastpq/transfer_digest_plan/accounts.rs::pub(crate) fn burn_frame(",
    "crates/iroha_core/src/fastpq/transfer_digest_plan/accounts.rs::fn find(",
    "crates/iroha_core/src/smartcontracts/isi/asset/quantity_authorization.rs::pub(super) fn supply_context(",
    "crates/iroha_core/src/state.rs::pub(crate) fn precheck_asset_total_amount_change(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn observe_balance(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn assert_numeric_spec_with(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_usage_policy_for_accounts<'a>(",
    "crates/iroha_core/src/state.rs::pub fn numeric_spec_for(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_numeric_asset_transfer_availability(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn check_numeric_asset_availability_for_nonzero_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn active_control_record(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/retail_fee.rs::fn registry(",
    "crates/iroha_core/src/retail_fee.rs::fn project(",
    "crates/iroha_core/src/retail_fee.rs::fn funds_available(",
    "crates/iroha_core/src/retail_fee.rs::pub fn write_account("]
  model := Burn.exec
  characterization := [Burn.ok]
  effects := [Burn.within]
  authority := [Burn.authority]
  conservation := [Burn.conservation,Burn.zero_supply]

end Iroha.Isi.Asset.Numeric
