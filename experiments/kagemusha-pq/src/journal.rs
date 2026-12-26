//! Restartable local reconciliation of one independently verified allocation.
//!
//! A single owner holds an exclusive advisory lock in a private directory.
//! A replacement snapshot contains only the grant root, circuit identifier
//! and original public redemption notes. Reopening replays all notes through
//! the proof and signature verifier, including the cross-wallet fork checks.
//! No serialized balance, payout verdict, secret or witness is authoritative.
//!
//! This requires a trusted local filesystem with working file locks, atomic
//! same-directory replacement and file and directory sync. The owner must
//! protect the directory and its ancestors from replacement. Another book or
//! a restored old snapshot could admit the same payout. An independently
//! retained checkpoint can detect restoration with [Journal::open_at].
//! TODO: couple replay protection and payout in the authoritative ledger.
//! This bookkeeping transaction performs no external payout.

use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use sha2::{Digest as _, Sha384};

use crate::{Settlement, Verifier, digest_bytes, grant::Grant, history::WALLETS};

const LOCK: &str = "writer.lock";
const CURRENT: &str = "settlement.norito";
const STAGED: &str = "settlement.pending";
// The transport caps one complete envelope at 2 MiB. A grant has four slots
// and each wallet can redeem only once.
const MAX_NOTE: usize = 2 << 20;
const MAX_FILE: usize = MAX_NOTE * WALLETS + 4096;
const UNCERTAIN: &str = "uncertain settlement write, drop and reopen the journal";

#[derive(NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "iroha::kagemusha_pq::SettlementJournalV1")]
struct Record {
    version: u8,
    circuit: [u8; 32],
    grant_root: [u8; 32],
    count: u8,
    notes: [Vec<u8>; WALLETS],
}

impl Record {
    fn decode(bytes: &[u8], circuit: [u8; 32], root: [u8; 32]) -> Result<Self> {
        ensure!((1..=MAX_FILE).contains(&bytes.len()), "journal size");
        let n = bytes.len();
        let limits = DecodeLimits::new(MAX_NOTE, n, n, 3 * n + 4096, 8);
        let record: Self = norito::decode_canonical_with_limits(bytes, limits)?;
        ensure!(
            record.version == 1 && record.circuit == circuit && record.grant_root == root,
            "journal version, circuit or grant mismatch"
        );
        let count = usize::from(record.count);
        ensure!(count <= WALLETS, "journal count");
        let (used, spare) = record.notes.split_at(count);
        ensure!(
            used.iter().all(|note| (1..=MAX_NOTE).contains(&note.len()))
                && spare.iter().all(Vec::is_empty),
            "noncontiguous journal"
        );
        Ok(record)
    }
}

// Keep the lock on a separate inode. The snapshot is replaced at every commit.
struct Directory {
    root: PathBuf,
    directory: File,
    _lock: File,
}

impl Directory {
    fn acquire(path: &Path, create: bool) -> Result<Self> {
        if create {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(path)?;
        }
        let metadata = fs::symlink_metadata(path)?;
        ensure!(metadata.is_dir(), "journal requires a real directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                metadata.permissions().mode() & 0o077 == 0,
                "journal must be private"
            );
        }
        let root = path.canonicalize()?;
        let directory = File::open(&root)?;
        let lock_path = root.join(LOCK);
        let lock = if create {
            File::create_new(lock_path)?
        } else {
            ensure!(
                fs::symlink_metadata(&lock_path)?.is_file(),
                "invalid journal lock"
            );
            File::options().read(true).write(true).open(lock_path)?
        };
        lock.try_lock()
            .context("exclusive settlement lock unavailable")?;
        if create {
            lock.sync_all()?;
            File::open(root.parent().context("missing journal parent")?)?.sync_all()?;
        }
        Ok(Self {
            root,
            directory,
            _lock: lock,
        })
    }

    fn read(&self) -> Result<Vec<u8>> {
        let path = self.root.join(CURRENT);
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.is_file() && meta.len() <= MAX_FILE as u64,
            "invalid journal file"
        );
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        File::open(path)?
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == meta.len(), "journal size changed");
        Ok(bytes)
    }

    fn publish(&self, record: &Record) -> Result<[u8; 48]> {
        let bytes = norito::encode_canonical(record)?;
        ensure!(bytes.len() <= MAX_FILE, "oversized journal");
        let staged = self.root.join(STAGED);
        let mut file = File::create_new(&staged)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(staged, self.root.join(CURRENT))?;
        self.directory.sync_all()?;
        Ok(Sha384::digest(&bytes).into())
    }

    fn finish_recovery(&self) -> Result<()> {
        // Only the renamed snapshot commits. Never promote an unfinished
        // candidate, even when it contains a fully valid signed redemption.
        let staged = self.root.join(STAGED);
        match fs::symlink_metadata(&staged) {
            Ok(meta) => {
                ensure!(meta.is_file(), "invalid pending journal");
                fs::remove_file(staged)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        // Also completes recovery after a rename with an uncertain sync.
        self.directory.sync_all()?;
        Ok(())
    }
}

/// Exclusive local settlement book. A failed storage operation closes the
/// in-memory book to all queries and updates until the owner drops and reopens it.
pub struct Journal<'a> {
    directory: Directory,
    record: Record,
    pin: [u8; 48],
    receipts: [Option<(u32, u128)>; WALLETS],
    book: Option<Settlement<'a>>,
}

