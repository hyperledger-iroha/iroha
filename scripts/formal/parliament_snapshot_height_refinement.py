#!/usr/bin/env python3
"""Translate the entire native committed-height check, plus its World attempt loop."""
import argparse
from pathlib import Path
import subprocess

from parliament_activation_rust import capture
from sumeragi_rust_source import _declaration, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
ATTEMPT = "crates/iroha_core/src/governance/parliament_anonymous/restore.rs"
ELECTION = "crates/iroha_core/src/governance/parliament_anonymous/election.rs"
WORLD = "crates/iroha_core/src/state/parliament_anonymous_tables.rs"
PARAMETERS = "crates/iroha_data_model/src/parameter/parliament_ballot.rs"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/SnapshotHeightSource.lean"

# Match both passes and all intervening guards, including bootstrap-authority caching
# and the per-attempt credential lookup over registered assignments and stored boards.
RULES = {
    "generation_draw": (ELECTION, "AnonymousGenerationV1", "pub(super) fn draw(", """pub(super) fn draw(&self) -> Option<&AnonymousDrawV1> {
        match &self.status {
            AnonymousGenerationStatusV1::Drawn(draw)
            | AnonymousGenerationStatusV1::AssentDrawn { draw, .. } => Some(draw.as_ref()),
            _ => None,
        }
    }"""),
    "height": (ATTEMPT, "AnonymousParliamentAttemptStateV1", "pub(crate) fn validate_restored_height_v1(", """pub(crate) fn validate_restored_height_v1(&self, height: u64) -> Result<(), Error> {
        let future = |anchor: GovernanceAnchorV1| anchor.height $anchor_op:tt height;
        let future_closure = |closure: &BallotClosureRecordV1| {
            future(closure.opening_anchor)
                || closure.casting_clock_height $clock_op:tt height
                || future(closure.closure_anchor)
        };
        let future_binding = |binding: &AnonymousParliamentBodyBindingV1| {
            binding.sealed.sortition_request.request_height $binding_request_op:tt height
                || binding.sealed.sortition_request.pulse_height $binding_pulse_op:tt height
                || binding.result_height $result_op:tt height
                || binding
                    .ballot()
                    .is_some_and(|ballot| future_closure(&ballot.closure))
        };
        let future_qualification = self.qualification.started.is_some_and(future)
            || self.qualification.ended.is_some_and(future);
        let future_generation = self.generations.iter().any(|generation| {
            generation.request_height $gen_request_op:tt height
                || generation
                    .draw()
                    .is_some_and(|draw| generation.slot $slot_op:tt height || future(draw.at))
                || generation.elections.iter().any(|election| {
                    election.request.request_height $election_request_op:tt height
                        || (generation.draw().is_some() && election.request.pulse_height $election_pulse_op:tt height)
                        || election.closed.is_some_and(|closed| future(closed.at))
                })
        });
        let future_body = self.bodies.values().any(|body| {
            future(body.sealed_at)
                || body.sealed.sortition_request.request_height $body_request_op:tt height
                || body.sealed.sortition_request.pulse_height $body_pulse_op:tt height
                || body.phases.iter().any(|phase| future(phase.entered_at))
                || body
                    .finding
                    .as_ref()
                    .and_then(|finding| finding.concluded_at)
                    .is_some_and(future)
        });
        let future_rejection = match &self.rejection {
            Some(
                AnonymousAttemptRejectionV1::Ballot(closure)
                | AnonymousAttemptRejectionV1::ConfirmationCapacityUnavailable(closure),
            ) => future_closure(closure),
            Some(AnonymousAttemptRejectionV1::PublicFinding(failure)) => future(failure.at),
            Some(AnonymousAttemptRejectionV1::SortitionExhausted(exhaustion)) => {
                future(exhaustion.at)
            }
            Some(AnonymousAttemptRejectionV1::RequestLapsed(lapse)) => future(lapse.at),
            None => false,
        };
        if future_qualification
            || future_generation
            || future_body
            || self.results.values().any(future_binding)
            || future_rejection
            || self
                .certificate
                .as_ref()
                .is_some_and(|certificate| certificate.body_bindings.iter().any(future_binding))
            || self
                .execution
                .as_ref()
                .is_some_and(|execution| future(execution.at))
        {
            Err(restore("height"))
        } else {
            Ok(())
        }
    }"""),
    "cut": (WORLD, None, "pub(crate) fn validate_cut(", """pub(crate) fn validate_cut(
    cut: &impl WorldReadOnly,
    chain_id: &iroha_model_base::chain::ChainId,
    network_id: &NetworkId,
    height: u64,
) -> Result<(), AnonymousTablesRestoreError> {
    use AnonymousTablesRestoreError::Invalid;

    let attempts = cut.parliament_anonymous_attempts();
    let registrations = cut.parliament_anonymous_registrations();
    let stored_boards = cut.parliament_anonymous_boards();
    let due = cut.parliament_anonymous_due();
    let enactments = cut.parliament_anonymous_runtime_enactments();

    // A selection that does not install the family holds none of its rows.
    let uninstalled = crate::runtime::uninstalled_world_members(cut.runtime_selection())
        .map_err(Invalid)?
        .members;
    for (member, empty) in MEMBERS.into_iter().zip([
        attempts.is_empty(),
        registrations.is_empty(),
        stored_boards.is_empty(),
        due.is_empty(),
        enactments.is_empty(),
    ]) {
        if !empty && uninstalled.contains(&member) {
            return Err(Invalid(format!(
                "world.{member} holds rows its root selection does not install"
            )));
        }
    }

    // The committed cap can change after admission. No V1 policy could have admitted
    // more than this many live attempts, even if the index matches the tables.
    if due.len() > usize::from(ParliamentBallotParametersV1::MAX_NONTERMINAL_ATTEMPTS) {
        return Err(Invalid(
            "the anonymous Parliament due index exceeds the V1 admission ceiling".to_owned(),
        ));
    }
    let mut accepted = BTreeSet::new();
    let mut proposers = BTreeSet::new();
    let mut pending_production = false;
    for (id, attempt) in attempts.iter() {
        if attempt.attempt().id != *id {
            return Err(Invalid(format!(
                "anonymous Parliament attempt {id:?} is stored under another identifier"
            )));
        }
        attempt
            .validate_restored_height_v1(height)
            .map_err(|error| Invalid(format!("anonymous Parliament attempt {id:?}: {error}")))?;
        if let ProposalKind::EconomicMandate(proposal) = attempt.proposal() {
            crate::governance::economic_authority::validate_retained(
                cut, network_id, attempt, proposal,
            )
            .map_err(|error| match error {
                crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                    AnonymousTablesRestoreError::Authority(original)
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                    Invalid(format!("economic attempt {id:?}: {error}"))
                }
            })?;
            // Admission allows each proposer one open economic motion.
            if !attempt.is_terminal() && !proposers.insert(&proposal.motion.proposer) {
                return Err(Invalid(format!(
                    "economic attempt {id:?}: its proposer has another open motion"
                )));
            }
        }
        if attempt.purpose().is_production() {
            if !crate::governance::parliament_anonymous::supports_production_effect(
                attempt.proposal(),
            ) {
                return Err(Invalid(format!(
                    "production Parliament attempt {id:?} has no G3 effect owner"
                )));
            }
            pending_production |= !attempt.is_terminal();
        }
        accepted.extend(
            attempt
                .generations()
                .iter()
                .flat_map(|generation| generation.elections())
                .flat_map(|election| election.accepted().iter().copied()),
        );
    }
    // Restore the same obligation that admission and activation enforce. A terminal
    // attempt keeps its receipt but no longer needs an unrestricted handler.
    if pending_production {
        crate::runtime::catalog::parliament_runtime_enactment::require_production_support(
            cut.runtime_selection(),
        )
        .map_err(Invalid)?;
    }
    // The due index is exactly the one the attempts and boards give.
    // SPEC: §13.4 HC808 — restore refuses a due index its tables do not give.
    let derived = derived_due_index(cut);
    if (due.len() != derived.len()
        || due
            .iter()
            .zip(&derived)
            .any(|((id, scopes), (expected_id, expected))| id != expected_id || scopes != expected))
        && !cfg!(all(test, sumeragi_core_mutation = "HC808"))
    {
        return Err(Invalid(
            "the anonymous Parliament due index is not the one its attempts and boards give"
                .to_owned(),
        ));
    }
    if !uninstalled.contains(&"parliament_anonymous_attempts") {
        use crate::governance::parliament_anonymous::{
            ballot_capacity, world_pass::AnonymousPassWorldErrorV1 as PassError,
        };
        ballot_capacity::validated_parameters(cut).map_err(|error| match error {
            PassError::Execution(original) => AnonymousTablesRestoreError::Authority(original),
            other => Invalid(other.to_string()),
        })?;
    }
    validate_sccp_proposals(cut, network_id)?;
    validate_runtime_enactments(cut, height)?;
    if let Some((assignment, _)) = registrations
        .iter()
        .find(|(assignment, _)| !accepted.contains(*assignment))
    {
        return Err(Invalid(format!(
            "a credential names the assignment {assignment:?}, which no anonymous Parliament attempt accepted"
        )));
    }
    drop(accepted);
    // The original holds one instruction. Even across different elections, a Network
    // output can witness only one registration. History replay authenticates the hash.
    let mut sources = BTreeSet::new();
    for (_, record) in registrations.iter() {
        let source = record.source;
        let index = u32::try_from(source.input_index).map_err(|_| {
            Invalid("credential source exceeds the Network input index range".to_owned())
        })?;
        if !sources.insert((source.height, index)) {
            return Err(Invalid("two credentials name one signed input".to_owned()));
        }
    }
    drop(sources);
    type StoredBoard<'a> = (&'a BallotScopeV1, &'a ParliamentBallotBoardRecordV1);
    let mut boards: BTreeMap<GovernanceAttemptId, Vec<StoredBoard<'_>>> = BTreeMap::new();
    for (scope, board) in stored_boards.iter() {
        if board.opening.is_some_and(|anchor| anchor.height > height)
            || board
                .casting_clock
                .is_some_and(|clock| clock.height > height)
            || board.entries.iter().any(|entry| entry.height > height)
            || board.closure.as_ref().is_some_and(|closure| {
                closure.opening_anchor.height > height
                    || closure.casting_clock_height > height
                    || closure.closure_anchor.height > height
            })
        {
            return Err(Invalid(format!(
                "anonymous Parliament board {scope:?} records a block above restored height {height}"
            )));
        }
        if board.opening.is_some_and(|opening| opening.height < height)
            && board.casting_clock.is_none()
        {
            return Err(Invalid(format!(
                "anonymous Parliament board {scope:?} is missing its mandatory casting clock at restored height {height}"
            )));
        }
        let attempt = board.context.body_context.governance_attempt_id;
        if attempts.get(&attempt).is_none() {
            return Err(Invalid(format!(
                "a ballot board names the unknown anonymous Parliament attempt {attempt:?}"
            )));
        }
        boards.entry(attempt).or_default().push((scope, board));
    }

    let mut authority = None;
    for (id, attempt) in attempts.iter() {
        let refuse = |error| restore_attempt_refusal(id, error);
        attempt.validate(network_id).map_err(refuse)?;
        attempt
            .validate_restored_retry_v1(|previous| attempts.get(previous))
            .map_err(refuse)?;
        if let ParliamentBallotPurposeV1::NetworkBootstrap(bootstrap) = attempt.purpose() {
            if authority.is_none() {
                authority = crate::runtime::taira_parliament_bootstrap::purpose_authority(
                    cut,
                    chain_id,
                    *network_id,
                    height,
                )
                .map_err(AnonymousTablesRestoreError::Authority)?;
            }
            if authority.as_ref() != Some(bootstrap) {
                return Err(Invalid(format!(
                    "anonymous Parliament attempt {id:?} names no activated network-bootstrap certificate"
                )));
            }
        }
        attempt
            .validate_credentials(
                network_id,
                height,
                |_, accepted| election_credentials(registrations, accepted),
                boards.remove(id).unwrap_or_default(),
            )
            .map_err(refuse)?;
    }
    Ok(())
}"""),
    "election_credentials": (WORLD, None, "pub(crate) fn election_credentials(", """pub(crate) fn election_credentials(
    registrations: &impl StorageReadOnly<AssignmentId, ParliamentCredentialRecordV1>,
    accepted: &BTreeSet<AssignmentId>,
) -> AnonymousElectionCredentialsV1 {
    accepted
        .iter()
        .filter_map(|assignment| {
            registrations
                .get(assignment)
                .map(|record| (*assignment, *record))
        })
        .collect()
}"""),
    "derived_due_index": (WORLD, None, "pub(crate) fn derived_due_index(", """pub(crate) fn derived_due_index(
    world: &(impl WorldReadOnly + ?Sized),
) -> BTreeMap<GovernanceAttemptId, Vec<BallotScopeV1>> {
    let mut due: BTreeMap<GovernanceAttemptId, Vec<BallotScopeV1>> = world
        .parliament_anonymous_attempts()
        .iter()
        .filter(|(_, attempt)| !attempt.is_terminal())
        .map(|(id, _)| (*id, Vec::new()))
        .collect();
    // Boards iterate in scope order, so every list is sorted.
    for (scope, board) in world.parliament_anonymous_boards().iter() {
        if let Some(scopes) = due.get_mut(&board.context.body_context.governance_attempt_id) {
            scopes.push(*scope);
        }
    }
    due
}"""),
}

