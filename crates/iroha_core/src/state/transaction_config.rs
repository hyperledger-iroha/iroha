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

    /// Preserve a distinct effective projection across discard or apply without
    /// copying a matching parent on every child admission.
    pub(super) fn with_projection(original: &'block mut T, effective: Option<&T>) -> Self
    where
        T: PartialEq + Clone,
    {
        let staged = effective
            .filter(|value| *value != original)
            .map(|value| Box::new(value.clone()));
        Self { original, staged }
    }

    /// Install a fully prepared replacement without cloning the old catalog
    /// or allocating during publication.
    pub(super) fn stage(&mut self, replacement: Box<T>) {
        self.staged = Some(replacement);
    }

    /// Whether application would replace the original value.
    pub(super) const fn is_staged(&self) -> bool {
        self.staged.is_some()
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

/// Ordinary State callers insert into the block cache directly. An output
/// attempt must be able to discard even a successful preverification when
/// its result cannot fit. Keep the original borrowed until the first insert.
#[cfg(feature = "zk-preverify")]
pub(crate) enum ProofDedup<'block> {
    Direct(&'block mut crate::zk::DedupCache),
    Output(TransactionConfig<'block, crate::zk::DedupCache>),
}

#[cfg(feature = "zk-preverify")]
impl ProofDedup<'_> {
    /// Whether an output attempt waits to publish preverified proofs. A direct
    /// caller edits the block cache itself, so nothing here can rule that out.
    pub(super) const fn may_have_edits(&self) -> bool {
        match self {
            Self::Direct(_) => true,
            Self::Output(cache) => cache.is_staged(),
        }
    }
}

#[cfg(feature = "zk-preverify")]
impl Deref for ProofDedup<'_> {
    type Target = crate::zk::DedupCache;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Direct(cache) => cache,
            Self::Output(cache) => cache,
        }
    }
}

#[cfg(feature = "zk-preverify")]
impl DerefMut for ProofDedup<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Direct(cache) => cache,
            Self::Output(cache) => cache,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equivalent_projections_borrow_and_divergent_ones_remain_private_until_apply() {
        let mut parent = String::from("parent");
        let equal = parent.clone();
        let different = String::from("new");
        let address = parent.as_ptr();
        for projection in [None, Some(&equal)] {
            let child = TransactionConfig::with_projection(&mut parent, projection);
            assert_eq!(child.as_ptr(), address);
            child.apply();
            assert_eq!(parent.as_ptr(), address);
        }
        let mut child = TransactionConfig::with_projection(&mut parent, Some(&different));
        assert_eq!(*child, different);
        child.push('!');
        drop(child);
        assert_eq!(parent, equal);
        assert_eq!(different, "new");
        TransactionConfig::with_projection(&mut parent, Some(&different)).apply();
        assert_eq!(parent, different);
    }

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
