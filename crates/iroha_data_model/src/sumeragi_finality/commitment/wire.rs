//! Canonical result projection with derivable successor epochs omitted from the wire.

use super::{
    ChainParamsRecord, ExecutionCommitment, ExecutionResultCommitment,
    FinalizedGlobalThresholdBeaconPulseV1, NativeLaneStateProof, ScheduleOutcome,
};
use crate::{
    NetworkId,
    block::BlockHeader,
    nexus::{ValidatorCommitteePreparationV1, ValidatorElectionPolicyV1},
    parameter::system::ConsensusMode,
    sumeragi::epoch::{
        MAX_VALIDATORS, ValidatorCommitteeMemberV1, ValidatorEpochAuthorizationV1,
        ValidatorEpochBoundaryV1, ValidatorEpochContextV1,
    },
    sumeragi_finality::{ScheduledConfig, ScheduledSlot},
};
use iroha_crypto::{Algorithm, HashOf, ML_DSA_65_PUBLIC_KEY_BYTES, PublicKey};
use iroha_model_base::peer::PeerId;
use iroha_sumeragi::availability::DataAvailabilityLayout;
use norito::{Archived, DeserializePayload, SerializePayload};

// The same generic projection owns decoding/schema and borrows encoding. Borrowed delegates
// the exact payload of its referent, so counting and streaming never clone credentials.
#[derive(SerializePayload, DeserializePayload, iroha_schema::IntoSchema)]
pub(super) struct ResultWire<E, S, B, L> {
    height: u64,
    execution: E,
    schedule: S,
    beacon: B,
    native_lanes: L,
}

#[derive(SerializePayload, DeserializePayload, iroha_schema::IntoSchema)]
pub(super) struct ScheduleWire<C, B> {
    height: u64,
    current: C,
    boundary: B,
    next: SlotWire,
    after_next: SlotWire,
}

// Only this result projection uses raw ML-DSA public keys. Standalone epochs,
// generation hashes and preparations continue to commit to their own codecs.
#[derive(SerializePayload, DeserializePayload, iroha_schema::IntoSchema)]
pub(super) struct EpochWire<C> {
    da_layout: DataAvailabilityLayout,
    version: u16,
    network_id: NetworkId,
    mode: ConsensusMode,
    authorization: ValidatorEpochAuthorizationV1,
    committee: C,
    leader_seed: [u8; 32],
}

#[derive(SerializePayload, DeserializePayload, iroha_schema::IntoSchema)]
pub(super) struct BoundaryWire<C, E> {
    version: u16,
    height: u64,
    predecessor_context_id: [u8; 32],
    selection_anchor: HashOf<BlockHeader>,
    next: EpochWire<C>,
    preparation: Option<PreparationWire<C, E>>,
}

#[derive(SerializePayload, DeserializePayload, iroha_schema::IntoSchema)]
struct PreparationWire<C, E> {
    version: u16,
    network_id: NetworkId,
    selection_epoch: u64,
    selection_height: u64,
    selection_anchor: HashOf<BlockHeader>,
    target_epoch: u64,
    first_height: u64,
    last_height: u64,
    authority_generation: u64,
    preparing_authorization_id: [u8; 32],
    election_seed: [u8; 32],
    eligibility: E,
    committee: C,
}

#[derive(SerializePayload, DeserializePayload, iroha_schema::IntoSchema)]
struct MemberWire<K, P> {
    validator: K,
    proof_of_possession: P,
}

#[derive(Clone, Copy, SerializePayload, DeserializePayload, iroha_schema::IntoSchema)]
enum SlotWire {
    Ready {
        height: u64,
        params: ChainParamsRecord,
    },
    PendingBoundary {
        height: u64,
        boundary_height: u64,
        predecessor_context_id: [u8; 32],
        params: ChainParamsRecord,
    },
}

pub(super) type OwnedResult = ResultWire<
    ExecutionCommitment,
    ScheduleWire<EpochWire<Roster>, Option<BoundaryWire<Roster, ValidatorElectionPolicyV1>>>,
    Option<FinalizedGlobalThresholdBeaconPulseV1>,
    NativeLaneStateProof,
>;

struct Borrowed<'a, T>(&'a T);

impl<T: SerializePayload> SerializePayload for Borrowed<'_, T> {
    fn serialize(&self, encoder: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        self.0.serialize(encoder)
    }
}

// PublicKey's normal ConstVec<u8> has an element length for every key byte.
// A full result can carry 93 distinct ML-DSA-65 keys. The fixed tagged key
// uses a single raw byte sequence instead. The possession proof is already
// a raw Vec<u8>, and remains byte-for-byte the original signer output.
const TAGGED_KEY_BYTES: usize = 1 + ML_DSA_65_PUBLIC_KEY_BYTES;

