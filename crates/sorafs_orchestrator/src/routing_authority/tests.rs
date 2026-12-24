//! Tests of the certified routing authority and its cache.
use super::*;
use iroha_data_model::{
    account::AccountId,
    sorafs::{
        capacity::ProviderId,
        pin_registry::{
            ChunkerProfileHandle, PinPolicy, ProviderIngestCompletionAuthorityV1,
            ProviderIngestCompletionSignerPolicyV1, ProviderIngestFinalizedAnchorV1,
            ReplicationOrderCompletionRecord, StorageClass,
        },
    },
};
use iroha_model_base::metadata::Metadata;
use sorafs_manifest::capacity::{
    REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1, ReplicationOrderSlaV1,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering as AtomicUsizeOrdering},
    },
    time::Duration,
};
fn finalized_identity(height: u64, seed: u8) -> FinalizedStateIdentityV1 {
    let mut hash = [seed.max(1); 32];
    hash[31] |= 1;
    FinalizedStateIdentityV1::new(height, Some(hash)).expect("valid finalized identity")
}
fn fixture_account() -> AccountId {
    AccountId::new(
        "ed0120BDF918243253B1E731FA096194C8928DA37C4D3226F97EEBD18CF5523D758D6C"
            .parse()
            .expect("fixture public key"),
    )
}
fn sample_cid(seed: u8) -> ManifestRootCid {
    ManifestRootCid::from_blake3_digest([seed.max(1); 32]).expect("canonical root CID")
}
fn sample_digest(seed: u8) -> ManifestDigest {
    ManifestDigest::new([seed.max(1); 32])
}
fn sample_chunker() -> ChunkerProfileHandle {
    ChunkerProfileHandle {
        profile_id: 1,
        namespace: "sorafs".to_owned(),
        name: "sf1".to_owned(),
        semver: "1.0.0".to_owned(),
        multihash_code: 0x1f,
    }
}
fn sample_manifest(seed: u8, status: PinStatus) -> (ManifestDigest, PinManifestRecord) {
    let digest = sample_digest(seed);
    let mut record = PinManifestRecord::new(
        digest,
        sample_cid(seed.wrapping_add(1)),
        sample_chunker(),
        [seed.wrapping_add(2).max(1); 32],
        [seed.wrapping_add(3).max(1); 32],
        1,
        PinPolicy {
            min_replicas: 1,
            storage_class: StorageClass::Hot,
            retention_epoch: 1_000,
        },
        fixture_account(),
        1,
        None,
        None,
        Metadata::default(),
    );
    match status {
        PinStatus::Pending => {}
        PinStatus::Approved(epoch) => record.approve(epoch, None),
        PinStatus::Retired(epoch) => record.retire(epoch, None),
    }
    (digest, record)
}
fn sample_order(
    seed: u8,
    manifest: &(ManifestDigest, PinManifestRecord),
    providers: &[[u8; 32]],
    status: ReplicationOrderStatus,
) -> (ReplicationOrderId, ReplicationOrderRecord) {
    let order_id = ReplicationOrderId::new([seed.max(1); 32]);
    let mut canonical_providers = providers.to_vec();
    canonical_providers.sort_unstable();
    canonical_providers.dedup();
    let assignments = canonical_providers
        .iter()
        .copied()
        .map(|provider_id| ReplicationAssignmentV1 {
            provider_id,
            slice_gib: 1,
            lane: None,
        })
        .collect::<Vec<_>>();
    let payload = ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id: *order_id.as_bytes(),
        manifest_cid: manifest.1.root_cid.as_bytes().to_vec(),
        manifest_digest: *manifest.0.as_bytes(),
        chunking_profile: manifest.1.chunker.to_handle(),
        target_replicas: u16::try_from(canonical_providers.len()).expect("bounded provider count"),
        assignments,
        issued_at: 5,
        deadline_at: 20,
        sla: ReplicationOrderSlaV1 {
            ingest_deadline_secs: 15,
            min_availability_percent_milli: 99_000,
            min_por_success_percent_milli: 98_000,
        },
        metadata: Vec::new(),
    };
    payload.validate().expect("valid test replication order");
    let issued_by = fixture_account();
    let signer_key =
        iroha_crypto::KeyPair::try_from_seed(vec![0xd3; 32], iroha_crypto::Algorithm::Ed25519)
            .expect("dedicated completion key");
    let completion_signer = AccountId::new(signer_key.public_key().clone());
    assert_ne!(issued_by, completion_signer);
    let provider_completions = match status {
        ReplicationOrderStatus::Completed(completion_epoch) => canonical_providers
            .iter()
            .copied()
            .map(|provider_id| ReplicationOrderCompletionRecord {
                provider_id: ProviderId::new(provider_id),
                completed_by: completion_signer.clone(),
                completion_epoch,
                assignment_revision: 1,
                completion_authority: ProviderIngestCompletionAuthorityV1::new(
                    issued_by.clone(),
                    completion_signer.clone(),
                    ProviderIngestCompletionSignerPolicyV1 {
                        policy_id: [0xA1; 32],
                        revision: 1,
                        predecessor_digest: None,
                        policy_digest: [0xA2; 32],
                    },
                ),
                finalized_anchor: ProviderIngestFinalizedAnchorV1 {
                    height: completion_epoch,
                    block_hash: [0xA3; 32],
                },
            })
            .collect(),
        ReplicationOrderStatus::Pending
        | ReplicationOrderStatus::Expired(_)
        | ReplicationOrderStatus::Cancelled(_) => Vec::new(),
    };
    let record = ReplicationOrderRecord {
        order_id,
        manifest_digest: manifest.0,
        manifest_root_cid: manifest.1.root_cid,
        musubi_archive: None,
        issued_by,
        issued_epoch: 5,
        deadline_epoch: 20,
        canonical_order: norito::to_bytes(&payload).expect("encode replication order"),
        assignment_revision: 1,
        provider_completions,
        status,
    };
    (order_id, record)
}
include!("recovery_tests.rs");

