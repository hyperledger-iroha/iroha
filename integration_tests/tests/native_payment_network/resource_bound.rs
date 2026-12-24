//! Actual fixed-cap paid carriers through HTTP, signed RS16, finality and cold Kura replay.
//! Reconciliation text is part of the exact monetary intent, never a fabricated proof.

use super::*;
use iroha::client::{AccountClient, AccountTransactionDraft};
use iroha_core::tx::{AcceptTransactionFail, AcceptedTransaction};
use iroha_crypto::HashOf;
use iroha_data_model::{
    ValidationFail,
    block::consensus::SumeragiRootScope,
    isi::{
        InstructionBox, SettlementInstructionBox,
        error::{InstructionExecutionError, MathError},
    },
    parameter::{Parameters, system::TransactionInclusionRoute},
    sumeragi_finality::{SumeragiFinalityProof, VerifiedSumeragiBlock},
    transaction::{SignedTransaction, TransactionEntrypoint, error::TransactionRejectionReason},
};
use iroha_primitives::json::Json;
use std::{collections::BTreeMap, time::Instant};

#[path = "resource_bound_transport.rs"]
mod transport;

const SIGNED_FRAME_CAP: usize = 10_485_760;
const BLOCK_PAYLOAD_CAP: usize = 16_777_216;
const SOURCE_SLACK: usize = 8_192;
const CASE_TIMEOUT: Duration = Duration::from_secs(120);

#[track_caller]
fn bounded<F: std::future::Future>(
    runtime: &tokio::runtime::Runtime,
    deadline: Instant,
    future: F,
) -> Result<F::Output> {
    // Tokio polls a ready future before its timer. Never start an expired
    // phase, and identify the call site without logging any payment material.
    let site = std::panic::Location::caller();
    let expired = || eyre!("maximum payment deadline elapsed at {site}");
    if Instant::now() >= deadline {
        return Err(expired());
    }
    let result = runtime
        .block_on(async {
            tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), future).await
        })
        .map_err(|_| expired())?;
    if Instant::now() >= deadline {
        return Err(expired());
    }
    Ok(result)
}

/// Name a validator's typed status refusal by its public reason code, and nothing else.
fn status_refusal(error: &eyre::Report) -> Option<&'static str> {
    match error.downcast_ref::<iroha::Error>() {
        Some(iroha::Error::StatusUnavailable { reason, .. }) => {
            Some(reason.map_or("unclassified", iroha::StatusFailureReason::code))
        }
        _ => None,
    }
}

/// Read one applied height through the shared diagnostic poll. Only its typed local
/// refusals are read again, and never past the original case deadline. Every refusal
/// is logged, so a passing run still shows how often validators were busy.
#[track_caller]
fn applied_height<F, Fut>(
    runtime: &tokio::runtime::Runtime,
    deadline: Instant,
    mut read: F,
) -> Result<u64>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<iroha_torii_shared::status::Status>>,
{
    let until = tokio::time::Instant::from_std(deadline);
    let line = std::panic::Location::caller().line();
    let logged = || {
        let status = read();
        async move {
            status.await.inspect_err(|error| {
                if let Some(code) = status_refusal(error) {
                    eprintln!("native_payment_status_refused code={code} line={line}");
                }
            })
        }
    };
    Ok(bounded(runtime, deadline, status_poll::read_until(until, logged))??.blocks)
}

#[test]
fn status_refusal_names_only_typed_reason_codes() {
    let refused = |reason| {
        eyre::Report::from(iroha::Error::StatusUnavailable {
            reason,
            retry_after: None,
        })
    };
    assert_eq!(
        status_refusal(&refused(Some(iroha::StatusFailureReason::StateBusy))),
        Some("status_state_busy")
    );
    assert_eq!(status_refusal(&refused(None)), Some("unclassified"));
    assert_eq!(status_refusal(&eyre!("status_state_busy")), None);
}

#[test]
fn applied_height_reads_again_only_after_a_typed_busy_refusal() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()?;
    let deadline = Instant::now() + CASE_TIMEOUT;
    let mut reads = 0;
    let height = applied_height(&runtime, deadline, || {
        reads += 1;
        let busy = reads == 1;
        async move {
            if busy {
                return Err(iroha::Error::StatusUnavailable {
                    reason: Some(iroha::StatusFailureReason::StateBusy),
                    retry_after: None,
                }
                .into());
            }
            Ok(iroha_torii_shared::status::Status {
                blocks: 3,
                ..Default::default()
            })
        }
    })?;
    assert_eq!((height, reads), (3, 2));
    let error = applied_height(&runtime, deadline, || {
        reads += 1;
        async { Err(eyre!("terminal status refusal")) }
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "terminal status refusal");
    assert_eq!(reads, 3);
    Ok(())
}

