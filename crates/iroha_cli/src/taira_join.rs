//! Signed, public Taira bootstrap. The publisher never selects a joining identity,
//! a signer for its transactions, or a voting seat.
use super::{DEFAULT_CHAIN_DISCRIMINANT, DEFAULT_CHAIN_ID};
use crate::operator_key;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_config::{
    node_config::{LocalIdentity, NodeConfigOptions, NodeFile, open_node_config},
    parameters::{actual::NodeRole, defaults::data_dir},
};
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair, PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    account::address::ChainDiscriminantGuard,
    block::consensus::SumeragiRootScope,
    parameter::system::{SumeragiConsensusMode, SumeragiNposParameters},
    sumeragi_finality::authenticated_genesis,
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode::CreateNew};
use iroha_model_base::peer::Peer;
use iroha_primitives::addr::SocketAddr;
use norito::json::{self, JsonDeserialize, JsonSerialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read as _, Write},
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use toml::{Table, Value};
use zeroize::Zeroizing;

const SCHEMA: &str = "iroha.taira.node-bootstrap.v1";
const GENESIS_MAX: usize = 64 * 1024 * 1024;
const BUNDLE_MAX: usize = 192 * 1024 * 1024;
const POLICY_MAX: usize = 1024 * 1024;
const GENESIS: &str = "genesis.signed.nrt";
const MANIFESTS: &str = "lane-manifests";

/// Sign one shareable network description. The publisher key is distinct from genesis custody.
#[derive(clap::Args, Debug)]
pub struct SignBootstrap {
    /// Canonical genesis.signed.nrt of the existing network.
    #[arg(long)]
    genesis: PathBuf,
    /// Public genesis.json matching the original signed block.
    #[arg(long)]
    genesis_manifest: PathBuf,
    /// Independently verified genesis-derived network identity.
    #[arg(long)]
    network_id: NetworkId,
    /// Flat Taira node configuration from which only shared policy is exported.
    #[arg(long)]
    source_config: PathBuf,
    /// Public founder endpoint, repeated once per genesis peer.
    #[arg(long, required = true, value_name = "KEY@HOST:PORT")]
    seed: Vec<String>,
    /// Public governance manifest, repeated for each governed lane.
    #[arg(long)]
    lane_manifest: Vec<PathBuf>,
    /// Absolute path to the owner-only Ed25519 distribution key.
    #[arg(long)]
    signing_key_file: PathBuf,
    /// Expiry of this seed list, in Unix seconds.
    #[arg(long)]
    expires_at: u64,
    /// New public bundle file.
    #[arg(long)]
    output: PathBuf,
}

/// Initialize locally, without a wallet, account, admission token or transaction.
#[derive(clap::Args, Debug)]
pub struct Join {
    /// Published signed Taira bootstrap file.
    #[arg(long)]
    bundle: PathBuf,
    /// Independently pinned Ed25519 distribution key.
    #[arg(long)]
    trusted_key: PublicKey,
    /// Independently pinned genesis-derived Taira identity.
    #[arg(long)]
    network_id: NetworkId,
    /// New absolute data directory outside source control.
    #[arg(long)]
    data_dir: PathBuf,
    /// Public P2P endpoint advertised to the network.
    #[arg(long, value_name = "HOST:PORT")]
    public_address: SocketAddr,
    /// P2P listen address.
    #[arg(long, default_value = "0.0.0.0:1337")]
    listen: std::net::SocketAddr,
    /// Local Torii port. The generated API listens on loopback only.
    #[arg(long, default_value = "8080")]
    torii_port: std::num::NonZeroU16,
}

#[derive(JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Bootstrap {
    schema: String,
    chain: String,
    discriminant: u16,
    network_id: NetworkId,
    expires_at: u64,
    genesis_base64: String,
    genesis_manifest: String,
    seeds: Vec<String>,
    policy_toml: String,
    manifests: BTreeMap<String, String>,
    admission: String,
    activation: String,
    upgrades: String,
}

#[derive(JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct SignedBootstrap {
    bootstrap: Bootstrap,
    signature_hex: String,
}

