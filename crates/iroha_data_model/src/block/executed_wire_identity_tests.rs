//! Streaming execution identity must equal the sole materialized certificate-free block wire.

use super::*;

/// Construct real nonempty network and time outputs over two originally signed transactions.
fn executed_fixture() -> SignedBlock {
    let mut block = output_test_support::proposal(2);
    let rows = vec![
        output_test_support::network(0, Ok(Vec::new())),
        output_test_support::network(1, Ok(Vec::new())),
        output_test_support::simple_time(&block, 0),
    ];
    output_test_support::install(&mut block, rows, 3).unwrap();
    block
        .validate_execution_outputs(&output_test_support::limits())
        .unwrap();
    assert_eq!(block.network_entrypoint_count(), 2);
    assert_eq!(block.execution_outputs().len(), 3);
    block
}

/// Materialize the independent existing encoder's bytes with exactly the certificate removed.
fn reference_wire(block: &SignedBlock) -> Vec<u8> {
    let mut reference = block.clone();
    reference.set_commit_certificate(None);
    reference.encode_wire().unwrap()
}

/// Compare both streaming APIs with the same complete versioned, framed reference wire.
fn assert_exact_identity(block: &SignedBlock) -> (u64, Hash) {
    let original = block.encode_wire().unwrap();
    let wire = reference_wire(block);
    assert_eq!(wire[0], SignedBlock::WIRE_VERSION);
    let frame = norito::core::from_bytes_view(&wire[1..]).unwrap();
    assert_eq!(
        frame.schema(),
        norito::schema::identity::frame_hash::<SignedBlock>()
    );
    assert_eq!(frame.flags(), norito::core::default_encode_flags());
    assert_eq!(
        wire.len(),
        1 + norito::core::Header::SIZE + frame.as_bytes().len()
    );
    let expected = (u64::try_from(wire.len()).unwrap(), Hash::new(&wire));
    assert_eq!(block.executed_block_wire_identity().unwrap(), expected);
    assert_eq!(block.executed_block_wire_hash().unwrap(), expected.1);
    assert_eq!(
        block.encode_wire().unwrap(),
        original,
        "hashing must not mutate its source"
    );
    expected
}

/// Both optional-result layouts preserve the existing exact wire framing and full payload.
#[test]
fn executed_identity_matches_resultless_and_nonempty_executed_wire() {
    let executed = executed_fixture();
    let proposal = executed
        .canonical_resultless_proposal()
        .expect("valid original proposal");
    assert!(!proposal.has_results());
    assert_eq!(proposal.network_entrypoint_count(), 2);
    let proposal_identity = assert_exact_identity(&proposal);
    let executed_identity = assert_exact_identity(&executed);
    assert_eq!(
        proposal_identity.1,
        proposal.canonical_proposal_wire_hash().unwrap()
    );
    assert_ne!(executed_identity.1, proposal_identity.1);
    assert!(executed_identity.0 > proposal_identity.0);
}

/// A genuine complete native certificate is excluded while all executed bytes remain bound.
#[test]
fn executed_identity_excludes_original_complete_certificate_only() {
    let fixture = crate::sumeragi_finality::test_fixtures::NativeFinalityFixture::new();
    let certified = decode_framed_signed_block(&fixture.latest().block_wire).unwrap();
    assert!(certified.has_results());
    assert!(certified.network_entrypoint_count() > 0);
    assert!(!certified.execution_outputs().is_empty());
    let certificate = certified.commit_certificate().unwrap();
    assert!(!certificate.consensus_header().is_empty());
    assert!(!certificate.commit_qc().is_empty());
    assert!(!certificate.result_preimage().is_empty());
    assert!(!certificate.availability().is_empty());
    let identity = assert_exact_identity(&certified);
    let uncertified = certified.clone().with_commit_certificate(None);
    assert_eq!(assert_exact_identity(&uncertified), identity);
    assert!(certified.encode_wire().unwrap().len() > usize::try_from(identity.0).unwrap());
    let commitment = crate::sumeragi_finality::CertifiedResultV1::decode(
        certificate.result_preimage(),
        crate::sumeragi_finality::CertifiedResultScope::TairaGlobal,
    )
    .unwrap();
    let commitment = commitment.commitment();
    assert_eq!(commitment.execution.executed_block_wire_len, identity.0);
    assert_eq!(commitment.execution.executed_block_wire_hash, identity.1);
}

