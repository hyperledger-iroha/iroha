//! Carry one validation-fee proposal through all nine Parliament bodies to enactment.
//!
//! The node publishes which transitions its reducer accepts next. This driver submits those,
//! plus the actions only a seated member can sign, and casts the Policy Jury's hidden ballot.
//! Nothing here reaches into a node: every effect is an ordinary paid transaction.

use super::*;
use iroha::data_model::{
    governance::types::{
        BallotAttemptId, BallotAttemptStatusV1, BodyInstanceStatusV1, DeliberationPhaseV1,
        GovernanceAttemptStatusV1, GovernanceCertificateV1, ParliamentBody, ProposalKind,
        parliament_ballot_participant_hash_v1, parliament_quorum_seats_v1,
    },
    isi::governance::{
        CreateParliamentGovernanceAttemptV1, ParliamentEndorsePublicFindingV1,
        ParliamentFinalizeOpenedBallotV1, ParliamentFreezeTimedOvnCorpusV1,
        ParliamentInvitationDecisionV1, ParliamentLifecycleTransitionV1,
        ParliamentRecordInvitationResponseV1, ParliamentRegisterBallotParticipantV1,
        ParliamentTleFinalReleaseSignatureV1, SubmitParliamentLifecycleTransitionV1,
    },
};
use iroha_core::governance::parliament::{
    ParliamentAttemptStateV1, ParliamentBallotStateV1, ParliamentBodyStateV1,
};
use iroha_core_timed_ovn::evidence::{
    PreparedTimedOvnAttemptV1, TimedOvnLifecycleStateV1, TimedOvnSessionPublicV1,
    timed_ovn_parameter_hash_v1,
};
use iroha_crypto::timed_ovn::{TimedOvnChoiceV1, TimedOvnRegistrationSecretV1};
use rand::rngs::SysRng;

/// Blocks one proposal may use. Two sortition or release slots can each cost a full epoch,
/// and nine sequential bodies need under two more.
const MAX_BLOCKS: u64 = EPOCH * 6;
const FINDING_DOMAIN: &[u8] = b"iroha.integration.validation-fee-finding.v1\0";

/// One proposal whose certified effect every validator applied.
#[derive(Clone, Debug)]
pub struct Enactment {
    /// Exact governance attempt.
    pub attempt: GovernanceAttemptId,
    /// Certificate produced by the nine bodies.
    pub certificate: GovernanceCertificateV1,
}

/// Signed evidence of the jurors' hidden ballot, kept until its release.
struct Ballot {
    id: BallotAttemptId,
    session: TimedOvnSessionPublicV1,
    opened_height: u64,
    release_height: u64,
    secrets: BTreeMap<[u8; 32], TimedOvnRegistrationSecretV1>,
    records: BTreeMap<[u8; 32], Vec<u8>>,
    prepared: Option<PreparedTimedOvnAttemptV1>,
}

impl Ballot {
    fn open(
        network_id: NetworkId,
        attempt: &ParliamentAttemptStateV1,
        ballot: &ParliamentBallotStateV1,
        body: &ParliamentBodyStateV1,
        key: &ReleaseKey,
    ) -> Result<Self> {
        let state = key.session().public_state();
        ensure!(
            ballot.tle_key_session_id() == Some(state.key_session_id),
            "the ballot must bind the key this proposal installed"
        );
        let id = ballot.attempt().id;
        let session = TimedOvnSessionPublicV1 {
            network_id: *network_id.as_bytes(),
            proposal_content_id: *attempt.proposal_content_id().as_bytes(),
            governance_attempt_id: *attempt.attempt().id.as_bytes(),
            body_instance_id: *body.instance().id.as_bytes(),
            ballot_attempt_id: *id.as_bytes(),
            parameter_hash: timed_ovn_parameter_hash_v1(),
            tle_key_session_id: state.key_session_id,
            tle_key_transcript_hash: state.transcript_hash,
            tle_master_public_key: *key.session().master_public_key().as_bytes(),
        };
        let registration = session.rebuild(key.session())?;
        let mut secrets = BTreeMap::new();
        let mut records = BTreeMap::new();
        for seat in body.assignments() {
            let hash = parliament_ballot_participant_hash_v1(id, &seat.member);
            let (secret, record) =
                TimedOvnRegistrationSecretV1::generate_with_rng(&registration, hash, &mut SysRng)?;
            secrets.insert(hash, secret);
            records.insert(hash, record.to_bytes());
        }
        Ok(Self {
            id,
            session,
            opened_height: ballot.registered_at_height(),
            release_height: ballot
                .release_height()
                .ok_or_else(|| eyre!("registered ballot has no release height"))?,
            secrets,
            records,
            prepared: None,
        })
    }

