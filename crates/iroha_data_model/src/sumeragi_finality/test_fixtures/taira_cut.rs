//! Synthetic current blocks above a cut of the original Taira network. For tests only.
//!
//! The last archived block A is the public original at height 31. The keys of its validators are
//! not available to tests, and it lies in the genesis epoch. So this fixture lets checkpoints
//! over its own exact cut expect another schedule at A. That schedule has the shape of the real
//! network: A lies in the middle of a later epoch, and the archived block that opened this epoch
//! froze an election which A leaves open.
//!
//! | Height | Epoch | What |
//! |---|---|---|
//! | 29 | 0 | archived, opens epoch 1 and freezes the election for epoch 2 |
//! | 31 | 1 | A, the last archived block |
//! | 32 | 1 | A+1, the first current block |
//! | 34 | 1 | boundary: the elected committee takes over |
//! | 35 | 2 | first block of the new committee |
//! | 37 | 2 | boundary: the committee stays |
//! | 38 | 3 | first block of the next epoch |
//!
//! Certificates, availability and the epoch chain are genuine and pass the ordinary verifier.
//! Execution results, the pulses and the block at 29 are synthetic.

use super::*;
use crate::{
    account::AccountId,
    block::{BlockSignatures, builder::BlockBuilder, consensus::SumeragiRootScope},
    consensus::{
        FinalizedGlobalThresholdBeaconPulseV1 as Pulse, GLOBAL_THRESHOLD_BEACON_VERSION_V1,
        GlobalThresholdBeaconChainAnchorV1, GlobalThresholdBeaconPulseContextV1,
    },
    isi::Log,
    level::Level,
    nexus::{ValidatorCommitteePreparationV1, ValidatorElectionPolicyV1},
    parameter::system::{ConsensusMode, SumeragiNposParameters},
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorCommitteeMemberV1,
        ValidatorEpochAuthorizationV1, ValidatorEpochBoundaryV1, ValidatorEpochDecisionV1,
    },
    sumeragi_finality::taira_history::{
        TairaEncodingBoundaryV1, TairaOriginV1,
        checkpoint_root::{ArchivedSlotV1, TairaCheckpointRootV1},
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_sumeragi::{
    availability::recommended_data_availability_layout,
    crypto::Signer as _,
    types::{Bitmap, ChainParams, ControlWitness},
};
use std::time::Duration;

/// Last archived height, A.
pub const LAST_ARCHIVED: u64 = 31;
/// Archived boundary block that froze the election still open at A.
pub const OPENING: u64 = 29;
/// Current boundary block that settles this election.
pub const SETTLING: u64 = 34;

const SESSION: [u8; 32] = [1; 32];
const TRANSCRIPT: [u8; 32] = [3; 32];

/// The public originals of the network, as the archive holds them.
fn original(height: u64) -> SumeragiFinalityProof {
    let bytes: &[u8] = match height {
        1 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/1.norito"),
        2 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/2.norito"),
        3 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/3.norito"),
        LAST_ARCHIVED => {
            include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/31.norito")
        }
        _ => panic!("no public original at height {height}"),
    };
    norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
        .expect("public original")
}

fn seats(seed: u8) -> Vec<KeyPair> {
    let mut keys = (0..4)
        .map(|seat| KeyPair::from_seed(vec![seed + seat; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| key.public_key().try_to_bytes().unwrap().1.to_vec());
    keys
}

fn members(keys: &[KeyPair]) -> Vec<ValidatorCommitteeMemberV1> {
    keys.iter()
        .map(|key| ValidatorCommitteeMemberV1 {
            validator: PeerId::new(key.public_key().clone()),
            proof_of_possession: bls_normal_pop_prove(key.private_key()).unwrap(),
        })
        .collect()
}

fn params() -> ChainParamsRecord {
    ChainParamsRecord::from_core(&ChainParams::default())
}

/// The schedule certified at `height` under `current`, or under the epoch that `boundary` opens.
fn outcome(
    current: &ValidatorEpochContextV1,
    height: u64,
    boundary: Option<ValidatorEpochBoundaryV1>,
) -> ScheduleOutcome {
    let authorized = boundary.as_ref().map_or(current, |value| &value.next);
    let slot = |height| {
        if height <= authorized.authorization.last_height {
            ScheduledSlot::Ready(ScheduledConfig {
                height,
                epoch: authorized.clone(),
                params: params(),
            })
        } else {
            ScheduledSlot::PendingBoundary {
                height,
                boundary_height: authorized.authorization.last_height,
                predecessor_context_id: authorized.context_id().unwrap(),
                params: params(),
            }
        }
    };
    ScheduleOutcome {
        height,
        current: current.clone(),
        next: slot(height + 1),
        after_next: slot(height + 2),
        boundary,
    }
}

/// The epoch of `length` heights that keeps the committee and the beacon of `previous`.
pub(in crate::sumeragi_finality) fn retained(
    previous: &ValidatorEpochContextV1,
    length: u64,
    leader_seed: [u8; 32],
) -> ValidatorEpochContextV1 {
    let mut next = previous.clone();
    let authorization = &mut next.authorization;
    authorization.version = 1;
    authorization.epoch += 1;
    authorization.first_height = previous.authorization.last_height + 1;
    authorization.last_height = previous.authorization.last_height + length;
    authorization.previous_authorization_id = previous.authorization.authorization_id().unwrap();
    authorization.transition_id = [0; 32];
    authorization.decision = ValidatorEpochDecisionV1::Retain;
    if authorization.beacon == BeaconEpochBindingV1::Bootstrap {
        authorization.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
            session_id: SESSION,
            transcript_hash: TRANSCRIPT,
        });
    }
    next.leader_seed = leader_seed;
    next
}

/// The two epochs around the archived block that opened the epoch of A.
struct ArchivedEpochs {
    genesis: ValidatorEpochContextV1,
    current: ValidatorEpochContextV1,
    election: ValidatorCommitteePreparationV1,
    anchor: HashOf<BlockHeader>,
}

impl ArchivedEpochs {
    fn new(network: NetworkId, incumbent: &[KeyPair], elected: &[KeyPair]) -> Self {
        let committee = members(incumbent);
        let genesis = ValidatorEpochContextV1 {
            da_layout: recommended_data_availability_layout(),
            version: 1,
            network_id: network,
            mode: ConsensusMode::Npos,
            authorization: ValidatorEpochAuthorizationV1::genesis_from_committee(
                network, &committee, OPENING,
            )
            .unwrap(),
            committee,
            leader_seed: [0x5A; 32],
        };
        let current = retained(&genesis, SETTLING - OPENING, [0x5B; 32]);
        let policy = SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(3).unwrap(),
            finality_margin_blocks: 1,
            evidence_horizon_blocks: 3,
            activation_lag_blocks: 1,
            slashing_delay_blocks: 3,
            ..Default::default()
        };
        let anchor = original(3).block_header.hash();
        let election = ValidatorCommitteePreparationV1 {
            version: 1,
            network_id: network,
            selection_epoch: 0,
            selection_height: OPENING,
            selection_anchor: anchor,
            target_epoch: 2,
            first_height: SETTLING + 1,
            last_height: SETTLING + 3,
            authority_generation: 1,
            preparing_authorization_id: current.authorization.authorization_id().unwrap(),
            election_seed: [0x5C; 32],
            eligibility: ValidatorElectionPolicyV1::from_npos_parameters(&policy).unwrap(),
            committee: members(elected),
        };
        Self {
            genesis,
            current,
            election,
            anchor,
        }
    }

    /// What the archived block at [`OPENING`] certified.
    fn opening(&self) -> ScheduleOutcome {
        outcome(
            &self.genesis,
            OPENING,
            Some(ValidatorEpochBoundaryV1 {
                version: 1,
                height: OPENING,
                predecessor_context_id: self.genesis.context_id().unwrap(),
                selection_anchor: self.anchor,
                next: self.current.clone(),
                preparation: Some(self.election.clone()),
            }),
        )
    }
}

