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
            RetirePinManifest, SorafsRepairClaimV1, SorafsRepairFailV1, SorafsRepairTaskActionV1,
            SubmitSorafsRepairTask,
        },
    },
    permission::Permission,
    sorafs::{
        capacity::ProviderId,
        moderation_ledger::REPAIR_LEDGER_MIN_LEASE_MS_V1,
        pin_registry::{
            ChunkerProfileHandle, ManifestDigest, PinStatus, ProviderIngestFinalizedAnchorV1,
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
    ticket: &str,
    time_ms: u64,
) {
    let report = RepairReportV1 {
        version: REPAIR_REPORT_VERSION_V1,
        ticket_id: RepairTicketId(ticket.into()),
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
    let submit = SubmitSorafsRepairTask::new(
        *blake3::hash(ticket.as_bytes()).as_bytes(),
        norito::encode_canonical(&report).unwrap(),
    );
    let claim = ApplySorafsRepairTaskAction::new(
        ticket.into(),
        1,
        SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
            lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
            idempotency_key: "claim".into(),
        }),
    );
    let fail = ApplySorafsRepairTaskAction::new(
        ticket.into(),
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
        copy: None,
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
    certified_failure_at(wall_ms().unwrap(), expiring)
}

/// A failure that was certified three seconds before `now_ms`.
fn certified_failure_at(now_ms: u64, expiring: Option<ProviderId>) -> Fixture {
    // Exercise the last millisecond of a second. Crossing into the next second
    // would change the retention epoch when the peer rebuilds the manifest.
    let now = now_ms / 1_000 * 1_000 - 1;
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
    report_failure(
        &mut chain,
        lost,
        original.manifest_digest,
        TICKET,
        now - 3_000,
    );

    scope.network = chain.network_id();
    scope.manifest = *original.manifest_digest.as_bytes();
    scope.provider = *lost.as_bytes();
    policy.copies = [(scope.manifest, scope.provider)].into();
    policy.valid_from_unix_ms = now - 9_000;
    policy.valid_until_unix_ms = wall_ms().unwrap() + 600_000;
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

fn signed(worker: &Worker, scope: &Scope) -> Attempt {
    match worker.prepare(scope, TICKET.into()).unwrap() {
        Preparation::Signed(attempt) => attempt,
        Preparation::Refused(reason) => panic!("no recovery plan: {reason}"),
        Preparation::Skipped => panic!("the recovery cut moved"),
    }
}

fn grant(chain: &mut CertifiedTestChain, scope: &Scope, granted: bool) {
    grant_at(chain, scope, granted, wall_ms().unwrap());
}

fn grant_at(chain: &mut CertifiedTestChain, scope: &Scope, granted: bool, time_ms: u64) {
    let permission = Permission::from(CanIssueSorafsReplicationOrder);
    let instruction = if granted {
        Grant::account_permission(permission, scope.authority.clone()).into()
    } else {
        Revoke::account_permission(permission, scope.authority.clone()).into()
    };
    let (_, last_ms) = certified_tip(&chain.state().view()).unwrap();
    let signed = chain.sign(&key(5), [instruction], time_ms.max(last_ms));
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
    // A copy that cannot be replaced yet is reported with the cause, and only once.
    let Outcome::Refused {
        after: None,
        reason,
    } = worker.tick().unwrap()
    else {
        panic!("a lost copy waits without a report");
    };
    assert!(
        reason.contains("CanIssueSorafsReplicationOrder"),
        "{reason}"
    );
    assert_eq!(worker.copy, Some((scope.manifest, scope.provider)));
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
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
        Standing::Current(Outcome::Idle)
    );
    assert_eq!(
        worker
            .observe_replacement(&scope, &attempt, application, deadline + 1)
            .unwrap(),
        Standing::Current(Outcome::ReplicaOverdue(*id.as_bytes()))
    );
    assert_eq!(
        worker
            .observe_replacement(&scope, &attempt, application, deadline + 2)
            .unwrap(),
        Standing::Current(Outcome::Idle)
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
fn a_certified_rejection_never_counts_as_applied_and_permits_one_fresh_attempt() {
    let Fixture {
        mut worker,
        mut chain,
        scope,
        _dir,
        ..
    } = certified_failure();
    grant(&mut chain, &scope, true);
    let attempt = signed(&worker, &scope);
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
    worker.policy.interval_secs = 3_600;
    for reported in [Outcome::Ended(End::Rejected), Outcome::Idle] {
        assert_eq!(worker.tick().unwrap(), reported);
    }
    // Without the grant there is no fresh plan after the pause, so the chain does not grow.
    worker.policy.interval_secs = 0;
    assert!(matches!(
        worker.tick().unwrap(),
        Outcome::Refused {
            after: Some(End::Rejected),
            ..
        }
    ));
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    assert_eq!(Attempts::open(&worker.root, &scope).unwrap().count(), 1);
    worker.policy.interval_secs = 1;
    let rejected = |root: &PrivateDirectory| {
        let slot = Slot::open_under(root, &scope).unwrap();
        assert!(slot.dispatched(&attempt).unwrap());
        assert!(slot.application(&attempt).unwrap().is_none());
        assert_eq!(slot.read().unwrap().unwrap(), attempt);
    };
    rejected(&worker.root);

    grant(&mut chain, &scope, true);
    let next = retry(&mut worker, &scope);
    rejected(&worker.root);
    assert_eq!(next.ticket_id, attempt.ticket_id);
    assert_ne!(next.transaction, attempt.transaction);
    assert_eq!(chain.commit(vec![next.transaction]), [true]);
    assert_eq!(worker.tick().unwrap(), Outcome::Applied);
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    assert_eq!(Attempts::open(&worker.root, &scope).unwrap().count(), 2);
}

/// Wait out the first one-second pause and return the second attempt.
fn retry(worker: &mut Worker, scope: &Scope) -> Attempt {
    for _ in 0..100 {
        match worker.tick().unwrap() {
            Outcome::Submitted => {
                let attempts = Attempts::open(&worker.root, scope).unwrap();
                assert_eq!(attempts.count(), 2);
                assert!(
                    worker.notices.is_empty(),
                    "the same end of this attempt is news"
                );
                let attempt = attempts.current().read().unwrap().unwrap();
                assert!(attempts.current().dispatched(&attempt).unwrap());
                return attempt;
            }
            Outcome::Idle | Outcome::Ended(_) => std::thread::sleep(Duration::from_millis(50)),
            other => panic!("unexpected {other:?}"),
        }
    }
    panic!("no fresh attempt");
}

/// Sign the same order with a lifetime ending exactly at `last_ms`.
fn with_last_valid_ms(attempt: &Attempt, last_ms: u64) -> Attempt {
    const TTL_MS: u64 = 120_000;
    let signed = &attempt.transaction;
    let Executable::Instructions(instructions) = signed.instructions() else {
        panic!("native instruction");
    };
    let mut builder = TransactionBuilder::new(
        *signed.network_id().unwrap(),
        signed.authority().clone(),
        signed.fee_payment_intent().clone(),
    )
    .with_instructions(instructions.iter().cloned());
    builder.set_creation_time(Duration::from_millis(last_ms - TTL_MS));
    builder.set_ttl(Duration::from_millis(TTL_MS));
    let (issuer_key, ..) = super::tests::fixture();
    Attempt {
        transaction: builder.try_sign(issuer_key.private_key()).unwrap(),
        ..attempt.clone()
    }
}

#[test]
fn a_lost_submission_is_replaced_only_after_a_certified_block_outlives_it() {
    let Fixture {
        mut worker,
        mut chain,
        scope,
        _dir,
        ..
    } = certified_failure();
    grant(&mut chain, &scope, true);
    let planned = signed(&worker, &scope);
    let (_, tip_ms) = certified_tip(&chain.state().view()).unwrap();
    let lost = with_last_valid_ms(&planned, tip_ms);
    {
        // The marker became durable, then the process and its queue disappeared.
        let slot = Slot::open_under(&worker.root, &scope).unwrap();
        slot.store(&lost).unwrap();
        assert!(slot.mark_dispatch(&lost).unwrap());
    }
    // The local clock has passed the lifetime, but an equal block time proves nothing.
    std::thread::sleep(Duration::from_millis(2));
    assert!(wall_ms().unwrap() > tip_ms);
    for _ in 0..2 {
        assert_eq!(worker.tick().unwrap(), Outcome::Waiting);
    }
    assert_eq!(Attempts::open(&worker.root, &scope).unwrap().count(), 1);
    assert_eq!(worker.queue.queued_len(), 0);

    // The next block, whatever it carries, closes every later position to it.
    grant(&mut chain, &scope, false);
    assert!(matches!(
        worker.tick().unwrap(),
        Outcome::Refused {
            after: Some(End::Lapsed),
            ..
        }
    ));
    grant(&mut chain, &scope, true);
    let next = retry(&mut worker, &scope);
    let queued: Vec<_> = worker
        .queue
        .all_transactions(&chain.state().view())
        .map(|entry| entry.external().unwrap().clone())
        .collect();
    assert_eq!(queued, [next.transaction.clone()]);
    // Restart keeps the whole chain and never dispatches either attempt again.
    let policy = worker.policy.clone();
    drop(worker);
    let mut worker = open_issuer(&chain, policy);
    assert_eq!(worker.tick().unwrap(), Outcome::Waiting);
    assert_eq!(chain.commit(queued), [true]);
    assert_eq!(worker.tick().unwrap(), Outcome::Applied);
    assert_eq!(worker.queue.queued_len(), 0);
    let first = Slot::open_under(&worker.root, &scope).unwrap();
    assert_eq!(first.read().unwrap(), Some(lost));
}

#[test]
fn an_undispatched_attempt_can_lapse_on_the_local_clock() {
    let Fixture {
        mut worker,
        mut chain,
        scope,
        _dir,
        ..
    } = certified_failure();
    grant(&mut chain, &scope, true);
    let planned = signed(&worker, &scope);
    let (_, tip_ms) = certified_tip(&chain.state().view()).unwrap();
    let unsent = with_last_valid_ms(&planned, tip_ms);
    Slot::open_under(&worker.root, &scope)
        .unwrap()
        .store(&unsent)
        .unwrap();
    let next = retry(&mut worker, &scope);
    assert_ne!(next.transaction, unsent.transaction);
    let first = Slot::open_under(&worker.root, &scope).unwrap();
    assert!(!first.dispatched(&unsent).unwrap());
}

#[test]
fn an_expired_replacement_needs_a_new_failure_report_before_a_fresh_attempt() {
    const NEXT_TICKET: &str = "REP-SECOND-FINDING";
    // The whole ingest window of the first replacement lies in the past.
    let window_ms = 1_000
        * u64::from(
            iroha_data_model::sorafs::pin_registry::
                SORAFS_AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS_V1,
        );
    let start = wall_ms().unwrap() - window_ms - 120_000;
    let Fixture {
        mut worker,
        mut chain,
        scope,
        original,
        _dir,
        ..
    } = certified_failure_at(start, None);
    grant_at(&mut chain, &scope, true, start);
    let attempt = {
        let view = chain.state().view();
        let (tip, planned_ms) = certified_tip(&view).unwrap();
        let order = plan_automatic_replication_recovery(
            &view,
            &scope.authority,
            TICKET,
            (scope.manifest, scope.provider),
            worker.policy.valid_from_unix_ms,
            planned_ms,
            planned_ms / 1_000,
        )
        .unwrap();
        let (issuer_key, ..) = super::tests::fixture();
        Attempt {
            ticket_id: TICKET.into(),
            planned_at_unix_ms: planned_ms,
            height: tip.height,
            block_hash: tip.block_hash,
            transaction: chain.sign(&issuer_key, [order.into()], planned_ms),
        }
    };
    {
        let slot = Slot::open_under(&worker.root, &scope).unwrap();
        slot.store(&attempt).unwrap();
        assert!(slot.mark_dispatch(&attempt).unwrap());
    }
    assert_eq!(chain.commit(vec![attempt.transaction.clone()]), [true]);
    assert_eq!(worker.tick().unwrap(), Outcome::Applied);

    // The spare never completes, and the first block after the deadline expires its order.
    let id = ReplicationOrderId::new(ReplicationOrderV1::recovery_id(&scope.manifest, TICKET));
    let order = |chain: &CertifiedTestChain| {
        let view = chain.state().view();
        view.world().replication_orders().get(&id).unwrap().clone()
    };
    let deadline_ms = order(&chain).deadline_epoch * 1_000;
    assert_eq!(
        deadline_ms,
        attempt.planned_at_unix_ms / 1_000 * 1_000 + window_ms
    );
    let later = chain.sign(
        &key(5),
        [
            Grant::account_permission(Permission::from(CanIssueSorafsReplicationOrder), account(6))
                .into(),
        ],
        deadline_ms + 1_000,
    );
    assert_eq!(chain.commit_at(deadline_ms + 2_000, vec![later]), [true]);
    assert!(matches!(
        order(&chain).status,
        ReplicationOrderStatus::Expired(_)
    ));

    // The same report cannot justify a second order. The notice is not repeated at once.
    assert!(matches!(
        worker.tick().unwrap(),
        Outcome::Refused {
            after: Some(End::Expired),
            ..
        }
    ));
    for _ in 0..2 {
        assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    }
    assert_eq!(Attempts::open(&worker.root, &scope).unwrap().count(), 1);
    assert_eq!(worker.queue.queued_len(), 0);

    let lost = ProviderId::new(scope.provider);
    report_failure(
        &mut chain,
        lost,
        original.manifest_digest,
        NEXT_TICKET,
        deadline_ms + 6_000,
    );
    let next = retry(&mut worker, &scope);
    assert_eq!(next.ticket_id, NEXT_TICKET);
    assert_eq!(chain.commit(vec![next.transaction]), [true]);
    assert!((0..3).any(|_| worker.tick().unwrap() == Outcome::Applied));
}

#[test]
fn the_pause_doubles_and_an_operator_notice_returns_only_after_a_while() {
    let Fixture {
        mut worker,
        chain,
        scope,
        _dir,
        ..
    } = certified_failure();
    let attempt = |age_ms: u64| Attempt {
        ticket_id: TICKET.into(),
        planned_at_unix_ms: 1,
        height: 1,
        block_hash: [1; 32],
        transaction: chain.sign(&key(2), [], wall_ms().unwrap() - age_ms),
    };
    worker.policy.interval_secs = 10;
    for (attempts, pause_secs) in [
        (1, 10),
        (2, 20),
        (3, 40),
        (9, 2_560),
        (10, 3_600),
        (16, 3_600),
    ] {
        let due = |age_secs: u64| {
            worker
                .may_retry(&attempt(age_secs * 1_000), attempts)
                .unwrap()
        };
        assert!(
            !due(pause_secs - 2) && due(pause_secs),
            "attempt {attempts}"
        );
    }

    let copy = (scope.manifest, scope.provider);
    let refused = |reason: &str| Outcome::Refused {
        after: None,
        reason: reason.into(),
    };
    for outcome in [
        Outcome::Exhausted,
        refused("no spare"),
        Outcome::ReplicaOverdue([1; 32]),
        Outcome::Ended(End::Lapsed),
    ] {
        assert_eq!(worker.notify(&scope, outcome.clone()), outcome);
        assert_eq!(worker.notify(&scope, outcome.clone()), Outcome::Idle);
        let (_, reported) = worker.notices.get_mut(&copy).unwrap().last_mut().unwrap();
        *reported = reported.checked_sub(OPERATOR_NOTICE_INTERVAL).unwrap();
        // The pause after a lapsed attempt ends by itself.
        let repeated = if outcome == Outcome::Ended(End::Lapsed) {
            Outcome::Idle
        } else {
            outcome.clone()
        };
        assert_eq!(worker.notify(&scope, outcome), repeated);
    }

    // Tickets of one copy that are refused in turn do not repeat each other's notices.
    for reason in ["no spare", "used ticket"] {
        assert_eq!(worker.notify(&scope, refused(reason)), refused(reason));
    }
    for reason in ["no spare", "used ticket"] {
        assert_eq!(worker.notify(&scope, refused(reason)), Outcome::Idle);
    }
    for other in 0..2 * MAX_COPY_NOTICES {
        worker.notify(&scope, refused(&format!("reason {other}")));
    }
    assert_eq!(worker.notices[&copy].len(), MAX_COPY_NOTICES);
    // Once the copy moves on, the same refusal is news again.
    worker.notify(&scope, Outcome::Ended(End::Lapsed));
    assert_eq!(
        worker.notify(&scope, refused("no spare")),
        refused("no spare")
    );
}

#[test]
fn a_closed_window_is_reported_and_a_retired_pin_is_not() {
    let Fixture {
        mut worker,
        mut chain,
        scope,
        original,
        _dir,
        ..
    } = certified_failure();
    grant(&mut chain, &scope, true);
    let open_until = worker.policy.valid_until_unix_ms;
    worker.policy.valid_until_unix_ms = wall_ms().unwrap();
    assert!(matches!(
        worker.prepare(&scope, TICKET.into()).unwrap(),
        Preparation::Refused(reason) if reason.contains("authorization window")
    ));
    worker.policy.valid_until_unix_ms = open_until;
    signed(&worker, &scope);

    // The submitter cannot give a replicated payload up before its promised retention ends.
    let retire = RetirePinManifest {
        digest: original.manifest_digest,
        reason: None,
    };
    let (_, tip_ms) = certified_tip(&chain.state().view()).unwrap();
    let early = chain.sign(
        &key(2),
        [retire.clone().into()],
        wall_ms().unwrap().max(tip_ms),
    );
    assert_eq!(chain.commit(vec![early]), [false]);
    signed(&worker, &scope);

    // Block-start maintenance retires the pin before the signed instruction runs.
    // A repeat retirement must match its reason and epoch to be idempotent.
    let retention_ms = {
        let view = chain.state().view();
        let pin = view
            .world()
            .pin_manifests()
            .get(&original.manifest_digest)
            .unwrap();
        pin.policy.retention_epoch * 1_000
    };
    let retire = RetirePinManifest {
        reason: Some("consensus retention expired".to_owned()),
        ..retire
    };
    let retired = chain.sign(&key(2), [retire.into()], retention_ms);
    assert_eq!(chain.commit(vec![retired]), [true]);
    {
        let view = chain.state().view();
        let pin = view
            .world()
            .pin_manifests()
            .get(&original.manifest_digest)
            .unwrap();
        assert_eq!(pin.status, PinStatus::Retired(retention_ms / 1_000));
        assert_eq!(
            pin.retirement_reason.as_deref(),
            Some("consensus retention expired")
        );
    }
    assert!(matches!(
        worker.prepare(&scope, TICKET.into()).unwrap(),
        Preparation::Skipped
    ));
    assert_eq!(worker.tick().unwrap(), Outcome::Waiting);
    assert!(worker.notices.is_empty());
}

#[test]
fn a_copy_whose_attempts_are_used_up_is_reported_and_signed_no_more() {
    let Fixture {
        mut worker,
        mut chain,
        scope,
        _dir,
        ..
    } = certified_failure();
    grant(&mut chain, &scope, true);
    let planned = signed(&worker, &scope);
    let (_, tip_ms) = certified_tip(&chain.state().view()).unwrap();
    let unsent = with_last_valid_ms(&planned, tip_ms);
    let mut attempts = Attempts::open(&worker.root, &scope).unwrap();
    attempts.current().store(&unsent).unwrap();
    while !attempts.exhausted() {
        attempts
            .succeed(&worker.root)
            .unwrap()
            .store(&unsent)
            .unwrap();
    }
    let used = attempts.count();
    drop(attempts);
    assert_eq!(worker.tick().unwrap(), Outcome::Exhausted);
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    assert_eq!(worker.queue.queued_len(), 0);
    assert_eq!(Attempts::open(&worker.root, &scope).unwrap().count(), used);

    // An operator then replaces the copy by hand. That ends the notices.
    let (order, tip_ms) = {
        let view = chain.state().view();
        let (_, tip_ms) = certified_tip(&view).unwrap();
        let order = plan_automatic_replication_recovery(
            &view,
            &scope.authority,
            TICKET,
            (scope.manifest, scope.provider),
            worker.policy.valid_from_unix_ms,
            tip_ms,
            tip_ms / 1_000,
        )
        .unwrap();
        (order, tip_ms)
    };
    let (issuer_key, ..) = super::tests::fixture();
    let manual = chain.sign(&issuer_key, [order.into()], wall_ms().unwrap().max(tip_ms));
    assert_eq!(chain.commit(vec![manual]), [true]);
    worker.notices.clear();
    assert_eq!(worker.tick().unwrap(), Outcome::Idle);
    assert!(worker.notices.is_empty());
}
