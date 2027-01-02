//! The application poll on a network founded as the public test network is: the compiled founding
//! recipe with strict poll history, four validators that vote with ML-DSA-65 and a signed XMSS roster.
use std::io::{Read as _, Write as _};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    governance::anonymous_ballot::CanonicalAnonymousBallotEnvelopeV1,
    isi::{Log, Register, SetKeyValue},
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    },
    sumeragi_finality::xmss_parameter_v1,
    transaction::TransactionEntrypoint,
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::json::Json;
use mv::storage::StorageReadOnly as _;

use super::{ENROLL, Id, RETENTION, ReadError, counter, key, page, path, project, registration};
use crate::{
    runtime::{
        catalog::{
            release_catalog,
            sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1, single_rebind,
        },
        vault_deposit_query,
    },
    state::{World, WorldReadOnly},
    sumeragi::{
        finality::xmss::ValidatorV1,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};

const OPENS: u64 = 1_700_000;
const CLOSES: u64 = 1_900_000;

fn mldsa(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
}

/// The chain with `voters` registered in genesis. Its directory keeps the XMSS keys of the seats.
fn founded(voters: &[KeyPair], pq: bool) -> (CertifiedTestChain, tempfile::TempDir) {
    let marker = sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1().unwrap();
    let recipe = release_catalog()
        .unwrap()
        .global_foundation(marker.id())
        .unwrap();
    assert!(single_rebind::threshold_poll_owner(&recipe.selection).unwrap());
    assert_eq!(
        vault_deposit_query::access(&recipe.selection, 1),
        vault_deposit_query::Access::Enabled
    );
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_key = mldsa(50);
    let mut validators: Vec<_> = (51..=54).map(mldsa).collect();
    validators.sort_by_key(|seat| PeerId::new(seat.public_key().clone()));
    let directory = tempfile::tempdir().unwrap();
    let roster: Vec<_> = validators
        .iter()
        .enumerate()
        .map(|(index, seat)| {
            let folder = directory.path().join(format!("seat-{index}"));
            ValidatorV1::enroll(&folder, seat.public_key(), 4).unwrap()
        })
        .collect();
    config.validator_keys = Some(validators);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    config.genesis_block_cadence_ms = 1000.try_into().unwrap();
    let npos = SumeragiNposParameters::default();
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            npos.epoch_length_blocks,
        )),
        Parameter::Custom(npos.into_custom_parameter()),
        Parameter::Custom(xmss_parameter_v1(&roster).unwrap()),
        Parameter::Custom(marker.clone()),
        super::test_stamp(22),
    ]);
    if pq {
        config.genesis_parameters.push(Parameter::Custom(
            iroha_data_model::sumeragi_finality::pq_beacon_parameter_v1(),
        ));
    }
    config
        .genesis_instructions
        .extend(voters.iter().map(|voter| {
            Register::account(Account::new(AccountId::new(voter.public_key().clone()))).into()
        }));
    let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, policy).unwrap();
    let chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    {
        let view = chain.state().view();
        assert_eq!(view.world().runtime_selection(), &recipe.selection);
        assert!(super::available(view.world()));
    }
    (chain, directory)
}

/// Commit one block under the signed key policy and return the results of its inputs.
fn commit(chain: &mut CertifiedTestChain, entries: Vec<TransactionEntrypoint>) -> Vec<bool> {
    let count = u32::try_from(entries.len()).unwrap();
    let committed = chain.commit_entrypoints(entries);
    (0..count)
        .map(|index| {
            let output = committed.block().network_execution_output_at(index);
            output.expect("execution result").1.result().is_ok()
        })
        .collect()
}

/// Move the ledger clock to `time` with one block.
fn tick(chain: &mut CertifiedTestChain, signer: &KeyPair, time: u64) {
    let log = Log::new(iroha_logger::Level::DEBUG, "poll clock".to_owned());
    let entry = chain.sign(signer, [log.into()], time - 1);
    assert_eq!(
        commit(chain, vec![TransactionEntrypoint::External(entry)]),
        [true]
    );
}

fn enrollment(
    chain: &CertifiedTestChain,
    voter: &KeyPair,
    payload: &[u8; 208],
    time: u64,
) -> TransactionEntrypoint {
    let entry = SetKeyValue::account(
        AccountId::new(voter.public_key().clone()),
        ENROLL.parse().unwrap(),
        Json::new(hex::encode(payload)),
    );
    TransactionEntrypoint::External(chain.sign(voter, [entry.into()], time))
}

fn descriptor() -> [u8; 80] {
    let mut descriptor = [7; 80];
    descriptor[64..72].copy_from_slice(&OPENS.to_be_bytes());
    descriptor[72..80].copy_from_slice(&CLOSES.to_be_bytes());
    descriptor
}

#[test]
fn a_network_of_the_founding_recipe_enrolls_each_voter_once_and_serves_the_roster() {
    check_roster(false);
}

#[test]
fn strict_pq_polls_preserve_registration_work_and_public_roster() {
    check_roster(true);
}

