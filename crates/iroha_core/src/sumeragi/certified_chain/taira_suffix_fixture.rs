//! Signed current-format blocks after the archived Taira decision A. Never in a release build.
//!
//! The three archived decisions are the public originals of the network. Their validators' keys
//! are not available, so this fixture signs A+1 and later blocks with public fixture keys and
//! registers that committee through [`taira_prefix::fixture`](super::taira_prefix::fixture).
//! Every block binds its real proposal payload, its proposer's signed RS16 availability and an
//! exact commit quorum. The World roots are synthetic: no State executed these blocks.

use super::{taira_prefix::fixture::substitute, *};
use crate::sumeragi::{
    commitment::{WorldStateTransition, execution_commitment, result_of_preimage},
    crypto::{BlsCrypto, KeyPairSigner, core_key},
    schedule::{self, ChainParamsRecord, ScheduledConfig, ScheduledSlot},
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::{KeyPair, bls_normal_pop_prove};
use iroha_data_model::{
    block::{
        BlockExecutionContextBundle, ExternalExecutionContext, SignedBlock,
        consensus::{ExecKv, ExecWitness},
        execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
        output_budget::ExecutionOutputLimits,
    },
    consensus::FinalizedGlobalThresholdBeaconPulseV1 as Pulse,
    parameter::system::ConsensusMode,
    sumeragi::epoch::{
        ValidatorCommitteeMemberV1, ValidatorEpochAuthorizationV1, ValidatorEpochBoundaryV1,
        ValidatorEpochContextV1, ValidatorGenerationV1,
    },
    sumeragi_finality::{
        CertifiedResultV1, NativeLaneStateProof, SUMERAGI_LANE_STATE_WITNESS_KEY,
        SccpFinalityHeaderV1, ScheduleOutcome, SumeragiLaneStateCommitment,
        taira_history::TairaSourceAnchorV1,
    },
    sumeragi_lanes::SumeragiLaneState,
    transaction::signed::TransactionResult,
};
use iroha_model_base::{peer::PeerId, topology::LaneId};
use iroha_sumeragi::{
    availability::{PayloadAuthoring, PayloadBytes},
    crypto::{Signer as _, form_qc},
    message::{Vote, VoteKind},
    preimage::payload_hash,
    types::{ChainParams, SIGNATURE_LEN, Signature},
};
use std::time::Duration;

#[cfg(all(test, feature = "taira-cut"))]
mod archived;

/// World root on which every fixture block claims to have executed.
pub(crate) const PARENT_WORLD: &[u8] = b"synthetic parent World";
const FUNDING: usize = 256 * 1024 * 1024;

/// One signed fixture block and the identities that its successor binds.
#[derive(Clone)]
pub(crate) struct SuffixBlock {
    pub(crate) block: SignedBlock,
    pub(crate) core_hash: Hash32,
    pub(crate) result: Hash32,
}

/// Author of the current-format blocks that follow one archived decision.
pub(crate) struct SuffixAuthor {
    keys: Vec<KeyPair>,
    instance: Hash32,
    network: NetworkId,
    epoch: ValidatorEpochContextV1,
    epoch_length: u64,
    parent: (u64, HashOf<IrohaHeader>, Hash32, Hash32, Duration),
    // The second quorum member's vote carries the first member's signature.
    forged: bool,
    // The complete lane State that the next blocks certify.
    lanes: SumeragiLaneState,
}

/// The epoch that `keys` hold from the start of the chain to `last_height`.
fn fixture_epoch(
    network: NetworkId,
    keys: &[KeyPair],
    last_height: u64,
) -> ValidatorEpochContextV1 {
    let committee = keys
        .iter()
        .map(|key| ValidatorCommitteeMemberV1 {
            validator: PeerId::new(key.public_key().clone()),
            proof_of_possession: bls_normal_pop_prove(key.private_key()).unwrap(),
        })
        .collect::<Vec<_>>();
    let generation = ValidatorGenerationV1 {
        network_id: network,
        generation: 0,
        validators: committee
            .iter()
            .map(|member| member.validator.clone())
            .collect(),
    };
    let epoch = ValidatorEpochContextV1 {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        version: 1,
        network_id: network,
        mode: ConsensusMode::Npos,
        authorization: ValidatorEpochAuthorizationV1::genesis(&generation, last_height).unwrap(),
        committee,
        leader_seed: [0x5A; 32],
    };
    epoch.validate().unwrap();
    epoch
}

fn outputs(block: &mut SignedBlock) {
    let values = (0..block.external_transactions().count())
        .map(|index| {
            ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                input_index: u32::try_from(index).unwrap(),
                result: TransactionResult::new(Ok(Vec::new())),
                completions: Vec::new(),
            })
        })
        .collect();
    block
        .set_execution_outputs(
            values,
            0,
            std::collections::BTreeMap::default(),
            Vec::new(),
            iroha_data_model::nexus::AxtPolicySnapshot::default(),
            std::collections::BTreeSet::default(),
            &ExecutionOutputLimits {
                max_outputs: 1024,
                max_output_bytes: 64 * 1024 * 1024,
                max_total_output_bytes: 128 * 1024 * 1024,
                max_executed_wire_bytes: 256 * 1024 * 1024,
            },
        )
        .unwrap();
}

