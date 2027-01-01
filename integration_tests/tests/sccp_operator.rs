//! SCCP test-network operator on four production validator processes (`specs/sccp.md` §4.14.8).
//!
//! Signed genesis seats the operator with the public Taira founding selection, exactly as
//! `iroha taira seat-parliament --sccp-operator-public-key` does. The operator then brings a TON
//! testnet route as far as it can go without a light client while both launch gates stay closed,
//! and an ordinary authorized proposer still cannot pass them. Two control networks omit one
//! signed genesis field each, which shows that those fields alone cause the behaviour.
//!
//! This is the test-network path only. It is no evidence for a Parliament enactment.

#[path = "sccp_lanes/native_read.rs"]
mod native_read;

use std::{num::NonZeroU64, time::Duration};

use eyre::{Result, ensure, eyre};
use integration_tests::{sandbox, sync::get_status_with_retry_at_least};
use iroha::{
    blocking::Client,
    crypto::{Algorithm, KeyPair},
    data_model::{
        bridge::SccpNetworkV1,
        isi::{governance::ProposeSccpRouteGovernance, sccp::InitializeSccpV1},
        parameter::{SumeragiParameter, sccp_operator, system::SumeragiNposParameters},
        prelude::*,
        sccp::{
            deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpTonDeploymentV1},
            governance::{
                SccpActivateLightClientProfileActionV1, SccpGovernanceActionV1,
                SccpGovernanceProposalV1, SccpGovernanceSubjectV1, SccpRegisterRouteActionV1,
                SccpRouteRevisionActionV1,
            },
            params::{SCCP_MIN_HEARTBEAT_MS_V1, SccpParametersV1},
            registry::SccpRouteActivationV1,
        },
        transaction::FeePaymentIntent,
    },
};
use iroha_executor_data_model::permission::sccp::CanProposeSccpRouteGovernance;
use iroha_model_base::metadata::Metadata;
use iroha_sccp::{
    light_client::profile::SccpLcProfileCatalogV1,
    v1::{
        finality::verify_certificate,
        ton_cell::{TonMinterInitV1, locked_code_refs, minter_account_id},
    },
};
use iroha_test_network::{NetworkBuilder, init_instruction_registry};
use iroha_test_samples::ALICE_ID;
use iroha_torii_shared::route_catalog::sccp as routes;

const NETWORK: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
const MAX_WRAPPED_SUPPLY: u128 = 1_000_000_000_000;

/// Which of the two signed genesis fields a network carries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Genesis {
    Complete,
    WithoutOperator,
    WithoutFoundation,
}

