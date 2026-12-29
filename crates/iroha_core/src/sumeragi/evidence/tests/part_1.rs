use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
use iroha_data_model::{
    block::BlockHeader,
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    parameter::{Parameter, Parameters, system::SumeragiNposParameters},
    peer::PeerId,
    prelude::ChainId,
    transaction::{
        SignedTransaction, TransactionSubmissionReceipt, TransactionSubmissionReceiptPayload,
    },
};
use mv::cell::Cell;
use norito::codec::{Decode, Encode as _};
use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};

use super::{
    super::consensus::{ConsensusBlockHeader, Phase, Proposal, Qc, QcAggregate, QcHeaderRef, Vote},
    *,
};
use crate::state::{State, World};

type EvidenceCase = (EvidenceKind, EvidencePayload, EvidenceValidationError);
type EvidenceRoundtripCase = (
    &'static str,
    EvidenceValidationError,
    fn(&EvidenceTestContext) -> Evidence,
);

fn checked_bls_keypair() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::BlsNormal)
        .expect("Sumeragi evidence fixture BLS key generation should succeed")
}

struct EvidenceTestContext {
    chain_id: ChainId,
    mode_tag: &'static str,
    prf_seed: [u8; 32],
    keypairs: Vec<KeyPair>,
    topology: super::super::network_topology::Topology,
}

impl EvidenceTestContext {
    fn new(peer_count: usize) -> Self {
        let keypairs: Vec<_> = (0..peer_count).map(|_| checked_bls_keypair()).collect();
        let peers = keypairs
            .iter()
            .map(|kp| PeerId::new(kp.public_key().clone()));
        let topology = super::super::network_topology::Topology::new(peers);
        Self {
            chain_id: ChainId::from("test"),
            mode_tag: super::super::consensus::PERMISSIONED_TAG,
            prf_seed: [0x11; 32],
            keypairs,
            topology,
        }
    }

    fn validation_context(&self) -> EvidenceValidationContext<'_> {
        EvidenceValidationContext {
            topology: &self.topology,
            chain_id: &self.chain_id,
            mode_tag: self.mode_tag,
            prf_seed: Some(self.prf_seed),
        }
    }

    fn signer_keypair_for_view(&self, signer: u32, height: u64, view: u64) -> &KeyPair {
        let idx = usize::try_from(signer).expect("signer index fits usize");
        let rotated = super::archival_topology_for_view(
            &self.topology,
            height,
            view,
            self.mode_tag,
            Some(self.prf_seed),
        );
        let peer = rotated
            .as_ref()
            .get(idx)
            .expect("signer index must be in range for view-aligned topology");
        self.keypairs
            .iter()
            .find(|kp| kp.public_key() == peer.public_key())
            .expect("signer keypair must exist for view-aligned topology")
    }

    fn signer_index_for_keypair_at_view(&self, keypair: &KeyPair, height: u64, view: u64) -> u32 {
        let rotated = super::archival_topology_for_view(
            &self.topology,
            height,
            view,
            self.mode_tag,
            Some(self.prf_seed),
        );
        let index = rotated
            .as_ref()
            .iter()
            .position(|peer| peer.public_key() == keypair.public_key())
            .expect("keypair must be present in view-aligned topology");
        u32::try_from(index).expect("signer index fits u32")
    }

    fn sign_vote(&self, vote: &mut Vote) {
        let keypair = self.signer_keypair_for_view(vote.signer, vote.height, vote.view);
        let preimage = super::super::consensus::vote_preimage(&self.chain_id, self.mode_tag, vote);
        let signature = Signature::try_new(keypair.private_key(), &preimage)
            .expect("test fixture signing should succeed");
        vote.bls_sig = signature.payload().to_vec();
    }
}

fn test_context() -> EvidenceTestContext {
    EvidenceTestContext::new(12)
}

fn zero_state_root() -> Hash {
    Hash::prehashed([0u8; 32])
}

fn test_vote(block_tag: u8, phase: Phase, height: u64, view: u64, epoch: u64, signer: u32) -> Vote {
    let zero_root = zero_state_root();
    Vote {
        phase,
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
            [block_tag; Hash::LENGTH],
        )),
        parent_state_root: zero_root,
        post_state_root: zero_root,
        height,
        view,
        epoch,
        chain_order_hash: crate::sumeragi::consensus::default_chain_order_hash(),
        rechain_seq: 0,
        highest_qc: None,
        signer,
        bls_sig: Vec::new(),
    }
}

fn double_vote_evidence(kind: EvidenceKind, v1: Vote, v2: Vote) -> Evidence {
    Evidence {
        kind,
        payload: EvidencePayload::DoubleVote { v1, v2 },
    }
}

fn world_with_npos_parameters(npos: SumeragiNposParameters) -> World {
    let mut params = Parameters::default();
    params.set_parameter(Parameter::Custom(npos.into_custom_parameter()));
    let mut world = World::default();
    world.parameters = Cell::new(params);
    world
}

fn sample_validator_set() -> Vec<PeerId> {
    let keypair = KeyPair::try_from_seed(b"evidence-validator".to_vec(), Algorithm::BlsNormal)
        .expect("fixture seed must derive a valid BLS keypair");
    vec![PeerId::new(keypair.public_key().clone())]
}

#[test]
fn sample_validator_set_uses_checked_seed_derivation() {
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::BlsNormal).is_err(),
        "checked BLS seed derivation must reject weak all-zero fixture seeds"
    );
    assert_eq!(sample_validator_set().len(), 1);
}

fn test_state() -> State {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    State::new_for_testing(World::default(), kura, query)
}

fn test_state_for_chain(chain_id: ChainId) -> State {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    State::new_with_chain_for_testing(World::default(), kura, query, chain_id)
}

fn test_state_for_v2_fixture(fixture: &V2EvidenceFixture) -> State {
    test_state_for_v2_fixture_with_world(fixture, World::default())
}

fn test_state_for_v2_fixture_with_horizon(fixture: &V2EvidenceFixture, horizon: u64) -> State {
    test_state_for_v2_fixture_with_world(
        fixture,
        world_with_npos_parameters(SumeragiNposParameters {
            evidence_horizon_blocks: horizon,
            ..SumeragiNposParameters::default()
        }),
    )
}

fn test_state_for_v2_fixture_with_slashing_delay(
    fixture: &V2EvidenceFixture,
    slashing_delay_blocks: u64,
) -> State {
    test_state_for_v2_fixture_with_world(
        fixture,
        world_with_npos_parameters(SumeragiNposParameters {
            slashing_delay_blocks,
            ..SumeragiNposParameters::default()
        }),
    )
}

fn test_state_for_v2_fixture_with_world(fixture: &V2EvidenceFixture, world: World) -> State {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let verified = super::super::v2::VerifiedHeightContext::genesis(
        fixture.context.clone(),
        fixture.proofs.clone(),
    )
    .expect("verified fixture height context");
    let store =
        super::super::v2_context_store::V2ContextStore::open(kura.sumeragi_v2_storage_root())
            .expect("open fixture context store");
    store
        .persist(&super::super::v2_context_store::PersistedHeightContext::from_verified(&verified))
        .expect("persist fixture height context");
    let query = crate::query::store::LiveQueryStore::start_test();
    State::new_with_chain_for_testing(world, kura, query, fixture.context.chain_id.clone())
}

struct V2EvidenceFixture {
    context: wire_v2::HeightContext,
    keys: Vec<KeyPair>,
    proofs: Vec<Vec<u8>>,
}

impl V2EvidenceFixture {
    fn new() -> Self {
        let mut keys = (1_u8..=4)
            .map(|seed| {
                KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                    .expect("deterministic Sumeragi v2 evidence key")
            })
            .collect::<Vec<_>>();
        keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
        let roster = keys
            .iter()
            .map(|key| wire_v2::ValidatorPower {
                validator: PeerId::new(key.public_key().clone()),
                power: 1,
            })
            .collect::<Vec<_>>();
        let context = wire_v2::HeightContext {
            chain_id: ChainId::from("sumeragi-v2-evidence-test"),
            protocol_version: wire_v2::PROTOCOL_VERSION,
            height: 1,
            epoch: 7,
            epoch_end_height: u64::MAX,
            next_epoch_snapshot: None,
            snapshot_bootstrap: None,
            mode: wire_v2::ConsensusMode::Permissioned,
            parent_commit_qc: None,
            quorum: wire_v2::DualQuorum::from_roster(&roster).expect("dual quorum"),
            roster,
            nexus_amx_context_hash: Hash::new(b"v2-evidence-context"),
            execution_policy_hash: iroha_crypto::Hash::new(b"test execution policy"),
            da_layout: wire_v2::DataAvailabilityLayout {
                encoding: wire_v2::PayloadEncoding::Plain,
                chunk_size_bytes: 32,
                data_shards: 0,
                parity_shards: 0,
                max_payload_size_bytes: 1024,
                max_chunk_count: 32,
            },
            leader_seed: [0x51; 32],
        };
        context.validate().expect("valid v2 evidence context");
        let proofs = keys
            .iter()
            .map(|key| {
                iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("v2 evidence PoP")
            })
            .collect();
        Self {
            context,
            keys,
            proofs,
        }
    }

    fn round(&self, view: u64) -> wire_v2::ConsensusRound {
        wire_v2::ConsensusRound {
            context_id: self.context.id(),
            height: self.context.height,
            view,
        }
    }