CONSTANTS = {
    "members": ("pub(crate) const MEMBERS:", """pub(crate) const MEMBERS: [&str; 5] = [
        "parliament_anonymous_attempts",
        "parliament_anonymous_registrations",
        "parliament_anonymous_boards",
        "parliament_anonymous_due",
        RUNTIME_ENACTMENTS_MEMBER,
    ];"""),
    "receipt_member": ("pub(crate) const RUNTIME_ENACTMENTS_MEMBER:", """pub(crate) const RUNTIME_ENACTMENTS_MEMBER: &str = "parliament_anonymous_runtime_enactments";"""),
}


def sources(root=ROOT):
    for path, name in (("crates/iroha_core/src/governance/parliament_anonymous.rs", "mod restore;"),
                       ("crates/iroha_core/src/governance/parliament_anonymous.rs", "pub mod election;"),
                       ("crates/iroha_core/src/state.rs", "pub(crate) mod parliament_anonymous_tables;")):
        _declaration(_source_code((root / path).read_text()), name, None, path)
    items = {}
    for key, (path, owner, fn, _) in RULES.items():
        text = (root / path).read_text()
        items[key] = read_body(text, _source_code(text), fn, owner, path)
    text = (root / WORLD).read_text()
    code = _source_code(text)
    for key, (head, _) in CONSTANTS.items():
        hit = _declaration(code, head, None, WORLD)
        end = code.index(";", code.index("=", hit.end())) + 1
        items[key] = text[hit.start():end]
    text = (root / PARAMETERS).read_text()
    code = _source_code(text)
    hit = _declaration(code, "pub const MAX_NONTERMINAL_ATTEMPTS:", "ParliamentBallotParametersV1", PARAMETERS)
    items["max_nonterminal"] = text[hit.start():code.index(";", hit.end()) + 1]
    return items


