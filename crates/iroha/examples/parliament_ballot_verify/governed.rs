//! Additional offline checks for the disposable four-validator candidate rehearsal.
//!
//! Both finality cursors must see identical executed blocks through closure. The
//! ordinary ballot reader independently verifies the positioned events and votes.

use std::{collections::BTreeSet, path::PathBuf};

use sha2::{Digest as _, Sha256};

use iroha::data_model::{
    governance::{
        anonymous_ballot::{
            AnonymousRuntimeUpgradeRequestV1, CreateAnonymousRuntimeUpgradeAttemptV1,
            FrozenBallotPolicyV1, FrozenParliamentAttemptPolicyV1, ParliamentBallotParametersV1,
            ParliamentBallotPurposeV1, ParliamentCandidateTestingPolicyV1,
            ParliamentLifecycleParametersV1, authenticate_parliament_candidate_genesis_v1,
            checked_anonymous_governance_attempt_id_v1, digests,
        },
        types::{
            ParliamentBody, ProposalContentId, ProposalKind, RiskTierV1, RuntimeUpgradeProposal,
        },
    },
    isi::{
        SetParameter, parliament_candidate_activation::ScheduleParliamentCandidateActivationV1,
        runtime_upgrade::AttestRuntimeSupportV1,
    },
    parameter::{Parameter, RuntimeUpgradePolicyV1},
    runtime::{
        lifecycle::RuntimeUpgradeActionV1,
        parliament_candidate_activation::parliament_candidate_activation_grant_v1,
    },
    transaction::{Executable, TransactionEntrypoint},
};

use super::*;

#[path = "governed/electorate.rs"]
mod electorate;

pub(super) struct Pins {
    change: [u8; 32],
    daemon: [u8; 32],
    scheduled: u64,
    effective: u64,
    open_board: PathBuf,
}

// The two passes open each untrusted file separately. Bind the exact executed
// wires, including the outputs, without retaining an unbounded block vector.
#[derive(Default)]
pub(super) struct History(Sha256);

impl History {
    pub(super) fn record(&mut self, proof: &SumeragiFinalityProof) {
        self.0.update(proof.height().to_le_bytes());
        self.0.update((proof.block_wire.len() as u64).to_le_bytes());
        self.0.update(&proof.block_wire);
    }

