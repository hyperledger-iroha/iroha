//! What the operator can see of the consensus code: a log file and the last reports.
//!
//! The driver, the executor and the network write their reasons with `iroha_logger`, for example
//! why a block got no vote. In this program they go to `vote.log` in RUN, which only the account
//! of the seat can read. The types of this tree that hold a private key print a placeholder
//! instead of it, so no line holds a key. The lines do hold the private addresses of the seats.
//!
//! [`Watch`] also counts what the driver reports about this seat and the others, so that the
//! screen shows it. A second signature of a validator is such a report.

use super::Result;
use iroha_core::sumeragi::{
    driver::{FrameLimitExceeded, Worker, traits::Observer},
    node::LogObserver,
};
use iroha_fs::PrivateDirectory;
use iroha_sumeragi::{
    api::{HaltReason, LocalFault},
    message::Evidence,
};
use std::{
    io::{self, Write},
    sync::Mutex,
};
use tracing_subscriber::filter::LevelFilter;

pub(super) const LOG: &str = "vote.log";
/// The disk belongs to four seats. A run needs a small part of this.
const LOG_LIMIT: u64 = 1 << 30;

/// Send every line of the consensus code from here on to `vote.log` in RUN.
pub(super) fn log_into(run: &PrivateDirectory) -> Result<()> {
    let refused = |error: &dyn std::fmt::Display| format!("cannot write {LOG} in RUN: {error}");
    let file = run.open_append(LOG).map_err(|error| refused(&error))?;
    let used = file.metadata().map_err(|error| refused(&error))?.len();
    tracing_subscriber::fmt()
        .with_max_level(LevelFilter::INFO)
        .with_ansi(false)
        .with_writer(Mutex::new(Bounded {
            file,
            left: LOG_LIMIT.saturating_sub(used),
        }))
        .try_init()
        .map_err(|error| refused(&error))?;
    diagnostic!("The log of this run is {}.", run.path().join(LOG).display());
    Ok(())
}

/// A file that takes a limited number of bytes. A full log or a full disk never stops a seat.
struct Bounded<W> {
    file: W,
    left: u64,
}

impl<W: Write> Write for Bounded<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if length > self.left {
            if self.left > 0 {
                self.left = 0;
                let _ = self
                    .file
                    .write_all(b"the log has reached its limit and ends here\n");
            }
            return Ok(bytes.len());
        }
        self.left -= length;
        let _ = self.file.write_all(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = self.file.flush();
        Ok(())
    }
}

#[derive(Default)]
struct Seen {
    faults: u64,
    evidence: u64,
    /// Proposals with a transaction of earlier choices, as far as this seat can tell.
    old: u64,
    last: String,
}

/// The driver reports a block that this seat cannot execute as a fault here. After a replacement
/// of the choices the usual reason is an old block without a certificate.
const OLD_BLOCK: &str = "a proposal was not executed here. After a replacement of the signed \
    choices that is expected: it carries a transaction of the earlier choices and has no \
    certificate. Nothing is wrong. This view ends without a block, and the next proposer takes a \
    transaction of the present choices. The log gives the reason: look at it only if it is \
    another one or if this line goes on";

/// The reports of the driver, for the screen. Its calls come from the threads of the driver, so
/// it only keeps them. The loop of `vote` prints them.
#[derive(Default)]
pub(super) struct Watch {
    seen: Mutex<Seen>,
    /// The present choices replace earlier ones.
    replaces: bool,
}

impl Watch {
    pub(super) fn new(replaces: bool) -> Self {
        Self {
            seen: Mutex::default(),
            replaces,
        }
    }

    fn note(&self, change: impl FnOnce(&mut Seen)) {
        // A thread that panicked in here left only a text behind.
        change(
            &mut self
                .seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }

    /// The counts and the last report, or nothing if there was none.
    pub(super) fn line(&self) -> Option<String> {
        let mut line = None;
        self.note(|seen| {
            if !seen.last.is_empty() {
                line = Some(format!(
                    "{} faults here, {} reports about signatures of others. Last: {}",
                    seen.faults, seen.evidence, seen.last
                ));
            }
            if seen.old > 0 {
                let old = format!("NOTE, {} times: {OLD_BLOCK}", seen.old);
                line = Some(match line.take() {
                    Some(report) => format!("{report}. {old}"),
                    None => old,
                });
            }
        });
        line
    }
}

/// One sentence about a signature that should not exist. The log holds all of it.
fn sentence(evidence: &Evidence) -> String {
    let twice = |who: &dyn std::fmt::Display, what: &str, height: u64, view: u64| {
        format!(
            "DOUBLE SIGNATURE: member {who} of the committee, counted from 0, signed two {what} \
             at height {height} in view {view}. Its key signs at a second place"
        )
    };
    match evidence {
        Evidence::ProposalEquivocation(one, _) => {
            twice(&one.header.proposer, "proposals", one.height, one.view)
        }
        Evidence::VoteEquivocation(one, _) => twice(&one.signer, "votes", one.height, one.view),
        Evidence::TimeoutEquivocation(one, _) => {
            twice(&one.signer, "timeouts", one.height, one.view)
        }
        Evidence::InvalidProposal { proposal, defect } => format!(
            "an invalid proposal at height {} in view {}: {defect:?}",
            proposal.height, proposal.view
        ),
        Evidence::ConflictingCertificates(one, _) => format!(
            "TWO CERTIFICATES for different blocks at height {}. Stop all four seats and keep \
             every file",
            one.height
        ),
    }
}

impl Observer for Watch {
    fn evidence(&self, evidence: &Evidence) {
        LogObserver.evidence(evidence);
        self.note(|seen| {
            seen.evidence += 1;
            seen.last = sentence(evidence);
        });
    }

