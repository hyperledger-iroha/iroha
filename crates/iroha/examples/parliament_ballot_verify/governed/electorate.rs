//! Independent checks specific to the disposable candidate exercise. Only certified
//! inputs, their matching results and the positioned pass can advance these checks.

use std::collections::{BTreeMap, BTreeSet};

use eyre::{Result, bail, ensure, eyre};
use iroha::crypto::blake2::{Blake2b512, Digest as _};
use iroha::data_model::{
    ValidationFail,
    account::AccountId,
    block::execution_output::{ExecutionOutputV1, TransactionResultRef},
    governance::{
        anonymous_ballot::{
            AnonymousParliamentRosterRootPreimageV1, AnonymousParliamentTransitionV1 as Step,
            BallotBodyContextV1, BallotChoiceV1, BallotOutcomeV1, BodyDecisionModeV1,
            CredentialRegistrationV1, GovernanceBlockStartEventV1,
            GovernanceLifecycleItemV1 as Item, LifecycleAppliedV1, ParliamentBallotParametersV1,
            ParliamentLifecycleParametersV1, RegisterParliamentCredentialV1,
            RegistrationAuthorizationV1, SubmitAnonymousParliamentTransitionV1,
            checked_anonymous_body_instance_id_v1, digests,
        },
        types::{
            AssignmentId, BodyElectionAttemptId, BodyInstanceId, DeliberationPhaseV1,
            GovernanceAttemptId, ParliamentBody, ParliamentSeatAssignmentV1,
            parliament_quorum_seats_v1,
        },
    },
    isi::{
        SetParameter,
        error::InstructionExecutionError,
        governance::{ParliamentInvitationDecisionV1, RegisterCitizen, UnregisterCitizen},
    },
    parameter::{Parameter, RuntimeUpgradePolicyV1},
    prelude::Hash,
    sumeragi_finality::VerifiedSumeragiBlock,
    transaction::{Executable, TransactionEntrypoint, error::TransactionRejectionReason},
};
use iroha_parliament_ballot::{
    board::{BallotBoardV1, RegistrationLedgerErrorV1, RegistrationLedgerV1},
    registration::RegistrationErrorV1,
};

const CITIZENS: usize = 24;
const SEATS: usize = 3;
const FINDINGS: usize = 6;

// This rehearsal has just one runtime proposal. Neither exhaustion nor an
// economic draw lapse can precede its successful draw, seal and ballot.
fn rehearsal_item(
    receipt: &LifecycleAppliedV1,
    expected: GovernanceAttemptId,
    proposed: bool,
) -> Result<Item> {
    ensure!(
        proposed && receipt.governance_attempt_id == expected,
        "foreign or premature lifecycle item"
    );
    match receipt.item {
        Item::RejectExhausted { .. } | Item::LapseRequest { .. } => {
            bail!("terminal sortition refusal in the disposable runtime attempt")
        }
        Item::DrawGeneration { .. }
        | Item::StartQualification
        | Item::EndQualification
        | Item::AdvancePhase { .. }
        | Item::CloseInvitations { .. }
        | Item::ConcludeFinding { .. }
        | Item::CloseBallot { .. }
        | Item::OpenBallot { .. } => Ok(receipt.item),
    }
}

// The invalid proof is the first registrant's public draft with one flipped
// authorization bit. Another citizen then submits the exact first draft.
// Require both rejected signers to register successfully afterwards.
#[derive(Default)]
enum RegistrationStep {
    #[default]
    Forged,
    First(AssignmentId, Box<CredentialRegistrationV1>),
    Copied(Box<CredentialRegistrationV1>),
    Second(AssignmentId),
    Third,
    Complete,
}

struct Jury {
    ledger: RegistrationLedgerV1,
    seats: Vec<ParliamentSeatAssignmentV1>,
    next: RegistrationStep,
}

impl Jury {
    fn new(body: BallotBodyContextV1) -> Result<Self> {
        Ok(Self {
            ledger: RegistrationLedgerV1::new(body)?,
            seats: Vec::new(),
            next: RegistrationStep::Forged,
        })
    }

