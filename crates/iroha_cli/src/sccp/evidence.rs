//! Original-root forgery candidates, durable submission and committed evidence status.

use super::{AnchorArgs, blocking, flows, node_reads, origin};
use crate::{Run, RunContext};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::data_model::{
    isi::sccp::SubmitSccpForgeryEvidenceV1,
    sccp::{generation::SccpAnchorV1, native::SccpForgeryRuleV1},
};
use iroha_sccp::v1::{
    evidence::forgery_evidence_id,
    finality::{SccpFinalityHeaderV1, verify_certificate},
};
use std::{
    io::Read as _,
    path::{Path, PathBuf},
};

const MAX_EVIDENCE_JSON: u64 = 32 * 1024;

/// Forgery evidence commands backed by original certified state.
#[derive(Debug, clap::Subcommand)]
pub enum Command {
    /// Verify a destination certificate against an original native cut and build a candidate.
    Build(BuildArgs),
    /// Recheck and durably submit an original-root evidence candidate.
    Submit(SubmitArgs),
    /// Read one committed record or a bounded page of original evidence statuses.
    Status(StatusArgs),
    /// Read an original completed-chunk anchor witness.
    Anchor(AnchorArgs),
}

/// Candidate construction from an exact fixed certificate.
#[derive(Debug, clap::Args)]
pub struct BuildArgs {
    /// Independently selected genesis and complete certified World cut.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// Norito JSON `SubmitSccpForgeryEvidenceV1`; any supplied anchor is replaced from the node.
    #[arg(long)]
    certificate: PathBuf,
}

/// Durable candidate recheck and submission.
#[derive(Debug, clap::Args)]
pub struct SubmitArgs {
    /// Independently selected genesis and complete certified World cut.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// One evidence build result or one object from a monitor report's candidates array (Norito JSON, at most 32 KiB).
    #[arg(long)]
    candidate: PathBuf,
    /// Durable operation selection; defaults to the deterministic evidence id.
    #[command(flatten)]
    flow: flows::FlowArgs,
}

/// Exact evidence selection or bounded forward pagination.
#[derive(Debug, clap::Args)]
pub struct StatusArgs {
    /// Exact 32-byte evidence id; mutually exclusive with paging arguments.
    #[arg(long, conflicts_with_all = ["after", "limit"])]
    evidence_id: Option<String>,
    /// Exclusive evidence-id cursor from the previous page.
    #[arg(long)]
    after: Option<String>,
    /// Page size, at most 64; defaults to 64.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=64))]
    limit: Option<u32>,
}

/// A locally verified mismatch at a selected original cut, awaiting current Core admission.
#[derive(Debug, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct Candidate {
    pub network_id: [u8; 32],
    pub consensus_instance: [u8; 32],
    pub observed_at_height: u64,
    pub evidence_id: [u8; 32],
    pub rule: SccpForgeryRuleV1,
    pub evidence: SubmitSccpForgeryEvidenceV1,
}

fn read_json<T: norito::json::JsonDeserialize>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_EVIDENCE_JSON + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= MAX_EVIDENCE_JSON,
        "evidence JSON must fit its 32 KiB input bound"
    );
    norito::json::from_slice(&bytes).wrap_err("decode SCCP evidence JSON")
}

fn classify(
    height: u64,
    generation_start: u64,
    generation_end: Option<u64>,
    tip: u64,
    block_hash: [u8; 32],
    result: [u8; 32],
    anchor: impl FnOnce() -> Result<SccpAnchorV1>,
) -> Result<Option<SccpForgeryRuleV1>> {
    if height < generation_start || generation_end.is_some_and(|end| height > end) {
        return Ok(Some(SccpForgeryRuleV1::E1));
    }
    if height > tip {
        return Ok(Some(SccpForgeryRuleV1::E2));
    }
    let anchor = anchor()?;
    if block_hash != anchor.core_hash {
        return Ok(Some(SccpForgeryRuleV1::E3));
    }
    if result != anchor.result {
        return Ok(Some(SccpForgeryRuleV1::E4));
    }
    Ok(None)
}

