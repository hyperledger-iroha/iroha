//! Best-effort cover for circuits that do not require strict cells.
//!
//! One cover cell leaves in each slot, next to ordinary QUIC streams. An idle
//! circuit therefore never falls silent, but stream payload still shows in the
//! number and the timing of packets. Only strict circuits hide it.

use super::{strict_transport::SlotClock, *};
use iroha_crypto::soranet::constant_rate::TickKind;
use quinn::SendDatagramError;

/// Cover cells of one circuit. A circuit has exactly one kind.
pub(super) struct Cover {
    cell: Bytes,
    interval: Duration,
    kind: Kind,
}

enum Kind {
    /// Cells of a negotiated constant-rate profile. The neighbor cap bounds
    /// their total, so no slot is given up for a budget.
    ConstantRate,
    /// Slow padding of any other circuit, within the budget that all circuits
    /// of the relay share.
    Padding(Option<Arc<PaddingBudget>>),
}

#[derive(Debug, Error)]
enum CoverError {
    #[error(transparent)]
    Datagram(#[from] SendDatagramError),
    #[error(transparent)]
    Budget(#[from] PaddingBudgetError),
}

impl Cover {
    pub(super) fn constant_rate(profile: ConstantRateProfileSpec) -> Self {
        Self {
            cell: Bytes::from_static(&[0; CONSTANT_RATE_CELL_BYTES]),
            interval: milliseconds_to_duration(profile.tick_millis),
            kind: Kind::ConstantRate,
        }
    }

    pub(super) fn padding(
        cell_bytes: u16,
        interval: Duration,
        budget: Option<Arc<PaddingBudget>>,
    ) -> Self {
        Self {
            cell: vec![0; PaddingConfig::clamp_cell_size(cell_bytes).into()].into(),
            interval,
            kind: Kind::Padding(budget),
        }
    }

    /// Send cover until the circuit ends. An empty cell or interval means none.
    pub(super) fn spawn(
        self,
        connection: Connection,
        metrics: Arc<Metrics>,
    ) -> Option<JoinHandle<()>> {
        if self.cell.is_empty() || self.interval.is_zero() {
            return None;
        }
        // Nothing else on such a circuit sends DATAGRAMs, so this is the room
        // that Quinn reports whenever no cell waits.
        let room = connection.datagram_send_buffer_space();
        let mut clock = SlotClock::new(self.interval, TokioInstant::now());
        Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep_until(clock.next_slot()).await;
                let missed = clock.claim(TokioInstant::now());
                if matches!(self.kind, Kind::ConstantRate) {
                    metrics.record_constant_rate_late_slots(missed.into());
                }
                match self.send(&connection, room, &metrics) {
                    Ok(()) => {}
                    Err(CoverError::Datagram(error)) => {
                        // The circuit has ended, or its client takes no DATAGRAMs.
                        debug!(%error, "best-effort cover ended");
                        return;
                    }
                    Err(CoverError::Budget(error)) => {
                        metrics.record_padding_cell_throttled();
                        warn!(%error, "closing circuit without a padding budget");
                        connection.close(0u32.into(), b"padding budget state unavailable");
                        return;
                    }
                }
            }
        }))
    }

    /// Use one slot. An error is permanent.
    fn send(
        &self,
        connection: &Connection,
        room: usize,
        metrics: &Metrics,
    ) -> Result<(), CoverError> {
        let bytes = self.cell.len() as u64;
        // A second waiting cell would only leave as a burst once the path recovers.
        let sent = if connection.datagram_send_buffer_space() < room {
            false
        } else {
            if let Kind::Padding(Some(budget)) = &self.kind
                && !budget.try_acquire(bytes, Instant::now())?
            {
                metrics.record_padding_cell_throttled();
                return Ok(());
            }
            match connection.send_datagram(self.cell.clone()) {
                Ok(()) => true,
                // The path may shrink for a while and then recover.
                Err(SendDatagramError::TooLarge) => false,
                Err(error) => return Err(error.into()),
            }
        };
        match (&self.kind, sent) {
            (Kind::ConstantRate, true) => metrics.record_constant_rate_cell(TickKind::Cover),
            (Kind::ConstantRate, false) => metrics.record_constant_rate_blocked_slot(),
            (Kind::Padding(_), true) => metrics.record_padding_cell_sent(bytes),
            (Kind::Padding(_), false) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::test_quic_pair, *};

    /// Longer than any test should take, so only a hang reaches it.
    const HANG: Duration = Duration::from_secs(60);
    const SLOT: Duration = Duration::from_millis(5);

    /// An ordinary relay connection and a client that takes DATAGRAMs, or not.
    async fn circuit(client_takes_datagrams: bool) -> (Endpoint, Endpoint, Connection, Connection) {
        let mut transport = TransportConfig::default();
        transport.datagram_receive_buffer_size(client_takes_datagrams.then_some(64 * 1_024));
        let client = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        test_quic_pair(client, false, Arc::new(transport)).await
    }

    #[tokio::test]
    async fn each_kind_sends_its_own_cells_and_counts_only_those() {
        let (_server, _client, relay, client) = circuit(true).await;
        let profile = crate::constant_rate::profile_by_name("core").unwrap();
        for (cover, bytes) in [
            (Cover::constant_rate(profile), CONSTANT_RATE_CELL_BYTES),
            (Cover::padding(16, SLOT, None), 16),
        ] {
            let metrics = Arc::new(Metrics::new());
            let task = cover.spawn(relay.clone(), Arc::clone(&metrics)).unwrap();
            timeout(HANG, async {
                // Cells of the previous kind may still arrive.
                let mut received = 0;
                while received < 5 {
                    let cell = client.read_datagram().await.unwrap();
                    assert!(cell.iter().all(|byte| *byte == 0));
                    received += usize::from(cell.len() == bytes);
                }
            })
            .await
            .unwrap();
            task.abort();
            let _ = task.await;
            let counted = metrics.snapshot();
            let (cells, padding) = (counted.constant_rate_cover_cells, counted.padding_cells);
            if bytes == CONSTANT_RATE_CELL_BYTES {
                assert!(cells >= 5 && padding == 0, "{cells} {padding}");
            } else {
                assert!(cells == 0 && padding >= 5, "{cells} {padding}");
            }
        }
    }

    #[tokio::test]
    async fn a_client_without_datagrams_keeps_its_circuit() {
        let (_server, _client, relay, client) = circuit(false).await;
        let metrics = Arc::new(Metrics::new());
        let task = Cover::padding(512, SLOT, None)
            .spawn(relay.clone(), Arc::clone(&metrics))
            .unwrap();
        timeout(HANG, task).await.unwrap().unwrap();
        assert_eq!(metrics.snapshot().padding_cells, 0);
        assert!(relay.close_reason().is_none() && client.close_reason().is_none());
    }

    #[tokio::test]
    async fn an_empty_budget_skips_slots_without_ending_the_cover() {
        let (_server, _client, relay, client) = circuit(true).await;
        let metrics = Arc::new(Metrics::new());
        // Room for one cell. The next one is earned after 200 ms.
        let budget = Arc::new(PaddingBudget::new(5 * 512, 512));
        assert!(budget.try_acquire(4 * 512, Instant::now()).unwrap());
        let task = Cover::padding(512, SLOT, Some(budget))
            .spawn(relay, Arc::clone(&metrics))
            .unwrap();
        timeout(HANG, async {
            for _ in 0..2 {
                assert_eq!(client.read_datagram().await.unwrap().len(), 512);
            }
        })
        .await
        .unwrap();
        task.abort();
        assert!(metrics.snapshot().padding_throttled > 0);
    }

    #[tokio::test]
    async fn no_cell_or_no_interval_means_no_cover() {
        let (_server, _client, relay, _connection) = circuit(true).await;
        for (bytes, interval) in [(0, SLOT), (512, Duration::ZERO)] {
            let metrics = Arc::new(Metrics::new());
            assert!(
                Cover::padding(bytes, interval, None)
                    .spawn(relay.clone(), metrics)
                    .is_none()
            );
        }
        let oversized = Cover::padding(u16::MAX, SLOT, None);
        assert_eq!(
            oversized.cell.len(),
            usize::from(PaddingConfig::max_cell_size_bytes())
        );
    }
}
