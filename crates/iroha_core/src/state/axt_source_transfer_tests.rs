//! Certified source inputs, outcomes and exact transfer checks for AXT.

use super::axt_source_transfer::FinalizedAxtSourceTransferErrorV1 as Error;
use super::{State, World};
use crate::kura::tests::CommittedNetworkProofFixture;
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::id::AssetDefinitionId,
    block::SignedBlock,
    fastpq::{FastpqPublicTransferDeltaV1, TransferDeltaTranscript, TransferSmtWitness},
    nexus::{AxtSourceTransferOccurrenceV1, axt_source_transfer_digest_v1},
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::{ALICE_ID, BOB_ID};
use std::sync::Arc;

const MAX_WORK: u64 = 8;
const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[test]
fn accepted_spends_advance_only_the_next_invocations_counter() {
    use super::{
        axt_source_transfer::VerifiedAxtSourceV1,
        axt_spend_issuer::tests::{deploy, fixture, header},
    };
    let fixture = fixture();
    let dsid = fixture.spend.draft.intent.asset_dsid;
    let mut block = fixture.state.block(header(100));
    for commit in [false, true] {
        let mut tx = block.transaction();
        let (leaf, _) = deploy(&mut tx, &fixture);
        let mut projected = Default::default();
        tx.verify_current_axt_spend_authority_v1(
            &fixture.spend,
            fixture.spend.draft.handle.axt_binding,
            &leaf.authority,
            &leaf,
            &mut projected,
        )
        .unwrap();
        let source = VerifiedAxtSourceV1::for_test(&fixture.spend);
        tx.publish_verified_axt_spends_v1(projected, &[source])
            .unwrap();
        assert_eq!(tx.axt_next_handle_counters[&dsid], 1);
        if commit {
            tx.apply();
        } else {
            drop(tx);
        }
        let next = block.transaction();
        assert_eq!(
            next.axt_next_handle_counters[&dsid],
            if commit { 2 } else { 1 }
        );
        assert_eq!(
            next.axt_block_start_snapshot
                .policy_snapshot()
                .entries
                .iter()
                .find(|entry| entry.dsid == dsid)
                .unwrap()
                .policy
                .next_handle_counter,
            1,
        );
    }
}

fn test_delta(from_before: u32, to_before: u32) -> TransferDeltaTranscript {
    TransferDeltaTranscript {
        from_account: (*ALICE_ID).clone(),
        to_account: (*BOB_ID).clone(),
        asset_definition: AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").expect("domain"),
            "rose".parse().expect("asset name"),
        ),
        amount: Quantity::one(),
        from_balance_before: Quantity::from(from_before),
        from_balance_after: Quantity::from(from_before - 1),
        to_balance_before: Quantity::from(to_before),
        to_balance_after: Quantity::from(to_before + 1),
        from_smt_witness: TransferSmtWitness::default(),
        to_smt_witness: TransferSmtWitness::default(),
    }
}

