//! XOR to Solana and the attested proof of its return, on four production validator processes.
//!
//! Solana is local: two stand-in endpoints serve the accounts that the program would write.
//! Everything on Taira is the production path: the first profile opens the route, each validator
//! reads both endpoints and signs with its consensus key, and a node collects the signatures over
//! the peer-to-peer network. The claim is proven here but not released, because Taira holds
//! attested events for a day (`specs/sccp.md` §4.13.6).

use std::{
    borrow::Cow,
    collections::BTreeMap,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use super::{
    value_transfer::{
        REVISION, balance, check_locked, commit, enact, genesis_parameter, no_fee, on_every_peer,
    },
    *,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha::{
    blocking::Client,
    data_model::{
        account::AccountAddress,
        bridge::SccpNetworkV1,
        isi::sccp::{AdvanceSccpLightClientV1, RecordSccpMessage, SubmitSccpInboundMessageV1},
        parameter::sccp_operator,
        sccp::{
            deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpSolanaDeploymentV1},
            governance::{
                SccpActivateLightClientProfileActionV1, SccpInitializeLightClientActionV1,
                SccpRegisterRouteActionV1, SccpRouteRevisionActionV1,
            },
            inbound::{SccpInboundStatusV1, SccpPendingReasonV1},
            light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
        },
        transaction::TransactionBuilder,
    },
};
use iroha_core::runtime::catalog::sccp_solana_genesis_parameter_v1;
use iroha_sccp::{
    api::SccpProofHeightV1,
    light_client::{
        profile::SccpLcProfileCatalogV1,
        proof::{SccpLcAdvanceV1, SccpLcBootstrapDataV1, SccpSourceProofV1},
        solana::{SOLANA_MAINNET_GENESIS_HASH, SolanaClusterV1, SolanaLcBootstrapV1},
    },
    solana::{
        address,
        record::BURN_MAGIC,
        request::{SolanaAttestationRequestV1, SolanaAttestedV1},
        statement::CLOCK_STEP_SECONDS,
    },
    v1::{
        payload::SccpTransferPayloadV1,
        proof::{DestinationV1, verify_transfer},
    },
};
use iroha_test_network::NetworkPeer;
use norito::json::Value;

const NETWORK: SccpNetworkV1 = SccpNetworkV1::SolanaMainnet;
const XOR: u128 = 1_000_000_000;
const CAP: u128 = 1_000 * XOR;
/// Less than a tenth of the cap, which is the most that one transfer may carry.
const SENT: u32 = 50;
const RETURNED: u32 = 20;
/// The program that owns the records.
const PROGRAM: [u8; 32] = [0x51; 32];
/// Setting that names a validator's Solana endpoints.
const ENDPOINTS: [&str; 4] = ["sccp", "light_client_keeper", "endpoints", "solana"];
/// Nothing listens on these ports.
const DEAD: [&str; 2] = ["http://127.0.0.1:1", "http://127.0.0.1:2"];

/// The finalized accounts of the stand-in Solana by address, with their owners.
type Accounts = Arc<Mutex<BTreeMap<String, (String, Vec<u8>)>>>;

/// Serve Solana's JSON-RPC on a loopback port until the test process ends.
fn serve(accounts: &Accounts) -> Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let url = format!("http://{}", listener.local_addr()?);
    let accounts = Arc::clone(accounts);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let accounts = Arc::clone(&accounts);
            thread::spawn(move || {
                if let Err(error) = answer(stream, &accounts) {
                    eprintln!("stand-in Solana endpoint: {error:?}");
                }
            });
        }
    });
    Ok(url)
}

