#!/usr/bin/env python3
"""Lower complete G3 Rust function token trees to the Lean transaction projection.

rustc matches the signatures, delimiters, call arguments, branches and statement
order. Unknown syntax fails closed. The vocabulary below is the trusted shallow
translation for this projection. G3Rust.lean proves its output against Enactment.
"""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path
import subprocess
import sys
import tempfile

from sumeragi_rust_source import _declaration, _source_code, _token_pattern, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/G3RustProgram.lean"
DISPATCH = "crates/iroha_core/src/governance/parliament_anonymous/world_pass.rs"
PASS = "crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs"
SCCP = "crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/sccp.rs"
ECONOMICS = "crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/economics.rs"
ROLL = "crates/iroha_core/src/governance/economic_authority/roll.rs"
LINEAGE = "crates/iroha_core/src/governance/economic_authority/lineage.rs"
OFFICES = "crates/iroha_core/src/governance/economic_authority/offices.rs"
ROLL_MODEL = "crates/iroha_data_model/src/governance/economics/roll.rs"
AUTHORITY = "crates/iroha_core/src/governance/economic_authority.rs"
GUIDANCE = "crates/iroha_data_model/src/governance/economics/guidance.rs"
QUOTA = "crates/iroha_data_model/src/governance/economics/guidance/quota.rs"
CAPITAL = "crates/iroha_data_model/src/governance/economics/guidance/capital.rs"
PAID_COST = "crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs"
FINANCE = "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs"
BOOK = "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs"
ORDER = "crates/iroha_data_model/src/governance/economics/order.rs"
LOAN = "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs"
ORIGIN = "crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs"
AUTHORITY_MODEL = "crates/iroha_data_model/src/governance/economics/authority.rs"
TABLES = "crates/iroha_core/src/state/parliament_anonymous_tables.rs"
ATTEMPT = "crates/iroha_core/src/governance/parliament_anonymous.rs"
CERT = "crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs"
PURPOSE = "crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs"
EFFECT = "crates/iroha_core/src/runtime/change_set/anonymous.rs"
STATE = "crates/iroha_core/src/state.rs"
STORAGE = "crates/mv/src/storage.rs"
DEFERRED = "crates/mv/src/storage/deferred_transaction.rs"

MODULES = {
    "crates/iroha_core/src/governance/mod.rs": ("pub mod parliament_anonymous;", "pub mod economic_authority;"),
    ATTEMPT: ("pub(crate) mod world_pass;",),
    DISPATCH: ("mod runtime_upgrade;",),
    PASS: ("mod sccp;", "mod economics;"),
    "crates/iroha_core/src/runtime.rs": ("pub(crate) mod change_set;",),
    "crates/iroha_core/src/runtime/change_set.rs": ("pub(crate) mod anonymous;",),
    STATE: ("pub(crate) mod governance_start;", "pub(crate) mod parliament_anonymous_tables;", """use mv::{
        Key as MvKey, Value as MvValue,
        cell::{Block as CellBlock, Cell, Transaction as CellTransaction, View as CellView},
        storage::{Block as StorageBlock, DeferredTransaction as WorldMap, Storage,
            Transaction as StorageTransaction, View as StorageView,},
    };""", """macro_rules! apply_world_fields {
    ($($owner:ident.$field:ident.$method:ident();)+) => {
        $($owner.$field.$method();)+
        $(apply_world_fields!(@finish $owner.$field, $method);)+
    };
    (@finish $owner:ident.$field:ident, apply) => {};
    (@finish $owner:ident.$field:ident, apply_in_place) => {
        ::std::mem::forget::<WorldMap<'_, '_, _, _>>($owner.$field);
    };
}"""),
    "crates/mv/src/lib.rs": ("pub mod storage;",),
    STORAGE: ("pub use block::{Block, Transaction};",
              '#[path = "storage/deferred_transaction.rs"] mod deferred_transaction;',
              "pub use deferred_transaction::{DeferredTransaction, ValueIter, ValueScratch, ValueTransaction};"),
    DEFERRED: ("""use super::{
        Block, Key, StorageReadOnly, StorageWriterState, TouchedEntry, Transaction, Value, View,
        advance_unopened_checked,
    };""",),
    "crates/iroha_data_model/src/governance/mod.rs": ("pub mod anonymous_ballot;", "pub mod economics;"),
    "crates/iroha_data_model/src/governance/economics.rs": ("pub mod guidance;", "pub mod authority;", "pub mod roll;", "mod order;"),
    AUTHORITY: ("mod roll;", "mod lineage;", "mod offices;"),
    ROLL_MODEL: ("pub const ROBUST_JURY_SEATS_V1: u16 = 4;",
                 "pub const SMALLEST_ROLL_V1: u16 = 3 * 2 * ROBUST_JURY_SEATS_V1;",
                 "pub const MOTION_WINDOW_MS_V1: u64 = 90 * 24 * 60 * 60 * 1_000;"),
    GUIDANCE: ("mod quota;", "mod capital;", "mod paid_cost;", "pub const BASIS: u64 = 10_000;"),
    "crates/iroha_core/src/smartcontracts/isi/mod.rs": ("pub mod producer_finance;",),
    FINANCE: ("mod book;", "mod origin;", "mod loan;"),
    "crates/iroha_data_model/src/governance/anonymous_ballot.rs": (
        "mod purpose;", "mod governance_certificate;", "pub const MAX_SEALED_SEATS_V1: u16 = 1_000;",
    ),
}

# A WorldMap entry can remain unopened or own a rollback journal. Check the
# forwarding code down to the ordinary transaction primitive. A change to the
# private apply_initialized helper cannot be detected at World::apply alone.
DEFERRED_IMPL = "impl <'block, 'store, K: Key, V: Value> DeferredTransaction<'block, 'store, K, V>"
DEFERRED_METHODS = {
    "open_journal": """pub fn journal_mut(&mut self) -> &mut Transaction<'block, K, V> {
        self.journal.get_or_insert_with(|| {
            let parent = self.parent.take().expect("original deferred map parent");
            Box::new(parent.transaction())
        })
    }""",
    "insert_row": """pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.journal_mut().insert(key, value)
    }""",
    "drain_slot": """#[inline(always)] pub fn apply_in_place(&mut self) {
        if let Some(parent) = self.parent.take() {
            advance_unopened_checked(parent.failed, &mut parent.failed, &mut parent.applied_transactions,);
        } else {
            Self::apply_initialized(self.journal.take().expect("original deferred map parent"));
        }
        let Self { parent, journal } = self;
        debug_assert!(parent.is_none() && journal.is_none());
    }""",
    "commit_journal": """#[cold] #[inline(never)]
        #[expect(clippy::boxed_local,
            reason = "move the journal out of its box here to keep it off the inlined World caller's stack"
        )]
        fn apply_initialized(journal: Box<Transaction<'_, K, V>>) {
            journal.apply();
        }""",
}
WORLD_MAP_ROWS = {
    "economic_records": "String, Vec<u8>",
    "parliament_anonymous_attempts": "GovernanceAttemptId, AnonymousParliamentAttemptStateV1",
    "parliament_anonymous_runtime_enactments": "GovernanceAttemptId, RuntimeEnactmentReceiptV1",
    "runtime_change_sets": """iroha_data_model::runtime::lifecycle::ChangeSetId,
        iroha_data_model::runtime::lifecycle::ChangeSetRecordV1,""",
}

# For each node the surrounding signature and the entire executable body are consumed.
# The names below select an unconditional function and its direct inherent impl.
ITEMS = {
    "clock": (CERT, "AnonymousGovernanceCertificateV1", "#[must_use] pub fn enact_at_ms("),
    "due": (ATTEMPT, None, "fn execution_is_due("),
    "recognized": (PURPOSE, "ParliamentNetworkBootstrapV1", "#[must_use] pub fn is_recognized("),
    "validate": (PURPOSE, "ParliamentBallotPurposeV1", "fn validate_with("),
    "purpose": (PURPOSE, "ParliamentBallotPurposeV1", "fn require_production_with("),
    "purpose_call": (PURPOSE, "ParliamentBallotPurposeV1", "pub fn require_production("),
    "cert_call": (CERT, "AnonymousGovernanceCertificateV1", "pub fn require_production("),
    "gate": (ATTEMPT, "AnonymousParliamentAttemptStateV1", "fn certificate_for_execution("),
    "head": (EFFECT, None, "pub(crate) fn expected_head("),
    "scheduled_row": ("crates/iroha_core/src/runtime/change_set.rs", None, "fn scheduled("),
    "admit": (EFFECT, None, "fn admit("),
    "global_root": (EFFECT, None, "pub(crate) fn require_global("),
    "finish": (ATTEMPT, "AnonymousParliamentAttemptStateV1", "fn finish_execution("),
    "mark_ok": (ATTEMPT, "AnonymousParliamentAttemptStateV1", "pub fn mark_enacted("),
    "mark_no": (ATTEMPT, "AnonymousParliamentAttemptStateV1", "pub fn mark_execution_failed("),
    "mark_stale": (ATTEMPT, "AnonymousParliamentAttemptStateV1", "pub fn mark_superseded("),
    "enact": (EFFECT, None, "pub(crate) fn enact("),
    "stored": (DISPATCH, None, "fn stored_attempt("),
    "store": (TABLES, None, "pub(crate) fn store_attempt("),
    "store_pass": (DISPATCH, None, "fn store_pass_attempt("),
    "sccp_proposal": (TABLES, None, "pub(crate) fn sccp_proposal<"),
    "authenticate": (SCCP, None, "pub(super) fn authenticate<"),
    "sccp_enact": (SCCP, "impl Authenticated<'_>", "pub(super) fn enact("),
    "economic_room": (GUIDANCE, None, "pub fn reserve_room("),
    "economic_uncovered": (GUIDANCE, None, "#[must_use] pub const fn uncovered("),
    "economic_qualified": (AUTHORITY, None, "pub(crate) fn qualified("),
    "economic_binds": (AUTHORITY, None, "pub(crate) fn binds("),
    "economic_ballots_bind": (AUTHORITY, None, "pub(crate) fn ballots_bind("),
    "economic_enrollment": (AUTHORITY_MODEL, "EconomicActionV1", "pub fn check_enrollment("),
    "economic_authorization": (AUTHORITY_MODEL, "AuthorizationV1", "pub fn validate("),
    "economic_movement": (ORIGIN, None, "fn movement("),
    "economic_origin_bound": (ORIGIN, None, "fn bound("),
    "economic_post": (ORIGIN, None, "pub(super) fn post("),
    "economic_funding": (AUTHORITY, None, "fn loan_funding("),
    "economic_activation": (AUTHORITY, None, "fn require_activation("),
    "economic_predecessor": (AUTHORITY, None, "fn previous_stage("),
    "economic_link": (AUTHORITY, None, "fn predecessor<"),
    "economic_roll_range": (ROLL_MODEL, "RollSizeV1", "pub fn new("),
    "economic_roll_quorum": (ROLL_MODEL, "RollSizeV1", "#[must_use] pub const fn two_thirds("),
    "economic_pool": (ROLL_MODEL, "RollSizeV1", "#[must_use] pub const fn assembly_people("),
    "economic_check_present": (ROLL_MODEL, "RollSizeV1", "pub fn check_present("),
    "economic_attempt_of": (LINEAGE, None, "pub(super) fn attempt_of("),
    "economic_taken": (ROLL, None, "fn taken<"),
    "economic_roll_of": (ROLL, None, "fn roll_of<"),
    "economic_assembly": (ROLL, None, "fn assembly("),
    "economic_filter": (ROLL, None, "pub(crate) fn voters("),
    "economic_ballots_needed": (ROLL, None, "pub(super) fn ballots_needed("),
    "economic_decided": (LINEAGE, None, "fn citizens_decided("),
    "economic_repeatable": (LINEAGE, None, "pub(super) fn repeatable("),
    "economic_window": (LINEAGE, None, "fn window_end("),
    "economic_later": (LINEAGE, None, "pub(super) fn later_stage_in_time("),
    "economic_retry": (LINEAGE, None, "pub(super) fn retry_in_time("),
    "economic_round": (LINEAGE, None, "pub(super) fn round_in_time("),
    "economic_slots": (LINEAGE, None, "pub(crate) fn slot_limit("),
    "economic_final": (AUTHORITY_MODEL, "EconomicStageV1", "#[must_use] pub const fn final_stage("),
    "economic_book": (BOOK, "Book", "pub(super) fn validate("),
    "economic_ready": (BOOK, "Book", "pub(super) fn administration_ready("),
    "economic_fund": (BOOK, "Book", "pub(super) fn fund_administration("),
    "economic_successor": (BOOK, "Book", "pub(super) fn successor("),
    "economic_close": (BOOK, "Book", "pub(super) fn close_administration("),
    "economic_admits": (BOOK, "Book", "pub(super) fn admits("),
    "economic_assess": (CAPITAL, "CapitalV1", "pub fn assess("),
    "economic_quota": (QUOTA, "PathPolicyV1", "pub fn quota("),
    "economic_guidance": (BOOK, "Book", "pub(super) fn guidance_period("),
    "economic_quarter": (QUOTA, None, "pub fn quarter_close("),
    "economic_projection": (QUOTA, None, "pub fn project_schedule("),
    "economic_schedule": (BOOK, "Book", "fn schedule("),
    "economic_ceil": (GUIDANCE, None, "pub fn mul_ceil("),
    "economic_clear": (PAID_COST, "PaidBatchV1", "pub fn clear("),
    "economic_seal": (BOOK, "Book", "pub(super) fn seal_clearing("),
    "economic_availability": (BOOK, "Book", "pub(super) fn check_seal_availability("),
    "economic_clearing_key": (FINANCE, None, "fn clearing_key("),
    "economic_titles": (FINANCE, None, "fn encumbered_titles("),
    "economic_encumbrances": (FINANCE, None, "fn encumbrances("),
    "economic_paid": (LOAN, "Loan", "pub(super) fn has_paid("),
    "economic_retained": (LOAN, "Loan", "pub(super) fn retained("),
    "economic_deadline": (LOAN, "Loan", "fn reservation_deadline("),
    "economic_review_at": (ORDER, "CommitmentV1", "pub fn review_at("),
    "economic_calendar": (ORDER, "CommitmentV1", "#[must_use] pub fn has_commissioning_window("),
    "economic_resolved": (LOAN, "Loan", "fn draws_resolved("),
    "economic_counts": (BOOK, "Book", "pub(super) fn clearing_outcomes("),
    "economic_award": (BOOK, "Book", "pub(super) fn check_award("),
    "economic_purpose": (BOOK, "Book", "pub(super) fn requires_commissioning("),
    "economic_reserve": (BOOK, "Book", "pub(super) fn reserve("),
    "economic_discharge": (BOOK, "Book", "pub(super) fn discharge("),
    "economic_can_release": (BOOK, "Book", "pub(super) fn can_release("),
    "economic_authenticate": (ECONOMICS, None, "pub(super) fn authenticate<"),
    "economic_enact": (ECONOMICS, "impl Authenticated<'_>", "pub(super) fn enact("),
    "selected": (PASS, "SelectedResultOwner", "fn of("),
    "unavailable": (PASS, None, "fn require_result_profile("),
    "world": ("crates/iroha_core/src/state.rs", "impl WorldTransaction<'_, '_>", "#[allow(clippy::too_many_lines)] pub fn apply(mut self: Box<Self>)"),
    "prepared": ("crates/iroha_core/src/state.rs", "impl StateTransaction<'_, '_>", "#[allow(clippy::too_many_lines, clippy::inline_always)] #[inline(always)] fn apply_prepared(self)"),
    "preflight": ("crates/iroha_core/src/state.rs", "impl StateTransaction<'_, '_>", "fn prepare_apply("),
    "physical": ("crates/iroha_core/src/state/governance_start.rs", "impl StateTransaction<'_, '_>", "pub(crate) fn publish_parliament_enactment("),
    "publish": (PASS, None, "fn produce("),
    "prepare": (PASS, None, "fn with_prepared<"),
    "apply": (PASS, None, "pub(super) fn apply("),
    "dispatch": (DISPATCH, None, "fn apply(state: &mut StateBlock<'_>, item: GovernancePassItemV1,"),

}

