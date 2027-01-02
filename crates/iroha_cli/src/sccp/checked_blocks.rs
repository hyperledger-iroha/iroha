//! The blocks that this computer has already checked.
//!
//! An authenticated command trusts the signed genesis only, so it checks every certificate from
//! there to its cut. That grows with the chain until no command ends in time. So a command saves
//! how far it got, and the next one checks only what is new.
//!
//! A saved position is the native restart checkpoint of a verifier that began at the selected
//! signed genesis or at an earlier saved position. No endpoint ever supplies one. Each import checks
//! the genesis, the network, the chain and the certificate of the position again, but against the
//! committee that the file itself names. It does not prove that the genesis validators chose that
//! committee. So a position is trusted only because this user wrote it, into an owner-only directory
//! beside the journal. Never take one over from another computer, person or shared backup. A command
//! that pins a committee in a deployment does not use any, see [`super::origin::authenticate`].
//!
//! All positions lie in one history. A walk that goes past the newest usable one compares itself with it
//! before it saves anything, under a lock. If validators signed two histories, that ends the
//! command. Without the lock, without a readable directory and for a cut below the newest position
//! there is no such comparison, and the command is as strong as one without any position.
//!
//! A verifier that resumed holds no older decision. [`CheckedBlocks::earlier`] checks such a block
//! from the saved position below it, and goes on until it reaches the known history again.
//!
//! What cannot be read, written or deleted here costs time and is a warning. It never makes a command
//! accept a block.

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::data_model::sumeragi_finality::{
    FinalityReadError, MAX_FINALITY_CHECKPOINT_BYTES, SumeragiFinalityCheckpoint,
    SumeragiFinalityProof, SumeragiFinalityVerifier, VerifiedSumeragiBlock,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_sccp_wallet::journal::SccpJournalRoot;
use std::{
    ffi::OsStr,
    fs::{File, TryLockError},
    num::NonZeroU64,
    path::Path,
    time::{Duration, Instant},
};

/// Raise this with the format of the checkpoint, so that two releases of the command do not delete
/// each other's positions. Raise it also when a release checks blocks more strictly than before, or
/// it would go on trusting what an older one accepted.
const FORMAT: u32 = 1;
/// In each range of 2 to the power of this many blocks one walked position stays for good. So a
/// question about an older block takes at most a walk through two of these ranges, where commands
/// saved their walks.
const RANGE_BITS: u32 = 12;
/// Ranges of each smaller size in which one walked position stays.
const RANGES: u64 = 4;
/// Between two tries to get the lock.
const LOCK_PAUSE: Duration = Duration::from_millis(50);
/// More files than this directory holds before a chain has some 250 million blocks.
const MAX_FILES: usize = 65_536;

/// What only tests change.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// Time after which a long walk saves its progress, so that a command that somebody stops loses
    /// little. A walk that the endpoint ends saves it in any case.
    save_every: Duration,
    /// How long a command waits for others that read or write here.
    lock_wait: Duration,
    /// Decisions that a walk keeps in memory. Older ones are checked again if a command needs them.
    retained: usize,
    /// Blocks that a walk to an older block has to check before its position is worth a file.
    worth_keeping: u64,
    /// Older blocks that commands asked for, such as the committee starts of a monitor.
    asked: usize,
}

const LIMITS: Limits = Limits {
    save_every: Duration::from_secs(5),
    lock_wait: Duration::from_secs(3),
    retained: 4_096,
    worth_keeping: 64,
    asked: 256,
};

/// Two certified blocks at one height.
#[derive(Debug, thiserror::Error)]
#[error(
    "this computer has checked another certified block at height {0} before. Either the validators \
     signed two histories or a saved position was changed. Sign nothing and find out which"
)]
pub(super) struct OtherHistory(u64);

/// Only a block that differs shows another history. A limit of this computer shows nothing.
fn same_history(
    compared: Result<VerifiedSumeragiBlock, FinalityReadError>,
    height: u64,
) -> Result<()> {
    match compared {
        Ok(_) => Ok(()),
        Err(error @ FinalityReadError::Invalid(_)) => Err(error).wrap_err(OtherHistory(height)),
        Err(error) => Err(error).wrap_err_with(|| {
            format!("cannot compare the certified block at height {height} with the saved one")
        }),
    }
}

/// One file. `asked` marks an older block that a command needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Saved {
    height: u64,
    asked: bool,
}

impl Saved {
    fn name(self) -> String {
        let kind = if self.asked { "asked" } else { "walked" };
        format!("{:020}.{kind}", self.height)
    }

    fn parse(name: &OsStr) -> Option<Self> {
        let (height, kind) = name.to_str()?.split_once('.')?;
        let saved = Self {
            height: height.parse().ok()?,
            asked: kind == "asked",
        };
        (saved.name().as_str() == name).then_some(saved)
    }
}

/// A saved position after every check of its import.
struct Position {
    checkpoint: SumeragiFinalityCheckpoint,
    verifier: SumeragiFinalityVerifier,
    tip: VerifiedSumeragiBlock,
}

/// The saved positions of one network.
#[derive(Debug)]
pub(super) struct CheckedBlocks {
    directory: PrivateDirectory,
    genesis: SumeragiFinalityVerifier,
    limits: Limits,
}

