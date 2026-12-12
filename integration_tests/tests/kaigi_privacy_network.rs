//! Real four-validator final Kaigi authorization/usage lifecycle and persisted replay rejection.
//!
//! Genesis installs the governed keys: post-genesis signers cannot register verifying keys under
//! the default executor. Two participants prove independently from the same snapshot
//! and submit through different peers after a host grants one-use invitations.
//! Host operations still bind the complete roster read from all peers.
//! The standard RS16 path, exact four/three equal-vote committee and production proof budgets
//! remain enabled. The only resource override is one GiB of ordinary local storage per validator.
//! TODO: Run against the exact retained release daemon before claiming deployment evidence.

use super::privacy_exact12_network_support::{run_network_case, wait_for_transaction_on_peers};
use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sandbox;
use iroha::{
    blocking::Client,
    client::{AccountTransactionDraft, FeeQuoteRequest, TransactionFinalityFailure},
    kaigi::{
        KaigiMediaError, KaigiMediaOffer, KaigiMediaRoster, KaigiMediaSession,
        group::{KaigiGroupPublisher, KaigiGroupReceiver},
    },
};
use iroha_core::privacy_release_evidence::kaigi::{
    KaigiAuthorizationActionV1, build_kaigi_release_authorization_v1, build_kaigi_release_usage_v1,
    kaigi_release_verifier_references_v1, kaigi_release_verifier_registrations_v1,
};
use iroha_crypto::{HashOf, KeyPair};
use iroha_data_model::{
    Level, NetworkId, ValidationFail,
    account::{Account, AccountId},
    domain::Domain,
    isi::{
        Grant, InstructionBox, Log, Register, Transfer,
        error::{InstructionExecutionError, InvalidParameterError},
        kaigi::{JoinKaigi, LeaveKaigi},
    },
    kaigi::{
        KAIGI_STALE_ROSTER_ROOT_ERROR_V1, KAIGI_STALE_USAGE_CONTEXT_ERROR_V1, KaigiId,
        KaigiPrivacyMode, KaigiRecord, KaigiRoomPolicy, KaigiStatus, NewKaigi, kaigi_metadata_key,
    },
    prelude::{AssetId, FindDomainById, HasMetadata},
    transaction::{FeePaymentIntent, SignedTransaction, error::TransactionRejectionReason},
};
use iroha_executor_data_model::permission::{
    domain::CanModifyDomainMetadata, governance::CanManageVerifyingKeys,
};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use iroha_test_network::{NetworkBuilder, init_instruction_registry, read_on_dedicated_thread};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, SAMPLE_GENESIS_ACCOUNT_ID, gen_account_in};
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};

const TEST_NAME: &str = "four_validator_kaigi_private_lifecycle_replay_and_restart";
const SUBMIT_TIMEOUT: Duration = Duration::from_secs(180);
const CONVERGENCE_TIMEOUT: Duration = Duration::from_secs(180);
const RESTART_TIMEOUT: Duration = Duration::from_secs(120);

fn bounded_client(client: Client) -> Client {
    integration_tests::sync::rebind_blocking_client(&client, |configured| {
        configured.transaction_status_timeout = SUBMIT_TIMEOUT;
        configured.torii_request_timeout = Duration::from_secs(45);
        configured.transaction_ttl = Some(Duration::from_secs(300));
    })
}

async fn prepare(
    client: &Client,
    label: &str,
    instructions: Vec<InstructionBox>,
) -> Result<SignedTransaction> {
    let mut metadata = Metadata::default();
    metadata.insert("kaigi_release_step".parse::<Name>()?, Json::new(label));
    let account = client.account_client();
    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        instructions,
        FeePaymentIntent::authority(Vec::new(), None),
        metadata,
    ))?;
    let quote = timeout(
        SUBMIT_TIMEOUT,
        account.quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload }),
    )
    .await
    .map_err(|_| eyre!("{label}: fee quote timed out"))??;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent),
        "fee quote changed payer or gas bound"
    );
    payload.fee_payment = quote.intent;
    Ok(account.sign_transaction(payload)?)
}

async fn submit_exact(
    client: &Client,
    transaction: &SignedTransaction,
) -> Result<HashOf<SignedTransaction>> {
    timeout(
        SUBMIT_TIMEOUT,
        client
            .account_client()
            .submit_transaction_and_wait(transaction),
    )
    .await
    .map_err(|_| eyre!("Kaigi signed submission timed out"))?
}

/// Submit, and on a terminal rejection read its exact reason as the signer. The public
/// status route carries none, so the signed details route is the only native evidence.
async fn submit_resolving_rejection(
    client: &Client,
    transaction: &SignedTransaction,
) -> Result<HashOf<SignedTransaction>> {
    let error = match submit_exact(client, transaction).await {
        Ok(hash) => return Ok(hash),
        Err(error) => error,
    };
    let rejected = error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<TransactionFinalityFailure>())
        .any(|failure| failure.response().status.kind == "Rejected");
    if !rejected {
        return Err(error);
    }
    let client = client.clone();
    let transaction = transaction.clone();
    let reason = read_on_dedicated_thread(move || {
        Ok(client
            .client()
            .get_transaction_rejection_reason(&transaction)?)
    })
    .await?;
    Err(eyre!(reason))
}

async fn applied(
    clients: &[Client],
    signer: &Client,
    label: &str,
    instructions: Vec<InstructionBox>,
) -> Result<SignedTransaction> {
    let transaction = prepare(signer, label, instructions).await?;
    submit_applied(clients, signer, label, &transaction).await?;
    Ok(transaction)
}

async fn submit_applied(
    clients: &[Client],
    signer: &Client,
    label: &str,
    transaction: &SignedTransaction,
) -> Result<()> {
    let hash = submit_exact(signer, transaction)
        .await
        .wrap_err_with(|| format!("{label}: signed instruction must be Applied"))?;
    ensure!(
        hash == transaction.hash(),
        "Applied response substituted the transaction hash"
    );
    wait_for_transaction_on_peers(clients, transaction, label, CONVERGENCE_TIMEOUT).await
}

