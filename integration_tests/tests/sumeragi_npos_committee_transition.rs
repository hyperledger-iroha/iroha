//! Disposable `NPoS` qualification of public onboarding, overfull pools and certified retention.
//!
//! Three or four unlisted observers sync from four founders and register funded candidates.
//! The three-observer and missing-incumbent scenarios keep the baseline's seeded draw.
//! The other committee scenarios sign the sequential Phragmén recipe at genesis.
//! Overlapping nominations determine which three of four unlisted observers join after
//! certified activation. Both rules freeze four or seven seats two epochs ahead, bounded
//! by the signed seven-seat ceiling. A selected seat withholds its beacon share in the
//! retention cases; the eight-candidate case specifically withholds an incumbent. The
//! current exact quorum must cancel that immutable attempt without losing finality.
//! Retention scenarios restart every process, then authenticate a paid successor signed
//! by the unchanged generation and a fresh, separately identified future attempt.
//! In the complete rotation a departing seven-seat voter schedules its full bond for release and
//! its operator then double-signs: the honest daemons admit the proof and slash one tenth of the
//! pending principal to the signed sink. The same owner separately nominates a returning
//! validator. Its nomination and the slashed remainder are withdrawn only after replacement and
//! liability expiry; every process then restarts and proves paid progress and consumed-plan
//! rejection. A focused five-process case qualifies the same double-sign on a voter that stays
//! bonded. Every validator boot and its original required broker must close successfully. Its
//! genuine Parliament pulse consumes current credentials while the next committee remains pending.
//! A four-voter network charges a self-bond in both XOR and a separate pipeline gas
//! asset. It checks an unfunded attempt, the paid transfer, and every restarted peer.
//! The four-peer governance scenario enacts payouts and pricing in separate Parliament votes.
//! Each new proposal must reach the reading peer before the next release key targets a height.
//! It checks payments before activation, restarts all peers and requires another finalized block.
//! The resumable ledger repeats the votes on its own stores. Both harnesses allow ten minutes
//! for peers to start and replay blocks without snapshots, including on later ledger sessions.
//! The price proposal allows two days for voting in addition to the thirty days of notice
//! required from the enactment block.
//! Funded conversion requires an active price and a closed Honiara earning month.
//!
//! The live ceremony and broker scenarios require the existing Unix external software
//! signer transport and inherited credential descriptors. Portable history, quorum,
//! lifecycle, progress, SCCP geometry and fee-accounting controls remain enabled.
//! TODO: Qualify the live committee, SCCP and AMX rotation corridors on Windows with
//! a genuine authenticated native signer transport and original broker custody.

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::{sandbox, sync::rebind_blocking_client};
use iroha::{
    blocking::Client,
    crypto::{Hash, KeyPair, SignatureOf},
    data_model::{
        NetworkId,
        isi::{
            consensus_keys::ApplyThresholdKeyLifecycleCertificateV1,
            error::InstructionExecutionError,
            staking::{
                BondPublicLaneStake, ExitPublicLaneValidator, PublicLaneCandidateAuthorization,
                RegisterPublicLaneCandidate, RegisterPublicLaneValidator,
            },
        },
        nexus::{
            AdmitValidatorCommitteeSeatV1, DelegationContract,
            PrepareValidatorCommitteeCredentialsV1, PublicLaneMonetaryBondV1,
            PublicLaneMonetaryPlanV1, PublicLaneMonetaryPreconditionV1,
            PublicLaneMonetaryRegistrationV1, PublicLaneMonetaryScopeV1,
            ValidatorCommitteeCredentialsV1, ValidatorCommitteeOperationV1,
            ValidatorCommitteePreparationV1,
        },
        parameter::system::{SumeragiNposParameters, SumeragiParameter},
        prelude::*,
        sumeragi::{
            epoch::ValidatorEpochDecisionV1,
            finality::{NativeFinalityArtifact, NativeFinalityJournal, NativeFinalityLimits},
        },
        transaction::FeePaymentIntent,
        validation_fee::ValidationFeePolicyRegistryV1,
    },
};
use iroha_config::parameters::defaults;
use iroha_core::{
    beacon::{
        GlobalThresholdBeaconSessionBindingV1,
        credential::global_beacon_partial_signer_public_inventory_digest_v1,
        global_threshold_beacon_roster_hash_v1, validate_global_threshold_beacon_session_v1,
        verify_global_threshold_beacon_seat_readiness_v1,
    },
    sumeragi::{
        certified_chain::CertifiedBlock,
        native_journal::{NativeJournalCursor, with_verified_native_journal},
    },
    validator_committee_evidence::{
        ValidatorCommitteeProvisioningEvidenceV1, ValidatorCommitteeSelectionEvidenceV1,
        verify_validator_committee_provisioning_evidence_v1,
    },
};
use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_test_network::{
    CommitteeValidatorP2pBootstrap, Network, NetworkBuilder, NetworkPeer, PeerLifecycleEvent,
    init_instruction_registry, read_on_dedicated_thread,
};
#[cfg(unix)]
use iroha_test_network::{
    DisposableBeaconProviderBinding, DisposableGenesisDkgOutput, DisposablePendingCustodyInput,
    DisposablePreparedBeaconCustody, DisposableRetainedBeaconCredential,
    DisposableRotationDkgOutput, DisposableRotationProofInput, prepare_disposable_pending_custody,
    run_disposable_genesis_dkg, run_disposable_rotation_dkg,
};
use iroha_test_samples::ALICE_ID;
#[cfg(unix)]
use irohad::external_software_signer::encode_consensus_threshold_credential_bundle_v1;
use irohad::{IrohaRuntimeProviderBindingsV1, IrohaRuntimeProviderSlotV1};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    num::NonZeroU64,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::time::sleep;
use zeroize::Zeroizing;

#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
#[cfg(unix)]
struct NativeProviderManifest {
    signer_index: u16,
    validator: PeerId,
    handle: String,
    revision: u64,
    policy_digest: [u8; 32],
}

#[cfg(unix)]
#[path = "support/committee_equivocation.rs"]
mod committee_equivocation;
#[cfg(unix)]
#[path = "support/committee_fee_replay.rs"]
mod committee_fee_replay;
#[cfg(unix)]
#[path = "support/committee_ledger.rs"]
mod committee_ledger;
#[path = "support/committee_parliament.rs"]
mod committee_parliament;
#[path = "support/committee_slashing.rs"]
mod committee_slashing;
#[path = "support/committee_staking.rs"]
mod committee_staking;
#[cfg(unix)]
#[path = "support/committee_staking_gas.rs"]
mod committee_staking_gas;
#[path = "support/committee_staking_history.rs"]
mod committee_staking_history;
#[path = "support/committee_status.rs"]
mod committee_status;
#[cfg(unix)]
#[expect(
    dead_code,
    reason = "this harness always names the registration and the initialization grant"
)]
#[path = "support/contract_deployment.rs"]
mod contract_deployment;
#[path = "support/parliament_contract.rs"]
mod parliament_contract;
#[path = "support/parliament_submission.rs"]
mod parliament_submission;
#[path = "sccp_key_transition/main.rs"]
mod sccp_key_transition;

// Paid citizen setup precedes selection; one full preparation epoch then covers every seat.
const EPOCH: u64 = 64;
const MAX_QUALIFICATION_HEIGHT: u64 = EPOCH * 8;
const SELECTION: u64 = EPOCH;
const CUTOFF: u64 = EPOCH * 2;
const TARGET_FIRST: u64 = EPOCH * 2 + 1;
const TARGET_LAST: u64 = EPOCH * 3;
// Signed delay between the block admitting consensus evidence and its mandatory penalty.
const SLASHING_DELAY: u64 = 1;
const WAIT: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_millis(150);
const TAIRA_XOR: &str = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";

/// Preserve the server's backpressure delay within the original test read deadline.
///
/// Torii's capacity refusal is the same answer with or without its error envelope.
fn committee_read_retry_delay(error: &iroha::Error, remaining: Duration) -> Option<Duration> {
    if error.http_status() != Some(429) {
        return None;
    }
    let delay = error.retry_after().unwrap_or(POLL).max(POLL);
    (delay < remaining).then_some(delay)
}

/// A ready future can finish its last poll after the timer expires. Check both
/// sides of the read so that such a response cannot authorize the next step.
async fn committee_observation_until<T>(
    deadline: Instant,
    read: impl Future<Output = T>,
) -> Result<T> {
    ensure!(
        Instant::now() < deadline,
        "committee status exceeded its original read deadline"
    );
    let response = tokio::time::timeout_at(deadline.into(), read)
        .await
        .wrap_err("committee status exceeded its original read deadline")?;
    ensure!(
        Instant::now() < deadline,
        "committee status exceeded its original read deadline"
    );
    Ok(response)
}

#[tokio::test]
async fn committee_observation_rejects_expired_dispatch_and_late_ready_response() -> Result<()> {
    let mut dispatched = false;
    assert!(
        committee_observation_until(Instant::now(), async { dispatched = true })
            .await
            .is_err()
    );
    assert!(!dispatched);
    let deadline = Instant::now() + Duration::from_millis(50);
    let late = committee_observation_until(deadline, async {
        dispatched = true;
        // Model a synchronous final poll that cannot yield to the outer timer.
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
    })
    .await;
    assert!(dispatched && late.is_err());
    assert_eq!(
        committee_observation_until(Instant::now() + WAIT, async { SELECTION }).await?,
        SELECTION
    );
    Ok(())
}

/// Retry only a rate-limited read. An in-time API refusal is observable data,
/// while a missed deadline must never count as an expected refusal.
async fn committee_read_until<T>(
    deadline: Instant,
    mut read: impl AsyncFnMut() -> iroha::Result<T>,
) -> Result<iroha::Result<T>> {
    loop {
        let result = committee_observation_until(deadline, read()).await?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Err(error) = &result
            && let Some(delay) = committee_read_retry_delay(error, remaining)
        {
            sleep(delay).await;
            continue;
        }
        return Ok(result);
    }
}

async fn read_validator_committee(
    client: &Client,
    target_epoch: u64,
) -> Result<iroha::data_model::nexus::ValidatorCommitteeStatusV1> {
    let deadline = Instant::now() + WAIT;
    let bounded = client.client().with_request_deadline(deadline);
    Ok(committee_read_until(deadline, async || {
        bounded
            .nexus()
            .validator_committee(Some(target_epoch))
            .await
    })
    .await??)
}

/// Only the node's typed conflict for this exact operation qualifies as a refusal.
fn verify_staking_refusal<T>(result: iroha::Result<T>, reason: &str) -> Result<()> {
    let Err(error) = result else {
        return Err(eyre!(
            "staking preparation unexpectedly succeeded, expected {reason}"
        ));
    };
    let Some(refusal) = error.api_error() else {
        return Err(eyre!(
            "staking preparation failed without a node refusal: {error:#}"
        ));
    };
    let expected = InstructionExecutionError::InvariantViolation(reason.into());
    ensure!(
        refusal.status() == 409
            && refusal.code() == iroha_torii_shared::STAKING_PREPARATION_REFUSED_CODE
            && refusal.message() == expected.to_string(),
        "expected staking refusal {reason}, received {error:#}"
    );
    Ok(())
}

#[tokio::test]
async fn staking_read_distinguishes_timely_refusal_from_expired_observation() -> Result<()> {
    const NO_ENTITLEMENT: &str = "no funded reward entitlement is available to claim";
    let refusal = |status| iroha::Error::Api {
        operation: "nexus.staking.prepare",
        error: Box::new(iroha::ApiError::new(
            status,
            iroha_torii_shared::STAKING_PREPARATION_REFUSED_CODE,
            InstructionExecutionError::InvariantViolation(NO_ENTITLEMENT.into()).to_string(),
        )),
    };
    let mut polls = 0;
    let timely = committee_read_until(Instant::now() + WAIT, async || {
        polls += 1;
        Err::<(), _>(refusal(if polls == 1 { 429 } else { 409 }))
    })
    .await?;
    assert_eq!(polls, 2);
    assert_eq!(timely.as_ref().unwrap_err().http_status(), Some(409));
    verify_staking_refusal(timely, NO_ENTITLEMENT)?;
    assert!(verify_staking_refusal(Ok(()), NO_ENTITLEMENT).is_err());
    assert!(verify_staking_refusal::<()>(Err(refusal(503)), NO_ENTITLEMENT).is_err());
    assert!(verify_staking_refusal::<()>(Err(refusal(409)), "available to claim").is_err());
    assert!(
        verify_staking_refusal::<()>(Err(refusal(409)), "validator has not opted into delegation")
            .is_err()
    );
    let deadline = Instant::now() + Duration::from_millis(50);
    let late = committee_read_until(deadline, async || {
        polls += 1;
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        Err::<(), _>(refusal(409))
    })
    .await;
    assert_eq!(polls, 3);
    assert!(late.is_err());
    assert!(
        committee_read_until(deadline, async || {
            polls += 1;
            Ok(())
        })
        .await
        .is_err()
    );
    assert_eq!(polls, 3);
    Ok(())
}

#[test]
fn committee_read_backoff_honors_server_delay_without_extending_deadline() {
    let error = |status, retry_after| iroha::Error::Http {
        operation: "nexus.validator_committee.read",
        status,
        retry_after,
        body: Vec::new(),
    };
    assert_eq!(
        committee_read_retry_delay(&error(429, None), WAIT),
        Some(POLL)
    );
    assert_eq!(
        committee_read_retry_delay(&error(429, Some(Duration::ZERO)), WAIT),
        Some(POLL)
    );
    assert_eq!(
        committee_read_retry_delay(&error(429, Some(Duration::from_secs(3))), WAIT),
        Some(Duration::from_secs(3)),
    );
    assert_eq!(
        committee_read_retry_delay(&error(429, Some(WAIT)), WAIT),
        None
    );
    assert_eq!(committee_read_retry_delay(&error(429, None), POLL), None);
    assert_eq!(
        committee_read_retry_delay(&error(429, None), Duration::ZERO),
        None
    );
    for status in [400, 401, 403, 404, 409, 500, 503] {
        assert_eq!(committee_read_retry_delay(&error(status, None), WAIT), None);
    }
    let typed = |status, retry_after: Option<Duration>| {
        let envelope = iroha::ApiError::new(status, "request_rate_limited", "capacity exhausted");
        iroha::Error::Api {
            operation: "nexus.staking.prepare",
            error: Box::new(match retry_after {
                Some(delay) => envelope.with_retry_after(delay),
                None => envelope,
            }),
        }
    };
    assert_eq!(
        committee_read_retry_delay(&typed(429, None), WAIT),
        Some(POLL)
    );
    assert_eq!(
        committee_read_retry_delay(&typed(429, Some(Duration::from_secs(3))), WAIT),
        Some(Duration::from_secs(3)),
    );
    assert_eq!(
        committee_read_retry_delay(&typed(429, Some(WAIT)), WAIT),
        None
    );
    assert_eq!(committee_read_retry_delay(&typed(409, None), WAIT), None);
    assert_eq!(
        committee_read_retry_delay(
            &iroha::Error::Timeout {
                operation: "nexus.validator_committee.read",
            },
            WAIT
        ),
        None
    );
}

#[derive(Clone)]
struct Operator {
    account: AccountId,
    peer: PeerId,
    consensus_key: KeyPair,
    pop: Vec<u8>,
    client: Client,
}

fn exact_quorum(seats: usize) -> Result<u32> {
    ensure!(
        iroha_model_base::topology::is_valid_committee_size(seats),
        "not an exact 3f+1 roster within the supported 4..31 seats"
    );
    let faults = (seats - 1) / 3;
    Ok(u32::try_from(seats - faults)?)
}

fn finality_limits() -> NativeFinalityLimits {
    NativeFinalityLimits {
        block_bytes: 32 * 1024 * 1024,
        journal_bytes: 64 * 1024 * 1024,
        block_count: usize::try_from(MAX_QUALIFICATION_HEIGHT).expect("bounded fixture history"),
        allocated_bytes: 512 * 1024 * 1024,
    }
}

fn verify_equal_vote_context(proof: &CertifiedBlock, expected: &BTreeSet<PeerId>) -> Result<()> {
    let context = &proof.commitment().schedule.current;
    let actual = context
        .committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect::<BTreeSet<_>>();
    let quorum = usize::try_from(exact_quorum(expected.len())?)?;
    ensure!(
        context.committee.len() == expected.len()
            && actual == *expected
            && proof
                .commit_qc()
                .is_some_and(|qc| qc.signers.count_ones() == quorum),
        "native finality is not an exact equal-vote certificate for the expected roster"
    );
    Ok(())
}

/// Require exactly one successful terminal event from the original shutdown subscription.
fn verify_clean_peer_exit(
    events: &mut tokio::sync::broadcast::Receiver<PeerLifecycleEvent>,
) -> Result<()> {
    let mut terminated = false;
    loop {
        match events.try_recv() {
            Ok(PeerLifecycleEvent::Terminated { status }) => {
                ensure!(
                    !terminated && status.success(),
                    "validator boot did not close exactly once with successful status: {status:?}"
                );
                terminated = true;
            }
            Ok(PeerLifecycleEvent::Killed | PeerLifecycleEvent::Spawned) => {
                return Err(eyre!(
                    "validator was killed or another boot replaced the shutdown source"
                ));
            }
            Ok(PeerLifecycleEvent::ServerStarted | PeerLifecycleEvent::BlockApplied { .. }) => {}
            Err(
                tokio::sync::broadcast::error::TryRecvError::Empty
                | tokio::sync::broadcast::error::TryRecvError::Closed,
            ) => break,
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                return Err(eyre!("validator shutdown evidence lost lifecycle events"));
            }
        }
    }
    ensure!(
        terminated,
        "validator shutdown has no retained terminal event"
    );
    Ok(())
}

/// Join every original process before a restart or test completion, retaining its exit evidence.
#[cfg(unix)]
async fn shutdown_all_cleanly(network: &Network) -> Result<()> {
    let mut boots = Vec::new();
    for peer in network.all_peers() {
        let events = peer.events();
        let pid = peer.process_id().await;
        // Capture the retiring run, not a newly installed provider configuration.
        // A capture failure must not prevent cleanup of this or another peer.
        let broker = peer.disposable_broker_shutdown_evidence().await;
        boots.push((
            peer,
            peer.is_running(),
            pid,
            peer.latest_stdout_log_path(),
            events,
            broker,
        ));
    }
    network.shutdown().await;
    ensure!(
        !boots.is_empty(),
        "qualification cannot close an empty process census"
    );
    let mut original_pids = BTreeSet::new();
    for (peer, was_running, pid, log, events, broker) in &mut boots {
        let id = peer.id();
        ensure!(
            *was_running && pid.is_some(),
            "validator {id} exited before its shutdown evidence subscription"
        );
        ensure!(
            original_pids.insert(pid.expect("checked original live process")),
            "validator process census reused one PID for two peers"
        );
        verify_clean_peer_exit(events).wrap_err_with(|| format!("validator {id} shutdown"))?;
        let broker = broker
            .as_ref()
            .map_err(|error| eyre!("validator {id} original broker capture failed: {error:#}"))?;
        peer.verify_disposable_broker_shutdown(broker, pid.expect("checked original live process"))
            .wrap_err_with(|| format!("validator {id} original broker shutdown"))?;
        ensure!(
            !peer.is_running()
                && peer.process_id().await.is_none()
                && log.is_some()
                && peer.latest_stdout_log_path() == *log,
            "validator {id} retained a process or replaced its original boot log during shutdown"
        );
    }
    Ok(())
}

