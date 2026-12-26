//! Logical lanes of one strict circuit and the workers that serve them.
//!
//! A worker owns its handler and both halves of the byte bridge. Each lane
//! that the peer opens gets exactly one answer to its own direction: FIN once
//! the handler has succeeded and its output is queued, otherwise RESET. The
//! peer may open another lane when it has seen that answer and has finished
//! its own direction, so it never has to guess when a slot is free.

use super::{strict_transport::StrictOutbound, *};
use iroha_crypto::soranet::constant_rate::Delivery;
use tokio::sync::{OwnedSemaphorePermit, oneshot};

pub(super) type StrictLaneKey = (MuxChannel, u64);

/// Bytes buffered between a handler and the schedule in each direction. Four
/// cells keep the schedule full while a handler is being rescheduled.
const LANE_BUFFER_BYTES: usize = 4 * CONSTANT_RATE_CELL_BYTES;

/// A peer broke the lane rules, or a worker panicked. Both end the circuit.
#[derive(Debug, Error)]
pub(super) enum StrictLaneError {
    #[error("strict lane worker failed: {0}")]
    Worker(#[from] tokio::task::JoinError),
    #[error("strict lane identifier {0} does not exceed every earlier one")]
    ReusedIdentifier(u64),
    #[error("strict lane opened before an earlier lane was finished")]
    TooManyLanes,
    #[error("strict lane {0} is not open")]
    NotOpen(u64),
    #[error("strict lane {0} received more than the delivery window")]
    Overrun(u64),
}

struct StrictLane {
    input: mpsc::Sender<Delivery>,
    reset: oneshot::Sender<()>,
}

pub(super) struct StrictLanes {
    outbound: StrictOutbound,
    /// Lanes whose incoming direction is open.
    open: HashMap<StrictLaneKey, StrictLane>,
    workers: JoinSet<()>,
    budget: Arc<Semaphore>,
    newest: u64,
}

impl StrictLanes {
    pub(super) fn new(outbound: StrictOutbound, maximum_lanes: usize) -> Self {
        Self {
            outbound,
            open: HashMap::new(),
            workers: JoinSet::new(),
            budget: Arc::new(Semaphore::new(maximum_lanes)),
            newest: 0,
        }
    }

    /// Wait for the next transition. Cover never reaches the mux, so a failed
    /// worker must be noticed even when no more payload arrives.
    pub(super) async fn next(
        &mut self,
        inbound: &mut mpsc::Receiver<Delivery>,
    ) -> Result<Option<Delivery>, StrictLaneError> {
        loop {
            tokio::select! {
                Some(completed) = self.workers.join_next() => completed?,
                delivery = inbound.recv() => return Ok(delivery),
            }
        }
    }

    /// Start the worker of a new lane. `route` then feeds it, beginning with
    /// the transition that opened it.
    pub(super) fn open<F, U>(
        &mut self,
        key: StrictLaneKey,
        class: AuthenticatedCellClass,
        handler: F,
    ) -> Result<(), StrictLaneError>
    where
        F: FnOnce(DuplexStream) -> U + Send + 'static,
        U: std::future::Future<Output = io::Result<()>> + Send + 'static,
    {
        if key.1 <= self.newest {
            return Err(StrictLaneError::ReusedIdentifier(key.1));
        }
        let slot = Arc::clone(&self.budget)
            .try_acquire_owned()
            .map_err(|_| StrictLaneError::TooManyLanes)?;
        self.newest = key.1;
        // The delivery window bounds the unread payload of the circuit, so this
        // queue cannot fill even if one lane holds the whole window.
        let (input, pending) = mpsc::channel(CONSTANT_RATE_DELIVERY_WINDOW);
        let (reset, cancelled) = oneshot::channel();
        self.workers.spawn(serve(
            self.outbound.clone(),
            key,
            class,
            slot,
            pending,
            cancelled,
            handler,
        ));
        self.open.insert(key, StrictLane { input, reset });
        Ok(())
    }

