import Iroha.Isi.Finance.StakingLiability
import Iroha.Isi.Asset.ControlsMonthly
import Iroha.Isi.Finance.OracleFeeRegistry

/-! Payout lifecycle and the logical smart-contract keys used for funding, recovery and claims.
The validation-fee registry shares its typed policy, enactment and certificate checks with oracle observations. -/
namespace Iroha.Isi.Finance.Staking

structure Binding where
  coordinates : Nat
  enacted : Nat
  lane : Lane
  pool : AccountId
  xor : AssetDefId
  treasury : AssetKey
  minimum : Nat
  sealHash : Option Nat
  deriving DecidableEq

structure Beneficiary where
  original : AccountId
  revision : Nat
  account : AccountId
  previous : Option AccountId
  authorized : Nat
  deriving DecidableEq

structure ClaimReceipt where
  original : AccountId
  revision : Nat
  account : AccountId
  sequence : Nat
  minor : Nat
  height : Nat
  timeMs : Nat
  lifecycleSeal : Nat
  deriving DecidableEq

/-- The original beneficiary owns this counter across changes of controller.
Only receipt archival advances the compacted prefix. -/
structure ClaimSequence where
  original : AccountId
  next : Nat
  compacted : Nat
  deriving DecidableEq

structure Rewards where
  feeState : Oracle.Fee.State
  feeCodec : Oracle.Fee.Codec
  namespaceHash : Oracle.Fee.Custody → Option Nat
  aliases : Nat × AccountId → Except Err (Option (AccountId × AccountId))
  revisions : Nat × AccountId → Except Err (Option Nat)
  owners : Nat × AccountId × Nat → Except Err (Option Beneficiary)
  service : Nat × Nat → Except Err (Option (Nat × List AccountId))
  credits : Nat × AccountId → Except Err (Option Nat)
  sequences : Nat × AccountId → Except Err (Option ClaimSequence)
  /-- RewardsState.reserved_xor and next_claim indexed by the immutable state prefix. -/
  reserves : Nat → Except Err (Option (Nat × Nat))
  receipts : Nat × Nat → Option ClaimReceipt
  touchedClaims : List (Nat × Nat)
  /-- Changed evidence produced by other instructions in this block, with their validated
  immutable source rows, up to the fee-evidence collection interface. -/
  priorEvidence : Except Err (List (Nat × List UInt8))
  /-- Canonical evidence record key and serialized record bytes. -/
  evidenceEncoding : Nat → List Nat → List Nat → Option (Nat × List UInt8)
  /-- Canonical proof envelope, including snapshot, head root and 256 siblings. -/
  evidenceSize : Nat → List (Nat × List UInt8) → Option Nat
  /-- Post-block preimages used by ensure_validator_capacity. -/
  originalChangedValidators : List VKey

def Rewards.binding (r : Rewards) (cv : Oracle.Fee.Conversion) : Except Err Binding := do
  let b := cv.binding
  let c := b.custody
  let coordinates ← get (r.namespaceHash c) .malformed
  return ⟨coordinates,cv.auth.enacted.toNat,c.lane.toNat,c.reward,c.xor,⟨c.treasury,c.asset,.global⟩,
    b.minClaim.toNat,(r.feeCodec.lifecycleSeal b).map Fin.val⟩

def Rewards.active (r : Rewards) (h : Nat) : Except Err (Option Binding) := do
  let some (_,raw) := r.feeState.parameters "iroha:validation_fee_policy_registry_v1" | return none
  let registry ← get (r.feeCodec.decodeRegistry raw) .malformed
  let some cv := registry.payouts.reverse.find? (fun p => p.auth.enacted.toNat < h) | return none
  return some (← r.binding cv)

/-- `retained_payout_custody_binding`: the latest enacted conversion, including one of this block. -/
def Rewards.retained (r : Rewards) : Except Err (Option Binding) := do
  let some (_,raw) := r.feeState.parameters "iroha:validation_fee_policy_registry_v1" | return none
  let registry ← get (r.feeCodec.decodeRegistry raw) .malformed
  let some cv := registry.payouts.getLast? | return none
  return some (← r.binding cv)

def Rewards.root (r : Rewards) (b : Binding) (a : AccountId) : Except Err AccountId := do
  let some (id,original) ← r.aliases (b.coordinates,a) | return a
  check (id == a)
  return original

def Rewards.authenticatedOwner (r : Rewards) (b : Binding) (original : AccountId) : Except Err Beneficiary := do
  let revision ← get (← r.revisions (b.coordinates,original))
  let v ← get (← r.owners (b.coordinates,original,revision))
  check (v.original == original && v.revision == revision)
  check ((← r.aliases (b.coordinates,v.account)) == some (v.account,original))
  if v.account != original then
    check ((← r.aliases (b.coordinates,original)) == some (original,original))
  return v

/-- A missing row means no previous claim. Stored rows must identify their original beneficiary. -/
def Rewards.claimSequence (r : Rewards) (key : Nat × AccountId) : Except Err (Nat × Nat) := do
  let some c ← r.sequences key | return (0,0)
  check (c.original == key.2 && c.next > 0 && c.compacted <= c.next)
  return (c.next,c.compacted)

def earningMonth (t : Nat) : Except Err Nat := do
  let (lo,_) ← Iroha.Isi.Asset.Maintenance.selectBounds Iroha.Isi.Asset.Maintenance.epoch t
    ((10000 - 1970)*12) Iroha.Isi.Asset.Maintenance.boundary
  return lo

end Iroha.Isi.Finance.Staking
