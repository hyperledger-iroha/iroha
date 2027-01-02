//! What the four-validator trials of the SCCP routes share: the network that the private-payments
//! recipe of the SCCP foundation founds with a test-network operator (§4.14.8), and the files from
//! which a script drives the released commands as an operator and a user would.

use std::{
    borrow::Cow,
    io::{BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sandbox::{self, SerializedNetwork};
use iroha::{
    client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
        canonical_request_timestamp_header_value,
    },
    crypto::{Algorithm, ExposedPrivateKey, KeyPair, Signature},
    data_model::{
        block::consensus::RootFeePolicy,
        bridge::SccpNetworkV1,
        isi::sccp::InitializeSccpV1,
        parameter::{
            SumeragiParameter, sccp_operator,
            sccp_outbound_seats::{self, SccpOutboundSeatV1},
            system::SumeragiNposParameters,
        },
        prelude::*,
        sccp::{
            escrow::{sccp_taira_kusd_asset_definition_id, sccp_taira_xor_asset_definition_id},
            params::{SCCP_MIN_HEARTBEAT_MS_V1, SccpParametersV1},
            registry::{SCCP_ROUTE_NETWORKS_V1, SCCP_SOURCE_CHAINS_V1},
        },
    },
};
use iroha_config::parameters::{actual::Sumeragi, defaults::nexus::fees};
use iroha_core::{
    runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1,
    sumeragi::finality::outbound,
};
use iroha_executor_data_model::permission::query::CanReadCertifiedOriginals;
use iroha_model_base::peer::PeerId;
use iroha_sccp::api::SccpCapabilitiesV1;
use iroha_test_network::{Network, NetworkBuilder};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use iroha_torii_shared::resource_names_state::{
    NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1, decode_unverified_native_resource_names_state_v1,
};
use sha2::{Digest as _, Sha256};
use tokio::runtime::Runtime;

/// XOR that the user and the operator hold before the first transfer: a transfer of the whole limit
/// leaves enough for the later ones.
const FUNDS: u32 = 2_000;
const CADENCE: Duration = Duration::from_secs(1);
const VALIDATORS: usize = 4;
/// Block cadence and epoch length that Taira is founded with.
const FOUNDING_CADENCE: Duration = Duration::from_secs(4);
const FOUNDING_EPOCH_BLOCKS: u64 = 3_600;
/// Seed of every key of the validators of [`founding`].
const FOUNDING_SEED: &str = "sccp_trial::founding";
/// Age of a light client's head at which the keepers advance it. Longer than the minute by which a
/// source block may be ahead of Taira, so that an advance has to end a silence of Taira.
const ADVANCE_AFTER_MS: i64 = 90_000;

/// Endpoints of a source chain, by the name of their configuration entry.
pub type Endpoints = Vec<(&'static str, Vec<String>)>;

pub fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
}

/// The folder in `target` of one trial, or the one that `variable` names.
pub fn directory(variable: &str, name: &str) -> Result<PathBuf> {
    let directory = std::env::var_os(variable)
        .map_or_else(|| repository().join("target").join(name), PathBuf::from);
    std::fs::create_dir_all(&directory)?;
    Ok(directory)
}

/// The loopback URL of a server that starts later.
pub fn future_server() -> Result<String> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    Ok(format!("http://127.0.0.1:{port}"))
}

/// The operator of this throwaway network.
pub fn operator() -> KeyPair {
    KeyPair::try_from_seed(b"sccp_trial::operator".to_vec(), Algorithm::Ed25519)
        .expect("fixed seed")
}

/// Four validators whose signed genesis selects the SCCP foundation of the testnets with private
/// payments, signing keys and signed vault deposits, so it holds the verifiers and the escrows of
/// their routes. Their keepers follow the chain behind `endpoints`.
/// They renew their committee every hour, the shortest time that the parameters admit, so that a
/// trial sees a change of the validator generation. They vote with BLS, and nothing costs a fee.
#[allow(dead_code, reason = "one trial founds only the network of Taira")]
pub fn builder(endpoints: Endpoints) -> Result<NetworkBuilder> {
    let mut policy = fees::genesis_policy();
    policy.fee_sink_account_id = ALICE_ID.clone();
    for fee in [
        &mut policy.base_fee,
        &mut policy.per_byte_fee,
        &mut policy.per_instruction_fee,
        &mut policy.per_gas_unit_fee,
    ] {
        *fee = "0".parse()?;
    }
    let cadence_ms = u64::try_from(CADENCE.as_millis())?;
    network(
        endpoints,
        CADENCE,
        SCCP_MIN_HEARTBEAT_MS_V1 / cadence_ms,
        policy,
    )
}

