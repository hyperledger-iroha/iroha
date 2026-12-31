import Iroha.Core.Witness
import Iroha.Isi.Runtime.ObligationTypes

/-!
# Governed economic operations

One execution is projected onto its facility and business, the global receipt index and
the shared ledger. The office branch writes only a nominee's signed acceptance. The
proposal branch checks the proposer's bond and open attempts as well as all required
signatures before writing the attempt and its due entry. The ordinary
branch works from retained terms and a checked order or facility revision. Its legs are
constructed here, including the different destinations of collection in funded and
productive orders. The actor cannot supply a movement list.

`Review` is an interface to the surrounding Rust checks, evaluated on the input world.
It supplies resolved identities, values from terms and the schedule, the results of
bounded decoding, the remaining anonymous admission checks, reduced civic dispatch, the evidence,
timing and aggregate checks not expanded here, and auxiliary table writes via a
commitment. The asset host observes receiver limits at each leg and may charge
maintenance transfers on executed legs. A valid beneficiary denial under issuer
policy, an incoming prohibition, a holding limit, or missing or disabled destination
enrollment can leave the owed leg in custody. A failed source, unreadable policy
or invalid enrollment record never creates a claim. Execution failures include
local deferrals and invalid records. Neither reaches a successful posting. The correspondence assumes these projections faithfully
represent those source functions. Theorems about their internal governance and ceiling
rules are developed separately in ParliamentUpgrade. No qualification or activation
of a selection follows from success of the proposal or office branch. The host projects
the authenticated non-protocol signer, canonical motion digest including its round,
office pairs and account order faithfully. Production qualification is an observation
of this release, never a caller-selected mode. Positive witnesses assume qualification.
-/

namespace Iroha.Isi.Governance.Economics

inductive Action where
  | createEconomicAttempt | fundAdministration | closeAdministration | apply
  | quote | refuse | choose | decline | approve | subscribe | reserve | deposit
  | start | inspect | dispute | resolve | reconcile | release | expire | repay
  | payFee | workout | writeOff | recover | observe | civic | settlement | sealClearing | waiveFee
  | claimReserved | acceptOffice
  deriving DecidableEq, Repr

@[simp] def governanceAction : Action → Bool
  | .createEconomicAttempt | .acceptOffice => true
  | _ => false

inductive Office where
  | manager | custodian | auditor | appeal | publisher
  | registrar | civicAuditor | agenda | investigationTreasury | reviewer
  deriving DecidableEq

abbrev Offices := List (Office × AccountId)

structure PriorOffices where
  id : Nat
  offices : Offices
  /-- None if the retained authorization is missing. -/
  terminated : Option Bool

structure OfficeAcceptance where
  motion : Nat
  account : AccountId
  height : Nat
  timestamp : Nat

abbrev Acceptances := Nat → AccountId → Option OfficeAcceptance

inductive Stage where
  | facility | absent | quoting | selected | reserved | working | current | workout
  | impaired | closed
  deriving DecidableEq, Repr

structure Request where
  actor : AccountId
  facility : Nat
  mandate : Nat
  business : Nat
  prior : Nat
  /-- The fee the payee explicitly surrenders. Zero for all other actions. -/
  waived : Nat := 0
  /-- An amount only. A reserved payment has no selectable destination. -/
  claimed : Nat := 0
  operation : Nat
  attempt : Nat
  height : Nat
  network : Nat

/-- Resolved fields, bound by the canonical identifier check in the host. -/
structure Terms where
  facility : Nat
  id : Nat
  sequence : Nat
  network : Nat
  asset : AssetDefId
  scale : Nat
  /-- Only subscribed (false) and productive (true) books can be opened. -/
  productive : Bool
  custody : AccountId
  manager : AccountId
  publisher : AccountId
  auditor : AccountId
  appeal : AccountId
  custodian : AccountId
  predecessor : Option Nat := none
  /-- The decoded civic policy. All reviewers hold the same office. -/
  civicOffices : Offices := []
  starts : Nat
  review : Nat
  expires : Nat
  /-- A certified policy digest. None is the fixed confirmed-order digest only. -/
  priority : Option Nat

def Terms.offices (m : Terms) : Offices :=
  [(.manager, m.manager), (.custodian, m.custodian), (.auditor, m.auditor),
    (.appeal, m.appeal), (.publisher, m.publisher)] ++ m.civicOffices

/-- Order-level amounts use the retained currency's smallest integer units.
A refund goes to the account that supplied the deposit. A blocked payment
may be journalled as a debt to that same account. Cash remains in custody. -/
inductive Cash where
  | lock (q : Nat)
  | pay (to : AccountId) (q : Nat)
  | issue (to : AccountId) (q : Nat)
  | retire (q : Nat)
  | refund (to : AccountId) (q : Nat)
  | reserved (to : AccountId) (q : Nat)

/-- A finite account map presented as additive entries. The observation of an
account sums all its entries, independent of compaction and key order. Each
state projects exactly one facility. Zero entries contribute nothing. -/
abbrev Credits := List (AccountId × Nat)

def pooled : Credits → Nat
  | [] => 0
  | (_, q) :: tail => q + pooled tail

def owned (who : AccountId) : Credits → Nat
  | [] => 0
  | (to, q) :: tail => (if to = who then q else 0) + owned who tail

def others (who : AccountId) : Credits → Credits
  | [] => []
  | (to, q) :: tail =>
      if to = who then others who tail else (to, q) :: others who tail

theorem pooled_append (xs ys : Credits) : pooled (xs ++ ys) = pooled xs + pooled ys := by
  induction xs with
  | nil => simp [pooled]
  | cons pair xs ih => rcases pair with ⟨to, q⟩; simp [pooled, ih, Nat.add_assoc]

theorem owned_append (who : AccountId) (xs ys : Credits) :
    owned who (xs ++ ys) = owned who xs + owned who ys := by
  induction xs with
  | nil => simp [owned]
  | cons pair xs ih => rcases pair with ⟨to, q⟩; simp [owned, ih, Nat.add_assoc]

theorem ownership_partition (who : AccountId) (xs : Credits) :
    pooled (others who xs) + owned who xs = pooled xs ∧ owned who (others who xs) = 0 := by
  induction xs with
  | nil => simp [pooled, others, owned]
  | cons pair xs ih =>
    rcases pair with ⟨to, q⟩
    by_cases h : to = who <;> simp [pooled, others, owned, h, ih.2] <;> omega

theorem other_owner {who observer : AccountId} (different : observer ≠ who) (xs : Credits) :
    owned observer (others who xs) = owned observer xs := by
  induction xs with
  | nil => rfl
  | cons pair xs ih =>
    rcases pair with ⟨to, q⟩
    by_cases h : to = who <;> simp [others, owned, h, Ne.symm different, ih]

structure Payouts where
  financial : Credits := []
  civic : Credits := []

def Payouts.total (p : Payouts) := pooled p.financial + pooled p.civic

def Payouts.due (p : Payouts) (who : AccountId) :=
  owned who p.financial + owned who p.civic

/-- The amount comes out of financial credits first, then private civic credits.
The admission check excludes zero and amounts above the signer's combined due. -/
def Payouts.take (p : Payouts) (who : AccountId) (n : Nat) : Payouts :=
  let publicDue := owned who p.financial
  { financial := (who, publicDue - n) :: others who p.financial
    civic := (who, owned who p.civic - (n - publicDue)) :: others who p.civic }

theorem payout_debit (p : Payouts) (who : AccountId) (n : Nat) (limit : n ≤ p.due who) :
    (p.take who n).total + n = p.total ∧
    (p.take who n).due who + n = p.due who ∧
    pooled (p.take who n).civic + (n - owned who p.financial) = pooled p.civic := by
  have hf := ownership_partition who p.financial
  have hc := ownership_partition who p.civic
  simp [Payouts.due, Payouts.total, Payouts.take, pooled, owned, hf.2, hc.2] at limit ⊢
  omega

theorem payout_other (p : Payouts) (who observer : AccountId) (n : Nat)
    (different : observer ≠ who) :
    (p.take who n).due observer = p.due observer := by
  simp [Payouts.take, Payouts.due, owned, Ne.symm different, other_owner different]

/-- Historical pulse slot and digest, plus the ordered bond holds supplied
by the civic host. Neither the observation nor an outcome is a signer input. -/
structure Observation where
  pulse : Option (Nat × Nat)
  holds : Option (List Bool)

/-- Entry ordinal is the new journal length. The signer and complete operation stay
bound to the head used to execute the request, even for a predecessor loan. -/
structure Entry where
  active : Nat
  action : Action
  request : Request
  cash : List Cash
  observation : Option Observation

/-- The host resolves the canonical producer identity and sector and verifies the
source expenditure. Ranks are full unsigned order identities in big-endian order.
The host binds each row to the same facility and producer as the application. -/
structure PaidRow where
  order : Nat
  title : Nat
  producer : AccountId
  sector : Nat
  running : Bool
  requested : Nat
  paid : Nat
  sponsored : Nat
  own : Nat
  financed : Nat
  remainingLoss : Nat
  production : Bool

structure Clearing where
  mandate : Nat
  policy : Nat
  sector : Nat
  deadline : Nat
  expires : Nat
  backed : Nat
  ownBp : Nat
  lossBp : Nat
  financedBp : Nat
  rows : List PaidRow

/-- Dividing dedicated protection by the required share gives the greatest
integer principal that its rounded-up first loss can support. -/
def Clearing.eligible (b : Clearing) (row : PaidRow) : Nat :=
  let net := row.paid - row.sponsored
  let room := net - row.own - row.financed
  let ceiling := net * b.financedBp / 10000 - row.financed
  let capital := row.remainingLoss * 10000 / b.lossBp
  if row.production && net * b.ownBp ≤ row.own * 10000 then
    min row.requested (min room (min ceiling capital))
  else 0

/-- G03. Spend on running inputs first. For an indivisible remainder, count
strictly better residuals and equal residuals with a lower canonical identifier. -/
def Clearing.fill (b : Clearing) (row : PaidRow) : Nat :=
  let eligible := b.eligible
  let running := ((b.rows.filter (·.running)).map eligible).sum
  let tier := b.rows.filter (fun r => r.running == row.running && eligible r > 0)
  let total := (tier.map eligible).sum
  let spend := min total (if row.running then b.backed else b.backed - running)
  let initial := fun r => spend * eligible r / total
  let residual := fun r => spend * eligible r % total
  let dust := spend - (tier.map initial).sum
  let prior := tier.filter (fun r => residual r > residual row ||
    (residual r == residual row && r.order < row.order))
  if eligible row == 0 then 0 else initial row + if prior.length < dust then 1 else 0

def Clearing.valid (b : Clearing) (m : Terms) (height : Nat) : Bool :=
  b.mandate == m.id && m.priority == some b.policy && b.sector != 0 &&
  m.starts ≤ b.deadline && b.deadline < height && height < b.expires && b.expires ≤ m.expires + 1 &&
  b.ownBp ≤ 10000 && b.financedBp ≤ 10000 && b.lossBp > 0 && b.lossBp ≤ 10000 &&
  !b.rows.isEmpty && b.rows.length ≤ 64 && (b.rows.map PaidRow.title).Nodup &&
  b.rows.zipIdx.all (fun (r,i) =>
    r.order != 0 && r.title != 0 && r.sector == b.sector && r.requested > 0 &&
    r.paid > 0 && r.sponsored + r.own + r.financed ≤ r.paid &&
    (b.rows.take i).all (fun prev => prev.order < r.order) && b.fill r ≤ r.requested &&
    (b.fill r == 0 || (height + 2 ≤ m.review && height + 2 < b.expires))) &&
  (b.rows.map b.fill).sum ≤ b.backed

/-- An entry of the live citizenship map. The key is distinct from the owner
field in the value. Bond amounts and the frozen minimum share exact units. -/
structure CitizenBond where
  account : AccountId
  owner : AccountId
  amount : Nat

structure State where
  storage : Bool
  handler : Bool
  globalRoot : Bool
  /-- The selected wire's interface and implementation restrictions, omitting absent entries. -/
  restrictions : List Runtime.Obligation.Restriction
  completionPath : Bool
  head : Nat
  extinguishedThrough : Nat
  /-- Actual issue by period. Multiple rows in a period are additive. -/
  drawn : List (Nat × Nat)
  carry : Nat
  revision : Nat
  stage : Stage
  custody : Nat
  /-- A separately payable part of custody. No amount belongs to an order. -/
  payouts : Payouts := {}
  /-- Order custody attributed to the request's original terms. It excludes
  facility reserves, civic deposits and orders under other mandates. -/
  originCustody : Nat
  administration : Nat
  administrator : Option AccountId
  /-- Set by amendment or transfer while a prior reserve remains in custody. -/
  renewalRequired : Bool
  /-- The latest schedule and every policy already sealed for this facility. -/
  clearing : Option Clearing
  seals : List Nat
  /-- For this order, the union of owner_paid and the actual Deposit signers.
  Membership remains until discharge. Invitations cannot reserve a contribution. -/
  contributors : List AccountId
  civicEscrow : Nat
  service : Bool
  references : AccountId → Nat
  receipts : List Nat
  /-- Reserved external titles persist across expiry and administrative closure. -/
  titles : List Nat
  journal : List Entry
  attempts : List (Nat × Nat)
  /-- Current registry in canonical key order, before electoral exclusions. -/
  citizens : List CitizenBond
  /-- All nonterminal attempt IDs, including those for other facilities. -/
  due : List Nat
  /-- Lookup by attempt ID followed by economic_proposal and motion.proposer.
  A terminal row can still resolve here but is absent from due. -/
  economicProposer : Nat → Option AccountId
  /-- Each predecessor lookup includes the keys of its retained terms and authorization. -/
  priorOffices : Nat → Option PriorOffices := fun _ => none
  acceptances : Acceptances := fun _ _ => none
  records : Nat

structure Charge where
  src : AssetKey
  dst : AssetKey
  amount : Nat

/-- Counts contributed by affected rows, excluding references from other orders.
The protocol-account classification is supplied by the canonical account codec. -/
structure Binding where
  account : AccountId
  before : Nat
  after : Nat
  protocol : Bool

inductive CivicPayment where
  | none
  | lock (amount : Nat)
  | pay (recipient : AccountId) (amount : Nat)
  | advance (recipient : AccountId) (amount : Nat)
  | refund (owner : AccountId) (amount : Nat)
  | investigation (amount pending cost free : Nat)

def CivicPayment.isAdvance : CivicPayment → Bool
  | .advance .. => true
  | _ => false

/-- The account projection preserves order and protocol classification. -/
structure Contribution where
  payer : AccountId
  amount : Nat
  protocol : Bool

/-- A projection of one checked application, order and retained administrative record. -/
structure Order where
  producer : AccountId
  buyer : AccountId
  inspector : AccountId
  supplier : AccountId
  invited : List AccountId
  serviceProvider : AccountId
  quotes : List AccountId
  refusals : List AccountId
  quoteUntil : Nat
  validUntil : Nat
  titleUntil : Nat
  title : Nat
  own : Nat
  deposits : List Contribution
  firstEarliest : Nat
  /-- Least release deadline over the full schedule. -/
  firstDeadline : Nat
  due : Nat
  provider : AccountId
  approvals : List AccountId
  subscribed : Bool
  principal : Nat
  junior : Nat
  juniorDraw : Nat
  juniorOpen : Nat
  juniorUndrawn : Nat
  juniorLoss : Nat
  protection : Nat
  outstanding : Nat
  undrawn : Nat
  unpaidLoss : Nat
  amount : Nat
  refundableStake : Nat
  providerRefund : Nat
  feeDue : Bool

def Order.schedule (o : Order) : List Contribution :=
  if o.own == 0 then o.deposits else ⟨o.producer, o.own, false⟩ :: o.deposits

def Order.contributions (o : Order) : Nat :=
  (o.schedule.map Contribution.amount).sum

def Order.dueFrom (o : Order) (who : AccountId) : Nat :=
  ((o.schedule.find? (fun d => d.payer == who)).map Contribution.amount).getD 0

def Order.validContributors (o : Order) (m : Terms) : Bool :=
  let barred := [o.producer, o.supplier, o.inspector, m.manager, m.publisher,
    m.auditor, m.appeal, m.custodian] ++ o.invited
  o.deposits.length ≤ 16 && o.principal + o.contributions < 2^64 &&
  o.deposits.zipIdx.all (fun (d,i) =>
    d.amount > 0 && !d.protocol && !barred.contains d.payer &&
    (o.deposits.take i).all (fun earlier => earlier.payer.id < d.payer.id))

inductive Finality where
  | pending | covered | expired | compensated
  deriving DecidableEq

/-- The canonical application digest, title, proof condition and release window are
part of the evidence and schedule checks. A pending remittance is never coverage. -/
structure Claim where
  inWindow : Bool
  cancelled : Bool
  paid : Bool
  objected : Bool
  resolved : Bool
  inspected : Bool
  accepted : Bool
  deadline : Nat
  settlement : Option (Finality × Nat)
  declared : Finality
  evidence : Nat

inductive Attestation where
  | consent | pledge | reproduce | registerParts | assign | inspectParts | acceptParts
  | finalize | cancel
  deriving DecidableEq