#[test]
fn process_closure_requires_one_original_successful_terminal_without_event_loss() -> Result<()> {
    use tokio::sync::broadcast;
    let success = PeerLifecycleEvent::Terminated {
        status: std::process::ExitStatus::default(),
    };
    let (sender, mut receiver) = broadcast::channel(4);
    assert!(verify_clean_peer_exit(&mut receiver).is_err());
    sender.send(PeerLifecycleEvent::BlockApplied { height: 12 })?;
    sender.send(success)?;
    verify_clean_peer_exit(&mut receiver)?;
    for events in [
        vec![success, success],
        vec![PeerLifecycleEvent::Killed],
        vec![success, PeerLifecycleEvent::Spawned],
    ] {
        let (sender, mut receiver) = broadcast::channel(4);
        for event in events {
            sender.send(event)?;
        }
        assert!(verify_clean_peer_exit(&mut receiver).is_err());
    }
    let (sender, mut receiver) = broadcast::channel(1);
    sender.send(PeerLifecycleEvent::BlockApplied { height: 12 })?;
    sender.send(success)?;
    assert!(verify_clean_peer_exit(&mut receiver).is_err());
    let (sender, mut receiver) = broadcast::channel::<PeerLifecycleEvent>(1);
    drop(sender);
    assert!(verify_clean_peer_exit(&mut receiver).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        for status in [
            std::process::ExitStatus::from_raw(256),
            std::process::ExitStatus::from_raw(9),
            // A shutdown signal received before the new boot installed its handler.
            std::process::ExitStatus::from_raw(15),
        ] {
            let (sender, mut receiver) = broadcast::channel(1);
            sender.send(PeerLifecycleEvent::Terminated { status })?;
            assert!(verify_clean_peer_exit(&mut receiver).is_err());
        }
    }
    Ok(())
}

#[cfg(unix)]
async fn prove_retained_successor_after_restart(
    network: &sandbox::SerializedNetwork,
    admin: &Client,
    genesis_voters: &BTreeSet<PeerId>,
    cancelled: &ValidatorCommitteePreparationV1,
    cutoff: &CertifiedBlock,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
) -> Result<SignedTransaction> {
    let root_scope = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
        .sumeragi_context
        .root_scope;
    let boundary = cutoff
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("retention cutoff lacks its authenticated boundary"))?;
    let replacement = boundary
        .preparation
        .as_ref()
        .ok_or_else(|| eyre!("cancelled attempt lacks a fresh E+3 selection"))?;
    ensure!(
        cutoff.height() == CUTOFF
            && boundary.next.authorization.decision == ValidatorEpochDecisionV1::RetainAndCancel
            && boundary.next.generation() == cutoff.commitment().schedule.current.generation()
            && boundary.next.committee == cutoff.commitment().schedule.current.committee
            && replacement.target_epoch == 3
            && replacement.selection_height == CUTOFF
            && replacement.transition_id().map_err(|error| eyre!(error))?
                != cancelled.transition_id().map_err(|error| eyre!(error))?
            && replacement
                .beacon_session_id()
                .map_err(|error| eyre!(error))?
                != cancelled
                    .beacon_session_id()
                    .map_err(|error| eyre!(error))?,
        "cancelled preparation cannot be shrunk or reused as the next attempt"
    );
    shutdown_all_cleanly(network).await?;
    network.start_all().await?;
    network.ensure_blocks(CUTOFF).await?;
    let restarted = read_validator_committee(admin, 2).await?;
    ensure!(
        restarted.selected.as_ref().is_some_and(|row| {
            row.transition.preparation == *cancelled
                && row.transition.outcome.as_ref() == Some(&boundary.next.authorization)
        }),
        "all-seat restart lost the immutable cancelled transition"
    );
    let transaction = committee_staking::submit_signed(
        admin,
        Log::new(
            Level::INFO,
            "prove retained generation after all-seat restart".to_owned(),
        )
        .into(),
        true,
    )
    .await?;
    network.ensure_blocks(TARGET_FIRST).await?;
    let (_, chain) = read_on_dedicated_thread({
        let admin = admin.clone();
        let network_id = network.network_id();
        move || {
            read_contiguous_finality_chain(
                &admin,
                network_id,
                signed_genesis_hash,
                TARGET_FIRST,
                root_scope,
            )
        }
    })
    .await
    .wrap_err("restarted retained-generation finality worker failed")?;
    verify_committee_observation(&chain, &restarted, cancelled, CUTOFF)?;
    let successor = chain
        .last()
        .ok_or_else(|| eyre!("retained generation did not certify its successor"))?;
    verify_equal_vote_context(successor, genesis_voters)?;
    let current = &successor.commitment().schedule.current;
    ensure!(
        genesis_voters.len() == 4
            && chain.iter().any(|block| {
                block.height() == CUTOFF && block.block_hash() == cutoff.block_hash()
            })
            && successor.height() == TARGET_FIRST
            && current.authorization.authority_generation == 0
            && current.authorization.epoch == 2
            && current == &boundary.next,
        "restarted successor must use the exact retained generation and ordered original four seats"
    );
    verify_paid_successor(
        &chain,
        cutoff,
        &cancelled.eligibility.xor_asset_definition_id,
        &transaction,
    )?;
    let fresh = read_validator_committee(admin, 3).await?;
    verify_committee_observation(&chain, &fresh, replacement, TARGET_FIRST)?;
    ensure!(
        fresh.selected.as_ref().is_some_and(|row| {
            row.transition.preparation == *replacement && row.transition.outcome.is_none()
        }),
        "retained-generation restart must preserve the exact fresh E+3 preparation"
    );
    Ok(transaction)
}

/// A paid business refusal must come from the expected instruction invariant.
fn matches_paid_outcome(
    result: &iroha::data_model::transaction::TransactionResult,
    rejection: Option<&str>,
) -> bool {
    use iroha::data_model::{ValidationFail, transaction::error::TransactionRejectionReason};

    match (&result.0, rejection) {
        (Ok(_), None) => true,
        (
            Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                InstructionExecutionError::InvariantViolation(message),
            ))),
            Some(expected),
        ) => &message[..] == expected,
        _ => false,
    }
}

#[test]
fn paid_outcome_requires_the_exact_instruction_invariant() {
    use iroha::data_model::{
        ValidationFail,
        transaction::{TransactionResult, error::TransactionRejectionReason},
    };

    let reason = "stake position not found";
    let failure =
        |error| TransactionResult::new(Err(TransactionRejectionReason::Validation(error)));
    let refused = failure(ValidationFail::InstructionFailed(
        InstructionExecutionError::InvariantViolation(reason.into()),
    ));
    assert!(matches_paid_outcome(&refused, Some(reason)));
    assert!(!matches_paid_outcome(&refused, Some("position not found")));
    assert!(!matches_paid_outcome(&refused, None));
    for other in [
        ValidationFail::NotPermitted(reason.into()),
        ValidationFail::InstructionFailed(InstructionExecutionError::Conversion(reason.into())),
        ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
            format!("{reason} in another operation").into(),
        )),
    ] {
        assert!(!matches_paid_outcome(&failure(other), Some(reason)));
    }
    let applied = TransactionResult::new(Ok(Vec::new()));
    assert!(matches_paid_outcome(&applied, None));
    assert!(!matches_paid_outcome(&applied, Some(reason)));
}

/// Match the actual fee debit and signed input in a certified single-input block.
fn verify_paid_input(
    proof: &CertifiedBlock,
    xor: &AssetDefinitionId,
    submitted: &SignedTransaction,
    rejection: Option<&str>,
) -> Result<()> {
    let block = proof.block();
    let Some(input @ TransactionEntrypoint::External(transaction)) = block.network_entrypoint_at(0)
    else {
        return Err(eyre!("missing external paid work"));
    };
    ensure!(
        block.network_entrypoint_count() == 1 && transaction == submitted,
        "expected exactly the newly signed paid input"
    );
    let (_, output) = block
        .network_output_at(0)
        .ok_or_else(|| eyre!("paid input lost its paid Network output"))?;
    ensure!(
        matches_paid_outcome(&output.result, rejection),
        "unexpected paid execution outcome at height {}",
        proof.height()
    );
    committee_slashing::paid_burn(
        input,
        output.result.nexus_fee_receipt(),
        proof.height(),
        xor,
    )?;
    Ok(())
}

/// Join independently verified prefixes by certified result and compare the
/// complete authorization, ordered roster, generation and installed beacon.
fn verify_paid_successor(
    chain: &[CertifiedBlock],
    cutoff: &CertifiedBlock,
    xor: &AssetDefinitionId,
    submitted: &SignedTransaction,
) -> Result<()> {
    let index = usize::try_from(cutoff.height())?;
    let successor = chain
        .get(index)
        .ok_or_else(|| eyre!("missing paid boundary successor"))?;
    let boundary = cutoff
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("missing certified epoch boundary"))?;
    ensure!(
        index > 0
            && chain[index - 1].id() == cutoff.id()
            && chain[index - 1].block_hash() == cutoff.block_hash()
            && successor.height() == cutoff.height() + 1
            && successor.commitment().schedule.current == boundary.next,
        "paid successor does not extend the exact certified epoch decision"
    );
    verify_paid_input(successor, xor, submitted, None)
}

/// Honest peers may store different exact quorums for the same certified result.
/// Match the status attachment byte-for-byte against its own peer's verified prefix.
fn verify_selection_attachment(
    local_chain: &[CertifiedBlock],
    selecting: &CertifiedBlock,
    attachment: &NativeFinalityArtifact,
) -> Result<()> {
    let local = local_chain
        .iter()
        .find(|block| block.height() == selecting.height())
        .ok_or_else(|| eyre!("missing local selecting certificate"))?;
    ensure!(
        local.id() == selecting.id() && local.block_hash() == selecting.block_hash(),
        "committee selection differs across certified histories"
    );
    let artifact = NativeFinalityArtifact::from_block(local.block(), finality_limits())
        .map_err(|error| eyre!(error))?;
    ensure!(
        &artifact == attachment,
        "committee status must retain the exact local selecting certificate"
    );
    Ok(())
}

/// The status can predate the end of a retrieved prefix. Match both local
/// artifacts at their own heights, including observations made before a paid successor.
fn verify_committee_observation(
    chain: &[CertifiedBlock],
    status: &iroha::data_model::nexus::ValidatorCommitteeStatusV1,
    frozen: &ValidatorCommitteePreparationV1,
    observed: u64,
) -> Result<()> {
    let at = |height| {
        chain
            .iter()
            .find(|block| block.height() == height)
            .ok_or_else(|| eyre!("missing certified observation height {height}"))
    };
    let selecting = at(frozen.selection_height)?;
    let latest = at(observed)?;
    let selected = status
        .selected
        .as_ref()
        .ok_or_else(|| eyre!("missing selected committee"))?;
    ensure!(
        status.network_id == frozen.network_id
            && status.target_epoch == frozen.target_epoch
            && selected.transition.preparation == *frozen
            && NativeFinalityArtifact::from_block(latest.block(), finality_limits())
                .map_err(|error| eyre!(error))?
                == status.latest_finality,
        "committee observation differs from its certified tip or frozen target"
    );
    verify_selection_attachment(chain, selecting, &selected.selecting_finality)?;
    iroha_core::validator_committee_evidence::validate_validator_committee_selection_binding_v1(
        &selected.transition,
        selecting,
        latest,
        frozen.target_epoch,
    )
    .map_err(|error| eyre!(error))
}

fn ranked_target(
    preparation: &ValidatorCommitteePreparationV1,
    pool: &BTreeSet<PeerId>,
    lower_bond: Option<&BTreeSet<PeerId>>,
    seats: usize,
) -> BTreeSet<PeerId> {
    let mut ranked = pool
        .iter()
        .map(|peer| {
            // Independent reproduction of the public, network/epoch-bound election rank.
            let identity = norito::encode_canonical(peer).expect("canonical candidate");
            let rank: [u8; 32] = Hash::new_from_chunks(&[
                b"iroha:validator-seat:v1",
                &[0],
                preparation.network_id.as_bytes(),
                &preparation.selection_epoch.to_le_bytes(),
                &preparation.target_epoch.to_le_bytes(),
                &preparation.election_seed,
                &identity,
            ])
            .into();
            // Baseline elections use rank across the entire eligible pool. In self-only
            // Phragmén fixtures, 2,000 XOR newcomers precede the 1,000 XOR founders.
            (
                lower_bond.is_some_and(|group| group.contains(peer)),
                rank,
                peer.clone(),
            )
        })
        .collect::<Vec<_>>();
    ranked.sort();
    ranked
        .into_iter()
        .take(seats)
        .map(|(_, _, peer)| peer)
        .collect()
}

/// Only the new operators signed delegation terms. One will be at capacity
/// throughout the pending withdrawal. The other can still quote the treasury bond.
#[cfg(unix)]
fn returning_seats(target: &[PeerId], genesis: &BTreeSet<PeerId>) -> Result<BTreeSet<PeerId>> {
    let opted_in = target
        .iter()
        .filter(|peer| !genesis.contains(*peer))
        .take(2)
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(
        opted_in.len() == 2,
        "returning voters need distinct opted-in nomination and treasury targets"
    );
    let survivors = opted_in
        .iter()
        .chain(target.iter().filter(|peer| !opted_in.contains(*peer)))
        .take(4)
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(
        survivors.len() == 4,
        "return election must retain four distinct seats"
    );
    Ok(survivors)
}

#[cfg(unix)]
#[test]
fn return_election_keeps_independent_delegation_capacity_for_both_reads() -> Result<()> {
    let peers = (1_u8..=7)
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], iroha::crypto::Algorithm::Ed25519);
            PeerId::new(key.public_key().clone())
        })
        .collect::<Vec<_>>();
    let genesis = peers[..4].iter().cloned().collect::<BTreeSet<_>>();
    let survivors = returning_seats(&peers, &genesis)?;
    assert_eq!(
        survivors,
        BTreeSet::from([0, 1, 4, 5].map(|i| peers[i].clone()))
    );
    assert!(returning_seats(&peers[..5], &genesis).is_err());
    assert!(returning_seats(&peers[..4], &genesis).is_err());
    Ok(())
}

fn validator_xor_escrow(
    genesis: &iroha_genesis::GenesisBlock,
    xor: &AssetDefinitionId,
) -> Result<AssetId> {
    let fee_asset: AssetDefinitionId = defaults::nexus::fees::fee_asset_id().parse()?;
    ensure!(
        fee_asset == *xor && SumeragiNposParameters::default().xor_asset_definition_id == *xor,
        "fee, staking and NPoS defaults must select the same canonical XOR"
    );
    let mut definitions = 0;
    let mut signed_npos = 0;
    let mut registrations = 0;
    let mut alice_funded = false;
    let mut escrow = None;
    for transaction in genesis.0.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            continue;
        };
        for instruction in instructions {
            if let Some(iroha::data_model::isi::RegisterBox::AssetDefinition(register)) =
                instruction
                    .as_any()
                    .downcast_ref::<iroha::data_model::isi::RegisterBox>()
                && register.object.id == *xor
            {
                definitions += 1;
                ensure!(
                    register.object.spec == iroha_primitives::numeric::NumericSpec::fractional(9),
                    "signed XOR definition must have its canonical fractional quantity"
                );
            }
            if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>()
                && let Parameter::Custom(custom) = set.inner()
                && custom.id() == &SumeragiNposParameters::parameter_id()
            {
                signed_npos += 1;
                let parameters = SumeragiNposParameters::from_custom_parameter(custom)?
                    .ok_or_else(|| eyre!("signed genesis NPoS parameters are invalid"))?;
                ensure!(
                    parameters.xor_asset_definition_id == *xor,
                    "signed NPoS parameters bind a foreign staking asset"
                );
            }
            if let Some(registration) = instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
            {
                registrations += 1;
                ensure!(
                    registration.monetary_plan.source_asset.definition() == xor
                        && registration.monetary_plan.destination_asset.definition() == xor
                        && registration.monetary_plan.amount == registration.initial_stake,
                    "signed validator bond must transfer exact canonical XOR principal"
                );
                if let Some(existing) = &escrow {
                    ensure!(
                        existing == &registration.monetary_plan.destination_asset,
                        "genesis validator bonds must share the exact XOR escrow"
                    );
                } else {
                    escrow = Some(registration.monetary_plan.destination_asset.clone());
                }
            }
            if let Some(iroha::data_model::isi::MintBox::Asset(mint)) =
                instruction
                    .as_any()
                    .downcast_ref::<iroha::data_model::isi::MintBox>()
                && mint.destination.definition() == xor
                && mint.destination.account() == &*ALICE_ID
            {
                alice_funded = true;
            }
        }
    }
    ensure!(
        definitions == 1 && signed_npos == 1 && registrations == 4 && alice_funded,
        "signed genesis must define one canonical XOR, bind NPoS, fund XOR and bond all four voters"
    );
    escrow.ok_or_else(|| eyre!("signed genesis has no exact validator XOR escrow"))
}

