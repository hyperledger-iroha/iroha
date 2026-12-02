//! Verify public-lane authorization across certified global cuts using the native lane store.
//!
//! Catalog selection uses the certified test chain's explicit setup boundary. Every observed
//! anchor, enrollment, rotation, lane receipt and ordered merge is produced by native execution.

use std::num::NonZeroU64;

use iroha_crypto::mldsa87::KeyPair as EnrolledKey;
use iroha_data_model::{
    ValidationFail,
    block::execution_output::NetworkExecutionOutputV1,
    isi::mldsa87_transaction_key::SetMlDsa87TransactionKeyV1,
    runtime::definition::{DefinitionId, RootSelectionV1},
    sumeragi_lanes::SumeragiLaneFrontier,
    transaction::{
        TransactionBuilder,
        error::TransactionRejectionReason,
        mldsa87::{SigningMember, public_key_digest},
    },
};

use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError,
    runtime::{change_set::PublishedDefinitions, release_catalog},
    sumeragi::{
        lanes::{
            AdmissionAttemptError, AdmissionError, AnchorView as _, LaneChainView,
            LaneTransactionAuthorization, TransactionCheck as _, admit,
            evidence::{LaneEntryError, verify_lane_entry},
            lane_height_config,
        },
        test_chain::Signers,
    },
};

fn select_addition(fixture: &Fixture, module: &str) -> RootSelectionV1 {
    let catalog = release_catalog().unwrap();
    let view = fixture.chain.state().view();
    let world = view.world();
    let published = PublishedDefinitions(world.runtime_definitions());
    let current = world.runtime_selection();
    let next = catalog
        .activation(
            module,
            current,
            &published,
            fixture.chain.network_id(),
            fixture.chain.height() + 1,
            [87; 32],
        )
        .unwrap()
        .apply(current, &published)
        .unwrap()
        .selection;
    drop(view);
    fixture.chain.select_runtime_for_testing(GENESIS_MS, &next);
    next
}

fn sign(
    fixture: &Fixture,
    definition: DefinitionId,
    generation: u64,
    key: &EnrolledKey,
    label: &str,
) -> SignedTransaction {
    let original = lane_user();
    let template = fixture.log(&original, label, GENESIS_MS - 1);
    TransactionBuilder::from_payload(template.payload().clone())
        .unwrap()
        .sign_with_mldsa87_definition(
            definition,
            &[SigningMember::MlDsa87 {
                signer: original.public_key(),
                generation: NonZeroU64::new(generation).unwrap(),
                key,
            }],
        )
        .unwrap()
}

fn anchors(fixture: &Fixture) -> GlobalAnchors {
    let height = fixture.chain.height();
    GlobalAnchors::new(
        Arc::clone(fixture.chain.state()),
        Arc::new(AppliedWatch::new(height, Some(fixture.anchor(height)))),
    )
}

fn key_change(fixture: &Fixture, generation: u64, key: &EnrolledKey) -> SignedTransaction {
    fixture.chain.sign(
        &lane_user(),
        [SetMlDsa87TransactionKeyV1 {
            expected_generation: generation,
            key_digest: Some(public_key_digest(key.public_key())),
        }
        .into()],
        GENESIS_MS - 1,
    )
}

fn merged_output<'a>(
    block: &'a SignedBlock,
    signed: &SignedTransaction,
) -> &'a NetworkExecutionOutputV1 {
    let hash = signed.hash_as_entrypoint();
    let index = block
        .external_entrypoints_slice()
        .iter()
        .position(|entry| entry.hash() == hash)
        .expect("certified transaction is included in the ordered global Network projection");
    let context = block
        .execution_context()
        .unwrap()
        .external
        .iter()
        .find(|row| row.entrypoint_hash == hash)
        .unwrap();
    assert_eq!(
        (context.lane_id, context.dataspace_id),
        (LANE, DataSpaceId::new(0))
    );
    block
        .network_output_at(u32::try_from(index).unwrap())
        .unwrap()
        .1
}

fn assert_merged_success(fixture: &Fixture, signed: &SignedTransaction) {
    let block = fixture.chain.committed(fixture.chain.height());
    let output = merged_output(block.block(), signed);
    assert!(
        output.result.is_ok(),
        "merged transaction must apply: {:?}",
        output.result
    );
}