impl CheckedBlocks {
    /// Open the positions beside the journal at `journal`. `genesis` is the verifier of the
    /// selected signed genesis.
    pub fn open(journal: &Path, genesis: &SumeragiFinalityVerifier) -> Result<Self> {
        let root = SccpJournalRoot::open(journal)?;
        let network = hex::encode(genesis.initial_epoch().network_id.as_bytes());
        let name = format!("checked-blocks-{FORMAT}-{network}");
        Ok(Self {
            directory: PrivateDirectory::open(root.path())?
                .ensure_child(&name)
                .wrap_err_with(|| format!("cannot use {}", root.path().join(&name).display()))?,
            genesis: genesis.clone().into_genesis_verifier(),
            limits: LIMITS,
        })
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    /// Only one command at a time writes, or reads while nothing is written.
    fn lock(&self) -> Result<File> {
        let file = self.directory.open_lock("lock")?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) if started.elapsed() < self.limits.lock_wait => {
                    std::thread::sleep(LOCK_PAUSE);
                }
                Err(error) => {
                    return Err(error).wrap_err_with(|| {
                        format!(
                            "another command holds the lock in {}",
                            self.path().display()
                        )
                    });
                }
            }
        }
    }

    /// The lock for reading. A file appears at once and as a whole, so without the lock a reader
    /// can miss one, but it never reads a part.
    fn reading(&self) -> Option<File> {
        self.lock().inspect_err(warn).ok()
    }

    /// Every position, the lowest first.
    fn saved(&self) -> Result<Vec<Saved>> {
        let mut names = self.directory.entries(MAX_FILES);
        for _ in 0..2 {
            // Without the lock another command can change the directory during the listing.
            if names.is_err() {
                std::thread::sleep(LOCK_PAUSE);
                names = self.directory.entries(MAX_FILES);
            }
        }
        let names = names.wrap_err_with(|| format!("cannot list {}", self.path().display()))?;
        let mut saved: Vec<_> = names.iter().filter_map(|name| Saved::parse(name)).collect();
        saved.sort_unstable();
        Ok(saved)
    }

    /// Authenticate one position, or nothing if the file is damaged, gone or of another genesis.
    fn import(&self, saved: Saved) -> Result<Option<Position>> {
        let read = self
            .directory
            .read_optional(saved.name(), MAX_FINALITY_CHECKPOINT_BYTES)
            .wrap_err_with(|| {
                format!("cannot read {}", self.path().join(saved.name()).display())
            })?;
        let Some(bytes) = read else {
            return Ok(None);
        };
        let Ok(checkpoint) = SumeragiFinalityCheckpoint::decode_canonical(&bytes) else {
            return Ok(None);
        };
        let imported = SumeragiFinalityVerifier::from_trusted_checkpoint_with_tip(
            &checkpoint,
            &self.genesis.initial_epoch().network_id,
            self.genesis.chain_id(),
        );
        Ok(imported
            .ok()
            .filter(|(verifier, tip)| {
                tip.height() == saved.height
                    && verifier.root_scope() == self.genesis.root_scope()
                    && verifier.instance() == self.genesis.instance()
                    && verifier.initial_epoch() == self.genesis.initial_epoch()
            })
            .map(|(verifier, tip)| Position {
                checkpoint,
                verifier,
                tip,
            }))
    }

    /// The first usable one of `saved` whose height is `wanted`.
    fn first(
        &self,
        saved: impl IntoIterator<Item = Saved>,
        wanted: impl Fn(u64) -> bool,
    ) -> Option<Position> {
        saved
            .into_iter()
            .filter(|saved| wanted(saved.height))
            .find_map(|saved| self.import(saved).inspect_err(warn).ok().flatten())
    }

    /// The verifier and the block of the highest usable position up to `highest`.
    pub fn resume(
        &self,
        highest: u64,
    ) -> Option<(SumeragiFinalityVerifier, VerifiedSumeragiBlock)> {
        let _lock = self.reading();
        let saved = self.saved().inspect_err(warn).ok()?;
        self.first(saved.into_iter().rev(), |height| height <= highest)
            .map(|position| (position.verifier, position.tip))
    }

    /// Save the position of `verifier`, whose newest block `tip` proves.
    pub fn save(
        &self,
        verifier: &mut SumeragiFinalityVerifier,
        tip: &SumeragiFinalityProof,
    ) -> Result<()> {
        // What a walk forgets has to lie below a position of its own history.
        if warn_unless_other_history(self.extend(verifier, tip))? == Some(true) {
            verifier.retain_recent_decisions(self.limits.retained);
        }
        Ok(())
    }

    /// Whether the block of `tip` is now a position. It is none if another command got further.
    fn extend(
        &self,
        verifier: &SumeragiFinalityVerifier,
        tip: &SumeragiFinalityProof,
    ) -> Result<bool> {
        const ALONE: &str = "this walk was not compared with the saved positions";
        let _lock = self.lock().wrap_err(ALONE)?;
        for name in self.directory.entries(MAX_FILES).wrap_err(ALONE)? {
            // Under the lock nobody is writing, so this is what a stopped command left.
            if name
                .to_str()
                .is_some_and(|name| name.starts_with(".iroha-fs-"))
            {
                self.remove(&name);
            }
        }
        for newest in self.saved().wrap_err(ALONE)?.into_iter().rev() {
            let position = match self.import(newest) {
                Ok(Some(position)) => position,
                Ok(None) => {
                    self.remove(newest.name().as_ref());
                    continue;
                }
                Err(error) => {
                    warn(&error);
                    continue;
                }
            };
            if newest.height > tip.height() {
                return Ok(false);
            }
            ensure!(
                verifier.oldest_authenticated_height() < Some(newest.height),
                "this walk no longer holds block {} and cannot compare itself with it",
                newest.height
            );
            let compared = verifier.verify_retained_decision(position.checkpoint.tip());
            same_history(compared, newest.height)?;
            if newest.height == tip.height() {
                return Ok(true);
            }
            break;
        }
        let saved = Saved {
            height: tip.height(),
            asked: false,
        };
        self.write(saved, &verifier.export_checkpoint(tip)?)?;
        for old in surplus(&self.saved()?) {
            self.remove(old.name().as_ref());
        }
        Ok(true)
    }

    /// Delete one file. One that this user cannot delete must not keep the others.
    fn remove(&self, name: &OsStr) {
        let path = self.path().join(name);
        let removed = self
            .directory
            .remove_private(name)
            .wrap_err_with(|| format!("cannot delete {}", path.display()));
        if let Err(error) = removed {
            warn(&error);
        }
    }

    fn write(&self, saved: Saved, position: &SumeragiFinalityCheckpoint) -> Result<()> {
        Ok(self.directory.write_atomic(
            saved.name(),
            &position.encode_canonical()?,
            PublishMode::Replace,
        )?)
    }

    /// Authenticate `proof`, whose block lies below every decision that `known` can still check.
    ///
    /// The walk begins at the position below the block. It ends at the next saved position, or at the
    /// lowest decision of `known`, so the block is part of the same history as the selected cut.
    pub fn earlier(
        &self,
        known: &SumeragiFinalityVerifier,
        proof: &SumeragiFinalityProof,
        mut fetch: impl FnMut(NonZeroU64) -> Result<SumeragiFinalityProof>,
    ) -> Result<VerifiedSumeragiBlock> {
        let height = proof.height();
        let oldest = known
            .oldest_authenticated_height()
            .ok_or_else(|| eyre!("the cut holds no decision"))?;
        ensure!(height <= oldest, "the cut itself holds this decision");
        let (start, next) = {
            let _lock = self.reading();
            let saved = self.saved().inspect_err(warn).unwrap_or_default();
            let below = self.first(saved.iter().rev().copied(), |at| at <= height);
            let next = self.first(saved, |at| (height..=oldest).contains(&at));
            (below, next.map(|position| position.checkpoint))
        };
        // The lowest decision of `known` lacks the parent that a check needs.
        let end = next.as_ref().map_or(oldest + 1, |next| next.height());
        let mut verifier = start.map_or_else(|| self.genesis.clone(), |start| start.verifier);
        let from = verifier.authenticated_height().unwrap_or(0) + 1;
        let mut block = if from > height {
            Some(verifier.verify_retained_decision(proof)?)
        } else {
            None
        };
        let mut asked = None;
        let mut last = None;
        for current in from..=end {
            let fetched = fetch(NonZeroU64::new(current).expect("positive height"))?;
            verifier.verify(&fetched)?;
            if current == height {
                block = Some(verifier.verify_retained_decision(proof)?);
                if height > 1 && end - from >= self.limits.worth_keeping {
                    asked = Some(verifier.export_checkpoint(&fetched)?);
                }
            }
            verifier.retain_recent_decisions(0); // As many as a checkpoint holds.
            last = Some(fetched);
        }
        let compared = match (&next, &last) {
            (Some(next), _) => verifier.verify_retained_decision(next.tip()),
            (None, Some(last)) => known.verify_retained_decision(last),
            (None, None) => return Err(eyre!("no walk reaches the selected cut")),
        };
        same_history(compared, end)?;
        if let Some(position) = asked {
            warn_unless_other_history(self.remember(height, &position))?;
        }
        block.ok_or_else(|| eyre!("the walk did not reach block {height}"))
    }

    /// Keep an older block for the next command that asks for it, but not without a limit.
    fn remember(&self, height: u64, position: &SumeragiFinalityCheckpoint) -> Result<()> {
        let _lock = self.lock()?;
        let saved = Saved {
            height,
            asked: true,
        };
        self.write(saved, position)?;
        let mut saved = self.saved()?;
        while saved.iter().filter(|one| one.asked).count() > self.limits.asked
            && let Some(at) = least_useful(&saved)
        {
            self.remove(saved.remove(at).name().as_ref());
        }
        Ok(())
    }

    /// Whether a walk that saved its progress at `last` should do it again.
    pub fn is_due(&self, last: Instant) -> bool {
        last.elapsed() >= self.limits.save_every
    }
}

