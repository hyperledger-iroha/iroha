//! The governed ML-DSA-65 voting change on a network founded on BLS-normal alone.
//!
//! The chain has the shape of a network whose committed key algorithms were settled before
//! ML-DSA-65 voting existed: NPoS, four bonded BLS-normal validators, and a committed list that
//! names BLS-normal only. Every step is a signed, paid and certified transaction
//! (`specs/sumeragi.md` §10).

use super::*;
use crate::{
    smartcontracts::isi::world::isi::{
        prepare_staking_peer_identity_with_pop, register_peer_identity_with_pop,
    },
    state::{StateTransaction, World},
    sumeragi::test_chain::staking_fixture_policy,
};
use iroha_data_model::{
    consensus::ConsensusKeyRole,
    nexus::{PublicLaneValidatorStatus, ValidatorCommitteeTransitionV1},
    parameter::system::{SumeragiConsensusMode, SumeragiParameters},
    sumeragi::epoch::{VOTING_UPGRADE_VERSION, ValidatorVotingUpgradeV1},
};

/// Epoch `e` covers heights `LENGTH * e + 1` to `LENGTH * (e + 1)`.
const LENGTH: u64 = 20;
/// The selecting epoch E. The order executes in epoch 0, so this is the earliest one.
const SELECTION: u64 = 1;
/// The last height of E. It elects the ML-DSA-65 seats.
const ELECTION: u64 = LENGTH * (SELECTION + 1);
/// H, the last height of E+1 and the last one the BLS-normal committee certifies.
const HANDOFF: u64 = ELECTION + LENGTH;
/// What the consensus key check says about ML-DSA-65 when only the committed list applies.
const LIST_REFUSAL: &str = "consensus key algorithm ml-dsa is not allowed; allowed: [bls_normal]";
/// What staking admission says about a suite that neither votes nor is ordered.
const SUITE_REFUSAL: &str = "incumbent signing suite or a scheduled upgrade";

fn upgrade_policy() -> SumeragiNposParameters {
    SumeragiNposParameters {
        epoch_length_blocks: std::num::NonZeroU64::new(LENGTH).unwrap(),
        max_validators: 7,
        evidence_horizon_blocks: 4,
        slashing_delay_blocks: 2,
        ..SumeragiNposParameters::default()
    }
}

/// Test-only consensus keys in canonical peer order.
fn sorted_keys(seeds: std::ops::Range<u8>, algorithm: Algorithm) -> Vec<KeyPair> {
    let mut keys = seeds
        .map(|seed| KeyPair::try_from_seed(vec![seed; 32], algorithm).unwrap())
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| PeerId::new(key.public_key().clone()));
    keys
}

/// The four ML-DSA-65 seats this upgrade installs. Validator `i` belongs to `operator(i)`.
fn target_keys() -> Vec<KeyPair> {
    sorted_keys(0xA0..0xA4, Algorithm::MlDsa)
}

/// The validator account behind founding BLS-normal seat `index`.
fn founder(index: usize) -> KeyPair {
    if index == 2 {
        // The shared genesis fixture registers this seat.
        return super::super::original_validator_account_key();
    }
    KeyPair::from_seed(
        vec![0x60 + u8::try_from(index).unwrap(); 32],
        Algorithm::Ed25519,
    )
}

/// An account that joins the staking market later.
fn newcomer(index: usize) -> KeyPair {
    KeyPair::from_seed(
        vec![0x90 + u8::try_from(index).unwrap(); 32],
        Algorithm::Ed25519,
    )
}

fn escrow() -> AssetId {
    let xor = upgrade_policy().xor_asset_definition_id;
    let owner = staking_fixture_policy(xor.clone()).stake_escrow_account_id;
    AssetId::new(xor, owner)
}