#[test]
fn native_payment_deadline_refuses_expired_dispatch_and_identifies_the_phase() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let mut dispatched = false;
    let error = bounded(&runtime, Instant::now(), async { dispatched = true }).unwrap_err();
    assert!(!dispatched);
    assert!(error.to_string().contains(file!()));
    let pending = std::future::pending::<()>();
    let error = bounded(
        &runtime,
        Instant::now() + Duration::from_millis(10),
        pending,
    )
    .unwrap_err();
    assert!(error.to_string().contains(file!()));
    assert_eq!(
        bounded(&runtime, Instant::now() + CASE_TIMEOUT, async { 3 })?,
        3
    );
    Ok(())
}

fn fees() -> FeePaymentIntent {
    FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::one(),
        )],
        None,
    )
}

fn request(
    network: iroha_data_model::NetworkId,
    payer: &AccountId,
    recipient: &AccountId,
    reference: &str,
    quantity: u32,
    text_bytes: usize,
) -> Result<NativePaymentRequest> {
    let mut metadata = Metadata::default();
    // Each JSON value retains its existing 1 MiB bound. These ordered entries are
    // all signed settlement terms, contribute to intent_hash, and return in the
    // verified receipt; their aggregate exercises the complete transaction limit.
    let chunk_capacity = iroha_primitives::json::MAX_JSON_BYTES - 2; // JSON string quotes.
    let full_chunks = text_bytes / chunk_capacity;
    if full_chunks != 0 {
        // Share immutable authoring text only. Each ordered field still contributes
        // all its bytes to the signature, transport, decoder and receipt.
        let value = Json::try_new("r".repeat(chunk_capacity))?;
        for index in 0..full_chunks {
            metadata.insert(
                format!("reconciliation_text_{index:02}").parse()?,
                value.clone(),
            );
        }
    }
    let tail = text_bytes % chunk_capacity;
    if tail != 0 {
        metadata.insert(
            format!("reconciliation_text_{full_chunks:02}").parse()?,
            Json::try_new("r".repeat(tail))?,
        );
    }
    NativePaymentRequest::new(
        SettleAtomic::new(
            network,
            SettlementId::new(payer.clone(), reference.parse()?),
            AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                source: AssetId::of(principal(), payer.clone()),
                recipient: recipient.clone(),
                quantity: quantity.into(),
            }])
            .map_err(|error| eyre!(error))?,
            AtomicSettlementEscrows::empty(),
            NonZeroU64::new(101).unwrap(),
            metadata,
        ),
        fees(),
    )
    .map_err(Into::into)
}

fn signed(account: &AccountClient, request: &NativePaymentRequest) -> Result<SignedTransaction> {
    let payload = account.prepare_transaction(AccountTransactionDraft::new(
        vec![InstructionBox::from(SettlementInstructionBox::Atomic(
            request.intent().clone(),
        ))],
        request.fee_payment().clone(),
        Metadata::default(),
    ))?;
    Ok(account.sign_transaction(payload)?)
}

fn shape(transaction: &SignedTransaction) -> Result<(usize, usize)> {
    transaction.verify_signature()?;
    ensure!(
        transaction.nonce().is_none(),
        "sizing and workflow signing must retain the fixture's fixed absent-nonce geometry"
    );
    // Count the canonical serializer independently of the actual V1 HTTP wire.
    // The exact/first-over test below also materializes both full Norito frames.
    let frame = transaction.canonical_frame_len()?;
    let wire = transaction.encode_wire_v1()?;
    let align = norito::core::archived_payload_align::<SignedTransaction>();
    let padding = (align - norito::core::Header::SIZE % align) % align;
    ensure!(norito::core::Header::SIZE == 40);
    ensure!(wire.first() == Some(&1));
    ensure!(
        frame == wire.len() - 1 + 40 + padding,
        "committed signed-frame and V1 HTTP extents must not be conflated"
    );
    Ok((frame, wire.len()))
}

fn sized_request(
    account: &AccountClient,
    network: iroha_data_model::NetworkId,
    payer: &AccountId,
    recipient: &AccountId,
    reference: &str,
    quantity: u32,
    target: usize,
) -> Result<(NativePaymentRequest, SignedTransaction)> {
    // Both probes stay in the same canonical length-prefix band. Measure the real
    // serializer without admitting under a larger policy or mutating a proof.
    let initial = target
        .checked_sub(SOURCE_SLACK)
        .ok_or_else(|| eyre!("small target"))?;
    let probe = request(network, payer, recipient, reference, quantity, initial)?;
    let measured = shape(&signed(account, &probe)?)?.0;
    let growth = target
        .checked_sub(measured)
        .ok_or_else(|| eyre!("fixture overhead exceeds slack"))?;
    let result = request(
        network,
        payer,
        recipient,
        reference,
        quantity,
        initial + growth,
    )?;
    let transaction = signed(account, &result)?;
    ensure!(
        shape(&transaction)?.0 == target,
        "canonical reconciliation text is not byte-linear"
    );
    Ok((result, transaction))
}

