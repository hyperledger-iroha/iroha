//! Four disk-backed validators review and replay a signed opening and certified successors.
use super::*;
use crate::snapshot::taira_genesis::{Opening, Refusal, SourceGenesis};
use crate::sumeragi::certified_chain::CertifiedChain;
use iroha_crypto::Signature;
use iroha_primitives::{json::Json, numeric::Quantity};
use mv::storage::StorageReadOnly as _;

// The opening must establish the actual user accounts, including controller
// disclosures. Neither a donor World nor pre-populated users enter target startup.
fn bootstrap() -> World {
    let owner = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    World::with(
        [Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(&owner)],
        [Account::new(owner.clone()).build(&owner)],
        [],
    )
}

fn empty(chain: &NodeTestChain, disk: &Disk) -> Arc<State> {
    empty_state_with_world(bootstrap(), &chain.chain_id, &chain.genesis, &disk.kura)
}

fn replay(chain: &NodeTestChain, disk: &Disk, fresh: bool) -> (Arc<State>, Prepared) {
    let state = empty(chain, disk);
    let prepared = prepare(PrepareInputs {
        state: Arc::clone(&state),
        events: tokio::sync::broadcast::channel(64).0,
        genesis: fresh.then(|| chain.genesis.clone()),
        genesis_account: SAMPLE_GENESIS_ACCOUNT_ID.clone(),
        consensus_mode: ConsensusMode::Permissioned,
    })
    .expect("native startup");
    (state, prepared)
}

fn stopped_copy(original: &Disk) -> Disk {
    Disk {
        kura: replay_check::copy_store(
            &original.kura,
            &store_config(&original.kura.store_root()),
            &LaneGeometry::default(),
            &iroha_data_model::nexus::LaneCatalog::default(),
            &mut |_| {},
        )
        .expect("isolated Strict copy of the stopped seat"),
        dir: tempfile::tempdir().unwrap(),
    }
}

// SourceGenesis requires a stopped replay. Match it to the live seat before
// taking the offline snapshot, so a busy validator cannot refuse the capture.
fn pin_registration(
    node: &Validator,
    network: NetworkId,
    state: &Arc<State>,
    prepared: Prepared,
) -> SourceGenesis {
    drop(prepared);
    await_sole_owner(state, "the original genesis replay");
    let published = |state: &State| {
        let view = state.view();
        let root = view
            .world()
            .state_accumulator
            .get()
            .baseline_root()
            .unwrap();
        (view.native_execution_tip(), root)
    };
    assert_eq!(published(state), published(&node.state));
    SourceGenesis::pin(state, network, &SAMPLE_GENESIS_ACCOUNT_ID)
        .expect("original registration boundary")
}

// Opening::compare requires a stopped State. Retain each commissioned seat's
// actual execution and wait for its workers to release it before taking a cut.
fn stop_for_review(validators: Vec<Validator>) -> Vec<Arc<State>> {
    let states = validators
        .iter()
        .map(|validator| Arc::clone(&validator.state))
        .collect::<Vec<_>>();
    shutdown(validators);
    for state in &states {
        await_sole_owner(state, "the commissioned genesis State");
    }
    states
}

fn payment(chain: &NodeTestChain, validators: &[Validator], amount: u32) {
    let asset = defaults::nexus::fees::genesis_policy().fee_asset_id;
    let hash = submit_instruction(
        chain,
        validators,
        &ALICE_KEYPAIR,
        Transfer::asset_quantity(
            AssetId::new(asset, ALICE_ID.clone()),
            amount,
            second_shard_account(),
        )
        .into(),
    );
    wait_until(
        validators,
        Duration::from_secs(300),
        "certified payment",
        || committed_everywhere(validators, hash),
    );
}

fn balance(state: &State) -> Quantity {
    let asset = defaults::nexus::fees::genesis_policy().fee_asset_id;
    let account = AssetId::new(asset, second_shard_account());
    state
        .view()
        .world()
        .assets()
        .get(&account)
        .unwrap()
        .as_ref()
        .clone()
}

