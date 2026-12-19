import Iroha.Isi.Registry.LifecycleModerationAppeal
import Iroha.Isi.Asset.ControlsTypes

/-! Read-only moderation retention for one definition. Physical prefix ranges and exact-key
reads share a table per record type. An appeal or challenge is read again by its derived key.
The general case scan checks identity and open status; the nested challenge path revalidates
the case, its terminal outcome, the immutable bond, and its rounded refund/slash amounts. -/
namespace Iroha.Isi.Registry.LifecycleModeration
open Iroha.Isi.Asset (check)
open Metadata (Guards checks checks_ok checks_within)

inductive Choice where | uphold | overturn | modify | escalate deriving DecidableEq
inductive OutcomeKind where | decided (v : Choice) | contested | below | challenged deriving DecidableEq
inductive CaseStatus where | openBallot | challenged | finalized deriving DecidableEq

structure Outcome where
  caseId : String
  round : String
  finalized : Nat
  quorum : Nat
  count : Choice → UInt32
  votes : UInt32
  noShows : Nat
  kind : OutcomeKind

def Outcome.valid (o : Outcome) (cid round : String) : Bool :=
  let choices := [Choice.uphold,.overturn,.modify,.escalate]
  let high := (choices.map (fun k => (o.count k).toNat)).max?.getD 0
  let winners := choices.filter (fun k => (o.count k).toNat == high)
  o.caseId == cid && o.round == round && o.finalized != 0 && o.quorum != 0 &&
    (choices.map (fun k => (o.count k).toNat)).sum == o.votes.toNat &&
    match o.kind with
    | .decided v => o.quorum ≤ o.votes.toNat && high != 0 && winners == [v]
    | .contested => o.quorum ≤ o.votes.toNat && (high == 0 || winners.length != 1)
    | .below => o.votes.toNat < o.quorum
    | .challenged => o.votes == 0 && o.noShows == 0

structure CaseSpec where
  version : Nat
  contextVersion : Nat
  caseId : String
  round : String
  finance : String
  reference : String
  evidence : Nat
  rosterHash : Nat
  evidenceUri : Option String
  jurors : List Address
  quorum : Nat
  deadlines : Deadlines
  policyDigest : Nat

def CaseSpec.valid (s : CaseSpec) (h : Hashes) : Bool :=
  s.version == 1 && s.contextVersion == 1 && s.evidence != 0 && s.rosterHash != 0 &&
  [s.caseId,s.round,s.finance,s.reference].all identifier && uri s.evidenceUri &&
  bound s.jurors.length 1 128 && s.jurors.Nodup && bound s.quorum 1 s.jurors.length &&
  s.rosterHash == h.roster s.jurors s.quorum && s.deadlines.valid && s.policyDigest != 0

structure CaseRecord where
  spec : CaseSpec
  policy : Policy
  opened : Nat
  commitments : Nat
  reveals : Nat
  challengeCount : Nat
  ids : List String
  pending : Nat
  accepted : Nat
  expired : Nat
  status : CaseStatus

def CaseRecord.valid (c : CaseRecord) (h : Hashes) (cid round : String) : Bool :=
  let s := c.spec
  s.valid h && c.policy.valid && h.policy c.policy == some s.policyDigest &&
  s.jurors.length < 2^32 && c.ids.length < 2^32 && c.opened ≤ s.deadlines.reveal &&
  s.caseId == cid && s.round == round && c.opened != 0 && c.opened < s.deadlines.commit &&
  s.deadlines.reveal - c.opened ≤ c.policy.window && s.jurors.length ≤ c.policy.panel &&
  c.commitments ≤ s.jurors.length && c.reveals ≤ c.commitments && c.challengeCount ≤ c.policy.challenges &&
  c.challengeCount == c.ids.length && ordered c.ids && c.ids.all identifier &&
  c.pending + c.accepted + c.expired ≤ c.challengeCount &&
  match c.status with
  | .openBallot => c.accepted == 0 | .challenged => c.accepted != 0 | .finalized => true

def outcomeMatches (c : CaseRecord) (res : Option Outcome) : Bool :=
  match c.status, res with
  | .finalized, some o =>
    o.valid c.spec.caseId c.spec.round && o.quorum == c.spec.quorum && c.spec.deadlines.reveal < o.finalized &&
    o.votes.toNat ≤ c.spec.jurors.length && o.votes.toNat == c.reveals && c.pending == 0 &&
    ((o.kind == .challenged) == (c.accepted > 0)) &&
    (if o.kind == .challenged then o.noShows == 0 else o.noShows == c.spec.jurors.length - o.votes.toNat)
  | .openBallot, none | .challenged, none => true
  | _,_ => false

inductive Decision where | accepted | rejected | expired
structure Challenge where
  caseId : String
  round : String
  id : String
  evidence : Nat
  raised : Nat
  reason : String
  /-- Kind projection, true exactly for DuplicateCommit, PayloadMismatch or JurorEligibility. -/
  requiresJuror : Bool
  target : Option Address
  currency : AssetDefId
  amount : Nat
  escrow : AccountId
  slashAccount : AccountId
  decision : Option Decision
  resolver : Option Address
  resolvedAt : Option Nat
  refunded : Nat
  slashed : Nat
  settled : Option Nat