struct Verified {
    wire: Vec<u8>,
    manifest: iroha_genesis::RawGenesisTransaction,
    genesis_key: PublicKey,
    initial_ceiling: u32,
    pops: BTreeMap<PublicKey, Vec<u8>>,
    suite: Algorithm,
    policy: Table,
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let path = std::path::absolute(path)?;
    let parent = OwnerDirectory::open(path.parent().ok_or_else(|| eyre!("missing parent"))?)?;
    parent.write_private_atomic(
        path.file_name().ok_or_else(|| eyre!("missing filename"))?,
        bytes,
        CreateNew,
    )?;
    Ok(())
}

fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    let file = fs::File::open(path).wrap_err_with(|| format!("open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= max as u64,
        "invalid bootstrap input size or type"
    );
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= max,
        "empty or oversized bootstrap input"
    );
    Ok(bytes)
}

// This list is also applied on import. A publisher has no authority to set
// filesystem paths, private keys, binaries, API exposure or local voting mode.
fn public_policy(table: &Table) -> Table {
    let mut policy = Table::new();
    let governance = super::parliament_seating::GOV_SEATING_KEYS
        .into_iter()
        .chain([
            "citizenship_escrow_account",
            "plain_voting_enabled",
            "min_bond_amount",
            "window_span",
            "min_turnout",
            "voting_asset_id",
            "bond_escrow_account",
            "slash_receiver_account",
            "viral_incentive_pool_account",
            "viral_escrow_account",
            "sorafs_pin_fee_treasury_account",
            "parliament_timed_ovn",
            "parliament_tle_key_lifecycle",
            "sorafs_pin_policy",
            "sorafs_telemetry",
        ])
        .collect::<Vec<_>>();
    for (section, fields) in [
        ("gov", governance.as_slice()),
        (
            "nexus",
            &[
                "lane_count",
                "lane_catalog",
                "dataspace_catalog",
                "routing_policy",
                "fusion",
                "governance",
                "staking",
                "da",
                "endorsement",
            ][..],
        ),
        (
            "pipeline",
            &["signature_batch_max_bls", "signature_batch_max_ed25519"],
        ),
        ("confidential", &["enabled", "assume_valid"]),
        ("nts", &["enforcement_mode"]),
    ] {
        if let Some(source) = table.get(section).and_then(Value::as_table) {
            let mut selected = Table::new();
            for &name in fields {
                if let Some(value) = source.get(name) {
                    selected.insert(name.into(), value.clone());
                }
            }
            if !selected.is_empty() {
                policy.insert(section.into(), Value::Table(selected));
            }
        }
    }
    policy
}

fn manifest_name(name: &str) -> Result<()> {
    let alias = name
        .strip_suffix(".manifest.json")
        .ok_or_else(|| eyre!("expected ALIAS.manifest.json"))?;
    ensure!(
        !alias.is_empty()
            && alias.len() <= 128
            && alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid lane manifest name"
    );
    Ok(())
}