fn finalized_fixture(rejected: bool, retain_transcripts: bool) -> CommittedNetworkProofFixture {
    use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
    use iroha_data_model::{
        account::Account,
        asset::{AssetBalancePolicy, AssetDefinition, id::AssetId},
        domain::Domain,
        isi::{InstructionBox, Log, Mint, Register, TransferAssetBatch, TransferAssetBatchEntry},
    };
    let domain = DomainId::try_new("wonderland", "universal").unwrap();
    let definition = test_delta(10, 0).asset_definition;
    let source = AssetId::new(definition.clone(), (*ALICE_ID).clone());
    let mut config = TestChainConfig::new(World::new(), 1000);
    config.genesis_key = iroha_test_samples::ALICE_KEYPAIR.clone();
    config.genesis_instructions = vec![
        Register::domain(Domain::new(domain.clone())).into(),
        Register::account(Account::new((*BOB_ID).clone())).into(),
        Register::asset_definition(AssetDefinition::numeric(
            definition.clone(),
            "rose",
            AssetBalancePolicy::Global,
            Some(domain),
        ))
        .into(),
        Mint::asset_quantity(10_u32, source).into(),
    ];
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let instructions: Vec<InstructionBox> = if retain_transcripts || rejected {
        vec![
            TransferAssetBatch::new(vec![
                TransferAssetBatchEntry::with_leg_id(
                    "source-first",
                    (*ALICE_ID).clone(),
                    (*BOB_ID).clone(),
                    definition.clone(),
                    if rejected { 1000_u32 } else { 1_u32 },
                ),
                TransferAssetBatchEntry::with_leg_id(
                    "source-second",
                    (*ALICE_ID).clone(),
                    (*BOB_ID).clone(),
                    definition,
                    1_u32,
                ),
            ])
            .into(),
        ]
    } else {
        vec![
            Log::new(
                iroha_data_model::Level::INFO,
                "no transfer transcript".into(),
            )
            .into(),
        ]
    };
    let tx = chain.sign(&iroha_test_samples::ALICE_KEYPAIR, instructions, 1001);
    assert_eq!(chain.commit(vec![tx]), vec![!rejected]);
    CommittedNetworkProofFixture::from_chain(chain)
}

fn source_state(fixture: &CommittedNetworkProofFixture) -> Arc<State> {
    Arc::clone(&fixture.state)
}

#[test]
fn duplicate_transfer_leg_identity_is_rejected_before_any_finalized_source_mutation() {
    use crate::smartcontracts::Execute as _;
    use iroha_data_model::{
        asset::id::AssetId,
        block::BlockHeader,
        isi::{TransferAssetBatch, TransferAssetBatchEntry},
    };
    use mv::storage::StorageReadOnly as _;
    let fixture = finalized_fixture(false, true);
    let state = source_state(&fixture);
    let definition = test_delta(10, 0).asset_definition;
    let alice = AssetId::new(definition.clone(), ALICE_ID.clone());
    let bob = AssetId::new(definition.clone(), BOB_ID.clone());
    let leg = TransferAssetBatchEntry::new(ALICE_ID.clone(), BOB_ID.clone(), definition, 1_u32);
    let mut block = state.block(BlockHeader::new(
        3.try_into().unwrap(),
        state.view().latest_block_hash(),
        None,
        1003,
        0,
    ));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"duplicate-transfer-leg-control"));
    let alice_before = tx.world.assets.get(&alice).unwrap().as_ref().clone();
    let bob_before = tx.world.assets.get(&bob).unwrap().as_ref().clone();
    let error = TransferAssetBatch::new(vec![leg.clone(), leg])
        .execute(&ALICE_ID, &mut tx)
        .expect_err("identical leg IDs must not acquire two source occurrences");
    assert!(error.to_string().contains("duplicate leg_id"));
    assert_eq!(tx.world.assets.get(&alice).unwrap().as_ref(), &alice_before);
    assert_eq!(tx.world.assets.get(&bob).unwrap().as_ref(), &bob_before);
}

fn source_claim(block: &SignedBlock) -> AxtSourceTransferOccurrenceV1 {
    let source = block.network_entrypoint_at(0).expect("source input");
    let source_hash = Hash::from(source.execution_call_hash());
    let delta = block
        .fastpq_transcripts()
        .get(&source_hash)
        .and_then(|rows| rows.first())
        .and_then(|row| row.deltas.get(1))
        .cloned()
        .unwrap_or_else(|| test_delta(9, 1));
    AxtSourceTransferOccurrenceV1 {
        source_tx_commitment: source_hash.into(),
        source_success_receipt_digest: [0x71; 32],
        source_tx_index: 0,
        transcript_index: 0,
        delta_index: 1,
        pair_ordinal: 1,
        transfer_digest: axt_source_transfer_digest_v1(&FastpqPublicTransferDeltaV1::from(&delta)),
        remote_spend_claim_commitment: [0x72; 32],
    }
}

