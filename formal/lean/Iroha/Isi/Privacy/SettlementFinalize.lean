import Iroha.Isi.Privacy.SettlementPrepare

/-! Global settlement publishes every checked leg atomically. Nullifier, root and recipient
references include the exact receipt digest, ordinal and consensus height. -/
namespace Iroha.Isi.Privacy.Settlement

def Receipt.shape (c : Material) (r : Receipt) : Bool :=
  let b := r.material.barrier
  let m := b.manifest
  b.version == 1 && m.valid c.toWire && decide (m.context ≤ r.height ∧ r.height ≤ m.expiry) &&
  b.deltas.length == m.legs.length && b.prepares.length == m.legs.length &&
  r.material.commits.length == m.legs.length && b.catalog.valid c.toWire m &&
  (r.material.commits.head?.map (fun q => q.body.prepared)) == some b.prepared &&
  decide ((b.deltas.flatMap (fun d => d.encrypted.map Encrypted.recipient)).Nodup) &&
  m.legs.zipIdx.all (fun (l,i) => (do
    let d ← b.deltas[i]?
    let p ← b.prepares[i]?
    let q ← r.material.commits[i]?
    let roster ← b.catalog.atLeg i
    let pb ← phaseBody c.toWire m roster l d false 1
    let cb ← phaseBody c.toWire m roster l d true b.prepared
    return d.valid && p.shape i pb && q.shape i cb).getD false) &&
  (c.receiptLength r).any (fun n => decide (n ≤ 4*1024*1024))

def Receipt.verified (c : Material) (r : Receipt) : Bool :=
  let b := r.material.barrier
  b.valid c.toWire && b.manifest.legs.zipIdx.all (fun (l,i) => (do
    let roster ← b.catalog.atLeg i
    let d ← b.deltas[i]?
    let q ← r.material.commits[i]?
    let cb ← phaseBody c.toWire b.manifest roster l d true b.prepared
    return q.verify c.toWire roster i cb).getD false)

structure Planned where
  delta : Delta
  pool : Pool
  ref : Ref

structure FinalPlan where
  binding : Binding
  receipt : Receipt
  keys : List Resource
  legs : List Planned

def finalizePlan (c : Material) (s : CarrierState) (a : AccountId) (v : Commit) : Option FinalPlan := do
  let b := v.barrier
  let m := b.manifest
  if a != m.sponsor then none else
  let hash ← c.commitPayloadHash v
  let instruction ← c.commitInstructionHash v
  let binding ← consume c s hash instruction
  let r := Receipt.mk v s.ctx.height
  guard (continuation c s && m.network == s.network && r.shape c && authorities c s b)
  guard (r.verified c && s.ctx.height != 0 && (s.receipts m.bundle).isNone && (s.aborts m.bundle).isNone)
  let ks ← exactLocks c.toWire s.staged b
  let digest ← c.receiptHash r
  guard (decide ((b.deltas.map Delta.key).Nodup))
  let plans ← b.deltas.zipIdx.mapM fun (d,i) => do
    let p ← nextPool c s m d
    guard (fresh s d p)
    return Planned.mk d p ⟨m.bundle,digest,i,s.ctx.height⟩
  return ⟨binding,r,ks,plans⟩

/-- Preflight requires every publication key to be vacant. Expressing the insertion as
left-biased union also exposes permanence directly to the reachable-state proof. -/
def fill {α : Type} (row : Option α) (v : Option α) : Option α :=
  match row with | some a => some a | none => v

def publish (c : Material) (s : CarrierState) (l : Planned) : CarrierState :=
  let d := l.delta
  let p := l.pool
  {s with
    pools := putRow s.pools d.key (some p)
    origins := putRow s.origins (d.key,p.epoch,p.root) (some (.settlement (c.referenceEncoding l.ref)))
    nullifiers := fun k => fill (s.nullifiers k)
      (if k.1 == d.key && d.nullifiers.contains k.2 then some l.ref else none)
    outputs := fun k => fill (s.outputs k)
      (if k.1 == d.key then (d.encrypted.find? (fun o => o.commitment == k.2)).map (l.ref,·) else none)
    recipients := fun k => fill (s.recipients k)
      (if (d.encrypted.map Encrypted.recipient).contains k then some l.ref else none)}