fn validate_address(address: &SocketAddr) -> Result<()> {
    let host = address.host_str();
    ensure!(
        address.port() != 0
            && !host.is_empty()
            && host.parse::<std::net::IpAddr>().map_or_else(
                |_| host.len() <= 253
                    && host.split('.').all(|s| !s.is_empty()
                        && s.len() <= 63
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
                |ip| !ip.is_unspecified() && !ip.is_multicast(),
            ),
        "expected a concrete P2P address and nonzero port"
    );
    Ok(())
}

impl Bootstrap {
    fn message(&self) -> Result<Vec<u8>> {
        let mut payload = b"iroha:taira:node-bootstrap:v1\0".to_vec();
        payload.extend_from_slice(&json::to_vec(self)?);
        ensure!(payload.len() <= BUNDLE_MAX, "bootstrap exceeds size bound");
        Ok(payload)
    }

    fn validate_policy(&self, network: NetworkId) -> Result<Table> {
        ensure!(
            self.schema == SCHEMA
                && self.chain == DEFAULT_CHAIN_ID
                && self.discriminant == DEFAULT_CHAIN_DISCRIMINANT
                && self.network_id == network
                && self.admission == "permissionless-observer"
                && self.activation == "global-npos"
                && self.upgrades == "governed",
            "wrong Taira identity or policy"
        );
        ensure!(
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() < self.expires_at,
            "expired bootstrap"
        );
        ensure!(
            self.policy_toml.len() <= POLICY_MAX
                && self.manifests.len() <= 64
                && self.genesis_manifest.len() <= GENESIS_MAX,
            "oversized public policy"
        );
        let policy: Table = toml::from_str(&self.policy_toml)?;
        ensure!(
            policy == public_policy(&policy)
                && policy
                    .get("confidential")
                    .and_then(|t| t.get("assume_valid"))
                    .is_none_or(|v| v.as_bool() == Some(false)),
            "node-local settings in public policy"
        );
        for (name, body) in &self.manifests {
            manifest_name(name)?;
            ensure!(body.len() <= POLICY_MAX, "oversized lane manifest");
            let input = json::from_str::<iroha_data_model::nexus::NativeLaneManifestV1>(body)?;
            ensure!(
                input.lane.as_deref() == name.strip_suffix(".manifest.json"),
                "manifest name and lane differ"
            );
        }
        Ok(policy)
    }

    fn verify(&self, network: NetworkId) -> Result<Verified> {
        let policy = self.validate_policy(network)?;
        let wire = STANDARD.decode(&self.genesis_base64)?;
        ensure!(wire.len() <= GENESIS_MAX, "oversized genesis");
        let block = iroha_genesis::decode_signed_genesis(&wire)?;
        let authenticated =
            authenticated_genesis(&block).map_err(|err| eyre!("invalid signed genesis: {err}"))?;
        ensure!(
            authenticated.network_id() == network
                && authenticated.metadata().mode == SumeragiConsensusMode::Npos
                && authenticated.metadata().sumeragi_context.root_scope
                    == SumeragiRootScope::Global,
            "bootstrap requires the exact pinned Global NPoS genesis"
        );
        let witness = block
            .external_transactions()
            .next()
            .ok_or_else(|| eyre!("missing genesis authority"))?
            .bound_authority_witness()
            .map_err(|_| eyre!("invalid genesis witness"))?;
        let genesis_key = witness
            .view()
            .single_public_key()
            .map_err(|_| eyre!("expected a single genesis signer"))?;
        let manifest: iroha_genesis::RawGenesisTransaction =
            json::from_str(&self.genesis_manifest)?;
        ensure!(
            manifest.chain_id().as_ref() == DEFAULT_CHAIN_ID
                && manifest.chain_discriminant() == DEFAULT_CHAIN_DISCRIMINANT,
            "genesis manifest is not for Taira"
        );
        let validated = iroha_genesis::validate_prepared_genesis_bundle(
            &wire,
            &manifest,
            &genesis_key,
            network.into_genesis_hash(),
        )?;
        let pops = validated.validator_pops().clone();
        let initial_ceiling = manifest
            .effective_parameters()?
            .custom()
            .get(&SumeragiNposParameters::parameter_id())
            .map(SumeragiNposParameters::from_custom_parameter)
            .transpose()?
            .flatten()
            .ok_or_else(|| eyre!("missing signed election parameters"))?
            .max_validators();
        let suite = pops
            .first_key_value()
            .ok_or_else(|| eyre!("empty founding roster"))?
            .0
            .try_algorithm()?;
        ensure!(
            self.seeds.len() == pops.len(),
            "expected one endpoint per founder"
        );
        let mut keys = BTreeSet::new();
        let mut endpoints = BTreeSet::new();
        for seed in &self.seeds {
            let peer = seed.parse::<Peer>()?;
            validate_address(peer.address())?;
            let key = peer.id().public_key();
            ensure!(
                pops.contains_key(key)
                    && key.try_algorithm()? == suite
                    && keys.insert(key.clone())
                    && endpoints.insert(peer.address().to_literal()),
                "duplicate or non-founder seed"
            );
        }
        Ok(Verified {
            wire,
            manifest,
            initial_ceiling,
            genesis_key,
            pops,
            suite,
            policy,
        })
    }
}

impl SignBootstrap {
    pub(crate) fn run(&self, out: &mut impl Write) -> Result<()> {
        let _guard = ChainDiscriminantGuard::enter(DEFAULT_CHAIN_DISCRIMINANT);
        iroha_genesis::init_instruction_registry();
        let source = iroha_fs::read_private(&self.source_config, POLICY_MAX)?;
        let table = iroha_deploy::secret_toml::Table::new(iroha_deploy::secret_toml::parse_table(
            std::str::from_utf8(&source)?,
            "Taira node configuration",
        )?);
        let matches = table.get("chain").and_then(Value::as_str) == Some(DEFAULT_CHAIN_ID)
            && table.get("chain_discriminant").and_then(Value::as_integer)
                == Some(i64::from(DEFAULT_CHAIN_DISCRIMINANT))
            && !table.contains_key("profile")
            && !table.contains_key("extends");
        let policy = public_policy(&table);

        ensure!(
            matches,
            "expected a self-contained Taira node configuration"
        );
        ensure!(self.lane_manifest.len() <= 64, "too many lane manifests");
        let mut manifests = BTreeMap::new();
        for path in &self.lane_manifest {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| eyre!("missing manifest name"))?;
            manifest_name(name)?;
            ensure!(
                manifests
                    .insert(name.to_owned(), String::from_utf8(read(path, POLICY_MAX)?)?)
                    .is_none(),
                "duplicate lane manifest"
            );
        }
        let bootstrap = Bootstrap {
            schema: SCHEMA.into(),
            chain: DEFAULT_CHAIN_ID.into(),
            discriminant: DEFAULT_CHAIN_DISCRIMINANT,
            network_id: self.network_id,
            expires_at: self.expires_at,
            genesis_base64: STANDARD.encode(read(&self.genesis, GENESIS_MAX)?),
            genesis_manifest: String::from_utf8(read(&self.genesis_manifest, GENESIS_MAX)?)?,
            seeds: self.seed.clone(),
            policy_toml: toml::to_string(&policy)?,
            manifests,
            admission: "permissionless-observer".into(),
            activation: "global-npos".into(),
            upgrades: "governed".into(),
        };
        let verified = bootstrap.verify(self.network_id)?;
        let key = operator_key::load_operator_key_pair(&self.signing_key_file)?;
        ensure!(
            key.algorithm() == Algorithm::Ed25519 && key.public_key() != &verified.genesis_key,
            "use a separate Ed25519 distribution key"
        );
        let signature = Signature::try_new(key.private_key(), &bootstrap.message()?)?;
        let bundle = SignedBootstrap {
            bootstrap,
            signature_hex: hex::encode(signature.payload()),
        };
        let bytes = json::to_json_bounded(&bundle, BUNDLE_MAX)?.into_bytes();
        write_new(&self.output, &bytes)?;
        writeln!(
            out,
            "{}",
            json::to_json(
                &norito::json!({"network_id": (self.network_id.to_string()), "trusted_key": (key.public_key().to_string())})
            )?
        )?;
        Ok(())
    }
}

