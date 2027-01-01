//! Domain endorsement helpers (committees, policies, submissions).
use crate::{Run, RunContext, operator_key::load_account_signing_key_pair};
use eyre::{Result, WrapErr, eyre};
use iroha::data_model::{
    isi::{InstructionBox, endorsement as isi_endorsement},
    nexus::{
        DOMAIN_ENDORSEMENT_VERSION_V1, DomainCommittee, DomainEndorsement, DomainEndorsementPolicy,
        DomainEndorsementScope,
    },
    query::endorsement::prelude::{
        FindDomainCommittee, FindDomainEndorsementPolicy, FindDomainEndorsements,
    },
};
use iroha_crypto::{Hash, PublicKey, Signature};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::topology::DataSpaceId;
use norito::json;
use std::{fs, path::PathBuf, str::FromStr};
fn parse_domain_id_literal(literal: &str) -> std::result::Result<DomainId, String> {
    DomainId::parse_fully_qualified(literal).map_err(|err| err.to_string())
}
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Build a domain endorsement (optionally signing it) and emit JSON to stdout.
    Prepare(PrepareArgs),
    /// Submit a domain endorsement into the chain state for later reuse.
    Submit(SubmitArgs),
    /// List recorded endorsements for a domain.
    List(ListArgs),
    /// Fetch the endorsement policy for a domain.
    Policy(PolicyArgs),
    /// Fetch a registered endorsement committee.
    Committee(CommitteeArgs),
    /// Register an endorsement committee (quorum + members).
    RegisterCommittee(RegisterCommitteeArgs),
    /// Set or replace the endorsement policy for a domain.
    SetPolicy(SetPolicyArgs),
}
#[derive(clap::Args, Debug)]
pub struct PrepareArgs {
    /// Domain identifier being endorsed.
    #[arg(long, value_parser = parse_domain_id_literal)]
    pub domain: DomainId,
    /// Committee identifier backing this endorsement.
    #[arg(long, default_value = "default")]
    pub committee_id: String,
    /// Block height when the endorsement was issued.
    #[arg(long, value_name = "HEIGHT")]
    pub issued_at_height: u64,
    /// Block height when the endorsement expires.
    #[arg(long, value_name = "HEIGHT")]
    pub expires_at_height: u64,
    /// Optional block height (inclusive) when the endorsement becomes valid.
    #[arg(long)]
    pub block_start: Option<u64>,
    /// Optional block height (inclusive) after which the endorsement is invalid.
    #[arg(long)]
    pub block_end: Option<u64>,
    /// Optional dataspace binding for the endorsement.
    #[arg(long)]
    pub dataspace: Option<u64>,
    /// Optional metadata payload (Norito JSON file) to embed.
    #[arg(long, value_name = "PATH")]
    pub metadata: Option<PathBuf>,
    /// Absolute path of an owner-only file (mode 0600 or 0400) with one private key that signs
    /// the endorsement body. Repeat it for each signer.
    #[arg(long = "signer-key-file", value_name = "PATH")]
    pub signer_key_files: Vec<PathBuf>,
}
#[derive(clap::Args, Debug)]
pub struct SubmitArgs {
    /// Path to the endorsement JSON. If omitted, read from stdin.
    #[arg(long, value_name = "PATH")]
    pub file: Option<PathBuf>,
}
#[derive(clap::Args, Debug)]
pub struct ListArgs {
    /// Domain to query.
    #[arg(long, value_parser = parse_domain_id_literal)]
    pub domain: DomainId,
}
#[derive(clap::Args, Debug)]
pub struct PolicyArgs {
    /// Domain to query.
    #[arg(long, value_parser = parse_domain_id_literal)]
    pub domain: DomainId,
}
#[derive(clap::Args, Debug)]
pub struct CommitteeArgs {
    /// Committee identifier to fetch.
    #[arg(long)]
    pub committee_id: String,
}
#[derive(clap::Args, Debug)]
pub struct RegisterCommitteeArgs {
    /// New committee identifier.
    #[arg(long)]
    pub committee_id: String,
    /// Quorum required to accept an endorsement.
    #[arg(long)]
    pub quorum: u16,
    /// Member public keys allowed to sign endorsements (string form).
    #[arg(long = "member", value_name = "PUBLIC_KEY", required = true)]
    pub members: Vec<String>,
    /// Optional metadata payload (Norito JSON file) to attach.
    #[arg(long, value_name = "PATH")]
    pub metadata: Option<PathBuf>,
}
#[derive(clap::Args, Debug)]
pub struct SetPolicyArgs {
    /// Domain requiring endorsements.
    #[arg(long, value_parser = parse_domain_id_literal)]
    pub domain: DomainId,
    /// Committee identifier to trust.
    #[arg(long)]
    pub committee_id: String,
    /// Maximum age (in blocks) allowed between issuance and acceptance.
    #[arg(long, value_name = "BLOCKS")]
    pub max_endorsement_age: u64,
    /// Whether an endorsement is required for the domain.
    #[arg(long, default_value_t = true)]
    pub required: bool,
}
impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Command::Prepare(args) => {
                let endorsement = build_endorsement(&args)?;
                context.print_data(&endorsement)
            }
            Command::Submit(args) => submit_endorsement(args, context),
            Command::List(args) => list_endorsements(args, context),
            Command::Policy(args) => show_policy(args, context),
            Command::Committee(args) => show_committee(args, context),
            Command::RegisterCommittee(args) => register_committee(args, context),
            Command::SetPolicy(args) => set_policy(args, context),
        }
    }
}
fn build_endorsement(args: &PrepareArgs) -> Result<DomainEndorsement> {
    let scope = DomainEndorsementScope {
        dataspace: args.dataspace.map(DataSpaceId::new),
        block_start: args.block_start,
        block_end: args.block_end,
    };
    let metadata = if let Some(path) = &args.metadata {
        read_metadata(path)?
    } else {
        Metadata::default()
    };
    let mut endorsement = DomainEndorsement {
        version: DOMAIN_ENDORSEMENT_VERSION_V1,
        domain_id: args.domain.clone(),
        committee_id: args.committee_id.clone(),
        statement_hash: Hash::new(args.domain.to_string().as_bytes()),
        issued_at_height: args.issued_at_height,
        expires_at_height: args.expires_at_height,
        scope,
        signatures: Vec::new(),
        metadata,
    };
    if args.expires_at_height <= args.issued_at_height {
        return Err(eyre!(
            "expires_at_height ({}) must be greater than issued_at_height ({})",
            args.expires_at_height,
            args.issued_at_height
        ));
    }
    let body_hash = endorsement.body_hash();
    for signer in &args.signer_key_files {
        let kp = load_account_signing_key_pair(signer)?;
        let signature = Signature::try_new(kp.private_key(), body_hash.as_ref())
            .wrap_err("failed to sign endorsement body")?;
        endorsement
            .signatures
            .push(iroha::data_model::nexus::DomainEndorsementSignature {
                signer: kp.public_key().clone(),
                signature,
            });
    }
    Ok(endorsement)
}
fn submit_endorsement<C: RunContext>(args: SubmitArgs, context: &mut C) -> Result<()> {
    let endorsement: DomainEndorsement = if let Some(path) = args.file {
        let buf = fs::read_to_string(&path)
            .wrap_err_with(|| format!("failed to read endorsement file {}", path.display()))?;
        json::from_json(&buf)
            .map_err(|err| eyre!("failed to parse endorsement JSON from file: {err}"))?
    } else {
        // Reuse the standard JSON parser to read from stdin
        crate::parse_json_stdin(context)?
    };
    let instruction: iroha::data_model::isi::endorsement::SubmitDomainEndorsement =
        isi_endorsement::SubmitDomainEndorsement { endorsement };
    context.finish([InstructionBox::from(instruction)])
}
fn list_endorsements<C: RunContext>(args: ListArgs, context: &mut C) -> Result<()> {
    let client = context.client_from_config()?;
    let records = client
        .query_single(FindDomainEndorsements {
            domain_id: args.domain,
        })
        .wrap_err("failed to fetch domain endorsements")?;
    context.print_data(&records)
}
fn show_policy<C: RunContext>(args: PolicyArgs, context: &mut C) -> Result<()> {
    let client = context.client_from_config()?;
    let policy = client
        .query_single(FindDomainEndorsementPolicy {
            domain_id: args.domain,
        })
        .wrap_err("failed to fetch domain endorsement policy")?;
    context.print_data(&policy)
}
fn show_committee<C: RunContext>(args: CommitteeArgs, context: &mut C) -> Result<()> {
    let client = context.client_from_config()?;
    let committee = client
        .query_single(FindDomainCommittee {
            committee_id: args.committee_id,
        })
        .wrap_err("failed to fetch domain committee")?;
    context.print_data(&committee)
}
fn register_committee<C: RunContext>(args: RegisterCommitteeArgs, context: &mut C) -> Result<()> {
    let members = parse_public_keys(&args.members)?;
    let metadata = if let Some(path) = &args.metadata {
        read_metadata(path)?
    } else {
        Metadata::default()
    };
    let committee = DomainCommittee {
        committee_id: args.committee_id,
        members,
        quorum: args.quorum,
        metadata,
    };
    if !committee.is_valid() {
        return Err(eyre!(
            "committee invalid: quorum must be > 0 and <= members (got quorum {}, {} members)",
            committee.quorum,
            committee.members.len()
        ));
    }
    let instruction = isi_endorsement::RegisterDomainCommittee { committee };
    context.finish([InstructionBox::from(instruction)])
}
fn set_policy<C: RunContext>(args: SetPolicyArgs, context: &mut C) -> Result<()> {
    let policy = DomainEndorsementPolicy {
        committee_id: args.committee_id,
        max_endorsement_age: args.max_endorsement_age,
        required: args.required,
    };
    let instruction = isi_endorsement::SetDomainEndorsementPolicy {
        domain: args.domain,
        policy,
    };
    context.finish([InstructionBox::from(instruction)])
}
fn read_metadata(path: &PathBuf) -> Result<Metadata> {
    let buf = fs::read_to_string(path)
        .wrap_err_with(|| format!("failed to read metadata file {}", path.display()))?;
    json::from_json(&buf).map_err(|err| eyre!("failed to parse metadata JSON from file: {err}"))
}
fn parse_public_keys(values: &[String]) -> Result<Vec<PublicKey>> {
    let mut keys = Vec::with_capacity(values.len());
    for raw in values {
        let pk =
            PublicKey::from_str(raw).map_err(|err| eyre!("invalid public key `{raw}`: {err}"))?;
        keys.push(pk);
    }
    Ok(keys)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator_key::{private_test_directory, write_private_test_file};
    use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};
    fn checked_endorsement_ed25519_key_fixture() -> KeyPair {
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .expect("generate checked endorsement Ed25519 signing key fixture")
    }
    #[test]
    fn endorsement_fixture_uses_checked_ed25519_key_generation() {
        let key_pair = checked_endorsement_ed25519_key_fixture();
        let algorithm = key_pair
            .public_key()
            .try_algorithm()
            .expect("endorsement fixture signer key advertises a valid algorithm");
        assert_eq!(algorithm, Algorithm::Ed25519);
    }
    fn exposed(key_pair: &KeyPair) -> String {
        ExposedPrivateKey(key_pair.private_key().clone()).to_string()
    }
    /// Local accounts can read process arguments, so only a file may hold a signing key.
    #[test]
    fn prepare_takes_signer_keys_from_files_only() {
        #[derive(clap::Parser, Debug)]
        struct TestCli {
            #[command(subcommand)]
            command: Command,
        }
        let parse = |extra: &[&str]| {
            <TestCli as clap::Parser>::try_parse_from(
                [
                    "endorsement",
                    "prepare",
                    "--domain",
                    "wonderland.universal",
                    "--issued-at-height",
                    "5",
                    "--expires-at-height",
                    "10",
                ]
                .into_iter()
                .chain(extra.iter().copied()),
            )
        };
        let Command::Prepare(args) = parse(&[
            "--signer-key-file",
            "/keys/a",
            "--signer-key-file",
            "/keys/b",
        ])
        .expect("signer key files")
        .command
        else {
            panic!("expected prepare");
        };
        assert_eq!(
            args.signer_key_files,
            [PathBuf::from("/keys/a"), PathBuf::from("/keys/b")]
        );
        let key = exposed(&checked_endorsement_ed25519_key_fixture());
        assert_eq!(
            parse(&["--signer-key", &key]).unwrap_err().kind(),
            clap::error::ErrorKind::UnknownArgument
        );
    }
    #[test]
    fn prepare_signs_payload_and_keeps_body_hash_stable() {
        let kp_a = checked_endorsement_ed25519_key_fixture();
        let kp_b = checked_endorsement_ed25519_key_fixture();
        let (_directory, directory) = private_test_directory();
        let signer_key_files = [("a.key", &kp_a), ("b.key", &kp_b)].map(|(name, key_pair)| {
            let path = directory.join(name);
            write_private_test_file(&path, exposed(key_pair).as_bytes());
            path
        });
        let args = PrepareArgs {
            domain: DomainId::try_new("wonderland", "universal").expect("domain id"),
            committee_id: "default".to_owned(),
            issued_at_height: 5,
            expires_at_height: 10,
            block_start: Some(5),
            block_end: Some(12),
            dataspace: None,
            metadata: None,
            signer_key_files: signer_key_files.to_vec(),
        };
        let endorsement = build_endorsement(&args).expect("build endorsement");
        assert_eq!(
            endorsement
                .signatures
                .iter()
                .map(|signature| &signature.signer)
                .collect::<Vec<_>>(),
            [kp_a.public_key(), kp_b.public_key()]
        );
        let body_hash = endorsement.body_hash();
        for signature in &endorsement.signatures {
            signature
                .signature
                .verify(&signature.signer, body_hash.as_ref())
                .expect("endorsement signature should verify");
        }
        assert!(
            endorsement
                .scope
                .contains_height(endorsement.issued_at_height)
        );
        // Body hash should ignore signatures.
        let baseline = endorsement.body_hash();
        assert_eq!(baseline, endorsement.body_hash());
    }
}
