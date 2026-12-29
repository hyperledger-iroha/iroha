//! Citizen referenda on a certified chain: a signed genesis, signed transactions and real blocks.
//!
//! The recipes that contain citizen referenda and a governed change set must lead to the same
//! rules, and a node must restart from the blocks and the snapshots that such a root writes.

use std::{num::NonZeroUsize, sync::Arc};

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    Registrable as _,
    account::Account,
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    isi::governance::{RegisterCitizen, UnregisterCitizen},
    parameter::{CustomParameter, Parameter},
    prelude::Domain,
    sumeragi_finality::{
        FinalityValidator, SumeragiFinalityVerifier, world_state_selection_schema_v1,
    },
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::NumericSpec;

use super::*;
use crate::{
    runtime::{
        activate_additions_for_testing,
        catalog::{
            additions::CITIZEN_REFERENDA, citizen_referenda_genesis_parameter_v1,
            private_swap_genesis_parameter_v1, sccp_citizen_referenda_genesis_parameter_v1,
        },
        citizen_referenda_enabled, release_catalog,
    },
    state::{State, StateReadOnly as _, World},
    sumeragi::{
        finality::build_proof,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};

const REFERENDUM: &str = "park-lights-2026";
const BOND: u64 = 100;
const NOTICE: u64 = 2;

fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
}

