fn signed_lane_payload_context_block(
    state: &State,
    topology: &Topology,
    leader: &KeyPair,
    time_source: &TimeSource,
    label: &str,
    lane_block_height: u64,
    predecessor_descriptor_hash: Option<Hash>,
) -> SignedBlock {
    let (authority, signer) = gen_account_in(label);
    let tx = timed_log_transaction_builder(&state.chain_id, authority, time_source, label)
        .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx.clone()));
    let proposal_height = u64::try_from(state.block_hashes.view().len().saturating_add(1))
        .expect("test block height fits u64");
    let mut ownership = sample_lane_payload_ownership_for_context_at_slot(
        proposal_height,
        0,
        LaneId::SINGLE,
        DataSpaceId::UNIVERSAL,
        state
            .lane_incarnation(LaneId::SINGLE)
            .expect("default lane incarnation"),
        lane_block_height,
        0,
        vec![0],
        vec![Hash::from(tx.hash_as_entrypoint())],
        topology.as_ref(),
    );
    if let Some(predecessor_descriptor_hash) = predecessor_descriptor_hash {
        ownership.previous_lane_block_descriptor_hash = Some(predecessor_descriptor_hash);
        let replay_hashes = ownership
            .compute_replay_hashes()
            .expect("exact predecessor fixture replay hashes compute");
        ownership.subject_hash = replay_hashes.subject_hash;
        ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
        ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
        ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
    }
    let execution_context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
        tx.hash_as_entrypoint(),
        LaneId::SINGLE,
        DataSpaceId::UNIVERSAL,
    )])
    .with_lane_payload_ownerships(vec![ownership]);
    let mut builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(execution_context));
    if proposal_height > 2 {
        let latest = state
            .view()
            .latest_block()
            .expect("height > 2 fixture must have a previous block");
        let latest_hash = latest.hash();
        let validator_set = topology.as_ref().to_owned();
        let evidence = PreviousRosterEvidence {
            height: latest.header().height().get(),
            block_hash: latest_hash,
            validator_checkpoint: ValidatorSetCheckpoint::new(
                latest.header().height().get(),
                latest.header().view_change_index(),
                latest_hash,
                Hash::new(b"lane-payload-artifact-prev-parent"),
                Hash::new(b"lane-payload-artifact-prev-post"),
                validator_set,
                vec![0b0000_0001],
                vec![0xCC; 96],
                VALIDATOR_SET_HASH_VERSION_V1,
                None,
            ),
            stake_snapshot: None,
        };
        builder = builder.with_previous_roster_evidence(Some(evidence));
    }
    with_current_state_da_sidecars(builder, state)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into()
}

fn signed_default_lane_block_with_execution_context(
    label: &str,
    transaction_count: usize,
    tamper: Option<LanePayloadTamper>,
    context_for: fn(
        &[SignedTransaction],
        &[PeerId],
        Hash,
        Option<LanePayloadTamper>,
    ) -> BlockExecutionContextBundle,
) -> (State, Topology, TimeSource, SignedBlock) {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let mut transactions = Vec::with_capacity(transaction_count);
    for idx in 0..transaction_count {
        let (authority, signer) = gen_account_in(&format!("{label}-{idx}"));
        let tx = TransactionBuilder::new_with_time_source(
            state.chain_id.clone(),
            authority,
            &time_source,
            dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, format!("{label}-{idx}"))])
        .sign(signer.private_key());
        transactions.push(tx);
        time_handle.advance(Duration::from_millis(1));
    }

    let accepted = transactions
        .iter()
        .cloned()
        .map(|tx| AcceptedTransaction::new_unchecked(Cow::Owned(tx)))
        .collect::<Vec<_>>();
    let mut canonical_transactions = transactions
        .iter()
        .cloned()
        .enumerate()
        .map(|(idx, tx)| (tx.hash_as_entrypoint(), idx, tx))
        .collect::<Vec<_>>();
    canonical_transactions.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let canonical_transactions = canonical_transactions
        .into_iter()
        .map(|(_, _, tx)| tx)
        .collect::<Vec<_>>();
    let lane_incarnation = state
        .lane_incarnation(LaneId::SINGLE)
        .expect("default lane incarnation");
    let execution_context = context_for(
        &canonical_transactions,
        topology.as_ref(),
        lane_incarnation,
        tamper,
    );
    let builder = BlockBuilder::new_with_time_source(accepted, time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(execution_context));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {});
    (state, topology, time_source, new_block.into())
}

fn install_future_created_autoscale_lane(state: &State, lane_id: LaneId, created_height: u64) {
    let mut elastic_lane = LaneConfig {
        id: lane_id,
        alias: format!("elastic-lane-{}", lane_id.as_u32()),
        ..LaneConfig::default()
    };
    elastic_lane
        .metadata
        .insert("autoscale.managed".to_owned(), "true".to_owned());
    elastic_lane.metadata.insert(
        "autoscale.created_height".to_owned(),
        created_height.to_string(),
    );
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic_lane);
    let lane_catalog = LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), elastic_lane])
        .expect("future-created autoscale lane catalog");
    let mut nexus = state.nexus.write();
    nexus.enabled = true;
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(3_u32);
    nexus.lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog);
    nexus.lane_catalog = lane_catalog;
}

fn install_live_test_elastic_lane(state: &State) {
    let mut elastic_lane = LaneConfig {
        id: LaneId::new(1),
        alias: "elastic-lane-1".to_owned(),
        ..LaneConfig::default()
    };
    elastic_lane
        .metadata
        .insert("autoscale.managed".to_owned(), "true".to_owned());
    elastic_lane
        .metadata
        .insert("autoscale.created_height".to_owned(), "1".to_owned());
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic_lane);
    {
        let mut nexus = state.nexus.write();
        nexus.enabled = true;
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lanes = nonzero!(1_u32);
        nexus.autoscale.max_lanes = nonzero!(8_u32);
    }
    state
        .apply_autoscale_lane_lifecycle_for_tests(&dm_nexus::LaneLifecyclePlan {
            additions: vec![elastic_lane],
            retire: Vec::new(),
        })
        .expect("apply live elastic lane through the autoscale lifecycle");
}

#[allow(clippy::type_complexity)]
fn elastic_routed_transaction_fixture(
    label: &str,
) -> (
    State,
    Arc<Kura>,
    Topology,
    KeyPair,
    iroha_primitives::time::MockTimeHandle,
    TimeSource,
    SignedTransaction,
    test_queue::RoutingPlan,
) {
    let kura = Kura::blank_kura_for_testing();
    let (key_pairs, topology) = bls_topology(4);
    let mut world = World::new();
    insert_active_consensus_keys(&mut world, &key_pairs);
    let state = State::new_for_testing(world, Arc::clone(&kura), LiveQueryStore::start_test());
    install_live_test_elastic_lane(&state);
    install_test_lane_manifests_for_keypairs(&state, &key_pairs);
    commit_block_with_applied_lane_predecessors(
        &state,
        &kura,
        &topology,
        key_pairs[0].private_key(),
        &[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(1), DataSpaceId::UNIVERSAL),
        ],
    );

    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let mut selected = None;
    for attempt in 0..128 {
        let fixture_label = format!("{label}-{attempt}");
        let (authority, signer) = gen_account_in(&fixture_label);
        let transaction = TransactionBuilder::new_with_time_source(
            state.chain_id.clone(),
            authority,
            &time_source,
            dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, fixture_label)])
        .sign(signer.private_key());
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction.clone()));
        let plan = {
            let view = state.view();
            test_queue::evaluate_policy_plan_with_nexus_and_world_at_block_height(
                &view.nexus,
                &accepted,
                view.world(),
                u64::try_from(time_source.get_unix_time().as_millis()).unwrap_or(u64::MAX),
                2,
            )
            .expect("default elastic route resolves")
        };
        if plan.coordinator_route().lane_id == LaneId::new(1) {
            selected = Some((transaction, plan));
            break;
        }
        time_handle.advance(Duration::from_millis(1));
    }
    let (transaction, plan) =
        selected.expect("fixture should find a transaction routed to elastic lane");
    let leader = key_pairs.into_iter().next().expect("fixture leader");
    (
        state,
        kura,
        topology,
        leader,
        time_handle,
        time_source,
        transaction,
        plan,
    )
}

