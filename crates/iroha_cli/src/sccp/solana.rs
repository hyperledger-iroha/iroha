//! Solana routes (`specs/sccp_solana.md`): the evidence of burns, the validator sets that a light
//! client starts from, and the read-only checks of a bridge.
//!
//! No command here sends a Solana transaction. The JavaScript client in
//! `contracts/solana/sccp/client` builds them for the wallet of whoever pays.

use std::{collections::BTreeMap, fs::OpenOptions, io::Write as _, path::PathBuf};

use eyre::ensure;
use iroha::data_model::sccp::{
    deployment::{SccpDeploymentV1, SccpSolanaDeploymentV1},
    governance::{SccpGovernanceActionV1, SccpRegisterRouteActionV1},
};
use iroha_sccp::{
    light_client::{profile::SccpChainProfilesV1, solana::SolanaEpochV1},
    solana_source::{SolanaVoterKeysV1, set_voters},
    v1::{
        destination::DestinationFlavor, network::identity_word, payload::SccpTransferPayloadV1,
        proof::DestinationV1, solana_bridge::SolanaBridgeArgsV1,
    },
};
use iroha_sccp_rpc::{
    EndpointSet, FailoverPolicy, HttpEndpointKind, HttpTransport,
    builders::solana::SolanaBuilder,
    solana::{Commitment, SolanaBridgeObservation, SolanaClient, base58},
};
use iroha_sccp_wallet::{
    config::SccpClientConfig,
    pure::{bundle::DestinationContextV1, control::DestinationControlStateV1},
};

use super::{catch_up::CatchUp, *};

/// Kind of a recorded transfer to Taira. Its message id and payload follow.
const TRANSFER: u8 = 1;
/// Most bytes of a validator set file. The largest set that a light client holds takes less.
const MAX_SET_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Solana routes: validator sets and bridges.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Save the validators of the next epoch, from which a light client can start in that epoch.
    SaveSet(SaveSetArgs),
    /// Print the arguments of a bridge and, once it exists, its `RegisterRoute` action.
    Bridge(BridgeArgs),
}

/// Arguments of `iroha sccp solana save-set`.
#[derive(clap::Args, Debug)]
pub struct SaveSetArgs {
    /// Solana profile (`solana-testnet`).
    #[arg(long)]
    network: String,
    /// The program that recorded the validators and will record those of the epochs after.
    #[arg(long)]
    program: String,
    /// Comma-separated JSON-RPC endpoints; omit for the configured list.
    #[arg(long, default_value = "")]
    rpc_url: String,
    /// Save the validators of the current epoch instead of those of the next one.
    #[arg(long)]
    current: bool,
    /// New file for the set. The bootstrap during its epoch reads it with `--solana-set`.
    #[arg(long)]
    output: PathBuf,
}

/// Arguments of `iroha sccp solana bridge`.
#[derive(clap::Args, Debug)]
pub struct BridgeArgs {
    /// Original authority and complete certified World snapshot for the committee pin.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// Solana profile (`solana-testnet`).
    #[arg(long)]
    network: String,
    /// The deployed program.
    #[arg(long)]
    program: String,
    /// SHA-256 of the program file without trailing zeros.
    #[arg(long)]
    program_hash: String,
    /// Route revision that the bridge serves (the route's next revision).
    #[arg(long)]
    revision: u32,
    /// Supply cap in the route's asset.
    #[arg(long)]
    max_supply: String,
    /// Taira committee generation to pin; the current one when absent.
    #[arg(long)]
    generation: Option<u64>,
    /// Comma-separated JSON-RPC endpoints; omit for the configured list.
    #[arg(long, default_value = "")]
    rpc_url: String,
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::SaveSet(args) => save_set(context, &args),
            Self::Bridge(args) => bridge(context, &args),
        }
    }
}

/// The refusal of a command that would have to send a Solana transaction.
pub(super) fn no_transactions(network: SccpNetworkV1) -> eyre::Report {
    eyre!(
        "this command sends no {} transactions; build them with contracts/solana/sccp/client",
        network.profile_key()
    )
}

/// Parse a Solana address in base58.
pub(super) fn parse_key(text: &str) -> Result<[u8; 32]> {
    base58::decode_key(text).ok_or_else(|| eyre!("`{text}` is not a Solana address"))
}

