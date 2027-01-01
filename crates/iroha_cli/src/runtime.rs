//! Runtime helpers for the CLI: ABI queries, status and governed runtime change sets
//! (`specs/live_runtime_upgrades.md` §6).
use crate::{CliOutputFormat, Run, RunContext};
use eyre::{Result, WrapErr as _, eyre};

pub mod boundary;
pub mod child_admin;
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Runtime ABI helpers
    #[command(subcommand)]
    Abi(AbiCommand),
    /// Governed runtime change sets
    #[command(subcommand)]
    Upgrade(UpgradeCommand),
    /// Emergency containment by the runtime emergency panel
    #[command(subcommand)]
    Contain(ContainCommand),
    /// The boundaries of the root's history: adoption anchor, startup floors and checkpoints
    #[command(subcommand)]
    Boundary(boundary::BoundaryCommand),
    /// Migrations of storage this release compiles
    #[command(subcommand)]
    Migration(MigrationCommand),
    /// Exact threshold certificates for an independently founded data space root
    #[command(subcommand)]
    ChildAdmin(child_admin::ChildAdminCommand),
    /// Show this node's release and whether it executes the committed selection and the
    /// successor of each scheduled change set
    Release,
    /// Show runtime metrics/status summary
    Status,
    /// Fetch node capability advert (ABI + crypto manifest)
    Capabilities,
}
impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Command::Abi(cmd) => cmd.run(context),
            Command::Upgrade(cmd) => cmd.run(context),
            Command::Contain(cmd) => cmd.run(context),
            Command::Boundary(cmd) => cmd.run(context),
            Command::Migration(cmd) => cmd.run(context),
            Command::ChildAdmin(cmd) => cmd.run(context),
            Command::Release => {
                let client = context.client_from_config()?;
                let value = client.get_runtime_release_json()?;
                context.print_data(&value)
            }
            Command::Status => {
                let client = context.client_from_config()?;
                let value = client.get_runtime_metrics_json()?;
                // Compose a short one-line summary
                let abi_version = value
                    .get("abi_version")
                    .and_then(norito::json::Value::as_u64)
                    .unwrap_or(0);
                let up = value
                    .get("upgrade_events_total")
                    .and_then(|v| v.as_object());
                let count = |status: &str| {
                    up.and_then(|m| m.get(status))
                        .and_then(norito::json::Value::as_u64)
                        .unwrap_or(0)
                };
                let summary = format!(
                    "runtime: abi_version={abi_version} scheduled={} activated={} lapsed={} canceled={}",
                    count("scheduled"),
                    count("activated"),
                    count("lapsed"),
                    count("canceled"),
                );
                match context.output_format() {
                    CliOutputFormat::Text => context.println(summary)?,
                    CliOutputFormat::Json => context.print_data(&value)?,
                }
                Ok(())
            }
            Command::Capabilities => {
                let client = context.client_from_config()?;
                let value = client.get_node_capabilities_json()?;
                let sm_enabled = value
                    .get("crypto")
                    .and_then(|v| v.get("sm"))
                    .and_then(|v| v.get("enabled"))
                    .and_then(norito::json::Value::as_bool)
                    .unwrap_or(false);
                let policy = value
                    .get("crypto")
                    .and_then(|v| v.get("sm"))
                    .and_then(|v| v.get("acceleration"))
                    .and_then(|v| v.get("policy"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let openssl_preview = value
                    .get("crypto")
                    .and_then(|v| v.get("sm"))
                    .and_then(|v| v.get("openssl_preview"))
                    .and_then(norito::json::Value::as_bool)
                    .unwrap_or(false);
                let summary = format!(
                    "node capabilities: sm_enabled={sm_enabled} policy={policy} openssl_preview={openssl_preview}"
                );
                match context.output_format() {
                    CliOutputFormat::Text => context.println(summary)?,
                    CliOutputFormat::Json => context.print_data(&value)?,
                }
                Ok(())
            }
        }
    }
}
impl Command {
    /// Only the child administrator's offline review/signature helpers need no client config.
    pub(crate) fn allows_fallback_config(&self) -> bool {
        matches!(self, Self::ChildAdmin(command) if command.allows_fallback_config())
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum AbiCommand {
    /// Fetch the active ABI version from the node
    Active,
    /// Fetch the active ABI version via signed Norito query (core /query)
    ActiveQuery,
    /// Fetch the node's canonical ABI hash for the active policy
    Hash,
}
impl Run for AbiCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            AbiCommand::Active => {
                let client = context.client_from_config()?;
                let value = client.get_runtime_abi_active_json()?;
                context.print_data(&value)
            }
            AbiCommand::ActiveQuery => {
                let client = context.client_from_config()?;
                let out: iroha::data_model::query::runtime::AbiVersion = client
                    .query_single(iroha::data_model::query::runtime::prelude::FindAbiVersion)?;
                context.print_data(&out)
            }
            AbiCommand::Hash => {
                let client = context.client_from_config()?;
                let value = client.get_runtime_abi_hash_json()?;
                context.print_data(&value)
            }
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum UpgradeCommand {
    /// Show the committed selection, the attesting committee and every recorded change set
    List,
    /// Have the node draft, from its release catalog and the committed selection, the change set
    /// that activates an addition of its release, bound to its authenticated root
    Draft(DraftArgs),
    /// Submit the Universal root's SORA Parliament proposal, with the trusted release
    /// signers' endorsements the committed provenance policy requires
    Propose(ProposeArgs),
    /// Submit the Parliament proposal that withdraws a scheduled change set
    Cancel(CancelArgs),
    /// Endorse a change set's provenance as a trusted release signer
    Endorse(EndorseChangeSetArgs),
    /// Have the node sign its support for a scheduled change set with its validator key, then
    /// submit the attestation
    Attest(AttestArgs),
}
impl Run for UpgradeCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            UpgradeCommand::List => {
                let client = context.client_from_config()?;
                let value = client.get_runtime_upgrades_json()?;
                context.print_data(&value)
            }
            UpgradeCommand::Draft(args) => args.run(context),
            UpgradeCommand::Propose(args) => args.run(context),
            UpgradeCommand::Cancel(args) => args.run(context),
            UpgradeCommand::Endorse(args) => args.run(context),
            UpgradeCommand::Attest(args) => args.run(context),
        }
    }
}
#[derive(clap::Args, Debug)]
pub struct DraftArgs {
    /// Native module of the addition to activate
    #[arg(long, value_name = "MODULE")]
    addition: String,
    /// First height executed under the successor selection
    #[arg(long, value_name = "HEIGHT")]
    effective_height: u64,
    /// Digest of the qualification evidence for the successor composition (32-byte hex)
    #[arg(long, value_name = "HEX")]
    qualification: String,
}
impl Run for DraftArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let qualification = decode_hex_32("qualification", &self.qualification)?;
        let client = context.client_from_config()?;
        // The node drafts from its own release catalog, so the change set publishes exactly the
        // definitions that release executes (`specs/live_runtime_upgrades.md` §4).
        let draft = client.post_runtime_draft_upgrade_json(
            &self.addition,
            self.effective_height,
            &hex::encode(qualification),
        )?;
        context.print_data(&drafted_change_set(&draft)?)
    }
}
/// Migrations of storage this release compiles (`specs/live_runtime_upgrades.md` §5.4).
#[derive(clap::Subcommand, Debug)]
pub enum MigrationCommand {
    /// Print the change set the node drafts for one step of a migration of its release
    Draft(MigrationDraftArgs),
}
impl Run for MigrationCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            MigrationCommand::Draft(args) => args.run(context),
        }
    }
}
/// A step of a migration.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationStepArg {
    /// Install the successor storage and activate the migration
    Start,
    /// Make the successor authoritative and drain the old storage
    CutOver,
    /// Retire the drained old storage and deactivate the migration
    Retire,
}
impl MigrationStepArg {
    /// The step's name on the wire of `POST /v1/runtime/migrations/draft`.
    const fn wire(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::CutOver => "cut_over",
            Self::Retire => "retire",
        }
    }
}
/// Arguments of `migration draft`.
#[derive(clap::Args, Debug)]
pub struct MigrationDraftArgs {
    /// Native module of the migration
    #[arg(long, value_name = "MODULE")]
    migration: String,
    /// The step to draft
    #[arg(long, value_enum)]
    step: MigrationStepArg,
    /// First height executed under the successor selection
    #[arg(long, value_name = "HEIGHT")]
    effective_height: u64,
    /// Digest of the qualification evidence for the successor composition (32-byte hex)
    #[arg(long, value_name = "HEX")]
    qualification: String,
}
impl Run for MigrationDraftArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let qualification = decode_hex_32("qualification", &self.qualification)?;
        let client = context.client_from_config()?;
        // The node drafts from its own release catalog and the committed selection; the change
        // set is the `--file` input of `upgrade endorse` and `upgrade propose`.
        let draft = client.post_runtime_draft_migration_json(
            &self.migration,
            self.step.wire(),
            self.effective_height,
            &hex::encode(qualification),
        )?;
        context.print_data(&drafted_change_set(&draft)?)
    }
}
/// The change set a node drafted, checked against the identity it reported.
fn drafted_change_set(
    draft: &norito::json::Value,
) -> Result<iroha::data_model::runtime::lifecycle::ChangeSetV1> {
    let change_set: iroha::data_model::runtime::lifecycle::ChangeSetV1 = norito::json::from_value(
        draft
            .get("change_set")
            .cloned()
            .ok_or_else(|| eyre!("the node drafted no change set"))?,
    )
    .wrap_err("malformed drafted change set")?;
    let id = change_set
        .id()
        .map_err(|error| eyre!("change-set identity: {error}"))?;
    let reported = draft
        .get("id_hex")
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| eyre!("the node reported no change-set identity"))?;
    if reported != hex::encode(id.0) {
        return Err(eyre!(
            "the drafted change set has identity {}, not the reported {reported}",
            hex::encode(id.0)
        ));
    }
    Ok(change_set)
}
#[derive(clap::Args, Debug)]
pub struct ProposeArgs {
    /// Path to a JSON file with the `ChangeSetV1` to schedule
    #[arg(long, value_name = "PATH")]
    file: std::path::PathBuf,
    /// Path to a JSON file with one `ChangeSetEndorsementV1`; repeat for each trusted release
    /// signer. A root without a committed provenance policy takes none
    #[arg(long = "endorsement", value_name = "PATH")]
    endorsements: Vec<std::path::PathBuf>,
}
impl Run for ProposeArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        use iroha::data_model::runtime::lifecycle::{
            ChangeSetEndorsementV1, ChangeSetV1, RootScopeV1, RuntimeUpgradeActionV1,
        };
        let change_set: ChangeSetV1 = read_json(&self.file, "change set")?;
        if change_set.root != RootScopeV1::Universal {
            return Err(eyre!(
                "a child change set requires `ops runtime child-admin prepare ... schedule`, not a SORA Parliament proposal"
            ));
        }
        let provenance = self
            .endorsements
            .iter()
            .map(|path| read_json::<ChangeSetEndorsementV1>(path, "endorsement"))
            .collect::<Result<Vec<_>>>()?;
        context.finish(runtime_proposal(
            RuntimeUpgradeActionV1::Schedule(change_set),
            provenance,
        ))
    }
}
#[derive(clap::Args, Debug)]
pub struct CancelArgs {
    /// Change-set id (hex)
    #[arg(long, value_name = "HEX")]
    id: String,
}
impl Run for CancelArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        use iroha::data_model::runtime::lifecycle::{ChangeSetId, RuntimeUpgradeActionV1};
        let id = ChangeSetId(decode_hex_32("change-set id", &self.id)?);
        context.finish(runtime_proposal(
            RuntimeUpgradeActionV1::Cancel(id),
            Vec::new(),
        ))
    }
}
/// The SORA Parliament proposal that carries `action` and its endorsements
/// (`specs/live_runtime_upgrades.md` §6); the node admits it when the transaction executes.
/// Without endorsements it is the baseline proposal; with them, the release addition's endorsed
/// proposal, which a root executes once a change set activates it.
fn runtime_proposal(
    action: iroha::data_model::runtime::lifecycle::RuntimeUpgradeActionV1,
    provenance: Vec<iroha::data_model::runtime::lifecycle::ChangeSetEndorsementV1>,
) -> Vec<iroha::data_model::isi::InstructionBox> {
    use iroha::data_model::isi::{
        InstructionBox,
        governance::{ProposeEndorsedRuntimeUpgradeProposal, ProposeRuntimeUpgradeProposal},
    };
    vec![if provenance.is_empty() {
        InstructionBox::from(ProposeRuntimeUpgradeProposal { action })
    } else {
        InstructionBox::from(ProposeEndorsedRuntimeUpgradeProposal { action, provenance })
    }]
}
#[derive(clap::Args, Debug)]
pub struct EndorseChangeSetArgs {
    /// Path to a JSON file with the `ChangeSetV1` to endorse
    #[arg(long, value_name = "PATH")]
    file: std::path::PathBuf,
    /// Absolute path of an owner-only file (mode 0600 or 0400) holding the release signer's
    /// private key (multihash hex); it is read at run time and never printed
    #[arg(long, value_name = "PATH")]
    signer_key_file: std::path::PathBuf,
}
impl Run for EndorseChangeSetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        use iroha::data_model::runtime::lifecycle::{ChangeSetEndorsementV1, ChangeSetV1};
        let change_set: ChangeSetV1 = read_json(&self.file, "change set")?;
        let id = change_set
            .id()
            .map_err(|error| eyre!("change-set identity: {error}"))?;
        let key = read_signing_key(&self.signer_key_file)?;
        let endorsement =
            ChangeSetEndorsementV1::sign(id, key.public_key().clone(), key.private_key())
                .map_err(|error| eyre!("failed to sign the endorsement: {error}"))?;
        context.print_data(&endorsement)
    }
}
#[derive(clap::Args, Debug)]
pub struct AttestArgs {
    /// Change-set id (hex)
    #[arg(long, value_name = "HEX")]
    id: String,
}
impl Run for AttestArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let id = decode_hex_32("change-set id", &self.id)?;
        let client = context.client_from_config()?;
        // The node decides support and signs with its own validator key; the operator only
        // relays the attestation (`specs/live_runtime_upgrades.md` §6, "Attest").
        let draft = client.post_runtime_attest_upgrade_json(&hex::encode(id))?;
        let change = iroha::data_model::runtime::lifecycle::ChangeSetId(id);
        context.finish(drafted_attestation(&draft, *client.network_id(), change)?)
    }
}
/// Verify the single signed, root-scoped instruction before the operator relays it.
fn drafted_attestation(
    draft: &norito::json::Value,
    network: iroha::data_model::NetworkId,
    change: iroha::data_model::runtime::lifecycle::ChangeSetId,
) -> Result<Vec<iroha::data_model::isi::InstructionBox>> {
    use iroha::data_model::isi::child_runtime::AttestChildRuntimeSupportV1;
    use iroha::data_model::isi::runtime_upgrade::AttestRuntimeSupportV1;
    let [instruction] = draft
        .get("tx_instructions")
        .and_then(norito::json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    else {
        return Err(eyre!("the node did not draft exactly one instruction"));
    };
    let field = |name: &str| {
        instruction
            .get(name)
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre!("the drafted instruction has no {name}"))
    };
    let wire_id = field("wire_id")?;
    if wire_id != AttestRuntimeSupportV1::WIRE_ID && wire_id != AttestChildRuntimeSupportV1::WIRE_ID
    {
        return Err(eyre!(
            "the node drafted {wire_id}, not a runtime support attestation"
        ));
    }
    let payload = hex::decode(field("payload_hex")?)
        .map_err(|_| eyre!("the drafted instruction payload is not hex"))?;
    let instruction = iroha::data_model::isi::decode_instruction_from_pair(wire_id, &payload)
        .map_err(|error| eyre!("malformed drafted attestation: {error}"))?;
    use iroha::data_model::runtime::lifecycle::RootScopeV1;
    let signed = instruction
        .as_any()
        .downcast_ref::<AttestRuntimeSupportV1>()
        .map(|value| &value.attestation)
        .filter(|signed| signed.attestation.root == RootScopeV1::Universal)
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<AttestChildRuntimeSupportV1>()
                .map(|value| &value.attestation)
                .filter(|signed| matches!(signed.attestation.root, RootScopeV1::DataSpace(_)))
        })
        .ok_or_else(|| {
            eyre!("the drafted support instruction differs from its signed root scope")
        })?;
    if signed.attestation.network != network || signed.attestation.change_set != change {
        return Err(eyre!(
            "the drafted support differs from the requested network or change set"
        ));
    }
    signed
        .verify()
        .map_err(|error| eyre!("invalid validator support signature: {error}"))?;
    Ok(vec![instruction])
}
#[derive(clap::Subcommand, Debug)]
pub enum ContainCommand {
    /// List every recorded containment
    List,
    /// Endorse a containment as a member of the runtime emergency panel
    Endorse(EndorseArgs),
    /// Submit a containment with its panel endorsements
    Submit(SubmitContainmentArgs),
}
impl Run for ContainCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            ContainCommand::List => {
                let client = context.client_from_config()?;
                let value = client.get_runtime_containments_json()?;
                context.print_data(&value)
            }
            ContainCommand::Endorse(args) => args.run(context),
            ContainCommand::Submit(args) => args.run(context),
        }
    }
}
#[derive(clap::Args, Debug)]
pub struct EndorseArgs {
    /// Path to a JSON file with the `ContainmentV1` to endorse
    #[arg(long, value_name = "PATH")]
    file: std::path::PathBuf,
    /// Absolute path of an owner-only file (mode 0600 or 0400) holding the panel member's
    /// private key (multihash hex); it is read at run time and never printed
    #[arg(long, value_name = "PATH")]
    member_key_file: std::path::PathBuf,
    /// Endorsement time in Unix milliseconds; it must not be after the authorizing block's
    /// committed time, and the endorsement counts for 30 minutes [default: now]
    #[arg(long, value_name = "MS")]
    at_ms: Option<u64>,
}
impl Run for EndorseArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        use iroha::data_model::runtime::lifecycle::{ContainmentV1, EndorsementV1};
        let containment: ContainmentV1 = read_json(&self.file, "containment")?;
        let id = containment
            .id()
            .map_err(|error| eyre!("containment identity: {error}"))?;
        let key = read_signing_key(&self.member_key_file)?;
        let at_ms = match self.at_ms {
            Some(at_ms) => at_ms,
            None => u64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .wrap_err("the system clock is before the Unix epoch")?
                    .as_millis(),
            )
            .wrap_err("the system time exceeds u64 milliseconds")?,
        };
        let endorsement =
            EndorsementV1::sign(id, at_ms, key.public_key().clone(), key.private_key())
                .map_err(|error| eyre!("failed to sign the endorsement: {error}"))?;
        context.print_data(&endorsement)
    }
}
#[derive(clap::Args, Debug)]
pub struct SubmitContainmentArgs {
    /// Path to a JSON file with the `ContainmentV1`
    #[arg(long, value_name = "PATH")]
    file: std::path::PathBuf,
    /// Path to a JSON file with one `EndorsementV1`; repeat for each panel member
    #[arg(long = "endorsement", value_name = "PATH", required = true)]
    endorsements: Vec<std::path::PathBuf>,
}
impl Run for SubmitContainmentArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        use iroha::data_model::{
            isi::{InstructionBox, runtime_upgrade::ContainRuntimeV1},
            runtime::lifecycle::{ContainmentV1, EndorsementV1},
        };
        let containment: ContainmentV1 = read_json(&self.file, "containment")?;
        let endorsements = self
            .endorsements
            .iter()
            .map(|path| read_json::<EndorsementV1>(path, "endorsement"))
            .collect::<Result<Vec<_>>>()?;
        context.finish(vec![InstructionBox::from(ContainRuntimeV1 {
            containment,
            endorsements,
        })])
    }
}
fn read_json<T: norito::json::JsonDeserialize>(path: &std::path::Path, what: &str) -> Result<T> {
    let text = std::fs::read_to_string(path)
        .wrap_err_with(|| format!("failed to read the {what} file {}", path.display()))?;
    norito::json::from_str(&text).wrap_err_with(|| format!("malformed {what} JSON"))
}
/// Load the signing key a runtime command names, under the custody rules every other key-file
/// flag of this CLI applies ([`crate::operator_key::load_account_signing_key_pair`]).
fn read_signing_key(path: &std::path::Path) -> Result<iroha::crypto::KeyPair> {
    crate::operator_key::load_account_signing_key_pair(path)
}
fn decode_hex_32(what: &str, value: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(value.trim().trim_start_matches("0x"))
        .map_err(|_| eyre!("{what} is not hex"))?;
    bytes
        .try_into()
        .map_err(|_| eyre!("{what} is not 32 bytes"))
}
#[cfg(test)]
mod tests {
    use iroha::data_model::{
        isi::{
            InstructionBox,
            governance::{ProposeEndorsedRuntimeUpgradeProposal, ProposeRuntimeUpgradeProposal},
        },
        prelude::Executable,
        runtime::{
            definition::SelectionId,
            lifecycle::{
                ChangeSetEndorsementV1, ChangeSetId, ChangeSetV1, RootScopeV1,
                RuntimeUpgradeActionV1,
            },
        },
    };

