//! Ordered, first-representative touches of an untracked checkpoint.
//!
//! A transfer touches at most two balance keys per leg and one supply key.
//! Avoid a full tree node of large keys on this path. A bounded sorted prefix
//! promotes once, keeping logarithmic edits for general-purpose transactions.
//! Admitted checkpoints have a separate, prepaid journal.

use std::collections::{BTreeSet, btree_set};

const LINEAR_LIMIT: usize = 4;

pub(super) enum OrdinaryTouches<K> {
    Small(Vec<K>),
    Many(BTreeSet<K>),
}

impl<K> Default for OrdinaryTouches<K> {
    fn default() -> Self {
        Self::Small(Vec::new())
    }
}

impl<K: Ord> OrdinaryTouches<K> {
    pub(super) fn insert(&mut self, key: K) {
        let keys = match self {
            Self::Small(keys) => keys,
            Self::Many(tree) => {
                tree.insert(key);
                return;
            }
        };
        let Err(at) = keys.binary_search(&key) else {
            return;
        };
        if keys.len() < LINEAR_LIMIT {
            if keys.is_empty() {
                // Source, destination, and a distinct fee balance. Keep
                // untouched checkpoints allocation-free.
                keys.reserve_exact(3);
            }
            keys.insert(at, key);
            return;
        }
        // No extra clone of potentially owning keys. A comparison unwind
        // still occurs within the original failed-edit and parent guards.
        let mut tree = BTreeSet::new();
        tree.extend(keys.drain(..));
        tree.insert(key);
        *self = Self::Many(tree);
    }

    pub(super) fn iter(&self) -> Iter<'_, K> {
        match self {
            Self::Small(keys) => Iter::Small(keys.iter()),
            Self::Many(tree) => Iter::Many(tree.iter()),
        }
    }
}

pub(super) enum Iter<'a, K> {
    Small(std::slice::Iter<'a, K>),
    Many(btree_set::Iter<'a, K>),
}

impl<K> Default for Iter<'_, K> {
    fn default() -> Self {
        Self::Small([].iter())
    }
}

impl<'a, K> Iterator for Iter<'a, K> {
    type Item = &'a K;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Small(iter) => iter.next(),
            Self::Many(iter) => iter.next(),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Small(iter) => iter.size_hint(),
            Self::Many(iter) => iter.size_hint(),
        }
    }
}
impl<K> DoubleEndedIterator for Iter<'_, K> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match self {
            Self::Small(iter) => iter.next_back(),
            Self::Many(iter) => iter.next_back(),
        }
    }
}
impl<K> ExactSizeIterator for Iter<'_, K> {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[derive(Debug)]
    struct Tagged(u8, usize);
    impl PartialEq for Tagged {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }
    impl Eq for Tagged {}
    impl PartialOrd for Tagged {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Tagged {
        fn cmp(&self, other: &Self) -> Ordering {
            self.0.cmp(&other.0)
        }
    }

    #[test]
    fn third_distinct_balance_reuses_first_reservation() {
        let mut touches = OrdinaryTouches::default();
        touches.insert(2);
        let OrdinaryTouches::Small(keys) = &touches else {
            panic!("expected a small checkpoint");
        };
        let capacity = keys.capacity();
        assert!(capacity >= 3);
        for key in [1, 2, 3] {
            touches.insert(key);
        }
        let OrdinaryTouches::Small(keys) = &touches else {
            panic!("premature promotion");
        };
        assert_eq!(keys.capacity(), capacity);
        assert_eq!(keys, &[1, 2, 3]);
    }

    #[test]
    fn promotion_preserves_first_representatives_and_two_ended_order() {
        let mut compact = OrdinaryTouches::default();
        let mut reference = BTreeSet::new();
        assert_eq!(Iter::<Tagged>::default().len(), 0);
        for (sequence, key) in [6, 1, 6, 3, 2, 1, 5, 4, 6, 0, 7, 8, 9, 10, 0]
            .into_iter()
            .enumerate()
        {
            compact.insert(Tagged(key, sequence));
            reference.insert(Tagged(key, sequence));
            assert_eq!(
                matches!(compact, OrdinaryTouches::Small(_)),
                reference.len() <= LINEAR_LIMIT
            );
            let mut actual = compact.iter();
            let mut expected = reference.iter();
            while expected.len() != 0 {
                assert_eq!(actual.len(), expected.len());
                assert_eq!(actual.next().map(|k| k.1), expected.next().map(|k| k.1));
                assert_eq!(
                    actual.next_back().map(|k| k.1),
                    expected.next_back().map(|k| k.1)
                );
            }
            assert_eq!(actual.len(), 0);
            assert!(actual.next().is_none());
        }
    }
}