/// Connect to the configured endpoints of `network`, or to those of `rpc_url`.
pub(super) fn connect_config(
    config: &SccpClientConfig,
    rpc_url: &str,
    network: SccpNetworkV1,
) -> Result<SolanaClient> {
    let kind = match network {
        SccpNetworkV1::SolanaTestnet => HttpEndpointKind::SolanaTestnet,
        _ => return Err(eyre!("{} is no Solana network", network.profile_key())),
    };
    let endpoints = if rpc_url.trim().is_empty() {
        config.endpoint_set(kind)?
    } else {
        EndpointSet::parse(
            &rpc_url.split(',').map(str::trim).collect::<Vec<_>>(),
            &config.secret_headers,
        )?
    };
    let client = SolanaClient::new(HttpTransport::new(
        endpoints,
        config.http_config(),
        FailoverPolicy::default(),
    )?);
    let (_, genesis) = client.head(Commitment::Finalized)?;
    ensure!(
        genesis == identity_word(network, &[0; 32]),
        "configured RPC serves another Solana cluster"
    );
    Ok(client)
}

/// The evidence builder of a Solana network.
pub(super) fn builder(
    config: &SccpClientConfig,
    profiles: &SccpChainProfilesV1,
    network: SccpNetworkV1,
    rpc_url: &str,
) -> Result<SolanaBuilder> {
    Ok(SolanaBuilder::new(
        profiles.solana_testnet,
        connect_config(config, rpc_url, network)?,
    )?)
}

// ---------------------------------------------------------------------------------------------
// Validator sets
// ---------------------------------------------------------------------------------------------

fn save_set<C: RunContext>(context: &mut C, args: &SaveSetArgs) -> Result<()> {
    let network = parse_source_chain(&args.network)?;
    let program = parse_key(&args.program)?;
    let profiles = SccpLcProfileCatalogV1::compiled()
        .resolve(&SccpLcProfileCatalogV1::compiled().genesis())
        .map_err(|error| eyre!("compiled profiles: {error}"))?;
    let set = builder(&context.sccp_config()?, &profiles, network, &args.rpc_url)?
        .epoch_set(program, u64::from(!args.current))?;
    write_set(&args.output, &set)?;
    context.println(format!(
        "saved the {} validators of epoch {} to {}",
        set_voters(&set).len(),
        set.epoch,
        args.output.display()
    ))
}

/// Write `set` to a new file.
fn write_set(path: &std::path::Path, set: &SolanaEpochV1) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .wrap_err_with(|| format!("create {}", path.display()))?;
    file.write_all(&norito::encode_canonical(set)?)?;
    file.sync_all()?;
    Ok(())
}

/// Read a set that [`write_set`] wrote. The bootstrap that it goes into is verified as a whole.
pub(super) fn read_set(path: &std::path::Path) -> Result<SolanaEpochV1> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .wrap_err_with(|| format!("open {}", path.display()))?
        .take(MAX_SET_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        u64::try_from(bytes.len()).is_ok_and(|length| length <= MAX_SET_FILE_BYTES),
        "{} is too large for a validator set",
        path.display()
    );
    norito::decode_canonical(&bytes)
        .map_err(|error| eyre!("{} is no validator set: {error}", path.display()))
}

/// The keys of validators at the moment when Solana fixed the signers of an epoch, by epoch. There
/// can be several notes of one moment.
type NotedKeys = BTreeMap<u64, Vec<Vec<SolanaVoterKeysV1>>>;

/// Read the notes that the relayer writes (`contracts/solana/sccp/client/service.mjs`). A wrong
/// note proves nothing: the light client on Taira checks each certificate that it helps to resolve.
pub(super) fn read_noted_keys(path: Option<&std::path::Path>) -> Result<NotedKeys> {
    let Some(path) = path else {
        return Ok(NotedKeys::new());
    };
    let text = std::fs::read(path).wrap_err_with(|| format!("read {}", path.display()))?;
    parse_noted_keys(&text)
        .map_err(|error| eyre!("{} holds no keys of validators: {error}", path.display()))
}

