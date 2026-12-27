//! Native private client bundle for one freshly generated four-validator Taira network.
//!
//! All signing material stays in the approved guest's owner-only runtime tree. The
//! generated public-input bundle is the independent authority for genesis and canary
//! identity; Kagami's private localnet files supply only the matching signer keys.
//! An explicit staging root and both generated base ports select a separate private
//! network. All three `--staging-*` arguments are required together; absent them,
//! the public reset retains its existing origins and storage selection.

use super::*;
use iroha::{config::HttpTransportPolicy, data_model::NetworkId};
use iroha_crypto::{ExposedPrivateKey, KeyPair};
use iroha_model_base::topology::LaneId;
use zeroize::Zeroizing;

const RUNTIME_ROOT: &str = "/private/runtime/taira-public-reset";
const MAX_CLIENT_INPUT_BYTES: u64 = 1024 * 1024;
const MAX_KEY_BYTES: u64 = 128;

/// Independent private-root and generated-port selection shared by native staging commands.
#[derive(clap::Args, Debug, Default)]
#[expect(
    clippy::struct_field_names,
    reason = "Field names define the staging-prefixed clap flags and their cross-argument requirements"
)]
pub(super) struct StagedRuntimeArgs {
    /// Existing direct owner-only child of the approved Taira runtime root.
    #[arg(long, value_name = "DIR", requires_all = ["staging_api_base_port", "staging_p2p_base_port"])]
    staging_root: Option<PathBuf>,
    /// Independently approved first generated Torii port; reserves four consecutive ports.
    #[arg(long, value_name = "PORT", requires_all = ["staging_root", "staging_p2p_base_port"], value_parser = clap::value_parser!(u16).range(1..=65532))]
    staging_api_base_port: Option<u16>,
    /// Independently approved first generated P2P port; reserves four consecutive ports.
    #[arg(long, value_name = "PORT", requires_all = ["staging_root", "staging_api_base_port"], value_parser = clap::value_parser!(u16).range(1..=65532))]
    staging_p2p_base_port: Option<u16>,
}

/// Validated public selection for a private four-validator successor.
#[derive(Clone, Debug)]
pub(super) struct StagedRuntimeLayout {
    root: PathBuf,
    api_base_port: u16,
    p2p_base_port: u16,
}

impl StagedRuntimeArgs {
    /// Validate the complete independent selection without reading any signing input.
    pub(super) fn layout(&self) -> Result<Option<StagedRuntimeLayout>> {
        match (
            &self.staging_root,
            self.staging_api_base_port,
            self.staging_p2p_base_port,
        ) {
            (None, None, None) => Ok(None),
            (Some(root), Some(api), Some(p2p)) => {
                runtime_path(root, "staging root")?;
                validate_staged_normal_path(root, "staging root")?;
                if root.parent() != Some(Path::new(RUNTIME_ROOT)) {
                    return Err(eyre!(
                        "staging root must be a direct child of the approved runtime root"
                    ));
                }
                validate_staged_ports(api, p2p)?;
                Ok(Some(StagedRuntimeLayout {
                    root: root.clone(),
                    api_base_port: api,
                    p2p_base_port: p2p,
                }))
            }
            _ => Err(eyre!(
                "staging requires its root and both generated base ports"
            )),
        }
    }
}

fn validate_staged_ports(api: u16, p2p: u16) -> Result<()> {
    let ranges = [api, p2p]
        .into_iter()
        .map(|base| {
            base.checked_add(3)
                .filter(|_| base != 0)
                .map(|end| base..=end)
                .ok_or_else(|| eyre!("staging ports must select complete nonzero four-peer ranges"))
        })
        .collect::<Result<Vec<_>>>()?;
    if ranges[0].clone().any(|port| ranges[1].contains(&port))
        || ranges.iter().any(|range| {
            range.clone().any(|port| {
                (8080..=8083).contains(&port) || (1337..=1340).contains(&port) || port == 8088
            })
        })
    {
        return Err(eyre!(
            "staging ports overlap each other or the serving Taira listeners"
        ));
    }
    Ok(())
}

impl StagedRuntimeLayout {
    /// Exact selected owner-private root; it is never a serving validator state root.
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// Require one normalized path strictly beneath the independent selected root.
    pub(super) fn validate_path(&self, path: &Path, label: &str) -> Result<()> {
        validate_staged_normal_path(path, label)?;
        if path == self.root || !path.starts_with(&self.root) {
            return Err(eyre!(
                "{label} must be beneath the exact selected staging root"
            ));
        }
        Ok(())
    }

    /// Explicit generated Torii port for the ordered validator slot.
    pub(super) fn api_port(&self, index: usize) -> Result<u16> {
        Self::slot_port(self.api_base_port, index)
    }

    /// Explicit generated P2P port for the ordered validator slot.
    pub(super) fn p2p_port(&self, index: usize) -> Result<u16> {
        Self::slot_port(self.p2p_base_port, index)
    }

    fn slot_port(base: u16, index: usize) -> Result<u16> {
        if index >= VALIDATOR_SLUGS.len() {
            return Err(eyre!(
                "staging port slot is outside the four-validator committee"
            ));
        }
        Ok(base + u16::try_from(index)?)
    }

    /// Private canary and validator HTTP origin from the approved generated port.
    pub(super) fn local_origin(&self, index: usize) -> Result<String> {
        Ok(format!("http://127.0.0.1:{}/", self.api_port(index)?))
    }

    /// Private validator state location separated from the serving `/var/lib/taira` tree.
    pub(super) fn validator_state_root(&self, validator: &str) -> Result<PathBuf> {
        if !VALIDATOR_SLUGS.contains(&validator) {
            return Err(eyre!("unknown canonical staging validator role"));
        }
        Ok(self.root.join("validators").join(validator))
    }

    /// Hold the selected root's native directory identity through one operation.
    pub(super) fn hold_root(&self) -> Result<StagedRuntimeRoot> {
        StagedRuntimeRoot::open(self.root())
    }
}

fn validate_staged_normal_path(path: &Path, label: &str) -> Result<()> {
    validate_absolute_normal_path(path, label)?;
    if path.to_str().is_none()
        || path.components().collect::<PathBuf>().as_os_str() != path.as_os_str()
    {
        return Err(eyre!("{label} must use its exact normalized UTF-8 path"));
    }
    Ok(())
}

/// Descriptor-held staging-root custody; child publication may change directory timestamps.
pub(super) struct StagedRuntimeRoot {
    path: PathBuf,
    #[cfg(unix)]
    file: File,
    #[cfg(unix)]
    identity: (u64, u64, u32, u32, u32),
}

