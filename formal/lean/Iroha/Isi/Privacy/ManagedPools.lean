import Iroha.Isi.Privacy.ManagedFrontier

/-! Governance initializes one proof-managed namespace from ordered genesis leaves. The three
commitment roles (config, FCMP++ tuples and notes) and two nullifier ranges retain their distinct
keys. The config and origin frontier are persisted alongside epoch-one history and head. A local
refusal while reserving output records defers before the modeled transition completes. -/
namespace Iroha.Isi.Privacy.Managed

structure Config where
  bootstrap : Payload
  digest : Nat
  initialRoot : Nat
  accumulator : Frontier
  epoch : Nat
  height : Nat

structure OutputRecord where
  digest : Nat
  height : Nat
  position : Nat
  tuple : Option Output

structure State extends Roots.State where
  budget : Budget
  route : Pools.Route
  configs : RootGroup → Option Config
  fcmpOutputs : RootGroup → List (Nat × OutputRecord)
  commitments : RootGroup → List (Nat × OutputRecord)
  nullifiers : RootGroup → List Nat
  keyImages : RootGroup → List Nat
  custody : Protocol × Nat → Option Pools.Custody
  /-- As in `Pools.State`: whether something else pays from the bucket. -/
  inUse : AssetKey → Option Bool

def outputKeys (c : Crypto) : Payload → List Nat
  | .fcmp _ _ os => os.map c.outputId
  | .ivm _ _ _ ns | .masp _ _ ns => ns

def checks (c : Crypto) (p : Payload) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let g := p.group
  let bytes := c.bytes p
  let digest := c.digest p
  let frontier := build c p
  let keys := outputKeys c p
  [(bytes.isSome && decide (bytes.getD 0 ≤ u64Max), .malformed),
   (s.budget.admits (bytes.getD 0), .policy), (validPayload c p,.malformed),
   (admitted c.material s.protocols g.protocol s.ctx.height,.policy),
   ((w.ledger.spec p.asset).isSome,.notFound),
   (p.reserve.all s.route.admits,.policy),
   (p.reserve.all (fun r => w.ledger.account r.account),.notFound),
   ((s.heads g).isNone,.alreadyExists), ((s.configs g).isNone,.policy),
   ((s.commitments g).isEmpty,.policy), ((s.fcmpOutputs g).isEmpty,.policy),
   ((s.nullifiers g).isEmpty,.policy), ((s.keyImages g).isEmpty,.policy), ((s.history g).isEmpty,.policy),
   (digest.isSome,.malformed),
   (p.reserve.all (fun r => Pools.vacant s.custody (c.reserveDigest r)),.policy),
   (p.reserve.all (fun r => Pools.unused s.inUse w.ledger r),.policy),
   (p.reserve.isNone || digest.getD 0 != 0,.policy), (frontier.isSome,.verification),
   (digest.getD 0 != 0,.policy), (frontier.any (fun f => f.historyRoot c != 0),.policy),
   (s.ctx.height != 0,.policy),
   (keys.all (· != 0),.malformed), (s.policy.retention != 0,.policy)]
  -- All per-output lookups are absent because both ranges were required empty.
  -- Positions fit u64 by the validated 4096-element bound. A singleton history never prunes.

def outRows (c : Crypto) (p : Payload) (d height : Nat) : List (Nat × OutputRecord) :=
  match p with
  | .fcmp _ _ os => os.zipIdx.map (fun (o,i) => (c.outputId o,⟨d,height,i,some o⟩))
  | .ivm _ _ _ ns | .masp _ _ ns => ns.zipIdx.map (fun (n,i) => (n,⟨d,height,i,none⟩))

def after (c : Crypto) (p : Payload) (w : World State) : State :=
  let s := w.fam
  let g := p.group
  let d := (c.digest p).getD 0
  let f := (build c p).getD default
  let origin : Roots.Entry := ⟨1,f.historyRoot c,⟨d,s.ctx.height⟩⟩
  let data := outRows c p d s.ctx.height
  let config := ⟨p,d,f.historyRoot c,f,1,s.ctx.height⟩
  let custody := p.reserve.elim s.custody (fun r =>
    putRow s.custody (.ivm,(c.reserveDigest r).getD 0) (some ⟨r,⟨g,d⟩,0⟩))
  {s with
    budget := s.budget.charge ((c.bytes p).getD 0)
    configs := putRow s.configs g (some config)
    custody := custody
    fcmpOutputs := if g.protocol == .fcmp then putRow s.fcmpOutputs g data else s.fcmpOutputs
    commitments := if g.protocol == .fcmp then s.commitments else putRow s.commitments g data
    history := putRow s.history g [origin]
    heads := putRow s.heads g (some ⟨origin,none,1⟩)}

def exec (c : Crypto) (a : AccountId) (p : Payload) : Prog State Unit :=
  governedWrite (fun s : State => s.ctx) a (checks c p) (after c p)