async fn read_record(client: &Client, call: &KaigiId) -> Result<Option<KaigiRecord>> {
    let client = client.clone();
    let call = call.clone();
    read_on_dedicated_thread(move || {
        let domain = client
            .client()
            .query_single(FindDomainById::new(call.domain_id.clone()))?;
        let key = kaigi_metadata_key(&call.call_name)?;
        domain
            .metadata()
            .get(&key)
            .cloned()
            .map(|value| {
                value
                    .try_into_any_norito::<KaigiRecord>()
                    .map_err(Into::into)
            })
            .transpose()
    })
    .await
}

async fn identical_records(
    clients: &[Client],
    call: &KaigiId,
    expected: Option<&KaigiRecord>,
) -> Result<Option<KaigiRecord>> {
    let deadline = Instant::now() + CONVERGENCE_TIMEOUT;
    loop {
        let mut records = Vec::with_capacity(clients.len());
        for client in clients {
            records.push(read_record(client, call).await?);
        }
        if records.iter().all(|record| record == &records[0]) {
            if let Some(expected) = expected {
                ensure!(
                    records[0].as_ref() == Some(expected),
                    "all peers converged to a mutated Kaigi record"
                );
            }
            return Ok(records.remove(0));
        }
        ensure!(
            Instant::now() < deadline,
            "Kaigi records did not converge before deadline"
        );
        sleep(Duration::from_millis(200)).await;
    }
}

/// Read a signer's own standing, which is all a real client has to prove from.
async fn standing(client: &Client, call: &KaigiId) -> Result<norito::json::Value> {
    let client = client.clone();
    let call = call.clone();
    read_on_dedicated_thread(move || client.client().get_kaigi_call_participation_json(&call)).await
}

fn ensure_standing(
    observed: &norito::json::Value,
    active: bool,
    admission_granted: bool,
    sequence: u64,
    commitment: Option<&iroha_data_model::kaigi::KaigiParticipantCommitment>,
    record: &KaigiRecord,
) -> Result<()> {
    use norito::json::Value;
    let status = match record.status {
        KaigiStatus::Active => "active",
        KaigiStatus::Ended => "ended",
    };
    ensure!(
        observed.get("call_id").and_then(Value::as_str) == Some(record.id.to_string().as_str())
            && observed.get("privacy_mode").and_then(Value::as_str) == Some("private")
            && observed.get("is_host").and_then(Value::as_bool) == Some(sequence == 0)
            && observed.get("status").and_then(Value::as_str) == Some(status)
            && observed.get("expires_at_ms").and_then(Value::as_u64)
                == Some(record.expires_at_ms())
            && observed.get("active").and_then(Value::as_bool) == Some(active)
            && observed.get("admission_granted").and_then(Value::as_bool)
                == Some(admission_granted)
            && observed.get("segments_recorded").and_then(Value::as_u64)
                == Some(u64::from(record.segments_recorded))
            && observed.get("sequence").and_then(Value::as_u64) == Some(sequence)
            && observed
                .get("active_commitment_hex")
                .and_then(Value::as_str)
                == commitment
                    .map(|commitment| hex::encode(commitment.commitment.to_le_bytes()))
                    .as_deref()
            && observed.get("roster_root_hex").and_then(Value::as_str)
                == Some(hex::encode(<[u8; 32]>::from(record.roster_root())).as_str()),
        "standing differs from the retained record: {observed:?}"
    );
    Ok(())
}

// Mutate only the native transcript. Canonical framing, public inputs and
// verifier identity remain unchanged, so the network tests cryptographic failure.
fn corrupt_native_proof(proof: &[u8]) -> Result<Vec<u8>> {
    use iroha_data_model::zk::{BackendTag, NativePipaRProofV1, OpenVerifyEnvelope};
    let mut envelope: OpenVerifyEnvelope = norito::decode_canonical(proof)?;
    ensure!(
        envelope.backend == BackendTag::NativePipaRPasta,
        "expected native PIPA-R fixture"
    );
    let mut carrier: NativePipaRProofV1 = norito::decode_canonical(&envelope.proof_bytes)?;
    ensure!(!carrier.proof.is_empty(), "fixture has no native proof");
    let middle = carrier.proof.len() / 2;
    carrier.proof[middle] ^= 1;
    envelope.proof_bytes = norito::encode_canonical(&carrier)?;
    Ok(norito::encode_canonical(&envelope)?)
}

fn smart_contract_error(message: &str) -> InstructionExecutionError {
    InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
        message.into(),
    ))
}

fn require_native_rejection(
    result: Result<HashOf<SignedTransaction>>,
    expected: InstructionExecutionError,
) -> Result<()> {
    let error = result
        .err()
        .ok_or_else(|| eyre!("invalid Kaigi action was Applied"))?;
    let Some(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(reason))) =
        error.downcast_ref::<TransactionRejectionReason>()
    else {
        return Err(eyre!(
            "transport, timeout, fee or unrelated rejection cannot establish Kaigi proof rejection: {error:?}"
        ));
    };
    ensure!(
        reason == &expected,
        "expected exact native {expected:?}, got {reason:?}"
    );
    Ok(())
}

async fn rejected_unchanged(
    clients: &[Client],
    host: &Client,
    signer: &Client,
    call: &KaigiId,
    label: &str,
    instruction: InstructionBox,
    expected_error: InstructionExecutionError,
    expected: Option<&KaigiRecord>,
) -> Result<()> {
    let transaction = prepare(signer, label, vec![instruction]).await?;
    require_native_rejection(
        submit_resolving_rejection(signer, &transaction).await,
        expected_error,
    )?;
    // An independently Applied barrier separates a real rejection from a stalled node.
    applied(
        clients,
        host,
        &format!("{label}-barrier"),
        vec![Log::new(Level::INFO, format!("Kaigi rejection barrier {label}")).into()],
    )
    .await?;
    let observed = identical_records(clients, call, expected).await?;
    if expected.is_none() {
        ensure!(observed.is_none(), "rejected create stored a call");
    }
    Ok(())
}

