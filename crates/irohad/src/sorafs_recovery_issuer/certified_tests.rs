//! Daemon-to-Core exercise with a seeded original placement and local three-of-four
//! certificates. Genesis admissions, grants, task, order and spare completion are signed.
//! The native client fetches real Norito frames from a loopback fixture into local storage.
//! This checks routing before advert filtering. It does not start Torii's HTTP server,
//! run a scheduled worker pool or qualify a replicated network.

use super::*;
mod loopback;
mod native;
use iroha_core::{
    runtime::activate_additions_for_testing,
    smartcontracts::isi::sorafs::seed_eligible_auto_replication_providers_for_test,
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::ExposedPrivateKey;
use iroha_data_model::{
    Registrable,
    account::Account,
    isi::{
        Grant, Revoke,
        sorafs::{
            ApplySorafsRepairTaskAction, SorafsRepairClaimV1, SorafsRepairFailV1,
            SorafsRepairTaskActionV1, SubmitSorafsRepairTask,
        },
    },
    permission::Permission,
    sorafs::{
        capacity::ProviderId,
        moderation_ledger::REPAIR_LEDGER_MIN_LEASE_MS_V1,
        pin_registry::{
            ChunkerProfileHandle, ManifestDigest, ManifestRootCid, PinManifestRecord, PinPolicy,
            ProviderIngestFinalizedAnchorV1, ReplicationOrderCompletionRecord, ReplicationOrderId,
            ReplicationOrderRecord, ReplicationOrderStatus,
            SORAFS_AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS_V1, StorageClass,
            derive_sorafs_auto_replication_order_id_v1,
        },
    },
};
use iroha_executor_data_model::permission::sorafs::CanIssueSorafsReplicationOrder;
use iroha_fs::PublishMode;
use sorafs_manifest::{
    capacity::{REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1, ReplicationOrderSlaV1},
    repair::{
        REPAIR_EVIDENCE_VERSION_V1, REPAIR_REPORT_VERSION_V1, RepairCauseV1, RepairEvidenceV1,
        RepairManualCauseV1, RepairReportV1, RepairTicketId,
    },
};
use zeroize::Zeroizing;

const TICKET: &str = "REP-AUTOMATIC";

fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
}

fn account(seed: u8) -> AccountId {
    AccountId::new(key(seed).public_key().clone())
}

fn seed_placement(
    chain: &mut CertifiedTestChain,
    time_ms: u64,
) -> (ProviderId, ProviderId, ReplicationOrderRecord) {
    let epoch = time_ms / 1_000;
    let (manifest, _) = loopback::material(epoch);
    let digest = ManifestDigest::from_manifest(&manifest).unwrap();
    let root = ManifestRootCid::try_from_slice(&manifest.root_cid).unwrap();
    let id = derive_sorafs_auto_replication_order_id_v1(&digest);
    let chunker = ChunkerProfileHandle {
        profile_id: manifest.chunking.profile_id.0,
        namespace: manifest.chunking.namespace.clone(),
        name: manifest.chunking.name.clone(),
        semver: manifest.chunking.semver.clone(),
        multihash_code: manifest.chunking.multihash_code,
    };
    let mut pin = PinManifestRecord::new(
        digest,
        root,
        chunker.clone(),
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        manifest.content_length,
        PinPolicy {
            min_replicas: 2,
            storage_class: StorageClass::Hot,
            retention_epoch: manifest.pin_policy.retention_epoch,
        },
        account(2),
        epoch,
        None,
        None,
        Default::default(),
    );
    pin.approve(epoch, None);
    let anchor = ProviderIngestFinalizedAnchorV1 {
        height: chain.height(),
        block_hash: *chain.committed(chain.height()).block_hash().as_ref(),
    };
    let mut placement = None;
    chain.setup_world_at(time_ms, |tx| {
        let [lost, survivor, spare] = [2, 3, 4].map(|seed| {
            let provider = seed_eligible_auto_replication_providers_for_test(
                tx,
                &account(seed),
                1,
                StorageClass::Hot,
                &chunker,
                (epoch, 100_000),
                1,
            )
            .unwrap()[0];
            assert_eq!(provider, native::provider(seed));
            provider
        });
        let mut originals = [lost, survivor];
        originals.sort_unstable();
        let window = SORAFS_AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS_V1;
        let order = ReplicationOrderV1 {
            version: REPLICATION_ORDER_VERSION_V1,
            order_id: *id.as_bytes(),
            manifest_cid: root.as_bytes().to_vec(),
            manifest_digest: *digest.as_bytes(),
            chunking_profile: chunker.to_handle(),
            target_replicas: 2,
            assignments: originals
                .iter()
                .map(|provider| ReplicationAssignmentV1 {
                    provider_id: *provider.as_bytes(),
                    slice_gib: 1,
                    lane: None,
                })
                .collect(),
            issued_at: epoch,
            deadline_at: epoch + u64::from(window),
            sla: ReplicationOrderSlaV1 {
                ingest_deadline_secs: window,
                min_availability_percent_milli: 99_500,
                min_por_success_percent_milli: 98_000,
            },
            metadata: Vec::new(),
        };
        let parent = ReplicationOrderRecord {
            order_id: id,
            manifest_digest: digest,
            manifest_root_cid: root,
            musubi_archive: None,
            issued_by: account(2),
            issued_epoch: epoch,
            deadline_epoch: order.deadline_at,
            canonical_order: norito::encode_canonical(&order).unwrap(),
            assignment_revision: 1,
            provider_completions: originals
                .into_iter()
                .map(|provider_id| {
                    let authority = tx
                        .world()
                        .provider_ingest_completion_authorities()
                        .get(&provider_id)
                        .unwrap()
                        .clone();
                    ReplicationOrderCompletionRecord {
                        provider_id,
                        completed_by: authority.completion_signer.clone(),
                        completion_authority: authority,
                        completion_epoch: epoch,
                        assignment_revision: 1,
                        finalized_anchor: anchor,
                    }
                })
                .collect(),
            status: ReplicationOrderStatus::Completed(epoch),
        };
        let world = tx.world_mut_for_testing();
        world.pin_manifests_mut_for_testing().insert(digest, pin);
        world
            .replication_orders_mut_for_testing()
            .insert(id, parent.clone());
        placement = Some((lost, spare, parent));
    });
    chain.commit_at(time_ms, Vec::new());
    placement.unwrap()
}

