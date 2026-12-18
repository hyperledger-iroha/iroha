//! One SCCP full-track attempt under an owner-qualified post-synchrony service contract
//! (private ballot design §11). Neither a cadence nor the work budget promises progress.

use iroha_data_model::{
    governance::{
        anonymous_ballot::{
            AnonymousBallotCodecErrorV1, BallotCapacityCommitmentV1, BallotQualificationRecordV1,
            BodyDecisionModeV1, Digest512, FrozenSortitionPolicyV1, framing,
        },
        types::ParliamentBody,
    },
    isi::error::InstructionExecutionError as Error,
    parameter::{
        GovernanceClockParametersV1, ParliamentBallotParametersV1, ParliamentLifecycleParametersV1,
        system::ConsensusMode,
    },
};

use super::super::{ballot_capacity, world_pass::AnonymousPassWorldErrorV1};
use crate::{
    execution_attempt::ExecutionAttemptError,
    governance::parliament::{
        MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1,
        SCCP_ROUTE_GOVERNANCE_REQUIRED_BODIES_V1,
    },
    runtime::change_set::anonymous::policy,
    smartcontracts::isi::sccp::keepalive::checked_clock_parameters,
    state::WorldReadOnly,
};

type Attempt<T> = Result<T, ExecutionAttemptError<Error>>;

/// Release evidence underlying the signed service statement. Each bound must hold at
/// full admitted load, including view changes, retained work and keepalive blocks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SccpServiceAssumptionsV1 {
    /// Maximum interval to the next useful commit while progress is needed, including
    /// first-Prepare lag through commit and delivery of every exact-slot native pulse.
    pub(crate) max_useful_block_ms: u64,
    /// Maximum through committed inclusion of each registration from when needed,
    /// including any wait for an eligible electorate and a live submitter. An empty
    /// public retry or unchanged capacity evidence cannot assume a prompt submission.
    pub(crate) max_registration_inclusion_ms: u64,
    /// Maximum useful blocks through processing each ready occurrence, including the
    /// first opportunity, all higher-priority work, G1–G3 deferrals and output limits.
    pub(crate) max_pass_wait_blocks: u64,
    /// SHA3-512 of the owner's evidence for these guarantees and ballot delivery.
    pub(crate) evidence_digest: Digest512,
}

struct Committed {
    lifecycle: ParliamentLifecycleParametersV1,
    ballot: ParliamentBallotParametersV1,
    clock: GovernanceClockParametersV1,
    cadence_ms: u64,
    pulse_blocks: u64,
    drift_ms: u64,
    lag_ms: u64,
    block_bytes: u32,
}

