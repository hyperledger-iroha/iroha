use std::{
    num::NonZeroU64,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, SignatureOf};
use iroha_data_model::{
    ChainId, DataSpaceId, LaneId,
    block::{
        BlockHeader, BlockSignature, CertifiedMergeLedgerReference, SignedBlock,
        consensus::{CertPhase, LaneBlockQcV1, LaneBlockVoteBodyV1},
    },
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    merge::{
        LaneDrainCertificateBodyV1, LaneDrainIntentV1, MergeLedgerEntry, MergeQuorumCertificate,
    },
};
use tempfile::TempDir;

use super::*;
use crate::sumeragi::{
    FairV2Ingress, FairV2IngressClass, FairV2IngressPushDisposition, FairV2IngressPushError,
    FairV2IngressSource, FairV2IngressWireKey, InboundBlockMessage,
    fair_v2_ingress_admit_with_roster_for_test, fair_v2_ingress_is_certified_body_request,
    fair_v2_ingress_required_capacity,
    v2::AdapterEffect,
    v2_block_sync::tests::durable_history_fixture,
    v2_body_store::DurableBodyReceipt,
    v2_chunks::encode_payload,
    v2_core::MAX_EFFECTS_PER_STEP,
    v2_effects::EffectQueueConfig,
    v2_lane_work::tests::durable_lane_history_fixture,
    v2_runtime::{
        BodyAvailableReservation, DecisionProposalRetirement, EnqueueError,
        RetiredBodyPipelineCompletions, RuntimeEffectOwnership, RuntimeLifecycleOwner, RuntimeStep,
    },
    v2_transport::{authenticate_certified_body_request, authenticate_payload_chunk},
};
#[cfg(feature = "bls")]
use crate::sumeragi::{
    v2::{
        AdapterFingerprints, DeferredAdmissionOrdinalSource, SignRequest, SumeragiV2Adapter,
        VerifiedHeightContext,
    },
    v2_body_store::BlockSignaturePolicy,
    v2_effects::EffectExecutorStep,
    v2_runtime::{RuntimeQueueConfig, SerializedV2Runtime},
};

fn test_io_command_channel(
    capacity: usize,
) -> (V2IoCommandSender, V2IoCommandReceiver, Arc<V2IoAdmission>) {
    let admission = V2IoAdmission::unbounded_for_tests();
    let (sender, receiver) = v2_io_command_channel(
        capacity,
        capacity.max(1),
        capacity.max(1),
        capacity.max(1),
        Arc::clone(&admission),
    );
    (sender, receiver, admission)
}

fn one_slot_test_io_command_channel(
    context: &wire::HeightContext,
) -> (V2IoCommandSender, V2IoCommandReceiver, Arc<V2IoAdmission>) {
    let admission = Arc::new(V2IoAdmission::new(1, 1).expect("bounded I/O admission"));
    let (sender, receiver) = v2_io_command_channel(
        admission.capacity(),
        context.roster.len(),
        1,
        1,
        Arc::clone(&admission),
    );
    (sender, receiver, admission)
}

fn assert_durable_body_receipt_matches(
    receipt: &DurableBodyReceipt,
    context: &wire::HeightContext,
    manifest: &wire::PayloadManifest,
) {
    assert_eq!(receipt.context_id(), context.id());
    assert_eq!(receipt.round(), manifest.round);
    assert_eq!(receipt.subject(), manifest.subject);
    assert_eq!(receipt.manifest_hash(), HashOf::new(manifest));
}

fn persistent_test_io_command_channel(
    capacity: usize,
    root: &Path,
    context: &wire::HeightContext,
    body_store: &V2BodyStore,
) -> Result<(V2IoCommandSender, V2IoCommandReceiver, Arc<V2IoAdmission>), String> {
    let admission = V2IoAdmission::unbounded_for_tests();
    let (sender, receiver) = persistent_v2_io_command_channel(
        capacity,
        context.roster.len(),
        capacity.max(1),
        capacity.max(1),
        Arc::clone(&admission),
        root,
        context,
        Some(0),
        None,
        body_store,
        RuntimeLifecycleOrdinalSource::after_high_watermark(0),
        CertifiedServeRestartDischarge::PreserveFixtureState,
    )?;
    Ok((sender, receiver, admission))
}

#[allow(clippy::too_many_arguments)]
fn production_persistent_test_io_command_channel(
    capacity: usize,
    root: &Path,
    context: &wire::HeightContext,
    body_store: &V2BodyStore,
    key_pair: &KeyPair,
    validator_set_pops: &[Vec<u8>],
    local_validator: Option<wire::ValidatorIndex>,
    durable_decided_subject: Option<wire::BlockSubject>,
    lifecycle_ordinals: RuntimeLifecycleOrdinalSource,
) -> Result<(V2IoCommandSender, V2IoCommandReceiver, Arc<V2IoAdmission>), String> {
    let admission = V2IoAdmission::unbounded_for_tests();
    let (sender, receiver) = persistent_v2_io_command_channel(
        capacity,
        context.roster.len(),
        capacity.max(1),
        capacity.max(1),
        Arc::clone(&admission),
        root,
        context,
        local_validator,
        durable_decided_subject,
        body_store,
        lifecycle_ordinals,
        CertifiedServeRestartDischarge::Production {
            key_pair,
            validator_set_pops,
        },
    )?;
    Ok((sender, receiver, admission))
}

fn persist_unsealed_serve_fixture(
    root: &Path,
    context: &wire::HeightContext,
    request: &AuthenticatedCertifiedBodyRequest,
    owner: CertifiedServeOwnerKey,
    lifecycle_ordinal: u128,
    scheduler_ordinal: Option<u128>,
) -> CertifiedServeLifecycleId {
    let family_capacity = certified_serve_family_capacity(context.roster.len(), 8, 8)
        .expect("fixture Serve family capacity");
    let (store, mut persisted) = CertifiedServeStateStore::open(root, context, family_capacity)
        .expect("open fixture durable Serve state");
    let lifecycle_id = CertifiedServeLifecycleId {
        admission_ordinal: lifecycle_ordinal,
        request_hash: request.request_hash(),
    };
    persisted.next_lifecycle_admission_ordinal = persisted
        .next_lifecycle_admission_ordinal
        .max(lifecycle_ordinal);
    if let Some(scheduler_ordinal) = scheduler_ordinal {
        persisted.next_ingress_reservation_ordinal = persisted
            .next_ingress_reservation_ordinal
            .max(scheduler_ordinal);
        persisted
            .ingress_waiters
            .push(PersistedCertifiedServeIngressWaiter {
                ingress_ordinal: scheduler_ordinal,
                lifecycle_id,
                owner: owner.clone(),
                request: request.request().clone(),
            });
        persisted
            .ingress_waiters
            .sort_by_key(|waiter| waiter.ingress_ordinal);
    }
    persisted
        .unsealed_lifecycles
        .push(PersistedCertifiedServeLifecycle {
            lifecycle_id,
            owner,
            request: request.request().clone(),
        });
    persisted
        .unsealed_lifecycles
        .sort_by_key(|lifecycle| lifecycle.lifecycle_id);
    store
        .persist(&persisted)
        .expect("persist fixture unsealed Serve lifecycle");
    lifecycle_id
}

fn persist_terminal_serve_fixture(
    root: &Path,
    context: &wire::HeightContext,
    request: &AuthenticatedCertifiedBodyRequest,
    owner: CertifiedServeOwnerKey,
    lifecycle_ordinal: u128,
    response: &wire::CertifiedBodyResponse,
) -> CertifiedServeLifecycleId {
    assert_eq!(response.request_hash, request.request_hash());
    let lifecycle_id = persist_unsealed_serve_fixture(
        root,
        context,
        request,
        owner.clone(),
        lifecycle_ordinal,
        None,
    );
    let family_capacity = certified_serve_family_capacity(context.roster.len(), 8, 8)
        .expect("fixture Serve family capacity");
    let (store, mut persisted) = CertifiedServeStateStore::open(root, context, family_capacity)
        .expect("reopen fixture durable Serve state");
    persisted
        .unsealed_lifecycles
        .retain(|lifecycle| lifecycle.lifecycle_id != lifecycle_id);
    persisted
        .terminal_tombstones
        .push(PersistedCertifiedServeTombstone {
            lifecycle_id,
            owner,
            request: request.request().clone(),
            response_manifest: response.manifest.clone(),
            response_responder: response.responder,
            response_signature: response.signature.clone(),
        });
    persisted
        .terminal_tombstones
        .sort_by_key(|tombstone| tombstone.lifecycle_id);
    store
        .persist(&persisted)
        .expect("persist fixture terminal Serve lifecycle");
    lifecycle_id
}

fn persist_negative_serve_fixture(
    root: &Path,
    context: &wire::HeightContext,
    request: &AuthenticatedCertifiedBodyRequest,
    owner: CertifiedServeOwnerKey,
    lifecycle_ordinal: u128,
    outcome: CertifiedServeNegativeOutcome,
) -> CertifiedServeLifecycleId {
    let lifecycle_id = persist_unsealed_serve_fixture(
        root,
        context,
        request,
        owner.clone(),
        lifecycle_ordinal,
        None,
    );
    let family_capacity = certified_serve_family_capacity(context.roster.len(), 8, 8)
        .expect("fixture Serve family capacity");
    let (store, mut persisted) = CertifiedServeStateStore::open(root, context, family_capacity)
        .expect("reopen fixture durable Serve state");
    persisted
        .unsealed_lifecycles
        .retain(|lifecycle| lifecycle.lifecycle_id != lifecycle_id);
    persisted
        .negative_tombstones
        .push(PersistedCertifiedServeNegativeTombstone {
            lifecycle_id,
            owner,
            request: request.request().clone(),
            outcome,
        });
    persisted
        .negative_tombstones
        .sort_by_key(|tombstone| tombstone.lifecycle_id);
    store
        .persist(&persisted)
        .expect("persist fixture negative Serve lifecycle");
    lifecycle_id
}

fn authenticated_serve_request(
    context: &wire::HeightContext,
    requester_key: &KeyPair,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
    phase: wire::GlobalPhase,
) -> AuthenticatedCertifiedBodyRequest {
    let mut request = wire::CertifiedBodyRequest {
        round,
        subject,
        certificate: wire::QuorumCertificate {
            round,
            proposal_round: round,
            phase,
            subject,
            execution_commitment: wire::ExecutionCommitment::without_topups_or_merge_carrier(
                Hash::new(b"Serve fixture parent state"),
                Hash::new(b"Serve fixture post state"),
                Hash::new(b"Serve fixture ordinary writes"),
                1,
                Hash::new(b"Serve fixture executed block"),
            ),
            signers: (0..context.roster.len())
                .map(|index| u32::try_from(index).expect("fixture roster index fits u32"))
                .collect(),
            aggregate_signature: vec![0xA5; 48],
        },
        requester: PeerId::new(requester_key.public_key().clone()),
        signature: Vec::new(),
    };
    request.signature = Signature::new(requester_key.private_key(), &request.signature_preimage())
        .payload()
        .to_vec();
    let requester = request.requester.clone();
    authenticate_certified_body_request(context, request, &requester, |_, _| {
        Ok::<(), &'static str>(())
    })
    .expect("authenticate certified Serve fixture")
}

