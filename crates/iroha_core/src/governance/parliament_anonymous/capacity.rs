//! Reserve space for the complete V1 attempt before a generation becomes an obligation.
//!
//! A successful registration can still require a draw, every invitation response, seals,
//! findings, ballot closures, a certificate and execution. Their sizes cannot depend on
//! which transactions arrive first. Charge the maxima at registration, retaining the
//! charge even for failed elections. The only variable-length input outside the bounded
//! tables is the stored proposal. Charge its full canonical frame, including any provenance.

use iroha_data_model::governance::types::{
    MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1, MAX_PARLIAMENT_CITIZENS_V1, ParliamentBody,
};
use norito::{canonical_frame_len, core::classify_decode_attempt};

use super::{
    AnonymousGenerationV1, AnonymousParliamentAttemptStateV1, AnonymousParliamentErrorV1 as Error,
    is_binding,
};

// V1 upper bounds include Norito collection and field prefixes. The fixed parts cover
// frame and attempt metadata, policies (including the certificate copy), qualification,
// rejection and execution. Each of the ten possible roles also gets its full seal,
// phases, result and certificate binding. Ballot corpora live in separate board rows.
const ATTEMPT_BYTES: u32 = 128 * 1024;
const BODY_BYTES: u32 = 16 * 1024;
// A seat stores one assignment. A public seat can additionally exclude or endorse, and
// its assignment id can occur in the decision, the result and the certificate witness.
const BINDING_SEAT_BYTES: u32 = 128;
const PUBLIC_SEAT_BYTES: u32 = 448;
// Generation metadata includes the pulse, up to ten requests and their close anchors.
// AccountId is a fixed 50-byte commitment (59 bytes per canonical sequence entry).
// An invitation stores an assignment and at most one accepted or declined id.
const GENERATION_BYTES: u32 = 16 * 1024;
const CANDIDATE_BYTES: u32 = 64;
const INVITATION_BYTES: u32 = 192;

impl AnonymousParliamentAttemptStateV1 {
    /// Creation and restore check both the actual frame and the reservations of every
    /// prefix. A local refusal to count bytes propagates with the original codec error.
    pub(super) fn validate_attempt_capacity(&self) -> Result<(), Error> {
        if classify_decode_attempt(|| canonical_frame_len(self))?
            > MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1
        {
            return Err(Error::AttemptCapacity);
        }
        self.generation_room(None)?;
        Ok(())
    }

    /// Check every retained generation, optionally including a prospective registration.
    /// Return whether a *further* retry can take a complete, possibly grown electorate.
    /// This walks requests and lengths only, never the candidate or invitation vectors.
    pub(super) fn generation_room(
        &self,
        next: Option<&AnonymousGenerationV1>,
    ) -> Result<bool, Error> {
        let proposal = classify_decode_attempt(|| canonical_frame_len(&self.proposal))?;
        // Narrow only a remainder bounded by 16 MiB. Prices and products below are u32
        // on every host. Even at all ten maxima, the initial plus Confirmation reservations
        // total 12,261,376 bytes, and the attempt with all roles reserves 4,134,912 more.
        let mut remaining = MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1
            .checked_sub(proposal)
            .and_then(|bytes| u32::try_from(bytes).ok())
            .and_then(|bytes| bytes.checked_sub(ATTEMPT_BYTES))
            .ok_or(Error::AttemptCapacity)?;

        // The validated frozen table has at most ten roles with at most 1,000 seats and
        // 1,000 alternates apiece. Before a narrow approval, preserve an entire additional
        // Confirmation generation even if the next ordinary generation fails.
        let full_snapshot = GENERATION_BYTES + MAX_PARLIAMENT_CITIZENS_V1 * CANDIDATE_BYTES;
        let mut ordinary = full_snapshot;
        let mut confirmation = full_snapshot;
        for role in &self.policy.required_bodies {
            let seats = u32::from(role.target_seats);
            let seat_bytes = if is_binding(role.body) {
                BINDING_SEAT_BYTES
            } else {
                PUBLIC_SEAT_BYTES
            };
            remaining = remaining
                .checked_sub(BODY_BYTES + seats * seat_bytes)
                .ok_or(Error::AttemptCapacity)?;
            let invitations = (seats + u32::from(role.alternate_cap)) * INVITATION_BYTES;
            if role.body == ParliamentBody::ConfirmationJury {
                confirmation += invitations;
            } else {
                ordinary += invitations;
            }
        }
        let mut required = ordinary + confirmation;
        if remaining < required {
            return Err(Error::AttemptCapacity);
        }
        for generation in self.generations.iter().chain(next) {
            if generation
                .elections
                .first()
                .is_some_and(|election| election.body() == ParliamentBody::ConfirmationJury)
            {
                // Confirmation is always drawn alone. Its retries need only this family.
                required = confirmation;
            }
            if remaining < required {
                return Err(Error::AttemptCapacity);
            }
            let count = u32::try_from(generation.candidates.len())
                .ok()
                .filter(|count| *count <= MAX_PARLIAMENT_CITIZENS_V1)
                .ok_or(Error::CandidateSnapshot)?;
            remaining = remaining
                .checked_sub(GENERATION_BYTES + count * CANDIDATE_BYTES)
                .ok_or(Error::AttemptCapacity)?;
            for election in &generation.elections {
                let body = election.body();
                let role = self
                    .policy
                    .required_body(body)
                    .ok_or(Error::UnknownBody { body })?;
                let invitations = u32::from(role.target_seats) + u32::from(role.alternate_cap);
                remaining = remaining
                    .checked_sub(count.min(invitations) * INVITATION_BYTES)
                    .ok_or(Error::AttemptCapacity)?;
            }
        }
        Ok(remaining >= required)
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::{
        account::{AccountId, AccountIdBytes},
        governance::{
            anonymous_ballot::{FrozenParliamentAttemptPolicyV1, ParliamentBallotParametersV1},
            types::{
                AssignmentId, GovernanceAttemptStatusV1, PARLIAMENT_BODIES_V1,
                ParliamentSeatAssignmentV1, ProposalContentId, ProposalKind, RiskTierV1,
            },
        },
        smart_contract::manifest::ManifestProvenance,
    };
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};

