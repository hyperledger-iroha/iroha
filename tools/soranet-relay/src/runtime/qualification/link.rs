//! An impaired loopback link with a transmit tap.
//!
//! Every UDP packet leaves through [`TapSocket::try_send`], the last point
//! before the kernel. The tap records its size and time there. Loss, delay,
//! reordering, duplication, a bottleneck queue and a packet size limit then
//! apply to the encrypted packet, so neither endpoint can observe the fault.
//! Fault decisions follow a seed. Their timing still depends on the host.

use quinn::{
    AsyncUdpSocket, Runtime as _, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use rand::{RngExt as _, SeedableRng as _, rngs::StdRng};
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    io::{self, IoSliceMut},
    net::{SocketAddr, UdpSocket},
    pin::Pin,
    sync::{Arc, Mutex, mpsc},
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

/// Faults applied to one sending direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LinkProfile {
    pub(super) delay: Duration,
    /// Uniform extra delay in `0..=jitter`. Packets may overtake each other.
    pub(super) jitter: Duration,
    pub(super) loss: f64,
    /// Probability of entering, and of leaving, a state that loses every packet.
    pub(super) burst: Option<(f64, f64)>,
    pub(super) duplicate: f64,
    /// Probability of holding a packet back by `reorder_by`.
    pub(super) reorder: f64,
    pub(super) reorder_by: Duration,
    /// Largest UDP payload that the path carries. Larger packets disappear.
    pub(super) mtu: usize,
    /// Bottleneck rate in bits per second and its queue limit in bytes.
    pub(super) bottleneck: Option<(u64, usize)>,
}

impl LinkProfile {
    pub(super) const CLEAR: Self = Self {
        delay: Duration::ZERO,
        jitter: Duration::ZERO,
        loss: 0.0,
        burst: None,
        duplicate: 0.0,
        reorder: 0.0,
        reorder_by: Duration::ZERO,
        mtu: usize::MAX,
        bottleneck: None,
    };

    pub(super) const fn delayed(millis: u64) -> Self {
        let mut profile = Self::CLEAR;
        profile.delay = Duration::from_millis(millis);
        profile
    }
}

/// One packet handed to the kernel, or to the fault model in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Departure {
    pub(super) at: Instant,
    pub(super) bytes: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct LinkCounts {
    pub(super) offered: u64,
    pub(super) lost: u64,
    pub(super) queue_dropped: u64,
    pub(super) too_large: u64,
    pub(super) duplicated: u64,
}

struct Packet {
    due: Instant,
    order: u64,
    destination: SocketAddr,
    bytes: Vec<u8>,
}

impl PartialEq for Packet {
    fn eq(&self, other: &Self) -> bool {
        (self.due, self.order) == (other.due, other.order)
    }
}
impl Eq for Packet {}
impl PartialOrd for Packet {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Packet {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.due, self.order).cmp(&(other.due, other.order))
    }
}

/// Decide the fate of each packet. Kept free of I/O so that the fault model
/// itself has deterministic tests.
struct FaultModel {
    profile: LinkProfile,
    rng: StdRng,
    in_burst: bool,
    link_free_at: Option<Instant>,
    counts: LinkCounts,
}

impl FaultModel {
    fn new(profile: LinkProfile, seed: u64) -> Self {
        Self {
            profile,
            rng: StdRng::seed_from_u64(seed),
            in_burst: false,
            link_free_at: None,
            counts: LinkCounts::default(),
        }
    }

    fn chance(&mut self, probability: f64) -> bool {
        probability > 0.0 && self.rng.random::<f64>() < probability
    }

    /// Return the delivery times of one packet: none when lost, two when duplicated.
    fn route(&mut self, now: Instant, bytes: usize) -> [Option<Instant>; 2] {
        self.counts.offered += 1;
        if bytes > self.profile.mtu {
            self.counts.too_large += 1;
            return [None, None];
        }
        if let Some((enter, leave)) = self.profile.burst {
            let flips = self.chance(if self.in_burst { leave } else { enter });
            self.in_burst ^= flips;
        }
        if self.in_burst || self.chance(self.profile.loss) {
            self.counts.lost += 1;
            return [None, None];
        }
        let mut start = now;
        if let Some((bits_per_second, queue_bytes)) = self.profile.bottleneck {
            let free_at = self.link_free_at.map_or(now, |free| free.max(now));
            let backlog = free_at - now;
            let queued = backlog.as_secs_f64() * bits_per_second as f64 / 8.0;
            if queued + bytes as f64 > queue_bytes as f64 {
                self.counts.queue_dropped += 1;
                return [None, None];
            }
            let serialization =
                Duration::from_secs_f64(bytes as f64 * 8.0 / bits_per_second as f64);
            start = free_at + serialization;
            self.link_free_at = Some(start);
        }
        let mut due = start + self.profile.delay;
        if !self.profile.jitter.is_zero() {
            due += self.profile.jitter.mul_f64(self.rng.random::<f64>());
        }
        if self.chance(self.profile.reorder) {
            due += self.profile.reorder_by;
        }
        let copy = self.chance(self.profile.duplicate).then(|| {
            self.counts.duplicated += 1;
            due
        });
        [Some(due), copy]
    }
}

struct Tap {
    departures: Vec<Departure>,
    faults: FaultModel,
    order: u64,
}

/// A real loopback socket whose outgoing packets cross the fault model.
pub(super) struct TapSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    tap: Mutex<Tap>,
    wire: mpsc::Sender<Packet>,
}

impl std::fmt::Debug for TapSocket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("TapSocket").finish_non_exhaustive()
    }
}

