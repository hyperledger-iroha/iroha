//! Follow one rendition's closed CMAF fragments: sign, bundle, deliver and report each of them.

use super::{
    delivery::{Bell, Notice, run_worker},
    publication::{Hold, MAX_BACKLOG, PublicationOptions, PublisherJournal, Resume},
    *,
};
use crate::commands::da_common::{clock_difference, is_wrong_clock};
use sorafs_car::taikai_cmaf::CmafInit;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Instant, SystemTime},
};

impl Run for IngestWatchArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        eyre::ensure!(
            self.segment_duration != 0,
            "--segment-duration must be greater than zero"
        );
        eyre::ensure!(
            (1..=MAX_BACKLOG).contains(&self.max_backlog),
            "--max-backlog must be between 1 and {MAX_BACKLOG}"
        );
        // An encoder may retire the entire source directory between attempts.
        // A signed fragment contains all bytes needed to complete it.
        let source_dir = match self.source_dir.canonicalize() {
            Ok(dir) if dir.is_dir() => Some(dir),
            Ok(_) => return Err(eyre!("expected a source directory")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };
        let options = PublicationOptions::new(&self)?;
        let layout = IngestOutputLayout::new(self.output_root.clone().or_else(|| {
            self.stream_transaction_hash.map(|hash| {
                PathBuf::from("artifacts/taikai")
                    .join(if self.publish_da {
                        "published"
                    } else {
                        "signed"
                    })
                    .join(hash.to_string())
            })
        }))?;
        let config = context.config().clone();
        let journal = Arc::new(PublisherJournal::open(&options, &config, &layout)?);
        let poll = Duration::from_millis(self.poll_interval_ms.max(10));
        // A watcher that outlived its parent finishes first. Two of them would report twice.
        let mut lease = journal.try_rendition_lease(&options.rendition)?;
        if lease.is_none() {
            context.println(format_args!(
                "another watcher already publishes rendition `{}`, waiting for it to end",
                self.rendition_id
            ))?;
        }
        while lease.is_none() {
            thread::sleep(poll);
            lease = journal.try_rendition_lease(&options.rendition)?;
        }
        let operators = journal.targets.len();
        let quorum = self.min_operators.unwrap_or(operators);
        eyre::ensure!(
            quorum <= operators && (quorum > 0 || operators == 0),
            "--min-operators must be between 1 and {operators}, the number of listed operators"
        );
        let Resume {
            last,
            pts,
            unrecorded,
        } = journal.resume(&options)?;
        let source_dir = match source_dir {
            Some(dir) => dir,
            None if !unrecorded.is_empty() => std::path::absolute(&self.source_dir)?,
            None => {
                return Err(eyre!(
                    "missing source directory `{}`",
                    self.source_dir.display()
                ));
            }
        };
        let log = self
            .summary_out
            .as_deref()
            .map(IngestSummaryLog::create)
            .transpose()?;
        let clients: Vec<_> = journal
            .publishers(&config)?
            .into_iter()
            .map(Arc::new)
            .collect();
        compare_clocks(&clients, context)?;
        context.println(format_args!(
            "Taikai ingest watcher source=`{}` output=`{}` duration={}µs preset={}",
            source_dir.display(),
            layout.root.display(),
            self.segment_duration,
            self.ladder_preset
                .as_deref()
                .unwrap_or("<manual configuration>")
        ))?;
        if self.stream_transaction_hash.is_none() {
            context.println(
                "Offline draft only. Supply --stream-transaction-hash to sign for a paid stream.",
            )?;
        }
        let mut waiting = VecDeque::new();
        for sequence in unrecorded {
            let signed = journal.reopen(&options, &layout, sequence)?;
            let policy = signed.retention();
            context.println(format_args!(
                "Resuming DA sequence {sequence} with its signed retention policy (hot={}s cold={}s replicas={} storage={:?} tag={:?}). Retention flags apply to new segments only.",
                policy.hot_retention_secs,
                policy.cold_retention_secs,
                policy.required_replicas,
                policy.storage_class,
                policy.governance_tag.0,
            ))?;
            waiting.push_back(journal.bundle(&signed, &layout)?);
        }
        let bell = Arc::new(Bell::default());
        let (sender, inbox) = channel();
        let mut watch = Watch {
            matcher: ExtensionMatcher::new(&self.match_ext)?,
            anchors: DriftAnchors::new(pts)?,
            args: &self,
            options: &options,
            journal: &journal,
            layout: &layout,
            config: &config,
            source_dir,
            quorum,
            poll,
            bell: &bell,
            inbox,
            log,
            last,
            signed_at: SystemTime::now(),
            misplaced: Misplaced::LookAt(Instant::now()),
            looked: Duration::ZERO,
            found: BTreeSet::new(),
            held: None,
            clock: MediaClock::default(),
            waiting,
            waiting_since: Instant::now(),
            recorded: 0,
            retrying: BTreeMap::new(),
            stopped: BTreeMap::new(),
        };
        let workers: Vec<_> = (0..)
            .zip(clients)
            .map(|(index, client)| {
                let (journal, bell, sender) =
                    (Arc::clone(&journal), Arc::clone(&bell), sender.clone());
                thread::spawn(move || run_worker(&journal, index, &*client, poll, &bell, &sender))
            })
            .collect();
        {
            // Release the workers on every exit, including a panic.
            let _stop = StopOnExit(&bell);
            watch.follow(context)?;
        }
        // The next watcher repeats an unfinished request from the journal. Waiting here for an
        // operator that does not answer would hold back the live picture.
        if !self.more_follows {
            for worker in workers {
                if let Err(panic) = worker.join() {
                    std::panic::resume_unwind(panic);
                }
            }
        }
        drop(lease);
        context.println("ingest watcher completed requested workload")?;
        Ok(())
    }
}

