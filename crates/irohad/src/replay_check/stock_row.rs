//! Public Stock proof recovery from a single reproduced execution.
//! No network, signer, policy change, arbitrary selector or original store writes.

use super::*;
use iroha_core::state::GameSessionProofRetentionV1;
use iroha_crypto::Hash;
use iroha_fs::OwnerDirectory;
use std::path::Path;

pub(crate) fn selection(input: &str) -> Result<(u64, Hash), String> {
    let (number, hex) = input.split_once(':').ok_or("expected HEIGHT:SESSION_HEX")?;
    let height = number.parse::<u64>().map_err(|_| "invalid Stock height")?;
    let mut bytes = [0u8; 32];
    if height < 2
        || height.to_string() != number
        || hex::decode_to_slice(hex, &mut bytes).is_err()
        || bytes[31] & 1 == 0
        || hex::encode(bytes) != hex
    {
        return Err("expected a canonical Stock height and lowercase marked session hash".into());
    }
    Ok((height, Hash::prehashed(bytes)))
}

pub(crate) fn run(
    config: &Config,
    pq_launcher: bool,
    (height, session): (u64, Hash),
    output: &Path,
    config_path: Option<&Path>,
) -> ReportResult<(), MainError> {
    let destination = sorafs_authority_inspect::output_destination(config, output, config_path)
        .map_err(failure)?;
    let parent = OwnerDirectory::open(
        destination
            .parent()
            .ok_or_else(|| failure("no output parent"))?,
    )
    .change_context(MainError::CheckReplay)?;
    let name = destination
        .file_name()
        .ok_or_else(|| failure("invalid recovery destination"))?;
    // Detach only the requested proof, without retaining or exposing State
    // as replay progresses through the suffix.
    let mut captured = None;
    let report = check_replay_observed(
        config,
        pq_launcher,
        |state, at| {
            if at == height {
                captured = Some(GameSessionProofRetentionV1::recover_public_stock(
                    state, at, session,
                ));
            }
        },
        |_, _| Ok(()),
    )?;
    let json = norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?;
    println!("{json}");
    let bytes = completed(&report, height, captured).map_err(failure)?;
    // Recheck path exclusions after the potentially long replay. Publish
    // through the original parent handle, refusing an existing destination.
    let checked = sorafs_authority_inspect::output_destination(config, output, config_path)
        .map_err(failure)?;
    if checked != destination {
        return Err(failure("Stock recovery destination changed"));
    }
    parent.revalidate().change_context(MainError::CheckReplay)?;
    parent
        .publish_private_child(name, &[("row.norito", &bytes)])
        .change_context(MainError::CheckReplay)?;
    Ok(())
}

fn completed(
    report: &ReplayCheckReportV1,
    height: u64,
    captured: Option<Result<Vec<u8>, String>>,
) -> Result<Vec<u8>, String> {
    if !report.is_ok() {
        return Err(report.failure_summary());
    }
    if report.replayed_to != report.tip_height
        || !(2..=report.replayed_to).contains(&height)
        || report.start.height >= height
    {
        return Err(
            "Stock recovery requires complete replay from before the requested height".into(),
        );
    }
    captured.ok_or("Stock execution height was not reproduced")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[test]
    fn stock_row_recovery_is_a_single_explicit_replay_continuation() {
        let id = "ab".repeat(32);
        let selected = format!("2:{id}");
        let opts = [
            "--recover-stock-row",
            &selected,
            "--stock-row-output",
            "rows",
        ];
        let parse = |args: &[&str]| {
            crate::Args::try_parse_from(
                ["iroha3d"]
                    .into_iter()
                    .chain(args.iter().copied())
                    .chain(opts),
            )
        };
        let good = parse(&["--check-replay"]).unwrap();
        assert_eq!(
            good.startup.recover_stock_row,
            Some((2, Hash::prehashed([0xab; 32])))
        );
        assert!(parse(&[]).is_err());
        assert!(parse(&["--check-replay", "--rehearse-taira-keyed-state"]).is_err());
        assert!(
            parse(&[
                "--check-replay",
                "--export-runtime-checkpoint",
                "3",
                "--runtime-checkpoint-output",
                "copy"
            ])
            .is_err()
        );
        assert!(
            crate::Args::try_parse_from([
                "iroha3d",
                "--check-replay",
                "--recover-stock-row",
                &selected
            ])
            .is_err()
        );
        assert!(
            crate::Args::try_parse_from([
                "iroha3d",
                "--check-replay",
                "--stock-row-output",
                "copy"
            ])
            .is_err()
        );
        for bad in ["1:", "02:", "0:", "+2:", "2:../", "2::"] {
            assert!(selection(&format!("{bad}{id}")).is_err());
        }
        assert!(selection(&selected.to_uppercase()).is_err());
        assert!(selection(&format!("2:{}", "aa".repeat(32))).is_err());
    }

    #[test]
    fn stock_row_requires_the_exact_execution_and_a_matched_suffix() {
        let mut report = ReplayCheckReportV1::unstarted(9, None);
        let capture = || Some(Ok(vec![1]));
        report.start.height = 4;
        report.start.source = START_SNAPSHOT.into();
        report.replayed_to = 7;
        report.outcome = OUTCOME_MISSING_HISTORY.into();
        assert!(completed(&report, 6, capture()).is_err());
        report.outcome = OUTCOME_MATCHED.into();
        assert!(completed(&report, 6, capture()).is_err());
        report.replayed_to = 9;
        for h in [1, 3, 4, 10] {
            assert!(completed(&report, h, capture()).is_err());
        }
        assert!(completed(&report, 6, None).is_err());
        assert!(completed(&report, 6, Some(Err("not public".into()))).is_err());
        assert_eq!(completed(&report, 6, capture()).unwrap(), [1]);
        report.outcome = OUTCOME_DIVERGED.into();
        assert!(completed(&report, 6, capture()).is_err());
    }
}
