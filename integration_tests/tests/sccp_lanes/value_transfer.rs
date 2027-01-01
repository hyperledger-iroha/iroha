//! XOR out of Taira and back into it on four production validator processes.
//!
//! Genesis names a test-network operator, so the route opens without the Parliament
//! (`specs/sccp.md` §4.14.8). The Ethereum side is local: its sync committees sign with known
//! keys. Everything on Taira is the production path: the lock, the certificate that a
//! destination checks, the light client, the recipient's fee-exempt claim and the release.

use super::*;
use iroha::{
    blocking::Client,
    data_model::{
        ValidationFail,
        account::AccountAddress,
        bridge::SccpNetworkV1,
        isi::sccp::{AdvanceSccpLightClientV1, RecordSccpMessage, SubmitSccpInboundMessageV1},
        parameter::{CustomParameter, sccp_operator},
        query::error::{FindError, QueryExecutionFail},
        sccp::{
            deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1},
            escrow::{sccp_network_escrow_account_id_v1, sccp_taira_xor_asset_definition_id},
            governance::{
                SccpInitializeLightClientActionV1, SccpRegisterRouteActionV1,
                SccpRouteRevisionActionV1,
            },
            inbound::SccpInboundStatusV1,
            light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
        },
        transaction::TransactionBuilder,
    },
    query::QueryError,
};
use iroha_core::runtime::catalog::sccp_genesis_parameter_v1;
use iroha_sccp::{
    api::SccpProofHeightV1,
    light_client::{
        ethereum::{
            EthereumAncestryV1, EthereumEventSelectorV1, EthereumLogRefV1, EthereumProofAnchorV1,
            EthereumSourceProofV1,
        },
        profile::ETHEREUM_MAINNET,
        proof::SccpSourceProofV1,
    },
    test_support::ethereum::{
        SyntheticBeaconChainV1, SyntheticBlockFieldsV1, execution_header_rlp, execution_of,
        receipt_root_and_proof, successful_receipt, transfer_log,
    },
    v1::{
        amount::taira_units,
        evm_abi::{ConstructorArgsV1, TransferToTairaLogV1},
        payload::SccpTransferPayloadV1,
        proof::{DestinationV1, verify_transfer},
    },
};

const NETWORK: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;
pub(super) const REVISION: u32 = 1;
const XOR: u128 = 1_000_000_000;
/// The two weakest of the four validators stand to lose 1,000 XOR each, which covers the cap.
const CAP: u128 = 1_000 * XOR;
const SENT: u32 = 50;
/// Less than a tenth of the cap, so that the claim is released at once.
const RETURNED: u32 = 20;
/// How far the light client is behind when the recipient claims: about eleven days.
const PERIODS_BEHIND: u64 = 10;
const SLOTS_PER_PERIOD: u64 = 8_192;
/// The holder on Ethereum.
const HOLDER: [u8; 20] = [0x55; 20];

pub(super) fn no_fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), None)
}

pub(super) fn genesis_parameter(parameter: CustomParameter) -> SetParameter {
    SetParameter::new(Parameter::Custom(parameter))
}

/// The newest signature slot at `now_ms` whose finalized block lies in the same sync period.
fn newest_signature_slot(now_ms: u64) -> u64 {
    let slot = ETHEREUM_MAINNET.slot_at_ms(now_ms) - 1;
    let into_period = slot % SLOTS_PER_PERIOD;
    if into_period < 128 {
        slot - into_period - 1
    } else {
        slot
    }
}

/// Units of XOR that `account` holds. An account that holds none has no asset entry.
pub(super) fn balance(client: &Client, account: &AccountId) -> Result<u128> {
    let id = AssetId::new(sccp_taira_xor_asset_definition_id(), account.clone());
    let asset = match client.client().query_single(FindAssetById::new(id)) {
        Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(_),
        )))) => return Ok(0),
        found => found?,
    };
    taira_units(asset.value().as_numeric()).map_err(|error| eyre!("balance: {error}"))
}

/// Submit `instructions` as Alice and return the height at which they are committed.
pub(super) fn commit(client: &Client, instructions: Vec<InstructionBox>) -> Result<u64> {
    client.submit_all(instructions, no_fee())?;
    Ok(client.client().get_sumeragi_status()?.committed_height)
}

