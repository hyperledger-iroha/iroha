use std::fs::{self, OpenOptions};

use iroha_data_model::{
    isi::{InstructionBox, Log},
    transaction::TransactionBuilder,
};
use iroha_logger::Level;
use iroha_test_samples::gen_account_in;

use super::*;

const TEST_MAX_BYTES: u64 = 4 * 1024 * 1024;

fn limits(max_live_records: usize) -> QueuePlanJournalLimits {
    QueuePlanJournalLimits::new(
        1024 * 1024,
        TEST_MAX_BYTES,
        TEST_MAX_BYTES,
        max_live_records,
    )
}

fn open(path: &Path) -> io::Result<QueuePlanJournal> {
    QueuePlanJournal::open_with_limits(path, limits(64), true)
}

fn temp_journal(name: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(name);
    (dir, path)
}

fn exact_removal(
    record: &QueuePlanJournalRecordV4,
    digest_context: &str,
) -> (QueuePlanJournalKey, Hash, Hash) {
    (
        record.entrypoint_hash,
        record.plan_digest(),
        record.claim_digest().expect(digest_context),
    )
}

fn remove_exact_record(
    journal: &mut QueuePlanJournal,
    record: &QueuePlanJournalRecordV4,
    digest_context: &str,
) -> io::Result<QueuePlanJournalExactRemoveResult> {
    let (entrypoint_hash, plan_digest, claim_digest) = exact_removal(record, digest_context);
    journal.remove_exact_strict_durable(entrypoint_hash, plan_digest, claim_digest)
}

fn exact_removals(
    records: &[QueuePlanJournalRecordV4],
    digest_context: &str,
) -> Vec<(QueuePlanJournalKey, Hash, Hash)> {
    let mut removals = Vec::with_capacity(records.len());
    for record in records {
        removals.push(exact_removal(record, digest_context));
    }
    removals
}

fn install_strict_records(
    journal: &mut QueuePlanJournal,
    records: &[QueuePlanJournalRecordV4],
    context: &str,
) {
    for record in records {
        journal
            .replace_strict_durable(record.clone())
            .expect(context);
    }
}

fn seeded_replacement(
    path: &Path,
    label: &str,
    context: &str,
) -> (
    QueuePlanJournal,
    QueuePlanJournalRecordV4,
    QueuePlanJournalRecordV4,
) {
    let original = record(label);
    let mut replacement = original.clone();
    replacement.enqueue_timestamp_ms = replacement.enqueue_timestamp_ms.saturating_add(1);
    let mut journal = open(path).expect("open");
    journal
        .replace_strict_durable(original.clone())
        .expect(context);
    (journal, original, replacement)
}

fn replay_records(journal: &QueuePlanJournal, context: &str) -> Vec<QueuePlanJournalRecordV4> {
    journal.replay().expect(context)
}

fn assert_replay_empty(journal: &QueuePlanJournal, context: &str) {
    assert!(journal.replay().expect(context).is_empty());
}

fn assert_invalid_open(path: &Path, context: &str) {
    let error = open(path).err().expect(context);
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_managed_alias_normalization_is_exact_and_cannot_escape() {
    assert_eq!(
        normalize_platform_managed_alias(Path::new("/var/folders/journal.norito"))
            .expect("normalize fixed /var alias"),
        Path::new("/private/var/folders/journal.norito")
    );
    assert_eq!(
        normalize_platform_managed_alias(Path::new("/tmp/journal.norito"))
            .expect("normalize fixed /tmp alias"),
        Path::new("/private/tmp/journal.norito")
    );
    assert_eq!(
        normalize_platform_managed_alias(Path::new("/variable/journal.norito"))
            .expect("a component prefix must not match a string prefix"),
        Path::new("/variable/journal.norito")
    );
    assert_eq!(
        normalize_platform_managed_alias(Path::new("/var/../tmp/journal.norito"))
            .expect_err("a lexical parent must not escape the fixed alias")
            .kind(),
        io::ErrorKind::InvalidInput
    );
}

fn record(label: &str) -> QueuePlanJournalRecordV4 {
    record_with_message(label, label.to_owned())
}

fn record_with_message(label: &str, message: String) -> QueuePlanJournalRecordV4 {
    let instruction: InstructionBox = Log::new(Level::INFO, message).into();
    record_with_instructions(label, [instruction])
}

fn record_with_instructions(
    label: &str,
    instructions: impl IntoIterator<Item = InstructionBox>,
) -> QueuePlanJournalRecordV4 {
    let chain_id = "00000000-0000-0000-0000-000000000000"
        .parse()
        .expect("chain id");
    let (account_id, keypair) = gen_account_in(label);
    let tx = TransactionBuilder::new(
        chain_id,
        account_id,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(keypair.private_key());
    let accepted = crate::tx::AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(tx));
    let routing_plan = RoutingPlan::single(super::super::RoutingDecision::default());
    let validators = vec![iroha_data_model::peer::PeerId::new(
        keypair.public_key().clone(),
    )];
    let admission_context = QueuePlanAdmissionContextV2 {
        version: super::super::QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2,
        authority_height: 0,
        proposal_height: 1,
        predecessor_block_hash: None,
        routing_plan_digest: routing_plan.digest(),
        route_incarnations: vec![super::super::QueuePlanRouteIncarnationV2 {
            leg: routing_plan.coordinator_leg(),
            lane_incarnation: Hash::new(b"journal-test-incarnation"),
            validator_set_hash_version: iroha_data_model::consensus::VALIDATOR_SET_HASH_VERSION_V1,
            validator_set_hash: HashOf::new(&validators),
            validator_set: validators.clone(),
            validator_count: 1,
            durability_threshold: 1,
        }],
    };
    QueuePlanJournalRecordV4::new(
        accepted.entrypoint().clone(),
        routing_plan,
        admission_context,
        42,
        None,
    )
}

fn with_single_route(
    mut record: QueuePlanJournalRecordV4,
    lane_id: u32,
    dataspace_id: u32,
) -> QueuePlanJournalRecordV4 {
    let routing_plan = RoutingPlan::single(super::super::RoutingDecision::new(
        iroha_data_model::nexus::LaneId::new(lane_id),
        iroha_data_model::nexus::DataSpaceId::new(dataspace_id.into()),
    ));
    record.admission_context.routing_plan_digest = routing_plan.digest();
    record.admission_context.route_incarnations[0].leg = routing_plan.coordinator_leg();
    record.routing_plan = routing_plan;
    record
}

fn admission_binding_for_record(record: &QueuePlanJournalRecordV4) -> QueuePlanAdmissionBindingV2 {
    let durable_admission = super::super::QueuePlanDurableAdmissionV2 {
        version: super::super::QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2,
        context: record.admission_context.clone(),
        global_admission_identity: record.global_admission_identity.clone(),
        routing_plan: record.routing_plan.clone(),
        entrypoint_hash: record.entrypoint_hash.clone(),
        signed_transaction_hash: record.signed_transaction_hash.clone(),
        enqueue_timestamp_ms: record.enqueue_timestamp_ms,
        journal_record_digest: record.claim_digest().expect("hash global journal claim"),
    };
    let binding = QueuePlanAdmissionBindingV2::try_from_durable_admission(&durable_admission)
        .expect("reconstruct global admission binding");
    binding
        .validate_for_transaction_and_plan(&record.entrypoint, &record.routing_plan)
        .expect("validate binding against its exact V4 record");
    binding
}

fn globally_bound_record(label: &str) -> (QueuePlanJournalRecordV4, QueuePlanAdmissionBindingV2) {
    let mut record = record(label);
    let chain_id_digest = Hash::new_from_chunks(&[b"journal-test-chain", label.as_bytes()]);
    record.global_admission_identity = Some(QueuePlanGlobalAdmissionIdentityV2 {
        version: super::super::QUEUE_PLAN_GLOBAL_ADMISSION_IDENTITY_VERSION_V2,
        chain_id_digest,
        request_id: crate::torii_proxy::queue_plan_synced_request_id_from_chain_digest(
            chain_id_digest,
            record.entrypoint_hash.clone(),
        ),
    });
    let binding = admission_binding_for_record(&record);
    (record, binding)
}

fn reservation_key_for_record(
    record: &QueuePlanJournalRecordV4,
    binding_hash: Hash,
) -> LaneQueueReservationKeyV2 {
    let coordinator = record
        .admission_context
        .route_incarnations
        .first()
        .expect("global journal fixture has a coordinator");
    LaneQueueReservationKeyV2 {
        version: LaneQueueReservationKeyV2::VERSION,
        signed_transaction_hash: HashOf::from_untyped_unchecked(Hash::from(
            record.entrypoint_hash.clone(),
        )),
        entrypoint_hash: record.entrypoint_hash.clone(),
        queue_plan_admission_binding_hash: binding_hash,
        routing_plan_digest: record.plan_digest(),
        coordinator_leg: coordinator.leg,
        lane_id: coordinator.leg.route.lane_id,
        dataspace_id: coordinator.leg.route.dataspace_id,
        lane_incarnation: coordinator.lane_incarnation,
        proposal_height: record.admission_context.proposal_height,
        lane_block_height: 1,
        lane_block_view: 0,
        reservation_owner_hash: Hash::new(b"journal reservation owner"),
        proposal_identity_hash: Hash::new(b"journal reservation proposal"),
    }
}

#[test]
fn queue_plan_journal_claim_digest_binds_exact_v4_record_bytes_and_context() {
    let exact = record("claim-digest-exact");
    let exact_bytes =
        norito::encode_canonical(&exact).expect("encode exact canonical journal record");
    let exact_digest = exact.claim_digest().expect("hash exact journal record");
    assert_eq!(
        exact_digest,
        Hash::new_from_chunks(&[
            QUEUE_PLAN_JOURNAL_RECORD_CLAIM_DOMAIN,
            exact_bytes.as_slice(),
        ])
    );

    let mut timestamp_drift = exact.clone();
    timestamp_drift.enqueue_timestamp_ms = timestamp_drift.enqueue_timestamp_ms.saturating_add(1);
    assert_ne!(
        timestamp_drift
            .claim_digest()
            .expect("hash timestamp-drift record"),
        exact_digest
    );

    let mut plan_drift = exact.clone();
    plan_drift.routing_plan = RoutingPlan::single(super::super::RoutingDecision::new(
        iroha_data_model::nexus::LaneId::new(9),
        iroha_data_model::nexus::DataSpaceId::new(12),
    ));
    assert_ne!(
        plan_drift.claim_digest().expect("hash plan-drift record"),
        exact_digest
    );

    let mut context_drift = exact.clone();
    context_drift.admission_context.route_incarnations[0].lane_incarnation =
        Hash::new(b"journal-test-recreated-incarnation");
    assert_ne!(
        context_drift
            .claim_digest()
            .expect("hash context-drift record"),
        exact_digest
    );
}

#[test]
fn v4_put_rejects_every_noncanonical_admission_context_before_append() {
    let (_dir, path) = temp_journal("noncanonical-context-v4.norito");
    let mut journal = open(&path).expect("open V4 journal");
    let exact = record("noncanonical-context");
    let mut mutations = Vec::new();

    let mut wrong_version = exact.clone();
    wrong_version.admission_context.version =
        super::super::QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2.saturating_add(1);
    mutations.push(("wrong context version", wrong_version));

    let mut noncontiguous_height = exact.clone();
    noncontiguous_height.admission_context.proposal_height = noncontiguous_height
        .admission_context
        .proposal_height
        .saturating_add(1);
    mutations.push(("noncontiguous proposal height", noncontiguous_height));

    let mut unexpected_genesis_predecessor = exact.clone();
    unexpected_genesis_predecessor
        .admission_context
        .predecessor_block_hash = Some(HashOf::from_untyped_unchecked(Hash::new(
        b"forged-genesis-predecessor",
    )));
    mutations.push((
        "unexpected genesis predecessor",
        unexpected_genesis_predecessor,
    ));

    let mut wrong_plan_digest = exact.clone();
    wrong_plan_digest.admission_context.routing_plan_digest =
        Hash::new(b"wrong-routing-plan-digest");
    mutations.push(("wrong routing-plan digest", wrong_plan_digest));

    let mut noncanonical_plan = exact.clone();
    if let RoutingPlan::Single(leg) = &mut noncanonical_plan.routing_plan {
        leg.role = super::super::RouteLegRole::Participant;
    }
    noncanonical_plan.admission_context.route_incarnations[0].leg =
        noncanonical_plan.routing_plan.coordinator_leg();
    mutations.push(("noncanonical routing plan", noncanonical_plan));

    let mut missing_leg = exact.clone();
    missing_leg.admission_context.route_incarnations.clear();
    mutations.push(("missing route leg", missing_leg));

    let mut zero_incarnation = exact.clone();
    zero_incarnation.admission_context.route_incarnations[0].lane_incarnation =
        Hash::prehashed([0; Hash::LENGTH]);
    mutations.push(("zero lane incarnation", zero_incarnation));

    let mut zero_validator_hash = exact.clone();
    zero_validator_hash.admission_context.route_incarnations[0].validator_set_hash =
        HashOf::from_untyped_unchecked(Hash::prehashed([0; Hash::LENGTH]));
    mutations.push(("zero validator-set hash", zero_validator_hash));

    let mut wrong_threshold = exact;
    wrong_threshold.admission_context.route_incarnations[0].durability_threshold = 2;
    mutations.push(("wrong durability threshold", wrong_threshold));

    for (label, mutation) in mutations {
        let error = match journal.put_deferred_flush(mutation) {
            Ok(flush) => {
                panic!("{label} must fail before append; accepted flush: {flush:?}")
            }
            Err(error) => error,
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
    assert_eq!(
        fs::metadata(&path)
            .expect("noncanonical context journal metadata")
            .len(),
        u64::try_from(raw_bootstrap_frame().len()).expect("bootstrap length"),
        "rejected contexts must not write bytes after the durable bootstrap"
    );
}

fn raw_frame(frame: &QueuePlanJournalFrameV4) -> Vec<u8> {
    let payload = norito::encode_canonical(frame).expect("encode canonical frame payload");
    let len = u32::try_from(payload.len()).expect("payload length");
    encode_payload(&payload, len).expect("frame payload")
}

fn raw_bootstrap_frame() -> Vec<u8> {
    raw_frame(&bootstrap_frame())
}

#[test]
fn durable_frames_and_claims_ignore_ambient_layout_and_survive_restart() {
    let (_dir, path) = temp_journal("canonical-ambient-restart.norito");
    let expected = record("canonical-ambient-restart");
    let canonical_record = norito::encode_canonical(&expected).expect("encode canonical record");
    let expected_claim = expected.claim_digest().expect("hash canonical record");
    let mut expected_file = raw_bootstrap_frame();
    expected_file.extend_from_slice(&raw_frame(&QueuePlanJournalFrameV4::Put(expected.clone())));

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    {
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        let ambient_record =
            norito::to_bytes(&expected).expect("encode alternate-layout ambient record");
        assert_ne!(ambient_record, canonical_record);
        assert_eq!(
            expected
                .claim_digest()
                .expect("hash record under alternate ambient layout"),
            expected_claim
        );

        let mut journal = open(&path).expect("open under alternate ambient layout");
        journal
            .replace_strict_durable(expected.clone())
            .expect("persist under alternate ambient layout");
        drop(journal);

        assert_eq!(
            norito::to_bytes(&expected).expect("encode ambient record after journal calls"),
            ambient_record,
            "canonical journal helpers must restore the caller's ambient layout"
        );
    }

    assert_eq!(
        fs::read(&path).expect("read canonical journal bytes"),
        expected_file,
        "bootstrap, payload, checksum, and commit bytes must be ambient-invariant"
    );
    let reopened = open(&path).expect("reopen canonical journal");
    let replayed = replay_records(&reopened, "replay canonical journal");
    assert_eq!(replayed, vec![expected]);
}

#[test]
fn frame_decoder_rejects_an_advertised_alternate_layout() {
    let frame = QueuePlanJournalFrameV4::Put(record("alternate-layout-frame"));
    let canonical = norito::encode_canonical(&frame).expect("encode canonical frame payload");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&frame).expect("encode alternate-layout frame payload")
    };
    assert_ne!(alternate, canonical);
    assert_eq!(
        norito::decode_from_bytes::<QueuePlanJournalFrameV4>(&alternate)
            .expect("ordinary Norito accepts the advertised alternate layout"),
        frame
    );

    let error = decode_frame(&alternate, limits(1))
        .expect_err("durable frame decoding must reject alternate layouts");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        error.to_string(),
        "queue plan journal payload is not canonically encoded"
    );
}

