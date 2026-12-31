// Actual ordinary admission checks against native certified execution history.

#[test]
fn native_validation_rejects_duplicate_original_transactions() {
    let fixture = NativeValidationFixture::new();
    let tx = fixture.transaction(2_001, None);
    let proposal = fixture.proposal(vec![tx.clone(), tx], fixture.cadence());
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(matches!(
        *error,
        BlockValidationError::DuplicateTransactions
    ));
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_replayed_sealed_signed_identity_from_actual_history() {
    let mut fixture = NativeValidationFixture::new();
    let authority = AccountId::new(fixture.user.public_key().clone());
    let (_, reveal) = crate::block::tests::sealed_set_key_entrypoints(
        fixture.chain.network_id(),
        &authority,
        &fixture.user,
        1,
        9,
        Name::from_str("sealed_replay_native").unwrap(),
    );
    let TransactionEntrypoint::SealedReveal(sealed) = &reveal else {
        unreachable!()
    };
    // The signed identity is in real committed history. The different sealed carrier has
    // never committed, so checking only its outer hash would miss the replay.
    assert_eq!(
        fixture
            .chain
            .commit(vec![sealed.signed_transaction().clone()]),
        vec![true]
    );
    let proposal = fixture.proposal_from_inputs(
        &[AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
            reveal,
        ))],
        fixture.cadence(),
    );
    let prepared = ValidBlock::prepare_external_transactions(
        &proposal,
        None,
        None,
        Vec::new(),
        &ValidBlock::inputs_checked_for_test(&proposal),
    );
    {
        let view = fixture.chain.state().view();
        let transactions = crate::state::StateReadOnlyWithTransactions::transactions(&view);
        let (signed_heights, carrier_heights) = ValidBlock::committed_transaction_heights(
            &proposal,
            &prepared,
            transactions,
            &ValidBlock::inputs_checked_for_test(&proposal),
            None,
        );
        assert!(signed_heights[0].is_some());
        assert!(carrier_heights[0].is_none());
    }
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(matches!(
        *error,
        BlockValidationError::HasCommittedTransactions
    ));
    assert_eq!(fixture.chain.state().view().height(), 3);
}

/// Enough identities that a real pool divides the lookup, from every input shape.
#[test]
fn committed_heights_of_every_input_shape_are_the_same_through_a_real_pool() {
    use iroha_data_model::governance::anonymous_ballot::{
        AdmissionNonceV1, AdmissionStampV1, AnonymousBallotEnvelopeV1, AnonymousBallotV1,
        BallotChoiceV1, BallotProofBytesV1, BallotScopeV1, CanonicalAnonymousBallotEnvelopeV1,
        NullifierV1, ProofProfileIdV1, VoteAuthorizationV1,
    };

    let fixture = NativeValidationFixture::new();
    let network = fixture.chain.network_id();
    let authority = AccountId::new(fixture.user.public_key().clone());
    let mut builder = iroha_data_model::block::builder::BlockBuilder::new(
        iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::new(4).unwrap(),
            None,
            None,
            4_000,
            0,
        ),
    );
    for index in 0..320_u64 {
        let (
            TransactionEntrypoint::SealedCommitment(commitment),
            TransactionEntrypoint::SealedReveal(reveal),
        ) = crate::block::tests::sealed_set_key_entrypoints(
            network,
            &authority,
            &fixture.user,
            1,
            9,
            Name::from_str(&format!("pool_lookup_{index}")).unwrap(),
        )
        else {
            unreachable!()
        };
        builder.push_transaction(fixture.transaction(2_001 + index, None));
        builder.push_sealed_transaction_commitment(commitment);
        builder.push_sealed_transaction_reveal(reveal);
        if index % 5 == 0 {
            // Structural input only; nothing here judges the large proof.
            let mut nullifier = [0; 128];
            nullifier[..8].copy_from_slice(&index.to_le_bytes());
            let envelope = AnonymousBallotEnvelopeV1 {
                network_id: network,
                ballot: AnonymousBallotV1 {
                    scope: BallotScopeV1::new([0x44; 64]),
                    vote: BallotChoiceV1::Aye,
                    nullifier: NullifierV1::new(nullifier),
                    auth_v: VoteAuthorizationV1::new([0x55; 64]),
                    profile_id: ProofProfileIdV1::V1,
                    stamp: AdmissionStampV1 {
                        nonce: AdmissionNonceV1::new([0x66; 32]),
                    },
                    proof: BallotProofBytesV1::new(vec![0x6b; BallotProofBytesV1::LENGTH]).unwrap(),
                },
            };
            builder.push_anonymous_ballot(
                CanonicalAnonymousBallotEnvelopeV1::from_envelope(&envelope).unwrap(),
            );
        }
    }
    let block = builder.build_with_signature(0, fixture.user.private_key());

    let signed_identity = |entry: &TransactionEntrypoint| match entry {
        TransactionEntrypoint::External(signed) => Some(signed.hash_as_entrypoint()),
        TransactionEntrypoint::SealedReveal(reveal) => {
            Some(reveal.signed_transaction().hash_as_entrypoint())
        }
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            None
        }
    };
    let entries = block.external_entrypoints_slice();
    let carriers: Vec<_> = entries.iter().map(TransactionEntrypoint::hash).collect();
    let signed: Vec<_> = entries.iter().filter_map(signed_identity).collect();
    let identities: BTreeSet<_> = carriers.iter().chain(&signed).copied().collect();
    assert_eq!(identities.len(), 4 * 320 + 64);

    // Three committed heights, the last one still the tip, and two absent fifths.
    let storage = crate::state::storage_transactions::TransactionsStorage::new();
    let mut committed = std::collections::BTreeMap::new();
    for height in 1..=3 {
        let at = std::num::NonZeroUsize::new(height).unwrap();
        let keys: BTreeSet<_> = identities.iter().skip(height).step_by(5).copied().collect();
        committed.extend(keys.iter().map(|key| (*key, at)));
        let mut history = storage.block();
        history.insert_block(keys, at);
        history.commit().unwrap();
    }
    let expect = |keys: &[HashOf<TransactionEntrypoint>]| -> Vec<_> {
        keys.iter().map(|key| committed.get(key).copied()).collect()
    };
    let expected = (expect(&signed), expect(&carriers));
    let shape = |entry: &TransactionEntrypoint| match entry {
        TransactionEntrypoint::External(_) => 0,
        TransactionEntrypoint::SealedCommitment(_) => 1,
        TransactionEntrypoint::SealedReveal(_) => 2,
        TransactionEntrypoint::AnonymousBallot(_) => 3,
    };
    for wanted in 0..4 {
        let heights: BTreeSet<_> = entries
            .iter()
            .zip(&expected.1)
            .filter(|(entry, _)| shape(entry) == wanted)
            .map(|(_, height)| *height)
            .collect();
        assert_eq!(heights.len(), 4, "shape {wanted} has every answer");
    }

    let checked = ValidBlock::inputs_checked_for_test(&block);
    let prepared =
        ValidBlock::prepare_external_transactions(&block, None, None, Vec::new(), &checked);
    let view = storage.view();
    for threads in [None, Some(2), Some(5)] {
        let pool = threads.map(|threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
        });
        let found = ValidBlock::committed_transaction_heights(
            &block,
            &prepared,
            &view,
            &checked,
            pool.as_ref(),
        );
        assert_eq!(found, expected, "{threads:?} threads");
    }
}