fn admit_candidates(
    admin: &Client,
    candidates: &[Operator],
    nominated: bool,
    network_id: NetworkId,
    xor: &AssetDefinitionId,
    escrow: &AssetId,
) -> Result<()> {
    let parameters = admin.client().query_single(FindParameters)?;
    ensure!(
        !parameters
            .custom()
            .contains_key(&ValidationFeePolicyRegistryV1::parameter_id()),
        "this custody scenario requires no enacted validation-fee policy"
    );
    let funding = candidates
        .iter()
        .flat_map(|operator| {
            [
                Register::account(Account::new(operator.account.clone())).into(),
                Transfer::asset_quantity(
                    AssetId::new(xor.clone(), ALICE_ID.clone()),
                    10_000_u64,
                    operator.account.clone(),
                )
                .into(),
            ]
        })
        .collect::<Vec<InstructionBox>>();
    committee_status::submit_and_observe_until(admin, admin, Instant::now() + WAIT, |bounded| {
        bounded.submit_all(funding, FeePaymentIntent::authority(Vec::new(), None))
    })?;
    let mut terms = committee_staking::nomination_terms()?;
    if nominated {
        ensure!(candidates.len() == 4, "expected exactly four challengers");
        // The election recipe changes ranking only. Each nominee signs enough
        // capacity for the one 100 XOR lot its distinct nominator will sign.
        terms.insert(DelegationContract::LIMIT.parse()?, 100_000_000_000_u64);
    }
    for (index, operator) in candidates.iter().enumerate() {
        let stake = if nominated {
            [2_000_u64, 1_510, 1_500, 1_550][index]
        } else {
            2_000_u64
        };
        let inclusion_height =
            committee_status::height_until_blocking(admin, Instant::now() + WAIT)? + 1;
        ensure!(
            inclusion_height < SELECTION,
            "candidate missed the unfrozen selecting prestate"
        );
        let registration = RegisterPublicLaneValidator {
            lane_id: LaneId::SINGLE,
            validator: operator.account.clone(),
            peer_id: operator.peer.clone(),
            stake_account: operator.account.clone(),
            initial_stake: stake.into(),
            metadata: terms.clone(),
            monetary_plan: PublicLaneMonetaryPlanV1 {
                network_scope: PublicLaneMonetaryScopeV1::Network(network_id),
                valid_until_height: SELECTION - 1,
                source_asset: AssetId::new(xor.clone(), operator.account.clone()),
                destination_asset: escrow.clone(),
                amount: stake.into(),
                precondition: PublicLaneMonetaryPreconditionV1::Registration(
                    PublicLaneMonetaryRegistrationV1 {
                        activation_height: TARGET_FIRST,
                    },
                ),
            },
        };
        let authorization =
            PublicLaneCandidateAuthorization::new(network_id, registration.clone(), TARGET_FIRST);
        let candidate = RegisterPublicLaneCandidate {
            registration,
            activation_height: TARGET_FIRST,
            proof_of_possession: operator.pop.clone(),
            peer_signature: SignatureOf::try_new(
                operator.consensus_key.private_key(),
                &authorization,
            )?,
        };
        committee_status::submit_and_observe_until(
            &operator.client,
            admin,
            Instant::now() + WAIT,
            |bounded| bounded.submit(candidate, FeePaymentIntent::authority(Vec::new(), None)),
        )
        .wrap_err_with(|| format!("candidate {} admission failed", operator.peer))?;
    }
    if nominated {
        // Alice backs A and B. A second owner backs C. D relies on its own stake.
        for (client, staker, nominee) in [
            (admin, &*ALICE_ID, &candidates[0]),
            (admin, &*ALICE_ID, &candidates[1]),
            (
                &candidates[3].client,
                &candidates[3].account,
                &candidates[2],
            ),
        ] {
            let bond = BondPublicLaneStake {
                lane_id: LaneId::SINGLE,
                validator: nominee.account.clone(),
                staker: staker.clone(),
                amount: 100_u64.into(),
                metadata: terms.clone(),
                monetary_plan: PublicLaneMonetaryPlanV1 {
                    network_scope: PublicLaneMonetaryScopeV1::Network(network_id),
                    valid_until_height: SELECTION - 1,
                    source_asset: AssetId::new(xor.clone(), staker.clone()),
                    destination_asset: escrow.clone(),
                    amount: 100_u64.into(),
                    precondition: PublicLaneMonetaryPreconditionV1::Bond(
                        PublicLaneMonetaryBondV1 {
                            peer_id: nominee.peer.clone(),
                            activation_height: TARGET_FIRST,
                        },
                    ),
                },
            };
            committee_status::submit_and_observe_until(
                client,
                admin,
                Instant::now() + WAIT,
                |bounded| bounded.submit(bond, FeePaymentIntent::authority(Vec::new(), None)),
            )
            .wrap_err_with(|| format!("nomination for {} failed", nominee.peer))?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProgressAction {
    Complete,
    AwaitCatchup,
    SubmitAt(u64),
}

/// Spend one progress transaction only after every voter has applied the prior one.
fn progress_action(
    heights: &[u64],
    target: u64,
    pending_height: Option<u64>,
) -> Result<ProgressAction> {
    let minimum = *heights
        .iter()
        .min()
        .ok_or_else(|| eyre!("no progress voters"))?;
    let maximum = *heights.iter().max().expect("nonempty voter heights");
    if minimum >= target {
        return Ok(ProgressAction::Complete);
    }
    if maximum >= target
        || minimum != maximum
        || pending_height.is_some_and(|height| minimum < height)
    {
        return Ok(ProgressAction::AwaitCatchup);
    }
    Ok(ProgressAction::SubmitAt(
        minimum
            .checked_add(1)
            .ok_or_else(|| eyre!("progress height overflow"))?,
    ))
}

/// Liability windows can end mid-epoch. Retain the signed first successor even
/// when more payments follow it before the next checkpoint. AMX owns its SDK receipts.
#[derive(Default)]
struct ProgressWindow {
    next_tick: u64,
    successors: BTreeMap<u64, Box<SignedTransaction>>,
}

impl ProgressWindow {
    fn record_submission(&mut self, height: u64, input: Box<SignedTransaction>) -> Result<()> {
        if height > 1 && height % EPOCH == 1 {
            ensure!(
                height <= MAX_QUALIFICATION_HEIGHT && !self.successors.contains_key(&height),
                "unexpected or duplicate paid successor at height {height}"
            );
            self.successors.insert(height, input);
        }
        Ok(())
    }

    fn paid_input(&self, height: u64) -> Result<&SignedTransaction> {
        self.successors
            .get(&height)
            .map(Box::as_ref)
            .ok_or_else(|| eyre!("missing original signed input at height {height}"))
    }

    #[cfg(unix)]
    fn finish_liability_window(&mut self, window: Self) -> Result<u64> {
        for (height, input) in window.successors {
            self.record_submission(height, input)?;
        }
        Ok(window.next_tick)
    }
}

async fn advance_to_height(
    network: &Network,
    voters: &[PeerId],
    target: u64,
) -> Result<ProgressWindow> {
    advance_to_height_with_workload(network, voters, target, None).await
}
async fn advance_to_height_with_workload(
    network: &Network,
    voters: &[PeerId],
    target: u64,
    workload: Option<&rotation_payments::CustomerWorkload>,
) -> Result<ProgressWindow> {
    advance_progress_window(
        network,
        voters,
        target,
        target,
        0,
        workload,
        Instant::now() + WAIT,
    )
    .await
}

/// Wait for every voter at the checkpoint while preserving the signed progress sequence.
async fn advance_progress_window(
    network: &Network,
    voters: &[PeerId],
    checkpoint: u64,
    target: u64,
    tick: u64,
    workload: Option<&rotation_payments::CustomerWorkload>,
    deadline: Instant,
) -> Result<ProgressWindow> {
    let peers = exact_process_roster(network, voters)?;
    let clients = peers
        .iter()
        .map(|peer| peer.client().client().clone())
        .collect::<Vec<_>>();
    let mut pending_height = None;
    let mut window = ProgressWindow {
        next_tick: tick,
        ..ProgressWindow::default()
    };
    loop {
        let heights = committee_status::heights_until(&clients, deadline).await?;
        ensure!(
            Instant::now() < deadline,
            "current validator quorum stalled before height {checkpoint}; heights={heights:?}"
        );
        match progress_action(&heights, checkpoint, pending_height)? {
            ProgressAction::Complete => return Ok(window),
            ProgressAction::AwaitCatchup => {}
            ProgressAction::SubmitAt(height) => {
                let client = peers[usize::try_from(window.next_tick)? % peers.len()].client();
                if let Some(workload) = workload {
                    workload.submit(&client, height, deadline).await?;
                    pending_height = Some(height);
                } else {
                    let message = format!(
                        "committee transition progress {target}:{}",
                        window.next_tick
                    );
                    pending_height = Some(height);
                    let submitted = committee_status::submit_async_until(
                        client.client().clone(),
                        deadline,
                        |bounded| async move {
                            let account = bounded.account_client()?;
                            let mut payload = account.prepare_transaction(
                                iroha::client::AccountTransactionDraft::new(
                                    vec![Log::new(Level::INFO, message)],
                                    FeePaymentIntent::authority(Vec::new(), None),
                                    Metadata::default(),
                                ),
                            )?;
                            let quote =
                                committee_status::quote_fees_until(&account, &payload, deadline)
                                    .await?;
                            ensure!(
                                payload
                                    .fee_payment
                                    .has_same_payer_and_gas_bound(&quote.intent),
                                "progress fee quote changed the signed payer"
                            );
                            payload.fee_payment = quote.intent;
                            let transaction = account.sign_transaction(payload)?;
                            account.submit_transaction_and_wait(&transaction).await?;
                            Ok::<_, eyre::Report>(Box::new(transaction))
                        },
                    )
                    .await
                    .wrap_err("committee progress transaction failed")?;
                    window.record_submission(height, submitted)?;
                }
                window.next_tick += 1;
            }
        }
        sleep(POLL).await;
    }
}

fn exact_process_roster<'a>(
    network: &'a Network,
    roster: &[PeerId],
) -> Result<Vec<&'a NetworkPeer>> {
    let peers = network
        .validators()
        .iter()
        .chain(network.committee_validators());
    let mut ordered = Vec::with_capacity(roster.len());
    for validator in roster {
        let peer = peers
            .clone()
            .find(|peer| peer.id() == *validator)
            .ok_or_else(|| eyre!("authenticated committee lacks a disposable process"))?;
        ordered.push(peer);
    }
    ensure!(
        ordered.len() == roster.len()
            && roster.iter().collect::<BTreeSet<_>>().len() == roster.len(),
        "committee process roster is not an exact one-to-one mapping"
    );
    Ok(ordered)
}

async fn advance_exact_rotation_phase_with_workload(
    network: &Network,
    voters: &[PeerId],
    height: u64,
    deadline: Instant,
    workload: Option<&rotation_payments::CustomerWorkload>,
) -> Result<()> {
    ensure!(
        exact_quorum(voters.len()).is_ok(),
        "rotation phase requires an exact current quorum geometry"
    );
    let peers = exact_process_roster(network, voters)?;
    let mut before = Vec::with_capacity(peers.len());
    for peer in &peers {
        before.push(committee_status::height_until(peer.client().client(), deadline).await?);
    }
    ensure!(
        before.iter().all(|observed| *observed == height - 1),
        "rotation DKG phase h{height} started after a voter passed its predecessor: {before:?}"
    );
    let client = peers[0].client();
    if let Some(workload) = workload {
        workload.submit(&client, height, deadline).await?;
    } else {
        read_on_dedicated_thread(move || {
            committee_status::submit_until(&client, deadline, |bounded| {
                bounded.submit(
                    Log::new(Level::INFO, format!("rotation DKG exact phase h{height}")),
                    FeePaymentIntent::authority(Vec::new(), None),
                )
            })
        })
        .await
        .wrap_err("rotation DKG phase submit worker failed")?;
    }
    loop {
        let mut observed = Vec::with_capacity(peers.len());
        for peer in &peers {
            observed.push(committee_status::height_until(peer.client().client(), deadline).await?);
        }
        ensure!(
            observed.iter().all(|current| *current <= height),
            "rotation DKG phase h{height} was overtaken: {observed:?}"
        );
        if observed.iter().all(|current| *current == height) {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "rotation DKG phase h{height} did not finalize on all current voters: {observed:?}"
        );
        sleep(POLL).await;
    }
}

async fn advance_exact_genesis_phase(
    network: &Network,
    height: u64,
    deadline: Instant,
) -> Result<()> {
    advance_exact_genesis_phase_with_workload(network, height, deadline, None).await
}
async fn advance_exact_genesis_phase_with_workload(
    network: &Network,
    height: u64,
    deadline: Instant,
    workload: Option<&rotation_payments::CustomerWorkload>,
) -> Result<()> {
    ensure!(
        (2..=4).contains(&height),
        "invalid genesis DKG phase height"
    );
    let mut before = Vec::new();
    for peer in network.validators() {
        before.push(committee_status::height_until(peer.client().client(), deadline).await?);
    }
    ensure!(
        before.iter().all(|observed| *observed == height - 1),
        "genesis DKG phase h{height} started after a peer passed its predecessor: {before:?}"
    );
    let client = network.validators()[0].client();
    if let Some(workload) = workload {
        workload.submit(&client, height, deadline).await?;
    } else {
        read_on_dedicated_thread(move || {
            committee_status::submit_until(&client, deadline, |bounded| {
                bounded.submit(
                    Log::new(Level::INFO, format!("genesis DKG exact phase h{height}")),
                    FeePaymentIntent::authority(Vec::new(), None),
                )
            })
        })
        .await
        .wrap_err("genesis DKG phase submit worker failed")?;
    }
    loop {
        let mut observed = Vec::new();
        for peer in network.validators() {
            observed.push(committee_status::height_until(peer.client().client(), deadline).await?);
        }
        ensure!(
            observed.iter().all(|current| *current <= height),
            "genesis DKG phase h{height} was overtaken: {observed:?}"
        );
        if observed.iter().all(|current| *current == height) {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "genesis DKG phase h{height} did not finalize on all four seats: {observed:?}"
        );
        sleep(POLL).await;
    }
}

fn read_genesis_dkg_finality_chain(
    client: &Client,
    network_id: NetworkId,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
    end: u64,
    deadline: Instant,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
) -> Result<NativeFinalityJournal> {
    ensure!(
        (2..=4).contains(&end),
        "genesis DKG phase must have actual H2–H4 finality"
    );
    Ok(read_contiguous_finality_chain_until(
        client,
        network_id,
        signed_genesis_hash,
        end,
        deadline,
        root_scope,
    )?
    .0)
}

fn read_contiguous_finality_chain(
    client: &Client,
    network_id: NetworkId,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
    end: u64,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
) -> Result<(NativeFinalityJournal, Vec<CertifiedBlock>)> {
    read_contiguous_finality_chain_until(
        client,
        network_id,
        signed_genesis_hash,
        end,
        Instant::now() + WAIT,
        root_scope,
    )
}

// One canonical reader implementation serves fresh observations and callers
// that already own an enclosing deadline; it never replenishes that deadline.
fn read_contiguous_finality_chain_until(
    client: &Client,
    network_id: NetworkId,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
    end: u64,
    deadline: Instant,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
) -> Result<(NativeFinalityJournal, Vec<CertifiedBlock>)> {
    let source = client.client().with_request_deadline(deadline);
    finality_chain_from_proofs(
        client.client().chain(),
        network_id,
        signed_genesis_hash,
        end,
        deadline,
        interval_finality_fetch(&source, end, root_scope),
        root_scope,
    )
}

// Each request retains at most 64 actual full-proof DTOs. Consumed rows move into
// the existing native journal; they are never copied to a second authority graph.
// TODO: close the fixture's existing SDK DTO/journal metadata funding obligation.
fn interval_finality_fetch(
    client: &iroha::client::Client,
    end: u64,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
) -> impl FnMut(NonZeroU64) -> Result<iroha::data_model::sumeragi_finality::SumeragiFinalityProof> + '_
{
    interval_finality_fetch_with(end, move |from, to| {
        client.get_sumeragi_finality_interval(from, to, root_scope)
    })
}
fn interval_finality_fetch_with<'a>(
    end: u64,
    mut fetch: impl FnMut(
        NonZeroU64,
        NonZeroU64,
    )
        -> Result<Vec<iroha::data_model::sumeragi_finality::SumeragiFinalityProof>>
    + 'a,
) -> impl FnMut(NonZeroU64) -> Result<iroha::data_model::sumeragi_finality::SumeragiFinalityProof> + 'a
{
    let mut rows = Vec::new().into_iter();
    let mut next = None;
    move |height| {
        ensure!(
            height.get() <= end,
            "interval source exceeds original final target"
        );
        if let Some(expected) = next {
            ensure!(
                height.get() == expected,
                "interval source requires its exact next original row"
            );
        }
        if rows.len() == 0 {
            let to = height.get().saturating_add(63).min(end);
            let batch = fetch(height, NonZeroU64::new(to).expect("positive final target"))?;
            ensure!(
                batch.len() as u64 == to - height.get() + 1,
                "interval source must retain every exact original row"
            );
            rows = batch.into_iter();
        }
        let proof = rows
            .next()
            .ok_or_else(|| eyre!("interval source has no original next row"))?;
        ensure!(
            proof.height() == height.get(),
            "interval source substituted its original row"
        );
        next = height.get().checked_add(1);
        Ok(proof)
    }
}

fn finality_chain_from_proofs(
    chain_id: &iroha_model_base::chain::ChainId,
    network_id: NetworkId,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
    end: u64,
    deadline: Instant,
    mut fetch: impl FnMut(
        NonZeroU64,
    ) -> Result<iroha::data_model::sumeragi_finality::SumeragiFinalityProof>,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
) -> Result<(NativeFinalityJournal, Vec<CertifiedBlock>)> {
    ensure!(
        (2..=MAX_QUALIFICATION_HEIGHT).contains(&end),
        "committee proof cut exceeds its explicit disposable bound"
    );
    ensure!(
        network_id.into_genesis_hash() == signed_genesis_hash,
        "network differs from independent signed genesis"
    );
    let limits = finality_limits();
    let mut journal = NativeFinalityJournal { blocks: Vec::new() };
    let mut source_bytes = 0_usize;
    // Move each exact canonical carrier from the bounded public interval endpoint.
    // Candidate proof metadata never chooses the committee or substitutes for the
    // complete, independently genesis-anchored journal verification below.
    for height in 1..=end {
        ensure!(
            Instant::now() < deadline,
            "committee proof retrieval deadline elapsed"
        );
        let proof = fetch(NonZeroU64::new(height).expect("prefix starts at one"))?;
        ensure!(
            proof.height() == height,
            "committee proof differs from requested height"
        );
        ensure!(
            !proof.block_wire.is_empty() && proof.block_wire.len() <= limits.block_bytes,
            "committee proof exceeds its block source bound"
        );
        source_bytes = source_bytes
            .checked_add(proof.block_wire.len())
            .ok_or_else(|| eyre!("committee proof source size overflow"))?;
        ensure!(
            source_bytes <= limits.journal_bytes,
            "committee proof exceeds its journal source bound"
        );
        proof.decode_checked(root_scope.into())?;
        journal.blocks.push(NativeFinalityArtifact {
            block_wire: proof.block_wire,
        });
    }
    let blocks =
        authenticate_finality_journal(&journal, chain_id, network_id, end, deadline, root_scope)?;
    Ok((journal, blocks))
}

fn verify_frozen_target(
    next: &iroha::data_model::sumeragi::epoch::ValidatorEpochAuthorizationV1,
    target: &ValidatorCommitteePreparationV1,
) -> Result<()> {
    ensure!(
        (next.epoch, next.first_height, next.last_height)
            == (target.target_epoch, target.first_height, target.last_height)
            && next.transition_id == target.transition_id().map_err(|error| eyre!(error))?,
        "boundary does not decide its frozen E+2 target"
    );
    Ok(())
}

// Both the original fresh reader and the growing journal run the same complete
// native verifier. Earlier rows never acquire authority from being retained.
fn authenticate_finality_journal(
    journal: &NativeFinalityJournal,
    chain_id: &iroha_model_base::chain::ChainId,
    network_id: NetworkId,
    end: u64,
    deadline: Instant,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
) -> Result<Vec<CertifiedBlock>> {
    let limits = finality_limits();
    let cursor = NativeJournalCursor::new(
        chain_id.clone(),
        network_id,
        root_scope,
        limits,
        &iroha_allocation::AllocationBudget::new(limits.allocated_bytes),
    )
    .map_err(|error| eyre!(error))?;
    let blocks = with_verified_native_journal(
        journal.into(),
        chain_id,
        &network_id,
        limits,
        cursor.allocation_budget(),
        |reader| {
            if reader.root_scope() != root_scope {
                return Err(
                    "committee history differs from its original signed genesis root scope".into(),
                );
            }
            reader
                .walk(1, end)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(iroha_core::sumeragi::native_journal::NativeJournalError::History)
        },
    )
    .map_err(|error| eyre!(error))?;
    // Native journal verification authenticates each result and its parent.
    // Also join the two distinct boundary certificates for every attempt,
    // including later decisions while the slash liability runs down.
    let mut frozen: Option<&ValidatorCommitteePreparationV1> = None;
    for block in &blocks {
        let schedule = &block.commitment().schedule;
        let Some(boundary) = &schedule.boundary else {
            continue;
        };
        let next = &boundary.next.authorization;
        if let Some(target) = frozen {
            target
                .validate_against_preparing_authorization(&schedule.current.authorization)
                .map_err(|error| eyre!(error))?;
            verify_frozen_target(next, target)?;
            match next.decision {
                ValidatorEpochDecisionV1::Activate => {
                    let session = target.beacon_session_id().map_err(|error| eyre!(error))?;
                    ensure!(
                        next.authority_generation == target.authority_generation
                            && boundary.next.committee == target.committee
                            && matches!(&next.beacon, iroha::data_model::sumeragi::epoch::BeaconEpochBindingV1::Installed(binding)
                            if binding.session_id == session),
                        "activation substituted the frozen generation, roster or beacon"
                    );
                }
                ValidatorEpochDecisionV1::RetainAndCancel => {
                    ensure!(
                        boundary.next.committee == schedule.current.committee
                            && next.authority_generation
                                == schedule.current.authorization.authority_generation
                            && next.beacon == schedule.current.authorization.beacon,
                        "cancellation changed incumbent custody"
                    );
                }
                _ => return Err(eyre!("pending target lacks a certified disposition")),
            }
        } else {
            ensure!(
                next.decision == ValidatorEpochDecisionV1::Retain,
                "committee decision lacks a preceding selection certificate"
            );
        }
        frozen = boundary.preparation.as_ref();
    }
    ensure!(
        Instant::now() < deadline,
        "committee proof verification deadline elapsed"
    );
    Ok(blocks)
}

