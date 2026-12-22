//! Offline preparation and all-four-validator signing of Taira's certified runtime steps: the two
//! keyed State steps, the host profile cutover, the anonymous Parliament activation
//! (`specs/runtime/taira_keyed_state_v1.md`) and the restoration of the original host profile
//! (`specs/runtime/taira_dual_host_profile.md`).
//!
//! The operator independently supplies the chain, authenticated selection, owner authorization,
//! release evidence and ordered scheduled roster. This tool checks those inputs and the exact
//! reviewed draft; it does not discover a committee, authenticate ledger state, submit a
//! transaction or claim activation. Core recomputes the whole change set at the execution boundary.

use std::{
    collections::BTreeMap,
    io::Write,
    num::NonZeroU64,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_core::runtime::{
    ironwood::{published_digest, taira_repaired_chain, taira_time_ironwood_change_set},
    keyed_state::{KeyedStateStep, taira_next_change_set},
};
use iroha_crypto::{PrivateKey, PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    isi::{InstructionBox, taira_keyed_state::ScheduleTairaKeyedStateV1},
    runtime::{
        definition::{DefinitionDescriptorV1, DefinitionId, RootSelectionV1},
        lifecycle::{ChangeSetV1, RuntimeNoticeV1},
        taira_keyed_state::{
            TAIRA_KEYED_STATE_COMMITTEE_SIZE_V1, TAIRA_KEYED_STATE_MAX_CERTIFICATE_BYTES_V1,
            TAIRA_KEYED_STATE_VERSION_V1, TairaKeyedStateCertificateV1, TairaKeyedStatePlanV1,
        },
    },
};
use iroha_model_base::{chain::ChainId, peer::PeerId};

use crate::commands::sorafs::toolkit::bootstrap::{
    decode_canonical, parse_digest, read_bounded, read_pinned, read_private_key,
    read_validator_config_private_key, validate_roster, write_new,
};

const MAX_CERTIFICATE_BYTES: usize = TAIRA_KEYED_STATE_MAX_CERTIFICATE_BYTES_V1;
const MAX_ROSTER_BYTES: usize = 64 * 1024;
const MAX_SHARE_BYTES: usize = 16 * 1024;

/// Local keyed State certificate artifacts.
#[derive(Debug, clap::Args)]
pub struct KeyedState {
    /// Offline certificate operation.
    #[command(subcommand)]
    command: Command,
}

/// Offline certificate operations; no command makes network requests.
#[derive(Debug, clap::Subcommand)]
pub enum Command {
    /// Draft the exact compiled change set of the next step from a pinned selection.
    DraftChangeSet(DraftChangeSetArgs),
    /// Write the unsigned canonical plan of one step.
    Prepare(PrepareArgs),
    /// Sign a pinned draft with one explicitly selected validator credential.
    Sign(SignArgs),
    /// Verify all four validators and write one transaction-stdin instruction.
    Assemble(AssembleArgs),
}

/// Pinned State inputs to the release-owned change set constructor.
#[derive(Debug, clap::Args)]
pub struct DraftChangeSetArgs {
    /// Independently selected signed-genesis network identity.
    #[arg(long)]
    network_id: NetworkId,
    /// Height at whose block start the change set activates.
    #[arg(long)]
    effective_height: NonZeroU64,
    /// JSON RootSelectionV1 exported from authenticated runtime State.
    #[arg(long)]
    selection_json: PathBuf,
    /// Independently reviewed BLAKE3 of the selection JSON.
    #[arg(long, value_parser = parse_digest)]
    selection_blake3_hex: [u8; 32],
    /// Draft the profile cutover that follows the kernel adoption of the pinned selection, so both
    /// plans can be signed before the adoption activates. The cutover's certificate is valid only
    /// once that exact adoption is selected.
    #[arg(long)]
    after_kernel_adoption: bool,
    /// Digest of the exact successor qualification evidence.
    #[arg(long, value_parser = parse_digest)]
    qualification_hex: [u8; 32],
    /// Fresh JSON `ChangeSetV1` destination.
    #[arg(long)]
    output: PathBuf,
}

/// Independently selected step context, required again at every operation.
#[derive(Debug, Clone, clap::Args)]
pub struct ContextArgs {
    /// Exact deployment chain label.
    #[arg(long)]
    chain_id: ChainId,
    /// Genesis-derived network identity independently selected by the operator.
    #[arg(long)]
    network_id: NetworkId,
    /// Nonzero identity of this one explicitly approved operation.
    #[arg(long, value_parser = parse_digest)]
    operation_id_hex: [u8; 32],
    /// Fewest blocks between scheduling and the effective height.
    #[arg(long)]
    notice_blocks: u64,
    /// Fewest committed milliseconds between proposal and activation.
    #[arg(long)]
    notice_ms: u64,
    /// Fewest committed milliseconds between scheduling and activation.
    #[arg(long)]
    notice_approval_cushion_ms: u64,
    /// Last block timestamp that may schedule this plan, in Unix milliseconds.
    #[arg(long)]
    expires_at_unix_ms: u64,
    /// SHA-256 of the retained owner authorization that covers this step: both keyed State steps,
    /// the host profile cutover, the Parliament activation, or the restoration of the original host
    /// profile.
    #[arg(long, value_parser = parse_digest)]
    authorization_digest_hex: [u8; 32],
    /// Reviewed release evidence digest.
    #[arg(long, value_parser = parse_digest)]
    release_digest_hex: [u8; 32],
    /// Reviewed immutable definition source closure evidence digest.
    #[arg(long, value_parser = parse_digest)]
    source_closure_digest_hex: [u8; 32],
    /// Exact release-owned `ChangeSetV1` JSON produced by draft-change-set.
    #[arg(long)]
    change_set_json: PathBuf,
    /// Independently reviewed BLAKE3 of the exact change set JSON.
    #[arg(long, value_parser = parse_digest)]
    change_set_blake3_hex: [u8; 32],
    /// JSON array of four `PeerId` values in exact scheduled committee order.
    #[arg(long, value_name = "PATH")]
    roster: PathBuf,
    /// BLAKE3 of the independently reviewed roster file, lowercase hex.
    #[arg(long, value_parser = parse_digest)]
    roster_blake3_hex: [u8; 32],
}

/// Public share bound to one ordered seat of the exact four-validator plan.
#[derive(Debug, Clone, norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::taira_keyed_state::KeyedStateSignatureShare")]
struct KeyedStateSignatureShare {
    signer_index: u16,
    signature: Signature,
}

/// Expected context and a fresh output path for unsigned canonical bytes.
#[derive(Debug, clap::Args)]
pub struct PrepareArgs {
    /// Explicit expected context.
    #[command(flatten)]
    context: ContextArgs,
    /// New output file for the unsigned canonical plan; never overwritten.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
}

/// A reviewed draft pinned independently of the file being signed.
#[derive(Debug, clap::Args)]
pub struct DraftArgs {
    /// Explicit expected context.
    #[command(flatten)]
    context: ContextArgs,
    /// Canonical unsigned plan produced by prepare.
    #[arg(long, value_name = "PATH")]
    draft: PathBuf,
    /// BLAKE3 of the reviewed unsigned draft, lowercase hex.
    #[arg(long, value_parser = parse_digest)]
    draft_blake3_hex: [u8; 32],
}

/// One validator's runtime-only signing input.
#[derive(Debug, clap::Args)]
#[command(group(
    clap::ArgGroup::new("validator_key")
        .required(true)
        .args(["private_key_file", "validator_config"])
))]
pub struct SignArgs {
    /// Reviewed plan and expected context.
    #[command(flatten)]
    draft: DraftArgs,
    /// Zero-based seat of this validator in the independently selected ordered roster.
    #[arg(long)]
    signer_index: u16,
    /// Owner-private, single-link, non-symlink file containing a native private key.
    #[arg(long, value_name = "PATH")]
    private_key_file: Option<PathBuf>,
    /// The validator's own owner-private configuration (for example its `live.toml`). Its
    /// top-level `private_key` is read in memory, so the key is never copied into another file.
    #[arg(long, value_name = "PATH")]
    validator_config: Option<PathBuf>,
    /// New public canonical signature-share file; never overwritten.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
}

