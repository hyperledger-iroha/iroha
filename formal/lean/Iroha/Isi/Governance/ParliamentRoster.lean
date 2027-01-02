import Iroha.Isi.Governance.ParliamentSortition

/-! From a drawn pulse to a sealed roster (`reducer_sortition.rs`), then deliberation and public
findings (`reducer_deliberation.rs`). -/

namespace Iroha.Isi.Governance.Parliament

def seatsOf (env : Env) (e : Nat) (ms : List AccountId) : List Seat :=
  ms.map fun m => ⟨env.assignment e m, m⟩

/-- `consume_sortition_pulse_batch`: one verified pulse, every election waiting on its slot. -/
def consumePulse (env : Env) (a : Attempt) (id : Nat) (ids : List Nat) (beacon h pulse : Nat) : Step :=
  let waiting := a.elections.filter fun e =>
    e.2.status == .awaiting && e.2.req.beacon == beacon && e.2.req.pulseHeight == h
  let bodies := waiting.map (·.2.req.body)
  let snap := (waiting.head?.map (·.2.snapshot)).getD []
  let plan := fun b => env.draw pulse snap bodies b
  let fits := fun (e : Nat × Election) =>
    let p := (plan e.2.req.body).1; let q := (plan e.2.req.body).2
    !p.isEmpty && p.length == min e.2.req.target e.2.req.candidates &&
    decide ((p ++ q).Nodup)
  let drawn : Nat × Election → Nat × Election := fun e =>
    if e.2.status == .awaiting && e.2.req.beacon == beacon && e.2.req.pulseHeight == h then
      (e.1, { e.2 with status := .drawing, pulse := some pulse,
                       primary := seatsOf env e.1 (plan e.2.req.body).1,
                       alternates := seatsOf env e.1 (plan e.2.req.body).2 })
    else e
  ([(beacon == env.beacon && env.sortitionPulse beacon h pulse, .verification), (a.isActive id, .policy),
    (!ids.isEmpty && ascending ids, .malformed),
    (decide (ids.length = waiting.length) && waiting.all (fun e => ids.contains e.2.req.id), .malformed),
    (waiting.all (fun e => a.drawable e.2.req.body && e.2.req.target == env.committee e.2.req.body &&
      e.2.snapshot == snap), .policy),
    (!a.usedPulses.contains pulse && !a.usedSlots.contains (beacon, h), .alreadyExists),
    (decide bodies.Nodup, .malformed),
    (!a.usedPulses.isEmpty || (decide (bodies.length = a.initialBodies.length) &&
      a.initialBodies.all bodies.contains), .malformed),
    (waiting.all fits, .malformed)],
   { a with elections := a.elections.map drawn, usedPulses := pulse :: a.usedPulses,
            usedSlots := (beacon, h) :: a.usedSlots })

def withElection (a : Attempt) (e : Nat) (f : Election → Step) : Step :=
  match a.elections.get e with
  | some x => f x
  | none => Step.missing a

def putElection (a : Attempt) (e : Nat) (x : Election) : Attempt :=
  { a with elections := a.elections.set e x }

/-- `begin_invitation_acceptance`. -/
def beginInvitations (env : Env) (a : Attempt) (id e : Nat) : Step :=
  withElection a e fun x =>
  ([(a.isActive id, .policy), (decide (1 ≤ env.invitationBlocks ∧
      env.height + (env.invitationBlocks - 1) ≤ u64Max), .policy),
    (a.drawable x.req.body, .policy), (x.req.attempt == id, .policy),
    (x.status == .drawing && x.pulse.isSome && !x.primary.isEmpty &&
      decide (x.req.pulseHeight ≤ env.height), .policy)],
   putElection a e { x with status := .accepting, opened := some env.height,
                            closes := some (env.height + (env.invitationBlocks - 1)) })

