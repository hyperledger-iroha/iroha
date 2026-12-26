//! System-call filter of the network worker.
//!
//! The worker parses what the relay sends. An attacker who takes it over cannot start programs,
//! trace other processes, reach local services that listen on Unix sockets, or make the tunnel
//! interface outlive its session.
//!
//! The filter does not see paths and addresses. What remains is the network, services on this host
//! that listen on a network address, files that everybody can read, and whatever else belongs to
//! [`WORKER_UID`](crate::controller::caller::WORKER_UID). Some distributions run small services
//! with that user, and the worker could read their files or signal them.

/// One instruction of the kernel's classic BPF machine, in the layout of `struct sock_filter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Instruction {
    code: u16,
    /// Instructions to skip if a comparison holds, and if it does not.
    if_true: u8,
    if_false: u8,
    value: u32,
}

const LOAD: u16 = 0x20;
const AND: u16 = 0x54;
const JUMP_IF_EQUAL: u16 = 0x15;
const JUMP_IF_AT_LEAST: u16 = 0x35;
const RETURN: u16 = 0x06;

// Offsets in `struct seccomp_data`.
const CALL_NUMBER: u32 = 0;
const ARCHITECTURE: u32 = 4;
/// Lower half of the first argument.
const FIRST_ARGUMENT: u32 = 16;
/// Lower half of the second argument.
const SECOND_ARGUMENT: u32 = 24;

const ALLOW: u32 = 0x7fff_0000;
const KILL_PROCESS: u32 = 0x8000_0000;
const FAIL: u32 = 0x0005_0000;
/// Not permitted.
const EPERM: u32 = 1;
/// Not implemented.
const ENOSYS: u32 = 38;

const AF_UNIX: u32 = 1;
const CLONE_THREAD: u32 = 0x0001_0000;
/// On x86-64, calls from here on belong to a second interface with its own numbers.
const SECOND_INTERFACE: u32 = 0x4000_0000;

/// What the filter must know about the processor.
pub(crate) struct Calls {
    pub(crate) architecture: u32,
    /// Calls that never succeed.
    pub(crate) denied: Vec<u32>,
    /// Calls whose first argument is an address family.
    pub(crate) sockets: [u32; 2],
    /// The request for a device is the second argument.
    pub(crate) ioctl: u32,
    /// Requests that the worker makes. All others fail.
    pub(crate) requests: [u32; 2],
    /// Its flags are the first argument.
    pub(crate) clone: u32,
    /// Its flags are in memory, where the filter cannot see them.
    pub(crate) clone3: u32,
}

const fn instruction(code: u16, if_true: u8, if_false: u8, value: u32) -> Instruction {
    Instruction {
        code,
        if_true,
        if_false,
        value,
    }
}

const fn load(offset: u32) -> Instruction {
    instruction(LOAD, 0, 0, offset)
}

const fn end(result: u32) -> Instruction {
    instruction(RETURN, 0, 0, result)
}

const fn unless_equal(value: u32, skip: u8) -> Instruction {
    instruction(JUMP_IF_EQUAL, 0, skip, value)
}

/// Build the filter. Every call that it does not mention is allowed.
pub(crate) fn filter(calls: &Calls) -> Vec<Instruction> {
    let mut filter = vec![
        load(ARCHITECTURE),
        instruction(JUMP_IF_EQUAL, 1, 0, calls.architecture),
        end(KILL_PROCESS),
        load(CALL_NUMBER),
        instruction(JUMP_IF_AT_LEAST, 0, 1, SECOND_INTERFACE),
        end(KILL_PROCESS),
    ];
    for call in &calls.denied {
        filter.extend([unless_equal(*call, 1), end(FAIL | EPERM)]);
    }
    // The C library starts its threads with `clone` instead.
    filter.extend([unless_equal(calls.clone3, 1), end(FAIL | ENOSYS)]);
    for call in calls.sockets {
        filter.extend([
            unless_equal(call, 4),
            load(FIRST_ARGUMENT),
            unless_equal(AF_UNIX, 1),
            end(FAIL | EPERM),
            end(ALLOW),
        ]);
    }
    let [first, second] = calls.requests;
    filter.extend([
        unless_equal(calls.ioctl, 6),
        load(SECOND_ARGUMENT),
        unless_equal(first, 1),
        end(ALLOW),
        unless_equal(second, 1),
        end(ALLOW),
        end(FAIL | EPERM),
    ]);
    // A new process could keep the interface after the worker was killed. A new thread cannot.
    filter.extend([
        unless_equal(calls.clone, 5),
        load(FIRST_ARGUMENT),
        instruction(AND, 0, 0, CLONE_THREAD),
        unless_equal(0, 1),
        end(FAIL | EPERM),
        end(ALLOW),
        end(ALLOW),
    ]);
    filter
}