/// Enact `action` as the test-network operator.
pub(super) fn enact(
    client: &Client,
    subject: SccpGovernanceSubjectV1,
    revision: u64,
    action: SccpGovernanceActionV1,
) -> Result<u64> {
    let proposal = SccpGovernanceProposalV1 {
        network_id: *client.client().network_id(),
        base_revisions: vec![(subject, revision).into()],
        actions: vec![action],
    };
    commit(client, vec![ProposeSccpRouteGovernance { proposal }.into()])
}

/// Run `check` on every validator once it has applied `height`.
pub(super) fn on_every_peer(
    network: &Network,
    height: u64,
    check: impl Fn(&Client) -> Result<()>,
) -> Result<()> {
    ensure!(network.peers().len() == 4);
    for peer in network.peers() {
        let client = peer.client();
        get_status_with_retry_at_least(&client, height)?;
        check(&client).map_err(|error| error.wrap_err(format!("peer {}", peer.mnemonic())))?;
    }
    Ok(())
}

/// Check the locked value as the registry and the escrow each report it.
pub(super) fn check_locked(client: &Client, network: SccpNetworkV1, units: u128) -> Result<()> {
    let route = native_read::read(client, routes::REGISTRY, |bounded| {
        bounded.sccp().registry()
    })?
    .into_iter()
    .find(|route| route.network == network)
    .ok_or_else(|| eyre!("the registry has no route to {}", network.profile_key()))?;
    let revision = &route.revisions[&REVISION];
    ensure!(
        revision.liability == units,
        "liability {} instead of {units}",
        revision.liability
    );
    let escrow = sccp_network_escrow_account_id_v1(client.client().network_id(), network)
        .ok_or_else(|| eyre!("the network has an escrow"))?;
    ensure!(route.escrow == escrow);
    let held = balance(client, &escrow)?;
    ensure!(held == units, "the escrow holds {held} instead of {units}");
    Ok(())
}

/// A finalized burn of `units` for `recipient`, and the claim that proves it.
fn burn(
    chain: &SyntheticBeaconChainV1,
    network_id: &[u8; 32],
    deployment: [u8; 20],
    recipient: &AccountId,
    units: u128,
    signature_slot: u64,
) -> Result<([u8; 32], SubmitSccpInboundMessageV1)> {
    let payload = SccpTransferPayloadV1::inbound(
        NETWORK,
        0,
        REVISION,
        units,
        HOLDER.to_vec(),
        AccountAddress::from_account_id(recipient)?.canonical_bytes()?,
    )?;
    let message_id = payload.message_id(network_id)?;
    let payload = payload.encode()?;
    let (receipts_root, receipt_proof) = receipt_root_and_proof(
        &[successful_receipt(vec![transfer_log(
            deployment,
            &TransferToTairaLogV1 {
                message_id,
                sender: HOLDER,
                nonce: 0,
                payload: payload.clone(),
            },
        )])],
        0,
    );
    let burned_at = signature_slot - 70;
    let event_header = execution_header_rlp(&SyntheticBlockFieldsV1 {
        parent_hash: [0x11; 32],
        number: burned_at,
        timestamp: chain.slot_unix_ms(burned_at) / 1_000,
        state_root: [0x22; 32],
        receipts_root,
    });
    let proof = SccpSourceProofV1::Ethereum(EthereumSourceProofV1 {
        anchor: EthereumProofAnchorV1::FinalityUpdate(Box::new(
            chain.finality_update_for(execution_of(&event_header), signature_slot),
        )),
        ancestry: EthereumAncestryV1::SameBlock,
        event_header,
        transaction_index: 0,
        receipt_proof,
        event: EthereumEventSelectorV1::TransferToTaira(EthereumLogRefV1 { log_index: 0 }),
    })
    .to_bytes()?;
    Ok((
        message_id,
        SubmitSccpInboundMessageV1 {
            network: NETWORK,
            revision: REVISION,
            payload,
            proof,
        },
    ))
}