fn signed_elastic_context_test_block(
    state: &State,
    kura: &Kura,
    leader: &KeyPair,
    time_source: &TimeSource,
    transaction: &SignedTransaction,
    plan: &test_queue::RoutingPlan,
    descriptor: (Hash, &[PeerId]),
) -> SignedBlock {
    let coordinator = plan.coordinator_route();
    let (lane_incarnation, descriptor_validators) = descriptor;
    let mut ownership = sample_lane_payload_ownership_for_context(
        2,
        0,
        coordinator.lane_id,
        coordinator.dataspace_id,
        lane_incarnation,
        vec![0],
        vec![Hash::from(transaction.hash_as_entrypoint())],
        descriptor_validators,
    );
    bind_applied_lane_predecessor(kura, &mut ownership);
    let execution_context =
        BlockExecutionContextBundle::new(vec![test_queue::execution_context_for_routing_plan(
            transaction.hash_as_entrypoint(),
            plan,
        )])
        .with_lane_payload_ownerships(vec![ownership]);
    let proof_policies = crate::da::proof_policy_bundle(&state.nexus_snapshot().lane_config);
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction.clone()));
    let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(execution_context))
        .with_da_proof_policies(Some(proof_policies));
    with_current_state_da_sidecars(builder, state)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into()
}

#[test]
fn signature_verification_ok() {
    let (key_pairs, topology) = bls_topology(7);

    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();

    key_pairs
        .iter()
        .enumerate()
        // Include only peers in validator set
        .take(topology.min_votes_for_commit())
        // Skip leader since already singed
        .skip(1)
        .filter(|(i, _)| *i != 4) // Skip proxy tail
        .map(|(i, key_pair)| {
            BlockSignature::new(
                i as u64,
                checked_block_signature(key_pair.private_key(), block_hash),
            )
        })
        .try_for_each(|signature| block.add_signature(signature, &topology))
        .expect("Failed to add signatures");

    block.sign(&key_pairs[4], &topology);

    let _ = block.commit(&topology).unpack(|_| {}).unwrap();
}

#[test]
fn signature_verification_consensus_not_required_ok() {
    let (key_pairs, topology) = bls_topology(1);

    let block = ValidBlock::new_dummy(key_pairs[0].private_key());

    assert!(block.commit(&topology).unpack(|_| {}).is_ok());
}

/// Check requirement of having at least $2f + 1$ signatures in $3f + 1$ network
#[test]
fn signature_verification_not_enough_signatures() {
    let (key_pairs, topology) = bls_topology(7);

    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    block.sign(&key_pairs[4], &topology);

    let err = block.commit(&topology).unpack(|_| {}).unwrap_err().1;
    assert_eq!(
        err.as_ref(),
        &BlockValidationError::SignatureVerification(
            SignatureVerificationError::NotEnoughSignatures {
                votes_count: 2,
                min_votes_for_commit: topology.min_votes_for_commit(),
            }
        )
    );
}

#[test]
fn four_node_quorum_rejects_two_commit_signers() {
    let (key_pairs, topology) = bls_topology(4);
    assert_eq!(topology.min_votes_for_commit(), 3);

    // Leader is signed by constructor; add only the proxy tail.
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    block.sign(&key_pairs[2], &topology);

    let tally = commit_signature_tally(block.as_ref(), &topology);
    assert_eq!(tally.counted, 2);
    assert_eq!(tally.present, 2);

    let err = block.commit(&topology).unpack(|_| {}).unwrap_err().1;
    assert_eq!(
        err.as_ref(),
        &BlockValidationError::SignatureVerification(
            SignatureVerificationError::NotEnoughSignatures {
                votes_count: 2,
                min_votes_for_commit: 3
            }
        )
    );
}

#[test]
fn four_node_quorum_accepts_three_commit_signers() {
    let (key_pairs, topology) = bls_topology(4);
    assert_eq!(topology.min_votes_for_commit(), 3);

    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    block.sign(&key_pairs[1], &topology); // validator
    block.sign(&key_pairs[2], &topology); // proxy tail

    let tally = commit_signature_tally(block.as_ref(), &topology);
    assert_eq!(tally.counted, 3);
    assert_eq!(tally.present, 3);
    assert_eq!(tally.set_b_signatures, 0);

    assert!(block.commit(&topology).unpack(|_| {}).is_ok());
}