    pub(super) fn digest(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

pub(super) fn parse(args: &[OsString]) -> Result<(Option<Pins>, &[OsString])> {
    if !args.first().is_some_and(|arg| arg == "--governed") {
        return Ok((None, args));
    }
    let [
        _,
        change,
        daemon,
        scheduled,
        effective,
        open_board,
        rest @ ..,
    ] = args
    else {
        bail!(USAGE);
    };
    let digest = |arg: &OsString| -> Result<[u8; 32]> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(arg.to_str().ok_or_else(|| eyre!(USAGE))?, &mut bytes)?;
        Ok(bytes)
    };
    let pins = Pins {
        change: digest(change)?,
        daemon: digest(daemon)?,
        scheduled: scheduled.to_str().ok_or_else(|| eyre!(USAGE))?.parse()?,
        effective: effective.to_str().ok_or_else(|| eyre!(USAGE))?.parse()?,
        open_board: PathBuf::from(open_board),
    };
    Ok((Some(pins), rest))
}

// The wallet received the empty board after the successor clock was established.
// Preserve every anchor and the signed context. The full interval verifier checks
// that same record against certified events and reconstructs every accepted entry.
fn check_open_board(path: &Path, board: &BallotBoardV1) -> Result<()> {
    let mut expected = board.record();
    expected.closure = None;
    expected.entries.clear();
    let bytes = iroha_fs::read_regular(path, BALLOT_BOARD_RECORD_MAX_BYTES_V1)?;
    match norito::verify_exact_canonical_frame(&expected, &bytes) {
        Ok(()) => Ok(()),
        Err(norito::Error::NonCanonicalEncoding) => {
            bail!("archived open board differs from the pre-cast board")
        }
        Err(error) => Err(error.into()),
    }
}

fn rehearsal_policy(
    lifecycle: &ParliamentLifecycleParametersV1,
    ballot: &ParliamentBallotParametersV1,
) -> Result<FrozenBallotPolicyV1> {
    // The runtime proposal is constitutional. Its Confirmation Jury is
    // conditional and does not take part in the initial draw.
    let pipeline = [
        ParliamentBody::RulesCommittee,
        ParliamentBody::AgendaCouncil,
        ParliamentBody::InterestPanel,
        ParliamentBody::ReviewPanel,
        ParliamentBody::CoordinationCouncil,
        ParliamentBody::OversightCommittee,
        ParliamentBody::PolicyJury,
        ParliamentBody::ConfirmationJury,
    ];
    Ok(
        FrozenParliamentAttemptPolicyV1::freeze_v1(&pipeline, lifecycle, Some(ballot), 800, 8)?
            .ballot_policy(RiskTierV1::Constitutional, ParliamentBody::PolicyJury)?,
    )
}

fn original_policies(
    network: &NetworkId,
    proof: &SumeragiFinalityProof,
) -> Result<(RuntimeUpgradePolicyV1, FrozenBallotPolicyV1)> {
    let genesis = decode_framed_signed_block(&proof.block_wire)?;
    let (signed, policy) = authenticate_parliament_candidate_genesis_v1(&genesis, network)?;
    ensure!(
        signed.metadata().sumeragi_context.root_scope == SumeragiRootScope::Global
            && policy
                .is_some_and(|p| p.policy() == &ParliamentCandidateTestingPolicyV1::CANDIDATE_V1),
        "missing signed Global testing policy"
    );
    let grant = parliament_candidate_activation_grant_v1();
    let mut allowed = false;
    let mut notice = None;
    let mut lifecycle = None;
    let mut ballot = None;
    for tx in genesis.external_transactions() {
        let Executable::Instructions(ops) = tx.instructions() else {
            bail!("invalid candidate genesis");
        };
        for op in ops.iter() {
            let Some(set) = op.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            let Parameter::Custom(value) = set.inner() else {
                continue;
            };
            if value.id() == grant.id() {
                ensure!(!allowed && value == &grant, "altered or repeated grant");
                allowed = true;
            } else if value.id() == RuntimeUpgradePolicyV1::parameter_id() {
                ensure!(notice.is_none(), "repeated notice policy");
                notice = Some(RuntimeUpgradePolicyV1::from_custom_parameter(value)?);
            } else if value.id() == ParliamentLifecycleParametersV1::parameter_id() {
                ensure!(lifecycle.is_none(), "repeated lifecycle policy");
                lifecycle = Some(ParliamentLifecycleParametersV1::from_custom_parameter(
                    value,
                )?);
            } else if value.id() == ParliamentBallotParametersV1::parameter_id() {
                ensure!(ballot.is_none(), "repeated ballot policy");
                ballot = Some(ParliamentBallotParametersV1::from_custom_parameter(value)?);
            }
        }
    }
    ensure!(allowed, "candidate activation was never granted");
    let notice = notice.ok_or_else(|| eyre!("missing original notice"))?;
    ensure!(
        notice.support_window_blocks.get() == 1
            && notice.activation == notice.disable
            && notice.activation.blocks == 1
            && notice.activation.ms == 0
            && notice.activation.approval_cushion_ms == 0,
        "wrong disposable support window or notice"
    );
    let frozen = rehearsal_policy(
        &lifecycle.ok_or_else(|| eyre!("missing original lifecycle"))?,
        &ballot.ok_or_else(|| eyre!("missing original ballot policy"))?,
    )?;
    Ok((notice, frozen))
}

// Only the controlled rehearsal has these exact citizen, draw and refusal counts.
pub(super) fn check(
    pins: Pins,
    genesis: &SumeragiFinalityProof,
    board: &BallotBoardV1,
    seal_height: u64,
    chain: &str,
    fetch: &mut impl FnMut(u64) -> Result<SumeragiFinalityProof, ReplaySourceErrorV1>,
) -> Result<[u8; 32]> {
    let network = board.context().network_id();
    let mut verifier = pinned_genesis(network, chain, genesis)?;
    let (policy, frozen) = original_policies(network, genesis)?;
    let record = board.closure().ok_or_else(|| eyre!("missing closure"))?;
    ensure!(
        board.purpose()
            == &ParliamentBallotPurposeV1::CandidateTesting(
                ParliamentCandidateTestingPolicyV1::CANDIDATE_V1
            )
            && (2..record.opening_anchor.height).contains(&seal_height)
            && board.context().policy() == &frozen,
        "wrong candidate purpose, seal or policy"
    );
    check_open_board(&pins.open_board, board)?;
    let mut electorate = electorate::Electorate::new(board)?;
    let mut history = History::default();
    let mut scheduled = None;
    let mut supporters = BTreeSet::new();
    let mut proposed = false;
    for height in 2..=record.closure_anchor.height {
        let proof = fetch(height)?;
        let verified = verifier.verify(&proof)?;
        verifier.retain_recent_decisions(3);
        history.record(&proof);
        electorate.observe(&verified, proposed)?;
        let block = verified.block();
        let now = u64::try_from(proof.block_header.creation_time().as_millis())?;
        for (index, input) in block.network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(tx) = input else {
                continue;
            };
            let Executable::Instructions(ops) = tx.instructions() else {
                continue;
            };
            for op in ops.iter() {
                let op = op.as_any();
                if !op.is::<ScheduleParliamentCandidateActivationV1>()
                    && !op.is::<AttestRuntimeSupportV1>()
                    && !op.is::<CreateAnonymousRuntimeUpgradeAttemptV1>()
                {
                    continue;
                }
                tx.verify_signature()?;
                ensure!(
                    ops.len() == 1
                        && tx.network_id() == Some(network)
                        && block
                            .network_execution_output_at(index.try_into()?)
                            .is_some_and(|(_, output)| output.result().is_ok()),
                    "expected an applied, signed single instruction at height {height}"
                );
                if let Some(schedule) = op.downcast_ref::<ScheduleParliamentCandidateActivationV1>()
                {
                    schedule.certificate.verify()?;
                    let plan = &schedule.certificate.plan;
                    ensure!(
                        plan.change_set.id()?.0 == pins.change,
                        "wrong candidate change set"
                    );
                    ensure!(
                        plan.change_set.qualification == pins.daemon,
                        "wrong candidate daemon"
                    );
                    ensure!(
                        height == pins.scheduled,
                        "wrong candidate scheduling height"
                    );
                    ensure!(
                        plan.change_set.effective_height == pins.effective,
                        "wrong candidate activation height"
                    );
                    ensure!(
                        scheduled.is_none()
                            && plan.network_id == *network
                            && plan.chain_id.as_str() == chain
                            && plan.notice == policy.activation
                            && now <= plan.expires_at_unix_ms
                            && height
                                .checked_add(plan.notice.blocks)
                                .is_some_and(|floor| floor <= plan.change_set.effective_height)
                            && proof
                                .committee
                                .iter()
                                .map(|v| &v.public_key)
                                .eq(plan.committee.iter()),
                        "schedule differs from the signed committee, notice or network"
                    );
                    scheduled = Some((height, now, plan.clone()));
                    continue;
                }
                let (scheduled_at, _, plan) = scheduled
                    .as_ref()
                    .ok_or_else(|| eyre!("missing schedule"))?;
                let change = &plan.change_set;
                let effective = change.effective_height;
                if let Some(support) = op.downcast_ref::<AttestRuntimeSupportV1>() {
                    support.attestation.verify()?;
                    let vote = &support.attestation.attestation;
                    let end = effective
                        .checked_add(policy.support_window_blocks.get())
                        .ok_or_else(|| eyre!("support window overflow"))?;
                    ensure!(
                        *scheduled_at < height
                            && height < effective
                            && vote.network == *network
                            && vote.root == change.root
                            && vote.predecessor == change.predecessor
                            && vote.successor == change.successor
                            && vote.covers(change.id()?, effective, end)
                            && plan.committee.contains(&vote.validator)
                            && proof
                                .committee
                                .iter()
                                .any(|v| v.public_key == vote.validator)
                            && supporters.insert(vote.validator.clone()),
                        "wrong, repeated or late support"
                    );
                } else if let Some(creator) =
                    op.downcast_ref::<CreateAnonymousRuntimeUpgradeAttemptV1>()
                {
                    let AnonymousRuntimeUpgradeRequestV1::Initial { action, provenance } =
                        &creator.request
                    else {
                        bail!("expected the initial proposal");
                    };
                    let RuntimeUpgradeActionV1::Schedule(next) = action else {
                        bail!("expected a successor schedule");
                    };
                    ensure!(
                        !proposed
                            && electorate.ready()
                            && provenance.is_empty()
                            && height > effective
                            && supporters.len() == plan.committee.len()
                            && next.network == *network
                            && next.predecessor == change.successor
                            && next.qualification == pins.daemon
                            && next.id()? != change.id()?,
                        "proposal does not follow the supported candidate"
                    );
                    let proposal = ProposalKind::RuntimeUpgrade(RuntimeUpgradeProposal {
                        proposal_operator: tx.authority().clone(),
                        action: action.clone(),
                        notice: plan.notice,
                        proposed_ms: now,
                    });
                    let content = ProposalContentId::derive_checked_v1(&proposal)?;
                    ensure!(
                        content == record.proposal_content_id
                            && digests::proposal_digest_v1(&proposal)? == record.proposal_digest
                            && checked_anonymous_governance_attempt_id_v1(content, 0)?
                                == record.governance_attempt_id,
                        "signed proposal differs from the ballot"
                    );
                    proposed = true;
                }
            }
        }
        if let Some((_, approved_ms, plan)) = &scheduled
            && height == plan.change_set.effective_height
        {
            let delay = plan.notice.ms.max(plan.notice.approval_cushion_ms);
            ensure!(
                supporters.len() == plan.committee.len()
                    && proof.committee.len() == supporters.len()
                    && proof
                        .committee
                        .iter()
                        .all(|v| supporters.contains(&v.public_key))
                    && approved_ms
                        .checked_add(delay)
                        .is_some_and(|floor| floor <= now),
                "missing support or notice at the effective height"
            );
        }
    }
    ensure!(proposed, "no supported candidate and signed proposal");
    electorate.finish()?;
    Ok(history.digest())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::testing::native_finality::NativeFinalityFixture;

