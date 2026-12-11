//! Darwin resident-memory sampling for the receiver repair profile.

use eyre::{Result, WrapErr as _, ensure, eyre};
use std::{
    collections::BTreeSet,
    mem::MaybeUninit,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(super) const RSS_LIMIT: u64 = 8 * 1024 * 1024 * 1024;
pub(super) const INTERVAL: Duration = Duration::from_millis(250);
const MAX_SAMPLE_GAP: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Identity {
    pub(super) peer: String,
    pub(super) role: &'static str,
    pub(super) pid: u32,
    pub(super) run: usize,
}

#[derive(Clone, Copy, Debug)]
struct Reading {
    at: Instant,
    pid: u32,
    start_sec: u64,
    start_usec: u64,
    rss_bytes: u64,
}

/// Read a single PID's current resident bytes and process birth time together.
#[allow(
    unsafe_code,
    reason = "libproc writes the typed Darwin task and PID record"
)]
fn read_process(pid: u32) -> Result<Reading> {
    ensure!(pid > 0, "missing daemon PID");
    let size = i32::try_from(size_of::<libc::proc_taskallinfo>())?;
    let mut info = MaybeUninit::<libc::proc_taskallinfo>::zeroed();
    // SAFETY: the output pointer owns size bytes of the exact struct for this
    // flavor. libproc neither retains it nor writes beyond the supplied size.
    let copied = unsafe {
        libc::proc_pidinfo(
            pid.try_into()?,
            libc::PROC_PIDTASKALLINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    ensure!(
        copied > 0,
        "cannot sample PID {pid}: {}",
        std::io::Error::last_os_error()
    );
    ensure!(
        copied == size,
        "short proc_pidinfo record for PID {pid}: {copied}/{size}"
    );
    // SAFETY: libproc reported a complete proc_taskallinfo record.
    let info = unsafe { info.assume_init() };
    let bsd = info.pbsd;
    ensure!(
        bsd.pbi_pid == pid
            && bsd.pbi_status != libc::SZOMB
            && bsd.pbi_start_tvsec > 0
            && bsd.pbi_start_tvusec < 1_000_000,
        "invalid or exited process for PID {pid}: observed PID {}, status {}, start {}.{}",
        bsd.pbi_pid,
        bsd.pbi_status,
        bsd.pbi_start_tvsec,
        bsd.pbi_start_tvusec
    );
    Ok(Reading {
        at: Instant::now(),
        pid: bsd.pbi_pid,
        start_sec: bsd.pbi_start_tvsec,
        start_usec: bsd.pbi_start_tvusec,
        // Same KiB truncation as Darwin ps -o rss=, converted back to bytes.
        rss_bytes: info.ptinfo.pti_resident_size / 1024 * 1024,
    })
}

struct Sampler<'a> {
    phase: &'a str,
    ids: &'a [Identity],
    start: Instant,
    rounds: Vec<Vec<Reading>>,
}

impl Sampler<'_> {
    fn sample(&mut self) -> Result<()> {
        let began = Instant::now();
        let readings = self
            .ids
            .iter()
            .map(|id| read_process(id.pid))
            .collect::<Result<Vec<_>>>()
            .wrap_err_with(|| {
                format!(
                    "RSS collection during {} after {:?} for {:?}",
                    self.phase,
                    began.elapsed(),
                    self.ids
                )
            })?;
        let duration = began.elapsed();
        self.validate(&readings, duration)?;
        self.rounds.push(readings);
        Ok(())
    }

    fn validate(&self, readings: &[Reading], duration: Duration) -> Result<()> {
        ensure!(
            readings.len() == self.ids.len(),
            "incomplete RSS sample during {} for {:?}",
            self.phase,
            self.ids
        );
        for (i, (id, value)) in self.ids.iter().zip(readings).enumerate() {
            ensure!(
                value.pid == id.pid && value.rss_bytes > 0 && value.rss_bytes <= RSS_LIMIT,
                "invalid RSS during {} for {id:?}: observed PID {}, RSS {} bytes, limit {RSS_LIMIT}, collection {duration:?}",
                self.phase,
                value.pid,
                value.rss_bytes
            );
            if let Some(previous) = self.rounds.last() {
                let prev = previous[i];
                ensure!(
                    (value.start_sec, value.start_usec) == (prev.start_sec, prev.start_usec),
                    "PID lifetime changed during {} for {id:?}: {}.{} to {}.{}",
                    self.phase,
                    prev.start_sec,
                    prev.start_usec,
                    value.start_sec,
                    value.start_usec
                );
                let gap = value
                    .at
                    .checked_duration_since(prev.at)
                    .ok_or_else(|| eyre!("non-monotonic RSS sample for {id:?}"))?;
                ensure!(
                    gap <= MAX_SAMPLE_GAP,
                    "RSS sampling gap exceeded one second during {} for PID {}: gap {gap:?}, collection {duration:?}, sample {}, PIDs {:?}",
                    self.phase,
                    id.pid,
                    self.rounds.len(),
                    self.ids
                );
            }
        }
        // A long first collection has no preceding round. On later rounds the
        // per-PID checks above report the actual observed gap first.
        ensure!(
            duration <= MAX_SAMPLE_GAP,
            "RSS collection took {duration:?} during {} at sample {} for PIDs {:?}",
            self.phase,
            self.rounds.len(),
            self.ids
        );
        Ok(())
    }

    /// Emit receipts after the worker joins so printing never delays its next query.
    fn report(&self) {
        for (index, readings) in self.rounds.iter().enumerate() {
            for (id, reading) in self.ids.iter().zip(readings) {
                eprintln!(
                    "RS16_REPAIR_RSS phase={} sample={index} elapsed_ms={} peer={} role={} pid={} run={} start_sec={} start_usec={} rss_bytes={}",
                    self.phase,
                    reading.at.duration_since(self.start).as_millis(),
                    id.peer,
                    id.role,
                    id.pid,
                    id.run,
                    reading.start_sec,
                    reading.start_usec,
                    reading.rss_bytes
                );
            }
        }
        for (i, id) in self.ids.iter().enumerate() {
            if let Some(peak) = self.rounds.iter().map(|round| round[i].rss_bytes).max() {
                eprintln!(
                    "RS16_REPAIR_PEAK phase={} peer={} role={} pid={} run={} samples={} observed_peak_bytes={}",
                    self.phase,
                    id.peer,
                    id.role,
                    id.pid,
                    id.run,
                    self.rounds.len(),
                    peak
                );
            }
        }
    }
}