impl<'a> Journal<'a> {
    /// Initialize a new private directory under an existing trusted parent.
    /// Existing paths, even empty directories, are refused. Never use this to
    /// recover a previously initialized allocation.
    pub fn create(
        path: impl AsRef<Path>,
        verifier: &'a Verifier,
        grant: &'a Grant,
    ) -> Result<Self> {
        let book = Settlement::new(verifier, grant)?;
        let record = Record {
            version: 1,
            circuit: verifier.key_id(),
            grant_root: digest_bytes(grant.root()),
            count: 0,
            notes: Default::default(),
        };
        let directory = Directory::acquire(path.as_ref(), true)?;
        let pin = directory.publish(&record)?;
        Ok(Self {
            directory,
            record,
            pin,
            receipts: [None; WALLETS],
            book: Some(book),
        })
    }

    /// Reverify the committed snapshot. A missing or damaged file fails closed.
    /// This assumes the filesystem preserves the latest snapshot across restarts.
    pub fn open(path: impl AsRef<Path>, verifier: &'a Verifier, grant: &'a Grant) -> Result<Self> {
        Self::recover(path.as_ref(), verifier, grant, None)
    }

    /// Additionally require an independently retained SHA-384 checkpoint.
    /// A mismatch requires reconciliation, including after an interrupted update.
    pub fn open_at(
        path: impl AsRef<Path>,
        verifier: &'a Verifier,
        grant: &'a Grant,
        checkpoint: [u8; 48],
    ) -> Result<Self> {
        Self::recover(path.as_ref(), verifier, grant, Some(checkpoint))
    }

    fn recover(
        path: &Path,
        verifier: &'a Verifier,
        grant: &'a Grant,
        expected: Option<[u8; 48]>,
    ) -> Result<Self> {
        let mut book = Settlement::new(verifier, grant)?;
        let directory = Directory::acquire(path, false)?;
        let bytes = directory.read()?;
        let pin = Sha384::digest(&bytes).into();
        ensure!(
            expected.is_none_or(|v| v == pin),
            "journal checkpoint mismatch"
        );
        let record = Record::decode(&bytes, verifier.key_id(), digest_bytes(grant.root()))?;
        let mut receipts = [None; WALLETS];
        for (i, note) in record
            .notes
            .iter()
            .take(usize::from(record.count))
            .enumerate()
        {
            receipts[i] = Some(book.settle(note).context("invalid committed redemption")?);
        }
        directory.finish_recovery()?;
        Ok(Self {
            directory,
            record,
            pin,
            receipts,
            book: Some(book),
        })
    }

    /// SHA-384 of the current canonical snapshot. Retain independently if needed.
    pub fn checkpoint(&self) -> Result<[u8; 48]> {
        self.book.as_ref().context(UNCERTAIN)?;
        Ok(self.pin)
    }

    /// Unreleased units, including debited fees, in this book.
    pub fn remaining(&self) -> Result<u128> {
        Ok(self.book.as_ref().context(UNCERTAIN)?.remaining())
    }

    /// Recheck a complete signed transfer against a particular accepted book.
    /// The caller supplies an independently retained checkpoint. The result
    /// describes the transfer and has no payout or wallet mutation authority.
    pub fn covered_transfer(
        &mut self,
        expected: [u8; 48],
        request: &[u8],
        payment: &[u8],
        credit: &[u8],
    ) -> Result<(u32, u32, u128, u128)> {
        let book = self.book.as_ref().context(UNCERTAIN)?;
        ensure!(expected == self.pin, "journal checkpoint mismatch");
        let result = book.covered_transfer(request, payment, credit)?;
        // A read error or changed snapshot invalidates every cached receipt.
        // Invalid transfer input above leaves the known book intact.
        let checked = self.book.take();
        ensure!(
            Sha384::digest(self.directory.read()?).as_slice() == expected,
            "journal changed during transfer verification"
        );
        self.book = checked;
        Ok(result)
    }

