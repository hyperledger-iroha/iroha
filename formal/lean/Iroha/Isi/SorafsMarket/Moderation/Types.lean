import Iroha.Isi.SorafsMarket.Kernel

/-!
# SoraFS moderation: records and stored-record validation

Account order is the order of canonical account text, represented by the account number. Digests,
sortition scores, commitments, PoP proof verification and text syntax are opaque functions. Every
bound, deadline, counter, status and roster condition is explicit.
-/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- Case and round. -/
abbrev Key := Nat × Nat

/-- `ModerationLedgerPolicyV1`. -/
structure Policy where
  version : Nat
  revision : Nat
  predecessor : Option Nat
  asset : AssetDefId
  escrow : AccountId
  slashTo : AccountId
  bond : Nat
  slashBps : Nat
  grace : Nat
  maxPanel : Nat
  maxPool : Nat
  maxWait : Nat
  maxExcl : Nat
  maxWindow : Nat
  maxChallenges : Nat
  missPenalty : Nat
  hidePenalty : Nat
  deriving DecidableEq, Repr

/-- 150 whole units. -/
def bondAmount : Nat := 150 * 10 ^ 28
/-- 24 hours. -/
def graceMs : Nat := 86400000

def Policy.valid (p : Policy) : Bool :=
  p.version == 1 && p.revision != 0 &&
  (if p.revision == 1 then p.predecessor.isNone else p.predecessor.any (· != 0)) &&
  p.bond == bondAmount && p.slashBps == 2500 && p.grace == graceMs &&
  decide (1 ≤ p.maxPanel ∧ p.maxPanel ≤ 128) &&
  decide (p.maxPanel ≤ p.maxPool ∧ p.maxPool ≤ 1024) && decide (p.maxWait ≤ 128) &&
  decide (1 ≤ p.maxExcl ∧ p.maxExcl ≤ 256) &&
  decide (graceMs + 1 ≤ p.maxWindow ∧ p.maxWindow ≤ 7776000000) &&
  decide (1 ≤ p.maxChallenges ∧ p.maxChallenges ≤ 128) &&
  decide (1 ≤ p.missPenalty ∧ p.missPenalty ≤ 1000000) &&
  decide (1 ≤ p.hidePenalty ∧ p.hidePenalty ≤ 1000000)

structure PolicyRec where
  policy : Policy
  digest : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq, Repr

/-- `ModerationLedgerStatusV1`. -/
structure Counters where
  updated : Nat
  intakes : Nat := 0
  proofs : Nat := 0
  panels : Nat := 0
  accepts : Nat := 0
  failovers : Nat := 0
  failed : Nat := 0
  open_ : Nat := 0
  finalized : Nat := 0
  commits : Nat := 0
  reveals : Nat := 0
  challenges : Nat := 0
  outcomes : Nat := 0
  noShows : Nat := 0
  deriving DecidableEq, Repr

def Counters.valid (c : Counters) : Bool :=
  c.updated != 0 && c.finalized == c.outcomes && decide (c.panels ≤ c.intakes) &&
  decide (c.failed ≤ c.intakes) && decide (c.accepts ≤ c.proofs) &&
  decide (c.failovers ≤ c.proofs) && decide (c.open_ + c.finalized ≤ u64Max)

def Counters.empty (c : Counters) : Bool :=
  c.intakes == 0 && c.proofs == 0 && c.panels == 0 && c.accepts == 0 && c.failovers == 0 &&
  c.failed == 0 && c.open_ == 0 && c.finalized == 0 && c.commits == 0 && c.reveals == 0 &&
  c.challenges == 0 && c.outcomes == 0 && c.noShows == 0

/-- `ModerationAppealIntakeV1`. -/
structure Intake where
  version : Nat
  caseId : Nat
  round : Nat
  config : Nat
  policyRef : Nat
  decision : Nat
  token : Nat
  evidence : Nat
  deposit : Nat
  policyDigest : Nat
  uri : Option Nat
  appellant : AccountId
  panel : Nat
  wait : Nat
  quorum : Nat
  exclusions : List AccountId
  registerBy : Nat
  acceptBy : Nat
  commitBy : Nat
  challengeBy : Nat
  resolveBy : Nat
  revealBy : Nat
  deriving DecidableEq, Repr

def Intake.key (i : Intake) : Key := (i.caseId, i.round)

/-- Strictly increasing accounts. -/
def sorted : List AccountId → Bool
  | a :: b :: t => decide (a.id < b.id) && sorted (b :: t)
  | _ => true

