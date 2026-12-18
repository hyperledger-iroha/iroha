//! Package public rotation evidence without loading a validator key, issuing
//! a transaction or giving a status response authority over the trust root.
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

use eyre::{Result, ensure, eyre};
use iroha_allocation::AllocationBudget;
use iroha_core::{
    beacon::ceremony::MAX_GLOBAL_BEACON_CEREMONY_JSON_BYTES_V1,
    sumeragi::native_journal::NativeJournalError,
    validator_committee_evidence::{
        COMMITTEE_PROVISIONING_EVIDENCE_MAX_BYTES_V1 as MAX_BYTES, CommitteeHistoryPagesV1,
        ValidatorCommitteeProvisioningEvidenceV1, ValidatorCommitteeSelectionEvidenceV1,
        verify_paged_validator_committee_provisioning_evidence_v1,
        verify_paged_validator_committee_selection_evidence_v1,
        verify_validator_committee_provisioning_evidence_v1,
        verify_validator_committee_selection_evidence_v1,
    },
};
use iroha_data_model::{
    isi::{
        InstructionBox,
        consensus_keys::{
            ApplyThresholdKeyLifecycleCertificateV1, ThresholdKeyLifecycleCertificateV1,
        },
    },
    nexus::ValidatorCommitteeStatusV1,
    sumeragi::finality::{
        NATIVE_FINALITY_MAX_BLOCK_BYTES, NATIVE_FINALITY_MAX_BLOCK_COUNT, NativeFinalityJournal,
        NativeFinalityLimits,
    },
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use zeroize::Zeroizing;

use crate::{Run, RunContext};

mod collect;

#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Collect a bounded Global journal page from public finality proofs.
    /// The page is untrusted until an export verifies all pages from signed genesis
    CollectHistoryPage(collect::Page),
    /// Verify the frozen E+2 attempt from its independently pinned signed genesis
    ExportSelectionEvidence(Source),
    /// Verify the selection, complete pending transcript and incumbent quorum
    ExportCustodyEvidence {
        #[command(flatten)]
        source: Source,
        /// Original single-instruction JSON emitted by beacon-bootstrap assemble-rotation
        #[arg(long)]
        install: PathBuf,
    },
}

#[derive(clap::Args, Debug)]
pub struct Source {
    /// Canonical Norito validator-committee status, including both finality attachments
    #[arg(long)]
    status: PathBuf,
    /// Terminal canonical NativeFinalityJournal embedded in the evidence. Without
    /// preceding pages this contains signed genesis through the observed tip
    #[arg(long)]
    journal: PathBuf,
    /// Repeat in order from signed genesis for canonical NativeFinalityJournal
    /// pages preceding --journal. Keep these files and supply them to the daemon
    /// in the same order. The evidence file omits these pages
    #[arg(long, requires = "history_max_bytes")]
    history_page: Vec<PathBuf>,
    /// Aggregate byte limit for all canonical journal files including --journal
    /// and all frame headers. Required only with --history-page
    #[arg(long, requires = "history_page")]
    history_max_bytes: Option<NonZeroUsize>,
    /// Cumulative block limit from signed genesis, including rotation phases.
    /// Defaults to the per-journal block limit. Does not change that limit.
    #[arg(long, requires = "history_page")]
    history_max_blocks: Option<NonZeroUsize>,
    /// Independently expected target epoch
    #[arg(long)]
    target_epoch: u64,
    /// Independently expected 32-byte transition digest, as 64 hexadecimal digits
    #[arg(long, value_parser = parse_transition)]
    transition_id: [u8; 32],
    /// Original verification pool and cumulative decoder allowance
    #[arg(long)]
    verification_bytes: NonZeroUsize,
    /// New evidence file in an existing private directory
    #[arg(long)]
    output: PathBuf,
}

fn parse_transition(value: &str) -> Result<[u8; 32], String> {
    const ERROR: &str = "expected a nonzero 64-digit hexadecimal transition identifier";
    if value.len() != 64 {
        return Err(ERROR.into());
    }
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).map_err(|_| ERROR)?;
    if bytes == [0; 32] {
        return Err(ERROR.into());
    }
    Ok(bytes)
}

fn read_bytes(path: &Path, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let parent = OwnerDirectory::open(
        path.parent()
            .ok_or_else(|| eyre!("missing input directory"))?,
    )?;
    let bytes = parent.read_regular(
        path.file_name()
            .ok_or_else(|| eyre!("missing input file name"))?,
        limit,
    )?;
    ensure!(!bytes.is_empty(), "empty committee evidence input");
    Ok(bytes)
}