fn found_network() -> CertifiedTestChain {
    let policy = upgrade_policy();
    policy.validate().expect("bounded upgrade fixture policy");
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    config
        .genesis_parameters
        .push(Parameter::Custom(policy.clone().into_custom_parameter()));
    fund_signed_genesis_for(&mut config, policy.epoch_length_blocks);
    let bond = Quantity::from(10_000_u64);
    for (index, key) in keys().iter().enumerate().filter(|(index, _)| *index != 2) {
        let account = AccountId::new(founder(index).public_key().clone());
        let source = AssetId::new(policy.xor_asset_definition_id.clone(), account.clone());
        config.genesis_instructions.extend([
            Register::account(Account::new(account.clone())).into(),
            Mint::asset_quantity(20_000_u64, source.clone()).into(),
            RegisterPublicLaneValidator {
                lane_id: LaneId::SINGLE,
                validator: account.clone(),
                peer_id: PeerId::new(key.public_key().clone()),
                stake_account: account,
                initial_stake: bond.clone(),
                metadata: iroha_model_base::metadata::Metadata::default(),
                monetary_plan: PublicLaneMonetaryPlanV1::genesis_registration(
                    source,
                    escrow(),
                    bond.clone(),
                ),
            }
            .into(),
        ]);
    }
    for index in 0..6 {
        let account = AccountId::new(newcomer(index).public_key().clone());
        let xor = policy.xor_asset_definition_id.clone();
        config.genesis_instructions.extend([
            Register::account(Account::new(account.clone())).into(),
            Mint::asset_quantity(20_000_u64, AssetId::new(xor, account)).into(),
        ]);
    }
    config
        .world
        .set_sumeragi_for_testing(SumeragiParameters {
            key_allowed_algorithms: vec![Algorithm::BlsNormal],
            ..SumeragiParameters::default()
        })
        .expect("a founding list that names BLS-normal only");
    let chain = CertifiedTestChain::start(config).unwrap();
    assert!(
        chain
            .genesis()
            .output_results()
            .all(|result| result.as_ref().is_ok())
    );
    assert_founding_list(&chain);
    assert_eq!(committee(&chain, 2), peers(&keys()));
    chain
}

fn assert_founding_list(chain: &CertifiedTestChain) {
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .sumeragi()
            .key_allowed_algorithms,
        [Algorithm::BlsNormal],
        "no step may change the committed list"
    );
}

fn peers(keys: &[KeyPair]) -> Vec<PeerId> {
    keys.iter()
        .map(|key| PeerId::new(key.public_key().clone()))
        .collect()
}

/// The committee authorized to certify `height`.
fn committee(chain: &CertifiedTestChain, height: u64) -> Vec<PeerId> {
    chain
        .certificate_context(height)
        .committee
        .into_iter()
        .map(|seat| seat.validator)
        .collect()
}

fn transition(chain: &CertifiedTestChain, epoch: u64) -> ValidatorCommitteeTransitionV1 {
    chain
        .state()
        .view()
        .world()
        .validator_committee_transitions()
        .get(&epoch)
        .expect("a retained committee preparation")
        .clone()
}

/// Run `check` on the state the next block starts from, and publish nothing.
fn on_next_block<R>(
    chain: &CertifiedTestChain,
    check: impl FnOnce(&mut StateTransaction<'_, '_>) -> R,
) -> R {
    let header = iroha_data_model::block::BlockHeader::new(
        std::num::NonZeroU64::new(chain.height() + 1).unwrap(),
        chain.state().view().latest_block_hash(),
        None,
        chain.committed(chain.height()).block_time_ms() + 1,
        0,
    );
    let mut block = chain.state().block(header);
    let mut transaction = block.transaction_for_callback_testing();
    check(&mut transaction)
}

/// The consensus key check alone, for a bonded candidate.
fn candidate_key(chain: &CertifiedTestChain, key: &KeyPair) -> Result<(), String> {
    on_next_block(chain, |transaction| {
        prepare_staking_peer_identity_with_pop(
            PeerId::new(key.public_key().clone()),
            iroha_crypto::consensus_pop_prove(key.private_key()).unwrap(),
            None,
            None,
            ConsensusKeyRole::Validator,
            "voting upgrade test",
            transaction,
        )
        .map(|_| ())
        .map_err(|error| format!("{error:?}"))
    })
}