fn report_failure(
    chain: &mut CertifiedTestChain,
    provider: ProviderId,
    digest: ManifestDigest,
    time_ms: u64,
) {
    let report = RepairReportV1 {
        version: REPAIR_REPORT_VERSION_V1,
        ticket_id: RepairTicketId(TICKET.into()),
        auditor_account: account(2).to_string(),
        submitted_at_unix: time_ms / 1_000,
        evidence: RepairEvidenceV1 {
            version: REPAIR_EVIDENCE_VERSION_V1,
            manifest_digest: *digest.as_bytes(),
            provider_id: *provider.as_bytes(),
            por_history_id: None,
            cause: RepairCauseV1::Manual(RepairManualCauseV1 {
                reason: "failed local repair".into(),
            }),
            evidence_json: None,
            notes: None,
        },
        notes: None,
    };
    let submit =
        SubmitSorafsRepairTask::new([0xe3; 32], norito::encode_canonical(&report).unwrap());
    let claim = ApplySorafsRepairTaskAction::new(
        TICKET.into(),
        1,
        SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
            lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
            idempotency_key: "claim".into(),
        }),
    );
    let fail = ApplySorafsRepairTaskAction::new(
        TICKET.into(),
        2,
        SorafsRepairTaskActionV1::Fail(SorafsRepairFailV1 {
            lease_generation: 1,
            failure_digest: [0xd7; 32],
            idempotency_key: "lost-copy".into(),
        }),
    );
    let signed = chain.sign(
        &key(2),
        [submit.into(), claim.into(), fail.into()],
        time_ms - 1,
    );
    assert_eq!(chain.commit_at(time_ms, vec![signed]), [true]);
}

fn issuer(
    chain: &CertifiedTestChain,
    key: &KeyPair,
    mut policy: Policy,
    dir: &std::path::Path,
) -> Worker {
    let credentials = PrivateDirectory::open_or_create(dir.join("credentials")).unwrap();
    let mut encoded = Zeroizing::new(
        ExposedPrivateKey(key.private_key().clone())
            .try_to_multihash_string()
            .unwrap(),
    );
    encoded.push('\n');
    credentials
        .write_atomic("issuer", encoded.as_bytes(), PublishMode::CreateNew)
        .unwrap();
    let root = PrivateDirectory::open_or_create(dir.join("journal")).unwrap();
    policy.credential = credentials.path().join("issuer");
    policy.journal_dir = root.path().to_path_buf();
    validate_policy(&policy).unwrap();
    Worker {
        policy,
        root,
        cursor: None,
        notices: Default::default(),
        state: chain.state().clone(),
        queue: Arc::new(Queue::from_config(
            iroha_config::parameters::actual::Queue::default(),
            tokio::sync::broadcast::channel(32).0,
        )),
        shutdown: ShutdownSignal::new(),
    }
}

