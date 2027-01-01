import Iroha.Isi.Custody.RepoSpec
import Iroha.Isi.Custody.RepoLifecycle
import Iroha.Isi.Custody.SettlementWorld

/-! Repo execution composes native preconditions with the explicit-bilateral asset kernel and
updates the agreement and its three indexes only after both movements finish. Participant
notifications are omitted from state. -/

namespace Iroha.Isi.Custody.Repo
open Settlement (Combined)
open Settlement.Combined (localLens assetLens project sync)
abbrev AssetExec := Settlement.AssetPair.Identity
abbrev Full := Combined State

def settlePlan (env : AssetExec) (a : AccountId) (p : Plan) : Prog Full Unit := do
  (Settlement.AssetPair.exec env .repo p.binding a p.cash p.collateral).lift assetLens
  modifyFam fun f => {f with localState := store f.localState p.nextRow}

def Settled (env : AssetExec) (a : AccountId) (p : Plan) (w v : World Full) : Prop :=
  ∃ n, Settlement.AssetPair.Applied env .repo p.binding a p.cash p.collateral (project assetLens w) n ∧
    v = ⟨n.ledger,n.authz,⟨store w.fam.localState p.nextRow,n.fam⟩⟩

theorem settlePlan_ok (env a p w v) {u : Unit} :
    (settlePlan env a p).run w = .ok (u,v) ↔ Settled env a p w v := by
  cases u
  isi_ok [settlePlan,Settled,Combined.lifted_ok,Settlement.AssetPair.exec_ok, sync, assetLens]
  grind

theorem settlePlan_within (ev a p) : (settlePlan ev a p).Within Effects.transfers := by
  unfold settlePlan
  effects [Prog.Within.lift assetLens (Settlement.AssetPair.exec_within ..)]

def Opening.exec (e : Encoding) (env : AssetExec) (a : AccountId) (t : Terms) (tm : Nat) : Prog Full Unit := do
  let p ← (Opening.prepare e a t tm).lift localLens
  settlePlan env a p

def Closing.exec (e : Encoding) (env : AssetExec) (a : AccountId) (id tm : Nat) : Prog Full Unit := do
  let p ← (Closing.prepare e a id tm).lift localLens
  settlePlan env a p

theorem Opening.exec_ok (e env a t tm w v) : (Opening.exec e env a t tm).run w = .ok ((),v) ↔
    ∃ p, initiation e a t tm (project localLens w) p ∧ Settled env a p w v := by
  isi_ok [Opening.exec,Combined.lifted_ok,Opening.ok,settlePlan_ok,project,sync,localLens]

theorem Closing.exec_ok (e env a id tm w v) : (Closing.exec e env a id tm).run w = .ok ((),v) ↔
    ∃ p, reversal e a id tm (project localLens w) p ∧ Settled env a p w v := by
  isi_ok [Closing.exec,Combined.lifted_ok,Closing.ok,settlePlan_ok,project,sync,localLens]

theorem Opening.exec_within (e env a t tm) : (Opening.exec e env a t tm).Within Effects.transfers := by
  unfold Opening.exec; effects [Prog.Within.lift localLens (Opening.within ..),settlePlan_within]

theorem Closing.exec_within (e env a id tm) : (Closing.exec e env a id tm).Within Effects.transfers := by
  unfold Closing.exec; effects [Prog.Within.lift localLens (Closing.within ..),settlePlan_within]