async fn common_commit(clients: &[Client]) -> Result<()> {
    let deadline = Instant::now() + CONVERGENCE_TIMEOUT;
    loop {
        let mut subjects = Vec::new();
        for client in clients {
            let client = client.clone();
            let status =
                read_on_dedicated_thread(move || client.client().get_sumeragi_status()).await?;
            ensure!(status.halted.is_none(), "fail-stopped consensus");
            subjects.push(status.committed_height);
        }
        if subjects.len() == clients.len() && subjects.iter().all(|subject| *subject == subjects[0])
        {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "four peers did not converge to one committed height"
        );
        sleep(Duration::from_millis(200)).await;
    }
}

async fn restart_persisted(
    network: &sandbox::SerializedNetwork,
    clients: &[Client],
    call: &KaigiId,
    expected: &KaigiRecord,
    label: &str,
) -> Result<()> {
    let peer = network.peers()[3].clone();
    let config_layers = network.config_layers().collect::<Vec<_>>();
    let old_pid = peer
        .process_id()
        .await
        .ok_or_else(|| eyre!("restart peer has no running process"))?;
    ensure!(
        peer.shutdown_if_started().await,
        "selected validator was not running"
    );
    let barrier = applied(
        &clients[..3],
        &clients[0],
        label,
        vec![Log::new(Level::INFO, format!("Kaigi persisted restart {label}")).into()],
    )
    .await?;
    timeout(
        RESTART_TIMEOUT,
        peer.start_checked(config_layers.iter(), None),
    )
    .await
    .map_err(|_| eyre!("Kaigi validator restart timed out"))??;
    let new_pid = peer
        .process_id()
        .await
        .ok_or_else(|| eyre!("restarted validator has no process"))?;
    ensure!(old_pid != new_pid, "restart reused the original process");
    wait_for_transaction_on_peers(clients, &barrier, label, CONVERGENCE_TIMEOUT).await?;
    identical_records(clients, call, Some(expected)).await?;
    common_commit(clients).await
}

fn invitation(call: &KaigiId, participant: &AccountId) -> InstructionBox {
    JoinKaigi {
        call_id: call.clone(),
        participant: participant.clone(),
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    }
    .into()
}

/// The local test peers have settled the previous submission and are idle.
/// Use the exact committed header's clock, independent of the HTTP response time.
async fn media_clock(client: &Client, network: &sandbox::SerializedNetwork) -> Result<u64> {
    let scope = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
        .sumeragi_context
        .root_scope;
    let client = client.clone();
    read_on_dedicated_thread(move || {
        let status = client.client().get_sumeragi_status()?;
        let height = std::num::NonZeroU64::new(status.committed_height)
            .ok_or_else(|| eyre!("media check requires a committed height"))?;
        let proof = client.client().get_sumeragi_finality_proof(height, scope)?;
        let block = iroha_data_model::block::decode_framed_signed_block(&proof.block_wire)
            .map_err(|err| eyre!("invalid Kaigi media clock block {err:?}"))?;
        ensure!(
            block.header().height() == height,
            "wrong block in Kaigi media clock"
        );
        Ok(u64::try_from(block.header().creation_time().as_millis())?)
    })
    .await
}

/// This fixture has no account rekeys. Check the actual three-party encrypted
/// stream using the full record all four validators agreed upon.
fn open_group(
    network: NetworkId,
    record: &KaigiRecord,
    ledger_ms: u64,
    listeners: [&KeyPair; 2],
) -> Result<(KaigiGroupPublisher, Vec<KaigiGroupReceiver>)> {
    let roster = KaigiMediaRoster::from_private_record(network, record, |id| Some(id.clone()))?;
    let view = roster.at(ledger_ms);
    let mut senders = Vec::new();
    let mut viewers = Vec::new();
    for listener in listeners {
        let (pending, offer) = KaigiMediaOffer::start(view, &ALICE_KEYPAIR, listener.public_key())?;
        let (viewer, answer) =
            KaigiMediaSession::accept(view, listener, ALICE_KEYPAIR.public_key(), &offer)?;
        senders.push((
            listener.public_key().clone(),
            pending.finish(view, &answer)?,
        ));
        viewers.push(viewer);
    }
    let (mut sender, deliveries) = KaigiGroupPublisher::start(view, &ALICE_KEYPAIR, senders)?;
    ensure!(
        deliveries.len() == listeners.len(),
        "incomplete group distribution"
    );
    let frame = sender.seal(view, b"before eviction")?;
    let mut receivers = Vec::new();
    for ((listener, mut channel), delivery) in listeners.into_iter().zip(viewers).zip(deliveries) {
        ensure!(
            &delivery.recipient == listener.public_key(),
            "swapped delivery"
        );
        let mut receiver = KaigiGroupReceiver::accept(
            view,
            ALICE_KEYPAIR.public_key(),
            listener.public_key(),
            &mut channel,
            &delivery.wire,
        )?;
        ensure!(
            receiver.open(view, &frame)? == b"before eviction",
            "wrong group payload"
        );
        ensure!(
            receiver.open(view, &frame) == Err(KaigiMediaError::Replay),
            "group replay accepted"
        );
        receivers.push(receiver);
    }
    Ok((sender, receivers))
}