fn builder(operator: &AccountId, genesis: Genesis) -> Result<NetworkBuilder> {
    let epoch = NonZeroU64::new(SCCP_MIN_HEARTBEAT_MS_V1 / 1_000).expect("nonzero epoch");
    let npos = SumeragiNposParameters {
        epoch_length_blocks: epoch,
        max_validators: 4,
        ..SumeragiNposParameters::default()
    };
    // Preserve the generated NPoS profile's original deterministic custody key.
    let custody = AccountId::new(
        KeyPair::try_from_seed(
            b"iroha_test_network::npos_bootstrap_gas_account".to_vec(),
            Algorithm::Ed25519,
        )?
        .public_key()
        .clone(),
    );
    let mut staking = iroha_genesis::default_staking_policy(
        npos.xor_asset_definition_id.clone(),
        custody.clone(),
        custody,
    );
    staking.unbonding_delay_ms = 1_814_400_000;
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_sink_account_id = ALICE_ID.clone();
    fees.base_fee = "0".parse()?;
    fees.per_byte_fee = "0".parse()?;
    fees.per_instruction_fee = "0".parse()?;
    fees.per_gas_unit_fee = "0".parse()?;
    let proposal_permission: Permission = CanProposeSccpRouteGovernance.into();
    let mut instructions: Vec<InstructionBox> = vec![
        Register::account(Account::new(operator.clone())).into(),
        InitializeSccpV1 {
            parameters: SccpParametersV1::taira_default(),
            reset_nonce: [0x5a; 32],
        }
        .into(),
        Grant::account_permission(proposal_permission.clone(), ALICE_ID.clone()).into(),
    ];
    let mut network = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_npos_genesis_bootstrap(1_000_u64.into())
        .with_genesis_staking_policy(staking)
        .with_block_cadence(Duration::from_secs(1))
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(epoch),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            fees.into_custom_parameter()?,
        )))
        .with_config_layer(|layer| {
            // No external chain is part of this fixture, so avoid public RPC polls.
            layer.write(["sccp", "keeper", "watch"], false);
            layer.write(["sccp", "light_client_keeper", "enabled"], false);
            layer.write(
                ["nexus", "storage", "local_budget_bytes"],
                1_073_741_824_i64,
            );
        });
    if genesis != Genesis::WithoutFoundation {
        network = network.with_genesis_instruction(SetParameter::new(Parameter::Custom(
            iroha_core::runtime::catalog::taira_genesis_parameter_v1()?,
        )));
    }
    if genesis == Genesis::WithoutOperator {
        // An ordinary proposer reaches the ballot check and not merely a missing permission.
        instructions.push(Grant::account_permission(proposal_permission, operator.clone()).into());
    } else {
        network = network.with_genesis_instruction(SetParameter::new(Parameter::Custom(
            sccp_operator::custom_parameter(operator)?,
        )));
    }
    Ok(network.with_genesis_post_bootstrap_isi(instructions))
}

fn select_second_profile(network_id: NetworkId) -> Result<SccpGovernanceProposalV1> {
    Ok(SccpGovernanceProposalV1 {
        network_id,
        base_revisions: vec![(SccpGovernanceSubjectV1::LightClient(NETWORK), 0).into()],
        actions: vec![SccpGovernanceActionV1::ActivateLightClientProfile(
            SccpActivateLightClientProfileActionV1 {
                network: NETWORK,
                version: 2,
                profile_hash: SccpLcProfileCatalogV1::compiled()
                    .profile_hash(NETWORK, 2)
                    .ok_or_else(|| eyre!("this release lacks the second TON testnet profile"))?,
            },
        )],
    })
}

fn profile_version(client: &Client) -> Result<u32> {
    let view = native_read::read(client, routes::CAPABILITIES, |bounded| {
        bounded.sccp().capabilities()
    })?;
    view.light_client_profiles
        .iter()
        .find(|profile| profile.network == NETWORK)
        .map(|profile| profile.version)
        .ok_or_else(|| eyre!("no TON testnet profile status"))
}

/// Commit one proposal and return the reason its exact transaction was rejected, if it was.
fn propose(client: &Client, proposal: &SccpGovernanceProposalV1) -> Result<Option<String>> {
    let draft = client.account_client().prepare_transaction(
        iroha::client::AccountTransactionDraft::new(
            vec![InstructionBox::from(ProposeSccpRouteGovernance {
                proposal: proposal.clone(),
            })],
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        ),
    )?;
    let signed = client.account_client().sign_transaction(draft)?;
    let submitted = client.submit_transaction_and_wait(&signed);
    let details = client
        .client()
        .get_transaction_details(signed.hash_as_entrypoint())?;
    let committed = &details.transaction;
    ensure!(
        matches!(committed.entrypoint(), TransactionEntrypoint::External(original) if original == &signed),
        "the committed transaction must be the exact signed proposal"
    );
    let rejection = committed
        .result()
        .as_ref()
        .err()
        .map(|reason| format!("{reason:?}"));
    ensure!(
        submitted.is_ok() == rejection.is_none(),
        "submission {submitted:?} disagrees with the committed result {rejection:?}"
    );
    Ok(rejection)
}

fn expect_refusal(client: &Client, proposal: &SccpGovernanceProposalV1, why: &str) -> Result<()> {
    let rejection =
        propose(client, proposal)?.ok_or_else(|| eyre!("the proposal must be refused: {why}"))?;
    ensure!(rejection.contains(why), "expected {why:?}, got {rejection}");
    Ok(())
}