    fn registrations(
        &self,
        body: &ParliamentBodyStateV1,
    ) -> Result<Vec<(AccountId, ParliamentLifecycleTransitionV1)>> {
        body.assignments()
            .iter()
            .map(|seat| {
                let hash = parliament_ballot_participant_hash_v1(self.id, &seat.member);
                let record = self
                    .records
                    .get(&hash)
                    .ok_or_else(|| eyre!("a seated juror has no registration"))?;
                Ok((
                    seat.member.clone(),
                    ParliamentLifecycleTransitionV1::RegisterBallotParticipant(
                        ParliamentRegisterBallotParticipantV1 {
                            ballot_attempt_id: self.id,
                            registration_record: record.clone(),
                        },
                    ),
                ))
            })
            .collect()
    }

    /// Replay the published lifecycle locally, then mask one approving vote per survivor.
    fn cast(&mut self, key: &ReleaseKey) -> Result<Vec<Vec<u8>>> {
        let tle = key.session();
        let mut lifecycle = TimedOvnLifecycleStateV1::open_registration(
            self.session,
            self.opened_height,
            self.release_height,
            tle,
        )?;
        for (hash, record) in &self.records {
            lifecycle = lifecycle.register_participant(*hash, record.clone(), tle)?;
        }
        let frozen = lifecycle.close_registration(tle)?.freeze_survivors(tle)?;
        let release = *frozen
            .release_identity_public()
            .ok_or_else(|| eyre!("frozen survivors have no release identity"))?;
        let survivors = self.records.keys().copied().collect::<Vec<_>>();
        let prepared = PreparedTimedOvnAttemptV1::from_records(
            self.session,
            frozen.registration_records(),
            &survivors,
            release,
            tle,
        )?;
        let corpus = survivors
            .iter()
            .map(|hash| {
                let secret = self
                    .secrets
                    .remove(hash)
                    .ok_or_else(|| eyre!("a surviving juror already used its ballot secret"))?;
                Ok(secret
                    .cast_ballot_with_rng(
                        prepared.survivor_roster(),
                        TimedOvnChoiceV1::Aye,
                        &mut SysRng,
                    )?
                    .to_bytes())
            })
            .collect::<Result<Vec<_>>>()?;
        // The node repeats this admission; a local refusal explains itself better.
        frozen.seal_ballots(corpus.clone(), tle)?;
        self.prepared = Some(prepared);
        Ok(corpus)
    }

    fn open_tally(
        &self,
        key: &ReleaseKey,
        finalized_height: u64,
    ) -> Result<ParliamentLifecycleTransitionV1> {
        let identity = self
            .prepared
            .as_ref()
            .ok_or_else(|| eyre!("the ballot opened without this driver's corpus"))?
            .release_identity();
        let release = key.release(identity, finalized_height)?;
        Ok(ParliamentLifecycleTransitionV1::FinalizeOpenedBallot(
            ParliamentFinalizeOpenedBallotV1 {
                ballot_attempt_id: self.id,
                final_release: ParliamentTleFinalReleaseSignatureV1 {
                    key_session_id: release.key_session_id,
                    identity_digest: release.identity_digest,
                    signature: release.signature,
                },
            },
        ))
    }
}