/// Keep a second call live across the same restart that tests voluntary departure.
/// One peer will have a live commitment, the other a host-revoked sequence.
async fn authenticated_admission(
    clients: &[Client],
    member: &Client,
    other_member: &Client,
    domain: &DomainId,
    network: &sandbox::SerializedNetwork,
    listeners: [&KeyPair; 2],
) -> Result<(KaigiRecord, JoinKaigi)> {
    let host = &clients[0];
    let network_id = *host.client().network_id();
    let participant = member.client().account();
    let other = other_member.client().account();
    let call = KaigiId::new(domain.clone(), "authenticated_lifecycle".parse()?);
    let mut template = NewKaigi::with_defaults(call.clone(), ALICE_ID.clone());
    template.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    template.room_policy = KaigiRoomPolicy::Authenticated;
    template.max_participants = Some(2);
    let created = build_kaigi_release_authorization_v1(
        network_id,
        &KaigiRecord::from_new(&template, 0),
        &ALICE_ID,
        0,
        KaigiAuthorizationActionV1::HostCreate,
    );
    applied(
        clients,
        host,
        "authenticated-create",
        vec![created.create(template).into()],
    )
    .await?;
    let initial = identical_records(clients, &call, None)
        .await?
        .ok_or_else(|| eyre!("authenticated Create omitted record"))?;
    ensure!(
        initial.room_policy == KaigiRoomPolicy::Authenticated
            && initial.host_commitment == Some(created.commitment)
            && initial.nullifier_log == [created.nullifier]
            && initial.roster_commitments.is_empty()
            && initial.private_participation.entries().is_empty()
            && initial.participant_metadata.is_empty(),
        "authenticated Create must not grant membership"
    );
    for signer in [member, other_member] {
        ensure_standing(
            &standing(signer, &call).await?,
            false,
            false,
            1,
            None,
            &initial,
        )?;
    }
    rejected_unchanged(
        clients,
        host,
        member,
        &call,
        "non-host-invitation",
        invitation(&call, other),
        smart_contract_error("only the host may invite other accounts"),
        Some(&initial),
    )
    .await?;
    applied(
        clients,
        host,
        "authenticated-invitations",
        vec![invitation(&call, participant), invitation(&call, other)],
    )
    .await?;
    let invited = identical_records(clients, &call, None)
        .await?
        .ok_or_else(|| eyre!("invitations removed call"))?;
    let mut without_grants = invited.clone();
    without_grants.participant_metadata.clear();
    ensure!(
        without_grants == initial,
        "a grant changed the roster before consent"
    );
    for signer in [member, other_member] {
        let pending = standing(signer, &call).await?;
        ensure_standing(&pending, false, true, 1, None, &invited)?;
        ensure!(
            pending.get("host_account_id").is_none(),
            "invitation disclosed the private host"
        );
    }

    // The participants share this one committed snapshot. A rejected proof
    // must leave both grants intact for the real, independently signed joins.
    let first = build_kaigi_release_authorization_v1(
        network_id,
        &invited,
        participant,
        1,
        KaigiAuthorizationActionV1::Join,
    );
    let second = build_kaigi_release_authorization_v1(
        network_id,
        &invited,
        other,
        1,
        KaigiAuthorizationActionV1::Join,
    );
    ensure!(
        first.root != second.root,
        "different subjects shared a pre-state digest"
    );
    let prior_join = first.join(&call, participant);
    let mut wrong_context = prior_join.clone();
    wrong_context.roster_root = Some(invited.roster_root());
    rejected_unchanged(
        clients,
        host,
        member,
        &call,
        "whole-roster-instead-of-subject",
        wrong_context.into(),
        smart_contract_error(
            "Kaigi authorization digest differs from authenticated participant standing",
        ),
        Some(&invited),
    )
    .await?;
    let first_tx = prepare(member, "concurrent-join-a", vec![prior_join.clone().into()]).await?;
    let second_tx = prepare(
        other_member,
        "concurrent-join-b",
        vec![second.join(&call, other).into()],
    )
    .await?;
    // Both fee quotes and signatures exist before either transaction is submitted.
    // Never re-prove, re-sign or retry in the winning peer's order.
    let (a, b) = tokio::join!(
        submit_applied(clients, member, "concurrent-join-a", &first_tx),
        submit_applied(clients, other_member, "concurrent-join-b", &second_tx),
    );
    a?;
    b?;
    let both = identical_records(clients, &call, None)
        .await?
        .ok_or_else(|| eyre!("concurrent joins removed call"))?;
    // Only the two serial orders are legal. Commitments and nullifiers must
    // have the same order, while ownership is always by original account.
    let mut expected = initial;
    let mut joins = [(participant, &first), (other, &second)];
    if both.roster_commitments.first() == Some(&second.commitment) {
        joins.reverse();
    }
    for (owner, proof) in joins {
        expected
            .private_participation
            .commit_join(owner, 1, proof.commitment.commitment)?;
        expected.push_commitment(proof.commitment);
        expected.push_nullifier(proof.nullifier);
    }
    ensure!(
        both == expected,
        "concurrent joins did not consume exactly both grants"
    );
    for (signer, proof) in [(member, &first), (other_member, &second)] {
        ensure_standing(
            &standing(signer, &call).await?,
            true,
            false,
            1,
            Some(&proof.commitment),
            &both,
        )?;
    }

    let (mut sender, mut receivers) = open_group(
        network_id,
        &both,
        media_clock(host, network).await?,
        listeners,
    )?;
    let eviction = LeaveKaigi {
        call_id: call.clone(),
        participant: participant.clone(),
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    };
    applied(clients, host, "host-eviction", vec![eviction.into()]).await?;
    expected
        .private_participation
        .commit_leave(participant, 1, first.commitment.commitment)?;
    ensure!(
        expected.remove_commitment(&first.commitment),
        "missing evicted commitment"
    );
    // A host moderation action advances the sequence without a participant nullifier.
    identical_records(clients, &call, Some(&expected)).await?;
    let remaining =
        KaigiMediaRoster::from_private_record(network_id, &expected, |id| Some(id.clone()))?;
    let view = remaining.at(media_clock(host, network).await?);
    ensure!(
        sender.seal(view, b"after eviction") == Err(KaigiMediaError::Rekey),
        "sender retained the old group key"
    );
    for receiver in &mut receivers {
        ensure!(
            receiver.open(view, &[]) == Err(KaigiMediaError::Rekey),
            "listener retained the old group key"
        );
    }
    ensure!(
        matches!(
            KaigiMediaOffer::start(view, &ALICE_KEYPAIR, listeners[0].public_key()),
            Err(KaigiMediaError::Membership)
        ),
        "removed participant can negotiate a new channel"
    );
    ensure_standing(
        &standing(member, &call).await?,
        false,
        false,
        2,
        None,
        &expected,
    )?;
    ensure_standing(
        &standing(other_member, &call).await?,
        true,
        false,
        1,
        Some(&second.commitment),
        &expected,
    )?;
    Ok((expected, prior_join))
}