def finalizeAfter (c : Material) (s : CarrierState) (p : FinalPlan) : CarrierState :=
  let installed := p.legs.foldl (publish c) s
  let cleared := removeLocks installed p.keys
  let m := p.receipt.material.barrier.manifest
  {cleared with
    binding := some p.binding
    receipts := putRow s.receipts m.bundle (some p.receipt)
    receiptLegs := (p.receipt.height,m.legs.map Leg.key) :: s.receiptLegs}

def finalize (c : Material) (a : AccountId) (v : Commit) : Prog CarrierState Unit := do
  let s := (← view).fam
  let p ← expect (finalizePlan c s a v) .policy
  setFam (finalizeAfter c s p)

theorem finalize_ok (c : Material) (a : AccountId) (v : Commit) (w w' : World CarrierState) :
    (finalize c a v).run w = .ok ((),w') ↔
    ∃ p, finalizePlan c w.fam a v = some p ∧ w' = {w with fam := finalizeAfter c w.fam p} := by
  isi_ok [finalize]

theorem finalize_effects (c : Material) (a : AccountId) (v : Commit) :
    (finalize c a v).Within Effects.tables := by unfold finalize; effects

theorem finalize_sponsor {c a v w w'} (h : (finalize c a v).run w = .ok ((),w')) :
    a = v.barrier.manifest.sponsor := by
  obtain ⟨p,hp,_⟩ := (finalize_ok ..).1 h
  by_cases he : a = v.barrier.manifest.sponsor
  · exact he
  · simp [finalizePlan,he] at hp

theorem published_spend_persists {c : Material} {k : PoolKey × Nat} {r : Ref}
    (legs : List Planned) (s : CarrierState) (h : s.nullifiers k = some r) :
    (legs.foldl (publish c) s).nullifiers k = some r := by
  induction legs generalizing s with
  | nil => exact h
  | cons l ls ih => exact ih _ (by simp [publish,fill,h])

inductive CarrierReachable (c : Material) (start : World CarrierState) : World CarrierState → Prop
  | initial : CarrierReachable c start start
  | prepareStep : CarrierReachable c start w → (prepare c a b).run w = .ok ((),w') → CarrierReachable c start w'
  | abortStep : CarrierReachable c start w → (abort c a m r).run w = .ok ((),w') → CarrierReachable c start w'
  | commitStep : CarrierReachable c start w → (finalize c a v).run w = .ok ((),w') → CarrierReachable c start w'

theorem reachable_spend_persists {c start w k r} (h : CarrierReachable c start w)
    (spent : start.fam.nullifiers k = some r) : w.fam.nullifiers k = some r := by
  induction h with
  | initial => exact spent
  | prepareStep _ he hi => rw [(prepare_no_finalization he).2.2.2.1]; exact hi
  | abortStep _ he hi => rw [(abort_preserves_funds he).2.2]; exact hi
  | commitStep _ he hi =>
    obtain ⟨p,_,rfl⟩ := (finalize_ok ..).1 he
    exact published_spend_persists p.legs _ hi

theorem finalized_spend_persists {c a v w w' k r}
    (h : (finalize c a v).run w = .ok ((),w')) (spent : w.fam.nullifiers k = some r) :
    w'.fam.nullifiers k = some r :=
  reachable_spend_persists (.commitStep .initial h) spent

isi "iroha.private_settlement.finalize_atomic_bundle.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for FinalizeAtomicPrivateSettlementV1",
    "crates/iroha_core/src/state.rs::pub(crate) fn apply_private_settlement_receipt_v1(",
    "crates/iroha_core/src/state.rs::fn release_private_settlement_lock_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_receipt_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn exact_staged_lock_keys_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub(crate) fn rebuild_private_settlement_lock_indexes_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn prepare_barrier_from_receipt_v1(",
    "crates/iroha_core/src/private_settlement/protocol.rs::pub fn verify_private_settlement_receipt_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement.rs::impl PrivateSettlementReceiptV1",
    "crates/iroha_core/src/private_settlement/state.rs::impl PrivateSettlementPoolStateExtV1 for PrivateSettlementPoolStateV1"]
  model := finalize
  characterization := [finalize_ok]
  effects := [finalize_effects]
  authority := [finalize_sponsor]
  invariant := [finalized_spend_persists]

end Iroha.Isi.Privacy.Settlement