fn warn(error: &eyre::Report) {
    eprintln!("warning: this command checks more blocks of Taira than it has to: {error:#}");
}

fn warn_unless_other_history<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(error) if !error.is::<OtherHistory>() => {
            warn(&error);
            Ok(None)
        }
        other => other.map(Some),
    }
}

/// The walked positions to delete. For each power of two up to [`RANGE_BITS`], the lowest position
/// in each of the last [`RANGES`] ranges of that many blocks stays, and in the largest ranges it
/// stays for good. It was also the lowest one in every smaller range, so it was never deleted
/// before. The first one of all stays for what commands ask about the first blocks.
fn surplus(saved: &[Saved]) -> Vec<Saved> {
    let walked: Vec<_> = saved.iter().filter(|one| !one.asked).copied().collect();
    let Some(newest) = walked.last() else {
        return Vec::new();
    };
    let stays = |at: usize| {
        let (below, height) = (walked[at - 1].height, walked[at].height);
        (0..=RANGE_BITS).any(|power| {
            let range = height >> power;
            range != below >> power
                && (power == RANGE_BITS || range + RANGES > newest.height >> power)
        })
    };
    (1..walked.len())
        .filter(|at| walked[*at] != *newest && !stays(*at))
        .map(|at| walked[at])
        .collect()
}