    fn subject(&self, seed: u8) -> wire_v2::BlockSubject {
        wire_v2::BlockSubject {
            parent_block_hash: None,
            block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32])),
            payload_hash: Hash::prehashed([seed.wrapping_add(1); 32]),
        }
    }

    fn sign(&self, signer: wire_v2::ValidatorIndex, preimage: &[u8]) -> Vec<u8> {
        Signature::try_new(
            self.keys[usize::try_from(signer).expect("signer index")].private_key(),
            preimage,
        )
        .expect("v2 evidence signature")
        .payload()
        .to_vec()
    }

    fn execution_commitment(&self) -> wire_v2::ExecutionCommitment {
        wire_v2::ExecutionCommitment::without_topups_or_merge_carrier(
            Hash::new(b"v2 evidence parent state"),
            Hash::new(b"v2 evidence post state"),
            Hash::new(b"v2 evidence ordinary writes"),
            1,
            Hash::new(b"v2 evidence executed block wire"),
        )
    }

    fn vote(
        &self,
        signer: wire_v2::ValidatorIndex,
        phase: wire_v2::GlobalPhase,
        subject: wire_v2::BlockSubject,
    ) -> wire_v2::Vote {
        let mut vote = wire_v2::Vote {
            round: self.round(0),
            proposal_round: self.round(0),
            phase,
            subject,
            execution_commitment: self.execution_commitment(),
            signer,
            signature: Vec::new(),
        };
        vote.signature = self.sign(signer, &vote.signature_preimage());
        vote
    }

    fn prepare_qc(&self, subject: wire_v2::BlockSubject) -> wire_v2::QuorumCertificate {
        let signers = vec![0, 1, 2];
        let unsigned = wire_v2::Vote {
            round: self.round(0),
            proposal_round: self.round(0),
            phase: wire_v2::GlobalPhase::Prepare,
            subject,
            execution_commitment: self.execution_commitment(),
            signer: 0,
            signature: Vec::new(),
        };
        let shares = signers
            .iter()
            .map(|signer| self.sign(*signer, &unsigned.signature_preimage()))
            .collect::<Vec<_>>();
        let share_refs = shares.iter().map(Vec::as_slice).collect::<Vec<_>>();
        wire_v2::QuorumCertificate {
            round: unsigned.round,
            proposal_round: unsigned.proposal_round,
            phase: unsigned.phase,
            subject,
            execution_commitment: unsigned.execution_commitment,
            signers,
            aggregate_signature: iroha_crypto::bls_normal_aggregate_signatures(&share_refs)
                .expect("aggregate v2 evidence QC"),
        }
    }

    fn proposal(&self, subject: wire_v2::BlockSubject) -> wire_v2::Proposal {
        let round = self.round(0);
        let proposer = self.context.leader(0);
        let manifest = wire_v2::PayloadManifest::derive(
            &self.context,
            round,
            subject,
            1,
            &[vec![subject.payload_hash.as_ref()[0]]],
        )
        .expect("v2 evidence manifest");
        let mut proposal = wire_v2::Proposal {
            round,
            proposer,
            subject,
            manifest,
            justification: wire_v2::ProposalJustification::ParentCommit(
                wire_v2::ParentCommitJustification { certificate: None },
            ),
            signature: Vec::new(),
        };
        proposal.signature = self.sign(proposer, &proposal.signature_preimage());
        proposal
    }

    fn timeout_vote(
        &self,
        signer: wire_v2::ValidatorIndex,
        highest_prepare_qc: Option<wire_v2::QuorumCertificate>,
    ) -> wire_v2::TimeoutVote {
        let mut vote = wire_v2::TimeoutVote {
            round: self.round(0),
            highest_prepare_qc,
            signer,
            signature: Vec::new(),
        };
        vote.signature = self.sign(signer, &vote.signature_preimage());
        vote
    }

    fn payload(&self, conflict: wire_v2::SumeragiV2Equivocation) -> SumeragiV2EquivocationEvidence {
        SumeragiV2EquivocationEvidence {
            context: self.context.clone(),
            proofs_of_possession: self.proofs.clone(),
            conflict,
        }
    }
}

fn install_v2_finality_for_fixture(state: &State, fixture: &V2EvidenceFixture) {
    let committed = crate::block::ValidBlock::new_dummy_and_modify_header(
        fixture.keys[0].private_key(),
        |header| {
            header.set_height(core::num::NonZeroU64::new(1).expect("non-zero height"));
            header.set_prev_block_hash(None);
            header.merkle_root = None;
        },
    )
    .commit_unchecked()
    .unpack(|_| {});
    let block: std::sync::Arc<iroha_data_model::block::SignedBlock> =
        std::sync::Arc::new(committed.into());
    state
        .kura()
        .store_block(std::sync::Arc::clone(&block))
        .expect("store canonical v2 evidence fixture block");

    let subject = wire_v2::BlockSubject {
        parent_block_hash: None,
        block_hash: block.hash(),
        payload_hash: block
            .canonical_proposal_wire_hash()
            .expect("canonical proposal wire"),
    };
    let execution_commitment = wire_v2::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"v2 evidence finality parent state"),
        Hash::new(b"v2 evidence finality post state"),
        Hash::new(b"v2 evidence finality ordinary writes"),
        u64::try_from(block.encode_wire().expect("v2 evidence block wire").len())
            .expect("v2 evidence block wire length fits u64"),
        block
            .executed_block_wire_hash()
            .expect("canonical executed block wire"),
    );
    let round = wire_v2::ConsensusRound {
        context_id: fixture.context.id(),
        height: fixture.context.height,
        view: block.header().view_change_index(),
    };
    let mut certificate = wire_v2::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire_v2::GlobalPhase::Commit,
        subject,
        execution_commitment,
        signers: vec![0, 1, 2],
        aggregate_signature: vec![0x5A; 48],
    };
    let preimage = certificate
        .signer_preimage(&fixture.context, 0)
        .expect("valid finality fixture signer");
    let shares = fixture.keys[..3]
        .iter()
        .map(|key| {
            Signature::try_new(key.private_key(), &preimage)
                .expect("sign finality fixture vote")
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    let share_refs = shares.iter().map(Vec::as_slice).collect::<Vec<_>>();
    certificate.aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(&share_refs)
        .expect("aggregate finality fixture CommitQC");
    let _ = state
        .kura()
        .store_v2_finality_artifact(&wire_v2::finality::V2FinalityArtifact::new(
            fixture.context.clone(),
            subject,
            certificate,
            fixture.proofs.clone(),
        ))
        .expect("persist canonical v2 evidence fixture finality");
}

fn swap_v2_conflict(conflict: &wire_v2::SumeragiV2Equivocation) -> wire_v2::SumeragiV2Equivocation {
    match conflict {
        wire_v2::SumeragiV2Equivocation::Proposal { first, second } => {
            wire_v2::SumeragiV2Equivocation::Proposal {
                first: second.clone(),
                second: first.clone(),
            }
        }
        wire_v2::SumeragiV2Equivocation::PhaseVote { first, second } => {
            wire_v2::SumeragiV2Equivocation::PhaseVote {
                first: second.clone(),
                second: first.clone(),
            }
        }
        wire_v2::SumeragiV2Equivocation::TimeoutVote { first, second } => {
            wire_v2::SumeragiV2Equivocation::TimeoutVote {
                first: second.clone(),
                second: first.clone(),
            }
        }
    }
}

fn canonical_v2_phase_vote_evidence(
    fixture: &V2EvidenceFixture,
    first_seed: u8,
    second_seed: u8,
) -> SumeragiV2EquivocationEvidence {
    canonicalize_v2_equivocation_evidence(&fixture.payload(
        wire_v2::SumeragiV2Equivocation::PhaseVote {
            first: fixture.vote(
                1,
                wire_v2::GlobalPhase::Prepare,
                fixture.subject(first_seed),
            ),
            second: fixture.vote(
                1,
                wire_v2::GlobalPhase::Prepare,
                fixture.subject(second_seed),
            ),
        },
    ))
}

fn apply_v2_admissions_for_test(
    state: &State,
    admissions: Vec<SumeragiV2EquivocationEvidence>,
    height: u64,
    view: u64,
    now_ms: u64,
) {
    let header = BlockHeader::new(
        core::num::NonZeroU64::new(height).expect("non-zero test height"),
        None,
        None,
        None,
        now_ms,
        view,
    );
    let mut state_block = state.block(header);
    let nexus = state.nexus_snapshot();
    let effects = iroha_data_model::consensus::NposConsensusEffects {
        vrf_epoch_seals: Vec::new(),
        v2_evidence_admissions: admissions,
        penalty_actions: Vec::new(),
    };
    let mut transaction = state_block.transaction();
    super::super::penalties::apply_npos_consensus_effects_to_transaction(
        &mut transaction,
        &effects,
        &nexus.dataspace_catalog,
        &nexus.staking,
        height,
        view,
        now_ms,
        #[cfg(feature = "telemetry")]
        None,
        #[cfg(not(feature = "telemetry"))]
        None,
    )
    .expect("valid exact v2 admission applies");
    transaction.apply();
    state_block.commit().expect("test admission block commits");
}

fn add_v2_penalty_validator(state: &State, peer: &PeerId) {
    let validator = iroha_data_model::account::AccountId::new(peer.public_key().clone());
    let record = iroha_data_model::nexus::PublicLaneValidatorRecord {
        lane_id: iroha_data_model::nexus::LaneId::SINGLE,
        validator: validator.clone(),
        peer_id: peer.clone(),
        stake_account: validator.clone(),
        total_stake: iroha_primitives::numeric::Quantity::from(100_u64),
        self_stake: iroha_primitives::numeric::Quantity::from(100_u64),
        metadata: iroha_data_model::metadata::Metadata::default(),
        status: iroha_data_model::nexus::PublicLaneValidatorStatus::Active,
        activation_epoch: None,
        activation_height: None,
        last_reward_epoch: None,
    };
    let mut validators = state.world.public_lane_validators.block();
    validators.insert((iroha_data_model::nexus::LaneId::SINGLE, validator), record);
    validators.commit();
}

#[test]
fn sumeragi_v2_equivocation_validates_exact_proposal_vote_and_timeout_pairs() {
    let fixture = V2EvidenceFixture::new();
    let subject_a = fixture.subject(0x61);
    let subject_b = fixture.subject(0x62);

    let proposal = fixture.payload(wire_v2::SumeragiV2Equivocation::Proposal {
        first: fixture.proposal(subject_a),
        second: fixture.proposal(subject_b),
    });
    validate_v2_equivocation(&proposal).expect("valid double proposal");

    let phase_vote = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: fixture.vote(1, wire_v2::GlobalPhase::Prepare, subject_a),
        second: fixture.vote(1, wire_v2::GlobalPhase::Prepare, subject_b),
    });
    validate_v2_equivocation(&phase_vote).expect("valid double phase vote");

    let timeout = fixture.payload(wire_v2::SumeragiV2Equivocation::TimeoutVote {
        first: fixture.timeout_vote(2, None),
        second: fixture.timeout_vote(2, Some(fixture.prepare_qc(subject_a))),
    });
    validate_v2_equivocation(&timeout).expect("valid double timeout vote");
}

