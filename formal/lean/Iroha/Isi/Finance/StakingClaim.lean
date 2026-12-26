import Iroha.Isi.Finance.StakingRegistration
import Iroha.Isi.Asset.NumericTransfer

/-! Fee-funded validator claim. Reward credits, immutable ownership revisions, custody totals,
receipts and sequences are distinct keys. Amounts in the fee records are XOR minor units. -/
namespace Iroha.Isi.Finance.Staking

structure FeePlan where
  sealHash : Nat
  original : AccountId
  revision : Nat
  src : AssetKey
  dst : AssetKey
  amount : Nat
  /-- Number of completed claims of this original beneficiary. -/
  seq : Nat
  deriving DecidableEq

def FeePlan.shape (p : FeePlan) (a : AccountId) :=
  p.sealHash != 0 && p.amount > 0 && p.amount % nanoXor == 0 && p.src.scope == .global &&
    p.dst == (⟨a,p.src.definition,.global⟩ : AssetKey)

structure ClaimRequest where
  account : AccountId
  lane : Lane
  network : Option Nat
  expiry : Nat
  plan : FeePlan

structure ObservedClaim where
  binding : Binding
  plan : FeePlan
  receipt : ClaimReceipt
  remaining : Nat
  compacted : Nat

def minorUnits (l : Ledger) (asset : AssetKey) (scale : Nat) : Except Err Nat := do
  let unit := 10^(maxScale-scale)
  let b := l.amount asset
  check (b%unit == 0 && b/unit < 2^128)
  return b/unit

def claimFields (s : State) (l : Ledger) (x : ClaimRequest) (b : Binding) :
    Except Err (ClaimReceipt × Nat) := do
  check (b.lane == x.lane)
  let original ← s.rewards.root b x.account
  let minor := (← s.rewards.credits (b.coordinates,original)).getD 0
  check (minor != 0 && minor >= b.minimum)
  networkAsset s l b.xor
  let v ← s.rewards.authenticatedOwner b original
  check (v.account == x.account) .unauthorized
  let src := (⟨b.pool,b.xor,.global⟩ : AssetKey)
  let (reserved,receiptSeq) := (← s.rewards.reserves b.coordinates).getD (0,0)
  let balance ← minorUnits l src 9
  check (balance >= reserved)
  let unit := 10^(maxScale-9)
  check (representable (balance*unit)) .arithmetic
  Iroha.Isi.Asset.Numeric.reserveFloor s.numeric.custody l src (balance*unit)
  let sealHash ← get b.sealHash .malformed
  check (representable (minor*unit)) .arithmetic
  return (⟨original,v.revision,x.account,receiptSeq,minor,s.height,s.nowMs,sealHash⟩,reserved)

def observedClaim (s : State) (l : Ledger) (x : ClaimRequest) : Except Err ObservedClaim := do
  validateRewardsRegistry s l
  let b ← get (← s.rewards.active s.height)
  let (receipt,reserved) ← claimFields s l x b
  let (seq,compacted) ← s.rewards.claimSequence (b.coordinates,receipt.original)
  let src : AssetKey := ⟨b.pool,b.xor,.global⟩
  let p : FeePlan := ⟨receipt.lifecycleSeal,receipt.original,receipt.revision,src,
    {src with account := x.account},receipt.minor*10^(maxScale-9),seq⟩
  check (p.shape x.account)
  check ((s.rewards.receipts (b.coordinates,receipt.sequence)).isNone)
  check (receipt.minor <= reserved) .arithmetic
  let _ ← bounded (receipt.sequence+1)
  let _ ← bounded (p.seq+1)
  return ⟨b,p,receipt,reserved-receipt.minor,compacted⟩

def saveClaim (s : State) (c : ObservedClaim) : State :=
  let b := c.binding
  let k := (b.coordinates,c.receipt.sequence)
  let original := (b.coordinates,c.plan.original)
  let r := s.rewards
  let nc := s.numeric.custody
  let funding := nc.funding.map (Option.map fun f =>
    if f.reward == c.plan.src then {f with reservedXor := c.remaining} else f)
  let r := {r with
    receipts := Iroha.Isi.Asset.replace r.receipts k (some c.receipt)
    touchedClaims := (k::r.touchedClaims).eraseDups
    credits := Iroha.Isi.Asset.replace r.credits original (.ok none)
    sequences := Iroha.Isi.Asset.replace r.sequences original
      (.ok (some ⟨c.plan.original,c.plan.seq+1,c.compacted⟩))
    reserves := Iroha.Isi.Asset.replace r.reserves b.coordinates
      (.ok (some (c.remaining,c.receipt.sequence+1)))}
  {s with rewards := r, numeric := {s.numeric with custody := {nc with funding}}}