#[test]
fn native_validation_rejects_missing_original_execution_context() {
    let fixture = NativeValidationFixture::new();
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    proposal.set_execution_context(None);
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(*error, BlockValidationError::ExecutionContextInvalid(ref message) if message.contains("missing execution context"))
    );
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_execution_context_route_substitution() {
    let fixture = NativeValidationFixture::new();
    let tx = fixture.transaction(2_001, None);
    let mut proposal = fixture.proposal(vec![tx.clone()], fixture.cadence());
    proposal.set_execution_context(Some(BlockExecutionContextBundle::new(vec![
        ExternalExecutionContext::new(
            tx.hash_as_entrypoint(),
            LaneId::new(7),
            DataSpaceId::UNIVERSAL,
        ),
    ])));
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(*error, BlockValidationError::ExecutionContextInvalid(ref message) if message.contains("native committed execution route"))
    );
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_unknown_execution_context_version_before_publication() {
    let fixture = NativeValidationFixture::new();
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    let generation = fixture.chain.state().state_view_generation();
    let mut context = proposal.execution_context().unwrap().clone();
    context.version = BLOCK_EXECUTION_CONTEXT_BUNDLE_VERSION_V1 + 1;
    proposal.set_execution_context(Some(context));
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(*error, BlockValidationError::ExecutionContextInvalid(ref message)
        if message.contains("unsupported block execution-context bundle version"))
    );
    assert_eq!(fixture.chain.state().view().height(), 2);
    assert_eq!(fixture.chain.state().state_view_generation(), generation);
}

#[test]
fn native_validation_rejects_incomplete_original_execution_context() {
    let fixture = NativeValidationFixture::new();
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    let generation = fixture.chain.state().state_view_generation();
    let mut context = proposal.execution_context().unwrap().clone();
    context.external.clear();
    proposal.set_execution_context(Some(context));
    assert!(fixture.validate(proposal).unpack(|_| {}).is_err());
    assert_eq!(fixture.chain.state().view().height(), 2);
    assert_eq!(fixture.chain.state().state_view_generation(), generation);
}

#[test]
fn native_execution_rejects_forged_and_zero_advertised_fragment_counts() {
    let fixture = NativeValidationFixture::new();
    let proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    let (_, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
    assert_eq!(overlay.committed_fragment_count(), 1);
    assert_eq!(
        ValidBlock::validated_committed_fragment_count(&overlay, Some(1)).unwrap(),
        1
    );
    for actual in [0, 99] {
        assert!(
            matches!(ValidBlock::validated_committed_fragment_count(&overlay, Some(actual)),
            Err(BlockValidationError::CommittedFragmentCountMismatch { expected: 1, actual: rejected }) if rejected == actual)
        );
    }
    drop(overlay);
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_enforces_fraud_policy_with_a_populated_stateless_cache() {
    use iroha_data_model::fraud::{FraudAdmissionPolicyV1, FraudRiskBandV1};
    use iroha_primitives::json::Json;
    let fixture = NativeValidationFixture::with_configuration(|config| {
        config.pipeline.stateless_cache_cap = 64;
        config
            .genesis_parameters
            .push(iroha_data_model::parameter::Parameter::Custom(
                FraudAdmissionPolicyV1 {
                    enabled: true,
                    required_minimum_band: Some(FraudRiskBandV1::High),
                    missing_assessment_permitted: false,
                    ..FraudAdmissionPolicyV1::protocol_default()
                }
                .into_custom_parameter(),
            ));
    });
    let mut low_assessment = Metadata::default();
    low_assessment.insert("fraud_assessment_band".parse().unwrap(), Json::new("low"));
    low_assessment.insert(
        "fraud_assessment_score_bps".parse().unwrap(),
        Json::new(100_u64),
    );
    low_assessment.insert(
        "fraud_assessment_tenant".parse().unwrap(),
        Json::new("native-test"),
    );
    for (transaction, expected_message) in [
        (
            fixture.transaction(2_001, None),
            "fraud monitoring requires an attached assessment",
        ),
        (
            fixture.transaction_with_metadata(2_001, None, low_assessment),
            "below required minimum",
        ),
    ] {
        for _ in 0..2 {
            let proposal = fixture.proposal(vec![transaction.clone()], fixture.cadence());
            let (valid, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
            let rejection = valid
                .as_ref()
                .network_output_at(0)
                .unwrap()
                .1
                .result
                .as_ref()
                .unwrap_err();
            assert!(matches!(rejection,
            iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                iroha_data_model::ValidationFail::NotPermitted(message)
            ) if message.contains(expected_message)));
            drop(overlay);
        }
        assert!(
            fixture
                .chain
                .state()
                .stateless_validation_cache()
                .lock()
                .contains_key(&crate::tx::StatelessValidationCacheKey::new(&transaction),)
        );
    }
    assert_eq!(fixture.chain.state().view().height(), 2);
}

/// A proposal's wire parts, to change a payload without re-deriving its header.
#[derive(norito::NoritoSchema, norito::codec::Decode, norito::codec::Encode)]
#[norito_schema(
    name = "iroha_core::block::valid::tests::native_validation_tests::MutableProposalWire"
)]
struct MutableProposalWire {
    signatures: iroha_data_model::block::BlockSignatures,
    payload: iroha_data_model::block::BlockPayload,
    result: Option<iroha_data_model::block::BlockResult>,
    commit_certificate: Option<iroha_data_model::block::CommitCertificate>,
}

/// `proposal` with its payload changed by `change` and nothing re-derived.
fn with_changed_payload(
    proposal: &SignedBlock,
    change: impl FnOnce(&mut iroha_data_model::block::BlockPayload),
) -> SignedBlock {
    use norito::codec::DecodeAll as _;
    let encoded = norito::codec::Encode::encode(proposal);
    let mut wire = MutableProposalWire::decode_all(&mut encoded.as_slice()).unwrap();
    change(&mut wire.payload);
    SignedBlock::decode_all(&mut norito::codec::Encode::encode(&wire).as_slice()).unwrap()
}

