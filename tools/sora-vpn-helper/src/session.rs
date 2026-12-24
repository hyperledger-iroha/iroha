//! A paid session across its circuits.
//!
//! The tunnel interface stays up while no circuit exists, so nothing leaves the host outside the
//! tunnel. The host's packets are discarded meanwhile: they would be stale after a reconnect.

use std::{
    future::Future,
    net::{Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};

use iroha_data_model::soranet::{vpn_packet::VpnClientAddressesV1, vpn_session::VpnCircuitEndV1};
use rand::RngExt as _;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::watch,
    time::{Instant, sleep, sleep_until},
};

use crate::{
    payment::Payer,
    tunnel::{
        CellIdentity, Circuit, CircuitError, CircuitIo, PacketDevice, SessionStatus,
        wait_until_stopped,
    },
};

/// Pause before the first repeated attempt, and the longest pause.
const RETRY_FIRST: Duration = Duration::from_millis(500);
const RETRY_LONGEST: Duration = Duration::from_secs(30);
/// A circuit that lasted this long makes the next pause short again.
const STABLE_CIRCUIT: Duration = Duration::from_secs(30);

/// Way to reach the relay of one session.
pub trait Connector {
    /// Reading half of the tunnel stream.
    type Reader: AsyncRead + Unpin;
    /// Writing half of the tunnel stream.
    type Writer: AsyncWrite + Unpin;
    /// End of the circuit as the relay reports it.
    type Ended: Future<Output = Option<VpnCircuitEndV1>> + Unpin;

    /// Authenticate the relay and open the tunnel stream of a new circuit.
    fn connect(
        &mut self,
        payer: &mut Payer,
    ) -> impl Future<Output = Result<ConnectedIo<Self>, CircuitError>>;
}

/// Stream that a [`Connector`] opens.
pub type ConnectedIo<C> =
    CircuitIo<<C as Connector>::Reader, <C as Connector>::Writer, <C as Connector>::Ended>;
type ConnectedCircuit<C> =
    Circuit<<C as Connector>::Reader, <C as Connector>::Writer, <C as Connector>::Ended>;

/// How a session ended.
#[derive(Debug)]
pub enum SessionEnd {
    /// The user ended it.
    Stopped,
    /// The paid ticket expired.
    Expired,
    /// No further circuit can continue it.
    Failed(CircuitError),
}

/// Session whose relay has accepted the ticket.
pub struct Session<C: Connector, N> {
    connector: C,
    payer: Payer,
    identity: CellIdentity,
    addresses: VpnClientAddressesV1,
    status: Arc<SessionStatus>,
    now_ms: N,
    expires: Instant,
    first: Option<ConnectedCircuit<C>>,
}

impl<C: Connector, N: Fn() -> u64> Session<C, N> {
    /// Establish the first circuit. The relay meters nothing before [`Self::run`] pays for it.
    ///
    /// # Errors
    /// Returns why there is no circuit. This is not retried: the user learns of it at once.
    pub async fn open(
        mut connector: C,
        mut payer: Payer,
        padding_budget_ms: u16,
        now_ms: N,
    ) -> Result<Self, CircuitError> {
        let ticket = payer.ticket();
        let identity = CellIdentity::new(ticket.session_id, padding_budget_ms);
        let addresses = VpnClientAddressesV1 {
            ipv4: Ipv4Addr::from(ticket.client_ipv4_address),
            ipv6: Ipv6Addr::from(ticket.client_ipv6_address),
        };
        // A step of the wall clock must not extend the session.
        let lifetime = Duration::from_millis(ticket.expires_at_ms.saturating_sub(now_ms()));
        let expires = Instant::now() + lifetime;
        let io = connector.connect(&mut payer).await?;
        let first = Circuit::attach(io, identity, &mut payer, &now_ms).await?;
        Ok(Self {
            connector,
            payer,
            identity,
            addresses,
            status: Arc::default(),
            now_ms,
            expires,
            first: Some(first),
        })
    }

    /// Progress that can be read while the session runs.
    #[must_use]
    pub fn status(&self) -> Arc<SessionStatus> {
        Arc::clone(&self.status)
    }