    fn register(
        &mut self,
        signer: &AccountId,
        input: &RegisterParliamentCredentialV1,
        result: TransactionResultRef<'_>,
    ) -> Result<()> {
        use RegistrationLedgerErrorV1::{DuplicateCommitment, Registration};
        use RegistrationStep as Next;

        let body = self.ledger.body_context();
        ensure!(
            input.governance_attempt_id == body.governance_attempt_id
                && input.election_attempt_id == body.election_attempt_id,
            "credential for another election"
        );
        let id = AssignmentId::derive_checked_v1(input.election_attempt_id, signer)?;
        let draft = &input.registration;
        let check = self.ledger.register(signer, id, draft);
        if let Err(error) = &check {
            let Some(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                InstructionExecutionError::InvariantViolation(message),
            ))) = result.as_ref().err().and_then(|reason| reason.baseline())
            else {
                bail!("missing certified credential rejection");
            };
            ensure!(
                !error.is_local()
                    && message.as_ref() == format!("anonymous Parliament step refused: {error}"),
                "credential rejection differs from independent verification"
            );
        } else {
            ensure!(result.is_ok(), "valid registration was rejected");
            self.seats.push(ParliamentSeatAssignmentV1 {
                assignment_id: id,
                member: signer.clone(),
            });
        }
        self.next = match (&self.next, check) {
            (Next::Forged, Err(Registration(RegistrationErrorV1::Rejected))) => {
                let mut expected = Box::new(draft.clone());
                let mut auth = expected.authorization.into_bytes();
                auth[0] ^= 1;
                expected.authorization = RegistrationAuthorizationV1::new(auth);
                Next::First(id, expected)
            }
            (Next::First(first, expected), Ok(_)) if *first == id && expected.as_ref() == draft => {
                Next::Copied(Box::new(draft.clone()))
            }
            (Next::Copied(first), Err(DuplicateCommitment)) if first.as_ref() == draft => {
                Next::Second(id)
            }
            (Next::Second(second), Ok(_)) if *second == id => Next::Third,
            (Next::Third, Ok(_)) => Next::Complete,
            _ => bail!("unexpected credential or refusal sequence"),
        };
        Ok(())
    }

    fn verify_seal(&self, board: &BallotBoardV1) -> Result<()> {
        ensure!(
            matches!(self.next, RegistrationStep::Complete) && self.seats.len() == SEATS,
            "missing successful or refused credential registration"
        );
        let ids: Vec<_> = self.seats.iter().map(|s| s.assignment_id).collect();
        let roster = self.ledger.seal(&ids)?;
        let record = board.closure().ok_or_else(|| eyre!("missing closure"))?;
        ensure!(
            roster.list() == &board.context().context().sealed_list()?
                && roster.list_digest() == board.context().list_digest()
                && roster.registration_mapping_digest() == &record.registration_mapping_digest
                && roster.roster_root(&self.seats)? == *board.roster_root(),
            "sealed list, registration mapping or roster differs from signed registrations"
        );
        Ok(())
    }
}

#[derive(Default)]
struct Finding {
    seats: Vec<ParliamentSeatAssignmentV1>,
    instance: Option<BodyInstanceId>,
    deadline: Option<u64>,
    signers: BTreeSet<AccountId>,
    concluded: bool,
}

impl Finding {
    fn seal(&mut self, election: BodyElectionAttemptId) -> Result<()> {
        ensure!(
            self.instance.is_none() && self.seats.len() == SEATS,
            "missing or repeated public roster"
        );
        self.seats.sort_unstable_by_key(|seat| seat.assignment_id);
        let root = digests::anonymous_roster_root_v1(&AnonymousParliamentRosterRootPreimageV1 {
            election_attempt_id: election,
            assignments: self.seats.clone(),
            anonymous_ballot: None,
        })?;
        self.instance = Some(checked_anonymous_body_instance_id_v1(election, &root)?);
        Ok(())
    }

    fn endorse(&mut self, signer: &AccountId, now: u64) -> Result<()> {
        ensure!(
            !self.concluded
                && self.deadline.is_some_and(|deadline| now < deadline)
                && self.seats.iter().any(|seat| &seat.member == signer)
                && self.signers.insert(signer.clone()),
            "unseated, repeated or out-of-window endorsement"
        );
        Ok(())
    }