// A terminal ceremony callback owns its original base and every acquired suffix
// row. Only actual new heights are requested; failure drops those original owners
// rather than resetting quotas, truncating for retry or refetching old frames.
// TODO: fund HTTP/DTO graphs and journal metadata/codec scratch independently;
// unchanged source bounds and native decoder counters are not full pool custody.
fn append_contiguous_finality_chain_until(
    client: &Client,
    network_id: NetworkId,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
    journal: NativeFinalityJournal,
    end: u64,
    deadline: Instant,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
) -> Result<NativeFinalityJournal> {
    let source = client.client().with_request_deadline(deadline);
    append_finality_chain_from_proofs(
        &FinalityChainOrigin {
            chain_id: client.client().chain(),
            network_id,
            signed_genesis_hash,
            root_scope,
        },
        journal,
        end,
        deadline,
        interval_finality_fetch(&source, end, root_scope),
    )
}

struct FinalityChainOrigin<'a> {
    chain_id: &'a iroha_model_base::chain::ChainId,
    network_id: NetworkId,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
    root_scope: iroha::data_model::block::consensus::SumeragiRootScope,
}

fn append_finality_chain_from_proofs(
    origin: &FinalityChainOrigin<'_>,
    journal: NativeFinalityJournal,
    end: u64,
    deadline: Instant,
    fetch: impl FnMut(NonZeroU64) -> Result<iroha::data_model::sumeragi_finality::SumeragiFinalityProof>,
) -> Result<NativeFinalityJournal> {
    let FinalityChainOrigin {
        chain_id,
        network_id,
        signed_genesis_hash,
        root_scope,
    } = *origin;

    let base = u64::try_from(journal.blocks.len())?;
    ensure!(
        base >= 2 && base < end,
        "rotation phase must extend an original H2+ journal"
    );
    extend_finality_chain_from_proofs(
        &FinalityChainOrigin {
            chain_id,
            network_id,
            signed_genesis_hash,
            root_scope,
        },
        journal,
        end,
        deadline,
        fetch,
    )
    .map(|(journal, _)| journal)
}

// Staking observations may name the same immutable tip. Every observation still runs
// the complete native verifier; only already acquired physical source rows are retained.
fn extend_finality_chain_from_proofs(
    origin: &FinalityChainOrigin<'_>,
    mut journal: NativeFinalityJournal,
    end: u64,
    deadline: Instant,
    mut fetch: impl FnMut(
        NonZeroU64,
    ) -> Result<iroha::data_model::sumeragi_finality::SumeragiFinalityProof>,
) -> Result<(NativeFinalityJournal, Vec<CertifiedBlock>)> {
    let FinalityChainOrigin {
        chain_id,
        network_id,
        signed_genesis_hash,
        root_scope,
    } = *origin;

    ensure!(
        (2..=MAX_QUALIFICATION_HEIGHT).contains(&end),
        "committee proof cut exceeds its explicit disposable bound"
    );
    ensure!(
        network_id.into_genesis_hash() == signed_genesis_hash,
        "network differs from independent signed genesis"
    );
    ensure!(
        Instant::now() < deadline,
        "committee proof retrieval deadline elapsed"
    );
    let limits = finality_limits();
    journal
        .validate_source(limits)
        .map_err(|error| eyre!(error))?;
    let base = u64::try_from(journal.blocks.len())?;
    ensure!(
        base >= 2 && base <= end,
        "retained observation must preserve or extend its original H2+ journal"
    );
    eprintln!(
        "rotation finality prefix acquisition: base={base} target={end} planned_new_rows={}",
        end - base
    );
    let mut source_bytes = journal.blocks.iter().try_fold(0_usize, |count, artifact| {
        count
            .checked_add(artifact.block_wire.len())
            .ok_or_else(|| eyre!("committee proof source size overflow"))
    })?;
    for height in base + 1..=end {
        ensure!(
            Instant::now() < deadline,
            "committee proof retrieval deadline elapsed"
        );
        let proof = fetch(NonZeroU64::new(height).expect("successors are nonzero"))?;
        ensure!(
            proof.height() == height,
            "committee proof differs from requested height"
        );
        ensure!(
            !proof.block_wire.is_empty() && proof.block_wire.len() <= limits.block_bytes,
            "committee proof exceeds its block source bound"
        );
        source_bytes = source_bytes
            .checked_add(proof.block_wire.len())
            .ok_or_else(|| eyre!("committee proof source size overflow"))?;
        ensure!(
            source_bytes <= limits.journal_bytes,
            "committee proof exceeds its journal source bound"
        );
        proof.decode_checked(root_scope.into())?;
        journal
            .blocks
            .try_reserve(1)
            .map_err(|error| eyre!(error))?;
        journal.blocks.push(NativeFinalityArtifact {
            block_wire: proof.block_wire,
        });
    }
    eprintln!(
        "rotation finality prefix acquired: base={base} target={end} actual_new_rows={}",
        end - base
    );
    let blocks =
        authenticate_finality_journal(&journal, chain_id, network_id, end, deadline, root_scope)?;
    eprintln!("rotation finality prefix verified: tip={end}");
    Ok((journal, blocks))
}

/// One genesis seat's signing credential and the exact catalog that names it.
#[cfg(unix)]
#[derive(norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct SeatCustody {
    validator: PeerId,
    handle: String,
    revision: u64,
    policy_digest: [u8; 32],
    catalog: Vec<u8>,
    credential: Vec<u8>,
}

#[cfg(unix)]
impl Drop for SeatCustody {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.credential);
    }
}

/// Read every seat's own ceremony output and check it against the public session.
#[cfg(unix)]
fn genesis_custody(
    network: &Network,
    dkg: &DisposableGenesisDkgOutput,
) -> Result<Vec<SeatCustody>> {
    let network_id = network.network_id();
    let chain_id = network.chain_id().to_string();
    ensure!(
        dkg.seats.len() == 4,
        "genesis DKG must yield four private seats"
    );
    dkg.seats
        .iter()
        .map(|output| {
            let provider: NativeProviderManifest =
                norito::json::from_slice(&fs::read(&output.provider_path)?)?;
            let expected_digest = global_beacon_partial_signer_public_inventory_digest_v1(
                network_id,
                &[(dkg.public_session.record(), output.signer_index)],
            )?;
            ensure!(
                (
                    provider.signer_index,
                    &provider.validator,
                    &provider.handle,
                    provider.revision,
                    provider.policy_digest
                ) == (
                    output.signer_index,
                    &output.validator,
                    &output.provider_handle,
                    output.provider_revision,
                    expected_digest
                ),
                "genesis provider manifest is not this exact real seat's public inventory"
            );
            let catalog = IrohaRuntimeProviderBindingsV1::with_prepared_beacon_inventory_v1(
                None,
                &chain_id,
                network_id,
                &provider.handle,
                provider.revision,
                provider.policy_digest,
                iroha_config::parameters::defaults::runtime_provider_broker::CREDENTIAL_MAX_MEMORY_BYTES
                    .get(),
            )?
            .export_canonical_v1()?;
            Ok(SeatCustody {
                validator: provider.validator,
                handle: provider.handle,
                revision: provider.revision,
                policy_digest: provider.policy_digest,
                catalog,
                credential: fs::read(&output.credential_path)?,
            })
        })
        .collect()
}

/// Give every stopped validator a broker that holds only its own seat's credential.
#[cfg(unix)]
async fn provision_custody(network: &Network, custody: &[SeatCustody]) -> Result<()> {
    ensure!(
        custody.len() == 4
            && custody
                .iter()
                .map(|seat| &seat.validator)
                .collect::<BTreeSet<_>>()
                .len()
                == 4,
        "genesis custody must hold four distinct seats"
    );
    for seat in custody {
        let peer = network
            .validators()
            .iter()
            .find(|peer| peer.id() == seat.validator)
            .ok_or_else(|| eyre!("DKG output has no real genesis voter"))?;
        peer.provision_disposable_runtime_provider_broker(
            &seat.catalog,
            encode_consensus_threshold_credential_bundle_v1(Some(&seat.credential))?,
            DisposableBeaconProviderBinding {
                handle: seat.handle.clone(),
                revision: seat.revision,
                policy_digest: seat.policy_digest,
            },
        )
        .await?;
    }
    Ok(())
}

#[cfg(unix)]
async fn stage_genesis_brokers(
    network: &Network,
    dkg: &DisposableGenesisDkgOutput,
) -> Result<BTreeMap<PeerId, Vec<u8>>> {
    let custody = genesis_custody(network, dkg)?;
    provision_custody(network, &custody).await?;
    Ok(custody
        .iter()
        .map(|seat| (seat.validator.clone(), seat.catalog.clone()))
        .collect())
}

#[derive(Clone)]
#[cfg(unix)]
struct CurrentCustodyRecord {
    credential_path: PathBuf,
    catalog: Vec<u8>,
}

#[cfg(unix)]
struct PreparedRotation {
    target: Vec<PeerId>,
    prepared: Vec<DisposablePreparedBeaconCustody>,
    dkg: DisposableRotationDkgOutput,
}

/// Bind a certified activation to the actual successful offline ceremony.
#[cfg(unix)]
fn verify_activation(
    next: &iroha::data_model::sumeragi::epoch::ValidatorEpochContextV1,
    frozen: &ValidatorCommitteePreparationV1,
    prepared: &PreparedRotation,
) -> Result<()> {
    use iroha::data_model::sumeragi::epoch::BeaconEpochBindingV1;
    let session = prepared.dkg.public_session.record();
    let auth = &next.authorization;
    ensure!(
        auth.decision == ValidatorEpochDecisionV1::Activate
            && auth.transition_id == frozen.transition_id().map_err(|error| eyre!(error))?
            && auth.authority_generation == frozen.authority_generation
            && auth.epoch == frozen.target_epoch
            && auth.first_height == frozen.first_height
            && auth.last_height == frozen.last_height
            && next.committee == frozen.committee
            && next
                .committee
                .iter()
                .map(|seat| &seat.validator)
                .eq(&prepared.target)
            && matches!(&auth.beacon, BeaconEpochBindingV1::Installed(binding)
                if binding.session_id == session.session_id
                    && binding.transcript_hash == session.transcript_hash),
        "certified activation differs from the frozen committee or its provisioned beacon"
    );
    Ok(())
}

#[cfg(unix)]
fn genesis_current_custody(
    dkg: &DisposableGenesisDkgOutput,
    catalogs: &BTreeMap<PeerId, Vec<u8>>,
) -> Result<BTreeMap<PeerId, CurrentCustodyRecord>> {
    dkg.seats
        .iter()
        .map(|seat| {
            Ok((
                seat.validator.clone(),
                CurrentCustodyRecord {
                    credential_path: seat.credential_path.clone(),
                    catalog: catalogs
                        .get(&seat.validator)
                        .ok_or_else(|| eyre!("genesis seat lacks its exact public catalog"))?
                        .clone(),
                },
            ))
        })
        .collect()
}

#[cfg(unix)]
fn prepared_current_custody(
    prepared: &[DisposablePreparedBeaconCustody],
) -> Result<BTreeMap<PeerId, CurrentCustodyRecord>> {
    prepared
        .iter()
        .map(|seat| {
            Ok((
                seat.validator.clone(),
                CurrentCustodyRecord {
                    credential_path: seat.credential_path.clone(),
                    catalog: fs::read(&seat.catalog_path)?,
                },
            ))
        })
        .collect()
}

#[cfg(unix)]
async fn stage_prepared_brokers(
    network: &Network,
    prepared: &[DisposablePreparedBeaconCustody],
    expected_revision: u64,
) -> Result<()> {
    for output in prepared {
        let catalog = fs::read(&output.catalog_path)?;
        let validated = IrohaRuntimeProviderBindingsV1::load_canonical_v1(&catalog)?;
        ensure!(
            validated.network_id() == &network.network_id()
                && validated.chain_id() == network.chain_id().to_string(),
            "prepared custody catalog differs from the signed network"
        );
        let binding = validated
            .iter()
            .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::GlobalBeaconPartialSigner)
            .ok_or_else(|| eyre!("native prepared catalog has no beacon binding"))?;
        ensure!(
            binding.revision() == Some(expected_revision)
                && binding
                    .policy_digest()
                    .is_some_and(|digest| digest != [0; 32]),
            "native prepared catalog lacks the exact new revision and public digest"
        );
        let peer = network
            .validators()
            .iter()
            .chain(network.committee_validators())
            .find(|peer| peer.id() == output.validator)
            .ok_or_else(|| eyre!("prepared custody has no real target process"))?;
        let credential = Zeroizing::new(fs::read(&output.credential_path)?);
        let bundle = encode_consensus_threshold_credential_bundle_v1(Some(&credential))?;
        peer.provision_disposable_runtime_provider_broker(
            &catalog,
            bundle,
            DisposableBeaconProviderBinding {
                handle: binding.handle().to_owned(),
                revision: expected_revision,
                policy_digest: binding.policy_digest().expect("checked public digest"),
            },
        )
        .await?;
    }
    Ok(())
}

#[cfg(unix)]
fn read_committee_operation(path: &std::path::Path) -> Result<ValidatorCommitteeOperationV1> {
    let bytes = fs::read(path)?;
    let operation: ValidatorCommitteeOperationV1 = norito::json::from_slice(&bytes)?;
    ensure!(
        norito::json::to_vec(&operation)? == bytes,
        "native ceremony emitted noncanonical committee operation JSON"
    );
    Ok(operation)
}

#[cfg(unix)]
fn verify_exact_target_readiness(
    transition: &iroha::data_model::nexus::ValidatorCommitteeTransitionV1,
    session: &iroha::data_model::consensus::GlobalThresholdBeaconKeySessionV1,
    output: &iroha_test_network::DisposableRotationSeatOutput,
    process: &NetworkPeer,
    prepared: &DisposablePreparedBeaconCustody,
) -> Result<AdmitValidatorCommitteeSeatV1> {
    let index = u32::from(
        output
            .signer_index
            .checked_sub(1)
            .ok_or_else(|| eyre!("beacon share indices start at one"))?,
    );
    let context = transition
        .readiness_context(index)
        .map_err(|error| eyre!(error))?;
    let roster = transition
        .preparation
        .committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect::<Vec<_>>();
    ensure!(
        roster.get(usize::try_from(index)?) == Some(&output.validator)
            && process.id() == output.validator
            && prepared.validator == output.validator,
        "prepared custody differs from the exact target process and roster seat"
    );
    let roster_hash = global_threshold_beacon_roster_hash_v1(&roster);
    ensure!(
        session.roster_hash == roster_hash && usize::from(session.committee_size) == roster.len(),
        "pending beacon is not bound to the exact ordered target committee"
    );
    let binding = GlobalThresholdBeaconSessionBindingV1 {
        network_id: session.network_id,
        session_id: session.session_id,
        roster_hash,
        transcript_hash: session.transcript_hash,
    };
    let validated = validate_global_threshold_beacon_session_v1(
        session,
        &binding,
        &iroha_allocation::AllocationBudget::new(64 * 1024 * 1024),
    )?;
    let ValidatorCommitteeOperationV1::AdmitSeat(admission) =
        read_committee_operation(&prepared.admission_path)?
    else {
        return Err(eyre!("custody import did not emit a seat admission"));
    };
    ensure!(
        admission.transition_id
            == transition
                .preparation
                .transition_id()
                .map_err(|error| eyre!(error))?
            && admission.target_epoch == transition.preparation.target_epoch
            && admission.readiness.validator_index == index,
        "custody proof did not name the exact selected attempt and seat"
    );
    verify_global_threshold_beacon_seat_readiness_v1(
        &validated,
        &transition.preparation.generation(),
        &context,
        &admission.readiness.beacon,
    )?;
    Ok(admission)
}

#[cfg(unix)]
struct RotationSignerCustody<'a> {
    current_custody: &'a BTreeMap<PeerId, CurrentCustodyRecord>,
    provider_revision: u64,
    missing_custody: Option<&'a PeerId>,
}