fn production_authenticated_serve_request(
    context: &wire::HeightContext,
    keys: &[KeyPair],
    requester_key: &KeyPair,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
    phase: wire::GlobalPhase,
    signer_indices: &[usize],
) -> (AuthenticatedCertifiedBodyRequest, Vec<Vec<u8>>) {
    let mut request = authenticated_serve_request(context, requester_key, round, subject, phase)
        .request()
        .clone();
    let signers = signer_indices
        .iter()
        .map(|index| u32::try_from(*index).expect("fixture signer index fits u32"))
        .collect::<Vec<_>>();
    let vote_preimage = wire::Vote {
        round: request.certificate.round,
        proposal_round: request.certificate.proposal_round,
        phase: request.certificate.phase,
        subject: request.certificate.subject,
        execution_commitment: request.certificate.execution_commitment,
        signer: *signers
            .first()
            .expect("production Serve fixture has a signer"),
        signature: Vec::new(),
    }
    .signature_preimage();
    let signature_shares = signer_indices
        .iter()
        .map(|index| {
            Signature::new(keys[*index].private_key(), &vote_preimage)
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    let signature_share_refs = signature_shares
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    request.certificate.signers = signers;
    request.certificate.aggregate_signature =
        iroha_crypto::bls_normal_aggregate_signatures(&signature_share_refs)
            .expect("aggregate production Serve fixture certificate");
    request.signature = Signature::new(requester_key.private_key(), &request.signature_preimage())
        .payload()
        .to_vec();
    let requester = request.requester.clone();
    let authenticated =
        authenticate_certified_body_request(context, request, &requester, |_, _| {
            Ok::<(), &'static str>(())
        })
        .expect("authenticate production Serve fixture after certificate replacement");
    let validator_pops = keys
        .iter()
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key())
                .expect("fixture validator proof of possession")
        })
        .collect();
    (authenticated, validator_pops)
}

fn certified_serve_response(
    request: &AuthenticatedCertifiedBodyRequest,
    manifest: wire::PayloadManifest,
    body: Vec<u8>,
    responder_key: &KeyPair,
) -> wire::CertifiedBodyResponse {
    let mut response = wire::CertifiedBodyResponse {
        request_hash: request.request_hash(),
        manifest,
        body,
        responder: 0,
        signature: Vec::new(),
    };
    response.signature =
        Signature::new(responder_key.private_key(), &response.signature_preimage())
            .payload()
            .to_vec();
    response
}

fn commit_and_terminalize_serve(
    command_tx: &V2IoCommandSender,
    command_rx: &V2IoCommandReceiver,
    admission: &CertifiedServeAdmission,
    authenticated_via: PeerId,
    route: NetworkReplyRoute,
    response: wire::CertifiedBodyResponse,
) -> CertifiedServeLifecycleId {
    let requester = admission.request.requester.clone();
    let message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(admission.request.clone()),
    ));
    let (routes, ownership) =
        fair_ingress_route_owner(message, requester, authenticated_via, route);
    assert!(matches!(
        command_tx
            .commit_serve(admission, routes, ownership)
            .expect("commit prepared Serve lifecycle"),
        CertifiedServeCommit::Queued
    ));
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Serve { lifecycle_id, .. })
            if lifecycle_id == admission.lifecycle_id
    ));
    command_rx
        .complete_serve_response(admission.lifecycle_id, &response)
        .expect("seal terminal Serve response before exposing completion");
    command_tx
        .acknowledge_serve_completion(
            admission.lifecycle_id,
            V2IoServeTerminal::Response(response),
        )
        .expect("terminal response remains bound to the exact Serve lifecycle");
    admission.lifecycle_id
}

#[derive(Debug, PartialEq, Eq)]
struct FairIngressAccountingSnapshot {
    last_admission_ordinal: u64,
    ready: Vec<FairV2IngressSource>,
    pending_wire_owners: Vec<(FairV2IngressWireKey, FairV2IngressSource)>,
    lanes: Vec<FairIngressLaneAccountingSnapshot>,
    len: usize,
    bytes: usize,
    nonempty_since: Option<Instant>,
    last_service_attempt_at: Option<Instant>,
    open: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct FairIngressLaneAccountingSnapshot {
    source: FairV2IngressSource,
    entries: Vec<FairIngressEntryAccountingSnapshot>,
    progress_len: usize,
    timeout_vote_len: usize,
    transport_completion_len: usize,
    bytes: usize,
    timeout_vote_bytes: usize,
    transport_completion_bytes: usize,
}

#[derive(Debug, PartialEq, Eq)]
struct FairIngressEntryAccountingSnapshot {
    admission_ordinal: u64,
    owns_certified_serve_ticket: bool,
    class: FairV2IngressClass,
    wire_key: Option<FairV2IngressWireKey>,
    encoded_len: usize,
}

fn fair_ingress_accounting_snapshot(ingress: &FairV2Ingress) -> FairIngressAccountingSnapshot {
    let state = ingress.state.lock();
    FairIngressAccountingSnapshot {
        last_admission_ordinal: state.last_admission_ordinal,
        ready: state.ready.iter().cloned().collect(),
        pending_wire_owners: state
            .pending_wire_owners
            .iter()
            .map(|(wire, owner)| (wire.clone(), owner.clone()))
            .collect(),
        lanes: state
            .lanes
            .iter()
            .map(|(source, lane)| FairIngressLaneAccountingSnapshot {
                source: source.clone(),
                entries: lane
                    .entries
                    .iter()
                    .map(|entry| FairIngressEntryAccountingSnapshot {
                        admission_ordinal: entry.admission_ordinal,
                        owns_certified_serve_ticket: entry.certified_serve_reservation.is_some(),
                        class: entry.class,
                        wire_key: entry.wire_key.clone(),
                        encoded_len: entry.encoded_len,
                    })
                    .collect(),
                progress_len: lane.progress_len,
                timeout_vote_len: lane.timeout_vote_len,
                transport_completion_len: lane.transport_completion_len,
                bytes: lane.bytes,
                timeout_vote_bytes: lane.timeout_vote_bytes,
                transport_completion_bytes: lane.transport_completion_bytes,
            })
            .collect(),
        len: state.len,
        bytes: state.bytes,
        nonempty_since: state.nonempty_since,
        last_service_attempt_at: state.last_service_attempt_at,
        open: state.open,
    }
}

fn gated_fair_ingress(
    context: &wire::HeightContext,
    command_tx: &V2IoCommandSender,
) -> (FairV2Ingress, CertifiedServeIngressGate) {
    let ingress = FairV2Ingress::new(
        128,
        5 * 64 * 1024 * 1024,
        64 * 1024 * 1024,
        8 * 1024 * 1024,
        8 * 1024 * 1024,
    );
    ingress
        .configure_roster(context.roster.iter().map(|entry| entry.validator.clone()))
        .expect("test roster fits fair ingress");
    ingress.require_certified_serve_gate();
    let gate = CertifiedServeIngressGate {
        queue: Arc::clone(&command_tx.queue),
    };
    ingress
        .bind_certified_serve_gate(gate.clone())
        .expect("bind exact Serve gate");
    ingress.open().expect("open gated fair ingress");
    (ingress, gate)
}

fn certified_serve_inbound(
    request: &wire::CertifiedBodyRequest,
    authenticated_via: PeerId,
) -> InboundBlockMessage {
    let mut routes = NetworkReplyRouteTestFixture::new(authenticated_via.clone());
    let route = routes.mint_via(request.requester.clone(), authenticated_via.clone());
    InboundBlockMessage::try_from_transport_with_reply_route(
        BlockMessage::V2(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::CertifiedBodyRequest(request.clone()),
        )),
        request.requester.clone(),
        authenticated_via,
        route,
    )
    .expect("fixture exact Serve route matches requester and authenticated hop")
}

fn certified_serve_inbound_with_route(
    request: &wire::CertifiedBodyRequest,
    authenticated_via: PeerId,
    route: NetworkReplyRoute,
) -> InboundBlockMessage {
    InboundBlockMessage::try_from_transport_with_reply_route(
        BlockMessage::V2(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::CertifiedBodyRequest(request.clone()),
        )),
        request.requester.clone(),
        authenticated_via,
        route,
    )
    .expect("fixture reply route matches exact Serve ingress")
}

fn single_reply_route(route: NetworkReplyRoute) -> NetworkReplyRoutes {
    NetworkReplyRoutes::try_from_route(route).expect("fixture keeps one exact reply route")
}

fn exact_fanout(messages: Vec<NetworkMessage>, targets: Vec<PeerId>) -> PendingExactFanout {
    PendingExactFanout::new(messages, targets).expect("fixture exact fanout is valid")
}

fn routed(m: Vec<NetworkMessage>, t: Vec<PeerId>, r: Vec<ExactTargetRoute>) -> PendingExactFanout {
    PendingExactFanout::new_with_routes(m, t, r).expect("fixture routed exact fanout is valid")
}

fn reply_fanout(m: Vec<NetworkMessage>, t: PeerId, r: NetworkReplyRoutes) -> PendingExactFanout {
    PendingExactFanout::new_with_reply_routes(m, t, r).expect("fixture reply fanout is valid")
}

fn exact_output(f: usize, m: usize, t: usize, frozen: &[PeerId]) -> PendingExactOutput {
    PendingExactOutput::new(f, m, t, frozen).expect("fixture exact-output corridor is valid")
}

fn enqueue_exact(p: &mut PendingExactOutput, f: PendingExactFanout) -> ExactFanoutOwnership {
    p.enqueue(f).expect("enqueue exact fanout")
}

fn drain_and_commit_gated_serve(
    ingress: &FairV2Ingress,
    command_tx: &V2IoCommandSender,
    owner: CertifiedServeOwnerKey,
    request: &AuthenticatedCertifiedBodyRequest,
) -> (CertifiedServeAdmission, CertifiedServeCommit) {
    let mut prepared = None;
    let mut inbound = ingress
        .try_recv_if(|_| {
            prepared = Some(
                command_tx
                    .prepare_reserved_serve(owner.clone(), request.clone())
                    .expect("prepare gated Serve fixture"),
            );
            true
        })
        .expect("drain gated Serve fixture");
    let admission = prepared.expect("predicate retained gated Serve admission");
    let ingress_ownership = inbound
        .take_ingress_ownership()
        .expect("gated Serve fixture retains fair ownership");
    let (_, _, reply_routes) = inbound.into_message_sender_and_reply_routes();
    let committed = command_tx
        .commit_serve(
            &admission,
            reply_routes.expect("gated Serve fixture retains reply routes"),
            ingress_ownership,
        )
        .expect("commit gated Serve fixture");
    (admission, committed)
}

fn assert_enqueued(result: Result<FairV2IngressPushDisposition, FairV2IngressPushError>) {
    assert!(matches!(result, Ok(FairV2IngressPushDisposition::Enqueued)));
}

fn commit_roster_serve(
    ingress: &FairV2Ingress,
    tx: &V2IoCommandSender,
    request: &AuthenticatedCertifiedBodyRequest,
) -> CertifiedServeAdmission {
    let (admission, committed) = drain_and_commit_gated_serve(
        ingress,
        tx,
        CertifiedServeOwnerKey::Roster(request.request().requester.clone()),
        request,
    );
    assert!(matches!(committed, CertifiedServeCommit::Queued));
    admission
}

fn assert_received_serve(rx: &V2IoCommandReceiver, id: CertifiedServeLifecycleId) {
    let Ok(V2IoCommand::Serve { lifecycle_id, .. }) = rx.try_recv() else {
        panic!("receive exact Serve command")
    };
    assert_eq!(lifecycle_id, id);
}

fn retire_ingress(i: &FairV2Ingress, g: &CertifiedServeIngressGate) {
    i.close();
    assert!(i.unbind_certified_serve_gate(g).is_ok());
}

fn serve_storage(context: &wire::HeightContext) -> (TempDir, TempDir, V2BodyStore) {
    let body_root = TempDir::new().expect("create durable Serve test body root");
    let serve_root = TempDir::new().expect("create durable Serve test state root");
    let body_store = V2BodyStore::open(body_root.path(), context.clone()).expect("open body store");
    (body_root, serve_root, body_store)
}

fn serve_fixture() -> (
    ProductionV2Services,
    Vec<KeyPair>,
    wire::HeightContext,
    Vec<u8>,
    EncodedV2Payload,
    wire::Proposal,
    AuthenticatedCertifiedBodyRequest,
) {
    let (service, keys) = fixture_with_block_payload();
    let context = service.context.clone();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&context, &keys);
    let request = authenticated_serve_request(
        &context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    (
        service,
        keys,
        context,
        canonical_wire,
        payload,
        proposal,
        request,
    )
}

