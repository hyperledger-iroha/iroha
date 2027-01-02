//! One-time private custody and independently authenticated deployment pins.
use super::*;
use iroha_core::runtime::keyed_state::{
    StockFounding, genesis_recipe_with, taira_stock_genesis_recipe,
};
use iroha_data_model::{
    account::AccountId,
    parameter::CustomParameters,
    sumeragi::epoch::BeaconEpochBindingV1,
    sumeragi_finality::authenticated_genesis,
    sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
    sumeragi_finality::pq_beacon_parameter_v1,
    sumeragi_finality::taira_history::TairaOriginV1,
};
use rand::TryRng as _;
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroizing;

#[cfg(test)]
mod handoff_tests;
mod renewal;
pub(super) use renewal::Renewal;

const HOME: &str = "stock-witness";
const ENROLLMENT_LIMIT: usize = 8192;
type Enrollment = (PublicKey, PublicKey);

pub(super) struct Custody {
    pub network: NetworkId,
    pub validator: PublicKey,
    pub key: KeyPair,
    pub output: PrivateDirectory,
    pub records: PrivateDirectory,
}

/// Verify the original fees without silently normalizing any of the four rates.
pub(crate) fn check_taira_fees(path: &Path) -> Result<()> {
    use iroha_data_model::{
        account::address::ChainDiscriminantGuard,
        block::consensus::RootFeePolicy,
        nexus::{check_stock_race_tariff, max_race_fee, max_replay_fee, stock_race_tariff},
    };
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(1_048_577)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1_048_576, "oversized custom parameters");
    // Both offline entry points run before client configuration. Decode the
    // original sink, vault and exemption addresses in the Taira namespace.
    let _chain = ChainDiscriminantGuard::enter(iroha_torii_shared::TAIRA_CHAIN_DISCRIMINANT);
    let custom: CustomParameters = norito::json::from_slice(&bytes)?;
    let original = custom
        .get(&RootFeePolicy::parameter_id())
        .ok_or_else(|| eyre!("missing root_fees_v1"))?;
    let policy = RootFeePolicy::from_custom_parameter(original)?;
    ensure!(
        policy.base_fee.is_zero() && policy.per_byte_fee.is_zero(),
        "Taira Cars needs zero base and byte fees"
    );
    ensure!(
        stock_race_tariff(policy.clone())? == policy,
        "unexpected instruction or gas rate"
    );
    check_stock_race_tariff(&policy)?;
    println!(
        "max_replay_fee={} max_ordinary_race_fee={}",
        max_replay_fee(&policy)?,
        max_race_fee(&policy)?
    );
    Ok(())
}

fn require_ml(key: &PublicKey) -> Result<()> {
    ensure!(
        key.try_algorithm().ok() == Some(Algorithm::MlDsa),
        "Stock requires ML-DSA-65"
    );
    Ok(())
}

pub(super) fn init(home: &Path, network: NetworkId, validator: PublicKey) -> Result<()> {
    require_ml(&validator)?;
    let owner = OwnerDirectory::open(home)?;
    let mut seed = Zeroizing::new([0_u8; 32]);
    rand::rngs::SysRng
        .try_fill_bytes(seed.as_mut())
        .map_err(|_| eyre!("witness entropy unavailable"))?;
    let identity = norito::encode_canonical(&(network, validator))?;
    let dir = owner.publish_private_child(
        HOME,
        &[("seed.bin", seed.as_ref()), ("identity.norito", &identity)],
    )?;
    dir.revalidate()?;
    export(home)
}

pub(super) fn open(home: &Path) -> Result<Custody> {
    let dir = OwnerDirectory::open(home)?.open_private_child(HOME)?;
    let (network, validator): (NetworkId, PublicKey) =
        decode(&dir.read("identity.norito", ENROLLMENT_LIMIT)?)?;
    require_ml(&validator)?;
    let seed = dir.read("seed.bin", 32)?;
    ensure!(seed.len() == 32, "incomplete witness custody");
    let key = KeyPair::try_from_seed(seed.to_vec(), Algorithm::MlDsa)
        .map_err(|_| eyre!("witness key unavailable"))?;
    ensure!(
        key.public_key() != &validator,
        "witness must be independent"
    );
    let output = match dir.open_child_optional("export")? {
        Some(output) => output,
        None => dir.create_child("export")?,
    };
    let records = match dir.open_child_optional("attestations")? {
        Some(records) => records,
        None => dir.create_child("attestations")?,
    };
    dir.revalidate()?;
    Ok(Custody {
        network,
        validator,
        key,
        output,
        records,
    })
}

