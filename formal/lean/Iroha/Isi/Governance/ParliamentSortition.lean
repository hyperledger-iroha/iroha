import Iroha.Isi.Governance.ParliamentState

/-! Reducer steps from qualification to a sealed roster (`reducer_sortition.rs`). -/

namespace Iroha.Isi.Governance.Parliament

/-- Chain facts and pure derivations a step reads. -/
structure Env where
  height : Nat
  beacon : Nat
  committee : Body → Nat
  invitationBlocks : Nat
  findingBlocks : Nat
  timed : Timed
  minDelay : Nat
  /-- The canonical eligible snapshot, `none` outside the V1 registry or byte bounds. -/
  candidates : Option (List AccountId)
  /-- A persisted, verified finalized pulse `(beacon, height, id)`. -/
  pulse : Nat → Nat → Nat → Bool
  /-- Some verified pulse exists at `(beacon, height)`. -/
  pulseAt : Nat → Nat → Bool
  /-- `verified_pq_governance_pulse_v1`: the opening that the certified headers record for
  `(beacon, height)` while every validator votes with a post-quantum key. -/
  pqOpening : Nat → Nat → Option Nat
  /-- `derive_attempt_body_plan_v1`: ranked primaries and alternates of one body. -/
  draw : (pulse : Nat) → List AccountId → List Body → Body → List AccountId × List AccountId
  assignment : (election : Nat) → AccountId → Nat
  bodyId : (election : Nat) → List Seat → Nat
  ballotId : (body sequence : Nat) → Nat
  tleId : (ballot key beacon height : Nat) → Nat
  /-- A validated active TLE key session. -/
  tleKey : Nat → Bool
  findingRoot : Nat → List Nat → Nat
  canonicalCert : Certificate → Bool

/-- `parliament_sortition_seed_v1`: a recorded post-quantum opening is the only pulse of its slot.
Without one, a draw needs the persisted threshold pulse. Timed ballots read `pulse` alone. -/
def Env.sortitionPulse (env : Env) (beacon h id : Nat) : Bool :=
  match env.pqOpening beacon h with
  | some expected => expected == id
  | none => env.pulse beacon h id

theorem Env.sortitionPulse_opening {env : Env} {beacon h id expected : Nat}
    (opened : env.pqOpening beacon h = some expected) :
    env.sortitionPulse beacon h id = true ↔ id = expected := by
  simp only [Env.sortitionPulse, opened]
  exact ⟨fun h => (beq_iff_eq.mp h).symm, fun h => beq_iff_eq.mpr h.symm⟩

theorem Env.sortitionPulse_threshold {env : Env} {beacon h id : Nat}
    (absent : env.pqOpening beacon h = none) :
    env.sortitionPulse beacon h id = env.pulse beacon h id := by
  simp [Env.sortitionPulse, absent]

def escalate (a : Attempt) (id target : Nat) : Step :=
  ([(a.isActive id, .policy), (!a.riskLocked, .policy), (target != a.risk, .policy),
    (decide (a.risk ≤ target ∧ target ≤ 3), .policy)], { a with risk := target })

def qualify (a : Attempt) (id : Nat) : Step :=
  ([(a.isActive id, .policy), (a.stage == 0, .policy), (!a.required.isEmpty, .malformed)],
   { a with stage := (a.required.head?.map (·.1.stage)).getD 0 })

/-- Bodies in stage order whose active generation ended without a roster. -/
def Attempt.failedBodies (a : Attempt) : List Body :=
  [.rules, .agenda, .interest, .review, .coordination, .mpc, .fma, .oversight, .policy,
   .confirmation].filter fun b =>
    ((a.activeElection b).bind a.elections.get).any (·.status == .noRoster) ||
    ((a.activeCapacity b).bind a.capacities.get).any (·.status == .noRoster)

def Attempt.initialBodies (a : Attempt) : List Body :=
  (a.required.map (·.1)).filter (· != .confirmation)

def ascending : List Nat → Bool
  | x :: y :: rest => decide (x < y) && ascending (y :: rest)
  | _ => true