theorem Opening.exec_authority {e env a t tm w v} (h : (Opening.exec e env a t tm).run w = .ok ((),v)) :
    a = t.initiator ∧ ∃ p : Plan, Settlement.selectSource e.decode w.authz a ⟨t.initiator,t.id⟩
      (e.initiationHash t) t.counterparty t.cashDef = some p.cash.source ∧
      Settlement.selectSource e.decode w.authz a ⟨t.initiator,t.id⟩ (e.maturityHash t) (holder t)
        t.collateralDef = some p.collateral.destination ∧ v.fam.localState.agreements t.id = some p.nextRow := by
  obtain ⟨p,hp,n,_,rfl⟩ := (Opening.exec_ok ..).1 h
  have run := (Opening.ok e a t tm _ p _).2 ⟨hp,rfl⟩
  obtain ⟨ha,_,_,ht,_,hc,hk⟩ := Opening.consent e a t tm run
  have hi : p.nextRow.id = t.id := congrArg Terms.id ht
  exact ⟨ha,p,hc,hk,by simp [store,hi]⟩

theorem Closing.exec_authority {e env a id tm w v} (h : (Closing.exec e env a id tm).run w = .ok ((),v)) :
    ∃ g now, w.fam.localState.agreements id = some g ∧ participant g a ∧ blockTime tm = some now ∧
      (now < g.maturity → g.earlyRepayment ∧ a = g.initiator) ∧
      v.fam.localState.agreements g.id = some {g with settled := some (min now g.maturity)} := by
  obtain ⟨p,hp,n,_,rfl⟩ := (Closing.exec_ok ..).1 h
  have run := (Closing.ok e a id tm _ p _).2 ⟨hp,rfl⟩
  obtain ⟨g,now,hg,_,ha,hn,early,next,_⟩ := Closing.accepted_time run
  exact ⟨g,now,hg,ha,hn,early,by simp [store,next]⟩

theorem Opening.step {e env a t tm w v} (h : (Opening.exec e env a t tm).run w = .ok ((),v)) :
    Step w.fam.localState v.fam.localState := by
  obtain ⟨p,hp,n,_,rfl⟩ := (Opening.exec_ok ..).1 h
  exact .initiate e a t tm (project localLens w) p ((Opening.ok ..).2 ⟨hp,rfl⟩)

theorem Closing.step {e env a id tm w v} (h : (Closing.exec e env a id tm).run w = .ok ((),v)) :
    Step w.fam.localState v.fam.localState := by
  obtain ⟨p,hp,n,_,rfl⟩ := (Closing.exec_ok ..).1 h
  exact .reverse e a id tm (project localLens w) p ((Closing.ok ..).2 ⟨hp,rfl⟩)

theorem Opening.conservation {e env a t tm w v} (h : (Opening.exec e env a t tm).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (Opening.exec_within ..).supply_eq rfl rfl rfl h

theorem Closing.conservation {e env a id tm w v} (h : (Closing.exec e env a id tm).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (Closing.exec_within ..).supply_eq rfl rfl rfl h

isi "iroha.repo" / "Initiate" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/repo.rs::impl Execute for RepoInstructionBox",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::impl Execute for RepoIsi",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn ensure_accounts(",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::impl VerifiedRepoNumericPair",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn ensure_explicit_governance(",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_repo_numeric_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_bilateral_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_authorized_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovementBatch",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_repo_agreement_entry(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::pub(super) fn ensure_bilateral_counterparty_consent(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_consent_sources(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := Opening.exec
  characterization := [Opening.exec_ok]
  effects := [Opening.exec_within]
  authority := [Opening.exec_authority]
  conservation := [Opening.conservation]
  invariant := [Opening.step]

isi "iroha.repo" / "Reverse" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/repo.rs::impl Execute for RepoInstructionBox",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::impl Execute for ReverseRepoIsi",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn ensure_accounts(",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::impl VerifiedRepoNumericPair",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn expected_cash_settlement(",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn compute_accrued_interest(",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn ensure_agreement_quantities(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_repo_numeric_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_bilateral_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_authorized_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovementBatch",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_repo_agreement_entry(",
    "crates/iroha_data_model/src/repo.rs::pub fn settle("]
  model := Closing.exec
  characterization := [Closing.exec_ok]
  effects := [Closing.exec_within]
  authority := [Closing.exec_authority]
  conservation := [Closing.conservation]
  invariant := [Closing.step]

end Iroha.Isi.Custody.Repo
