use std::{fs::OpenOptions, io::Write as _, time::Duration};

use iroha_crypto::{Algorithm, HashOf, KeyPair};
use tempfile::TempDir;

use super::super::serviced_candidate_store::ProducerContinuationSourceClass;
use super::*;

#[derive(Debug)]
struct TestAggregator;

impl SignatureAggregator for TestAggregator {
    fn aggregate(&self, signatures: &[&[u8]]) -> Result<Vec<u8>, String> {
        let mut aggregate = Vec::new();
        for signature in signatures {
            aggregate.extend_from_slice(
                &u32::try_from(signature.len())
                    .map_err(|error| error.to_string())?
                    .to_le_bytes(),
            );
            aggregate.extend_from_slice(signature);
        }
        Ok(aggregate)
    }
}

fn peer(seed: u8) -> PeerId {
    let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
        .expect("deterministic peer key");
    PeerId::new(key.public_key().clone())
}

fn context() -> wire::HeightContext {
    let mut roster = (1_u8..=4)
        .map(|seed| wire::ValidatorPower {
            validator: peer(seed),
            power: 1,
        })
        .collect::<Vec<_>>();
    roster.sort();
    wire::HeightContext {
        chain_id: "sumeragi-v2-adapter-test".into(),
        protocol_version: wire::PROTOCOL_VERSION,
        height: 1,
        epoch: 1,
        epoch_end_height: 100,
        next_epoch_snapshot: None,
        mode: wire::ConsensusMode::Permissioned,
        parent_commit_qc: None,
        snapshot_bootstrap: None,
        quorum: wire::DualQuorum::from_roster(&roster).expect("fixture quorum"),
        roster,
        nexus_amx_context_hash: Hash::new(b"nexus amx context"),
        execution_policy_hash: iroha_crypto::Hash::new(b"test execution policy"),
        da_layout: wire::DataAvailabilityLayout {
            encoding: wire::PayloadEncoding::Plain,
            chunk_size_bytes: 1024,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 1024 * 1024,
            max_chunk_count: 1024,
        },
        leader_seed: [0xA5; 32],
    }
}

fn verified_genesis(context: wire::HeightContext) -> VerifiedHeightContext {
    let mut keys = (1_u8..=4)
        .map(|seed| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                .expect("deterministic BLS-normal key")
        })
        .collect::<Vec<_>>();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    assert!(
        keys.iter()
            .zip(&context.roster)
            .all(|(key, entry)| key.public_key() == entry.validator.public_key())
    );
    let proofs = keys
        .iter()
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("BLS proof of possession")
        })
        .collect();
    VerifiedHeightContext::genesis(context, proofs).expect("verified genesis context")
}

#[test]
fn deferred_adapter_activation_marker_survives_a_no_progress_publication() {
    let _guard = crate::sumeragi::status::rbc_status_test_guard();
    crate::sumeragi::status::clear_v2_status();
    let directory = TempDir::new().expect("temporary directory");
    let context = context();
    let (mut adapter, startup) = SumeragiV2Adapter::open_deferred_status(
        directory.path().join("deferred-status.wal"),
        verified_genesis(context.clone()),
        None,
        reducer::Generation::new(context.height),
        [0xA6; 32],
        AdapterFingerprints {
            node: Hash::new(b"deferred node"),
            build: Hash::new(b"deferred build"),
            config: Hash::new(b"deferred config"),
        },
        DeferredAdmissionOrdinalSource::new(1),
    )
    .expect("open replayed adapter without status publication");

    assert!(startup.is_empty());
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "successor replay must remain invisible while its remaining constructors are fallible"
    );
    let prepared = adapter
        .successor_activation_status()
        .expect("prepare reducer-owned activation snapshot");
    assert_eq!(prepared.height, context.height);
    assert!(matches!(
        prepared.liveness.last_progress,
        Some(wire::SumeragiV2ProgressTransitionStatus {
            transition: wire::SumeragiV2ProgressTransition::SuccessorHeightActivated,
            ..
        })
    ));
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "preparing a snapshot is not publication"
    );
    crate::sumeragi::status::set_v2_status(prepared);

    let stale_tag = reducer::EventTag::new(
        context.height,
        0,
        reducer::Generation::new(context.height.saturating_sub(1)),
    );
    let ignored = adapter
        .retransmit_elapsed(stale_tag)
        .expect("publish an ignored post-activation retransmission");
    assert_eq!(
        ignored.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::StaleGeneration)
    );
    let republished = crate::sumeragi::status::v2_status().expect("republished status");
    assert!(matches!(
        republished.liveness.last_progress,
        Some(wire::SumeragiV2ProgressTransitionStatus {
            transition: wire::SumeragiV2ProgressTransition::SuccessorHeightActivated,
            ..
        })
    ));
    crate::sumeragi::status::clear_v2_status();
}

#[test]
fn executable_leader_rotation_matches_the_canonical_wire_context() {
    let wire_context = context();
    let mut registry = WireRegistry::new(&wire_context).expect("wire registry");
    let core_context = registry
        .core_context(&wire_context)
        .expect("executable context");

    for view in 0..=100 {
        let wire_leader = wire_context.leader(view);
        assert_eq!(
            registry
                .validator_index(core_context.leader(view))
                .expect("core leader maps to wire roster"),
            wire_leader,
            "leader mismatch in view {view}"
        );
    }
}

#[test]
fn successor_core_context_preserves_the_parent_certificate_binding() {
    let parent_context = context();
    let parent_round = wire::ConsensusRound {
        context_id: parent_context.id(),
        height: parent_context.height,
        view: 3,
    };
    let parent_qc = wire::QuorumCertificate {
        round: parent_round,
        proposal_round: parent_round,
        phase: wire::GlobalPhase::Commit,
        subject: subject(0x6d),
        execution_commitment: execution_commitment(0x6d),
        signers: vec![0, 1, 2],
        aggregate_signature: vec![0x6d; 48],
    };
    let mut successor = parent_context.clone();
    successor.height += 1;
    successor.parent_commit_qc = Some(parent_qc);
    successor.validate().expect("structural successor context");
    let successor_id = successor.id();

    let mut registry = WireRegistry::new(&successor).expect("successor wire registry");
    let core_context = registry
        .core_context(&successor)
        .expect("parent-bound successor context");
    let core_parent = core_context
        .parent_commit()
        .expect("successor retains its parent CommitQC");

    assert_eq!(core_parent.context_id(), context_id(parent_context.id()));
    assert_ne!(core_parent.context_id(), context_id(successor_id));
    assert_eq!(core_parent.round().height(), parent_context.height);
    assert_eq!(core_parent.proposal_round().view(), parent_round.view);

    let parent_reference = successor
        .parent_commit_qc
        .as_ref()
        .expect("successor parent CommitQC")
        .as_ref();
    assert!(matches!(
        registry.qc_reference_to_core(&parent_reference),
        Err(AdapterError::WireValidation(
            wire::ValidationError::WrongHeightContext
        ))
    ));
}

#[cfg(feature = "bls")]
fn authenticated_context() -> (wire::HeightContext, Vec<KeyPair>, Vec<Vec<u8>>) {
    let mut keys = (1_u8..=4)
        .map(|seed| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                .expect("deterministic BLS-normal key")
        })
        .collect::<Vec<_>>();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    let pops = keys
        .iter()
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("BLS proof of possession")
        })
        .collect::<Vec<_>>();
    let roster = keys
        .iter()
        .map(|key| wire::ValidatorPower {
            validator: PeerId::new(key.public_key().clone()),
            power: 1,
        })
        .collect::<Vec<_>>();
    let context = wire::HeightContext {
        chain_id: "sumeragi-v2-auth-test".into(),
        protocol_version: wire::PROTOCOL_VERSION,
        height: 1,
        epoch: 3,
        epoch_end_height: 100,
        next_epoch_snapshot: None,
        mode: wire::ConsensusMode::Permissioned,
        parent_commit_qc: None,
        snapshot_bootstrap: None,
        quorum: wire::DualQuorum::from_roster(&roster).expect("fixture quorum"),
        roster,
        nexus_amx_context_hash: Hash::new(b"authenticated nexus amx context"),
        execution_policy_hash: iroha_crypto::Hash::new(b"test execution policy"),
        da_layout: wire::DataAvailabilityLayout {
            encoding: wire::PayloadEncoding::Plain,
            chunk_size_bytes: 1024,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 1024 * 1024,
            max_chunk_count: 1024,
        },
        leader_seed: [0x5A; 32],
    };
    (context, keys, pops)
}