impl Join {
    pub(crate) fn run(&self, out: &mut impl Write) -> Result<()> {
        let _guard = ChainDiscriminantGuard::enter(DEFAULT_CHAIN_DISCRIMINANT);
        iroha_genesis::init_instruction_registry();
        let bootstrap = self.authenticate()?;
        let verified = bootstrap.verify(self.network_id)?;
        ensure!(
            self.trusted_key != verified.genesis_key,
            "expected separate distribution key"
        );
        validate_address(&self.public_address)?;
        for seed in &bootstrap.seeds {
            ensure!(
                seed.parse::<Peer>()?.address() != &self.public_address,
                "the joining endpoint is already a founder endpoint"
            );
        }
        ensure!(
            self.listen.port() != 0 && self.listen.port() != self.torii_port.get(),
            "invalid or conflicting listen ports"
        );
        let public = self.initialize(&bootstrap, &verified)?;
        let endpoint = format!("{public}@{}", self.public_address.to_literal());
        writeln!(
            out,
            "{}",
            json::to_json(&norito::json!({
                "network_id": (self.network_id.to_string()), "peer_id": (public.to_string()),
                "peer_endpoint": (endpoint),
                "role": "observer", "status": "initialized", "founders": (verified.pops.len()),
                "genesis_max_validators": (verified.initial_ceiling),
                "config": (self.data_dir.join("observer.toml").display().to_string())
            }))?
        )?;
        Ok(())
    }

    fn authenticate(&self) -> Result<Bootstrap> {
        ensure!(
            self.trusted_key.try_algorithm()? == Algorithm::Ed25519,
            "expected Ed25519 publisher"
        );
        let bytes = read(&self.bundle, BUNDLE_MAX)?;
        let signed: SignedBootstrap = json::from_slice(&bytes)?;
        ensure!(
            json::to_vec(&signed)? == bytes
                && signed.signature_hex.len() == 128
                && signed
                    .signature_hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "noncanonical signed bootstrap"
        );
        drop(bytes);
        let bootstrap = signed.bootstrap;
        Signature::try_from_hex(signed.signature_hex)?
            .verify(&self.trusted_key, &bootstrap.message()?)
            .wrap_err("untrusted Taira bootstrap signature")?;
        Ok(bootstrap)
    }

