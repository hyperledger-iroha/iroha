//! Bounded, ordered prefix input shared by committee rotation and custody preparation.

use super::read_public_bytes_bounded;
use iroha_core::{
    sumeragi::native_journal::NativeJournalError,
    validator_committee_evidence::CommitteeHistoryPagesV1,
};
use iroha_data_model::sumeragi::finality::{NativeFinalityJournal, NativeFinalityLimits};
use std::{num::NonZeroUsize, path::PathBuf, slice};

#[derive(clap::Args, Default)]
pub(crate) struct HistoryPageArgs {
    /// Repeat in height order for each canonical NativeFinalityJournal preceding the evidence journal.
    #[arg(long, requires = "history_max_bytes")]
    history_page: Vec<PathBuf>,
    /// Total canonical bytes for all history pages and the evidence journal, excluding status.
    #[arg(long, requires = "history_page")]
    history_max_bytes: Option<NonZeroUsize>,
    /// Cumulative block limit from signed genesis, including rotation phases.
    /// Defaults to the per-journal block limit. Does not change that limit.
    #[arg(long, requires = "history_page")]
    history_max_blocks: Option<NonZeroUsize>,
}

impl HistoryPageArgs {
    pub(crate) fn pages(
        &self,
        terminal: &NativeFinalityJournal,
        limits: NativeFinalityLimits,
    ) -> Result<Option<CommitteeHistoryPagesV1<HistoryPageReader<'_>>>, NativeJournalError> {
        let max_bytes = match (self.history_page.is_empty(), self.history_max_bytes) {
            (true, None) if self.history_max_blocks.is_none() => return Ok(None),
            (false, Some(max)) => max.get(),
            _ => {
                return Err(
                    "history pages require an explicit aggregate byte limit and vice versa".into(),
                );
            }
        };
        // Reserve the embedded terminal journal before opening any prefix file.
        // Core independently checks the same aggregate and authenticates every block.
        let terminal_bytes = norito::canonical_frame_len(terminal)
            .map_err(|_| NativeJournalError::from("cannot measure the evidence journal"))?;
        let remaining = max_bytes
            .checked_sub(terminal_bytes)
            .filter(|left| *left >= self.history_page.len())
            .ok_or_else(|| {
                NativeJournalError::from("committee history exceeds aggregate byte limit")
            })?;
        Ok(Some(CommitteeHistoryPagesV1 {
            pages: HistoryPageReader {
                paths: self.history_page.iter(),
                remaining,
                page_limit: limits.journal_bytes,
            },
            max_bytes,
            max_blocks: self
                .history_max_blocks
                .map_or(limits.block_count, NonZeroUsize::get),
        }))
    }
}

pub(crate) struct HistoryPageReader<'a> {
    paths: slice::Iter<'a, PathBuf>,
    remaining: usize,
    page_limit: usize,
}

impl Iterator for HistoryPageReader<'_> {
    type Item = Result<Vec<u8>, NativeJournalError>;

    fn next(&mut self) -> Option<Self::Item> {
        let path = self.paths.next()?;
        // The descriptor's size is checked before allocating a buffer. A changed,
        // oversized or missing page terminates the scan without trying another file.
        let limit = self.remaining.min(self.page_limit);
        match read_public_bytes_bounded(path, limit) {
            Ok(bytes) => {
                self.remaining -= bytes.len();
                Some(Ok(bytes))
            }
            Err(_) => {
                self.paths = [].iter();
                Some(Err("untrusted or oversized committee history page".into()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi::finality::NativeFinalityArtifact;
    use std::{fs, os::unix::fs::PermissionsExt as _};

    fn journal(value: u8) -> NativeFinalityJournal {
        NativeFinalityJournal {
            blocks: vec![NativeFinalityArtifact {
                block_wire: vec![value],
            }],
        }
    }

    #[test]
    fn history_pages_reserve_terminal_bytes_and_bound_each_read_in_order() {
        let dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let paths = vec![root.join("z-first"), root.join("a-second")];
        let first = norito::encode_canonical(&journal(1)).unwrap();
        let second = norito::encode_canonical(&journal(2)).unwrap();
        let terminal = journal(3);
        let total = first.len() + second.len() + norito::encode_canonical(&terminal).unwrap().len();
        let mut limits = NativeFinalityLimits {
            block_bytes: 1,
            journal_bytes: first.len().max(second.len()),
            block_count: 3,
            allocated_bytes: 4096,
        };
        let mut args = HistoryPageArgs::default();
        assert!(args.pages(&terminal, limits).unwrap().is_none());
        args.history_max_bytes = NonZeroUsize::new(total);
        assert!(args.pages(&terminal, limits).is_err());
        args.history_max_blocks = NonZeroUsize::new(100_000);
        args.history_page = paths;
        let mut complete = args.pages(&terminal, limits).unwrap().unwrap();
        assert_eq!(complete.max_bytes, total);
        assert_eq!(complete.max_blocks, 100_000);
        // Each file becomes available just before its turn.
        for (path, bytes) in args.history_page.iter().zip([&first, &second]) {
            fs::write(path, bytes).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(
                complete.pages.next().unwrap().unwrap().as_slice(),
                bytes.as_slice()
            );
        }
        assert!(complete.pages.next().is_none());
        args.history_max_bytes = NonZeroUsize::new(total - 1);
        let mut short = args.pages(&terminal, limits).unwrap().unwrap();
        assert_eq!(short.pages.next().unwrap().unwrap(), first);
        assert!(short.pages.next().unwrap().is_err());
        args.history_max_bytes = NonZeroUsize::new(total);
        limits.journal_bytes = first.len() - 1;
        let mut small = args.pages(&terminal, limits).unwrap().unwrap();
        assert!(small.pages.next().unwrap().is_err());
        assert!(small.pages.next().is_none());
        args.history_max_bytes = None;
        assert!(args.pages(&terminal, limits).is_err());
    }
}
