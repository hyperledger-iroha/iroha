import Iroha.Isi.Governance.Common

/-!
# Parliament attempts (the plain family): state

`ParliamentAttemptStateV1` and its inner records. Identifiers are opaque numbers; hashes, roots and
canonical-identifier derivations are pure functions of `Env`. A reducer step is a pair of ordered
checks and a successor, so `submit` (see `ParliamentExec`) is exact by construction.
-/

namespace Iroha.Isi.Governance.Parliament

inductive Body where
  | rules | agenda | interest | review | coordination | mpc | fma | oversight | policy | confirmation
  deriving DecidableEq

/-- `stage_for_body`; `GovernanceStageV1` in declaration order, `Qualification = 0`. -/
def Body.stage : Body → Nat
  | .rules => 1 | .agenda => 2 | .interest => 3 | .review => 4 | .coordination => 5 | .mpc => 6
  | .fma => 7 | .oversight => 8 | .policy => 9 | .confirmation => 10

def certification : Nat := 11
def enactment : Nat := 12

/-- `GovernanceAttemptStatusV1`. -/
inductive Status where | active | certified | rejected | enacted | superseded | failed
  deriving DecidableEq

/-- `BodyElectionAttemptStatusV1`. -/
inductive EStatus where | awaiting | drawing | accepting | sealed | noRoster | superseded
  deriving DecidableEq

/-- `BodyInstanceStatusV1`; `Deliberating` carries the phase (Orientation = 0 .. Reflection = 5,
Vote = 6). -/
inductive BStatus where
  | sealed | deliberating (phase : Nat) | balloting | approved | rejected | noQuorum | noResult
  deriving DecidableEq

/-- `BallotAttemptStatusV1`. -/
inductive VStatus where
  | registration | survivorFreeze | commitment | awaitingRelease | opening | finalized | noResult
  | superseded
  deriving DecidableEq

structure Seat where
  assignment : Nat
  member : AccountId
  deriving DecidableEq

/-- One sortition request with its pure checks already evaluated. -/
structure Request where
  id : Nat
  election : Nat
  body : Body
  sequence : Nat
  attempt : Nat
  candidates : Nat
  target : Nat
  height : Nat
  pulseHeight : Nat
  beacon : Nat
  /-- Identifiers non-zero and canonical, candidate root of the submitted snapshot. -/
  canonical : Bool
  deriving DecidableEq

structure Election where
  req : Request
  snapshot : List AccountId
  status : EStatus
  pulse : Option Nat
  primary : List Seat
  alternates : List Seat
  opened : Option Nat
  closes : Option Nat
  accepted : List Nat
  declined : List Nat
  failedAt : Option Nat
  deriving DecidableEq

/-- `ParliamentSortitionCapacityFailureV1`. -/
structure Capacity where
  req : Request
  snapshot : List AccountId
  status : EStatus
  failedAt : Nat
  deriving DecidableEq

structure BodyState where
  id : Nat
  election : Nat
  body : Body
  target : Nat
  seats : Nat
  status : BStatus
  members : List Seat
  excluded : List Nat
  endorsements : Table Nat Nat
  opened : Option Nat
  deadline : Option Nat
  result : Option (Nat × Nat)
  deriving DecidableEq

/-- `ParliamentTimedOvn`. -/
structure Timed where
  registration : Nat
  freeze : Nat
  commitment : Nat
  delay : Nat
  opening : Nat
  retries : Nat
  maxCorpus : Nat
  deriving DecidableEq

structure Tally where
  seats : Nat
  accepted : Nat
  aye : Nat
  nay : Nat
  abstain : Nat
  deriving DecidableEq

inductive Outcome where | approved | rejected | noQuorum | noResult
  deriving DecidableEq

structure Ballot where
  id : Nat
  body : Nat
  sequence : Nat
  seats : Nat
  status : VStatus
  policy : Timed
  tle : Nat
  tleKey : Nat
  releaseBeacon : Nat
  registeredAt : Nat
  closeAt : Nat
  freezeAt : Nat
  commitAt : Nat
  releaseAt : Nat
  openBy : Nat
  registered : Option Nat
  closedAt : Option Nat
  survivors : Option Nat
  frozenAt : Option Nat
  accepted : Option Nat
  committedAt : Option Nat
  /-- Registration, dropout, survivor, corpus and opening commitments, in one opaque tag each. -/
  regRoot : Option Nat
  survivorRoot : Option Nat
  corpusRoot : Option Nat
  releasePulse : Option Nat
  openedAt : Option Nat
  tally : Option (Tally × Outcome)
  failedAt : Option Nat
  deriving DecidableEq

structure Certificate where
  certifiedAt : Nat
  enactAt : Nat
  risk : Nat
  bindings : List Body
  deriving DecidableEq

