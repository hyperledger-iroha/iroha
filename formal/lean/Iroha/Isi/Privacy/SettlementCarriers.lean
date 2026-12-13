import Iroha.Isi.Privacy.SettlementBarrier
import Iroha.Isi.Privacy.PolicyClosure
import Iroha.Isi.Privacy.Governance

/-! Shared native carrier state. The one-shot binding is the transaction overlay's
pre-established authenticated identity. All bounds and equality checks at consumption
are explicit. Settlement locks and receipt legs project into the governance read view. -/
namespace Iroha.Isi.Privacy.Settlement

inductive Reason where
  | expired | participantRejected | auditUnavailable | sidecarUnavailable
  deriving DecidableEq

structure AbortReceipt where
  network : Nat
  bundle : Nat
  digest : Nat
  height : Nat
  reason : Reason
  deriving DecidableEq

structure Commit where
  /-- All Prepare fields are recoverable from the actual commit bundle.
  The prepared digest is the first Commit body's digest. -/
  barrier : Barrier
  commits : List Cert
  deriving DecidableEq

structure Receipt where
  material : Commit
  height : Nat
  deriving DecidableEq

structure Ref where
  bundle : Nat
  receipt : Nat
  leg : Nat
  height : Nat
  deriving DecidableEq

structure Binding where
  payload : Nat
  instruction : Nat
  signedBytes : Nat
  requiredBytes : Nat
  continuation : Bool
  consumed : Bool
  deriving DecidableEq

structure Key where
  disabled : Bool
  activation : Nat
  expiry : Option Nat

