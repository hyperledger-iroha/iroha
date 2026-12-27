#!/usr/bin/env python3
"""Extract Confirmation freshness and public-finding decisions from their owning Rust impl."""

from __future__ import annotations

import argparse
from pathlib import Path

from parliament_activation_rust import capture
from parliament_ballot_ir import item_prefix
from sumeragi_rust_source import _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
BASE = "crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate"
CERT = BASE + ".rs"
CHECKED = BASE + "/checked.rs"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/CertificateRules.lean"
OWNER = "AnonymousSealedBodyV1"

BALLOT_CERT = BASE.rsplit("/", 1)[0] + "/certificate.rs"
TOP = {"scan", "body", "certifying", "at", "enact", "validate", "scan_checked"}

POLICY = BASE.rsplit("/", 1)[0] + "/policy.rs"
BODY_OWNERS = {'dispatch': 'AnonymousParliamentBodyBindingV1', 'ballotof': 'AnonymousParliamentBodyBindingV1', 'seal': 'AnonymousSealedBodyV1', 'mode': 'BodyDecisionModeV1', 'locked': 'FrozenParliamentAttemptPolicyV1'}

RULES = {
    "dispatch": (CERT, "fn validate_using<I: checked::Identities>(", """fn validate_using<I: checked::Identities>(
        &self,
        proposal_content_id: ProposalContentId,
        governance_attempt_id: GovernanceAttemptId,
        risk_tier: RiskTierV1,
        policy: &FrozenParliamentAttemptPolicyV1,
        identities: &I,
    ) -> Result<(), I::Error> {
        use AnonymousGovernanceCertificateErrorV1 as Error;

        let sealed = &self.sealed;
        sealed.validate_using(governance_attempt_id, policy, identities)?;
        if self.result_height $after_pulse:tt sealed.sortition_request.pulse_height {
            return Err(Error::InvalidLifecycle.into());
        }
        match (BodyDecisionModeV1::of(sealed.body), &self.result) {
            (BodyDecisionModeV1::PublicFinding, AnonymousBodyResultV1::PublicFinding(result)) => {
                sealed.validate_public_finding_using(governance_attempt_id, result, identities)
            }
            (BodyDecisionModeV1::AnonymousBallot, AnonymousBodyResultV1::Ballot(ballot)) => {
                ballot
                    .validate(
                        &policy
                            .ballot_policy(risk_tier, sealed.body)
                            .map_err(Error::from)?,
                    )
                    .map_err(Error::from)?;
                let closure = &ballot.closure;
                let field = sealed
                    .closure_mismatch(proposal_content_id, governance_attempt_id, closure)
                    .or_else(|| {
                        (closure.closure_anchor.height $anchor_height:tt self.result_height)
                            .then_some("closure_anchor")
                    });
                field.map_or(Ok(()), |field| Err(Error::BallotContext { field }.into()))
            }
            _ => Err(Error::ResultKind { body: sealed.body }.into()),
        }
    }"""),
    "ballotof": (CERT, "pub fn ballot(", """pub fn ballot(&self) -> Option<&AnonymousBallotCertificateBindingV1> {
        match &self.result {
            AnonymousBodyResultV1::Ballot(ballot) => Some(ballot),
            AnonymousBodyResultV1::PublicFinding(_) => None,
        }
    }"""),
    "seal": (CERT, "fn validate_using<I: checked::Identities>(", """fn validate_using<I: checked::Identities>(
        &self,
        governance_attempt_id: GovernanceAttemptId,
        policy: &FrozenParliamentAttemptPolicyV1,
        identities: &I,
    ) -> Result<(), I::Error> {
        use AnonymousGovernanceCertificateErrorV1 as Error;

        let required = policy
            .required_body(self.body)
            .ok_or(Error::UnrequiredBody { body: self.body })?;
        let request = &self.sortition_request;
        if self.body_instance_id.as_bytes() == &[0; 32]
            || self.election_attempt_id.as_bytes() == &[0; 32]
            || self.beacon_pulse_id.as_bytes() == &[0; 32]
            || self.roster_root.as_bytes() == &[0; 64]
            || self.assignment_root == [0; 32]
        {
            return Err(Error::ZeroBinding.into());
        }
        if !identities.request_valid(request)?
            || (
                request.governance_attempt_id,
                request.body_election_attempt_id,
                request.body,
            ) != (governance_attempt_id, self.election_attempt_id, self.body)
        {
            return Err(Error::SortitionRequestMismatch.into());
        }

        if request.target_seats != u32::from(required.target_seats) {
            return Err(Error::SortitionRequestMismatch.into());
        }
        if self.seats $empty:tt 0
            || self.seats > required.target_seats
            || u32::from(self.seats) > request.candidate_count
        {
            return Err(Error::InvalidSeatCount.into());
        }
        if self.election_attempt_sequence > policy.sortition_policy.max_sortition_retries {
            return Err(Error::RetryLimitExceeded.into());
        }
        if self.election_attempt_id
            != identities.election(
                governance_attempt_id,
                self.body,
                self.election_attempt_sequence,
            )?
            || self.body_instance_id
                != identities.body(self.election_attempt_id, &self.roster_root)?
        {
            return Err(Error::NonCanonicalIdentifier.into());
        }
        Ok(())
    }"""),
    "mode": (POLICY, "pub fn of(body: ParliamentBody)", """pub fn of(body: ParliamentBody) -> Self {
        if is_binding_body(body) {
            Self::AnonymousBallot
        } else {
            Self::PublicFinding
        }
    }"""),
    "locked": (POLICY, "pub fn ballot_policy(", """pub fn ballot_policy(
        &self,
        risk_tier: RiskTierV1,
        body_role: ParliamentBody,
    ) -> Result<FrozenBallotPolicyV1, FrozenBallotPolicyErrorV1> {
        if !is_binding_body(body_role) {
            return Err(FrozenBallotPolicyErrorV1::NotBindingBody { body: body_role });
        }
        let binding = self
            .binding
            .ok_or(FrozenBallotPolicyErrorV1::MissingBindingPolicy)?;
        let policy = FrozenBallotPolicyV1 {
            governance_policy_version: self.governance_policy_version,
            required_bodies: self.required_bodies.clone(),
            sortition_policy: self.sortition_policy.clone(),
            lifecycle_policy: self.lifecycle_policy,
            binding,
            risk_tier,
            body_role,
            minimum_sealed_seats: MIN_SEALED_SEATS_V1,
            minimum_turnout: MIN_TURNOUT_V1,
            quorum_numerator: FrozenBallotPolicyV1::QUORUM_NUMERATOR,
            quorum_denominator: FrozenBallotPolicyV1::QUORUM_DENOMINATOR,
            decision_rule: ParliamentDecisionRuleV1::V1,
            maximum_seats: MAX_SEALED_SEATS_V1,
        };
        policy.validate()?;
        Ok(policy)
    }"""),
    "scan": (CERT, "fn validate_using<I: checked::Identities>(&self, identities: &I)", """
fn validate_using<I: checked::Identities>(&self, identities: &I) -> Result<(), I::Error> {
        use AnonymousGovernanceCertificateErrorV1 as Error;

        self.purpose.validate().map_err(Error::from)?;
        self.policy.validate().map_err(Error::from)?;
        self.validate_context(identities)?;

        let mut instances = BTreeSet::new();
        let mut elections = BTreeSet::new();
        let mut requests = BTreeSet::new();
        let mut voted_on = None;
        let mut previous = None;
        for binding in &self.body_bindings {
            if previous.is_some_and(|previous| previous $previous:tt binding.sealed.body) {
                return Err(Error::NonCanonicalBodyOrder.into());
            }
            previous = Some(binding.sealed.body);
            binding.validate_using(
                self.proposal_content_id,
                self.governance_attempt_id,
                self.risk_tier,
                &self.policy,
                identities,
            )?;
            if !instances.insert(binding.sealed.body_instance_id)
                || !elections.insert(binding.sealed.election_attempt_id)
                || !requests.insert(binding.sealed.sortition_request.id)
            {
                return Err(Error::DuplicateBinding.into());
            }

            if let Some(ballot) = binding.ballot() {
                let closure = &ballot.closure;
                let (network_id, proposal_digest) =
                    *voted_on.get_or_insert((closure.network_id, closure.proposal_digest));
                if network_id $network:tt closure.network_id {
                    return Err(Error::BallotContext {
                        field: "network_id",
                    }
                    .into());
                }
                if proposal_digest $digest:tt closure.proposal_digest {
                    return Err(Error::BallotContext {
                        field: "proposal_digest",
                    }
                    .into());
                }
            }
        }

        for required in &self.policy.required_bodies {
            if required.body $required:tt ParliamentBody::ConfirmationJury
                && self.body(required.body).is_none()
            {
                return Err(Error::MissingBody {
                    body: required.body,
                }
                .into());
            }
        }
        let policy = self
            .body(ParliamentBody::PolicyJury)
            .ok_or(Error::MissingBody {
                body: ParliamentBody::PolicyJury,
            })?;
        let policy_ballot = policy.ballot().ok_or(Error::ResultKind {
            body: ParliamentBody::PolicyJury,
        })?;
        match (
            policy_ballot.requires_confirmation(),
            self.body(ParliamentBody::ConfirmationJury),
        ) {
            (false, None) => {}


            (true, Some(confirmation))
                if confirmation
                    .sealed
                    .confirms(&policy.sealed, policy.result_height) => {}
            _ => return Err(Error::ConfirmationJuryMismatch.into()),
        }

        let certified_at = self.certified_at().ok_or(Error::InvalidLifecycle)?;
        if self
            .body_bindings
            .iter()
            .any(|binding| binding.result_height $height:tt certified_at.height)
            || self.enact_at_ms().is_none()
        {
            return Err(Error::InvalidLifecycle.into());
        }
        Ok(())
    }
    """),
    "body": (CERT, "pub fn body(&self, body: ParliamentBody)", """pub fn body(&self, body: ParliamentBody) -> Option<&AnonymousParliamentBodyBindingV1> {
        self.body_bindings
            .iter()
            .find(|binding| binding.sealed.body == body)
    }"""),
    "certifying": (CERT, "pub fn certifying_ballot(", """pub fn certifying_ballot(&self) -> Option<&AnonymousBallotCertificateBindingV1> {
        self.body(ParliamentBody::ConfirmationJury)
            .or_else(|| self.body(ParliamentBody::PolicyJury))
            .and_then(AnonymousParliamentBodyBindingV1::ballot)
    }"""),
    "at": (CERT, "pub fn certified_at(", """pub fn certified_at(&self) -> Option<GovernanceAnchorV1> {
        self.certifying_ballot()
            .map(|ballot| ballot.closure.closure_anchor)
    }"""),
    "enact": (CERT, "pub fn enact_at_ms(", """pub fn enact_at_ms(&self) -> Option<u64> {
        self.certified_at()?
            .timestamp_ms
            .checked_add(self.policy.lifecycle_policy.enactment_delay_ms)
    }"""),
    "validate": (CERT, "pub fn validate(&self) -> Result<(), AnonymousGovernanceCertificateErrorV1>", """pub fn validate(&self) -> Result<(), AnonymousGovernanceCertificateErrorV1> {
        self.validate_using(&checked::Installed)
    }"""),
    "needs": (BALLOT_CERT, "pub fn requires_confirmation(", """pub fn requires_confirmation(&self) -> bool {
        self.closure.body_role == ParliamentBody::PolicyJury && self.closure.narrow
    }"""),
    "scan_checked": (CHECKED, "pub fn validate_checked_v1(&self) -> Result<(), CheckedAnonymousGovernanceCertificateErrorV1>", """pub fn validate_checked_v1(&self) -> Result<(), CheckedAnonymousGovernanceCertificateErrorV1> { self.validate_using(&Checked) }"""),
    "confirms": (CERT, "pub fn confirms(", """
        pub fn confirms(&self, policy: &Self, policy_result_height: u64) -> bool {
            let request_height = self.sortition_request.request_height;
            let committed_in_time = if self.election_attempt_sequence $sequence:tt 0 {
                request_height $initial:tt policy_result_height
            } else {
                request_height $retry:tt policy_result_height
            };
            self.body $confirmation:tt ParliamentBody::ConfirmationJury
                && policy.body $policy:tt ParliamentBody::PolicyJury
                && committed_in_time
                && self.beacon_pulse_id $pulse:tt policy.beacon_pulse_id
        }
    """),
    "finding": (CERT, "fn validate_public_finding_using<I: checked::Identities>(", """
        fn validate_public_finding_using<I: checked::Identities>(
            &self, governance_attempt_id: GovernanceAttemptId, result: &AnonymousPublicFindingResultV1,
            identities: &I,
        ) -> Result<(), I::Error> {
            use AnonymousGovernanceCertificateErrorV1 as Error;
            let finding = &result.finding;
            let quorum = parliament_quorum_seats_v1(u32::from(self.seats));
            let endorsed = u32::try_from(finding.endorsing_assignments.len())
                .map_err(|_| Error::InvalidPublicFinding)?;
            if result.result_root $root:tt [0; 32]
                || finding.endorsement_root $endorse_root:tt [0; 32]
                || finding.quorum $quorum:tt quorum
                || finding.endorsements $endorsements:tt quorum
                || endorsed $length:tt finding.endorsements
                || finding.endorsing_assignments.iter().$quantifier:ident(|assignment| assignment.as_bytes() $zero:tt &[0; 32])
                || !finding.endorsing_assignments.windows(2).all(|pair| pair[0] $order:tt pair[1])
                || finding.endorsement_root $identity:tt identities.finding(
                    governance_attempt_id, self.body_instance_id, result.result_root, &finding.endorsing_assignments,
                )?
            { return Err(Error::InvalidPublicFinding.into()); }
            Ok(())
        }
    """),
    "installed": (CERT, "pub fn validate_public_finding(", """
        pub fn validate_public_finding(&self, governance_attempt_id: GovernanceAttemptId,
            result: &AnonymousPublicFindingResultV1,) -> Result<(), AnonymousGovernanceCertificateErrorV1> {
            self.validate_public_finding_using(governance_attempt_id, result, &checked::Installed)
        }
    """),
    "checked": (CHECKED, "pub fn validate_public_finding_checked_v1(", """
        pub fn validate_public_finding_checked_v1(&self, attempt: GovernanceAttemptId,
            result: &AnonymousPublicFindingResultV1,) -> Result<(), CheckedAnonymousGovernanceCertificateErrorV1> {
            self.validate_public_finding_using(attempt, result, &Checked)
        }
    """),
}