async fn authenticated_rejoin(
    clients: &[Client],
    member: &Client,
    evicted: &KaigiRecord,
    prior_join: JoinKaigi,
) -> Result<KaigiRecord> {
    let host = &clients[0];
    let participant = member.client().account();
    let network_id = *host.client().network_id();
    let call = &evicted.id;
    identical_records(clients, call, Some(evicted)).await?;
    ensure_standing(
        &standing(member, call).await?,
        false,
        false,
        2,
        None,
        evicted,
    )?;
    let next = build_kaigi_release_authorization_v1(
        network_id,
        evicted,
        participant,
        2,
        KaigiAuthorizationActionV1::Join,
    );
    rejected_unchanged(
        clients,
        host,
        member,
        call,
        "evicted-without-fresh-invitation",
        next.join(call, participant).into(),
        smart_contract_error("Kaigi admission requires a fresh host invitation"),
        Some(evicted),
    )
    .await?;
    applied(
        clients,
        host,
        "fresh-invitation",
        vec![invitation(call, participant)],
    )
    .await?;
    let invited = identical_records(clients, call, None)
        .await?
        .ok_or_else(|| eyre!("fresh invitation removed call"))?;
    ensure_standing(
        &standing(member, call).await?,
        false,
        true,
        2,
        None,
        &invited,
    )?;
    // With a grant actually present, replay must fail on the old nullifier,
    // not just the admission check. Failure must not consume the fresh grant.
    rejected_unchanged(
        clients,
        host,
        member,
        call,
        "evicted-old-proof-after-restart",
        prior_join.into(),
        smart_contract_error("nullifier already used"),
        Some(&invited),
    )
    .await?;
    applied(
        clients,
        member,
        "authenticated-rejoin",
        vec![next.join(call, participant).into()],
    )
    .await?;
    let mut expected = evicted.clone();
    expected
        .private_participation
        .commit_join(participant, 2, next.commitment.commitment)?;
    expected.push_commitment(next.commitment);
    expected.push_nullifier(next.nullifier);
    identical_records(clients, call, Some(&expected)).await?;
    ensure_standing(
        &standing(member, call).await?,
        true,
        false,
        2,
        Some(&next.commitment),
        &expected,
    )?;
    let end = build_kaigi_release_authorization_v1(
        network_id,
        &expected,
        &ALICE_ID,
        0,
        KaigiAuthorizationActionV1::HostEnd,
    );
    applied(
        clients,
        host,
        "authenticated-end",
        vec![end.end(call).into()],
    )
    .await?;
    let terminal = identical_records(clients, call, None)
        .await?
        .ok_or_else(|| eyre!("authenticated End removed call"))?;
    expected.status = KaigiStatus::Ended;
    let end_ms = terminal
        .ended_at_ms
        .ok_or_else(|| eyre!("missing end time"))?;
    ensure!(
        (expected.created_at_ms..expected.expires_at_ms()).contains(&end_ms),
        "normal host End must precede the exclusive cutoff"
    );
    expected.ended_at_ms = Some(end_ms);
    expected.push_nullifier(end.nullifier);
    ensure!(
        terminal == expected,
        "authenticated End lost either participant history"
    );
    Ok(terminal)
}

#[test]
#[ignore = "requires an exact same-candidate daemon and an explicit real four-validator network"]
fn four_validator_kaigi_private_lifecycle_replay_and_restart() -> Result<()> {
    run_network_case(TEST_NAME, lifecycle)
}

