//! A startup owner retains its lock, its tip authentication and every original recovery allocation.

use super::{read::ReadRecord, read::RecordPoll, *};
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt, sumeragi::lanes::record::LaneRecord,
};

/// Exclusive initialization in progress; no not-ready store or unvalidated tip is exposed.
///
/// Opening authenticates only the durable tip frame. Every lower frame carries its own `CommitQC`
/// and availability evidence, and the read that first uses it authenticates it, so opening a
/// store costs one frame instead of its whole history. A lane with archived history also joins
/// that history to its cut tip first, see [`ArchivedPrefix`].
pub struct LaneStoreOpen {
    pub(super) store: FileLaneBlockStore,
    target: u64,
    archived: Option<ArchivedPrefix>,
    pub(super) tip_authenticated: bool,
}
impl LaneStoreOpen {
    pub(super) fn new(store: FileLaneBlockStore, target: u64) -> Self {
        Self {
            archived: store
                .lane_cut_tip()
                .map(|cut| ArchivedPrefix::new(cut, target)),
            store,
            target,
            tip_authenticated: target == 0,
        }
    }
    /// Complete recovery, returning this exact owner on every refusal or error.
    /// A caller may retry `WouldBlock` after resources/authority become available; semantic or I/O
    /// failures remain errors. No retry spins or alternate proof/source replacement occur here.
    ///
    /// # Errors
    /// Full certificate/availability validation of the tip, an archived frame that does not
    /// join the lane cut tip, original-pool resource refusal or durability.
    #[allow(
        clippy::result_large_err,
        reason = "return original startup ownership without allocating"
    )]
    pub fn complete(mut self) -> Result<FileLaneBlockStore, (Self, Attempt<io::Error>)> {
        let budget = self.store.budget.clone();
        // Borrow the original startup owner through cleanup; the scope returns only the
        // small attempt result before this function moves the complete owner once.
        let outcome = FileLaneBlockStore::with_original_refunds(&budget, || {
            self.progress()?;
            *self.store.state.lock() = StoreState {
                read: None,
                write: None,
            };
            *self.store.tip.lock() = self.target;
            Ok(())
        });
        match outcome {
            Ok(()) => Ok(self.store),
            Err(error) => Err((self, error)),
        }
    }
    fn progress(&mut self) -> Result<(), Attempt<io::Error>> {
        self.store.revalidate_custody()?;
        while let Some(archived) = self.archived.as_mut() {
            if archived.step(&self.store)? {
                self.archived = None;
            }
        }
        if !self.tip_authenticated {
            let mut state = self.store.state.lock();
            let prepared = self.store.read_prepared(
                &mut state,
                self.target,
                &super::ReadInterest::Historical,
            )?;
            match LaneFrameFormat::at(self.store.lane_cut_tip(), self.target) {
                LaneFrameFormat::Original => self.store.sync_original(self.target)?,
                LaneFrameFormat::Current => {
                    let bytes = prepared.prepare(&self.store.budget).map_err(record_error)?;
                    // Synchronizes the tip frame and its directory entry. Each lower frame finished
                    // its own synchronized publication before its successor could be appended.
                    self.store.publish_frame(self.target, bytes)?;
                }
            }
            state.read = None;
            self.tip_authenticated = true;
        }
        self.store.revalidate_custody()?;
        Ok(())
    }
}

/// The archived frames still to be joined at this start, from the lane cut tip down to block 1.
///
/// The cut tip comes from the authenticated archive and its frame must carry a certificate of
/// the original committee. Every lower frame must be exactly the parent its successor names,
/// so the whole prefix is the history that certificate signed. The committee signatures and
/// row signatures of the lower frames are checked by the read that uses them.
struct ArchivedPrefix {
    cut: LaneCutTip,
    /// The block to read next. Above the cut tip only its height is meaningful.
    expected: LaneCutTip,
    read: Option<ReadRecord>,
}

impl ArchivedPrefix {
    fn new(cut: LaneCutTip, target: u64) -> Self {
        // The first current block must continue the cut tip. When it is the durable tip,
        // the ordinary tip authentication makes the same check.
        let successor = cut
            .height
            .checked_add(1)
            .filter(|successor| *successor < target);
        Self {
            cut,
            expected: LaneCutTip {
                height: successor.unwrap_or(cut.height),
                ..cut
            },
            read: None,
        }
    }

    /// Check one frame and select its parent. True once block 1 is joined.
    fn step(&mut self, store: &FileLaneBlockStore) -> Result<bool, Attempt<io::Error>> {
        let height = self.expected.height;
        let located = |error: Attempt<io::Error>| {
            error.map_rejection(|error| {
                io::Error::new(error.kind(), format!("lane block {height}: {error}"))
            })
        };
        if self.read.is_none() {
            self.read = Some(
                ReadRecord::open_in(
                    store.retain_read_custody()?,
                    &frame_name(height),
                    store.budget.clone(),
                )
                .map_err(|error| located(error.into()))?
                .with_format(LaneFrameFormat::at(Some(self.cut), height)),
            );
        }
        let read = self.read.as_mut().expect("retained archived frame");
        let record = match read.poll(&store.budget) {
            Ok(RecordPoll::Ready(record)) => record,
            Ok(RecordPoll::Pending(error)) => {
                return Err(crate::sumeragi::storage_attempt::byte(error));
            }
            Ok(RecordPoll::Absent) => {
                return Err(located(invalid("the frame disappeared").into()));
            }
            Err(error) => return Err(located(error.into_attempt())),
        };
        self.read = None;
        self.expected = if height > self.cut.height {
            certified_source(
                &*store.schedule,
                &*store.crypto,
                height,
                record.header(),
                record.commit_qc(),
            )
            .map_err(located)?;
            self.cut
        } else {
            self.check(store, &record).map_err(located)?;
            if height == 1 {
                return Ok(true);
            }
            LaneCutTip {
                height: height - 1,
                block_hash: record.header().parent_hash,
                result: record.header().parent_result,
            }
        };
        Ok(false)
    }

    fn check(
        &self,
        store: &FileLaneBlockStore,
        record: &LaneRecord,
    ) -> Result<(), Attempt<io::Error>> {
        let LaneCutTip {
            height,
            block_hash,
            result,
        } = self.expected;
        let source = resolve_source(&*store.schedule, store.instance, height, block_hash)?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "authenticated historical lane authority is not available",
                )
            })?;
        record
            .check_context(&source, &*store.crypto)
            .and_then(|()| record.check_content(&*store.crypto))
            .map_err(record_error)?;
        // SPEC: §13.4 HC1106 — every archived frame is the parent its successor names.
        if record.commit_qc().result != result
            && !cfg!(all(test, sumeragi_core_mutation = "HC1106"))
        {
            return Err(invalid("the certified result differs from its successor's parent").into());
        }
        if height == self.cut.height {
            certified_source(
                &*store.schedule,
                &*store.crypto,
                height,
                record.header(),
                record.commit_qc(),
            )?;
        }
        Ok(())
    }
}