theorem ok_iff (c a p) (w w' : World State) :
    (exec c a p).run w = .ok ((),w') ↔ Governed (fun s : State => s.ctx) a w ∧
    (∀ guard ∈ checks c p w, guard.1 = true) ∧ w' = {w with fam := after c p w} := governedWrite_ok ..

theorem withinTables (c a p) : (exec c a p).Within Effects.tables := governedWrite_within _ _ _ _
theorem authority (h : (exec c a p).run w = .ok ((),w')) : Governed (fun s : State => s.ctx) a w :=
  ((ok_iff ..).mp h).1
theorem origin (h : (exec c a p).run w = .ok ((),w')) :
    (w'.fam.heads p.group).map (·.epoch) = some 1 ∧ (w'.fam.history p.group).length = 1 ∧
    w'.ledger = w.ledger := by
  obtain ⟨_,_,rfl⟩ := (ok_iff ..).mp h
  simp [after,putRow]

/-- A pool with a public reserve is founded only on an empty account that nothing else pays from. -/
theorem unshared (h : (exec c a p).run w = .ok ((),w')) (r : AssetKey) (backed : p.reserve = some r) :
    w.fam.inUse r = some false ∧ (w.ledger.bal r).getD 0 = 0 := by
  have g := ((ok_iff ..).mp h).2.1 (p.reserve.all (fun r => Pools.unused w.fam.inUse w.ledger r),.policy)
    (by simp [checks])
  exact Pools.unused_iff.1 (by simpa [backed] using g)

theorem origin_once (h : (exec c a p).run w = .ok ((),w')) (next : Payload) (same : next.group = p.group) :
    ∀ c' a' w'', (exec c' a' next).run w' ≠ .ok ((),w'') := by
  intro c' a' w'' again
  have absent := ((ok_iff ..).mp again).2.1 ((w'.fam.heads next.group).isNone,.alreadyExists)
    (by simp [checks])
  obtain ⟨_,_,rfl⟩ := (ok_iff ..).mp h
  simp [after,same,putRow] at absent

inductive Reachable (initial : World State) : World State → Prop
  | start : Reachable initial initial
  | step {w w'} (h : Reachable initial w) (c a p) (accepted : (exec c a p).run w = .ok ((),w')) :
    Reachable initial w'

/-- No bootstrap can modify an already initialized config anywhere on an accepted trace. -/
theorem stable_config {s w} (h : Reachable s w) (g config) (found : s.fam.configs g = some config) :
    w.fam.configs g = some config := by
  induction h with
  | start => exact found
  | @step before afterWorld prior c a p accepted ih =>
    obtain ⟨_,hg,rfl⟩ := (ok_iff ..).mp accepted
    by_cases same : g = p.group
    · have absent := hg ((before.fam.configs p.group).isNone,.policy) (by simp [checks])
      rw [← same,ih] at absent; cases absent
    · simpa [after,putRow,same] using ih

namespace MoneroFcmpPlusPlusV1
def run (c : Crypto) (a : AccountId) (pool : Nat) (asset : AssetDefId) (os : List Output) : Prog State Unit := exec c a (Payload.fcmp pool asset os)
theorem success (c a pool asset os) (w w' : World State) :
    (run c a pool asset os).run w = .ok ((),w') ↔ Governed (fun s : State => s.ctx) a w ∧
    (∀ guard ∈ checks c (Payload.fcmp pool asset os) w, guard.1 = true) ∧
    w' = {w with fam := after c (Payload.fcmp pool asset os) w} := ok_iff ..
theorem authorized (h : (run c a pool asset os).run w = .ok ((),w')) :
    Governed (fun s : State => s.ctx) a w := authority h
theorem withinFamily (c a pool asset os) : (run c a pool asset os).Within Effects.tables :=
  withinTables c a (.fcmp pool asset os)
theorem epochOne (h : (run c a pool asset os).run w = .ok ((),w')) :
    (w'.fam.heads (Payload.fcmp pool asset os).group).map (·.epoch) = some 1 ∧
    (w'.fam.history (Payload.fcmp pool asset os).group).length = 1 ∧ w'.ledger = w.ledger := origin h

isi "iroha.privacy.bootstrap_proof_managed_pool.v1" / "MoneroFcmpPlusPlusV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for BootstrapPrivacyProofManagedPoolV1 {",
    "crates/iroha_data_model/src/privacy/protocol.rs::impl PrivacyProofManagedPoolBootstrapV1 {",
    "crates/iroha_core_privacy/src/privacy_engines/mod.rs::pub fn proof_managed_pool_initial_root_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn proof_managed_pool_state(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation(",
    "crates/iroha_core_privacy/src/privacy_engines/fcmp_plus_plus/tree.rs::pub fn build_fcmp_frontier_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn fcmp_bootstrap_output(",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := run
  characterization := [success]
  effects := [withinFamily]
  authority := [authorized]
  invariant := [epochOne]
end MoneroFcmpPlusPlusV1

namespace IrohaIvmPrivateNoteStarkV1
def run (c : Crypto) (a : AccountId) (pool program : Nat) (reserve : AssetKey) (notes : List Nat) : Prog State Unit := exec c a (Payload.ivm pool program reserve notes)
theorem success (c a pool program reserve notes) (w w' : World State) :
    (run c a pool program reserve notes).run w = .ok ((),w') ↔ Governed (fun s : State => s.ctx) a w ∧
    (∀ guard ∈ checks c (Payload.ivm pool program reserve notes) w, guard.1 = true) ∧
    w' = {w with fam := after c (Payload.ivm pool program reserve notes) w} := ok_iff ..
theorem authorized (h : (run c a pool program reserve notes).run w = .ok ((),w')) :
    Governed (fun s : State => s.ctx) a w := authority h
theorem withinFamily (c a pool program reserve notes) : (run c a pool program reserve notes).Within Effects.tables :=
  withinTables c a (.ivm pool program reserve notes)
theorem epochOne (h : (run c a pool program reserve notes).run w = .ok ((),w')) :
    (w'.fam.heads (Payload.ivm pool program reserve notes).group).map (·.epoch) = some 1 ∧
    (w'.fam.history (Payload.ivm pool program reserve notes).group).length = 1 ∧ w'.ledger = w.ledger := origin h
theorem unfunded (h : (run c a pool program reserve notes).run w = .ok ((),w')) :
    (w'.fam.custody (.ivm,(c.reserveDigest reserve).getD 0)).map Pools.Custody.allowance = some 0 := by
  obtain ⟨_,_,rfl⟩ := (success ..).mp h
  simp [after,Payload.reserve,putRow]
theorem unsharedReserve (h : (run c a pool program reserve notes).run w = .ok ((),w')) :
    w.fam.inUse reserve = some false ∧ (w.ledger.bal reserve).getD 0 = 0 := unshared h reserve rfl

isi "iroha.privacy.bootstrap_proof_managed_pool.v1" / "IrohaIvmPrivateNoteStarkV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for BootstrapPrivacyProofManagedPoolV1 {",
    "crates/iroha_data_model/src/privacy/protocol.rs::impl PrivacyProofManagedPoolBootstrapV1 {",
    "crates/iroha_core_privacy/src/privacy_engines/mod.rs::pub fn proof_managed_pool_initial_root_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn proof_managed_pool_state(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation(",
    "crates/iroha_core_privacy/src/privacy_engines/proof_managed_accumulator.rs::pub fn build_proof_managed_frontier_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn proof_managed_pool_bootstrap_commitment(",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_privacy_public_reserve_custody_v1(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_privacy_pool_reserve_available(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn is_policy_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_no_custody_owner(",
    "crates/iroha_core/src/smartcontracts/isi/asset/public_balance_scope.rs::pub(crate) fn validate_committed_public_balance_scope(",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := run
  characterization := [success]
  effects := [withinFamily]
  authority := [authorized]
  invariant := [epochOne,unfunded,unsharedReserve]
end IrohaIvmPrivateNoteStarkV1

namespace PqMaspStarkV1
def run (c : Crypto) (a : AccountId) (pool : Nat) (asset : AssetDefId) (notes : List Nat) : Prog State Unit := exec c a (Payload.masp pool asset notes)
theorem success (c a pool asset notes) (w w' : World State) :
    (run c a pool asset notes).run w = .ok ((),w') ↔ Governed (fun s : State => s.ctx) a w ∧
    (∀ guard ∈ checks c (Payload.masp pool asset notes) w, guard.1 = true) ∧
    w' = {w with fam := after c (Payload.masp pool asset notes) w} := ok_iff ..
theorem authorized (h : (run c a pool asset notes).run w = .ok ((),w')) :
    Governed (fun s : State => s.ctx) a w := authority h
theorem withinFamily (c a pool asset notes) : (run c a pool asset notes).Within Effects.tables :=
  withinTables c a (.masp pool asset notes)
theorem epochOne (h : (run c a pool asset notes).run w = .ok ((),w')) :
    (w'.fam.heads (Payload.masp pool asset notes).group).map (·.epoch) = some 1 ∧
    (w'.fam.history (Payload.masp pool asset notes).group).length = 1 ∧ w'.ledger = w.ledger := origin h

isi "iroha.privacy.bootstrap_proof_managed_pool.v1" / "PqMaspStarkV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for BootstrapPrivacyProofManagedPoolV1 {",
    "crates/iroha_data_model/src/privacy/protocol.rs::impl PrivacyProofManagedPoolBootstrapV1 {",
    "crates/iroha_core_privacy/src/privacy_engines/mod.rs::pub fn proof_managed_pool_initial_root_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn proof_managed_pool_state(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation(",
    "crates/iroha_core_privacy/src/privacy_engines/proof_managed_accumulator.rs::pub fn build_proof_managed_frontier_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn proof_managed_pool_bootstrap_commitment(",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := run
  characterization := [success]
  effects := [withinFamily]
  authority := [authorized]
  invariant := [epochOne]
end PqMaspStarkV1

end Iroha.Isi.Privacy.Managed