impl Committed {
    fn read(world: &(impl WorldReadOnly + ?Sized)) -> Attempt<Option<Self>> {
        let Some(npos) = world.sumeragi_npos_parameters().map_err(|error| {
            error.map_rejection(|message| Error::InvariantViolation(message.into()))
        })?
        else {
            return Ok(None);
        };
        let parameters = world.parameters();
        let consensus = parameters.sumeragi();
        if consensus.validate_clock_policy().is_err() {
            return Ok(None);
        }
        let lifecycle = parameters
            .custom()
            .get(ParliamentLifecycleParametersV1::parameter_id())
            .map(|value| {
                policy::<ParliamentLifecycleParametersV1>(
                    value,
                    ParliamentLifecycleParametersV1::MAX_PAYLOAD_BYTES,
                )
            })
            .transpose()?
            .unwrap_or_default();
        let clock = checked_clock_parameters(world)?;
        let ballot = match ballot_capacity::validated_parameters(world) {
            Ok(ballot) => ballot,
            Err(AnonymousPassWorldErrorV1::Execution(original)) => {
                return Err(ExecutionAttemptError::Deferred(original));
            }
            Err(error) if error.is_local() => {
                return Err(ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::LocalInvariantViolation.into(),
                ));
            }
            Err(_) => return Ok(None),
        };
        Ok(Some(Self {
            lifecycle,
            ballot,
            clock,
            cadence_ms: consensus.block_cadence_ms.get(),
            pulse_blocks: npos.epoch_length_blocks().get(),
            drift_ms: consensus.max_clock_drift_ms(),
            lag_ms: consensus.due_work_max_lag_ms(),
            block_bytes: consensus.max_block_bytes.get(),
        }))
    }

    fn ceiling(&self, service: &SccpServiceAssumptionsV1) -> Option<u64> {
        let block = service.max_useful_block_ms;
        let registration = service.max_registration_inclusion_ms;
        self.lifecycle.validate().ok()?;
        self.clock.validate(self.drift_ms, self.cadence_ms).ok()?;
        if service.evidence_digest == Digest512::new([0; 64])
            || block < self.cadence_ms
            || registration < self.cadence_ms
            || !(FrozenSortitionPolicyV1::MIN_PULSE_CADENCE_BLOCKS
                ..=FrozenSortitionPolicyV1::MAX_PULSE_CADENCE_BLOCKS)
                .contains(&self.pulse_blocks)
        {
            return None;
        }
        // Even without earlier work, the bound must accommodate K draws and the
        // initial generation's whole batch of invitation closes across K attempts.
        let budget = self.clock.governance_block_start_work_units;
        let k = u64::from(self.ballot.max_nonterminal_attempts);
        let initial = u64::try_from(SCCP_ROUTE_GOVERNANCE_REQUIRED_BODIES_V1.len()).ok()?;
        let draws = u64::from(budget / super::DRAW_GENERATION_COST_V1);
        let closes = u64::from(budget / super::CLOSE_INVITATIONS_COST_V1);
        if service.max_pass_wait_blocks < k.div_ceil(draws)
            || service.max_pass_wait_blocks < k.checked_mul(initial)?.div_ceil(closes)
        {
            return None;
        }
        // Charge each occurrence both clock extremes and the larger stale-work limit.
        // Also exclude stale anchoring and the successor commit lag from usable casting
        // time. Recheck K × 1,000 at the *upper* useful interval, including packing loss.
        let margin = self
            .drift_ms
            .checked_mul(2)?
            .checked_add(self.lag_ms.max(self.clock.due_work_max_lag_ms))?;
        let pass = service
            .max_pass_wait_blocks
            .checked_mul(block)?
            .checked_add(margin)?;
        let usable = self
            .ballot
            .casting_window_ms
            .checked_sub(margin)?
            .checked_sub(block)?;
        BallotCapacityCommitmentV1::from_parameters(&self.ballot, block)
            .validate(usable)
            .ok()?;

        let sortition = &self.lifecycle.sortition;
        let windows = &self.lifecycle.lifecycle;
        let pipeline = SCCP_ROUTE_GOVERNANCE_REQUIRED_BODIES_V1
            .iter()
            .copied()
            .chain(core::iter::once(ParliamentBody::ConfirmationJury));
        let bodies = initial.checked_add(1)?;
        // The initial generation is free. Every other generation (including
        // Confirmation) consumes a redraw. Charge retries even if split by body,
        // and serialize invitations and closes that can actually overlap.
        let redraws = u64::from(sortition.max_randomness_redraws);
        let retries = u64::from(sortition.max_sortition_retries);
        let generations = redraws
            .checked_add(1)?
            .min(bodies.checked_mul(retries)?.checked_add(2)?);
        let closes = bodies.checked_mul(retries.min(redraws).checked_add(1)?)?;
        // Round request + delay up to an epoch boundary. Even a skipped future slot
        // consumes this full allowance: each new slot must follow the preceding one.
        let slot = sortition
            .pulse_delay_blocks
            .checked_add(self.pulse_blocks.checked_sub(1)?)?;
        let generation = registration
            .checked_add(slot.checked_mul(block)?)?
            .checked_add(pass)?
            .checked_add(windows.invitation_window_ms)?;
        let mut total = generation
            .checked_mul(generations)?
            .checked_add(closes.checked_mul(pass)?)?
            .checked_add(pass)? // RejectExhausted
            .checked_add(windows.qualification_window_ms)?
            .checked_add(pass.checked_mul(2)?)?;

        let phases = [
            windows.orientation_window_ms,
            windows.evidence_window_ms,
            windows.questions_window_ms,
            windows.responses_window_ms,
            windows.deliberation_window_ms,
        ]
        .into_iter()
        .try_fold(0_u64, |sum, window| {
            sum.checked_add(window)?.checked_add(pass)
        })?;
        for body in pipeline {
            let duration = match BodyDecisionModeV1::of(body) {
                BodyDecisionModeV1::PublicFinding => phases
                    .checked_add(windows.public_finding_window_ms)?
                    .checked_add(pass)?,
                // Reflection and seal notice both precede opening. The next block
                // anchors casting; no closure starts another ballot for this body.
                BodyDecisionModeV1::AnonymousBallot => phases
                    .max(self.ballot.vote_notice_ms)
                    .checked_add(pass)?
                    .checked_add(block)?
                    .checked_add(self.ballot.casting_window_ms)?
                    .checked_add(pass)?,
            };
            total = total.checked_add(duration)?;
        }
        let bound = total
            .checked_add(windows.enactment_delay_ms)?
            .checked_add(pass)?;
        (bound != u64::MAX).then_some(bound)
    }

    fn statement(
        &self,
        service: &SccpServiceAssumptionsV1,
        latency: u64,
    ) -> Result<Digest512, AnonymousBallotCodecErrorV1> {
        framing::frame_digest(
            b"PARL/SCCP/SERVICE/v1",
            &[
                service.evidence_digest.as_bytes(),
                &service.max_useful_block_ms.to_le_bytes(),
                &service.max_registration_inclusion_ms.to_le_bytes(),
                &service.max_pass_wait_blocks.to_le_bytes(),
                &self.cadence_ms.to_le_bytes(),
                &self.pulse_blocks.to_le_bytes(),
                &self.drift_ms.to_le_bytes(),
                &self.lag_ms.to_le_bytes(),
                &self.block_bytes.to_le_bytes(),
                &self.clock.due_work_max_lag_ms.to_le_bytes(),
                &self.clock.governance_block_start_work_units.to_le_bytes(),
                &framing::enc_bounded(
                    &self.lifecycle,
                    "lifecycle",
                    ParliamentLifecycleParametersV1::MAX_PAYLOAD_BYTES,
                )?,
                &framing::enc_bounded(&self.ballot, "ballot", 512)?,
                &latency.to_le_bytes(),
            ],
        )
    }
}