struct Fixture {
    chain: CertifiedTestChain,
    worker: Worker,
    scope: Scope,
    spare: ProviderId,
    original: ReplicationOrderRecord,
    _dir: tempfile::TempDir,
}

fn certified_failure() -> Fixture {
    certified_failure_with_expiry(None)
}

fn certified_failure_with_expiry(expiring: Option<ProviderId>) -> Fixture {
    let now = wall_ms().unwrap();
    let (issuer_key, mut scope, mut policy) = super::tests::fixture();
    let world = World::with(
        [],
        [
            scope.authority.clone(),
            account(2),
            account(3),
            account(4),
            account(5),
        ]
        .map(|id| Account::new(id).build(&scope.authority)),
        [],
    );
    activate_additions_for_testing(&world, "iroha.sorafs.reliability.v1").unwrap();
    let mut config = TestChainConfig::new(world, now - 9_000);
    native::install_admissions(&mut config, expiring);
    let mut chain = CertifiedTestChain::start(config)
        .map_err(|error| error.error)
        .unwrap();
    chain.commit_at(now - 7_000, Vec::new());
    let (lost, spare, original) = seed_placement(&mut chain, now - 5_000);
    report_failure(&mut chain, lost, original.manifest_digest, now - 3_000);

    scope.network = chain.network_id();
    scope.manifest = *original.manifest_digest.as_bytes();
    scope.provider = *lost.as_bytes();
    policy.copies = [(scope.manifest, scope.provider)].into();
    policy.valid_from_unix_ms = now - 9_000;
    policy.valid_until_unix_ms = now + 600_000;
    let dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let worker = issuer(&chain, &issuer_key, policy, dir.path());
    Fixture {
        chain,
        worker,
        scope,
        spare,
        original,
        _dir: dir,
    }
}

fn grant(chain: &mut CertifiedTestChain, scope: &Scope, granted: bool) {
    let permission = Permission::from(CanIssueSorafsReplicationOrder);
    let instruction = if granted {
        Grant::account_permission(permission, scope.authority.clone()).into()
    } else {
        Revoke::account_permission(permission, scope.authority.clone()).into()
    };
    let (_, last_ms) = certified_tip(&chain.state().view()).unwrap();
    let signed = chain.sign(&key(5), [instruction], wall_ms().unwrap().max(last_ms));
    assert_eq!(chain.commit(vec![signed]), [true]);
}

