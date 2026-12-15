import Iroha.Isi.PrivateSwap.Pool

/-!
# Priced Prepare registration

The sponsor registers a certified priced Prepare barrier. Registration verifies the barrier and both
Prepare certificates, the committed admission window, the swap pool's configuration and the APX1
statement digest, both routes and committees, and then either recognizes a fully reverified retry
of the live registration (which writes nothing but the consumed carrier) or, for a new bundle,
checks identifier separation from the ordinary family, the swap pool's exact predecessor and free
successor slot, a dry run of both note legs, and the window, capacity and sixteen vacant resource rows. A new
registration writes only locks and the registration: no note, root, nullifier or pool head moves.
-/

namespace Iroha.Isi.PrivateSwap

open Iroha.Isi.Privacy (putRow)
open Iroha.Isi.Privacy.Settlement (routeActive admittedNow admitsAnchor)

/-- `check_priced_manifest_gates_v1` with the registration's own admission and policy reads. -/
def manifestGates (r : Rules) (s : State) (a : AccountId) (b : Barrier) (pool : PoolRecord) : Bool :=
  admittedNow r.crypto s.notes && r.barrierVerified b && b.deltas.all (·.account.isNone) &&
  b.network == s.network && b.sponsor == a &&
  r.sponsorValid a && r.admits s.notes b && pool.configDigest == b.swap.configDigest &&
  r.manifestAgrees b pool.config && r.statementOk b pool.config

/-- Every leg's route is native at the block height and its committee is the committed authority at
the barrier's authority-context height. -/
def legsAuthorized (r : Rules) (s : State) (b : Barrier) : Bool :=
  b.legs.zipIdx.all fun (route, i) =>
    (r.authority b i).any fun authority => routeActive s.notes route && s.committees authority b.context

/-- `check_priced_note_registration_v1` runs only for a fresh registration. Completion uses
`planLegs` against the then-current frontier without repeating the window or capacity gate. -/
def noteRegistration (s : State) (b : Barrier) : Bool :=
  b.deltas.all fun d => (s.notes.pools d.key).any fun p => admitsAnchor s.staged p d.anchorEpoch

/-- The gates of a new bundle: no ordinary receipt, abort, count or barrier row under its
identifier; the head gates of `check_priced_head_gates_v1`; vacant resource rows; a valid shape. -/
def freshGates (r : Rules) (s : State) (b : Barrier) (pool : PoolRecord) (successor : Head)
    (rows : List (LockKey × LockRec)) (registration : Registration) : Bool :=
  !s.terminals b.bundle && (s.counts b.bundle).isNone && (lookup s.staged (.bundle b.bundle)).isNone &&
  (s.headLocks b.swap.pool).isNone && pool.head == b.swap.predecessor &&
  (s.transitions (b.swap.pool, b.swap.predecessor.epoch)).isNone && r.successorValid pool.config successor &&
  noteRegistration s b && rows.all (fun row => (lookup s.staged row.1).isNone) && r.registrationValid registration

inductive PreparePlan where
  /-- `Ok(None)`: a fully reverified retry of the live registration. -/
  | retry (carrier : Carrier)
  /-- A new registration with its rows. -/
  | fresh (carrier : Carrier) (rows : List (LockKey × LockRec)) (registration : Registration)

/-- `RegisterPricedSettlementPrepareV1::execute`: the signer is the sponsor before the carrier is
consumed; then `apply_priced_prepare_registration_v1`. The note legs are planned at the block height
with the zero receipt digest (`Hash::prehashed([0; 32])`, here one); only their governance digests are
kept. -/
def preparePlan (r : Rules) (s : State) (a : AccountId) (b : Barrier) : Option PreparePlan := do
  if a != b.sponsor then none else
  let k ← consume r s .registerPrepare (r.prepareIdentity b)
  let pos ← position s
  let pool ← s.pools b.swap.pool
  if !(manifestGates r s a b pool && legsAuthorized r s b) then none else
  match s.bundles b.bundle with
  | some (.registered existing) =>
    if r.quorumEquivalent existing.barrier b && (exactLocks s existing.barrier).isSome then
      some (.retry k) else none
  | some _ => none
  | none => do
    let successor ← b.successor
    let legs ← planLegs r s b pos.height 1
    let rows ← lockRows b
    let registration : Registration := ⟨b, pos, (none, none), legs.map Leg.revision⟩
    if freshGates r s b pool successor rows registration then some (.fresh k rows registration) else none

def prepareAfter (s : State) (b : Barrier) : PreparePlan → State
  | .retry k => {s with carrier := some k}
  | .fresh k rows registration =>
    {s.withRows (rows ++ s.staged) with
      carrier := some k
      counts := putRow s.counts b.bundle (some rows.length)
      headLocks := putRow s.headLocks b.swap.pool (some (headLockOf b))
      bundles := putRow s.bundles b.bundle (some (.registered registration))
      events := s.events ++ [.prepareRegistered b.bundle b.prepared b.swap.pool b.expiry]}

def registerPrepare (r : Rules) (a : AccountId) (b : Barrier) : Prog State Unit := do
  let s := (← view).fam
  let p ← expect (preparePlan r s a b) .policy
  setFam (prepareAfter s b p)

theorem registerPrepare_ok (r : Rules) (a : AccountId) (b : Barrier) (w w' : World State) :
    (registerPrepare r a b).run w = .ok ((), w') ↔
      ∃ p, preparePlan r w.fam a b = some p ∧ w' = {w with fam := prepareAfter w.fam b p} := by
  isi_ok [registerPrepare]

theorem registerPrepare_effects (r : Rules) (a : AccountId) (b : Barrier) :
    (registerPrepare r a b).Within Effects.tables := by
  unfold registerPrepare; effects

/-- Only the intent's sponsor registers. -/
theorem registerPrepare_sponsor {r a b w w'} (h : (registerPrepare r a b).run w = .ok ((), w')) :
    a = b.sponsor := by
  obtain ⟨p, hp, _⟩ := (registerPrepare_ok ..).1 h
  by_cases e : a = b.sponsor
  · exact e
  · simp [preparePlan, e] at hp

/-- Registration settles nothing: the note pools, root provenance, replay tables, swap pools and
transitions are unchanged. -/
theorem registerPrepare_no_settlement {r a b w w'} (h : (registerPrepare r a b).run w = .ok ((), w')) :
    w'.fam.notes.pools = w.fam.notes.pools ∧ w'.fam.notes.origins = w.fam.notes.origins ∧
      w'.fam.nullifiers = w.fam.nullifiers ∧ w'.fam.outputs = w.fam.outputs ∧
      w'.fam.recipients = w.fam.recipients ∧ w'.fam.pools = w.fam.pools ∧
      w'.fam.transitions = w.fam.transitions := by
  obtain ⟨p, _, rfl⟩ := (registerPrepare_ok ..).1 h
  cases p <;> exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

end Iroha.Isi.PrivateSwap