#[test]
fn bootstrap_limits_fail_before_creating_or_mutating_the_journal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bootstrap_payload =
        norito::encode_canonical(&bootstrap_frame()).expect("encode canonical bootstrap payload");
    let bootstrap_payload_len =
        u64::try_from(bootstrap_payload.len()).expect("bootstrap payload length");
    let bootstrap_frame_len =
        u64::try_from(raw_bootstrap_frame().len()).expect("bootstrap frame length");
    let cases = [
        (
            "payload",
            QueuePlanJournalLimits::new(
                bootstrap_frame_len,
                bootstrap_payload_len.saturating_sub(1),
                TEST_MAX_BYTES,
                1,
            ),
        ),
        (
            "file",
            QueuePlanJournalLimits::new(
                bootstrap_frame_len.saturating_sub(1),
                TEST_MAX_BYTES,
                bootstrap_frame_len.saturating_sub(1),
                1,
            ),
        ),
        (
            "threshold",
            QueuePlanJournalLimits::new(
                bootstrap_frame_len.saturating_sub(1),
                TEST_MAX_BYTES,
                TEST_MAX_BYTES,
                1,
            ),
        ),
    ];

    for (case, limits) in cases {
        let path = dir.path().join(format!("bootstrap-limit-{case}.norito"));
        let error = QueuePlanJournal::open_with_limits(&path, limits, true)
            .err()
            .expect("bootstrap limit must fail");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "case={case}");
        assert!(
            !path.exists(),
            "case={case} mutated the journal before validating bootstrap limits"
        );
        assert!(
            !path.with_extension("bootstrap.tmp").exists(),
            "case={case} created a bootstrap temp before validating limits"
        );
    }
}

fn decode_frame_with_budgets(
    payload: &[u8],
    element_budget: usize,
    allocation_budget: usize,
) -> Result<QueuePlanJournalFrameV4, norito::Error> {
    let payload_budget = payload.len();
    let limits = norito::DecodeLimits::new(
        payload_budget,
        payload_budget,
        element_budget,
        allocation_budget,
        128,
    );
    norito::decode_from_bytes_with_limits::<QueuePlanJournalFrameV4>(payload, limits)
}

fn minimum_decode_budgets(payload: &[u8]) -> (usize, usize) {
    let measurement_element_ceiling = payload.len().saturating_mul(64);
    let measurement_allocation_ceiling =
        payload.len().saturating_mul(64).saturating_add(1024 * 1024);
    if let Err(error) = decode_frame_with_budgets(
        payload,
        measurement_element_ceiling,
        measurement_allocation_ceiling,
    ) {
        panic!("measurement ceiling must decode the canonical frame: {error}");
    }

    let mut lower_element_budget = 0usize;
    let mut upper_element_budget = measurement_element_ceiling;
    while lower_element_budget.saturating_add(1) < upper_element_budget {
        let midpoint = lower_element_budget + (upper_element_budget - lower_element_budget) / 2;
        if decode_frame_with_budgets(payload, midpoint, measurement_allocation_ceiling).is_ok() {
            upper_element_budget = midpoint;
        } else {
            lower_element_budget = midpoint;
        }
    }

    let mut lower_allocation_budget = 0usize;
    let mut upper_allocation_budget = measurement_allocation_ceiling;
    while lower_allocation_budget.saturating_add(1) < upper_allocation_budget {
        let midpoint =
            lower_allocation_budget + (upper_allocation_budget - lower_allocation_budget) / 2;
        if decode_frame_with_budgets(payload, measurement_element_ceiling, midpoint).is_ok() {
            upper_allocation_budget = midpoint;
        } else {
            lower_allocation_budget = midpoint;
        }
    }
    (upper_element_budget, upper_allocation_budget)
}

#[test]
fn v4_journal_replays_puts_and_exact_removes() {
    let (_dir, path) = temp_journal("queue-plan.norito");
    let first = record("first");
    let second = record("second");
    {
        let mut journal = open(&path).expect("open journal");
        let flush = journal
            .put_deferred_flush(first.clone())
            .expect("put first")
            .combine(
                journal
                    .put_deferred_flush(second.clone())
                    .expect("put second"),
            )
            .combine(
                journal
                    .remove_many_deferred_flush([exact_removal(&first, "hash first claim")])
                    .expect("remove first"),
            );
        journal.flush_deferred(flush).expect("flush");
    }

    let journal = open(&path).expect("reopen");
    assert_eq!(journal.replay().expect("replay"), vec![second]);
    assert_eq!(
        read_frames(&path, limits(64)).expect("read frames").len(),
        3
    );
}

#[test]
fn exact_strict_tombstone_removes_once_and_is_idempotent() {
    let (_dir, path) = temp_journal("exact-strict-remove.norito");
    let expected = record("exact-strict-remove");
    let mut journal = open(&path).expect("open");
    journal
        .replace_strict_durable(expected.clone())
        .expect("install exact owner");

    assert_eq!(
        remove_exact_record(&mut journal, &expected, "hash expected claim")
            .expect("remove exact owner"),
        QueuePlanJournalExactRemoveResult::Removed
    );
    let removed_len = path.metadata().expect("removed metadata").len();
    assert!(
        journal.replay().expect("replay exact removal").is_empty(),
        "exact tombstone must remove the live owner"
    );
    assert_eq!(
        remove_exact_record(&mut journal, &expected, "hash expected claim")
            .expect("repeat exact removal"),
        QueuePlanJournalExactRemoveResult::AlreadyAbsent
    );
    assert_eq!(
        path.metadata().expect("idempotent metadata").len(),
        removed_len,
        "AlreadyAbsent must append no second tombstone"
    );
}

#[test]
fn exact_strict_tombstone_rejects_stale_plan_without_append() {
    let (_dir, path) = temp_journal("exact-strict-remove-stale.norito");
    let original = record("exact-strict-remove-stale");
    let replacement = with_single_route(original.clone(), 79, 83);
    let mut journal = open(&path).expect("open");
    journal
        .replace_strict_durable(replacement.clone())
        .expect("install replacement owner");
    let before = fs::read(&path).expect("read replacement journal");

    let error = remove_exact_record(&mut journal, &original, "hash original claim")
        .expect_err("stale plan digest must not remove replacement");

    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read rejected stale removal"),
        before,
        "digest mismatch must append no tombstone"
    );
    let replayed = replay_records(&journal, "replay retained replacement");
    assert_eq!(replayed, vec![replacement]);
}

