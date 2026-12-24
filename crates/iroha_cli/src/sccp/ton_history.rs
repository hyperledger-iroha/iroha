//! Resumable search of a TON account's history for the effect of one original transaction.
//!
//! The history is a chain linked by hash, newest transaction first, and the liteserver that
//! serves it is not trusted. A pass reads from the newest transaction down to where the last
//! finished pass started, or to a time before the original could have had an effect. Later
//! observations therefore read only what is new. The position lives in the journal step as a
//! hint. A server may lag, lie or keep less than others, so the search starts over only after
//! several servers' answers in a row contradicted the position or did not know it.

use eyre::Result;
use iroha_sccp::ton_watch::{CertificatePageError, Cursor, HistoryPage};
use iroha_sccp_rpc::ton::LiteClientError;
use iroha_sccp_wallet::journal::SccpJournalStep;

/// Answers in a row that deny the retained position before the search starts over.
const DENIALS: u8 = 3;

/// What to search.
pub(super) struct Range {
    /// The account.
    pub(super) account: [u8; 32],
    /// Its newest transaction, as a liteserver reports it.
    pub(super) head: Cursor,
    /// Logical time of its last transaction in a proven state, or 0. A `head` before it is of a
    /// server that lags behind that state, and would hide an effect that the state includes.
    pub(super) proven_lt: u64,
    /// Block time (seconds) before which the original could not have an effect.
    pub(super) start_s: u32,
}

/// The server's newest transaction is older than one that is already known.
#[derive(Debug, thiserror::Error)]
#[error(
    "the liteserver's history of the account ends before a transaction that is already known; \
     run the same command again to ask the next liteserver"
)]
struct Behind;

/// A transaction of the searched account.
#[derive(Clone, Copy, norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Position {
    lt: u64,
    hash: [u8; 32],
}

impl From<Cursor> for Position {
    fn from(Cursor { lt, hash }: Cursor) -> Self {
        Self { lt, hash }
    }
}

impl From<Position> for Cursor {
    fn from(Position { lt, hash }: Position) -> Self {
        Self { lt, hash }
    }
}

/// An unfinished pass.
#[derive(Clone, Copy, norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Pass {
    /// Transaction the pass started from.
    top: Position,
    /// Newest transaction it has not read.
    next: Position,
}

#[derive(Clone, Copy, norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Progress {
    account: [u8; 32],
    /// Where the last finished pass started. Everything older has been read.
    read: Option<Position>,
    open: Option<Pass>,
    /// Consecutive answers that denied this position.
    denials: u8,
}

impl Progress {
    const fn new(account: [u8; 32]) -> Self {
        Self {
            account,
            read: None,
            open: None,
            denials: 0,
        }
    }

    /// Record that an answer denied this position. Returns the error, or an empty position when
    /// it was the last of [`DENIALS`] in a row.
    fn denied(mut self, step: &SccpJournalStep, error: eyre::Report) -> Result<Self> {
        self.denials = self.denials.saturating_add(1);
        let given_up = self.denials >= DENIALS;
        if given_up {
            self = Self::new(self.account);
        }
        step.save_discovery(&self)?;
        if given_up { Ok(self) } else { Err(error) }
    }

    /// Whether the account can have `head` as its newest transaction after this progress.
    fn precedes(&self, head: Cursor) -> bool {
        [self.read, self.open.map(|pass| pass.top)]
            .into_iter()
            .flatten()
            .all(|known| known.lt < head.lt || Cursor::from(known) == head)
    }
}

/// Search the history of `range`. `page` reads the transactions from a cursor down to an
/// optional known one, and returns `None` once it has found the effect.
///
/// Returns whether the effect was found. `false` means that the complete history of the range
/// has no such effect.
///
/// # Errors
/// An unfinished search is an error, never an absence. It resumes from the retained position.
pub(super) fn search(
    step: &SccpJournalStep,
    range: &Range,
    mut page: impl FnMut(Cursor, Option<Cursor>) -> Result<Option<HistoryPage>>,
) -> Result<bool> {
    let head = range.head;
    if head.lt < range.proven_lt {
        return Err(Behind.into());
    }
    let mut progress = step
        .discovery::<Progress>()?
        .filter(|progress| progress.account == range.account)
        .unwrap_or_else(|| Progress::new(range.account));
    if !progress.precedes(head) {
        progress = progress.denied(step, Behind.into())?;
    }
    while progress.read.map(Cursor::from) != Some(head) {
        let pass = progress.open.unwrap_or_else(|| Pass {
            top: head.into(),
            next: head.into(),
        });
        let read = match page(pass.next.into(), progress.read.map(Cursor::from)) {
            Ok(Some(read)) => read,
            Ok(None) => return Ok(true),
            Err(error) if denies_history(&error) => {
                progress = progress.denied(step, error)?;
                continue;
            }
            Err(error) => return Err(error),
        };
        match read.next.filter(|_| read.oldest_s >= range.start_s) {
            Some(next) => {
                progress.open = Some(Pass {
                    top: pass.top,
                    next: next.into(),
                });
            }
            None => {
                progress.read = Some(pass.top);
                progress.open = None;
            }
        }
        progress.denials = 0;
        step.save_discovery(&progress)?;
    }
    if progress.denials > 0 {
        progress.denials = 0;
        step.save_discovery(&progress)?;
    }
    Ok(false)
}