#[cfg(feature = "bls")]
#[test]
fn v2_certificate_commit_requires_exact_cryptographic_artifact() {
    let mut key_pairs = bls_keypairs(4);
    key_pairs.sort_by(|left, right| left.public_key().cmp(right.public_key()));

    let block = ValidBlock::new_dummy_and_modify_header(key_pairs[0].private_key(), |header| {
        header.set_height(nonzero!(1_u64));
    });
    let signed = block.as_ref();
    let roster = key_pairs
        .iter()
        .map(|key| dm_consensus_v2::ValidatorPower {
            validator: PeerId::new(key.public_key().clone()),
            power: 1,
        })
        .collect::<Vec<_>>();
    let context = dm_consensus_v2::HeightContext {
        chain_id: "v2-artifact-bound-commit".into(),
        protocol_version: dm_consensus_v2::PROTOCOL_VERSION,
        height: signed.header().height().get(),
        epoch: 0,
        epoch_end_height: u64::MAX,
        next_epoch_snapshot: None,
        mode: dm_consensus_v2::ConsensusMode::Permissioned,
        parent_commit_qc: None,
        snapshot_bootstrap: None,
        quorum: dm_consensus_v2::DualQuorum::from_roster(&roster).expect("fixture quorum"),
        roster,
        nexus_amx_context_hash: Hash::new(b"v2 artifact-bound commit context"),
        execution_policy_hash: Hash::new(b"test execution policy"),
        da_layout: dm_consensus_v2::DataAvailabilityLayout {
            encoding: dm_consensus_v2::PayloadEncoding::Plain,
            chunk_size_bytes: 1024,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 4096,
            max_chunk_count: 4,
        },
        leader_seed: [0x41; 32],
    };
    let subject = dm_consensus_v2::BlockSubject {
        parent_block_hash: signed.header().prev_block_hash(),
        block_hash: signed.hash(),
        payload_hash: signed
            .canonical_proposal_wire_hash()
            .expect("canonical proposal block wire"),
    };
    let round = dm_consensus_v2::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view: signed.header().view_change_index(),
    };
    let execution = dm_consensus_v2::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"artifact-bound parent state"),
        Hash::new(b"artifact-bound post state"),
        Hash::new(b"artifact-bound ordinary writes"),
        u64::try_from(
            signed
                .encode_wire()
                .expect("artifact-bound block wire")
                .len(),
        )
        .expect("artifact-bound block wire length fits u64"),
        signed
            .executed_block_wire_hash()
            .expect("canonical executed block wire"),
    );
    let vote = dm_consensus_v2::Vote {
        round,
        proposal_round: round,
        phase: dm_consensus_v2::GlobalPhase::Commit,
        subject,
        execution_commitment: execution,
        signer: 0,
        signature: Vec::new(),
    };
    let preimage = vote.signature_preimage();
    let shares = key_pairs[..3]
        .iter()
        .map(|key| {
            iroha_crypto::Signature::new(key.private_key(), &preimage)
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    let qc = dm_consensus_v2::QuorumCertificate {
        round,
        proposal_round: round,
        phase: dm_consensus_v2::GlobalPhase::Commit,
        subject,
        execution_commitment: execution,
        signers: vec![0, 1, 2],
        aggregate_signature: iroha_crypto::bls_normal_aggregate_signatures(
            &shares.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        )
        .expect("aggregate fixture CommitQC"),
    };
    let pops = key_pairs
        .iter()
        .map(|key| iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("fixture PoP"))
        .collect();
    let artifact = dm_consensus_v2::finality::V2FinalityArtifact::new(context, subject, qc, pops);
    let forged_block = block.clone();
    let commit_result = block
        .commit_with_verified_v2_artifact(&artifact, execution)
        .unpack(|_| {});

    assert!(
        commit_result.is_ok(),
        "an exact cryptographic artifact authorizes the v2 quorum conversion: \
                 {commit_result:?}"
    );

    let mut forged = artifact;
    forged.commit_qc.aggregate_signature[0] ^= 0x80;
    let rejected = forged_block
        .commit_with_verified_v2_artifact(&forged, execution)
        .unpack(|_| {});
    assert!(matches!(
        rejected,
        Err((_, error))
            if matches!(error.as_ref(), BlockValidationError::V2FinalityAuthorityInvalid(_))
    ));
}

#[test]
fn commit_with_signers_accepts_full_roster_quorum() {
    // Six-node topology (min_votes_for_commit = 5). Provide a quorum that excludes the
    // leader (0) but still spans the full roster beyond the first commit set.
    let (key_pairs, topology) = bls_topology(6);
    assert_eq!(topology.min_votes_for_commit(), 5);

    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    // Populate the block with commit-role signatures so the QC signer set can omit the
    // leader while still carrying the full commit quorum.
    block.sign(&key_pairs[1], &topology);
    block.sign(&key_pairs[2], &topology);
    block.sign(&key_pairs[3], &topology);
    block.sign(&key_pairs[4], &topology);
    block.sign(&key_pairs[5], &topology);
    let signers: BTreeSet<_> = [1_u32, 2_u32, 3_u32, 4_u32, 5_u32].into_iter().collect();

    let result = block
        .commit_with_signers(&topology, &signers, false)
        .unpack(|_| {});
    assert!(
        result.is_ok(),
        "quorum signers outside the first commit set should still be accepted: {result:?}"
    );
}

#[test]
fn duplicate_signatures_rejected() {
    let (key_pairs, topology) = bls_topology(2);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();

    let mut signatures = BTreeSet::new();
    signatures.insert(BlockSignature::new(
        0,
        checked_block_signature(key_pairs[0].private_key(), block_hash),
    ));
    signatures.insert(BlockSignature::new(
        1,
        checked_block_signature(key_pairs[1].private_key(), block_hash),
    ));
    // Duplicate index with a different signature payload.
    let spoofing_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    signatures.insert(BlockSignature::new(
        1,
        checked_block_signature(spoofing_key.private_key(), block_hash),
    ));

    let err = block
        .replace_signatures(signatures, &topology)
        .unpack(|_| {})
        .unwrap_err();
    assert_eq!(
        err,
        SignatureVerificationError::DuplicateSignature { signer: 1 }
    );
    // Original signature set should remain intact after the failed replacement.
    assert_eq!(
        block.as_ref().signatures().count(),
        1,
        "failed replacement must roll back"
    );
}

#[test]
fn proxy_tail_signature_mismatch_rejected() {
    let (key_pairs, topology) = bls_topology(2);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();

    let mut signatures = BTreeSet::new();
    signatures.insert(BlockSignature::new(
        0,
        checked_block_signature(key_pairs[0].private_key(), block_hash),
    ));
    // Proxy tail index signed with the wrong key.
    let wrong = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    signatures.insert(BlockSignature::new(
        1,
        checked_block_signature(wrong.private_key(), block_hash),
    ));

    let err = block
        .replace_signatures(signatures, &topology)
        .unpack(|_| {})
        .unwrap_err();
    assert_eq!(err, SignatureVerificationError::UnknownSignature);
    // Original leader-only signature remains after rollback.
    assert_eq!(block.as_ref().signatures().count(), 1);
}

#[test]
fn leader_signature_mismatch_rejected() {
    let (key_pairs, topology) = bls_topology(3);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();

    let mut signatures = BTreeSet::new();
    // Leader slot signed with validator key instead of the leader's.
    signatures.insert(BlockSignature::new(
        0,
        checked_block_signature(key_pairs[1].private_key(), block_hash),
    ));
    signatures.insert(BlockSignature::new(
        1,
        checked_block_signature(key_pairs[1].private_key(), block_hash),
    ));
    signatures.insert(BlockSignature::new(
        2,
        checked_block_signature(key_pairs[2].private_key(), block_hash),
    ));

    let err = block
        .replace_signatures(signatures, &topology)
        .unpack(|_| {})
        .unwrap_err();
    assert_eq!(err, SignatureVerificationError::UnknownSignature);
    assert_eq!(block.as_ref().signatures().count(), 1);
}

#[test]
fn set_b_signatures_contribute_to_quorum() {
    let (key_pairs, topology) = bls_topology(4);

    // Leader signature is included by constructor
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    block.sign(&key_pairs[1], &topology); // validator
    block.sign(&key_pairs[3], &topology); // set B

    assert!(
        block.commit(&topology).unpack(|_| {}).is_ok(),
        "set B signatures should count toward quorum without requiring proxy tail"
    );
}

#[test]
fn set_b_signature_mismatch_rejected() {
    let (key_pairs, topology) = bls_topology(5);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();

    // Set B signature forged with the wrong key should invalidate the block.
    let bogus_set_b = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let mut signatures = BTreeSet::new();
    signatures.insert(BlockSignature::new(
        0,
        checked_block_signature(key_pairs[0].private_key(), block_hash),
    ));
    signatures.insert(BlockSignature::new(
        1,
        checked_block_signature(key_pairs[1].private_key(), block_hash),
    ));
    signatures.insert(BlockSignature::new(
        2,
        checked_block_signature(key_pairs[2].private_key(), block_hash),
    ));
    signatures.insert(BlockSignature::new(
        3,
        checked_block_signature(bogus_set_b.private_key(), block_hash),
    ));

    let err = block
        .replace_signatures(signatures, &topology)
        .unpack(|_| {})
        .unwrap_err();
    assert_eq!(err, SignatureVerificationError::UnknownSignature);
    // Replacement should fail and leave the original leader-only signature set.
    assert_eq!(block.as_ref().signatures().count(), 1);
}

#[test]
fn commit_signature_tally_tracks_present_and_counted_roles() {
    let (key_pairs, topology) = bls_topology(4);

    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();
    // Proxy tail signature should count toward quorum.
    block
        .add_signature(
            BlockSignature::new(
                2,
                checked_block_signature(key_pairs[2].private_key(), block_hash),
            ),
            &topology,
        )
        .expect("proxy tail signature");
    // Set B signature counts toward quorum.
    block.sign(&key_pairs[3], &topology);

    let tally = commit_signature_tally(block.as_ref(), &topology);
    assert_eq!(tally.present, 3);
    assert_eq!(tally.counted, 3);
    assert_eq!(tally.set_b_signatures, 1);
}

#[test]
fn add_signature_rejects_leader_slot_without_panicking() {
    let (key_pairs, topology) = bls_topology(3);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();
    let leader_signature = BlockSignature::new(
        0,
        checked_block_signature(key_pairs[0].private_key(), block_hash),
    );

    assert_eq!(
        block.add_signature(leader_signature, &topology),
        Err(SignatureVerificationError::UnknownSignatory)
    );
}

#[test]
fn replace_signatures_rolls_back_on_failure() {
    let (key_pairs, topology) = bls_topology(3);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();

    // Start from a valid quorum.
    block
        .add_signature(
            BlockSignature::new(
                1,
                checked_block_signature(key_pairs[1].private_key(), block_hash),
            ),
            &topology,
        )
        .expect("validator signature");
    block.sign(&key_pairs[2], &topology);
    assert!(block.clone().commit(&topology).unpack(|_| {}).is_ok());
    let original = block.as_ref().signatures().cloned().collect::<Vec<_>>();

    // Replacement below quorum should fail and restore the original set.
    let mut replacement = BTreeSet::new();
    replacement.insert(BlockSignature::new(
        0,
        checked_block_signature(key_pairs[0].private_key(), block_hash),
    ));
    replacement.insert(BlockSignature::new(
        1,
        checked_block_signature(key_pairs[1].private_key(), block_hash),
    ));

    let err = block
        .replace_signatures(replacement, &topology)
        .unpack(|_| {})
        .unwrap_err();
    assert_eq!(
        err,
        SignatureVerificationError::NotEnoughSignatures {
            votes_count: 2,
            min_votes_for_commit: 3
        }
    );
    let restored: Vec<_> = block.as_ref().signatures().cloned().collect();
    assert_eq!(restored, original);
}

#[test]
fn consensus_key_lifecycle_requires_proxy_tail_entry() {
    let (key_pairs, topology) = bls_topology(3);
    let mut block = ValidBlock::new_dummy_and_modify_header(key_pairs[0].private_key(), |header| {
        header.set_height(nonzero!(5_u64));
    });
    block.sign(&key_pairs[1], &topology);
    block.sign(&key_pairs[2], &topology);

    let mut world = World::new();
    insert_consensus_key(
        &mut world,
        "leader",
        &key_pairs[0],
        1,
        None,
        ConsensusKeyStatus::Active,
    );
    insert_consensus_key(
        &mut world,
        "validator",
        &key_pairs[1],
        1,
        None,
        ConsensusKeyStatus::Active,
    );
    let state = test_state(world);
    let view = state.view();

    let err = ValidBlock::enforce_consensus_key_lifecycle(block.as_ref(), &topology, &view)
        .expect_err("missing proxy tail consensus key should be rejected");
    assert_eq!(err, SignatureVerificationError::InactiveConsensusKey);
}

#[test]
fn validate_signatures_subset_rejects_missing_pop() {
    let (key_pairs, topology) = bls_topology(2);
    let block = ValidBlock::new_dummy(key_pairs[0].private_key());

    let mut world = World::new();
    let id = ConsensusKeyId::new(
        ConsensusKeyRole::Validator,
        Ident::from_str("leader").expect("consensus key name parses"),
    );
    let record = ConsensusKeyRecord {
        id: id.clone(),
        public_key: key_pairs[0].public_key().clone(),
        pop: None,
        activation_height: 1,
        expiry_height: None,
        hsm: None,
        replaces: None,
        status: ConsensusKeyStatus::Active,
    };
    world.consensus_keys.insert(id.clone(), record.clone());
    world
        .consensus_keys_by_pk
        .insert(record.public_key.to_string(), vec![id.clone()]);
    let state = test_state(world);
    let view = state.view();

    let err = ValidBlock::validate_signatures_subset(block.as_ref(), &topology, &view)
        .expect_err("missing pop should be rejected");
    assert_eq!(err, SignatureVerificationError::MissingPop);
}

#[test]
fn validate_signatures_subset_rejects_all_zero_signature_material_before_aggregate() {
    let (key_pairs, topology) = bls_topology(2);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    block
        .block
        .replace_signatures(BTreeSet::from([BlockSignature::new(
            0,
            SignatureOf::from_signature(iroha_crypto::Signature::from_bytes(&[0_u8; 96])),
        )]))
        .expect("replace block signature fixture");

    let mut world = World::new();
    insert_consensus_key(
        &mut world,
        "leader",
        &key_pairs[0],
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    let state = test_state(world);
    let view = state.view();

    let err = ValidBlock::validate_signatures_subset(block.as_ref(), &topology, &view)
        .expect_err("all-zero block signature payload must reject before aggregation");
    assert_eq!(err, SignatureVerificationError::UnknownSignature);
}

#[test]
fn validate_signatures_subset_accepts_without_consensus_registry() {
    let (key_pairs, topology) = bls_topology(2);
    let block = ValidBlock::new_dummy(key_pairs[0].private_key());

    let state = test_state(World::new());
    let view = state.view();

    ValidBlock::validate_signatures_subset(block.as_ref(), &topology, &view)
        .expect("empty consensus key registry should use direct signature checks");
}

#[test]
fn consensus_key_lifecycle_honours_grace_windows() {
    let (key_pairs, topology) = bls_topology(3);
    let mut params = iroha_data_model::parameter::Parameters::default();
    params.sumeragi.key_overlap_grace_blocks = 2;
    params.sumeragi.key_expiry_grace_blocks = 1;

    let mut world = World::new();
    world.parameters = mv::cell::Cell::new(params);
    insert_consensus_key(
        &mut world,
        "leader",
        &key_pairs[0],
        2,
        Some(5),
        ConsensusKeyStatus::Active,
    );
    insert_consensus_key(
        &mut world,
        "validator",
        &key_pairs[1],
        2,
        Some(5),
        ConsensusKeyStatus::Active,
    );
    insert_consensus_key(
        &mut world,
        "proxy",
        &key_pairs[2],
        2,
        Some(5),
        ConsensusKeyStatus::Retiring,
    );
    let state = test_state(world);
    let view = state.view();

    let mut within_grace =
        ValidBlock::new_dummy_and_modify_header(key_pairs[0].private_key(), |header| {
            header.set_height(nonzero!(6_u64));
        });
    within_grace.sign(&key_pairs[1], &topology);
    within_grace.sign(&key_pairs[2], &topology);
    assert!(
        ValidBlock::enforce_consensus_key_lifecycle(within_grace.as_ref(), &topology, &view)
            .is_ok()
    );

    let mut beyond_grace =
        ValidBlock::new_dummy_and_modify_header(key_pairs[0].private_key(), |header| {
            header.set_height(nonzero!(7_u64));
        });
    beyond_grace.sign(&key_pairs[1], &topology);
    beyond_grace.sign(&key_pairs[2], &topology);
    let err = ValidBlock::enforce_consensus_key_lifecycle(beyond_grace.as_ref(), &topology, &view)
        .expect_err("expired consensus keys should be rejected after grace");
    assert_eq!(err, SignatureVerificationError::InactiveConsensusKey);
}

#[test]
fn consensus_key_lifecycle_falls_back_for_stale_pk_index() {
    let (key_pairs, topology) = bls_topology(3);
    let mut world = World::new();
    insert_consensus_key(
        &mut world,
        "leader-active",
        &key_pairs[0],
        1,
        None,
        ConsensusKeyStatus::Active,
    );
    insert_consensus_key(
        &mut world,
        "validator",
        &key_pairs[1],
        1,
        None,
        ConsensusKeyStatus::Active,
    );
    insert_consensus_key(
        &mut world,
        "proxy",
        &key_pairs[2],
        1,
        None,
        ConsensusKeyStatus::Active,
    );
    // Simulate a stale pk → id index entry that omits the active record.
    let stale_id = ConsensusKeyId::new(
        ConsensusKeyRole::Validator,
        Ident::from_str("stale").expect("ident parses"),
    );
    world
        .consensus_keys_by_pk
        .insert(key_pairs[0].public_key().to_string(), vec![stale_id]);
    // Active record remains available after inserting stale index entry.

    let state = test_state(world);
    let view = state.view();

    let mut block = ValidBlock::new_dummy_and_modify_header(key_pairs[0].private_key(), |header| {
        header.set_height(nonzero!(3_u64));
    });
    block.sign(&key_pairs[1], &topology);
    block.sign(&key_pairs[2], &topology);
    assert!(ValidBlock::enforce_consensus_key_lifecycle(block.as_ref(), &topology, &view).is_ok());
}

#[test]
fn validate_static_snapshot_accepts_valid_block() {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");

    let prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let candidate = ValidBlock::new_dummy_and_modify_header(leader.private_key(), |header| {
        header.set_height(nonzero!(2_u64));
        header.set_prev_block_hash(Some(prev_hash));
        header.creation_time_ms = 2;
    });
    let signed = with_current_state_confidential_features(
        candidate.into(),
        &state,
        &[(0, leader.private_key())],
    );

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2));
    validate_static_snapshot(&signed, &topology, &state, &time_source)
        .expect("static snapshot validation should succeed");
}

