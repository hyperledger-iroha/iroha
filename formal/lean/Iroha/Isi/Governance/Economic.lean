import Iroha.Isi.Governance.Common
import Iroha.Isi.Governance.AnonExec

/-!
# Signed producer finance operations

Identities, content digests and evidence are interned. A receipt compares the complete signed
request, including the action and its arguments. All observations of canonical encoding,
selection, ballot qualification and stored certificates are made by the executor. None is
a field supplied by the signer. The model distinguishes an absent qualification from admission
under a hypothetical qualified release. The former permits only an exact, read-only replay.

The projection keeps contractual roles, amounts, title locks, revisions and permanent claim bindings.
The mandate validator, ordered commitment validator, guidance calculation, anonymous ballot
electorate admission and civic procedure have their own boundaries. Anonymous attempt creation
shares the Parliament admission, retry and frame capacity checks.
No such input can change a numeric balance or publish a mandate through this instruction.
-/

namespace Iroha.Isi.Governance.Economic

inductive Funding where
  | subscribed | productive | purchase | stabilization
  deriving DecidableEq

structure Terms where
  id : Nat
  facility : Nat
  root : Nat
  sequence : Nat
  manager : AccountId
  auditor : AccountId
  custodian : AccountId
  appeal : AccountId
  publisher : AccountId
  funding : Funding
  currency : AssetDefId
  scale : Nat
  escrow : AccountId
  administration : Nat
  feeCap : Nat
  starts : Nat
  review : Nat
  expires : Nat
  deriving DecidableEq

structure Claim where
  id : Nat
  condition : Nat
  amount : Nat
  earliest : Nat
  deadline : Nat
  deriving DecidableEq

structure Commitment where
  id : Nat
  order : Nat
  mandate : Nat
  title : Nat
  producer : AccountId
  buyer : AccountId
  supplier : AccountId
  inspector : AccountId
  providers : List AccountId
  groups : List Nat
  rights : Nat
  dealer : Nat
  quoteUntil : Nat
  titleUntil : Nat
  due : Nat
  principal : Nat
  own : Nat
  deposits : Nat
  schedule : List Claim
  deriving DecidableEq

structure Offer where
  application : Nat
  rights : Nat
  group : Nat
  evidence : Nat
  fx : Option Nat
  dealer : Nat
  fee : Nat
  validUntil : Nat
  protection : Nat
  deriving DecidableEq

inductive Finality where
  | pending | covered | expired | compensated
  deriving DecidableEq

structure Inspection where
  claim : Nat
  condition : Nat
  evidence : Nat
  accepted : Bool
  deriving DecidableEq

structure Motion where
  content : Nat
  mandate : Nat
  facility : Nat
  sequence : Nat
  predecessor : Option Nat
  recusals : List AccountId
  attempt : Nat
  deriving DecidableEq

/-- The monetary bodies, including the conditional Confirmation Jury. -/
def monetaryPipeline : List Parliament.Body :=
  [.rules, .agenda, .interest, .review, .coordination, .mpc, .fma,
    .oversight, .policy, .confirmation]

/-- State and request projected by the economic effect owner, with the resulting
anonymous state interned under its new identifier. The signer supplies none of these fields. -/
structure Admission where
  env : Anonymous.Env
  state : Anonymous.State
  request : Anonymous.Request
  intern : Anonymous.State → Nat

/-- Reuse the ordinary casting, redraw and frame bounds under the economic owner.
The immutable pipeline and constitutional risk are derived from the proposal kind. -/
def Admission.create (a : Admission) (p : Motion) : Option Nat := do
  let r := a.request
  guard (a.state.globalRoot && a.state.production && !r.isRuntime && r.operator.isNone)
  guard (r.content == p.content && r.risk == 2 && decide (r.pipeline = monetaryPipeline))
  guard ((a.state.freeze r.pipeline).any fun f => decide (f.required = monetaryPipeline))
  guard ((Anonymous.createChecks a.env r p.attempt a.state true).all Prod.fst)
  return a.intern (Anonymous.created a.env r p.attempt a.state)

structure Observation where
  content : Nat
  publisher : AccountId
  quarter : Nat
  version : Nat
  available : Nat
  expires : Nat
  evidence : Nat
  deriving DecidableEq

inductive Action where
  | createEconomicAttempt (proposal : Motion)
  | fundAdministration
  | apply (c : Commitment)
  | quote (q : Offer)
  | refuse (reason : Nat)
  | choose (provider : AccountId)
  | decline
  | approve (selection evidence : Nat)
  | subscribe | reserve | deposit | start
  | inspect (proof : Inspection)
  | dispute (claim objection : Nat)
  | resolve (proof : Inspection)
  | reconcile (claim : Nat) (status : Finality) (evidence : Nat)
  | release (claim : Nat)
  | expire
  | repay (amount : Nat)
  | payFee
  | workout (evidence : Nat)
  | writeOff (valuation outstanding protectedAmount : Nat)
  | recover (loss amount : Nat)
  | observe (x : Observation)
  | civic (command : Nat)
  deriving DecidableEq

structure Request where
  signer : AccountId
  facility : Nat
  business : Nat
  operation : Nat
  mandate : Nat
  prior : Nat
  action : Action
  deriving DecidableEq

inductive Stage where
  | quoting | selected | reserved | working | current | workout | impaired | closed
  deriving DecidableEq

structure Row where
  claim : Claim
  inspection : Option Inspection := none
  objection : Option Nat := none
  resolution : Option Inspection := none
  settlement : Option (Finality × Nat) := none
  paid : Bool := false
  cancelled : Bool := false