/// Exactly four public signature shares and a transaction-stdin destination.
#[derive(Debug, clap::Args)]
pub struct AssembleArgs {
    /// Reviewed plan and expected context.
    #[command(flatten)]
    draft: DraftArgs,
    /// Canonical signature-share file; repeat for all four distinct validators.
    #[arg(long, value_name = "PATH", required = true)]
    signature: Vec<PathBuf>,
    /// New JSON file containing only the schedule instruction array for iroha tx stdin.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
}

impl KeyedState {
    /// Run without reading a client configuration or contacting a node.
    ///
    /// # Errors
    /// Any input differs from its pin or from the expected context, or an output already exists.
    pub(crate) fn run_without_client_config(&self, out: &mut impl Write) -> Result<()> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_millis()
            .try_into()
            .map_err(|_| eyre!("clock is out of range"))?;
        self.command
            .execute(now_ms, out)
            .wrap_err("Taira keyed State")
    }
}

impl Command {
    fn execute(&self, now_ms: u64, out: &mut impl Write) -> Result<()> {
        match self {
            Self::DraftChangeSet(args) => {
                let (step, change_set) = args.change_set()?;
                let bytes = norito::json::to_vec(&change_set)?;
                write_new(&args.output, &bytes)?;
                writeln!(
                    out,
                    "step={}",
                    match step {
                        KeyedStateStep::KernelAdoption => "kernel_adoption",
                        KeyedStateStep::ProfileCutover => "profile_cutover",
                        KeyedStateStep::HostProfileCutover => "host_profile_cutover",
                        KeyedStateStep::ParliamentActivation => "parliament_activation",
                        KeyedStateStep::BaselineHostProfileRestoration => {
                            "baseline_host_profile_restoration"
                        }
                    }
                )?;
                writeln!(out, "predecessor={}", change_set.predecessor)?;
                writeln!(out, "successor={}", change_set.successor)?;
                writeln!(out, "published_definitions={}", change_set.publish.len())?;
                writeln!(out, "published_digest={}", published_digest(&change_set)?)?;
                writeln!(
                    out,
                    "change_set_blake3_hex={}",
                    blake3::hash(&bytes).to_hex()
                )?;
            }
            Self::Prepare(args) => {
                let roster = args.context.load_roster()?;
                let plan = prepare(&args.context, &roster, now_ms)?;
                let bytes = plan.to_bytes()?;
                write_new(&args.output, &bytes)?;
                writeln!(out, "draft_blake3_hex={}", blake3::hash(&bytes).to_hex())?;
                writeln!(out, "plan_id_hex={}", hex::encode(plan.id()?))?;
                writeln!(out, "change_set_id={}", plan.change_set.id()?)?;
            }
            Self::Sign(args) => {
                let (draft, roster) = args.draft.load(now_ms)?;
                let key = match (&args.private_key_file, &args.validator_config) {
                    (Some(path), None) => read_private_key(path)?,
                    (None, Some(path)) => read_validator_config_private_key(path)?,
                    _ => {
                        eyre::bail!("name exactly one of --private-key-file or --validator-config")
                    }
                };
                let share = sign(&draft, &roster, args.signer_index, &key)?;
                write_new(&args.output, &norito::encode_canonical(&share)?)?;
            }
            Self::Assemble(args) => {
                let (draft, _) = args.draft.load(now_ms)?;
                let shares = args
                    .signature
                    .iter()
                    .map(|path| decode_canonical(&read_bounded(path, MAX_SHARE_BYTES)?))
                    .collect::<Result<Vec<KeyedStateSignatureShare>>>()?;
                let certificate = assemble(draft, shares)?;
                let instruction = InstructionBox::from(ScheduleTairaKeyedStateV1 { certificate });
                let json =
                    norito::json::to_vec(&vec![STANDARD.encode(norito::to_bytes(&instruction)?)])?;
                write_new(&args.output, &json)?;
            }
        }
        Ok(())
    }
}