#[derive(iroha_schema::IntoSchema)]
#[schema(transparent = "PeerId")]
#[repr(transparent)]
struct ResultPeer<K>(K);

impl<K: std::borrow::Borrow<PeerId>> SerializePayload for ResultPeer<K> {
    fn serialize(&self, encoder: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        let peer = self.0.borrow();
        let (algorithm, key) = peer
            .public_key()
            .borrowed_parts()
            .map_err(|_| norito::Error::NonCanonicalEncoding)?;
        if algorithm != Algorithm::MlDsa {
            return peer.serialize(encoder);
        }
        // Preserve the compact public key's structural check and its source
        // work charge, without allocating a diagnostic or parsing the key.
        let bounded = norito::core::charge_encode_prewrite(TAGGED_KEY_BYTES)?;
        if key.len() != ML_DSA_65_PUBLIC_KEY_BYTES || key.iter().all(|byte| *byte == 0) {
            return Err(if bounded {
                norito::core::refuse_encode_source()
            } else {
                norito::Error::NonCanonicalEncoding
            });
        }
        norito::core::write_seq_len(encoder, TAGGED_KEY_BYTES as u64)?;
        encoder.write_all(&[algorithm as u8])?;
        encoder.write_all(key)?;
        Ok(())
    }
}

impl<'de> DeserializePayload<'de> for ResultPeer<PeerId> {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("canonical result peer")
    }

    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, norito::Error> {
        let bytes = norito::core::payload_slice(archived)?;
        // The complete raw field width is disjoint from that of a BLS peer.
        // Never reinterpret a rejected key, or accept the ordinary element-
        // framed peer as an alternate representation of the same ML-DSA key.
        if bytes.len() == norito::core::seq_len_prefix_len(TAGGED_KEY_BYTES) + TAGGED_KEY_BYTES {
            let (tagged, used) =
                <&[u8] as norito::core::DecodeFromSlice>::decode_from_slice(bytes)?;
            if used != bytes.len()
                || tagged.len() != TAGGED_KEY_BYTES
                || tagged[0] != Algorithm::MlDsa as u8
            {
                return Err(norito::Error::NonCanonicalEncoding);
            }
            let key = PublicKey::from_bytes_for_decode(Algorithm::MlDsa, &tagged[1..])?;
            return Ok(Self(PeerId::new(key)));
        }
        let peer = PeerId::try_deserialize(archived.cast())?;
        if peer.public_key().borrowed_algorithm() == Ok(Algorithm::MlDsa) {
            return Err(norito::Error::NonCanonicalEncoding);
        }
        Ok(Self(peer))
    }
}

#[derive(iroha_schema::IntoSchema)]
#[schema(transparent = "Vec<MemberWire<ResultPeer<PeerId>, Vec<u8>>>")]
pub(super) struct Roster<C = Vec<ValidatorCommitteeMemberV1>>(C);

impl<C: AsRef<[ValidatorCommitteeMemberV1]>> SerializePayload for Roster<C> {
    fn serialize(&self, encoder: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        let members = self.0.as_ref().iter().map(|member| MemberWire {
            validator: ResultPeer(&member.validator),
            proof_of_possession: member.proof_of_possession.as_slice(),
        });
        norito::core::write_element_sequence::<MemberWire<_, _>, _>(encoder, members)
    }
}

impl<'de> DeserializePayload<'de> for Roster {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("canonical result committee")
    }

    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, norito::Error> {
        use norito::core::{
            DecodeIntoError, SequenceDestinationError, SequenceSpan, prepare_element_sequence,
        };
        type Member = MemberWire<ResultPeer<PeerId>, Vec<u8>>;
        // The sequence planner charges storage for Member before invoking
        // the first callback. Move each key and proof into the equivalent
        // final slot, without a second heap array or a credentials clone.
        const _: () = assert!(size_of::<Member>() == size_of::<ValidatorCommitteeMemberV1>());
        let bytes = norito::core::payload_slice(archived)?;
        let mut spans = [SequenceSpan { start: 0, end: 0 }; MAX_VALIDATORS];
        let plan = prepare_element_sequence(bytes, &mut spans).map_err(|error| match error {
            SequenceDestinationError::Codec(error) => error,
            SequenceDestinationError::Storage { .. } => norito::Error::LengthMismatch,
        })?;
        if plan.used() != bytes.len() {
            return Err(norito::Error::LengthMismatch);
        }
        let mut members = Vec::new();
        plan.decode_elements::<Member, std::convert::Infallible>(|index, field| {
            if index == 0 {
                members.try_reserve_exact(plan.len()).map_err(|_| {
                    norito::Error::AllocationFailed {
                        bytes: (size_of::<Member>() * plan.len()) as u64,
                    }
                })?;
            }
            let member = field.decode_owned()?;
            members.push(ValidatorCommitteeMemberV1 {
                validator: member.validator.0,
                proof_of_possession: member.proof_of_possession,
            });
            Ok(())
        })
        .map_err(DecodeIntoError::into_codec)?;
        Ok(Self(members))
    }
}