HEADER = """import ParliamentUpgrade.Enactment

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

"""
TYPES = """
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

"""

# A rule is a complete rustc token-tree pattern and an ordered list of literal Lean
# strings or recursive lowering calls. There is no catch-all for unrecognized Rust.
RULES: dict[str, list[tuple[str, list[str | tuple[str, str]]]]] = {}


def rule(category, pattern, *pieces):
    RULES.setdefault(category, []).append((pattern, list(pieces)))


def more(category, pattern, *pieces):
    rule(category, pattern + " $($tail:tt)*", *pieces, (category, "$($tail)*"))


def function(category, signature, header, statements):
    rule(category, signature + " { $($body:tt)* }", header, (statements, "$($body)*"), "\n\n")


rule("clock", """#[must_use] pub fn enact_at_ms(&self) -> Option<u64> {
    self.certified_at()?.timestamp_ms.checked_add(self.policy.lifecycle_policy.enactment_delay_ms)
}""", """def rustClock (cert : Certificate) : Option Nat :=
  let sum := cert.closed.time + cert.delay
  if sum ≤ u64Max then some sum else none

""")
function("due", """fn execution_is_due(certificate: &AnonymousGovernanceCertificateV1,
    at: GovernanceAnchorV1,) -> Result<(), AnonymousParliamentErrorV1>""",
    "def rustDue (cert : Certificate) (atPass : Anchor) : Option Unit := do\n", "time_stmt")
more("time_stmt", """let (Some(certified_at), Some(due_ms)) =
    (certificate.certified_at(), certificate.enact_at_ms()) else {
    return Err(AnonymousParliamentErrorV1::NotCertified); };""",
    "  let closed := cert.closed\n  let deadline ← rustClock cert\n")
more("time_stmt", """let follows = at.height > certified_at.height ||
    (at.height == certified_at.height && at.timestamp_ms == certified_at.timestamp_ms &&
    at.position > certified_at.position);""", """  let follows := atPass.height > closed.height ||
    (atPass.height == closed.height && atPass.time == closed.time && atPass.position > closed.position)
""")
more("time_stmt", "if !follows {return Err(AnonymousParliamentErrorV1::ExecutionAnchor);}",
     "  guard follows\n")
more("time_stmt", """if at.timestamp_ms < due_ms {return Err(
    AnonymousParliamentErrorV1::EnactmentNotDue {due_ms, now_ms: at.timestamp_ms,});}""",
    "  guard (!(atPass.time < deadline))\n")
rule("time_stmt", "Ok(())", "  pure ()")
rule("recognized", """#[must_use] pub fn is_recognized(&self) -> bool {
    (self.authorization_digest == TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1 || self.authorization_digest == TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1 || self.authorization_digest == GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1) && self.plan != [0;32]
}""", """def rustRecognized (c : Context) (authorization plan : Nat) : Bool :=
  (authorization == c.ownerAuthorization || authorization == c.otherOwnerAuthorization ||
    authorization == c.operatorAuthorization) && plan != 0

""")
rule("validate", """fn validate_with(&self, qualification: Option<Digest512>,) ->
    Result<(), ParliamentBallotPurposeErrorV1> { match self {
    Self::CandidateTesting(policy) => policy.validate().map_err(|_| ParliamentBallotPurposeErrorV1::UnsupportedCandidate),
    Self::Qualified(digest) if qualification == Some(*digest) => Ok(()),
    Self::Qualified(_) => Err(ParliamentBallotPurposeErrorV1::Unqualified),
    Self::NetworkBootstrap(bootstrap) if bootstrap.is_recognized() => Ok(()),
    Self::NetworkBootstrap(_) => {Err(ParliamentBallotPurposeErrorV1::UnauthorizedNetworkBootstrap)}
    }}""", """def rustValidate (c : Context) (candidatePolicyOK : Bool) : Purpose → Bool
  | .candidate => candidatePolicyOK
  | .qualified digest => c.qualification == some digest
  | .bootstrap a p => rustRecognized c a p

""")
rule("purpose", """fn require_production_with(&self, qualification: Option<Digest512>,) ->
    Result<(), ParliamentBallotPurposeErrorV1> { match self {
    Self::CandidateTesting(_) => Err(ParliamentBallotPurposeErrorV1::CandidateTesting),
    Self::Qualified(_) | Self::NetworkBootstrap(_) => self.validate_with(qualification),
    }}""", """def rustProduction (c : Context) (purpose : Purpose) : Bool :=
  match purpose with
  | .candidate => false
  | .qualified _ | .bootstrap .. => rustValidate c false purpose

""")
rule("purpose_call", """pub fn require_production(&self) -> Result<(), ParliamentBallotPurposeErrorV1>
    {self.require_production_with(PARLIAMENT_BALLOT_QUALIFICATION_V1)}""",
    "-- The release qualification is the Context.qualification projection.\n")
rule("cert_call", """pub fn require_production(&self) -> Result<(), ParliamentBallotPurposeErrorV1>
    {self.purpose.require_production()}""", "-- The certificate delegates to its stored purpose.\n")
function("gate", """fn certificate_for_execution(&self, governance_attempt_id: GovernanceAttemptId,
    at: GovernanceAnchorV1,) -> Result<&AnonymousGovernanceCertificateV1, AnonymousParliamentErrorV1>""",
    """def rustGate (c : Context) (cert : Certificate) (rows : Rows) : Option Unit := do
""", "gate_stmt")
more("gate_stmt", """if governance_attempt_id != self.attempt.id {
    return Err(AnonymousParliamentErrorV1::WrongAttempt);}""", "  guard (c.requestedAttempt == cert.attempt)\n")
more("gate_stmt", """let certificate = match (&self.certificate, self.attempt.status) {
    (Some(certificate), GovernanceAttemptStatusV1::Certified) => certificate,
    _ => return Err(AnonymousParliamentErrorV1::NotCertified),};""", "  guard rows.terminal.isNone\n")
more("gate_stmt", "certificate.require_production()?;", "  guard (rustProduction c cert.purpose)\n")
more("gate_stmt", "execution_is_due(certificate, at)?;", "  rustDue cert c.atPass\n")
rule("gate_stmt", "Ok(certificate)", "  pure ()")

rule("head", """pub(crate) fn expected_head(proposal: &RuntimeUpgradeProposal,
    state: &StateTransaction<'_, '_>,) -> Attempt<GovernanceExpectedHeadV1> {
    use iroha_data_model::governance::types::{GovernanceExpectedHeadAbsentV1,
    GovernanceExpectedHeadPresentV1, checked_runtime_upgrade_subject_id_v1,};
    let subject_id = checked_runtime_upgrade_subject_id_v1(&proposal.action)
       .map_err(|original| canonical_decode_attempt_error(original, invalid))?;
    let change = match &proposal.action {RuntimeUpgradeActionV1::Schedule(change) => id(change)?,
       RuntimeUpgradeActionV1::Cancel(id) => *id,};
    let Some(record) = state.world.runtime_change_sets.get(&change) else {
      return Ok(GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {subject_id},));};
    let head_root = iroha_data_model::governance::checked_fingerprint(
      iroha_data_model::governance::PARLIAMENT_EXPECTED_HEAD_ROOT_V1, record,)
      .map_err(|original| canonical_decode_attempt_error(original, invalid))?;
    if head_root == [0;32] {return Err(invalid($msg:literal).into());}
    Ok(GovernanceExpectedHeadV1::Present(GovernanceExpectedHeadPresentV1 {
      subject_id, version: 1, head_root,},))
    }""", """def rustHead (c : Context) (row : Option Record) : Option (Option Nat) := do
  let some record := row | return none
  let hash ← c.fingerprint record
  if hash == 0 then none else return some hash

""")
rule("scheduled_row", """fn scheduled(state_transaction: &crate::state::StateTransaction<'_, '_>,
    id: &ChangeSetId,) -> Result<ChangeSetRecordV1, Error> {
    match state_transaction.world.runtime_change_sets.get(id) {
      Some(record) if record.status == ChangeSetStatusV1::Scheduled => Ok(record.clone()),
      _ => Err(Error::InvariantViolation(format!("change set {id} is not scheduled").into(),)),}
    }""", """def rustScheduled (row : Option Record) : Option Record := do
  let r ← row
  if r.status == .scheduled then return r else none

""")
# The residual admission body is explicitly opaque. The theory quantifies its result
# through c.admitSchedule, including codec, selection, native and timeline checks.
rule("admit", """fn admit(change: &ChangeSetV1, notice: RuntimeNoticeV1, state: &StateTransaction<'_, '_>,)
    -> Attempt<(ChangeSetId, bool)> {
    if change.network != state.network_id || change.root != RootScopeV1::Universal {
      return Err(invalid($root:literal).into());}
    if change.effective_height < state._curr_block.height().get().saturating_add(notice.blocks) {
      return Err(invalid($notice:literal).into());}
    $($residual:tt)+ }""", """def rustEnvelope (c : Context) (change : Iroha.Isi.Runtime.ChangeSets.ChangeSet)
    (blocks : Nat) : Bool :=
  !(change.network != c.network || change.root != .universal) &&
    !(change.effective < satAdd c.atPass.height blocks)

""")
rule("global_root", """pub(crate) fn require_global(state: &StateTransaction<'_, '_>) -> Attempt<()> {
  let scope = crate::sumeragi::lanes::routing::read_routing_root_scope(&*state.world)
      .map_err(ExecutionAttemptError::Deferred)?;
  if scope != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global) {
    return Err(invalid($reason:literal,).into());}
  Ok(())}""", "-- A routing-root read can defer before a non-global scope is rejected.\n")
rule("finish", """fn finish_execution(&mut self, status: GovernanceAttemptStatusV1, at: GovernanceAnchorV1,
    outcome: AnonymousExecutionOutcomeV1,) {
    self.attempt.status = status; self.execution = Some(AnonymousExecutionV1 {at, outcome});}""",
    "-- Terminal markers assign the supplied status to the attempt.\n")
rule("mark_ok", """pub fn mark_enacted(&mut self, governance_attempt_id: GovernanceAttemptId,
   at: GovernanceAnchorV1,) -> Result<(), AnonymousParliamentErrorV1> {
    self.certificate_for_execution(governance_attempt_id, at)?;
    self.finish_execution(GovernanceAttemptStatusV1::Enacted, at, AnonymousExecutionOutcomeV1::Enacted,);
    Ok(())}""", "def markedEnacted : Verdict := .enacted\n")
rule("mark_no", """pub fn mark_execution_failed(&mut self, governance_attempt_id: GovernanceAttemptId,
   at: GovernanceAnchorV1,) -> Result<[u8;32], AnonymousParliamentErrorV1> {
    let certificate = self.certificate_for_execution(governance_attempt_id, at)?;
    let failure_root = checked_anonymous_execution_failure_root_v1(certificate, at)?;
    self.finish_execution(GovernanceAttemptStatusV1::ExecutionFailed, at,
      AnonymousExecutionOutcomeV1::ExecutionFailed(failure_root),);
    Ok(failure_root)}""", "def markedFailed : Verdict := .failed\n")
rule("mark_stale", """pub fn mark_superseded(&mut self, governance_attempt_id: GovernanceAttemptId,
   at: GovernanceAnchorV1, observed_head: GovernanceExpectedHeadV1,) -> Result<(), AnonymousParliamentErrorV1> {
    let certificate = self.certificate_for_execution(governance_attempt_id, at)?;
    head_supersedes(certificate, observed_head)?;
    self.finish_execution(GovernanceAttemptStatusV1::Superseded, at,
      AnonymousExecutionOutcomeV1::Superseded(observed_head),);
    Ok(())}""", "def markedSuperseded : Verdict := .superseded\n\n")

# Native success/rejection/deferral are distinct values. The admission primitive
# supplies the residual checks of anonymous::admit after its network/root/notice guards.
function("enact", """pub(crate) fn enact(state: &mut StateTransaction<'_, '_>,
    proposal: &RuntimeUpgradeProposal,) -> Attempt<()>""",
    """def rustNative (h : Host) (c : Context) (action : Action) (row : Option Record) : NativeResult := Id.run do
""", "native")
more("native", """use iroha_data_model::events::data::runtime_upgrade::{
    RuntimeUpgradeCanceled, RuntimeUpgradeEvent, RuntimeUpgradeScheduled,};""", "")
more("native", "require_global(state)?;", """  if !h.globalReadable then return .deferred h.dirtyRow
  if !c.global then return .rejected h.dirtyRow
""")
more("native", "let height = state._curr_block.height().get();", "  let height := c.atPass.height\n")
more("native", "let now_ms = block_ms(state);", "  let now := c.atPass.time\n")
more("native", """let event = match &proposal.action {
    RuntimeUpgradeActionV1::Schedule(change) => {$($schedule:tt)*}
    RuntimeUpgradeActionV1::Cancel(id) => {$($cancel:tt)*}
    };""", "  let result ← match action with\n  | .schedule change proposed notice => do\n",
    ("schedule", "$($schedule)*"), "  | .cancel _ => do\n", ("cancel", "$($cancel)*"))
more("schedule", """let (id, spartan) = admit(change, RuntimeNoticeV1 {blocks: 1, ..proposal.notice}, state,)?;
    let support_window_blocks = checked_support_window( change, if spartan { NonZeroU64::MIN } else { upgrade_policy(state)?.support_window_blocks }, )?;""",
    """    if !rustEnvelope c change 1 then
      return .rejected h.dirtyRow
    match c.admitSchedule change with
    | .defer => return .deferred h.dirtyRow
    | .reject => return .rejected h.dirtyRow
    | .accept => pure ()
""")
more("schedule", """if state.world.runtime_change_sets.get(&id).is_some() {
    return Err(invalid("change set already recorded").into());}""", "    if row.isSome then return .rejected h.dirtyRow\n")
