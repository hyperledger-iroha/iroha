import Iroha.Isi.Finance.BondFund
import Iroha.Isi.Finance.BondBurn

/-! # Claiming funded and closed bond cash flows

A redemption burns the holder's exact units before payment. Zero payment skips the vault leg.
The entitlement is stamped only on complete success, including the checked totals.
-/
namespace Iroha.Isi.Finance.Bond.ClaimCashflow
open Iroha.Isi.Asset

def retireIf (s : State) (a holder : AccountId) (d : AssetDefId) (f : Flow) (e : Entitlement) :
    Prog Numeric.State Unit := do
  if f.terms.kind == .redemption then
    require (e.units != 0) .policy
    verifiedBurn s .redemption a (key d holder) e.units

def Retired (s : State) (a holder : AccountId) (d : AssetDefId) (f : Flow) (e : Entitlement) (w v : Numeric.W) : Prop :=
  match f.terms.kind with
  | .coupon => v = w
  | .redemption => (e.units != 0) = true ∧ BurnResult s .redemption a (key d holder) e.units w v

theorem retireIf_ok (s a holder d f e w v) {u : Unit} :
    (retireIf s a holder d f e).run w = .ok (u,v) ↔ Retired s a holder d f e w v := by
  cases u
  cases h : f.terms.kind with
  | coupon =>
    simp [retireIf,Retired,h]
    exact eq_comm
  | redemption => simp only [retireIf,Retired,h,beq_self_eq_true,if_true]; isi_ok [verifiedBurn_ok]

def payIf (s : Full) (a holder : AccountId) (d : AssetDefId) (i : Nat) (r : Record) (f : Flow)
    (e : Entitlement) : Prog Numeric.State Unit := do
  if e.amount != 0 then
    let remaining ← expect (checkedSub f.funded f.paid) .arithmetic
    require (e.amount ≤ remaining) .policy
    movement s.book s .payment a d i (key r.terms.payment r.vault) (key r.terms.payment holder)
      e.amount f.funded f.paid

def Paid (s : Full) (a holder : AccountId) (d : AssetDefId) (i : Nat) (r : Record) (f : Flow) (e : Entitlement) (w v : Numeric.W) : Prop :=
  if e.amount = 0 then v = w else
    ∃ remaining, checkedSub f.funded f.paid = some remaining ∧ e.amount ≤ remaining ∧
    MovementResult s.book s .payment a d i (key r.terms.payment r.vault) (key r.terms.payment holder)
      e.amount f.funded f.paid w v

theorem payIf_ok (s a holder d i r f e w v) {u : Unit} :
    (payIf s a holder d i r f e).run w = .ok (u,v) ↔ Paid s a holder d i r f e w v := by
  cases u
  by_cases zero : e.amount = 0
  · simp [payIf,Paid,zero,eq_comm]
  · simp only [payIf,Paid,if_false,bne_iff_ne,ne_eq,zero,not_false_eq_true,if_true]
    isi_ok [movement_ok]

def counters (r : Record) (f : Flow) (e : Entitlement) : Except Err (Nat × Nat × Nat) := do
  let (outstanding,redeemed) ← if f.terms.kind == .redemption then do
    let left ← need (checkedSub r.outstanding e.units)
    let total ← need (checkedAdd r.redeemed e.units)
    pure (left,total)
    else pure (r.outstanding,r.redeemed)
  guardE (f.claimed < maxU32) .arithmetic
  let paid ← need (checkedAdd f.paid e.amount)
  return (outstanding,redeemed,paid)

def after (b : State) (d : AssetDefId) (i : Nat) (holder : AccountId) (r : Record) (f : Flow)
    (e : Entitlement) (totals : Nat × Nat × Nat) : State :=
  let updated := r.setFlow i {f with claimed := f.claimed+1, paid := totals.2.2}
  let next := b.store {updated with outstanding := totals.1, redeemed := totals.2.1}
  next.putEnt d i holder (some {e with claimedAt := some b.now})

