#!/usr/bin/env python3
"""Lower sealed-body, immutable sortition request and canonical identity checks.

The admitted body observation is success. The two actually installed identity
providers share the semantic guards and have separate primitive hash outcomes.
"""
import argparse
from pathlib import Path
import re
import subprocess

from parliament_activation_rust import capture
from parliament_certificate_refinement import CERT, CHECKED, POLICY, RULES as CERT_RULES
from parliament_ballot_ir import item_prefix
from sumeragi_rust_source import _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
TYPES = "crates/iroha_data_model/src/governance/types.rs"
IDENTITY = "crates/iroha_data_model/src/governance/anonymous_ballot/identity.rs"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/SealRustSource.lean"

# rustc matches complete items. Captured coefficients and comparisons feed the
# generated program. Changes to the remaining control flow require a new lowering.
RULES = {
    "seal": (CERT, 'AnonymousSealedBodyV1', 'fn validate_using<I: checked::Identities>(', CERT_RULES["seal"][2]),
    "lookup": (POLICY, 'FrozenParliamentAttemptPolicyV1', 'pub fn required_body(', """pub fn required_body(&self, body: ParliamentBody) -> Option<&RequiredBodyPolicyV1> {
    self.required_bodies
        .iter()
        .find(|required| required.body == body)
}"""),
    "entry_installed": (CERT, 'AnonymousSealedBodyV1', 'pub fn validate(', """pub fn validate(
    &self,
    governance_attempt_id: GovernanceAttemptId,
    policy: &FrozenParliamentAttemptPolicyV1,
) -> Result<(), AnonymousGovernanceCertificateErrorV1> {
    self.validate_using(governance_attempt_id, policy, &checked::Installed)
}"""),
    "entry_checked": (CHECKED, 'AnonymousSealedBodyV1', 'pub fn validate_checked_v1(', """pub fn validate_checked_v1(
    &self,
    attempt: GovernanceAttemptId,
    policy: &FrozenParliamentAttemptPolicyV1,
) -> Result<(), CheckedAnonymousGovernanceCertificateErrorV1> {
    self.validate_using(attempt, policy, &Checked)
}"""),
    "installed_request_valid": (CHECKED, 'impl Identities for Installed', 'fn request_valid(', """fn request_valid(&self, request: &SortitionRequestV1) -> Result<bool, Self::Error> {
    Ok(request.validate(None).is_ok())
}"""),
    "installed_election": (CHECKED, 'impl Identities for Installed', 'fn election(', """fn election(
    &self,
    attempt: GovernanceAttemptId,
    body: ParliamentBody,
    sequence: u32,
) -> Result<BodyElectionAttemptId, Self::Error> {
    Ok(BodyElectionAttemptId::derive_v1(attempt, body, sequence))
}"""),
    "installed_body": (CHECKED, 'impl Identities for Installed', 'fn body(', """fn body(
    &self,
    election: BodyElectionAttemptId,
    roster: &Digest512,
) -> Result<BodyInstanceId, Self::Error> {
    Ok(anonymous_body_instance_id_v1(election, roster))
}"""),
    "checked_request_valid": (CHECKED, 'impl Identities for Checked', 'fn request_valid(', """fn request_valid(&self, request: &SortitionRequestV1) -> Result<bool, Self::Error> {
    match request.validate_checked_v1(None) {
        Ok(()) => Ok(true),
        Err(CheckedSortitionRequestErrorV1::Rejected(_)) => Ok(false),
        Err(CheckedSortitionRequestErrorV1::Codec(error)) => Err(error.into()),
    }
}"""),
    "checked_election": (CHECKED, 'impl Identities for Checked', 'fn election(', """fn election(
    &self,
    attempt: GovernanceAttemptId,
    body: ParliamentBody,
    sequence: u32,
) -> Result<BodyElectionAttemptId, Self::Error> {
    Ok(BodyElectionAttemptId::derive_checked_v1(
        attempt, body, sequence,
    )?)
}"""),
    "checked_body": (CHECKED, 'impl Identities for Checked', 'fn body(', """fn body(
    &self,
    election: BodyElectionAttemptId,
    roster: &Digest512,
) -> Result<BodyInstanceId, Self::Error> {
    Ok(checked_anonymous_body_instance_id_v1(election, roster)?)
}"""),
    "guards": (TYPES, 'SortitionRequestV1', 'fn validate_with_identity<E: From<SortitionRequestErrorV1>>(', """fn validate_with_identity<E: From<SortitionRequestErrorV1>>(
    &self,
    last_consumed_pulse_height: Option<u64>,
    allow_empty_candidate_snapshot: bool,
    identity: impl FnOnce() -> Result<SortitionRequestId, E>,
) -> Result<(), E> {
    if self.id.as_bytes() == &[0; 32]
        || self.governance_attempt_id.as_bytes() == &[0; 32]
        || self.body_election_attempt_id.as_bytes() == &[0; 32]
        || self.candidate_root == [0; 32]
        || self.beacon_session_id.as_bytes() == &[0; 32]
    {
        return Err(SortitionRequestErrorV1::ZeroBinding.into());
    }
    if self.id != identity()? {
        return Err(SortitionRequestErrorV1::NonCanonicalIdentifier.into());
    }
    if self.candidate_count == 0 && !allow_empty_candidate_snapshot {
        return Err(SortitionRequestErrorV1::EmptyCandidateSnapshot.into());
    }
    if self.candidate_count $candidates_op:tt MAX_PARLIAMENT_CITIZENS_V1 {
        return Err(SortitionRequestErrorV1::CandidateCountExceedsMaximum {
            candidate_count: self.candidate_count,
            maximum: MAX_PARLIAMENT_CITIZENS_V1,
        }
        .into());
    }
    if self.target_seats == 0 {
        return Err(SortitionRequestErrorV1::ZeroTargetSeats.into());
    }
    if self.target_seats $target_op:tt MAX_PARLIAMENT_BODY_TARGET_SEATS_V1 {
        return Err(SortitionRequestErrorV1::TargetSeatsExceedMaximum {
            target_seats: self.target_seats,
            maximum: MAX_PARLIAMENT_BODY_TARGET_SEATS_V1,
        }
        .into());
    }
    if self.request_height == 0 {
        return Err(SortitionRequestErrorV1::ZeroRequestHeight.into());
    }
    if self.pulse_height == 0 {
        return Err(SortitionRequestErrorV1::ZeroPulseHeight.into());
    }
    if self.pulse_height $future_op:tt self.request_height {
        return Err(SortitionRequestErrorV1::PulseNotStrictlyFuture {
            request_height: self.request_height,
            pulse_height: self.pulse_height,
        }
        .into());
    }
    if let Some(last_consumed_pulse_height) = last_consumed_pulse_height
        && self.pulse_height $last_op:tt last_consumed_pulse_height
    {
        return Err(SortitionRequestErrorV1::PulseAlreadyConsumed {
            pulse_height: self.pulse_height,
            last_consumed_pulse_height,
        }
        .into());
    }
    Ok(())
}"""),
    "validate_checked": (TYPES, 'SortitionRequestV1', 'pub fn validate_checked_v1(', """pub fn validate_checked_v1(
    &self,
    last_consumed_pulse_height: Option<u64>,
) -> Result<(), CheckedSortitionRequestErrorV1> {
    self.validate_with_identity(last_consumed_pulse_height, false, || {
        self.canonical_id_checked_v1().map_err(Into::into)
    })
}"""),
    "validate_installed": (TYPES, 'SortitionRequestV1', 'pub fn validate(', """pub fn validate(
    &self,
    last_consumed_pulse_height: Option<u64>,
) -> Result<(), SortitionRequestErrorV1> {
    self.validate_with_candidate_policy(last_consumed_pulse_height, false)
}"""),
    "candidate": (TYPES, 'SortitionRequestV1', 'fn validate_with_candidate_policy(', """fn validate_with_candidate_policy(
    &self,
    last_consumed_pulse_height: Option<u64>,
    allow_empty_candidate_snapshot: bool,
) -> Result<(), SortitionRequestErrorV1> {
    self.validate_with_identity(
        last_consumed_pulse_height,
        allow_empty_candidate_snapshot,
        || Ok(self.canonical_id()),
    )
}"""),
    "request_id": (TYPES, 'SortitionRequestV1', 'pub fn canonical_id(', """pub fn canonical_id(&self) -> SortitionRequestId {
    SortitionRequestId::new(crate::governance_fingerprint::fingerprint(
        crate::governance_fingerprint::SORTITION_REQUEST_ID_V1,
        &SortitionRequestIdPreimageV1 {
            governance_attempt_id: self.governance_attempt_id,
            body_election_attempt_id: self.body_election_attempt_id,
            body: self.body,
            candidate_root: self.candidate_root,
            candidate_count: self.candidate_count,
            target_seats: self.target_seats,
            request_height: self.request_height,
            pulse_height: self.pulse_height,
            beacon_session_id: self.beacon_session_id,
        },
    ))
}"""),
    "request_id_checked": (TYPES, 'SortitionRequestV1', 'pub fn canonical_id_checked_v1(', """pub fn canonical_id_checked_v1(
    &self,
) -> Result<SortitionRequestId, norito::core::DecodeAttemptError> {
    crate::governance_fingerprint::checked_fingerprint(
        crate::governance_fingerprint::SORTITION_REQUEST_ID_V1,
        &SortitionRequestIdPreimageV1 {
            governance_attempt_id: self.governance_attempt_id,
            body_election_attempt_id: self.body_election_attempt_id,
            body: self.body,
            candidate_root: self.candidate_root,
            candidate_count: self.candidate_count,
            target_seats: self.target_seats,
            request_height: self.request_height,
            pulse_height: self.pulse_height,
            beacon_session_id: self.beacon_session_id,
        },
    )
    .map(SortitionRequestId::new)
}"""),
    "election_id": (TYPES, 'BodyElectionAttemptId', 'pub fn derive_v1(', """pub fn derive_v1(
    governance_attempt_id: GovernanceAttemptId,
    body: ParliamentBody,
    sequence: u32,
) -> Self {
    Self::new(crate::governance_fingerprint::fingerprint(
        crate::governance_fingerprint::BODY_ELECTION_ATTEMPT_ID_V1,
        &BodyElectionAttemptIdPreimageV1 {
            governance_attempt_id,
            body,
            sequence,
        },
    ))
}"""),
    "election_id_checked": (TYPES, 'BodyElectionAttemptId', 'pub fn derive_checked_v1(', """pub fn derive_checked_v1(
    governance_attempt_id: GovernanceAttemptId,
    body: ParliamentBody,
    sequence: u32,
) -> Result<Self, norito::core::DecodeAttemptError> {
    crate::governance_fingerprint::checked_fingerprint(
        crate::governance_fingerprint::BODY_ELECTION_ATTEMPT_ID_V1,
        &BodyElectionAttemptIdPreimageV1 {
            governance_attempt_id,
            body,
            sequence,
        },
    )
    .map(Self::new)
}"""),
    "instance_id": (IDENTITY, None, 'pub fn anonymous_body_instance_id_v1(', """pub fn anonymous_body_instance_id_v1(
    election_attempt_id: BodyElectionAttemptId,
    roster_root: &Digest512,
) -> BodyInstanceId {
    BodyInstanceId::new(fingerprint(
        ANONYMOUS_BODY_INSTANCE_ID_V1,
        &AnonymousBodyInstanceIdPreimageV1 {
            election_attempt_id,
            roster_root: *roster_root,
        },
    ))
}"""),
    "instance_id_checked": (IDENTITY, None, 'pub fn checked_anonymous_body_instance_id_v1(', """pub fn checked_anonymous_body_instance_id_v1(
    election_attempt_id: BodyElectionAttemptId,
    roster_root: &Digest512,
) -> Result<BodyInstanceId, norito::core::DecodeAttemptError> {
    crate::governance_fingerprint::checked_fingerprint(
        ANONYMOUS_BODY_INSTANCE_ID_V1,
        &AnonymousBodyInstanceIdPreimageV1 {
            election_attempt_id,
            roster_root: *roster_root,
        },
    )
    .map(BodyInstanceId::new)
}"""),
}