type RosterRef<'a> = Roster<&'a [ValidatorCommitteeMemberV1]>;

impl<'a> EpochWire<RosterRef<'a>> {
    fn project(epoch: &'a ValidatorEpochContextV1) -> Self {
        Self {
            da_layout: epoch.da_layout,
            version: epoch.version,
            network_id: epoch.network_id,
            mode: epoch.mode,
            authorization: epoch.authorization,
            committee: Roster(epoch.committee.as_slice()),
            leader_seed: epoch.leader_seed,
        }
    }
}

impl EpochWire<Roster> {
    fn expand(self) -> ValidatorEpochContextV1 {
        ValidatorEpochContextV1 {
            da_layout: self.da_layout,
            version: self.version,
            network_id: self.network_id,
            mode: self.mode,
            authorization: self.authorization,
            committee: self.committee.0,
            leader_seed: self.leader_seed,
        }
    }
}

impl<'a> BoundaryWire<RosterRef<'a>, Borrowed<'a, ValidatorElectionPolicyV1>> {
    fn project(boundary: &'a ValidatorEpochBoundaryV1) -> Self {
        Self {
            version: boundary.version,
            height: boundary.height,
            predecessor_context_id: boundary.predecessor_context_id,
            selection_anchor: boundary.selection_anchor,
            next: EpochWire::project(&boundary.next),
            preparation: boundary.preparation.as_ref().map(|p| PreparationWire {
                version: p.version,
                network_id: p.network_id,
                selection_epoch: p.selection_epoch,
                selection_height: p.selection_height,
                selection_anchor: p.selection_anchor,
                target_epoch: p.target_epoch,
                first_height: p.first_height,
                last_height: p.last_height,
                authority_generation: p.authority_generation,
                preparing_authorization_id: p.preparing_authorization_id,
                election_seed: p.election_seed,
                eligibility: Borrowed(&p.eligibility),
                committee: Roster(p.committee.as_slice()),
            }),
        }
    }
}

impl BoundaryWire<Roster, ValidatorElectionPolicyV1> {
    fn expand(self) -> ValidatorEpochBoundaryV1 {
        ValidatorEpochBoundaryV1 {
            version: self.version,
            height: self.height,
            predecessor_context_id: self.predecessor_context_id,
            selection_anchor: self.selection_anchor,
            next: self.next.expand(),
            preparation: self.preparation.map(|p| ValidatorCommitteePreparationV1 {
                version: p.version,
                network_id: p.network_id,
                selection_epoch: p.selection_epoch,
                selection_height: p.selection_height,
                selection_anchor: p.selection_anchor,
                target_epoch: p.target_epoch,
                first_height: p.first_height,
                last_height: p.last_height,
                authority_generation: p.authority_generation,
                preparing_authorization_id: p.preparing_authorization_id,
                election_seed: p.election_seed,
                eligibility: p.eligibility,
                committee: p.committee.0,
            }),
        }
    }
}

impl SlotWire {
    fn project(
        slot: &ScheduledSlot,
        authorized: &ValidatorEpochContextV1,
    ) -> Result<Self, norito::Error> {
        Ok(match slot {
            ScheduledSlot::Ready(config) => {
                // Never normalize a contradictory graph into an apparently valid result.
                // This is an allocation-free equality check, not a second crypto validator.
                if &config.epoch != authorized {
                    return Err(norito::Error::NonCanonicalEncoding);
                }
                Self::Ready {
                    height: config.height,
                    params: config.params,
                }
            }
            ScheduledSlot::PendingBoundary {
                height,
                boundary_height,
                predecessor_context_id,
                params,
            } => Self::PendingBoundary {
                height: *height,
                boundary_height: *boundary_height,
                predecessor_context_id: *predecessor_context_id,
                params: *params,
            },
        })
    }

    fn expand(self, authorized: &ValidatorEpochContextV1) -> Result<ScheduledSlot, norito::Error> {
        Ok(match self {
            Self::Ready { height, params } => {
                // Cloning owns real Vec/key/PoP buffers. Charge every byte before allocating,
                // preserving all outer decode counters even when a second slot is refused.
                norito::core::reserve_decode_allocation(epoch_clone_bytes(authorized)?)?;
                ScheduledSlot::Ready(ScheduledConfig {
                    height,
                    epoch: authorized.clone(),
                    params,
                })
            }
            Self::PendingBoundary {
                height,
                boundary_height,
                predecessor_context_id,
                params,
            } => ScheduledSlot::PendingBoundary {
                height,
                boundary_height,
                predecessor_context_id,
                params,
            },
        })
    }
}