    use super::{
        super::{
            AnonymousAttemptOriginV1, AnonymousBallotDecisionV1, AnonymousBodyResultV1,
            AnonymousFindingVerdictV1, AnonymousGovernanceAttemptV1, AnonymousRegistrationV1,
            test_driver::{
                Answer, CADENCE_BLOCKS, CREATED_MS, Driver, FINDING_ROOT, WINDOW_MS, anchor,
                attempt, candidate, head, lifecycle_parameters, network, operator, proposal,
            },
        },
        *,
    };

    fn maximum_policy(cap: u32) -> FrozenParliamentAttemptPolicyV1 {
        let mut parameters = lifecycle_parameters();
        parameters.sortition.max_cross_body_assignment_cap = cap;
        parameters.sortition.max_sortition_retries = 16;
        parameters.sortition.max_randomness_redraws = 16;
        for role in &mut parameters.body_sizes {
            role.target_seats = 1_000;
            role.alternate_cap = 1_000;
        }
        FrozenParliamentAttemptPolicyV1::freeze_v1(
            &PARLIAMENT_BODIES_V1,
            &parameters,
            Some(&ParliamentBallotParametersV1::default()),
            1_000,
            CADENCE_BLOCKS,
        )
        .unwrap()
    }

    #[test]
    fn creation_reserves_mandatory_work_before_accepting_the_proposal() {
        let mut payload = proposal();
        let ProposalKind::DeployContract(deploy) = &mut payload else {
            unreachable!();
        };
        // Opaque bytes in a size fixture, never submitted as a signed deployment.
        deploy.manifest_provenance = Some(ManifestProvenance {
            signer: iroha_test_samples::ALICE_KEYPAIR.public_key().clone(),
            signature: iroha_crypto::Signature::from_bytes(&vec![0x5a; 400 * 1024]),
        });
        // All ten maximum bodies and both full draws leave 380,928 bytes for the proposal.
        let bytes = canonical_frame_len(&payload).unwrap();
        assert!((380_929..MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1).contains(&bytes));
        let attempt = AnonymousGovernanceAttemptV1::new_v1(
            ProposalContentId::derive_v1(&payload),
            0,
            RiskTierV1::Standard,
        );
        let admission = AnonymousParliamentAttemptStateV1::try_new(
            candidate(),
            attempt,
            maximum_policy(10),
            payload,
            head(),
            AnonymousAttemptOriginV1 {
                created_at_ms: CREATED_MS,
                randomness_redraws_before_attempt: 0,
            },
        );
        assert_eq!(admission.unwrap_err(), Error::AttemptCapacity);
    }