/// A changed result changes executed identity without changing the originally signed proposal.
#[test]
fn executed_identity_binds_post_result_mutations() {
    let original = executed_fixture();
    let before = assert_exact_identity(&original);
    let proposal = original.canonical_proposal_wire_hash().unwrap();
    let mut changed = original.clone();
    changed.result.as_mut().unwrap().committed_fragment_count += 1;
    changed.validate_output_merkle_cache().unwrap();
    assert_eq!(changed.canonical_proposal_wire_hash().unwrap(), proposal);
    let after = assert_exact_identity(&changed);
    assert_ne!(
        after.1, before.1,
        "the fragment count is part of the executed result"
    );
    assert_eq!(assert_exact_identity(&original), before);

    let mut changed = original.clone();
    let rows = vec![
        output_test_support::network(0, Ok(Vec::new())),
        output_test_support::network(1, Ok(Vec::new())),
        output_test_support::simple_time(&changed, 0),
        output_test_support::simple_time(&changed, 1),
    ];
    output_test_support::install(&mut changed, rows, 4).unwrap();
    changed.validate_output_merkle_cache().unwrap();
    assert_eq!(changed.canonical_proposal_wire_hash().unwrap(), proposal);
    let after = assert_exact_identity(&changed);
    assert_ne!(
        after.1, before.1,
        "every typed output is part of the executed result"
    );
    assert!(after.0 > before.0);
}

/// Ambient decode selection cannot change canonical wire identity or leak from either API.
#[test]
fn executed_identity_preserves_ambient_flags() {
    let block = executed_fixture();
    let expected = assert_exact_identity(&block);
    for flags in [0, norito::core::header_flags::COMPACT_LEN] {
        let _ambient = norito::core::DecodeFlagsGuard::enter(flags);
        assert_eq!(block.executed_block_wire_identity().unwrap(), expected);
        assert_eq!(norito::core::get_decode_flags(), flags);
        assert_eq!(block.executed_block_wire_hash().unwrap(), expected.1);
        assert_eq!(norito::core::get_decode_flags(), flags);
    }
}

/// The original archive cap still applies to payload bytes and error exits restore flags.
#[test]
fn executed_identity_rejects_archive_cap_in_isolated_process() {
    /// Restore the process ceiling even when an assertion fails in this isolated child.
    struct RestoreCap(u64);
    impl Drop for RestoreCap {
        fn drop(&mut self) {
            norito::core::set_max_archive_len(self.0);
        }
    }
    const CHILD: &str = "IROHA_DATA_MODEL_EXECUTED_IDENTITY_CAP_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("executed_identity_rejects_archive_cap_in_isolated_process")
            .arg("--test-threads=1")
            .arg("--nocapture")
            .env(CHILD, "1")
            .output()
            .expect("run archive-cap mutation without sharing another test's process");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let _restore = RestoreCap(norito::core::max_archive_len());
    let block = executed_fixture();
    let expected = assert_exact_identity(&block);
    let payload_len = expected.0 - 1 - norito::core::Header::SIZE as u64;
    assert!(payload_len > 1);
    let _ambient = norito::core::DecodeFlagsGuard::enter(0);
    norito::core::set_max_archive_len(payload_len);
    assert_eq!(block.executed_block_wire_identity().unwrap(), expected);
    assert_eq!(block.executed_block_wire_hash().unwrap(), expected.1);
    assert_eq!(norito::core::get_decode_flags(), 0);
    norito::core::set_max_archive_len(payload_len - 1);
    assert!(matches!(block.executed_block_wire_identity(),
        Err(NoritoFrameError::ArchiveLengthExceeded { length, limit })
            if length == payload_len && limit == payload_len - 1));
    assert_eq!(norito::core::get_decode_flags(), 0);
    assert!(matches!(block.executed_block_wire_hash(),
        Err(NoritoFrameError::ArchiveLengthExceeded { length, limit })
            if length == payload_len && limit == payload_len - 1));
    assert_eq!(norito::core::get_decode_flags(), 0);
}