fn lane_witness(network: NetworkId, height: u64, lanes: &SumeragiLaneState) -> ExecWitness {
    let commitment = SumeragiLaneStateCommitment::from_state(network, height, lanes).unwrap();
    ExecWitness {
        writes: vec![ExecKv {
            key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
            value: norito::encode_canonical(&commitment).unwrap(),
        }],
        ..ExecWitness::default()
    }
}

impl SuffixAuthor {
    /// Continue `anchor` with a committee of `keys` whose first epoch ends at `last_height`.
    pub(crate) fn after(
        anchor: &TairaSourceAnchorV1,
        mut keys: Vec<KeyPair>,
        last_height: u64,
    ) -> Self {
        keys.sort_by_key(|key| core_key(key.public_key()).unwrap());
        let network = anchor.network_id();
        Self {
            instance: anchor.core_header().instance,
            network,
            epoch: fixture_epoch(network, &keys, last_height),
            epoch_length: last_height,
            forged: false,
            lanes: SumeragiLaneState::default(),
            parent: (
                anchor.height(),
                anchor.block_hash(),
                Hash32(anchor.core_hash()),
                Hash32(anchor.result()),
                anchor.header().creation_time(),
            ),
            keys,
        }
    }

    #[cfg(test)]
    pub(crate) fn keys(&self) -> &[KeyPair] {
        &self.keys
    }

    #[cfg(test)]
    pub(crate) fn instance(&self) -> Hash32 {
        self.instance
    }

    pub(crate) fn network(&self) -> NetworkId {
        self.network
    }

    /// Epoch in force at the next height.
    #[cfg(test)]
    pub(crate) fn epoch(&self) -> &ValidatorEpochContextV1 {
        &self.epoch
    }

    /// Height, ledger hash, core hash and result of the last decision.
    pub(crate) fn parent(&self) -> (u64, HashOf<IrohaHeader>, Hash32, Hash32) {
        (self.parent.0, self.parent.1, self.parent.2, self.parent.3)
    }

    /// Schedule certified at `height` under the current epoch or the epoch `boundary` selects.
    fn outcome(&self, height: u64, boundary: Option<ValidatorEpochBoundaryV1>) -> ScheduleOutcome {
        let params = ChainParamsRecord::from_core(&ChainParams {
            epoch_length: self.epoch_length,
            ..ChainParams::default()
        });
        let authorized = boundary.as_ref().map_or(&self.epoch, |value| &value.next);
        let slot = |height| {
            if height <= authorized.authorization.last_height {
                ScheduledSlot::Ready(ScheduledConfig {
                    height,
                    epoch: authorized.clone(),
                    params,
                })
            } else {
                ScheduledSlot::PendingBoundary {
                    height,
                    boundary_height: authorized.authorization.last_height,
                    predecessor_context_id: authorized.context_id().unwrap(),
                    params,
                }
            }
        };
        ScheduleOutcome {
            height,
            current: self.epoch.clone(),
            next: slot(height + 1),
            after_next: slot(height + 2),
            boundary,
        }
    }

    /// Register this committee as the electorate that A authorized for `first`.
    pub(crate) fn authorize(&self, archived: u64, first: &SuffixBlock) {
        substitute(first.block.hash(), self.outcome(archived, None));
    }

