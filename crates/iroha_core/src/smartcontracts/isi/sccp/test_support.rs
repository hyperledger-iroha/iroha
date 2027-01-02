//! Deterministic fixtures shared by the SCCP core unit tests (`specs/sccp.md` §4).
//!
//! Owner: ws20. Later SCCP workstreams may extend these fixtures for their own tests.

use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{
        RetainedEvidenceRecord, State, StateTransaction, World, WorldBlock, WorldReadOnly as _,
    },
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::sccp::{
    deployment::SccpCommitteePinV1,
    generation::{SccpAnchorV1, SccpCommitteeGenerationV1, SccpGenerationCauseV1},
};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::BlockHeader,
    bridge::SccpNetworkV1,
    isi::{
        InstructionBox,
        sccp::{
            AdvanceSccpLightClientV1, InitializeSccpV1, RecordSccpMessage,
            ReportSccpLightClientEquivocationV1, SettleSccpV1, SubmitSccpForgeryEvidenceV1,
            SubmitSccpInboundMessageV1, SubmitSccpOutboundVoidV1,
        },
    },
    sccp::{
        commitment::SccpBlockCommitmentV1,
        control::{SccpControlRecordV1, SccpLeafRefV1},
        deployment::{SccpDeploymentV1, SccpEvmDeploymentV1},
        escrow::sccp_network_escrow_account_id_v1,
        governance::{
            SccpGovernanceActionV1, SccpGovernanceProposalV1, SccpGovernanceSubjectV1,
            SccpSetParametersActionV1,
        },
        inbound::{
            SccpInboundRecordV1, SccpInboundStatusV1, SccpPendingReasonV1, SccpSourceLocatorV1,
            SccpSourceProofBytesV1,
        },
        light_client::{
            SccpLcAdvanceBytesV1, SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1,
            SccpLcCheckpointV1, SccpLcConsensusSetV1, SccpLcEvidenceBytesV1, SccpLcHeadV1,
            SccpLcPointV1, SccpLcProfileActivationV1, SccpLightClientParamsV1, SccpLightClientV1,
        },
        outbound::{SccpOutboundMessageRecordV1, SccpOutboundStatusV1},
        params::SccpParametersV1,
        registry::{SccpRouteRevisionV1, SccpRouteV1},
    },
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::numeric::Numeric;
use std::num::NonZeroU64;

/// Select the verifier of one light-client profile, as a founding recipe or a governed runtime
/// change does.
pub fn select_verifier(
    stx: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    profile: iroha_sccp::light_client::profile::SccpLcProfileRefV1,
) {
    let descriptor = crate::runtime::catalog::sccp::descriptor(
        stx.world.runtime_selection().services_profile,
        network,
        profile,
    );
    let id = descriptor.id().unwrap();
    stx.world.runtime_definitions.insert(id, descriptor);
    let active = &mut stx.world.runtime_selection.get_mut().active;
    active.push(id);
    active.sort_unstable();
}

/// Select what a chain outside the baseline needs before its first light client.
pub fn select_first_verifier(stx: &mut StateTransaction<'_, '_>, network: SccpNetworkV1) {
    let profile = iroha_sccp::light_client::profile::SccpLcProfileCatalogV1::compiled()
        .genesis()
        .get(network)
        .expect("compiled profile");
    if crate::runtime::catalog::sccp::requires_selection(network, profile.version) {
        select_verifier(stx, network, profile);
    }
}

/// Return a blank test State with explicit ordinary crypto authoring only.
pub fn blank_state() -> State {
    blank_state_with_staking(None)
}

/// Publish one fixture record and its original preimage through the World evidence writers.
pub(crate) fn publish_fixture_evidence(world: &World, id: Hash, record: RetainedEvidenceRecord) {
    world
        .consensus_evidence
        .try_with_admitted_block(|block| {
            block
                .try_insert_admitted(id, record)
                .map_err(|(_, error)| error)
        })
        .expect("admit the fixture evidence and its undo entry");
}

/// Remove a known fixture record in its own block, retaining it in the undo map.
pub(super) fn remove_fixture_evidence(world: &World, id: Hash) -> RetainedEvidenceRecord {
    world
        .consensus_evidence
        .try_with_admitted_block(|block| block.try_remove_admitted(id).map_err(|(_, error)| error))
        .expect("admit the fixture evidence removal")
        .expect("the original retained fixture record exists")
}

/// Construct a component State after the caller explicitly chooses its original
/// staking input. This creates no authenticated genesis policy capability.
pub fn blank_state_with_staking(
    staking: Option<iroha_data_model::block::consensus::PublicLaneStakingPolicy>,
) -> State {
    let mut world = World::default();
    let policy = iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(
        Algorithm::ALL.to_vec(),
    )
    .unwrap();
    world
        .set_parameter_for_testing(policy.into_parameter().unwrap())
        .unwrap();
    if let Some(staking) = staking {
        world
            .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
                staking.into_custom_parameter().unwrap(),
            ))
            .unwrap();
    }
    State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

/// Original component fixture delay that meets the Taira SCCP liability floor.
pub const SCCP_UNBONDING_DELAY_MS: u64 = 1_814_400_000;

/// Return a header at `height` with creation time `height × 4 s`.
pub fn header(height: u64) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).expect("nonzero fixture height"),
        None,
        None,
        height.saturating_mul(4_000),
        0,
    )
}

fn ed25519(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("deterministic seed")
}

/// Return a deterministic account.
pub fn authority(seed: u8) -> AccountId {
    AccountId::new(authority_key(seed))
}

/// Return the key of the deterministic account [`authority`] of `seed`.
pub fn authority_key(seed: u8) -> iroha_crypto::PublicKey {
    ed25519(seed).public_key().clone()
}

/// Return a deterministic peer: a committee member of the consensus inputs of a height.
pub fn peer(seed: u8) -> PeerId {
    PeerId::new(ed25519(seed.wrapping_add(0x80)).public_key().clone())
}

fn network_id(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
        [seed; 32],
    )))
}

fn word(seed: u8) -> [u8; 32] {
    [seed; 32]
}

fn address(seed: u8) -> [u8; 20] {
    [seed; 20]
}

/// Populated values of the SCCP v1 instructions.
pub struct SampleInstructions;

impl SampleInstructions {
    /// Return `InitializeSccpV1`.
    pub(crate) fn initialize() -> InitializeSccpV1 {
        InitializeSccpV1 {
            parameters: SccpParametersV1::taira_default(),
            reset_nonce: [0x5a; 32],
        }
    }

    /// Return an outbound record request.
    pub(crate) fn record() -> RecordSccpMessage {
        RecordSccpMessage {
            network: SccpNetworkV1::EthereumMainnet,
            expected_revision: 1,
            amount: Numeric::new(1_500_000_000_u64, 9),
            recipient: vec![0x22; 20],
        }
    }

