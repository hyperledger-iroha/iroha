//! Owner-private network directory that outlives one harness process.
//!
//! An ordinary test network owns a temporary directory, starts from empty stores and
//! removes everything on drop. A ledger that must age in real time cannot work that way.
//! A durable directory keeps the same signed genesis, validator keys, peer stores,
//! consensus records and run logs across processes. It changes no protocol input: every
//! session starts the ordinary daemon on the original stores with the signed original.
use super::*;
use color_eyre::eyre::ensure;

const MARKER_FILE: &str = "durable-network.marker";
const MARKER: &[u8] = b"iroha-durable-test-network-v1\n";
const RECIPE_FILE: &str = "durable-network.json";
const MANIFEST_FILE: &str = "genesis-manifest.json";
const WIRE_FILE: &str = "genesis-wire.nrt";
const RECIPE_VERSION: u16 = 1;

/// One owner-private directory holding one founded network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurableNetworkDirectory {
    root: PathBuf,
}

/// Private restart recipe. The identity seed regenerates every node key, so the file is
/// readable by its owner only, like each peer configuration beside it.
#[derive(
    Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
struct DurableRecipe {
    version: u16,
    seed: String,
    /// Validators in seed order; the directory of each is `validator-<index>`.
    validators: Vec<PeerId>,
    max_validator_capacity: u64,
    genesis_public_key: PublicKey,
    genesis_block_hash_hex: String,
    genesis_manifest_sha256_hex: String,
    genesis_wire_sha256_hex: String,
    chain_discriminant: u16,
    config_layers: Vec<String>,
}

fn hex_bytes(bytes: &[u8]) -> String {
    use fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").expect("writing into a String cannot fail");
        text
    })
}

pub(super) fn seat_name(index: usize) -> String {
    format!("validator-{index}")
}

fn seat_seed(seed: &str, index: usize) -> String {
    format!("{seed}-peer-{index}")
}

/// Whether this environment directory belongs to a durable network.
pub(super) fn is_durable(dir: &Path) -> bool {
    fs::read(dir.join(MARKER_FILE)).is_ok_and(|bytes| bytes == MARKER)
}

/// Highest run number among the regular run files in this peer directory.
///
/// A new process must continue the sequence: run one with a genesis clears the store.
pub(super) fn last_run(peer_dir: &Path) -> usize {
    read_last_run(peer_dir).unwrap_or(0)
}

/// A retained restart must be able to distinguish an incomplete scan from an empty one.
fn read_last_run(peer_dir: &Path) -> std::io::Result<usize> {
    let mut latest = 0;
    for entry in fs::read_dir(peer_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(run) = name
            .to_str()
            .and_then(|name| name.strip_prefix("run-"))
            .and_then(|suffix| suffix.split_once('-'))
            .and_then(|(number, _)| number.parse::<usize>().ok())
        else {
            continue;
        };
        if entry.file_type()?.is_file() {
            latest = latest.max(run);
        }
    }
    Ok(latest)
}

impl DurableNetworkDirectory {
    /// Reserve a new directory. The path must not exist yet.
    ///
    /// # Errors
    /// Fails when the path exists or its parent cannot be resolved without symlinks.
    pub fn create(root: &Path) -> Result<Self> {
        let parent = root
            .parent()
            .ok_or_else(|| eyre!("durable network directory has no parent"))?
            .canonicalize()?;
        let name = root
            .file_name()
            .ok_or_else(|| eyre!("durable network directory has no name"))?;
        ensure!(
            !name.to_string_lossy().starts_with(TEMPDIR_PREFIX),
            "a durable network directory must not use the temporary network prefix"
        );
        let root = parent.join(name);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder
            .create(&root)
            .wrap_err_with(|| format!("reserve durable network directory {}", root.display()))?;
        write_private_peer_config(&root.join(MARKER_FILE), MARKER)?;
        Ok(Self { root })
    }