/// Refuse to sign with a wrong clock. Every fragment carries the time of its signature for good,
/// and operators do not accept one from their future. The clock is right if one operator agrees.
fn compare_clocks<C: RunContext>(clients: &[Arc<DaPublisher>], context: &mut C) -> Result<()> {
    let (sender, leads) = channel();
    for client in clients {
        let (client, sender) = (Arc::clone(client), sender.clone());
        thread::spawn(move || {
            let _ = sender.send((client.origin(), client.clock_lead()));
        });
    }
    drop(sender);
    let (mut wrong, mut silent) = (Vec::new(), Vec::new());
    for (origin, lead) in &leads {
        match lead {
            Some(lead) if !is_wrong_clock(lead) => return Ok(()),
            Some(lead) => wrong.push((lead, origin)),
            None => silent.push(origin),
        }
    }
    if let Some((lead, _)) = wrong.first() {
        let origins: Vec<_> = wrong.iter().map(|(_, origin)| origin.as_str()).collect();
        // If only one operator answers, its own clock may be the wrong one.
        let unknown = if silent.is_empty() {
            String::new()
        } else {
            format!(" No answer came from {}.", silent.join(", "))
        };
        eyre::bail!(
            "the clock of this computer is {} the clocks of the operators that answered ({}).{unknown} Every fragment carries the time of its signature, so nothing was signed. Correct the clock and run the same command again",
            clock_difference(*lead),
            origins.join(", ")
        );
    }
    if !clients.is_empty() {
        context.println(
            "warning: no operator answers yet, so the clock of this computer could not be compared. Fragments that are signed with a wrong clock may be refused for a long time",
        )?;
    }
    Ok(())
}

struct StopOnExit<'a>(&'a Bell);

impl Drop for StopOnExit<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Whether a new source file can sort before the last signed one, where nothing ever reads it.
enum Misplaced {
    /// Compare the files again from this moment on.
    LookAt(Instant),
    /// The user knows.
    Reported,
}