abbrev EncodedEvidence := Nat × List UInt8

def appendSource (r : Rewards) (rows : List EncodedEvidence) (tag : Nat)
    (key value : List Nat) (immutable : Bool) : Except Err (List EncodedEvidence) := do
  let row ← get (r.evidenceEncoding tag key value) .malformed
  if immutable && (rows.lookup row.1).isSome then return rows
  return row::rows

def claimSources (s : State) (b : Binding) (acc : List EncodedEvidence) (k : Nat × Nat) :
    Except Err (List EncodedEvidence) := do
  let r := s.rewards
  let c ← get (r.receipts k)
  check (s.height != 0 && c.height == s.height && c.minor > 0)
  let acc ← appendSource r acc 0 [k.1,k.2]
    [c.original.id,c.revision,c.sequence,c.account.id,c.minor,c.height,c.timeMs,c.lifecycleSeal] false
  let (a,id) ← get (← r.aliases (b.coordinates,c.account))
  check (a == c.account)
  let acc ← appendSource r acc 1 [b.coordinates,c.account.id] [a.id,id.id] true
  let v ← get (← r.owners (b.coordinates,c.original,c.revision))
  check (v.original == c.original && v.revision == c.revision && v.authorized > 0 &&
    v.authorized <= s.height && (if v.revision == 0 then v.account == v.original && v.previous.isNone
    else v.previous.any (· != v.account)))
  appendSource r acc 2 [b.coordinates,v.original.id,v.revision]
    [v.original.id,v.revision,v.account.id,if v.previous.isSome then 1 else 0,
      (v.previous.map (·.id)).getD 0,v.authorized] true

def evidenceBudget (s : State) (l : Ledger) (b : Binding) : Except Err Unit := do
  let f ← get (← s.numeric.custody.funding)
  let spec ← get (l.spec f.treasury.definition)
  let ts ← get spec.scale
  let amx := s.numeric.maintenance.amx
  let treasury ← minorUnits l (amx.paymentAsset f.treasury.account f.treasury.definition) ts
  let spec ← get (l.spec b.xor)
  let xs ← get spec.scale
  let balance ← minorUnits l (amx.paymentAsset b.pool b.xor) xs
  check (s.height > 0 && xs <= 18 && f.pendingSbd <= treasury && f.reservedXor <= balance)
  let r := s.rewards
  let prior ← r.priorEvidence
  let rows ← appendSource r prior 3 [b.coordinates]
    [s.height,treasury,balance,xs,f.pendingSbd,f.reservedXor] false
  let rows ← r.touchedClaims.foldlM (claimSources s b) rows
  let rows := rows.mergeSort fun x y => x.1 <= y.1
  check (decide (rows.map Prod.fst).Nodup)
  check (rows.length <= 4096)
  let len ← get (r.evidenceSize s.height rows) .malformed
  check (len <= 8*1024*1024)

def rewardPayment (c : ObservedClaim) : Prog State Unit :=
  (Iroha.Isi.Asset.Numeric.Transfer.exec c.binding.pool c.plan.src c.plan.dst.account c.plan.amount).lift numericLens

def claim (a : AccountId) (x : ClaimRequest) : Prog State Unit := do
  require (a == x.account) .unauthorized
  let w ← view
  let _ ← readResult (planContext w.fam x.network x.expiry)
  require (x.expiry != 0 && x.plan.shape x.account) .policy
  let c ← readResult (observedClaim w.fam w.ledger x)
  require (x.plan == c.plan) .policy
  setFam (saveClaim w.fam c)
  rewardPayment c
  let m ← view
  readResult (evidenceBudget m.fam m.ledger c.binding)

theorem claim_ok (a x) (w v : World State) :
    (claim a x).run w = .ok ((),v) ↔ a = x.account ∧ planContext w.fam x.network x.expiry = .ok () ∧
    x.expiry ≠ 0 ∧ x.plan.shape x.account ∧ ∃ c, observedClaim w.fam w.ledger x = .ok c ∧
    x.plan = c.plan ∧ (rewardPayment c).run {w with fam := saveClaim w.fam c} = .ok ((),v) ∧
    evidenceBudget v.fam v.ledger c.binding = .ok () := by
  isi_ok [claim,readResult_ok]
  grind

theorem claim_within (a x) : (claim a x).Within Iroha.Isi.Asset.Numeric.transferClass := by
  unfold claim rewardPayment
  effects [readResult_within, Prog.Within.lift numericLens, Iroha.Isi.Asset.Numeric.Transfer.within]

theorem claim_authority (a x) {w v : World State} (h : (claim a x).run w = .ok ((),v)) :
    a = x.account := ((claim_ok ..).mp h).1

