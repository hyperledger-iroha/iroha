// Native block-validation fixtures backed by actual executed, certified global history.

use super::*;
use crate::sumeragi::{
    crypto::BlsCrypto,
    lanes::merge::{NoLanes, expand},
    payload::{self, Assembly},
    test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_sumeragi::{message::BlockHeader as NativeHeader, preimage::payload_hash};

/// This fixture supplies only original transactions and a resultless proposal. Production
/// execution derives the result; no test-created historical roots or finality sidecar enter it.
struct NativeValidationFixture {
    chain: CertifiedTestChain,
    user: KeyPair,
}

#[test]
fn ironwood_payloads_cannot_commit_even_as_rejected_transactions() {
    let fixture = NativeValidationFixture::new();
    let (_, proof, bootstrap) = crate::runtime::catalog::tests::privacy_resolution_instructions();
    for instruction in [proof, bootstrap] {
        let mut builder = TransactionBuilder::new(
            fixture.chain.network_id(),
            AccountId::new(fixture.user.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(2_001));
        let signed = builder
            .with_instructions([instruction])
            .sign(fixture.user.private_key());
        let proposal = fixture.proposal(vec![signed], fixture.cadence());
        let original = proposal.encode_wire().unwrap();
        let (refused, error) = fixture
            .validate(proposal)
            .unpack(|_| {})
            .err()
            .expect("block is structurally inadmissible");
        assert!(
            error
                .to_string()
                .contains("inactive Ironwood payload grammar"),
            "{error}"
        );
        assert_eq!(refused.encode_wire().unwrap(), original);
        assert_eq!(fixture.chain.state().view().height(), 2);
        assert!(
            !refused.has_results(),
            "no rejected transaction result can be committed"
        );
    }
}
impl NativeValidationFixture {
    fn new() -> Self {
        Self::with_configuration(|_| {})
    }
    fn with_configuration(configure: impl FnOnce(&mut TestChainConfig)) -> Self {
        let user = KeyPair::from_seed(vec![0x7A; 32], Algorithm::Ed25519);
        let mut config = TestChainConfig::new(World::new(), 1_000);
        config.genesis_instructions.push(
            Register::account(Account::new(AccountId::new(user.public_key().clone()))).into(),
        );
        config.world.account_permissions.insert(
            AccountId::new(user.public_key().clone()),
            BTreeSet::from([iroha_data_model::permission::Permission::from(
                iroha_executor_data_model::permission::parameter::CanSetParameters,
            )]),
        );
        configure(&mut config);
        let mut chain = CertifiedTestChain::start(config).unwrap();
        chain.commit_at(2_000, Vec::new());
        Self { chain, user }
    }
    fn transaction(&self, created_ms: u64, ttl_ms: Option<u64>) -> SignedTransaction {
        self.transaction_with_metadata(created_ms, ttl_ms, Metadata::default())
    }
    fn transaction_with_metadata(
        &self,
        created_ms: u64,
        ttl_ms: Option<u64>,
        metadata: Metadata,
    ) -> SignedTransaction {
        let mut builder = TransactionBuilder::new(
            self.chain.network_id(),
            AccountId::new(self.user.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(created_ms));
        if let Some(ttl_ms) = ttl_ms {
            builder.set_ttl(Duration::from_millis(ttl_ms));
        }
        builder
            .with_instructions([Log::new(Level::INFO, format!("native work {created_ms}"))])
            .with_metadata(metadata)
            .sign(self.user.private_key())
    }
    fn cadence(&self) -> Duration {
        let view = self.chain.state().view();
        Duration::from_millis(
            view.world()
                .consensus_schedule()
                .ready(self.chain.height() + 1)
                .unwrap()
                .params
                .block_time_ms,
        )
    }
    fn proposal(&self, transactions: Vec<SignedTransaction>, cadence: Duration) -> SignedBlock {
        // Deliberately no prior transaction admission: these fixtures exercise the production
        // block boundary, including invalid signatures and expiration, rather than its caller.
        let inputs = transactions
            .into_iter()
            .map(|tx| AcceptedTransaction::new_unchecked(Cow::Owned(tx)))
            .collect::<Vec<_>>();
        self.proposal_from_inputs(&(inputs), cadence)
    }
    fn proposal_from_inputs(
        &self,
        inputs: &[AcceptedTransaction<'static>],
        cadence: Duration,
    ) -> SignedBlock {
        let parent = self.chain.committed(self.chain.height());
        payload::assemble(
            self.chain.state(),
            Assembly {
                parent: parent.block(),
                view: 0,
                cadence,
                proposed_time: std::time::Duration::ZERO,
            },
            inputs,
        )
        .unwrap()
    }
    fn header(&self, proposal: &SignedBlock) -> (NativeHeader, Vec<u8>) {
        let bytes = proposal.encode_wire().unwrap();
        let parent = self.chain.committed(self.chain.height());
        let view = self.chain.state().view();
        let scheduled = view
            .world()
            .consensus_schedule()
            .ready(self.chain.height() + 1)
            .unwrap();
        let header = NativeHeader {
            control_witness: iroha_sumeragi::types::ControlWitness::default(),
            instance: self.chain.instance(),
            epoch: crate::sumeragi::schedule::core_epoch(&scheduled.epoch)
                .unwrap()
                .id,
            height: proposal.header().height().get(),
            origin_view: proposal.header().view_change_index(),
            parent_hash: parent.core_hash(),
            parent_result: parent.result(),
            payload_hash: payload_hash(&BlsCrypto::new(), &bytes),
            payload_len: u32::try_from(bytes.len()).unwrap(),
            availability_digest: iroha_sumeragi::types::Hash32::ZERO,
            proposer: 0,
            skipped_leaders: Vec::new(),
        };
        let body = self.chain.author_payload(header, bytes.clone());
        (body.header().clone(), bytes)
    }
    fn validate(
        &self,
        proposal: SignedBlock,
    ) -> WithEvents<Result<(ValidBlock, Box<StateBlock<'_>>), Error>> {
        let (header, bytes) = self.header(&proposal);
        self.validate_bound(proposal, &header, &bytes)
    }
    fn validate_bound(
        &self,
        proposal: SignedBlock,
        header: &NativeHeader,
        bytes: &[u8],
    ) -> WithEvents<Result<(ValidBlock, Box<StateBlock<'_>>), Error>> {
        let expansion = expand(
            self.chain.state(),
            &proposal,
            &NoLanes,
            Duration::ZERO,
            &mut crate::sumeragi::lanes::ProposalReadScope::new(),
        )
        .unwrap();
        self.validate_expanded(proposal, header, bytes, expansion)
    }
    fn validate_expanded<'state>(
        &'state self,
        mut proposal: SignedBlock,
        header: &NativeHeader,
        bytes: &[u8],
        expansion: crate::sumeragi::lanes::merge::Expansion<'state>,
    ) -> WithEvents<Result<(ValidBlock, Box<StateBlock<'state>>), Error>> {
        // Only initial component inputs are admitted here. Production validation borrows
        // the retained Worker attempt; its semantic decoder is never recreated by an overlay.
        let state = self.chain.state();
        let mut parent_service =
            crate::sumeragi::certified_chain::ParentServicePreparation::default();
        let prepare_parent = proposal.header().height().get() > 2
            && proposal.has_consensus_work()
            && ValidBlock::native_header_source(&proposal, state, header, bytes, &mut crate::sumeragi::certified_chain::SuccessorContextPreparation::default()).is_ok()
            // Malformed sidecars must reach the validator's typed rejection,
            // before the semantic parent-QC preparer would refuse them.
            && ValidBlock::validate_da_sidecar_hashes(&proposal).is_ok();
        if prepare_parent {
            crate::sumeragi::certified_chain::admit_parent_service_fixture(
                &mut proposal,
                &state.ivm_execution_budget(),
            )
            .expect("initial admitted component proposal");
            let view = state.view();
            parent_service
                .prepare(&view, proposal.header().height().get() - 1)
                .expect("original component parent source");
            // As the node driver does: the block's gate runs before the parent-service
            // preparation's first read of an input's identity, its Merkle root.
            let inputs = ValidBlock::gate_inputs_before_validation(&proposal, &view, None);
            parent_service
                .prepare_proposal_qc(&view, &proposal, inputs.as_ref())
                .expect("original component semantic parent QC");
        }
        let topology = Topology::new(self.chain.validators().iter().map(|(peer, _)| peer.clone()));
        ValidBlock::validate_sumeragi_block(
            proposal,
            &topology,
            self.chain.genesis_account(),
            self.cadence(),
            iroha_data_model::parameter::system::ConsensusMode::Permissioned,
            self.chain.root_scope(),
            expansion,
            header,
            bytes,
            self.chain.state(),
            None,
            &crate::state::asset_uid::binding_custody::retry::BindingPreparations::try_new(
                self.chain
                    .state()
                    .world
                    .sccp_committee_generations
                    .allocation_budget(),
            )
            .unwrap(),
            prepare_parent.then_some(&parent_service),
            &mut crate::sumeragi::certified_chain::SuccessorContextPreparation::default(),
            &crate::execution_attempt::PolicyDecodeControls::try_new(
                &self.chain.state().ivm_execution_budget(),
            )
            .unwrap(),
        )
    }
}

#[test]
fn native_validation_executes_original_nonempty_proposal_without_publishing_it() {
    let fixture = NativeValidationFixture::new();
    let state = fixture.chain.state();
    let generation = state.state_view_generation();
    let tx = fixture.transaction(2_001, None);
    let proposal = fixture.proposal(vec![tx], fixture.cadence());
    let (valid, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    assert_eq!(valid.as_ref().external_entrypoint_count(), 1);
    assert!(
        valid
            .as_ref()
            .network_output_at(0)
            .unwrap()
            .1
            .result
            .is_ok()
    );
    drop(overlay);
    assert_eq!(state.view().height(), 2);
    assert_eq!(state.state_view_generation(), generation);
}

#[test]
fn execution_measurement_is_scoped_to_the_original_immutable_validation() {
    use norito::core::{
        BoundedEncodeWorkError, EncodeWorkLimits, EncodeWorkRefusal, with_bounded_encode_work,
    };
    let fixture = NativeValidationFixture::new();
    let proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    let (mut valid, mut overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    let mut witness = overlay.take_exec_witness().unwrap();
    let identity = valid.as_ref().executed_block_wire_identity().unwrap();
    let (source, measured) = valid.measured_execution_wire().unwrap();
    assert!(std::ptr::eq(source, valid.as_ref()));
    assert_eq!(measured, identity);
    assert_eq!(
        overlay
            .verified_valid_execution_output(&valid)
            .unwrap()
            .reusable_wire_identity(),
        Some(identity)
    );
    assert_eq!(
        overlay
            .verify_valid_execution_witness(&valid, &witness)
            .unwrap(),
        identity
    );
    let copy = valid.clone();
    assert!(copy.measured_execution_wire().is_none());
    assert_eq!(
        overlay
            .verify_valid_execution_witness(&copy, &witness)
            .unwrap(),
        identity
    );

    norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
        || {
            assert!(valid.measured_execution_wire().is_none());
            assert_eq!(
                overlay
                    .verify_valid_execution_witness(&valid, &witness)
                    .unwrap(),
                identity
            );
        },
    );
    let bounded = with_bounded_encode_work(
        EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: usize::MAX,
            max_depth: 256,
        },
        || {
            assert!(valid.measured_execution_wire().is_none());
            Ok(overlay.verify_valid_execution_witness(&valid, &witness))
        },
    );
    assert!(matches!(
        bounded,
        Err(BoundedEncodeWorkError::Refused(EncodeWorkRefusal::Source))
    ));
    assert!(valid.measured_execution_wire().is_some());

    witness.offer_reconstructed_tamper_for_test(|wire| {
        wire.writes
            .push(iroha_data_model::block::consensus::ExecKv {
                key: b"altered-witness".to_vec(),
                value: vec![1],
            });
    });
    assert!(
        overlay
            .verify_valid_execution_witness(&valid, &witness)
            .is_err()
    );

    // A mutation outside the header still changes the executed attachment.
    let mut policy = valid.as_ref().axt_policy_snapshot().unwrap().clone();
    policy.version ^= 1;
    valid
        .as_mut()
        .replace_axt_policy_snapshot_for_testing(policy)
        .unwrap();
    assert_eq!(copy.as_ref().hash(), valid.as_ref().hash());
    assert!(valid.measured_execution_wire().is_none());
    assert!(overlay.verified_valid_execution_output(&valid).is_err());
    assert!(overlay.verified_valid_execution_output(&copy).is_ok());
}

#[test]
fn native_validation_populates_stateless_cache() {
    let fixture = NativeValidationFixture::new();
    let tx = fixture.transaction(2_001, None);
    let key = crate::tx::StatelessValidationCacheKey::new(&tx);
    let proposal = fixture.proposal(vec![tx], fixture.cadence());
    let mut events = Vec::new();
    let (_, overlay) = fixture
        .validate(proposal)
        .unpack(|event| events.push(event))
        .unwrap();
    drop(overlay);
    assert!(!events.iter().any(|event| matches!(event, PipelineEventBox::Block(block) if matches!(block.status, BlockStatus::Rejected(_)))));
    assert!(
        fixture
            .chain
            .state()
            .stateless_validation_cache()
            .lock()
            .contains_key(&key)
    );
}

/// Compare the final cache and every subsequent eviction against the original
/// all-row walk. Short workspace must decline before touching the cache.
#[test]
fn block_cache_suffix_matches_full_walk_and_time_boundaries() {
    use crate::block::valid::{VerifiedSignature, stateless_cache};
    use crate::state::StatelessValidationContext;
    use crate::tx::BlockInputsChecked;

    let fixture = NativeValidationFixture::new();
    let state = fixture.chain.state();
    let parameters = state.transaction_admission_parameters();
    let context = StatelessValidationContext::new(
        *state.network_id_ref(),
        3,
        parameters.transaction(),
        parameters.require_crypto_policy().unwrap(),
    );
    let txs: Vec<_> = (0..10)
        .map(|i| fixture.transaction(2_010 + i, (i % 2 == 0).then_some(100)))
        .collect();
    let receipts: Vec<_> = txs.iter().map(VerifiedSignature::verify_for_test).collect();
    for (order, cap, distinct) in [
        (vec![0_usize, 1, 2, 3, 4, 5], 3, true),
        (vec![4, 3, 2, 3, 4, 5], 3, true),
        (vec![0, 1, 2, 3, 4, 3], 3, false),
        (vec![1, 1, 1, 2], 1, true),
        (vec![4, 5], 2, false),
        (vec![4, 5], 3, false),
    ] {
        let checked = BlockInputsChecked::for_test(order.iter().map(|&i| &txs[i]).collect());
        let mut prepared: Vec<_> = checked
            .owners()
            .into_iter()
            .map(|signed| crate::block::PreparedBlockTransaction {
                signed,
                equation: None,
            })
            .collect();
        let run = |workspace: Option<usize>| {
            {
                let mut cache = state.stateless_validation_cache().lock();
                cache.set_cap(0);
                cache.set_cap(4);
                cache.ensure_context(context.clone());
                // A retained hit and an unverified entry must both be replaced.
                cache.insert_verified(receipts[3], None, 0);
                cache.insert_ok(receipts[4].envelope(), None, 0);
                cache.insert_verified(receipts[9], None, 0);
            }
            if let Some(size) = workspace {
                let mut scratch = vec![std::num::NonZeroUsize::new(99); size];
                assert_eq!(
                    stateless_cache::covering_suffix(&prepared, &checked, cap, &mut scratch)
                        .is_some(),
                    distinct && size >= cap
                );
                stateless_cache::refresh(
                    state,
                    cap,
                    context.clone(),
                    3,
                    &prepared,
                    &checked,
                    &mut scratch,
                );
            } else {
                let mut cache = state.stateless_validation_cache().lock();
                cache.set_cap(cap);
                cache.ensure_context(context.clone());
                for &i in &order {
                    let tx = &txs[i];
                    let created = tx.creation_time().as_millis();
                    let expires = tx.time_to_live().map(|ttl| created + ttl.as_millis());
                    cache.insert_verified(receipts[i], expires, created.saturating_sub(3));
                }
            }
            let mut observations = Vec::new();
            let mut cache = state.stateless_validation_cache().lock();
            for step in 0..=cap {
                for receipt in &receipts {
                    let key = receipt.envelope();
                    let at = [0, 2_009, 2_010, 2_011, 2_012, 2_113, 2_114, u128::MAX];
                    observations.push((
                        cache.contains_key(&key),
                        at.map(|now| {
                            cache
                                .verified_signature(&key, now)
                                .map(VerifiedSignature::envelope)
                        }),
                    ));
                }
                cache.insert_verified(receipts[6 + step], None, 0);
            }
            observations
        };
        let expected = run(None);
        for size in 0..=cap {
            assert_eq!(run(Some(size)), expected, "order={order:?} scratch={size}");
        }
        if distinct {
            let mut scratch = vec![None; cap];
            let empty = BlockInputsChecked::for_test(Vec::new());
            assert!(
                stateless_cache::covering_suffix(&prepared, &empty, cap, &mut scratch).is_none()
            );
            prepared.last_mut().unwrap().signed = None;
            assert!(
                stateless_cache::covering_suffix(&prepared, &checked, cap, &mut scratch).is_none()
            );
        }
    }
}

/// Dropping the overlay retains verified stateless receipts but publishes no
/// membership. An old reader stays on its own generation across the later commit.
#[test]
fn block_cache_suffix_is_independent_of_rollback_and_pinned_readers() {
    use crate::state::TransactionsReadOnly;
    use crate::tx::StatelessValidationCacheKey;

    let mut fixture = NativeValidationFixture::with_configuration(|config| {
        config.pipeline.stateless_cache_cap = 2;
    });
    let state = Arc::clone(fixture.chain.state());
    let inputs: Vec<_> = (2_001..=2_005)
        .map(|ms| fixture.transaction(ms, None))
        .collect();
    let proposal = fixture.proposal(inputs.clone(), fixture.cadence());
    let keys: Vec<_> = proposal
        .external_transactions()
        .map(StatelessValidationCacheKey::new)
        .collect();
    let member = inputs[0].hash_as_entrypoint();
    let generation = state.state_view_generation();
    let (valid, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    drop(overlay);
    drop(valid);
    assert_eq!(generation, state.state_view_generation());
    assert_eq!(state.transactions.view().get(&member), None);
    {
        let cache = state.stateless_validation_cache().lock();
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(cache.contains_key(key), i >= keys.len() - 2);
        }
    }
    std::thread::scope(|scope| {
        let (pinned, ready) = std::sync::mpsc::channel();
        let (published, done) = std::sync::mpsc::channel();
        let reader = Arc::clone(&state);
        scope.spawn(move || {
            let old = reader.transactions.view();
            assert_eq!(old.get(&member), None);
            pinned.send(()).unwrap();
            done.recv().unwrap();
            let new = reader.transactions.view();
            assert_eq!(old.get(&member), None);
            assert_eq!(new.get(&member), std::num::NonZeroUsize::new(3));
            drop(new);
            assert_eq!(old.get(&member), None);
        });
        ready.recv().unwrap();
        assert_eq!(fixture.chain.commit(inputs), vec![true; 5]);
        published.send(()).unwrap();
    });
    assert_eq!(
        state.transactions.view().get(&member),
        std::num::NonZeroUsize::new(3)
    );
}

#[test]
fn native_validation_rechecks_signature_despite_forged_positive_cache_entry() {
    let mut fixture = NativeValidationFixture::new();
    let valid = fixture.transaction(2_001, None);
    let good_key = crate::tx::StatelessValidationCacheKey::new(&valid);
    let proposal = fixture.proposal(vec![valid.clone()], fixture.cadence());
    let (_, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    drop(overlay);
    assert!(
        fixture
            .chain
            .state()
            .stateless_validation_cache()
            .lock()
            .contains_key(&good_key)
    );
    let other = KeyPair::from_seed(vec![0x7B; 32], Algorithm::Ed25519);
    let invalid = valid.with_authority(AccountId::new(other.public_key().clone()));
    let invalid_key = crate::tx::StatelessValidationCacheKey::new(&invalid);
    fixture
        .chain
        .state()
        .stateless_validation_cache()
        .lock()
        .insert_ok(invalid_key, None, 0);
    assert!(
        fixture
            .chain
            .state()
            .stateless_validation_cache()
            .lock()
            .contains_key(&invalid_key)
    );
    let proposal = fixture.proposal(vec![invalid], fixture.cadence());
    let executor_proposal = proposal.clone();
    let rejected_header = proposal.header();
    let mut events = Vec::new();
    let (_, error) = fixture
        .validate(proposal)
        .unpack(|event| events.push(event))
        .err()
        .unwrap();
    assert!(matches!(
        *error,
        BlockValidationError::TransactionAccept(AcceptTransactionFail::SignatureVerification(_))
    ));
    assert_eq!(events.iter().filter(|event| matches!(event, PipelineEventBox::Block(block) if matches!(block.status, BlockStatus::Rejected(_)))).count(), 1);
    assert_eq!(fixture.chain.state().view().height(), 2);
    fixture
        .chain
        .take_events()
        .expect("drain previously committed events");
    assert!(
        fixture
            .chain
            .begin_proposal(
                executor_proposal,
                iroha_sumeragi::types::ControlWitness::default()
            )
            .is_err()
    );
    let published = fixture
        .chain
        .take_events()
        .expect("native rejection events");
    assert_eq!(
        published.len(),
        1,
        "only the authenticated rejection is published"
    );
    assert!(matches!(
        &published[0],
        iroha_data_model::events::EventBox::Pipeline(PipelineEventBox::Block(event))
        if event.header == rejected_header
            && event.status == BlockStatus::Rejected(Reason::TransactionValidationFailed)
    ));
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_refuses_a_forged_witness_before_its_ed25519_precheck() {
    // The forgery input of `specs/account_id_commitment.md` section 4: the user's authority with
    // another Ed25519 key as witness and that key's valid signature. The block's Ed25519 group
    // precheck gets no key for it, and admission refuses it at step W4.
    let fixture = NativeValidationFixture::new();
    let attacker = KeyPair::from_seed(vec![0x7C; 32], Algorithm::Ed25519);
    let forged = crate::unit_test_support::forged_witness_transaction(
        &fixture.transaction(2_001, None),
        &attacker,
    );
    let proposal = fixture.proposal(vec![forged], fixture.cadence());
    let (_, error) = fixture
        .validate(proposal)
        .unpack(|_| {})
        .err()
        .expect("a forged witness must not validate");
    assert!(
        matches!(
            &*error,
            BlockValidationError::TransactionAccept(AcceptTransactionFail::SignatureVerification(
                failure
            )) if failure.code() == crate::tx::SignatureRejectionCode::AuthorityWitnessMismatch
        ),
        "{error:?}"
    );
    assert_eq!(fixture.chain.state().view().height(), 2);
}

/// Every check before step S keeps precedence over the signature at the block boundary
/// (`specs/account_id_commitment.md` section 5.3; review round 1, item 4). An expired
/// transaction and one carrying retired fee metadata, each with a signature by another key,
/// are refused for the expiry and for the fee intent, not for the signature, although the
/// block's Ed25519 group precheck would fail their equations.
#[test]
fn native_validation_refuses_combined_faults_with_the_earlier_check() {
    let fixture = NativeValidationFixture::new();
    let stranger = KeyPair::from_seed(vec![0x7D; 32], Algorithm::Ed25519);
    let badly_signed = |mut tx: SignedTransaction| {
        tx.set_signature(iroha_data_model::transaction::signed::TransactionSignature(
            iroha_crypto::SignatureOf::try_new(stranger.private_key(), tx.payload())
                .expect("a signature by another key"),
        ));
        tx
    };
    let mut retired = Metadata::default();
    retired.insert(
        "fee_sponsor".parse().expect("valid metadata key"),
        iroha_primitives::json::Json::new("retired".to_owned()),
    );
    // The signing builders refuse retired fee metadata, so the stranger's signature is
    // attached to the built payload directly.
    let retired_fee_badly_signed = {
        let mut builder = TransactionBuilder::new(
            fixture.chain.network_id(),
            AccountId::new(fixture.user.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(2_001));
        let builder = builder
            .with_instructions([Log::new(Level::INFO, "native combined faults".to_owned())])
            .with_metadata(retired);
        let signature =
            iroha_crypto::Signature::try_new(stranger.private_key(), &builder.payload_hash_bytes())
                .expect("a signature by another key");
        builder
            .try_build_with_signature(signature, fixture.user.public_key())
            .expect("the fixture key controls its account")
    };
    let expired = |fail: &AcceptTransactionFail| {
        matches!(fail, AcceptTransactionFail::TransactionExpired { .. })
    };
    let fee_intent = |fail: &AcceptTransactionFail| {
        matches!(
            fail,
            AcceptTransactionFail::SignatureVerification(failure)
                if failure.code() == crate::tx::SignatureRejectionCode::MalformedSignature
                    && failure.detail.contains("fee_sponsor")
        )
    };
    let cases: [(
        &str,
        SignedTransaction,
        &dyn Fn(&AcceptTransactionFail) -> bool,
    ); 2] = [
        (
            "expired",
            badly_signed(fixture.transaction(1_001, Some(1))),
            &expired,
        ),
        (
            "retired fee metadata",
            retired_fee_badly_signed,
            &fee_intent,
        ),
    ];
    for (case, tx, expected) in cases {
        let proposal = fixture.proposal(vec![tx], fixture.cadence());
        let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().expect(case);
        assert!(
            matches!(&*error, BlockValidationError::TransactionAccept(fail) if expected(fail)),
            "{case}: {error:?}"
        );
    }
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_uses_canonical_block_time_for_ttl() {
    let fixture = NativeValidationFixture::new();
    let tx = fixture.transaction(2_001, Some(60_000));
    let proposal = fixture.proposal(vec![tx], fixture.cadence());
    assert!(proposal.header().creation_time() < Duration::from_secs(60));
    let (_, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    drop(overlay);
    // The production entry has no caller-supplied wall clock or alternate enqueue-time owner.
    let expired = fixture.transaction(1_001, Some(1));
    let proposal = fixture.proposal(vec![expired], fixture.cadence());
    assert!(fixture.validate(proposal).unpack(|_| {}).is_err());
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_enforces_original_signed_cadence_floor() {
    let fixture = NativeValidationFixture::new();
    let transaction = fixture.transaction(1_001, None);
    let proposal = fixture.proposal(vec![transaction.clone()], fixture.cadence());
    let (_, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    drop(overlay);
    let wrong = fixture
        .cadence()
        .checked_sub(Duration::from_millis(1))
        .unwrap();
    let proposal = fixture.proposal(vec![transaction.clone()], wrong);
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(matches!(
        *error,
        BlockValidationError::BlockTimeBeforeRequiredFloor { .. }
    ));
    for offset in [1, 20] {
        let later = fixture.cadence() + Duration::from_millis(offset);
        let proposal = fixture.proposal(vec![transaction.clone()], later);
        let (_, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
        drop(overlay);
    }
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_changed_original_header_before_state_publication() {
    let fixture = NativeValidationFixture::new();
    let proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    let (header, payload) = fixture.header(&proposal);
    let original_generation = fixture.chain.state().state_view_generation();
    for changed in 0..9 {
        let mut header = header.clone();
        match changed {
            0 => header.height += 1,
            1 => header.origin_view += 1,
            2 => header.payload_len += 1,
            3 => header.payload_hash.0[0] ^= 1,
            4 => header.instance.0[0] ^= 1,
            5 => header.parent_hash.0[0] ^= 1,
            6 => header.parent_result.0[0] ^= 1,
            7 => header.epoch.epoch += 1,
            8 => header.epoch.context.0[0] ^= 1,
            _ => unreachable!(),
        }
        let mut events = Vec::new();
        assert!(
            fixture
                .validate_bound(proposal.clone(), &header, &payload)
                .unpack(|event| events.push(event))
                .is_err(),
            "mutation {changed}"
        );
        assert!(
            events.is_empty(),
            "unbound source {changed} must not publish a rejection"
        );
        assert_eq!(fixture.chain.state().view().height(), 2);
        assert_eq!(
            fixture.chain.state().state_view_generation(),
            original_generation
        );
    }
}

#[test]
fn native_validation_rejects_empty_and_da_only_proposals_without_publication() {
    let fixture = NativeValidationFixture::new();
    let parent = fixture.chain.committed(2);
    let time = parent.block().header().creation_time() + fixture.cadence();
    let generation = fixture.chain.state().state_view_generation();
    for da_only in [false, true] {
        let (_, clock) = TimeSource::new_mock(time);
        let mut builder = BlockBuilder::new_with_time_source(Vec::new(), clock)
            .chain(0, Some(parent.block()))
            .with_network_input_time_floor(time)
            .unwrap();
        if da_only {
            builder = builder.with_da_commitments(Some(DaCommitmentBundle::new(vec![
                DaCommitmentRecord::new(
                    LaneId::new(0),
                    1,
                    1,
                    BlobDigest::new([0xAA; 32]),
                    ManifestDigest::new([0xBB; 32]),
                    DaProofScheme::SorafsPorBlake3,
                    BlobDigest::new([0xCC; 32]),
                    None,
                    RetentionClass::default(),
                    StorageTicketId::new([0xEE; 32]),
                    checked_da_ack_signature(0x11),
                ),
            ])));
        }
        let proposal = builder.into_unsigned_proposal();
        let mut events = Vec::new();
        let (_, error) = fixture
            .validate(proposal)
            .unpack(|event| events.push(event))
            .err()
            .unwrap();
        assert!(matches!(*error, BlockValidationError::EmptyBlock));
        assert!(events.iter().any(|event| matches!(event, PipelineEventBox::Block(block) if matches!(block.status, BlockStatus::Rejected(Reason::EmptyBlock)))));
        assert_eq!(fixture.chain.state().view().height(), 2);
        assert_eq!(fixture.chain.state().state_view_generation(), generation);
    }
}

#[test]
fn native_validation_retains_real_rejected_input_without_phantom_fragment() {
    let fixture = NativeValidationFixture::new();
    let absent = KeyPair::from_seed(vec![0x7C; 32], Algorithm::Ed25519);
    let transaction = fixture.chain.sign(
        &absent,
        [InstructionBox::from(Log::new(
            Level::INFO,
            "absent authority".to_owned(),
        ))],
        2_001,
    );
    let proposal = fixture.proposal(vec![transaction], fixture.cadence());
    let (valid, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    assert_eq!(valid.as_ref().external_transactions().count(), 1);
    assert!(
        valid
            .as_ref()
            .network_output_at(0)
            .unwrap()
            .1
            .result
            .is_err()
    );
    assert_eq!(valid.as_ref().committed_fragment_count(), Some(0));
    assert_eq!(overlay.committed_fragment_count(), 0);
    drop(overlay);
    assert_eq!(fixture.chain.state().view().height(), 2);
}

/// Issue node-local evidence for `tx` exactly as gossip ingress does: from the metadata
/// prepared at its canonical decode, through the gossip issuer.
fn record_as_gossip(state: &Arc<State>, tx: &SignedTransaction) -> bool {
    let input = crate::tx::PreparedGossipEntrypoint::decode(tx.clone().into())
        .expect("the canonical gossip frame decodes");
    let parameters = state.transaction_admission_parameters();
    let policy = parameters.require_crypto_policy().unwrap();
    let gate = crate::tx::BatchGate {
        expected_network_id: state.network_id_ref(),
        max_clock_drift: parameters.sumeragi().max_clock_drift(),
        limits: parameters.transaction(),
        admission_policy: Some(policy),
        now: tx.creation_time(),
    };
    input
        .gate(&gate)
        .and_then(|passed| passed.signed)
        .and_then(|checked| {
            checked.single_ed25519_key()?;
            checked.record_verified_gossip_ed25519(state, policy)
        })
        .is_some()
}

/// Which inputs of `block` block preparation on `fixture` takes from node-local evidence.
fn evidence_hits(fixture: &NativeValidationFixture, block: &SignedBlock) -> Vec<bool> {
    let state = fixture.chain.state();
    let parameters = state.transaction_admission_parameters();
    let policy = parameters.require_crypto_policy().unwrap();
    ValidBlock::prepare_external_transactions(
        block,
        Some(crate::tx::Ed25519EvidenceContext::new(state, policy)),
        None,
        Vec::new(),
        &ValidBlock::inputs_checked_for_test(block),
    )
    .iter()
    .map(|prepared| prepared.equation.is_some())
    .collect()
}

/// Validation outcome: the executed block wire, each input's execution verdict and the
/// fragment count, or the refused block wire, the complete refusal (`Debug`) and its
/// transaction acceptance failure; with every pipeline event in order.
type NativeOutcome = (
    Result<(Vec<u8>, Vec<bool>, usize), (Vec<u8>, String, Option<AcceptTransactionFail>)>,
    Vec<PipelineEventBox>,
);

fn native_outcome(fixture: &NativeValidationFixture, proposal: SignedBlock) -> NativeOutcome {
    let mut events = Vec::new();
    let outcome = match fixture
        .validate(proposal)
        .unpack(|event| events.push(event))
    {
        Ok((valid, overlay)) => {
            let block = valid.as_ref();
            let verdicts = (0..block.external_entrypoint_count())
                .map(|input| {
                    let input = u32::try_from(input).unwrap();
                    block.network_output_at(input).unwrap().1.result.is_ok()
                })
                .collect();
            Ok((
                block.encode_wire().unwrap(),
                verdicts,
                overlay.committed_fragment_count(),
            ))
        }
        Err((refused, error)) => {
            let rendered = format!("{error:?}");
            let accept = match *error {
                BlockValidationError::TransactionAccept(failure) => Some(failure),
                _ => None,
            };
            Err((refused.encode_wire().unwrap(), rendered, accept))
        }
    };
    (outcome, events)
}

/// Validate one proposal, byte-equal on two nodes of the same certified history, on `cold`
/// (no node-local evidence) and then on `warm` (gossip-issued records), and require the same
/// outcome and pipeline events. `hits` names the inputs whose metadata and equation block
/// preparation on `warm` takes from a record; on `cold` it takes none.
///
/// `cold` runs first, so its verdicts are computed in full: no success the run with records
/// leaves in this thread's Ed25519 verifier cache can decide them. The run on `warm` may find
/// `cold`'s successes in that cache; that the cache and the evidence-backed chunk verifier give
/// the plain batch verdicts is `iroha_crypto`'s
/// `exact_equations_preserve_full_mixed_and_duplicate_batch_verdicts_and_tls`.
fn validate_with_and_without_gossip_evidence(
    warm: &NativeValidationFixture,
    cold: &NativeValidationFixture,
    inputs: Vec<SignedTransaction>,
    hits: &[bool],
) -> NativeOutcome {
    let proposal = warm.proposal(inputs.clone(), warm.cadence());
    let same = cold.proposal(inputs, cold.cadence());
    assert_eq!(proposal.encode_wire().unwrap(), same.encode_wire().unwrap());
    assert_eq!(evidence_hits(warm, &proposal), hits);
    assert_eq!(evidence_hits(cold, &same), vec![false; hits.len()]);
    let (cold_outcome, cold_events) = native_outcome(cold, same);
    let (warm_outcome, warm_events) = native_outcome(warm, proposal);
    assert_eq!(warm_outcome, cold_outcome);
    assert_eq!(warm_events, cold_events);
    // Validation commits nothing on either node.
    assert_eq!(warm.chain.state().view().height(), 2);
    assert_eq!(cold.chain.state().view().height(), 2);
    (warm_outcome, warm_events)
}

#[test]
fn gossip_evidence_leaves_native_validation_verdicts_outputs_and_events_unchanged() {
    let _cache = crate::tx::isolate_ed25519_evidence();
    // Two nodes on the same certified history; only `warm` received the inputs by gossip.
    let warm = NativeValidationFixture::new();
    let cold = NativeValidationFixture::new();
    let accepted = warm.transaction(2_001, None);
    // A valid signature by a key that has no account: admitted, then rejected in execution.
    let absent = KeyPair::from_seed(vec![0x7C; 32], Algorithm::Ed25519);
    let rejected = warm.chain.sign(
        &absent,
        [InstructionBox::from(Log::new(
            Level::INFO,
            "absent authority".to_owned(),
        ))],
        2_002,
    );
    for tx in [&accepted, &rejected] {
        assert!(record_as_gossip(warm.chain.state(), tx));
    }
    let (outcome, _) = validate_with_and_without_gossip_evidence(
        &warm,
        &cold,
        vec![accepted, rejected],
        &[true, true],
    );
    let Ok((_, verdicts, _)) = &outcome else {
        panic!("both inputs are admitted and executed: {outcome:?}");
    };
    assert_eq!(verdicts, &[true, false]);
}

#[test]
fn gossip_evidence_never_serves_another_envelope_in_native_validation() {
    let _cache = crate::tx::isolate_ed25519_evidence();
    let warm = NativeValidationFixture::new();
    let cold = NativeValidationFixture::new();
    let accepted = warm.transaction(2_001, None);
    assert!(record_as_gossip(warm.chain.state(), &accepted));
    // Another intent carrying the recorded input's signature: block preparation finds the
    // record by that signature and misses on the intent hash, so this input is prepared and
    // verified in full and the block is refused exactly as on the node without the record.
    let mut transplanted = warm.transaction(2_003, None);
    transplanted.set_signature(accepted.signature().clone());
    let (outcome, _) = validate_with_and_without_gossip_evidence(
        &warm,
        &cold,
        vec![accepted, transplanted],
        &[true, false],
    );
    let Err((_, _, Some(AcceptTransactionFail::SignatureVerification(failure)))) = &outcome else {
        panic!("the block is refused for a signature: {outcome:?}");
    };
    assert_eq!(
        failure.code(),
        crate::tx::SignatureRejectionCode::InvalidSignature
    );
}

include!("native_da_validation_tests.rs");

include!("native_input_validation_tests.rs");

include!("native_expansion_receiver_tests.rs");

include!("canonical_carrier_source_tests.rs");