#[test]
fn certified_public_lane_uses_the_original_anchor_and_merges_under_the_current_enrollment() {
    let mut lane_policy = policy();
    lane_policy.routes[0].instruction = Some("Log".to_owned());
    let mut fixture = Fixture::start_with_policy_and_configure(lane_policy, |_| {});
    let service = select_addition(&fixture, "iroha.transaction.mldsa87.v1");
    let definition = service
        .bindings
        .iter()
        .find(|binding| binding.wire_id == SetMlDsa87TransactionKeyV1::WIRE_ID)
        .unwrap()
        .implementation;
    let first = EnrolledKey::from_seed(b"public lane first enrollment").unwrap();
    let second = EnrolledKey::from_seed(b"public lane replacement enrollment").unwrap();
    let install = key_change(&fixture, 0, &first);
    assert_eq!(fixture.chain.commit(vec![install]), [true]);
    fixture.chain.commit(Vec::new());
    let before = fixture.chain.height();
    let record = fixture.record();
    let checks = StatelessChecks::new(fixture.chain.network_id());
    let original = anchors(&fixture)
        .transaction_authorization(before, fixture.anchor(before), &record)
        .unwrap();
    assert_eq!(original, LaneTransactionAuthorization::Original);
    let original_key = lane_user();
    let ordinary = fixture.log(
        &original_key,
        "ordinary signature before hook selection",
        GENESIS_MS - 1,
    );
    let ordinary = TransactionBuilder::from_payload(ordinary.payload().clone())
        .unwrap()
        .with_mldsa87_definition(definition)
        .unwrap()
        .try_sign(original_key.private_key())
        .unwrap();
    checks
        .check(
            &TransactionEntrypoint::External(ordinary),
            GENESIS_MS,
            original,
        )
        .unwrap();
    let approved = sign(
        &fixture,
        definition,
        1,
        &first,
        "first enrolled transaction",
    );
    let before_hook = LaneBatch {
        anchor_height: before,
        anchor_hash: fixture.anchor(before),
        transactions: vec![TransactionEntrypoint::External(approved.clone())],
    };
    assert!(matches!(
        admit(
            &record,
            &anchors(&fixture),
            &LaneChainView::default(),
            &checks,
            &lane_height_config(&record).unwrap(),
            &before_hook.to_payload(),
        ),
        Err(AdmissionAttemptError::Rejected(
            AdmissionError::Transaction { index: 0, .. }
        ))
    ));

    let selected = select_addition(&fixture, "iroha.sumeragi.public_lane.mldsa87.v1");
    assert_eq!(selected.bindings, service.bindings);
    fixture.chain.commit(Vec::new());
    let active = fixture.chain.height();
    let anchor_hash = fixture.anchor(active);
    let selected = LaneTransactionAuthorization::MlDsa87(definition);
    assert_eq!(
        anchors(&fixture)
            .transaction_authorization(active, anchor_hash, &record)
            .unwrap(),
        selected
    );
    // The same key is enrolled and the current definition accepts this exact signature.
    // Its carried pre-hook anchor still denies it independently at the global merge boundary.
    checks
        .check(&before_hook.transactions[0], GENESIS_MS, selected)
        .unwrap();
    assert!(
        !admits_marked_at_carrier_anchor(
            &fixture.chain.state().view(),
            LANE,
            &before_hook,
            active + 1
        )
        .unwrap(),
        "global merge requires the selected authorization at the original carrier anchor"
    );
    let wrong = sign(
        &fixture,
        DefinitionId([0x87; 32]),
        1,
        &first,
        "wrong signing definition",
    );
    assert!(matches!(
        checks.check(
            &TransactionEntrypoint::External(wrong),
            GENESIS_MS,
            selected
        ),
        Err(ExecutionAttemptError::Rejected(_))
    ));
    fixture.certify(1, active, vec![approved.clone()]);
    fixture.chain.commit(Vec::new());
    assert_merged_success(&fixture, &approved);

    // The next genuine global proposal already exists before the new lane certificate arrives.
    // Commit that proposal first, so the old signature remains certified while its owner rotates.
    let rotate = key_change(&fixture, 1, &second);
    let rotation_proposal = fixture.chain.proposal(None, vec![rotate.clone()]);
    let stale = sign(
        &fixture,
        definition,
        1,
        &first,
        "certified before owner rotation",
    );
    fixture.certify(2, active, vec![stale.clone()]);
    let rotation =
        fixture
            .chain
            .commit_proposal(rotation_proposal, Signers::Quorum, Default::default());
    assert!(
        rotation
            .block()
            .network_execution_output_at(0)
            .unwrap()
            .1
            .result()
            .is_ok()
    );
    assert!(fixture.committed(&rotate));
    assert_eq!(fixture.record().merged.height, 1);
    fixture.chain.commit(Vec::new());
    assert_eq!(fixture.record().merged.height, 2);
    // Intrinsic merge admission succeeds under the original signing anchor. The ordered State
    // then reads the owner's updated enrollment before executing instructions or reserving a fee.
    let rejected = fixture.chain.committed(fixture.chain.height());
    let stale_output = merged_output(rejected.block(), &stale);
    assert!(
        matches!(
            stale_output.result.as_ref(),
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)))
            if reason == "signature verification failed: ML-DSA-87 signing member has no matching active enrollment"
        ),
        "unexpected ordered rejection: {:?}",
        stale_output.result
    );
    assert!(stale_output.result.nexus_fee_receipt().is_none());
    assert!(stale_output.result.contract_events().is_empty());
    assert!(stale_output.result.batch_transfer_outcomes().is_empty());
    assert!(stale_output.completions.is_empty());
    let fresh = sign(
        &fixture,
        definition,
        2,
        &second,
        "admitted by replacement enrollment",
    );
    // The original hook is selected at certification. Prepare a genuine global proposal before
    // the certificate arrives. This lets the next global cut close the hook without consuming
    // the certified transaction, which remains eligible under its own earlier anchor.
    let fresh_anchor = fixture.chain.height();
    let close = fixture.chain.proposal(None, Vec::new());
    fixture.certify(3, fresh_anchor, vec![fresh.clone()]);
    fixture
        .chain
        .select_runtime_for_testing(GENESIS_MS, &service);
    fixture
        .chain
        .commit_proposal(close, Signers::Quorum, Default::default());
    assert_eq!(fixture.record().merged.height, 2);
    let closed = fixture.chain.height();
    assert_eq!(
        anchors(&fixture)
            .transaction_authorization(closed, fixture.anchor(closed), &record)
            .unwrap(),
        original
    );
    assert_eq!(
        anchors(&fixture)
            .transaction_authorization(fresh_anchor, fixture.anchor(fresh_anchor), &record)
            .unwrap(),
        selected
    );
    fixture.chain.commit(Vec::new());
    assert_merged_success(&fixture, &fresh);
    assert_eq!(fixture.record().merged.height, 3);

    {
        // Replay the original receipt from authenticated rows using its own anchor and predecessor.
        let history = anchors(&fixture);
        let current = fixture.chain.height();
        assert_eq!(
            history
                .transaction_authorization(current, fixture.anchor(current), &record)
                .unwrap(),
            original
        );
        assert_eq!(
            history
                .transaction_authorization(active, anchor_hash, &record)
                .unwrap(),
            selected
        );
        assert!(matches!(
            history.transaction_authorization(active, fixture.anchor(current), &record),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        assert!(matches!(
            history.transaction_authorization(current + 1, anchor_hash, &record),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        let store = fixture.stores.store(LANE, &record.incarnation).unwrap();
        let (body, qc) = store.committed_body(1).unwrap().unwrap();
        let (_, other_qc) = store.committed_body(2).unwrap().unwrap();
        let network = fixture.chain.network_id();
        let predecessor = SumeragiLaneFrontier {
            height: 0,
            block_hash: crate::sumeragi::lanes::lane_genesis_hash(&network, &record).0,
            result: crate::sumeragi::lanes::lane_genesis_result(&record).0,
        };
        let verify = |cert| {
            verify_lane_entry(
                &record,
                &network,
                fixture.chain.state().chain_id.as_ref(),
                &history,
                &LaneChainView::default(),
                &predecessor,
                (&body, cert),
            )
        };
        assert_eq!(
            verify(&qc).unwrap().tx_hashes,
            [approved.hash_as_entrypoint()]
        );
        assert!(matches!(verify(&other_qc), Err(LaneEntryError::Binding(_))));
    }

    // Retain the original certified results, then close every live State, Kura and lane store.
    let signed_active = fixture.chain.committed(active);
    let signed_closed = fixture.chain.committed(closed);
    let kura = Arc::clone(fixture.chain.kura());
    let store_root = kura.store_root();
    let maximum = kura.native_context_archive_max_bytes();
    let budget = fixture.chain.state().ivm_execution_budget();
    drop(fixture);
    let cleanup = crate::kura::tests::stopped_temporary_store(kura);
    assert_eq!(cleanup.path().canonicalize().unwrap(), store_root);
    let _lock = crate::kura::Kura::acquire_store_root_lock(&store_root, false)
        .expect("the original Kura writer released its exclusive lock");
    let archive = crate::query::native_context_archive::NativeContextArchive::open_read_only(
        &store_root,
        budget.clone(),
        maximum,
    )
    .expect("independently reopen the stopped native archive");
    let restored = |receipt: &crate::sumeragi::certified_chain::CommittedBlock, hash| {
        crate::sumeragi::lanes::global::signing_authorization_from_archive(
            &archive,
            &budget,
            receipt,
            receipt.height(),
            hash,
            &record,
        )
    };
    assert_eq!(restored(&signed_active, anchor_hash).unwrap(), selected);
    assert_eq!(
        restored(&signed_closed, signed_closed.block_hash()).unwrap(),
        original
    );
    assert!(matches!(
        restored(&signed_active, signed_closed.block_hash()),
        Err(ExecutionAttemptError::Rejected(_))
    ));
}
