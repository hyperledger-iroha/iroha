import Iroha.Isi.Witness.StakingBase
import Iroha.Isi.Witness.FeeRegistry
import Iroha.Isi.Witness.SortFuel
import Iroha.Isi.Finance.StakingClaim

/-! Success witness of the fee-funded reward claim.

The payout registry of `FeeRegistry` is active at height 1000 and pays lane 1 from pool account 92.
Validator 5 earned 500 minor units (`Q = 10^19` counts each), and its reward beneficiary was moved to
account 6 at height 700 (owner revision 1). The pool holds 1000 units of which 900 are reserved. Account
6 claims under sequence 3: 500 units leave the pool and 400 stay reserved. The block's fee evidence
then consists of one earlier row, the registry totals, the receipt, the alias and the owner revision.

The evidence rows are sorted with `List.mergeSort`, which the kernel cannot evaluate; `claim'` sorts
with the equal `sortK` (`claim'_eq`). -/

namespace Iroha.Isi.Witness.Staking
open Iroha.Isi.Finance.Staking
open Iroha.Isi.Witness

/-! ### The registered program with a kernel-evaluable sort -/

def evidenceBudget' (s : State) (l : Ledger) (b : Binding) : Except Err Unit := do
  let f ← get (← s.numeric.custody.funding)
  let spec ← get (l.spec f.treasury.definition)
  let ts ← get spec.scale
  let treasury ← minorUnits l f.treasury ts
  let spec ← get (l.spec b.xor)
  let xs ← get spec.scale
  let balance ← minorUnits l ⟨b.pool,b.xor,.global⟩ xs
  check (s.height > 0 && xs <= 18 && f.pendingSbd <= treasury && f.reservedXor <= balance)
  let r := s.rewards
  let prior ← r.priorEvidence
  let rows ← appendSource r prior 3 [b.coordinates]
    [s.height,treasury,balance,xs,f.pendingSbd,f.reservedXor] false
  let rows ← r.touchedClaims.foldlM (claimSources s b) rows
  let rows := SortFuel.sortK rows fun x y => x.1 <= y.1
  check (decide (rows.map Prod.fst).Nodup)
  check (rows.length <= 4096)
  let len ← get (r.evidenceSize s.height rows) .malformed
  check (len <= 8*1024*1024)

theorem evidenceBudget'_eq : @evidenceBudget' = @evidenceBudget := by
  funext s l b; unfold evidenceBudget' evidenceBudget; simp only [SortFuel.sortK_eq]

def claim' (a : AccountId) (x : ClaimRequest) : Prog State Unit := do
  require (a == x.account) .unauthorized
  let w ← view
  let _ ← readResult (planContext w.fam x.network x.expiry)
  require (x.expiry != 0 && x.plan.shape x.account) .policy
  let c ← readResult (observedClaim w.fam w.ledger x)
  require (x.plan == c.plan) .policy
  setFam (saveClaim w.fam c)
  rewardPayment c
  let m ← view
  readResult (evidenceBudget' m.fam m.ledger c.binding)

theorem claim'_eq : @claim' = @claim := by
  funext a x; unfold claim' claim; rw [evidenceBudget'_eq]

/-! ### The rewards state -/

/-- The namespace of the payout's state keys. -/
def coords : Nat := 500
def earner : AccountId := ⟨5⟩
def beneficiary : AccountId := ⟨6⟩
def pool : AssetKey := ⟨FeeRegistry.reward, FeeRegistry.xor, .global⟩
def feeTreasury : AssetKey := ⟨FeeRegistry.treasury, FeeRegistry.feeAsset, .global⟩

def rewards : Rewards where
  feeState := FeeRegistry.state
  feeCodec := FeeRegistry.codec
  namespaceHash c := if c = FeeRegistry.custody then some coords else none
  aliases k := .ok (if k = (coords, beneficiary) then some (beneficiary, earner)
    else if k = (coords, earner) then some (earner, earner) else none)
  revisions k := .ok (if k = (coords, earner) then some 1 else none)
  owners k := .ok (if k = (coords, earner, 1) then some ⟨earner, 1, beneficiary, some earner, 700⟩
    else none)
  service _ := .ok none
  credits k := .ok (if k = (coords, earner) then some 500 else none)
  reserves k := .ok (if k = coords then some (900, 3) else none)
  receipts _ := none
  touchedClaims := []
  priorEvidence := .ok [(4, [4])]
  evidenceEncoding tag key value :=
    some (key.foldl (fun n x => 1000003 * n + x) (9 - tag), value.map UInt8.ofNat)
  evidenceSize _ rows := some (64 + 100 * rows.length)
  originalChangedValidators := []

def claimNumeric : Iroha.Isi.Asset.Numeric.State :=
  let n := numericBig 1000000
  {n with custody := {n.custody with funding := .ok (some ⟨pool, feeTreasury, 900, 20⟩)}}

def claimState : State :=
  {state0 with height := 1000, nowMs := 1000000, rewards := rewards, numeric := claimNumeric}

def claimLedger : Ledger where
  spec _ := some ⟨some 9⟩
  bal k := if k = pool then some (1000 * Q) else if k = feeTreasury then some (30 * Q) else none
  supply d := if d = FeeRegistry.xor then 1000 * Q else if d = FeeRegistry.feeAsset then 30 * Q else 0
  account _ := true

def claimWorld : World State := ⟨claimLedger, authz, claimState⟩

def claimPlan : FeePlan :=
  ⟨74, earner, 1, pool, ⟨beneficiary, FeeRegistry.xor, .global⟩, 500 * Q, 3⟩

def claimRequest : ClaimRequest := ⟨beneficiary, 1, some 1, 1005, claimPlan⟩

theorem claim'_succeeds : (claim' beneficiary claimRequest).succeeds claimWorld = true := by
  decide +kernel

theorem claim_succeeds : (claim beneficiary claimRequest).succeeds claimWorld = true := by
  rw [← claim'_eq]; exact claim'_succeeds
witness "iroha.instruction.v1::staking::ClaimPublicLaneRewards" := claim_succeeds

end Iroha.Isi.Witness.Staking
