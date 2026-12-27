//! Match stopped-validator diagnostics to the final cut verified from all four peers.

use eyre::{Result, ensure, eyre};
use norito::json::{self, Value};
use std::{fs, path::Path};

/// Keep only the named immutable ledger generation. The stopped validator must
/// authenticate this very copy with its own configured verification key.
pub(super) fn retain_generation(source: &Path, destination: &Path, cut: u64) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let pointer = fs::read_to_string(source.join("current"))?;
    let name = pointer
        .strip_suffix('\n')
        .ok_or_else(|| eyre!("missing generation terminator"))?;
    ensure!(
        name.len() == 64
            && name
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "invalid snapshot generation"
    );
    let generations = source.join("generations");
    let generation = generations.join(name);
    for directory in [source, &generations, &generation] {
        ensure!(
            directory.symlink_metadata()?.is_dir(),
            "expected direct snapshot directory"
        );
    }
    let staging = tempfile::tempdir_in(
        destination
            .parent()
            .ok_or_else(|| eyre!("missing evidence directory"))?,
    )?;
    let retained = staging.path().join("generations").join(name);
    fs::create_dir_all(&retained)?;
    for file in [
        "snapshot.data",
        "snapshot.sha256",
        "snapshot.sig",
        "snapshot.fast.norito",
        "snapshot.merkle.json",
    ] {
        let path = generation.join(file);
        ensure!(
            path.symlink_metadata()?.is_file() && fs::copy(path, retained.join(file))? > 0,
            "incomplete snapshot generation"
        );
    }
    let mut digest = Sha256::new();
    let mut payload = fs::File::open(retained.join("snapshot.data"))?;
    let mut chunk = [0; 8192];
    loop {
        let n = payload.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        digest.update(&chunk[..n]);
    }
    drop(payload);
    ensure!(
        hex::encode(digest.finalize()) == name
            && fs::read_to_string(retained.join("snapshot.sha256"))? == pointer
            && fs::read_to_string(source.join("current"))? == pointer,
        "snapshot generation changed during capture"
    );
    fs::write(staging.path().join("current"), pointer)?;
    ensure!(
        cut > 0 && integration_tests::sync::published_snapshot_height(staging.path())? == Some(cut),
        "snapshot does not contain the governed cut"
    );
    fs::rename(staging.path(), destination)?;
    Ok(())
}

/// Accept only the daemon's terminal single-line report. An earlier JSON log entry
/// cannot substitute for a missing or malformed terminal result.
pub(super) fn diagnostic_report(stdout: &[u8]) -> Result<Value> {
    let line = std::str::from_utf8(stdout)?
        .trim_end()
        .lines()
        .next_back()
        .ok_or_else(|| eyre!("missing diagnostic report"))?;
    let report: Value = json::from_json(line)?;
    ensure!(
        report["tip_height"].as_u64().is_some(),
        "diagnostic report lacks a durable height"
    );
    Ok(report)
}

pub(super) struct CertifiedTip {
    pub(super) height: u64,
    pub(super) hash: String,
    pub(super) cutover: Option<u64>,
}

impl CertifiedTip {
    pub(super) fn verify_storage(&self, report: &Value) -> Result<()> {
        ensure!(
            self.height > 0
                && report["tip_height"].as_u64() == Some(self.height)
                && report["tip_hash"].as_str() == Some(self.hash.as_str()),
            "stopped store differs from the certified tip"
        );
        Ok(())
    }