#[cfg(unix)]
async fn execute_rotation_preparation(
    network: &Network,
    admin: &Client,
    operators: &BTreeMap<PeerId, Operator>,
    preparation: &ValidatorCommitteePreparationV1,
    custody: &RotationSignerCustody<'_>,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
) -> Result<PreparedRotation> {
    execute_rotation_preparation_with_workload(
        network,
        admin,
        operators,
        preparation,
        custody,
        signed_genesis_hash,
        None,
    )
    .await
}
#[cfg(unix)]
async fn execute_rotation_preparation_with_workload(
    network: &Network,
    admin: &Client,
    operators: &BTreeMap<PeerId, Operator>,
    preparation: &ValidatorCommitteePreparationV1,
    custody: &RotationSignerCustody<'_>,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
    workload: Option<&rotation_payments::CustomerWorkload>,
) -> Result<PreparedRotation> {
    let RotationSignerCustody {
        current_custody,
        provider_revision,
        missing_custody,
    } = *custody;

    let root_scope = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
        .sumeragi_context
        .root_scope;
    let network_id = network.network_id();
    let target_epoch = preparation.target_epoch;
    let transition_id = Hash::prehashed(preparation.transition_id().map_err(|error| eyre!(error))?);
    let status = read_validator_committee(admin, target_epoch).await?;
    let observed = status
        .latest_finality
        .decode_block(finality_limits())
        .map_err(|error| eyre!(error))?
        .header()
        .height()
        .get();
    ensure!(
        status
            .selected
            .as_ref()
            .is_some_and(|selected| selected.transition.preparation == *preparation)
            && observed > preparation.selection_height
            && observed + 4 < preparation.first_height - 1,
        "rotation status missed the immutable preparation window"
    );
    let target = preparation
        .committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect::<Vec<_>>();
    let target_seats = exact_process_roster(network, &target)?;
    let (finality_journal, certified_chain) = read_on_dedicated_thread({
        let admin = admin.clone();
        move || {
            read_contiguous_finality_chain(
                &admin,
                network_id,
                signed_genesis_hash,
                observed,
                root_scope,
            )
        }
    })
    .await
    .wrap_err("selection finality worker failed")?;
    let latest = certified_chain
        .last()
        .ok_or_else(|| eyre!("missing observed native tip"))?;
    verify_committee_observation(&certified_chain, &status, preparation, observed)?;
    let current_roster = latest
        .commitment()
        .schedule
        .current
        .committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect::<Vec<_>>();
    let authorizing_seats = exact_process_roster(network, &current_roster)?;
    // The original ingress peer may have left the committee. Preserve the same
    // operator and deadlines, but submit lifecycle control through an actual
    // current voter selected by the genesis-authenticated finality above.
    let control_peer = authorizing_seats
        .first()
        .ok_or_else(|| eyre!("authenticated current committee has no control ingress"))?;
    let admin = committee_status::rotation_client(admin, &control_peer.client())?;
    let selection_evidence = ValidatorCommitteeSelectionEvidenceV1 {
        status,
        finality_journal,
    };
    let input = DisposableRotationProofInput {
        network_id,
        chain_id: network.chain_id(),
        finality_limits: finality_limits(),
        target_epoch,
        transition_id,
    };
    let certificate_height = observed + 4;
    let dkg = Box::pin(run_disposable_rotation_dkg(
        &target_seats,
        &authorizing_seats,
        selection_evidence,
        input,
        provider_revision,
        certificate_height,
        |height, deadline, journal| {
            let admin = admin.clone();
            let voters = current_roster.clone();
            async move {
                advance_exact_rotation_phase_with_workload(
                    network, &voters, height, deadline, workload,
                )
                .await?;
                let observed = read_on_dedicated_thread({
                    let admin = admin.clone();
                    move || -> Result<u64> {
                        committee_status::height_until_blocking(&admin, deadline)
                    }
                })
                .await
                .wrap_err("rotation phase status worker failed")?;
                ensure!(
                    observed == height,
                    "rotation DKG public phase missed exact h{height} observation"
                );
                read_on_dedicated_thread(move || {
                    append_contiguous_finality_chain_until(
                        &admin,
                        network_id,
                        signed_genesis_hash,
                        journal,
                        height,
                        deadline,
                        root_scope,
                    )
                })
                .await
                .wrap_err("rotation phase finality worker failed")
            }
        },
    ))
    .await?;
    let finalize: Vec<InstructionBox> =
        norito::json::from_slice(&fs::read(&dkg.finalization_instruction_path)?)?;
    ensure!(
        finalize.len() == 1,
        "native rotation must emit one lifecycle instruction"
    );
    let certificate = finalize[0]
        .as_any()
        .downcast_ref::<ApplyThresholdKeyLifecycleCertificateV1>()
        .ok_or_else(|| eyre!("native rotation instruction is not beacon finalization"))?
        .certificate
        .clone();
    let at_height = read_on_dedicated_thread({
        let admin = admin.clone();
        move || -> Result<u64> {
            Ok(committee_status::height_until_blocking(&admin, Instant::now() + WAIT)? + 1)
        }
    })
    .await
    .wrap_err("rotation certificate height worker failed")?;
    ensure!(
        at_height == certificate_height && certificate.effective_height == certificate_height,
        "native finalization draft is not the exact next execution height"
    );
    read_on_dedicated_thread({
        let admin = admin.clone();
        let read_client = admin.clone();
        let deadline = Instant::now() + WAIT;
        move || {
            committee_status::submit_and_observe_until(&admin, &read_client, deadline, |bounded| {
                bounded.submit_all(finalize, FeePaymentIntent::authority(Vec::new(), None))
            })
        }
    })
    .await
    .wrap_err("rotation finalization worker failed")?;
    let finalized_status = read_validator_committee(&admin, target_epoch).await?;
    let session = finalized_status
        .pending_beacon_session
        .as_ref()
        .ok_or_else(|| eyre!("incumbent-certified target DKG is not pending on chain"))?;
    ensure!(
        session == dkg.public_session.record(),
        "on-chain pending beacon differs from the all-seat native transcript"
    );
    let credentials = ValidatorCommitteeCredentialsV1 {
        beacon: iroha::data_model::sumeragi::epoch::InstalledBeaconEpochBindingV1 {
            session_id: session.session_id,
            transcript_hash: session.transcript_hash,
        },
    };
    let expected_prepare =
        ValidatorCommitteeOperationV1::PrepareCredentials(PrepareValidatorCommitteeCredentialsV1 {
            transition_id: preparation.transition_id().map_err(|error| eyre!(error))?,
            target_epoch,
            credentials,
        });
    let prepare = read_committee_operation(&dkg.credentials_path)?;
    ensure!(
        prepare == expected_prepare,
        "native preparation command differs from the certified attempt and pending beacon"
    );
    let owner = operators
        .get(&target[0])
        .ok_or_else(|| eyre!("first target seat lacks an owning operator"))?;
    let owner = committee_status::rotation_client(&owner.client, &admin)?;
    read_on_dedicated_thread({
        let read_client = admin.clone();
        let deadline = Instant::now() + WAIT;
        move || {
            committee_status::submit_and_observe_until(&owner, &read_client, deadline, |bounded| {
                bounded.submit(
                    SetParameter::new(Parameter::Custom(prepare.into_custom_parameter())),
                    FeePaymentIntent::authority(Vec::new(), None),
                )
            })
        }
    })
    .await
    .wrap_err("rotation credential preparation worker failed")?;
    let prepared_status = read_validator_committee(&admin, target_epoch).await?;
    let prepared_transition = prepared_status
        .selected
        .as_ref()
        .ok_or_else(|| eyre!("prepared status lost its immutable selection"))?
        .transition
        .clone();
    ensure!(
        prepared_transition.credentials.is_some()
            && prepared_transition.readiness.is_empty()
            && prepared_status.pending_beacon_session.as_ref() == Some(dkg.public_session.record()),
        "prepared status lacks exact public target credentials"
    );
    let proof_end = prepared_status
        .latest_finality
        .decode_block(finality_limits())
        .map_err(|error| eyre!(error))?
        .header()
        .height()
        .get();
    let (custody_journal, _) = read_on_dedicated_thread({
        let admin = admin.clone();
        move || {
            read_contiguous_finality_chain(
                &admin,
                network_id,
                signed_genesis_hash,
                proof_end,
                root_scope,
            )
        }
    })
    .await
    .wrap_err("custody finality worker failed")?;
    let custody_evidence = ValidatorCommitteeProvisioningEvidenceV1 {
        status: prepared_status,
        finality_journal: custody_journal,
        beacon_finalization: certificate,
    };
    let credential_max_memory_bytes =
        defaults::runtime_provider_broker::CREDENTIAL_MAX_MEMORY_BYTES;
    let credential_budget =
        iroha_allocation::AllocationBudget::new(credential_max_memory_bytes.get());
    verify_validator_committee_provisioning_evidence_v1(
        &custody_evidence,
        &network.chain_id(),
        network_id,
        target_epoch,
        preparation.transition_id().map_err(|error| eyre!(error))?,
        finality_limits(),
        &credential_budget,
    )
    .wrap_err("native custody evidence was not independently authorized")?;
    let mut prepared = Vec::with_capacity(target.len());
    let mut readiness_proofs = BTreeMap::new();
    let mut submitted = Vec::with_capacity(target.len());
    for seat in &dkg.seats {
        if missing_custody == Some(&seat.validator) {
            fs::remove_file(&seat.pending_share_path)?;
            fs::remove_file(&seat.credential_path)?;
            continue;
        }
        let process = network
            .validators()
            .iter()
            .chain(network.committee_validators())
            .find(|peer| peer.id() == seat.validator)
            .ok_or_else(|| eyre!("prepared seat has no owner-private beacon share process"))?;
        let retained = current_custody.get(&seat.validator).map(|current| {
            DisposableRetainedBeaconCredential {
                credential_path: &current.credential_path,
                catalog: &current.catalog,
            }
        });
        let imported = prepare_disposable_pending_custody(
            &custody_evidence,
            &seat.pending_share_path,
            retained,
            DisposablePendingCustodyInput {
                credential_max_memory_bytes,
                network_id,
                finality_limits: finality_limits(),
                target_epoch,
                transition_id,
                local_validator: seat.validator.clone(),
                chain_id: network.chain_id().to_string(),
                handle: seat.provider_handle.clone(),
                revision: provider_revision,
            },
        )
        .await?;
        ensure!(
            fs::metadata(&seat.pending_share_path)?.len() == 0,
            "native custody import did not consume its one-shot pending share"
        );
        // Only the production importer reads the share. Verify its public
        // proof against the independent, finality-authenticated challenge.
        let admission = verify_exact_target_readiness(
            &prepared_transition,
            dkg.public_session.record(),
            seat,
            process,
            &imported,
        )?;
        prepared.push(imported);
        ensure!(
            readiness_proofs
                .insert(seat.validator.clone(), admission)
                .is_none(),
            "target custody contains a duplicate seat"
        );
    }
    shutdown_all_cleanly(network).await?;
    stage_prepared_brokers(network, &prepared, provider_revision).await?;
    network.start_all().await?;
    network.ensure_blocks(proof_end).await?;
    for seat in &dkg.seats {
        if missing_custody == Some(&seat.validator) {
            continue;
        }
        let admission = readiness_proofs
            .remove(&seat.validator)
            .ok_or_else(|| eyre!("prepared seat lost its exact public readiness proof"))?;
        submitted.push(admission.readiness.clone());
        // A restarted genesis observer may still see every current voter as offline.
        // Select the ingress before signing and dispatch this admission exactly once.
        let owner = operators
            .get(&seat.validator)
            .ok_or_else(|| eyre!("prepared seat lacks a real owning operator"))?;
        let owner = committee_status::rotation_client(&owner.client, &admin)?;
        read_on_dedicated_thread({
            let read_client = admin.clone();
            let deadline = Instant::now() + WAIT;
            move || {
                committee_status::submit_and_observe_until(
                    &owner,
                    &read_client,
                    deadline,
                    |bounded| {
                        bounded.submit(
                            SetParameter::new(Parameter::Custom(
                                ValidatorCommitteeOperationV1::AdmitSeat(admission)
                                    .into_custom_parameter(),
                            )),
                            FeePaymentIntent::authority(Vec::new(), None),
                        )
                    },
                )
            }
        })
        .await
        .wrap_err("target seat readiness admission worker failed")?;
    }
    ensure!(
        readiness_proofs.is_empty(),
        "target custody left an unsubmitted public readiness proof"
    );
    submitted.sort_unstable_by_key(|proof| proof.validator_index);
    let readiness = read_validator_committee(&admin, target_epoch).await?;
    ensure!(
        readiness.selected.as_ref().is_some_and(|selected| {
            selected.transition.validate().is_ok()
                && selected.transition.preparation == *preparation
                && selected.transition.credentials == prepared_transition.credentials
                && selected.transition.outcome.is_none()
                && selected.transition.readiness == submitted
                && submitted.len() == target.len() - usize::from(missing_custody.is_some())
        }),
        "on-chain seat readiness does not match actual provisioned target custody: epoch {target_epoch}, observer {}, expected {}, observed {:?}",
        admin.client().endpoint(),
        target.len() - usize::from(missing_custody.is_some()),
        readiness
            .selected
            .as_ref()
            .map(|selected| selected.transition.readiness.len()),
    );
    Ok(PreparedRotation {
        target,
        prepared,
        dkg,
    })
}

#[cfg(unix)]
struct QualificationInputs<'a> {
    network: &'a sandbox::SerializedNetwork,
    admin: &'a Client,
    genesis_dkg: &'a DisposableGenesisDkgOutput,
    genesis_catalogs: &'a BTreeMap<PeerId, Vec<u8>>,
    operators: &'a BTreeMap<PeerId, Operator>,
    genesis_voters: &'a BTreeSet<PeerId>,
    pool: &'a BTreeSet<PeerId>,
    first_preparation: &'a ValidatorCommitteePreparationV1,
    selection_input: &'a SignedTransaction,
    signed_genesis_hash: iroha::crypto::HashOf<iroha::data_model::block::BlockHeader>,
}

