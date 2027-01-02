//! Offline interface to Uranai's browser interop test. Only the market
//! descriptor, public commitments, anonymous frames and public results cross
//! the pipes. No wallet keys, proving credentials or signer profiles do.
use std::io::{Read as _, Write as _};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Registrable,
    account::{Account, AccountId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    governance::anonymous_ballot::CanonicalAnonymousBallotEnvelopeV1 as Frame,
    isi::{Log, SetKeyValue},
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    },
    sumeragi_finality::xmss_parameter_v1,
    transaction::TransactionEntrypoint,
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::json::Json;

use crate::{
    runtime::{
        catalog::{GlobalFoundation, release_catalog, single_rebind},
        vault_deposit_query,
    },
    state::{StateReadOnly, World, WorldReadOnly},
    sumeragi::{
        finality::xmss::ValidatorV1,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};

/// Select the actual release recipe. Never construct a substitute by
/// force-enabling individual modules in the test world.
fn foundation() -> &'static GlobalFoundation {
    let catalog = release_catalog().unwrap();
    let mut found = catalog.global_foundations().iter().filter(|item| {
        single_rebind::threshold_poll_owner(&item.selection).unwrap()
            && vault_deposit_query::access(&item.selection, 1)
                == vault_deposit_query::Access::Enabled
    });
    let item = found
        .next()
        .expect("no compiled global foundation for signed deposits and threshold polls");
    assert!(found.next().is_none(), "ambiguous global poll foundation");
    item.selection.check_closure(&item.definitions).unwrap();
    assert!(crate::runtime::application_polls_enabled(&item.selection).unwrap());
    assert!(crate::runtime::parliament_anonymous_installed(&item.selection).unwrap());
    item
}

#[test]
#[ignore = "replacement network release qualification"]
fn application_poll_genesis_identities() {
    let item = foundation();
    let root = &item.selection;
    use iroha_data_model::runtime::definition::{DefinitionDescriptorV1, ImplementationCodeV1};
    let mut owners = item.definitions.iter().filter_map(|(id, definition)| {
        let DefinitionDescriptorV1::Implementation(owner) = definition else {
            return None;
        };
        let ImplementationCodeV1::Native { module, .. } = &owner.code else {
            return None;
        };
        (module == vault_deposit_query::MODULE
            && root.active.contains(id)
            && owner.services_profile == root.services_profile)
            .then_some(*id)
    });
    let query = owners.next().expect("missing active signed deposit owner");
    assert!(owners.next().is_none());
    assert!(root.active.contains(&query));
    assert_eq!(root.id().unwrap(), item.identity);
    println!("selection_id_hex={}", hex::encode(item.identity.0));
    println!("services_profile={}", hex::encode(root.services_profile.0));
    println!("signed_vault_deposit={}", hex::encode(query.0));
    for (label, wire) in [
        ("signing", "iroha.account.signing_key.set.v1"),
        ("transfer", "iroha.transfer"),
        ("poll", "iroha.set_key_value"),
    ] {
        let row = root
            .bindings
            .iter()
            .find(|row| row.wire_id == wire)
            .unwrap();
        assert!(root.active.contains(&row.interface) && root.active.contains(&row.implementation));
        println!("{label}_interface={}", hex::encode(row.interface.0));
        println!(
            "{label}_implementation={}",
            hex::encode(row.implementation.0)
        );
    }
}

// commit_at hard-codes non-PQ admission. Exercise the authenticated network
// policy for every input, including the log transactions used as clock ticks.
fn commit(chain: &mut CertifiedTestChain, entries: Vec<TransactionEntrypoint>) {
    let count = entries.len();
    let committed = chain.commit_entrypoints(entries);
    for index in 0..count {
        let output = committed
            .block()
            .network_execution_output_at(u32::try_from(index).unwrap())
            .expect("missing execution result");
        assert!(output.1.result().is_ok(), "rejected poll input {index}");
    }
}

fn publish(label: &str, value: norito::json::Value) {
    println!("POLL {label} {}", norito::json::to_string(&value).unwrap());
    std::io::stdout().flush().unwrap();
}