structure Attempt where
  id : Nat
  content : Nat
  sequence : Nat
  /-- `RiskTierV1::rank`. -/
  risk : Nat
  riskLocked : Bool
  stage : Nat
  status : Status
  /-- Required bodies and whether each decides by hidden binding ballot. -/
  required : List (Body × Bool)
  redrawsBefore : Nat
  pulseDelay : Nat
  epochLength : Nat
  elections : Table Nat Election
  activeElection : Body → Option Nat
  capacities : Table Nat Capacity
  activeCapacity : Body → Option Nat
  bodies : Table Nat BodyState
  activeBody : Body → Option Nat
  ballots : Table Nat Ballot
  activeBallot : Nat → Option Nat
  /-- `body_bindings`: result height and whether the binding is a ballot. -/
  bindings : Table Body (Nat × Bool)
  usedPulses : List Nat
  usedSlots : List (Nat × Nat)
  usedTle : List Nat
  certificate : Option Certificate

/-- `MIN_PARLIAMENT_HIDDEN_BALLOT_ANONYMITY_V1` and the other V1 caps. -/
def floor : Nat := 3
def maxRetries : Nat := 16
def maxRedraws : Nat := 16
def maxTarget : Nat := 1000

/-- `parliament_quorum_seats_v1`. -/
def quorum (seats : Nat) : Nat := seats / 3 * 2 + seats % 3

/-- The quorum is exactly two thirds of the immutable seats, rounded up. -/
theorem quorum_exact (n : Nat) : 2 * n ≤ 3 * quorum n ∧ 3 * quorum n < 2 * n + 3 ∧ quorum n ≤ n := by
  unfold quorum; omega

/-- Two quorums of the same roster share a seat, so no two results can both reach quorum with
one endorsement per seat. -/
theorem quorum_intersect {n a b : Nat} (hn : 0 < n) (ha : quorum n ≤ a) (hb : quorum n ≤ b) :
    n < a + b := by unfold quorum at *; omega

/-- `ParliamentAggregateTallyV1::validate`. -/
def Tally.valid (t : Tally) : Bool :=
  decide (t.aye + t.nay + t.abstain = t.accepted ∧ t.accepted ≤ t.seats ∧ floor ≤ t.accepted)

/-- `ParliamentAggregateTallyV1::decision` on a valid tally. -/
def Tally.decision (t : Tally) : Outcome :=
  if t.seats = 0 ∨ t.accepted < quorum t.seats then .noQuorum
  else if t.nay < t.aye then .approved else .rejected

/-- `requires_confirmation`: a strictly sub-five-percent decisive margin. -/
def Tally.narrow (t : Tally) : Bool :=
  t.decision == .approved && decide ((t.aye - t.nay) * 100 < (t.aye + t.nay) * 5)

/-- An approval always has quorum and a strict majority of decisive votes. -/
theorem Tally.approved {t : Tally} (hv : t.valid = true) (h : t.decision = .approved) :
    quorum t.seats ≤ t.accepted ∧ t.nay < t.aye ∧ t.accepted ≤ t.seats := by
  simp only [Tally.valid, decide_eq_true_eq] at hv
  unfold Tally.decision at h
  split at h
  · cases h
  · split at h
    · exact ⟨by omega, by assumption, hv.2.1⟩
    · cases h

/-- A reducer step: ordered checks and the successor when they all hold. -/
abbrev Step := List (Bool × Err) × Attempt

/-- The step of a missing entity. -/
def Step.missing (a : Attempt) : Step := ([(false, .notFound)], a)

/-- The step's checks hold. -/
def Step.ok (s : Step) : Prop := ∀ g ∈ s.1, g.1 = true

/-- `ensure_active`. -/
def Attempt.isActive (a : Attempt) (id : Nat) : Bool := a.id == id && a.status == .active

def Attempt.hidden (a : Attempt) (b : Body) : Option Bool := (a.required.find? (·.1 == b)).map (·.2)

/-- `ensure_current_body`. -/
def Attempt.current (a : Attempt) (b : Body) : Bool := (a.hidden b).isSome && a.stage == b.stage

/-- `ensure_draw_eligible_body`. -/
def Attempt.drawable (a : Attempt) (b : Body) : Bool :=
  (a.hidden b).isSome && (a.stage == 0 || decide (a.stage ≤ b.stage)) && (a.bindings.get b).isNone

/-- `advance_after_body`: the stage of the next required body, or certification. -/
def nextStage : List (Body × Bool) → Body → Nat
  | [], _ => certification
  | (x, _) :: rest, b => if x = b then (rest.head?.map (·.1.stage)).getD certification
      else nextStage rest b

/-- Sortition generations: one pulse slot each, with the request height. -/
def Attempt.generations (a : Attempt) : List ((Nat × Nat) × Nat) :=
  a.elections.map (fun e => ((e.2.req.beacon, e.2.req.pulseHeight), e.2.req.height)) ++
  a.capacities.map (fun e => ((e.2.req.beacon, e.2.req.pulseHeight), e.2.req.height))

/-- `randomness_redraws_used_v1`. -/
def Attempt.redraws (a : Attempt) : Nat :=
  let g := (a.generations.map (·.1)).eraseDups.length
  a.redrawsBefore + (g - (if a.sequence = 0 ∧ 0 < g then 1 else 0)) +
    (a.ballots.filter (fun e => decide (0 < e.2.sequence))).length

end Iroha.Isi.Governance.Parliament