fn transition(
    attempt: GovernanceAttemptId,
    transition: ParliamentLifecycleTransitionV1,
) -> InstructionBox {
    SubmitParliamentLifecycleTransitionV1 {
        governance_attempt_id: attempt,
        transition,
    }
    .into()
}

/// Invitations that seated citizens have not answered, grouped by their signer.
fn unanswered_invitations(
    state: &ParliamentAttemptStateV1,
    next_height: u64,
) -> BTreeMap<AccountId, Vec<InstructionBox>> {
    let id = state.attempt().id;
    let mut answers = BTreeMap::<_, Vec<_>>::new();
    for required in state.required_bodies() {
        let election_id = BodyElectionAttemptId::derive_v1(id, required.body, 0);
        let Some(election) = state.election(&election_id) else {
            continue;
        };
        if state.sealed_body_for_role(required.body).is_some()
            || election
                .invitation_close_height()
                .is_none_or(|close| next_height > close)
        {
            continue;
        }
        for seat in election.primary_assignments() {
            if election
                .accepted_assignments()
                .contains(&seat.assignment_id)
                || election
                    .declined_assignments()
                    .contains(&seat.assignment_id)
            {
                continue;
            }
            answers
                .entry(seat.member.clone())
                .or_default()
                .push(transition(
                    id,
                    ParliamentLifecycleTransitionV1::RecordInvitationResponse(
                        ParliamentRecordInvitationResponseV1 {
                            election_attempt_id: election_id,
                            body: required.body,
                            decision: ParliamentInvitationDecisionV1::Accept,
                        },
                    ),
                ));
        }
    }
    answers
}

/// Endorsements still needed by the bodies that finished deliberating.
fn missing_endorsements(
    state: &ParliamentAttemptStateV1,
) -> Result<BTreeMap<AccountId, Vec<InstructionBox>>> {
    let mut endorsements = BTreeMap::<_, Vec<_>>::new();
    for required in state.required_bodies() {
        let Some(body) = state.sealed_body_for_role(required.body) else {
            continue;
        };
        let instance = body.instance();
        if required.body == ParliamentBody::PolicyJury
            || instance.status
                != BodyInstanceStatusV1::Deliberating(DeliberationPhaseV1::Reflection)
            || body.public_finding_opened_at_height().is_none()
        {
            continue;
        }
        let quorum = usize::try_from(parliament_quorum_seats_v1(instance.original_seats))?;
        let missing = quorum.saturating_sub(body.public_finding_endorsements().len());
        let root: [u8; 32] = Hash::new_from_chunks(&[
            FINDING_DOMAIN,
            state.proposal_content_id().as_bytes(),
            instance.id.as_bytes(),
        ])
        .into();
        for seat in body
            .assignments()
            .iter()
            .filter(|seat| {
                !body
                    .public_finding_endorsements()
                    .contains_key(&seat.assignment_id)
                    && !body.excluded_assignments().contains(&seat.assignment_id)
            })
            .take(missing)
        {
            endorsements
                .entry(seat.member.clone())
                .or_default()
                .push(transition(
                    state.attempt().id,
                    ParliamentLifecycleTransitionV1::EndorsePublicFinding(
                        ParliamentEndorsePublicFindingV1 {
                            body_instance_id: instance.id,
                            result_root: root,
                        },
                    ),
                ));
        }
    }
    Ok(endorsements)
}

/// The latest height that can still precede every scheduled beacon slot of this attempt.
fn next_beacon_slot(state: &ParliamentAttemptStateV1, height: u64) -> Option<u64> {
    let id = state.attempt().id;
    let sortition = state.required_bodies().iter().filter_map(|required| {
        let election = state.election(&BodyElectionAttemptId::derive_v1(id, required.body, 0))?;
        election
            .pulse_id()
            .is_none()
            .then_some(election.attempt().request.pulse_height)
    });
    let release = state
        .sealed_body_for_role(ParliamentBody::PolicyJury)
        .and_then(|jury| state.active_ballot_for_body(&jury.instance().id))
        .filter(|ballot| ballot.attempt().status == BallotAttemptStatusV1::AwaitingRelease)
        .and_then(ParliamentBallotStateV1::release_height);
    sortition.chain(release).filter(|slot| *slot > height).min()
}