#[test]
fn sumeragi_v2_equivocation_authenticates_vote_origin_and_execution() {
    let fixture = V2EvidenceFixture::new();
    let subject = fixture.subject(0x6a);
    let signer = 1;

    let mut first = fixture.vote(signer, wire_v2::GlobalPhase::Commit, subject);
    first.round = fixture.round(2);
    first.proposal_round = first.round;
    first.signature = fixture.sign(signer, &first.signature_preimage());

    let mut different_origin = first.clone();
    different_origin.proposal_round = fixture.round(1);
    different_origin.signature = fixture.sign(signer, &different_origin.signature_preimage());
    let origin_conflict = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: first.clone(),
        second: different_origin,
    });
    assert_eq!(
        validate_v2_equivocation(&origin_conflict),
        Err(EvidenceValidationError::V2ArtifactInvalid),
        "a vote whose proposal origin differs from its certified round is not canonical evidence"
    );

    let mut different_execution = first.clone();
    different_execution.execution_commitment.post_state_root =
        Hash::new(b"different v2 evidence post state");
    different_execution.signature = fixture.sign(signer, &different_execution.signature_preimage());
    let execution_conflict = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first,
        second: different_execution,
    });
    validate_v2_equivocation(&execution_conflict)
        .expect("different authenticated execution commitments conflict");
}

#[test]
fn sumeragi_v2_equivocation_generic_ingress_anchors_chain_and_roster() {
    let fixture = V2EvidenceFixture::new();
    let peers = fixture
        .context
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect::<Vec<_>>();
    let topology = super::super::network_topology::Topology::new(peers.clone());
    let evidence = Evidence {
        kind: EvidenceKind::SumeragiV2Equivocation,
        payload: EvidencePayload::SumeragiV2Equivocation(fixture.payload(
            wire_v2::SumeragiV2Equivocation::PhaseVote {
                first: fixture.vote(1, wire_v2::GlobalPhase::Prepare, fixture.subject(0x68)),
                second: fixture.vote(1, wire_v2::GlobalPhase::Prepare, fixture.subject(0x69)),
            },
        )),
    };
    let context = EvidenceValidationContext {
        topology: &topology,
        chain_id: &fixture.context.chain_id,
        mode_tag: super::super::consensus::PERMISSIONED_TAG,
        prf_seed: None,
    };
    validate_evidence(&evidence, &context).expect("trusted v2 evidence ingress");

    let shortened_topology =
        super::super::network_topology::Topology::new(peers.into_iter().skip(1));
    let untrusted_roster = EvidenceValidationContext {
        topology: &shortened_topology,
        ..context
    };
    assert_eq!(
        validate_evidence(&evidence, &untrusted_roster),
        Err(EvidenceValidationError::V2ContextInvalid)
    );

    let foreign_chain = ChainId::from("foreign-v2-evidence-chain");
    let wrong_chain = EvidenceValidationContext {
        chain_id: &foreign_chain,
        ..context
    };
    assert_eq!(
        validate_evidence(&evidence, &wrong_chain),
        Err(EvidenceValidationError::V2ContextInvalid)
    );
}

#[test]
fn sumeragi_v2_equivocation_rejects_forgery_wrong_slot_and_duplicates() {
    let fixture = V2EvidenceFixture::new();
    let subject_a = fixture.subject(0x71);
    let subject_b = fixture.subject(0x72);
    let first = fixture.vote(1, wire_v2::GlobalPhase::Commit, subject_a);
    let second = fixture.vote(1, wire_v2::GlobalPhase::Commit, subject_b);

    let duplicate = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: first.clone(),
        second: first.clone(),
    });
    assert_eq!(
        validate_v2_equivocation(&duplicate),
        Err(EvidenceValidationError::V2ArtifactsDoNotConflict)
    );

    let mut forged_pop = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: first.clone(),
        second: second.clone(),
    });
    forged_pop.proofs_of_possession[1][0] ^= 0x80;
    assert_eq!(
        validate_v2_equivocation(&forged_pop),
        Err(EvidenceValidationError::V2ProofOfPossessionInvalid)
    );

    let mut missing_pop = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: first.clone(),
        second: second.clone(),
    });
    missing_pop.proofs_of_possession.pop();
    assert_eq!(
        validate_v2_equivocation(&missing_pop),
        Err(EvidenceValidationError::V2ProofCountMismatch)
    );

    let mut forged_qc = fixture.prepare_qc(subject_a);
    forged_qc.aggregate_signature[0] ^= 0x80;
    let forged_qc = fixture.payload(wire_v2::SumeragiV2Equivocation::TimeoutVote {
        first: fixture.timeout_vote(1, None),
        second: fixture.timeout_vote(1, Some(forged_qc)),
    });
    assert_eq!(
        validate_v2_equivocation(&forged_qc),
        Err(EvidenceValidationError::V2SignatureInvalid)
    );

    let mut forged_signature = second.clone();
    forged_signature.signature[0] ^= 0x80;
    let forged_signature = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: first.clone(),
        second: forged_signature,
    });
    assert_eq!(
        validate_v2_equivocation(&forged_signature),
        Err(EvidenceValidationError::V2SignatureInvalid)
    );

    let mut forged_signer = second.clone();
    forged_signer.signer = 2;
    let forged_signer = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: first.clone(),
        second: forged_signer,
    });
    assert_eq!(
        validate_v2_equivocation(&forged_signer),
        Err(EvidenceValidationError::V2SignerMismatch)
    );

    let mut wrong_round = second.clone();
    wrong_round.round.view = 1;
    let wrong_round = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: first.clone(),
        second: wrong_round,
    });
    assert!(matches!(
        validate_v2_equivocation(&wrong_round),
        Err(EvidenceValidationError::V2ArtifactInvalid | EvidenceValidationError::V2RoundMismatch)
    ));

    let mut wrong_context = second;
    wrong_context.round.context_id =
        wire_v2::HeightContextId(HashOf::from_untyped_unchecked(Hash::prehashed([0xFF; 32])));
    let wrong_context = fixture.payload(wire_v2::SumeragiV2Equivocation::PhaseVote {
        first,
        second: wrong_context,
    });
    assert_eq!(
        validate_v2_equivocation(&wrong_context),
        Err(EvidenceValidationError::V2ArtifactInvalid)
    );
}

#[test]
fn sumeragi_v2_equivocation_persistence_deduplicates_swaps_and_restart_replay() {
    let fixture = V2EvidenceFixture::new();
    let conflict = wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: fixture.vote(1, wire_v2::GlobalPhase::Prepare, fixture.subject(0x81)),
        second: fixture.vote(1, wire_v2::GlobalPhase::Prepare, fixture.subject(0x82)),
    };
    let state = test_state();

    assert!(
        persist_sumeragi_v2_equivocation(
            &state,
            &fixture.context,
            &fixture.proofs,
            conflict.clone(),
        )
        .expect("persist valid v2 evidence")
    );
    assert!(
        !persist_sumeragi_v2_equivocation(
            &state,
            &fixture.context,
            &fixture.proofs,
            swap_v2_conflict(&conflict),
        )
        .expect("swapped replay is valid")
    );
    // A fresh in-memory evidence service after restart still observes the
    // canonical WSV key written by the previous service incarnation.
    assert!(
        !persist_sumeragi_v2_equivocation(&state, &fixture.context, &fixture.proofs, conflict,)
            .expect("exact restart replay is valid")
    );
    let records = state.world.consensus_evidence.view();
    assert_eq!(records.iter().count(), 1);
    let (_, record) = records.iter().next().expect("stored v2 evidence");
    assert_eq!(record.evidence.kind, EvidenceKind::SumeragiV2Equivocation);
}

#[test]
fn v2_admission_validates_without_follower_local_observation() {
    let fixture = V2EvidenceFixture::new();
    let evidence = canonical_v2_phase_vote_evidence(&fixture, 0x91, 0x92);
    let follower = test_state_for_v2_fixture(&fixture);

    let keys = validate_v2_evidence_admissions(&follower, 2, &[evidence.clone()])
        .expect("self-contained exact proof must validate on an unaware follower");
    assert_eq!(keys, vec![v2_evidence_admission_key(&evidence)]);
    assert_eq!(follower.world.consensus_evidence.view().iter().count(), 0);
}

#[test]
fn v2_admission_rejects_noncanonical_duplicate_reordered_and_oversize_batches() {
    let fixture = V2EvidenceFixture::new();
    let state = test_state_for_v2_fixture(&fixture);
    let first = canonical_v2_phase_vote_evidence(&fixture, 0x93, 0x94);
    let second = canonical_v2_phase_vote_evidence(&fixture, 0x95, 0x96);

    let mut noncanonical = first.clone();
    noncanonical.conflict = swap_v2_conflict(&noncanonical.conflict);
    assert_eq!(
        validate_v2_evidence_admissions(&state, 2, &[noncanonical]),
        Err(EvidenceValidationError::V2AdmissionNonCanonical)
    );

    assert_eq!(
        validate_v2_evidence_admissions(&state, 2, &[first.clone(), first.clone()]),
        Err(EvidenceValidationError::V2AdmissionOrder)
    );

    let mut ordered = vec![first.clone(), second];
    ordered.sort_by_key(v2_evidence_admission_key);
    validate_v2_evidence_admissions(&state, 2, &ordered)
        .expect("strictly increasing canonical admission keys");
    ordered.reverse();
    assert_eq!(
        validate_v2_evidence_admissions(&state, 2, &ordered),
        Err(EvidenceValidationError::V2AdmissionOrder)
    );

    let oversized = vec![first; MAX_V2_EVIDENCE_ADMISSIONS_PER_BLOCK + 1];
    assert_eq!(
        validate_v2_evidence_admissions(&state, 2, &oversized),
        Err(EvidenceValidationError::V2AdmissionTooMany)
    );
}