def exec (a : AccountId) (d : AssetDefId) (i : Nat) (holder : AccountId) : Prog Full Unit := do
  let w ← view
  let b := w.fam.book
  let r ← expect (b.load d) .notFound
  require (a == holder || a == r.terms.agent) .unauthorized
  let f ← expect r.flows[i]? .notFound
  require f.claimable .policy
  require (f.terms.paymentDate ≤ b.now) .policy
  let e ← expect (b.entitlements d i holder) .notFound
  expectNone e.claimedAt .policy
  (retireIf b a holder d f e).lift numericLens
  (payIf w.fam a holder d i r f e).lift numericLens
  let totals ← fromResult (counters r f e)
  modifyFam fun m => finishBook w.fam m.numeric (after b d i holder r f e totals)

theorem characterization (a d i holder w w') : (exec a d i holder).run w = .ok ((),w') ↔
    ∃ r, w.fam.book.load d = some r ∧ (a = holder ∨ a = r.terms.agent) ∧
    ∃ f, r.flows[i]? = some f ∧ f.claimable ∧ f.terms.paymentDate ≤ w.fam.book.now ∧
    ∃ e, w.fam.book.entitlements d i holder = some e ∧ e.claimedAt = none ∧
    ∃ m, Retired w.fam.book a holder d f e (numericWorld w) m ∧
    ∃ v, Paid w.fam a holder d i r f e m v ∧
    ∃ totals, counters r f e = .ok totals ∧
    w' = ⟨v.ledger,v.authz,finishBook w.fam v.fam (after w.fam.book d i holder r f e totals)⟩ := by
  isi_ok [exec,numeric_lift_ok,retireIf_ok,payIf_ok,liftResult,numericWorld,fromResult_ok]
  constructor
  · rintro ⟨r,hr,ha,f,hf,hc,ht,e,he,hn,_,⟨m,hm,rfl⟩,_,⟨v,hv,rfl⟩,t,hs,hw⟩
    exact ⟨r,hr,ha,f,hf,hc,ht,e,he,hn,m,hm,v,hv,t,hs,hw⟩
  · rintro ⟨r,hr,ha,f,hf,hc,ht,e,he,hn,m,hm,v,hv,t,hs,hw⟩
    exact ⟨r,hr,ha,f,hf,hc,ht,e,he,hn,_,⟨m,hm,rfl⟩,_,⟨v,hv,rfl⟩,t,hs,hw⟩

theorem authority (a d i holder w w') (ok : (exec a d i holder).run w = .ok ((),w')) :
    ∃ r, w.fam.book.load d = some r ∧ (a = holder ∨ a = r.terms.agent) := by
  obtain ⟨r,hr,ha,_⟩ := (characterization ..).1 ok; exact ⟨r,hr,ha⟩

theorem vaults_eq (a d i holder w w') (ok : (exec a d i holder).run w = .ok ((),w')) :
    w'.fam.book.vaults = w.fam.book.vaults := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,rfl⟩ := (characterization ..).1 ok; rfl

theorem no_replay (a another d i holder w w' w'') (ok : (exec a d i holder).run w = .ok ((),w')) :
    (exec another d i holder).run w' ≠ .ok ((),w'') := by
  obtain ⟨_,_,_,_,_,_,_,e,_,_,_,_,_,_,_,_,rfl⟩ := (characterization ..).1 ok
  intro second
  obtain ⟨_,_,_,_,_,_,_,other,he,unclaimed,_⟩ := (characterization ..).1 second
  simp [finishBook,reindex,after,State.putEnt] at he
  subst other
  cases unclaimed

