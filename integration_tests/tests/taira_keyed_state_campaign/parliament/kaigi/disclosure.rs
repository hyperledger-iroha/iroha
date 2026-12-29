//! Inspect exactly the records seen by the hub and relays, and the stopped validators'
//! canonical block stores and Torii/daemon logs. Keep media and credentials out of reports.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufReader, Read as _},
    path::Path,
};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use eyre::{Result, bail, ensure, eyre};
use iroha_core::kura::{BlockIndex, BlockStore, Kura};
use iroha_data_model::soranet::kaigi_route::{
    KaigiHubFrameV1 as Frame, KaigiRouteClassV1 as Class,
};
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

fn forms(secret: &[u8]) -> Vec<Vec<u8>> {
    let mut patterns = vec![
        secret.to_vec(),
        hex::encode(secret).into_bytes(),
        hex::encode_upper(secret).into_bytes(),
    ];
    // A logger may encode the whole record, placing this value at any of three offsets.
    // Search complete triplets only. Neither a length prefix nor padding affects those.
    for offset in 0..3 {
        let Some(rest) = secret.get(offset..) else {
            break;
        };
        let section = &rest[..rest.len() / 3 * 3];
        if !section.is_empty() {
            for engine in [STANDARD_NO_PAD, URL_SAFE_NO_PAD] {
                patterns.push(engine.encode(section).into_bytes());
            }
        }
    }
    patterns.sort_unstable();
    patterns.dedup();
    patterns
}

/// A trap for missing taps as well as disclosure. Each sealed frame must have one
/// uplink and exactly one identical downlink per listener.
fn deliveries(wire: &[Sent], tapped: &[Frame]) -> Result<usize> {
    let controls = wire
        .iter()
        .filter(|sent| sent.listeners.is_none())
        .map(|sent| sent.payload.as_slice())
        .collect::<BTreeSet<_>>();
    let mut frames = BTreeMap::new();
    for message in wire {
        if let Some(listeners) = message.listeners {
            ensure!(
                frames
                    .insert(message.payload.as_slice(), (message.from, listeners, false))
                    .is_none(),
                "a room repeated a sealed media frame"
            );
        }
    }
    ensure!(!frames.is_empty(), "no media to check");
    for frame in tapped {
        match frame {
            Frame::Send {
                class: Class::Control,
                payload,
                ..
            }
            | Frame::Deliver {
                class: Class::Control,
                payload,
                ..
            } => {
                ensure!(
                    controls.contains(payload.as_slice()),
                    "the hub handled an unknown control payload"
                );
            }
            Frame::Send {
                class: Class::Media,
                to,
                payload,
            } => {
                let (_, _, sent) = frames
                    .get_mut(payload.as_slice())
                    .ok_or_else(|| eyre!("unknown media at the hub"))?;
                ensure!(to.is_none() && !*sent, "duplicate or unicast media");
                *sent = true;
            }
            Frame::Deliver {
                class: Class::Media,
                from,
                payload,
            } => {
                let (speaker, remaining, sent) = frames
                    .get_mut(payload.as_slice())
                    .ok_or_else(|| eyre!("unknown media from the hub"))?;
                ensure!(
                    *sent && *speaker == *from && *remaining > 0,
                    "misrouted or duplicate media"
                );
                *remaining -= 1;
            }
            Frame::Dropped { .. } => bail!("the hub dropped encrypted media"),
            _ => {}
        }
    }
    ensure!(
        frames
            .values()
            .all(|(_, remaining, sent)| *sent && *remaining == 0),
        "incomplete encrypted media delivery at the hub"
    );
    Ok(frames.len())
}

pub(super) fn transport(fixture: &Fixture, wire: &[Sent], secrets: &[Vec<u8>]) -> Result<()> {
    let frames = deliveries(wire, &fixture.frames())?;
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
            ensure!(
                index[0].length != 0,
                "a missing canonical block cannot establish media confidentiality"
            );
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
fn disclosure_requires_the_exact_media_path() -> Result<()> {
    let wire = [Sent {
        from: 9,
        listeners: Some(2),
        payload: vec![17],
    }];
    let send = Frame::Send {
        to: None,
        class: Class::Media,
        payload: vec![17],
    };
    let deliver = |from| Frame::Deliver {
        from,
        class: Class::Media,
        payload: vec![17],
    };
    let mut records = vec![send, deliver(9), deliver(9)];
    ensure!(deliveries(&wire, &records)? == 1, "missing frame");
    assert!(deliveries(&wire, &records[..2]).is_err());
    assert!(deliveries(&wire, &records[1..]).is_err());
    records.push(deliver(9));
    assert!(deliveries(&wire, &records).is_err());
    records.pop();
    records[1] = deliver(10);
    assert!(deliveries(&wire, &records).is_err());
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