#[test]
fn v2_admission_rejects_forged_foreign_future_stale_and_committed_proofs() {
    let fixture = V2EvidenceFixture::new();
    let state = test_state_for_v2_fixture(&fixture);
    let evidence = canonical_v2_phase_vote_evidence(&fixture, 0x97, 0x98);

    let mut forged = evidence.clone();
    let wire_v2::SumeragiV2Equivocation::PhaseVote { second, .. } = &mut forged.conflict else {
        unreachable!("phase-vote fixture")
    };
    second.signature[0] ^= 0x80;
    forged = canonicalize_v2_equivocation_evidence(&forged);
    assert_eq!(
        validate_v2_evidence_admissions(&state, 2, &[forged]),
        Err(EvidenceValidationError::V2SignatureInvalid)
    );

    let foreign = test_state_for_chain(ChainId::from("foreign-v2-admission-chain"));
    assert_eq!(
        validate_v2_evidence_admissions(&foreign, 2, &[evidence.clone()]),
        Err(EvidenceValidationError::V2AdmissionWrongChain)
    );
    let missing_context = test_state_for_chain(fixture.context.chain_id.clone());
    assert_eq!(
        validate_v2_evidence_admissions(&missing_context, 2, &[evidence.clone()]),
        Err(EvidenceValidationError::V2AdmissionContextUnavailable)
    );
    let mut mismatched_fixture = V2EvidenceFixture::new();
    mismatched_fixture.context.leader_seed = [0xD7; 32];
    mismatched_fixture
        .context
        .validate()
        .expect("mismatched context remains structurally valid");
    let mismatched = canonical_v2_phase_vote_evidence(&mismatched_fixture, 0x97, 0x98);
    assert_eq!(
        validate_v2_evidence_admissions(&state, 2, &[mismatched]),
        Err(EvidenceValidationError::V2AdmissionContextMismatch)
    );
    assert_eq!(
        validate_v2_evidence_admissions(&state, 1, &[evidence.clone()]),
        Err(EvidenceValidationError::V2AdmissionNotPrior)
    );

    let stale_state = test_state_for_v2_fixture_with_horizon(&fixture, 1);
    assert_eq!(
        validate_v2_evidence_admissions(&stale_state, 4, &[evidence.clone()]),
        Err(EvidenceValidationError::V2AdmissionStale)
    );

    let key = v2_evidence_admission_key(&evidence);
    let mut records = state.world.consensus_evidence.block();
    records.insert(
        key,
        EvidenceRecord {
            evidence: canonical_v2_evidence(&evidence),
            recorded_at_height: 2,
            recorded_at_view: 0,
            recorded_at_ms: 20,
            penalty_applied: false,
            penalty_cancelled: false,
            penalty_cancelled_at_height: None,
            penalty_applied_at_height: None,
            consensus_admitted_at_height: Some(2),
        },
    );
    records.commit();
    assert_eq!(
        validate_v2_evidence_admissions(&state, 3, &[evidence]),
        Err(EvidenceValidationError::V2AdmissionAlreadyCommitted)
    );
}

#[test]
fn asymmetric_v2_observation_converges_after_committed_admission() {
    let fixture = V2EvidenceFixture::new();
    let proposer = test_state_for_v2_fixture_with_slashing_delay(&fixture, 1);
    let follower = test_state_for_v2_fixture_with_slashing_delay(&fixture, 1);
    install_v2_finality_for_fixture(&proposer, &fixture);
    install_v2_finality_for_fixture(&follower, &fixture);
    let offender = fixture.context.roster[1].validator.clone();
    add_v2_penalty_validator(&proposer, &offender);
    add_v2_penalty_validator(&follower, &offender);
    let conflict = wire_v2::SumeragiV2Equivocation::PhaseVote {
        first: fixture.vote(1, wire_v2::GlobalPhase::Prepare, fixture.subject(0x99)),
        second: fixture.vote(1, wire_v2::GlobalPhase::Prepare, fixture.subject(0x9A)),
    };
    persist_sumeragi_v2_equivocation(&proposer, &fixture.context, &fixture.proofs, conflict)
        .expect("local exact proof validates");

    let admissions = pending_v2_evidence_admissions(&proposer, 2);
    assert_eq!(admissions.len(), 1);
    assert!(pending_v2_evidence_admissions(&follower, 2).is_empty());
    validate_v2_evidence_admissions(&follower, 2, &admissions)
        .expect("unaware follower revalidates the attached exact proof");

    let proposer_precommit = super::super::penalties::PenaltyApplier::from_committed_state(
        &proposer,
        iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
        #[cfg(feature = "telemetry")]
        None,
        #[cfg(not(feature = "telemetry"))]
        None,
    )
    .derive_npos_consensus_effects(2, Vec::new())
    .expect("derive proposer pre-admission effects");
    let follower_precommit = super::super::penalties::PenaltyApplier::from_committed_state(
        &follower,
        iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
        #[cfg(feature = "telemetry")]
        None,
        #[cfg(not(feature = "telemetry"))]
        None,
    )
    .derive_npos_consensus_effects(2, Vec::new())
    .expect("derive follower pre-admission effects");
    assert_eq!(proposer_precommit.v2_evidence_admissions, admissions);
    assert!(follower_precommit.v2_evidence_admissions.is_empty());
    assert_eq!(
        proposer_precommit.penalty_actions,
        follower_precommit.penalty_actions
    );
    assert!(proposer_precommit.penalty_actions.is_empty());

    apply_v2_admissions_for_test(&proposer, admissions.clone(), 2, 3, 77);
    apply_v2_admissions_for_test(&follower, admissions.clone(), 2, 3, 77);

    let key = v2_evidence_admission_key(&admissions[0]);
    let proposer_record = proposer
        .world
        .consensus_evidence
        .view()
        .get(&key)
        .cloned()
        .expect("proposer committed evidence record");
    let follower_record = follower
        .world
        .consensus_evidence
        .view()
        .get(&key)
        .cloned()
        .expect("follower committed evidence record");
    assert_eq!(proposer_record, follower_record);
    assert_eq!(proposer_record.consensus_admitted_at_height, Some(2));
    assert_eq!(proposer_record.recorded_at_height, 2);
    assert_eq!(proposer_record.recorded_at_view, 3);
    assert_eq!(proposer_record.recorded_at_ms, 77);

    let proposer_same_block = super::super::penalties::PenaltyApplier::from_committed_state(
        &proposer,
        iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
        #[cfg(feature = "telemetry")]
        None,
        #[cfg(not(feature = "telemetry"))]
        None,
    )
    .derive_npos_consensus_effects(2, Vec::new())
    .expect("derive proposer same-height effects");
    assert!(proposer_same_block.penalty_actions.is_empty());

    let proposer_effects = super::super::penalties::PenaltyApplier::from_committed_state(
        &proposer,
        iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
        #[cfg(feature = "telemetry")]
        None,
        #[cfg(not(feature = "telemetry"))]
        None,
    )
    .derive_npos_consensus_effects(3, Vec::new())
    .expect("derive proposer post-admission effects");
    let follower_effects = super::super::penalties::PenaltyApplier::from_committed_state(
        &follower,
        iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
        #[cfg(feature = "telemetry")]
        None,
        #[cfg(not(feature = "telemetry"))]
        None,
    )
    .derive_npos_consensus_effects(3, Vec::new())
    .expect("derive follower post-admission effects");
    assert_eq!(proposer_effects, follower_effects);
    assert!(
        proposer_effects
            .penalty_actions
            .iter()
            .any(|action| matches!(action, NposPenaltyAction::ConsensusSlash(_)))
    );
}

#[test]
fn v2_admission_rejects_same_block_consensus_slash() {
    let fixture = V2EvidenceFixture::new();
    let evidence = canonical_v2_phase_vote_evidence(&fixture, 0x9B, 0x9C);
    let key = v2_evidence_admission_key(&evidence);
    let peer = fixture.context.roster[1].validator.clone();
    let slash =
        NposPenaltyAction::ConsensusSlash(iroha_data_model::consensus::NposConsensusSlashAction {
            evidence_key: key.clone(),
            signer: 1,
            peer_id: peer.clone(),
            lane_id: iroha_data_model::nexus::LaneId::SINGLE,
            validator: iroha_data_model::account::AccountId::new(peer.public_key().clone()),
            slash_id: Hash::new(key.clone()),
            amount: iroha_primitives::numeric::Quantity::from(1_u64),
        });

    assert_eq!(
        validate_v2_admission_penalty_separation(&[key], &[slash]),
        Err(EvidenceValidationError::V2AdmissionSameBlockPenalty)
    );
}

fn state_with_horizon(current_height: u64, horizon: u64) -> State {
    let world = world_with_npos_parameters(SumeragiNposParameters {
        evidence_horizon_blocks: horizon,
        ..SumeragiNposParameters::default()
    });
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    if current_height > 0 {
        let mut hashes = state.block_hashes.block();
        let len =
            usize::try_from(current_height).expect("current height must fit into usize for resize");
        let fill_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xFF; 32]));
        for _ in 0..len {
            hashes.push(fill_hash);
        }
        hashes.commit();
    }
    state
}

#[test]
fn evidence_horizon_formal_gate_configured_matrix() {
    let cases = [
        ("unconfigured horizon", 10, None, Some(0), true),
        ("zero horizon stale", 10, Some(0), Some(0), true),
        ("zero horizon missing subject", 10, Some(0), None, true),
        (
            "missing subject defaults to current",
            10,
            Some(3),
            None,
            true,
        ),
        ("exact lower bound", 10, Some(3), Some(7), true),
        ("below lower bound", 10, Some(3), Some(6), false),
        ("above lower bound", 10, Some(3), Some(8), true),
        ("saturating lower bound", 5, Some(10), Some(0), true),
        ("current zero subject zero", 0, Some(10), Some(0), true),
        ("future subject", 10, Some(3), Some(12), true),
        ("stale when horizon one", 10, Some(1), Some(8), false),
    ];

    for (case, current_height, horizon, subject_height, expected) in cases {
        assert_eq!(
            evidence_within_configured_horizon(current_height, horizon, subject_height),
            expected,
            "{case}"
        );
    }
}

fn sample_double_vote_pair(ctx: &EvidenceTestContext) -> (Vote, Vote) {
    let mut v1 = test_vote(0x80, Phase::Prepare, 11, 5, 3, 2);
    let mut v2 = v1.clone();
    v2.block_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x81; 32]));
    ctx.sign_vote(&mut v1);
    ctx.sign_vote(&mut v2);
    (v1, v2)
}

