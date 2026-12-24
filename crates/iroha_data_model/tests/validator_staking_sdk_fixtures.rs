//! Rust-authored first-release validator and staking SDK codec fixtures.
//!
//! These rows pin DTO wire shape only. Cryptographic and committee activation
//! validity is exercised by Core and disposable-network qualification.
//! Rows named `refused_*` hold encodings that Rust refuses, either when decoding
//! or in `validate`; every SDK must refuse them as well.
//!
//! The rows build instructions from their fields, so the target needs a feature:
//! `cargo test -p iroha_data_model --features transparent_api --test validator_staking_sdk_fixtures`.
//! Add `-- --ignored --nocapture <producer>` to print the rows of one fixture file.

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature, SignatureOf};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    asset::AssetId,
    block::BlockHeader,
    consensus::{
        GLOBAL_THRESHOLD_BEACON_VERSION_V1, GlobalThresholdBeaconDkgConstantProofV1,
        GlobalThresholdBeaconDkgDealerCommitmentV1, GlobalThresholdBeaconDkgEncryptedShareV1,
        GlobalThresholdBeaconDkgRecipientKeyV1, GlobalThresholdBeaconDkgSessionV1,
        GlobalThresholdBeaconDkgShareAcceptanceV1, GlobalThresholdBeaconDkgTranscriptV1,
    },
    isi::{
        InstructionBox,
        staking::{
            BondPublicLaneStake, ClaimPublicLaneRewards, FinalizePublicLaneUnbond,
            PublicLanePeerBindingAuthorization, RebindPublicLaneValidatorPeer,
            RegisterPublicLaneValidator,
        },
    },
    nexus::{
        DelegationTerms, PublicLaneFeeRewardClaimV1, PublicLaneMonetaryBondV1,
        PublicLaneMonetaryPlanV1, PublicLaneMonetaryPreconditionV1,
        PublicLaneMonetaryRegistrationV1, PublicLaneMonetaryScopeV1, PublicLaneMonetarySlashV1,
        PublicLaneMonetaryUnbondV1, PublicLanePreparationBalanceV1,
        PublicLanePreparationOperationV1, PublicLanePreparationRequestV1, PublicLanePreparationV1,
        PublicLanePrepareBondV1, PublicLanePrepareClaimV1, PublicLanePrepareRegistrationV1,
        PublicLanePrepareUnbondV1, PublicLanePreparedPlanV1, PublicLaneRewardClaimPlanV1,
        ValidatorCommitteeCredentialsV1, ValidatorCommitteePreparationV1,
        ValidatorCommitteeTransitionV1,
    },
    parameter::system::SumeragiNposParameters,
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, VOTING_UPGRADE_VERSION,
        ValidatorEpochAuthorizationErrorV1, ValidatorEpochAuthorizationV1,
        ValidatorEpochDecisionV1, ValidatorGenerationV1,
    },
};
use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use norito::codec::{DecodeAll, Encode};

fn key(seed: u8, algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], algorithm).expect("deterministic checked key")
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
        b"validator-staking-sdk-wire-v1",
    )))
}

fn peers(algorithm: Algorithm) -> Vec<PeerId> {
    let mut peers = (1_u8..=4)
        .map(|seed| PeerId::new(key(seed, algorithm).public_key().clone()))
        .collect::<Vec<_>>();
    peers.sort();
    peers
}

fn generation(network_id: NetworkId, peers: &[PeerId], generation: u64) -> ValidatorGenerationV1 {
    ValidatorGenerationV1 {
        network_id,
        generation,
        validators: peers.to_vec(),
    }
}

fn dkg_session(network_id: NetworkId) -> GlobalThresholdBeaconDkgSessionV1 {
    GlobalThresholdBeaconDkgSessionV1 {
        version: GLOBAL_THRESHOLD_BEACON_VERSION_V1,
        network_id,
        session_id: [0x31; 32],
        attempt_id: [0x32; 32],
        authority_generation: 1,
        roster_hash: [0x33; 32],
        committee_size: 4,
        threshold: 2,
        start_height: 101,
        commitments_end_height: 111,
        deliveries_end_height: 121,
        acceptances_end_height: 131,
    }
}

fn installed_beacon(session: GlobalThresholdBeaconDkgSessionV1) -> InstalledBeaconEpochBindingV1 {
    InstalledBeaconEpochBindingV1 {
        session_id: session.session_id,
        transcript_hash: [0x58; 32],
    }
}