#[test]
fn four_validators_let_only_the_genesis_operator_install_a_ton_route() -> Result<()> {
    init_instruction_registry();
    let operator_key = KeyPair::try_from_seed(vec![0x5a; 32], Algorithm::Ed25519)?;
    let operator = AccountId::new(operator_key.public_key().clone());
    let (network, runtime) = sandbox::start_network_blocking_or_skip(
        builder(&operator, Genesis::Complete)?,
        stringify!(four_validators_let_only_the_genesis_operator_install_a_ton_route),
    )?
    .ok_or_else(|| eyre!("the operator test requires four actual validator processes"))?;
    let result = (|| -> Result<()> {
        runtime.block_on(network.ensure_blocks(1))?;
        ensure!(network.peers().len() == 4);
        let proposer = network.peers()[0].client();
        let operator_client =
            network.peers()[1].client_for(&operator, operator_key.private_key().clone());
        let network_id = network.network_id();
        let capabilities = native_read::read(&proposer, routes::CAPABILITIES, |bounded| {
            bounded.sccp().capabilities()
        })?;
        ensure!(&capabilities.network_id == network_id.as_bytes());
        let generation = native_read::read(&proposer, routes::COMMITTEE, |bounded| {
            bounded.sccp().committee(1)
        })?;
        let select_profile = select_second_profile(network_id)?;
        // The same permission that a Parliament proposer holds does not confer the operator's.
        expect_refusal(&proposer, &select_profile, "ParliamentBallotUnavailable")?;
        ensure!(propose(&operator_client, &select_profile)?.is_none());

        let [minter_code, wallet_code, bucket_code] = locked_code_refs();
        let initial_committee = SccpCommitteePinV1 {
            generation: generation.generation,
            committee_root: generation.committee_root,
            start_height: generation.start_height,
            until_ms: generation.deadline_ms,
        };
        let master_account = minter_account_id(
            &TonMinterInitV1 {
                network: NETWORK,
                taira_network_id: capabilities.network_id,
                consensus_instance: capabilities.consensus_instance,
                route_revision: 1,
                max_supply: MAX_WRAPPED_SUPPLY,
                pin: initial_committee,
                keys: generation.keys.clone(),
                wallet_code,
                bucket_code,
            },
            minter_code,
        )
        .map_err(|error| eyre!("native TON StateInit: {error:?}"))?;
        let register = |master_account| SccpGovernanceProposalV1 {
            network_id,
            base_revisions: vec![(SccpGovernanceSubjectV1::Route(NETWORK), 0).into()],
            actions: vec![SccpGovernanceActionV1::RegisterRoute(
                SccpRegisterRouteActionV1 {
                    network: NETWORK,
                    revision: 1,
                    deployment: SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                        master_account,
                        minter_code,
                        wallet_code,
                        bucket_code,
                    }),
                    initial_committee,
                    max_wrapped_supply: MAX_WRAPPED_SUPPLY,
                },
            )],
        };
        // The operator replaces the ballot, never the native checks of the deployment.
        let mut foreign = master_account;
        foreign[0] ^= 1;
        expect_refusal(
            &operator_client,
            &register(foreign),
            "differs from the exact native StateInit",
        )?;
        let registration = register(master_account);
        ensure!(propose(&operator_client, &registration)?.is_none());
        expect_refusal(&operator_client, &registration, "stale proposal")?;
        // Activation admits value, so it still needs a usable light client.
        expect_refusal(
            &operator_client,
            &SccpGovernanceProposalV1 {
                network_id,
                base_revisions: vec![(SccpGovernanceSubjectV1::Route(NETWORK), 1).into()],
                actions: vec![SccpGovernanceActionV1::ActivateRevision(
                    SccpRouteRevisionActionV1 {
                        network: NETWORK,
                        revision: 1,
                    },
                )],
            },
            "the SCCP light client is not usable",
        )?;

        let height = operator_client
            .client()
            .get_sumeragi_status()?
            .committed_height;
        runtime.block_on(network.ensure_blocks(height))?;
        for peer in network.peers() {
            let client = peer.client();
            get_status_with_retry_at_least(&client, height)?;
            let view = native_read::read(&client, routes::CAPABILITIES, |bounded| {
                bounded.sccp().capabilities()
            })?;
            ensure!(!view.parliament_binding_ballot_available && !view.reconciliation_available);
            ensure!(profile_version(&client)? == 2);
            let registry = native_read::read(&client, routes::REGISTRY, |bounded| {
                bounded.sccp().registry()
            })?;
            for route in &registry {
                ensure!(route.revisions.len() == usize::from(route.network == NETWORK));
            }
            let staged = registry
                .iter()
                .find(|route| route.network == NETWORK)
                .and_then(|route| route.revisions.get(&1))
                .ok_or_else(|| eyre!("every validator must hold the registered revision"))?;
            ensure!(staged.activation == SccpRouteActivationV1::Staged && !staged.ever_activated);
            ensure!(staged.destination_word == master_account);
            ensure!(staged.initial_committee == initial_committee);
            ensure!(staged.liability == 0 && staged.max_wrapped_supply == MAX_WRAPPED_SUPPLY);
            let proposals = native_read::read(&client, routes::GOVERNANCE_PROPOSALS, |bounded| {
                bounded.sccp().governance_proposals()
            })?;
            ensure!(
                proposals.is_empty(),
                "the operator's enactments are not Parliament proposals"
            );
            let certificate = native_read::finality(
                &client,
                NonZeroU64::new(staged.registered_at_height).expect("nonzero height"),
            )?;
            verify_certificate(
                &capabilities.consensus_instance,
                &certificate.qc,
                &certificate.header,
                &certificate.aggregate_signature,
                &generation.keys,
            )?;
        }
        Ok(())
    })();
    runtime.block_on(network.shutdown());
    result
}

