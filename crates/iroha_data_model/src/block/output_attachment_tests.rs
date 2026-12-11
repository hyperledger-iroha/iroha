//! Atomic sole-output attachment and exact canonical wire budget controls.
use super::output_test_support as fixture;
use super::*;
use execution_output::ExecutionOutputV1;
use norito::codec::Encode;
fn rows(block: &SignedBlock) -> Vec<ExecutionOutputV1> {
    vec![
        fixture::network(0, Ok(Vec::default())),
        fixture::simple_time(block, 0),
    ]
}
#[test]
fn finality_merkle_commitments_match_rebuilt_trees_and_original_errors() {
    fn original(
        block: &SignedBlock,
    ) -> Result<Option<iroha_crypto::MerkleTreeCommitment<TransactionEntrypoint>>, String> {
        block.validate_proposal_commitments()?;
        block
            .validate_output_merkle_cache()
            .map_err(|error| error.to_string())?;
        Ok(block.network_input_merkle_commitment())
    }
    for count in [0, 1, 2, 3, 8, 9] {
        let mut block = fixture::proposal(count);
        let check = |block: &SignedBlock| {
            assert_eq!(
                block
                    .validate_finality_merkle_commitments()
                    .map(|read| read())
                    .map_err(|error| error.to_string()),
                original(block)
            );
        };
        check(&block);
        fixture::install_network(&mut block, vec![Ok(Vec::new()); count]).unwrap();
        let commitment = block.validate_finality_merkle_commitments().unwrap()();
        assert_eq!(commitment.map_or(0, |c| c.leaf_count().get()), count as u64);
        check(&block);
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            check(&block);
        });
        if count > 0 {
            block.result.as_mut().unwrap().output_merkle = MerkleTree::default();
            assert!(original(&block).is_err());
            check(&block);
            block.payload.external_entrypoints.pop();
            assert_eq!(
                original(&block).unwrap_err(),
                block.validate_proposal_commitments().unwrap_err()
            );
            check(&block);
        }
    }
}
#[test]
fn borrowed_output_candidate_has_exact_canonical_signed_wire_layout() {
    let mut block = fixture::proposal(1);
    let outputs = rows(&block);
    fixture::install(&mut block, outputs, 3).unwrap();
    let candidate = SignedBlockOutputCandidate {
        signatures: OutputFieldRef(&block.signatures),
        payload: OutputFieldRef(&block.payload),
        result: block.result.as_ref().map(OutputFieldRef),
        commit_certificate: block.commit_certificate.as_ref().map(OutputFieldRef),
    };
    assert_eq!(
        norito::encode_canonical(&candidate).unwrap(),
        norito::encode_canonical(&block).unwrap()
    );
    assert_eq!(candidate.encode(), block.encode());
    assert_eq!(
        norito::canonical_frame_len(&candidate).unwrap() + 1,
        block.encode_wire().unwrap().len()
    );
    assert_eq!(
        <SignedBlockOutputCandidate<'_> as norito::NoritoSchema>::frame_name(),
        <SignedBlock as norito::NoritoSchema>::frame_name()
    );
}
#[test]
fn executed_wire_budget_ignores_an_attached_commit_certificate() {
    let mut block = fixture::proposal(1);
    let outputs = rows(&block);
    fixture::install(&mut block, outputs, 3).unwrap();
    let executed_hash = block.executed_block_wire_hash().unwrap();
    let executed_len = block.encode_wire().unwrap().len() as u64;
    block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
        vec![1; 64],
        vec![2; 256],
        vec![3; 512],
        vec![4; 324],
    )));
    assert!(block.encode_wire().unwrap().len() as u64 > executed_len);
    assert_eq!(block.executed_block_wire_hash().unwrap(), executed_hash);
    // The applying-policy wire ceiling is checked against the certificate-free executed wire.
    let mut limits = fixture::limits();
    for ceiling in [executed_len, executed_len - 1] {
        limits.max_executed_wire_bytes = ceiling;
        limits.max_total_output_bytes = ceiling;
        limits.max_output_bytes = ceiling;
        let checked = block.validate_execution_outputs(&limits);
        assert_eq!(checked.is_ok(), ceiling == executed_len, "{checked:?}");
    }
}
#[test]
fn full_output_setter_rejects_size_shape_and_policy_without_mutation() {
    let mut block = fixture::proposal(1);
    let outputs = rows(&block);
    fixture::install(&mut block, outputs.clone(), 3).unwrap();
    let before = block.encode_wire().unwrap();
    let actual = before.len() as u64;
    for mutation in 0..4 {
        let mut limits = fixture::limits();
        let mut bad = outputs.clone();
        match mutation {
            0 => {
                limits.max_executed_wire_bytes = actual - 1;
                limits.max_total_output_bytes = actual - 1;
                limits.max_output_bytes = actual - 1;
            }
            1 => limits.max_output_bytes = 1,
            2 => {
                bad.remove(0);
            }
            _ => limits.max_outputs = 0,
        }
        let error = block
            .set_execution_outputs(
                bad,
                3,
                std::collections::BTreeMap::default(),
                vec![],
                crate::nexus::AxtPolicySnapshot::default(),
                std::collections::BTreeSet::default(),
                &limits,
            )
            .unwrap_err();
        if mutation == 0 {
            assert!(
                matches!(error,SetExecutionOutputsError::ExecutedWireTooLarge {actual: measured,limit} if measured == actual && limit == actual - 1)
            );
        }
        assert_eq!(block.encode_wire().unwrap(), before);
    }
    let mut exact = fixture::limits();
    exact.max_executed_wire_bytes = actual;
    exact.max_total_output_bytes = actual;
    exact.max_output_bytes = actual;
    block
        .set_execution_outputs(
            outputs,
            3,
            std::collections::BTreeMap::default(),
            vec![],
            crate::nexus::AxtPolicySnapshot::default(),
            std::collections::BTreeSet::default(),
            &exact,
        )
        .unwrap();
    assert_eq!(block.encode_wire().unwrap(), before);
    block.validate_execution_outputs(&exact).unwrap();
}
#[test]
fn cached_output_substitution_is_refused_without_repair_or_mutation() {
    let mut block = fixture::proposal(1);
    let outputs = rows(&block);
    fixture::install(&mut block, outputs, 3).unwrap();
    block.result.as_mut().unwrap().output_merkle = MerkleTree::default();
    let before = block.encode_wire().unwrap();
    assert!(
        block
            .validate_execution_outputs(&fixture::limits())
            .is_err()
    );
    assert!(
        block
            .network_execution_proof(&block.network_input_hashes().next().unwrap())
            .is_none()
    );
    assert_eq!(block.encode_wire().unwrap(), before);
}
#[test]
fn full_output_attachment_preserves_header_and_exact_proposal() {
    let mut block = fixture::proposal(1);
    let proposal = block.clone();
    let outputs = rows(&block);
    fixture::install(&mut block, outputs, 9).unwrap();
    assert_eq!(block.header(), proposal.header());
    assert_eq!(block.hash(), proposal.hash());
    assert_eq!(
        block
            .canonical_resultless_proposal()
            .expect("valid original proposal"),
        proposal
    );
    assert_eq!(
        block.canonical_proposal_wire_hash().unwrap(),
        proposal.canonical_proposal_wire_hash().unwrap()
    );
    assert_eq!(block.committed_fragment_count(), Some(9));
}
#[test]
fn final_wire_validation_accounts_for_post_attachment_signature_growth() {
    let mut block = fixture::proposal(1);
    let outputs = rows(&block);
    fixture::install(&mut block, outputs, 3).unwrap();
    let mut exact = fixture::limits();
    exact.max_executed_wire_bytes = block.encode_wire().unwrap().len() as u64;
    exact.max_total_output_bytes = exact.max_executed_wire_bytes;
    exact.max_output_bytes = exact.max_executed_wire_bytes;
    block.validate_execution_outputs(&exact).unwrap();
    let key =
        iroha_crypto::KeyPair::try_from_seed(vec![0x59; 32], iroha_crypto::Algorithm::Ed25519)
            .unwrap();
    block
        .add_signature(BlockSignature::new(
            1,
            SignatureOf::try_from_hash(key.private_key(), block.hash()).unwrap(),
        ))
        .unwrap();
    assert!(matches!(
        block.validate_execution_outputs(&exact),
        Err(SetExecutionOutputsError::ExecutedWireTooLarge { .. })
    ));
    block
        .validate_execution_outputs(&fixture::limits())
        .unwrap();
}