#[test]
fn exact_tombstone_batch_validates_every_claim_before_append() {
    let (_dir, path) = temp_journal("exact-strict-remove-batch-preflight.norito");
    let first = record("exact-strict-remove-batch-first");
    let second = record("exact-strict-remove-batch-second");
    let mut journal = open(&path).expect("open");
    journal
        .replace_strict_durable(first.clone())
        .expect("install first owner");
    journal
        .replace_strict_durable(second.clone())
        .expect("install second owner");
    let before = fs::read(&path).expect("read complete live journal");

    let error = journal
        .remove_many_exact_strict_durable([
            exact_removal(&first, "hash first claim"),
            (
                second.entrypoint_hash,
                second.plan_digest(),
                Hash::new(b"tampered second batch claim"),
            ),
        ])
        .expect_err("one stale claim must reject the complete tombstone batch");

    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read rejected batch"),
        before,
        "batch preflight must append no prefix before every exact claim validates",
    );
    let replayed = replay_records(&journal, "replay both retained owners");
    assert_eq!(replayed, vec![first.clone(), second.clone()]);

    let exact = [
        exact_removal(&first, "rehash first claim"),
        exact_removal(&second, "hash second claim"),
    ];
    assert_eq!(
        journal
            .remove_many_exact_strict_durable(exact)
            .expect("remove complete exact batch"),
        vec![
            QueuePlanJournalExactRemoveResult::Removed,
            QueuePlanJournalExactRemoveResult::Removed,
        ],
    );
    let removed_len = path.metadata().expect("removed batch metadata").len();
    assert_eq!(
        journal
            .remove_many_exact_strict_durable(exact)
            .expect("retry complete exact batch"),
        vec![
            QueuePlanJournalExactRemoveResult::AlreadyAbsent,
            QueuePlanJournalExactRemoveResult::AlreadyAbsent,
        ],
    );
    assert_eq!(
        path.metadata().expect("idempotent batch metadata").len(),
        removed_len,
        "an idempotent batch retry must append no tombstones",
    );
}

#[test]
fn exact_tombstone_batch_restart_completes_durable_prefix_idempotently() {
    let (_dir, path) = temp_journal("exact-strict-remove-batch-prefix-restart.norito");
    let records = [
        record("exact-strict-remove-prefix-first"),
        record("exact-strict-remove-prefix-second"),
        record("exact-strict-remove-prefix-third"),
    ];
    let exact = exact_removals(&records, "hash exact prefix claim");
    {
        let mut journal = open(&path).expect("open");
        install_strict_records(&mut journal, &records, "install exact prefix owner");
        journal.inject_exact_remove_failure_after_durable_tombstones(2);

        let error = journal
            .remove_many_exact_strict_durable(exact.iter().copied())
            .expect_err("fail after the durable two-tombstone prefix");

        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(
            journal.is_poisoned(),
            "the interrupted batch handle must require restart repair",
        );
    }

    let mut journal = open(&path).expect("restart after exact tombstone prefix");
    assert_eq!(
        journal.replay().expect("replay durable tombstone prefix"),
        vec![records[2].clone()],
        "the first two exact tombstones must survive the simulated crash",
    );
    assert_eq!(
        journal
            .remove_many_exact_strict_durable(exact.iter().copied())
            .expect("idempotently finish interrupted exact tombstone batch"),
        vec![
            QueuePlanJournalExactRemoveResult::AlreadyAbsent,
            QueuePlanJournalExactRemoveResult::AlreadyAbsent,
            QueuePlanJournalExactRemoveResult::Removed,
        ],
    );
    let completed_len = path.metadata().expect("completed batch metadata").len();
    assert!(journal.replay().expect("replay completed batch").is_empty());
    assert_eq!(
        journal
            .remove_many_exact_strict_durable(exact)
            .expect("repeat completed exact tombstone batch"),
        vec![QueuePlanJournalExactRemoveResult::AlreadyAbsent; 3],
    );
    assert_eq!(
        path.metadata().expect("idempotent retry metadata").len(),
        completed_len,
        "the completed retry must append no duplicate tombstones",
    );
}

#[test]
fn exact_atomic_tombstone_batch_is_one_frame_and_restart_idempotent() {
    let (_dir, path) = temp_journal("exact-atomic-remove-batch.norito");
    let records = [
        record("exact-atomic-remove-first"),
        record("exact-atomic-remove-second"),
        record("exact-atomic-remove-third"),
    ];
    let removals = exact_removals(&records, "hash atomic removal claim");
    let mut journal = open(&path).expect("open");
    install_strict_records(&mut journal, &records, "install atomic removal owner");
    let frame_count_before = read_frames(&path, limits(64))
        .expect("read live frames")
        .len();
    journal.reset_replay_scan_count();

    assert_eq!(
        journal
            .remove_many_exact_atomic_strict_durable(&removals)
            .expect("atomically tombstone exact owners"),
        vec![QueuePlanJournalExactRemoveResult::Removed; records.len()],
    );
    assert_eq!(
        journal.replay_scan_count(),
        1,
        "atomic exact-removal preflight must use one bounded snapshot",
    );
    let frames = read_frames(&path, limits(64)).expect("read atomic removal frames");
    assert_eq!(
        frames.len(),
        frame_count_before + 1,
        "the complete removal set must append exactly one frame",
    );
    let Some(QueuePlanJournalFrameV4::RemoveBatch(persisted)) = frames.last() else {
        panic!("the complete exact removal set must be one RemoveBatch frame");
    };
    assert_eq!(
        persisted,
        &removals
            .iter()
            .map(
                |(entrypoint_hash, plan_digest, claim_digest)| QueuePlanJournalRemovalV4 {
                    entrypoint_hash: *entrypoint_hash,
                    plan_digest: *plan_digest,
                    claim_digest: *claim_digest,
                },
            )
            .collect::<Vec<_>>(),
    );
    let removed_len = path.metadata().expect("atomic removal metadata").len();
    drop(journal);

    let mut journal = open(&path).expect("restart after atomic removal");
    journal.reset_replay_scan_count();
    assert_eq!(
        journal
            .remove_many_exact_atomic_strict_durable(&removals)
            .expect("retry exact atomic removal"),
        vec![QueuePlanJournalExactRemoveResult::AlreadyAbsent; records.len()],
    );
    assert_eq!(
        journal.replay_scan_count(),
        1,
        "an exact atomic retry must use one bounded snapshot",
    );
    assert_eq!(
        path.metadata().expect("atomic retry metadata").len(),
        removed_len,
        "an exact atomic retry must append no second RemoveBatch",
    );
    assert!(journal.replay().expect("replay atomic removal").is_empty());
}

#[test]
fn exact_atomic_live_tombstone_batch_rejects_retry_before_append() {
    let (_dir, path) = temp_journal("exact-atomic-live-remove-batch.norito");
    let records = [
        record("exact-atomic-live-remove-first"),
        record("exact-atomic-live-remove-second"),
        record("exact-atomic-live-remove-third"),
    ];
    let removals = exact_removals(&records, "hash live removal claim");
    let mut journal = open(&path).expect("open");
    install_strict_records(&mut journal, &records, "install live atomic removal owner");

    journal
        .remove_all_live_exact_atomic_strict_durable(&removals[..2])
        .expect("atomically remove the wholly live batch");
    let removed = fs::read(&path).expect("read wholly live removal journal");

    let error = journal
        .remove_all_live_exact_atomic_strict_durable(&[removals[0], removals[2]])
        .expect_err("the startup publication form must reject a mixed absent and live batch");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("already-absent target"));
    assert_eq!(
        fs::read(&path).expect("read rejected mixed live-removal batch"),
        removed,
        "the all-live precondition must reject a mixed batch before append",
    );
    assert_eq!(
        journal.replay().expect("replay after rejected mixed batch"),
        vec![records[2].clone()],
        "rejecting a mixed batch must retain its still-live member",
    );

    let error = journal
        .remove_all_live_exact_atomic_strict_durable(&removals[..2])
        .expect_err("the startup publication form must reject an already-absent retry");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("already-absent target"));
    assert_eq!(
        fs::read(&path).expect("read rejected live-removal retry"),
        removed,
        "the all-live precondition must reject before another frame is appended",
    );
}

#[test]
fn exact_atomic_tombstone_batch_rejects_every_later_mismatch_without_append() {
    let (_dir, path) = temp_journal("exact-atomic-remove-batch-rejections.norito");
    let first = record("exact-atomic-rejection-first");
    let second = record("exact-atomic-rejection-second");
    let absent = record("exact-atomic-rejection-absent");
    let first_removal = exact_removal(&first, "hash first atomic claim");
    let second_removal = exact_removal(&second, "hash second atomic claim");
    let absent_removal = exact_removal(&absent, "hash absent atomic claim");
    let mut journal = open(&path).expect("open");
    journal
        .replace_strict_durable(first.clone())
        .expect("install first atomic owner");
    journal
        .replace_strict_durable(second.clone())
        .expect("install second atomic owner");
    let baseline = fs::read(&path).expect("read atomic rejection baseline");

    let stale_claim = (
        second.entrypoint_hash,
        second.plan_digest(),
        Hash::new(b"stale later exact atomic claim"),
    );
    let error = journal
        .remove_many_exact_atomic_strict_durable(&[first_removal, stale_claim])
        .expect_err("a stale later claim must reject the complete atomic batch");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read stale-claim rejection"),
        baseline,
        "a valid first member must not escape before a later claim rejects",
    );

    let error = journal
        .remove_many_exact_atomic_strict_durable(&[first_removal, absent_removal])
        .expect_err("an unproven later absence must reject the complete atomic batch");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read absent-member rejection"),
        baseline,
        "an unproven later absence must append no member prefix",
    );

    let error = journal
        .remove_many_exact_atomic_strict_durable(&[second_removal, second_removal])
        .expect_err("a duplicate exact atomic target must reject");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read duplicate rejection"),
        baseline,
        "a duplicate target must append no batch",
    );
    let replayed = replay_records(&journal, "replay rejected atomic batches");
    assert_eq!(replayed, vec![first, second]);
}

#[test]
fn exact_atomic_tombstone_batch_parent_sync_failure_replays_whole_frame() {
    let (_dir, path) = temp_journal("exact-atomic-remove-parent-sync.norito");
    let records = [
        record("exact-atomic-parent-sync-first"),
        record("exact-atomic-parent-sync-second"),
    ];
    let removals = exact_removals(&records, "hash parent-sync claim");
    {
        let mut journal = open(&path).expect("open");
        install_strict_records(&mut journal, &records, "install parent-sync owner");
        journal.inject_fault(QueuePlanJournalTestFault::GeneralParentSync);

        let error = journal
            .remove_many_exact_atomic_strict_durable(&removals)
            .expect_err("parent synchronization ambiguity must fail closed");
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(journal.is_poisoned());
    }

    let journal = open(&path).expect("restart after parent-sync ambiguity");
    assert!(
        journal
            .replay()
            .expect("replay parent-sync ambiguity")
            .is_empty(),
        "one fully staged RemoveBatch must remove either every member or none",
    );
    let frames = read_frames(&path, limits(64)).expect("read parent-sync frames");
    let Some(QueuePlanJournalFrameV4::RemoveBatch(persisted)) = frames.last() else {
        panic!("the parent-sync ambiguity must retain one whole RemoveBatch");
    };
    assert_eq!(persisted.len(), records.len());
}