fn production_serve_fixture() -> (
    ProductionV2Services,
    Vec<KeyPair>,
    wire::HeightContext,
    Vec<u8>,
    EncodedV2Payload,
    wire::Proposal,
    AuthenticatedCertifiedBodyRequest,
    Vec<Vec<u8>>,
) {
    let (service, keys) = fixture_with_block_payload();
    let context = service.context.clone();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&context, &keys);
    let (request, validator_pops) = production_authenticated_serve_request(
        &context,
        &keys,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
        &[0, 1, 2, 3],
    );
    (
        service,
        keys,
        context,
        canonical_wire,
        payload,
        proposal,
        request,
        validator_pops,
    )
}

struct SaturatedCompletionRuntime {
    queued: usize,
    capacity: usize,
    next_lifecycle_ordinal: u128,
    effect_owners: BTreeMap<Hash, RuntimeEffectOwnership>,
    external_lifecycle_owners: Vec<RuntimeLifecycleOwner>,
    external_lifecycle_owner_capacity: Option<usize>,
}

impl SaturatedCompletionRuntime {
    fn new(queued: usize, capacity: usize) -> Self {
        Self {
            queued,
            capacity,
            next_lifecycle_ordinal: 1,
            effect_owners: BTreeMap::new(),
            external_lifecycle_owners: Vec::new(),
            external_lifecycle_owner_capacity: None,
        }
    }

    fn reject_completion() -> Result<(), EnqueueError> {
        Err(EnqueueError::Full)
    }

    fn effect_ownership(
        &mut self,
        effect: &AdapterEffect,
    ) -> Result<RuntimeEffectOwnership, String> {
        let mut identity = Vec::new();
        let tag = match effect {
            AdapterEffect::FetchBody {
                tag,
                round,
                subject,
                ..
            }
            | AdapterEffect::StoreBody {
                tag,
                round,
                subject,
            }
            | AdapterEffect::ValidateBody {
                tag,
                round,
                subject,
            } => {
                identity.extend_from_slice(b"body-pipeline");
                identity.extend_from_slice(&round.encode());
                identity.extend_from_slice(&subject.encode());
                *tag
            }
            AdapterEffect::Sign { tag, request } => {
                identity.extend_from_slice(b"sign");
                identity.extend_from_slice(&request.signature_preimage());
                *tag
            }
            AdapterEffect::Apply {
                tag,
                subject,
                certificate,
            } => {
                identity.extend_from_slice(b"apply");
                identity.extend_from_slice(&subject.encode());
                identity.extend_from_slice(&certificate.as_ref().encode());
                *tag
            }
            AdapterEffect::Broadcast(message) => {
                identity.extend_from_slice(b"broadcast");
                identity.extend_from_slice(&message.encode());
                EventTag::new(1, 0, Generation::new(0))
            }
            AdapterEffect::EnterView { tag, .. } => {
                identity.extend_from_slice(b"enter-view");
                identity.extend_from_slice(&tag.height().to_le_bytes());
                identity.extend_from_slice(&tag.view().to_le_bytes());
                *tag
            }
            AdapterEffect::ReportEquivocation { .. }
            | AdapterEffect::ReportInvalidCertifiedBody { .. } => {
                identity.extend_from_slice(format!("{effect:?}").as_bytes());
                EventTag::new(1, 0, Generation::new(0))
            }
        };
        self.ownership_for_identity(tag, Hash::new(identity))
    }

    fn ownership_for_identity(
        &mut self,
        tag: EventTag,
        identity: Hash,
    ) -> Result<RuntimeEffectOwnership, String> {
        if let Some(existing) = self.effect_owners.get(&identity) {
            return Ok(existing.clone());
        }
        let next_lifecycle_ordinal = self
            .next_lifecycle_ordinal
            .checked_add(1)
            .ok_or_else(|| "saturated runtime lifecycle-owner ordinal overflowed".to_owned())?;
        let ownership = RuntimeEffectOwnership::fresh_for_test(tag, self.next_lifecycle_ordinal);
        self.next_lifecycle_ordinal = next_lifecycle_ordinal;
        self.effect_owners.insert(identity, ownership.clone());
        Ok(ownership)
    }
}

impl EffectRuntime for SaturatedCompletionRuntime {
    fn step_effects(&mut self, _now: Instant) -> Result<RuntimeStep<AdapterEffect>, String> {
        Ok(RuntimeStep::Idle)
    }

    fn step_recovery_effects(
        &mut self,
        now: Instant,
    ) -> Result<RuntimeStep<AdapterEffect>, String> {
        self.step_effects(now)
    }

    fn take_effect_ownership(
        &mut self,
        effects: &[AdapterEffect],
    ) -> Result<Vec<RuntimeEffectOwnership>, String> {
        effects
            .iter()
            .map(|effect| self.effect_ownership(effect))
            .collect()
    }

    fn take_leader_wire_runtime_terminals(
        &mut self,
    ) -> Result<Vec<LeaderWireRuntimeTerminal>, String> {
        Ok(Vec::new())
    }

    fn set_external_lifecycle_owners(
        &mut self,
        owners: Vec<RuntimeLifecycleOwner>,
    ) -> Result<(), String> {
        let capacity = self.external_lifecycle_owner_capacity.ok_or_else(|| {
            "saturated test runtime external-owner capacity is not configured".to_owned()
        })?;
        if owners.len() > capacity || owners.iter().any(|owner| owner.lifecycle_ordinal() == 0) {
            return Err(
                "saturated test runtime external lifecycle ownership is invalid".to_owned(),
            );
        }
        let mut exact_by_ordinal = BTreeMap::new();
        for owner in &owners {
            if exact_by_ordinal
                .insert(owner.lifecycle_ordinal(), owner)
                .is_some()
            {
                return Err(
                    "saturated test runtime external lifecycle ownership is not unique".to_owned(),
                );
            }
        }
        self.external_lifecycle_owners = owners;
        Ok(())
    }

    fn configure_external_lifecycle_owner_capacity(
        &mut self,
        max_pending_work: usize,
    ) -> Result<(), String> {
        let capacity = max_pending_work
            .checked_add(MAX_EFFECTS_PER_STEP)
            .ok_or_else(|| {
                "saturated test runtime external-owner capacity overflowed".to_owned()
            })?;
        if max_pending_work == 0 || self.external_lifecycle_owners.len() > capacity {
            return Err("saturated test runtime external-owner capacity is invalid".to_owned());
        }
        self.external_lifecycle_owner_capacity = Some(capacity);
        Ok(())
    }

    fn mint_local_proposal_effect_ownership(
        &mut self,
        tag: EventTag,
        manifest: &wire::PayloadManifest,
    ) -> Result<RuntimeEffectOwnership, String> {
        let mut identity = Vec::from(b"body-pipeline".as_slice());
        identity.extend_from_slice(&manifest.round.encode());
        identity.extend_from_slice(&manifest.subject.encode());
        self.ownership_for_identity(tag, Hash::new(identity))
    }

    fn reconcile_active_view_producer(
        &mut self,
        _tag: EventTag,
        _retain: bool,
    ) -> Result<(), String> {
        Ok(())
    }

    fn complete_active_view_producer_after_proposal_fanout(
        &mut self,
        _proposal_round: wire::ConsensusRound,
        _ownership: &RuntimeEffectOwnership,
    ) -> Result<(), String> {
        Ok(())
    }

    fn take_scheduler_ownership(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn authoritative_tag(&self) -> Option<EventTag> {
        None
    }

    fn decided_body(
        &self,
    ) -> Result<
        Option<(
            wire::ConsensusRound,
            wire::ConsensusRound,
            wire::BlockSubject,
            wire::ExecutionCommitment,
        )>,
        String,
    > {
        Ok(None)
    }

    fn reserve_body_available(
        &mut self,
        _tag: EventTag,
        _manifest: wire::PayloadManifest,
    ) -> Result<BodyAvailableReservation, EnqueueError> {
        Err(EnqueueError::Full)
    }

    fn commit_body_available(
        &mut self,
        _reservation: BodyAvailableReservation,
    ) -> Result<(), EnqueueError> {
        Ok(())
    }

    fn abort_body_available(&mut self, _reservation: BodyAvailableReservation) {}

    fn rebind_body_available(
        &mut self,
        _previous: EventTag,
        _rebound: EventTag,
        _manifest: &wire::PayloadManifest,
    ) -> Result<bool, String> {
        Ok(false)
    }

    fn retire_body_available(
        &mut self,
        _tag: EventTag,
        _manifest: &wire::PayloadManifest,
    ) -> Result<bool, String> {
        Ok(false)
    }

    fn retire_body_pipeline_completions(
        &mut self,
        _tag: EventTag,
        _round: wire::ConsensusRound,
        _subject: wire::BlockSubject,
    ) -> Result<RetiredBodyPipelineCompletions, String> {
        Ok(RetiredBodyPipelineCompletions::default())
    }

    fn retire_unsafe_proposals_for_lock(
        &mut self,
        _locked_round: wire::ConsensusRound,
        _locked_subject: wire::BlockSubject,
    ) -> Result<usize, String> {
        Ok(0)
    }

    fn retire_proposal_work_after_decision(
        &mut self,
        _decision_round: wire::ConsensusRound,
        _decision_subject: wire::BlockSubject,
        _decision_commitment: wire::ExecutionCommitment,
    ) -> Result<DecisionProposalRetirement, String> {
        Ok(DecisionProposalRetirement::default())
    }

    fn enqueue_body_stored(
        &mut self,
        _tag: EventTag,
        _round: wire::ConsensusRound,
        _subject: wire::BlockSubject,
        _receipt: DurableBodyReceipt,
    ) -> Result<(), EnqueueError> {
        Self::reject_completion()
    }

    fn enqueue_validation_succeeded(
        &mut self,
        _tag: EventTag,
        _round: wire::ConsensusRound,
        _subject: wire::BlockSubject,
        _receipt: ValidatedBodyReceipt,
    ) -> Result<(), EnqueueError> {
        Self::reject_completion()
    }

    fn enqueue_validation_failed(
        &mut self,
        _tag: EventTag,
        _round: wire::ConsensusRound,
        _subject: wire::BlockSubject,
    ) -> Result<(), EnqueueError> {
        Self::reject_completion()
    }

    fn enqueue_validation_failures_atomically(
        &mut self,
        _failures: &[(EventTag, wire::ConsensusRound, wire::BlockSubject)],
    ) -> Result<(), EnqueueError> {
        Self::reject_completion()
    }

    fn enqueue_signature(
        &mut self,
        _tag: EventTag,
        _signature: Vec<u8>,
    ) -> Result<(), EnqueueError> {
        Self::reject_completion()
    }

    fn enqueue_application_completed(
        &mut self,
        _tag: EventTag,
        _subject: wire::BlockSubject,
    ) -> Result<(), EnqueueError> {
        Self::reject_completion()
    }

    fn enqueue_local_proposal(
        &mut self,
        _tag: EventTag,
        _manifest: wire::PayloadManifest,
        _durable_receipt: DurableBodyReceipt,
        _validated_receipt: ValidatedBodyReceipt,
    ) -> Result<(), EnqueueError> {
        Self::reject_completion()
    }

    fn verify_certificate(
        &self,
        _context: &wire::HeightContext,
        _certificate: &wire::QuorumCertificate,
    ) -> Result<(), String> {
        Ok(())
    }

    fn queued_commands(&self) -> usize {
        self.queued
    }

    fn remaining_completion_capacity(&self) -> usize {
        self.capacity.saturating_sub(self.queued)
    }

    fn queue_snapshot(&self, _now: Instant) -> RuntimeQueueSnapshot {
        let empty = RuntimeQueueLaneSnapshot {
            depth: 0,
            capacity: self.capacity,
            oldest_age: None,
            max_service_debt: 0,
        };
        RuntimeQueueSnapshot {
            normal: empty,
            progress: empty,
            completion: RuntimeQueueLaneSnapshot {
                depth: self.queued,
                oldest_age: (self.queued != 0).then_some(Duration::ZERO),
                ..empty
            },
        }
    }

    fn watchdog_threshold(&self) -> Duration {
        Duration::from_secs(1)
    }
}

#[test]
fn saturated_completion_runtime_preserves_bounded_body_pipeline_ownership() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let manifest = proposal.manifest;
    let tag = EventTag::new(
        service.context.height,
        manifest.round.view,
        Generation::new(service.context.height),
    );
    let mut runtime = SaturatedCompletionRuntime::new(0, 1);
    runtime
        .configure_external_lifecycle_owner_capacity(1)
        .expect("configure bounded external owners");
    let proposal_owner = runtime
        .mint_local_proposal_effect_ownership(tag, &manifest)
        .expect("mint local proposal owner");
    let fetch = AdapterEffect::FetchBody {
        tag,
        round: manifest.round,
        subject: manifest.subject,
        manifest: Some(manifest),
        certified_sources: Vec::new(),
        certificate: None,
    };
    let fetch_owner = runtime
        .take_effect_ownership(&[fetch])
        .expect("derive positional fetch owner")
        .pop()
        .expect("one effect has one owner");
    assert_eq!(fetch_owner, proposal_owner);

