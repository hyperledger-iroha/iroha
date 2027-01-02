//! Exercise the real signed intent and the real native schedule. No selection,
//! definition, endorsement, support or schedule is injected into World.

use iroha_crypto::KeyPair;
use iroha_data_model::{
    ValidationFail,
    block::consensus::RootFeePolicy,
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    parameter::system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    runtime::lifecycle::{ChangeSetStatusV1, RuntimeNoticeV1},
    sumeragi_finality::pq_beacon_parameter_v1,
    transaction::{FeePaymentIntent, TransactionBuilder, error::TransactionRejectionReason},
};

use super::*;
use crate::{
    block::{BlockValidationError, InvalidGenesisError, authenticate_genesis_block_intents},
    state::{World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, StartFailure, TestChainConfig, TestChainError},
};

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
}

fn recipe() -> CustomParameter {
    genesis::genesis_recipe([4, 5], [[0x43; 32], [0xac; 32]])
        .unwrap()
        .0
}

fn notice() -> RuntimeUpgradePolicyV1 {
    let floor = RuntimeNoticeV1 {
        blocks: 3,
        ms: 1_000,
        approval_cushion_ms: 500,
    };
    RuntimeUpgradePolicyV1 {
        activation: floor,
        disable: floor,
        support_window_blocks: std::num::NonZeroU64::MIN,
    }
}

fn config() -> TestChainConfig {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_key = key(0x51);
    config.validator_keys = Some((0x52..=0x55).map(key).collect());
    config.genesis_parameters.extend([
        Parameter::Custom(notice().to_custom_parameter().unwrap()),
        Parameter::Custom(recipe()),
    ]);
    config
}

fn npos_config() -> TestChainConfig {
    let mut config = config();
    config.consensus_mode = SumeragiConsensusMode::Npos;
    let policy = SumeragiNposParameters::default();
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            policy.epoch_length_blocks,
        )),
        Parameter::Custom(policy.into_custom_parameter()),
    ]);
    config
}