fn require_fixed_parameters(parameters: &Parameters) -> Result<()> {
    ensure!(parameters.transaction().max_tx_bytes().get() == SIGNED_FRAME_CAP as u64);
    ensure!(u32::try_from(BLOCK_PAYLOAD_CAP) == Ok(parameters.sumeragi().max_block_bytes.get()));
    ensure!(
        iroha_data_model::parameter::system::BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES == 65_536
    );
    ensure!(
        parameters.max_includable_transaction_bytes(TransactionInclusionRoute::Global)
            == SIGNED_FRAME_CAP as u64
    );
    ensure!(SIGNED_FRAME_CAP + 65_536 <= BLOCK_PAYLOAD_CAP);
    Ok(())
}

#[test]
fn native_payment_metadata_preserves_full_chunks_and_exact_tail() -> Result<()> {
    let payer = AccountId::new(key(0x76).public_key().clone());
    let recipient = AccountId::new(key(0x77).public_key().clone());
    let network = builder(&payer, &recipient).build();
    let chunk = iroha_primitives::json::MAX_JSON_BYTES - 2;
    for size in [0, 1, 2 * chunk, 2 * chunk + 1] {
        let request = request(
            network.network_id(),
            &payer,
            &recipient,
            "metadata-chunks",
            250_000,
            size,
        )?;
        let metadata = &request.intent().metadata;
        assert_eq!(metadata.iter().count(), size.div_ceil(chunk));
        for (index, (name, value)) in metadata.iter().enumerate() {
            assert_eq!(name.to_string(), format!("reconciliation_text_{index:02}"));
            let expected = (size - index * chunk).min(chunk);
            assert_eq!(value.get(), &format!("\"{}\"", "r".repeat(expected)));
        }
    }
    Ok(())
}

#[test]
fn native_payment_exact_fixed_frame_and_first_excess_byte_use_real_signed_terms() -> Result<()> {
    let payer = AccountId::new(key(0x76).public_key().clone());
    let recipient = AccountId::new(key(0x77).public_key().clone());
    let network = builder(&payer, &recipient).build();
    let gateway = network.validators()[0].client_for(&payer, key(0x76).private_key().clone());
    let parameters = Parameters::default();
    require_fixed_parameters(&parameters)?;
    for (extra, allowed) in [(0, true), (1, false)] {
        let (request, transaction) = sized_request(
            gateway.account_client(),
            network.network_id(),
            &payer,
            &recipient,
            "maximum-payment",
            250_000,
            SIGNED_FRAME_CAP + extra,
        )?;
        let (frame, wire) = shape(&transaction)?;
        ensure!(frame == norito::encode_canonical(&transaction)?.len());
        ensure!(frame == SIGNED_FRAME_CAP + extra && wire < frame);
        ensure!(
            parameters
                .check_signed_transaction_bytes(frame as u64, TransactionInclusionRoute::Global)
                .is_ok()
                == allowed
        );
        let accepted = AcceptedTransaction::accept(
            transaction,
            &network.network_id(),
            Duration::from_secs(1),
            parameters.transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
                iroha_crypto::Algorithm::BlsNormal,
            ])
            .expect("explicit canonical genesis producer policy"),
        );
        if allowed {
            // `ensure!` may evaluate its condition twice; consume the result first.
            let accepted = accepted?;
            ensure!(accepted.encoded_len() == SIGNED_FRAME_CAP);
        } else {
            ensure!(matches!(
                accepted,
                Err(AcceptTransactionFail::TransactionLimit(_))
            ));
        }
        ensure!(request.intent().movements.as_slice().len() == 1);
        ensure!(request.intent().metadata.iter().count() > 1);
        ensure!(
            request
                .intent()
                .metadata
                .iter()
                .all(|(_, value)| { value.get().len() <= iroha_primitives::json::MAX_JSON_BYTES })
        );
    }
    Ok(())
}