    runtime
        .set_external_lifecycle_owners(vec![proposal_owner.owner().clone()])
        .expect("one external owner fits");
    assert_eq!(runtime.external_lifecycle_owners.len(), 1);
    assert!(
        runtime
            .set_external_lifecycle_owners(vec![
                proposal_owner.owner().clone();
                MAX_EFFECTS_PER_STEP + 2
            ])
            .is_err()
    );
    assert_eq!(
        runtime.external_lifecycle_owners.len(),
        1,
        "rejected publication must preserve the prior bounded owner set"
    );
}

/// Build closed-network production services for sibling runner tests.
pub(in crate::sumeragi) fn fixture() -> (ProductionV2Services, Vec<KeyPair>) {
    let (exact_output_handoff_owner, _) = durable_exact_output_handoff_owner_pair();
    let mut keys = (1_u8..=4)
        .map(|seed| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                .expect("deterministic validator key")
        })
        .collect::<Vec<_>>();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    let roster = keys
        .iter()
        .map(|key| wire::ValidatorPower {
            validator: PeerId::new(key.public_key().clone()),
            power: 1,
        })
        .collect::<Vec<_>>();
    let context = wire::HeightContext {
        chain_id: ChainId::from("v2-worker-test"),
        protocol_version: wire::PROTOCOL_VERSION,
        height: 1,
        epoch: 0,
        epoch_end_height: u64::MAX,
        next_epoch_snapshot: None,
        mode: wire::ConsensusMode::Permissioned,
        parent_commit_qc: None,
        snapshot_bootstrap: None,
        quorum: wire::DualQuorum::from_roster(&roster).expect("dual quorum"),
        roster,
        nexus_amx_context_hash: Hash::new(b"v2-worker-test-context"),
        execution_policy_hash: iroha_crypto::Hash::new(b"test execution policy"),
        da_layout: wire::DataAvailabilityLayout {
            encoding: wire::PayloadEncoding::Plain,
            chunk_size_bytes: 8,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 32,
            max_chunk_count: 4,
        },
        leader_seed: [0x33; 32],
    };
    context.validate().expect("valid context");
    let active_tag = EventTag::new(context.height, 0, Generation::new(context.height));
    let local_peer = context.roster[0].validator.clone();
    let frozen_semantic_targets = context
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect::<Vec<_>>();
    let kura = Kura::blank_kura_for_testing();
    let kura_replica_advert_refresh = Arc::new(
        KuraReplicaAdvertRefreshOwner::from_kura(kura.as_ref(), Instant::now())
            .expect("valid test Kura replica advert refresh owner"),
    );
    let service = ProductionV2Services {
        context,
        local_peer,
        local_validator: Some(0),
        key_pair: keys[0].clone(),
        network: crate::IrohaNetwork::closed_for_tests(),
        kura,
        chunk_root: PathBuf::new(),
        io: None,
        fetches: BTreeMap::new(),
        fetch_by_manifest: BTreeMap::new(),
        orphan_chunks: BTreeMap::new(),
        orphan_chunk_count: 0,
        orphan_chunk_bytes: 0,
        max_orphan_chunks: 1,
        max_orphan_chunk_bytes: 32,
        max_merge_sidecar_deferrals: 1,
        local_completions: VecDeque::new(),
        held_io_completion: None,
        next_completion_source: CompletionSource::Io,
        locked_candidate_acquisition: None,
        next_locked_candidate_acquisition_id: 0,
        proposal_work_retired: false,
        prepared_candidates: VecDeque::new(),
        validation_rejections: VecDeque::new(),
        merge_sidecar_deferrals: VecDeque::new(),
        outbound_chunks: BTreeMap::new(),
        pending_exact_output: Mutex::new(
            PendingExactOutput::new(16, 5, 4, &frozen_semantic_targets)
                .expect("bounded test output corridor"),
        ),
        kura_replica_advert_refresh,
        exact_output_handoff_owner,
        exact_output_admission_hook: None,
        active_tag,
        last_status: None,
        fatal_reason: None,
        output_guard: ConsensusOutputGuard::isolated(),
        leader_wire_ingress: Arc::new(FairV2Ingress::new(1, 1024 * 1024, 1024 * 1024, 0, 0)),
        clean_teardown: true,
    };
    (service, keys)
}

fn lane_commit_qc(validator: PeerId) -> LaneBlockQcV1 {
    let validator_set = vec![validator];
    let validator_set_hash = HashOf::new(&validator_set);
    let body = LaneBlockVoteBodyV1 {
        phase: CertPhase::Commit,
        lane_id: LaneId::new(1),
        dataspace_id: DataSpaceId::new(1),
        lane_incarnation: Hash::new(b"outbound corridor lane incarnation"),
        proposal_height: 1,
        lane_block_height: 1,
        lane_block_view: 0,
        proposal_hash: Hash::new(b"outbound corridor proposal"),
        descriptor_hash: Hash::new(b"outbound corridor descriptor"),
        subject_hash: Hash::new(b"outbound corridor subject"),
        payload_ownership_hash: Hash::new(b"outbound corridor ownership"),
        rbc_instance_hash: Hash::new(b"outbound corridor RBC"),
        accepted_candidate_indices: Vec::new(),
        accepted_transaction_hashes: Vec::new(),
        validator_set_hash_version: 1,
        validator_set_hash,
        validator_count: 1,
        min_quorum: 1,
        qc_mode_tag: "outbound-corridor-test".to_owned(),
    };
    LaneBlockQcV1 {
        body,
        validator_set_hash_version: 1,
        validator_set_hash,
        validator_set,
        signers_bitmap: vec![1],
        bls_aggregate_signature: vec![1],
        payload_availability_qc: None,
    }
}

/// Build a deterministic lane CommitQC block for sibling Sumeragi tests.
pub(in crate::sumeragi) fn lane_commit_qc_block_message(validator: PeerId) -> BlockMessage {
    BlockMessage::LaneBlockQc(lane_commit_qc(validator))
}

fn lane_commit_qc_message(validator: PeerId) -> NetworkMessage {
    let wire = BlockMessageWire::try_preencoded(Arc::new(lane_commit_qc_block_message(validator)))
        .expect("encode final lane CommitQC");
    NetworkMessage::SumeragiBlock(Arc::new(wire))
}

fn global_commit_qc_message(
    artifact: &wire::finality::V2FinalityArtifact,
) -> wire::ConsensusMessageV2 {
    wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
        artifact.commit_qc.clone(),
    ))
}

fn merge_share(label: &[u8]) -> MergeCommitteeSignature {
    MergeCommitteeSignature {
        version: iroha_data_model::merge::MERGE_COMMITTEE_SIGNATURE_VERSION_V2,
        epoch_id: 7,
        view: 11,
        signer: 0,
        message_digest: Hash::new(label),
        bls_sig: vec![9; 48],
        leader_candidate_body: None,
    }
}

fn merge_share_message(label: &[u8]) -> NetworkMessage {
    NetworkMessage::MergeCommitteeSignature(Arc::new(merge_share(label)))
}

fn lane_drain_vote(keypair: &KeyPair) -> LaneDrainVoteV1 {
    let signer = PeerId::new(keypair.public_key().clone());
    let validator_set = vec![signer.clone()];
    LaneDrainVoteV1::new_signed(
        LaneDrainCertificateBodyV1 {
            version: 1,
            intent: LaneDrainIntentV1 {
                version: 1,
                chain_id_digest: Hash::new(b"v2-worker-drain-chain"),
                lane_id: LaneId::new(3),
                dataspace_id: DataSpaceId::new(5),
                lane_incarnation: Hash::new(b"v2-worker-drain-incarnation"),
                close_global_height: 1,
                initial_frontier: iroha_data_model::merge::LaneDrainFrontierV1::ordinary(
                    LaneId::new(3),
                    DataSpaceId::new(5),
                    Hash::new(b"v2-worker-drain-incarnation"),
                    0,
                    None,
                ),
                validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
                validator_set_hash: HashOf::new(&validator_set),
                validator_set,
                validator_count: 1,
                min_quorum: 1,
            },
            final_frontier: iroha_data_model::merge::LaneDrainFrontierV1::ordinary(
                LaneId::new(3),
                DataSpaceId::new(5),
                Hash::new(b"v2-worker-drain-incarnation"),
                0,
                None,
            ),
        },
        signer,
        keypair.private_key(),
    )
    .expect("valid worker lane-drain vote")
}

fn native_amx_output(context: &wire::HeightContext, signer: PeerId) -> NativeAmxMessage {
    let validator_set = vec![signer.clone()];
    NativeAmxMessage::PrepareVote(crate::native_amx::NativeAmxVoteV2 {
        body: NativeAmxAttestationBodyV2 {
            round: wire::ConsensusRound {
                context_id: context.id(),
                height: context.height,
                view: 0,
            },
            epoch: context.epoch,
            chain_id_hash: Hash::new(
                norito::to_bytes(&context.chain_id).expect("encode worker chain id"),
            ),
            source_id: [0x31; 32],
            tx_entrypoint_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"worker Native AMX entrypoint",
            )),
            plan_digest: Hash::new(b"worker Native AMX plan"),
            phase: NativeAmxPhase::Prepare,
            coordinator_lane_id: LaneId::new(1),
            coordinator_dataspace_id: DataSpaceId::new(1),
            coordinator_lane_incarnation: Hash::new(b"worker coordinator incarnation"),
            participant_lane_id: LaneId::new(2),
            participant_dataspace_id: DataSpaceId::new(2),
            participant_lane_incarnation: Hash::new(b"worker participant incarnation"),
            participant_previous_block_height: 0,
            participant_previous_block_descriptor_hash: None,
            participant_lane_block_height: 1,
            participant_lane_block_view: 0,
            participant_proposal_hash: Hash::new(b"worker participant proposal"),
            participant_settlement_commitment: Hash::new(b"worker participant settlement"),
            participant_validator_set_hash: HashOf::new(&validator_set),
            participant_validator_count: 1,
            participant_min_quorum: 1,
            authority_context_height: context.height,
            planned_coordinator_block_height: 1,
            coordinator_lane_block_view: 0,
            coordinator_proposal_hash: Hash::new(b"worker coordinator proposal"),
        },
        signer,
        bls_signature: vec![0x41; 48],
    })
}