def generate(items=None):
    items = sources() if items is None else items
    patterns = {key: (rule[3], items[key]) for key, rule in RULES.items()}
    patterns.update({key: (rule, items[key]) for key, (_, rule) in CONSTANTS.items()})
    patterns["max_nonterminal"] = ("pub const MAX_NONTERMINAL_ATTEMPTS: u16 = 16;", items["max_nonterminal"])
    values = capture(patterns)
    ops = {"<": "<", "<=": "≤", ">": ">", ">=": "≥", "!=": "≠", "==": "="}
    def op(name):
        return ops[values[name + "_op"]]

    return f"""import ParliamentUpgrade.RestoreSource

/-! Generated from Core's restored-attempt height checks. Heights project the
unsigned fields, erasing positions and timestamps. Every realized anchor inspected
by the native method is represented. The full World gate binds the same attempt
map to both validation passes, with separate observations for external services. -/
-- Rust: {ELECTION}::pub(super) fn draw(
-- Rust: {ATTEMPT}::pub(crate) fn validate_restored_height_v1(
-- Rust: {ATTEMPT}::pub(crate) fn validate_restored_retry_v1<
-- Rust: {WORLD}::pub(crate) fn validate_cut(
-- Rust: {WORLD}::fn validate_sccp_proposals(
-- Rust: {WORLD}::fn restore_attempt_refusal(
-- Rust: {WORLD}::fn validate_runtime_enactments(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub(crate) fn supports_production_effect(
-- Rust: crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(crate) fn require_production_support(
-- Rust: {WORLD}::fn restore_digest_refusal(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/ballot_capacity.rs::pub(crate) fn validated_parameters(
-- Rust: {WORLD}::pub(crate) fn election_credentials(
-- Rust: {WORLD}::pub(crate) fn derived_due_index(

namespace ParliamentUpgrade.SnapshotHeight
open RestoreRust (Row)

structure Closure where
  opening : Nat
  clock : Nat
  closed : Nat
  deriving Inhabited

def Closure.ofBallot (r : BindingRust.BallotRecord) : Closure :=
  ⟨r.openingHeight, r.clockHeight, r.closeHeight⟩

structure Election where
  requested : Nat
  pulse : Nat
  closed : Option Nat
  deriving Inhabited

/-- Preserve the first assent request's historical count. Its coverage
belongs to structural validation and has no effect on the height checks. -/
inductive GenerationStatus
  | awaitingPulse
  | capacityEvidence
  | drawn (atHeight : Nat)
  | assentAwaitingPulse (eligible : Nat)
  | assentDrawn (eligible atHeight : Nat)
  deriving Inhabited

structure Generation where
  requested : Nat
  slot : Nat
  status : GenerationStatus
  elections : List Election
  deriving Inhabited

/-- The draw accessor is shared by the slot and election pulse checks. -/
def Generation.drawnAt (g : Generation) : Option Nat :=
  match g.status with
  | .drawn h | .assentDrawn _ h => some h
  | _ => none

structure Body where
  sealedAt : Nat
  requested : Nat
  pulse : Nat
  phases : List Nat
  conclusion : Option Nat
  deriving Inhabited

inductive Rejection
  | ballot (closure : Closure)
  | confirmationCapacity (closure : Closure)
  | publicFinding (atHeight : Nat)
  | exhausted (atHeight : Nat)
  | requestLapsed (atHeight : Nat)
  deriving Inhabited

structure Facts where
  qualificationStart : Option Nat := none
  qualificationEnd : Option Nat := none
  generations : List Generation := []
  bodies : List Body := []
  rejection : Option Rejection := none
  execution : Option Nat := none
  deriving Inhabited

def future (cut anchorHeight : Nat) : Bool := decide (anchorHeight {op("anchor")} cut)

def futureClosure (cut : Nat) (c : Closure) : Bool :=
  future cut c.opening || decide (c.clock {op("clock")} cut) || future cut c.closed

def futureBinding (cut : Nat) (row : Row) : Bool :=
  decide (row.1.requestHeight {op("binding_request")} cut) ||
  decide (row.1.pulseHeight {op("binding_pulse")} cut) ||
  decide (row.1.height {op("result")} cut) ||
  match row.2 with
  | .ballot b => futureClosure cut (.ofBallot b.record)
  | .finding .. => false

def futureGeneration (cut : Nat) (g : Generation) : Bool :=
  decide (g.requested {op("gen_request")} cut) ||
  (g.drawnAt.any fun a => decide (g.slot {op("slot")} cut) || future cut a) ||
  g.elections.any fun e => decide (e.requested {op("election_request")} cut) ||
    (g.drawnAt.isSome && decide (e.pulse {op("election_pulse")} cut)) || e.closed.any (future cut)

def futureBody (cut : Nat) (b : Body) : Bool :=
  future cut b.sealedAt || decide (b.requested {op("body_request")} cut) ||
  decide (b.pulse {op("body_pulse")} cut) || b.phases.any (future cut) || b.conclusion.any (future cut)

def futureRejection (cut : Nat) : Rejection → Bool
  | .ballot c | .confirmationCapacity c => futureClosure cut c
  | .publicFinding h | .exhausted h | .requestLapsed h => future cut h

def validate (cut : Nat) (facts : Facts) (results : List Row) (certificate : Option (List Row)) : Bool :=
  !(facts.qualificationStart.any (future cut) || facts.qualificationEnd.any (future cut) ||
    facts.generations.any (futureGeneration cut) || facts.bodies.any (futureBody cut) ||
    results.any (futureBinding cut) || facts.rejection.any (futureRejection cut) ||
    certificate.any (fun rows => rows.any (futureBinding cut)) || facts.execution.any (future cut))

structure StoredAttempt where
  id : Nat
  facts : Facts
  results : List Row
  certificate : Option (List Row)

/-- The remaining World validations may independently refuse. This projection records
success only and reads all (table key, attempt) pairs from the same committed cut. -/
def validateCut (cut : Nat) (tablesSelected remaining : Bool) (attempts : List (Nat × StoredAttempt)) : Bool :=
  tablesSelected && (attempts.all fun (key, a) => key == a.id && validate cut a.facts a.results a.certificate) &&
  remaining

/-- A World board carries its complete raw record through the boxed payload. Its remaining
fields project the height checks and the attempt used to group the credential inputs. -/
structure Board where
  scope : Nat
  owner : Nat
  payload : Nat
  opening : Option Nat
  casting : Option Nat
  entryHeights : List Nat
  closure : Option Closure
  deriving Inhabited

def boardAdmitted (height : Nat) (known : Nat → Bool) (b : Board) : Bool :=
  !(b.opening.any (future height) || b.casting.any (future height) ||
    b.entryHeights.any (future height) || b.closure.any (futureClosure height)) &&
  !(b.opening.any (fun opened => decide (opened < height)) && b.casting.isNone) && known b.owner

abbrev BootstrapId := Nat × Nat
abbrev Registrations := List (Nat × Nat)

/-- Pure projections and primitive observations for one immutable World snapshot.
Lists enumerate native maps in key order. Local refusal is observable as unsuccessful
validation. For the authority reader, outer none is failure and some none is absence. -/
structure WorldChecks (A : Type) where
  /-- Installation on the selected family in MEMBERS order. None is a local read failure. -/
  installed : Option (Fin 5 → Bool)
  registrations : Registrations
  /-- Height and full Network input index projected from a boxed credential record. -/
  registrationSource : Nat → Nat × Nat
  boards : List Board
  due : List (Nat × List Nat)
  receipts : List (Nat × Nat)
  accepted : A → List Nat
  terminal : A → Bool
  production : A → Bool
  supportedKind : A → Bool
  /-- Mandatory retained-motion, qualification, recusal and predecessor check for economic attempts. -/
  economicAdmission : Nat → List (Nat × A) → A → Bool
  /-- The proposer's canonical account on an economic attempt, absent for other kinds. -/
  economicProposer : A → Option Nat
  /-- Selected G3 owner and unrestricted production handlers on this cut. -/
  productionSupport : Bool
  /-- The retry validator observes the exact predecessor in the same immutable map. -/
  retry : List (Nat × A) → A → Bool
  /-- Observations of the same cut's live budgets, due index and proposal projection. -/
  capacity : List (Nat × A) → List (Nat × List Nat) → Bool
  sccpProposals : Nat → List (Nat × A) → Bool
  /-- Native receipt joins and admission in canonical order at each original height. -/
  enactments : Nat → List (Nat × A) → List (Nat × Nat) → Bool
  chain : Nat
  purpose : A → Option BootstrapId
  authority : Nat → Nat → Nat → Option (Option BootstrapId)
  credentials : Nat → Nat → A → (List Nat → Registrations) → List Board → Bool

def tablesAdmitted (w : WorldChecks A) (attempts : List (Nat × A)) : Bool :=
  w.installed.any fun has => (has 0 || attempts.isEmpty) && (has 1 || w.registrations.isEmpty) &&
    (has 2 || w.boards.isEmpty) && (has 3 || w.due.isEmpty) && (has 4 || w.receipts.isEmpty)

def openProposers (w : WorldChecks A) (attempts : List (Nat × A)) : List Nat :=
  attempts.filterMap fun (_, a) => if w.terminal a then none else w.economicProposer a

def derivedDue (w : WorldChecks A) (attempts : List (Nat × A)) : List (Nat × List Nat) :=
  attempts.filterMap fun (id, a) => if w.terminal a then none else
    some (id, (w.boards.filter (fun b => b.owner == id)).map Board.scope)

def electionCredentials (r : Registrations) (accepted : List Nat) : Registrations :=
  accepted.filterMap fun a => (r.lookup a).map (fun value => (a, value))

def registrationSources (w : WorldChecks A) : List (Nat × Nat) :=
  w.registrations.map (fun pair => w.registrationSource pair.2)

def sourcePositionsAdmitted (w : WorldChecks A) : Bool :=
  decide (registrationSources w).Nodup &&
    (registrationSources w).all (fun slot => decide (slot.2 < 2^32))

def authorize (w : WorldChecks A) (network height : Nat) (a : A) (cached : Option BootstrapId) :
    Option (Option BootstrapId) := do
  match w.purpose a with
  | none => return cached
  | some required =>
    let found ← match cached with
      | none => w.authority w.chain network height
      | some _ => pure cached
    guard (found = some required)
    return found

/-- Structural validation precedes the authority read and the credentials check. A
consumed board group is removed before the next attempt just as in the native map. -/
def checkWorldAttempts (cut network : Nat) (structural : Nat → A → Bool) (w : WorldChecks A) :
    List (Nat × A) → Option BootstrapId → List Board → Bool
  | [], _, _ => true
  | (key, a) :: tail, cached, boards =>
    structural network a && (authorize w network cut a cached).any (fun next =>
      w.credentials network cut a (electionCredentials w.registrations)
        (boards.filter (fun b => b.owner == key)) &&
      checkWorldAttempts cut network structural w tail next (boards.filter (fun b => b.owner != key)))

/-- Success projection of the production World check. The compared due rows are in
map order. The dedicated simulator mutation is disabled on the production path. -/
def validateWorldCut (cut network : Nat) (heights : A → StoredAttempt) (structural : Nat → A → Bool)
    (w : WorldChecks A) (attempts : List (Nat × A)) : Bool :=
  let accepted := attempts.flatMap (fun pair => w.accepted pair.2)
  tablesAdmitted w attempts &&
    decide (openProposers w attempts).Nodup &&
    (attempts.all fun pair => w.economicAdmission network attempts pair.2 &&
      (!w.production pair.2 || (w.supportedKind pair.2 && (w.terminal pair.2 || w.productionSupport)))) &&
    decide (w.due.length ≤ 16) &&
    (attempts.all fun (key, a) => let st := heights a
      key == st.id && validate cut st.facts st.results st.certificate) &&
    w.due == derivedDue w attempts &&
    ((w.installed.any fun has => !has 0 || w.capacity attempts w.due) &&
      w.sccpProposals network attempts && w.enactments cut attempts w.receipts) &&
    (w.registrations.all fun pair => accepted.contains pair.1) &&
    sourcePositionsAdmitted w &&
    (w.boards.all fun b => boardAdmitted cut (fun id => attempts.any (fun pair => pair.1 == id)) b) &&
    checkWorldAttempts cut network (fun n a => structural n a && w.retry attempts a)
      w attempts none w.boards

end ParliamentUpgrade.SnapshotHeight
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        generated = generate()
        if args.write:
            OUTPUT.write_text(generated)
        elif OUTPUT.read_text() != generated:
            raise ValueError("stale snapshot-height translation")
    except (KeyError, ValueError, OSError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"{err}\n")
    print("Checked the committed snapshot height bound on Parliament attempts and certificate rows.")


if __name__ == "__main__":
    main()