more("schedule", """state.world.runtime_change_sets.insert(id, ChangeSetRecordV1 {
    change_set: change.clone(), status: ChangeSetStatusV1::Scheduled,
    proposed_ms: proposal.proposed_ms, approved_height: height, approved_ms: now_ms,
    notice: proposal.notice, support_window_blocks, attestations: Vec::new(),},);""",
    "    let record : Record := ⟨change, .scheduled, proposed, height, now, notice, c.supportWindow change, []⟩\n")
more("schedule", "crate::runtime::containment::record_review(&mut state.world, id, change, height);", "")
rule("schedule", "RuntimeUpgradeEvent::Scheduled(RuntimeUpgradeScheduled {id, effective_height: change.effective_height,})",
     "    pure (.ok (some record))\n")
more("cancel", "let mut record = scheduled(state, id)?;", """    let some record := rustScheduled row | return .rejected h.dirtyRow
""")
more("cancel", "record.status = ChangeSetStatusV1::Cancelled(height);",
     "    let record := { record with status := .cancelled height }\n")
more("cancel", "state.world.runtime_change_sets.insert(*id, record);", "    let row := some record\n")
rule("cancel", "RuntimeUpgradeEvent::Canceled(RuntimeUpgradeCanceled {id: *id, height})", "    pure (.ok row)\n")
more("native", "state.world.emit_events(core::iter::once(event));", "")
rule("native", "Ok(())", "  return result")

function("publish", """fn produce(selected: &SelectedResultOwner, prepared: PreparedRuntimeEnactment<'_, '_>,
    at: GovernanceAnchorV1, results: &mut RuntimeEnactmentResultsV1,) -> Result<(), PassError>""",
    """def rustPublish (h : Host) (c : Context) (before tx : Rows) (receipt : Receipt) : Publication := Id.run do
  let world := before
  let custody : Option Receipt := none
""", "pub_stmt")
more("pub_stmt", "let PreparedRuntimeEnactment { mut transaction, receipt, } = prepared;", "")
more("pub_stmt", "if receipt.anchor != at {return Err(PassError::World($msg:literal,));}",
     "  if receipt.atPass != c.atPass then return ⟨false, world, custody⟩\n")
more("pub_stmt", "let id = receipt.governance_attempt_id;", "")
more("pub_stmt", """if transaction.world.parliament_anonymous_runtime_enactments.get(&id).is_some()
    {return Err(PassError::World($msg:literal,));}""",
    "  if tx.receipt.isSome then return ⟨false, world, custody⟩\n")
more("pub_stmt", "transaction.world.parliament_anonymous_runtime_enactments.insert(id, receipt);",
     "  let tx := { tx with receipt := some receipt }\n")
more("pub_stmt", "transaction.require_storage_admission().map_err(PassError::Storage)?;",
     "  if !h.receiptStorage then return ⟨false, world, custody⟩\n")
rule("pub_stmt", "transaction.publish_parliament_enactment(selected, receipt, results)",
     "  return rustPhysical h c world tx receipt")

# Unprojected State fields are opaque. The three G3 table commits are selected from
# the actual ordered list of independent field applications in WorldTransaction::apply.
# All three projected tables drain their deferred journals in place. Keep
# both the table and terminal method in the grammar for every field.
# MODULES checks the macro itself, including the second pass over empty slots.
# The final transfers recycle the emptied event vectors in block-local scratch.
# Match their conditions and destinations exactly, after all table publications.
for method, body in DEFERRED_METHODS.items():
    # These implement the existing journal observation. No extra Lean step.
    rule(method, body, "")
rule("world", """#[allow(clippy::too_many_lines)] pub fn apply(mut self: Box<Self>) {
    if self.execution_deferral.borrow().is_refused() || !self.triggers.lifecycle_allows_apply() {return;}
    let Self {$($fields:tt)*} = self.as_ref();
    self.dataspace_catalog.apply();
    if !self.external_event_buf.is_empty() {self.external_event_sink.append(&mut self.external_event_buf);}
    apply_world_fields! { $(self.$field:ident.$method:ident();)+ }
    if self.external_event_buf.capacity() <= MAX_RETAINED_EVENT_CAPACITY {
        self.event_scratch.external = self.external_event_buf;
    }
    if self.internal_event_buf.is_empty()
        && self.internal_event_buf.capacity() <= MAX_RETAINED_EVENT_CAPACITY {
        self.event_scratch.internal = self.internal_event_buf;
    }
}""",
    """def rustWorldApply (h : Host) (world tx : Rows) : Rows := Id.run do
  if !h.executionReady || !h.triggerReady then return world
""", ("table_sequence", "$($field $method)*"), "  return world\n\n")
# Rust macro repetition emits the projected reads in exactly their original order.
rule("field", "economic_records apply_in_place", "  -- Economic journal applied alongside the G3 attempt and receipt.\n")
rule("field", "runtime_change_sets apply_in_place", "  let world := { world with record := tx.record }\n")
rule("field", "parliament_anonymous_attempts apply_in_place", "  let world := { world with terminal := tx.terminal }\n")
rule("field", "parliament_anonymous_runtime_enactments apply_in_place", "  let world := { world with receipt := tx.receipt }\n")
# A projected table must never fall through to the unrelated-field rules.
for table in WORLD_MAP_ROWS:
    rule("field", f"{table} $other:ident", ("compile_error", '"unexpected G3 map operation"'))
rule("field", "$other:ident apply", "")
rule("field", "$other:ident apply_in_place", "")
# Proof edits publish to the block dedup cache. The AXT loop reads the child's
# counter changes and advances existing entries in the block's next-counter map.
# Match both field bindings and the full loop before erasing that separate effect
# from the projection of the three Parliament World tables.
rule("prepared", """#[allow(clippy::too_many_lines, clippy::inline_always)] #[inline(always)] fn apply_prepared(self) {
    let Self {
        local_storage_refusal: _, canonical_runtime, native_execution_tip: _,
        sorafs_repair_entrypoint: _, taira_activation_entrypoint: _, taira_keyed_state_entrypoint: _,
        child_runtime_admin_entrypoint: _, completing_obligation: _, native_execution: _,
        deferred_expectations: _, committed_fragments, touched_lanes, mut world, block_hashes,
        commit_topology: committed_topology, prev_commit_topology: prev_committed_topology,
        nexus, lane_incarnations, lane_incarnation_lineage, lane_incarnation_activation_heights,
        block_lane_manifests, block_lane_privacy_registry, block_pending_lane_lifecycle,
        pending_lane_lifecycle, zk, block_privacy_budget, privacy_budget_after_block,
        block_sccp_verifier_work, sccp_verifier_work_after_block, tx_call_hash,
        #[cfg(feature = "telemetry")] gas_used_in_block_so_far,
        #[cfg(not(feature = "telemetry"))] gas_used_in_block_so_far: _,
        #[cfg(feature = "telemetry")] last_tx_gas_used,
        #[cfg(not(feature = "telemetry"))] last_tx_gas_used: _,
        execution_fee_meter: _, execution_effects: _, pending_nexus_fee_event,
        pending_nexus_fee_receipt: _, block_pending_public_lane_slash_observability,
        pending_public_lane_slash_observability, #[cfg(feature = "telemetry")] pending_block_fee_amount,
        fastpq_transcripts, block_fastpq_quantity_candidate, mut pending_fastpq_quantity_candidate,
        fastpq_source_quota, pending_transfer_transcripts, block_fastpq_source_captures,
        mut pending_fastpq_source_captures, block_axt_envelopes, mut pending_axt_envelopes,
        axt_next_handle_counters, block_axt_authorization_transitioned, block_batch_transfer_outcomes,
        pending_batch_transfer_outcomes, implicit_account_creations_in_block,
        implicit_account_creations_in_tx, current_lane_id, #[cfg(feature = "telemetry")] telemetry,
        public_lane_staking_status_overlay, ..
    } = self;
    #[cfg(feature = "zk-preverify")]
    if let transaction_config::ProofDedup::Output(cache) = self.zk_dedup { cache.apply(); }
    if let Some(pending) = pending_lane_lifecycle {$($lane:tt)*}
    canonical_runtime.apply();
    zk.apply(); *block_privacy_budget = privacy_budget_after_block;
    *block_sccp_verifier_work = sccp_verifier_work_after_block;
    if let Some(lane_id) = current_lane_id {$($touch:tt)*}
    if let Some(event) = pending_nexus_fee_event {$($fees:tt)*}
    #[cfg(feature = "telemetry")] {$($telemetry:tt)*}
    if !pending_transfer_transcripts.is_empty() {$($transcripts:tt)*}
    for change in world.axt_handle_counters.touched_entries() {
        if let (Some(before), Some(after)) = (change.before, change.after)
            && before.authorization_generation() == after.authorization_generation()
            && after.next() > before.next()
            && let Some(next) = axt_next_handle_counters.get_mut(change.key)
        {
            *next = after.next();
        }
    }
    if !pending_axt_envelopes.is_empty() {$($envelopes:tt)*}
    block_axt_authorization_transitioned.append(&mut world.axt_authorization_transitioned);
    for (entrypoint_hash, mut outcomes) in pending_batch_transfer_outcomes {$($batch:tt)*}
    if implicit_account_creations_in_tx > 0 {$($accounts:tt)*}
    block_pending_public_lane_slash_observability.append(pending_public_lane_slash_observability);
    *committed_fragments += 1;
    prev_committed_topology.apply(); committed_topology.apply(); block_hashes.apply();
    pending_fastpq_quantity_candidate.observe(&world);
    world.apply();
    block_fastpq_quantity_candidate.apply(pending_fastpq_quantity_candidate);
    public_lane_staking_status_overlay.commit(); fastpq_source_quota.commit();
    }""", """def rustStateApplyPrepared (h : Host) (world tx : Rows) : Rows := rustWorldApply h world tx

""")
rule("preflight", """fn prepare_apply(&mut self) -> Result<(), &'static str> {
    use crate::smartcontracts::isi::triggers::set::lifecycle_journal::LifecycleJournalFailure;
    if let Some(LifecycleJournalFailure::OutputLimit(reason)) = self.world.triggers.lifecycle_failure()
        && self.local_storage_refusal.is_none() && !self.world.execution_deferral.borrow().is_refused() {return Err(reason);}
    let fee_transcripts = self.flush_retail_fee_transfer_transcripts();
    let error = if fee_transcripts.is_err() {Some($fee:literal)}
      else if self.local_storage_refusal.is_some() {Some($storage:literal)}
      else if matches!(self.block_execution_output_plan, Some(
        output_capacity::ExecutionOutputPlanState::Sealed(_) | output_capacity::ExecutionOutputPlanState::Authorized(_) |
        output_capacity::ExecutionOutputPlanState::Finalized(_) | output_capacity::ExecutionOutputPlanState::Poisoned))
        {Some($phase:literal)}
      else if !self.world.triggers.lifecycle_allows_apply() {Some($trigger:literal)}
      else if !self.callback_journal.allows_apply() {Some($callback:literal)}
      else if !self.contract_event_journal.allows_apply() {Some($event:literal)}
      else if !self.fastpq_source_quota.allows_apply() {Some($quota:literal)}
      else if !self.execution_effects_allow_apply() {Some($effects:literal)}
      else if self.world.execution_deferral.borrow().is_refused() {Some($deferred:literal)}
      else {None};
    if let Some(error) = error {
      *self.block_execution_output_plan = Some(output_capacity::ExecutionOutputPlanState::Poisoned);
      return Err(error);}
    Ok(())}""", """def rustPreflight (h : Host) : Bool := h.finalStateReady && h.triggerReady && h.executionReady

""")
function("physical", """pub(crate) fn publish_parliament_enactment(mut self, _selected: &SelectedResultOwner, receipt: RuntimeEnactmentReceiptV1,
    results: &mut RuntimeEnactmentResultsV1,) -> Result<(), AnonymousPassWorldErrorV1>""",
    """def rustPhysical (h : Host) (c : Context) (world tx : Rows) (receipt : Receipt) : Publication := Id.run do
  let custody : Option Receipt := none
""", "commit_stmt")
more("commit_stmt", """use crate::smartcontracts::isi::triggers::set::lifecycle_journal::LifecycleJournalFailure;
    use AnonymousPassWorldErrorV1 as Error;""", "")
more("commit_stmt", """if let Err(reason) = self.prepare_apply() {
    self.require_storage_admission().map_err(Error::Storage)?;
    self.ensure_execution_ready().map_err(Error::Execution)?;
    return Err(match self.world.triggers.lifecycle_failure() {
    Some(LifecycleJournalFailure::OutputLimit(_)) => Error::World(reason),
    Some(LifecycleJournalFailure::Allocation(_)) => {Error::Execution(ivm::ExecutionDeferral::AllocationUnavailable.into())}
    _ => Error::Execution(ivm::ExecutionDeferral::LocalInvariantViolation.into()),});}""",
     "  if !rustPreflight h then return ⟨false, world, custody⟩\n")
more("commit_stmt", "results.admit(receipt).map_err(Error::Results)?;",
     """  if !c.admitReceipt receipt then return ⟨false, world, custody⟩
  let custody := some receipt
""")
more("commit_stmt", "self.apply_prepared();", "  let world := rustStateApplyPrepared h world tx\n")
rule("commit_stmt", "Ok(())", "  return ⟨true, world, custody⟩")

function("prepare", """fn with_prepared<'state, R>(state: &mut StateBlock<'state>, id: GovernanceAttemptId,
    at: GovernanceAnchorV1, consume: impl for<'block> FnOnce(PreparedRuntimeEnactment<'block, 'state>)
    -> Result<R, PassError>,) -> Result<R, PassError>""",
    """def rustPrepare (h : Host) (c : Context) (cert : Certificate) (before : Rows) : Option (Rows × Receipt) := do
""", "prep_stmt")
more("prep_stmt", "let mut tx = state.try_transaction().map_err(PassError::Storage)?;",
     "  guard h.effectChild\n  let tx := before\n")