fn id(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

fn ann() -> KeyPair {
    key(41)
}

fn ben() -> KeyPair {
    key(42)
}

/// Two people with one asset for bonds and votes, and the matching governance configuration.
fn config(
    foundation: Option<CustomParameter>,
    prepare: impl FnOnce(&mut World),
) -> TestChainConfig {
    let people = [ann(), ben()];
    let treasury = key(43);
    let domain = DomainId::try_new("civic", "universal").expect("domain ID");
    let asset = AssetDefinitionId::derive_from_components(
        domain.clone(),
        "vote".parse().expect("asset name"),
    );
    let mut world = World::with_assets(
        [Domain::new(domain).build(&id(&people[0]))],
        people
            .iter()
            .chain([&treasury])
            .map(|key| Account::new(id(key)).build(&id(key))),
        [
            // Conviction counts whole units, so the voting asset needs a fixed decimal scale.
            AssetDefinition::new(
                asset.clone(),
                "Vote",
                NumericSpec::integer(),
                AssetBalancePolicy::Global,
                None,
            )
            .build(&id(&people[0])),
        ],
        people.iter().map(|key| {
            Asset::new(
                AssetId::new(asset.clone(), id(key)),
                Quantity::from(1_000_u64),
            )
        }),
        [],
    );
    prepare(&mut world);
    let mut config = TestChainConfig::new(world, 1_000);
    config
        .genesis_parameters
        .extend(foundation.map(Parameter::Custom));
    config.governance = Some(Governance {
        voting_asset_id: asset.clone(),
        citizenship_asset_id: asset,
        citizenship_bond_amount: BOND.into(),
        citizenship_escrow_account: id(&treasury),
        bond_escrow_account: id(&treasury),
        slash_receiver_account: id(&treasury),
        min_bond_amount: 10_u64.into(),
        min_enactment_delay: NOTICE,
        window_span: 20,
        conviction_step_blocks: 5,
        max_conviction: 4,
        approval_threshold_q_num: 1,
        approval_threshold_q_den: 2,
        min_turnout: 1,
        plain_voting_enabled: true,
        ..Governance::default()
    });
    config
}

fn next_time(chain: &CertifiedTestChain) -> u64 {
    let tip = chain.committed(chain.height());
    tip.block().header().creation_time_ms + 1_000
}

/// Commit a block with one signed instruction. Returns why the ledger refused it, or `None`.
fn send(
    chain: &mut CertifiedTestChain,
    signer: &KeyPair,
    instruction: impl Into<InstructionBox>,
) -> Option<String> {
    let transaction = chain.sign(signer, [instruction.into()], next_time(chain));
    let accepted = chain.commit(vec![transaction]);
    let committed = chain.committed(chain.height());
    let (_, output) = committed
        .block()
        .network_execution_output_at(0)
        .expect("the transaction has an output");
    let refusal = output
        .result()
        .as_ref()
        .err()
        .map(|reason| format!("{reason:?}"));
    assert_eq!(accepted, [refusal.is_none()]);
    refusal
}

fn pass_blocks_to(chain: &mut CertifiedTestChain, height: u64) {
    while chain.height() < height {
        let time = next_time(chain);
        chain.commit_at(time, Vec::new());
    }
}

fn register(citizen: &KeyPair) -> RegisterCitizen {
    RegisterCitizen {
        owner: id(citizen),
        amount: BOND.into(),
    }
}

/// A creation that the next block can include.
fn create(chain: &CertifiedTestChain) -> CreateCitizenReferendumV1 {
    let start_height = chain.height() + 1 + NOTICE;
    CreateCitizenReferendumV1 {
        referendum_id: REFERENDUM.to_owned(),
        title: "Keep the park lights on".to_owned(),
        question: "Should the park lights stay on until midnight?".to_owned(),
        details_digest: Some(Hash::new("plan of the park")),
        start_height,
        end_height: start_height + 3,
    }
}

fn vote(voter: &KeyPair, direction: u8) -> CastPlainBallot {
    CastPlainBallot {
        referendum_id: REFERENDUM.to_owned(),
        owner: id(voter),
        amount: 40_u64.into(),
        duration_blocks: 5,
        direction,
    }
}

fn enabled(chain: &CertifiedTestChain) -> bool {
    citizen_referenda_enabled(chain.state().view().world().runtime_selection())
        .expect("a complete selection")
}

fn schema(chain: &CertifiedTestChain) -> Hash {
    world_state_selection_schema_v1(chain.state().view().world().runtime_selection())
        .expect("World schema")
}

fn referendum(state: &State) -> GovernanceReferendumRecord {
    state
        .view()
        .world()
        .governance_referenda()
        .get(REFERENDUM)
        .cloned()
        .expect("the referendum is recorded")
}

#[test]
fn a_network_accepts_a_creation_once_its_genesis_or_its_parliament_selects_the_addition() {
    let catalog = release_catalog().expect("release catalog");
    let recipe = citizen_referenda_genesis_parameter_v1().expect("compiled recipe");
    let mut schemas = Vec::new();
    for founded in [false, true] {
        let foundation = founded.then(|| recipe.clone());
        let mut chain =
            CertifiedTestChain::start(config(foundation, |_| ())).expect("signed genesis");
        let expected = if founded {
            &catalog
                .global_foundation(recipe.id())
                .expect("compiled foundation")
                .selection
        } else {
            &catalog.baseline
        };
        assert_eq!(
            chain.state().view().world().runtime_selection(),
            expected,
            "founded: {founded}"
        );
        assert_eq!(enabled(&chain), founded);
        assert_eq!(send(&mut chain, &ann(), register(&ann())), None);
        if !founded {
            // Without the recipe the instruction stays unknown until a change set installs it.
            let draft = create(&chain);
            let refusal = send(&mut chain, &ann(), draft).expect("the root does not bind it");
            assert!(
                refusal.contains(CreateCitizenReferendumV1::WIRE_ID),
                "{refusal}"
            );
            let time = next_time(&chain);
            chain.schedule_catalog_service_for_test(CITIZEN_REFERENDA.module, time);
            chain.commit_at(time, Vec::new());
            assert!(!enabled(&chain));
            chain.commit_at(time + 1_000, Vec::new());
            assert!(enabled(&chain));
        }
        let draft = create(&chain);
        assert_eq!(send(&mut chain, &ann(), draft.clone()), None);
        let created = referendum(chain.state());
        assert_eq!(
            (created.h_start, created.h_end),
            (draft.start_height, draft.end_height)
        );
        assert_eq!(created.status, GovernanceReferendumStatus::Proposed);
        assert_eq!(
            chain
                .state()
                .view()
                .world()
                .citizen_referenda()
                .get(REFERENDUM)
                .map(|row| (row.proposer.clone(), row.title.clone())),
            Some((id(&ann()), draft.title))
        );
        schemas.push(schema(&chain));
    }
    // Both roads install the same tables, so readers interpret both Worlds alike.
    assert_eq!(schemas[0], schemas[1]);
    assert_eq!(
        State::select_native_world_schema_v1(schemas[0]).expect("a qualified schema"),
        schemas[0]
    );
}

/// Every block of `chain`, checked by a client that knows only the signed genesis.
fn verify_every_block(chain: &CertifiedTestChain) {
    let validators = chain
        .validators()
        .iter()
        .map(|(peer, pop)| FinalityValidator {
            public_key: peer.public_key().clone(),
            proof_of_possession: pop.clone(),
        })
        .collect();
    let view = chain.state().view();
    let mut verifier = SumeragiFinalityVerifier::new(
        chain.genesis(),
        chain.state().chain_id_ref().as_ref(),
        validators,
    )
    .expect("genesis verifier");
    for height in 1..=chain.height() {
        verifier
            .verify(&build_proof(&view, height).expect("finality proof"))
            .expect("the block is final");
    }
}

#[test]
fn a_founded_network_carries_a_referendum_to_its_decision_and_replays_it() {
    let recipe = citizen_referenda_genesis_parameter_v1().expect("compiled recipe");
    carries_a_referendum_to_its_decision(&recipe);
}

/// The recipe of a network that a bridge operator founds.
#[test]
fn a_network_founded_with_sccp_and_referenda_carries_one_to_its_decision_and_replays_it() {
    let recipe = sccp_citizen_referenda_genesis_parameter_v1().expect("compiled recipe");
    carries_a_referendum_to_its_decision(&recipe);
}

fn carries_a_referendum_to_its_decision(recipe: &CustomParameter) {
    let start =
        || CertifiedTestChain::start(config(Some(recipe.clone()), |_| ())).expect("signed genesis");
    let mut chain = start();
    for citizen in [ann(), ben()] {
        assert_eq!(send(&mut chain, &citizen, register(&citizen)), None);
    }
    let draft = create(&chain);
    assert_eq!(send(&mut chain, &ann(), draft.clone()), None);
    pass_blocks_to(&mut chain, draft.start_height - 1);
    assert_eq!(send(&mut chain, &ben(), vote(&ben(), 0)), None);
    let raise = UpdatePlainConviction {
        referendum_id: REFERENDUM.to_owned(),
        owner: id(&ben()),
        amount: 90_u64.into(),
        duration_blocks: 5,
    };
    assert_eq!(send(&mut chain, &ben(), raise), None);
    let leave = UnregisterCitizen { owner: id(&ben()) };
    assert!(
        send(&mut chain, &ben(), leave.clone()).is_some(),
        "the open ballot holds the bond"
    );
    pass_blocks_to(&mut chain, draft.end_height + 1);
    let closed = referendum(chain.state());
    assert_eq!(closed.status, GovernanceReferendumStatus::Closed);
    let PlainVotingResultV1::Decided(decision) = &closed.plain_result else {
        panic!("a closed public referendum has a decision");
    };
    // floor(sqrt(90)) = 9, times two for one conviction step.
    assert_eq!((decision.approve, decision.reject), (18, 0));
    assert!(decision.approved);
    assert_eq!(send(&mut chain, &ben(), leave), None);

    verify_every_block(&chain);
    let mut restarted = start();
    restarted
        .replay_from(&chain)
        .expect("a restarted node executes the same blocks");
    assert_eq!(restarted.height(), chain.height());
    assert_eq!(
        restarted.state().view().native_execution_tip(),
        chain.state().view().native_execution_tip()
    );
    assert_eq!(referendum(restarted.state()), closed);
}

fn ballot(chain: &CertifiedTestChain, voter: &KeyPair) -> (u64, u64, u64, u8) {
    let view = chain.state().view();
    let locks = view
        .world()
        .governance_locks()
        .get(REFERENDUM)
        .expect("the referendum has ballots");
    let lock = locks.locks.get(&id(voter)).expect("the voter's ballot");
    let whole = |amount: &Quantity| amount.to_string().parse().expect("whole amount");
    (
        whole(&lock.amount),
        whole(&lock.slashed),
        lock.duration_blocks,
        lock.direction,
    )
}

/// The ballot rules that citizen referenda take over unchanged. A block keeps the slash of a
/// refused double vote, so only a real block shows it.
#[test]
fn a_change_of_direction_is_slashed_and_an_update_only_raises() {
    let recipe = citizen_referenda_genesis_parameter_v1().expect("compiled recipe");
    let mut chain =
        CertifiedTestChain::start(config(Some(recipe), |_| ())).expect("signed genesis");
    for citizen in [ann(), ben()] {
        assert_eq!(send(&mut chain, &citizen, register(&citizen)), None);
    }
    let mut draft = create(&chain);
    draft.end_height = draft.start_height + 11;
    assert_eq!(send(&mut chain, &ann(), draft.clone()), None);
    pass_blocks_to(&mut chain, draft.start_height - 1);
    let cast = |voter: &KeyPair, direction| CastPlainBallot {
        duration_blocks: 15,
        ..vote(voter, direction)
    };
    let update = |voter: &KeyPair, amount: u64, duration_blocks| UpdatePlainConviction {
        referendum_id: REFERENDUM.to_owned(),
        owner: id(voter),
        amount: amount.into(),
        duration_blocks,
    };
    let refused = |chain: &mut CertifiedTestChain, voter: &KeyPair, ballot: InstructionBox, why| {
        let refusal = send(chain, voter, ballot).expect("a refused ballot");
        assert!(refusal.contains(why), "expected `{why}`, got `{refusal}`");
    };

    assert_eq!(send(&mut chain, &ben(), cast(&ben(), 1)), None);
    refused(
        &mut chain,
        &ben(),
        cast(&ben(), 1).into(),
        "use UpdatePlainConviction",
    );
    for lower in [update(&ben(), 39, 15), update(&ben(), 40, 14)] {
        refused(&mut chain, &ben(), lower.into(), "cannot reduce");
        assert_eq!(ballot(&chain, &ben()), (40, 0, 15, 1));
    }
    assert_eq!(send(&mut chain, &ben(), update(&ben(), 90, 15)), None);
    assert_eq!(ballot(&chain, &ben()), (90, 0, 15, 1));

    assert_eq!(send(&mut chain, &ann(), cast(&ann(), 0)), None);
    refused(
        &mut chain,
        &ann(),
        cast(&ann(), 1).into(),
        "cannot change direction",
    );
    // A quarter of the bond, by the default double-vote rate, and the first choice stays.
    assert_eq!(ballot(&chain, &ann()), (30, 10, 15, 0));
    refused(
        &mut chain,
        &ann(),
        update(&ann(), 90, 15).into(),
        "prior restitution",
    );
    assert_eq!(
        referendum(chain.state()).status,
        GovernanceReferendumStatus::Open
    );
}

/// The real block path persists a direction-change slash even though the transaction fails.
#[test]
fn keyless_custody_is_activated_before_a_ballot_and_retained_for_slash_and_release() {
    use crate::runtime::{
        catalog::additions::CITIZEN_REFERENDA_KEYLESS, citizen_referenda_keyless_custody,
    };

    let mut founding = config(None, |_| ());
    let gov = founding.governance.as_mut().expect("governance");
    gov.voting_asset_id = Governance::default().voting_asset_id;
    let citizen_asset = gov.citizenship_asset_id.clone();
    assert_ne!(gov.voting_asset_id, citizen_asset);
    let mut chain = CertifiedTestChain::start(founding).expect("signed genesis");
    for citizen in [ann(), ben()] {
        assert_eq!(send(&mut chain, &citizen, register(&citizen)), None);
    }
    let time = next_time(&chain);
    chain.schedule_catalog_service_for_test(CITIZEN_REFERENDA_KEYLESS.module, time);
    chain.commit_at(time, Vec::new());
    assert!(!enabled(&chain));
    chain.commit_at(time + 1_000, Vec::new());
    assert!(enabled(&chain));
    let (escrow, receiver) =
        citizen_referenda_keyless_custody(chain.state().view().world().runtime_selection())
            .expect("complete selection")
            .expect("protocol custody");

    let draft = create(&chain);
    assert_eq!(send(&mut chain, &ann(), draft.clone()), None);
    let created = referendum(chain.state());
    let policy = created.plain_policy().unwrap();
    assert_eq!(policy.asset_definition_id, citizen_asset);
    assert_eq!(policy.asset_scale, 0);
    assert_eq!(policy.bond_escrow_account, escrow);
    assert_eq!(policy.slash_receiver_account, receiver);
    let balance = |chain: &CertifiedTestChain, account: &AccountId| {
        let id = AssetId::new(policy.asset_definition_id.clone(), account.clone());
        chain
            .state()
            .view()
            .world()
            .assets()
            .get(&id)
            .map_or_else(Quantity::zero, |asset| asset.clone().into_inner())
    };
    let treasury = id(&key(43));
    let voter = id(&ben());
    pass_blocks_to(&mut chain, draft.start_height - 1);
    assert_eq!(send(&mut chain, &ben(), vote(&ben(), 0)), None);
    assert_eq!(balance(&chain, &escrow), Quantity::from(40_u64));
    assert_eq!(balance(&chain, &receiver), Quantity::zero());
    assert_eq!(balance(&chain, &treasury), Quantity::from(2 * BOND));
    let refusal = send(&mut chain, &ben(), vote(&ben(), 1)).expect("direction change");
    assert!(refusal.contains("cannot change direction"), "{refusal}");
    assert_eq!(ballot(&chain, &ben()), (30, 10, 5, 0));
    assert_eq!(balance(&chain, &escrow), Quantity::from(30_u64));
    assert_eq!(balance(&chain, &receiver), Quantity::from(10_u64));
    pass_blocks_to(&mut chain, draft.start_height + 6);
    assert_eq!(balance(&chain, &voter), Quantity::from(1_000 - BOND - 10));
    assert_eq!(balance(&chain, &escrow), Quantity::zero());
    assert_eq!(balance(&chain, &receiver), Quantity::from(10_u64));
    assert_eq!(balance(&chain, &treasury), Quantity::from(2 * BOND));
}

/// A root outside the qualified World schema family runs, proves its blocks and restarts. The
/// family only tells a reader which typed meanings it can give to a complete World snapshot.
#[test]
fn consensus_and_restart_do_not_consult_the_qualified_schema_family() {
    let recipe = private_swap_genesis_parameter_v1().expect("compiled recipe");
    let start =
        || CertifiedTestChain::start(config(Some(recipe.clone()), |_| ())).expect("signed genesis");
    let mut chain = start();
    assert!(State::select_native_world_schema_v1(schema(&chain)).is_err());
    assert_eq!(send(&mut chain, &ann(), register(&ann())), None);
    verify_every_block(&chain);
    let mut restarted = start();
    restarted.replay_from(&chain).expect("replay");
    assert_eq!(
        restarted.state().view().native_execution_tip(),
        chain.state().view().native_execution_tip()
    );
}

/// Only a root that certifies its complete State restores a signed snapshot above genesis.
#[test]
fn a_signed_snapshot_restores_the_referendum_tables() {
    use crate::snapshot::{self, tests as fixtures};

    let config = config(None, |world| {
        crate::runtime::keyed_state::install_for_test(world);
        activate_additions_for_testing(world, CITIZEN_REFERENDA.module)
            .expect("select citizen referenda");
    });
    let mut chain = CertifiedTestChain::start(config).expect("signed genesis");
    assert!(enabled(&chain));
    assert_eq!(send(&mut chain, &ann(), register(&ann())), None);
    let draft = create(&chain);
    assert_eq!(send(&mut chain, &ann(), draft), None);

    let directory = tempfile::tempdir().expect("snapshot directory");
    let signer = key(44);
    let chunk = NonZeroUsize::new(1024).expect("nonzero chunk size");
    snapshot::try_write_snapshot(chain.state(), directory.path(), &signer, chunk)
        .expect("write a signed snapshot");
    let written = snapshot::canonical_state_snapshot_bytes(chain.state());
    let height = chain.height();
    // The successor certifies the State that the snapshot holds.
    let time = next_time(&chain);
    chain.commit_at(time, Vec::new());
    let mut restored = fixtures::strict_snapshot_read_for_custody_test(
        directory.path(),
        chain.state(),
        chain.kura(),
        &signer,
        &fixtures::snapshot_read_budget_for_testing(),
        &|_| Ok(()),
    )
    .expect("restore the signed snapshot");
    fixtures::authenticate_native_snapshot(chain.state(), &mut restored);
    let restored: Arc<State> = Arc::from(restored);
    assert_eq!(restored.committed_height() as u64, height);
    assert_eq!(snapshot::canonical_state_snapshot_bytes(&restored), written);
    let view = restored.view();
    let world = view.world();
    assert!(citizen_referenda_enabled(world.runtime_selection()).expect("selection"));
    assert_eq!(
        world
            .citizen_referendum_proposers()
            .get(&id(&ann()))
            .map(String::as_str),
        Some(REFERENDUM)
    );
    assert_eq!(
        world.citizen_referenda().get(REFERENDUM),
        chain
            .state()
            .view()
            .world()
            .citizen_referenda()
            .get(REFERENDUM)
    );
    drop(view);
    assert_eq!(
        referendum(&restored).status,
        GovernanceReferendumStatus::Proposed
    );
}