    /// Look up a prior result by exact original bytes after a lost reply.
    /// Finding a receipt never authorizes an additional payout.
    pub fn receipt(&self, note: &[u8]) -> Result<Option<(u32, u128)>> {
        self.book.as_ref().context(UNCERTAIN)?;
        Ok(self
            .record
            .notes
            .iter()
            .position(|n| n == note)
            .and_then(|i| self.receipts[i]))
    }

    /// Verify and publish a previously unseen redemption in this book. If
    /// publication fails, reopen and check [Self::receipt] before retrying.
    pub fn settle(&mut self, note: &[u8]) -> Result<(u32, u128)> {
        let book = self.book.as_mut().context(UNCERTAIN)?;
        let i = usize::from(self.record.count);
        ensure!(
            i < WALLETS && (1..=MAX_NOTE).contains(&note.len()),
            "journal capacity or note size"
        );
        let payout = book.settle(note)?;
        // No result may escape after the in-memory mutation unless the new
        // snapshot and its directory entry have both been synced.
        let updated = self.book.take();
        ensure!(
            Sha384::digest(self.directory.read()?).as_slice() == self.pin,
            "journal changed during settlement"
        );
        self.record.notes[i] = note.to_vec();
        self.record.count += 1;
        self.pin = self.directory.publish(&self.record).context(UNCERTAIN)?;
        self.receipts[i] = Some(payout);
        self.book = updated;
        Ok(payout)
    }
}