#[test]
fn exact_strict_tombstone_rejects_same_plan_aba_claim_after_compaction_and_restart() {
    let (_dir, path) = temp_journal("exact-strict-remove-same-plan-aba.norito");
    let original = record("exact-strict-remove-same-plan-aba");
    let original_claim_digest = original.claim_digest().expect("hash original claim");
    let mut replacement = original.clone();
    replacement.enqueue_timestamp_ms = replacement.enqueue_timestamp_ms.saturating_add(1);
    let replacement_claim_digest = replacement.claim_digest().expect("hash replacement claim");
    assert_eq!(replacement.plan_digest(), original.plan_digest());
    assert_ne!(replacement_claim_digest, original_claim_digest);

    {
        let mut journal = open(&path).expect("open");
        journal
            .replace_strict_durable(original.clone())
            .expect("install original claim");
        journal
            .replace_strict_durable(replacement.clone())
            .expect("install same-plan replacement");
        journal.compact(true).expect("compact replacement claim");
    }

    let mut journal = open(&path).expect("restart compacted journal");
    let before = fs::read(&path).expect("read replacement journal");
    let error = journal
        .remove_exact_strict_durable(
            original.entrypoint_hash,
            original.plan_digest(),
            original_claim_digest,
        )
        .expect_err("stale same-plan claim must not delete replacement");

    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read rejected stale removal"),
        before,
        "same-plan claim mismatch must append no tombstone"
    );
    let replayed = replay_records(&journal, "replay retained replacement");
    assert_eq!(replayed, vec![replacement]);
}

#[test]
fn exact_global_binding_tombstone_reconstructs_live_claim_after_restart_and_is_idempotent() {
    let (_dir, path) = temp_journal("exact-global-binding-remove.norito");
    let (record, binding) = globally_bound_record("exact-global-binding-remove");
    let entrypoint_hash = record.entrypoint_hash.clone();
    let plan_digest = record.plan_digest();
    let binding_hash = binding.canonical_hash();
    let key = reservation_key_for_record(&record, binding_hash);
    let live_claim_digest = record.claim_digest().expect("hash live global claim");
    {
        let mut journal = open(&path).expect("open");
        journal
            .replace_strict_durable(record)
            .expect("install global claim");
    }

    let mut journal = open(&path).expect("restart without caller claim digest");
    assert_eq!(
        journal
            .remove_exact_global_admission_binding_strict_durable(&key)
            .expect("remove reconstructed global claim"),
        QueuePlanJournalExactRemoveResult::Removed
    );
    assert_replay_empty(&journal, "replay global binding removal");
    let frames = read_frames(&path, limits(64)).expect("read exact removal frames");
    assert!(matches!(
        frames.last(),
        Some(QueuePlanJournalFrameV4::Remove {
            entrypoint_hash: removed_entrypoint_hash,
            plan_digest: removed_plan_digest,
            claim_digest: removed_claim_digest,
        }) if *removed_entrypoint_hash == entrypoint_hash
            && *removed_plan_digest == plan_digest
            && *removed_claim_digest == live_claim_digest
    ));
    let removed_len = path.metadata().expect("removed metadata").len();
    assert_eq!(
        journal
            .remove_exact_global_admission_binding_strict_durable(&key)
            .expect("repeat reconstructed global removal"),
        QueuePlanJournalExactRemoveResult::AlreadyAbsent
    );
    assert_eq!(
        path.metadata().expect("idempotent metadata").len(),
        removed_len,
        "AlreadyAbsent must append no second tombstone"
    );
}

#[test]
fn exact_global_binding_batch_tombstone_is_atomic_and_constant_scan() {
    const RECORDS: usize = 128;

    let (_dir, path) = temp_journal("exact-global-binding-batch.norito");
    let batch_limits = limits(RECORDS);
    let mut records = Vec::with_capacity(RECORDS);
    let mut keys = Vec::with_capacity(RECORDS);
    let mut journal = QueuePlanJournal::open_with_limits(&path, batch_limits, true).expect("open");
    let mut flush = QueuePlanJournalFlush::default();
    for index in 0..RECORDS {
        let (record, binding) =
            globally_bound_record(&format!("exact-global-binding-batch-{index}"));
        keys.push(reservation_key_for_record(
            &record,
            binding.canonical_hash(),
        ));
        flush = flush.combine(
            journal
                .put_deferred_flush(record.clone())
                .expect("append global batch claim"),
        );
        records.push(record);
    }
    journal
        .flush_deferred(flush)
        .expect("flush global batch claims");
    journal.reset_replay_scan_count();

    let outcomes = journal
        .remove_exact_global_admission_bindings_strict_durable(&keys)
        .expect("remove exact global batch");

    assert_eq!(
        outcomes,
        vec![QueuePlanJournalExactRemoveResult::Removed; RECORDS]
    );
    assert_eq!(
        journal.replay_scan_count(),
        1,
        "batch validation must reconstruct the journal exactly once"
    );
    let frames = read_frames(&path, batch_limits).expect("read atomic batch frames");
    let Some(QueuePlanJournalFrameV4::RemoveBatch(removals)) = frames.last() else {
        panic!("the complete removal set must be one atomic RemoveBatch frame");
    };
    assert_eq!(removals.len(), RECORDS);
    assert_eq!(
        removals
            .iter()
            .map(|removal| removal.entrypoint_hash.clone())
            .collect::<Vec<_>>(),
        keys.iter()
            .map(|key| key.entrypoint_hash.clone())
            .collect::<Vec<_>>()
    );
    let removed_len = path.metadata().expect("removed metadata").len();
    drop(journal);

    let mut journal =
        QueuePlanJournal::open_with_limits(&path, batch_limits, true).expect("restart");
    journal.reset_replay_scan_count();
    assert_eq!(
        journal
            .remove_exact_global_admission_bindings_strict_durable(&keys)
            .expect("retry exact durable batch"),
        vec![QueuePlanJournalExactRemoveResult::AlreadyAbsent; RECORDS]
    );
    assert_eq!(
        journal.replay_scan_count(),
        1,
        "exact tombstone retry must remain one bounded replay scan"
    );
    assert_eq!(
        path.metadata().expect("retry metadata").len(),
        removed_len,
        "an exactly tombstoned retry must append no second batch"
    );
    assert!(journal.replay().expect("replay removed batch").is_empty());
}

#[test]
fn exact_global_binding_batch_rejects_duplicate_absent_and_aba_without_append() {
    let (_dir, path) = temp_journal("exact-global-binding-batch-rejections.norito");
    let (first, first_binding) = globally_bound_record("batch-rejection-first");
    let first_key = reservation_key_for_record(&first, first_binding.canonical_hash());
    let (second, second_binding) = globally_bound_record("batch-rejection-second");
    let second_key = reservation_key_for_record(&second, second_binding.canonical_hash());
    let (absent, absent_binding) = globally_bound_record("batch-rejection-absent");
    let absent_key = reservation_key_for_record(&absent, absent_binding.canonical_hash());
    let mut journal = open(&path).expect("open");
    journal
        .replace_strict_durable(first.clone())
        .expect("install first global claim");
    journal
        .replace_strict_durable(second.clone())
        .expect("install second global claim");

    let before_duplicate = fs::read(&path).expect("read duplicate baseline");
    let duplicate_error = journal
        .remove_exact_global_admission_bindings_strict_durable(&[first_key, first_key])
        .expect_err("duplicate batch key must fail closed");
    assert_eq!(duplicate_error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read duplicate rejection"),
        before_duplicate
    );

    let absent_error = journal
        .remove_exact_global_admission_bindings_strict_durable(&[first_key, absent_key])
        .expect_err("unproven absent batch key must reject the complete batch");
    assert_eq!(absent_error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read absent rejection"),
        before_duplicate,
        "a valid key preceding an absent key must not be partially tombstoned"
    );

    let mut replacement = first.clone();
    replacement.enqueue_timestamp_ms = replacement.enqueue_timestamp_ms.saturating_add(1);
    let replacement_binding = admission_binding_for_record(&replacement);
    assert_ne!(
        replacement_binding.canonical_hash(),
        first_binding.canonical_hash()
    );
    journal
        .replace_strict_durable(replacement.clone())
        .expect("install same-entrypoint ABA replacement");
    let before_aba = fs::read(&path).expect("read ABA baseline");
    let aba_error = journal
        .remove_exact_global_admission_bindings_strict_durable(&[second_key, first_key])
        .expect_err("stale ABA key must reject the complete batch");
    assert_eq!(aba_error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read ABA rejection"),
        before_aba,
        "a valid key preceding an ABA key must not be partially tombstoned"
    );
    let replayed = journal.replay().expect("replay rejected batch claims");
    assert_eq!(replayed.len(), 2);
    assert!(replayed.contains(&replacement));
    assert!(replayed.contains(&second));

    let (retry_original, retry_binding) = globally_bound_record("batch-retry-then-put");
    let retry_key = reservation_key_for_record(&retry_original, retry_binding.canonical_hash());
    journal
        .replace_strict_durable(retry_original.clone())
        .expect("install retry original");
    assert_eq!(
        journal
            .remove_exact_global_admission_bindings_strict_durable(&[retry_key])
            .expect("tombstone retry original"),
        vec![QueuePlanJournalExactRemoveResult::Removed]
    );
    let mut retry_replacement = retry_original;
    retry_replacement.enqueue_timestamp_ms =
        retry_replacement.enqueue_timestamp_ms.saturating_add(1);
    journal
        .replace_strict_durable(retry_replacement)
        .expect("install later ABA owner");
    let before_later_put = fs::read(&path).expect("read later-Put baseline");
    let retry_error = journal
        .remove_exact_global_admission_bindings_strict_durable(&[retry_key])
        .expect_err("a later Put must invalidate exact tombstone retry provenance");
    assert_eq!(retry_error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read rejected old retry"),
        before_later_put
    );
}

#[test]
fn torn_global_binding_remove_batch_replays_all_live_claims() {
    let (_dir, path) = temp_journal("torn-global-binding-batch.norito");
    let (first, _) = globally_bound_record("torn-batch-first");
    let (second, _) = globally_bound_record("torn-batch-second");
    {
        let mut journal = open(&path).expect("open");
        journal
            .replace_strict_durable(first.clone())
            .expect("install first claim");
        journal
            .replace_strict_durable(second.clone())
            .expect("install second claim");
    }
    let canonical = fs::read(&path).expect("read canonical claims");
    let torn_batch = raw_frame(&QueuePlanJournalFrameV4::RemoveBatch(vec![
        QueuePlanJournalRemovalV4 {
            entrypoint_hash: first.entrypoint_hash.clone(),
            plan_digest: first.plan_digest(),
            claim_digest: first.claim_digest().expect("hash first claim"),
        },
        QueuePlanJournalRemovalV4 {
            entrypoint_hash: second.entrypoint_hash.clone(),
            plan_digest: second.plan_digest(),
            claim_digest: second.claim_digest().expect("hash second claim"),
        },
    ]));
    let mut append = OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("open torn append");
    append
        .write_all(&torn_batch[..torn_batch.len() - 3])
        .expect("append torn batch");
    append.sync_all().expect("sync torn batch");
    drop(append);

    let journal = open(&path).expect("repair torn batch");
    assert_eq!(
        fs::read(&path).expect("read repaired journal"),
        canonical,
        "a batch without its complete commit marker must be truncated as one unit"
    );
    let replayed = replay_records(&journal, "replay repaired batch");
    assert_eq!(replayed, vec![first, second]);
}

#[test]
fn exact_global_binding_tombstone_rejects_wrong_hash_without_append() {
    let (_dir, path) = temp_journal("exact-global-binding-wrong-hash.norito");
    let (record, binding) = globally_bound_record("exact-global-binding-wrong-hash");
    let mut journal = open(&path).expect("open");
    journal
        .replace_strict_durable(record.clone())
        .expect("install global claim");
    let before = fs::read(&path).expect("read live global claim");
    let wrong_binding_hash =
        Hash::new_from_chunks(&[binding.canonical_hash().as_ref(), b"forged-binding-hash"]);
    let key = reservation_key_for_record(&record, wrong_binding_hash);

    let error = journal
        .remove_exact_global_admission_binding_strict_durable(&key)
        .expect_err("wrong canonical binding hash must fail closed");

    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read rejected binding removal"),
        before,
        "binding-hash mismatch must append no tombstone"
    );
    let replayed = replay_records(&journal, "replay retained global claim");
    assert_eq!(replayed, vec![record]);
}

