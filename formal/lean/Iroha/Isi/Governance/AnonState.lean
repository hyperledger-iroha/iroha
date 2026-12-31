import Iroha.Isi.Governance.ParliamentState

/-!
# The anonymous Parliament family: state and reducer steps

`AnonymousParliamentAttemptStateV1` as far as transactions read and write it
(`governance/parliament_anonymous/{deliberation,election,capacity,credentials}.rs`). The positioned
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
  alternateCap : Body → Nat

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
  /-- Canonical Norito frame length of the retained proposal, including provenance. -/
  proposalBytes : Nat

abbrev Step := List (Bool × Err) × Attempt

def Step.missing (a : Attempt) : Step := ([(false, .notFound)], a)

/-- `is_terminal`. -/
def terminal : Status → Bool
  | .active | .certified => false
  | _ => true

def Attempt.isActive (a : Attempt) (id : Nat) : Bool := a.id == id && a.status == .active

def binding (b : Body) : Bool := b == .policy || b == .confirmation

/-! ## V1 attempt transcript reservation

The input is the validated, frozen role table. Its ten roles with at most 1,000 seats
and 1,000 alternates each keep all products within u32. We compare the sums before
charging, equivalent to checked subtraction from the 16 MiB cap. Frame lengths are
observations of the canonical encoder. A local codec refusal produces no transition. -/
namespace Capacity

def maxBytes : Nat := 16 * 1024 * 1024
def maxCandidates : Nat := 65536
def generationBytes : Nat := 16 * 1024
def fullSnapshot : Nat := generationBytes + 64 * maxCandidates

structure Budget where
  spent : Nat
  required : Nat
  deriving DecidableEq

def Budget.room (b : Budget) : Bool := decide (b.spent + b.required ≤ maxBytes)

def invitations (p : Policy) (b : Body) : Nat := p.target b + p.alternateCap b

/-- Before Confirmation an entire extra draw is reserved, even if no current
ordinary election will require it. -/
def drawBytes (p : Policy) (confirmation : Bool) : Nat :=
  fullSnapshot + ((p.required.filter (fun b => (b == .confirmation) == confirmation)).map
    (fun b => 192 * invitations p b)).sum

def initial (p : Policy) (proposalBytes : Nat) : Option Budget :=
  let roles := (p.required.map fun b =>
    16 * 1024 + p.target b * (if binding b then 128 else 448)).sum
  let start : Budget := ⟨proposalBytes + 128 * 1024 + roles,
    drawBytes p false + drawBytes p true⟩
  if start.room then some start else none

def charge (p : Policy) (g : Generation) : Nat :=
  generationBytes + 64 * g.candidates.length + (g.elections.map fun e =>
    192 * min g.candidates.length (invitations p e.body)).sum

def requiredFor (p : Policy) (previous : Budget) (g : Generation) : Nat :=
  if g.elections.head?.any (·.body == .confirmation)
  then drawBytes p true else previous.required

/-- Process oldest first despite the model's newest-first list. A small draw
cannot be admitted just because its own charge would fit the remaining bytes. -/
def reserve (p : Policy) (proposalBytes : Nat) : List Generation → Option Budget
  | [] => initial p proposalBytes
  | g :: gs => do
    let previous ← reserve p proposalBytes gs
    let required := requiredFor p previous g
    let spent := previous.spent + charge p g
    if previous.spent + required ≤ maxBytes ∧ g.candidates.length ≤ maxCandidates ∧
        (∀ e ∈ g.elections, e.body ∈ p.required) ∧ spent ≤ maxBytes
    then some ⟨spent, required⟩ else none

/-- Every accepted prefix has both the full reservation before the newest
draw and the actual charge afterwards. No failed generation is released. -/
theorem reserved_prefix {p bytes g gs current} (h : reserve p bytes (g :: gs) = some current) :
    ∃ previous, reserve p bytes gs = some previous ∧
      previous.spent + requiredFor p previous g ≤ maxBytes ∧ g.candidates.length ≤ maxCandidates ∧
      current.spent = previous.spent + charge p g ∧ current.spent ≤ maxBytes ∧
      current.required = requiredFor p previous g := by
  cases old : reserve p bytes gs with
  | none => simp [reserve, old] at h
  | some previous =>
    simp only [reserve, old, bind, Option.bind] at h
    split at h
    · rename_i fits
      cases h
      exact ⟨previous, rfl, fits.1, fits.2.1, rfl, fits.2.2.2, rfl⟩
    · contradiction