/-- One row of an ordinary-account plan: its ticket (a debit's ticket names its funding lock),
the exact balance bucket and the quantity. -/
structure AccountRow where
  ticket : Nat
  bucket : AssetKey
  quantity : Nat
  deriving DecidableEq

/-- `PrivateSettlementAccountBatchV1`: the public ordinary-account debits and credits of a bridge
bundle. -/
structure AccountPlan where
  network : Nat
  debits : List AccountRow
  credits : List AccountRow
  deriving DecidableEq

/-- The fields of a native escrow row (`AssetEscrowRecord`) that account redemption reads and
writes. `locked` is `kind = Lock ∧ status = Locked`; `payer` is the seller. -/
structure AccountLock where
  payer : AccountId
  asset : AssetDefId
  custody : AccountId
  amount : Nat
  remaining : Nat
  buyer : Option AccountId
  release : Option AccountId
  expires : Option Nat
  evidence : List Nat
  locked : Bool
  deriving DecidableEq

structure CarrierState extends State where
  network : Nat
  parameter : Option (String × List UInt8)
  consensus : Consensus.Policy
  binding : Option Binding
  staged : List (Resource × Lock)
  receipts : Nat → Option Receipt
  aborts : Nat → Option AbortReceipt
  nullifiers : PoolKey × Nat → Option Ref
  outputs : PoolKey × Nat → Option (Ref × Encrypted)
  recipients : Nat → Option Ref
  committees : Nat → List (Nat × List UInt8)
  /-- Physical index under the peer's public key. The Boolean selects Committee role. -/
  keyIndex : Nat → List (Bool × Nat)
  keyRows : Bool × Nat → Option Key
  /-- `AccountId::bind_signer_policy` of the sponsor and its carried policy. -/
  sponsorBinds : AccountId → Option Nat → Bool
  /-- Threshold and members' weights of a carried multisig policy. -/
  policyShape : Nat → Nat × List Nat
  /-- Native escrow rows by escrow id, as account redemption reads and closes them. -/
  escrows : Nat → Option AccountLock
  /-- `block_unix_timestamp_ms`. -/
  nowMs : Nat

structure Material extends Wire where
  hashes : Crypto
  codec : Closure.Codec
  abortHash : Manifest → Reason → Option Nat
  /-- Register's instruction digest, which covers its account plan. -/
  prepareHash : Barrier → Option AccountPlan → Option Nat
  commitPayloadHash : Commit → Option Nat
  /-- Finalize's instruction digest, which covers its account plan. -/
  commitInstructionHash : Commit → Option AccountPlan → Option Nat
  receiptHash : Receipt → Option Nat
  receiptLength : Receipt → Option Nat
  referenceEncoding : Ref → Nat
  /-- `authorization_for_pools`: the digest of a canonical, bounded plan, balanced per asset,
  whose cohort pools for its routes and assets are exactly these. -/
  planDigest : AccountPlan → List PoolKey → Option Nat
  /-- `private_settlement_account_funding_lock_id_v1(network, ticket)`. -/
  lockId : Nat → Nat → Nat
  /-- `private_settlement_account_batch_authorization_v1(network, digest)`: a lock's evidence. -/
  lockEvidence : Nat → Nat → Nat
  /-- `escrow_custody_account_id(network, escrow, asset)`. -/
  custodyAccount : Nat → Nat → AssetDefId → AccountId

/-- `private_settlement_account_authorization_v1`. A plan is on the manifest's network, covers
every leg, and every delta binds its digest over exactly the manifest's pools. Without a plan,
no delta binds one. The result is the plan's digest, if any. -/
def accountAuthorization (c : Material) (m : Manifest) (ds : List Delta) :
    Option AccountPlan → Option (Option Nat)
  | none => if ds.all (·.account == none) then some none else none
  | some p => do
    guard (p.network == m.network && ds.length == m.legs.length)
    let d ← c.planDigest p (m.legs.map Leg.key)
    guard (ds.all (·.account == some d))
    return some d

def readPolicy (c : Material) (s : CarrierState) : Option Closure.Extension := do
  let row := (s.policy .ivm).getD (.initial .ivm)
  if !(s.policy .ivm).all (fun r => r.protocol == .ivm && r.validAt s.ctx.height) then none else
  let ext ← match s.parameter with
    | none => some Closure.Extension.baseline
    | some (id,bytes) => do
      if id != "private_settlement_policy_v1" || bytes.length > 4096 then none else
      let p ← c.codec.decode bytes
      if c.codec.encode p == some bytes && p.valid then some p else none
  if ext.validAt s.ctx.height && (s.parameter.isNone || ext.matches c.codec row) then some ext else none

def consume (c : Material) (s : CarrierState) (payload instruction : Nat) : Option Binding := do
  if s.ctx.height ≤ 1 then none else
  let b ← s.binding
  let cap ← if b.continuation then some (4*1024*1024) else
    (readPolicy c s).map (fun e => e.limits.carrierBytes)
  if b.payload != payload || b.instruction != instruction || cap == 0 ||
    max b.signedBytes b.requiredBytes > cap || b.consumed then none else
    some {b with consumed := true}

def continuation (c : Material) (s : CarrierState) : Bool :=
  c.hashes.settlementProfile && s.consensus.valid && (readPolicy c s).isSome &&
    (s.policy .ivm).all (fun r => r.protocol == .ivm && r.current.protocol == r.protocol && r.current.valid &&
      r.pending.all (validUpdate r.current))

def withLocks (s : CarrierState) (rows : List (Resource × Lock)) : CarrierState :=
  {s with
    staged := rows
    lockedHeads := rows.filterMap (fun (k,_) => match k with
      | .poolHead key _ _ => some key
      | _ => none)}

def removeLocks (s : CarrierState) (ks : List Resource) : CarrierState :=
  withLocks s (s.staged.filter (fun row => !ks.contains row.1))

def abortKeys (c : Material) (s : CarrierState) (r : AbortReceipt) : Option (List Resource) := do
  if (s.receipts r.bundle).isSome || (s.aborts r.bundle).isSome then none else
  match lookupLock s.staged (.bundle r.bundle) with
  | none => if s.staged.any (owned r.bundle) then none else some []
  | some (.barrier b _ _) =>
    if c.manifestHash b.manifest == some r.digest then exactLocks c.toWire s.staged b else none
  | _ => none

def abortPlan (c : Material) (s : CarrierState) (a : AccountId) (m : Manifest) (r : Reason) :
    Option (Binding × AbortReceipt × List Resource) := do
  if a != m.sponsor then none else
  let digest ← c.manifestHash m
  let instruction ← c.abortHash m r
  let binding ← consume c s digest instruction
  if !m.valid c.toWire || a != m.sponsor || s.ctx.height < m.context ||
    decide (m.expiry < s.ctx.height) != (r == .expired) then none else
  let receipt := AbortReceipt.mk m.network m.bundle digest s.ctx.height r
  if m.bundle == 1 || digest == 1 || s.ctx.height == 0 || !continuation c s ||
    receipt.network != s.network then none else
  let ks ← abortKeys c s receipt
  return (binding,receipt,ks)

def abortAfter (s : CarrierState) (plan : Binding × AbortReceipt × List Resource) : CarrierState :=
  {removeLocks s plan.2.2 with
    binding := some plan.1
    aborts := putRow s.aborts plan.2.1.bundle (some plan.2.1)}

def abort (c : Material) (a : AccountId) (m : Manifest) (r : Reason) : Prog CarrierState Unit := do
  let s := (← view).fam
  let plan ← expect (abortPlan c s a m r) .policy
  setFam (abortAfter s plan)

theorem abort_ok (c : Material) (a : AccountId) (m : Manifest) (r : Reason) (w w' : World CarrierState) :
    (abort c a m r).run w = .ok ((),w') ↔
    ∃ plan, abortPlan c w.fam a m r = some plan ∧ w' = {w with fam := abortAfter w.fam plan} := by
  isi_ok [abort]

theorem abort_effects (c : Material) (a : AccountId) (m : Manifest) (r : Reason) :
    (abort c a m r).Within Effects.tables := by unfold abort; effects

theorem abort_sponsor {c a m r w w'} (h : (abort c a m r).run w = .ok ((),w')) : a = m.sponsor := by
  obtain ⟨p,hp,_⟩ := (abort_ok ..).1 h
  by_cases he : a = m.sponsor
  · exact he
  · simp [abortPlan, he] at hp

theorem abort_preserves_funds {c a m r w w'} (h : (abort c a m r).run w = .ok ((),w')) :
    w'.ledger = w.ledger ∧ w'.fam.pools = w.fam.pools ∧ w'.fam.nullifiers = w.fam.nullifiers := by
  obtain ⟨p,_,rfl⟩ := (abort_ok ..).1 h
  exact ⟨rfl,rfl,rfl⟩

isi "iroha.private_settlement.abort_atomic_bundle.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for AbortAtomicPrivateSettlementV1",
    "crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::fn private_settlement_abort_receipt_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn consume_private_settlement_carrier_binding_v1(",
    "crates/iroha_core/src/private_settlement/carrier.rs::impl PrivateSettlementCarrierBindingV1",
    "crates/iroha_core/src/private_settlement/policy.rs::pub fn read(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_abort_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn exact_staged_lock_keys_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub(crate) fn rebuild_private_settlement_lock_indexes_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn apply_private_settlement_abort_v1(",
    "crates/iroha_core/src/state.rs::fn release_private_settlement_lock_v1("]
  model := abort
  characterization := [abort_ok]
  effects := [abort_effects]
  authority := [abort_sponsor]
  invariant := [abort_preserves_funds]

end Iroha.Isi.Privacy.Settlement