/// Exact additional owned storage created by one epoch clone. Exhaustive destructuring makes
/// a future epoch/credential field addition require an explicit allocation-accounting review.
fn epoch_clone_bytes(epoch: &ValidatorEpochContextV1) -> Result<usize, norito::Error> {
    let ValidatorEpochContextV1 {
        da_layout: _,
        version: _,
        network_id: _,
        mode: _,
        authorization: _,
        committee,
        leader_seed: _,
    } = epoch;
    let mut bytes = committee
        .len()
        .checked_mul(core::mem::size_of::<ValidatorCommitteeMemberV1>())
        .ok_or(norito::Error::LengthMismatch)?;
    for ValidatorCommitteeMemberV1 {
        validator,
        proof_of_possession,
    } in committee
    {
        bytes = bytes
            .checked_add(validator.public_key().retained_allocation_layout().size())
            .and_then(|bytes| bytes.checked_add(proof_of_possession.len()))
            .ok_or(norito::Error::LengthMismatch)?;
    }
    Ok(bytes)
}

impl SerializePayload for ExecutionResultCommitment {
    fn serialize(&self, encoder: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        let authorized = self
            .schedule
            .boundary
            .as_ref()
            .map_or(&self.schedule.current, |boundary| &boundary.next);
        let schedule = ScheduleWire {
            height: self.schedule.height,
            current: EpochWire::project(&self.schedule.current),
            boundary: self.schedule.boundary.as_ref().map(BoundaryWire::project),
            next: SlotWire::project(&self.schedule.next, authorized)?,
            after_next: SlotWire::project(&self.schedule.after_next, authorized)?,
        };
        ResultWire {
            height: self.height,
            execution: Borrowed(&self.execution),
            schedule,
            beacon: Borrowed(&self.beacon),
            native_lanes: Borrowed(&self.native_lanes),
        }
        .serialize(encoder)
    }
}

impl<'de> DeserializePayload<'de> for ExecutionResultCommitment {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("canonical execution result")
    }

    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, norito::Error> {
        let wire = OwnedResult::try_deserialize(archived.cast())?;
        let current = wire.schedule.current.expand();
        let boundary = wire.schedule.boundary.map(BoundaryWire::expand);
        let authorized = boundary.as_ref().map_or(&current, |value| &value.next);
        let next = wire.schedule.next.expand(authorized)?;
        let after_next = wire.schedule.after_next.expand(authorized)?;
        Ok(Self {
            height: wire.height,
            execution: wire.execution,
            schedule: ScheduleOutcome {
                height: wire.schedule.height,
                current,
                boundary,
                next,
                after_next,
            },
            beacon: wire.beacon,
            native_lanes: wire.native_lanes,
        })
    }
}

#[cfg(all(test, feature = "pqc"))]
#[test]
fn result_mldsa_peer_has_one_tagged_representation_and_inherits_caller_limits() {
    use norito::codec::{decode_adaptive, encode_adaptive};

    let pair = iroha_crypto::KeyPair::try_from_seed(vec![0x45; 32], Algorithm::MlDsa).unwrap();
    let peer = PeerId::new(pair.public_key().clone());
    let bytes = encode_adaptive(&ResultPeer(&peer));
    assert_eq!(bytes.len(), 8 + TAGGED_KEY_BYTES);
    assert_eq!(&bytes[..8], &(TAGGED_KEY_BYTES as u64).to_le_bytes());
    assert_eq!(bytes[8], Algorithm::MlDsa as u8);
    assert_eq!(&bytes[9..], peer.public_key().borrowed_parts().unwrap().1);
    let decode = decode_adaptive::<ResultPeer<PeerId>>;
    assert_eq!(decode(&bytes).unwrap().0, peer);
    assert!(decode(&encode_adaptive(&peer)).is_err());
    let mut altered = bytes.clone();
    altered[8] = Algorithm::BlsNormal as u8;
    assert!(decode(&altered).is_err());
    altered = bytes.clone();
    altered[0] ^= 1;
    assert!(decode(&altered).is_err());
    altered = bytes.clone();
    altered[9..].fill(0);
    assert!(decode(&altered).is_err());
    assert!(decode(&bytes[..bytes.len() - 1]).is_err());
    for (sequence, allocation) in [
        (TAGGED_KEY_BYTES - 1, usize::MAX),
        (TAGGED_KEY_BYTES, TAGGED_KEY_BYTES - 1),
    ] {
        let limits = norito::DecodeLimits::new(sequence, bytes.len(), usize::MAX, allocation, 32);
        let error = norito::with_decode_limits_scope(limits, || decode(&bytes))
            .err()
            .unwrap();
        assert!(error.is_decode_resource_limit());
    }
    assert_eq!(decode(&bytes).unwrap().0, peer);
}

#[cfg(test)]
mod tests;