LIMITS = {
    "max_pool": ("MAX_PARLIAMENT_CITIZENS_V1", "pool_limit"),
    "max_target": ("MAX_PARLIAMENT_BODY_TARGET_SEATS_V1", "target_limit"),
}


def sources(root=ROOT):
    def code(text):
        return _source_code(text).replace("#[must_use]", " " * len("#[must_use]"))

    items = {}
    for key, (path, owner, head, _) in RULES.items():
        src = (root / path).read_text()
        if owner:
            impl = owner if owner.startswith("impl ") else f"impl {owner}"
            src = read_body(src, code(src), impl, None, path)
        items[key] = read_body(src, code(src), head, owner, path)
    src = code((root / TYPES).read_text())
    for key, (name, _) in LIMITS.items():
        head = f"pub const {name}:"
        matches = list(re.finditer(re.escape(head) + r"[^;]+;", src))
        if len(matches) != 1 or item_prefix(TYPES, head)[0]:
            raise ValueError(f"expected unconditional {name}")
        items[key] = matches[0].group()
    if item_prefix(CERT.rsplit("/", 1)[0] + ".rs", "mod identity;")[0]:
        raise ValueError("unexpected identity module")
    return items


def generate(items=None):
    items = sources() if items is None else items
    patterns = {name: (rule, items[name]) for name, (_, _, _, rule) in RULES.items()}
    for key, (name, capture_name) in LIMITS.items():
        patterns[key] = (f"pub const {name}: u32 = ${capture_name}:literal;", items[key])
    raw = capture(patterns)
    op = {"==": "=", "!=": "≠", "<": "<", "<=": "≤", ">": ">", ">=": "≥"}
    constants = {key: int(raw[key].replace("_", "")) for key in ("pool_limit", "target_limit")}
    assert all(0 <= n < 2**32 for n in constants.values())
    return f"""import ParliamentUpgrade.CertificateRefinement

/-! Generated by parliament_seal_refinement.py. The checked and installed identity
providers share the same positive observation. Hashing and canonical encoding are
primitive operations whose actual results can refuse. Heights and keys keep their
unsigned order and zero identity in the natural-number projection. -/

-- Rust: {CERT}::impl AnonymousSealedBodyV1 {{
-- Rust: {POLICY}::impl FrozenParliamentAttemptPolicyV1 {{
-- Rust: {CHECKED}::impl Identities for Checked {{
-- Rust: {CHECKED}::impl Identities for Installed {{
-- Rust: {TYPES}::impl SortitionRequestV1 {{
-- Rust: {TYPES}::impl BodyElectionAttemptId {{
-- Rust: {TYPES}::pub const MAX_PARLIAMENT_CITIZENS_V1:
-- Rust: {TYPES}::pub const MAX_PARLIAMENT_BODY_TARGET_SEATS_V1:
-- Rust: {IDENTITY}::pub fn anonymous_body_instance_id_v1(
-- Rust: {IDENTITY}::pub fn checked_anonymous_body_instance_id_v1(

namespace ParliamentUpgrade.SealRust
open CertificateRust

structure Policy where
  targets : List (Fin 10 × UInt16)
  maxRetries : Nat

/-- The remaining fields of the raw seal. Request ID and heights come from the same
sortition request via SealInput. The request body and election can disagree with the
outer seal until checked. -/
structure Fields where
  roster : Nat
  assignment : Nat
  requestAttempt : Nat
  requestElection : Nat
  requestRole : Fin 10
  candidateRoot : Nat
  candidates : UInt32
  target : UInt32
  beaconSession : Nat

structure RequestPreimage where
  attempt : Nat
  election : Nat
  role : Fin 10
  candidateRoot : Nat
  candidates : UInt32
  target : UInt32
  requestHeight : Nat
  pulseHeight : Nat
  beaconSession : Nat

def preimage (s : SealInput) (f : Fields) : RequestPreimage :=
  ⟨f.requestAttempt, f.requestElection, f.requestRole, f.candidateRoot, f.candidates,
   f.target, s.requestHeight, s.pulseHeight, f.beaconSession⟩

structure Identities where
  request : RequestPreimage → Option Nat
  election : Nat → Fin 10 → Nat → Option Nat
  body : Nat → Nat → Option Nat

/-- The two certificate providers invoke the request validator with no previously
consumed pulse and with an empty candidate snapshot disallowed. -/
def requestValid (ids : Identities) (id : Nat) (r : RequestPreimage)
    (consumed : Option Nat) (allowEmpty : Bool) : Bool :=
  if id = 0 ∨ r.attempt = 0 ∨ r.election = 0 ∨ r.candidateRoot = 0 ∨ r.beaconSession = 0 then false
  else if ids.request r ≠ some id then false
  else if r.candidates.toNat = 0 ∧ allowEmpty = false then false
  else if r.candidates.toNat {op[raw["candidates_op"]]} {constants["pool_limit"]} then false
  else if r.target.toNat = 0 then false
  else if r.target.toNat {op[raw["target_op"]]} {constants["target_limit"]} then false
  else if r.requestHeight = 0 ∨ r.pulseHeight = 0 then false
  else if r.pulseHeight {op[raw["future_op"]]} r.requestHeight then false
  else !(consumed.any fun last => decide (r.pulseHeight {op[raw["last_op"]]} last))

def validSeal (ids : Identities) (p : Policy) (attempt : Nat) (s : SealInput) (f : Fields) : Bool :=
  match p.targets.lookup s.role with
  | none => false
  | some target =>
    if s.instanceId = 0 ∨ s.election = 0 ∨ s.pulseId = 0 ∨ f.roster = 0 ∨ f.assignment = 0 then false
    else if !requestValid ids s.request (preimage s f) none false ||
        decide ((f.requestAttempt, f.requestElection, f.requestRole) ≠ (attempt, s.election, s.role)) then false
    else if f.target.toNat ≠ target.toNat then false
    else if s.seats.toNat {op[raw["empty"]]} 0 ∨ s.seats.toNat > target.toNat ∨ s.seats.toNat > f.candidates.toNat then false
    else if s.sequence > p.maxRetries then false
    else ids.election attempt s.role s.sequence == some s.election && ids.body s.election f.roster == some s.instanceId

def bodyCalls (h : BodyCalls) (ids : Identities) (p : Policy) (fields : Nat → Fields) : BodyCalls :=
  {{ h with validSeal := fun attempt s => validSeal ids p attempt s (fields s.payload) }}

end ParliamentUpgrade.SealRust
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
            raise ValueError("stale sealed-body translation")
    except (KeyError, ValueError, OSError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"{exc}\n")
    print("Checked Parliament sealed-body validation and both sortition identity providers.")


if __name__ == "__main__":
    main()