    #[test]
    fn grown_retry_reserves_confirmation_and_exhausts_at_draw_or_invitation_close() {
        for cap in [1, 10] {
            let mut driver = Driver::with(
                candidate(),
                attempt(0, RiskTierV1::Standard),
                maximum_policy(cap),
                0,
                256,
            );
            let grown = driver.citizens.split_off(2);
            driver.qualify();
            driver.register_initial();
            assert_eq!(driver.state.generation_room(None), Ok(true));
            driver.block(1);
            driver.citizens.extend(grown);
            driver.register_retry().unwrap();
            assert_eq!(driver.state.generation_room(None), Ok(false));
            assert_eq!(driver.state.randomness_redraws_used(), Ok(1));
            driver.assert_restores();

            // The attempted extra generation would fit today but could strand later work.
            let mut forged = driver.state.clone();
            forged.generations.push(forged.generations[0].clone());
            assert!(canonical_frame_len(&forged).unwrap() < MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1);
            assert_eq!(forged.validate(&network()), Err(Error::AttemptCapacity));

            driver.advance_to_slot();
            if cap == 10 {
                // The allocation is feasible but nobody responds.
                assert_eq!(
                    driver.state.attempt().status,
                    GovernanceAttemptStatusV1::Active
                );
                driver.step();
            }
            assert_eq!(
                driver.state.attempt().status,
                GovernanceAttemptStatusV1::Rejected
            );
            assert_eq!(driver.state.generations().len(), 2);
            driver.assert_restores();
        }
    }

    #[test]
    fn aggregate_exhaustion_after_small_electorate_evidence_waits_for_the_pass() {
        // At the largest sizes 200 citizens leave less room above the next reservation
        // than a two-citizen record costs. No retry or entropy limit has been reached.
        let mut driver = Driver::with(
            candidate(),
            attempt(0, RiskTierV1::Standard),
            maximum_policy(1),
            0,
            200,
        );
        driver.qualify();
        driver.register_initial();
        driver.advance_to_slot();
        assert_eq!(driver.state.generation_room(None), Ok(true));
        driver.citizens.truncate(2);
        assert!(matches!(
            driver.register_retry(),
            Ok(AnonymousRegistrationV1::CapacityEvidence {
                exhausted: true,
                ..
            })
        ));
        let before = driver.state.clone();
        assert_eq!(driver.register_retry(), Err(Error::ExhaustionPending));
        assert_eq!(driver.state, before);
        driver.assert_restores();
        assert_eq!(driver.block(1)[0].name(), "RejectExhausted");
        assert_eq!(
            driver.state.attempt().status,
            GovernanceAttemptStatusV1::Rejected
        );
        driver.assert_restores();
    }