def Row.open_ (r : Row) := !r.paid && !r.cancelled

def Row.releasable (r : Row) :=
  (r.objection.isNone || r.resolution.isSome) &&
  (r.resolution.orElse fun _ => r.inspection).any (·.accepted) &&
  r.settlement.any (·.1 == .covered)

structure Loan where
  c : Commitment
  rows : List Row
  revision : Nat := 0
  stage : Stage := .quoting
  quotes : List (AccountId × Offer) := []
  refusals : List (AccountId × Nat) := []
  selected : Option AccountId := none
  approvals : List (AccountId × Nat) := []
  subscribed : Bool := false
  ownerPaid : Bool := false
  buyerPaid : Bool := false
  outstanding : Nat := 0
  undrawn : Nat := 0
  protection : Nat := 0
  lost : Nat := 0
  recovered : Nat := 0
  loss : Option Nat := none
  workout : Option Nat := none

def Loan.offer (l : Loan) := l.selected.bind fun p => l.quotes.lookup p

def Loan.approvers (l : Loan) (m : Terms) :=
  [l.c.buyer, l.c.supplier, l.c.inspector, m.auditor, m.custodian]

/-- A completed recovery retains its loss identifier, never an earned fee. -/
def Loan.lossValid (l : Loan) : Bool :=
  match l.loss with
  | none => l.stage != .impaired && l.lost == 0
  | some id =>
    id != 0 && l.workout.isSome && l.protection == 0 && l.outstanding == 0 &&
      l.stage == (if l.recovered == l.lost then .closed else .impaired)

def Loan.valid (l : Loan) : Bool :=
  let paid := ((l.rows.filter (·.paid)).map (·.claim.amount)).sum
  let pending := ((l.rows.filter Row.open_).map (·.claim.amount)).sum
  l.rows.map (·.claim) == l.c.schedule &&
    l.rows.all (fun r => !r.paid || (!r.cancelled && r.releasable)) &&
    l.quotes.length + l.refusals.length ≤ l.c.providers.length && l.approvals.length ≤ 5 &&
    l.recovered ≤ l.lost && l.lossValid &&
    l.outstanding ≤ paid && l.protection ≤ l.c.principal &&
    (![Stage.reserved, .working].contains l.stage || l.undrawn == pending) &&
    (![Stage.current, .workout, .impaired, .closed].contains l.stage || l.undrawn == 0)

structure Book where
  current : Terms
  revision : Nat
  suspended : Bool := false
  terminated : Bool := false
  /-- A transfer cannot revive the preceding mandate's authority. -/
  terminatedThrough : Nat := 0
  live : Nat := 0
  funded : Bool := false
  custody : Nat := 0
  civic : Option Nat := none
  civicBalance : Nat := 0
  vintage : Option Observation := none
  /-- Interned remaining book fields (quota, clusters and exposure totals). -/
  totals : Nat := 0

def Book.withdrawn (b : Book) (m : Terms) : Bool := m.sequence ≤ b.terminatedThrough

def Book.admits (b : Book) (h : Nat) : Bool :=
  !b.suspended && !b.terminated && b.current.starts ≤ h && h ≤ b.current.review

structure State where
  books : Nat → Option Book
  /-- Retained mandate together with its G3 authorization. -/
  mandates : Nat → Option (Terms × Nat)
  loans : Nat → Option Loan
  titles : Nat → Option (Nat × Nat)
  /-- A title is reusable on closure, but its claims remain bound to this facility and order. -/
  claims : Nat → Option (Nat × Nat)
  receipts : Nat → Option Request
  parliament : Nat

inductive Cash where
  | lock (q : Nat)
  | pay (who : AccountId) (q : Nat)
  | issue (who : AccountId) (q : Nat)
  | retire (q : Nat)

/-- Civic procedures can only transfer funds to or from escrow. -/
inductive Escrow where
  | lock (amount : Nat)
  | pay (recipient : AccountId) (amount : Nat)

def Escrow.toCash : Escrow → Cash
  | .lock n => .lock n
  | .pay p n => .pay p n

structure Env where
  height : Nat
  root : Nat
  global : Bool
  /-- The selected services profile and active implementation, interface and wire binding
  match the release catalog's economics service. -/
  selectedModule : Bool
  /-- The selection installs every storage definition required by that service. -/
  installedStorage : Bool
  protocol : AccountId → Bool
  canonical : Request → Option Nat
  /-- A missing row is a successful read. A deferred or malformed decode never is.
  The catalog characterizes successful execution, not the enclosing retry mechanism. -/
  receiptReadable : Nat → Bool
  parentsReadable : Request → Bool
  /-- Verified, release-owned qualification record. No signed operation sets this. -/
  qualification : Option Nat
  registered : Terms → Bool
  owner : AssetDefId → AccountId
  certificate : Terms → Nat → Bool
  admit : Nat → Motion → Option Admission
  commitment : Terms → Commitment → Bool
  selection : Commitment → AccountId → Offer → Nat
  /-- Closing a period charges carry for actual productive releases in that period.
  A correction of the same vintage does not close the period again. -/
  observe : Book → Observation → Option Nat
  civicNeedsAdmission : Nat → Bool
  civic : Terms → AccountId → Nat → Nat → Option (Nat × Nat × Option Escrow)
  /-- Update exposure, clusters and dated authority. A productive release is recorded
  against its committed slot. Only cancellation of unused authority frees capacity. -/
  account : Book → Request → Option Loan → Loan → Option Nat
  bookValid : Book → Bool
  encodable : Request → State → Bool

end Iroha.Isi.Governance.Economic
