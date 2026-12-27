//! Common admission rules for child directories and bounded reads.
//! Each platform retains its native handles through the final validation.

use std::{ffi::OsStr, fs::File, io};

use zeroize::Zeroizing;

use crate::{checked_name, platform::Directory};

/// Only the initial native open can establish absence. Parent, named recheck
/// and consumer failures stay errors, even if their kind is `NotFound`.
pub(super) enum NativeAdmission<T> {
    InitialAbsence(io::Error),
    Present(T),
}

impl<T> NativeAdmission<T> {
    fn required(self) -> io::Result<T> {
        match self {
            Self::InitialAbsence(error) => Err(error),
            Self::Present(value) => Ok(value),
        }
    }

    fn optional(self) -> Option<T> {
        match self {
            Self::InitialAbsence(_) => None,
            Self::Present(value) => Some(value),
        }
    }
}

/// Readers use the platform's ordinary directory checks. Owned and private
/// children must also belong to the current user, with private permissions
/// required for the latter.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChildPolicy {
    Reader,
    Owned,
    Private,
}

impl Directory {
    pub(super) fn child_reader(&self, name: &OsStr) -> io::Result<Self> {
        self.child_admission(name, ChildPolicy::Reader, false, false)?
            .required()
    }

    pub(super) fn child(&self, name: &OsStr, create: bool, exclusive: bool) -> io::Result<Self> {
        self.child_admission(name, ChildPolicy::Private, create, exclusive)?
            .required()
    }

    pub(super) fn child_owned(
        &self,
        name: &OsStr,
        create: bool,
        exclusive: bool,
    ) -> io::Result<Self> {
        self.child_admission(name, ChildPolicy::Owned, create, exclusive)?
            .required()
    }

    pub(super) fn child_reader_optional(&self, name: &OsStr) -> io::Result<Option<Self>> {
        self.optional_child(name, ChildPolicy::Reader)
    }

    pub(super) fn child_optional(&self, name: &OsStr) -> io::Result<Option<Self>> {
        self.optional_child(name, ChildPolicy::Private)
    }

    pub(super) fn child_owned_optional(&self, name: &OsStr) -> io::Result<Option<Self>> {
        self.optional_child(name, ChildPolicy::Owned)
    }

    fn optional_child(&self, name: &OsStr, policy: ChildPolicy) -> io::Result<Option<Self>> {
        let result = self.child_admission(name, policy, false, false);
        // A present child has already revalidated the entire chain. On absence
        // or failure the original parent must still pass its own exit check.
        if !matches!(result, Ok(NativeAdmission::Present(_))) {
            #[cfg(all(test, unix))]
            crate::platform::before_child_named_validation(name);
            self.revalidate()?;
        }
        result.map(NativeAdmission::optional)
    }

    pub(super) fn open_readonly(&self, name: &OsStr) -> io::Result<File> {
        self.revalidate()?;
        let file = self
            .open_readonly_native(name, false)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        self.revalidate()?;
        Ok(file)
    }

    pub(super) fn read(
        &self,
        name: &OsStr,
        maximum: usize,
        private: bool,
    ) -> io::Result<Zeroizing<Vec<u8>>> {
        self.revalidate()?;
        self.read_native(name, maximum, private, |bytes| {
            self.revalidate()?;
            Ok(bytes)
        })
    }

    pub(super) fn read_optional(
        &self,
        name: &OsStr,
        maximum: usize,
        private: bool,
    ) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        self.revalidate()?;
        let mut exit_checked = false;
        let result = checked_name(name).and_then(|name| {
            self.read_optional_native(name, maximum, private, |bytes| {
                exit_checked = true;
                self.revalidate()?;
                Ok(bytes)
            })
        });
        if !exit_checked {
            self.revalidate()?;
        }
        result
    }

    // Required admission over the sole native leaf recipe. Initial absence retains the
    // original native error; file/snapshot owners remain live through the internal consumer.
    // No consumer or file descriptor is exposed by the closed public comparison API.
    pub(super) fn read_native<T>(
        &self,
        name: &OsStr,
        maximum: usize,
        private: bool,
        consume: impl FnOnce(Zeroizing<Vec<u8>>) -> io::Result<T>,
    ) -> io::Result<T> {
        self.read_leaf_native(name, maximum, private, consume)?
            .required()
    }

    pub(super) fn read_optional_native<T>(
        &self,
        name: &OsStr,
        maximum: usize,
        private: bool,
        consume: impl FnOnce(Zeroizing<Vec<u8>>) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        self.read_leaf_native(name, maximum, private, consume)
            .map(NativeAdmission::optional)
    }
}