#[cfg(feature = "bls")]
fn authenticate_qc(certificate: &mut wire::QuorumCertificate, keys: &[KeyPair]) {
    let signer = certificate
        .signers
        .first()
        .copied()
        .expect("fixture certificate has signers");
    let preimage = wire::Vote {
        round: certificate.round,
        proposal_round: certificate.proposal_round,
        phase: certificate.phase,
        subject: certificate.subject,
        execution_commitment: certificate.execution_commitment,
        signer,
        signature: Vec::new(),
    }
    .signature_preimage();
    let shares = certificate
        .signers
        .iter()
        .map(|signer| {
            let index = usize::try_from(*signer).expect("small fixture signer index");
            Signature::new(keys[index].private_key(), &preimage)
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    certificate.aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(
        &shares.iter().map(Vec::as_slice).collect::<Vec<_>>(),
    )
    .expect("aggregate fixture certificate");
}

#[cfg(feature = "bls")]
#[test]
fn height_context_rejects_missing_and_rogue_proofs_of_possession() {
    let (context, _keys, mut proofs) = authenticated_context();
    assert!(matches!(
        VerifiedHeightContext::genesis(context.clone(), proofs[..3].to_vec()),
        Err(AdapterError::ProofOfPossessionCount {
            expected: 4,
            actual: 3
        })
    ));
    proofs.swap(0, 1);
    assert!(matches!(
        VerifiedHeightContext::genesis(context, proofs),
        Err(AdapterError::Cryptography(_))
    ));
}

#[cfg(feature = "bls")]
#[test]
fn aggregate_verification_rejects_signer_without_aligned_pop() {
    let (context, _keys, proofs) = authenticated_context();
    let signer = u32::try_from(context.roster.len() - 1).expect("small fixture roster");

    assert!(matches!(
        verify_aggregate_signature(
            &context,
            &[signer],
            &[],
            b"missing aligned proof of possession",
            &proofs[..proofs.len() - 1],
        ),
        Err(AdapterError::ValidatorIndexOutOfRange(index)) if index == signer
    ));
}

#[cfg(feature = "bls")]
#[test]
fn boundary_context_rejects_missing_invalid_and_foreign_future_pops_before_voting() {
    let (mut context, _keys, proofs) = authenticated_context();
    context.epoch_end_height = context.height;
    context.next_epoch_snapshot = Some(wire::finality::FinalizedNextEpochSnapshot {
        epoch: context.epoch + 1,
        epoch_end_height: context.height + 10,
        mode: context.mode,
        roster: context.roster.clone(),
        validator_set_pops: proofs.clone(),
        quorum: context.quorum,
        leader_seed: [0x6A; 32],
    });
    VerifiedHeightContext::genesis(context.clone(), proofs.clone())
        .expect("valid future PoPs are admitted before voting");

    let mut missing = context.clone();
    missing
        .next_epoch_snapshot
        .as_mut()
        .expect("boundary snapshot")
        .validator_set_pops
        .pop();
    assert!(matches!(
        VerifiedHeightContext::genesis(missing, proofs.clone()),
        Err(AdapterError::WireValidation(
            wire::ValidationError::NextEpochProofOfPossessionCount
        ))
    ));

    let foreign_key =
        KeyPair::try_from_seed(vec![0xE9; 32], Algorithm::BlsNormal).expect("foreign BLS key");
    let foreign_pop =
        iroha_crypto::bls_normal_pop_prove(foreign_key.private_key()).expect("foreign PoP");
    let mut foreign = context.clone();
    foreign
        .next_epoch_snapshot
        .as_mut()
        .expect("boundary snapshot")
        .validator_set_pops[0] = foreign_pop;
    assert!(matches!(
        VerifiedHeightContext::genesis(foreign, proofs.clone()),
        Err(AdapterError::Cryptography(_))
    ));

    let mut corrupted = context;
    corrupted
        .next_epoch_snapshot
        .as_mut()
        .expect("boundary snapshot")
        .validator_set_pops[0][0] ^= 0x80;
    assert!(matches!(
        VerifiedHeightContext::genesis(corrupted, proofs),
        Err(AdapterError::Cryptography(_))
    ));
}

#[cfg(feature = "bls")]
#[test]
fn successor_context_requires_the_durable_cryptographic_parent() {
    let (parent_context, keys, proofs) = authenticated_context();
    let parent_subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"parent block")),
        payload_hash: Hash::new(b"parent payload"),
    };
    let round = wire::ConsensusRound {
        context_id: parent_context.id(),
        height: parent_context.height,
        view: 0,
    };
    let preimage = unsigned_vote_preimage(
        round,
        wire::GlobalPhase::Commit,
        parent_subject,
        execution_commitment(0x21),
    );
    let parent_qc = wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Commit,
        subject: parent_subject,
        execution_commitment: execution_commitment(0x21),
        signers: vec![0, 1, 2],
        aggregate_signature: aggregate_bls_votes(&keys[..3], &preimage),
    };
    let artifact = wire::finality::V2FinalityArtifact::new(
        parent_context.clone(),
        parent_subject,
        parent_qc.clone(),
        proofs.clone(),
    );
    artifact.validate().expect("valid parent artifact");
    let receipt = KuraV2CommitReceipt::for_test(&artifact);
    let mut successor = parent_context.clone();
    successor.height = 2;
    successor.parent_commit_qc = Some(parent_qc.clone());

    let verified_successor = VerifiedHeightContext::successor(
        successor.clone(),
        proofs.clone(),
        &artifact,
        &receipt,
        &proofs,
    )
    .expect("durable verified parent anchors successor");

    let mut substituted_execution_policy = successor.clone();
    substituted_execution_policy.execution_policy_hash =
        Hash::new(b"substituted successor execution policy");
    assert!(matches!(
        VerifiedHeightContext::successor(
            substituted_execution_policy,
            proofs.clone(),
            &artifact,
            &receipt,
            &proofs,
        ),
        Err(AdapterError::ParentContextMismatch)
    ));

    let mut substituted_successor_pops = proofs.clone();
    substituted_successor_pops.swap(0, 1);
    assert!(matches!(
        VerifiedHeightContext::successor(
            successor.clone(),
            substituted_successor_pops,
            &artifact,
            &receipt,
            &proofs,
        ),
        Err(AdapterError::EpochTransitionMismatch)
    ));

    let mut substituted_parent_artifact = artifact.clone();
    substituted_parent_artifact.validator_set_pops.swap(0, 1);
    let substituted_receipt = KuraV2CommitReceipt::for_test(&substituted_parent_artifact);
    assert!(matches!(
        VerifiedHeightContext::successor(
            successor.clone(),
            proofs.clone(),
            &substituted_parent_artifact,
            &substituted_receipt,
            &proofs,
        ),
        Err(AdapterError::ParentContextMismatch)
    ));

    // The same parent decision can acquire a valid CommitQC in another
    // view. Semantic proposal admission accepts it, but the authentication
    // boundary must still verify that alternate certificate under the
    // retained parent roster rather than trusting the leader signature.
    let alternate_round = wire::ConsensusRound {
        view: round.view + 1,
        ..round
    };
    let alternate_preimage = unsigned_vote_preimage(
        alternate_round,
        wire::GlobalPhase::Commit,
        parent_subject,
        execution_commitment(0x21),
    );
    let alternate_parent_qc = wire::QuorumCertificate {
        round: alternate_round,
        proposal_round: alternate_round,
        phase: wire::GlobalPhase::Commit,
        subject: parent_subject,
        execution_commitment: execution_commitment(0x21),
        signers: vec![0, 1, 2],
        aggregate_signature: aggregate_bls_votes(&keys[..3], &alternate_preimage),
    };
    let proposal_round = wire::ConsensusRound {
        context_id: successor.id(),
        height: successor.height,
        view: 0,
    };
    let proposal_subject = subject(0x72);
    let proposal_body = b"parent-auth-body".to_vec();
    let manifest = wire::PayloadManifest::derive(
        &successor,
        proposal_round,
        proposal_subject,
        u64::try_from(proposal_body.len()).expect("fixture body length fits u64"),
        &[proposal_body],
    )
    .expect("valid successor manifest");
    let proposer = successor.leader(0);
    let mut proposal = wire::Proposal {
        round: proposal_round,
        proposer,
        subject: proposal_subject,
        manifest,
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: Some(alternate_parent_qc),
        }),
        signature: Vec::new(),
    };
    proposal.signature = Signature::new(
        keys[usize::try_from(proposer).expect("small proposer index")].private_key(),
        &proposal.signature_preimage(),
    )
    .payload()
    .to_vec();
    let directory = TempDir::new().expect("temporary directory");
    let (mut adapter, startup) = SumeragiV2Adapter::open_with_aggregator(
        directory.path().join("successor-safety.wal"),
        verified_successor.clone(),
        None,
        reducer::Generation::new(2),
        [0x62; 32],
        fingerprints(),
        Box::new(TestAggregator),
        DeferredAdmissionOrdinalSource::new(1),
    )
    .expect("open successor adapter");
    assert!(startup.is_empty());
    let authenticated = adapter
        .authenticate(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Proposal(proposal.clone()),
        ))
        .expect("alternate-view parent CommitQC is cryptographically verified");

    let mut alternate_registry = adapter.registry.clone();
    alternate_registry
        .proposal_to_core(&proposal, &successor)
        .expect("alternate-view parent CommitQC retains the durable parent decision");

    let foreign_parent_subject = subject(0x73);
    let foreign_parent_commitment = execution_commitment(0x73);
    let foreign_preimage = unsigned_vote_preimage(
        alternate_round,
        wire::GlobalPhase::Commit,
        foreign_parent_subject,
        foreign_parent_commitment,
    );
    let foreign_parent_qc = wire::QuorumCertificate {
        round: alternate_round,
        proposal_round: alternate_round,
        phase: wire::GlobalPhase::Commit,
        subject: foreign_parent_subject,
        execution_commitment: foreign_parent_commitment,
        signers: vec![0, 1, 2],
        aggregate_signature: aggregate_bls_votes(&keys[..3], &foreign_preimage),
    };
    let mut retargeted_proposal = proposal.clone();
    let wire::ProposalJustification::ParentCommit(parent) = &mut retargeted_proposal.justification
    else {
        unreachable!("fixture carries a parent certificate")
    };
    parent.certificate = Some(foreign_parent_qc);
    retargeted_proposal.signature = Signature::new(
        keys[usize::try_from(proposer).expect("small proposer index")].private_key(),
        &retargeted_proposal.signature_preimage(),
    )
    .payload()
    .to_vec();
    let retargeted_message = wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::Proposal(retargeted_proposal),
    );
    assert!(matches!(
        adapter.authenticate(retargeted_message.clone()),
        Err(AdapterError::WireValidation(
            wire::ValidationError::InvalidProposalJustification
        ))
    ));
    let registry_before_retargeting = adapter.registry.clone();
    // Exercise the staged conversion defense directly. Production ingress
    // reaches this only after `authenticate`, whose structural check above
    // already rejects the retargeting; the inner conversion must still be
    // fail-closed if a caller violates that private precondition.
    assert!(matches!(
        adapter.receive_verified(retargeted_message),
        Err(AdapterError::ParentContextMismatch)
    ));
    assert_registry_eq(&adapter.registry, &registry_before_retargeting);
    assert!(adapter.ingress_equivocations.is_empty());
    assert!(adapter.ingress_deliveries.is_empty());

    let admitted = adapter
        .receive_authenticated(authenticated)
        .expect("parent CommitQC remains bound to the predecessor during conversion");
    assert!(matches!(
        admitted.effects(),
        [AdapterEffect::FetchBody { manifest: Some(manifest), .. }]
            if manifest.round == proposal.round && manifest.subject == proposal.subject
    ));
    assert!(matches!(
        verify_authenticated_message(
            &successor,
            None,
            &wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(
                proposal.clone(),
            )),
            &proofs,
        ),
        Err(AdapterError::ParentContextMismatch)
    ));

    if let wire::ProposalJustification::ParentCommit(parent) = &mut proposal.justification {
        parent
            .certificate
            .as_mut()
            .expect("alternate parent certificate")
            .aggregate_signature[0] ^= 0x20;
    } else {
        unreachable!("fixture carries a parent certificate")
    }
    proposal.signature = Signature::new(
        keys[usize::try_from(proposer).expect("small proposer index")].private_key(),
        &proposal.signature_preimage(),
    )
    .payload()
    .to_vec();
    assert!(matches!(
        adapter.authenticate(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Proposal(proposal),
        )),
        Err(AdapterError::Cryptography(_))
    ));

    successor
        .parent_commit_qc
        .as_mut()
        .expect("parent QC")
        .aggregate_signature[0] ^= 0x80;
    assert!(matches!(
        VerifiedHeightContext::successor(successor, proofs.clone(), &artifact, &receipt, &proofs,),
        Err(AdapterError::Cryptography(_))
    ));

    let mut different_artifact = artifact.clone();
    different_artifact.commit_qc.aggregate_signature[0] ^= 0x40;
    let wrong_receipt = KuraV2CommitReceipt::for_test(&different_artifact);
    let mut successor = parent_context;
    successor.height = 2;
    successor.parent_commit_qc = Some(parent_qc);
    assert!(matches!(
        VerifiedHeightContext::successor(
            successor,
            proofs.clone(),
            &artifact,
            &wrong_receipt,
            &proofs,
        ),
        Err(AdapterError::ParentContextMismatch)
    ));
}

fn fingerprints() -> AdapterFingerprints {
    AdapterFingerprints {
        node: Hash::new(b"node"),
        build: Hash::new(b"build"),
        config: Hash::new(b"config"),
    }
}

fn subject(byte: u8) -> wire::BlockSubject {
    wire::BlockSubject {
        parent_block_hash: Some(HashOf::from_untyped_unchecked(Hash::new([byte, 0]))),
        block_hash: HashOf::from_untyped_unchecked(Hash::new([byte, 1])),
        payload_hash: Hash::new([byte, 2]),
    }
}

fn execution_commitment(byte: u8) -> wire::ExecutionCommitment {
    wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new([byte, 3]),
        Hash::new([byte, 4]),
        Hash::new([byte, 5]),
        1,
        Hash::new([byte, 6]),
    )
}

