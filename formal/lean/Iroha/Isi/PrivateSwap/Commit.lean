import Iroha.Isi.PrivateSwap.Prepare
import Iroha.Isi.Privacy.SettlementRotation

/-!
# Priced Commit records and release after expiry

There is no sponsor option after registration (`specs/private_swap.md` §8). Any account may record a
Commit certificate of a registered bundle at or before its expiry. The certificate, not the signer,
authorizes. The transaction that records the last certificate settles in one overlay: both note
legs, the swap pool's successor head with its transition, the terminal receipt and the release of
exactly the registered locks. No abort exists before expiry. After expiry any account may release
exactly the registered locks, and no note moves.
-/

namespace Iroha.Isi.PrivateSwap

open Iroha.Isi.Privacy (putRow)
open Iroha.Isi.Privacy.Settlement (rotationBody exactRetry)

/-- The live registration of a bundle. -/
def registered (s : State) (bundle : Nat) : Option Registration :=
  match s.bundles bundle with
  | some (.registered registration) => some registration
  | _ => none

theorem registered_eq_some {s : State} {bundle : Nat} {registration : Registration} :
    registered s bundle = some registration ↔ s.bundles bundle = some (.registered registration) := by
  unfold registered
  split <;> simp_all

theorem position_height {s : State} {pos : Position} (h : position s = some pos) :
    pos.height = s.notes.ctx.height := by
  unfold position at h
  cases hi : s.index with
  | none => simp [hi] at h
  | some i =>
    simp only [hi, Option.bind_some] at h
    split at h
    · cases h; rfl
    · cases h

/-! ## `iroha.private_swap.record_priced_commit.v1` -/

/-- `plan_priced_commit_record_v1` before the slot split: a structurally valid committed policy, a
well-formed certificate, `registered_at < position` and `height ≤ expiry`, the executing network,
and a free slot for the verified certificate's leg. -/
def commitGates (r : Rules) (s : State) (x : Cert) (pos : Position) (registration : Registration)
    (ordinal : Nat) : Bool :=
  r.continuation s.notes && r.certShape x && decide (pos.height ≤ registration.barrier.expiry) &&
  registration.registeredAt.before pos && x.network == s.network &&
  registration.barrier.network == s.network && decide (ordinal < 2) &&
  (registration.recorded.get ordinal).isNone

inductive CommitPlan where
  /-- The other leg's certificate is still missing: this certificate and its position only. -/
  | recorded (carrier : Carrier) (registration : Registration) (ordinal body : Nat)
  /-- Both certificates present: the whole settlement. -/
  | completed (carrier : Carrier) (legs : List Leg) (receipt : Receipt) (digest : Nat)
      (keys : List LockKey) (pool : PoolRecord) (ordinal body : Nat)

/-- The completion's checks: a valid receipt, the governance digests pinned at registration, the
swap pool's configuration, its exact predecessor with a free successor slot, and an admitted
successor. -/
def completionGates (r : Rules) (s : State) (registration : Registration) (receipt : Receipt)
    (legs : List Leg) (pool : PoolRecord) : Bool :=
  let b := registration.barrier
  r.receiptValid receipt && legs.map Leg.revision == registration.revisions &&
  pool.configDigest == b.swap.configDigest && pool.head == b.swap.predecessor &&
  (s.transitions (b.swap.pool, b.swap.predecessor.epoch)).isNone &&
  r.successorValid pool.config receipt.successor

def commitPlan (r : Rules) (s : State) (x : Cert) : Option CommitPlan := do
  let k ← consume r s .recordCommit (r.commitIdentity x)
  let pos ← position s
  let registration ← registered s x.bundle
  let b := registration.barrier
  let ordinal ← r.commitOrdinal b x
  let keys ← exactLocks s b
  let body ← r.bodyDigest x
  if !commitGates r s x pos registration ordinal then none else
  let record : Record := ⟨x, pos⟩
  match registration.recorded.get (1 - ordinal) with
  | none =>
    let next := {registration with recorded := registration.recorded.set ordinal record}
    if r.registrationValid next then some (.recorded k next ordinal body) else none
  | some other => do
    let successor ← b.successor
    let receipt : Receipt := ⟨b, registration.registeredAt,
      if ordinal == 0 then (record, other) else (other, record), pos, successor, registration.revisions⟩
    let digest ← r.receiptDigest receipt
    let legs ← planLegs r s b pos.height digest
    let pool ← s.pools b.swap.pool
    if completionGates r s registration receipt legs pool then
      some (.completed k legs receipt digest keys pool ordinal body) else none

