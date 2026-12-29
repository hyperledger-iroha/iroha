#!/usr/bin/env python3
"""Extract the native certificate header checks and all leaves of its frozen policy validator."""
import argparse
from pathlib import Path
import re

from isi_catalog import rust_item
from parliament_activation_rust import capture
from parliament_ballot_ir import item_prefix
from sumeragi_rust_source import _declaration, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
BASE = "crates/iroha_data_model/src/governance/anonymous_ballot/"
PARAM = "crates/iroha_data_model/src/parameter/"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/CertificateHeaderSource.lean"
# A historical receipt recognizes one pair. Both the certificate and G3
# projections require these exact unconditional Rust declarations on regeneration.
COMMITTED_2536_AUTHORIZATION = 0x1905168a84688aab19aabdc64edc9bb965674cfbf9e5c3e3cec20e30636b8840
COMMITTED_2536_PLAN = 0x4b517b5da45f210ceaef63cba0b16e0f97bdc9740957714bf65c9f253392d25b
COMMITTED_2536_DECLARATIONS = tuple(
    f"pub(crate) const TAIRA_2536_COMMITTED_{name}: [u8; 32] = ["
    + "".join(f"0x{byte:02x}," for byte in value.to_bytes(32, "big")) + "];"
    for name, value in (("AUTHORIZATION", COMMITTED_2536_AUTHORIZATION), ("PLAN", COMMITTED_2536_PLAN))
)
RULES = {
    "deriveballot": (BASE + "policy.rs", "FrozenParliamentAttemptPolicyV1", "pub fn ballot_policy(", """pub fn ballot_policy(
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
    "ballotvalid": (BASE + "policy.rs", "FrozenBallotPolicyV1", "pub fn validate(", """pub fn validate(&self) -> Result<(), FrozenBallotPolicyErrorV1> {
        if !is_binding_body(self.body_role) {
            return Err(FrozenBallotPolicyErrorV1::NotBindingBody {
                body: self.body_role,
            });
        }
        for (field, actual, expected) in [
            (
                "minimum_sealed_seats",
                self.minimum_sealed_seats,
                MIN_SEALED_SEATS_V1,
            ),
            ("minimum_turnout", self.minimum_turnout, MIN_TURNOUT_V1),
            (
                "quorum_numerator",
                self.quorum_numerator,
                Self::QUORUM_NUMERATOR,
            ),
            (
                "quorum_denominator",
                self.quorum_denominator,
                Self::QUORUM_DENOMINATOR,
            ),
            ("maximum_seats", self.maximum_seats, MAX_SEALED_SEATS_V1),
        ] {
            if actual != expected {
                return Err(FrozenBallotPolicyErrorV1::Constant { field });
            }
        }
        if self.decision_rule != ParliamentDecisionRuleV1::V1 {
            return Err(FrozenBallotPolicyErrorV1::Constant {
                field: "decision_rule",
            });
        }
        validate_attempt_parts(
            self.governance_policy_version,
            &self.required_bodies,
            &self.sortition_policy,
            &self.lifecycle_policy,
            Some(&self.binding),
        )
    }"""),
    "target": (BASE + "policy.rs", "FrozenBallotPolicyV1", "pub fn required_body(", """pub fn required_body(&self, body: ParliamentBody) -> Option<&RequiredBodyPolicyV1> {
        self.required_bodies
            .iter()
            .find(|required| required.body == body)
    }"""),
    "ctx": (BASE + "governance_certificate.rs", 'AnonymousGovernanceCertificateV1', "fn validate_context<I: checked::Identities>(", """fn validate_context<I: checked::Identities>(&self, identities: &I) -> Result<(), I::Error> {
        use AnonymousGovernanceCertificateErrorV1 as Error;

        if self.proposal_content_id.as_bytes() == &[0; 32]
            || self.governance_attempt_id.as_bytes() == &[0; 32]
            || self.effect_preimage_hash $effect:tt [0; 32]
        {
            return Err(Error::ZeroBinding.into());
        }
        if self.governance_attempt_id
            $canonical:tt identities.attempt(self.proposal_content_id, self.governance_attempt_sequence)?
        {
            return Err(Error::NonCanonicalIdentifier.into());
        }
        if self.governance_attempt_sequence
            $retries:tt self.policy.sortition_policy.max_governance_attempt_retries
        {
            return Err(Error::RetryLimitExceeded.into());
        }
        if self.body_bindings.is_empty() {
            return Err(Error::EmptyBodyBindings.into());
        }
        let head_is_valid = match self.expected_head {
            GovernanceExpectedHeadV1::Absent(head) => head.subject_id != [0; 32],
            GovernanceExpectedHeadV1::Present(head) => {
                head.subject_id != [0; 32] && head.version $version:tt 0 && head.head_root != [0; 32]
            }
        };
        if !head_is_valid {
            return Err(Error::InvalidExpectedHead.into());
        }
        Ok(())
    }"""),
    "purp": (BASE + "purpose.rs", 'ParliamentBallotPurposeV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), ParliamentBallotPurposeErrorV1> {
        self.validate_with(PARLIAMENT_BALLOT_QUALIFICATION_V1)
    }"""),
    "purpose": (BASE + "purpose.rs", 'ParliamentBallotPurposeV1', "fn validate_with(", """fn validate_with(
        &self,
        qualification: Option<Digest512>,
    ) -> Result<(), ParliamentBallotPurposeErrorV1> {
        match self {
            Self::CandidateTesting(policy) => policy
                .validate()
                .map_err(|_| ParliamentBallotPurposeErrorV1::UnsupportedCandidate),
            Self::Qualified(digest) if qualification == Some(*digest) => Ok(()),
            Self::Qualified(_) => Err(ParliamentBallotPurposeErrorV1::Unqualified),
            Self::NetworkBootstrap(bootstrap) if bootstrap.is_recognized() => Ok(()),
            Self::NetworkBootstrap(_) => {
                Err(ParliamentBallotPurposeErrorV1::UnauthorizedNetworkBootstrap)
            }
        }
    }"""),
    "candidate": (BASE + "candidate_testing.rs", 'ParliamentCandidateTestingPolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), ParliamentCandidateTestingErrorV1> {
        if self.version != 1 {
            return Err(ParliamentCandidateTestingErrorV1::Version {
                actual: self.version,
            });
        }
        if !self.profile.is_v1() {
            return Err(ParliamentCandidateTestingErrorV1::Profile);
        }
        Ok(())
    }"""),
    "bootstrap": (BASE + "purpose.rs", 'ParliamentNetworkBootstrapV1', "pub fn is_recognized(", """pub fn is_recognized(&self) -> bool {
        ((self.authorization_digest == TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1 || self.authorization_digest == TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1)
            && self.plan $plan:tt [0; 32])
            || (self.authorization_digest == TAIRA_2536_COMMITTED_AUTHORIZATION
                && self.plan == TAIRA_2536_COMMITTED_PLAN)
    }"""),
    "profile": (BASE + "bytes.rs", 'ProofProfileIdV1', "pub fn is_v1(", """pub fn is_v1(&self) -> bool {
        *self == Self::V1
    }"""),
    "policy": (BASE + "policy.rs", 'FrozenParliamentAttemptPolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), FrozenBallotPolicyErrorV1> {
        validate_attempt_parts(
            self.governance_policy_version,
            &self.required_bodies,
            &self.sortition_policy,
            &self.lifecycle_policy,
            self.binding.as_ref(),
        )
    }"""),
    "parts": (BASE + "policy.rs", None, "fn validate_attempt_parts(", """fn validate_attempt_parts(
    governance_policy_version: u64,
    required_bodies: &[RequiredBodyPolicyV1],
    sortition_policy: &FrozenSortitionPolicyV1,
    lifecycle_policy: &FrozenLifecyclePolicyV1,
    binding: Option<&FrozenBindingAttemptPolicyV1>,
) -> Result<(), FrozenBallotPolicyErrorV1> {
    if governance_policy_version != PARLIAMENT_GOVERNANCE_POLICY_VERSION_V1 {
        return Err(FrozenBallotPolicyErrorV1::PolicyVersion {
            actual: governance_policy_version,
        });
    }
    if required_bodies.is_empty() {
        return Err(FrozenBallotPolicyErrorV1::NoRequiredBodies);
    }
    if let Some(index) = required_bodies
        .windows(2)
        .position(|pair| pair[0].body $order:tt pair[1].body)
    {
        return Err(FrozenBallotPolicyErrorV1::RequiredBodyOrder { index: index + 1 });
    }
    for required in required_bodies {
        if required.decision_mode != BodyDecisionModeV1::of(required.body) {
            return Err(FrozenBallotPolicyErrorV1::DecisionMode {
                body: required.body,
            });
        }
        check_body_size(required.body, required.target_seats, required.alternate_cap)?;
    }
    let names = |body| required_bodies.iter().any(|required| required.body == body);
    let binding_pipeline = required_bodies
        .iter()
        .any(|required| is_binding_body(required.body));
    if binding_pipeline {
        for body in [ParliamentBody::PolicyJury, ParliamentBody::ConfirmationJury] {
            if !names(body) {
                return Err(FrozenBallotPolicyErrorV1::MissingBody { body });
            }
        }
        binding
            .ok_or(FrozenBallotPolicyErrorV1::MissingBindingPolicy)?
            .validate()?;
    } else if binding.is_some() {
        return Err(FrozenBallotPolicyErrorV1::UnexpectedBindingPolicy);
    }
    sortition_policy.validate()?;
    lifecycle_policy.validate()
}"""),
    "body_size": (BASE + "policy.rs", None, "pub fn check_body_size(", """pub fn check_body_size(
    body: ParliamentBody,
    target_seats: u16,
    alternate_cap: u16,
) -> Result<(), FrozenBallotPolicyErrorV1> {
    let minimum = if is_binding_body(body) {
        MIN_SEALED_SEATS_V1
    } else {
        MIN_PUBLIC_BODY_TARGET_SEATS_V1
    };
    if target_seats < minimum || u32::from(target_seats) > MAX_PARLIAMENT_BODY_TARGET_SEATS_V1 {
        return Err(FrozenBallotPolicyErrorV1::TargetSeats { body });
    }
    if alternate_cap > MAX_PARLIAMENT_BODY_ALTERNATES_V1 {
        return Err(FrozenBallotPolicyErrorV1::AlternateCap { body });
    }
    Ok(())
}"""),
    "sort": (BASE + "policy.rs", 'FrozenSortitionPolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), FrozenBallotPolicyErrorV1> {
        check_sortition_fields(
            self.pulse_delay_blocks,
            self.max_cross_body_assignment_cap,
            self.max_sortition_retries,
            self.max_randomness_redraws,
            &self.minimum_citizenship_bond,
        )?;
        let field = if !(Self::MIN_PULSE_CADENCE_BLOCKS..=Self::MAX_PULSE_CADENCE_BLOCKS)
            .contains(&self.pulse_cadence_blocks)
        {
            "pulse_cadence_blocks"
        } else if self.max_governance_attempt_retries
            != MAX_PARLIAMENT_GOVERNANCE_ATTEMPT_RETRIES_V1
        {
            "max_governance_attempt_retries"
        } else {
            return Ok(());
        };
        Err(FrozenBallotPolicyErrorV1::Sortition { field })
    }"""),
    "sortfields": (PARAM + "parliament_lifecycle.rs", None, "pub(crate) fn check_sortition_fields(", """pub(crate) fn check_sortition_fields(
    pulse_delay_blocks: u64,
    max_cross_body_assignment_cap: u32,
    max_sortition_retries: u32,
    max_randomness_redraws: u32,
    minimum_citizenship_bond: &Quantity,
) -> Result<(), FrozenBallotPolicyErrorV1> {
    let field = if !(ParliamentSortitionParametersV1::MIN_PULSE_DELAY_BLOCKS
        ..=ParliamentSortitionParametersV1::MAX_PULSE_DELAY_BLOCKS)
        .contains(&pulse_delay_blocks)
    {
        "pulse_delay_blocks"
    } else if !(1..=MAX_PARLIAMENT_CROSS_BODY_ASSIGNMENT_CAP_V1)
        .contains(&max_cross_body_assignment_cap)
    {
        "max_cross_body_assignment_cap"
    } else if max_sortition_retries > MAX_PARLIAMENT_SORTITION_RETRIES_V1 {
        "max_sortition_retries"
    } else if max_randomness_redraws > MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1 {
        "max_randomness_redraws"
    } else if !is_integral_bond(minimum_citizenship_bond) {
        "minimum_citizenship_bond"
    } else {
        return Ok(());
    };
    Err(FrozenBallotPolicyErrorV1::Sortition { field })
}"""),
    "bond": (PARAM + "parliament_lifecycle.rs", None, "fn is_integral_bond(", """fn is_integral_bond(bond: &Quantity) -> bool {
    bond.scale() == 0 && !bond.is_zero() && *bond <= Quantity::from(u128::MAX)
}"""),
    "lifecycle": (BASE + "policy.rs", 'FrozenLifecyclePolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), FrozenBallotPolicyErrorV1> {
        for (field, value) in self.windows() {
            if !(Self::MIN_WINDOW_MS..=Self::MAX_DURATION_MS).contains(&value) {
                return Err(FrozenBallotPolicyErrorV1::Lifecycle { field });
            }
        }
        if self.enactment_delay_ms $delay:tt Self::MAX_DURATION_MS {
            return Err(FrozenBallotPolicyErrorV1::Lifecycle {
                field: "enactment_delay_ms",
            });
        }
        Ok(())
    }"""),
    "windows": (BASE + "policy.rs", 'FrozenLifecyclePolicyV1', "pub const fn windows(", """pub const fn windows(&self) -> [(&'static str, u64); 8] {
        [
            ("qualification_window_ms", self.qualification_window_ms),
            ("invitation_window_ms", self.invitation_window_ms),
            ("orientation_window_ms", self.orientation_window_ms),
            ("evidence_window_ms", self.evidence_window_ms),
            ("questions_window_ms", self.questions_window_ms),
            ("responses_window_ms", self.responses_window_ms),
            ("deliberation_window_ms", self.deliberation_window_ms),
            ("public_finding_window_ms", self.public_finding_window_ms),
        ]
    }"""),
    "binding": (BASE + "policy.rs", 'FrozenBindingAttemptPolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), FrozenBallotPolicyErrorV1> {
        if !self.profile_id.is_v1() {
            return Err(FrozenBallotPolicyErrorV1::UnknownProfile);
        }
        ParliamentBallotParametersV1::check_casting_ranges(
            self.vote_notice_ms,
            self.casting_window_ms,
            self.stamp_difficulty_bits,
        )?;
        self.capacity_commitment.validate(self.casting_window_ms)?;
        Ok(())
    }"""),
    "capacity": (BASE + "policy.rs", 'BallotCapacityCommitmentV1', "pub fn validate(", """pub fn validate(
        &self,
        casting_window_ms: u64,
    ) -> Result<BallotCastingCapacityV1, ParliamentBallotParameterErrorV1> {
        ParliamentBallotParametersV1::check_budget_ranges(
            self.max_nonterminal_attempts,
            self.max_verification_reservations_per_block,
            self.max_verifier_input_bytes_per_block,
        )?;
        let slots = reserved_ballot_slots_v1(
            self.max_verification_reservations_per_block,
            self.max_verifier_input_bytes_per_block,
        );
        if self.reserved_ballot_slots_per_block != slots
            || self.reserved_ballot_wire_bytes_per_block != reserved_ballot_wire_bytes_v1(slots)
        {
            return Err(ParliamentBallotParameterErrorV1::ReservationMismatch);
        }
        parliament_ballot_capacity_v1(casting_window_ms, self)
    }"""),
    "casting": (PARAM + "parliament_ballot.rs", 'ParliamentBallotParametersV1', "pub fn check_casting_ranges(", """pub fn check_casting_ranges(
        vote_notice_ms: u64,
        casting_window_ms: u64,
        stamp_difficulty_bits: u8,
    ) -> Result<(), ParliamentBallotParameterErrorV1> {
        check_range(
            "vote_notice_ms",
            vote_notice_ms,
            0,
            Self::MAX_VOTE_NOTICE_MS,
        )?;
        check_range(
            "casting_window_ms",
            casting_window_ms,
            Self::MIN_CASTING_WINDOW_MS,
            Self::MAX_CASTING_WINDOW_MS,
        )?;
        check_range(
            "stamp_difficulty_bits",
            u64::from(stamp_difficulty_bits),
            u64::from(Self::MIN_STAMP_DIFFICULTY_BITS),
            u64::from(Self::MAX_STAMP_DIFFICULTY_BITS),
        )
    }"""),
    "budget": (PARAM + "parliament_ballot.rs", 'ParliamentBallotParametersV1', "pub fn check_budget_ranges(", """pub fn check_budget_ranges(
        max_nonterminal_attempts: u16,
        max_verification_reservations_per_block: u32,
        max_verifier_input_bytes_per_block: u64,
    ) -> Result<(), ParliamentBallotParameterErrorV1> {
        check_range(
            "max_nonterminal_attempts",
            u64::from(max_nonterminal_attempts),
            u64::from(Self::MIN_NONTERMINAL_ATTEMPTS),
            u64::from(Self::MAX_NONTERMINAL_ATTEMPTS),
        )?;
        check_range(
            "max_verification_reservations_per_block",
            u64::from(max_verification_reservations_per_block),
            u64::from(Self::MIN_VERIFICATION_RESERVATIONS),
            u64::from(Self::MAX_VERIFICATION_RESERVATIONS),
        )?;
        check_range(
            "max_verifier_input_bytes_per_block",
            max_verifier_input_bytes_per_block,
            Self::MIN_VERIFIER_INPUT_BYTES,
            Self::MAX_VERIFIER_INPUT_BYTES,
        )
    }"""),
    "ranges": (PARAM + "parliament_ballot.rs", None, "fn check_range(", """fn check_range(
    field: &'static str,
    value: u64,
    min: u64,
    max: u64,
) -> Result<(), ParliamentBallotParameterErrorV1> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(ParliamentBallotParameterErrorV1::OutOfRange {
            field,
            value,
            min,
            max,
        })
    }
}"""),
    "slots": (PARAM + "parliament_ballot.rs", None, "pub fn reserved_ballot_slots_v1(", """pub fn reserved_ballot_slots_v1(
    max_verification_reservations_per_block: u32,
    max_verifier_input_bytes_per_block: u64,
) -> u32 {
    u32::try_from(max_verifier_input_bytes_per_block / BALLOT_VERIFIER_INPUT_MAX_BYTES_PER_CALL_V1)
        .map_or(max_verification_reservations_per_block, |calls| {
            calls.min(max_verification_reservations_per_block)
        })
}"""),
    "wire": (PARAM + "parliament_ballot.rs", None, "pub fn reserved_ballot_wire_bytes_v1(", """pub fn reserved_ballot_wire_bytes_v1(slots: u32) -> u64 {
    u64::from(slots) * ENTRYPOINT_WIRE_BYTES
}"""),
    "enough": (PARAM + "parliament_ballot.rs", None, "pub fn parliament_ballot_capacity_v1(", """pub fn parliament_ballot_capacity_v1(
    casting_window_ms: u64,
    commitment: &BallotCapacityCommitmentV1,
) -> Result<BallotCastingCapacityV1, ParliamentBallotParameterErrorV1> {
    let block_cadence_ms = commitment.block_cadence_ms;
    if block_cadence_ms == 0 {
        return Err(ParliamentBallotParameterErrorV1::ZeroCadence);
    }
    let opportunities = (casting_window_ms / block_cadence_ms)
        .checked_sub(1)
        .ok_or(ParliamentBallotParameterErrorV1::WindowShorterThanCadence {
            casting_window_ms,
            block_cadence_ms,
        })?;
    let ballots_per_block = u64::from(commitment.max_verification_reservations_per_block)
        .min(
            commitment.max_verifier_input_bytes_per_block
                / BALLOT_VERIFIER_INPUT_MAX_BYTES_PER_CALL_V1,
        )
        .min(u64::from(commitment.reserved_ballot_slots_per_block))
        .min(commitment.reserved_ballot_wire_bytes_per_block / ENTRYPOINT_WIRE_BYTES);
    let capacity = u128::from(opportunities) * u128::from(ballots_per_block);
    let required = BALLOTS_PER_ATTEMPT * u128::from(commitment.max_nonterminal_attempts);
    if ballots_per_block == 0 || capacity $insufficient:tt required {
        return Err(ParliamentBallotParameterErrorV1::InsufficientCapacity { capacity, required });
    }
    Ok(BallotCastingCapacityV1 {
        ballots_per_block,
        opportunities,
        capacity,
        required,
    })
}"""),
    "installed": (BASE + "governance_certificate/checked.rs", 'Identities for Installed', "fn attempt(", """fn attempt(
        &self,
        content: ProposalContentId,
        sequence: u32,
    ) -> Result<GovernanceAttemptId, Self::Error> {
        Ok(anonymous_governance_attempt_id_v1(content, sequence))
    }"""),
    "checked": (BASE + "governance_certificate/checked.rs", 'Identities for Checked', "fn attempt(", """fn attempt(
        &self,
        content: ProposalContentId,
        sequence: u32,
    ) -> Result<GovernanceAttemptId, Self::Error> {
        Ok(checked_anonymous_governance_attempt_id_v1(
            content, sequence,
        )?)
    }"""),
}

TYPES = "crates/iroha_data_model/src/governance/types.rs"
BALLOT = BASE.rstrip("/") + ".rs"
CONSTANTS = {
    TYPES: ["PARLIAMENT_GOVERNANCE_POLICY_VERSION_V1", "MAX_PARLIAMENT_BODY_TARGET_SEATS_V1",
            "MAX_PARLIAMENT_SORTITION_RETRIES_V1", "MAX_PARLIAMENT_GOVERNANCE_ATTEMPT_RETRIES_V1"],
    BALLOT: ["MIN_SEALED_SEATS_V1", "BALLOT_VERIFIER_INPUT_MAX_BYTES_PER_CALL_V1",
             "ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1"],
    PARAM + "parliament_lifecycle.rs": ["MIN_PUBLIC_BODY_TARGET_SEATS_V1", "MAX_PARLIAMENT_BODY_ALTERNATES_V1",
               "MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1", "MAX_PARLIAMENT_CROSS_BODY_ASSIGNMENT_CAP_V1",
               "MIN_PULSE_DELAY_BLOCKS", "MAX_PULSE_DELAY_BLOCKS"],
    BASE + "policy.rs": ["MIN_PULSE_CADENCE_BLOCKS", "MAX_PULSE_CADENCE_BLOCKS", "MIN_WINDOW_MS", "MAX_DURATION_MS"],
    PARAM + "parliament_ballot.rs": ["ENTRYPOINT_WIRE_BYTES", "BALLOTS_PER_ATTEMPT", "MAX_VOTE_NOTICE_MS",
         "MIN_CASTING_WINDOW_MS", "MAX_CASTING_WINDOW_MS", "MIN_NONTERMINAL_ATTEMPTS", "MAX_NONTERMINAL_ATTEMPTS",
         "MIN_VERIFICATION_RESERVATIONS", "MAX_VERIFICATION_RESERVATIONS", "MIN_VERIFIER_INPUT_BYTES",
         "MAX_VERIFIER_INPUT_BYTES", "MIN_STAMP_DIFFICULTY_BITS", "MAX_STAMP_DIFFICULTY_BITS"],
}


def items():
    for file, module in [(BALLOT, f"mod {m};") for m in ("purpose", "policy", "governance_certificate", "candidate_testing", "bytes")] + [
            (PARAM + "mod.rs", f"pub mod {m};") for m in ("parliament_ballot", "parliament_lifecycle")]:
        if item_prefix(file, module)[0]:
            raise ValueError(f"conditional module declaration {module}")
    out = {}
    for name, (path, owner, head, _) in RULES.items():
        source = (ROOT / path).read_text()
        if owner:
            # A complete immutable parent impl separates its methods from homonyms.
            source = read_body(source, _source_code(source), f"impl {owner}", None, path)
        code = _source_code(source).replace("#[must_use]", " " * len("#[must_use]"))
        out[name] = read_body(source, code, head, None if owner is None else "impl " + owner, path)
    return out


def constants():
    values = {}
    for path, names in CONSTANTS.items():
        for name in names:
            statement = rust_item(f"{path}::const {name}:")[2]
            match = re.fullmatch(r"\s*(?:pub )?const \w+: (?:u16|u32|u64|u128|u8|usize) = ([^;]+);\s*", statement)
            if not match:
                raise ValueError(f"unsupported constant declaration {name}")
            rhs = match[1]
            if re.fullmatch(r"[\d_]+", rhs):
                values[name] = int(rhs.replace("_", ""))
            elif operand := re.fullmatch(r"(?:(\d+) \* )?(\w+)(?: as u64)?", rhs):
                values[name] = int(operand[1] or 1) * values[operand[2]]
            else:
                raise ValueError(f"unsupported constant expression {name} = {rhs}")
    return values


def byte_constant(path, head, size, wrapper=False):
    source = (ROOT / path).read_text()
    if wrapper:
        source = read_body(source, _source_code(source), "impl ProofProfileIdV1", None, path)
    if source.count(head) != 1:
        raise ValueError(f"ambiguous identifier {head}")
    body = source.split(head, 1)[1].split("]);" if wrapper else "];", 1)[0]
    tokens = _source_code(body)
    if not re.fullmatch(r"(?:\s*0x[\da-f]{2}\s*,){"+str(size)+r"}\s*", tokens):
        raise ValueError(f"invalid byte constant {head}")
    return int.from_bytes(bytes(int(x, 16) for x in re.findall(r"0x[\da-f]{2}", tokens)), "big")


def generate(source=None):
    source = items() if source is None else source
    ops = capture({name: (rule[3], source[name]) for name, rule in RULES.items()})
    sym = {k: {"<": "<", ">": ">", "<=": "≤", ">=": "≥", "!=": "≠", "==": "="}[v] for k,v in ops.items()}
    const = constants()
    authorization = byte_constant(BASE+"purpose.rs", "pub const TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1: [u8; 32] = [", 32)
    decision_2536 = byte_constant(BASE+"purpose.rs", "pub const TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1: [u8; 32] = [", 32)
    purpose = _source_code((ROOT / BASE / "purpose.rs").read_text())
    for declaration in COMMITTED_2536_DECLARATIONS:
        _declaration(purpose, declaration, None, BASE + "purpose.rs")
    if len({decision_2536, authorization, COMMITTED_2536_AUTHORIZATION}) != 3:
        raise ValueError("Parliament bootstrap decisions must be distinct")
    profile = byte_constant(BASE+"bytes.rs", "pub const V1: Self = Self([", 64, True)
    if rust_item(BASE+"qualification.rs::pub const PARLIAMENT_BALLOT_QUALIFICATION_V1:")[2].strip() != (
            "pub const PARLIAMENT_BALLOT_QUALIFICATION_V1: Option<Digest512> = None;"):
        raise ValueError("review the newly recorded release qualification")
    anchors = "\n".join(dict.fromkeys(f"-- Rust: {p}::" + (f"impl {owner} {{" if owner else head)
                                      for p, owner, head, _ in RULES.values()))
    ops = sym
    return f'''import ParliamentUpgrade.CertificateRefinement

/-! Generated from the Rust certificate header and the frozen attempt policy.
Digest identifiers have their unsigned big-endian representation, with zero for
the all-zero byte array. Duration, capacity and bond quantities use exact naturals. -/

{anchors}

namespace ParliamentUpgrade.CertificateHeaderRust

inductive Purpose
  | candidate (version profile : Nat)
  | qualified (digest : Nat)
  | bootstrap (authorization plan : Nat)

def profileV1 : Nat := {profile}
def bootstrapAuthority : Nat := {authorization}
def bootstrap2536Authority : Nat := {decision_2536}
def committed2536Authority : Nat := {COMMITTED_2536_AUTHORIZATION}
def committed2536Plan : Nat := {COMMITTED_2536_PLAN}

def purposeValid : Purpose → Bool
  | .candidate version profile => decide (version = 1 ∧ profile = profileV1)
  | .qualified _ => false
  | .bootstrap auth plan => decide (
      ((auth = bootstrapAuthority ∨ auth = bootstrap2536Authority) ∧ plan {ops["plan"]} 0) ∨
      (auth = committed2536Authority ∧ plan = committed2536Plan))

/-- The historical authorization accepts only the plan in the committed receipt. -/
theorem committed2536_exact (plan : Nat) :
    purposeValid (.bootstrap committed2536Authority plan) = true ↔ plan = committed2536Plan := by
  have a : committed2536Authority ≠ bootstrapAuthority := by decide
  have b : committed2536Authority ≠ bootstrap2536Authority := by decide
  simp [purposeValid, a, b]

inductive ExpectedHead
  | absent (subject : Nat)
  | present (subject version root : Nat)

def ExpectedHead.valid : ExpectedHead → Bool
  | .absent subject => decide (subject ≠ 0)
  | .present subject version root => decide (subject ≠ 0 ∧ version {ops["version"]} 0 ∧ root ≠ 0)

structure RequiredBody where
  role : Fin 10
  anonymous : Bool
  target : UInt16
  alternates : UInt16

def bindingRole (r : Fin 10) := decide (8 ≤ r.val)

def RequiredBody.valid (r : RequiredBody) :=
  let minimum := if bindingRole r.role then {const["MIN_SEALED_SEATS_V1"]} else {const["MIN_PUBLIC_BODY_TARGET_SEATS_V1"]}
  decide (r.anonymous = bindingRole r.role ∧ minimum ≤ r.target.toNat ∧
    r.target.toNat ≤ {const["MAX_PARLIAMENT_BODY_TARGET_SEATS_V1"]} ∧ r.alternates.toNat ≤ {const["MAX_PARLIAMENT_BODY_ALTERNATES_V1"]})

structure Sortition where
  delay : Nat
  crossBodyCap : Nat
  maxSortitionRetries : UInt32
  redraws : Nat
  /-- The pair (scale, mantissa) of the canonical nonnegative Rust Quantity. -/
  bondScale : Nat
  bond : Nat
  cadence : Nat
  maxGovernanceRetries : UInt32

def Sortition.valid (s : Sortition) := decide (
  {const["MIN_PULSE_DELAY_BLOCKS"]} ≤ s.delay ∧ s.delay ≤ {const["MAX_PULSE_DELAY_BLOCKS"]} ∧
  1 ≤ s.crossBodyCap ∧ s.crossBodyCap ≤ {const["MAX_PARLIAMENT_CROSS_BODY_ASSIGNMENT_CAP_V1"]} ∧
  s.maxSortitionRetries.toNat ≤ {const["MAX_PARLIAMENT_SORTITION_RETRIES_V1"]} ∧ s.redraws ≤ {const["MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1"]} ∧
  s.bondScale = 0 ∧ 0 < s.bond ∧ s.bond < 2^128 ∧
  {const["MIN_PULSE_CADENCE_BLOCKS"]} ≤ s.cadence ∧ s.cadence ≤ {const["MAX_PULSE_CADENCE_BLOCKS"]} ∧
  s.maxGovernanceRetries.toNat = {const["MAX_PARLIAMENT_GOVERNANCE_ATTEMPT_RETRIES_V1"]})

structure Lifecycle where
  /-- Qualification, invitation, orientation, evidence, questions, responses, deliberation, public finding. -/
  windows : Vector Nat 8
  enactmentDelay : Nat

def Lifecycle.valid (c : Lifecycle) :=
  c.windows.toList.all (fun ms => decide ({const["MIN_WINDOW_MS"]} ≤ ms ∧ ms ≤ {const["MAX_DURATION_MS"]})) &&
  decide (¬ c.enactmentDelay {ops["delay"]} {const["MAX_DURATION_MS"]})

structure BindingPolicy where
  profile : Nat
  notice : Nat
  casting : Nat
  stamp : Nat
  maxAttempts : Nat
  work : Nat
  bytes : Nat
  slots : Nat
  reservedBytes : Nat
  cadence : Nat

/-- Budget bounds ensure the native quotient fits u32. The wide multiplication in
the native capacity rule takes two u64 inputs into a u128 result. -/
def BindingPolicy.valid (b : BindingPolicy) :=
  let inputSize := {const["BALLOT_VERIFIER_INPUT_MAX_BYTES_PER_CALL_V1"]}
  let wireSize := {const["ENTRYPOINT_WIRE_BYTES"]}
  let slots := min b.work (b.bytes / inputSize)
  let perBlock := min (min (min b.work (b.bytes / inputSize)) b.slots) (b.reservedBytes / wireSize)
  let opportunities := b.casting / b.cadence - 1
  decide (b.profile = profileV1 ∧ b.notice ≤ {const["MAX_VOTE_NOTICE_MS"]} ∧
    {const["MIN_CASTING_WINDOW_MS"]} ≤ b.casting ∧ b.casting ≤ {const["MAX_CASTING_WINDOW_MS"]} ∧
    {const["MIN_STAMP_DIFFICULTY_BITS"]} ≤ b.stamp ∧ b.stamp ≤ {const["MAX_STAMP_DIFFICULTY_BITS"]} ∧
    {const["MIN_NONTERMINAL_ATTEMPTS"]} ≤ b.maxAttempts ∧ b.maxAttempts ≤ {const["MAX_NONTERMINAL_ATTEMPTS"]} ∧
    {const["MIN_VERIFICATION_RESERVATIONS"]} ≤ b.work ∧ b.work ≤ {const["MAX_VERIFICATION_RESERVATIONS"]} ∧
    {const["MIN_VERIFIER_INPUT_BYTES"]} ≤ b.bytes ∧ b.bytes ≤ {const["MAX_VERIFIER_INPUT_BYTES"]} ∧
    b.slots = slots ∧ b.reservedBytes = slots * wireSize ∧ 0 < b.cadence ∧
    0 < b.casting / b.cadence ∧ 0 < perBlock ∧ ¬ opportunities * perBlock {ops["insufficient"]} {const["BALLOTS_PER_ATTEMPT"]} * b.maxAttempts)

structure Policy where
  version : Nat
  required : List RequiredBody
  sortition : Sortition
  lifecycle : Lifecycle
  binding : Option BindingPolicy

def Policy.roles (p : Policy) := p.required.map (fun r => r.role.val)

def Policy.valid (p : Policy) : Bool :=
  decide (p.version = {const["PARLIAMENT_GOVERNANCE_POLICY_VERSION_V1"]}) && !p.required.isEmpty &&
  CertificateRust.windowsAll (fun lhs rhs => decide (¬ lhs {ops["order"]} rhs)) p.roles &&
  p.required.all RequiredBody.valid &&
  (if p.required.any (fun r => bindingRole r.role) then
    p.roles.contains 8 && p.roles.contains 9 && p.binding.any BindingPolicy.valid
   else p.binding.isNone) && p.sortition.valid && p.lifecycle.valid

structure Header where
  purpose : Purpose
  content : Nat
  attempt : Nat
  sequence : UInt32
  effect : Nat
  expectedHead : ExpectedHead
  risk : Fin 4
  policy : Policy

def Header.targets (h : Header) : List (Fin 10 × UInt16) := h.policy.required.map fun r => (r.role, r.target)
def Header.maxSortitionRetries (h : Header) : UInt32 := h.policy.sortition.maxSortitionRetries
def Header.requiredRoles (h : Header) : List Nat := h.policy.roles
def Header.delay (h : Header) : Nat := h.policy.lifecycle.enactmentDelay

structure Calls where
  body : CertificateRust.BodyCalls
  /-- The installed or original checked domain-separated identity on (content, sequence). -/
  attemptId : Nat → UInt32 → Option Nat

abbrev Rows := List (CertificateRust.SealInput × CertificateRust.Payload)

def contextValid (calls : Calls) (h : Header) (raw : Rows) : Bool :=
  decide (h.content ≠ 0 ∧ h.attempt ≠ 0 ∧ ¬ h.effect {ops["effect"]} 0) &&
  (calls.attemptId h.content h.sequence).any (fun canonical => decide (¬ h.attempt {ops["canonical"]} canonical)) &&
  decide (¬ h.sequence.toNat {ops["retries"]} h.policy.sortition.maxGovernanceRetries.toNat) &&
  !raw.isEmpty && h.expectedHead.valid

def preamble (calls : Calls) (h : Header) (raw : Rows) : Bool :=
  purposeValid h.purpose && h.policy.valid && contextValid calls h raw

/-- Freeze the ballot policy from this exact attempt snapshot. The V1 constants in the
constructor and its validator match. The required-body search supplies the seat target. -/
def Header.ballotPolicy (h : Header) (risk : Fin 4) (role : Fin 10) : Option BindingRust.BallotPolicy := do
  guard (bindingRole role)
  let binding ← h.policy.binding
  guard h.policy.valid
  let target := (h.policy.required.find? (fun r => r.role == role)).map (fun r => r.target.toNat)
  return ⟨true, role, risk, binding.profile, (fun id => decide (id = profileV1)), binding.casting, target⟩

def bodyCalls (calls : Calls) (h : Header) : CertificateRust.BodyCalls :=
  {{ calls.body with policy := h.ballotPolicy }}

def validate (calls : Calls) (h : Header) (raw : Rows) :=
  CertificateRust.validateCertificate (bodyCalls calls h) h.content h.attempt h.risk
    (preamble calls h raw) h.requiredRoles raw h.delay

end ParliamentUpgrade.CertificateHeaderRust
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    generated = generate()
    if args.write:
        OUTPUT.write_text(generated)
    elif not OUTPUT.exists() or OUTPUT.read_text() != generated:
        parser.exit(1, "Stale certificate header. Run --write and recheck CertificateHeader.\n")
    print("Verified the Rust certificate header, purpose, frozen policy and retry/capacity bounds.")


if __name__ == "__main__":
    main()