theorem paid_keeps_rewards (c : ObservedClaim) (w v : World State)
    (h : (rewardPayment c).run w = .ok ((),v)) : v.fam.rewards = w.fam.rewards := by
  unfold rewardPayment at h
  rw [Prog.run_lift] at h
  split at h <;> cases h <;> rfl

theorem claim_consumes (a x) {w v : World State} (h : (claim a x).run w = .ok ((),v)) :
    ∃ c, observedClaim w.fam w.ledger x = .ok c ∧ c.plan = x.plan ∧
      v.fam.rewards.receipts (c.binding.coordinates,c.receipt.sequence) = some c.receipt ∧
      v.fam.rewards.credits (c.binding.coordinates,x.plan.original) = .ok none ∧
      v.fam.rewards.sequences (c.binding.coordinates,x.plan.original) =
        .ok (some ⟨x.plan.original,x.plan.seq+1,c.compacted⟩) ∧
      v.fam.rewards.reserves c.binding.coordinates = .ok (some (c.remaining,c.receipt.sequence+1)) := by
  obtain ⟨_,_,_,_,c,hc,hp,hpay,_⟩ := (claim_ok ..).mp h
  refine ⟨c,hc,hp.symm,?_⟩
  rw [paid_keeps_rewards _ _ _ hpay, hp]
  simp [saveClaim, Iroha.Isi.Asset.replace]

/-- No other beneficiary loses credit or has to sign a new sequence. -/
theorem claim_preserves_other (a x) {w v : World State} (h : (claim a x).run w = .ok ((),v))
    (key : Nat × AccountId) (other : key.2 ≠ x.plan.original) :
    v.fam.rewards.sequences key = w.fam.rewards.sequences key ∧
    v.fam.rewards.credits key = w.fam.rewards.credits key := by
  obtain ⟨_,_,_,_,c,_,hp,hpay,_⟩ := (claim_ok ..).mp h
  rw [hp] at other
  have ne : key ≠ (c.binding.coordinates,c.plan.original) := fun eq => other (congrArg Prod.snd eq)
  rw [paid_keeps_rewards _ _ _ hpay]
  simp [saveClaim, Iroha.Isi.Asset.replace, ne]

theorem claim_conservation (a x) {w v : World State} (h : (claim a x).run w = .ok ((),v)) (d) :
    ∃ c, observedClaim w.fam w.ledger x = .ok c ∧ v.ledger.supply d +
      burnedBy d ((Iroha.Isi.Asset.Numeric.Transfer.exec c.binding.pool c.plan.src c.plan.dst.account c.plan.amount).trace
        ⟨w.ledger,w.authz,(saveClaim w.fam c).numeric⟩) = w.ledger.supply d := by
  obtain ⟨_,_,_,_,c,hc,_,hpay,_⟩ := (claim_ok ..).mp h
  refine ⟨c,hc,?_⟩
  unfold rewardPayment at hpay
  rw [Prog.run_lift] at hpay
  split at hpay
  · contradiction
  · rename_i mid he
    cases hpay
    exact Iroha.Isi.Asset.Numeric.Transfer.conservation _ _ _ _ _ _ he d

isi "iroha.instruction.v1::staking::ClaimPublicLaneRewards" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/staking.rs::impl Execute for ClaimPublicLaneRewards",
    "crates/iroha_data_model/src/nexus/staking.rs::impl PublicLaneFeeRewardClaimV1",
    "crates/iroha_core/src/validation_fee_rewards.rs::pub(crate) fn prepare_fee_reward_claim(",
    "crates/iroha_core/src/validation_fee_rewards.rs::fn observed_fee_reward_claim(",
    "crates/iroha_core/src/validation_fee_rewards.rs::fn claim_sequence(",
    "crates/iroha_core/src/validation_fee_rewards.rs::pub(crate) fn claim_fee_rewards(",
    "crates/iroha_core/src/validation_fee_rewards/beneficiary.rs::pub(super) fn owner_in_world(",
    "crates/iroha_core/src/validation_fee_rewards.rs::fn collect_pending_fee_evidence_records(",
    "crates/iroha_core/src/validation_fee_rewards.rs::fn pending_fee_evidence_fits(",
    "crates/iroha_core/src/validation_fee_rewards.rs::fn pending_proof_len(",
    "crates/iroha_core/src/validation_fee_rewards.rs::fn encoded_pending_proof_len(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for Transfer<Asset, Quantity, Account>"]
  model := claim
  characterization := [claim_ok]
  effects := [claim_within]
  authority := [claim_authority]
  conservation := [claim_conservation]
  invariant := [claim_consumes, claim_preserves_other]

end Iroha.Isi.Finance.Staking
