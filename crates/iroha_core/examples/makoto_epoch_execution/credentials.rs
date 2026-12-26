//! Capture original pre/post World cuts for signed committee commands.
use super::{Result, snapshot};
use iroha_core::{
    beacon::*,
    state::{World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    consensus::*,
    isi::{RegisterPublicLaneValidator, consensus_keys::*},
    nexus::*,
    parameter::{
        Parameter,
        system::{SumeragiNposParameters, SumeragiParameter},
    },
    prelude::*,
    sumeragi::epoch::InstalledBeaconEpochBindingV1,
};
use iroha_model_base::{domain::DomainId, peer::PeerId, topology::LaneId};
use mv::storage::StorageReadOnly;
use norito::codec::{Encode, encode_adaptive};
use std::{fs, num::NonZeroU64, path::Path};

pub(super) fn capture(dest: &Path) -> Result<()> {
    const EPOCH: u64 = 16;
    let mut keys = (1..=4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| PeerId::new(key.public_key().clone()));
    let owners = (0xD1..=0xD4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519))
        .collect::<Vec<_>>();
    let accounts = owners
        .iter()
        .map(|key| AccountId::new(key.public_key().clone()))
        .collect::<Vec<_>>();
    let policy = SumeragiNposParameters::default();
    let escrow = iroha_config::parameters::defaults::governance::bond_escrow_account_id();
    let monetary = iroha_genesis::default_staking_policy(
        policy.xor_asset_definition_id,
        escrow.clone(),
        escrow,
    );
    let definition = monetary.stake_asset_id.clone();
    let escrow = monetary.stake_escrow_account_id.clone();
    let world = World::with_assets(
        [Domain::new(DomainId::try_new("nexus", "universal").unwrap()).build(&accounts[0])],
        accounts
            .iter()
            .map(|account| Account::new(account.clone()).build(account))
            .chain([Account::new(escrow.clone()).build(&escrow)]),
        [AssetDefinition::new(
            definition.clone(),
            "Staked XOR",
            iroha_primitives::numeric::NumericSpec::fractional(9),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(&accounts[0])],
        accounts.iter().map(|account| {
            Asset::new(
                AssetId::new(definition.clone(), account.clone()),
                Quantity::from(1_000u64),
            )
        }),
        [],
    );
    let mut config = TestChainConfig::new(world, 1_000);
    config.clock_bootstrap_in_genesis = true;
    config.genesis_parameters[0] = Parameter::Custom(
        monetary
            .clone()
            .into_custom_parameter()
            .expect("explicit original staking authority"),
    );
    config.validator_keys = Some(keys.clone());
    config.consensus_mode = iroha_data_model::parameter::system::SumeragiConsensusMode::Npos;
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            NonZeroU64::new(EPOCH).unwrap(),
        )),
        Parameter::Custom(
            SumeragiNposParameters {
                epoch_length_blocks: NonZeroU64::new(EPOCH).unwrap(),
                max_validators: 4,
                evidence_horizon_blocks: EPOCH,
                slashing_delay_blocks: 2,
                ..SumeragiNposParameters::default()
            }
            .into_custom_parameter(),
        ),
    ]);
    for (account, key) in accounts.iter().zip(&keys) {
        let source = AssetId::new(definition.clone(), account.clone());
        let destination = AssetId::new(definition.clone(), escrow.clone());
        config.genesis_instructions.push(
            RegisterPublicLaneValidator::new(
                LaneId::SINGLE,
                account.clone(),
                PeerId::new(key.public_key().clone()),
                account.clone(),
                Quantity::from(1_000u64),
                Default::default(),
                PublicLaneMonetaryPlanV1::genesis_registration(
                    source,
                    destination,
                    Quantity::from(1_000u64),
                ),
            )
            .into(),
        );
    }
    let mut chain = CertifiedTestChain::start(config).unwrap();
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .require_staking_policy()
            .unwrap(),
        &monetary,
        "actual signed genesis retains this fixture's monetary authority",
    );

    struct Beacon {
        session: ValidatedGlobalThresholdBeaconSessionV1,
        signers: Vec<InMemoryGlobalThresholdBeaconPartialSignerV1>,
    }
    fn ceremony(
        chain: &CertifiedTestChain,
        keys: &[KeyPair],
        generation: u64,
        session_id: [u8; 32],
        attempt_id: [u8; 32],
        start: u64,
    ) -> Beacon {
        let roster = keys
            .iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        let setup = GlobalThresholdBeaconDkgSessionV1 {
            version: 1,
            network_id: chain.network_id(),
            session_id,
            attempt_id,
            authority_generation: generation,
            roster_hash: iroha_core::beacon::global_threshold_beacon_roster_hash_v1(&roster),
            committee_size: 4,
            threshold: 2,
            start_height: start,
            commitments_end_height: start + 1,
            deliveries_end_height: start + 2,
            acceptances_end_height: start + 3,
        };
        let (record, _) = complete_beacon_dkg_fixture_for_exact_session_v1(setup, 1);
        let binding = GlobalThresholdBeaconSessionBindingV1 {
            network_id: record.network_id,
            session_id: record.session_id,
            transcript_hash: record.transcript_hash,
            roster_hash: record.roster_hash,
        };
        let session = validate_global_threshold_beacon_session_v1(
            &record,
            &binding,
            &chain.state().ivm_execution_budget(),
        )
        .unwrap();
        let signers = (1..=setup.committee_size)
            .map(|i| {
                let (same, opening) = complete_beacon_dkg_fixture_for_exact_session_v1(setup, i);
                assert_eq!(record, same);
                InMemoryGlobalThresholdBeaconPartialSignerV1::from_components(
                    session.clone(),
                    i,
                    opening,
                )
                .unwrap()
            })
            .collect();
        assert!(session.belongs_to(&chain.state().ivm_execution_budget()));
        Beacon { session, signers }
    }
    fn install(chain: &mut CertifiedTestChain, beacon: &Beacon, keys: &[KeyPair], owner: &KeyPair) {
        let height = chain.height() + 1;
        let roster = keys
            .iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        let record = FinalizedGlobalThresholdBeaconKeySessionRecordV1::new(
            beacon.session.record().clone(),
            &chain.state().ivm_execution_budget(),
        )
        .unwrap();
        let mut certificate = ThresholdKeyLifecycleCertificateV1 {
            version: iroha_core::state::THRESHOLD_KEY_LIFECYCLE_CERTIFICATE_VERSION_V1,
            action: ThresholdKeyLifecycleActionV1::FinalizeGlobalBeaconKey,
            expected_active_session_id: chain
                .state()
                .view()
                .world()
                .active_global_beacon_key_session(),
            effective_height: height,
            network_id: chain.network_id(),
            roster_hash: iroha_core::beacon::global_threshold_beacon_roster_hash_v1(&roster),
            committee_size: 4,
            quorum: 3,
            session_id: record.session.session_id,
            transcript_hash: record.session.transcript_hash,
            public_state: norito::encode_canonical(&record).unwrap(),
            signatures: Vec::new(),
        };
        let preimage =
            iroha_core::state::threshold_key_lifecycle_certificate_preimage_v1(&certificate)
                .unwrap();
        certificate.signatures = keys
            .iter()
            .take(3)
            .enumerate()
            .map(|(index, key)| ThresholdKeyLifecycleSignatureV1 {
                signer_index: u16::try_from(index).expect("fixture value fits u16"),
                signature: iroha_crypto::Signature::try_new(key.private_key(), &preimage).unwrap(),
            })
            .collect();
        iroha_core::state::verify_threshold_key_lifecycle_certificate_v1(
            &certificate,
            &chain.network_id(),
            height,
            &roster,
        )
        .unwrap();
        let signed = chain.sign(
            owner,
            [ApplyThresholdKeyLifecycleCertificateV1 { certificate }.into()],
            height * 1_000,
        );
        assert_eq!(chain.commit_at(height * 1_000, vec![signed]), [true]);
    }
    fn pulse_at(
        chain: &CertifiedTestChain,
        beacon: &Beacon,
    ) -> GlobalThresholdBeaconPulseAggregatorV1 {
        let height = chain.height() + 1;
        let current = chain
            .state()
            .world_view()
            .consensus_schedule()
            .ready(height)
            .unwrap()
            .epoch
            .clone();
        let parent = chain.committed(chain.height());
        let epoch = iroha_core::sumeragi::schedule::core_epoch(&current)
            .unwrap()
            .id;
        GlobalThresholdBeaconPulseAggregatorV1::new(
            beacon.session.clone(),
            height,
            GlobalThresholdBeaconChainAnchorV1 {
                height: chain.height(),
                block_hash: parent.block_hash(),
            },
            GlobalThresholdBeaconPulseContextV1 {
                instance: chain.instance().0,
                epoch: epoch.epoch,
                epoch_context_id: epoch.context.0,
                parent_consensus_hash: parent.core_hash().0,
                parent_result: parent.result().0,
            },
        )
        .unwrap()
    }
    fn advance(chain: &mut CertifiedTestChain, target: u64, beacon: &Beacon) {
        while chain.height() < target {
            let height = chain.height() + 1;
            let current = chain
                .state()
                .view()
                .world()
                .consensus_schedule()
                .ready(height)
                .unwrap()
                .epoch
                .clone();
            let control = if height + 1 == current.authorization.last_height {
                let mut pulse = pulse_at(chain, beacon);
                for signer in beacon.signers.iter().take(2) {
                    pulse
                        .accept_partial(
                            signer
                                .sign_partial(pulse.session(), pulse.payload())
                                .unwrap(),
                        )
                        .unwrap();
                }
                {
                    let mut witness = iroha_sumeragi::types::ControlWitness::empty();
                    norito::core::write_canonical_to_writer(
                        &pulse.finalize().unwrap(),
                        &mut witness,
                    )
                    .unwrap();
                    witness
                }
            } else {
                iroha_sumeragi::types::ControlWitness::empty()
            };
            chain.commit_with_control(Some(height * 1_000), Vec::new(), Signers::Quorum, control);
            assert_eq!(chain.height(), height);
        }
    }
    let bootstrap = ceremony(&chain, &keys, 0, [0x71; 32], [0x71; 32], 1);
    advance(&mut chain, 3, &bootstrap);
    install(&mut chain, &bootstrap, &keys, &owners[0]);
    advance(&mut chain, EPOCH, &bootstrap);
    let preparation = chain
        .state()
        .view()
        .world()
        .validator_committee_transitions()
        .get(&2)
        .unwrap()
        .preparation
        .clone();
    assert_eq!(preparation.selection_height, EPOCH);
    assert_eq!(
        preparation.selection_anchor,
        chain.committed(EPOCH - 1).block_hash()
    );
    assert_eq!(
        preparation.generation().validators,
        keys.iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect::<Vec<_>>()
    );
    let spec = GlobalThresholdBeaconDkgSessionV1 {
        version: 1,
        network_id: chain.network_id(),
        session_id: preparation.beacon_session_id()?,
        attempt_id: preparation.transition_id()?,
        authority_generation: 1,
        roster_hash: global_threshold_beacon_roster_hash_v1(&preparation.generation().validators),
        committee_size: 4,
        threshold: 2,
        start_height: EPOCH + 1,
        commitments_end_height: EPOCH + 2,
        deliveries_end_height: EPOCH + 3,
        acceptances_end_height: EPOCH + 4,
    };
    // The seat observes the frozen attempt before any target session exists.
    for h in EPOCH..=EPOCH + 4 {
        advance(&mut chain, h, &bootstrap);
        let dir = dest.join(format!("height-{h}"));
        snapshot(&chain, &dir)?;
        let view = chain.state().world_view();
        fs::write(
            dir.join("transition.bare"),
            encode_adaptive(view.validator_committee_transitions().get(&2).unwrap()),
        )?;
        assert!(
            view.global_beacon_key_sessions()
                .get(&spec.session_id)
                .is_none()
        );
    }
    let input = dest.join("height-17");
    fs::write(input.join("dkg-session.bare"), encode_adaptive(&spec))?;
    let (h, v) = AdaptiveGlobalThresholdBeaconDkgCryptoV1.derive_generators(&spec)?;
    fs::write(input.join("dkg-bases.bin"), [h, v].concat())?;
    let target = {
        ceremony(
            &chain,
            &keys,
            1,
            spec.session_id,
            spec.attempt_id,
            spec.start_height,
        )
    };
    install(&mut chain, &target, &keys, &owners[0]);

    let id = preparation.transition_id()?;
    let credentials = ValidatorCommitteeCredentialsV1 {
        beacon: InstalledBeaconEpochBindingV1 {
            session_id: target.session.record().session_id,
            transcript_hash: target.session.record().transcript_hash,
        },
    };
    let prepared =
        ValidatorCommitteeOperationV1::PrepareCredentials(PrepareValidatorCommitteeCredentialsV1 {
            transition_id: id,
            target_epoch: 2,
            credentials,
        });
    let cut = |chain: &CertifiedTestChain| -> Result<()> {
        let dir = dest.join(format!("height-{}", chain.height()));
        let state = chain.state().world_view();
        let transition = state
            .validator_committee_transitions()
            .get(&2)
            .ok_or("missing frozen transition")?;
        let snapshot = snapshot(chain, &dir)?;
        let root = chain
            .committed(chain.height())
            .commitment()
            .execution
            .world_state_root;
        assert_eq!(snapshot.root()?.as_ref(), root.as_ref());
        fs::write(dir.join("world.root"), root.as_ref())?;
        fs::write(
            dir.join("result.bin"),
            chain.committed(chain.height()).result().0,
        )?;
        fs::write(dir.join("network.bin"), chain.network_id().as_bytes())?;
        fs::write(dir.join("transition.bare"), encode_adaptive(transition))?;
        fs::write(dir.join("attempt.bin"), id)?;
        fs::write(dir.join("session-id.bin"), credentials.beacon.session_id)?;
        fs::write(dir.join("preparation.bare"), preparation.encode())?;
        fs::write(
            dir.join("target-session.bare"),
            encode_adaptive(
                state
                    .global_beacon_key_sessions()
                    .get(&credentials.beacon.session_id)
                    .ok_or("target session missing")?,
            ),
        )?;
        fs::write(
            dir.join("authority.bare"),
            encode_adaptive(
                &state
                    .consensus_schedule()
                    .ready(chain.height() + 1)?
                    .epoch
                    .authorization,
            ),
        )?;
        fs::write(
            dir.join("generation.bin"),
            preparation.generation().generation_id()?,
        )?;
        for (n, (key, row)) in state.public_lane_validators().iter().enumerate() {
            fs::write(
                dir.join(format!("owner-{n}.bare")),
                encode_adaptive(&row.validator),
            )?;
            fs::write(
                dir.join(format!("stake-key-{n}.bare")),
                encode_adaptive(key),
            )?;
            fs::write(dir.join(format!("stake-{n}.bare")), encode_adaptive(row))?;
        }
        fs::write(
            dir.join("block.wire"),
            chain
                .committed(chain.height())
                .block()
                .canonical_wire()?
                .into_vec(),
        )?;
        Ok(())
    };
    let submit = |chain: &mut CertifiedTestChain,
                  signer: &KeyPair,
                  operation: ValidatorCommitteeOperationV1,
                  expected: bool|
     -> Result<()> {
        let height = chain.height() + 1;
        let dir = dest.join(format!("height-{}", height - 1));
        fs::write(dir.join("command.bare"), encode_adaptive(&operation))?;
        fs::write(
            dir.join("sender.bare"),
            encode_adaptive(&AccountId::new(signer.public_key().clone())),
        )?;
        let input = SetParameter::new(Parameter::Custom(operation.into_custom_parameter()));
        let tx = chain.sign(signer, [input.into()], height * 1000);
        fs::write(dir.join("transaction.nrt"), norito::encode_canonical(&tx)?)?;
        assert_eq!(
            chain.commit_at(height * 1000, vec![tx]),
            [expected],
            "credential command at H{height}"
        );
        fs::write(dir.join("accepted"), [u8::from(expected)])?;
        println!("H{height} signed committee command accepted={expected}");
        cut(chain)
    };
    cut(&chain)?;
    let mut wrong = prepared.clone();
    if let ValidatorCommitteeOperationV1::PrepareCredentials(command) = &mut wrong {
        command.transition_id[0] ^= 1;
    }
    submit(&mut chain, &owners[0], wrong, false)?;
    submit(&mut chain, &owners[0], prepared.clone(), true)?;
    submit(&mut chain, &owners[0], prepared, false)?;
    let generation = preparation.generation();
    for index in 0..4 {
        let view = chain.state().world_view();
        let transition = view.validator_committee_transitions().get(&2).unwrap();
        let context = transition.readiness_context(index)?;
        let (challenge, participant) = global_threshold_beacon_seat_readiness_challenge_v1(
            &target.session,
            &generation,
            &context,
        )?;
        let proof = {
            let proof = prove_global_threshold_beacon_seat_readiness_v1(
                &target.signers[usize::from(participant - 1)],
                &target.session,
                &generation,
                &context,
            )?;
            drop(view);
            proof
        };
        let cmd = ValidatorCommitteeOperationV1::AdmitSeat(AdmitValidatorCommitteeSeatV1 {
            transition_id: id,
            target_epoch: 2,
            readiness: ValidatorCommitteeSeatReadinessV1 {
                validator_index: index,
                beacon: proof,
            },
        });
        if index == 0 {
            submit(&mut chain, &owners[1], cmd.clone(), false)?;
        }
        let dir = dest.join(format!("height-{}", chain.height()));
        fs::write(dir.join("readiness.bin"), challenge.as_ref())?;
        fs::write(dir.join("readiness.nrt"), norito::encode_canonical(&proof)?)?;
        submit(&mut chain, &owners[index as usize], cmd, true)?;
    }
    advance(&mut chain, 32, &bootstrap);
    let view = chain.state().world_view();
    assert_eq!(
        view.active_global_beacon_key_session(),
        Some(credentials.beacon.session_id)
    );
    assert_eq!(
        view.global_beacon_key_sessions()
            .get(&credentials.beacon.session_id)
            .unwrap()
            .activated_at_height,
        Some(33)
    );
    drop(view);
    archive(&chain, dest)?;
    println!("H32 certified Activate; target session effective H33.");
    Ok(())
}