/// Sample both boundaries and the original 250 ms clock grid. Skip elapsed grid
/// points after a delayed read, always validating the actual elapsed time per PID.
pub(super) fn sample_during<T>(
    phase: &str,
    ids: &[Identity],
    body: impl FnOnce() -> Result<T>,
) -> Result<T> {
    ensure!(
        !ids.is_empty() && ids.iter().map(|id| id.pid).collect::<BTreeSet<_>>().len() == ids.len(),
        "missing or duplicate RSS process identity during {phase}: {ids:?}"
    );
    let mut sampler = Sampler {
        phase,
        ids,
        start: Instant::now(),
        rounds: Vec::new(),
    };
    sampler.sample()?;
    let result = thread::scope(|scope| -> Result<T> {
        let (stop, done) = mpsc::channel::<()>();
        let active = &mut sampler;
        let worker = scope.spawn(move || -> Result<()> {
            let mut tick = active.start + INTERVAL;
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                done.recv_timeout(tick.saturating_duration_since(Instant::now()))
            {
                active.sample()?;
                let now = Instant::now();
                while tick <= now {
                    tick += INTERVAL;
                }
            }
            active.sample()
        });
        let outcome = body();
        drop(stop);
        worker
            .join()
            .map_err(|_| eyre!("resource sampler panicked"))??;
        outcome
    });
    sampler.report();
    let outcome = result?;
    ensure!(
        sampler.rounds.len() >= 2,
        "missing boundary RSS samples for {ids:?}"
    );
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn control(pid: u32) -> Identity {
        Identity {
            peer: "control".into(),
            role: "control",
            pid,
            run: 1,
        }
    }

    #[test]
    fn rss_rejects_incomplete_or_substituted_process_samples() -> Result<()> {
        let ids = [control(13), control(19)];
        let at = Instant::now();
        let original = ids
            .iter()
            .map(|id| Reading {
                at,
                pid: id.pid,
                start_sec: 5,
                start_usec: 4,
                rss_bytes: RSS_LIMIT,
            })
            .collect::<Vec<_>>();
        let sampler = Sampler {
            phase: "control",
            ids: &ids,
            start: at,
            rounds: vec![original.clone()],
        };
        sampler.validate(&original, Duration::ZERO)?;
        assert!(sampler.validate(&original[..1], Duration::ZERO).is_err());
        for change in [
            |r: &mut Reading| r.pid = 19,
            |r: &mut Reading| r.start_sec += 1,
            |r: &mut Reading| r.start_usec += 1,
            |r: &mut Reading| r.rss_bytes = 0,
            |r: &mut Reading| r.rss_bytes = RSS_LIMIT + 1024,
        ] {
            let mut changed = original.clone();
            change(&mut changed[0]);
            assert!(sampler.validate(&changed, Duration::ZERO).is_err());
        }
        assert!(sample_during("duplicate", &[control(1), control(1)], || Ok(())).is_err());
        assert!(sample_during("empty", &[], || Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn sampler_reads_the_current_process_and_refuses_a_stalled_interval() -> Result<()> {
        let ids = [control(std::process::id())];
        sample_during("control", &ids, || {
            thread::sleep(INTERVAL * 2);
            Ok(())
        })?;
        let current = read_process(ids[0].pid)?;
        let sampler = Sampler {
            phase: "stalled",
            ids: &ids,
            start: current.at,
            rounds: vec![vec![current]],
        };
        let at_limit = Reading {
            at: current.at + MAX_SAMPLE_GAP,
            ..current
        };
        sampler.validate(&[at_limit], Duration::ZERO)?;
        let over = Reading {
            at: at_limit.at + Duration::from_nanos(1),
            ..current
        };
        let message = sampler
            .validate(&[over], Duration::ZERO)
            .unwrap_err()
            .to_string();
        assert!(message.contains("1.000000001s") && message.contains(&ids[0].pid.to_string()));
        assert!(
            sampler
                .validate(&[current], MAX_SAMPLE_GAP + Duration::from_nanos(1))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn darwin_native_sample_matches_ps_for_a_live_child_and_refuses_its_exit() -> Result<()> {
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let pid = child.id();
        let result = (|| -> Result<()> {
            // Allow the new child to finish loading before bracketing ps with stable RSS.
            for _ in 0..10 {
                let before = read_process(pid)?;
                let ps = Command::new("/bin/ps")
                    .args(["-p", &pid.to_string(), "-o", "pid=,rss="])
                    .output()?;
                let after = read_process(pid)?;
                if before.rss_bytes == 0 || before.rss_bytes != after.rss_bytes {
                    continue;
                }
                ensure!(ps.status.success());
                let row = std::str::from_utf8(&ps.stdout)?
                    .split_ascii_whitespace()
                    .collect::<Vec<_>>();
                ensure!(
                    row.len() == 2
                        && row[0].parse::<u32>()? == pid
                        && row[1].parse::<u64>()?.checked_mul(1024) == Some(after.rss_bytes)
                );
                return Ok(());
            }
            Err(eyre!("no stable bracketing RSS observation"))
        })();
        drop(child.stdin.take());
        child.wait()?;
        result?;
        assert!(read_process(pid).is_err());
        Ok(())
    }
}