/// The network of [`builder`] with the votes, the fees and the pace of Taira's founding.
///
/// Its validators vote with ML-DSA-65. Other chains know them by the BLS keys that signed genesis
/// binds to them (`specs/sccp.md` §4.2.2 G0), and [`start`] gives each of them the folder that holds
/// its own. Every byte and every unit of gas costs what it costs on Taira. The fees go to BOB, so a
/// trial sees in each other account what it paid.
#[allow(dead_code, reason = "only the trial of all routes needs it")]
pub fn founding(endpoints: Endpoints) -> Result<NetworkBuilder> {
    let mut policy = fees::genesis_policy();
    policy.fee_sink_account_id = BOB_ID.clone();
    let rows = (0..VALIDATORS)
        .map(|index| {
            // `NetworkBuilder` derives the same key. Genesis refuses a row of any other validator.
            let seed = format!("{FOUNDING_SEED}-peer-{index}:sumeragi-ml-dsa-65");
            let validator = KeyPair::try_from_seed(seed.into_bytes(), Algorithm::MlDsa)?;
            Ok(SccpOutboundSeatV1::new(
                PeerId::new(validator.public_key().clone()),
                &seat_key(index)?,
            )?)
        })
        .collect::<Result<_>>()?;
    Ok(
        network(endpoints, FOUNDING_CADENCE, FOUNDING_EPOCH_BLOCKS, policy)?
            .with_ml_dsa_validators()
            .with_base_seed(FOUNDING_SEED)
            .with_genesis_instruction(SetParameter::new(Parameter::Custom(
                sccp_outbound_seats::custom_parameter(rows)?,
            ))),
    )
}

/// The key that other chains know the validator with this `index` by.
fn seat_key(index: usize) -> Result<KeyPair> {
    let seed = format!("{FOUNDING_SEED}-seat-{index}");
    Ok(KeyPair::try_from_seed(
        seed.into_bytes(),
        Algorithm::BlsNormal,
    )?)
}

/// Start the network of [`founding`] and wait for its first block.
///
/// A validator without the folder of its seat starts all the same and then certifies nothing for
/// other chains, so the folders come first.
#[allow(dead_code, reason = "only the trial of all routes needs it")]
pub fn start(builder: NetworkBuilder, context: &str) -> Result<(SerializedNetwork, Runtime)> {
    let (network, runtime) = sandbox::build_network_blocking_or_skip(builder, context)
        .ok_or_else(|| eyre!("this test needs four validator processes"))?;
    for (index, peer) in network.peers().iter().enumerate() {
        let folder = Sumeragi::default_sccp_outbound_dir(&peer.kura_store_dir())
            .ok_or_else(|| eyre!("validator {index} has no place for its seat"))?;
        outbound::enroll(&folder, peer.id().public_key(), &seat_key(index)?)
            .wrap_err_with(|| format!("the seat of validator {index}"))?;
    }
    runtime.block_on(network.start_all())?;
    runtime.block_on(network.ensure_blocks(1))?;
    Ok((network, runtime))
}

/// The keys by which a certificate of [`founding`] names its committee, in its own order.
#[allow(dead_code, reason = "only the trial of all routes needs it")]
pub fn committee() -> Result<Vec<String>> {
    let mut keys = (0..VALIDATORS)
        .map(|index| Ok(hex::encode(seat_key(index)?.public_key().try_to_bytes()?.1)))
        .collect::<Result<Vec<_>>>()?;
    keys.sort_unstable();
    Ok(keys)
}