/// Reopen the exact retained Global decision under the caller's authenticated cut.
pub(super) fn inspect(
    client: &iroha::blocking::Client,
    original: &origin::AuthenticatedOrigin,
    mut evidence: SubmitSccpForgeryEvidenceV1,
) -> Result<Option<Candidate>> {
    let header = SccpFinalityHeaderV1::parse(&evidence.header)?;
    ensure!(
        header.is_active(),
        "NotEvidence: the certificate is inactive"
    );
    ensure!(
        header.network_id() == original.network,
        "NotEvidence: the certificate names another network"
    );
    let generation = original.evidence_generation(
        header.generation(),
        header.committee_root(),
        client.sccp().committee(header.generation())?,
    )?;
    let certified = verify_certificate(
        &original.instance,
        &evidence.qc,
        &evidence.header,
        &evidence.aggregate_signature,
        &generation.keys,
    )?;
    // E1 and E2 are conclusive from the authenticated tenure and tip.
    // An unavailable historical decision must not suppress either rule.
    let mut anchor = None;
    let Some(rule) = classify(
        header.height(),
        generation.start_height,
        generation.end.map(|end| end.end_height),
        original.height(),
        certified.qc.block_hash,
        certified.result,
        || {
            anchor = original.evidence_anchor(header.height(), |height| {
                node_reads::certificate(
                    client.client(),
                    height,
                    iroha::data_model::block::consensus::SumeragiRootScope::Global,
                )
            })?;
            anchor.ok_or_else(|| eyre!("original native anchor unavailable"))
        },
    )?
    else {
        return Ok(None);
    };
    evidence.anchor = None;
    if matches!(rule, SccpForgeryRuleV1::E3 | SccpForgeryRuleV1::E4) {
        evidence.anchor = original.completed_witness(
            header.height(),
            anchor.ok_or_else(|| eyre!("original native anchor unavailable"))?,
            |height| Ok(client.sccp().anchor_witness(height)?),
        )?;
    }
    Ok(Some(Candidate {
        network_id: original.network,
        consensus_instance: original.instance,
        observed_at_height: original.height(),
        evidence_id: forgery_evidence_id(
            generation.generation,
            &certified.message,
            certified.qc.signers,
        ),
        rule,
        evidence,
    }))
}

