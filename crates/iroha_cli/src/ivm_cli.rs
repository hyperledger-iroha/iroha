//! IVM/ABI helper subcommands for the CLI.
use crate::{Run, RunContext, cli_output::print_with_optional_text};
use eyre::{Result, eyre};
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Print the current ABI hash for a given policy (default: v1)
    AbiHash(AbiHashArgs),
    /// Print the canonical syscall list (min or markdown table)
    Syscalls(SyscallsArgs),
    /// Verify a compiled .to contract and print its minimal manifest (`code_hash` + `abi_hash`)
    ManifestGen(ManifestGenArgs),
}
#[derive(clap::Args, Debug)]
pub struct AbiHashArgs {
    /// Policy: v1
    #[arg(long, value_name = "POLICY", default_value = "v1")]
    policy: String,
    /// Uppercase hex output (default: lowercase)
    #[arg(long)]
    uppercase: bool,
}
impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Command::AbiHash(args) => args.run(context),
            Command::Syscalls(args) => args.run(context),
            Command::ManifestGen(args) => args.run(context),
        }
    }
}
impl Run for AbiHashArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        // Parse policy
        let pol = parse_policy(&self.policy)?;
        let hash = ivm::syscalls::compute_abi_hash(pol);
        let s = if self.uppercase {
            hex_upper(&hash)
        } else {
            hex_lower(&hash)
        };
        let mut value = norito::json::Map::new();
        value.insert(
            "policy".into(),
            norito::json::Value::String(self.policy.to_ascii_lowercase()),
        );
        value.insert("abi_hash".into(), norito::json::Value::String(s.clone()));
        print_with_optional_text(context, Some(s), &norito::json::Value::Object(value))
    }
}
fn parse_policy(s: &str) -> Result<ivm::SyscallPolicy> {
    match s.to_ascii_lowercase().as_str() {
        "v1" => Ok(ivm::SyscallPolicy::AbiV1),
        other => Err(eyre!(
            "unsupported ABI policy `{other}`; expected `v1` for the first release"
        )),
    }
}
fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use core::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}
fn hex_upper(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use core::fmt::Write as _;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}
#[cfg(test)]
mod tests {
    use super::*;

    const CONTRACT: &[u8] =
        include_bytes!("../../iroha/tests/fixtures/contract_code_readback/code_readback.to");

    #[test]
    fn manifest_gen_matches_the_compiler_manifest() {
        let expected: iroha_data_model::smart_contract::manifest::ContractManifest =
            norito::json::from_str(include_str!(
                "../../iroha/tests/fixtures/contract_code_readback/code_readback.manifest.json"
            ))
            .unwrap();
        assert_eq!(
            minimal_manifest(CONTRACT).unwrap(),
            norito::json!({
                "manifest": {
                    "code_hash": (hex::encode(expected.code_hash.unwrap().as_ref())),
                    "abi_hash": (hex::encode(expected.abi_hash.unwrap().as_ref()))
                }
            })
        );
    }

    #[test]
    fn manifest_gen_preserves_the_verified_named_profile() {
        use kotodama_lang::compiler::{Compiler, CompilerOptions};

        let policy = ivm::SyscallPolicy::AbiV1RuntimeLifecycle;
        let artifact = Compiler::new_with_options(CompilerOptions {
            host_policy: policy,
            ..CompilerOptions::default()
        })
        .compile_source("seiyaku Named { view fn read() authorize(anyone) -> int { 1 } }")
        .unwrap();
        let manifest = minimal_manifest(&artifact).unwrap();
        assert_eq!(
            manifest["manifest"]["abi_hash"].as_str().unwrap(),
            hex::encode(ivm::syscalls::compute_abi_hash(policy))
        );
    }

    #[test]
    fn manifest_gen_rejects_invalid_code_and_generic_programs() {
        let mut tampered = CONTRACT.to_vec();
        let start = ivm::ProgramMetadata::parse(CONTRACT).unwrap().code_offset;
        tampered[start..start + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        ivm::ProgramMetadata::parse(&tampered).expect("metadata remains valid");
        assert!(minimal_manifest(&tampered).is_err());

        let mut generic = ivm::ProgramMetadata::default().encode();
        generic.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        ivm::ProgramMetadata::parse(&generic).expect("generic program has a valid header");
        assert!(minimal_manifest(&generic).is_err());
    }

    #[test]
    fn manifest_gen_rejects_unknown_and_mismatched_descriptors() {
        use ivm_abi::metadata::{HEADER_ABI_HASH_OFFSET, HEADER_SIZE};

        let mut artifact = CONTRACT.to_vec();
        for hash in [[0; 32], ivm::IvmProfileId::C10_RUNTIME_LIFECYCLE.abi_hash()] {
            artifact[HEADER_ABI_HASH_OFFSET..HEADER_SIZE].copy_from_slice(&hash);
            assert!(minimal_manifest(&artifact).is_err());
        }
    }

    #[test]
    fn policy_parsing_variants() {
        assert!(matches!(parse_policy("v1"), Ok(ivm::SyscallPolicy::AbiV1)));
        assert!(parse_policy("exp:2").is_err());
        assert!(parse_policy("unknown").is_err());
    }
    #[test]
    fn abi_hash_has_64_hex_chars_and_is_stable() {
        let h1 = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        let h2 = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        assert_eq!(h1, h2);
        let lower = hex_lower(&h1);
        let upper = hex_upper(&h1);
        assert_eq!(lower.len(), 64);
        assert_eq!(upper.len(), 64);
        assert!(
            lower
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
        );
        assert!(
            upper
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_lowercase())
        );
    }
}
#[derive(clap::Args, Debug)]
pub struct SyscallsArgs {
    /// Rendering of the syscall list: one entry per line, or a Markdown table
    #[arg(long, value_name = "FORMAT", value_enum, default_value_t = SyscallListFormat::Min)]
    format: SyscallListFormat,
}
/// Rendering of `iroha tools ivm syscalls`.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum SyscallListFormat {
    /// One `- <number> <NAME>` entry per line.
    Min,
    /// A Markdown table.
    Markdown,
}
impl Run for SyscallsArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let out = match self.format {
            SyscallListFormat::Markdown => ivm::syscalls::render_syscalls_markdown_table(),
            SyscallListFormat::Min => ivm::syscalls::render_syscalls_min_list(),
        };
        context.println_data(out.trim_end())
    }
}
#[derive(clap::Args, Debug)]
pub struct ManifestGenArgs {
    /// Path to a compiled IVM contract (.to) with an embedded interface
    #[arg(long, value_name = "PATH")]
    file: std::path::PathBuf,
}
impl Run for ManifestGenArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let bytes = crate::contracts::load_code_bytes(Some(&self.file), None)?;
        context.print_data(&minimal_manifest(&bytes)?)
    }
}

fn minimal_manifest(bytes: &[u8]) -> Result<norito::json::Value> {
    let verified = ivm::verify_contract_artifact_with_declared_profile(bytes)?;
    Ok(norito::json!({
        "manifest": {
            "code_hash": (hex_lower(verified.code_hash.as_ref())),
            "abi_hash": (hex_lower(verified.abi_hash.as_ref()))
        }
    }))
}