/// How long to wait until the times of all signed files are compared again. This reads every
/// file of a long event, so it gets at most about a twentieth of the time.
fn comparison_pause(poll: Duration, took: Duration) -> Duration {
    20 * poll.max(took)
}

/// Compares the encoder's clock with the signed timeline. The signed timeline counts
/// declared durations, so a wrong `--segment-duration` moves it away from the media.
#[derive(Default)]
struct MediaClock {
    init: Option<CmafInit>,
    offset: Option<i128>,
    unreadable: bool,
    dependent: bool,
}

impl MediaClock {
    /// Players keep tracks in step below this difference.
    const TOLERANCE_MICROS: u128 = 100_000;

    fn check(&mut self, init: &[u8], payload: &[u8], start: u64) -> Option<String> {
        if self.init.is_none() {
            self.init = CmafInit::parse(init).ok();
        }
        let fragment = self
            .init
            .as_ref()
            .and_then(|init| init.fragment(payload).ok());
        let Some(fragment) = fragment else {
            return (!std::mem::replace(&mut self.unreadable, true)).then(|| {
                "is not a CMAF fragment of the --init-segment track. Players may reject it"
                    .to_owned()
            });
        };
        let offset = i128::from(start) - i128::from(fragment.start_micros);
        let moved = offset - *self.offset.get_or_insert(offset);
        if moved.unsigned_abs() > Self::TOLERANCE_MICROS {
            self.offset = Some(offset);
            return Some(format!(
                "starts {} ms away from its signed time. Players restart decoding here. Unless the encoder restarted, set --segment-duration to its exact fragment duration (this one lasts {} microseconds)",
                moved / 1_000,
                fragment.duration_micros
            ));
        }
        (!fragment.independent && !std::mem::replace(&mut self.dependent, true)).then(|| {
            "does not start with a keyframe, so players cannot start or switch there".to_owned()
        })
    }
}

struct Watch<'a> {
    args: &'a IngestWatchArgs,
    options: &'a PublicationOptions<'a>,
    journal: &'a PublisherJournal,
    layout: &'a IngestOutputLayout,
    config: &'a Config,
    source_dir: PathBuf,
    matcher: ExtensionMatcher,
    anchors: DriftAnchors,
    quorum: usize,
    poll: Duration,
    bell: &'a Bell,
    inbox: Receiver<Notice>,
    log: Option<IngestSummaryLog>,
    /// The last source name this rendition has signed.
    last: Option<String>,
    /// Every source signed so far was written before this moment.
    signed_at: SystemTime,
    misplaced: Misplaced,
    /// How long the latest look at the source directory took.
    looked: Duration,
    /// Closed fragments found after `last`, in order.
    found: BTreeSet<String>,
    /// Why signing pauses, and since when.
    held: Option<(Hold, Instant)>,
    clock: MediaClock,
    /// Signed and bundled fragments whose publication is not complete, in order.
    waiting: VecDeque<IngestSummary>,
    waiting_since: Instant,
    recorded: u64,
    /// Why an operator does not accept fragments at the moment.
    retrying: BTreeMap<u32, String>,
    stopped: BTreeMap<u32, eyre::Report>,
}