    #[test]
    fn counting_refusal_cannot_close_invitations_or_become_capacity_evidence() {
        let mut driver = Driver::new(RiskTierV1::Standard, 40);
        driver.qualify();
        driver.register_initial();
        driver.advance_to_slot();
        let before = driver.state.clone();
        let at = anchor(driver.height + 1, 0, driver.now_ms + WINDOW_MS);
        let mut decision = None;
        let limits = EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: 0,
            max_depth: 64,
        };
        let refused = with_bounded_encode_work(limits, || {
            decision = Some(driver.state.close_invitations(
                ParliamentBody::RulesCommittee,
                at,
                None,
            ));
            Ok(())
        });
        assert!(refused.is_err());
        assert!(matches!(decision, Some(Err(Error::ProposalFrame(_)))));
        assert_eq!(driver.state, before);
        driver.step();
        driver.assert_restores();
    }

    #[test]
    fn canonical_maximum_shapes_fit_their_charges_and_the_full_frame() {
        let mut driver = Driver::at_policy_reflection(RiskTierV1::Standard);
        let jury = ParliamentBody::ConfirmationJury;
        assert_eq!(
            driver.close_ballot(ParliamentBody::PolicyJury, (13, 12, 0)),
            Ok(AnonymousBallotDecisionV1::ConfirmationRequired)
        );
        driver.advance_to_slot();
        driver.answer(jury, Answer::Primaries);
        driver.step();
        driver.deliberate(jury);
        assert_eq!(
            driver.close_ballot(jury, (12, 2, 0)),
            Ok(AnonymousBallotDecisionV1::Certified)
        );
        driver.assert_restores();

        // This is strictly a serialization fixture. Expand every variable table of a
        // real certificate, including all three copies of every public witness. The
        // expanded rows do not claim to be valid sortition or credential evidence.
        let mut state = driver.state;
        state.policy = maximum_policy(10);
        let mut bytes = operator().id_bytes().to_array();
        let candidates: Vec<_> = (0..MAX_PARLIAMENT_CITIZENS_V1)
            .map(|index| {
                bytes[2..6].copy_from_slice(&index.to_be_bytes());
                AccountId::from_id_bytes(AccountIdBytes::parse(&bytes).unwrap())
            })
            .collect();
        let assignments: Vec<_> = (0_u32..2_000)
            .zip(&candidates)
            .map(|(index, member)| {
                let mut id = [1; 32];
                id[..4].copy_from_slice(&index.to_be_bytes());
                ParliamentSeatAssignmentV1 {
                    assignment_id: AssignmentId::new(id),
                    member: member.clone(),
                }
            })
            .collect();
        let seats = &assignments[..1_000];
        let witness: Vec<_> = seats.iter().map(|seat| seat.assignment_id).collect();
        let snapshot = CANDIDATE_BYTES * MAX_PARLIAMENT_CITIZENS_V1;
        assert!(canonical_frame_len(&candidates).unwrap() <= snapshot as usize);
        assert!(
            canonical_frame_len(&assignments).unwrap() <= (BINDING_SEAT_BYTES * 2_000) as usize
        );
        for generation in &mut state.generations {
            generation.candidates.clone_from(&candidates);
            let template = generation.elections[0].clone();
            let confirmation = template.body() == jury;
            generation.elections = PARLIAMENT_BODIES_V1
                .into_iter()
                .filter(|body| (*body == jury) == confirmation)
                .map(|body| {
                    let mut election = template.clone();
                    election.request.body = body;
                    election.primaries = seats.to_vec();
                    election.alternates = assignments[1_000..].to_vec();
                    election.accepted = witness.iter().copied().collect();
                    election.declined = election
                        .alternates
                        .iter()
                        .map(|seat| seat.assignment_id)
                        .collect();
                    election
                })
                .collect();
            let elections = u32::try_from(generation.elections.len()).unwrap();
            let charge = GENERATION_BYTES + snapshot + INVITATION_BYTES * 2_000 * elections;
            assert!(canonical_frame_len(generation).unwrap() <= charge as usize);
        }
        let public = ParliamentBody::RulesCommittee;
        for role in PARLIAMENT_BODIES_V1 {
            let template = if is_binding(role) { role } else { public };
            let mut body = state.bodies[&template].clone();
            let mut binding = state.results[&template].clone();
            body.seats = seats.to_vec();
            for phase in &mut body.phases {
                phase.early_close_ms = Some(u64::MAX);
            }
            let charge = if let AnonymousBodyResultV1::PublicFinding(result) = &mut binding.result {
                let finding = body.finding.as_mut().unwrap();
                finding.endorsements = witness.iter().map(|id| (*id, FINDING_ROOT)).collect();
                finding.decision.as_mut().unwrap().verdict = AnonymousFindingVerdictV1::Quorum {
                    result_root: FINDING_ROOT,
                    witness: witness.clone(),
                };
                result.finding.endorsing_assignments.clone_from(&witness);
                BODY_BYTES + PUBLIC_SEAT_BYTES * 1_000
            } else {
                BODY_BYTES + BINDING_SEAT_BYTES * 1_000
            };
            assert!(
                canonical_frame_len(&body).unwrap() + 2 * canonical_frame_len(&binding).unwrap()
                    <= charge as usize
            );
            state.bodies.insert(role, body);
            state.results.insert(role, binding);
        }
        state.certificate = Some(state.build_certificate());
        let bytes =
            norito::core::to_bytes_bounded(&state, MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1).unwrap();
        let size = bytes.len();
        eprintln!(
            "anonymous attempt maximum serialization fixture, canonical frame bytes = {size}"
        );
        assert_eq!(canonical_frame_len(&state).unwrap(), size);
        assert_eq!(norito::encode_canonical(&state).unwrap(), bytes);
        assert!(size <= MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1);
        assert_eq!(state.validate_attempt_capacity(), Ok(()));
        assert_eq!(state.generation_room(None), Ok(false));
        state.generations.push(state.generations[0].clone());
        assert!(canonical_frame_len(&state).unwrap() > MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1);
        assert_eq!(
            state.validate_attempt_capacity(),
            Err(Error::AttemptCapacity)
        );
    }
}