def commitAfter (r : Rules) (s : State) (x : Cert) : CommitPlan → State
  | .recorded k registration ordinal body =>
    {s with
      carrier := some k
      bundles := putRow s.bundles x.bundle (some (.registered registration))
      events := s.events ++ [.commitRecorded x.bundle ordinal body]}
  | .completed k legs receipt digest keys pool ordinal body =>
    let b := receipt.barrier
    let released := releaseLocks (legs.foldl (publish r) s) x.bundle b.swap.pool keys
    {released with
      carrier := some k
      notes := {released.notes with
        receiptLegs := (s.notes.ctx.height, legs.map Leg.key) :: s.notes.receiptLegs}
      pools := putRow s.pools b.swap.pool (some {pool with head := receipt.successor})
      transitions := putRow s.transitions (b.swap.pool, b.swap.predecessor.epoch)
        (some ⟨b.swap.predecessor, receipt.successor, receipt.finalizedAt, .settlement x.bundle digest⟩)
      bundles := putRow s.bundles x.bundle (some (.completed receipt))
      events := s.events ++ [.commitRecorded x.bundle ordinal body,
        .completed x.bundle digest b.swap.pool receipt.successor]}

/-- `RecordPricedSettlementCommitV1::execute`: the signer is not read. -/
def recordCommit (r : Rules) (_a : AccountId) (x : Cert) : Prog State Unit := do
  let s := (← view).fam
  let p ← expect (commitPlan r s x) .policy
  setFam (commitAfter r s x p)