    /// The unsigned proposal at the next height. Pulse and boundary fixtures need its hash.
    pub(crate) fn propose(&self) -> SignedBlock {
        let (parent_height, parent_hash, _, _, parent_time) = self.parent;
        let time = parent_time + Duration::from_millis(1);
        let signer = KeyPair::from_seed(vec![0xCE; 32], iroha_crypto::Algorithm::Ed25519);
        let mut builder = iroha_data_model::transaction::TransactionBuilder::new(
            self.network,
            iroha_data_model::account::AccountId::new(signer.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(parent_time);
        let input = crate::tx::AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(
            builder
                .with_instructions([iroha_data_model::isi::Log::new(
                    iroha_data_model::Level::INFO,
                    // The ledger hash covers no consensus field. Naming the epoch keeps the
                    // blocks of two authors apart, and so their registered committees.
                    format!(
                        "Taira suffix fixture {} of {:?}",
                        parent_height + 1,
                        self.epoch.context_id().unwrap(),
                    ),
                )])
                .sign(signer.private_key()),
        ));
        let context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
            input.hash_as_entrypoint(),
            LaneId::SINGLE,
            SumeragiRootScope::Global.dataspace_id(),
        )]);
        let (_, clock) = iroha_primitives::time::TimeSource::new_mock(time);
        let mut block = crate::block::BlockBuilder::new_with_time_source(vec![input], clock)
            .chain_with_parent_hash(0, parent_height, parent_hash)
            .with_execution_context(Some(context))
            .with_network_input_time_floor(time)
            .unwrap()
            .into_unsigned_proposal();
        outputs(&mut block);
        block
    }

    /// Sign the next block with an exact quorum and advance to it.
    pub(crate) fn commit(
        &mut self,
        mut block: SignedBlock,
        pulse: Option<Pulse>,
        boundary: Option<ValidatorEpochBoundaryV1>,
    ) -> SuffixBlock {
        let crypto = self.crypto();
        let (parent_height, _, parent_hash, parent_result, _) = self.parent;
        let height = parent_height + 1;
        let payload = crate::sumeragi::payload::encode(&block).unwrap();
        let header = BlockHeader {
            instance: self.instance,
            epoch: schedule::core_epoch(&self.epoch).unwrap().id,
            height,
            origin_view: 0,
            parent_hash,
            parent_result,
            payload_hash: payload_hash(&crypto, &payload),
            payload_len: u32::try_from(payload.len()).unwrap(),
            availability_digest: Hash32::ZERO,
            proposer: 0,
            skipped_leaders: Vec::new(),
            control_witness: crate::sumeragi::epoch_beacon::control::encode(pulse.as_ref())
                .unwrap(),
        };
        let (header, availability) = self.seal(&crypto, header, &payload);
        let witness = lane_witness(self.network, height, &self.lanes);
        let world = WorldStateTransition {
            parent_world_state_root: iroha_crypto::Hash::new(PARENT_WORLD).into(),
            world_state_root: iroha_crypto::Hash::new(b"synthetic World").into(),
            event_commitment: None,
        };
        let commitment = ExecutionResultCommitment::new(
            height,
            execution_commitment(&witness, &block, &world).unwrap(),
            self.outcome(height, boundary.clone()),
            pulse,
            NativeLaneStateProof::from_witness(&witness, &AllocationBudget::new(64 * 1024))
                .unwrap(),
        )
        .unwrap();
        let time = block.header().creation_time();
        let preimage = CertifiedResultV1::new(
            SccpFinalityHeaderV1::inactive(
                *self.network.as_bytes(),
                height,
                u64::try_from(time.as_millis()).unwrap(),
            )
            .unwrap(),
            commitment,
            SumeragiRootScope::Global.into(),
        )
        .unwrap()
        .preimage()
        .unwrap();
        let core_hash = header.hash(&crypto);
        let result = result_of_preimage(&preimage).unwrap();
        let qc = self.quorum(&crypto, &header, core_hash, result);
        block = block.with_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            norito::encode_canonical(&header).unwrap(),
            norito::encode_canonical(&qc).unwrap(),
            preimage,
            availability,
        )));
        self.parent = (height, block.hash(), core_hash, result, time);
        if let Some(boundary) = boundary {
            self.epoch = boundary.next;
        }
        SuffixBlock {
            block,
            core_hash,
            result,
        }
    }

    /// Verifier that knows the keys of the committee in force.
    fn crypto(&self) -> BlsCrypto {
        let crypto = BlsCrypto::new();
        crypto
            .admit_committee(self.epoch.committee.iter().map(|member| {
                (
                    member.validator.public_key(),
                    member.proof_of_possession.as_slice(),
                )
            }))
            .unwrap();
        crypto
    }

    /// Sign the RS16 availability of `payload` with the first member, who is the proposer.
    fn seal(
        &self,
        crypto: &BlsCrypto,
        header: BlockHeader,
        payload: &[u8],
    ) -> (BlockHeader, Vec<u8>) {
        let config = ScheduledConfig {
            height: header.height,
            epoch: self.epoch.clone(),
            params: ChainParamsRecord::from_core(&ChainParams {
                epoch_length: self.epoch_length,
                ..ChainParams::default()
            }),
        }
        .height_config()
        .unwrap();
        let budget = AllocationBudget::new(FUNDING);
        let mut backing = ChargedBuffer::new(payload.len(), &budget).unwrap();
        backing.append(payload).unwrap();
        let payload = PayloadBytes::from_charged(backing, &budget)
            .unwrap_or_else(|_| panic!("fixture payload admission"));
        let authored = PayloadAuthoring::new(header, payload)
            .complete(
                self.instance,
                &config,
                &budget,
                crypto,
                &KeyPairSigner::new(&self.keys[0]).unwrap(),
            )
            .unwrap_or_else(|(_, error)| panic!("fixture availability: {error:?}"));
        (
            authored.body.header().clone(),
            norito::encode_canonical(authored.body.availability()).unwrap(),
        )
    }

    /// Commit certificate of the first n−f members in committee order.
    fn quorum(
        &self,
        crypto: &BlsCrypto,
        header: &BlockHeader,
        block_hash: Hash32,
        result: Hash32,
    ) -> iroha_sumeragi::message::Qc {
        let seats = self.keys.len();
        let votes = (0..seats - (seats - 1) / 3)
            .map(|seat| {
                let key = &self.keys[if self.forged && seat == 1 { 0 } else { seat }];
                let mut vote = Vote {
                    kind: VoteKind::Commit,
                    instance: header.instance,
                    epoch: header.epoch,
                    height: header.height,
                    view: 0,
                    block_hash,
                    result,
                    signer: seat.try_into().unwrap(),
                    sig: Signature([0; SIGNATURE_LEN]),
                };
                vote.sig = KeyPairSigner::new(key)
                    .unwrap()
                    .sign(&vote.preimage())
                    .unwrap();
                vote
            })
            .collect::<Vec<_>>();
        form_qc(crypto, seats, &votes.iter().collect::<Vec<_>>()).unwrap()
    }

    /// Let the committee in force sign from now on. An epoch change can put other seats in office.
    #[cfg(test)]
    pub(crate) fn hand_over(&mut self, mut keys: Vec<KeyPair>) {
        keys.sort_by_key(|key| core_key(key.public_key()).unwrap());
        assert!(
            keys.iter().map(KeyPair::public_key).eq(self
                .epoch
                .committee
                .iter()
                .map(|member| member.validator.public_key())),
            "exactly the committee in force signs"
        );
        self.keys = keys;
    }

    /// Sign the next blocks in `epoch` with the keys of before, whatever the last block certified.
    #[cfg(test)]
    pub(crate) fn continue_in(&mut self, epoch: ValidatorEpochContextV1) {
        self.epoch = epoch;
    }

    /// Name another result of the last decision, which breaks the next block's parent link.
    #[cfg(test)]
    pub(crate) fn forge_parent_result(&mut self) {
        self.parent.3.0[0] ^= 1;
    }

    /// Certify `lanes` as the complete lane State of the next blocks. No State computed it.
    #[cfg(test)]
    pub(crate) fn certify_lanes(&mut self, lanes: SumeragiLaneState) {
        self.lanes = lanes;
    }

    /// Certify the next blocks with one signature that its named member did not make.
    #[cfg(test)]
    pub(crate) fn forge_signature(&mut self) {
        self.forged = true;
    }

    /// Sign `count` ordinary blocks and authorize the first one as A+1.
    pub(crate) fn extend(&mut self, count: usize) -> Vec<SuffixBlock> {
        let archived = self.parent.0;
        let epoch = self.outcome(archived, None);
        let blocks = self.extend_unauthorized(count);
        if let Some(first) = blocks.first() {
            substitute(first.block.hash(), epoch);
        }
        blocks
    }

    /// Sign `count` ordinary blocks and leave the real committee in charge of A+1.
    pub(crate) fn extend_unauthorized(&mut self, count: usize) -> Vec<SuffixBlock> {
        (0..count)
            .map(|_| {
                let block = self.propose();
                self.commit(block, None, None)
            })
            .collect()
    }
}