async fn lifecycle() -> Result<()> {
    ensure!(
        std::env::var("IROHA_TEST_REQUIRE_NETWORK").as_deref() == Ok("1"),
        "real Kaigi release test requires IROHA_TEST_REQUIRE_NETWORK=1"
    );
    init_instruction_registry();
    let domain = DomainId::try_new("kaigi", "universal")?;
    let (participant, participant_key) = gen_account_in("kaigi");
    let (other, other_key) = gen_account_in("kaigi");
    let refs = kaigi_release_verifier_references_v1();
    let registrations = kaigi_release_verifier_registrations_v1();
    // The relation-selecting Kaigi verifying keys are committed chain policy: genesis
    // installs them in `zk_validity_policy_v1`. A node configuration cannot select them.
    let mut zk_policy = iroha_core::zk_validity_policy::ZkValidityPolicyV1::protocol_default();
    let [authorization_vk, usage_vk] =
        refs.map(|key| iroha_core::zk_validity_policy::ZkVerifyingKeyRefV1 {
            backend: key.backend,
            name: key.name,
        });
    zk_policy.proofs.kaigi_authorization_vk = Some(authorization_vk);
    zk_policy.proofs.kaigi_usage_vk = Some(usage_vk);
    let mut builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_permissioned_consensus()
        .with_block_cadence(Duration::from_millis(100))
        .with_genesis_instruction(iroha_data_model::isi::SetParameter::new(
            iroha_data_model::parameter::Parameter::Custom(zk_policy.into_custom_parameter()),
        ))
        .with_genesis_instruction(Register::domain(Domain::new(domain.clone())))
        .with_genesis_instruction(Register::account(Account::new(participant.clone())))
        .with_genesis_instruction(Register::account(Account::new(other.clone())))
        .with_genesis_instruction(Grant::account_permission(
            CanModifyDomainMetadata {
                domain: domain.clone(),
            },
            ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            CanManageVerifyingKeys,
            SAMPLE_GENESIS_ACCOUNT_ID.clone(),
        ));
    for registration in registrations {
        builder = builder.with_genesis_instruction(registration);
    }
    let builder = builder.with_config_layer(move |layer| {
        layer.write(
            ["nexus", "storage", "local_budget_bytes"],
            1_073_741_824_i64,
        );
    });
    let network = sandbox::start_network_async_or_skip(builder, TEST_NAME)
        .await?
        .ok_or_else(|| eyre!("mandatory real Kaigi network was skipped"))?;
    let result: Result<()> = async {
        ensure!(
            network.peers().len() == 4,
            "Kaigi requires exactly four validators"
        );
        let clients = network
            .peers()
            .iter()
            .map(|peer| bounded_client(peer.client()))
            .collect::<Vec<_>>();
        let host = clients[0].clone();
        let member = bounded_client(
            network.peers()[0].client_for(&participant, participant_key.private_key().clone()),
        );
        let other_member = bounded_client(
            network.peers()[1].client_for(&other, other_key.private_key().clone()),
        );
        let network_id: NetworkId = *host.client().network_id();
        ensure!(
            clients
                .iter()
                .all(|client| *client.client().network_id() == network_id)
                && *member.client().network_id() == network_id
                && *other_member.client().network_id() == network_id,
            "client network identities differ"
        );
        // Both independent signers pay ordinary fees from an Applied transfer.
        let fee_source = AssetId::new(
            iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?,
            ALICE_ID.clone(),
        );
        applied(
            &clients,
            &host,
            "fund-participant-fees",
            vec![
                Transfer::asset_quantity(fee_source.clone(), 100_000_u32, participant.clone()).into(),
                Transfer::asset_quantity(fee_source, 100_000_u32, other.clone()).into(),
            ],
        )
        .await?;
        let mut call = NewKaigi::with_defaults(
            KaigiId::new(domain.clone(), "private_lifecycle".parse()?),
            ALICE_ID.clone(),
        );
        call.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
        call.room_policy = KaigiRoomPolicy::Public;
        call.gas_rate_per_minute = 17_250;
        call.max_participants = Some(2);
        let empty = KaigiRecord::from_new(&call, 0);
        let created = build_kaigi_release_authorization_v1(
            network_id,
            &empty,
            &ALICE_ID,
            0,
            KaigiAuthorizationActionV1::HostCreate,
        );
        let mut corrupt = created.create(call.clone());
        // Preserve canonical framing and all proof bytes while changing forbidden metadata.
        let mut envelope: iroha_data_model::zk::OpenVerifyEnvelope =
            norito::decode_canonical(corrupt.proof.as_ref().unwrap())?;
        envelope.aux.push(1);
        corrupt.proof = Some(norito::encode_canonical(&envelope)?);
        rejected_unchanged(
            &clients,
            &host,
            &host,
            call.id(),
            "tampered-create",
            corrupt.into(),
            smart_contract_error("failed to decode Kaigi authorization instances: invalid native PIPA-R envelope metadata"),
            None,
        )
        .await?;
        let create_tx = applied(
            &clients,
            &host,
            "create",
            vec![created.create(call.clone()).into()],
        )
        .await?;
        let created_at = Instant::now();
        let initial = identical_records(&clients, call.id(), None)
            .await?
            .ok_or_else(|| eyre!("Applied Create omitted record"))?;
        ensure!(
            initial.status == KaigiStatus::Active
                && initial.host_commitment.as_ref() == Some(&created.commitment)
                && initial.roster_commitments.is_empty()
                && initial.nullifier_log.len() == 1,
            "invalid created private state"
        );
        ensure!(
            initial.participants.is_empty(),
            "private call exposed a transparent roster"
        );
        ensure_standing(
            &standing(&host, call.id()).await?,
            true,
            false,
            0,
            Some(&created.commitment),
            &initial,
        )?;
        let newcomer = standing(&member, call.id()).await?;
        ensure_standing(&newcomer, false, true, 1, None, &initial)?;
        ensure!(
            newcomer.get("host_account_id").is_none(),
            "an account with no retained participation learned the private host"
        );
        let joined = build_kaigi_release_authorization_v1(
            network_id,
            &initial,
            &participant,
            1,
            KaigiAuthorizationActionV1::Join,
        );
        let other_join = build_kaigi_release_authorization_v1(
            network_id, &initial, &other, 1, KaigiAuthorizationActionV1::Join,
        );
        ensure!(
            other_join.root != joined.root && joined.root != initial.roster_root(),
            "join failed to bind a subject-specific pre-state"
        );
        rejected_unchanged(
            &clients,
            &host,
            &host,
            call.id(),
            "host-cannot-impersonate-participant",
            joined.join(call.id(), &participant).into(),
            smart_contract_error("private Kaigi participation must be signed by the participant"),
            Some(&initial),
        )
        .await?;
        let mut invalid_join = joined.join(call.id(), &participant);
        invalid_join.proof = Some(corrupt_native_proof(&joined.proof)?);
        rejected_unchanged(
            &clients,
            &host,
            &member,
            call.id(),
            "tampered-native-join-proof",
            invalid_join.into(),
            smart_contract_error("kaigi authorization proof verification failed: proof or verifying key failed cryptographic verification"),
            Some(&initial),
        )
        .await?;
        applied(
            &clients,
            &member,
            "join",
            vec![joined.join(call.id(), &participant).into()],
        )
        .await?;
        let active = identical_records(&clients, call.id(), None).await?.unwrap();
        ensure!(
            active.roster_commitments == vec![joined.commitment.clone()]
                && active.nullifier_log.len() == 2
                && active.participants.is_empty(),
            "joined roster state differs"
        );
        ensure!(
            active.private_participation.entries()[0].sequence() == 1
                && active.roster_root() != initial.roster_root(),
            "join did not bind first participation"
        );
        let joined_standing = standing(&member, call.id()).await?;
        ensure_standing(&joined_standing, true, false, 1, Some(&joined.commitment), &active)?;
        ensure!(
            joined_standing.get("host_account_id").is_some(),
            "a retained participant must learn the host it needs to prove against"
        );
        rejected_unchanged(
            &clients,
            &host,
            &member,
            call.id(),
            "replayed-join",
            joined.join(call.id(), &participant).into(),
            smart_contract_error("Kaigi private subject is already active"),
            Some(&active),
        )
        .await?;
        let usage = build_kaigi_release_usage_v1(network_id, &active);
        // On fast local networks the negative cases may complete before a
        // full usage segment has elapsed. Idle chains do not form blocks.
        tokio::time::sleep_until(created_at + Duration::from_millis(usage.duration_ms)).await;
        let mut altered_usage = usage.clone();
        altered_usage.billed_gas += 1;
        rejected_unchanged(
            &clients,
            &host,
            &host,
            call.id(),
            "tampered-usage",
            altered_usage.into(),
            smart_contract_error(KAIGI_STALE_USAGE_CONTEXT_ERROR_V1),
            Some(&active),
        )
        .await?;
        applied(&clients, &host, "usage", vec![usage.clone().into()]).await?;
        let used = identical_records(&clients, call.id(), None).await?.unwrap();
        ensure!(
            used.segments_recorded == 1
                && used.total_duration_ms == 1200
                && used.total_billed_gas == 345
                && used.roster_root() == active.roster_root()
                && used.nullifier_log == active.nullifier_log,
            "usage did not preserve exact roster/counters"
        );
        rejected_unchanged(
            &clients,
            &host,
            &host,
            call.id(),
            "replayed-usage",
            usage.into(),
            smart_contract_error("Kaigi usage commitment already recorded"),
            Some(&used),
        )
        .await?;
        let left = build_kaigi_release_authorization_v1(
            network_id,
            &used,
            &participant,
            1,
            KaigiAuthorizationActionV1::Leave,
        );
        ensure!(
            left.commitment == joined.commitment && left.nullifier != joined.nullifier,
            "leave changed opening or lost action separation"
        );
        // Both joins were proved before the first mutation. Both departures are
        // also ready before the first Leave, despite different intervening roots.
        applied(
            &clients,
            &other_member,
            "independent-join",
            vec![other_join.join(call.id(), &other).into()],
        )
        .await?;
        let both = identical_records(&clients, call.id(), None).await?.unwrap();
        ensure!(
            both.roster_commitments.len() == 2 && both.roster_root() != used.roster_root(),
            "a second pre-proved join must update the actual roster"
        );
        ensure_standing(&standing(&other_member, call.id()).await?, true, false, 1, Some(&other_join.commitment), &both)?;
        let other_leave = build_kaigi_release_authorization_v1(
            network_id, &both, &other, 1, KaigiAuthorizationActionV1::Leave,
        );
        applied(
            &clients,
            &member,
            "leave",
            vec![left.leave(call.id(), &participant).into()],
        )
        .await?;
        let remaining = identical_records(&clients, call.id(), None).await?.unwrap();
        ensure!(
            remaining.roster_commitments == vec![other_join.commitment] &&
                remaining.roster_root() != both.roster_root(),
            "first leave affected another member"
        );
        applied(
            &clients,
            &other_member,
            "independent-leave",
            vec![other_leave.leave(call.id(), &other).into()],
        )
        .await?;
        let departed = identical_records(&clients, call.id(), None).await?.unwrap();
        ensure!(
            departed.roster_commitments.is_empty()
                && departed.roster_root() == initial.roster_root()
                && departed.nullifier_log.len() == 5
                && departed.private_participation.entries().len() == 2
                && departed.private_participation.entries().iter().all(|entry|
                    entry.sequence() == 2 && entry.active_commitment().is_none()),
            "leave failed to preserve retired sequences"
        );
        ensure_standing(&standing(&other_member, call.id()).await?, false, true, 2, None, &departed)?;
        ensure_standing(&standing(&member, call.id()).await?, false, true, 2, None, &departed)?;
        let (evicted, previous_join) =
            authenticated_admission(&clients, &member, &other_member, &domain, &network, [&participant_key, &other_key]).await?;
        restart_persisted(&network, &clients, call.id(), &departed, "departed-restart").await?;
        let authenticated_terminal =
            authenticated_rejoin(&clients, &member, &evicted, previous_join).await?;
        rejected_unchanged(
            &clients,
            &host,
            &member,
            call.id(),
            "replayed-old-join-after-restart",
            joined.join(call.id(), &participant).into(),
            smart_contract_error("nullifier already used"),
            Some(&departed),
        )
        .await?;
        // Host end still requires an exact whole-roster snapshot.
        let stale = build_kaigi_release_authorization_v1(
            network_id,
            &active,
            &ALICE_ID,
            0,
            KaigiAuthorizationActionV1::HostEnd,
        );
        rejected_unchanged(
            &clients,
            &host,
            &host,
            call.id(),
            "stale-root-end",
            stale.end(call.id()).into(),
            smart_contract_error(KAIGI_STALE_ROSTER_ROOT_ERROR_V1),
            Some(&departed),
        )
        .await?;
        let rejoined = build_kaigi_release_authorization_v1(
            network_id,
            &departed,
            &participant,
            2,
            KaigiAuthorizationActionV1::Join,
        );
        ensure!(
            rejoined.commitment != joined.commitment && rejoined.nullifier != joined.nullifier,
            "rejoin reused first sequence opening"
        );
        applied(
            &clients,
            &member,
            "rejoin",
            vec![rejoined.join(call.id(), &participant).into()],
        )
        .await?;
        let reactivated = identical_records(&clients, call.id(), None).await?.unwrap();
        ensure!(
            reactivated.private_participation.entries().iter().any(|entry| entry.original_account() == &participant && entry.sequence() == 2 && entry.active_commitment() == Some(rejoined.commitment.commitment))
                && reactivated.roster_commitments == vec![rejoined.commitment.clone()]
                && reactivated.nullifier_log.len() == 6,
            "rejoin state differs"
        );
        let ended = build_kaigi_release_authorization_v1(
            network_id,
            &reactivated,
            &ALICE_ID,
            0,
            KaigiAuthorizationActionV1::HostEnd,
        );
        ensure!(
            ended.commitment == created.commitment,
            "termination changed host opening"
        );
        applied(&clients, &host, "end", vec![ended.end(call.id()).into()]).await?;
        let terminal = identical_records(&clients, call.id(), None).await?.unwrap();
        ensure!(
            terminal.status == KaigiStatus::Ended
                && terminal.nullifier_log.len() == 7
                && terminal.segments_recorded == 1
                && terminal.total_billed_gas == 345
                && terminal.total_duration_ms == 1200,
            "termination lost private lifecycle"
        );
        ensure!(
            terminal.private_participation.entries().iter().any(|entry| entry.original_account() == &participant)
                && terminal.participants.is_empty(),
            "terminal identity or privacy projection differs"
        );
        restart_persisted(&network, &clients, call.id(), &terminal, "terminal-restart").await?;
        identical_records(&clients, &authenticated_terminal.id, Some(&authenticated_terminal)).await?;
        for (signer, sequence) in [(&host, 0), (&member, 2), (&other_member, 1)] {
            ensure_standing(
                &standing(signer, &authenticated_terminal.id).await?, false, false, sequence, None,
                &authenticated_terminal,
            )?;
        }
        ensure_standing(&standing(&host, call.id()).await?, false, false, 0, None, &terminal)?;
        ensure_standing(&standing(&member, call.id()).await?, false, false, 2, None, &terminal)?;
        ensure_standing(&standing(&other_member, call.id()).await?, false, false, 2, None, &terminal)?;
        rejected_unchanged(
            &clients,
            &host,
            &host,
            call.id(),
            "replayed-end",
            ended.end(call.id()).into(),
            InstructionExecutionError::InvariantViolation("Kaigi already ended".into()),
            Some(&terminal),
        )
        .await?;
        rejected_unchanged(
            &clients,
            &host,
            &host,
            call.id(),
            "recreated-call",
            created.create(call.clone()).into(),
            InstructionExecutionError::InvariantViolation("Kaigi already exists".into()),
            Some(&terminal),
        )
        .await?;
        wait_for_transaction_on_peers(
            &clients,
            &create_tx,
            "original Create survives both restarts",
            CONVERGENCE_TIMEOUT,
        )
        .await?;
        common_commit(&clients).await?;
        // Hash the canonical Json metadata frame used by the ledger record owner.
        eprintln!(
            "KAIGI_PRIVACY_FOUR_VALIDATOR_V1:{TEST_NAME}:passed canonical_record_hash={}",
            iroha_crypto::Hash::new(norito::encode_canonical(&Json::try_new(&terminal)?)?)
        );
        Ok(())
    }
    .await;
    network.shutdown_and_release().await;
    result
}