fn dkg_transcript(
    session: GlobalThresholdBeaconDkgSessionV1,
    peers: &[PeerId],
) -> GlobalThresholdBeaconDkgTranscriptV1 {
    let signature = Signature::from_bytes(&[0x42; 96]);
    let recipient_keys = peers
        .iter()
        .enumerate()
        .map(
            |(index, validator)| GlobalThresholdBeaconDkgRecipientKeyV1 {
                recipient_index: u16::try_from(index + 1).unwrap(),
                validator: validator.clone(),
                x25519_public_key: [u8::try_from(index + 1).unwrap(); 32],
                mlkem768_public_key: vec![u8::try_from(index + 7).unwrap(); 1184],
                signature: signature.clone(),
            },
        )
        .collect::<Vec<_>>();
    let dealer_commitments = (1_u16..=4)
        .map(|dealer_index| GlobalThresholdBeaconDkgDealerCommitmentV1 {
            dealer_index,
            coefficient_commitments: vec![[u8::try_from(dealer_index).unwrap() + 0x10; 96]; 2],
            constant_term_proof: GlobalThresholdBeaconDkgConstantProofV1 {
                commitment: [u8::try_from(dealer_index).unwrap() + 0x20; 96],
                response: [u8::try_from(dealer_index).unwrap() + 0x30; 32],
            },
            signature: signature.clone(),
        })
        .collect::<Vec<_>>();
    let mut encrypted_shares = Vec::new();
    let mut share_acceptances = Vec::new();
    for dealer_index in 1_u16..=4 {
        for recipient_index in 1_u16..=4 {
            encrypted_shares.push(GlobalThresholdBeaconDkgEncryptedShareV1 {
                dealer_index,
                recipient_index,
                dealer_commitment_hash: [u8::try_from(dealer_index).unwrap(); 32],
                recipient_key_hash: [u8::try_from(recipient_index).unwrap(); 32],
                delivery_height: 120,
                ephemeral_x25519_public_key: [0x51; 32],
                mlkem768_ciphertext: vec![0x52; 1088],
                encrypted_share: vec![0x53; 128],
                signature: signature.clone(),
            });
            share_acceptances.push(GlobalThresholdBeaconDkgShareAcceptanceV1 {
                dealer_index,
                recipient_index,
                dealer_commitment_hash: [u8::try_from(dealer_index).unwrap(); 32],
                encrypted_share_hash: [0x54; 32],
                accepted_height: 130,
                signature: signature.clone(),
            });
        }
    }
    GlobalThresholdBeaconDkgTranscriptV1 {
        session,
        generator_h: [0x55; 96],
        generator_v: [0x56; 96],
        dealer_commitments,
        recipient_keys,
        encrypted_shares,
        share_acceptances,
        qualified_dealers: vec![1, 2, 3, 4],
        event_hash: [0x57; 32],
        finalized_at_height: 131,
    }
}