fn certified_sidecar_outputs(
    local: &PeerId,
    peer: &PeerId,
) -> (CertifiedMergeSidecarMessage, CertifiedMergeSidecarMessage) {
    let semantic_sequence = CertifiedMergeSidecarSemanticSequenceV1(
        NonZeroU64::new(1).expect("worker semantic sequence is non-zero"),
    );
    let entry_hash = HashOf::from_untyped_unchecked(Hash::new(b"worker sidecar entry"));
    let reference_digest = Hash::new(b"worker sidecar reference");
    let mut request = CertifiedMergeSidecarRequestV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: crate::merge_sidecar::CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1(
            NonZeroU64::new(1).expect("non-zero worker sidecar request stream epoch"),
        ),
        semantic_sequence,
        closed_through: 0,
        request_id: Hash::prehashed([0; Hash::LENGTH]),
        entry_hash,
        encoded_len: 4,
        epoch_id: 7,
        reference_digest,
        requester: local.clone(),
        responder: peer.clone(),
    };
    request.request_id = request.canonical_request_id();
    let chunk = CertifiedMergeSidecarChunkV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: crate::merge_sidecar::CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1(
            NonZeroU64::new(1).expect("non-zero worker sidecar response stream epoch"),
        ),
        semantic_sequence,
        request_id: Hash::new(b"worker sidecar response request"),
        entry_hash,
        encoded_len: 4,
        epoch_id: 7,
        reference_digest,
        requester: peer.clone(),
        responder: local.clone(),
        chunk_index: 0,
        chunk_count: 1,
        bytes: vec![1, 2, 3, 4],
    };
    (
        CertifiedMergeSidecarMessage::Request(request),
        CertifiedMergeSidecarMessage::Chunk(chunk),
    )
}

fn certified_sidecar_generation_hint(
    local: &PeerId,
    peer: &PeerId,
    ordinal: u64,
) -> CertifiedMergeSidecarMessage {
    let current_generation = crate::merge_sidecar::CertifiedMergeSidecarServiceGenerationV1(
        NonZeroU64::new(
            ordinal
                .checked_add(2)
                .expect("worker hint generation does not overflow"),
        )
        .expect("worker hint generation is non-zero"),
    );
    let mut hint = crate::merge_sidecar::CertifiedMergeSidecarGenerationHintV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        observed_generation:
            crate::merge_sidecar::CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        current_generation,
        observed_message_hash: Hash::new_from_chunks(&[
            b"worker retryable generation hint",
            &ordinal.to_le_bytes(),
        ]),
        hint_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: peer.clone(),
        responder: local.clone(),
    };
    hint.hint_id = hint.canonical_hint_id();
    CertifiedMergeSidecarMessage::GenerationHint(hint)
}

fn certified_sidecar_close(
    local: &PeerId,
    peer: &PeerId,
    ordinal: u64,
) -> CertifiedMergeSidecarMessage {
    let stream_epoch = ordinal
        .checked_add(1)
        .expect("worker close epoch does not overflow");
    let mut close = crate::merge_sidecar::CertifiedMergeSidecarCloseV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: crate::merge_sidecar::CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1(
            NonZeroU64::new(stream_epoch).expect("worker close epoch is non-zero"),
        ),
        closed_through: stream_epoch,
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: local.clone(),
        responder: peer.clone(),
    };
    close.close_id = close.canonical_close_id();
    CertifiedMergeSidecarMessage::Close(close)
}

fn certified_sidecar_close_ack(
    local: &PeerId,
    peer: &PeerId,
    ordinal: u64,
) -> CertifiedMergeSidecarMessage {
    let stream_epoch = ordinal
        .checked_add(1)
        .expect("worker close acknowledgement epoch does not overflow");
    let mut ack = crate::merge_sidecar::CertifiedMergeSidecarCloseAckV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: crate::merge_sidecar::CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        stream_epoch: CertifiedMergeSidecarStreamEpochV1(
            NonZeroU64::new(stream_epoch).expect("worker close acknowledgement epoch is non-zero"),
        ),
        closed_through: stream_epoch,
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: peer.clone(),
        responder: local.clone(),
    };
    ack.close_id = ack.canonical_close_id();
    CertifiedMergeSidecarMessage::CloseAck(ack)
}

fn certified_sidecar_control_fanout(
    scope: ExactOutputCreationScope,
    peer: &PeerId,
    message: CertifiedMergeSidecarMessage,
) -> PendingExactFanout {
    let reply_control = matches!(
        &message,
        CertifiedMergeSidecarMessage::CloseAck(_) | CertifiedMergeSidecarMessage::GenerationHint(_)
    );
    if reply_control {
        let mut routes = NetworkReplyRouteTestFixture::new(peer.clone());
        let reply_route = routes.mint(peer.clone());
        return certified_sidecar_reply_control_fanout(
            scope,
            peer,
            message,
            NetworkReplyRoutes::try_from_route(reply_route)
                .expect("worker responder control keeps one exact return route"),
        );
    }
    let message_hash = HashOf::new(&message);
    let message = NetworkMessage::CertifiedMergeSidecar(Arc::new(message));
    let claim = ExactOutputRolloverClaim::CertifiedSidecarControl {
        scope,
        target: peer.clone(),
        message_hash,
    };
    let fanout = PendingExactFanout::claimed(vec![message], vec![peer.clone()], claim);
    fanout
        .expect("valid worker sidecar-control rollover claim")
        .expect("one exact worker sidecar-control fanout")
}

fn certified_sidecar_reply_control_fanout(
    scope: ExactOutputCreationScope,
    peer: &PeerId,
    message: CertifiedMergeSidecarMessage,
    reply_routes: NetworkReplyRoutes,
) -> PendingExactFanout {
    assert!(matches!(
        &message,
        CertifiedMergeSidecarMessage::CloseAck(_) | CertifiedMergeSidecarMessage::GenerationHint(_)
    ));
    let message_hash = HashOf::new(&message);
    let message = NetworkMessage::CertifiedMergeSidecar(Arc::new(message));
    let claim = ExactOutputRolloverClaim::CertifiedSidecarControl {
        scope,
        target: peer.clone(),
        message_hash,
    };
    PendingExactFanout::claimed_with_reply_routes(vec![message], peer.clone(), reply_routes, claim)
        .expect("valid worker responder-control rollover claim")
        .expect("one exact worker responder-control fanout")
}

fn certified_sidecar_request_fanout(
    scope: ExactOutputCreationScope,
    local: &PeerId,
    peer: &PeerId,
) -> PendingExactFanout {
    let (message, _) = certified_sidecar_outputs(local, peer);
    let CertifiedMergeSidecarMessage::Request(request) = &message else {
        unreachable!("worker sidecar fixture returns one request")
    };
    let transfer = CertifiedSidecarTransferIdentity::from_request(request);
    let request_hash = HashOf::new(request);
    PendingExactFanout::claimed(
        vec![NetworkMessage::CertifiedMergeSidecar(Arc::new(message))],
        vec![peer.clone()],
        ExactOutputRolloverClaim::CertifiedSidecarRequest {
            scope,
            target: peer.clone(),
            transfer,
            request_hash,
        },
    )
    .expect("valid worker sidecar-request rollover claim")
    .expect("one exact worker sidecar-request fanout")
}

fn certified_sidecar_flush_fixture(
    chunk: &CertifiedMergeSidecarChunkV1,
    route: &NetworkReplyRoute,
) -> (
    NetworkReplyFlushAckTestFixture,
    NetworkReplyFlushAck,
    CertifiedMergeSidecarChunkAdmission,
) {
    let post = Post {
        data: NetworkMessage::CertifiedMergeSidecar(Arc::new(CertifiedMergeSidecarMessage::Chunk(
            chunk.clone(),
        ))),
        peer_id: chunk.requester.clone(),
        priority: Priority::High,
    };
    let (control, ack) = NetworkReplyFlushAckTestFixture::for_reply(&post, route);
    let admission = CertifiedMergeSidecarChunkAdmission::from_admitted_reply(
        &post,
        route,
        0,
        1,
        ack.identity(),
    )
    .expect("bind exact worker-side sidecar flush fixture");
    (control, ack, admission)
}

fn merge_share_digest(message: &NetworkMessage) -> Hash {
    let NetworkMessage::MergeCommitteeSignature(signature) = message else {
        panic!("expected exact merge-share output");
    };
    signature.message_digest
}

include!("../../tests/v2_worker_reply_route_cases.rs");

#[test]
fn ordinary_reply_timeout_grows_only_its_source_attempt_while_sibling_progresses() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let message = merge_share_message(b"ordinary reply close and reconnect");
    let payload_hash = HashOf::new(&message);
    let response_class = exact_output_class(&message).expect("classify ordinary reply");
    let hub_a = PeerId::new(KeyPair::random().public_key().clone());
    let hub_b = PeerId::new(KeyPair::random().public_key().clone());
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), 2);
    let route_a = routes.mint_via(peer.clone(), hub_a.clone());
    let route_b = routes.mint_via(peer.clone(), hub_b);
    let source_a = ExactTargetRoute::Reply(route_a.clone()).source(&peer, response_class);
    let source_b = ExactTargetRoute::Reply(route_b.clone()).source(&peer, response_class);
    let mut reply_routes =
        NetworkReplyRoutes::try_from_route(route_a.clone()).expect("source A route set");
    reply_routes
        .merge(&NetworkReplyRoutes::try_from_route(route_b.clone()).expect("source B route set"))
        .expect("retain both authenticated sources");

    let mut pending =
        PendingExactOutput::new(2, 1, 2, &[]).expect("two ordinary reply attempts fit");
    assert_eq!(
        pending.enqueue_owned_reply_transfer(
            PendingExactFanout::new_with_reply_routes(
                vec![message.clone()],
                peer.clone(),
                reply_routes,
            )
            .expect("two-source ordinary reply fanout"),
        ),
        Ok(ExactFanoutOwnership::Owned)
    );
    let fifo_id = pending.fanouts[0]
        .fifo_id
        .expect("ordinary reply fanout owns stable FIFO age");
    let source_a_index = pending.fanouts[0]
            .targets
            .iter()
            .position(|target| {
                matches!(&target.route, ExactTargetRoute::Reply(route) if route.same_source(&route_a))
            })
            .expect("fanout retains source A");
    let mut source_a_control = None;
    let mut source_b_control = None;
    assert_eq!(
        pending.drive_with_budget_ack(usize::MAX, |post, ticket, route, timeout_attempt| {
            assert!(ticket.is_none());
            assert_eq!(timeout_attempt, 0);
            assert_eq!(HashOf::new(&post.data), payload_hash);
            let ExactTargetRoute::Reply(route) = route else {
                panic!("ordinary reply must retain its authenticated route")
            };
            let (mut control, ack) = NetworkReplyFlushAckTestFixture::for_reply_at_attempt(
                &post,
                route,
                timeout_attempt,
            );
            if route.same_source(&route_a) {
                source_a_control = Some(control);
            } else {
                assert!(route.same_source(&route_b));
                assert!(control.flush());
                source_b_control = Some(control);
            }
            Ok(ExactOutputAttemptOutcome::ReplyFlush(ack))
        }),
        Ok(ExactOutputDriveOutcome::Drained)
    );
    assert!(source_a_control.is_some());
    assert!(source_b_control.is_some());
    assert_eq!(pending.ownership_units, 2);
    assert_eq!(
        pending.fanouts[0]
            .targets
            .iter()
            .filter(|target| target.pending_flush.is_some())
            .count(),
        2
    );

    pending
        .poll_reply_flushes()
        .expect("source B writer flush advances independently");
    let target_a = &pending.fanouts[0].targets[source_a_index];
    assert_eq!(target_a.message_index, 0);
    assert!(target_a.pending_flush.is_some());
    assert_eq!(HashOf::new(&pending.fanouts[0].messages[0]), payload_hash);
    assert!(pending.source_fifo_owners.contains_key(&source_a));
    assert!(!pending.source_fifo_owners.contains_key(&source_b));
    assert_eq!(pending.ownership_units, 1);
    assert_eq!(target_a.reply_writer_timeout_attempt, 0);

    assert!(routes.mark_reply_unwritable_while_delivery_active(&route_a));
    assert!(
        source_a_control
            .as_mut()
            .expect("source A retains its sole writer controller")
            .timeout()
    );
    pending
        .poll_reply_flushes()
        .expect("timed-out source A acknowledgement retains the exact current item");
    let target_a = &pending.fanouts[0].targets[source_a_index];
    assert_eq!(target_a.message_index, 0);
    assert_eq!(target_a.reply_writer_timeout_attempt, 1);
    assert!(target_a.current.is_none());
    assert!(target_a.pending_flush.is_none());
    assert!(target_a.parked);
    assert_eq!(HashOf::new(&pending.fanouts[0].messages[0]), payload_hash);
    assert_eq!(
        pending.source_fifo_owners.get(&source_a),
        Some(&BTreeSet::from([fifo_id]))
    );
    assert_eq!(pending.ownership_units, 1);

    assert!(routes.retire(&route_a));
    let reconnected_a = routes.mint_via(peer.clone(), hub_a);
    assert_eq!(
        pending.enqueue_owned_reply_transfer(
            PendingExactFanout::new_with_reply_routes(
                vec![message],
                peer,
                NetworkReplyRoutes::try_from_route(reconnected_a.clone())
                    .expect("reconnected source A route set"),
            )
            .expect("same-source reconnect candidate"),
        ),
        Ok(ExactFanoutOwnership::Owned)
    );
    let target_a = &pending.fanouts[0].targets[source_a_index];
    assert_eq!(target_a.message_index, 0);
    assert!(target_a.pending_flush.is_none());
    assert!(matches!(
        &target_a.route,
        ExactTargetRoute::Reply(route) if route.same_delivery(&reconnected_a)
    ));

    let mut retry_control = None;
    assert_eq!(
        pending.drive_with_budget_ack(usize::MAX, |post, ticket, route, timeout_attempt| {
            assert!(ticket.is_none());
            assert_eq!(
                timeout_attempt, 1,
                "same-source reconnect preserves its adaptive timeout generation"
            );
            assert_eq!(HashOf::new(&post.data), payload_hash);
            let ExactTargetRoute::Reply(route) = route else {
                panic!("reconnected reply changed route kind")
            };
            assert!(route.same_delivery(&reconnected_a));
            let (control, ack) = NetworkReplyFlushAckTestFixture::for_reply_at_attempt(
                &post,
                route,
                timeout_attempt,
            );
            retry_control = Some(control);
            Ok(ExactOutputAttemptOutcome::ReplyFlush(ack))
        }),
        Ok(ExactOutputDriveOutcome::Drained)
    );
    assert!(
        retry_control
            .as_mut()
            .expect("replacement writer owns the retried item")
            .flush()
    );
    pending
        .poll_reply_flushes()
        .expect("replacement writer completes the retained item");
    assert!(pending.fanouts.is_empty());
    assert_eq!(pending.ownership_units, 0);
    assert!(pending.source_fifo_owners.is_empty());
}