/// Check an already authenticated release record against the current committed policy.
/// Missing service, insufficient capacity, changed inputs and arithmetic overflow close
/// the gate. A policy without its active native schedule cannot supply the pulse cadence.
pub(crate) fn qualified_sccp_attempt_latency_ms(
    world: &(impl WorldReadOnly + ?Sized),
    record: &BallotQualificationRecordV1,
    service: &SccpServiceAssumptionsV1,
    height: u64,
) -> Attempt<Option<u64>> {
    let Some(contract) = record
        .service_contract
        .filter(|_| record.matches_compiled_candidate())
    else {
        return Ok(None);
    };
    let Some(inputs) = Committed::read(world)? else {
        return Ok(None);
    };
    let schedule = world.consensus_schedule();
    let Ok(active) = schedule.ready(height) else {
        return Ok(None);
    };
    if inputs.pulse_blocks < MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1
        || active.epoch.mode != ConsensusMode::Npos
        || active.epoch.authorization.last_height % inputs.pulse_blocks != 0
        || !record.parameter_bounds.contains(&inputs.ballot)
        || inputs.ceiling(service) != Some(contract.attempt_latency_ms)
    {
        return Ok(None);
    }
    let digest = inputs
        .statement(service, contract.attempt_latency_ms)
        .map_err(|error| match error {
            AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => {
                ExecutionAttemptError::Deferred(original.into())
            }
            _ => ExecutionAttemptError::Rejected(Error::InvariantViolation(
                "invalid SCCP service statement".into(),
            )),
        })?;
    Ok((contract.statement_digest == digest).then_some(contract.attempt_latency_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        governance::{
            parliament::seed_consensus_schedule_for_tests,
            parliament_anonymous::interface_tests::state,
        },
        state::{StateTransaction, World},
    };
    use iroha_data_model::{
        block::BlockHeader,
        governance::anonymous_ballot::{
            BallotSecurityContractV1, BallotSecurityTupleV1, BallotServiceContractV1,
            ProofProfileIdV1, QualifiedBallotParameterBoundsV1,
        },
        parameter::{
            Parameter,
            system::{SumeragiConsensusMode, SumeragiNposParameters},
        },
    };

    // Local arithmetic fixtures only; this module cannot create production authority.
    const SERVICE: SccpServiceAssumptionsV1 = SccpServiceAssumptionsV1 {
        max_useful_block_ms: 2_000,
        max_registration_inclusion_ms: 4_000,
        max_pass_wait_blocks: 4,
        evidence_digest: Digest512::new([5; 64]),
    };

    fn fixture() -> (World, Committed) {
        let mut world = World::new();
        let npos = SumeragiNposParameters {
            epoch_length_blocks: core::num::NonZeroU64::new(3_600).unwrap(),
            epoch_seed: [0x31; 32],
            evidence_horizon_blocks: 1,
            slashing_delay_blocks: 1,
            ..SumeragiNposParameters::default()
        };
        world
            .set_parameter_for_testing(Parameter::Custom(npos.into_custom_parameter()))
            .unwrap();
        let inputs = Committed::read(&world.view()).unwrap().unwrap();
        (world, inputs)
    }

    #[test]
    fn sccp_attempt_latency_covers_all_draws_closes_both_juries_and_shared_work() {
        let (_, mut inputs) = fixture();
        // 17 generations (3,603 blocks, registration, draw and invitations each);
        // 9 × 17 invitation closes; qualification, exhaustion and enactment; 7 public
        // bodies at 29h each; 2 juries at 52h each with separate successor commits.
        let pass = 70_000;
        let expected = 17 * 10_880_000
            + 153 * pass
            + 3_620_000
            + 4 * pass
            + 7 * (29 * 3_600_000 + 6 * pass)
            + 2 * (52 * 3_600_000 + 7 * pass + 2_000);
        assert_eq!(inputs.ceiling(&SERVICE), Some(expected));
        // A longer notice dominates Reflection for each binding jury.
        inputs.ballot.vote_notice_ms = 48 * 3_600_000;
        assert_eq!(
            inputs.ceiling(&SERVICE),
            Some(expected + 2 * (20 * 3_600_000 - 5 * pass))
        );
        inputs.ballot.vote_notice_ms = 24 * 3_600_000;
        inputs.lifecycle.sortition.max_randomness_redraws = 1;
        assert_eq!(
            inputs.ceiling(&SERVICE),
            Some(expected - 15 * (10_880_000 + 9 * pass))
        );
        inputs.lifecycle.sortition.max_sortition_retries = 0;
        assert_eq!(
            inputs.ceiling(&SERVICE),
            Some(expected - 15 * 10_880_000 - 144 * pass)
        );
    }

    #[test]
    fn sccp_attempt_latency_rejects_impossible_or_unbounded_service() {
        let (_, mut inputs) = fixture();
        for service in [
            SccpServiceAssumptionsV1 {
                evidence_digest: Digest512::new([0; 64]),
                ..SERVICE
            },
            SccpServiceAssumptionsV1 {
                max_pass_wait_blocks: 3,
                ..SERVICE
            },
            SccpServiceAssumptionsV1 {
                max_pass_wait_blocks: u64::MAX,
                ..SERVICE
            },
            SccpServiceAssumptionsV1 {
                max_registration_inclusion_ms: 0,
                ..SERVICE
            },
            SccpServiceAssumptionsV1 {
                max_registration_inclusion_ms: u64::MAX / 3,
                ..SERVICE
            },
            SccpServiceAssumptionsV1 {
                max_useful_block_ms: 999,
                ..SERVICE
            },
            SccpServiceAssumptionsV1 {
                max_useful_block_ms: 90_000,
                ..SERVICE
            },
        ] {
            assert_eq!(inputs.ceiling(&service), None, "{service:?}");
        }
        inputs.pulse_blocks = 2;
        assert_eq!(inputs.ceiling(&SERVICE), None);
    }

    #[test]
    fn sccp_attempt_latency_requires_exact_qualified_statement_and_committed_policy() {
        let (world, mut inputs) = fixture();
        let state = state(world);
        let height = core::num::NonZeroU64::new(5).unwrap();
        let mut block = state.block(BlockHeader::new(height, None, None, 1_700_000, 0));
        let mut tx = block.transaction();
        let latency = inputs.ceiling(&SERVICE).unwrap();
        let contract = BallotServiceContractV1 {
            statement_digest: inputs.statement(&SERVICE, latency).unwrap(),
            attempt_latency_ms: latency,
        };
        let mut record = BallotQualificationRecordV1 {
            profile_id: ProofProfileIdV1::V1,
            schema_digest: Digest512::new([1; 64]),
            implementation_manifest_digest: Digest512::new([2; 64]),
            evidence_manifest_digest: Digest512::new([3; 64]),
            security_contract: BallotSecurityContractV1 {
                tuple: BallotSecurityTupleV1::CANDIDATE_V1,
                statement_digest: Digest512::new([4; 64]),
            },
            parameter_bounds: QualifiedBallotParameterBoundsV1 {
                minimum: inputs.ballot,
                maximum: inputs.ballot,
            },
            service_contract: None,
        };
        let check = |tx: &StateTransaction<'_, '_>,
                     record: &BallotQualificationRecordV1,
                     service| {
            qualified_sccp_attempt_latency_ms(&*tx.world, record, &service, height.get()).unwrap()
        };
        assert_eq!(check(&tx, &record, SERVICE), None);
        record.service_contract = Some(contract);
        assert_eq!(check(&tx, &record, SERVICE), None);
        seed_consensus_schedule_for_tests(&mut tx, SumeragiConsensusMode::Permissioned, 3_600);
        assert_eq!(check(&tx, &record, SERVICE), None);
        seed_consensus_schedule_for_tests(&mut tx, SumeragiConsensusMode::Npos, 3_599);
        assert_eq!(check(&tx, &record, SERVICE), None);
        seed_consensus_schedule_for_tests(&mut tx, SumeragiConsensusMode::Npos, 3_600);
        assert_eq!(check(&tx, &record, SERVICE), Some(latency));
        assert_eq!(
            qualified_sccp_attempt_latency_ms(&*tx.world, &record, &SERVICE, 8).unwrap(),
            None
        );
        record.service_contract = Some(BallotServiceContractV1 {
            attempt_latency_ms: 1,
            ..contract
        });
        assert_eq!(check(&tx, &record, SERVICE), None);
        record.service_contract = Some(contract);
        assert_eq!(
            check(
                &tx,
                &record,
                SccpServiceAssumptionsV1 {
                    evidence_digest: Digest512::new([6; 64]),
                    ..SERVICE
                }
            ),
            None
        );
        // Moving a millisecond between phases leaves the bound unchanged.
        inputs.lifecycle.lifecycle.questions_window_ms += 1;
        inputs.lifecycle.lifecycle.responses_window_ms -= 1;
        assert_eq!(inputs.ceiling(&SERVICE), Some(latency));
        tx.world
            .set_parameter_for_testing(Parameter::Custom(
                inputs.lifecycle.to_custom_parameter().unwrap(),
            ))
            .unwrap();
        assert_eq!(check(&tx, &record, SERVICE), None);
        let result = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            || qualified_sccp_attempt_latency_ms(&*tx.world, &record, &SERVICE, height.get()),
        );
        assert!(
            matches!(result, Err(ExecutionAttemptError::Deferred(original)) if original.decode_refusal().is_some())
        );
    }
}
