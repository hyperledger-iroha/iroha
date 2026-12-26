#!/usr/bin/env python3
"""Lower Core's restored-attempt certificate and ordered result-table checks."""

import argparse
from pathlib import Path
import subprocess

from sumeragi_rust_source import _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
CORE = "crates/iroha_core/src/governance/parliament_anonymous.rs"
ATTEMPT = "AnonymousParliamentAttemptStateV1"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/RestoreSource.lean"
ITEMS = {}


def method(key, rust_head, lean_head, steps, owner=ATTEMPT, path=CORE):
    ITEMS[key] = (path, owner, rust_head, lean_head, steps)


method("build", "fn build_certificate(&self) -> AnonymousGovernanceCertificateV1",
       "def build (fields : Metadata P H D) (results : List (Nat × R)) : Packet P H D R :=", [
    ("AnonymousGovernanceCertificateV1 {", "  {"),
    ("purpose: self.purpose,", "    purpose := fields.purpose"),
    ("proposal_content_id: self.attempt.proposal_content_id,", "    content := fields.content"),
    ("governance_attempt_id: self.attempt.id,", "    attempt := fields.attempt"),
    ("governance_attempt_sequence: self.attempt.sequence,", "    sequence := fields.sequence"),
    ("risk_tier: self.attempt.risk_tier,", "    risk := fields.risk"),
    ("policy: self.policy.clone(),", "    policy := fields.policy"),
    ("body_bindings: self.results.values().cloned().collect(),", "    rows := results.map Prod.snd"),
    ("effect_preimage_hash: self.effect_preimage_hash,", "    effect := fields.effect"),
    ("expected_head: self.expected_head,", "    expectedHead := fields.expectedHead"),
    ("}", "  }"),
])
method("sealedBody", "#[must_use] pub fn sealed_body(&self, body: ParliamentBody) -> Option<&AnonymousSealedBodyV1>",
       "def sealedBody (bodies : List (Nat × S)) (role : Nat) : Option S :=", [
    ("self.bodies.get(&body).map(|state| &state.sealed)", "  bodies.lookup role"),
])
method("validateResult", "fn validate_result(&self, binding: &AnonymousParliamentBodyBindingV1,) -> Result<(), AnonymousParliamentErrorV1>",
       "def validateResult (c : Calls S R) (o : BallotBinding.Origin) (id : Nat) (risk : Fin 4) (r : R) : Bool :=", [
    ("binding.validate_checked_v1(self.attempt.proposal_content_id, self.attempt.id, self.attempt.risk_tier, &self.policy,)?;",
     "  let row := c.view r"),
    ("Ok(())", "  (CertificateRust.validateBody c.body o.content id risk row.1 row.2).isSome"),
])
method("bodies", "fn validate_restored_bodies(&self, network_id: &NetworkId,) -> Result<(), AnonymousParliamentErrorV1>",
       "def checkTables [DecidableEq S] (c : Calls S R) (o : BallotBinding.Origin) (id network : Nat) (risk : Fin 4)\n"
       "    (bodies : List (Nat × S)) (results : List (Nat × R)) : Bool :=", [
    ("use AnonymousParliamentErrorV1 as Error;", ""),
    ("for (body, state) in &self.bodies { if *body != state.sealed.body { return Err(Error::Restore { field: \"bodies\" }); } self.check_seal(&state.sealed)?; }",
     "  bodies.all (fun (role, s) => decide (role = c.role s) && c.checkSeal s) &&"),
    ("for (body, binding) in &self.results {", "  results.all (fun (role, r) =>"),
    ('if self.sealed_body(*body) != Some(&binding.sealed) { return Err(Error::Restore { field: "results" }); }',
     "    decide (sealedBody bodies role = some (c.sealOf r)) &&"),
    ("self.validate_result(binding)?;", "    validateResult c o id risk r &&"),
    ("if let Some(ballot) = binding.ballot() { self.check_closure(&binding.sealed, &ballot.closure, network_id)?; } }",
     "    match c.view r with\n    | (s, .ballot b) => (BindingRust.closure c.closure s.seal o id network b.closure).isSome\n    | (_, .finding ..) => true)"),
    ("Ok(())", ""),
])
method("restore", "pub fn validate(&self, network_id: &NetworkId) -> Result<(), AnonymousParliamentErrorV1>",
       "def validate [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]\n"
       "    (c : Calls S R) (d : BindingRust.Digests) (i : BindingRust.Inputs) (o : BallotBinding.Origin)\n"
       "    (action : Enactment.Action) (network : Nat) (fields : Metadata P H D) (bodies : List (Nat × S))\n"
       "    (results : List (Nat × R)) (stored : Option (Packet P H D R)) (status : Status)\n"
       "    (aux : Remaining) (check : Packet P H D R → Bool) : Option Unit := do", [
    ("use AnonymousParliamentErrorV1 as Error; use GovernanceAttemptStatusV1 as Status;", ""),
    ("self.validate_bindings()?;", "  let original := fields.origin o\n  BindingRust.bindings d i original action fields.attempt"),
    ("self.validate_restored_bodies(network_id)?;", "  guard (checkTables c original fields.attempt network fields.risk bodies results)"),
    ("let passed = self.passed_bodies()?;", "  let passed ← aux.passed"),
    ('if !self.results.keys().copied().eq(passed.iter().copied()) { return Err(Error::Restore { field: "results" }); }', "  guard (results.map Prod.fst = passed)"),
    ('if self.rejection.is_some() != (self.attempt.status == Status::Rejected) { return Err(Error::Restore { field: "rejection" }); }',
     "  guard (aux.hasRejection = decide (status = .rejected))"),
    ("if let Some(rejection) = &self.rejection { self.validate_restored_rejection(rejection, network_id)?; }", "  guard (!aux.hasRejection || aux.rejectionValid)"),
    ("let certified = !matches!(self.attempt.status, Status::Active | Status::Rejected);", "  let certified := status != .active && status != .rejected"),
    ('if certified != self.certificate.is_some() || self.certificate.as_ref().is_some_and(|certificate| *certificate != self.build_certificate()) { return Err(Error::Restore { field: "certificate", }); }',
     "  guard (certified = stored.isSome)\n  guard (stored.all fun cert => decide (cert = build fields results))"),
    ("if let Some(certificate) = &self.certificate { certificate.validate_checked_v1()?; }", "  guard (stored.all check)"),
    ("self.validate_restored_execution()?;", "  guard aux.executionValid"),
    ("self.validate_lifecycle(network_id)", "  guard aux.lifecycleValid"),
])
method("headSubject", "const fn expected_head_subject(head: GovernanceExpectedHeadV1) -> [u8; 32]",
       "def headSubject : CertificateHeaderRust.ExpectedHead → Nat", [
    ("match head { GovernanceExpectedHeadV1::Absent(head) => head.subject_id, GovernanceExpectedHeadV1::Present(head) => head.subject_id, }",
     "  | .absent subject | .present subject .. => subject"),
], owner=None)
method("headValid", "fn expected_head_is_valid(head: GovernanceExpectedHeadV1) -> bool",
       "def headValid : CertificateHeaderRust.ExpectedHead → Bool", [
    ("match head { GovernanceExpectedHeadV1::Absent(head) => head.subject_id != [0; 32], GovernanceExpectedHeadV1::Present(head) => { head.subject_id != [0; 32] && head.version != 0 && head.head_root != [0; 32] } }",
     "  | .absent subject => decide (subject ≠ 0)\n  | .present subject version root => decide (subject ≠ 0 ∧ version ≠ 0 ∧ root ≠ 0)"),
], owner=None)
method("purposeAdmits", "pub fn admits(&self, proposal: &ProposalKind) -> Result<(), ParliamentBallotPurposeErrorV1>",
       "def purposeAdmitsRuntime (_ : CertificateHeaderRust.Purpose) : Bool :=", [
    ("match (self, proposal) { (Self::NetworkBootstrap(_), ProposalKind::RuntimeUpgrade(_)) | (Self::CandidateTesting(_) | Self::Qualified(_), _) => Ok(()), (Self::NetworkBootstrap(_), _) => { Err(ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly) } }",
     "  true"),
], "ParliamentBallotPurposeV1", "crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs")
method("production", "#[must_use] pub const fn is_production(&self) -> bool",
       "def production : CertificateHeaderRust.Purpose → Bool", [
    ("matches!(self, Self::Qualified(_) | Self::NetworkBootstrap(_))",
     "  | .qualified _ | .bootstrap .. => true\n  | .candidate .. => false"),
], "ParliamentBallotPurposeV1", "crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs")
method("terminal", "#[must_use] pub const fn is_terminal(&self) -> bool",
       "def terminal (purpose : CertificateHeaderRust.Purpose) : Status → Bool", [
    ("match self.attempt.status { GovernanceAttemptStatusV1::Active => false,",
     "  | .active => false"),
    ("GovernanceAttemptStatusV1::Certified => !self.purpose.is_production(),",
     "  | .certified => !production purpose"),
    ("GovernanceAttemptStatusV1::Rejected | GovernanceAttemptStatusV1::Enacted | GovernanceAttemptStatusV1::Superseded | GovernanceAttemptStatusV1::ExecutionFailed => true, }",
     "  | .rejected | .enacted | .superseded | .executionFailed => true"),
])