fn all_fixture_rows() -> Vec<(&'static str, Vec<u8>)> {
    let network_id = network();
    let peers = peers(Algorithm::BlsNormal);
    let genesis_generation = generation(network_id, &peers, 0);
    let successor_generation = generation(network_id, &peers, 1);
    let genesis_authorization = ValidatorEpochAuthorizationV1 {
        version: 1,
        network_id,
        epoch: 0,
        first_height: 1,
        last_height: 100,
        authority_generation: 0,
        authority_id: genesis_generation.generation_id().unwrap(),
        beacon: BeaconEpochBindingV1::Bootstrap,
        previous_authorization_id: [0; 32],
        transition_id: [0; 32],
        decision: ValidatorEpochDecisionV1::Genesis,
    };
    let session = dkg_session(network_id);
    let transcript = dkg_transcript(session, &peers);
    let installed = installed_beacon(session);
    let activation = ValidatorEpochAuthorizationV1 {
        version: 1,
        network_id,
        epoch: 2,
        first_height: 201,
        last_height: 300,
        authority_generation: 1,
        authority_id: successor_generation.generation_id().unwrap(),
        beacon: BeaconEpochBindingV1::Installed(installed),
        previous_authorization_id: [0x59; 32],
        transition_id: [0x5a; 32],
        decision: ValidatorEpochDecisionV1::Activate,
    };
    let preparation = ValidatorCommitteePreparationV1 {
        version: 1,
        network_id,
        selection_epoch: 0,
        selection_height: 100,
        selection_anchor: HashOf::from_untyped_unchecked(Hash::new(b"sdk-selection-anchor")),
        target_epoch: 2,
        first_height: 201,
        last_height: 300,
        authority_generation: 1,
        preparing_authorization_id: [0x61; 32],
        election_seed: [0x62; 32],
        eligibility: iroha_data_model::nexus::ValidatorElectionPolicyV1 {
            epoch_length_blocks: 100,
            ..iroha_data_model::nexus::ValidatorElectionPolicyV1::from_npos_parameters(
                &iroha_data_model::parameter::system::SumeragiNposParameters::default(),
            )
            .unwrap()
        },
        committee: peers
            .iter()
            .map(|peer| {
                let key = (1_u8..=4)
                    .map(|seed| key(seed, Algorithm::BlsNormal))
                    .find(|key| key.public_key() == peer.public_key())
                    .unwrap();
                iroha_data_model::sumeragi::epoch::ValidatorCommitteeMemberV1 {
                    validator: peer.clone(),
                    proof_of_possession: iroha_crypto::bls_normal_pop_prove(key.private_key())
                        .unwrap(),
                }
            })
            .collect(),
    };
    preparation
        .validate()
        .expect("real frozen committee and policy");
    assert_eq!(preparation.generation(), successor_generation);
    let transition = ValidatorCommitteeTransitionV1 {
        preparation,
        credentials: Some(ValidatorCommitteeCredentialsV1 { beacon: installed }),
        readiness: Vec::new(),
        pq_readiness: Vec::new(),
        outcome: Some(activation),
    };
    let staker = AccountId::new(key(0x71, Algorithm::Ed25519).public_key().clone());
    let custody = AccountId::new(key(0x72, Algorithm::Ed25519).public_key().clone());
    let xor = SumeragiNposParameters::default()
        .xor_asset_definition_id()
        .clone();
    let pq = pq_epoch_records(network_id, installed);
    let plan = PublicLaneMonetaryPlanV1 {
        network_scope: PublicLaneMonetaryScopeV1::Network(network_id),
        valid_until_height: 210,
        source_asset: AssetId::new(xor.clone(), staker.clone()),
        destination_asset: AssetId::new(xor, custody),
        amount: Quantity::from(1000_u64),
        precondition: PublicLaneMonetaryPreconditionV1::Registration(
            PublicLaneMonetaryRegistrationV1 {
                activation_height: 201,
            },
        ),
    };
    let bond_plan = PublicLaneMonetaryPlanV1 {
        precondition: PublicLaneMonetaryPreconditionV1::Bond(PublicLaneMonetaryBondV1 {
            activation_height: 201,
            peer_id: peers[0].clone(),
        }),
        ..plan.clone()
    };
    let unbond_plan = PublicLaneMonetaryPlanV1 {
        source_asset: plan.destination_asset.clone(),
        destination_asset: plan.source_asset.clone(),
        precondition: PublicLaneMonetaryPreconditionV1::Unbond(PublicLaneMonetaryUnbondV1 {
            activation_height: 201,
            request_hash: Hash::prehashed([0x75; 32]),
        }),
        ..plan.clone()
    };
    // These are exact DTO layouts; a privileged slash's authority and designated
    // sink are authenticated by native execution, not by this wire fixture.
    let slash_plan = PublicLaneMonetaryPlanV1 {
        source_asset: plan.destination_asset.clone(),
        destination_asset: plan.source_asset.clone(),
        precondition: PublicLaneMonetaryPreconditionV1::Slash(PublicLaneMonetarySlashV1 {
            activation_height: 201,
            slashable_exposure: Quantity::from(1500_u64),
        }),
        ..plan.clone()
    };
    let fee_reward_plan = PublicLaneRewardClaimPlanV1 {
        network_scope: PublicLaneMonetaryScopeV1::Network(network_id),
        valid_until_height: 210,
        fee_claim: PublicLaneFeeRewardClaimV1 {
            lifecycle_seal: [0x77; 32],
            beneficiary_id: staker.clone(),
            beneficiary_revision: 4,
            source_asset: plan.destination_asset.clone(),
            destination_asset: plan.source_asset.clone(),
            amount: Quantity::from(7_u64),
            expected_claim_sequence: 5,
        },
    };
    assert!(fee_reward_plan.has_canonical_shape(&staker));
    let new_peer_key = key(0x73, Algorithm::Ed25519);
    let new_peer = PeerId::new(new_peer_key.public_key().clone());
    let consent = PublicLanePeerBindingAuthorization::new(
        network_id,
        LaneId::SINGLE,
        staker.clone(),
        new_peer.clone(),
        201,
        peers[0].clone(),
    );
    let rebind = RebindPublicLaneValidatorPeer::new(
        LaneId::SINGLE,
        staker.clone(),
        new_peer,
        SignatureOf::try_new(new_peer_key.private_key(), &consent).unwrap(),
    );
    let mut rows = vec![
        ("validator_generation", genesis_generation.encode()),
        ("epoch_authorization", genesis_authorization.encode()),
        ("dkg_session", session.encode()),
        ("dkg_transcript", transcript.encode()),
        ("committee_transition", transition.encode()),
        ("monetary_plan", plan.encode()),
        ("monetary_bond_plan", bond_plan.encode()),
        ("monetary_unbond_plan", unbond_plan.encode()),
        ("monetary_slash_plan", slash_plan.encode()),
        ("fee_reward_claim_plan", fee_reward_plan.encode()),
        ("rebind_peer", rebind.encode()),
        ("pq_validator_generation", pq.generation.encode()),
        ("pq_epoch_authorization", pq.genesis.encode()),
        ("pq_retention_authorization", pq.retention.encode()),
        ("voting_upgrade_authorization", pq.voting_upgrade.encode()),
    ];
    let withdrawal_request = Hash::new(b"sdk-withdrawal-request");
    let instructions = instruction_rows(
        &staker,
        &peers[0],
        &plan,
        &bond_plan,
        &unbond_plan,
        &fee_reward_plan,
        withdrawal_request,
    );
    let requests = [
        (
            "prepare_registration_request",
            "prepare_registration_response",
            PublicLanePreparationOperationV1::Registration(PublicLanePrepareRegistrationV1 {
                validator: staker.clone(),
                peer_id: peers[0].clone(),
                amount: plan.amount.clone(),
                candidate: true,
            }),
            PublicLanePreparedPlanV1::Monetary(plan.clone()),
        ),
        (
            "prepare_bond_request",
            "prepare_bond_response",
            PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                validator: staker.clone(),
                staker: staker.clone(),
                amount: bond_plan.amount.clone(),
            }),
            PublicLanePreparedPlanV1::Monetary(bond_plan),
        ),
        (
            "prepare_unbond_request",
            "prepare_unbond_response",
            PublicLanePreparationOperationV1::FinalizeUnbond(PublicLanePrepareUnbondV1 {
                validator: staker.clone(),
                staker: staker.clone(),
                request_id: withdrawal_request,
            }),
            PublicLanePreparedPlanV1::Monetary(unbond_plan),
        ),
        (
            "prepare_claim_request",
            "prepare_claim_response",
            PublicLanePreparationOperationV1::ClaimRewards(PublicLanePrepareClaimV1 {
                recipient: staker.clone(),
            }),
            PublicLanePreparedPlanV1::Claim(fee_reward_plan),
        ),
        // A direct registration has no fresh-peer key activation lead.
        (
            "prepare_direct_registration_request",
            "prepare_direct_registration_response",
            PublicLanePreparationOperationV1::Registration(PublicLanePrepareRegistrationV1 {
                validator: staker,
                peer_id: peers[0].clone(),
                amount: plan.amount.clone(),
                candidate: false,
            }),
            PublicLanePreparedPlanV1::Monetary(plan.clone()),
        ),
    ];
    for (request_name, response_name, operation, prepared_plan) in requests {
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: 10,
            operation,
        };
        let assets: std::collections::BTreeSet<_> =
            [plan.source_asset.clone(), plan.destination_asset.clone()]
                .into_iter()
                .collect();
        let response = PublicLanePreparationV1 {
            request: request.clone(),
            network_id,
            observed_height: 200,
            observed_block_hash: Hash::new(b"sdk-preparation-observation"),
            observed_ledger_time_ms: 20_000,
            assumed_execution_height: 201,
            xor_asset_definition_id: plan.source_asset.definition().clone(),
            plan: prepared_plan,
            balances: assets
                .into_iter()
                .map(|asset| PublicLanePreparationBalanceV1 {
                    asset,
                    balance: Quantity::from(5_000_u64),
                    stake_reserved: Quantity::from(1_000_u64),
                    rewards_reserved: Quantity::from(22_u64),
                })
                .collect(),
        };
        rows.push((request_name, norito::encode_canonical(&request).unwrap()));
        rows.push((response_name, norito::encode_canonical(&response).unwrap()));
    }
    rows.extend(instructions);
    rows
}