/// A network with a block every `cadence` and epochs of `epoch_blocks`, which charges `fees`.
fn network(
    endpoints: Endpoints,
    cadence: Duration,
    epoch_blocks: u64,
    fees: RootFeePolicy,
) -> Result<NetworkBuilder> {
    let epoch = NonZeroU64::new(epoch_blocks).expect("nonzero epoch");
    let npos = SumeragiNposParameters {
        epoch_length_blocks: epoch,
        max_validators: u32::try_from(VALIDATORS)?,
        ..SumeragiNposParameters::default()
    };
    let xor = sccp_taira_xor_asset_definition_id();
    ensure!(
        npos.xor_asset_definition_id == xor,
        "the route escrow accepts another XOR than this network stakes"
    );
    let custody = AccountId::new(
        KeyPair::try_from_seed(
            b"iroha_test_network::npos_bootstrap_gas_account".to_vec(),
            Algorithm::Ed25519,
        )?
        .public_key()
        .clone(),
    );
    let mut staking = iroha_genesis::default_staking_policy(xor.clone(), custody.clone(), custody);
    staking.unbonding_delay_ms = 1_814_400_000;
    staking.max_slash_bps = 10_000;
    let operator = AccountId::new(operator().public_key().clone());
    Ok(NetworkBuilder::new()
        .with_peers(VALIDATORS)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_npos_genesis_bootstrap(100_000_u64.into())
        .with_genesis_staking_policy(staking)
        .with_block_cadence(cadence)
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(epoch),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            fees.into_custom_parameter()?,
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()?,
        )))
        .with_genesis_instruction(Register::account(Account::new(operator.clone())))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            sccp_operator::custom_parameter(&operator)?,
        )))
        .with_genesis_post_bootstrap_isi(vec![
            InitializeSccpV1 {
                parameters: SccpParametersV1 {
                    committee_heartbeat_ms: SCCP_MIN_HEARTBEAT_MS_V1,
                    ..SccpParametersV1::taira_default()
                },
                reset_nonce: [0x5a; 32],
            }
            .into(),
            Mint::asset_quantity(FUNDS, AssetId::new(xor.clone(), ALICE_ID.clone())).into(),
            Mint::asset_quantity(FUNDS, AssetId::new(xor, operator.clone())).into(),
            Grant::account_permission(CanReadCertifiedOriginals, ALICE_ID.clone()).into(),
            Grant::account_permission(CanReadCertifiedOriginals, operator).into(),
        ])
        .with_config_layer(move |layer| {
            for (name, urls) in &endpoints {
                layer.write(
                    ["sccp", "light_client_keeper", "endpoints", name],
                    urls.clone(),
                );
            }
            layer
                .write(["sccp", "keeper", "watch"], false)
                .write(["sccp", "light_client_keeper", "enabled"], true)
                .write(
                    ["sccp", "light_client_keeper", "poll_interval_ms"],
                    5_000_i64,
                )
                .write(
                    ["sccp", "light_client_keeper", "advance_after_ms"],
                    ADVANCE_AFTER_MS,
                )
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    1_073_741_824_i64,
                );
        }))
}