#[test]
fn evidence_rejects_retired_or_unknown_signature_domains() {
    let mut ctx = test_context();
    ctx.mode_tag = "sumeragi-legacy-permissioned";
    let (v1, v2) = sample_double_vote_pair(&ctx);
    let evidence = check_double_vote(&v1, &v2).expect("conflicting signed votes");

    assert_invalid_evidence_rejected(
        &ctx.validation_context(),
        &evidence,
        EvidenceValidationError::UnsupportedModeTag,
    );
}

fn sample_tx_hash(tag: u8) -> HashOf<SignedTransaction> {
    HashOf::from_untyped_unchecked(Hash::prehashed([tag; Hash::LENGTH]))
}

fn submission_receipt_for(
    ctx: &EvidenceTestContext,
    signer_idx: usize,
    tx_hash: HashOf<SignedTransaction>,
    submitted_at_height: u64,
) -> TransactionSubmissionReceipt {
    let keypair = ctx
        .keypairs
        .get(signer_idx)
        .expect("signer index must be in range for test context");
    let payload = TransactionSubmissionReceiptPayload {
        tx_hash,
        entrypoint_hash: HashOf::from_untyped_unchecked(Hash::from(tx_hash)),
        signed_transaction_hash: Some(tx_hash),
        submitted_at_ms: 1,
        submitted_at_height,
        signer: keypair.public_key().clone(),
    };
    TransactionSubmissionReceipt::sign(payload, keypair)
}

fn submission_receipt_with_invalid_signature(
    ctx: &EvidenceTestContext,
    signer_idx: usize,
    tx_hash: HashOf<SignedTransaction>,
    submitted_at_height: u64,
) -> TransactionSubmissionReceipt {
    let signer_key = ctx
        .keypairs
        .get(signer_idx)
        .expect("signer index must be in range for test context");
    let other_idx = if signer_idx + 1 < ctx.keypairs.len() {
        signer_idx + 1
    } else {
        0
    };
    let signing_key = ctx
        .keypairs
        .get(other_idx)
        .expect("backup signer key exists");
    let payload = TransactionSubmissionReceiptPayload {
        tx_hash,
        entrypoint_hash: HashOf::from_untyped_unchecked(Hash::from(tx_hash)),
        signed_transaction_hash: Some(tx_hash),
        submitted_at_ms: 1,
        submitted_at_height,
        signer: signer_key.public_key().clone(),
    };
    TransactionSubmissionReceipt::sign(payload, signing_key)
}

fn sample_invalid_qc_evidence(
    ctx: &EvidenceTestContext,
    tag: u8,
    height: u64,
    view: u64,
) -> Evidence {
    let validator_set = ctx.topology.as_ref().to_vec();
    let certificate = Qc {
        phase: Phase::Prepare,
        subject_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
            [tag; Hash::LENGTH],
        )),
        parent_state_root: zero_state_root(),
        post_state_root: zero_state_root(),
        height,
        view,
        epoch: 2,
        chain_order_hash: crate::sumeragi::consensus::default_chain_order_hash(),
        rechain_seq: 0,
        mode_tag: ctx.mode_tag.to_string(),
        highest_qc: None,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set,
        aggregate: QcAggregate {
            signers_bitmap: vec![0x01],
            bls_aggregate_signature: vec![tag; 96],
        },
    };
    Evidence {
        kind: EvidenceKind::InvalidQc,
        payload: EvidencePayload::InvalidQc {
            certificate,
            reason: format!("invalid qc {tag}"),
        },
    }
}

fn sample_invalid_proposal_evidence(tag: u8, height: u64, view: u64) -> Evidence {
    let parent_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([tag; Hash::LENGTH]));
    let proposal = Proposal {
        header: ConsensusBlockHeader {
            parent_hash,
            tx_root: Hash::prehashed([tag.wrapping_add(1); Hash::LENGTH]),
            state_root: Hash::prehashed([tag.wrapping_add(2); Hash::LENGTH]),
            proposer: 7,
            height,
            view,
            epoch: 3,
            highest_qc: QcHeaderRef {
                height: height.saturating_sub(1),
                view: view.saturating_sub(1),
                epoch: 3,
                subject_block_hash: parent_hash,
                phase: Phase::Commit,
            },
        },
        payload_hash: Hash::prehashed([tag.wrapping_add(3); Hash::LENGTH]),
    };
    Evidence {
        kind: EvidenceKind::InvalidProposal,
        payload: EvidencePayload::InvalidProposal {
            proposal,
            reason: format!("invalid proposal {tag}"),
        },
    }
}

fn sample_censorship_evidence(
    ctx: &EvidenceTestContext,
    tag: u8,
    submitted_heights: &[u64],
) -> Evidence {
    let tx_hash = sample_tx_hash(tag);
    let receipts = submitted_heights
        .iter()
        .enumerate()
        .map(|(idx, height)| submission_receipt_for(ctx, idx, tx_hash, *height))
        .collect();
    Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship { tx_hash, receipts },
    }
}

enum DoubleVoteMutation {
    None,
    Signer,
    Height,
    View,
    Epoch,
    MissingSignature,
    TruncatedSignature,
}

fn double_vote_with(ctx: &EvidenceTestContext, mutation: DoubleVoteMutation) -> Evidence {
    let (mut v1, mut v2) = sample_double_vote_pair(ctx);
    let resign = match mutation {
        DoubleVoteMutation::None => true,
        DoubleVoteMutation::Signer => {
            v2.signer = v2.signer.saturating_add(1);
            true
        }
        DoubleVoteMutation::Height => {
            v2.height = v2.height.saturating_add(1);
            true
        }
        DoubleVoteMutation::View => {
            v2.view = v2.view.saturating_add(1);
            true
        }
        DoubleVoteMutation::Epoch => {
            v2.epoch = v2.epoch.saturating_add(1);
            true
        }
        DoubleVoteMutation::MissingSignature => {
            v1.bls_sig.clear();
            v2.bls_sig.clear();
            false
        }
        DoubleVoteMutation::TruncatedSignature => {
            v1.bls_sig.truncate(super::MIN_BLS_SIGNATURE_LEN / 2);
            v2.bls_sig.truncate(super::MIN_BLS_SIGNATURE_LEN / 2);
            false
        }
    };
    if resign {
        ctx.sign_vote(&mut v1);
        ctx.sign_vote(&mut v2);
    }
    double_vote_evidence(EvidenceKind::DoublePrepare, v1, v2)
}

fn roundtrip_case_duplicate_signer(ctx: &EvidenceTestContext) -> Evidence {
    double_vote_with(ctx, DoubleVoteMutation::Signer)
}

fn roundtrip_case_conflicting_height(ctx: &EvidenceTestContext) -> Evidence {
    double_vote_with(ctx, DoubleVoteMutation::Height)
}

fn roundtrip_case_conflicting_view(ctx: &EvidenceTestContext) -> Evidence {
    double_vote_with(ctx, DoubleVoteMutation::View)
}

fn roundtrip_case_signature_truncated(ctx: &EvidenceTestContext) -> Evidence {
    double_vote_with(ctx, DoubleVoteMutation::TruncatedSignature)
}

fn roundtrip_case_mixed_manifest_payload(ctx: &EvidenceTestContext) -> Evidence {
    let (v1, v2) = sample_double_vote_pair(ctx);
    double_vote_evidence(EvidenceKind::InvalidQc, v1, v2)
}

#[allow(clippy::too_many_lines)]
fn mismatched_payload_cases(ctx: &EvidenceTestContext) -> Vec<EvidenceCase> {
    let (v1, v2) = sample_double_vote_pair(ctx);
    let double_vote_payload = EvidencePayload::DoubleVote { v1, v2 };

    let validator_set = ctx.topology.as_ref().to_vec();
    let zero_root = zero_state_root();
    let qc = Qc {
        phase: Phase::Prepare,
        subject_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
            [0xC0; 32],
        )),
        parent_state_root: zero_root,
        post_state_root: zero_root,
        height: 21,
        view: 5,
        epoch: 2,
        chain_order_hash: crate::sumeragi::consensus::default_chain_order_hash(),
        rechain_seq: 0,
        mode_tag: ctx.mode_tag.to_string(),
        highest_qc: None,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set,
        aggregate: QcAggregate {
            signers_bitmap: vec![0x01],
            bls_aggregate_signature: vec![0xC1; 96],
        },
    };
    let invalid_qc_payload = EvidencePayload::InvalidQc {
        certificate: qc,
        reason: "forged QC payload variant".to_owned(),
    };

    let proposal = Proposal {
        header: ConsensusBlockHeader {
            parent_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xC2; 32])),
            tx_root: Hash::prehashed([0xC3; 32]),
            state_root: Hash::prehashed([0xC4; 32]),
            proposer: 6,
            height: 44,
            view: 9,
            epoch: 3,
            highest_qc: QcHeaderRef {
                height: 43,
                view: 8,
                epoch: 3,
                subject_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                    [0xC5; 32],
                )),
                phase: Phase::Commit,
            },
        },
        payload_hash: Hash::prehashed([0xC6; 32]),
    };
    let invalid_proposal_payload = EvidencePayload::InvalidProposal {
        proposal,
        reason: "forged proposal payload variant".to_owned(),
    };

    let censorship_payload = EvidencePayload::Censorship {
        tx_hash: sample_tx_hash(0xCC),
        receipts: Vec::new(),
    };

    let expected = EvidenceValidationError::KindPayloadMismatch;

    vec![
        (
            EvidenceKind::InvalidQc,
            double_vote_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::InvalidProposal,
            double_vote_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::DoublePrepare,
            invalid_qc_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::DoubleCommit,
            invalid_qc_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::DoublePrepare,
            invalid_proposal_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::DoubleCommit,
            invalid_proposal_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::InvalidQc,
            invalid_proposal_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::InvalidProposal,
            invalid_qc_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::Censorship,
            invalid_qc_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::InvalidQc,
            censorship_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::InvalidQc,
            invalid_proposal_payload.clone(),
            expected,
        ),
        (
            EvidenceKind::InvalidProposal,
            invalid_qc_payload.clone(),
            expected,
        ),
    ]
}