    fn conclude(&mut self, instance: BodyInstanceId) -> Result<()> {
        let quorum = parliament_quorum_seats_v1(self.seats.len().try_into()?);
        ensure!(
            self.instance == Some(instance)
                && !self.concluded
                && self.signers.len() == usize::try_from(quorum)?,
            "public conclusion lacks its exact signed quorum"
        );
        self.concluded = true;
        Ok(())
    }
}

pub(super) struct Electorate<'a> {
    board: &'a BallotBoardV1,
    citizens: BTreeSet<AccountId>,
    invited: BTreeMap<AccountId, ParliamentBody>,
    requested: Option<u64>,
    invitation_end: Option<u64>,
    jury: Jury,
    sealed: bool,
    public: BTreeMap<ParliamentBody, Finding>,
    casts: usize,
}

impl<'a> Electorate<'a> {
    pub(super) fn new(board: &'a BallotBoardV1) -> Result<Self> {
        let body = *board.context().body_context();
        let policy = board.context().policy();
        let public: BTreeMap<_, _> = policy
            .required_bodies
            .iter()
            .filter(|row| row.decision_mode == BodyDecisionModeV1::PublicFinding)
            .map(|row| (row.body, Finding::default()))
            .collect();
        ensure!(
            body.body_role == ParliamentBody::PolicyJury
                && body.election_attempt_id
                    == BodyElectionAttemptId::derive_checked_v1(
                        body.governance_attempt_id,
                        body.body_role,
                        0,
                    )?
                && public.len() == FINDINGS
                && policy
                    .required_bodies
                    .iter()
                    .all(|row| row.target_seats == 3 && row.alternate_cap == 0)
                && policy.sortition_policy.pulse_cadence_blocks == 8
                && policy.lifecycle_policy.invitation_window_ms == 600_000
                && policy.lifecycle_policy.public_finding_window_ms == 300_000
                && policy.binding.stamp_difficulty_bits == 28
                && policy.binding.casting_window_ms == 1_800_000,
            "wrong disposable jury, cadence, stamp or windows"
        );
        Ok(Self {
            board,
            citizens: BTreeSet::new(),
            invited: BTreeMap::new(),
            requested: None,
            invitation_end: None,
            jury: Jury::new(body)?,
            sealed: false,
            public,
            casts: 0,
        })
    }

    pub(super) fn ready(&self) -> bool {
        self.citizens.len() == CITIZENS
    }

    // The disposable fixture has 21 primary invitations for 24 citizens, no
    // alternates and cap one. In this case the general allocator always takes
    // the first three free candidates per body. Rank independently of Core.
    fn draw(&self, slot: u64, output: [u8; 32]) -> Result<BTreeMap<AccountId, ParliamentBody>> {
        ensure!(self.ready(), "incomplete electorate at draw");
        let context = self.board.context();
        let mut invited = BTreeMap::new();
        for row in &context.policy().required_bodies {
            let role = match row.body {
                ParliamentBody::RulesCommittee => "rules",
                ParliamentBody::AgendaCouncil => "agenda",
                ParliamentBody::InterestPanel => "interest",
                ParliamentBody::ReviewPanel => "review",
                ParliamentBody::CoordinationCouncil => "coordination",
                ParliamentBody::OversightCommittee => "oversight",
                ParliamentBody::PolicyJury => "policy_jury",
                ParliamentBody::ConfirmationJury => continue,
                _ => bail!("unexpected specialist body for the disposable proposal"),
            };
            let seed = Blake2b512::new()
                .chain_update(format!("gov:parliament:body:{role}:v1").as_bytes())
                .chain_update(context.network_id().as_bytes())
                .chain_update(slot.to_be_bytes())
                .chain_update(output)
                .finalize();
            let prefix = Blake2b512::new()
                .chain_update(format!("iroha:beacon-sortition:v1:parliament:{role}|").as_bytes())
                .chain_update(seed);
            let mut ranking = Vec::with_capacity(CITIZENS);
            for citizen in &self.citizens {
                let mut bytes = Vec::new();
                norito::codec::encode_adaptive_into(citizen, &mut bytes)?;
                let digest = prefix.clone().chain_update(bytes).finalize();
                let rank: [u8; 32] = digest[..32].try_into()?;
                ranking.push((std::cmp::Reverse(rank), citizen));
            }
            ranking.sort_unstable();
            let mut taken = 0;
            for (_, citizen) in ranking {
                if let std::collections::btree_map::Entry::Vacant(seat) =
                    invited.entry(citizen.clone())
                {
                    seat.insert(row.body);
                    taken += 1;
                    if taken == SEATS {
                        break;
                    }
                }
            }
            ensure!(taken == SEATS, "incomplete disposable draw");
        }
        ensure!(invited.len() == (FINDINGS + 1) * SEATS, "wrong draw size");
        Ok(invited)
    }

