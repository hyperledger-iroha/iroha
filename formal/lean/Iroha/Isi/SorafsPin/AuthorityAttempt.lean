import Iroha.Isi.SorafsPin.Authority

/-!
# SoraFS authority Parliament attempts

`CreateSorafsAuthorityParliamentAttemptV1`. One attempt is its status and randomness accounting; the
rest of a fresh attempt (no elections, bodies, ballots or member references) has no guard. Pulse
cadence, retry order, the proposal-wide and the family-wide randomness budgets are concrete.
-/

namespace Iroha.Isi.SorafsPin.Authority

inductive AStatus where
  | active | certified | rejected | enacted | superseded | executionFailed
  deriving DecidableEq

/-- `GovernanceProposalStatus::from_attempt_status`. -/
def AStatus.proposal : AStatus → PStatus
  | .active | .certified => .proposed
  | .rejected => .rejected
  | .enacted => .enacted
  | .superseded => .superseded
  | .executionFailed => .executionFailed

/-- The predecessor permits a retry. -/
def AStatus.retryable : AStatus → Bool
  | .rejected | .superseded | .executionFailed => true
  | _ => false

structure Attempt where
  status : AStatus
  /-- `randomness_redraws_before_attempt`. -/
  before : Nat
  /-- `randomness_redraws_used_v1`. -/
  used : Nat
  /-- `ParliamentAttemptStateV1::validate` and the content binding. -/
  sound : Bool
  deriving DecidableEq

structure AState extends State where
  attempts : Nat → Nat → Option Attempt
  pulseDelay : Nat
  /-- The committed schedule of this block is NPoS and ends on an epoch boundary. -/
  scheduleOk : Bool
  /-- Effect, head and content identities are nonzero and the attempt counters are consistent. -/
  countersOk : Bool

def maxRetries : Nat := 16
def maxRedraws : Nat := 16
def familyUnits : Nat := 17

/-- The attempt with one inserted. -/
def withAttempt (f : Nat → Nat → Option Attempt) (c n : Nat) (x : Attempt) : Nat → Nat → Option Attempt :=
  fun c' n' => if c' = c ∧ n' = n then some x else f c' n'

/-- The newest attempt of one content among the canonical sequences. -/
def latest (f : Nat → Nat → Option Attempt) (c : Nat) : Option Attempt :=
  ((List.range (maxRetries + 1)).reverse).findSome? (f c)

/-- Randomness units one family and role consumed. -/
def units (f : Nat → Nat → Option Attempt) (ps : Table Nat Record) (p : Proposal) : Nat :=
  ((ps.filter (fun e => e.2.proposal.family == p.family && decide (e.2.proposal.change = p.change))).map
    (fun e => ((latest f e.2.proposal.id).map (fun a => a.used + 1)).getD 0)).sum

/-- Redraw lineage of the first `n` attempts: the prefix the next one must carry. -/
def lineage (f : Nat → Option Attempt) : Nat → Option Nat
  | 0 => some 0
  | n + 1 =>
    match lineage f n, f n with
    | some p, some a => if a.sound = true ∧ a.before = p ∧ (n = 0 ∨ a.before < maxRedraws) then some a.used else none
    | _, _ => none

/-- No later canonical sequence is stored. -/
def noLater (f : Nat → Option Attempt) (seq : Nat) : Bool :=
  (List.range (maxRetries + 1)).all (fun k => decide (k ≤ seq) || (f k).isNone)

/-- `proposal_deadline`. -/
def deadline (p : Proposal) : Option Nat :=
  (window p.grid p.term).map (fun w => if p.change = .revoke then w.end_ else w.cutoff)

/-- `ParliamentProposalHost::validate_record` for a hosted record. -/
def recordOk (s : State) (r : Record) (expected : PStatus) : Bool :=
  r.closure.isNone && (deadline r.proposal).any (fun d => decide (s.height < d)) &&
  decide (r.status = expected) && r.proposal.canonical && r.proposal.network == s.network &&
  decide (r.created ≠ 0) && !s.standalone r.proposal.id

/-- Predecessor attempt: its status and used redraws, or the first attempt. -/
def previous (s : AState) (c seq : Nat) : Option (PStatus × Nat) :=
  match seq with
  | 0 => some (.proposed, 0)
  | n + 1 =>
    match s.attempts c n with
    | some a => if a.status.retryable = true ∧ a.used < maxRedraws then some (a.status.proposal, a.used) else none
    | none => none

/-- The new attempt and the reopened record. -/
def attempt (s : AState) (r : Record) (seq : Nat) : Option Attempt :=
  match previous s r.proposal.id seq with
  | none => none
  | some (expected, before) =>
    let x : Attempt := ⟨.active, before, before, true⟩
    if recordOk s.toState r expected = true ∧ s.attempts r.proposal.id seq = none ∧
        s.epochLength.any (fun n => decide (3 ≤ n)) = true ∧ s.scheduleOk = true ∧
        s.pulseDelay ≠ 0 ∧ s.countersOk = true ∧
        noLater (s.attempts r.proposal.id) seq = true ∧
        lineage (s.attempts r.proposal.id) seq = some before ∧
        units (withAttempt s.attempts r.proposal.id seq x) s.proposals r.proposal ≤ familyUnits then
      some x
    else none

def created (s : AState) (r : Record) (seq : Nat) (x : Attempt) : AState :=
  { s with
    proposals := s.proposals.put r.proposal.id { r with status := .proposed }
    attempts := withAttempt s.attempts r.proposal.id seq x }

def manage : Perm := ⟨"CanManageParliament", []⟩

/-- `CreateSorafsAuthorityParliamentAttemptV1`. -/
def Create.exec (a : AccountId) (p : Proposal) (seq : Nat) : Prog AState Unit := do
  requirePerm a manage
  let w ← view
  require w.fam.active .policy
  require (!w.fam.baseline p.id) .policy
  let r ← expect (w.fam.proposals.get p.id) .notFound
  require (r.closure.isNone) .policy
  require (decide (r.proposal = p)) .policy
  require (decide (seq ≤ maxRetries)) .policy
  let x ← expect (attempt w.fam r seq) .policy
  setFam (created w.fam r seq x)

structure Create.Guards (a : AccountId) (p : Proposal) (seq : Nat) (w : World AState) (r : Record)
    (x : Attempt) : Prop where
  permitted : w.authz.holds a manage = true
  active : w.fam.active = true
  hosted : w.fam.baseline p.id = false
  stored : w.fam.proposals.get p.id = some r
  opened : r.closure = none
  content : r.proposal = p
  retries : seq ≤ maxRetries
  attempt : attempt w.fam r seq = some x

end Iroha.Isi.SorafsPin.Authority
