//! Durable readback index of published fragments, grouped by paid stream.
//!
//! One file per fragment holds the evidence a remote viewer needs. It is written
//! before the publication is confirmed and removed with the fragment's other
//! evidence. Anchor acknowledgement does not shorten its life.

use std::{collections::VecDeque, io, path::Path};

use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_torii_shared::da::taikai::{
    TAIKAI_FRAGMENT_PAGE_MAX, TAIKAI_FRAGMENT_PAGE_MAX_BYTES, TaikaiFragmentPageV1,
    TaikaiFragmentV1,
};

const DIRECTORY: &str = "taikai-streams";
const FRAGMENTS: &str = "fragments";
/// The bounds that ingest applies to each part, plus framing. Publication cannot
/// refuse a fragment whose receipt is already durable.
const MAX_BYTES: usize = iroha_data_model::da::manifest::DaManifestV1::MAX_ENCODED_BYTES
    + super::TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES
    + super::TAIKAI_ANCHOR_SSM_MAX_BYTES
    + 4096;
/// Files opened for one page, including sequences that were never published.
const MAX_PROBES: u64 = 256;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn file_name(sequence: u64) -> String {
    format!("{sequence:016x}.norito")
}

fn directory(spool: &Path, transaction: &[u8; 32]) -> io::Result<Option<PrivateDirectory>> {
    if spool.as_os_str().is_empty() {
        return Ok(None);
    }
    let root = match PrivateDirectory::open(spool.join(DIRECTORY)) {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(stream) = root.open_child_optional(hex::encode(transaction))? else {
        return Ok(None);
    };
    stream.open_child_optional(FRAGMENTS)
}

fn decode(bytes: &[u8]) -> io::Result<TaikaiFragmentV1> {
    norito::decode_canonical_with_limits(
        bytes,
        norito::DecodeLimits::new(MAX_BYTES, MAX_BYTES, MAX_BYTES * 2, MAX_BYTES * 4, 8),
    )
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Install the evidence of a fragment under the caller's stream lock.
///
/// # Errors
/// Refuses a different fragment at the same sequence and reports I/O failures.
pub(in crate::da) fn store(
    spool: &Path,
    transaction: &[u8; 32],
    fragment: &TaikaiFragmentV1,
) -> io::Result<()> {
    let bytes = norito::encode_canonical(fragment).map_err(io::Error::other)?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid("Taikai fragment evidence exceeds its bound"));
    }
    let stream = PrivateDirectory::open_or_create(spool.join(DIRECTORY))?
        .ensure_child(hex::encode(transaction))?;
    let staging = stream.ensure_child("staging")?;
    let lock = staging.open_lock("writer")?;
    lock.lock()?;
    staging.require_same_lock("writer", &lock)?;
    staging.reconcile_atomic_staging(&["writer"], 1, 1, MAX_BYTES)?;
    let fragments = stream.ensure_child(FRAGMENTS)?;
    let name = file_name(fragment.sequence);
    match fragments.write_atomic_from_staging(&staging, &name, &bytes, PublishMode::CreateNew) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fragments.read(&name, MAX_BYTES)?.as_slice() == bytes {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "this DA sequence already published another Taikai fragment",
                ))
            }
        }
        result => result,
    }
}

fn read(fragments: &PrivateDirectory, sequence: u64) -> io::Result<Option<TaikaiFragmentV1>> {
    fragments
        .read_optional(file_name(sequence), MAX_BYTES)?
        .map(|bytes| {
            let fragment = decode(&bytes)?;
            if fragment.sequence != sequence {
                return Err(invalid("Taikai fragment is filed under another sequence"));
            }
            Ok(fragment)
        })
        .transpose()
}

pub(in crate::da) fn load(
    spool: &Path,
    transaction: &[u8; 32],
    sequence: u64,
) -> io::Result<Option<TaikaiFragmentV1>> {
    directory(spool, transaction)?.map_or(Ok(None), |fragments| read(&fragments, sequence))
}

/// Published fragments from `from` in DA order, ending at the page or byte limit.
///
/// `retained` is the first retained and the last consumed DA sequence. A sequence
/// without evidence was never published, or is still waiting for its pin when no
/// later fragment exists. Only the first case moves the page forward.
pub(in crate::da) fn page(
    spool: &Path,
    transaction: &[u8; 32],
    retained: Option<(u64, u64)>,
    from: u64,
    limit: u32,
) -> io::Result<TaikaiFragmentPageV1> {
    let (first_retained, head) =
        retained.map_or((0, 0), |(first, last)| (first, last.saturating_add(1)));
    let mut page = TaikaiFragmentPageV1 {
        first_retained,
        head,
        next: from.max(first_retained),
        fragments: Vec::new(),
    };
    let (Some((_, last)), Some(fragments)) = (retained, directory(spool, transaction)?) else {
        return Ok(page);
    };
    let readable = |sequence| match read(&fragments, sequence) {
        // One damaged file must not hide the rest of the stream.
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            iroha_logger::warn!(sequence, %error, "cannot read the evidence of a Taikai fragment");
            Ok(None)
        }
        result => result,
    };
    let mut encoded = 0;
    let start = page.next;
    let end = last.min(start.saturating_add(MAX_PROBES - 1));
    let limit = limit.clamp(1, TAIKAI_FRAGMENT_PAGE_MAX) as usize;
    let mut found = VecDeque::new();
    let mut passed = Vec::new();
    let mut probes = start..=end;
    while page.fragments.len() < limit {
        if found.is_empty() {
            let Some(sequence) = probes.next() else {
                break;
            };
            let Some(fragment) = readable(sequence)? else {
                passed.push(sequence);
                continue;
            };
            // An earlier fragment may have been published since its probe, and the page
            // must not step over it.
            for sequence in std::mem::take(&mut passed) {
                found.extend(readable(sequence)?.map(|fragment| (sequence, fragment)));
            }
            found.push_back((sequence, fragment));
        }
        let Some((sequence, fragment)) = found.pop_front() else {
            break;
        };
        encoded += fragment.manifest.len()
            + fragment.envelope.len()
            + fragment.signing_manifest.len()
            + 256;
        if encoded > TAIKAI_FRAGMENT_PAGE_MAX_BYTES && !page.fragments.is_empty() {
            break;
        }
        page.next = sequence.saturating_add(1);
        page.fragments.push(fragment);
    }
    if page.fragments.is_empty() && end < last {
        // Every probed sequence was consumed without a publication.
        page.next = end + 1;
    }
    Ok(page)
}

