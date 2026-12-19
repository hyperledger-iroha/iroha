import Iroha.Isi.Custody.SettlementFxPair

/-! FX settlement prepares the price and both legs, prepares the successor usage registry,
executes the signed source payment and reserve release, and only then installs usage and its
receipt. The event buffers and local allocator are projected as in SettlementFxRegistry. -/
namespace Iroha.Isi.Custody.Settlement.Fx.Pricing
open Combined (assetLens project sync)

def usedRegistry (r : Registry) (s : Price) : Registry :=
  {r with usage := fun i => if i = s.policy.policyId then some s.next else r.usage i}

def receipt (c : Context) (a : AccountId) (i : Instruction) (p : Price) : Receipt :=
  ⟨a,p.policy.policyId,p.policy.revision,i.evidence,p.rate,p.recorded,p.policy.sourceSpace,
   p.policy.destinationSpace,p.first,p.second,c.height,c.blockHash,(min (2^64-1) c.creationMs).toUInt64⟩

def after (c : Context) (a : AccountId) (i : Instruction) (s : Price) (r : Registry) (f : Full) : Full :=
  let b := f.localState
  let b' := {b with
    fx := install (usedRegistry r s) b.fx
    receipts := fun k => if k = i.id then some (.inl (receipt c a i s)) else b.receipts k}
  {f with localState := b'}

def exec (c : Context) (a : AccountId) (i : Instruction) : Prog Full Unit := do
  let s ← settlePrice c a i
  let before ← view
  let cx := (policyWorld before).fam
  let _ ← (preparePair cx a s).lift assetLens
  let w ← view
  let r ← expect (getRegistry w.fam.localState.fx) .malformed
  require (w.fam.localState.fx.graphPool == w.fam.localState.fx.committeePool) .policy
  (applyPair cx a s).lift assetLens
  modifyFam (after c a i s r)

def Success (c : Context) (a : AccountId) (i : Instruction) (w v : World Full) : Prop :=
  ∃ s, pricing c a i w = .ok s ∧
  let cx := (policyWorld w).fam
  ∃ ps n, Pair cx a s (project assetLens w) ps n ∧
  ∃ r, getRegistry w.fam.localState.fx = some r ∧ w.fam.localState.fx.graphPool = w.fam.localState.fx.committeePool ∧
  ∃ m, Applied cx a s n m ∧ v = ⟨m.ledger,m.authz,after c a i s r ⟨w.fam.localState,m.fam⟩⟩

theorem ok (c a i w v) : (exec c a i).run w = .ok ((),v) ↔ Success c a i w v := by
  isi_ok [exec,Success,price_ok,Combined.lifted_ok,pair_ok,apply_ok,assetLens,project,sync]
  constructor
  · rintro ⟨s,hs,ps,_,⟨n,hn,rfl⟩,r,hr,hp,_,⟨m,hm,rfl⟩,hv⟩
    exact ⟨s,hs,ps,n,hn,r,hr,hp,m,hm,hv⟩
  · rintro ⟨s,hs,ps,n,hn,r,hr,hp,m,hm,hv⟩
    exact ⟨s,hs,ps,_,⟨n,hn,rfl⟩,r,hr,hp,_,⟨m,hm,rfl⟩,hv⟩

theorem within (c a i) : (exec c a i).Within Effects.transfers := by
  unfold exec settlePrice
  effects [Iroha.Isi.Asset.readResult_within,Prog.Within.lift assetLens (pair_within ..),
    Prog.Within.lift assetLens (apply_within ..)]

theorem authority (h : (exec c a i).run w = .ok ((),v)) : i.id.owner = a := by
  obtain ⟨s,hs,_⟩ := (ok ..).1 h
  exact (source_authority _ _ _ _ s hs).1

theorem conservation (h : (exec c a i).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply :=
  (within ..).supply_eq rfl rfl rfl h

theorem fresh_receipt (h : (exec c a i).run w = .ok ((),v)) :
    w.fam.localState.receipts i.id = none ∧ ∃ s r, v.fam.localState.receipts i.id = some (.inl (receipt c a i s)) ∧
    getRegistry v.fam.localState.fx = some r ∧ r.usage s.policy.policyId = some s.next ∧
    ∀ j, j ≠ i.id → v.fam.localState.receipts j = w.fam.localState.receipts j := by
  obtain ⟨s,hs,_,_,_,r,_,_,m,_,rfl⟩ := (ok ..).1 h
  exact ⟨(source_authority _ _ _ _ _ hs).2,s,usedRegistry r s,by simp [after],rfl,by simp [usedRegistry],
    fun j hj => by simp [after,hj]⟩

theorem rollback (h : (exec c a i).run w = .error e) : Tx.apply [exec c a i] w = w := by
  apply Tx.atomic (e := e)
  change ((exec c a i).bind (fun _ => Prog.ret ())).run w = _
  rw [run_bind',h]

isi "iroha.settlement" / "SettleFxCorridor" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for SettleFxCorridor",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_fx_settlement_preconditions(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_fx_oracle_evidence(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn exact_fx_destination_amount(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn next_fx_corridor_usage(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_receipt(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_native_fx_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_native_fx_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPair {",
    "crates/iroha_core/src/state/parameter_publication.rs::fn prepare_fx_usage_parameter_change(",
    "crates/iroha_core/src/state/parameter_publication.rs::fn install_parameter_change("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [fresh_receipt]
  property := [rollback]

end Iroha.Isi.Custody.Settlement.Fx.Pricing
