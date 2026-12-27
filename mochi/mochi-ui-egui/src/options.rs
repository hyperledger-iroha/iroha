//! Small desktop entry-point contract; network lifecycle belongs to Kagami.

use mochi_core::developer::{DEFAULT_LOCALNET_STARTUP_TIMEOUT, MAX_LOCALNET_STARTUP_TIMEOUT};
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    time::Duration,
};

pub(crate) const HELP: &str = "Mochi — Iroha developer workspace\n\nUsage: mochi [--workspace <DIRECTORY>] [--localnet-timeout <SECONDS>]\n\nOptions:\n  --workspace <DIRECTORY>      Share Kagami contexts for this workspace (default: current directory)\n  --localnet-timeout <SECONDS> Allow 1–600 seconds for localnet startup (default: 30)\n  -h, --help                   Show this help\n  -V, --version                Show the installed version\n\nStart a persistent four-validator localnet from the desktop, or use `kagami localnet up`.\nNo supplied TOML files are required. Closing Mochi leaves your managed network running.\n";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Options {
    Help,
    Version,
    Open {
        workspace: Option<PathBuf>,
        localnet_startup_timeout: Duration,
    },
}

/// Parse an explicit developer startup budget without accepting signs, fractions or whitespace.
pub(crate) fn parse_localnet_timeout(value: &OsStr) -> Result<Duration, String> {
    let invalid = || {
        format!(
            "localnet timeout must be whole seconds in 1..={}",
            MAX_LOCALNET_STARTUP_TIMEOUT.as_secs()
        )
    };
    let value = value.to_str().ok_or_else(invalid)?;
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let seconds = value.parse::<u64>().map_err(|_| invalid())?;
    if !(1..=MAX_LOCALNET_STARTUP_TIMEOUT.as_secs()).contains(&seconds) {
        return Err(invalid());
    }
    Ok(Duration::from_secs(seconds))
}

pub(crate) fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut arguments = arguments.into_iter();
    let mut workspace = None;
    let mut localnet_startup_timeout = None;
    while let Some(argument) = arguments.next() {
        if argument == "--help" || argument == "-h" {
            return Ok(Options::Help);
        }
        if argument == "--version" || argument == "-V" {
            return Ok(Options::Version);
        }
        if argument == "--workspace" {
            if workspace.is_some() {
                return Err("--workspace may be provided once".into());
            }
            let path = arguments
                .next()
                .filter(|value| !value.is_empty())
                .ok_or("--workspace requires a directory")?;
            workspace = Some(PathBuf::from(path));
        } else if argument == "--localnet-timeout" {
            if localnet_startup_timeout.is_some() {
                return Err("--localnet-timeout may be provided once".into());
            }
            let value = arguments
                .next()
                .ok_or("--localnet-timeout requires seconds")?;
            localnet_startup_timeout = Some(
                parse_localnet_timeout(&value)
                    .map_err(|error| format!("--localnet-timeout: {error}"))?,
            );
        } else {
            return Err(format!(
                "Unknown argument: {}. Use mochi --help.",
                argument.to_string_lossy()
            ));
        }
    }
    Ok(Options::Open {
        workspace,
        localnet_startup_timeout: localnet_startup_timeout
            .unwrap_or(DEFAULT_LOCALNET_STARTUP_TIMEOUT),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }
    #[test]
    fn workspace_is_explicit_and_supplied_configs_are_rejected() {
        assert_eq!(
            parse(args(&[])).unwrap(),
            Options::Open {
                workspace: None,
                localnet_startup_timeout: Duration::from_secs(30),
            }
        );
        assert_eq!(
            parse(args(&["--workspace", "/project"])).unwrap(),
            Options::Open {
                workspace: Some("/project".into()),
                localnet_startup_timeout: Duration::from_secs(30),
            }
        );
        assert!(parse(args(&["sandbox", "serve"])).is_err());
        assert!(parse(args(&["--config", "config.toml"])).is_err());
        assert!(parse(args(&["--workspace"])).is_err());
        assert!(parse(args(&["--workspace", "a", "--workspace", "b"])).is_err());
    }
    #[test]
    fn localnet_timeout_accepts_bounds_and_preserves_workspace_selection() {
        for seconds in [1, 30, 600] {
            let value = seconds.to_string();
            assert_eq!(
                parse_localnet_timeout(OsStr::new(&value)).unwrap(),
                Duration::from_secs(seconds)
            );
            assert_eq!(
                parse(args(&[
                    "--localnet-timeout",
                    &value,
                    "--workspace",
                    "/project"
                ]))
                .unwrap(),
                Options::Open {
                    workspace: Some("/project".into()),
                    localnet_startup_timeout: Duration::from_secs(seconds),
                }
            );
        }
    }
    #[test]
    fn localnet_timeout_rejects_missing_duplicate_and_malformed_values() {
        for value in [
            "",
            "0",
            "601",
            "-1",
            "+1",
            "1.5",
            " 30",
            "30 ",
            "1e2",
            "forever",
            "18446744073709551616",
        ] {
            assert!(
                parse_localnet_timeout(OsStr::new(value)).is_err(),
                "{value:?}"
            );
            assert!(
                parse(args(&["--localnet-timeout", value])).is_err(),
                "{value:?}"
            );
        }
        assert!(parse(args(&["--localnet-timeout"])).is_err());
        assert!(parse(args(&["--localnet-timeout", "--workspace", "a"])).is_err());
        assert!(
            parse(args(&[
                "--localnet-timeout",
                "30",
                "--localnet-timeout",
                "60"
            ]))
            .is_err()
        );
    }
    #[cfg(unix)]
    #[test]
    fn localnet_timeout_rejects_non_unicode_values() {
        use std::os::unix::ffi::OsStringExt as _;
        let value = OsString::from_vec(vec![0xff]);
        assert!(parse_localnet_timeout(&value).is_err());
        assert!(parse([OsString::from("--localnet-timeout"), value]).is_err());
    }
    #[test]
    fn help_and_version_need_no_runtime_or_gui() {
        assert_eq!(parse(args(&["--help"])).unwrap(), Options::Help);
        assert_eq!(parse(args(&["--version"])).unwrap(), Options::Version);
        assert!(HELP.contains("Usage: mochi [--workspace <DIRECTORY>]"));
        assert!(HELP.contains("--localnet-timeout <SECONDS>"));
        assert!(HELP.contains("default: 30"));
        assert!(HELP.contains("kagami localnet up"));
    }
}