/// ML-DSA-65 generation, signed-genesis PQ beacon, its first retained epoch and
/// voting-upgrade authorizations.
struct PqEpochRecords {
    generation: ValidatorGenerationV1,
    genesis: ValidatorEpochAuthorizationV1,
    retention: ValidatorEpochAuthorizationV1,
    voting_upgrade: ValidatorEpochAuthorizationV1,
}

fn pq_epoch_records(
    network_id: NetworkId,
    installed: InstalledBeaconEpochBindingV1,
) -> PqEpochRecords {
    let peers = peers(Algorithm::MlDsa);
    let genesis = generation(network_id, &peers, 0);
    genesis.validate().expect("ordered ML-DSA generation");
    let genesis_authorization = ValidatorEpochAuthorizationV1 {
        version: 1,
        network_id,
        epoch: 0,
        first_height: 1,
        last_height: 100,
        authority_generation: 0,
        authority_id: genesis.generation_id().unwrap(),
        beacon: BeaconEpochBindingV1::PqV1,
        previous_authorization_id: [0; 32],
        transition_id: [0; 32],
        decision: ValidatorEpochDecisionV1::Genesis,
    };
    genesis_authorization
        .validate_against_generation(&genesis)
        .expect("signed PQ genesis authorization");
    let retention = ValidatorEpochAuthorizationV1 {
        epoch: 1,
        first_height: 101,
        last_height: 200,
        previous_authorization_id: genesis_authorization.authorization_id().unwrap(),
        decision: ValidatorEpochDecisionV1::Retain,
        ..genesis_authorization
    };
    retention
        .validate_successor(&genesis_authorization)
        .expect("retained PQ authorization");
    // The voting handoff activates ML-DSA seats and retains the installed threshold beacon.
    let upgraded = generation(network_id, &peers, 1);
    let voting_upgrade = ValidatorEpochAuthorizationV1 {
        version: VOTING_UPGRADE_VERSION,
        network_id,
        epoch: 3,
        first_height: 301,
        last_height: 400,
        authority_generation: 1,
        authority_id: upgraded.generation_id().unwrap(),
        beacon: BeaconEpochBindingV1::Installed(installed),
        previous_authorization_id: [0x5b; 32],
        transition_id: [0x5c; 32],
        decision: ValidatorEpochDecisionV1::Activate,
    };
    voting_upgrade
        .validate_against_generation(&upgraded)
        .expect("voting upgrade authorization");
    PqEpochRecords {
        generation: genesis,
        genesis: genesis_authorization,
        retention,
        voting_upgrade,
    }
}

/// Delegation terms at the full `u64` capacity, which no JavaScript number represents.
fn delegation_metadata() -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(DelegationTerms::LIMIT.parse().unwrap(), u64::MAX);
    metadata.insert(DelegationTerms::COMMISSION.parse().unwrap(), 525_u32);
    metadata.insert("purpose".parse().unwrap(), "sdk-fixture");
    metadata
}

/// Canonical `InstructionBox` frames each SDK builder reproduces from its preparation.
fn instruction_rows(
    staker: &AccountId,
    peer: &PeerId,
    registration_plan: &PublicLaneMonetaryPlanV1,
    bond_plan: &PublicLaneMonetaryPlanV1,
    unbond_plan: &PublicLaneMonetaryPlanV1,
    claim_plan: &PublicLaneRewardClaimPlanV1,
    request_id: Hash,
) -> Vec<(&'static str, Vec<u8>)> {
    let lane_id = LaneId::SINGLE;
    let instructions: [(&'static str, InstructionBox); 4] = [
        (
            "register_validator_instruction",
            RegisterPublicLaneValidator::new(
                lane_id,
                staker.clone(),
                peer.clone(),
                staker.clone(),
                registration_plan.amount.clone(),
                delegation_metadata(),
                registration_plan.clone(),
            )
            .into(),
        ),
        (
            "bond_stake_instruction",
            BondPublicLaneStake {
                lane_id,
                validator: staker.clone(),
                staker: staker.clone(),
                amount: bond_plan.amount.clone(),
                metadata: Metadata::default(),
                monetary_plan: bond_plan.clone(),
            }
            .into(),
        ),
        (
            "finalize_unbond_instruction",
            FinalizePublicLaneUnbond {
                lane_id,
                validator: staker.clone(),
                staker: staker.clone(),
                request_id,
                monetary_plan: unbond_plan.clone(),
            }
            .into(),
        ),
        (
            "claim_rewards_instruction",
            ClaimPublicLaneRewards {
                lane_id,
                account: staker.clone(),
                claim_plan: claim_plan.clone(),
            }
            .into(),
        ),
    ];
    instructions
        .into_iter()
        .map(|(name, instruction)| (name, norito::encode_canonical(&instruction).unwrap()))
        .collect()
}

/// Where Rust refuses a `refused_*` row.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    Decode,
    Validate(ValidatorEpochAuthorizationErrorV1),
}

fn refused_version(actual: u16) -> Refusal {
    Refusal::Validate(ValidatorEpochAuthorizationErrorV1::UnsupportedVersion { actual })
}

fn refused_field(field: &'static str) -> Refusal {
    Refusal::Validate(ValidatorEpochAuthorizationErrorV1::InvalidField { field })
}