fn note(value: u32) -> InstructionBox {
    SetKeyValue::account(
        ALICE_ID.clone(),
        "cutover_note".parse().unwrap(),
        Json::new(value),
    )
    .into()
}

#[test]
fn four_validators_preserve_state_across_new_genesis() {
    let _scenario = real_node_scenario_guard();
    if crate::unit_test_support::run_in_isolated_harness(
        "sumeragi::node::tests::history_cutover_tests::taira_genesis::four_validators_preserve_state_across_new_genesis",
    ) {
        return;
    }
    let owner = &*SAMPLE_GENESIS_ACCOUNT_ID;
    let old = chain(4, 200);
    let disks = stored_disks(&old);
    let validators = start_all(&old, &disks, true);
    let network = NetworkId::from_genesis_hash(old.genesis.hash());
    let anchors = validators
        .iter()
        .map(|node| {
            let disk = stored_disk();
            let (state, prepared) = cold_replay(&old, &disk, Some(old.genesis.clone()));
            let prepared = prepared.expect("original genesis replay");
            pin_registration(node, network, &state, prepared)
        })
        .collect::<Vec<_>>();
    let stale = validators[0].state.view().native_execution_tip().unwrap();
    payment(&old, &validators, 731);
    let tx = submit_instruction(&old, &validators, &ALICE_KEYPAIR, note(77));
    wait_until(
        &validators,
        Duration::from_secs(300),
        "certified account metadata",
        || committed_everywhere(&validators, tx),
    );
    let tip = validators[0].state.view().native_execution_tip().unwrap();
    assert_eq!(tip.height(), 3);
    for node in &validators {
        let view = node.state.view();
        assert_eq!(view.native_execution_tip(), Some(tip));
        assert_eq!(
            view.world()
                .accounts()
                .get(&ALICE_ID)
                .unwrap()
                .metadata
                .get("cutover_note"),
            Some(&Json::new(77))
        );
        drop(view);
        assert_eq!(balance(&node.state), Quantity::from(1_000_731_u32));
    }
    let root = world_root(&stop_for_review(validators)[0]).unwrap();
    assert_same_certified_blocks(&disks, 3);
    let frames = disks
        .iter()
        .map(|disk| persisted_frames(&disk.kura, 3))
        .collect::<Vec<_>>();
    let disks = disks.into_iter().map(reopen).collect::<Vec<_>>();
    let mut openings = Vec::new();
    for (index, original) in disks.iter().enumerate() {
        let disk = stopped_copy(original);
        assert_eq!(persisted_frames(&disk.kura, 3), frames[index]);
        let (state, prepared) = cold_replay(&old, &disk, None);
        let prepared = prepared.expect("strict donor replay");
        assert_eq!(world_root(&state).unwrap(), root);
        if openings.is_empty() {
            assert!(matches!(
                SourceGenesis::pin(&state, network, owner),
                Err(Refusal::Binding)
            ));
            assert!(matches!(
                Opening::capture(&state, &anchors[index], tip, &ALICE_ID),
                Err(Refusal::Binding)
            ));
            assert!(matches!(
                Opening::capture(&state, &anchors[index], stale, owner),
                Err(Refusal::History)
            ));
        }
        openings.push(
            Opening::capture(&state, &anchors[index], tip, owner).expect("pin the exact donor"),
        );
        release(state, prepared);
    }
    let time = tip.creation_time_ms().checked_add(1).unwrap();
    let next = chain_with_opening(
        4,
        200,
        |_| Vec::new(),
        bootstrap,
        ConsensusMode::Permissioned,
        time,
        |builder, _| openings[0].append_to(builder),
    );
    assert_ne!(old.genesis.hash(), next.genesis.hash());
    let next_disks = stored_disks(&next);
    let mut reviews = Vec::new();
    let mut roots = Vec::new();
    for (index, disk) in next_disks.iter().enumerate() {
        let (state, prepared) = replay(&next, disk, true);
        let opening = state.verify_world_state_accumulator().unwrap();
        if index == 0 {
            assert!(matches!(
                openings[0].compare(&state, &ALICE_ID),
                Err(Refusal::Binding)
            ));
        }
        assert_eq!(balance(&state), Quantity::from(1_000_731_u32));
        assert!(!state.has_committed_entrypoint(tx));
        let review = openings[index]
            .compare(&state, owner)
            .expect("full current State");
        assert_eq!(state.verify_world_state_accumulator().unwrap(), opening);
        assert_ne!(opening.to_string(), root);
        roots.push(opening);
        reviews.push(review);
        release(state, prepared);
    }
    let signatures = old
        .keys
        .iter()
        .zip(&reviews)
        .map(|(key, review)| Signature::new(key.private_key(), &review.digest()))
        .collect::<Vec<_>>();
    for review in &reviews {
        assert_eq!(review.digest(), reviews[0].digest());
        review
            .verify(&signatures)
            .expect("all four independently approved");
    }
    assert_eq!(reviews[0].verify(&signatures[..3]), Err(Refusal::Approval));
    let mut substituted = signatures.clone();
    substituted[3] = signatures[1].clone();
    assert_eq!(reviews[0].verify(&substituted), Err(Refusal::Approval));
    substituted[3] = Signature::new(old.keys[3].private_key(), &[0; 32]);
    assert_eq!(reviews[0].verify(&substituted), Err(Refusal::Approval));

    // Same supply and signed source binding, different non-financial record.
    let changed = chain_with_opening(
        4,
        200,
        |_| Vec::new(),
        bootstrap,
        ConsensusMode::Permissioned,
        time,
        |builder, _| openings[0].append_to(builder).append_instruction(note(78)),
    );
    let wrong_disk = stored_disk();
    let (state, prepared) = replay(&changed, &wrong_disk, true);
    assert_eq!(balance(&state), Quantity::from(1_000_731_u32));
    assert!(matches!(
        openings[0].compare(&state, owner),
        Err(Refusal::State)
    ));
    release(state, prepared);

    // Review executed genesis without starting any signer. Commission separate
    // vacant seats only after all four attestations. No key has signed a
    // consensus message in this new instance (§7.4 of the Sumeragi spec).
    drop(next_disks);
    let commissioned = stored_disks(&next);
    let states = commissioned.iter().map(|disk| empty(&next, disk)).collect();
    let validators = start_all_with_states(&next, &commissioned, true, states);
    for (index, state) in stop_for_review(validators).into_iter().enumerate() {
        assert_eq!(
            state.verify_world_state_accumulator().unwrap(),
            roots[index]
        );
        assert_eq!(
            openings[index].compare(&state, owner).unwrap().digest(),
            reviews[index].digest()
        );
    }
    // Commissioning installed the safety records. Resume those same seats
    // without asserting key freshness a second time.
    let commissioned = commissioned.into_iter().map(reopen).collect::<Vec<_>>();
    let states = commissioned.iter().map(|disk| empty(&next, disk)).collect();
    let validators = start_all_with_states(&next, &commissioned, false, states);
    payment(&next, &validators, 19);
    let successor = validators[0].state.view().native_execution_tip().unwrap();
    assert_eq!(successor.height(), 2);
    let successor_root = stop_for_review(validators)[0]
        .verify_world_state_accumulator()
        .unwrap();
    assert_same_certified_blocks(&commissioned, 2);

    // Keep each seat's own body store and safety records. The restarted
    // validators must sign the next payment with no freshness assertion.
    let resumed = commissioned.into_iter().map(reopen).collect::<Vec<_>>();
    let states = resumed.iter().map(|disk| empty(&next, disk)).collect();
    let validators = start_all_with_states(&next, &resumed, false, states);
    for validator in &validators {
        assert_eq!(
            validator.state.view().native_execution_tip(),
            Some(successor)
        );
        assert_eq!(
            validator.state.verify_world_state_accumulator().unwrap(),
            successor_root
        );
        assert_eq!(balance(&validator.state), Quantity::from(1_000_750_u32));
    }
    payment(&next, &validators, 7);
    let final_tip = validators[0].state.view().native_execution_tip().unwrap();
    assert_eq!(final_tip.height(), 3);
    let final_root = stop_for_review(validators)[0]
        .verify_world_state_accumulator()
        .unwrap();
    assert_same_certified_blocks(&resumed, 3);
    for (index, disk) in resumed.into_iter().enumerate() {
        let bytes = persisted_frames(&disk.kura, 3);
        assert_canonical_frames(&bytes);
        let disk = reopen(disk);
        let (state, prepared) = replay(&next, &disk, false);
        assert_eq!(state.view().native_execution_tip(), Some(final_tip));
        {
            let view = state.view();
            let chain = CertifiedChain::new(&view).unwrap();
            for (height, expected) in [(2, roots[index]), (3, successor_root)] {
                let certified = chain.certified(height).unwrap();
                assert_eq!(
                    certified.commitment().execution.parent_world_state_root,
                    expected
                );
            }
        }
        assert_eq!(balance(&state), Quantity::from(1_000_757_u32));
        assert_eq!(state.verify_world_state_accumulator().unwrap(), final_root);
        assert_eq!(persisted_frames(&disk.kura, 3), bytes);
        assert_eq!(persisted_frames(&disks[index].kura, 3), frames[index]);
        release(state, prepared);
    }
    eprintln!(
        "TGEN_VERIFIED seats=4 donor={} genesis={} successor={} restarted={}",
        tip.iroha_hash(),
        next.genesis.hash(),
        successor.iroha_hash(),
        final_tip.iroha_hash()
    );
    eprintln!(
        "TGEN_ROOTS original={} opening={} successor={} restarted={} review={}",
        root,
        roots[0],
        successor_root,
        final_root,
        hex::encode(reviews[0].digest())
    );
}