fn read_input<T>(path: &Path, limit: usize, read: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
    let bytes = read_bytes(path, limit)?;
    read(&bytes)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = PrivateDirectory::open(
        path.parent()
            .ok_or_else(|| eyre!("missing output directory"))?,
    )?;
    parent.write_atomic(
        path.file_name()
            .ok_or_else(|| eyre!("missing output name"))?,
        bytes,
        PublishMode::CreateNew,
    )?;
    Ok(())
}

// Bound the terminal file before allocation. Its entire canonical frame
// counts against the aggregate even though it is embedded in the output.
fn read_terminal(
    path: &Path,
    limits: NativeFinalityLimits,
    max_bytes: Option<NonZeroUsize>,
) -> Result<NativeFinalityJournal> {
    let cap = max_bytes.map_or(limits.journal_bytes, |max| {
        limits.journal_bytes.min(max.get())
    });
    read_input(path, cap, |bytes| {
        Ok(NativeFinalityJournal::decode(bytes, limits)?)
    })
}

// Only open the next original file when Core requests it. The caller's
// aggregate allowance constrains the read before any backing is allocated.
fn preceding_pages(
    paths: &[PathBuf],
    mut remaining: usize,
    page_limit: usize,
) -> impl Iterator<Item = Result<Vec<u8>, NativeJournalError>> + '_ {
    paths.iter().map(move |path| {
        if remaining == 0 {
            return Err("committee history byte limit exhausted".into());
        }
        let mut bytes = read_bytes(path, page_limit.min(remaining)).map_err(|error| {
            NativeJournalError::Invalid(format!(
                "cannot read bounded history page {}: {error}",
                path.display()
            ))
        })?;
        remaining = remaining
            .checked_sub(bytes.len())
            .ok_or("committee history byte limit exceeded")?;
        Ok(std::mem::take(&mut *bytes))
    })
}