fn npos_marker(epoch: u64, height: u64) -> NposPenaltyAction {
    NposPenaltyAction::MarkVrfPenaltiesApplied(NposMarkVrfPenaltiesAppliedAction { epoch, height })
}

fn npos_vrf_record(
    epoch: u64,
    updated_at_height: u64,
    finalized: bool,
    participants: Vec<VrfParticipantRecord>,
) -> VrfEpochRecord {
    VrfEpochRecord {
        epoch,
        seed: [0x42; 32],
        epoch_length: 10,
        commit_deadline_offset: 3,
        reveal_deadline_offset: 6,
        roster_len: 2,
        finalized,
        updated_at_height,
        participants,
        late_reveals: Vec::new(),
        committed_no_reveal: Vec::new(),
        no_participation: Vec::new(),
        penalties_applied: false,
        penalties_applied_at_height: None,
        validator_election: None,
    }
}

fn npos_vrf_participant(
    signer: u32,
    commitment_byte: u8,
    reveal_byte: Option<u8>,
    last_updated_height: u64,
) -> VrfParticipantRecord {
    VrfParticipantRecord {
        signer,
        commitment: Some([commitment_byte; 32]),
        reveal: reveal_byte.map(|byte| [byte; 32]),
        commit_proof: None,
        reveal_proof: None,
        last_updated_height,
    }
}

fn npos_effects_block(
    leader_private_key: &PrivateKey,
    height: u64,
    effects: Option<NposConsensusEffects>,
) -> SignedBlock {
    let valid = ValidBlock::new_dummy_and_modify_header(leader_private_key, |header| {
        header.set_height(NonZeroU64::new(height).expect("non-zero height"));
    });
    let mut block: SignedBlock = valid.into();
    block.set_npos_consensus_effects(effects);
    block
}

#[test]
fn legacy_live_validation_profile_is_explicitly_permissioned() {
    use dm_consensus_v2::ConsensusMode;

    // World/Parameters defaults do not contain signed NPoS parameters,
    // and the legacy entrypoint has no authenticated height context.
    assert!(World::new().view().sumeragi_npos_parameters().is_none());
    assert_eq!(
        ConsensusValidationProfile::LegacyLive.authoritative_consensus_mode(),
        Some(ConsensusMode::Permissioned)
    );
    assert_eq!(
        ConsensusValidationProfile::SignedGenesis {
            consensus_mode: ConsensusMode::Npos,
        }
        .authoritative_consensus_mode(),
        Some(ConsensusMode::Npos),
        "an explicitly authenticated NPoS mode must not be downgraded",
    );
}

#[test]
fn consensus_mode_effects_permissioned_skips_npos_derivation_without_signed_parameters() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let state = test_state(World::new());
    let block = npos_effects_block(leader.private_key(), 2, None);

    ValidBlock::validate_npos_effects_with_state(
        &block,
        &state,
        Some(dm_consensus_v2::ConsensusMode::Permissioned),
        None,
    )
    .expect("permissioned validation must not derive NPoS-only penalties");
}

#[test]
fn consensus_mode_effects_permissioned_rejects_npos_attachment() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let state = test_state(World::new());
    let block = npos_effects_block(
        leader.private_key(),
        2,
        Some(NposConsensusEffects {
            vrf_epoch_seals: vec![vrf_epoch_record_for_test(0, 2)],
            v2_evidence_admissions: Vec::new(),
            penalty_actions: Vec::new(),
        }),
    );

    let err = ValidBlock::validate_npos_effects_with_state(
        &block,
        &state,
        Some(dm_consensus_v2::ConsensusMode::Permissioned),
        None,
    )
    .expect_err("permissioned validation must reject NPoS-only effects");
    assert!(matches!(err, BlockValidationError::NposEffectsInvalid(_)));
}

