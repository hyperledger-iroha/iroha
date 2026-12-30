//! The Sumeragi first-boot rule shared by the generated localnet launchers (Sumeragi spec §7.4
//! record provenance; `specs/runbooks/sumeragi_taira_reset.md` §5).
//!
//! `--sumeragi-assert-fresh-key` tells a node that its consensus key never signed for the chain,
//! so it may write an initial safety record. Missing history never authorizes that assertion:
//! a node whose state directory (safety records and installation log) was lost while its key
//! survived may already have signed, and asserting freshness then would let the key sign again
//! below its real history. The generator therefore arms each validator with an empty one-shot
//! token, and the launcher asserts freshness only by consuming that token before any history
//! exists. For managed networks the generator consumes the token and installs
//! the initial record before publishing the network. Their launchers never assert
//! freshness, even when a previous process died before opening its record store.

mod managed;
pub(crate) use managed::{install_managed, require_managed_history};

use std::path::Path;

use color_eyre::eyre::{Result, WrapErr as _};

use crate::custody;

/// One-shot first-boot token in a validator's state directory, written by the generator.
pub(crate) const SUMERAGI_FIRST_BOOT_TOKEN: &str = "sumeragi-first-boot";

/// One-shot operator choice in a validator's state directory: start once without history and
/// without asserting freshness, so the key anchors through probes (Sumeragi §7.4 R2).
pub(crate) const SUMERAGI_REANCHOR_MARKER: &str = "sumeragi-reanchor";

/// POSIX shell function `sumeragi_start_decision LABEL STATE_DIR RECORDS_DIR INSTALLATION_LOG`.
///
/// It sets `SUMERAGI_FRESH_KEY_ARG` to `--sumeragi-assert-fresh-key` or to the empty string, or
/// returns 1 after a diagnostic on standard error:
///
/// - a first-boot token (an empty regular file) and no history: the token is removed and synced
///   before the launch, and freshness is asserted, exactly once;
/// - a token beside history, or a token that is not an empty regular file: refuse, keep it;
/// - history (records or installation log) and no token: start without the assertion;
/// - no history and no token: refuse with the two choices, unless the operator created the
///   empty re-anchor marker, which is consumed and starts the node without the assertion.
///
/// The token and marker names are rendered from [`SUMERAGI_FIRST_BOOT_TOKEN`] and
/// [`SUMERAGI_REANCHOR_MARKER`], so the generator and the launcher cannot disagree on them.
pub(crate) fn start_decision_function() -> String {
    format!(
        r#"# Sumeragi first-boot rule (spec §7.4): only a consumed first-boot token asserts key freshness.
sumeragi_start_decision() {{
  sumeragi_label="$1"
  sumeragi_token="$2/{SUMERAGI_FIRST_BOOT_TOKEN}"
  sumeragi_reanchor="$2/{SUMERAGI_REANCHOR_MARKER}"
  sumeragi_records="$3"
  sumeragi_log="$4"
  SUMERAGI_FRESH_KEY_ARG=""
  sumeragi_history=0
  if [ -e "$sumeragi_records" ] || [ -L "$sumeragi_records" ] || [ -e "$sumeragi_log" ] || [ -L "$sumeragi_log" ]; then
    sumeragi_history=1
  fi
  if [ -e "$sumeragi_token" ] || [ -L "$sumeragi_token" ]; then
    if [ -L "$sumeragi_token" ] || [ ! -f "$sumeragi_token" ] || [ -s "$sumeragi_token" ]; then
      echo "$sumeragi_label: $sumeragi_token is not an empty regular first-boot token; refusing to start" >&2
      return 1
    fi
    if [ "$sumeragi_history" -eq 1 ]; then
      echo "$sumeragi_label: first-boot token $sumeragi_token exists beside consensus history ($sumeragi_records, $sumeragi_log): the key may have signed, so freshness is not asserted; investigate, then remove the token. Refusing to start" >&2
      return 1
    fi
    # Callers run this in an `||` list, where `set -e` does not apply: check every step.
    rm -f "$sumeragi_token" || return 1
    sync || return 1
    SUMERAGI_FRESH_KEY_ARG="--sumeragi-assert-fresh-key"
    return 0
  fi
  if [ "$sumeragi_history" -eq 1 ]; then
    return 0
  fi
  if [ -f "$sumeragi_reanchor" ] && [ ! -L "$sumeragi_reanchor" ] && [ ! -s "$sumeragi_reanchor" ]; then
    rm -f "$sumeragi_reanchor" || return 1
    sync || return 1
    return 0
  fi
  echo "$sumeragi_label: no Sumeragi safety records ($sumeragi_records), no installation log ($sumeragi_log) and no first-boot token: the consensus key may already have signed, and missing history never asserts freshness. Choose one: (1) quarantine and re-anchor the same key: create the empty file $sumeragi_reanchor and start again; the node starts without --sumeragi-assert-fresh-key and signs only after 2f + 1 other running validators anchor it (Sumeragi spec §7.4 R2); (2) rotate the key: configure a new registered key, or regenerate this network. Refusing to start" >&2
  return 1
}}
"#
    )
}