def Challenge.shape (c : Challenge) (cid round id : String) : Bool :=
  c.caseId == cid && c.round == round && c.id == id && identifier c.id &&
  c.evidence != 0 && c.raised != 0 && Iroha.Isi.Asset.Controls.validReason (some c.reason) &&
  (!c.requiresJuror || c.target.isSome)

def Challenge.boundTo (r : Challenge) (c : CaseRecord) : Bool :=
  c.spec.deadlines.commit < r.raised && r.raised ≤ c.spec.deadlines.submit &&
  r.currency == c.policy.currency && r.amount == c.policy.bond && r.escrow == c.policy.escrow &&
  r.slashAccount == c.policy.slash && c.ids.contains r.id && r.target.all c.spec.jurors.contains

/-- `Policy.valid` fixes the canonical bond to 150 whole units. The intrinsic scale of
a canonical integer is zero and determines rounding when NumericSpec is unconstrained. -/
def Challenge.resolution (r : Challenge) (c : CaseRecord) (spec : NumericSpec) : Bool :=
  let scale := spec.scale.getD 0
  let step := 10^(maxScale-scale)
  let slash := r.amount * c.policy.slashBps / (10000 * step) * step
  let refund := checkedSub r.amount slash
  scale ≤ maxScale && representable slash && refund.isSome &&
  match r.decision,r.resolver,r.resolvedAt with
  | none,none,none => r.refunded == 0 && r.slashed == 0 && r.settled.isNone
  | some dec,some _,some t =>
    r.settled == some t &&
    match dec with
    | .accepted => bound t r.raised c.spec.deadlines.resolve && r.refunded == r.amount && r.slashed == 0
    | .rejected => bound t r.raised c.spec.deadlines.resolve && refund == some r.refunded && r.slashed == slash
    | .expired => t > c.spec.deadlines.resolve && r.refunded == r.amount && r.slashed == 0
  | _,_,_ => false

structure Raw (α : Type) where
  bytes : Nat
  decoded : Option α

def readRow (r : Raw α) : Option α := if r.bytes ≤ 524288 then r.decoded else none

structure LedgerPolicy where
  policy : Policy
  digest : Nat
  activated : Nat

structure State where
  hash : Hashes
  policy : Option (Raw LedgerPolicy)
  caseDigest : String → String → Nat
  challengeDigest : String → String → String → Nat
  /-- The ordered storage subrange for each record family, including malformed keys. -/
  appeals : List Nat
  appeal : Nat → Option (Raw Appeal)
  cases : List Nat
  casesAt : Nat → Option (Raw CaseRecord)
  challenges : List Nat
  challenge : Nat → Option (Raw Challenge)
  outcomes : Nat → Option (Raw Outcome)

def lookup (v : Option α) : Except Err α := v.elim (.error .malformed) .ok

def challengeClear (s : State) (l : Ledger) (key : Nat) (defs : List AssetDefId) : Except Err Unit := do
  let r ← lookup ((s.challenge key).bind readRow)
  check (s.challengeDigest r.caseId r.round r.id == key)
  check (r.shape r.caseId r.round r.id)
  let ck := s.caseDigest r.caseId r.round
  let c ← lookup ((s.casesAt ck).bind readRow)
  check (c.valid s.hash r.caseId r.round)
  let outcome ← match s.outcomes ck with
    | none => pure none
    | some raw => some <$> lookup (readRow raw)
  check (outcomeMatches c outcome)
  check (r.boundTo c)
  let sp ← (l.spec r.currency).elim (.error Err.notFound) .ok
  check (r.resolution c sp)
  check (!defs.contains r.currency)

def scanMany (s : State) (l : Ledger) (defs : List AssetDefId) : Except Err Unit := do
  if defs.isEmpty then return
  if let some raw := s.policy then
    let p ← lookup (readRow raw)
    check p.policy.valid
    check (s.hash.policy p.policy == some p.digest && p.digest != 0 && p.activated != 0)
    check (!defs.contains p.policy.currency)
  for key in s.appeals do
    let a ← lookup ((s.appeal key).bind readRow)
    check (key == s.caseDigest a.intake.caseId a.intake.round)
    check (a.valid s.hash a.intake.caseId a.intake.round)
    check (!defs.contains a.policy.currency)
  for key in s.cases do
    let c ← lookup ((s.casesAt key).bind readRow)
    check (key == s.caseDigest c.spec.caseId c.spec.round)
    check (c.status != .openBallot || !defs.contains c.policy.currency)
  for key in s.challenges do challengeClear s l key defs

def scan (s : State) (l : Ledger) (d : AssetDefId) := scanMany s l [d]

def guard (s : State) (l : Ledger) (d : AssetDefId) : Guards :=
  match scan s l d with | .error e => [(false,e)] | .ok _ => []

def preflight (d : AssetDefId) : Prog State Unit := do
  let w ← view
  checks (guard w.fam w.ledger d)

theorem preflight_ok (d) (w v : World State) : (preflight d).run w = .ok ((),v) ↔
    scan w.fam w.ledger d = .ok () ∧ v = w := by
  cases h : scan w.fam w.ledger d <;> (isi_ok [preflight,guard,checks_ok,h] <;> simp)

theorem preflight_within (d) : (preflight d).Within Effects.none := by
  unfold preflight
  effects [checks_within]

end Iroha.Isi.Registry.LifecycleModeration
