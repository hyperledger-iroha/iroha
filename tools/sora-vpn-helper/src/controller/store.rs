//! Files of the controller.

use std::{
    fs, io,
    os::{fd::AsRawFd as _, unix::fs::OpenOptionsExt as _},
    path::{Path, PathBuf},
};

use crate::controller::{
    error::{ControllerError, refused},
    files::{
        check_private_directory, check_private_file, ensure_private_directory, read_private_file,
        write_private_file,
    },
    state::{MAX_STATE_BYTES, State},
};

/// Directory of the shipped program. The caller cannot select another one.
///
/// `/run` is emptied when the host starts. The interface and the routes are gone then as well, so
/// a restart needs no repair.
const SYSTEM_DIRECTORY: &str = "/run/sora-vpn-controller";
const STATE_FILE: &str = "state.norito";
const STATE_LABEL: &str = "VPN state file";
const LOCK_FILE: &str = "controller.lock";

/// Directory with the state and the lock.
#[derive(Debug, Clone)]
pub(crate) struct Store {
    directory: PathBuf,
}

impl Store {
    pub(crate) fn system() -> Self {
        Self::at(Path::new(SYSTEM_DIRECTORY))
    }

    pub(crate) fn at(directory: &Path) -> Self {
        Self {
            directory: directory.to_owned(),
        }
    }

    /// Read the state. A host without a state file has no session.
    pub(crate) fn load(&self) -> Result<State, ControllerError> {
        match check_private_directory(&self.directory) {
            Err(ControllerError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(State::default());
            }
            other => other?,
        }
        let path = self.directory.join(STATE_FILE);
        match read_private_file(&path, MAX_STATE_BYTES, STATE_LABEL)? {
            Some(frame) => State::decode_frame(&frame),
            None => Ok(State::default()),
        }
    }

    pub(crate) fn save(&self, state: &State) -> Result<(), ControllerError> {
        let frame = state.encode_frame()?;
        ensure_private_directory(&self.directory)?;
        write_private_file(&self.directory.join(STATE_FILE), &frame, STATE_LABEL)
    }

    /// Keep every other `connect`, `disconnect` and `repair` out until the value is dropped. The
    /// kernel releases the lock when the process is killed.
    pub(crate) fn lock(&self) -> Result<ActionLock, ControllerError> {
        ensure_private_directory(&self.directory)?;
        let path = self.directory.join(LOCK_FILE);
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_CLOEXEC | nix::libc::O_NOFOLLOW)
            .open(&path)?;
        check_private_file(&file.metadata()?, &path, "VPN lock file")?;
        // SAFETY: the descriptor is open for the duration of the call.
        let locked =
            unsafe { nix::libc::flock(file.as_raw_fd(), nix::libc::LOCK_EX | nix::libc::LOCK_NB) };
        if locked == 0 {
            return Ok(ActionLock { _file: file });
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            return refused("another VPN action is in progress");
        }
        Err(error.into())
    }
}

/// Exclusive right to change the session.
pub(crate) struct ActionLock {
    _file: fs::File,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::{
        state::{
            Phase,
            tests::{OWNER, supervisor_process},
        },
        test_dir::TestDir,
    };

    #[test]
    fn the_state_is_empty_until_something_is_saved() {
        let dir = TestDir::new();
        let store = Store::at(&dir.path().join("controller"));
        assert_eq!(store.load().expect("no directory"), State::default());
        assert!(!store.directory.exists(), "reading creates nothing");

        let state = State::starting(OWNER, supervisor_process());
        store.save(&state).expect("save");
        assert_eq!(store.load().expect("state"), state);
        store.save(&State::default()).expect("save");
        assert_eq!(store.load().expect("state").phase, Phase::Idle);
    }

    #[test]
    fn a_damaged_state_is_an_error_and_not_an_idle_host() {
        let dir = TestDir::new();
        let store = Store::at(&dir.path().join("controller"));
        store.save(&State::default()).expect("save");
        let path = store.directory.join(STATE_FILE);
        write_private_file(&path, b"damaged", STATE_LABEL).expect("write");
        assert!(store.load().is_err());

        let invalid = State {
            phase: Phase::Active,
            ..State::default()
        };
        assert!(store.save(&invalid).is_err());
    }

    #[test]
    fn only_one_action_runs_at_a_time() {
        let dir = TestDir::new();
        let store = Store::at(&dir.path().join("controller"));
        let lock = store.lock().expect("lock");
        assert!(store.lock().is_err());
        store.load().expect("reading needs no lock");
        drop(lock);
        store.lock().expect("lock");
    }
}