end Capacity

def Attempt.reservation (a : Attempt) := Capacity.reserve a.policy a.proposalBytes a.generations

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

/-- `exhaustion_sequence` on the prospective transcript, including the latest draw.
A zero threshold exhausts every failed body. An invalid prefix aborts registration. -/
def Attempt.exhaustionSequence (a : Attempt) : Option Nat := do
  let budget ← a.reservation
  if a.redraws ≤ u32Max then
    some (if !budget.room || decide (a.policy.maxRedraws ≤ a.redraws) then 0
          else a.policy.maxRetries)
  else none

/-- `pending_exhaustion`. Only an active attempt's latest capacity evidence
requests a block-start rejection. The registration itself leaves it active. -/
def Attempt.exhausted (a : Attempt) : Bool :=
  a.status == .active && a.generations.head?.any fun g =>
    (match g.status with | .evidence _ => true | _ => false) &&
    a.exhaustionSequence.any (fun limit => g.elections.any (fun e => decide (limit ≤ e.sequence)))

/-- Both live registration and restart classify the entire generation.
A public-only draw never produces evidence for an undersized jury. -/
def capacityEvidence (least : Nat) (es : List Election) (cs : List AccountId) : Bool :=
  es.any (fun e => binding e.body) && decide (cs.length < least)

def restoredCapacity (least : Nat) (g : Generation) : Bool :=
  let evidence := capacityEvidence least g.elections g.candidates
  match g.status with
  | .evidence _ => evidence
  | _ => !evidence && !g.candidates.isEmpty

/-- `register_generation`. The handler derives the minimum from the stage
of the stored proposal. The transaction supplies neither it nor the pool. -/
def registerGeneration (least : Nat) (electionId : Nat → Body → Nat → Nat)
    (a : Attempt) (bodies : List (Body × Nat))
    (h now : Nat) (snapshot : Bool) (cs : List AccountId) : Step :=
  let elections : List Election := bodies.map (fun b =>
    ⟨b.1, b.2, electionId a.id b.1 b.2, [], [], [], [], none⟩)
  let evidence := capacityEvidence least elections cs
  let locks := !a.riskLocked && bodies.any (·.1 == .policy)
  let g : Generation := ⟨h, a.nextSlot h, cs, elections,
    if evidence then .evidence now else .awaiting⟩
  let next := { a with
    riskLocked := a.riskLocked || bodies.any (·.1 == .policy)
    generations := g :: a.generations }
  ([(h != 0, .malformed), (snapshot, .policy), (!cs.isEmpty || evidence, .policy), (a.redrawOk, .policy),
    (decide (1 ≤ a.policy.cadence ∧ a.nextSlot h + 1 ≤ u64Max), .arithmetic),
    (bodies.all (fun b => decide (b.2 ≤ a.policy.maxRetries) && a.policy.required.contains b.1 &&
      (evidence || decide (1 ≤ a.policy.target b.1 ∧ h < a.nextSlot h))), .policy),
    (!locks || a.policy.ballots a.risk, .policy), (next.exhaustionSequence.isSome, .policy)], next)

theorem registered_capacity_replays {least f a bs h n s cs}
    (ok : ∀ check ∈ (registerGeneration least f a bs h n s cs).1, check.1 = true) :
    ∃ g, (registerGeneration least f a bs h n s cs).2.generations = g :: a.generations ∧
      restoredCapacity least g := by
  let elections : List Election := bs.map (fun b =>
    ⟨b.1, b.2, f a.id b.1 b.2, [], [], [], [], none⟩)
  have enough := ok (!cs.isEmpty || capacityEvidence least elections cs, .policy)
    (by simp [registerGeneration, elections])
  refine ⟨_, rfl, ?_⟩
  cases short : capacityEvidence least elections cs
  · simp [short] at enough
    unfold elections at short
    simp [restoredCapacity, short, enough]
  · unfold elections at short
    simp [restoredCapacity, short]

end Iroha.Isi.Governance.Anonymous