/// Signs the current blocks one after another. It needs no verifier.
struct Author {
    label: String,
    instance: Hash32,
    network: NetworkId,
    epoch: ValidatorEpochContextV1,
    keys: Vec<KeyPair>,
    // The election that the end of the current epoch settles, with the keys that it elected.
    open: Option<(ValidatorCommitteePreparationV1, Vec<KeyPair>)>,
    parent: BlockHeader,
    parent_core: Hash32,
    parent_result: Hash32,
    parent_pulse: Option<Pulse>,
}

impl Author {
    fn block(&self) -> SignedBlock {
        let header = BlockHeader::new(
            NonZeroU64::new(self.parent.height().get() + 1).unwrap(),
            Some(self.parent.hash()),
            None,
            self.parent.creation_time_ms + 1,
            0,
        );
        let signer = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
        let mut transaction = TransactionBuilder::new(
            self.network,
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        transaction.set_creation_time(Duration::from_millis(self.parent.creation_time_ms));
        let mut builder = BlockBuilder::new(header);
        builder.push_transaction(
            transaction
                .with_instructions([Log::new(Level::INFO, self.label.clone())])
                .sign(signer.private_key()),
        );
        let mut block = builder.build(BlockSignatures::default());
        NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
        block
    }

    /// The pulse that the block before a boundary must certify.
    fn pulse(&self, height: u64) -> Pulse {
        let BeaconEpochBindingV1::Installed(binding) = self.epoch.authorization.beacon else {
            unreachable!("every current epoch has an installed beacon")
        };
        // Any valid point serves: the reader checks the shape and the context of a pulse.
        let (_, point) = self.keys[0].public_key().try_to_bytes().unwrap();
        let mut pulse = Pulse {
            version: GLOBAL_THRESHOLD_BEACON_VERSION_V1,
            network_id: self.network,
            session_id: binding.session_id,
            roster_hash: [2; 32],
            transcript_hash: binding.transcript_hash,
            context: GlobalThresholdBeaconPulseContextV1 {
                instance: self.instance.0,
                epoch: self.epoch.authorization.epoch,
                epoch_context_id: self.epoch.context_id().unwrap(),
                parent_consensus_hash: self.parent_core.0,
                parent_result: self.parent_result.0,
            },
            height,
            round: 0,
            finalized_chain_anchor: GlobalThresholdBeaconChainAnchorV1 {
                height: height - 1,
                block_hash: self.parent.hash(),
            },
            signature: point.try_into().unwrap(),
            seed: [4; 32],
            pulse_id: [0; 32],
        };
        pulse.pulse_id = global_threshold_beacon_pulse_id_v1(&pulse, pulse.seed);
        pulse
    }

    /// The end of the current epoch. It activates the elected committee or keeps the old one.
    fn boundary(&self, height: u64) -> ValidatorEpochBoundaryV1 {
        let pulse = self.parent_pulse.as_ref().expect("pulse before a boundary");
        let seed = global_threshold_beacon_npos_successor_seed_v1(
            pulse,
            height,
            self.epoch.authorization.epoch + 1,
        );
        let mut next = retained(&self.epoch, 3, seed);
        if let Some((elected, _)) = &self.open {
            next.committee.clone_from(&elected.committee);
            next.authorization.decision = ValidatorEpochDecisionV1::Activate;
            next.authorization.transition_id = elected.transition_id().unwrap();
            next.authorization.authority_generation = elected.authority_generation;
            next.authorization.authority_id = next.generation().generation_id().unwrap();
            next.authorization.beacon =
                BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
                    session_id: elected.beacon_session_id().unwrap(),
                    transcript_hash: TRANSCRIPT,
                });
        }
        ValidatorEpochBoundaryV1 {
            version: 1,
            height,
            predecessor_context_id: self.epoch.context_id().unwrap(),
            selection_anchor: self.parent.hash(),
            next,
            preparation: None,
        }
    }

    fn result(
        &self,
        block: &SignedBlock,
        schedule: ScheduleOutcome,
        pulse: Option<&Pulse>,
    ) -> CertifiedResultV1 {
        let height = block.header().height().get();
        let (native_lanes, root) = empty_lane::build(self.network, height);
        let (len, hash) = block.executed_block_wire_identity().unwrap();
        let body = ExecutionResultCommitment::new(
            height,
            ExecutionCommitment {
                parent_state_root: Hash::new(b"fixture parent"),
                post_state_root: root,
                ordinary_writes_root: root,
                parent_world_state_root: Hash::new(b"fixture parent world").into(),
                world_state_root: Hash::new(b"fixture world").into(),
                event_commitment: None,
                executed_block_wire_len: len,
                executed_block_wire_hash: hash,
                transaction_input_commitment: block.network_input_merkle_commitment(),
                transaction_output_commitment: block.output_merkle_commitment(),
            },
            schedule,
            pulse.copied(),
            native_lanes,
        )
        .unwrap();
        let header = SccpFinalityHeaderV1::inactive(
            *self.network.as_bytes(),
            height,
            block.header().creation_time_ms,
        )
        .unwrap();
        CertifiedResultV1::new(header, body, SumeragiRootScope::Global.into()).unwrap()
    }

    /// Sign the next block with an exact quorum and advance to it.
    fn commit(&mut self) -> (SumeragiFinalityProof, Hash32) {
        let mut block = self.block();
        let height = block.header().height().get();
        let last = self.epoch.authorization.last_height;
        let pulse = (height + 1 == last).then(|| self.pulse(height));
        let boundary = (height == last).then(|| self.boundary(height));
        let schedule = outcome(&self.epoch, height, boundary.clone());
        let certified = self.result(&block, schedule, pulse.as_ref());

        let validators = self
            .epoch
            .committee
            .iter()
            .map(|member| FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession.clone(),
            })
            .collect::<Vec<_>>();
        let (crypto, _) = fixture_committee(&validators);
        let config = ScheduledConfig {
            height,
            epoch: self.epoch.clone(),
            params: params(),
        }
        .height_config()
        .unwrap();
        let mut payload = Vec::new();
        block.write_resultless_proposal_wire(&mut payload).unwrap();
        let authored = author_payload(
            CoreHeader {
                instance: self.instance,
                epoch: config.epoch.id,
                height,
                origin_view: 0,
                parent_hash: self.parent_core,
                parent_result: self.parent_result,
                payload_hash: payload_hash(&crypto, &payload),
                availability_digest: Hash32::ZERO,
                payload_len: u32::try_from(payload.len()).unwrap(),
                proposer: 0,
                skipped_leaders: vec![],
                control_witness: ControlWitness::empty(),
            },
            &payload,
            &config,
            &AllocationBudget::new(128 * 1024 * 1024),
            &validators,
            &self.keys[0],
        );
        let header = authored.body.header();
        let core_hash = header.hash(&crypto);
        let result = certified.result().unwrap();
        let quorum = self.keys.len() - (self.keys.len() - 1) / 3;
        let mut qc = Qc {
            kind: VoteKind::Commit,
            instance: header.instance,
            epoch: header.epoch,
            height,
            view: 0,
            block_hash: core_hash,
            result,
            signers: Bitmap::from_indices(self.keys.len(), 0..u32::try_from(quorum).unwrap())
                .unwrap(),
            agg_sig: AggregateSignature([0; 96]),
        };
        let shares = self.keys[..quorum]
            .iter()
            .map(|key| {
                let public = CoreKey::new(key.public_key().to_bytes().1.to_vec()).unwrap();
                FixtureSigner { public, key }.sign(&qc.preimage()).unwrap()
            })
            .collect::<Vec<_>>();
        qc.agg_sig = crypto.aggregate(&shares).unwrap();
        block.set_commit_certificate(Some(crate::block::CommitCertificate::from_untrusted_parts(
            norito::encode_canonical(header).unwrap(),
            norito::encode_canonical(&qc).unwrap(),
            certified.preimage().unwrap(),
            norito::encode_canonical(authored.body.availability()).unwrap(),
        )));

        self.parent = block.header();
        self.parent_core = core_hash;
        self.parent_result = result;
        self.parent_pulse = pulse;
        if let Some(boundary) = boundary {
            self.epoch = boundary.next;
            if let Some((_, keys)) = self.open.take() {
                self.keys = keys;
            }
        }
        let proof = SumeragiFinalityProof {
            block_header: block.header(),
            block_wire: block.encode_wire().unwrap(),
            committee: validators,
        };
        (proof, result)
    }
}