/// The same account proposes the same action on a network whose genesis omits one field.
fn genesis_without_a_field_refuses(genesis: Genesis, test: &str, why: &str) -> Result<()> {
    init_instruction_registry();
    let key = KeyPair::try_from_seed(vec![0x5a; 32], Algorithm::Ed25519)?;
    let account = AccountId::new(key.public_key().clone());
    let (network, runtime) =
        sandbox::start_network_blocking_or_skip(builder(&account, genesis)?, test)?
            .ok_or_else(|| eyre!("the control requires four actual validator processes"))?;
    let result = (|| -> Result<()> {
        runtime.block_on(network.ensure_blocks(1))?;
        ensure!(network.peers().len() == 4);
        let client = network.peers()[1].client_for(&account, key.private_key().clone());
        let proposal = select_second_profile(network.network_id())?;
        expect_refusal(&client, &proposal, why)?;
        let height = client.client().get_sumeragi_status()?.committed_height;
        runtime.block_on(network.ensure_blocks(height))?;
        for peer in network.peers() {
            let client = peer.client();
            get_status_with_retry_at_least(&client, height)?;
            ensure!(profile_version(&client)? == 1);
        }
        Ok(())
    })();
    runtime.block_on(network.shutdown());
    result
}

#[test]
fn four_validators_give_the_same_account_no_power_without_the_genesis_operator() -> Result<()> {
    genesis_without_a_field_refuses(
        Genesis::WithoutOperator,
        stringify!(four_validators_give_the_same_account_no_power_without_the_genesis_operator),
        "ParliamentBallotUnavailable",
    )
}

#[test]
fn four_validators_refuse_the_second_profile_without_the_founding_selection() -> Result<()> {
    genesis_without_a_field_refuses(
        Genesis::WithoutFoundation,
        stringify!(four_validators_refuse_the_second_profile_without_the_founding_selection),
        "runtime selection lacks",
    )
}