/// KUSD, and `amount` of it and of further XOR for the user. Not every trial moves KUSD.
#[allow(dead_code, reason = "only some trials move KUSD")]
pub fn funds(amount: u32) -> Vec<InstructionBox> {
    let kusd = sccp_taira_kusd_asset_definition_id();
    let user = |asset| AssetId::new(asset, ALICE_ID.clone());
    vec![
        Register::asset_definition(AssetDefinition::new(
            kusd.clone(),
            "kusd",
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Mint::asset_quantity(amount, user(kusd)).into(),
        Mint::asset_quantity(amount, user(sccp_taira_xor_asset_definition_id())).into(),
    ]
}

/// The fact that names the KUSD of [`funds`].
#[allow(dead_code, reason = "only some trials move KUSD")]
pub fn kusd() -> norito::json::Map {
    let kusd = sccp_taira_kusd_asset_definition_id().to_string();
    [("kusd".into(), kusd.into())].into()
}

/// Write the configuration of `iroha` for one account.
fn write_client(
    directory: &Path,
    name: &str,
    network: &Network,
    key: &KeyPair,
    endpoints: &Endpoints,
) -> Result<()> {
    let peer = network.peer();
    let endpoints: Vec<_> = endpoints
        .iter()
        .map(|(name, urls)| format!("{name} = {urls:?}"))
        .collect();
    let text = format!(
        "chain = \"{}\"\nnetwork_id = \"{}\"\ntorii_url = \"{}/\"\n\n[account]\n\
         chain_discriminant = {}\npublic_key = \"{}\"\nprivate_key = \"{}\"\n\n\
         [sccp.endpoints]\n{}\n",
        network.chain_id(),
        network.network_id(),
        peer.torii_url().trim_end_matches('/'),
        network
            .native_genesis_provisioning_bundle()?
            .chain_discriminant,
        key.public_key(),
        ExposedPrivateKey(key.private_key().clone()),
        endpoints.join("\n"),
    );
    std::fs::write(directory.join(name), text)?;
    Ok(())
}

/// The latest World cut of one validator and its height, for ALICE.
///
/// `iroha sccp export-cut` reads it over HTTPS only, and this network has no certificate that the
/// operating system trusts. The harness reads the same route over loopback HTTP instead. It
/// verifies nothing: every command that uses a cut authenticates it from the signed genesis.
async fn read_cut(network_id: NetworkId, torii: &str) -> Result<(u64, Vec<u8>)> {
    let timestamp = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis(),
    )?;
    let nonce = format!("sccp-trial-cut-{timestamp}");
    let challenge = hex::encode(Sha256::digest(nonce.as_bytes()));
    let url: reqwest::Url = format!(
        "{}{NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1}{challenge}",
        torii.trim_end_matches('/')
    )
    .parse()?;
    let message = canonical_network_request_signature_message(
        &network_id,
        &reqwest::Method::GET,
        &url,
        &[],
        timestamp,
        &nonce,
    )?;
    let signature = Signature::try_new(ALICE_KEYPAIR.private_key(), &message)?;
    let response = reqwest::Client::new()
        .get(url)
        .header("Accept", "application/x-norito")
        .header("X-Iroha-Finality-Challenge", challenge)
        .header(
            iroha_torii::HEADER_ACCOUNT,
            canonical_request_account_header_value(&ALICE_ID)?,
        )
        .header(
            iroha_torii::HEADER_PUBLIC_KEY,
            canonical_request_public_key_header_value(ALICE_KEYPAIR.public_key())?,
        )
        .header(
            iroha_torii::HEADER_SIGNATURE,
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            iroha_torii::HEADER_TIMESTAMP_MS,
            canonical_request_timestamp_header_value(timestamp)?,
        )
        .header(iroha_torii::HEADER_NONCE, nonce)
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?;
    let cut = decode_unverified_native_resource_names_state_v1(&response.bytes().await?)?;
    Ok((
        cut.attestation.body.finality_proof.height(),
        norito::encode_canonical(&cut.world_snapshot)?,
    ))
}

/// The body of an HTTP answer, and the Taira height that it belongs to.
pub struct Answer {
    pub height: u64,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

/// Answer one HTTP request with what `answer` makes of its target.
fn answer_request(
    stream: &mut TcpStream,
    answer: &mut impl FnMut(&str) -> Result<Answer>,
) -> Result<()> {
    let mut request = BufReader::new(stream.try_clone()?);
    let (mut first, mut line) = (String::new(), String::new());
    request.read_line(&mut first)?;
    while request.read_line(&mut line)? > 2 {
        line.clear();
    }
    let target = first.split(' ').nth(1).unwrap_or_default();
    let (status, reply) = match answer(target) {
        Ok(reply) => ("200 OK", reply),
        Err(error) => (
            "503 Service Unavailable",
            Answer {
                height: 0,
                content_type: "text/plain",
                body: format!("{error:#}").into(),
            },
        ),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nX-Height: {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        reply.height,
        reply.content_type,
        reply.body.len()
    )?;
    stream.write_all(&reply.body)?;
    Ok(())
}

/// Serve `answer` on a loopback port until the test ends, and return its URL.
pub fn serve(mut answer: impl FnMut(&str) -> Result<Answer> + Send + 'static) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if let Err(error) = stream
                .map_err(Into::into)
                .and_then(|mut stream| answer_request(&mut stream, &mut answer))
            {
                eprintln!("local server: {error:#}");
            }
        }
    });
    Ok(url)
}

/// A runtime for the requests of one local server.
pub fn requests() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

/// Serve [`read_cut`].
fn serve_cuts(network: &Network) -> Result<String> {
    let (network_id, torii) = (network.network_id(), network.peer().torii_url());
    let runtime = requests()?;
    serve(move |_| {
        let (height, body) = runtime.block_on(read_cut(network_id, &torii))?;
        Ok(Answer {
            height,
            content_type: "application/x-norito",
            body,
        })
    })
}

/// Serve `GET /<index>`, which stops that validator at once and starts it again from its own storage.
///
/// The answer comes when the validator serves its interface again. `runtime` is the one that runs the
/// network.
#[allow(
    dead_code,
    reason = "only trials with a Solana route restart validators"
)]
pub fn serve_restarts(network: &Network, runtime: tokio::runtime::Handle) -> Result<String> {
    let peers = network.peers().clone();
    let layers: Vec<Cow<'static, toml::Table>> = network
        .config_layers()
        .map(|layer| Cow::Owned(layer.into_owned()))
        .collect();
    serve(move |target| {
        let peer = target
            .trim_start_matches('/')
            .parse::<usize>()
            .ok()
            .and_then(|index| peers.get(index))
            .ok_or_else(|| eyre!("no validator at {target}"))?;
        ensure!(
            runtime.block_on(peer.shutdown_if_started()),
            "the validator was not running"
        );
        runtime.block_on(peer.start_checked(layers.iter(), None))?;
        Ok(Answer {
            height: 0,
            content_type: "text/plain",
            body: b"restarted".to_vec(),
        })
    })
}

