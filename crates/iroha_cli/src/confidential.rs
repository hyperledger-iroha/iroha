//! Confidential asset CLI helpers (wallet/offline tooling).
use crate::{Run, RunContext};
use base64::Engine as _;
use clap::Subcommand;
use eyre::{Context, Result};
use hex::encode as hex_encode;
use iroha_crypto::{ConfidentialKeyset, derive_keyset_from_slice};
use rand::{rand_core::TryCryptoRng, rngs::SysRng};
use std::path::PathBuf;
use zeroize::Zeroizing;
/// Confidential CLI subcommands.
#[derive(Subcommand, Debug)]
pub enum Command {
    /// Derive confidential key hierarchy (nk/ivk/ovk/fvk) from a spend key.
    CreateKeys(CreateKeysArgs),
    /// Inspect the confidential gas schedule.
    #[command(subcommand)]
    Gas(GasCommand),
}
impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Command::CreateKeys(args) => args.run(context),
            Command::Gas(cmd) => cmd.run(context),
        }
    }
}
/// Arguments for the `create-keys` command.
#[derive(clap::Args, Debug)]
pub struct CreateKeysArgs {
    /// Absolute path to an owner-only file (mode 0600) holding the 32-byte spend key as 64 hex
    /// digits (if omitted, a random key is generated).
    #[arg(long, value_name = "PATH")]
    seed_file: Option<PathBuf>,
    /// Write the derived keyset JSON, spend key included, to a new owner-only file.
    #[arg(long, value_name = "PATH")]
    output: Option<PathBuf>,
    /// Do not print the generated JSON to stdout.
    #[arg(long)]
    quiet: bool,
}
impl CreateKeysArgs {
    fn parse_seed(&self) -> Result<([u8; 32], bool)> {
        self.parse_seed_with_rng(&mut SysRng)
    }
    fn parse_seed_with_rng<R: TryCryptoRng>(&self, rng: &mut R) -> Result<([u8; 32], bool)> {
        if let Some(path) = &self.seed_file {
            let seed = crate::operator_key::load_hex_secret_file::<32>(path)
                .wrap_err("invalid --seed-file")?;
            Ok((*seed, false))
        } else {
            let mut seed = [0_u8; 32];
            rng.try_fill_bytes(&mut seed).map_err(|error| {
                eyre::eyre!("failed to generate random confidential spend key: {error}")
            })?;
            Ok((seed, true))
        }
    }
}
impl Run for CreateKeysArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let (spend_key, random_generated) = self.parse_seed()?;
        let spend_key = Zeroizing::new(spend_key);
        let keyset = derive_keyset_from_slice(spend_key.as_ref())
            .wrap_err("failed to derive confidential key hierarchy")?;
        let json = render_keyset_json(&keyset, random_generated);
        let json_string =
            norito::json::to_json_pretty(&json).map_err(|err| eyre::eyre!(err.to_string()))?;
        if let Some(path) = &self.output {
            crate::crypto::write_new_secret_file(path, json_string.as_bytes())
                .with_context(|| format!("failed to write keyset JSON to {}", path.display()))?;
            context.println(format!(
                "Wrote confidential keyset JSON to {}",
                path.display()
            ))?;
        }
        if !self.quiet {
            context.print_data(&json)?;
        }
        Ok(())
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum GasCommand {
    /// Fetch the current confidential gas schedule.
    Get,
}
impl Run for GasCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            GasCommand::Get => {
                let operator_key_pair = context.operator_key_pair().cloned().ok_or_else(|| {
                    eyre::eyre!("confidential gas read requires --operator-private-key-file")
                })?;
                let operator = iroha::blocking::OperatorClient::from_client(
                    context
                        .client_from_config()?
                        .operator_client(operator_key_pair)?,
                )?;
                let schedule = operator
                    .configuration()
                    .get()
                    .wrap_err("failed to fetch confidential gas schedule")?
                    .confidential_gas;
                context.println(format!("proof_base: {}", schedule.proof_base))?;
                context.println(format!("per_public_input: {}", schedule.per_public_input))?;
                context.println(format!("per_proof_byte: {}", schedule.per_proof_byte))?;
                context.println(format!("per_nullifier: {}", schedule.per_nullifier))?;
                context.println(format!("per_commitment: {}", schedule.per_commitment))?;
                Ok(())
            }
        }
    }
}
fn render_keyset_json(keyset: &ConfidentialKeyset, random_generated: bool) -> norito::json::Value {
    let encoder = base64::engine::general_purpose::STANDARD;
    let sk_hex = hex_encode(keyset.spend_key());
    let nk_hex = hex_encode(keyset.nullifier_key());
    let ivk_hex = hex_encode(keyset.incoming_view_key());
    let ovk_hex = hex_encode(keyset.outgoing_view_key());
    let fvk_hex = hex_encode(keyset.full_view_key());
    let sk_b64 = encoder.encode(keyset.spend_key());
    let nk_b64 = encoder.encode(keyset.nullifier_key());
    let ivk_b64 = encoder.encode(keyset.incoming_view_key());
    let ovk_b64 = encoder.encode(keyset.outgoing_view_key());
    let fvk_b64 = encoder.encode(keyset.full_view_key());
    norito::json::object([
        (
            "generated_random",
            norito::json::Value::from(random_generated),
        ),
        ("spend_key_hex", norito::json::Value::from(sk_hex)),
        ("spend_key_b64", norito::json::Value::from(sk_b64)),
        ("nullifier_key_hex", norito::json::Value::from(nk_hex)),
        ("nullifier_key_b64", norito::json::Value::from(nk_b64)),
        ("incoming_view_key_hex", norito::json::Value::from(ivk_hex)),
        ("incoming_view_key_b64", norito::json::Value::from(ivk_b64)),
        ("outgoing_view_key_hex", norito::json::Value::from(ovk_hex)),
        ("outgoing_view_key_b64", norito::json::Value::from(ovk_b64)),
        ("full_view_key_hex", norito::json::Value::from(fvk_hex)),
        ("full_view_key_b64", norito::json::Value::from(fvk_b64)),
    ])
    .expect("static entries")
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha::{
        config::Config,
        crypto::{Algorithm, KeyPair},
        data_model::prelude::*,
    };
    use iroha_i18n::{Bundle, Language, Localizer};
    use iroha_model_base::chain::ChainId;
    use iroha_model_base::metadata::Metadata;
    use norito::json::{self, JsonSerialize};
    use rand::rand_core::{TryCryptoRng, TryRng};
    use std::fmt::{self, Display};
    use url::Url;
    struct FailingConfidentialSeedRng;
    #[derive(Debug)]
    struct FailingConfidentialSeedRngError;
    impl std::error::Error for FailingConfidentialSeedRngError {}
    impl fmt::Display for FailingConfidentialSeedRngError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("failing confidential spend-key RNG")
        }
    }
    impl TryRng for FailingConfidentialSeedRng {
        type Error = FailingConfidentialSeedRngError;
        fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
            Err(FailingConfidentialSeedRngError)
        }
        fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
            Err(FailingConfidentialSeedRngError)
        }
        fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> std::result::Result<(), Self::Error> {
            Err(FailingConfidentialSeedRngError)
        }
    }
    impl TryCryptoRng for FailingConfidentialSeedRng {}
    /// Write `text` to a new owner-only file in `directory` and return its path.
    fn secret_file(directory: &std::path::Path, name: &str, text: &str) -> PathBuf {
        let path = directory.join(name);
        crate::operator_key::write_private_test_file(&path, text.as_bytes());
        path
    }
    #[test]
    fn render_keyset_json_contains_expected_fields() {
        let keyset = derive_keyset_from_slice(&[0xAA; 32]).expect("length ok");
        let json = render_keyset_json(&keyset, false);
        let value = json::to_value(&json).expect("serialize");
        let object = value.as_object().expect("object");
        assert!(object.contains_key("spend_key_hex"));
        assert!(object.contains_key("nullifier_key_b64"));
    }
    struct TestContext {
        cfg: Config,
        printed: Vec<norito::json::Value>,
        lines: Vec<String>,
        i18n: Localizer,
    }
    fn fixture_key_pair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("fixture seed must derive a valid keypair")
    }
    impl TestContext {
        fn new() -> Self {
            let key_pair = fixture_key_pair(0xA5);
            let account_id = AccountId::new(key_pair.public_key().clone());
            let cfg = Config {
                chain: ChainId::from("00000000-0000-0000-0000-000000000000"),
                network_id:
                    "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
                        .parse()
                        .expect("network id"),
                account: account_id,
                account_chain_discriminant:
                    iroha_config::parameters::defaults::common::chain_discriminant(),
                key_pair,
                basic_auth: None,
                api_token: None,
                http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
                torii_api_url: Url::parse("http://127.0.0.1/").unwrap(),
                torii_request_timeout: iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT,
                transaction_ttl: iroha::config::DEFAULT_TRANSACTION_TIME_TO_LIVE,
                transaction_status_timeout: iroha::config::DEFAULT_TRANSACTION_STATUS_TIMEOUT,
                transaction_add_nonce: iroha::config::DEFAULT_TRANSACTION_NONCE,
                sorafs_alias_cache: crate::config_utils::default_alias_cache_policy(),
                sorafs_anonymity_policy: crate::config_utils::default_anonymity_policy(),
                sorafs_rollout_phase: crate::config_utils::default_rollout_phase(),
            };
            Self {
                cfg,
                printed: Vec::new(),
                lines: Vec::new(),
                i18n: Localizer::new(Bundle::Cli, Language::English),
            }
        }
    }
    #[test]
    fn fixture_key_pair_uses_checked_seed_derivation() {
        assert_eq!(fixture_key_pair(0xA6).algorithm(), Algorithm::Ed25519);
        assert!(
            KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
            "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
        );
    }
    impl RunContext for TestContext {
        fn config(&self) -> &Config {
            &self.cfg
        }
        fn transaction_metadata(&self) -> Option<&Metadata> {
            None
        }
        fn input_instructions(&self) -> bool {
            false
        }
        fn output_instructions(&self) -> bool {
            false
        }
        fn i18n(&self) -> &Localizer {
            &self.i18n
        }
        fn print_data<T>(&mut self, data: &T) -> Result<()>
        where
            T: JsonSerialize + ?Sized,
        {
            self.printed.push(norito::json::to_value(data)?);
            Ok(())
        }
        fn println(&mut self, data: impl Display) -> Result<()> {
            self.lines.push(data.to_string());
            Ok(())
        }
    }
    #[test]
    fn confidential_gas_read_requires_explicit_operator_authority() {
        let mut context = TestContext::new();
        let error = GasCommand::Get
            .run(&mut context)
            .expect_err("configuration reads require an operator key");
        assert!(format!("{error:#}").contains("--operator-private-key-file"));
        assert!(context.printed.is_empty());
        assert!(context.lines.is_empty());
    }
    #[test]
    fn create_keys_with_seed_outputs_expected_hex() {
        let (_guard, directory) = crate::operator_key::private_test_directory();
        let seed_hex = "11".repeat(32);
        let args = CreateKeysArgs {
            seed_file: Some(secret_file(&directory, "spend.seed", &seed_hex)),
            output: None,
            quiet: false,
        };
        let mut ctx = TestContext::new();
        args.run(&mut ctx).expect("run command");
        assert_eq!(ctx.printed.len(), 1);
        let value = ctx.printed.pop().unwrap();
        let object = value.as_object().expect("object");
        assert_eq!(
            object
                .get("spend_key_hex")
                .and_then(|v| v.as_str())
                .expect("hex"),
            seed_hex
        );
        assert_eq!(
            object
                .get("spend_key_b64")
                .and_then(|v| v.as_str())
                .map(|s| base64::engine::general_purpose::STANDARD.decode(s).unwrap())
                .unwrap(),
            hex::decode(seed_hex).unwrap()
        );
    }
    #[test]
    fn create_keys_output_is_owner_only_and_never_overwritten() {
        let (_guard, dir) = crate::operator_key::private_test_directory();
        let path = dir.join("keyset.json");
        let args = |seed: &str| CreateKeysArgs {
            seed_file: Some(secret_file(
                &dir,
                &format!("spend-{seed}.seed"),
                &seed.repeat(32),
            )),
            output: Some(path.clone()),
            quiet: true,
        };
        args("11")
            .run(&mut TestContext::new())
            .expect("run command");
        let written = std::fs::read_to_string(&path).expect("keyset file");
        assert!(
            written.contains(&"11".repeat(32)),
            "the file holds the spend key"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "keyset file must be owner-only");
        }
        assert!(
            args("22").run(&mut TestContext::new()).is_err(),
            "an existing keyset file must not be overwritten"
        );
        assert_eq!(std::fs::read_to_string(&path).expect("kept"), written);
    }
    #[test]
    fn create_keys_with_invalid_seed_returns_error_without_output() {
        let (_guard, directory) = crate::operator_key::private_test_directory();
        for (name, text) in [
            ("short.seed", "deadbeef".to_owned()),
            ("long.seed", "11".repeat(33)),
            ("not-hex.seed", "zz".repeat(32)),
            ("prefixed.seed", format!("0x{}", "11".repeat(32))),
        ] {
            let args = CreateKeysArgs {
                seed_file: Some(secret_file(&directory, name, &text)),
                output: None,
                quiet: false,
            };
            let mut ctx = TestContext::new();
            let err = args.run(&mut ctx).expect_err("invalid seed should fail");
            let report = format!("{err:#}");
            assert!(report.contains("--seed-file"), "{report}");
            assert!(report.contains("exactly 64 hexadecimal digits"), "{report}");
            assert!(ctx.printed.is_empty());
            assert!(ctx.lines.is_empty());
        }
    }
    #[test]
    fn create_keys_seed_is_read_only_from_an_owner_only_file() {
        use clap::Parser as _;

        let literal = crate::Args::try_parse_from([
            "iroha",
            "app",
            "confidential",
            "create-keys",
            "--seed-hex",
            "11",
        ])
        .expect_err("the spend key is never accepted as an argument");
        assert_eq!(literal.kind(), clap::error::ErrorKind::UnknownArgument);
        crate::Args::try_parse_from([
            "iroha",
            "app",
            "confidential",
            "create-keys",
            "--seed-file",
            "/secrets/spend.seed",
        ])
        .expect("the spend key is named by a file path");

        let (_guard, directory) = crate::operator_key::private_test_directory();
        let seed = secret_file(&directory, "spend.seed", &"11".repeat(32));
        let run = |seed_file: PathBuf| {
            CreateKeysArgs {
                seed_file: Some(seed_file),
                output: None,
                quiet: true,
            }
            .run(&mut TestContext::new())
        };
        run(seed.clone()).expect("exact owner-only seed file");
        let error = run(PathBuf::from("spend.seed")).expect_err("a relative path is refused");
        assert!(format!("{error:#}").contains("--seed-file"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let link = directory.join("link.seed");
            std::os::unix::fs::symlink(&seed, &link).expect("link to the seed file");
            assert!(run(link).is_err(), "a link to the seed file is refused");
            std::fs::set_permissions(&seed, std::fs::Permissions::from_mode(0o644))
                .expect("loosen seed file permissions");
            let error = run(seed).expect_err("a seed file that others can read is refused");
            assert!(format!("{error:#}").contains("mode 0400 or 0600"));
        }
    }
    #[test]
    fn create_keys_random_reports_rng_failure() {
        let args = CreateKeysArgs {
            seed_file: None,
            output: None,
            quiet: false,
        };
        let mut rng = FailingConfidentialSeedRng;
        let error = args
            .parse_seed_with_rng(&mut rng)
            .expect_err("random spend-key generation should fail when entropy fails");
        let message = format!("{error:?}");
        assert!(message.contains("failed to generate random confidential spend key"));
        assert!(message.contains("failing confidential spend-key RNG"));
    }
}