/// Apply the filter to this process for good. New threads inherit it.
#[cfg(target_os = "linux")]
pub(crate) fn install() -> Result<(), crate::controller::error::ControllerError> {
    use nix::libc;

    let filter = filter(&calls()?);
    let Ok(length) = u16::try_from(filter.len()) else {
        return crate::controller::error::refused("the system-call filter is too long");
    };
    let program = libc::sock_fprog {
        len: length,
        filter: filter.as_ptr().cast_mut().cast(),
    };
    // SAFETY: `program` describes the instructions, which have the layout of `sock_filter`. The
    // kernel copies them during the call and does not change them.
    let result = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &raw const program,
            0,
            0,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}

#[cfg(target_os = "linux")]
fn calls() -> Result<Calls, crate::controller::error::ControllerError> {
    use nix::libc;

    let architecture = if cfg!(target_arch = "x86_64") {
        0xc000_003e
    } else if cfg!(target_arch = "aarch64") {
        0xc000_00b7
    } else {
        return crate::controller::error::refused("the VPN does not support this processor");
    };
    let denied = [
        #[cfg(target_arch = "x86_64")]
        libc::SYS_fork,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_vfork,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
        libc::SYS_userfaultfd,
        libc::SYS_io_uring_setup,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_mount,
        libc::SYS_open_by_handle_at,
        libc::SYS_prctl,
        libc::SYS_seccomp,
        libc::SYS_personality,
    ];
    let number = |call: libc::c_long| {
        u32::try_from(call).map_err(|_| {
            crate::controller::error::ControllerError::State(
                "a system call has no valid number".to_owned(),
            )
        })
    };
    Ok(Calls {
        architecture,
        denied: denied.into_iter().map(number).collect::<Result<_, _>>()?,
        sockets: [number(libc::SYS_socket)?, number(libc::SYS_socketpair)?],
        ioctl: number(libc::SYS_ioctl)?,
        // The worker asks for the name of the interface, and the standard library sets the mode of
        // a socket with the second one.
        requests: [request(libc::TUNGETIFF), request(libc::FIONBIO)],
        clone: number(libc::SYS_clone)?,
        clone3: number(libc::SYS_clone3)?,
    })
}

/// The kernel reads only this half of a request. Its type depends on the C library.
#[cfg(target_os = "linux")]
fn request(request: nix::libc::Ioctl) -> u32 {
    let [first, second, third, fourth, ..] = request.to_le_bytes();
    u32::from_le_bytes([first, second, third, fourth])
}

#[cfg(test)]
mod tests {
    use super::*;

    const X86_64: u32 = 0xc000_003e;
    const READ: u32 = 0;
    const IOCTL: u32 = 16;
    const SOCKET: u32 = 41;
    const SOCKETPAIR: u32 = 53;
    const CLONE: u32 = 56;
    const FORK: u32 = 57;
    const EXECVE: u32 = 59;
    const CLONE3: u32 = 435;
    const FIONBIO: u32 = 0x5421;
    const TUNGETIFF: u32 = 0x8004_54d2;
    const TUNSETPERSIST: u32 = 0x4004_54cb;

    fn calls() -> Calls {
        Calls {
            architecture: X86_64,
            denied: vec![FORK, EXECVE],
            sockets: [SOCKET, SOCKETPAIR],
            ioctl: IOCTL,
            requests: [TUNGETIFF, FIONBIO],
            clone: CLONE,
            clone3: CLONE3,
        }
    }

    /// Run a filter as the kernel does for a call with these first two arguments.
    fn decide(
        filter: &[Instruction],
        architecture: u32,
        call: u32,
        [first, second]: [u32; 2],
    ) -> u32 {
        let mut accumulator = 0;
        let mut position = 0;
        loop {
            let instruction = filter[position];
            position += 1;
            let mut jump = |holds: bool| {
                position += usize::from(if holds {
                    instruction.if_true
                } else {
                    instruction.if_false
                });
            };
            match instruction.code {
                LOAD => {
                    accumulator = match instruction.value {
                        CALL_NUMBER => call,
                        ARCHITECTURE => architecture,
                        FIRST_ARGUMENT => first,
                        SECOND_ARGUMENT => second,
                        offset => panic!("offset {offset}"),
                    }
                }
                AND => accumulator &= instruction.value,
                JUMP_IF_EQUAL => jump(accumulator == instruction.value),
                JUMP_IF_AT_LEAST => jump(accumulator >= instruction.value),
                RETURN => return instruction.value,
                code => panic!("code {code:#x}"),
            }
        }
    }