fn assert_invalid_evidence_rejected(
    context: &EvidenceValidationContext<'_>,
    evidence: &Evidence,
    expected_error: EvidenceValidationError,
) {
    let encoded = evidence.encode();
    let mut slice = encoded.as_slice();
    let decoded = Evidence::decode(&mut slice).expect("invalid evidence payload must decode");
    assert_eq!(
        decoded, *evidence,
        "encoded/decoded evidence should roundtrip without mutation"
    );
    let evidence = decoded;
    let key = evidence_key(&evidence);

    assert_eq!(validate_evidence(&evidence, context), Err(expected_error));

    let mut store = EvidenceStore::new();
    assert!(
        !store.insert(&evidence, context),
        "EvidenceStore must reject {expected_error:?}"
    );
    assert!(store.entries.is_empty());

    let state = test_state();
    assert!(
        !persist_record(&state, &evidence, context),
        "persist_record must reject {expected_error:?}"
    );
    let view = state.world.consensus_evidence.view();
    assert_eq!(view.iter().count(), 0);
    assert!(
        view.get(&key).is_none(),
        "rejected evidence must not expose a staking lookup key"
    );
}

fn assert_validation_case(
    context: &EvidenceValidationContext<'_>,
    case: &str,
    evidence: Evidence,
    expected: Result<(), EvidenceValidationError>,
) {
    assert_eq!(validate_evidence(&evidence, context), expected, "{case}");
}

fn rotated_peer_at(ctx: &EvidenceTestContext, height: u64, view: u64, signer: u32) -> PeerId {
    let rotated = super::archival_topology_for_view(
        &ctx.topology,
        height,
        view,
        ctx.mode_tag,
        Some(ctx.prf_seed),
    );
    rotated
        .as_ref()
        .get(usize::try_from(signer).expect("signer index fits usize"))
        .expect("signer index must be present in rotated topology")
        .clone()
}

#[test]
#[allow(clippy::too_many_lines)]
fn evidence_canonicalization_formal_gate_key_order_and_payload_matrix() {
    let ctx = test_context();
    let (prepare_left, prepare_right) = sample_double_vote_pair(&ctx);
    let prepare_ordered = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        prepare_left.clone(),
        prepare_right.clone(),
    );
    let prepare_swapped =
        double_vote_evidence(EvidenceKind::DoublePrepare, prepare_right, prepare_left);
    assert_eq!(
        evidence_key(&prepare_ordered),
        evidence_key(&prepare_swapped)
    );

    let (mut cross_prepare, mut cross_commit) = sample_double_vote_pair(&ctx);
    cross_prepare.phase = Phase::Prepare;
    cross_commit.phase = Phase::Commit;
    ctx.sign_vote(&mut cross_prepare);
    ctx.sign_vote(&mut cross_commit);
    let cross_phase = double_vote_evidence(
        EvidenceKind::DoubleCommit,
        cross_prepare.clone(),
        cross_commit.clone(),
    );
    let cross_phase_swapped =
        double_vote_evidence(EvidenceKind::DoubleCommit, cross_commit, cross_prepare);
    assert_eq!(
        evidence_key(&cross_phase),
        evidence_key(&cross_phase_swapped)
    );

    let (mut root_left, mut root_right) = sample_double_vote_pair(&ctx);
    root_left.phase = Phase::Commit;
    root_right.phase = Phase::Commit;
    root_right.block_hash = root_left.block_hash;
    root_left.parent_state_root = Hash::prehashed([0x41; Hash::LENGTH]);
    root_left.post_state_root = Hash::prehashed([0x42; Hash::LENGTH]);
    root_right.parent_state_root = Hash::prehashed([0x43; Hash::LENGTH]);
    root_right.post_state_root = Hash::prehashed([0x44; Hash::LENGTH]);
    ctx.sign_vote(&mut root_left);
    ctx.sign_vote(&mut root_right);
    let root_conflict = double_vote_evidence(
        EvidenceKind::DoubleCommit,
        root_left.clone(),
        root_right.clone(),
    );
    let root_conflict_swapped =
        double_vote_evidence(EvidenceKind::DoubleCommit, root_right, root_left);
    assert_eq!(
        evidence_key(&root_conflict),
        evidence_key(&root_conflict_swapped)
    );

    let censorship = sample_censorship_evidence(&ctx, 0xE0, &[6, 12, 9, 15]);
    let EvidencePayload::Censorship { tx_hash, receipts } = &censorship.payload else {
        panic!("sample_censorship_evidence must produce censorship payload");
    };
    let mut reversed_receipts = receipts.clone();
    reversed_receipts.reverse();
    let censorship_swapped = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash: *tx_hash,
            receipts: reversed_receipts,
        },
    };
    assert_eq!(evidence_key(&censorship), evidence_key(&censorship_swapped));

    let mut duplicate_receipts = receipts.clone();
    duplicate_receipts.push(
        receipts
            .first()
            .expect("censorship sample must contain receipts")
            .clone(),
    );
    let censorship_with_duplicate = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash: *tx_hash,
            receipts: duplicate_receipts,
        },
    };
    assert_ne!(
        evidence_key(&censorship),
        evidence_key(&censorship_with_duplicate),
        "canonicalization must sort receipts without collapsing duplicate payloads"
    );

    let wrong_kind = Evidence {
        kind: EvidenceKind::InvalidQc,
        payload: censorship.payload.clone(),
    };
    assert_ne!(
        evidence_key(&censorship),
        evidence_key(&wrong_kind),
        "deduplication keys must bind the evidence kind"
    );

    let invalid_qc = sample_invalid_qc_evidence(&ctx, 0xB0, 21, 3);
    assert_eq!(canonicalize_evidence(&invalid_qc), invalid_qc);

    let invalid_proposal = sample_invalid_proposal_evidence(0xB1, 22, 4);
    assert_eq!(canonicalize_evidence(&invalid_proposal), invalid_proposal);
}

#[test]
#[allow(clippy::too_many_lines)]
fn evidence_canonicalization_formal_gate_subject_and_block_refs_matrix() {
    let ctx = test_context();
    let (subject_first, mut subject_second) = sample_double_vote_pair(&ctx);
    subject_second.height = subject_first.height + 8;
    subject_second.view = subject_first.view + 2;
    let subject_probe = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        subject_first.clone(),
        subject_second,
    );
    assert_eq!(
        evidence_subject_height_view(&subject_probe),
        (Some(subject_first.height), Some(subject_first.view)),
        "double-vote subject extraction is anchored to the first canonical vote"
    );

    let invalid_qc = sample_invalid_qc_evidence(&ctx, 0xC0, 31, 7);
    assert_eq!(
        evidence_subject_height_view(&invalid_qc),
        (Some(31), Some(7))
    );

    let invalid_proposal = sample_invalid_proposal_evidence(0xC1, 32, 8);
    assert_eq!(
        evidence_subject_height_view(&invalid_proposal),
        (Some(32), Some(8))
    );

    let empty_censorship = Evidence {
        kind: EvidenceKind::Censorship,
        payload: EvidencePayload::Censorship {
            tx_hash: sample_tx_hash(0xC2),
            receipts: Vec::new(),
        },
    };
    assert_eq!(
        evidence_subject_height_view(&empty_censorship),
        (None, None)
    );

    let censorship = sample_censorship_evidence(&ctx, 0xC3, &[9, 13, 11, 10]);
    assert_eq!(evidence_subject_height_view(&censorship), (Some(13), None));

    let (ref_left, ref_right) = sample_double_vote_pair(&ctx);
    let double_refs = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        ref_left.clone(),
        ref_right.clone(),
    );
    assert_eq!(
        evidence_block_refs(&double_refs),
        vec![
            (ref_left.height, ref_left.block_hash),
            (ref_right.height, ref_right.block_hash),
        ]
    );

    let (mut root_left, mut root_right) = sample_double_vote_pair(&ctx);
    root_left.phase = Phase::Commit;
    root_right.phase = Phase::Commit;
    root_right.block_hash = root_left.block_hash;
    root_right.parent_state_root = Hash::prehashed([0x52; Hash::LENGTH]);
    root_right.post_state_root = Hash::prehashed([0x53; Hash::LENGTH]);
    let root_conflict =
        double_vote_evidence(EvidenceKind::DoubleCommit, root_left.clone(), root_right);
    assert_eq!(
        evidence_block_refs(&root_conflict),
        vec![(root_left.height, root_left.block_hash)],
        "same-hash root conflicts should not duplicate block references"
    );

    let EvidencePayload::InvalidQc { certificate, .. } = &invalid_qc.payload else {
        panic!("sample_invalid_qc_evidence must produce invalid QC payload");
    };
    assert_eq!(
        evidence_block_refs(&invalid_qc),
        vec![(certificate.height, certificate.subject_block_hash)]
    );
    assert!(evidence_block_refs(&invalid_proposal).is_empty());
    assert!(evidence_block_refs(&censorship).is_empty());
}