/// The current blocks above one synthetic cut, and what a client of that network pins.
#[derive(Clone)]
pub struct TairaCutFixture {
    boundary: TairaEncodingBoundaryV1,
    start: SumeragiFinalityVerifier,
    proofs: Vec<SumeragiFinalityProof>,
}

impl TairaCutFixture {
    /// Sign the current blocks up to `tip`, at least A+1.
    ///
    /// Two fixtures with another `label` are two different continuations of the same archive.
    ///
    /// # Panics
    /// `tip` is not above A.
    #[must_use]
    pub fn new(label: &str, tip: u64) -> Self {
        Self::with_later_label(label, label, tip)
    }

    /// Like [`Self::new`], but with the label `later` in every block above A+1.
    ///
    /// Two fixtures with the same `label` and another `later` share A+1 and the boundary, and
    /// hold two different certified blocks A+2. Only a committee that signs twice can do this.
    ///
    /// # Panics
    /// `tip` is not above A.
    #[must_use]
    pub fn with_later_label(label: &str, later: &str, tip: u64) -> Self {
        assert!(tip > LAST_ARCHIVED, "no current block at or below A");
        let genesis = original(1);
        let last = original(LAST_ARCHIVED);
        let origin = TairaOriginV1::authenticate(&genesis).unwrap();
        let network = NetworkId::from_genesis_hash(genesis.block_header.hash());
        let instance = origin.instance();
        let archived = ArchivedSlotV1::authenticate(&last, instance).unwrap();
        let (incumbent, elected) = (seats(0x61), seats(0x71));
        let epochs = ArchivedEpochs::new(network, &incumbent, &elected);
        let mut author = Author {
            label: label.to_owned(),
            instance,
            network,
            epoch: epochs.current.clone(),
            keys: incumbent,
            open: Some((epochs.election.clone(), elected)),
            parent: last.block_header,
            parent_core: archived.decision.core_hash,
            parent_result: archived.decision.result,
            parent_pulse: None,
        };
        let (first, first_result) = author.commit();
        later.clone_into(&mut author.label);
        let boundary = TairaEncodingBoundaryV1 {
            network,
            foundation_height: 2,
            foundation_block: original(2).block_header.hash(),
            last_archived: LAST_ARCHIVED,
            archived_block: archived.decision.block_hash,
            archived_result: archived.decision.result.0,
            current_block: first.block_header.hash(),
            current_result: first_result.0,
        };
        boundary.use_test_election_for_checkpoints(
            outcome(&epochs.current, LAST_ARCHIVED, None),
            ArchivedSlotV1::authenticate(&original(3), instance).unwrap(),
            epochs.opening(),
        );
        let mut proofs = vec![first];
        proofs.extend((LAST_ARCHIVED + 2..=tip).map(|_| author.commit().0));
        let root = TairaCheckpointRootV1::over_originals(boundary, genesis, last);
        let frame = norito::encode_canonical(&root).unwrap();
        let start = root.into_verifier(&boundary, frame).unwrap();
        Self {
            boundary,
            start,
            proofs,
        }
    }