/// Concatenate compact-length fields. The refused rows need layouts that no Rust value can
/// hold; `raw_layouts_match_the_rust_encoder` compares this writer with the derived one.
fn record(fields: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for field in fields {
        let mut length = field.len();
        while length >= 0x80 {
            bytes.push(u8::try_from(length & 0x7f).unwrap() | 0x80);
            length >>= 7;
        }
        bytes.push(u8::try_from(length).unwrap());
        bytes.extend_from_slice(field);
    }
    bytes
}

fn record_fields(mut bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut fields = Vec::new();
    while !bytes.is_empty() {
        let mut length = 0_usize;
        for shift in (0..).step_by(7) {
            let byte = bytes[0];
            bytes = &bytes[1..];
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
        }
        let (field, rest) = bytes.split_at(length);
        fields.push(field.to_vec());
        bytes = rest;
    }
    fields
}

fn vector(items: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = u64::try_from(items.len()).unwrap().to_le_bytes().to_vec();
    bytes.extend(record(items));
    bytes
}

/// Encode a generation from `(algorithm tag, raw key)` seats, ordered by raw key.
fn raw_generation(generation: u64, mut seats: Vec<(Algorithm, Vec<u8>)>) -> Vec<u8> {
    seats.sort_by(|left, right| left.1.cmp(&right.1));
    let validators = seats
        .into_iter()
        .map(|(algorithm, key)| {
            let key = std::iter::once(algorithm as u8)
                .chain(key)
                .map(|byte| vec![byte])
                .collect::<Vec<_>>();
            record(&[vector(&key)])
        })
        .collect::<Vec<_>>();
    record(&[
        network().as_bytes().to_vec(),
        generation.to_le_bytes().to_vec(),
        vector(&validators),
    ])
}

fn raw_seats(algorithm: Algorithm) -> Vec<(Algorithm, Vec<u8>)> {
    peers(algorithm)
        .iter()
        .map(|peer| {
            let (algorithm, key) = peer.public_key().to_bytes();
            (algorithm, key.to_vec())
        })
        .collect()
}

fn replace_field(encoded: &[u8], index: usize, value: Vec<u8>) -> Vec<u8> {
    let mut fields = record_fields(encoded);
    fields[index] = value;
    record(&fields)
}

/// Each row differs from an accepted row in the one property its name gives.
fn refused_fixture_rows() -> Vec<(&'static str, Vec<u8>, Refusal)> {
    const BEACON_FIELD: usize = 7;
    const DECISION_FIELD: usize = 10;
    let network_id = network();
    let records = pq_epoch_records(network_id, installed_beacon(dkg_session(network_id)));
    let bls = raw_seats(Algorithm::BlsNormal);
    let ml_dsa = raw_seats(Algorithm::MlDsa);
    let shortened = |mut seats: Vec<(Algorithm, Vec<u8>)>| {
        seats[1].1.pop();
        seats
    };
    let mixed = bls[..3].iter().chain(&ml_dsa[..1]).cloned().collect();
    let upgrade = records.voting_upgrade;
    let installed = upgrade.beacon;
    let retained = records.retention;
    let pq_beacon_with_body = [2_u32.to_le_bytes().to_vec(), record(&[vec![0; 64]])].concat();
    vec![
        (
            "refused_validator_generation_mixed_suites",
            raw_generation(0, mixed),
            refused_field("validator_generation"),
        ),
        (
            "refused_validator_generation_ed25519_suite",
            raw_generation(0, raw_seats(Algorithm::Ed25519)),
            refused_field("validator_generation"),
        ),
        (
            "refused_validator_generation_short_bls_normal_key",
            raw_generation(0, shortened(bls)),
            Refusal::Decode,
        ),
        (
            "refused_validator_generation_short_ml_dsa_key",
            raw_generation(0, shortened(ml_dsa)),
            Refusal::Decode,
        ),
        (
            "refused_epoch_authorization_version_0",
            ValidatorEpochAuthorizationV1 {
                version: 0,
                ..upgrade
            }
            .encode(),
            refused_version(0),
        ),
        (
            "refused_epoch_authorization_version_3",
            ValidatorEpochAuthorizationV1 {
                version: 3,
                ..upgrade
            }
            .encode(),
            refused_version(3),
        ),
        (
            "refused_epoch_authorization_upgrade_before_epoch_3",
            ValidatorEpochAuthorizationV1 {
                epoch: 2,
                ..upgrade
            }
            .encode(),
            refused_version(2),
        ),
        (
            "refused_epoch_authorization_upgrade_by_retention",
            ValidatorEpochAuthorizationV1 {
                transition_id: [0; 32],
                decision: ValidatorEpochDecisionV1::Retain,
                ..upgrade
            }
            .encode(),
            refused_version(2),
        ),
        (
            "refused_epoch_authorization_upgrade_by_cancellation",
            ValidatorEpochAuthorizationV1 {
                decision: ValidatorEpochDecisionV1::RetainAndCancel,
                ..upgrade
            }
            .encode(),
            refused_version(2),
        ),
        (
            "refused_epoch_authorization_upgrade_by_genesis",
            ValidatorEpochAuthorizationV1 {
                version: VOTING_UPGRADE_VERSION,
                ..records.genesis
            }
            .encode(),
            refused_version(2),
        ),
        (
            "refused_epoch_authorization_upgrade_with_pq_beacon",
            ValidatorEpochAuthorizationV1 {
                beacon: BeaconEpochBindingV1::PqV1,
                ..upgrade
            }
            .encode(),
            refused_version(2),
        ),
        (
            "refused_epoch_authorization_upgrade_with_bootstrap_beacon",
            ValidatorEpochAuthorizationV1 {
                beacon: BeaconEpochBindingV1::Bootstrap,
                ..upgrade
            }
            .encode(),
            refused_field("epoch_authorization.beacon"),
        ),
        (
            "refused_epoch_authorization_retention_with_bootstrap_beacon",
            ValidatorEpochAuthorizationV1 {
                beacon: BeaconEpochBindingV1::Bootstrap,
                ..retained
            }
            .encode(),
            refused_field("epoch_authorization.beacon"),
        ),
        (
            "refused_epoch_authorization_genesis_with_installed_beacon",
            ValidatorEpochAuthorizationV1 {
                beacon: installed,
                ..records.genesis
            }
            .encode(),
            refused_field("epoch_authorization.genesis"),
        ),
        (
            "refused_epoch_authorization_pq_beacon_with_body",
            replace_field(&retained.encode(), BEACON_FIELD, pq_beacon_with_body),
            Refusal::Decode,
        ),
        (
            "refused_epoch_authorization_unknown_beacon",
            replace_field(
                &retained.encode(),
                BEACON_FIELD,
                3_u32.to_le_bytes().to_vec(),
            ),
            Refusal::Decode,
        ),
        (
            "refused_epoch_authorization_unknown_decision",
            replace_field(
                &retained.encode(),
                DECISION_FIELD,
                4_u32.to_le_bytes().to_vec(),
            ),
            Refusal::Decode,
        ),
    ]
}

