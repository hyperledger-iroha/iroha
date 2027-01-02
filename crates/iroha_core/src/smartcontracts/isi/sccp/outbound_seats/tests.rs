//! Admission of the genesis seats and the committee keys of a chain that votes with ML-DSA-65.

use super::*;
use crate::{
    smartcontracts::isi::sccp::{
        forgery::tests::{keys, ml_dsa_member_chain},
        store,
        test_support::{blank_state, header, ml_dsa_genesis_context, original_genesis_context},
    },
    sumeragi::test_chain::CertifiedTestChain,
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    parameter::{Parameter, sccp_outbound_seats::custom_parameter},
    sccp::{generation::SccpGenerationCauseV1, params::SccpParametersV1},
    sumeragi::epoch::ValidatorEpochContextV1,
    sumeragi_finality::certified_result::{FLAG_ACTIVE, FLAG_ROTATION, committee_root},
};
use iroha_primitives::json::Json;

const ONLY_GENESIS: &str = "SCCP outbound seats can only be set by signed Global genesis";
const ONLY_ONCE: &str = "SCCP outbound seats can only be set once";
const NOT_CANONICAL: &str = "invalid SCCP outbound seats";
const OTHER_COMMITTEE: &str = "SCCP outbound seats differ from the founding committee";
const NO_POSSESSION: &str = "an SCCP outbound seat does not prove possession of its BLS key";

fn bls(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal)
}
fn ml_dsa(seed: u8) -> PeerId {
    let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa);
    PeerId::new(pair.public_key().clone())
}

/// One seat for each voter of a founding committee that votes with ML-DSA-65.
fn seats_of(context: &ValidatorEpochContextV1) -> Vec<SccpOutboundSeatV1> {
    context
        .committee
        .iter()
        .zip(1..)
        .map(|(member, seed)| SccpOutboundSeatV1::new(member.validator.clone(), &bls(seed)))
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The verdict on `parameter` in block `height` of a chain founded by `context`.
fn judge(
    context: Option<&ValidatorEpochContextV1>,
    height: u64,
    installed: Option<&CustomParameter>,
    parameter: CustomParameter,
) -> Result<(), &'static str> {
    let state = blank_state();
    let mut block = state.block(header(height));
    let mut stx = block.transaction();
    stx.native_genesis_context = context;
    if let Some(installed) = installed {
        stx.world
            .set_parameter_for_testing(Parameter::Custom(installed.clone()))
            .unwrap();
    }
    match stx.prepare_parameter_change(&Parameter::Custom(parameter), None, None) {
        Ok(_) => Ok(()),
        Err(ParameterChangeError::Invalid(reason)) => Err(reason),
        Err(error) => panic!("expected a verdict, got a local refusal ({error})"),
    }
}

#[test]
fn seats_are_admitted_once_by_global_genesis_only() {
    let founding = ml_dsa_genesis_context();
    let parameter = custom_parameter(seats_of(&founding)).unwrap();
    let verdict = |context, height, installed| judge(context, height, installed, parameter.clone());
    assert_eq!(verdict(Some(&founding), 1, None), Ok(()));
    assert_eq!(verdict(None, 1, None), Err(ONLY_GENESIS));
    for height in [2, 3] {
        assert_eq!(verdict(Some(&founding), height, None), Err(ONLY_GENESIS));
        assert_eq!(verdict(None, height, None), Err(ONLY_GENESIS));
    }
    assert_eq!(
        verdict(Some(&founding), 1, Some(&parameter)),
        Err(ONLY_ONCE),
        "the first generation may already stand on them"
    );
}