/-- Projection from the bounded external receipt history before the current step.
The host checks denomination, unique evidence and operation identities, aggregate
limits, title bindings, complete file and license digests and authenticated roles.
The expiry projection ranges only over the selected refund set, so a hold on one
claim leaves the others independently serviceable. An unresolved objection
holds its claim through its release deadline and joins the refund set later. -/
structure Outside where
  enabled : Bool
  change : Attestation
  available : Nat
  expires : Nat
  title : Nat
  events : Nat
  titleCount : Nat
  buyerConsent : Bool
  commonConsent : Bool
  imported : Bool
  foreign : Option AccountId
  foreignRisk : Bool
  foreignConsent : Bool
  /-- Equality of the incoming consent digest to the original schedule terms,
  including currency, invoice, foreign identity and residual risk bearer. -/
  sameTerms : Bool
  inspected : Bool
  assigned : Bool
  consumed : Bool
  funded : Bool
  filesAndRights : Bool
  externalGap : Nat
  localGap : Nat
  finalized : Bool
  cancelled : Bool
  allUpfrontBacked : Bool
  /-- No claim has an external pledge still awaiting cancellation. -/
  allClear : Bool
  refundable : Bool

def Outside.validRoles (o : Outside) (m : Terms) (order : Order) : Bool :=
  match o.foreign with
  | none => !o.imported && !o.foreignRisk && !o.foreignConsent
  | some who => !([m.manager, m.custodian, m.auditor, m.appeal, m.publisher,
      order.producer, order.buyer, order.inspector] ++ order.invited).contains who

def Outside.consented (o : Outside) : Bool :=
  o.buyerConsent && o.commonConsent && (!(o.imported || o.foreignRisk || o.foreign.isSome) ||
    (o.foreign.isSome && o.foreignConsent))

def Outside.backed (o : Outside) : Bool :=
  !o.enabled || (o.finalized && !o.cancelled && o.consented)

def Outside.registration (o : Outside) : Bool :=
  o.change == .pledge || o.change == .registerParts

structure Review where
  canonical : Bool
  /-- The validated, exact motion. For office signatures the host checks the
  first possible stage. Its digest is independent of stage and attempt number. -/
  motion : Nat
  checkedMotion : Bool
  timestamp : Nat
  /-- Production ballot qualification, independent of any attempt purpose. -/
  ballotsBind : Bool
  /-- Host re-derives the anonymous ballot ID from the proposal and attempt number. -/
  anonymousAttemptId : Nat
  proposer : AccountId
  /-- The minimum in this attempt's frozen sortition policy. -/
  minimumBond : Nat
  recusals : List AccountId
  qualified : Bool
  anonymousAdmission : Bool
  /-- Pre-dispatch reads of the live counter, facility key and business key.
  Presence alone confers no authority over the record. -/
  live : Bool
  bookPresent : Bool
  orderPresent : Bool
  /-- Matching retained mandate, book and facility index for the custody account. -/
  retained : Bool
  admits : Bool
  /-- Book.guidance_period checks the dated quota, positive budget and brakes.
  A superseded path needs a new authenticated close. Calendar and market
  arithmetic are observations of the corresponding reducers. -/
  guidanceReady : Bool
  stopped : Bool
  terminated : Bool
  noLiveOrders : Bool
  titleFree : Bool
  /-- Global pre-dispatch indexes consulted for the bounded batch. -/
  occupiedOrders : List Nat
  occupiedTitles : List Nat
  /-- Includes the stored quotations, role approvals and claim proofs. -/
  currentEvidence : Bool
  /-- Includes principal reconciliation after accounting for senior and junior losses. -/
  validBooks : Bool
  matchingLoss : Bool
  globalBalance : Bool
  networkXor : Bool
  infiniteMintability : Bool
  assetPolicy : Bool
  /-- Ordered observations from the host, including movements earlier in
  this transaction. A leg without a receiver cannot be blocked this way. -/
  incomingBlocked : Nat → Bool := fun _ => false
  /-- Filing freezes any admitted fee program owner and revision. The civic
  reducer checks control groups and replays against the retained revision. -/
  civicAuthority : Bool
  civicCompletion : Bool
  civicPayment : CivicPayment
  civicAfter : Nat
  serviceBefore : Bool
  serviceAfter : Bool
  observation : Observation
  bindings : List Binding
  /-- Current period and the dated authority at the claim's earliest period. -/
  period : Nat
  assignedPeriod : Nat
  scheduled : Nat
  /-- First closing period on a genuine vintage change. Corrections within one
  quarter never consume the same drawn amount a second time. -/
  firstClose : Option Nat
  lastBudget : Nat
  order : Order
  claim : Claim
  outside : Outside
  batch : Clearing
  charges : Nat → List Charge
  nextRecords : Nat

abbrev Host := World State → Action → Terms → Request → Review

def priorOffices (s : State) (m : Terms) : Option PriorOffices :=
  m.predecessor.bind s.priorOffices

/-- Even a terminated predecessor contributes to recusals. A missing
authorization, a substituted predecessor or an extra exclusion fails closed. -/
def officesChecked (s : State) (m : Terms) (f : Review) : Bool :=
  let prior := priorOffices s m
  let allOffices := m.offices ++ (prior.map PriorOffices.offices).getD []
  let expected := f.proposer :: allOffices.map Prod.snd
  prior.map PriorOffices.id == m.predecessor &&
    prior.all (fun p => p.terminated.isSome) && f.recusals.length ≤ 256 &&
    decide (f.recusals.Pairwise fun a b => a.id < b.id) &&
    expected.all f.recusals.contains && f.recusals.all expected.contains

/-- Only the very same office and holder count as an incumbent. Membership
and universal checks below are insensitive to multiple roles for one signer. -/
def requiredAcceptances (s : State) (m : Terms) (f : Review) : List AccountId :=
  let held := match priorOffices s m with
    | some p => if p.terminated == some false then p.offices else []
    | none => []
  (m.offices.filter (fun pair => !held.contains pair && pair.2 != f.proposer)).map Prod.snd

/-- Admission checks creation time inclusively. Restore additionally uses the
strict height bound when review has already started. -/
def approved (s : State) (f : Review) (started : Option Nat) (who : AccountId) : Bool :=
  match s.acceptances f.motion who with
  | none => false
  | some row => row.motion == f.motion && row.account == who && row.timestamp ≤ f.timestamp &&
      started.all (fun height => row.height < height)

def recordAcceptance (s : State) (x : Request) (f : Review) : Acceptances :=
  fun motion who =>
    if motion = x.operation ∧ who = x.actor then some ⟨x.operation, x.actor, x.height, f.timestamp⟩
    else s.acceptances motion who

def approvers (m : Terms) (o : Order) : List AccountId :=
  [o.buyer, o.supplier, o.inspector, m.auditor, m.custodian]

def authorized (a : Action) (m : Terms) (x : Request) (f : Review) : Bool :=
  let o := f.order
  match a with
  | .createEconomicAttempt => x.actor == f.proposer && f.recusals.contains x.actor
  | .acceptOffice => x.actor != f.proposer && f.recusals.contains x.actor
  | .fundAdministration | .reserve | .start | .release => x.actor == m.manager
  | .workout => x.actor == m.manager || x.actor == m.custodian
  | .apply | .choose | .decline => x.actor == o.producer
  | .quote | .refuse => o.invited.contains x.actor
  | .approve => (approvers m o).contains x.actor
  | .subscribe | .waiveFee => x.actor == o.provider
  | .deposit => o.dueFrom x.actor > 0
  | .repay | .payFee => x.actor == o.producer || x.actor == o.buyer
  | .inspect => x.actor == o.inspector
  | .resolve => x.actor == m.appeal
  | .dispute => [o.producer, o.supplier, o.buyer, o.provider].contains x.actor ||
      (f.outside.foreignConsent && !f.outside.cancelled && f.outside.foreign == some x.actor)
  | .reconcile => x.actor == (if f.claim.declared == .compensated then m.appeal else m.custodian)
  | .writeOff | .sealClearing => x.actor == m.auditor
  | .observe => x.actor == m.publisher
  | .settlement =>
    match f.outside.change with
    | .consent => x.actor == o.buyer || x.actor == m.auditor || f.outside.foreign == some x.actor
    | .acceptParts => x.actor == o.buyer
    | .inspectParts | .reproduce => x.actor == o.inspector
    | _ => x.actor == m.custodian
  | .civic => f.civicAuthority
  -- A caller may trigger fixed refunds or contribute its own money.
  | .expire | .recover | .closeAdministration | .claimReserved => true

def completion (a : Action) (f : Review) : Bool :=
  match a with
  | .refuse | .release | .expire | .repay | .payFee | .waiveFee | .workout | .writeOff | .recover | .inspect
  | .dispute | .resolve | .reconcile | .decline | .closeAdministration | .claimReserved => true
  | .civic => match f.civicPayment with
    | .investigation amount pending cost free =>
      0 < amount && free + amount ≤ pending * cost
    | _ => f.civicCompletion
  | .settlement => f.outside.change == .cancel
  | _ => false

def facilityAction : Action → Bool
  | .fundAdministration | .closeAdministration | .observe | .civic | .sealClearing
  | .claimReserved => true
  | _ => false

def continuesOrder : Action → Bool
  | .quote | .choose | .approve | .subscribe | .reserve | .deposit | .start | .settlement => true
  | _ => false

-- A started order still reconciles its foreign claim under the original terms.
def needsCurrent (a : Action) : Bool := a == .apply || (continuesOrder a && a != .settlement)

inductive ObligationStep where
  | advance | complete
  deriving DecidableEq

/-- The typed request and any nested civic frame have already passed decoding.
The reducer still checks the exact parties, mandate and revision. -/
def obligationStep (s : State) (a : Action) (f : Review) : Option ObligationStep :=
  if !(f.live && s.storage && s.handler && f.bookPresent) then none
  else if completion a f then some .complete
  else if continuesOrder a && f.orderPresent then some .advance
  else none

def runsUnder (step : Option ObligationStep) (height : Nat)
    (r : Runtime.Obligation.Restriction) : Bool :=
  height < r.start || match r.level with
    | .deprecated => true
    | .closed => step.isSome
    | .completionOnly => step == some .complete
    | .disabled => false

def dispatchable (s : State) (a : Action) (x : Request) (f : Review) : Bool :=
  s.restrictions.all (runsUnder (obligationStep s a f) x.height)

def canRelease (s : State) (m : Terms) (x : Request) (f : Review) : Bool :=
  !f.stopped && m.sequence > s.extinguishedThrough && x.height ≤ m.expires

def reconciliation (s : State) (m : Terms) (x : Request) (f : Review) : Bool :=
  let c := f.claim
  let pending := c.settlement.any (fun r => r.1 == .pending)
  s.stage == .working && !c.paid && !c.cancelled && (c.settlement.isNone || pending) &&
  c.evidence != 0 && c.settlement.all (fun r => r.2 != c.evidence) &&
  match c.declared with
  | .pending => !pending && x.height ≤ c.deadline && canRelease s m x f
  | .covered => f.outside.backed && (pending || x.height ≤ c.deadline)
  | .expired => x.height > c.deadline
  | .compensated => pending

/-- The head is a canonical digest over the entire mandate, including sequence.
Temporary capacity or guidance refusals do not end a reservation. -/
def startLapsed (s : State) (m : Terms) (x : Request) (o : Order) : Bool :=
  s.head != m.id || x.height > m.review || x.height > o.firstDeadline

def settlementAllowed (s : State) (m : Terms) (x : Request) (f : Review) : Bool :=
  let c := f.claim
  let o := f.outside
  (s.stage == .reserved || s.stage == .working) && !c.paid && !c.cancelled &&
    o.enabled && o.validRoles m f.order && !o.cancelled && o.available ≤ x.height &&
    max c.deadline x.height < o.expires &&
  if o.change == .cancel then o.events < 128 && c.deadline < o.available
  else
    !(s.stage == .reserved && startLapsed s m x f.order) &&
    o.events < 127 && !o.finalized && canRelease s m x f && x.height ≤ c.deadline &&
    (!c.objected || c.resolved) &&
    c.settlement.all (fun r => r.1 != .compensated && r.1 != .expired) &&
    (o.change == .consent || o.consented) &&
    (!o.registration || (o.titleCount < 96 && o.title != 0 && f.titleFree &&
      !s.titles.contains o.title)) &&
    match o.change with
    | .consent => o.sameTerms &&
        if x.actor == m.auditor then !o.commonConsent
        else if x.actor == f.order.buyer then !o.buyerConsent
        else o.foreign == some x.actor && !o.foreignConsent
    | .pledge => o.funded
    | .reproduce => o.filesAndRights
    | .acceptParts => o.inspected && !o.assigned && !o.consumed
    | .assign => !o.consumed && !o.assigned
    | .finalize => o.externalGap == 0 && o.localGap == 0 && o.filesAndRights
    | _ => true

def issuedIn (s : State) (start stop : Nat) : Nat :=
  (s.drawn.filter (fun r => start ≤ r.1 && r.1 < stop)).map Prod.snd |>.sum

def nextCarry (s : State) (a : Action) (f : Review) : Nat :=
  match a, f.firstClose with
  | .observe, some first =>
    (s.carry + issuedIn s first (first + 1) - f.lastBudget) + issuedIn s (first + 1) f.period
  | _, _ => s.carry

def nextDraws (s : State) (a : Action) (m : Terms) (f : Review) : List (Nat × Nat) :=
  let issue := f.order.amount - f.order.juniorDraw
  if a == .release && m.productive && issue > 0 then (f.period, issue) :: s.drawn
  else if a == .observe && f.firstClose.isSome then s.drawn.filter (fun r => f.period ≤ r.1)
  else s.drawn

def slotAvailable (s : State) (m : Terms) (f : Review) : Bool :=
  let issue := f.order.amount - f.order.juniorDraw
  !m.productive || (f.period == f.assignedPeriod &&
    (issue == 0 || issuedIn s f.period (f.period + 1) + issue ≤ f.scheduled))

def releasable (s : State) (m : Terms) (x : Request) (f : Review) : Bool :=
  let c := f.claim
  s.stage == .working && canRelease s m x f && slotAvailable s m f && x.height ≤ c.deadline &&
    c.inWindow && !c.paid && !c.cancelled && (!c.objected || c.resolved) &&
    f.outside.backed && c.inspected && c.accepted && c.settlement.any (fun r => r.1 == .covered) &&
    f.order.amount > 0 && f.order.amount ≤ f.order.undrawn &&
    f.order.juniorDraw ≤ f.order.amount && f.order.juniorDraw ≤ f.order.juniorUndrawn &&
    f.order.amount - f.order.juniorDraw ≤ f.order.undrawn - f.order.juniorUndrawn

def ranksValid (m : Terms) (o : Order) : Bool :=
  o.junior < o.principal && o.protection ≤ o.principal - o.junior &&
  o.juniorOpen ≤ o.outstanding && o.juniorUndrawn ≤ o.undrawn &&
  o.juniorLoss ≤ o.unpaidLoss && o.juniorOpen + o.juniorUndrawn + o.juniorLoss ≤ o.junior &&
  (m.productive || o.junior == 0)

def civicBalanced (s : State) (m : Terms) (f : Review) : Bool :=
  s.service == f.serviceBefore &&
  match f.civicPayment with
  | .none => f.civicAfter == s.civicEscrow
  | .lock n | .investigation n .. => f.civicAfter == s.civicEscrow + n && f.civicAfter < 2^64
  | .pay who n | .refund who n => who != m.custody && f.civicAfter + n == s.civicEscrow
  | .advance who n =>
    who != m.custody && f.civicAfter + n == s.civicEscrow && !f.incomingBlocked 0

def bindingAllowed (w : World State) (b : Binding) : Bool :=
  let count := w.fam.references b.account
  b.before == b.after || ((b.after ≤ b.before || b.protocol || w.ledger.account b.account) &&
    b.before ≤ count && count - b.before + b.after < 2^64)

def referencesAfter (s : State) (f : Review) (who : AccountId) : Nat :=
  let count := s.references who
  match f.bindings.find? (fun b => b.account == who) with
  | none => count
  | some b => if b.before == b.after then count else count - b.before + b.after

def administrationReady (s : State) (m : Terms) : Bool :=
  s.administrator == some m.manager && !s.renewalRequired

def awardAllows (s : State) (m : Terms) (x : Request) (o : Order) (lock : Bool) : Bool :=
  m.priority.isNone || s.clearing.any (fun b =>
    b.mandate == m.id && x.height < b.expires && o.quoteUntil + 1 < b.expires &&
    o.contributions == 0 && o.junior == 0 &&
    b.rows.any (fun row => row.order == x.business && row.title == o.title &&
      row.producer == o.producer && o.principal ≤ b.fill row &&
      (!lock || o.principal * b.lossBp ≤ o.protection * 10000)))

def sealAllowed (s : State) (m : Terms) (x : Request) (f : Review) : Bool :=
  let b := f.batch
  !s.seals.contains b.policy && s.clearing.all (fun old => old.mandate != b.mandate) &&
  b.rows.all (fun r => b.fill r == 0 || (r.order != m.facility &&
    !f.occupiedOrders.contains r.order && !f.occupiedTitles.contains r.title)) &&
  b.valid m x.height