    /// Registration of the canonical KUSD definition.
    pub(crate) fn register_token() -> iroha_data_model::isi::sccp::RegisterSccpTokenV1 {
        iroha_data_model::isi::sccp::RegisterSccpTokenV1 {
            asset_definition: iroha_data_model::sccp::escrow::sccp_taira_kusd_asset_definition_id(),
        }
    }

    /// Return an explicit voluntary contribution to a specific reconciliation window.
    pub(crate) fn fund() -> iroha_data_model::isi::sccp::FundSccpReconciliationV1 {
        iroha_data_model::isi::sccp::FundSccpReconciliationV1 {
            network: SccpNetworkV1::EthereumMainnet,
            revision: 1,
            quarantine_certificate_id: [7; 32],
            opened_at_ms: 1,
            expected_liability: 0,
            amount: Numeric::new(1_u64, 0),
        }
    }

    /// Return a bounded rotation proof with its original header.
    pub(crate) fn rotation() -> iroha_data_model::isi::sccp::ProveSccpRotationV1 {
        iroha_data_model::isi::sccp::ProveSccpRotationV1 {
            network: SccpNetworkV1::EthereumMainnet,
            revision: 1,
            proof: SccpSourceProofBytesV1::new(vec![1]).expect("bounded proof"),
            header: [2; 221],
            result_body: [3; 32],
            anchor: None,
        }
    }

    /// Return an inbound proof submission.
    pub(crate) fn inbound() -> SubmitSccpInboundMessageV1 {
        SubmitSccpInboundMessageV1 {
            network: SccpNetworkV1::TonMainnet,
            revision: 2,
            payload: vec![2, 1, 0, 0, 0, 4],
            proof: SccpSourceProofBytesV1::new(vec![0x4e, 0x52, 0x54, 0x30, 0x01])
                .expect("bounded proof"),
        }
    }

    /// Return a settlement retry.
    pub(crate) fn settle() -> SettleSccpV1 {
        SettleSccpV1::inbound(word(6))
    }

    /// Return a void proof submission.
    pub(crate) fn void() -> SubmitSccpOutboundVoidV1 {
        SubmitSccpOutboundVoidV1 {
            network: SccpNetworkV1::BscMainnet,
            revision: 1,
            proof: SccpSourceProofBytesV1::new(vec![0x4e, 0x52, 0x54, 0x30, 0x02])
                .expect("bounded proof"),
        }
    }

    /// Return a bounded forged-mint proof submission.
    pub(crate) fn forged_mint() -> iroha_data_model::isi::sccp::ProveSccpForgedMintV1 {
        iroha_data_model::isi::sccp::ProveSccpForgedMintV1 {
            network: SccpNetworkV1::BscMainnet,
            revision: 1,
            proof: iroha_data_model::sccp::reconciliation::SccpForgedMintProofV1 {
                source: SccpSourceProofBytesV1::new(vec![1]).unwrap(),
                payload: iroha_data_model::sccp::reconciliation::SccpForgedMintPayloadV1::new(
                    vec![1],
                )
                .unwrap(),
            },
        }
    }

    /// Return a light-client advance.
    pub(crate) fn advance() -> AdvanceSccpLightClientV1 {
        AdvanceSccpLightClientV1 {
            network: SccpNetworkV1::EthereumMainnet,
            expected_state_hash: Some(word(8)),
            advance: SccpLcAdvanceBytesV1::new(vec![1; 64]).expect("bounded advance"),
        }
    }

    /// Return a light-client equivocation report.
    pub(crate) fn equivocation() -> ReportSccpLightClientEquivocationV1 {
        ReportSccpLightClientEquivocationV1 {
            network: SccpNetworkV1::BscMainnet,
            a: SccpLcEvidenceBytesV1::new(vec![1, 2]).expect("bounded evidence"),
            b: SccpLcEvidenceBytesV1::new(vec![3, 4]).expect("bounded evidence"),
        }
    }

    /// Return every instruction boxed, in the canonical v1 order.
    pub(crate) fn all() -> Vec<InstructionBox> {
        vec![
            Self::initialize().into(),
            iroha_data_model::isi::sccp::AcceptSccpPausePanelSeatV1 { panel_seq: 1 }.into(),
            iroha_data_model::isi::sccp::EndorseSccpFastPauseV1 {
                network_id: network_id(1),
                network: SccpNetworkV1::EthereumMainnet,
                panel_id: [1; 32],
                head: 0,
                incident_digest: [2; 32],
            }
            .into(),
            Self::record().into(),
            Self::inbound().into(),
            Self::settle().into(),
            Self::void().into(),
            Self::forged_mint().into(),
            Self::advance().into(),
            Self::equivocation().into(),
            SubmitSccpForgeryEvidenceV1 {
                qc: [0; 116],
                header: [0; 221],
                aggregate_signature: [0; 96],
                anchor: None,
            }
            .into(),
            Self::fund().into(),
            Self::rotation().into(),
            Self::register_token().into(),
        ]
    }
}

/// Return an ordinary signed transaction that claims no SCCP exemption.
pub fn sample_signed_transaction() -> SignedTransaction {
    sample_transaction(vec![
        iroha_data_model::isi::Log::new(iroha_data_model::Level::INFO, "ordinary".to_owned())
            .into(),
    ])
}

/// Return a transaction that signs `instructions`.
pub fn sample_transaction(
    instructions: Vec<iroha_data_model::isi::InstructionBox>,
) -> SignedTransaction {
    let key_pair = ed25519(0x41);
    TransactionBuilder::new(
        network_id(9),
        AccountId::new(key_pair.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(key_pair.private_key())
}

/// Return an empty route of `network` with one staged revision `1`.
pub fn sample_route(network: SccpNetworkV1) -> SccpRouteV1 {
    let escrow = sccp_network_escrow_account_id_v1(&network_id(7), network)
        .expect("an external network has a route");
    let mut route = SccpRouteV1::empty(network, escrow).expect("an external network has a route");
    let deployment = SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
        address: address(0x33),
        runtime_code_hash: word(0x34),
    });
    route.revisions.insert(
        1,
        SccpRouteRevisionV1::staged(
            1,
            deployment,
            iroha_data_model::sccp::deployment::SccpCommitteePinV1 {
                generation: 1,
                committee_root: [0x44; 32],
                start_height: 1,
                until_ms: 1_801_209_600_000,
            },
            1_000_000_000_000,
            2,
        ),
    );
    route
}