impl StagedRuntimeRoot {
    #[cfg(unix)]
    fn open(path: &Path) -> Result<Self> {
        use std::os::unix::fs::MetadataExt as _;
        validate_owner_private_dir(path, "staging root")?;
        let file = File::from(rustix::fs::open(
            path,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )?);
        let metadata = file.metadata()?;
        let root = Self {
            path: path.to_path_buf(),
            identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.mode(),
                metadata.uid(),
                metadata.gid(),
            ),
            file,
        };
        root.check()?;
        Ok(root)
    }

    #[cfg(not(unix))]
    fn open(_path: &Path) -> Result<Self> {
        Err(eyre!("staging requires Unix directory custody"))
    }

    /// Revalidate the direct selected directory against its retained native descriptor.
    #[cfg(unix)]
    pub(super) fn check(&self) -> Result<()> {
        use std::os::unix::fs::MetadataExt as _;
        validate_owner_private_dir(&self.path, "staging root")?;
        for metadata in [self.file.metadata()?, fs::symlink_metadata(&self.path)?] {
            if (
                metadata.dev(),
                metadata.ino(),
                metadata.mode(),
                metadata.uid(),
                metadata.gid(),
            ) != self.identity
            {
                return Err(eyre!(
                    "selected staging root was substituted or changed custody"
                ));
            }
        }
        Ok(())
    }

    /// Refuse staging when native directory custody is unavailable.
    #[cfg(not(unix))]
    pub(super) fn check(&self) -> Result<()> {
        Err(eyre!("staging requires Unix directory custody"))
    }
}

fn validate_separate_directories(paths: &[&Path]) -> Result<()> {
    for (index, path) in paths.iter().enumerate() {
        if paths[index + 1..]
            .iter()
            .any(|other| path.starts_with(other) || other.starts_with(path))
        {
            return Err(eyre!(
                "staging input and output directories must be separate"
            ));
        }
    }
    Ok(())
}

/// Bind all generated listener slots to the independent private staging selection.
pub(super) fn validate_staged_config_ports(
    table: &toml::Table,
    index: usize,
    layout: &StagedRuntimeLayout,
) -> Result<()> {
    for (fields, port) in [
        (&["torii", "address"][..], layout.api_port(index)?),
        (&["network", "address"][..], layout.p2p_port(index)?),
        (&["network", "public_address"][..], layout.p2p_port(index)?),
    ] {
        let (field, parents) = fields
            .split_last()
            .ok_or_else(|| eyre!("listener path is empty"))?;
        let text = toml_text(toml_table(table, parents)?, field)?;
        let address: iroha_primitives::addr::SocketAddr =
            json::from_value(Value::String(text.to_owned()))
                .map_err(|_| eyre!("generated staging listener is not canonical"))?;
        if address != iroha_primitives::addr::SocketAddr::from(([127, 0, 0, 1], port)) {
            return Err(eyre!(
                "generated staging listener differs from the independent port selection"
            ));
        }
    }
    Ok(())
}

/// Produce one complete owner-private client bundle without contacting validators.
#[derive(clap::Args, Debug)]
pub(super) struct PrepareRuntimeClients {
    /// Optional independently approved private successor layout.
    #[command(flatten)]
    staging: StagedRuntimeArgs,
    /// Exact new Kagami localnet directory on the approved guest.
    #[arg(long, value_name = "DIR")]
    localnet_dir: PathBuf,
    /// Complete native prepare-public-inputs bundle for that genesis.
    #[arg(long, value_name = "DIR")]
    public_inputs_dir: PathBuf,
    /// Independent canary public.key and private.key directory.
    #[arg(long, value_name = "DIR")]
    canary_key_dir: PathBuf,
    /// Fresh bundle directory under an existing owner-only runtime directory.
    #[arg(long, value_name = "DIR")]
    output_dir: PathBuf,
}

/// The generator publishes one signer per slot in lane-zero registration order.
/// Governance and ZK use that pool. The separate public lane must bind the same pairs.
#[derive(Debug, PartialEq, Eq)]
struct ValidatorSlot {
    validator: AccountId,
    peer_id: PeerId,
}

fn validator_slots(genesis: &iroha_genesis::ValidatedGenesisBundle) -> Result<Vec<ValidatorSlot>> {
    use iroha_data_model::{
        block::consensus::SumeragiRootScope, parameter::system::SumeragiConsensusMode,
        transaction::Executable,
    };

    let metadata = genesis.consensus_metadata();
    if metadata.mode != SumeragiConsensusMode::Npos
        || metadata.sumeragi_context.root_scope != SumeragiRootScope::Global
    {
        return Err(eyre!("runtime clients require a global NPoS genesis"));
    }
    let roster = iroha_core::sumeragi::startup::genesis_committee_peers(genesis.block())?;
    let proofs = genesis
        .validator_pops()
        .keys()
        .cloned()
        .map(PeerId::from)
        .collect::<BTreeSet<_>>();
    if roster.len() != VALIDATOR_SLUGS.len()
        || proofs.len() != VALIDATOR_SLUGS.len()
        || roster.into_iter().collect::<BTreeSet<_>>() != proofs
    {
        return Err(eyre!(
            "signed genesis validator proofs differ from the four voting seats"
        ));
    }
    let mut lanes = ValidatorLanes::default();
    for transaction in genesis.block().external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return Err(eyre!(
                "runtime clients require explicit genesis instructions"
            ));
        };
        for instruction in instructions {
            lanes.apply(instruction, &proofs)?;
        }
    }
    lanes.slots()
}

#[derive(Default)]
struct ValidatorLanes {
    universal: Vec<ValidatorSlot>,
    public: Vec<ValidatorSlot>,
    active: BTreeSet<(LaneId, AccountId)>,
}

impl ValidatorLanes {
    fn apply(
        &mut self,
        instruction: &iroha_data_model::isi::InstructionBox,
        roster: &BTreeSet<PeerId>,
    ) -> Result<()> {
        use iroha_data_model::isi::{
            ActivatePublicLaneValidator, ExitPublicLaneValidator, RebindPublicLaneValidatorPeer,
            RegisterPublicLaneCandidate, RegisterPublicLaneValidator, SlashPublicLaneValidator,
        };
        let any = instruction.as_any();
        let register = any.downcast_ref::<RegisterPublicLaneValidator>();
        let activate = any.downcast_ref::<ActivatePublicLaneValidator>();
        let lane = if let Some(register) = register {
            register.lane_id
        } else if let Some(activate) = activate {
            activate.lane_id
        } else if any.is::<RebindPublicLaneValidatorPeer>()
            || any.is::<ExitPublicLaneValidator>()
            || any.is::<SlashPublicLaneValidator>()
            || any.is::<RegisterPublicLaneCandidate>()
        {
            return Err(eyre!(
                "signed genesis changes its initial validator bindings"
            ));
        } else {
            return Ok(());
        };
        let slots = if lane == LaneId::SINGLE {
            &mut self.universal
        } else if lane == LaneId::new(3) {
            &mut self.public
        } else {
            return Err(eyre!("unexpected Taira validator pool"));
        };
        if let Some(registration) = register {
            if !roster.contains(&registration.peer_id)
                || slots.len() >= VALIDATOR_SLUGS.len()
                || slots.iter().any(|slot| {
                    slot.peer_id == registration.peer_id || slot.validator == registration.validator
                })
            {
                return Err(eyre!(
                    "signed genesis must register distinct validator accounts and voting peers"
                ));
            }
            slots.push(ValidatorSlot {
                validator: registration.validator.clone(),
                peer_id: registration.peer_id.clone(),
            });
        } else if let Some(activation) = activate
            && (!slots
                .iter()
                .any(|slot| slot.validator == activation.validator)
                || !self.active.insert((lane, activation.validator.clone())))
        {
            return Err(eyre!(
                "signed genesis must activate each account once after registration"
            ));
        }
        Ok(())
    }

