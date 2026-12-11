import Iroha.Isi.Privacy.SettlementCarriers

/-! All-Prepare registration writes only durable locks. Its checks derive the successor
frontier against the existing pool and recheck the committed committee and conflict maps. -/
namespace Iroha.Isi.Privacy.Settlement

def liveKey (s : CarrierState) (height peer : Nat) : Bool :=
  (s.keyIndex peer).any fun id => id.1 && (s.keyRows id).any fun k =>
    !k.disabled && decide (k.activation ≤ height) && k.expiry.all (fun e => decide (height < e))

def authorities (c : Material) (s : CarrierState) (b : Barrier) : Bool :=
  b.manifest.legs.zipIdx.all fun (l,i) =>
    let r := l.key.route
    let h := b.manifest.context
    routeActive s.toState r && l.ordinal == i &&
      (b.catalog.atLeg i).any (fun roster =>
        roster.signedKeys c.toWire && r.incarnation != 1 &&
        (s.lanes r.lane).any (fun lane => h != 0 && r.lane != 0 && lane.space == r.space &&
          decide (lane.activeFrom ≤ h) && lane.closing.all (fun e => decide (h < e)) &&
          lane.incarnation % 2 == 1 && lane.incarnation == r.incarnation) &&
        s.committees r.lane == roster.validators.zip roster.pops &&
        roster.validators.all (liveKey s h))

def admitsManifest (s : CarrierState) (m : Manifest) (ext : Closure.Extension) : Bool :=
  let row := (s.policy .ivm).getD (.initial .ivm)
  ext.limits.valid && decide (2 ≤ m.legs.length ∧ m.legs.length ≤ ext.limits.participants) &&
  m.context != 0 && decide (m.context ≤ s.ctx.height ∧ s.ctx.height ≤ m.expiry ∧
    m.context < m.expiry ∧ m.expiry - m.context ≤ ext.limits.expiry) &&
  ext.pending.all (fun p => decide (m.expiry < p.effective)) &&
  row.pending.all (fun u => !(Schedules.opens row.current && !Schedules.opens u.next) ||
    decide (m.expiry < u.effective)) &&
  (s.multisig m.sponsor).all fun (threshold,weights) =>
    decide (threshold ≤ ((weights.mergeSort (· ≥ ·)).take 16).sum)

def nextPool (c : Material) (s : CarrierState) (m : Manifest) (d : Delta) : Option Pool := do
  let g ← s.governance d.key
  let p ← s.pools d.key
  guard (p.valid c.hashes && g.valid && g.current.active m.context && g.current.active s.ctx.height &&
    g.current.retirement.all (fun r => decide (m.expiry < r)) && g.current.digest == p.governance &&
    g.key == p.key && d.key == p.key && d.version == 1 && d.asset == g.asset && d.audit == g.current.audit &&
    d.auditEpoch == g.current.epoch && d.oldRoot == p.root && d.oldEpoch == p.epoch &&
    decide (p.epoch < u64Max) && d.newEpoch == p.epoch+1 && d.valid)
  let program ← c.hashes.programId
  let f ← d.outputs.foldlM (appendLeaf c.hashes program p.key.id) p.frontier
  let next := {p with epoch := p.epoch+1, root := c.hashes.root f, frontier := f}
  guard (next.root != p.root && next.root == d.newRoot && next.valid c.hashes)
  return next

def fresh (s : CarrierState) (d : Delta) (p : Pool) : Bool :=
  (s.origins (d.key,p.epoch,p.root)).isNone && d.nullifiers.all (fun n => (s.nullifiers (d.key,n)).isNone) &&
  d.outputs.all (fun v => (s.outputs (d.key,v)).isNone) &&
  d.encrypted.all (fun o => (s.recipients o.recipient).isNone)

