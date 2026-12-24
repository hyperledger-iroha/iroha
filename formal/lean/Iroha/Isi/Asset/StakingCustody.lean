import Iroha.Core.Catalog

/-! Accounts through which a due consensus slash moves the staking currency
(`smartcontracts/isi/asset_uid_enrollment.rs::staking_custody`). A slash runs inside block
execution, where nobody can repair a disabled enrollment, so mandatory enrollment must keep every
one of these accounts enabled. -/
namespace Iroha.Isi.Asset

/-- The fields of `PublicLaneStakingPolicy` that name a currency or an account. -/
structure StakingPolicy where
  asset : AssetDefId
  escrow : AccountId
  slashSink : AccountId
  deriving DecidableEq

structure StakingCustody where
  /-- `parameters.get_before_block().staking_policy()`: the policy this block executes. -/
  executing : Option StakingPolicy
  /-- `parameters.get().staking_policy()`: the pending policy, including changes in this block. -/
  pending : Option StakingPolicy
  /-- `public_lane_stake_reserves` in storage order: bonded stake by escrow bucket. -/
  reserves : List (AssetKey × Nat)

/-- No policy is installed and nothing is bonded. -/
def StakingCustody.empty : StakingCustody := ⟨none, none, []⟩

def StakingCustody.accounts (s : StakingCustody) (d : AssetDefId) : List AccountId :=
  (([s.executing, s.pending].filterMap id).filter (·.asset == d)).flatMap
      (fun p => [p.escrow, p.slashSink]) ++
    (s.reserves.filter (fun r => r.1.definition == d && r.2 != 0)).map (·.1.account)

/-- Both policy cuts and every escrow with bonded stake are named, and nothing else. -/
theorem StakingCustody.mem_accounts (s : StakingCustody) (d : AssetDefId) (a : AccountId) :
    a ∈ s.accounts d ↔
      (∃ p, (s.executing = some p ∨ s.pending = some p) ∧ p.asset = d ∧ (a = p.escrow ∨ a = p.slashSink)) ∨
      ∃ k q, (k, q) ∈ s.reserves ∧ k.definition = d ∧ q ≠ 0 ∧ k.account = a := by
  obtain ⟨x, y, rs⟩ := s
  cases x <;> cases y <;> simp [accounts, List.mem_filter, and_assoc] <;> grind

end Iroha.Isi.Asset