/// Write everything that a participant knows about the network before using it. `facts` are those of
/// the trial itself. `network.json` comes last, so a script that finds it finds everything.
pub fn export(
    directory: &Path,
    network: &Network,
    endpoints: &Endpoints,
    facts: norito::json::Map,
) -> Result<()> {
    let bundle = network.native_genesis_provisioning_bundle()?;
    std::fs::write(directory.join("genesis.json"), &bundle.manifest_json)?;
    std::fs::write(directory.join("genesis.signed.nrt"), &bundle.signed_wire)?;
    write_client(directory, "user.toml", network, &ALICE_KEYPAIR, endpoints)?;
    write_client(directory, "operator.toml", network, &operator(), endpoints)?;
    record_selection(directory, network)?;
    let schema = iroha_core::state::State::native_world_schema_hash_v1()
        .map_err(|error| eyre!("World schema: {error}"))?;
    let mut all = norito::json!({
        "genesis_public_key": (bundle.public_key.to_string()),
        "genesis_hash": (iroha::crypto::Hash::from(bundle.block_hash).to_string()),
        "world_schema_hash": (schema.to_string()),
        "torii": (network.torii_urls()),
        "cuts": (serve_cuts(network)?),
        "user": (ALICE_ID.to_string()),
        "xor": (sccp_taira_xor_asset_definition_id().to_string()),
        "funds": FUNDS,
    });
    all.as_object_mut().expect("an object").extend(facts);
    std::fs::write(
        directory.join("network.json"),
        norito::json::to_json_pretty(&all)?,
    )?;
    Ok(())
}

/// Write `selection id <64 hex>` to `selection.log` in `directory`: the recipe that every validator of
/// the running `network` says it executes.
pub fn record_selection(directory: &Path, network: &Network) -> Result<()> {
    let mut recipes = Vec::new();
    for peer in network.peers() {
        let route = peer.client().client().get_runtime_upgrades_json()?;
        let recipe = route["selection_id_hex"]
            .as_str()
            .ok_or_else(|| eyre!("no selection: {route:?}"))?;
        recipes.push(recipe.to_owned());
    }
    ensure!(
        recipes.iter().all(|recipe| *recipe == recipes[0]),
        "the validators execute different recipes: {recipes:?}"
    );
    let line = format!("selection id {}\n", recipes[0]);
    print!("{line}");
    std::fs::write(directory.join("selection.log"), line)?;
    Ok(())
}

/// The founding alone limits one transfer to 1,000 whole units on every route, KUSD like XOR, and
/// verifies Ethereum mainnet and TON testnet under their second profile version from block 2 on.
pub async fn check_founding(torii: &str) -> Result<()> {
    let body = reqwest::Client::new()
        .get(format!(
            "{}/v1/sccp/capabilities",
            torii.trim_end_matches('/')
        ))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let capabilities = norito::json::from_slice::<SccpCapabilitiesV1>(&body)?;
    let limits: Vec<_> = capabilities
        .outbound_transfer_limits
        .into_iter()
        .map(|limit| (limit.network, limit.max_amount))
        .collect();
    let expected = SCCP_ROUTE_NETWORKS_V1.map(|network| (network, Some(1_000 * 1_000_000_000)));
    ensure!(limits == expected, "founding limits: {limits:?}");
    let profiles: Vec<_> = capabilities
        .light_client_profiles
        .into_iter()
        .map(|profile| (profile.network, profile.version, profile.activation_height))
        .collect();
    let expected = SCCP_SOURCE_CHAINS_V1.map(|network| match network {
        SccpNetworkV1::EthereumMainnet | SccpNetworkV1::TonTestnet => (network, 2, Some(2)),
        _ => (network, 1, None),
    });
    ensure!(profiles == expected, "founding profiles: {profiles:?}");
    Ok(())
}

/// Describe `network` in `directory` and drive it with a script of the repository.
pub fn run(
    directory: &Path,
    network: &Network,
    endpoints: &Endpoints,
    facts: norito::json::Map,
    script: &str,
) -> Result<()> {
    export(directory, network, endpoints, facts)?;
    let status = Command::new("node")
        .arg(repository().join(script))
        .arg(directory)
        .status()
        .wrap_err("run node")?;
    ensure!(status.success(), "{script} failed: {status}");
    Ok(())
}