/// Which block that somebody asked for saves the shortest walk, from the position below it to the
/// one above it.
fn least_useful(saved: &[Saved]) -> Option<usize> {
    let walk = |at: usize| {
        let below = at.checked_sub(1).map_or(0, |at| saved[at].height);
        saved.get(at + 1).unwrap_or(&saved[at]).height - below
    };
    (0..saved.len())
        .filter(|at| saved[*at].asked)
        .min_by_key(|at| walk(*at))
}

#[cfg(test)]
mod tests {
    use super::{super::origin, *};
    use iroha::{crypto::Hash, data_model::testing::native_finality::NativeFinalityFixture};
    use std::cell::RefCell;

    /// Blocks 1 to `height` of one certified chain. The block at `other` has another result, so
    /// two chains with different values of it are two histories of the same genesis.
    struct Chain {
        native: NativeFinalityFixture,
        proofs: Vec<SumeragiFinalityProof>,
        fetched: RefCell<Vec<u64>>,
    }

    impl Chain {
        fn new(height: u64, other: Option<u64>) -> Self {
            let mut native = NativeFinalityFixture::start("checked-blocks");
            let mut proofs = vec![native.genesis_proof().clone()];
            for current in 2..=height {
                let block = native.block_with_submitted_work(native.next_header());
                proofs.push(if other == Some(current) {
                    native.certify_with_world_root(block, Hash::new(b"another result"))
                } else {
                    native.certify(block)
                });
            }
            Self {
                native,
                proofs,
                fetched: RefCell::default(),
            }
        }

        /// The verifier as a command builds it, before any certificate.
        fn genesis(&self) -> SumeragiFinalityVerifier {
            let committee = self.native.genesis_proof().committee.clone();
            SumeragiFinalityVerifier::new(self.native.genesis(), self.native.chain_id(), committee)
                .unwrap()
        }

        fn proof(&self, height: u64) -> &SumeragiFinalityProof {
            &self.proofs[usize::try_from(height - 1).unwrap()]
        }

        fn fetch(&self, height: NonZeroU64) -> Result<SumeragiFinalityProof> {
            self.fetched.borrow_mut().push(height.get());
            Ok(self.proof(height.get()).clone())
        }

        fn open(&self, directory: &tempfile::TempDir) -> CheckedBlocks {
            CheckedBlocks::open(&directory.path().join("journal"), &self.genesis()).unwrap()
        }

        /// One command with a cut at `height`: its verifier and the heights that it read.
        fn command(
            &self,
            checked: &CheckedBlocks,
            height: u64,
        ) -> Result<(SumeragiFinalityVerifier, Vec<u64>)> {
            self.fetched.borrow_mut().clear();
            let mut verifier = self.genesis();
            let tip =
                origin::certified_tip(&mut verifier, Some(checked), height, |at| self.fetch(at))?;
            assert_eq!(tip.height(), height);
            assert_eq!(tip.header().hash(), self.proof(height).block_header.hash());
            Ok((verifier, self.fetched.borrow().clone()))
        }
    }

    fn heights(checked: &CheckedBlocks, asked: bool) -> Vec<u64> {
        let saved = checked.saved().unwrap().into_iter();
        saved
            .filter(|one| one.asked == asked)
            .map(|one| one.height)
            .collect()
    }

    #[test]
    fn a_command_checks_only_the_blocks_after_the_last_one() {
        let (chain, directory) = (Chain::new(12, None), tempfile::tempdir().unwrap());
        let checked = chain.open(&directory);
        let read = |height| chain.command(&checked, height).unwrap().1;
        assert_eq!(read(6), (1..=6).collect::<Vec<_>>());
        assert_eq!(read(6), Vec::<u64>::new());
        assert_eq!(read(9), [7, 8, 9]);
        // An older cut starts from the position below it and replaces nothing.
        assert_eq!(read(8), [7, 8]);
        assert_eq!(heights(&checked, false), [6, 9]);
        // So does another process, but not one with another genesis.
        let (_, again) = chain.command(&chain.open(&directory), 12).unwrap();
        assert_eq!(again, [10, 11, 12]);
        let foreign = NativeFinalityFixture::start_at("checked-blocks", 7);
        let foreign = SumeragiFinalityVerifier::new(
            foreign.genesis(),
            foreign.chain_id(),
            foreign.genesis_proof().committee.clone(),
        )
        .unwrap();
        let other = CheckedBlocks::open(&directory.path().join("journal"), &foreign).unwrap();
        assert_ne!(other.path(), checked.path());
        for name in checked.directory.entries(MAX_FILES).unwrap() {
            std::fs::copy(checked.path().join(&name), other.path().join(&name)).unwrap();
        }
        assert_eq!(heights(&other, false), [6, 9, 12]);
        assert!(other.resume(u64::MAX).is_none());
    }

    #[test]
    fn a_walk_that_was_stopped_goes_on_where_it_was() {
        let (chain, directory) = (Chain::new(9, None), tempfile::tempdir().unwrap());
        let mut checked = chain.open(&directory);
        checked.limits.save_every = Duration::ZERO;
        let stopped = origin::certified_tip(&mut chain.genesis(), Some(&checked), 9, |height| {
            ensure!(height.get() < 7, "the endpoint does not answer");
            chain.fetch(height)
        });
        assert!(stopped.is_err());
        // What a killed writer leaves is removed and never read.
        let left = ["left", "foreign"].map(|name| checked.path().join(format!(".iroha-fs-{name}")));
        for left in &left {
            std::fs::write(left, b"half a position").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::Permissions::from_mode;
            std::fs::set_permissions(&left[0], mode(0o600)).unwrap();
            // What cannot be deleted stays and keeps nothing else.
            std::fs::set_permissions(&left[1], mode(0o644)).unwrap();
            let third = Saved {
                height: 3,
                asked: false,
            };
            std::fs::set_permissions(checked.path().join(third.name()), mode(0o644)).unwrap();
        }
        assert_eq!(chain.command(&checked, 9).unwrap().1, [7, 8, 9]);
        assert!(!left[0].exists());
        #[cfg(unix)]
        assert_eq!(heights(&checked, false), [2, 3, 4, 6, 7, 8, 9]);
    }