    fn item(&mut self, item: Item, now: u64, height: u64, pulse: Option<[u8; 32]>) -> Result<()> {
        let attempt = self.board.context().body_context().governance_attempt_id;
        let policy = self.board.context().policy();
        match item {
            Item::DrawGeneration { slot } => {
                let sortition = &policy.sortition_policy;
                let earliest = self
                    .requested
                    .and_then(|h| h.checked_add(sortition.pulse_delay_blocks))
                    .ok_or_else(|| eyre!("missing or overflowing sortition request"))?;
                let cadence = sortition.pulse_cadence_blocks;
                let expected = earliest.checked_add(cadence - 1 - earliest % cadence);
                ensure!(
                    expected == Some(slot) && slot == height && self.invitation_end.is_none(),
                    "draw did not use the requested native pulse"
                );
                self.invited =
                    self.draw(slot, pulse.ok_or_else(|| eyre!("missing native pulse"))?)?;
                self.invitation_end = Some(
                    now.checked_add(policy.lifecycle_policy.invitation_window_ms)
                        .ok_or_else(|| eyre!("invitation deadline overflow"))?,
                );
            }
            Item::CloseInvitations { body, election } => {
                ensure!(
                    self.invitation_end.is_some_and(|deadline| now >= deadline)
                        && BodyElectionAttemptId::derive_checked_v1(attempt, body, 0)? == election,
                    "foreign or early invitation close"
                );
                if body == ParliamentBody::PolicyJury {
                    ensure!(!self.sealed, "repeated jury close");
                    self.jury.verify_seal(self.board)?;
                    self.sealed = true;
                } else {
                    self.public
                        .get_mut(&body)
                        .ok_or_else(|| eyre!("unknown public body"))?
                        .seal(election)?;
                }
            }
            Item::AdvancePhase {
                body,
                phase: DeliberationPhaseV1::Deliberation,
            } if body != ParliamentBody::PolicyJury => {
                let finding = self
                    .public
                    .get_mut(&body)
                    .ok_or_else(|| eyre!("unknown finding"))?;
                ensure!(
                    finding.instance.is_some() && finding.deadline.is_none(),
                    "missing seal or repeated Reflection"
                );
                finding.deadline = Some(
                    now.checked_add(policy.lifecycle_policy.public_finding_window_ms)
                        .ok_or_else(|| eyre!("finding deadline overflow"))?,
                );
            }
            Item::ConcludeFinding { body, instance } => {
                self.public
                    .get_mut(&body)
                    .ok_or_else(|| eyre!("unknown conclusion"))?
                    .conclude(instance)?;
            }
            Item::OpenBallot { .. } => ensure!(
                self.sealed && self.public.values().all(|finding| finding.concluded),
                "opening precedes the seal or public findings"
            ),
            _ => {}
        }
        Ok(())
    }

