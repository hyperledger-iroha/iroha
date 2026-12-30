//! Export an in-process NPoS epoch window with the original Core headers, certified
//! results and physical World roots. Use `--on-chain` for a continuous, elected history:
//! `--signed-genesis` also installs the fixture clock account in signed H1.
//! `--fixture-shares` also writes the synthetic seat files into a new private directory.
//! `--check-shares DIR` checks independent partials against a captured signed chain.
//! `--missing-currency` omits the signed XOR definition and captures the normal H10 refusal.
//! `--free-transfer` also includes a funded H2 transfer and an H3 quantity refusal with no fee.
//! `--credentials` captures World cuts and a certified archive across a committee change.
//! H8 installs its threshold key through the signed lifecycle instruction. The optional
//! `--elected` component fixture instead installs a DKG between certified heights.
#[path = "makoto_epoch_execution/credentials.rs"]
mod credentials;
mod makoto_world_support;
use iroha_core::sumeragi::crypto::BlsCrypto;
use iroha_core::{
    state::WorldReadOnly,
    sumeragi::test_chain::{CertifiedTestChain, Signers},
};
use iroha_data_model::sumeragi_finality::{ConsensusSchedule, WorldStateSnapshotV1};
use iroha_sumeragi::topology::Topology;
use makoto_world_support::{changes, hex, rows};
use mv::storage::StorageReadOnly;
use std::{env, error::Error, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn snapshot(chain: &CertifiedTestChain, out: &Path) -> Result<WorldStateSnapshotV1> {
    let state = chain.state();
    let budget = state.ivm_execution_budget();
    let target = state.world.try_block(&budget)?;
    let bytes = target.with_execution_snapshot_for_testing(&budget, |s, root| {
        assert_eq!(s.root().unwrap(), root);
        norito::encode_canonical(s)
    })??;
    fs::create_dir_all(out)?;
    fs::write(out.join("world.nrt"), &bytes)?;
    let view = state.world_view();
    fs::write(
        out.join("consensus-schedule.bare"),
        norito::codec::encode_adaptive(view.consensus_schedule()),
    )?;
    fs::write(
        out.join("parameters.bare"),
        norito::codec::encode_adaptive(view.parameters()),
    )?;
    if let Some(policy) = view.sumeragi_npos_parameters()?
        && let Some(currency) = view
            .asset_definitions()
            .get(&policy.xor_asset_definition_id)
    {
        fs::write(
            out.join("xor-definition.bare"),
            norito::codec::encode_adaptive(currency),
        )?;
    }
    let mut keys = view
        .consensus_keys()
        .iter()
        .map(|(id, entry)| (id.clone(), entry.clone()))
        .collect::<Vec<_>>();
    keys.sort_by_cached_key(|(id, _)| norito::codec::encode_adaptive(id));
    fs::write(
        out.join("election-keys.bare"),
        norito::codec::encode_adaptive(&keys),
    )?;
    let mut pulses = view
        .global_beacon_pulses()
        .iter()
        .map(|(_, pulse)| *pulse)
        .collect::<Vec<_>>();
    pulses.sort_by_key(|pulse| pulse.height);
    fs::write(
        out.join("election-pulses.bare"),
        norito::codec::encode_adaptive(&pulses),
    )?;
    if let Some(latest) = view.global_beacon_latest_pulse().get(&0) {
        fs::write(
            out.join("beacon-latest.bare"),
            norito::codec::encode_adaptive(latest),
        )?;
    }
    if let Some(active) = view.active_global_beacon_key_session() {
        let session = view
            .global_beacon_key_sessions()
            .get(&active)
            .ok_or("missing active beacon session")?;
        fs::write(
            out.join("beacon-session.bare"),
            norito::codec::encode_adaptive(session),
        )?;
        fs::write(out.join("beacon-key.bin"), session.session.group_public_key)?;
        fs::write(out.join("active-session.bin"), active)?;
    }
    Ok(WorldStateSnapshotV1::decode_bounded_canonical(&bytes)?)
}

fn record(chain: &CertifiedTestChain, height: u64, out: &Path) -> Result<()> {
    let block = chain.committed(height);
    let x = &block.commitment().execution;
    let header = block.header().ok_or("missing original Core header")?;
    let stored = block
        .block()
        .commit_certificate()
        .ok_or("missing physical Core certificate")?
        .commit_qc();
    let actual: iroha_sumeragi::message::Qc = norito::decode_canonical(stored)?;
    let signers: [u32; 3] = actual
        .signers
        .ones()
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "fixture has a nonquorum certificate")?;
    let cert = chain.commit_qc(
        height,
        block.core_hash(),
        block.result(),
        Signers::Selected(signers),
    );
    assert_eq!(stored, norito::encode_canonical(&cert)?);
    let current = &block.commitment().schedule.current;
    fs::create_dir_all(out)?;
    if height >= 3 {
        let parent = chain.committed(height - 1);
        let earlier = &parent.commitment().schedule;
        let outcome = &block.commitment().schedule;
        earlier.validate_successor(outcome)?;
        let slots = ConsensusSchedule::from_owned_entries(vec![
            earlier.next.clone(),
            outcome.next.clone(),
            outcome.after_next.clone(),
        ])?;
        let slot = slots.ready(height)?;
        assert_eq!(slot.epoch.context_id()?, current.context_id()?);
        let config = slot.height_config()?;
        let history = (2..height)
            .map(|h| {
                chain
                    .committed(h)
                    .header()
                    .expect("retained original")
                    .clone()
            })
            .collect::<Vec<_>>();
        let topology = Topology::compute(
            &BlsCrypto::new(),
            &chain.instance(),
            &config.epoch,
            &config.committee,
            height,
            1,
            chain
                .state()
                .world_view()
                .parameters()
                .sumeragi()
                .demotion_window
                .get(),
            &history,
        );
        let round = topology.round(0);
        let mut seats = Vec::new();
        seats.extend_from_slice(&(topology.permutation().len() as u32).to_le_bytes());
        for seat in topology.permutation() {
            seats.extend_from_slice(&seat.to_le_bytes());
        }
        seats.extend_from_slice(&round.leader().to_le_bytes());
        seats.extend_from_slice(&round.proxy_tail().to_le_bytes());
        let mask = round
            .set_a()
            .iter()
            .fold(0u32, |bits, seat| bits | (1u32 << seat));
        seats.extend_from_slice(&mask.to_le_bytes());
        fs::write(out.join("topology.bin"), seats)?;
        fs::write(
            out.join("certified-schedule.bare"),
            norito::codec::encode_adaptive(&slots),
        )?;
    }
    fs::write(
        out.join("epoch.bin"),
        current.authorization.epoch.to_le_bytes(),
    )?;
    fs::write(
        out.join("epoch.bare"),
        norito::codec::encode_adaptive(current),
    )?;
    fs::write(out.join("context-id.bin"), current.context_id()?)?;
    fs::write(out.join("network.bin"), chain.network_id().as_bytes())?;
    fs::write(out.join("instance.bin"), chain.instance().0)?;
    fs::write(
        out.join(format!("{height}.wire")),
        block.block().canonical_wire()?.into_vec(),
    )?;
    fs::write(
        out.join("core-header.nrt"),
        norito::encode_canonical(header)?,
    )?;
    fs::write(
        out.join("result-preimage.bin"),
        block.certified_result().preimage()?,
    )?;
    fs::write(out.join("commit-qc.nrt"), stored)?;
    fs::write(
        out.join("schedule-outcome.nrt"),
        norito::encode_canonical(&block.commitment().schedule)?,
    )?;
    fs::write(
        out.join("voters.nrt"),
        norito::encode_canonical(&current.committee)?,
    )?;
    fs::write(out.join("before.root"), x.parent_world_state_root.as_ref())?;
    fs::write(out.join("after.root"), x.world_state_root.as_ref())?;
    fs::write(out.join("iroha-hash.bin"), block.block().hash().as_ref())?;
    fs::write(out.join("core-hash.bin"), block.core_hash().0)?;
    fs::write(out.join("result.bin"), block.result().0)?;
    if let Some(pulse) = &block.commitment().beacon {
        use iroha_crypto::threshold_bls::{
            BeaconPurpose, ThresholdBlsPublicKey, ThresholdBlsSession, ThresholdBlsSignature,
        };
        let view = chain.state().world_view();
        let key_record = view
            .global_beacon_key_sessions()
            .get(&pulse.session_id)
            .ok_or("missing pulse session")?;
        let config = &key_record.session.adaptive_dkg.session;
        let session = ThresholdBlsSession::<BeaconPurpose>::new(
            *pulse.network_id.as_bytes(),
            pulse.session_id,
            pulse.roster_hash,
            config.committee_size,
            config.threshold,
        )?;
        let key = ThresholdBlsPublicKey::<BeaconPurpose>::from_bytes(
            pulse.session_id,
            &key_record.session.group_public_key,
        )?;
        let signature =
            ThresholdBlsSignature::<BeaconPurpose>::from_bytes(pulse.session_id, &pulse.signature)?;
        let payload = iroha_core::beacon::global_threshold_beacon_pulse_payload_v1(pulse);
        key.verify_payload(&session, &payload, &signature)?;
        let mut changed = *pulse;
        changed.context.parent_result[0] ^= 1;
        let other = iroha_core::beacon::global_threshold_beacon_pulse_payload_v1(&changed);
        assert!(key.verify_payload(&session, &other, &signature).is_err());
        fs::write(
            out.join("pulse-message.bin"),
            session.signing_message(&payload)?,
        )?;
        fs::write(
            out.join("changed-parent-message.bin"),
            session.signing_message(&other)?,
        )?;
        fs::write(out.join("pulse-signature.bin"), pulse.signature)?;
        fs::write(out.join("pulse.nrt"), norito::encode_canonical(pulse)?)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Capture {
    SeparateDkg,
    OnChain,
    SignedGenesis,
    FixtureShares,
    MissingCurrency,
    FreeTransfer,
}

/// Commit every block under its actual elected leader. Preserve the H9 opening separately
/// so readers can independently check whether the key was installed in certified H8.
fn elected(dest: &Path, capture: Capture) -> Result<()> {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::prelude::*;
    let on_chain = capture != Capture::SeparateDkg;
    let signed_clock = !matches!(capture, Capture::SeparateDkg | Capture::OnChain);
    let missing_currency = capture == Capture::MissingCurrency;

    use iroha_core::sumeragi::{crypto::KeyPairSigner, test_chain::fixture_keys};
    use iroha_sumeragi::{
        crypto::{Signer, Verifier},
        message::{Proposal, ProposalMessage, WireMessage},
        types::{ControlWitness, Signature},
    };
    let mut chain = CertifiedTestChain::npos_genesis_fixture(signed_clock);
    let mut funded = None;
    if matches!(capture, Capture::MissingCurrency | Capture::FreeTransfer) {
        use iroha_core::{state::World, sumeragi::test_chain::TestChainConfig};
        use iroha_data_model::parameter::{
            Parameter,
            system::{SumeragiConsensusMode, SumeragiParameter},
        };
        let policy = chain
            .state()
            .world_view()
            .sumeragi_npos_parameters()?
            .ok_or("absent policy")?;
        let mut config = TestChainConfig::new(World::new(), 1_000);
        config.clock_bootstrap_in_genesis = signed_clock;
        config.consensus_mode = SumeragiConsensusMode::Npos;
        if capture == Capture::FreeTransfer {
            let payer = KeyPair::from_seed(vec![0xa1; 32], Algorithm::Ed25519);
            let receiver = KeyPair::from_seed(vec![0xa2; 32], Algorithm::Ed25519);
            let owner = AccountId::new(payer.public_key().clone());
            let recipient = AccountId::new(receiver.public_key().clone());
            let asset = AssetId::new(policy.xor_asset_definition_id.clone(), owner.clone());
            config.genesis_instructions.extend([
                Register::account(Account::new(owner)).into(),
                Register::account(Account::new(recipient.clone())).into(),
                Register::asset_definition(AssetDefinition::new(
                    policy.xor_asset_definition_id.clone(),
                    "Network XOR",
                    iroha_primitives::numeric::NumericSpec::fractional(9),
                    iroha_data_model::asset::AssetBalancePolicy::Global,
                    None,
                ))
                .into(),
                Mint::asset_quantity(50u32, asset.clone()).into(),
            ]);
            funded = Some((payer, asset, recipient));
        }
        config.genesis_parameters.extend([
            Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
                policy.epoch_length_blocks,
            )),
            Parameter::Custom(policy.into_custom_parameter()),
        ]);
        chain = CertifiedTestChain::start(config).map_err(|error| format!("{error:?}"))?;
    }

    fs::write(
        dest.join("genesis.wire"),
        chain.genesis().canonical_wire()?.into_vec(),
    )?;
    let genesis_amx = {
        let state = chain.state();
        let staged = state.block(chain.genesis().header());
        iroha_core::sumeragi::genesis_meta::staged_genesis_nexus_amx_context_preimage(&staged)
    };
    assert_eq!(
        iroha_crypto::Hash::new(&genesis_amx),
        iroha_crypto::Hash::prehashed(
            chain
                .validated_genesis()
                .consensus_metadata()
                .sumeragi_context
                .nexus_amx_context_hash
        )
    );
    fs::write(dest.join("genesis-amx.bare"), genesis_amx)?;
    let mut before = snapshot(&chain, &dest.join("height-1"))?;
    let mut transitions = Vec::new();
    let mut h8 = None;
    let mut h9_opening = None;
    for height in 2..=21 {
        let out = dest.join(format!("height-{height}"));
        fs::create_dir_all(&out)?;
        let control = if matches!(height, 9 | 19) {
            let (control, partials, empty) = chain.npos_pre_boundary_material(4);
            let mut complete = empty.clone();
            for &partial in &partials {
                assert!(complete.accept_partial(partial)?);
            }
            let expected = complete.finalize()?;
            for (i, &partial) in partials.iter().enumerate() {
                let mut one = empty.clone();
                assert!(one.accept_partial(partial)?);
                assert!(one.finalize().is_err());
                assert!(!one.accept_partial(partial)?);
                assert!(one.finalize().is_err());
                for &other in &partials[..i] {
                    let mut pair = one.clone();
                    assert!(pair.accept_partial(other)?);
                    assert_eq!(pair.finalize()?, expected);
                }
                fs::write(
                    out.join(format!("partial-{}.nrt", partial.signer_index)),
                    norito::encode_canonical(&partial)?,
                )?;
            }
            let mut wrong_index = partials[0];
            wrong_index.signer_index = partials[1].signer_index;
            let mut wrong_response = partials[0];
            wrong_response.proof.z_s[31] ^= 1;
            for (name, wrong) in [
                ("wrong-index", wrong_index),
                ("wrong-response", wrong_response),
            ] {
                let mut trial = empty.clone();
                assert!(trial.accept_partial(partials[2])?);
                assert!(trial.accept_partial(wrong).is_err());
                assert_eq!(trial.verified_partial_count(), 1);
                assert!(trial.finalize().is_err());
                assert!(trial.accept_partial(partials[0])?);
                assert_eq!(trial.finalize()?, expected);
                fs::write(
                    out.join(format!("{name}.nrt")),
                    norito::encode_canonical(&wrong)?,
                )?;
            }
            assert_eq!(chain.height(), height - 1);
            let cut = snapshot(&chain, &dest.join(format!("height-{height}-opening")))?;
            if height == 9 {
                h8 = Some(before.root()?);
                h9_opening = Some(cut.root()?);
                assert_eq!(h8 == h9_opening, on_chain);
            } else {
                assert_eq!(before.root()?, cut.root()?);
            }
            before = cut;
            control
        } else {
            ControlWitness::empty()
        };
        let transactions = if let Some((payer, asset, recipient)) = &funded
            && matches!(height, 2 | 3)
        {
            let amount = if height == 2 { 7u32 } else { 100u32 };
            let created = u64::try_from(
                chain
                    .committed(height - 1)
                    .block()
                    .header()
                    .creation_time()
                    .as_millis(),
            )? + 1;
            vec![chain.sign(
                payer,
                [Transfer::asset_quantity(asset.clone(), amount, recipient.clone()).into()],
                created,
            )]
        } else if on_chain && height == 8 {
            vec![chain.npos_bootstrap_transaction()]
        } else {
            Vec::new()
        };
        let proposal = chain.proposal(None, transactions);
        fs::write(out.join("block.nrt"), proposal.canonical_wire()?.into_vec())?;
        let body = chain.author_proposal(proposal, control);
        let view = chain.state().world_view();
        let slot = view.consensus_schedule().ready(height)?;
        let config = slot.height_config()?;
        let crypto = BlsCrypto::new();
        for row in &slot.epoch.committee {
            crypto.admit(row.validator.public_key(), &row.proof_of_possession)?;
        }
        let history = (2..height)
            .map(|h| {
                chain
                    .committed(h)
                    .header()
                    .expect("retained original")
                    .clone()
            })
            .collect::<Vec<_>>();
        let topology = Topology::compute(
            &crypto,
            &chain.instance(),
            &config.epoch,
            &config.committee,
            height,
            1,
            view.parameters().sumeragi().demotion_window.get(),
            &history,
        );
        let round = topology.round(0);
        let seat = round.leader();
        let seats: [u32; 3] = round.set_a().try_into()?;
        let mut header = body.header().clone();
        header.proposer = seat;
        let authorized = chain.author_payload(header, body.payload().as_slice().to_vec());
        let parent_qc = if height == 2 {
            None
        } else {
            Some(norito::decode_canonical(
                chain
                    .committed(height - 1)
                    .block()
                    .commit_certificate()
                    .ok_or("missing preceding cut")?
                    .commit_qc(),
            )?)
        };
        let mut envelope = Proposal {
            instance: chain.instance(),
            height,
            view: 0,
            header: authorized.header().clone(),
            exclusion: None,
            justify: None,
            parent_qc,
            sig: Signature([0; 96]),
        };
        let key = fixture_keys()
            .into_iter()
            .find(|k| k.public_key() == slot.epoch.committee[seat as usize].validator.public_key())
            .ok_or("missing elected fixture owner")?;
        envelope.sig = KeyPairSigner::new(&key)?
            .sign(&envelope.signing_preimage(&crypto))
            .map_err(|e| format!("{e:?}"))?;
        let instance = chain.instance();
        let verifier = Verifier::new(&crypto, &instance, &config.epoch.id, &config.committee);
        verifier
            .verify_proposal_signature(seat, &envelope)
            .map_err(|e| format!("{e:?}"))?;
        let message = WireMessage::Proposal(Box::new(ProposalMessage {
            proposal: envelope,
            availability: authorized.availability().clone(),
        }));
        fs::write(out.join("proposal-message.nrt"), message.encode()?)?;
        drop(view);
        if missing_currency && height == 10 {
            let parent_result = chain.committed(9).result();
            let failure = match chain.begin_available_proposal(authorized) {
                Ok(_) => return Err("missing XOR accepted at the original boundary".into()),
                Err(error) => error,
            };
            assert!(
                failure.contains("native rejection: Some(") && failure.contains("Some(Invalid)"),
                "{failure}"
            );
            assert_eq!(chain.height(), 9);
            assert_eq!(chain.committed(9).result(), parent_result);
            assert_eq!(snapshot(&chain, &out)?.root()?, before.root()?);
            fs::write(out.join("refusal.txt"), failure)?;
            return Ok(());
        }
        let mut execution = chain.begin_available_proposal(authorized)?;
        let committed = execution.publish(Signers::Selected(seats))?;
        drop(execution);
        if on_chain && height == 8 {
            let (_, output) = committed
                .block()
                .network_execution_output_at(0)
                .ok_or("missing lifecycle outcome")?;
            assert!(
                output.result().is_ok(),
                "lifecycle installation refused: {:?}",
                output.result()
            );
            assert!(
                chain
                    .state()
                    .world_view()
                    .active_global_beacon_key_session()
                    .is_some()
            );
        }
        record(&chain, height, &out)?;
        let after = snapshot(&chain, &out)?;
        let committed = chain.committed(height);
        let executed = &committed.commitment().execution;
        assert_eq!(
            before.root()?.as_ref(),
            executed.parent_world_state_root.as_ref()
        );
        assert_eq!(after.root()?.as_ref(), executed.world_state_root.as_ref());
        transitions.push(norito::json!({"height":height,"elected":seat,"before":(hex(executed.parent_world_state_root.as_ref())),"after":(hex(executed.world_state_root.as_ref())),"changes":(changes(&rows(&before),&rows(&after)))}));
        before = after;
    }
    if capture == Capture::FixtureShares {
        publish_fixture_shares(dest, &chain.take_fixture_beacon_shares())?;
    }
    fs::write(
        dest.join("epoch-execution.json"),
        norito::json::to_string(&norito::json!({
            "h8_certified_root":(hex(h8.ok_or("no H8")?.as_ref())),"h9_execution_parent":(hex(h9_opening.ok_or("no H9 opening")?.as_ref())),"transitions":transitions
        }))?,
    )?;
    Ok(())
}

