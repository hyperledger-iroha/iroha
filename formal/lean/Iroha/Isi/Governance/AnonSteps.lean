import Iroha.Isi.Governance.AnonState

/-! The reducer steps of signed facts and intents. -/

namespace Iroha.Isi.Governance.Anonymous
open Parliament (Body Status Seat quorum)

def escalate (a : Attempt) (id target : Nat) : Step :=
  ([(a.isActive id, .policy), (!a.riskLocked, .policy), (target != a.risk, .policy),
    (decide (a.risk ≤ target ∧ target ≤ 3), .policy)], { a with risk := target })

def closeQualification (a : Attempt) (id now : Nat) : Step :=
  ([(a.isActive id, .policy), (a.stage == 0, .policy), (a.started.isSome, .policy),
    (a.early.isNone, .alreadyExists), (a.started.any (fun t => decide (t ≤ now)), .policy)],
   { a with early := some now })

def firstStage (a : Attempt) : Nat := (a.policy.required.head?.map Body.stage).getD 0

def initialSortition (least : Nat) (f : Nat → Body → Nat → Nat) (a : Attempt) (id h now : Nat) (snapshot : Bool)
    (cs : List AccountId) : Step :=
  let t := registerGeneration least f a ((a.policy.required.filter (· != .confirmation)).map (·, 0)) h now snapshot cs
  ([(a.isActive id, .policy), (a.stage == firstStage a, .policy), (a.generations.isEmpty, .alreadyExists)] ++ t.1,
   t.2)

/-- Policy Jury members of the attempt. -/
def Attempt.jury (a : Attempt) : List AccountId :=
  ((a.bodies.get .policy).map (fun b => b.seats.map Seat.member)).getD []

def Attempt.retryPool (a : Attempt) (cs : List AccountId) : List AccountId :=
  if a.failed.any (·.1 == .confirmation) then cs.filter (fun c => !a.jury.contains c) else cs

def retrySortition (least : Nat) (f : Nat → Body → Nat → Nat) (a : Attempt) (id h now : Nat)
    (snapshot : List AccountId → Bool)
    (cs : List AccountId) : Step :=
  let failed := a.failed
  let confirm := failed.any (·.1 == .confirmation)
  let pool := a.retryPool cs
  let t := registerGeneration least f a (failed.map (fun b => (b.1, b.2 + 1))) h now (snapshot pool) pool
  ([(a.isActive id, .policy), (!a.exhausted, .policy), (!failed.isEmpty, .policy),
    (failed.all (fun b => (a.active b.1).any (fun x => decide (x.1.requestHeight < h))), .policy),
    (!confirm || (failed.length == 1 && (a.bodies.get .policy).isSome), .policy)] ++ t.1, t.2)

/-- `invitation`: the open drawn election of the body and the signer's own ranked seat. -/
def invitation (a : Attempt) (id e : Nat) (b : Body) (who : AccountId) (now : Nat) :
    List (Bool × Err) × Nat :=
  let x := a.active b
  let seat := x.bind fun x => (x.2.primaries ++ x.2.alternates).find? (·.member == who)
  let i := (seat.map Seat.assignment).getD 0
  ([(a.isActive id, .policy), (x.any (fun x => x.2.id == e), .notFound),
    (x.any (fun x => (match x.1.status with | .drawn t true => decide (now < t + a.policy.invitationMs) | _ => false) &&
      x.2.closed.isNone), .policy), (seat.isSome, .unauthorized),
    (x.any (fun x => !x.2.accepted.contains i && !x.2.declined.contains i), .alreadyExists)], i)

/-- Update the active election of a body. -/
def setActive (b : Body) (f : Election → Election) : List Generation → List Generation
  | [] => []
  | g :: gs => if (g.elections.find? (·.body == b)).isSome then
      { g with elections := g.elections.map (fun e => if e.body == b then f e else e) } :: gs
    else g :: setActive b f gs