fn parse_noted_keys(text: &[u8]) -> Result<NotedKeys> {
    use norito::json::Value;
    let list = |value: &Value| -> Result<Vec<Value>> {
        value
            .as_array()
            .cloned()
            .ok_or_else(|| eyre!("a list is missing"))
    };
    let field = |value: &Value, name: &str| -> Result<String> {
        value
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| eyre!("`{name}` is missing"))
    };
    let keys = |value: &Value| -> Result<SolanaVoterKeysV1> {
        let key = hex::decode(field(value, "bls_key")?)?;
        let possession = match value.get("possession") {
            Some(_) => Some(hex::decode(field(value, "possession")?)?),
            None => None,
        };
        Ok(SolanaVoterKeysV1 {
            vote: parse_key(&field(value, "vote")?)?,
            node: parse_key(&field(value, "node")?)?,
            key: key
                .try_into()
                .map_err(|_| eyre!("a BLS key has another length than 48 bytes"))?,
            possession,
        })
    };
    let mut notes = NotedKeys::new();
    for entry in list(&norito::json::from_slice(text)?)? {
        let epoch = entry
            .get("epoch")
            .and_then(Value::as_u64)
            .ok_or_else(|| eyre!("`epoch` is missing"))?;
        let of_epoch = entry
            .get("notes")
            .map(list)
            .ok_or_else(|| eyre!("`notes` is missing"))??;
        for note in of_epoch {
            let note = list(&note)?.iter().map(keys).collect::<Result<_>>()?;
            notes.entry(epoch).or_default().push(note);
        }
    }
    Ok(notes)
}

// ---------------------------------------------------------------------------------------------
// Burns
// ---------------------------------------------------------------------------------------------

/// The payload of a recorded transfer to Taira.
fn transfer_payload(event: &[u8]) -> Result<&[u8]> {
    event
        .split_first()
        .filter(|(kind, _)| **kind == TRANSFER)
        .and_then(|(_, body)| body.get(32..))
        .ok_or_else(|| eyre!("the locator belongs to another event than a burn"))
}

/// `iroha sccp claim` for Solana: `--tx-hash` names the locator of the burn's witness.
pub(super) fn claim(
    network: SccpNetworkV1,
    config: &SccpClientConfig,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    args: &ClaimArgs,
) -> Result<(u32, Vec<u8>, recipient_claim::Evidence)> {
    ensure!(
        args.log_index.is_none(),
        "--log-index selects an EVM log; a Solana burn is named by the locator of its witness"
    );
    let locator = parse_key(&args.tx_hash)?;
    let profiles = original.light_client_profiles(client)?;
    let builder = builder(config, &profiles, network, &args.rpc_url)?
        .with_noted_keys(read_noted_keys(args.solana_noted_keys.as_deref())?);
    let recorded = builder.located_event(&locator)?;
    let payload = transfer_payload(&recorded.event)?.to_vec();
    let decoded = SccpTransferPayloadV1::decode(&payload)
        .map_err(|error| eyre!("the burned payload does not decode: {error}"))?;
    let (deployment, destination) =
        route_deployment(client, original, network, Some(decoded.route_revision))?;
    ensure!(
        matches!(deployment, SccpDeploymentV1::Solana(deployment)
            if deployment.program == recorded.program && deployment.bridge == recorded.bridge),
        "the burn belongs to another program or bridge than the registered one"
    );
    require_claim_route(&decoded, destination)?;
    let evidence = recipient_claim::prove_claim(
        &profiles,
        client,
        original,
        network,
        &builder,
        (&SourceEventRefV1::Solana { locator }, &payload),
        CatchUp::of(args, network),
    )?;
    Ok((decoded.route_revision, payload, evidence))
}

// ---------------------------------------------------------------------------------------------
// Bridges
// ---------------------------------------------------------------------------------------------

/// The bridge of one route revision.
pub(super) struct SolanaDestination {
    client: SolanaClient,
    deployment: SccpSolanaDeploymentV1,
    destination: DestinationV1,
}

impl SolanaDestination {
    /// Connect to the bridge of `deployment`, whose program must have the registered code.
    pub(super) fn connect(
        config: &SccpClientConfig,
        rpc_url: &str,
        deployment: SccpSolanaDeploymentV1,
        destination: DestinationV1,
    ) -> Result<Self> {
        let client = connect_config(config, rpc_url, destination.network)?;
        client.check_program(&deployment)?;
        Ok(Self {
            client,
            deployment,
            destination,
        })
    }

    pub(super) fn observe(&self) -> Result<SolanaBridgeObservation> {
        let observed = self
            .client
            .bridge(self.destination.network, &self.deployment)?;
        ensure!(
            observed.state.args.route_revision == self.destination.route_revision,
            "the bridge serves another route revision"
        );
        Ok(observed)
    }