#[test]
fn commit_qc_status_reports_exact_frozen_signer_power() {
    let mut context = context();
    context.mode = wire::ConsensusMode::Npos;
    for (index, validator) in context.roster.iter_mut().enumerate() {
        validator.power = u64::try_from(index + 1).expect("fixture power fits u64");
    }
    context.quorum =
        wire::DualQuorum::from_roster(&context.roster).expect("weighted fixture quorum");
    let certificate = wire::QuorumCertificate {
        round: wire::ConsensusRound {
            context_id: context.id(),
            height: context.height,
            view: 2,
        },
        proposal_round: wire::ConsensusRound {
            context_id: context.id(),
            height: context.height,
            view: 2,
        },
        phase: wire::GlobalPhase::Commit,
        subject: subject(0x31),
        execution_commitment: execution_commitment(0x31),
        signers: vec![0, 2, 3],
        aggregate_signature: vec![0xA5; 48],
    };

    let summary = commit_qc_status(&certificate, &context).expect("valid CommitQC summary");

    assert_eq!(summary.certificate, certificate.as_ref());
    assert_eq!(summary.validator_count, 4);
    assert_eq!(summary.signer_count, 3);
    assert_eq!(summary.min_signers, 3);
    assert_eq!(summary.signed_power, 8);
    assert_eq!(summary.total_power, 10);
}

#[test]
fn vote_body_ownership_uses_the_authenticated_proposal_origin() {
    let context = context();
    let proposal_round = wire::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view: 1,
    };
    let finality_round = wire::ConsensusRound {
        view: 3,
        ..proposal_round
    };
    let request = SignRequest::Vote(wire::Vote {
        round: finality_round,
        proposal_round,
        phase: wire::GlobalPhase::Commit,
        subject: subject(0x30),
        execution_commitment: execution_commitment(0x30),
        signer: 0,
        signature: Vec::new(),
    });

    assert_eq!(request.body_round(), Some(proposal_round));
}

#[test]
fn locked_subject_reproposal_and_strict_higher_prepare_are_safe() {
    let context = context();
    let locked_round = wire::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view: 1,
    };
    let locked_subject = subject(0x32);
    let exact_manifest = wire::PayloadManifest::derive(
        &context,
        locked_round,
        locked_subject,
        5,
        &[b"chunk".to_vec()],
    )
    .expect("exact locked manifest");
    let exact = wire::Proposal {
        round: locked_round,
        proposer: context.leader(locked_round.view),
        subject: locked_subject,
        manifest: exact_manifest,
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: None,
        }),
        signature: Vec::new(),
    };
    assert!(proposal_is_safe_for_lock(
        &exact,
        locked_round,
        locked_subject
    ));

    let later_round = wire::ConsensusRound {
        view: locked_round.view + 1,
        ..locked_round
    };
    let later = wire::Proposal {
        round: later_round,
        proposer: context.leader(later_round.view),
        manifest: wire::PayloadManifest::derive(
            &context,
            later_round,
            locked_subject,
            5,
            &[b"chunk".to_vec()],
        )
        .expect("later same-subject manifest"),
        ..exact
    };
    assert!(proposal_is_safe_for_lock(
        &later,
        locked_round,
        locked_subject
    ));

    let prepared_subject = subject(0x33);
    let prepared_round = wire::ConsensusRound {
        view: locked_round.view + 1,
        ..locked_round
    };
    let proposal_round = wire::ConsensusRound {
        view: prepared_round.view + 1,
        ..prepared_round
    };
    let highest_prepare = wire::QuorumCertificate {
        round: prepared_round,
        proposal_round: prepared_round,
        phase: wire::GlobalPhase::Prepare,
        subject: prepared_subject,
        execution_commitment: execution_commitment(0x33),
        signers: vec![0, 1, 2],
        aggregate_signature: vec![0x33; 48],
    };
    let prepared_proposal = wire::Proposal {
        round: proposal_round,
        proposer: context.leader(proposal_round.view),
        subject: prepared_subject,
        manifest: wire::PayloadManifest::derive(
            &context,
            proposal_round,
            prepared_subject,
            5,
            &[b"chunk".to_vec()],
        )
        .expect("prepared-subject manifest"),
        justification: wire::ProposalJustification::Timeout(wire::TimeoutJustification {
            timeout_certificate: wire::TimeoutCertificate {
                round: prepared_round,
                groups: vec![wire::TimeoutVoteGroup {
                    highest_prepare_qc: Some(highest_prepare.clone()),
                    signers: vec![0, 1, 2],
                    aggregate_signature: vec![0x34; 48],
                }],
            },
            highest_prepare_qc: Some(highest_prepare),
        }),
        signature: vec![0x35; 48],
    };
    assert!(proposal_is_safe_for_lock(
        &prepared_proposal,
        locked_round,
        locked_subject
    ));
    let mut registry = WireRegistry::new(&context).expect("wire registry");
    registry
        .justification_to_core(&prepared_proposal.justification, &context)
        .expect("matching strict-higher PrepareQC authorizes the proposal subject");

    let mut missing_repeated_high = prepared_proposal.clone();
    let wire::ProposalJustification::Timeout(timeout) = &mut missing_repeated_high.justification
    else {
        unreachable!("prepared fixture carries a timeout")
    };
    timeout.highest_prepare_qc = None;
    assert!(
        !proposal_is_safe_for_lock(&missing_repeated_high, locked_round, locked_subject),
        "safe-value admission must reject a TC-selected high omitted by the proposal"
    );
    let mut missing_registry = WireRegistry::new(&context).expect("wire registry");
    assert!(matches!(
        missing_registry.justification_to_core(&missing_repeated_high.justification, &context),
        Err(AdapterError::InvalidProposalJustification)
    ));
    assert!(
        missing_registry.subjects.is_empty()
            && missing_registry.execution_commitments.is_empty()
            && missing_registry.certificates.is_empty(),
        "the omitted repeated-QC gate must reject before registry mutation"
    );

    let mut invented_repeated_high = prepared_proposal.clone();
    let wire::ProposalJustification::Timeout(timeout) = &mut invented_repeated_high.justification
    else {
        unreachable!("prepared fixture carries a timeout")
    };
    timeout.timeout_certificate.groups[0].highest_prepare_qc = None;
    assert!(
        !proposal_is_safe_for_lock(&invented_repeated_high, locked_round, locked_subject),
        "safe-value admission must reject a repeated high absent from the TC"
    );
    let mut invented_registry = WireRegistry::new(&context).expect("wire registry");
    assert!(matches!(
        invented_registry.justification_to_core(&invented_repeated_high.justification, &context),
        Err(AdapterError::InvalidProposalJustification)
    ));
    assert!(
        invented_registry.subjects.is_empty()
            && invented_registry.execution_commitments.is_empty()
            && invented_registry.certificates.is_empty(),
        "the invented repeated-QC gate must reject before registry mutation"
    );

    let mut alternate_evidence = prepared_proposal.clone();
    let wire::ProposalJustification::Timeout(timeout) = &mut alternate_evidence.justification
    else {
        unreachable!("prepared fixture carries a timeout")
    };
    let tc_selected = timeout
        .timeout_certificate
        .highest_prepare_qc()
        .expect("prepared fixture TC carries a high QC")
        .clone();
    let repeated = timeout
        .highest_prepare_qc
        .as_mut()
        .expect("prepared fixture repeats the high QC");
    repeated.signers = vec![0, 1, 3];
    repeated.aggregate_signature = vec![0x36; 48];
    assert_eq!(repeated.as_ref(), tc_selected.as_ref());
    assert_ne!(repeated, &tc_selected);
    assert!(
        !proposal_is_safe_for_lock(&alternate_evidence, locked_round, locked_subject),
        "safe-value admission must reject same-reference alternate evidence"
    );
    let mut alternate_registry = WireRegistry::new(&context).expect("wire registry");
    assert!(matches!(
        alternate_registry.justification_to_core(&alternate_evidence.justification, &context),
        Err(AdapterError::InvalidProposalJustification)
    ));
    assert!(
        alternate_registry.subjects.is_empty()
            && alternate_registry.execution_commitments.is_empty()
            && alternate_registry.certificates.is_empty(),
        "the exact repeated-QC gate must reject before registry mutation"
    );

    let mut equal_rank = prepared_proposal.clone();
    let wire::ProposalJustification::Timeout(timeout) = &mut equal_rank.justification else {
        unreachable!("prepared fixture carries a timeout")
    };
    let selected = timeout
        .highest_prepare_qc
        .as_mut()
        .expect("prepared fixture carries a high QC");
    selected.round = locked_round;
    selected.proposal_round = locked_round;
    timeout.timeout_certificate.groups[0].highest_prepare_qc = Some(selected.clone());
    assert!(
        !proposal_is_safe_for_lock(&equal_rank, locked_round, locked_subject),
        "an equal-rank PrepareQC cannot release a different lock subject"
    );
}

fn proposal(
    context: &wire::HeightContext,
    proposer: wire::ValidatorIndex,
    subject: wire::BlockSubject,
) -> wire::ConsensusMessageV2 {
    let round = wire::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view: 0,
    };
    let manifest = wire::PayloadManifest::derive(context, round, subject, 5, &[b"chunk".to_vec()])
        .expect("valid fixture manifest");
    wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(wire::Proposal {
        round,
        proposer,
        subject,
        manifest,
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: None,
        }),
        signature: vec![0x91],
    }))
}

fn proposal_payload(
    context: &wire::HeightContext,
    proposer: wire::ValidatorIndex,
    subject: wire::BlockSubject,
) -> wire::Proposal {
    let wire::ConsensusMessageV2Payload::Proposal(proposal) =
        proposal(context, proposer, subject).payload
    else {
        unreachable!("proposal helper returns a proposal")
    };
    proposal
}

fn receive_proposal_fetch(
    adapter: &mut SumeragiV2Adapter,
    message: wire::ConsensusMessageV2,
) -> (reducer::EventTag, wire::PayloadManifest) {
    let effects = adapter
        .receive_verified(message)
        .expect("accept proposal")
        .into_effects();
    match effects.as_slice() {
        [
            AdapterEffect::FetchBody {
                tag,
                manifest: Some(manifest),
                ..
            },
        ] => (*tag, manifest.clone()),
        effects => panic!("unexpected proposal effects: {effects:?}"),
    }
}

fn authenticated_wire_identity(payload: wire::ConsensusMessageV2Payload) -> Arc<[u8]> {
    Arc::from(wire::ConsensusMessageV2::new(payload).encode())
}