#[test]
fn exact_global_binding_tombstone_rejects_route_mismatch_and_ordinary_claim() {
    let dir = tempfile::tempdir().expect("tempdir");
    let global_path = dir.path().join("exact-global-binding-wrong-route.norito");
    let (global_record, binding) = globally_bound_record("exact-global-binding-wrong-route");
    let mut global_journal = open(&global_path).expect("open global journal");
    global_journal
        .replace_strict_durable(global_record.clone())
        .expect("install global claim");
    let global_before = fs::read(&global_path).expect("read global claim");
    let mut wrong_route_key = reservation_key_for_record(&global_record, binding.canonical_hash());
    wrong_route_key.routing_plan_digest = Hash::new(b"forged-routing-plan-digest");

    let route_error = global_journal
        .remove_exact_global_admission_binding_strict_durable(&wrong_route_key)
        .expect_err("wrong routing-plan digest must fail closed");
    assert_eq!(route_error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&global_path).expect("read rejected route removal"),
        global_before,
        "route mismatch must append no tombstone"
    );
    let replayed = replay_records(&global_journal, "replay retained route owner");
    assert_eq!(replayed, vec![global_record]);

    let ordinary_path = dir.path().join("exact-global-binding-ordinary.norito");
    let ordinary_record = record("exact-global-binding-ordinary");
    let mut ordinary_journal = open(&ordinary_path).expect("open ordinary journal");
    ordinary_journal
        .replace_strict_durable(ordinary_record.clone())
        .expect("install ordinary claim");
    let ordinary_before = fs::read(&ordinary_path).expect("read ordinary claim");
    let ordinary_key = reservation_key_for_record(&ordinary_record, binding.canonical_hash());
    let ordinary_error = ordinary_journal
        .remove_exact_global_admission_binding_strict_durable(&ordinary_key)
        .expect_err("ordinary claim must not reconstruct as a global binding");
    assert_eq!(ordinary_error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&ordinary_path).expect("read rejected ordinary removal"),
        ordinary_before,
        "non-global claim must append no tombstone"
    );
    let replayed = replay_records(&ordinary_journal, "replay retained ordinary owner");
    assert_eq!(replayed, vec![ordinary_record]);
}

#[test]
fn exact_global_binding_tombstone_rejects_same_plan_aba_after_restart() {
    let (_dir, path) = temp_journal("exact-global-binding-same-plan-aba.norito");
    let (original, original_binding) = globally_bound_record("exact-global-binding-same-plan-aba");
    let mut replacement = original.clone();
    replacement.enqueue_timestamp_ms = replacement.enqueue_timestamp_ms.saturating_add(1);
    replacement.global_admission_identity = Some(QueuePlanGlobalAdmissionIdentityV2 {
        version: super::super::QUEUE_PLAN_GLOBAL_ADMISSION_IDENTITY_VERSION_V2,
        chain_id_digest: original_binding.chain_id_digest,
        request_id: original_binding.request_id,
    });
    let replacement_binding = admission_binding_for_record(&replacement);
    assert_eq!(replacement.plan_digest(), original.plan_digest());
    assert_ne!(
        replacement_binding.canonical_hash(),
        original_binding.canonical_hash()
    );
    {
        let mut journal = open(&path).expect("open");
        journal
            .replace_strict_durable(original.clone())
            .expect("install original global claim");
        journal
            .replace_strict_durable(replacement.clone())
            .expect("install same-plan replacement");
        journal.compact(true).expect("compact replacement claim");
    }

    let mut journal = open(&path).expect("restart compacted journal");
    let before = fs::read(&path).expect("read replacement claim");
    let original_key = reservation_key_for_record(&original, original_binding.canonical_hash());
    let error = journal
        .remove_exact_global_admission_binding_strict_durable(&original_key)
        .expect_err("stale same-plan global binding must not delete replacement");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(&path).expect("read rejected stale global removal"),
        before,
        "same-plan ABA mismatch must append no tombstone"
    );
    let replayed = replay_records(&journal, "replay retained replacement");
    assert_eq!(replayed, vec![replacement.clone()]);
    let replacement_key =
        reservation_key_for_record(&replacement, replacement_binding.canonical_hash());
    assert_eq!(
        journal
            .remove_exact_global_admission_binding_strict_durable(&replacement_key)
            .expect("remove exact replacement binding"),
        QueuePlanJournalExactRemoveResult::Removed
    );
}

#[test]
fn exact_strict_tombstone_forces_bounded_preflight_compaction() {
    let (_dir, path) = temp_journal("exact-strict-remove-preflight.norito");
    let original = record("exact-strict-remove-preflight");
    let mut replacement = original.clone();
    replacement.enqueue_timestamp_ms = replacement.enqueue_timestamp_ms.saturating_add(1);
    let bootstrap_len = raw_bootstrap_frame().len();
    let original_len = raw_frame(&QueuePlanJournalFrameV4::Put(original.clone())).len();
    let replacement_len = raw_frame(&QueuePlanJournalFrameV4::Put(replacement.clone())).len();
    let max_file_bytes = bootstrap_len
        .checked_add(original_len)
        .and_then(|bytes| bytes.checked_add(replacement_len))
        .expect("full replacement history");
    let bounded_limits = QueuePlanJournalLimits::new(
        u64::try_from(max_file_bytes).expect("compaction threshold"),
        TEST_MAX_BYTES,
        u64::try_from(max_file_bytes).expect("file limit"),
        1,
    );
    let mut journal =
        QueuePlanJournal::open_with_limits(&path, bounded_limits, true).expect("open");
    journal
        .put_deferred_flush(original)
        .expect("append original owner");
    journal
        .put_deferred_flush(replacement.clone())
        .expect("append replacement owner");
    journal
        .sync_all_with_parent()
        .expect("sync full replacement history");

    assert_eq!(
        remove_exact_record(&mut journal, &replacement, "hash replacement claim")
            .expect("compact before exact tombstone"),
        QueuePlanJournalExactRemoveResult::Removed
    );
    assert_replay_empty(&journal, "replay compacted exact removal");
    assert!(
        path.metadata().expect("compacted removal metadata").len()
            <= u64::try_from(max_file_bytes).expect("file limit")
    );
}

#[test]
fn strict_replace_success_shadows_same_key_and_stays_healthy() {
    let (_dir, path) = temp_journal("strict-success.norito");
    let (mut journal, _original, replacement) =
        seeded_replacement(&path, "strict-success", "initial strict replacement");
    journal
        .replace_strict_durable(replacement.clone())
        .expect("same-key strict replacement");

    assert!(!journal.is_poisoned());
    assert_eq!(journal.replay().expect("replay"), vec![replacement]);
}

#[test]
fn repeated_strict_replacements_compact_boundedly_and_preserve_fifo_ownership() {
    let (_dir, path) = temp_journal("strict-replacement-bounded.norito");
    let mut first = record("strict-replacement-bounded-first");
    let second = record("strict-replacement-bounded-second");
    let bootstrap_bytes = raw_bootstrap_frame().len();
    let first_frame_bytes = raw_frame(&QueuePlanJournalFrameV4::Put(first.clone())).len();
    let second_frame_bytes = raw_frame(&QueuePlanJournalFrameV4::Put(second.clone())).len();
    let compacted_bytes = bootstrap_bytes
        .checked_add(first_frame_bytes)
        .expect("bootstrap plus first frame")
        .checked_add(second_frame_bytes)
        .expect("compacted fixture size");
    let max_file_bytes = compacted_bytes
        .checked_add(first_frame_bytes)
        .expect("one replacement history frame");
    let bounded_limits = QueuePlanJournalLimits::new(
        u64::try_from(compacted_bytes).expect("compaction threshold"),
        TEST_MAX_BYTES,
        u64::try_from(max_file_bytes).expect("journal file limit"),
        2,
    );
    let mut journal =
        QueuePlanJournal::open_with_limits(&path, bounded_limits, true).expect("open");
    journal
        .replace_strict_durable(first.clone())
        .expect("admit first owner");
    journal
        .replace_strict_durable(second.clone())
        .expect("admit second owner");

    for generation in 1..=64_u64 {
        first.enqueue_timestamp_ms = first.enqueue_timestamp_ms.saturating_add(1);
        journal
            .replace_strict_durable(first.clone())
            .unwrap_or_else(|error| {
                panic!("replace generation {generation} within the bounded journal: {error}")
            });
        assert!(
            path.metadata().expect("journal metadata").len()
                <= u64::try_from(compacted_bytes).expect("compacted fixture size"),
            "generation {generation} left replacement history above the compaction threshold"
        );
        assert_eq!(
            journal.replay().expect("replay bounded replacements"),
            vec![first.clone(), second.clone()],
            "same-entrypoint replacement must retain its original FIFO ownership"
        );
    }

    assert_eq!(
        read_frames(&path, bounded_limits).expect("read final compacted frames"),
        vec![
            QueuePlanJournalFrameV4::Put(first),
            QueuePlanJournalFrameV4::Put(second),
        ]
    );
}

#[test]
fn strict_replace_forces_preflight_compaction_after_history_reaches_file_limit() {
    let (_dir, path) = temp_journal("strict-replacement-preflight.norito");
    let mut latest = record("strict-replacement-preflight");
    let bootstrap_bytes = raw_bootstrap_frame().len();
    let frame_bytes = raw_frame(&QueuePlanJournalFrameV4::Put(latest.clone())).len();
    let max_file_bytes = bootstrap_bytes
        .checked_add(frame_bytes.checked_mul(3).expect("three-frame history"))
        .expect("bootstrap plus history");
    let bounded_limits = QueuePlanJournalLimits::new(
        u64::try_from(max_file_bytes).expect("compaction threshold"),
        TEST_MAX_BYTES,
        u64::try_from(max_file_bytes).expect("journal file limit"),
        1,
    );
    let mut journal =
        QueuePlanJournal::open_with_limits(&path, bounded_limits, true).expect("open");
    for generation in 0..3_u64 {
        latest.enqueue_timestamp_ms = latest.enqueue_timestamp_ms.saturating_add(generation);
        journal
            .put_deferred_flush(latest.clone())
            .expect("append replacement-only history");
    }
    journal
        .sync_all_with_parent()
        .expect("sync full replacement history");
    assert_eq!(
        path.metadata().expect("full journal metadata").len(),
        u64::try_from(max_file_bytes).expect("journal file limit")
    );

    latest.enqueue_timestamp_ms = latest.enqueue_timestamp_ms.saturating_add(1);
    journal
        .replace_strict_durable(latest.clone())
        .expect("forced preflight compaction must free replacement capacity");

    assert_eq!(journal.replay().expect("replay replacement"), vec![latest]);
    assert_eq!(
        path.metadata().expect("compacted journal metadata").len(),
        u64::try_from(
            bootstrap_bytes
                .checked_add(frame_bytes.checked_mul(2).expect("two-frame history"))
                .expect("bootstrap plus two-frame history")
        )
        .expect("two-frame history length")
    );
}

