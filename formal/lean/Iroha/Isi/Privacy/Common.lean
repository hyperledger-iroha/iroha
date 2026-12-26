import Iroha.Core.Catalog

/-!
# Shared pieces of the privacy family

Every governed privacy instruction starts with `ensure_privacy_governance`
(`crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs`), and every
instruction that counts as a privacy action goes through the transaction and block byte budget
(`StateTransaction::validate_privacy_action_reservation` in `crates/iroha_core/src/state.rs` and
`PrivacyTransactionBudgetV1::reserve` in `crates/iroha_core/src/privacy.rs`). Both are modelled
once here, generically in the family state, so that every privacy sub-family states the same
authority and the same budget.
-/

namespace Iroha.Isi.Privacy

/-- Largest `u32`. -/
def u32Max : Nat := 2 ^ 32 - 1
/-- Largest `u64`. -/
def u64Max : Nat := 2 ^ 64 - 1

/-- `CanEnactGovernance`, the exact native permission privacy governance demands. -/
def canEnactGovernance : Perm := { name := "CanEnactGovernance" }

/-- The block facts privacy handlers read. -/
structure BlockCtx where
  /-- `state_transaction.block_height()`; a block height is never zero. -/
  height : Nat
  /-- Number of committed block hashes at the current overlay. -/
  committedHashes : Nat
  deriving DecidableEq, Repr

def BlockCtx.initialGenesis (ctx : BlockCtx) : Bool := ctx.height == 1 && ctx.committedHashes == 0

/-- `ensure_privacy_governance`: the signed initial genesis block is the root governance act;
after it the authority must hold `CanEnactGovernance` directly or through a role. -/
def ensureGovernance {σ : Type} (ctx : σ → BlockCtx) (authority : AccountId) : Prog σ Unit := do
  let w ← view
  if (ctx w.fam).initialGenesis then pure () else requirePerm authority canEnactGovernance

/-- What a successful governance check established. -/
def Governed {σ : Type} (ctx : σ → BlockCtx) (authority : AccountId) (w : World σ) : Prop :=
  (ctx w.fam).initialGenesis = true ∨ w.authz.holds authority canEnactGovernance = true

theorem ensureGovernance_ok_iff {σ : Type} (ctx : σ → BlockCtx) (authority : AccountId)
    (w w' : World σ) :
    (ensureGovernance ctx authority).run w = .ok ((), w') ↔ Governed ctx authority w ∧ w' = w := by
  unfold Governed
  isi_ok [ensureGovernance, ite_ok_iff]
  by_cases h : (ctx w.fam).initialGenesis = true
  · simp [h]
  · simp [h]

theorem ensureGovernance_within {σ : Type} (ctx : σ → BlockCtx) (authority : AccountId)
    (c : Effects) : (ensureGovernance ctx authority).Within c := by
  unfold ensureGovernance; effects

/-- After genesis nobody passes the governance check without the permission. -/
theorem ensureGovernance_refuses {σ : Type} (ctx : σ → BlockCtx) (authority : AccountId)
    (w : World σ) (hg : (ctx w.fam).initialGenesis = false)
    (hp : w.authz.holds authority canEnactGovernance = false) :
    (ensureGovernance ctx authority).run w = .error .unauthorized := by
  simp [ensureGovernance, hg, hp]

/-! ## The privacy action budget -/

/-- `PrivacyConsensusLimitsV1`. -/
structure Limits where
  maxActionsPerTx : Nat
  maxActionsPerBlock : Nat
  maxProofBytesPerAction : Nat
  maxActionBytes : Nat
  maxBytesPerTx : Nat
  maxBytesPerBlock : Nat
  maxStatementBytesPerTx : Nat
  maxNullifiersPerAction : Nat
  maxCommitmentsPerAction : Nat
  retainedRootCount : Nat
  deriving DecidableEq, Repr

/-- The transaction counters and the staged block budget (`privacy_actions_in_tx`,
`privacy_bytes_in_tx`, `privacy_budget_after_block`). -/
structure Budget where
  /-- Limits the block budget was opened with. -/
  limits : Limits
  txActions : Nat
  txBytes : Nat
  blockActions : Nat
  blockBytes : Nat
  deriving DecidableEq, Repr

/-- `validate_privacy_action_reservation` for the next action index: every bound that must hold
for an action of `bytes` canonical bytes. -/
def Budget.admits (b : Budget) (bytes : Nat) : Bool :=
  decide (b.txActions + 1 ≤ u32Max) && decide (b.txActions + 1 ≤ b.limits.maxActionsPerTx) &&
  decide (b.txBytes + bytes ≤ u64Max) && decide (b.txBytes + bytes ≤ b.limits.maxBytesPerTx) &&
  decide (0 < bytes) && decide (bytes ≤ b.limits.maxActionBytes) &&
  decide (1 ≤ b.limits.maxActionsPerTx) &&
  decide (b.blockActions + 1 ≤ u32Max) && decide (b.blockActions + 1 ≤ b.limits.maxActionsPerBlock) &&
  decide (bytes ≤ b.limits.maxBytesPerTx) &&
  decide (b.blockBytes + bytes ≤ u64Max) && decide (b.blockBytes + bytes ≤ b.limits.maxBytesPerBlock)

/-- `reserve_privacy_action`: the counters after the action was charged. -/
def Budget.charge (b : Budget) (bytes : Nat) : Budget :=
  { b with txActions := b.txActions + 1, txBytes := b.txBytes + bytes,
           blockActions := b.blockActions + 1, blockBytes := b.blockBytes + bytes }

/-- The block budget is never exceeded by a charge the budget admitted. -/
theorem Budget.charge_bounded {b : Budget} {bytes : Nat} (h : b.admits bytes = true) :
    (b.charge bytes).txActions ≤ b.limits.maxActionsPerTx ∧
    (b.charge bytes).txBytes ≤ b.limits.maxBytesPerTx ∧
    (b.charge bytes).blockActions ≤ b.limits.maxActionsPerBlock ∧
    (b.charge bytes).blockBytes ≤ b.limits.maxBytesPerBlock := by
  simp only [Budget.admits, Bool.and_eq_true, decide_eq_true_eq] at h
  simp only [Budget.charge]
  omega

/-- A charge never lowers a counter and never changes the limits. -/
theorem Budget.charge_mono (b : Budget) (bytes : Nat) :
    (b.charge bytes).limits = b.limits ∧ b.txActions < (b.charge bytes).txActions ∧
    b.blockActions < (b.charge bytes).blockActions ∧ b.blockBytes ≤ (b.charge bytes).blockBytes := by
  refine ⟨rfl, ?_, ?_, ?_⟩ <;> simp [Budget.charge]

end Iroha.Isi.Privacy