impl DraftChangeSetArgs {
    fn change_set(&self) -> Result<(KeyedStateStep, ChangeSetV1)> {
        let selection: RootSelectionV1 = norito::json::from_slice(&read_pinned(
            &self.selection_json,
            MAX_CERTIFICATE_BYTES,
            self.selection_blake3_hex,
        )?)?;
        ensure!(
            self.qualification_hex != [0; 32],
            "qualification digest must be nonzero"
        );
        // No route exports published definitions, and on Taira's lineage they are a function of
        // this release: the repaired chain's, what the Time and Ironwood change set published, and
        // then what the kernel adoption publishes. The signed change set lists what it publishes,
        // and the boundary compares it with real State.
        let (repaired, mut published) = taira_repaired_chain(self.network_id)?;
        let activated =
            taira_time_ironwood_change_set(self.network_id, 2, [1; 32], &repaired, &published)?
                .apply(&repaired, &published)
                .map_err(|error| eyre!("{error}"))?;
        published.extend(activated.published);
        let draft =
            |selection: &RootSelectionV1,
             published: &BTreeMap<DefinitionId, DefinitionDescriptorV1>| {
                taira_next_change_set(
                    self.network_id,
                    selection,
                    published,
                    self.effective_height.get(),
                    self.qualification_hex,
                )
                .map_err(|error| eyre!("{error}"))
            };
        let (_, adoption) = draft(&activated.selection, &published)?;
        if selection == activated.selection && !self.after_kernel_adoption {
            return Ok((KeyedStateStep::KernelAdoption, adoption));
        }
        let adopted = adoption
            .apply(&activated.selection, &published)
            .map_err(|error| eyre!("{error}"))?;
        if iroha_core::runtime::keyed_state::selected(&selection) {
            // A keyed selection: on Taira's retired host profile the third step moves it onto
            // the profile this release executes; on that profile the fourth activates the
            // anonymous Parliament family, and with the family installed the last restores the
            // original host profile. The two keyed steps published what this release's lineage
            // publishes, the host profile cutover publishes only this release's host profile, and
            // the activation only the family's definitions, none of which an earlier step
            // published.
            ensure!(
                !self.after_kernel_adoption,
                "the pinned selection is already keyed; draft its next step directly"
            );
            published.extend(adopted.published);
            let (_, cutover) = draft(&adopted.selection, &published)?;
            let keyed = cutover
                .apply(&adopted.selection, &published)
                .map_err(|error| eyre!("{error}"))?;
            published.extend(keyed.published);
            if iroha_core::runtime::retired_host_profile::selected(&selection) {
                let (step, change) = draft(&selection, &published)?;
                ensure!(
                    step == KeyedStateStep::HostProfileCutover,
                    "the keyed selection of the retired host profile did not lead to the host \
                     profile cutover"
                );
                return Ok((step, change));
            }
            // The host profile cutover the pinned selection took published this release's
            // profile, which the activation's host profile rule reads; the lineage's keyed
            // selection takes the same cutover.
            let (lineage_step, host) = draft(&keyed.selection, &published)?;
            ensure!(
                lineage_step == KeyedStateStep::HostProfileCutover,
                "this release's Taira lineage does not reach the host profile cutover"
            );
            let executed = host
                .apply(&keyed.selection, &published)
                .map_err(|error| eyre!("{error}"))?;
            published.extend(executed.published);
            if iroha_core::runtime::parliament_anonymous_installed(&selection)
                .map_err(|error| eyre!("{error}"))?
            {
                let (lineage_step, activation) = draft(&executed.selection, &published)?;
                ensure!(
                    lineage_step == KeyedStateStep::ParliamentActivation,
                    "this release's Taira lineage does not reach the Parliament activation"
                );
                published.extend(
                    activation
                        .apply(&executed.selection, &published)
                        .map_err(|error| eyre!("{error}"))?
                        .published,
                );
                let (step, restoration) = draft(&selection, &published)?;
                ensure!(
                    step == KeyedStateStep::BaselineHostProfileRestoration,
                    "the selection with the anonymous Parliament family did not lead to the \
                     restoration of the original host profile"
                );
                return Ok((step, restoration));
            }
            let (step, activation) = draft(&selection, &published)?;
            ensure!(
                step == KeyedStateStep::ParliamentActivation,
                "the keyed selection did not lead to the Parliament activation"
            );
            return Ok((step, activation));
        }
        ensure!(
            selection == activated.selection || selection == adopted.selection,
            "the pinned selection is neither Taira's Time and Ironwood selection, its kernel \
             adoption nor a keyed selection"
        );
        ensure!(
            selection == activated.selection || !self.after_kernel_adoption,
            "the pinned selection already adopted the kernel; draft its cutover directly"
        );
        published.extend(adopted.published);
        let (step, cutover) = draft(&adopted.selection, &published)?;
        ensure!(
            step == KeyedStateStep::ProfileCutover,
            "the kernel adoption did not lead to the profile cutover"
        );
        Ok((step, cutover))
    }
}

