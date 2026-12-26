//! How the network worker gives up its rights.

use std::io;

use nix::{
    errno::Errno,
    libc,
    sys::prctl,
    unistd::{Gid, Uid, setgroups, setresgid, setresuid},
};

use crate::controller::{
    caller::{WORKER_GID, WORKER_UID},
    error::ControllerError,
    process::die_with_parent,
    seccomp,
};

/// Give up every right for good, also those of the caller, and end with the supervisor. This comes
/// before the worker reads anything that the caller or the relay has written.
///
/// The supervisor checks the result in `/proc` before it hands over the credentials.
pub(crate) fn isolate(supervisor: u32) -> Result<(), ControllerError> {
    die_with_parent(supervisor)?;
    prctl::set_no_new_privs()?;
    prctl::set_keepcaps(false)?;
    clear_ambient_capabilities()?;
    // This needs root rights, like the next two changes.
    clear_bounding_set()?;
    setgroups(&[])?;
    let group = Gid::from_raw(WORKER_GID);
    setresgid(group, group, group)?;
    let user = Uid::from_raw(WORKER_UID);
    setresuid(user, user, user)?;
    // The change of the user does not touch the inheritable set, which can come from the caller.
    set_capabilities([Capabilities::default(); 2])?;
    // The kernel has forgotten this with the change of the user.
    die_with_parent(supervisor)?;
    // Other programs with this user must not look into the process, which will know the credentials.
    prctl::set_dumpable(false)?;
    seccomp::install()
}

fn clear_ambient_capabilities() -> io::Result<()> {
    const NOTHING: libc::c_ulong = 0;

    // SAFETY: the call takes only numbers.
    let result = unsafe {
        libc::prctl(
            libc::PR_CAP_AMBIENT,
            libc::PR_CAP_AMBIENT_CLEAR_ALL,
            NOTHING,
            NOTHING,
            NOTHING,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// One half of the three capability sets of a thread, in the layout of `cap_user_data_t`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
struct Capabilities {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

/// The kernel structure `cap_user_header_t` for this thread.
#[repr(C)]
struct CapabilityHeader {
    version: u32,
    pid: libc::c_int,
}

impl CapabilityHeader {
    /// Version with 64 capabilities, which the kernel takes as two halves, the lower one first.
    const THIS_THREAD: Self = Self {
        version: 0x2008_0522,
        pid: 0,
    };
}

fn set_capabilities(sets: [Capabilities; 2]) -> io::Result<()> {
    let mut header = CapabilityHeader::THIS_THREAD;
    // SAFETY: the header and both halves have the layout of this version. The kernel reads them,
    // and at most it writes another version into the header.
    let result = unsafe { libc::syscall(libc::SYS_capset, &raw mut header, sets.as_ptr()) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Remove every capability that a later program could regain.
fn clear_bounding_set() -> io::Result<()> {
    for capability in 0_u32.. {
        // SAFETY: the call takes only numbers.
        if unsafe { libc::prctl(libc::PR_CAPBSET_DROP, libc::c_ulong::from(capability)) } != 0 {
            let error = Errno::last();
            // The kernel knows no more capabilities.
            if error == Errno::EINVAL && capability > 0 {
                break;
            }
            return Err(error.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nix::{
        sys::{
            signal::{Signal, kill},
            wait::waitpid,
        },
        unistd::{ForkResult, fork, pause},
    };

    use super::*;
    use crate::controller::{command::COMMAND_TESTS, procfs::check_isolation};

    /// Put a capability into the inheritable set, as a login service can do.
    fn inherit_a_capability() -> io::Result<()> {
        /// `CAP_CHOWN`.
        const CHANGE_OWNERS: u32 = 1;

        let mut sets = capabilities()?;
        sets[0].inheritable |= CHANGE_OWNERS;
        set_capabilities(sets)?;
        if capabilities()?[0].inheritable & CHANGE_OWNERS == 0 {
            return Err(io::ErrorKind::Other.into());
        }
        Ok(())
    }

    fn capabilities() -> io::Result<[Capabilities; 2]> {
        let mut header = CapabilityHeader::THIS_THREAD;
        let mut sets = [Capabilities::default(); 2];
        // SAFETY: the header and both halves have the layout of this version, and the kernel
        // writes no more than that.
        let result = unsafe { libc::syscall(libc::SYS_capget, &raw mut header, sets.as_mut_ptr()) };
        if result == 0 {
            Ok(sets)
        } else {
            Err(io::Error::last_os_error())
        }
    }

    // TODO: on Linux, run as root
    // `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored privilege`.
    #[test]
    #[ignore = "needs root"]
    fn the_kernel_confirms_that_every_right_is_gone() {
        // The child keeps a copy of every open descriptor.
        let _alone = COMMAND_TESTS.lock();
        let parent = std::process::id();
        // SAFETY: the child only makes system calls and waits to be killed. The memory that it
        // needs for the filter is available, because the C library keeps its allocator usable.
        let child = match unsafe { fork() }.expect("fork") {
            ForkResult::Child => loop {
                if inherit_a_capability().is_err() || isolate(parent).is_err() {
                    // SAFETY: this ends the child without running anything of the parent.
                    unsafe { libc::_exit(1) };
                }
                pause();
            },
            ForkResult::Parent { child } => child,
        };
        let path = format!("/proc/{child}/status");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let result = loop {
            let status = fs::read_to_string(&path).expect("status");
            let result = check_isolation(&status);
            if result.is_ok() || std::time::Instant::now() >= deadline {
                break result;
            }
            std::thread::yield_now();
        };
        kill(child, Signal::SIGKILL).expect("kill");
        waitpid(child, None).expect("wait");
        result.expect("isolated");
    }
}