#[cfg(unix)]
async fn run_custody_or_activation_scenario(
    scenario: QualificationScenario,
    inputs: &QualificationInputs<'_>,
    parliament_proposal: Option<iroha::data_model::governance::types::ProposalKind>,
) -> Result<()> {
    let QualificationInputs {
        network,
        admin,
        genesis_dkg,
        genesis_catalogs,
        operators,
        genesis_voters,
        pool,
        first_preparation,
        selection_input,
        signed_genesis_hash,
    } = *inputs;

    let root_scope = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
        .sumeragi_context
        .root_scope;
    let missing = match scenario {
        QualificationScenario::AdmitThree
        | QualificationScenario::NominatedEight
        | QualificationScenario::ActivateSevenThenReturnFour => None,
        QualificationScenario::MissingTargetCustody => first_preparation
            .committee
            .iter()
            .map(|seat| &seat.validator)
            .find(|peer| !genesis_voters.contains(*peer))
            .cloned(),
        _ => first_preparation
            .committee
            .iter()
            .map(|seat| &seat.validator)
            .find(|peer| genesis_voters.contains(*peer))
            .or_else(|| {
                (scenario != QualificationScenario::WithheldIncumbentCustody)
                    .then(|| {
                        first_preparation
                            .committee
                            .first()
                            .map(|seat| &seat.validator)
                    })
                    .flatten()
            })
            .cloned(),
    };
    ensure!(
        matches!(
            scenario,
            QualificationScenario::AdmitThree
                | QualificationScenario::NominatedEight
                | QualificationScenario::ActivateSevenThenReturnFour
        ) || missing.is_some(),
        "retention scenario requires its exact missing target custodian"
    );
    let first_current = genesis_current_custody(genesis_dkg, genesis_catalogs)?;
    let first = execute_rotation_preparation(
        network,
        admin,
        operators,
        first_preparation,
        &RotationSignerCustody {
            current_custody: &first_current,
            provider_revision: 2,
            missing_custody: missing.as_ref(),
        },
        signed_genesis_hash,
    )
    .await?;
    ensure!(
        first.target.len() == scenario.selected_seats()
            && first.prepared.len() == first.target.len() - usize::from(missing.is_some()),
        "first target custody preparation did not preserve the exact selected membership"
    );
    // The request is registered inside E+1 and stays pending: its slot is the boundary
    // pulse at CUTOFF - 1, which the chain finalizes for its own committee election.
    let pending_sortition = if scenario == QualificationScenario::ActivateSevenThenReturnFour {
        Some(
            committee_parliament::request(
                admin,
                first_preparation,
                genesis_dkg.public_session.record(),
                first.dkg.public_session.record(),
                parliament_proposal.ok_or_else(|| {
                    eyre!("complete rotation lacks its admitted Parliament proposal")
                })?,
            )
            .await?,
        )
    } else {
        ensure!(
            parliament_proposal.is_none(),
            "committee scenario acquired an unrelated proposal"
        );
        None
    };
    let initial_roster = network
        .validators()
        .iter()
        .map(iroha_test_network::NetworkPeer::id)
        .collect::<Vec<_>>();
    let survivors = if scenario == QualificationScenario::ActivateSevenThenReturnFour {
        // The actual return roster still comes from the next paid election.
        let survivors = returning_seats(&first.target, genesis_voters)?;
        for peer in pool.difference(&survivors) {
            let owner = operators
                .get(peer)
                .ok_or_else(|| eyre!("exiting candidate lacks a real owner"))?
                .clone();
            let deadline = Instant::now() + WAIT;
            let observer = admin.clone();
            read_on_dedicated_thread(move || {
                let nominal_epoch_ms = committee_staking::nominal_epoch_ms(&observer)?;
                committee_status::submit_and_observe_until(
                    &owner.client,
                    &observer,
                    deadline,
                    |bounded| {
                        bounded.submit(
                            ExitPublicLaneValidator {
                                lane_id: LaneId::SINGLE,
                                validator: owner.account,
                                release_at_ms: committee_staking::finite_release_deadline(
                                    nominal_epoch_ms,
                                )?,
                            },
                            FeePaymentIntent::authority(Vec::new(), None),
                        )
                    },
                )
            })
            .await
            .wrap_err("future candidate exit worker failed")?;
        }
        let before_cutoff = read_on_dedicated_thread({
            let admin = admin.clone();
            move || -> Result<u64> {
                committee_status::height_until_blocking(&admin, Instant::now() + WAIT)
            }
        })
        .await
        .wrap_err("pre-cutoff height worker failed")?;
        ensure!(
            before_cutoff < CUTOFF,
            "future exit requests must precede the E+3 selecting boundary"
        );
        Some(survivors)
    } else {
        None
    };
    advance_to_height(network, &initial_roster, CUTOFF).await?;
    let (_, cutoff_chain) = read_on_dedicated_thread({
        let admin = admin.clone();
        let network_id = network.network_id();
        move || {
            read_contiguous_finality_chain(
                &admin,
                network_id,
                signed_genesis_hash,
                CUTOFF,
                root_scope,
            )
        }
    })
    .await
    .wrap_err("first cutoff finality worker failed")?;
    let governance_pulse = pending_sortition
        .as_ref()
        .map(|pending| {
            committee_parliament::verify_boundary(
                &cutoff_chain,
                pending,
                genesis_dkg.public_session.record(),
                genesis_voters,
                &first_preparation.eligibility.xor_asset_definition_id,
            )
        })
        .transpose()?;
    let genesis = cutoff_chain
        .first()
        .ok_or_else(|| eyre!("missing authenticated signed genesis"))?;
    ensure!(
        genesis
            .commitment()
            .schedule
            .current
            .authorization
            .authority_generation
            == 0,
        "actual signed genesis must establish the initial validator generation"
    );
    let genesis_roster = genesis
        .commitment()
        .schedule
        .current
        .committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect::<BTreeSet<_>>();
    ensure!(
        genesis_roster == *genesis_voters,
        "signed genesis differs from the independently built roster"
    );
    let selection = cutoff_chain
        .iter()
        .find(|block| block.height() == SELECTION)
        .ok_or_else(|| eyre!("missing native selecting boundary"))?;
    verify_equal_vote_context(selection, genesis_voters)?;
    ensure!(
        selection
            .commitment()
            .schedule
            .boundary
            .as_ref()
            .is_some_and(|boundary| { boundary.preparation.as_ref() == Some(first_preparation) }),
        "the complete selected preparation must be frozen in the incumbent boundary QC"
    );
    let xor = &first_preparation.eligibility.xor_asset_definition_id;
    verify_paid_successor(&cutoff_chain, selection, xor, selection_input)?;
    let preparing = &selection
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .unwrap()
        .next;
    for block in &cutoff_chain[usize::try_from(SELECTION)?..] {
        verify_equal_vote_context(block, genesis_voters)?;
        ensure!(
            block.commitment().schedule.current == *preparing,
            "the entire preparation epoch must retain the selecting boundary's authority"
        );
    }
    let selection_status = read_validator_committee(admin, first_preparation.target_epoch).await?;
    let selected = selection_status
        .selected
        .as_ref()
        .ok_or_else(|| eyre!("missing first transition"))?;
    verify_committee_observation(&cutoff_chain, &selection_status, first_preparation, CUTOFF)?;
    let cutoff = cutoff_chain
        .last()
        .ok_or_else(|| eyre!("first cutoff lacks authenticated finality"))?;
    verify_equal_vote_context(cutoff, genesis_voters)?;
    let snapshot = cutoff
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("first cutoff lacks certified epoch effect"))?;
    let decision = &snapshot.next.authorization;
    ensure!(
        decision.epoch == 2
            && decision.transition_id
                == first_preparation
                    .transition_id()
                    .map_err(|error| eyre!(error))?,
        "first cutoff does not decide the exact frozen committee attempt"
    );
    let terminal = &selected.transition;
    terminal.validate().map_err(|error| eyre!(error))?;
    ensure!(
        terminal.preparation == *first_preparation
            && terminal.outcome.as_ref() == Some(decision)
            && terminal.credentials.as_ref().is_some_and(|credentials| {
                credentials.beacon.session_id == first.dkg.public_session.record().session_id
                    && credentials.beacon.transcript_hash
                        == first.dkg.public_session.record().transcript_hash
            }),
        "terminal transition must match the selected attempt, DKG and certified disposition"
    );
    if let Some(withheld) = missing {
        ensure!(
            decision.decision == ValidatorEpochDecisionV1::RetainAndCancel
                && decision.authority_generation == 0
                && snapshot
                    .next
                    .committee
                    .iter()
                    .map(|seat| &seat.validator)
                    .collect::<BTreeSet<_>>()
                    == genesis_voters.iter().collect::<BTreeSet<_>>(),
            "one genuinely absent target custodian must force certified four-seat retention"
        );
        let transition = terminal;
        ensure!(
            transition.readiness.len() == first.target.len() - 1
                && !transition.readiness.iter().any(|row| {
                    usize::try_from(row.validator_index)
                        .ok()
                        .and_then(|index| first_preparation.committee.get(index))
                        .is_some_and(|seat| seat.validator == withheld)
                })
                && transition.outcome.as_ref() == Some(decision),
            "certified retention must name exactly the missing target custody seat"
        );
        let next = snapshot
            .preparation
            .as_ref()
            .ok_or_else(|| eyre!("remaining eligible pool must support the next draw"))?;
        let available = pool
            .iter()
            .filter(|peer| *peer != &withheld)
            .cloned()
            .collect::<BTreeSet<_>>();
        ensure!(
            next.committee
                .iter()
                .map(|seat| seat.validator.clone())
                .collect::<BTreeSet<_>>()
                == ranked_target(
                    next,
                    &available,
                    scenario.nomination_weighted().then_some(genesis_voters),
                    scenario.selected_seats(),
                ),
            "a missing seat must skip the next draw without weakening the retained committee"
        );
        let retained_input = prove_retained_successor_after_restart(
            network,
            admin,
            genesis_voters,
            first_preparation,
            cutoff,
            signed_genesis_hash,
        )
        .await?;
        // A fresh same-peer consent is valid only for the certified cancellation.
        // Keep the original paid successor and submit this separately after restart.
        let owner = operators
            .get(&withheld)
            .ok_or_else(|| eyre!("missing withheld operator"))?;
        let activation = if genesis_voters.contains(&withheld) {
            1
        } else {
            TARGET_FIRST
        };
        let consent =
            iroha::data_model::isi::staking::PublicLanePeerBindingAuthorization::renew_readiness(
                network.network_id(),
                owner.account.clone(),
                withheld.clone(),
                activation,
                cutoff.block_hash(),
            );
        let renew = iroha::data_model::isi::staking::RebindPublicLaneValidatorPeer::new(
            LaneId::SINGLE,
            owner.account.clone(),
            withheld,
            SignatureOf::try_new(owner.consensus_key.private_key(), &consent)?,
        );
        let applied =
            committee_staking::submit_signed(&owner.client, renew.clone().into(), true).await?;
        let replay = committee_staking::submit_signed(&owner.client, renew.into(), false).await?;
        let (_, renewed) = read_on_dedicated_thread({
            let admin = admin.clone();
            let network_id = network.network_id();
            move || {
                read_contiguous_finality_chain(
                    &admin,
                    network_id,
                    signed_genesis_hash,
                    TARGET_FIRST + 2,
                    root_scope,
                )
            }
        })
        .await
        .wrap_err("readiness renewal history worker failed")?;
        verify_paid_successor(&renewed, cutoff, xor, &retained_input)?;
        for (block, transaction, rejection) in [
            (&renewed[usize::try_from(TARGET_FIRST)?], &applied, None),
            (
                &renewed[usize::try_from(TARGET_FIRST + 1)?],
                &replay,
                Some("replacement peer signature does not authorize this network and validator"),
            ),
        ] {
            verify_equal_vote_context(block, genesis_voters)?;
            ensure!(
                block.commitment().schedule.current == snapshot.next,
                "renewal changed the retained authority"
            );
            verify_paid_input(block, xor, transaction, rejection)?;
        }
        for (epoch, frozen) in [(2, first_preparation), (3, next)] {
            let status = read_validator_committee(admin, epoch).await?;
            verify_committee_observation(&renewed, &status, frozen, TARGET_FIRST + 2)?;
            ensure!(
                status.selected.as_ref().is_some_and(|row| {
                    row.transition.preparation == *frozen
                        && row.transition.outcome.as_ref() == (epoch == 2).then_some(decision)
                }),
                "readiness renewal changed a certified selection or cancellation"
            );
        }
        return Ok(());
    }
    ensure!(
        decision.decision == ValidatorEpochDecisionV1::Activate
            && decision.authority_generation == 1
            && snapshot
                .next
                .committee
                .iter()
                .map(|seat| seat.validator.clone())
                .collect::<Vec<_>>()
                == first.target,
        "complete seven-seat custody must activate as one certified boundary effect"
    );
    verify_activation(&snapshot.next, first_preparation, &first)?;
    let activation = advance_to_height(network, &first.target, TARGET_FIRST).await?;
    // Read through a new voter after public admission. In the return scenario
    // use a voter that remains active on both paid rosters.
    let survivor = if scenario.unlisted() {
        first
            .target
            .iter()
            .find(|peer| !genesis_voters.contains(*peer))
    } else {
        survivors.as_ref().and_then(BTreeSet::first)
    }
    .ok_or_else(|| eyre!("missing activated voter for history reads"))?;
    let ingress = exact_process_roster(network, std::slice::from_ref(survivor))?[0];
    let admin = &rebind_blocking_client(admin, |builder| {
        builder.torii_url = ingress.client().client().endpoint().clone();
    });
    let (_, activated_chain) = read_on_dedicated_thread({
        let admin = admin.clone();
        let network_id = network.network_id();
        move || {
            read_contiguous_finality_chain(
                &admin,
                network_id,
                signed_genesis_hash,
                TARGET_FIRST,
                root_scope,
            )
        }
    })
    .await
    .wrap_err("seven-seat activation finality worker failed")?;
    verify_paid_successor(
        &activated_chain,
        cutoff,
        xor,
        activation.paid_input(TARGET_FIRST)?,
    )?;
    let seven = activated_chain
        .last()
        .ok_or_else(|| eyre!("seven-seat activation lacks finality"))?;
    let seven_set = first.target.iter().cloned().collect::<BTreeSet<_>>();
    verify_equal_vote_context(seven, &seven_set)?;
    ensure!(
        seven
            .commitment()
            .schedule
            .current
            .authorization
            .authority_generation
            == 1,
        "seven-seat activation did not publish the new validator generation"
    );
    if scenario.unlisted() {
        ensure!(
            seven_set.is_subset(pool)
                && pool.len() == scenario.pool_size()
                && seven_set.len() == 7
                && genesis_voters.len() == 4
                && genesis_voters.is_subset(&seven_set)
                && terminal.readiness.len() == 7,
            "the seven seats must include every founder and exactly three elected newcomers"
        );
        // The four founders alone can never produce this five-vote certificate.
        for block in cutoff_chain.iter().skip(1) {
            verify_equal_vote_context(block, genesis_voters)?;
        }
        return Ok(());
    }
    // Real-peer exercise of the rotation rule: the draw is consumed only now, under the
    // seven-seat committee and its new key session, against the retained boundary session.
    if let (Some(pending), Some(pulse)) = (&pending_sortition, &governance_pulse) {
        committee_parliament::consume_after_rotation(
            network,
            admin,
            &seven_set,
            pending,
            pulse,
            genesis_dkg.public_session.record(),
            first.dkg.public_session.record(),
            signed_genesis_hash,
            &first_preparation.eligibility.xor_asset_definition_id,
        )
        .await?;
    }
    let status = read_validator_committee(admin, 3).await?;
    let return_preparation = status
        .selected
        .as_ref()
        .ok_or_else(|| eyre!("E+3 return election did not freeze"))?
        .transition
        .preparation
        .clone();
    let return_target = return_preparation
        .committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect::<BTreeSet<_>>();
    ensure!(
        snapshot.preparation.as_ref() == Some(&return_preparation)
            && return_preparation.eligibility == first_preparation.eligibility
            && return_preparation.selection_height == CUTOFF
            && return_preparation.target_epoch == 3
            && return_preparation.first_height == TARGET_LAST + 1
            && return_preparation.authority_generation == 2
            && return_target
                == survivors.ok_or_else(|| eyre!("missing requested return roster"))?
            && return_target.len() == 4,
        "genuine eight-candidate election must freeze the four non-exiting seats for E+3"
    );
    let departing = seven_set
        .difference(&return_target)
        .next()
        .ok_or_else(|| eyre!("seven-seat committee has no departing validator"))?;
    let mut opted_in = return_target.difference(genesis_voters);
    let nominee = opted_in
        .next()
        .and_then(|peer| operators.get(peer))
        .ok_or_else(|| eyre!("the nomination requires an opted-in returning validator"))?;
    let reserve_validator = opted_in
        .next()
        .and_then(|peer| operators.get(peer))
        .ok_or_else(|| {
            eyre!("treasury observation requires another opted-in returning validator")
        })?;
    let mut lifecycle = committee_staking::schedule_retained_withdrawal(
        network,
        admin,
        operators
            .get(departing)
            .ok_or_else(|| eyre!("departing seat has no real owner"))?,
        genesis_voters.contains(departing),
        reserve_validator,
        &return_preparation,
        signed_genesis_hash,
    )
    .await?;
    let nomination = lifecycle.schedule_nomination_exit(nominee).await?;
    // The departing voter's operator double-signs while its whole bond is pending release.
    // The one candidate the election never seated lends its stopped process's transport.
    let unseated = pool
        .difference(&seven_set)
        .next()
        .ok_or_else(|| eyre!("candidate pool has no unseated process"))?;
    let offence = lifecycle
        .double_sign_while_unbonding(network, admin, &first.target, unseated, SLASHING_DELAY)
        .await?;
    let seven_current = prepared_current_custody(&first.prepared)?;
    let second = execute_rotation_preparation(
        network,
        admin,
        operators,
        &return_preparation,
        &RotationSignerCustody {
            current_custody: &seven_current,
            provider_revision: 3,
            missing_custody: None,
        },
        signed_genesis_hash,
    )
    .await?;
    ensure!(
        second.target.len() == 4 && second.prepared.len() == 4,
        "return attempt must prove all four target custodians"
    );
    Box::pin(lifecycle.verify_retained_after_restart(network, &offence, &nomination)).await?;
    let second_cutoff = TARGET_LAST;
    advance_to_height(network, &first.target, second_cutoff).await?;
    let (_, return_chain) = read_on_dedicated_thread({
        let admin = admin.clone();
        let network_id = network.network_id();
        move || {
            read_contiguous_finality_chain(
                &admin,
                network_id,
                signed_genesis_hash,
                second_cutoff,
                root_scope,
            )
        }
    })
    .await
    .wrap_err("return cutoff finality worker failed")?;
    let preparation_blocks = return_chain
        .iter()
        .filter(|block| (TARGET_FIRST..=second_cutoff).contains(&block.height()))
        .collect::<Vec<_>>();
    ensure!(
        preparation_blocks.len() == usize::try_from(EPOCH)?,
        "return preparation must retain every certified block of the full seven-seat epoch"
    );
    for (index, block) in preparation_blocks.iter().enumerate() {
        verify_equal_vote_context(block, &seven_set)?;
        ensure!(
            block.height() == TARGET_FIRST + u64::try_from(index)?
                && block.commitment().schedule.current == seven.commitment().schedule.current,
            "pending four-seat credentials became active before the complete seven-seat preparation interval ended"
        );
    }
    let return_boundary = return_chain
        .last()
        .ok_or_else(|| eyre!("return boundary lacks finality"))?;
    verify_equal_vote_context(return_boundary, &seven_set)?;
    let return_snapshot = return_boundary
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("return boundary lacks certified epoch effect"))?;
    let return_decision = &return_snapshot.next.authorization;
    ensure!(
        return_decision.decision == ValidatorEpochDecisionV1::Activate
            && return_decision.epoch == 3
            && return_decision.authority_generation == 2
            && return_decision.transition_id
                == return_preparation
                    .transition_id()
                    .map_err(|error| eyre!(error))?
            && return_snapshot
                .next
                .committee
                .iter()
                .map(|seat| seat.validator.clone())
                .collect::<Vec<_>>()
                == second.target,
        "seven-seat exact quorum did not certify the independently prepared four-seat return"
    );
    verify_activation(&return_snapshot.next, &return_preparation, &second)?;
    let four_first = second_cutoff + 1;
    let returned = advance_to_height(network, &second.target, four_first).await?;
    let (_, four_chain) = read_on_dedicated_thread({
        let admin = admin.clone();
        let network_id = network.network_id();
        move || {
            read_contiguous_finality_chain(
                &admin,
                network_id,
                signed_genesis_hash,
                four_first,
                root_scope,
            )
        }
    })
    .await
    .wrap_err("four-seat return finality worker failed")?;
    verify_paid_successor(
        &four_chain,
        return_boundary,
        xor,
        returned.paid_input(four_first)?,
    )?;
    let terminal = read_validator_committee(admin, 3).await?;
    let selected = terminal
        .selected
        .as_ref()
        .ok_or_else(|| eyre!("missing return transition"))?;
    verify_selection_attachment(&four_chain, cutoff, &selected.selecting_finality)?;
    verify_committee_observation(&four_chain, &terminal, &return_preparation, four_first)?;
    selected
        .transition
        .validate()
        .map_err(|error| eyre!(error))?;
    ensure!(
        selected.transition.preparation == return_preparation
            && selected.transition.outcome.as_ref() == Some(return_decision)
            && selected
                .transition
                .credentials
                .as_ref()
                .is_some_and(|credentials| {
                    credentials.beacon.session_id == second.dkg.public_session.record().session_id
                        && credentials.beacon.transcript_hash
                            == second.dkg.public_session.record().transcript_hash
                }),
        "four-seat activation must reproduce the original selection and target session"
    );
    let four = four_chain
        .last()
        .ok_or_else(|| eyre!("four-seat return lacks finality"))?;
    verify_equal_vote_context(four, &return_target)?;
    ensure!(
        four.commitment()
            .schedule
            .current
            .authorization
            .authority_generation
            == 2,
        "4→7→4 did not complete the second authenticated signing generation"
    );
    Box::pin(lifecycle.complete_withdrawal(
        network,
        admin,
        &second.target,
        returned,
        nomination,
        &offence,
    ))
    .await?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(unix)]
enum QualificationScenario {
    AdmitThree,
    NominatedEight,
    WithheldIncumbentCustody,
    FiveCandidateRetention,
    ElevenCandidateRetention,
    MissingTargetCustody,
    ActivateSevenThenReturnFour,
}

#[cfg(unix)]
impl QualificationScenario {
    fn nomination_weighted(self) -> bool {
        // Keep both an uncontested expansion and a contested draw on the baseline.
        !matches!(self, Self::AdmitThree | Self::WithheldIncumbentCustody)
    }

    fn unlisted(self) -> bool {
        matches!(self, Self::AdmitThree | Self::NominatedEight)
    }

    fn pool_size(self) -> usize {
        match self {
            Self::AdmitThree => 7,
            Self::FiveCandidateRetention => 5,
            Self::ElevenCandidateRetention => 11,
            _ => 8,
        }
    }

    fn selected_seats(self) -> usize {
        let available = self.pool_size().min(7);
        3 * ((available - 1) / 3) + 1
    }

    fn seed(self) -> &'static str {
        match self {
            Self::NominatedEight => "npos-overlapping-nominations-eight-to-seven",
            Self::AdmitThree => "npos-three-unlisted-observers-four-to-seven",
            Self::WithheldIncumbentCustody => "npos-eight-candidates-withheld-custody",
            Self::FiveCandidateRetention => "npos-five-candidates-retention",
            Self::ElevenCandidateRetention => "npos-eleven-candidates-retention",
            Self::MissingTargetCustody => "npos-eight-candidates-missing-custody",
            Self::ActivateSevenThenReturnFour => "npos-eight-candidates-seven-then-four",
        }
    }
}

/// Install the genesis voters' beacon through its public ceremony, then restart every voter on
/// broker custody of its own share. Leaves the ledger running at height five.
#[cfg(unix)]
async fn boot_genesis_beacon(
    network: &Network,
) -> Result<(DisposableGenesisDkgOutput, BTreeMap<PeerId, Vec<u8>>)> {
    boot_genesis_beacon_with_observers(network, false).await
}

#[cfg(unix)]
async fn boot_genesis_beacon_with_observers(
    network: &Network,
    late_observers: bool,
) -> Result<(DisposableGenesisDkgOutput, BTreeMap<PeerId, Vec<u8>>)> {
    if late_observers {
        let genesis = network.genesis();
        let founders = network
            .validators()
            .iter()
            .map(|peer| peer.start_checked(network.config_layers_for_peer(peer), Some(&genesis)));
        tokio::time::timeout(
            network.peer_startup_timeout(),
            futures_util::future::try_join_all(founders),
        )
        .await
        .wrap_err("founder startup timed out")??;
    } else {
        network.start_all().await?;
    }
    network.ensure_blocks(1).await?;
    if late_observers {
        let deadline = Instant::now() + network.sync_timeout();
        for founder in network.validators() {
            committee_status::startup_height_until(founder.client().client(), 1, deadline).await?;
        }
    }
    let admin = rebind_blocking_client(&network.client(), |builder| {
        builder.transaction_status_timeout = WAIT;
    });
    let network_id = network.network_id();
    let block_hash = network.genesis().0.hash();
    let root_scope = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
        .sumeragi_context
        .root_scope;
    let genesis_dkg = Box::pin(run_disposable_genesis_dkg(
        network,
        finality_limits(),
        5,
        |height, _public_snapshot, deadline| {
            let admin = admin.clone();
            async move {
                advance_exact_genesis_phase(network, height, deadline).await?;
                let observed = read_on_dedicated_thread({
                    let admin = admin.clone();
                    move || -> Result<u64> {
                        committee_status::height_until_blocking(&admin, deadline)
                    }
                })
                .await
                .wrap_err("genesis phase status worker failed")?;
                ensure!(
                    observed == height,
                    "genesis DKG public phase missed exact h{height} observation"
                );
                read_on_dedicated_thread(move || {
                    read_genesis_dkg_finality_chain(
                        &admin, network_id, block_hash, height, deadline, root_scope,
                    )
                })
                .await
                .wrap_err("genesis phase finality worker failed")
            }
        },
    ))
    .await?;
    let install: Vec<InstructionBox> =
        norito::json::from_slice(&fs::read(&genesis_dkg.install_instruction_path)?)?;
    ensure!(
        install.len() == 1,
        "native genesis install must emit one instruction"
    );
    let next_height = read_on_dedicated_thread({
        let admin = admin.clone();
        move || -> Result<u64> {
            Ok(committee_status::height_until_blocking(&admin, Instant::now() + WAIT)? + 1)
        }
    })
    .await
    .wrap_err("genesis install height worker failed")?;
    ensure!(
        next_height == 5,
        "genesis installation must execute immediately after the exact h4 DKG cutoff"
    );
    read_on_dedicated_thread({
        let admin = admin.clone();
        move || admin.submit_all(install, FeePaymentIntent::authority(Vec::new(), None))
    })
    .await
    .wrap_err("genesis beacon install worker failed")?;
    if late_observers {
        use iroha_config::base::toml::WriteExt as _;
        // The already-running chain has four non-genesis blocks. The new
        // nodes receive no Kura copy and have no addresses in trusted_peers.
        let genesis = network.genesis();
        network.ensure_blocks(5).await?;
        let observers = network.committee_validators().iter().map(|candidate| {
            let role = toml::Table::new().write(["sumeragi", "role"], "observer");
            let layers = network
                .config_layers_for_peer(candidate)
                .chain(std::iter::once(std::borrow::Cow::Owned(role)));
            candidate.start_checked(layers, Some(&genesis))
        });
        tokio::time::timeout(
            network.peer_startup_timeout(),
            futures_util::future::try_join_all(observers),
        )
        .await
        .wrap_err("unlisted observer startup timed out")??;
        network.ensure_blocks(5).await?;
        // The Kura append can precede State publication. Require each
        // observer to serve the installed tip before it changes role.
        let deadline = Instant::now() + network.sync_timeout();
        for candidate in network.committee_validators() {
            committee_status::startup_height_until(candidate.client().client(), 5, deadline)
                .await?;
        }
        // On restart each observer opts into the local validator role. Only
        // the certified boundary can grant that identity a global vote.
    }
    shutdown_all_cleanly(network).await?;
    let genesis_catalogs = stage_genesis_brokers(network, &genesis_dkg).await?;
    network.start_all().await?;
    network.ensure_blocks(5).await?;
    if late_observers {
        let deadline = Instant::now() + network.sync_timeout();
        for peer in network
            .validators()
            .iter()
            .chain(network.committee_validators())
        {
            committee_status::startup_height_until(peer.client().client(), 5, deadline).await?;
        }
    }
    Ok((genesis_dkg, genesis_catalogs))
}