    /// However long ago the last position was saved.
    #[test]
    fn a_walk_that_the_endpoint_ends_keeps_what_it_has_checked() {
        let (chain, fork) = (Chain::new(9, None), Chain::new(9, Some(3)));
        let directory = tempfile::tempdir().unwrap();
        let mut checked = chain.open(&directory);
        checked.limits.save_every = Duration::from_secs(3_600);
        let stopped = |checked: &CheckedBlocks, last: u64| {
            origin::certified_tip(&mut chain.genesis(), Some(checked), 9, |height| {
                ensure!(height.get() <= last, "the endpoint does not answer");
                chain.fetch(height)
            })
            .unwrap_err()
            .to_string()
        };
        // Genesis is no position.
        for last in [0, 1] {
            assert_eq!(stopped(&checked, last), "the endpoint does not answer");
            assert_eq!(heights(&checked, false), Vec::<u64>::new());
        }
        assert_eq!(stopped(&checked, 6), "the endpoint does not answer");
        assert_eq!(heights(&checked, false), [6]);
        // Without a new block there is nothing to save.
        assert_eq!(stopped(&checked, 6), "the endpoint does not answer");
        assert_eq!(chain.command(&checked, 9).unwrap().1, [7, 8, 9]);
        assert_eq!(heights(&checked, false), [6, 9]);
        // Another history is the news, not the endpoint that does not answer.
        let empty = tempfile::tempdir().unwrap();
        let checked = chain.open(&empty);
        let error = origin::certified_tip(&mut fork.genesis(), Some(&checked), 9, |height| {
            if height.get() == 8 {
                chain.command(&checked, 6).unwrap();
                return Err(eyre!("the endpoint does not answer"));
            }
            fork.fetch(height)
        })
        .unwrap_err();
        assert!(error.is::<OtherHistory>(), "{error:#}");
    }

    #[test]
    fn an_older_block_is_checked_in_the_same_history_and_only_once() {
        let (chain, directory) = (Chain::new(24, None), tempfile::tempdir().unwrap());
        let mut checked = chain.open(&directory);
        for height in [5, 12, 24] {
            chain.command(&checked, height).unwrap();
        }
        let (known, _) = chain.command(&checked, 24).unwrap();
        assert_eq!(known.oldest_authenticated_height(), Some(22));
        let read = |checked: &CheckedBlocks, height: u64| {
            chain.fetched.borrow_mut().clear();
            let block = checked
                .earlier(&known, chain.proof(height), |at| chain.fetch(at))
                .unwrap();
            assert_eq!(block.height(), height);
            chain.fetched.borrow().clone()
        };
        // A short walk is not worth a file.
        assert_eq!(read(&checked, 8), (6..=12).collect::<Vec<_>>());
        assert_eq!(heights(&checked, true), Vec::<u64>::new());
        checked.limits.worth_keeping = 1;
        assert_eq!(read(&checked, 8), (6..=12).collect::<Vec<_>>());
        assert_eq!(read(&checked, 8), Vec::<u64>::new());
        assert_eq!(read(&checked, 12), Vec::<u64>::new());
        // Above the last position below the cut the walk ends in the cut itself.
        assert_eq!(read(&checked, 15), (13..=23).collect::<Vec<_>>());
        assert_eq!(read(&checked, 22), (16..=23).collect::<Vec<_>>());
        assert_eq!(read(&checked, 1), (1..=5).collect::<Vec<_>>());
        assert_eq!(heights(&checked, true), [8, 15, 22]);
        // A certificate that does not belong to the block is refused, also with a saved position,
        // and without one before the walk goes on.
        for height in [8, 10] {
            let mut wrong = chain.proof(height).clone();
            wrong.block_wire = chain.proof(9).block_wire.clone();
            chain.fetched.borrow_mut().clear();
            let answer = checked.earlier(&known, &wrong, |at| chain.fetch(at));
            assert!(answer.is_err());
            assert!(chain.fetched.borrow().last() < Some(&11));
        }
        assert!(
            checked
                .earlier(&known, chain.proof(23), |at| chain.fetch(at))
                .is_err()
        );
        // Of too many the one goes that saves the shortest walk.
        checked.limits.asked = 3;
        assert_eq!(read(&checked, 18), (16..=22).collect::<Vec<_>>());
        assert_eq!(heights(&checked, true), [8, 18, 22]);
        // Without any position it begins at genesis.
        let empty = tempfile::tempdir().unwrap();
        let block = chain
            .open(&empty)
            .earlier(&known, chain.proof(3), |at| chain.fetch(at));
        assert_eq!(block.unwrap().height(), 3);
    }