    /// The pause state at the bridge and the cluster time.
    pub(super) fn control_observation(
        &self,
        original: &origin::AuthenticatedOrigin,
    ) -> Result<(DestinationControlStateV1, u64)> {
        let observed = self.observe()?;
        ensure!(
            observed.state.args.taira_network_id == original.network
                && observed.state.args.consensus_instance == original.instance,
            "Taira and the selected bridge have different identities"
        );
        Ok((control_state(&observed), observed.now_ms))
    }

    /// Check before a send that the bridge can still mint it (§7.1).
    pub(super) fn record_preflight(
        &self,
        client: &BlockingClient,
        original: &origin::AuthenticatedOrigin,
        revision: &iroha::data_model::sccp::registry::SccpRouteRevisionV1,
        parameters: &iroha::data_model::sccp::params::SccpParametersV1,
        current: u64,
        margin_ms: u64,
    ) -> Result<Vec<SccpEvidenceItemV1>> {
        let observed = self.observe()?;
        let checkpoints = BTreeMap::new();
        record::preflight(
            client,
            original,
            revision,
            &destination_context(&observed, self.destination, &checkpoints),
            &control_state(&observed),
            parameters,
            current,
            margin_ms,
        )
    }
}

const fn control_state(observed: &SolanaBridgeObservation) -> DestinationControlStateV1 {
    DestinationControlStateV1 {
        control_nonce: observed.state.control_nonce,
        parliament_paused: observed.state.parliament_paused,
        fast_pause_until_ms: observed.state.fast_pause_until_ms,
    }
}

/// The bridge as the shared rules of §5.1 see it. Like an EVM contract it takes the committee
/// with each certificate and keeps every checkpoint.
fn destination_context<'a>(
    observed: &SolanaBridgeObservation,
    destination: DestinationV1,
    checkpoints: &'a BTreeMap<u64, [u8; 32]>,
) -> DestinationContextV1<'a> {
    DestinationContextV1 {
        taira_network_id: observed.state.args.taira_network_id,
        consensus_instance: observed.state.args.consensus_instance,
        destination,
        flavor: DestinationFlavor::Evm,
        committee_state: observed.state.committee,
        ton_keys: None,
        checkpoints,
        now_ms: observed.now_ms,
    }
}

/// A new bridge is in the state of its own arguments.
pub(super) fn require_pristine(observed: &SolanaBridgeObservation) -> Result<()> {
    let state = &observed.state;
    ensure!(
        state.control_nonce == 0 && !state.parliament_paused && state.fast_pause_until_ms == 0,
        "the bridge already applied a control"
    );
    Ok(())
}

fn supply(text: &str) -> Result<u64> {
    let amount: Numeric = text
        .parse()
        .map_err(|_| eyre!("max supply `{text}` is not a decimal amount"))?;
    let units = iroha_sccp::v1::amount::taira_units(&amount)
        .map_err(|error| eyre!("max supply: {error}"))?;
    ensure!(units > 0, "max supply must be positive");
    u64::try_from(units).map_err(|_| eyre!("a Solana supply cap must be below 2^64"))
}

fn bridge<C: RunContext>(context: &mut C, args: &BridgeArgs) -> Result<()> {
    let network = parse_network(&args.network)?;
    ensure!(
        network.is_solana(),
        "{} is no Solana network",
        network.profile_key()
    );
    ensure!(args.revision > 0, "a route revision is positive");
    let max_wrapped_supply = supply(&args.max_supply)?;
    let program = parse_key(&args.program)?;
    let program_hash = parse_word(&args.program_hash)?;
    let client = blocking(context)?;
    let original = origin::authenticate(context, &client, &args.origin, args.generation)?;
    let arguments = SolanaBridgeArgsV1 {
        taira_network_id: original.network,
        consensus_instance: original.instance,
        network,
        route_revision: args.revision,
        max_wrapped_supply,
        pin: original.pin,
    };
    let address = arguments
        .address(&program)
        .ok_or_else(|| eyre!("the program can create no such bridge"))?;
    let deployment = SccpSolanaDeploymentV1 {
        program,
        program_hash,
        bridge: address,
    };
    let rpc = connect_config(&context.sccp_config()?, &args.rpc_url, network)?;
    rpc.check_program(&deployment)?;
    context.println(format!(
        "bridge {}\narguments of `Initialize` {}",
        base58::encode(&address),
        hex::encode(arguments.encode())
    ))?;
    let exists = rpc
        .accounts(&[address], 0)?
        .first()
        .is_some_and(Option::is_some);
    if !exists {
        return context.println(
            "The bridge does not exist yet. Initialize it with these arguments, then run this \
             command again for its RegisterRoute action.",
        );
    }
    require_pristine(&rpc.bridge(network, &deployment)?)?;
    context.print_data(&vec![SccpGovernanceActionV1::RegisterRoute(
        SccpRegisterRouteActionV1 {
            network,
            revision: args.revision,
            deployment: SccpDeploymentV1::Solana(deployment),
            max_wrapped_supply: u128::from(max_wrapped_supply),
            initial_committee: original.pin,
        },
    )])
}