/// Independent observer bootstrap plus each exact Kura original across the election.
fn archive(chain: &CertifiedTestChain, dest: &Path) -> Result<()> {
    let genesis = chain.committed(1);
    let initial = chain.committed(2);
    let epoch = &initial.commitment().schedule.current;
    let layout = epoch.da_layout;
    let roster = epoch
        .committee
        .iter()
        .map(|member| {
            let key = member.validator.public_key().try_to_bytes().unwrap().1;
            norito::json!({
                "key": (hex::encode(key)), "pop": (hex::encode(&member.proof_of_possession))
            })
        })
        .collect::<Vec<_>>();
    let checkpoint = norito::json!({
        "height": 1u64, "block_hash": (hex::encode(genesis.core_hash().0)),
        "execution_result": (hex::encode(genesis.result().0)),
        "instance": (hex::encode(chain.instance().0)),
        "genesis_hash": (hex::encode(chain.network_id().as_bytes())),
        "chain_id_hex": (hex::encode(b"sumeragi-certified-test-chain")),
        "epochs": [{
            "epoch": 0u64, "first": 2u64, "last": (epoch.authorization.last_height),
            "context": (hex::encode(epoch.context_id()?)), "roster": roster,
            "layout": {
                "chunk_size": (layout.chunk_size_bytes), "data_shards": (layout.data_shards),
                "parity_shards": (layout.parity_shards), "max_payload": (layout.max_payload_size_bytes),
                "max_chunks": (layout.max_chunk_count)
            }
        }]
    });
    fs::write(
        dest.join("checkpoint.json"),
        norito::json::to_vec(&checkpoint)?,
    )?;
    let archive = dest.join("archive");
    fs::create_dir_all(&archive)?;
    for height in 1..=chain.height() {
        fs::write(
            archive.join(format!("{height}.wire")),
            chain.committed(height).block().canonical_wire()?.into_vec(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_allocation::AllocationBudget;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{NetworkId, block::BlockHeader};

    #[test]
    fn public_key_receipt_is_distinct_from_local_roster_admission() {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([0x71; 32]),
        ));
        let (record, _) = complete_beacon_dkg_fixture_for_seat_v1(network, [0x15; 32], 4, 1);
        let graph = &record.adaptive_dkg;
        let budget = AllocationBudget::new(16 * 1024 * 1024);
        let mut public = GlobalThresholdBeaconDkgStateV1::new(
            graph.session,
            &AdaptiveGlobalThresholdBeaconDkgCryptoV1,
            &budget,
        )
        .unwrap();
        let first = &graph.recipient_keys[0];
        assert!(
            public
                .record_recipient_key(graph.session.start_height, first)
                .is_ok()
        );
        let roster: Vec<_> = graph
            .recipient_keys
            .iter()
            .map(|key| key.validator.clone())
            .collect();
        let owner = (1..=4)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
            .find(|key| key.public_key() == first.validator.public_key())
            .unwrap();
        let outsider = KeyPair::from_seed(vec![0x56; 32], Algorithm::BlsNormal);
        assert!(
            roster
                .iter()
                .all(|peer| peer.public_key() != outsider.public_key())
        );
        let prepare = |roster: &[PeerId], signer: &KeyPair| {
            PreparedLocalGlobalThresholdBeaconDkgSeatV1::new(
                graph.session,
                roster,
                first.recipient_index,
                signer,
                &budget,
            )
        };
        assert!(prepare(&roster, &owner).is_ok());
        assert!(prepare(&roster, &outsider).is_err());
        let mut reordered = roster.clone();
        reordered.swap(0, 1);
        assert!(prepare(&reordered, &owner).is_err());
    }
}
