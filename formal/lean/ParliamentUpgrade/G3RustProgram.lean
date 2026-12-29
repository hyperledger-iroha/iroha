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
and upgrade activation guards. Board recovery and native SCCP and facility effects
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
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn qualified(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn require_activation(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::fn previous_stage(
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
  (authorization == c.ownerAuthorization || authorization == c.otherOwnerAuthorization) && plan != 0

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

def rustEconomicQualified (c : Context) (p : Purpose) (verified : Bool) : Bool :=
  (match p with | .qualified _ => true | _ => false) && rustProduction c p && verified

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
