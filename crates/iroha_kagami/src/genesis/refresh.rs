//! Canonically refresh generated Sumeragi v2 metadata in a raw genesis manifest.

use std::{
    fs::{self, OpenOptions},
    io::{BufWriter, Write as _},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::fs::File;

use clap::Args as ClapArgs;
use color_eyre::eyre::{WrapErr as _, eyre};
use iroha_genesis::RawGenesisTransaction;

use crate::{Outcome, RunArgs, tui};

/// Refresh generated v2 metadata and write canonical raw-manifest JSON.
#[derive(ClapArgs, Debug, Clone)]
pub struct Args {
    /// Input Sumeragi v2 genesis manifest.
    genesis_file: PathBuf,
    /// Destination for the refreshed raw manifest; may equal the input path.
    #[clap(short, long, value_name = "PATH")]
    out_file: PathBuf,
}

impl<T: std::io::Write> RunArgs<T> for Args {
    fn run(self, _writer: &mut BufWriter<T>) -> Outcome {
        tui::status("Refreshing canonical Sumeragi v2 genesis metadata");
        let manifest = RawGenesisTransaction::from_path(&self.genesis_file)?;
        super::require_v2_wire_protocol_only(&manifest)?;
        manifest
            .consensus_mode()
            .ok_or_else(|| eyre!("fresh v2 genesis must select one explicit consensus_mode"))?;
        manifest
            .sumeragi_v2_context_parameters()
            .ok_or_else(|| eyre!("fresh v2 genesis must carry signed sumeragi_v2 parameters"))?
            .validate()
            .map_err(|error| eyre!("invalid signed sumeragi_v2 parameters: {error}"))?;

        let refreshed = manifest.with_consensus_meta();
        // Exercise the exact production expansion before replacing any file.
        refreshed.clone().normalize()?;
        let mut json = norito::json::to_json_pretty(&refreshed)
            .wrap_err("serialize refreshed genesis manifest")?;
        json.push('\n');
        write_atomic(&self.out_file, json.as_bytes())?;
        tui::success(format!(
            "Refreshed Sumeragi v2 genesis metadata at {}",
            self.out_file.display()
        ));
        Ok(())
    }
}

fn write_atomic(path: &Path, contents: &[u8]) -> color_eyre::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .ok_or_else(|| eyre!("output path {} has no file name", path.display()))?;
    let temporary = parent.join(format!(
        ".{}.{}.sumeragi-v2.tmp",
        file_name.to_string_lossy(),
        std::process::id()
    ));

    let result = (|| -> color_eyre::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .wrap_err_with(|| format!("create temporary manifest {}", temporary.display()))?;
        if let Ok(metadata) = fs::metadata(path) {
            file.set_permissions(metadata.permissions())
                .wrap_err("preserve output permissions")?;
        }
        file.write_all(contents)
            .wrap_err("write refreshed genesis manifest")?;
        file.sync_all()
            .wrap_err("sync refreshed genesis manifest")?;
        drop(file);
        fs::rename(&temporary, path).wrap_err_with(|| {
            format!(
                "atomically replace {} with {}",
                path.display(),
                temporary.display()
            )
        })?;
        sync_parent(parent)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(unix)]
fn sync_parent(parent: &Path) -> color_eyre::Result<()> {
    File::open(parent)
        .wrap_err_with(|| format!("open output directory {}", parent.display()))?
        .sync_all()
        .wrap_err_with(|| format!("sync output directory {}", parent.display()))
}

#[cfg(not(unix))]
fn sync_parent(_parent: &Path) -> color_eyre::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use iroha_data_model::{
        ChainId,
        parameter::system::{SumeragiConsensusMode, SumeragiParameter},
    };
    use iroha_genesis::GenesisBuilder;

    use super::*;

    fn write_manifest(path: &Path, protocols: Vec<u32>, fingerprint: &str) {
        let manifest = GenesisBuilder::new_without_executor(
            ChainId::from("iroha:test:kagami-refresh-v2"),
            ".",
        )
        .append_parameter(iroha_data_model::parameter::Parameter::Sumeragi(
            SumeragiParameter::BlockTimeMs(1_000),
        ))
        .build_raw()
        .with_consensus_mode(SumeragiConsensusMode::Permissioned)
        .with_consensus_meta();
        let mut value =
            norito::json::value::to_value(&manifest).expect("serialize fixture to value");
        let root = value.as_object_mut().expect("manifest object");
        root.insert(
            "wire_proto_versions".to_owned(),
            norito::json::Value::Array(
                protocols
                    .into_iter()
                    .map(norito::json::Value::from)
                    .collect(),
            ),
        );
        root.insert(
            "consensus_fingerprint".to_owned(),
            norito::json::Value::from(fingerprint),
        );
        let json = norito::json::to_json_pretty(&value).expect("serialize fixture");
        fs::write(path, json).expect("write fixture");
    }

    #[test]
    fn refresh_recomputes_metadata_and_supports_in_place_output() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("genesis.json");
        write_manifest(&path, vec![2], "0xdeadbeef");

        let args = Args {
            genesis_file: path.clone(),
            out_file: path.clone(),
        };
        args.run(&mut BufWriter::new(Vec::new()))
            .expect("refresh manifest");

        let refreshed = RawGenesisTransaction::from_path(&path).expect("parse refreshed manifest");
        assert_ne!(refreshed.consensus_fingerprint(), Some("0xdeadbeef"));
        assert_eq!(refreshed.wire_proto_versions(), &[2]);
        assert!(refreshed.sumeragi_v2_context_parameters().is_some());
        let raw = fs::read_to_string(path).expect("read refreshed manifest");
        assert!(!raw.contains("commit_time_ms"));
        assert!(raw.ends_with('\n'));
    }

    #[test]
    fn refresh_rejects_mixed_or_legacy_wire_versions() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let input = directory.path().join("genesis.json");
        let output = directory.path().join("refreshed.json");
        write_manifest(&input, vec![1, 2], "0xdeadbeef");

        let error = Args {
            genesis_file: input,
            out_file: output.clone(),
        }
        .run(&mut BufWriter::new(Vec::new()))
        .expect_err("mixed wire versions must fail closed");
        assert!(
            error
                .to_string()
                .contains("exactly wire_proto_versions = [2]")
        );
        assert!(!output.exists());
    }
}