    /// Open a directory whose founding run completed.
    ///
    /// # Errors
    /// Fails for a foreign directory, group or world access, or an unfinished foundation.
    pub fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        ensure!(
            is_durable(&root),
            "{} is not a durable network directory",
            root.display()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            ensure!(
                fs::metadata(&root)?.permissions().mode() & 0o077 == 0,
                "durable network directory must be private to its owner"
            );
        }
        ensure!(
            root.join(RECIPE_FILE).is_file(),
            "durable network was never founded; use a new directory"
        );
        Ok(Self { root })
    }

    /// Canonical root of the retained peers, logs and originals.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn environment(&self) -> Environment {
        init_logger_once();
        init_instruction_registry();
        Environment {
            dir: self.root.clone(),
        }
    }

    /// Seed index that generated this validator, which also names its directory.
    pub(super) fn seat_of(seed: &str, count: usize, key: &KeyPair) -> Result<usize> {
        (0..count)
            .find(|index| {
                let seed = [seat_seed(seed, *index).as_bytes(), b":bls"].concat();
                checked_key_pair_from_seed(seed, Algorithm::BlsNormal).public_key()
                    == key.public_key()
            })
            .ok_or_else(|| eyre!("retained validator was not founded in this directory"))
    }

    fn write_recipe(&self, network: &Network, seed: &str) -> Result<()> {
        let recipe_path = self.root.join(RECIPE_FILE);
        ensure!(
            !recipe_path.exists(),
            "durable network was already founded in this directory"
        );
        let mut originals = network.native_genesis_provisioning_bundle()?;
        // Execution outputs are not signed content; retain the exact signed proposal.
        let proposal = network.genesis().0.canonical_resultless_proposal()?;
        ensure!(
            proposal.hash() == originals.block_hash,
            "resultless genesis changed the signed block identity"
        );
        originals.signed_wire = proposal.encode_wire()?;
        write_private_peer_config(&self.root.join(MANIFEST_FILE), &originals.manifest_json)?;
        write_private_peer_config(&self.root.join(WIRE_FILE), &originals.signed_wire)?;
        let recipe = DurableRecipe {
            version: RECIPE_VERSION,
            seed: seed.to_owned(),
            validators: network.peers.iter().map(NetworkPeer::id).collect(),
            max_validator_capacity: u64::try_from(network.max_validator_capacity)?,
            genesis_public_key: originals.public_key,
            genesis_block_hash_hex: hex_bytes(originals.block_hash.as_ref()),
            genesis_manifest_sha256_hex: hex_bytes(&originals.manifest_sha256),
            genesis_wire_sha256_hex: hex_bytes(&sha256(&originals.signed_wire)),
            chain_discriminant: originals.chain_discriminant,
            config_layers: network
                .config_layers
                .iter()
                .map(toml::to_string)
                .collect::<Result<_, _>>()?,
        };
        // Written last: its presence is what makes the foundation complete.
        write_private_peer_config(&recipe_path, &norito::json::to_vec(&recipe)?)
    }

    fn read_recipe(&self) -> Result<DurableRecipe> {
        let recipe: DurableRecipe =
            norito::json::from_slice(&fs::read(self.root.join(RECIPE_FILE))?)?;
        ensure!(
            recipe.version == RECIPE_VERSION && !recipe.seed.is_empty(),
            "unsupported durable network recipe"
        );
        Ok(recipe)
    }

    fn retained(&self, recipe: &DurableRecipe) -> Result<RetainedNetworkGenesis> {
        let manifest_json = fs::read(self.root.join(MANIFEST_FILE))?;
        let signed_wire = fs::read(self.root.join(WIRE_FILE))?;
        let manifest_sha256 = sha256(&manifest_json);
        ensure!(
            hex_bytes(&manifest_sha256) == recipe.genesis_manifest_sha256_hex
                && hex_bytes(&sha256(&signed_wire)) == recipe.genesis_wire_sha256_hex,
            "retained genesis originals changed on disk"
        );
        let block = iroha_genesis::decode_signed_genesis(&signed_wire)?;
        ensure!(
            hex_bytes(block.hash().as_ref()) == recipe.genesis_block_hash_hex,
            "retained genesis block identity changed"
        );
        let keys = (0..recipe.validators.len())
            .map(|index| {
                let seed = [seat_seed(&recipe.seed, index).as_bytes(), b":bls"].concat();
                let key = checked_key_pair_from_seed(seed, Algorithm::BlsNormal);
                ensure!(
                    recipe.validators[index] == PeerId::new(key.public_key().clone())
                        && self.root.join(seat_name(index)).is_dir(),
                    "durable validator {index} lost its identity or store"
                );
                Ok(key)
            })
            .collect::<Result<Vec<_>>>()?;
        RetainedNetworkGenesis::new(
            NativeGenesisProvisioningBundle {
                manifest_json,
                manifest_sha256,
                block_hash: block.hash(),
                signed_wire,
                public_key: recipe.genesis_public_key.clone(),
                chain_discriminant: recipe.chain_discriminant,
            },
            keys,
        )
    }
}