/// Return a statically valid SCCP governance proposal under `network_id`.
pub fn sample_proposal(network_id: NetworkId) -> SccpGovernanceProposalV1 {
    SccpGovernanceProposalV1 {
        network_id,
        base_revisions: vec![(SccpGovernanceSubjectV1::Parameters, 0).into()],
        actions: vec![SccpGovernanceActionV1::SetParameters(
            SccpSetParametersActionV1 {
                next: SccpParametersV1::taira_default(),
            },
        )],
    }
}

/// A structurally valid retained generation with real canonical BLS keys and an original binding.
pub fn sample_generation(
    seed: u8,
) -> iroha_data_model::sccp::generation::SccpCommitteeGenerationV1 {
    use iroha_data_model::sccp::generation::{
        SccpCommitteeGenerationV1, SccpGenerationCauseV1, SccpGenerationMemberV1,
    };
    let mut keys = (1..=4)
        .map(|index| {
            let mut bytes = vec![seed; 32];
            bytes[0] = index;
            let pair = KeyPair::try_from_seed(bytes, Algorithm::BlsNormal).expect("BLS key");
            pair.public_key()
                .try_to_bytes()
                .expect("BLS bytes")
                .1
                .try_into()
                .expect("48-byte BLS key")
        })
        .collect::<Vec<[u8; 48]>>();
    keys.sort_unstable();
    let parameters = SccpParametersV1::taira_default();
    let time = u64::from(seed) * 1_000;
    SccpCommitteeGenerationV1 {
        generation: u64::from(seed),
        committee_root: iroha_data_model::sumeragi_finality::certified_result::committee_root(
            &keys,
        )
        .expect("committee root"),
        members: vec![
            Some(SccpGenerationMemberV1 {
                lane_id: iroha_model_base::topology::LaneId::SINGLE,
                validator: authority(seed),
                activation_height: 1,
            }),
            None,
            None,
            None,
        ],
        keys,
        cause: if seed == 1 {
            SccpGenerationCauseV1::Genesis
        } else {
            SccpGenerationCauseV1::Heartbeat
        },
        start_height: u64::from(seed),
        start_timestamp_ms: time,
        start_lc: time,
        validity_ms: parameters.committee_validity_ms,
        deadline_ms: time + parameters.committee_validity_ms,
        grace_ms: parameters.forgery_evidence_grace_ms,
        progress_cap_ms: parameters.destination_progress_cap_ms,
        liable_until_lc: time
            + parameters.committee_validity_ms
            + parameters.forgery_evidence_grace_ms,
        dest_cleared_lc: None,
        end: None,
    }
}