    #[test]
    fn two_certified_histories_end_the_command() {
        let (chain, fork) = (Chain::new(12, None), Chain::new(12, Some(6)));
        assert_eq!(chain.native.network_id(), fork.native.network_id());
        let directory = tempfile::tempdir().unwrap();
        let mut checked = chain.open(&directory);
        // This walk began before the other command had saved anything.
        let mut other = fork.genesis();
        for proof in &fork.proofs[..11] {
            other.verify(proof).unwrap();
        }
        chain.command(&checked, 10).unwrap();
        let error = checked.save(&mut other, fork.proof(11)).unwrap_err();
        assert!(error.is::<OtherHistory>(), "{error:#}");
        assert_eq!(heights(&checked, false), [10]);
        // Also if it ends at the same height.
        let mut same = fork.genesis();
        for proof in &fork.proofs[..10] {
            same.verify(proof).unwrap();
        }
        let error = checked.save(&mut same, fork.proof(10)).unwrap_err();
        assert!(error.is::<OtherHistory>(), "{error:#}");
        // From the saved position on only the first history can go on.
        let error = fork.command(&checked, 12).unwrap_err();
        assert!(error.to_string().contains("checked-blocks"), "{error:#}");
        let (known, _) = chain.command(&checked, 12).unwrap();
        checked.limits.worth_keeping = 1;
        let answers = |at: NonZeroU64| fork.fetch(at);
        let error = checked.earlier(&known, fork.proof(7), answers).unwrap_err();
        assert!(error.is::<OtherHistory>(), "{error:#}");
        let error = checked.earlier(&known, fork.proof(7), |at| chain.fetch(at));
        assert!(error.is_err());
        assert_eq!(heights(&checked, true), Vec::<u64>::new());
    }

    /// A walk forgets a decision only after it has a position in the history of this computer.
    #[test]
    fn a_walk_below_the_newest_position_forgets_nothing() {
        let (chain, fork) = (Chain::new(12, None), Chain::new(12, Some(3)));
        let directory = tempfile::tempdir().unwrap();
        let mut checked = chain.open(&directory);
        checked.limits.retained = 3;
        let (longest, _) = chain.command(&checked, 12).unwrap();
        assert_eq!(longest.oldest_authenticated_height(), Some(10));
        // The cut of this one is older, and its endpoint tells another history.
        checked.limits.save_every = Duration::ZERO;
        let (other, _) = fork.command(&checked, 9).unwrap();
        assert_eq!(other.oldest_authenticated_height(), Some(1));
        assert!(other.verify_retained_decision(chain.proof(5)).is_err());
        assert_eq!(heights(&checked, false), [12]);
        // Nor can a walk be saved that no longer holds the block of the newest position.
        let mut forgot = chain.genesis();
        for proof in &chain.proofs {
            forgot.verify(proof).unwrap();
        }
        forgot.retain_recent_decisions(3);
        let empty = tempfile::tempdir().unwrap();
        let checked = chain.open(&empty);
        chain.command(&checked, 5).unwrap();
        checked.save(&mut forgot, chain.proof(12)).unwrap();
        assert_eq!(heights(&checked, false), [5]);
    }

    #[test]
    fn a_command_that_holds_the_lock_costs_only_time() {
        let (chain, directory) = (Chain::new(9, None), tempfile::tempdir().unwrap());
        let mut checked = chain.open(&directory);
        chain.command(&checked, 5).unwrap();
        checked.limits.lock_wait = Duration::from_millis(120);
        let held = chain.open(&directory).lock().unwrap();
        assert!(checked.lock().is_err());
        assert_eq!(chain.command(&checked, 9).unwrap().1, [6, 7, 8, 9]);
        assert_eq!(heights(&checked, false), [5]);
        let waiting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        checked.limits.lock_wait = Duration::from_secs(60);
        drop(checked.lock().unwrap());
        assert_eq!(chain.command(&checked, 9).unwrap().1, [6, 7, 8, 9]);
        waiting.join().unwrap();
        assert_eq!(heights(&checked, false), [5, 9]);
    }