#[cfg(feature = "bls")]
fn aggregate_bls_votes(keys: &[KeyPair], preimage: &[u8]) -> Vec<u8> {
    let signatures = keys
        .iter()
        .map(|key| {
            Signature::new(key.private_key(), preimage)
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    let signature_refs = signatures.iter().map(Vec::as_slice).collect::<Vec<_>>();
    iroha_crypto::bls_normal_aggregate_signatures(&signature_refs)
        .expect("aggregate BLS fixture signatures")
}

#[cfg(feature = "bls")]
fn unsigned_vote_preimage(
    round: wire::ConsensusRound,
    phase: wire::GlobalPhase,
    subject: wire::BlockSubject,
    execution_commitment: wire::ExecutionCommitment,
) -> Vec<u8> {
    wire::Vote {
        round,
        proposal_round: round,
        phase,
        subject,
        execution_commitment,
        signer: 0,
        signature: Vec::new(),
    }
    .signature_preimage()
}

fn durable_body_receipt(
    adapter: &SumeragiV2Adapter,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
) -> DurableBodyReceipt {
    let manifest = adapter
        .registry
        .manifests
        .values()
        .find(|manifest| manifest.round == round && manifest.subject == subject)
        .expect("registered proposal manifest");
    DurableBodyReceipt::for_test(
        adapter.wire_context.id(),
        round,
        subject,
        HashOf::new(manifest),
    )
}

fn validated_receipts_for_manifest(
    context: &wire::HeightContext,
    manifest: &wire::PayloadManifest,
) -> (DurableBodyReceipt, ValidatedBodyReceipt) {
    let durable = DurableBodyReceipt::for_test(
        context.id(),
        manifest.round,
        manifest.subject,
        HashOf::new(manifest),
    );
    let validated = ValidatedBodyReceipt::for_test(durable.clone());
    (durable, validated)
}

fn test_quorum_certificate(
    round: wire::ConsensusRound,
    phase: wire::GlobalPhase,
    subject: wire::BlockSubject,
    execution_commitment: wire::ExecutionCommitment,
    signers: Vec<wire::ValidatorIndex>,
    aggregate_signature: Vec<u8>,
) -> wire::QuorumCertificate {
    wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase,
        subject,
        execution_commitment,
        signers,
        aggregate_signature,
    }
}

fn marked_quorum_certificate(
    round: wire::ConsensusRound,
    phase: wire::GlobalPhase,
    marker: u8,
) -> wire::QuorumCertificate {
    test_quorum_certificate(
        round,
        phase,
        subject(marker),
        execution_commitment(marker),
        vec![0, 1, 2],
        vec![marker; 96],
    )
}

fn decision_fixture(
    adapter: &SumeragiV2Adapter,
    decided_subject: wire::BlockSubject,
    signature_marker: u8,
) -> (
    wire::PayloadManifest,
    DurableBodyReceipt,
    ValidatedBodyReceipt,
    wire::QuorumCertificate,
) {
    let leader = adapter.wire_context.leader(0);
    let manifest = proposal_payload(&adapter.wire_context, leader, decided_subject).manifest;
    let (durable, validated) = validated_receipts_for_manifest(&adapter.wire_context, &manifest);
    let decision = test_quorum_certificate(
        manifest.round,
        wire::GlobalPhase::Commit,
        decided_subject,
        validated.execution_commitment(),
        vec![0, 1, 2],
        vec![signature_marker; 96],
    );
    (manifest, durable, validated, decision)
}

fn stage_decision_persistence(
    adapter: &mut SumeragiV2Adapter,
    decision: &wire::QuorumCertificate,
) -> (reducer::EventTag, reducer::StepOutcome) {
    let context = adapter.wire_context.clone();
    let certificate = adapter
        .registry
        .qc_to_core(decision, &context)
        .expect("convert exact Decision certificate");
    let tag = adapter.current_tag();
    let pending = adapter
        .reducer
        .step(reducer::Event::QuorumCertificateReceived { tag, certificate })
        .expect("stage Decision WAL persistence");
    assert!(matches!(
        pending.effects(),
        [reducer::Effect::Persist { .. }]
    ));
    (tag, pending)
}

fn exact_decision_apply_tag(
    outcome: &AdapterOutcome,
    subject: wire::BlockSubject,
    decision: &wire::QuorumCertificate,
) -> reducer::EventTag {
    match outcome.effects() {
        [
            AdapterEffect::Apply {
                tag,
                subject: applied_subject,
                certificate,
            },
        ] if *applied_subject == subject && certificate == decision => *tag,
        effects => panic!("unexpected exact Decision application effects: {effects:?}"),
    }
}

fn install_decision(adapter: &mut SumeragiV2Adapter, decision: &wire::QuorumCertificate) {
    let outcome = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
                decision.clone(),
            )),
        ))
        .expect("install the exact durable Decision");
    assert!(matches!(
        outcome.effects(),
        [AdapterEffect::FetchBody { .. }]
    ));
    assert!(adapter.serviced_candidates_decision_reclaimed);
}

fn persist_proposal_intent(adapter: &mut SumeragiV2Adapter, subject: wire::BlockSubject) {
    let leader = adapter.wire_context.leader(0);
    let proposal = proposal_payload(&adapter.wire_context, leader, subject);
    let (durable, validated) =
        validated_receipts_for_manifest(&adapter.wire_context, &proposal.manifest);
    let outcome = adapter
        .local_proposal_ready(
            adapter.current_tag(),
            proposal.manifest,
            &durable,
            &validated,
        )
        .expect("persist proposal intent");
    assert!(matches!(
        outcome.effects(),
        [AdapterEffect::Sign {
            request: SignRequest::Proposal(_),
            ..
        }]
    ));
}

fn deferred_timeout_input(
    tag: reducer::EventTag,
    admission_ordinal: u128,
    priority: DeferredPriority,
    eligible_skips: u64,
) -> DeferredInput {
    deferred_timeout_input_with_capability(
        tag,
        DeferredAdmissionCapability::for_test(admission_ordinal),
        priority,
        eligible_skips,
    )
}

fn deferred_timeout_input_with_capability(
    tag: reducer::EventTag,
    admission_capability: DeferredAdmissionCapability,
    priority: DeferredPriority,
    eligible_skips: u64,
) -> DeferredInput {
    DeferredInput {
        admission_ordinal: admission_capability.ordinal,
        admission_capability,
        event: reducer::Event::TimeoutElapsed { tag },
        completion_evidence: None,
        retag_authenticated_ingress: false,
        priority,
        protected_progress: false,
        admission: None,
        authenticated_wire_identity: None,
        admitted_at: Instant::now(),
        eligible_skips,
    }
}

fn saturate_normal_deferred_inputs(adapter: &mut SumeragiV2Adapter) {
    let filler = adapter
        .deferred_inputs
        .front()
        .expect("normal deferred fixture")
        .clone();
    assert_eq!(filler.priority, DeferredPriority::Normal);
    let mut saturated_inputs = VecDeque::from([filler.clone()]);
    for _ in 1..MAX_DEFERRED_INPUTS {
        let admission_capability = adapter
            .deferred_admission_ordinals
            .mint(filler.admission_capability.origin)
            .expect("each saturated fixture owns a distinct adapter admission");
        let mut distinct_filler = filler.clone();
        distinct_filler.admission_ordinal = admission_capability.ordinal;
        distinct_filler.admission_capability = admission_capability;
        saturated_inputs.push_back(distinct_filler);
    }
    adapter.deferred_inputs = saturated_inputs;
}

fn deferred_admission_ordinals() -> DeferredAdmissionOrdinalSource {
    DeferredAdmissionOrdinalSource::new(1)
}

struct ProcessOnlyProducerReplacement {
    address: ProducerContinuationAddress,
    incumbent: ProducerContinuationRecord,
    candidate: (ServicedCandidateKey, wire::View, ServicedCandidatePolicy),
    reservation: ProducerReservationToken,
}

fn reserve_process_only_producer_replacement(
    adapter: &mut SumeragiV2Adapter,
    marker: u8,
) -> ProcessOnlyProducerReplacement {
    let event = reducer::Event::TimeoutElapsed {
        tag: adapter.current_tag(),
    };
    let candidate = adapter
        .serviced_candidate(&event, DeferredPriority::Completion, None, None)
        .expect("timeout has a producer stage");
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"process-only predecessor"), 1)
        .expect("bind process-only predecessor");
    let reservation = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("reserve process-only predecessor")
        .expect("tracked predecessor reserves");
    let handoff = adapter
        .record_serviced_candidate(Some(candidate), false, false, Some(reservation))
        .expect("drain process-only predecessor")
        .expect("drained predecessor retains its exact reservation");
    let address = handoff.address();
    adapter
        .acknowledge_producer_handoff(
            handoff,
            ProducerContinuationHandoffEvidence::VolatileTerminal,
        )
        .expect("terminalize process-only predecessor");
    let incumbent = adapter.producer_continuations[&address].clone();
    assert_eq!(incumbent.status(), ProducerContinuationStatus::Terminal);
    assert!(
        !adapter
            .durable_producer_continuations
            .contains_key(&address),
        "volatile predecessor must not have restart-stable state"
    );

    let replacement_key = ServicedCandidateKey::new(
        adapter.wire_context.id(),
        adapter.wire_context.height,
        adapter.fingerprints.node.into(),
        adapter.wire_context.leader(1),
        1,
        Some([marker; 32]),
        0,
        ROUTE_NEUTRAL_SERVICED_CANDIDATE_CLASS,
        DeferredEventKind::TimeoutElapsed.code(),
        [marker; 32],
    );
    let candidate = (replacement_key, 1, ServicedCandidatePolicy::Suppress);
    adapter.clear_selected_producer_lifecycle();
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"newer replacement"), 2)
        .expect("bind newer replacement");
    let reservation = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("replace process-only terminal")
        .expect("tracked replacement reserves");
    assert_eq!(reservation.address, address);
    let ProducerReservationChange::ReplacedTerminal {
        process_previous,
        durable_previous,
    } = &reservation.change
    else {
        panic!("newer lifecycle must replace the process-only terminal");
    };
    assert_eq!(process_previous, &incumbent);
    assert!(
        durable_previous.is_none(),
        "replacement must retain the absence of durable predecessor state"
    );

    ProcessOnlyProducerReplacement {
        address,
        incumbent,
        candidate,
        reservation,
    }
}

fn assert_process_only_predecessor_absent_after_restart(directory: &TempDir) {
    let (restarted, startup) = open_test(directory).expect("restart adapter");
    assert!(startup.is_empty());
    assert!(
        restarted.producer_continuations.is_empty()
            && restarted.durable_producer_continuations.is_empty()
            && restarted.restored_dormant_producer_continuations.is_empty(),
        "a process-only predecessor must not be synthesized during restart"
    );
}

fn open_test(directory: &TempDir) -> Result<(SumeragiV2Adapter, Vec<AdapterEffect>), AdapterError> {
    SumeragiV2Adapter::open_with_aggregator(
        directory.path().join("safety.wal"),
        verified_genesis(context()),
        Some(0),
        reducer::Generation::new(1),
        [0x11; 32],
        fingerprints(),
        Box::new(TestAggregator),
        deferred_admission_ordinals(),
    )
}

fn open_test_adapter(directory: &TempDir) -> SumeragiV2Adapter {
    let (adapter, startup) = open_test(directory).expect("open adapter");
    assert!(startup.is_empty());
    adapter
}

fn reopen_test(
    directory: &TempDir,
) -> Result<(SumeragiV2Adapter, Vec<AdapterEffect>), AdapterError> {
    reopen_test_with_context(directory, context())
}

fn reopen_test_with_context(
    directory: &TempDir,
    context: wire::HeightContext,
) -> Result<(SumeragiV2Adapter, Vec<AdapterEffect>), AdapterError> {
    SumeragiV2Adapter::open_with_aggregator(
        directory.path().join("safety.wal"),
        verified_genesis(context),
        Some(0),
        reducer::Generation::new(2),
        [0x11; 32],
        fingerprints(),
        Box::new(TestAggregator),
        deferred_admission_ordinals(),
    )
}

fn open_test_with_capacity_geometry(
    directory: &TempDir,
    capacity_geometry: ServicedCandidateCapacityGeometry,
) -> Result<(SumeragiV2Adapter, Vec<AdapterEffect>), AdapterError> {
    SumeragiV2Adapter::open_with_aggregator_and_publication_with_capacity(
        directory.path().join("capacity-safety.wal"),
        verified_genesis(context()),
        Some(0),
        reducer::Generation::new(1),
        [0x12; 32],
        fingerprints(),
        Box::new(TestAggregator),
        true,
        capacity_geometry,
        deferred_admission_ordinals(),
    )
}

fn assert_registry_eq(actual: &WireRegistry, expected: &WireRegistry) {
    assert_eq!(actual.wire_context, expected.wire_context);
    assert_eq!(actual.context_id, expected.context_id);
    assert_eq!(actual.peers, expected.peers);
    assert_eq!(actual.validators, expected.validators);
    assert_eq!(actual.subjects, expected.subjects);
    assert_eq!(actual.manifests, expected.manifests);
    assert_eq!(actual.execution_commitments, expected.execution_commitments);
    assert_eq!(actual.certificates, expected.certificates);
    assert_eq!(actual.proposals, expected.proposals);
}