async fn refuse_one_over_http(
    peer: &iroha_test_network::NetworkPeer,
    signed_wire: &[u8],
    deadline: Instant,
) -> Result<()> {
    const MAX_ERROR_BYTES: usize = 65_536;
    // Send the actual SDK-signed V1 wire directly to preserve the structured HTTP
    // refusal. The public SDK submit report erases that envelope into display text.
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut response = tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        client
            .post(format!("{}/v1/pipeline/transactions", peer.torii_url()))
            .header("Content-Type", "application/x-norito")
            .header("Accept", "application/x-norito")
            .body(signed_wire.to_vec())
            .send(),
    )
    .await??;
    ensure!(
        response.status() == reqwest::StatusCode::BAD_REQUEST,
        "first excess byte must be permanent admission refusal, got {}",
        response.status()
    );
    for (name, expected) in [
        ("content-type", "application/x-norito"),
        ("x-iroha-reject-code", "transaction_rejected"),
    ] {
        let mut values = response.headers().get_all(name).iter();
        ensure!(values.next().is_some_and(|value| value == expected));
        ensure!(
            values.next().is_none(),
            "ambiguous permanent refusal header"
        );
    }
    ensure!(
        !response.headers().contains_key("retry-after"),
        "permanent signed-size refusal must not invite a capacity retry"
    );
    let mut body = Vec::new();
    while let Some(chunk) =
        tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), response.chunk())
            .await??
    {
        ensure!(chunk.len() <= MAX_ERROR_BYTES - body.len());
        body.extend_from_slice(&chunk);
    }
    let envelope: iroha_torii_shared::ErrorEnvelope = norito::decode_canonical(&body)?;
    let expected = iroha_torii_shared::ErrorEnvelope::new(
        "transaction_rejected",
        format!(
            "failed to accept transaction: Transaction size {} bytes exceeds limit {} bytes",
            SIGNED_FRAME_CAP + 1,
            SIGNED_FRAME_CAP
        ),
    )
    .with_details(iroha_torii_shared::ErrorDetails {
        reject_code: Some("transaction_rejected".to_owned()),
        ..Default::default()
    });
    ensure!(norito::encode_canonical(&envelope)? == norito::encode_canonical(&expected)?);
    ensure!(body == norito::encode_canonical(&expected)?);
    ensure!(Instant::now() < deadline);
    Ok(())
}

fn exact_payment(
    verified: &VerifiedSumeragiBlock,
    expected: HashOf<SignedTransaction>,
) -> Result<usize> {
    let mut inputs = verified.block().network_entrypoints();
    let input = inputs.next().ok_or_else(|| eyre!("missing input"))?;
    let TransactionEntrypoint::External(signed) = input else {
        return Err(eyre!("unexpected non-payment input"));
    };
    ensure!(
        inputs.next().is_none(),
        "unrelated traffic entered the payment block"
    );
    ensure!(signed.hash() == expected && shape(signed)?.0 == SIGNED_FRAME_CAP);
    let (_, output) = verified
        .block()
        .network_output_at(0)
        .ok_or_else(|| eyre!("authenticated payment execution output absent"))?;
    match verified.height() {
        2 => ensure!(matches!(
            &output.result.0,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::InstructionFailed(InstructionExecutionError::Math(
                    MathError::NotEnoughQuantity
                ))
            ))
        )),
        3 => ensure!(output.result.as_ref().is_ok()),
        _ => return Err(eyre!("unexpected maximum payment height")),
    }
    let fee = output
        .result
        .nexus_fee_receipt()
        .ok_or_else(|| eyre!("authenticated payment execution lacks actual fee receipt"))?;
    fee.validate_for_network_input(input, verified.height())
        .map_err(|error| eyre!(error))?;
    // The original signed genesis commits root_fees_v1 with one base unit and zero
    // byte/instruction/gas rates. Independently check that schedule against the
    // original signed source and authenticated output; never infer it from balances.
    ensure!(
        fee.fee_amount == Quantity::one()
            && fee.fee_asset_id == fee_asset()
            && fee.debit_source == FeeDebitSource::Account(signed.authority().clone())
            && fee.dataspace_id == iroha_model_base::topology::DataSpaceId::UNIVERSAL
            && fee.lane_id == iroha_model_base::topology::LaneId::new(0)
            && fee.settlement == NexusFeeSettlementV1::Burn
            && fee.schedule.base_fee == Quantity::one()
            && fee.schedule.per_byte_fee.is_zero()
            && fee.schedule.per_instruction_fee.is_zero()
            && fee.schedule.per_gas_unit_fee.is_zero()
            && fee.schedule.instruction_count == 1
    );
    let payload = verified.block().resultless_proposal_wire_len()?;
    ensure!((SIGNED_FRAME_CAP - 40..=BLOCK_PAYLOAD_CAP).contains(&payload));
    Ok(payload)
}

// Only independent, read-only validator checks may overlap. Each verifier still
// walks its own prefix in order. No shared SDK journal is opened in these workers.
fn read_pairs<P: Sync, T: Send>(
    peers: &[P],
    deadline: Instant,
    read: impl Fn(usize, &P) -> Result<T> + Sync,
) -> Result<Vec<T>> {
    use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
    let chain = chain_discriminant();
    let mut results = Vec::with_capacity(peers.len());
    for pair in peers.chunks(2) {
        let start = results.len();
        std::thread::scope(|scope| -> Result<()> {
            let mut workers = Vec::with_capacity(pair.len());
            for (offset, peer) in pair.iter().enumerate() {
                let read = &read;
                workers.push(std::thread::Builder::new().spawn_scoped(scope, move || {
                    let _guard = ChainDiscriminantGuard::enter(chain);
                    ensure!(Instant::now() < deadline, "validator read deadline elapsed");
                    read(start + offset, peer)
                })?);
            }
            // Reap both workers before propagating the first error in validator order.
            let joined: Vec<_> = workers.into_iter().map(|worker| worker.join()).collect();
            for result in joined {
                results.push(result.map_err(|_| eyre!("validator read panicked"))??);
            }
            ensure!(Instant::now() < deadline, "validator read deadline elapsed");
            Ok(())
        })?;
    }
    Ok(results)
}