impl TapSocket {
    /// Bind `address`. Its outgoing path has these faults from the first packet on, as a real
    /// path does, so they meet the handshake and the first cells too.
    pub(super) fn bind(
        address: SocketAddr,
        profile: LinkProfile,
        seed: u64,
    ) -> io::Result<Arc<Self>> {
        let socket = crate::udp_socket::bind(address)?;
        assert!(socket.local_addr()?.ip().is_loopback());
        let outgoing = socket.try_clone()?;
        let inner = quinn::TokioRuntime.wrap_udp_socket(socket)?;
        let (wire, packets) = mpsc::channel::<Packet>();
        // A dedicated thread keeps the simulated path out of the runtime under
        // test. It exits once both endpoints have dropped the socket.
        thread::Builder::new()
            .name("soranet-link".to_owned())
            .spawn(move || run_wire(&outgoing, &packets))?;
        Ok(Arc::new(Self {
            inner,
            tap: Mutex::new(Tap {
                departures: Vec::new(),
                faults: FaultModel::new(profile, seed),
                order: 0,
            }),
            wire,
        }))
    }

    /// Discard earlier records and return the start of the observation.
    pub(super) fn restart(&self) -> Instant {
        let mut tap = self.tap.lock().unwrap();
        tap.departures.clear();
        tap.faults.counts = LinkCounts::default();
        Instant::now()
    }

    pub(super) fn observed(&self) -> (Vec<Departure>, LinkCounts) {
        let tap = self.tap.lock().unwrap();
        (tap.departures.clone(), tap.faults.counts)
    }
}

fn run_wire(socket: &UdpSocket, packets: &mpsc::Receiver<Packet>) {
    let mut pending: BinaryHeap<Reverse<Packet>> = BinaryHeap::new();
    loop {
        let now = Instant::now();
        while pending.peek().is_some_and(|Reverse(next)| next.due <= now) {
            let Reverse(packet) = pending.pop().expect("peeked packet");
            // A full loopback buffer is one more form of loss.
            let _ = socket.send_to(&packet.bytes, packet.destination);
        }
        let wait = pending
            .peek()
            .map_or(Duration::from_secs(1), |Reverse(next)| {
                next.due.saturating_duration_since(Instant::now())
            });
        match packets.recv_timeout(wait) {
            Ok(packet) => pending.push(Reverse(packet)),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

impl AsyncUdpSocket for TapSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        assert!(transmit.destination.ip().to_canonical().is_loopback());
        let at = Instant::now();
        let segment = transmit.segment_size.unwrap_or(transmit.contents.len());
        let mut tap = self.tap.lock().unwrap();
        for bytes in transmit.contents.chunks(segment.max(1)) {
            tap.departures.push(Departure {
                at,
                bytes: bytes.len(),
            });
            for due in tap.faults.route(at, bytes.len()).into_iter().flatten() {
                tap.order += 1;
                let packet = Packet {
                    due,
                    order: tap.order,
                    destination: transmit.destination,
                    bytes: bytes.to_vec(),
                };
                if self.wire.send(packet).is_err() {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
            }
        }
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.inner.poll_recv(cx, bufs, meta)
    }

    // Leave segmentation available. The tap splits a batch into the packets
    // that the network would carry, all with the same departure time.
    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

#[test]
fn fault_model_is_reproducible_and_counts_every_packet_once() {
    let mut profile = LinkProfile::delayed(10);
    profile.jitter = Duration::from_millis(3);
    profile.loss = 0.1;
    profile.burst = Some((0.02, 0.4));
    profile.duplicate = 0.05;
    let start = Instant::now();
    let run = |seed| {
        let mut model = FaultModel::new(profile, seed);
        let fates: Vec<_> = (0..2_000)
            .map(|slot| model.route(start + Duration::from_millis(5) * slot, 1_060))
            .collect();
        (fates, model.counts)
    };
    let (fates, counts) = run(7);
    assert_eq!((fates.clone(), counts), run(7));
    assert_ne!(fates, run(8).0);
    let absent = fates.iter().filter(|fate| fate[0].is_none()).count() as u64;
    let copies = fates.iter().filter(|fate| fate[1].is_some()).count() as u64;
    assert_eq!(counts.offered, 2_000);
    assert_eq!((counts.lost, counts.duplicated), (absent, copies));
    assert!(absent > 200 && copies > 50, "{counts:?}");
    for (slot, due) in fates.iter().enumerate() {
        let sent = start + Duration::from_millis(5) * slot as u32;
        if let Some(due) = due[0] {
            assert!((10..=13).contains(&(due - sent).as_millis()));
        }
    }
}

#[test]
fn fault_model_bounds_the_bottleneck_queue_and_the_packet_size() {
    let mut profile = LinkProfile::CLEAR;
    // One 1,000-byte packet takes a millisecond. The queue holds three.
    profile.bottleneck = Some((8_000_000, 3_000));
    profile.mtu = 1_000;
    let mut model = FaultModel::new(profile, 1);
    let now = Instant::now();
    let due: Vec<_> = (0..5).map(|_| model.route(now, 1_000)[0]).collect();
    let after = |millis| Some(now + Duration::from_millis(millis));
    assert_eq!(due, [after(1), after(2), after(3), None, None]);
    assert_eq!(model.route(now, 1_001), [None, None]);
    // The queue drains at the bottleneck rate.
    let later = now + Duration::from_millis(2);
    assert_eq!(model.route(later, 1_000)[0], after(4));
    assert_eq!(
        model.counts,
        LinkCounts {
            offered: 7,
            queue_dropped: 2,
            too_large: 1,
            ..LinkCounts::default()
        }
    );
}