#[cfg(test)]
mod tests {
    use iroha::data_model::sccp::deployment::SccpCommitteePinV1;
    use iroha_sccp::{
        test_support::solana::SyntheticSolanaClusterV1,
        v1::{committee::CommitteeStateV1, solana_bridge::SolanaBridgeStateV1},
    };

    use super::*;

    const NETWORK: SccpNetworkV1 = SccpNetworkV1::SolanaTestnet;

    #[test]
    fn the_notes_of_the_relayer_are_read() {
        let entry = |byte: u8| {
            format!(
                r#"{{"vote":"{}","node":"{}","bls_key":"{}"}}"#,
                base58::encode(&[byte; 32]),
                base58::encode(&[byte + 1; 32]),
                hex::encode([byte + 2; 48])
            )
        };
        let keys = |byte: u8| SolanaVoterKeysV1 {
            vote: [byte; 32],
            node: [byte + 1; 32],
            key: [byte + 2; 48],
            possession: None,
        };
        let proven = SolanaVoterKeysV1 {
            possession: Some(vec![5; 96]),
            ..keys(7)
        };
        let text = format!(
            r#"[{{"epoch":9,"notes":[[{}],[]]}},{{"epoch":10,"notes":[[{},{},"possession":"{}"}}]]}}]"#,
            entry(1),
            entry(4),
            entry(7).trim_end_matches('}'),
            hex::encode([5; 96])
        );
        let read = parse_noted_keys(text.as_bytes()).expect("notes");
        assert_eq!(
            read,
            BTreeMap::from([
                (9, vec![vec![keys(1)], Vec::new()]),
                (10, vec![vec![keys(4), proven]])
            ])
        );
        assert!(parse_noted_keys(b"[]").expect("no notes").is_empty());
        for (wrong, right) in [
            ("epoch", "Epoch"),
            ("notes", "note"),
            ("bls_key", "key"),
            ("0303", "03"),
            ("0505", "x5"),
        ] {
            let damaged = text.replacen(wrong, right, 1);
            assert!(parse_noted_keys(damaged.as_bytes()).is_err(), "{wrong}");
        }
        assert!(parse_noted_keys(b"{}").is_err());
    }

    fn observed() -> SolanaBridgeObservation {
        let pin = SccpCommitteePinV1 {
            generation: 3,
            committee_root: [3; 32],
            start_height: 7,
            until_ms: 1_000,
        };
        SolanaBridgeObservation {
            state: SolanaBridgeStateV1 {
                args: SolanaBridgeArgsV1 {
                    taira_network_id: [1; 32],
                    consensus_instance: [2; 32],
                    network: NETWORK,
                    route_revision: 1,
                    max_wrapped_supply: 5,
                    pin,
                },
                committee: CommitteeStateV1 {
                    root: pin.committee_root,
                    generation: 3,
                    start: 7,
                    high: 6,
                    until_ms: 1_000,
                    equivocated: false,
                },
                parliament_paused: false,
                fast_pause_until_ms: 0,
                control_nonce: 0,
            },
            now_ms: 900,
        }
    }

    #[test]
    fn a_bridge_is_judged_by_its_own_state() {
        let observed = observed();
        let destination = DestinationV1 {
            network: NETWORK,
            route_revision: 1,
            destination_word: [4; 32],
        };
        let none = BTreeMap::new();
        let context = destination_context(&observed, destination, &none);
        assert_eq!(context.taira_network_id, [1; 32]);
        assert_eq!(context.consensus_instance, [2; 32]);
        assert_eq!(context.committee_state, observed.state.committee);
        assert_eq!((context.now_ms, context.destination), (900, destination));
    }