/// Block validation gates every signed input immediately before the first operation that
/// reads an input's identity (`specs/account_id_commitment.md` section 9.4, D2), and so does
/// the node driver's parent-service preparation before validation, whose first check compares
/// the header's Merkle root over the inputs. An input one
/// byte over the governed L, with local evidence for its exact envelope retained (warm) and
/// without it (cold), and a correctly bound input with a policy-denied algorithm cost no
/// identity hash (as the data model's `identity_probe` counts every entry point call), metadata
/// depth parse or evidence lookup; an admitted input of the same authority is the positive
/// control on the same path. A refused input's verdict is held until its own admission
/// position: with a duplicate of itself or another refused input it reports the first refused
/// input's refusal, a covered input's duplicate keeps its place before it, and every check
/// that reads no input (the execution context header, its presence and length, and the block
/// time floor) keeps its place and its outcome, as on main. The committed execution route
/// derives digests from an input's content, so a refused input is not routed and a substituted
/// route in its context entry leaves its held refusal as the verdict. The retry tests below
/// cover local deferrals. No block here commits, so the chain does not advance.
#[test]
#[allow(clippy::too_many_lines)]
fn native_validation_gates_every_input_before_hashing_it() {
    use crate::tx::admission_work::Watch;
    // Use the smallest admissible cap and pad the signed envelope one byte past it.
    let max_tx_bytes =
        u32::try_from(iroha_data_model::parameter::system::MAX_TX_BYTES_FLOOR_V1).unwrap();
    let oversized_keys = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let denied_keys = KeyPair::random_with_algorithm(Algorithm::MlDsa);
    let oversized_authority = AccountId::new(oversized_keys.public_key().clone());
    let denied_authority = AccountId::new(denied_keys.public_key().clone());
    let fixture = NativeValidationFixture::with_configuration(|config| {
        // The denied authority stays unregistered: genesis refuses an account whose controller
        // the committed policy denies, and the gate refuses its input before any state read.
        config
            .genesis_instructions
            .push(Register::account(Account::new(oversized_authority.clone())).into());
        // Match the governed limits in `sumeragi::payload::resource_contract_tests`.
        // Keep enough block space for several oversized inputs so the transaction
        // limit is the first refusal. Never raise the statement cap above policy.
        use iroha_data_model::parameter::{
            Parameter,
            system::{
                BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES, SumeragiParameter,
                TransactionParameter, resource_coherence::maximal_action_transaction_bytes,
            },
        };
        let signatures = core::num::NonZeroU64::MIN;
        let action = u32::try_from(
            u64::from(max_tx_bytes) - maximal_action_transaction_bytes(0, signatures).unwrap(),
        )
        .unwrap();
        config.genesis_parameters.extend([
            Parameter::Transaction(TransactionParameter::MaxTxBytes(
                core::num::NonZeroU64::new(u64::from(max_tx_bytes)).unwrap(),
            )),
            Parameter::Transaction(TransactionParameter::MaxSignatures(signatures)),
            Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
                core::num::NonZeroU32::new(
                    BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES + 4 * max_tx_bytes,
                )
                .unwrap(),
            )),
        ]);
        config.genesis_instructions.push(
            iroha_data_model::isi::privacy::SchedulePrivacyConsensusPolicyUpdateV1::new(
                2,
                iroha_data_model::privacy::PrivacyConsensusLimitsV1 {
                    max_proof_bytes_per_action: action,
                    max_action_bytes: action,
                    max_privacy_bytes_per_transaction: max_tx_bytes,
                    max_privacy_bytes_per_block: max_tx_bytes,
                    max_statement_and_encrypted_output_bytes_per_transaction: action.min(
                        iroha_data_model::privacy::TAIRA_PRIVACY_MAX_STATEMENT_AND_ENCRYPTED_OUTPUT_BYTES_PER_TRANSACTION_V1,
                    ),
                    ..iroha_data_model::privacy::PrivacyConsensusLimitsV1::taira_default()
                },
            )
            .into(),
        );
    });
    let signed_by = |keys: &KeyPair, created_ms: u64, metadata: Metadata| {
        let mut builder = TransactionBuilder::new(
            fixture.chain.network_id(),
            AccountId::new(keys.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(created_ms));
        builder
            .with_instructions([Log::new(Level::INFO, format!("gate probe {created_ms}"))])
            .with_metadata(metadata)
            .sign(keys.private_key())
    };
    // Measure this actual signed frame. At this padding size the Norito length prefixes
    // have the same width before and after trimming the excess.
    let one_over = |created_ms| {
        let target = usize::try_from(max_tx_bytes).unwrap() + 1;
        let padded = |bytes: usize| {
            let mut metadata = Metadata::default();
            // Even the sizing probe must fit each JSON value's independent limit.
            for (name, len) in [("left", bytes / 2), ("right", bytes - bytes / 2)] {
                metadata.insert(
                    name.parse().unwrap(),
                    iroha_primitives::json::Json::new("x".repeat(len)),
                );
            }
            signed_by(&oversized_keys, created_ms, metadata)
        };
        let measured = padded(target).canonical_frame_len().unwrap();
        let signed = padded(target - (measured - target));
        assert_eq!(signed.canonical_frame_len().unwrap(), target);
        signed
    };
    let oversized = one_over(2_001);
    let denied = signed_by(&denied_keys, 2_002, Metadata::default());
    // Only the cadence sets the time floor for these inputs.
    let early_oversized = one_over(1_001);
    let early_denied = signed_by(&denied_keys, 1_001, Metadata::default());
    let is_limit = |error: &BlockValidationError| {
        matches!(
            error,
            BlockValidationError::TransactionAccept(AcceptTransactionFail::TransactionLimit(limit))
                if limit.reason == format!("Transaction size {} bytes exceeds limit {max_tx_bytes} bytes", max_tx_bytes + 1)
        )
    };
    let is_denied = |error: &BlockValidationError| {
        matches!(
            error,
            BlockValidationError::TransactionAccept(
                AcceptTransactionFail::SignatureVerification(failure)
            ) if failure.code() == crate::tx::SignatureRejectionCode::AlgorithmNotPermitted
        )
    };
    /// A fault a check that reads no input finds; a substituted Merkle root, a first context
    /// entry naming another entrypoint or a first context entry naming another route (which
    /// only a read of the input finds); or none.
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        None,
        MissingContext,
        UnknownContextVersion,
        ContextLengthMismatch,
        SubstitutedRoute,
        BlockTimeFloor,
        ForeignMerkleRoot,
        OwnAlignment,
    }
    let build = |transactions: Vec<SignedTransaction>, fault: Fault| {
        let cadence = match fault {
            Fault::BlockTimeFloor => fixture
                .cadence()
                .checked_sub(Duration::from_millis(1))
                .unwrap(),
            _ => fixture.cadence(),
        };
        let mut proposal = fixture.proposal(transactions, cadence);
        let mut context = proposal.execution_context().cloned();
        match fault {
            Fault::None | Fault::BlockTimeFloor | Fault::ForeignMerkleRoot => {}
            Fault::MissingContext => context = None,
            Fault::UnknownContextVersion => {
                context.as_mut().unwrap().version = BLOCK_EXECUTION_CONTEXT_BUNDLE_VERSION_V1 + 1;
            }
            // One context more than the block's inputs: popping the only one would leave an
            // empty bundle, which the payload stores as no context at all.
            Fault::ContextLengthMismatch => {
                let bundle = context.as_mut().unwrap();
                let extra = bundle.external[0].clone();
                bundle.external.push(extra);
            }
            Fault::SubstitutedRoute => {
                let bundle = context.as_mut().unwrap();
                let recorded = bundle.external[0].entrypoint_hash;
                bundle.external[0] =
                    ExternalExecutionContext::new(recorded, LaneId::new(7), DataSpaceId::UNIVERSAL);
            }
            // The first input's own entry keeps its route and names another entrypoint.
            Fault::OwnAlignment => {
                context.as_mut().unwrap().external[0].entrypoint_hash =
                    HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"foreign entrypoint"));
            }
        }
        proposal.set_execution_context(context);
        if matches!(fault, Fault::ForeignMerkleRoot) {
            proposal = with_changed_payload(&proposal, |payload| {
                payload.header.merkle_root = Some(HashOf::from_untyped_unchecked(
                    iroha_crypto::Hash::new(b"foreign merkle root"),
                ));
            });
        }
        proposal
    };
    let refuse = |transactions: Vec<SignedTransaction>, fault: Fault| {
        // Every proposal is built before the watches start.
        let proposal = build(transactions, fault);
        let oversized_watch = Watch::new(&oversized_authority);
        let denied_watch = Watch::new(&denied_authority);
        let raw = [&oversized_authority, &denied_authority]
            .map(iroha_data_model::transaction::signed::identity_probe::Watch::new);
        let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
        for watch in [&oversized_watch, &denied_watch] {
            let work = watch.work();
            assert_eq!(
                (
                    work.identity_hashes,
                    work.json_traversals,
                    work.evidence_lookups
                ),
                (0, 0, 0),
                "{fault:?}, {error:?}: {work:?}"
            );
        }
        for raw in &raw {
            assert_eq!(
                raw.hashes(),
                0,
                "{fault:?}, {error:?}: an identity entry point ran"
            );
        }
        *error
    };
    let context_refusal = |needle: &'static str| move |error: &BlockValidationError| matches!(error, BlockValidationError::ExecutionContextInvalid(message) if message.contains(needle));
    let is_floor = |error: &BlockValidationError| {
        matches!(
            error,
            BlockValidationError::BlockTimeBeforeRequiredFloor { .. }
        )
    };
    // Cold: no evidence for either envelope.
    assert!(is_limit(&refuse(vec![oversized.clone()], Fault::None)));
    assert!(is_denied(&refuse(vec![denied.clone()], Fault::None)));
    // Two input faults: a refused input is not hashed, so its duplicate and a later refused
    // input do not take precedence over its own refusal; the first refused input in block
    // order is the one reported.
    assert!(is_limit(&refuse(
        vec![oversized.clone(), oversized.clone()],
        Fault::None
    )));
    assert!(is_denied(&refuse(
        vec![denied.clone(), oversized.clone()],
        Fault::None
    )));
    assert!(is_limit(&refuse(
        vec![oversized.clone(), denied.clone()],
        Fault::None
    )));
    // A covered input's duplicate is found before any input's admission, as on main.
    let covered = fixture.transaction(2_003, None);
    assert!(matches!(
        refuse(
            vec![denied.clone(), covered.clone(), covered.clone()],
            Fault::None
        ),
        BlockValidationError::DuplicateTransactions
    ));
    let admitted = signed_by(&oversized_keys, 2_004, Metadata::default());
    // Under a gate that refuses an input, or with no gate
    // (an unreadable policy, which validation refuses later), it leaves the root to validation
    // and hashes nothing, and it still compares every other commitment in place. Under a gate
    // that covers every input of this block it compares the root, as on main; a proof made for
    // another block covers none of this block's inputs.
    {
        let view = fixture.chain.state().view();
        let driver = |proposal: &SignedBlock| {
            let inputs = ValidBlock::gate_inputs_before_validation(proposal, &view, None);
            ValidBlock::validate_proposal_commitments_after_gate(proposal, inputs.as_ref())
        };
        let differs = Err("proposal header commitments differ from their actual payload".into());
        for (refused, authority) in [
            (&oversized, &oversized_authority),
            (&denied, &denied_authority),
        ] {
            let root = build(vec![refused.clone()], Fault::ForeignMerkleRoot);
            let context =
                with_changed_payload(&build(vec![refused.clone()], Fault::None), |payload| {
                    payload.header.execution_context_hash = None;
                });
            let raw = iroha_data_model::transaction::signed::identity_probe::Watch::new(authority);
            assert_eq!(driver(&root), Ok(()));
            assert_eq!(
                ValidBlock::validate_proposal_commitments_after_gate(&root, None),
                Ok(())
            );
            assert_eq!(driver(&context), differs);
            assert_eq!(raw.hashes(), 0, "the driver hashed a refused input");
            drop(raw);
            assert_eq!(root.validate_proposal_commitments(), differs);
        }
        let root = build(vec![admitted.clone()], Fault::ForeignMerkleRoot);
        let other = build(vec![admitted.clone()], Fault::None);
        let other_inputs = ValidBlock::gate_inputs_before_validation(&other, &view, None).unwrap();
        let raw =
            iroha_data_model::transaction::signed::identity_probe::Watch::new(&oversized_authority);
        assert_eq!(
            ValidBlock::validate_proposal_commitments_after_gate(&root, Some(&other_inputs)),
            Ok(())
        );
        assert_eq!(raw.hashes(), 0, "a foreign proof unlocked the root");
        assert_eq!(driver(&root), differs);
        assert!(raw.hashes() > 0, "the control compares its root");
    }
    // Each refused input with each fault a check that reads no input finds: that check keeps
    // its place before the input's admission and its outcome, as on main. The early inputs
    // carry the same refusals.
    assert!(is_limit(&refuse(
        vec![early_oversized.clone()],
        Fault::None
    )));
    assert!(is_denied(&refuse(vec![early_denied.clone()], Fault::None)));
    for (refused, early) in [(&oversized, &early_oversized), (&denied, &early_denied)] {
        assert!(context_refusal("missing execution context")(&refuse(
            vec![refused.clone()],
            Fault::MissingContext
        )));
        assert!(context_refusal(
            "unsupported block execution-context bundle version"
        )(&refuse(
            vec![refused.clone()],
            Fault::UnknownContextVersion
        )));
        assert!(context_refusal("execution context length mismatch")(
            &refuse(vec![refused.clone()], Fault::ContextLengthMismatch)
        ));
        let floor = refuse(vec![early.clone()], Fault::BlockTimeFloor);
        assert!(is_floor(&floor), "{floor:?}");
    }
    // Each fault that only a read of the refused input finds: its alignment hash, the root
    // over its leaf, or its committed execution route, which derives digests from its content.
    // None of these runs on a refused input, so its held refusal is the verdict. An admitted
    // input with a substituted route is refused at the route check
    // (`native_validation_rejects_execution_context_route_substitution`).
    for refused in [&oversized, &denied] {
        for fault in [
            Fault::OwnAlignment,
            Fault::ForeignMerkleRoot,
            Fault::SubstitutedRoute,
        ] {
            let error = refuse(vec![refused.clone()], fault);
            if core::ptr::eq(refused, &oversized) {
                assert!(is_limit(&error), "{error:?}");
            } else {
                assert!(is_denied(&error), "{error:?}");
            }
        }
    }
    // The positive control on the same path: an admitted input of the same authority is
    // identified, after its checks, through the counted entry points.
    {
        let proposal = build(vec![admitted.clone()], Fault::None);
        let raw =
            iroha_data_model::transaction::signed::identity_probe::Watch::new(&oversized_authority);
        let work = Watch::new(&oversized_authority);
        let (_, overlay) = fixture.validate(proposal).unpack(|_| {}).unwrap();
        drop(overlay);
        assert!(raw.hashes() > 0, "the control derives its identities");
        let counts = work.work();
        assert!(
            counts.identity_hashes > 0 && counts.json_traversals > 0 && counts.evidence_lookups > 0,
            "{counts:?}"
        );
    }
    // Warm: Torii recorded evidence for the oversized envelope under limits that admitted
    // it. The block refuses it at L without looking the record up.
    let _evidence = crate::tx::isolate_ed25519_evidence();
    let policy = crate::sumeragi::test_chain::crypto_fixture_policy();
    let decoded = crate::tx::DecodedVersionedSignedTransaction::decode_versioned(
        &iroha_version::codec::EncodeVersioned::encode_versioned(&oversized),
    )
    .unwrap();
    assert!(
        decoded
            .single_ed25519_batch_parts(
                &fixture.chain.network_id(),
                Duration::ZERO,
                iroha_data_model::parameter::TransactionParameters::default(),
                &policy,
                &crate::tx::AdmissionTime::fixed_for_test(oversized.creation_time()),
            )
            .is_some()
    );
    assert!(
        decoded
            .record_verified_ed25519(fixture.chain.state(), &policy)
            .is_some()
    );
    assert!(is_limit(&refuse(vec![oversized.clone()], Fault::None)));
    assert!(is_limit(&refuse(
        vec![oversized.clone(), oversized],
        Fault::None
    )));
    assert_eq!(fixture.chain.state().view().height(), 2);
}

