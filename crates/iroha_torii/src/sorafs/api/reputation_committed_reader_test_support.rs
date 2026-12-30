#[derive(Debug)]
struct StaticReputationCommittedReaderV1 {
    projection: Arc<ReputationCommittedReadViewV1>,
    retained_snapshots: Vec<ReputationSnapshotV1>,
    /// Keeps the subscriptions of this reader open; it never announces a commit.
    changes: tokio::sync::watch::Sender<u64>,
}
impl StaticReputationCommittedReaderV1 {
    fn new(
        projection: ReputationCommittedReadProjectionV1,
        retained_snapshots: Vec<ReputationSnapshotV1>,
    ) -> Self {
        Self {
            projection: Arc::new(ReputationCommittedReadViewV1::new(projection)),
            retained_snapshots,
            changes: tokio::sync::watch::Sender::new(0),
        }
    }
}
impl ReputationCommittedReadApiV1 for StaticReputationCommittedReaderV1 {
    fn committed_read_projection(
        &self,
    ) -> Result<Arc<ReputationCommittedReadViewV1>, ReputationRuntimeError> {
        Ok(Arc::clone(&self.projection))
    }
    fn committed_snapshot_by_id(
        &self,
        snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        Ok(self
            .retained_snapshots
            .iter()
            .find(|snapshot| snapshot.snapshot_id == snapshot_id)
            .cloned())
    }
    fn committed_events_after(
        &self,
        sequence: u64,
    ) -> Result<Vec<ReputationSnapshotEventV1>, ReputationRuntimeError> {
        Ok(self
            .projection
            .events
            .iter()
            .filter(|event| event.sequence > sequence)
            .cloned()
            .collect())
    }
    fn committed_read_changes(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<u64>, ReputationRuntimeError> {
        Ok(self.changes.subscribe())
    }
}
/// Committed reader that a test publishes events to, and takes away, while a stream is live.
#[derive(Debug)]
struct LiveReputationCommittedReaderV1 {
    committed: StaticReputationCommittedReaderV1,
    /// Events published after `committed` was built.
    published: std::sync::Mutex<Vec<ReputationSnapshotEventV1>>,
    /// The sender of the commit announcements; `None` once the runtime is gone.
    runtime: std::sync::Mutex<Option<tokio::sync::watch::Sender<u64>>>,
    answering: std::sync::atomic::AtomicBool,
    event_reads: std::sync::atomic::AtomicUsize,
}
impl LiveReputationCommittedReaderV1 {
    fn new(projection: ReputationCommittedReadProjectionV1) -> Self {
        Self {
            committed: StaticReputationCommittedReaderV1::new(projection, Vec::new()),
            published: std::sync::Mutex::new(Vec::new()),
            runtime: std::sync::Mutex::new(Some(tokio::sync::watch::Sender::new(0))),
            answering: std::sync::atomic::AtomicBool::new(true),
            event_reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }
    /// Commit `event` and announce it, as the runtime does under its state lock.
    fn publish(&self, event: ReputationSnapshotEventV1) {
        let mut published = self.published.lock().expect("published events");
        published.push(event);
        if let Some(runtime) = self.runtime.lock().expect("runtime sender").as_ref() {
            runtime.send_modify(|changes| *changes += 1);
        }
    }
    /// Refuse every read from now on without announcing anything.
    fn stop_answering(&self) {
        self.answering
            .store(false, std::sync::atomic::Ordering::Release);
    }
    /// Drop the sender of the commit announcements.
    fn drop_runtime(&self) {
        *self.runtime.lock().expect("runtime sender") = None;
    }
    /// Number of `committed_events_after` calls so far.
    fn event_reads(&self) -> usize {
        self.event_reads.load(std::sync::atomic::Ordering::Acquire)
    }
    fn ensure_answering(&self) -> Result<(), ReputationRuntimeError> {
        if self.answering.load(std::sync::atomic::Ordering::Acquire) {
            Ok(())
        } else {
            Err(ReputationRuntimeError::InvalidRuntimePolicy)
        }
    }
}
impl ReputationCommittedReadApiV1 for LiveReputationCommittedReaderV1 {
    fn committed_read_projection(
        &self,
    ) -> Result<Arc<ReputationCommittedReadViewV1>, ReputationRuntimeError> {
        self.ensure_answering()?;
        self.committed.committed_read_projection()
    }
    fn committed_snapshot_by_id(
        &self,
        snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        self.ensure_answering()?;
        self.committed.committed_snapshot_by_id(snapshot_id)
    }
    fn committed_events_after(
        &self,
        sequence: u64,
    ) -> Result<Vec<ReputationSnapshotEventV1>, ReputationRuntimeError> {
        self.event_reads
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.ensure_answering()?;
        let mut events = self.committed.committed_events_after(sequence)?;
        events.extend(
            self.published
                .lock()
                .expect("published events")
                .iter()
                .filter(|event| event.sequence > sequence)
                .cloned(),
        );
        Ok(events)
    }
    fn committed_read_changes(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<u64>, ReputationRuntimeError> {
        self.ensure_answering()?;
        self.runtime
            .lock()
            .expect("runtime sender")
            .as_ref()
            .map(tokio::sync::watch::Sender::subscribe)
            .ok_or(ReputationRuntimeError::InvalidRuntimePolicy)
    }
}
#[derive(Debug)]
struct FailingReputationCommittedReaderV1;
impl ReputationCommittedReadApiV1 for FailingReputationCommittedReaderV1 {
    fn committed_read_projection(
        &self,
    ) -> Result<Arc<ReputationCommittedReadViewV1>, ReputationRuntimeError> {
        Err(ReputationRuntimeError::InvalidRuntimePolicy)
    }
    fn committed_snapshot_by_id(
        &self,
        _snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        Err(ReputationRuntimeError::InvalidRuntimePolicy)
    }
    fn committed_events_after(
        &self,
        _sequence: u64,
    ) -> Result<Vec<ReputationSnapshotEventV1>, ReputationRuntimeError> {
        Err(ReputationRuntimeError::InvalidRuntimePolicy)
    }
    fn committed_read_changes(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<u64>, ReputationRuntimeError> {
        Err(ReputationRuntimeError::InvalidRuntimePolicy)
    }
}
fn attach_reputation_committed_projection(
    app: &mut SharedAppState,
    projection: ReputationCommittedReadProjectionV1,
) {
    let retained_snapshots = projection
        .latest
        .iter()
        .map(|committed| committed.signed_result.snapshot.clone())
        .collect();
    attach_reputation_committed_history(app, projection, retained_snapshots);
}
fn attach_reputation_committed_history(
    app: &mut SharedAppState,
    projection: ReputationCommittedReadProjectionV1,
    retained_snapshots: Vec<ReputationSnapshotV1>,
) {
    Arc::get_mut(app)
        .expect("unique app state")
        .sorafs_reputation_committed_reader = Some(Arc::new(
        StaticReputationCommittedReaderV1::new(projection, retained_snapshots),
    ));
}
