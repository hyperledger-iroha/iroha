//! Parliament on a network founded after the two recorded decisions. The operator that the signed
//! genesis fixed and all four validators activate it together, and neither can do it alone
//! (`specs/runtime/taira_parliament_bootstrap_v1.md`, "A later network on the Taira chain").

use std::collections::BTreeMap;

use eyre::{Result, ensure, eyre};
use integration_tests::{sandbox, sync::get_status_with_retry};
use iroha::blocking::Client;
use iroha_crypto::{KeyPair, Signature};
use iroha_data_model::{
    account::AccountId,
    governance::anonymous_ballot::{
        GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1, ParliamentBallotPurposeV1,
        ParliamentNetworkBootstrapV1, TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
    },
    isi::{SetParameter, taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1},
    parameter::{Parameter, sccp_operator},
    runtime::{
        lifecycle::ChangeSetStatusV1,
        taira_parliament_bootstrap::{
            TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1, TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
            TairaParliamentBootstrapCertificateV1, TairaParliamentBootstrapPlanV1,
        },
    },
};
use iroha_test_network::{Network, NetworkBuilder, init_instruction_registry};
use iroha_test_samples::ALICE_ID;
use tokio::runtime::Runtime;

use super::{LEAD_BLOCKS, anonymous_ballot, harness, require_inactive, sccp_trial};

/// Give the disposable network the chain label of Taira. Its genesis is neither recorded one.
fn on_taira(builder: NetworkBuilder) -> NetworkBuilder {
    builder.with_config_layer(|layer| {
        layer
            .write("chain", "fc56984b-2be7-431d-840e-21514d1883f0")
            .write(
                "chain_discriminant",
                i64::from(iroha_torii_shared::TAIRA_CHAIN_DISCRIMINANT),
            );
    })
}

/// The plan that the operator asks the four validators to sign.
fn plan(
    network: &Network,
    operator: &AccountId,
    release: [u8; 32],
) -> Result<TairaParliamentBootstrapPlanV1> {
    let client = network.client();
    let tip = harness::tip(&client)?;
    harness::await_height_on_every_peer(network, tip)?;
    let draft = harness::draft_on_every_validator(
        network,
        harness::PARLIAMENT_ANONYMOUS,
        tip + LEAD_BLOCKS,
        release,
    )?;
    Ok(TairaParliamentBootstrapPlanV1 {
        version: TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
        chain_id: network.chain_id(),
        network_id: network.network_id(),
        operation_id: draft.id.0,
        change_set: draft.change_set,
        notice: harness::NOTICE,
        committee: harness::runtime_view(&network.peers()[0])?
            .committee
            .try_into()
            .map_err(|_| eyre!("expected four validators"))?,
        expires_at_unix_ms: harness::block_time_ms(network, &client, tip)? + 3_600_000,
        authorization_digest: GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        release_digest: release,
        source_closure_digest: release,
        runtime_proposer: operator.clone(),
    })
}

/// Have every validator sign `plan`, also a wrong one that its own tool refuses to sign.
fn certify(
    network: &Network,
    plan: TairaParliamentBootstrapPlanV1,
) -> Result<TairaParliamentBootstrapCertificateV1> {
    let bytes = [
        TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1,
        norito::encode_canonical(&plan)?.as_slice(),
    ]
    .concat();
    let keys: BTreeMap<_, &KeyPair> = network
        .peers()
        .iter()
        .filter_map(|peer| peer.bls_key_pair())
        .map(|pair| (pair.public_key(), pair))
        .collect();
    let signatures = plan
        .committee
        .iter()
        .map(|seat| {
            let pair = keys
                .get(seat)
                .ok_or_else(|| eyre!("committee member is not a disposable validator"))?;
            Ok(Signature::try_new(pair.private_key(), &bytes)?)
        })
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| eyre!("expected four signatures"))?;
    Ok(TairaParliamentBootstrapCertificateV1 { plan, signatures })
}

/// Require that no validator recorded a change set.
fn nothing_scheduled(network: &Network) -> Result<()> {
    for peer in network.peers() {
        ensure!(
            harness::runtime_view(peer)?.records.is_empty(),
            "a refused certificate left a change set"
        );
    }
    Ok(())
}

/// Send each incomplete authority to a validator, which has to refuse it as an inactive definition.
fn refuse_incomplete_authority(
    network: &Network,
    runtime: &Runtime,
    operator: &Client,
    good: &TairaParliamentBootstrapPlanV1,
) -> Result<()> {
    let refuse = |sender: &Client, certificate| {
        let schedule = ScheduleTairaParliamentBootstrapV1 { certificate };
        runtime.block_on(require_inactive(sender, schedule.into()))
    };
    let stranger = network.client();
    ensure!(
        stranger.client().account() != operator.client().account(),
        "the stranger is the operator"
    );
    // All four validators signed, but another account sends the plan.
    refuse(&stranger, certify(network, good.clone())?)?;
    let changes: [fn(&mut TairaParliamentBootstrapPlanV1); 3] = [
        |plan| plan.runtime_proposer = ALICE_ID.clone(),
        |plan| plan.authorization_digest = TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        |plan| plan.committee.swap(0, 1),
    ];
    for change in changes {
        let mut wrong = good.clone();
        change(&mut wrong);
        refuse(operator, certify(network, wrong)?)?;
    }
    // The operator sends the right plan, but one validator did not sign.
    for seat in 0..4 {
        let mut certificate = certify(network, good.clone())?;
        certificate.signatures[seat] = certificate.signatures[(seat + 1) % 4].clone();
        refuse(operator, certificate)?;
    }
    let tip = harness::tip(operator)?;
    harness::carry_to_height(
        network,
        operator,
        tip + 1,
        "refused Parliament certificates",
    )?;
    nothing_scheduled(network)
}