/-- `validate_sortition_registration_batch_v1`. -/
def batchChecks (a : Attempt) (id : Nat) (rs : List Request) : List (Bool × Err) :=
  let f := rs.head?
  let hasPrior := a.initialBodies.any fun b => (a.activeElection b).isSome || (a.activeCapacity b).isSome
  [(a.isActive id, .policy), (!rs.isEmpty && ascending (rs.map (·.body.stage)), .malformed),
   (rs.all (fun r => r.attempt == id && some r.height == f.map (·.height) &&
      some r.pulseHeight == f.map (·.pulseHeight) && some r.beacon == f.map (·.beacon) &&
      some r.candidates == f.map (·.candidates)), .malformed)] ++
  (if a.usedPulses.isEmpty then
    [(rs.map (·.body) == a.initialBodies, .malformed),
     (hasPrior || rs.all (·.sequence == 0), .policy),
     (!hasPrior || a.initialBodies.all (fun b =>
        ((a.activeCapacity b).bind a.capacities.get).any (·.status == .noRoster)), .policy)]
   else
    [(if a.failedBodies.isEmpty then rs.length == 1 else rs.map (·.body) == a.failedBodies, .malformed)]) ++
  [(f.all (fun r => !(a.generations.map (·.1)).contains (r.beacon, r.pulseHeight)), .policy)]

/-- `ensure_sortition_generation_pulse_height_v1`: the first native pulse height at or after the
frozen delay and above every earlier generation of the beacon. -/
def slotOk (a : Attempt) (r : Request) : Bool :=
  let mine := a.generations.filter (·.1.1 == r.beacon)
  let prior := (mine.filter (fun g => decide (g.1.2 < r.pulseHeight))).map (·.1.2)
  let earliest := max (r.height + a.pulseDelay) (prior.foldl (fun m h => max m (h + 1)) 0)
  mine.all (fun g => decide (g.1.2 < r.pulseHeight) || (g.1.2 == r.pulseHeight && g.2 == r.height)) &&
  decide (0 < earliest ∧ 2 ≤ a.epochLength) &&
  r.pulseHeight == earliest + (a.epochLength - 1 - earliest % a.epochLength) &&
  decide (r.pulseHeight + 1 ≤ u64Max)

/-- `ensure_sortition_generation_redraw_available_v1`. -/
def redrawOk (a : Attempt) (r : Request) : Bool :=
  (a.generations.map (·.1)).contains (r.beacon, r.pulseHeight) ||
  (a.sequence == 0 && a.generations.isEmpty) || decide (a.redraws < maxRedraws)

/-- Retry rules against the active predecessor of the body. -/
def predecessorOk (a : Attempt) (r : Request) : Bool :=
  match a.activeElection r.body, a.activeCapacity r.body with
  | none, none => r.sequence == 0
  | some e, none => (a.elections.get e).any fun x => x.status == .noRoster &&
      x.failedAt.any (fun h => decide (h ≤ r.height)) && decide (x.req.sequence < maxRetries) &&
      r.sequence == x.req.sequence + 1
  | none, some c => (a.capacities.get c).any fun x => x.status == .noRoster &&
      decide (x.failedAt < r.height) && decide (x.req.sequence < maxRetries) &&
      r.sequence == x.req.sequence + 1
  | some _, some _ => false

/-- The sealed Policy Jury of the attempt. -/
def Attempt.policyJury (a : Attempt) : Option BodyState :=
  ((a.activeBody .policy).bind a.bodies.get)

/-- A Confirmation Jury request is fresh and disjoint from the Policy Jury. -/
def freshOk (a : Attempt) (r : Request) (snapshot : List AccountId) : Bool :=
  r.body != .confirmation ||
  ((a.bindings.get .policy).any (fun x => decide (x.1 ≤ r.height) &&
      (r.sequence != 0 || r.height == x.1)) &&
   a.policyJury.any (fun j => snapshot.all (fun c => !(j.members.map (·.member)).contains c)))

def requestChecks (a : Attempt) (r : Request) (snapshot : List AccountId) (small : Bool) :
    List (Bool × Err) :=
  let hidden := (a.hidden r.body).getD false
  [(a.drawable r.body, .policy), (decide (r.sequence ≤ maxRetries), .policy),
   (r.canonical && r.candidates == snapshot.length, .malformed),
   (decide (1 ≤ r.target ∧ r.target ≤ maxTarget) && (!hidden || decide (floor ≤ r.target)), .malformed),
   (if small then decide (snapshot.length < floor)
     else !snapshot.isEmpty && (!hidden || decide (floor ≤ snapshot.length)), .policy),
   (decide (r.height < r.pulseHeight), .policy), (slotOk a r, .policy),
   (a.usedSlots.all (fun s => s.1 != r.beacon || decide (s.2 < r.pulseHeight)), .policy),
   (freshOk a r snapshot, .policy),
   (a.elections.all (fun e => e.2.req.id != r.id) && a.capacities.all (fun e => e.2.req.id != r.id) &&
     (a.elections.get r.election).isNone && (a.capacities.get r.election).isNone, .alreadyExists),
   (redrawOk a r, .policy), (predecessorOk a r, .policy)]