more("prep_stmt", "let mut attempt = stored_attempt(&tx, id)?;", "  guard h.storedAttempt\n")
more("prep_stmt", "attempt.certificate_for_execution(id, at)?;", "  rustGate c cert before\n")
more("prep_stmt", """if let iroha_data_model::governance::anonymous_ballot::ParliamentBallotPurposeV1::NetworkBootstrap(
    bootstrap,) = attempt.purpose() && crate::runtime::taira_parliament_bootstrap::purpose_authority(
    &*tx.world, &tx.chain_id, tx.network_id, tx.block_height(),).map_err(PassError::Execution)? != Some(*bootstrap)
    {return Err(PassError::World($msg:literal,));}""", """  guard ((match cert.purpose with
    | .bootstrap owner plan => h.authorityReadable && (owner == c.ownerAuthorization && c.activeBootstrap == some plan)
    | _ => true) : Bool)
""")
more("prep_stmt", """enum Effect<'a> {
    Runtime(&'a iroha_data_model::governance::types::RuntimeUpgradeProposal),
    Sccp(sccp::Authenticated<'a>),
    Economic(economics::Authenticated<'a>),
    }
    let (head, effect) = match attempt.proposal() {
    ProposalKind::RuntimeUpgrade(proposal) => (
        crate::runtime::change_set::anonymous::expected_head(proposal, &tx),
        Effect::Runtime(proposal),
    ),
    ProposalKind::SccpRouteGovernance(_) => {
        let effect = sccp::authenticate(&mut tx, &attempt, id, at)?;
        (crate::smartcontracts::isi::world::isi::parliament_expected_head_v1(
            attempt.proposal(), &tx,), Effect::Sccp(effect),)
    }
    ProposalKind::EconomicMandate(_) => {
        let effect = economics::authenticate(&tx, &attempt, id, at)?;
        let observed = crate::smartcontracts::isi::world::isi::parliament_expected_head_v1(
            attempt.proposal(), &tx,);
        tx.ensure_execution_ready().map_err(PassError::Execution)?;
        (observed, Effect::Economic(effect))
    }
    _ => return Err(PassError::World($msg:literal)),
    };""", "  guard h.runtimeKind\n")
more("prep_stmt", """let observed = head.map_err(|error|
    match error { ExecutionAttemptError::Deferred(original) => PassError::Execution(original),
    ExecutionAttemptError::Rejected(_) => {PassError::World($msg:literal)} })?;""",
    "  guard h.headReadable\n  let head ← rustHead c tx.record\n")
more("prep_stmt", """if observed != attempt.expected_head() {$($different:tt)*}
    else {let result = match effect {
    Effect::Runtime(proposal) => { crate::runtime::change_set::anonymous::enact(&mut tx, proposal) }
    Effect::Sccp(approved) => approved.enact(&mut tx)?,
    Effect::Economic(approved) => approved.enact(&mut tx)?,
    };
    match result {
    Ok(()) => attempt.$ok:ident(id, at)?,
    Err(ExecutionAttemptError::Deferred(original)) => {$($deferred:tt)*}
    Err(ExecutionAttemptError::Rejected(_)) => {$($rejected:tt)*}
    }}""", """  let (v, tx) ← if head != cert.expected then do
""", ("different", "$($different)*"), """    else do
      match rustNative h c cert.action tx.record with
      | .ok row =>
""", ("ok", "$ok"), """      | .deferred _ => do
""", ("deferred", "$($deferred)*"), """      | .rejected dirty => do
        let tx := { tx with record := dirty }
""", ("rejected", "$($rejected)*"))
rule("different", "attempt.mark_superseded(id, at, observed)?;",
     "      guard h.markingAllowed\n      pure (markedSuperseded, tx)\n")
rule("ok", "mark_enacted", "        do guard h.markingAllowed\n           pure (markedEnacted, { tx with record := row })\n")
rule("deferred", "return Err(PassError::Execution(original));", "        none\n")
more("rejected", "drop(tx);", "        let _ := tx\n")
more("rejected", "tx = state.try_transaction().map_err(PassError::Storage)?;",
     "        guard h.failureChild\n        let tx := before\n")
rule("rejected", "attempt.mark_execution_failed(id, at)?;",
     "        guard h.markingAllowed\n        pure (markedFailed, tx)\n")
more("prep_stmt", """let receipt = RuntimeEnactmentReceiptV1 {
    anchor: at, governance_attempt_id: attempt.attempt().id, status: attempt.attempt().status,
    stage: attempt.attempt().stage, attempt_state_digest: attempt_state_digest_v1(&attempt).map_err(PassError::Receipt)?,
    };""", "  guard h.digestAvailable\n  let receipt : Receipt := ⟨cert.attempt, c.atPass, v⟩\n")
more("prep_stmt", """receipt.validate().map_err(|_| PassError::World($msg:literal))?;""",
     "  guard (receipt.atPass.height != 0)\n")
more("prep_stmt", "store_pass_attempt(&mut tx, id, attempt)?;", "  let tx := { tx with terminal := some v }\n")
more("prep_stmt", "tx.require_storage_admission().map_err(PassError::Storage)?;", "  guard h.preparedStorage\n")
rule("prep_stmt", "consume(PreparedRuntimeEnactment {transaction: tx, receipt,})", "  pure (tx, receipt)")

function("apply", """pub(super) fn apply(state: &mut StateBlock<'_>, id: GovernanceAttemptId,
    at: GovernanceAnchorV1, results: &mut RuntimeEnactmentResultsV1,) -> Result<(), PassError>""",
    """def rustApply (h : Host) (c : Context) (cert : Certificate) (before : Rows) : Publication := Id.run do
  let refused : Publication := ⟨false, before, none⟩
""", "entry")
more("entry", "let tx = state.try_transaction().map_err(PassError::Storage)?;",
     "  if !h.preflightChild then return refused\n")
more("entry", "let attempt = stored_attempt(&tx, id)?;", "  if !h.storedAttempt then return refused\n")
more("entry", "attempt.certificate_for_execution(id, at)?;",
     "  if (rustGate c cert before).isNone then return refused\n")
more("entry", "drop(tx);", "")
more("entry", """let Some(owner) = SelectedResultOwner::of(state)? else {
    return match require_result_profile(state) {Err(error) => Err(error),
    Ok(unavailable) => match unavailable {},};};""", "  if !c.selected then return refused\n")
rule("entry", "with_prepared(state, id, at, |prepared| {produce(&owner, prepared, at, results)})",
     """  let some (tx, receipt) := rustPrepare h c cert before | return refused
  return rustPublish h c before tx receipt""")


rule("stored", """fn stored_attempt(tx: &StateTransaction<'_, '_>, id: GovernanceAttemptId,)
    -> Result<Attempt, PassError> {tx.world.parliament_anonymous_attempts.get(&id).cloned()
    .ok_or(PassError::World($msg:literal))}""", "-- The stored attempt is cloned from the requested World key.\n")
rule("store", """pub(crate) fn store_attempt(world: &mut WorldTransaction<'_, '_>, id: GovernanceAttemptId,
    attempt: AnonymousParliamentAttemptStateV1,) {
    if attempt.is_terminal() {world.parliament_anonymous_due.remove(id);}
    else if world.parliament_anonymous_due.get(&id).is_none() {
    world.parliament_anonymous_due.insert(id, Vec::new());}
    world.parliament_anonymous_attempts.insert(id, attempt);}""",
    "-- Storage writes the attempt under that same key. The due index is outside the projection.\n")
