//! What A+1 does only because of its time.
//!
//! The real A+1 has the time at which one seat proposes it, hours after A. In that block alias
//! leases end or renew themselves, and the bridge and the Parliament do what fell due since A. A
//! trial at the earliest time shows none of it. So `check` also tries the planned time and the
//! last possible one, and prints this list for each of them.
//!
//! Time triggers and pipeline triggers are not in the list: the preparation of the run refuses
//! every State in which one can still run.

use super::Result;
use iroha_core::{
    smartcontracts::isi::sccp::keepalive,
    state::{StorageReadOnly as _, WorldReadOnly},
};
use std::time::Duration;

/// What a view of 30 seconds, the longest one, leaves for one execution **and** its apply
/// (`specs/sumeragi.md` 8.2, L3, with the nominal values of the network).
///
/// Every new view makes a new block, so a seat that needs longer never ends in time.
const VIEW_ROOM: Duration = Duration::from_secs(12);

/// The longest execution. The trial does not measure the apply, so half of the room stays for it.
const LONGEST: Duration = Duration::from_secs(VIEW_ROOM.as_secs() / 2);

/// From here the operator is warned.
const SLOW: Duration = Duration::from_secs(3);

/// What a seat says between the part of `check` that needs much memory and its trials.
///
/// The first part runs on one seat after the other. The measured time is worth something only if
/// all four execute at once, because in `vote` they do so on one host.
pub(super) const TOGETHER: &str = "The part of `check` that needs much memory is over on this \
    seat. Start `check` on the next seat now. When all four seats show this text, press Return on \
    all four: the times below count only if all four execute at the same moment, because `vote` \
    does";

/// Records with which an alias renews its own lease.
const RENEWALS: &str = "sns/auto_renew/";

/// The duties of A+1 if its block time is `time`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Due {
    /// Alias leases that end before the block and are removed in it.
    aliases: usize,
    /// Alias leases that the block can renew. Whether one is due depends on its own terms.
    renewals: usize,
    /// What makes a seat refuse a first vote for a block that is too old.
    work: Vec<&'static str>,
    /// The longest age of such a block.
    limit: Duration,
}

impl Due {
    /// Read the duties from the State at A. `parent` is the time of A, `height` that of A+1.
    pub(super) fn read(
        world: &impl WorldReadOnly,
        parent: u64,
        height: u64,
        time: u64,
    ) -> Result<Self> {
        let at = |due: Option<u64>| due.is_some_and(|due| due <= time);
        let mut work = Vec::new();
        for (due, name) in [
            (
                at(keepalive::next_heartbeat_at_ms(world)),
                "the heartbeat of the bridge committee",
            ),
            (
                at(keepalive::next_reconciliation_at_ms(world)),
                "a reconciliation of the bridge",
            ),
            (
                at(keepalive::next_governance_at_ms(
                    world,
                    Some(parent),
                    height,
                )?),
                "work of the Parliament",
            ),
        ] {
            if due {
                work.push(name);
            }
        }
        // The rule of the consensus decides. The list above only names its parts.
        if work.is_empty() && keepalive::due(world, Some(parent), height, time)? {
            work.push("another duty");
        }
        Ok(Self {
            aliases: world
                .asset_definition_alias_bindings()
                .iter()
                .filter(|(_, binding)| binding.is_grace_expired_at(time))
                .count()
                + world
                    .contract_alias_bindings()
                    .iter()
                    .filter(|(_, binding)| binding.is_grace_expired_at(time))
                    .count(),
            renewals: world
                .smart_contract_state()
                .iter()
                .filter(|(key, _)| key.as_ref().starts_with(RENEWALS))
                .count(),
            work,
            limit: Duration::from_millis(keepalive::clock_parameters(world)?.due_work_max_lag_ms),
        })
    }

    /// No duty at all, for tests of the trial.
    #[cfg(test)]
    pub(super) const fn nothing() -> Self {
        Self {
            aliases: 0,
            renewals: 0,
            work: Vec::new(),
            limit: Duration::from_secs(60),
        }
    }

    /// The lines that the four operators compare.
    pub(super) fn lines(&self) -> Vec<String> {
        let work = if self.work.is_empty() {
            "nothing".to_owned()
        } else {
            self.work.join(", ")
        };
        vec![
            format!("  due by then       {work}"),
            format!("  alias renewals    {}", self.renewals),
            format!("  aliases that end  {}", self.aliases),
        ]
    }