theorem recordCommit_ok (r : Rules) (a : AccountId) (x : Cert) (w w' : World State) :
    (recordCommit r a x).run w = .ok ((), w') ↔
      ∃ p, commitPlan r w.fam x = some p ∧ w' = {w with fam := commitAfter r w.fam x p} := by
  isi_ok [recordCommit]

theorem recordCommit_effects (r : Rules) (a : AccountId) (x : Cert) :
    (recordCommit r a x).Within Effects.tables := by
  unfold recordCommit; effects

/-- Any account may record: the outcome does not depend on the signer. -/
theorem recordCommit_permissionless (r : Rules) (a a' : AccountId) (x : Cert) (w : World State) :
    (recordCommit r a x).run w = (recordCommit r a' x).run w := rfl

theorem commitPlan_gates {r s x p} (h : commitPlan r s x = some p) :
    ∃ pos registration ordinal, position s = some pos ∧ registered s x.bundle = some registration ∧
      commitGates r s x pos registration ordinal = true := by
  unfold commitPlan at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, pos, hpos, registration, hreg, ordinal, _, _, _, _, _, h⟩ := h
  refine ⟨pos, registration, ordinal, hpos, hreg, ?_⟩
  by_cases c : commitGates r s x pos registration ordinal = true
  · exact c
  · simp [c] at h

/-- A Commit is recorded only against a live registration, after it, and at or before its expiry. -/
theorem recordCommit_within_expiry {r a x w w'} (h : (recordCommit r a x).run w = .ok ((), w')) :
    ∃ registration, w.fam.bundles x.bundle = some (.registered registration) ∧
      w.fam.notes.ctx.height ≤ registration.barrier.expiry := by
  obtain ⟨p, hp, _⟩ := (recordCommit_ok ..).1 h
  obtain ⟨pos, registration, _, hpos, hreg, c⟩ := commitPlan_gates hp
  simp only [commitGates, Bool.and_eq_true, decide_eq_true_eq, and_assoc] at c
  exact ⟨registration, registered_eq_some.1 hreg, position_height hpos ▸ c.2.2.1⟩

/-- The per-receipt leg log grows only by this height's completion. -/
theorem recordCommit_receipt_log {r a x w w'} (h : (recordCommit r a x).run w = .ok ((), w')) :
    w'.fam.notes.receiptLegs = w.fam.notes.receiptLegs ∨
      ∃ keys, w'.fam.notes.receiptLegs = (w.fam.notes.ctx.height, keys) :: w.fam.notes.receiptLegs := by
  obtain ⟨p, _, rfl⟩ := (recordCommit_ok ..).1 h
  cases p with
  | recorded => exact Or.inl rfl
  | completed _ legs => exact Or.inr ⟨legs.map Leg.key, rfl⟩

/-- `rotate_private_settlement_pool_policy_v1` refuses a rotation that is not an exact retry when a
receipt of the current height applied a leg to the pool. A priced completion logs its legs there, so
the governed note pool cannot rotate at the height of a priced completion on it. -/
theorem rotation_refused_after_receipt {c : Iroha.Isi.Privacy.Settlement.Crypto}
    {s : Iroha.Isi.Privacy.Settlement.State} {e : Nat} {g cur : Iroha.Isi.Privacy.Settlement.Governance}
    {p : Iroha.Isi.Privacy.Settlement.Pool} (retry : exactRetry cur g p = false)
    (logged : s.receiptLegs.any (fun (h, ks) => h == s.ctx.height && ks.contains g.key) = true) :
    rotationBody c s e g cur p = none := by
  unfold rotationBody
  simp only [retry, logged, Bool.or_true]
  split <;> simp

/-! ## `iroha.private_swap.release_expired.v1` -/

structure ReleasePlan where
  carrier : Carrier
  release : Release
  keys : List LockKey

/-- `plan_priced_release_v1`: a live registration under the presented identifier and prepared
digest, the executing network, a height past its expiry, and exactly its lock set. -/
def releasePlan (r : Rules) (s : State) (bundle prepared : Nat) : Option ReleasePlan := do
  let k ← consume r s .releaseExpired (r.releaseIdentity bundle prepared)
  let pos ← position s
  let registration ← registered s bundle
  let b := registration.barrier
  let keys ← exactLocks s b
  let release : Release := ⟨b, registration.registeredAt, registration.recorded, pos, registration.revisions⟩
  if r.continuation s.notes && b.bundle == bundle && b.prepared == prepared && b.network == s.network &&
      decide (b.expiry < pos.height) && r.releaseValid release then some ⟨k, release, keys⟩ else none

def releaseAfter (s : State) (bundle prepared : Nat) (p : ReleasePlan) : State :=
  {releaseLocks s bundle p.release.barrier.swap.pool p.keys with
    carrier := some p.carrier
    bundles := putRow s.bundles bundle (some (.released p.release))
    events := s.events ++ [.released bundle prepared]}

/-- `ReleaseExpiredPricedSettlementV1::execute`: the signer is not read. -/
def releaseExpired (r : Rules) (_a : AccountId) (bundle prepared : Nat) : Prog State Unit := do
  let s := (← view).fam
  let p ← expect (releasePlan r s bundle prepared) .policy
  setFam (releaseAfter s bundle prepared p)

theorem releaseExpired_ok (r : Rules) (a : AccountId) (bundle prepared : Nat) (w w' : World State) :
    (releaseExpired r a bundle prepared).run w = .ok ((), w') ↔
      ∃ p, releasePlan r w.fam bundle prepared = some p ∧
        w' = {w with fam := releaseAfter w.fam bundle prepared p} := by
  isi_ok [releaseExpired]

theorem releaseExpired_effects (r : Rules) (a : AccountId) (bundle prepared : Nat) :
    (releaseExpired r a bundle prepared).Within Effects.tables := by
  unfold releaseExpired; effects

/-- Any account may release after expiry: the outcome does not depend on the signer. -/
theorem releaseExpired_permissionless (r : Rules) (a a' : AccountId) (bundle prepared : Nat)
    (w : World State) :
    (releaseExpired r a bundle prepared).run w = (releaseExpired r a' bundle prepared).run w := rfl

/-- No release before expiry: it needs a live registration whose expiry is below the block height. -/
theorem releaseExpired_after_expiry {r a bundle prepared w w'}
    (h : (releaseExpired r a bundle prepared).run w = .ok ((), w')) :
    ∃ registration, w.fam.bundles bundle = some (.registered registration) ∧
      registration.barrier.expiry < w.fam.notes.ctx.height := by
  obtain ⟨p, hp, _⟩ := (releaseExpired_ok ..).1 h
  unfold releasePlan at hp
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hp
  obtain ⟨_, _, pos, hpos, registration, hreg, _, _, hp⟩ := hp
  refine ⟨registration, registered_eq_some.1 hreg, ?_⟩
  split at hp
  · rename_i c
    simp only [Bool.and_eq_true, decide_eq_true_eq, and_assoc] at c
    exact position_height hpos ▸ c.2.2.2.2.1
  · cases hp

/-- A release moves no note and no pool head. -/
theorem releaseExpired_moves_nothing {r a bundle prepared w w'}
    (h : (releaseExpired r a bundle prepared).run w = .ok ((), w')) :
    w'.fam.notes.pools = w.fam.notes.pools ∧ w'.fam.notes.origins = w.fam.notes.origins ∧
      w'.fam.nullifiers = w.fam.nullifiers ∧ w'.fam.outputs = w.fam.outputs ∧
      w'.fam.recipients = w.fam.recipients ∧ w'.fam.pools = w.fam.pools ∧
      w'.fam.transitions = w.fam.transitions := by
  obtain ⟨p, _, rfl⟩ := (releaseExpired_ok ..).1 h
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

end Iroha.Isi.PrivateSwap