fn signed(assignments: Vec<CustomParameter>) -> SignedBlock {
    let signer = key(0x51);
    let authority = AccountId::new(signer.public_key().clone());
    let transactions = assignments
        .into_iter()
        .map(|parameter| {
            TransactionBuilder::new_genesis(
                authority.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([SetParameter::new(Parameter::Custom(parameter))])
            .sign(signer.private_key())
        })
        .collect();
    SignedBlock::genesis(transactions, signer.private_key(), None, None)
        .canonical_resultless_proposal()
        .unwrap()
}

#[test]
fn only_the_unique_original_recipe_owner_can_carry_the_intent() {
    let notice = notice().to_custom_parameter().unwrap();
    let recipe = recipe();
    let source = signed(vec![notice.clone(), recipe.clone()]);
    let authority = AccountId::new(key(0x51).public_key().clone());
    let authenticated = authenticate_genesis_block_intents(&source, &authority).unwrap();
    assert!(
        authenticated
            .transaction_for(&source, 0)
            .unwrap()
            .keyed_intent
            .is_none()
    );
    let transaction = authenticated.transaction_for(&source, 1).unwrap();
    let intent = transaction.keyed_intent.unwrap();
    assert_eq!(intent.instruction, 0);
    assert_eq!(intent.recipe, recipe);
    assert_eq!(intent.notice, notice);
    assert!(authenticated.transaction_for(&source, 2).is_err());
    assert!(
        authenticate_genesis_block_intents(
            &source,
            &AccountId::new(key(0x52).public_key().clone())
        )
        .is_err()
    );
    let provenance = RuntimeProvenancePolicyV1 {
        signers: vec![key(0x53).public_key().clone()],
        threshold: 1,
    }
    .to_custom_parameter()
    .unwrap();
    for (index, assignments) in [
        (0, vec![recipe.clone()]),
        (0, vec![recipe.clone(), notice.clone()]),
        (1, vec![notice.clone(), recipe.clone(), recipe.clone()]),
        (1, vec![notice.clone(), recipe.clone(), notice.clone()]),
        (1, vec![notice, recipe, provenance]),
    ] {
        let other = signed(assignments);
        assert!(authenticated.transaction_for(&other, index).is_err());
        let original = authenticate_genesis_block_intents(&other, &authority).unwrap();
        assert!(original.transaction_for(&other, index).is_err());
    }
}

fn check_initial_support(
    world: &impl WorldReadOnly,
    network: NetworkId,
    keys: &[KeyPair],
    committee: &[iroha_crypto::PublicKey],
) {
    let baseline = crate::runtime::founded_selection().unwrap();
    assert_eq!(world.runtime_selection(), &baseline);
    assert_eq!(world.runtime_change_sets().len(), 2);
    let changes = genesis::reconstruct(network, FoundingRoot::Baseline, &recipe()).unwrap();
    for change in changes {
        let id = change.id().unwrap();
        let stored = world.runtime_change_sets().get(&id).unwrap();
        assert_eq!(stored.change_set, change);
        assert_eq!(stored.status, ChangeSetStatusV1::Scheduled);
        assert_eq!(stored.approved_height, 1);
        assert_eq!(stored.notice, notice().activation);
        assert!(stored.attestations.is_empty());
        // Evaluate support on a detached copy. The committed record stays untouched.
        let mut record = stored.clone();
        let height = change.effective_height;
        for key in keys {
            assert!(!change_set::ready(&record, id, height, u64::MAX, committee));
            let signature =
                crate::runtime::attestation::sign_support(world, committee, 1, id, key, [0x75; 32])
                    .unwrap();
            change_set::check_attestation(&record, id, &signature, committee).unwrap();
            change_set::record_attestation(&mut record, signature);
        }
        assert!(!change_set::ready(
            &record,
            id,
            height,
            record.proposed_ms,
            committee
        ));
        assert!(change_set::ready(
            &record,
            id,
            height,
            record.proposed_ms + 1_000,
            committee
        ));
        let mut rotated = committee.to_vec();
        rotated[0] = key(0x72).public_key().clone();
        assert!(!change_set::ready(&record, id, height, u64::MAX, &rotated));
        assert!(stored.attestations.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_global_keyed_genesis_schedules_only_and_still_needs_each_validator() {
    let config = config();
    let keys = config.validator_keys.clone().unwrap();
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, crypto).unwrap();
    let mut chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    let view = chain.state().view();
    let committee: Vec<_> = chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect();
    check_initial_support(view.world(), chain.network_id(), &keys, &committee);
    drop(view);

    // The four locally verified signatures were never relayed. Even after enough
    // time passes, genuine certified blocks must lapse both records unmodified.
    for height in 2..=5 {
        chain.commit_at(height * 1_000, Vec::new());
    }
    let view = chain.state().view();
    let baseline = crate::runtime::founded_selection().unwrap();
    assert_eq!(view.world().runtime_selection(), &baseline);
    assert_eq!(view.world().runtime_change_sets().len(), 2);
    for (_, record) in view.world().runtime_change_sets().iter() {
        assert_eq!(
            record.status,
            ChangeSetStatusV1::Lapsed(record.change_set.effective_height),
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_pq_beacon_genesis_requires_all_31_for_keyed_state() {
    let mut config = npos_config();
    config
        .genesis_parameters
        .push(Parameter::Custom(pq_beacon_parameter_v1()));
    config.validator_keys = Some((0x52..=0x70).map(key).collect());
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, crypto).unwrap();
    // The four-seat fixture driver is unnecessary here. Apply the complete
    // signed 31-member original through the ordinary native startup owner.
    let _context = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        prepared.manifest.chain_discriminant(),
    );
    let genesis = prepared.genesis.block();
    let (epoch, _) = crate::sumeragi::epoch::authenticated_genesis(genesis)
        .unwrap()
        .into_parts();
    assert_eq!(epoch.authorization.beacon, BeaconEpochBindingV1::PqV1);
    assert_eq!(epoch.committee.len(), 31);
    crate::sumeragi::startup::apply_genesis(
        &prepared.state,
        genesis.clone(),
        &AccountId::new(prepared.genesis.public_key().clone()),
        ConsensusMode::Npos,
        None,
    )
    .unwrap();
    let committee: Vec<_> = epoch
        .committee
        .iter()
        .map(|member| member.validator.public_key().clone())
        .collect();
    let view = prepared.state.view();
    check_initial_support(
        view.world(),
        epoch.network_id,
        &prepared.validator_keys,
        &committee,
    );
}

/// The refusal that genesis execution recorded for its scheduling transaction.
fn refusal(failure: &StartFailure) -> &str {
    let TestChainError::OriginalGenesisExecution(error) = &failure.error else {
        panic!("genesis failed before its execution: {:?}", failure.error);
    };
    let BlockValidationError::InvalidGenesis(InvalidGenesisError::RejectedOutput(rejection)) =
        error.as_ref()
    else {
        panic!("genesis execution did not reject an output: {error:?}");
    };
    let Some(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(refusal))) =
        rejection.reason.as_borrowed().baseline()
    else {
        panic!("a different rule rejected the genesis output: {rejection:?}");
    };
    refusal
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_founding_authority_or_notice_publishes_neither_schedule() {
    const COMMITTEE: &str = "keyed State genesis requires independent ML-DSA validators and either four fixed seats or signed PQ NPoS";
    let refusals = [
        "keyed State requires its exact signed Global ML-DSA genesis input",
        COMMITTEE,
        COMMITTEE,
        COMMITTEE,
        "Iroha invariant violation: the change set takes effect before its notice of 3 blocks",
    ];
    for (case, expected) in refusals.into_iter().enumerate() {
        let mut config = config();
        match case {
            0 => config.genesis_key = KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519),
            1 => config.validator_keys = None, // ordinary fixture BLS roster
            2 => config.genesis_key = config.validator_keys.as_ref().unwrap()[0].clone(),
            3 => config = npos_config(), // ML-DSA voting alone leaves the BLS beacon.
            _ => {
                let too_early = genesis::genesis_recipe([3, 5], [[1; 32], [2; 32]])
                    .unwrap()
                    .0;
                *config.genesis_parameters.last_mut().unwrap() = Parameter::Custom(too_early);
            }
        }
        let crypto =
            CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
        let Err(failure) = CertifiedTestChain::prepare_with_crypto_policy(config, crypto)
            .and_then(CertifiedTestChain::from_prepared)
        else {
            panic!("invalid signed founding case {case} was accepted");
        };
        assert_eq!(refusal(&failure), expected, "founding case {case}");
        let view = failure.state.view();
        assert!(view.world().runtime_change_sets().is_empty());
        assert_eq!(
            view.world().runtime_selection(),
            &crate::runtime::founded_selection().unwrap()
        );
    }
}

fn stock_chain() -> (CertifiedTestChain, Vec<KeyPair>) {
    let stock = genesis::StockFounding {
        heights: [8, 10, 12],
        qualifications: [[0x44; 32], [0x45; 32], [0x46; 32]],
    };
    let mut config = config();
    *config.genesis_parameters.last_mut().unwrap() = Parameter::Custom(
        genesis::genesis_recipe_with([4, 6], [[0x43; 32], [0xac; 32]], Some(stock))
            .unwrap()
            .0,
    );
    let keys = config.validator_keys.clone().unwrap();
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, crypto).unwrap();
    let chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    let view = chain.state().view();
    assert_eq!(view.world().runtime_change_sets().len(), 5);
    assert!(
        view.world()
            .runtime_change_sets()
            .iter()
            .all(|(_, record)| {
                record.status == ChangeSetStatusV1::Scheduled && record.attestations.is_empty()
            })
    );
    assert_eq!(
        view.world().runtime_selection(),
        &crate::runtime::founded_selection().unwrap()
    );
    drop(view);
    (chain, keys)
}

/// Record the support each validator's own node signs for the step due in two blocks: one
/// block still has to carry it.
/// Drafting runs the ordinary release checks against the committed selection.
fn support_coming_step(chain: &CertifiedTestChain, keys: &[KeyPair], time_ms: u64) {
    let committee: Vec<_> = chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect();
    let (id, record) = {
        let view = chain.state().view();
        let Some((id, record)) = view
            .world()
            .runtime_change_sets()
            .iter()
            .find(|(_, record)| record.change_set.effective_height == chain.height() + 2)
        else {
            return;
        };
        let mut record = record.clone();
        for key in keys {
            let signed = crate::runtime::attestation::sign_support(
                view.world(),
                &committee,
                chain.height(),
                *id,
                key,
                [0x75; 32],
            )
            .unwrap();
            change_set::check_attestation(&record, *id, &signed, &committee).unwrap();
            change_set::record_attestation(&mut record, signed);
        }
        (*id, record)
    };
    chain.setup_world_at(time_ms, |tx| {
        tx.world.runtime_change_sets.insert(id, record);
    });
}

/// Founding schedules only. A withheld support lapses its step and every step after it.
/// The paid race on a local network covers the other case. There each validator's support is an
/// ordinary transaction, and all five steps activate. This fixture writes support straight into
/// World, which a keyed root rightly refuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_founding_steps_lapse_and_never_select_the_stock_profile() {
    let (mut chain, keys) = stock_chain();
    for height in 2..=12 {
        if height < 7 {
            support_coming_step(&chain, &keys, height * 1_000 - 1);
        }
        chain.commit_at(height * 1_000, Vec::new());
    }
    let view = chain.state().view();
    assert!(!crate::runtime::stock_replay::selected(
        view.world().runtime_selection()
    ));
    for (_, record) in view.world().runtime_change_sets().iter() {
        let at = record.change_set.effective_height;
        assert_eq!(
            record.status,
            if at < 8 {
                ChangeSetStatusV1::Activated(at)
            } else {
                ChangeSetStatusV1::Lapsed(at)
            },
        );
    }
}

fn cars_recipe() -> CustomParameter {
    genesis::taira_stock_genesis_recipe(
        [4, 6],
        [[0x43; 32], [0xac; 32]],
        genesis::StockFounding {
            heights: [8, 10, 12],
            qualifications: [[0x44; 32], [0x45; 32], [0x46; 32]],
        },
        14,
        [0x47; 32],
    )
    .unwrap()
    .0
}

fn cars_fees() -> RootFeePolicy {
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = SumeragiNposParameters::default().xor_asset_definition_id;
    fees.base_fee = iroha_primitives::numeric::Quantity::zero();
    fees.per_byte_fee = iroha_primitives::numeric::Quantity::zero();
    iroha_data_model::nexus::stock_race_tariff(fees).unwrap()
}

#[test]
fn cars_requires_one_original_marker_before_the_recipe() {
    let foundation = genesis::taira_foundation().unwrap().parameter.clone();
    let notice = notice().to_custom_parameter().unwrap();
    let recipe = cars_recipe();
    let signer = AccountId::new(key(0x51).public_key().clone());
    let source = signed(vec![foundation.clone(), notice.clone(), recipe.clone()]);
    let original = authenticate_genesis_block_intents(&source, &signer).unwrap();
    let intent = original
        .transaction_for(&source, 2)
        .unwrap()
        .keyed_intent
        .unwrap();
    assert_eq!(intent.root, FoundingRoot::TairaCars);
    let altered = CustomParameter::new(
        foundation.id().clone(),
        iroha_primitives::json::Json::new("00".repeat(32)),
    );
    let wrong =
        crate::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
            .unwrap();
    for (index, assignments) in [
        (2, vec![wrong, notice.clone(), recipe.clone()]),
        (2, vec![altered, notice.clone(), recipe.clone()]),
        (1, vec![notice.clone(), recipe.clone(), foundation.clone()]),
        (2, vec![foundation.clone(), notice, recipe, foundation]),
    ] {
        let other = signed(assignments);
        let original = authenticate_genesis_block_intents(&other, &signer).unwrap();
        assert!(original.transaction_for(&other, index).is_err());
    }
}

fn cars_config(
    seats: u8,
    foundation: CustomParameter,
    fees: RootFeePolicy,
    plan: CustomParameter,
) -> TestChainConfig {
    let mut config = npos_config();
    config.genesis_parameters.retain(
        |parameter| !matches!(parameter, Parameter::Custom(custom) if custom.id() == plan.id()),
    );
    let xmss: Vec<_> = (1u8..=seats).map(|byte| [byte; 40]).collect();
    config.genesis_parameters.extend([
        Parameter::Custom(fees.into_custom_parameter().unwrap()),
        Parameter::Custom(foundation),
        Parameter::Custom(plan),
        Parameter::Custom(pq_beacon_parameter_v1()),
        Parameter::Custom(iroha_data_model::sumeragi_finality::xmss_parameter_v1(&xmss).unwrap()),
    ]);
    config.validator_keys = Some((0x52..).take(usize::from(seats)).map(key).collect());
    config
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_cars_pq_genesis_schedules_six_steps_without_counting_any_support() {
    let foundation = genesis::taira_foundation().unwrap();
    let fees = cars_fees();
    let plan = cars_recipe();
    let config = cars_config(31, foundation.parameter.clone(), fees.clone(), plan.clone());
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, crypto).unwrap();
    let _context = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        prepared.manifest.chain_discriminant(),
    );
    let genesis = prepared.genesis.block();
    let (epoch, _) = crate::sumeragi::epoch::authenticated_genesis(genesis)
        .unwrap()
        .into_parts();
    assert_eq!(epoch.authorization.beacon, BeaconEpochBindingV1::PqV1);
    let committee: Vec<_> = epoch
        .committee
        .iter()
        .map(|member| member.validator.public_key().clone())
        .collect();
    assert_eq!(committee.len(), 31);
    crate::sumeragi::startup::apply_genesis(
        &prepared.state,
        genesis.clone(),
        &AccountId::new(prepared.genesis.public_key().clone()),
        ConsensusMode::Npos,
        None,
    )
    .unwrap();
    let view = prepared.state.view();
    let world = view.world();
    assert_eq!(world.runtime_selection(), &foundation.selection);
    assert!(
        world
            .runtime_definitions()
            .iter()
            .eq(foundation.definitions.iter())
    );
    let actual = world.parameters().root_fees().unwrap();
    assert_eq!(actual, &fees);
    iroha_data_model::nexus::check_stock_race_tariff(actual).unwrap();
    let changes = genesis::reconstruct(epoch.network_id, FoundingRoot::TairaCars, &plan).unwrap();
    assert!(world.game_sessions().is_empty());
    assert!(world.replay_game_sessions().is_empty());
    assert_eq!(world.runtime_change_sets().len(), 6);
    for change in changes {
        let id = change.id().unwrap();
        let record = world.runtime_change_sets().get(&id).unwrap();
        assert_eq!(record.change_set, change);
        assert_eq!(record.approved_height, 1);
        assert_eq!(record.status, ChangeSetStatusV1::Scheduled);
        assert_eq!(record.notice, notice().activation);
        assert!(record.attestations.is_empty());
        assert!(!change_set::ready(
            record,
            id,
            change.effective_height,
            u64::MAX,
            &committee
        ));
    }
}