rule("store_pass", """fn store_pass_attempt(tx: &mut StateTransaction<'_, '_>, id: GovernanceAttemptId,
    attempt: Attempt,) -> Result<(), PassError> {
    if attempt.is_terminal() && matches!(attempt.proposal(),
        iroha_data_model::governance::types::ProposalKind::SccpRouteGovernance(_)) {
        let status = crate::state::GovernanceProposalStatus::from_attempt_status(attempt.attempt().status);
        let mut proposal = crate::state::parliament_anonymous_tables::sccp_proposal(
            &*tx.world, &attempt, tx.network_id(),).map_err(PassError::World)?.clone();
        if proposal.status != crate::state::GovernanceProposalStatus::Proposed {
            return Err(PassError::World($msg:literal));
        }
        proposal.status = status;
        tx.world.put_governance_proposal(*attempt.attempt().proposal_content_id.as_bytes(), proposal)
            .map_err(PassError::World)?;
    }
    store_attempt(&mut tx.world, id, attempt);
    tx.require_storage_admission().map_err(PassError::Storage)
}""", "-- Only a terminal SCCP attempt updates its proposal, in the same child.\n")
rule("sccp_proposal", """pub(crate) fn sccp_proposal<'a>(world: &'a (impl WorldReadOnly + ?Sized),
    attempt: &AnonymousParliamentAttemptStateV1, network_id: &NetworkId,)
    -> Result<&'a GovernanceProposalRecord, &'static str> {
    let ProposalKind::SccpRouteGovernance(payload) = attempt.proposal() else {
        return Err($kind:literal); };
    let (risk, pipeline) = crate::smartcontracts::isi::parliament_anonymous::anonymous_pipeline_v1(attempt.proposal());
    if payload.proposal.network_id != *network_id || attempt.attempt().risk_tier != risk ||
        !attempt.policy().required_bodies.iter().map(|entry| entry.body).eq(pipeline) {
        return Err($policy:literal); }
    if !matches!(attempt.purpose(), ParliamentBallotPurposeV1::Qualified(_)) ||
        attempt.purpose().require_production().is_err() {return Err($authority:literal);}
    world.governance_proposals().get(attempt.attempt().proposal_content_id.as_bytes())
        .filter(|row| &row.kind == attempt.proposal()).ok_or($row:literal)
}""", """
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

""")
rule("authenticate", """pub(super) fn authenticate<'a>(
    tx: &mut StateTransaction<'_, '_>, attempt: &'a Attempt, id: GovernanceAttemptId,
    at: GovernanceAnchorV1,) -> Result<Authenticated<'a>, PassError> {
    let certificate = attempt.certificate_for_execution(id, at)?;
    let ProposalKind::SccpRouteGovernance(payload) = attempt.proposal() else {
        return Err(PassError::World($kind:literal)); };
    let proposal = crate::state::parliament_anonymous_tables::sccp_proposal(
        &*tx.world, attempt, tx.network_id(),).map_err(PassError::World)?;
    if proposal.status != crate::state::GovernanceProposalStatus::Proposed {
        return Err(PassError::World($status:literal));}
    attempt.validate_bindings()?;
    attempt.validate_restored_bodies(tx.network_id())?;
    if certificate != &attempt.build_certificate() {return Err(PassError::World($changed:literal,));}
    certificate.validate_checked_v1().map_err(Error::from)?;
    let s0 = policy_opening(tx, attempt, certificate)?;
    let certificate_id = checked_anonymous_governance_certificate_id_v1(certificate).map_err(Error::from)?;
    Ok(Authenticated {proposal: &payload.proposal, certificate_id: *certificate_id.as_bytes(),
        effect_hash: certificate.effect_preimage_hash, s0,})
}""", """def rustSccpAuthenticate (c : Context) (p : Purpose) (s : SccpChecks) : Bool :=
  s.dueCertificate && rustSccpProposal c p s && s.stillProposed && s.bindings &&
    s.restoredBodies && s.sameCertificate && s.checkedCertificate &&
    s.originalOpening && s.certificateId

""")
rule("sccp_enact", """pub(super) fn enact(self, tx: &mut StateTransaction<'_, '_>,)
    -> Result<Result<(), ExecutionAttemptError<InstructionError>>, PassError> {
    let result = governance::require_parliament_attempt(tx).and_then(|()| {
        governance::enact(tx, self.certificate_id, self.effect_hash, self.s0, self.proposal,)
    });
    tx.require_storage_admission().map_err(PassError::Storage)?;
    tx.ensure_execution_ready().map_err(PassError::Execution)?;
    Ok(result.map_err(ExecutionAttemptError::Rejected))
}""", """/-- On the matching-head branch, a failed child preflight aborts the pass
even if the effect returned a semantic verdict. -/
def rustSccpEnact (authority effect storage execution : Bool) : Option Verdict :=
  if storage && execution then some (if authority && effect then .enacted else .failed)
  else none

""")
rule("economic_room", """pub fn reserve_room(
    limit: u64, realized: u64, reserved: u64, requested: u64,
) -> Result<u64, RefusalV1> {
    limit.checked_sub(realized).and_then(|v| v.checked_sub(reserved))
        .and_then(|v| v.checked_sub(requested)).ok_or(RefusalV1::Limit)
}""", """def rustEconomicRoom (limit realized reserved requested : Nat) : Option Nat := do
  guard (realized ≤ limit)
  let v := limit - realized
  guard (reserved ≤ v)
  let v := v - reserved
  guard (requested ≤ v)
  return v - requested

""")
rule("economic_uncovered", """#[must_use] pub const fn uncovered(stressed_loss: u64, collectible: u64) -> u64 {
    stressed_loss.saturating_sub(collectible)
}""", """def rustEconomicUncovered (stressed collectible : Nat) := stressed - collectible

""")
rule("economic_qualified", """pub(crate) fn qualified(purpose: &ParliamentBallotPurposeV1) -> bool {
    matches!(purpose, ParliamentBallotPurposeV1::Qualified(_))
        && purpose.require_production().is_ok()
        && qualification::qualified_record().is_some()
}""", """def rustEconomicQualified (c : Context) (p : Purpose) (verified : Bool) : Bool :=
  (match p with | .qualified _ => true | _ => false) && rustProduction c p && verified

""")
rule("economic_ballots_bind", """pub(crate) fn ballots_bind() -> bool {
    #[cfg(test)]
    if tests::StandIn::active() {
        return true;
    }
    parliament_ballot_qualified_v1()
}""", """/-- In the production build the presence of the selected qualification record
is observed by parliament_ballot_qualified_v1. The test-only arm is erased. -/
def rustEconomicBallotsBind (record : Option Nat) : Bool := record.isSome

""")
rule("economic_enrollment", """pub fn check_enrollment(self, mandate: &MandateV1, height: u64) -> Result<(), RefusalV1> {
        if self == EconomicActionV1::Grant
            && let Some(bytes) = &mandate.civic_policy
            && let Some(terms) = super::read_frame::<super::civic::CivicPolicyV1>(bytes)?.experiment
            && height > terms.cutoff
        {
            return Err(RefusalV1::Expired);
        }
        Ok(())
    }""", """def rustEconomicEnrollment (grant : Bool) (height : Nat) (cutoff : Option Nat) : Bool :=
  !grant || cutoff.all (fun h => height ≤ h)

""")
rule("economic_authorization", """pub fn validate(&self, mandate: &MandateV1) -> Result<(), RefusalV1> {
    mandate.validate()?;
    if self.root != mandate.root
        || self.facility != mandate.facility
        || self.sequence != mandate.sequence
        || self.predecessor != mandate.predecessor
        || self.mandate != mandate.id()?
        || self.attempt.as_bytes() == &[0; 32]
        || self.certificate == [0; 32]
        || self.activated_at == 0
        || self.predecessor.is_none() != (self.action == EconomicActionV1::Grant)
    {
        return Err(RefusalV1::Unauthorized);
    }
    self.action.check_enrollment(mandate, self.activated_at)
}""", """/-- The valid terms and identifier include the checked civic frame, when present.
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

""")
rule("economic_movement", """fn movement(balance: u64, before: u64, after: u64) -> Result<u64> {
    if after >= before {
        add(balance, after - before)
    } else {
        balance.checked_sub(before - after).ok_or(R::Evidence)
    }
}""", """def rustEconomicMovement (balance before after : Nat) : Option Nat :=
  if before ≤ after then
    if balance + (after - before) < 2^64 then some (balance + (after - before)) else none
  else if before - after ≤ balance then some (balance - (before - after)) else none

""")
# Use an independent fixed list of fields. Each grammar production binds
# all three arguments to the same column, including the optional trailing
# comma rustfmt uses on wrapped calls. An added or omitted member must fail.
ORIGIN_COLUMNS = (
    "issued", "retired", "reserved_issue", "outstanding", "undrawn", "released",
    "at_risk", "realized", "recovered", "returned", "fees", "custody", "junior_undrawn",
    "junior_released", "junior_lost", "junior_recovered",
)
rule("economic_origin_bound", """fn bound(row: &MandateSummaryV1, m: &MandateV1, id: Id) -> Result<()> {
    let confirmed = m.rules.priority == confirmed_order_priority();
    if row.mandate != id || row.facility != m.facility || row.sequence != m.sequence
        || row.currency != m.currency || row.funding != m.funding || row.predecessor != m.predecessor
        || match row.clearing {
            None => !confirmed && row.outcomes.filed != 0,
            Some(c) => {
                confirmed
                    || c.sealed_at <= m.starts
                    || c.sealed_at > m.review
                    || c.expires_at > m.expires.saturating_add(1)
                    || (c.positive > 0 && m.review.saturating_sub(c.sealed_at) < 2)
            }
        }
    {
        return Err(R::Evidence);
    }
    row.validate()
}""", """inductive OriginColumn
  | """ + " | ".join(ORIGIN_COLUMNS) + """
  deriving DecidableEq, Repr

def originColumns : List OriginColumn :=
  [""" + ", ".join("." + c for c in ORIGIN_COLUMNS) + """]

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

""")
rule("economic_post", """pub(super) fn post(
    previous: &MandateSummaryV1, m: &MandateV1, op: &OperationV1, order: &Loan,
    before: TotalsV1, after: TotalsV1,
) -> Result<MandateSummaryV1> {
    bound(previous, m, op.mandate)?;
    if order.c.mandate != op.mandate || order.c.order != op.business
        || op.facility != m.facility || op.business == m.facility
        || before.administration != after.administration
    {
        return Err(R::Evidence);
    }
    let mut row = previous.clone();
    let t = previous.totals;
    row.totals = TotalsV1 {
""" + "".join(
    ("        custody: movement(t.custody, sub(before.custody, before.reserved_payouts)?, "
     "sub(after.custody, after.reserved_payouts)?,)?,\n" if c == "custody" else
     f"        {c}: movement(t.{c}, before.{c}, after.{c} $(,)?)?,\n")
    for c in ORIGIN_COLUMNS
) + """        administration: 0,
        reserved_payouts: 0,
    };
    order.record_outcome(&op.action, &mut row.outcomes)?;
    bound(&row, m, op.mandate)?;
    Ok(row)
}""", """/-- Successful posting relation, including every checked arithmetic result. -/
def rustEconomicPost (s : OriginPosting) : Bool :=
  rustEconomicOriginBound s s.previousFiled s.previousValid &&
    s.orderId == s.opId && s.orderBusiness == s.business &&
    s.opFacility == s.termsFacility && s.business != s.termsFacility &&
    s.administration == s.nextAdministration &&
    originColumns.all (fun c =>
      rustEconomicMovement (s.original c) (s.before c) (s.after c) == some (s.posted c)) &&
    s.nextOriginAdministration == 0 && s.nextOriginReserved == 0 && s.outcomeAccepted &&
    rustEconomicOriginBound s s.postedFiled s.resultValid

""")
rule("economic_funding", """fn loan_funding(funding: FundingV1) -> Result<(), RefusalV1> {
    match funding {
        FundingV1::Subscribed | FundingV1::Productive => Ok(()),
        FundingV1::Purchase | FundingV1::Stabilization => Err(RefusalV1::Unauthorized),
    }
}""", """inductive EconomicFunding | subscribed | productive | purchase | stabilization deriving DecidableEq

def rustEconomicLoanFunding : EconomicFunding → Bool
  | .subscribed | .productive => true
  | .purchase | .stabilization => false

""")
rule("economic_activation", """fn require_activation(status: Option<ChangeSetStatusV1>, height: u64) -> Result<(), RefusalV1> {
    match status {
        Some(ChangeSetStatusV1::Activated(h)) if h <= height => Ok(()),
        Some(ChangeSetStatusV1::Lapsed(h)) if h <= height => Err(RefusalV1::Expired),
        Some(ChangeSetStatusV1::Cancelled(h)) if h <= height => Err(RefusalV1::Closed),
        _ => Err(RefusalV1::Pending),
    }
}""", """inductive EconomicUpgrade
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

""")
rule("economic_predecessor", """fn previous_stage(
    current: &EconomicProposalV1, previous: &EconomicProposalV1,
    previous_ms: u64, created_ms: u64,
) -> Result<(), RefusalV1> {
    let terms = current.motion.constitution.as_ref().ok_or(RefusalV1::Evidence)?;
    if previous.motion != current.motion { return Err(RefusalV1::Stale); }
    let gap = match (current.stage, previous.stage) {
        (EconomicStageV1::SecondAssembly(_), EconomicStageV1::FirstAssembly) => terms.interval_ms,
        (EconomicStageV1::CitizenAssent(_), EconomicStageV1::SecondAssembly(_)) => terms.notice_ms,
        _ => return Err(RefusalV1::Unauthorized),
    };
    if created_ms < previous_ms.checked_add(gap).ok_or(RefusalV1::Overflow)? {
        return Err(RefusalV1::Pending);
    }
    Ok(())
}""", """inductive EconomicStage | ordinary | first | second | citizens deriving DecidableEq

def rustEconomicPredecessor (terms same : Bool) (current previous : EconomicStage)
    (interval notice prior created : Nat) : Bool :=
  terms && same &&
    match current, previous with
    | .second, .first => decide (prior + interval ≤ u64Max ∧ prior + interval ≤ created)
    | .citizens, .second => decide (prior + notice ≤ u64Max ∧ prior + notice ≤ created)
    | _, _ => false

""")
rule("economic_link", """fn predecessor<'a>(
    world: &'a impl WorldReadOnly,
    proposal: &EconomicProposalV1,
    head: GovernanceExpectedHeadV1,
    created_ms: u64,
) -> Result<Option<&'a Attempt>, RefusalV1> {
    let id = match proposal.stage {
        EconomicStageV1::FirstAssembly | EconomicStageV1::Ordinary => return Ok(None),
        EconomicStageV1::SecondAssembly(id) | EconomicStageV1::CitizenAssent(id) => id,
    };
    let previous = world
        .parliament_anonymous_attempts()
        .get(&id)
        .ok_or(RefusalV1::Evidence)?;
    let receipt = world
        .parliament_anonymous_runtime_enactments()
        .get(&id)
        .ok_or(RefusalV1::Evidence)?;
    let ProposalKind::EconomicMandate(earlier) = previous.proposal() else {
        return Err(RefusalV1::Unauthorized);
    };
    if previous.attempt().id != id
        || receipt.governance_attempt_id != id
        || previous.attempt().status != GovernanceAttemptStatusV1::Enacted
        || receipt.status != GovernanceAttemptStatusV1::Enacted
        || !binds(previous.purpose())
        || previous.expected_head() != head
    {
        return Err(RefusalV1::Unauthorized);
    }
    previous_stage(proposal, earlier, receipt.anchor.timestamp_ms, created_ms)?;
    Ok(Some(previous))
}""", """structure EconomicLink where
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

""")
rule("economic_binds", """pub(crate) fn binds(purpose: &ParliamentBallotPurposeV1) -> bool {
    #[cfg(test)]
    if tests::StandIn::active() {
        return true;
    }
    qualified(purpose)
}""", """/-- The production wrapper admits only qualified purposes. -/
abbrev rustEconomicBinds := rustEconomicQualified

""")
rule("economic_roll_range", """pub fn new(citizens: usize) -> Result<Self, RollErrorV1> {
        let size = u16::try_from(citizens)
            .ok()
            .filter(|size| *size <= MAX_SEALED_SEATS_V1)
            .ok_or(RollErrorV1::TooMany { citizens })?;
        if size < SMALLEST_ROLL_V1 {
            return Err(RollErrorV1::TooFew { citizens });
        }
        Ok(Self(size))
    }""", """def rustEconomicRollSize (n : Nat) : Bool := decide (24 ≤ n ∧ n ≤ 1000)

""")
rule("economic_roll_quorum", """#[must_use]
    pub const fn two_thirds(self) -> u16 {
        self.0 - self.0 / 3
    }""", """def rustEconomicQuorum (n : Nat) := n - n / 3

""")
rule("economic_pool", """#[must_use]
    pub const fn assembly_people(self) -> u16 {
        self.0 / 3
    }""", """def rustEconomicPool (n : Nat) := n / 3

""")
rule("economic_check_present", """pub fn check_present(self, present: usize, eligible: usize) -> Result<(), RollErrorV1> {
        let needed = self.two_thirds();
        if present < usize::from(needed) {
            return Err(RollErrorV1::TooFewLeft { present, needed });
        }
        if present > eligible || present.saturating_mul(3) < eligible.saturating_mul(2) {
            return Err(RollErrorV1::Unrepresentative { present, eligible });
        }
        Ok(())
    }""", """/-- The intersection is a subset of a checked roll. Both multiplications
fit usize on the bounded V1 citizen register. -/
def rustEconomicPresent (n present eligible : Nat) : Bool :=
  decide (rustEconomicQuorum n ≤ present ∧ present ≤ eligible ∧ eligible * 2 ≤ present * 3)

""")
rule("economic_attempt_of", """pub(super) fn attempt_of(
    world: &impl WorldReadOnly,
    content: ProposalContentId,
    sequence: u32,
) -> Checked<Option<&Attempt>> {
    let id = checked_anonymous_governance_attempt_id_v1(content, sequence)
        .map_err(|original| canonical_decode_attempt_error(original, invalid))?;
    Ok(world.parliament_anonymous_attempts().get(&id))
}""", """/-- Decode failures, including local deferrals, propagate unchanged. A missing
attempt after successful ID formation is a distinct observation. -/
def rustEconomicAttemptOf {ε : Type} (id : Except ε Nat)
    (lookup : Nat → Option (List (List Nat))) := id.map lookup

""")
rule("economic_taken", """fn taken<'a>(
    world: &'a impl WorldReadOnly,
    content: ProposalContentId,
    sequence: u32,
    own: Option<&'a Attempt>,
) -> Checked<Option<&'a [AccountId]>> {
    let roll = |attempt: &'a Attempt| {
        attempt
            .generations()
            .first()
            .map(|generation| generation.candidates())
    };
    for earlier in 0..sequence {
        let attempt = lineage::attempt_of(world, content, earlier)?
            .ok_or_else(|| refused(RefusalV1::Evidence))?;
        if let Some(roll) = roll(attempt) {
            return Ok(Some(roll));
        }
    }
    Ok(own.and_then(roll))
}""", """/-- Read earlier attempts in sequence order. Each lookup is for this motion and round.
Outer none denotes missing history, inner none an intact history without a draw.
Only an authenticated successful lookup feeds the election. -/
def rustEconomicTaken (own : List (List Nat)) :
    List (Option (List (List Nat))) → Option (Option (List Nat))
  | [] => some own.head?
  | none :: _ => none
  | some [] :: more => rustEconomicTaken own more
  | some (roll :: _) :: _ => some (some roll)

""")
rule("economic_roll_of", """fn roll_of<'a>(
    world: &'a impl WorldReadOnly,
    first: &'a Attempt,
) -> Checked<Option<&'a [AccountId]>> {
    let attempt = first.attempt();
    taken(
        world,
        attempt.proposal_content_id,
        attempt.sequence,
        Some(first),
    )
}""", """/-- The final cut includes the current attempt after its complete ordered prefix. -/
def rustEconomicRollOf (own : List (List Nat)) (earlier : List (Option (List (List Nat)))) :=
  rustEconomicTaken own earlier

""")
rule("economic_assembly", """fn assembly(attempt: &Attempt) -> BTreeSet<&AccountId> {
    PARLIAMENT_BODIES_V1
        .into_iter()
        .filter_map(|body| attempt.body(body))
        .flat_map(|state| state.seats().iter().map(|seat| &seat.member))
        .collect()
}""", """/-- Membership only. Multiplicity and order are observationally irrelevant. -/
def rustEconomicAssembly (bodies : List (List Nat)) := bodies.flatten

""")
rule("economic_filter", """pub(crate) fn voters(
    world: &impl WorldReadOnly,
    attempt: &Attempt,
    proposal: &EconomicProposalV1,
    mut eligible: Vec<AccountId>,
) -> Checked<Voters> {
    eligible.retain(|account| proposal.motion.recusals.binary_search(account).is_err());
    let count = eligible.len();
    let mut take_roll = false;
    match first_assembly(world, proposal).map_err(refused)? {
        None if proposal.stage == EconomicStageV1::Ordinary => {}
        None => match roll_of(world, attempt)? {
            Some(roll) => eligible.retain(|account| roll.binary_search(account).is_ok()),
            None => {
                take_roll = true;
                let started = attempt
                    .qualification()
                    .started()
                    .map_or(0, |anchor| anchor.height);
                eligible.retain(|account| {
                    world
                        .citizens()
                        .get(account)
                        .is_some_and(|bond| bond.bonded_height < started)
                });
            }
        },
        Some(first) => {
            let roll = roll_of(world, first)?.ok_or_else(|| refused(RefusalV1::Evidence))?;
            let seated = if matches!(proposal.stage, EconomicStageV1::SecondAssembly(_)) {
                assembly(first)
            } else {
                BTreeSet::new()
            };
            eligible
                .retain(|account| roll.binary_search(account).is_ok() && !seated.contains(account));
        }
    }
    Ok(Voters {
        invited: eligible,
        eligible: count,
        take_roll,
    })
}""", """/-- Checked snapshots are sorted and unique. The state supplies the authenticated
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

""")
rule("economic_ballots_needed", """pub(super) fn ballots_needed(attempt: &Attempt) -> Result<u32, RefusalV1> {
    let seats = attempt
        .policy()
        .required_body(ParliamentBody::PolicyJury)
        .ok_or(RefusalV1::Evidence)?
        .target_seats;
    RollSizeV1::new(usize::from(seats))
        .map(|roll| u32::from(roll.two_thirds()))
        .map_err(|_| RefusalV1::Capacity)
}""", """def rustEconomicNeeded (seats : Nat) : Option Nat :=
  if rustEconomicRollSize seats then some (rustEconomicQuorum seats) else none

""")
rule("economic_decided", """fn citizens_decided(attempt: &Attempt, closure: &BallotClosureRecordV1) -> Result<bool, RefusalV1> {
    Ok(closure.accepted_ballots >= roll::ballots_needed(attempt)?)
}""", """def rustEconomicDecided (roll ballots : Nat) : Option Bool := do
  let floor ← rustEconomicNeeded roll
  pure (decide (floor ≤ ballots))

""")
rule("economic_repeatable", """pub(super) fn repeatable(attempt: &Attempt) -> Result<bool, RefusalV1> {
    let assent = attempt
        .economic_proposal()
        .is_some_and(|proposal| matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)));
    match attempt.attempt().status {
        GovernanceAttemptStatusV1::ExecutionFailed => Ok(true),
        GovernanceAttemptStatusV1::Rejected => match attempt.rejection() {
            Some(AnonymousAttemptRejectionV1::Ballot(closure)) if !assent => {
                Ok(closure.outcome == BallotOutcomeV1::NoQuorum)
            }
            Some(AnonymousAttemptRejectionV1::ConfirmationCapacityUnavailable(_)) if !assent => {
                Ok(true)
            }
            Some(
                AnonymousAttemptRejectionV1::Ballot(closure)
                | AnonymousAttemptRejectionV1::ConfirmationCapacityUnavailable(closure),
            ) => citizens_decided(attempt, closure).map(|decided| !decided),
            Some(
                AnonymousAttemptRejectionV1::PublicFinding(_)
                | AnonymousAttemptRejectionV1::SortitionExhausted(_)
                | AnonymousAttemptRejectionV1::RequestLapsed(_),
            ) => Ok(true),
            None => Err(RefusalV1::Evidence),
        },
        _ => Ok(false),
    }
}""", """inductive EconomicEnd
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

""")
rule("economic_window", """fn window_end(start_ms: u64) -> Result<u64, RefusalV1> {
    start_ms
        .checked_add(MOTION_WINDOW_MS_V1)
        .ok_or(RefusalV1::Overflow)
}""", """def rustEconomicWindow (start : Nat) : Option Nat :=
  let stop := start + 90 * 24 * 60 * 60 * 1000
  if stop ≤ u64Max then some stop else none

""")
rule("economic_later", """pub(super) fn later_stage_in_time(first_ms: u64, created_ms: u64) -> Result<(), RefusalV1> {
    if created_ms > window_end(first_ms)? {
        return Err(RefusalV1::Expired);
    }
    Ok(())
}""", """def rustEconomicLater (first created : Nat) : Bool :=
  (rustEconomicWindow first).any fun stop => created ≤ stop

""")
rule("economic_retry", """pub(super) fn retry_in_time(before_ms: u64, created_ms: u64) -> Result<(), RefusalV1> {
    if created_ms >= window_end(before_ms)? {
        return Err(RefusalV1::Expired);
    }
    Ok(())
}""", """def rustEconomicRetry (prior created : Nat) : Bool :=
  (rustEconomicWindow prior).any fun stop => created < stop

""")
rule("economic_round", """pub(super) fn round_in_time(last_ms: u64, created_ms: u64) -> Result<(), RefusalV1> {
    if created_ms < window_end(last_ms)? {
        return Err(RefusalV1::Pending);
    }
    Ok(())
}""", """def rustEconomicRound (latest created : Nat) : Bool :=
  (rustEconomicWindow latest).any fun stop => created ≥ stop

""")
rule("economic_slots", """pub(crate) fn slot_limit(proposal: &ProposalKind, limit: usize) -> usize {
    match proposal {
        ProposalKind::EconomicMandate(proposal)
            if matches!(
                proposal.stage,
                EconomicStageV1::Ordinary | EconomicStageV1::FirstAssembly
            ) =>
        {
            limit.saturating_sub(1).max(1)
        }
        _ => limit,
    }
}""", """def rustEconomicAttemptLimit (stage : Option EconomicStage) (limit : Nat) : Nat :=
  match stage with
  | some .ordinary | some .first => max (limit - 1) 1
  | _ => limit

""")
rule("economic_final", """#[must_use]
    pub const fn final_stage(self) -> bool {
        matches!(self, Self::Ordinary | Self::CitizenAssent(_))
    }""", """def rustEconomicFinal (stage : EconomicStage) : Bool :=
  match stage with
  | .ordinary | .citizens => true
  | _ => false

""")
rule("economic_book", """pub(super) fn validate(&self) -> Result<()> {
        self.terms.validate()?;
        let l = self.terms.limits;
        let t = self.totals;
        reserve_room(l.gross_issue, t.issued, t.reserved_issue, 0)?;
        reserve_room(l.outstanding, t.outstanding, t.undrawn, 0)?;
        reserve_room(l.lifetime, t.released, t.undrawn, 0)?;
        reserve_room(add(l.loss, l.replenishment)?, t.realized, t.at_risk, 0)?;
        let exposure = add(t.outstanding, t.undrawn)?;
        if self.producers.len() > 1024 {
            return Err(R::Capacity);
        }
        let mut by_cluster = BTreeMap::<Id, u64>::new();
        for &(group, amount) in self.producers.values() {
            if amount == 0 {
                return Err(R::Evidence);
            }
            let total = by_cluster.entry(group).or_default();
            *total = add(*total, amount)?;
        }
        if by_cluster != self.clusters {
            return Err(R::Evidence);
        }
        let productive = self.terms.funding == FundingV1::Productive;
        if t.retired > t.issued
            || t.outstanding > t.released
            || t.at_risk > exposure
            || t.recovered > t.realized
            || t.custody < add(add(t.administration, self.civic_balance)?, t.reserved_payouts,)?
            || self.civic_reserved > t.reserved_payouts
            || t.junior_recovered > t.junior_lost
            || t.junior_lost > t.junior_released
            || add(t.reserved_issue, t.junior_undrawn)? != if productive { t.undrawn } else { 0 }
            || add(t.issued, t.junior_released)? != if productive { t.released } else { 0 }
            || self.clusters.values().any(|&n| n == 0 || n > l.cluster)
            || self.clusters.values().copied().try_fold(0, add)? != exposure
            || self.scheduled.values().any(|&n| n > l.period_issue)
            || (self.administrator.is_some() && t.administration != l.administration)
            || (self.administrator.is_none() && (t.administration != 0 || self.renewal_required))
            || (self.administrator.is_some() && !self.renewal_required && !self.administration_ready())
        {
            return Err(R::Limit);
        }
        Ok(())
    }""", """structure EconomicBook where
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

""")
rule("economic_ready", """pub(super) fn administration_ready(&self) -> bool {
        self.administrator.as_ref() == Some(&self.terms.manager) && !self.renewal_required
    }""", """def rustEconomicReady (b : EconomicBook) : Bool :=
  b.administrator && b.ownerIsManager && !b.renewalRequired

""")
rule("economic_fund", """pub(super) fn fund_administration(&mut self, signer: &AccountId) -> Result<Vec<Cash>> {
        require(signer, &self.terms.manager)?;
        let n = self.terms.limits.administration;
        let cash = match &self.administrator {
            None => vec![Cash::Lock(n)],
            Some(_) if !self.renewal_required => return Err(R::Duplicate),
            Some(owner) if owner == signer => Vec::new(),
            Some(owner) => vec![Cash::Lock(n), Cash::Refund(owner.clone(), n)],
        };
        self.administrator = Some(signer.clone());
        self.totals.administration = n;
        self.renewal_required = false;
        Ok(cash)
    }""", """inductive EconomicCash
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

""")
rule("economic_successor", """pub(super) fn successor(&mut self, auth: &AuthorizationV1, m: &MandateV1) -> Result<()> {
        use EconomicActionV1::*;
        let old = &self.terms;
        if m.predecessor != Some(old.id()?)
            || m.sequence != add(old.sequence, 1)?
            || m.root != old.root
            || m.facility != old.facility
        {
            return Err(R::Stale);
        }
        match auth.action {
            Grant => return Err(R::Duplicate),
            Transfer if self.action != Terminate || m.manager == old.manager => {
                return Err(R::Unauthorized);
            }
            Transfer => (),
            _ if self.action == Terminate => return Err(R::Closed),
            Resume if self.action != Suspend => return Err(R::Conflict),
            Suspend | Amend if self.action == Suspend => return Err(R::Conflict),
            _ => (),
        }
        let mut fixed = old.clone();
        fixed.sequence = m.sequence;
        fixed.predecessor = m.predecessor;
        // Calendars, currencies and accepted liabilities never reset at handoff.
        if (matches!(auth.action, Suspend | Resume | Terminate) && fixed != *m)
            || (auth.action != Transfer && m.manager != old.manager)
            || m.currency != old.currency
            || m.starts != old.starts
            || m.funding != old.funding
            || m.limits.period != old.limits.period
            || m.civic_policy != old.civic_policy
            || m.limits.administration != old.limits.administration
            || m.limits.replenishment < old.limits.replenishment
        {
            return Err(R::Conflict);
        }
        let mut next = self.clone();
        next.action = auth.action;
        next.terms = m.clone();
        if auth.action == Terminate {
            next.extinguished_through = m.sequence;
        }
        if matches!(auth.action, Amend | Transfer) {
            next.renewal_required = self.administrator.is_some();
            if old.path != m.path && self.vintage.is_some() {
                next.vintage_superseded = true;
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }""", """inductive EconomicAction | grant | amend | suspend | resume | terminate | transfer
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

""")
rule("economic_close", """pub(super) fn close_administration(
        &mut self, signer: &AccountId, height: u64, service: bool,
    ) -> Result<Cash> {
        let exiting = self.renewal_required && self.administrator.as_ref() == Some(signer);
        if self.live != 0
            || self.civic_balance != 0
            || service
            || (height <= self.terms.expires && self.action != EconomicActionV1::Terminate && !exiting)
        {
            return Err(R::Pending);
        }
        let owner = self.administrator.take().ok_or(R::Closed)?;
        let refund = Cash::Refund(owner, self.totals.administration);
        self.totals.administration = 0;
        self.renewal_required = false;
        Ok(refund)
    }""", """def rustEconomicClose (signer : Nat) (owner : Option Nat) (n live civic : Nat)
    (service renewal : Bool) (height expires : Nat) (action : EconomicAction) :
    Option EconomicReserveResult := do
  let exiting := renewal && owner == some signer
  guard (live = 0 ∧ civic = 0 ∧ service = false ∧
    (expires < height ∨ action = .terminate ∨ exiting = true))
  let previous ← owner
  return ⟨none, 0, false, [.refund previous n]⟩

""")
rule("economic_admits", """pub(super) fn admits(&self, height: u64) -> bool {
        !matches!(
            self.action,
            EconomicActionV1::Terminate | EconomicActionV1::Suspend
        ) && height >= self.terms.starts
            && height <= self.terms.review
    }""", """def rustEconomicAdmits (action : EconomicAction) (start review height : Nat) : Bool :=
  decide (action ≠ .terminate ∧ action ≠ .suspend ∧ start ≤ height ∧ height ≤ review)

""")
rule("economic_assess", """pub fn assess(
        &self,
        terms: ReserveTermsV1,
        previous: RegimeV1,
        healthy_closes: u32,
        fresh: &[u64],
    ) -> Result<CapitalResultV1, RefusalV1> {
        terms.validate()?;
        if self.earmarks > self.cash {
            return Err(RefusalV1::InvalidTerms);
        }
        if fresh.is_empty() || fresh.len() > 4 {
            return Err(RefusalV1::Evidence);
        }
        let forecast = mul_ceil(sum(fresh.iter().copied())?, 11, fresh.len() as u64)?;
        let projected_exits = sum([self.queued, forecast])?;
        let equity = i128::from(self.cash - self.earmarks) + i128::from(self.marked)
            - i128::from(self.senior.max(self.queued))
            - i128::from(self.arrears);
        let due = sum([self.earmarks, self.arrears, self.coupon, self.queued])?;
        let liquid = self.cash.saturating_sub(due);
        let candidate = if self.resolution || equity < 0 {
            RegimeV1::Black
        } else if !self.healthy
            || self.queued > self.senior
            || self.import_gap != 0
            || self.cash < due
            || self.protection < terms.protection_floor
            || liquid < terms.cash_floor
            || equity < i128::from(terms.junior_floor)
        {
            RegimeV1::Red
        } else if liquid <= sum([terms.cash_floor, terms.cash_buffer])?
            || equity <= i128::from(sum([terms.junior_floor, terms.junior_buffer])?)
        {
            RegimeV1::Yellow
        } else {
            RegimeV1::Green
        };
        let regime = if healthy_closes >= terms.recovery_closes {
            candidate
        } else {
            candidate.max(previous)
        };
        let credit_bp = match regime {
            RegimeV1::Green => BASIS,
            RegimeV1::Yellow => u64::from(terms.yellow_bp),
            RegimeV1::Red | RegimeV1::Black => 0,
        };
        let protected = sum([terms.junior_floor, self.coupon, projected_exits])?;
        let equity_room = u128::try_from((equity - i128::from(protected)).max(0))
            .map_err(|_| RefusalV1::Overflow)?;
        let cash_room = liquid
            .saturating_sub(terms.cash_floor)
            .saturating_sub(forecast);
        let headroom = mul_floor(
            narrow(equity_room.min(u128::from(cash_room)))?,
            credit_bp,
            BASIS,
        )?;
        let distributable = if regime == RegimeV1::Green {
            self.surplus.min(headroom)
        } else {
            0
        };
        Ok(CapitalResultV1 {
            equity,
            liquid,
            projected_exits,
            headroom,
            distributable,
            regime,
            credit_bp,
        })
    }""", """/-- Projection of credit eligibility on successful checked balances.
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

""")
rule("economic_quota", """pub fn quota(
        &self,
        period: u64,
        now: u64,
        previous: BrakeStateV1,
        prior_reserves: Option<&ReserveStateV1>,
        observation: Option<&ObservationV1>,
    ) -> Result<QuotaV1, RefusalV1> {
        self.validate()?;
        let x = observation.ok_or(RefusalV1::Evidence)?;
        if x.publisher != self.publisher {
            return Err(RefusalV1::Unauthorized);
        }
        if x.units != self.units {
            return Err(RefusalV1::Currency);
        }
        if x.evidence == [0; 32]
            || x.cash_basket == 0
            || x.version == 0
            || x.available_at >= x.expires_at
        {
            return Err(RefusalV1::Evidence);
        }
        if x.disputed {
            return Err(RefusalV1::Conflict);
        }
        if x.quarter.checked_add(1) != Some(period) {
            return Err(RefusalV1::Stale);
        }
        if x.available_at > now {
            return Err(RefusalV1::Pending);
        }
        if now >= x.expires_at {
            return Err(RefusalV1::Expired);
        }
        if x.depth < self.minimum_depth {
            return Err(RefusalV1::Capacity);
        }
        let inflation = brake_active(
            previous.inflation,
            x.living_bp.into(),
            self.living_ceiling_bp.into(),
            self.band_bp,
        ) || brake_active(
            previous.inflation,
            x.average_bp.into(),
            self.average_ceiling_bp.into(),
            self.band_bp,
        );
        let loss = brake_active(
            previous.loss,
            x.loss_bp.into(),
            self.loss_ceiling_bp.into(),
            self.band_bp,
        );
        let market_bp = market_factor(x.gap_bp, self.brake_start_bp, self.pause_bp)?;
        let coverage_bp = coverage_factor(x.realizable, x.required, self.coverage_target_bp)?;
        let output = u128::from(x.trailing);
        let path =
            u128::from(self.target.saturating_sub(x.trailing)) * u128::from(self.coefficient_bp);
        let annual_scaled = path.clamp(
            output * u128::from(self.floor_bp),
            output * u128::from(self.cap_bp),
        );
        let unit = u128::from(BASIS);
        let annual = narrow(annual_scaled / unit)?;
        let factor = |active| {
            if active {
                BASIS - u64::from(self.cut_bp)
            } else {
                BASIS
            }
        };
        let reserves = x
            .capital
            .close(self.reserves, x.quarter, x.fresh_exits, prior_reserves)?;
        let factors = [
            factor(inflation),
            factor(loss),
            market_bp,
            coverage_bp,
            reserves.result.credit_bp,
        ]
        .into_iter()
        .map(u128::from)
        .product::<u128>();
        let radix = unit * unit;
        let scaled = (annual_scaled / radix) * factors + (annual_scaled % radix) * factors / radix;
        let budget = narrow(scaled / (4 * unit.pow(4)))?;
        Ok(QuotaV1 {
            state: BrakeStateV1 { inflation, loss },
            reserves,
            annual,
            market_bp,
            coverage_bp,
            budget,
        })
    }""", """/-- The annual clamped path retains its basis-point denominator.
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

""")
rule("economic_guidance", """pub(super) fn guidance_period(&self, height: u64) -> Result<u64> {
        if self.vintage_superseded {
            return Err(R::Stale);
        }
        let p = self.period(height)?;
        let policy = self.terms.path.ok_or(R::Unauthorized)?;
        let q = policy.quota(
            p,
            height,
            self.prior_brakes,
            self.prior_reserves.as_ref(),
            self.vintage.as_ref(),
        )?;
        if (q.budget, q.state, Some(q.reserves)) != (self.budget, self.brakes, self.reserves) {
            return Err(R::Stale);
        }
        if q.budget == 0 {
            return Err(R::Limit);
        }
        Ok(p)
    }""", """/-- Tuple equality requires the recomputed budget, brake state and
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

""")
rule("economic_quarter", """pub fn quarter_close(carry: u64, due: u64, budget: u64) -> Result<QuarterCloseV1, RefusalV1> {
    let due = u128::from(carry) + u128::from(due);
    let budget = u128::from(budget);
    Ok(QuarterCloseV1 {
        carry: narrow(due.saturating_sub(budget))?,
        available: narrow(budget.saturating_sub(due))?,
    })
}""", """/-- The sum of two u64 operands is exact in u128. -/
def rustEconomicQuarter (carry due budget : Nat) : Option (Nat × Nat) :=
  let owed := carry + due
  if owed - budget ≤ u64Max then some (owed - budget, budget - owed) else none

""")
rule("economic_projection", """pub fn project_schedule(
    mut carry: u64,
    budget: u64,
    slots: &[DrawSlotV1],
) -> Result<u64, RefusalV1> {
    if slots.is_empty() || slots.len() > 256 {
        return Err(RefusalV1::InvalidTerms);
    }
    let initial_carry = carry;
    let mut requested = 0;
    for slot in slots {
        if let Some(cap) = slot.hard_cap {
            reserve_room(cap, slot.due, 0, slot.proposed)?;
        }
        if requested == 0 && slot.proposed > 0 {
            carry = carry.max(initial_carry);
        }
        let close = quarter_close(carry, slot.due, budget)?;
        if slot.proposed > close.available {
            return Err(RefusalV1::Limit);
        }
        requested = sum([requested, slot.proposed])?;
        carry = close.carry;
    }
    if requested == 0 {
        return Err(RefusalV1::InvalidTerms);
    }
    Ok(requested)
}""", """structure EconomicSlot where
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

""")
rule("economic_schedule", """fn schedule(&mut self, c: &CommitmentV1, height: u64) -> Result<()> {
        let p = self.guidance_period(height)?;
        let mut slots = Vec::new();
        for claim in &c.schedule {
            let period = self.period(claim.earliest)?;
            let index = period.checked_sub(p).ok_or(R::Expired)?;
            if index >= 256 {
                return Err(R::Capacity);
            }
            while slots.len() <= index as usize {
                let key = add(p, slots.len() as u64)?;
                slots.push(DrawSlotV1 {
                    due: self.scheduled.get(&key).copied().unwrap_or(0),
                    proposed: 0,
                    hard_cap: Some(self.terms.limits.period_issue),
                });
            }
            let slot = &mut slots[index as usize];
            slot.proposed = add(slot.proposed, sub(claim.amount, claim.junior)?)?;
        }
        let total = project_schedule(self.carry, self.budget, &slots)?;
        if total != sub(c.principal, c.junior()?)? {
            return Err(R::InvalidTerms);
        }
        for (i, slot) in slots.into_iter().enumerate() {
            if slot.proposed != 0 {
                self.scheduled
                    .insert(add(p, i as u64)?, add(slot.due, slot.proposed)?);
            }
        }
        Ok(())
    }""", """/-- The two bounded map walks supply the dated obligations and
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

""")
rule("economic_ceil", """pub fn mul_ceil(amount: u64, numerator: u64, denominator: u64) -> Result<u64, RefusalV1> {
    if denominator == 0 {
        return Err(RefusalV1::InvalidTerms);
    }
    narrow((u128::from(amount) * u128::from(numerator)).div_ceil(u128::from(denominator)))
}""", """/-- Source inputs are u64, so the product is exact in u128. -/
def rustEconomicCeil (amount numerator denominator : Nat) : Option Nat := do
  guard (0 < denominator)
  let n := (amount * numerator + (denominator - 1)) / denominator
  guard (n ≤ u64Max)
  return n

""")
rule("economic_clear", """pub fn clear(&self, mandate: &MandateV1, height: u64) -> Result<BTreeMap<Id, u64>, RefusalV1> {
        if self.mandate != mandate.id()? || digest(&self.policy)? != mandate.rules.priority {
            return Err(RefusalV1::Stale);
        }
        let requests = self.requests()?;
        for row in &self.applications {
            check_order_id(mandate.facility, row.producer, row.order)?;
        }
        let last = self.policy.expires_at.checked_sub(1).ok_or(RefusalV1::InvalidTerms)?;
        if self.policy.deadline < mandate.starts || last > mandate.expires {
            return Err(RefusalV1::InvalidTerms);
        }
        if height <= self.policy.deadline {
            return Err(RefusalV1::Pending);
        }
        if height >= self.policy.expires_at {
            return Err(RefusalV1::Expired);
        }
        let mut grants = allocate(self.policy.backed, &requests)?;
        if grants.values().any(|&fill| fill > 0)
            && height.checked_add(2)
                .is_none_or(|first| first > mandate.review || first >= self.policy.expires_at)
        {
            return Err(RefusalV1::Expired);
        }
        if grants.len() != requests.len() {
            return Err(RefusalV1::Evidence);
        }
        let mut fills = BTreeMap::new();
        let mut remaining = self.policy.backed;
        for (index, row) in self.applications.iter().enumerate() {
            let rank = u64::try_from(index).map_err(|_| RefusalV1::Overflow)?;
            let fill = grants.remove(&rank).unwrap_or_default();
            if fill > row.requested {
                return Err(RefusalV1::Limit);
            }
            // At the earliest, quotes close at height + 1 and the draw
            // deadline is height + 2. A plant also needs two more heights
            // before maturity. Zero allocations create no such obligation.
            if fill > 0 && row.priority == PriorityV1::Plant {
                if mandate.limits.term_blocks < 3 {
                    return Err(RefusalV1::InvalidTerms);
                }
                if height.checked_add(4).is_none_or(|due| due == u64::MAX) {
                    return Err(RefusalV1::Expired);
                }
            }
            remaining = remaining.checked_sub(fill).ok_or(RefusalV1::Limit)?;
            fills.insert(row.order, fill);
        }
        if !grants.is_empty() {
            return Err(RefusalV1::Evidence);
        }
        Ok(fills)
    }""", """/-- One request and the grant removed for its rank (zero when absent).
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

""")
rule("economic_seal", """pub(super) fn seal_clearing(
        &mut self, signer: &AccountId, batch: &guidance::PaidBatchV1, height: u64,
    ) -> Result<()> {
        require(signer, &self.terms.auditor)?;
        if !self.admits(height) || !self.administration_ready() {
            return Err(R::Closed);
        }
        if self.clearing.as_ref().is_some_and(|prior| prior.batch.mandate == batch.mandate) {
            return Err(R::Duplicate);
        }
        let fills = batch.clear(&self.terms, height)?;
        if self.terms.funding == FundingV1::Productive && fills.values().any(|&n| n != 0) {
            self.guidance_period(height)?;
        }
        self.clearing = Some(SealedClearing {
            batch: batch.clone(), fills,
        });
        Ok(())
    }""", """def rustEconomicSeal (b : EconomicBook) (action : EconomicAction)
    (batch : EconomicBatch) (review height signer auditor : Nat)
    (alreadySealed : Bool) (g : EconomicGuidance) : Option Nat :=
  if signer = auditor ∧ rustEconomicAdmits action batch.start review height ∧
      rustEconomicReady b ∧ alreadySealed = false ∧
      (b.productive → batch.rows.any (fun r => r.fill != 0) → rustEconomicGuidance g)
  then rustEconomicClear batch review height
  else none

""")
rule("economic_availability", """pub(super) fn check_seal_availability(
        &self,
        order_taken: impl Fn(Id) -> bool,
        title_taken: impl Fn(Id) -> bool,
    ) -> Result<()> {
        let seal = self.clearing.as_ref().ok_or(R::Evidence)?;
        for row in &seal.batch.applications {
            if *seal.fills.get(&row.order).ok_or(R::Evidence)? == 0 {
                continue;
            }
            if row.order == self.terms.facility || order_taken(row.order) {
                return Err(R::Duplicate);
            }
            if title_taken(row.receipt) {
                return Err(R::Conflict);
            }
        }
        Ok(())
    }""", """/-- The row identities and the fill map are observations of the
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

""")
rule("economic_clearing_key", """fn clearing_key(m: &MandateV1) -> String {
    format!("clearing/{}/{}", hex::encode(m.facility), hex::encode(m.rules.priority))
}""", """/-- Keys project the literal table family and fixed-width ID components.
The key encoder is a primitive contract. -/
def rustEconomicClearingKey (facility priority : Nat) : String × Nat × Nat :=
  ("clearing", facility, priority)

""")
rule("economic_titles", """fn encumbered_titles(c: &CommitmentV1) -> impl Iterator<Item = Id> + '_ {
    std::iter::once(c.title).chain(c.schedule.iter().map(|v| v.id))
}""", """def rustEconomicTitles (title : Nat) (claims : List Nat) : List Nat :=
  title :: claims

""")
rule("economic_encumbrances", """fn encumbrances(c: &CommitmentV1) -> impl Iterator<Item = String> + '_ {
    encumbered_titles(c).map(|id| key("title", id))
}""", """def rustEconomicEncumbrances (title : Nat) (claims : List Nat) : List (String × Nat) :=
  (rustEconomicTitles title claims).map fun id => ("title", id)

""")
rule("economic_paid", """pub(super) fn has_paid(&self) -> bool {
        self.upfront_released || self.milestones.values().any(|m| m.paid)
    }""", """def rustEconomicHasPaid (upfront : Bool) (payments : List Bool) : Bool :=
  upfront || payments.any id

""")
rule("economic_retained", """pub(super) fn retained(&self) -> bool {
        self.subscribed && (self.stage != StageV1::Closed || self.has_paid())
    }""", """def rustEconomicRetained (subscribed closed upfront : Bool) (payments : List Bool) : Bool :=
  subscribed && (!closed || rustEconomicHasPaid upfront payments)

""")
rule("economic_deadline", """fn reservation_deadline(&self) -> Result<u64> {
        let first = self.c.schedule.first().ok_or(R::Evidence)?.earliest;
        let deadline = first.min(self.c.title_until);
        Ok(if self.selected.is_some() {
            deadline.min(self.quote()?.valid_until)
        } else {
            deadline
        })
    }""", """/-- An absent first draw or a missing selected quote is an error.
Before selection the candidate quote is checked separately by the caller. -/
def rustEconomicDeadline (first : Option Nat) (titleUntil : Nat)
    (selected : Bool) (quoteUntil : Option Nat) : Option Nat := do
  let earliest ← first
  let deadline := min earliest titleUntil
  if selected then return min deadline (← quoteUntil)
  return deadline

""")
rule("economic_review_at", """pub fn review_at(&self) -> Result<u64, RefusalV1> {
        let last = self
            .schedule
            .iter()
            .map(|claim| claim.deadline)
            .max()
            .ok_or(RefusalV1::InvalidTerms)?;
        let remaining = self.due.checked_sub(last).ok_or(RefusalV1::InvalidTerms)?;
        last.checked_add(remaining.div_ceil(2).max(1))
            .ok_or(RefusalV1::Overflow)
    }""", """/-- The maximum is over every deadline, including a claim resolved early. -/
def rustEconomicReviewAt (deadlines : List Nat) (due : Nat) : Option Nat :=
  match deadlines.max? with
  | none => none
  | some last =>
    if last ≤ due ∧ last + max 1 ((due - last + 1) / 2) ≤ u64Max then
      some (last + max 1 ((due - last + 1) / 2))
    else none

""")
rule("economic_calendar", """#[must_use] pub fn has_commissioning_window(&self) -> bool {
        !self.schedule.is_empty()
            && self.schedule.iter().all(|c| {
                c.deadline
                    .checked_add(2)
                    .is_some_and(|first| first <= self.due)
            })
    }""", """def rustEconomicCalendar (deadlines : List Nat) (due : Nat) : Bool :=
  !deadlines.isEmpty && deadlines.all fun d => decide (d + 2 ≤ u64Max ∧ d + 2 ≤ due)

""")
rule("economic_resolved", """fn draws_resolved(&mut self) {
        if self.undrawn == 0 {
            self.stage = if self.plant && self.outstanding != 0 {
                StageV1::Commissioning
            } else {
                StageV1::Current
            };
        }
    }""", """inductive DrawResult where
  | unchanged | commissioning | current
  deriving DecidableEq

/-- Stage immediately after resolving a draw, before the zero-debt close. -/
def rustEconomicDrawsResolved (plant : Bool) (undrawn outstanding : Nat) : DrawResult :=
  if undrawn = 0 then
    if plant && outstanding != 0 then .commissioning else .current
  else .unchanged

""")
rule("economic_counts", """pub(super) fn clearing_outcomes(&self, height: u64) -> Result<reads::ClearingOutcomesV1> {
        let seal = self.clearing.as_ref().ok_or(R::Evidence)?;
        let positive = seal.fills.values().filter(|&&fill| fill > 0).count();
        Ok(reads::ClearingOutcomesV1 {
            sealed_at: height,
            expires_at: seal.batch.policy.expires_at,
            zero_fill: u64::try_from(seal.fills.len() - positive).map_err(|_| R::Overflow)?,
            positive: u64::try_from(positive).map_err(|_| R::Overflow)?,
        })
    }""", """/-- The map is ordered by distinct application keys and bounded by the
intake limit, so each count fits u64. Absent intake has no projection. -/
def rustEconomicCounts (height expiry : Nat) (fills : Option (List Nat)) :
    Option (OriginClearing × Nat) := do
  let amounts ← fills
  let positive := (amounts.filter (fun n => decide (0 < n))).length
  guard (positive ≤ u64Max ∧ amounts.length - positive ≤ u64Max)
  return (⟨height, expiry, positive⟩, amounts.length - positive)

""")
rule("economic_award", """pub(super) fn check_award(
        &self, c: &CommitmentV1, height: u64, locked: Option<u64>,
    ) -> Result<()> {
        if self.producers.get(&c.producer).is_some_and(|(group, _)| *group != c.cluster) {
            return Err(R::Limit);
        }
        if self.terms.rules.priority == confirmed_order_priority() {
            return Ok(());
        }
        let seal = self.clearing.as_ref().ok_or(R::Pending)?;
        let batch = &seal.batch;
        if batch.mandate != c.mandate || c.mandate != self.terms.id()? {
            return Err(R::Stale);
        }
        if height >= batch.policy.expires_at || add(c.quote_until, 1)? >= batch.policy.expires_at {
            return Err(R::Expired);
        }
        let application = batch.applications.iter().find(|row| row.order == c.order)
            .ok_or(R::Unauthorized)?;
        if application.receipt != c.title || application.producer != digest(&c.producer)?
            || c.own != 0 || !c.deposits.is_empty() || c.junior()? != 0
        {
            return Err(R::Evidence);
        }
        if application.priority == guidance::PriorityV1::Plant && !c.has_commissioning_window() {
            return Err(R::InvalidTerms);
        }
        let fill = seal.fills.get(&c.order).copied().ok_or(R::Evidence)?;
        let required = guidance::mul_ceil(c.principal, batch.policy.first_loss_bp, guidance::BASIS)?;
        if c.principal > fill || locked.is_some_and(|n| n < required) {
            return Err(R::Limit);
        }
        Ok(())
    }""", """structure EconomicAward where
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

""")
rule("economic_purpose", """pub(super) fn requires_commissioning(&self, c: &CommitmentV1) -> Result<bool> {
        if self.terms.rules.priority == confirmed_order_priority() {
            return Ok(false);
        }
        let batch = &self.clearing.as_ref().ok_or(R::Pending)?.batch;
        if batch.mandate != c.mandate || c.mandate != self.terms.id()? {
            return Err(R::Stale);
        }
        let producer = digest(&c.producer)?;
        let row = batch
            .applications
            .iter()
            .filter(|row| row.order == c.order)
            .find(|row| row.receipt == c.title && row.producer == producer)
            .ok_or(R::Evidence)?;
        Ok(row.priority == guidance::PriorityV1::Plant)
    }""", """/-- The lookup is in the same map as admission, with unique order IDs. -/
def rustEconomicPurpose (a : EconomicAward) : Option Bool := do
  if a.confirmedOrder then return false
  guard (a.sealed && a.sameMandate && a.currentTerms)
  guard (a.hasApplication && a.sameReceipt && a.sameProducer)
  return a.plant

""")
rule("economic_reserve", """pub(super) fn reserve(
        &mut self,
        m: &MandateV1,
        c: &CommitmentV1,
        protection: u64,
        height: u64,
    ) -> Result<()> {
        c.validate(m)?;
        if !self.admits(height) || m != &self.terms {
            return Err(R::Closed);
        }
        self.check_award(c, height, Some(protection))?;
        let junior = c.junior()?;
        let senior = sub(c.principal, junior)?;
        if protection > senior {
            return Err(R::InvalidTerms);
        }
        let mut next = self.clone();
        if m.funding == FundingV1::Productive {
            next.schedule(c, height)?;
            next.totals.junior_undrawn = add(next.totals.junior_undrawn, junior)?;
            next.totals.reserved_issue = add(next.totals.reserved_issue, senior)?;
        } else if m.funding != FundingV1::Subscribed {
            return Err(R::Unauthorized);
        }
        let t = &mut next.totals;
        t.undrawn = add(t.undrawn, c.principal)?;
        t.at_risk = add(t.at_risk, uncovered(senior, protection))?;
        let (_, principal) = next.producers.entry(c.producer.clone()).or_insert((c.cluster, 0));
        *principal = add(*principal, c.principal)?;
        let current = next.clusters.entry(c.cluster).or_default();
        *current = add(*current, c.principal)?;
        if next.clusters.len() > 1024 {
            return Err(R::Capacity);
        }
        next.validate()?;
        *self = next;
        Ok(())
    }""", """/-- The source-domain inputs include successful commitment validation,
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

""")
rule("economic_discharge", """pub(super) fn discharge(
        &mut self,
        c: &CommitmentV1,
        before: u64,
        amount: u64,
        junior: u64,
        protection: u64,
    ) -> Result<()> {
        let after = sub(before, sub(amount, junior)?)?;
        let released = sub(uncovered(before, protection), uncovered(after, protection))?;
        self.totals.at_risk = sub(self.totals.at_risk, released)?;
        let (group, principal) = self.producers.get_mut(&c.producer).ok_or(R::Evidence)?;
        if *group != c.cluster {
            return Err(R::Evidence);
        }
        *principal = sub(*principal, amount)?;
        if *principal == 0 {
            self.producers.remove(&c.producer);
        }
        let exposure = self.clusters.get_mut(&c.cluster).ok_or(R::Evidence)?;
        *exposure = sub(*exposure, amount)?;
        if *exposure == 0 {
            self.clusters.remove(&c.cluster);
        }
        Ok(())
    }""", """/-- Discharge within the unpublished transaction. The two lookups belong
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

""")
rule("economic_can_release", """pub(super) fn can_release(&self, m: &MandateV1, height: u64) -> bool {
        !matches!(self.action, EconomicActionV1::Suspend | EconomicActionV1::Terminate)
            && m.sequence > self.extinguished_through
            && height <= m.expires
    }""", """def rustEconomicCanRelease (action : EconomicAction) (order through expiry height : Nat) : Bool :=
  decide (action ≠ .suspend ∧ action ≠ .terminate ∧ order > through ∧ height ≤ expiry)

""")
rule("economic_authenticate", """pub(super) fn authenticate<'a>(
    tx: &StateTransaction<'_, '_>, attempt: &'a Attempt, id: GovernanceAttemptId,
    at: GovernanceAnchorV1,) -> Result<Authenticated<'a>, PassError> {
    let certificate = attempt.certificate_for_execution(id, at)?;
    if !matches!(attempt.proposal(), ProposalKind::EconomicMandate(_))
        || !economic_authority::qualified(attempt.purpose())
    {return Err(PassError::World($purpose:literal,));}
    attempt.validate_bindings()?;
    attempt.validate_restored_bodies(tx.network_id())?;
    if certificate != &attempt.build_certificate() {
        return Err(PassError::World($changed:literal,));
    }
    certificate.validate_checked_v1().map_err(Error::from)?;
    sccp::policy_opening(tx, attempt, certificate)?;
    let certificate_id = checked_anonymous_governance_certificate_id_v1(certificate).map_err(Error::from)?;
    Ok(Authenticated {attempt,certificate: *certificate_id.as_bytes(),height: at.height,})
}""", """structure EconomicChecks where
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

""")
rule("economic_enact", """pub(super) fn enact(self, tx: &mut StateTransaction<'_, '_>,)
    -> Result<Result<(), ExecutionAttemptError<InstructionError>>, PassError> {
    let result = economic_authority::enact(tx, self.attempt, self.certificate, self.height);
    tx.require_storage_admission().map_err(PassError::Storage)?;
    tx.ensure_execution_ready().map_err(PassError::Execution)?;
    Ok(result)
}""", """def rustEconomicEnact (effect : Admission) (storage execution : Bool) : Option Verdict :=
  if storage && execution then
    match effect with | .accept => some .enacted | .reject => some .failed | .defer => none
  else none

""")
rule("selected", """fn of(state: &StateBlock<'_>) -> Result<Option<Self>, PassError> {
    let selected = crate::runtime::catalog::parliament_runtime_enactment::selected(
        state.world.runtime_selection(),).map_err(|reason| {
        PassError::Storage(StateStorageAdmissionError::UnsupportedRuntime {
        height: state._curr_block.height().get(), reason,})})?;
    Ok(selected.then_some(Self(())))}""", "-- Context.selected is the committed root's result-service query.\n")