#[test]
fn consensus_mode_effects_npos_still_requires_signed_parameters() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let state = test_state(World::new());
    let block = npos_effects_block(leader.private_key(), 2, None);

    let err = ValidBlock::validate_npos_effects_with_state(
        &block,
        &state,
        Some(dm_consensus_v2::ConsensusMode::Npos),
        None,
    )
    .expect_err("NPoS validation must require an authenticated height context");
    assert!(matches!(
        err,
        BlockValidationError::NposEffectsInvalid(message)
            if message.contains("authenticated height context")
    ));
}

#[test]
fn authenticated_npos_validation_rejects_forged_first_epoch_seal() {
    use dm_consensus_v2::{
        ConsensusMode, DataAvailabilityLayout, DualQuorum, HeightContext, PayloadEncoding,
        SnapshotBootstrapAnchor, ValidatorPower,
    };

    let mut keys = bls_keypairs(4);
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    let roster = keys
        .iter()
        .map(|key| ValidatorPower {
            validator: PeerId::new(key.public_key().clone()),
            power: 1,
        })
        .collect::<Vec<_>>();

    let mut world = World::new();
    let mut parameters = Parameters::default();
    let mut npos = SumeragiNposParameters::default();
    npos.epoch_length_blocks = NonZeroU64::new(10).expect("non-zero epoch");
    npos.vrf_commit_window_blocks = 3;
    npos.vrf_reveal_window_blocks = 3;
    parameters.set_parameter(Parameter::Custom(npos.into_custom_parameter()));
    world.parameters = Cell::new(parameters);
    let state = test_state(world);
    let parent_hash = HashOf::from_untyped_unchecked(Hash::new(b"forged-first-seal-parent"));
    let context = HeightContext {
        chain_id: state.chain_id.clone(),
        protocol_version: dm_consensus_v2::PROTOCOL_VERSION,
        height: 2,
        epoch: 0,
        epoch_end_height: 10,
        next_epoch_snapshot: None,
        mode: ConsensusMode::Npos,
        parent_commit_qc: None,
        snapshot_bootstrap: Some(SnapshotBootstrapAnchor {
            snapshot_height: 1,
            snapshot_block_hash: parent_hash,
            snapshot_block_creation_time_ms: 1,
            snapshot_state_hash: Hash::new(b"forged-first-seal-state"),
        }),
        quorum: DualQuorum::from_roster(&roster).expect("fixture quorum"),
        roster,
        nexus_amx_context_hash: Hash::new(b"forged-first-seal-nexus"),
        execution_policy_hash: Hash::new(b"test execution policy"),
        da_layout: DataAvailabilityLayout {
            encoding: PayloadEncoding::Plain,
            chunk_size_bytes: 1_024,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 4_096,
            max_chunk_count: 4,
        },
        leader_seed: [0x42; 32],
    };
    context.validate().expect("valid NPoS fixture context");

    let block = npos_effects_block(
        keys[0].private_key(),
        context.height,
        Some(NposConsensusEffects {
            // This is the exact malicious shape from R-CON-25: a
            // first record with no authenticated commit proof.
            vrf_epoch_seals: vec![vrf_epoch_record_for_test(0, context.height)],
            v2_evidence_admissions: Vec::new(),
            penalty_actions: Vec::new(),
        }),
    );
    let err = ValidBlock::validate_npos_effects_with_state(
        &block,
        &state,
        Some(ConsensusMode::Npos),
        Some(&context),
    )
    .expect_err("an unsigned first epoch seal must fail closed");
    assert!(matches!(
        err,
        BlockValidationError::NposEffectsInvalid(message)
            if message.contains("invalid authenticated NPoS VRF effects")
    ));
}

fn vrf_epoch_record_for_test(epoch: u64, height: u64) -> VrfEpochRecord {
    VrfEpochRecord {
        epoch,
        seed: [0x42; 32],
        epoch_length: 10,
        commit_deadline_offset: 3,
        reveal_deadline_offset: 6,
        roster_len: 4,
        finalized: false,
        updated_at_height: height,
        participants: vec![VrfParticipantRecord {
            signer: 0,
            commitment: Some([0x11; 32]),
            reveal: None,
            commit_proof: None,
            reveal_proof: None,
            last_updated_height: height,
        }],
        late_reveals: Vec::new(),
        committed_no_reveal: Vec::new(),
        no_participation: Vec::new(),
        penalties_applied: false,
        penalties_applied_at_height: None,
        validator_election: None,
    }
}

#[test]
fn validate_npos_effects_allows_vrf_record_monotonic_extension() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let mut world = World::new();
    let mut parameters = Parameters::default();
    parameters.set_parameter(Parameter::Custom(
        SumeragiNposParameters::default().into_custom_parameter(),
    ));
    world.parameters = Cell::new(parameters);
    let existing = vrf_epoch_record_for_test(1, 12);
    world.vrf_epochs.insert(existing.epoch, existing.clone());
    let state = test_state(world);

    let mut proposed = existing;
    proposed.updated_at_height = 14;
    proposed.participants[0].reveal = Some([0x55; 32]);
    proposed.participants[0].last_updated_height = 14;
    proposed.participants.push(VrfParticipantRecord {
        signer: 1,
        commitment: Some([0x22; 32]),
        reveal: Some([0x33; 32]),
        commit_proof: None,
        reveal_proof: None,
        last_updated_height: 14,
    });
    proposed.late_reveals.push(VrfLateRevealRecord {
        signer: 0,
        reveal: [0x44; 32],
        reveal_proof: None,
        noted_at_height: 14,
    });

    let block = npos_effects_block(
        leader.private_key(),
        15,
        Some(NposConsensusEffects {
            vrf_epoch_seals: vec![proposed],
            v2_evidence_admissions: Vec::new(),
            penalty_actions: Vec::new(),
        }),
    );

    ValidBlock::validate_npos_effects_with_state(&block, &state, None, None)
        .expect("monotonic VRF epoch record extension should validate");
}

#[test]
fn validate_npos_effects_rejects_vrf_record_rewrite() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let mut world = World::new();
    let existing = vrf_epoch_record_for_test(1, 12);
    world.vrf_epochs.insert(existing.epoch, existing.clone());
    let state = test_state(world);

    let mut proposed = existing;
    proposed.seed = [0x99; 32];
    proposed.updated_at_height = 14;

    let block = npos_effects_block(
        leader.private_key(),
        15,
        Some(NposConsensusEffects {
            vrf_epoch_seals: vec![proposed],
            v2_evidence_admissions: Vec::new(),
            penalty_actions: Vec::new(),
        }),
    );

    let err = ValidBlock::validate_npos_effects_with_state(&block, &state, None, None)
        .expect_err("VRF epoch record rewrite should be rejected");
    assert!(matches!(err, BlockValidationError::NposEffectsInvalid(_)));
}

#[test]
fn validate_npos_effects_allows_vrf_epoch_record_extensions() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let mut world = World::new();
    let mut parameters = Parameters::default();
    parameters.set_parameter(Parameter::Custom(
        SumeragiNposParameters::default().into_custom_parameter(),
    ));
    world.parameters = Cell::new(parameters);
    world.vrf_epochs.insert(
        0,
        npos_vrf_record(0, 2, false, vec![npos_vrf_participant(0, 0xAA, None, 2)]),
    );
    let state = test_state(world);
    let block = npos_effects_block(
        leader.private_key(),
        4,
        Some(NposConsensusEffects {
            vrf_epoch_seals: vec![npos_vrf_record(
                0,
                4,
                false,
                vec![
                    npos_vrf_participant(0, 0xAA, Some(0xBB), 4),
                    npos_vrf_participant(1, 0xCC, None, 4),
                ],
            )],
            v2_evidence_admissions: Vec::new(),
            penalty_actions: Vec::new(),
        }),
    );

    ValidBlock::validate_npos_effects_with_state(&block, &state, None, None)
        .expect("monotonic VRF epoch record extension should validate");
}

#[test]
fn validate_npos_effects_rejects_vrf_epoch_record_rewrites() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let mut world = World::new();
    world.vrf_epochs.insert(
        0,
        npos_vrf_record(0, 2, false, vec![npos_vrf_participant(0, 0xAA, None, 2)]),
    );
    let state = test_state(world);
    let block = npos_effects_block(
        leader.private_key(),
        4,
        Some(NposConsensusEffects {
            vrf_epoch_seals: vec![npos_vrf_record(
                0,
                4,
                false,
                vec![npos_vrf_participant(0, 0xCC, None, 4)],
            )],
            v2_evidence_admissions: Vec::new(),
            penalty_actions: Vec::new(),
        }),
    );

    let err = ValidBlock::validate_npos_effects_with_state(&block, &state, None, None)
        .expect_err("VRF epoch record rewrite must be rejected");
    assert!(matches!(err, BlockValidationError::NposEffectsInvalid(_)));
}

