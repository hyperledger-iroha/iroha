//! Check that programs of the host ask systemd-resolved for names.
//!
//! The controller gives the name servers of the VPN to systemd-resolved. A program that finds
//! another server in `/etc/resolv.conf` asks that one instead. If the server is in the local
//! network, the route of that network wins, and the names leave outside the tunnel.

use std::{fs, io, io::Read as _, net::Ipv4Addr, os::unix::fs::OpenOptionsExt as _, path::Path};

use crate::controller::error::{ControllerError, refused};

pub(crate) const RESOLVER_CONFIG_PATH: &str = "/etc/resolv.conf";
/// Addresses where systemd-resolved listens for programs of the host.
const STUBS: [Ipv4Addr; 2] = [Ipv4Addr::new(127, 0, 0, 53), Ipv4Addr::new(127, 0, 0, 54)];
const MAX_CONFIG_BYTES: u64 = 64 * 1_024;

/// Refuse a host whose programs would ask another name server than systemd-resolved.
pub(crate) fn check_resolver_config(path: &Path) -> Result<(), ControllerError> {
    let problem = match read(path) {
        Ok(config) => problem(&config),
        Err(error) => Some(format!("cannot be read: {error}")),
    };
    match problem {
        None => Ok(()),
        Some(problem) => refused(format!(
            "programs of this host would not use the name servers of the VPN: {} {problem}. \
             Replace it with a symbolic link to /run/systemd/resolve/stub-resolv.conf",
            path.display()
        )),
    }
}

/// Read the file, which is a symbolic link on most hosts.
fn read(path: &Path) -> io::Result<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        // `O_NONBLOCK` keeps a named pipe from blocking the open.
        .custom_flags(nix::libc::O_CLOEXEC | nix::libc::O_NONBLOCK)
        .open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(io::Error::other("the file is too large"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What is wrong with the name servers in the file. Programs read it in slightly different ways,
/// so every line counts that one of them could accept.
fn problem(config: &str) -> Option<String> {
    let mut servers = config.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("nameserver")).then(|| words.next().unwrap_or_default())
    });
    let mut has_stub = false;
    let other = servers.find(|server| {
        let is_stub = server
            .parse()
            .is_ok_and(|address: Ipv4Addr| STUBS.contains(&address));
        has_stub |= is_stub;
        !is_stub
    });
    match other {
        Some(server) => Some(format!("names the server {server:?}")),
        // Programs then ask a server on this host, which is not systemd-resolved.
        None => (!has_stub).then(|| "names no server".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::test_dir::TestDir;

    #[test]
    fn only_systemd_resolved_may_answer_the_programs_of_the_host() {
        for config in [
            "nameserver 127.0.0.53\n",
            "# comment\nnameserver 127.0.0.53\noptions edns0 trust-ad\nsearch lan\n",
            "nameserver\t127.0.0.53\nnameserver 127.0.0.54",
            "#nameserver 192.168.1.1\n;nameserver 192.168.1.1\nnameserver 127.0.0.54\n",
        ] {
            assert_eq!(problem(config), None, "{config:?}");
        }
        for (config, server) in [
            ("nameserver 192.168.1.1\n", "192.168.1.1"),
            (
                "nameserver 127.0.0.53\nnameserver 192.168.1.1\n",
                "192.168.1.1",
            ),
            (
                "nameserver 127.0.0.53\n  nameserver fe80::1%eth0\n",
                "fe80::1%eth0",
            ),
            ("nameserver 127.0.0.1\n", "127.0.0.1"),
            ("nameserver 127.0.0.530\n", "127.0.0.530"),
            ("nameserver\nnameserver 127.0.0.53\n", "\"\""),
        ] {
            let problem = problem(config).expect(config);
            assert!(problem.contains(server), "{problem}");
        }
        for config in ["", "search lan\n", "# nameserver 127.0.0.53\n"] {
            assert_eq!(problem(config).as_deref(), Some("names no server"));
        }
    }

    #[test]
    fn the_message_says_what_to_change() {
        let dir = TestDir::new();
        let path = dir.path().join("resolv.conf");
        let refusal = || {
            let error = check_resolver_config(&path).expect_err("refused");
            let text = error.to_string();
            assert!(text.contains("stub-resolv.conf"), "{text}");
            text
        };
        assert!(refusal().contains("cannot be read"));
        let target = dir.path().join("target");
        std::os::unix::fs::symlink(&target, &path).expect("link");
        fs::write(&target, "nameserver 192.168.1.1\n").expect("write");
        assert!(refusal().contains("\"192.168.1.1\""));
        fs::write(&target, "#".repeat(64 * 1_024 + 1)).expect("write");
        assert!(refusal().contains("too large"));
        fs::write(&target, "nameserver 127.0.0.53\n").expect("write");
        check_resolver_config(&path).expect("systemd-resolved");
    }
}