type LossRule =
    dyn Fn(&ReplicationOrderV1) -> Result<[u8; 32], RoutingAuthorityError> + Send + Sync;

/// An in-memory certified view that counts what a lookup reads.
#[derive(Clone)]
struct TestLedger {
    identity: FinalizedStateIdentityV1,
    epoch: u64,
    pins: BTreeMap<ManifestDigest, PinManifestRecord>,
    orders: BTreeMap<ReplicationOrderId, ReplicationOrderRecord>,
    /// Block hash that every anchor names, and the heights where history differs from it.
    history: BTreeMap<u64, Option<[u8; 32]>>,
    lost: Arc<LossRule>,
    scans: Arc<AtomicUsize>,
    order_reads: Arc<AtomicUsize>,
    delay: Duration,
}
impl TestLedger {
    fn new<'a>(
        identity: FinalizedStateIdentityV1,
        pins: impl IntoIterator<Item = &'a TestPin>,
        orders: impl IntoIterator<Item = &'a TestOrder>,
    ) -> Self {
        Self {
            identity,
            epoch: 30,
            pins: pins.into_iter().cloned().collect(),
            orders: orders.into_iter().cloned().collect(),
            history: BTreeMap::new(),
            lost: Arc::new(|_| Err(RoutingAuthorityError::Corrupt)),
            scans: Arc::default(),
            order_reads: Arc::default(),
            delay: Duration::ZERO,
        }
    }
    fn open(self) -> RoutingView<Self> {
        RoutingAuthorityCache::default()
            .open(|| self)
            .0
            .expect("index")
    }
    /// Answer every possible lookup. Any refused pin fails the whole projection, so each test
    /// that expects `Corrupt` proves that the pin under test granted nothing.
    fn project(self) -> Result<Projection, RoutingAuthorityError> {
        let view = self.open();
        let mut projection = Projection::default();
        for pin in view.ledger.pins.values() {
            let grants = view.providers_for_content(&pin.root_cid)?;
            if grants.refused_pins > 0 {
                return Err(RoutingAuthorityError::Corrupt);
            }
            if !grants.providers.is_empty() {
                projection.by_content.insert(pin.root_cid, grants.providers);
            }
        }
        for order in view.ledger.orders.values() {
            for completion in &order.provider_completions {
                let provider = *completion.provider_id.as_bytes();
                if let Some(until) = view.provider_retention(&provider)? {
                    projection.all_providers.insert(provider, until);
                }
            }
        }
        Ok(projection)
    }
}
impl RoutingLedger for TestLedger {
    fn certified_cut(&self) -> Result<(FinalizedStateIdentityV1, u64), RoutingAuthorityError> {
        Ok((self.identity, self.epoch))
    }
    fn pins(&self) -> impl Iterator<Item = (&ManifestDigest, &PinManifestRecord)> {
        self.scans.fetch_add(1, AtomicUsizeOrdering::SeqCst);
        std::thread::sleep(self.delay);
        self.pins.iter()
    }
    fn orders(&self) -> impl Iterator<Item = (&ReplicationOrderId, &ReplicationOrderRecord)> {
        self.orders.iter()
    }
    fn pin(&self, digest: &ManifestDigest) -> Option<&PinManifestRecord> {
        self.pins.get(digest)
    }
    fn order(&self, id: &ReplicationOrderId) -> Option<&ReplicationOrderRecord> {
        self.order_reads.fetch_add(1, AtomicUsizeOrdering::SeqCst);
        self.orders.get(id)
    }
    fn block_hash_at(&self, height: u64) -> Option<[u8; 32]> {
        self.history
            .get(&height)
            .copied()
            .unwrap_or(Some([0xA3; 32]))
    }
    fn resolve_loss(
        &self,
        pin: &PinManifestRecord,
        order: &ReplicationOrderRecord,
    ) -> Result<[u8; 32], RoutingAuthorityError> {
        assert_eq!(pin.digest, order.manifest_digest);
        (self.lost)(&decode_canonical_order(order)?)
    }
}
/// Every answer of one view.
#[derive(Debug, Default, PartialEq, Eq)]
struct Projection {
    by_content: BTreeMap<ManifestRootCid, BTreeMap<[u8; 32], u64>>,
    all_providers: BTreeMap<[u8; 32], u64>,
}
impl Projection {
    fn providers_for_content(&self, content: &ManifestRootCid) -> Option<&BTreeMap<[u8; 32], u64>> {
        self.by_content.get(content)
    }
    fn all_providers(&self) -> &BTreeMap<[u8; 32], u64> {
        &self.all_providers
    }
}
fn build_test_projection(
    identity: FinalizedStateIdentityV1,
    manifests: &[TestPin],
    orders: &[TestOrder],
) -> Result<Projection, RoutingAuthorityError> {
    TestLedger::new(identity, manifests, orders).project()
}
fn empty_ledger(identity: FinalizedStateIdentityV1, scans: &Arc<AtomicUsize>) -> TestLedger {
    TestLedger {
        scans: Arc::clone(scans),
        ..TestLedger::new(identity, [], [])
    }
}