#[test]
fn closed_flush_on_delivery_active_unwritable_route_parks_without_cursor_advance() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let message = merge_share_message(b"closed draining reply");
    let mut routes = NetworkReplyRouteTestFixture::new(peer.clone());
    let route = routes.mint(peer.clone());
    let mut pending =
        PendingExactOutput::new(1, 1, 1, &[]).expect("one draining reply attempt fits");
    pending
        .enqueue(
            PendingExactFanout::new_with_routes(
                vec![message.clone()],
                vec![peer],
                vec![ExactTargetRoute::Reply(route.clone())],
            )
            .expect("one draining reply fanout"),
        )
        .expect("retain the draining reply");

    let mut control = None;
    pending
        .drive_with_budget_ack(usize::MAX, |post, ticket, attempted, _timeout_attempt| {
            assert!(ticket.is_none());
            let ExactTargetRoute::Reply(attempted) = attempted else {
                panic!("draining response changed route kind")
            };
            let (writer, ack) = NetworkReplyFlushAckTestFixture::for_reply(&post, attempted);
            control = Some(writer);
            Ok(ExactOutputAttemptOutcome::ReplyFlush(ack))
        })
        .expect("queue the exact writer flush");
    assert!(routes.mark_reply_unwritable_while_delivery_active(&route));
    assert!(control.as_mut().expect("writer controller").close());
    pending
        .poll_reply_flushes()
        .expect("closed draining flush is a recoverable route transition");

    let target = &pending.fanouts[0].targets[0];
    assert_eq!(target.message_index, 0);
    assert_eq!(
        target.reply_writer_timeout_attempt, 0,
        "ordinary Closed must not grow the adaptive timeout generation"
    );
    assert!(target.current.is_none());
    assert!(target.pending_flush.is_none());
    assert!(target.parked);
    assert_eq!(pending.fanouts[0].messages.len(), 1);
    assert_eq!(
        norito::to_bytes(&pending.fanouts[0].messages[0]).expect("encode retained draining reply"),
        norito::to_bytes(&message).expect("encode expected draining reply"),
        "parking an unwritable delivery-active route must retain the exact payload"
    );
    assert!(!pending.source_fifo_owners.is_empty());
}

#[test]
fn adaptive_reply_timeout_grows_closed_preserves_and_flushed_resets_attempt() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let messages = vec![
        merge_share_message(b"adaptive timeout first"),
        merge_share_message(b"adaptive timeout second"),
    ];
    let mut routes = NetworkReplyRouteTestFixture::new(peer.clone());
    let route = routes.mint(peer.clone());
    let mut pending =
        PendingExactOutput::new(1, 2, 1, &[]).expect("one adaptive reply source fits");
    pending
        .enqueue(
            PendingExactFanout::new_with_routes(
                messages,
                vec![peer],
                vec![ExactTargetRoute::Reply(route)],
            )
            .expect("two-message adaptive reply fanout"),
        )
        .expect("retain the adaptive reply fanout");

    let mut timeout_control = None;
    pending
        .drive_with_budget_ack(1, |post, _ticket, route, timeout_attempt| {
            assert_eq!(timeout_attempt, 0);
            let ExactTargetRoute::Reply(route) = route else {
                panic!("adaptive reply changed route kind")
            };
            let (control, ack) = NetworkReplyFlushAckTestFixture::for_reply_at_attempt(
                &post,
                route,
                timeout_attempt,
            );
            timeout_control = Some(control);
            Ok(ExactOutputAttemptOutcome::ReplyFlush(ack))
        })
        .expect("admit the first adaptive reply occurrence");
    assert!(
        timeout_control
            .as_mut()
            .expect("first writer controller")
            .timeout()
    );
    pending
        .poll_reply_flushes()
        .expect("timeout retains the exact current item");
    assert_eq!(pending.fanouts[0].targets[0].message_index, 0);
    assert_eq!(
        pending.fanouts[0].targets[0].reply_writer_timeout_attempt,
        1
    );

    let mut closed_control = None;
    pending
        .drive_with_budget_ack(1, |post, _ticket, route, timeout_attempt| {
            assert_eq!(timeout_attempt, 1);
            let ExactTargetRoute::Reply(route) = route else {
                panic!("adaptive retry changed route kind")
            };
            let (control, ack) = NetworkReplyFlushAckTestFixture::for_reply_at_attempt(
                &post,
                route,
                timeout_attempt,
            );
            closed_control = Some(control);
            Ok(ExactOutputAttemptOutcome::ReplyFlush(ack))
        })
        .expect("admit the retry whose writer will close");
    assert!(
        closed_control
            .as_mut()
            .expect("closed writer controller")
            .close()
    );
    pending
        .poll_reply_flushes()
        .expect("Closed retains the adaptive generation");
    assert_eq!(
        pending.fanouts[0].targets[0].reply_writer_timeout_attempt,
        1
    );

    let mut flushed_control = None;
    pending
        .drive_with_budget_ack(1, |post, _ticket, route, timeout_attempt| {
            assert_eq!(timeout_attempt, 1);
            let ExactTargetRoute::Reply(route) = route else {
                panic!("adaptive flush retry changed route kind")
            };
            let (control, ack) = NetworkReplyFlushAckTestFixture::for_reply_at_attempt(
                &post,
                route,
                timeout_attempt,
            );
            flushed_control = Some(control);
            Ok(ExactOutputAttemptOutcome::ReplyFlush(ack))
        })
        .expect("admit the retry whose writer will flush");
    assert!(
        flushed_control
            .as_mut()
            .expect("successful writer controller")
            .flush()
    );
    pending
        .poll_reply_flushes()
        .expect("Flushed advances and resets the adaptive generation");
    let target = &pending.fanouts[0].targets[0];
    assert_eq!(target.message_index, 1);
    assert_eq!(target.reply_writer_timeout_attempt, 0);
}

#[test]
fn reply_flush_attempt_identity_mismatch_fails_without_cursor_or_attempt_advance() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let message = merge_share_message(b"reply timeout-attempt identity mismatch");
    let mut routes = NetworkReplyRouteTestFixture::new(peer.clone());
    let route = routes.mint(peer.clone());
    let mut pending =
        PendingExactOutput::new(1, 1, 1, &[]).expect("one adaptive reply source fits");
    pending
        .enqueue(
            PendingExactFanout::new_with_routes(
                vec![message],
                vec![peer],
                vec![ExactTargetRoute::Reply(route)],
            )
            .expect("one adaptive reply fanout"),
        )
        .expect("retain the adaptive reply fanout");
    pending.fanouts[0].targets[0].reply_writer_timeout_attempt = 1;

    let error = pending
        .drive_with_budget_ack(1, |post, ticket, attempted, timeout_attempt| {
            assert!(ticket.is_none());
            assert_eq!(timeout_attempt, 1);
            let ExactTargetRoute::Reply(attempted) = attempted else {
                panic!("adaptive reply changed route kind")
            };
            let (_attempt_zero_control, attempt_zero_ack) =
                NetworkReplyFlushAckTestFixture::for_reply(&post, attempted);
            assert_eq!(
                attempt_zero_ack.identity().reply_writer_timeout_attempt(),
                0
            );
            Ok(ExactOutputAttemptOutcome::ReplyFlush(attempt_zero_ack))
        })
        .expect_err("attempt-zero acknowledgement must not satisfy attempt one");
    assert!(error.contains("timeout-attempt identity"));

    let target = &pending.fanouts[0].targets[0];
    assert_eq!(target.message_index, 0);
    assert_eq!(target.reply_writer_timeout_attempt, 1);
    assert!(target.current.is_none());
    assert!(target.ticket.is_none());
    assert!(target.pending_flush.is_none());
    assert_eq!(pending.ownership_units, 1);
}

include!("../../tests/v2_worker_backpressure_cases.rs");