/// Use an isolated signer so concurrent native fixtures cannot affect raw hash counts.
fn retry_proposal(
    fixture: &NativeValidationFixture,
    algorithm: Algorithm,
    wrong_root: bool,
) -> SignedBlock {
    let keys = KeyPair::random_with_algorithm(algorithm);
    let mut builder = TransactionBuilder::new(
        fixture.chain.network_id(),
        AccountId::new(keys.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(2_005));
    let input = builder
        .with_instructions([Log::new(Level::INFO, "retry".into())])
        .sign(keys.private_key());
    let mut proposal = fixture.proposal(vec![input], fixture.cadence());
    assert!(proposal.header().height().get() > 2);
    if wrong_root {
        return with_changed_payload(&proposal, |payload| {
            payload.header.merkle_root = Some(HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"foreign merkle root"),
            ));
        });
    }
    let mut context = proposal.execution_context().cloned().unwrap();
    context.external[0].entrypoint_hash =
        HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"foreign entrypoint"));
    proposal.set_execution_context(Some(context));
    proposal
}

/// Shape 1. A local length refusal initially prevents alignment of the faulty input.
#[test]
fn retry_after_length_deferral_rejects_the_same_misaligned_block() {
    let fixture = NativeValidationFixture::new();
    let proposal = retry_proposal(&fixture, Algorithm::Ed25519, false);
    let original = proposal.encode_wire().unwrap();
    let authority = proposal
        .external_transactions()
        .next()
        .unwrap()
        .authority()
        .clone();
    let raw = iroha_data_model::transaction::signed::identity_probe::Watch::new(&authority);
    {
        let state = fixture.chain.state();
        let view = state.view();
        // Limit only the count. Encoding the context and routing metadata have independent
        // budgets. The real gate retains the refusal even after the count's scope ends.
        let (_, inputs_checked) = ValidBlock::validate_execution_context_with_state(
            &proposal,
            &view,
            state.pipeline_parallelism(),
            || {
                let mut gated = None;
                let _ = norito::core::with_bounded_encode_work(
                    norito::core::EncodeWorkLimits {
                        max_frame_bytes: 1 << 20,
                        max_byte_visits: 64,
                        max_operations: 1 << 20,
                        max_depth: 64,
                    },
                    || {
                        gated = ValidBlock::gate_inputs_before_validation(&proposal, &view, None);
                        Ok(())
                    },
                );
                gated
            },
        )
        .unwrap_or_else(|error| panic!("alignment should skip a deferred input: {error:?}"));
        let params = view.world().parameters();
        let mut snapshot = StaticValidationData {
            expected_block_height: usize::try_from(proposal.header().height().get()).unwrap(),
            max_clock_drift: params.sumeragi().max_clock_drift(),
            tx_params: params.transaction(),
            crypto_policy: Some(params.require_crypto_policy().unwrap()),
            pipeline_cfg: view.pipeline().clone(),
            pipeline_parallelism: state.pipeline_parallelism().clone(),
            aggregate_lane: view.nexus().routing_policy.default_lane,
            inputs_checked,
        };
        let prepared = ValidBlock::prepare_external_transactions(
            &proposal,
            None,
            None,
            Vec::new(),
            &snapshot.inputs_checked,
        );
        #[cfg(feature = "telemetry")]
        let metrics = Some(view.metrics());
        #[cfg(not(feature = "telemetry"))]
        let metrics = ();
        let error = ValidBlock::validate_static_with_snapshot(
            &proposal,
            view.network_id(),
            fixture.chain.genesis_account(),
            &mut snapshot,
            &[None],
            &[None],
            &prepared,
            metrics,
        )
        .unwrap_err();
        assert!(
            matches!(error, BlockValidationError::ExecutionDeferred(_)),
            "{error:?}"
        );
        assert!(map_block_err_to_reason(&error).is_none());
        assert_eq!(raw.hashes(), 0);
    }
    assert_eq!(proposal.encode_wire().unwrap(), original);
    let (refused, error) = fixture
        .validate(proposal)
        .unpack(|_| {})
        .err()
        .expect("rejected after retry");
    assert_eq!(refused.encode_wire().unwrap(), original);
    assert!(
        matches!(&*error, BlockValidationError::ExecutionContextInvalid(message)
        if message.contains("execution context entrypoint hash mismatch at index 0")),
        "{error:?}"
    );
    assert!(map_block_err_to_reason(&error).is_some());
    assert!(raw.hashes() > 0);
}