// `preparation_v1.tsv` holds complete frames: the preparation exchanges and the
// instructions built from them. Bare DTO payloads stay in `norito_v1.tsv`.
fn is_preparation_row(name: &str) -> bool {
    name.starts_with("prepare_") || name.ends_with("_instruction")
}

// SDK consumers decode only the current first-release DTO identities.
fn fixture_rows() -> Vec<(&'static str, Vec<u8>)> {
    all_fixture_rows()
        .into_iter()
        .filter(|(name, _)| !is_preparation_row(name))
        .chain(
            refused_fixture_rows()
                .into_iter()
                .map(|(name, bytes, _)| (name, bytes)),
        )
        .collect()
}

fn preparation_fixture_rows() -> Vec<(&'static str, Vec<u8>)> {
    all_fixture_rows()
        .into_iter()
        .filter(|(name, _)| is_preparation_row(name))
        .collect()
}

#[test]
fn pq_rows_carry_the_exact_authority_variants() {
    let rows = fixture_rows();
    let row = |name: &str| {
        let (_, bytes) = rows.iter().find(|(kind, _)| *kind == name).unwrap();
        bytes.as_slice()
    };
    let genesis = ValidatorGenerationV1::decode_all(&mut row("pq_validator_generation")).unwrap();
    genesis.validate().unwrap();
    assert!(
        genesis
            .validators
            .iter()
            .all(|peer| peer.public_key().try_algorithm() == Ok(Algorithm::MlDsa))
    );
    let authorization =
        ValidatorEpochAuthorizationV1::decode_all(&mut row("pq_epoch_authorization")).unwrap();
    authorization.validate_against_generation(&genesis).unwrap();
    assert_eq!(authorization.version, 1);
    assert_eq!(authorization.beacon, BeaconEpochBindingV1::PqV1);
    let upgrade =
        ValidatorEpochAuthorizationV1::decode_all(&mut row("voting_upgrade_authorization"))
            .unwrap();
    upgrade
        .validate_against_generation(&generation(network(), &genesis.validators, 1))
        .unwrap();
    assert_eq!(upgrade.version, VOTING_UPGRADE_VERSION);
    assert!(matches!(upgrade.beacon, BeaconEpochBindingV1::Installed(_)));
}

#[test]
fn instruction_rows_sign_the_exact_prepared_plans() {
    let rows = preparation_fixture_rows();
    let row = |name: &str| &rows.iter().find(|(kind, _)| *kind == name).unwrap().1;
    let instruction = |name: &str| {
        let bytes = row(name);
        let decoded = norito::decode_canonical::<InstructionBox>(bytes).unwrap();
        assert_eq!(
            norito::encode_canonical(&decoded).unwrap(),
            *bytes,
            "{name}"
        );
        decoded
    };
    let prepared = |name: &str| {
        norito::decode_canonical::<PublicLanePreparationV1>(row(name))
            .unwrap()
            .plan
    };
    let register = instruction("register_validator_instruction");
    let register = register
        .as_any()
        .downcast_ref::<RegisterPublicLaneValidator>()
        .unwrap();
    assert_eq!(register.stake_account(), register.validator());
    assert_eq!(register.initial_stake(), &register.monetary_plan().amount);
    assert_eq!(
        DelegationTerms::read(register.metadata()).unwrap(),
        Some(DelegationTerms {
            limit_xor_minor: u64::MAX,
            commission_bps: 525,
        })
    );
    assert_eq!(
        prepared("prepare_direct_registration_response"),
        PublicLanePreparedPlanV1::Monetary(register.monetary_plan().clone())
    );
    let bond = instruction("bond_stake_instruction");
    let bond = bond.as_any().downcast_ref::<BondPublicLaneStake>().unwrap();
    assert_eq!(bond.metadata(), &Metadata::default());
    assert_eq!(
        prepared("prepare_bond_response"),
        PublicLanePreparedPlanV1::Monetary(bond.monetary_plan().clone())
    );
    let unbond = instruction("finalize_unbond_instruction");
    let unbond = unbond
        .as_any()
        .downcast_ref::<FinalizePublicLaneUnbond>()
        .unwrap();
    assert_eq!(unbond.request_id(), &Hash::new(b"sdk-withdrawal-request"));
    assert_eq!(
        prepared("prepare_unbond_response"),
        PublicLanePreparedPlanV1::Monetary(unbond.monetary_plan().clone())
    );
    let claim = instruction("claim_rewards_instruction");
    let claim = claim
        .as_any()
        .downcast_ref::<ClaimPublicLaneRewards>()
        .unwrap();
    assert!(claim.claim_plan().has_canonical_shape(claim.account()));
    assert_eq!(
        prepared("prepare_claim_response"),
        PublicLanePreparedPlanV1::Claim(claim.claim_plan().clone())
    );
}

