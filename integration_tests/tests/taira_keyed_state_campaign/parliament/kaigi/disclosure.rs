//! Inspect exactly the records seen by the hub and relays, and the stopped validators'
//! canonical block stores and Torii/daemon logs. Keep media and credentials out of reports.
use std::{
    collections::BTreeSet,
    fs,
    io::{BufReader, Read as _},
    path::Path,
};

use eyre::{Result, ensure, eyre};
use iroha_core::kura::{BlockIndex, BlockStore, Kura};
use iroha_test_network::Network;

use super::{Sent, network::Fixture};

/// A common first 16 samples makes even a partial plaintext disclosure detectable.
const MARKER: &[u8; 32] = b"Kaigi-transport-PCM16-canary-v1!";

/// Twenty milliseconds of signed, 48 kHz mono PCM test noise, different for every frame.
pub(super) fn pcm(sequence: u64) -> Vec<u8> {
    let mut bytes = vec![0; 960 * 2];
    bytes[..MARKER.len()].copy_from_slice(MARKER);
    blake3::Hasher::new()
        .update(&sequence.to_le_bytes())
        .finalize_xof()
        .fill(&mut bytes[MARKER.len()..]);
    bytes
}

fn check(contents: &[u8], forbidden: &[Vec<u8>]) -> Result<()> {
    for secret in forbidden {
        ensure!(
            !contents.windows(secret.len()).any(|bytes| bytes == secret),
            "found protected material outside a Kaigi endpoint"
        );
    }
    Ok(())
}

fn forms(secret: &[u8]) -> [Vec<u8>; 3] {
    [
        secret.to_vec(),
        hex::encode(secret).into_bytes(),
        hex::encode_upper(secret).into_bytes(),
    ]
}

/// A trap for missing taps as well as disclosure. Each sealed frame must have one
/// uplink and exactly one identical downlink per listener.
pub(super) fn transport(fixture: &Fixture, wire: &[Sent], secrets: &[Vec<u8>]) -> Result<()> {
    let sent = wire
        .iter()
        .map(|sent| sent.payload.as_slice())
        .collect::<BTreeSet<_>>();
    let tapped = fixture.payloads();
    ensure!(
        !tapped.is_empty()
            && tapped
                .iter()
                .all(|payload| sent.contains(payload.as_slice())),
        "the hub or a relay handled a payload the rooms did not produce"
    );
    let mut frames = 0;
    for message in wire {
        if let Some(listeners) = message.listeners {
            frames += 1;
            ensure!(
                tapped
                    .iter()
                    .filter(|bytes| **bytes == message.payload)
                    .count()
                    == listeners + 1,
                "incomplete or duplicate encrypted media at the hub"
            );
        }
    }
    ensure!(frames > 0, "no media to check");
    let forbidden = forms(MARKER)
        .into_iter()
        .chain(secrets.iter().flat_map(|secret| forms(secret)))
        .collect::<Vec<_>>();
    let messages = fixture.messages();
    for message in &messages {
        check(message, &forbidden)?;
    }
    let files = fixture.files();
    for (_, contents) in &files {
        check(contents, &forbidden)?;
    }
    eprintln!(
        "KAIGI_DISCLOSURE frames={frames} records={} files={} matches=0",
        messages.len(),
        files.len()
    );
    Ok(())
}

fn log(path: &Path, forbidden: &[Vec<u8>]) -> Result<()> {
    let mut reader = BufReader::new(fs::File::open(path)?);
    let mut buffer = vec![0; 64 * 1024];
    let overlap = 2 * MARKER.len() - 1;
    let mut keep = 0;
    loop {
        let read = reader.read(&mut buffer[keep..])?;
        if read == 0 {
            return Ok(());
        }
        let length = keep + read;
        check(&buffer[..length], forbidden)?;
        keep = overlap.min(length);
        buffer.copy_within(length - keep..length, 0);
    }
}

pub(crate) fn validators(network: &Network, height: u64) -> Result<()> {
    let forbidden = forms(MARKER);
    let mut logs = 0;
    ensure!(
        network.peers().len() == 4 && height > 0,
        "no four-validator history"
    );
    for peer in network.peers() {
        ensure!(
            !peer.is_running(),
            "the disclosure check needs a stopped validator"
        );
        let mut store =
            BlockStore::open_read_only(Kura::canonical_storage_path(&peer.kura_store_dir()))?;
        ensure!(
            store.read_index_count()? == height,
            "inspected history has another tip"
        );
        for number in 0..height {
            let mut index = [BlockIndex::default()];
            store.read_block_indices(number, &mut index)?;
            check(
                store.block_bytes(index[0].start, index[0].length)?,
                &forbidden,
            )?;
        }
        let stdout = peer
            .latest_stdout_log_path()
            .ok_or_else(|| eyre!("no validator log"))?;
        let directory = stdout
            .parent()
            .ok_or_else(|| eyre!("no validator log directory"))?;
        let mut count = 0;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("run-")
                && (name.ends_with("-stdout.log") || name.ends_with("-stderr.log"))
            {
                ensure!(
                    entry.file_type()?.is_file(),
                    "unexpected validator log type"
                );
                log(&entry.path(), &forbidden)?;
                count += 1;
            }
        }
        ensure!(count > 0, "no validator logs to check");
        logs += count;
    }
    eprintln!("KAIGI_DISCLOSURE validators=4 blocks_per_validator={height} logs={logs} matches=0");
    Ok(())
}

#[test]
fn detects_plaintext_in_logs_across_read_boundaries() -> Result<()> {
    let first = pcm(1);
    assert_ne!(first, pcm(2));
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("control.log");
    let forbidden = forms(MARKER);
    fs::write(&path, vec![0; 128 * 1024])?;
    log(&path, &forbidden)?;
    for bytes in forms(&first) {
        let mut contents = vec![0; 64 * 1024 - 9];
        contents.extend_from_slice(&bytes);
        fs::write(&path, contents)?;
        assert!(log(&path, &forbidden).is_err());
    }
    Ok(())
}