/-- Once the last legal reservation height passes, even a still-valid
quotation cannot strand a subscription. Temporary quota limits are irrelevant. -/
def reservationExpired (s : State) (m : Terms) (x : Request) (f : Review) : Bool :=
  let o := f.order
  f.terminated || m.sequence ≤ s.extinguishedThrough || s.head != m.id || !f.admits ||
    x.height > o.firstEarliest || x.height > o.titleUntil ||
    (s.stage == .selected && x.height > o.validUntil) ||
    (m.priority.isSome && s.clearing.any (fun b => b.mandate == m.id && b.expires ≤ x.height))

def stepAllowed (s : State) (a : Action) (m : Terms) (x : Request) (f : Review) : Bool :=
  let o := f.order
  let answered := o.quotes ++ o.refusals
  let selected := o.quotes.contains o.provider && x.height ≤ o.validUntil && x.height ≤ o.titleUntil
  match a with
  | .createEconomicAttempt | .acceptOffice => false
  | .claimReserved => x.claimed > 0 && x.claimed ≤ s.payouts.due x.actor && !f.incomingBlocked 0
  | .fundAdministration => s.administrator.isNone || s.renewalRequired
  | .closeAdministration => f.noLiveOrders && !s.service && s.civicEscrow == 0 &&
      (x.height > m.expires || f.terminated ||
       (s.renewalRequired && s.administrator == some x.actor)) && s.administrator.isSome
  | .observe => nextCarry s a f < 2^64
  | .sealClearing => sealAllowed s m x f &&
      (!m.productive || !(f.batch.rows.any (fun r => f.batch.fill r != 0)) || f.guidanceReady)
  | .civic => s.administrator.isSome && civicBalanced s m f
  | .apply => s.stage == .absent && x.prior == 0 && administrationReady s m &&
      x.height < o.quoteUntil && o.quoteUntil < m.review && o.quoteUntil < o.titleUntil &&
      o.quoteUntil < o.firstEarliest && o.invited.length ≥ 2 && o.invited.length ≤ 8 &&
      o.invited.contains o.serviceProvider && awardAllows s m x o false
  | .quote | .refuse => s.stage == .quoting && !answered.contains x.actor &&
      x.height ≤ o.quoteUntil && (a == .refuse || o.validUntil > o.quoteUntil)
  | .choose => s.stage == .quoting && x.height > o.quoteUntil && answered.length ≥ 2 &&
      answered.contains o.serviceProvider && selected && x.height ≤ o.firstEarliest &&
      awardAllows s m x o false
  | .decline => s.stage == .quoting || (s.stage == .selected && !o.subscribed)
  | .approve => s.stage == .selected && !(o.approvals.contains x.actor) && selected &&
      x.height ≤ o.firstEarliest && awardAllows s m x o false
  | .subscribe => s.stage == .selected && !o.subscribed && f.titleFree && selected &&
      x.height ≤ o.firstEarliest && (approvers m o).all o.approvals.contains &&
      awardAllows s m x o true && (!m.productive || f.guidanceReady)
  | .reserve => s.stage == .selected && o.subscribed && selected &&
      x.height ≤ o.firstEarliest && awardAllows s m x o true && (!m.productive || f.guidanceReady)
  | .deposit => s.stage == .reserved && !startLapsed s m x o &&
      !s.contributors.contains x.actor && o.amount == o.dueFrom x.actor &&
      referencesAfter s f x.actor > 0
  | .start => s.stage == .reserved && !startLapsed s m x o &&
      o.schedule.all (fun d => s.contributors.contains d.payer) &&
      (o.contributions == 0 || f.outside.allUpfrontBacked)
  | .settlement => settlementAllowed s m x f
  | .inspect | .dispute => s.stage == .working
  | .reconcile => reconciliation s m x f
  | .resolve => s.stage == .working && f.claim.objected && !f.claim.resolved &&
      (!f.claim.accepted || f.claim.inspected)
  | .release => releasable s m x f
  | .expire =>
      if s.stage == .quoting || s.stage == .selected then reservationExpired s m x f
      else (s.stage == .reserved || s.stage == .working) && 0 < o.amount && o.amount ≤ o.undrawn &&
        f.outside.refundable &&
        (!(s.stage == .reserved && startLapsed s m x o && f.outside.allClear) ||
          o.amount == o.undrawn)
  | .repay => [.working, .current, .workout].contains s.stage &&
      o.amount > 0 && o.amount ≤ o.outstanding &&
      (o.amount ≤ o.outstanding - o.juniorOpen || o.undrawn == o.juniorUndrawn)
  | .payFee => s.stage == .current && o.outstanding == 0 && o.amount > 0
  | .waiveFee => s.stage == .current && o.outstanding == 0 && o.feeDue &&
      x.waived > 0 && x.waived == o.amount &&
      (x.height > m.expires || m.sequence ≤ s.extinguishedThrough)
  | .workout => s.stage == .current && o.outstanding > 0 && x.height > o.due &&
      (x.actor == m.manager || x.height > m.expires || m.sequence ≤ s.extinguishedThrough)
  | .writeOff => s.stage == .workout && o.amount == min o.protection (o.outstanding - o.juniorOpen)
  | .recover => s.stage == .impaired && f.matchingLoss && o.amount > 0 && o.amount ≤ o.unpaidLoss

/-- A finite shared mint allowance can disappear before the draw.
The loan's own authority remains independently bounded. -/
def needsMintability : Action → Bool
  | .apply | .sealClearing | .subscribe | .reserve | .deposit | .start => true
  | _ => false

/-- The registry is projected in account order, so membership represents
binary search of the sorted result. The proposer can be recused from voting. -/
def eligibleCitizens (s : State) (minimum : Nat) : List AccountId :=
  (s.citizens.filter fun row => row.owner == row.account && minimum ≤ row.amount).map
    CitizenBond.account

def checkProposer (s : State) (f : Review) : Bool :=
  (eligibleCitizens s f.minimumBond).contains f.proposer &&
    !(s.due.any fun id => s.economicProposer id == some f.proposer)

def admitted (w : World State) (a : Action) (m : Terms) (x : Request) (f : Review) : Bool :=
  let s := w.fam
  m.facility == x.facility && m.id == x.mandate && x.prior < 2^64 - 1 &&
  if governanceAction a then
    x.business == x.facility && m.network == x.network && f.checkedMotion && officesChecked s m f &&
    if a == .createEconomicAttempt then
      m.sequence == x.prior + 1 && f.qualified && x.operation == f.anonymousAttemptId &&
        (f.anonymousAdmission && checkProposer s f) && !(s.attempts.contains (x.operation, x.attempt)) &&
        (requiredAcceptances s m f).all (approved s f none)
    else
      f.ballotsBind && x.prior == 0 && x.operation == f.motion &&
        (requiredAcceptances s m f).contains x.actor && (s.acceptances x.operation x.actor).isNone
  else
    x.operation != 0 && x.business != 0 && f.retained && m.network == x.network &&
    s.journal.length < 2^64 - 1 && (completion a f || s.completionPath) && x.prior == s.revision &&
    f.currentEvidence && f.validBooks && f.globalBalance && m.scale ≤ maxScale &&
    s.administration + s.civicEscrow + s.payouts.total ≤ s.custody &&
    w.ledger.spec m.asset == some ⟨some m.scale⟩ &&
    (!m.productive || f.networkXor) && f.assetPolicy &&
    ((a != .start && a != .release) || !f.incomingBlocked 0) &&
    (!m.productive || !needsMintability a || f.infiniteMintability) &&
    (f.bindings.map Binding.account).Nodup && f.bindings.all (bindingAllowed w) &&
    ((x.business == x.facility) == facilityAction a) &&
    (facilityAction a || (ranksValid m f.order && f.order.validContributors m)) &&
    (!facilityAction a || (s.head == m.id && (completion a f ||
      (f.admits && (a == .fundAdministration || administrationReady s m))))) &&
    (!needsCurrent a || (s.head == m.id && f.admits)) &&
    stepAllowed s a m x f

def refund (who : AccountId) (q : Nat) : List Cash :=
  if q == 0 then [] else [.refund who q]

def payment (who : AccountId) (q : Nat) : List Cash :=
  if q == 0 then [] else [.pay who q]

def collect (m : Terms) (o : Order) (senior : Nat) : List Cash :=
  let n := if m.productive then min senior o.amount else 0
  (if n == 0 then [] else [.retire n]) ++ payment o.provider (o.amount - n)

def draw (m : Terms) (o : Order) : List Cash :=
  let recipient := if m.priority.isNone then o.supplier else o.producer
  if m.productive then
    let n := o.amount - o.juniorDraw
    payment recipient o.juniorDraw ++ (if n == 0 then [] else [.issue recipient n])
  else [.pay recipient o.amount]

/-- Ordered refund of just the amounts actually debited, only when the last
uncommitted claim expires before Start. No refund reverses a supplier payment. -/
def contributionRefunds (s : State) (o : Order) : List Cash :=
  if s.stage == .reserved && o.amount == o.undrawn then
    (o.schedule.filter (fun d => s.contributors.contains d.payer)).map
      (fun d => .refund d.payer d.amount)
  else []

def legs (s : State) (a : Action) (m : Terms) (f : Review) : List Cash :=
  let o := f.order
  let stake := refund o.provider o.refundableStake
  match a with
  | .fundAdministration =>
    match s.administrator with
    | none => [.lock o.amount]
    | some owner =>
      if owner == m.manager then [] else [.lock o.amount, .refund owner o.amount]
  | .deposit => [.lock o.amount]
  | .closeAdministration => [.refund (s.administrator.getD m.manager) s.administration]
  | .subscribe =>
    let deposit := o.protection + if m.productive then o.junior else o.principal
    if deposit == 0 then [] else [.lock deposit]
  | .start => payment o.supplier o.contributions
  | .release => draw m o
  | .expire =>
    let early := s.stage == .quoting || s.stage == .selected
    let unused := if m.productive then o.junior else o.principal
    let returned := if early then (if o.subscribed then o.protection + unused else 0)
      else o.providerRefund
    refund o.provider returned ++ contributionRefunds s o ++ (if early then [] else stake)
  | .repay => .lock o.amount :: (collect m o (o.outstanding - o.juniorOpen) ++ stake)
  | .recover => .lock o.amount :: (collect m o (o.unpaidLoss - o.juniorLoss) ++ stake)
  | .payFee => [.lock o.amount, .pay o.provider o.amount]
  | .writeOff => collect m o o.amount ++ stake
  | .civic => match f.civicPayment with
    | .none => []
    | .lock n | .investigation n .. => [.lock n]
    | .pay to n | .advance to n => [.pay to n]
    | .refund to n => [.refund to n]
  | _ => []

/-- Reserve the entire blocked leg for the same account. Supplier payments
at start or release and an owner's own claim are compulsory transfers. -/
def income : Action → Bool
  | .repay | .payFee | .writeOff | .recover | .civic => true
  | _ => false

def route (a : Action) (blocked : Bool) : Cash → Cash
  | .refund who n => if blocked && n != 0 then .reserved who n else .refund who n
  | .pay who n =>
    if income a && blocked && n != 0 then .reserved who n
    else .pay who n
  | leg => leg

/-- Classification of the issuer policy for one subject. Loading policy,
resolving aliases and evaluating an existing active manifest are host inputs. -/
inductive IssuerCheck where
  | permitted | denied | failed

/-- Only a denial specific to the beneficiary is a successful observation of
a receiving limit. None stops execution before a routing decision. -/
def issuerBlocked : IssuerCheck → IssuerCheck → Option Bool
  | .permitted, .permitted => some false
  | .permitted, .denied => some true
  | _, _ => none

theorem issuer_reserve_iff (vault owner : IssuerCheck) :
    issuerBlocked vault owner = some true ↔ vault = .permitted ∧ owner = .denied := by
  cases vault <;> cases owner <;> simp [issuerBlocked]

theorem issuer_preserves_payee (vault owner : IssuerCheck) (who : AccountId)
    (n : Nat) (positive : n ≠ 0) (held : issuerBlocked vault owner = some true) :
    vault = .permitted ∧ owner = .denied ∧
      route .repay true (.pay who n) = .reserved who n ∧
      route .expire true (.refund who n) = .reserved who n := by
  obtain ⟨source, beneficiary⟩ := (issuer_reserve_iff vault owner).mp held
  simp [source, beneficiary, route, income, positive]

def routeAll (a : Action) (blocked : Nat → Bool) : Nat → List Cash → List Cash
  | _, [] => []
  | i, leg :: tail => route a (blocked i) leg :: routeAll a blocked (i + 1) tail

def cash (s : State) (a : Action) (m : Terms) (x : Request) (f : Review) : List Cash :=
  if a == .claimReserved then [.pay x.actor x.claimed]
  else if a == .civic && f.civicPayment.isAdvance then legs s a m f
  else routeAll a f.incomingBlocked 0 (legs s a m f)

def credits : List Cash → Credits
  | [] => []
  | .reserved who n :: tail => (who, n) :: credits tail
  | _ :: tail => credits tail

def payoutsAfter (s : State) (a : Action) (m : Terms) (x : Request) (f : Review) : Payouts :=
  let p := s.payouts
  let added := credits (cash s a m x f)
  if a == .claimReserved then p.take x.actor x.claimed
  else if a == .civic then { p with civic := added ++ p.civic }
  else { p with financial := added ++ p.financial }

theorem compulsory_payment (who : AccountId) (n : Nat) (blocked : Bool) :
    route .start blocked (.pay who n) = .pay who n ∧
    route .release blocked (.pay who n) = .pay who n ∧
    route .claimReserved blocked (.pay who n) = .pay who n := by
  simp [route, income]

/-- C2 counts an advance only when the invited person actually receives it.
Unlike earned pay, a blocked advance cannot become a later claim. -/
theorem advance_mandatory (s : State) (m : Terms) (x : Request) (f : Review)
    (who : AccountId) (n : Nat) (advance : f.civicPayment = .advance who n) :
    cash s .civic m x f = [.pay who n] ∧
    (f.incomingBlocked 0 = true → stepAllowed s .civic m x f = false) := by
  constructor
  · simp [cash, legs, advance, CivicPayment.isAdvance]
  · intro blocked
    simp [stepAllowed, civicBalanced, advance, blocked]

theorem credit_exact (s a m x f) (regular : a ≠ .claimReserved) (who : AccountId) :
    let added := credits (cash s a m x f)
    let p := payoutsAfter s a m x f
    p.total = s.payouts.total + pooled added ∧
    p.due who = s.payouts.due who + owned who added := by
  by_cases civic : a = .civic <;>
    simp [payoutsAfter, Payouts.total, Payouts.due, regular, civic, pooled_append, owned_append] <;>
    omega

def accountCash : List Cash → Nat → Option Nat
  | [], b => if b < 2^64 then some b else none
  | .lock q :: cs, b => if b + q < 2^128 then accountCash cs (b + q) else none
  | .pay _ q :: cs, b | .refund _ q :: cs, b | .retire q :: cs, b =>
    if q ≤ b then accountCash cs (b - q) else none
  | .issue _ _ :: cs, b | .reserved _ _ :: cs, b => accountCash cs b

/-- An accepted fee occupies space in the sum of earned and pending fees.
When the payee can receive it, even a full vault can pass that amount onward.
A blocked payment still needs space in the committed balance. -/
theorem fee_capacity_at_payment (vault earned pending fee : Nat) (provider : AccountId)
    (balance : vault < 2^64) (room : earned + pending < 2^64) (reserved : fee ≤ pending) :
    earned + fee + (pending - fee) = earned + pending ∧
    earned + fee < 2^64 ∧
    accountCash [.lock fee, .pay provider fee] vault = some vault := by
  have scratch : vault + fee < 2^128 := by omega
  have funded : fee ≤ vault + fee := by omega
  exact ⟨by omega, by omega, by simp [accountCash, scratch, funded, balance]⟩

/-- Widening the temporary balance does not allow an oversized final balance. -/
theorem unpaired_deposit_overflow (vault deposit : Nat) (h : 2^64 ≤ vault + deposit) :
    accountCash [.lock deposit] vault = none := by
  simp [accountCash, Nat.not_lt.mpr h]

def administrationAfter (s : State) (a : Action) (f : Review) : Nat :=
  match a with
  | .fundAdministration => f.order.amount
  | .closeAdministration => 0
  | _ => s.administration

def civicAfter (s : State) (a : Action) (f : Review) : Nat :=
  if a == .civic then f.civicAfter else s.civicEscrow

/-- The civic argument includes escrow and private credits. Public custody
must still cover both administration and outstanding financial credits. -/
def financialCustody (cash civic required : Nat) : Option Nat :=
  if civic ≤ cash ∧ required ≤ cash - civic then some (cash - civic) else none

theorem insufficient_financial_custody (cash civic admin : Nat)
    (short : cash < civic + admin) :
    financialCustody cash civic admin = none := by
  unfold financialCustody
  split <;> first | rfl | omega