/// Remove the evidence of one reclaimed fragment.
pub(in crate::da) fn remove(spool: &Path, transaction: &[u8; 32], sequence: u64) -> io::Result<()> {
    if let Some(fragments) = directory(spool, transaction)? {
        let name = file_name(sequence);
        if fragments.read_optional(&name, MAX_BYTES)?.is_some() {
            fragments.remove_private(&name)?;
        }
    }
    Ok(())
}

/// Remove the empty index of a retired stream.
pub(in crate::da) fn remove_stream(spool: &Path, transaction: &[u8; 32]) -> io::Result<()> {
    let root = match PrivateDirectory::open(spool.join(DIRECTORY)) {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let Some(stream) = root.open_child_optional(hex::encode(transaction))? else {
        return Ok(());
    };
    if let Some(fragments) = stream.open_child_optional(FRAGMENTS)? {
        fragments.remove_empty()?;
    }
    if let Some(staging) = stream.open_child_optional("staging")? {
        let lock = staging.open_lock("writer")?;
        lock.lock()?;
        staging.require_same_lock("writer", &lock)?;
        staging.reconcile_atomic_staging(&["writer"], 1, 1, MAX_BYTES)?;
        staging.remove_private("writer")?;
        drop(lock);
        staging.remove_empty()?;
    }
    stream.remove_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fragment(sequence: u64) -> TaikaiFragmentV1 {
        TaikaiFragmentV1 {
            sequence,
            manifest: vec![1; 40],
            envelope: vec![2; 50],
            signing_manifest: vec![sequence as u8; 60],
        }
    }

    #[test]
    fn index_pages_follow_da_order_and_survive_reclamation() {
        let temp = tempfile::tempdir().unwrap();
        let spool = temp.path().canonicalize().unwrap();
        let stream = [9; 32];
        let page = |retained, from, limit| page(&spool, &stream, retained, from, limit).unwrap();
        assert_eq!(page(None, 3, 10).next, 3);
        // Sequence 3 was never published, and 5 still waits for its pin.
        for sequence in [0, 1, 2, 4] {
            store(&spool, &stream, &fragment(sequence)).unwrap();
        }
        store(&spool, &stream, &fragment(2)).unwrap();
        let mut changed = fragment(2);
        changed.envelope.push(0);
        assert_eq!(
            store(&spool, &stream, &changed).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let all = Some((0, 5));
        let first = page(all, 0, 2);
        assert_eq!((first.first_retained, first.head, first.next), (0, 6, 2));
        assert_eq!(first.fragments, [fragment(0), fragment(1)]);
        let rest = page(all, first.next, 10);
        assert_eq!(rest.fragments, [fragment(2), fragment(4)]);
        assert_eq!(rest.next, 5);
        // The live edge keeps its position until another fragment is published.
        let edge = page(all, rest.next, 10);
        assert!(edge.fragments.is_empty() && edge.next == rest.next);
        assert!(load(&spool, &[8; 32], 0).unwrap().is_none());
        // A damaged file hides only its own fragment.
        let damaged = spool
            .join(DIRECTORY)
            .join(hex::encode(stream))
            .join(FRAGMENTS)
            .join(file_name(1));
        let intact = std::fs::read(&damaged).unwrap();
        std::fs::write(&damaged, b"damaged").unwrap();
        assert_eq!(
            load(&spool, &stream, 1).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(page(all, 0, 2).fragments, [fragment(0), fragment(2)]);
        std::fs::write(&damaged, intact).unwrap();

        for sequence in [0, 1] {
            remove(&spool, &stream, sequence).unwrap();
            remove(&spool, &stream, sequence).unwrap();
        }
        assert!(load(&spool, &stream, 1).unwrap().is_none());
        let resumed = page(Some((2, 5)), 0, 1);
        assert_eq!((resumed.first_retained, resumed.next), (2, 3));
        assert!(remove_stream(&spool, &stream).is_err());
        for sequence in [2, 4] {
            remove(&spool, &stream, sequence).unwrap();
        }
        remove_stream(&spool, &stream).unwrap();
        remove_stream(&spool, &stream).unwrap();
        assert!(!spool.join(DIRECTORY).join(hex::encode(stream)).exists());
    }

    #[test]
    fn a_page_ends_before_its_byte_limit() {
        let temp = tempfile::tempdir().unwrap();
        let spool = temp.path().canonicalize().unwrap();
        for sequence in 0..4 {
            let mut large = fragment(sequence);
            large.manifest = vec![3; TAIKAI_FRAGMENT_PAGE_MAX_BYTES / 3];
            store(&spool, &[1; 32], &large).unwrap();
        }
        let first = page(&spool, &[1; 32], Some((0, 3)), 0, 64).unwrap();
        assert_eq!((first.fragments.len(), first.next), (2, 2));
    }
}
