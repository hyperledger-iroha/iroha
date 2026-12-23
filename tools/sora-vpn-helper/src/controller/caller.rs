//! User who runs the controller.
//!
//! The program is installed with the set-user-ID bit. It has root rights from the start, and the
//! kernel tells it who started it.

use crate::controller::error::{ControllerError, refused};

/// User and group of the network worker, whoever the caller is.
///
/// A worker that was taken over must not reach the files and programs of the caller. By convention
/// this user has no rights of its own. Most distributions call it `nobody`.
pub(crate) const WORKER_UID: u32 = 65_534;
pub(crate) const WORKER_GID: u32 = 65_534;

/// User who started the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caller {
    pub(crate) uid: u32,
    pub(crate) gid: u32,
}

/// Real, effective and saved identifier of a process.
type Ids = [u32; 3];

impl Caller {
    /// Identify the caller of this process and check that the program is installed correctly.
    #[cfg(target_os = "linux")]
    pub(crate) fn current() -> Result<Self, ControllerError> {
        use std::os::unix::fs::MetadataExt as _;

        let users = nix::unistd::getresuid()?;
        let groups = nix::unistd::getresgid()?;
        let caller = Self::from_ids(
            [users.real, users.effective, users.saved].map(nix::unistd::Uid::as_raw),
            [groups.real, groups.effective, groups.saved].map(nix::unistd::Gid::as_raw),
        )?;
        let program = std::fs::metadata(crate::controller::process::EXECUTABLE)?;
        check_program(program.is_file(), program.uid(), program.mode())?;
        Ok(caller)
    }

    fn from_ids(
        [uid, effective_uid, saved_uid]: Ids,
        [gid, effective_gid, saved_gid]: Ids,
    ) -> Result<Self, ControllerError> {
        if uid == 0 {
            return refused(
                "run the VPN controller as the user of the VPN, not as root or by sudo",
            );
        }
        if uid == WORKER_UID {
            return refused("the VPN controller cannot be used by the user of its network worker");
        }
        if effective_uid != 0 || saved_uid != 0 {
            return refused(
                "the VPN controller has no root rights: it must belong to root and have the \
                 set-user-ID bit",
            );
        }
        if gid == 0 || effective_gid != gid || saved_gid != gid {
            return refused(
                "the VPN controller must run with one group, which is not the one of root",
            );
        }
        Ok(Self { uid, gid })
    }
}

/// Refuse a program that somebody else could have changed.
fn check_program(is_file: bool, owner: u32, mode: u32) -> Result<(), ControllerError> {
    if is_file && owner == 0 && mode & 0o4000 != 0 && mode & 0o022 == 0 {
        Ok(())
    } else {
        refused(
            "the program of the VPN controller must belong to root, have the set-user-ID bit, and \
             be writable by root only",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_user_of_an_installed_controller_is_accepted() {
        assert_eq!(
            Caller::from_ids([501, 0, 0], [20, 20, 20]).expect("caller"),
            Caller { uid: 501, gid: 20 }
        );
        for (reason, users, groups) in [
            ("root", [0, 0, 0], [20, 20, 20]),
            ("user of the worker", [WORKER_UID, 0, 0], [20, 20, 20]),
            ("no root rights", [501, 501, 501], [20, 20, 20]),
            ("root rights given up for now", [501, 501, 0], [20, 20, 20]),
            (
                "root rights that cannot return",
                [501, 0, 501],
                [20, 20, 20],
            ),
            ("group of root", [501, 0, 0], [0, 0, 0]),
            ("set-group-ID bit", [501, 0, 0], [20, 0, 0]),
            ("two groups", [501, 0, 0], [20, 20, 21]),
        ] {
            assert!(Caller::from_ids(users, groups).is_err(), "{reason}");
        }
    }

    #[test]
    fn only_root_may_be_able_to_change_the_program() {
        check_program(true, 0, 0o104_755).expect("installed");
        for (reason, is_file, owner, mode) in [
            ("no file", false, 0, 0o104_755),
            ("other owner", true, 501, 0o104_755),
            ("no set-user-ID bit", true, 0, 0o100_755),
            ("writable by the group", true, 0, 0o104_775),
            ("writable by everybody", true, 0, 0o104_757),
        ] {
            assert!(check_program(is_file, owner, mode).is_err(), "{reason}");
        }
    }
}