TYPES = """
namespace ParliamentUpgrade.RestoreRust
abbrev Row := CertificateRust.SealInput × CertificateRust.Payload

/-- P, H, D and R retain the entire concrete purpose, policy, expected head and row.
Equality on each denotes structural Rust equality. Tables are enumerated in BTreeMap order. -/
structure Metadata (P H D : Type) where
  purpose : P
  content : Nat
  attempt : Nat
  sequence : UInt32
  risk : Fin 4
  policy : H
  effect : Nat
  expectedHead : D
  deriving DecidableEq

def Metadata.origin (m : Metadata P H D) (o : BallotBinding.Origin) : BallotBinding.Origin :=
  { o with content := m.content, sequence := m.sequence.toNat, effect := m.effect }

structure Packet (P H D R : Type) extends Metadata P H D where
  rows : List R
  deriving DecidableEq

/-- Pure getters project a single native binding and its seal. The policy in body
and closure calls is the frozen policy of the attempt being validated. -/
structure Calls (S R : Type) where
  role : S → Nat
  checkSeal : S → Bool
  sealOf : R → S
  view : R → Row
  body : CertificateRust.BodyCalls
  closure : BindingRust.ClosureCalls

inductive Status | active | rejected | certified | enacted | superseded | executionFailed
  deriving DecidableEq, BEq

structure Remaining where
  passed : Option (List Nat)
  hasRejection : Bool
  rejectionValid : Bool
  executionValid : Bool
  lifecycleValid : Bool
"""