fn open_test_as_leader(
    directory: &TempDir,
) -> Result<(SumeragiV2Adapter, Vec<AdapterEffect>), AdapterError> {
    let context = context();
    let leader = context.leader(0);
    SumeragiV2Adapter::open_with_aggregator(
        directory.path().join("leader-safety.wal"),
        verified_genesis(context),
        Some(leader),
        reducer::Generation::new(1),
        [0x22; 32],
        fingerprints(),
        Box::new(TestAggregator),
        deferred_admission_ordinals(),
    )
}

fn open_leader_test_adapter(directory: &TempDir) -> SumeragiV2Adapter {
    let (adapter, startup) = open_test_as_leader(directory).expect("open leader adapter");
    assert!(startup.is_empty());
    adapter
}

fn reopen_leader_test(
    directory: &TempDir,
) -> Result<(SumeragiV2Adapter, Vec<AdapterEffect>), AdapterError> {
    let context = context();
    let leader = context.leader(0);
    SumeragiV2Adapter::open_with_aggregator(
        directory.path().join("leader-safety.wal"),
        verified_genesis(context),
        Some(leader),
        reducer::Generation::new(2),
        [0x22; 32],
        fingerprints(),
        Box::new(TestAggregator),
        deferred_admission_ordinals(),
    )
}

fn unowned_body_event(adapter: &SumeragiV2Adapter, marker: u8) -> reducer::Event {
    reducer::Event::BodyAvailable {
        tag: adapter.current_tag(),
        round: reducer::Round::new(adapter.wire_context.height, adapter.current_tag().view()),
        subject: reducer::Subject::repeat(marker),
    }
}

fn durably_retire_unowned_body_event(adapter: &mut SumeragiV2Adapter, marker: u8) {
    let event = unowned_body_event(adapter, marker);
    assert!(
        adapter
            .enqueue_deferred(event, false, DeferredPriority::Completion, None, None, None,)
            .expect("retain the terminal candidate under exact deferred ownership")
            .is_some()
    );
    assert!(
        adapter
            .drain_deferred()
            .expect("durably retire the terminal candidate")
            .is_empty()
    );
}

#[test]
fn direct_internal_discard_tombstones_a_b_a_and_survives_restart() {
    let directory = TempDir::new().expect("temporary directory");
    let a_marker = 0x31;
    let b_marker = 0x32;
    {
        let mut adapter = open_test_adapter(&directory);
        let initial = adapter.serviced_candidate_count_for_test();
        let a = unowned_body_event(&adapter, a_marker);
        let b = unowned_body_event(&adapter, b_marker);
        assert_ne!(a, b);
        assert_ne!(
            adapter
                .step(a.clone())
                .expect("service candidate A")
                .disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
        );
        assert_ne!(
            adapter
                .step(b)
                .expect("service equal-rank replacement B")
                .disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
        );
        assert_eq!(adapter.serviced_candidate_count_for_test(), initial + 2);
        assert_eq!(adapter.durable_serviced_candidates.len(), initial + 2);
        assert_eq!(
            adapter
                .step(a)
                .expect("coalesce resurrected candidate A")
                .disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
        );
        assert_eq!(adapter.serviced_candidate_count_for_test(), initial + 2);
    }

    let context = context();
    let (mut restarted, startup) =
        reopen_test_with_context(&directory, context.clone()).expect("restart adapter");
    assert!(startup.is_empty());
    let retained = restarted.serviced_candidate_count_for_test();
    assert_eq!(
        retained, 2,
        "direct and deferred internal NoMatchingWork discards are restart-stable"
    );
    let restarted_a = unowned_body_event(&restarted, a_marker);
    assert_eq!(
        restarted
            .step(restarted_a)
            .expect("coalesce A after process generation changes")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );
    assert_eq!(restarted.serviced_candidate_count_for_test(), retained);
}

#[test]
fn nonquorum_vote_retransmission_rebuilds_volatile_pool_after_restart() {
    let directory = TempDir::new().expect("temporary directory");
    let context = context();
    let round = wire::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view: 0,
    };
    let vote = wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(wire::Vote {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject: subject(0x35),
        execution_commitment: execution_commitment(0x35),
        signer: 1,
        signature: vec![0x35],
    }));
    let replacement =
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(wire::Vote {
            round,
            proposal_round: round,
            phase: wire::GlobalPhase::Prepare,
            subject: subject(0x35),
            execution_commitment: execution_commitment(0x35),
            signer: 2,
            signature: vec![0x36],
        }));
    {
        let mut adapter = open_test_adapter(&directory);
        assert_eq!(
            adapter
                .receive_authenticated(AuthenticatedConsensusMessage::for_test(vote.clone()))
                .expect("admit one nonquorum Prepare vote")
                .disposition(),
            reducer::StepDisposition::Applied
        );
        assert_eq!(adapter.serviced_candidate_count_for_test(), 1);
        assert!(
            adapter.durable_serviced_candidates.is_empty(),
            "a volatile quorum contribution is process-local, never a restart tombstone"
        );
        let first_key = IngressSemanticKey::Vote {
            round,
            phase: wire::GlobalPhase::Prepare,
            signer: 1,
        };
        adapter.ingress_deliveries.remove(&first_key);
        adapter.ingress_equivocations.remove(&first_key);
        assert_eq!(
            adapter
                .receive_authenticated(AuthenticatedConsensusMessage::for_test(replacement,))
                .expect("service equal-rank candidate B")
                .disposition(),
            reducer::StepDisposition::Applied
        );
        assert_eq!(adapter.serviced_candidate_count_for_test(), 2);
        let replacement_key = IngressSemanticKey::Vote {
            round,
            phase: wire::GlobalPhase::Prepare,
            signer: 2,
        };
        adapter.ingress_deliveries.remove(&replacement_key);
        adapter.ingress_equivocations.remove(&replacement_key);
        assert_eq!(
            adapter
                .receive_authenticated(AuthenticatedConsensusMessage::for_test(vote.clone()))
                .expect("coalesce candidate A after equal-rank replacement B")
                .disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate),
            "same-generation A -> B -> A service must not resurrect A"
        );
        assert_eq!(adapter.serviced_candidate_count_for_test(), 2);
        assert!(
            adapter
                .status()
                .expect("one-vote status")
                .liveness
                .prepare_quorums
                .iter()
                .any(|quorum| quorum.round == round && quorum.signer_count == 2)
        );
    }

    let (mut restarted, startup) =
        reopen_test_with_context(&directory, context).expect("restart adapter");
    assert!(startup.is_empty());
    assert_eq!(restarted.serviced_candidate_count_for_test(), 0);
    assert!(
        restarted
            .status()
            .expect("empty post-restart pool")
            .liveness
            .prepare_quorums
            .is_empty()
    );
    assert_eq!(
        restarted
            .receive_authenticated(AuthenticatedConsensusMessage::for_test(vote))
            .expect("retransmission reconstructs the lost vote owner")
            .disposition(),
        reducer::StepDisposition::Applied
    );
    assert!(
        restarted
            .status()
            .expect("rebuilt vote pool")
            .liveness
            .prepare_quorums
            .iter()
            .any(|quorum| quorum.round == round && quorum.signer_count == 1)
    );
}

#[test]
fn deferred_discard_tombstones_before_owner_release_and_restart() {
    let directory = TempDir::new().expect("temporary directory");
    let marker = 0x33;
    {
        let mut adapter = open_test_adapter(&directory);
        let initial = adapter.serviced_candidate_count_for_test();
        let discarded = unowned_body_event(&adapter, marker);
        assert!(
            adapter
                .enqueue_deferred(
                    discarded.clone(),
                    false,
                    DeferredPriority::Completion,
                    None,
                    None,
                    None,
                )
                .expect("retain the candidate under deferred ownership")
                .is_some()
        );
        assert_eq!(adapter.deferred_completions.len(), 1);

        let effects = adapter
            .drain_deferred()
            .expect("service the nondispatchable candidate exactly once");
        assert!(effects.is_empty());
        assert!(adapter.deferred_completions.is_empty());
        assert_eq!(
            adapter.serviced_candidate_count_for_test(),
            initial + 1,
            "the terminal discard must be durable before the deferred owner is released"
        );
        assert_eq!(
            adapter
                .step(discarded)
                .expect("coalesce retransmission after deferred drain")
                .disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
        );
        assert_eq!(adapter.serviced_candidate_count_for_test(), initial + 1);
    }

    let context = context();
    let (mut restarted, startup) =
        reopen_test_with_context(&directory, context).expect("restart adapter");
    assert!(startup.is_empty());
    let retained = restarted.serviced_candidate_count_for_test();
    let retransmitted = unowned_body_event(&restarted, marker);
    assert_eq!(
        restarted
            .step(retransmitted)
            .expect("coalesce retransmission after same-height restart")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );
    assert_eq!(restarted.serviced_candidate_count_for_test(), retained);
}

#[test]
fn serviced_candidate_write_failure_is_fail_closed_and_retains_deferred_owner() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    durably_retire_unowned_body_event(&mut adapter, 0x40);
    let event = unowned_body_event(&adapter, 0x41);
    assert!(
        adapter
            .enqueue_deferred(event, false, DeferredPriority::Completion, None, None, None,)
            .expect("retain candidate in deferred ownership")
            .is_some()
    );
    let path = adapter
        .serviced_candidate_store_path_for_test()
        .to_path_buf();
    std::fs::remove_file(&path).expect("remove published snapshot");
    std::fs::create_dir(&path).expect("replace snapshot target with a directory");
    let retained = adapter.deferred_completions.len();
    assert!(matches!(
        adapter.drain_deferred(),
        Err(AdapterError::ServicedCandidateStore(_))
    ));
    assert!(adapter.fail_closed);
    assert_eq!(
        adapter.deferred_completions.len(),
        retained,
        "failed publication retains the selected owner before fail-stop"
    );
}