/// Populate every SCCP world map and cell of `block` with `seed`-distinct values, so a
/// snapshot or projection test exercises the complete SCCP field inventory.
pub fn populate_every_sccp_map(
    block: &mut WorldBlock<'_>,
    seed: u8,
    taira: &NetworkId,
    budget: &iroha_allocation::AllocationBudget,
) {
    use iroha_data_model::sccp::registry::SccpRouteActivationV1;
    use iroha_sccp::v1::{hashes, history::HistoryAccumulatorV1, payload::SccpTransferPayloadV1};
    use mv::storage::StorageReadOnly as _;

    let network = SccpNetworkV1::EthereumMainnet;
    let height = u64::from(seed) + 10;
    *block.sccp_parameters.get_mut() = Some(SccpParametersV1::taira_default());
    *block.sccp_reset_nonce.get_mut() = Some(word(seed | 1));
    block
        .sccp_committee_generations
        .try_insert_admitted(
            u64::from(seed),
            super::generation_record::RetainedSccpGeneration::admit(
                &sample_generation(seed),
                budget,
            )
            .unwrap(),
        )
        .unwrap();
    *block.sccp_committee_current.get_mut() = u64::from(seed);
    *block.sccp_liability_clock.get_mut() = u64::from(seed) * 1_000;
    *block.sccp_degraded_run.get_mut() = u32::from(seed);
    *block.sccp_anchor_open.get_mut() = super::anchor_record::RetainedSccpAnchors::admit(
        &[iroha_data_model::sccp::generation::SccpAnchorV1 {
            core_hash: word(seed),
            result: word(seed.wrapping_add(1)),
        }],
        budget,
    )
    .unwrap();
    block
        .sccp_anchor_chunks
        .try_insert_admitted(u64::from(seed), word(seed))
        .unwrap();
    // Both snapshot images must describe the same deployment and enclosing
    // network. The seed picks distinct parties, not the next nonce or index.
    let mut route = block.sccp_routes.get(&network).cloned().unwrap_or_else(|| {
        let mut route = sample_route(network);
        route.escrow = sccp_network_escrow_account_id_v1(taira, network).unwrap();
        route
    });
    let revision = route.revisions.get_mut(&1).unwrap();
    revision.activation = SccpRouteActivationV1::Bidirectional;
    revision.ever_activated = true;
    let nonce = revision.next_outbound_nonce;
    let amount = 1_000_000_000;
    revision.next_outbound_nonce += 1;
    revision.liability += amount;
    let deadline_ms = height * 4_000 + 604_800_000;
    let sender = authority(seed);
    let account = super::outbound::sender_bytes(&sender).unwrap();
    let peer = address(seed).to_vec();
    let outbound = SccpTransferPayloadV1::outbound(
        network,
        nonce,
        1,
        deadline_ms,
        amount,
        account.clone(),
        peer.clone(),
    )
    .unwrap();
    let inbound = SccpTransferPayloadV1::inbound(network, nonce, 1, amount, peer, account).unwrap();
    let id = outbound.message_id(taira.as_bytes()).unwrap();
    let leaf = hashes::transfer_leaf(&id, &revision.destination_word);
    // Positioned controls precede transaction leaves at this height.
    let control_nonce = revision.next_control_nonce;
    revision.next_control_nonce += 1;
    // A repeated Parliament lift still consumes a nonce and permits the following send.
    revision.destination_paused = false;
    let fields = iroha_sccp::v1::control::ControlLeafV1 {
        route_revision: 1,
        control_nonce,
        track: iroha_sccp::v1::control::TRACK_PARLIAMENT,
        parliament_paused: u8::from(revision.destination_paused),
        fast_pause_until_ms: 0,
        certificate_id: word(seed),
        effect_hash: [5; 32],
    };
    let control = iroha_sccp::v1::control::control_leaf(
        taira.as_bytes(),
        network,
        &revision.destination_word,
        &fields,
    )
    .unwrap();
    block.sccp_control_messages.insert(
        (network, 1, control_nonce),
        SccpControlRecordV1 {
            track: fields.track,
            parliament_paused: revision.destination_paused,
            fast_pause_until_ms: fields.fast_pause_until_ms,
            height,
            commitment_index: 0,
            leaf: control,
            certificate_id: fields.certificate_id,
            effect_hash: fields.effect_hash,
        },
    );
    block.sccp_block_leaves.insert(
        (height, 0),
        SccpLeafRefV1::control(network, 1, control_nonce),
    );
    block
        .sccp_block_leaves
        .insert((height, 1), SccpLeafRefV1::transfer(id));
    let root = hashes::node(&control, &leaf);
    let history = block.sccp_history.get_mut();
    let history_index = history.size;
    let history_leaf = hashes::history_leaf(height, &root, 2);
    history.peaks =
        HistoryAccumulatorV1::appended_peaks(history_index, &history.peaks, &history_leaf).unwrap();
    history.size += 1;
    block.sccp_block_commitments.insert(
        height,
        SccpBlockCommitmentV1 {
            root,
            message_count: 2,
            history_index,
        },
    );
    block
        .sccp_history_leaves
        .insert(history_index, (height, history_leaf));
    block.sccp_outbound_messages.insert(
        id,
        SccpOutboundMessageRecordV1 {
            network,
            revision: 1,
            nonce,
            height,
            commitment_index: 1,
            deadline_ms,
            sender,
            amount,
            payload: outbound.encode().unwrap(),
            leaf,
            status: SccpOutboundStatusV1::Recorded,
        },
    );
    block.sccp_outbound_by_nonce.insert((network, 1, nonce), id);
    block.sccp_fast_pauses.insert(
        network,
        super::pause_record::RetainedSccpFastPause::admit(&sample_fast_pause(seed), budget)
            .expect("funded pause"),
    );
    block
        .sccp_fast_pause_suspended_until_ms
        .insert(network, u64::from(seed) * 1_000);
    block.sccp_fast_pause_rounds.insert(
        (
            network,
            iroha_data_model::sccp::fast_pause::SccpPanelRoleV1::Primary,
        ),
        super::pause_record::RetainedSccpFastPauseRound::admit(
            &sample_fast_pause_round(seed),
            budget,
        )
        .expect("funded round"),
    );
    *block.sccp_pause_panel.get_mut() = Some(
        super::pause_record::RetainedSccpPausePanel::admit(&sample_pause_panel(seed), budget)
            .expect("funded panel"),
    );
    block
        .sccp_destination_words
        .insert(route.revisions[&1].destination_word, (network, 1));
    block.sccp_routes.insert(network, route);
    block
        .sccp_governance_revisions
        .insert(SccpGovernanceSubjectV1::Route(network), u64::from(seed));
    block.sccp_inbound_messages.insert(
        inbound.message_id(taira.as_bytes()).unwrap(),
        SccpInboundRecordV1 {
            network,
            revision: 1,
            payload: inbound.encode().unwrap(),
            source_locator: SccpSourceLocatorV1 {
                source_height: height,
                block_hash: word(seed),
                index_in_block: 0,
            },
            proven_at_height: height,
            fee_due: 0,
            status: SccpInboundStatusV1::pending(SccpPendingReasonV1::Disabled),
        },
    );
    block
        .sccp_pending_counts
        .insert((network, 1), (nonce + 1, 0));
    block.sccp_light_clients.insert(
        network,
        SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(network).expect("external network"),
            head: SccpLcHeadV1 {
                latest_set_id: u64::from(seed),
                latest_finalized: SccpLcPointV1 {
                    source_height: height,
                    block_hash: word(seed),
                    source_time_ms: height * 12_000,
                },
                last_progress_taira_ms: height * 4_000,
            },
            frozen: None,
            state_hash: word(seed),
        },
    );
    let lc_set = SccpLcConsensusSetV1 {
        set_id: u64::from(seed),
        valid_from_source_height: height,
        superseded_at_source_ms: None,
        set_bytes: vec![seed; 16],
    };
    let lc_set = super::light_client_set::RetainedSccpLcSet::admit(
        (&lc_set).into(),
        block.sccp_light_client_sets.allocation_budget(),
    )
    .unwrap();
    block
        .sccp_light_client_sets
        .try_insert_admitted((network, u64::from(seed)), lc_set)
        .unwrap();
    block.sccp_light_client_checkpoints.insert(
        (network, height),
        SccpLcCheckpointV1 {
            data: SccpLcCheckpointDataV1 {
                source_height: height,
                block_hash: word(seed),
                state_root: Some(word(seed)),
                receipts_or_tx_root: word(seed),
                source_time_ms: height * 12_000,
            },
            recorded_at_taira_ms: height * 4_000,
            origin: SccpLcCheckpointOriginV1::Advance,
        },
    );
    block
        .sccp_light_client_stride_index
        .insert((network, height / 8_192), height);
    block.sccp_light_client_profiles.insert(
        (network, u32::from(seed) + 1),
        SccpLcProfileActivationV1 {
            profile_hash: word(seed),
            activation_height: height + 1,
            proposal_id: word(seed),
        },
    );
}

/// Execute signed NPoS genesis through the original validator registrations and
/// `InitializeSccpV1`. Signer and operator inputs must precede genesis construction.
pub(crate) fn signed_sccp_chain(
    cadence: NonZeroU64,
    configure_identity: impl FnOnce(&mut crate::sumeragi::test_chain::TestChainConfig),
) -> crate::sumeragi::test_chain::CertifiedTestChain {
    signed_chain_of(cadence, super::forgery::tests::keys(), configure_identity)
}

/// The same genesis signed and voted with ML-DSA-65: each voter has a BLS seat and an XMSS key.
pub(crate) fn signed_mldsa_sccp_chain(
    cadence: NonZeroU64,
    configure_identity: impl FnOnce(&mut crate::sumeragi::test_chain::TestChainConfig),
) -> crate::sumeragi::test_chain::CertifiedTestChain {
    use super::forgery::tests::{keys, ml_dsa_voters, seats};
    use iroha_data_model::{parameter::Parameter, sumeragi_finality::xmss_parameter_v1};

    let voters = ml_dsa_voters();
    let roster = [[1; 40], [2; 40], [3; 40], [4; 40]];
    let parameters = [
        seats(&voters, &keys()),
        Parameter::Custom(xmss_parameter_v1(&roster).unwrap()),
    ];
    signed_chain_of(cadence, voters, |config| {
        config.genesis_key =
            iroha_crypto::KeyPair::from_seed(vec![0xA5; 32], iroha_crypto::Algorithm::MlDsa);
        config.genesis_parameters.extend(parameters);
        configure_identity(config);
    })
}