/-- `record_invitation_response`: the signer answers for its own drawn seat, once. -/
def respond (env : Env) (a : Attempt) (id e : Nat) (b : Body) (who : AccountId) (accept : Bool) : Step :=
  withElection a e fun x =>
  let seat := (x.primary ++ x.alternates).find? (·.member == who)
  let i := (seat.map Seat.assignment).getD 0
  ([(x.req.body == b, .malformed), (a.isActive id, .policy), (a.drawable x.req.body, .policy),
    (x.req.attempt == id && x.status == .accepting, .policy),
    (x.opened.any (fun h => decide (h ≤ env.height)), .policy),
    (x.closes.any (fun h => decide (env.height ≤ h)), .policy), (seat.isSome, .unauthorized),
    (!x.accepted.contains i && !x.declined.contains i, .alreadyExists)],
   putElection a e (if accept then { x with accepted := i :: x.accepted }
     else { x with declined := i :: x.declined }))

/-- `accepted_roster`: accepted seats in draw order, at most the target. -/
def acceptedRoster (x : Election) : List Seat :=
  ((x.primary ++ x.alternates).filter (fun s => x.accepted.contains s.assignment)).take x.req.target

/-- `fail_body_election_no_roster`. -/
def failElection (env : Env) (a : Attempt) (id e : Nat) : Step :=
  withElection a e fun x =>
  let hidden := (a.hidden x.req.body).getD false
  let n := (acceptedRoster x).length
  let b := putElection a e { x with status := .noRoster, failedAt := some env.height }
  ([(a.isActive id, .policy), (a.drawable x.req.body, .policy), (x.status == .accepting, .policy),
    (x.closes.any (fun h => decide (h < env.height)), .policy),
    (n == 0 || (hidden && decide (n < floor)), .policy)],
   if x.req.sequence == maxRetries || a.redraws == maxRedraws then { b with status := .rejected } else b)

/-- `seal_body_roster`: the sealed seat count is the immutable quorum denominator. -/
def sealRoster (env : Env) (a : Attempt) (id e : Nat) : Step :=
  withElection a e fun x =>
  let hidden := (a.hidden x.req.body).getD false
  let seats := acceptedRoster x
  let bid := env.bodyId e seats
  ([(a.isActive id, .policy), (a.drawable x.req.body, .policy),
    (x.req.attempt == id && x.status == .accepting && x.pulse.isSome &&
      a.activeElection x.req.body == some e, .policy),
    (x.closes.any (fun h => decide (h < env.height)), .policy),
    (!seats.isEmpty && decide (seats.length ≤ x.req.target) &&
      (!hidden || decide (floor ≤ seats.length)), .policy),
    (seats.all (fun s => s.assignment == env.assignment e s.member), .malformed),
    ((a.bodies.get bid).isNone, .alreadyExists), (decide ((seats.map Seat.member).Nodup), .malformed),
    (x.req.body != .confirmation || a.policyJury.any (fun j =>
      seats.all (fun s => !(j.members.map Seat.member).contains s.member)), .policy)],
   { putElection a e { x with status := .sealed } with
     activeBody := put a.activeBody x.req.body (some bid)
     bodies := a.bodies.set bid ⟨bid, e, x.req.body, x.req.target, seats.length, .sealed, seats, [],
       [], none, none, none⟩ })

def withBody (a : Attempt) (i : Nat) (f : BodyState → Step) : Step :=
  match a.bodies.get i with
  | some x => f x
  | none => Step.missing a

def putBody (a : Attempt) (i : Nat) (x : BodyState) : Attempt := { a with bodies := a.bodies.set i x }

/-- The pulse that drew the body lies strictly below the current height. -/
def afterPulse (env : Env) (a : Attempt) (x : BodyState) : Bool :=
  (a.elections.get x.election).any fun e => decide (e.req.pulseHeight < env.height)