/// Read one request and answer it like a Solana node.
fn answer(stream: TcpStream, accounts: &Accounts) -> Result<()> {
    let mut reader = BufReader::new(stream);
    let mut length = 0_usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let call: Value = norito::json::from_slice(&body)?;
    let field = |name: &str| call.as_object().and_then(|call| call.get(name));
    let id = field("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| eyre!("a call without an id"))?;
    let result = match field("method").and_then(Value::as_str) {
        Some("getGenesisHash") => format!("\"{}\"", address::encode(&SOLANA_MAINNET_GENESIS_HASH)),
        Some("getAccountInfo") => {
            let address = field("params")
                .and_then(Value::as_array)
                .and_then(|params| params.first())
                .and_then(Value::as_str)
                .ok_or_else(|| eyre!("a call without an address"))?;
            let account = if address == "SysvarC1ock11111111111111111111111111111111" {
                let mut clock = vec![0; 32];
                clock.extend_from_slice(&(wall_time_ms()? / 1_000).to_le_bytes());
                Some((
                    "Sysvar1111111111111111111111111111111111111".to_owned(),
                    clock,
                ))
            } else {
                accounts
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(address)
                    .cloned()
            };
            let value = account.map_or_else(
                || "null".to_owned(),
                |(owner, data)| {
                    let data = STANDARD.encode(data);
                    format!(r#"{{"data":["{data}","base64"],"lamports":1,"owner":"{owner}"}}"#)
                },
            );
            format!(r#"{{"context":{{"slot":1}},"value":{value}}}"#)
        }
        method => return Err(eyre!("the method {method:?} is not served")),
    };
    let answer = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
    write!(
        reader.into_inner(),
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{answer}",
        answer.len()
    )?;
    Ok(())
}

/// A burn of `units` for `recipient`: its message, its payload and the program's record of it.
fn burn(
    network_id: &[u8; 32],
    route: &[u8; 32],
    holder: &[u8; 32],
    recipient: &AccountId,
    nonce: u64,
    units: u128,
) -> Result<([u8; 32], Vec<u8>, Vec<u8>)> {
    let payload = SccpTransferPayloadV1::inbound(
        NETWORK,
        nonce,
        REVISION,
        units,
        holder.to_vec(),
        AccountAddress::from_account_id(recipient)?.canonical_bytes()?,
    )?;
    let message_id = payload.message_id(network_id)?;
    let payload = payload.encode()?;
    let time_ms = wall_time_ms()? / 1_000 * 1_000;
    let record = [
        BURN_MAGIC.as_slice(),
        route,
        &time_ms.to_be_bytes(),
        &message_id,
        &payload,
    ]
    .concat();
    Ok((message_id, payload, record))
}

/// Ask `client`'s node for the committee's signatures until `patience` ends. After a restart the
/// validators first have to find each other again.
fn attested(
    client: &Client,
    request: &SolanaAttestationRequestV1,
    patience: Duration,
) -> Result<SolanaAttestedV1> {
    let until = Instant::now() + patience;
    loop {
        match client.sccp().solana_attestation(request) {
            Ok(answer) => return Ok(answer),
            Err(iroha::Error::Http { status: 503, .. }) if Instant::now() < until => {
                thread::sleep(Duration::from_secs(2));
            }
            Err(error) => return Err(eyre::Report::from(error).wrap_err("no attestation")),
        }
    }
}

/// Restart `peer`, with `endpoints` for Solana if there are any, and wait until it has `height`.
fn restart(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    peer: &NetworkPeer,
    endpoints: Option<[&str; 2]>,
    height: u64,
) -> Result<()> {
    let mut layers: Vec<_> = network.config_layers_for_peer(peer).collect();
    if let Some(endpoints) = endpoints {
        let mut layer = toml::Table::new();
        iroha_config_base::toml::Writer::new(&mut layer).write(ENDPOINTS, endpoints.to_vec());
        layers.push(Cow::Owned(layer));
    }
    runtime.block_on(async {
        peer.shutdown().await;
        tokio::time::timeout(
            network.peer_startup_timeout(),
            peer.start_checked(layers.iter(), None),
        )
        .await??;
        Ok::<_, eyre::Report>(())
    })?;
    get_status_with_retry_at_least(&peer.client(), height)?;
    Ok(())
}

#[test]
fn four_validators_send_xor_to_solana_and_attest_its_return() -> Result<()> {
    init_instruction_registry();
    let accounts = Accounts::default();
    let endpoints = vec![serve(&accounts)?, serve(&accounts)?];
    let builder = configured_builder(
        SccpParametersV1::taira_default(),
        None,
        10_000,
        Duration::from_secs(1),
    )
    .with_genesis_instruction(genesis_parameter(sccp_operator::custom_parameter(
        &ALICE_ID,
    )?))
    .with_genesis_instruction(genesis_parameter(sccp_solana_genesis_parameter_v1()?))
    .with_config_layer(move |layer| {
        layer.write(ENDPOINTS, endpoints);
    });
    let (network, runtime) = sandbox::start_network_blocking_or_skip(
        builder,
        stringify!(four_validators_send_xor_to_solana_and_attest_its_return),
    )?
    .ok_or_else(|| eyre!("a transfer needs four actual validator processes"))?;
    let result = (|| -> Result<()> {
        runtime.block_on(network.ensure_blocks(1))?;
        let client = network.peers()[0].client();
        get_status_with_retry_at_least(&client, 1)?;
        let network_id = *client.client().network_id();
        let capabilities = read_capabilities(&client)?;
        let committee = agreed_generation(&network, 1)?;

        // The first profile creates the route, which this genesis did not have.
        let step = wall_time_ms()? / 1_000 / CLOCK_STEP_SECONDS * CLOCK_STEP_SECONDS;
        let light_client = SccpGovernanceSubjectV1::LightClient(NETWORK);
        enact(
            &client,
            light_client,
            0,
            SccpGovernanceActionV1::ActivateLightClientProfile(
                SccpActivateLightClientProfileActionV1 {
                    network: NETWORK,
                    version: 1,
                    profile_hash: SccpLcProfileCatalogV1::compiled()
                        .profile_hash(NETWORK, 1)
                        .ok_or_else(|| eyre!("this release lacks the Solana profile"))?,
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
                    .ok_or_else(|| eyre!("Solana has light-client defaults"))?,
                bootstrap: SccpLcBootstrapDataV1::Solana(SolanaLcBootstrapV1 {
                    cluster: SolanaClusterV1 {
                        genesis_hash: SOLANA_MAINNET_GENESIS_HASH,
                    },
                    seconds: step - CLOCK_STEP_SECONDS,
                })
                .to_bootstrap()?,
            }),
        )?;
        let initial_committee = SccpCommitteePinV1 {
            generation: committee.generation,
            committee_root: committee.committee_root,
            start_height: committee.start_height,
            until_ms: committee.deadline_ms,
        };
        let route = address::route(
            &PROGRAM,
            &address::route_params(
                network_id.as_bytes(),
                &capabilities.consensus_instance,
                REVISION,
                u64::try_from(CAP)?,
                &initial_committee,
            ),
        )
        .ok_or_else(|| eyre!("the program has an address for these parameters"))?;
        let deployment = SccpDeploymentV1::Solana(SccpSolanaDeploymentV1 {
            program: PROGRAM,
            route,
            program_hash: [8; 32],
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

        // Taira to Solana.
        let holder: [u8; 32] = KeyPair::try_from_seed(vec![0x55; 32], Algorithm::Ed25519)?
            .public_key()
            .try_to_bytes()?
            .1
            .try_into()
            .map_err(|_| eyre!("a Solana wallet has 32 bytes"))?;
        let send = |amount: u32| {
            commit(
                &client,
                vec![
                    RecordSccpMessage {
                        network: NETWORK,
                        expected_revision: REVISION,
                        amount: amount.into(),
                        recipient: holder.to_vec(),
                    }
                    .into(),
                ],
            )
        };
        let sent = u128::from(SENT) * XOR;
        let alice = balance(&client, &ALICE_ID)?;
        let refused = send(101).expect_err("more than a tenth of the cap could not come back");
        ensure!(
            format!("{refused:?}").contains("the amount exceeds what this route may return"),
            "{refused:?}"
        );
        let locked = send(SENT)?;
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
            // What the program checks before it mints.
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
            ensure!(transfer.payload.amount == sent);
            ensure!(transfer.payload.recipient.bytes == holder);
            Ok(())
        })?;

        // Solana to Taira, while one validator has no Solana endpoint.
        restart(&network, &runtime, &network.peers()[3], Some(DEAD), locked)?;
        let recipient = KeyPair::try_from_seed(vec![0x77; 32], Algorithm::Ed25519)?;
        let recipient_id = AccountId::new(recipient.public_key().clone());
        let returned = u128::from(RETURNED) * XOR;
        // Serve the record of a burn at `address` and return its message and payload.
        let burned = |address: [u8; 32], nonce: u64| -> Result<([u8; 32], Vec<u8>)> {
            let (message_id, payload, record) = burn(
                network_id.as_bytes(),
                &route,
                &holder,
                &recipient_id,
                nonce,
                returned,
            )?;
            accounts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    address::encode(&address),
                    (address::encode(&PROGRAM), record),
                );
            Ok((message_id, payload))
        };
        let first = [0x61; 32];
        let (message_id, payload) = burned(first, 0)?;
        let patience = Duration::from_secs(120);
        let SolanaAttestedV1::Record(proof) = attested(
            &client,
            &SolanaAttestationRequestV1::Record { address: first },
            patience,
        )?
        else {
            return Err(eyre!("the committee signed another statement"));
        };
        let SolanaAttestedV1::Clock(advance) = attested(
            &client,
            &SolanaAttestationRequestV1::Clock { seconds: step },
            patience,
        )?
        else {
            return Err(eyre!("the committee signed another statement"));
        };
        let claim = SubmitSccpInboundMessageV1 {
            network: NETWORK,
            revision: REVISION,
            payload,
            proof: SccpSourceProofV1::Solana(proof).to_bytes()?,
        };
        let state_hash = native_read::read(&client, routes::LIGHT_CLIENTS, |bounded| {
            bounded.sccp().light_clients()
        })?
        .into_iter()
        .find(|light_client| light_client.params.network == NETWORK)
        .ok_or_else(|| eyre!("the Solana light client is absent"))?
        .state_hash;
        let instructions: Vec<InstructionBox> = vec![
            Register::account(Account::new(recipient_id.clone())).into(),
            AdvanceSccpLightClientV1 {
                network: NETWORK,
                expected_state_hash: Some(state_hash),
                advance: SccpLcAdvanceV1::Solana(advance).to_bytes()?,
            }
            .into(),
            claim.clone().into(),
        ];
        let mut signed = TransactionBuilder::new(network_id, recipient_id.clone(), no_fee())
            .with_instructions(instructions);
        signed.set_creation_time(Duration::from_millis(wall_time_ms()?));
        client.submit_transaction_and_wait(&signed.try_sign(recipient.private_key())?)?;
        let claimed = client.client().get_sumeragi_status()?.committed_height;
        // Proven on every validator, and still locked.
        let check_waiting = |client: &Client| -> Result<()> {
            check_locked(client, NETWORK, sent)?;
            ensure!(balance(client, &recipient_id)? == 0);
            let status = native_read::read(client, routes::MESSAGE, |bounded| {
                bounded.sccp().message(&message_id)
            })?;
            let record = &status
                .inbound()
                .ok_or_else(|| eyre!("not an inbound message: {status:?}"))?
                .record;
            ensure!(
                matches!(&record.status, SccpInboundStatusV1::Pending(waiting)
                    if waiting.reason == SccpPendingReasonV1::Held),
                "{:?}",
                record.status
            );
            let clock = native_read::read(client, routes::LIGHT_CLIENTS, |bounded| {
                bounded.sccp().light_clients()
            })?
            .into_iter()
            .find(|light_client| light_client.params.network == NETWORK)
            .map(|light_client| light_client.head.latest_finalized.source_height);
            ensure!(clock == Some(step), "the clock is {clock:?}");
            Ok(())
        };
        on_every_peer(&network, claimed, check_waiting)?;
        let again = client
            .submit_all([InstructionBox::from(claim)], no_fee())
            .expect_err("a burn cannot be claimed twice");
        ensure!(
            format!("{again:?}").contains("the message is already proven"),
            "{again:?}"
        );

        // Two validators without endpoints leave fewer than a quorum, until one has them again.
        let height = client.client().get_sumeragi_status()?.committed_height;
        restart(&network, &runtime, &network.peers()[2], Some(DEAD), height)?;
        let second = [0x62; 32];
        burned(second, 1)?;
        let request = SolanaAttestationRequestV1::Record { address: second };
        let missing = attested(&client, &request, Duration::from_secs(20))
            .expect_err("two signatures are no quorum");
        ensure!(format!("{missing:?}").contains("503"), "{missing:?}");
        restart(&network, &runtime, &network.peers()[2], None, height)?;
        attested(&client, &request, patience)?;
        on_every_peer(&network, height, check_waiting)
    })();
    runtime.block_on(network.shutdown());
    result
}