#[test]
fn a_panicked_rebuild_neither_disables_nor_forgets_the_cache() {
    struct PanickingLedger(TestLedger);
    impl RoutingLedger for PanickingLedger {
        fn certified_cut(&self) -> Result<(FinalizedStateIdentityV1, u64), RoutingAuthorityError> {
            self.0.certified_cut()
        }
        fn pins(&self) -> impl Iterator<Item = (&ManifestDigest, &PinManifestRecord)> {
            assert!(self.0.pins.len() > 1, "injected rebuild panic");
            self.0.pins()
        }
        fn orders(&self) -> impl Iterator<Item = (&ReplicationOrderId, &ReplicationOrderRecord)> {
            self.0.orders()
        }
        fn pin(&self, digest: &ManifestDigest) -> Option<&PinManifestRecord> {
            self.0.pin(digest)
        }
        fn order(&self, id: &ReplicationOrderId) -> Option<&ReplicationOrderRecord> {
            self.0.order(id)
        }
        fn block_hash_at(&self, height: u64) -> Option<[u8; 32]> {
            self.0.block_hash_at(height)
        }
        fn resolve_loss(
            &self,
            pin: &PinManifestRecord,
            order: &ReplicationOrderRecord,
        ) -> Result<[u8; 32], RoutingAuthorityError> {
            self.0.resolve_loss(pin, order)
        }
    }
    let cache = RoutingAuthorityCache::default();
    let scans = Arc::new(AtomicUsize::new(0));
    let ledger = |height, hash| empty_ledger(finalized_identity(height, hash), &scans);
    let first = cache.open(|| ledger(10, 1)).0.unwrap();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = cache.open(|| PanickingLedger(ledger(11, 2)));
    }))
    .expect_err("the rebuild panics");

    // The older complete entry still serves its own block and still refuses a fork of it.
    let (cached, outcome) = cache.open(|| ledger(10, 1));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::Hit);
    assert!(Arc::ptr_eq(&first.index, &cached.unwrap().index));
    assert_eq!(
        cache.open(|| ledger(10, 9)).1,
        RoutingAuthorityCacheOutcome::ForkRejected
    );
    let (rebuilt, outcome) = cache.open(|| ledger(11, 2));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::Rebuild);
    assert!(rebuilt.is_ok());
    assert_eq!(scans.load(AtomicUsizeOrdering::SeqCst), 2);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_callers_share_one_rebuild() {
    let cache = Arc::new(RoutingAuthorityCache::default());
    let scans = Arc::new(AtomicUsize::new(0));
    let ledger = TestLedger {
        delay: Duration::from_millis(20),
        ..empty_ledger(finalized_identity(10, 1), &scans)
    };
    let barrier = Arc::new(tokio::sync::Barrier::new(16));
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let cache = Arc::clone(&cache);
        let ledger = ledger.clone();
        let barrier = Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            tokio::task::spawn_blocking(move || {
                let (view, outcome) = cache.open(|| ledger);
                (view.expect("cached index").index, outcome)
            })
            .await
            .unwrap()
        }));
    }
    let mut first = None;
    let mut rebuilds = 0;
    for task in tasks {
        let (index, outcome) = task.await.expect("cache task");
        assert!(Arc::ptr_eq(
            first.get_or_insert_with(|| Arc::clone(&index)),
            &index
        ));
        rebuilds += usize::from(outcome == RoutingAuthorityCacheOutcome::Rebuild);
    }
    assert_eq!(scans.load(AtomicUsizeOrdering::SeqCst), 1);
    assert_eq!(rebuilds, 1);
    assert_eq!(
        cache.metrics(),
        RoutingAuthorityCacheMetrics {
            hits: 15,
            rebuilds: 1,
            ..RoutingAuthorityCacheMetrics::default()
        }
    );
}
#[test]
fn certifying_one_view_does_not_hold_up_the_other_lookups() {
    let cache = Arc::new(RoutingAuthorityCache::default());
    let scans = Arc::new(AtomicUsize::new(0));
    let ledger = empty_ledger(finalized_identity(10, 1), &scans);
    cache.open(|| ledger.clone()).0.expect("initial index");
    let (answered, answer) = std::sync::mpsc::channel();
    // While this lookup still reads its certificate from disk, another one is answered.
    let (view, outcome) = cache.open(|| {
        let (other_cache, other_ledger) = (Arc::clone(&cache), ledger.clone());
        std::thread::spawn(move || answered.send(other_cache.open(|| other_ledger).1));
        assert_eq!(
            answer.recv_timeout(Duration::from_secs(30)),
            Ok(RoutingAuthorityCacheOutcome::Hit)
        );
        ledger.clone()
    });
    assert!(view.is_ok());
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::Hit);
    assert_eq!(scans.load(AtomicUsizeOrdering::SeqCst), 1);
}
#[test]
fn stale_and_fork_identities_fail_without_evicting() {
    let cache = RoutingAuthorityCache::default();
    let scans = Arc::new(AtomicUsize::new(0));
    let current = finalized_identity(10, 1);
    let (original, outcome) = cache.open(|| empty_ledger(current, &scans));
    let original = original.expect("initial index");
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::Rebuild);
    let (stale, outcome) = cache.open(|| empty_ledger(finalized_identity(9, 2), &scans));
    assert!(matches!(
        stale,
        Err(RoutingAuthorityError::StaleFinalizedIdentity)
    ));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::StaleRejected);
    let (fork, outcome) = cache.open(|| empty_ledger(finalized_identity(10, 3), &scans));
    assert!(matches!(fork, Err(RoutingAuthorityError::FinalizedFork)));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::ForkRejected);
    let (cached, outcome) = cache.open(|| empty_ledger(current, &scans));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::Hit);
    assert!(Arc::ptr_eq(
        &original.index,
        &cached.expect("original remains cached").index
    ));
    assert_eq!(scans.load(AtomicUsizeOrdering::SeqCst), 1);
    assert_eq!(
        cache.metrics(),
        RoutingAuthorityCacheMetrics {
            hits: 1,
            rebuilds: 1,
            stale_rejections: 1,
            fork_rejections: 1,
            ..RoutingAuthorityCacheMetrics::default()
        }
    );
}
#[test]
fn newer_identity_rebuilds_and_evicts_atomically() {
    let cache = RoutingAuthorityCache::default();
    let scans = Arc::new(AtomicUsize::new(0));
    let first = finalized_identity(10, 1);
    let second = finalized_identity(11, 2);
    cache
        .open(|| empty_ledger(first, &scans))
        .0
        .expect("first index");
    let (view, outcome) = cache.open(|| empty_ledger(second, &scans));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::Rebuild);
    assert_eq!(view.expect("new index").identity(), second);
    assert_eq!(scans.load(AtomicUsizeOrdering::SeqCst), 2);
    assert_eq!(
        cache.metrics(),
        RoutingAuthorityCacheMetrics {
            rebuilds: 2,
            evictions: 1,
            ..RoutingAuthorityCacheMetrics::default()
        }
    );
}
#[test]
fn newer_failure_replaces_success_without_local_fallback() {
    let cache = RoutingAuthorityCache::default();
    let scans = Arc::new(AtomicUsize::new(0));
    let first = finalized_identity(10, 1);
    let failed = finalized_identity(11, 2);
    let oversized = || TestLedger {
        scans: Arc::clone(&scans),
        ..TestLedger::new(failed, &[sample_manifest(1, PinStatus::Approved(3))], [])
    };
    cache
        .open(|| empty_ledger(first, &scans))
        .0
        .expect("first index");
    let (result, outcome) = cache.open_bounded(oversized, 0);
    assert!(matches!(
        result,
        Err(RoutingAuthorityError::CapacityExceeded)
    ));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::RebuildFailure);
    let (stale, outcome) = cache.open(|| empty_ledger(first, &scans));
    assert!(matches!(
        stale,
        Err(RoutingAuthorityError::StaleFinalizedIdentity)
    ));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::StaleRejected);
    let (cached_failure, outcome) = cache.open_bounded(oversized, 0);
    assert!(matches!(
        cached_failure,
        Err(RoutingAuthorityError::CapacityExceeded)
    ));
    assert_eq!(outcome, RoutingAuthorityCacheOutcome::Hit);
    assert_eq!(scans.load(AtomicUsizeOrdering::SeqCst), 2);
}
#[test]
fn ledger_iteration_order_does_not_change_the_index() {
    let identity = finalized_identity(10, 7);
    let first_manifest = sample_manifest(1, PinStatus::Approved(3));
    let second_manifest = sample_manifest(2, PinStatus::Approved(3));
    let first_order = sample_order(
        11,
        &first_manifest,
        &[[0x42; 32], [0x41; 32]],
        ReplicationOrderStatus::Completed(8),
    );
    let second_order = sample_order(
        12,
        &second_manifest,
        &[[0x43; 32]],
        ReplicationOrderStatus::Completed(8),
    );
    // The index must not depend on the order in which the registry is scanned.
    struct Reversed(TestLedger);
    impl RoutingLedger for Reversed {
        fn certified_cut(&self) -> Result<(FinalizedStateIdentityV1, u64), RoutingAuthorityError> {
            self.0.certified_cut()
        }
        fn pins(&self) -> impl Iterator<Item = (&ManifestDigest, &PinManifestRecord)> {
            self.0.pins.iter().rev()
        }
        fn orders(&self) -> impl Iterator<Item = (&ReplicationOrderId, &ReplicationOrderRecord)> {
            self.0.orders.iter().rev()
        }
        fn pin(&self, digest: &ManifestDigest) -> Option<&PinManifestRecord> {
            self.0.pin(digest)
        }
        fn order(&self, id: &ReplicationOrderId) -> Option<&ReplicationOrderRecord> {
            self.0.order(id)
        }
        fn block_hash_at(&self, height: u64) -> Option<[u8; 32]> {
            self.0.block_hash_at(height)
        }
        fn resolve_loss(
            &self,
            pin: &PinManifestRecord,
            order: &ReplicationOrderRecord,
        ) -> Result<[u8; 32], RoutingAuthorityError> {
            self.0.resolve_loss(pin, order)
        }
    }
    let ledger = TestLedger::new(
        identity,
        &[first_manifest, second_manifest],
        &[first_order, second_order],
    );
    let build = |max_rows| RoutingIndex::build(&ledger, identity, 30, max_rows);
    let index = build(MAX_INDEX_ROWS).unwrap();
    assert_eq!(
        RoutingIndex::build(&Reversed(ledger.clone()), identity, 30, MAX_INDEX_ROWS).unwrap(),
        index
    );
    // Two orders, two contents and three copies.
    assert_eq!(build(7).unwrap(), index);
    assert_eq!(build(6), Err(RoutingAuthorityError::CapacityExceeded));
}
#[test]
fn only_approved_manifests_with_completed_orders_grant_authority() {
    let identity = finalized_identity(10, 8);
    let provider = [0x44; 32];
    let approved = sample_manifest(1, PinStatus::Approved(3));
    let completed = sample_order(
        7,
        &approved,
        &[provider],
        ReplicationOrderStatus::Completed(8),
    );
    let projection = build_test_projection(identity, std::slice::from_ref(&approved), &[completed])
        .expect("projection");
    assert_eq!(
        projection.providers_for_content(&approved.1.root_cid),
        Some(&BTreeMap::from([(provider, 1_000)]))
    );
    for status in [
        ReplicationOrderStatus::Pending,
        ReplicationOrderStatus::Expired(21),
    ] {
        let order = sample_order(8, &approved, &[provider], status);
        assert!(
            build_test_projection(identity, std::slice::from_ref(&approved), &[order])
                .expect("inactive order projection")
                .all_providers()
                .is_empty()
        );
    }
    let cancelled = sample_order(
        8,
        &approved,
        &[provider],
        ReplicationOrderStatus::Cancelled(9),
    );
    // An approved pin cannot have a cancelled order: it grants nothing, also beside a good one.
    let good = sample_order(
        7,
        &approved,
        &[provider],
        ReplicationOrderStatus::Completed(8),
    );
    assert!(
        build_test_projection(
            identity,
            std::slice::from_ref(&approved),
            std::slice::from_ref(&cancelled)
        )
        .unwrap()
        .all_providers()
        .is_empty()
    );
    assert_eq!(
        build_test_projection(
            identity,
            std::slice::from_ref(&approved),
            &[good, cancelled]
        ),
        Err(RoutingAuthorityError::Corrupt)
    );
    let pending = sample_manifest(2, PinStatus::Pending);
    let pending_order = sample_order(
        9,
        &pending,
        &[provider],
        ReplicationOrderStatus::Completed(8),
    );
    assert!(
        build_test_projection(identity, &[pending], &[pending_order])
            .expect("an unapproved pin is not indexed")
            .all_providers()
            .is_empty()
    );
    let mut retired = sample_manifest(2, PinStatus::Approved(3));
    retired.1.retire(9, None);
    let retired_order = sample_order(
        9,
        &retired,
        &[provider],
        ReplicationOrderStatus::Completed(8),
    );
    assert!(
        build_test_projection(identity, &[retired], &[retired_order])
            .expect("historical retired-manifest projection")
            .all_providers()
            .is_empty()
    );
}
#[test]
fn authority_requires_exact_approval_and_completion_evidence() {
    let identity = finalized_identity(10, 9);
    let manifest = sample_manifest(3, PinStatus::Approved(3));
    let providers = [[0x51; 32], [0x52; 32]];
    let order = sample_order(
        10,
        &manifest,
        &providers,
        ReplicationOrderStatus::Completed(8),
    );
    let projection = build_test_projection(
        identity,
        std::slice::from_ref(&manifest),
        std::slice::from_ref(&order),
    )
    .expect("exact completed evidence");
    assert_eq!(
        projection.providers_for_content(&manifest.1.root_cid),
        Some(&BTreeMap::from(providers.map(|id| (id, 1_000))))
    );

    let mut mismatched_approval = manifest.clone();
    mismatched_approval.1.approved_epoch = Some(4);
    assert_eq!(
        build_test_projection(
            identity,
            std::slice::from_ref(&mismatched_approval),
            std::slice::from_ref(&order),
        ),
        Err(RoutingAuthorityError::Corrupt)
    );

    let mut owner_signed = order.clone();
    owner_signed.1.provider_completions[0].completed_by = owner_signed.1.provider_completions[0]
        .completion_authority
        .provider_owner
        .clone();
    assert_eq!(
        build_test_projection(identity, std::slice::from_ref(&manifest), &[owner_signed]),
        Err(RoutingAuthorityError::Corrupt)
    );

    let mut missing_completion = order.clone();
    missing_completion.1.provider_completions.pop();
    assert_eq!(
        build_test_projection(
            identity,
            std::slice::from_ref(&manifest),
            &[missing_completion],
        ),
        Err(RoutingAuthorityError::Corrupt)
    );

    let mut decreasing_epochs = order.clone();
    decreasing_epochs.1.provider_completions[0].completion_epoch = 9;
    decreasing_epochs.1.provider_completions[0]
        .finalized_anchor
        .height = 9;
    assert_eq!(
        build_test_projection(
            identity,
            std::slice::from_ref(&manifest),
            &[decreasing_epochs],
        ),
        Err(RoutingAuthorityError::Corrupt)
    );

    let mut substituted_time = order.clone();
    let mut substituted_payload =
        decode_canonical_order(&substituted_time.1).expect("decode fixture order");
    substituted_payload.issued_at = substituted_payload.issued_at.saturating_add(1);
    substituted_time.1.canonical_order =
        norito::to_bytes(&substituted_payload).expect("encode substituted-time order");
    assert_eq!(
        build_test_projection(
            identity,
            std::slice::from_ref(&manifest),
            &[substituted_time],
        ),
        Err(RoutingAuthorityError::Corrupt)
    );

    let mut surplus_assignment = order;
    let mut payload = decode_canonical_order(&surplus_assignment.1).expect("decode fixture order");
    payload.target_replicas = 1;
    surplus_assignment.1.canonical_order =
        norito::to_bytes(&payload).expect("encode one-target order");
    surplus_assignment.1.provider_completions.truncate(1);
    let completed_provider = providers[0];
    let projection = build_test_projection(identity, &[manifest], &[surplus_assignment])
        .expect("surplus assignment does not gain authority");
    assert_eq!(
        projection.all_providers(),
        &BTreeMap::from([(completed_provider, 1_000)])
    );
}
/// A pin of one content address with one completed copy. The numbers may exceed one byte.
fn numbered_pin(number: u32, content: u8, retention: u64) -> (TestPin, TestOrder) {
    let mut pin = sample_manifest(1, PinStatus::Approved(3));
    pin.0 = ManifestDigest::new(*blake3::hash(&number.to_be_bytes()).as_bytes());
    pin.1.digest = pin.0;
    pin.1.root_cid = sample_cid(content);
    pin.1.policy.retention_epoch = retention;
    let mut provider = [0xEE; 32];
    provider[..4].copy_from_slice(&number.to_be_bytes());
    let mut order = sample_order(1, &pin, &[provider], ReplicationOrderStatus::Completed(8));
    let mut payload = decode_canonical_order(&order.1).unwrap();
    payload.order_id = *pin.0.as_bytes();
    order.0 = ReplicationOrderId::new(payload.order_id);
    order.1.order_id = order.0;
    order.1.canonical_order = norito::encode_canonical(&payload).unwrap();
    (pin, order)
}
#[test]
fn retired_and_expired_history_uses_no_index_space() {
    let identity = finalized_identity(10, 9);
    let (live, live_order) = numbered_pin(1, 1, 1_000);
    let mut pins = vec![live];
    let mut orders = vec![live_order];
    for number in 2..40 {
        let (mut pin, order) = numbered_pin(number, 1, if number % 2 == 0 { 30 } else { 1_000 });
        if number % 2 == 1 {
            pin.1.retire(9, None);
        }
        pins.push(pin);
        orders.push(order);
    }
    let ledger = TestLedger::new(identity, &pins, &orders);
    let index = RoutingIndex::build(&ledger, identity, 30, 3).expect("only the live pin counts");
    assert_eq!(
        (
            index.orders.len(),
            index.contents.len(),
            index.holders.len()
        ),
        (1, 1, 1)
    );
    // The same expired pins were live one second earlier.
    assert_eq!(
        RoutingIndex::build(&ledger, identity, 29, 3),
        Err(RoutingAuthorityError::CapacityExceeded)
    );
}
#[test]
fn inconsistent_records_refuse_only_their_own_pin() {
    let identity = finalized_identity(10, 9);
    let (good, good_order) = numbered_pin(1, 1, 1_000);
    let (same_content, mut bad_order) = numbered_pin(2, 1, 1_000);
    let (other_content, mut other_bad_order) = numbered_pin(3, 2, 1_000);
    for order in [&mut bad_order, &mut other_bad_order] {
        order.1.canonical_order.push(0);
    }
    let orphan = numbered_pin(4, 3, 1_000).1;
    let view = TestLedger::new(
        identity,
        &[good.clone(), same_content, other_content.clone()],
        &[
            good_order.clone(),
            bad_order.clone(),
            other_bad_order,
            orphan,
        ],
    )
    .open();
    let holder = |order: &TestOrder| *order.1.provider_completions[0].provider_id.as_bytes();
    assert_eq!(
        view.providers_for_content(&good.1.root_cid),
        Ok(ContentGrants {
            providers: BTreeMap::from([(holder(&good_order), 1_000)]),
            refused_pins: 1,
        })
    );
    assert_eq!(
        view.provider_retention(&holder(&good_order)),
        Ok(Some(1_000))
    );
    // Without any other grant the caller learns that the ledger cannot answer.
    assert_eq!(
        view.providers_for_content(&other_content.1.root_cid),
        Err(RoutingAuthorityError::Corrupt)
    );
    assert_eq!(
        view.provider_retention(&holder(&bad_order)),
        Err(RoutingAuthorityError::Corrupt)
    );
    assert_eq!(
        view.providers_for_content(&sample_cid(9)),
        Ok(ContentGrants::default())
    );
    assert_eq!(view.provider_retention(&[9; 32]), Ok(None));
}
#[test]
fn a_lookup_reads_only_the_orders_of_the_pins_it_needs() {
    let (pins, orders): (Vec<_>, Vec<_>) = (1..=200)
        .map(|number| numbered_pin(number, u8::try_from(number).unwrap(), 1_000))
        .unzip();
    let ledger = TestLedger::new(finalized_identity(10, 9), &pins, &orders);
    let reads = Arc::clone(&ledger.order_reads);
    let view = ledger.open();
    assert_eq!(reads.load(AtomicUsizeOrdering::SeqCst), 0);
    let grants = view.providers_for_content(&pins[7].1.root_cid).unwrap();
    assert_eq!(grants.providers.len(), 1);
    assert_eq!(reads.load(AtomicUsizeOrdering::SeqCst), 1);
}
#[test]
fn popular_content_joins_its_longest_lived_completed_pins() {
    let count = u32::try_from(MAX_JOINED_PINS).unwrap() + 3;
    let (mut pins, mut orders): (Vec<_>, Vec<_>) = (1..=count)
        .map(|number| numbered_pin(number, 1, 1_000 + u64::from(number)))
        .unzip();
    // Newer pins without a completed copy cannot displace pins that have one.
    for number in count + 1..count + 50 {
        let (pin, mut order) = numbered_pin(number, 1, 1_000 + u64::from(number));
        order.1.provider_completions.clear();
        order.1.status = ReplicationOrderStatus::Pending;
        pins.push(pin);
        orders.push(order);
    }
    let grants = TestLedger::new(finalized_identity(10, 9), &pins, &orders)
        .open()
        .providers_for_content(&sample_cid(1))
        .unwrap();
    assert_eq!(grants.refused_pins, 0);
    assert_eq!(grants.providers.len(), MAX_JOINED_PINS);
    assert_eq!(grants.providers.values().min(), Some(&1_004));
}
#[test]
fn one_pin_cannot_exceed_its_own_order_budget() {
    let manifest = sample_manifest(1, PinStatus::Approved(3));
    let orders = (0..=MAX_PIN_ORDERS)
        .map(|number| {
            let mut order = sample_order(
                1,
                &manifest,
                &[[1; 32]],
                ReplicationOrderStatus::Completed(8),
            );
            order.0 = ReplicationOrderId::new(*blake3::hash(&number.to_be_bytes()).as_bytes());
            order
        })
        .collect::<Vec<_>>();
    let ledger = TestLedger::new(finalized_identity(10, 9), [&manifest], &orders);
    let reads = Arc::clone(&ledger.order_reads);
    let view = ledger.open();
    assert_eq!(
        view.providers_for_content(&manifest.1.root_cid),
        Err(RoutingAuthorityError::CapacityExceeded)
    );
    assert_eq!(
        view.provider_retention(&[1; 32]),
        Err(RoutingAuthorityError::CapacityExceeded)
    );
    assert_eq!(reads.load(AtomicUsizeOrdering::SeqCst), 0);
}
#[test]
fn a_damaged_pin_is_reported_before_a_limit() {
    use RoutingAuthorityError::{CapacityExceeded, Corrupt};
    for (refusals, reported) in [
        (vec![CapacityExceeded], CapacityExceeded),
        (vec![CapacityExceeded, Corrupt], Corrupt),
        (vec![Corrupt, CapacityExceeded], Corrupt),
    ] {
        let kept = refusals
            .into_iter()
            .fold(None, |known, new| Some(worse_refusal(known, new)));
        assert_eq!(kept, Some(reported));
    }
}
/// Run with `--ignored --nocapture` in a release-like profile to see the cost per block.
#[test]
#[ignore = "measurement"]
fn measure_index_and_lookup_cost() {
    let (pin, order) = numbered_pin(1, 1, 1_000);
    for count in [65_536_u32, 262_144, 1_000_000] {
        let mut ledger = TestLedger::new(finalized_identity(10, 9), [], []);
        for number in 0..count {
            let digest = *blake3::hash(&number.to_be_bytes()).as_bytes();
            let mut pin = pin.1.clone();
            pin.digest = ManifestDigest::new(digest);
            pin.root_cid = ManifestRootCid::from_blake3_digest(digest).unwrap();
            let mut order = order.1.clone();
            order.order_id = ReplicationOrderId::new(digest);
            order.manifest_digest = pin.digest;
            ledger.orders.insert(order.order_id, order);
            ledger.pins.insert(pin.digest, pin);
        }
        let started = std::time::Instant::now();
        let view = ledger.open();
        println!(
            "{count} live pins: index {:?}, {} rows",
            started.elapsed(),
            view.index.orders.len() + view.index.contents.len() + view.index.holders.len()
        );
    }
    let content = pin.1.root_cid;
    let view = TestLedger::new(finalized_identity(10, 9), [&pin], [&order]).open();
    let started = std::time::Instant::now();
    for _ in 0..10_000 {
        assert_eq!(
            view.providers_for_content(&content).unwrap().refused_pins,
            0
        );
    }
    println!("one lookup: {:?}", started.elapsed() / 10_000);
}
#[test]
fn invalid_identity_shapes_are_rejected() {
    assert_eq!(
        FinalizedStateIdentityV1::new(0, Some([1; 32])),
        Err(RoutingAuthorityError::InvalidFinalizedIdentity)
    );
    assert_eq!(
        FinalizedStateIdentityV1::new(1, None),
        Err(RoutingAuthorityError::InvalidFinalizedIdentity)
    );
    assert_eq!(
        FinalizedStateIdentityV1::new(1, Some([2; 32])),
        Err(RoutingAuthorityError::InvalidFinalizedIdentity)
    );
    assert!(FinalizedStateIdentityV1::new(0, None).is_ok());
}
#[test]
fn authority_rejects_out_of_window_completion_and_payload_equivocation() {
    let identity = finalized_identity(10, 11);
    let manifest = sample_manifest(3, PinStatus::Approved(1));
    let provider = [0x55; 32];
    let out_of_window = sample_order(
        10,
        &manifest,
        &[provider],
        ReplicationOrderStatus::Completed(21),
    );
    assert_eq!(
        build_test_projection(identity, std::slice::from_ref(&manifest), &[out_of_window]),
        Err(RoutingAuthorityError::Corrupt)
    );
    let mut corrupt = sample_order(
        11,
        &manifest,
        &[provider],
        ReplicationOrderStatus::Completed(8),
    );
    corrupt.1.canonical_order.push(0);
    assert_eq!(
        build_test_projection(identity, std::slice::from_ref(&manifest), &[corrupt]),
        Err(RoutingAuthorityError::Corrupt)
    );
    // The registry is keyed, so a second copy of an order can only sit under another key.
    let valid = sample_order(
        12,
        &manifest,
        &[provider],
        ReplicationOrderStatus::Completed(8),
    );
    let mut repeated = valid.clone();
    repeated.0 = ReplicationOrderId::new([13; 32]);
    assert_eq!(
        build_test_projection(identity, &[manifest], &[valid, repeated]),
        Err(RoutingAuthorityError::Corrupt)
    );
}
#[test]
fn authority_rejects_oversized_order_before_decode() {
    let identity = finalized_identity(10, 13);
    let manifest = sample_manifest(4, PinStatus::Approved(1));
    let mut order = sample_order(
        13,
        &manifest,
        &[[0x66; 32]],
        ReplicationOrderStatus::Completed(8),
    );
    order.1.canonical_order = vec![0; MAX_REPLICATION_ORDER_PAYLOAD_BYTES + 1];
    assert_eq!(
        build_test_projection(identity, &[manifest], &[order]),
        Err(RoutingAuthorityError::Corrupt)
    );
}