    pub(super) fn verify_replay(&self, report: &Value, cold: bool) -> Result<()> {
        let source = report["start"]["source"].as_str();
        let height = report["start"]["height"].as_u64();
        let expected_start = if cold {
            source == Some("genesis") && height == Some(0)
        } else {
            source == Some("snapshot")
                && self.cutover.zip(height).is_some_and(|(cutover, start)| {
                    cutover > 0 && cutover <= start && start < self.height
                })
        };
        ensure!(
            self.height > 0
                && expected_start
                && report["outcome"].as_str() == Some("matched")
                && report["tip_height"].as_u64() == Some(self.height)
                && report["replayed_to"].as_u64() == Some(self.height)
                && report["missing_height"].is_null()
                && report["divergence"].is_null(),
            "replay did not reproduce the required span through the certified tip"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use norito::json;

    #[test]
    fn retained_cut_requires_complete_unchanged_generation_and_excludes_other_files() -> Result<()>
    {
        use sha2::{Digest, Sha256};
        let root = tempfile::tempdir()?;
        let source = root.path().join("source");
        let target = root.path().join("retained");
        let data = br#"{"block_hashes":["a","b"]}"#;
        let name = hex::encode(Sha256::digest(data));
        let directory = source.join("generations").join(&name);
        fs::create_dir_all(&directory)?;
        fs::write(source.join("current"), "../other\n")?;
        assert!(retain_generation(&source, &target, 2).is_err());
        let pointer = format!("{name}\n");
        fs::write(source.join("current"), &pointer)?;
        fs::write(directory.join("snapshot.sha256"), &pointer)?;
        fs::write(directory.join("snapshot.data"), data)?;
        // These are structural copy controls. Only the daemon verifies signatures.
        for file in ["snapshot.merkle.json", "snapshot.sig", "unrelated"] {
            fs::write(directory.join(file), b"example")?;
        }
        assert!(retain_generation(&source, &target, 2).is_err());
        fs::write(directory.join("snapshot.fast.norito"), b"example")?;
        assert!(retain_generation(&source, &target, 1).is_err());
        fs::write(directory.join("snapshot.data"), b"{}")?;
        assert!(retain_generation(&source, &target, 2).is_err());
        assert!(!target.exists());
        fs::write(directory.join("snapshot.data"), data)?;
        retain_generation(&source, &target, 2)?;
        let saved = target.join("generations").join(name);
        assert_eq!(fs::read(saved.join("snapshot.data"))?, data);
        assert_eq!(fs::read_dir(&saved)?.count(), 5);
        assert!(!saved.join("unrelated").exists());
        Ok(())
    }

    #[test]
    fn only_a_terminal_report_supplies_a_durable_height() -> Result<()> {
        let valid = b"startup\n{\"tip_height\":8}\r\n\r\n";
        assert_eq!(diagnostic_report(valid)?["tip_height"].as_u64(), Some(8));
        assert!(diagnostic_report(b"").is_err());
        assert!(diagnostic_report(b"{\"tip_height\":8}\ntruncated").is_err());
        assert!(diagnostic_report(b"{\"tip_height\":8}\n{\"log\":1}").is_err());
        assert!(diagnostic_report(b"{\"tip_height\":null}").is_err());
        Ok(())
    }

    #[test]
    fn stopped_store_must_match_the_verified_hash_and_height() -> Result<()> {
        let tip = CertifiedTip {
            height: 8,
            hash: "aa".into(),
            cutover: None,
        };
        tip.verify_storage(&json!({"tip_height":8, "tip_hash":"aa"}))?;
        for invalid in [
            json!({"tip_height":8, "tip_hash":"bb"}),
            json!({"tip_height":7, "tip_hash":"aa"}),
            json!({"tip_height":8}),
        ] {
            assert!(tip.verify_storage(&invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn only_a_keyed_snapshot_below_the_certified_tip_qualifies() -> Result<()> {
        let mut tip = CertifiedTip {
            height: 8,
            hash: "aa".into(),
            cutover: Some(6),
        };
        let report = |source: &str, height: u64, durable: u64, replayed: u64, outcome: &str| {
            json!({"start":{"source":source, "height":height}, "tip_height":durable,
                "outcome":outcome, "replayed_to":replayed})
        };
        let snapshot = report("snapshot", 6, 8, 8, "matched");
        let genesis = report("genesis", 0, 8, 8, "matched");
        tip.verify_replay(&snapshot, false)?;
        tip.verify_replay(&genesis, true)?;
        assert!(tip.verify_replay(&snapshot, true).is_err());
        assert!(tip.verify_replay(&genesis, false).is_err());
        for invalid in [
            report("genesis", 6, 8, 8, "matched"),
            report("snapshot", 0, 8, 8, "matched"),
            report("snapshot", 5, 8, 8, "matched"),
            report("snapshot", 8, 8, 8, "matched"),
            report("snapshot", 6, 7, 7, "matched"),
            report("snapshot", 6, 8, 7, "matched"),
            report("snapshot", 6, 8, 8, "diverged"),
            json!({"start":{"source":"snapshot","height":6},"tip_height":8,
                "outcome":"matched","replayed_to":8,"missing_height":7}),
        ] {
            assert!(tip.verify_replay(&invalid, false).is_err());
            assert!(tip.verify_replay(&invalid, true).is_err());
        }
        tip.cutover = None;
        assert!(tip.verify_replay(&snapshot, false).is_err());
        tip.verify_replay(&genesis, true)
    }
}