    /// Refuse a block that the seats could not vote for in time. Returns a warning if it is close.
    ///
    /// `slowest` is all that a seat does before its vote: the execution, the context record and
    /// the FASTPQ source. Two rules hold together. This work must fit into the longest view. And
    /// if work is due, a seat gives no first vote for a block that is older than the limit when
    /// its execution ends. Half of that limit leaves room for a slower moment and for the way to the others.
    pub(super) fn fast_enough(&self, slowest: Duration) -> Result<Option<String>> {
        let took = format!(
            "the work before a vote for A+1 took {} ms here: the execution, the context record \
             and the FASTPQ source together",
            slowest.as_millis()
        );
        let late = !self.work.is_empty() && slowest > self.limit / 2;
        if slowest < LONGEST && !late {
            return Ok((slowest > SLOW).then(|| {
                format!(
                    "WARNING: {took}. From {} ms on `check` refuses. Stop everything else on \
                     this host before `vote`. Only use times measured on all four seats at the \
                     same moment.",
                    LONGEST.as_millis()
                )
            }));
        }
        let why = if late {
            format!(
                "Work is due then ({}), so no seat votes for a block that is older than {} seconds",
                self.work.join(", "),
                self.limit.as_secs()
            )
        } else {
            format!(
                "Each view makes a new block. The longest view leaves about {} seconds for the \
                 execution and the apply, and half of it is for the apply",
                VIEW_ROOM.as_secs()
            )
        };
        Err(format!(
            "{took}. {why}. If two seats are this slow, A+1 is never made. Do not start `vote`. \
             Find out why this host is slow. Repeat `check` and start the timed trials on all \
             four seats at the same moment."
        )
        .into())
    }
}

/// `2026-12-28T06:30:00Z` in Unix milliseconds. No other form is accepted.
pub(super) fn utc(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let form = b"0000-00-00T00:00:00Z";
    if bytes.len() != form.len()
        || bytes.iter().zip(form).any(|(found, wanted)| match wanted {
            b'0' => !found.is_ascii_digit(),
            sign => found != sign,
        })
    {
        return None;
    }
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + u64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if year < 1970 || !(1..=days).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    // Years that begin in March have their leap day last.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let day = year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    let day = day.checked_sub(719_468)?;
    Some((((day * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

/// The time in the form that [`utc`] reads. A part of a second is left out, so a printed end is
/// never later than the real one.
pub(super) fn utc_text(ms: u64) -> String {
    let seconds = ms / 1000;
    // Days since 1 March of the year 0, in periods of 400 years, which all have the same days.
    let days = seconds / 86_400 + 719_468;
    let (period, left) = (days / 146_097, days % 146_097);
    let years = (left - left / 1_460 + left / 36_524 - left / 146_096) / 365;
    let left = left - (365 * years + years / 4 - years / 100);
    let month = (5 * left + 2) / 153;
    let day = left - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!(
        "{:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        period * 400 + years + next,
        seconds / 3_600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn quiet() -> Due {
        Due::nothing()
    }

    #[test]
    fn the_planned_time_has_one_form() {
        for (text, wanted) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T00:00:00Z", 951_782_400_000),
            ("2026-12-24T23:59:59Z", 1_798_156_799_000),
            ("2100-03-01T00:00:00Z", 4_107_542_400_000),
        ] {
            assert_eq!(utc(text), Some(wanted), "{text}");
            assert_eq!(utc_text(wanted), text);
            assert_eq!(utc_text(wanted + 999), text);
        }
        for text in ["2027-01-01T00:00:00Z", "2028-02-29T12:34:56Z"] {
            assert_eq!(utc_text(utc(text).unwrap()), text);
        }
        for text in [
            "",
            "1798156799000",
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-00-01T00:00:00Z",
            "2026-12-00T00:00:00Z",
            "2026-12-24T24:00:00Z",
            "2026-12-24T23:59:59+09:00",
            "2026-12-24 23:59:59Z",
            "+026-12-24T23:59:59Z",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(utc(text), None, "{text}");
        }
    }

    /// Finding 2 of the review, and request 1 of `cut-source`: a slow seat is a danger without
    /// due work too.
    #[test]
    fn a_slow_execution_is_refused() {
        let seconds = Duration::from_secs;
        assert_eq!(quiet().fast_enough(seconds(3)).unwrap(), None);
        let almost = Duration::from_millis(5_999);
        let warning = quiet().fast_enough(almost).unwrap().unwrap();
        // The four seats synchronize at the start of the trials.
        assert!(TOGETHER.contains("When all four seats show this text, press Return on all four"));
        assert!(TOGETHER.contains("all four execute at the same moment"));
        // The seats have already started the trials. Do not repeat the startup prompt.
        assert!(!warning.contains("press Return"), "{warning}");
        for part in [
            "took 5999 ms",
            "From 6000 ms on `check` refuses",
            "all four seats at the same moment",
        ] {
            assert!(warning.contains(part), "{warning}");
        }
        // The apply is not measured, and it must fit into the same view.
        for slow in [6, 13] {
            let reason = quiet().fast_enough(seconds(slow)).unwrap_err().to_string();
            assert!(!reason.contains("press Return"), "{reason}");
            for part in [
                "longest view",
                &format!("took {slow}000 ms"),
                "never made",
                "all four seats at the same moment",
            ] {
                assert!(reason.contains(part), "{reason}");
            }
        }
        // A network can set a limit for due work that is shorter than the room of a view.
        let late = Due {
            work: vec!["the heartbeat of the bridge committee"],
            limit: seconds(8),
            ..quiet()
        };
        assert!(late.fast_enough(seconds(4)).unwrap().is_some());
        let reason = late.fast_enough(seconds(5)).unwrap_err().to_string();
        for part in ["took 5000 ms", "older than 8 seconds", "heartbeat"] {
            assert!(reason.contains(part), "{reason}");
        }
        assert!(late.fast_enough(seconds(13)).is_err());
        assert_ne!(late.lines(), quiet().lines());
    }
}