    #[test]
    fn only_a_bridge_without_controls_can_be_registered() {
        let new = observed();
        require_pristine(&new).expect("new bridge");
        let changes: [fn(&mut SolanaBridgeStateV1); 3] = [
            |state| state.control_nonce = 1,
            |state| state.parliament_paused = true,
            |state| state.fast_pause_until_ms = 1,
        ];
        for change in changes {
            let mut other = new;
            change(&mut other.state);
            assert!(require_pristine(&other).is_err());
        }
        let mut paused = new;
        paused.state.control_nonce = 4;
        paused.state.fast_pause_until_ms = 9;
        assert_eq!(
            control_state(&paused),
            DestinationControlStateV1 {
                control_nonce: 4,
                parliament_paused: false,
                fast_pause_until_ms: 9,
            }
        );
    }

    #[test]
    fn only_a_recorded_transfer_has_a_payload() {
        let event = [&[TRANSFER][..], &[7; 32], b"payload"].concat();
        assert_eq!(transfer_payload(&event).expect("transfer"), b"payload");
        for other in [
            &event[..20],
            &[&[2][..], &[7; 32], b"payload"].concat(),
            &[],
        ] {
            assert!(transfer_payload(other).is_err());
        }
    }

    #[test]
    fn a_supply_cap_is_a_positive_u64() {
        assert_eq!(supply("2").unwrap(), 2 * supply("1").unwrap());
        for refused in ["0", "-1", "x", "99999999999999999999999"] {
            assert!(supply(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_saved_set_is_read_back_and_never_overwritten() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("set");
        let set = SolanaEpochV1 {
            set_program: [5; 32],
            ..SyntheticSolanaClusterV1::new(&[5, 3, 2]).set(1_131)
        };
        write_set(&path, &set).expect("write");
        assert_eq!(read_set(&path).expect("read"), set);
        assert!(write_set(&path, &set).is_err());
        std::fs::write(&path, b"other").unwrap();
        assert!(read_set(&path).is_err());
        assert!(read_set(&folder.path().join("missing")).is_err());
    }

    /// Answer one batch of `getSlot` and `getGenesisHash` as a cluster with this genesis.
    fn cluster(genesis: String) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{BufRead as _, Read as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut input = std::io::BufReader::new(&mut stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                input.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            input.read_exact(&mut body).unwrap();
            let request: norito::json::Value = norito::json::from_slice(&body).unwrap();
            let answers: Vec<_> = request
                .as_array()
                .expect("batch")
                .iter()
                .map(|call| {
                    let result = match call["method"].as_str() {
                        Some("getSlot") => "7".to_owned(),
                        Some("getGenesisHash") => format!("\"{genesis}\""),
                        other => panic!("unexpected {other:?}"),
                    };
                    let id = call["id"].as_u64().unwrap();
                    format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#)
                })
                .collect();
            let body = format!("[{}]", answers.join(","));
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        (url, worker)
    }

    #[test]
    fn the_source_builder_accepts_only_the_cluster_of_its_network() {
        use iroha_sccp::light_client::profile::GENESIS_PROFILES;
        let config = SccpClientConfig::from_user(
            iroha::config::sccp::SccpClientConfigUser::default(),
            std::path::Path::new("client.toml"),
        )
        .unwrap();
        let testnet = base58::encode(&identity_word(NETWORK, &[0; 32]));
        for (genesis, accepted) in [(testnet, true), (base58::encode(&[7; 32]), false)] {
            let (url, worker) = cluster(genesis);
            let result = source_builder(&config, &GENESIS_PROFILES, NETWORK, &url, None);
            worker.join().unwrap();
            match result {
                Ok(builder) => {
                    assert!(accepted);
                    assert_eq!(builder.network(), NETWORK);
                }
                Err(error) => {
                    assert!(!accepted, "{error}");
                    assert!(error.to_string().contains("another Solana cluster"));
                }
            }
        }
        // An EVM network never reaches a Solana client.
        assert!(connect_config(&config, "", SccpNetworkV1::BscMainnet).is_err());
    }

    #[test]
    fn addresses_are_base58_keys() {
        let text = base58::encode(&[9; 32]);
        assert_eq!(parse_key(&text).expect("key"), [9; 32]);
        for refused in ["", "0", &text[1..], &format!("{text}1")] {
            assert!(parse_key(refused).is_err());
        }
        assert!(
            no_transactions(NETWORK)
                .to_string()
                .contains("solana-testnet")
        );
    }
}
