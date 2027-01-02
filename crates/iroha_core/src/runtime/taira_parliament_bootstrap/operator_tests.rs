//! A network founded after 4978 and 2536 activates Parliament through the operator its signed
//! genesis fixed. The operator alone decides nothing: all four validators sign the plan too.

use std::num::NonZeroU64;

use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::{
    account::Account,
    governance::anonymous_ballot::TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
    isi::Register,
    parameter::{CustomParameter, Parameter},
    runtime::{
        lifecycle::{ChangeSetRecordV1, RuntimeNoticeV1, SupportAttestationV1},
        taira_parliament_bootstrap::{
            TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1, TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
        },
    },
    transaction::SignedTransaction,
};

use super::*;
use crate::{
    runtime::{
        catalog::{self, additions::PARLIAMENT_ANONYMOUS},
        sorafs_repair::{TAIRA_CHAIN, TAIRA_NETWORK},
        taira_activation::{fixture_deployment, queue_admits},
    },
    smartcontracts::isi::sccp::{
        self,
        forgery::tests::{keys as seat_keys, ml_dsa_voters},
        test_support::{signed_mldsa_sccp_chain, signed_sccp_chain},
    },
    state::{State, StateReadOnly as _, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};

const EFFECTIVE_AFTER: u64 = 6;
const CADENCE: NonZeroU64 = NonZeroU64::new(1_000).unwrap();

fn operator() -> KeyPair {
    KeyPair::from_seed(vec![0x21; 32], Algorithm::Ed25519)
}

fn stranger() -> KeyPair {
    KeyPair::from_seed(vec![0x22; 32], Algorithm::Ed25519)
}

fn id(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

/// The fixture key of one seat. Both foundings have SCCP. [`signed_sccp_chain`] votes with BLS,
/// [`signed_mldsa_sccp_chain`] with ML-DSA-65 and with the same BLS keys as its outbound seats.
fn validator(seat: &PublicKey) -> KeyPair {
    seat_keys()
        .into_iter()
        .chain(ml_dsa_voters())
        .find(|key| key.public_key() == seat)
        .expect("fixture validator")
}

/// What the signed genesis adds: the operator, one recipe and two ordinary accounts.
fn genesis(operator: &KeyPair, recipe: CustomParameter) -> impl FnOnce(&mut TestChainConfig) {
    let operator = Parameter::Custom(sccp_operator::custom_parameter(&id(operator)).unwrap());
    move |config| {
        config.chain_id = ChainId::from(TAIRA_CHAIN);
        config
            .genesis_parameters
            .extend([operator, Parameter::Custom(recipe)]);
        config.genesis_instructions.extend(
            [self::operator(), stranger()]
                .map(|key| Register::account(Account::new(id(&key))).into()),
        );
    }
}

/// A signed genesis with the recipe of the new network for BLS voters: bridges, private payments,
/// both vault rules and application polls.
fn founded(operator: &KeyPair) -> CertifiedTestChain {
    let recipe = catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1().unwrap();
    signed_sccp_chain(CADENCE, genesis(operator, recipe))
}

/// A signed genesis with Taira's recipe for validators that vote with ML-DSA-65: the polls accept
/// only ML-DSA-65 accounts, and anyone may register an SCCP token. The operator keeps its Ed25519
/// key.
fn founded_mldsa(operator: &KeyPair) -> CertifiedTestChain {
    let recipe =
        catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1().unwrap();
    signed_mldsa_sccp_chain(CADENCE, genesis(operator, recipe))
}

fn plan(chain: &CertifiedTestChain) -> TairaParliamentBootstrapPlanV1 {
    let view = chain.state().view();
    let change_set = crate::runtime::draft_addition(
        view.world(),
        chain.network_id(),
        PARLIAMENT_ANONYMOUS.module,
        chain.height() + EFFECTIVE_AFTER,
        [0x42; 32],
    )
    .expect("the founding recipe has a Parliament successor");
    TairaParliamentBootstrapPlanV1 {
        version: TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
        chain_id: view.chain_id.clone(),
        network_id: chain.network_id(),
        operation_id: [0x43; 32],
        change_set,
        notice: RuntimeNoticeV1 {
            blocks: 1,
            ms: 0,
            approval_cushion_ms: 0,
        },
        committee: crate::state::threshold_key_lifecycle_roster_v1(
            view.world(),
            chain.height() + 1,
        )
        .expect("roster")
        .iter()
        .map(|peer| peer.public_key().clone())
        .collect::<Vec<_>>()
        .try_into()
        .expect("four validators"),
        expires_at_unix_ms: u64::MAX,
        authorization_digest: GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        release_digest: [0x44; 32],
        source_closure_digest: [0x45; 32],
        runtime_proposer: id(&operator()),
    }
}

/// Sign without plan validation, so that a wrong plan still has four real signatures.
fn certify(plan: TairaParliamentBootstrapPlanV1) -> TairaParliamentBootstrapCertificateV1 {
    let bytes = [
        TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1,
        norito::encode_canonical(&plan)
            .expect("plan frame")
            .as_slice(),
    ]
    .concat();
    let signatures = plan
        .committee
        .each_ref()
        .map(|seat| Signature::new(validator(seat).private_key(), &bytes));
    TairaParliamentBootstrapCertificateV1 { plan, signatures }
}

fn transaction(
    chain: &CertifiedTestChain,
    sender: &KeyPair,
    certificate: TairaParliamentBootstrapCertificateV1,
) -> SignedTransaction {
    let now = chain
        .state()
        .view()
        .native_execution_tip()
        .expect("tip")
        .creation_time_ms();
    chain.sign(
        sender,
        [ScheduleTairaParliamentBootstrapV1 { certificate }.into()],
        now,
    )
}

fn admitted(
    chain: &CertifiedTestChain,
    sender: &KeyPair,
    certificate: TairaParliamentBootstrapCertificateV1,
) -> bool {
    queue_admits(
        &chain.state().view(),
        &transaction(chain, sender, certificate),
    )
}

/// The authority the retained certificate carries at this height.
fn authority(chain: &CertifiedTestChain) -> Option<ParliamentNetworkBootstrapV1> {
    let view = chain.state().view();
    purpose_authority(
        view.world(),
        &view.chain_id,
        chain.network_id(),
        chain.height(),
    )
    .expect("readable State")
}

#[test]
fn the_operator_with_all_four_validators_activates_parliament_on_a_new_network() {
    activates_parliament(founded(&operator()), Algorithm::BlsNormal);
}

#[test]
fn validators_that_vote_with_ml_dsa_activate_parliament_the_same_way() {
    activates_parliament(founded_mldsa(&operator()), Algorithm::MlDsa);
}

fn activates_parliament(mut chain: CertifiedTestChain, votes: Algorithm) {
    let good = plan(&chain);
    for seat in &good.committee {
        assert_eq!(seat.try_algorithm().unwrap(), votes);
    }
    assert!(sccp::params::exists(chain.state().view().world()));
    assert!(!is_deployment(&good.chain_id, good.network_id));
    assert!(admitted(&chain, &operator(), certify(good.clone())));

    // Without the operator's own transaction nothing happens.
    assert!(!admitted(&chain, &stranger(), certify(good.clone())));
    // The plan must name the operator, this rule and the committed roster.
    for change in [
        |plan: &mut TairaParliamentBootstrapPlanV1| plan.runtime_proposer = id(&stranger()),
        |plan: &mut TairaParliamentBootstrapPlanV1| {
            plan.authorization_digest = TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1;
        },
        |plan: &mut TairaParliamentBootstrapPlanV1| plan.committee.swap(0, 1),
        |plan: &mut TairaParliamentBootstrapPlanV1| {
            plan.change_set.transitions.pop();
        },
        |plan: &mut TairaParliamentBootstrapPlanV1| plan.expires_at_unix_ms = 1,
    ] {
        let mut wrong = good.clone();
        change(&mut wrong);
        assert!(!admitted(&chain, &operator(), certify(wrong)));
    }
    // Three validators are not enough, whichever one is missing.
    for seat in 0..4 {
        let mut incomplete = certify(good.clone());
        incomplete.signatures[seat] = incomplete.signatures[(seat + 1) % 4].clone();
        assert!(!admitted(&chain, &operator(), incomplete));
    }
    // An admitted stranger would change nothing either: the executed block refuses it.
    let refused = transaction(&chain, &stranger(), certify(good.clone()));
    assert_eq!(chain.commit(vec![refused]), [false]);
    assert!(
        retained(chain.state().view().world())
            .expect("readable")
            .is_none()
    );

    let certificate = certify(plan(&chain));
    let change = certificate.plan.change_set.clone();
    let signed = transaction(&chain, &operator(), certificate.clone());
    assert!(queue_admits(&chain.state().view(), &signed));
    assert_eq!(chain.commit(vec![signed]), [true]);
    assert_eq!(authority(&chain), None, "scheduling grants nothing");

    attest(&chain, &change, &certificate.plan.committee);
    while chain.height() < change.effective_height {
        chain.commit(Vec::new());
    }

    let plan_id = certificate.plan.id().unwrap();
    assert_eq!(
        authority(&chain),
        Some(ParliamentNetworkBootstrapV1 {
            authorization_digest: GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
            plan: plan_id,
        })
    );
    let view = chain.state().view();
    let selection = view.world().runtime_selection().clone();
    assert_eq!(selection.id().unwrap(), change.successor);
    assert!(crate::runtime::parliament_anonymous_installed(&selection).unwrap());
    // Everything the genesis recipe switched on is still on.
    assert!(sccp::params::exists(view.world()));
    assert!(crate::runtime::application_polls_enabled(&selection).unwrap());
    assert_eq!(
        crate::runtime::vault_deposit_query::access(&selection, chain.height()),
        crate::runtime::vault_deposit_query::Access::Enabled
    );
    assert!(
        view.world()
            .parameters()
            .custom()
            .contains_key(sccp_operator::parameter_id())
    );
    drop(view);
    chain
        .state()
        .verify_world_state_accumulator()
        .expect("cold capture authenticates the activated World");

    // Only the operator may create runtime-upgrade attempts, and the certificate is spent.
    let parent = chain.state().view().native_execution_tip().unwrap();
    let mut block = chain
        .state()
        .block(iroha_data_model::block::BlockHeader::new(
            NonZeroU64::new(parent.height() + 1).unwrap(),
            Some(parent.iroha_hash()),
            None,
            parent.creation_time_ms() + 1_000,
            0,
        ));
    let tx = block.transaction();
    assert!(certified_runtime_proposer(&tx, &id(&operator())).unwrap());
    assert!(!certified_runtime_proposer(&tx, &id(&stranger())).unwrap());
    drop(tx);
    drop(block);
    assert!(!admitted(&chain, &operator(), certificate));
}

/// Genesis can plan upgrades. Until the last of them is settled, the switch would make them lapse.
#[test]
fn a_planned_upgrade_keeps_the_switch_closed_until_it_is_settled() {
    let chain = founded(&operator());
    let good = plan(&chain);
    let planned = ChangeSetV1 {
        effective_height: good.change_set.effective_height + 100,
        ..good.change_set.clone()
    };
    let mut row = ChangeSetRecordV1 {
        change_set: planned.clone(),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 1,
        approved_height: 1,
        approved_ms: 1,
        notice: good.notice,
        support_window_blocks: NonZeroU64::new(10_800).unwrap(),
        attestations: Vec::new(),
    };
    for (status, open) in [
        (ChangeSetStatusV1::Scheduled, false),
        (ChangeSetStatusV1::Lapsed(1), true),
    ] {
        row.status = status;
        let time = chain
            .state()
            .view()
            .native_execution_tip()
            .unwrap()
            .creation_time_ms()
            + 1_000;
        let row = row.clone();
        chain.setup_world_at(time, |tx| {
            tx.world
                .runtime_change_sets
                .insert(planned.id().unwrap(), row);
        });
        let view = chain.state().view();
        let result = validate_context(
            &certify(good.clone()),
            view.world(),
            &good.chain_id,
            good.network_id,
            chain.height() + 1,
            time,
            &good.committee,
        );
        match result {
            Ok(_) => assert!(open, "accepted with {status:?}"),
            Err(ExecutionAttemptError::Rejected(reason)) => {
                assert!(!open, "{reason}");
                assert!(reason.to_string().contains("still scheduled"), "{reason}");
            }
            Err(ExecutionAttemptError::Deferred(original)) => panic!("{original:?}"),
        }
        drop(view);
        assert_eq!(admitted(&chain, &operator(), certify(good.clone())), open);
    }
}

/// The opening has one height. A missed one selected nothing, so the same four validators and the
/// operator may sign again. Nothing else reopens the rule.
#[test]
fn a_missed_opening_can_be_signed_again_and_an_activated_one_cannot() {
    let mut chain = founded(&operator());
    let refusal = |chain: &CertifiedTestChain, plan: TairaParliamentBootstrapPlanV1| {
        let view = chain.state().view();
        let time = view.native_execution_tip().unwrap().creation_time_ms() + 1_000;
        let result = validate_context(
            &certify(plan.clone()),
            view.world(),
            &plan.chain_id,
            plan.network_id,
            chain.height() + 1,
            time,
            &plan.committee,
        );
        match result {
            Ok(_) => None,
            Err(ExecutionAttemptError::Rejected(reason)) => Some(reason.to_string()),
            Err(ExecutionAttemptError::Deferred(original)) => panic!("{original:?}"),
        }
    };
    let schedule = |chain: &mut CertifiedTestChain| {
        let certificate = certify(plan(chain));
        let signed = transaction(chain, &operator(), certificate.clone());
        assert!(queue_admits(&chain.state().view(), &signed));
        assert_eq!(chain.commit(vec![signed]), [true]);
        certificate
    };

    // Nobody attests, so the first attempt misses its only height.
    let missed = schedule(&mut chain);
    let change = missed.plan.change_set.clone();
    let id = change.id().unwrap();
    let scheduled = refusal(&chain, plan(&chain)).expect("one attempt at a time");
    assert!(scheduled.contains("already scheduled"), "{scheduled}");
    while chain.height() < change.effective_height {
        chain.commit(Vec::new());
    }
    let lapsed = |chain: &CertifiedTestChain| {
        let view = chain.state().view();
        let record = view
            .world()
            .runtime_change_sets()
            .get(&id)
            .cloned()
            .unwrap();
        let selection = view.world().runtime_selection().id().unwrap();
        (record, selection)
    };
    let (record, selection) = lapsed(&chain);
    assert!(matches!(record.status, ChangeSetStatusV1::Lapsed(_)));
    assert_eq!(selection, change.predecessor, "a lapse selects nothing");
    assert_eq!(authority(&chain), None);

    // The old certificate stays useless, and a new one still needs the operator as its sender.
    assert!(!admitted(&chain, &operator(), missed));
    assert!(!admitted(&chain, &stranger(), certify(plan(&chain))));
    assert_eq!(refusal(&chain, plan(&chain)), None);
    // Only a lapse opens the rule. Every other outcome and a missing record refuse.
    for status in [
        Some(ChangeSetStatusV1::Cancelled(change.effective_height)),
        Some(ChangeSetStatusV1::Activated(change.effective_height)),
        Some(ChangeSetStatusV1::Scheduled),
        None,
        Some(record.status),
    ] {
        let open = status == Some(record.status);
        let time = chain
            .state()
            .view()
            .native_execution_tip()
            .unwrap()
            .creation_time_ms()
            + 1_000;
        let mut row = record.clone();
        chain.setup_world_at(time, |tx| match status {
            Some(status) => {
                row.status = status;
                tx.world.runtime_change_sets.insert(id, row);
            }
            None => {
                tx.world.runtime_change_sets.remove(id);
            }
        });
        match refusal(&chain, plan(&chain)) {
            None => assert!(open, "accepted with {status:?}"),
            Some(reason) => assert!(!open && reason.contains("already scheduled"), "{reason}"),
        }
    }

    // The second attempt replaces the receipt, activates and is then spent.
    let second = schedule(&mut chain);
    assert_ne!(second.plan.change_set.id().unwrap(), id);
    assert_eq!(
        retained(chain.state().view().world()).unwrap(),
        Some(second.clone())
    );
    attest(&chain, &second.plan.change_set, &second.plan.committee);
    while chain.height() < second.plan.change_set.effective_height {
        chain.commit(Vec::new());
    }
    assert_eq!(
        authority(&chain).expect("activated").plan,
        second.plan.id().unwrap()
    );
    let mut third = second.plan;
    third.change_set.effective_height = chain.height() + EFFECTIVE_AFTER;
    let spent = refusal(&chain, third).expect("spent");
    assert!(spent.contains("already scheduled"), "{spent}");
}

fn attest(chain: &CertifiedTestChain, change: &ChangeSetV1, committee: &[PublicKey]) {
    let target = change.id().unwrap();
    let height = chain.height();
    let view = chain.state().view();
    let time = view.native_execution_tip().unwrap().creation_time_ms() + 1_000;
    let mut record = view
        .world()
        .runtime_change_sets()
        .get(&target)
        .cloned()
        .expect("scheduled record");
    drop(view);
    assert_eq!(record.status, ChangeSetStatusV1::Scheduled);
    for key in committee.iter().map(validator) {
        let signed = SupportAttestationV1 {
            network: change.network,
            root: change.root,
            change_set: target,
            predecessor: change.predecessor,
            successor: change.successor,
            tested_checkpoint: height,
            valid_from: height,
            valid_until: change.effective_height + 1,
            release: [0x46; 32],
            validator: key.public_key().clone(),
        }
        .sign(key.private_key())
        .unwrap();
        crate::runtime::change_set::record_attestation(&mut record, signed);
    }
    chain.setup_world_at(time, |tx| {
        tx.world.runtime_change_sets.insert(target, record);
    });
}

fn network(genesis: [u8; 32]) -> NetworkId {
    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed(genesis),
    ))
}