#[test]
fn four_validators_move_xor_to_ethereum_and_back() -> Result<()> {
    init_instruction_registry();
    let builder = configured_builder(
        SccpParametersV1::taira_default(),
        None,
        10_000,
        Duration::from_secs(1),
    )
    .with_genesis_instruction(genesis_parameter(sccp_operator::custom_parameter(
        &ALICE_ID,
    )?))
    .with_genesis_instruction(genesis_parameter(sccp_genesis_parameter_v1()?));
    let (network, runtime) = sandbox::start_network_blocking_or_skip(
        builder,
        stringify!(four_validators_move_xor_to_ethereum_and_back),
    )?
    .ok_or_else(|| eyre!("a transfer needs four actual validator processes"))?;
    let result = (|| -> Result<()> {
        runtime.block_on(network.ensure_blocks(1))?;
        let client = network.peers()[0].client();
        get_status_with_retry_at_least(&client, 1)?;
        let network_id = *client.client().network_id();
        let capabilities = read_capabilities(&client)?;
        ensure!(
            !capabilities.parliament_binding_ballot_available
                && !capabilities.reconciliation_available,
            "the operator needs neither launch approval"
        );
        let committee = agreed_generation(&network, 1)?;

        // Open the route.
        let ethereum = SyntheticBeaconChainV1::mainnet();
        let signature_slot = newest_signature_slot(wall_time_ms()?);
        let period = signature_slot / SLOTS_PER_PERIOD;
        let trusted_period = period - PERIODS_BEHIND;
        let trusted_slot = trusted_period * SLOTS_PER_PERIOD + 64;
        enact(
            &client,
            SccpGovernanceSubjectV1::LightClient(NETWORK),
            0,
            SccpGovernanceActionV1::InitializeLightClient(SccpInitializeLightClientActionV1 {
                network: NETWORK,
                expected: SccpLcInitExpectationV1::Absent,
                params: SccpLightClientParamsV1::defaults_for(NETWORK)
                    .ok_or_else(|| eyre!("Ethereum has light-client defaults"))?,
                bootstrap: ethereum.bootstrap_with_execution(
                    trusted_slot,
                    &ethereum.synthetic_execution(trusted_slot),
                ),
            }),
        )?;
        let constructor = ConstructorArgsV1 {
            taira_network_id: *network_id.as_bytes(),
            consensus_instance: capabilities.consensus_instance,
            network: NETWORK,
            route_revision: REVISION,
            max_wrapped_supply: CAP,
            pin: SccpCommitteePinV1 {
                generation: committee.generation,
                committee_root: committee.committee_root,
                start_height: committee.start_height,
                until_ms: committee.deadline_ms,
            },
        };
        let deployment = SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: constructor.address(),
            runtime_code_hash: [8; 32],
        });
        enact(
            &client,
            SccpGovernanceSubjectV1::Route(NETWORK),
            0,
            SccpGovernanceActionV1::RegisterRoute(SccpRegisterRouteActionV1 {
                network: NETWORK,
                revision: REVISION,
                deployment,
                initial_committee: constructor.pin,
                max_wrapped_supply: CAP,
            }),
        )?;
        let open = enact(
            &client,
            SccpGovernanceSubjectV1::Route(NETWORK),
            1,
            SccpGovernanceActionV1::ActivateRevision(SccpRouteRevisionActionV1 {
                network: NETWORK,
                revision: REVISION,
            }),
        )?;
        on_every_peer(&network, open, |client| check_locked(client, NETWORK, 0))?;

        // Taira to Ethereum.
        let sent = u128::from(SENT) * XOR;
        let alice = balance(&client, &ALICE_ID)?;
        let locked = commit(
            &client,
            vec![
                RecordSccpMessage {
                    network: NETWORK,
                    expected_revision: REVISION,
                    amount: SENT.into(),
                    recipient: HOLDER.to_vec(),
                }
                .into(),
            ],
        )?;
        let destination = DestinationV1 {
            network: NETWORK,
            route_revision: REVISION,
            destination_word: deployment.destination_word(),
        };
        on_every_peer(&network, locked, |client| {
            check_locked(client, NETWORK, sent)?;
            ensure!(balance(client, &ALICE_ID)? == alice - sent);
            let page = native_read::read(client, routes::OUTBOUND_BY_NONCE, |bounded| {
                bounded.sccp().outbound(NETWORK, REVISION, 0, 16)
            })?;
            let [record] = page.records.as_slice() else {
                return Err(eyre!("{} outbound records", page.records.len()));
            };
            // What the contract checks before it mints, with the committee it was deployed with.
            let bundle = native_read::read(client, routes::MESSAGE_PROOF, |bounded| {
                bounded
                    .sccp()
                    .message_proof(&record.message_id, SccpProofHeightV1::Record)
            })?;
            let certificate = &bundle.certificate;
            let verified = verify_certificate(
                &constructor.consensus_instance,
                &certificate.qc,
                &certificate.header,
                &certificate.aggregate_signature,
                &committee.keys,
            )?;
            let transfer = verify_transfer(
                &verified.header,
                &bundle.message_proof(),
                network_id.as_bytes(),
                &destination,
            )?;
            ensure!(transfer.message_id == record.message_id);
            ensure!(transfer.payload.amount == sent);
            ensure!(transfer.payload.recipient.bytes == HOLDER);
            Ok(())
        })?;

        // Ethereum to Taira. The recipient has no account and no XOR. It brings the light
        // client up to date, proves the burn and pays from the proceeds, in one transaction.
        let recipient = KeyPair::try_from_seed(vec![0x77; 32], Algorithm::Ed25519)?;
        let recipient_id = AccountId::new(recipient.public_key().clone());
        let returned = u128::from(RETURNED) * XOR;
        let (message_id, claim) = burn(
            &ethereum,
            network_id.as_bytes(),
            constructor.address(),
            &recipient_id,
            returned,
            signature_slot,
        )?;
        let light_client = native_read::read(&client, routes::LIGHT_CLIENTS, |bounded| {
            bounded.sccp().light_clients()
        })?
        .into_iter()
        .find(|light_client| light_client.params.network == NETWORK)
        .ok_or_else(|| eyre!("the Ethereum light client is absent"))?;
        let instructions: Vec<InstructionBox> = vec![
            Register::account(Account::new(recipient_id.clone())).into(),
            AdvanceSccpLightClientV1 {
                network: NETWORK,
                expected_state_hash: Some(light_client.state_hash),
                advance: ethereum
                    .catch_up_advance(trusted_period, period)
                    .to_bytes()?,
            }
            .into(),
            claim.clone().into(),
        ];
        let mut signed = TransactionBuilder::new(network_id, recipient_id.clone(), no_fee())
            .with_instructions(instructions);
        signed.set_creation_time(Duration::from_millis(wall_time_ms()?));
        client.submit_transaction_and_wait(&signed.try_sign(recipient.private_key())?)?;
        let claimed = client.client().get_sumeragi_status()?.committed_height;
        let fee = SccpParametersV1::taira_default().inbound_self_claim_fee;
        let check_released = |client: &Client| -> Result<()> {
            check_locked(client, NETWORK, sent - returned)?;
            ensure!(balance(client, &recipient_id)? == returned - fee);
            // Alice's account is also the fee sink of this network.
            ensure!(balance(client, &ALICE_ID)? == alice - sent + fee);
            let status = native_read::read(client, routes::MESSAGE, |bounded| {
                bounded.sccp().message(&message_id)
            })?;
            let record = &status
                .inbound()
                .ok_or_else(|| eyre!("not an inbound message: {status:?}"))?
                .record;
            ensure!(record.fee_due == fee, "the claim was not fee-exempt");
            ensure!(
                matches!(&record.status, SccpInboundStatusV1::Released(settled)
                    if settled.payout == returned),
                "{:?}",
                record.status
            );
            Ok(())
        };
        on_every_peer(&network, claimed, check_released)?;

        // One burn releases once, whoever pays to prove it again.
        let again = client
            .submit_all([InstructionBox::from(claim)], no_fee())
            .expect_err("a burn cannot be claimed twice");
        ensure!(
            format!("{again:?}").contains("the message is already proven"),
            "{again:?}"
        );
        let refused = client.client().get_sumeragi_status()?.committed_height;
        on_every_peer(&network, refused.max(claimed), check_released)
    })();
    runtime.block_on(network.shutdown());
    result
}