/// The same check for an administrator's peer registration, which carries no bond.
fn unbonded_key(chain: &CertifiedTestChain, key: &KeyPair) -> Result<(), String> {
    on_next_block(chain, |transaction| {
        register_peer_identity_with_pop(
            PeerId::new(key.public_key().clone()),
            iroha_crypto::consensus_pop_prove(key.private_key()).unwrap(),
            None,
            None,
            ConsensusKeyRole::Validator,
            "voting upgrade test",
            transaction,
        )
        .map_err(|error| format!("{error:?}"))
    })
}

/// Both checks accept BLS-normal, and only the committed list decides about ML-DSA-65.
fn assert_only_the_list_applies(chain: &CertifiedTestChain) {
    let bls = KeyPair::from_seed(vec![0xD0; 32], Algorithm::BlsNormal);
    let ml_dsa = KeyPair::try_from_seed(vec![0xD1; 32], Algorithm::MlDsa).unwrap();
    for check in [candidate_key, unbonded_key] {
        check(chain, &bls).expect("the list names BLS-normal");
        let error = check(chain, &ml_dsa).unwrap_err();
        assert!(error.contains(LIST_REFUSAL), "{error}");
    }
}

/// Submit one bonded candidate. `refused` names the reason it must fail with.
fn bond_candidate(
    chain: &mut CertifiedTestChain,
    owner: &KeyPair,
    key: &KeyPair,
    activation_height: u64,
    refused: Option<&str>,
) {
    let account = AccountId::new(owner.public_key().clone());
    let plan = PublicLaneMonetaryPlanV1 {
        network_scope: PublicLaneMonetaryScopeV1::Network(chain.network_id()),
        valid_until_height: chain.height() + 5,
        source_asset: AssetId::new(escrow().definition().clone(), account.clone()),
        destination_asset: escrow(),
        amount: Quantity::from(1_000_u64),
        precondition: PublicLaneMonetaryPreconditionV1::Registration(
            PublicLaneMonetaryRegistrationV1 { activation_height },
        ),
    };
    let registration = RegisterPublicLaneValidator {
        lane_id: LaneId::SINGLE,
        validator: account.clone(),
        peer_id: PeerId::new(key.public_key().clone()),
        stake_account: account,
        initial_stake: plan.amount.clone(),
        metadata: iroha_model_base::metadata::Metadata::default(),
        monetary_plan: plan.clone(),
    };
    let authorization = PublicLaneCandidateAuthorization::new(
        chain.network_id(),
        registration.clone(),
        activation_height,
    );
    let candidate = RegisterPublicLaneCandidate {
        registration,
        activation_height,
        proof_of_possession: iroha_crypto::consensus_pop_prove(key.private_key()).unwrap(),
        peer_signature: SignatureOf::try_new(key.private_key(), &authorization).unwrap(),
    };
    let signed = paid(chain, owner, candidate.into());
    let principal = refused.is_none().then_some((&plan, true));
    commit_checked(chain, &signed, refused, principal, ControlWitness::empty());
}

/// Publish a voting order for `selection_epoch`. `refused` names the reason it must fail with.
fn order(
    chain: &mut CertifiedTestChain,
    author: &KeyPair,
    selection_epoch: u64,
    refused: Option<&str>,
) {
    let order = ValidatorVotingUpgradeV1 {
        network_id: chain.network_id(),
        selection_epoch,
        source: Algorithm::BlsNormal,
        target: Algorithm::MlDsa,
    };
    let instruction = SetParameter::new(Parameter::Custom(order.into_custom_parameter().unwrap()));
    let signed = paid(chain, author, instruction.into());
    commit_checked(chain, &signed, refused, None, ControlWitness::empty());
}