    #[test]
    fn the_worker_can_talk_to_the_relay_and_to_nobody_else() {
        const AF_INET: u32 = 2;
        const AF_INET6: u32 = 10;
        const AF_NETLINK: u32 = 16;
        // Flags of a thread of the C library, and of a new process.
        const THREAD: u32 = 0x003d_0f00;
        const PROCESS: u32 = 0x0120_0011;

        let filter = filter(&calls());
        for (reason, call, argument, expected) in [
            ("an ordinary call", READ, 0, ALLOW),
            ("its argument does not matter", READ, AF_UNIX, ALLOW),
            ("a number above all others", 0x3fff_ffff, 0, ALLOW),
            ("IPv4", SOCKET, AF_INET, ALLOW),
            ("IPv6", SOCKET, AF_INET6, ALLOW),
            ("list of addresses", SOCKET, AF_NETLINK, ALLOW),
            ("local service", SOCKET, AF_UNIX, FAIL | EPERM),
            ("local pair", SOCKETPAIR, AF_UNIX, FAIL | EPERM),
            ("thread", CLONE, THREAD, ALLOW),
            ("process", CLONE, PROCESS, FAIL | EPERM),
            ("old process", FORK, 0, FAIL | EPERM),
            ("program", EXECVE, 0, FAIL | EPERM),
            ("hidden flags", CLONE3, 0, FAIL | ENOSYS),
            ("second interface", SECOND_INTERFACE, 0, KILL_PROCESS),
            ("negative number", u32::MAX, 0, KILL_PROCESS),
        ] {
            assert_eq!(
                decide(&filter, X86_64, call, [argument, 0]),
                expected,
                "{reason}"
            );
        }
        // The same numbers have another meaning for 32-bit programs.
        assert_eq!(decide(&filter, 0x4000_0003, READ, [0, 0]), KILL_PROCESS);
    }

    #[test]
    fn the_worker_makes_only_the_device_requests_that_it_needs() {
        let filter = filter(&calls());
        for (first, request, expected) in [
            (7, TUNGETIFF, ALLOW),
            (7, FIONBIO, ALLOW),
            (7, TUNSETPERSIST, FAIL | EPERM),
            // The descriptor is not the request.
            (FIONBIO, TUNSETPERSIST, FAIL | EPERM),
            (7, 0, FAIL | EPERM),
            (7, u32::MAX, FAIL | EPERM),
        ] {
            assert_eq!(
                decide(&filter, X86_64, IOCTL, [first, request]),
                expected,
                "{request:#x}"
            );
        }
    }

    #[test]
    fn every_denied_call_is_refused() {
        let denied: Vec<_> = (100..140).collect();
        let filter = filter(&Calls {
            denied: denied.clone(),
            ..calls()
        });
        for call in denied {
            assert_eq!(decide(&filter, X86_64, call, [0, 0]), FAIL | EPERM);
        }
        for call in [99, 140] {
            assert_eq!(decide(&filter, X86_64, call, [0, 0]), ALLOW);
        }
    }

    // TODO: on Linux, run `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- seccomp`.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernel_accepts_the_filter() {
        use std::{
            io,
            net::UdpSocket,
            os::{fd::AsRawFd as _, unix::net::UnixDatagram},
        };

        use nix::libc;

        // The filter applies to this thread and stays there until the test has ended.
        std::thread::spawn(|| {
            nix::sys::prctl::set_no_new_privs().expect("no new rights");
            install().expect("filter");
            let socket = UdpSocket::bind("127.0.0.1:0").expect("network socket");
            socket.set_nonblocking(true).expect("mode of a socket");
            let denied = |result: io::Result<()>| {
                assert_eq!(
                    result.expect_err("denied").kind(),
                    io::ErrorKind::PermissionDenied
                );
            };
            denied(UnixDatagram::pair().map(drop));
            // Without the filter, a socket answers that it knows no such request.
            let persistent: libc::c_ulong = 1;
            // SAFETY: the kernel takes the last argument as a number.
            let persist =
                unsafe { libc::ioctl(socket.as_raw_fd(), libc::TUNSETPERSIST, persistent) };
            denied(match persist {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            });
            denied(std::process::Command::new("/bin/true").status().map(drop));
            std::thread::spawn(|| ()).join().expect("thread");
        })
        .join()
        .expect("test thread");
    }
}