pub(super) fn export(home: &Path) -> Result<()> {
    let custody = open(home)?;
    let enrollment =
        norito::encode_canonical(&(custody.validator, custody.key.public_key().clone()))?;
    immutable(&custody.output, "enrollment.norito", &enrollment)
}

#[derive(Args, Clone, Debug)]
pub(crate) struct GenesisPlan {
    /// Add the PQ beacon entry to genesis-custom.json for a new Global ML-DSA NPoS root.
    #[arg(long)]
    pq_beacon: bool,
    /// Plan from the Taira Cars foundation. The Taira generator must include the signed
    /// foundation and runtime notice before this recipe. Requires the full Stock plan.
    #[arg(long, requires_all = [
        "pq_beacon", "stock_heights", "stock_qualifications",
        "stock_retire_height", "stock_retire_qualification"
    ])]
    taira_foundation: bool,
    /// Height proposed for the adoption kernel. Allow time for notice and support.
    #[arg(long)]
    kernel_height: u64,
    /// Later height proposed for the keyed commitment profile.
    #[arg(long)]
    cutover_height: u64,
    /// Independent kernel qualification digest, 64 lowercase hex digits.
    #[arg(long, value_parser = parse_digest)]
    kernel_qualification: [u8; 32],
    /// Distinct cutover qualification digest, 64 lowercase hex digits.
    #[arg(long, value_parser = parse_digest)]
    cutover_qualification: [u8; 32],
    /// Also select the Stock race profile: heights of the lifecycle tables, the start of the
    /// session migration and its cutover, in that order and after the keyed cutover.
    #[arg(long, num_args = 3, value_names = ["LIFECYCLE", "START", "CUTOVER"], requires = "stock_qualifications")]
    stock_heights: Option<Vec<u64>>,
    /// Three distinct qualification digests for lifecycle, start and cutover, 64 lowercase hex digits.
    #[arg(long, num_args = 3, value_parser = parse_digest, value_names = ["LIFECYCLE", "START", "CUTOVER"], requires = "stock_heights")]
    stock_qualifications: Option<Vec<[u8; 32]>>,
    /// Taira only. Retire the drained session table at least two blocks after Stock cutover.
    #[arg(long, requires = "taira_foundation")]
    stock_retire_height: Option<u64>,
    /// Taira only. Distinct session retirement qualification digest, 64 lowercase hex digits.
    #[arg(long, requires = "taira_foundation", value_parser = parse_digest)]
    stock_retire_qualification: Option<[u8; 32]>,
    /// Owner-only destination for genesis-custom.json, parameter.norito and schema.hex.
    #[arg(long)]
    output: PathBuf,
}

impl GenesisPlan {
    /// Taira's installer must never accidentally emit a baseline-only draft.
    pub(crate) fn create_taira(&self) -> Result<()> {
        ensure!(
            self.taira_foundation && self.pq_beacon,
            "taira race-plan requires --taira-foundation --pq-beacon and all six steps"
        );
        self.clone().create()
    }