/// Keep the entire author-signed proposal, parent state and header fixed across retries.
/// Exhaust only the driver's length count. Carry its actual refusals through expansion and
/// full native validation, then let the same validator measure the original inputs again.
fn retry_after_length_deferral(
    fixture: &NativeValidationFixture,
    proposal: SignedBlock,
) -> BlockValidationError {
    let (header, original) = fixture.header(&proposal);
    let state = fixture.chain.state();
    let height = state.view().height();
    let held = {
        let view = state.view();
        let mut checked = None;
        let _ = norito::core::with_bounded_encode_work(
            norito::core::EncodeWorkLimits {
                max_frame_bytes: 1 << 20,
                max_byte_visits: 64,
                max_operations: 1 << 20,
                max_depth: 64,
            },
            || {
                checked = ValidBlock::gate_inputs_before_validation(&proposal, &view, None);
                Ok(())
            },
        );
        let checked = checked.expect("the parent has a policy");
        assert!(
            proposal
                .external_transactions()
                .all(|tx| !checked.covers(tx))
        );
        checked.into_refusals()
    };
    assert!(!held.is_empty());
    let expansion = crate::sumeragi::lanes::merge::expand_for_validation(
        state,
        &proposal,
        &NoLanes,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
        held,
    )
    .unwrap();
    let (deferred, error) = fixture
        .validate_expanded(proposal, &header, &original, expansion)
        .unpack(|_| {})
        .err()
        .expect("the original step L refusal must defer");
    assert!(
        matches!(*error, BlockValidationError::ExecutionDeferred(_)),
        "{error:?}"
    );
    assert!(map_block_err_to_reason(&error).is_none());
    assert_eq!(deferred.encode_wire().unwrap(), original);
    assert_eq!(state.view().height(), height);

    let (refused, error) = fixture
        .validate_bound(*deferred, &header, &original)
        .unpack(|_| {})
        .err()
        .expect("clearing the length budget must expose the original block fault");
    assert_eq!(refused.encode_wire().unwrap(), original);
    assert_eq!(state.view().height(), height);
    assert!(map_block_err_to_reason(&error).is_some(), "{error:?}");
    *error
}