def sources():
    result = {}
    for key, (path, owner, head, _, _) in ITEMS.items():
        text = (ROOT / path).read_text()
        result[key] = read_body(text, _source_code(text), head, owner, path)
    return result


def lower(actual):
    patterns = {k: head + " {\n" + "\n".join(r for r, _ in steps) + "\n}"
                for k, (_, _, head, _, steps) in ITEMS.items()}
    match_rust_tokens(actual, patterns, ROOT)
    anchors = [f"-- Rust: {path}::{head.removeprefix('#[must_use] ').split('(')[0]}("
               for path, _, head, _, _ in ITEMS.values()]
    defs = [head + "\n" + "\n".join(lean for _, lean in steps if lean)
            for _, _, _, head, steps in ITEMS.values()]
    return ("import ParliamentUpgrade.CertificateHeader\n\n"
            "/-! Generated from the restored-attempt validator and certificate builder. -/\n"
            + "\n".join(anchors) + "\n" + TYPES + "\n" + "\n\n".join(defs)
            + "\n\nend ParliamentUpgrade.RestoreRust\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    try:
        program = lower(sources())
        if args.write:
            OUTPUT.write_text(program)
        elif OUTPUT.read_text() != program:
            raise ValueError(f"stale generated {OUTPUT.name}")
    except (OSError, ValueError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"{err}\n")
    print("Checked the Rust attempt restore, full certificate rebuild and ordered result-table checks.")