#[test]
fn certified_failure_requires_separate_grant_then_dispatches_and_reconciles_once() {
    let Fixture {
        mut worker,
        mut chain,
        scope,
        spare,
        original,
        _dir,
    } = certified_failure();
    assert_eq!(worker.tick().unwrap(), Outcome::Waiting);
    assert!(
        Slot::open_under(&worker.root, &scope)
            .unwrap()
            .read()
            .unwrap()
            .is_none()
    );
    assert_eq!(worker.queue.queued_len(), 0);

    grant(&mut chain, &scope, true);
    // The single-item page wraps immediately. Revisit the ticket on the next tick.
    assert!(worker.cursor.is_none());
    assert_eq!(worker.tick().unwrap(), Outcome::Submitted);
    let attempt = {
        let slot = Slot::open_under(&worker.root, &scope).unwrap();
        let attempt = slot.read().unwrap().unwrap();
        assert!(slot.dispatched(&attempt).unwrap());
        assert!(slot.application(&attempt).unwrap().is_none());
        attempt
    };
    assert_eq!(attempt.height, chain.height());
    assert_eq!(
        attempt.block_hash,
        *chain.committed(chain.height()).block_hash().as_ref()
    );
    assert_eq!(attempt.ticket_id, TICKET);
    assert_eq!(attempt.transaction.authority(), &scope.authority);
    assert_eq!(
        attempt.transaction.fee_payment_intent(),
        &worker.policy.fee_payment
    );
    let queued: Vec<_> = worker
        .queue
        .all_transactions(&chain.state().view())
        .map(|entry| entry.external().unwrap().clone())
        .collect();
    assert_eq!(queued, [attempt.transaction.clone()]);

    // Losing the scan cursor cannot confer another dispatch right, even before execution.
    worker.cursor = None;
    assert_eq!(worker.tick().unwrap(), Outcome::Waiting);
    assert_eq!(chain.commit(queued), [true]);
    worker.cursor = None;
    assert_eq!(worker.tick().unwrap(), Outcome::Applied);
    worker.cursor = None;
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    let slot = Slot::open_under(&worker.root, &scope).unwrap();
    let application = slot.application(&attempt).unwrap().unwrap();
    let queued_after_issuance = worker.queue.queued_len();
    assert_eq!(slot.read().unwrap().unwrap(), attempt);
    drop(slot);
    let view = chain.state().view();
    let orders = view.world().replication_orders();
    assert_eq!(orders.get(&original.order_id), Some(&original));
    let id = ReplicationOrderId::new(ReplicationOrderV1::recovery_id(&scope.manifest, TICKET));
    let replacement = orders.get(&id).unwrap();
    assert_eq!(replacement.issued_by, scope.authority);
    assert_eq!(replacement.status, ReplicationOrderStatus::Pending);
    let payload: ReplicationOrderV1 =
        norito::decode_canonical(&replacement.canonical_order).unwrap();
    assert_eq!(payload.recovery_ticket(), Some(TICKET));
    assert_eq!(payload.assignments.len(), 1);
    assert_eq!(payload.assignments[0].provider_id, *spare.as_bytes());
    let deadline = replacement.deadline_epoch;
    drop(view);
    let wrong_receipt = RepairFinalizedCursorV1 {
        block_hash: [0; 32],
        ..application
    };
    assert!(
        worker
            .observe_replacement(&scope, &attempt, wrong_receipt, deadline + 1)
            .is_err()
    );
    assert_eq!(
        worker
            .observe_replacement(&scope, &attempt, application, deadline)
            .unwrap(),
        Outcome::Idle
    );
    assert_eq!(
        worker
            .observe_replacement(&scope, &attempt, application, deadline + 1)
            .unwrap(),
        Outcome::ReplicaOverdue(*id.as_bytes())
    );
    assert_eq!(
        worker
            .observe_replacement(&scope, &attempt, application, deadline + 2)
            .unwrap(),
        Outcome::Idle
    );
    native::complete_replacement(&mut chain, &original, id, spare);
    assert_eq!(
        worker.tick().unwrap(),
        Outcome::ReplicaCompleted(*id.as_bytes())
    );
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    assert_eq!(worker.queue.queued_len(), queued_after_issuance);
}

#[test]
fn revoked_preparation_cannot_dispatch_and_a_certified_rejection_never_counts_as_applied() {
    let Fixture {
        mut worker,
        mut chain,
        scope,
        _dir,
        ..
    } = certified_failure();
    grant(&mut chain, &scope, true);
    let attempt = worker.prepare(&scope, TICKET.into()).unwrap().unwrap();
    Slot::open_under(&worker.root, &scope)
        .unwrap()
        .store(&attempt)
        .unwrap();

    // Reopen a durable preparation on a new certified tip without its permission.
    grant(&mut chain, &scope, false);
    assert!(worker.tick().is_err());
    assert_eq!(worker.queue.queued_len(), 0);
    assert!(
        !Slot::open_under(&worker.root, &scope)
            .unwrap()
            .dispatched(&attempt)
            .unwrap()
    );

    grant(&mut chain, &scope, true);
    worker.cursor = None;
    assert_eq!(worker.tick().unwrap(), Outcome::Submitted);
    assert!(
        Slot::open_under(&worker.root, &scope)
            .unwrap()
            .dispatched(&attempt)
            .unwrap()
    );
    // A grant can disappear between local queue acceptance and execution.
    grant(&mut chain, &scope, false);
    assert_eq!(chain.commit(vec![attempt.transaction.clone()]), [false]);
    worker.cursor = None;
    assert!(worker.tick().is_err());
    let slot = Slot::open_under(&worker.root, &scope).unwrap();
    assert!(slot.dispatched(&attempt).unwrap());
    assert!(slot.application(&attempt).unwrap().is_none());
    assert_eq!(slot.read().unwrap().unwrap(), attempt);
}