def supersede (a : Attempt) (b : Body) : Attempt :=
  let a := match (a.activeElection b).bind (fun i => (a.elections.get i).map (i, ·)) with
    | some (i, e) => { a with elections := a.elections.set i { e with status := .superseded } }
    | none => a
  match (a.activeCapacity b).bind (fun i => (a.capacities.get i).map (i, ·)) with
  | some (i, c) => { a with capacities := a.capacities.set i { c with status := .superseded } }
  | none => a

/-- `register_sortition_request`. -/
def registerOne (a : Attempt) (r : Request) (snapshot : List AccountId) : Attempt :=
  let s := supersede a r.body
  { s with
    riskLocked := s.riskLocked || r.body == .policy
    activeElection := put s.activeElection r.body (some r.election)
    activeCapacity := put s.activeCapacity r.body none
    elections := s.elections.set r.election ⟨r, snapshot, .awaiting, none, [], [], none, none, [], [], none⟩ }

/-- `record_hidden_sortition_capacity_failure`. -/
def capacityOne (a : Attempt) (r : Request) (snapshot : List AccountId) : Attempt :=
  let s := supersede a r.body
  { s with
    riskLocked := s.riskLocked || r.body == .policy
    activeElection := put s.activeElection r.body none
    activeCapacity := put s.activeCapacity r.body (some r.election)
    capacities := s.capacities.set r.election ⟨r, snapshot, .noRoster, r.height⟩ }

/-- Register a batch on a working copy; every request is checked against the copy it meets. -/
def registerAll (small : Bool) (snapshot : List AccountId) : Attempt → List Request → Step
  | a, [] => ([], a)
  | a, r :: rs =>
    let t := registerAll small snapshot
      (if small then capacityOne a r snapshot else registerOne a r snapshot) rs
    (requestChecks a r snapshot small ++ t.1, t.2)

/-- `apply_parliament_sortition_request_batch_v1` over the eligible snapshot `cs`. -/
def sortition (env : Env) (a : Attempt) (id : Nat) (rs : List Request) (cs : List AccountId) : Step :=
  let hiddenAsked := rs.any fun r => (a.hidden r.body).getD false
  let small := decide (cs.length < floor) && hiddenAsked
  let t := registerAll small cs a rs
  let last := rs.any (·.sequence == maxRetries) || t.2.redraws == maxRedraws
  ([(rs.all (fun r => r.height == env.height && r.beacon == env.beacon &&
      r.target == env.committee r.body), .policy)] ++ batchChecks a id rs ++ t.1,
   if small && last then { t.2 with status := .rejected } else t.2)

/-- `RegisterInitialSortition`: the caller chooses nothing; `make` derives the canonical batch. -/
def initialSortition (env : Env) (make : Attempt → List AccountId → List Request) (a : Attempt)
    (id : Nat) : Step :=
  let cs := env.candidates.getD []
  let t := sortition env a id (make a cs) cs
  ([(a.isActive id, .policy), (some a.stage == a.required.head?.map (·.1.stage), .policy),
    (a.elections.isEmpty && a.capacities.isEmpty && a.usedPulses.isEmpty && a.usedSlots.isEmpty &&
      a.bodies.isEmpty && a.bindings.isEmpty, .policy), (env.candidates.isSome, .policy)] ++ t.1, t.2)

/-- `RegisterSortitionRequest`: the snapshot is the one the first requested body must use. -/
def retrySortition (env : Env) (a : Attempt) (id : Nat) (rs : List Request) : Step :=
  let confirm := rs.head?.any (·.body == .confirmation)
  let jury := (a.policyJury.map (fun j => j.members.map (·.member))).getD []
  let cs := (env.candidates.getD []).filter (fun c => !(confirm && jury.contains c))
  let t := sortition env a id rs cs
  ([(!rs.isEmpty, .malformed), (env.candidates.isSome, .policy), (!confirm || a.policyJury.isSome, .notFound),
    (rs.head?.all (fun r => (a.hidden r.body).isSome), .policy)] ++ t.1, t.2)

end Iroha.Isi.Governance.Parliament