/// Exercise a dead-target output through synthesized durable-height handoff.
///
/// The fixture validates the production output/handoff contract only; it
/// does not execute the preceding QC-to-application pipeline.
pub(in crate::sumeragi) fn production_output_handoff_with_dead_target() -> wire::HeightContext {
    let (mut service, keys) = fixture();
    let context = service.context.clone();
    let (receipt, artifact) = durable_finality_fixture(&service, &keys);
    let blocked = service.context.roster[1].validator.clone();
    let later_responsive = service.context.roster[3].validator.clone();
    let lane_qc = lane_commit_qc(blocked.clone());
    let lane_message = BlockMessage::LaneBlockQc(lane_qc.clone());
    let lane_authority = DurableLaneRolloverAuthority::for_test(&artifact, &lane_message);
    let blocked_for_hook = blocked.clone();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_hook = Arc::clone(&attempts);
    let admitted = Arc::new(Mutex::new(Vec::new()));
    let admitted_for_hook = Arc::clone(&admitted);
    service.set_exact_output_admission_hook(move |post, ticket| {
        if post.peer_id == blocked_for_hook {
            attempts_for_hook.fetch_add(1, Ordering::Relaxed);
            return Err(NetworkActorAdmissionError::Backpressured {
                message: post,
                ticket,
                rank: 1,
            });
        }
        assert!(ticket.is_none());
        let kind = match &post.data {
            NetworkMessage::SumeragiBlock(wire)
                if matches!(wire.as_message(), BlockMessage::LaneBlockQc(_)) =>
            {
                "lane-qc"
            }
            NetworkMessage::MergeCommitteeSignature(_) => "merge-share",
            other => panic!("unexpected production output fixture: {other:?}"),
        };
        admitted_for_hook
            .lock()
            .expect("record admitted production output")
            .push((post.peer_id, kind));
        Ok(())
    });

    service
        .post_lane_block(blocked.clone(), lane_message.clone())
        .expect("retain finalized-height lane certificate for blocked target");
    assert!(
        service
            .has_pending_exact_output()
            .expect("inspect pending production output")
    );

    service
        .post_lane_block(later_responsive.clone(), lane_message)
        .expect("later responsive fanout enters the non-full corridor");

    assert_eq!(attempts.load(Ordering::Relaxed), 2);
    let admitted = admitted.lock().expect("inspect admitted production output");
    assert_eq!(
        admitted
            .iter()
            .filter(|(peer, _)| peer == &later_responsive)
            .cloned()
            .collect::<Vec<_>>(),
        vec![(later_responsive, "lane-qc")]
    );
    drop(admitted);
    let pending = service
        .lock_pending_exact_output()
        .expect("inspect surviving production target");
    assert_eq!(pending.fanouts.len(), 1);
    assert_eq!(pending.fanouts[0].peers[0], blocked);
    assert!(pending.fanouts[0].targets[0].current.is_some());
    drop(pending);

    service.broadcast_merge_to_voters(merge_share(b"rollover merge share"));
    let (sidecar_request, _sidecar_chunk) =
        certified_sidecar_outputs(&service.local_peer, &blocked);
    service.post_certified_merge_sidecar(blocked.clone(), sidecar_request);
    assert_eq!(
        service
            .lock_pending_exact_output()
            .expect("inspect typed rollover outputs")
            .fanouts
            .len(),
        3,
        "lane, merge-share, and locally initiated sidecar request stay owned"
    );

    assert_eq!(
        service
            .handoff_applied_height_output_to_durable_reconstruction(
                &receipt,
                &artifact,
                &lane_authority,
            )
            .expect("durable application supersedes dead-target output"),
        3
    );
    assert!(
        !service
            .has_pending_exact_output()
            .expect("inspect applied-height output handoff")
    );
    assert!(!service.output_guard.restart_required());
    context
}

#[test]
fn production_output_path_serves_later_fanout_while_target_stays_backpressured() {
    let _ = production_output_handoff_with_dead_target();
}

#[test]
fn response_outputs_without_exact_routes_fail_stop() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    service.post_native_amx(
        peer,
        native_amx_output(&service.context, service.local_peer.clone()),
    );
    assert!(service.output_guard.restart_required());

    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let (_request, chunk) = certified_sidecar_outputs(&service.local_peer, &peer);
    service.post_certified_merge_sidecar(peer, chunk);
    assert!(service.output_guard.restart_required());
}

#[test]
fn generation_hint_requires_exact_reply_route_ownership() {
    let (mut service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    service.set_exact_output_admission_hook(|post, ticket| {
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    let hint = Arc::new(certified_sidecar_generation_hint(
        &service.local_peer,
        &peer,
        401,
    ));
    let hub = PeerId::new(KeyPair::random().public_key().clone());
    let mut routes = NetworkReplyRouteTestFixture::new(hub.clone());
    let reply_route = routes.mint_via(peer.clone(), hub);
    let reply_routes = NetworkReplyRoutes::try_from_route(reply_route.clone())
        .expect("one live GenerationHint reply route");
    let effect = V2LaneWorkEffect::PostCertifiedMergeSidecar {
        peer: peer.clone(),
        reply_routes: Some(reply_routes.clone()),
        message: Arc::clone(&hint),
    };
    assert_eq!(service.can_retain_lane_work_effect(&effect), Ok(true));
    assert_eq!(
        service
            .post_certified_merge_sidecar_with_reply_routes(
                peer.clone(),
                Some(reply_routes),
                Arc::clone(&hint),
            )
            .expect("routed GenerationHint has exact reply ownership"),
        ExactFanoutOwnership::Owned
    );
    assert!(!service.output_guard.restart_required());
    let pending = service
        .lock_pending_exact_output()
        .expect("inspect retained routed GenerationHint");
    assert_eq!(pending.fanouts.len(), 1);
    let fanout = &pending.fanouts[0];
    assert!(matches!(
        fanout.messages.as_slice(),
        [NetworkMessage::CertifiedMergeSidecar(message)]
            if matches!(
                message.as_ref(),
                CertifiedMergeSidecarMessage::GenerationHint(_)
            )
    ));
    assert_eq!(
        fanout.messages[0].topic(),
        iroha_p2p::network::message::Topic::Consensus
    );
    assert_eq!(fanout.peers, vec![peer.clone()]);
    assert!(matches!(
        fanout.targets.as_slice(),
        [PendingExactTarget {
            route: ExactTargetRoute::Reply(retained),
            ..
        }] if retained.same_delivery(&reply_route)
    ));
    assert_eq!(fanout.certified_sidecar_topology_progress_target(), None);
    drop(pending);

    let (missing_route_service, _) = fixture();
    let missing_route_peer = missing_route_service.context.roster[1].validator.clone();
    let missing_route_hint = Arc::new(certified_sidecar_generation_hint(
        &missing_route_service.local_peer,
        &missing_route_peer,
        402,
    ));
    let missing_route_effect = V2LaneWorkEffect::PostCertifiedMergeSidecar {
        peer: missing_route_peer.clone(),
        reply_routes: None,
        message: Arc::clone(&missing_route_hint),
    };
    assert!(
        missing_route_service
            .can_retain_lane_work_effect(&missing_route_effect)
            .expect_err("GenerationHint missing reply-route ownership must fail preflight")
            .contains("reply-route ownership")
    );
    assert!(
        missing_route_service
            .post_certified_merge_sidecar_with_reply_routes(
                missing_route_peer,
                None,
                missing_route_hint,
            )
            .expect_err(
                "GenerationHint missing reply-route ownership must fail exact-output admission",
            )
            .contains("reply-route ownership")
    );
    assert!(missing_route_service.output_guard.restart_required());
}

#[test]
fn lane_drain_vote_uses_one_authenticated_exact_output_claim() {
    let (service, keys) = fixture();
    let target = service.context.roster[1].validator.clone();
    let vote = lane_drain_vote(&keys[0]);
    let effect = V2LaneWorkEffect::PostLaneDrainVote {
        peer: target.clone(),
        vote: vote.clone(),
    };
    assert_eq!(service.can_retain_lane_work_effect(&effect), Ok(true));

    service.post_lane_drain_vote(target.clone(), vote.clone());
    let pending = service
        .lock_pending_exact_output()
        .expect("inspect retained lane-drain output");
    assert_eq!(pending.fanouts.len(), 1);
    let fanout = &pending.fanouts[0];
    assert_eq!(fanout.semantic_peers(), vec![target.clone()]);
    assert!(matches!(
        fanout.messages.as_slice(),
        [NetworkMessage::LaneDrainVote(queued)] if queued.as_ref() == &vote
    ));
    assert!(matches!(
        &fanout.rollover_claim,
        ExactOutputRolloverClaim::LaneDrainVote {
            target: claimed_target,
            vote_hash,
            ..
        } if claimed_target == &target && *vote_hash == HashOf::new(&vote)
    ));
    drop(pending);

    let mut tampered = vote;
    tampered.bls_signature[0] ^= 0x01;
    let error = service
        .can_retain_lane_work_effect(&V2LaneWorkEffect::PostLaneDrainVote {
            peer: target,
            vote: tampered,
        })
        .expect_err("tampered drain vote must fail before corridor reservation");
    assert!(error.contains("invalid vote evidence"));
}

#[test]
fn sidecar_receipts_use_a_separate_bounded_control_queue() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let (_, chunk) = certified_sidecar_outputs(&service.local_peer, &peer);
    let message = NetworkMessage::CertifiedMergeSidecar(Arc::new(chunk));
    let mut routes = NetworkReplyRouteTestFixture::new(peer.clone());
    let route = routes.mint(peer.clone());
    let fanout = || {
        PendingExactFanout::new_with_routes(
            vec![message.clone()],
            vec![peer.clone()],
            vec![ExactTargetRoute::Reply(route.clone())],
        )
        .expect("one routed sidecar response")
    };
    let mut pending = PendingExactOutput::new(1, 1, 1, &[])
        .expect("one ownership unit and one receipt-control unit");
    assert_eq!(pending.sidecar_admission_capacity, 1);
    assert_eq!(pending.enqueue(fanout()), Ok(ExactFanoutOwnership::Owned));
    let mut first_flush_control = None;
    assert_eq!(
        pending.drive_with_budget_ack(1, |post, ticket, route, _timeout_attempt| {
            assert!(ticket.is_none());
            let ExactTargetRoute::Reply(route) = route else {
                panic!("sidecar response must retain its reply route")
            };
            let (control, ack) = NetworkReplyFlushAckTestFixture::for_reply(&post, route);
            first_flush_control = Some(control);
            Ok(ExactOutputAttemptOutcome::SidecarFlush(ack))
        }),
        Ok(ExactOutputDriveOutcome::BudgetExhausted {
            closest_backpressure_rank: None,
        })
    );
    assert_eq!(pending.ownership_units, 1);
    assert_eq!(pending.pending_sidecar_flushes(), 1);
    assert!(pending.admitted_sidecar_chunks.is_empty());
    assert!(
        first_flush_control
            .as_mut()
            .expect("first sidecar writer owns its flush controller")
            .flush()
    );
    pending
        .poll_reply_flushes()
        .expect("first exact writer flush publishes its receipt");
    assert_eq!(pending.ownership_units, 0);
    assert_eq!(pending.pending_sidecar_flushes(), 0);
    assert_eq!(pending.admitted_sidecar_chunks.len(), 1);

    assert_eq!(pending.enqueue(fanout()), Ok(ExactFanoutOwnership::Owned));
    assert_eq!(
        pending.drive_with_budget_ack(1, |_post, _ticket, _route, _timeout_attempt| {
            panic!("a full receipt queue must stop before actor admission")
        }),
        Ok(ExactOutputDriveOutcome::ReceiptBackpressured)
    );
    assert_eq!(pending.ownership_units, 1);
    assert_eq!(pending.admitted_sidecar_chunks.len(), 1);

    pending
        .admitted_sidecar_chunks
        .pop_front()
        .expect("release the first bounded receipt");
    let mut second_flush_control = None;
    assert_eq!(
        pending.drive_with_budget_ack(1, |post, ticket, route, _timeout_attempt| {
            assert!(ticket.is_none());
            let ExactTargetRoute::Reply(route) = route else {
                panic!("sidecar response must retain its reply route")
            };
            let (control, ack) = NetworkReplyFlushAckTestFixture::for_reply(&post, route);
            second_flush_control = Some(control);
            Ok(ExactOutputAttemptOutcome::SidecarFlush(ack))
        }),
        Ok(ExactOutputDriveOutcome::BudgetExhausted {
            closest_backpressure_rank: None,
        })
    );
    assert_eq!(pending.ownership_units, 1);
    assert_eq!(pending.pending_sidecar_flushes(), 1);
    assert!(pending.admitted_sidecar_chunks.is_empty());
    assert!(
        second_flush_control
            .as_mut()
            .expect("second sidecar writer owns its flush controller")
            .flush()
    );
    pending
        .poll_reply_flushes()
        .expect("second exact writer flush publishes its receipt");
    assert_eq!(pending.ownership_units, 0);
    assert_eq!(pending.pending_sidecar_flushes(), 0);
    assert_eq!(pending.admitted_sidecar_chunks.len(), 1);
}

#[test]
fn actor_backpressure_cannot_change_returned_payload_identity() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let original = merge_share_message(b"original exact output");
    let mut pending = PendingExactOutput::new(1, 1, 1, &[]).expect("one-fanout corridor");
    pending
        .enqueue(
            PendingExactFanout::new(vec![original], vec![peer]).expect("original exact fanout"),
        )
        .expect("retain original exact fanout");

    let error = pending
        .drive_with(|mut post, ticket, _route| {
            post.data = merge_share_message(b"mutated returned output");
            Err(NetworkActorAdmissionError::Backpressured {
                message: post,
                ticket,
                rank: 1,
            })
        })
        .expect_err("the actor cannot substitute a same-target payload");

    assert!(error.contains("changed an exact output payload"));
    assert!(pending.is_pending());
    assert!(pending.fanouts[0].targets[0].current.is_none());
}

#[test]
fn exact_output_retry_rejects_a_different_message_identity() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer.clone());
    let reply_route = routes.mint(peer.clone());
    let original = merge_share_message(b"retained exact output");
    let mut retained = PendingExactFanout::new_with_routes(
        vec![original.clone()],
        vec![peer.clone()],
        vec![ExactTargetRoute::Reply(reply_route.clone())],
    )
    .expect("retained exact fanout");
    let exact_retry = PendingExactFanout::new_with_routes(
        vec![original],
        vec![peer.clone()],
        vec![ExactTargetRoute::Reply(reply_route.clone())],
    )
    .expect("exact same-tenure retransmission");
    let conflicting = PendingExactFanout::new_with_routes(
        vec![merge_share_message(b"conflicting exact output")],
        vec![peer],
        vec![ExactTargetRoute::Reply(reply_route)],
    )
    .expect("conflicting retransmission");

    assert!(retained.can_coalesce_retry(&exact_retry));
    assert_ne!(retained.message_hashes, conflicting.message_hashes);
    assert!(
        !retained
            .coalesce_retry(&conflicting)
            .expect("conflicting retry is structurally valid")
    );
}

