#[derive(Debug)]
struct PageEntry<K, T> {
    key: K,
    seq: usize,
    item: T,
}
impl<K: Ord, T> PartialEq for PageEntry<K, T> {
    fn eq(&self, other: &Self) -> bool {
        self.seq == other.seq && self.key == other.key
    }
}
impl<K: Ord, T> Eq for PageEntry<K, T> {}
impl<K: Ord, T> PartialOrd for PageEntry<K, T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<K: Ord, T> Ord for PageEntry<K, T> {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.key.cmp(&other.key) {
            Ordering::Equal => self.seq.cmp(&other.seq),
            ord => ord,
        }
    }
}
fn collect_bounded_ranked_page<K, T, I>(
    iter: I,
    offset: usize,
    limit: usize,
    capacity: usize,
) -> (Vec<T>, usize)
where
    I: IntoIterator<Item = (K, T)>,
    K: Ord,
{
    debug_assert_eq!(offset.saturating_add(limit), capacity);
    let mut iter = iter.into_iter();
    if limit == 0 {
        return (Vec::new(), iter.fold(0usize, |n, _| n.saturating_add(1)));
    }
    let mut entries: Vec<_> = iter
        .by_ref()
        .take(capacity)
        .enumerate()
        .map(|(seq, (key, item))| PageEntry { key, seq, item })
        .collect();
    let mut matched = entries.len();
    if matched == capacity {
        let mut heap = BinaryHeap::from(entries);
        for (key, item) in iter {
            // The root is the worst retained rank. An equal key from later
            // in the stream also loses the insertion-order tiebreak.
            if let Some(mut worst) = heap.peek_mut()
                && key < worst.key
            {
                *worst = PageEntry {
                    key,
                    seq: matched,
                    item,
                };
            }
            matched = matched.saturating_add(1);
        }
        entries = heap.into_vec();
    }
    if offset >= entries.len() {
        return (Vec::new(), matched);
    }
    if offset > 0 {
        // Partition off the skipped ranks in linear time. Only the returned
        // suffix needs ordering, and seq makes each rank unique.
        entries.select_nth_unstable(offset);
    }
    entries[offset..].sort_unstable();
    let page = entries.drain(offset..).map(|entry| entry.item).collect();
    (page, matched)
}

#[cfg(test)]
mod ranked_page_tests {
    use super::collect_bounded_ranked_page;
    use std::{cell::Cell, cmp::Ordering};

    #[test]
    fn ranked_page_matches_stable_sort_across_offsets_and_ties() {
        // Exhaust every ternary key stream up to length six. The item is the
        // source position, so even a swap of two equal keys is observable.
        for len in 0..=6 {
            for mut pattern in 0..3usize.pow(len) {
                let rows: Vec<_> = (0..len)
                    .map(|index| {
                        let key = pattern % 3;
                        pattern /= 3;
                        (key, index)
                    })
                    .collect();
                let mut sorted = rows.clone();
                sorted.sort_by_key(|&(key, _)| key);
                for offset in 0..=rows.len() + 1 {
                    for limit in [0, 1, 2, rows.len(), usize::MAX] {
                        let (page, total) = collect_bounded_ranked_page(
                            rows.iter().copied(),
                            offset,
                            limit,
                            offset.saturating_add(limit),
                        );
                        let expected: Vec<_> = sorted
                            .iter()
                            .skip(offset)
                            .take(limit)
                            .map(|&(_, index)| index)
                            .collect();
                        assert_eq!((page, total), (expected, rows.len()));
                    }
                }
            }
        }
    }

    #[test]
    fn ranked_page_rejects_later_rows_with_one_comparison_each() {
        #[derive(Eq, PartialEq)]
        struct Key<'a>(usize, &'a Cell<usize>);
        impl Ord for Key<'_> {
            fn cmp(&self, other: &Self) -> Ordering {
                self.1.set(self.1.get() + 1);
                self.0.cmp(&other.0)
            }
        }
        impl PartialOrd for Key<'_> {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        let comparisons = |len| {
            let count = Cell::new(0);
            let rows = (0..len).map(|i| (Key(i, &count), i));
            let (page, matched) = collect_bounded_ranked_page(rows, 112, 16, 128);
            assert_eq!(page, (112..128).collect::<Vec<_>>());
            assert_eq!(matched, len);
            count.get()
        };
        assert_eq!(comparisons(4096) - comparisons(128), 4096 - 128);
    }
}