fn build(
    client: &iroha::blocking::Client,
    original: &origin::AuthenticatedOrigin,
    evidence: SubmitSccpForgeryEvidenceV1,
) -> Result<Candidate> {
    inspect(client, original, evidence)?.ok_or_else(|| {
        eyre!("NotEvidence: the certificate names the original native block and result")
    })
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client = blocking(context)?;
        match self {
            Self::Build(args) => {
                let certificate = read_json(&args.certificate)?;
                let original = origin::authenticate_origin(context, &client, &args.origin)?;
                context.print_data(&build(&client, &original, certificate)?)
            }
            Self::Submit(args) => {
                let offered: Candidate = read_json(&args.candidate)?;
                ensure!(
                    offered.network_id == *context.config().network_id.as_bytes(),
                    "candidate names another configured network"
                );
                let original = origin::authenticate_origin(context, &client, &args.origin)?;
                let flow = flows::open(
                    context,
                    iroha_sccp_wallet::journal::SccpFlowKindV1::EvidenceSubmission,
                    &args.flow,
                    offered.evidence_id,
                )?;
                if flows::recover_taira(
                    context,
                    &original,
                    &flow,
                    iroha_sccp_wallet::flow::SccpFlowActionV1::RecordEvidence,
                )? {
                    return Ok(());
                }
                let checked = build(&client, &original, offered.evidence)?;
                ensure!(
                    offered.network_id == checked.network_id
                        && offered.consensus_instance == checked.consensus_instance
                        && offered.evidence_id == checked.evidence_id,
                    "candidate identity differs from the independently selected original state"
                );
                let source = flows::evidence("sccp.native_evidence", &checked)?;
                flows::taira(
                    context,
                    &original,
                    &flow,
                    iroha_sccp_wallet::flow::SccpFlowActionV1::RecordEvidence,
                    vec![checked.evidence.into()],
                    vec![source],
                )?;
                Ok(())
            }
            Self::Status(args) => {
                if let Some(id) = args.evidence_id {
                    context.print_data(&client.sccp().evidence(&super::parse_word(&id)?)?)
                } else {
                    context.print_data(&client.sccp().evidence_page(
                        args.after.as_deref().map(super::parse_word).transpose()?,
                        args.limit.unwrap_or(64) as usize,
                    )?)
                }
            }
            Self::Anchor(args) => context.print_data(&client.sccp().anchor_witness(args.height)?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[derive(clap::Parser)]
    struct Args {
        #[command(subcommand)]
        command: Command,
    }

    #[test]
    fn standalone_build_and_monitor_require_active_headers_from_the_original_network() {
        use iroha::data_model::{
            sumeragi_finality::WorldStateSnapshotV1,
            testing::native_finality::NativeFinalityFixture,
        };
        use iroha_sccp::v1::finality::{FLAG_ACTIVE, SccpFinalityHeaderFieldsV1};
        let snapshot = WorldStateSnapshotV1 {
            schema_hash: iroha::crypto::Hash::new(b"evidence inspection fixture"),
            entries: Vec::new(),
        };
        let mut native = NativeFinalityFixture::new();
        let block = native.block_with_submitted_work(native.next_header());
        let proof = native.certify_with_world_root(block, snapshot.root().unwrap());
        let original = origin::test_cut(&native, &snapshot, &proof);
        let client = iroha::blocking::Client::new(crate::fallback_config()).unwrap();
        let certificate = |x: SccpFinalityHeaderV1| SubmitSccpForgeryEvidenceV1 {
            qc: [0; 116],
            header: *x.as_bytes(),
            aggregate_signature: [0; 96],
            anchor: None,
        };
        let inactive = SccpFinalityHeaderV1::inactive(original.network, 2, 100).unwrap();
        let error = inspect(&client, &original, certificate(inactive)).unwrap_err();
        assert!(error.to_string().contains("inactive"));
        let mut foreign = original.network;
        foreign[0] ^= 1;
        let other = SccpFinalityHeaderV1::from_fields(&SccpFinalityHeaderFieldsV1 {
            network_id: foreign,
            height: 2,
            flags: FLAG_ACTIVE,
            generation: 1,
            committee_root: [1; 32],
            ..Default::default()
        })
        .unwrap();
        let error = build(&client, &original, certificate(other)).unwrap_err();
        assert!(error.to_string().contains("another network"));
    }

    #[test]
    fn original_mismatch_rules_preserve_order_and_never_label_a_genuine_anchor() {
        let anchor = || {
            Ok(SccpAnchorV1 {
                core_hash: [1; 32],
                result: [2; 32],
            })
        };
        let no_lookup = || panic!("tenure and future-height rules require no anchor");
        assert_eq!(
            classify(4, 5, None, 9, [1; 32], [2; 32], no_lookup).unwrap(),
            Some(SccpForgeryRuleV1::E1)
        );
        assert_eq!(
            classify(4, 5, None, 3, [1; 32], [2; 32], no_lookup).unwrap(),
            Some(SccpForgeryRuleV1::E1)
        );
        assert_eq!(
            classify(8, 5, Some(7), 6, [1; 32], [2; 32], no_lookup).unwrap(),
            Some(SccpForgeryRuleV1::E1)
        );
        assert_eq!(
            classify(8, 5, None, 7, [1; 32], [2; 32], no_lookup).unwrap(),
            Some(SccpForgeryRuleV1::E2)
        );
        assert_eq!(
            classify(7, 5, None, 7, [9; 32], [9; 32], anchor).unwrap(),
            Some(SccpForgeryRuleV1::E3)
        );
        assert_eq!(
            classify(7, 5, None, 7, [1; 32], [9; 32], anchor).unwrap(),
            Some(SccpForgeryRuleV1::E4)
        );
        assert!(
            classify(7, 5, None, 7, [1; 32], [2; 32], anchor)
                .unwrap()
                .is_none()
        );
        assert!(classify(7, 5, None, 7, [9; 32], [9; 32], || Err(eyre!("missing"))).is_err());
        assert!(
            classify(5, 5, Some(5), 7, [1; 32], [2; 32], anchor)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn status_arguments_are_bounded_and_exact_selection_excludes_paging() {
        assert!(Args::try_parse_from(["evidence", "status"]).is_ok());
        assert!(Args::try_parse_from(["evidence", "status", "--limit", "0"]).is_err());
        assert!(Args::try_parse_from(["evidence", "status", "--limit", "65"]).is_err());
        assert!(
            Args::try_parse_from(["evidence", "status", "--evidence-id", "ab", "--limit", "1"])
                .is_err()
        );
        assert!(Args::try_parse_from(["evidence", "anchor", "0"]).is_err());
        assert!(Args::try_parse_from(["evidence", "anchor", "1"]).is_ok());
    }

    #[test]
    fn evidence_reader_rejects_empty_malformed_and_oversized_input() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(read_json::<SubmitSccpForgeryEvidenceV1>(file.path()).is_err());
        std::fs::write(file.path(), b"{}").unwrap();
        assert!(read_json::<SubmitSccpForgeryEvidenceV1>(file.path()).is_err());
        file.as_file().set_len(MAX_EVIDENCE_JSON + 1).unwrap();
        assert!(read_json::<SubmitSccpForgeryEvidenceV1>(file.path()).is_err());
    }
}