    /// Carry the packets of `device` until the session is over. `stop` becoming true, or losing
    /// its sender, ends it.
    pub async fn run<D: PacketDevice>(
        mut self,
        device: &D,
        mut stop: watch::Receiver<bool>,
    ) -> SessionEnd {
        let expires = self.expires;
        let (ending, mut ended) = watch::channel(false);
        let mut circuits = std::pin::pin!(self.circuits(device, &mut ended));
        let end = tokio::select! {
            biased;
            () = wait_until_stopped(&mut stop) => SessionEnd::Stopped,
            () = sleep_until(expires) => SessionEnd::Expired,
            error = &mut circuits => {
                return error.map_or(SessionEnd::Stopped, SessionEnd::Failed);
            }
        };
        ending.send_replace(true);
        circuits.await;
        end
    }

    /// Serve circuits until `stop`, or until the returned error makes another one useless.
    async fn circuits<D: PacketDevice>(
        &mut self,
        device: &D,
        stop: &mut watch::Receiver<bool>,
    ) -> Option<CircuitError> {
        let mut retry = RETRY_FIRST;
        let mut circuit = self.first.take();
        loop {
            let error = match circuit.take() {
                Some(circuit) => {
                    let started = Instant::now();
                    let served = circuit
                        .serve(&mut self.payer, device, self.addresses, &self.status, stop)
                        .await;
                    self.status.set_connected(false);
                    if started.elapsed() >= STABLE_CIRCUIT {
                        retry = RETRY_FIRST;
                    }
                    served.err()?
                }
                None => {
                    let pause = retry.mul_f64(rand::rng().random_range(0.5..=1.0));
                    retry = (retry * 2).min(RETRY_LONGEST);
                    let next = async {
                        sleep(pause).await;
                        let io = self.connector.connect(&mut self.payer).await?;
                        Circuit::attach(io, self.identity, &mut self.payer, &self.now_ms).await
                    };
                    tokio::select! {
                        biased;
                        () = wait_until_stopped(stop) => return None,
                        error = discard(device) => return Some(error),
                        next = next => match next {
                            Ok(next) => {
                                circuit = Some(next);
                                continue;
                            }
                            Err(error) => error,
                        }
                    }
                }
            };
            if error.is_final() {
                return Some(error);
            }
        }
    }
}