/// Schedule and attest `plan`, and wait for the activation on every validator.
fn activate(
    network: &Network,
    operator: &Client,
    plan: TairaParliamentBootstrapPlanV1,
) -> Result<ParliamentNetworkBootstrapV1> {
    let certificate = certify(network, plan)?;
    certificate.verify()?;
    let plan = certificate.plan.clone();
    let scheduled = harness::ScheduledChangeSet {
        id: plan.change_set.id()?,
        change_set: plan.change_set.clone(),
    };
    let schedule = ScheduleTairaParliamentBootstrapV1 { certificate };
    let height = harness::submit_applied(operator, schedule.into())?;
    harness::await_height_on_every_peer(network, height)?;
    for peer in network.peers() {
        ensure!(
            harness::runtime_view(peer)?
                .record(scheduled.id)
                .is_some_and(|record| record.status == ChangeSetStatusV1::Scheduled
                    && record.change_set == scheduled.change_set
                    && record.attestations.is_empty()),
            "a validator did not schedule the certified change set"
        );
    }
    harness::attest_on_every_validator(network, operator, &scheduled)?;
    harness::await_activation(network, operator, scheduled)?;
    Ok(ParliamentNetworkBootstrapV1 {
        authorization_digest: plan.authorization_digest,
        plan: plan.id()?,
    })
}

#[test]
#[ignore = "starts and restarts four validator processes"]
fn operator_and_all_validators_activate_parliament_on_the_founding_recipe() -> Result<()> {
    init_instruction_registry();
    let context = "operator_parliament_founding";
    let builder = on_taira(sccp_trial::builder(Vec::new())?);
    let (network, runtime) = sandbox::start_network_blocking_or_skip(builder, context)?
        .ok_or_else(|| eyre!("this test needs four validator processes"))?;
    runtime.block_on(network.ensure_blocks(1))?;
    let key = sccp_trial::operator();
    let id = AccountId::new(key.public_key().clone());
    let operator = network.peer().client_for(&id, key.private_key().clone());
    let good = plan(&network, &id, [0x42; 32])?;
    refuse_incomplete_authority(&network, &runtime, &operator, &good)?;

    let plan = plan(&network, &id, [0x42; 32])?;
    let change = plan.change_set.id()?;
    activate(&network, &operator, plan.clone())?;
    eprintln!("OPERATOR_PARLIAMENT stage=activated validators=4");
    // The certificate is spent, and the activation survives a stop of all four validators.
    let spent = ScheduleTairaParliamentBootstrapV1 {
        certificate: certify(&network, plan)?,
    };
    runtime.block_on(require_inactive(&operator, spent.clone().into()))?;
    let height = get_status_with_retry(&operator)?.blocks;
    runtime.block_on(async {
        network.shutdown().await;
        network
            .restart_with_first_validator_layer(&Default::default())
            .await?;
        network.ensure_blocks(height).await
    })?;
    for peer in network.peers() {
        let view = harness::runtime_view(peer)?;
        ensure!(
            view.records.len() == 1
                && view.record(change).is_some_and(|record| {
                    view.selection_id_hex == record.change_set.successor.to_string()
                        && matches!(record.status, ChangeSetStatusV1::Activated(_))
                }),
            "a validator lost the activation on restart"
        );
    }
    runtime.block_on(require_inactive(&operator, spent.into()))?;
    runtime.block_on(sccp_trial::check_founding(&network.peer().torii_url()))?;
    eprintln!("OPERATOR_PARLIAMENT stage=restarted validators=4");
    Ok(())
}

#[test]
#[ignore = "requires four disposable validators, native DKG workers and the three ballot examples"]
fn a_vote_runs_under_the_certificate_of_the_operator_and_all_validators() -> Result<()> {
    let context = "operator_parliament_vote";
    // ALICE runs the vote of the shared corridor, so ALICE is the operator of this genesis.
    let builder = on_taira(super::builder(context)?).with_genesis_instruction(SetParameter::new(
        Parameter::Custom(sccp_operator::custom_parameter(&ALICE_ID)?),
    ));
    // The network drops before its runtime and beacon owners on every error path.
    let provisioned = anonymous_ballot::start_provisioned(builder, context, false)?;
    let (network, runtime, _) = &provisioned;
    let daemon = std::env::var_os("TEST_NETWORK_BIN_IROHAD")
        .ok_or_else(|| eyre!("the matching daemon is required"))?;
    let digest = super::candidate_daemon_digest(std::fs::File::open(daemon)?)?;
    let plan = plan(network, &ALICE_ID, digest)?;
    let bootstrap = activate(network, &network.client(), plan)?;
    eprintln!("BALLOT_STAGE stage=operator_activated validators=4");
    anonymous_ballot::exercise(
        network,
        runtime,
        digest,
        ParliamentBallotPurposeV1::NetworkBootstrap(bootstrap),
    )?;
    let (network, runtime, _beacon) = provisioned;
    runtime.block_on(network.shutdown_and_release());
    Ok(())
}