fn signed_chain_of(
    cadence: NonZeroU64,
    keys: Vec<iroha_crypto::KeyPair>,
    configure_identity: impl FnOnce(&mut crate::sumeragi::test_chain::TestChainConfig),
) -> crate::sumeragi::test_chain::CertifiedTestChain {
    use crate::{
        state::WorldReadOnly as _,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_data_model::parameter::{
        Parameter, SumeragiParameter, system::SumeragiNposParameters,
    };

    let mut config = TestChainConfig::new(World::new(), 1_000);
    configure_identity(&mut config);
    config.consensus_mode = iroha_data_model::parameter::system::SumeragiConsensusMode::Npos;
    config.genesis_block_cadence_ms = cadence;
    // Preserve SCCP's original one-hour epoch duration in both signed cadence fixtures.
    let epoch_ms = iroha_data_model::sccp::params::SCCP_MIN_EPOCH_MS_V1;
    let epoch_length_blocks = NonZeroU64::new(epoch_ms / cadence.get()).unwrap();
    assert_eq!(
        epoch_length_blocks.get().checked_mul(cadence.get()),
        Some(epoch_ms)
    );
    let npos = SumeragiNposParameters {
        epoch_length_blocks,
        max_validators: 4,
        ..SumeragiNposParameters::default()
    };
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            npos.epoch_length_blocks,
        )),
        Parameter::Custom(npos.into_custom_parameter()),
    ]);
    let mut staking = crate::sumeragi::test_chain::staking_fixture_policy(
        SumeragiNposParameters::default().xor_asset_definition_id,
    );
    staking.unbonding_delay_ms = SCCP_UNBONDING_DELAY_MS;
    staking.max_slash_bps = 1;
    super::forgery::tests::replace_original_staking_parameter(&mut config, &staking);
    config.validator_keys = Some(keys.clone());
    super::forgery::tests::register_genesis_members(&mut config, &keys, &staking);
    config
        .genesis_instructions
        .push(SampleInstructions::initialize().into());
    let chain = CertifiedTestChain::start(config).expect("original signed SCCP genesis");
    assert_eq!(
        chain.state().view().world().parameters().staking_policy(),
        Some(&staking)
    );
    chain
}

/// Run signed-instruction component checks against an initialized Global parent.
/// The successor block remains an isolated execution fixture.
pub(crate) fn with_signed_record_block(
    test: impl FnOnce(&mut crate::state::StateBlock<'_>, &AccountId),
) {
    let chain = signed_sccp_chain(NonZeroU64::new(1_000).unwrap(), |config| {
        config.genesis_key = ed25519(55);
    });
    let state = chain.state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1")
        .expect("selected SCCP recovery module");
    let header = BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        state.view().latest_block_hash(),
        None,
        2_000,
        0,
    );
    let mut block = state.block(header);
    test(&mut block, chain.genesis_account());
}

/// EVM contract address of the outbound fixture's Ethereum revision 1.
pub const OUTBOUND_FIXTURE_CONTRACT: [u8; 20] = [0xc0; 20];

/// Add Ethereum revision 1 in `Bidirectional` to the signed SCCP genesis fixture (§4.4).
pub fn install_outbound_route(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    max_wrapped_supply: u128,
) {
    use super::{escrow, store};
    use crate::state::StateReadOnly as _;
    use iroha_data_model::sccp::registry::SccpRouteActivationV1;
    use mv::storage::StorageReadOnly as _;

    let network = SccpNetworkV1::EthereumMainnet;
    assert_eq!(
        store::parameters::get(&*state_transaction.world).as_ref(),
        Some(&SccpParametersV1::taira_default())
    );
    let mut route = store::routes::get(&*state_transaction.world, &network)
        .cloned()
        .expect("original SCCP route");
    assert!(route.revisions.is_empty());
    assert_eq!(
        Some(&route.escrow),
        escrow::escrow_account(state_transaction.network_id(), network).as_ref()
    );
    assert!(
        state_transaction
            .world
            .accounts
            .get(&route.escrow)
            .is_some()
    );

    // Pin the same backed committee that the exposure check will inspect.
    install_exposure_fixture(state_transaction, network);
    let mut revision = SccpRouteRevisionV1::staged(
        1,
        SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: OUTBOUND_FIXTURE_CONTRACT,
            runtime_code_hash: word(0x34),
        }),
        sample_pin(
            store::committee_generations::get(&*state_transaction.world, &1)
                .expect("backed SCCP generation"),
        ),
        max_wrapped_supply,
        2,
    );
    revision.activation = SccpRouteActivationV1::Bidirectional;
    route.revisions.insert(1, revision);
    store::routes::insert(state_transaction, network, route).expect("route");
}

/// Define `network`'s asset if this world lacks it, owned by `holder`, and mint `units` Taira
/// units of it to `holder`.
pub fn mint_route_asset(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    holder: &AccountId,
    units: u128,
) {
    use crate::{smartcontracts::Execute as _, state::WorldReadOnly as _};
    use iroha_data_model::{
        asset::{AssetBalancePolicy, AssetDefinition, AssetId},
        isi::{Mint, Register},
    };

    let definition = super::escrow::route_asset(network).expect("route");
    if stx.world.asset_definition(&definition).is_err() {
        Register::asset_definition(AssetDefinition::numeric(
            definition.clone(),
            "asset".to_owned(),
            AssetBalancePolicy::Global,
            None,
        ))
        .execute(holder, stx)
        .expect("route asset definition");
    }
    Mint::asset_quantity(
        super::escrow::unit_quantity(units).expect("quantity"),
        AssetId::of(definition, holder.clone()),
    )
    .execute(holder, stx)
    .expect("route asset balance");
}

/// Set `holder`'s XOR balance to `units` Taira units.
pub fn set_xor_balance(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    holder: &AccountId,
    units: u128,
) {
    use iroha_data_model::{
        IntoKeyValue,
        asset::{Asset, AssetId},
        sccp::escrow::sccp_taira_xor_asset_definition_id,
    };

    let asset = AssetId::of(sccp_taira_xor_asset_definition_id(), holder.clone());
    let quantity = super::escrow::unit_quantity(units).expect("XOR quantity");
    let (_, value) = Asset::new(asset.clone(), quantity).into_key_value();
    state_transaction.world.assets.insert(asset, value);
}

/// Return the fixture's record of `amount_xor` whole XOR to `recipient` on Ethereum revision 1.
pub fn outbound_record(amount_xor: u32, recipient: [u8; 20]) -> RecordSccpMessage {
    RecordSccpMessage {
        network: SccpNetworkV1::EthereumMainnet,
        expected_revision: 1,
        amount: Numeric::new(amount_xor, 0),
        recipient: recipient.to_vec(),
    }
}

/// Return the sender of the Ethereum revision 1 outbound record with `nonce`, if recorded.
pub fn outbound_sender(
    world: &(impl crate::state::WorldReadOnly + ?Sized),
    nonce: u64,
) -> Option<AccountId> {
    use super::store;

    let message_id =
        store::outbound_by_nonce::get(world, &(SccpNetworkV1::EthereumMainnet, 1, nonce))?;
    store::outbound_messages::get(world, message_id).map(|record| record.sender.clone())
}

