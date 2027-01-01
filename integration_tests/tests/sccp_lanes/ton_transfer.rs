//! XOR to the TON testnet and back on four production validator processes.
//!
//! The route is the one that Taira's operator opens first: the second TON testnet profile and the
//! locked contract code of the first release. TON itself is local: its validator epochs sign with
//! known keys, and they change between the burn and its claim. Everything on Taira is the
//! production path: the lock, the certificate that the minter checks, the light client, the
//! recipient's fee-exempt claim and the release.

use super::{
    value_transfer::{
        REVISION, balance, check_locked, commit, enact, genesis_parameter, no_fee, on_every_peer,
    },
    *,
};
use iroha::{
    blocking::Client,
    data_model::{
        account::AccountAddress,
        bridge::SccpNetworkV1,
        isi::sccp::{AdvanceSccpLightClientV1, RecordSccpMessage, SubmitSccpInboundMessageV1},
        parameter::sccp_operator,
        sccp::{
            deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpTonDeploymentV1},
            governance::{
                SccpActivateLightClientProfileActionV1, SccpInitializeLightClientActionV1,
                SccpRegisterRouteActionV1, SccpRouteRevisionActionV1,
            },
            inbound::SccpInboundStatusV1,
            light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
        },
        transaction::TransactionBuilder,
    },
};
use iroha_core::runtime::catalog::sccp_genesis_parameter_v1;
use iroha_sccp::{
    api::SccpProofHeightV1,
    light_client::{profile::SccpLcProfileCatalogV1, proof::SccpLcAdvanceV1, ton::TonLcAdvanceV1},
    test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1},
    v1::{
        payload::SccpTransferPayloadV1,
        proof::{DestinationV1, verify_transfer},
        ton_cell::{TonMinterInitV1, locked_code_refs, minter_account_id},
    },
};

const NETWORK: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
const XOR: u128 = 1_000_000_000;
const CAP: u128 = 1_000 * XOR;
const SENT: u32 = 50;
/// Less than a tenth of the cap, so that the claim is released at once.
const RETURNED: u32 = 20;
/// The holder's wallet in TON's basechain.
const HOLDER: [u8; 32] = [0x55; 32];
/// Key blocks of the synthetic TON: the trusted one, and the next one, after the burn.
const TRUSTED_KEY_BLOCK: u32 = 100;
const NEXT_KEY_BLOCK: u32 = 200;
/// How long one validator epoch of TON lasts, in seconds.
const EPOCH_SECONDS: u32 = 65_536;

/// A payload account of TON's basechain: four zero workchain bytes and the account id.
fn wallet(account: [u8; 32]) -> Vec<u8> {
    [&[0; 4][..], &account].concat()
}