    use super::*;

    /// Captures what an upgrade command prints or submits; the commands need no client.
    #[derive(Default)]
    struct Captured {
        printed: Option<String>,
        submitted: Option<Executable>,
        client: Option<iroha::client::Client>,
    }
    impl RunContext for Captured {
        fn client_from_config(&self) -> Result<iroha::client::Client> {
            self.client
                .clone()
                .ok_or_else(|| eyre!("unexpected request"))
        }
        fn config(&self) -> &iroha::config::Config {
            panic!("the upgrade commands build their instructions locally")
        }
        fn transaction_metadata(&self) -> Option<&iroha_model_base::metadata::Metadata> {
            None
        }
        fn input_instructions(&self) -> bool {
            false
        }
        fn output_instructions(&self) -> bool {
            false
        }
        fn i18n(&self) -> &iroha_i18n::Localizer {
            panic!("the upgrade commands print no localized text")
        }
        fn print_data<T: norito::json::JsonSerialize + ?Sized>(&mut self, data: &T) -> Result<()> {
            assert!(self.printed.replace(norito::json::to_json(data)?).is_none());
            Ok(())
        }
        fn println(&mut self, _: impl std::fmt::Display) -> Result<()> {
            panic!("the upgrade commands print data only")
        }
        fn finish(&mut self, instructions: impl Into<Executable>) -> Result<()> {
            assert!(self.submitted.replace(instructions.into()).is_none());
            Ok(())
        }
    }