impl ContextArgs {
    fn load_roster(&self) -> Result<Vec<PeerId>> {
        let bytes = read_pinned(&self.roster, MAX_ROSTER_BYTES, self.roster_blake3_hex)?;
        let roster: Vec<PeerId> =
            norito::json::from_slice(&bytes).wrap_err("invalid ordered roster JSON")?;
        validate_roster(&roster)?;
        Ok(roster)
    }
}

impl DraftArgs {
    fn load(&self, now_ms: u64) -> Result<(TairaKeyedStatePlanV1, Vec<PeerId>)> {
        let roster = self.context.load_roster()?;
        let bytes = read_pinned(&self.draft, MAX_CERTIFICATE_BYTES, self.draft_blake3_hex)?;
        let draft = TairaKeyedStatePlanV1::from_bytes(&bytes)?;
        ensure!(
            draft == prepare(&self.context, &roster, now_ms)?,
            "draft differs from the independently selected context or pinned inputs"
        );
        Ok((draft, roster))
    }
}

/// The only plan these inputs allow. Core still recomputes the change set at the boundary.
fn prepare(context: &ContextArgs, roster: &[PeerId], now_ms: u64) -> Result<TairaKeyedStatePlanV1> {
    validate_roster(roster)?;
    ensure!(
        context.expires_at_unix_ms > now_ms,
        "keyed State plan has expired"
    );
    let change_set: ChangeSetV1 = norito::json::from_slice(&read_pinned(
        &context.change_set_json,
        MAX_CERTIFICATE_BYTES,
        context.change_set_blake3_hex,
    )?)?;
    let committee = roster
        .iter()
        .map(|peer| peer.public_key().clone())
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| eyre!("the certificate requires four validators"))?;
    let plan = TairaKeyedStatePlanV1 {
        version: TAIRA_KEYED_STATE_VERSION_V1,
        chain_id: context.chain_id.clone(),
        network_id: context.network_id,
        operation_id: context.operation_id_hex,
        change_set,
        notice: RuntimeNoticeV1 {
            blocks: context.notice_blocks,
            ms: context.notice_ms,
            approval_cushion_ms: context.notice_approval_cushion_ms,
        },
        committee,
        expires_at_unix_ms: context.expires_at_unix_ms,
        authorization_digest: context.authorization_digest_hex,
        release_digest: context.release_digest_hex,
        source_closure_digest: context.source_closure_digest_hex,
    };
    plan.validate()?;
    Ok(plan)
}