    #[test]
    fn archived_open_board_preserves_the_clock_and_excludes_the_closure() -> Result<()> {
        let mut board = BallotBoardV1::restore(read_board(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/governance/anonymous_ballot_http_v1/board.nrt")
                .canonicalize()?,
        )?)?;
        let premature = norito::encode_canonical(&board.record())?;
        let opening = *board.opening().unwrap();
        let clock = board.establish_casting_clock(opening.height + 1, opening.timestamp_ms + 1)?;
        let mut opened = norito::encode_canonical(&board.record())?;
        board.close(GovernanceAnchorV1 {
            height: opening.height + 2,
            position: 0,
            timestamp_ms: clock.closing_ms,
        })?;
        let temp = tempfile::tempdir()?;
        let path = temp.path().canonicalize()?.join("sealed-board.nrt");
        assert!(check_open_board(&path, &board).is_err());
        std::fs::write(&path, &opened)?;
        check_open_board(&path, &board)?;
        opened.push(0);
        for wrong in [
            premature,
            opened,
            norito::encode_canonical(&board.record())?,
        ] {
            std::fs::write(&path, wrong)?;
            assert_eq!(
                check_open_board(&path, &board).unwrap_err().to_string(),
                "archived open board differs from the pre-cast board"
            );
        }
        Ok(())
    }