#[test]
fn native_payment_validator_reads_preserve_context_order_and_deadline() -> Result<()> {
    use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    let _guard = ChainDiscriminantGuard::enter(73);
    let deadline = Instant::now() + CASE_TIMEOUT;
    let (ready, receive) = mpsc::channel();
    let receive = Mutex::new(receive);
    let count = AtomicUsize::new(0);
    let rows = read_pairs(&[9, 8, 7, 6], deadline, |i, peer| {
        assert_eq!(chain_discriminant(), 73);
        assert_eq!(count.fetch_add(1, Ordering::SeqCst) / 2, i / 2);
        if i % 2 == 0 {
            assert_eq!(
                receive
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))?,
                i + 1
            );
        } else {
            ready.send(i)?;
        }
        Ok((i, *peer))
    })?;
    assert_eq!(rows, [(0, 9), (1, 8), (2, 7), (3, 6)]);
    let expired = read_pairs(&[1], Instant::now(), |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    assert!(expired.is_err());
    assert_eq!(count.load(Ordering::SeqCst), 4);
    let refused = read_pairs::<_, ()>(&[1, 2, 3], deadline, |i, _| {
        assert!(i < 2);
        Err(eyre!("refused {i}"))
    });
    assert_eq!(refused.unwrap_err().to_string(), "refused 0");
    Ok(())
}

fn check_balances(
    network: &Network,
    payer: &AccountId,
    recipient: &AccountId,
    attempts: u32,
    transferred: u32,
    deadline: Instant,
) -> Result<()> {
    ensure!(matches!((attempts, transferred), (0 | 1, 0) | (2, 250_000)));
    read_pairs(network.validators(), deadline, |_, peer| {
        let payer_client = peer
            .client_for(payer, key(0x76).private_key().clone())
            .with_request_deadline(deadline)?;
        let recipient_client = peer
            .client_for(recipient, key(0x77).private_key().clone())
            .with_request_deadline(deadline)?;
        ensure!(
            account_snapshot(&payer_client, payer)?
                == BTreeMap::from([
                    (
                        AssetId::of(principal(), payer.clone()),
                        Quantity::from(1_000_000_u32 - transferred)
                    ),
                    (
                        AssetId::of(fee_asset(), payer.clone()),
                        Quantity::from(100_u32 - attempts)
                    ),
                ])
        );
        let expected_recipient = if transferred == 0 {
            BTreeMap::new()
        } else {
            BTreeMap::from([(
                AssetId::of(principal(), recipient.clone()),
                Quantity::from(transferred),
            )])
        };
        ensure!(account_snapshot(&recipient_client, recipient)? == expected_recipient);
        let system = peer.client().with_request_deadline(deadline)?;
        ensure!(
            system
                .client()
                .query_single(FindAssetDefinitionById::new(fee_asset()))?
                .total_quantity()
                == &Quantity::from(200_u32 - attempts)
        );
        ensure!(
            account_snapshot(&system, &ALICE_ID)?.get(&AssetId::of(fee_asset(), ALICE_ID.clone()))
                == Some(&Quantity::from(100_u32))
        );
        Ok(())
    })?;
    Ok(())
}

// Keep the large submission and recovery futures out of the Strict replay
// call stack. Retain only the evidence needed to check the same two carriers.
struct MaximumPayments {
    wire: Vec<u8>,
    selected: SignedGenesisPinsV1,
    original_pids: Vec<u32>,
    histories: Vec<SumeragiFinalityVerifier>,
    options: NativePaymentRunOptions,
    rejected: NativePaymentRequest,
    identity: iroha::workflow::TransactionIdentityV1,
    request: NativePaymentRequest,
    success_hash: HashOf<SignedTransaction>,
    success_context: iroha_crypto::Hash,
    receipt_hash: HashOf<iroha_data_model::isi::SettlementReceipt>,
    customer: Name,
    destination: AssetId,
}