#[test]
fn outbound_corridor_capacity_keeps_the_owned_front_bounded() {
    let (service, _) = fixture();
    let first_peer = service.context.roster[1].validator.clone();
    let second_peer = service.context.roster[2].validator.clone();
    let mut pending = PendingExactOutput::new(1, 1, 1, &[]).expect("one-fanout corridor");
    assert_eq!(
        pending
            .enqueue(
                PendingExactFanout::new(
                    vec![lane_commit_qc_message(first_peer.clone())],
                    vec![first_peer],
                )
                .expect("first final QC fanout"),
            )
            .expect("first fanout is within protocol bounds"),
        ExactFanoutOwnership::Owned
    );
    assert_eq!(
        pending
            .enqueue(
                PendingExactFanout::new(
                    vec![lane_commit_qc_message(second_peer.clone())],
                    vec![second_peer],
                )
                .expect("second final QC fanout"),
            )
            .expect("second fanout is within protocol bounds"),
        ExactFanoutOwnership::SourceRetained
    );
    assert_eq!(pending.fanouts.len(), 1);
}

#[test]
fn applied_height_handoff_rejects_output_without_reconstruction() {
    let (service, keys) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let (_, artifact) = durable_finality_fixture(&service, &keys);
    let mut pending = PendingExactOutput::new(1, 1, 1, &[]).expect("one-fanout corridor");
    pending
        .enqueue(
            PendingExactFanout::new(
                vec![merge_share_message(b"manual untyped output")],
                vec![peer],
            )
            .expect("non-empty exact-only fanout"),
        )
        .expect("retain exact-only fanout");

    let error = pending
        .handoff_applied_height_to_durable_reconstruction(&artifact, None, None)
        .expect_err("exact-only output cannot enter durable reconstruction handoff");

    assert!(error.contains("no typed applied-height rollover claim"));
    assert!(pending.is_pending());

    let mut other_context = service.context.clone();
    other_context.height = other_context.height.saturating_add(1);
    let native = native_amx_output(&other_context, service.local_peer.clone());
    let native_hash = HashOf::new(&native);
    let native_round = native_amx_message_body(&native)
        .expect("valid Native AMX fixture round")
        .round;
    let wrong_scope = ExactOutputCreationScope {
        context_id: native_round.context_id,
        height: native_round.height,
    };
    let mut wrong = PendingExactOutput::new(1, 1, 1, &[]).expect("one-fanout corridor");
    wrong
        .enqueue(
            PendingExactFanout::claimed(
                vec![NetworkMessage::NativeAmx(Arc::new(native))],
                vec![service.context.roster[1].validator.clone()],
                ExactOutputRolloverClaim::NativeAmx {
                    scope: wrong_scope,
                    round: native_round,
                    message_hash: native_hash,
                },
            )
            .expect("internally exact wrong-scope claim")
            .expect("non-empty wrong-scope fanout"),
        )
        .expect("retain wrong-scope Native AMX output");
    let error = wrong
        .handoff_applied_height_to_durable_reconstruction(&artifact, None, None)
        .expect_err("another height's typed claim must fail closed");
    assert!(error.contains("another creation scope"));
    assert!(wrong.is_pending());
}

#[test]
fn final_exact_output_seal_is_one_shot_and_blocks_late_enqueue() {
    let (mut service, keys) = fixture();
    let (receipt, artifact) = durable_finality_fixture(&service, &keys);
    let target = service.context.roster[1].validator.clone();
    let (request, _) = certified_sidecar_outputs(&service.local_peer, &target);
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_hook = Arc::clone(&attempts);
    service.set_exact_output_admission_hook(move |post, ticket| {
        attempts_for_hook.fetch_add(1, Ordering::Relaxed);
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    let lane_authority = DurableLaneRolloverAuthority::missing_winning_witness_for_test(
        &artifact,
        Hash::new(b"empty exact-output final seal lane witness"),
    );

    for expected_attempts in 1..=2 {
        assert_eq!(
            service
                .post_certified_merge_sidecar_with_reply_routes(
                    target.clone(),
                    None,
                    Arc::new(request.clone()),
                )
                .expect("pre-seal exact output remains admissible"),
            ExactFanoutOwnership::Owned
        );
        assert_eq!(
            attempts.load(Ordering::Relaxed),
            expected_attempts,
            "each pre-seal pass reaches actor admission exactly once"
        );
        assert_eq!(
            service
                .handoff_applied_height_output_to_durable_reconstruction(
                    &receipt,
                    &artifact,
                    &lane_authority,
                )
                .expect("repeatable pass clears the current exact suffix"),
            1
        );
        assert!(
            !service
                .has_pending_exact_output()
                .expect("inspect the repeatable handoff")
        );
    }

    let handoff = service
        .seal_applied_height_output_handoff(&receipt, &artifact, &lane_authority)
        .expect("the final empty pass mints one receipt");
    assert!(handoff.matches_predecessor_context(&service.context));
    assert!(handoff.matches_finality_artifact(&artifact));
    assert!(
        !service
            .retry_pending_exact_output()
            .expect("sealed retry is a terminal no-op")
    );
    assert!(
        service
            .drain_certified_merge_sidecar_chunk_admissions(1)
            .expect("sealed receipt drain is a terminal no-op")
            .is_empty()
    );
    let sealed_output_guard = Arc::clone(&service.output_guard);
    assert!(
        service
            .post_certified_merge_sidecar_with_reply_routes(target, None, Arc::new(request),)
            .expect_err("late output cannot enter a sealed corridor")
            .contains("sealed after durable finality handoff")
    );
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "post-seal output never reaches actor admission"
    );
    assert!(
        sealed_output_guard.restart_required(),
        "a rejected late exact output fails closed after observing the seal"
    );

    let (reseal_service, reseal_keys) = fixture();
    let (reseal_receipt, reseal_artifact) = durable_finality_fixture(&reseal_service, &reseal_keys);
    let reseal_lane_authority = DurableLaneRolloverAuthority::missing_winning_witness_for_test(
        &reseal_artifact,
        Hash::new(b"one-shot exact-output seal lane witness"),
    );
    let _first_handoff = reseal_service
        .seal_applied_height_output_handoff(
            &reseal_receipt,
            &reseal_artifact,
            &reseal_lane_authority,
        )
        .expect("a separate empty exact-output corridor seals once");
    let reseal_guard = Arc::clone(&reseal_service.output_guard);
    let Err(reseal_error) = reseal_service.seal_applied_height_output_handoff(
        &reseal_receipt,
        &reseal_artifact,
        &reseal_lane_authority,
    ) else {
        panic!("the exact service can seal only once");
    };
    assert!(reseal_error.contains("already sealed"));
    assert!(
        reseal_guard.restart_required(),
        "a duplicate terminal seal is a fail-stop protocol misuse"
    );
}

#[test]
fn applied_height_handoff_retires_all_sidecar_flush_states_without_blocking_successor() {
    let (service, keys) = fixture();
    let (_, artifact) = durable_finality_fixture(&service, &keys);
    let requester = service.context.roster[1].validator.clone();
    let (_, chunk_message) = certified_sidecar_outputs(&service.local_peer, &requester);
    let CertifiedMergeSidecarMessage::Chunk(chunk) = chunk_message else {
        unreachable!("sidecar fixture returns one response chunk")
    };
    let hub_a = PeerId::new(KeyPair::random().public_key().clone());
    let hub_b = PeerId::new(KeyPair::random().public_key().clone());
    let hub_c = PeerId::new(KeyPair::random().public_key().clone());
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), 3);
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let route_c = routes.mint_via(requester.clone(), hub_c);
    let mut reply_routes =
        NetworkReplyRoutes::try_from_route(route_a.clone()).expect("source A route set");
    for route in [&route_b, &route_c] {
        reply_routes
            .merge(
                &NetworkReplyRoutes::try_from_route(route.clone())
                    .expect("independent sidecar source route set"),
            )
            .expect("retain every authenticated sidecar source");
    }
    let message = NetworkMessage::CertifiedMergeSidecar(Arc::new(
        CertifiedMergeSidecarMessage::Chunk(chunk.clone()),
    ));
    let rollover_claim = ExactOutputRolloverClaim::CertifiedSidecarChunk {
        scope: service.exact_output_scope(),
        target: requester.clone(),
        transfer: CertifiedSidecarTransferIdentity::from_chunk(&chunk),
        chunk_index: chunk.chunk_index,
        chunk_count: chunk.chunk_count,
        response_hash: HashOf::new(&chunk),
    };
    let fanout = PendingExactFanout::claimed_with_reply_routes(
        vec![message],
        requester,
        reply_routes,
        rollover_claim,
    )
    .expect("valid sidecar reconstruction claim")
    .expect("three-source sidecar fanout");
    let mut pending =
        PendingExactOutput::new(4, 1, 3, &[]).expect("four bounded sidecar completion states");
    assert_eq!(pending.enqueue(fanout), Ok(ExactFanoutOwnership::Owned));

    let (_pending_control, pending_ack, pending_admission) =
        certified_sidecar_flush_fixture(&chunk, &route_a);
    let (mut flushed_control, flushed_ack, flushed_admission) =
        certified_sidecar_flush_fixture(&chunk, &route_b);
    assert!(flushed_control.flush());
    let (mut closed_control, closed_ack, closed_admission) =
        certified_sidecar_flush_fixture(&chunk, &route_c);
    assert!(closed_control.close());
    for (route, sidecar_admission, flush_ack) in [
        (&route_a, pending_admission, pending_ack),
        (&route_b, flushed_admission, flushed_ack),
        (&route_c, closed_admission, closed_ack),
    ] {
        let target = pending.fanouts[0]
                .targets
                .iter_mut()
                .find(|target| {
                    matches!(&target.route, ExactTargetRoute::Reply(candidate) if candidate.same_source(route))
                })
                .expect("sidecar source retains its exact target");
        target.pending_flush = Some(PendingExactReplyFlush {
            flush_ack,
            reply_writer_timeout_attempt: 0,
            sidecar_admission: Some(sidecar_admission),
        });
    }
    let (_admitted_control, _admitted_ack, admitted) =
        certified_sidecar_flush_fixture(&chunk, &route_a);
    pending.admitted_sidecar_chunks.push_back(admitted);
    assert_eq!(pending.sidecar_control_units(), 4);

    assert_eq!(
        pending
            .handoff_applied_height_to_durable_reconstruction(&artifact, None, None)
            .expect("typed height handoff supersedes every volatile completion state"),
        4
    );
    assert!(!pending.is_pending());
    assert_eq!(pending.pending_sidecar_flushes(), 0);
    assert!(pending.admitted_sidecar_chunks.is_empty());
}
