//! CLI syntax for Sora network bundles: Nexus, the public Taira chain and the private dataspace
//! presets. Developer networks come from `kagami localnet`.
use crate::{Outcome, RunArgs, genesis::RuntimeFoundationArg};
use clap::{Args as ClapArgs, Subcommand, ValueEnum};
use color_eyre::eyre::{Result, eyre};
use iroha_deploy::sora_network::{
    DEFAULT_BIND_HOST, DEFAULT_CHAIN_ID, DEFAULT_PUBLIC_HOST, FaucetSigner, NetworkOptions,
    SoraProfile, generate_network_with_validators, validate_beacon_launch,
};
use std::{
    io::{BufWriter, Write},
    num::NonZeroU16,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

mod local_time_ironwood;

/// The network generator additionally owns a disposable-only foundation and
/// its verification bundle. Keep that choice out of raw genesis templates.
#[derive(Clone, Copy, ValueEnum)]
enum NetworkFoundation {
    /// The baseline and the isolated private swap module.
    PrivateSwap,
    /// The baseline and the complete SoraFS reliability rules.
    SorafsReliability,
    /// The baseline and public referenda that citizens create.
    CitizenReferenda,
    /// Four disposable Nexus validators on 127.0.0.1 with an Ed25519 faucet.
    LocalTimeIronwood,
}

impl NetworkFoundation {
    fn parameter(self) -> Result<iroha_data_model::parameter::CustomParameter> {
        match self {
            Self::PrivateSwap => RuntimeFoundationArg::PrivateSwap.parameter(),
            Self::SorafsReliability => RuntimeFoundationArg::SorafsReliability.parameter(),
            Self::CitizenReferenda => RuntimeFoundationArg::CitizenReferenda.parameter(),
            Self::LocalTimeIronwood => {
                Ok(iroha_core::runtime::catalog::local_time_ironwood_genesis_v1()?.0)
            }
        }
    }
}

/// Generate and validate Sora network bundles.
#[derive(Subcommand)]
pub enum Command {
    /// Generate a Sora network bundle without starting validators.
    Generate(Args),
    /// Validate an isolated native beacon configuration and opaque descriptor handoff.
    ValidateBeaconLaunch(ValidateBeaconLaunchArgs),
}

impl<T: Write> RunArgs<T> for Command {
    fn run(self, writer: &mut BufWriter<T>) -> Outcome {
        match self {
            Self::Generate(args) => args.run(writer),
            Self::ValidateBeaconLaunch(args) => args.run(writer),
        }
    }
}

/// Native validation of one isolated post-DKG Taira peer launch.
#[derive(ClapArgs)]
pub struct ValidateBeaconLaunchArgs {
    /// Absolute directory containing the unchanged generated peer0..3 configurations.
    #[arg(long)]
    network_dir: PathBuf,
    /// Zero-based generated peer index.
    #[arg(long, value_parser = clap::value_parser!(u16).range(0..=3))]
    peer_index: u16,
    /// Separate native configuration in the private run's beacon/seat-N directory.
    #[arg(long)]
    beacon_config: PathBuf,
    /// Owner-only native beacon credential beside the separate configuration.
    #[arg(long)]
    beacon_credential: PathBuf,
}

impl<T: Write> RunArgs<T> for ValidateBeaconLaunchArgs {
    fn run(self, writer: &mut BufWriter<T>) -> Outcome {
        let selection = validate_beacon_launch(
            &self.network_dir,
            self.peer_index,
            &self.beacon_config,
            &self.beacon_credential,
        )?;
        writer.write_all(&norito::json::to_vec(&selection)?)?;
        writeln!(writer)?;
        Ok(())
    }
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoraProfileArg {
    /// Dataspace-oriented defaults; `--private-dataspace` selects a restricted preset.
    Dataspace,
    /// Public dataspace rules (Nexus); the public Taira chain uses this profile.
    Nexus,
}
/// Canonical restricted-dataspace presets supported by the Sora network generator.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateDataspaceArg {
    /// State Bank of Pakistan dataspace (id 10, lane 3).
    Sbp,
    /// Central Bank of the UAE dataspace (id 12, lane 4).
    Cbuae,
}
fn resolve_sora_profile(
    profile: SoraProfileArg,
    private_dataspace: Option<PrivateDataspaceArg>,
) -> Result<SoraProfile> {
    match (profile, private_dataspace) {
        (SoraProfileArg::Nexus, None) => Ok(SoraProfile::Nexus),
        (SoraProfileArg::Dataspace, None) => Ok(SoraProfile::Dataspace),
        (SoraProfileArg::Dataspace, Some(PrivateDataspaceArg::Sbp)) => Ok(SoraProfile::PrivateSbp),
        (SoraProfileArg::Dataspace, Some(PrivateDataspaceArg::Cbuae)) => {
            Ok(SoraProfile::PrivateCbuae)
        }
        (SoraProfileArg::Nexus, Some(_)) => Err(eyre!(
            "`--private-dataspace` requires `--profile dataspace`"
        )),
    }
}
/// Read the seed text that `--seed-file` names.
///
/// The seed is the source of every generated key, so it is accepted only from a file: an
/// argument value is readable by every local account through the process list. The file is read
/// under the owner-only custody rule of [`iroha_crypto::secret_file`] and holds one line of
/// UTF-8 text. No error repeats the path, which is the seed itself when a seed is typed in its
/// place.
fn read_seed_file(path: &Path) -> Result<Zeroizing<String>> {
    iroha_crypto::secret_file::read_line(path)
        .map_err(|error| eyre!("invalid --seed-file: {error}"))
}
/// Generate a bare-metal Sora network (no Docker): genesis, per-peer configs, start/stop scripts.
///
/// Sora networks always run `NPoS`. The public Taira chain identity selects the Taira layout.
#[derive(ClapArgs)]
pub struct Args {
    /// Sora network profile; `nexus` enforces public dataspace rules.
    #[arg(long, value_enum, value_name = "PROFILE")]
    profile: SoraProfileArg,
    /// Select an exact restricted dataspace preset for the `dataspace` profile.
    #[arg(long, value_enum, value_name = "DATASPACE")]
    private_dataspace: Option<PrivateDataspaceArg>,
    /// Use Ed25519 for the shared ledger client and faucet signer on a disposable Nexus network.
    #[arg(long)]
    ed25519_faucet: bool,
    /// Number of validators to generate (an exact `3f + 1` committee, minimum four).
    #[arg(long, short, value_name = "COUNT", default_value_t = NonZeroU16::new(4).unwrap())]
    peers: NonZeroU16,
    /// Sign a future global election ceiling for fresh Taira genesis (4, 7, …, 31).
    /// Taira still starts with four validators. Defaults to four.
    #[arg(long, value_name = "COUNT")]
    taira_max_validators: Option<NonZeroU16>,
    /// Prepare Taira for ML-DSA-65 consensus. Each validator also gets a BLS key under which
    /// other chains know it (SCCP), in its private folder `runtime/peer<N>/sccp-outbound`.
    #[arg(long, conflicts_with = "ed25519_faucet")]
    mldsa_validators: bool,
    /// Absolute path of an owner-only file holding the UTF-8 seed for deterministic keys.
    ///
    /// The file holds one line of text and only its owner may access it (mode 0600 or 0400).
    /// The seed is never accepted as an argument value. Omit this option to generate
    /// independent keys from operating-system entropy.
    #[arg(long, value_name = "PATH")]
    seed_file: Option<PathBuf>,
    /// Canonical chain identifier written into genesis, peer configs, and the client config.
    #[arg(long, value_name = "CHAIN_ID", default_value = DEFAULT_CHAIN_ID)]
    chain_id: String,
    /// Account-address chain prefix written into genesis and client/peer configs.
    /// Public chain identities retain their fixed prefix.
    #[arg(long, value_name = "PREFIX")]
    chain_discriminant: Option<u16>,
    /// Host to bind P2P and Torii listeners to (host/IP only, no port).
    #[arg(long, default_value = DEFAULT_BIND_HOST, value_name = "HOST")]
    bind_host: String,
    /// Host to advertise to peers and use for client Torii URL (host/IP only, no port).
    #[arg(long, default_value = DEFAULT_PUBLIC_HOST, value_name = "HOST")]
    public_host: String,
    /// Base Torii API port (per-peer increments by 1).
    #[arg(long, default_value_t = 8080)]
    base_api_port: u16,
    /// Base P2P port (per-peer increments by 1).
    #[arg(long, default_value_t = 1337)]
    base_p2p_port: u16,
    /// Output directory for configs/genesis/scripts.
    #[arg(long, short, value_name = "DIR")]
    out_dir: PathBuf,
    /// Override the immutable signed block cadence in milliseconds.
    /// Leave unset to use the one-second default cadence.
    #[arg(long, value_name = "MILLISECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    block_cadence_ms: Option<u64>,
    /// Select a compiled runtime foundation for a custom network. Taira selects its
    /// public foundation automatically. Inrou guests run on the plain baseline.
    #[arg(long, value_enum, value_name = "FOUNDATION")]
    runtime_foundation: Option<NetworkFoundation>,
}
impl<T: Write> RunArgs<T> for Args {
    fn run(self, writer: &mut BufWriter<T>) -> Outcome {
        let Self {
            profile,
            private_dataspace,
            ed25519_faucet,
            peers,
            taira_max_validators,
            mldsa_validators,
            seed_file,
            chain_id,
            chain_discriminant,
            bind_host,
            public_host,
            base_api_port,
            base_p2p_port,
            out_dir,
            block_cadence_ms,
            runtime_foundation,
        } = self;
        // Hold the seed in a zeroizing guard through the fallible request
        // validation. Once validation succeeds, `NetworkOptions` takes over
        // the same custody obligation through its `Drop` implementation.
        let mut seed = seed_file.as_deref().map(read_seed_file).transpose()?;
        let sora_profile = resolve_sora_profile(profile, private_dataspace)?;
        let opts = NetworkOptions {
            sora_profile,
            peers,
            seed: seed.as_mut().map(|seed| std::mem::take(&mut **seed)),
            bind_host,
            public_host,
            base_api_port,
            base_p2p_port,
            out_dir,
            block_cadence_ms,
        };
        let signer = if ed25519_faucet {
            FaucetSigner::Ed25519
        } else {
            FaucetSigner::NetworkDefault
        };
        let foundation = runtime_foundation
            .map(NetworkFoundation::parameter)
            .transpose()?;
        generate_network_with_validators(
            &opts,
            writer,
            Some(&chain_id),
            chain_discriminant,
            signer,
            foundation,
            taira_max_validators,
            if mldsa_validators {
                iroha_crypto::Algorithm::MlDsa
            } else {
                iroha_crypto::Algorithm::BlsNormal
            },
        )?;
        if matches!(
            runtime_foundation,
            Some(NetworkFoundation::LocalTimeIronwood)
        ) {
            local_time_ironwood::write_verification_bundle(&opts.out_dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use iroha_deploy::{
        genesis::profile::{
            PUBLIC_NEXUS_CHAIN_ID, PUBLIC_TAIRA_CHAIN_ID, known_chain_discriminant_for_chain_id,
        },
        sora_network::resolve_network_chain_id,
    };

    #[derive(clap::Parser)]
    struct TestArgs {
        #[command(flatten)]
        generate: Args,
    }

    /// Write `seed` as one line to a new file under `directory` that only its owner can access:
    /// the only form in which the generator accepts a seed.
    ///
    /// `directory` is first restricted to its owner, whatever the process umask is: the reader
    /// refuses a file below a directory that another account can write.
    fn write_seed_file(directory: &Path, seed: &str) -> PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
                .expect("restrict the seed directory");
        }
        let path = directory.join("network.seed");
        let mut file =
            iroha_fs::RetainedFile::create_new_private(&path).expect("create the seed file");
        writeln!(file.file_mut(), "{seed}").expect("write the seed file");
        file.file().sync_all().expect("flush the seed file");
        file.revalidate().expect("retain the seed file");
        path
    }

    #[test]
    fn literal_seed_flag_is_rejected_by_the_parser() {
        for flag in ["--seed", "-s"] {
            let Err(error) = TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                "/tmp/kagami-sora-network-test",
                "--profile",
                "nexus",
                flag,
                "nexus-local-faucet",
            ]) else {
                panic!("{flag} must not be an accepted option");
            };
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
            assert!(!error.to_string().contains("nexus-local-faucet"));
        }
        let parsed = TestArgs::try_parse_from([
            "kagami-sora-network-test",
            "--out-dir",
            "/tmp/kagami-sora-network-test",
            "--profile",
            "nexus",
            "--seed-file",
            "/private/run/network.seed",
        ])
        .expect("the seed file option parses");
        assert_eq!(
            parsed.generate.seed_file.as_deref(),
            Some(Path::new("/private/run/network.seed"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn seed_file_loads_the_text_the_literal_gave_and_refuses_unsafe_files() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let parent = tempfile::tempdir().unwrap();
        let path = write_seed_file(parent.path(), "nexus-local-faucet");
        assert_eq!(
            read_seed_file(&path)
                .expect("owner-only seed file")
                .as_str(),
            "nexus-local-faucet"
        );

        let link = parent.path().join("network-link.seed");
        symlink(&path, &link).expect("create the seed symlink");
        // The seed itself in place of the path is a relative path, and is not repeated.
        for refused in [
            link.as_path(),
            Path::new("network.seed"),
            Path::new("nexus-local-faucet"),
        ] {
            let Err(error) = read_seed_file(refused) else {
                panic!("a linked or relative seed file is refused");
            };
            let report = error.to_string();
            assert!(report.contains("--seed-file"), "{report}");
            assert!(!report.contains("nexus-local-faucet"), "{report}");
        }

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("share the seed file");
        let Err(error) = read_seed_file(&path) else {
            panic!("a seed file that other accounts can read is refused");
        };
        let report = error.to_string();
        assert!(report.contains("--seed-file"), "{report}");
        assert!(!report.contains("nexus-local-faucet"), "{report}");
    }

    #[test]
    fn beacon_launch_cli_requires_all_explicit_native_selectors() {
        #[derive(clap::Parser)]
        struct TestArgs {
            #[command(flatten)]
            launch: ValidateBeaconLaunchArgs,
        }
        let values = [
            "validate-beacon-launch",
            "--network-dir",
            "/private/run/network",
            "--peer-index",
            "0",
            "--beacon-config",
            "/private/run/beacon/seat-1/beacon.toml",
            "--beacon-credential",
            "/private/run/beacon/seat-1/iroha-global-beacon-partial-signer-v1.norito",
        ];
        let parsed = TestArgs::try_parse_from(values).unwrap();
        assert_eq!(parsed.launch.peer_index, 0);
        for missing in [1, 3, 5, 7] {
            let mut absent = values.to_vec();
            absent.drain(missing..missing + 2);
            assert!(TestArgs::try_parse_from(absent).is_err());
        }
        let mut invalid = values;
        invalid[4] = "4";
        assert!(TestArgs::try_parse_from(invalid).is_err());
        let mut extra = values.to_vec();
        extra.extend(["--runtime-toggle", "true"]);
        assert!(TestArgs::try_parse_from(extra).is_err());
    }

    #[test]
    fn profile_selector_is_typed_and_fail_closed() {
        for (name, expected) in [
            ("sbp", SoraProfile::PrivateSbp),
            ("cbuae", SoraProfile::PrivateCbuae),
        ] {
            let parsed = TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                "/tmp/kagami-sora-network-test",
                "--profile",
                "dataspace",
                "--private-dataspace",
                name,
            ])
            .expect("parse typed private dataspace selector");
            assert_eq!(
                resolve_sora_profile(parsed.generate.profile, parsed.generate.private_dataspace)
                    .expect("resolve typed private dataspace selector"),
                expected
            );
        }
        for (name, expected) in [
            ("nexus", SoraProfile::Nexus),
            ("dataspace", SoraProfile::Dataspace),
        ] {
            let parsed = TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                "/tmp/kagami-sora-network-test",
                "--profile",
                name,
            ])
            .expect("parse Sora profile");
            assert_eq!(
                resolve_sora_profile(parsed.generate.profile, parsed.generate.private_dataspace)
                    .expect("resolve Sora profile"),
                expected
            );
        }
        assert!(
            TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                "/tmp/kagami-sora-network-test",
                "--private-dataspace",
                "cbuae",
            ])
            .is_err(),
            "a Sora network requires an explicit profile"
        );
        assert!(
            resolve_sora_profile(SoraProfileArg::Nexus, Some(PrivateDataspaceArg::Cbuae)).is_err(),
            "private dataspace selection must reject the public Nexus profile"
        );
        for retired in ["dataspaces", "public", "sora-nexus", "nexus-public"] {
            assert!(
                TestArgs::try_parse_from([
                    "kagami-sora-network-test",
                    "--out-dir",
                    "/tmp/kagami-sora-network-test",
                    "--profile",
                    retired,
                ])
                .is_err(),
                "first-release CLI must reject retired profile alias {retired}"
            );
        }
        for developer_only in [
            ["--consensus-mode", "permissioned"],
            ["--perf-profile", "10k-npos"],
            ["--extra-accounts", "1"],
        ] {
            let mut args = vec![
                "kagami-sora-network-test",
                "--out-dir",
                "/tmp/kagami-sora-network-test",
                "--profile",
                "nexus",
            ];
            args.extend(developer_only);
            assert!(
                TestArgs::try_parse_from(args).is_err(),
                "Sora networks reject developer-only option {}",
                developer_only[0]
            );
        }
    }

    #[test]
    fn ed25519_faucet_uses_the_funded_client_on_every_disposable_peer() {
        use iroha_crypto::{Algorithm, PublicKey};
        use iroha_data_model::account::AccountId;

        let parent = tempfile::tempdir().unwrap();
        let output = parent.path().join("network");
        let seed_file = write_seed_file(parent.path(), "nexus-local-faucet");
        let args = [
            "kagami-sora-network-test",
            "--out-dir",
            output.to_str().unwrap(),
            "--profile",
            "nexus",
            "--chain-discriminant",
            "369",
            "--bind-host",
            "127.0.0.1",
            "--public-host",
            "127.0.0.1",
            "--seed-file",
            seed_file.to_str().unwrap(),
        ];
        assert!(
            !TestArgs::try_parse_from(args)
                .unwrap()
                .generate
                .ed25519_faucet
        );
        let parsed = TestArgs::try_parse_from(args.into_iter().chain(["--ed25519-faucet"]))
            .expect("parse explicit Ed25519 faucet");
        parsed
            .generate
            .run(&mut BufWriter::new(Vec::new()))
            .unwrap();
        let read_config = |name: &str| {
            toml::from_str::<toml::Table>(&std::fs::read_to_string(output.join(name)).unwrap())
                .unwrap()
        };
        let client = read_config("client.toml");
        let key: PublicKey = client["account"]["public_key"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(key.algorithm(), Algorithm::Ed25519);
        let authority = AccountId::new(key).to_i105_for_discriminant(369).unwrap();
        for index in 0..4 {
            let config = read_config(&format!("peer{index}.toml"));
            let torii = &config["torii"];
            assert_eq!(
                torii["faucet"]["authority"].as_str(),
                Some(authority.as_str())
            );
            assert_ne!(
                torii["account_onboarding"]["authority"].as_str(),
                Some(authority.as_str())
            );
        }
    }

    /// Execute the signed genesis of a bundle as a starting node does, and tell whether the
    /// network selects citizen referenda.
    fn starts_with_citizen_referenda(bundle: std::path::PathBuf) -> bool {
        use iroha_config::node_config::{NodeConfigOptions, NodeFile, open_node_config};
        use iroha_core::{
            runtime::citizen_referenda_enabled, state::WorldReadOnly as _,
            sumeragi::startup::apply_genesis,
        };
        use iroha_data_model::parameter::system::ConsensusMode;
        use iroha_deploy::genesis::staging::{
            configured_initial_genesis_state, staged_genesis_chain_discriminant,
        };
        use iroha_genesis::{
            GenesisBlock, RawGenesisTransaction, validate_prepared_genesis_bundle,
        };

        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let manifest = RawGenesisTransaction::from_path(bundle.join("genesis.json"))
                    .expect("generated manifest");
                let _discriminant = staged_genesis_chain_discriminant(&manifest);
                let peer = NodeFile::Path(bundle.join("peer0.toml"));
                let (user, _) = open_node_config(peer, NodeConfigOptions::default())
                    .expect("open the generated peer config")
                    .read()
                    .expect("read the generated peer config");
                let config = user.parse().expect("generated peer config");
                let validated = validate_prepared_genesis_bundle(
                    &std::fs::read(bundle.join("genesis.signed.nrt")).expect("signed genesis"),
                    &manifest,
                    &config.genesis.public_key,
                    config.genesis.expected_hash,
                )
                .expect("the signed genesis matches its manifest");
                let genesis = GenesisBlock(validated.block().clone());
                let (state, _storage, authority) =
                    configured_initial_genesis_state(&manifest, Some(&config), &genesis)
                        .expect("the State of a new node");
                apply_genesis(&state, genesis.0, &authority, ConsensusMode::Npos, None)
                    .expect("the node applies its genesis");
                citizen_referenda_enabled(state.view().world().runtime_selection())
                    .expect("a complete selection")
            })
            .expect("spawn")
            .join()
            .expect("genesis execution")
    }

    #[test]
    fn a_network_selects_citizen_referenda_only_with_the_option() {
        let parent = tempfile::tempdir().unwrap();
        let seed_file = write_seed_file(parent.path(), "citizen-referenda-foundation");
        for option in [None, Some("citizen-referenda")] {
            let output = parent.path().join(option.unwrap_or("plain"));
            let mut args = vec![
                "kagami-sora-network-test",
                "--out-dir",
                output.to_str().unwrap(),
                "--profile",
                "nexus",
                "--bind-host",
                "127.0.0.1",
                "--public-host",
                "127.0.0.1",
                "--seed-file",
                seed_file.to_str().unwrap(),
            ];
            if let Some(foundation) = option {
                args.extend(["--runtime-foundation", foundation]);
            }
            TestArgs::try_parse_from(args)
                .expect("parse the foundation option")
                .generate
                .run(&mut BufWriter::new(Vec::new()))
                .expect("generate the network");
            assert_eq!(starts_with_citizen_referenda(output), option.is_some());
        }
    }

    #[test]
    fn disposable_time_ironwood_bundle_is_scoped_and_verifiable() {
        use iroha_core::runtime::{catalog::local_time_ironwood_genesis_v1, keyed_state};
        use iroha_core_privacy::ironwood_state_rows::IronwoodStateSchemaV1;

        let parent = tempfile::tempdir().unwrap();
        let output = parent.path().join("network");
        let generate = |chain: &str, host: &str| {
            TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                output.to_str().unwrap(),
                "--profile",
                "nexus",
                "--runtime-foundation",
                "local-time-ironwood",
                "--chain-id",
                chain,
                "--ed25519-faucet",
                "--bind-host",
                host,
                "--public-host",
                "127.0.0.1",
            ])
            .unwrap()
            .generate
            .run(&mut BufWriter::new(Vec::new()))
        };
        for chain in [PUBLIC_TAIRA_CHAIN_ID, PUBLIC_NEXUS_CHAIN_ID] {
            assert!(generate(chain, "127.0.0.1").is_err());
            assert!(!output.exists());
        }
        assert!(generate(DEFAULT_CHAIN_ID, "0.0.0.0").is_err());
        assert!(!output.exists());
        generate(DEFAULT_CHAIN_ID, "127.0.0.1").unwrap();
        let (_, selection) = local_time_ironwood_genesis_v1().unwrap();
        let schema = keyed_state::schema_digest(selection).unwrap();
        let pins: norito::json::Value = norito::json::from_json(
            &std::fs::read_to_string(output.join("ironwood-local.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            pins["schema_hash_hex"].as_str().unwrap(),
            hex::encode(schema)
        );
        assert_eq!(
            hex::decode(pins["compiled_profile_digest_hex"].as_str().unwrap())
                .unwrap()
                .len(),
            32
        );
        let bundle = std::fs::read(output.join("ironwood-state-schema.nrt")).unwrap();
        IronwoodStateSchemaV1::from_bundle(&bundle, schema).unwrap();
        assert!(!starts_with_citizen_referenda(output));
    }

    #[test]
    fn ed25519_faucet_rejects_public_chains_and_data_space_profiles_before_output() {
        let parent = tempfile::tempdir().unwrap();
        let output = parent.path().join("network");
        for (profile, chain) in [
            ("nexus", PUBLIC_TAIRA_CHAIN_ID),
            ("nexus", PUBLIC_NEXUS_CHAIN_ID),
            ("dataspace", DEFAULT_CHAIN_ID),
        ] {
            let parsed = TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                output.to_str().unwrap(),
                "--profile",
                profile,
                "--chain-id",
                chain,
                "--ed25519-faucet",
            ])
            .unwrap();
            assert!(
                parsed
                    .generate
                    .run(&mut BufWriter::new(Vec::new()))
                    .is_err()
            );
            assert!(!output.exists());
        }
    }

    #[test]
    fn mldsa_validators_require_taira_before_creating_output() {
        let parent = tempfile::tempdir().unwrap();
        let output = parent.path().join("network");
        let args = [
            "kagami-sora-network-test",
            "--out-dir",
            output.to_str().unwrap(),
            "--profile",
            "nexus",
            "--mldsa-validators",
        ];
        let parsed = TestArgs::try_parse_from(args).unwrap();
        assert!(parsed.generate.mldsa_validators);
        let error = parsed
            .generate
            .run(&mut BufWriter::new(Vec::new()))
            .unwrap_err();
        assert!(error.to_string().contains("--mldsa-validators"));
        assert!(!output.exists());
        assert!(TestArgs::try_parse_from(args.into_iter().chain(["--ed25519-faucet"])).is_err());
    }

    #[test]
    fn taira_election_ceiling_is_explicit_and_scoped_to_taira() {
        let parent = tempfile::tempdir().unwrap();
        let output = parent.path().join("network");
        let args = [
            "kagami-sora-network-test",
            "--out-dir",
            output.to_str().unwrap(),
            "--profile",
            "nexus",
        ];
        assert!(
            TestArgs::try_parse_from(args)
                .unwrap()
                .generate
                .taira_max_validators
                .is_none()
        );
        for (chain, cap) in [
            (DEFAULT_CHAIN_ID, "7"),
            (PUBLIC_TAIRA_CHAIN_ID, "1"),
            (PUBLIC_TAIRA_CHAIN_ID, "5"),
            (PUBLIC_TAIRA_CHAIN_ID, "34"),
        ] {
            let parsed = TestArgs::try_parse_from(args.into_iter().chain([
                "--chain-id",
                chain,
                "--taira-max-validators",
                cap,
            ]))
            .unwrap();
            let error = parsed
                .generate
                .run(&mut BufWriter::new(Vec::new()))
                .unwrap_err();
            assert!(error.to_string().contains("--taira-max-validators"));
            assert!(!output.exists());
        }
    }

    #[test]
    fn generator_accepts_the_canonical_taira_chain_id() {
        let parsed = TestArgs::try_parse_from([
            "kagami-sora-network-test",
            "--out-dir",
            "/tmp/kagami-sora-network-test",
            "--profile",
            "nexus",
            "--chain-id",
            PUBLIC_TAIRA_CHAIN_ID,
        ])
        .expect("parse explicit Taira chain id");
        assert_eq!(
            resolve_network_chain_id(Some(&parsed.generate.chain_id))
                .expect("resolve explicit Taira chain id"),
            PUBLIC_TAIRA_CHAIN_ID
        );
        assert!(resolve_network_chain_id(Some("   ")).is_err());
        assert!(resolve_network_chain_id(Some("iroha3-taira")).is_err());
        assert!(resolve_network_chain_id(Some("iroha3-nexus")).is_err());
        assert!(resolve_network_chain_id(Some("cbdc16")).is_err());
        assert!(
            resolve_network_chain_id(Some(PUBLIC_NEXUS_CHAIN_ID))
                .expect_err("a generated network cannot impersonate mainnet")
                .to_string()
                .contains("operator")
        );
        for padded in [
            format!(" {PUBLIC_TAIRA_CHAIN_ID}"),
            format!("{PUBLIC_TAIRA_CHAIN_ID} "),
            format!("{PUBLIC_TAIRA_CHAIN_ID}\n"),
            format!("\t{PUBLIC_TAIRA_CHAIN_ID}"),
        ] {
            assert!(
                resolve_network_chain_id(Some(&padded)).is_err(),
                "padded chain identity must fail rather than normalize: {padded:?}"
            );
        }
    }

    #[test]
    fn public_chain_prefix_conflicts_leave_no_partial_output() {
        let parent = tempfile::tempdir().expect("create public-chain validation parent");
        let private = iroha_fs::PrivateDirectory::open_or_create(parent.path().join("private"))
            .expect("create private public-chain validation parent");
        for (index, chain) in [PUBLIC_TAIRA_CHAIN_ID, PUBLIC_NEXUS_CHAIN_ID]
            .into_iter()
            .enumerate()
        {
            let output = private.path().join(format!("conflict{index}"));
            let wrong = known_chain_discriminant_for_chain_id(chain)
                .unwrap()
                .wrapping_add(1)
                .to_string();
            let parsed = TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                output.to_str().unwrap(),
                "--chain-id",
                chain,
                "--chain-discriminant",
                &wrong,
                "--profile",
                "nexus",
            ])
            .expect("parse typed public-chain prefix conflict");
            assert!(
                parsed
                    .generate
                    .run(&mut BufWriter::new(Vec::new()))
                    .is_err()
            );
            assert!(
                !output.exists(),
                "invalid public prefix must not create output"
            );
        }
        assert!(
            TestArgs::try_parse_from([
                "kagami-sora-network-test",
                "--out-dir",
                "/tmp/unused-chain-prefix-test",
                "--profile",
                "nexus",
                "--chain-discriminant",
                "65536",
            ])
            .is_err()
        );
    }
}