rule("unavailable", """fn require_result_profile(state: &StateBlock<'_>) -> Result<core::convert::Infallible, PassError> {
    Err(PassError::Storage(StateStorageAdmissionError::UnsupportedRuntime {
    height: state._curr_block.height().get(), reason: $reason:literal.into(),},))}""",
    "-- An unavailable result profile returns an error before preparing any effect.\n\n")
# Other enum variants select disjoint owners and are outside the G3 projection.
rule("dispatch", """fn apply(state: &mut StateBlock<'_>, item: GovernancePassItemV1,
    at: GovernanceAnchorV1, pulse_at: &impl Fn(u64) -> Option<AnonymousSortitionPulseV1>,
    ticket: Option<AdvanceToNativeSlotV1>, rows: &mut GovernanceStartOutputBudgetV1,
    results: &mut RuntimeEnactmentResultsV1,) -> Result<(), PassError> {match item {
    GovernancePassItemV1::HeightProgress => apply_height_progress(ticket, at, rows),
    GovernancePassItemV1::Draw {slot, attempt} => {$($draw:tt)*}
    GovernancePassItemV1::Lifecycle(due) => apply_lifecycle(state, due, at, rows),
    GovernancePassItemV1::Close {attempt, body, ..} => {$($close:tt)*}
    GovernancePassItemV1::Open {attempt, body, ..} => {$($open:tt)*}
    GovernancePassItemV1::EnactParliament {attempt, ..} => {
        runtime_upgrade::apply(state, attempt, at, results)}
    GovernancePassItemV1::PauseConclusion {..} | GovernancePassItemV1::Reconciliation {..} |
        GovernancePassItemV1::EnactPause {..} => Err(PassError::World($msg:literal,)),}}""",
    """def rustG3Item (h : Host) (c : Context) (cert : Certificate) (rows : Rows) : Publication :=
  rustApply h c cert rows

""")


