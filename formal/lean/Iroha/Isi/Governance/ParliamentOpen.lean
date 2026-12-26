import Iroha.Isi.Governance.ParliamentVote

/-! Opening a hidden ballot, its objective failures, the result, and the certificate. -/

namespace Iroha.Isi.Governance.Parliament

/-- `BeginBallotOpeningBatch`: every ballot awaiting this release slot, in identifier order. -/
def beginOpening (v : VEnv) (a : Attempt) (id : Nat) (ids : List Nat) (beacon release pulse : Nat) : VStep :=
  let h := v.env.height
  let due := a.ballots.filter fun e => e.2.status == .awaitingRelease && e.2.releaseBeacon == beacon &&
    e.2.releaseAt == release
  let opened : Nat × Ballot → Nat × Ballot := fun e =>
    if e.2.status == .awaitingRelease && e.2.releaseBeacon == beacon && e.2.releaseAt == release then
      (e.1, { e.2 with status := .opening, releasePulse := some pulse, openedAt := some h }) else e
  ([(beacon == v.env.beacon && v.env.pulse beacon release pulse, .verification), (a.isActive id, .policy),
    (!ids.isEmpty && ascending ids && pulse != 0, .malformed), (decide (release ≤ h), .policy),
    (decide (ids.length = due.length) && due.all (fun e => ids.contains e.1), .malformed),
    (due.all (fun e => (a.bodies.get e.2.body).isSome && e.2.accepted.any (fun n => decide (floor ≤ n)) &&
      decide (h ≤ e.2.openBy) &&
      e.2.committedAt.any (fun c => decide (e.2.freezeAt < c ∧ c ≤ e.2.commitAt))), .policy),
    (!a.usedPulses.contains pulse && !a.usedSlots.contains (beacon, release), .alreadyExists)],
   { a with ballots := a.ballots.map opened, usedPulses := pulse :: a.usedPulses,
            usedSlots := (beacon, release) :: a.usedSlots }, none)

/-- `classify_ballot_failure`: a ballot fails only after the deadline of its own phase. -/
def expired (b : Ballot) (pulseAvailable : Bool) (h : Nat) : Bool :=
  let done := b.committedAt.any (fun c => decide (b.freezeAt < c ∧ c ≤ b.commitAt))
  match b.status with
  | .registration => decide (b.closeAt < h)
  | .survivorFreeze => b.closedAt == some b.closeAt && decide (b.freezeAt < h)
  | .commitment => b.frozenAt == some b.freezeAt && decide (b.commitAt < h)
  | .awaitingRelease => done && (decide (b.openBy < h) || (!pulseAvailable && decide (b.releaseAt < h)))
  | .opening => decide (b.openBy < h)
  | _ => false

/-- `FailBallotNoResult`: permissionless once the phase deadline passed. -/
def failBallot (v : VEnv) (a : Attempt) (id i : Nat) : VStep :=
  withBallot a i fun b x =>
  let last := b.sequence == b.policy.retries || a.redraws == maxRedraws
  let c := { putBallot a { b with status := .noResult, failedAt := some v.env.height } with
    bodies := a.bodies.set b.body { x with status := .noResult } }
  ([(a.isActive id, .policy),
    (expired b (v.env.pulseAt b.releaseBeacon b.releaseAt) v.env.height, .policy),
    (a.activeBallot b.body == some b.id, .policy)],
   if last then { c with status := .rejected } else c, none)

/-- Policy and Emergency rules on top of the public tally. -/
def outcomeOf (a : Attempt) (x : BodyState) (t : Tally) : Outcome :=
  if a.risk = 3 ∧ x.body = .policy ∧ t.decision = .approved ∧ t.aye < quorum t.seats then .rejected
  else t.decision

def outcomeStatus : Outcome → BStatus
  | .approved => .approved | .rejected => .rejected | .noQuorum => .noQuorum | .noResult => .noResult

/-- The freshly frozen electorate of a Confirmation Jury. -/
def confirmationCandidates (v : VEnv) (x : BodyState) : List AccountId :=
  (v.env.candidates.getD []).filter (fun c => !(x.members.map Seat.member).contains c)