def answered (a : Attempt) (b : Body) (i : Nat) (accept : Bool) : Attempt :=
  { a with generations := setActive b (fun e => if accept then { e with accepted := i :: e.accepted }
      else { e with declined := i :: e.declined }) a.generations }

/-- `record_invitation_response`: a binding seat is accepted only with a credential. -/
def respond (a : Attempt) (id e : Nat) (b : Body) (who : AccountId) (accept : Bool) (now : Nat) : Step :=
  let v := invitation a id e b who now
  ((!(accept && binding b), .policy) :: v.1, answered a b v.2 accept)

/-- The body of an instance at the attempt's current stage. -/
def Attempt.current (a : Attempt) (inst : Nat) : Option (Body × BodyState) :=
  (a.bodies.find? (fun x => x.2.instance_ == inst)).bind fun x =>
    if a.stage = x.1.stage then some x else none

def withBody (a : Attempt) (inst : Nat) (f : Body → BodyState → Step) : Step :=
  match a.current inst with
  | some x => f x.1 x.2
  | none => Step.missing a

def putBody (a : Attempt) (b : Body) (x : BodyState) : Attempt := { a with bodies := a.bodies.set b x }

/-- `close_phase_early` of the named timed phase. -/
def closePhase (a : Attempt) (id inst phase now : Nat) : Step :=
  withBody a inst fun b x =>
  let p := x.phases.head?
  ([(a.isActive id, .policy), (decide (phase ≤ 4), .malformed), (p.any (·.phase == phase), .policy),
    (p.any (·.early.isNone), .alreadyExists), (p.any (fun p => decide (p.entered ≤ now)), .policy)],
   putBody a b { x with phases := (p.map (fun p => { p with early := some now })).toList ++ x.phases.drop 1 })

/-- `quorum_unreachable`. -/
def unreachable (f : Finding) (seats : Nat) : Bool :=
  let votes := f.endorsements.map (·.2)
  let best := (votes.map (fun r => (votes.filter (· == r)).length)).foldl max 0
  decide (best + (seats - f.excluded.length - f.endorsements.length) < quorum seats)

/-- The reflection deadline of a public body. -/
def closeMs (a : Attempt) (x : BodyState) : Option Nat :=
  (x.phases.find? (·.phase == 5)).map fun p => p.entered + a.policy.findingMs

def absence (a : Attempt) (id inst i : Nat) (who : AccountId) (now : Nat) : Step :=
  withBody a inst fun b x =>
  let f := x.finding.getD ⟨[], [], none⟩
  let g := { f with excluded := i :: f.excluded }
  let d := if unreachable g x.seats.length then some (none, now) else none
  ([(a.isActive id, .policy), (!binding b && x.finding.isSome && f.decision.isNone, .policy),
    (f.endorsements.isEmpty, .policy), ((closeMs a x).all (fun c => decide (now < c)), .policy),
    (x.seats.any (fun s => s.assignment == i && s.member == who), .unauthorized),
    (!f.excluded.contains i, .alreadyExists)],
   putBody a b { x with finding := some { g with decision := d } })

def endorse (a : Attempt) (id inst root : Nat) (who : AccountId) (now : Nat) : Step :=
  withBody a inst fun b x =>
  let f := x.finding.getD ⟨[], [], none⟩
  let seat := x.seats.find? (·.member == who)
  let i := (seat.map Seat.assignment).getD 0
  let g := { f with endorsements := f.endorsements.set i root }
  let n := (g.endorsements.filter (fun e => e.2 == root)).length
  let d := if n = quorum x.seats.length then some (some root, now)
    else if unreachable g x.seats.length then some (none, now) else none
  ([(a.isActive id, .policy), (root != 0, .malformed),
    (!binding b && x.finding.isSome && f.decision.isNone, .policy),
    ((closeMs a x).any (fun c => decide (now < c)), .policy), (seat.isSome, .unauthorized),
    (!f.excluded.contains i, .policy), ((f.endorsements.get i).isNone, .alreadyExists)],
   putBody a b { x with finding := some { g with decision := d } })

end Iroha.Isi.Governance.Anonymous