/// Read and drop what the host sends. Ends only when the interface fails.
async fn discard<D: PacketDevice>(device: &D) -> CircuitError {
    let mut packet = [0_u8; u16::MAX as usize];
    loop {
        if let Err(error) = device.recv(&mut packet).await {
            return CircuitError::Device(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::atomic::{AtomicU32, Ordering},
    };

    use tokio::sync::mpsc;

    use super::*;
    use crate::test_support::{
        MemoryDevice, OPENED_MS, RelayEnded, RelayReader, RelaySide, RelayWriter,
        TICKET_LIFETIME_MS, addresses, circuit, ipv4_packet, payer, terms,
    };

    /// Connects to a scripted relay, except where an outcome was prepared.
    struct TestConnector {
        relays: mpsc::UnboundedSender<RelaySide>,
        failures: VecDeque<CircuitError>,
        attempts: Arc<AtomicU32>,
    }

    impl Connector for TestConnector {
        type Reader = RelayReader;
        type Writer = RelayWriter;
        type Ended = RelayEnded;

        async fn connect(&mut self, _payer: &mut Payer) -> Result<ConnectedIo<Self>, CircuitError> {
            let earlier = self.attempts.fetch_add(1, Ordering::Relaxed);
            // Leave out the first attempt, which is never retried.
            if earlier > 0
                && let Some(error) = self.failures.pop_front()
            {
                return Err(error);
            }
            let (client, relay) = circuit();
            self.relays.send(relay).expect("the test still runs");
            Ok(client)
        }
    }

    /// Run a session whose circuits reach `relay`. Returns its end and the number of attempts.
    async fn run(
        device: &MemoryDevice,
        failures: impl IntoIterator<Item = CircuitError>,
        relay: impl AsyncFnOnce(
            mpsc::UnboundedReceiver<RelaySide>,
            watch::Sender<bool>,
            Arc<SessionStatus>,
        ),
    ) -> (SessionEnd, u32) {
        let (relays, mut accepted) = mpsc::unbounded_channel();
        let attempts = Arc::new(AtomicU32::new(0));
        let connector = TestConnector {
            relays,
            failures: failures.into_iter().collect(),
            attempts: Arc::clone(&attempts),
        };
        let (stop, stopped) = watch::channel(false);
        let started = Instant::now();
        let now_ms = || OPENED_MS + started.elapsed().as_millis() as u64;
        let (session, first) = tokio::join!(
            Session::open(connector, payer(OPENED_MS), 10, now_ms),
            async {
                let mut relay = accepted.recv().await.expect("first circuit");
                relay.expect_attach_and_send(&terms()).await;
                relay
            }
        );
        let session = session.expect("session");
        let status = session.status();
        assert!(!status.connected());
        // Hand the first circuit to the script like the later ones. The session drops its connector
        // when it ends, and that tells the script that no further circuit follows.
        let (circuits, script) = mpsc::unbounded_channel();
        circuits.send(first).expect("script");
        let forward = async move {
            while let Some(relay) = accepted.recv().await {
                if circuits.send(relay).is_err() {
                    break;
                }
            }
        };
        // A script that ends must not stop the session, so one sender outlives it.
        let (end, (), ()) = tokio::join!(
            session.run(device, stopped),
            relay(script, stop.clone(), status),
            forward
        );
        (end, attempts.load(Ordering::Relaxed))
    }

    fn lost() -> CircuitError {
        CircuitError::Connect("no route".to_owned())
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_circuit_is_replaced_without_stale_packets() {
        let device = MemoryDevice::default();
        let packet = |length| ipv4_packet(addresses().ipv4, [203, 0, 114, 9].into(), length);
        let (end, attempts) = run(
            &device,
            [lost(), lost()],
            async |mut relays, stop, status| {
                let mut relay = relays.recv().await.expect("circuit");
                let first = relay.expect_voucher().await.voucher.body;
                device.offer(&packet(100));
                assert_eq!(relay.receive_packet().await, packet(100));
                assert!(status.connected());
                relay.end(None);

                device.offer(&packet(200));
                device.drained().await;
                assert!(!status.connected());
                let mut relay = relays.recv().await.expect("next circuit");
                relay.expect_attach_and_send(&terms()).await;
                let resumed = relay.expect_voucher().await.voucher.body;
                assert_eq!(resumed.sequence, first.sequence + 1);
                device.offer(&packet(300));
                assert_eq!(relay.receive_packet().await, packet(300));
                assert_eq!(status.traffic(), (400, 0));
                stop.send_replace(true);
                relay.expect_close_and_confirm().await;
            },
        )
        .await;
        assert!(matches!(end, SessionEnd::Stopped));
        assert_eq!(attempts, 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_ticket_ends_the_session() {
        let device = MemoryDevice::default();
        let refused = CircuitError::Ended(VpnCircuitEndV1::TicketRefused);
        let (end, attempts) = run(&device, [lost(), refused], async |mut relays, _stop, _| {
            let relay = relays.recv().await.expect("circuit");
            relay.end(None);
            assert!(relays.recv().await.is_none(), "no further circuit");
        })
        .await;
        assert!(matches!(
            end,
            SessionEnd::Failed(CircuitError::Ended(VpnCircuitEndV1::TicketRefused))
        ));
        assert_eq!(attempts, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn the_session_closes_when_its_ticket_expires() {
        let device = MemoryDevice::default();
        let started = Instant::now();
        let (end, _) = run(&device, [], async |mut relays, _stop, _| {
            let relay = relays.recv().await.expect("circuit");
            relay.expect_close_and_confirm().await;
        })
        .await;
        assert!(matches!(end, SessionEnd::Expired));
        assert_eq!(started.elapsed().as_secs(), TICKET_LIFETIME_MS / 1_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_without_a_circuit_retries_at_a_limited_rate_until_it_is_stopped() {
        let device = MemoryDevice::default();
        let failures = std::iter::repeat_with(lost).take(10_000);
        let (end, attempts) = run(&device, failures, async |mut relays, stop, _| {
            relays.recv().await.expect("circuit").end(None);
            sleep(Duration::from_secs(300)).await;
            stop.send_replace(true);
        })
        .await;
        assert!(matches!(end, SessionEnd::Stopped));
        // One attempt in 15 to 30 s, after a few quick ones.
        assert!((12..=30).contains(&attempts), "{attempts} attempts");
    }

    #[tokio::test(start_paused = true)]
    async fn an_interface_that_fails_between_circuits_ends_the_session() {
        let device = MemoryDevice::default();
        let failures = std::iter::repeat_with(lost).take(10_000);
        let (end, _) = run(&device, failures, async |mut relays, _stop, _| {
            relays.recv().await.expect("circuit").end(None);
            sleep(Duration::from_secs(1)).await;
            device.fail();
            assert!(relays.recv().await.is_none(), "no further circuit");
        })
        .await;
        assert!(matches!(end, SessionEnd::Failed(CircuitError::Device(_))));
    }
}