struct Upgraded {
    chain: CertifiedTestChain,
    /// The founding committee's beacon.
    founding: Beacon,
    /// The elected ML-DSA-65 committee's beacon.
    target: Beacon,
}

/// Order the upgrade, bond and elect four ML-DSA-65 seats, install their beacon and record
/// `ready` readiness proofs. Stops inside E+1, before H.
fn prepare_upgrade(ready: usize) -> Upgraded {
    let mut chain = found_network();
    let founders = keys();
    let targets = target_keys();
    for key in &targets {
        chain.provision_candidate_custody(key).unwrap();
    }
    let id = Hash::new(b"voting upgrade founding beacon").into();
    let founding = make_beacon(&chain, &founders, 0, id, id, 1);
    advance(&mut chain, 5, &founding);
    install_beacon(&mut chain, &founding, &founders);

    // Without an order the network behaves exactly as its founding list says.
    assert_only_the_list_applies(&chain);
    bond_candidate(
        &mut chain,
        &operator(0),
        &targets[0],
        2 * LENGTH + 1,
        Some(SUITE_REFUSAL),
    );

    order(
        &mut chain,
        &operator(0),
        SELECTION,
        Some("CanSetParameters"),
    );
    order(&mut chain, &administrator(), SELECTION, None);
    let ordered = chain.height();
    assert_eq!(HANDOFF, LENGTH * ((ordered - 1) / LENGTH + 3));
    order(
        &mut chain,
        &administrator(),
        SELECTION + 1,
        Some("overlapping NPoS voting upgrade"),
    );

    // From the order through E a bonded candidate may bring either suite. An unbonded peer
    // registration stays bound to the list.
    let probe = KeyPair::try_from_seed(vec![0xD1; 32], Algorithm::MlDsa).unwrap();
    candidate_key(&chain, &probe).expect("the live order admits its target");
    let error = unbonded_key(&chain, &probe).unwrap_err();
    assert!(error.contains(LIST_REFUSAL), "{error}");
    bond_candidate(
        &mut chain,
        &newcomer(0),
        &KeyPair::from_seed(vec![0xD2; 32], Algorithm::BlsNormal),
        2 * LENGTH + 1,
        None,
    );
    advance(&mut chain, LENGTH, &founding);
    assert_eq!(
        transition(&chain, 2).preparation.version,
        1,
        "an election before E keeps the incumbent suite"
    );
    for (index, key) in targets.iter().enumerate() {
        bond_candidate(&mut chain, &operator(index), key, HANDOFF + 1, None);
    }
    assert_eq!(committee(&chain, chain.height() + 1), peers(&founders));

    advance(&mut chain, ELECTION, &founding);
    let preparation = transition(&chain, SELECTION + 2).preparation;
    assert_eq!(preparation.version, VOTING_UPGRADE_VERSION);
    assert_eq!(preparation.first_height, HANDOFF + 1);
    assert_eq!(
        preparation
            .committee
            .iter()
            .map(|seat| seat.validator.clone())
            .collect::<Vec<_>>(),
        peers(&targets),
        "the draw at E ranks ML-DSA-65 candidates only"
    );

    // The order admits its target through E and not one height longer.
    assert_only_the_list_applies(&chain);

    let start = chain.height() + 1;
    let target = make_beacon(
        &chain,
        &targets,
        preparation.authority_generation,
        preparation.beacon_session_id().unwrap(),
        preparation.transition_id().unwrap(),
        start,
    );
    advance(&mut chain, start + 3, &founding);
    install_beacon(&mut chain, &target, &founders);
    let beacon = InstalledBeaconEpochBindingV1 {
        session_id: target.session.record().session_id,
        transcript_hash: target.session.record().transcript_hash,
    };
    committee_operation(
        &mut chain,
        &operator(0),
        ValidatorCommitteeOperationV1::PrepareCredentials(PrepareValidatorCommitteeCredentialsV1 {
            transition_id: preparation.transition_id().unwrap(),
            target_epoch: SELECTION + 2,
            credentials: ValidatorCommitteeCredentialsV1 { beacon },
        }),
    );
    let prepared = transition(&chain, SELECTION + 2);
    let generation = preparation.generation();
    for index in 0..ready {
        let seat = u32::try_from(index).unwrap();
        let context = prepared.readiness_context(seat).unwrap();
        let readiness = ValidatorCommitteeSeatReadinessV1 {
            validator_index: seat,
            beacon: prove_global_threshold_beacon_seat_readiness_v1(
                &target.signers[index],
                &target.session,
                &generation,
                &context,
            )
            .unwrap(),
        };
        committee_operation(
            &mut chain,
            &operator(index),
            ValidatorCommitteeOperationV1::AdmitSeat(AdmitValidatorCommitteeSeatV1 {
                transition_id: preparation.transition_id().unwrap(),
                target_epoch: SELECTION + 2,
                readiness,
            }),
        );
    }
    bond_candidate(
        &mut chain,
        &newcomer(1),
        &probe,
        HANDOFF + LENGTH + 1,
        Some(SUITE_REFUSAL),
    );
    assert!(chain.height() < HANDOFF - 1);
    Upgraded {
        chain,
        founding,
        target,
    }
}