/-- Insertion at the binary-search position. -/
def insertSorted (a : AccountId) : List AccountId → List AccountId
  | [] => [a]
  | b :: t => if a.id ≤ b.id then a :: b :: t else b :: insertSorted a t

def Intake.valid (idOk : Nat → Bool) (i : Intake) : Bool :=
  i.version == 1 && idOk i.caseId && idOk i.round && idOk i.config && idOk i.policyRef &&
  i.decision != 0 && i.token != 0 && i.evidence != 0 && i.deposit != 0 && i.policyDigest != 0 &&
  i.uri.all idOk && decide (1 ≤ i.panel ∧ i.panel ≤ 128) && decide (i.wait ≤ 128) &&
  decide (1 ≤ i.quorum ∧ i.quorum ≤ i.panel) && !i.exclusions.isEmpty &&
  decide (i.exclusions.length ≤ 256) && sorted i.exclusions &&
  i.exclusions.contains i.appellant &&
  decide (i.registerBy < i.acceptBy ∧ i.acceptBy < i.commitBy ∧ i.commitBy < i.challengeBy ∧
    i.challengeBy < i.resolveBy ∧ i.resolveBy < i.revealBy) && i.resolveBy == i.challengeBy + graceMs

/-- `ModerationPoPRegistrySnapshotV1`. -/
structure Snap where
  issuer : Nat
  root : Nat
  tree : Nat
  revocation : Nat
  list : Nat
  audit : Nat
  auditHead : Nat
  at_ : Nat
  deriving DecidableEq, Repr

inductive Class where | general | regional | expert | emergency | observer
  deriving DecidableEq, Repr

structure Elig where
  key : Key
  juror : AccountId
  cls : Class
  proofDigest : Nat
  nullifier : Nat
  snap : Nat
  expires : Nat
  at_ : Nat
  deriving DecidableEq, Repr

structure Anchor where
  height : Nat
  hash : Nat
  at_ : Nat
  deriving DecidableEq, Repr

structure Selection where
  randomness : Nat
  seed : Nat
  jurors : List AccountId
  wait : List AccountId
  digest : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq, Repr

inductive AStatus where | registering | awaiting | open_ | insufficient | exhausted | finalized
  deriving DecidableEq, Repr

structure Appeal where
  intake : Intake
  digest : Nat
  policy : Policy
  snap : Snap
  snapDigest : Nat
  status : AStatus
  by_ : AccountId
  at_ : Nat
  eligible : List AccountId
  anchor : Option Anchor
  selection : Option Selection
  accepted : List AccountId
  /-- (absent primary, replacement). -/
  replaced : List (AccountId × AccountId)
  opened : Option Nat
  closed : Option Nat
  deriving DecidableEq, Repr

/-- `SoraFSModerationBallotContextV1`. -/
structure Ctx where
  caseId : Nat
  evidence : Nat
  config : Nat
  roster : Nat
  policyRef : Nat
  uri : Option Nat
  deriving DecidableEq, Repr

structure Spec where
  ctx : Ctx
  round : Nat
  jurors : List AccountId
  quorum : Nat
  commitBy : Nat
  challengeBy : Nat
  resolveBy : Nat
  revealBy : Nat
  policyDigest : Nat
  deriving DecidableEq, Repr

inductive CStatus where | open_ | challenged | finalized
  deriving DecidableEq, Repr

structure Case where
  spec : Spec
  policy : Policy
  status : CStatus
  at_ : Nat
  by_ : AccountId
  commits : Nat
  reveals : Nat
  challenges : Nat
  ids : List Nat
  pending : Nat
  accepted : Nat
  expired : Nat
  deriving DecidableEq, Repr

inductive Choice where | uphold | overturn | modify | escalate
  deriving DecidableEq, Repr

structure Commit where
  ctx : Ctx
  round : Nat
  juror : AccountId
  digest : Nat
  at_ : Nat
  deriving DecidableEq, Repr

structure Reveal where
  ctx : Ctx
  round : Nat
  juror : AccountId
  choice : Choice
  nonce : List UInt8
  at_ : Nat
  deriving DecidableEq, Repr

inductive Decision where | accepted | rejected | expired
  deriving DecidableEq, Repr

/-- `ModerationChallengeBondV1`. -/
structure Bond where
  asset : AssetDefId
  amount : Nat
  escrow : AccountId
  slashTo : AccountId
  refunded : Nat
  slashed : Nat
  settled : Option Nat
  deriving DecidableEq, Repr