    #[test]
    fn independent_activation_requires_two_complete_pins_and_original_grants() -> Result<()> {
        let mut args = [
            "--governed".into(),
            "aa".repeat(32).into(),
            "bb".repeat(32).into(),
            "10".into(),
            "20".into(),
            "sealed-board.nrt".into(),
            "board".into(),
        ];
        let (pins, rest) = parse(&args)?;
        let pins = pins.unwrap();
        assert_eq!(pins.change, [0xaa; 32]);
        assert_eq!(pins.daemon, [0xbb; 32]);
        assert_eq!((pins.scheduled, pins.effective), (10, 20));
        assert_eq!(pins.open_board, Path::new("sealed-board.nrt"));
        assert_eq!(rest, &args[6..]);
        assert!(parse(&args[..5]).is_err());
        args[3] = "ten".into();
        assert!(parse(&args).is_err());
        args[3] = "10".into();
        args[2] = "bb".repeat(31).into();
        assert!(parse(&args).is_err());
        let native = NativeFinalityFixture::new();
        assert!(original_policies(&native.network_id(), native.genesis_proof()).is_err());
        let board = BallotBoardV1::restore(read_board(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/governance/anonymous_ballot_http_v1/board.nrt")
                .canonicalize()?,
        )?)?;
        assert!(
            check(
                pins,
                native.genesis_proof(),
                &board,
                2,
                native.chain_id(),
                &mut |_| { panic!("missing grants must stop replay before reading another block") }
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn both_cursors_must_read_the_same_executed_wires_in_order() {
        let native = NativeFinalityFixture::new();
        let digest = |proofs: &[&SumeragiFinalityProof]| {
            let mut history = History::default();
            for proof in proofs {
                history.record(proof);
            }
            history.digest()
        };
        let first = native.genesis_proof();
        let second = native.latest();
        let mut altered = second.clone();
        altered.block_wire[0] ^= 1;
        let expected = digest(&[first, second]);
        assert_eq!(expected, digest(&[first, second]));
        assert_ne!(expected, digest(&[second, first]));
        assert_ne!(expected, digest(&[first]));
        assert_ne!(expected, digest(&[first, &altered]));
    }
}