/// A World whose custom parameters hold this operator.
fn world_with(operator: Option<&AccountId>) -> State {
    let mut world = World::new();
    if let Some(operator) = operator {
        let parameter = sccp_operator::custom_parameter(operator).unwrap();
        world
            .set_parameter_for_testing(Parameter::Custom(parameter))
            .expect("fixture parameter");
    }
    State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    )
}

#[test]
fn only_a_later_network_on_the_taira_chain_with_an_operator_uses_the_rule() {
    let owner = id(&operator());
    let later = network([0x61; 32]);
    let taira = ChainId::from(TAIRA_CHAIN);
    let with = world_with(Some(&owner));
    let without = world_with(None);
    let accepted = |state: &State, chain: &ChainId, network: NetworkId| {
        decision(state.view().world(), chain, network).expect("readable")
    };
    assert!(matches!(
        accepted(&with, &taira, later),
        Some(Decision::GenesisOperator(account)) if account == owner
    ));
    assert!(accepted(&without, &taira, later).is_none());
    assert!(accepted(&with, &ChainId::from("another-chain"), later).is_none());

    // The two named deployments keep their own decision, with or without the parameter.
    let original = network(TAIRA_NETWORK);
    let second = network([
        0x25, 0x36, 0xf5, 0x96, 0x28, 0xad, 0x89, 0x45, 0x1c, 0x8b, 0x54, 0xa4, 0x3a, 0xd3, 0x7d,
        0x59, 0xc7, 0xa0, 0x02, 0x38, 0x1d, 0x38, 0x04, 0x1a, 0x68, 0x26, 0x24, 0x62, 0x4f, 0xfa,
        0xee, 0x5b,
    ]);
    for named in [original, second] {
        for state in [&with, &without] {
            assert!(matches!(
                accepted(state, &taira, named),
                Some(Decision::Owner)
            ));
        }
    }
}

#[test]
fn the_operator_rule_and_the_recorded_decisions_exclude_each_other() {
    // Another operator gives another genesis, so the deployment allowed below is not the one of
    // the other tests.
    let owner = stranger();
    let chain = founded(&owner);
    let mut by_operator = plan(&chain);
    by_operator.runtime_proposer = id(&owner);
    let mut by_record = by_operator.clone();
    by_record.authorization_digest = TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1;
    assert!(Decision::GenesisOperator(id(&owner)).names(&by_operator));
    assert!(!Decision::GenesisOperator(id(&owner)).names(&by_record));
    assert!(!Decision::GenesisOperator(id(&operator())).names(&by_operator));
    assert!(Decision::Owner.names(&by_record));
    assert!(!Decision::Owner.names(&by_operator));

    // The same World and the same signed transaction on a named deployment: refused, although
    // its World has an operator parameter.
    let signed = transaction(&chain, &owner, certify(by_operator));
    assert!(queue_admits(&chain.state().view(), &signed));
    fixture_deployment::allow(&ChainId::from(TAIRA_CHAIN), chain.network_id());
    assert!(!queue_admits(&chain.state().view(), &signed));
}