    fn slots(self) -> Result<Vec<ValidatorSlot>> {
        if self.universal.len() != VALIDATOR_SLUGS.len()
            || self.public.len() != VALIDATOR_SLUGS.len()
            || self.active.len() != 2 * VALIDATOR_SLUGS.len()
            || !self.universal.iter().all(|slot| self.public.contains(slot))
        {
            return Err(eyre!(
                "signed genesis must activate the same four account and peer pairs on both Taira validator pools"
            ));
        }
        Ok(self.universal)
    }
}

#[derive(JsonSerialize)]
struct ClientBundleReceipt {
    schema: String,
    output_dir: String,
    validator_clients: u8,
    genesis_hash: String,
    #[norito(skip_serializing_if = "Option::is_none")]
    staging: Option<StagedClientSelection>,
}

#[derive(JsonSerialize)]
struct StagedClientSelection {
    runtime_root: String,
    api_base_port: u16,
    p2p_base_port: u16,
}

fn runtime_path(path: &Path, label: &str) -> Result<()> {
    validate_absolute_normal_path(path, label)?;
    if !path.starts_with(RUNTIME_ROOT) || path == Path::new(RUNTIME_ROOT) {
        return Err(eyre!(
            "{label} must be beneath the approved private runtime root"
        ));
    }
    Ok(())
}

fn private_bytes(path: &Path, maximum: u64, label: &str) -> Result<Zeroizing<Vec<u8>>> {
    let pinned = pin_owner_private_file(path, label)?;
    if pinned.snapshot.len == 0 {
        return Err(eyre!("{label} is empty"));
    }
    Ok(Zeroizing::new(read_pinned_bytes(
        path,
        label,
        pinned.file.try_clone()?,
        &pinned.snapshot,
        maximum,
    )?))
}

fn toml_table<'a>(root: &'a toml::Table, path: &[&str]) -> Result<&'a toml::Table> {
    let mut table = root;
    for segment in path {
        table = table
            .get(*segment)
            .and_then(toml::Value::as_table)
            .ok_or_else(|| eyre!("generated config omits a required table"))?;
    }
    Ok(table)
}

fn toml_text<'a>(table: &'a toml::Table, key: &str) -> Result<&'a str> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .ok_or_else(|| eyre!("generated config omits a required string"))
}

fn parse_private_text(bytes: &[u8], label: &str) -> Result<Zeroizing<String>> {
    let text = std::str::from_utf8(bytes).map_err(|_| eyre!("{label} is not UTF-8"))?;
    let key = text.strip_suffix('\n').unwrap_or(text);
    if key.is_empty() || key.chars().any(char::is_whitespace) {
        return Err(eyre!("{label} is not one canonical key line"));
    }
    Ok(Zeroizing::new(key.to_owned()))
}

fn checked_key_pair(
    public: &str,
    private: &str,
    algorithm: Algorithm,
    label: &str,
) -> Result<PublicKey> {
    let public_key: PublicKey = public
        .parse()
        .map_err(|_| eyre!("{label} public key is invalid"))?;
    if public_key.to_string() != public || public_key.try_algorithm()? != algorithm {
        return Err(eyre!("{label} public key must be canonical {algorithm}"));
    }
    let private_key: ExposedPrivateKey = private
        .parse()
        .map_err(|_| eyre!("{label} private key is invalid"))?;
    if private_key.try_to_multihash_string()? != private {
        return Err(eyre!("{label} private key is not canonical"));
    }
    KeyPair::new(public_key.clone(), private_key.0)
        .map_err(|_| eyre!("{label} public and private keys differ"))?;
    Ok(public_key)
}

fn parse_base(bytes: &[u8], staging: Option<&StagedRuntimeLayout>) -> Result<toml::Table> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| eyre!("generated client config is not UTF-8"))?;
    let mut table: toml::Table =
        toml::from_str(text).map_err(|_| eyre!("generated client config is not TOML"))?;
    let result = (|| {
        let origin = staging
            .map(|layout| layout.local_origin(0))
            .transpose()?
            .unwrap_or_else(|| "http://127.0.0.1:8080/".into());
        if table.len() != 7
            || table.get("chain").and_then(toml::Value::as_str) != Some(CHAIN_ID)
            || table.get("network_id_file").and_then(toml::Value::as_str)
                != Some("genesis.expected_hash")
            || table.get("torii_url").and_then(toml::Value::as_str) != Some(origin.as_str())
            || table
                .get("http_transport_policy")
                .and_then(toml::Value::as_str)
                != Some(HttpTransportPolicy::Ordinary.as_str())
        {
            return Err(eyre!(
                "generated base client is not the exact selected localnet"
            ));
        }
        let tx = toml_table(&table, &["transaction"])?;
        if tx.len() != 3
            || tx.get("nonce").and_then(toml::Value::as_bool) != Some(false)
            || ["time_to_live_ms", "status_timeout_ms"]
                .iter()
                .any(|field| {
                    tx.get(*field)
                        .and_then(toml::Value::as_integer)
                        .is_none_or(|value| value <= 0)
                })
        {
            return Err(eyre!("generated base transaction policy differs"));
        }
        let account = toml_table(&table, &["account"])?;
        if account.len() != 3
            || account
                .get("chain_discriminant")
                .and_then(toml::Value::as_integer)
                != Some(i64::from(CHAIN_DISCRIMINANT))
        {
            return Err(eyre!("generated base account context differs"));
        }
        let admin_public = toml_text(account, "public_key")?;
        let admin_private = toml_text(account, "private_key")?;
        // Kagami's ledger client also funds the faucet. Canary and runtime
        // signers have independent Ed25519 keys and never inherit this key.
        checked_key_pair(
            admin_public,
            admin_private,
            Algorithm::MlDsa,
            "generated maintenance account",
        )?;
        let auth = toml_table(&table, &["basic_auth"])?;
        if auth.len() != 2 || !auth.contains_key("web_login") || !auth.contains_key("password") {
            return Err(eyre!("generated basic auth shape differs"));
        }
        toml_text(auth, "web_login")?;
        toml_text(auth, "password")?;
        Ok(())
    })();
    if let Err(error) = result {
        crate::soracloud::zeroize_taira_toml_table(&mut table);
        return Err(error);
    }
    Ok(table)
}

fn render_client(
    base: &toml::Table,
    network: &NetworkId,
    origin: &str,
    public: &PublicKey,
    private: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    let tx = toml_table(base, &["transaction"])?;
    let mut root = toml::Table::new();
    root.insert("chain".into(), toml::Value::String(CHAIN_ID.into()));
    root.insert(
        "network_id".into(),
        toml::Value::String(network.to_string()),
    );
    root.insert("torii_url".into(), toml::Value::String(origin.into()));
    root.insert(
        "http_transport_policy".into(),
        toml::Value::String(HttpTransportPolicy::Ordinary.as_str().into()),
    );
    let mut transaction = toml::Table::new();
    for field in ["time_to_live_ms", "status_timeout_ms", "nonce"] {
        transaction.insert(
            field.into(),
            tx.get(field)
                .ok_or_else(|| eyre!("generated transaction field absent"))?
                .clone(),
        );
    }
    root.insert("transaction".into(), toml::Value::Table(transaction));
    let mut account = toml::Table::new();
    account.insert(
        "chain_discriminant".into(),
        toml::Value::Integer(i64::from(CHAIN_DISCRIMINANT)),
    );
    account.insert("public_key".into(), toml::Value::String(public.to_string()));
    account.insert(
        "private_key".into(),
        toml::Value::String(private.to_owned()),
    );
    root.insert("account".into(), toml::Value::Table(account));
    if let Some(auth) = base.get("basic_auth") {
        root.insert("basic_auth".into(), auth.clone());
    }
    let rendered =
        toml::to_string(&root).map_err(|_| eyre!("cannot render private runtime client config"));
    crate::soracloud::zeroize_taira_toml_table(&mut root);
    let rendered = Zeroizing::new(rendered?);
    if rendered.len() as u64 > MAX_CLIENT_INPUT_BYTES {
        return Err(eyre!("runtime client config exceeds its byte bound"));
    }
    Ok(Zeroizing::new(rendered.as_bytes().to_vec()))
}