def source_items(root: Path) -> dict[str, str]:
    paths = set(MODULES) | {path for path, _, _ in ITEMS.values()}
    texts = {path: (root / path).read_text() for path in paths}
    code = {path: _source_code(source) for path, source in texts.items()}
    for path, declarations in MODULES.items():
        for declaration in declarations:
            hit = _declaration(code[path], _source_code(declaration), None, path)
            # The locator masks strings. Check the actual path attribute before
            # reading a method from a file that might have been redirected.
            if '"' in declaration and texts[path][hit.start():hit.end()].split() != declaration.split():
                raise ValueError(f"{path}: wrong G3 module owner for {declaration}")
    world = read_body(code[STATE], code[STATE], "pub struct WorldTransaction<'block, 'world>", None, STATE)
    for name, types in WORLD_MAP_ROWS.items():
        field = _token_pattern(f"pub(crate) {name}: WorldMap<'block, 'world, {types}>,")
        if not re.search(r"[,{]\s*" + field, world) or len(re.findall(rf"\b{name}\s*:", world)) != 1:
            raise ValueError(f"{STATE}: unexpected G3 WorldMap binding for {name}")
    items = {name: read_body(texts[path], code[path], decl, owner, path)
             for name, (path, owner, decl) in ITEMS.items()}
    for name, body in DEFERRED_METHODS.items():
        signature = _source_code(body.partition("{")[0])
        items[name] = read_body(texts[DEFERRED], code[DEFERRED], signature, DEFERRED_IMPL, DEFERRED)
    return items


