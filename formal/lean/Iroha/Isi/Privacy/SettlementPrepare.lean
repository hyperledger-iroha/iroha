import Iroha.Isi.Privacy.SettlementCarriers

/-! All-Prepare registration writes only durable locks. It checks each leg's retained anchor
against the current window, reserves room for every registered leg and rechecks the committed
committee and conflict maps. Finalize appends outputs to the current head.
The manifest carries a multisig sponsor’s quorum policy, which must bind to the sponsor
(`validate_sponsor`).
A bridge bundle registers the exact ordinary-account plan that its deltas bind. No other
bundle registers one. Register pins each debit's funding lock until the bundle finalizes,
aborts or expires. -/
namespace Iroha.Isi.Privacy.Settlement

def liveKey (s : CarrierState) (height peer : Nat) : Bool :=
  (s.keyIndex peer).any fun id => id.1 && (s.keyRows id).any fun k =>
    !k.disabled && decide (k.activation ≤ height) && k.expiry.all (fun e => decide (height < e))

/-- The lane record names exactly the roster's validators in order. A BLS-normal roster also carries
the record's proofs of possession; an ML-DSA-65 roster has none to compare. -/
def committeeMatches (c : Wire) (roster : Roster) (committee : List (Nat × List UInt8)) : Bool :=
  committee.map Prod.fst == roster.validators &&
  (roster.suite c == some .mldsa || committee.map Prod.snd == roster.pops)

/-- The committed committee authority of every leg at the manifest's context height, with
`route` deciding whether the leg's incarnation is usable at this block. -/
def authoritiesWith (route : State → Route → Bool) (c : Material) (s : CarrierState)
    (b : Barrier) : Bool :=
  b.manifest.legs.zipIdx.all fun (l,i) =>
    let r := l.key.route
    let h := b.manifest.context
    route s.toState r && l.ordinal == i &&
      (b.catalog.atLeg i).any (fun roster =>
        roster.signedKeys c.toWire && r.incarnation != 1 &&
        (s.lanes r.lane).any (fun lane => h != 0 && r.lane != 0 && lane.space == r.space &&
          decide (lane.activeFrom ≤ h) && lane.closing.all (fun e => decide (h < e)) &&
          lane.incarnation % 2 == 1 && lane.incarnation == r.incarnation) &&
        committeeMatches c.toWire roster (s.committees r.lane) &&
        roster.validators.all (liveKey s h))

/-- New work (Register) needs every incarnation to admit the preceding global anchor. -/
def authorities (c : Material) (s : CarrierState) (b : Barrier) : Bool :=
  authoritiesWith routeActive c s b

/-- Finalize continues a registered bundle: each incarnation must still exist. -/
def continuedAuthorities (c : Material) (s : CarrierState) (b : Barrier) : Bool :=
  authoritiesWith routePresent c s b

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

/-- Epochs a registered anchor may trail the current head (`PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1`). -/
def anchorWindow : Nat := 1024

/-- Registered legs one pool may hold (`PRIVATE_SETTLEMENT_MAX_REGISTERED_LEGS_PER_POOL_V1`). -/
def maxRegisteredLegs : Nat := 4096

/-- Leaves of the depth-32 note tree. -/
def treeLeaves : Nat := 2^32

/-- The current pool of a leg, after the checks registration and finalization share: the
governance binding, and an anchor that is a retained root no later than the head. -/
def anchoredPool (c : Crypto) (s : State) (context expiry height : Nat) (d : Delta) : Option Pool := do
  let g ← s.governance d.key
  let p ← s.pools d.key
  guard (p.valid c && g.valid && g.current.active context && g.current.active height &&
    g.current.retirement.all (fun r => decide (expiry < r)) && g.current.digest == p.governance &&
    g.key == p.key && d.key == p.key && d.version == 1 && d.asset == g.asset && d.audit == g.current.audit &&
    d.auditEpoch == g.current.epoch && decide (d.anchorEpoch ≤ p.epoch) &&
    (d.anchorEpoch != p.epoch || d.anchorRoot == p.root) &&
    (s.origins (d.key,d.anchorEpoch,d.anchorRoot)).isSome && d.valid)
  return p

