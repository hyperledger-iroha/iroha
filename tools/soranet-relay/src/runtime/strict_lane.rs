//! The handler and both halves of its bridge share one task. RESET drops
//! all three futures together, without manufacturing a successful EOF.

use super::*;
use tokio::sync::oneshot;

pub(super) struct StrictLane {
    input: mpsc::Sender<MuxFrame>,
    // Keep the queue open until the worker observes RESET, even if the
    // worker and dispatcher run on different threads.
    reset: oneshot::Sender<mpsc::Sender<MuxFrame>>,
}

impl StrictLane {
    pub(super) async fn next_frame(
        inbound: &mut mpsc::Receiver<MuxFrame>,
        tasks: &mut JoinSet<StrictLaneKey>,
        owners: &mut HashSet<StrictLaneKey>,
    ) -> Result<Option<MuxFrame>, StrictLaneTaskError> {
        loop {
            // Cover never reaches the mux. Notice a failed worker even
            // when no more payload arrives. If both branches are ready,
            // release all completed owners before admitting another OPEN.
            tokio::select! {
                Some(completed) = tasks.join_next() => release_strict_lane_task(completed, owners)?,
                frame = inbound.recv() => {
                    reap_completed_strict_lane_tasks(tasks, owners)?;
                    return Ok(frame);
                }
            }
        }
    }

    pub(super) fn spawn<F, U>(
        tasks: &mut JoinSet<StrictLaneKey>,
        connection: Connection,
        outbound: mpsc::Sender<MuxFrame>,
        key: StrictLaneKey,
        class: AuthenticatedCellClass,
        handler: F,
    ) -> Self
    where
        F: FnOnce(DuplexStream) -> U + Send + 'static,
        U: std::future::Future<Output = io::Result<()>> + Send,
    {
        // One repair can release a full window. Each queued frame is bounded
        // by one cell. A slow reader must never block the circuit dispatcher.
        let (input, mut pending) = mpsc::channel::<MuxFrame>(CONSTANT_RATE_DELIVERY_WINDOW);
        let (reset, cancelled) = oneshot::channel();
        tasks.spawn(async move {
            let (consumer, bridge) = tokio::io::duplex(CONSTANT_RATE_CELL_BYTES);
            let (mut reader, mut writer) = tokio::io::split(bridge);
            let mut opened = false;
            let send = |flags, payload| {
                let frame = MuxFlags::new(flags)
                    .and_then(|flags| MuxFrame::new(key.0, class, key.1, flags, payload))
                    .map_err(io::Error::other)?;
                outbound
                    .try_send(frame)
                    .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))
            };
            let result = {
                let ingress = async {
                    while let Some(frame) = pending.recv().await {
                        writer.write_all(&frame.payload).await?;
                        if frame.flags.is_fin() {
                            return writer.shutdown().await;
                        }
                    }
                    Err(io::ErrorKind::UnexpectedEof.into())
                };
                let egress = async {
                    let mut buffer = [0; CONSTANT_RATE_MAX_PAYLOAD_BYTES];
                    loop {
                        let n = reader.read(&mut buffer).await?;
                        if n == 0 {
                            return Ok::<_, io::Error>(());
                        }
                        send(
                            if opened { 0 } else { MuxFlags::OPEN },
                            buffer[..n].to_vec(),
                        )?;
                        opened = true;
                    }
                };
                tokio::select! {
                    biased;
                    Ok(_) = cancelled => Ok(false),
                    completed = async { tokio::try_join!(ingress, handler(consumer), egress) } => {
                        completed.map(|_| true)
                    }
                }
            };
            // RESET is legal in the reverse direction only after a reverse
            // OPEN. A failed handler must never generate a success FIN.
            let terminal = match result {
                Ok(true) => send(
                    if opened {
                        MuxFlags::FIN
                    } else {
                        MuxFlags::OPEN | MuxFlags::FIN
                    },
                    Vec::new(),
                ),
                Ok(false) if opened => send(MuxFlags::RESET, Vec::new()),
                Ok(false) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = terminal {
                warn!(kind = ?error.kind(), "strict lane bridge failed");
                connection.close(
                    VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE),
                    b"strict lane bridge failed",
                );
            }
            key
        });
        Self { input, reset }
    }

    pub(super) fn route(
        lanes: &mut HashMap<StrictLaneKey, Self>,
        frame: MuxFrame,
    ) -> io::Result<()> {
        let key = (frame.channel, frame.lane_id);
        if frame.flags.is_reset() {
            let lane = lanes.remove(&key).ok_or(io::ErrorKind::NotFound)?;
            return lane
                .reset
                .send(lane.input)
                .map_err(|_| io::ErrorKind::BrokenPipe.into());
        }
        let lane = lanes.get(&key).ok_or(io::ErrorKind::NotFound)?;
        let fin = frame.flags.is_fin();
        lane.input
            .try_send(frame)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        if fin {
            lanes.remove(&key);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