    fn transition(
        &mut self,
        signer: &AccountId,
        input: &SubmitAnonymousParliamentTransitionV1,
        height: u64,
        now: u64,
    ) -> Result<()> {
        let attempt = self.board.context().body_context().governance_attempt_id;
        ensure!(input.governance_attempt_id == attempt, "foreign transition");
        match &input.transition {
            Step::RegisterInitialSortition => {
                ensure!(self.requested.replace(height).is_none(), "second sortition");
            }
            Step::RecordInvitationResponse(response) => {
                let election = BodyElectionAttemptId::derive_checked_v1(attempt, response.body, 0)?;
                let finding = self
                    .public
                    .get_mut(&response.body)
                    .ok_or_else(|| eyre!("unknown public invitation"))?;
                ensure!(
                    response.decision == ParliamentInvitationDecisionV1::Accept
                        && response.election_attempt_id == election
                        && self.invitation_end.is_some_and(|end| now < end)
                        && finding.seats.len() < SEATS
                        && self.invited.remove(signer) == Some(response.body),
                    "foreign, late or repeated invitation acceptance"
                );
                finding.seats.push(ParliamentSeatAssignmentV1 {
                    assignment_id: AssignmentId::derive_checked_v1(election, signer)?,
                    member: signer.clone(),
                });
            }
            Step::EndorsePublicFinding(endorsement) => {
                let instance = endorsement.body_instance_id;
                let expected: [u8; 32] = Hash::new(norito::encode_canonical(&(
                    attempt,
                    instance,
                    "four-peer public finding",
                ))?)
                .into();
                ensure!(
                    endorsement.result_root == expected,
                    "wrong public finding root"
                );
                self.public
                    .values_mut()
                    .find(|body| body.instance == Some(instance))
                    .ok_or_else(|| eyre!("unknown finding instance"))?
                    .endorse(signer, now)?;
            }
            _ => bail!("unexpected transition in the disposable exercise"),
        }
        Ok(())
    }

