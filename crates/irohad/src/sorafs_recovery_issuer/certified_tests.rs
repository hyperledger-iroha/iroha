//! Daemon-to-Core exercise with local three-of-four certificates. Provider capacity is
//! seeded. Genesis admissions, paid pin, original completions, grants, repair, replacement
//! order and spare completion use signed instructions.
//! The native client fetches real Norito frames from a loopback fixture into local storage.
//! This checks routing before advert filtering. It does not start Torii's HTTP server,
//! run a scheduled worker pool or qualify a replicated network.

use super::*;
mod loopback;
mod native;
use iroha_config::parameters::actual::Governance;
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
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    domain::Domain,
    isi::{
        Grant, Revoke,
        sorafs::{
            ApplySorafsRepairTaskAction, CompleteReplicationOrder, RegisterPinManifest,
            SorafsRepairClaimV1, SorafsRepairFailV1, SorafsRepairTaskActionV1,
            SubmitSorafsRepairTask,
        },
    },
    permission::Permission,
    sorafs::{
        capacity::ProviderId,
        moderation_ledger::REPAIR_LEDGER_MIN_LEASE_MS_V1,
        pin_registry::{
            ChunkerProfileHandle, ManifestDigest, ProviderIngestFinalizedAnchorV1,
            ReplicationOrderId, ReplicationOrderRecord, ReplicationOrderStatus, StorageClass,
            derive_sorafs_auto_replication_order_id_v1,
        },
    },
};
use iroha_executor_data_model::permission::sorafs::CanIssueSorafsReplicationOrder;
use iroha_fs::PublishMode;
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::{NumericSpec, Quantity};
use sorafs_manifest::repair::{
    REPAIR_EVIDENCE_VERSION_V1, REPAIR_REPORT_VERSION_V1, RepairCauseV1, RepairEvidenceV1,
    RepairManualCauseV1, RepairReportV1, RepairTicketId,
};
use zeroize::Zeroizing;

const TICKET: &str = "REP-AUTOMATIC";

fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
}

fn account(seed: u8) -> AccountId {
    AccountId::new(key(seed).public_key().clone())
}

fn register_and_complete_placement(
    chain: &mut CertifiedTestChain,
    time_ms: u64,
) -> (ProviderId, ProviderId, ReplicationOrderRecord) {
    let epoch = time_ms / 1_000;
    let (manifest, _) = loopback::material(epoch);
    let digest = ManifestDigest::from_manifest(&manifest).unwrap();
    let id = derive_sorafs_auto_replication_order_id_v1(&digest);
    let chunker = ChunkerProfileHandle {
        profile_id: manifest.chunking.profile_id.0,
        namespace: manifest.chunking.namespace.clone(),
        name: manifest.chunking.name.clone(),
        semver: manifest.chunking.semver.clone(),
        multihash_code: manifest.chunking.multihash_code,
    };
    // The spare has native admission but offers capacity only after placement.
    // Only Core selects the original pair and creates the pin and order indexes.
    let offer_capacity = |chain: &CertifiedTestChain, at_ms: u64, seeds: &[u8]| {
        chain.setup_world_at(at_ms, |tx| {
            for &seed in seeds {
                let providers = seed_eligible_auto_replication_providers_for_test(
                    tx,
                    &account(seed),
                    1,
                    StorageClass::Hot,
                    &chunker,
                    (at_ms / 1_000, 100_000),
                    1,
                )
                .unwrap();
                assert_eq!(providers, [native::provider(seed)]);
            }
        });
    };
    offer_capacity(chain, time_ms, &[2, 3]);
    let register = RegisterPinManifest::new(manifest.encode().unwrap(), None, None);
    // A proposal must be at least one millisecond later than every transaction.
    let signed = chain.sign(&key(2), [register.into()], time_ms - 1);
    assert_eq!(chain.commit_at(time_ms, vec![signed]), [true]);

    let anchor = ProviderIngestFinalizedAnchorV1 {
        height: chain.height(),
        block_hash: *chain.committed(chain.height()).block_hash().as_ref(),
    };
    let completed_ms = time_ms + 2_000;
    let completions = {
        let view = chain.state().view();
        let pin = view.world().pin_manifests().get(&digest).unwrap();
        let payment = pin.pin_fee_payment.as_ref().expect("paid public pin");
        assert_eq!(payment.paid_by, account(2));
        assert_eq!(payment.treasury_account_id, account(6));
        assert!(payment.amount > Quantity::zero());
        let treasury = AssetId::new(
            payment.fee_asset_id.clone(),
            payment.treasury_account_id.clone(),
        );
        assert_eq!(
            view.world().assets().get(&treasury).unwrap().as_ref(),
            &payment.amount
        );

        let order = view.world().replication_orders().get(&id).unwrap();
        assert_eq!(order.issued_epoch, epoch);
        assert_eq!(order.status, ReplicationOrderStatus::Pending);
        assert!(order.provider_completions.is_empty());
        [2, 3].map(|seed| {
            let provider = native::provider(seed);
            let authority = view
                .world()
                .provider_ingest_completion_authorities()
                .get(&provider)
                .unwrap()
                .clone();
            let completion = CompleteReplicationOrder::new(
                id,
                provider,
                completed_ms / 1_000,
                authority,
                order.assignment_revision,
                anchor,
            );
            chain.sign(&key(seed), [completion.into()], completed_ms - 1)
        })
    };
    offer_capacity(chain, completed_ms, &[4]);
    assert_eq!(
        chain.commit_at(completed_ms, completions.into()),
        [true, true]
    );
    let view = chain.state().view();
    let original = view.world().replication_orders().get(&id).unwrap();
    assert_eq!(
        original.status,
        ReplicationOrderStatus::Completed(completed_ms / 1_000)
    );
    assert_eq!(original.provider_completions.len(), 2);
    (native::provider(2), native::provider(4), original.clone())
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
    drop(root);
    open_issuer(chain, policy)
}