/// One XOR in Taira units (`specs/sccp.md` §0).
pub const ONE_XOR: u128 = 1_000_000_000;

/// Return a state in which `holder` owns the Taira XOR definition and holds `balance` Taira
/// units of XOR.
pub fn funded_xor_state(holder: &AccountId, balance: u128) -> State {
    funded_xor_state_with_network(holder, balance, None)
}

/// Fund the sender on an explicitly selected fixture genesis when replaying shared SCCP vectors.
pub fn funded_xor_state_with_network(
    holder: &AccountId,
    balance: u128,
    network: Option<NetworkId>,
) -> State {
    use iroha_data_model::{
        Registrable,
        account::Account,
        asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetId},
        sccp::escrow::sccp_taira_xor_asset_definition_id,
    };
    let xor = sccp_taira_xor_asset_definition_id();
    let definition = AssetDefinition::numeric(
        xor.clone(),
        "XOR".to_owned(),
        AssetBalancePolicy::Global,
        None,
    )
    .build(holder);
    let world = World::with_assets(
        [],
        [Account::new(holder.clone()).build(holder)],
        [definition],
        [Asset::new(
            AssetId::of(xor, holder.clone()),
            super::escrow::unit_quantity(balance).expect("quantity"),
        )],
        [],
    );
    let kura = Kura::blank_kura_for_testing();
    let queries = LiveQueryStore::start_test();
    let state = match network {
        Some(network) => State::new_with_chain_and_network_id_for_testing(
            world,
            kura,
            queries,
            "fc56984b-2be7-431d-840e-21514d1883f0".into(),
            network,
        ),
        None => State::new_for_testing(world, kura, queries),
    };
    let policy = iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(
        Algorithm::ALL.to_vec(),
    )
    .unwrap();
    let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        policy.into_parameter().unwrap(),
        state.world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    state
}

/// Register the component's protocol escrows inside its initial genesis transaction.
pub(crate) fn create_empty_routes(stx: &mut crate::state::StateTransaction<'_, '_>) {
    super::store::parameters::set(stx, Some(SccpParametersV1::taira_default()));
    super::escrow::create_escrows_for(stx, &super::escrow::TESTNETS_FOUNDATION_ROUTES)
        .expect("register all component fixture escrows");
}

/// Register protocol accounts at genesis for tests that add revisions in later blocks.
/// Publish only the World overlay, without synthesizing certified history.
pub(super) fn initialize_route_escrows(state: &State) {
    let mut genesis = state.block(header(1));
    let mut stx = genesis.transaction();
    create_empty_routes(&mut stx);
    stx.apply();
    genesis
        .commit_world_overlay_for_testing()
        .expect("publish genesis escrow accounts and empty routes");
}

/// Fund a component fixture and register its empty routes at genesis before later work.
pub(crate) fn funded_route_state(holder: &AccountId, balance: u128) -> State {
    let state = funded_xor_state(holder, balance);
    initialize_route_escrows(&state);
    state
}

/// Add revision `revision` of `network` with `activation` and the cap `max_wrapped_supply`.
/// At genesis this can also initialize the routes. At later heights, first call
/// [`initialize_route_escrows`]. `RegisterRoute` enactment is fail-closed.
pub fn install_value_route(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    revision: u32,
    activation: iroha_data_model::sccp::registry::SccpRouteActivationV1,
    max_wrapped_supply: u128,
) {
    use super::store;
    if store::parameters::get(&*stx.world).is_none() {
        create_empty_routes(stx);
    }
    let mut route = store::routes::get(&*stx.world, &network)
        .cloned()
        .expect("route");
    let mut record = SccpRouteRevisionV1::staged(
        revision,
        SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: address(0xc0),
            runtime_code_hash: word(0x34),
        }),
        iroha_data_model::sccp::deployment::SccpCommitteePinV1 {
            generation: 1,
            committee_root: [0x44; 32],
            start_height: 1,
            until_ms: 1_801_209_600_000,
        },
        max_wrapped_supply,
        2,
    );
    record.activation = activation;
    route.revisions.insert(revision, record);
    store::routes::insert(stx, network, route).expect("route");
}

/// Return the XOR balance of `account` in Taira units.
pub fn xor_balance(
    world: &(impl crate::state::WorldReadOnly + ?Sized),
    account: &AccountId,
) -> u128 {
    route_balance(world, SccpNetworkV1::EthereumMainnet, account)
}