#[cfg(unix)]
async fn run_committee_qualification(scenario: QualificationScenario) -> Result<()> {
    init_instruction_registry();
    let pool_size = scenario.pool_size();
    let seats = scenario.selected_seats();
    let supplementary = pool_size - 4;
    let registry_capacity = i64::try_from(pool_size.max(7))?;
    let npos = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(EPOCH).expect("nonzero epoch"),
        max_validators: 7,
        min_self_bond: 1_000_u64.into(),
        evidence_horizon_blocks: EPOCH * 2,
        slashing_delay_blocks: SLASHING_DELAY,
        ..SumeragiNposParameters::default()
    };
    let xor: AssetDefinitionId = npos.xor_asset_definition_id.clone();
    ensure!(
        xor.to_string() == TAIRA_XOR,
        "staking must use real genesis-pinned XOR"
    );
    npos.validate().map_err(|error| eyre!(error))?;
    let eligibility =
        iroha::data_model::nexus::ValidatorElectionPolicyV1::from_npos_parameters(&npos)
            .map_err(|error| eyre!(error))?;
    let candidates = CommitteeValidatorP2pBootstrap::new(supplementary)?;
    let candidates = if scenario.unlisted() {
        candidates.unlisted()
    } else {
        candidates
    };
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_max_validator_capacity(7)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_npos_genesis_bootstrap(if scenario == QualificationScenario::NominatedEight {
            3_000_u64.into()
        } else {
            1_000_u64.into()
        })
        // A distinct signed sink and a partial fraction make a consensus slash an
        // observable XOR transfer that leaves a withdrawable remainder.
        .with_genesis_staking_policy(committee_slashing::signed_policy(&xor))
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(NonZeroU64::new(EPOCH).expect("nonzero epoch")),
        )))
        .with_committee_validator_p2p_bootstrap(candidates)?
        .with_config_layer(|layer| {
            // Admission may retain a larger candidate pool than the seven-seat
            // consensus ceiling; the authenticated election selects exactly 3f+1.
            layer.write(["nexus", "staking", "max_validators"], registry_capacity);
            // Retain durable vote and driver evidence across each paid rotation
            // and all-seat restart so a stalled readiness submission is diagnosable.
            layer.write(["logger", "filter"], "info,iroha_core::sumeragi=debug");
        })
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )));
    let election = iroha_core::runtime::catalog::npos_election_genesis_parameter_v1()?;
    let builder = if scenario.nomination_weighted() {
        builder.with_genesis_instruction(SetParameter::new(Parameter::Custom(election.clone())))
    } else {
        builder
    };
    let builder = if scenario == QualificationScenario::ActivateSevenThenReturnFour {
        committee_parliament::genesis(builder)?
    } else {
        builder
    };
    let network = sandbox::build_network_or_skip(builder, scenario.seed()).ok_or_else(|| {
        eyre!("committee qualification requires an actual {pool_size}-process disposable network")
    })?;
    let result = Box::pin(async {
        let genesis_bundle = network.native_genesis_provisioning_bundle()?;
        {
            let genesis = network.genesis();
            ensure!(
                genesis_bundle.block_hash == genesis.0.hash(),
                "genesis provisioners must consume the retained signed manifest and block"
            );
            let mut signed = 0;
            for transaction in genesis.0.external_transactions() {
                for instruction in transaction.instructions().explicit_instructions() {
                    if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>()
                        && let Parameter::Custom(custom) = set.inner()
                        && custom.id() == election.id()
                    {
                        ensure!(custom == &election, "signed election selection differs");
                        signed += 1;
                    }
                }
            }
            ensure!(
                signed == usize::from(scenario.nomination_weighted()),
                "signed genesis must select the election rule for {scenario:?}"
            );
        }
        let (genesis_dkg, genesis_catalogs) = boot_genesis_beacon_with_observers(
            &network,
            scenario.unlisted(),
        )
        .await?;
        let admin = rebind_blocking_client(&network.client(), |builder| {
            builder.transaction_status_timeout = WAIT;
        });
        ensure!(
            network.validators().len() == 4
                && network.committee_validators().len() == supplementary,
            "fixture must start four genesis voters and the exact separate candidate pool"
        );
        let network_id = network.network_id();
        let genesis_voters = network
            .validators()
            .iter()
            .map(iroha_test_network::NetworkPeer::id)
            .collect::<BTreeSet<_>>();
        let pool = network
            .validators()
            .iter()
            .chain(network.committee_validators())
            .map(iroha_test_network::NetworkPeer::id)
            .collect::<BTreeSet<_>>();
        ensure!(
            pool.len() == pool_size,
            "all candidate BLS keys must be distinct"
        );
        let escrow = validator_xor_escrow(&network.genesis(), &xor)?;
        ensure!(
            escrow.definition == xor,
            "genesis escrow must hold actual XOR"
        );
        let operators = network
            .validators()
            .iter()
            .chain(network.committee_validators())
            .map(|peer| {
                let account = peer.account_id();
                let client = rebind_blocking_client(
                    &network.validators()[0]
                        .client_for(&account, peer.streaming_key_pair().private_key().clone()),
                    |builder| builder.transaction_status_timeout = WAIT,
                );
                Ok((
                    peer.id(),
                    Operator {
                        account,
                        peer: peer.id(),
                        consensus_key: peer
                            .bls_key_pair()
                            .ok_or_else(|| eyre!("missing real BLS candidate key"))?
                            .clone(),
                        pop: peer
                            .bls_pop()
                            .ok_or_else(|| eyre!("missing real BLS possession proof"))?
                            .to_vec(),
                        client,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let fresh_peers = network
            .committee_validators()
            .iter()
            .map(iroha_test_network::NetworkPeer::id)
            .collect::<Vec<_>>();
        let candidates = fresh_peers
            .iter()
            .map(|peer| {
                operators
                    .get(peer)
                    .ok_or_else(|| eyre!("missing candidate operator"))
            })
            .collect::<Result<Vec<_>>>()?;
        let initial_height = read_on_dedicated_thread({
            let admin = admin.clone();
            let xor = xor.clone();
            let escrow = escrow.clone();
            let candidates = candidates.into_iter().cloned().collect::<Vec<_>>();
            move || -> Result<u64> {
                admit_candidates(&admin, &candidates, scenario == QualificationScenario::NominatedEight, network_id, &xor, &escrow)?;
                committee_status::height_until_blocking(&admin, Instant::now() + WAIT)
            }
        })
        .await
        .wrap_err("candidate admission worker failed")?;
        ensure!(
            initial_height < SELECTION,
            "candidate pool did not enter the selecting prestate"
        );
        let parliament_proposal = if scenario == QualificationScenario::ActivateSevenThenReturnFour
        {
            committee_parliament::fund_and_register_citizens(
                &network,
                &admin,
                &xor,
                genesis_bundle.block_hash,
            )
            .await?;
            Some(committee_parliament::stage_proposal(&admin).await?)
        } else {
            None
        };
        let initial_roster = network
            .validators()
            .iter()
            .map(iroha_test_network::NetworkPeer::id)
            .collect::<Vec<_>>();
        // Selection is certified at the final height of E. Preparation evidence
        // must also certify an E+1 block under the preparing authorization. The
        // progress helper stops exactly at its target, so pay for that successor
        // explicitly instead of relying on an accidental boundary overshoot.
        let selection = advance_to_height(&network, &initial_roster, SELECTION + 1).await?;
        let before = read_validator_committee(&admin, 2).await?;
        let selected = before
            .selected
            .as_ref()
            .ok_or_else(|| eyre!("boundary did not freeze E+2"))?;
        let preparation = selected.transition.preparation.clone();
        preparation.validate().map_err(|error| eyre!(error))?;
        let target = preparation
            .committee
            .iter()
            .map(|seat| seat.validator.clone())
            .collect::<BTreeSet<_>>();
        let expected = if scenario == QualificationScenario::NominatedEight {
            // The four 3,000 XOR founders win first, followed by A (2,100).
            // C has 1,600 independent support. B's score is now
            // (1 + 100/2100)/1610 > 1/1550, so D beats B. Self-only ranking
            // would exclude C, while total-bond ranking would exclude D.
            let mut expected = pool.clone();
            ensure!(expected.remove(&fresh_peers[1]), "missing candidate B");
            expected
        } else {
            ranked_target(
                &preparation,
                &pool,
                scenario.nomination_weighted().then_some(&genesis_voters),
                seats,
            )
        };
        ensure!(
            preparation.network_id == network_id
                && preparation.eligibility == eligibility
                && preparation.selection_epoch == 0
                && preparation.selection_height == SELECTION
                && preparation.target_epoch == 2
                && preparation.first_height == TARGET_FIRST
                && preparation.last_height == TARGET_LAST
                && preparation.authority_generation == 1
                && target.len() == seats
                && target == expected
                && target.is_subset(&pool),
            "selection must freeze the exact stake-backed 3f+1 committee, got {target:?}, expected {expected:?}"
        );
        ensure!(
            target.intersection(&genesis_voters).count() >= seats.saturating_sub(supplementary),
            "selected incumbent overlap must satisfy the actual candidate pool geometry"
        );
        for seat in &preparation.committee {
            ensure!(
                operators
                    .get(&seat.validator)
                    .is_some_and(|operator| operator.pop == seat.proof_of_possession),
                "frozen seat must carry its real BLS possession proof"
            );
        }
        Box::pin(run_custody_or_activation_scenario(
            scenario,
            &QualificationInputs {
                network: &network,
                admin: &admin,
                genesis_dkg: &genesis_dkg,
                genesis_catalogs: &genesis_catalogs,
                operators: &operators,
                genesis_voters: &genesis_voters,
                pool: &pool,
                first_preparation: &preparation,
                selection_input: selection.paid_input(SELECTION + 1)?,
                signed_genesis_hash: genesis_bundle.block_hash,
            },
            parliament_proposal,
        ))
        .await
    })
    .await;
    let closure = shutdown_all_cleanly(&network).await;
    Box::pin(network.shutdown_and_release()).await;
    match (result, closure) {
        (Ok(()), closure) => closure,
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(closure)) => Err(error).wrap_err(format!(
            "validator process closure also failed: {closure:#}"
        )),
    }
}

// Native authenticated history decoding runs inside the test driver during DKG.
// Bound its owning thread and runtime stacks explicitly, without an inherited env setting.
#[cfg(unix)]
fn run_network_qualification(scenario: QualificationScenario) -> Result<()> {
    let _descriptor_slots = iroha_test_network::reserve_disposable_ceremony_descriptors()?;
    run_on_qualification_runtime(scenario.seed(), move || {
        run_committee_qualification(scenario)
    })
}

// A single SCCP rotation spans multiple real one-hour epochs. Queue these
// scenarios before starting their runtimes so one scenario cannot exhaust
// another's network permit deadline while holding the same process's slot.
#[cfg(unix)]
static COMMITTEE_SCENARIO: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Own one named, explicitly sized thread and runtime for a real-peer qualification.
#[cfg(unix)]
fn run_on_qualification_runtime<F>(
    name: &'static str,
    qualification: impl FnOnce() -> F + Send + 'static,
) -> Result<()>
where
    F: Future<Output = Result<()>>,
{
    const NETWORK_STACK_BYTES: usize = 32 * 1024 * 1024;
    let scenario = COMMITTEE_SCENARIO.lock().expect("committee scenario lock");
    let handle = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(NETWORK_STACK_BYTES)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .thread_stack_size(NETWORK_STACK_BYTES)
                .enable_all()
                .build()
                .wrap_err("build the NPoS qualification test runtime")?
                .block_on(qualification())
        })
        .wrap_err("start the NPoS qualification test thread")?;
    let outcome = handle.join();
    // Release before propagating a worker panic to the test harness.
    drop(scenario);
    match outcome {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[test]
#[cfg(unix)]
fn committee_runtime_owns_the_scenario_slot_before_network_startup() -> Result<()> {
    run_on_qualification_runtime("committee-slot", || async {
        assert!(matches!(
            COMMITTEE_SCENARIO.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        Ok(())
    })
}

#[test]
#[cfg(unix)]
fn staking_self_bond_charges_separate_gas_asset_and_preserves_custody_after_restart() -> Result<()>
{
    run_on_qualification_runtime("npos-staking-gas", committee_staking_gas::run)
}

#[test]
#[cfg(unix)]
fn parliament_enacts_the_payout_lifecycle_then_a_noticed_retail_price_on_four_peers() -> Result<()>
{
    let _descriptor_slots = iroha_test_network::reserve_disposable_ceremony_descriptors()?;
    run_on_qualification_runtime("validation-fee-enactment", committee_ledger::run)
}

/// One session of the ledger that `scripts/validator_staking_ledger.py` keeps across months.
#[test]
#[ignore = "continues a durable ledger; run scripts/validator_staking_ledger.py"]
#[cfg(unix)]
fn aged_ledger_advances_one_session() -> Result<()> {
    let _descriptor_slots = iroha_test_network::reserve_disposable_ceremony_descriptors()?;
    run_on_qualification_runtime("staking-ledger", committee_ledger::workflow::run)
}

#[test]
#[cfg(unix)]
fn double_signing_voter_is_slashed_to_the_signed_sink_after_the_signed_delay() -> Result<()> {
    run_on_qualification_runtime(
        "npos-double-sign-slash",
        committee_slashing::run_double_sign_qualification,
    )
}

#[test]
#[cfg(unix)]
fn overfull_pool_freezes_seven_then_missing_incumbent_custody_certifies_four_retained() -> Result<()>
{
    run_network_qualification(QualificationScenario::WithheldIncumbentCustody)
}

#[test]
#[cfg(unix)]
fn five_candidates_freeze_exact_four_and_certify_retention_without_reroll() -> Result<()> {
    run_network_qualification(QualificationScenario::FiveCandidateRetention)
}

#[test]
#[cfg(unix)]
fn eleven_candidates_freeze_exact_seven_and_certify_retention_without_reroll() -> Result<()> {
    run_network_qualification(QualificationScenario::ElevenCandidateRetention)
}

#[test]
#[cfg(unix)]
fn complete_dkg_but_missing_target_custody_certifies_four_retained() -> Result<()> {
    run_network_qualification(QualificationScenario::MissingTargetCustody)
}

#[test]
#[cfg(unix)]
fn eight_candidates_use_overlapping_nominations_to_expand_four_to_seven() -> Result<()> {
    run_network_qualification(QualificationScenario::NominatedEight)
}

#[test]
#[cfg(unix)]
fn three_new_stakers_expand_four_to_seven_and_certify_the_successor() -> Result<()> {
    run_network_qualification(QualificationScenario::AdmitThree)
}

#[test]
#[cfg(unix)]
fn complete_real_xor_committee_rotates_four_to_seven_to_four() -> Result<()> {
    run_network_qualification(QualificationScenario::ActivateSevenThenReturnFour)
}

#[test]
fn progress_waits_for_each_submitted_height_and_stops_at_the_first_target_observation() -> Result<()>
{
    let target = 24;
    let observations = [
        [22, 22, 22, 22],
        [22, 22, 22, 22], // submission remains outstanding
        [23, 22, 22, 22],
        [23, 23, 23, 22],
        [23, 23, 23, 23],
        [23, 23, 23, 23], // the final progress input remains outstanding
        [23, 24, 23, 23],
        [24, 24, 23, 24],
        [24, 24, 24, 24],
    ];
    let mut pending = None;
    let mut submitted = Vec::new();
    for (index, heights) in observations.iter().enumerate() {
        match progress_action(heights, target, pending)? {
            ProgressAction::SubmitAt(height) => {
                assert!(
                    index == 0 || index == 4,
                    "duplicate progress submission while catching up"
                );
                submitted.push(height);
                pending = Some(height);
            }
            ProgressAction::AwaitCatchup => assert_ne!(index, observations.len() - 1),
            ProgressAction::Complete => assert_eq!(index, observations.len() - 1),
        }
    }
    assert_eq!(submitted, [23, 24]);
    assert_eq!(
        progress_action(&[24, 23, 23, 23], 24, None)?,
        ProgressAction::AwaitCatchup,
        "a peer reaching the cutoff suppresses further work even without a local pending input"
    );
    assert_eq!(
        progress_action(&[23, 22, 22, 22], 24, None)?,
        ProgressAction::AwaitCatchup
    );
    assert!(progress_action(&[], 24, None).is_err());
    Ok(())
}

fn signed_progress_fixture(nonce: u32) -> Result<Box<SignedTransaction>> {
    use iroha::data_model::{
        block::BlockHeader,
        transaction::{FeeChargeKind, FeeChargeLimit, TransactionBuilder},
    };

    let network = NetworkId::from_genesis_hash(
        iroha::crypto::HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"progress")),
    );
    let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, TAIRA_XOR.parse()?, 2_u64.into());
    let mut builder = TransactionBuilder::new(
        network,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(vec![limit], None),
    );
    builder.set_nonce(nonce.try_into()?);
    Ok(Box::new(builder.try_sign(
        iroha_test_samples::ALICE_KEYPAIR.private_key(),
    )?))
}

#[test]
fn paid_checkpoint_requires_its_own_signed_submission() -> Result<()> {
    let input = signed_progress_fixture(1)?;
    let mut window = ProgressWindow::default();
    window.record_submission(SELECTION, input.clone())?;
    assert!(window.paid_input(SELECTION + 1).is_err());
    assert!(window.paid_input(SELECTION).is_err());
    window.record_submission(SELECTION + 1, input.clone())?;
    window.record_submission(SELECTION + 2, input.clone())?;
    assert!(
        window
            .record_submission(SELECTION + 1, signed_progress_fixture(2)?)
            .is_err()
    );
    assert!(
        window
            .record_submission(MAX_QUALIFICATION_HEIGHT + 1, input.clone())
            .is_err()
    );
    assert!(window.paid_input(SELECTION + 1)? == input.as_ref());
    assert!(window.paid_input(TARGET_FIRST).is_err());
    Ok(())
}

#[test]
fn exact_quorum_uses_only_three_f_plus_one_equal_vote_geometry() {
    for seats in 0..=64 {
        let result = exact_quorum(seats);
        if (4..=31).contains(&seats) && (seats - 1) % 3 == 0 {
            assert_eq!(result.unwrap() as usize, seats - (seats - 1) / 3);
        } else {
            assert!(result.is_err(), "unsupported roster of {seats} seats");
        }
    }
    assert!(exact_quorum(usize::MAX).is_err());
}

fn transition_fixture() -> Result<iroha::data_model::nexus::ValidatorCommitteeTransitionV1> {
    use norito::codec::DecodeAll as _;

    let encoded = include_str!("../../fixtures/validator_staking/norito_v1.tsv")
        .lines()
        .find_map(|line| line.strip_prefix("committee_transition\t"))
        .expect("committee transition fixture");
    let bytes = hex::decode(encoded)?;
    Ok(
        iroha::data_model::nexus::ValidatorCommitteeTransitionV1::decode_all(
            &mut bytes.as_slice(),
        )?,
    )
}

#[test]
fn self_bond_priority_changes_a_contested_seeded_draw_only_for_unequal_bonds() -> Result<()> {
    let preparation = transition_fixture()?.preparation;
    let pool = (1_u8..=5)
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], iroha::crypto::Algorithm::Ed25519);
            PeerId::new(key.public_key().clone())
        })
        .collect::<BTreeSet<_>>();
    let seeded = ranked_target(&preparation, &pool, None, 4);
    assert_eq!(seeded.len(), 4);
    assert_eq!(ranked_target(&preparation, &pool, Some(&pool), 4), seeded);
    // Lower the bond of one seeded winner. The fifth candidate now wins its seat.
    let lower = BTreeSet::from([seeded.first().unwrap().clone()]);
    let expected = pool.difference(&lower).cloned().collect::<BTreeSet<_>>();
    assert_eq!(
        ranked_target(&preparation, &pool, Some(&lower), 4),
        expected
    );
    Ok(())
}