    fn change_set() -> ChangeSetV1 {
        ChangeSetV1 {
            network: iroha::data_model::NetworkId::from_genesis_hash(
                iroha::crypto::HashOf::from_untyped_unchecked(iroha::crypto::Hash::prehashed(
                    [0x11; 32],
                )),
            ),
            root: RootScopeV1::Universal,
            predecessor: SelectionId([0x01; 32]),
            successor: SelectionId([0x02; 32]),
            effective_height: 9,
            publish: Vec::new(),
            transitions: Vec::new(),
            qualification: [0x03; 32],
        }
    }

    #[test]
    fn a_release_signer_endorses_and_the_proposal_carries_the_endorsement() {
        let (_directory, directory) = crate::operator_key::private_test_directory();
        let change_set = change_set();
        let change_set_file = directory.join("change_set.json");
        std::fs::write(
            &change_set_file,
            norito::json::to_json(&change_set).expect("change-set JSON"),
        )
        .expect("write the change set");
        let signer =
            iroha::crypto::KeyPair::from_seed(vec![0x21; 32], iroha::crypto::Algorithm::Ed25519);
        let exposed = iroha::crypto::ExposedPrivateKey(signer.private_key().clone())
            .try_to_multihash_string()
            .expect("key multihash");
        let key_file = directory.join("signer.key");
        crate::operator_key::write_private_test_file(&key_file, exposed.as_bytes());

        let mut context = Captured::default();
        EndorseChangeSetArgs {
            file: change_set_file.clone(),
            signer_key_file: key_file,
        }
        .run(&mut context)
        .expect("endorse");
        let printed = context.printed.expect("the endorsement is printed");
        assert!(
            !printed.contains(&exposed),
            "the key never reaches the output"
        );
        let endorsement: ChangeSetEndorsementV1 =
            norito::json::from_str(&printed).expect("endorsement JSON");
        assert_eq!(endorsement.change_set, change_set.id().expect("identity"));
        assert_eq!(&endorsement.signer, signer.public_key());
        endorsement.verify().expect("a valid endorsement");

        let endorsement_file = directory.join("endorsement.json");
        std::fs::write(&endorsement_file, &printed).expect("write the endorsement");
        let mut context = Captured::default();
        ProposeArgs {
            file: change_set_file,
            endorsements: vec![endorsement_file],
        }
        .run(&mut context)
        .expect("propose");
        let expected = InstructionBox::from(ProposeEndorsedRuntimeUpgradeProposal {
            action: RuntimeUpgradeActionV1::Schedule(change_set),
            provenance: vec![endorsement],
        });
        assert_eq!(
            context.submitted,
            Some(Executable::Instructions(vec![expected].into()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_runtime_signing_key_another_account_can_read_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_directory, directory) = crate::operator_key::private_test_directory();
        let signer =
            iroha::crypto::KeyPair::from_seed(vec![0x22; 32], iroha::crypto::Algorithm::Ed25519);
        let exposed = iroha::crypto::ExposedPrivateKey(signer.private_key().clone())
            .try_to_multihash_string()
            .expect("key multihash");
        let key_file = directory.join("member.key");
        crate::operator_key::write_private_test_file(&key_file, exposed.as_bytes());
        assert_eq!(
            read_signing_key(&key_file)
                .expect("an owner-only key")
                .public_key(),
            signer.public_key()
        );

        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o644))
            .expect("share the key file");
        let refusal = format!("{:?}", read_signing_key(&key_file).expect_err("shared key"));
        assert!(
            !refusal.contains(&exposed),
            "the key never reaches the error"
        );
    }

