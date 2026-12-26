//! One thread that makes compliance records durable.
//!
//! A record is on disk only after a sync, and a sync can take as long as the
//! disk likes. The circuits run on a few shared threads, so none of them may
//! wait for that directly. They queue their records here, and one sync covers
//! all records that are waiting.
//!
//! The queue is bounded. What happens when it is full or the disk fails depends
//! on what the record is for:
//!
//! - [`RecordWriter::permit`]: an action that must not happen without its record.
//!   The caller refuses the action.
//! - [`RecordWriter::keep`]: the end of an action that has a durable record. There
//!   is one for each of those, and the next action waits behind it. The number
//!   that can wait is therefore bounded by the circuits and routes that are open.
//! - [`RecordWriter::note`]: a refusal. Anyone can cause these without limit, so
//!   they have a small part of the queue for themselves, and the log takes only
//!   a few per second. Otherwise a stranger could fill the disk, which also holds
//!   the replay ledgers and settlements. Those that do not fit are counted, and
//!   the log states the count.
use std::{
    io,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tracing::warn;

/// Actions that may wait for their record. A slow sync delays them.
const WAITING_ACTIONS: usize = 1_024;
/// Refusals that may wait.
const WAITING_REFUSALS: usize = 512;
/// Refusals that the log takes at once. After that it takes one per [`REFUSAL_INTERVAL`].
const REFUSAL_BURST: u32 = 512;
const REFUSAL_INTERVAL: Duration = Duration::from_secs(1);
/// Records that one sync covers at most.
const BATCH_RECORDS: usize = 64;

/// Durable storage for compliance records.
pub(super) trait RecordSink: Send + 'static {
    type Error: std::fmt::Display;

    /// Append `records` and return once they are durable. `lost` is the number
    /// of records that did not get here since the last successful call. The log
    /// has to state it unless it is zero.
    fn append(&mut self, records: &[String], lost: u64) -> Result<(), Self::Error>;
}

/// Why an action has no durable record.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum RecordError {
    /// Too many records are waiting for the disk.
    #[error("compliance log queue is full")]
    QueueFull,
    /// The record may or may not be on disk.
    #[error("compliance record is not durable")]
    NotDurable,
}

/// How many refusals the log still takes, as the time at which it takes a whole burst again.
#[derive(Debug)]
struct RefusalBudget(Instant);

impl RefusalBudget {
    fn take(&mut self, now: Instant) -> bool {
        let full = self.0.max(now) + REFUSAL_INTERVAL;
        let fits = full <= now + REFUSAL_BURST * REFUSAL_INTERVAL;
        if fits {
            self.0 = full;
        }
        fits
    }
}

struct Record {
    line: String,
    /// Tells the action that waits for this record.
    durable: Option<oneshot::Sender<()>>,
    /// The place in the queue. It is free again after the write.
    room: Option<OwnedSemaphorePermit>,
}

enum Request {
    Record(Record),
    /// Answered when everything queued before it was written.
    Flush(oneshot::Sender<()>),
}

/// Handle to the writer thread. The thread ends with its last handle, after it
/// has written what is queued.
#[derive(Debug, Clone)]
pub(super) struct RecordWriter {
    queue: mpsc::UnboundedSender<Request>,
    actions: Arc<Semaphore>,
    refusals: Arc<Semaphore>,
    budget: Arc<Mutex<RefusalBudget>>,
    lost: Arc<AtomicU64>,
    /// Records that the disk has neither taken nor refused yet.
    open: Arc<AtomicU64>,
}

impl RecordWriter {
    /// Start the thread. It adds every record that is not in the log to `lost`.
    pub(super) fn spawn(sink: impl RecordSink, lost: Arc<AtomicU64>) -> io::Result<Self> {
        Self::spawn_bounded(sink, lost, WAITING_ACTIONS, WAITING_REFUSALS)
    }

    fn spawn_bounded(
        sink: impl RecordSink,
        lost: Arc<AtomicU64>,
        actions: usize,
        refusals: usize,
    ) -> io::Result<Self> {
        let (queue, requests) = mpsc::unbounded_channel();
        let open = Arc::new(AtomicU64::new(0));
        let writer = Writer {
            requests,
            sink,
            stated: lost.load(Ordering::Relaxed),
            lost: Arc::clone(&lost),
            open: Arc::clone(&open),
        };
        thread::Builder::new()
            .name("compliance-log".to_owned())
            .spawn(move || writer.run())?;
        Ok(Self {
            queue,
            actions: Arc::new(Semaphore::new(actions)),
            refusals: Arc::new(Semaphore::new(refusals)),
            budget: Arc::new(Mutex::new(RefusalBudget(Instant::now()))),
            lost,
            open,
        })
    }