/// Both identities stream the immutable frame: they equal the ordinary streaming owner and
/// the materialized wire, without a complete encoded buffer of their own.
#[test]
fn immutable_identities_match_streaming_owners_and_materialized_wire() {
    let fixture = crate::sumeragi_finality::test_fixtures::NativeFinalityFixture::new();
    let certified = decode_framed_signed_block(&fixture.latest().block_wire).unwrap();
    for block in [executed_fixture(), certified] {
        let candidate = SignedBlockOutputCandidate {
            signatures: OutputFieldRef(&block.signatures),
            payload: OutputFieldRef(&block.payload),
            result: block.result.as_ref().map(OutputFieldRef),
            commit_certificate: None,
        };
        let streamed = SignedBlock::hash_executed_projection(&candidate).unwrap();
        assert_eq!(
            SignedBlock::hash_immutable_block(&candidate, u64::MAX).unwrap(),
            streamed
        );
        assert_eq!(block.executed_block_wire_identity().unwrap(), streamed);
        let stored = SignedBlock::hash_immutable_block(&block, u64::MAX).unwrap();
        assert_eq!(block.canonical_wire_identity().unwrap(), stored);
        let wire = block.encode_wire().unwrap();
        assert_eq!(
            stored,
            (u64::try_from(wire.len()).unwrap(), Hash::new(&wire))
        );
    }
}

#[test]
fn output_leaf_hash_equals_the_streaming_typed_hash_and_keeps_metered_charges() {
    use norito::core::{
        EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work, with_cumulative_encode_work,
    };
    let fixture = crate::sumeragi_finality::test_fixtures::NativeFinalityFixture::new();
    let certified = decode_framed_signed_block(&fixture.latest().block_wire).unwrap();
    let executed = executed_fixture();
    let rows: Vec<&ExecutionOutputV1> = executed
        .execution_outputs()
        .iter()
        .chain(certified.execution_outputs())
        .collect();
    assert!(rows.len() >= 3);
    for flags in [0, norito::core::header_flags::COMPACT_LEN] {
        let _ambient = norito::core::DecodeFlagsGuard::enter(flags);
        for row in &rows {
            assert_eq!(payload::output_leaf_hash(row), HashOf::new(*row));
        }
    }
    // Bounded encode work keeps the streaming owner: equal leaf and equal charges.
    let charged = |buffered: bool, row: &ExecutionOutputV1| {
        let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
        let leaf = with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(
                EncodeWorkLimits {
                    max_frame_bytes: 1 << 20,
                    max_byte_visits: usize::MAX,
                    max_operations: usize::MAX,
                    max_depth: 256,
                },
                || {
                    Ok::<_, norito::Error>(if buffered {
                        payload::output_leaf_hash(row)
                    } else {
                        HashOf::new(row)
                    })
                },
            )
        })
        .unwrap()
        .unwrap();
        (
            leaf,
            budget.remaining_byte_visits(),
            budget.remaining_operations(),
        )
    };
    for row in &rows {
        assert_eq!(charged(true, row), charged(false, row));
    }
    norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
        || {
            for row in &rows {
                assert_eq!(payload::output_leaf_hash(row), HashOf::new(*row));
            }
        },
    );
    // Trees built by the setter from these leaves pass the complete cache validation.
    executed.validate_output_merkle_cache().unwrap();
    if certified.result.is_some() {
        certified.validate_output_merkle_cache().unwrap();
    }
}