/// Read the entire generated routing and governance policy through the node's
/// own parser. Do not inherit environment overrides or use any peer credentials.
fn generated_nexus(path: &std::path::Path) -> iroha_config::parameters::actual::Nexus {
    use iroha_config::{
        base::{read::ConfigReader, toml::TomlSource, util::Emitter},
        parameters::user,
    };
    let mut source = TomlSource::from_file(path)
        .unwrap_or_else(|_| panic!("failed to read rehearsal config {}", path.display()));
    let mut nexus = source.table_mut().remove("nexus").expect("missing [nexus]");
    let table = std::mem::take(nexus.as_table_mut().expect("expected [nexus] table"));
    drop(source);
    let user = ConfigReader::new()
        .without_env()
        .with_toml_source(TomlSource::new(path.to_owned(), table))
        .read_and_complete::<user::Nexus>()
        .expect("invalid generated Nexus configuration");
    let mut errors = Emitter::new();
    let parsed = user.parse(&mut errors);
    errors
        .into_result()
        .expect("invalid generated Nexus policy");
    parsed.unwrap()
}

/// Boot the configured network before signing any support. No selection,
/// governance module or validator support is injected into the committed world.
/// The overlay exercises admission and the actual ISI, without a public write.
fn first_cars_step(nexus: iroha_config::parameters::actual::Nexus, expect_parliament: bool) {
    use crate::{runtime::attestation, smartcontracts::Execute, tx::AcceptedTransaction};
    use iroha_data_model::{block::BlockHeader, isi::runtime_upgrade::AttestRuntimeSupportV1};
    use std::time::Duration;

    let plan = cars_recipe();
    let mut config = cars_config(
        4,
        genesis::taira_foundation().unwrap().parameter.clone(),
        cars_fees(),
        plan.clone(),
    );
    config.nexus = Some(nexus);
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, crypto.clone()).unwrap();
    let _context = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        prepared.manifest.chain_discriminant(),
    );
    let genesis = prepared.genesis.block();
    crate::sumeragi::startup::apply_genesis(
        &prepared.state,
        genesis.clone(),
        &AccountId::new(prepared.genesis.public_key().clone()),
        ConsensusMode::Npos,
        None,
    )
    .unwrap();
    let network = NetworkId::from_genesis_hash(genesis.hash());
    let steps = genesis::reconstruct(network, FoundingRoot::TairaCars, &plan).unwrap();
    assert_eq!(steps.len(), 6);
    let first = steps
        .iter()
        .min_by_key(|step| step.effective_height)
        .unwrap();
    let id = first.id().unwrap();
    let carrier = BlockHeader::new(2.try_into().unwrap(), Some(genesis.hash()), None, 2_000, 0);
    let mut block = prepared.state.block(carrier);
    let authority = AccountId::new(prepared.clock.public_key().clone());
    let committee = attestation::support_committee(&block.world, 2).unwrap();
    assert_eq!(committee.len(), 4);
    for (i, seat) in prepared.validator_keys.iter().enumerate() {
        let mut tx = block.transaction();
        let attestation =
            attestation::sign_support(&tx.world, &committee, 1, id, seat, [0x75; 32]).unwrap();
        let instruction = AttestRuntimeSupportV1 { attestation };
        let mut builder = TransactionBuilder::new(
            network,
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(1_999));
        let signed = builder
            .with_instructions([instruction.clone()])
            .sign(prepared.clock.private_key());
        let params = tx.world.parameters();
        AcceptedTransaction::validate_with_now(
            &signed,
            &network,
            params.sumeragi().max_clock_drift(),
            params.transaction(),
            &crypto,
            Duration::from_millis(2_000),
        )
        .expect("the signed support transaction passes stateless admission");
        let verdict = crate::tx::lane_policy_verdict(&signed, &tx);
        if !expect_parliament {
            let err = verdict.expect_err("support without a governance module");
            assert!(err.contains("requires a governance module"), "{err}");
            assert!(
                tx.world
                    .runtime_change_sets
                    .get(&id)
                    .unwrap()
                    .attestations
                    .is_empty()
            );
            continue;
        }
        verdict.expect("the generated universal lane admits the signed Cars attestation");
        instruction.execute(&authority, &mut tx).unwrap();
        let record = tx.world.runtime_change_sets.get(&id).unwrap();
        assert_eq!(record.attestations.len(), i + 1);
        assert_eq!(
            change_set::ready(record, id, first.effective_height, u64::MAX, &committee),
            i + 1 == committee.len()
        );
        tx.apply();
    }
}

/// Point TAIRA_CARS_REHEARSAL_CONFIG_DIR at the directory containing the four
/// disposable peer*.toml files produced by scripts/taira_deploy_genesis.py.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires four generated Taira rehearsal configs"]
async fn generated_taira_parliament_admits_first_cars_step() {
    let root = std::path::PathBuf::from(
        std::env::var_os("TAIRA_CARS_REHEARSAL_CONFIG_DIR")
            .expect("missing Taira rehearsal config directory"),
    );
    for peer in 0..4 {
        let nexus = generated_nexus(&root.join(format!("peer{peer}.toml")));
        assert_eq!(
            nexus.governance.default_module.as_deref(),
            Some("parliament"),
            "peer{peer} lacks the founding Parliament binding"
        );
        if peer == 0 {
            let mut missing = nexus.clone();
            missing.governance.default_module = None;
            first_cars_step(missing, false);
        }
        first_cars_step(nexus, true);
    }
}