    /// Record an action before it happens. An error means that it must not.
    pub(super) async fn permit(&self, line: String) -> Result<(), RecordError> {
        let room = Arc::clone(&self.actions)
            .try_acquire_owned()
            .map_err(|_| RecordError::QueueFull)?;
        let (durable, written) = oneshot::channel();
        self.queue(Record {
            line,
            durable: Some(durable),
            room: Some(room),
        })?;
        written.await.map_err(|_| RecordError::NotDurable)
    }

    /// Record the end of an action that has a durable record.
    pub(super) fn keep(&self, line: String) {
        self.queue_or_lose(line, None);
    }

    /// Record a refusal if there is room for one and there were not too many lately.
    pub(super) fn note(&self, line: String) {
        let is_affordable = || {
            let mut budget = self.budget.lock().unwrap_or_else(PoisonError::into_inner);
            budget.take(Instant::now())
        };
        match Arc::clone(&self.refusals).try_acquire_owned() {
            Ok(room) if is_affordable() => self.queue_or_lose(line, Some(room)),
            _ => self.lose(1),
        }
    }

    /// Wait until the disk has taken or refused everything queued so far.
    pub(super) async fn flush(&self) {
        let (done, flushed) = oneshot::channel();
        if self.queue.send(Request::Flush(done)).is_ok() {
            let _ = flushed.await;
        }
    }

    /// Records that the disk has neither taken nor refused yet.
    pub(super) fn open(&self) -> u64 {
        self.open.load(Ordering::Relaxed)
    }

    /// Count records that will not be in the log.
    pub(super) fn lose(&self, records: u64) {
        self.lost.fetch_add(records, Ordering::Relaxed);
    }

    fn queue(&self, record: Record) -> Result<(), RecordError> {
        self.open.fetch_add(1, Ordering::Relaxed);
        self.queue.send(Request::Record(record)).map_err(|_| {
            self.open.fetch_sub(1, Ordering::Relaxed);
            RecordError::NotDurable
        })
    }

    fn queue_or_lose(&self, line: String, room: Option<OwnedSemaphorePermit>) {
        let record = Record {
            line,
            durable: None,
            room,
        };
        if self.queue(record).is_err() {
            self.lose(1);
        }
    }
}

struct Writer<S> {
    requests: mpsc::UnboundedReceiver<Request>,
    sink: S,
    lost: Arc<AtomicU64>,
    open: Arc<AtomicU64>,
    /// How many of the lost records the log already states.
    stated: u64,
}

impl<S: RecordSink> Writer<S> {
    fn run(mut self) {
        while let Some(first) = self.requests.blocking_recv() {
            self.write_batch(first);
        }
    }