impl NetworkBuilder {
    /// Found this recipe in a durable directory instead of a temporary one.
    ///
    /// Requires an explicit seed and ordinary daemons; participants beyond the genesis
    /// voters are not supported because their restart identity is not retained.
    #[must_use]
    pub fn with_durable_directory(mut self, directory: DurableNetworkDirectory) -> Self {
        self.durable_directory = Some(directory);
        self
    }

    /// Continue a founded network from its retained originals and stores.
    ///
    /// # Errors
    /// Fails when an original, identity or store differs from the founding record.
    pub fn from_durable_directory(directory: DurableNetworkDirectory) -> Result<Self> {
        init_instruction_registry();
        let recipe = directory.read_recipe()?;
        let _profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
            recipe.chain_discriminant,
        );
        let mut builder = Self::from_retained_genesis(directory.retained(&recipe)?)
            .with_base_seed(&recipe.seed)
            .with_max_validator_capacity(usize::try_from(recipe.max_validator_capacity)?);
        // The founding network already merged the builder defaults into these layers.
        builder.config_layers = recipe
            .config_layers
            .iter()
            .map(|layer| toml::from_str(layer))
            .collect::<Result<_, _>>()?;
        builder.durable_directory = Some(directory);
        Ok(builder)
    }

    pub(super) fn validate_durable_foundation(&self) {
        if self.durable_directory.is_none() {
            return;
        }
        assert!(
            self.seed.as_ref().is_some_and(|seed| !seed.is_empty())
                && !self.native_pq
                && self.committee_validator_p2p_bootstrap.is_none()
                && self.observer_p2p_bootstrap.is_none()
                && self.custom_genesis.is_none()
                && !self.private_settlement_route_control
                && self.parliament_test_signers.is_none(),
            "a durable network needs an explicit seed, genesis voters only and the ordinary daemon"
        );
    }
}

impl Network {
    /// Check every retained validator before reopening a previously running ledger.
    ///
    /// The run counter captured during construction controls whether startup clears Kura.
    /// A second directory scan alone cannot repair a missing counter. The journal check
    /// establishes only that a store is present. Each peer still has to replay it.
    ///
    /// # Errors
    /// Fails if the original run sequence cannot accommodate the planned starts, a
    /// validator is still running or its configured Kura store lacks a block journal.
    pub fn ensure_durable_restart(&self, planned_starts: usize) -> Result<()> {
        ensure!(
            self.retained_genesis.is_some()
                && is_durable(&self.env.dir)
                && !self.peers.is_empty()
                && planned_starts > 0,
            "a restart requires a retained durable network and a positive start count"
        );
        for peer in &self.peers {
            let previous = peer.runs_count.load(Ordering::Relaxed);
            ensure!(
                !peer.is_running()
                    && previous > 0
                    && previous.checked_add(planned_starts).is_some()
                    && previous == read_last_run(&peer.dir)?,
                "cannot continue the retained run sequence of {}",
                peer.mnemonic()
            );
            let layers = self
                .config_layers_for_peer(peer)
                .map(Cow::into_owned)
                .collect::<Vec<_>>();
            let (store, _, _) = resolve_kura_store_dir(peer, &layers)?;
            ensure!(
                fs::symlink_metadata(&store).is_ok_and(|info| info.is_dir())
                    && detect_block_height_from_storage(&store, 0).is_some(),
                "missing or incomplete retained Kura store for {}",
                peer.mnemonic()
            );
        }
        Ok(())
    }