#[test]
fn failed_preflight_compaction_is_definitely_not_live_and_faults_the_journal() {
    let (_dir, path) = temp_journal("strict-replacement-preflight-failure.norito");
    let mut latest = record("strict-replacement-preflight-failure");
    let bootstrap_bytes = raw_bootstrap_frame().len();
    let frame_bytes = raw_frame(&QueuePlanJournalFrameV4::Put(latest.clone())).len();
    let max_file_bytes = bootstrap_bytes
        .checked_add(frame_bytes.checked_mul(2).expect("two-frame history"))
        .expect("bootstrap plus history");
    let bounded_limits = QueuePlanJournalLimits::new(
        u64::try_from(max_file_bytes).expect("compaction threshold"),
        TEST_MAX_BYTES,
        u64::try_from(max_file_bytes).expect("journal file limit"),
        1,
    );
    let mut journal =
        QueuePlanJournal::open_with_limits(&path, bounded_limits, true).expect("open");
    journal
        .put_deferred_flush(latest.clone())
        .expect("append first history frame");
    latest.enqueue_timestamp_ms = latest.enqueue_timestamp_ms.saturating_add(1);
    journal
        .put_deferred_flush(latest.clone())
        .expect("append second history frame");
    journal
        .sync_all_with_parent()
        .expect("sync full replacement history");
    journal.inject_fault(QueuePlanJournalTestFault::CompactionAfterTempCreate);

    latest.enqueue_timestamp_ms = latest.enqueue_timestamp_ms.saturating_add(1);
    let error = journal
        .replace_strict_durable(latest)
        .expect_err("preflight compaction fault must reject replacement");

    assert!(!error.is_indeterminate());
    assert!(error.journal_faulted());
    assert!(journal.is_poisoned());
    assert!(path.with_extension("tmp").is_file());
    assert_eq!(
        path.metadata().expect("original journal metadata").len(),
        u64::try_from(max_file_bytes).expect("original journal length"),
        "the incoming replacement cannot enter the authoritative journal before preflight succeeds"
    );
}

#[test]
fn failed_post_durability_compaction_is_indeterminate_and_retains_replacement() {
    let (_dir, path) = temp_journal("strict-replacement-post-compact-failure.norito");
    let original = record("strict-replacement-post-compact-failure");
    let mut replacement = original.clone();
    replacement.enqueue_timestamp_ms = replacement.enqueue_timestamp_ms.saturating_add(1);
    let bootstrap_bytes = raw_bootstrap_frame().len();
    let frame_bytes = raw_frame(&QueuePlanJournalFrameV4::Put(original.clone())).len();
    let bounded_limits = QueuePlanJournalLimits::new(
        u64::try_from(
            bootstrap_bytes
                .checked_add(frame_bytes)
                .expect("bootstrap plus one-frame compaction threshold"),
        )
        .expect("one-frame compaction threshold"),
        TEST_MAX_BYTES,
        u64::try_from(
            bootstrap_bytes
                .checked_add(frame_bytes.checked_mul(2).expect("two-frame journal limit"))
                .expect("bootstrap plus two-frame journal limit"),
        )
        .expect("two-frame journal limit"),
        1,
    );
    let mut journal =
        QueuePlanJournal::open_with_limits(&path, bounded_limits, true).expect("open");
    journal
        .replace_strict_durable(original.clone())
        .expect("seed owner");
    journal.inject_fault(QueuePlanJournalTestFault::CompactionAfterTempCreate);

    let error = journal
        .replace_strict_durable(replacement.clone())
        .expect_err("post-durability compaction fault must require reconciliation");

    assert!(error.is_indeterminate());
    assert!(error.journal_faulted());
    assert!(journal.is_poisoned());
    assert!(path.with_extension("tmp").is_file());
    assert_eq!(
        read_frames(&path, bounded_limits).expect("read authoritative append history"),
        vec![
            QueuePlanJournalFrameV4::Put(original),
            QueuePlanJournalFrameV4::Put(replacement),
        ],
        "the durably appended replacement remains in the authoritative pre-compaction history"
    );
}

#[test]
fn strict_replace_accepts_exact_single_frame_capacity() {
    let (_dir, path) = temp_journal("strict-capacity.norito");
    let expected = record("strict-capacity");
    let put_bytes = raw_frame(&QueuePlanJournalFrameV4::Put(expected.clone()));
    let max_file_bytes = u64::try_from(
        raw_bootstrap_frame()
            .len()
            .checked_add(put_bytes.len())
            .expect("bootstrap plus Put frame"),
    )
    .expect("bootstrap plus Put frame length");
    let strict_limits = QueuePlanJournalLimits::new(
        u64::try_from(raw_bootstrap_frame().len()).expect("bootstrap length"),
        TEST_MAX_BYTES,
        max_file_bytes,
        64,
    );
    let mut journal = QueuePlanJournal::open_with_limits(&path, strict_limits, true).expect("open");

    journal
        .replace_strict_durable(expected.clone())
        .expect("one exact replacement frame must fit");

    assert!(!journal.is_poisoned());
    assert_eq!(path.metadata().expect("metadata").len(), max_file_bytes);
    assert_eq!(journal.replay().expect("replay"), vec![expected]);
}

#[test]
fn strict_replace_prewrite_failure_is_definitely_not_live_and_healthy() {
    let (_dir, path) = temp_journal("strict-prewrite.norito");
    let expected = record("strict-prewrite");
    let mut journal = open(&path).expect("open");
    journal.inject_fault(QueuePlanJournalTestFault::ReplaceBeforeAppend);

    let error = journal
        .replace_strict_durable(expected)
        .expect_err("prewrite replacement must fail");

    assert!(!error.is_indeterminate());
    assert!(!error.journal_faulted());
    assert!(!journal.is_poisoned());
    assert_eq!(
        path.metadata().expect("metadata").len(),
        u64::try_from(raw_bootstrap_frame().len()).expect("bootstrap length")
    );
    drop(journal);
    assert_replay_empty(
        &open(&path).expect("reopen after prewrite failure"),
        "replay after prewrite failure",
    );
}

#[test]
fn strict_replace_partial_write_is_indeterminate_and_repairs_to_prior_owner() {
    let (_dir, path) = temp_journal("strict-partial.norito");
    let (mut journal, original, replacement) =
        seeded_replacement(&path, "strict-partial", "seed original owner");
    journal.inject_fault(QueuePlanJournalTestFault::ReplacePartialWrite);

    let error = journal
        .replace_strict_durable(replacement)
        .expect_err("partial replacement must fail");

    assert!(error.is_indeterminate());
    assert!(error.journal_faulted());
    assert!(journal.is_poisoned());
    drop(journal);
    let replayed = replay_records(&open(&path).expect("repair"), "replay");
    assert_eq!(replayed, vec![original]);
}

#[test]
fn staged_uncommitted_replace_faults_repair_to_prior_owner() {
    for fault in [
        QueuePlanJournalTestFault::ReplaceHeaderFullTear,
        QueuePlanJournalTestFault::ReplaceAfterBodySync,
        QueuePlanJournalTestFault::ReplaceCommitPartialWrite,
    ] {
        let (_dir, path) = temp_journal(&format!("strict-staged-{fault:?}.norito"));
        let (mut journal, original, replacement) = seeded_replacement(
            &path,
            &format!("strict-staged-{fault:?}"),
            "seed original owner",
        );
        journal.inject_fault(fault);

        let error = journal
            .replace_strict_durable(replacement)
            .expect_err("uncommitted staged replacement must fail");

        assert!(error.is_indeterminate(), "fault={fault:?}");
        assert!(error.journal_faulted(), "fault={fault:?}");
        assert!(journal.is_poisoned(), "fault={fault:?}");
        drop(journal);
        assert_eq!(
            open(&path)
                .unwrap_or_else(|error| panic!("repair {fault:?}: {error}"))
                .replay()
                .expect("replay repaired staged write"),
            vec![original],
            "fault={fault:?}"
        );
    }
}

#[test]
fn first_strict_replace_partial_write_repairs_to_durable_bootstrap() {
    let (_dir, path) = temp_journal("strict-first-partial.norito");
    let mut journal = open(&path).expect("open");
    journal.inject_fault(QueuePlanJournalTestFault::ReplacePartialWrite);

    let error = journal
        .replace_strict_durable(record("strict-first-partial"))
        .expect_err("partial first replacement must fail");

    assert!(error.is_indeterminate());
    assert!(error.journal_faulted());
    assert!(journal.is_poisoned());
    drop(journal);
    let repaired = open(&path).expect("repair first replacement");
    assert_replay_empty(&repaired, "replay repaired first replacement");
    drop(repaired);
    assert_eq!(
        fs::read(&path).expect("read repaired first replacement"),
        raw_bootstrap_frame()
    );
}

#[test]
fn strict_replace_complete_write_ambiguity_replays_new_owner_after_restart() {
    let (_dir, path) = temp_journal("strict-full-write.norito");
    let (mut journal, _original, replacement) =
        seeded_replacement(&path, "strict-full-write", "seed original owner");
    journal.inject_fault(QueuePlanJournalTestFault::ReplaceAfterFullWrite);

    let error = journal
        .replace_strict_durable(replacement.clone())
        .expect_err("complete replacement append ambiguity must fail");

    assert!(error.is_indeterminate());
    assert!(journal.is_poisoned());
    drop(journal);
    let first_restart = open(&path).expect("first restart adopts complete replacement");
    let replayed = replay_records(&first_restart, "first restart replay");
    assert_eq!(replayed, vec![replacement.clone()]);
    drop(first_restart);
    assert_eq!(
        replay_records(
            &open(&path).expect("second restart after adopted-byte synchronization"),
            "second restart replay",
        ),
        vec![replacement],
    );
}

#[test]
fn startup_adopts_and_resynchronizes_complete_presync_remove_before_second_restart() {
    let (_dir, path) = temp_journal("adopt-complete-presync-remove.norito");
    let owner = record("adopt-complete-presync-remove");
    let mut journal = open(&path).expect("open");
    journal
        .replace_strict_durable(owner.clone())
        .expect("seed durable owner");
    drop(journal);

    let plan_digest = owner.plan_digest();
    let entrypoint_hash = owner.entrypoint_hash;
    let remove = raw_frame(&QueuePlanJournalFrameV4::Remove {
        entrypoint_hash,
        plan_digest,
        claim_digest: owner.claim_digest().expect("hash owner claim"),
    });
    let mut append = OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("open unsynchronized Remove append");
    append
        .write_all(&remove)
        .expect("write complete Remove before file synchronization");
    drop(append);

    let first_restart = open(&path).expect("first restart adopts complete Remove");
    assert_replay_empty(&first_restart, "first restart replay");
    drop(first_restart);
    assert_replay_empty(
        &open(&path).expect("second restart after adopted Remove synchronization"),
        "second restart replay",
    );
}

#[test]
fn strict_replace_sync_failure_is_indeterminate_and_replays_new_owner() {
    let (_dir, path) = temp_journal("strict-sync.norito");
    let (mut journal, _original, replacement) =
        seeded_replacement(&path, "strict-sync", "seed original owner");
    journal.inject_fault(QueuePlanJournalTestFault::ReplaceSync);

    let error = journal
        .replace_strict_durable(replacement.clone())
        .expect_err("replacement sync must fail");

    assert!(error.is_indeterminate());
    assert!(journal.is_poisoned());
    drop(journal);
    let replayed = replay_records(&open(&path).expect("reopen"), "replay");
    assert_eq!(replayed, vec![replacement]);
}

#[test]
fn strict_replace_parent_sync_failure_is_indeterminate_and_replays_new_owner() {
    let (_dir, path) = temp_journal("strict-parent-sync.norito");
    let (mut journal, _original, replacement) =
        seeded_replacement(&path, "strict-parent-sync", "seed original owner");
    journal.inject_fault(QueuePlanJournalTestFault::ReplaceParentSync);

    let error = journal
        .replace_strict_durable(replacement.clone())
        .expect_err("replacement parent sync must fail");

    assert!(error.is_indeterminate());
    assert!(error.journal_faulted());
    assert!(journal.is_poisoned());
    drop(journal);
    let replayed = replay_records(&open(&path).expect("reopen"), "replay");
    assert_eq!(replayed, vec![replacement]);
}