/// Arm a freshly generated validator: write its empty first-boot token into `state_dir`.
///
/// # Errors
/// The token cannot be created, for example because it already exists.
pub(crate) fn arm(state_dir: &Path) -> Result<()> {
    let token = state_dir.join(SUMERAGI_FIRST_BOOT_TOKEN);
    custody::write(&token, [])
        .wrap_err_with(|| format!("failed to write first-boot token {}", token.display()))
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, path::PathBuf, process::Output};

    use super::*;

    const ASSERT: &str = "--sumeragi-assert-fresh-key";

    struct Peer {
        _root: tempfile::TempDir,
        state: PathBuf,
    }

    impl Peer {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("temporary peer root");
            let state = root.path().join("state");
            custody::ensure_directory(&state).expect("state directory");
            Self { _root: root, state }
        }

        fn records(&self) -> PathBuf {
            self.state.join("kura-sumeragi-records")
        }

        fn log(&self) -> PathBuf {
            self.state.join("kura-sumeragi-installation.log")
        }

        fn token(&self) -> PathBuf {
            self.state.join(SUMERAGI_FIRST_BOOT_TOKEN)
        }

        fn reanchor(&self) -> PathBuf {
            self.state.join(SUMERAGI_REANCHOR_MARKER)
        }

        /// Run the decision under `shell` and print the argument it chose.
        fn decide_with(&self, shell: &str) -> Output {
            let decision = start_decision_function();
            let script = format!(
                "set -eu\n{decision}\nsumeragi_start_decision peer0 \"$1\" \"$2\" \"$3\" || exit 1\nprintf '[%s]' \"$SUMERAGI_FRESH_KEY_ARG\"\n"
            );
            std::process::Command::new(shell)
                .arg("-c")
                .arg(script)
                .arg("start")
                .arg(&self.state)
                .arg(self.records())
                .arg(self.log())
                .output()
                .expect("run the start decision")
        }

        fn decide(&self) -> Output {
            self.decide_with("bash")
        }
    }

    fn chose(output: &Output) -> &str {
        assert!(
            output.status.success(),
            "the decision refused: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        std::str::from_utf8(&output.stdout).expect("UTF-8 decision")
    }

    fn refused(output: &Output) -> String {
        assert!(!output.status.success(), "the decision started the node");
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains(ASSERT),
            "a refusal never asserts freshness"
        );
        String::from_utf8(output.stderr.clone()).expect("UTF-8 diagnostic")
    }

    #[test]
    fn missing_history_alone_never_asserts_freshness_and_names_both_choices() {
        let peer = Peer::new();
        for shell in ["bash", "sh"] {
            let diagnostic = refused(&peer.decide_with(shell));
            for expected in [
                "missing history never asserts freshness",
                "quarantine and re-anchor the same key",
                "rotate the key",
                peer.reanchor().to_str().expect("UTF-8 path"),
                "§7.4 R2",
            ] {
                assert!(diagnostic.contains(expected), "{shell}: {diagnostic}");
            }
        }
    }

    #[test]
    fn the_first_boot_token_is_consumed_exactly_once() {
        let peer = Peer::new();
        arm(&peer.state).expect("arm the first boot");
        assert_eq!(fs::read(peer.token()).expect("token"), b"");
        assert!(arm(&peer.state).is_err(), "a token is never re-armed");
        assert_eq!(chose(&peer.decide()), format!("[{ASSERT}]"));
        assert!(
            !peer.token().exists(),
            "the token is consumed before the launch"
        );
        // The daemon died before writing any history: the second start has no records and no
        // token, and must refuse rather than assert freshness again.
        let diagnostic = refused(&peer.decide());
        assert!(diagnostic.contains("quarantine") && diagnostic.contains("rotate"));
    }

    #[test]
    fn history_without_a_token_starts_without_the_assertion() {
        let peer = Peer::new();
        fs::create_dir(peer.records()).expect("records");
        assert_eq!(chose(&peer.decide()), "[]");
        fs::remove_dir(peer.records()).expect("remove records");
        // Lost records with a surviving installation log: the node itself re-anchors (R2).
        fs::write(peer.log(), b"log").expect("log");
        assert_eq!(chose(&peer.decide()), "[]");
        // A dangling symlink still counts as history.
        fs::remove_file(peer.log()).expect("remove log");
        std::os::unix::fs::symlink(peer.state.join("gone"), peer.records()).expect("symlink");
        assert_eq!(chose(&peer.decide()), "[]");
    }

    #[test]
    fn a_token_beside_history_refuses_and_is_kept() {
        for history in ["records", "log"] {
            let peer = Peer::new();
            arm(&peer.state).expect("arm");
            if history == "records" {
                fs::create_dir(peer.records()).expect("records");
            } else {
                fs::write(peer.log(), b"log").expect("log");
            }
            let diagnostic = refused(&peer.decide());
            assert!(
                diagnostic.contains("exists beside consensus history"),
                "{diagnostic}"
            );
            assert!(
                peer.token().is_file(),
                "{history}: the token stays for investigation"
            );
        }
    }

    #[test]
    fn a_malformed_token_refuses() {
        let nonempty = Peer::new();
        fs::write(nonempty.token(), b"x").expect("token");
        let linked = Peer::new();
        fs::write(linked.state.join("target"), b"").expect("target");
        std::os::unix::fs::symlink(linked.state.join("target"), linked.token()).expect("link");
        let directory = Peer::new();
        fs::create_dir(directory.token()).expect("token directory");
        for peer in [nonempty, linked, directory] {
            let diagnostic = refused(&peer.decide());
            assert!(diagnostic.contains("is not an empty regular first-boot token"));
            assert!(peer.token().symlink_metadata().is_ok(), "the token stays");
        }
    }

    #[test]
    fn the_reanchor_marker_starts_once_without_the_assertion() {
        let peer = Peer::new();
        fs::write(peer.reanchor(), b"").expect("marker");
        assert_eq!(chose(&peer.decide()), "[]");
        assert!(!peer.reanchor().exists(), "the marker is consumed");
        refused(&peer.decide());
        // A marker with content is not the operator's empty choice.
        fs::write(peer.reanchor(), b"yes").expect("marker");
        refused(&peer.decide());
    }
}