fn check_roster(pq: bool) {
    let voters = [mldsa(41), mldsa(42), mldsa(43)];
    let (mut chain, _directory) = founded(&voters, pq);
    let payload = |commitment: u8| {
        let mut payload = [commitment; 208];
        payload[..80].copy_from_slice(&descriptor());
        payload
    };
    let (session, opens, closes, _) = registration(&chain.network_id(), &payload(1));
    assert_eq!((opens, closes), (OPENS, CLOSES));
    let entries = (1_u8..)
        .zip(&voters)
        .map(|(index, voter)| enrollment(&chain, voter, &payload(index), 2_000))
        .collect();
    assert_eq!(commit(&mut chain, entries), [true; 3]);
    let repeated = enrollment(&chain, &voters[0], &payload(9), 2_000);
    assert_eq!(commit(&mut chain, vec![repeated]), [false]);
    tick(&mut chain, &voters[0], OPENS);
    let late = enrollment(&chain, &voters[1], &payload(8), OPENS);
    assert_eq!(commit(&mut chain, vec![late]), [false]);
    chain.state().verify_replayed_state_commitment().unwrap();
    // An active poll shows its roster itself. The roster pages serve retired polls only.
    let height = chain.height();
    let now = chain.committed(height).block().header().creation_time();
    let world = chain.state().world_view();
    let board = project(&world, session, now.as_millis().try_into().unwrap(), height).unwrap();
    let expected: Vec<_> = (1_u8..=3).map(|seat| hex::encode([seat; 128])).collect();
    let listed: Vec<_> = board["poll"]["commitments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|seat| seat.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, expected);
    drop(world);
    assert_eq!(
        page(&chain.state().view(), session, 50),
        Err(ReadError::Missing)
    );
}

/// Duplex interoperability check with an application client. Stdin carries only three
/// public registrations and three canonical ballots, never a pass or a proof witness.
/// Stdout reports the signed network identity and the two Torii projections.
#[test]
#[ignore = "requires the application ballot interop client on stdin with --nocapture"]
fn application_poll_client_interop() {
    fn send(label: &str, data: impl std::fmt::Display) {
        println!("\nPOLL {label} {data}");
        std::io::stdout().flush().unwrap();
    }
    fn board(chain: &CertifiedTestChain, session: Id) {
        let height = chain.height();
        let time = chain.committed(height).block().header().creation_time();
        let view = chain.state().world_view();
        let value = project(&view, session, time.as_millis().try_into().unwrap(), height).unwrap();
        send("board", norito::json::to_string(&value).unwrap());
    }
    fn check_pages(chain: &CertifiedTestChain, session: Id, frames: &[String], label: &str) {
        let view = chain.state().view();
        for index in 0..2 {
            let value = page(&view, session, index).unwrap();
            assert_eq!(
                value["frames"].as_array().unwrap().len(),
                if index == 0 { 2 } else { 1 }
            );
            assert_eq!(
                value["frames"][0].as_str(),
                Some(frames[2 * index].as_str())
            );
            send(label, norito::json::to_string(&value).unwrap());
        }
        assert_eq!(page(&view, session, 2), Err(ReadError::Missing));
    }

    let voters = [mldsa(41), mldsa(42), mldsa(43)];
    let (mut chain, _directory) = founded(&voters, true);
    let network = chain.network_id();
    send("network", network);
    let mut reader = std::io::stdin().lock();
    let mut payload = [0; 208];
    reader.read_exact(&mut payload[..80]).unwrap();
    let (session, opens, closes, _) = registration(&network, &payload);
    assert_eq!((opens, closes), (OPENS, CLOSES));
    let mut enrollments = Vec::new();
    for voter in &voters {
        reader.read_exact(&mut payload[80..]).unwrap();
        enrollments.push(enrollment(&chain, voter, &payload, 2_000));
    }
    assert_eq!(commit(&mut chain, enrollments), [true; 3]);
    tick(&mut chain, &voters[0], opens);
    board(&chain, session);
    let mut frames = Vec::new();
    for _ in 0..3 {
        let mut bytes = vec![0; 233_455];
        reader.read_exact(&mut bytes).unwrap();
        frames.push(hex::encode(&bytes));
        let ballot = CanonicalAnonymousBallotEnvelopeV1::from_canonical_bytes(bytes).unwrap();
        commit(
            &mut chain,
            vec![TransactionEntrypoint::AnonymousBallot(ballot)],
        );
    }
    tick(&mut chain, &voters[0], closes);
    chain.state().verify_replayed_state_commitment().unwrap();
    board(&chain, session);
    check_pages(&chain, session, &frames, "page");
    tick(&mut chain, &voters[0], closes + RETENTION);
    tick(&mut chain, &voters[0], closes + RETENTION + 1000);
    chain.state().verify_replayed_state_commitment().unwrap();
    board(&chain, session);
    {
        let view = chain.state().view();
        assert!(
            view.world()
                .smart_contract_state()
                .get(&key(&session))
                .is_none()
        );
        assert_eq!(counter(view.world(), &path("total")), Ok(0));
        let roster = page(&view, session, 50).unwrap();
        assert_eq!(roster["commitments"].as_array().unwrap().len(), 3);
        send("roster", norito::json::to_string(&roster).unwrap());
    }
    check_pages(&chain, session, &frames, "retired");
}