#[test]
fn general_parent_sync_failure_poisoned_until_restart_recovery() {
    let (_dir, path) = temp_journal("general-parent-sync.norito");
    let expected = record("general-parent-sync");
    let mut journal = open(&path).expect("open");
    journal
        .put_deferred_flush(expected.clone())
        .expect("append deferred fixture");
    journal.inject_fault(QueuePlanJournalTestFault::GeneralParentSync);

    journal
        .sync_all_with_parent()
        .expect_err("general parent sync must fail");

    assert!(journal.is_poisoned());
    drop(journal);
    let replayed = replay_records(&open(&path).expect("reopen"), "replay");
    assert_eq!(replayed, vec![expected]);
}

#[test]
fn initial_truncated_v4_header_fails_closed_without_rewrite() {
    let frame = raw_frame(&QueuePlanJournalFrameV4::Put(record(
        "initial-header-prefix",
    )));
    let header_len = usize::try_from(FRAME_HEADER_BYTES).expect("header");

    for cut in 1..header_len {
        let (_dir, path) = temp_journal(&format!("initial-prefix-{cut}.norito"));
        let prefix = frame[..cut].to_vec();
        fs::write(&path, &prefix).expect("write initial header prefix");

        let error = open(&path)
            .err()
            .expect("an initial truncated header must fail closed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "cut={cut}");
        assert_eq!(
            fs::read(&path).expect("retain initial prefix"),
            prefix,
            "cut={cut}"
        );
    }
}

#[test]
fn every_ambiguous_initial_magic_prefix_fails_closed_without_rewrite() {
    let layouts: [(&str, &[u8]); 3] = [
        ("v4", &QUEUE_PLAN_JOURNAL_FRAME_MAGIC),
        ("legacy-v2", b"IRQPJNL2"),
        ("unknown", b"UNKNOWN!"),
    ];
    for (layout, magic) in layouts {
        for cut in 1..=7 {
            let (_dir, path) = temp_journal(&format!("initial-{layout}-prefix-{cut}.norito"));
            let prefix = magic[..cut].to_vec();
            fs::write(&path, &prefix).expect("write ambiguous initial prefix");

            let error = open(&path)
                .err()
                .expect("an ambiguous initial prefix must fail closed");
            assert_eq!(
                error.kind(),
                io::ErrorKind::InvalidData,
                "layout={layout}, cut={cut}"
            );
            assert_eq!(
                fs::read(&path).expect("retain ambiguous initial prefix"),
                prefix,
                "layout={layout}, cut={cut}"
            );
        }
    }
}

#[test]
fn headerless_complete_v4_operation_header_fails_closed_without_rewrite() {
    let frame = raw_frame(&QueuePlanJournalFrameV4::Put(record(
        "complete-initial-v4-header",
    )));
    let header_len = usize::try_from(FRAME_HEADER_BYTES).expect("header");
    let (_dir, path) = temp_journal("complete-initial-v4-header.norito");
    let bytes = frame[..header_len].to_vec();
    fs::write(&path, &bytes).expect("write complete headerless V4 operation header");

    assert_invalid_open(
        &path,
        "headerless V4 operation must not bootstrap implicitly",
    );
    assert_eq!(fs::read(&path).expect("retain headerless evidence"), bytes);
}

#[test]
fn duplicate_or_wrong_bootstrap_fails_closed_without_rewrite() {
    let mut duplicate = raw_bootstrap_frame();
    duplicate.extend_from_slice(&raw_bootstrap_frame());
    let wrong = raw_frame(&QueuePlanJournalFrameV4::Bootstrap {
        version: QUEUE_PLAN_JOURNAL_VERSION,
        format_digest: Hash::new(b"wrong-bootstrap-domain"),
    });

    for (case, bytes) in [("duplicate", duplicate), ("wrong", wrong)] {
        let (_dir, path) = temp_journal(&format!("bootstrap-{case}.norito"));
        fs::write(&path, &bytes).expect("write invalid bootstrap fixture");

        let error = open(&path)
            .err()
            .expect("invalid bootstrap layout must fail closed");

        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "case={case}");
        assert_eq!(
            fs::read(&path).expect("retain invalid bootstrap evidence"),
            bytes,
            "case={case}"
        );
    }
}

#[test]
fn every_canonical_bootstrap_temp_prefix_recovers_to_one_durable_marker() {
    let (_dir, path) = temp_journal("bootstrap-prefix-recovery.norito");
    let temporary = path.with_extension("bootstrap.tmp");
    let bootstrap = raw_bootstrap_frame();

    for cut in 0..=bootstrap.len() {
        fs::write(&path, []).expect("reset empty canonical journal");
        fs::write(&temporary, &bootstrap[..cut]).expect("write bootstrap temp prefix");

        let journal = open(&path)
            .unwrap_or_else(|error| panic!("recover exact bootstrap prefix at cut {cut}: {error}"));
        assert!(
            journal
                .replay()
                .expect("replay bootstrapped journal")
                .is_empty(),
            "cut={cut}"
        );
        drop(journal);
        assert_eq!(
            fs::read(&path).expect("read canonical bootstrap"),
            bootstrap,
            "cut={cut}"
        );
        assert!(!temporary.exists(), "cut={cut}");
    }
}

#[test]
fn staged_bootstrap_temp_tears_rebuild_to_one_durable_marker() {
    let bootstrap = raw_bootstrap_frame();
    let header = usize::try_from(FRAME_HEADER_BYTES).expect("header");
    let commit_start = bootstrap
        .len()
        .checked_sub(QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len())
        .expect("commit start");
    let checksum_start = commit_start
        .checked_sub(Hash::LENGTH)
        .expect("checksum start");
    let mut body = bootstrap.clone();
    body[header] ^= 0x80;
    body[commit_start..].fill(0);

    let mut checksum = bootstrap.clone();
    checksum[checksum_start] ^= 0x80;
    checksum[commit_start..].fill(0);

    let mut commit = bootstrap.clone();
    commit[commit_start..].fill(0);
    let cases = [
        ("header", vec![0xA5_u8; header]),
        ("body", body),
        ("checksum", checksum),
        ("commit", commit),
    ];

    for (case, torn) in cases {
        let (_dir, path) = temp_journal(&format!("bootstrap-{case}-tear.norito"));
        let temporary = path.with_extension("bootstrap.tmp");
        fs::write(&path, []).expect("write empty canonical");
        fs::write(&temporary, torn).expect("write staged bootstrap tear");

        let journal = open(&path)
            .unwrap_or_else(|error| panic!("recover staged bootstrap {case} tear: {error}"));
        assert!(journal.replay().expect("replay bootstrap").is_empty());
        drop(journal);
        assert_eq!(
            fs::read(&path).expect("read rebuilt bootstrap"),
            bootstrap,
            "case={case}"
        );
        assert!(!temporary.exists(), "case={case}");
    }
}

#[test]
fn committed_noncanonical_bootstrap_temp_is_retained_and_fails_closed() {
    let (_dir, path) = temp_journal("bootstrap-committed-corrupt.norito");
    let temporary = path.with_extension("bootstrap.tmp");
    fs::write(&path, []).expect("write empty canonical");
    let mut corrupt = raw_bootstrap_frame();
    let payload_offset = usize::try_from(FRAME_HEADER_BYTES).expect("header");
    corrupt[payload_offset] ^= 0x80;
    fs::write(&temporary, &corrupt).expect("write committed corrupt bootstrap temp");

    assert_invalid_open(&path, "committed noncanonical bootstrap must fail closed");
    assert!(fs::read(&path).expect("retain canonical").is_empty());
    assert_eq!(
        fs::read(&temporary).expect("retain committed corrupt temp"),
        corrupt
    );
}

#[test]
fn malformed_bootstrap_temp_is_retained_and_fails_closed() {
    let (_dir, path) = temp_journal("bootstrap-malformed-temp.norito");
    let temporary = path.with_extension("bootstrap.tmp");
    fs::write(&path, []).expect("write empty canonical journal");
    let malformed = b"not-a-v4-bootstrap-longer-than-one-staged-header".to_vec();
    fs::write(&temporary, &malformed).expect("write malformed bootstrap temp");

    assert_invalid_open(&path, "malformed bootstrap temp must fail closed");
    assert_eq!(
        fs::read(&path).expect("retain empty canonical"),
        Vec::<u8>::new()
    );
    assert_eq!(
        fs::read(&temporary).expect("retain malformed bootstrap evidence"),
        malformed
    );
}

#[test]
fn every_first_put_prefix_after_bootstrap_repairs_to_the_marker() {
    let (_dir, path) = temp_journal("first-put-prefix-recovery.norito");
    let bootstrap = raw_bootstrap_frame();
    let first = record("first-put-prefix-recovery");
    let put = raw_frame(&QueuePlanJournalFrameV4::Put(first));

    for cut in 1..put.len() {
        let mut bytes = bootstrap.clone();
        bytes.extend_from_slice(&put[..cut]);
        fs::write(&path, bytes).expect("write torn first Put");

        let journal =
            open(&path).unwrap_or_else(|error| panic!("repair first Put at cut {cut}: {error}"));
        assert!(
            journal
                .replay()
                .expect("replay repaired first Put")
                .is_empty(),
            "cut={cut}"
        );
        drop(journal);
        assert_eq!(
            fs::read(&path).expect("read repaired journal"),
            bootstrap,
            "cut={cut}"
        );
    }
}