#[inline(never)]
fn submit_maximum_payments(
    network: &Network,
    rt: &tokio::runtime::Runtime,
    payer: &AccountId,
    recipient: &AccountId,
    deadline: Instant,
) -> Result<MaximumPayments> {
    let start = deadline
        .checked_sub(CASE_TIMEOUT)
        .expect("the deadline is one case timeout after the start");
    ensure!(network.validators().len() == 4);
    let (wire, selected) = pins(network)?;
    let initial = verifier(&wire, &selected)?;
    ensure!(initial.authenticated_height().is_none());
    let gateway = network.validators()[0]
        .client_for(payer, key(0x76).private_key().clone())
        .with_request_deadline(deadline)?;
    require_fixed_parameters(&gateway.client().get_parameters()?)?;
    let height = applied_height(rt, deadline, || async {
        gateway.client().status().get().await.map_err(Into::into)
    })?;
    ensure!(height == 1);
    let original_pids = transport::processes(network, rt, deadline)?;
    ensure!(
        original_pids
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == 4
    );
    let (_, over) = sized_request(
        gateway.account_client(),
        network.network_id(),
        payer,
        recipient,
        "maximum-overrun",
        250_000,
        SIGNED_FRAME_CAP + 1,
    )?;
    // sized_request already verified the exact signed frame and signature.
    // Exercise all four ingress paths with the very same V1 bytes.
    let over_wire = over.encode_wire_v1()?;
    drop(over);
    for peer in network.validators() {
        bounded(
            rt,
            deadline,
            refuse_one_over_http(peer, &over_wire, deadline),
        )??;
    }
    drop(over_wire);
    for peer in network.validators() {
        ensure!(applied_height(rt, deadline, || peer.status())? == 1);
    }
    check_balances(network, payer, recipient, 0, 0, deadline)?;
    eprintln!(
        "native_payment_elapsed_ms ingress={}",
        start.elapsed().as_millis()
    );
    let stores = network.env_dir().join("maximum-payment-workflows");
    let options = NativePaymentRunOptions {
        workflow: WorkflowRunOptions {
            observation_timeout: CASE_TIMEOUT,
            poll_interval: Duration::from_millis(200),
            retry_rejected_step: false,
            ..WorkflowRunOptions::default()
        },
        ..NativePaymentRunOptions::default()
    };
    let (rejected, _) = sized_request(
        gateway.account_client(),
        network.network_id(),
        payer,
        recipient,
        "maximum-rejected",
        1_000_001,
        SIGNED_FRAME_CAP,
    )?;
    let rejected_operation = gateway.account_client().native_payment(
        rejected.clone(),
        Arc::new(FileWorkflowStorage::open_or_create(
            stores.join("rejected"),
        )?),
        payment_finality(stores.join("rejected-finality"))?,
        initial.clone(),
    )?;
    let failed = bounded(
        rt,
        deadline,
        rejected_payment::paid_rejection(&rejected_operation, &options),
    )??;
    let identity = rejected_payment::rejected_identity(&failed)?;
    // The proof reader can be a different validator from the submitter.
    bounded(rt, deadline, network.ensure_blocks(2))??;
    bounded(rt, deadline, wait_for_applied_height(network, 2))??;
    let rejected_hash = bounded(
        rt,
        deadline,
        rejected_payment::authenticate_rejection(network, &wire, &selected, &rejected, identity, 2),
    )??;
    check_balances(network, payer, recipient, 1, 0, deadline)?;
    eprintln!(
        "native_payment_elapsed_ms rejection={}",
        start.elapsed().as_millis()
    );
    let (request, _) = sized_request(
        gateway.account_client(),
        network.network_id(),
        payer,
        recipient,
        "maximum-payment",
        250_000,
        SIGNED_FRAME_CAP,
    )?;
    let operation = gateway.account_client().native_payment(
        request.clone(),
        Arc::new(FileWorkflowStorage::open_or_create(stores.join("success"))?),
        payment_finality(stores.join("success-finality"))?,
        initial.clone(),
    )?;
    let completed = bounded(rt, deadline, operation.submit(&options))??;
    eprintln!(
        "native_payment_elapsed_ms applied={}",
        start.elapsed().as_millis()
    );
    ensure!(completed.receipt.settlement().block_height == 3);
    ensure!(completed.receipt.settlement().metadata == request.intent().metadata);
    ensure!(
        completed
            .receipt
            .nexus_fee_receipt()
            .is_some_and(|fee| fee.fee_amount == Quantity::one()
                && fee.fee_asset_id == fee_asset()
                && fee.debit_source == FeeDebitSource::Account(payer.clone())
                && fee.block_height == 3
                && fee.settlement == NexusFeeSettlementV1::Burn)
    );
    let success_hash = completed.receipt.transaction_hash();
    let success_context = completed.receipt.context_id();
    let receipt_hash = HashOf::try_new(completed.receipt.settlement())?;
    let destination = AssetId::of(principal(), recipient.clone());
    let customer = "maximum-customer".parse()?;
    let inbox = PaymentInbox::new(Arc::new(FileWorkflowStorage::open_or_create(
        stores.join("bank"),
    )?))?;
    ensure!(
        inbox.credit(&completed.receipt, &customer, &destination)? == PaymentCreditStatus::Recorded
    );
    bounded(rt, deadline, network.ensure_blocks(3))??;
    bounded(rt, deadline, wait_for_applied_height(network, 3))??;
    let observations = read_pairs(network.validators(), deadline, |index, peer| {
        let client = peer.client().with_request_deadline(deadline)?;
        let mut trusted = initial.clone();
        let mut decisions = [None; 2];
        // A fresh verifier admits only the height after its prefix: this peer's
        // genesis decision is authenticated before either payment.
        for (height, hash) in [(1, None), (2, Some(rejected_hash)), (3, Some(success_hash))] {
            let (_, verified) = client
                .client()
                .read_sumeragi_finality_proof_response(
                    NonZeroU64::new(height).unwrap(),
                    SumeragiRootScope::Global,
                )?
                .verify_next(&mut trusted)?;
            let Some(hash) = hash else {
                continue;
            };
            let payload_len = exact_payment(&verified, hash)?;
            let decision = (verified.context_id(), verified.header());
            decisions[usize::try_from(height - 2)?] = Some(decision);
            if height == 3 {
                ensure!(verified.context_id() == success_context);
            }
            transport::verify_rows(
                network,
                peer,
                original_pids[index],
                &verified,
                payload_len,
                deadline,
            )?;
        }
        Ok((trusted, decisions))
    })?;
    let decisions = observations[0].1;
    let mut histories = Vec::with_capacity(observations.len());
    for (trusted, observed) in observations {
        ensure!(
            observed == decisions,
            "validators disagree on certified decision"
        );
        histories.push(trusted);
    }
    ensure!(initial.authenticated_height().is_none());
    check_balances(network, payer, recipient, 2, 250_000, deadline)?;
    eprintln!(
        "native_payment_elapsed_ms live={}",
        start.elapsed().as_millis()
    );
    drop(inbox);
    drop(completed);
    drop(operation);
    drop(rejected_operation);
    drop(gateway);
    bounded(rt, deadline, network.shutdown())?;
    transport::verify_cold_stores(
        network,
        &wire,
        &selected,
        [rejected_hash, success_hash],
        decisions.map(|value| value.expect("each independently verified maximum block")),
        deadline,
    )?;
    eprintln!(
        "native_payment_elapsed_ms cold={}",
        start.elapsed().as_millis()
    );
    Ok(MaximumPayments {
        wire,
        selected,
        original_pids,
        histories,
        options,
        rejected,
        identity,
        request,
        success_hash,
        success_context,
        receipt_hash,
        customer,
        destination,
    })
}