#[test]
fn validate_npos_effects_rejects_missing_required_actions() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let mut world = World::new();
    let mut parameters = Parameters::default();
    parameters.set_parameter(Parameter::Custom(
        SumeragiNposParameters::default().into_custom_parameter(),
    ));
    world.parameters = Cell::new(parameters);
    world.vrf_epochs.insert(
        7,
        VrfEpochRecord {
            epoch: 7,
            seed: [0x42; 32],
            epoch_length: 10,
            commit_deadline_offset: 3,
            reveal_deadline_offset: 6,
            roster_len: 1,
            finalized: true,
            updated_at_height: 1,
            participants: Vec::new(),
            late_reveals: Vec::new(),
            committed_no_reveal: Vec::new(),
            no_participation: Vec::new(),
            penalties_applied: false,
            penalties_applied_at_height: None,
            validator_election: None,
        },
    );
    let state = test_state(world);
    let block = npos_effects_block(leader.private_key(), 20, None);

    let err = ValidBlock::validate_npos_effects_with_state(&block, &state, None, None)
        .expect_err("missing deterministic NPoS marker must be rejected");
    assert!(matches!(err, BlockValidationError::NposEffectsInvalid(_)));

    let exact = npos_effects_block(
        leader.private_key(),
        20,
        Some(NposConsensusEffects {
            vrf_epoch_seals: Vec::new(),
            v2_evidence_admissions: Vec::new(),
            penalty_actions: vec![npos_marker(7, 20)],
        }),
    );
    ValidBlock::validate_npos_effects_with_state(&exact, &state, None, None)
        .expect("the exact deterministic NPoS action set must validate");
}

#[test]
fn validate_npos_effects_rejects_unexpected_or_duplicate_actions() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let state = test_state(World::new());
    let duplicate = npos_marker(1, 2);
    for (label, penalty_actions) in [
        ("extra", vec![npos_marker(99, 2)]),
        ("duplicate", vec![duplicate.clone(), duplicate]),
    ] {
        let block = npos_effects_block(
            leader.private_key(),
            2,
            Some(NposConsensusEffects {
                vrf_epoch_seals: Vec::new(),
                v2_evidence_admissions: Vec::new(),
                penalty_actions,
            }),
        );
        let error = ValidBlock::validate_npos_effects_with_state(&block, &state, None, None)
            .expect_err("invalid deterministic NPoS action set must be rejected");
        assert!(
            matches!(error, BlockValidationError::NposEffectsInvalid(_)),
            "unexpected {label} action rejection: {error:?}"
        );
    }
}

#[test]
fn validate_static_snapshot_rejects_invalid_or_duplicate_transactions() {
    for invalid_signature in [true, false] {
        let (state, kura, topology, leader) = single_validator_state_fixture("leader");
        let _prev_hash =
            commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);
        let label = if invalid_signature {
            "invalid-signature"
        } else {
            "duplicate-check"
        };
        let (authority, signer) = gen_account_in(label);
        let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
        let transaction =
            timed_log_transaction_builder(&state.chain_id, authority, &time_source, label)
                .sign(signer.private_key());
        let transactions = if invalid_signature {
            let (forged_authority, _) = gen_account_in("invalid-signature-authority");
            vec![AcceptedTransaction::new_unchecked(Cow::Owned(
                transaction.with_authority(forged_authority),
            ))]
        } else {
            let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
            vec![accepted.clone(), accepted]
        };

        time_handle.advance(Duration::from_millis(1));
        let builder = BlockBuilder::new_with_time_source(transactions, time_source.clone())
            .chain(0, state.view().latest_block().as_deref());
        let signed: SignedBlock = with_current_state_da_sidecars(builder, &state)
            .sign(leader.private_key())
            .unpack(|_| {})
            .into();
        let error = validate_static_snapshot(&signed, &topology, &state, &time_source)
            .expect_err("invalid transaction fixture must reject");
        let expected = if invalid_signature {
            matches!(
                &error,
                BlockValidationError::TransactionAccept(
                    AcceptTransactionFail::SignatureVerification(_)
                )
            )
        } else {
            matches!(&error, BlockValidationError::DuplicateTransactions)
        };
        assert!(expected, "unexpected {label} rejection: {error:?}");
    }
}

#[test]
fn execution_context_header_rejects_unsupported_bundle_version() {
    let (_, _, _, block) = signed_default_lane_block_with_execution_context(
        "execution-context-version",
        1,
        None,
        |transactions, _, _, _tamper| {
            let external = transactions
                .iter()
                .map(|transaction| {
                    ExternalExecutionContext::new(
                        transaction.hash_as_entrypoint(),
                        LaneId::SINGLE,
                        DataSpaceId::UNIVERSAL,
                    )
                })
                .collect();
            let mut bundle = BlockExecutionContextBundle::new(external);
            bundle.version = BLOCK_EXECUTION_CONTEXT_BUNDLE_VERSION_V1 + 1;
            bundle
        },
    );

    let error = ValidBlock::validate_execution_context_header(&block)
        .expect_err("unsupported execution-context bundle version must fail closed");
    assert!(is_execution_context_invalid(
        &error,
        &["unsupported block execution-context bundle version"],
    ));
}

#[test]
fn validate_static_state_dependent_rejects_missing_execution_context() {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let (authority, signer) = gen_account_in("context-check");
    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let tx = timed_log_transaction_builder(&state.chain_id, authority, &time_source, "context")
        .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    time_handle.advance(Duration::from_millis(1));

    let new_block = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut signed: SignedBlock = new_block.into();
    signed.set_execution_context(None);

    let err = {
        match legacy_static_validation(&signed, &topology, &state, &time_source) {
            Ok(_) => panic!("live block without execution context must be rejected"),
            Err(err) => err,
        }
    };
    assert!(is_execution_context_invalid(
        &err,
        &["missing execution context"],
    ));
}

#[test]
fn validate_static_state_dependent_rejects_execution_context_route_mismatch() {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let (authority, signer) = gen_account_in("context-check");
    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let tx = timed_log_transaction_builder(&state.chain_id, authority, &time_source, "context")
        .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx.clone()));
    time_handle.advance(Duration::from_millis(1));

    let ownership = sample_lane_payload_ownership_for_context(
        2,
        0,
        LaneId::SINGLE,
        DataSpaceId::UNIVERSAL,
        state
            .lane_incarnation_at_height(LaneId::SINGLE, 2)
            .expect("default lane incarnation at candidate height"),
        vec![0],
        vec![Hash::from(tx.hash_as_entrypoint())],
        topology.as_ref(),
    );
    let wrong_context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
        tx.hash_as_entrypoint(),
        LaneId::new(7),
        DataSpaceId::UNIVERSAL,
    )])
    .with_lane_payload_ownerships(vec![ownership]);
    let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(wrong_context));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed: SignedBlock = new_block.into();

    let err = {
        match legacy_static_validation(&signed, &topology, &state, &time_source) {
            Ok(_) => {
                panic!("live block with mismatched execution context must be rejected")
            }
            Err(err) => err,
        }
    };
    assert!(is_execution_context_invalid(&err, &["route mismatch"]));
}

#[test]
fn validate_static_state_dependent_accepts_lane_payload_ownership_context() {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-valid",
        1,
        None,
        |transactions, validators, lane_incarnation, _tamper| {
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![
                sample_lane_payload_ownership_for_context_at_slot(
                    2,
                    0,
                    LaneId::SINGLE,
                    DataSpaceId::UNIVERSAL,
                    lane_incarnation,
                    1,
                    0,
                    vec![0],
                    vec![Hash::from(transactions[0].hash_as_entrypoint())],
                    validators,
                ),
            ])
        },
    );

    legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect("matching lane payload ownership must validate");
}

#[test]
fn validate_static_state_dependent_accepts_single_lane_context_when_nexus_disabled() {
    let (state, _kura, topology, time_source, leader) = lane_payload_context_fixture();
    {
        let mut nexus = state.nexus.write();
        nexus.enabled = false;
    }
    assert_eq!(
        crate::state::consensus_lane_dataspace_at_height(
            LaneId::SINGLE,
            &state.nexus_snapshot(),
            2,
        ),
        Some(DataSpaceId::UNIVERSAL)
    );
    let signed = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "single-lane-payload-context-with-nexus-disabled",
        1,
        None,
    );

    legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect("disabled Nexus must retain the canonical single-lane route");
}

#[test]
fn validate_static_state_dependent_rejects_nonzero_planner_origin_lane_view() {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-nonzero-origin-view",
        1,
        None,
        |transactions, validators, lane_incarnation, _tamper| {
            let ownership = sample_lane_payload_ownership_for_context_at_slot(
                2,
                0,
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
                lane_incarnation,
                1,
                1,
                vec![0],
                vec![Hash::from(transactions[0].hash_as_entrypoint())],
                validators,
            );
            ownership
                .validate_replay_material()
                .expect("nonzero lane-view fixture must carry fresh replay hashes");
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![ownership])
        },
    );

    let error = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("planner-origin lane payloads must start at lane view zero");
    assert!(
        is_execution_context_invalid(&error, &["must originate at lane-local view zero"]),
        "unexpected nonzero lane-view rejection: {error}"
    );
}