#[test]
fn corrupt_initial_v4_version_and_length_guard_fail_without_rewrite() {
    let frame = raw_frame(&QueuePlanJournalFrameV4::Put(record(
        "corrupt-initial-v4-header",
    )));
    let header_len = usize::try_from(FRAME_HEADER_BYTES).expect("header");
    let version_offset = QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len();
    let guard_offset = version_offset + 2 + 4;
    let mut wrong_version = frame[..header_len].to_vec();
    wrong_version[version_offset] ^= 0x01;
    let mut wrong_guard = frame[..header_len].to_vec();
    wrong_guard[guard_offset] ^= 0x01;

    for (case, bytes) in [("version", wrong_version), ("length-guard", wrong_guard)] {
        let (_dir, path) = temp_journal(&format!("corrupt-initial-{case}.norito"));
        fs::write(&path, &bytes).expect("write corrupt complete header");

        let error = open(&path)
            .err()
            .expect("corrupt complete header must fail closed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "case={case}");
        assert_eq!(
            fs::read(&path).expect("retain corrupt complete header"),
            bytes,
            "case={case}"
        );
    }
}

#[test]
fn every_recognizable_terminal_v4_prefix_is_repaired_after_valid_frame() {
    let committed = record("committed-before-terminal-prefix");
    let terminal = record("terminal-prefix");
    let committed_frame = raw_frame(&QueuePlanJournalFrameV4::Put(committed.clone()));
    let terminal_frame = raw_frame(&QueuePlanJournalFrameV4::Put(terminal.clone()));
    let payload_len = terminal_frame.len()
        - usize::try_from(FRAME_HEADER_BYTES + FRAME_TRAILER_BYTES)
            .expect("constant frame overhead");
    let cuts = [
        1,
        QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len() - 1,
        QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len() + 1,
        usize::try_from(FRAME_HEADER_BYTES).expect("header") - 1,
        usize::try_from(FRAME_HEADER_BYTES).expect("header"),
        usize::try_from(FRAME_HEADER_BYTES).expect("header") + payload_len / 2,
        terminal_frame.len() - QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len() / 2,
        terminal_frame.len() - 1,
    ];

    for cut in cuts {
        let (_dir, path) = temp_journal(&format!("prefix-{cut}.norito"));
        let mut bytes = raw_bootstrap_frame();
        bytes.extend_from_slice(&committed_frame);
        bytes.extend_from_slice(&terminal_frame[..cut]);
        fs::write(&path, bytes).expect("write terminal prefix");

        let mut journal = open(&path).expect("repair recognizable prefix");
        assert_eq!(
            path.metadata().expect("metadata").len(),
            u64::try_from(
                raw_bootstrap_frame()
                    .len()
                    .checked_add(committed_frame.len())
                    .expect("bootstrap plus committed frame")
            )
            .expect("committed frame length"),
            "cut={cut}"
        );
        assert_eq!(
            journal.replay().expect("replay committed frame"),
            vec![committed.clone()],
            "cut={cut}"
        );
        journal
            .replace_strict_durable(terminal.clone())
            .expect("append after repair");
        assert_eq!(
            journal.replay().expect("replay"),
            vec![committed.clone(), terminal.clone()],
            "cut={cut}"
        );
    }
}

#[test]
fn arbitrary_phase_one_header_tears_are_repaired_after_valid_history() {
    let committed_record = record("committed-before-garbage-header");
    let committed = raw_frame(&QueuePlanJournalFrameV4::Put(committed_record.clone()));
    let header = usize::try_from(FRAME_HEADER_BYTES).expect("header length");
    for tear_len in [1, header / 2, header.saturating_sub(1), header] {
        let (_dir, path) = temp_journal(&format!("terminal-garbage-header-{tear_len}.norito"));
        let mut expected = raw_bootstrap_frame();
        expected.extend_from_slice(&committed);
        let mut bytes = expected.clone();
        bytes.resize(bytes.len() + tear_len, 0xA5);
        fs::write(&path, bytes).expect("write full-length torn header");

        let journal = open(&path)
            .unwrap_or_else(|error| panic!("repair {tear_len}-byte header tear: {error}"));
        assert_eq!(
            journal.replay().expect("replay committed owner"),
            vec![committed_record.clone()],
            "tear_len={tear_len}"
        );
        drop(journal);
        assert_eq!(
            fs::read(&path).expect("read repaired journal"),
            expected,
            "tear_len={tear_len}"
        );
    }
}

#[test]
fn terminal_invalid_layouts_longer_than_one_header_do_not_truncate_valid_v4_history() {
    let committed = raw_frame(&QueuePlanJournalFrameV4::Put(record(
        "committed-before-invalid-tail",
    )));
    let header = usize::try_from(FRAME_HEADER_BYTES).expect("header length");
    for (case, prefix) in [("legacy-v2", b"IRQPJNL2"), ("unknown", b"UNKNOWN!")] {
        let (_dir, path) = temp_journal(&format!("terminal-{case}.norito"));
        let mut suffix = prefix.to_vec();
        suffix.resize(header.saturating_add(1), 0x5A);
        let mut bytes = raw_bootstrap_frame();
        bytes.extend_from_slice(&committed);
        bytes.extend_from_slice(&suffix);
        fs::write(&path, &bytes).expect("write invalid terminal prefix");

        let error = open(&path)
            .err()
            .expect("invalid terminal prefix must fail closed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "case={case}");
        assert_eq!(
            fs::read(&path).expect("retain complete journal bytes"),
            bytes,
            "case={case}"
        );
    }
}

#[test]
fn truncate_file_sync_then_parent_failure_is_restart_idempotent() {
    let (_dir, path) = temp_journal("truncate-parent-failure.norito");
    let frame = raw_frame(&QueuePlanJournalFrameV4::Put(record("truncate-parent")));
    let bootstrap = raw_bootstrap_frame();
    let mut bytes = bootstrap.clone();
    bytes.extend_from_slice(&frame[..frame.len() / 2]);
    fs::write(&path, bytes).expect("write recognizable torn frame");
    let mut file = open_regular_read_write(&path).expect("open torn journal");

    let bootstrap_len = u64::try_from(bootstrap.len()).expect("bootstrap length");
    let error = truncate_journal_tail_with_parent_sync(&mut file, bootstrap_len, &path, |_path| {
        Err(io::Error::other(
            "injected parent failure after truncate file sync",
        ))
    })
    .expect_err("parent sync must fail after durable truncation");

    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(file.metadata().expect("metadata").len(), bootstrap_len);
    drop(file);
    assert_replay_empty(
        &open(&path).expect("restart retries parent durability"),
        "replay",
    );
}

#[test]
fn nonempty_legacy_v1_layout_fails_closed_without_rewrite() {
    let (_dir, path) = temp_journal("legacy-v1.norito");
    let legacy_payload = norito::to_bytes(&record("legacy")).expect("legacy-ish payload");
    let mut legacy = u32::try_from(legacy_payload.len())
        .expect("payload length")
        .to_le_bytes()
        .to_vec();
    legacy.extend_from_slice(&legacy_payload);
    fs::write(&path, &legacy).expect("write legacy");

    let error = open(&path).err().expect("legacy must fail");

    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(fs::read(&path).expect("retain legacy"), legacy);

    let v2_path = _dir.path().join("legacy-v2.norito");
    let v2_prefix = b"IRQPJNL2";
    fs::write(&v2_path, v2_prefix).expect("write recognizable V2 prefix");
    assert_invalid_open(&v2_path, "first-release V4 must reject V2 persistence");
    assert_eq!(
        fs::read(&v2_path).expect("retain legacy V2 bytes"),
        v2_prefix
    );
}

#[test]
fn complete_corruption_and_unsupported_versions_fail_without_truncation() {
    let valid = raw_frame(&QueuePlanJournalFrameV4::Put(record("corrupt")));
    let payload_offset = usize::try_from(FRAME_HEADER_BYTES).expect("header");
    let cases = [
        {
            let mut bytes = valid.clone();
            bytes[payload_offset] ^= 0x80;
            ("payload", bytes)
        },
        {
            let mut bytes = valid.clone();
            let checksum_offset =
                bytes.len() - QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len() - Hash::LENGTH;
            bytes[checksum_offset] ^= 0x80;
            ("checksum", bytes)
        },
        {
            let mut bytes = valid.clone();
            bytes[QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len()] ^= 0x01;
            ("outer-version", bytes)
        },
        {
            let mut bytes = valid.clone();
            let len_offset = QUEUE_PLAN_JOURNAL_FRAME_MAGIC.len() + 2;
            bytes[len_offset] ^= 0x01;
            ("length-guard", bytes)
        },
        (
            "norito",
            encode_payload(&[0xA5, 0x5A, 0xC3], 3).expect("encode invalid Norito payload"),
        ),
        {
            let mut unsupported = record("unsupported-record");
            unsupported.version = QUEUE_PLAN_JOURNAL_VERSION + 1;
            (
                "record-version",
                raw_frame(&QueuePlanJournalFrameV4::Put(unsupported)),
            )
        },
    ];

    for (label, corrupt_frame) in cases {
        let (_dir, path) = temp_journal(&format!("{label}.norito"));
        let mut bytes = raw_bootstrap_frame();
        bytes.extend_from_slice(&corrupt_frame);
        fs::write(&path, &bytes).expect("write corrupt case");
        assert!(open(&path).is_err(), "{label} must fail closed");
        assert_eq!(fs::read(&path).expect("retain evidence"), bytes, "{label}");
    }
}

#[test]
fn full_length_uncommitted_body_checksum_and_marker_tears_truncate_only_terminal_frame() {
    let committed_record = record("committed-before-full-length-tear");
    let committed = raw_frame(&QueuePlanJournalFrameV4::Put(committed_record.clone()));
    let terminal = raw_frame(&QueuePlanJournalFrameV4::Put(record(
        "full-length-uncommitted-terminal",
    )));
    let header = usize::try_from(FRAME_HEADER_BYTES).expect("header");
    let commit_start = terminal
        .len()
        .checked_sub(QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len())
        .expect("commit start");
    let checksum_start = commit_start
        .checked_sub(Hash::LENGTH)
        .expect("checksum start");
    let mut body_tear = terminal.clone();
    body_tear[header] ^= 0x80;
    body_tear[commit_start..].fill(0);

    let mut checksum_tear = terminal.clone();
    checksum_tear[checksum_start] ^= 0x80;
    checksum_tear[commit_start..].fill(0);

    let mut marker_tear = terminal;
    marker_tear[commit_start..].fill(0);
    let cases = [
        ("body", body_tear),
        ("checksum", checksum_tear),
        ("commit", marker_tear),
    ];

    for (case, torn) in cases {
        let (_dir, path) = temp_journal(&format!("full-length-{case}-tear.norito"));
        let mut expected = raw_bootstrap_frame();
        expected.extend_from_slice(&committed);
        let mut bytes = expected.clone();
        bytes.extend_from_slice(&torn);
        fs::write(&path, bytes).expect("write full-length staged tear");

        let journal =
            open(&path).unwrap_or_else(|error| panic!("repair full-length {case} tear: {error}"));
        assert_eq!(
            journal.replay().expect("replay committed owner"),
            vec![committed_record.clone()],
            "case={case}"
        );
        drop(journal);
        assert_eq!(
            fs::read(&path).expect("read repaired history"),
            expected,
            "case={case}"
        );
    }
}

#[test]
fn invalid_commit_marker_is_never_repaired_in_the_middle_of_history() {
    let mut invalid = raw_frame(&QueuePlanJournalFrameV4::Put(record(
        "mid-history-invalid-commit",
    )));
    let commit_start = invalid
        .len()
        .checked_sub(QUEUE_PLAN_JOURNAL_FRAME_COMMIT.len())
        .expect("commit start");
    invalid[commit_start..].fill(0);
    let following = raw_frame(&QueuePlanJournalFrameV4::Put(record(
        "after-mid-history-invalid-commit",
    )));
    let (_dir, path) = temp_journal("mid-history-invalid-commit.norito");
    let mut bytes = raw_bootstrap_frame();
    bytes.extend_from_slice(&invalid);
    bytes.extend_from_slice(&following);
    fs::write(&path, &bytes).expect("write invalid mid-history marker");

    assert_invalid_open(&path, "invalid mid-history marker must fail closed");
    assert_eq!(fs::read(&path).expect("retain corrupt history"), bytes);
}

#[test]
fn oversized_declared_frame_and_file_fail_before_allocation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let oversized_frame = dir.path().join("oversized-frame.norito");
    let declared = u32::try_from(TEST_MAX_BYTES + 1).expect("declared length");
    let mut header = QUEUE_PLAN_JOURNAL_FRAME_MAGIC.to_vec();
    header.extend_from_slice(&QUEUE_PLAN_JOURNAL_FRAME_FORMAT_VERSION.to_le_bytes());
    header.extend_from_slice(&declared.to_le_bytes());
    header.extend_from_slice(&(!declared).to_le_bytes());
    let mut oversized_bytes = raw_bootstrap_frame();
    oversized_bytes.extend_from_slice(&header);
    fs::write(&oversized_frame, &oversized_bytes).expect("write oversized header");
    assert_eq!(
        open(&oversized_frame)
            .err()
            .expect("oversized frame")
            .kind(),
        io::ErrorKind::InvalidData
    );

    let oversized_file = dir.path().join("oversized-file.norito");
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&oversized_file)
        .expect("create oversized file");
    file.set_len(TEST_MAX_BYTES + 1).expect("extend file");
    drop(file);
    assert_eq!(
        open(&oversized_file).err().expect("oversized file").kind(),
        io::ErrorKind::InvalidData
    );
}