/-- Every balanced civic leg preserves this particular observation, even
across two different financial receipts. This makes no assertion about
information available from transaction history or other observations. -/
theorem civic_financial_custody (s : State) (m : Terms) (x : Request) (f : Review) (b : Nat)
    (valid : civicBalanced s m f = true)
    (paid : accountCash (cash s .civic m x f) s.custody = some b) :
    financialCustody b (f.civicAfter + pooled (payoutsAfter s .civic m x f).civic)
      (s.administration + pooled s.payouts.financial) =
      financialCustody s.custody (s.civicEscrow + pooled s.payouts.civic)
        (s.administration + pooled s.payouts.financial) := by
  cases pay : f.civicPayment
  case' pay who n => by_cases zero : n = 0
  case' refund who n => by_cases zero : n = 0
  all_goals
    cases blocked : f.incomingBlocked 0 <;>
      simp [civicBalanced, payoutsAfter, cash, CivicPayment.isAdvance, legs, routeAll, route,
        income, credits, pooled, accountCash, *] at valid paid ⊢ <;>
      unfold financialCustody <;> split <;> split <;> first | rfl | congr 1 <;> omega

def movements (m : Terms) (x : Request) (leg : Cash) : List LedgerEvent :=
  let key := fun who => AssetKey.mk who m.asset .global
  let units := fun n => n * 10 ^ (maxScale - m.scale)
  match leg with
  | .lock n => if n == 0 then [] else [.move (key x.actor) (key m.custody) (units n)]
  | .pay to n | .refund to n => if n == 0 then [] else [.move (key m.custody) (key to) (units n)]
  | .issue to n => [.mint (key to) (units n)]
  | .retire n => [.burn (key m.custody) (units n)]
  | .reserved .. => []

def movementCharges (f : Review) (leg : Cash) (i : Nat) : List Charge :=
  match leg with
  | .reserved .. => []
  | _ => f.charges i

theorem reserved_is_not_paid (m : Terms) (x : Request) (f : Review) (who : AccountId) (n i : Nat) :
    movements m x (.reserved who n) = [] ∧ movementCharges f (.reserved who n) i = [] :=
  ⟨rfl, rfl⟩

def events (w : World State) (a : Action) (m : Terms) (x : Request) (f : Review) :
    List LedgerEvent :=
  let cs := cash w.fam a m x f
  if cs.isEmpty then [] else
    (if w.ledger.account m.custody then [] else [.account m.custody true]) ++
    cs.zipIdx.flatMap (fun (leg, i) =>
      (movementCharges f leg i).map (fun c => .move c.src c.dst c.amount) ++ movements m x leg)

def nextStage (t : Stage) (a : Action) (o : Order) : Stage :=
  let discharge := if o.feeDue then Stage.current else Stage.closed
  match a with
  | .apply => .quoting
  | .choose => .selected
  | .decline | .payFee | .waiveFee => .closed
  | .reserve => .reserved
  | .start => .working
  | .release => if o.amount == o.undrawn then .current else .working
  | .expire =>
      if t == .quoting || t == .selected then .closed
      else if o.amount != o.undrawn then t
      else if o.outstanding == 0 then .closed else .current
  | .repay => if o.amount == o.outstanding && o.undrawn == 0 then discharge else t
  | .workout => .workout
  | .writeOff => if o.amount == o.outstanding then .closed else .impaired
  | .recover => if o.amount == o.unpaidLoss then .closed else .impaired
  | _ => t

def journalEntry (s : State) (a : Action) (m : Terms) (x : Request) (f : Review) : Entry :=
  ⟨s.head, a, x, cash s a m x f, if a == .civic then some f.observation else none⟩

/-- The per-mandate index applies the difference between two facility
balances on either side of exactly one order, in checked minor units. -/
def originMovement (balance before after : Nat) : Option Nat :=
  if before ≤ after then
    if balance + (after - before) < 2^64 then some (balance + (after - before)) else none
  else if before - after ≤ balance then some (balance - (before - after)) else none

/-- Changing one original mandate cannot appropriate the portion of any
account attributed to other orders, civic escrow or administration. -/
theorem origin_preserves_others {balance before after posted : Nat}
    (part : balance ≤ before) (bounded : before < 2^64)
    (h : originMovement balance before after = some posted) :
    posted ≤ after ∧ posted < 2^64 ∧ after - posted = before - balance := by
  unfold originMovement at h
  split at h <;> split at h <;> simp at h <;> omega

theorem original_cash_required {balance before after : Nat}
    (short : balance + after < before) :
    originMovement balance before after = none := by
  simp [originMovement, show ¬before ≤ after by omega, show ¬before - after ≤ balance by omega]

def originAfter (s : State) (a : Action) (balance reserved : Nat) : Option Nat :=
  if facilityAction a then some s.originCustody
  else originMovement s.originCustody (s.custody - s.payouts.total) (balance - reserved)

/-- Creation stores a fresh nonterminal attempt. The authenticated actor
has already been matched to the motion's proposer. -/
def recordProposal (s : State) (x : Request) : State :=
  { s with
    attempts := (x.operation, x.attempt) :: s.attempts
    due := x.operation :: s.due
    economicProposer := fun id => if id == x.operation then some x.actor else s.economicProposer id }

def publish (s : State) (a : Action) (m : Terms) (x : Request) (f : Review) (b : Nat) : State :=
  if governanceAction a then
    if a == .createEconomicAttempt then
      recordProposal s x
    else { s with acceptances := recordAcceptance s x f }
  else
    { s with
      receipts := x.operation :: s.receipts
      titles := if a == .settlement && f.outside.registration then f.outside.title :: s.titles
        else s.titles
      journal := journalEntry s a m x f :: s.journal
      clearing := if a == .sealClearing then some f.batch else s.clearing
      seals := if a == .sealClearing then f.batch.policy :: s.seals else s.seals
      contributors := if a == .deposit then x.actor :: s.contributors else s.contributors
      drawn := nextDraws s a m f
      carry := nextCarry s a f
      revision := x.prior + 1
      stage := nextStage s.stage a f.order
      custody := b
      payouts := payoutsAfter s a m x f
      originCustody := (originAfter s a b (payoutsAfter s a m x f).total).getD s.originCustody
      administration := administrationAfter s a f
      administrator := if a == .fundAdministration then some m.manager
        else if a == .closeAdministration then none else s.administrator
      renewalRequired := if a == .fundAdministration || a == .closeAdministration then false
        else s.renewalRequired
      civicEscrow := civicAfter s a f
      service := if a == .civic then f.serviceAfter else s.service
      references := referencesAfter s f
      records := f.nextRecords }

def bounds (a : Action) (m : Terms) : Effects :=
  let cash := [Action.fundAdministration, .closeAdministration, .subscribe, .deposit, .start,
    .release, .expire, .repay, .payFee, .writeOff, .recover, .civic, .claimReserved].contains a
  { fam := true
    registers := cash
    moves := cash
    mints := m.productive && a == .release
    burns := m.productive && [.repay, .writeOff, .recover].contains a }

/-- Every possible leg is within the action's effect class, regardless of admission. -/
def permits (c : Effects) (leg : Cash) : Bool :=
  c.registers && c.moves && match leg with
  | .issue .. => c.mints
  | .retire .. => c.burns
  | _ => true

theorem contribution_refunds_permitted (s o m) :
    (contributionRefunds s o).all (permits (bounds .expire m)) = true := by
  apply List.all_eq_true.mpr
  intro leg h
  unfold contributionRefunds at h
  split at h
  · obtain ⟨d, _, rfl⟩ := List.mem_map.mp h
    rfl
  · contradiction

theorem legs_permitted (s a m f) : (legs s a m f).all (permits (bounds a m)) = true := by
  cases a <;> simp only [legs, List.all_nil, List.all_cons, List.all_append, contribution_refunds_permitted]
  all_goals
    cases hp : m.productive <;> simp [bounds, permits, collect, draw, refund, payment, hp]
  all_goals repeat' first | split | simp_all

theorem route_permitted (a blocked cs i c) :
    (routeAll a blocked i cs).all (permits c) = cs.all (permits c) := by
  induction cs generalizing i with
  | nil => rfl
  | cons leg cs ih =>
    have same : permits c (route a (blocked i) leg) = permits c leg := by
      cases leg <;> simp only [route] <;> first | rfl | split <;> rfl
    simp [routeAll, same, ih]

theorem cash_permitted (s a m x f) : (cash s a m x f).all (permits (bounds a m)) = true := by
  unfold cash
  split
  · rename_i h
    rw [beq_iff_eq.mp h]
    rfl
  · split
    · exact legs_permitted s a m f
    · rw [route_permitted]
      exact legs_permitted s a m f

theorem event_policy (w a m x f) : (events w a m x f).all (bounds a m).allows = true := by
  let cs := cash w.fam a m x f
  let c := bounds a m
  have each : ∀ leg ∈ cs, permits c leg = true := List.all_eq_true.mp (cash_permitted ..)
  unfold events
  dsimp only
  split
  · rfl
  rename_i nonempty
  obtain ⟨leg, hleg⟩ := List.exists_mem_of_ne_nil cs (List.isEmpty_eq_false_iff.mp
    (Bool.eq_false_iff.mpr nonempty))
  have hp := each leg hleg
  simp only [permits, Bool.and_eq_true] at hp
  have move := hp.1.2
  have register := hp.1.1
  simp only [List.all_append, Bool.and_eq_true]
  constructor
  · split
    · rfl
    · exact Bool.and_eq_true_iff.mpr ⟨register, rfl⟩
  · rw [List.all_eq_true]
    intro event he
    obtain ⟨⟨leg, i⟩, hi, he⟩ := List.mem_flatMap.mp he
    have allowed := each leg (List.mem_iff_getElem?.mpr ⟨i, List.mk_mem_zipIdx_iff_getElem?.mp hi⟩)
    rcases List.mem_append.mp he with fee | cash
    · obtain ⟨fee, _, rfl⟩ := List.mem_map.mp fee
      exact move
    · cases leg <;> simp only [movements] at cash
      all_goals
        try split at cash
        all_goals simp at cash
        all_goals subst event
        all_goals first | exact move | exact (Bool.and_eq_true_iff.mp allowed).2

/-- After every debit and the final width check, cash must still cover
administration, civic escrow and every open payout simultaneously. -/
def balance (s : State) (a : Action) (m : Terms) (x : Request) (f : Review) : Option Nat :=
  if governanceAction a then some s.custody else
  match accountCash (cash s a m x f) s.custody with
  | none => none
  | some b =>
    if administrationAfter s a f + civicAfter s a f + (payoutsAfter s a m x f).total ≤ b then
      some b
    else none

def gates (w : World State) (a : Action) (m : Terms) (x : Request) (f : Review) : Bool :=
  w.fam.storage && w.fam.handler && w.fam.globalRoot && (f.canonical && dispatchable w.fam a x f) &&
  authorized a m x f && admitted w a m x f &&
  (governanceAction a || !w.fam.receipts.contains x.operation)

def vault (l : Ledger) (m : Terms) : Nat :=
  l.amount ⟨m.custody, m.asset, .global⟩

/-- Count the full book, including civic funds, in ledger units. Any balance in
excess of the opening book must still be present after the last movement. -/
def reconciled (w : World State) (a : Action) (m : Terms) (b reserved : Nat) (l : Ledger) : Bool :=
  let unit := 10 ^ (maxScale - m.scale)
  let opening := w.fam.custody * unit
  governanceAction a ||
    ((originAfter w.fam a b reserved).isSome && opening ≤ vault w.ledger m &&
        vault l m == vault w.ledger m - opening + b * unit)

def settle (check : Ledger → Bool) : List LedgerEvent → State → Prog State Unit
  | [], s => .view fun w => if check w.ledger then setFam s else .fail .arithmetic
  | e :: es, s => .ledger e (settle check es s)