#[test]
fn validate_static_state_dependent_rejects_reused_lane_payload_artifact_height() {
    let (state, kura, topology, time_source, leader) = lane_payload_context_fixture();
    let first = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "lane-payload-artifact-first",
        2,
        None,
    );
    let committed_first = ValidBlock::new_unverified_for_tests(first.clone())
        .commit_unchecked()
        .unpack(|_| {});
    {
        let mut state_block = state.block(committed_first.as_ref().header());
        let _ = state_block.apply_without_execution(&committed_first, topology.as_ref().to_owned());
        state_block
            .commit()
            .expect("commit first lane artifact block");
    }
    kura.store_block(Arc::new(first))
        .expect("store first lane artifact block");
    assert!(
        kura.read_lane_block_artifact(LaneId::SINGLE, 2).is_some(),
        "test setup should persist the first lane-local artifact"
    );

    let second = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "lane-payload-artifact-reuse",
        2,
        None,
    );
    let err = legacy_static_validation(&second, &topology, &state, &time_source)
        .expect_err("reused lane-local artifact height must be rejected");
    assert!(
        is_execution_context_invalid(&err, &["reuses committed lane artifact"]),
        "unexpected validation error: {err:?}"
    );
}

#[test]
fn validate_execution_context_requires_exact_canonical_lane_predecessor() {
    let (state, kura, topology, time_source, leader) = lane_payload_context_fixture();
    let mut first = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "lane-payload-predecessor-first",
        1,
        None,
    );
    let predecessor_descriptor_hash = first
        .execution_context()
        .expect("first execution context")
        .lane_payload_ownerships
        .first()
        .and_then(|ownership| ownership.lane_block_descriptor_hash)
        .expect("first lane descriptor hash");
    let predecessor_ownership = first
        .execution_context()
        .expect("first execution context")
        .lane_payload_ownerships[0]
        .clone();
    let predecessor_proposal =
        native_amx_coordinator_proposal_from_ownership(&predecessor_ownership)
            .expect("first lane proposal reconstructs");
    let entrypoint_hashes = first
        .external_entrypoints_cloned()
        .map(|entrypoint| entrypoint.hash())
        .collect::<Vec<_>>();
    first
        .set_transaction_results(
            Vec::new(),
            &entrypoint_hashes,
            vec![Ok(DataTriggerSequence::default())],
        )
        .expect("attach canonical predecessor results");
    let committed_first = ValidBlock::new_unverified_for_tests(first.clone())
        .commit_unchecked()
        .unpack(|_| {});
    {
        let mut state_block = state.block(committed_first.as_ref().header());
        let _ = state_block.apply_without_execution(&committed_first, topology.as_ref().to_owned());
        state_block
            .commit()
            .expect("commit first lane predecessor block");
    }
    kura.store_block(Arc::new(first))
        .expect("store first lane predecessor artifact");

    let exact_predecessor = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "lane-payload-predecessor-exact",
        2,
        Some(predecessor_descriptor_hash),
    );
    let view = state.query_view();
    let err = ValidBlock::validate_execution_context_with_state(
        &exact_predecessor,
        &topology,
        &state.chain_id,
        &view,
        ConsensusValidationProfile::LegacyLive,
    )
    .expect_err("a predecessor ownership artifact without application must be rejected");
    assert!(
        is_execution_context_invalid(&err, &["has no canonical predecessor application receipt"],),
        "unexpected unapplied-predecessor validation error: {err:?}"
    );

    kura.persist_lane_block_application_receipt(&predecessor_proposal)
        .expect("persist first lane predecessor application receipt");
    assert!(
        kura.lane_block_application_receipt_available(&predecessor_proposal),
        "test setup must expose an applied canonical predecessor"
    );

    let wrong_predecessor = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "lane-payload-predecessor-wrong",
        2,
        None,
    );
    let err = ValidBlock::validate_execution_context_with_state(
        &wrong_predecessor,
        &topology,
        &state.chain_id,
        &view,
        ConsensusValidationProfile::LegacyLive,
    )
    .expect_err("a self-consistent but wrong predecessor hash must be rejected");
    assert!(
        is_execution_context_invalid(
            &err,
            &["does not extend the exact applied canonical predecessor"],
        ),
        "unexpected wrong-predecessor validation error: {err:?}"
    );

    ValidBlock::validate_execution_context_with_state(
        &exact_predecessor,
        &topology,
        &state.chain_id,
        &view,
        ConsensusValidationProfile::LegacyLive,
    )
    .expect("the exact same-incarnation canonical predecessor must validate");
}

#[test]
fn validate_execution_context_rejects_missing_canonical_lane_predecessor() {
    let (state, _kura, topology, time_source, leader) = lane_payload_context_fixture();
    let signed = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "lane-payload-predecessor-missing",
        2,
        None,
    );
    let view = state.query_view();
    let err = ValidBlock::validate_execution_context_with_state(
        &signed,
        &topology,
        &state.chain_id,
        &view,
        ConsensusValidationProfile::LegacyLive,
    )
    .expect_err("lane-local height two without height one must be rejected");
    assert!(
        is_execution_context_invalid(&err, &["has no canonical predecessor application receipt"],),
        "unexpected missing-predecessor validation error: {err:?}"
    );
}

#[derive(Clone, Copy)]
enum LanePayloadTamper {
    BlankQcMode,
    MissingDescriptor,
    MissingPredecessor,
    ReusedDescriptor,
    DescriptorHash,
    SubjectHash,
    StaleIncarnation,
    PayloadHash,
    RbcHash,
}

impl LanePayloadTamper {
    fn apply(self, ownership: &mut SumeragiLanePayloadOwnership) {
        match self {
            Self::BlankQcMode => ownership.qc_mode_tag.clear(),
            Self::MissingDescriptor => ownership.lane_block_descriptor_hash = None,
            Self::MissingPredecessor => ownership.previous_lane_block_descriptor_hash = None,
            Self::ReusedDescriptor => {
                ownership.lane_block_descriptor_hash = Some(ownership.subject_hash);
            }
            Self::DescriptorHash => {
                ownership.lane_block_descriptor_hash = Some(Hash::new(b"tampered lane descriptor"));
            }
            Self::SubjectHash => ownership.subject_hash = Hash::new(b"tampered lane subject"),
            Self::StaleIncarnation => {
                ownership.lane_incarnation = Hash::new(b"retired lane incarnation");
                let replay_hashes = ownership
                    .compute_replay_hashes()
                    .expect("stale-incarnation replay material remains internally consistent");
                ownership.subject_hash = replay_hashes.subject_hash;
                ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
                ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
                ownership.lane_block_descriptor_hash =
                    Some(replay_hashes.lane_block_descriptor_hash);
            }
            Self::PayloadHash => {
                ownership.payload_ownership_hash = Hash::new(b"tampered lane payload");
            }
            Self::RbcHash => ownership.rbc_instance_hash = Hash::new(b"tampered lane rbc"),
        }
    }
}

fn assert_lane_payload_ownership_context_rejected(
    label: &str,
    tamper: LanePayloadTamper,
    expected_message: &str,
) {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        label,
        1,
        Some(tamper),
        |transactions, validators, lane_incarnation, tamper| {
            let mut ownership = sample_lane_payload_ownership_for_context(
                2,
                0,
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
                lane_incarnation,
                vec![0],
                vec![Hash::from(transactions[0].hash_as_entrypoint())],
                validators,
            );
            tamper
                .expect("lane payload tamper fixture")
                .apply(&mut ownership);
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![ownership])
        },
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("tampered lane payload ownership must be rejected");
    assert!(
        is_execution_context_invalid(&err, &[expected_message]),
        "unexpected validation error: {err:?}"
    );
}