impl State {
    /// Check the AXT reader on an executed C10 transaction without any transfer transcripts.
    ///
    /// The carrier reader charges every frame from signed genesis plus the block's rows.
    /// The bound here is that exact charge, so one unit less refuses the carrier itself.
    pub(crate) fn assert_c10_source_without_transfer(&self, block: &SignedBlock, accepted: bool) {
        let claim = source_claim(block);
        let height = block.header().height().get();
        let rows = block
            .network_entrypoint_count()
            .max(block.execution_outputs().len())
            .max(1);
        let work = height.max(2) + u64::try_from(rows).expect("fixture rows fit");
        let resolve =
            |work| self.resolve_finalized_axt_source_transfer_v1(height, &claim, work, MAX_BYTES);
        assert!(matches!(resolve(work - 1), Err(Error::FinalizedCarrier)));
        let error = resolve(work).expect_err("no transfer was executed");
        assert!(
            matches!(
                (accepted, &error),
                (true, Error::MissingTranscripts) | (false, Error::RejectedExecution)
            ),
            "{error:?}"
        );
    }
}

#[test]
fn finalized_claim_binds_the_ordered_input_set_and_exact_public_transfer() {
    use super::axt_spend_issuer::tests::{sign_public_spend, signed_spend_template};
    use iroha_data_model::nexus::{AxtAnchoredSpendV1, axt_ordered_transaction_slice_digest_v1};

    let fixture = finalized_fixture(false, true);
    let state = source_state(&fixture);
    let block = fixture.target();
    let (template, issuer) = signed_spend_template();
    let mut anchor = template.authorization.anchor;
    anchor.network_id = *state.network_id_ref();
    anchor.genesis_hash = *anchor.network_id.as_bytes();
    anchor.finalized_height = block.header().height().get();
    anchor.block_header_hash = block.hash();
    anchor.lane_incarnation = state
        .lane_incarnation_at_height(anchor.lane_id, anchor.finalized_height)
        .expect("active source incarnation");
    let committed = state
        .read_committed_execution(std::num::NonZeroUsize::new(2).unwrap(), MAX_WORK, MAX_BYTES)
        .expect("original certified execution");
    let execution = &committed.commitment().execution;
    let witness = block.commit_certificate().unwrap();
    anchor.committee_digest = Hash::prehashed(
        committed
            .commitment()
            .schedule
            .current
            .context_id()
            .unwrap(),
    );
    anchor.quorum_certificate_digest = Hash::new(witness.commit_qc());
    anchor.da_manifest_digest = Hash::new(witness.availability());
    anchor.pre_state_root = execution.parent_world_state_root;
    anchor.post_state_root = execution.world_state_root;
    anchor.transaction_set_digest =
        axt_ordered_transaction_slice_digest_v1(block.external_entrypoints_slice()).unwrap();
    let transfer = test_delta(9, 1);
    let mut draft = template.draft;
    let mut context = draft.handle.issuer_context;
    context.network_id = anchor.network_id;
    let mut handle = draft.handle.draft();
    handle.asset_definition_id = transfer.asset_definition.clone();
    handle.subject.account = transfer.from_account.to_string();
    draft.handle = handle
        .sign_by_issuer_v1(context, issuer.private_key())
        .unwrap();
    draft.intent.op.asset_definition_id = transfer.asset_definition;
    draft.intent.op.from = transfer.from_account.to_string();
    draft.source_occurrence = source_claim(block);
    draft.source_receipt.source_tx_commitment = draft.source_occurrence.source_tx_commitment;
    // The opaque proof in this fixture cannot promote a real transfer into a spend.
    let sign = |header, ordered_inputs, amount: u64, to: &str| {
        let mut anchor = anchor;
        anchor.block_header_hash = header;
        anchor.transaction_set_digest = ordered_inputs;
        let mut draft = draft.clone();
        draft.intent.op.to = to.to_owned();
        draft.intent.op.amount = Some(Quantity::from(amount));
        sign_public_spend(draft, anchor, template.authorization.nonce, &issuer)
    };
    let inputs = anchor.transaction_set_digest;
    let recipient = transfer.to_account.to_string();
    let spend = sign(block.hash(), inputs, 1, &recipient);
    let check =
        |spend: &AxtAnchoredSpendV1| State::verify_axt_source_transfer_in_block_v1(block, spend);
    check(&spend).expect("certified execution contains the claimed second leg");
    state
        .authenticated_axt_execution(&spend, witness, MAX_WORK, MAX_BYTES)
        .expect("the supplied signed availability and QC authenticate this execution");
    for field in 0..3 {
        let mut wrong = anchor;
        let digest = match field {
            0 => &mut wrong.quorum_certificate_digest,
            1 => &mut wrong.da_manifest_digest,
            _ => &mut wrong.committee_digest,
        };
        *digest = Hash::new(b"different certificate evidence");
        let changed = sign_public_spend(
            spend.draft.clone(),
            wrong,
            template.authorization.nonce,
            &issuer,
        );
        assert!(matches!(
            state.authenticated_axt_execution(&changed, witness, MAX_WORK, MAX_BYTES),
            Err(Error::CertificateBinding)
        ));
    }
    // Even a matching, freshly issuer-signed digest cannot turn a different
    // header, result, QC or signed availability frame into native evidence.
    for field in 0..4 {
        let mut parts = [
            witness.consensus_header().to_vec(),
            witness.commit_qc().to_vec(),
            witness.result_preimage().to_vec(),
            witness.availability().to_vec(),
        ];
        *parts[field].last_mut().unwrap() ^= 1;
        let [header, qc, result, availability] = parts;
        let mut wrong = anchor;
        wrong.quorum_certificate_digest = Hash::new(&qc);
        wrong.da_manifest_digest = Hash::new(&availability);
        let altered = iroha_data_model::block::CommitCertificate::from_untrusted_parts(
            header,
            qc,
            result,
            availability,
        );
        let changed = sign_public_spend(
            spend.draft.clone(),
            wrong,
            template.authorization.nonce,
            &issuer,
        );
        assert!(
            matches!(
                state.authenticated_axt_execution(&changed, &altered, MAX_WORK, MAX_BYTES),
                Err(Error::FinalizedCarrier)
            ),
            "altered certificate field {field}"
        );
    }
    for before in [true, false] {
        let mut wrong = anchor;
        let root = if before {
            &mut wrong.pre_state_root
        } else {
            &mut wrong.post_state_root
        };
        root.0[31] ^= 1;
        let changed = sign_public_spend(
            spend.draft.clone(),
            wrong,
            template.authorization.nonce,
            &issuer,
        );
        check(&changed).expect("root change leaves the physical transfer intact");
        assert!(matches!(
            state.authenticated_axt_execution(&changed, witness, MAX_WORK, MAX_BYTES),
            Err(Error::StateRoots)
        ));
    }
    {
        let mut candidate = state.block(iroha_data_model::block::BlockHeader::new(
            3.try_into().unwrap(),
            Some(block.hash()),
            None,
            1003,
            0,
        ));
        let tx = candidate.transaction();
        tx.check_axt_source_selector_v1(&anchor)
            .expect("prior finalized source");
        let mut wrong = anchor;
        wrong.lane_incarnation = Hash::new(b"another incarnation");
        assert!(matches!(
            tx.check_axt_source_selector_v1(&wrong),
            Err(Error::SourceAnchor)
        ));
        wrong = anchor;
        wrong.finalized_height = 3;
        assert!(matches!(
            tx.check_axt_source_selector_v1(&wrong),
            Err(Error::SourceAnchor)
        ));
        wrong = anchor;
        wrong.block_header_hash =
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"other block"));
        assert!(matches!(
            tx.check_axt_source_selector_v1(&wrong),
            Err(Error::SourceAnchor)
        ));
        // Another root's finalized transfer has no authority here, whatever it proves there.
        wrong = anchor;
        wrong.network_id = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"another root")),
        );
        wrong.genesis_hash = *wrong.network_id.as_bytes();
        wrong.validate().expect("a well-formed foreign anchor");
        assert!(matches!(
            tx.check_axt_source_selector_v1(&wrong),
            Err(Error::SourceAnchor)
        ));
    }
    assert!(matches!(
        check(&sign(
            block.hash(),
            Hash::new(b"other inputs"),
            1,
            &recipient
        )),
        Err(Error::SourceAnchor)
    ));
    assert!(matches!(
        check(&sign(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"other header")),
            inputs,
            1,
            &recipient
        )),
        Err(Error::SourceAnchor)
    ));
    assert!(matches!(
        check(&sign(block.hash(), inputs, 2, &recipient)),
        Err(Error::TransferFacts)
    ));
    assert!(matches!(
        check(&sign(block.hash(), inputs, 1, &ALICE_ID.to_string())),
        Err(Error::TransferFacts)
    ));
    assert!(matches!(
        state.authenticated_axt_execution(&spend, witness, 0, MAX_BYTES),
        Err(Error::Deferred(_))
    ));
    assert!(matches!(
        state.authenticated_axt_execution(&spend, witness, MAX_WORK, witness.payload_len() as u64),
        Err(Error::Deferred(_))
    ));
}

