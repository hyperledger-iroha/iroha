//! Bind a finalized destination rotation to the original native handoff (§4.10).
//! Inclusion proves installation only. It grants no authority to release a forgery hold.

use super::{
    Error, anchors::lookup_anchor, eligibility::TransactionParent, forgery, light_clients,
    original_read::OriginalRead, risk, store,
};
use crate::state::{StateReadOnly, StateTransaction};
use iroha_data_model::{
    isi::sccp::ProveSccpRotationV1,
    sccp::{
        deployment::{SccpCommitteePinV1, SccpDeploymentV1},
        generation::SccpAnchorV1,
        registry::SccpRouteActivationV1,
    },
};
use iroha_sccp::{
    light_client::proof::SccpNormalizedEventV1,
    v1::{
        evidence::anchor_chunk_position,
        finality::{SccpFinalityHeaderV1, outer_result, rotation_advances, rotation_cause},
    },
};

fn refuse(reason: &'static str) -> Error {
    Error::InvariantViolation(reason.into())
}

/// A certified result commits to X and its body digest. Use the original parent,
/// open chunk or a retained root. A newly signed replacement X proves nothing here.
fn original_handoff(
    stx: &StateTransaction<'_, '_>,
    proof: &ProveSccpRotationV1,
) -> Result<SccpFinalityHeaderV1, Error> {
    let x = SccpFinalityHeaderV1::parse(&proof.header)
        .map_err(|_| refuse("invalid SCCP rotation header"))?;
    let (parent, _) = forgery::original_source(stx)
        .map_err(|_| refuse("SCCP rotation needs the authenticated global parent"))?;
    if parent.height().checked_add(1) != Some(stx.block_height())
        || stx._curr_block.prev_block_hash() != Some(parent.iroha_hash())
        || x.network_id() != *stx.network_id().as_bytes()
        || !x.is_rotation()
    {
        return Err(refuse(
            "SCCP rotation does not belong to the original chain",
        ));
    }
    let original = TransactionParent(&stx.world);
    let (chunk, _) =
        anchor_chunk_position(x.height()).ok_or_else(|| refuse("invalid SCCP handoff height"))?;
    let offered = proof.anchor.as_ref().map(|w| SccpAnchorV1 {
        core_hash: w.core_hash,
        result: w.result,
    });
    let anchor = lookup_anchor(
        parent.height(),
        SccpAnchorV1 {
            core_hash: parent.core_hash().0,
            result: parent.result().0,
        },
        original.anchor_open(),
        x.height(),
        original.anchor_chunk(chunk),
        offered
            .as_ref()
            .zip(proof.anchor.as_ref())
            .map(|(a, w)| (a, &w.path)),
    )
    .map_err(|_| refuse("SCCP handoff anchor is absent, expired or invalid"))?;
    check_result(&x, &proof.result_body, &anchor)?;
    let successor = x
        .generation()
        .checked_add(1)
        .filter(|id| *id <= original.committee_current())
        .and_then(|id| original.generation(id))
        .ok_or_else(|| refuse("SCCP rotation successor is not retained"))?;
    if Some(successor.generation) != x.generation().checked_add(1)
        || Some(successor.start_height) != x.height().checked_add(1)
        || successor.committee_root != x.next_committee_root()
        || successor.validity_ms != x.validity_ms()
        || successor.start_timestamp_ms != x.timestamp_ms()
        || successor.cause != rotation_cause(x.committee_root(), x.next_committee_root())
        || !successor.is_well_formed()
    {
        return Err(refuse("SCCP rotation differs from its original successor"));
    }
    Ok(x)
}

fn check_result(
    x: &SccpFinalityHeaderV1,
    body: &[u8; 32],
    anchor: &SccpAnchorV1,
) -> Result<(), Error> {
    if !x.is_active() || !x.is_rotation() || outer_result(x, body).0 != anchor.result {
        return Err(refuse("SCCP handoff is not the original certified result"));
    }
    Ok(())
}

/// The source verifier has bound the adjacent checkpoint and rotation to the same
/// emitter and transaction. Recompute the exact destination deadline, including skew.
fn bind_installation<T>(
    deployment: &SccpDeploymentV1,
    x: &SccpFinalityHeaderV1,
    previous: &SccpCommitteePinV1,
    event: &SccpNormalizedEventV1<T>,
) -> Result<SccpCommitteePinV1, Error> {
    event
        .rotation_installation(deployment, x, previous)
        .ok_or_else(|| refuse("SCCP rotation does not match the installing handoff"))
}