theorem settle_ok (check : Ledger → Bool) (es : List LedgerEvent) (s : State) (w w' : World State) :
    (settle check es s).run w = .ok ((), w') ↔
      ∃ l, (replay es w.ledger = .ok l ∧ check l) ∧ w' = { w with ledger := l, fam := s } := by
  induction es generalizing w with
  | nil =>
    cases h : check w.ledger <;> simp [settle, Prog.run, replay, h, and_assoc]
    exact eq_comm
  | cons e es ih =>
    simp only [settle, Prog.run, replay]
    cases e.apply w.ledger with
    | error => simp
    | ok l => exact ih { w with ledger := l }

theorem settle_within (check : Ledger → Bool) (es : List LedgerEvent) (s : State) (c : Effects)
    (hf : c.fam = true) (he : es.all c.allows = true) : (settle check es s).Within c := by
  induction es with
  | nil =>
    intro w
    dsimp only
    split
    · exact Prog.Within.setFam hf s
    · trivial
  | cons e es ih =>
    obtain ⟨h, hs⟩ := Bool.and_eq_true_iff.mp he
    exact ⟨h, ih hs⟩

def exec (a : Action) (m : Terms) (x : Request) (host : Host) : Prog State Unit :=
  .view fun w =>
    let f := host w a m x
    let es := events w a m x f
    if gates w a m x f then
      match balance w.fam a m x f with
      | none => .fail .arithmetic
      | some b => settle (reconciled w a m b (payoutsAfter w.fam a m x f).total)
          es (publish w.fam a m x f b)
    else .fail .unauthorized

def Accepted (a : Action) (m : Terms) (x : Request) (host : Host) (w w' : World State) : Prop :=
  let f := host w a m x
  let es := events w a m x f
  gates w a m x f = true ∧
    ∃ b l, balance w.fam a m x f = some b ∧
      (replay es w.ledger = .ok l ∧ reconciled w a m b (payoutsAfter w.fam a m x f).total l) ∧
      w' = { w with ledger := l, fam := publish w.fam a m x f b }

theorem ok_iff (a m x host w w') :
    (exec a m x host).run w = .ok ((), w') ↔ Accepted a m x host w w' := by
  simp only [exec, Prog.run, Accepted]
  cases hg : gates w a m x (host w a m x) with
  | false => simp [Prog.run]
  | true => cases balance w.fam a m x (host w a m x) <;> simp [Prog.run, settle_ok]

theorem within (a m x host) : (exec a m x host).Within (bounds a m) := by
  unfold exec
  intro w
  dsimp only
  split
  · split
    · trivial
    · exact settle_within _ _ _ _ rfl (event_policy w a m x (host w a m x))
  · trivial

theorem authority {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w')) :
    w.fam.storage = true ∧ w.fam.handler = true ∧ w.fam.globalRoot = true ∧
    authorized a m x (host w a m x) = true := by
  have hg := ((ok_iff ..).1 h).1
  simp only [gates, Bool.and_eq_true] at hg
  exact ⟨hg.1.1.1.1.1.1, hg.1.1.1.1.1.2, hg.1.1.1.1.2, hg.1.1.2⟩

/-- The first restricted height is inclusive. Both the interface and implementation
must allow the step. Only AdmissionClosed permits an advance on an existing order. -/
theorem restriction_checked {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    {r : Runtime.Obligation.Restriction} (selected : r ∈ w.fam.restrictions)
    (active : r.start ≤ x.height) (blocking : r.level ≠ .deprecated) :
    let f := host w a m x
    r.level ≠ .disabled ∧ f.live = true ∧ f.bookPresent = true ∧
      (completion a f = true ∨
        (r.level = .closed ∧ continuesOrder a = true ∧ f.orderPresent = true)) := by
  have hg := ((ok_iff ..).1 h).1
  simp only [gates, Bool.and_eq_true] at hg
  have allow := List.all_eq_true.mp hg.1.1.1.2.2 r selected
  cases level : r.level <;>
    simp [level, runsUnder, Nat.not_lt.mpr active, obligationStep] at allow blocking ⊢ <;> grind

theorem funded_conserves {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (funded : m.productive = false) : w'.ledger.supply = w.ledger.supply :=
  (within a m x host).supply_eq (by simp [bounds, funded]) (by simp [bounds, funded]) rfl h

theorem custody_surplus_preserved {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (regular : governanceAction a = false) :
    let unit := 10 ^ (maxScale - m.scale)
    ∃ surplus, vault w.ledger m = surplus + w.fam.custody * unit ∧
      vault w'.ledger m = surplus + w'.fam.custody * unit := by
  obtain ⟨_, b, l, _, ⟨_, checked⟩, rfl⟩ := (ok_iff ..).1 h
  simp [reconciled, -governanceAction, regular] at checked
  simp only [publish, regular, Bool.false_eq_true, if_false]
  exact ⟨_, (Nat.sub_add_cancel checked.1.2).symm, checked.2⟩

/-- An order changes its original mandate's custody by the change in the
facility's custody net of reserved payouts. A newly retained leg has therefore
left the order even though it has not left the facility's account. -/
theorem order_cash_isolated {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (regular : governanceAction a = false) (order : facilityAction a = false)
    (part : w.fam.originCustody ≤ w.fam.custody - w.fam.payouts.total)
    (bounded : w.fam.custody < 2^64) :
    w'.fam.originCustody ≤ w'.fam.custody - w'.fam.payouts.total ∧ w'.fam.originCustody < 2^64 ∧
      w'.fam.custody - w'.fam.payouts.total - w'.fam.originCustody =
        w.fam.custody - w.fam.payouts.total - w.fam.originCustody := by
  obtain ⟨_, b, l, _, ⟨_, checked⟩, rfl⟩ := (ok_iff ..).1 h
  simp [reconciled, -governanceAction, regular, originAfter, order] at checked
  cases hm : originMovement w.fam.originCustody (w.fam.custody - w.fam.payouts.total)
      (b - (payoutsAfter w.fam a m x (host w a m x)).total) with
  | none => simp [hm] at checked
  | some posted =>
    simpa [publish, -governanceAction, regular, originAfter, order, hm] using
      origin_preserves_others part (by omega) hm

theorem cash_accounted {s a m x f b} (ok : balance s a m x f = some b)
    (regular : governanceAction a = false) :
    accountCash (cash s a m x f) s.custody = some b ∧
      administrationAfter s a f + civicAfter s a f + (payoutsAfter s a m x f).total ≤ b := by
  cases hc : accountCash (cash s a m x f) s.custody with
  | none => simp [balance, -governanceAction, regular, hc] at ok
  | some n =>
    simp only [balance, regular, Bool.false_eq_true, if_false, hc] at ok
    split at ok
    · cases ok
      exact ⟨rfl, by assumption⟩
    · contradiction

private theorem single_payment {n before after who}
    (paid : accountCash [.pay who n] before = some after) : after + n = before := by
  simp only [accountCash] at paid
  split at paid
  · split at paid
    · cases paid
      omega
    · contradiction
  · contradiction

/-- The only possible payment is the signer's own credit, under the normal
receiving checks. Exactly the same amount leaves the account, the aggregate
reserve and that owner's debt. No mandate balance or other account is debited. -/
theorem collection_checked {m x host w w'}
    (h : (exec .claimReserved m x host).run w = .ok ((), w')) :
    let f := host w .claimReserved m x
    x.claimed > 0 ∧ x.claimed ≤ w.fam.payouts.due x.actor ∧ f.incomingBlocked 0 = false ∧
      cash w.fam .claimReserved m x f = [.pay x.actor x.claimed] ∧
      w'.fam.custody + x.claimed = w.fam.custody ∧
      w'.fam.payouts.total + x.claimed = w.fam.payouts.total ∧
      w'.fam.payouts.due x.actor + x.claimed = w.fam.payouts.due x.actor ∧
      w'.fam.originCustody = w.fam.originCustody ∧
      ∀ who, who ≠ x.actor → w'.fam.payouts.due who = w.fam.payouts.due who := by
  obtain ⟨hg, b, _, hb, _, rfl⟩ := (ok_iff ..).1 h
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have step := ha.2.2
  simp only [stepAllowed, Bool.and_eq_true, decide_eq_true_eq, Bool.not_eq_true'] at step
  have debit := payout_debit w.fam.payouts x.actor x.claimed step.1.2
  have paid : accountCash [.pay x.actor x.claimed] w.fam.custody = some b :=
    (cash_accounted hb (by decide)).1
  exact ⟨step.1.1, step.1.2, step.2, rfl, single_payment paid, debit.1, debit.2.1, rfl,
    fun who diff => payout_other w.fam.payouts x.actor who x.claimed diff⟩

/-- Even on productive terms, collection only transfers existing cash. -/
theorem collection_supply {m x host w w'}
    (h : (exec .claimReserved m x host).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply :=
  (within .claimReserved m x host).supply_eq (by simp [bounds]) (by simp [bounds]) rfl h

theorem full_collection {m x host w w'}
    (h : (exec .claimReserved m x host).run w = .ok ((), w'))
    (allDue : x.claimed = w.fam.payouts.due x.actor)
    {next : Request} {m' host' w''} (same : next.actor = x.actor) :
    (exec .claimReserved m' next host').run w' ≠ .ok ((), w'') := by
  intro again
  have debit := (collection_checked h).2.2.2.2.2.2.1
  have positive := (collection_checked again).1
  have covered := (collection_checked again).2.1
  rw [same] at covered
  omega

/-- A fee either passes through the vault or stays there against an equal
debt to the payee. It cannot consume locked protection or fund a new order. -/
theorem paid_fee_preserves_custody {m x host w w'}
    (h : (exec .payFee m x host).run w = .ok ((), w')) :
    w'.fam.custody + w.fam.payouts.total = w.fam.custody + w'.fam.payouts.total := by
  obtain ⟨_, b, _, hb, _, rfl⟩ := (ok_iff ..).1 h
  let f := host w .payFee m x
  have paid : accountCash (cash w.fam .payFee m x f) w.fam.custody = some b :=
    (cash_accounted hb (by decide)).1
  change b + w.fam.payouts.total =
    w.fam.custody + (payoutsAfter w.fam .payFee m x f).total
  rw [(credit_exact w.fam .payFee m x f (by decide) x.actor).1]
  by_cases zero : f.order.amount = 0 <;> cases blocked : f.incomingBlocked 1 <;>
    simp [cash, legs, routeAll, route, income, zero, blocked, accountCash, credits, pooled] at paid ⊢
  all_goals
    repeat' split at paid
    all_goals first | contradiction | omega | cases paid <;> omega

/-- Only the original payee can surrender the exact remaining fee after
expiry or permanent extinguishment. Neither principal nor fee income moves. -/
theorem waiver_checked {m x host w w'}
    (h : (exec .waiveFee m x host).run w = .ok ((), w')) :
    let o := (host w .waiveFee m x).order
    x.actor = o.provider ∧ o.outstanding = 0 ∧ o.feeDue = true ∧
      0 < x.waived ∧ x.waived = o.amount ∧
      (m.expires < x.height ∨ m.sequence ≤ w.fam.extinguishedThrough) ∧
      w'.ledger = w.ledger ∧ w'.fam.stage = .closed := by
  have signer : x.actor = (host w .waiveFee m x).order.provider :=
    beq_iff_eq.mp (authority h).2.2.2
  obtain ⟨hg, _, _, _, ⟨hr, _⟩, rfl⟩ := (ok_iff ..).1 h
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have hs := ha.2.2
  simp only [stepAllowed, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq, decide_eq_true_eq] at hs
  simp [events, cash, routeAll, legs, replay] at hr
  exact ⟨signer, hs.1.1.1.1.2, hs.1.1.1.2, hs.1.1.2, hs.1.2, hs.2, by simp [hr], rfl⟩

theorem receipt_once {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (regular : governanceAction a = false) :
    x.operation ∉ w.fam.receipts ∧ w'.fam.receipts = x.operation :: w.fam.receipts ∧
      w'.fam.revision = x.prior + 1 := by
  obtain ⟨hg, b, l, _, _, rfl⟩ := (ok_iff ..).1 h
  have fresh := (Bool.and_eq_true_iff.mp hg).2
  simp [-governanceAction, regular] at fresh
  simp [publish, -governanceAction, regular, fresh]

/-- Restoring from the previous ordinal must reproduce this exact ordered, signer-bound
transfer list. A changed actor, active mandate, or leg yields a different journal. -/
theorem journal_step {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (regular : governanceAction a = false) :
    w'.fam.journal = journalEntry w.fam a m x (host w a m x) :: w.fam.journal ∧
      w'.fam.administration + w'.fam.civicEscrow + w'.fam.payouts.total ≤ w'.fam.custody := by
  obtain ⟨_, b, _, hb, _, rfl⟩ := (ok_iff ..).1 h
  simp only [publish, regular, Bool.false_eq_true, if_false, true_and]
  exact (cash_accounted hb regular).2

/-- A pending claim alone suffices to keep the facility's currency live,
even when the originating order, administrator and civic docket have closed. -/
theorem payout_keeps_custody {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (regular : governanceAction a = false) (owner : AccountId) (debt : 0 < w'.fam.payouts.due owner) :
    0 < w'.fam.custody := by
  have covered := (journal_step h regular).2
  have hf := (ownership_partition owner w'.fam.payouts.financial).1
  have hc := (ownership_partition owner w'.fam.payouts.civic).1
  unfold Payouts.due at debt
  unfold Payouts.total at covered
  omega

/-- A valid issuer refusal for the second leg of a fee payment is reported
by the host. A successful posting increases the original provider's debt by
the whole fee. No lookup failure or vault refusal is such an observation. -/
theorem issuer_holds_fee {m x host w w' vault owner}
    (h : (exec .payFee m x host).run w = .ok ((), w'))
    (held : issuerBlocked vault owner = some true)
    (observed : issuerBlocked vault owner = some true →
      (host w .payFee m x).incomingBlocked 1 = true)
    (positive : (host w .payFee m x).order.amount ≠ 0) :
    let o := (host w .payFee m x).order
    vault = .permitted ∧ owner = .denied ∧
      w'.fam.payouts.due o.provider = w.fam.payouts.due o.provider + o.amount := by
  obtain ⟨source, beneficiary⟩ := (issuer_reserve_iff vault owner).mp held
  refine ⟨source, beneficiary, ?_⟩
  obtain ⟨_, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  have regular : governanceAction .payFee = false := by decide
  simp only [publish, regular, Bool.false_eq_true, if_false]
  rw [(credit_exact w.fam .payFee m x (host w .payFee m x) (by decide)
    (host w .payFee m x).order.provider).2]
  simp [cash, legs, routeAll, route, income, positive, observed held, credits, owned]

/-- Progress on another order or administrative closure cannot erase the
owner's earlier credit. Only a collection can reduce the balance. -/
theorem debt_retained {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (other : a ≠ .claimReserved) (owner : AccountId) :
    w.fam.payouts.due owner ≤ w'.fam.payouts.due owner := by
  obtain ⟨_, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  cases prep : governanceAction a with
  | true =>
    simp only [publish, prep, if_true]
    split <;> exact Nat.le_refl _
  | false =>
    simp only [publish, prep, Bool.false_eq_true, if_false]
    rw [(credit_exact w.fam a m x (host w a m x) other owner).2]
    exact Nat.le_add_right _ _

/-- A successful civic operation preserves the published financial balance
under the same projection used for heads and non-civic receipts. -/
theorem civic_preserves_financial_balance {m x host w w'}
    (h : (exec .civic m x host).run w = .ok ((), w')) :
    financialCustody w'.fam.custody (w'.fam.civicEscrow + pooled w'.fam.payouts.civic)
      (w'.fam.administration + pooled w'.fam.payouts.financial) =
      financialCustody w.fam.custody (w.fam.civicEscrow + pooled w.fam.payouts.civic)
        (w.fam.administration + pooled w.fam.payouts.financial) := by
  obtain ⟨hg, b, _, hb, _, rfl⟩ := (ok_iff ..).1 h
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have step := ha.2.2
  simp only [stepAllowed, Bool.and_eq_true] at step
  exact civic_financial_custody w.fam m x _ b step.2 (cash_accounted hb (by decide)).1

theorem proposal_only {m x host w w'}
    (h : (exec .createEconomicAttempt m x host).run w = .ok ((), w')) :
    w'.fam = recordProposal w.fam x ∧
      w'.ledger = w.ledger := by
  obtain ⟨_, _, _, _, ⟨hr, _⟩, rfl⟩ := (ok_iff ..).1 h
  simp [events, cash, routeAll, legs, replay] at hr
  simp [publish, hr]

/-- A signature grants no power. In particular the ledger, live loans,
origin totals, issuance and anonymous attempts are unchanged. -/
theorem office_only {m x host w w'}
    (h : (exec .acceptOffice m x host).run w = .ok ((), w')) :
    w'.fam = { w.fam with
      acceptances := recordAcceptance w.fam x (host w .acceptOffice m x) } ∧
      w'.ledger = w.ledger := by
  obtain ⟨_, _, _, _, ⟨hr, _⟩, rfl⟩ := (ok_iff ..).1 h
  simp [events, cash, routeAll, legs, replay] at hr
  simp [publish, hr]

theorem office_checked {m x host w w'}
    (h : (exec .acceptOffice m x host).run w = .ok ((), w')) :
    let f := host w .acceptOffice m x
    (m.facility = x.facility ∧ m.id = x.mandate ∧ x.business = x.facility ∧
      m.network = x.network ∧ f.checkedMotion = true ∧ officesChecked w.fam m f = true) ∧
    (f.ballotsBind = true ∧ x.prior = 0 ∧ x.operation = f.motion ∧
      x.actor ∈ requiredAcceptances w.fam m f ∧ w.fam.acceptances x.operation x.actor = none) := by
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp [admitted] at ha
  exact ⟨⟨ha.1.1.1, ha.1.1.2, ha.2.1.1.1.1, ha.2.1.1.1.2, ha.2.1.1.2, ha.2.1.2⟩,
    ha.2.2.1.1.1.1, ha.2.2.1.1.1.2, ha.2.2.1.1.2, ha.2.2.1.2, ha.2.2.2⟩

/-- Distinct signers share a motion key without sharing the acceptance slot.
No subsequent signature for the same motion and signer can overwrite it. -/
theorem acceptance_immutable {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    {motion who row} (existsRow : w.fam.acceptances motion who = some row) :
    w'.fam.acceptances motion who = some row := by
  by_cases accepting : a = .acceptOffice
  · subst a
    rw [(office_only h).1]
    simp only [recordAcceptance]
    split
    · next same =>
      rw [same.1, same.2, (office_checked h).2.2.2.2.2] at existsRow
      contradiction
    · exact existsRow
  · obtain ⟨_, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
    cases a <;> simp [publish, recordProposal, existsRow] at accepting ⊢

theorem no_duplicate_acceptance {m x host w w'}
    (h : (exec .acceptOffice m x host).run w = .ok ((), w')) {m' x' host' w''}
    (same : x'.operation = x.operation) (signer : x'.actor = x.actor) :
    (exec .acceptOffice m' x' host').run w' ≠ .ok ((), w'') := by
  intro again
  have missing := (office_checked again).2.2.2.2.2
  simp [(office_only h).1, recordAcceptance, same, signer] at missing

theorem proposal_approved {m x host w w'}
    (h : (exec .createEconomicAttempt m x host).run w = .ok ((), w')) :
    let f := host w .createEconomicAttempt m x
    f.qualified = true ∧ officesChecked w.fam m f = true ∧
    ∀ who ∈ requiredAcceptances w.fam m f, approved w.fam f none who = true := by
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, beq_self_eq_true, if_true, Bool.and_eq_true] at ha
  exact ⟨ha.2.2.1.1.1.1.2, ha.2.1.2, List.all_eq_true.mp ha.2.2.2⟩

theorem eligible_iff {s minimum who} :
    who ∈ eligibleCitizens s minimum ↔
      ∃ row ∈ s.citizens, row.account = who ∧ row.owner = who ∧ minimum ≤ row.amount := by
  simp only [eligibleCitizens, List.mem_map, List.mem_filter, Bool.and_eq_true,
    beq_iff_eq, decide_eq_true_eq]
  grind

theorem check_proposer_iff (s : State) (f : Review) :
    checkProposer s f = true ↔
      f.proposer ∈ eligibleCitizens s f.minimumBond ∧
      ∀ id ∈ s.due, s.economicProposer id ≠ some f.proposer := by
  simp [checkProposer]

/-- The signed proposer owns a qualifying bond in the prestate and has
no open economic attempt anywhere, even under a different mandate. -/
theorem proposer_checked {m x host w w'}
    (h : (exec .createEconomicAttempt m x host).run w = .ok ((), w')) :
    let f := host w .createEconomicAttempt m x
    x.actor = f.proposer ∧
    (∃ row ∈ w.fam.citizens, row.account = x.actor ∧ row.owner = x.actor ∧
      f.minimumBond ≤ row.amount) ∧
    ∀ id ∈ w.fam.due, w.fam.economicProposer id ≠ some x.actor := by
  have signed := (authority h).2.2.2
  simp only [authorized, Bool.and_eq_true, beq_iff_eq] at signed
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, beq_self_eq_true, if_true, Bool.and_eq_true] at ha
  have checked := (check_proposer_iff ..).1 ha.2.2.1.1.2.2
  exact ⟨signed.1, by rw [signed.1]; exact eligible_iff.mp checked.1,
    by rw [signed.1]; exact checked.2⟩

/-- Even a fresh ID and a different host review cannot admit another
motion by the same signer while the first is still due. -/
theorem no_second_proposal {m x host w w' m' x' host' w''}
    (h : (exec .createEconomicAttempt m x host).run w = .ok ((), w'))
    (same : x'.actor = x.actor) :
    (exec .createEconomicAttempt m' x' host').run w' ≠ .ok ((), w'') := by
  intro again
  have absent := (proposer_checked again).2.2 x.operation
  simp [(proposal_only h).1, recordProposal, same] at absent

theorem approval_timing {s f who height}
    (checked : approved s f (some height) who = true) :
    ∃ row, s.acceptances f.motion who = some row ∧ row.motion = f.motion ∧
      row.account = who ∧ row.timestamp ≤ f.timestamp ∧ row.height < height := by
  cases source : s.acceptances f.motion who with
  | none => simp [approved, source] at checked
  | some row =>
    simp [approved, source] at checked
    exact ⟨row, rfl, checked.1.1.1, checked.1.1.2, checked.1.2, checked.2⟩

theorem release_covered {m x host w w'} (h : (exec .release m x host).run w = .ok ((), w')) :
    releasable w.fam m x (host w .release m x) = true := by
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  exact ha.2.2

/-- A foreign party cannot be replaced by either local approver. The host
binds each authenticated role to this particular milestone's original terms. -/
theorem foreign_release_consent {m x host w w' who}
    (h : (exec .release m x host).run w = .ok ((), w'))
    (external : (host w .release m x).outside.enabled = true)
    (named : (host w .release m x).outside.foreign = some who) :
    let o := (host w .release m x).outside
    o.buyerConsent = true ∧ o.commonConsent = true ∧ o.foreignConsent = true ∧
      o.finalized = true ∧ o.cancelled = false := by
  have hr := release_covered h
  simp only [releasable, Outside.backed, Outside.consented, external, named,
    Option.isSome_some, Bool.or_true, Bool.not_true, Bool.false_or, Bool.true_and,
    Bool.and_eq_true, Bool.not_eq_true'] at hr
  grind

/-- Later transfers cannot revive an extinguished order's power to draw. -/
theorem no_revival {m x host w w'} (h : (exec .release m x host).run w = .ok ((), w')) :
    w.fam.extinguishedThrough < m.sequence ∧ x.height ≤ m.expires := by
  have hr := release_covered h
  simp only [releasable, canRelease, Bool.and_eq_true, decide_eq_true_eq] at hr
  exact ⟨by grind, by grind⟩

/-- Arrears recognition has no cash legs. The original custodian has standing
only after a sunset. A changed manager cannot inherit an earlier order. -/
theorem workout_after_due {m x host w w'}
    (h : (exec .workout m x host).run w = .ok ((), w')) :
    let f := host w .workout m x
    f.order.due < x.height ∧ f.order.outstanding > 0 ∧
      (x.actor = m.manager ∨ (x.actor = m.custodian ∧
        (m.expires < x.height ∨ m.sequence ≤ w.fam.extinguishedThrough))) ∧
      legs w.fam .workout m f = [] := by
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have hs := ha.2.2
  have actor := (authority h).2.2.2
  simp only [stepAllowed, authorized, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq,
    decide_eq_true_eq] at hs actor
  exact ⟨hs.1.2, hs.1.1.2, by grind, rfl⟩

theorem reconciliation_checked {m x host w w'}
    (h : (exec .reconcile m x host).run w = .ok ((), w')) :
    let f := host w .reconcile m x
    x.actor = (if f.claim.declared == .compensated then m.appeal else m.custodian) ∧
      reconciliation w.fam m x f = true := by
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  exact ⟨beq_iff_eq.mp (authority h).2.2.2, ha.2.2⟩

/-- Only a signed successful funding step can recommit the reserve for this head. -/
theorem administration_reauthorized {m x host w w'}
    (h : (exec .fundAdministration m x host).run w = .ok ((), w')) :
    x.actor = m.manager ∧ administrationReady w'.fam m = true ∧
      w'.fam.administration = (host w .fundAdministration m x).order.amount := by
  have signer : x.actor = m.manager := beq_iff_eq.mp (authority h).2.2.2
  obtain ⟨_, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  simp [publish, administrationAfter, administrationReady, signer]

/-- One deposit locks the signer's exact authorized amount, inserts a single
paid identity and retains that account for the lifetime of the order. -/
theorem deposit_checked {m x host w w'}
    (h : (exec .deposit m x host).run w = .ok ((), w')) :
    let f := host w .deposit m x
    x.actor ∉ w.fam.contributors ∧ legs w.fam .deposit m f = [.lock (f.order.dueFrom x.actor)] ∧
      w'.fam.contributors = x.actor :: w.fam.contributors ∧ w'.fam.references x.actor > 0 := by
  obtain ⟨hg, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have step := ha.2.2
  simp only [stepAllowed, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at step
  refine ⟨?_, ?_, ?_, ?_⟩
  · simpa using step.1.1.2
  · simp [legs, step.1.2]
  · simp [publish]
  · simpa [publish] using step.2

/-- Sealing fixes an auditor-certified, capped allocation without moving money. -/
theorem seal_checked {m x host w w'}
    (h : (exec .sealClearing m x host).run w = .ok ((), w')) :
    let b := (host w .sealClearing m x).batch
    x.actor = m.auditor ∧ b.policy ∉ w.fam.seals ∧
      (b.rows.map b.fill).sum ≤ b.backed ∧
      w'.fam.seals = b.policy :: w.fam.seals ∧ w'.ledger = w.ledger ∧
      (m.productive → b.rows.any (fun r => b.fill r != 0) →
        (host w .sealClearing m x).guidanceReady) := by
  have signer : x.actor = m.auditor := beq_iff_eq.mp (authority h).2.2.2
  obtain ⟨hg, _, _, _, ⟨hr, _⟩, rfl⟩ := (ok_iff ..).1 h
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have step := ha.2.2
  simp only [stepAllowed, sealAllowed, Bool.and_eq_true] at step
  have valid := step.1.2
  simp only [Clearing.valid, Bool.and_eq_true, decide_eq_true_eq] at valid
  simp [events, cash, routeAll, legs, replay] at hr
  refine ⟨signer, ?_, valid.2, ?_, ?_, ?_⟩
  · simpa using step.1.1.1.1
  · simp [publish]
  · simp [hr]
  · intro productive positive
    simpa [productive, positive] using step.2

/-- Neither a subscription nor a subsequent reservation can borrow the quota
from an outdated close. The second check occurs even when funds are held. -/
theorem fresh_risk_checked {a m x host w w'}
    (h : (exec a m x host).run w = .ok ((), w'))
    (kind : a = .subscribe ∨ a = .reserve) (productive : m.productive) :
    (host w a m x).guidanceReady := by
  obtain ⟨hg, _, _, _, _, _⟩ := (ok_iff ..).1 h
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  rcases kind with rfl | rfl <;>
    simp [admitted, stepAllowed, productive] at ha <;> exact ha.2.2.2

/-- Attestation alone has no effect on the monetary ledger. Its receipt persists. -/
theorem settlement_checked {m x host w w'}
    (h : (exec .settlement m x host).run w = .ok ((), w')) :
    let f := host w .settlement m x
    settlementAllowed w.fam m x f = true ∧ w'.ledger = w.ledger ∧
      w'.fam.titles = if f.outside.registration then f.outside.title :: w.fam.titles
        else w.fam.titles := by
  obtain ⟨hg, _, _, _, ⟨hr, _⟩, rfl⟩ := (ok_iff ..).1 h
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  simp [events, cash, routeAll, legs, replay] at hr
  refine ⟨ha.2.2, ?_, ?_⟩ <;> simp [publish, hr]

/-- Once a reserved order can no longer start, no new external pledge, consent
or assignment can keep it open. A custodian can still cancel an existing title. -/
theorem lapsed_settlement {m x host w w'}
    (h : (exec .settlement m x host).run w = .ok ((), w'))
    (reserved : w.fam.stage = .reserved)
    (lapsed : startLapsed w.fam m x (host w .settlement m x).order = true) :
    (host w .settlement m x).outside.change = .cancel ∧ x.actor = m.custodian := by
  have cancel : (host w .settlement m x).outside.change = .cancel := by
    by_cases other : (host w .settlement m x).outside.change = .cancel
    · exact other
    have allowed := (settlement_checked h).1
    simp [settlementAllowed, other, reserved, lapsed] at allowed
  exact ⟨cancel, by simpa [authorized, cancel] using (authority h).2.2.2⟩

/-- Once the last external hold clears, successful expiry of a lapsed reservation
must return every undrawn claim together, even before the first deadline. -/
theorem lapsed_refund {m x host w w'}
    (h : (exec .expire m x host).run w = .ok ((), w'))
    (reserved : w.fam.stage = .reserved)
    (lapsed : startLapsed w.fam m x (host w .expire m x).order = true)
    (clear : (host w .expire m x).outside.allClear = true) :
    (host w .expire m x).order.amount = (host w .expire m x).order.undrawn := by
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have step := ha.2.2
  simp [stepAllowed, reserved, lapsed, clear] at step
  exact step.2

theorem service_provider_heard {m x host w w'}
    (h : (exec .choose m x host).run w = .ok ((), w')) :
    let o := (host w .choose m x).order
    o.serviceProvider ∈ o.quotes ∨ o.serviceProvider ∈ o.refusals := by
  have hg := ((ok_iff ..).1 h).1
  have ha := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
  simp only [admitted, governanceAction, Bool.false_eq_true, if_false, Bool.and_eq_true] at ha
  have step := ha.2.2
  simp only [stepAllowed, Bool.and_eq_true, List.contains_iff_mem, List.mem_append] at step
  exact step.1.1.1.2

/-- A replay cannot re-enter the monetary path by changing signers, terms or branches. -/
theorem no_second_entry {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    (first : governanceAction a = false) {a' m' x' host' w''}
    (second : governanceAction a' = false) (same : x'.operation = x.operation) :
    (exec a' m' x' host').run w' ≠ .ok ((), w'') := by
  intro again
  have no := (receipt_once again second).1
  simp [same, (receipt_once h first).2.1] at no

theorem issuance_path {a m x host w w'} (h : (exec a m x host).run w = .ok ((), w'))
    {to q} (issued : LedgerEvent.mint to q ∈ (exec a m x host).trace w) :
    m.productive = true ∧ a = .release ∧ releasable w.fam m x (host w a m x) = true := by
  have hm := (within a m x host).trace_allows w _ issued
  simp only [Effects.allows, bounds, Bool.and_eq_true, beq_iff_eq] at hm
  obtain ⟨productive, rfl⟩ := hm
  exact ⟨productive, rfl, release_covered h⟩

theorem retirement_path {a m x host w src q}
    (retired : LedgerEvent.burn src q ∈ (exec a m x host).trace w) :
    m.productive = true ∧ (a = .repay ∨ a = .writeOff ∨ a = .recover) := by
  have hb := (within a m x host).trace_allows w _ retired
  simpa [Effects.allows, bounds] using hb

/-! Closed success witnesses and refusals. Actors and Global balance partitions are
distinct. The ledger pays nonzero amounts in whole units at scale zero. -/
namespace Example

def terms : Terms :=
  { facility := 1, id := 2, sequence := 1, network := 3, asset := ⟨1⟩, scale := 0,
    productive := false, custody := ⟨1⟩, manager := ⟨2⟩, publisher := ⟨3⟩, auditor := ⟨4⟩,
    appeal := ⟨5⟩, custodian := ⟨6⟩, starts := 1, review := 55, expires := 60, priority := none }

def exampleTerms (a : Action) : Terms :=
  if a == .sealClearing then { terms with priority := some 9 } else terms

def paid (id size : Nat) (running : Bool) : PaidRow :=
  ⟨id, 40 + id, ⟨7⟩, 100, running, size, size, 0, 0, 0, size, true⟩

def clearing (capacity : Nat) : Clearing :=
  ⟨2, 9, 100, 20, 51, capacity, 0, 1000, 10000,
    [paid 6 60 true, paid 7 100 false, paid 8 40 true]⟩

def order (a : Action) : Order :=
  { producer := ⟨7⟩, buyer := ⟨8⟩, inspector := ⟨9⟩, supplier := ⟨10⟩,
    invited := [⟨11⟩, ⟨12⟩, ⟨13⟩], provider := ⟨11⟩, serviceProvider := ⟨12⟩,
    quoteUntil := if [Action.apply, .quote, .refuse].contains a then 30 else 20,
    validUntil := 35, titleUntil := 60, title := 46,
    own := if a == .deposit || a == .start then 5 else 0, deposits := [],
    firstEarliest := if [Action.apply, .quote, .refuse].contains a then 31 else 30,
    firstDeadline := 50, due := 55,
    quotes := if [Action.apply, .quote, .refuse].contains a then [] else [⟨11⟩],
    refusals := if a == .apply then [] else [⟨12⟩],
    approvals := if a == .approve then [] else [⟨8⟩, ⟨10⟩, ⟨9⟩, ⟨4⟩, ⟨6⟩],
    subscribed := a == .reserve, principal := 20, protection := 5,
    junior := 0, juniorDraw := 0, juniorOpen := 0, juniorUndrawn := 0, juniorLoss := 0,
    outstanding := if a == .payFee || a == .waiveFee || a == .expire then 0 else 11,
    undrawn := if a == .release || a == .expire then 5 else 0,
    unpaidLoss := 6, amount := 5, refundableStake := 0,
    providerRefund := 5, feeDue := true }

def review (a : Action) : Review :=
  { canonical := true, anonymousAttemptId := 4, proposer := ⟨7⟩,
    recusals := [⟨2⟩, ⟨3⟩, ⟨4⟩, ⟨5⟩, ⟨6⟩, ⟨7⟩], motion := 77, checkedMotion := true,
    timestamp := 100, ballotsBind := true,
    minimumBond := 10, qualified := true, anonymousAdmission := true,
    live := true, bookPresent := true,
    orderPresent := !facilityAction a && a != .apply && !governanceAction a,
    retained := true, admits := true, guidanceReady := true, stopped := false, terminated := false,
    noLiveOrders := true, titleFree := true, occupiedOrders := [], occupiedTitles := [],
    currentEvidence := true, validBooks := true,
    matchingLoss := true, globalBalance := true, networkXor := true, infiniteMintability := true, assetPolicy := true,
    civicAuthority := true, civicCompletion := false, civicPayment := .lock 8, civicAfter := 8,
    serviceBefore := false, serviceAfter := true, bindings := [⟨⟨7⟩, 0, 1, false⟩],
    observation := ⟨none, none⟩,
    period := 3, assignedPeriod := 3, scheduled := 5, firstClose := none, lastBudget := 100,
    batch := clearing 50, order := order a, claim := ⟨true, false, false, a == .resolve, false, true, true, 50,
      if a == .release then some (.covered, 91) else none, .covered, 91⟩,
    outside := ⟨a == .settlement, .pledge, 20, 51, 98, 2, 0, true, true,
      false, none, false, false, true,
      false, false, false, true, true, 0, 0, false, false, true, true, true⟩,
    charges := fun _ => [], nextRecords := 7 }

def host : Host := fun _ a _ _ => review a

def actor : Action → AccountId
  | .acceptOffice | .fundAdministration | .reserve | .start | .release | .workout => terms.manager
  | .quote | .refuse | .subscribe | .waiveFee => ⟨11⟩
  | .approve => ⟨8⟩
  | .inspect => ⟨9⟩
  | .resolve => terms.appeal
  | .reconcile | .settlement => terms.custodian
  | .writeOff | .sealClearing => terms.auditor
  | .observe => terms.publisher
  | _ => ⟨7⟩

def stage : Action → Stage
  | .apply => .absent
  | .quote | .refuse | .decline | .choose => .quoting
  | .approve | .subscribe | .reserve => .selected
  | .start | .deposit => .reserved
  | .inspect | .resolve | .dispute | .reconcile | .release | .expire | .settlement => .working
  | .repay | .payFee | .waiveFee | .workout => .current
  | .writeOff => .workout
  | .recover => .impaired
  | _ => .facility

def input (a : Action) : Request :=
  { actor := actor a, facility := 1, mandate := 2,
    operation := if a == .acceptOffice then 77 else 4, attempt := 0,
    business := if stage a == .facility then 1 else 6,
    prior := if a == .apply || governanceAction a || a == .fundAdministration then 0 else 3,
    waived := if a == .waiveFee then 5 else 0,
    claimed := if a == .claimReserved then 5 else 0,
    height := if a == .closeAdministration || a == .waiveFee then 61 else if a == .workout then 56 else 25,
    network := 3 }

def ledger : Ledger :=
  { spec := fun d => if d == terms.asset then some ⟨some 0⟩ else none
    bal := fun k => if k.definition == terms.asset && k.scope == .global && k.account.id ≤ 12
      then some (100 * 10^28) else none
    supply := fun d => if d == terms.asset then 1300 * 10^28 else 0
    account := fun who => who.id ≤ 12 }

def world (a : Action) : World State :=
  { ledger, authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
    fam :=
      { storage := true, handler := true, globalRoot := true, restrictions := [], completionPath := true,
        head := 2, extinguishedThrough := 0, revision := (input a).prior, stage := stage a, custody := 100,
        originCustody := if a == .claimReserved then 85 else 95,
        payouts := if a == .claimReserved then
          { financial := [(⟨7⟩, 3), (⟨9⟩, 1)], civic := [(⟨7⟩, 6)] } else {},
        service := false, references := fun _ => 0,
        drawn := [], carry := 0,
        administration := if a == .fundAdministration then 0 else 5,
        administrator := if a == .fundAdministration then none else some terms.manager,
        renewalRequired := false, clearing := none, seals := [],
        contributors := if a == .start then [⟨7⟩] else [],
        acceptances := fun id who =>
          if a == .createEconomicAttempt && id == 77 && 2 ≤ who.id && who.id ≤ 6 then
            some ⟨id, who, 20, 100⟩ else none,
        citizens := [⟨⟨7⟩, ⟨7⟩, 10⟩], due := [], economicProposer := fun _ => none,
        civicEscrow := 0, receipts := [], titles := [], journal := [], attempts := [], records := 6 } }

theorem funded_examples (a : Action) :
    (exec a (exampleTerms a) (input a) host).succeeds (world a) = true := by
  cases a <;> decide +kernel

-- A mixed claim consumes three public and two civic credits. The independent
-- financial credit survives both the partial claim and a later full withdrawal.
example :
    let p := (world .claimReserved).fam.payouts
    let partialClaim := p.take ⟨7⟩ 5
    let full := partialClaim.take ⟨7⟩ 4
    p.total = 10 ∧ partialClaim.total = 5 ∧ pooled partialClaim.civic = 4 ∧
    partialClaim.due ⟨7⟩ = 4 ∧ full.total = 1 ∧ full.due ⟨7⟩ = 0 ∧ full.due ⟨9⟩ = 1 := by
  decide +kernel

example :
    let run := fun (owner : AccountId) (amount : Nat) (blocked : Bool) =>
      let x := { input .claimReserved with actor := owner, claimed := amount }
      let w := world .claimReserved
      let f : Host := fun _ a _ _ => { review a with incomingBlocked := fun _ => blocked }
      (exec .claimReserved terms x f).succeeds
        { w with fam := { w.fam with restrictions := [⟨.completionOnly, 25⟩] } }
    run ⟨7⟩ 9 false = true ∧ run ⟨7⟩ 10 false = false ∧ run ⟨7⟩ 0 false = false ∧
      run ⟨8⟩ 1 false = false ∧ run ⟨7⟩ 1 true = false := by decide +kernel

-- A blocked income leg can discharge a fee. A blocked supplier's start or
-- draw cannot advance as if the supplier had been paid.
example :
    let blocked : Host := fun _ a _ _ => { review a with incomingBlocked := fun _ => true }
    let run := fun a => (exec a terms (input a) blocked).succeeds (world a)
    run .payFee = true ∧ run .expire = true ∧ run .start = false ∧ run .release = false := by
  decide +kernel

-- An existing order may still advance when admission closes. Neither a missing
-- book nor a different live facility confers an exception for new work.
example :
    let run := fun a (rs : List Runtime.Obligation.Restriction) =>
      let w := world a
      (exec a (exampleTerms a) (input a) host).succeeds
        { w with fam := { w.fam with restrictions := rs } }
    let closed : Runtime.Obligation.Restriction := ⟨.closed, 25⟩
    let finish : Runtime.Obligation.Restriction := ⟨.completionOnly, 25⟩
    run .apply [⟨.closed, 26⟩] = true ∧ run .apply [closed] = false ∧
    run .fundAdministration [closed] = false ∧ run .createEconomicAttempt [closed] = false ∧
    run .acceptOffice [closed] = false ∧
    run .subscribe [closed] = true ∧ run .subscribe [closed, finish] = false ∧
    run .settlement [closed] = true ∧ run .settlement [finish] = false ∧
    run .waiveFee [finish] = true ∧ run .refuse [finish] = true ∧ run .release [finish] = true ∧
    run .repay [closed, finish] = true ∧ run .repay [finish, ⟨.disabled, 25⟩] = false := by
  decide +kernel

example :
    let s := { (world .subscribe).fam with restrictions := [⟨.closed, 25⟩] }
    let allows := fun f => dispatchable s .subscribe (input .subscribe) f
    let f := review .subscribe
    allows { f with orderPresent := false } = false ∧
    allows { f with bookPresent := false } = false ∧
    allows { f with live := false } = false := by decide +kernel

-- A missing inspection precludes an affirmative appeal. A refusal remains possible.
example :
    let f := review .resolve
    let resolve := fun yes => stepAllowed (world .resolve).fam .resolve terms (input .resolve)
      { f with claim := { f.claim with inspected := false, accepted := yes } }
    resolve true = false ∧ resolve false = true := by decide +kernel

-- Missing the first deadline releases every untouched claim together. A pending
-- external pledge can retain its own claim while another refund proceeds.
example :
    let f := review .start
    let expire := fun clear => stepAllowed (world .start).fam .expire terms
      { input .start with height := 51 }
      { f with order := { f.order with undrawn := 20, amount := 5 }
               outside := { f.outside with allClear := clear } }
    expire true = false ∧ expire false = true := by decide +kernel

-- An amendment or review cutoff can lapse Start before the first deadline.
-- Cancellation remains available after the claim deadline. A working order
-- continues under its own terms even if the active mandate has changed.
example :
    let m := { terms with review := 25 }
    let s := (world .start).fam
    let changed := { s with head := 3 }
    let f := review .settlement
    let before := input .settlement
    let after := { before with height := 26 }
    let cancel := { f with
      outside := { f.outside with change := .cancel, available := 51, expires := 52 } }
    let refund := fun book x n => stepAllowed book .expire m x
      { f with order := { f.order with undrawn := 20, amount := n } }
    stepAllowed s .start m before (review .start) = true ∧
    stepAllowed s .start m after (review .start) = false ∧
    stepAllowed changed .start m before (review .start) = false ∧
    settlementAllowed s m before f = true ∧ settlementAllowed s m after f = false ∧
    settlementAllowed changed m before f = false ∧
    settlementAllowed { changed with stage := .working } m after f = true ∧
    settlementAllowed changed m { after with height := 51 } cancel = true ∧
    refund s after 5 = false ∧ refund changed before 5 = false ∧
    refund s after 20 = true ∧ refund changed before 20 = true := by decide +kernel

def productive := { terms with productive := true }

example :
    let fixed : Host := fun _ a _ _ => { review a with infiniteMintability := false }
    let run := fun m a => (exec a m (input a) fixed).succeeds (world a)
    run productive .apply = false ∧ run productive .subscribe = false ∧
    run productive .reserve = false ∧ run productive .repay = true ∧
    run terms .apply = true ∧ run terms .reserve = true := by decide +kernel

-- Disputed prices stop fresh risk. A hired supplier retains an accepted
-- draw, the borrower can still repay, and funded business needs no quota.
example :
    let stale : Host := fun _ a _ _ => { review a with guidanceReady := false }
    let run := fun m a => (exec a m (input a) stale).succeeds (world a)
    run productive .subscribe = false ∧ run productive .reserve = false ∧
    run productive .release = true ∧ run productive .repay = true ∧
    run terms .subscribe = true ∧ run terms .reserve = true := by decide +kernel

-- At equality the manager may still reserve. Next height permits only a
-- refund, for the exact held amount in each funding mode.
example :
    let s := (world .reserve).fam
    let f := review .reserve
    let atLast := { input .reserve with height := 30 }
    let missed := { atLast with height := 31 }
    stepAllowed s .reserve terms atLast f = true ∧
      stepAllowed s .expire terms atLast f = false ∧
      stepAllowed s .reserve terms missed f = false ∧
      stepAllowed s .expire terms missed f = true ∧
      stepAllowed s .expire terms atLast { f with admits := false } = true ∧
      legs s .expire terms f = [.refund f.order.provider 25] ∧
      legs s .expire productive f = [.refund f.order.provider 5] := by
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

-- A fee is payable by the buyer even after intake closes. A supplier has
-- no authority to debit either principal payer.
example :
    let x := { input .payFee with actor := ⟨8⟩, height := 61 }
    (exec .payFee terms x host).succeeds (world .payFee) = true ∧
    (exec .payFee terms { x with actor := ⟨10⟩ } host).succeeds (world .payFee) = false :=
  by decide +kernel

-- I18. Four boats each cover 50. A missing boat blocks Start. A partial
-- escrow refund follows the schedule even if the boats arrived out of order.
example :
    let o := { order .start with
      own := 200, principal := 800, amount := 800, undrawn := 800,
      deposits := [⟨⟨8⟩,50,false⟩, ⟨⟨14⟩,50,false⟩, ⟨⟨15⟩,50,false⟩, ⟨⟨16⟩,50,false⟩] }
    let f := { review .start with order := o }
    let s := { (world .start).fam with contributors := [⟨16⟩,⟨7⟩,⟨8⟩,⟨14⟩] }
    let ready := { s with contributors := ⟨15⟩ :: s.contributors }
    o.validContributors terms = true ∧ o.dueFrom ⟨8⟩ = 50 ∧ o.dueFrom ⟨9⟩ = 0 ∧
      stepAllowed s .start terms (input .start) f = false ∧
      stepAllowed ready .start terms (input .start) f = true ∧
      legs ready .start terms f = [.pay o.supplier 400] ∧
      contributionRefunds s o = [.refund ⟨7⟩ 200, .refund ⟨8⟩ 50, .refund ⟨14⟩ 50, .refund ⟨16⟩ 50] ∧
      contributionRefunds { s with stage := .working } o = [] := by
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

-- G03 working inputs, plant and running cost. The same deterministic order
-- governs indivisible residuals and excludes exhausted applications.
example :
    [500, 150, 50, 0].map (fun n => let b := clearing n; b.rows.map b.fill) =
      [[60,100,40], [60,50,40], [30,0,20], [0,0,0]] := by decide +kernel

example :
    let m := exampleTerms .sealClearing
    let s := { (world .reserve).fam with clearing := some (clearing 50) }
    let o := order .reserve
    awardAllows s m (input .reserve) o true = true ∧
    awardAllows s m (input .reserve) { o with protection := 1 } true = false ∧
    awardAllows s m (input .reserve) { o with principal := 31 } true = false ∧
    awardAllows s m (input .reserve) { o with own := 1 } false = false ∧
    draw m o = [.pay o.producer 5] ∧ draw terms o = [.pay o.supplier 5] := by
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

-- No duplicate external title, unilateral pledge, assigned offset or future invoice.
example :
    let s := (world .settlement).fam
    let f := review .settlement
    let check := fun o => settlementAllowed s terms (input .settlement) { f with outside := o }
    settlementAllowed { s with titles := [98] } terms (input .settlement) f = false ∧
    check { f.outside with commonConsent := false } = false ∧
    check { f.outside with buyerConsent := false } = false ∧
    check { f.outside with change := .acceptParts, inspected := true, assigned := true } = false ∧
    check { f.outside with funded := false } = false ∧
    check { f.outside with change := .finalize, localGap := 1 } = false ∧
    check { f.outside with change := .finalize, filesAndRights := false } = false := by
  decide +kernel

example : (exec .release productive (input .release)
    (fun _ a _ _ => { review a with outside := (review .settlement).outside })).succeeds
    (world .release) = false := by decide +kernel

example :
    let f := review .settlement
    let bill := { f.outside with imported := true, foreign := some ⟨26⟩, foreignRisk := true }
    let check := fun o => settlementAllowed (world .settlement).fam terms
      { input .settlement with actor := ⟨26⟩ } { f with outside := o }
    check bill = false ∧
    check { bill with foreign := none } = false ∧
    check { bill with change := .consent } = true ∧
    check { bill with change := .consent, sameTerms := false } = false ∧
    check { bill with foreignConsent := true, foreign := some terms.auditor } = false ∧
    check { bill with foreignConsent := true } = true := by decide +kernel

example :
    let f := review .sealClearing
    let check := fun g => sealAllowed (world .sealClearing).fam
      (exampleTerms .sealClearing) (input .sealClearing) g
    check { f with occupiedOrders := [6] } = false ∧
    check { f with occupiedTitles := [46] } = false ∧
    check { f with batch := { f.batch with expires := 27 } } = false ∧
    check { f with batch := { f.batch with expires := 28 } } = true ∧
    check { f with occupiedOrders := [6], occupiedTitles := [46], batch := { clearing 0 with expires := 27 } } = true := by decide +kernel

-- Zero-contribution orders cannot create custody via a zero-value leg.
example :
    let f := { review .start with order := { order .start with amount := 0, protection := 0, own := 0 } }
    legs (world .start).fam .start productive f = [] ∧
    legs (world .subscribe).fam .subscribe productive f = [] ∧
    legs (world .expire).fam .expire productive
      { f with order := { f.order with providerRefund := 0 } } = [] := by
  exact ⟨rfl, rfl, rfl⟩

-- A skipped quarter has no budget. A reservation alone contributes nothing to carry.
example :
    let s := { (world .observe).fam with drawn := [(1,95), (2,15), (3,7)], carry := 10 }
    let f := { review .observe with firstClose := some 1, scheduled := 1000 }
    nextCarry s .observe f = 20 ∧ nextDraws s .observe productive f = [(3,7)] ∧
    nextCarry s .observe { f with firstClose := none } = 10 := by decide +kernel

example :
    let x := { input .workout with actor := terms.custodian }
    let retired := { world .workout with fam :=
      { (world .workout).fam with extinguishedThrough := 1 } }
    (exec .workout terms x host).succeeds (world .workout) = false ∧
      (exec .workout terms { x with height := 55 } host).succeeds retired = false ∧
      (exec .workout terms x host).succeeds retired = true ∧
      (exec .workout terms { x with height := 61 } host).succeeds (world .workout) = true :=
  by decide +kernel

example : (exec .release productive (input .release) host).succeeds
    { world .release with fam := { (world .release).fam with drawn := [(3, 1)] } } = false :=
  by decide +kernel

/-- I10. Existing money and issue pay the same supplier. A collection of 3000
services only senior principal. A later recovery of 600 retires 240 first. -/
example :
    let o := { order .release with principal := 3600, amount := 3600, junior := 360, juniorDraw := 360 }
    draw productive o = [.pay ⟨10⟩ 360, .issue ⟨10⟩ 3240] ∧
    collect productive o 3240 = [.retire 3240, .pay ⟨11⟩ 360] ∧
    collect productive { o with amount := 3000 } 3240 = [.retire 3000] ∧
    collect productive { o with amount := 600 } 240 = [.retire 240, .pay ⟨11⟩ 360] := by
  exact ⟨rfl, rfl, rfl, rfl⟩

-- A junior return may not precede an undrawn senior installment.
example : (exec .repay productive (input .repay)
    (fun _ a _ _ => { review a with order :=
      { order a with outstanding := 5, undrawn := 1, junior := 1, juniorOpen := 1 } })).succeeds
    { world .repay with fam := { (world .repay).fam with stage := .working } } = false :=
  by decide +kernel

example : (exec .release productive (input .release) host).succeeds (world .release) = true ∧
    (exec .repay productive (input .repay) host).succeeds (world .repay) = true ∧
    (exec .writeOff productive (input .writeOff) host).succeeds (world .writeOff) = true ∧
    (exec .recover productive (input .recover) host).succeeds (world .recover) = true :=
  by decide +kernel

example : (exec .release productive (input .release)
    (fun _ a _ _ => { review a with claim := { (review a).claim with settlement := some (.pending, 91) } })).succeeds
    (world .release) = false := by decide +kernel

example : (exec .repay terms (input .repay) host).succeeds
    { world .repay with fam := { (world .repay).fam with receipts := [4] } } = false :=
  by decide +kernel

-- Execution uses the docket's unfunded cases. The caller cannot extend the
-- servicing exception to a full budget, an absent case or a zero payment.
example :
    let f := review .civic
    let eligible := fun amount pending free =>
      completion .civic { f with civicPayment := .investigation amount pending 30 free }
    eligible 30 1 0 = true ∧ eligible 20 1 10 = true ∧
    eligible 31 1 0 = false ∧ eligible 1 0 0 = false ∧ eligible 0 1 0 = false ∧
    eligible 1 1 30 = false := by decide +kernel

example : (exec .civic terms (input .civic)
    (fun _ a _ _ => { review a with civicAfter := 9 })).succeeds (world .civic) = false :=
  by decide +kernel

-- A zero-balance review or appeal still needs funded administration.
example : (exec .closeAdministration terms (input .closeAdministration) host).succeeds
    { world .closeAdministration with fam := { (world .closeAdministration).fam with service := true } }
    = false := by decide +kernel

example : (exec .civic terms (input .civic) host).succeeds
    { world .civic with fam := { (world .civic).fam with administrator := none } } = false :=
  by decide +kernel

-- A surviving reserve services old claims. Opening a new order needs renewed consent.
example : (exec .apply terms (input .apply) host).succeeds
    { world .apply with fam := { (world .apply).fam with renewalRequired := true } } = false :=
  by decide +kernel

example :
    let s := { (world .fundAdministration).fam with
      administrator := some ⟨8⟩, administration := 5, renewalRequired := true }
    let f := review .fundAdministration
    legs s .fundAdministration terms f = [.lock 5, .refund ⟨8⟩ 5] ∧
      legs { s with administrator := some terms.manager } .fundAdministration terms f = [] ∧
      stepAllowed s .closeAdministration terms
        { input .closeAdministration with actor := ⟨8⟩, height := 30 } f = true ∧
      stepAllowed s .closeAdministration terms
        { input .closeAdministration with actor := terms.manager, height := 30 } f = false := by
  exact ⟨rfl, rfl, rfl, rfl⟩

example : (exec .release productive (input .release) host).succeeds
    { world .release with fam := { (world .release).fam with extinguishedThrough := 1 } } = false :=
  by decide +kernel

example : (exec .apply terms (input .apply)
    (fun _ a _ _ => { review a with bindings := [⟨⟨17⟩, 0, 1, false⟩] })).succeeds
    (world .apply) = false := by decide +kernel

example : (exec .repay terms (input .repay)
    (fun _ a _ _ => { review a with bindings := [⟨⟨7⟩, 1, 0, false⟩] })).succeeds
    (world .repay) = false := by decide +kernel

example : (exec .fundAdministration terms (input .fundAdministration) host).succeeds
    { world .fundAdministration with fam := { (world .fundAdministration).fam with handler := false } }
      = false := by decide +kernel

example : (exec .createEconomicAttempt terms { input .createEconomicAttempt with actor := ⟨13⟩ }
    host).succeeds (world .createEconomicAttempt) = false := by decide +kernel

-- The host still admits the motion. Only an owner at or above the
-- minimum qualifies. The due scan skips unrelated and terminal rows.
example :
    let w := world .createEconomicAttempt
    let run := fun (s : State) =>
      (exec .createEconomicAttempt terms (input .createEconomicAttempt) host).succeeds
        { w with fam := s }
    let owner : Nat → Option AccountId := fun id =>
      if id == 1 then some ⟨7⟩ else if id == 2 then some ⟨8⟩ else none
    let retained := { w.fam with economicProposer := owner }
    run w.fam = true ∧ run { w.fam with citizens := [] } = false ∧
    run { w.fam with citizens := [⟨⟨7⟩, ⟨7⟩, 9⟩] } = false ∧
    run { w.fam with citizens := [⟨⟨7⟩, ⟨8⟩, 10⟩] } = false ∧
    run { retained with due := [2, 3] } = true ∧
    run { retained with due := [1, 2, 3] } = false := by decide +kernel

-- One acceptance covers a motion across its stages. It cannot authorize a
-- different round or be supplied after creation time or the start of review.
example :
    let w := world .createEconomicAttempt
    let f := review .createEconomicAttempt
    let run := fun (r : Review) (s : State) =>
      (exec .createEconomicAttempt terms (input .createEconomicAttempt) (fun _ _ _ _ => r)).succeeds
        { w with fam := s }
    run f w.fam = true ∧ run { f with motion := 78 } w.fam = false ∧
    run { f with timestamp := 99 } w.fam = false ∧
    run f { w.fam with acceptances := fun id who =>
      if who == terms.manager then none else w.fam.acceptances id who } = false ∧
    approved w.fam f (some 21) terms.manager = true ∧
    approved w.fam f (some 20) terms.manager = false := by decide +kernel

example :
    let w := world .acceptOffice
    let f := review .acceptOffice
    let x := input .acceptOffice
    let run := fun (r : Review) (op : Request) (s : State) =>
      (exec .acceptOffice terms op (fun _ _ _ _ => r)).succeeds { w with fam := s }
    run { f with ballotsBind := false } x w.fam = false ∧
    run { f with checkedMotion := false } x w.fam = false ∧
    run { f with recusals := f.recusals ++ [⟨8⟩] } x w.fam = false ∧
    run f { x with actor := f.proposer } w.fam = false ∧
    run f { x with prior := 1 } w.fam = false ∧
    run f { x with operation := 78 } w.fam = false ∧
    run f x { w.fam with acceptances := recordAcceptance w.fam x f } = false ∧
    run f { x with actor := terms.auditor }
      { w.fam with acceptances := recordAcceptance w.fam x f } = true := by decide +kernel

-- A role change or return after termination requires fresh consent. A
-- missing predecessor or authorization cannot be treated as a new grant.
example :
    let w := world .acceptOffice
    let m := { terms with sequence := 2, predecessor := some 1 }
    let prior := fun (roles : Offices) (ended : Option Bool) =>
      { w.fam with priorOffices := fun _ => some ⟨1, roles, ended⟩ }
    let switched := { terms with manager := terms.auditor, auditor := terms.manager }
    let run := fun (s : State) =>
      (exec .acceptOffice m (input .acceptOffice) host).succeeds { w with fam := s }
    run w.fam = false ∧ run (prior terms.offices none) = false ∧
    run (prior terms.offices (some false)) = false ∧
    run (prior switched.offices (some false)) = true ∧
    run (prior terms.offices (some true)) = true := by decide +kernel

-- A third provider cannot stand in for an unanswered invitation to the incumbent.
example : (exec .choose terms (input .choose)
    (fun _ a _ _ => { review a with order := { order a with refusals := [⟨13⟩] } })).succeeds
    (world .choose) = false := by decide +kernel

def declare (who : AccountId) (status : Finality) (h : Nat) (pending stopped : Bool)
    (proof : Nat) : Bool :=
  let x := { input .reconcile with actor := who, height := h }
  let c := { (review .reconcile).claim with
    declared := status, evidence := proof,
    settlement := if pending then some (.pending, 90) else none }
  (exec .reconcile terms x (fun _ a _ _ => { review a with claim := c, stopped })).succeeds
    (world .reconcile)

example :
    declare terms.appeal .compensated 50 true false 91 = true ∧
    declare terms.custodian .compensated 50 true false 91 = false ∧
    declare terms.appeal .compensated 50 false false 91 = false ∧
    declare terms.appeal .compensated 50 true false 90 = false ∧
    declare terms.custodian .expired 50 false false 91 = false ∧
    declare terms.custodian .expired 51 false false 91 = true ∧
    declare terms.custodian .pending 50 false false 91 = true ∧
    declare terms.custodian .pending 50 false true 91 = false ∧
    declare terms.custodian .pending 50 true false 91 = false ∧
    declare terms.custodian .pending 51 false false 91 = false ∧
    declare terms.custodian .covered 51 false false 91 = false ∧
    declare terms.custodian .covered 51 true true 91 = true := by decide +kernel

end Example

isi "iroha.governance.economics.execute.v1" where
  rust := [
    "crates/iroha_data_model/src/isi/producer_finance.rs::pub fn operation(",
    "crates/iroha_data_model/src/governance/economics/order.rs::pub enum ActionV1",
    "crates/iroha_data_model/src/governance/economics.rs::pub fn confirmed_order_priority(",
    "crates/iroha_data_model/src/governance/economics/guidance/market.rs::impl PaidCostV1",
    "crates/iroha_data_model/src/governance/economics/guidance/market.rs::pub fn allocate(",
    "crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs::impl PaidApplicationV1",
    "crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs::impl ClearingPolicyV1",
    "crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs::impl PaidBatchV1",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn clearing_key(",
    "crates/iroha_data_model/src/governance/economics/order.rs::impl CommitmentV1",
    "crates/iroha_data_model/src/governance/economics/order.rs::pub fn order_id(",
    "crates/iroha_data_model/src/governance/economics/order.rs::pub(super) fn check_order_id(",
    "crates/iroha_data_model/src/governance/economics.rs::pub struct LimitsV1",
    "crates/iroha_data_model/src/governance/economics.rs::impl MandateV1",
    "crates/iroha_data_model/src/governance/economics/authority.rs::impl AuthorizationV1",
    "crates/iroha_data_model/src/governance/economics/authority.rs::impl EconomicMotionV1",
    "crates/iroha_data_model/src/governance/economics/authority.rs::impl EconomicProposalV1",
    "crates/iroha_data_model/src/governance/economics/authority.rs::fn offices(",
    "crates/iroha_data_model/src/governance/anonymous_ballot/qualification.rs::pub const fn parliament_ballot_qualified_v1(",
    "crates/iroha_data_model/src/governance/economics/order.rs::pub struct ClaimV1",
    "crates/iroha_data_model/src/governance/economics/order.rs::pub struct CommitmentV1",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::impl SettlementTermsV1",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::pub enum SettlementRiskV1",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::pub enum SettlementChangeV1",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::impl SettlementActionV1",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::impl SettlementV1",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::impl Projection",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::impl Execute for ExecuteEconomicOperationV1",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub fn installed(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn storage_installed(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn request_frame<",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn has_completion(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn obligation_step(",
    "crates/iroha_core/src/runtime/obligations.rs::pub fn step(",
    "crates/iroha_core/src/runtime/obligations.rs::impl Step",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn blocking_restriction(",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn resolve(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn custody_balance(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(super) fn in_custody(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn encumbrances(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn encumbered_titles(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn check_seal_availability(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn is_live(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn completion(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn prepare(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn account_cash(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/payout.rs::impl Changes",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/payout.rs::pub(super) fn blocked(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn economic_payment_denied(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_subject_usage_policy(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_domain_binding_allows_asset(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_dataspace_binding_allows_asset(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/payout.rs::pub(super) fn balance(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn financial_totals(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub fn summary(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::fn bound(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::pub fn mandate_summary(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::fn movement(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::pub(super) fn post(",
    "crates/iroha_data_model/src/governance/economics/reads/mandate.rs::impl MandateSummaryV1",
    "crates/iroha_data_model/src/governance/economics/reads.rs::impl TotalsV1",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) fn apply_with_payouts(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(crate) struct OfficeAcceptanceV1",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::fn acceptance_key(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(crate) trait AuthorityRecords",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::impl AuthorityRecords for WorldTransaction",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::impl<W: WorldReadOnly> AuthorityRecords for Retained",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(super) fn accept(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(super) fn restore_acceptances(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) struct Entry",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) struct CivicInputs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::impl References",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) fn verify(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/restore.rs::fn replay(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/restore.rs::impl Reconciliation",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/restore.rs::fn receipt_at(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/restore.rs::fn reconcile_cut(",
    "crates/iroha_core/src/state.rs::fn validate_economic_custody(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::impl VerifiedMovement",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::impl Loan",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::impl Book",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn require_productive_mintability(",
    "crates/iroha_data_model/src/governance/economics/guidance/capital.rs::impl CapitalV1",
    "crates/iroha_data_model/src/governance/economics/guidance/capital.rs::impl ReserveStateV1",
    "crates/iroha_data_model/src/governance/economics/guidance/capital.rs::impl ReserveTermsV1",
    "crates/iroha_data_model/src/governance/economics/guidance/quota.rs::impl PathPolicyV1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_economic_movement(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::enum Cash",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(super) enum CashPurpose",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(super) enum Movement",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn ensure_custody_account(",
    "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::pub(crate) fn create_economic_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::fn create_attempt(",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn qualified(",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn admit(",
    "crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn check_proposer(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub fn economic_proposal(",
    "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn eligible_citizens(",
    "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn meets_citizenship_bond(",
    "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn store_attempt(",
    "crates/iroha_core/src/governance/economic_authority/offices.rs::pub(super) fn check(",
    "crates/iroha_core/src/governance/economic_authority/offices.rs::pub(super) fn check_recusals(",
    "crates/iroha_core/src/governance/economic_participation.rs::pub fn apply(",
    "crates/iroha_core/src/governance/economic_participation.rs::pub(crate) fn apply_with_filing_sponsor(",
    "crates/iroha_core/src/governance/economic_participation/petition.rs::pub(super) fn petition(",
    "crates/iroha_core/src/executor_execution_fee.rs::pub(crate) fn begin_execution_fee_meter(",
    "crates/iroha_core/src/executor_execution_fee.rs::pub(crate) fn admitted_fee_sponsor(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(crate) fn exclude_retained_bonds(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn any_bond_source(",
    "crates/iroha_core/src/governance/economic_participation/backing.rs::pub(super) fn exclude_references(",
    "crates/iroha_core/src/governance/economic_participation/backing.rs::fn refresh_references(",
    "crates/iroha_core/src/governance/economic_authority.rs::fn grant_policy(",
    "crates/iroha_core/src/governance/economic_authority.rs::fn live_terms(",
    "crates/iroha_core/src/governance/economic_participation/petition.rs::fn clocks(",
    "crates/iroha_core/src/governance/economic_participation/petition.rs::fn review_window(",
    "crates/iroha_core/src/governance/economic_participation/petition.rs::pub(crate) fn funds_pending_hearings(",
    "crates/iroha_core/src/governance/economic_participation/petition.rs::pub(super) fn unreserved_investigation_cash(",
    "crates/iroha_core/src/governance/economic_participation/backing.rs::fn can_hold(",
    "crates/iroha_core/src/governance/economic_participation/backing.rs::pub(super) fn bond_action(",
    "crates/iroha_core/src/governance/economic_participation/backing.rs::pub(super) fn replay_verified(",
    "crates/iroha_core/src/governance/economic_participation/service.rs::pub(super) fn service(",
    "crates/iroha_data_model/src/governance/economics/civic.rs::impl CivicPolicyV1",
    "crates/iroha_data_model/src/governance/economics/civic.rs::pub enum CivicActionV1",
    "crates/iroha_data_model/src/governance/economics/civic/petition.rs::impl PetitionStatusV1",
    "crates/iroha_core/src/governance/economic_participation/petition.rs::impl Case",
    "crates/iroha_data_model/src/governance/economics/civic/petition.rs::pub enum PetitionStepV1",
    "crates/iroha_core/src/governance/economic_participation.rs::pub fn outstanding_obligations(",
    "crates/iroha_core/src/governance/economic_participation/backing.rs::pub(crate) fn sync_pulse(",
    "crates/iroha_core/src/governance/economic_participation/backing.rs::pub(crate) fn replay_pulse(",
    "crates/iroha_core/src/governance/economic_participation.rs::pub fn escrow_balance("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority, restriction_checked, release_covered, no_revival, issuance_path, retirement_path,
    reconciliation_checked, settlement_checked, foreign_release_consent, administration_reauthorized, seal_checked, deposit_checked,
    service_provider_heard, lapsed_settlement, lapsed_refund, collection_checked,
    office_checked, proposal_approved, proposer_checked]
  conservation := [funded_conserves, custody_surplus_preserved, collection_supply]
  invariant := [proposal_only, no_second_proposal, office_only, acceptance_immutable, no_duplicate_acceptance,
    receipt_once, journal_step, no_second_entry, paid_fee_preserves_custody,
    civic_preserves_financial_balance, waiver_checked, order_cash_isolated, full_collection,
    issuer_holds_fee, payout_keeps_custody, debt_retained]
witness "iroha.governance.economics.execute.v1" := Example.funded_examples

/-- Each enum case registers its own specialized handler and closed, executable witness.
The enclosing catalog entry pins all shared preparation and movement helpers. -/
macro "economic_variant " label:str action:ident : command => do
  let decl := fun suffix => Lean.mkIdent (Lean.Name.mkSimple (label.getString ++ suffix))
  let handler := decl "Exec"
  let ok := decl "Accepted"
  let effect := decl "Within"
  let auth := decl "Authority"
  let supply := decl "Conserves"
  let success := decl "Succeeds"
  let k₁ := Lean.mkIdent `characterization
  let k₂ := Lean.mkIdent `effects
  let k₃ := Lean.mkIdent `authority
  let k₄ := Lean.mkIdent `conservation
  `(def $handler (m : Terms) (x : Request) (host : Host) : Prog State Unit := exec $action m x host

    theorem $ok (m x host w w') :
        ($handler m x host).run w = .ok ((), w') ↔ Accepted $action m x host w w' :=
      ok_iff $action m x host w w'

    theorem $effect (m x host) :
        ($handler m x host).Within (bounds $action m) := within $action m x host

    theorem $auth {m x host w w'} (h : ($handler m x host).run w = .ok ((), w')) :
        w.fam.storage = true ∧ w.fam.handler = true ∧ w.fam.globalRoot = true ∧
          authorized $action m x (host w $action m x) = true :=
      authority h

    theorem $supply {m x host w w'} (h : ($handler m x host).run w = .ok ((), w'))
        (funded : m.productive = false) : w'.ledger.supply = w.ledger.supply :=
      funded_conserves h funded

    theorem $success :
        ($handler (Example.exampleTerms $action) (Example.input $action) Example.host).succeeds (Example.world $action)
          = true := Example.funded_examples $action

    isi "iroha.governance.economics.execute.v1" / $label where
      rust := ["crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::impl Execute for ExecuteEconomicOperationV1",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn prepare(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs::pub(super) fn apply_with_payouts(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::impl Loan"]
      model := $handler
      $k₁ := [$ok]
      $k₂ := [$effect]
      $k₃ := [$auth]
      $k₄ := [$supply]
    witness "iroha.governance.economics.execute.v1" / $label := $success)

economic_variant "CreateEconomicAttempt" Action.createEconomicAttempt
economic_variant "FundAdministration" Action.fundAdministration
economic_variant "CloseAdministration" Action.closeAdministration
economic_variant "Apply" Action.apply
economic_variant "Quote" Action.quote
economic_variant "Refuse" Action.refuse
economic_variant "Choose" Action.choose
economic_variant "Decline" Action.decline
economic_variant "Approve" Action.approve
economic_variant "Subscribe" Action.subscribe
economic_variant "Reserve" Action.reserve
economic_variant "Deposit" Action.deposit
economic_variant "Start" Action.start
economic_variant "Inspect" Action.inspect
economic_variant "Dispute" Action.dispute
economic_variant "Resolve" Action.resolve
economic_variant "Reconcile" Action.reconcile
economic_variant "Release" Action.release
economic_variant "Expire" Action.expire
economic_variant "Repay" Action.repay
economic_variant "PayFee" Action.payFee
economic_variant "Workout" Action.workout
economic_variant "WriteOff" Action.writeOff
economic_variant "Recover" Action.recover
economic_variant "Observe" Action.observe
economic_variant "Civic" Action.civic
economic_variant "Settlement" Action.settlement
economic_variant "SealClearing" Action.sealClearing
economic_variant "WaiveFee" Action.waiveFee
economic_variant "ClaimReserved" Action.claimReserved
economic_variant "AcceptOffice" Action.acceptOffice

end Iroha.Isi.Governance.Economics