#[test]
fn frozen_target_binds_epoch_height_interval_and_transition_id() -> Result<()> {
    let transition = transition_fixture()?;
    let target = transition.preparation;
    let mut next = transition.outcome.expect("activation fixture");
    // The SDK wire fixture uses a placeholder ID. Bind it to this exact preparation.
    next.transition_id = target.transition_id().map_err(|error| eyre!(error))?;
    verify_frozen_target(&next, &target)?;
    let mut changed = [next; 4];
    changed[0].epoch = target.selection_epoch;
    changed[1].first_height += 1;
    changed[2].last_height -= 1;
    changed[3].transition_id[0] ^= 1;
    for other in changed {
        assert!(verify_frozen_target(&other, &target).is_err());
    }
    Ok(())
}

#[test]
fn selection_attachment_binds_local_quorum_and_common_certified_result() -> Result<()> {
    use iroha::data_model::block::CommitCertificate;
    use iroha_core::{
        state::{StateReadOnly as _, World},
        sumeragi::{
            finality::build_proof,
            test_chain::{CertifiedTestChain, Signers, TestChainConfig},
        },
    };

    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000))
        .map_err(|error| eyre!("native fixture startup failed: {error:?}"))?;
    chain.commit_at(10_001, Vec::new());
    let view = chain.state().view();
    let deadline = Instant::now() + WAIT;
    let (mut journal, original) = finality_chain_from_proofs(
        view.chain_id(),
        chain.network_id(),
        chain.genesis().hash(),
        2,
        deadline,
        |height| Ok(build_proof(&view, height.get())?),
        chain.root_scope(),
    )?;
    let retained = &original[1];
    let original_qc = retained.commit_qc().unwrap();
    let other = chain.commit_qc(
        2,
        original_qc.block_hash,
        original_qc.result,
        Signers::LastThree,
    );
    assert_ne!(other.signers, original_qc.signers);
    let mut block = journal.blocks[1]
        .decode_block(finality_limits())
        .map_err(|error| eyre!(error))?;
    let certificate = block.commit_certificate().unwrap();
    block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
        certificate.consensus_header().to_vec(),
        norito::encode_canonical(&other)?,
        certificate.result_preimage().to_vec(),
        certificate.availability().to_vec(),
    )));
    let alternate = NativeFinalityArtifact::from_block(&block, finality_limits())
        .map_err(|error| eyre!(error))?;
    let first = std::mem::replace(&mut journal.blocks[1], alternate);
    assert_ne!(first, journal.blocks[1]);
    let local = authenticate_finality_journal(
        &journal,
        view.chain_id(),
        chain.network_id(),
        2,
        deadline,
        chain.root_scope(),
    )?;
    verify_selection_attachment(&local, retained, &journal.blocks[1])?;
    assert!(verify_selection_attachment(&local[..1], retained, &journal.blocks[1]).is_err());
    assert!(verify_selection_attachment(&local, retained, &first).is_err());
    assert!(verify_selection_attachment(&original, &local[1], &journal.blocks[1]).is_err());
    Ok(())
}

#[test]
fn committee_history_public_proofs_require_the_exact_genesis_anchored_prefix() -> Result<()> {
    use iroha_core::{
        state::{StateReadOnly as _, World},
        sumeragi::{
            finality::build_proof,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };

    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000))
        .map_err(|error| eyre!("native fixture startup failed: {error:?}"))?;
    chain.commit_at(10_001, Vec::new());
    chain.commit_at(10_002, Vec::new());
    let view = chain.state().view();
    let chain_id = view.chain_id().clone();
    let proofs = (1..=3)
        .map(|height| build_proof(&view, height))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let verify = |end, source: &[iroha::data_model::sumeragi_finality::SumeragiFinalityProof]| {
        let mut requested = Vec::new();
        let result = finality_chain_from_proofs(
            &chain_id,
            chain.network_id(),
            chain.genesis().hash(),
            end,
            Instant::now() + WAIT,
            |height| {
                requested.push(height.get());
                source
                    .get(usize::try_from(height.get() - 1)?)
                    .cloned()
                    .ok_or_else(|| eyre!("missing requested proof"))
            },
            chain.root_scope(),
        );
        (result, requested)
    };
    let (result, requested) = verify(3, &proofs);
    let (journal, certified) = result?;
    assert_eq!(requested, [1, 2, 3]);
    assert_eq!(certified.len(), 3);
    let xor = TAIRA_XOR.parse()?;
    let submitted = signed_progress_fixture(1)?;
    assert!(verify_paid_input(&certified[1], &xor, &submitted, None).is_err());
    assert!(verify_paid_successor(&certified, &certified[1], &xor, &submitted).is_err());
    assert!(verify_paid_successor(&certified, &certified[2], &xor, &submitted).is_err());
    for (artifact, proof) in journal.blocks.iter().zip(&proofs) {
        assert_eq!(artifact.block_wire, proof.block_wire);
    }
    assert!(
        verify(3, &proofs[..2]).0.is_err(),
        "missing tip must reject"
    );
    let mut changed = proofs.clone();
    changed.swap(1, 2);
    assert!(
        verify(3, &changed).0.is_err(),
        "reordered heights must reject"
    );
    let mut changed = proofs.clone();
    changed[1].block_wire[0] ^= 1;
    assert!(
        verify(3, &changed).0.is_err(),
        "changed canonical wire must reject"
    );
    let mut changed = proofs.clone();
    changed[1].committee.pop();
    assert!(
        verify(3, &changed).0.is_err(),
        "substituted proof metadata must reject"
    );
    let foreign = CertifiedTestChain::start(TestChainConfig::new(World::new(), 20_000))
        .map_err(|error| eyre!("foreign fixture startup failed: {error:?}"))?;
    let mut changed = proofs.clone();
    changed[0] = build_proof(&foreign.state().view(), 1)?;
    assert!(
        verify(3, &changed).0.is_err(),
        "foreign signed genesis must reject"
    );
    for end in [0, 1, MAX_QUALIFICATION_HEIGHT + 1] {
        let (result, requested) = verify(end, &proofs);
        assert!(result.is_err());
        assert!(
            requested.is_empty(),
            "invalid bounds must reject before fetching"
        );
    }
    assert!(
        finality_chain_from_proofs(
            &chain_id,
            chain.network_id(),
            chain.genesis().hash(),
            3,
            Instant::now(),
            |_| panic!("expired reads must not fetch"),
            chain.root_scope()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn committee_rotation_history_queries_only_successors_and_reuses_original_frames() -> Result<()> {
    use iroha_core::{
        state::{StateReadOnly as _, World},
        sumeragi::{
            finality::build_proof,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 30_000))
        .map_err(|error| eyre!("native history fixture startup failed: {error:?}"))?;
    // commit_at supplies actual clock-account Log work; these are not empty blocks.
    for at in 30_001..=30_004 {
        chain.commit_at(at, Vec::new());
    }
    let view = chain.state().view();
    let chain_id = view.chain_id().clone();
    let proofs = (1..=5)
        .map(|height| build_proof(&view, height))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let fetch = |height: NonZeroU64| Ok(proofs[usize::try_from(height.get() - 1)?].clone());
    let (mut journal, _) = finality_chain_from_proofs(
        &chain_id,
        chain.network_id(),
        chain.genesis().hash(),
        2,
        Instant::now() + WAIT,
        fetch,
        chain.root_scope(),
    )?;
    let mut original = journal
        .blocks
        .iter()
        .map(|artifact| {
            (
                artifact.block_wire.as_ptr(),
                artifact.block_wire.capacity(),
                artifact.block_wire.clone(),
            )
        })
        .collect::<Vec<_>>();
    let mut requested = Vec::new();
    let deadline = Instant::now() + WAIT;
    for end in 3..=5 {
        journal = append_finality_chain_from_proofs(
            &FinalityChainOrigin {
                chain_id: &chain_id,
                network_id: chain.network_id(),
                signed_genesis_hash: chain.genesis().hash(),
                root_scope: chain.root_scope(),
            },
            journal,
            end,
            deadline,
            |height| {
                requested.push(height.get());
                fetch(height)
            },
        )?;
        assert_eq!(journal.blocks.len(), usize::try_from(end)?);
        for (artifact, (pointer, capacity, bytes)) in journal.blocks.iter().zip(&original) {
            assert_eq!(artifact.block_wire.as_ptr(), *pointer);
            assert_eq!(artifact.block_wire.capacity(), *capacity);
            assert_eq!(&artifact.block_wire, bytes);
        }
        let retained_count = original.len();
        original.extend(journal.blocks.iter().skip(retained_count).map(|artifact| {
            (
                artifact.block_wire.as_ptr(),
                artifact.block_wire.capacity(),
                artifact.block_wire.clone(),
            )
        }));
        let (fresh, _) = finality_chain_from_proofs(
            &chain_id,
            chain.network_id(),
            chain.genesis().hash(),
            end,
            deadline,
            fetch,
            chain.root_scope(),
        )?;
        assert_eq!(
            norito::encode_canonical(&journal)?,
            norito::encode_canonical(&fresh)?
        );
    }
    assert_eq!(
        requested,
        [3, 4, 5],
        "old prefix rows must never be fetched again"
    );
    Ok(())
}

#[test]
fn committee_rotation_history_refuses_changed_prefix_missing_rows_and_expired_deadline()
-> Result<()> {
    use iroha_core::{
        state::{StateReadOnly as _, World},
        sumeragi::{
            finality::build_proof,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 40_000))
        .map_err(|error| eyre!("native history fixture startup failed: {error:?}"))?;
    chain.commit_at(40_001, Vec::new());
    chain.commit_at(40_002, Vec::new());
    let view = chain.state().view();
    let chain_id = view.chain_id().clone();
    let proofs = (1..=3)
        .map(|height| build_proof(&view, height))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let fetch = |height: NonZeroU64| Ok(proofs[usize::try_from(height.get() - 1)?].clone());
    let (base, _) = finality_chain_from_proofs(
        &chain_id,
        chain.network_id(),
        chain.genesis().hash(),
        2,
        Instant::now() + WAIT,
        fetch,
        chain.root_scope(),
    )?;
    for policy in 0..4 {
        let mut original = base.clone();
        let mut end = 3;
        let mut independent = chain.genesis().hash();
        let mut deadline = Instant::now() + WAIT;
        let expected = match policy {
            0 => {
                original.blocks.pop();
                "rotation phase must extend an original H2+ journal"
            }
            1 => {
                end = 2;
                "rotation phase must extend an original H2+ journal"
            }
            2 => {
                independent = iroha::crypto::HashOf::from_untyped_unchecked(Hash::new(
                    b"foreign independent genesis",
                ));
                "network differs from independent signed genesis"
            }
            _ => {
                deadline = Instant::now();
                "committee proof retrieval deadline elapsed"
            }
        };
        let error = append_finality_chain_from_proofs(
            &FinalityChainOrigin {
                chain_id: &chain_id,
                network_id: chain.network_id(),
                signed_genesis_hash: independent,
                root_scope: chain.root_scope(),
            },
            original,
            end,
            deadline,
            |_| panic!("invalid prefix/deadline must refuse before fetching"),
        )
        .expect_err("terminal admission cannot return a phase journal");
        assert!(error.to_string().contains(expected), "{error}");
    }
    let error = append_finality_chain_from_proofs(
        &FinalityChainOrigin {
            chain_id: &chain_id,
            network_id: chain.network_id(),
            signed_genesis_hash: chain.genesis().hash(),
            root_scope: chain.root_scope(),
        },
        base.clone(),
        3,
        Instant::now() + WAIT,
        |_| Err(eyre!("original successor read refused")),
    )
    .expect_err("original source failure terminates the ceremony");
    assert_eq!(error.to_string(), "original successor read refused");
    for changed in 0..3 {
        let mut original = base.clone();
        let mut successor = proofs[2].clone();
        match changed {
            0 => original.blocks[0].block_wire[0] ^= 1,
            1 => {
                original.blocks.swap(0, 1);
            }
            _ => {
                successor.committee.pop();
            }
        }
        let mut requested = Vec::new();
        assert!(
            append_finality_chain_from_proofs(
                &FinalityChainOrigin {
                    chain_id: &chain_id,
                    network_id: chain.network_id(),
                    signed_genesis_hash: chain.genesis().hash(),
                    root_scope: chain.root_scope()
                },
                original,
                3,
                Instant::now() + WAIT,
                |height| {
                    requested.push(height.get());
                    Ok(successor.clone())
                }
            )
            .is_err(),
            "changed original native prefix/proof metadata must not publish"
        );
        assert_eq!(requested, [3]);
    }
    let mut requested = Vec::new();
    assert!(
        append_finality_chain_from_proofs(
            &FinalityChainOrigin {
                chain_id: &chain_id,
                network_id: chain.network_id(),
                signed_genesis_hash: chain.genesis().hash(),
                root_scope: chain.root_scope()
            },
            base,
            3,
            Instant::now() + WAIT,
            |height| {
                requested.push(height.get());
                Ok(proofs[1].clone())
            }
        )
        .is_err(),
        "a returned predecessor cannot replace the exact requested successor"
    );
    assert_eq!(requested, [3]);
    Ok(())
}

#[test]
fn native_finality_rejects_wrong_independent_genesis_before_query() {
    let native =
        iroha_core::sumeragi::test_chain::NativeFinalityFixture::start("committee-history-refusal");
    let root_scope = native.root_scope();
    let config = iroha::config::Config {
        chain: "committee-transition-unit".into(),
        network_id: NetworkId::from_genesis_hash(iroha::crypto::HashOf::from_untyped_unchecked(
            Hash::prehashed([0x5A; Hash::LENGTH]),
        )),
        key_pair: iroha_test_samples::ALICE_KEYPAIR.clone(),
        account: ALICE_ID.clone(),
        account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
        http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
        torii_api_url: "http://committee-transition.invalid/".parse().unwrap(),
        torii_request_timeout: iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT,
        basic_auth: None,
        api_token: None,
        transaction_add_nonce: false,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(10),
        sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
        sorafs_anonymity_policy: iroha_service_model::soranet::AnonymityPolicy::default(),
        sorafs_rollout_phase: iroha_service_model::soranet::RolloutPhase::default(),
    };
    let network_id = config.network_id;
    let client = Client::new(config).unwrap();
    let error = read_contiguous_finality_chain(
        &client,
        network_id,
        iroha::crypto::HashOf::from_untyped_unchecked(Hash::new(b"another signed genesis")),
        2,
        root_scope,
    )
    .expect_err("foreign independent source is rejected before any query");
    assert!(
        error
            .to_string()
            .contains("network differs from independent signed genesis")
    );
}

#[test]
fn committee_history_observation_keeps_original_read_deadline_before_query() -> Result<()> {
    let native =
        iroha_core::sumeragi::test_chain::NativeFinalityFixture::start("committee-history-refusal");
    let root_scope = native.root_scope();
    let config = iroha::config::Config {
        chain: "committee-deadline-unit".into(),
        network_id: NetworkId::from_genesis_hash(iroha::crypto::HashOf::from_untyped_unchecked(
            Hash::prehashed([0x5B; Hash::LENGTH]),
        )),
        key_pair: iroha_test_samples::ALICE_KEYPAIR.clone(),
        account: ALICE_ID.clone(),
        account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
        http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
        torii_api_url: "http://committee-deadline.invalid/".parse()?,
        torii_request_timeout: iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT,
        basic_auth: None,
        api_token: None,
        transaction_add_nonce: false,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(10),
        sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
        sorafs_anonymity_policy: iroha_service_model::soranet::AnonymityPolicy::default(),
        sorafs_rollout_phase: iroha_service_model::soranet::RolloutPhase::default(),
    };
    let network_id = config.network_id;
    let client = Client::new(config)?;
    let deadline = Instant::now();
    let error = read_contiguous_finality_chain_until(
        &client,
        network_id,
        network_id.into_genesis_hash(),
        2,
        deadline,
        root_scope,
    )
    .expect_err("an exhausted original observation deadline must not be renewed");
    assert!(
        error
            .to_string()
            .contains("committee proof retrieval deadline elapsed"),
        "expired custody observations must refuse before any endpoint query: {error}",
    );
    Ok(())
}

#[expect(
    dead_code,
    reason = "the rotation workload attaches its own roots; the shared harness's self-started two-bank `Exchange` flow is driven only by the native_amx_network target"
)]
#[path = "support/native_amx_harness.rs"]
mod amx_harness;
#[path = "native_amx_network/rotation.rs"]
mod amx_rotation;
#[path = "support/rotation_payments.rs"]
mod rotation_payments;
#[path = "support/status_poll.rs"]
mod status_poll;