inductive Kind where | duplicateCommit | payloadMismatch | jurorEligibility | other (n : Nat)
  deriving DecidableEq, Repr

def Kind.targeted : Kind → Bool
  | .other _ => false
  | _ => true

structure Challenge where
  key : Key
  id : Nat
  challenger : AccountId
  kind : Kind
  target : Option AccountId
  evidence : Nat
  reason : Nat
  at_ : Nat
  bond : Bond
  decision : Option (Decision × AccountId × Nat)
  deriving DecidableEq, Repr

structure Counts where
  uphold : Nat := 0
  overturn : Nat := 0
  modify : Nat := 0
  escalate : Nat := 0
  deriving DecidableEq, Repr

def Counts.add (c : Counts) : Choice → Counts
  | .uphold => { c with uphold := c.uphold + 1 }
  | .overturn => { c with overturn := c.overturn + 1 }
  | .modify => { c with modify := c.modify + 1 }
  | .escalate => { c with escalate := c.escalate + 1 }

def Counts.total (c : Counts) : Nat := c.uphold + c.overturn + c.modify + c.escalate

/-- `winning_choice`: a unique non-zero maximum. -/
def Counts.winner (c : Counts) : Option Choice :=
  let l := [(Choice.uphold, c.uphold), (.overturn, c.overturn), (.modify, c.modify),
    (.escalate, c.escalate)]
  let m := max (max c.uphold c.overturn) (max c.modify c.escalate)
  if m == 0 then none else
  match l.filter (·.2 == m) with
  | [w] => some w.1
  | _ => none

inductive Outcome where | decided (c : Choice) | contested | quorum | challenged
  deriving DecidableEq, Repr

structure OutcomeRec where
  key : Key
  kind : Outcome
  counts : Counts
  total : Nat
  quorum : Nat
  noShows : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq, Repr

structure NoShow where
  key : Key
  juror : AccountId
  unrevealed : Bool
  points : Nat
  policyDigest : Nat
  at_ : Nat
  deriving DecidableEq, Repr

inductive EKind where
  | policy | appeal | eligible | sortition | sortitionFailed | accepted | activated | activationFailed
  | commit | raised | resolved | reveal | finalized
  deriving DecidableEq, Repr

structure Event where
  seq : Nat
  height : Nat
  index : Nat
  kind : EKind
  key : Option Key
  by_ : AccountId
  at_ : Nat
  deriving DecidableEq, Repr

structure Head where
  seq : Nat
  height : Nat
  index : Nat
  deriving DecidableEq, Repr

/-- One pending sortition anchor. -/
structure Pending where
  deadline : Nat
  key : Key
  digest : Nat
  deriving DecidableEq, Repr

/-- `AppealDepositBindingStateV1` and `AppealProofTokenBindingStateV1`. -/
structure Binding where
  digest : Nat
  key : Key
  intake : Nat
  deriving DecidableEq, Repr

/-- Opaque cryptography and text syntax. -/
structure Opaque where
  idOk : Nat → Bool
  reasonOk : Nat → Bool
  policy : Policy → Nat
  intake : Intake → Nat
  snap : Snap → Nat
  seed : Nat → Nat → Nat → Nat
  score : Nat → Elig → Nat
  sortition : Nat → Nat → List AccountId → List AccountId → Nat → Nat
  roster : List AccountId → Nat → Nat
  commitment : Ctx → Nat → AccountId → Choice → List UInt8 → Nat
  /-- `is_route_escrow_id`. -/
  routeEscrow : AccountId → Bool

structure State where
  op : Opaque
  /-- `gov.{voting_asset_id, bond_escrow_account, slash_receiver_account}`. -/
  govAsset : AssetDefId
  govEscrow : AccountId
  govSlash : AccountId
  /-- `read_active_publications`, as a snapshot without its capture time. -/
  pop : Option Snap
  /-- `read_pinned_publications` accepts the snapshot. -/
  pinned : Snap → Bool
  policy : Option PolicyRec
  counters : Option Counters
  appeals : Table Key Appeal
  deposits : Table Nat Binding
  tokens : Table Nat Binding
  anchors : List Pending
  elig : Table (Key × AccountId) Elig
  nullifiers : Table Nat Elig
  cases : Table Key Case
  commits : Table (Key × AccountId) Commit
  reveals : Table (Key × AccountId) Reveal
  challenges : Table (Key × Nat) Challenge
  outcomes : Table Key OutcomeRec
  noShows : Table (Key × AccountId) NoShow
  events : Table Nat Event
  head : Option Head

end Iroha.Isi.SorafsMarket.Moderation
