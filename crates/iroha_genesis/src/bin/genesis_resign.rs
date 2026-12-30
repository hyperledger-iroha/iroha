//! Re-sign a Norito-framed genesis block with the configured genesis key.
use eyre::{Result, eyre};
use iroha_crypto::{Algorithm, KeyPair, PrivateKey, SignatureOf, secret_file};
use iroha_data_model::block::{BlockSignature, SignedBlock};
use std::{env, fs, path::PathBuf};
fn main() -> Result<()> {
    iroha_genesis::init_instruction_registry();
    let args = Args::parse()?;
    let key_pair = args.load_key_pair()?;
    let block = iroha_genesis::read_signed_genesis(&args.input)?;
    let resigned = resign_block(&block, &key_pair)?;
    let framed = resigned.encode_wire()?;
    if framed.len() > iroha_genesis::SIGNED_GENESIS_MAX_BYTES_V1 {
        return Err(eyre!(
            "re-signed genesis body is {} bytes, exceeding the {}-byte first-release limit",
            framed.len(),
            iroha_genesis::SIGNED_GENESIS_MAX_BYTES_V1
        ));
    }
    fs::write(&args.output, framed)?;
    println!(
        "event=genesis_resign input={} output={} signer={} old_signatures={} new_signatures=1",
        args.input.display(),
        args.output.display(),
        key_pair.public_key(),
        block.signatures().count()
    );
    Ok(())
}
struct Args {
    input: PathBuf,
    output: PathBuf,
    private_key_file: Option<PathBuf>,
    seed_file: Option<PathBuf>,
    algorithm: Algorithm,
}
impl Args {
    fn parse() -> Result<Self> {
        Self::parse_from(env::args().skip(1))
    }
    /// Parse the arguments after the program name.
    ///
    /// The signing key and its seed are named only by file path: an argument value is readable
    /// by every local account through the process list.
    fn parse_from(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut input = None;
        let mut output = None;
        let mut private_key_file = None;
        let mut seed_file = None;
        let mut algorithm = Algorithm::default();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--input" => input = Some(next_value(&mut args, "--input")?.into()),
                "--output" => output = Some(next_value(&mut args, "--output")?.into()),
                "--private-key-file" => {
                    private_key_file = Some(next_value(&mut args, "--private-key-file")?.into());
                }
                "--seed-file" => seed_file = Some(next_value(&mut args, "--seed-file")?.into()),
                "--algorithm" => {
                    algorithm = next_value(&mut args, "--algorithm")?
                        .parse()
                        .map_err(|err| eyre!("invalid --algorithm: {err}"))?;
                }
                "-h" | "--help" => {
                    print_help();
                    std::process::exit(0);
                }
                other => return Err(unknown_argument(other)),
            }
        }
        if private_key_file.is_some() == seed_file.is_some() {
            return Err(eyre!(
                "pass exactly one of --private-key-file or --seed-file"
            ));
        }
        Ok(Self {
            input: input.ok_or_else(|| eyre!("missing --input"))?,
            output: output.ok_or_else(|| eyre!("missing --output"))?,
            private_key_file,
            seed_file,
            algorithm,
        })
    }
    /// Load the genesis key from the one owner-only file the arguments name.
    ///
    /// `--private-key-file` holds the private key of `--algorithm` as lowercase hexadecimal
    /// digits without a prefix, so that one key encoding has one spelling, and `--seed-file`
    /// holds the seed text, each on one line. Both are read under the custody rule of
    /// [`secret_file`].
    fn load_key_pair(&self) -> Result<KeyPair> {
        match (&self.private_key_file, &self.seed_file) {
            (Some(path), None) => {
                let hex = secret_file::read_line(path)
                    .map_err(|error| eyre!("invalid --private-key-file: {error}"))?;
                // `PrivateKey::from_hex` would also take a `0x` prefix and upper-case digits.
                if !hex
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
                {
                    return Err(eyre!(
                        "invalid --private-key-file: the key must be lowercase hexadecimal digits without a prefix"
                    ));
                }
                // The decoder's own error may describe a digit of the key, so it is not shown.
                let private_key =
                    PrivateKey::from_hex(self.algorithm, hex.as_str()).map_err(|_| {
                        eyre!(
                            "invalid --private-key-file: not the hexadecimal private key of {}",
                            self.algorithm
                        )
                    })?;
                KeyPair::from_private_key(private_key)
                    .map_err(|err| eyre!("derive genesis key pair from private key: {err}"))
            }
            (None, Some(path)) => {
                let seed = secret_file::read_line(path)
                    .map_err(|error| eyre!("invalid --seed-file: {error}"))?;
                KeyPair::try_from_seed(seed.as_bytes().to_vec(), self.algorithm)
                    .map_err(|err| eyre!("derive seeded genesis key pair: {err}"))
            }
            _ => unreachable!("validated by Args::parse_from"),
        }
    }
}
/// The error for an argument the parser does not accept.
///
/// The key and the seed are accepted only as files, so a `--flag=value` or a bare word may be
/// key material: the error names the flag and never repeats a value.
fn unknown_argument(argument: &str) -> eyre::Report {
    if !argument.starts_with('-') {
        return eyre!("unexpected positional argument");
    }
    let flag = argument.split_once('=').map_or(argument, |(flag, _)| flag);
    eyre!("unknown argument: {flag}")
}
fn next_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String> {
    args.next()
        .ok_or_else(|| eyre!("{flag} requires a value"))
        .and_then(|value| {
            if value.is_empty() {
                Err(eyre!("{flag} requires a non-empty value"))
            } else {
                Ok(value)
            }
        })
}
fn print_help() {
    println!(
        "Usage: genesis_resign --input genesis.signed.nrt --output fixed.nrt \\
         (--seed-file PATH | --private-key-file PATH) [--algorithm ALGO] (default: {})\n\
         PATH is absolute and names a file that only its owner can access (mode 0600 or 0400). \
         It holds one line: the seed text, or the private key of ALGO as lowercase hexadecimal \
         digits without a prefix.",
        Algorithm::default()
    );
}
fn validate_resignable_genesis(block: &SignedBlock) -> Result<()> {
    if !block.header().is_genesis() {
        return Err(eyre!("refusing to re-sign a non-genesis block"));
    }
    if !block.has_results() {
        return Err(eyre!(
            "refusing to re-sign a resultless genesis proposal; materialize execution results first"
        ));
    }
    block
        .validate_output_merkle_cache()
        .map_err(|error| eyre!("invalid genesis execution outputs: {error}"))?;
    if block.output_results().any(|result| result.is_err()) {
        return Err(eyre!(
            "refusing to re-sign genesis containing rejected execution results"
        ));
    }
    let result_count = block.execution_outputs().len();
    let minimum_committed_fragments = u64::try_from(result_count)
        .map_err(|_| eyre!("genesis result count exceeds the canonical u64 range"))?;
    let actual_committed_fragments = block
        .committed_fragment_count()
        .ok_or_else(|| eyre!("genesis execution result is missing its committed fragment count"))?;
    if actual_committed_fragments < minimum_committed_fragments {
        return Err(eyre!(
            "refusing to re-sign genesis with committed fragment count {actual_committed_fragments}; minimum {minimum_committed_fragments} for {result_count} successful result rows"
        ));
    }
    Ok(())
}
fn resign_block(block: &SignedBlock, key_pair: &KeyPair) -> Result<SignedBlock> {
    validate_resignable_genesis(block)?;
    let mut resigned = block.clone();
    let signature = BlockSignature::new(
        0,
        SignatureOf::try_from_hash(key_pair.private_key(), resigned.hash())
            .map_err(|error| eyre!("sign canonical genesis block: {error}"))?,
    );
    resigned
        .replace_signatures(iroha_data_model::block::BlockSignatures::try_from_iter([
            signature,
        ])?)
        .map_err(|error| eyre!("replace genesis signatures: {error}"))?;
    Ok(resigned)
}
#[cfg(test)]
mod tests {
    use super::{Args, resign_block};
    use iroha_crypto::KeyPair;
    #[cfg(unix)]
    use iroha_crypto::{Algorithm, PrivateKey};
    use iroha_data_model::{
        account::AccountId,
        block::{
            SignedBlock,
            consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES,
            execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
            output_budget::ExecutionOutputLimits,
        },
        transaction::{FeePaymentIntent, TransactionBuilder, TransactionResult},
        trigger::DataTriggerSequence,
    };
    /// Sign a one-transaction genesis proposal with `key`.
    fn genesis_proposal(key: &KeyPair) -> SignedBlock {
        let authority = AccountId::new(key.public_key().clone());
        let transaction = TransactionBuilder::new_genesis(
            authority,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .sign(key.private_key());
        SignedBlock::genesis(vec![transaction], key.private_key(), None, None)
    }
    /// Attach one successful network output with `committed_fragment_count`.
    fn attach_successful_output(block: &mut SignedBlock, committed_fragment_count: u64) {
        block
            .set_execution_outputs(
                vec![ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                    input_index: 0,
                    result: TransactionResult::new(Ok(DataTriggerSequence::default())),
                    completions: Vec::new(),
                })],
                committed_fragment_count,
                std::collections::BTreeMap::default(),
                Vec::new(),
                iroha_data_model::nexus::AxtPolicySnapshot::default(),
                std::collections::BTreeSet::default(),
                &ExecutionOutputLimits {
                    max_outputs: 16,
                    max_output_bytes: 1024 * 1024,
                    max_total_output_bytes: 4 * 1024 * 1024,
                    max_executed_wire_bytes: MAX_EXECUTED_BLOCK_WIRE_BYTES,
                },
            )
            .expect("attach executed genesis result");
    }
    /// Hexadecimal Ed25519 private key of the key-file fixtures.
    const FIXTURE_KEY_HEX: &str =
        "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
    /// Seed text of the seed-file fixtures.
    const FIXTURE_SEED: &str = "genesis-resign-fixture-seed";
    fn parse(arguments: &[&str]) -> eyre::Result<Args> {
        Args::parse_from(arguments.iter().map(|argument| (*argument).to_owned()))
    }
    /// Arguments for an Ed25519 key that name the given key file or seed file.
    #[cfg(unix)]
    fn args_with(
        private_key_file: Option<&std::path::Path>,
        seed_file: Option<&std::path::Path>,
    ) -> Args {
        Args {
            input: "genesis.signed.nrt".into(),
            output: "fixed.nrt".into(),
            private_key_file: private_key_file.map(std::path::Path::to_path_buf),
            seed_file: seed_file.map(std::path::Path::to_path_buf),
            algorithm: Algorithm::Ed25519,
        }
    }
    /// Write `contents` to `path` and give the file `mode`.
    ///
    /// Its directory is first restricted to its owner, whatever the process umask is: the
    /// reader refuses a file below a directory that another account can write.
    #[cfg(unix)]
    fn write_with_mode(path: &std::path::Path, contents: &[u8], mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(
            path.parent().expect("key fixture directory"),
            std::fs::Permissions::from_mode(0o700),
        )
        .expect("restrict key fixture directory");
        std::fs::write(path, contents).expect("write key fixture");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .expect("set key fixture permissions");
    }
    #[test]
    fn literal_key_and_seed_flags_are_rejected_by_the_parser() {
        for (flag, value) in [("--private-key", FIXTURE_KEY_HEX), ("--seed", FIXTURE_SEED)] {
            let Err(error) = parse(&["--input", "in.nrt", "--output", "out.nrt", flag, value])
            else {
                panic!("{flag} must not be an accepted argument");
            };
            let report = error.to_string();
            assert_eq!(report, format!("unknown argument: {flag}"));
            assert!(!report.contains(value));
            let joined = format!("{flag}={value}");
            let Err(error) = parse(&["--input", "in.nrt", "--output", "out.nrt", joined.as_str()])
            else {
                panic!("{flag}=VALUE must not be an accepted argument");
            };
            let report = error.to_string();
            assert_eq!(report, format!("unknown argument: {flag}"));
            assert!(!report.contains(value));
            let Err(error) = parse(&["--input", "in.nrt", "--output", "out.nrt", value]) else {
                panic!("a bare key or seed must not be an accepted argument");
            };
            let report = error.to_string();
            assert_eq!(report, "unexpected positional argument");
            assert!(!report.contains(value));
        }
        for flag in ["--private-key-file", "--seed-file"] {
            let args = parse(&[
                "--input",
                "in.nrt",
                "--output",
                "out.nrt",
                flag,
                "/keys/genesis",
            ])
            .expect("a key file flag parses");
            assert_eq!(
                args.private_key_file.is_some(),
                flag == "--private-key-file"
            );
            assert_eq!(args.seed_file.is_some(), flag == "--seed-file");
        }
        let neither_or_both: [&[&str]; 2] = [
            &["--input", "in.nrt", "--output", "out.nrt"],
            &[
                "--input",
                "in.nrt",
                "--output",
                "out.nrt",
                "--private-key-file",
                "/keys/genesis",
                "--seed-file",
                "/keys/seed",
            ],
        ];
        for sources in neither_or_both {
            let Err(error) = parse(sources) else {
                panic!("exactly one key file is required");
            };
            assert!(
                error
                    .to_string()
                    .contains("exactly one of --private-key-file or --seed-file")
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn owner_only_key_file_loads_the_key_the_literal_hex_gave() {
        let directory = tempfile::tempdir().expect("create key directory");
        let path = directory.path().join("genesis.private_key");
        let expected = KeyPair::from_private_key(
            PrivateKey::from_hex(Algorithm::Ed25519, FIXTURE_KEY_HEX).expect("fixture key"),
        )
        .expect("fixture key pair");
        for body in [FIXTURE_KEY_HEX.to_owned(), format!("{FIXTURE_KEY_HEX}\n")] {
            write_with_mode(&path, body.as_bytes(), 0o600);
            let loaded = args_with(Some(path.as_path()), None)
                .load_key_pair()
                .expect("owner-only key file loads");
            assert_eq!(loaded.public_key(), expected.public_key());
            assert_eq!(loaded.private_key(), expected.private_key());
        }
        for body in [
            format!(" {FIXTURE_KEY_HEX}"),
            format!("{FIXTURE_KEY_HEX}\n\n"),
            FIXTURE_KEY_HEX[2..].to_owned(),
            FIXTURE_KEY_HEX.replace('5', "g"),
            format!("0x{FIXTURE_KEY_HEX}"),
            FIXTURE_KEY_HEX.to_uppercase(),
        ] {
            write_with_mode(&path, body.as_bytes(), 0o600);
            let Err(error) = args_with(Some(path.as_path()), None).load_key_pair() else {
                panic!("a key file that is not one exact hexadecimal key is refused");
            };
            let report = format!("{error:#}");
            assert!(report.contains("--private-key-file"), "{report}");
            assert!(!report.contains("a5a5"), "{report}");
        }
    }
    #[cfg(unix)]
    #[test]
    fn owner_only_seed_file_derives_the_key_the_literal_seed_gave() {
        let directory = tempfile::tempdir().expect("create seed directory");
        let path = directory.path().join("genesis.seed");
        let expected = KeyPair::try_from_seed(FIXTURE_SEED.as_bytes().to_vec(), Algorithm::Ed25519)
            .expect("fixture seed");
        for body in [FIXTURE_SEED.to_owned(), format!("{FIXTURE_SEED}\n")] {
            write_with_mode(&path, body.as_bytes(), 0o600);
            let loaded = args_with(None, Some(path.as_path()))
                .load_key_pair()
                .expect("owner-only seed file loads");
            assert_eq!(loaded.public_key(), expected.public_key());
            assert_eq!(loaded.private_key(), expected.private_key());
        }
        let mut block = genesis_proposal(&KeyPair::random());
        attach_successful_output(&mut block, 1);
        let from_file = resign_block(
            &block,
            &args_with(None, Some(path.as_path()))
                .load_key_pair()
                .expect("owner-only seed file loads"),
        )
        .expect("re-sign with the key from the file");
        let from_literal = resign_block(&block, &expected).expect("re-sign with the literal seed");
        assert!(
            from_file == from_literal,
            "the key from the seed file signs exactly as the literal seed did"
        );
    }
    #[cfg(unix)]
    #[test]
    fn shared_linked_and_relative_key_files_are_refused() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().expect("create key directory");
        let key = directory.path().join("genesis.private_key");
        let seed = directory.path().join("genesis.seed");
        write_with_mode(&key, FIXTURE_KEY_HEX.as_bytes(), 0o600);
        write_with_mode(&seed, FIXTURE_SEED.as_bytes(), 0o600);
        let key_link = directory.path().join("genesis-link.private_key");
        let seed_link = directory.path().join("genesis-link.seed");
        symlink(&key, &key_link).expect("create key symlink");
        symlink(&seed, &seed_link).expect("create seed symlink");
        let relative = std::path::Path::new("genesis.private_key");
        for (args, flag) in [
            (
                args_with(Some(key_link.as_path()), None),
                "--private-key-file",
            ),
            (args_with(None, Some(seed_link.as_path())), "--seed-file"),
            (args_with(Some(relative), None), "--private-key-file"),
            (args_with(None, Some(relative)), "--seed-file"),
        ] {
            let Err(error) = args.load_key_pair() else {
                panic!("a linked or relative {flag} is refused");
            };
            assert!(format!("{error:#}").contains(flag));
        }
        write_with_mode(&key, FIXTURE_KEY_HEX.as_bytes(), 0o644);
        write_with_mode(&seed, FIXTURE_SEED.as_bytes(), 0o644);
        for (args, flag) in [
            (args_with(Some(key.as_path()), None), "--private-key-file"),
            (args_with(None, Some(seed.as_path())), "--seed-file"),
        ] {
            let Err(error) = args.load_key_pair() else {
                panic!("a {flag} that other accounts can read is refused");
            };
            let report = format!("{error:#}");
            assert!(report.contains(flag), "{report}");
            assert!(!report.contains(FIXTURE_SEED), "{report}");
        }
        write_with_mode(&key, FIXTURE_KEY_HEX.as_bytes(), 0o600);
        args_with(Some(key.as_path()), None)
            .load_key_pair()
            .expect("the owner-only key file loads again");
    }
    #[test]
    fn resign_preserves_the_exact_genesis_body() {
        let original_key = KeyPair::random();
        let replacement_key = KeyPair::random();
        let mut block = genesis_proposal(&original_key);
        attach_successful_output(&mut block, 3);
        assert!(block.has_results());
        let resigned = resign_block(&block, &replacement_key).expect("re-sign genesis");
        assert_eq!(resigned.payload(), block.payload());
        assert_eq!(resigned.has_results(), block.has_results());
        assert_eq!(resigned.committed_fragment_count(), Some(3));
        let signatures = resigned.signatures().collect::<Vec<_>>();
        assert_eq!(signatures.len(), 1);
        signatures[0]
            .signature()
            .verify_hash(replacement_key.public_key(), resigned.hash())
            .expect("replacement signature verifies");
    }
    #[test]
    fn resign_rejects_resultless_genesis_proposal() {
        let original_key = KeyPair::random();
        let replacement_key = KeyPair::random();
        let proposal = genesis_proposal(&original_key);
        let error = resign_block(&proposal, &replacement_key)
            .expect_err("resultless genesis must not be blessed by re-signing");
        assert!(error.to_string().contains("resultless genesis proposal"));
    }
    #[test]
    fn resign_rejects_committed_fragment_count_below_result_count() {
        let original_key = KeyPair::random();
        let replacement_key = KeyPair::random();
        let mut block = genesis_proposal(&original_key);
        attach_successful_output(&mut block, 0);
        let error = resign_block(&block, &replacement_key)
            .expect_err("too-small fragment count must not be re-signed");
        assert!(error.to_string().contains("minimum 1"));
    }
}
