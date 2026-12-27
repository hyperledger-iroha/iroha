import Iroha.Isi.Asset.NumericFee
import Iroha.Isi.Asset.NumericCredit

/-! Generic numeric mint under initial-executor authority. The admitted destination may cost
the authority a movement or a burn. The actual mint increases both the credited balance and
the definition total by the same exact quantity. Mintability counts calls, independently of
their quantities. -/
namespace Iroha.Isi.Asset.Numeric

def mintPre (w : W) (k : AssetKey) (q : Nat) : Except Err AssetKey := do
  check (q != 0)
  let s ← routedSupply w k
  check (w.fam.custody.games s.account).isNone
  noFx w.fam.custody s
  check (!w.fam.custody.sccpRoutes.contains s.account)
  check (!w.fam.custody.vaults s.account)
  return s

def mintPolicy (w : W) (k : AssetKey) (q : Nat) : Except Err Unit := do
  let sp ← lookup (w.ledger.spec k.definition)
  check (sp.admits q) .spec
  check (transparent (w.fam.privacy k.definition) w.fam.maintenance.height)
  usePolicy w k.definition [k] q

def Mint.exec (a : AccountId) (k : AssetKey) (q : Nat) : Prog State Unit := do
  let w ← view
  require (ownerKnown w a k true) .notFound
  require (supplyAuthority w a k true) .unauthorized
  let s ← readResult (mintPre w k q)
  admit a k.account (some (k.definition,q))
  let _ ← read fun v => mintPolicy v s q
  useMintability k.definition
  credit s q

def Mint.Transition (a : AccountId) (k : AssetKey) (q : Nat) (w v : W) : Prop :=
  ∃ s m n, mintPre w k q = .ok s ∧
    (admit a k.account (some (k.definition,q))).run w = .ok ((),m) ∧
    mintPolicy m s q = .ok () ∧ (useMintability k.definition).run m = .ok ((),n) ∧
    CreditSuccess s q n v

theorem Mint.ok (a k q w v) :
    (Mint.exec a k q).run w = .ok ((),v) ↔
      ownerKnown w a k true ∧ supplyAuthority w a k true ∧ Mint.Transition a k q w v := by
  isi_ok [Mint.exec,Mint.Transition,readResult_ok,read_ok,credit_ok]
  grind

def mintClass : Effects :=
  {fam := true, moves := true, mints := true, burns := true, authz := true, registers := true}

theorem Mint.within (a k q) : (Mint.exec a k q).Within mintClass := by
  have token (d) : (useMintability d).Within mintClass := mutate_within mintClass rfl _
  unfold Mint.exec
  effects [readResult_within,read_within,admit_within mintClass rfl rfl rfl rfl rfl,
    token,credit_within mintClass rfl rfl rfl]

theorem Mint.authority (a k q w v) (h : (Mint.exec a k q).run w = .ok ((),v)) :
    supplyAuthority w a k true := ((Mint.ok ..).mp h).2.1

theorem Mint.positive (a k q w v) (h : (Mint.exec a k q).run w = .ok ((),v)) : q ≠ 0 := by
  obtain ⟨_,_,_,_,_,hp,_⟩ := (Mint.ok ..).mp h
  intro hz
  simp [mintPre,hz,check,Bind.bind,Except.bind] at hp

/-- Receipt, fee, and settlement effects precede the principal. The witnesses are tied to the
actual admission, projected credit and materialization of this same run. -/
theorem Mint.conservation (a k q w v) (h : (Mint.exec a k q).run w = .ok ((),v)) :
    ∃ s m n x b, mintPre w k q = .ok s ∧ (admit a k.account (some (k.definition,q))).run w = .ok ((),m) ∧
      (useMintability k.definition).run m = .ok ((),n) ∧ creditPre n s q = .ok x ∧
      (settle x.1).run n = .ok ((),b) ∧
      (∀ d, v.ledger.supply d = if d = x.1.definition then b.ledger.supply d + q else b.ledger.supply d) ∧
      (∀ j, v.ledger.amount j = if j = x.1 then b.ledger.amount j + q else b.ledger.amount j) := by
  obtain ⟨_,_,s,m,n,hs,ha,_,ht,x,b,l,hx,hb,_,hm,ho⟩ := (Mint.ok ..).mp h
  obtain ⟨_,_,rfl⟩ := mutate_ok.mp ho
  obtain ⟨_,_,_,_,st,bal⟩ := Ledger.mint_ok hm
  exact ⟨s,m,n,x,b,hs,ha,ht,hx,hb,st,bal⟩

theorem Mint.token (a k q w v) (h : (Mint.exec a k q).run w = .ok ((),v)) :
    ∃ m n, (admit a k.account (some (k.definition,q))).run w = .ok ((),m) ∧
      (useMintability k.definition).run m = .ok ((),n) ∧
      (MintCache.Coherent m.fam → MintCache.Coherent n.fam ∧
        ∀ j, remaining (m.fam.mintability k.definition) = some j →
          ∃ i, remaining (n.fam.mintability k.definition) = some i ∧ j = i+1) := by
  obtain ⟨_,_,_,m,n,_,ha,_,ht,_⟩ := (Mint.ok ..).mp h
  exact ⟨m,n,ha,ht,fun hc => ⟨token_cache_preserved ht hc,fun _ => token_spent ht hc⟩⟩

isi "iroha.mint" / "Asset" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for Mint<Quantity, Asset>",
    "crates/iroha_core/src/state.rs::fn stored_asset_definition<'world>(",
    "crates/iroha_core/src/state.rs::pub(crate) fn asset_quantity_fields<'world>(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_mint_asset(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/state.rs::pub fn mintable_for(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn assert_can_mint_cached(",
    "crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn asset_definition_metadata_mut(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn consume_one(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn precheck_numeric_asset_credit_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_numeric_asset_holding_limit_for_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_credit_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_supply_quantity_candidate<T>(",
    "crates/iroha_core/src/state.rs::pub(crate) fn precheck_asset_total_amount_change(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(super) fn ensure_receiving_account(",
    "crates/iroha_core/src/retail_fee.rs::pub fn projected_balance(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn assert_numeric_spec_with(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_usage_policy_for_accounts<'a>(",
    "crates/iroha_core/src/state.rs::pub fn numeric_spec_for(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/retail_fee.rs::fn registry(",
    "crates/iroha_core/src/retail_fee.rs::fn project(",
    "crates/iroha_core/src/retail_fee.rs::fn funds_available(",
    "crates/iroha_core/src/retail_fee.rs::pub fn write_account("]
  model := Mint.exec
  characterization := [Mint.ok]
  effects := [Mint.within]
  authority := [Mint.authority]
  conservation := [Mint.conservation]
  invariant := [Mint.token]
  property := [Mint.positive]

end Iroha.Isi.Asset.Numeric