fn canonical_account(text: &str, public: &PublicKey, label: &str) -> Result<()> {
    let account =
        AccountId::parse_encoded(text).map_err(|_| eyre!("{label} account is not canonical"))?;
    if account.to_string() != text || account != AccountId::new(public.clone()) {
        return Err(eyre!("{label} account differs from its signer"));
    }
    Ok(())
}

/// `faucet_public_key` is the generated operator key, which the localnet uses as the faucet
/// authority; the returned policy carries it only after `validate_faucet_policy` binds it to the
/// configured faucet authority.
fn peer_config(
    config: &[u8],
    row: &ValidatorSlot,
    index: usize,
    staging: Option<&StagedRuntimeLayout>,
    faucet_public_key: &str,
) -> Result<(PublicKey, FaucetPolicyV1)> {
    let text = std::str::from_utf8(config)
        .map_err(|_| eyre!("generated validator config is not UTF-8"))?;
    let mut table: toml::Table =
        toml::from_str(text).map_err(|_| eyre!("generated validator config is not TOML"))?;
    let result = (|| {
        if toml_text(&table, "chain")? != CHAIN_ID
            || table
                .get("chain_discriminant")
                .and_then(toml::Value::as_integer)
                != Some(i64::from(CHAIN_DISCRIMINANT))
        {
            return Err(eyre!("generated validator chain context differs"));
        }
        let peer_public: PublicKey = toml_text(&table, "public_key")?
            .parse()
            .map_err(|_| eyre!("generated peer public key is invalid"))?;
        if PeerId::from(peer_public) != row.peer_id {
            return Err(eyre!("generated peer identity differs from signed genesis"));
        }
        let signer = toml_table(&table, &["soracloud_runtime", "submission", "signer"])?;
        let hex = toml_text(signer, "public_key_hex")?;
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(eyre!("generated runtime signer hex is invalid"));
        }
        let public: PublicKey = format!("ed0120{}", hex.to_ascii_uppercase())
            .parse()
            .map_err(|_| eyre!("generated runtime signer public key is invalid"))?;
        canonical_account(
            toml_text(signer, "authority")?,
            &public,
            "generated validator",
        )?;
        if row.validator != AccountId::new(public.clone()) {
            return Err(eyre!(
                "generated runtime signer differs from signed genesis"
            ));
        }
        let faucet = toml_table(&table, &["torii", "faucet"])?;
        if faucet.get("enabled").and_then(toml::Value::as_bool) != Some(true) {
            return Err(eyre!("generated validator faucet is disabled"));
        }
        let amount_text = toml_text(faucet, "amount")?;
        if amount_text.is_empty() || !amount_text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(eyre!("generated faucet amount is not a positive integer"));
        }
        let policy = FaucetPolicyV1 {
            authority: toml_text(faucet, "authority")?.to_owned(),
            authority_public_key: faucet_public_key.to_owned(),
            asset_definition_id: toml_text(faucet, "asset_definition_id")?.to_owned(),
            amount: amount_text
                .parse()
                .map_err(|_| eyre!("generated faucet amount is invalid"))?,
        };
        validate_faucet_policy(&policy)?;
        if policy.authority == row.validator.to_string() {
            return Err(eyre!("faucet authority must differ from validator signer"));
        }
        let expected_port = if let Some(layout) = staging {
            validate_staged_config_ports(&table, index, layout)?;
            layout.api_port(index)?
        } else {
            8080_u16 + u16::try_from(index)?
        };
        let address = toml_table(&table, &["torii"])?;
        let address: iroha_primitives::addr::SocketAddr =
            json::from_slice(&json::to_vec(toml_text(address, "address")?)?)
                .map_err(|_| eyre!("generated validator Torii binding is not canonical"))?;
        if address != iroha_primitives::addr::SocketAddr::from(([127, 0, 0, 1], expected_port)) {
            return Err(eyre!("generated validator Torii binding differs from slot"));
        }
        Ok((public, policy))
    })();
    crate::soracloud::zeroize_taira_toml_table(&mut table);
    result
}