    fn write_batch(&mut self, first: Request) {
        let mut lines = Vec::new();
        let mut waiting = Vec::new();
        let mut rooms = Vec::new();
        let mut flushed = Vec::new();
        let mut next = Some(first);
        while let Some(request) = next {
            match request {
                Request::Record(record) => {
                    lines.push(record.line);
                    waiting.extend(record.durable);
                    rooms.extend(record.room);
                }
                Request::Flush(done) => flushed.push(done),
            }
            next = (lines.len() < BATCH_RECORDS)
                .then(|| self.requests.try_recv().ok())
                .flatten();
        }
        let lost = self.lost.load(Ordering::Relaxed);
        let unstated = lost - self.stated;
        if !lines.is_empty() || unstated > 0 {
            let written = self.sink.append(&lines, unstated);
            // The places are free before the actions hear about the result.
            drop(rooms);
            self.open.fetch_sub(
                u64::try_from(lines.len()).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
            match written {
                Ok(()) => {
                    self.stated = lost;
                    for durable in waiting {
                        // The action may have timed out. Its record stays.
                        let _ = durable.send(());
                    }
                }
                Err(error) => {
                    warn!(%error, records = lines.len(), "compliance records were not written");
                    // The refused actions know. Dropping `waiting` tells them.
                    let silent = lines.len() - waiting.len();
                    self.lost
                        .fetch_add(u64::try_from(silent).unwrap_or(u64::MAX), Ordering::Relaxed);
                }
            }
        }
        for done in flushed {
            let _ = done.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Mutex, mpsc as std_mpsc},
        time::Duration,
    };

    #[derive(Default)]
    struct Disk {
        lines: Vec<String>,
        syncs: usize,
        broken: bool,
    }
    /// A disk whose every sync waits until the test allows it.
    struct SlowDisk {
        disk: Arc<Mutex<Disk>>,
        reached: mpsc::UnboundedSender<()>,
        allow: std_mpsc::Receiver<()>,
    }
    impl RecordSink for SlowDisk {
        type Error = io::Error;
        fn append(&mut self, records: &[String], lost: u64) -> io::Result<()> {
            let _ = self.reached.send(());
            // The test has ended when nobody can allow a sync any more.
            let _ = self.allow.recv();
            let mut disk = self.disk.lock().expect("disk");
            if disk.broken {
                return Err(io::ErrorKind::StorageFull.into());
            }
            disk.syncs += 1;
            disk.lines.extend_from_slice(records);
            if lost > 0 {
                disk.lines.push(format!("lost {lost}"));
            }
            Ok(())
        }
    }
    struct Fixture {
        writer: RecordWriter,
        lost: Arc<AtomicU64>,
        disk: Arc<Mutex<Disk>>,
        reached: mpsc::UnboundedReceiver<()>,
        allow: std_mpsc::Sender<()>,
    }
    /// A writer with room for four actions and four refusals.
    fn fixture() -> Fixture {
        let disk = Arc::new(Mutex::new(Disk::default()));
        let (reach, reached) = mpsc::unbounded_channel();
        let (allow, allowed) = std_mpsc::channel();
        let sink = SlowDisk {
            disk: Arc::clone(&disk),
            reached: reach,
            allow: allowed,
        };
        // Another log of this process has already lost records.
        let lost = Arc::new(AtomicU64::new(7));
        Fixture {
            writer: RecordWriter::spawn_bounded(sink, Arc::clone(&lost), 4, 4)
                .expect("writer thread"),
            lost,
            disk,
            reached,
            allow,
        }
    }
    impl Fixture {
        /// Let the thread take `line` and stop at the disk, with an empty queue.
        async fn block_disk(&mut self, line: &str) {
            self.writer.keep(line.to_owned());
            self.reached.recv().await.expect("writer thread");
        }
        fn allow(&self, syncs: usize) {
            for _ in 0..syncs {
                self.allow.send(()).expect("writer thread");
            }
        }
        fn lost(&self) -> u64 {
            self.lost.load(Ordering::Relaxed) - 7
        }
        fn lines(&self) -> Vec<String> {
            self.disk.lock().expect("disk").lines.clone()
        }
    }

    #[tokio::test]
    async fn a_blocked_disk_does_not_block_the_circuits() {
        let mut fixture = fixture();
        fixture.block_disk("first").await;
        let writer = fixture.writer.clone();
        let accept = tokio::spawn(async move { writer.permit("accept".to_owned()).await });
        // This test has one thread. The timer runs only if nothing blocks it.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!accept.is_finished(), "the record is not durable yet");
        fixture.allow(2);
        assert_eq!(accept.await.expect("task"), Ok(()));
        assert_eq!(fixture.lines(), ["first", "accept"]);
    }

    #[tokio::test]
    async fn an_action_without_a_durable_record_is_refused() {
        let fixture = fixture();
        fixture.disk.lock().expect("disk").broken = true;
        fixture.allow(1);
        assert_eq!(
            fixture.writer.permit("accept".to_owned()).await,
            Err(RecordError::NotDurable)
        );
        assert_eq!(fixture.lost(), 0, "the caller knows about this one");
        // The flush tries once more to state the loss.
        fixture.allow(2);
        fixture.writer.keep("closed".to_owned());
        fixture.writer.flush().await;
        assert_eq!(fixture.lost(), 1);

        fixture.disk.lock().expect("disk").broken = false;
        fixture.allow(1);
        assert_eq!(fixture.writer.permit("accept".to_owned()).await, Ok(()));
        assert_eq!(fixture.lines(), ["accept", "lost 1"]);
    }

    #[tokio::test]
    async fn refusals_cannot_crowd_out_actions() {
        let mut fixture = fixture();
        fixture.block_disk("first").await;
        for index in 0..100 {
            fixture.writer.note(format!("refused {index}"));
        }
        assert_eq!(fixture.lost(), 96, "they have only their own part");
        let mut accepts = Vec::new();
        for index in 0..4 {
            let writer = fixture.writer.clone();
            accepts.push(tokio::spawn(async move {
                writer.permit(format!("accept {index}")).await
            }));
        }
        while fixture.writer.actions.available_permits() > 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            fixture.writer.permit("one too many".to_owned()).await,
            Err(RecordError::QueueFull)
        );
        fixture.allow(2);
        for accept in accepts {
            assert_eq!(accept.await.expect("task"), Ok(()));
        }
        let lines = fixture.lines();
        assert_eq!(lines.len(), 1 + 4 + 4 + 1);
        assert_eq!(lines.last().map(String::as_str), Some("lost 96"));
        assert_eq!(
            fixture.disk.lock().expect("disk").syncs,
            2,
            "one sync covers everything that was waiting"
        );
        fixture.allow(1);
        assert_eq!(
            fixture.writer.permit("room again".to_owned()).await,
            Ok(()),
            "a written record gives its place back"
        );
    }