pub(super) fn execute(
    proof: &ProveSccpRotationV1,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    risk::require_rotation_selected(stx)?;
    let key = (proof.network, proof.revision);
    let revision = store::routes::get(&*stx.world, &proof.network)
        .and_then(|route| route.revisions.get(&proof.revision))
        // A hold can predate first activation. Installation evidence must remain
        // admissible while new exposure is refused, including on a staged route.
        .filter(|r| !r.destination_frozen && r.activation != SccpRouteActivationV1::Retired)
        .ok_or_else(|| {
            refuse("SCCP rotation requires a registered, non-retired, unfrozen deployment")
        })?;
    let deployment = revision.deployment;
    let mut row = risk::get(&*stx.world, key);
    let client_revision = light_clients::progress_revision(stx, proof.network)
        .ok_or_else(|| refuse("SCCP rotation needs the current unfrozen light-client verifier"))?;
    // A replaced verifier cannot vouch for its predecessor's observations.
    // Reprove under the current client without ever lowering the reviewed floor.
    let previous = row
        .proven_rotation
        .filter(|_| row.rotation_client_revision == client_revision)
        .unwrap_or(revision.initial_committee);
    let x = original_handoff(stx, proof)?;
    if !rotation_advances(&x, &previous, revision.forgery_floor) {
        return Err(refuse("SCCP deployment progress cannot repeat or regress"));
    }
    let verified = light_clients::verify_source_proof(stx, proof.network, &proof.proof)?;
    let pin = bind_installation(&deployment, &x, &previous, &verified.event)?;
    row.rotation_client_revision = client_revision;
    row.proven_rotation = Some(pin);
    risk::put(stx, key, row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::{
        bridge::SccpNetworkV1,
        sccp::{
            generation::SccpGenerationCauseV1, governance::SccpGovernanceSubjectV1,
            inbound::SccpSourceLocatorV1,
        },
    };
    use iroha_sccp::{
        light_client::proof::SccpSourceEmitterV1,
        v1::finality::{FLAG_ACTIVE, FLAG_ROTATION, SccpFinalityHeaderFieldsV1, checkpoint_id},
    };

    #[test]
    fn installation_requires_both_original_result_and_exact_deployment_event() {
        let route = super::super::test_support::sample_route(SccpNetworkV1::BscMainnet);
        let emitter = &route.revisions[&1].deployment;
        let fields = SccpFinalityHeaderFieldsV1 {
            network_id: [9; 32],
            height: 2,
            timestamp_ms: 5_000,
            generation: 1,
            committee_root: [0x44; 32],
            next_committee_root: [0x55; 32],
            validity_ms: 1_209_600_000,
            flags: FLAG_ACTIVE | FLAG_ROTATION,
            ..SccpFinalityHeaderFieldsV1::default()
        };
        let x = SccpFinalityHeaderV1::from_fields(&fields).unwrap();
        let body = [8; 32];
        let anchor = SccpAnchorV1 {
            core_hash: [7; 32],
            result: outer_result(&x, &body).0,
        };
        check_result(&x, &body, &anchor).unwrap();
        assert!(check_result(&x, &[4; 32], &anchor).is_err());
        let mut other = fields;
        other.timestamp_ms += 1;
        let different = SccpFinalityHeaderV1::from_fields(&other).unwrap();
        assert!(check_result(&different, &body, &anchor).is_err());
        let rotation = SccpNormalizedEventV1::<()>::Rotation {
            emitter: SccpSourceEmitterV1::Evm([0x33; 20]),
            generation: 2,
            committee_root: [0x55; 32],
            start_height: 3,
            checkpoint_id: checkpoint_id(x.as_bytes()),
            source_time_ms: 4_000,
            until_ms: 4_000 + x.validity_ms(),
            locator: SccpSourceLocatorV1 {
                source_height: 10,
                block_hash: [2; 32],
                index_in_block: 1,
            },
        };
        let mut previous = route.revisions[&1].initial_committee;
        previous.until_ms = 3_999;
        assert!(bind_installation(emitter, &x, &previous, &rotation).is_err());
        previous.until_ms = 4_000;
        assert_eq!(
            bind_installation(emitter, &x, &previous, &rotation)
                .unwrap()
                .generation,
            2
        );
        for change in 0..7 {
            let mut event = rotation.clone();
            let SccpNormalizedEventV1::Rotation {
                emitter,
                generation,
                committee_root,
                start_height,
                until_ms,
                checkpoint_id,
                source_time_ms,
                ..
            } = &mut event
            else {
                unreachable!()
            };
            match change {
                0 => *emitter = SccpSourceEmitterV1::Evm([0x34; 20]),
                1 => *generation += 1,
                2 => committee_root[0] ^= 1,
                3 => *start_height += 1,
                4 => *until_ms += 1,
                5 => checkpoint_id[0] ^= 1,
                _ => {
                    *source_time_ms = u64::MAX;
                    *until_ms = 5_000 + x.validity_ms();
                }
            }
            assert!(
                bind_installation(&route.revisions[&1].deployment, &x, &previous, &event).is_err()
            );
        }
    }

    #[test]
    fn signed_heartbeat_and_finalized_bsc_receipt_prove_installation_once_without_releasing() {
        let now = iroha_sccp::test_support::bsc::SyntheticParliaChainV1::time_ms(5_400) + 2_000;
        prove_installation(SccpNetworkV1::BscMainnet, now);
    }

    #[test]
    fn signed_heartbeat_and_beacon_finality_prove_installation_once_without_releasing() {
        for network in [
            SccpNetworkV1::EthereumMainnet,
            SccpNetworkV1::EthereumSepolia,
        ] {
            let (chain, start) = beacon(network);
            prove_installation(network, chain.slot_unix_ms(start + 300));
        }
    }

    #[test]
    fn signed_heartbeat_and_ton_shard_transaction_prove_installation_once_without_releasing() {
        for network in [
            SccpNetworkV1::TonMainnet,
            SccpNetworkV1::TonTestnet,
            // The proof is the shared chain's, the deployment and the row are the route's.
            SccpNetworkV1::TonTestnetKusd,
        ] {
            prove_installation(network, u64::from(TON_START + 2_000) * 1_000);
        }
    }

    #[test]
    fn signed_heartbeat_and_solana_witness_prove_installation_once_without_releasing() {
        prove_installation(SccpNetworkV1::SolanaTestnet, SOLANA_START_MS + 60_000);
    }

    /// A slot of testnet epoch 1130 and the time of its block.
    const SOLANA_SLOT: u64 = 482_639_825;
    const SOLANA_START_MS: u64 = 1_798_700_000_000;

    // The native TON validator fixture epoch.
    const TON_START: u32 = 1_790_000_000;

    /// The synthetic beacon chain of `network` and the first slot of one of its periods. The
    /// period of Sepolia lies after its Gloas upgrade.
    fn beacon(
        network: SccpNetworkV1,
    ) -> (
        iroha_sccp::test_support::ethereum::SyntheticBeaconChainV1,
        u64,
    ) {
        use iroha_sccp::test_support::ethereum::SyntheticBeaconChainV1;
        match network {
            SccpNetworkV1::EthereumMainnet => (SyntheticBeaconChainV1::mainnet(), 1_868 * 8_192),
            SccpNetworkV1::EthereumSepolia => (SyntheticBeaconChainV1::sepolia(), 1_452 * 8_192),
            _ => unreachable!("not an Ethereum network"),
        }
    }

    /// A cached installation supplies only the checkpoint and rotation, with no second
    /// publication of the certificate used by the earlier inline call.
    fn installation_evidence(
        deployment: SccpDeploymentV1,
        network: SccpNetworkV1,
        pin: SccpCommitteePinV1,
        id: [u8; 32],
    ) -> (
        iroha_data_model::sccp::light_client::SccpLcBootstrapV1,
        iroha_data_model::sccp::inbound::SccpSourceProofBytesV1,
    ) {
        use iroha_sccp::{
            light_client::{
                bsc::{BscProofAnchorV1, BscSourceProofV1},
                ethereum::{
                    EthereumAncestryV1, EthereumEventSelectorV1, EthereumLogRefV1,
                    EthereumProofAnchorV1, EthereumSourceProofV1,
                },
                proof::SccpSourceProofV1,
            },
            test_support::{
                bsc::SyntheticParliaChainV1,
                ethereum::{
                    SyntheticBlockFieldsV1, execution_header_rlp, receipt_root_and_proof,
                    rotation_logs, successful_receipt,
                },
                solana::SyntheticSolanaClusterV1,
                ton::{SyntheticTonChainV1, SyntheticTonEventV1},
            },
        };
        let emitter = match deployment {
            SccpDeploymentV1::Solana(solana) => {
                let cluster = SyntheticSolanaClusterV1::new(&[40, 30, 20, 10]);
                let now = SOLANA_START_MS + 30_000;
                let words = |values: &[u64]| -> Vec<u8> {
                    values
                        .iter()
                        .flat_map(|value| value.to_be_bytes())
                        .collect()
                };
                let event = [
                    &[4][..],
                    &words(&[pin.start_height - 1]),
                    &id,
                    &words(&[pin.generation]),
                    &pin.committee_root,
                    &words(&[pin.start_height, pin.until_ms, now]),
                ]
                .concat();
                let witness = cluster.witness(solana.bridge, event);
                let proof = cluster.event_proof(SOLANA_SLOT + 9, now, &witness);
                return (
                    cluster.bootstrap(SOLANA_SLOT, SOLANA_START_MS).0,
                    SccpSourceProofV1::SolanaTestnet(proof).to_bytes().unwrap(),
                );
            }
            SccpDeploymentV1::Ton(ton) => {
                let chain = match network.source_chain() {
                    SccpNetworkV1::TonMainnet => SyntheticTonChainV1::new([0x54; 32]),
                    SccpNetworkV1::TonTestnet => SyntheticTonChainV1::testnet([0x54; 32]),
                    _ => unreachable!(),
                };
                let event = SyntheticTonEventV1::Rotation {
                    generation: pin.generation,
                    committee_root: pin.committee_root,
                    start_height: pin.start_height,
                    until_ms: pin.until_ms,
                    now: TON_START + 3,
                    checkpoint: Some((ton.master_account, pin.start_height - 1, id)),
                };
                return (
                    chain.bootstrap(100, 0, TON_START, TON_START + 65_536),
                    chain.signed_event_proof(ton.master_account, event, TON_START + 500),
                );
            }
            SccpDeploymentV1::Evm(evm) => evm.address,
        };
        let logs = rotation_logs(emitter, &pin, id);
        let (receipts_root, receipt_proof) = receipt_root_and_proof(&[successful_receipt(logs)], 0);
        let event = EthereumEventSelectorV1::Rotation(EthereumLogRefV1 { log_index: 1 });
        let (bootstrap, proof) = match network {
            SccpNetworkV1::EthereumMainnet | SccpNetworkV1::EthereumSepolia => {
                let (chain, start) = beacon(network);
                let slot = start + 64;
                let bootstrap =
                    chain.bootstrap_with_execution(slot, &chain.synthetic_execution(slot));
                // The synthetic update finalizes the block 64 slots before attestation,
                // with its signature in the next slot.
                let event_slot = start + 135;
                let execution = chain.synthetic_execution(event_slot);
                let event_header = execution_header_rlp(&SyntheticBlockFieldsV1 {
                    parent_hash: [0x11; 32],
                    number: execution.number,
                    state_root: execution.state_root,
                    receipts_root,
                    timestamp: execution.timestamp,
                });
                let update = chain
                    .finality_update_for(chain.register_header(&event_header), event_slot + 65);
                let proof = EthereumSourceProofV1 {
                    anchor: EthereumProofAnchorV1::FinalityUpdate(Box::new(update)),
                    ancestry: EthereumAncestryV1::SameBlock,
                    event_header,
                    transaction_index: 0,
                    receipt_proof,
                    event,
                };
                (
                    bootstrap,
                    if network == SccpNetworkV1::EthereumSepolia {
                        SccpSourceProofV1::EthereumSepolia(proof)
                    } else {
                        SccpSourceProofV1::Ethereum(proof)
                    },
                )
            }
            SccpNetworkV1::BscMainnet => {
                let chain = SyntheticParliaChainV1::new([37; 32], 21, 16)
                    .with_receipts_root(5_390, receipts_root);
                let step = chain.step(5_390, 5_400, 5_000, None);
                (
                    chain.bootstrap(5),
                    SccpSourceProofV1::Bsc(BscSourceProofV1 {
                        anchor: BscProofAnchorV1::Finality(step.finality),
                        headers: step.headers,
                        transaction_index: 0,
                        receipt_proof,
                        event,
                    }),
                )
            }
            _ => unreachable!(),
        };
        (bootstrap, proof.to_bytes().unwrap())
    }

    fn prove_installation(network: SccpNetworkV1, now: u64) {
        use iroha_data_model::{
            block::BlockHeader,
            sccp::{
                deployment::{SccpEvmDeploymentV1, SccpSolanaDeploymentV1, SccpTonDeploymentV1},
                escrow::sccp_network_escrow_account_id_v1,
                governance::SccpInitializeLightClientActionV1,
                light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
                params::SccpParametersV1,
                registry::{SccpRouteRevisionV1, SccpRouteV1},
            },
        };
        use iroha_sccp::v1::{
            evm_abi::ConstructorArgsV1,
            finality::QcFixedV1,
            solana_bridge::SolanaBridgeArgsV1,
            ton_cell::{TonMinterInitV1, locked_code_refs, minter_account_id},
        };
        use std::num::NonZeroU64;
        let heartbeat = SccpParametersV1::taira_default().committee_heartbeat_ms;
        // Use the signed generation's clock. Leave a full heartbeat of slack
        // before the receipt so genesis timestamp normalization cannot put
        // the handoff after the destination event.
        let mut taira = forgery::tests::recovery_chain(now - 2 * heartbeat);
        let (initial, handed_at) = {
            let view = taira.state().view();
            let first = store::committee_generations::get(view.world(), &1).unwrap();
            (
                SccpCommitteePinV1 {
                    generation: 1,
                    committee_root: first.committee_root,
                    start_height: first.start_height,
                    until_ms: first.deadline_ms,
                },
                first.start_timestamp_ms + heartbeat,
            )
        };
        taira.commit_at(handed_at, vec![]);
        let native = forgery::tests::original(&taira);
        let x = SccpFinalityHeaderV1::parse(&native.header).unwrap();
        assert_eq!(x.timestamp_ms(), handed_at);
        assert!(
            x.is_rotation(),
            "expected heartbeat at {handed_at} for {initial:?}, got {:?}",
            x.fields()
        );
        let pin = SccpCommitteePinV1 {
            generation: x.generation() + 1,
            committee_root: x.next_committee_root(),
            start_height: x.height() + 1,
            until_ms: x.timestamp_ms() + x.validity_ms(),
        };
        // Derive the escrow and emitter exactly as for a staged deployment.
        let escrow = sccp_network_escrow_account_id_v1(&taira.network_id(), network).unwrap();
        let mut route = SccpRouteV1::empty(network, escrow).unwrap();
        let consensus_instance = taira.instance().0;
        let taira_network_id = x.network_id();
        let cap = 1_000_000_000_000;
        let deployment = if network.is_ton() {
            let [minter_code, wallet_code, bucket_code] = locked_code_refs();
            let view = taira.state().view();
            let init = TonMinterInitV1 {
                network,
                taira_network_id,
                consensus_instance,
                route_revision: 1,
                max_supply: cap,
                pin: initial,
                keys: store::committee_generations::get(view.world(), &1)
                    .unwrap()
                    .keys
                    .clone(),
                wallet_code,
                bucket_code,
            };
            SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                master_account: minter_account_id(&init, minter_code).unwrap(),
                minter_code,
                wallet_code,
                bucket_code,
            })
        } else if network.is_solana() {
            let args = SolanaBridgeArgsV1 {
                taira_network_id,
                consensus_instance,
                network,
                route_revision: 1,
                max_wrapped_supply: u64::try_from(cap).unwrap(),
                pin: initial,
            };
            let program = [0x91; 32]; // The synthetic cluster's program.
            SccpDeploymentV1::Solana(SccpSolanaDeploymentV1 {
                program,
                program_hash: [0x34; 32],
                bridge: args.address(&program).unwrap(),
            })
        } else {
            let address = ConstructorArgsV1 {
                taira_network_id,
                consensus_instance,
                network,
                route_revision: 1,
                max_wrapped_supply: cap,
                pin: initial,
            }
            .address();
            SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
                address,
                // Separate off-chain runtime audit metadata, unused by the receipt proof.
                runtime_code_hash: [0x34; 32],
            })
        };
        route.revisions.insert(
            1,
            SccpRouteRevisionV1::staged(1, deployment, initial, cap, x.height()),
        );
        let id = checkpoint_id(&native.header);
        let (bootstrap, proof) = installation_evidence(deployment, network, pin, id);
        let proof = ProveSccpRotationV1 {
            network,
            revision: 1,
            header: native.header,
            result_body: QcFixedV1::parse(&native.qc).unwrap().result_body,
            anchor: None,
            proof,
        };
        let parent = taira.state().view().native_execution_tip().unwrap();
        let header = BlockHeader::new(
            NonZeroU64::new(parent.height() + 1).unwrap(),
            Some(parent.iroha_hash()),
            None,
            now,
            0,
        );
        // Only committed generation history controls the result. A transaction-local
        // patch cannot turn a degraded resync into an ordinary handoff.
        {
            use crate::smartcontracts::isi::sccp::test_support::{
                generation_fixture_data, install_generation,
            };
            let next = generation_fixture_data(
                store::committee_generations::get(taira.state().view().world(), &pin.generation)
                    .unwrap(),
            );
            taira.setup_world_at(now, |stx| {
                let mut resync = next.clone();
                resync.cause = SccpGenerationCauseV1::Resync;
                install_generation(stx, pin.generation, &resync).unwrap();
            });
            {
                let mut trial = taira.state().block(header);
                let mut stx = trial.transaction();
                install_generation(&mut stx, pin.generation, &next).unwrap();
                let error = original_handoff(&stx, &proof).unwrap_err();
                assert!(error.to_string().contains("original successor"), "{error}");
            }
            taira.setup_world_at(now, |stx| {
                install_generation(stx, pin.generation, &next).unwrap();
            });
        }
        let mut block = taira.state().block(header);
        let mut stx = block.transaction();
        store::routes::insert(&mut stx, network, route).unwrap();
        super::super::test_support::select_first_verifier(&mut stx, network.source_chain());
        light_clients::initialize(
            &mut stx,
            &SccpInitializeLightClientActionV1 {
                network: network.source_chain(),
                expected: SccpLcInitExpectationV1::Absent,
                params: SccpLightClientParamsV1::defaults_for(network.source_chain()).unwrap(),
                bootstrap,
            },
            [0x44; 32],
        )
        .unwrap();
        let subject = SccpGovernanceSubjectV1::LightClient(network.source_chain());
        store::set_governance_revision(&mut stx, subject.clone(), 1);
        stx.apply();
        let mut changed = proof.clone();
        changed.result_body[0] ^= 1;
        assert!(execute(&changed, &mut block.transaction()).is_err());

        // Authenticate a different checkpoint at the right height with the same committee
        // and deadline. It must pass native verification and fail at the handoff binding.
        let mut other_id = id;
        other_id[0] ^= 1;
        let mut other = proof.clone();
        other.proof = installation_evidence(deployment, network, pin, other_id).1;
        let error = execute(&other, &mut block.transaction()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match the installing handoff"),
            "{network:?}: {error}"
        );
        let mut stx = block.transaction();
        assert_eq!(risk::get(&*stx.world, (network, 1)).proven_rotation, None);
        execute(&proof, &mut stx).unwrap();
        assert_eq!(
            risk::get(&*stx.world, (network, 1)).proven_rotation,
            Some(pin)
        );
        assert_eq!(
            store::routes::get(&*stx.world, &network).unwrap().revisions[&1].forgery_floor,
            1
        );
        stx.apply();
        assert!(execute(&proof, &mut block.transaction()).is_err());
        {
            // Enactment has already advanced the client revision. The old profile
            // still verifies source proofs during this block, but may not attest it.
            let mut transition = block.transaction();
            store::set_governance_revision(&mut transition, subject, 2);
            let activation_height = transition.block_height() + 1;
            store::light_client_profiles::insert(
                &mut transition,
                (network.source_chain(), 2),
                iroha_data_model::sccp::light_client::SccpLcProfileActivationV1 {
                    activation_height,
                    profile_hash: [3; 32],
                    proposal_id: [4; 32],
                },
            )
            .unwrap();
            let error = execute(&proof, &mut transition).expect_err("pending profile");
            assert!(error.to_string().contains("current unfrozen"), "{error}");
            let row = risk::get(&*transition.world, (network, 1));
            assert_eq!(row.rotation_client_revision, 1);
            assert_eq!(row.proven_rotation, Some(pin));
        }
        let mut stx = block.transaction();
        store::set_governance_revision(&mut stx, subject, 2);
        // A completed review fixes a lower bound on the installed generation.
        // Replacing the verifier must neither strand that pin nor lower the floor.
        let mut reviewed = store::routes::get(&*stx.world, &network).unwrap().clone();
        reviewed.revisions.get_mut(&1).unwrap().forgery_floor = pin.generation;
        store::routes::insert(&mut stx, network, reviewed).unwrap();
        execute(&proof, &mut stx).expect("a replacement can authenticate the same handoff");
        assert_eq!(
            store::routes::get(&*stx.world, &network).unwrap().revisions[&1].forgery_floor,
            pin.generation
        );
        assert!(execute(&proof, &mut stx).is_err(), "same verifier replay");
        assert_eq!(
            risk::get(&*stx.world, (network, 1)).rotation_client_revision,
            2
        );
    }
}