/-- The pool after the leg's outputs are appended to its current frontier. -/
def nextPool (c : Crypto) (s : State) (context expiry height : Nat) (d : Delta) : Option Pool := do
  let p ← anchoredPool c s context expiry height d
  guard (decide (p.epoch < u64Max))
  let program ← c.programId
  let f ← d.outputs.foldlM (appendLeaf c program p.key.id) p.frontier
  let next := {p with epoch := p.epoch+1, root := c.root f, frontier := f}
  guard (next.root != p.root && next.valid c)
  return next

/-- Output rows of registered legs on one pool: three per leg, of either settlement family. -/
def registeredOutputs (staged : List (Resource × Lock)) (k : PoolKey) : Nat :=
  (staged.filter fun row => match row.1 with
    | .output key _ => key == k
    | _ => false).length

/-- Whether one more registered leg fits the per-pool cap and the tree, counting every
registered leg, so every registered leg can always finalize. -/
def hasCapacity (staged : List (Resource × Lock)) (p : Pool) : Bool :=
  let rows := registeredOutputs staged p.key
  let legs := rows / 3 + 1
  decide (rows < maxRegisteredLegs * 3 ∧ legs ≤ maxRegisteredLegs ∧ p.frontier.size + 3 * legs ≤ treeLeaves)

/-- Registration checks age and room once, across ordinary and priced legs sharing the pool.
Both planners separately verify the retained root, including on later execution. -/
def admitsAnchor (staged : List (Resource × Lock)) (p : Pool) (epoch : Nat) : Bool :=
  epoch != 0 && decide (epoch ≤ p.epoch ∧ p.epoch - epoch ≤ anchorWindow) && hasCapacity staged p

def freshSpends (s : CarrierState) (d : Delta) : Bool :=
  d.nullifiers.all (fun n => (s.nullifiers (d.key,n)).isNone) &&
  d.outputs.all (fun v => (s.outputs (d.key,v)).isNone) &&
  d.encrypted.all (fun o => (s.recipients o.recipient).isNone)

def fresh (s : CarrierState) (d : Delta) (p : Pool) : Bool :=
  (s.origins (d.key,p.epoch,p.root)).isNone && freshSpends s d

/-- Registration's gate for one leg: the shared checks, the anchor window of the current head,
the pool's capacity, and unspent nullifiers and unused outputs and recipients. -/
def registrable (c : Material) (s : CarrierState) (m : Manifest) (d : Delta) : Bool :=
  (anchoredPool c.hashes s.toState m.context m.expiry s.ctx.height d).any fun p =>
    admitsAnchor s.staged p d.anchorEpoch && freshSpends s d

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
  guard (decide ((b.deltas.map Delta.key).Nodup) && b.deltas.all (registrable c s b.manifest))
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
    "crates/iroha_data_model/src/nexus/private_settlement/committee_signature.rs::impl PrivateSettlementCommitteeSuiteV1 {",
    "crates/iroha_data_model/src/nexus/private_settlement/committee_signature.rs::impl PrivateSettlementQuorumSignatureV1 {",
    "crates/iroha_data_model/src/nexus/private_settlement/context/authority.rs::pub fn validate_private_settlement_authority_cryptography_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement/context/authority.rs::pub fn validate_private_settlement_committee_assignment_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement.rs::pub fn private_settlement_encrypted_output_has_codec_shape_v1(",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::pub fn validate_admission(",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::pub fn validate_private_settlement_sponsor_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_prepare_locks_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub(crate) fn pool_registration_has_capacity_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn ensure_pool_registration_capacity_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement.rs::pub const fn private_settlement_anchor_in_window_v1(",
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