    pub(super) fn create(self) -> Result<()> {
        let stock = match (self.stock_heights, self.stock_qualifications) {
            (Some(heights), Some(qualifications)) => Some(StockFounding {
                heights: heights
                    .try_into()
                    .map_err(|_| eyre!("expected three Stock heights"))?,
                qualifications: qualifications
                    .try_into()
                    .map_err(|_| eyre!("expected three Stock qualifications"))?,
            }),
            (None, None) => None,
            _ => {
                return Err(eyre!(
                    "give both the Stock heights and their qualifications"
                ));
            }
        };
        let heights = [self.kernel_height, self.cutover_height];
        let qualifications = [self.kernel_qualification, self.cutover_qualification];
        let (parameter, schema) = if self.taira_foundation {
            ensure!(self.pq_beacon, "Taira requires the PQ beacon");
            let stock = stock.ok_or_else(|| eyre!("Taira requires all six Stock steps"))?;
            let (retire_height, retire_qualification) = self
                .stock_retire_height
                .zip(self.stock_retire_qualification)
                .ok_or_else(|| {
                    eyre!("Taira requires a Stock retirement height and qualification")
                })?;
            taira_stock_genesis_recipe(
                heights,
                qualifications,
                stock,
                retire_height,
                retire_qualification,
            )
        } else {
            ensure!(
                self.stock_retire_height.is_none() && self.stock_retire_qualification.is_none(),
                "Stock retirement in genesis requires --taira-foundation"
            );
            genesis_recipe_with(heights, qualifications, stock)
        }
        .map_err(|reason| eyre!("invalid keyed State genesis plan: {reason}"))?;
        let bytes = norito::encode_canonical(&parameter)?;
        let mut custom = CustomParameters::new();
        let _ = custom.try_insert(parameter)?;
        if self.pq_beacon {
            ensure!(
                custom.try_insert(pq_beacon_parameter_v1())?.is_none(),
                "conflicting PQ beacon genesis entry"
            );
        }
        // The manifest decoder checks the payload's exact canonical JSON text.
        // Pretty-printing the nested payload would change those bytes.
        let mut json = norito::json::to_string(&custom)?;
        json.push('\n');
        let schema = hex::encode(schema);
        let line = format!("{schema}\n");
        let files = [
            ("genesis-custom.json", json.as_bytes()),
            ("parameter.norito", bytes.as_slice()),
            ("schema.hex", line.as_bytes()),
        ];
        let output = PrivateDirectory::open_or_create(self.output)?;
        // Refuse a conflicting partial export before adding anything to it.
        // Only the full custom map distinguishes the two beacon profiles.
        // Publish it first so concurrent drafts cannot mix profiles.
        for (name, data) in files {
            if let Some(previous) = output.read_optional(name, data.len())? {
                ensure!(
                    previous.as_slice() == data,
                    "conflicting Stock genesis plan in {name}"
                );
            }
        }
        for (name, data) in files {
            immutable(&output, name, data)?;
        }
        output.sync()?;
        println!(
            "schema={schema} parameter_sha256={} custom_sha256={}",
            hex::encode(Sha256::digest(&bytes)),
            hex::encode(Sha256::digest(json.as_bytes())),
        );
        Ok(())
    }
}

#[derive(Args)]
pub(super) struct Policy {
    #[command(flatten)]
    inputs: PolicyInputs,
    /// Require a Global ML-DSA NPoS genesis with the signed PQ beacon.
    #[arg(long)]
    pq_beacon: bool,
    /// Replay this validator export through the boundary immediately before --first.
    /// Keep the original execution enrollments and supply the elected committee's witnesses.
    #[arg(long, requires = "pq_beacon")]
    handoff_export: Option<PathBuf>,
}

#[derive(Args)]
struct PolicyInputs {
    /// Original signed genesis block, in framed wire format.
    #[arg(long)]
    genesis: PathBuf,
    /// Independently authenticated SHA-256 of the original framed bytes.
    #[arg(long,value_parser=parse_digest)]
    genesis_sha256: [u8; 32],
    #[arg(long)]
    network_id: NetworkId,
    #[arg(long)]
    chain: String,
    #[arg(long)]
    genesis_authority: PublicKey,
    /// One authenticated enrollment per initial execution signer (Taira uses the upgrade roster).
    #[arg(long, required = true)]
    execution: Vec<PathBuf>,
    /// One authenticated Stock witness enrollment per validator for the selected interval.
    #[arg(long, required = true)]
    witness: Vec<PathBuf>,
    /// Independently selected keyed State schema digest in lowercase hex.
    #[arg(long,value_parser=parse_digest)]
    schema: [u8; 32],
    /// Inclusive Stock epoch bounds.
    #[arg(long)]
    first: u64,
    #[arg(long)]
    last: u64,
    /// Private destination for the validator pins and policy.norito.
    #[arg(long)]
    output: PathBuf,
}

#[derive(Args)]
pub(super) struct TairaPolicy {
    #[command(flatten)]
    inputs: PolicyInputs,
    #[command(flatten)]
    migration: TairaMigration,
}