#[test]
fn finalized_source_resolver_confirms_success_and_one_exact_transfer() {
    let fixture = finalized_fixture(false, true);
    let state = source_state(&fixture);
    let claim = source_claim(fixture.target());
    let fact = state
        .resolve_finalized_axt_source_transfer_v1(2, &claim, MAX_WORK, MAX_BYTES)
        .expect("QC-bound successful source and exact second delta");
    assert_eq!(fact.height, 2);
    assert_eq!(fact.block_header_hash, fixture.target().hash());
    assert_eq!(fact.source_tx_commitment, claim.source_tx_commitment);
    assert_eq!(fact.source_tx_index, 0);
    assert_eq!(
        (fact.transcript_index, fact.delta_index, fact.pair_ordinal),
        (0, 1, 1)
    );
    assert_eq!(fact.transfer_digest, claim.transfer_digest);
    let unverified = AxtSourceTransferOccurrenceV1 {
        source_success_receipt_digest: [0x75; 32],
        remote_spend_claim_commitment: [0x76; 32],
        ..claim
    };
    assert_eq!(
        (state.resolve_finalized_axt_source_transfer_v1(2, &unverified, MAX_WORK, MAX_BYTES))
            .expect("completed successful fixture"),
        fact,
        "receipt and handle claims require separate authority checks"
    );

    for (changed, expected) in [
        (
            AxtSourceTransferOccurrenceV1 {
                source_tx_commitment: [0x73; 32],
                ..claim
            },
            Error::SourceExecution,
        ),
        (
            AxtSourceTransferOccurrenceV1 {
                source_tx_index: 1,
                ..claim
            },
            Error::SourceExecution,
        ),
        (
            AxtSourceTransferOccurrenceV1 {
                transcript_index: 1,
                ..claim
            },
            Error::TransferCoordinate,
        ),
        (
            AxtSourceTransferOccurrenceV1 {
                delta_index: 0,
                ..claim
            },
            Error::TransferCoordinate,
        ),
        (
            AxtSourceTransferOccurrenceV1 {
                pair_ordinal: 0,
                ..claim
            },
            Error::TransferCoordinate,
        ),
        (
            AxtSourceTransferOccurrenceV1 {
                transfer_digest: [0x74; 32],
                ..claim
            },
            Error::TransferFacts,
        ),
    ] {
        assert!(matches!(
            (
                state.resolve_finalized_axt_source_transfer_v1(2, &changed, MAX_WORK, MAX_BYTES),
                expected
            ),
            (Err(Error::SourceExecution), Error::SourceExecution)
                | (Err(Error::TransferCoordinate), Error::TransferCoordinate)
                | (Err(Error::TransferFacts), Error::TransferFacts)
        ));
    }
    assert!(matches!(
        state.resolve_finalized_axt_source_transfer_v1(2, &claim, 0, MAX_BYTES),
        Err(Error::FinalizedCarrier)
    ));
    assert!(matches!(
        state.resolve_finalized_axt_source_transfer_v1(0, &claim, MAX_WORK, MAX_BYTES),
        Err(Error::InvalidClaim)
    ));
    assert!(matches!(
        state.resolve_finalized_axt_source_transfer_v1(3, &claim, MAX_WORK, MAX_BYTES),
        Err(Error::FinalizedCarrier)
    ));
}

