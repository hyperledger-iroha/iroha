//! Transaction-local snapshots of rarely changed block configuration.

use std::ops::{Deref, DerefMut};

/// A transaction reads the block's configuration in place until its first edit.
///
/// Mutating through the dereference creates one private copy. Dropping the
/// transaction discards the copy. Only the owning State apply path can publish
/// changes, subject to the field's existing lifecycle rules.
pub struct TransactionConfig<'block, T> {
    original: &'block mut T,
    staged: Option<Box<T>>,
}

impl<'block, T> TransactionConfig<'block, T> {
    pub(super) fn new(original: &'block mut T) -> Self {
        Self {
            original,
            staged: None,
        }
    }

    /// Install a fully prepared replacement without cloning the old catalog
    /// or allocating during publication.
    pub(super) fn stage(&mut self, replacement: Box<T>) {
        self.staged = Some(replacement);
    }

    pub(super) fn apply(self) {
        if let Some(staged) = self.staged {
            *self.original = *staged;
        }
    }
}

impl<T> Deref for TransactionConfig<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.staged.as_deref().unwrap_or(self.original)
    }
}

impl<T: Clone> DerefMut for TransactionConfig<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.staged
            .get_or_insert_with(|| Box::new(self.original.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_replacement_and_read_only_apply_do_not_require_a_clone() {
        struct Value(u64);
        let mut parent = Value(1);
        TransactionConfig::new(&mut parent).apply();
        assert_eq!(parent.0, 1);

        let mut child = TransactionConfig::new(&mut parent);
        child.stage(Box::new(Value(2)));
        assert_eq!(child.0, 2);
        drop(child);
        assert_eq!(parent.0, 1);

        let mut child = TransactionConfig::new(&mut parent);
        child.stage(Box::new(Value(3)));
        child.apply();
        assert_eq!(parent.0, 3);
    }
}