#[derive(Args)]
struct TairaMigration {
    /// Canonical original height-one proof. Its proposal must equal --genesis.
    #[arg(long)]
    genesis_proof: PathBuf,
    /// Independently authenticated taira-encoding.norito from foundation adoption.
    #[arg(long)]
    encoding_boundary: PathBuf,
    /// Original BLS-normal validators from independent genesis pins, in canonical order.
    #[arg(long, required = true)]
    initial_validator: Vec<PublicKey>,
    /// Last BLS voting height H. The enrolled ML-DSA-65 seats start voting at H+1.
    #[arg(long)]
    activation_height: u64,
    /// Independently authenticated native result at H, as 64 lowercase hex digits.
    #[arg(long, value_parser = parse_digest)]
    activation_result: [u8; 32],
}

impl TairaPolicy {
    pub(super) fn create(self) -> Result<()> {
        self.inputs.commission(Root::Taira(&self.migration))
    }
}

fn assignments(files: &[PathBuf]) -> Result<BTreeMap<PeerId, PublicKey>> {
    ensure!(
        iroha_model_base::topology::is_valid_committee_size(files.len()),
        "expected 3f+1 enrollments with 4 to 31 validators"
    );
    let mut roster = BTreeMap::new();
    for file in files {
        let (validator, key): Enrollment =
            decode(&iroha_fs::read_regular(file, ENROLLMENT_LIMIT)?)?;
        require_ml(&validator)?;
        require_ml(&key)?;
        ensure!(
            roster.insert(PeerId::new(validator), key).is_none(),
            "duplicate validator enrollment"
        );
    }
    Ok(roster)
}

impl Policy {
    pub(super) fn create(self) -> Result<()> {
        self.inputs.commission(if self.pq_beacon {
            Root::PqBeacon(self.handoff_export.as_deref())
        } else {
            Root::Fixed
        })
    }
}