    #[test]
    fn the_log_takes_a_burst_of_refusals_and_then_one_per_second() {
        let start = Instant::now();
        let mut budget = RefusalBudget(start);
        let mut taken = |seconds: u64| {
            let now = start + Duration::from_secs(seconds);
            (0..10_000).filter(|_| budget.take(now)).count()
        };
        for (seconds, refusals) in [(0, 512), (0, 0), (1, 1), (11, 10), (86_400, 512)] {
            assert_eq!(taken(seconds), refusals, "after {seconds} s");
        }
    }

    /// The disk also holds the replay ledgers and the settlements.
    #[tokio::test]
    async fn a_stranger_cannot_fill_the_disk_with_refusals() {
        let fixture = fixture();
        let started = Instant::now();
        for index in 0..2_000 {
            // The disk is fast. One sync is for the refusal and one for the flush.
            fixture.allow(2);
            fixture.writer.note(format!("refused {index}"));
            fixture.writer.flush().await;
        }
        let lines = fixture.lines();
        let written = lines.iter().filter(|line| line.starts_with("refused"));
        let written = u64::try_from(written.count()).expect("a short log");
        let since = started.elapsed().as_secs() + 1;
        assert!(
            (512..=512 + since).contains(&written),
            "{written} in {since} s"
        );
        assert_eq!(fixture.lost(), 2_000 - written, "the log states the others");
    }

    #[tokio::test]
    async fn ends_are_never_refused_and_a_flush_covers_them() {
        let mut fixture = fixture();
        fixture.block_disk("first").await;
        // More than the bounded parts of the queue hold together.
        for index in 0..20 {
            fixture.writer.keep(format!("closed {index}"));
        }
        let writer = fixture.writer.clone();
        let flush = tokio::spawn(async move { writer.flush().await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!flush.is_finished());
        assert_eq!(fixture.writer.open(), 21);
        fixture.allow(3);
        flush.await.expect("task");
        assert_eq!(fixture.writer.open(), 0);
        assert_eq!(fixture.lines().len(), 21);
        assert_eq!(fixture.lost(), 0);
    }

    #[tokio::test]
    async fn a_dead_writer_refuses_every_action() {
        struct Panicking;
        impl RecordSink for Panicking {
            type Error = io::Error;
            fn append(&mut self, _: &[String], _: u64) -> io::Result<()> {
                panic!("injected sink failure")
            }
        }
        let lost = Arc::new(AtomicU64::new(0));
        let writer = RecordWriter::spawn(Panicking, Arc::clone(&lost)).expect("writer thread");
        for _ in 0..3 {
            assert_eq!(
                writer.permit("accept".to_owned()).await,
                Err(RecordError::NotDurable)
            );
        }
        // The thread closes the queue just after it lets go of the first action.
        while !writer.queue.is_closed() {
            tokio::task::yield_now().await;
        }
        writer.keep("closed".to_owned());
        writer.note("refused".to_owned());
        writer.flush().await;
        assert_eq!(lost.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn the_thread_writes_what_is_queued_before_it_ends() {
        let fixture = fixture();
        for index in 0..4 {
            fixture.writer.note(format!("refused {index}"));
        }
        fixture.allow(4);
        let Fixture { writer, disk, .. } = fixture;
        drop(writer);
        // The thread drops its reference to the disk when it ends.
        while Arc::strong_count(&disk) > 1 {
            thread::yield_now();
        }
        assert_eq!(disk.lock().expect("disk").lines.len(), 4);
    }
}