/// Install a fresh release key at the next block and return it.
async fn install_release_key(ledger: &Ledger<'_>) -> Result<ReleaseKey> {
    let network_id = ledger.network.network_id();
    let committee = ledger.committee().await?;
    let key = ReleaseKey::generate(network_id, &committee)?;
    let effective_height = ledger.height().await? + 1;
    let install = key.installation(
        network_id,
        &committee,
        &ledger.committee_keys(&committee)?,
        ledger.active_release_key.get(),
        effective_height,
    )?;
    ledger.submit(&ledger.admin, [install]).await?;
    ledger.active_release_key.set(Some(key.id()));
    Ok(key)
}

/// Submit the member-only step the ballot is waiting for, if there is one.
async fn advance_ballot(
    ledger: &Ledger<'_>,
    state: &ParliamentAttemptStateV1,
    height: u64,
    key: &ReleaseKey,
    tracked: &mut Option<Ballot>,
) -> Result<bool> {
    let id = state.attempt().id;
    let Some(jury) = state.sealed_body_for_role(ParliamentBody::PolicyJury) else {
        return Ok(false);
    };
    let Some(ballot) = state.active_ballot_for_body(&jury.instance().id) else {
        return Ok(false);
    };
    match ballot.attempt().status {
        BallotAttemptStatusV1::Registration if tracked.is_none() => {
            let opened = Ballot::open(ledger.network.network_id(), state, ballot, jury, key)?;
            for (member, registration) in opened.registrations(jury)? {
                ledger
                    .submit(&ledger.member(&member)?, [transition(id, registration)])
                    .await?;
            }
            *tracked = Some(opened);
            Ok(true)
        }
        BallotAttemptStatusV1::TimedCommitment => {
            let tracked = tracked
                .as_mut()
                .ok_or_else(|| eyre!("the jurors' ballot secrets did not survive a restart"))?;
            ensure!(
                tracked.prepared.is_none(),
                "the node kept the commitment window open after a complete corpus"
            );
            ensure!(
                ballot.registered_voters() == Some(u32::try_from(tracked.records.len())?),
                "registration closed without every seated juror"
            );
            let ballot_records = tracked.cast(key)?;
            ledger
                .submit(
                    &ledger.admin,
                    [transition(
                        id,
                        ParliamentLifecycleTransitionV1::FreezeTimedOvnCorpus(
                            ParliamentFreezeTimedOvnCorpusV1 {
                                ballot_attempt_id: tracked.id,
                                ballot_records,
                            },
                        ),
                    )],
                )
                .await?;
            Ok(true)
        }
        BallotAttemptStatusV1::Opening => {
            let opening = tracked
                .as_ref()
                .ok_or_else(|| eyre!("the jurors' ballot secrets did not survive a restart"))?
                .open_tally(key, height)?;
            ledger
                .submit(&ledger.admin, [transition(id, opening)])
                .await?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Take one already admitted proposal to its certified, applied effect.
pub async fn enact(
    ledger: &Ledger<'_>,
    proposal: ProposalKind,
    attempt_sequence: u32,
) -> Result<Enactment> {
    let key = install_release_key(ledger).await?;
    let create = CreateParliamentGovernanceAttemptV1 {
        proposal,
        attempt_sequence,
    };
    let id = create.governance_attempt_id();
    ledger.submit(&ledger.admin, [create]).await?;
    drive(ledger, id, Some(&key))
        .await?
        .ok_or_else(|| eyre!("Parliament ended attempt {id:?} without enacting it"))
}

/// Run an attempt whose ballot secrets were lost with an earlier session to its own end.
///
/// No member acts for it again, so its open windows close as the protocol decides. An attempt
/// that was already certified still takes effect and is returned.
pub async fn finish(
    ledger: &Ledger<'_>,
    proposal: &ProposalKind,
    attempt_sequence: u32,
) -> Result<Option<Enactment>> {
    let id = CreateParliamentGovernanceAttemptV1 {
        proposal: proposal.clone(),
        attempt_sequence,
    }
    .governance_attempt_id();
    drive(ledger, id, None).await
}

/// Advance one attempt until it is enacted, or until Parliament ends it without effect.
async fn drive(
    ledger: &Ledger<'_>,
    id: GovernanceAttemptId,
    key: Option<&ReleaseKey>,
) -> Result<Option<Enactment>> {
    let started = ledger.height().await?;
    let mut ballot = None;
    let mut reported = None;
    loop {
        let state = committee_parliament::attempt(&ledger.admin, id).await?;
        let height = ledger.height().await?;
        let progress = (state.attempt().stage, state.attempt().status);
        if reported != Some(progress) {
            eprintln!("Parliament attempt {id:?} at height {height}: {progress:?}");
            reported = Some(progress);
        }
        match state.attempt().status {
            GovernanceAttemptStatusV1::Enacted => {
                let certificate = state
                    .certificate()
                    .cloned()
                    .ok_or_else(|| eyre!("an enacted attempt has no certificate"))?;
                ensure!(
                    certificate.governance_attempt_id == id
                        && certificate.body_bindings.len() == state.required_bodies().len()
                        && height >= certificate.enact_at_height,
                    "the applied certificate must bind every required body"
                );
                return Ok(Some(Enactment {
                    attempt: id,
                    certificate,
                }));
            }
            GovernanceAttemptStatusV1::Active => {}
            GovernanceAttemptStatusV1::Certified => {
                let enact_at = state
                    .certificate()
                    .ok_or_else(|| eyre!("a certified attempt has no certificate"))?
                    .enact_at_height;
                ensure!(
                    height < enact_at,
                    "block {enact_at} did not apply the certified proposal"
                );
                ledger.advance_to(enact_at).await?;
                continue;
            }
            GovernanceAttemptStatusV1::Rejected
            | GovernanceAttemptStatusV1::Superseded
            | GovernanceAttemptStatusV1::ExecutionFailed => return Ok(None),
        }
        ensure!(
            height <= started + MAX_BLOCKS,
            "Parliament did not decide within {MAX_BLOCKS} blocks of height {started}"
        );
        let plan = read_on_dedicated_thread({
            let client = ledger.admin.client().clone();
            move || client.get_parliament_attempt_plan(id)
        })
        .await?;
        // An exact transition is refused at every other height, so it always goes first.
        if let Some(exact) = plan
            .exact
            .iter()
            .find(|row| row.height == plan.execution_height)
        {
            ledger
                .submit(&ledger.admin, [transition(id, exact.transition.clone())])
                .await?;
            continue;
        }
        if !plan.due.is_empty() {
            let due = plan.due.into_iter().map(|due| transition(id, due));
            ledger.submit(&ledger.admin, due).await?;
            continue;
        }
        if let Some(key) = key {
            let mut members = unanswered_invitations(&state, plan.execution_height);
            if members.is_empty() {
                members = missing_endorsements(&state)?;
            }
            if !members.is_empty() {
                for (member, instructions) in members {
                    ledger
                        .submit(&ledger.member(&member)?, instructions)
                        .await?;
                }
                continue;
            }
            if advance_ballot(ledger, &state, height, key, &mut ballot).await? {
                continue;
            }
        }
        // Nothing is due: spend paid blocks up to the next height at which something can be.
        let exact = plan
            .exact
            .iter()
            .map(|row| row.height - 1)
            .filter(|target| *target > height)
            .min();
        let target = exact
            .into_iter()
            .chain(next_beacon_slot(&state, height))
            .min()
            .unwrap_or(height + 1);
        ledger.advance_to(target).await?;
    }
}