    /// The encoding boundary that a client release pins.
    #[must_use]
    pub const fn boundary(&self) -> &TairaEncodingBoundaryV1 {
        &self.boundary
    }

    /// A verifier that stands at A, before any current block.
    #[must_use]
    pub fn start(&self) -> SumeragiFinalityVerifier {
        self.start.clone()
    }

    /// The proof of a current block.
    ///
    /// # Panics
    /// `height` is at or below A, or above the tip of this fixture.
    #[must_use]
    pub fn proof(&self, height: u64) -> &SumeragiFinalityProof {
        let index = height
            .checked_sub(LAST_ARCHIVED + 1)
            .expect("a height above A");
        &self.proofs[usize::try_from(index).unwrap()]
    }

    /// The verifier after an ordinary walk from A to `height`.
    ///
    /// # Panics
    /// `height` is above the tip of this fixture, or a block does not verify.
    #[must_use]
    pub fn walked(&self, height: u64) -> SumeragiFinalityVerifier {
        let mut verifier = self.start();
        for height in LAST_ARCHIVED + 1..=height {
            verifier.verify(self.proof(height)).unwrap();
            verifier.retain_recent_decisions(3);
        }
        verifier
    }

    /// The checkpoint at a current height, exported after that walk.
    ///
    /// # Panics
    /// `height` is not a current height of this fixture.
    #[must_use]
    pub fn checkpoint(&self, height: u64) -> SumeragiFinalityCheckpoint {
        self.walked(height)
            .export_checkpoint(self.proof(height))
            .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocks_above_the_cut_pass_the_ordinary_verifier_over_two_epoch_boundaries() {
        let tip = SETTLING + 4;
        let fixture = TairaCutFixture::new("taira-cut-fixture", tip);
        let mut verifier = fixture.start();
        assert_eq!(verifier.authenticated_height(), Some(LAST_ARCHIVED));
        let mut epochs = Vec::new();
        for height in LAST_ARCHIVED + 1..=tip {
            let block = verifier.verify(fixture.proof(height)).unwrap();
            assert_eq!(block.height(), height);
            let schedule = &block.commitment().schedule;
            epochs.push(schedule.current.authorization.epoch);
            assert_eq!(schedule.boundary.is_some(), [34, 37].contains(&height));
        }
        assert_eq!(epochs, [1, 1, 1, 2, 2, 2, 3]);
        let committee = |height| &fixture.proof(height).committee;
        assert_eq!(committee(LAST_ARCHIVED + 1), committee(SETTLING));
        assert_ne!(committee(SETTLING), committee(SETTLING + 1));
        assert_eq!(committee(SETTLING + 1), committee(tip));
    }

    #[test]
    fn another_label_is_another_continuation_of_the_same_archive() {
        let [first, second] = ["first", "second"].map(|label| {
            let fixture = TairaCutFixture::new(label, LAST_ARCHIVED + 1);
            assert_eq!(
                fixture.boundary(),
                TairaCutFixture::new(label, LAST_ARCHIVED + 1).boundary()
            );
            fixture
        });
        let (one, other) = (first.boundary(), second.boundary());
        assert_ne!(one.current_block, other.current_block);
        assert_ne!(one.current_result, other.current_result);
        assert_eq!(one.archived_block, other.archived_block);
        assert_eq!(one.archived_result, other.archived_result);
        let foreign = second.proof(LAST_ARCHIVED + 1);
        assert!(first.start().verify(foreign).is_err());
    }
}