#[test]
fn staged_result_preserves_wire_identity_limits_and_metering() {
    let proposal = output_test_support::proposal(32);
    let wire = proposal.encode_wire().unwrap();
    let payload_len = proposal.compared_proposal_payload(&wire).unwrap().0.len();
    let mut limits = output_test_support::limits();
    let install = |block: &mut SignedBlock, limits: &output_budget::ExecutionOutputLimits| {
        block.set_execution_outputs_measured(
            (0..32)
                .map(|index| output_test_support::network(index, Ok(Vec::new())))
                .collect(),
            32,
            BTreeMap::default(),
            vec![],
            crate::nexus::AxtPolicySnapshot::default(),
            BTreeSet::default(),
            limits,
            Some(&wire),
        )
    };
    let mut block = proposal.clone();
    let measured = install(&mut block, &limits).unwrap().unwrap();
    assert_eq!(measured, assert_exact_identity(&block));
    let budget = AllocationBudget::new(32 * RESULT_CHUNK_BYTES);
    let prepare = |block: &SignedBlock, limit| {
        StagedBlockResult::prepare(block.result.as_ref().unwrap(), payload_len, limit, &budget)
    };
    assert!(prepare(&block, limits.max_executed_wire_bytes).is_some());
    assert!(prepare(&block, payload_len as u64).is_none());
    assert!(prepare(&executed_fixture(), u64::MAX).is_none());
    norito::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 0), || {
        assert!(prepare(&block, u64::MAX).is_none());
    });
    assert_eq!(budget.reserved_bytes(), 0);

    let mut limited = proposal;
    limits.max_executed_wire_bytes = measured.0 - 1;
    limits.max_total_output_bytes = limits.max_executed_wire_bytes;
    limits.max_output_bytes = limits.max_executed_wire_bytes;
    assert_eq!(
        install(&mut limited, &limits),
        Err(SetExecutionOutputsError::ExecutedWireTooLarge {
            actual: measured.0,
            limit: measured.0 - 1,
        })
    );
    assert_eq!(limited.encode_wire().unwrap(), wire);
}

#[test]
fn measured_output_installation_returns_the_installed_identity_and_original_refusals() {
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};
    let rows = |block: &SignedBlock| {
        vec![
            output_test_support::network(0, Ok(Vec::new())),
            output_test_support::network(1, Ok(Vec::new())),
            output_test_support::simple_time(block, 0),
        ]
    };
    let proposal_wire = output_test_support::proposal(2).encode_wire().unwrap();
    let install = |block: &mut SignedBlock, limits: &output_budget::ExecutionOutputLimits| {
        let outputs = rows(block);
        block.set_execution_outputs_measured(
            outputs,
            3,
            BTreeMap::default(),
            vec![],
            crate::nexus::AxtPolicySnapshot::default(),
            BTreeSet::default(),
            limits,
            Some(&proposal_wire),
        )
    };
    let reference = executed_fixture();
    let identity = reference.executed_block_wire_identity().unwrap();
    // Unmetered: the installed block equals the ordinary setter's and its identity is returned.
    let mut block = output_test_support::proposal(2);
    assert_eq!(
        install(&mut block, &output_test_support::limits()),
        Ok(Some(identity))
    );
    assert_eq!(
        block.encode_wire().unwrap(),
        reference.encode_wire().unwrap()
    );
    assert_eq!(block.executed_block_wire_identity().unwrap(), identity);
    // The complete-wire limit refuses with the original values and leaves the block unchanged.
    for cap in [identity.0 - 1, identity.0] {
        let mut limits = output_test_support::limits();
        limits.max_executed_wire_bytes = cap;
        limits.max_total_output_bytes = limits.max_total_output_bytes.min(cap);
        limits.max_output_bytes = limits.max_output_bytes.min(cap);
        let mut measured = output_test_support::proposal(2);
        let mut ordinary = output_test_support::proposal(2);
        let before = measured.encode_wire().unwrap();
        let outputs = rows(&ordinary);
        let expected = ordinary.set_execution_outputs(
            outputs,
            3,
            BTreeMap::default(),
            vec![],
            crate::nexus::AxtPolicySnapshot::default(),
            BTreeSet::default(),
            &limits,
        );
        let result = install(&mut measured, &limits);
        assert_eq!(result.clone().map(drop), expected);
        if cap < identity.0 {
            assert_eq!(
                result,
                Err(SetExecutionOutputsError::ExecutedWireTooLarge {
                    actual: identity.0,
                    limit: cap
                })
            );
            assert_eq!(measured.encode_wire().unwrap(), before);
        } else {
            assert_eq!(result, Ok(Some(identity)));
        }
    }
    // Metered callers keep the counting pass and measure the identity themselves.
    let mut metered = output_test_support::proposal(2);
    let result = with_bounded_encode_work(
        EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: usize::MAX,
            max_depth: 256,
        },
        || Ok::<_, norito::Error>(install(&mut metered, &output_test_support::limits())),
    )
    .unwrap();
    assert_eq!(result, Ok(None));
    assert_eq!(metered.executed_block_wire_identity().unwrap(), identity);
}