#[test]
#[allow(clippy::too_many_lines)]
fn evidence_canonicalization_formal_gate_store_and_persist_metadata() {
    let ctx = test_context();
    let context = ctx.validation_context();
    let (first, second) = sample_double_vote_pair(&ctx);
    let swapped = double_vote_evidence(EvidenceKind::DoublePrepare, second.clone(), first.clone());
    let canonical = canonicalize_evidence(&swapped);

    let mut store = EvidenceStore::new();
    assert!(store.insert(&swapped, &context));
    assert_eq!(store.entries.len(), 1);
    assert_eq!(
        store
            .entries
            .values()
            .next()
            .expect("store should retain inserted evidence"),
        &canonical
    );
    assert!(
        !store.insert(&canonical, &context),
        "canonical duplicate should not insert"
    );
    assert!(
        !store.insert(&swapped, &context),
        "swapped duplicate should not insert"
    );

    let (mut invalid_left, mut invalid_right) = sample_double_vote_pair(&ctx);
    invalid_right.block_hash = invalid_left.block_hash;
    ctx.sign_vote(&mut invalid_left);
    ctx.sign_vote(&mut invalid_right);
    let invalid = double_vote_evidence(EvidenceKind::DoublePrepare, invalid_left, invalid_right);
    assert!(
        !store.insert(&invalid, &context),
        "invalid evidence must be rejected before deduplication"
    );
    assert_eq!(store.entries.len(), 1);

    let (new_left, mut new_right) = sample_double_vote_pair(&ctx);
    new_right.block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x95; Hash::LENGTH]));
    ctx.sign_vote(&mut new_right);
    let new_valid = double_vote_evidence(EvidenceKind::DoublePrepare, new_left, new_right);
    assert!(store.insert(&new_valid, &context));
    assert_eq!(store.entries.len(), 2);

    let state = test_state();
    assert!(persist_record(&state, &swapped, &context));
    assert!(
        !persist_record(&state, &canonical, &context),
        "canonical duplicate should not persist"
    );
    assert!(
        !persist_record(&state, &swapped, &context),
        "swapped duplicate should not persist"
    );
    let view = state.world.consensus_evidence.view();
    let stored: Vec<_> = view.iter().map(|(_, record)| record.clone()).collect();
    assert_eq!(stored.len(), 1);
    let record = &stored[0];
    assert_eq!(record.evidence, canonical);
    assert_eq!(record.recorded_at_height, first.height);
    assert_eq!(record.recorded_at_view, first.view);
    assert!(!record.penalty_applied);
    assert!(!record.penalty_cancelled);
    assert_eq!(record.penalty_applied_at_height, None);
    assert_eq!(record.penalty_cancelled_at_height, None);

    let invalid_state = test_state();
    assert!(!persist_record(&invalid_state, &invalid, &context));
    assert_eq!(
        invalid_state.world.consensus_evidence.view().iter().count(),
        0
    );

    let censorship = sample_censorship_evidence(&ctx, 0xD4, &[8, 13, 11, 10]);
    let canonical_censorship = canonicalize_evidence(&censorship);
    let censorship_state = test_state();
    assert!(persist_record(&censorship_state, &censorship, &context));
    let view = censorship_state.world.consensus_evidence.view();
    let stored: Vec<_> = view.iter().map(|(_, record)| record.clone()).collect();
    assert_eq!(stored.len(), 1);
    let record = &stored[0];
    assert_eq!(record.evidence, canonical_censorship);
    assert_eq!(record.recorded_at_height, 13);
    assert_eq!(record.recorded_at_view, 0);
    assert!(!record.penalty_applied);
    assert!(!record.penalty_cancelled);
    assert_eq!(record.penalty_applied_at_height, None);
    assert_eq!(record.penalty_cancelled_at_height, None);
}

