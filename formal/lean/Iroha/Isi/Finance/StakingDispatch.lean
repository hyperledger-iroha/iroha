import Iroha.Isi.Finance.StakingSlash

/-!
The Initial executor classifies the administrative slash wire in its genesis list.
Its authority check rejects this instruction before native dispatch after genesis.
See `initial_genesis_instruction_is_explicitly_admitted` and
`validate_initial_native_instruction_authority` in `executor_initial_permission_authority.rs`.
The governed evidence lifecycle enters Core separately.
-/
namespace Iroha.Isi.Finance.Staking

/-- Composition of the Initial executor's admission for the slash wire and its Core handler. -/
def initialSlash (isGenesis : Bool) (a : AccountId) (x : SlashRequest) : Prog State Unit := do
  require isGenesis .unauthorized
  slash a x

theorem initialSlash_success (g a x w v) :
    (initialSlash g a x).run w = .ok ((),v) ↔ g = true ∧ SlashGuards x w v := by
  isi_ok [initialSlash,slash_ok]

theorem initialSlash_after_genesis (a x w) :
    (initialSlash false a x).run w = .error .unauthorized := by
  rfl

private theorem plan_exposure {s p src dst q activation exposed}
    (h : verifyPlan s p src dst q (.slash activation exposed) = .ok ()) :
    p.pre = .slash activation exposed := by
  by_cases he : p.pre = .slash activation exposed
  · exact he
  · have hb : (p.pre == .slash activation exposed) = false := by simpa using he
    cases hc : planContext s p.network p.expiry <;> simp [verifyPlan,bind,Except.bind,check,hc,hb] at h

/-- The slash's precondition binds the validator's activation and the actual offence-height
exposure before the debit. Two admissions of identical plan bytes would require equal exposure. -/
theorem slash_bound_to_exposure (a x w v) (h : (slash a x).run w = .ok ((),v)) :
    ∃ s boundary m val src dst rows n,
      lifecycle w.fam = .ok s ∧
      inspectSlash s w.ledger x = .ok (boundary,m,val,src,dst,rows,n) ∧
      x.plan.pre = .slash val.activation n ∧ x.amount ≤ n := by
  obtain ⟨_,s,hs,_,_,_,b,m,val,src,dst,rows,n,hi,_,hn,p,_,hp,_,_⟩ := (slash_ok ..).1 h
  have hp' : verifyPlan s x.plan src dst x.amount (.slash val.activation n) = .ok () := by
    cases eq : verifyPlan s x.plan src dst x.amount (.slash val.activation n) with
    | error e => simp [slashChanges,bind,Except.bind,eq] at hp
    | ok u => cases u; rfl
  exact ⟨s,b,m,val,src,dst,rows,n,hs,hi,plan_exposure hp',hn⟩

isi "iroha.instruction.v1::staking::SlashPublicLaneValidator" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for SlashPublicLaneValidator",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_genesis_instruction_is_explicitly_admitted(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::pub(crate) fn apply_slash_to_validator(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn apply_slash_to_validator_inner(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn ensure_pq_opening_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn slashable_exposure_from_shares<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/staking_custody.rs::pub fn retained_stake_custody_asset(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn slash_shares(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn slash_pending_unbonds(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn slash_lots(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn share_exposure(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn accumulate_share_exposure(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn pending_unbond_is_slashable_at(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn funded_slash_exposure(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn slash_allocation_refusal(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::impl VerifiedStakingSlashDebit",
    "crates/iroha_data_model/src/nexus/staking/lots.rs::fn reconcile(",
    "crates/iroha_data_model/src/nexus/staking/lots.rs::pub const MAX_LOTS:",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn validator_share_updates(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn slash_within_limit(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::fn schedule_validator_deactivation(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_staking_slash_transfer_inner(",
    "crates/iroha_core/src/smartcontracts/isi/staking_effects.rs::pub(super) fn verify_transfer_plan("]
  model := slash
  characterization := [slash_ok]
  effects := [slash_within]
  authority := [slash_permissionless]
  conservation := [slash_conservation]
  invariant := [slash_bounded,slash_bound_to_exposure,slash_preserves_opening]

end Iroha.Isi.Finance.Staking
