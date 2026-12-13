import Iroha.Isi.Privacy.SettlementCarriers

/-! All-Prepare registration writes only durable locks. Its checks derive the successor
frontier against the existing pool and recheck the committed committee and conflict maps. A
multisig sponsor's quorum is read from the policy the manifest carries, which must bind to the
sponsor (`validate_sponsor`).
A bridge bundle registers the exact ordinary-account plan that its deltas bind; no other
bundle registers one. Register pins each debit's funding lock until the bundle finalizes,
aborts or expires. -/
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
  s.sponsorBinds m.sponsor m.sponsorPolicy &&
  m.sponsorPolicy.all fun p => let (threshold,weights) := s.policyShape p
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

/-- `plan_private_settlement_prepare_locks_v1`. A lock pinned by another bundle is an existing
key, so it refuses Register. -/
def newRows (c : Material) (s : CarrierState) (b : Barrier) (pins : List Nat) :
    Option (List (Resource × Lock)) := do
  let id := b.manifest.bundle
  let h := s.ctx.height
  guard (b.valid c.toWire && h != 0 && decide (b.manifest.context ≤ h ∧ h < b.manifest.expiry))
  guard ((s.receipts id).isNone && (s.aborts id).isNone)
  if (lookupLock s.staged (.bundle id)).isSome then
    let _ ← exactLocks c.toWire s.staged b
    guard (pinsOf s.staged id == pins)
    return s.staged
  guard (!s.staged.any (owned id) && b.lockable c.toWire h pins)
  guard (b.deltas.all fun d => (nextPool c s b.manifest d).any (fresh s d))
  let rows := b.resourceRows h pins
  guard (rows.all fun r => (lookupLock s.staged r.1).isNone)
  return rows ++ s.staged

def withDigest : Option AccountPlan → Option Nat → Option (AccountPlan × Nat)
  | some p, some d => some (p,d)
  | _, _ => none

/-- A debit's funding lock, as Register and `redeem` both check it on the current ledger: live,
released only by its payer, holding exactly the debit untouched, bound to this batch's evidence,
in its derived custody account, which holds at least that amount. Only Register checks the lock's
`expires_at_ms` (`pinnable`); while the lock is pinned its expiry is suspended. -/
def debitLock (c : Material) (s : CarrierState) (l : Ledger) (p : AccountPlan) (ev : Nat)
    (d : AccountRow) : Option (Nat × AccountLock × AssetKey) :=
  match s.escrows (c.lockId p.network d.ticket) with
  | none => none
  | some r =>
    if r.locked = true ∧ r.payer = d.bucket.account ∧ r.asset = d.bucket.definition ∧
        r.buyer = some r.payer ∧ r.release = some r.payer ∧ r.amount = d.quantity ∧
        r.remaining = r.amount ∧ r.evidence = [ev] ∧
        r.custody = c.custodyAccount p.network (c.lockId p.network d.ticket) r.asset ∧
        r.remaining ≤ l.amount ⟨r.custody, r.asset, d.bucket.scope⟩
    then some (c.lockId p.network d.ticket, r, ⟨r.custody, r.asset, d.bucket.scope⟩) else none

/-- `pin_funding_locks`: Register checks every debit's funding lock as `redeem` does, and that it
has not expired, and pins one lock per debit in debit order. The locks are of distinct assets. A
bundle without a plan pins nothing. Lock kind, orderbook markers and controls are not modelled. -/
def pinnable (c : Material) (s : CarrierState) (l : Ledger) :
    Option (AccountPlan × Nat) → Option (List Nat)
  | none => some []
  | some (p,digest) => do
    guard (p.network == s.network)
    let locks ← p.debits.mapM (debitLock c s l p (c.lockEvidence p.network digest))
    guard (locks.all (fun x => x.2.1.expires.any (fun e => decide (s.nowMs < e))) &&
      decide ((locks.map (·.2.1.asset)).Nodup))
    return locks.map (·.1)

/-- `ensure_settleable_plan`: every row's asset exists and admits the row's quantity, and every
credit names an existing account. As in `payouts`, the ledger's numeric spec admission stands in
for the bucket resolution and atomic-scale check of `validate_bucket`. -/
def settleable (l : Ledger) : Option AccountPlan → Bool
  | none => true
  | some p => (p.debits ++ p.credits).all (fun r => (l.spec r.bucket.definition).any (·.admits r.quantity)) &&
      p.credits.all (fun r => l.account r.bucket.account)