    #[test]
    fn commands_that_run_at_once_do_not_disturb_each_other() {
        let directory = tempfile::tempdir().unwrap();
        let journal = directory.path().join("journal");
        CheckedBlocks::open(&journal, &Chain::new(1, None).genesis()).unwrap();
        std::thread::scope(|scope| {
            for offset in 0..4 {
                let journal = &journal;
                scope.spawn(move || {
                    let chain = Chain::new(16, None);
                    let mut checked = CheckedBlocks::open(journal, &chain.genesis()).unwrap();
                    checked.limits.save_every = Duration::ZERO;
                    checked.limits.worth_keeping = 1;
                    checked.limits.lock_wait = Duration::from_secs(600);
                    for height in (4 + offset..=16).step_by(4) {
                        let (known, _) = chain.command(&checked, height).unwrap();
                        if known.oldest_authenticated_height() > Some(3) {
                            let older = chain.proof(3);
                            checked
                                .earlier(&known, older, |at| chain.fetch(at))
                                .unwrap();
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn a_damaged_position_costs_time_and_nothing_else() {
        let (chain, fork) = (Chain::new(12, None), Chain::new(12, Some(6)));
        let directory = tempfile::tempdir().unwrap();
        let checked = chain.open(&directory);
        chain.command(&checked, 5).unwrap();
        chain.command(&checked, 10).unwrap();
        let newest = Saved {
            height: 10,
            asked: false,
        };
        let path = checked.directory.path().join(newest.name());
        let good = std::fs::read(&path).unwrap();
        let mut flipped = good.clone();
        let middle = flipped.len() / 2;
        flipped[middle] ^= 1;
        let renamed = std::fs::read(
            path.with_file_name(
                Saved {
                    height: 5,
                    asked: false,
                }
                .name(),
            ),
        )
        .unwrap();
        for bad in [
            &good[..good.len() - 1],
            &flipped,
            &renamed,
            b"",
            b"position",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(chain.command(&checked, 10).unwrap().1, [6, 7, 8, 9, 10]);
            // The next walk past it has replaced it.
            assert_eq!(chain.command(&checked, 10).unwrap().1, Vec::<u64>::new());
        }
        // Neither does one that this user should not have written.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
            assert_eq!(chain.command(&checked, 10).unwrap().1, [6, 7, 8, 9, 10]);
            assert_eq!(chain.command(&checked, 11).unwrap().1.first(), Some(&6));
            assert_eq!(chain.command(&checked, 11).unwrap().1, Vec::<u64>::new());
            std::fs::remove_file(checked.path().join("00000000000000000011.walked")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        // A good position of another history is no damage.
        let elsewhere = tempfile::tempdir().unwrap();
        let foreign = fork.open(&elsewhere);
        fork.command(&foreign, 10).unwrap();
        std::fs::copy(foreign.directory.path().join(newest.name()), &path).unwrap();
        assert!(chain.command(&checked, 12).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_others_can_write_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let (chain, directory) = (Chain::new(2, None), tempfile::tempdir().unwrap());
        let checked = chain.open(&directory);
        chain.command(&checked, 2).unwrap();
        let path = checked.directory.path().to_owned();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(CheckedBlocks::open(&directory.path().join("journal"), &chain.genesis()).is_err());
    }

    /// A position holds the validators of its own time. The blocks after it name the next ones, and
    /// from then on only these count.
    #[test]
    fn a_position_from_before_a_change_of_validators_follows_it() {
        let (native, proofs) = NativeFinalityFixture::short_npos_four_seven_four_chain();
        let chain = Chain {
            native,
            proofs,
            fetched: RefCell::default(),
        };
        let tip = chain.proofs.last().unwrap().height();
        let validators = |height| &chain.proof(height).committee;
        let changes: Vec<u64> = (2..=tip)
            .filter(|height| validators(*height) != validators(height - 1))
            .collect();
        let seats = |height: &u64| validators(*height).len();
        assert_eq!(changes.iter().map(seats).collect::<Vec<_>>(), [7, 4]);
        for from in 2..tip {
            let directory = tempfile::tempdir().unwrap();
            let mut checked = chain.open(&directory);
            checked.limits.save_every = Duration::from_secs(3_600);
            chain.command(&checked, from).unwrap();
            for change in changes.iter().filter(|change| **change > from) {
                // The validators of the position itself are no longer asked.
                let stale =
                    origin::certified_tip(&mut chain.genesis(), Some(&checked), tip, |at| {
                        let mut proof = chain.fetch(at)?;
                        if at.get() == *change {
                            proof.committee = validators(change - 1).clone();
                        }
                        Ok(proof)
                    });
                assert!(stale.is_err(), "from {from} over {change}");
                assert_eq!(heights(&checked, false), [from]);
            }
            let (known, read) = chain.command(&checked, tip).unwrap();
            assert_eq!(read, (from + 1..=tip).collect::<Vec<_>>());
            // The same for a receipt from before the change.
            for height in 1..=known.oldest_authenticated_height().unwrap() {
                let proof = chain.proof(height);
                let block = checked
                    .earlier(&known, proof, |at| chain.fetch(at))
                    .unwrap();
                assert_eq!(block.header().hash(), proof.block_header.hash());
            }
        }
    }

    /// The directory is trusted. Its false position names validators whom nobody chose, and nothing in
    /// the file shows that. Only a walk from genesis refuses them.
    #[test]
    fn a_planted_position_is_believed_and_a_walk_from_genesis_is_not_misled() {
        let (honest, proofs) = NativeFinalityFixture::short_npos_voting_upgrade_chain();
        let chain = Chain {
            native: honest,
            proofs,
            fetched: RefCell::default(),
        };
        let (planted, lies) = NativeFinalityFixture::short_npos_four_seven_four_chain();
        assert_eq!(planted.network_id(), chain.native.network_id());
        let (at, tip) = (9, 10);
        let (position, lie) = (&lies[at - 1], &lies[tip - 1]);
        assert!(chain.proofs.iter().all(|proof| {
            let ours = &proof.committee;
            position.committee.iter().all(|one| !ours.contains(one))
        }));
        let directory = tempfile::tempdir().unwrap();
        let checked = chain.open(&directory);
        let walk = |checked: Option<&CheckedBlocks>| {
            let mut verifier = chain.genesis();
            origin::certified_tip(&mut verifier, checked, lie.height(), |height| {
                if height.get() == lie.height() {
                    return Ok(lie.clone());
                }
                chain.fetch(height)
            })
        };
        assert!(walk(None).is_err());
        assert!(walk(Some(&checked)).is_err());
        let empty = tempfile::tempdir().unwrap();
        let theirs = chain.open(&empty);
        origin::certified_tip(
            &mut chain.genesis(),
            Some(&theirs),
            position.height(),
            |height| Ok(lies[usize::try_from(height.get() - 1)?].clone()),
        )
        .unwrap();
        let believed = walk(Some(&theirs)).unwrap();
        assert_eq!(believed.header().hash(), lie.block_header.hash());
        assert!(walk(None).is_err());
    }

    /// Run this alone and with `--nocapture`: it makes 5,000 certified blocks and tells the times.
    /// On 2026-12-31 it used 260 s of processor time on a Mac that left it a tenth of one core, so
    /// it ran for 41 minutes. There a walk over 2,997 blocks took 284 s, one over the next ten
    /// 0.7 s and the same cut again 0.1 s. A receipt from block 100 cost 1,004 blocks and 69 s,
    /// and the second time none and 0.2 s. The 17 positions had 494 KB, the largest 29 KB.
    #[test]
    #[ignore = "it takes minutes"]
    fn a_long_chain_is_walked_once() {
        const TIP: u64 = 5_000;
        let started = Instant::now();
        let (chain, directory) = (Chain::new(TIP, None), tempfile::tempdir().unwrap());
        let mut checked = chain.open(&directory);
        checked.limits.save_every = Duration::from_secs(1);
        eprintln!("{TIP} blocks made in {:?}", started.elapsed());
        let timed = |what: &str, checked: &CheckedBlocks, height| {
            let started = Instant::now();
            let (verifier, read) = chain.command(checked, height).unwrap();
            eprintln!("{what}: {} blocks in {:?}", read.len(), started.elapsed());
            (verifier, read)
        };
        // The first command is stopped on its way. The next one goes on from there.
        let stopped = origin::certified_tip(&mut chain.genesis(), Some(&checked), TIP, |height| {
            ensure!(height.get() <= 2_000, "stopped");
            chain.fetch(height)
        });
        assert!(stopped.is_err());
        let (_, read) = timed("after a walk that was stopped at 2,000", &checked, TIP - 10);
        assert!(read[0] > 2 && read[0] <= 2_001, "it starts at {}", read[0]);
        let (known, read) = timed("ten blocks later", &checked, TIP);
        assert_eq!(read, (TIP - 9..=TIP).collect::<Vec<_>>());
        assert_eq!(timed("the same cut", &checked, TIP).1, Vec::<u64>::new());
        // The answer is that of a command without saved positions.
        let mut fresh = chain.genesis();
        let whole = origin::certified_tip(&mut fresh, None, TIP, |at| {
            Ok(chain.proof(at.get()).clone())
        })
        .unwrap();
        let resumed = known.verify_retained_decision(chain.proof(TIP)).unwrap();
        assert_eq!(whole.header().hash(), resumed.header().hash());
        assert_eq!(whole.core_hash().0, resumed.core_hash().0);
        assert_eq!(whole.result().0, resumed.result().0);
        // An old receipt costs a walk between two positions, and the second time nothing.
        for height in [100, 2_500, 4_100] {
            for again in [false, true] {
                chain.fetched.borrow_mut().clear();
                let started = Instant::now();
                let block = checked.earlier(&known, chain.proof(height), |at| chain.fetch(at));
                assert_eq!(block.unwrap().height(), height);
                let read = chain.fetched.borrow().len();
                eprintln!("block {height}: {read} blocks in {:?}", started.elapsed());
                assert!(read <= if again { 64 } else { 2 << RANGE_BITS });
            }
        }
        let saved = checked.saved().unwrap();
        let bytes = |one: &Saved| {
            std::fs::metadata(checked.path().join(one.name()))
                .unwrap()
                .len()
        };
        let sizes: Vec<u64> = saved.iter().map(bytes).collect();
        eprintln!(
            "{} positions, {} bytes, the largest {}",
            sizes.len(),
            sizes.iter().sum::<u64>(),
            sizes.iter().max().unwrap()
        );
        assert!(saved.len() < 48 + LIMITS.asked);
    }

    #[test]
    fn the_older_the_positions_the_fewer_stay() {
        let walked = |height| Saved {
            height,
            asked: false,
        };
        // Commands every few blocks, for a long time.
        for step in [1, 7, 37] {
            let mut saved: Vec<Saved> = Vec::new();
            for number in 1..12_000 {
                saved.push(walked(2 + number * step));
                let old = surplus(&saved);
                saved.retain(|one| !old.contains(one));
                assert!(saved.len() < 48 + usize::try_from((number * step) >> RANGE_BITS).unwrap());
            }
            assert_eq!(saved[0], walked(2 + step));
            let newest = saved.last().unwrap().height;
            for pair in saved.windows(2) {
                let (distance, age) = (pair[1].height - pair[0].height, newest - pair[0].height);
                assert!(
                    distance <= step || 2 * distance <= age + 2 * step,
                    "{pair:?}"
                );
                assert!(distance < (2 << RANGE_BITS) + step, "{pair:?}");
            }
        }
        // Blocks that somebody asked for do not count.
        let asked = Saved {
            height: 5,
            asked: true,
        };
        assert_eq!(surplus(&[asked]), []);
        assert_eq!(surplus(&[]), []);
        // Of those the one goes that saves the shortest walk, not the oldest one.
        let mut saved = [900, 40, 910]
            .map(|height| Saved {
                asked: true,
                ..walked(height)
            })
            .to_vec();
        saved.extend([walked(300), walked(909)]);
        saved.sort_unstable();
        assert_eq!(saved[least_useful(&saved).unwrap()].height, 910);
        // It counts how far it is to both neighbours.
        let saved = [walked(100), asked, walked(4_000)].map(|one| {
            if one.asked {
                Saved { height: 101, ..one }
            } else {
                one
            }
        });
        let with = |height| {
            let mut saved = saved.to_vec();
            saved.push(Saved { height, ..asked });
            saved.sort_unstable();
            saved[least_useful(&saved).unwrap()].height
        };
        assert_eq!([with(90), with(3_000)], [90, 101]);
        assert_eq!(least_useful(&[walked(2)]), None);
        assert_eq!(Saved::parse(OsStr::new(&asked.name())), Some(asked));
        for name in ["lock", "5.asked", "00000000000000000005.other", "x.walked"] {
            assert_eq!(Saved::parse(OsStr::new(name)), None);
        }
    }
}