fn committee_operation(
    chain: &mut CertifiedTestChain,
    owner: &KeyPair,
    operation: ValidatorCommitteeOperationV1,
) {
    let instruction = SetParameter::new(Parameter::Custom(operation.into_custom_parameter()));
    let signed = paid(chain, owner, instruction.into());
    commit_checked(chain, &signed, None, None, ControlWitness::empty());
}

fn status(chain: &CertifiedTestChain, owner: &KeyPair) -> PublicLaneValidatorStatus {
    let key = (LaneId::SINGLE, AccountId::new(owner.public_key().clone()));
    chain
        .state()
        .view()
        .world()
        .public_lane_validators()
        .get(&key)
        .expect("a bonded validator")
        .status
}

fn on_consensus_stack(name: &str, scenario: fn()) {
    crate::sumeragi::threads::sumeragi_thread_builder(name)
        .spawn(scenario)
        .unwrap()
        .join()
        .unwrap();
}

/// The incumbent clause of the key check relies on this: a suite outside the list cannot vote from
/// genesis, so only a certified handoff can make it the incumbent.
#[test]
fn genesis_cannot_seat_a_suite_outside_its_own_list() {
    let found = |algorithms: Vec<Algorithm>| {
        let mut config = TestChainConfig::new(World::new(), 1_000);
        config.validator_keys = Some(target_keys());
        config
            .world
            .set_sumeragi_for_testing(SumeragiParameters {
                key_allowed_algorithms: algorithms,
                ..SumeragiParameters::default()
            })
            .unwrap();
        CertifiedTestChain::start(config)
    };
    let refused = found(vec![Algorithm::BlsNormal])
        .err()
        .expect("the list binds every genesis seat");
    assert!(format!("{refused:?}").contains(LIST_REFUSAL), "{refused:?}");
    found(vec![Algorithm::BlsNormal, Algorithm::MlDsa]).expect("a listed suite may vote");
}

