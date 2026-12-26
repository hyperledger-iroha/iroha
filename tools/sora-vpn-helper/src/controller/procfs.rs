//! What `/proc` says about a process.

use crate::controller::{
    caller::{WORKER_GID, WORKER_UID},
    error::{ControllerError, refused},
};

/// State letter and start time from `/proc/PID/stat`.
pub(crate) fn parse_stat(stat: &str) -> Result<(char, u64), ControllerError> {
    // The name of the program is in parentheses and may contain anything, also `) `.
    let parsed = stat.rsplit_once(") ").and_then(|(_, fields)| {
        let mut fields = fields.split_ascii_whitespace();
        let state = fields.next()?.chars().next()?;
        // Field 3 was the state, and field 22 is the start time.
        Some((state, fields.nth(18)?.parse().ok()?))
    });
    match parsed {
        Some(parsed) => Ok(parsed),
        None => refused("a process status in /proc is malformed"),
    }
}

/// Check `/proc/PID/status` of the network worker: it must have given up every right for good,
/// also those of the caller.
pub(crate) fn check_isolation(status: &str) -> Result<(), ControllerError> {
    let value = |label: &str| {
        let mut values = status
            .lines()
            .filter_map(|line| line.strip_prefix(label)?.strip_prefix(':'));
        // A label that appears twice proves nothing.
        values.next().filter(|_| values.next().is_none())
    };
    let expect = |label: &str, expected: &str| match value(label) {
        Some(value)
            if value
                .split_ascii_whitespace()
                .eq(expected.split_ascii_whitespace()) =>
        {
            Ok(())
        }
        _ => refused(format!(
            "the network worker is not isolated: {label} must be {expected:?}"
        )),
    };
    expect("Uid", &[WORKER_UID.to_string().as_str(); 4].join(" "))?;
    expect("Gid", &[WORKER_GID.to_string().as_str(); 4].join(" "))?;
    expect("Groups", "")?;
    for label in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
        expect(label, "0000000000000000")?;
    }
    expect("NoNewPrivs", "1")?;
    // Filter mode.
    expect("Seccomp", "2")?;
    expect("TracerPid", "0")?;
    // A thread could have kept its own rights.
    expect("Threads", "1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_time_is_found_behind_any_program_name() {
        let fields: Vec<_> = (4..=52).map(|field| field.to_string()).collect();
        for name in ["sora-vpn", "a) R 1 (b", "", ") "] {
            let stat = format!("100 ({name}) S {}\n", fields.join(" "));
            assert_eq!(parse_stat(&stat).expect("status"), ('S', 22), "{name}");
        }
        for stat in ["", "100 (x)", "100 (x) S 1 2 3", "100 (x) "] {
            assert!(parse_stat(stat).is_err(), "{stat}");
        }
    }

    #[test]
    fn every_right_of_the_worker_must_be_gone() {
        let isolated = "Name:\tsora-vpn-contro\n\
                        TracerPid:\t0\n\
                        Uid:\t65534\t65534\t65534\t65534\n\
                        Gid:\t65534\t65534\t65534\t65534\n\
                        Groups:\t \n\
                        Threads:\t1\n\
                        CapInh:\t0000000000000000\n\
                        CapPrm:\t0000000000000000\n\
                        CapEff:\t0000000000000000\n\
                        CapBnd:\t0000000000000000\n\
                        CapAmb:\t0000000000000000\n\
                        NoNewPrivs:\t1\n\
                        Seccomp:\t2\n\
                        Seccomp_filters:\t1\n";
        check_isolation(isolated).expect("isolated");
        let users = "Uid:\t65534\t65534\t65534\t65534";
        let groups = "Gid:\t65534\t65534\t65534\t65534";
        for (from, to) in [
            // The identity of the caller, completely or in one place.
            (users, "Uid:\t501\t501\t501\t501"),
            (users, "Uid:\t501\t65534\t65534\t65534"),
            (groups, "Gid:\t20\t20\t20\t20"),
            (users, "Uid:\t65534\t65534\t0\t65534"),
            (users, "Uid:\t65534\t65534\t65534"),
            (groups, "Gid:\t65534\t0\t65534\t65534"),
            ("Groups:\t ", "Groups:\t0 "),
            ("Threads:\t1", "Threads:\t2"),
            ("CapInh:\t0000", "CapInh:\t0001"),
            ("CapPrm:\t0000", "CapPrm:\t0001"),
            ("CapEff:\t0000", "CapEff:\t0001"),
            ("CapBnd:\t0000", "CapBnd:\t0001"),
            ("CapAmb:\t0000", "CapAmb:\t0001"),
            ("NoNewPrivs:\t1", "NoNewPrivs:\t0"),
            ("Seccomp:\t2", "Seccomp:\t0"),
            ("TracerPid:\t0", "TracerPid:\t7"),
            ("CapEff:\t0000000000000000\n", ""),
            ("TracerPid:\t0\n", "TracerPid:\t0\nTracerPid:\t0\n"),
        ] {
            let changed = isolated.replacen(from, to, 1);
            assert_ne!(changed, isolated, "{from}");
            assert!(check_isolation(&changed).is_err(), "{to}");
        }
    }
}