#[cfg(test)]
pub(crate) use tests::test_recovery;

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Result<Self> {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("journal test entropy"))?;
            let path = std::env::temp_dir().join(format!(
                "kagemusha-pq-journal-{:032x}",
                u128::from_le_bytes(bytes)
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn blank() -> Record {
        Record {
            version: 1,
            circuit: [1; 32],
            grant_root: [2; 32],
            count: 0,
            notes: Default::default(),
        }
    }

    #[test]
    fn even_empty_snapshots_require_exact_pins_shape_and_encoding() -> Result<()> {
        let mut record = blank();
        let bytes = norito::encode_canonical(&record)?;
        let decode = |bytes: &[u8]| Record::decode(bytes, [1; 32], [2; 32]);
        assert_eq!(decode(&bytes)?.count, 0);
        assert!(Record::decode(&bytes, [3; 32], [2; 32]).is_err());
        assert!(Record::decode(&bytes, [1; 32], [3; 32]).is_err());
        assert!(decode(&bytes[..bytes.len() - 1]).is_err());
        assert!(decode(&[bytes.as_slice(), &[0]].concat()).is_err());
        assert!(decode(&vec![0; MAX_FILE + 1]).is_err());
        record.count = 1;
        assert!(decode(&norito::encode_canonical(&record)?).is_err());
        record.count = u8::MAX;
        assert!(decode(&norito::encode_canonical(&record)?).is_err());
        record.count = 0;
        record.notes[WALLETS - 1].push(1);
        assert!(decode(&norito::encode_canonical(&record)?).is_err());
        record = blank();
        record.version = 2;
        assert!(decode(&norito::encode_canonical(&record)?).is_err());
        Ok(())
    }

    #[test]
    fn exclusive_lock_survives_snapshot_replacement_and_rejects_reinitialization() -> Result<()> {
        let scratch = Scratch::new()?;
        let path = scratch.0.join("book");
        assert!(Directory::acquire(&path, false).is_err());
        let current = Directory::acquire(&path, true)?;
        assert!(Directory::acquire(&path, true).is_err());
        current.publish(&blank())?;
        current.publish(&blank())?;
        assert!(Directory::acquire(&path, false).is_err());
        drop(current);
        let reopened = Directory::acquire(&path, false)?;
        assert_eq!(reopened.read()?, norito::encode_canonical(&blank())?);
        let staged = path.join(STAGED);
        fs::write(&staged, b"incomplete")?;
        reopened.finish_recovery()?;
        assert!(!staged.try_exists()?);
        fs::remove_file(path.join(CURRENT))?;
        assert!(reopened.read().is_err());
        Ok(())
    }

    /// Called from the real two-wallet proof test to reuse its independently
    /// approved verifier, signed redemptions and incompatible signed branch.
    pub(crate) fn test_recovery(
        verifier: &Verifier,
        grant: &Grant,
        note_a: &[u8],
        note_b: &[u8],
        fork: &[u8],
        [request, payment, credit]: [&[u8]; 3],
    ) -> Result<()> {
        let scratch = Scratch::new()?;
        let path = scratch.0.join("book");
        let current = path.join(CURRENT);
        let mut book = Journal::create(&path, verifier, grant)?;
        let initial = book.checkpoint()?;
        assert!(Journal::open(&path, verifier, grant).is_err());
        assert_eq!(book.remaining()?, grant.reserve());
        assert_eq!(book.receipt(note_b)?, None);

        assert!(
            book.covered_transfer(initial, request, payment, credit)
                .is_err()
        );
        assert_eq!(book.checkpoint()?, initial);

        // Real I/O failure before rename. The mutable owner must fail closed.
        fs::write(path.join(STAGED), b"incomplete old attempt")?;
        assert!(book.settle(note_b).is_err());
        assert!(book.remaining().is_err());
        assert!(book.receipt(note_b).is_err());
        assert!(book.checkpoint().is_err());
        assert!(
            book.covered_transfer(initial, request, payment, credit)
                .is_err()
        );
        assert!(book.settle(note_a).is_err());
        drop(book);
        let mut book = Journal::open_at(&path, verifier, grant, initial)?;
        assert_eq!(book.remaining()?, grant.reserve());
        assert_eq!(book.receipt(note_b)?, None);
        assert_eq!(book.settle(note_b)?, (1, 10));
        let first = book.checkpoint()?;
        drop(book); // A lost reply must never imply a new payout.

        assert!(Journal::open_at(&path, verifier, grant, initial).is_err());
        let mut book = Journal::open_at(&path, verifier, grant, first)?;
        assert_eq!(book.receipt(note_b)?, Some((1, 10)));
        assert_eq!(book.receipt(note_a)?, None);
        assert_eq!(
            book.covered_transfer(first, request, payment, credit)?,
            (0, 1, 10, 1)
        );
        assert!(
            book.covered_transfer(initial, request, payment, credit)
                .is_err()
        );
        assert!(
            book.covered_transfer(first, request, payment, payment)
                .is_err()
        );
        assert_eq!(book.checkpoint()?, first);
        let before = fs::read(&current)?;
        fs::write(&current, &before[..before.len() - 1])?;
        assert!(
            book.covered_transfer(first, request, payment, credit)
                .is_err()
        );
        fs::write(&current, before)?;
        assert!(book.checkpoint().is_err());
        assert!(book.remaining().is_err());
        assert!(book.receipt(note_b).is_err());
        assert!(book.settle(note_a).is_err());
        drop(book);
        let mut book = Journal::open_at(&path, verifier, grant, first)?;
        assert!(book.settle(note_b).is_err());
        assert!(book.settle(fork).is_err());
        assert_eq!(book.checkpoint()?, first);
        assert_eq!(book.remaining()?, grant.reserve() - 10);
        assert_eq!(book.settle(note_a)?, (0, 89));
        drop(book);
        let mut book = Journal::open(&path, verifier, grant)?;
        assert_eq!(book.remaining()?, grant.reserve() - 99);
        assert_eq!(book.receipt(note_a)?, Some((0, 89)));
        assert!(book.settle(note_a).is_err());
        assert!(book.settle(note_b).is_err());
        drop(book);

        // Re-encode a valid outer frame around invalid evidence. A checksum
        // or a count alone must never restore a balance or a payout right.
        let saved = fs::read(&current)?;
        let mut record = Record::decode(&saved, verifier.key_id(), digest_bytes(grant.root()))?;
        record.notes[1] = fork.to_vec();
        fs::write(&current, norito::encode_canonical(&record)?)?;
        assert!(Journal::open(&path, verifier, grant).is_err());
        record.notes[1] = note_b.to_vec();
        fs::write(&current, norito::encode_canonical(&record)?)?;
        assert!(Journal::open(&path, verifier, grant).is_err());
        record.notes[1] = note_a.to_vec();
        record.notes[1][note_a.len() - 1] ^= 1;
        fs::write(&current, norito::encode_canonical(&record)?)?;
        assert!(Journal::open(&path, verifier, grant).is_err());
        fs::write(&current, &saved[..saved.len() - 1])?;
        assert!(Journal::open(&path, verifier, grant).is_err());
        fs::remove_file(&current)?;
        assert!(Journal::open(&path, verifier, grant).is_err());
        assert!(Journal::create(&path, verifier, grant).is_err());
        Ok(())
    }
}