#[test]
fn lifecycle_wire_limit_counts_complete_trace_and_refuses_before_attachment() {
    use crate::{
        account::AccountId,
        events::data::DataEventFilter,
        trigger::action::{Action, Repeats},
    };
    use execution_output::*;
    let key = iroha_crypto::KeyPair::from_seed(vec![0x77; 32], iroha_crypto::Algorithm::Ed25519);
    let action = Action::new(
        Vec::<crate::isi::InstructionBox>::new(),
        Repeats::Exactly(1),
        AccountId::new(key.public_key().clone()),
        DataEventFilter::Any,
    )
    .unwrap();
    let ExecutionOutputV1::Network(execution) = fixture::network(0, Ok(Vec::new())) else {
        unreachable!()
    };
    let outputs = vec![ExecutionOutputV1::NetworkWithLifecycle(
        NetworkExecutionOutputV2 {
            execution,
            trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                effects: vec![TriggerLifecycleEffectV1 {
                    ordinal: 0,
                    trigger_id: "wire_trace".parse().unwrap(),
                    origin: TriggerLifecycleOriginV1::Derived {
                        callback_index: None,
                    },
                    change: TriggerLifecycleChangeV1::Insert {
                        after: TriggerLifecycleStateV1 {
                            kind: TriggerLifecycleStateKindV1::Data,
                            registered_at_height: None,
                            action_hash: None,
                            retry_state: None,
                            action: TriggerLifecycleActionFrameV1 {
                                codec: TriggerLifecycleActionCodecV1::NoritoCanonicalV1,
                                bytes: norito::encode_canonical(&action).unwrap(),
                            },
                        },
                    },
                }],
            },
        },
    )];
    let mut measured = fixture::proposal(1);
    fixture::install(&mut measured, outputs.clone(), 1).unwrap();
    let bytes = measured.encode_wire().unwrap().len() as u64;
    for cap in [bytes - 1, bytes] {
        let mut candidate = fixture::proposal(1);
        let mut limits = fixture::limits();
        limits.max_executed_wire_bytes = cap;
        limits.max_total_output_bytes = cap;
        limits.max_output_bytes = cap;
        let result = candidate.set_execution_outputs(
            outputs.clone(),
            1,
            Default::default(),
            Vec::new(),
            Default::default(),
            Default::default(),
            &limits,
        );
        assert_eq!(result.is_ok(), cap == bytes);
        assert_eq!(candidate.has_results(), cap == bytes);
        if cap < bytes {
            assert!(
                matches!(result, Err(SetExecutionOutputsError::ExecutedWireTooLarge { actual, limit }) if actual == bytes && limit == cap)
            );
        }
    }
}