def newRows (c : Material) (s : CarrierState) (b : Barrier) : Option (List (Resource × Lock)) := do
  let id := b.manifest.bundle
  let h := s.ctx.height
  guard (b.valid c.toWire && h != 0 && decide (b.manifest.context ≤ h ∧ h < b.manifest.expiry))
  guard ((s.receipts id).isNone && (s.aborts id).isNone)
  if (lookupLock s.staged (.bundle id)).isSome then
    let _ ← exactLocks c.toWire s.staged b
    return s.staged
  guard (!s.staged.any (owned id) && b.lockable c.toWire h)
  guard (b.deltas.all fun d => (nextPool c s b.manifest d).any (fresh s d))
  let rows := b.resourceRows h
  guard (rows.all fun r => (lookupLock s.staged r.1).isNone)
  return rows ++ s.staged

def preparePlan (c : Material) (s : CarrierState) (a : AccountId) (b : Barrier) :
    Option (Binding × List (Resource × Lock)) := do
  if a != b.manifest.sponsor then none else
  let hash ← c.prepareHash b
  let binding ← consume c s b.prepared hash
  guard (admittedNow c.hashes s.toState && b.manifest.network == s.network)
  let policy ← readPolicy c s
  guard (admitsManifest s b.manifest policy && authorities c s b)
  return (binding, ← newRows c s b)

def prepareAfter (s : CarrierState) (p : Binding × List (Resource × Lock)) : CarrierState :=
  {withLocks s p.2 with binding := some p.1}

def prepare (c : Material) (a : AccountId) (b : Barrier) : Prog CarrierState Unit := do
  let s := (← view).fam
  let p ← expect (preparePlan c s a b) .policy
  setFam (prepareAfter s p)

theorem prepare_ok (c : Material) (a : AccountId) (b : Barrier) (w w' : World CarrierState) :
    (prepare c a b).run w = .ok ((),w') ↔
    ∃ plan, preparePlan c w.fam a b = some plan ∧ w' = {w with fam := prepareAfter w.fam plan} := by
  isi_ok [prepare]

theorem prepare_effects (c : Material) (a : AccountId) (b : Barrier) :
    (prepare c a b).Within Effects.tables := by unfold prepare; effects

theorem prepare_sponsor {c a b w w'} (h : (prepare c a b).run w = .ok ((),w')) : a = b.manifest.sponsor := by
  obtain ⟨p,hp,_⟩ := (prepare_ok ..).1 h
  by_cases he : a = b.manifest.sponsor
  · exact he
  · simp [preparePlan,he] at hp

theorem prepare_no_finalization {c a b w w'} (h : (prepare c a b).run w = .ok ((),w')) :
    w'.fam.pools = w.fam.pools ∧ w'.fam.origins = w.fam.origins ∧
    w'.fam.recipients = w.fam.recipients ∧ w'.fam.nullifiers = w.fam.nullifiers ∧
    w'.fam.outputs = w.fam.outputs ∧ w'.fam.receipts = w.fam.receipts := by
  obtain ⟨_,_,rfl⟩ := (prepare_ok ..).1 h
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

isi "iroha.private_settlement.register_atomic_prepare.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for RegisterAtomicPrivateSettlementPrepareV1",
    "crates/iroha_core/src/state.rs::pub(crate) fn apply_private_settlement_prepare_locks_v1(",
    "crates/iroha_core/src/private_settlement/protocol.rs::pub fn validate_private_settlement_committee_authority_v1(",
    "crates/iroha_core/src/private_settlement/protocol.rs::pub fn validate_private_settlement_prepare_barrier_v1(",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::pub fn validate_admission(",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::pub fn validate_private_settlement_sponsor_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_prepare_locks_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn exact_staged_lock_keys_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub(crate) fn rebuild_private_settlement_lock_indexes_v1(",
    "crates/iroha_core/src/private_settlement/state.rs::impl PrivateSettlementPoolStateExtV1 for PrivateSettlementPoolStateV1",
    "crates/iroha_core_privacy/src/privacy_engines/proof_managed_accumulator.rs::pub fn append_proof_managed_commitments_v1("]
  model := prepare
  characterization := [prepare_ok]
  effects := [prepare_effects]
  authority := [prepare_sponsor]
  invariant := [prepare_no_finalization]

end Iroha.Isi.Privacy.Settlement