/-- `construct_certificate`, atomic with the final body result. -/
def certify (v : VEnv) (a : Attempt) : Step :=
  let c : Certificate := ⟨v.env.height, v.env.height + v.env.minDelay, a.risk, a.required.map (·.1)⟩
  ([(decide (v.env.minDelay ≠ 0 ∧ v.env.height + v.env.minDelay ≤ u64Max), .arithmetic),
    (a.certificate.isNone && decide (a.bindings.length = a.required.length), .policy),
    (a.required.all (fun r => (a.bindings.get r.1).any (fun x => x.2 == r.2)), .policy),
    (a.bindings.all (fun e => decide (e.2.1 ≤ v.env.height)) &&
      a.bindings.any (fun e => e.2.1 == v.env.height), .policy), (v.env.canonicalCert c, .malformed)],
   { a with certificate := some c, stage := enactment, status := .certified })

/-- The attempt after the aggregate of ballot `b` in body `x` was accepted. -/
def decided (v : VEnv) (a : Attempt) (b : Ballot) (x : BodyState) (t : Tally) : Attempt :=
  let o := outcomeOf a x t
  let c := { putBallot a { b with status := .finalized, tally := some (t, o) } with
    bodies := a.bodies.set b.body { x with status := outcomeStatus o, result := some (b.id, v.env.height) }
    bindings := a.bindings.set x.body (v.env.height, true) }
  if o = .approved then
    let req := if x.body = .policy ∧ t.narrow then a.required ++ [(.confirmation, true)] else a.required
    { c with required := req, stage := nextStage req x.body }
  else { c with status := .rejected }

/-- `FinalizeOpenedBallot`. `request` is the canonical Confirmation request over the frozen
electorate; a missing capacity or redraw budget ends the attempt instead. -/
def finalize (v : VEnv) (request : Attempt → List AccountId → Request) (a : Attempt) (l : Lifecycle)
    (id i signature : Nat) : VStep :=
  withBallot a i fun b x =>
  let h := v.env.height
  let r := v.crypto.release i h signature
  let t : Tally := ⟨b.seats, l.records, (r.getD (0, 0, 0)).1, (r.getD (0, 0, 0)).2.1, (r.getD (0, 0, 0)).2.2⟩
  let cs := confirmationCandidates v x
  let narrow := x.body == .policy && outcomeOf a x t == .approved && t.narrow
  let blocked := narrow && (decide (cs.length < floor) || a.redraws == maxRedraws)
  let base := [(l.phase == .sealed, .policy), (v.env.tleKey l.tleKey, .verification),
    (r.isSome, .verification), (x.body != .policy || v.env.candidates.isSome, .policy),
    (a.isActive id, .policy),
    (b.status == .opening && b.releasePulse.isSome, .policy),
    (b.corpusRoot == some (v.crypto.corpusRoot l.records) && b.accepted == some l.records &&
      b.survivors == some l.records, .policy), (decide (floor ≤ l.records), .policy),
    (b.openedAt.any (fun o => decide (b.releaseAt ≤ o ∧ o ≤ b.openBy ∧ o ≤ h ∧ h ≤ b.openBy)), .policy),
    (t.valid, .malformed), (a.current x.body && x.status == .balloting &&
      a.activeBallot b.body == some b.id && (a.bindings.get x.body).isNone, .policy),
    (afterPulse v.env a x, .policy), (!narrow || (a.hidden .confirmation).isNone, .policy)]
  let life := some { l with phase := .released, tally := r }
  if blocked then
    (base, { putBallot a { b with status := .noResult, tally := some (t, outcomeOf a x t), failedAt := some h }
      with bodies := a.bodies.set b.body { x with status := .noResult }, status := .rejected }, life)
  else
    let d := decided v a b x t
    if d.status = .active ∧ d.stage = Body.stage .confirmation ∧ x.body = .policy then
      let s := registerAll false cs d [request d cs]
      (base ++ s.1, s.2, life)
    else if d.status = .active ∧ d.stage = certification then
      let s := certify v d
      (base ++ s.1, s.2, life)
    else (base, d, life)

end Iroha.Isi.Governance.Parliament