enum Root<'a> {
    Fixed,
    PqBeacon(Option<&'a Path>),
    Taira(&'a TairaMigration),
}

impl PolicyInputs {
    fn commission(self, root: Root<'_>) -> Result<()> {
        // The operator must pin the consensus mode independently of the
        // untrusted genesis. Never retry a failed profile under another mode.
        let (mode, migration, handoff) = match root {
            Root::Fixed => (ConsensusMode::Permissioned, None, None),
            Root::PqBeacon(export) => (ConsensusMode::Npos, None, export),
            Root::Taira(cut) => (ConsensusMode::Npos, Some(cut), None),
        };
        if let Some(cut) = migration {
            ensure!(
                self.network_id.as_bytes() == &TAIRA_NETWORK_ID_V1
                    && self.chain == TAIRA_CHAIN_ID_V1,
                "Taira migration requires the original Taira network and chain"
            );
            ensure!(
                cut.activation_height >= 2
                    && cut.activation_height < self.first
                    && cut.activation_result != [0; 32],
                "Stock must start after the pinned Taira activation"
            );
            ensure!(
                (4..=31).contains(&cut.initial_validator.len())
                    && cut
                        .initial_validator
                        .iter()
                        .all(|key| key.try_algorithm().ok() == Some(Algorithm::BlsNormal)),
                "expected the original Taira BLS-normal roster"
            );
        } else {
            require_ml(&self.genesis_authority)?;
        }
        ensure!(
            self.schema != [0; 32] && self.first >= 2 && self.first <= self.last,
            "invalid keyed schema or Stock height interval"
        );
        let execution = assignments(&self.execution)?;
        let witnesses = assignments(&self.witness)?;
        ensure!(
            handoff.is_some() || execution.keys().eq(witnesses.keys()),
            "mismatched witness roster requires a verified PQ handoff"
        );
        let genesis = iroha_fs::read_regular(&self.genesis, MAX_SIGNED_GENESIS_BYTES_V1)?;
        let selected = SignedGenesisPinsV1 {
            chain_id: self.chain.clone(),
            network_id: self.network_id,
            genesis_hash: self.network_id.into_genesis_hash(),
            signed_genesis_sha256: self.genesis_sha256,
            genesis_public_key: self.genesis_authority,
            roster: match migration {
                Some(cut) => cut
                    .initial_validator
                    .iter()
                    .cloned()
                    .map(PeerId::new)
                    .collect(),
                None => execution.keys().cloned().collect(),
            },
            mode,
        };
        let (genesis, initial) = if let Some(cut) = migration {
            let bytes = iroha_fs::read_regular(&cut.genesis_proof, POLICY_LIMIT)?;
            let proof: SumeragiFinalityProof = decode(&bytes)?;
            let origin = TairaOriginV1::authenticate(&proof)?;
            ensure!(
                origin.proposal() == &genesis[..]
                    && <[u8; 32]>::from(Sha256::digest(&genesis[..]))
                        == selected.signed_genesis_sha256
                    && origin.authority() == &selected.genesis_public_key
                    && origin
                        .validators()
                        .iter()
                        .map(|v| &v.public_key)
                        .eq(cut.initial_validator.iter()),
                "Taira genesis does not match independent proposal, signer and voter pins"
            );
            (bytes.to_vec(), origin.validators().to_vec())
        } else {
            let authenticated = authenticate_signed_genesis_v1(&genesis, &selected)?;
            if selected.mode == ConsensusMode::Npos {
                ensure!(
                    authenticated.epoch().authorization.beacon == BeaconEpochBindingV1::PqV1,
                    "strict NPoS requires the PQ beacon in the signed genesis"
                );
            }
            (genesis.to_vec(), authenticated.validators().to_vec())
        };
        let pins = StockFinalityPolicyV1 {
            genesis,
            network: self.network_id,
            chain: self.chain,
            initial,
            initial_keys: execution.into_values().collect(),
            schema: StockStatePolicyV1::Keyed(self.schema),
            first: self.first,
            last: self.last,
            witnesses: witnesses
                .into_iter()
                .map(|(peer, key)| (peer.public_key().clone(), key))
                .collect(),
        };
        let policy = match migration {
            Some(cut) => StockDeploymentPolicyV1::Taira(TairaStockFinalityPolicyV1 {
                pins,
                encoding: decode(&iroha_fs::read_regular(&cut.encoding_boundary, 1024)?)?,
                activation_height: cut.activation_height,
                activation_result: cut.activation_result,
            }),
            None => StockDeploymentPolicyV1::Strict(pins),
        };
        validate(&policy, &AccountId::new(selected.genesis_public_key))?;
        let bytes = policy.encode_frame()?;
        let network = policy.network;
        StockHistoryV1::new(&bytes, network, None)?;
        if let Some(export) = handoff {
            publication::require_handoff(export, &policy)?;
        }
        let (name, other, pins) = match policy {
            StockDeploymentPolicyV1::Strict(pins) => (
                "pins.norito",
                "taira-pins.norito",
                norito::encode_canonical(&(
                    pins.genesis,
                    pins.network,
                    pins.chain,
                    pins.initial_keys,
                ))?,
            ),
            StockDeploymentPolicyV1::Taira(taira) => (
                "taira-pins.norito",
                "pins.norito",
                norito::encode_canonical(&(
                    taira.pins.genesis,
                    taira.pins.network,
                    taira.pins.chain,
                    taira.activation_height,
                    taira.activation_result,
                    taira.pins.initial_keys,
                    taira.pins.witnesses,
                ))?,
            ),
        };
        let output = PrivateDirectory::open_or_create(self.output)?;
        ensure!(
            output.read_optional(other, POLICY_LIMIT)?.is_none(),
            "conflicting Stock deployment profile"
        );
        // A retry after a partial install must not put a new policy beside
        // conflicting validator pins, even when policy.norito is absent.
        if let Some(previous) = output.read_optional(name, pins.len())? {
            ensure!(
                previous.as_slice() == pins.as_slice(),
                "conflicting immutable Stock artifact {name}"
            );
        }
        immutable(&output, "policy.norito", &bytes)?;
        immutable(&output, name, &pins)?;
        println!(
            "network={} policy_sha256={}",
            hex::encode(network.as_bytes()),
            hex::encode(Sha256::digest(&bytes))
        );
        Ok(())
    }
}

fn validate(policy: &StockDeploymentPolicyV1, authority: &AccountId) -> Result<()> {
    ensure!(
        iroha_model_base::topology::is_valid_committee_size(policy.witnesses.len())
            && iroha_model_base::topology::is_valid_committee_size(policy.initial_keys.len()),
        "incomplete Stock assignments"
    );
    match policy {
        StockDeploymentPolicyV1::Strict(pins) => {
            ensure!(
                authority.single_key_algorithm() == Ok(Algorithm::MlDsa),
                "invalid genesis signer"
            );
            ensure!(
                pins.initial.len() == pins.initial_keys.len(),
                "incomplete Stock execution assignments"
            );
            let mut initial = pins.initial.iter().map(|validator| &validator.public_key);
            if !initial
                .clone()
                .eq(pins.witnesses.iter().map(|(native, _)| native))
            {
                // A later witness roster is usable only on the original signed
                // PQ policy. Every publication and wallet read still verifies
                // that this exact ordered roster owns the selected interval.
                let genesis = decode_framed_signed_block(&pins.genesis)?;
                let (epoch, _) = authenticated_genesis(&genesis)?.into_parts();
                ensure!(
                    epoch.authorization.beacon == BeaconEpochBindingV1::PqV1
                        && pins.first > epoch.authorization.last_height
                        && epoch
                            .committee
                            .iter()
                            .map(|seat| seat.validator.public_key())
                            .eq(initial.clone()),
                    "inconsistent Stock native order"
                );
                ensure!(
                    initial.all(|native| &AccountId::new(native.clone()) != authority
                        && !pins.initial_keys.contains(native)
                        && pins.witnesses.iter().all(|(_, witness)| native != witness)),
                    "Stock keys must be independent"
                );
            }
        }
        StockDeploymentPolicyV1::Taira(taira) => {
            ensure!(
                policy.network.as_bytes() == &TAIRA_NETWORK_ID_V1
                    && policy.chain == TAIRA_CHAIN_ID_V1
                    && taira.activation_height >= 2
                    && taira.activation_height < policy.first
                    && taira.activation_result != [0; 32]
                    && authority.single_key_algorithm().is_ok()
                    && policy.witnesses.len() == policy.initial_keys.len()
                    && (4..=31).contains(&policy.initial.len())
                    && policy.initial.iter().all(|validator| {
                        validator.public_key.try_algorithm().ok() == Some(Algorithm::BlsNormal)
                            && &AccountId::new(validator.public_key.clone()) != authority
                    }),
                "invalid Taira Stock genesis or activation pins"
            );
        }
    }
    ensure!(
        matches!(policy.schema,StockStatePolicyV1::Keyed(hash) if hash!=[0;32]),
        "public Stock requires a pinned keyed State schema"
    );
    let mut distinct = BTreeSet::new();
    for key in policy
        .witnesses
        .iter()
        .flat_map(|(native, witness)| [native, witness])
        .chain(&policy.initial_keys)
    {
        require_ml(key)?;
        ensure!(
            &AccountId::new(key.clone()) != authority && distinct.insert(key),
            "Stock keys must be independent"
        );
    }
    Ok(())
}

pub(super) fn policy(file: &Path) -> Result<StockDeploymentPolicyV1> {
    decode_policy(&iroha_fs::read_regular(file, POLICY_LIMIT)?)
}

pub(super) fn decode_policy(bytes: &[u8]) -> Result<StockDeploymentPolicyV1> {
    let policy = StockDeploymentPolicyV1::decode_frame(bytes)?;
    if let StockDeploymentPolicyV1::Taira(_) = &policy {
        let proof: SumeragiFinalityProof = decode(&policy.genesis)?;
        let origin = TairaOriginV1::authenticate(&proof)?;
        ensure!(
            origin.validators() == policy.initial.as_slice(),
            "Taira genesis committee mismatch"
        );
        validate(&policy, &AccountId::new(origin.authority().clone()))?;
        return Ok(policy);
    }
    let genesis =
        decode_framed_signed_block(&policy.genesis).map_err(|_| eyre!("invalid Stock genesis"))?;
    let authority = genesis
        .external_transactions()
        .next()
        .map(|tx| tx.authority())
        .ok_or_else(|| eyre!("missing Stock genesis authority"))?;
    validate(&policy, authority)?;
    Ok(policy)
}
