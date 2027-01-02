import ParliamentUpgrade.Enactment

/-! Generated from the G3 Rust functions by scripts/formal/parliament_g3_refinement.py.
The runtime-upgrade projection retains the subject row, attempt verdict, receipt, and admission into this
block's custody. Host models fallible reads and storage calls on a single immutable input
world. The residual native admission, hashing, row-key fidelity, isolation/drop/commit of the
three mv maps, and framing of unrelated State fields are primitive contracts. Publication
models normal returns under exclusive ownership, including all explicit refusal paths.
The projected state omits block poisoning, other journals, event streams, and process unwind.
The SCCP branch has a separate projection of its proposal, certificate and effect guards.
The economic branch projects the qualification, authentication, constitutional clock
predecessor joins, draw exclusion, successor, accounting bounds and activation guards.
Board recovery and native SCCP and facility effects
are external observations on the same child. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn enact_at_ms(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn execution_is_due(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub fn is_recognized(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::fn validate_with(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::fn require_production_with(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub fn require_production(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn require_production(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn certificate_for_execution(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn expected_head(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::fn scheduled(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn admit(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn require_global(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn finish_execution(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn mark_enacted(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn mark_execution_failed(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn mark_superseded(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn enact(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass.rs::fn stored_attempt(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn store_attempt(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass.rs::fn store_pass_attempt(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn sccp_proposal<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/sccp.rs::pub(super) fn authenticate<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/sccp.rs::pub(super) fn enact(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance.rs::pub fn reserve_room(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance.rs::pub const fn uncovered(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn qualified(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn binds(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn ballots_bind(
-- Rust: crates/iroha_data_model/src/governance/economics/authority.rs::pub fn check_enrollment(
-- Rust: crates/iroha_data_model/src/governance/economics/authority.rs::pub fn validate(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::fn movement(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::fn bound(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::pub(super) fn post(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn loan_funding(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn require_activation(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn previous_stage(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn predecessor<
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub fn new(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const fn two_thirds(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub const fn assembly_people(
-- Rust: crates/iroha_data_model/src/governance/economics/roll.rs::pub fn check_present(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn attempt_of(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::fn taken<
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::fn roll_of<
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::fn assembly(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(crate) fn voters(
-- Rust: crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn ballots_needed(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::fn citizens_decided(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn repeatable(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::fn window_end(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn later_stage_in_time(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn retry_in_time(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn round_in_time(
-- Rust: crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(crate) fn slot_limit(
-- Rust: crates/iroha_data_model/src/governance/economics/authority.rs::pub const fn final_stage(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn administration_ready(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn fund_administration(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn successor(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn close_administration(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn admits(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/capital.rs::pub fn assess(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/quota.rs::pub fn quota(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn guidance_period(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/quota.rs::pub fn quarter_close(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/quota.rs::pub fn project_schedule(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::fn schedule(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance.rs::pub fn mul_ceil(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs::pub fn clear(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn seal_clearing(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn check_seal_availability(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn clearing_key(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn encumbered_titles(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn encumbrances(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn has_paid(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn retained(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn reservation_deadline(
-- Rust: crates/iroha_data_model/src/governance/economics/order.rs::pub fn review_at(
-- Rust: crates/iroha_data_model/src/governance/economics/order.rs::pub fn has_commissioning_window(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn draws_resolved(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn clearing_outcomes(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn check_award(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn requires_commissioning(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn reserve(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn discharge(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn can_release(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/economics.rs::pub(super) fn authenticate<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/economics.rs::pub(super) fn enact(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn of(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn require_result_profile(
-- Rust: crates/iroha_core/src/state.rs::pub fn apply(mut self: Box<Self>)
-- Rust: crates/iroha_core/src/state.rs::fn apply_prepared(self)
-- Rust: crates/iroha_core/src/state.rs::fn prepare_apply(
-- Rust: crates/iroha_core/src/state/governance_start.rs::pub(crate) fn publish_parliament_enactment(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn produce(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn with_prepared<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn apply(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass.rs::GovernancePassItemV1::EnactParliament { attempt, .. } => {

namespace ParliamentUpgrade.G3Rust

open ParliamentUpgrade.Enactment
open Iroha.Isi.Runtime (u64Max satAdd)
open Iroha.Isi.Runtime.ChangeSets (Record)

/-- Per-call host results allow each child allocation and admission to fail independently. -/
structure Host where
  preflightChild : Bool
  effectChild : Bool
  failureChild : Bool
  storedAttempt : Bool
  runtimeKind : Bool
  authorityReadable : Bool
  headReadable : Bool
  globalReadable : Bool
  digestAvailable : Bool
  markingAllowed : Bool
  preparedStorage : Bool
  receiptStorage : Bool
  /-- Preflight owners other than the two rechecked by World::apply. -/
  finalStateReady : Bool
  executionReady : Bool
  triggerReady : Bool
  /-- All possible incidental writes of a rejected or deferred native call in its private child. -/
  dirtyRow : Option Record

inductive NativeResult where
  | ok (record : Option Record)
  | rejected (dirty : Option Record)
  | deferred (dirty : Option Record)

/-- Observable World and the receipt added to this invocation's block custody, even on error. -/
structure Publication where
  success : Bool
  world : Rows
  admitted : Option Receipt

def rustClock (cert : Certificate) : Option Nat :=
  let sum := cert.closed.time + cert.delay
  if sum ≤ u64Max then some sum else none

def rustDue (cert : Certificate) (atPass : Anchor) : Option Unit := do
  let closed := cert.closed
  let deadline ← rustClock cert
  let follows := atPass.height > closed.height ||
    (atPass.height == closed.height && atPass.time == closed.time && atPass.position > closed.position)
  guard follows
  guard (!(atPass.time < deadline))
  pure ()

def rustRecognized (c : Context) (authorization plan : Nat) : Bool :=
  (authorization == c.ownerAuthorization || authorization == c.otherOwnerAuthorization ||
    authorization == c.operatorAuthorization) && plan != 0

def rustValidate (c : Context) (candidatePolicyOK : Bool) : Purpose → Bool
  | .candidate => candidatePolicyOK
  | .qualified digest => c.qualification == some digest
  | .bootstrap a p => rustRecognized c a p

def rustProduction (c : Context) (purpose : Purpose) : Bool :=
  match purpose with
  | .candidate => false
  | .qualified _ | .bootstrap .. => rustValidate c false purpose

-- The release qualification is the Context.qualification projection.
-- The certificate delegates to its stored purpose.
def rustGate (c : Context) (cert : Certificate) (rows : Rows) : Option Unit := do
  guard (c.requestedAttempt == cert.attempt)
  guard rows.terminal.isNone
  guard (rustProduction c cert.purpose)
  rustDue cert c.atPass
  pure ()

def rustHead (c : Context) (row : Option Record) : Option (Option Nat) := do
  let some record := row | return none
  let hash ← c.fingerprint record
  if hash == 0 then none else return some hash

def rustScheduled (row : Option Record) : Option Record := do
  let r ← row
  if r.status == .scheduled then return r else none

def rustEnvelope (c : Context) (change : Iroha.Isi.Runtime.ChangeSets.ChangeSet)
    (blocks : Nat) : Bool :=
  !(change.network != c.network || change.root != .universal) &&
    !(change.effective < satAdd c.atPass.height blocks)

-- A routing-root read can defer before a non-global scope is rejected.
-- Terminal markers assign the supplied status to the attempt.
def markedEnacted : Verdict := .enacted
def markedFailed : Verdict := .failed
def markedSuperseded : Verdict := .superseded

def rustNative (h : Host) (c : Context) (action : Action) (row : Option Record) : NativeResult := Id.run do
  if !h.globalReadable then return .deferred h.dirtyRow
  if !c.global then return .rejected h.dirtyRow
  let height := c.atPass.height
  let now := c.atPass.time
  let result ← match action with
  | .schedule change proposed notice => do
    if !rustEnvelope c change 1 then
      return .rejected h.dirtyRow
    match c.admitSchedule change with
    | .defer => return .deferred h.dirtyRow
    | .reject => return .rejected h.dirtyRow
    | .accept => pure ()
    if row.isSome then return .rejected h.dirtyRow
    let record : Record := ⟨change, .scheduled, proposed, height, now, notice, c.supportWindow change, []⟩
    pure (.ok (some record))
  | .cancel _ => do
    let some record := rustScheduled row | return .rejected h.dirtyRow
    let record := { record with status := .cancelled height }
    let row := some record
    pure (.ok row)
  return result

-- The stored attempt is cloned from the requested World key.
-- Storage writes the attempt under that same key. The due index is outside the projection.
-- Only a terminal SCCP attempt updates its proposal, in the same child.

structure SccpChecks where
  dueCertificate : Bool
  networkRiskPipeline : Bool
  originalProposal : Bool
  stillProposed : Bool
  bindings : Bool
  restoredBodies : Bool
  sameCertificate : Bool
  checkedCertificate : Bool
  originalOpening : Bool
  certificateId : Bool

def rustSccpProposal (c : Context) (p : Purpose) (s : SccpChecks) : Bool :=
  s.networkRiskPipeline && (match p with | .qualified _ => rustProduction c p | _ => false) &&
    s.originalProposal

def rustSccpAuthenticate (c : Context) (p : Purpose) (s : SccpChecks) : Bool :=
  s.dueCertificate && rustSccpProposal c p s && s.stillProposed && s.bindings &&
    s.restoredBodies && s.sameCertificate && s.checkedCertificate &&
    s.originalOpening && s.certificateId

/-- On the matching-head branch, a failed child preflight aborts the pass
even if the effect returned a semantic verdict. -/
def rustSccpEnact (authority effect storage execution : Bool) : Option Verdict :=
  if storage && execution then some (if authority && effect then .enacted else .failed)
  else none

def rustEconomicRoom (limit realized reserved requested : Nat) : Option Nat := do
  guard (realized ≤ limit)
  let v := limit - realized
  guard (reserved ≤ v)
  let v := v - reserved
  guard (requested ≤ v)
  return v - requested

def rustEconomicUncovered (stressed collectible : Nat) := stressed - collectible

def rustEconomicQualified (c : Context) (p : Purpose) (verified : Bool) : Bool :=
  (match p with | .qualified _ => true | _ => false) && rustProduction c p && verified

/-- The production wrapper admits only qualified purposes. -/
abbrev rustEconomicBinds := rustEconomicQualified

/-- In the production build the presence of the selected qualification record
is observed by parliament_ballot_qualified_v1. The test-only arm is erased. -/
def rustEconomicBallotsBind (record : Option Nat) : Bool := record.isSome

def rustEconomicEnrollment (grant : Bool) (height : Nat) (cutoff : Option Nat) : Bool :=
  !grant || cutoff.all (fun h => height ≤ h)

/-- The valid terms and identifier include the checked civic frame, when present.
A cutoff exists exactly when that frame commits a participation experiment. -/
structure EconomicAuthorization where
  validTerms : Bool
  sameRoot : Bool
  sameFacility : Bool
  sameSequence : Bool
  predecessor : Option Nat
  previous : Option Nat
  sameDigest : Bool
  attempt : Nat
  certificate : Nat
  activated : Nat
  grant : Bool
  cutoff : Option Nat

def rustEconomicAuthorization (a : EconomicAuthorization) : Bool :=
  a.validTerms && a.sameRoot && a.sameFacility && a.sameSequence &&
    a.predecessor == a.previous && a.sameDigest && a.attempt != 0 &&
    a.certificate != 0 && a.activated != 0 && a.predecessor.isNone == a.grant &&
    rustEconomicEnrollment a.grant a.activated a.cutoff

def rustEconomicMovement (balance before after : Nat) : Option Nat :=
  if before ≤ after then
    if balance + (after - before) < 2^64 then some (balance + (after - before)) else none
  else if before - after ≤ balance then some (balance - (before - after)) else none

inductive OriginColumn
  | issued | retired | reserved_issue | outstanding | undrawn | released | at_risk | realized | recovered | returned | fees | custody | junior_undrawn | junior_released | junior_lost | junior_recovered
  deriving DecidableEq, Repr

def originColumns : List OriginColumn :=
  [.issued, .retired, .reserved_issue, .outstanding, .undrawn, .released, .at_risk, .realized, .recovered, .returned, .fees, .custody, .junior_undrawn, .junior_released, .junior_lost, .junior_recovered]

/-- Immutable fields of an intake read by the mandate binding guard. -/
structure OriginClearing where
  sealedAt : Nat
  expiresAt : Nat
  positive : Nat

/-- Each identity is abstracted by equality. Both bindings use the same
mandate and seal. The host supplies each full row validation (including
the award count limit) and the result of recording the order outcome.
The balances omit the shared reserve, which has a separate equality. Before and
after custody are net of reserved payouts. The two guarded subtractions
must both succeed before a successful posting has this projection. -/
structure OriginPosting where
  previousId : Nat
  opId : Nat
  orderId : Nat
  termsFacility : Nat
  previousFacility : Nat
  opFacility : Nat
  business : Nat
  orderBusiness : Nat
  sameSequence : Bool
  sameCurrency : Bool
  sameFunding : Bool
  samePredecessor : Bool
  confirmed : Bool
  starts : Nat
  review : Nat
  expires : Nat
  clearing : Option OriginClearing
  previousFiled : Nat
  postedFiled : Nat
  previousValid : Bool
  administration : Nat
  nextAdministration : Nat
  nextOriginAdministration : Nat
  nextOriginReserved : Nat
  original : OriginColumn → Nat
  posted : OriginColumn → Nat
  before : OriginColumn → Nat
  after : OriginColumn → Nat
  outcomeAccepted : Bool
  resultValid : Bool

def rustEconomicClearingBound (s : OriginPosting) (filed : Nat) : Bool :=
  match s.clearing with
  | none => s.confirmed || filed == 0
  | some c =>
    !s.confirmed && decide (s.starts < c.sealedAt ∧ c.sealedAt ≤ s.review ∧
      c.expiresAt ≤ satAdd s.expires 1 ∧ (c.positive = 0 ∨ 2 ≤ s.review - c.sealedAt))

def rustEconomicOriginBound (s : OriginPosting) (filed : Nat) (valid : Bool) : Bool :=
  s.previousId == s.opId && s.previousFacility == s.termsFacility &&
    s.sameSequence && s.sameCurrency && s.sameFunding && s.samePredecessor &&
    rustEconomicClearingBound s filed && valid

/-- Successful posting relation, including every checked arithmetic result. -/
def rustEconomicPost (s : OriginPosting) : Bool :=
  rustEconomicOriginBound s s.previousFiled s.previousValid &&
    s.orderId == s.opId && s.orderBusiness == s.business &&
    s.opFacility == s.termsFacility && s.business != s.termsFacility &&
    s.administration == s.nextAdministration &&
    originColumns.all (fun c =>
      rustEconomicMovement (s.original c) (s.before c) (s.after c) == some (s.posted c)) &&
    s.nextOriginAdministration == 0 && s.nextOriginReserved == 0 && s.outcomeAccepted &&
    rustEconomicOriginBound s s.postedFiled s.resultValid

inductive EconomicFunding | subscribed | productive | purchase | stabilization deriving DecidableEq

def rustEconomicLoanFunding : EconomicFunding → Bool
  | .subscribed | .productive => true
  | .purchase | .stabilization => false

inductive EconomicUpgrade
  | scheduled
  | activated (atHeight : Nat)
  | lapsed (atHeight : Nat)
  | cancelled (atHeight : Nat)
  deriving DecidableEq

inductive EconomicReadiness | active | expired | closed | pending deriving DecidableEq

def rustEconomicActivation (status : Option EconomicUpgrade) (height : Nat) : EconomicReadiness :=
  match status with
  | some (.activated h) => if h ≤ height then .active else .pending
  | some (.lapsed h) => if h ≤ height then .expired else .pending
  | some (.cancelled h) => if h ≤ height then .closed else .pending
  | _ => .pending

inductive EconomicStage | ordinary | first | second | citizens deriving DecidableEq

def rustEconomicPredecessor (terms same : Bool) (current previous : EconomicStage)
    (interval notice prior created : Nat) : Bool :=
  terms && same &&
    match current, previous with
    | .second, .first => decide (prior + interval ≤ u64Max ∧ prior + interval ≤ created)
    | .citizens, .second => decide (prior + notice ≤ u64Max ∧ prior + notice ≤ created)
    | _, _ => false

structure EconomicLink where
  id : Nat
  attempt : Nat
  receipt : Nat
  loaded : Bool
  isEconomic : Bool
  enacted : Bool
  receiptEnacted : Bool
  purpose : Purpose
  verified : Bool
  previousHead : Nat
  head : Nat
  terms : Bool
  sameText : Bool
  previous : EconomicStage
  interval : Nat
  notice : Nat
  prior : Nat
  created : Nat

/-- A later stage must find its exact previous attempt and committed receipt. -/
def rustEconomicLink (c : Context) (stage : EconomicStage) (s : EconomicLink) : Bool :=
  match stage with
  | .first | .ordinary => true
  | .second | .citizens =>
    s.loaded && s.isEconomic && s.attempt == s.id && s.receipt == s.id &&
    s.enacted && s.receiptEnacted && rustEconomicBinds c s.purpose s.verified &&
    s.previousHead == s.head &&
    rustEconomicPredecessor s.terms s.sameText stage s.previous s.interval s.notice s.prior s.created

def rustEconomicRollSize (n : Nat) : Bool := decide (24 ≤ n ∧ n ≤ 1000)

def rustEconomicQuorum (n : Nat) := n - n / 3

def rustEconomicPool (n : Nat) := n / 3

/-- The intersection is a subset of a checked roll. Both multiplications
fit usize on the bounded V1 citizen register. -/
def rustEconomicPresent (n present eligible : Nat) : Bool :=
  decide (rustEconomicQuorum n ≤ present ∧ present ≤ eligible ∧ eligible * 2 ≤ present * 3)

/-- Decode failures, including local deferrals, propagate unchanged. A missing
attempt after successful ID formation is a distinct observation. -/
def rustEconomicAttemptOf {ε : Type} (id : Except ε Nat)
    (lookup : Nat → Option (List (List Nat))) := id.map lookup

/-- Read earlier attempts in sequence order. Each lookup is for this motion and round.
Outer none denotes missing history, inner none an intact history without a draw.
Only an authenticated successful lookup feeds the election. -/
def rustEconomicTaken (own : List (List Nat)) :
    List (Option (List (List Nat))) → Option (Option (List Nat))
  | [] => some own.head?
  | none :: _ => none
  | some [] :: more => rustEconomicTaken own more
  | some (roll :: _) :: _ => some (some roll)

/-- The final cut includes the current attempt after its complete ordered prefix. -/
def rustEconomicRollOf (own : List (List Nat)) (earlier : List (Option (List (List Nat)))) :=
  rustEconomicTaken own earlier

/-- Membership only. Multiplicity and order are observationally irrelevant. -/
def rustEconomicAssembly (bodies : List (List Nat)) := bodies.flatten

/-- Checked snapshots are sorted and unique. The state supplies the authenticated
first assembly (if found), historical registration dates and all its seats.
A refused or deferred roll lookup cannot register a draw and is excluded here.
The second component counts all currently eligible non-recused citizens. -/
def rustEconomicFilter (stage : EconomicStage) (eligible conflicts early : List Nat)
    (first : Option (List Nat)) (prior : List Nat) : List Nat × Nat :=
  let citizens := eligible.filter fun a => !conflicts.contains a
  let invited := match stage, first with
    | .ordinary, _ => citizens
    | .first, none => citizens.filter fun a => early.contains a
    | .second, some roll => citizens.filter fun a => roll.contains a && !prior.contains a
    | _, some roll => citizens.filter fun a => roll.contains a
    | _, none => []
  (invited, citizens.length)

/-- The first request that lacks a cut fits the policy to its own roll. -/
def rustEconomicTakeRoll : EconomicStage → Option (List Nat) → Bool
  | .first, none => true
  | _, _ => false

def rustEconomicNeeded (seats : Nat) : Option Nat :=
  if rustEconomicRollSize seats then some (rustEconomicQuorum seats) else none

def rustEconomicDecided (roll ballots : Nat) : Option Bool := do
  let floor ← rustEconomicNeeded roll
  pure (decide (floor ≤ ballots))

inductive EconomicEnd
  | executionFailed | ballot (noQuorum : Bool) | noCapacity
  | finding | exhausted | lapsed | missing | other
  deriving DecidableEq

def rustEconomicRepeat (assent : Bool) (roll ballots : Nat) (outcome : EconomicEnd) : Option Bool :=
  match outcome with
  | .executionFailed | .finding | .exhausted | .lapsed => some true
  | .ballot noQuorum =>
    if assent then (rustEconomicDecided roll ballots).map (!·) else some noQuorum
  | .noCapacity =>
    if assent then (rustEconomicDecided roll ballots).map (!·) else some true
  | .missing => none
  | .other => some false

def rustEconomicWindow (start : Nat) : Option Nat :=
  let stop := start + 90 * 24 * 60 * 60 * 1000
  if stop ≤ u64Max then some stop else none

def rustEconomicLater (first created : Nat) : Bool :=
  (rustEconomicWindow first).any fun stop => created ≤ stop

def rustEconomicRetry (prior created : Nat) : Bool :=
  (rustEconomicWindow prior).any fun stop => created < stop

def rustEconomicRound (latest created : Nat) : Bool :=
  (rustEconomicWindow latest).any fun stop => created ≥ stop

def rustEconomicAttemptLimit (stage : Option EconomicStage) (limit : Nat) : Nat :=
  match stage with
  | some .ordinary | some .first => max (limit - 1) 1
  | _ => limit

def rustEconomicFinal (stage : EconomicStage) : Bool :=
  match stage with
  | .ordinary | .citizens => true
  | _ => false

structure EconomicBook where
  termsValid : Bool
  gross : Nat
  issued : Nat
  reserved : Nat
  juniorUndrawn : Nat
  juniorReleased : Nat
  juniorLost : Nat
  juniorRecovered : Nat
  outstandingLimit : Nat
  outstanding : Nat
  undrawn : Nat
  lifetime : Nat
  released : Nat
  loss : Nat
  replenishment : Nat
  realized : Nat
  atRisk : Nat
  productive : Bool
  retired : Nat
  recovered : Nat
  custody : Nat
  admin : Nat
  reservedPayouts : Nat
  civicReserved : Nat
  civicEscrow : Nat
  producers : List (Nat × Nat × Nat)
  clusterRows : List (Nat × Nat)
  clusterLimit : Nat
  periodsBounded : Bool
  administrator : Bool
  ownerIsManager : Bool
  renewalRequired : Bool
  adminDue : Nat

/-- The two maps are lists of their distinct entries in any order. Producer
accounts map to a group and its live principal, including undrawn amounts.
A checked unsigned sum succeeds exactly when its final value fits. -/
def EconomicBook.groupSum (b : EconomicBook) (group : Nat) : Nat :=
  ((b.producers.filter fun p => p.2.1 == group).map fun p => p.2.2).sum

def EconomicBook.producersReconcile (b : EconomicBook) : Bool :=
  decide (b.producers.length ≤ 1024) &&
  b.producers.all (fun p => decide (0 < p.2.2) && (b.clusterRows.lookup p.2.1).isSome) &&
  b.clusterRows.all (fun c =>
    decide (b.groupSum c.1 ≤ u64Max) && b.groupSum c.1 == c.2)

def EconomicBook.clusterBounded (b : EconomicBook) : Bool :=
  b.clusterRows.all fun c => decide (0 < c.2 ∧ c.2 ≤ b.clusterLimit)

def EconomicBook.clusters (b : EconomicBook) : Nat :=
  (b.clusterRows.map Prod.snd).sum

/-- Successful return of the unpublished book validator. The dated-slot
scan remains a host observation. Each producer and group entry is checked. -/
def rustEconomicBook (b : EconomicBook) : Bool :=
  b.termsValid &&
  (rustEconomicRoom b.gross b.issued b.reserved 0).isSome &&
  (rustEconomicRoom b.outstandingLimit b.outstanding b.undrawn 0).isSome &&
  (rustEconomicRoom b.lifetime b.released b.undrawn 0).isSome &&
  decide (b.loss + b.replenishment ≤ u64Max) &&
  (rustEconomicRoom (b.loss + b.replenishment) b.realized b.atRisk 0).isSome &&
  decide (b.outstanding + b.undrawn ≤ u64Max) &&
  decide (b.retired ≤ b.issued ∧ b.outstanding ≤ b.released ∧
          b.atRisk ≤ b.outstanding + b.undrawn ∧ b.recovered ≤ b.realized ∧
          b.admin + b.civicEscrow + b.reservedPayouts ≤ b.custody ∧
          b.civicReserved ≤ b.reservedPayouts ∧ b.juniorRecovered ≤ b.juniorLost ∧
          b.juniorLost ≤ b.juniorReleased) &&
  decide (b.reserved + b.juniorUndrawn ≤ u64Max) &&
  (b.reserved + b.juniorUndrawn == if b.productive then b.undrawn else 0) &&
  decide (b.issued + b.juniorReleased ≤ u64Max) &&
  (b.issued + b.juniorReleased == if b.productive then b.released else 0) &&
  b.producersReconcile && b.clusterBounded && decide (b.clusters ≤ u64Max) &&
  b.clusters == b.outstanding + b.undrawn &&
  b.periodsBounded && (b.admin == if b.administrator then b.adminDue else 0) &&
  (b.administrator || !b.renewalRequired) &&
  (!b.administrator || b.renewalRequired || b.ownerIsManager)

def rustEconomicReady (b : EconomicBook) : Bool :=
  b.administrator && b.ownerIsManager && !b.renewalRequired

inductive EconomicCash
  | lock (signer amount : Nat)
  | refund (owner amount : Nat)
  deriving DecidableEq

structure EconomicReserveResult where
  owner : Option Nat
  amount : Nat
  renewal : Bool
  movements : List EconomicCash
  deriving DecidableEq

/-- Cash movements are staged in order. Their atomic execution and authentication
of the signer are hypotheses of the enclosing State transaction. -/
def rustEconomicFund (signer manager : Nat) (owner : Option Nat) (renewal : Bool)
    (n : Nat) : Option EconomicReserveResult := do
  guard (signer = manager)
  let cash ← match owner with
    | none => some [EconomicCash.lock signer n]
    | some previous =>
      if !renewal then none
      else if previous = signer then some []
      else some [.lock signer n, .refund previous n]
  return ⟨some signer, n, false, cash⟩

inductive EconomicAction | grant | amend | suspend | resume | terminate | transfer
  deriving DecidableEq

structure EconomicChange where
  predecessorMatches : Bool
  oldVersion : Nat
  version : Nat
  sameRoot : Bool
  sameFacility : Bool
  previous : EconomicAction
  action : EconomicAction
  sameManager : Bool
  sameTerms : Bool
  fixedFields : Bool
  oldReplenishment : Nat
  extinguishedThrough : Nat
  renewalBefore : Bool
  supersededBefore : Bool
  pathChanged : Bool
  hadVintage : Bool
  updated : EconomicBook

def rustEconomicSuccessor (s : EconomicChange) : Bool :=
  s.predecessorMatches && decide (s.oldVersion + 1 ≤ u64Max ∧ s.version = s.oldVersion + 1) &&
  s.sameRoot && s.sameFacility &&
  (match s.action with
  | .grant => false
  | .transfer => decide (s.previous = .terminate) && !s.sameManager
  | .resume => decide (s.previous = .suspend)
  | .suspend | .amend => decide (s.previous ≠ .terminate ∧ s.previous ≠ .suspend)
  | .terminate => decide (s.previous ≠ .terminate)) &&
  (match s.action with
  | .suspend | .resume | .terminate => s.sameTerms
  | _ => true) &&
  (decide (s.action = .transfer) || s.sameManager) && s.fixedFields &&
  decide (s.oldReplenishment ≤ s.updated.replenishment) &&
  (s.updated.renewalRequired ==
    if s.action = .amend ∨ s.action = .transfer then s.updated.administrator else s.renewalBefore) &&
  rustEconomicBook s.updated

/-- Failed validation discards the entire staged book. Only a successful extinction
changes this sequence, so a later transfer never restores old drawing authority. -/
def rustEconomicExtinction (s : EconomicChange) : Nat :=
  if rustEconomicSuccessor s && s.action == .terminate then s.version else s.extinguishedThrough

/-- The staged successor can revoke the previous close's approval. It never
reinstates it, even when a second amendment restores the earlier policy. -/
def rustEconomicSuperseded (s : EconomicChange) : Bool :=
  s.supersededBefore ||
    (rustEconomicSuccessor s && (s.action == .amend || s.action == .transfer) &&
      s.pathChanged && s.hadVintage)

def rustEconomicClose (signer : Nat) (owner : Option Nat) (n live civic : Nat)
    (service renewal : Bool) (height expires : Nat) (action : EconomicAction) :
    Option EconomicReserveResult := do
  let exiting := renewal && owner == some signer
  guard (live = 0 ∧ civic = 0 ∧ service = false ∧
    (expires < height ∨ action = .terminate ∨ exiting = true))
  let previous ← owner
  return ⟨none, 0, false, [.refund previous n]⟩

def rustEconomicAdmits (action : EconomicAction) (start review height : Nat) : Bool :=
  decide (action ≠ .terminate ∧ action ≠ .suspend ∧ start ≤ height ∧ height ≤ review)

/-- Projection of credit eligibility on successful checked balances.
The previous severity (Green 0 through Black 3) and duration are supplied
by the ordered history reducer. No forecast or surplus can offset a breach. -/
structure EconomicCapital where
  cash : Nat
  earmarks : Nat
  marked : Nat
  senior : Nat
  arrears : Nat
  coupon : Nat
  queued : Nat
  protection : Nat
  gap : Nat
  healthy : Bool
  resolution : Bool
  juniorFloor : Nat
  juniorBuffer : Nat
  cashFloor : Nat
  cashBuffer : Nat
  protectionFloor : Nat
  previous : Nat
  healthyCloses : Nat
  recoveryCloses : Nat
  yellow : Nat

def EconomicCapital.due (c : EconomicCapital) : Nat :=
  c.earmarks + c.arrears + c.coupon + c.queued

def EconomicCapital.equity (c : EconomicCapital) : Int :=
  Int.ofNat (c.cash - c.earmarks) + c.marked - Int.ofNat (max c.senior c.queued) - c.arrears

def rustEconomicSeverity (c : EconomicCapital) : Nat :=
  let liquid := c.cash - c.due
  if c.resolution ∨ c.equity < 0 then 3
  else if !c.healthy ∨ c.queued > c.senior ∨ c.gap ≠ 0 ∨ c.cash < c.due ∨ c.protection < c.protectionFloor ∨
      liquid < c.cashFloor ∨ c.equity < c.juniorFloor then 2
  else if liquid ≤ c.cashFloor + c.cashBuffer ∨ c.equity ≤ c.juniorFloor + c.juniorBuffer then 1
  else 0

def rustEconomicCredit (c : EconomicCapital) : Nat :=
  let severity := if c.healthyCloses ≥ c.recoveryCloses then rustEconomicSeverity c
    else max (rustEconomicSeverity c) c.previous
  if severity = 0 then 10000 else if severity = 1 then c.yellow else 0

/-- The annual clamped path retains its basis-point denominator.
The four path factors and checked capital close are input observations. -/
structure EconomicQuota where
  annualScaled : Nat
  inflation : Nat
  loss : Nat
  market : Nat
  coverage : Nat
  capital : EconomicCapital

def rustEconomicFactors (q : EconomicQuota) : Nat :=
  q.inflation * q.loss * q.market * q.coverage * rustEconomicCredit q.capital

def rustEconomicBudget (q : EconomicQuota) : Nat :=
  let unit := 10000
  let radix := unit * unit
  let factors := rustEconomicFactors q
  let scaled := (q.annualScaled / radix) * factors +
    (q.annualScaled % radix) * factors / radix
  scaled / (4 * unit ^ 4)

/-- Tuple equality requires the recomputed budget, brake state and
entire reserve history (including recovery counters) to match the stored close. -/
structure EconomicGuidance where
  superseded : Bool
  periodValid : Bool
  policyPresent : Bool
  quotaAccepted : Bool
  quota : EconomicQuota
  storedBudget : Nat
  sameBrakes : Bool
  sameReserves : Bool

def EconomicGuidance.budget (g : EconomicGuidance) : Nat := rustEconomicBudget g.quota

def rustEconomicGuidance (g : EconomicGuidance) : Bool :=
  !g.superseded && g.periodValid && g.policyPresent && g.quotaAccepted &&
  g.budget == g.storedBudget && g.sameBrakes && g.sameReserves && g.budget != 0

/-- The sum of two u64 operands is exact in u128. -/
def rustEconomicQuarter (carry due budget : Nat) : Option (Nat × Nat) :=
  let owed := carry + due
  if owed - budget ≤ u64Max then some (owed - budget, budget - owed) else none

structure EconomicSlot where
  due : Nat
  proposed : Nat
  cap : Option Nat

def rustEconomicSlots (initial budget : Nat) : List EconomicSlot → Nat → Nat → Option Nat
  | [], _, requested => if requested = 0 then none else some requested
  | s :: more, carry, requested =>
    if s.cap.any (fun cap => (rustEconomicRoom cap s.due 0 s.proposed).isNone) then none
    else
      let charged := if requested = 0 ∧ s.proposed > 0 then max carry initial else carry
      match rustEconomicQuarter charged s.due budget with
      | none => none
      | some (over, room) =>
        if s.proposed ≤ room ∧ requested + s.proposed ≤ u64Max then
          rustEconomicSlots initial budget more over (requested + s.proposed)
        else none

def rustEconomicProjection (carry budget : Nat) (slots : List EconomicSlot) : Option Nat :=
  if slots.isEmpty || slots.length > 256 then none
  else rustEconomicSlots carry budget slots carry 0

/-- The two bounded map walks supply the dated obligations and
apply the checked increments. A projection alone cannot authorize the reservation. -/
structure EconomicSchedule where
  guidance : EconomicGuidance
  slotsChecked : Bool
  carry : Nat
  slots : List EconomicSlot
  updated : Bool

def EconomicSchedule.projected (s : EconomicSchedule) : Option Nat :=
  rustEconomicProjection s.carry s.guidance.storedBudget s.slots

def rustEconomicSchedule (s : EconomicSchedule) (senior : Nat) : Bool :=
  rustEconomicGuidance s.guidance && s.slotsChecked &&
  s.projected == some senior && s.updated

/-- Source inputs are u64, so the product is exact in u128. -/
def rustEconomicCeil (amount numerator denominator : Nat) : Option Nat := do
  guard (0 < denominator)
  let n := (amount * numerator + (denominator - 1)) / denominator
  guard (n ≤ u64Max)
  return n

/-- One request and the grant removed for its rank (zero when absent).
Plant priority is read from the very same certified application. -/
structure EconomicFill where
  requested : Nat
  fill : Nat
  plant : Bool

/-- Observations of checked requests and the deterministic allocation map.
`ownIdentities` records that every row's order commits to the facility and producer.
The result projects the residual budget after walking every application. -/
structure EconomicBatch where
  sameMandate : Bool
  samePriority : Bool
  requestsValid : Bool
  ownIdentities : Bool
  start : Nat
  deadline : Nat
  expiresAt : Nat
  mandateEnd : Nat
  allocated : Bool
  ranksChecked : Bool
  grantCount : Nat
  requestCount : Nat
  backed : Nat
  termBlocks : Nat
  rows : List EconomicFill
  allGrantsConsumed : Bool

def rustEconomicFills : Nat → List EconomicFill → Option Nat
  | left, [] => some left
  | left, row :: rest =>
    if row.fill ≤ row.requested ∧ row.fill ≤ left then rustEconomicFills (left - row.fill) rest
    else none

def rustEconomicClear (batch : EconomicBatch) (review height : Nat) : Option Nat := do
  guard (batch.sameMandate ∧ batch.samePriority ∧ batch.requestsValid ∧ batch.ownIdentities ∧
    0 < batch.expiresAt ∧ batch.start ≤ batch.deadline ∧ batch.expiresAt - 1 ≤ batch.mandateEnd ∧
    batch.deadline < height ∧ height < batch.expiresAt ∧ batch.allocated ∧
    (batch.rows.any (fun r => r.fill != 0) →
      height + 2 ≤ u64Max ∧ height + 2 ≤ review ∧ height + 2 < batch.expiresAt) ∧
    (batch.rows.any (fun r => r.plant && r.fill != 0) →
      3 ≤ batch.termBlocks ∧ height + 4 < u64Max) ∧
    batch.grantCount = batch.requestCount ∧ batch.ranksChecked)
  let left ← rustEconomicFills batch.backed batch.rows
  guard batch.allGrantsConsumed
  return left

def rustEconomicSeal (b : EconomicBook) (action : EconomicAction)
    (batch : EconomicBatch) (review height signer auditor : Nat)
    (alreadySealed : Bool) (g : EconomicGuidance) : Option Nat :=
  if signer = auditor ∧ rustEconomicAdmits action batch.start review height ∧
      rustEconomicReady b ∧ alreadySealed = false ∧
      (b.productive → batch.rows.any (fun r => r.fill != 0) → rustEconomicGuidance g)
  then rustEconomicClear batch review height
  else none

/-- The row identities and the fill map are observations of the
staged seal. Live checks read the global indexes. Replay supplies indexes
reconstructed at this facility's own sequence number. Full restore also
checks the authenticated inter-facility order of availability changes. -/
structure EconomicSealRow where
  order : Nat
  receipt : Nat

def rustEconomicAvailable (rows : Option (List EconomicSealRow)) (facility : Nat)
    (fill : Nat → Option Nat) (orderTaken titleTaken : Nat → Bool) : Bool :=
  rows.any fun xs => xs.all fun row =>
    (fill row.order).any fun n =>
      n == 0 || (row.order != facility && !orderTaken row.order && !titleTaken row.receipt)

/-- Keys project the literal table family and fixed-width ID components.
The key encoder is a primitive contract. -/
def rustEconomicClearingKey (facility priority : Nat) : String × Nat × Nat :=
  ("clearing", facility, priority)

def rustEconomicTitles (title : Nat) (claims : List Nat) : List Nat :=
  title :: claims

def rustEconomicEncumbrances (title : Nat) (claims : List Nat) : List (String × Nat) :=
  (rustEconomicTitles title claims).map fun id => ("title", id)

def rustEconomicHasPaid (upfront : Bool) (payments : List Bool) : Bool :=
  upfront || payments.any id

def rustEconomicRetained (subscribed closed upfront : Bool) (payments : List Bool) : Bool :=
  subscribed && (!closed || rustEconomicHasPaid upfront payments)

/-- An absent first draw or a missing selected quote is an error.
Before selection the candidate quote is checked separately by the caller. -/
def rustEconomicDeadline (first : Option Nat) (titleUntil : Nat)
    (selected : Bool) (quoteUntil : Option Nat) : Option Nat := do
  let earliest ← first
  let deadline := min earliest titleUntil
  if selected then return min deadline (← quoteUntil)
  return deadline

/-- The maximum is over every deadline, including a claim resolved early. -/
def rustEconomicReviewAt (deadlines : List Nat) (due : Nat) : Option Nat :=
  match deadlines.max? with
  | none => none
  | some last =>
    if last ≤ due ∧ last + max 1 ((due - last + 1) / 2) ≤ u64Max then
      some (last + max 1 ((due - last + 1) / 2))
    else none

def rustEconomicCalendar (deadlines : List Nat) (due : Nat) : Bool :=
  !deadlines.isEmpty && deadlines.all fun d => decide (d + 2 ≤ u64Max ∧ d + 2 ≤ due)

inductive DrawResult where
  | unchanged | commissioning | current
  deriving DecidableEq

/-- Stage immediately after resolving a draw, before the zero-debt close. -/
def rustEconomicDrawsResolved (plant : Bool) (undrawn outstanding : Nat) : DrawResult :=
  if undrawn = 0 then
    if plant && outstanding != 0 then .commissioning else .current
  else .unchanged

/-- The map is ordered by distinct application keys and bounded by the
intake limit, so each count fits u64. Absent intake has no projection. -/
def rustEconomicCounts (height expiry : Nat) (fills : Option (List Nat)) :
    Option (OriginClearing × Nat) := do
  let amounts ← fills
  let positive := (amounts.filter (fun n => decide (0 < n))).length
  guard (positive ≤ u64Max ∧ amounts.length - positive ≤ u64Max)
  return (⟨height, expiry, positive⟩, amounts.length - positive)

structure EconomicAward where
  confirmedOrder : Bool
  sealed : Bool
  sameMandate : Bool
  currentTerms : Bool
  height : Nat
  quoteUntil : Nat
  expiresAt : Nat
  hasApplication : Bool
  sameReceipt : Bool
  sameProducer : Bool
  own : Nat
  deposits : Nat -- Number of signed contributor rows.
  juniorChecked : Bool
  plant : Bool
  deadlines : List Nat
  due : Nat
  hasFill : Bool
  fill : Nat
  firstLossBp : Nat

/-- Apply, Subscribe and Reserve all use the current producer binding. -/
def rustEconomicAward (b : EconomicBook) (producer group : Nat)
    (a : EconomicAward) (principal junior : Nat) (locked : Option Nat) : Bool :=
  ((b.producers.lookup producer).getD (group, 0)).1 == group &&
  (a.confirmedOrder ||
    (a.sealed && a.sameMandate && a.currentTerms &&
      decide (a.height < a.expiresAt ∧ a.quoteUntil + 1 ≤ u64Max ∧ a.quoteUntil + 1 < a.expiresAt) &&
      a.hasApplication && a.sameReceipt && a.sameProducer && a.own == 0 && a.deposits == 0 &&
      a.juniorChecked && junior == 0 &&
      (!a.plant || rustEconomicCalendar a.deadlines a.due) && a.hasFill &&
      match rustEconomicCeil principal a.firstLossBp 10000 with
      | none => false
      | some n => decide (principal ≤ a.fill) && !(locked.any fun x => decide (x < n))))

/-- The lookup is in the same map as admission, with unique order IDs. -/
def rustEconomicPurpose (a : EconomicAward) : Option Bool := do
  if a.confirmedOrder then return false
  guard (a.sealed && a.sameMandate && a.currentTerms)
  guard (a.hasApplication && a.sameReceipt && a.sameProducer)
  return a.plant

/-- The source-domain inputs include successful commitment validation,
admission for the current terms, the checked junior sum and the map observations
of the scheduled copy. The operation never publishes an invalid copy. -/
structure EconomicReservation where
  commitmentValid : Bool
  admitted : Bool
  sameTerms : Bool
  award : EconomicAward
  juniorSumChecked : Bool
  principal : Nat
  junior : Nat
  protection : Nat
  funding : EconomicFunding
  schedule : EconomicSchedule
  producer : Nat
  group : Nat
  periodsBoundedAfter : Bool

def addCluster (group increment : Nat) : List (Nat × Nat) → List (Nat × Nat)
  | [] => [(group, increment)]
  | (key, amount) :: rows =>
      if key = group then (key, amount + increment) :: rows
      else (key, amount) :: addCluster group increment rows

def EconomicBook.binding (b : EconomicBook) (s : EconomicReservation) : Nat × Nat :=
  (b.producers.lookup s.producer).getD (s.group, 0)

def reserveCopy (b : EconomicBook) (s : EconomicReservation) : EconomicBook :=
  let senior := s.principal - s.junior
  { b with
    reserved := b.reserved + (if s.funding = .productive then senior else 0)
    juniorUndrawn := b.juniorUndrawn + (if s.funding = .productive then s.junior else 0)
    undrawn := b.undrawn + s.principal
    atRisk := b.atRisk + rustEconomicUncovered senior s.protection
    producers := (s.producer, s.group, (b.binding s).2 + s.principal) ::
      b.producers.filter (fun p => p.1 != s.producer)
    clusterRows := addCluster s.group s.principal b.clusterRows
    periodsBounded := s.periodsBoundedAfter }

def rustEconomicReserve (b : EconomicBook) (s : EconomicReservation) : Bool :=
  let copy := reserveCopy b s
  s.commitmentValid && s.admitted && s.sameTerms &&
  rustEconomicAward b s.producer s.group s.award s.principal s.junior (some s.protection) &&
  s.juniorSumChecked &&
  decide (s.junior ≤ s.principal ∧ s.protection ≤ s.principal - s.junior) &&
  (if s.funding = .productive then
    rustEconomicSchedule s.schedule (s.principal - s.junior) &&
      decide (copy.juniorUndrawn ≤ u64Max ∧ copy.reserved ≤ u64Max)
   else decide (s.funding = .subscribed)) &&
  decide (copy.undrawn ≤ u64Max ∧ copy.atRisk ≤ u64Max ∧
          (b.binding s).2 + s.principal ≤ u64Max ∧
          (b.clusterRows.lookup s.group).getD 0 + s.principal ≤ u64Max ∧
          copy.clusterRows.length ≤ 1024) &&
  rustEconomicBook copy

def rustEconomicCommit (b : EconomicBook) (s : EconomicReservation) : EconomicBook :=
  if rustEconomicReserve b s then reserveCopy b s else b

/-- Discharge within the unpublished transaction. The two lookups belong
to the producer and group of this commitment. Each updated entry is removed
independently at zero. Failure discards the unpublished copy. -/
def rustEconomicDischarge (before amount junior protection risk group : Nat)
    (producer : Option (Nat × Nat)) (cluster : Option Nat) :
    Option (Nat × Option (Nat × Nat) × Option Nat) := do
  guard (junior ≤ amount)
  let senior := amount - junior
  guard (senior ≤ before)
  let prev := rustEconomicUncovered before protection
  let remaining := rustEconomicUncovered (before - senior) protection
  guard (remaining ≤ prev)
  let released := prev - remaining
  guard (released ≤ risk)
  let (held, principal) ← producer
  guard (held = group ∧ amount ≤ principal)
  let exposure ← cluster
  guard (amount ≤ exposure)
  return (risk - released,
    if principal - amount = 0 then none else some (held, principal - amount),
    if exposure - amount = 0 then none else some (exposure - amount))

def rustEconomicCanRelease (action : EconomicAction) (order through expiry height : Nat) : Bool :=
  decide (action ≠ .suspend ∧ action ≠ .terminate ∧ order > through ∧ height ≤ expiry)

structure EconomicChecks where
  dueCertificate : Bool
  economicKind : Bool
  qualifiedRecord : Bool
  bindings : Bool
  restoredBodies : Bool
  sameCertificate : Bool
  checkedCertificate : Bool
  originalOpening : Bool
  certificateId : Bool

def rustEconomicAuthenticate (c : Context) (p : Purpose) (s : EconomicChecks) : Bool :=
  s.dueCertificate && s.economicKind && rustEconomicQualified c p s.qualifiedRecord &&
    s.bindings && s.restoredBodies && s.sameCertificate && s.checkedCertificate &&
    s.originalOpening && s.certificateId

def rustEconomicEnact (effect : Admission) (storage execution : Bool) : Option Verdict :=
  if storage && execution then
    match effect with | .accept => some .enacted | .reject => some .failed | .defer => none
  else none

-- Context.selected is the committed root's result-service query.
-- An unavailable result profile returns an error before preparing any effect.

def rustWorldApply (h : Host) (world tx : Rows) : Rows := Id.run do
  if !h.executionReady || !h.triggerReady then return world
  let world := { world with record := tx.record }
  -- Economic journal applied alongside the G3 attempt and receipt.
  let world := { world with terminal := tx.terminal }
  let world := { world with receipt := tx.receipt }
  return world

def rustStateApplyPrepared (h : Host) (world tx : Rows) : Rows := rustWorldApply h world tx

def rustPreflight (h : Host) : Bool := h.finalStateReady && h.triggerReady && h.executionReady

def rustPhysical (h : Host) (c : Context) (world tx : Rows) (receipt : Receipt) : Publication := Id.run do
  let custody : Option Receipt := none
  if !rustPreflight h then return ⟨false, world, custody⟩
  if !c.admitReceipt receipt then return ⟨false, world, custody⟩
  let custody := some receipt
  let world := rustStateApplyPrepared h world tx
  return ⟨true, world, custody⟩

def rustPublish (h : Host) (c : Context) (before tx : Rows) (receipt : Receipt) : Publication := Id.run do
  let world := before
  let custody : Option Receipt := none
  if receipt.atPass != c.atPass then return ⟨false, world, custody⟩
  if tx.receipt.isSome then return ⟨false, world, custody⟩
  let tx := { tx with receipt := some receipt }
  if !h.receiptStorage then return ⟨false, world, custody⟩
  return rustPhysical h c world tx receipt

def rustPrepare (h : Host) (c : Context) (cert : Certificate) (before : Rows) : Option (Rows × Receipt) := do
  guard h.effectChild
  let tx := before
  guard h.storedAttempt
  rustGate c cert before
  guard ((match cert.purpose with
    | .bootstrap owner plan => h.authorityReadable && (owner == c.ownerAuthorization && c.activeBootstrap == some plan)
    | _ => true) : Bool)
  guard h.runtimeKind
  guard h.headReadable
  let head ← rustHead c tx.record
  let (v, tx) ← if head != cert.expected then do
      guard h.markingAllowed
      pure (markedSuperseded, tx)
    else do
      match rustNative h c cert.action tx.record with
      | .ok row =>
        do guard h.markingAllowed
           pure (markedEnacted, { tx with record := row })
      | .deferred _ => do
        none
      | .rejected dirty => do
        let tx := { tx with record := dirty }
        let _ := tx
        guard h.failureChild
        let tx := before
        guard h.markingAllowed
        pure (markedFailed, tx)
  guard h.digestAvailable
  let receipt : Receipt := ⟨cert.attempt, c.atPass, v⟩
  guard (receipt.atPass.height != 0)
  let tx := { tx with terminal := some v }
  guard h.preparedStorage
  pure (tx, receipt)

def rustApply (h : Host) (c : Context) (cert : Certificate) (before : Rows) : Publication := Id.run do
  let refused : Publication := ⟨false, before, none⟩
  if !h.preflightChild then return refused
  if !h.storedAttempt then return refused
  if (rustGate c cert before).isNone then return refused
  if !c.selected then return refused
  let some (tx, receipt) := rustPrepare h c cert before | return refused
  return rustPublish h c before tx receipt

def rustG3Item (h : Host) (c : Context) (cert : Certificate) (rows : Rows) : Publication :=
  rustApply h c cert rows

end ParliamentUpgrade.G3Rust