#[test]
fn restored_producer_reuses_runtime_key_and_ordinal_and_does_not_resurrect() {
    let directory = TempDir::new().expect("temporary directory");
    let causal_key;
    {
        let (adapter, startup) = open_test(&directory).expect("open adapter");
        let started_at = Instant::now();
        let lifecycle_ordinals =
            super::super::v2_runtime::RuntimeLifecycleOrdinalSource::after_high_watermark(0);
        let (mut runtime, startup) =
            super::super::v2_runtime::SerializedV2Runtime::new_with_lifecycle_ordinals(
                adapter,
                startup,
                started_at,
                Duration::from_secs(4),
                super::super::v2_runtime::RuntimeQueueConfig::new(6, 2, 1),
                lifecycle_ordinals,
            )
            .expect("construct the original serialized runtime");
        assert!(startup.is_empty());
        runtime
            .arm_live_clocks(started_at)
            .expect("arm the original runtime");
        let owner = runtime
            .frozen_timeout_owner_for_test(started_at + Duration::from_secs(4))
            .expect("freeze the deterministic original timeout owner");
        causal_key = owner.causal_origin().lifecycle_key;
        assert_eq!(owner.lifecycle_ordinal(), 1);
        let mut adapter = runtime.into_driver();
        let event = reducer::Event::TimeoutElapsed {
            tag: adapter.current_tag(),
        };
        let candidate = adapter
            .serviced_candidate(&event, DeferredPriority::Completion, None, None)
            .expect("timeout has a producer stage");
        adapter
            .bind_selected_producer_lifecycle(causal_key, owner.lifecycle_ordinal())
            .expect("bind selected source");
        let reservation = adapter
            .reserve_selected_producer_continuation(Some(candidate))
            .expect("reserve before source retirement")
            .expect("tracked candidate reserves an address");
        let address = reservation.address;
        assert_eq!(
            adapter.producer_continuations[&address].status(),
            ProducerContinuationStatus::Reserved
        );
        assert_eq!(
            adapter.durable_producer_continuations.get(&address),
            adapter.producer_continuations.get(&address),
            "reservation is synchronized before its source can retire"
        );
    }

    let (restarted, startup) = reopen_test(&directory).expect("restart adapter");
    assert!(startup.is_empty());
    let restored = restarted
        .producer_continuations
        .values()
        .next()
        .expect("active producer metadata reopens");
    assert_eq!(restored.status(), ProducerContinuationStatus::Reserved);
    assert_eq!(restored.identity().admission_ordinal(), 1);
    let restored_address = restored.identity().address();
    assert_eq!(restored_address.lifecycle_slot(), 1);
    assert_eq!(
        restarted.restored_producer_continuation_ordinal_high_watermark(),
        Some(1)
    );
    assert!(
        restarted
            .restored_dormant_producer_continuations
            .contains(&restored_address)
    );
    assert!(
        restarted
            .dormant_local_fifo_reservations()
            .expect("validate restored timeout metadata")
            .is_empty(),
        "a restart-dormant timeout remains a non-FIFO clock root"
    );

    let lifecycle_ordinals =
        super::super::v2_runtime::RuntimeLifecycleOrdinalSource::after_high_watermark(1);
    let started_at = Instant::now();
    let (mut runtime, startup) =
        super::super::v2_runtime::SerializedV2Runtime::new_with_lifecycle_ordinals(
            restarted,
            startup,
            started_at,
            Duration::from_secs(4),
            super::super::v2_runtime::RuntimeQueueConfig::new(6, 2, 1),
            lifecycle_ordinals,
        )
        .expect("construct the restarted serialized runtime");
    assert!(startup.is_empty());
    assert_eq!(
        runtime.remaining_completion_capacity(),
        6,
        "the non-FIFO timeout root cannot consume completion capacity"
    );
    runtime
        .arm_live_clocks(started_at)
        .expect("arm the restarted runtime");
    let step = runtime
        .step(started_at + Duration::from_secs(4))
        .expect("replayed timeout reuses and crosses the exact runtime handoff");
    let super::super::v2_runtime::RuntimeStep::Advanced(effects) = step else {
        panic!("the exact replayed timeout must advance");
    };
    assert!(!effects.is_empty(), "timeout retains a concrete successor");
    let scheduler = runtime
        .take_last_scheduler_ownership()
        .expect("timeout publishes exact scheduler ownership");
    assert_eq!(
        scheduler.selected,
        super::super::v2_runtime::RuntimeSelectedOwnerKind::Timeout
    );
    let effect_ownership = runtime
        .take_effect_ownership(effects.len())
        .expect("take the concrete successor ownership");
    assert!(
        effect_ownership
            .iter()
            .all(|ownership| ownership.owner().lifecycle_ordinal() == 1),
        "every concrete successor retains the original owner 1"
    );
    let retained = runtime
        .driver()
        .producer_continuations
        .get(&restored_address)
        .expect("runtime acknowledgement retains its process-local terminal");
    assert_eq!(
        retained.identity().admission_ordinal(),
        1,
        "restart cannot replace the immutable first-admission ordinal"
    );
    assert_eq!(
        retained.identity().causal_lifecycle_key(),
        effect_ownership[0].owner().causal_origin().lifecycle_key
    );
    assert_eq!(
        retained.identity().causal_lifecycle_key(),
        causal_key,
        "the exact retry retains its persisted causal identity"
    );
    assert_eq!(retained.status(), ProducerContinuationStatus::Terminal);
    assert!(
        !runtime
            .driver()
            .durable_producer_continuations
            .contains_key(&restored_address),
        "a concrete volatile successor removes the dormant restart record"
    );
    assert!(
        !runtime
            .driver()
            .restored_dormant_producer_continuations
            .contains(&restored_address)
    );

    drop(runtime.into_driver());
    let (restarted_again, startup) = SumeragiV2Adapter::open_with_aggregator(
        directory.path().join("safety.wal"),
        verified_genesis(context()),
        Some(0),
        reducer::Generation::new(3),
        [0x11; 32],
        fingerprints(),
        Box::new(TestAggregator),
        deferred_admission_ordinals(),
    )
    .expect("restart after the runtime handoff");
    assert!(
        matches!(
            startup.as_slice(),
            [AdapterEffect::Sign {
                request: SignRequest::TimeoutVote(_),
                ..
            }]
        ),
        "restart reconstructs the durable exact successor instead of the drained timeout stage"
    );
    assert!(
        restarted_again.producer_continuations.is_empty()
            && restarted_again.durable_producer_continuations.is_empty()
            && restarted_again
                .restored_dormant_producer_continuations
                .is_empty(),
        "the drained logical request cannot be recreated at its old stage"
    );
}

#[test]
fn live_producer_owner_cannot_replace_immutable_identity() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let event = reducer::Event::TimeoutElapsed {
        tag: adapter.current_tag(),
    };
    let candidate = adapter
        .serviced_candidate(&event, DeferredPriority::Completion, None, None)
        .expect("timeout has a producer stage");
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"live producer owner"), 1)
        .expect("bind first live owner");
    let reservation = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("reserve first live owner")
        .expect("tracked source reserves an address");
    let address = reservation.address;
    let original = adapter.producer_continuations[&address].clone();
    assert!(
        adapter.restored_dormant_producer_continuations.is_empty(),
        "same-process reservations are never restart-dormant"
    );

    adapter.clear_selected_producer_lifecycle();
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"forged equal-rank owner"), 1)
        .expect("bind a distinct equal-rank owner");
    assert!(matches!(
        adapter.reserve_selected_producer_continuation(Some(candidate)),
        Err(AdapterError::ServicedCandidateStore(_))
    ));
    assert_eq!(adapter.producer_continuations[&address], original);
    assert_eq!(
        adapter.durable_producer_continuations.get(&address),
        Some(&original),
        "rejected live replacement changes no durable alias"
    );
}

#[test]
fn restored_producer_rejects_a_mismatched_replay_identity_without_mutation() {
    let directory = TempDir::new().expect("temporary directory");
    let candidate;
    {
        let mut adapter = open_test_adapter(&directory);
        let event = reducer::Event::TimeoutElapsed {
            tag: adapter.current_tag(),
        };
        candidate = adapter
            .serviced_candidate(&event, DeferredPriority::Completion, None, None)
            .expect("timeout has a producer stage");
        adapter
            .bind_selected_producer_lifecycle(Hash::new(b"stored producer owner"), 1)
            .expect("bind stored owner");
        adapter
            .reserve_selected_producer_continuation(Some(candidate))
            .expect("persist stored owner")
            .expect("tracked source reserves an address");
    }

    let (mut restarted, startup) = reopen_test(&directory).expect("restart adapter");
    assert!(startup.is_empty());
    let (address, original) = restarted
        .producer_continuations
        .iter()
        .next()
        .map(|(address, record)| (*address, record.clone()))
        .expect("restored producer exists");
    restarted
        .bind_selected_producer_lifecycle(Hash::new(b"replayed producer owner"), 2)
        .expect("bind replay owner");

    assert!(matches!(
        restarted.reserve_selected_producer_continuation(Some(candidate)),
        Err(AdapterError::ServicedCandidateStore(_))
    ));
    assert_eq!(restarted.producer_continuations[&address], original);
    assert_eq!(
        restarted.durable_producer_continuations.get(&address),
        Some(&original)
    );
    assert!(
        restarted
            .restored_dormant_producer_continuations
            .contains(&address),
        "a rejected identity replacement cannot claim the dormant alias"
    );
}

#[test]
fn conditional_transport_service_reserves_and_coalesces_a_producer_lifecycle() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let leader = adapter.wire_context.leader(adapter.current_tag().view());
    let message = proposal(&adapter.wire_context, leader, subject(0x6D));
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"conditional transport source"), 17)
        .expect("bind exact transport owner");
    let outcome = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(message))
        .expect("service authenticated proposal");
    let handoff = outcome
        .producer_handoff()
        .expect("transport service retains a producer handoff");
    assert_eq!(
        handoff.source_class(),
        ProducerContinuationSourceClass::ConditionalTransport
    );
    assert_eq!(handoff.identity().admission_ordinal(), 17);
    let address = handoff.identity().address();
    assert_eq!(
        adapter.producer_continuations[&address].status(),
        ProducerContinuationStatus::Reserved
    );
    adapter
        .acknowledge_producer_handoff(
            handoff,
            ProducerContinuationHandoffEvidence::ConcreteSuccessor,
        )
        .expect("physical runtime successor acknowledges transport service");
    assert_eq!(
        adapter.producer_continuations[&address].status(),
        ProducerContinuationStatus::Terminal
    );
    assert!(
        !adapter
            .durable_producer_continuations
            .contains_key(&address),
        "volatile transport completion cannot become a restart-stable terminal"
    );
}

#[test]
fn retired_empty_handoff_terminalizes_once_and_exact_replay_coalesces() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let event = reducer::Event::TimeoutElapsed {
        tag: adapter.current_tag(),
    };
    let candidate = adapter
        .serviced_candidate(&event, DeferredPriority::Completion, None, None)
        .expect("timeout has a producer stage");
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"retired empty handoff"), 18)
        .expect("bind exact local owner");
    let reservation = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("reserve before source retirement")
        .expect("tracked source reserves an address");
    let handoff = adapter
        .record_serviced_candidate(Some(candidate), false, false, Some(reservation))
        .expect("drain source without a concrete successor")
        .expect("drained source retains its exact reservation");
    let address = handoff.identity().address();
    assert_eq!(
        adapter
            .producer_handoff_evidence(handoff, false)
            .expect("classify empty handoff"),
        ProducerContinuationHandoffEvidence::VolatileTerminal
    );
    let terminal = adapter
        .acknowledge_producer_handoff(
            handoff,
            ProducerContinuationHandoffEvidence::VolatileTerminal,
        )
        .expect("retired empty handoff terminalizes");
    assert_eq!(terminal.identity(), handoff.identity());
    assert_eq!(
        adapter.producer_continuations[&address].status(),
        ProducerContinuationStatus::Terminal
    );
    assert_eq!(adapter.producer_continuations.len(), 1);
    assert!(
        !adapter
            .durable_producer_continuations
            .contains_key(&address),
        "process-local retirement must not be upgraded to restart-stable evidence"
    );

    let replay = adapter
        .step(event)
        .expect("coalesce exact retransmission after drain");
    assert_eq!(
        replay.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );
    assert!(
        replay.producer_handoff().is_none(),
        "the drained identity cannot mint a second producer lifecycle"
    );
    assert_eq!(adapter.producer_continuations.len(), 1);
    assert_eq!(
        adapter.producer_continuations[&address].status(),
        ProducerContinuationStatus::Terminal,
        "exact replay cannot resurrect the retired old stage"
    );
}