// Walk each journal once per validator, without competing for the same
// validator's finality capacity or opening the same journal twice at once.
fn recovery_pairs<T>(clients: &[T]) -> Result<impl Iterator<Item = (&T, &T)>> {
    ensure!(clients.len() >= 2, "recovery needs distinct validators");
    Ok(clients.iter().zip(clients.iter().cycle().skip(1)))
}

#[test]
fn native_payment_recovery_visits_each_validator_once_per_journal() -> Result<()> {
    assert!(recovery_pairs(&[0]).is_err());
    let clients = [0, 1, 2, 3];
    let pairs: Vec<_> = recovery_pairs(&clients)?.map(|(&a, &b)| (a, b)).collect();
    assert_eq!(pairs, [(0, 1), (1, 2), (2, 3), (3, 0)]);
    Ok(())
}

#[inline(never)]
fn recover_maximum_payments(
    network: &Network,
    rt: &tokio::runtime::Runtime,
    payer: &AccountId,
    recipient: &AccountId,
    case: &MaximumPayments,
    deadline: Instant,
) -> Result<()> {
    let stores = network.env_dir().join("maximum-payment-workflows");
    bounded(
        rt,
        deadline,
        network.restart_with_first_validator_layer(&Default::default()),
    )??;
    bounded(rt, deadline, network.ensure_blocks(3))??;
    bounded(rt, deadline, wait_for_applied_height(network, 3))??;
    let start = deadline
        .checked_sub(CASE_TIMEOUT)
        .expect("the deadline is one case timeout after the start");
    eprintln!(
        "native_payment_elapsed_ms restarted={}",
        start.elapsed().as_millis()
    );
    let restarted_pids = transport::processes(network, rt, deadline)?;
    ensure!(
        restarted_pids
            .iter()
            .zip(&case.original_pids)
            .all(|(now, old)| now != old)
    );
    let initial = verifier(&case.wire, &case.selected)?;
    ensure!(initial.authenticated_height().is_none());
    ensure!(network.validators().len() == case.histories.len());
    let clients = read_pairs(network.validators(), deadline, |index, peer| {
        let history = &case.histories[index];
        let resumed = peer
            .client_for(payer, key(0x76).private_key().clone())
            .with_request_deadline(deadline)?;
        // SDK recovery may be satisfied from its durable finality store.
        // Challenge each restarted validator independently and authenticate
        // its current decision against the original verified history.
        {
            let signed = resumed
                .client()
                .get_latest_sumeragi_finality_attestation(
                    rand::random(),
                    &peer.id(),
                    SumeragiRootScope::Global,
                )?
                .into_attestation();
            let tip = history.verify_retained_decision(&signed.body.finality_proof)?;
            ensure!(tip.height() == 3 && tip.context_id() == case.success_context);
            exact_payment(&tip, case.success_hash)?;
        }
        Ok(resumed)
    })?;
    eprintln!(
        "native_payment_elapsed_ms challenged={}",
        start.elapsed().as_millis()
    );
    for (resumed, rejected) in recovery_pairs(&clients)? {
        let success = resumed.account_client().native_payment(
            case.request.clone(),
            Arc::new(FileWorkflowStorage::open_or_create(stores.join("success"))?),
            payment_finality(stores.join("success-finality"))?,
            initial.clone(),
        )?;
        let failure = rejected.account_client().native_payment(
            case.rejected.clone(),
            Arc::new(FileWorkflowStorage::open_or_create(
                stores.join("rejected"),
            )?),
            payment_finality(stores.join("rejected-finality"))?,
            initial.clone(),
        )?;
        // Both calls finish before either store is reopened by the next pair.
        let (paid, refused) = bounded(rt, deadline, async {
            tokio::join!(
                success.recover(&case.options),
                failure.recover(&case.options)
            )
        })?;
        let receipt = paid?
            .receipt
            .ok_or_else(|| eyre!("maximum receipt absent after restart"))?;
        ensure!(
            receipt.transaction_hash() == case.success_hash
                && receipt.context_id() == case.success_context
                && HashOf::try_new(receipt.settlement())? == case.receipt_hash
                && receipt.settlement().metadata == case.request.intent().metadata
        );
        let inbox = PaymentInbox::new(Arc::new(FileWorkflowStorage::open_or_create(
            stores.join("bank"),
        )?))?;
        ensure!(
            inbox.credit(&receipt, &case.customer, &case.destination)?
                == PaymentCreditStatus::AlreadyRecorded {
                    notification_pending: true
                }
        );
        let recovery = refused?;
        ensure!(recovery.receipt.is_none());
        let recovered_carrier = recovery
            .carrier
            .as_ref()
            .ok_or_else(|| eyre!("rejected carrier missing"))?;
        let recovered_identity = rejected_payment::rejected_identity(recovered_carrier)?;
        ensure!(recovered_identity == case.identity);
    }
    for resumed in clients {
        let height = applied_height(rt, deadline, || async {
            resumed.client().status().get().await.map_err(Into::into)
        })?;
        ensure!(height == 3);
    }
    check_balances(network, payer, recipient, 2, 250_000, deadline)?;
    // Reopen the post-restart store independently. The original successful
    // receipt alone cannot establish the current remaining allowance.
    bounded(rt, deadline, network.shutdown())?;
    Ok(())
}