def lower(items: dict[str, str], root: Path = ROOT) -> str:
    """Use rustc as the tokenizer and macro matcher. Only compiler-emitted strings run."""
    prepared = _source_code(items["prepared"])
    if re.search(r"\b(return|break|continue|parliament_anonymous_attempts|economic_records|runtime_change_sets|"
                 r"parliament_anonymous_runtime_enactments)\b", prepared):
        raise ValueError("unexpected control transfer or G3 table access before State publication")
    if len(re.findall(r"\beconomic_records\s*\.\s*apply_in_place\s*\(", items["world"])) != 1:
        raise ValueError("World::apply must publish the deferred economic records exactly once")
    parts = ["#![recursion_limit=\"512\"]"]
    parts.append("macro_rules! table_sequence { ($($field:ident $method:ident)*) => { concat!($(field!($field $method)),*) }; }")
    for category, rules in RULES.items():
        parts.append(f"macro_rules! {category} {{")
        for pattern, pieces in rules:
            emitted = [json.dumps(p, ensure_ascii=False) if isinstance(p, str) else f"{p[0]}!({p[1]})" for p in pieces]
            parts.append(f"({pattern}) => {{ concat!({', '.join(emitted)}) }};")
        parts.append("}")
    parts.append("fn main() {")
    for name in (*ITEMS, *DEFERRED_METHODS):
        parts.append('print!("{}", ' + name + "!{" + items[name] + "});")
    parts.append("}")
    with tempfile.TemporaryDirectory(prefix="parliament-g3-") as directory:
        binary = Path(directory) / "lower"
        built = subprocess.run(["rustc", "--edition=2024", "--crate-name=g3_lower", "-o", str(binary), "-"],
                               cwd=root, input="\n".join(parts), text=True, capture_output=True)
        if built.returncode:
            raise ValueError(f"G3 Rust source is outside the checked lowering grammar:\n{built.stderr}")
        functions = subprocess.run([str(binary)], check=True, capture_output=True, text=True).stdout
    anchors = []
    for name, (path, _, declaration) in ITEMS.items():
        needle = ("GovernancePassItemV1::EnactParliament { attempt, .. } => {"
                  if name == "dispatch" else declaration.split("] ")[-1])
        anchors.append(f"-- Rust: {path}::{needle}")
    return HEADER + "\n".join(anchors) + "\n" + TYPES + functions + "end ParliamentUpgrade.G3Rust\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="verify the source-derived Lean module (default)")
    mode.add_argument("--write", action="store_true", help="regenerate the source-derived Lean module")
    args = parser.parse_args()
    try:
        generated = lower(source_items(ROOT))
        if args.write:
            OUTPUT.write_text(generated)
        elif generated != OUTPUT.read_text():
            raise ValueError("stale G3 Rust lowering: regenerate with --write and check the Lean proof")
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        return 1
    print(f"Checked {len(ITEMS)} G3 Rust functions and {len(DEFERRED_METHODS)} deferred map methods.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