    fn initialize(&self, bootstrap: &Bootstrap, verified: &Verified) -> Result<PublicKey> {
        let parent = self
            .data_dir
            .parent()
            .ok_or_else(|| eyre!("missing data directory parent"))?;
        ensure!(
            self.data_dir.is_absolute() && parent.canonicalize()? == parent,
            "use an absolute, direct data directory"
        );
        for ancestor in parent.ancestors() {
            ensure!(
                !ancestor.join(".git").try_exists()?,
                "node custody must stay outside Git"
            );
        }
        let parent = OwnerDirectory::open(parent)?;
        let name = self
            .data_dir
            .file_name()
            .ok_or_else(|| eyre!("missing node directory name"))?;
        ensure!(
            !self.data_dir.try_exists()?,
            "node directory already exists"
        );
        let (public, private) = KeyPair::try_random_with_algorithm(verified.suite)?.into_parts();
        // Use the canonical record accepted by the node, staking CLI, and
        // the beacon ceremony's separate one-shot credential carrier.
        let literal = Zeroizing::new(ExposedPrivateKey(private).try_to_multihash_string()?);
        let secret = Zeroizing::new(format!("{}\n", literal.as_str()));
        let temp = tempfile::Builder::new()
            .prefix(".taira-node-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent.path())?;
        let directory = PrivateDirectory::open(temp.path())?;
        directory.publish_private_child(
            data_dir::SECRETS_DIR,
            &[
                (data_dir::VALIDATOR_KEY, secret.as_bytes()),
                (data_dir::TRANSPORT_KEY, LocalIdentity::generate()?.record()),
                (data_dir::STREAMING_KEY, LocalIdentity::generate()?.record()),
            ],
        )?;
        directory.write_atomic(GENESIS, &verified.wire, CreateNew)?;
        if !bootstrap.manifests.is_empty() {
            let files = bootstrap
                .manifests
                .iter()
                .map(|(name, body)| (name.as_str(), body.as_bytes()))
                .collect::<Vec<_>>();
            directory.publish_private_child(MANIFESTS, &files)?;
        }
        self.write_configs(&directory, bootstrap, verified, &public)?;
        directory.sync()?;
        parent.revalidate()?;
        directory.rename_to_sibling(name, CreateNew)?;
        let _ = temp.keep();
        Ok(public)
    }

    fn write_configs(
        &self,
        directory: &PrivateDirectory,
        bootstrap: &Bootstrap,
        verified: &Verified,
        public: &PublicKey,
    ) -> Result<()> {
        let stage = directory.path();
        for (name, role) in [
            ("observer.toml", NodeRole::Observer),
            ("candidate.toml", NodeRole::Validator),
        ] {
            let table = self.config(bootstrap, verified, public, role)?;
            let path = stage.join(name);
            directory.write_atomic(name, toml::to_string(&table)?.as_bytes(), CreateNew)?;
            let (user, _) =
                open_node_config(NodeFile::Path(path), NodeConfigOptions { sora: true })
                    .and_then(|reader| reader.read())
                    .map_err(|err| eyre!("read generated {name}: {err:?}"))?;
            let mut config = user
                .parse()
                .map_err(|err| eyre!("validate generated {name}: {err:?}"))?;
            iroha_config::sora_profile::SoraProfileSelection::from_table(&table).apply(&mut config);
            ensure!(
                config.confidential.enabled && !config.confidential.assume_valid,
                "Taira requires confidential verification"
            );
            ensure!(
                config.sumeragi.role == role
                    && config.common.peer.id.public_key() == public
                    && config.common.trusted_peers.value().pops == verified.pops
                    && config.genesis.expected_hash == self.network_id.into_genesis_hash(),
                "generated node identity mismatch"
            );
            if role == NodeRole::Observer {
                if !bootstrap.manifests.is_empty() {
                    config.nexus.registry.manifest_directory = Some(stage.join(MANIFESTS));
                }
                // Execute the original genesis under this node's shared policies.
                // A valid publisher signature cannot override the signed State commitments.
                iroha_deploy::genesis::staging::staged_signed_native_genesis(
                    &verified.manifest,
                    &verified.wire,
                    &config,
                )
                .wrap_err("replay signed genesis with Taira node policy")?;
            }
        }
        Ok(())
    }

    fn config(
        &self,
        bootstrap: &Bootstrap,
        verified: &Verified,
        public: &PublicKey,
        role: NodeRole,
    ) -> Result<Table> {
        let mut table = verified.policy.clone();
        table.insert("chain".into(), Value::String(DEFAULT_CHAIN_ID.into()));
        table.insert(
            "chain_discriminant".into(),
            Value::Integer(i64::from(DEFAULT_CHAIN_DISCRIMINANT)),
        );
        table.insert("data_dir".into(), Value::String(".".into()));
        table.insert("public_key".into(), Value::String(public.to_string()));
        table.insert(
            "trusted_peers".into(),
            Value::Array(bootstrap.seeds.iter().cloned().map(Value::String).collect()),
        );
        table.insert(
            "trusted_peers_pop".into(),
            Value::Array(
                verified
                    .pops
                    .iter()
                    .map(|(key, pop)| {
                        Value::Table(Table::from_iter([
                            ("public_key".to_owned(), Value::String(key.to_string())),
                            ("pop_hex".to_owned(), Value::String(hex::encode(pop))),
                        ]))
                    })
                    .collect(),
            ),
        );
        let role = match role {
            NodeRole::Observer => "observer",
            NodeRole::Validator => "validator",
        };
        table.insert("sumeragi".into(), toml::toml! { role = (role) }.into());
        let listen = self.listen.to_string().parse::<SocketAddr>()?.to_literal();
        let torii = SocketAddr::from(([127, 0, 0, 1], self.torii_port.get())).to_literal();
        let public_address = self.public_address.to_literal();
        table.insert(
            "network".into(),
            toml::toml! {
                address = (listen)
                public_address = (public_address)
            }
            .into(),
        );
        table.insert("torii".into(), toml::toml! { address = (torii) }.into());
        table.insert(
            "genesis".into(),
            toml::toml! {
                file = (GENESIS)
                public_key = (verified.genesis_key.to_string())
                expected_hash = (self.network_id.to_string())
            }
            .into(),
        );
        if !bootstrap.manifests.is_empty() {
            let directory = self.data_dir.join(MANIFESTS);
            let path = directory
                .to_str()
                .ok_or_else(|| eyre!("invalid manifest path"))?;
            let nexus = table
                .get_mut("nexus")
                .and_then(Value::as_table_mut)
                .ok_or_else(|| eyre!("missing lane catalog"))?;
            nexus.insert(
                "registry".into(),
                toml::toml! { manifest_directory = (path) }.into(),
            );
        }
        Ok(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deployment_genesis_fixture::{Fixture, key};
    use clap::Parser as _;
    use std::os::unix::fs::MetadataExt as _;

    fn fixture() -> (tempfile::TempDir, SignBootstrap, Join) {
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        let root = tempfile::Builder::new()
            .prefix(".taira-join-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(home)
            .unwrap();
        let path = root.path();
        let fixture = Fixture::new();
        let network_id = NetworkId::from_genesis_hash(fixture.block.hash());
        let publisher = key(85, Algorithm::Ed25519);
        let sign = SignBootstrap {
            genesis: path.join(GENESIS),
            genesis_manifest: path.join("genesis.json"),
            network_id,
            source_config: path.join("source.toml"),
            seed: iroha_genesis::signed_genesis_validator_pops(&fixture.block)
                .unwrap()
                .keys()
                .enumerate()
                .map(|(n, key)| format!("{key}@127.0.0.1:{}", 1400 + n))
                .collect(),
            lane_manifest: vec![],
            signing_key_file: path.join("publisher.key"),
            expires_at: u64::MAX,
            output: path.join("bundle.json"),
        };
        write_new(
            &sign.genesis_manifest,
            &json::to_vec(&fixture.manifest).unwrap(),
        )
        .unwrap();
        write_new(&sign.genesis, &fixture.block.encode_wire().unwrap()).unwrap();
        write_new(
            &sign.signing_key_file,
            ExposedPrivateKey(publisher.private_key().clone())
                .try_to_multihash_string()
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        write_new(&sign.source_config, format!("chain = '{DEFAULT_CHAIN_ID}'\nchain_discriminant = {DEFAULT_CHAIN_DISCRIMINANT}\nprivate_key = 'never-export'\n[torii]\naddress = 'never-export'\n[gov]\nprivate_key = 'never-export'\n[nexus.registry]\nmanifest_directory = 'never-export'\n").as_bytes()).unwrap();
        let join = Join {
            data_dir: path.join("node"),
            bundle: sign.output.clone(),
            network_id,
            trusted_key: publisher.public_key().clone(),
            public_address: "127.0.0.1:1337".parse().unwrap(),
            listen: "127.0.0.1:1337".parse().unwrap(),
            torii_port: 8080.try_into().unwrap(),
        };
        (root, sign, join)
    }

    #[test]
    fn signed_policy_incompatible_with_genesis_leaves_no_node() -> Result<()> {
        // This synthetic genesis was executed without the SORA data availability
        // policy. Even an authentic publication must fail the local replay.
        let (root, sign, join) = fixture();
        sign.run(&mut Vec::new())?;
        ensure!(!fs::read_to_string(&sign.output)?.contains("never-export"));
        let error = join.run(&mut Vec::new()).expect_err("policy differs");
        assert!(format!("{error:#}").contains("Proof policy hash mismatch"));
        assert!(!join.data_dir.exists());
        assert!(fs::read_dir(root.path())?.all(|file| {
            !file
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".taira-node-")
        }));
        Ok(())
    }

    #[test]
    fn generated_taira_four_founders_seven_seat_bootstrap_replays_with_governed_lanes() -> Result<()>
    {
        use iroha_deploy::sora_network::{
            FaucetSigner, NetworkOptions, SoraProfile, generate_network_with_faucet,
        };
        let (root, mut sign, mut join) = fixture();
        let dir = root.path().join("network");
        let opts = NetworkOptions {
            sora_profile: SoraProfile::Nexus,
            peers: 4.try_into()?,
            seed: Some("taira-public-join".to_owned()),
            bind_host: "127.0.0.1".into(),
            public_host: "127.0.0.1".into(),
            base_api_port: 29_080,
            base_p2p_port: 33_337,
            out_dir: dir.clone(),
            block_cadence_ms: Some(5000),
        };
        generate_network_with_faucet(
            &opts,
            &mut std::io::BufWriter::new(Vec::new()),
            Some(DEFAULT_CHAIN_ID),
            None,
            FaucetSigner::NetworkDefault,
            None,
            std::num::NonZeroU16::new(7),
        )?;
        sign.genesis = dir.join(GENESIS);
        sign.genesis_manifest = dir.join("genesis.json");
        sign.source_config = dir.join("peer0.toml");
        sign.network_id = fs::read_to_string(dir.join("genesis.expected_hash"))?
            .trim()
            .parse()?;
        join.network_id = sign.network_id;
        sign.lane_manifest = fs::read_dir(dir.join(MANIFESTS))?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<std::io::Result<_>>()?;
        sign.seed = (0..4)
            .map(|i| {
                let file = iroha_fs::read_private(dir.join(format!("peer{i}.toml")), POLICY_MAX)?;
                let table = iroha_deploy::secret_toml::Table::new(
                    iroha_deploy::secret_toml::parse_table(std::str::from_utf8(&file)?, "peer")?,
                );
                Ok(format!(
                    "{}@127.0.0.1:{}",
                    table["public_key"].as_str().unwrap(),
                    33337 + i
                ))
            })
            .collect::<Result<_>>()?;
        sign.run(&mut Vec::new())?;
        let args = crate::Args::try_parse_from([
            "iroha",
            "taira",
            "join",
            "--data-dir",
            join.data_dir.to_str().unwrap(),
            "--network-id",
            &join.network_id.to_string(),
            "--trusted-key",
            &join.trusted_key.to_string(),
            "--public-address",
            "127.0.0.1:1337",
            "--bundle",
            join.bundle.to_str().unwrap(),
        ])?;
        assert!(matches!(
            args.command,
            crate::Command::Taira(super::super::Command::Join(_))
        ));
        let mut receipt = Vec::new();
        join.run(&mut receipt)?;
        let fields: json::Value = json::from_slice(&receipt)?;
        assert_eq!(fields["genesis_max_validators"].as_u64(), Some(7));
        assert_eq!(fields["founders"].as_u64(), Some(4));
        let file = join.data_dir.join("secrets/validator.key");
        let peer = operator_key::load_operator_key_pair(&file)?;
        let contact = fields["peer_endpoint"].as_str().unwrap();
        let endpoint = contact.parse::<Peer>()?;
        assert_eq!(endpoint.id().public_key(), peer.public_key());
        assert_eq!(endpoint.address(), &join.public_address);
        let text = String::from_utf8(receipt)?;
        assert!(text.contains(&peer.public_key().to_string()));
        let record = Zeroizing::new(fs::read_to_string(&file)?);
        let literal = record.strip_suffix('\n').expect("one trailing LF");
        assert!(!literal.contains(['\r', '\n']));
        assert!(!text.contains(literal));
        assert_eq!(
            fs::read(join.data_dir.join(GENESIS))?,
            fs::read(&sign.genesis)?
        );
        assert_eq!(fs::metadata(&join.data_dir)?.mode() & 0o777, 0o700);
        assert!(
            fs::read_to_string(join.data_dir.join("observer.toml"))?
                .contains("role = \"observer\"")
        );
        assert!(
            fs::read_to_string(join.data_dir.join("candidate.toml"))?
                .contains("role = \"validator\"")
        );
        assert!(join.run(&mut Vec::new()).is_err());
        assert_eq!(
            operator_key::load_operator_key_pair(&file)?.public_key(),
            peer.public_key()
        );
        join.data_dir = root.path().join("another");
        join.public_address = "127.0.0.1:1338".parse()?;
        join.run(&mut Vec::new())?;
        assert_ne!(
            operator_key::load_operator_key_pair(&join.data_dir.join("secrets/validator.key"))?
                .public_key(),
            peer.public_key()
        );
        // A direct dial contact is local routing information. No change to
        // either the authenticated founder proofs or the ledger is needed.
        let path = join.data_dir.join("candidate.toml");
        let mut candidate: Table = toml::from_str(&fs::read_to_string(&path)?)?;
        candidate["trusted_peers"]
            .as_array_mut()
            .unwrap()
            .push(Value::String(contact.to_owned()));
        fs::write(&path, toml::to_string(&candidate)?)?;
        let (user, _) = open_node_config(NodeFile::Path(path), NodeConfigOptions { sora: true })
            .and_then(|reader| reader.read())
            .map_err(|err| eyre!("{err:?}"))?;
        let config = user.parse().map_err(|err| eyre!("{err:?}"))?;
        let trusted = config.common.trusted_peers.value();
        assert!(trusted.others.iter().any(|p| p.id() == endpoint.id()));
        assert_eq!(trusted.pops.len(), 4);
        assert!(!trusted.pops.contains_key(peer.public_key()));
        for path in sign.lane_manifest {
            assert_eq!(
                fs::read(
                    join.data_dir
                        .join(MANIFESTS)
                        .join(path.file_name().unwrap())
                )?,
                fs::read(path)?
            );
        }
        Ok(())
    }

    #[test]
    fn refuses_untrusted_expired_incomplete_or_redirected_bootstrap_before_key_creation()
    -> Result<()> {
        let (_root, mut sign, mut join) = fixture();
        sign.run(&mut Vec::new())?;
        let good = fs::read(&join.bundle)?;
        let mut signed: SignedBootstrap = json::from_slice(&good)?;
        let saved = join.trusted_key.clone();
        join.trusted_key = key(86, Algorithm::Ed25519).public_key().clone();
        assert!(join.run(&mut Vec::new()).is_err());
        join.trusted_key = saved;
        join.network_id = NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"other network")),
        );
        assert!(join.run(&mut Vec::new()).is_err());
        join.network_id = sign.network_id;
        signed.bootstrap.seeds[0].push('0');
        fs::write(&join.bundle, json::to_vec(&signed)?)?;
        assert!(join.run(&mut Vec::new()).is_err());
        fs::remove_file(&join.bundle)?;
        sign.expires_at = 1;
        assert!(sign.run(&mut Vec::new()).is_err());
        sign.expires_at = u64::MAX;
        sign.seed[1] = sign.seed[0].clone();
        assert!(sign.run(&mut Vec::new()).is_err());
        sign.seed.pop();
        assert!(sign.run(&mut Vec::new()).is_err());
        assert!(manifest_name("../other.manifest.json").is_err());
        manifest_name("dpn.manifest.json")?;
        assert!(validate_address(&"0.0.0.0:1337".parse()?).is_err());
        assert!(!join.data_dir.exists());
        Ok(())
    }
}