#[test]
#[ignore = "four validators, actual 10 MiB payments, signed RS16 and all-node restart; same-source daemon required"]
fn fixed_maximum_payment_and_rejection_survive_http_rs16_kura_and_receipt_recovery() -> Result<()> {
    let payer = AccountId::new(key(0x76).public_key().clone());
    let recipient = AccountId::new(key(0x77).public_key().clone());
    let recipe = builder(&payer, &recipient).with_config_layer(|layer| {
        layer.write(["logger", "format"], "json");
    });
    let (network, rt) = sandbox::start_network_blocking_or_skip(
        recipe,
        stringify!(fixed_maximum_payment_and_rejection_survive_http_rs16_kura_and_receipt_recovery),
    )?
    .ok_or_else(|| eyre!("required fixed-cap network must not skip"))?;
    let start = Instant::now();
    let deadline = start + CASE_TIMEOUT;
    let result = (|| -> Result<()> {
        let case = submit_maximum_payments(&network, &rt, &payer, &recipient, deadline)?;
        let replay = || {
            ensure!(Instant::now() < deadline);
            let state = replay_stopped(&network, 3)?;
            transport::verify_replayed_world(
                &state,
                case.request.intent(),
                case.success_hash,
                case.success_context,
                case.receipt_hash,
                deadline,
            )
        };
        let checked = replay()?;
        eprintln!(
            "native_payment_elapsed_ms first_replay={}",
            start.elapsed().as_millis()
        );
        checked.report(allowance::Phase::BeforeRestart, &network);
        recover_maximum_payments(&network, &rt, &payer, &recipient, &case, deadline)?;
        eprintln!(
            "native_payment_elapsed_ms recovered={}",
            start.elapsed().as_millis()
        );
        let restored = replay()?;
        eprintln!(
            "native_payment_elapsed_ms second_replay={}",
            start.elapsed().as_millis()
        );
        ensure!(
            restored == checked,
            "maximum payment state changed on restart"
        );
        ensure!(
            Instant::now() < deadline,
            "fixed-cap case exceeded its original deadline"
        );
        restored.report(allowance::Phase::AfterRestart, &network);
        Ok(())
    })();
    rt.block_on(network.shutdown_and_release());
    result
}