theorem within (a d i holder) : (exec a d i holder).Within burnClass := by
  have retireW (b a h d f e) : (retireIf b a h d f e).Within burnClass := by
    unfold retireIf; effects [verifiedBurn_within]
  have payW (s a h d i r f e) : (payIf s a h d i r f e).Within burnClass := by
    have hm (b s p a d i src dst q u v) : (movement b s p a d i src dst q u v).Within burnClass := by
      apply (movement_within ..).mono (by simp [burnClass]) (by simp [Effects.transfers])
      intro e he; cases e <;> simp_all [Effects.allows,burnClass,Effects.transfers]
    unfold payIf; effects [hm]
  unfold exec
  effects [fromResult_within,Prog.Within.lift numericLens,retireW,payW]

theorem conservation (a d i holder w w') (ok : (exec a d i holder).run w = .ok ((),w')) (asset : AssetDefId) :
    w'.ledger.supply asset + burnedBy asset ((exec a d i holder).trace w) = w.ledger.supply asset :=
  supply_burns (within ..) ok _

private theorem paid_supply {s a holder d i r f e w v}
    (h : Paid s a holder d i r f e w v) : v.ledger.supply = w.ledger.supply := by
  by_cases zero : e.amount = 0
  · simp only [Paid,if_pos zero] at h
    rw [h]
  · simp only [Paid,if_neg zero] at h
    obtain ⟨_,_,_,moved⟩ := h
    exact (movement_within ..).supply_eq rfl rfl rfl ((movement_ok ..).2 moved)

/-- A redemption reduces the supply of this bond by the entitlement's units. A coupon
changes no supply. Payment and all maintenance transfers preserve every other supply. -/
theorem claim_supply (a d i holder w w') (ok : (exec a d i holder).run w = .ok ((),w')) :
    ∃ r f e, w.fam.book.load d = some r ∧ r.flows[i]? = some f ∧
      w.fam.book.entitlements d i holder = some e ∧
      w'.ledger.supply d + (if f.terms.kind = .redemption then e.units else 0) = w.ledger.supply d ∧
      ∀ asset, asset ≠ d → w'.ledger.supply asset = w.ledger.supply asset := by
  obtain ⟨r,hr,_,f,hf,_,_,e,he,_,m,hm,_,hp,_,_,rfl⟩ := (characterization ..).1 ok
  refine ⟨r,f,e,hr,hf,he,?_⟩
  dsimp only
  rw [paid_supply hp]
  cases hk : f.terms.kind with
  | coupon =>
    simp [Retired,hk] at hm
    rw [hm]
    simp [numericWorld]
  | redemption =>
    simp [Retired,hk] at hm
    simpa [numericWorld,key] using burn_exact hm.2

/-- Every positive payment fits inside this flow's unspent funding, independently of the total
balance shared by other flows of the same bond. -/
theorem allocated_cover (a d i holder w w') (ok : (exec a d i holder).run w = .ok ((),w')) :
    ∃ r f e, w.fam.book.load d = some r ∧ r.flows[i]? = some f ∧
      w.fam.book.entitlements d i holder = some e ∧ (e.amount = 0 ∨ f.paid + e.amount ≤ f.funded) := by
  obtain ⟨r,hr,_,f,hf,_,_,e,he,_,m,_,v,hp,_⟩ := (characterization ..).1 ok
  refine ⟨r,f,e,hr,hf,he,?_⟩
  by_cases hz : e.amount = 0
  · exact Or.inl hz
  · simp only [Paid,if_neg hz] at hp
    obtain ⟨left,hs,hle,_⟩ := hp
    obtain ⟨_,_,rfl⟩ := checkedSub_eq_some.1 hs
    exact Or.inr (by omega)

isi "iroha.bond" / "ClaimCashflow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for ClaimBondCashflow",
    "crates/iroha_data_model/src/bond.rs::pub const fn is_claimable(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn cashflow(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_bond_redemption_burn(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_bond_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_checked_numeric_asset_burn(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_supply_quantity_candidate<T>(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_resolved_numeric_asset_transfer_policies(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn precheck_numeric_asset_transfer_delta_exact_with_control_policy(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  conservation := [conservation,claim_supply]
  invariant := [no_replay,allocated_cover]

end Iroha.Isi.Finance.Bond.ClaimCashflow