#[test]
#[allow(clippy::too_many_lines)]
fn evidence_validation_formal_gate_kind_and_double_vote_matrix() {
    let ctx = test_context();
    let context = ctx.validation_context();

    assert_validation_case(
        &context,
        "invalid_qc_without_typed_proof",
        sample_invalid_qc_evidence(&ctx, 0x61, 11, 2),
        Err(EvidenceValidationError::UnverifiableInvalidQc),
    );

    let invalid_qc_payload = sample_invalid_qc_evidence(&ctx, 0x62, 12, 3).payload;
    assert_validation_case(
        &context,
        "kind_mismatch_double_kind_invalid_qc_payload",
        Evidence {
            kind: EvidenceKind::DoublePrepare,
            payload: invalid_qc_payload,
        },
        Err(EvidenceValidationError::KindPayloadMismatch),
    );

    let (double_left, double_right) = sample_double_vote_pair(&ctx);
    assert_validation_case(
        &context,
        "kind_mismatch_invalid_qc_kind_double_payload",
        double_vote_evidence(
            EvidenceKind::InvalidQc,
            double_left.clone(),
            double_right.clone(),
        ),
        Err(EvidenceValidationError::KindPayloadMismatch),
    );

    let proposal_payload = sample_invalid_proposal_evidence(0x63, 13, 4).payload;
    assert_validation_case(
        &context,
        "kind_mismatch_censorship_kind_proposal_payload",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: proposal_payload,
        },
        Err(EvidenceValidationError::KindPayloadMismatch),
    );

    assert_validation_case(
        &context,
        "double_prepare_valid",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            double_right.clone(),
        ),
        Ok(()),
    );

    let (mut commit_left, mut commit_right) = sample_double_vote_pair(&ctx);
    commit_left.phase = Phase::Commit;
    commit_right.phase = Phase::Commit;
    ctx.sign_vote(&mut commit_left);
    ctx.sign_vote(&mut commit_right);
    assert_validation_case(
        &context,
        "double_commit_block_valid",
        double_vote_evidence(
            EvidenceKind::DoubleCommit,
            commit_left.clone(),
            commit_right.clone(),
        ),
        Ok(()),
    );

    let (mut root_left, mut root_right) = sample_double_vote_pair(&ctx);
    root_left.phase = Phase::Commit;
    root_right.phase = Phase::Commit;
    root_right.block_hash = root_left.block_hash;
    root_right.parent_state_root = Hash::prehashed([0x71; Hash::LENGTH]);
    root_right.post_state_root = Hash::prehashed([0x72; Hash::LENGTH]);
    ctx.sign_vote(&mut root_left);
    ctx.sign_vote(&mut root_right);
    assert_validation_case(
        &context,
        "double_commit_root_valid",
        double_vote_evidence(
            EvidenceKind::DoubleCommit,
            root_left.clone(),
            root_right.clone(),
        ),
        Ok(()),
    );

    let (mut cross_prepare, mut cross_commit) = sample_double_vote_pair(&ctx);
    cross_prepare.phase = Phase::Prepare;
    cross_commit.phase = Phase::Commit;
    ctx.sign_vote(&mut cross_prepare);
    ctx.sign_vote(&mut cross_commit);
    assert_validation_case(
        &context,
        "double_cross_phase_valid",
        double_vote_evidence(EvidenceKind::DoubleCommit, cross_prepare, cross_commit),
        Ok(()),
    );

    let mut missing_sig = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        double_left.clone(),
        double_right.clone(),
    );
    if let EvidencePayload::DoubleVote { v1, v2 } = &mut missing_sig.payload {
        v1.bls_sig.clear();
        v2.bls_sig.clear();
    }
    assert_validation_case(
        &context,
        "double_missing_signature",
        missing_sig,
        Err(EvidenceValidationError::SignatureMissing),
    );

    let mut truncated_sig = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        double_left.clone(),
        double_right.clone(),
    );
    if let EvidencePayload::DoubleVote { v1, v2 } = &mut truncated_sig.payload {
        v1.bls_sig.truncate(super::MIN_BLS_SIGNATURE_LEN / 2);
        v2.bls_sig.truncate(super::MIN_BLS_SIGNATURE_LEN / 2);
    }
    assert_validation_case(
        &context,
        "double_truncated_signature",
        truncated_sig,
        Err(EvidenceValidationError::SignatureTruncated),
    );

    let mut all_zero_sig = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        double_left.clone(),
        double_right.clone(),
    );
    if let EvidencePayload::DoubleVote { v1, v2 } = &mut all_zero_sig.payload {
        v1.bls_sig = vec![0_u8; super::MIN_BLS_SIGNATURE_LEN];
        v2.bls_sig = vec![0_u8; super::MIN_BLS_SIGNATURE_LEN];
    }
    assert_validation_case(
        &context,
        "double_all_zero_signature_material",
        all_zero_sig,
        Err(EvidenceValidationError::SignatureInvalid),
    );

    let mut bad_phase_right = double_right.clone();
    bad_phase_right.phase = Phase::NewView;
    assert_validation_case(
        &context,
        "double_bad_phase_pair",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            bad_phase_right,
        ),
        Err(EvidenceValidationError::PhaseMismatch),
    );

    let mut height_mismatch_right = double_right.clone();
    height_mismatch_right.height += 1;
    ctx.sign_vote(&mut height_mismatch_right);
    assert_validation_case(
        &context,
        "double_height_mismatch",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            height_mismatch_right,
        ),
        Err(EvidenceValidationError::HeightMismatch),
    );

    let mut view_mismatch_right = double_right.clone();
    view_mismatch_right.view += 1;
    ctx.sign_vote(&mut view_mismatch_right);
    assert_validation_case(
        &context,
        "double_view_mismatch",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            view_mismatch_right,
        ),
        Err(EvidenceValidationError::ViewMismatch),
    );

    let mut epoch_mismatch_right = double_right.clone();
    epoch_mismatch_right.epoch += 1;
    ctx.sign_vote(&mut epoch_mismatch_right);
    assert_validation_case(
        &context,
        "double_epoch_mismatch",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            epoch_mismatch_right,
        ),
        Err(EvidenceValidationError::EpochMismatch),
    );

    let mut signer_mismatch_right = double_right.clone();
    signer_mismatch_right.signer += 1;
    ctx.sign_vote(&mut signer_mismatch_right);
    assert_validation_case(
        &context,
        "double_signer_mismatch",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            signer_mismatch_right,
        ),
        Err(EvidenceValidationError::SignerMismatch),
    );

    let mut same_hash_prepare_right = double_right.clone();
    same_hash_prepare_right.block_hash = double_left.block_hash;
    ctx.sign_vote(&mut same_hash_prepare_right);
    assert_validation_case(
        &context,
        "double_same_hash_prepare",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            same_hash_prepare_right,
        ),
        Err(EvidenceValidationError::BlockHashMatch),
    );

    let mut same_roots_commit_right = commit_right.clone();
    same_roots_commit_right.block_hash = commit_left.block_hash;
    same_roots_commit_right.parent_state_root = commit_left.parent_state_root;
    same_roots_commit_right.post_state_root = commit_left.post_state_root;
    ctx.sign_vote(&mut same_roots_commit_right);
    assert_validation_case(
        &context,
        "double_same_hash_commit_same_roots",
        double_vote_evidence(
            EvidenceKind::DoubleCommit,
            commit_left.clone(),
            same_roots_commit_right,
        ),
        Err(EvidenceValidationError::BlockHashMatch),
    );

    assert_validation_case(
        &context,
        "double_prepare_kind_for_commit",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            commit_left.clone(),
            commit_right.clone(),
        ),
        Err(EvidenceValidationError::PhaseKindMismatch),
    );
    assert_validation_case(
        &context,
        "double_commit_kind_for_prepare",
        double_vote_evidence(
            EvidenceKind::DoubleCommit,
            double_left.clone(),
            double_right.clone(),
        ),
        Err(EvidenceValidationError::PhaseKindMismatch),
    );

    let mut invalid_signature = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        double_left.clone(),
        double_right.clone(),
    );
    if let EvidencePayload::DoubleVote { v1, v2 } = &mut invalid_signature.payload {
        v1.bls_sig[0] ^= 0x5A;
        v2.bls_sig[0] ^= 0xA5;
    }
    assert_validation_case(
        &context,
        "double_signature_invalid",
        invalid_signature,
        Err(EvidenceValidationError::SignatureInvalid),
    );

    let mut missing_precedence = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        double_left.clone(),
        double_right.clone(),
    );
    if let EvidencePayload::DoubleVote { v1, v2 } = &mut missing_precedence.payload {
        v1.bls_sig.clear();
        v2.height += 1;
    }
    assert_validation_case(
        &context,
        "double_missing_signature_precedes_height",
        missing_precedence,
        Err(EvidenceValidationError::SignatureMissing),
    );

    let mut truncated_precedence = double_vote_evidence(
        EvidenceKind::DoublePrepare,
        double_left.clone(),
        double_right.clone(),
    );
    if let EvidencePayload::DoubleVote { v1, v2 } = &mut truncated_precedence.payload {
        v1.bls_sig.truncate(super::MIN_BLS_SIGNATURE_LEN / 2);
        v2.phase = Phase::NewView;
    }
    assert_validation_case(
        &context,
        "double_truncated_signature_precedes_phase",
        truncated_precedence,
        Err(EvidenceValidationError::SignatureTruncated),
    );

    let mut phase_precedence_right = double_right.clone();
    phase_precedence_right.phase = Phase::NewView;
    phase_precedence_right.height += 1;
    assert_validation_case(
        &context,
        "double_phase_precedes_height",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            phase_precedence_right,
        ),
        Err(EvidenceValidationError::PhaseMismatch),
    );

    let mut height_precedence_right = double_right.clone();
    height_precedence_right.height += 1;
    height_precedence_right.epoch += 1;
    ctx.sign_vote(&mut height_precedence_right);
    assert_validation_case(
        &context,
        "double_height_precedes_epoch",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            height_precedence_right,
        ),
        Err(EvidenceValidationError::HeightMismatch),
    );

    let mut epoch_precedence_right = double_right.clone();
    epoch_precedence_right.epoch += 1;
    epoch_precedence_right.signer += 1;
    ctx.sign_vote(&mut epoch_precedence_right);
    assert_validation_case(
        &context,
        "double_epoch_precedes_signer",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left.clone(),
            epoch_precedence_right,
        ),
        Err(EvidenceValidationError::EpochMismatch),
    );

    let mut signer_precedence_right = double_right;
    signer_precedence_right.signer += 1;
    signer_precedence_right.block_hash = double_left.block_hash;
    ctx.sign_vote(&mut signer_precedence_right);
    assert_validation_case(
        &context,
        "double_signer_precedes_block",
        double_vote_evidence(
            EvidenceKind::DoublePrepare,
            double_left,
            signer_precedence_right,
        ),
        Err(EvidenceValidationError::SignerMismatch),
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn unverifiable_proposal_claims_fail_closed_without_typed_proofs() {
    let ctx = test_context();
    let context = ctx.validation_context();

    assert_validation_case(
        &context,
        "structurally_plausible_proposal_claim",
        sample_invalid_proposal_evidence(0x80, 51, 5),
        Err(EvidenceValidationError::UnverifiableInvalidProposal),
    );

    let mut equal_height = sample_invalid_proposal_evidence(0x81, 51, 5);
    if let EvidencePayload::InvalidProposal { proposal, .. } = &mut equal_height.payload {
        proposal.header.height = proposal.header.highest_qc.height;
    }
    assert_validation_case(
        &context,
        "proposal_equal_height",
        equal_height,
        Err(EvidenceValidationError::UnverifiableInvalidProposal),
    );

    let mut lower_height = sample_invalid_proposal_evidence(0x82, 51, 5);
    if let EvidencePayload::InvalidProposal { proposal, .. } = &mut lower_height.payload {
        proposal.header.height = proposal.header.highest_qc.height.saturating_sub(1);
    }
    assert_validation_case(
        &context,
        "proposal_lower_height",
        lower_height,
        Err(EvidenceValidationError::UnverifiableInvalidProposal),
    );

    let mut parent_mismatch = sample_invalid_proposal_evidence(0x83, 51, 5);
    if let EvidencePayload::InvalidProposal { proposal, .. } = &mut parent_mismatch.payload {
        proposal.header.parent_hash =
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x84; Hash::LENGTH]));
    }
    assert_validation_case(
        &context,
        "proposal_parent_mismatch",
        parent_mismatch,
        Err(EvidenceValidationError::UnverifiableInvalidProposal),
    );

    let mut height_parent_precedence = sample_invalid_proposal_evidence(0x85, 51, 5);
    if let EvidencePayload::InvalidProposal { proposal, .. } = &mut height_parent_precedence.payload
    {
        proposal.header.height = proposal.header.highest_qc.height;
        proposal.header.parent_hash =
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x86; Hash::LENGTH]));
    }
    assert_validation_case(
        &context,
        "proposal_height_parent_precedence",
        height_parent_precedence,
        Err(EvidenceValidationError::UnverifiableInvalidProposal),
    );

    let mut view_reset = sample_invalid_proposal_evidence(0x87, 51, 0);
    if let EvidencePayload::InvalidProposal { proposal, .. } = &mut view_reset.payload {
        proposal.header.view = 0;
        proposal.header.highest_qc.view = 12;
    }
    assert_validation_case(
        &context,
        "proposal_view_reset_is_not_an_invalidity_proof",
        view_reset,
        Err(EvidenceValidationError::UnverifiableInvalidProposal),
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn evidence_validation_formal_gate_censorship_matrix() {
    let ctx = EvidenceTestContext::new(4);
    let context = ctx.validation_context();
    let tx_hash = sample_tx_hash(0x91);
    let required = ctx.topology.min_votes_for_view_change();
    let exact_receipts: Vec<_> = (0..required)
        .map(|idx| submission_receipt_for(&ctx, idx, tx_hash, 10))
        .collect();
    assert_validation_case(
        &context,
        "censorship_valid_exact_quorum",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: exact_receipts.clone(),
            },
        },
        Ok(()),
    );

    let mut extra_duplicate = exact_receipts.clone();
    extra_duplicate.push(
        exact_receipts
            .first()
            .expect("exact quorum sample must have a receipt")
            .clone(),
    );
    assert_validation_case(
        &context,
        "censorship_valid_extra_duplicate",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: extra_duplicate,
            },
        },
        Ok(()),
    );

    assert_validation_case(
        &context,
        "censorship_empty",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: Vec::new(),
            },
        },
        Err(EvidenceValidationError::ReceiptMissing),
    );

    let receipt = submission_receipt_for(&ctx, 0, tx_hash, 10);
    assert_validation_case(
        &context,
        "censorship_tx_mismatch",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash: sample_tx_hash(0x92),
                receipts: vec![receipt.clone()],
            },
        },
        Err(EvidenceValidationError::ReceiptTxHashMismatch),
    );

    let outsider = checked_bls_keypair();
    let outsider_payload = TransactionSubmissionReceiptPayload {
        tx_hash,
        entrypoint_hash: HashOf::from_untyped_unchecked(Hash::from(tx_hash)),
        signed_transaction_hash: Some(tx_hash),
        submitted_at_ms: 1,
        submitted_at_height: 10,
        signer: outsider.public_key().clone(),
    };
    assert_validation_case(
        &context,
        "censorship_signer_out",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: vec![TransactionSubmissionReceipt::sign(
                    outsider_payload.clone(),
                    &outsider,
                )],
            },
        },
        Err(EvidenceValidationError::ReceiptSignerOutOfTopology),
    );

    assert_validation_case(
        &context,
        "censorship_bad_signature",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: vec![submission_receipt_with_invalid_signature(
                    &ctx, 0, tx_hash, 10,
                )],
            },
        },
        Err(EvidenceValidationError::ReceiptSignatureInvalid),
    );

    assert_validation_case(
        &context,
        "censorship_duplicate_below_quorum",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: vec![receipt.clone(), receipt],
            },
        },
        Err(EvidenceValidationError::ReceiptQuorumMissing),
    );

    let larger_ctx = EvidenceTestContext::new(7);
    let larger_context = larger_ctx.validation_context();
    let larger_tx_hash = sample_tx_hash(0x93);
    let two_unique_receipts = vec![
        submission_receipt_for(&larger_ctx, 0, larger_tx_hash, 10),
        submission_receipt_for(&larger_ctx, 1, larger_tx_hash, 10),
    ];
    assert_validation_case(
        &larger_context,
        "censorship_two_unique_below_quorum",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash: larger_tx_hash,
                receipts: two_unique_receipts,
            },
        },
        Err(EvidenceValidationError::ReceiptQuorumMissing),
    );

    assert_validation_case(
        &context,
        "censorship_tx_mismatch_precedes_quorum",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash: sample_tx_hash(0x94),
                receipts: vec![submission_receipt_for(&ctx, 0, tx_hash, 10)],
            },
        },
        Err(EvidenceValidationError::ReceiptTxHashMismatch),
    );

    let outsider_bad_sig_receipt =
        TransactionSubmissionReceipt::sign(outsider_payload, &ctx.keypairs[0]);
    assert_validation_case(
        &context,
        "censorship_outsider_precedes_signature",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: vec![outsider_bad_sig_receipt],
            },
        },
        Err(EvidenceValidationError::ReceiptSignerOutOfTopology),
    );

    assert_validation_case(
        &context,
        "censorship_signature_precedes_quorum",
        Evidence {
            kind: EvidenceKind::Censorship,
            payload: EvidencePayload::Censorship {
                tx_hash,
                receipts: vec![submission_receipt_with_invalid_signature(
                    &ctx, 0, tx_hash, 10,
                )],
            },
        },
        Err(EvidenceValidationError::ReceiptSignatureInvalid),
    );
}