#[test]
fn validate_static_state_dependent_rejects_tampered_lane_payload_ownership() {
    let cases = [
        (
            "lane-payload-context-blank-qc-mode",
            LanePayloadTamper::BlankQcMode,
            "blank QC mode tag",
        ),
        (
            "lane-payload-context-missing-descriptor",
            LanePayloadTamper::MissingDescriptor,
            "no lane block descriptor hash",
        ),
        (
            "lane-payload-context-missing-predecessor-descriptor",
            LanePayloadTamper::MissingPredecessor,
            "missing its non-genesis predecessor descriptor hash",
        ),
        (
            "lane-payload-context-reused-descriptor",
            LanePayloadTamper::ReusedDescriptor,
            "reuses its lane block descriptor hash",
        ),
        (
            "lane-payload-context-descriptor-tamper",
            LanePayloadTamper::DescriptorHash,
            "lane block descriptor hash mismatch",
        ),
        (
            "lane-payload-context-subject-tamper",
            LanePayloadTamper::SubjectHash,
            "subject hash mismatch",
        ),
        (
            "lane-payload-context-stale-incarnation",
            LanePayloadTamper::StaleIncarnation,
            "does not bind the active proposal-height lane incarnation",
        ),
        (
            "lane-payload-context-payload-tamper",
            LanePayloadTamper::PayloadHash,
            "payload ownership hash mismatch",
        ),
        (
            "lane-payload-context-rbc-tamper",
            LanePayloadTamper::RbcHash,
            "RBC instance hash mismatch",
        ),
    ];
    for (label, tamper, expected_message) in cases {
        assert_lane_payload_ownership_context_rejected(label, tamper, expected_message);
    }
}

#[test]
fn validate_static_state_dependent_rejects_lane_block_descriptor_validator_set_drift() {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-descriptor-validator-drift",
        1,
        None,
        |transactions, _validators, lane_incarnation, _tamper| {
            let wrong_validator = checked_keypair_with_algorithm(Algorithm::BlsNormal);
            let wrong_validators = vec![PeerId::new(wrong_validator.public_key().clone())];
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![
                sample_lane_payload_ownership_for_context(
                    2,
                    0,
                    LaneId::SINGLE,
                    DataSpaceId::UNIVERSAL,
                    lane_incarnation,
                    vec![0],
                    vec![Hash::from(transactions[0].hash_as_entrypoint())],
                    &wrong_validators,
                ),
            ])
        },
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("validator-set drift in lane descriptor must be rejected");
    assert!(
        is_execution_context_invalid(&err, &["lane block descriptor validator set mismatch"],),
        "unexpected validation error: {err:?}"
    );
}

#[test]
fn validate_execution_context_rejects_pk2_chain_subject_hash_exception() {
    let (state, topology, _time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-pk2-subject-reject",
        1,
        None,
        |transactions, validators, lane_incarnation, _tamper| {
            let mut ownership = sample_lane_payload_ownership_for_context_at_slot(
                2,
                0,
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
                lane_incarnation,
                1,
                0,
                vec![0],
                vec![Hash::from(transactions[0].hash_as_entrypoint())],
                validators,
            );
            ownership.subject_hash = Hash::new(b"pk2-chain-subject-tamper");
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![ownership])
        },
    );
    let view = state.query_view();

    let err = ValidBlock::validate_execution_context_with_state(
        &signed,
        &topology,
        &ChainId::from("cbdc16"),
        &view,
        ConsensusValidationProfile::LegacyLive,
    )
    .expect_err("chain identity must never weaken current lane replay validation");
    assert!(
        is_execution_context_invalid(&err, &["subject hash mismatch"]),
        "unexpected validation error: {err:?}"
    );
}

#[test]
fn validate_static_state_dependent_rejects_lane_payload_ownership_candidate_hash_drift() {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-candidate-hash-drift",
        1,
        None,
        |transactions, validators, lane_incarnation, _tamper| {
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![
                sample_lane_payload_ownership_for_context(
                    2,
                    0,
                    LaneId::SINGLE,
                    DataSpaceId::UNIVERSAL,
                    lane_incarnation,
                    vec![0],
                    vec![Hash::new(b"wrong lane candidate hash")],
                    validators,
                ),
            ])
        },
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("candidate-hash drift must be rejected");
    assert!(
        is_execution_context_invalid(&err, &["accepted transaction hashes mismatch"]),
        "unexpected validation error: {err:?}"
    );
}

#[test]
fn validate_static_state_dependent_rejects_lane_payload_ownership_route_mismatch() {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-route-mismatch",
        1,
        None,
        |transactions, validators, lane_incarnation, _tamper| {
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![
                sample_lane_payload_ownership_for_context(
                    2,
                    0,
                    LaneId::new(3),
                    DataSpaceId::UNIVERSAL,
                    lane_incarnation,
                    vec![0],
                    vec![Hash::from(transactions[0].hash_as_entrypoint())],
                    validators,
                ),
            ])
        },
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("ownership lane/dataspace drift must be rejected");
    assert!(
        is_execution_context_invalid(
            &err,
            &[
                "lane payload ownership",
                "does not target the active proposal-height lane route",
            ],
        ),
        "unexpected ownership-route rejection: {err:?}"
    );
}

#[test]
fn validate_static_state_dependent_rejects_partial_lane_payload_ownership_coverage() {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-partial",
        2,
        None,
        |transactions, validators, lane_incarnation, _tamper| {
            BlockExecutionContextBundle::new(vec![
                ExternalExecutionContext::new(
                    transactions[0].hash_as_entrypoint(),
                    LaneId::SINGLE,
                    DataSpaceId::UNIVERSAL,
                ),
                ExternalExecutionContext::new(
                    transactions[1].hash_as_entrypoint(),
                    LaneId::SINGLE,
                    DataSpaceId::UNIVERSAL,
                ),
            ])
            .with_lane_payload_ownerships(vec![
                sample_lane_payload_ownership_for_context(
                    2,
                    0,
                    LaneId::SINGLE,
                    DataSpaceId::UNIVERSAL,
                    lane_incarnation,
                    vec![0],
                    vec![Hash::from(transactions[0].hash_as_entrypoint())],
                    validators,
                ),
            ])
        },
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("partial lane payload ownership coverage must be rejected");
    assert!(
        is_execution_context_invalid(
            &err,
            &["lane payload ownerships do not cover execution context index"],
        ),
        "unexpected validation error: {err:?}"
    );
}

#[test]
fn validate_static_state_dependent_rejects_out_of_range_lane_payload_ownership_index() {
    let (state, topology, time_source, signed) = signed_default_lane_block_with_execution_context(
        "lane-payload-context-out-of-range",
        1,
        None,
        |transactions, validators, lane_incarnation, _tamper| {
            BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
                transactions[0].hash_as_entrypoint(),
                LaneId::SINGLE,
                DataSpaceId::UNIVERSAL,
            )])
            .with_lane_payload_ownerships(vec![
                sample_lane_payload_ownership_for_context(
                    2,
                    0,
                    LaneId::SINGLE,
                    DataSpaceId::UNIVERSAL,
                    lane_incarnation,
                    vec![1],
                    vec![Hash::from(transactions[0].hash_as_entrypoint())],
                    validators,
                ),
            ])
        },
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("out-of-range lane ownership indices must be rejected");
    assert!(is_execution_context_invalid(
        &err,
        &["entrypoint index 1 is out of bounds"],
    ));
}

#[test]
fn validate_static_state_dependent_rejects_committed_context_when_policy_derives_default() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let key_pairs = vec![checked_keypair_with_algorithm(Algorithm::BlsNormal)];
    let topology = test_topology_with_keys(&key_pairs);
    let leader = &key_pairs[0];

    let (authority, signer) = gen_account_in("context-check");
    let domain_id = DomainId::try_new("context-check", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([domain], [account], []);
    insert_consensus_key(
        &mut world,
        "leader",
        leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    let state = State::new_for_testing(world, Arc::clone(&kura), query);
    let paynet_lane = LaneId::new(3);
    let paynet_dataspace = DataSpaceId::new(10);
    {
        let mut nexus = state.nexus.write();
        nexus.lane_catalog = LaneCatalog::new(
            nonzero!(4_u32),
            vec![
                LaneConfig::default(),
                LaneConfig {
                    id: paynet_lane,
                    dataspace_id: paynet_dataspace,
                    alias: "paynet".to_owned(),
                    ..LaneConfig::default()
                },
            ],
        )
        .expect("lane catalog");
        nexus.dataspace_catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: paynet_dataspace,
                alias: "paynet".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("dataspace catalog");
    }
    install_test_lane_manifests_for_keypairs(&state, &key_pairs);
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let tx = timed_log_transaction_builder(&state.chain_id, authority, &time_source, "context")
        .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx.clone()));
    time_handle.advance(Duration::from_millis(1));

    let ownership = sample_lane_payload_ownership_for_context(
        2,
        0,
        paynet_lane,
        paynet_dataspace,
        static_test_lane_incarnation(
            &state.chain_id,
            &state.nexus_snapshot().lane_catalog,
            paynet_lane,
        ),
        vec![0],
        vec![Hash::from(tx.hash_as_entrypoint())],
        topology.as_ref(),
    );
    let execution_context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
        tx.hash_as_entrypoint(),
        paynet_lane,
        paynet_dataspace,
    )])
    .with_lane_payload_ownerships(vec![ownership]);
    let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(execution_context));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed: SignedBlock = new_block.into();

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("default-routed transactions must not accept arbitrary durable routing");
    assert!(
        is_execution_context_invalid(
            &err,
            &["does not target the active proposal-height lane route"],
        ),
        "unexpected committed-route rejection: {err:?}"
    );
}