#[test]
fn operation_specific_monetary_fixtures_roundtrip_exact_bindings_and_network_xor() {
    let xor = SumeragiNposParameters::default()
        .xor_asset_definition_id()
        .clone();
    let rows = fixture_rows();
    let plans = rows
        .iter()
        .filter(|(kind, _)| kind.starts_with("monetary_"))
        .map(|(kind, bytes)| {
            let plan = PublicLaneMonetaryPlanV1::decode_all(&mut bytes.as_slice()).unwrap();
            assert_eq!(plan.encode(), *bytes, "{kind} exact roundtrip");
            assert_eq!(
                plan.network_scope,
                PublicLaneMonetaryScopeV1::Network(network())
            );
            assert_eq!(plan.valid_until_height, 210);
            assert_eq!(plan.amount, Quantity::from(1000_u64));
            for asset in [&plan.source_asset, &plan.destination_asset] {
                assert_eq!(asset.definition(), &xor);
                assert_eq!(asset, &AssetId::new(xor.clone(), asset.account().clone()));
            }
            (*kind, plan)
        })
        .collect::<Vec<_>>();
    assert_eq!(plans.len(), 4);
    let registration = &plans[0].1;
    for (kind, plan) in &plans {
        match &plan.precondition {
            PublicLaneMonetaryPreconditionV1::Registration(value) => {
                assert_eq!(*kind, "monetary_plan");
                assert_eq!(value.activation_height, 201);
            }
            PublicLaneMonetaryPreconditionV1::Bond(value) => {
                assert_eq!(*kind, "monetary_bond_plan");
                assert_eq!(value.activation_height, 201);
                assert_eq!(value.peer_id, peers(Algorithm::BlsNormal)[0]);
                assert_eq!(plan.source_asset, registration.source_asset);
                assert_eq!(plan.destination_asset, registration.destination_asset);
            }
            PublicLaneMonetaryPreconditionV1::Unbond(value) => {
                assert_eq!(*kind, "monetary_unbond_plan");
                assert_eq!(value.activation_height, 201);
                assert_eq!(value.request_hash, Hash::prehashed([0x75; 32]));
                assert_eq!(plan.source_asset, registration.destination_asset);
                assert_eq!(plan.destination_asset, registration.source_asset);
            }
            PublicLaneMonetaryPreconditionV1::Slash(value) => {
                assert_eq!(*kind, "monetary_slash_plan");
                assert_eq!(value.activation_height, 201);
                assert_eq!(value.slashable_exposure, Quantity::from(1500_u64));
                assert_eq!(plan.source_asset, registration.destination_asset);
                assert_eq!(plan.destination_asset, registration.source_asset);
            }
        }
    }
}

#[test]
fn raw_layouts_match_the_rust_encoder() {
    for algorithm in [Algorithm::BlsNormal, Algorithm::MlDsa] {
        let expected = generation(network(), &peers(algorithm), 7).encode();
        assert_eq!(raw_generation(7, raw_seats(algorithm)), expected);
        assert_eq!(record(&record_fields(&expected)), expected);
    }
    let network_id = network();
    let encoded = pq_epoch_records(network_id, installed_beacon(dkg_session(network_id)))
        .retention
        .encode();
    assert_eq!(
        replace_field(&encoded, 7, 2_u32.to_le_bytes().to_vec()),
        encoded,
        "field 7 is the unit PQ beacon"
    );
    assert_eq!(
        replace_field(&encoded, 10, 2_u32.to_le_bytes().to_vec()),
        encoded,
        "field 10 is the unit retention decision"
    );
}

fn admit_generation(bytes: &[u8]) -> Result<ValidatorGenerationV1, Refusal> {
    let value = ValidatorGenerationV1::decode_all(&mut &*bytes).map_err(|_| Refusal::Decode)?;
    value.validate().map_err(Refusal::Validate)?;
    Ok(value)
}

fn admit_authorization(bytes: &[u8]) -> Result<ValidatorEpochAuthorizationV1, Refusal> {
    let value =
        ValidatorEpochAuthorizationV1::decode_all(&mut &*bytes).map_err(|_| Refusal::Decode)?;
    value.validate().map_err(Refusal::Validate)?;
    Ok(value)
}

#[test]
fn accepted_generations_and_authorizations_cover_both_voting_suites() {
    let rows = fixture_rows();
    let row = |name: &str| {
        let (_, bytes) = rows.iter().find(|(kind, _)| *kind == name).unwrap();
        bytes.as_slice()
    };
    for (name, algorithm) in [
        ("validator_generation", Algorithm::BlsNormal),
        ("pq_validator_generation", Algorithm::MlDsa),
    ] {
        let value = admit_generation(row(name)).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        assert_eq!(value.encode(), row(name), "{name} exact roundtrip");
        for peer in &value.validators {
            assert_eq!(peer.public_key().try_algorithm(), Ok(algorithm), "{name}");
        }
    }
    let installed = BeaconEpochBindingV1::Installed(installed_beacon(dkg_session(network())));
    for (name, expected) in [
        (
            "epoch_authorization",
            (
                1,
                0,
                ValidatorEpochDecisionV1::Genesis,
                BeaconEpochBindingV1::Bootstrap,
            ),
        ),
        (
            "pq_epoch_authorization",
            (
                1,
                0,
                ValidatorEpochDecisionV1::Genesis,
                BeaconEpochBindingV1::PqV1,
            ),
        ),
        (
            "pq_retention_authorization",
            (
                1,
                1,
                ValidatorEpochDecisionV1::Retain,
                BeaconEpochBindingV1::PqV1,
            ),
        ),
        (
            "voting_upgrade_authorization",
            (
                VOTING_UPGRADE_VERSION,
                3,
                ValidatorEpochDecisionV1::Activate,
                installed,
            ),
        ),
    ] {
        let value =
            admit_authorization(row(name)).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        assert_eq!(value.encode(), row(name), "{name} exact roundtrip");
        assert_eq!(
            (value.version, value.epoch, value.decision, value.beacon),
            expected,
            "{name}"
        );
    }
}