#[test]
fn finalized_source_resolver_rejects_rejected_or_missing_source_evidence() {
    let rejected = finalized_fixture(true, false);
    let rejected_state = source_state(&rejected);
    let claim = source_claim(rejected.target());
    assert!(matches!(
        rejected_state.resolve_finalized_axt_source_transfer_v1(2, &claim, MAX_WORK, MAX_BYTES),
        Err(Error::RejectedExecution)
    ));

    let missing = finalized_fixture(false, false);
    let missing_state = source_state(&missing);
    let claim = source_claim(missing.target());
    assert!(matches!(
        missing_state.resolve_finalized_axt_source_transfer_v1(2, &claim, MAX_WORK, MAX_BYTES),
        Err(Error::MissingTranscripts)
    ));
}

#[test]
fn finalized_source_resolver_requires_canonical_qc_bound_body() {
    let fixture = finalized_fixture(false, true);
    let state = source_state(&fixture);
    let claim = source_claim(fixture.target());
    fixture.make_target_cold();
    let mut wire = fixture.target_disk_bytes();
    let last = wire.len() - 1;
    wire[last] ^= 1;
    fixture.overwrite_target_wire(&wire);
    assert!(matches!(
        state.resolve_finalized_axt_source_transfer_v1(2, &claim, MAX_WORK, MAX_BYTES),
        Err(Error::FinalizedCarrier)
    ));
}