/// Return the balance of `account` in Taira units of the asset `network`'s route carries.
pub fn route_balance(
    world: &(impl crate::state::WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
    account: &AccountId,
) -> u128 {
    use iroha_data_model::asset::AssetId;
    use mv::storage::StorageReadOnly;
    world
        .assets()
        .get(&AssetId::of(
            super::escrow::route_asset(network).expect("route"),
            account.clone(),
        ))
        .filter(|quantity| !quantity.as_ref().is_zero())
        .map_or(0, |quantity| {
            iroha_sccp::v1::amount::taira_units(quantity.as_ref().as_numeric())
                .expect("a canonical balance")
        })
}

/// Assert the escrow invariants of every route (`specs/sccp.md` §4.15):
/// `balance(escrow(route)) = Σ_r liability(r) + stranded(route)` and
/// `liability(r) ≤ max_wrapped_supply(r)`; `context` names the failing step.
pub fn assert_escrow_invariant(world: &(impl crate::state::WorldReadOnly + ?Sized), context: &str) {
    for (network, route) in super::store::routes::iter(world) {
        let liability: u128 = route
            .revisions
            .values()
            .map(|revision| {
                assert!(
                    revision.liability <= revision.max_wrapped_supply,
                    "{context}: {network:?} revision {} liability {} exceeds its cap {}",
                    revision.revision,
                    revision.liability,
                    revision.max_wrapped_supply
                );
                revision.liability
            })
            .sum();
        assert_eq!(
            route_balance(world, *network, &route.escrow),
            liability + route.stranded,
            "{context}: {network:?} escrow balance != Σ liability {liability} + stranded {}",
            route.stranded
        );
    }
}

/// Structurally valid current fast-pause DTO; it does not establish panel authority.
pub fn sample_fast_pause(seed: u8) -> iroha_data_model::sccp::fast_pause::SccpFastPauseV1 {
    use iroha_data_model::sccp::fast_pause::{SccpFastPauseV1, SccpPassPositionV1};
    SccpFastPauseV1 {
        certificate_id: [seed; 32],
        effect_hash: [seed.wrapping_add(1); 32],
        panel_id: [seed.wrapping_add(2); 32],
        enacted_at: SccpPassPositionV1 {
            height: u64::from(seed),
            position: 0,
        },
        enacted_at_ms: u64::from(seed) * 1_000,
        until_ms: u64::from(seed) * 1_000 + 10_000,
        taira: true,
        revisions: vec![1, 3],
    }
}

/// Structurally valid nine-seat panel DTO, solely for codec/custody State fixtures.
pub fn sample_pause_panel(seed: u8) -> iroha_data_model::sccp::fast_pause::SccpPausePanelV1 {
    use iroha_crypto::{Algorithm, KeyPair};
    let drawn: Vec<_> = (1..=27)
        .map(|member| {
            AccountId::new(
                KeyPair::try_from_seed(vec![member; 32], Algorithm::Ed25519)
                    .unwrap()
                    .public_key()
                    .clone(),
            )
        })
        .collect();
    let accepted = [drawn[0].clone(), drawn[18].clone()].into_iter().collect();
    iroha_data_model::sccp::fast_pause::SccpPausePanelV1 {
        panel_seq: u64::from(seed),
        pulse_id: [seed; 32],
        seated_height: u64::from(seed),
        seated_at_ms: u64::from(seed) * 1_000,
        accept_until_ms: u64::from(seed) * 1_000 + 1_000,
        term_ends_at_ms: u64::from(seed) * 1_000 + 5_000,
        drawn,
        accepted,
        primary_id: [seed.wrapping_add(2); 32],
        backup_id: [seed.wrapping_add(3); 32],
    }
}

/// Structurally valid unready round with a real account graph, not an approved certificate.
pub fn sample_fast_pause_round(
    seed: u8,
) -> iroha_data_model::sccp::fast_pause::SccpFastPauseRoundV1 {
    let panel = sample_pause_panel(seed);
    iroha_data_model::sccp::fast_pause::SccpFastPauseRoundV1 {
        panel_id: panel.primary_id,
        panel_seq: panel.panel_seq,
        head: u64::from(seed),
        opened_at_ms: panel.seated_at_ms,
        closes_at_ms: panel.seated_at_ms + 1_000,
        endorsers: [(
            panel.drawn[0].clone(),
            iroha_data_model::sccp::fast_pause::SccpFastPauseEndorsementV1 {
                incident_digest: [seed; 32],
                recorded_at_height: u64::from(seed),
            },
        )]
        .into_iter()
        .collect(),
        certify_due: false,
    }
}

/// Install an originally funded pause as an effect-consumer fixture precondition.
/// This grants no panel/enactment authority and does not qualify the unfinished producer.
pub fn install_consumer_fast_pause(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    taira: bool,
    revisions: Vec<u32>,
    until_ms: u64,
) {
    let mut pause = sample_fast_pause(1);
    pause.enacted_at_ms = 1;
    pause.until_ms = until_ms;
    pause.taira = taira;
    pause.revisions = revisions;
    let budget = crate::state::StateReadOnly::execution_budget(stx);
    let pause = super::pause_record::RetainedSccpFastPause::admit(&pause, &budget)
        .expect("original fixture pause custody");
    super::store::fast_pauses::insert(stx, network, pause).expect("fixture pause State");
}

/// A canonical four-member generation with independently selected generation and height.
pub fn sample_generation_at(generation: u64, start_height: u64) -> SccpCommitteeGenerationV1 {
    let mut keys = (1..=4)
        .map(|seed| {
            let pair =
                KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal).expect("BLS fixture");
            pair.public_key()
                .try_to_bytes()
                .expect("public bytes")
                .1
                .try_into()
                .expect("48-byte key")
        })
        .collect::<Vec<[u8; 48]>>();
    keys.sort_unstable();
    let params = SccpParametersV1::taira_default();
    let start_timestamp_ms = start_height.saturating_mul(4_000);
    SccpCommitteeGenerationV1 {
        generation,
        committee_root: iroha_data_model::sumeragi_finality::certified_result::committee_root(
            &keys,
        )
        .expect("root"),
        keys,
        members: vec![None; 4],
        cause: if generation == 1 {
            SccpGenerationCauseV1::Genesis
        } else {
            SccpGenerationCauseV1::Heartbeat
        },
        start_height,
        start_timestamp_ms,
        start_lc: start_timestamp_ms,
        validity_ms: params.committee_validity_ms,
        deadline_ms: start_timestamp_ms.saturating_add(params.committee_validity_ms),
        grace_ms: params.forgery_evidence_grace_ms,
        progress_cap_ms: params.destination_progress_cap_ms,
        liable_until_lc: start_timestamp_ms
            .saturating_add(params.committee_validity_ms)
            .saturating_add(params.forgery_evidence_grace_ms),
        dest_cleared_lc: None,
        end: None,
    }
}

/// The immutable deployment pin corresponding to this exact generation.
pub fn sample_pin(generation: &SccpCommitteeGenerationV1) -> SccpCommitteePinV1 {
    SccpCommitteePinV1 {
        generation: generation.generation,
        committee_root: generation.committee_root,
        start_height: generation.start_height,
        until_ms: generation.deadline_ms,
    }
}

/// One exact original anchor fixture.
pub fn sample_anchor(seed: u8) -> SccpAnchorV1 {
    SccpAnchorV1 {
        core_hash: word(seed),
        result: word(seed.wrapping_add(1)),
    }
}

/// Admit a fixture generation through the executing original pool and typed map writer.
pub fn install_generation(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    key: u64,
    source: &SccpCommitteeGenerationV1,
) -> Result<Option<super::generation_record::RetainedSccpGeneration>, super::Error> {
    let budget = crate::state::StateReadOnly::execution_budget(stx);
    let record = super::generation_record::RetainedSccpGeneration::admit(source, &budget)
        .expect("fixture generation admission");
    super::store::committee_generations::insert(stx, key, record)
}

/// Decode predicate DATA with its own real retained custody, including malformed controls.
/// This helper grants neither a State source nor finality authority.
pub fn retained_generation_fixture(
    source: &SccpCommitteeGenerationV1,
) -> super::generation_record::RetainedSccpGeneration {
    use norito::codec::Encode as _;
    super::generation_record::RetainedSccpGeneration::decode_snapshot_hex_for_fixture(
        &hex::encode(source.encode()),
        &iroha_allocation::AllocationBudget::new(128 << 20),
    )
    .expect("fixture generation custody")
}

/// Copy an immutable retained record to mutable test DATA, preserving lifecycle scalars.
pub fn generation_fixture_data(
    source: &super::generation_record::RetainedSccpGeneration,
) -> SccpCommitteeGenerationV1 {
    let mut data = (**source).clone();
    data.end = source.end;
    data.dest_cleared_lc = source.dest_cleared_lc;
    data
}