#[test]
fn a_network_founded_on_bls_alone_hands_its_votes_to_ml_dsa_and_keeps_open_staking() {
    on_consensus_stack("voting-upgrade-handoff", || {
        let Upgraded {
            mut chain,
            founding,
            target,
        } = prepare_upgrade(4);
        let founders = keys();
        let targets = target_keys();
        advance(&mut chain, HANDOFF, &founding);
        let outcome = transition(&chain, SELECTION + 2).outcome.unwrap();
        assert_eq!(outcome.decision, ValidatorEpochDecisionV1::Activate);
        assert_eq!(outcome.version, VOTING_UPGRADE_VERSION);
        assert_eq!(committee(&chain, HANDOFF), peers(&founders));

        // The first height after H carries a quorum of ML-DSA-65 votes.
        advance(&mut chain, HANDOFF + 1, &target);
        assert_eq!(committee(&chain, HANDOFF + 1), peers(&targets));
        assert_eq!(
            chain.certificate_context(HANDOFF + 1).validator_algorithm(),
            Ok(Algorithm::MlDsa)
        );

        // The founding bonds and records outlive the seats.
        for index in 0..4 {
            assert_eq!(
                status(&chain, &founder(index)),
                PublicLaneValidatorStatus::Active
            );
        }

        // Staking stays open under the suite the certified handoff installed. The list never
        // named it, and an unbonded registration still answers to the list alone.
        assert_founding_list(&chain);
        let probe = KeyPair::try_from_seed(vec![0xD1; 32], Algorithm::MlDsa).unwrap();
        candidate_key(&chain, &probe).expect("the incumbent suite is admitted");
        let error = unbonded_key(&chain, &probe).unwrap_err();
        assert!(error.contains(LIST_REFUSAL), "{error}");
        let late = sorted_keys(0xB0..0xB3, Algorithm::MlDsa);
        let later_epoch = HANDOFF + 2 * LENGTH + 1;
        for (index, key) in late.iter().enumerate() {
            bond_candidate(&mut chain, &newcomer(index + 2), key, later_epoch, None);
        }
        bond_candidate(
            &mut chain,
            &newcomer(5),
            &KeyPair::from_seed(vec![0xD3; 32], Algorithm::BlsNormal),
            later_epoch,
            Some(SUITE_REFUSAL),
        );
        advance(&mut chain, HANDOFF + LENGTH, &target);
        let mut elected = [targets, late].concat();
        elected.sort_by_key(|key| PeerId::new(key.public_key().clone()));
        let later = transition(&chain, SELECTION + 4).preparation;
        assert_eq!(later.version, 1);
        assert_eq!(
            later
                .committee
                .iter()
                .map(|seat| seat.validator.clone())
                .collect::<Vec<_>>(),
            peers(&elected),
            "validators that joined after the handoff are elected"
        );

        // A second node reaches the same state from genesis, verifying every certificate.
        let mut replay = found_network();
        replay.replay_from(&chain).unwrap();
        assert_eq!(replay.height(), chain.height());
        assert_eq!(money(&replay), money(&chain));
        assert_eq!(
            replay.committed(replay.height()).result(),
            chain.committed(chain.height()).result()
        );
    });
}

#[test]
fn one_missing_seat_cancels_the_voting_change_and_a_new_order_reopens_it() {
    on_consensus_stack("voting-upgrade-cancel", || {
        let Upgraded {
            mut chain,
            founding,
            target: _,
        } = prepare_upgrade(3);
        let founders = keys();
        order(
            &mut chain,
            &administrator(),
            SELECTION + 3,
            Some("overlapping NPoS voting upgrade"),
        );
        advance(&mut chain, HANDOFF, &founding);
        let outcome = transition(&chain, SELECTION + 2).outcome.unwrap();
        assert_eq!(outcome.decision, ValidatorEpochDecisionV1::RetainAndCancel);
        assert_eq!(outcome.version, 1);

        // BLS-normal keeps voting, the election does not retry, and the exception stays closed.
        advance(&mut chain, HANDOFF + 1, &founding);
        assert_eq!(committee(&chain, HANDOFF + 1), peers(&founders));
        assert_eq!(transition(&chain, SELECTION + 3).preparation.version, 1);
        assert_only_the_list_applies(&chain);
        for index in 0..4 {
            assert_eq!(
                matches!(
                    status(&chain, &operator(index)),
                    PublicLaneValidatorStatus::AwaitingReadiness(_)
                ),
                index == 3,
                "only the seat without a proof is suspended"
            );
        }

        order(&mut chain, &administrator(), SELECTION + 3, None);
        let probe = KeyPair::try_from_seed(vec![0xD1; 32], Algorithm::MlDsa).unwrap();
        candidate_key(&chain, &probe).expect("a new order admits its target again");
        assert_founding_list(&chain);
    });
}