#[test]
fn refused_rows_are_refused_by_rust_for_their_named_reason() {
    for (name, bytes, refusal) in refused_fixture_rows() {
        let actual = if name.starts_with("refused_validator_generation_") {
            admit_generation(&bytes).map(|_| ())
        } else {
            assert!(name.starts_with("refused_epoch_authorization_"), "{name}");
            admit_authorization(&bytes).map(|_| ())
        };
        assert_eq!(actual, Err(refusal), "{name}");
    }
}

#[test]
fn staking_preparation_frames_keep_schema_alignment_and_exact_native_intent() {
    let rows = preparation_fixture_rows();
    let frames = rows
        .iter()
        .filter(|(name, _)| name.starts_with("prepare_"))
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), 10);
    for (name, bytes) in frames {
        assert_eq!(&bytes[..4], b"NRT0");
        if name.ends_with("_request") {
            let request =
                norito::decode_canonical::<PublicLanePreparationRequestV1>(bytes).unwrap();
            assert_eq!(norito::encode_canonical(&request).unwrap(), *bytes);
            assert!(
                bytes.len() <= iroha_data_model::nexus::PUBLIC_LANE_PREPARATION_REQUEST_MAX_BYTES
            );
            assert_eq!(request.lane_id, LaneId::SINGLE);
            assert_eq!(request.valid_for_blocks, 10);
        } else {
            let response = norito::decode_canonical::<PublicLanePreparationV1>(bytes).unwrap();
            assert_eq!(norito::encode_canonical(&response).unwrap(), *bytes);
            assert!(
                bytes.len() <= iroha_data_model::nexus::PUBLIC_LANE_PREPARATION_RESPONSE_MAX_BYTES
            );
            assert_eq!(response.network_id, network());
            assert_eq!(
                response.observed_height + 1,
                response.assumed_execution_height
            );
            assert_eq!(
                response.xor_asset_definition_id,
                SumeragiNposParameters::default()
                    .xor_asset_definition_id()
                    .clone()
            );
            for row in response.balances {
                assert_eq!(
                    row.asset,
                    AssetId::new(
                        response.xor_asset_definition_id.clone(),
                        row.asset.account().clone()
                    )
                );
                assert_eq!(row.stake_reserved, Quantity::from(1_000_u64));
                assert_eq!(row.rewards_reserved, Quantity::from(22_u64));
            }
        }
    }
}

#[test]
fn retired_synthetic_xor_has_the_same_rejected_sdk_identity() {
    let retired = iroha_data_model::asset::AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::parse_fully_qualified("nexus.universal").unwrap(),
        "xor".parse().unwrap(),
    );
    assert_eq!(
        hex::encode(retired.aid_bytes()),
        "5ecd1e80ac7d4d18b22772091a73fc13"
    );
    assert_ne!(
        retired,
        SumeragiNposParameters::default()
            .xor_asset_definition_id()
            .clone()
    );
}

#[test]
fn committed_validator_staking_sdk_fixtures_match_current_rust_records() {
    let committed = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/validator_staking/norito_v1.tsv"
    ))
    .expect("read canonical validator-staking fixture");
    let rows = committed
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split_once('\t').expect("kind and canonical hex"))
        .collect::<Vec<_>>();
    let expected = fixture_rows();
    assert_eq!(rows.len(), expected.len(), "fixture row count changed");
    for ((kind, bytes), (committed_kind, committed_hex)) in expected.into_iter().zip(rows) {
        assert_eq!(committed_kind, kind, "fixture order or identity changed");
        assert_eq!(
            committed_hex,
            hex::encode(bytes),
            "{kind} Norito bytes drifted"
        );
    }
}

#[test]
#[ignore = "regenerate fixtures/validator_staking/norito_v1.tsv after source model changes"]
fn print_validator_staking_sdk_fixtures() {
    for (kind, bytes) in fixture_rows() {
        println!(
            "VALIDATOR_STAKING_SDK_FIXTURE={kind}\t{}",
            hex::encode(bytes)
        );
    }
}

#[test]
fn committed_staking_preparation_sdk_fixtures_match_current_rust_frames() {
    // Read at runtime so the ignored native producer can run before first capture.
    let committed = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/validator_staking/preparation_v1.tsv"
    )).expect("missing native preparation fixtures; run print_staking_preparation_sdk_fixtures and capture its actual rows");
    let rows = committed
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split_once('\t').expect("kind and canonical hex"))
        .collect::<Vec<_>>();
    let expected = preparation_fixture_rows();
    assert_eq!(
        rows.len(),
        expected.len(),
        "preparation fixture row count changed"
    );
    for ((kind, bytes), (committed_kind, committed_hex)) in expected.into_iter().zip(rows) {
        assert_eq!(
            committed_kind, kind,
            "preparation fixture order or identity changed"
        );
        assert_eq!(
            committed_hex,
            hex::encode(bytes),
            "{kind} Norito frame drifted"
        );
    }
}

#[test]
#[ignore = "capture actual native frames into fixtures/validator_staking/preparation_v1.tsv"]
fn print_staking_preparation_sdk_fixtures() {
    for (kind, bytes) in preparation_fixture_rows() {
        println!(
            "STAKING_PREPARATION_SDK_FIXTURE={kind}\t{}",
            hex::encode(bytes)
        );
    }
}
