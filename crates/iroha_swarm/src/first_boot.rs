//! The Sumeragi first-boot rule of a `data_dir` validator's Compose launcher (Sumeragi spec §7.4
//! record provenance), the rule the generated localnet `start.sh` applies.
//!
//! `--sumeragi-assert-fresh-key` tells a node that its consensus key never signed for the chain.
//! Missing history never authorizes it: a validator whose safety records and installation log
//! were lost while its key survived may already have signed. The bundle generator arms each
//! validator with an empty one-shot token in its `state/` directory, and the launcher asserts
//! freshness only by consuming that token before any history exists.

/// One-shot first-boot token in a validator's state directory, written by the bundle generator.
pub(crate) const FIRST_BOOT_TOKEN: &str = "sumeragi-first-boot";

/// One-shot operator choice in a validator's state directory: start once without history and
/// without asserting freshness, so the key anchors through probes (Sumeragi §7.4 R2).
pub(crate) const REANCHOR_MARKER: &str = "sumeragi-reanchor";

/// Plain POSIX shell commands, ending in `&& `, that set `FRESH_KEY` to
/// `--sumeragi-assert-fresh-key` or to the empty string, or exit 1 after a diagnostic.
///
/// The arguments are portable paths without shell metacharacters (the caller validates them),
/// so they are not quoted, and the text holds no double quote: Compose needs only its `$`
/// doubled. The branches are those of the generated localnet `start.sh`:
///
/// - a first-boot token (an empty regular file) and no history (records or installation log):
///   the token is removed and synced before the launch, and freshness is asserted, once;
/// - a token beside history, or a token that is not an empty regular file: refuse, keep it;
/// - history and no token: start without the assertion;
/// - no history and no token: refuse with the two choices, unless the operator created the
///   empty re-anchor marker, which is consumed and starts the node without the assertion.
pub(crate) fn start_decision(state_dir: &str, records: &str, log: &str) -> String {
    let token = format!("{state_dir}/{FIRST_BOOT_TOKEN}");
    let reanchor = format!("{state_dir}/{REANCHOR_MARKER}");
    format!(
        "FRESH_KEY= && HISTORY=0 && \
         if [ -e {records} ] || [ -L {records} ] || [ -e {log} ] || [ -L {log} ]; \
         then HISTORY=1; fi && \
         if [ -e {token} ] || [ -L {token} ]; then \
         if [ -L {token} ] || [ ! -f {token} ] || [ -s {token} ] || [ $HISTORY = 1 ]; then \
         printf '%s\\n' 'first-boot token {token} is not an empty regular file or exists beside \
         consensus history ({records}, {log}): the key may have signed, so freshness is not \
         asserted; investigate, then remove the token. Refusing to start' >&2; exit 1; fi; \
         rm -f {token} && sync && FRESH_KEY=--sumeragi-assert-fresh-key; \
         elif [ $HISTORY = 0 ]; then \
         if [ -f {reanchor} ] && [ ! -L {reanchor} ] && [ ! -s {reanchor} ]; then \
         rm -f {reanchor} && sync; else \
         printf '%s\\n' 'no Sumeragi safety records ({records}), no installation log ({log}) \
         and no first-boot token: the consensus key may already have signed, and missing \
         history never asserts freshness. Choose one: (1) quarantine and re-anchor the same \
         key: create the empty file {reanchor} and start again; the node starts without \
         --sumeragi-assert-fresh-key and signs only after 2f + 1 other running validators \
         anchor it (Sumeragi spec 7.4 R2); (2) rotate the key: configure a new registered key, \
         or regenerate this network. Refusing to start' >&2; exit 1; fi; fi && "
    )
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Output,
    };

    use super::*;

    const ASSERT: &str = "--sumeragi-assert-fresh-key";

    struct Peer {
        state: PathBuf,
    }

    impl Peer {
        fn new(label: &str) -> Self {
            let state = std::env::temp_dir().join(format!(
                "iroha_swarm_first_boot_{label}_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("system time after the epoch")
                    .as_nanos()
            ));
            fs::create_dir_all(&state).expect("state directory");
            Self { state }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.state.join(name)
        }

        fn text(path: &Path) -> &str {
            path.to_str().expect("UTF-8 temporary path")
        }

        fn decide(&self) -> Output {
            let records = self.path("kura-sumeragi-records");
            let log = self.path("kura-sumeragi-installation.log");
            let decision = start_decision(
                Self::text(&self.state),
                Self::text(&records),
                Self::text(&log),
            );
            assert!(!decision.contains('"'), "Compose escapes only `$`");
            std::process::Command::new("sh")
                .arg("-eu")
                .arg("-c")
                .arg(format!("{decision}printf '[%s]' $FRESH_KEY"))
                .output()
                .expect("run the start decision")
        }
    }

    impl Drop for Peer {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.state);
        }
    }

    fn chose(output: &Output) -> String {
        assert!(
            output.status.success(),
            "the decision refused: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout.clone()).expect("UTF-8 decision")
    }

    fn refused(output: &Output) -> String {
        assert!(!output.status.success(), "the decision started the node");
        assert!(!String::from_utf8_lossy(&output.stdout).contains(ASSERT));
        String::from_utf8(output.stderr.clone()).expect("UTF-8 diagnostic")
    }

    #[test]
    fn missing_history_alone_never_asserts_freshness_and_names_both_choices() {
        let peer = Peer::new("missing");
        let diagnostic = refused(&peer.decide());
        for expected in [
            "missing history never asserts freshness",
            "quarantine and re-anchor the same key",
            "rotate the key",
            Peer::text(&peer.path(REANCHOR_MARKER)),
        ] {
            assert!(diagnostic.contains(expected), "{diagnostic}");
        }
    }

    #[test]
    fn the_first_boot_token_is_consumed_exactly_once() {
        let peer = Peer::new("once");
        fs::write(peer.path(FIRST_BOOT_TOKEN), b"").expect("token");
        assert_eq!(chose(&peer.decide()), format!("[{ASSERT}]"));
        assert!(!peer.path(FIRST_BOOT_TOKEN).exists());
        let diagnostic = refused(&peer.decide());
        assert!(diagnostic.contains("quarantine") && diagnostic.contains("rotate"));
    }

    #[test]
    fn history_starts_without_the_assertion_and_a_token_beside_it_refuses() {
        let peer = Peer::new("history");
        fs::create_dir(peer.path("kura-sumeragi-records")).expect("records");
        assert_eq!(chose(&peer.decide()), "[]");
        fs::write(peer.path(FIRST_BOOT_TOKEN), b"").expect("token");
        assert!(refused(&peer.decide()).contains("exists beside"));
        assert!(peer.path(FIRST_BOOT_TOKEN).is_file(), "the token stays");
        fs::remove_dir(peer.path("kura-sumeragi-records")).expect("remove records");
        fs::write(peer.path("kura-sumeragi-installation.log"), b"log").expect("log");
        assert!(refused(&peer.decide()).contains("exists beside"));
        fs::remove_file(peer.path(FIRST_BOOT_TOKEN)).expect("remove token");
        assert_eq!(chose(&peer.decide()), "[]");
    }

    #[test]
    fn malformed_tokens_and_markers_refuse() {
        let peer = Peer::new("malformed");
        fs::write(peer.path(FIRST_BOOT_TOKEN), b"x").expect("token");
        assert!(refused(&peer.decide()).contains("is not an empty regular file"));
        fs::remove_file(peer.path(FIRST_BOOT_TOKEN)).expect("remove token");
        fs::create_dir(peer.path(FIRST_BOOT_TOKEN)).expect("token directory");
        refused(&peer.decide());
        fs::remove_dir(peer.path(FIRST_BOOT_TOKEN)).expect("remove token directory");
        fs::write(peer.path(REANCHOR_MARKER), b"yes").expect("marker");
        refused(&peer.decide());
    }

    #[test]
    fn the_reanchor_marker_starts_once_without_the_assertion() {
        let peer = Peer::new("reanchor");
        fs::write(peer.path(REANCHOR_MARKER), b"").expect("marker");
        assert_eq!(chose(&peer.decide()), "[]");
        assert!(!peer.path(REANCHOR_MARKER).exists());
        refused(&peer.decide());
    }
}