#[test]
fn every_producer_stage_has_an_explicit_replay_parent_contract() {
    let classified = ServicedCandidateStage::ALL
        .map(|stage| (stage, producer_parent_replay_source_for_stage(stage)));
    assert_eq!(classified.len(), SERVICED_CANDIDATE_STAGES_PER_LIFECYCLE);
    assert_eq!(
        classified,
        [
            (
                ServicedCandidateStage::LocalProposalReady,
                ProducerParentReplaySource::DurableBodyPipeline,
            ),
            (
                ServicedCandidateStage::ProposalReceived,
                ProducerParentReplaySource::ConditionalResponsiveTransport,
            ),
            (
                ServicedCandidateStage::VoteReceived,
                ProducerParentReplaySource::ConditionalResponsiveTransport,
            ),
            (
                ServicedCandidateStage::QuorumCertificateReceived,
                ProducerParentReplaySource::ConditionalResponsiveTransport,
            ),
            (
                ServicedCandidateStage::TimeoutVoteReceived,
                ProducerParentReplaySource::ConditionalResponsiveTransport,
            ),
            (
                ServicedCandidateStage::TimeoutCertificateReceived,
                ProducerParentReplaySource::ConditionalResponsiveTransport,
            ),
            (
                ServicedCandidateStage::TimeoutElapsed,
                ProducerParentReplaySource::SafetyWal,
            ),
            (
                ServicedCandidateStage::BodyAvailable,
                ProducerParentReplaySource::VolatileBodyReconstruction,
            ),
            (
                ServicedCandidateStage::BodyStored,
                ProducerParentReplaySource::DurableBodyPipeline,
            ),
            (
                ServicedCandidateStage::ValidationCompleted,
                ProducerParentReplaySource::DurableBodyPipeline,
            ),
            (
                ServicedCandidateStage::ApplicationCompleted,
                ProducerParentReplaySource::DurableDecision,
            ),
        ]
    );
    for stage in ServicedCandidateStage::ALL {
        let expected = matches!(
            stage,
            ServicedCandidateStage::LocalProposalReady
                | ServicedCandidateStage::TimeoutElapsed
                | ServicedCandidateStage::BodyStored
                | ServicedCandidateStage::ValidationCompleted
                | ServicedCandidateStage::ApplicationCompleted
        );
        assert_eq!(
            producer_parent_is_locally_reconstructible(stage),
            expected,
            "only an independently durable local parent may reserve"
        );
    }
}

#[test]
fn speculative_producer_rollback_restores_free_and_terminal_slots() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let event = reducer::Event::TimeoutElapsed {
        tag: adapter.current_tag(),
    };
    let first = adapter
        .serviced_candidate(&event, DeferredPriority::Completion, None, None)
        .expect("timeout has a producer stage");
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"first source"), 1)
        .expect("bind first source");
    let inserted = adapter
        .reserve_selected_producer_continuation(Some(first))
        .expect("reserve free slot")
        .expect("tracked source reserves");
    let address = inserted.address;
    assert_eq!(inserted.change, ProducerReservationChange::Inserted);
    let original = adapter.producer_continuations[&address].clone();
    adapter.clear_selected_producer_lifecycle();
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"first source"), 1)
        .expect("bind the exact physical retry");
    let coalesced = adapter
        .reserve_selected_producer_continuation(Some(first))
        .expect("coalesce the same logical request")
        .expect("tracked retry retains its original address");
    assert_eq!(coalesced.address, address);
    assert_eq!(coalesced.change, ProducerReservationChange::Unchanged);
    assert_eq!(adapter.producer_continuations[&address], original);
    adapter
        .rollback_producer_reservation(Some(coalesced))
        .expect("roll back coalesced reservation");
    adapter
        .rollback_producer_reservation(Some(inserted))
        .expect("roll back inserted reservation");
    assert!(!adapter.producer_continuations.contains_key(&address));

    adapter.clear_selected_producer_lifecycle();
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"first source"), 1)
        .expect("rebind first source");
    let inserted = adapter
        .reserve_selected_producer_continuation(Some(first))
        .expect("reserve first owner")
        .expect("tracked source reserves");
    adapter
        .terminalize_producer_continuation(Some(inserted.address))
        .expect("terminalize incumbent");
    let terminal = adapter.producer_continuations[&inserted.address].clone();

    let replacement_key = ServicedCandidateKey::new(
        adapter.wire_context.id(),
        adapter.wire_context.height,
        adapter.fingerprints.node.into(),
        adapter.wire_context.leader(1),
        1,
        Some([0x47; 32]),
        0,
        ROUTE_NEUTRAL_SERVICED_CANDIDATE_CLASS,
        DeferredEventKind::TimeoutElapsed.code(),
        [0x47; 32],
    );
    let replacement = (replacement_key, 1, ServicedCandidatePolicy::Suppress);
    adapter.clear_selected_producer_lifecycle();
    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"replacement source"), 2)
        .expect("bind replacement source");
    let replaced = adapter
        .reserve_selected_producer_continuation(Some(replacement))
        .expect("replace terminal slot")
        .expect("tracked replacement reserves");
    assert!(matches!(
        replaced.change,
        ProducerReservationChange::ReplacedTerminal { .. }
    ));
    adapter
        .rollback_producer_reservation(Some(replaced))
        .expect("roll back terminal replacement");
    assert_eq!(adapter.producer_continuations[&address], terminal);
}

#[test]
fn process_only_producer_replacement_rollback_stays_volatile_across_restart() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let replacement = reserve_process_only_producer_replacement(&mut adapter, 0x48);

    adapter
        .rollback_producer_reservation(Some(replacement.reservation))
        .expect("roll back process-only terminal replacement");
    assert_eq!(
        adapter.producer_continuations[&replacement.address],
        replacement.incumbent
    );
    assert!(
        !adapter
            .durable_producer_continuations
            .contains_key(&replacement.address),
        "rollback cannot publish the process-only predecessor"
    );

    drop(adapter);
    assert_process_only_predecessor_absent_after_restart(&directory);
}

#[test]
fn process_only_producer_replacement_release_stays_volatile_across_restart() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let replacement = reserve_process_only_producer_replacement(&mut adapter, 0x49);

    adapter
        .release_unrecorded_producer(Some(replacement.reservation))
        .expect("release process-only terminal replacement");
    assert_eq!(
        adapter.producer_continuations[&replacement.address],
        replacement.incumbent
    );
    assert!(
        !adapter
            .durable_producer_continuations
            .contains_key(&replacement.address),
        "release cannot publish the process-only predecessor"
    );

    drop(adapter);
    assert_process_only_predecessor_absent_after_restart(&directory);
}

#[test]
fn process_only_producer_replacement_handoff_does_not_resurrect_predecessor() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let replacement = reserve_process_only_producer_replacement(&mut adapter, 0x4A);

    let handoff = adapter
        .record_serviced_candidate(
            Some(replacement.candidate),
            false,
            false,
            Some(replacement.reservation),
        )
        .expect("stage volatile replacement handoff")
        .expect("replacement retains an exact handoff");
    adapter
        .acknowledge_producer_handoff(
            handoff,
            ProducerContinuationHandoffEvidence::VolatileTerminal,
        )
        .expect("acknowledge volatile replacement handoff");
    assert_eq!(
        adapter.producer_continuations[&replacement.address].status(),
        ProducerContinuationStatus::Terminal
    );
    assert!(
        !adapter
            .durable_producer_continuations
            .contains_key(&replacement.address),
        "non-durable acknowledgement cannot resurrect the process-only predecessor"
    );

    drop(adapter);
    assert_process_only_predecessor_absent_after_restart(&directory);
}

#[test]
fn retiring_busy_local_parent_releases_unacknowledged_producer_owner() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: tag.view(),
    };
    let subject = subject(0x4A);
    let manifest = wire::PayloadManifest::derive(
        &adapter.wire_context,
        round,
        subject,
        5,
        &[b"producer-retirement-body".to_vec()],
    )
    .expect("derive body manifest");
    adapter
        .defer_body_pipeline_stage_for_test(
            tag,
            &manifest,
            DeferredBodyPipelineStageForTest::BodyStored,
        )
        .expect("stage exact local parent");
    let (admission_ordinal, candidate) = {
        let input = adapter
            .deferred_completions
            .back()
            .expect("deferred local parent");
        (
            input.admission_ordinal,
            adapter
                .serviced_candidate(
                    &input.event,
                    input.priority,
                    input.completion_evidence.as_ref(),
                    input.authenticated_wire_identity.as_deref(),
                )
                .expect("body-store completion has a serviced identity"),
        )
    };
    adapter
        .bind_selected_producer_lifecycle(
            Hash::new(b"retired busy local parent"),
            admission_ordinal,
        )
        .expect("bind exact lifecycle");
    let reservation = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("reserve before adapter ownership")
        .expect("local durable parent reserves");
    let address = reservation.address;
    adapter
        .deferred_producer_continuations
        .insert(admission_ordinal, reservation);

    adapter.retire_deferred_body_pipeline_completions(tag, round, subject);

    assert!(adapter.deferred_completions.is_empty());
    assert!(
        !adapter
            .deferred_producer_continuations
            .contains_key(&admission_ordinal)
    );
    assert!(
        !adapter.producer_continuations.contains_key(&address),
        "goal-reaching retirement cannot manufacture successor acknowledgement"
    );
}

#[test]
fn strict_view_advance_retains_live_producer_admission_until_owner_release() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let event = reducer::Event::TimeoutElapsed { tag };
    let candidate = adapter
        .serviced_candidate(&event, DeferredPriority::Completion, None, None)
        .expect("timeout has a producer stage");
    let causal_key = Hash::new(b"live producer across strict view advance");
    adapter
        .bind_selected_producer_lifecycle(causal_key.clone(), 1)
        .expect("bind live producer owner");
    let reservation = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("reserve live producer")
        .expect("tracked timeout reserves");
    let address = reservation.address;
    adapter.clear_selected_producer_lifecycle();

    let round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: tag.view(),
    };
    let timeout = wire::TimeoutCertificate {
        round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xA5; 96],
        }],
    };
    adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout),
        ))
        .expect("install timeout certificate and advance the view");
    assert_eq!(adapter.current_tag().view(), tag.view() + 1);
    assert_eq!(
        adapter.durable_producer_continuations.get(&address),
        adapter.producer_continuations.get(&address),
        "strict-view reclamation must not split a still-live producer from its durable admission"
    );

    adapter
        .bind_selected_producer_lifecycle(causal_key, 1)
        .expect("rebind exact live retry");
    let retry = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("exact live retry remains admissible")
        .expect("exact live retry retains its reservation");
    assert_eq!(retry.address, address);
    assert_eq!(retry.change, ProducerReservationChange::Unchanged);
    assert!(!adapter.fail_closed);
}

#[test]
fn strict_view_advance_reclaims_process_terminal_before_retagged_retry() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let event = reducer::Event::TimeoutElapsed { tag };
    let candidate = adapter
        .serviced_candidate(&event, DeferredPriority::Completion, None, None)
        .expect("timeout has a producer stage");
    let causal_key = Hash::new(b"process terminal before retagged retry");
    adapter
        .bind_selected_producer_lifecycle(causal_key.clone(), 1)
        .expect("bind original producer owner");
    let reservation = adapter
        .reserve_selected_producer_continuation(Some(candidate))
        .expect("reserve original producer")
        .expect("tracked timeout reserves");
    let handoff = adapter
        .record_serviced_candidate(Some(candidate), false, false, Some(reservation))
        .expect("record original producer service")
        .expect("original service returns a handoff");
    let address = handoff.identity().address();
    adapter
        .acknowledge_producer_handoff(
            handoff,
            ProducerContinuationHandoffEvidence::ConcreteSuccessor,
        )
        .expect("acknowledge volatile successor");
    adapter.clear_selected_producer_lifecycle();
    assert_eq!(
        adapter.producer_continuations[&address].status(),
        ProducerContinuationStatus::Terminal
    );
    assert!(
        !adapter
            .durable_producer_continuations
            .contains_key(&address)
    );
    assert!(adapter.serviced_candidates.contains_key(&candidate.0));

    let round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: tag.view(),
    };
    let timeout = wire::TimeoutCertificate {
        round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xA6; 96],
        }],
    };
    adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout),
        ))
        .expect("install timeout certificate and advance the view");
    assert_eq!(adapter.current_tag().view(), tag.view() + 1);
    assert!(!adapter.serviced_candidates.contains_key(&candidate.0));
    assert!(
        !adapter.producer_continuations.contains_key(&address),
        "the strict episode exit must reclaim its process-only terminal"
    );

    let retagged_candidate = (candidate.0, adapter.current_tag().view(), candidate.2);
    adapter
        .bind_selected_producer_lifecycle(causal_key, 1)
        .expect("rebind the exact deferred owner");
    let retry = adapter
        .reserve_selected_producer_continuation(Some(retagged_candidate))
        .expect("retagged exact retry does not collide with a stale terminal")
        .expect("retagged exact retry reserves");
    assert_eq!(retry.change, ProducerReservationChange::Inserted);
    assert!(!adapter.fail_closed);
}