#[test]
fn finalized_source_capacity_refusal_retains_original_owner_and_exact_claim() {
    use iroha_allocation::AllocationRefusal;
    use std::{
        future::Future as _,
        num::NonZeroUsize,
        task::{Context, Poll, Waker},
    };

    // Keep unrelated fixture retirements from reopening the measured pool.
    let _fixture_retirement = crossbeam_epoch::pin();
    let fixture = finalized_fixture(false, true);
    let state = source_state(&fixture);
    let claim = source_claim(fixture.target());
    let expected = state
        .resolve_finalized_axt_source_transfer_v1(2, &claim, MAX_WORK, MAX_BYTES)
        .expect("original exact finalized source");
    state
        .kura()
        .forget_cached_block_for_testing(NonZeroUsize::new(2).unwrap())
        .expect("durable source remains for cold retry");
    let budget = state.ivm_execution_budget();
    let mut registration = crate::unit_test_support::release_registration(&budget);
    let retained = budget
        .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
        .unwrap();
    let refusal = state
        .resolve_finalized_axt_source_transfer_v1(2, &claim, MAX_WORK, MAX_BYTES)
        .expect_err("original source pool occupied");
    let Error::Deferred(original) = refusal else {
        panic!("source capacity must remain an unfinished read: {refusal:?}");
    };
    let Some(AllocationRefusal::Capacity { release, .. }) = original.allocation_refusal() else {
        panic!("source read lost the original capacity owner");
    };
    let mut retry = std::pin::pin!(release.clone().wait_for_release(&mut registration));
    let mut context = Context::from_waker(Waker::noop());
    assert!(matches!(retry.as_mut().poll(&mut context), Poll::Pending));
    drop(retained);
    assert!(matches!(retry.as_mut().poll(&mut context), Poll::Ready(())));
    assert_eq!(
        state
            .resolve_finalized_axt_source_transfer_v1(2, &claim, MAX_WORK, MAX_BYTES)
            .unwrap(),
        expected
    );
}