#[test]
fn repeated_stream_binds_large_external_and_result_fields_before_and_after_mutation() {
    let mut block = output_test_support::proposal(100);
    let rows = (0..100)
        .map(|i| output_test_support::network(i, Ok(Vec::new())))
        .collect();
    output_test_support::install(&mut block, rows, 100).unwrap();
    let first = assert_exact_identity(&block);
    block.result.as_mut().unwrap().committed_fragment_count += 1;
    let second = assert_exact_identity(&block);
    assert_eq!(first.0, second.0);
    assert_ne!(first.1, second.1);
}

#[test]
fn proposal_hint_is_borrowed_only_after_a_complete_unmetered_match() {
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};
    let proposal = output_test_support::proposal(2);
    let wire = proposal.encode_wire().unwrap();
    let verified = proposal.compared_proposal_payload(&wire).unwrap();
    let expected = proposal.payload.encode();
    assert_eq!(verified.0, expected.as_slice());
    assert!(wire.as_ptr_range().contains(&verified.0.as_ptr()));

    let mut changed = proposal.clone();
    changed.signatures = BlockSignatures::default();
    assert_eq!(changed.hash(), proposal.hash());
    assert!(changed.compared_proposal_payload(&wire).is_none());
    let mut changed = proposal.clone();
    changed.payload.external_entrypoints.swap(0, 1);
    assert_eq!(changed.hash(), proposal.hash());
    assert!(changed.compared_proposal_payload(&wire).is_none());
    let mut lanes = proposal.clone();
    let mut context = BlockExecutionContextBundle::new(Vec::new());
    context.lane_merge = Some(crate::sumeragi_lanes::SumeragiLaneMergeSection {
        merges: Vec::new(),
        time_floor_ms: 0,
        merged_count: 0,
    });
    lanes.payload.execution_context = Some(context);
    assert!(
        lanes
            .compared_proposal_payload(&lanes.encode_wire().unwrap())
            .is_none()
    );
    let mut corrupt = wire.clone();
    corrupt[0] ^= 1;
    assert!(proposal.compared_proposal_payload(&corrupt).is_none());
    let mut trailing = wire.clone();
    trailing.push(0);
    assert!(proposal.compared_proposal_payload(&trailing).is_none());
    assert!(
        proposal
            .compared_proposal_payload(&wire[..wire.len() - 1])
            .is_none()
    );
    with_bounded_encode_work(
        EncodeWorkLimits {
            max_frame_bytes: 1 << 20,
            max_byte_visits: usize::MAX,
            max_operations: usize::MAX,
            max_depth: 256,
        },
        || {
            assert!(proposal.compared_proposal_payload(&wire).is_none());
            Ok::<(), norito::Error>(())
        },
    )
    .unwrap();
    norito::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 0), || {
        assert!(proposal.compared_proposal_payload(&wire).is_none());
    });

    // A miss is never a proposal rejection or an alternative source of bytes.
    let mut unsigned = proposal.clone();
    unsigned.signatures = BlockSignatures::default();
    let stale = unsigned.encode_wire().unwrap();
    let mut live = proposal;
    let installed = live
        .set_execution_outputs_measured(
            vec![
                output_test_support::network(0, Ok(Vec::new())),
                output_test_support::network(1, Ok(Vec::new())),
            ],
            2,
            BTreeMap::default(),
            vec![],
            crate::nexus::AxtPolicySnapshot::default(),
            BTreeSet::default(),
            &output_test_support::limits(),
            Some(&stale),
        )
        .unwrap();
    assert_eq!(installed, Some(assert_exact_identity(&live)));
    assert!(live.compared_proposal_payload(&wire).is_none());
}