    #[test]
    fn a_drafted_change_set_carries_the_identity_the_node_reported() {
        for root in [
            RootScopeV1::Universal,
            RootScopeV1::DataSpace(iroha_model_base::topology::DataSpaceId::new((1 << 40) + 7)),
        ] {
            let change_set = ChangeSetV1 {
                root,
                ..change_set()
            };
            let id_hex = hex::encode(change_set.id().expect("identity").0);
            let body = norito::json::to_value(&change_set).expect("change-set JSON");
            let draft = |id_hex: &str| {
                let mut draft = norito::json::Map::new();
                draft.insert("id_hex".into(), norito::json::Value::from(id_hex));
                draft.insert("change_set".into(), body.clone());
                norito::json::Value::Object(draft)
            };
            assert_eq!(
                drafted_change_set(&draft(&id_hex)).expect("drafted"),
                change_set
            );
            assert!(
                drafted_change_set(&draft(&hex::encode([0xEE; 32]))).is_err(),
                "a change set whose identity differs from the reported one is refused"
            );
            let mut without_change_set = norito::json::Map::new();
            without_change_set.insert("id_hex".into(), norito::json::Value::from(id_hex.as_str()));
            assert!(drafted_change_set(&norito::json::Value::Object(without_change_set)).is_err());
        }
    }