/// Publish a complete private set once, borrowing each seat's three scalars in wire order.
fn publish_fixture_shares(
    dest: &Path,
    shares: &[zeroize::Zeroizing<[[u8; 32]; 3]>],
) -> std::io::Result<()> {
    let [first, second, third, fourth] = shares else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the beacon fixture requires exactly four seats",
        ));
    };
    iroha_fs::OwnerDirectory::open(dest)?.publish_private_child(
        "fixture-shares",
        &[
            ("seat-0", first.as_flattened()),
            ("seat-1", second.as_flattened()),
            ("seat-2", third.as_flattened()),
            ("seat-3", fourth.as_flattened()),
        ],
    )?;
    Ok(())
}

fn check_shares(capture: &Path, signed: &Path) -> Result<()> {
    use iroha_core::beacon::{
        FinalizedGlobalThresholdBeaconKeySessionRecordV1,
        GlobalThresholdBeaconPulseAggregatorV1 as Aggregator,
        GlobalThresholdBeaconSessionBindingV1, InMemoryGlobalThresholdBeaconPartialSignerV1,
        validate_global_threshold_beacon_session_v1,
    };
    use iroha_data_model::consensus::{
        FinalizedGlobalThresholdBeaconPulseV1 as Pulse,
        GlobalThresholdBeaconPartialSignatureV1 as Share,
    };
    let fixture = CertifiedTestChain::npos_genesis_fixture(true);
    let budget = fixture.state().ivm_execution_budget();
    let read = |height, index| -> Result<Share> {
        let wire = fs::read(signed.join(format!("height-{height}/partial-{index}.nrt")))?;
        let share = norito::decode_from_bytes(&wire)?;
        assert_eq!(norito::encode_canonical(&share)?, wire);
        Ok(share)
    };
    for height in [9, 19] {
        let at = capture.join(format!("height-{height}"));
        let bytes = fs::read(at.join("pulse.nrt"))?;
        let pulse: Pulse = norito::decode_from_bytes(&bytes)?;
        let record: FinalizedGlobalThresholdBeaconKeySessionRecordV1 =
            norito::codec::decode_bare_with_layout(
                &fs::read(at.join("beacon-session.bare"))?,
                norito::core::WireLayout::Compact,
            )?;
        let binding = GlobalThresholdBeaconSessionBindingV1 {
            network_id: pulse.network_id,
            session_id: pulse.session_id,
            roster_hash: pulse.roster_hash,
            transcript_hash: pulse.transcript_hash,
        };
        let session =
            validate_global_threshold_beacon_session_v1(&record.session, &binding, &budget)?;
        let mut voters: Vec<iroha_data_model::sumeragi::epoch::ValidatorCommitteeMemberV1> =
            norito::decode_from_bytes(&fs::read(at.join("voters.nrt"))?)?;
        let roster =
            |members: &[iroha_data_model::sumeragi::epoch::ValidatorCommitteeMemberV1]| {
                iroha_core::beacon::global_threshold_beacon_roster_hash_iter_v1(
                    members.iter().map(|member| &member.validator),
                )
            };
        assert_eq!(roster(&voters), binding.roster_hash);
        voters.swap(0, 1);
        let reordered = GlobalThresholdBeaconSessionBindingV1 {
            roster_hash: roster(&voters),
            ..binding
        };
        assert!(
            validate_global_threshold_beacon_session_v1(&record.session, &reordered, &budget)
                .is_err()
        );

        // The signing context excludes the proposal view but binds the original
        // parent result. The same valid share cannot serve another such parent.
        let mut fork = pulse.context;
        fork.parent_result[0] ^= 1;
        let mut other = Aggregator::new(
            session.clone(),
            pulse.height,
            pulse.finalized_chain_anchor,
            fork,
        )?;
        assert!(other.accept_partial(read(height, 3)?).is_err());
        let private = zeroize::Zeroizing::new(fs::read(capture.join("fixture-shares/seat-0"))?);
        let components = || {
            zeroize::Zeroizing::new(std::array::from_fn(|i| {
                private[i * 32..(i + 1) * 32].try_into().unwrap()
            }))
        };
        assert!(
            InMemoryGlobalThresholdBeaconPartialSignerV1::from_components(
                session.clone(),
                1,
                components()
            )
            .is_ok()
        );
        assert!(
            InMemoryGlobalThresholdBeaconPartialSignerV1::from_components(
                session.clone(),
                2,
                components()
            )
            .is_err()
        );
        let empty = Aggregator::new(
            session,
            pulse.height,
            pulse.finalized_chain_anchor,
            pulse.context,
        )?;
        // Same affine negative vectors as the checked host. The smaller roots
        // at G1 x=4 and G2 x=1+i are on the curve outside the prime subgroup.
        let third: Share = norito::decode_from_bytes(&fs::read(at.join("partial-3.nrt"))?)?;
        let mut outside_g1 = [0; 48];
        outside_g1[0] = 0x80;
        outside_g1[47] = 4;
        let mut outside_g2 = [0; 96];
        outside_g2[0] = 0x80;
        outside_g2[47] = 1;
        outside_g2[95] = 1;
        let mut infinity_g1 = [0; 48];
        infinity_g1[0] = 0xc0;
        let mut infinity_g2 = [0; 96];
        infinity_g2[0] = 0xc0;
        for y in [infinity_g1, outside_g1, [0xff; 48]] {
            let mut invalid = third;
            invalid.proof.y = y;
            assert!(empty.clone().accept_partial(invalid).is_err());
        }
        for x in [infinity_g2, outside_g2, [0xff; 96]] {
            let mut invalid = third;
            invalid.proof.x = x;
            assert!(empty.clone().accept_partial(invalid).is_err());
        }
        for index in 1..=4 {
            let part = read(height, index)?;
            assert_eq!(part.signer_index, index);
            let stock: Share =
                norito::decode_from_bytes(&fs::read(at.join(format!("partial-{index}.nrt")))?)?;
            assert_eq!(part.signature_share, stock.signature_share);
            let mut wrong = part;
            wrong.signer_index = index % 4 + 1;
            let mut altered = part;
            altered.proof.z_s[31] ^= 1;
            for rejected in [wrong, altered, read(28 - height, index)?] {
                let mut trial = empty.clone();
                assert!(trial.accept_partial(rejected).is_err());
                assert_eq!(trial, empty);
            }
            for other in 1..index {
                let mut pair = empty.clone();
                assert!(pair.accept_partial(part)?);
                assert!(!pair.accept_partial(stock)?);
                assert!(pair.accept_partial(read(height, other)?)?);
                assert_eq!(norito::encode_canonical(&pair.finalize()?)?, bytes);
            }
        }
        println!(
            "H{height}: all four Makoto shares and six independent pairs matched Rust. Wrong opening, index, response, invalid points, reordered roster, different parent and other pulse refused."
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let destination = env::args_os().nth(1).ok_or("missing output directory")?;
    let dest = Path::new(&destination);
    fs::create_dir_all(dest)?;
    match env::args().nth(2).as_deref() {
        Some("--credentials") => return credentials::capture(dest),
        Some("--fixture-shares") => return elected(dest, Capture::FixtureShares),
        Some("--check-shares") => {
            return check_shares(
                dest,
                Path::new(&env::args_os().nth(3).ok_or("missing shares directory")?),
            );
        }
        Some("--elected") => return elected(dest, Capture::SeparateDkg),
        Some("--on-chain") => return elected(dest, Capture::OnChain),
        Some("--signed-genesis") => return elected(dest, Capture::SignedGenesis),
        Some("--missing-currency") => return elected(dest, Capture::MissingCurrency),
        Some("--free-transfer") => return elected(dest, Capture::FreeTransfer),
        _ => {}
    }
    let mut chain = CertifiedTestChain::npos_boundary_fixture();
    assert_eq!(chain.height(), 9);
    fs::write(
        dest.join("genesis.wire"),
        chain.genesis().canonical_wire()?.into_vec(),
    )?;
    for h in 2..=9 {
        record(&chain, h, &dest.join(format!("height-{h}")))?;
    }
    let previous = chain.committed(8).commitment().execution.world_state_root;
    let opening_h9 = chain
        .committed(9)
        .commitment()
        .execution
        .parent_world_state_root;
    let mut before = snapshot(&chain, &dest.join("height-9"))?;
    let mut transitions = Vec::new();
    for height in 10..=21 {
        if height == 19 {
            // This later pulse reuses the already certified session. There is no
            // fixture-side DKG insertion between H9 and H21.
            chain.advance_to_npos_pre_boundary_fixture();
            assert_eq!(chain.height(), height);
        } else {
            chain.commit(Vec::new());
        }
        let out = dest.join(format!("height-{height}"));
        record(&chain, height, &out)?;
        let after = snapshot(&chain, &out)?;
        let block = chain.committed(height);
        let x = &block.commitment().execution;
        assert_eq!(x.parent_world_state_root, before.root()?);
        assert_eq!(x.world_state_root, after.root()?);
        transitions.push(norito::json!({
            "height":height,"before":(hex(x.parent_world_state_root.as_ref())),
            "after":(hex(x.world_state_root.as_ref())), "changes":(changes(&rows(&before), &rows(&after)))
        }));
        before = after;
    }
    let report = norito::json!({
        "h8_certified_root":(hex(previous.as_ref())), "h9_execution_parent":(hex(opening_h9.as_ref())),
        "transitions":transitions,
    });
    fs::write(
        dest.join("epoch-execution.json"),
        norito::json::to_string(&report)?,
    )?;
    Ok(())
}

#[test]
fn fixture_shares_are_complete_private_and_exclusive() -> Result<()> {
    use std::io::ErrorKind;

    let dest = tempfile::tempdir()?;
    let shares =
        [0_u8, 3, 6, 9].map(|n| zeroize::Zeroizing::new([[n; 32], [n + 1; 32], [n + 2; 32]]));
    let path = dest.path().join("fixture-shares");
    assert_eq!(
        publish_fixture_shares(dest.path(), &shares[..3])
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert!(!path.try_exists()?);
    publish_fixture_shares(dest.path(), &shares)?;
    let private = iroha_fs::PrivateDirectory::open(&path)?;
    let original = private.identity()?;
    assert_eq!(
        publish_fixture_shares(dest.path(), &shares)
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(private.identity()?, original);
    assert_eq!(private.entries(4)?.len(), 4);
    for (seat, components) in shares.iter().enumerate() {
        let bytes = private.read(format!("seat-{seat}"), 96)?;
        assert_eq!(bytes.as_slice(), components.as_flattened());
    }
    Ok(())
}