#[test]
fn seats_name_exactly_the_founding_voters_and_prove_every_key() {
    let founding = ml_dsa_genesis_context();
    let rows = seats_of(&founding);
    let verdict = |rows: Vec<SccpOutboundSeatV1>| {
        judge(Some(&founding), 1, None, custom_parameter(rows).unwrap())
    };
    assert_eq!(verdict(rows.clone()), Ok(()));

    let mut foreign = rows.clone();
    foreign[2].validator = ml_dsa(0xF0);
    assert_eq!(verdict(foreign), Err(OTHER_COMMITTEE));

    let mut extra = rows.clone();
    extra.extend((5..8).map(|seed| SccpOutboundSeatV1::new(ml_dsa(seed), &bls(seed)).unwrap()));
    assert_eq!(verdict(extra), Err(OTHER_COMMITTEE));

    let mut unproven = rows.clone();
    unproven[3].proof_of_possession = rows[0].proof_of_possession;
    assert_eq!(verdict(unproven), Err(NO_POSSESSION));

    let canonical = custom_parameter(rows.clone()).unwrap();
    let mut reversed = seats(&canonical).unwrap();
    reversed.reverse();
    let reversed = CustomParameter::new(parameter_id().clone(), Json::new(reversed));
    assert_eq!(
        judge(Some(&founding), 1, None, reversed),
        Err(NOT_CANONICAL)
    );
}

/// The seats of a BLS committee name the ML-DSA-65 voters that may take over its keys.
#[test]
fn seats_of_a_bls_committee_carry_its_own_keys() {
    let founding = original_genesis_context();
    let rows = founding
        .committee
        .iter()
        .zip(1..)
        .map(|(member, seed)| SccpOutboundSeatV1 {
            validator: ml_dsa(seed),
            key: member
                .validator
                .public_key()
                .try_to_bytes()
                .unwrap()
                .1
                .try_into()
                .unwrap(),
            proof_of_possession: member.proof_of_possession.as_slice().try_into().unwrap(),
        })
        .collect::<Vec<_>>();
    let verdict = |rows: Vec<SccpOutboundSeatV1>| {
        judge(Some(&founding), 1, None, custom_parameter(rows).unwrap())
    };
    assert_eq!(verdict(rows.clone()), Ok(()));
    let mut foreign = rows;
    foreign[1] = SccpOutboundSeatV1::new(foreign[1].validator.clone(), &bls(0xF0)).unwrap();
    assert_eq!(verdict(foreign), Err(OTHER_COMMITTEE));
}

/// Real signed genesis, executor, votes and certificates: the chain votes with ML-DSA-65 and
/// its finality header names the BLS keys of the seats.
#[test]
fn a_chain_that_votes_with_ml_dsa_certifies_active_headers_over_its_seats() {
    let (mut chain, _) = ml_dsa_member_chain(2);
    let keys = keys()
        .iter()
        .map(|key| {
            let (_, bytes) = key.public_key().try_to_bytes().unwrap();
            bytes.try_into().unwrap()
        })
        .collect::<Vec<[u8; 48]>>();
    let root = committee_root(&keys).unwrap();
    let voters = &chain.committed(2);
    let voters = &voters.certified_result().commitment().schedule.current;
    assert_eq!(voters.validator_algorithm(), Ok(Algorithm::MlDsa));
    let header = |chain: &CertifiedTestChain, height| {
        chain.committed(height).certified_result().header().fields()
    };
    let second = header(&chain, 2);
    assert_eq!(second.flags, FLAG_ACTIVE);
    assert_eq!((second.generation, second.committee_root), (1, root));

    let heartbeat = second.timestamp_ms + SccpParametersV1::taira_default().committee_heartbeat_ms;
    chain.commit_at(heartbeat, Vec::new());
    let rotated = header(&chain, 3);
    assert_eq!(rotated.flags, FLAG_ACTIVE | FLAG_ROTATION);
    assert_eq!((rotated.generation, rotated.committee_root), (1, root));
    assert_eq!(rotated.next_committee_root, root);
    chain.commit_at(heartbeat + 1_000, Vec::new());
    let fourth = header(&chain, 4);
    assert_eq!(fourth.flags, FLAG_ACTIVE);
    assert_eq!((fourth.generation, fourth.committee_root), (2, root));
    let view = chain.state().view();
    let generation = store::committee_generations::get(view.world(), &2).unwrap();
    assert_eq!(generation.cause, SccpGenerationCauseV1::Heartbeat);
    assert_eq!(generation.keys, keys);
    drop(view);

    // A second node executes the same blocks and verifies every certificate.
    let (mut replay, _) = ml_dsa_member_chain(2);
    replay.replay_from(&chain).unwrap();
    assert_eq!(header(&replay, 4), fourth);
    assert_eq!(replay.committed(4).result(), chain.committed(4).result());
}