fn install_certificate(
    bytes: &[u8],
    allocated: usize,
) -> Result<ThresholdKeyLifecycleCertificateV1> {
    let limits = norito::DecodeLimits::new(
        iroha_core::state::THRESHOLD_KEY_LIFECYCLE_PUBLIC_STATE_MAX_BYTES_V1,
        MAX_GLOBAL_BEACON_CEREMONY_JSON_BYTES_V1,
        MAX_GLOBAL_BEACON_CEREMONY_JSON_BYTES_V1,
        allocated,
        64,
    );
    norito::json::preflight_slice(
        bytes,
        norito::json::JsonPreflightLimits::from_decode_limits(
            MAX_GLOBAL_BEACON_CEREMONY_JSON_BYTES_V1,
            limits,
        ),
    )
    .map_err(|error| eyre!("installation exceeds JSON bounds: {error}"))?;
    let instructions: Vec<InstructionBox> =
        norito::with_decode_limits_scope(limits, || norito::json::from_slice(bytes))?;
    let [instruction] = instructions.as_slice() else {
        return Err(eyre!("expected exactly one beacon installation"));
    };
    let install = instruction
        .as_any()
        .downcast_ref::<ApplyThresholdKeyLifecycleCertificateV1>()
        .ok_or_else(|| eyre!("expected a native lifecycle instruction"))?;
    // Only consume the exact public artifact the assembler produced. No
    // ignored fields, duplicate keys or additional instructions.
    ensure!(
        norito::json::to_vec(&instructions)? == bytes,
        "noncanonical beacon installation"
    );
    Ok(install.certificate.clone())
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let (source, install) = match self {
            Self::CollectHistoryPage(page) => return page.run(context),
            Self::ExportSelectionEvidence(source) => (source, None),
            Self::ExportCustodyEvidence { source, install } => (source, Some(install)),
        };
        let config = context.config();
        let network = config.network_id;
        let allocated = source.verification_bytes.get();
        let budget = AllocationBudget::new(allocated);
        let limits = NativeFinalityLimits {
            block_bytes: NATIVE_FINALITY_MAX_BLOCK_BYTES,
            block_count: NATIVE_FINALITY_MAX_BLOCK_COUNT,
            journal_bytes: MAX_BYTES,
            allocated_bytes: allocated,
        };
        iroha_genesis::init_instruction_registry();
        let status: ValidatorCommitteeStatusV1 = read_input(&source.status, MAX_BYTES, |bytes| {
            let admission = limits
                .journal_decode_limits()
                .map_err(|error| eyre!(error))?;
            Ok(norito::with_decode_limits_scope(admission, || {
                norito::decode_canonical_with_limits(
                    bytes,
                    norito::canonical_decode_limits(bytes.len()),
                )
            })?)
        })?;
        ensure!(
            status.network_id == network && status.target_epoch == source.target_epoch,
            "status differs from the configured network or target epoch"
        );
        let selected = status
            .selected
            .as_ref()
            .ok_or_else(|| eyre!("no frozen committee"))?;
        ensure!(
            selected
                .transition
                .preparation
                .transition_id()
                .map_err(|reason| eyre!(reason))?
                == source.transition_id,
            "status differs from the expected committee attempt"
        );
        let finality_journal = read_terminal(&source.journal, limits, source.history_max_bytes)?;
        let history = match (source.history_page.is_empty(), source.history_max_bytes) {
            (true, None) if source.history_max_blocks.is_none() => None,
            (false, Some(maximum)) => {
                let max_bytes = maximum.get();
                let remaining = max_bytes
                    .checked_sub(norito::canonical_frame_len(&finality_journal)?)
                    .ok_or_else(|| eyre!("terminal journal exceeds history limit"))?;
                Some(CommitteeHistoryPagesV1 {
                    pages: preceding_pages(&source.history_page, remaining, limits.journal_bytes),
                    max_bytes,
                    max_blocks: source
                        .history_max_blocks
                        .map_or(limits.block_count, NonZeroUsize::get),
                })
            }
            _ => {
                return Err(eyre!(
                    "supply --history-page and --history-max-bytes together"
                ));
            }
        };
        let bytes = if let Some(install) = install {
            let beacon_finalization = read_input(
                &install,
                MAX_GLOBAL_BEACON_CEREMONY_JSON_BYTES_V1,
                |bytes| install_certificate(bytes, allocated),
            )?;
            let evidence = ValidatorCommitteeProvisioningEvidenceV1 {
                status,
                finality_journal,
                beacon_finalization,
            };
            if let Some(history) = history {
                verify_paged_validator_committee_provisioning_evidence_v1(
                    &evidence,
                    &config.chain,
                    network,
                    source.target_epoch,
                    source.transition_id,
                    limits,
                    &budget,
                    history,
                )?;
            } else {
                verify_validator_committee_provisioning_evidence_v1(
                    &evidence,
                    &config.chain,
                    network,
                    source.target_epoch,
                    source.transition_id,
                    limits,
                    &budget,
                )?;
            }
            norito::encode_canonical(&evidence)?
        } else {
            let evidence = ValidatorCommitteeSelectionEvidenceV1 {
                status,
                finality_journal,
            };
            if let Some(history) = history {
                verify_paged_validator_committee_selection_evidence_v1(
                    &evidence,
                    &config.chain,
                    network,
                    source.target_epoch,
                    source.transition_id,
                    limits,
                    &budget,
                    history,
                )?;
            } else {
                verify_validator_committee_selection_evidence_v1(
                    &evidence,
                    &config.chain,
                    network,
                    source.target_epoch,
                    source.transition_id,
                    limits,
                    &budget,
                )?;
            }
            norito::encode_canonical(&evidence)?
        };
        ensure!(
            bytes.len() <= MAX_BYTES,
            "committee evidence exceeds its transport bound"
        );
        write_new(&source.output, &bytes)?;
        context.println(format!(
            "Verified committee evidence for epoch {} ({} bytes)",
            source.target_epoch,
            bytes.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        block::BlockHeader, isi::consensus_keys::ThresholdKeyLifecycleActionV1,
    };

    #[derive(Parser)]
    #[command(no_binary_name = true)]
    struct Wrapper {
        #[command(subcommand)]
        command: Command,
    }

    #[test]
    fn collection_requires_explicit_positive_heights_and_a_bounded_timeout() {
        let parse = |from: &str, through: &str, extra: &[&str]| {
            Wrapper::try_parse_from(
                [
                    "collect-history-page",
                    "--from",
                    from,
                    "--through",
                    through,
                    "--output",
                    "page",
                ]
                .into_iter()
                .chain(extra.iter().copied()),
            )
        };
        assert!(parse("1", "12", &[]).is_ok());
        assert!(parse("2", "2", &["--timeout-ms", "5000"]).is_ok());
        assert!(parse("0", "1", &[]).is_err());
        assert!(parse("1", "0", &[]).is_err());
        assert!(parse("1", "2", &["--timeout-ms", "0"]).is_err());
        assert!(parse("1", "2", &["--install", "unused"]).is_err());
    }

    #[test]
    fn both_exports_require_a_positive_budget_iff_preceding_pages_are_supplied() {
        let id = "01".repeat(32);
        for name in ["export-selection-evidence", "export-custody-evidence"] {
            let mut args = vec![
                name,
                "--status",
                "status",
                "--journal",
                "last",
                "--target-epoch",
                "7",
                "--transition-id",
                id.as_str(),
                "--verification-bytes",
                "4096",
                "--output",
                "result",
            ];
            if name == "export-custody-evidence" {
                args.extend(["--install", "install.json"]);
            }
            let parse = |extra: &[&str]| Wrapper::try_parse_from(args.iter().chain(extra).copied());
            assert!(parse(&[]).is_ok());
            assert!(parse(&["--history-max-bytes", "4096"]).is_err());
            assert!(parse(&["--history-max-blocks", "8192"]).is_err());
            assert!(
                parse(&[
                    "--history-page",
                    "first",
                    "--history-max-bytes",
                    "512",
                    "--history-max-blocks",
                    "0"
                ])
                .is_err()
            );
            assert!(parse(&["--history-page", "first"]).is_err());
            assert!(parse(&["--history-page", "first", "--history-max-bytes", "0"]).is_err());
            let parsed = parse(&[
                "--history-page",
                "z",
                "--history-page",
                "a",
                "--history-max-bytes",
                "2048",
            ])
            .unwrap();
            let source = match parsed.command {
                Command::CollectHistoryPage(_) => panic!("expected an export command"),
                Command::ExportSelectionEvidence(source)
                | Command::ExportCustodyEvidence { source, .. } => source,
            };
            assert_eq!(source.history_max_bytes, NonZeroUsize::new(2048));
            assert_eq!(
                source.history_page,
                [PathBuf::from("z"), PathBuf::from("a")]
            );
            assert_eq!(source.journal, PathBuf::from("last"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn page_input_is_lazy_and_obeys_frame_and_aggregate_limits() {
        use iroha_data_model::sumeragi::finality::NativeFinalityArtifact;
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let write = |path: &Path, data: &[u8]| {
            fs::write(path, data).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        };
        let frames = [dir.path().join("a"), dir.path().join("b")];
        write(&frames[0], b"one");
        let mut pages = preceding_pages(&frames, 7, 4);
        assert_eq!(pages.next().unwrap().unwrap(), b"one");
        write(&frames[1], b"last");
        assert_eq!(pages.next().unwrap().unwrap(), b"last");
        assert!(pages.next().is_none());
        for (remaining, per_page) in [(6, 4), (7, 3), (3, 4)] {
            let mut pages = preceding_pages(&frames, remaining, per_page);
            assert!(pages.next().unwrap().is_ok());
            assert!(pages.next().unwrap().is_err());
        }
        write(&frames[0], &[]);
        assert!(preceding_pages(&frames, 7, 4).next().unwrap().is_err());

        // This tests archive framing only. The Core verifier authenticates
        // the actual blocks, parent links and committee evidence separately.
        let journal = NativeFinalityJournal {
            blocks: vec![NativeFinalityArtifact {
                block_wire: vec![1, 2, 3],
            }],
        };
        let bytes = norito::encode_canonical(&journal).unwrap();
        write(&frames[1], &bytes);
        let limits = NativeFinalityLimits {
            block_bytes: 1024,
            journal_bytes: 2048,
            block_count: 4,
            allocated_bytes: 65536,
        };
        assert_eq!(read_terminal(&frames[1], limits, None).unwrap(), journal);
        assert_eq!(
            read_terminal(&frames[1], limits, NonZeroUsize::new(bytes.len())).unwrap(),
            journal
        );
        assert!(read_terminal(&frames[1], limits, NonZeroUsize::new(bytes.len() - 1)).is_err());
    }

    #[test]
    fn export_distinguishes_the_installer_output_from_other_inputs() {
        iroha_genesis::init_instruction_registry();
        let certificate = ThresholdKeyLifecycleCertificateV1 {
            version: 1,
            action: ThresholdKeyLifecycleActionV1::FinalizeGlobalBeaconKey,
            expected_active_session_id: Some([2; 32]),
            effective_height: 15,
            network_id: iroha_data_model::NetworkId::from_genesis_hash(
                HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"export-install")),
            ),
            roster_hash: [3; 32],
            committee_size: 4,
            quorum: 3,
            session_id: [4; 32],
            transcript_hash: [5; 32],
            public_state: vec![0, 1, 2, 255],
            signatures: Vec::new(),
        };
        let instructions = vec![InstructionBox::from(
            ApplyThresholdKeyLifecycleCertificateV1 {
                certificate: certificate.clone(),
            },
        )];
        let mut bytes = norito::json::to_vec(&instructions).unwrap();
        let limit = 8 * 1024 * 1024;
        // Extracting a certificate alone confers no authority. Core must still
        // verify the selected target, transcript and exact signature quorum.
        assert_eq!(install_certificate(&bytes, limit).unwrap(), certificate);
        bytes.push(b' ');
        assert!(install_certificate(&bytes, limit).is_err());
        let repeated = format!(
            "[{},{}]",
            norito::json::to_json(&instructions[0]).unwrap(),
            norito::json::to_json(&instructions[0]).unwrap()
        );
        assert!(install_certificate(repeated.as_bytes(), limit).is_err());
        assert!(install_certificate(b"[]", limit).is_err());
        assert!(install_certificate(b"{}", limit).is_err());
    }
}