#[test]
#[ignore = "requires the Uranai client on stdin and stdout"]
fn application_poll_client_interop() {
    const OPEN: u64 = 1_700_000;
    const CLOSE: u64 = 1_900_000;
    let recipe = foundation();
    let key = |seed: u8| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa);
    let voters = [key(41), key(42), key(43)];
    let accounts = voters.each_ref().map(|voter| {
        let id = AccountId::new(voter.public_key().clone());
        Account::new(id.clone()).build(&id)
    });
    let mut config = TestChainConfig::new(World::with([], accounts, []), OPEN - 2_000);
    config.genesis_key = key(50);
    let mut validators = (51..=54).map(key).collect::<Vec<_>>();
    validators.sort_by_key(|v| PeerId::new(v.public_key().clone()));
    let dir = tempfile::tempdir().unwrap();
    let credentials = validators
        .iter()
        .enumerate()
        .map(|(index, seat)| {
            ValidatorV1::enroll(
                &dir.path().join(format!("seat-{index}")),
                seat.public_key(),
                4,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    config.validator_keys = Some(validators);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    config.genesis_block_cadence_ms = 1000.try_into().unwrap();
    let policy = SumeragiNposParameters::default();
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            policy.epoch_length_blocks,
        )),
        Parameter::Custom(policy.into_custom_parameter()),
        Parameter::Custom(xmss_parameter_v1(&credentials).unwrap()),
        Parameter::Custom(recipe.parameter.clone()),
    ]);
    let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, policy).unwrap();
    let mut chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    let network = chain.network_id();
    {
        let view = chain.state().view();
        assert_eq!(view.world().runtime_selection(), &recipe.selection);
        assert!(super::available(view.world()));
    }
    println!("\nPOLL network {network}");
    std::io::stdout().flush().unwrap();
    let mut input = std::io::stdin().lock();
    let mut payload = [0_u8; 208];
    input.read_exact(&mut payload[..80]).unwrap();
    let (session, opens, closes, _) = super::registration(&network, &payload);
    assert_eq!((opens, closes), (OPEN, CLOSE));
    let mut registrations = Vec::new();
    for voter in &voters {
        input.read_exact(&mut payload[80..]).unwrap();
        let signer = AccountId::new(voter.public_key().clone());
        let enroll = SetKeyValue::account(
            signer,
            super::ENROLL.parse().unwrap(),
            Json::new(hex::encode(payload)),
        );
        registrations.push(TransactionEntrypoint::External(chain.sign(
            voter,
            [enroll.into()],
            OPEN - 1_001,
        )));
    }
    commit(&mut chain, registrations);
    let tick = |chain: &mut CertifiedTestChain, time: u64| {
        let entry = chain.sign(
            &voters[0],
            [Log::new(iroha_logger::Level::DEBUG, "poll clock".to_owned()).into()],
            time - 1,
        );
        commit(chain, vec![TransactionEntrypoint::External(entry)]);
    };
    let report = |chain: &CertifiedTestChain, closed: bool| {
        let view = chain.state().view();
        let height = view.height() as u64;
        let now = view.authenticated_query_ledger_time_ms().unwrap();
        publish(
            "board",
            super::project(view.world(), session, now, height).unwrap(),
        );
        if closed {
            let history = view.canonical_history();
            for page in [0, 1] {
                publish(
                    "page",
                    super::project_page(view.world(), &history, session, height, page).unwrap(),
                );
            }
            assert!(super::project_page(view.world(), &history, session, height, 2).is_err());
        }
    };
    tick(&mut chain, OPEN);
    report(&chain, false);
    for _ in 0..3 {
        let mut bytes = vec![0; 233_455];
        input.read_exact(&mut bytes).unwrap();
        let frame = Frame::from_canonical_bytes(bytes).unwrap();
        commit(
            &mut chain,
            vec![TransactionEntrypoint::AnonymousBallot(frame)],
        );
    }
    assert_eq!(input.read(&mut [0; 1]).unwrap(), 0);
    tick(&mut chain, CLOSE);
    report(&chain, true);
    tick(&mut chain, CLOSE + 7 * 86_400_000 + 1);
    report(&chain, true);
}