fn open_issuer(chain: &CertifiedTestChain, policy: Policy) -> Worker {
    validate_policy(&policy).unwrap();
    Worker {
        root: PrivateDirectory::open(&policy.journal_dir).unwrap(),
        policy,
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
    // Exercise the last millisecond of a second. Crossing into the next second
    // would change the retention epoch when the peer rebuilds the manifest.
    let now = wall_ms().unwrap() / 1_000 * 1_000 - 1;
    let (issuer_key, mut scope, mut policy) = super::tests::fixture();
    let domain = DomainId::parse_fully_qualified("app.recovery-test").unwrap();
    let fee_asset =
        AssetDefinitionId::derive_from_components(domain.clone(), "pin_fee".parse().unwrap());
    let definition = AssetDefinition::new(
        fee_asset.clone(),
        "Recovery pin fee",
        NumericSpec::fractional(9),
        AssetBalancePolicy::Global,
        Some(domain.clone()),
    )
    .build(&scope.authority);
    let world = World::with_assets(
        [Domain::new(domain).build(&scope.authority)],
        [
            scope.authority.clone(),
            account(2),
            account(3),
            account(4),
            account(5),
            account(6),
        ]
        .map(|id| Account::new(id).build(&scope.authority)),
        [definition],
        [Asset::new(
            AssetId::new(fee_asset.clone(), account(2)),
            Quantity::from(1_000_000_u32),
        )],
        [],
    );
    activate_additions_for_testing(&world, "iroha.sorafs.reliability.v1").unwrap();
    let mut config = TestChainConfig::new(world, now - 9_000);
    config.governance = Some(Governance {
        sorafs_pin_fee_asset_id: fee_asset,
        sorafs_pin_fee_treasury_account: account(6),
        ..Default::default()
    });
    native::install_admissions(&mut config, expiring);
    let mut chain = CertifiedTestChain::start(config)
        .map_err(|error| error.error)
        .unwrap();
    let (lost, spare, original) = register_and_complete_placement(&mut chain, now - 7_000);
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

    // An empty new queue cannot confer another dispatch right. The first
    // submission can still reach execution after the original worker exits.
    let policy = worker.policy.clone();
    drop(worker);
    let mut worker = open_issuer(&chain, policy.clone());
    assert_eq!(worker.tick().unwrap(), Outcome::Waiting);
    assert_eq!(worker.queue.queued_len(), 0);
    drop(worker);
    assert_eq!(chain.commit(queued), [true]);
    let mut worker = open_issuer(&chain, policy.clone());
    assert_eq!(worker.tick().unwrap(), Outcome::Applied);
    assert_eq!(worker.queue.queued_len(), 0);
    drop(worker);
    let mut worker = open_issuer(&chain, policy);
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    let slot = Slot::open_under(&worker.root, &scope).unwrap();
    let application = slot.application(&attempt).unwrap().unwrap();
    assert_eq!(worker.queue.queued_len(), 0);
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
    let same_order = IssueReplicationOrder::new(
        id,
        replacement.canonical_order.clone(),
        replacement.issued_epoch,
        deadline,
    );
    drop(view);
    // A valid signature over the exact order cannot replace its recorded issuer.
    let other_scope = Scope {
        authority: account(2),
        ..scope.clone()
    };
    let other_attempt = Attempt {
        transaction: chain.sign(&key(2), [same_order.into()], attempt.planned_at_unix_ms),
        ..attempt.clone()
    };
    assert_eq!(
        worker
            .observe_replacement(&other_scope, &other_attempt, application, deadline)
            .unwrap_err()
            .to_string(),
        "unbound recovery record"
    );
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
    assert_eq!(worker.queue.queued_len(), 0);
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