/-- `advance_body_phase`: exactly one phase; only a hidden body may enter `Vote`. -/
def advancePhase (env : Env) (a : Attempt) (id i target : Nat) : Step :=
  withBody a i fun x =>
  let hidden := (a.hidden x.body).getD false
  let next : Option Nat := match x.status with
    | .sealed => some 0
    | .deliberating p => if p < 6 then some (p + 1) else none
    | _ => none
  let y := if target = 5 ∧ hidden = false then
      { x with opened := some env.height, deadline := some (env.height + env.findingBlocks) } else x
  ([(a.isActive id, .policy), (a.current x.body, .policy), (a.activeBody x.body == some i, .policy),
    (afterPulse env a x, .policy), (next == some target, .policy), (target != 6 || hidden, .policy),
    (target != 5 || hidden || (decide (env.findingBlocks ≠ 0 ∧
      env.height + env.findingBlocks ≤ u64Max) && x.opened.isNone && x.deadline.isNone), .policy)],
   putBody a i { y with status := .deliberating target })

/-- Strongest endorsed root plus everybody who may still endorse stays below quorum. -/
def unreachable (x : BodyState) : Bool :=
  let votes := x.endorsements.map (·.2)
  let best := (votes.map (fun r => (votes.filter (· == r)).length)).foldl max 0
  decide (best + (x.members.length - x.excluded.length - x.endorsements.length) < quorum x.seats)

/-- `record_attempt_absence`: only the seat's own member, before any endorsement or ballot. -/
def absence (env : Env) (a : Attempt) (id i assignment : Nat) (who : AccountId) : Step :=
  withBody a i fun x =>
  let hidden := (a.hidden x.body).getD false
  let y := { x with excluded := assignment :: x.excluded }
  let dead := hidden == false && unreachable y
  ([(a.isActive id, .policy), (a.current x.body, .policy), (afterPulse env a x, .policy),
    (hidden || x.deadline.all (fun d => decide (env.height ≤ d)), .policy),
    (x.members.any (fun s => s.assignment == assignment && s.member == who), .unauthorized),
    ((match x.status with | .sealed => true | .deliberating _ => true | _ => false) &&
      x.endorsements.isEmpty, .policy), (!x.excluded.contains assignment, .alreadyExists)],
   if dead then { putBody a i { y with status := .noResult } with status := .rejected }
   else putBody a i y)

/-- `endorse_public_finding`: one endorsement per seat; quorum of one root finalizes the body. -/
def endorse (env : Env) (a : Attempt) (id i root : Nat) (who : AccountId) : Step :=
  withBody a i fun x =>
  let seat := x.members.find? (·.member == who)
  let k := (seat.map Seat.assignment).getD 0
  let y := { x with endorsements := x.endorsements.set k root }
  let n := (y.endorsements.filter (fun e => e.2 == root)).length
  let done := putBody a i { y with status := .approved, result := some (root, env.height) }
  ([(a.isActive id, .policy), (root != 0, .malformed), (a.hidden x.body == some false, .policy),
    (a.current x.body, .policy), (x.status == .deliberating 5, .policy), (afterPulse env a x, .policy),
    (x.opened.any (fun h => decide (h ≤ env.height)) &&
      x.deadline.any (fun h => decide (env.height ≤ h)), .policy),
    (seat.isSome, .unauthorized),
    (!x.excluded.contains k && (x.endorsements.get k).isNone, .alreadyExists),
    (decide (n < quorum x.seats) || (env.findingRoot root (y.endorsements.map (·.1)) != 0 &&
      (a.bindings.get x.body).isNone), .policy)],
   if n < quorum x.seats then
     (if unreachable y then { putBody a i { y with status := .noResult } with status := .rejected }
      else putBody a i y)
   else { done with bindings := a.bindings.set x.body (env.height, false)
                    stage := nextStage a.required x.body })

/-- `fail_public_finding_no_result`, after the inclusive deadline. -/
def failFinding (env : Env) (a : Attempt) (id i : Nat) : Step :=
  withBody a i fun x =>
  ([(a.isActive id, .policy), (a.current x.body, .policy), (a.hidden x.body == some false, .policy),
    (x.status == .deliberating 5 && x.result.isNone, .policy),
    (x.deadline.any (fun d => decide (d < env.height)), .policy)],
   { putBody a i { x with status := .noResult } with status := .rejected })

end Iroha.Isi.Governance.Parliament