#[test]
fn four_validators_move_xor_to_ton_testnet_and_back() -> Result<()> {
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
        stringify!(four_validators_move_xor_to_ton_testnet_and_back),
    )?
    .ok_or_else(|| eyre!("a transfer needs four actual validator processes"))?;
    let result = (|| -> Result<()> {
        runtime.block_on(network.ensure_blocks(1))?;
        let client = network.peers()[0].client();
        get_status_with_retry_at_least(&client, 1)?;
        let network_id = *client.client().network_id();
        let capabilities = read_capabilities(&client)?;
        let committee = agreed_generation(&network, 1)?;

        // Open the route.
        let ton = SyntheticTonChainV1::testnet([0x54; 32]);
        let trusted_at = u32::try_from(wall_time_ms()? / 1_000)? - 2_000;
        let light_client = SccpGovernanceSubjectV1::LightClient(NETWORK);
        enact(
            &client,
            light_client,
            0,
            SccpGovernanceActionV1::ActivateLightClientProfile(
                SccpActivateLightClientProfileActionV1 {
                    network: NETWORK,
                    version: 2,
                    profile_hash: SccpLcProfileCatalogV1::compiled()
                        .profile_hash(NETWORK, 2)
                        .ok_or_else(|| eyre!("this release lacks the second testnet profile"))?,
                },
            ),
        )?;
        enact(
            &client,
            light_client,
            1,
            SccpGovernanceActionV1::InitializeLightClient(SccpInitializeLightClientActionV1 {
                network: NETWORK,
                expected: SccpLcInitExpectationV1::Absent,
                params: SccpLightClientParamsV1::defaults_for(NETWORK)
                    .ok_or_else(|| eyre!("TON has light-client defaults"))?,
                bootstrap: ton.bootstrap(
                    TRUSTED_KEY_BLOCK,
                    0,
                    trusted_at,
                    trusted_at + EPOCH_SECONDS,
                ),
            }),
        )?;
        let initial_committee = SccpCommitteePinV1 {
            generation: committee.generation,
            committee_root: committee.committee_root,
            start_height: committee.start_height,
            until_ms: committee.deadline_ms,
        };
        let [minter_code, wallet_code, bucket_code] = locked_code_refs();
        let minter = minter_account_id(
            &TonMinterInitV1 {
                network: NETWORK,
                taira_network_id: *network_id.as_bytes(),
                consensus_instance: capabilities.consensus_instance,
                route_revision: REVISION,
                max_supply: CAP,
                pin: initial_committee,
                keys: committee.keys.clone(),
                wallet_code,
                bucket_code,
            },
            minter_code,
        )
        .map_err(|error| eyre!("native TON StateInit: {error:?}"))?;
        let deployment = SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
            master_account: minter,
            minter_code,
            wallet_code,
            bucket_code,
        });
        enact(
            &client,
            SccpGovernanceSubjectV1::Route(NETWORK),
            0,
            SccpGovernanceActionV1::RegisterRoute(SccpRegisterRouteActionV1 {
                network: NETWORK,
                revision: REVISION,
                deployment,
                initial_committee,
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

        // Taira to TON.
        let sent = u128::from(SENT) * XOR;
        let alice = balance(&client, &ALICE_ID)?;
        let locked = commit(
            &client,
            vec![
                RecordSccpMessage {
                    network: NETWORK,
                    expected_revision: REVISION,
                    amount: SENT.into(),
                    recipient: wallet(HOLDER),
                }
                .into(),
            ],
        )?;
        let destination = DestinationV1 {
            network: NETWORK,
            route_revision: REVISION,
            destination_word: minter,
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
            // What the minter checks before it mints, with the committee it was deployed with.
            let bundle = native_read::read(client, routes::MESSAGE_PROOF, |bounded| {
                bounded
                    .sccp()
                    .message_proof(&record.message_id, SccpProofHeightV1::Record)
            })?;
            let certificate = &bundle.certificate;
            let verified = verify_certificate(
                &capabilities.consensus_instance,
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
            ensure!(transfer.payload.recipient.bytes == wallet(HOLDER));
            Ok(())
        })?;

        // TON to Taira. The recipient has no account and no XOR. TON's validators have changed
        // since the burn: the recipient brings the light client up to date, proves the burn with
        // the signatures of the earlier validators and pays from the proceeds, in one transaction.
        let recipient = KeyPair::try_from_seed(vec![0x77; 32], Algorithm::Ed25519)?;
        let recipient_id = AccountId::new(recipient.public_key().clone());
        let returned = u128::from(RETURNED) * XOR;
        let payload = SccpTransferPayloadV1::inbound(
            NETWORK,
            0,
            REVISION,
            returned,
            wallet(HOLDER),
            AccountAddress::from_account_id(&recipient_id)?.canonical_bytes()?,
        )?;
        let message_id = payload.message_id(network_id.as_bytes())?;
        let payload = payload.encode()?;
        let claim = SubmitSccpInboundMessageV1 {
            network: NETWORK,
            revision: REVISION,
            payload: payload.clone(),
            proof: ton.signed_event_proof(
                minter,
                SyntheticTonEventV1::Transfer {
                    message_id,
                    nonce: 0,
                    sender: HOLDER,
                    amount: returned,
                    payload,
                },
                trusted_at + 500,
            ),
        };
        let light_client_of = |client: &Client| {
            native_read::read(client, routes::LIGHT_CLIENTS, |bounded| {
                bounded.sccp().light_clients()
            })?
            .into_iter()
            .find(|light_client| light_client.params.network == NETWORK)
            .ok_or_else(|| eyre!("the TON light client is absent"))
        };
        let next_epoch = ton.key_block(
            NEXT_KEY_BLOCK,
            TRUSTED_KEY_BLOCK,
            0,
            1,
            trusted_at + 1_000,
            trusted_at + 1_000 + EPOCH_SECONDS,
            4,
        );
        let instructions: Vec<InstructionBox> = vec![
            Register::account(Account::new(recipient_id.clone())).into(),
            AdvanceSccpLightClientV1 {
                network: NETWORK,
                expected_state_hash: Some(light_client_of(&client)?.state_hash),
                advance: SccpLcAdvanceV1::TonTestnet(TonLcAdvanceV1 {
                    hops: vec![next_epoch.hop],
                })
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
            let head = light_client_of(client)?.head;
            ensure!(
                head.latest_set_id == u64::from(NEXT_KEY_BLOCK),
                "the light client follows key block {}",
                head.latest_set_id
            );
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