#[test]
fn terminal_producer_tombstone_survives_restart_blocks_aba_and_advances_shared_source() {
    let directory = TempDir::new().expect("temporary directory");
    let causal_key = Hash::new(b"terminal producer parent");
    let address;
    let terminal;
    {
        let mut adapter = open_test_adapter(&directory);
        let event = reducer::Event::TimeoutElapsed {
            tag: adapter.current_tag(),
        };
        let candidate = adapter
            .serviced_candidate(&event, DeferredPriority::Completion, None, None)
            .expect("timeout has a producer stage");
        adapter
            .bind_selected_producer_lifecycle(causal_key.clone(), 41)
            .expect("bind selected source");
        address = adapter
            .reserve_selected_producer_continuation(Some(candidate))
            .expect("reserve producer")
            .expect("tracked candidate reserves an address")
            .address;
        adapter
            .terminalize_producer_continuation(Some(address))
            .expect("terminalize after source retirement");
        terminal = adapter.producer_continuations[&address].clone();
        adapter
            .durable_producer_continuations
            .insert(address, terminal.clone());
        let terminal_candidate = terminal.identity().candidate();
        adapter
            .durable_serviced_candidates
            .insert(terminal_candidate, terminal_candidate.source_view());
        adapter
            .serviced_candidate_store
            .persist_with_producer_continuations(
                &adapter.durable_serviced_candidates,
                &adapter.durable_producer_continuations,
                adapter.serviced_candidates_decision_reclaimed,
            )
            .expect("publish terminal high-watermark");
    }

    let (mut restarted, startup) = reopen_test(&directory).expect("restart adapter");
    assert!(startup.is_empty());
    assert_eq!(restarted.producer_continuations[&address], terminal);
    let restored_high_watermark = restarted
        .restored_producer_continuation_ordinal_high_watermark()
        .expect("restored producer tombstone carries an ordinal");
    assert_eq!(restored_high_watermark, 41);
    let serve_high_watermark = 7;
    assert!(restored_high_watermark > serve_high_watermark);
    let lifecycle_ordinals =
        super::super::v2_runtime::RuntimeLifecycleOrdinalSource::after_high_watermark(
            serve_high_watermark,
        );
    lifecycle_ordinals
        .advance_past(restored_high_watermark)
        .expect("fold producer high-watermark into actor source");
    let first_runtime_owner = lifecycle_ordinals
        .reserve_one()
        .expect("mint first post-restart runtime owner");
    let first_serve_owner = lifecycle_ordinals
        .reserve_one()
        .expect("mint first post-restart Serve owner");
    assert_eq!(first_runtime_owner, restored_high_watermark + 1);
    assert!(first_serve_owner > first_runtime_owner);
    assert!(
        restarted
            .serviced_candidate_store
            .reserve_producer_continuation(
                &mut restarted.producer_continuations,
                ProducerContinuationRecord::new(
                    terminal.identity(),
                    ProducerContinuationStatus::Reserved,
                    Vec::new(),
                )
                .expect("construct stale ABA retry"),
            )
            .is_err(),
        "a drained logical stage cannot resurrect through its old identity"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn serviced_candidate_reclaim_failure_fail_stops_then_replay_reclaims() {
    let directory = TempDir::new().expect("temporary directory");
    let context = context();
    let snapshot_path;
    let stale_snapshot;
    let marker = 0x42;
    {
        let (mut adapter, startup) = open_test_as_leader(&directory).expect("open leader adapter");
        assert!(startup.is_empty());
        durably_retire_unowned_body_event(&mut adapter, marker);
        let pre_decision_timeout = reducer::Event::TimeoutElapsed {
            tag: adapter.current_tag(),
        };
        let pre_decision_producer = adapter
            .serviced_candidate(
                &pre_decision_timeout,
                DeferredPriority::Completion,
                None,
                None,
            )
            .expect("timeout has a producer identity");
        adapter
            .bind_selected_producer_lifecycle(Hash::new(b"pre-Decision producer tombstone"), 1)
            .expect("bind pre-Decision producer");
        let pre_decision_reservation = adapter
            .reserve_selected_producer_continuation(Some(pre_decision_producer))
            .expect("reserve pre-Decision producer")
            .expect("tracked timeout reserves");
        let handoff = adapter
            .record_serviced_candidate(
                Some(pre_decision_producer),
                true,
                true,
                Some(pre_decision_reservation),
            )
            .expect("stage paired pre-Decision producer tombstone")
            .expect("pre-Decision producer has a runtime handoff");
        adapter
            .acknowledge_producer_handoff(
                handoff,
                ProducerContinuationHandoffEvidence::DurableTerminal,
            )
            .expect("publish paired pre-Decision producer tombstone");
        adapter.clear_selected_producer_lifecycle();
        assert!(!adapter.producer_continuations.is_empty());
        assert!(!adapter.durable_producer_continuations.is_empty());
        assert!(adapter.serviced_candidate_count_for_test() > 0);
        snapshot_path = adapter
            .serviced_candidate_store_path_for_test()
            .to_path_buf();
        stale_snapshot = std::fs::read(&snapshot_path).expect("retain the pre-Decision snapshot");

        let decided_subject = subject(0x43);
        let leader = adapter.wire_context.leader(0);
        let proposal = proposal_payload(&adapter.wire_context, leader, decided_subject);
        let manifest = proposal.manifest;
        let (_, validated) = validated_receipts_for_manifest(&adapter.wire_context, &manifest);
        let decision = wire::QuorumCertificate {
            round: manifest.round,
            proposal_round: manifest.round,
            phase: wire::GlobalPhase::Commit,
            subject: decided_subject,
            execution_commitment: validated.execution_commitment(),
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0x43; 96],
        };

        std::fs::remove_file(&snapshot_path).expect("remove the published snapshot");
        std::fs::create_dir(&snapshot_path).expect("replace the reclaim target with a directory");
        let wal_records_before = adapter.wal.recovered_records().len();
        assert!(matches!(
            adapter.receive_authenticated(AuthenticatedConsensusMessage::for_test(
                wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
                    decision
                ),),
            )),
            Err(AdapterError::ServicedCandidateStore(_))
        ));
        assert!(adapter.fail_closed);
        assert!(
            adapter.wal.recovered_records().len() > wal_records_before,
            "the safety WAL advances before adjacent tombstone reclamation"
        );
        assert!(
            adapter.reducer.durable_state().decision().is_some(),
            "the failed adjacent snapshot publication cannot roll back the durable Decision"
        );
    }

    std::fs::remove_dir(&snapshot_path).expect("remove the injected reclaim obstacle");
    std::fs::write(&snapshot_path, &stale_snapshot)
        .expect("restore the last durable pre-Decision snapshot");
    let (restarted, _startup) = reopen_leader_test(&directory).expect("restart leader adapter");
    assert!(restarted.reducer.durable_state().decision().is_some());
    assert!(restarted.serviced_candidates_decision_reclaimed);
    assert_eq!(restarted.serviced_candidate_count_for_test(), 0);
    assert!(restarted.producer_continuations.is_empty());
    assert!(restarted.durable_producer_continuations.is_empty());
    assert_ne!(
        std::fs::read(&snapshot_path).expect("read replay-reclaimed snapshot"),
        stale_snapshot,
        "replay must durably replace the stale pre-Decision snapshot"
    );
    drop(restarted);

    let leader = context.leader(0);
    let (mut replayed_again, _startup) = SumeragiV2Adapter::open_with_aggregator(
        directory.path().join("leader-safety.wal"),
        verified_genesis(context),
        Some(leader),
        reducer::Generation::new(3),
        [0x22; 32],
        fingerprints(),
        Box::new(TestAggregator),
        deferred_admission_ordinals(),
    )
    .expect("restore the replay-reclaimed snapshot on a second restart");
    assert!(replayed_again.reducer.durable_state().decision().is_some());
    assert!(replayed_again.serviced_candidates_decision_reclaimed);
    assert_eq!(replayed_again.serviced_candidate_count_for_test(), 0);
    assert!(replayed_again.producer_continuations.is_empty());
    assert!(replayed_again.durable_producer_continuations.is_empty());
    let decision_subject = replayed_again
        .reducer
        .durable_state()
        .decision()
        .expect("replayed Decision exists")
        .subject();
    let completion = reducer::Event::ApplicationCompleted {
        tag: replayed_again.current_tag(),
        subject: decision_subject,
    };
    let completion_candidate = replayed_again
        .serviced_candidate(&completion, DeferredPriority::Completion, None, None)
        .expect("application completion has a service identity");
    replayed_again
        .bind_selected_producer_lifecycle(Hash::new(b"post-Decision completion"), 1)
        .expect("bind post-Decision completion");
    let completion_reservation = replayed_again
        .reserve_selected_producer_continuation(Some(completion_candidate))
        .expect("suppress post-Decision producer reservation");
    assert!(completion_reservation.is_none());
    assert!(replayed_again.durable_producer_continuations.is_empty());
    assert!(replayed_again.producer_continuations.is_empty());
    replayed_again.clear_selected_producer_lifecycle();
    let post_replay = unowned_body_event(&replayed_again, marker);
    replayed_again
        .step(post_replay)
        .expect("post-Decision candidate handling remains fail-safe");
    assert_eq!(
        replayed_again.serviced_candidate_count_for_test(),
        0,
        "replay reclamation prevents the old candidate epoch from resurrecting"
    );
}

#[test]
fn serviced_candidate_snapshot_is_bound_to_the_local_validator_owner() {
    let directory = TempDir::new().expect("temporary directory");
    let context = context();
    let owner_a_wal = directory.path().join("owner-a.wal");
    let owner_a_snapshot;
    {
        let (mut adapter, startup) = SumeragiV2Adapter::open_with_aggregator(
            &owner_a_wal,
            verified_genesis(context.clone()),
            Some(0),
            reducer::Generation::new(1),
            [0xA1; 32],
            fingerprints(),
            Box::new(TestAggregator),
            deferred_admission_ordinals(),
        )
        .expect("open owner-A adapter");
        assert!(startup.is_empty());
        durably_retire_unowned_body_event(&mut adapter, 0xA1);
        owner_a_snapshot = adapter
            .serviced_candidate_store_path_for_test()
            .to_path_buf();
    }

    let owner_b_wal = directory.path().join("owner-b.wal");
    let owner_b_snapshot = directory.path().join("owner-b.wal.serviced-candidates");
    std::fs::copy(&owner_a_snapshot, &owner_b_snapshot)
        .expect("transplant owner-A sidecar onto owner-B path");
    let mut owner_b_fingerprints = fingerprints();
    owner_b_fingerprints.node = Hash::new(b"owner-b node");
    assert!(matches!(
        SumeragiV2Adapter::open_with_aggregator(
            owner_b_wal,
            verified_genesis(context),
            Some(1),
            reducer::Generation::new(1),
            [0xB2; 32],
            owner_b_fingerprints,
            Box::new(TestAggregator),
            deferred_admission_ordinals(),
        ),
        Err(AdapterError::ServicedCandidateStore(_))
    ));
}