#[path = "taira_genesis/contract.rs"]
mod contract;
#[path = "taira_genesis/npos.rs"]
mod npos;
#[path = "taira_genesis/obligation.rs"]
mod obligation;

#[test]
fn four_npos_validators_preserve_deployment_and_funded_lock() {
    let _scenario = real_node_scenario_guard();
    if crate::unit_test_support::run_in_isolated_harness(
        "sumeragi::node::tests::history_cutover_tests::taira_genesis::four_npos_validators_preserve_deployment_and_funded_lock",
    ) {
        return;
    }
    let owner = &*SAMPLE_GENESIS_ACCOUNT_ID;
    let program = contract::Fixture::new();
    let old = npos::chain(1000, bootstrap, |builder, asset| {
        let builder = builder
            .append_instruction(Register::account(Account::new(ALICE_ID.clone())))
            .append_instruction(Register::account(Account::new(second_shard_account())))
            .append_instruction(Mint::asset_quantity(
                1_000_000_u32,
                AssetId::new(asset.clone(), ALICE_ID.clone()),
            ))
            .append_instruction(Mint::asset_quantity(
                1_000_000_u32,
                AssetId::new(asset, second_shard_account()),
            ));
        program.append_to(obligation::fund(builder))
    });
    let disks = stored_disks(&old);
    let validators = npos::start_all(&old, &disks, true, |_| bootstrap());
    let network = NetworkId::from_genesis_hash(old.genesis.hash());
    let anchors = validators
        .iter()
        .map(|node| {
            obligation::check(&node.state, false);
            let disk = stored_disk();
            let (state, prepared) = npos::replay(&old, &disk, true, bootstrap());
            pin_registration(node, network, &state, prepared)
        })
        .collect::<Vec<_>>();
    let deployed = program.deploy(&old, &validators);
    deployed.invoke(&old, &validators, false);
    let tip = validators[0].state.view().native_execution_tip().unwrap();
    assert_eq!(tip.height(), 3);
    let states = stop_for_review(validators);
    let root = world_root(&states[0]).unwrap();
    for state in states {
        assert_eq!(state.view().native_execution_tip(), Some(tip));
        assert_eq!(world_root(&state).unwrap(), root);
        obligation::check(&state, false);
    }
    assert_same_certified_blocks(&disks, 3);
    let frames = disks
        .iter()
        .map(|disk| persisted_frames(&disk.kura, 3))
        .collect::<Vec<_>>();
    let disks = disks.into_iter().map(reopen).collect::<Vec<_>>();
    // Every restart derives the bootstrap from another Strict replay of the
    // stopped predecessor. No prepopulated World or volatile signer state survives.
    let recover = || {
        disks
            .iter()
            .enumerate()
            .map(|(index, original)| {
                let disk = stopped_copy(original);
                assert_eq!(persisted_frames(&disk.kura, 3), frames[index]);
                let (state, prepared) = npos::replay(&old, &disk, false, bootstrap());
                assert_eq!(state.view().native_execution_tip(), Some(tip));
                assert_eq!(world_root(&state).unwrap(), root);
                deployed.assert_active(&state);
                deployed.assert_written(&state, Some(9));
                obligation::check(&state, false);
                let opening = Opening::capture(&state, &anchors[index], tip, owner)
                    .expect("pin the exact donor");
                release(state, prepared);
                opening
            })
            .collect::<Vec<_>>()
    };
    let openings = recover();
    let time = tip.creation_time_ms().checked_add(1).unwrap();
    let sign = |digest: &[u8; 32]| {
        old.keys
            .iter()
            .map(|key| Signature::new(key.private_key(), digest))
            .collect::<Vec<_>>()
    };
    let digest = openings[0].subject_consent(time).unwrap().digest();
    let mut consent = sign(&digest);
    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    assert!(matches!(
        openings[0].contract_bootstrap(time, &consent, &budget),
        Err(Refusal::Approval)
    ));
    consent.push(Signature::new(
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        &digest,
    ));
    assert!(matches!(
        openings[0].contract_bootstrap(time, &consent, &budget),
        Err(Refusal::Approval)
    ));
    consent[4] = Signature::new(ALICE_KEYPAIR.private_key(), &digest);
    assert!(matches!(
        openings[0].contract_bootstrap(time + 1, &consent, &budget),
        Err(Refusal::Approval)
    ));
    let world = |opening: &Opening| {
        opening
            .contract_bootstrap(time, &consent, &budget)
            .expect("TGEN_typed source custody")
    };
    let next = npos::chain(
        time,
        || world(&openings[0]),
        |builder, _| contract::Fixture::grant_alias(openings[0].append_to(builder)),
    );
    assert_ne!(next.genesis.hash(), old.genesis.hash());
    let mut reviews = Vec::new();
    let mut roots = Vec::new();
    for opening in &openings {
        let disk = stored_disk();
        let (state, prepared) = npos::replay(&next, &disk, true, world(opening));
        obligation::check(&state, false);
        deployed.assert_active(&state);
        deployed.assert_written(&state, Some(9));
        let before = world_root(&state).unwrap();
        reviews.push(opening.compare(&state, owner).expect("full current State"));
        assert_eq!(world_root(&state).unwrap(), before);
        roots.push(before);
        release(state, prepared);
    }
    // Even a genuine approved source and signed target cannot authorize a
    // local change to the original contract's permanent alias provenance.
    let mut altered = world(&openings[0]);
    altered
        .bind_contract_alias(
            &deployed.address,
            "cutover::universal".parse().unwrap(),
            None,
            None,
            time,
        )
        .unwrap();
    let wrong = stored_disk();
    let (state, prepared) = npos::replay(&next, &wrong, true, altered);
    assert!(matches!(
        openings[0].compare(&state, owner),
        Err(Refusal::State)
    ));
    release(state, prepared);
    let mut signatures = sign(&reviews[0].digest());
    assert_eq!(reviews[0].verify(&signatures), Err(Refusal::Approval));
    signatures.push(Signature::new(
        ALICE_KEYPAIR.private_key(),
        &reviews[0].digest(),
    ));
    for review in &reviews {
        review.verify(&signatures).unwrap();
        assert_eq!(review.verify(&consent), Err(Refusal::Approval));
    }
    let commissioned = stored_disks(&next);
    let validators = npos::start_all(&next, &commissioned, true, |i| world(&openings[i]));
    for (i, state) in stop_for_review(validators).into_iter().enumerate() {
        assert_eq!(world_root(&state).unwrap(), roots[i]);
        openings[i]
            .compare(&state, owner)
            .unwrap()
            .verify(&signatures)
            .unwrap();
    }
    drop(openings);
    let commissioned = commissioned.into_iter().map(reopen).collect::<Vec<_>>();
    let openings = recover();
    let validators = npos::start_all(&next, &commissioned, false, |i| world(&openings[i]));
    payment(&next, &validators, 19);
    let successor = validators[0].state.view().native_execution_tip().unwrap();
    assert_eq!(successor.height(), 2);
    let successor_root = world_root(&stop_for_review(validators)[0]).unwrap();
    assert_same_certified_blocks(&commissioned, 2);
    drop(openings);

    let resumed = commissioned.into_iter().map(reopen).collect::<Vec<_>>();
    let openings = recover();
    let validators = npos::start_all(&next, &resumed, false, |i| world(&openings[i]));
    for node in &validators {
        assert_eq!(node.state.view().native_execution_tip(), Some(successor));
        assert_eq!(world_root(&node.state).unwrap(), successor_root);
        assert_eq!(balance(&node.state), Quantity::from(1_000_019_u32));
        obligation::check(&node.state, false);
    }
    deployed.invoke(&next, &validators, true);
    let call = validators[0].state.view().native_execution_tip().unwrap();
    let call_root = world_root(&validators[0].state).unwrap();
    assert_eq!(call.height(), 3);
    obligation::settle(&next, &validators);
    let final_tip = validators[0].state.view().native_execution_tip().unwrap();
    assert_eq!(final_tip.height(), 4);
    let final_root = world_root(&stop_for_review(validators)[0]).unwrap();
    assert_same_certified_blocks(&resumed, 4);
    drop(openings);
    let openings = recover();
    for (i, disk) in resumed.into_iter().enumerate() {
        let bytes = persisted_frames(&disk.kura, 4);
        assert_canonical_frames(&bytes);
        let disk = reopen(disk);
        let (state, prepared) = npos::replay(&next, &disk, false, world(&openings[i]));
        assert_eq!(state.view().native_execution_tip(), Some(final_tip));
        assert_eq!(world_root(&state).unwrap(), final_root);
        assert_eq!(balance(&state), Quantity::from(1_000_060_u32));
        deployed.assert_active(&state);
        deployed.assert_written(&state, Some(19));
        obligation::check(&state, true);
        {
            let view = state.view();
            let history = CertifiedChain::new(&view).unwrap();
            for (height, expected) in [(2, &roots[i]), (3, &successor_root), (4, &call_root)] {
                assert_eq!(
                    &history
                        .certified(height)
                        .unwrap()
                        .commitment()
                        .execution
                        .parent_world_state_root
                        .to_string(),
                    expected
                );
            }
        }
        assert_eq!(persisted_frames(&disk.kura, 4), bytes);
        assert_eq!(persisted_frames(&disks[i].kura, 3), frames[i]);
        release(state, prepared);
    }
    eprintln!(
        "TGEN_NPOS seats=4 donor={} genesis={} successor={} call={} settlement={}",
        tip.iroha_hash(),
        next.genesis.hash(),
        successor.iroha_hash(),
        call.iroha_hash(),
        final_tip.iroha_hash()
    );
    eprintln!(
        "TGEN_ROOTS original={} opening={} successor={} call={} settlement={} review={}",
        root,
        roots[0],
        successor_root,
        call_root,
        final_root,
        hex::encode(reviews[0].digest())
    );
}