def preparePlan (c : Material) (s : CarrierState) (l : Ledger) (a : AccountId) (b : Barrier)
    (plan : Option AccountPlan) : Option (Binding × List (Resource × Lock)) := do
  if a != b.manifest.sponsor then none else
  let auth ← accountAuthorization c b.manifest b.deltas plan
  guard (settleable l plan)
  let pins ← pinnable c s l (withDigest plan auth)
  let hash ← c.prepareHash b plan
  let binding ← consume c s b.prepared hash
  guard (admittedNow c.hashes s.toState && b.manifest.network == s.network)
  let policy ← readPolicy c s
  guard (admitsManifest s b.manifest policy && authorities c s b)
  return (binding, ← newRows c s b pins)

def prepareAfter (s : CarrierState) (p : Binding × List (Resource × Lock)) : CarrierState :=
  {withLocks s p.2 with binding := some p.1}

def prepare (c : Material) (a : AccountId) (b : Barrier) (plan : Option AccountPlan) :
    Prog CarrierState Unit := do
  let w ← view
  let p ← expect (preparePlan c w.fam w.ledger a b plan) .policy
  setFam (prepareAfter w.fam p)

theorem prepare_ok (c : Material) (a : AccountId) (b : Barrier) (plan : Option AccountPlan)
    (w w' : World CarrierState) :
    (prepare c a b plan).run w = .ok ((),w') ↔
    ∃ p, preparePlan c w.fam w.ledger a b plan = some p ∧ w' = {w with fam := prepareAfter w.fam p} := by
  isi_ok [prepare]

theorem prepare_effects (c : Material) (a : AccountId) (b : Barrier) (plan : Option AccountPlan) :
    (prepare c a b plan).Within Effects.tables := by unfold prepare; effects

theorem prepare_sponsor {c a b plan w w'} (h : (prepare c a b plan).run w = .ok ((),w')) :
    a = b.manifest.sponsor := by
  obtain ⟨p,hp,_⟩ := (prepare_ok ..).1 h
  by_cases he : a = b.manifest.sponsor
  · exact he
  · simp [preparePlan,he] at hp

/-- A registered barrier's deltas bind exactly the registered plan: a bridge bundle cannot
register without its plan, and no plan rides on a bundle whose deltas bind none. -/
theorem prepare_authorized {c a b plan w w'} (h : (prepare c a b plan).run w = .ok ((),w')) :
    (accountAuthorization c b.manifest b.deltas plan).isSome := by
  obtain ⟨p,hp,_⟩ := (prepare_ok ..).1 h
  cases ha : accountAuthorization c b.manifest b.deltas plan with
  | some _ => rfl
  | none =>
    by_cases he : a = b.manifest.sponsor
    · simp [preparePlan,he,ha] at hp
    · simp [preparePlan,he] at hp

/-- Register refuses a plan that Finalize could not credit in the current ledger: every row's
asset exists and admits the row's quantity, and every credited account exists. -/
theorem prepare_settleable {c a b plan w w'} (h : (prepare c a b plan).run w = .ok ((),w')) :
    settleable w.ledger plan = true := by
  obtain ⟨p,hp,_⟩ := (prepare_ok ..).1 h
  cases hs : settleable w.ledger plan with
  | true => rfl
  | false =>
    by_cases he : a = b.manifest.sponsor
    · cases ha : accountAuthorization c b.manifest b.deltas plan with
      | none => simp [preparePlan,he,ha] at hp
      | some _ => simp [preparePlan,he,ha,hs,guard,failure] at hp
    · simp [preparePlan,he] at hp

theorem prepare_no_finalization {c a b plan w w'} (h : (prepare c a b plan).run w = .ok ((),w')) :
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
    "crates/iroha_core_privacy/src/privacy_engines/proof_managed_accumulator.rs::pub fn append_proof_managed_commitments_v1(",
    "crates/iroha_data_model/src/isi/private_settlement.rs::fn private_settlement_account_authorization_v1<",
    "crates/iroha_core/src/smartcontracts/isi/escrow/account_settlement.rs::pub(in crate::smartcontracts::isi) fn ensure_settleable_plan(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/account_settlement.rs::pub(in crate::smartcontracts::isi) fn pin_funding_locks(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/account_settlement.rs::fn funding_locks(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_staged_lock_records_v1("]
  model := prepare
  characterization := [prepare_ok]
  effects := [prepare_effects]
  authority := [prepare_sponsor]
  invariant := [prepare_no_finalization, prepare_authorized, prepare_settleable]

end Iroha.Isi.Privacy.Settlement