/// Shape 1, history. The same signed transaction is already in certified history.
#[test]
fn retry_after_length_deferral_rejects_the_same_committed_input() {
    let mut fixture = NativeValidationFixture::new();
    let input = fixture.transaction(2_001, None);
    assert_eq!(fixture.chain.commit(vec![input.clone()]), vec![true]);
    let proposal = fixture.proposal(vec![input], fixture.cadence());
    let error = retry_after_length_deferral(&fixture, proposal);
    assert!(
        matches!(error, BlockValidationError::HasCommittedTransactions),
        "{error:?}"
    );
}

/// Shape 1, duplicate. Neither copy has ever appeared in history.
#[test]
fn retry_after_length_deferral_rejects_the_same_duplicate_input() {
    let fixture = NativeValidationFixture::new();
    let input = fixture.transaction(2_001, None);
    let proposal = fixture.proposal(vec![input.clone(), input], fixture.cadence());
    let error = retry_after_length_deferral(&fixture, proposal);
    assert!(
        matches!(error, BlockValidationError::DuplicateTransactions),
        "{error:?}"
    );
}

/// R1. The first input needs local work. A different input is both expired and already
/// committed. The latter refusal is deterministic even on the node that has to defer.
#[test]
fn retry_after_length_deferral_rejects_the_same_expired_committed_second_input() {
    let mut fixture = NativeValidationFixture::new();
    let replay = fixture.transaction(2_001, Some(10_000));
    assert_eq!(fixture.chain.commit(vec![replay.clone()]), vec![true]);
    let first = fixture.transaction(20_001, None);
    let proposal = fixture.proposal(vec![first, replay], fixture.cadence());
    proposal.validate_proposal_commitments().unwrap();
    {
        let view = fixture.chain.state().view();
        let mut checked =
            ValidBlock::gate_inputs_before_validation(&proposal, &view, None).unwrap();
        assert!(checked.is_covered(0));
        assert!(matches!(
            checked.take_refusal(1),
            Some(AcceptTransactionFail::TransactionExpired { .. })
        ));
        let second = proposal.external_transactions().nth(1).unwrap();
        assert!(
            crate::state::StateReadOnlyWithTransactions::transactions(&view)
                .get(&second.hash_as_entrypoint())
                .is_some()
        );
    }
    let error = retry_after_length_deferral(&fixture, proposal);
    assert!(
        matches!(
            error,
            BlockValidationError::TransactionAccept(
                AcceptTransactionFail::TransactionExpired { .. }
            )
        ),
        "{error:?}"
    );
}

/// A gate cannot issue a proof for a shortened prefix that lost a refused input. Exercise
/// the inner gate directly, independently of the driver's earlier prefix-length check.
#[test]
fn held_refusal_outside_the_original_prefix_rejects_the_block() {
    let fixture = NativeValidationFixture::new();
    let state = fixture.chain.state();
    let first = fixture.transaction(20_001, None);
    let expired = fixture.transaction(2_001, Some(1));
    let original = fixture.proposal(vec![first.clone(), expired], fixture.cadence());
    let shorter = fixture.proposal(vec![first], fixture.cadence());
    let view = state.view();
    let checked = ValidBlock::gate_inputs_before_validation(&original, &view, None).unwrap();
    assert!(checked.is_covered(0) && !checked.is_covered(1));
    let held = checked.into_refusals();
    assert!(!held.fits(1));
    let params = view.world().parameters();
    let error = ValidBlock::validate_execution_context_with_state(
        &shorter,
        &view,
        state.pipeline_parallelism(),
        || {
            crate::tx::BlockInputsChecked::gate_preserving(
                ValidBlock::collect_external_signed_transactions(&shorter),
                view.network_id(),
                params.sumeragi().max_clock_drift(),
                params.transaction(),
                params.require_crypto_policy().unwrap(),
                shorter.header().creation_time(),
                None,
                held,
            )
        },
    )
    .err()
    .expect("a held refusal cannot disappear with its input");
    assert!(
        matches!(&error, BlockValidationError::ExecutionContextInvalid(message)
        if message.contains("missing original signed input")),
        "{error:?}"
    );
    assert!(map_block_err_to_reason(&error).is_some());
}