fn json_line<T: JsonSerialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = json::to_vec(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(unix)]
fn existing_matches(path: &Path, files: &[(&str, Zeroizing<Vec<u8>>)]) -> Result<()> {
    validate_owner_private_dir(path, "published runtime client directory")?;
    let actual = fs::read_dir(path)?
        .map(|entry| {
            entry?
                .file_name()
                .into_string()
                .map_err(|_| eyre!("published runtime client name is not UTF-8"))
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let expected = files
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect::<BTreeSet<_>>();
    if actual != expected {
        return Err(eyre!(
            "published runtime client set is incomplete or foreign"
        ));
    }
    for (name, bytes) in files {
        let file_path = path.join(name);
        let (file, snapshot) = open_pinned_regular(&file_path, "published runtime client")?;
        if snapshot.uid != rustix::process::geteuid().as_raw()
            || snapshot.mode & 0o7777 != 0o600
            || snapshot.nlink != 1
            || snapshot.len != bytes.len() as u64
            || read_pinned_bytes(
                &file_path,
                "published runtime client",
                file,
                &snapshot,
                MAX_CLIENT_INPUT_BYTES,
            )?
            .as_slice()
                != bytes.as_slice()
        {
            return Err(eyre!(
                "published runtime client differs from the exact generated bundle"
            ));
        }
    }
    Ok(())
}

/// Stage the complete private bundle and publish it without replacing another run.
#[cfg(unix)]
pub(super) fn prepare(args: &PrepareRuntimeClients, output: &mut impl Write) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let _guard = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
    let staging = args.staging.layout()?;
    let staging_root = staging
        .as_ref()
        .map(StagedRuntimeLayout::hold_root)
        .transpose()?;
    for (path, label) in [
        (&args.localnet_dir, "generated network directory"),
        (&args.public_inputs_dir, "native public input directory"),
        (&args.canary_key_dir, "canary key directory"),
        (&args.output_dir, "runtime client output directory"),
    ] {
        runtime_path(path, label)?;
        if let Some(layout) = &staging {
            layout.validate_path(path, label)?;
        }
    }
    if staging.is_some() {
        validate_separate_directories(&[
            &args.localnet_dir,
            &args.public_inputs_dir,
            &args.canary_key_dir,
            &args.output_dir,
        ])?;
    }
    let runtime_dir = args.localnet_dir.join("runtime");
    let signer_dir = runtime_dir.join("taira-runtime-signers");
    for (path, label) in [
        (&args.localnet_dir, "generated network directory"),
        (&args.public_inputs_dir, "native public input directory"),
        (&args.canary_key_dir, "canary key directory"),
        (&runtime_dir, "generated runtime directory"),
        (&signer_dir, "generated runtime signer directory"),
    ] {
        validate_owner_private_dir(path, label)?;
    }
    let parent = args
        .output_dir
        .parent()
        .ok_or_else(|| eyre!("runtime client output has no parent"))?;
    validate_owner_private_dir(parent, "runtime client output parent")?;
    let (public, genesis) = public_inputs::load_with_genesis(&args.public_inputs_dir)?;
    let slots = validator_slots(&genesis)?;
    let network_path = args.localnet_dir.join("genesis.expected_hash");
    let network_line = private_bytes(&network_path, MAX_KEY_BYTES, "generated genesis identity")?;
    if network_line.as_slice() != format!("{}\n", public.network_id).as_bytes()
        || public.genesis_hash != Hash::from(public.network_id.into_genesis_hash()).to_string()
    {
        return Err(eyre!(
            "generated and native public genesis identities differ"
        ));
    }
    let base_bytes = private_bytes(
        &args.localnet_dir.join("client.toml"),
        MAX_CLIENT_INPUT_BYTES,
        "generated base client",
    )?;
    let mut base = parse_base(&base_bytes, staging.as_ref())?;
    let result = (|| {
        let admin = toml_text(toml_table(&base, &["account"])?, "public_key")?;
        let canary_public_text = parse_private_text(
            &private_bytes(
                &args.canary_key_dir.join("public.key"),
                MAX_KEY_BYTES,
                "canary public key",
            )?,
            "canary public key",
        )?;
        let canary_private = parse_private_text(
            &private_bytes(
                &args.canary_key_dir.join("private.key"),
                MAX_KEY_BYTES,
                "canary private key",
            )?,
            "canary private key",
        )?;
        let canary_public = checked_key_pair(
            &canary_public_text,
            &canary_private,
            Algorithm::Ed25519,
            "canary",
        )?;
        if canary_public != public.canary_public_key || canary_public.to_string() == admin {
            return Err(eyre!(
                "canary identity differs from native public inputs or maintenance admin"
            ));
        }
        let canary_origin = staging
            .as_ref()
            .map(|layout| layout.local_origin(0))
            .transpose()?
            .unwrap_or_else(|| format!("{PUBLIC_ROOT}/"));
        let mut files: Vec<(&'static str, Zeroizing<Vec<u8>>)> = vec![(
            "runtime-client.toml",
            render_client(
                &base,
                &public.network_id,
                &canary_origin,
                &canary_public,
                &canary_private,
            )?,
        )];
        let mut clients = Vec::with_capacity(4);
        let mut faucet: Option<FaucetPolicyV1> = None;
        let mut accounts = BTreeSet::new();
        let mut peers = BTreeSet::new();
        for (index, row) in slots.iter().enumerate() {
            let path = args.localnet_dir.join(format!("peer{index}.toml"));
            let config =
                private_bytes(&path, MAX_CLIENT_INPUT_BYTES, "generated validator config")?;
            let (signer_public, policy) =
                peer_config(&config, row, index, staging.as_ref(), admin)?;
            let private = parse_private_text(
                &private_bytes(
                    &args.localnet_dir.join(format!(
                        "runtime/taira-runtime-signers/peer{index}.private_key"
                    )),
                    MAX_KEY_BYTES,
                    "validator runtime signer key",
                )?,
                "validator runtime signer key",
            )?;
            checked_key_pair(
                &signer_public.to_string(),
                &private,
                Algorithm::Ed25519,
                "validator runtime signer",
            )?;
            if signer_public == canary_public
                || signer_public.to_string() == admin
                || !accounts.insert(row.validator.to_string())
                || !peers.insert(row.peer_id.clone())
            {
                return Err(eyre!(
                    "generated validator signer identities are not four distinct peers"
                ));
            }
            if faucet.as_ref().is_some_and(|prior| prior != &policy) {
                return Err(eyre!("generated validator faucet policies differ"));
            }
            faucet = Some(policy);
            let probe_origin = staging
                .as_ref()
                .map(|layout| layout.local_origin(index))
                .transpose()?
                .unwrap_or_else(|| format!("http://127.0.0.1:{}/", 8080 + index));
            let origin = if staging.is_some() {
                probe_origin.clone()
            } else {
                format!("https://{}.sora.org/", VALIDATOR_SLUGS[index])
            };
            files.push((
                [
                    "validator-client-1.toml",
                    "validator-client-2.toml",
                    "validator-client-3.toml",
                    "validator-client-4.toml",
                ][index],
                render_client(&base, &public.network_id, &origin, &signer_public, &private)?,
            ));
            clients.push(ValidatorClientV1 {
                slug: VALIDATOR_SLUGS[index].into(),
                torii_origin: origin,
                probe_origin,
                account_id: row.validator.to_string(),
                peer_id: row.peer_id.to_string(),
            });
        }
        let faucet = faucet.ok_or_else(|| eyre!("generated faucet policy is absent"))?;
        if accounts.contains(&faucet.authority) || accounts.len() != 4 || peers.len() != 4 {
            return Err(eyre!("generated validator and faucet identities overlap"));
        }
        files.push((
            "validator-clients.json",
            Zeroizing::new(json_line(&clients)?),
        ));
        files.push(("faucet-policy.json", Zeroizing::new(json_line(&faucet)?)));
        for (_, bytes) in &files {
            if bytes.is_empty() || bytes.len() as u64 > MAX_CLIENT_INPUT_BYTES {
                return Err(eyre!("runtime client output exceeds its byte bound"));
            }
        }
        if let Some(root) = &staging_root {
            root.check()?;
        }
        if args.output_dir.try_exists()? {
            existing_matches(&args.output_dir, &files)?;
        } else {
            let temporary = tempfile::Builder::new()
                .prefix(".runtime-clients-")
                .tempdir_in(parent)?;
            fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700))?;
            validate_owner_private_dir(temporary.path(), "runtime client staging directory")?;
            for (name, bytes) in &files {
                inputs::write_new_private(&temporary.path().join(name), bytes)?;
            }
            File::open(temporary.path())?.sync_all()?;
            validate_owner_private_dir(parent, "runtime client output parent")?;
            if let Some(root) = &staging_root {
                root.check()?;
            }
            match rustix::fs::renameat_with(
                rustix::fs::CWD,
                temporary.path(),
                rustix::fs::CWD,
                &args.output_dir,
                rustix::fs::RenameFlags::NOREPLACE,
            ) {
                Ok(()) => {}
                Err(rustix::io::Errno::EXIST) => existing_matches(&args.output_dir, &files)?,
                Err(error) => {
                    return Err(error)
                        .wrap_err("publish fresh runtime client bundle without replacement");
                }
            }
        }
        File::open(parent)?.sync_all()?;
        existing_matches(&args.output_dir, &files)?;
        if let Some(root) = &staging_root {
            root.check()?;
        }
        let receipt = ClientBundleReceipt {
            schema: "iroha.taira.public-reset.runtime-clients.v1".into(),
            output_dir: args
                .output_dir
                .to_str()
                .ok_or_else(|| eyre!("runtime output path is not UTF-8"))?
                .into(),
            validator_clients: 4,
            genesis_hash: public.genesis_hash,
            staging: staging.as_ref().map(|layout| StagedClientSelection {
                runtime_root: layout
                    .root()
                    .to_str()
                    .expect("validated UTF-8 staging root")
                    .into(),
                api_base_port: layout.api_base_port,
                p2p_base_port: layout.p2p_base_port,
            }),
        };
        writeln!(output, "{}", json::to_json(&receipt)?)?;
        Ok(())
    })();
    crate::soracloud::zeroize_taira_toml_table(&mut base);
    result
}