    #[test]
    fn a_child_change_cannot_be_submitted_as_a_universal_parliament_proposal() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("child-change.json");
        let change = ChangeSetV1 {
            root: RootScopeV1::DataSpace(iroha_model_base::topology::DataSpaceId::new(7)),
            ..change_set()
        };
        std::fs::write(&file, norito::json::to_json(&change).unwrap()).unwrap();
        let mut context = Captured::default();
        let error = ProposeArgs {
            file,
            endorsements: vec![],
        }
        .run(&mut context)
        .unwrap_err();
        assert!(error.to_string().contains("child-admin"));
        assert!(context.submitted.is_none());
    }

    #[test]
    fn drafted_support_requires_the_matching_universal_or_child_instruction() {
        use iroha::data_model::{
            isi::{
                child_runtime::AttestChildRuntimeSupportV1, runtime_upgrade::AttestRuntimeSupportV1,
            },
            runtime::lifecycle::SupportAttestationV1,
        };
        use iroha::http::{HttpTransport, Method, Response, TransportFuture, TransportRequest};

        #[derive(Debug)]
        struct DraftResponse(Vec<u8>);
        impl HttpTransport for DraftResponse {
            fn send_blocking(&self, request: TransportRequest) -> Result<Response<Vec<u8>>> {
                assert_eq!(request.method, Method::POST);
                assert!(
                    request
                        .url
                        .path()
                        .starts_with("/v1/runtime/upgrades/attest/")
                );
                Ok(Response::builder()
                    .status(200)
                    .header("content-type", "application/json")
                    .body(self.0.clone())?)
            }

            fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
                Box::pin(async move { self.send_blocking(request) })
            }
        }
        let key =
            iroha::crypto::KeyPair::from_seed(vec![52; 32], iroha::crypto::Algorithm::Ed25519);
        let other_network = iroha::data_model::NetworkId::from_genesis_hash(
            iroha::crypto::HashOf::from_untyped_unchecked(iroha::crypto::Hash::prehashed(
                [0x23; 32],
            )),
        );
        for root in [
            RootScopeV1::Universal,
            RootScopeV1::DataSpace(iroha_model_base::topology::DataSpaceId::new(
                (1_u64 << 43) + 1,
            )),
        ] {
            let change = ChangeSetV1 {
                root,
                ..change_set()
            };
            let id = change.id().unwrap();
            let signed = SupportAttestationV1 {
                network: change.network,
                root,
                change_set: id,
                predecessor: change.predecessor,
                successor: change.successor,
                tested_checkpoint: 2,
                valid_from: 9,
                valid_until: 10,
                release: [6; 32],
                validator: key.public_key().clone(),
            }
            .sign(key.private_key())
            .unwrap();
            let draft = |child_wire: bool, attestation| {
                let instruction: InstructionBox = if child_wire {
                    AttestChildRuntimeSupportV1 { attestation }.into()
                } else {
                    AttestRuntimeSupportV1 { attestation }.into()
                };
                let (wire_id, payload) =
                    iroha::data_model::isi::framed_instruction_payload(&instruction).unwrap();
                let payload_hex = hex::encode(payload);
                norito::json!({
                    "tx_instructions": [{"wire_id": wire_id, "payload_hex": payload_hex}]
                })
            };
            let child = matches!(root, RootScopeV1::DataSpace(_));
            let valid = draft(child, signed.clone());
            // The operator must never submit a different signed response, even if it
            // has the right instruction kind and a valid validator signature.
            for (network, requested, accept) in [
                (change.network, id, true),
                (other_network, id, false),
                (change.network, ChangeSetId([0; 32]), false),
            ] {
                let mut config = crate::fallback_config();
                config.network_id = network;
                let mut builder = iroha::client::Client::builder(config);
                builder.operator_key_pair = Some(key.clone());
                let response = DraftResponse(norito::json::to_vec(&valid).unwrap());
                let client = builder
                    .http_transport(std::sync::Arc::new(response))
                    .build()
                    .unwrap();
                let mut context = Captured {
                    client: Some(client),
                    ..Captured::default()
                };
                let result = AttestArgs {
                    id: hex::encode(requested.0),
                }
                .run(&mut context);
                assert_eq!(result.is_ok(), accept, "{result:?}");
                assert_eq!(context.submitted.is_some(), accept);
            }
            let wrong_wire = draft(!child, signed.clone());
            assert!(drafted_attestation(&wrong_wire, change.network, id).is_err());
            let mut tampered = signed;
            tampered.attestation.release[0] ^= 1;
            assert!(drafted_attestation(&draft(child, tampered), change.network, id).is_err());
        }
    }

    #[test]
    fn migration_steps_name_their_wire_steps() {
        use clap::ValueEnum as _;
        let wire: Vec<&str> = MigrationStepArg::value_variants()
            .iter()
            .map(|step| step.wire())
            .collect();
        assert_eq!(wire, ["start", "cut_over", "retire"]);
        assert_eq!(
            MigrationStepArg::from_str("cut-over", false),
            Ok(MigrationStepArg::CutOver)
        );
    }

    #[test]
    fn a_cancellation_carries_no_endorsements() {
        let mut context = Captured::default();
        CancelArgs {
            id: hex::encode([0xA5; 32]),
        }
        .run(&mut context)
        .expect("cancel");
        let expected = InstructionBox::from(ProposeRuntimeUpgradeProposal {
            action: RuntimeUpgradeActionV1::Cancel(ChangeSetId([0xA5; 32])),
        });
        assert_eq!(
            context.submitted,
            Some(Executable::Instructions(vec![expected].into()))
        );
        assert!(
            CancelArgs { id: "zz".into() }
                .run(&mut Captured::default())
                .is_err(),
            "a malformed identity submits nothing"
        );
    }
}