#[test]
fn kaigi_standing_requires_exact_admission_and_usage() -> Result<()> {
    let id = KaigiId::new(
        DomainId::try_new("kaigi", "universal")?,
        "standing".parse()?,
    );
    let mut template = NewKaigi::with_defaults(id, ALICE_ID.clone());
    template.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    template.room_policy = KaigiRoomPolicy::Authenticated;
    let mut record = KaigiRecord::from_new(&template, 10);
    let pending = norito::json!({
        "call_id": (record.id.to_string()),
        "privacy_mode": "private",
        "is_host": false,
        "status": "active",
        "expires_at_ms": (record.expires_at_ms()),
        "active": false,
        "admission_granted": true,
        "sequence": 1,
        "segments_recorded": 0,
        "roster_root_hex": (hex::encode(<[u8; 32]>::from(record.roster_root())))
    });
    ensure_standing(&pending, false, true, 1, None, &record)?;
    assert!(ensure_standing(&pending, true, false, 1, None, &record).is_err());
    assert!(ensure_standing(&pending, false, false, 1, None, &record).is_err());
    record.segments_recorded = 1;
    assert!(ensure_standing(&pending, false, true, 1, None, &record).is_err());
    Ok(())
}

#[test]
fn kaigi_rejection_control_requires_exact_native_reason() {
    let rejected = TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            "nullifier already used".into(),
        )),
    ));
    let expected = smart_contract_error("nullifier already used");
    require_native_rejection(Err(eyre!(rejected.clone())), expected.clone()).unwrap();
    assert!(
        require_native_rejection(
            Err(eyre!(rejected.clone())),
            InstructionExecutionError::InvariantViolation("nullifier already used".into()),
        )
        .is_err()
    );
    assert!(
        require_native_rejection(Err(eyre!(rejected)), smart_contract_error("other reason"))
            .is_err()
    );
    assert!(
        require_native_rejection(
            Err(eyre!("transport: nullifier already used")),
            expected.clone()
        )
        .is_err()
    );
    assert!(
        require_native_rejection(
            Err(eyre!(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted("nullifier already used".into())
            ))),
            expected
        )
        .is_err()
    );
}