impl Watch<'_> {
    fn follow<C: RunContext>(&mut self, context: &mut C) -> Result<()> {
        let mut seen = 0;
        loop {
            self.report_notices(context)?;
            self.record_ready(context)?;
            // Look for the end before the scan. Every fragment is older than the file.
            let ended = self
                .args
                .end_file
                .as_ref()
                .is_some_and(|path| path.exists());
            let signed = self.recorded + self.waiting.len() as u64;
            let limited = self.args.max_segments.is_some_and(|limit| signed >= limit);
            // The end of the source is the last chance to report a file that was never read.
            let last_look = ended && self.waiting.is_empty();
            if !limited && self.sign_next(context, last_look)? {
                continue;
            }
            if self.waiting.is_empty() && (limited || ended && self.found.is_empty()) {
                break;
            }
            self.require_progress()?;
            self.bell.wait(&mut seen, self.poll.max(self.looked));
        }
        if self.args.more_follows {
            self.report_notices(context)?;
        } else {
            self.finish_laggards(context)?;
        }
        if let Some(keep) = self.args.keep_media {
            // The slowest operator may have received its last fragments only now.
            self.journal.drop_old_media(self.layout, keep)?;
        }
        Ok(())
    }

    /// Sign the next closed fragment. Its delivery starts while the artifacts are written.
    fn sign_next<C: RunContext>(&mut self, context: &mut C, last_look: bool) -> Result<bool> {
        if self.found.is_empty()
            && let Some(name) = self.scan(last_look)?
        {
            let last = self.last.as_deref().unwrap_or_default();
            context.println(format_args!(
                "warning: `{name}` is newer than `{last}`, but its name sorts before it, so it is not published. Give source files increasing names of equal length, such as 000010.m4s"
            ))?;
            self.misplaced = Misplaced::Reported;
        }
        let Some(name) = self.found.first().cloned() else {
            return Ok(false);
        };
        let started = SystemTime::now();
        let signed = match self.journal.sign(
            &self.source_dir.join(&name),
            self.layout,
            self.options,
            self.config,
            &self.anchors,
        )? {
            Ok(signed) => signed,
            Err(hold) => {
                if hold == Hold::Gone {
                    // Sequence numbers are contiguous, so the loss cannot be marked in the stream.
                    context.println(format_args!(
                        "warning: `{name}` was removed before it was signed. This rendition continues with the next file, so it plays too early against other renditions of the same encoder run. Let --delete-source remove files instead of the encoder"
                    ))?;
                    self.found.clear();
                    return Ok(true);
                }
                if self.held.is_none_or(|(known, _)| known != hold) {
                    self.held = Some((hold, Instant::now()));
                    self.explain(context, hold)?;
                }
                return Ok(false);
            }
        };
        self.bell.ring();
        self.held = None;
        if let Some(init) = self.options.init_segment()? {
            if let Some(advice) = self.clock.check(init, signed.payload(), signed.start_pts()) {
                context.println(format_args!("warning: `{name}` {advice}"))?;
            }
        }
        self.found.remove(&name);
        self.discard_source(&name)?;
        self.last = Some(name);
        self.signed_at = started;
        if matches!(self.misplaced, Misplaced::Reported) {
            self.misplaced = Misplaced::LookAt(Instant::now());
        }
        if self.waiting.is_empty() {
            self.waiting_since = Instant::now();
        }
        self.waiting
            .push_back(self.journal.bundle(&signed, self.layout)?);
        Ok(true)
    }

    fn explain<C: RunContext>(&self, context: &mut C, hold: Hold) -> Result<()> {
        match hold {
            Hold::Gone => Ok(()),
            Hold::Backlog => context.println(format_args!(
                "warning: {} signed fragments are waiting for Torii. New media stays in `{}` until an operator catches up.",
                self.args.max_backlog,
                self.source_dir.display(),
            )),
            Hold::Checkpoint => {
                let missing = self.journal.checkpoint_waits_for(&self.args.rendition_id)?;
                context.println(format_args!(
                    "waiting at a checkpoint for rendition {}",
                    missing.join(", ")
                ))
            }
        }
    }

    /// Remove a source file whose bytes are in the journal, if the user asked for it.
    fn discard_source(&self, name: &str) -> Result<()> {
        if !self.args.delete_source {
            return Ok(());
        }
        let path = self.source_dir.join(name);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(eyre::Report::new(error)
                    .wrap_err(format!("delete the signed source `{}`", path.display())))
            }
            _ => Ok(()),
        }
    }

    /// The encoder publishes closed, immutable names in lexicographic order.
    /// Bound discovery memory even if a full event remains on disk.
    ///
    /// Returns a file that was written after `last` was signed, but sorts before it.
    fn scan(&mut self, last_look: bool) -> Result<Option<String>> {
        const SCAN_BATCH: usize = 64;
        let started = Instant::now();
        // A long event leaves many signed files, so their times are not read in every scan.
        let compare = matches!(
            self.misplaced,
            Misplaced::LookAt(due) if last_look || due <= Instant::now()
        );
        let mut misplaced = None;
        let entries = match fs::read_dir(&self.source_dir) {
            Ok(entries) => entries,
            // Everything already signed can finish without its source directory.
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && !self.waiting.is_empty() =>
            {
                return Ok(None);
            }
            Err(error) => {
                return Err(eyre::Report::new(error).wrap_err(format!(
                    "read source directory `{}`",
                    self.source_dir.display()
                )));
            }
        };
        for entry in entries {
            let entry = entry?;
            match entry.file_type() {
                Ok(kind) if kind.is_file() && self.matcher.matches(&entry.path()) => {}
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| eyre!("Taikai sources must have UTF-8 filenames"))?;
            if self.last.as_ref() == Some(&name) {
                // A crash can come between signing the last file and deleting it.
                self.discard_source(&name)?;
            } else if self.last.as_ref().is_none_or(|previous| &name > previous) {
                self.found.insert(name);
                if self.found.len() > SCAN_BATCH {
                    self.found.pop_last();
                }
            } else if compare
                && misplaced.is_none()
                && let Ok(modified) = entry.metadata().and_then(|metadata| metadata.modified())
                && modified > self.signed_at
            {
                misplaced = Some(name);
            }
        }
        self.looked = started.elapsed();
        if compare {
            let pause = comparison_pause(self.poll, self.looked);
            self.misplaced = Misplaced::LookAt(Instant::now() + pause);
        }
        Ok(misplaced)
    }

    /// Report this rendition's fragments in order as soon as enough operators hold them.
    fn record_ready<C: RunContext>(&mut self, context: &mut C) -> Result<()> {
        while let Some(summary) = self.waiting.front_mut() {
            if !self
                .journal
                .record(summary, self.layout, self.quorum, self.log.as_mut())?
            {
                break;
            }
            emit_ingest_summary(context, summary, self.recorded, self.args.drift_warn_ms)?;
            self.waiting.pop_front();
            self.waiting_since = Instant::now();
            self.recorded = self
                .recorded
                .checked_add(1)
                .ok_or_else(|| eyre!("processed segment counter overflowed"))?;
            if let Some(keep) = self.args.keep_media {
                self.journal.drop_old_media(self.layout, keep)?;
            }
        }
        Ok(())
    }

    fn operator(&self, index: u32) -> String {
        let (key, url) = &self.journal.targets[index as usize];
        format!("operator {key} at {}", url.origin().ascii_serialization())
    }

    fn report_notices<C: RunContext>(&mut self, context: &mut C) -> Result<()> {
        while let Ok(notice) = self.inbox.try_recv() {
            match notice {
                Notice::Retrying(index, reason) => {
                    context.println(format_args!(
                        "warning: {} is not accepting fragments. Retrying the exact signed request: {reason}",
                        self.operator(index)
                    ))?;
                    self.retrying.insert(index, reason);
                }
                Notice::Recovered(index, seconds) => {
                    context.println(format_args!(
                        "{} is accepting fragments again after {seconds}s",
                        self.operator(index)
                    ))?;
                    self.retrying.remove(&index);
                }
                Notice::Local(report) => {
                    return Err(report.wrap_err(
                        "cannot save the delivery state on this computer. Run the same command again after fixing the cause",
                    ));
                }
                Notice::Stopped(index, report) => {
                    context.println(format_args!(
                        "warning: stopped publishing to {}: {report:#}",
                        self.operator(index)
                    ))?;
                    self.stopped.insert(index, report);
                }
            }
        }
        Ok(())
    }

    /// Fail when the oldest fragment can no longer reach enough operators, or has waited too long.
    fn require_progress(&mut self) -> Result<()> {
        const RESUME: &str =
            "The signed requests are saved. Run the same command again to continue with them";
        let limit = self.args.retry_secs;
        let expired = |since: Instant| limit > 0 && since.elapsed() >= Duration::from_secs(limit);
        let Some(sequence) = self.waiting.front().map(|summary| summary.da_sequence) else {
            // Only other renditions can hold back this one now. They may have waited for the
            // same operators, so they get the full time after the last delivery.
            let Some((hold, since)) = self.held else {
                return Ok(());
            };
            if !expired(since.max(self.waiting_since)) {
                return Ok(());
            }
            match hold {
                Hold::Gone => {}
                Hold::Backlog => {
                    let blocking = self.journal.undelivered_renditions(self.quorum)?;
                    let names: Vec<_> = blocking.into_iter().collect();
                    eyre::bail!(
                        "fragments of rendition {} did not reach {} operators within {limit}s{}. {RESUME}",
                        names.join(", "),
                        self.quorum,
                        self.reasons(),
                    );
                }
                Hold::Checkpoint => eyre::bail!(
                    "rendition {} did not sign its fragments up to the next checkpoint within {limit}s, and no rendition can pass it alone. Its watcher or encoder may have stopped. Everything signed here is published. Run the same command again to continue",
                    self.journal
                        .checkpoint_waits_for(&self.args.rendition_id)?
                        .join(", ")
                ),
            }
            return Ok(());
        };
        if !self.stopped.is_empty() {
            let held: BTreeSet<u32> = self.journal.read(|cursor| {
                cursor
                    .backlog
                    .get(&sequence)
                    .map(|progress| progress.held().map(|(index, _)| index).collect())
                    .unwrap_or_default()
            })?;
            let refusing = self
                .stopped
                .keys()
                .copied()
                .find(|index| !held.contains(index));
            let possible = (0..)
                .take(self.journal.targets.len())
                .filter(|index| held.contains(index) || !self.stopped.contains_key(index))
                .count();
            if possible < self.quorum
                && let Some(index) = refusing
                && let Some(report) = self.stopped.remove(&index)
            {
                return Err(report.wrap_err(format!(
                    "DA sequence {sequence} needs {} operators but only {possible} can still publish it, because {} refused it. Go on without that operator with a lower --min-operators, or open a new stream",
                    self.quorum,
                    self.operator(index),
                )));
            }
        }
        eyre::ensure!(
            !expired(self.waiting_since),
            "DA sequence {sequence} did not reach {} operators within {limit}s{}. {RESUME}",
            self.quorum,
            self.reasons(),
        );
        Ok(())
    }

    /// The latest reason of every operator that does not accept fragments.
    fn reasons(&self) -> String {
        use std::fmt::Write as _;

        let mut reasons = String::new();
        for (index, reason) in &self.retrying {
            // Writing to a string cannot fail.
            let _ = write!(reasons, "; {}: {reason}", self.operator(*index));
        }
        reasons
    }

    /// Give operators that fell behind the same time to receive what was already published.
    fn finish_laggards<C: RunContext>(&mut self, context: &mut C) -> Result<()> {
        let started = Instant::now();
        let mut seen = 0;
        let mut announced = false;
        loop {
            self.report_notices(context)?;
            let missing = self.journal.read(|cursor| {
                (0..)
                    .take(self.journal.targets.len())
                    .filter(|index| !cursor.detached.contains_key(index))
                    .filter_map(|index| {
                        let count = cursor
                            .backlog
                            .values()
                            .filter(|progress| {
                                progress.rendition == self.args.rendition_id
                                    && progress.captured(index).is_none()
                            })
                            .count();
                        (count > 0).then_some((index, count))
                    })
                    .collect::<Vec<_>>()
            })?;
            let active = missing
                .iter()
                .any(|(index, _)| !self.stopped.contains_key(index));
            let limit = self.args.retry_secs;
            if !active || (limit > 0 && started.elapsed() >= Duration::from_secs(limit)) {
                for (index, count) in missing {
                    context.println(format_args!(
                        "warning: {} still misses {count} fragments of this rendition. The same command delivers them later.",
                        self.operator(index)
                    ))?;
                }
                return Ok(());
            }
            // Ordinary delivery takes a moment. Only a longer wait needs an explanation.
            if !announced && started.elapsed() >= Duration::from_secs(5) {
                announced = true;
                for (index, count) in &missing {
                    context.println(format_args!(
                        "waiting for {} to receive the last {count} fragments{}",
                        self.operator(*index),
                        if limit > 0 {
                            format!(", up to {limit}s")
                        } else {
                            String::new()
                        }
                    ))?;
                }
            }
            self.bell.wait(&mut seen, self.poll);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MediaClock, comparison_pause};
    use std::time::Duration;

    #[test]
    fn a_slow_comparison_of_signed_files_is_repeated_less_often() {
        let [poll, slow] = [50, 700].map(Duration::from_millis);
        assert_eq!(comparison_pause(poll, Duration::ZERO), 20 * poll);
        assert_eq!(comparison_pause(poll, slow), 20 * slow);
    }

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let len = u32::try_from(body.len() + 8).unwrap();
        [&len.to_be_bytes(), kind.as_slice(), body].concat()
    }

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    /// A track with a millisecond clock and an unnamed codec.
    fn init() -> Vec<u8> {
        let entries = atom(b"stsd", &[words(&[0, 1]), atom(b"test", &[])].concat());
        let media = [
            atom(b"mdhd", &words(&[0, 0, 0, 1_000, 0])),
            atom(b"minf", &atom(b"stbl", &entries)),
        ];
        let movie = [
            atom(b"trak", &atom(b"mdia", &media.concat())),
            atom(b"mvex", &atom(b"trex", &words(&[0, 1, 1, 0, 0, 0]))),
        ];
        [atom(b"ftyp", b"cmfc"), atom(b"moov", &movie.concat())].concat()
    }

    fn fragment(start_ms: u32, duration_ms: u32, flags: u32) -> Vec<u8> {
        let track = [
            atom(b"tfhd", &words(&[0, 1])),
            atom(b"tfdt", &words(&[0, start_ms])),
            atom(b"trun", &words(&[0x500, 1, duration_ms, flags])),
        ];
        atom(b"moof", &atom(b"traf", &track.concat()))
    }

    #[test]
    fn a_drifting_or_unusable_encoder_is_reported_once_per_step() {
        let init = init();
        let mut clock = MediaClock::default();
        // An encoder at 29.97 fps writes 2.002 s, but 2 s is declared.
        let mut advice = Vec::new();
        for index in 0..102_u32 {
            let start = u64::from(index) * 2_000_000;
            let media = fragment(index * 2_002, 2_002, 0);
            advice.extend(clock.check(&init, &media, start).map(|text| (index, text)));
        }
        let [(index, text)] = advice.as_slice() else {
            panic!("expected one report: {advice:?}");
        };
        assert_eq!(*index, 51);
        assert!(text.contains("-102 ms") && text.contains("2002000 microseconds"));

        let mut clock = MediaClock::default();
        let dependent = fragment(0, 2_000, 0x0001_0000);
        assert!(
            clock
                .check(&init, &dependent, 0)
                .unwrap()
                .contains("keyframe")
        );
        assert!(clock.check(&init, &dependent, 0).is_none());
        assert!(clock.check(&init, b"media", 0).unwrap().contains("CMAF"));
        assert!(clock.check(&init, b"media", 0).is_none());
    }
}