    fn fault(&self, fault: &LocalFault) {
        LogObserver.fault(fault);
        self.note(|seen| {
            if self.replaces && matches!(fault, LocalFault::ExecutorFailed { .. }) {
                seen.old += 1;
                return;
            }
            seen.faults += 1;
            seen.last = format!("this seat reports {fault:?}");
        });
    }

    fn halt(&self, reason: &HaltReason) {
        LogObserver.halt(reason);
        self.note(|seen| {
            seen.faults += 1;
            seen.last = format!("this seat halted: {reason:?}");
        });
    }

    fn stopped(&self, worker: Worker) {
        LogObserver.stopped(worker);
        self.note(|seen| {
            seen.faults += 1;
            seen.last = format!("a thread of this seat stopped: {worker:?}");
        });
    }

    fn finished(&self) {
        LogObserver.finished();
    }

    fn frame_limit(&self, exceeded: &FrameLimitExceeded) {
        LogObserver.frame_limit(exceeded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};

    /// A seat that signs twice, or a fault here, reaches the screen.
    #[test]
    fn a_report_of_the_driver_reaches_the_screen() {
        let watch = Watch::default();
        assert_eq!(watch.line(), None);
        watch.fault(&LocalFault::RecordMissing);
        watch.halt(&HaltReason::SafetyRecordInconsistent);
        let line = watch.line().unwrap();
        assert!(line.starts_with("2 faults here, 0 reports"), "{line}");
        assert!(line.contains("SafetyRecordInconsistent"), "{line}");
    }

    /// Only after a replacement can an old proposal be the reason, and then the screen says that
    /// nothing is wrong. Every other report stays a fault.
    #[test]
    fn an_old_proposal_after_a_replacement_is_no_fault() {
        let failed = LocalFault::ExecutorFailed { height: 11 };
        let watch = Watch::new(true);
        watch.fault(&failed);
        watch.fault(&failed);
        let line = watch.line().unwrap();
        assert!(
            line.starts_with("NOTE, 2 times: a proposal was not executed"),
            "{line}"
        );
        assert!(line.contains("Nothing is wrong"), "{line}");
        watch.fault(&LocalFault::RecordMissing);
        let line = watch.line().unwrap();
        assert!(line.starts_with("1 faults here, 0 reports"), "{line}");
        assert!(line.contains("RecordMissing. NOTE, 2 times"), "{line}");

        let watch = Watch::new(false);
        watch.fault(&failed);
        let line = watch.line().unwrap();
        assert!(line.starts_with("1 faults here, 0 reports"), "{line}");
        assert!(line.contains("ExecutorFailed"), "{line}");
    }

    /// The log never stops a seat: it ends at its limit, and a full disk is no error.
    #[test]
    fn the_log_ends_at_its_limit_and_reports_no_error() {
        let mut log = Bounded {
            file: Vec::new(),
            left: 6,
        };
        for line in ["one\n", "two\n", "3\n"] {
            assert_eq!(log.write(line.as_bytes()).unwrap(), line.len());
        }
        let text = String::from_utf8(log.file).unwrap();
        assert_eq!(text, "one\nthe log has reached its limit and ends here\n");

        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("no space"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("no space"))
            }
        }
        let mut log = Bounded {
            file: Full,
            left: 100,
        };
        assert_eq!(log.write(b"line").unwrap(), 4);
        log.flush().unwrap();
    }

    /// The log takes `Debug` texts. No type that holds a private key prints it.
    #[test]
    fn a_printed_key_is_a_placeholder() {
        for algorithm in [Algorithm::BlsNormal, Algorithm::Ed25519] {
            let pair = KeyPair::from_seed(vec![31; 32], algorithm);
            let exposed = ExposedPrivateKey(pair.private_key().clone());
            let secret = exposed.to_string();
            for text in [
                format!("{pair:?} {:?}", pair.private_key()),
                format!("{exposed:?}"),
            ] {
                assert!(!text.contains(&secret), "a key was printed");
                assert!(
                    !text.contains(&secret[secret.len() - 32..]),
                    "a key was printed"
                );
            }
        }
    }
}