#[test]
fn kaigi_proof_corruption_preserves_framing_and_public_instances() -> Result<()> {
    use iroha_data_model::zk::{BackendTag, NativePipaRProofV1, OpenVerifyEnvelope};
    let carrier = NativePipaRProofV1 {
        public_inputs: vec![[7; 32], [9; 32]],
        proof: vec![1, 2, 3, 4],
    };
    let original = OpenVerifyEnvelope {
        backend: BackendTag::NativePipaRPasta,
        circuit_id: "fixture".into(),
        vk_hash: iroha_crypto::Hash::new(b"fixture").into(),
        public_inputs: vec![10, 11],
        proof_bytes: norito::encode_canonical(&carrier)?,
        aux: Vec::new(),
    };
    let bytes = norito::encode_canonical(&original)?;
    let changed: OpenVerifyEnvelope = norito::decode_canonical(&corrupt_native_proof(&bytes)?)?;
    let mut expected_carrier = carrier.clone();
    expected_carrier.proof[2] ^= 1;
    let mut expected = original.clone();
    expected.proof_bytes = norito::encode_canonical(&expected_carrier)?;
    assert_eq!(changed, expected);
    assert_eq!(bytes.len(), norito::encode_canonical(&changed)?.len());
    let canonical_carrier = norito::encode_canonical(&carrier)?;
    let empty_proof = NativePipaRProofV1 {
        proof: Vec::new(),
        ..carrier
    };
    for bad_carrier in [
        b"ZK1\0PROF".to_vec(),
        canonical_carrier[..canonical_carrier.len() - 1].to_vec(),
        [canonical_carrier.as_slice(), &[0]].concat(),
        norito::encode_canonical(&empty_proof)?,
    ] {
        let mut bad = original.clone();
        bad.proof_bytes = bad_carrier;
        assert!(corrupt_native_proof(&norito::encode_canonical(&bad)?).is_err());
    }
    let mut wrong_engine = original;
    wrong_engine.backend = BackendTag::Stark;
    assert!(corrupt_native_proof(&norito::encode_canonical(&wrong_engine)?).is_err());
    Ok(())
}