/// R2. A refused input has the wrong entrypoint hash in its context entry. A later admitted
/// input's committed route lacks the allocation for reading its custom instruction, after
/// the committed routing snapshot finished. The refused input itself is never routed.
#[test]
fn retry_after_routing_deferral_rejects_the_same_misaligned_refused_input() {
    use crate::sumeragi::lanes::routing::RoutingSnapshot;
    use iroha_data_model::isi::CustomInstruction;
    use iroha_executor_data_model::isi::multisig::{
        MultisigInstructionBox, MultisigProposalNonce, MultisigPropose,
    };
    let fixture = NativeValidationFixture::new();
    let keys = KeyPair::random_with_algorithm(Algorithm::MlDsa);
    let authority = AccountId::new(keys.public_key().clone());
    let mut builder = TransactionBuilder::new(
        fixture.chain.network_id(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(2_005));
    let refused = builder
        .with_instructions([Log::new(Level::INFO, "refused and misaligned".into())])
        .sign(keys.private_key());
    let custom = CustomInstruction::new(iroha_primitives::json::Json::new(
        MultisigInstructionBox::Propose(MultisigPropose::new(
            AccountId::new(fixture.user.public_key().clone()),
            MultisigProposalNonce::new([0x71; 32]).unwrap(),
            vec![],
            None,
        )),
    ));
    let mut builder = TransactionBuilder::new(
        fixture.chain.network_id(),
        AccountId::new(fixture.user.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(2_005));
    let routed = builder
        .with_instructions([custom])
        .sign(fixture.user.private_key());
    let mut proposal = fixture.proposal(vec![refused, routed], fixture.cadence());
    let mut context = proposal.execution_context().unwrap().clone();
    context.external[0].entrypoint_hash =
        HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"wrong refused input alignment"));
    proposal.set_execution_context(Some(context));
    proposal.validate_proposal_commitments().unwrap();
    let original = proposal.encode_wire().unwrap();
    let raw = iroha_data_model::transaction::signed::identity_probe::Watch::new(&authority);
    {
        let state = fixture.chain.state();
        let view = state.view();
        let budget =
            |bytes| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, 64);
        let snapshot_bytes = norito::with_decode_limits_scope(budget(usize::MAX), || {
            RoutingSnapshot::of(&view).unwrap();
            usize::MAX
                - norito::core::active_decode_limits_remaining()
                    .unwrap()
                    .max_total_allocated_bytes()
        });
        // The gate runs outside the routing budget: only the route lacks its allocation.
        let gate = || {
            let checked =
                ValidBlock::gate_inputs_before_validation(&proposal, &view, None).unwrap();
            assert!(!checked.is_covered(0) && checked.is_covered(1));
            checked
        };
        let attempt = |checked| {
            ValidBlock::validate_execution_context_with_state(
                &proposal,
                &view,
                state.pipeline_parallelism(),
                || Some(checked),
            )
        };
        // Establish the precise boundary on this source. Reading the snapshot succeeds
        // under this same ceiling and the admitted input's execution route defers.
        norito::with_decode_limits_scope(budget(snapshot_bytes), || {
            let routing = RoutingSnapshot::of(&view).unwrap();
            let entry = AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(
                &proposal.external_entrypoints_slice()[1],
            ));
            let reason = routing
                .inputs(view.world())
                .execution_route(&entry, proposal.header().height().get())
                .unwrap_err();
            assert!(reason.decode_refusal().is_some());
        });
        let checked = gate();
        let error = norito::with_decode_limits_scope(budget(snapshot_bytes), || attempt(checked))
            .err()
            .expect("the admitted input's route must defer");
        assert!(
            matches!(&error, BlockValidationError::ExecutionDeferred(reason)
            if reason.decode_refusal().is_some()),
            "{error:?}"
        );
        assert!(map_block_err_to_reason(&error).is_none());
        assert!(attempt(gate()).is_ok(), "the same route now completes");
        assert_eq!(raw.hashes(), 0);
    }
    assert_eq!(proposal.encode_wire().unwrap(), original);
    let (refused, error) = fixture
        .validate(proposal)
        .unpack(|_| {})
        .err()
        .expect("the refused input still fails its own admission");
    assert_eq!(refused.encode_wire().unwrap(), original);
    assert!(
        matches!(&*error, BlockValidationError::TransactionAccept(
        AcceptTransactionFail::SignatureVerification(failure)
    ) if failure.code() == crate::tx::SignatureRejectionCode::AlgorithmNotPermitted),
        "{error:?}"
    );
    assert!(map_block_err_to_reason(&error).is_some());
    assert_eq!(raw.hashes(), 0);
    assert_eq!(fixture.chain.state().view().height(), 2);
}