/// Guest-only producer requires Unix private-file custody.
#[cfg(not(unix))]
pub(super) fn prepare(_args: &PrepareRuntimeClients, _output: &mut impl Write) -> Result<()> {
    Err(eyre!(
        "runtime client preparation requires Unix private-file custody"
    ))
}

/// Exercise reset signer admission on the independently generated network used for node join.
#[cfg(test)]
pub(crate) fn check_generated_validator_slots(
    dir: &Path,
    network_id: NetworkId,
    api_base_port: u16,
    p2p_base_port: u16,
) -> Result<()> {
    let _guard = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
    let genesis = iroha_genesis::validate_prepared_genesis_bundle(
        &fs::read(dir.join("genesis.signed.nrt"))?,
        &json::from_slice(&fs::read(dir.join("genesis.json"))?)?,
        &fs::read_to_string(dir.join("genesis.public_key"))?
            .trim()
            .parse()?,
        network_id.into_genesis_hash(),
    )?;
    let layout = StagedRuntimeLayout {
        root: dir.parent().expect("generated localnet root").to_owned(),
        api_base_port,
        p2p_base_port,
    };
    let base = iroha_fs::read_private(dir.join("client.toml"), 1024 * 1024)?;
    let mut account = parse_base(&base, Some(&layout))?;
    let admin = toml_text(toml_table(&account, &["account"])?, "public_key")?.to_owned();
    crate::soracloud::zeroize_taira_toml_table(&mut account);
    for (index, slot) in validator_slots(&genesis)?.iter().enumerate() {
        let config = iroha_fs::read_private(dir.join(format!("peer{index}.toml")), 1024 * 1024)?;
        let (signer, _) = peer_config(&config, slot, index, Some(&layout), &admin)?;
        let bytes = iroha_fs::read_private(
            dir.join(format!(
                "runtime/taira-runtime-signers/peer{index}.private_key"
            )),
            128,
        )?;
        let private = parse_private_text(&bytes, "validator runtime signer key")?;
        checked_key_pair(
            &signer.to_string(),
            &private,
            Algorithm::Ed25519,
            "validator runtime signer",
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_requires_the_complete_native_input_bundle() {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        struct Command {
            #[command(flatten)]
            clients: PrepareRuntimeClients,
        }
        let arguments = [
            "iroha",
            "--localnet-dir",
            "/private/runtime/taira-public-reset/run/network",
            "--public-inputs-dir",
            "/private/runtime/taira-public-reset/run/public-inputs",
            "--canary-key-dir",
            "/private/runtime/taira-public-reset/run/canary-key",
            "--output-dir",
            "/private/runtime/taira-public-reset/run/clients",
        ];
        let parsed = Command::try_parse_from(arguments).unwrap();
        assert_eq!(parsed.clients.output_dir, PathBuf::from(arguments[8]));
        assert!(Command::try_parse_from(arguments[..7].iter().copied()).is_err());
    }

    #[test]
    fn runtime_paths_are_normalized_and_beneath_private_root() {
        assert!(
            runtime_path(
                Path::new("/private/runtime/taira-public-reset/run/clients"),
                "output"
            )
            .is_ok()
        );
        for path in [
            "/private/runtime/taira-public-reset",
            "/private/runtime/taira-public-reset-foreign/run",
            "/private/runtime/taira-public-reset/run/../clients",
            "relative/clients",
        ] {
            assert!(runtime_path(Path::new(path), "output").is_err(), "{path}");
        }
    }

    #[test]
    fn signed_registrations_require_one_activation_per_pair_and_preserve_generator_order() {
        use iroha_data_model::{
            asset::AssetId,
            isi::{ActivatePublicLaneValidator, InstructionBox, RegisterPublicLaneValidator},
            nexus::PublicLaneMonetaryPlanV1,
            parameter::system::SumeragiNposParameters,
        };
        use iroha_model_base::metadata::Metadata;

        let key = crate::deployment_genesis_fixture::key;
        let account = |seed| AccountId::new(key(seed, Algorithm::Ed25519).public_key().clone());
        let peer = |seed| PeerId::from(key(seed, Algorithm::BlsNormal).public_key().clone());
        let roster = (1..=4).map(peer).collect::<BTreeSet<_>>();
        let register = |lane, seed, id| {
            let asset = SumeragiNposParameters::default().xor_asset_definition_id;
            InstructionBox::from(RegisterPublicLaneValidator::new(
                lane,
                account(seed),
                peer(id),
                account(seed),
                Quantity::from(1_u64),
                Metadata::default(),
                PublicLaneMonetaryPlanV1::genesis_registration(
                    AssetId::of(asset.clone(), account(seed)),
                    AssetId::of(asset, account(99)),
                    Quantity::from(1_u64),
                ),
            ))
        };
        let activate = |lane, seed| {
            InstructionBox::from(ActivatePublicLaneValidator::new(lane, account(seed)))
        };
        let global = LaneId::SINGLE;
        let public = LaneId::new(3);
        let mut lanes = ValidatorLanes::default();
        assert!(lanes.apply(&activate(global, 1), &roster).is_err());
        assert!(lanes.apply(&register(global, 1, 5), &roster).is_err());
        assert!(
            lanes
                .apply(&register(LaneId::new(1), 1, 1), &roster)
                .is_err()
        );
        lanes.apply(&register(global, 1, 1), &roster).unwrap();
        assert!(lanes.apply(&register(global, 1, 2), &roster).is_err());
        assert!(lanes.apply(&register(global, 2, 1), &roster).is_err());
        lanes.apply(&activate(global, 1), &roster).unwrap();
        assert!(lanes.apply(&activate(global, 1), &roster).is_err());
        assert!(lanes.slots().is_err());

        let assemble = |swap: bool, omit: bool| {
            let mut lanes = ValidatorLanes::default();
            for (lane, order) in [(global, [4, 3, 1, 2]), (public, [1, 2, 3, 4])] {
                for seed in order {
                    let id = if lane == public && swap && seed <= 2 {
                        3 - seed
                    } else {
                        seed
                    };
                    lanes.apply(&register(lane, seed, id), &roster).unwrap();
                    if !omit || lane == global || seed != 4 {
                        lanes.apply(&activate(lane, seed), &roster).unwrap();
                    }
                }
            }
            lanes.slots()
        };
        let slots = assemble(false, false).unwrap();
        assert_eq!(slots.len(), 4);
        for (slot, seed) in slots.iter().zip([4, 3, 1, 2]) {
            assert_eq!(slot.validator, account(seed));
            assert_eq!(slot.peer_id, peer(seed));
        }
        assert!(assemble(true, false).is_err());
        assert!(assemble(false, true).is_err());
    }

    #[test]
    fn peer_parser_binds_genesis_signer_socket_and_faucet() {
        let _guard = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
        let peer = KeyPair::from_seed(b"peer-fixture".to_vec(), Algorithm::BlsNormal);
        let signer = KeyPair::from_seed(b"runtime-signer-fixture".to_vec(), Algorithm::Ed25519);
        let faucet = KeyPair::from_seed(b"faucet-fixture".to_vec(), Algorithm::MlDsa);
        let (_, bytes) = signer.public_key().try_to_bytes().unwrap();
        let account = AccountId::new(signer.public_key().clone()).to_string();
        let row = ValidatorSlot {
            validator: AccountId::new(signer.public_key().clone()),
            peer_id: PeerId::from(peer.public_key().clone()),
        };
        let address = json::to_json(&iroha_primitives::addr::SocketAddr::from((
            [127, 0, 0, 1],
            8080,
        )))
        .unwrap();
        let config = format!(
            "chain = {CHAIN_ID:?}\nchain_discriminant = 369\npublic_key = {:?}\n[soracloud_runtime.submission.signer]\npublic_key_hex = {:?}\nauthority = {account:?}\n[torii]\naddress = {address}\n[torii.faucet]\nenabled = true\nauthority = {:?}\nasset_definition_id = {:?}\namount = \"100\"\n",
            peer.public_key().to_string(),
            hex::encode(bytes),
            AccountId::new(faucet.public_key().clone()).to_string(),
            crate::taira::DEFAULT_GAS_ASSET_ID,
        );
        let faucet_key = faucet.public_key().to_string();
        let (actual_signer, policy) =
            peer_config(config.as_bytes(), &row, 0, None, &faucet_key).unwrap();
        assert_eq!(actual_signer, *signer.public_key());
        assert_eq!(policy.amount, Quantity::from(100_u32));
        assert_eq!(policy.authority_public_key, faucet_key);
        // A key that does not bind the configured faucet authority is refused.
        assert!(
            peer_config(
                config.as_bytes(),
                &row,
                0,
                None,
                &signer.public_key().to_string()
            )
            .is_err()
        );
        let wrong_address = json::to_json(&iroha_primitives::addr::SocketAddr::from((
            [127, 0, 0, 1],
            8081,
        )))
        .unwrap();
        let wrong_port = config.replace(&address, &wrong_address);
        assert!(peer_config(wrong_port.as_bytes(), &row, 0, None, &faucet_key).is_err());
        let wrong_peer = ValidatorSlot {
            validator: row.validator.clone(),
            peer_id: PeerId::from(faucet.public_key().clone()),
        };
        assert!(peer_config(config.as_bytes(), &wrong_peer, 0, None, &faucet_key).is_err());
        let wrong_account = ValidatorSlot {
            validator: AccountId::new(faucet.public_key().clone()),
            peer_id: row.peer_id.clone(),
        };
        assert!(peer_config(config.as_bytes(), &wrong_account, 0, None, &faucet_key).is_err());
        let layout = staged_selection(28080, 21337).layout().unwrap().unwrap();
        let staging_address =
            iroha_primitives::addr::SocketAddr::from(([127, 0, 0, 1], 28080)).to_literal();
        let p2p_address =
            iroha_primitives::addr::SocketAddr::from(([127, 0, 0, 1], 21337)).to_literal();
        let staging_config = format!(
            "{}\n[network]\naddress = {p2p_address:?}\npublic_address = {p2p_address:?}\n",
            config.replace(&address, &format!("{staging_address:?}"))
        );
        let (staged_signer, staged_policy) = peer_config(
            staging_config.as_bytes(),
            &row,
            0,
            Some(&layout),
            &faucet_key,
        )
        .unwrap();
        assert_eq!(staged_signer, actual_signer);
        assert_eq!(staged_policy, policy);
        assert!(peer_config(config.as_bytes(), &row, 0, Some(&layout), &faucet_key).is_err());
        assert!(
            peer_config(
                staging_config.as_bytes(),
                &row,
                1,
                Some(&layout),
                &faucet_key
            )
            .is_err()
        );
    }

    #[test]
    fn rendered_clients_bind_exact_identity_and_hide_input_secret_on_error() {
        let admin = KeyPair::from_seed(b"generated-maintenance".to_vec(), Algorithm::MlDsa);
        let kp = KeyPair::from_seed(b"runtime-client-fixture".to_vec(), Algorithm::Ed25519);
        let runtime_private = ExposedPrivateKey(kp.private_key().clone()).to_string();
        let admin_private = ExposedPrivateKey(admin.private_key().clone()).to_string();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"runtime-client-test"),
        ));
        let base = format!(
            r#"chain = {CHAIN_ID:?}
network_id_file = "genesis.expected_hash"
torii_url = "http://127.0.0.1:8080/"
http_transport_policy = "ordinary"
[transaction]
time_to_live_ms = 600000
status_timeout_ms = 300000
nonce = false
[account]
chain_discriminant = 369
public_key = {:?}
private_key = "fixture-secret-invalid"
[basic_auth]
web_login = "fixture-user"
password = "fixture-password"
"#,
            admin.public_key().to_string(),
        );
        let error = parse_base(base.as_bytes(), None).unwrap_err();
        assert!(!format!("{error:#}").contains("fixture-secret"));
        let valid = base.replace("fixture-secret-invalid", &admin_private);
        let mut parsed = parse_base(valid.as_bytes(), None).unwrap();
        for foreign in [
            valid.replace(
                "network_id_file = \"genesis.expected_hash\"",
                &format!("network_id = {:?}", network.to_string()),
            ),
            valid.replace("genesis.expected_hash", "../foreign.expected_hash"),
            valid.replace("http_transport_policy = \"ordinary\"\n", ""),
            valid.replace("ordinary", "direct_loopback"),
            valid.replace(&admin_private, &runtime_private).replace(
                &admin.public_key().to_string(),
                &kp.public_key().to_string(),
            ),
        ] {
            assert!(parse_base(foreign.as_bytes(), None).is_err());
        }
        let layout = staged_selection(28080, 21337).layout().unwrap().unwrap();
        assert!(parse_base(valid.as_bytes(), Some(&layout)).is_err());
        let staging_client = valid.replace("http://127.0.0.1:8080/", "http://127.0.0.1:28080/");
        let mut staged_base = parse_base(staging_client.as_bytes(), Some(&layout)).unwrap();
        assert!(parse_base(staging_client.as_bytes(), None).is_err());
        let private_client = render_client(
            &staged_base,
            &network,
            &layout.local_origin(0).unwrap(),
            kp.public_key(),
            "fixture-secret-marker",
        )
        .unwrap();
        let mut private_client: toml::Table =
            toml::from_str(std::str::from_utf8(&private_client).unwrap()).unwrap();
        assert_eq!(
            private_client["torii_url"].as_str(),
            Some("http://127.0.0.1:28080/")
        );
        assert_eq!(
            private_client["network_id"].as_str(),
            Some(network.to_string().as_str())
        );
        assert_eq!(
            private_client["http_transport_policy"].as_str(),
            Some("ordinary")
        );
        crate::soracloud::zeroize_taira_toml_table(&mut private_client);
        crate::soracloud::zeroize_taira_toml_table(&mut staged_base);
        let canary_origin = format!("{PUBLIC_ROOT}/");
        let output = render_client(
            &parsed,
            &network,
            &canary_origin,
            kp.public_key(),
            &runtime_private,
        )
        .unwrap();
        let rendered: toml::Table = toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
        let network_text = network.to_string();
        assert_eq!(
            rendered.get("network_id").and_then(toml::Value::as_str),
            Some(network_text.as_str())
        );
        assert_eq!(
            rendered.get("torii_url").and_then(toml::Value::as_str),
            Some(canary_origin.as_str())
        );
        assert_eq!(rendered["http_transport_policy"].as_str(), Some("ordinary"));
        let (loaded, _) = iroha::config::Config::load_bytes_with_musubi_publication(
            "runtime-client.toml",
            &output,
        )
        .unwrap();
        assert_eq!(loaded.http_transport_policy, HttpTransportPolicy::Ordinary);
        assert_eq!(loaded.key_pair.public_key(), kp.public_key());
        assert_eq!(loaded.network_id, network);
        assert!(!rendered.contains_key("network_id_file"));
        crate::soracloud::zeroize_taira_toml_table(&mut parsed);
    }

    #[test]
    fn runtime_keys_require_the_exact_algorithm_and_matching_private_key() {
        for (expected, wrong) in [
            (Algorithm::Ed25519, Algorithm::MlDsa),
            (Algorithm::MlDsa, Algorithm::Ed25519),
        ] {
            let pair = KeyPair::from_seed(b"matching".to_vec(), expected);
            let other = KeyPair::from_seed(b"different".to_vec(), expected);
            let public = pair.public_key().to_string();
            let private = ExposedPrivateKey(pair.private_key().clone()).to_string();
            let different = ExposedPrivateKey(other.private_key().clone()).to_string();
            assert!(checked_key_pair(&public, &private, expected, "fixture").is_ok());
            assert!(checked_key_pair(&public, &private, wrong, "fixture").is_err());
            assert!(checked_key_pair(&public, &different, expected, "fixture").is_err());
        }
    }

    fn staged_selection(api: u16, p2p: u16) -> StagedRuntimeArgs {
        StagedRuntimeArgs {
            staging_root: Some(PathBuf::from(
                "/private/runtime/taira-public-reset/private-candidate",
            )),
            staging_api_base_port: Some(api),
            staging_p2p_base_port: Some(p2p),
        }
    }

    #[test]
    fn staging_requires_complete_independent_selection_and_disjoint_four_peer_ports() {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        struct Command {
            #[command(flatten)]
            staging: StagedRuntimeArgs,
        }
        assert!(
            Command::try_parse_from(["iroha"])
                .unwrap()
                .staging
                .layout()
                .unwrap()
                .is_none()
        );
        let arguments = [
            "iroha",
            "--staging-root",
            "/private/runtime/taira-public-reset/private-candidate",
            "--staging-api-base-port",
            "28080",
            "--staging-p2p-base-port",
            "21337",
        ];
        let selected = Command::try_parse_from(arguments)
            .unwrap()
            .staging
            .layout()
            .unwrap()
            .unwrap();
        for index in 0..4 {
            assert_eq!(
                selected.api_port(index).unwrap(),
                28080 + u16::try_from(index).expect("fixture value fits u16")
            );
            assert_eq!(
                selected.p2p_port(index).unwrap(),
                21337 + u16::try_from(index).expect("fixture value fits u16")
            );
            assert_eq!(
                selected.local_origin(index).unwrap(),
                format!("http://127.0.0.1:{}/", 28080 + index)
            );
        }
        assert!(selected.api_port(4).is_err());
        assert!(selected.p2p_port(4).is_err());
        for range in [1..3, 3..5, 5..7] {
            let mut missing = arguments.to_vec();
            missing.drain(range);
            assert!(Command::try_parse_from(missing).is_err());
        }
        for (api, p2p) in [
            (0, 21337),
            (65533, 21337),
            (28080, 65535),
            (28080, 28082),
            (8079, 21337),
            (28080, 1335),
            (8086, 21337),
            (28080, 8080),
        ] {
            assert!(staged_selection(api, p2p).layout().is_err(), "{api}/{p2p}");
        }
        let mut incomplete = staged_selection(28080, 21337);
        incomplete.staging_p2p_base_port = None;
        assert!(incomplete.layout().is_err());
    }

    #[test]
    fn staging_paths_reject_other_candidates_serving_storage_and_input_output_overlap() {
        let selected = staged_selection(28080, 21337).layout().unwrap().unwrap();
        let network = selected.root().join("network");
        let clients = selected.root().join("clients");
        selected.validate_path(&network, "network").unwrap();
        validate_separate_directories(&[&network, &clients]).unwrap();
        for other in [
            selected.root().to_path_buf(),
            PathBuf::from("/var/lib/taira/taira-validator-1"),
            PathBuf::from("/private/runtime/taira-public-reset/other-candidate/clients"),
            selected.root().join("network/../clients"),
            PathBuf::from("/private/runtime/taira-public-reset/private-candidate//clients"),
        ] {
            assert!(
                selected.validate_path(&other, "selected input").is_err(),
                "{}",
                other.display()
            );
        }
        assert!(validate_separate_directories(&[&network, &network]).is_err());
        assert!(validate_separate_directories(&[&network, &network.join("clients")]).is_err());
        for root in [
            "/private/runtime/taira-public-reset/private-candidate/nested",
            "/private/runtime/taira-public-reset-foreign/candidate",
            "/private/runtime/taira-public-reset//candidate",
            "/private/runtime/taira-public-reset/candidate/",
        ] {
            let mut selection = staged_selection(28080, 21337);
            selection.staging_root = Some(root.into());
            assert!(selection.layout().is_err(), "{root}");
        }
        assert!(selected.validator_state_root("taira-validator-5").is_err());
        for role in VALIDATOR_SLUGS {
            assert_eq!(
                selected.validator_state_root(role).unwrap(),
                selected.root().join("validators").join(role)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn staging_root_custody_rejects_directory_and_symlink_substitution() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let temporary = tempfile::Builder::new()
            .prefix("staged-root-custody-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let root = temporary.path().join("candidate");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let held = StagedRuntimeRoot::open(&root).unwrap();
        fs::create_dir(root.join("clients")).unwrap();
        held.check().unwrap();
        let retained = temporary.path().join("retained");
        fs::rename(&root, &retained).unwrap();
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(held.check().is_err());
        fs::remove_dir(&root).unwrap();
        symlink(&retained, &root).unwrap();
        assert!(held.check().is_err());
        assert!(StagedRuntimeRoot::open(&root).is_err());
        fs::remove_file(&root).unwrap();
        fs::rename(&retained, &root).unwrap();
        held.check().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(held.check().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn published_client_bundle_replays_only_exact_private_complete_files() {
        use std::os::unix::fs::PermissionsExt as _;

        let cwd = std::env::current_dir().unwrap();
        let root = tempfile::Builder::new()
            .prefix("runtime-client-replay-test-")
            .tempdir_in(cwd)
            .unwrap();
        let output = root.path().join("clients");
        fs::create_dir(&output).unwrap();
        fs::set_permissions(&output, fs::Permissions::from_mode(0o700)).unwrap();
        let files = [
            (
                "runtime-client.toml",
                Zeroizing::new(b"private client\n".to_vec()),
            ),
            (
                "validator-clients.json",
                Zeroizing::new(b"public census\n".to_vec()),
            ),
        ];
        for (name, bytes) in &files {
            inputs::write_new_private(&output.join(name), bytes).unwrap();
        }
        existing_matches(&output, &files).unwrap();
        fs::write(output.join(files[0].0), b"changed client\n").unwrap();
        assert!(existing_matches(&output, &files).is_err());
        fs::write(output.join(files[0].0), files[0].1.as_slice()).unwrap();
        fs::remove_file(output.join(files[1].0)).unwrap();
        assert!(existing_matches(&output, &files).is_err());
    }
}