fn sign(
    draft: &TairaKeyedStatePlanV1,
    roster: &[PeerId],
    seat: u16,
    key: &PrivateKey,
) -> Result<KeyedStateSignatureShare> {
    validate_roster(roster)?;
    ensure!(
        roster
            .iter()
            .map(|peer| peer.public_key())
            .eq(draft.committee.iter()),
        "draft committee differs from roster"
    );
    let peer = roster
        .get(usize::from(seat))
        .ok_or_else(|| eyre!("signer seat is outside roster"))?;
    let public = PublicKey::from_private_key(key)
        .map_err(|_| eyre!("cannot derive validator public key"))?;
    ensure!(
        &public == peer.public_key(),
        "validator credential does not match selected roster seat"
    );
    let preimage = draft.signing_bytes()?;
    let signature =
        Signature::try_new(key, &preimage).map_err(|_| eyre!("validator signature failed"))?;
    signature
        .verify(&public, &preimage)
        .map_err(|_| eyre!("validator signature self-check failed"))?;
    Ok(KeyedStateSignatureShare {
        signer_index: seat,
        signature,
    })
}

fn assemble(
    draft: TairaKeyedStatePlanV1,
    mut shares: Vec<KeyedStateSignatureShare>,
) -> Result<TairaKeyedStateCertificateV1> {
    ensure!(
        shares.len() == TAIRA_KEYED_STATE_COMMITTEE_SIZE_V1,
        "supply all four signature shares"
    );
    shares.sort_by_key(|share| share.signer_index);
    ensure!(
        shares
            .iter()
            .enumerate()
            .all(|(index, share)| usize::from(share.signer_index) == index),
        "signature shares must cover each of the four distinct seats exactly once"
    );
    let signatures = shares
        .into_iter()
        .map(|share| share.signature)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| eyre!("the certificate requires four signatures"))?;
    let certificate = TairaKeyedStateCertificateV1 {
        plan: draft,
        signatures,
    };
    certificate.verify()?;
    Ok(certificate)
}

#[cfg(test)]
mod tests;