def items():
    ballot = BASE.rsplit("/", 1)[0] + ".rs"
    for file, module in ((ballot, "certificate"), (ballot, "policy"),
                         (ballot, "governance_certificate"), (CERT, "checked")):
        if item_prefix(file, f"mod {module};")[0]:
            raise ValueError(f"alternate module source for {module}")
    result = {}
    for name, (path, decl, _) in RULES.items():
        source = (ROOT / path).read_text()
        code = _source_code(source).replace("#[must_use]", " " * len("#[must_use]"))
        owner = "AnonymousGovernanceCertificateV1" if name in TOP else (
            "AnonymousBallotCertificateBindingV1" if name == "needs" else OWNER)
        if name in BODY_OWNERS:
            owner = BODY_OWNERS[name]
            # read_body finds an opening brace after the declaration. Leave the
            # impl's own brace outside its search key before isolating this owner.
            source = read_body(source, code, f"impl {owner}", None, path)
            code = _source_code(source).replace("#[must_use]", " " * len("#[must_use]"))
        result[name] = read_body(source, code, decl, owner, path)
    return result


def generate(source=None):
    source = items() if source is None else source
    raw = capture({n: (rule[2], source[n]) for n, rule in RULES.items()})
    # Every comparison's operator is supplied by rustc's captured token.
    operators = {"==": "=", "!=": "≠", "<": "<", "<=": "≤", ">": ">", ">=": "≥"}
    op = {name: operators[value] for name, value in raw.items() if name != "quantifier"}
    quantifier = {"any": "any", "all": "all"}[raw["quantifier"]]
    anchors = "\n".join(dict.fromkeys(
        f"-- Rust: {path}::" + (f"impl {BODY_OWNERS[name]} {{" if name in BODY_OWNERS else decl)
        for name, (path, decl, _) in RULES.items()))
    return f'''import ParliamentUpgrade.Parliament
import ParliamentUpgrade.ClosureRefinement

/-! Generated by scripts/formal/parliament_certificate_refinement.py. Byte identities
are represented by order-preserving natural-number keys, with zero for the inert key.
The identity provider result is the observable success or failure of the Rust call. -/

{anchors}

namespace ParliamentUpgrade.CertificateRust
open Parliament
open BallotRust (quorumIR)

def confirms (policyBody confirmBody : Body) (p c : Jury) : Bool :=
  let onTime := if c.sequence {op["sequence"]} 0 then c.requestHeight {op["initial"]} p.resultHeight
    else c.requestHeight {op["retry"]} p.resultHeight
  decide (confirmBody {op["confirmation"]} .confirmation ∧ policyBody {op["policy"]} .policy ∧
    onTime ∧ c.pulse {op["pulse"]} p.pulse)

/-- Rust slice windows(2), consumed from left to right. -/
def windowsAll (test : Nat → Nat → Bool) : List Nat → Bool
  | x :: y :: rest => test x y && windowsAll test (y :: rest)
  | _ => true

def publicFinding (attempt instanceId resultRoot endorsementRoot : Nat)
    (compute : Nat → Nat → Nat → List Nat → Option Nat) (f : Finding) : Bool :=
  if f.assignments.length ≥ 2^32 then false else
  match quorumIR f.seats with
  | none => false
  | some q =>
    if resultRoot {op["root"]} 0 ∨ endorsementRoot {op["endorse_root"]} 0 ∨ f.claimedQuorum {op["quorum"]} q ∨
       f.endorsements {op["endorsements"]} q ∨ f.assignments.length {op["length"]} f.endorsements ∨
       f.assignments.{quantifier} (fun a => decide (a {op["zero"]} 0)) ∨
       !(windowsAll (fun a b => decide (a {op["order"]} b)) f.assignments) then false
    else match compute attempt instanceId resultRoot f.assignments with
         | none => false
         | some actual => if endorsementRoot {op["identity"]} actual then false else true

/-- Projection of well-typed body bindings. Successful per-body validation fixes the role,
the result kind and equality of result height with the ballot closure anchor. Public tags
are the eight Rust public roles in canonical order. -/
inductive BodyResult
  | finding (f : Finding)
  | policy (p : Jury) (narrow : Bool)
  | confirmation (c : Jury) (narrow : Bool)

structure Binding where
  result : BodyResult
  instanceId : Nat
  election : Nat
  request : Nat
  network : Nat
  digest : Nat

/-- Shared immutable seal and binding metadata, with a width-preserving role and seat count. -/
structure SealInput where
  /-- Remaining sealed fields observed by the identity provider and request validator. -/
  payload : Nat
  role : Fin 10
  seats : UInt16
  instanceId : Nat
  election : Nat
  request : Nat
  pulseHeight : Nat
  pulseId : Nat
  requestHeight : Nat
  sequence : Nat
  height : Nat

def SealInput.seal (s : SealInput) : BindingRust.Seal :=
  ⟨s.election, s.instanceId, s.role.val, s.seats.toNat, s.pulseHeight⟩

def SealInput.finding (s : SealInput) (f : Finding) : Finding :=
  {{ f with role := s.role.val, seats := s.seats.toNat, resultHeight := s.height }}

def SealInput.jury (s : SealInput) (r : BindingRust.BallotRecord) (position : Nat) : Jury :=
  ⟨r.tally, s.pulseId, s.requestHeight, s.sequence, s.height, r.closeTime, position⟩

/-- Two views of one closure share the same role, seats and opening height. -/
structure BallotInput where
  record : BindingRust.BallotRecord
  claims : BallotBinding.Claims
  election : Nat
  instanceId : Nat
  listDigest : Nat
  position : Nat
  root : Nat

def BallotInput.closure (b : BallotInput) : BindingRust.Closure :=
  ⟨b.claims, b.election, b.instanceId, b.record.body.val, b.record.seats.toNat,
    b.record.openingHeight, b.listDigest, b.record.profile⟩

inductive Payload
  | finding (fields : Finding) (resultRoot endorsementRoot : Nat)
  | ballot (b : BallotInput)

/-- Native calls. The remaining seal checks include required-policy lookup, request and
identifier validation. Constructing the ballot policy explicitly fixes its role and risk. -/
structure BodyCalls where
  validSeal : Nat → SealInput → Bool
  finding : Nat → Nat → Nat → List Nat → Option Nat
  policy : Fin 4 → Fin 10 → Option BindingRust.BallotPolicy
  root : BindingRust.BallotRecord → Option Nat

def validateBody (h : BodyCalls) (content attempt : Nat) (risk : Fin 4) (s : SealInput)
    (payload : Payload) : Option Binding := do
  guard (h.validSeal attempt s && decide (¬ s.seats.toNat {op["empty"]} 0))
  guard (¬ s.height {op["after_pulse"]} s.pulseHeight)
  match BallotRust.modelBody s.role, payload with
  | .publicBody, .finding fields resultRoot endorsementRoot =>
    let f := s.finding fields
    guard (publicFinding attempt s.instanceId resultRoot endorsementRoot h.finding f)
    return ⟨.finding f, s.instanceId, s.election, s.request, 0, 0⟩
  | .publicBody, .ballot _ | _, .finding .. => none
  | body, .ballot b =>
    let selected ← h.policy risk s.role
    let policy := {{ selected with body := s.role, risk := risk }}
    BindingRust.validateApproval b.record policy b.root h.root
    BindingRust.matchesSeal s.seal content attempt b.closure
    guard (¬ b.record.closeHeight {op["anchor_height"]} s.height)
    let jury := s.jury b.record b.position
    let result := if body = .policy then BodyResult.policy jury b.record.narrow
                  else BodyResult.confirmation jury b.record.narrow
    return ⟨result, s.instanceId, s.election, s.request, b.claims.network, b.claims.digest⟩

def Binding.role (r : Binding) : Nat :=
  match r.result with
  | .finding f => f.role
  | .policy .. => 8
  | .confirmation .. => 9

def Binding.resultHeight (r : Binding) : Nat :=
  match r.result with
  | .finding f => f.resultHeight
  | .policy j _ | .confirmation j _ => j.resultHeight

def Binding.vote (r : Binding) : Option (Nat × Nat) :=
  match r.result with
  | .finding _ => none
  | _ => some (r.network, r.digest)

def lookup (rows : List Binding) (role : Nat) := rows.find? (fun r => r.role == role)

def consistentVotes (rows : List Binding) : Bool :=
  match rows.filterMap Binding.vote with
  | [] => true
  | (network, digest) :: rest =>
    rest.all fun vote => decide (¬ (network {op["network"]} vote.1 ∨ digest {op["digest"]} vote.2))

/-- Success projection of the native scan. Checking each insert into an initially empty
set succeeds iff the corresponding identifier list has no duplicates. -/
def scan (preamble : Bool) (checkBody : Binding → Bool) (required : List Nat)
    (rows : List Binding) : Bool :=
  preamble && windowsAll (fun a b => decide (¬ a {op["previous"]} b)) (rows.map Binding.role) &&
  rows.all checkBody && decide ((rows.map Binding.instanceId).Nodup) &&
  decide ((rows.map Binding.election).Nodup) && decide ((rows.map Binding.request).Nodup) &&
  consistentVotes rows && required.all (fun role => !(decide (role {op["required"]} 9) && (lookup rows role).isNone))

/-- Exact success guard after the policy and optional confirmation lookups and typed ballot
projections. The native timestamp addition uses checked u64 arithmetic. -/
def finish (rows : List Binding) (policy : Jury) (narrow : Bool) (c : Option Jury) (delay : Nat) : Bool :=
  let certifying := c.getD policy
  (match narrow, c with
   | false, none => true
   | true, some jury => confirms .policy .confirmation policy jury
   | _, _ => false) &&
  !(rows.any (fun r => decide (r.resultHeight {op["height"]} certifying.resultHeight))) &&
  decide (certifying.resultTime + delay < 2^64)

def policyResult (rows : List Binding) : Option (Jury × Bool) := do
  let r ← lookup rows 8
  let .policy p n := r.result | none
  return (p, n)

def confirmationResult (rows : List Binding) : Option (Option Jury) :=
  match lookup rows 9 with
  | none => some none
  | some r => match r.result with
              | .confirmation c _ => some (some c)
              | _ => none

def validate (preamble : Bool) (checkBody : Binding → Bool) (required : List Nat)
    (rows : List Binding) (delay : Nat) : Option (Jury × Bool × Option Jury) := do
  guard (scan preamble checkBody required rows)
  let (p, n) ← policyResult rows
  let c ← confirmationResult rows
  guard (finish rows p n c delay)
  return (p, n, c)

end ParliamentUpgrade.CertificateRust
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    args = parser.parse_args()
    expected = generate()
    if args.write:
        OUTPUT.write_text(expected)
    elif not OUTPUT.exists() or OUTPUT.read_text() != expected:
        parser.exit(1, "Stale certificate guards. Run --write and recheck CertificateRefinement.\n")
    print("Verified the Rust body dispatch, public findings, Confirmation and certificate scan.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