/// Seed authenticated-state-shaped exposure inputs for component checking.
/// The synthetic head is only for eligibility. No source proof verifies against it.
pub fn install_exposure_fixture(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    network: SccpNetworkV1,
) {
    install_exposure_with_bond(stx, network, 10_000_000 * ONE_XOR, 1_000);
}

/// Install the fixture committee with an explicit self-bond and slash rate for boundary vectors.
pub fn install_exposure_with_bond(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    bond: u128,
    max_slash_bps: u16,
) {
    use super::store;
    use iroha_crypto::PublicKey;
    use iroha_data_model::{
        nexus::{PublicLaneStakeShare, PublicLaneValidatorRecord, PublicLaneValidatorStatus},
        sccp::generation::SccpGenerationMemberV1,
    };
    use iroha_model_base::{peer::PeerId, topology::LaneId};
    let mut policy = crate::sumeragi::test_chain::staking_fixture_policy(
        iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id(),
    );
    policy.max_slash_bps = max_slash_bps;
    stx.world
        .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
            policy.into_custom_parameter().unwrap(),
        ))
        .unwrap();
    let amount = super::escrow::unit_quantity(bond).expect("fixture self-bond");
    let mut generation = sample_generation_at(1, 1);
    generation.members.clear();
    for index in 0..generation.keys.len() {
        let validator = authority(u8::try_from(index + 50).unwrap());
        generation.members.push(Some(SccpGenerationMemberV1 {
            lane_id: LaneId::SINGLE,
            validator: validator.clone(),
            activation_height: 1,
        }));
        stx.world.public_lane_validators.insert(
            (LaneId::SINGLE, validator.clone()),
            PublicLaneValidatorRecord {
                lane_id: LaneId::SINGLE,
                validator: validator.clone(),
                peer_id: PeerId::new(
                    PublicKey::from_bytes(Algorithm::BlsNormal, &generation.keys[index]).unwrap(),
                ),
                stake_account: validator.clone(),
                total_stake: amount.clone(),
                self_stake: amount.clone(),
                metadata: iroha_model_base::metadata::Metadata::default(),
                status: PublicLaneValidatorStatus::Active,
                activation_height: 1,
                election_exit_height: None,
                deactivation_height: None,
            },
        );
        stx.world.public_lane_stake_shares.insert(
            (LaneId::SINGLE, validator.clone(), validator.clone()),
            PublicLaneStakeShare {
                lane_id: LaneId::SINGLE,
                validator: validator.clone(),
                staker: validator,
                lots: [(1, amount.clone())].into(),
                bonded: amount.clone(),
                pending_unbonds: std::collections::BTreeMap::default(),
                metadata: iroha_model_base::metadata::Metadata::default(),
            },
        );
    }

    install_generation(stx, 1, &generation).expect("backed generation");
    store::committee_current::set(stx, 1);
    let chain = network.source_chain();
    store::light_clients::insert(stx, chain, exposure_client(chain)).expect("fixture client");
}

/// ML-DSA-65 voters in descending order. Seated on ascending BLS keys, a rule that confuses the
/// order of the voters with the order of their keys names the wrong seat.
pub fn ml_dsa_voters(count: usize) -> Vec<PeerId> {
    let mut voters = (0xA0_u8..)
        .take(count)
        .map(|seed| {
            let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa);
            PeerId::new(pair.public_key().clone())
        })
        .collect::<Vec<_>>();
    voters.sort_unstable_by(|left, right| right.cmp(left));
    voters
}

/// Commit the genesis seats that bind each of `voters` to the BLS key at its place in `keys`.
pub fn install_seats(stx: &mut StateTransaction<'_, '_>, voters: &[PeerId], keys: &[[u8; 48]]) {
    use iroha_data_model::parameter::{
        Parameter,
        sccp_outbound_seats::{SccpOutboundSeatV1, custom_parameter},
    };
    assert_eq!(voters.len(), keys.len());
    let rows = voters
        .iter()
        .zip(keys)
        .map(|(voter, key)| SccpOutboundSeatV1 {
            validator: voter.clone(),
            key: *key,
            // Admission checks the proof; the committed seats are read without it.
            proof_of_possession: [0; 96],
        });
    let parameter = custom_parameter(rows.collect()).expect("canonical fixture seats");
    stx.world
        .set_parameter_for_testing(Parameter::Custom(parameter))
        .expect("fixture seats");
}

/// Original signed genesis context of four BLS voters.
pub fn original_genesis_context() -> iroha_data_model::sumeragi::epoch::ValidatorEpochContextV1 {
    use iroha_data_model::{
        parameter::system::SumeragiConsensusMode,
        sumeragi_finality::{authenticated_genesis, test_fixtures::NativeFinalityFixture},
    };
    let fixture = NativeFinalityFixture::start_with_mode(
        "sccp-init-original-context",
        SumeragiConsensusMode::Npos,
    );
    authenticated_genesis(fixture.genesis())
        .expect("signed genesis")
        .into_parts()
        .0
}

/// [`original_genesis_context`] founded by four ML-DSA-65 voters instead.
pub fn ml_dsa_genesis_context() -> iroha_data_model::sumeragi::epoch::ValidatorEpochContextV1 {
    use iroha_data_model::sumeragi::epoch::{
        ValidatorCommitteeMemberV1, ValidatorEpochAuthorizationV1,
    };
    let mut context = original_genesis_context();
    context.committee = (0xC0_u8..)
        .take(context.committee.len())
        .map(|seed| {
            let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa);
            ValidatorCommitteeMemberV1 {
                validator: PeerId::new(pair.public_key().clone()),
                proof_of_possession: iroha_crypto::consensus_pop_prove(pair.private_key())
                    .expect("fixture voter"),
            }
        })
        .collect();
    context
        .committee
        .sort_by(|left, right| left.validator.cmp(&right.validator));
    context.authorization = ValidatorEpochAuthorizationV1::genesis(
        &context.generation(),
        context.authorization.last_height,
    )
    .expect("fixture authorization");
    context.validate().expect("ML-DSA-65 genesis context");
    context
}

/// Synthetic freshness input only. No source proof verifies against this head.
pub fn exposure_client(network: SccpNetworkV1) -> SccpLightClientV1 {
    let seed = 1u8;
    let height = 1u64;
    SccpLightClientV1 {
        params: SccpLightClientParamsV1::defaults_for(network).expect("external network"),
        head: SccpLcHeadV1 {
            latest_set_id: u64::from(seed),
            latest_finalized: SccpLcPointV1 {
                source_height: height,
                block_hash: word(seed),
                source_time_ms: height * 12_000,
            },
            last_progress_taira_ms: height * 4_000,
        },
        frozen: None,
        state_hash: word(seed),
    }
}