    /// Persist the restart recipe once the exact signed genesis is bound.
    pub(super) fn retain_foundation(
        &self,
        directory: &DurableNetworkDirectory,
        seed: &str,
    ) -> Result<()> {
        directory.write_recipe(self, seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn seats(network: &Network) -> BTreeMap<String, PeerId> {
        network
            .peers
            .iter()
            .map(|peer| (peer.mnemonic().to_owned(), peer.id()))
            .collect()
    }

    fn founded(root: &Path) -> Network {
        let directory = DurableNetworkDirectory::create(root).unwrap();
        crate::tests::build_with_isolated_permit(
            NetworkBuilder::new()
                .with_peers(4)
                .with_base_seed("durable-network-test")
                .with_durable_directory(directory),
        )
    }

    #[test]
    fn reopened_network_keeps_identity_store_and_run_sequence() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let root = parent.path().join("ledger");
        let network = founded(&root);
        let original = network.native_genesis_provisioning_bundle()?;
        let founding_genesis = network.genesis().0;
        assert!(founding_genesis.has_results());
        let founded_seats = seats(&network);
        assert_eq!(founded_seats.len(), 4);
        let transport = network
            .peers
            .iter()
            .map(|peer| {
                (
                    peer.id(),
                    peer.streaming_public_key().clone(),
                    peer.soranet_transport_public_key().clone(),
                )
            })
            .collect::<BTreeSet<_>>();
        // A first run leaves its configuration and store behind.
        for peer in &network.peers {
            fs::create_dir_all(peer.dir.join("storage"))?;
            fs::write(peer.dir.join("storage/witness"), peer.mnemonic())?;
            fs::write(peer.dir.join("run-3-config.toml"), b"")?;
        }
        drop(network);
        assert!(
            root.is_dir(),
            "dropping the owner must not delete a durable ledger"
        );

        for _ in 0..2 {
            let directory = DurableNetworkDirectory::open(&root)?;
            let network = crate::tests::build_with_isolated_permit(
                NetworkBuilder::from_durable_directory(directory)?,
            );
            assert_eq!(seats(&network), founded_seats);
            let returned = network.native_genesis_provisioning_bundle()?;
            assert_eq!(returned.block_hash, original.block_hash);
            assert_eq!(returned.manifest_json, original.manifest_json);
            assert_eq!(
                network.genesis().0.encode_wire()?,
                founding_genesis.encode_wire()?,
                "a reopened validator must receive the executed genesis it was founded with"
            );
            assert_eq!(
                network
                    .peers
                    .iter()
                    .map(|peer| {
                        (
                            peer.id(),
                            peer.streaming_public_key().clone(),
                            peer.soranet_transport_public_key().clone(),
                        )
                    })
                    .collect::<BTreeSet<_>>(),
                transport,
                "a reopened seat must keep every node identity"
            );
            for peer in &network.peers {
                let run = peer.runs_count.load(Ordering::Relaxed) + 1;
                assert_eq!(run, 4, "the next run continues the retained sequence");
                assert!(!NetworkPeer::should_reset_kura_for_bootstrap(true, run));
                assert_eq!(
                    fs::read_to_string(peer.dir.join("storage/witness"))?,
                    peer.mnemonic()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn durable_restart_checks_all_loaded_counters_before_any_store_reset() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let root = parent.path().join("ledger");
        let first = founded(&root);
        let original_hash = first.genesis().0.hash();
        assert!(first.ensure_durable_restart(3).is_err());
        for peer in &first.peers {
            let blocks = iroha_core::kura::Kura::canonical_storage_path(&peer.dir.join("storage"));
            fs::create_dir_all(&blocks)?;
            // Only journal occupancy is under test. No blocks are decoded here.
            fs::write(blocks.join("blocks.hashes"), [0_u8; CryptoHash::LENGTH])?;
            fs::write(peer.dir.join("run-3-config.toml"), b"")?;
        }
        drop(first);
        let seat = root.join(seat_name(2));
        let marker = seat.join("run-3-config.toml");
        let hashes = iroha_core::kura::Kura::canonical_storage_path(&seat.join("storage"))
            .join("blocks.hashes");
        let reopen = || -> Result<Network> {
            let directory = DurableNetworkDirectory::open(&root)?;
            Ok(crate::tests::build_with_isolated_permit(
                NetworkBuilder::from_durable_directory(directory)?,
            ))
        };

        fs::remove_file(&marker)?;
        let incomplete = reopen()?;
        assert!(incomplete.ensure_durable_restart(3).is_err());
        fs::write(&marker, b"")?;
        // The already constructed peer would still start at run one.
        assert!(incomplete.ensure_durable_restart(3).is_err());
        assert_eq!(fs::read(&hashes)?, [0_u8; CryptoHash::LENGTH]);
        drop(incomplete);

        let network = reopen()?;
        assert_eq!(
            network.native_genesis_provisioning_bundle()?.block_hash,
            original_hash
        );
        network.ensure_durable_restart(3)?;
        assert!(network.ensure_durable_restart(usize::MAX).is_err());
        fs::remove_file(marker)?;
        assert!(network.ensure_durable_restart(3).is_err());
        #[cfg(unix)]
        {
            let link = seat.join("run-3-genesis.nrt");
            std::os::unix::fs::symlink(&hashes, &link)?;
            assert!(network.ensure_durable_restart(3).is_err());
            fs::remove_file(link)?;
        }
        fs::write(seat.join("run-3-genesis.nrt"), b"")?;
        network.ensure_durable_restart(3)?;
        fs::write(&hashes, [0_u8; 1])?;
        assert!(network.ensure_durable_restart(3).is_err());
        fs::remove_file(hashes)?;
        assert!(network.ensure_durable_restart(3).is_err());
        Ok(())
    }

    #[test]
    fn durable_directory_refuses_reuse_foreign_and_changed_originals() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let root = parent.path().join("ledger");
        assert!(DurableNetworkDirectory::open(parent.path()).is_err());
        let unfinished = parent.path().join("unfinished");
        DurableNetworkDirectory::create(&unfinished)?;
        assert!(DurableNetworkDirectory::open(&unfinished).is_err());
        assert!(
            DurableNetworkDirectory::create(&parent.path().join("irohad_test_network_x")).is_err(),
            "the temporary prefix is subject to age-based removal"
        );
        drop(founded(&root));
        assert!(DurableNetworkDirectory::create(&root).is_err());

        let wire = root.join(WIRE_FILE);
        let original = fs::read(&wire)?;
        let mut changed = original.clone();
        *changed.last_mut().expect("nonempty wire") ^= 1;
        fs::write(&wire, changed)?;
        let open = || -> Result<NetworkBuilder> {
            NetworkBuilder::from_durable_directory(DurableNetworkDirectory::open(&root)?)
        };
        assert!(open().is_err(), "changed signed originals must be refused");
        fs::write(&wire, original)?;
        assert!(open().is_ok());
        fs::rename(root.join("validator-2"), root.join("moved"))?;
        assert!(open().is_err(), "a missing validator store must be refused");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn durable_directory_is_private_to_its_owner() -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let parent = tempfile::tempdir()?;
        let root = parent.path().join("ledger");
        drop(founded(&root));
        assert_eq!(fs::metadata(&root)?.permissions().mode() & 0o777, 0o700);
        assert_eq!(
            fs::metadata(root.join(RECIPE_FILE))?.permissions().mode() & 0o777,
            0o600
        );
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
        assert!(DurableNetworkDirectory::open(&root).is_err());
        Ok(())
    }

    #[test]
    fn last_run_reads_only_numbered_run_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(last_run(dir.path()), 0);
        for name in [
            "run-2-config.toml",
            "run-10-stderr.log",
            "run-x-config.toml",
            "config.toml",
        ] {
            fs::write(dir.path().join(name), b"")?;
        }
        fs::create_dir(dir.path().join("run-12-config.toml"))?;
        #[cfg(unix)]
        std::os::unix::fs::symlink("run-2-config.toml", dir.path().join("run-13-config.toml"))?;
        assert!(read_last_run(&dir.path().join("run-2-config.toml")).is_err());
        assert_eq!(read_last_run(dir.path())?, 10);
        assert_eq!(last_run(dir.path()), 10);
        Ok(())
    }
}