    pub(super) fn observe(
        &mut self,
        verified: &VerifiedSumeragiBlock,
        proposed: bool,
    ) -> Result<()> {
        let block = verified.block();
        let height = verified.height();
        let now = u64::try_from(verified.header().creation_time().as_millis())?;
        let context = self.board.context();
        // Both the pulse height and the governance epoch argument are the
        // requested native slot, as checked by the positioned draw below.
        let pulse = verified
            .commitment()
            .beacon
            .as_ref()
            .filter(|p| p.height == height && &p.network_id == context.network_id())
            .map(|p| {
                *Hash::new_from_chunks(&[
                    b"iroha.global-threshold-beacon.governance-seed.v1\0",
                    p.network_id.as_bytes(),
                    &p.session_id,
                    &p.pulse_id,
                    &p.seed,
                    &height.to_be_bytes(),
                    &height.to_be_bytes(),
                ])
                .as_ref()
            });
        for output in block.execution_outputs() {
            let ExecutionOutputV1::GovernanceBlockStart(row) = output else {
                break;
            };
            row.validate()?;
            ensure!(
                row.anchor.height() == height && row.anchor.timestamp_ms() == now,
                "governance event differs from its certified block"
            );
            if let GovernanceBlockStartEventV1::LifecycleApplied(applied) = &row.event {
                let expected = context.body_context().governance_attempt_id;
                let item = rehearsal_item(applied, expected, proposed)?;
                self.item(item, now, height, pulse)?;
            }
        }
        for (index, input) in block.network_entrypoints().enumerate() {
            if let TransactionEntrypoint::AnonymousBallot(carrier) = input {
                let entries = self.board.entries();
                let expected = match self.casts {
                    0 | 1 => entries.get(self.casts).filter(|entry| {
                        entry.height == height && usize::try_from(entry.input_index) == Ok(index)
                    }),
                    2 => entries
                        .first()
                        .filter(|_| entries.get(1).is_some_and(|e| height > e.height)),
                    _ => None,
                };
                let digest = digests::envelope_digest_v1(carrier.as_bytes())?;
                ensure!(
                    expected.is_some_and(|entry| entry.envelope_digest == digest),
                    "unexpected cast position or duplicate carrier"
                );
                self.casts += 1;
                continue;
            }
            let TransactionEntrypoint::External(tx) = input else {
                continue;
            };
            let Executable::Instructions(ops) = tx.instructions() else {
                continue;
            };
            for op in ops.iter() {
                let op = op.as_any();
                if let Some(set) = op.downcast_ref::<SetParameter>()
                    && let Parameter::Custom(value) = set.inner()
                {
                    ensure!(
                        value.id() != RuntimeUpgradePolicyV1::parameter_id()
                            && value.id() != ParliamentLifecycleParametersV1::parameter_id()
                            && value.id() != ParliamentBallotParametersV1::parameter_id(),
                        "notice, lifecycle or ballot policy changed during rehearsal"
                    );
                }
                ensure!(
                    !op.is::<UnregisterCitizen>(),
                    "citizen withdrawal during rehearsal"
                );
                if !op.is::<RegisterCitizen>()
                    && !op.is::<SubmitAnonymousParliamentTransitionV1>()
                    && !op.is::<RegisterParliamentCredentialV1>()
                {
                    continue;
                }
                tx.verify_signature()?;
                ensure!(
                    ops.len() == 1 && tx.network_id() == Some(context.network_id()),
                    "expected one signed instruction of this network"
                );
                let signer = tx.authority();
                let result = block
                    .network_execution_output_at(index.try_into()?)
                    .ok_or_else(|| eyre!("missing signed input result"))?
                    .1
                    .result();
                if let Some(citizen) = op.downcast_ref::<RegisterCitizen>() {
                    ensure!(
                        !proposed
                            && result.is_ok()
                            && signer == &citizen.owner
                            && citizen.amount
                                >= context.policy().sortition_policy.minimum_citizenship_bond
                            && self.citizens.len() < CITIZENS
                            && self.citizens.insert(signer.clone()),
                        "invalid, late or repeated citizenship"
                    );
                } else if let Some(step) =
                    op.downcast_ref::<SubmitAnonymousParliamentTransitionV1>()
                {
                    ensure!(proposed && result.is_ok(), "missing proposal or transition");
                    self.transition(signer, step, height, now)?;
                } else if let Some(reg) = op.downcast_ref::<RegisterParliamentCredentialV1>() {
                    ensure!(
                        self.invited.get(signer) == Some(&ParliamentBody::PolicyJury)
                            && self.invitation_end.is_some_and(|end| now < end),
                        "credential outside its invitation or electorate"
                    );
                    self.jury.register(signer, reg, result)?;
                    if result.is_ok() {
                        self.invited.remove(signer);
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<()> {
        let [first, second] = self.board.entries() else {
            bail!("expected two accepted ballots");
        };
        let closure = self
            .board
            .closure()
            .ok_or_else(|| eyre!("missing closure"))?;
        ensure!(
            self.ready()
                && self.invited.is_empty()
                && self.sealed
                && self.public.values().all(|finding| finding.concluded)
                && matches!(self.casts, 2 | 3)
                && first.vote == BallotChoiceV1::Aye
                && second.vote == BallotChoiceV1::Nay
                && first.nullifier != second.nullifier
                && first.height > closure.casting_clock_height
                && first.height < second.height
                && second.height < closure.closure_anchor.height
                && closure.outcome == BallotOutcomeV1::NoQuorum,
            "incomplete or inconsistent disposable electorate and tally"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::{
        governance::{
            GovernanceAnchorV1,
            anonymous_ballot::{
                Digest512, ParliamentBallotPurposeV1, ParliamentCandidateTestingPolicyV1,
            },
            types::{GovernanceAttemptStatusV1, GovernanceStageV1, ProposalContentId},
        },
        testing::native_finality::NativeFinalityFixture,
        transaction::TransactionResult,
    };
    use iroha_parliament_ballot::{
        board::BoardSealFactsV1,
        wallet::{CredentialHandleV1, prepare_registration_v1},
    };

    fn member() -> AccountId {
        AccountId::new(iroha::crypto::KeyPair::random().public_key().clone())
    }

    #[test]
    fn the_runtime_rehearsal_refuses_exhaustion_and_economic_lapse_without_a_board() {
        let attempt = GovernanceAttemptId::new([1; 32]);
        let body = ParliamentBody::PolicyJury;
        let mut receipt = LifecycleAppliedV1 {
            governance_attempt_id: attempt,
            item: Item::DrawGeneration { slot: 7 },
            status: GovernanceAttemptStatusV1::Active,
            stage: GovernanceStageV1::default(),
            attempt_state_digest: Digest512::new([2; 64]),
            board: None,
        };
        assert_eq!(
            rehearsal_item(&receipt, attempt, true).unwrap(),
            receipt.item
        );
        assert!(rehearsal_item(&receipt, attempt, false).is_err());
        let foreign = GovernanceAttemptId::new([3; 32]);
        assert!(rehearsal_item(&receipt, foreign, true).is_err());
        receipt.status = GovernanceAttemptStatusV1::Rejected;
        for item in [
            Item::RejectExhausted { slot: 7 },
            Item::LapseRequest { body },
        ] {
            receipt.item = item;
            assert_eq!(
                rehearsal_item(&receipt, attempt, true)
                    .unwrap_err()
                    .to_string(),
                "terminal sortition refusal in the disposable runtime attempt"
            );
            assert_eq!(
                rehearsal_item(&receipt, foreign, true)
                    .unwrap_err()
                    .to_string(),
                "foreign or premature lifecycle item"
            );
        }
    }

    #[test]
    fn a_finding_needs_the_matching_seal_and_two_distinct_timely_seats() -> Result<()> {
        let election = BodyElectionAttemptId::new([8; 32]);
        let members = [member(), member(), member()];
        let mut finding = Finding::default();
        assert!(finding.seal(election).is_err());
        for account in &members {
            finding.seats.push(ParliamentSeatAssignmentV1 {
                assignment_id: AssignmentId::derive_checked_v1(election, account)?,
                member: account.clone(),
            });
        }
        finding.seal(election)?;
        assert!(finding.seal(election).is_err());
        let instance = finding.instance.unwrap();
        assert!(finding.endorse(&members[0], 1).is_err());
        finding.deadline = Some(10);
        assert!(finding.endorse(&member(), 1).is_err());
        assert!(finding.endorse(&members[0], 10).is_err());
        finding.endorse(&members[0], 1)?;
        assert!(finding.endorse(&members[0], 2).is_err());
        assert!(finding.conclude(instance).is_err());
        finding.endorse(&members[1], 9)?;
        assert!(finding.conclude(BodyInstanceId::new([1; 32])).is_err());
        finding.conclude(instance)?;
        assert!(finding.conclude(instance).is_err());
        assert!(finding.endorse(&members[2], 9).is_err());
        Ok(())
    }

    #[test]
    fn the_signed_registration_sequence_must_derive_the_seal_after_the_native_draw() -> Result<()> {
        let mut body: BallotBodyContextV1 = norito::decode_canonical(include_bytes!(
            "../../../../../fixtures/governance/anonymous_ballot_http_v1/body.nrt"
        ))?;
        body.election_attempt_id = BodyElectionAttemptId::derive_checked_v1(
            body.governance_attempt_id,
            body.body_role,
            0,
        )?;
        let draft = |signer: &AccountId| -> Result<_> {
            Ok(RegisterParliamentCredentialV1 {
                governance_attempt_id: body.governance_attempt_id,
                election_attempt_id: body.election_attempt_id,
                registration: prepare_registration_v1(
                    &CredentialHandleV1::generate_v1(body)?,
                    signer,
                    &AssignmentId::derive_checked_v1(body.election_attempt_id, signer)?,
                )?,
            })
        };
        let rejected = |reason: &str| {
            TransactionResult::new(Err(TransactionRejectionReason::Validation(
                ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
                    format!("anonymous Parliament step refused: {reason}").into(),
                )),
            )))
        };
        let ok = TransactionResult::new(Ok(Vec::new()));
        let [one, two, three] = [member(), member(), member()];
        let first = draft(&one)?;
        let mut forged = first.clone();
        let mut auth = forged.registration.authorization.into_bytes();
        auth[0] ^= 1;
        forged.registration.authorization = RegistrationAuthorizationV1::new(auth);
        let invalid = rejected("the registration proof is rejected");
        let duplicate =
            rejected("the commitment is already registered for a seat of this election attempt");
        let mut jury = Jury::new(body)?;
        assert!(jury.register(&one, &forged, (&ok).into()).is_err());
        assert!(jury.register(&one, &forged, (&duplicate).into()).is_err());
        jury.register(&one, &forged, (&invalid).into())?;
        assert!(jury.ledger.is_empty());
        jury.register(&one, &first, (&ok).into())?;
        jury.register(&two, &first, (&duplicate).into())?;
        assert_eq!(jury.ledger.len(), 1);
        jury.register(&two, &draft(&two)?, (&ok).into())?;
        jury.register(&three, &draft(&three)?, (&ok).into())?;

        let mut lifecycle = ParliamentLifecycleParametersV1::default();
        for row in &mut lifecycle.body_sizes {
            row.target_seats = 3;
            row.alternate_cap = 0;
        }
        lifecycle.lifecycle.invitation_window_ms = 600_000;
        lifecycle.lifecycle.public_finding_window_ms = 300_000;
        let ballot = ParliamentBallotParametersV1 {
            vote_notice_ms: 0,
            casting_window_ms: 1_800_000,
            max_nonterminal_attempts: 1,
            ..Default::default()
        };
        let policy = super::super::rehearsal_policy(&lifecycle, &ballot)?;
        let ids: Vec<_> = jury.seats.iter().map(|s| s.assignment_id).collect();
        let seal = jury.ledger.seal(&ids)?;
        let roster_root = seal.roster_root(&jury.seats)?;
        let mut board = BallotBoardV1::sealed(
            &seal,
            BoardSealFactsV1 {
                purpose: ParliamentBallotPurposeV1::CandidateTesting(
                    ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
                ),
                proposal_digest: Digest512::new([3; 64]),
                proposal_content_id: ProposalContentId::new([5; 32]),
                body_instance_id: checked_anonymous_body_instance_id_v1(
                    body.election_attempt_id,
                    &roster_root,
                )?,
                roster_root,
                sealed_timestamp_ms: 1_000_000,
                policy,
            },
        )?;
        assert!(jury.verify_seal(&board).is_err());
        board.schedule_opening(1_000_001)?;
        board.open(GovernanceAnchorV1 {
            height: 100,
            position: 0,
            timestamp_ms: 1_000_002,
        })?;
        let clock = board.establish_casting_clock(101, 1_000_003)?;
        board.close(GovernanceAnchorV1 {
            height: 102,
            position: 0,
            timestamp_ms: clock.closing_ms,
        })?;
        jury.verify_seal(&board)?;
        let mut electorate = Electorate::new(&board)?;
        let native = NativeFinalityFixture::new();
        let mut verifier = crate::pinned_genesis(
            &native.network_id(),
            native.chain_id(),
            native.genesis_proof(),
        )?;
        electorate.observe(&verifier.verify(native.latest())?, false)?;
        assert!(!electorate.ready());
        let request = SubmitAnonymousParliamentTransitionV1 {
            governance_attempt_id: body.governance_attempt_id,
            transition: Step::RegisterInitialSortition,
        };
        electorate.transition(&one, &request, 7, 0)?;
        assert!(electorate.transition(&one, &request, 7, 0).is_err());
        let earliest = 7 + board.context().policy().sortition_policy.pulse_delay_blocks;
        let slot = earliest + 7 - earliest % 8;
        let draw = Item::DrawGeneration { slot };
        assert!(electorate.item(draw, 1, slot, None).is_err());
        assert!(electorate.draw(slot, [3; 32]).is_err());
        electorate.citizens = (0..CITIZENS).map(|_| member()).collect();
        electorate.item(draw, 1, slot, Some([3; 32]))?;
        assert!(electorate.item(draw, 1, slot, Some([3; 32])).is_err());
        assert_eq!(electorate.invited, electorate.draw(slot, [3; 32])?);
        assert_ne!(electorate.invited, electorate.draw(slot, [4; 32])?);
        assert_eq!(electorate.invited.len(), 21);
        electorate.jury = jury;
        let close = Item::CloseInvitations {
            body: body.body_role,
            election: body.election_attempt_id,
        };
        assert!(electorate.item(close, 600_000, slot + 1, None).is_err());
        electorate.item(close, 600_001, slot + 1, None)?;
        assert!(electorate.finish().is_err());
        Ok(())
    }
}
