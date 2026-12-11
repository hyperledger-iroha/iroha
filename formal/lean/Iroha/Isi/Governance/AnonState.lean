import Iroha.Isi.Governance.ParliamentState

/-!
# The anonymous Parliament family: state and reducer steps

`AnonymousParliamentAttemptStateV1` as far as transactions read and write it
(`governance/parliament_anonymous/{deliberation,election,credentials}.rs`). The positioned
block-start pass, which draws, seals, opens, closes and enacts, is not a transaction. Bodies,
statuses, seats and quorums are those of the plain family.
-/

namespace Iroha.Isi.Governance.Anonymous
open Parliament (Body Status Seat quorum)

structure Election where
  body : Body
  sequence : Nat
  id : Nat
  primaries : List Seat
  alternates : List Seat
  accepted : List Nat
  declined : List Nat
  /-- `closed`, with its no-roster verdict. -/
  closed : Option Bool
  deriving DecidableEq

inductive GStatus where
  | awaiting
  | evidence (recordedAt : Nat)
  /-- Drawn at this time; `feasible` is `assignment_cap.is_some()`. -/
  | drawn (at_ : Nat) (feasible : Bool)
  deriving DecidableEq

structure Generation where
  requestHeight : Nat
  slot : Nat
  candidates : List AccountId
  elections : List Election
  status : GStatus
  deriving DecidableEq

structure Phase where
  phase : Nat
  entered : Nat
  early : Option Nat
  deriving DecidableEq

structure Finding where
  excluded : List Nat
  endorsements : Table Nat Nat
  /-- The quorum root, or `none` when quorum became unreachable, with its time. -/
  decision : Option (Option Nat × Nat)
  deriving DecidableEq

structure BodyState where
  instance_ : Nat
  seats : List Seat
  /-- Newest first. -/
  phases : List Phase
  finding : Option Finding
  deriving DecidableEq

/-- The frozen policy values transactions read. -/
structure Policy where
  required : List Body
  delay : Nat
  cadence : Nat
  maxRetries : Nat
  maxRedraws : Nat
  maxAttempts : Nat
  invitationMs : Nat
  findingMs : Nat
  minimumBond : Nat
  /-- `binding_ballot_policies(tier)` succeeds. -/
  ballots : Nat → Bool
  target : Body → Nat

structure Attempt where
  id : Nat
  content : Nat
  sequence : Nat
  /-- `proposal_operator_v1` of the stored proposal. -/
  operator : Option AccountId
  /-- The stored proposal is a runtime upgrade. -/
  isRuntime : Bool
  risk : Nat
  riskLocked : Bool
  stage : Nat
  status : Status
  policy : Policy
  redrawsBefore : Nat
  createdAt : Nat
  started : Option Nat
  early : Option Nat
  /-- Newest first. -/
  generations : List Generation
  bodies : Table Body BodyState

abbrev Step := List (Bool × Err) × Attempt

def Step.missing (a : Attempt) : Step := ([(false, .notFound)], a)

/-- `is_terminal`. -/
def terminal : Status → Bool
  | .active | .certified => false
  | _ => true

def Attempt.isActive (a : Attempt) (id : Nat) : Bool := a.id == id && a.status == .active

def binding (b : Body) : Bool := b == .policy || b == .confirmation

/-- `randomness_redraws_used`. -/
def Attempt.redraws (a : Attempt) : Nat :=
  a.redrawsBefore + (a.generations.length - (if a.sequence = 0 ∧ 0 < a.generations.length then 1 else 0))

def Attempt.redrawOk (a : Attempt) : Bool :=
  (a.sequence == 0 && a.generations.isEmpty) || decide (a.redraws < a.policy.maxRedraws)

/-- `next_slot`: first native pulse height after the delay and above the previous generation. -/
def Attempt.nextSlot (a : Attempt) (h : Nat) : Nat :=
  let earliest := max (h + a.policy.delay) ((a.generations.head?.map (·.slot + 1)).getD 0)
  earliest + (a.policy.cadence - 1 - earliest % a.policy.cadence)

/-- `active_election`: the newest generation that elects the body. -/
def Attempt.active (a : Attempt) (b : Body) : Option (Generation × Election) :=
  a.generations.findSome? fun g => (g.elections.find? (·.body == b)).map (g, ·)

/-- `no_roster`. -/
def noRoster (g : Generation) (e : Election) : Bool :=
  match g.status with
  | .evidence _ => true
  | .drawn _ false => true
  | _ => e.closed == some true

/-- `no_roster_bodies`, with the failed sequence. -/
def Attempt.failed (a : Attempt) : List (Body × Nat) :=
  a.policy.required.filterMap fun b => (a.active b).bind fun x =>
    if noRoster x.1 x.2 then some (b, x.2.sequence) else none

/-- `pending_exhaustion`. -/
def Attempt.exhausted (a : Attempt) : Bool :=
  a.status == .active && a.generations.head?.any fun g =>
    (match g.status with | .evidence _ => true | _ => false) &&
    g.elections.any (fun e => decide (a.policy.maxRetries ≤ e.sequence) ||
      decide (a.policy.maxRedraws ≤ a.redraws))

/-- `register_generation`; `electionId` is the pure derivation. -/
def registerGeneration (electionId : Nat → Body → Nat → Nat) (a : Attempt) (bodies : List (Body × Nat))
    (h now : Nat) (snapshot : Bool) (cs : List AccountId) : Step :=
  let evidence := bodies.any (fun b => binding b.1) && decide (cs.length < Parliament.floor)
  let locks := !a.riskLocked && bodies.any (·.1 == .policy)
  let g : Generation := ⟨h, a.nextSlot h, cs, bodies.map (fun b =>
    ⟨b.1, b.2, electionId a.id b.1 b.2, [], [], [], [], none⟩),
    if evidence then .evidence now else .awaiting⟩
  ([(h != 0, .malformed), (snapshot, .policy), (!cs.isEmpty || evidence, .policy), (a.redrawOk, .policy),
    (decide (1 ≤ a.policy.cadence ∧ a.nextSlot h + 1 ≤ u64Max), .arithmetic),
    (bodies.all (fun b => decide (b.2 ≤ a.policy.maxRetries) && a.policy.required.contains b.1 &&
      (evidence || decide (1 ≤ a.policy.target b.1 ∧ h < a.nextSlot h))), .policy),
    (!locks || a.policy.ballots a.risk, .policy)],
   { a with riskLocked := a.riskLocked || bodies.any (·.1 == .policy), generations := g :: a.generations })

end Iroha.Isi.Governance.Anonymous