/// Whether the data of an answer contradicts what is known of the history.
pub(super) fn is_contradiction(error: &eyre::Report) -> bool {
    error.is::<CertificatePageError>() || error.is::<Behind>()
}

/// Whether an answer contradicts the retained position, or its server does not have it.
/// A lost connection or a server that gave up says nothing about the history.
fn denies_history(error: &eyre::Report) -> bool {
    is_contradiction(error)
        || error
            .downcast_ref::<LiteClientError>()
            .is_some_and(LiteClientError::denies_data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eyre::eyre;

    const ACCOUNT: [u8; 32] = [7; 32];
    /// The original could not have an effect before this time.
    const START_S: u32 = 1_000;

    fn at(lt: u64) -> Cursor {
        Cursor {
            lt,
            hash: [u8::try_from(lt).unwrap(); 32],
        }
    }

    const fn range(head: Cursor) -> Range {
        Range {
            account: ACCOUNT,
            head,
            proven_lt: 0,
            start_s: START_S,
        }
    }

    /// Pages of ten logical times, one second each, linked down to the first transaction.
    /// Records the logical times that were asked for.
    fn history<'a>(
        asked: &'a mut Vec<u64>,
        effect: Option<u64>,
    ) -> impl FnMut(Cursor, Option<Cursor>) -> Result<Option<HistoryPage>> + 'a {
        move |cursor, known| {
            asked.push(cursor.lt);
            assert!(known.is_none_or(|known| known.lt < cursor.lt));
            let end = cursor.lt.saturating_sub(10);
            if effect.is_some_and(|lt| lt <= cursor.lt && lt > end) {
                return Ok(None);
            }
            Ok(Some(HistoryPage {
                next: (end > known.map_or(0, |known| known.lt)).then(|| at(end)),
                oldest_s: START_S - 100 + u32::try_from(end).unwrap(),
            }))
        }
    }

    #[test]
    fn a_finished_search_reads_only_newer_transactions_the_next_time() {
        let (_dir, step) = crate::sccp::flows::test_step("ton-history-");
        let mut asked = Vec::new();
        // The page that ends before the start is the last one of the pass.
        assert!(!search(&step, &range(at(130)), history(&mut asked, None)).unwrap());
        assert_eq!(asked, [130, 120, 110, 100]);
        asked.clear();
        assert!(!search(&step, &range(at(130)), history(&mut asked, None)).unwrap());
        assert!(asked.is_empty(), "nothing is new");
        // The effect arrives after the first complete search.
        assert!(search(&step, &range(at(155)), history(&mut asked, Some(133))).unwrap());
        assert_eq!(asked, [155, 145, 135]);
        // Finding it again, for a proof that was not available before, starts at the new head.
        asked.clear();
        assert!(search(&step, &range(at(160)), history(&mut asked, Some(133))).unwrap());
        assert_eq!(asked.last(), Some(&135));
    }

    #[test]
    fn an_interrupted_pass_resumes_and_then_reads_the_transactions_above_it() {
        let (_dir, step) = crate::sccp::flows::test_step("ton-history-");
        let mut asked = Vec::new();
        let mut left = 2;
        let mut read = history(&mut asked, None);
        let error = search(&step, &range(at(150)), |cursor, known| {
            if left == 0 {
                return Err(eyre!("the deadline expired"));
            }
            left -= 1;
            read(cursor, known)
        });
        drop(read);
        assert!(error.is_err(), "an unfinished search is not an absence");
        assert_eq!(asked, [150, 140]);
        asked.clear();
        assert!(!search(&step, &range(at(170)), history(&mut asked, None)).unwrap());
        assert_eq!(asked, [130, 120, 110, 100, 170, 160]);
    }

    /// The position that [`a_known_position`] retains.
    fn retained(step: &SccpJournalStep) -> Option<Cursor> {
        let progress = step.discovery::<Progress>().unwrap().unwrap();
        progress.read.map(Cursor::from)
    }

    fn a_known_position(step: &SccpJournalStep) {
        step.save_discovery(&Progress {
            read: Some(at(200).into()),
            ..Progress::new(ACCOUNT)
        })
        .unwrap();
    }

    fn lite_server_error(code: i32) -> eyre::Report {
        LiteClientError::LiteServer {
            server: "s".to_owned(),
            error: iroha_sccp_rpc::ton::LiteServerError {
                code,
                message: String::new(),
            },
        }
        .into()
    }

    #[test]
    fn a_history_that_ends_earlier_keeps_the_position_until_the_third_time() {
        let (_dir, step) = crate::sccp::flows::test_step("ton-history-");
        // The account's newest transaction is older than the retained one, or is another one
        // of the same time.
        let fork = Cursor {
            hash: [9; 32],
            ..at(200)
        };
        for head in [at(110), fork] {
            a_known_position(&step);
            for _ in 1..DENIALS {
                let error = search(&step, &range(head), |_, _| unreachable!()).unwrap_err();
                assert!(is_contradiction(&error), "a lagging history is no absence");
                assert_eq!(retained(&step), Some(at(200)));
            }
            let mut asked = Vec::new();
            assert!(!search(&step, &range(head), history(&mut asked, None)).unwrap());
            assert_eq!(asked.first(), Some(&head.lt));
            assert_eq!(asked.last(), Some(&100));
        }
    }

    #[test]
    fn denials_in_a_row_drop_the_position_and_lost_queries_do_not() {
        let (_dir, step) = crate::sccp::flows::test_step("ton-history-");
        a_known_position(&step);
        let fail = |error: eyre::Report| {
            let mut error = Some(error);
            let result = search(&step, &range(at(210)), |_, _| {
                Err(error.take().unwrap_or_else(|| eyre!("the second pass")))
            });
            assert!(result.is_err());
            retained(&step)
        };
        // Newer transactions do not link to the position, or no server has them. Between those,
        // a lost connection, a timeout and a cancelled query say nothing.
        for error in [
            CertificatePageError::InvalidPage.into(),
            lite_server_error(651),
        ] {
            assert_eq!(fail(error), Some(at(200)));
            for other in [
                eyre!("lost"),
                lite_server_error(652),
                lite_server_error(653),
            ] {
                assert_eq!(fail(other), Some(at(200)));
            }
        }
        assert_eq!(fail(lite_server_error(-400)), None, "the third denial");

        // An answer that fits in between starts the count again.
        a_known_position(&step);
        for _ in 0..2 {
            for _ in 1..DENIALS {
                let denied = search(&step, &range(at(200 + 5)), |_, _| {
                    Err(lite_server_error(651))
                });
                assert!(denied.is_err());
            }
            assert!(!search(&step, &range(at(200)), |_, _| unreachable!()).unwrap());
            assert_eq!(retained(&step), Some(at(200)));
        }
    }

    #[test]
    fn an_absence_needs_a_history_that_reaches_the_proven_state() {
        let (_dir, step) = crate::sccp::flows::test_step("ton-history-");
        let mut asked = Vec::new();
        let proven = |head| Range {
            proven_lt: 125,
            ..range(head)
        };
        // The effect at 123 is in the proven state, but not in this server's history.
        let error = search(&step, &proven(at(120)), history(&mut asked, Some(123))).unwrap_err();
        assert!(error.is::<Behind>());
        assert!(asked.is_empty());
        assert!(search(&step, &proven(at(125)), history(&mut asked, Some(123))).unwrap());
        assert!(!search(&step, &proven(at(125)), history(&mut asked, None)).unwrap());
    }

    #[test]
    fn a_position_of_another_account_is_not_used() {
        let (_dir, step) = crate::sccp::flows::test_step("ton-history-");
        a_known_position(&step);
        let mut asked = Vec::new();
        let other = Range {
            account: [8; 32],
            ..range(at(110))
        };
        assert!(!search(&step, &other, history(&mut asked, None)).unwrap());
        assert_eq!(asked, [110, 100]);
    }
}
