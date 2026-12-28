//! Module for cursor-based pagination functionality.
use iroha_data_model::{
    prelude::SelectorTuple,
    query::{
        QueryOutputBatchBox, QueryOutputBatchBoxTuple,
        dsl::{HasProjection, SelectorMarker},
        error::QueryExecutionFail,
    },
};
use std::{fmt::Debug, num::NonZeroU64};
trait BatchedTrait {
    fn next_batch(
        &mut self,
        cursor: u64,
    ) -> Result<(QueryOutputBatchBoxTuple, Option<NonZeroU64>), QueryExecutionFail>;
    fn remaining(&self) -> Option<u64>;
}
struct BatchedInner<I>
where
    I: ExactSizeIterator + Send + Sync,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync,
{
    iter: I,
    batch_size: NonZeroU64,
    cursor: Option<u64>,
    report_remaining: bool,
}
impl<I> BatchedTrait for BatchedInner<I>
where
    I: ExactSizeIterator + Send + Sync,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    fn next_batch(
        &mut self,
        cursor: u64,
    ) -> Result<(QueryOutputBatchBoxTuple, Option<NonZeroU64>), QueryExecutionFail> {
        let Some(server_cursor) = self.cursor else {
            // the server is done with the iterator
            return Err(QueryExecutionFail::CursorDone);
        };
        if cursor != server_cursor {
            // the cursor doesn't match
            return Err(QueryExecutionFail::CursorMismatch);
        }
        // Both count modes own exact-size iterators. Reserve the page and
        // column before consuming any rows so allocation refusal is retryable.
        let limit = usize::try_from(self.batch_size.get()).unwrap_or(usize::MAX);
        let mut batch = Vec::new();
        crate::execution_attempt::query_reservation(
            batch.try_reserve_exact(limit.min(self.iter.len())),
        )?;
        let mut columns = Vec::new();
        crate::execution_attempt::query_reservation(columns.try_reserve_exact(1))?;
        batch.extend(self.iter.by_ref().take(limit));

        // Once rows have been consumed, a cursor that cannot advance must
        // become terminal. A last page needs no representable successor.
        self.cursor = None;
        let next = if self.iter.len() == 0 {
            None
        } else {
            let count = u64::try_from(batch.len()).map_err(|_| QueryExecutionFail::CursorDone)?;
            let position = cursor
                .checked_add(count)
                .filter(|&position| position > cursor)
                .and_then(NonZeroU64::new)
                .ok_or(QueryExecutionFail::CursorDone)?;
            Some(position)
        };
        columns.push(QueryOutputBatchBox::from(batch));
        let page = QueryOutputBatchBoxTuple::new(columns)
            .map_err(|error| QueryExecutionFail::Conversion(error.to_string()))?;
        self.cursor = next.map(NonZeroU64::get);
        Ok((page, next))
    }
    fn remaining(&self) -> Option<u64> {
        self.report_remaining.then(|| self.iter.len() as u64)
    }
}
/// A query output iterator that combines batching and type erasure.
///
/// Selectors have a single data-free layout and never project, so every batch is one column of
/// whole items.
pub struct ErasedQueryIterator {
    inner: Box<dyn BatchedTrait + Send + Sync>,
}
impl Debug for ErasedQueryIterator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryBatchedErasedIterator").finish()
    }
}
impl ErasedQueryIterator {
    /// Creates a new erased query iterator. Boxes the inner iterator to erase its type.
    ///
    /// The selector only binds the item type: it has a single data-free layout and never projects.
    pub fn new<I>(iter: I, selector: SelectorTuple<I::Item>, batch_size: NonZeroU64) -> Self
    where
        I: ExactSizeIterator + Send + Sync + 'static,
        I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
        QueryOutputBatchBox: From<Vec<I::Item>>,
    {
        Self::new_with_cursor(iter, selector, batch_size, 0)
    }
    /// Creates a new erased query iterator with a custom initial cursor value.
    pub(crate) fn new_with_cursor<I>(
        iter: I,
        _selector: SelectorTuple<I::Item>,
        batch_size: NonZeroU64,
        initial_cursor: u64,
    ) -> Self
    where
        I: ExactSizeIterator + Send + Sync + 'static,
        I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
        QueryOutputBatchBox: From<Vec<I::Item>>,
    {
        Self {
            inner: Box::new(BatchedInner {
                iter,
                batch_size,
                cursor: Some(initial_cursor),
                report_remaining: true,
            }),
        }
    }
    /// A bounded query retains an exact-size tail but does not expose a
    /// remaining count. Advancing it never needs to read the next page.
    pub(crate) fn new_bounded_with_cursor<I>(
        iter: I,
        _selector: SelectorTuple<I::Item>,
        batch_size: NonZeroU64,
        initial_cursor: u64,
    ) -> Self
    where
        I: ExactSizeIterator + Send + Sync + 'static,
        I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
        QueryOutputBatchBox: From<Vec<I::Item>>,
    {
        Self {
            inner: Box::new(BatchedInner {
                iter,
                report_remaining: false,
                batch_size,
                cursor: Some(initial_cursor),
            }),
        }
    }
    /// Gets the next batch of results.
    ///
    /// Checks if the cursor matches the server's cursor.
    ///
    /// Returns the batch and the next cursor if the query iterator is not drained.
    ///
    /// # Errors
    ///
    /// - The cursor doesn't match the server's cursor.
    /// - The cursor is exhausted or cannot advance.
    /// - Page allocation failed. The caller can retry with the same cursor.
    pub fn next_batch(
        &mut self,
        cursor: u64,
    ) -> Result<(QueryOutputBatchBoxTuple, Option<NonZeroU64>), QueryExecutionFail> {
        self.inner.next_batch(cursor)
    }
    /// Returns the number of remaining elements in the iterator.
    ///
    /// You should not rely on the reported amount being correct for safety, same as [`ExactSizeIterator::len`].
    pub fn remaining(&self) -> Option<u64> {
        self.inner.remaining()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_model_base::domain::DomainId;
    use iroha_primitives::nonzero;
    #[test]
    fn empty_selector_projects_full_items() {
        let d1: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
        let d2: DomainId = DomainId::try_new("underland", "universal").unwrap();
        let items = vec![d1.clone(), d2.clone()];
        let mut it = ErasedQueryIterator::new(
            items.clone().into_iter(),
            SelectorTuple::<DomainId>::default(),
            nonzero!(10_u64),
        );
        let (batch_tuple, next) = it.next_batch(0).expect("batch");
        assert!(next.is_none(), "one batch only");
        assert_eq!(
            batch_tuple.column_count(),
            1,
            "single tuple element for full projection"
        );
        match batch_tuple.columns().first().expect("one projected column") {
            QueryOutputBatchBox::DomainId(v) => {
                assert_eq!(v.len(), 2);
                assert_eq!(v[0], d1);
                assert_eq!(v[1], d2);
            }
            other => panic!("unexpected batch variant: {other:?}"),
        }
    }
    #[test]
    fn cursor_mismatch_and_done_paths() {
        let d1: DomainId = DomainId::try_new("alpha", "universal").unwrap();
        let d2: DomainId = DomainId::try_new("beta", "universal").unwrap();
        let d3: DomainId = DomainId::try_new("gamma", "universal").unwrap();
        let items = vec![d1, d2, d3];
        let mut it = ErasedQueryIterator::new(
            items.into_iter(),
            SelectorTuple::<DomainId>::default(),
            nonzero!(2_u64),
        );
        assert_eq!(it.remaining(), Some(3));
        // First batch with correct cursor
        let (b1, next) = it.next_batch(0).expect("first batch");
        assert_eq!(b1.len(), 2);
        let cur = next.expect("next cursor").get();
        // Mismatch
        let err = it.next_batch(1).unwrap_err();
        assert!(matches!(err, QueryExecutionFail::CursorMismatch));
        // Second batch with correct cursor
        let (b2, next2) = it.next_batch(cur).expect("second batch");
        assert_eq!(b2.len(), 1);
        assert!(next2.is_none(), "drained");
        assert_eq!(it.remaining(), Some(0));
        // Done path
        let err = it.next_batch(cur).unwrap_err();
        assert!(matches!(err, QueryExecutionFail::CursorDone));
    }

    #[test]
    fn bounded_cursor_never_probes_the_next_page_or_reports_a_count() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&reads);
        let domain = DomainId::try_new("alpha", "universal").unwrap();
        let rows = (0..3).map(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            domain.clone()
        });
        let mut it = ErasedQueryIterator::new_bounded_with_cursor(
            rows,
            SelectorTuple::default(),
            nonzero!(2_u64),
            7,
        );
        assert_eq!(it.remaining(), None);
        assert_eq!(
            it.next_batch(6).unwrap_err(),
            QueryExecutionFail::CursorMismatch
        );
        assert_eq!(reads.load(Ordering::Relaxed), 0);
        let (page, next) = it.next_batch(7).unwrap();
        assert_eq!(page.len(), 2);
        assert_eq!(next, NonZeroU64::new(9));
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        assert_eq!(it.remaining(), None);
        let (last, next) = it.next_batch(9).unwrap();
        assert_eq!(last.len(), 1);
        assert_eq!(next, None);
        assert_eq!(reads.load(Ordering::Relaxed), 3);
        assert_eq!(it.remaining(), None);
    }

    #[test]
    fn cursor_overflow_is_terminal_but_a_final_page_at_max_is_valid() {
        let domain = DomainId::try_new("alpha", "universal").unwrap();
        let mut it = ErasedQueryIterator::new_with_cursor(
            vec![domain.clone(); 2].into_iter(),
            SelectorTuple::default(),
            nonzero!(1_u64),
            u64::MAX,
        );
        for _ in 0..2 {
            assert_eq!(
                it.next_batch(u64::MAX).unwrap_err(),
                QueryExecutionFail::CursorDone
            );
        }
        let mut it = ErasedQueryIterator::new_with_cursor(
            vec![domain].into_iter(),
            SelectorTuple::default(),
            nonzero!(1_u64),
            u64::MAX,
        );
        let (page, next) = it.next_batch(u64::MAX).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(next, None);
    }

    #[test]
    fn cursor_reservation_failure_preserves_position_and_rows() {
        let rows = (0..usize::MAX).map(|_| -> DomainId { panic!("read before reservation") });
        let mut it = ErasedQueryIterator::new(rows, SelectorTuple::default(), NonZeroU64::MAX);
        for _ in 0..2 {
            assert_eq!(
                it.next_batch(0).unwrap_err(),
                QueryExecutionFail::CapacityLimit
            );
            assert_eq!(it.remaining(), Some(usize::MAX as u64));
        }
    }
}