    /// Hand one transition to its lane.
    pub(super) fn route(&mut self, delivery: Delivery) -> Result<(), StrictLaneError> {
        let key = (delivery.frame.channel, delivery.frame.lane_id);
        let flags = delivery.frame.flags;
        if flags.is_reset() {
            // The worker may have finished already. Nothing is left to stop.
            if let Some(lane) = self.open.remove(&key) {
                let _ = lane.reset.send(());
            }
            return Ok(());
        }
        let lane = self.open.get(&key).ok_or(StrictLaneError::NotOpen(key.1))?;
        // A closed queue belongs to a worker that has already answered. The
        // peer may not know yet, so discard what it still sends.
        if let Err(mpsc::error::TrySendError::Full(_)) = lane.input.try_send(delivery) {
            return Err(StrictLaneError::Overrun(key.1));
        }
        if flags.is_fin() {
            self.open.remove(&key);
        }
        Ok(())
    }

    /// Stop every worker and wait until each has released its resources.
    pub(super) async fn shutdown(mut self) {
        self.open.clear();
        self.workers.shutdown().await;
    }
}

async fn serve<F, U>(
    outbound: StrictOutbound,
    key: StrictLaneKey,
    class: AuthenticatedCellClass,
    slot: OwnedSemaphorePermit,
    pending: mpsc::Receiver<Delivery>,
    cancelled: oneshot::Receiver<()>,
    handler: F,
) where
    F: FnOnce(DuplexStream) -> U + Send + 'static,
    U: std::future::Future<Output = io::Result<()>> + Send,
{
    let frame = |flags, payload| {
        MuxFlags::new(flags)
            .and_then(|flags| MuxFrame::new(key.0, class, key.1, flags, payload))
            .expect("lane frames are canonical")
    };
    let mut opened = 0;
    let succeeded = {
        let (consumer, bridge) = tokio::io::duplex(LANE_BUFFER_BYTES);
        let (mut reader, writer) = tokio::io::split(bridge);
        let egress = async {
            let mut buffer = [0; CONSTANT_RATE_MAX_PAYLOAD_BYTES];
            loop {
                let n = reader.read(&mut buffer).await?;
                if n == 0 {
                    return Ok::<_, io::Error>(());
                }
                let flags = MuxFlags::OPEN & !opened;
                outbound.send(frame(flags, buffer[..n].to_vec())).await?;
                opened = MuxFlags::OPEN;
            }
        };
        let work = async {
            let work = async { tokio::try_join!(handler(consumer), egress).map(|_| ()) };
            tokio::pin!(work);
            tokio::select! {
                finished = &mut work => finished,
                () = feed(pending, writer) => work.await,
            }
        };
        // Leaving this block drops the input queue, which returns the credit
        // of every frame that the handler did not read.
        let finished = tokio::select! {
            biased;
            Ok(()) = cancelled => None,
            finished = work => Some(finished),
        };
        match finished {
            Some(Err(error)) => {
                warn!(channel = ?key.0, kind = ?error.kind(), "strict lane handler failed");
                false
            }
            Some(Ok(())) => true,
            None => false,
        }
    };
    let unopened = MuxFlags::OPEN & !opened;
    // Either answer frees the slot before the peer can learn of it. There is
    // no one left to answer once the schedule has stopped accepting frames.
    if !succeeded {
        drop(slot);
        outbound.reset(frame(unopened | MuxFlags::RESET, Vec::new()));
    } else if let Ok(room) = outbound.reserve(class).await {
        drop(slot);
        room.send(frame(unopened | MuxFlags::FIN, Vec::new()));
    }
}

/// Copy the peer's bytes to the handler and signal EOF only after its FIN.
/// Returns early when the handler has stopped reading.
async fn feed(mut pending: mpsc::Receiver<Delivery>, mut writer: impl AsyncWrite + Unpin) {
    while let Some(delivery) = pending.recv().await {
        if writer.write_all(&delivery.frame.payload).await.is_err() {
            return;
        }
        if delivery.frame.flags.is_fin() {
            let _ = writer.shutdown().await;
            return;
        }
    }
    // The dispatcher went away without a FIN. It is about to stop this worker,
    // and the handler must not mistake that for the end of its input.
    std::future::pending().await
}

#[cfg(test)]
mod tests;