/// The native AMX prohibition reads only a context entry, never its input. A refused input
/// whose entry carries a native AMX plan, with its recorded hash and coordinator, is refused
/// at that entry before a later admitted input's committed route defers locally (as in R2),
/// and full validation gives the same context refusal, not the held input refusal.
#[test]
fn native_amx_plan_beside_a_refused_input_rejects_before_a_routing_deferral() {
    use crate::queue::{RouteLeg, RouteLegRole, RoutingDecision, RoutingPlan};
    use crate::sumeragi::lanes::routing::RoutingSnapshot;
    use iroha_data_model::isi::CustomInstruction;
    use iroha_executor_data_model::isi::multisig::{
        MultisigInstructionBox, MultisigProposalNonce, MultisigPropose,
    };
    let fixture = NativeValidationFixture::new();
    let keys = KeyPair::random_with_algorithm(Algorithm::MlDsa);
    let authority = AccountId::new(keys.public_key().clone());
    let mut builder = TransactionBuilder::new(
        fixture.chain.network_id(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(2_005));
    let refused = builder
        .with_instructions([Log::new(
            Level::INFO,
            "refused beside a native AMX plan".into(),
        )])
        .sign(keys.private_key());
    let custom = CustomInstruction::new(iroha_primitives::json::Json::new(
        MultisigInstructionBox::Propose(MultisigPropose::new(
            AccountId::new(fixture.user.public_key().clone()),
            MultisigProposalNonce::new([0x72; 32]).unwrap(),
            vec![],
            None,
        )),
    ));
    let mut builder = TransactionBuilder::new(
        fixture.chain.network_id(),
        AccountId::new(fixture.user.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(2_005));
    let routed = builder
        .with_instructions([custom])
        .sign(fixture.user.private_key());
    let mut proposal = fixture.proposal(vec![refused, routed], fixture.cadence());
    let mut context = proposal.execution_context().unwrap().clone();
    let (recorded, coordinator) = {
        let entry = &context.external[0];
        (
            entry.entrypoint_hash,
            RoutingDecision::new(entry.lane_id, entry.dataspace_id),
        )
    };
    let plan = RoutingPlan::native_amx(
        coordinator,
        vec![
            RouteLeg::new(coordinator, RouteLegRole::Participant),
            RouteLeg::new(
                RoutingDecision::new(LaneId::new(8), DataSpaceId::new(9)),
                RouteLegRole::Participant,
            ),
        ],
    );
    context.external[0] = crate::queue::execution_context_for_routing_plan(recorded, &plan);
    proposal.set_execution_context(Some(context));
    proposal.validate_proposal_commitments().unwrap();
    let original = proposal.encode_wire().unwrap();
    let is_amx = |error: &BlockValidationError| {
        matches!(error, BlockValidationError::ExecutionContextInvalid(message)
            if message.contains("input 0 differs from its native committed execution route"))
    };
    let raw = iroha_data_model::transaction::signed::identity_probe::Watch::new(&authority);
    {
        let state = fixture.chain.state();
        let view = state.view();
        let budget =
            |bytes| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, 64);
        let snapshot_bytes = norito::with_decode_limits_scope(budget(usize::MAX), || {
            RoutingSnapshot::of(&view).unwrap();
            usize::MAX
                - norito::core::active_decode_limits_remaining()
                    .unwrap()
                    .max_total_allocated_bytes()
        });
        // Under this ceiling the snapshot is read and the admitted input's route defers.
        norito::with_decode_limits_scope(budget(snapshot_bytes), || {
            let routing = RoutingSnapshot::of(&view).unwrap();
            let entry = AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(
                &proposal.external_entrypoints_slice()[1],
            ));
            let reason = routing
                .inputs(view.world())
                .execution_route(&entry, proposal.header().height().get())
                .unwrap_err();
            assert!(reason.decode_refusal().is_some());
        });
        let checked = ValidBlock::gate_inputs_before_validation(&proposal, &view, None).unwrap();
        assert!(!checked.is_covered(0) && checked.is_covered(1));
        let error = norito::with_decode_limits_scope(budget(snapshot_bytes), || {
            ValidBlock::validate_execution_context_with_state(
                &proposal,
                &view,
                state.pipeline_parallelism(),
                || Some(checked),
            )
        })
        .err()
        .expect("the native AMX plan is refused");
        assert!(is_amx(&error), "{error:?}");
        assert!(map_block_err_to_reason(&error).is_some());
        assert_eq!(raw.hashes(), 0);
    }
    assert_eq!(proposal.encode_wire().unwrap(), original);
    let (refused, error) = fixture
        .validate(proposal)
        .unpack(|_| {})
        .err()
        .expect("the native AMX plan rejects the block");
    assert_eq!(refused.encode_wire().unwrap(), original);
    assert!(is_amx(&error), "{error:?}");
    assert_eq!(raw.hashes(), 0);
    assert_eq!(fixture.chain.state().view().height(), 2);
}

/// The committed routing metadata is read after alignment and before the held refusal.
/// Exhaust only its decode allowance, leaving signer policy, the payload and State untouched.
fn retry_after_routing_deferral(wrong_root: bool) {
    let fixture = NativeValidationFixture::new();
    let proposal = retry_proposal(&fixture, Algorithm::MlDsa, wrong_root);
    let original = proposal.encode_wire().unwrap();
    let input = proposal.external_transactions().next().unwrap();
    if wrong_root {
        assert!(proposal.validate_proposal_commitments().is_err());
    } else {
        assert_ne!(
            proposal.execution_context().unwrap().external[0].entrypoint_hash,
            input.hash_as_entrypoint()
        );
        proposal.validate_proposal_commitments().unwrap();
    }
    let raw = iroha_data_model::transaction::signed::identity_probe::Watch::new(input.authority());
    {
        let state = fixture.chain.state();
        let view = state.view();
        let gate = || ValidBlock::gate_inputs_before_validation(&proposal, &view, None).unwrap();
        let checked = gate();
        assert!(!checked.covers(input));
        ValidBlock::validate_proposal_commitments_after_gate(&proposal, Some(&checked))
            .expect("the driver cannot hash a refused input");
        let refusing = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
        let attempt = || {
            ValidBlock::validate_execution_context_with_state(
                &proposal,
                &view,
                state.pipeline_parallelism(),
                || Some(gate()),
            )
        };
        let error = norito::with_decode_limits_scope(refusing, attempt)
            .err()
            .expect("the committed routing read must defer");
        assert!(
            matches!(error, BlockValidationError::ExecutionDeferred(_)),
            "{error:?}"
        );
        assert!(map_block_err_to_reason(&error).is_none());
        assert!(attempt().is_ok(), "the same committed read now succeeds");
        assert_eq!(raw.hashes(), 0);
    }
    assert_eq!(proposal.encode_wire().unwrap(), original);
    let (refused, error) = fixture
        .validate(proposal)
        .unpack(|_| {})
        .err()
        .expect("rejected after retry");
    assert_eq!(refused.encode_wire().unwrap(), original);
    assert!(
        matches!(&*error, BlockValidationError::TransactionAccept(
        AcceptTransactionFail::SignatureVerification(failure)
    ) if failure.code() == crate::tx::SignatureRejectionCode::AlgorithmNotPermitted),
        "{error:?}"
    );
    assert!(map_block_err_to_reason(&error).is_some());
    assert_eq!(raw.hashes(), 0);
    assert_eq!(fixture.chain.state().view().height(), 2);
}

/// Shape 2. A refused input has its own alignment fault before a local routing deferral.
#[test]
fn retry_after_routing_deferral_rejects_the_same_misaligned_block() {
    retry_after_routing_deferral(false);
}

/// Shape 3. Above height two an input refusal hides a bad root until a local read defers.
#[test]
fn retry_after_routing_deferral_rejects_the_same_foreign_root_block() {
    retry_after_routing_deferral(true);
}
