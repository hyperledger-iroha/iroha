//! One paid session from its bootstrap to the removal of its interface.
use crate::{
    address::{ParsedCidr, derive_interface_name, parse_cidr_list},
    admission::BootstrapAuthenticator,
    error::BackendError,
    tun::PacketDevice,
    wire::{VPN_BACKEND_STATUS_READY, VpnBackendBootstrap, validate_bootstrap_semantics},
};
use iroha_data_model::soranet::vpn_packet::{
    VPN_PACKET_PREFIX_LEN, VpnClientAddressesV1, VpnPacketDirectionV1, VpnPacketStreamDecoder,
    frame_vpn_packet, validate_vpn_packet_v1,
};
use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, Ipv6Addr},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    sync::{Notify, watch},
    time::timeout,
};

const BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(5);
/// Time allowed for removing the previous tunnel of a session that reconnects. The relay waits
/// 15 s for the start of a session, so this must stay well below that.
const SUPERSEDE_TIMEOUT: Duration = Duration::from_secs(10);
/// A relay that stops reading for this long is broken. It must exceed the time
/// a relay pauses a session that waits for a payment voucher.
pub const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_STATUS_MESSAGE_BYTES: usize = 512;

/// Creates and removes the network attachment of one session.
pub trait TunnelHost: Send + Sync + 'static {
    /// Packet device returned for a session.
    type Device: PacketDevice;
    /// State needed to undo the attachment.
    type Attachment: Send + 'static;
    /// Creates the device and connects it to the host network. Called on a
    /// blocking thread; `may_continue` turns false when the daemon stops.
    ///
    /// # Errors
    ///
    /// Returns an error after undoing a partial attachment.
    fn attach(
        &self,
        session: &SessionRuntimeConfig,
        may_continue: &dyn Fn() -> bool,
    ) -> Result<(Self::Device, Self::Attachment), BackendError>;
    /// Undoes [`Self::attach`]. Called on a blocking thread.
    ///
    /// # Errors
    ///
    /// Returns every failure after trying all steps.
    fn detach(
        &self,
        device: Self::Device,
        attachment: Self::Attachment,
    ) -> Result<(), BackendError>;
}

/// Checked parameters of one session.
#[derive(Debug, Clone)]
pub struct SessionRuntimeConfig {
    /// Interface derived from the session identifier.
    pub interface_name: String,
    /// Tunnel MTU.
    pub mtu: u16,
    pub(crate) tunnel_addresses: Vec<ParsedCidr>,
    pub(crate) session_routes: Vec<ParsedCidr>,
    /// Addresses assigned to the client.
    pub client_addresses: VpnClientAddressesV1,
}
impl SessionRuntimeConfig {
    /// Checks a bootstrap and derives the interface it uses.
    ///
    /// # Errors
    ///
    /// Returns an error when the bootstrap is outside the accepted corridor.
    pub fn from_bootstrap(
        interface_prefix: &str,
        default_mtu: u16,
        bootstrap: &VpnBackendBootstrap,
    ) -> Result<Self, BackendError> {
        validate_bootstrap_semantics(bootstrap)?;
        Ok(Self {
            interface_name: derive_interface_name(interface_prefix, &bootstrap.session_id_hex)?,
            mtu: if bootstrap.mtu_bytes == 0 {
                default_mtu
            } else {
                bootstrap.mtu_bytes
            },
            tunnel_addresses: parse_cidr_list(&bootstrap.server_tunnel_addresses)?,
            session_routes: parse_cidr_list(&bootstrap.session_routes)?,
            client_addresses: VpnClientAddressesV1 {
                ipv4: Ipv4Addr::from(bootstrap.client_ipv4_address),
                ipv6: Ipv6Addr::from(bootstrap.client_ipv6_address),
            },
        })
    }
}

/// Serves every session of one daemon.
pub struct SessionServer<H> {
    host: H,
    authenticator: BootstrapAuthenticator,
    interface_prefix: String,
    default_mtu: u16,
    active: ActiveSessions,
    stopping: watch::Sender<bool>,
}
impl<H: TunnelHost> SessionServer<H> {
    /// Creates a server that starts without sessions.
    #[must_use]
    pub fn new(
        host: H,
        authenticator: BootstrapAuthenticator,
        interface_prefix: String,
        default_mtu: u16,
    ) -> Self {
        Self {
            host,
            authenticator,
            interface_prefix,
            default_mtu,
            active: ActiveSessions::default(),
            stopping: watch::channel(false).0,
        }
    }
    /// The host network owner.
    pub fn host(&self) -> &H {
        &self.host
    }
    /// Asks every session to end. Each one still removes its interface.
    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }
    /// Authenticates one relay connection and carries its packets until either
    /// side closes, the daemon stops, or the same session connects again.
    ///
    /// # Errors
    ///
    /// Returns why the session failed. The peer receives the reason of a
    /// refused bootstrap.
    pub async fn serve<S>(self: &Arc<Self>, mut stream: S) -> Result<(), BackendError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let mut stopping = self.stopping.subscribe();
        let admitted = tokio::select! {
            admitted = self.admit(&mut stream) => admitted,
            () = signalled(&mut stopping) => Err(stopped()),
        };
        // The slot is released only after the interface and its connections are gone, so the next
        // tunnel of this client address never meets the previous one.
        let (session, mut slot) = match admitted {
            Ok(admitted) => admitted,
            Err(error) => return Err(refuse(&mut stream, error).await),
        };
        let server = Arc::clone(self);
        let interface_name = session.interface_name.clone();
        let packet_read_mtu = usize::from(session.mtu);
        let client_addresses = session.client_addresses;
        let attached = tokio::task::spawn_blocking(move || {
            server.host.attach(&session, &|| !*server.stopping.borrow())
        })
        .await
        .unwrap_or_else(|error| {
            Err(BackendError::State(format!(
                "VPN tunnel setup worker failed: {error}"
            )))
        });
        let (device, attachment) = match attached {
            Ok(attached) => attached,
            Err(error) => return Err(refuse(&mut stream, error).await),
        };
        let dropped = DroppedPackets::default();
        let result = async {
            write_vpn_backend_status(&mut stream, true, "ready").await?;
            eprintln!("vpn backend accepted authenticated session on interface {interface_name}");
            tokio::select! {
                result = carry_packets(&device, &mut stream, packet_read_mtu, client_addresses, &dropped) => result,
                () = signalled(&mut stopping) => Ok(()),
                () = signalled(&mut slot.superseded) => Ok(()),
            }
        }
        .await;
        eprintln!(
            "vpn backend session on interface {interface_name} ended; dropped {} client and {} return packet(s) outside its corridor",
            dropped.from_client.load(Ordering::Relaxed),
            dropped.to_client.load(Ordering::Relaxed),
        );
        let server = Arc::clone(self);
        let detached = tokio::task::spawn_blocking(move || server.host.detach(device, attachment))
            .await
            .unwrap_or_else(|error| {
                Err(BackendError::State(format!(
                    "VPN cleanup worker failed: {error}"
                )))
            });
        match (result, detached) {
            (result, Ok(())) => result,
            (Ok(()), Err(error)) => Err(error),
            (Err(error), Err(cleanup_error)) => Err(BackendError::State(format!(
                "{error}; cleanup failed: {cleanup_error}"
            ))),
        }
    }
    async fn admit<S>(
        &self,
        stream: &mut S,
    ) -> Result<(SessionRuntimeConfig, SessionSlot<'_>), BackendError>
    where
        S: AsyncRead + Unpin,
    {
        let bootstrap = timeout(BOOTSTRAP_TIMEOUT, self.authenticator.read_bootstrap(stream))
            .await
            .map_err(|_| BackendError::State("vpn backend bootstrap timed out".to_owned()))??;
        let session = SessionRuntimeConfig::from_bootstrap(
            &self.interface_prefix,
            self.default_mtu,
            &bootstrap,
        )?;
        let slot = timeout(
            SUPERSEDE_TIMEOUT,
            self.active.enter(session.client_addresses.ipv4),
        )
        .await
        .map_err(|_| {
            BackendError::State("the previous tunnel of this address is still closing".to_owned())
        })?;
        Ok((session, slot))
    }
}

/// At most one tunnel per client address. A new authenticated connection for an
/// address ends the previous tunnel and waits until it is gone. The previous one
/// belongs to the same session, or to one whose lease has ended: the ledger gives
/// an address, which is one pair of an IPv4 and an IPv6 address, to one lease at a time.
#[derive(Default)]
struct ActiveSessions {
    superseded: Mutex<HashMap<Ipv4Addr, watch::Sender<bool>>>,
    released: Notify,
}
impl ActiveSessions {
    async fn enter(&self, address: Ipv4Addr) -> SessionSlot<'_> {
        loop {
            // Registered before the check, so a release in between is not missed.
            let mut released = std::pin::pin!(self.released.notified());
            released.as_mut().enable();
            {
                let mut superseded = self.lock();
                let Some(previous) = superseded.get(&address) else {
                    let (sender, receiver) = watch::channel(false);
                    superseded.insert(address, sender);
                    return SessionSlot {
                        sessions: self,
                        address,
                        superseded: receiver,
                    };
                };
                previous.send_replace(true);
            }
            released.await;
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Ipv4Addr, watch::Sender<bool>>> {
        // Every update is one map operation, so a panic cannot leave it half done.
        self.superseded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}
struct SessionSlot<'a> {
    sessions: &'a ActiveSessions,
    address: Ipv4Addr,
    superseded: watch::Receiver<bool>,
}
impl Drop for SessionSlot<'_> {
    fn drop(&mut self) {
        self.sessions.lock().remove(&self.address);
        self.sessions.released.notify_waiters();
    }
}

/// Packets that were refused at the tunnel boundary, without their contents.
#[derive(Debug, Default)]
struct DroppedPackets {
    from_client: AtomicU64,
    to_client: AtomicU64,
}

async fn carry_packets<D, S>(
    device: &D,
    stream: &mut S,
    packet_read_mtu: usize,
    client_addresses: VpnClientAddressesV1,
    dropped: &DroppedPackets,
) -> Result<(), BackendError>
where
    D: PacketDevice,
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    tokio::select! {
        result = tun_to_socket_loop(
            device,
            &mut writer,
            packet_read_mtu,
            client_addresses,
            &dropped.to_client,
        ) => result,
        result = socket_to_tun_loop(
            device,
            &mut reader,
            packet_read_mtu,
            client_addresses,
            &dropped.from_client,
        ) => result,
    }
}
/// Sends the client's packets to the relay. Anything else the kernel or the
/// Internet put on the interface is dropped, never fatal: any remote host could
/// otherwise end a paid session.
async fn tun_to_socket_loop<D: PacketDevice, W: AsyncWrite + Unpin>(
    device: &D,
    writer: &mut W,
    packet_read_mtu: usize,
    client_addresses: VpnClientAddressesV1,
    dropped: &AtomicU64,
) -> Result<(), BackendError> {
    let mut frame_buf = vec![0u8; VPN_PACKET_PREFIX_LEN + packet_read_mtu];
    loop {
        let packet_len = device.recv(&mut frame_buf[VPN_PACKET_PREFIX_LEN..]).await?;
        if packet_len == 0 {
            continue;
        }
        let frame = &mut frame_buf[..VPN_PACKET_PREFIX_LEN + packet_len];
        if validate_vpn_packet_v1(
            &frame[VPN_PACKET_PREFIX_LEN..],
            client_addresses,
            VpnPacketDirectionV1::ToClient,
        )
        .is_err()
        {
            dropped.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let framed = frame_vpn_packet(frame, packet_read_mtu)?.framed();
        timeout(SOCKET_WRITE_TIMEOUT, writer.write_all(framed))
            .await
            .map_err(|_| BackendError::State("vpn backend socket write timed out".to_owned()))??;
    }
}
/// Sends relay packets to the interface until the relay closes its side.
///
/// There is no idle limit: the relay ends a session whose vouchers or lease run
/// out, and the socket closes if the relay process dies.
async fn socket_to_tun_loop<D: PacketDevice, R: AsyncRead + Unpin>(
    device: &D,
    reader: &mut R,
    maximum_packet_bytes: usize,
    client_addresses: VpnClientAddressesV1,
    dropped: &AtomicU64,
) -> Result<(), BackendError> {
    let mut decoder = VpnPacketStreamDecoder::new(maximum_packet_bytes);
    let mut buf = vec![0u8; 4096];
    loop {
        let read = reader.read(&mut buf).await?;
        if read == 0 {
            return Ok(());
        }
        decoder.push(&buf[..read]);
        while let Some(packet) = decoder.next_packet()? {
            let packet = packet.packet();
            if validate_vpn_packet_v1(packet, client_addresses, VpnPacketDirectionV1::FromClient)
                .is_err()
            {
                dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            match device.send(packet).await {
                Ok(written) if written == packet.len() => {}
                Ok(written) => {
                    return Err(BackendError::State(format!(
                        "vpn backend TUN write accepted {written} of {} packet bytes",
                        packet.len()
                    )));
                }
                // A device that is momentarily out of buffers loses the packet.
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(nix::libc::ENOBUFS | nix::libc::ENOMEM)
                    ) =>
                {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn stopped() -> BackendError {
    BackendError::State("vpn backend shutdown was requested".to_owned())
}
/// Waits until the flag is set or its sender is gone.
async fn signalled(flag: &mut watch::Receiver<bool>) {
    let _ = flag.wait_for(|set| *set).await;
}
/// Tells the relay why its session was refused, then returns that reason.
async fn refuse<W: AsyncWrite + Unpin>(writer: &mut W, error: BackendError) -> BackendError {
    let message = error.to_string();
    let end = message.floor_char_boundary(MAX_STATUS_MESSAGE_BYTES);
    // The relay may already be gone; the original error is what matters.
    let _ = write_vpn_backend_status(writer, false, &message[..end]).await;
    error
}
async fn write_vpn_backend_status<W: AsyncWrite + Unpin>(
    writer: &mut W,
    ready: bool,
    message: &str,
) -> Result<(), BackendError> {
    let len = u16::try_from(message.len())
        .map_err(|_| BackendError::State("vpn backend status message is too long".to_owned()))?;
    let mut frame = vec![if ready { VPN_BACKEND_STATUS_READY } else { 0 }];
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(message.as_bytes());
    timeout(SOCKET_WRITE_TIMEOUT, writer.write_all(&frame))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "vpn backend status write timed out",
            )
        })??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        replay::unix_time_ms,
        test_support::{
            authenticator, bootstrap, client_addresses, frame, ipv4_packet, set_ipv4_checksum,
            sign, wire,
        },
        tun::TunDevice,
    };
    use std::{fs::File, os::fd::OwnedFd, os::unix::net::UnixDatagram};
    use tokio::io::DuplexStream;

    const REMOTE: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);

    fn datagram_device() -> (TunDevice, UnixDatagram) {
        let (device, peer) = UnixDatagram::pair().expect("datagram pair");
        device.set_nonblocking(true).expect("nonblocking device");
        peer.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("bounded peer read");
        let device = TunDevice::from_owned_file(File::from(OwnedFd::from(device))).expect("device");
        (device, peer)
    }
    /// A host whose sessions use in-memory devices and leave an event log.
    #[derive(Default)]
    struct MemoryHost {
        events: Mutex<Vec<String>>,
        peers: Mutex<Vec<UnixDatagram>>,
    }
    impl MemoryHost {
        fn log(&self, event: &str, interface: &str) {
            self.events
                .lock()
                .expect("events")
                .push(format!("{event} {interface}"));
        }
        fn events(&self) -> Vec<String> {
            self.events.lock().expect("events").clone()
        }
    }
    impl TunnelHost for MemoryHost {
        type Device = TunDevice;
        type Attachment = String;
        fn attach(
            &self,
            session: &SessionRuntimeConfig,
            may_continue: &dyn Fn() -> bool,
        ) -> Result<(TunDevice, String), BackendError> {
            if !may_continue() {
                return Err(stopped());
            }
            let (device, peer) = datagram_device();
            self.peers.lock().expect("peers").push(peer);
            self.log("attach", &session.interface_name);
            Ok((device, session.interface_name.clone()))
        }
        fn detach(&self, _device: TunDevice, interface: String) -> Result<(), BackendError> {
            // Long enough that a hasty reconnect would be seen to overlap.
            std::thread::sleep(Duration::from_millis(50));
            self.log("detach", &interface);
            Ok(())
        }
    }
    fn server() -> (impl Drop, Arc<SessionServer<MemoryHost>>) {
        let (directory, authenticator) = authenticator();
        let server = SessionServer::new(
            MemoryHost::default(),
            authenticator,
            "svpn".to_owned(),
            1280,
        );
        (directory, Arc::new(server))
    }
    /// Connects like the relay and returns its side of the socket and the session task.
    async fn connect(
        server: &Arc<SessionServer<MemoryHost>>,
        nonce: u8,
    ) -> (
        DuplexStream,
        tokio::task::JoinHandle<Result<(), BackendError>>,
    ) {
        connect_with(server, nonce, bootstrap()).await
    }
    async fn connect_with(
        server: &Arc<SessionServer<MemoryHost>>,
        nonce: u8,
        bootstrap: VpnBackendBootstrap,
    ) -> (
        DuplexStream,
        tokio::task::JoinHandle<Result<(), BackendError>>,
    ) {
        let (mut relay, backend) = tokio::io::duplex(8192);
        let server = Arc::clone(server);
        let task = tokio::spawn(async move { server.serve(backend).await });
        let envelope = sign(bootstrap, unix_time_ms().expect("clock"), [nonce; 16]);
        relay.write_all(&frame(&envelope)).await.expect("bootstrap");
        (relay, task)
    }
    async fn read_status(relay: &mut DuplexStream) -> (u8, String) {
        let status = relay.read_u8().await.expect("status");
        let length = relay.read_u16().await.expect("status length");
        let mut message = vec![0; usize::from(length)];
        relay.read_exact(&mut message).await.expect("message");
        (status, String::from_utf8(message).expect("UTF-8 status"))
    }

    #[test]
    fn session_runtime_config_uses_bootstrap_values() {
        let mut bootstrap = bootstrap();
        bootstrap.mtu_bytes = 1400;
        let session =
            SessionRuntimeConfig::from_bootstrap("svpn", 1280, &bootstrap).expect("session config");
        assert_eq!(session.mtu, 1400);
        assert_eq!(session.tunnel_addresses.len(), 2);
        assert_eq!(session.interface_name, "svpnaabbccddaab");
        assert_eq!(session.client_addresses.ipv4, Ipv4Addr::new(10, 10, 0, 2));
        bootstrap.mtu_bytes = 0;
        let session =
            SessionRuntimeConfig::from_bootstrap("svpn", 1280, &bootstrap).expect("session config");
        assert_eq!(session.mtu, 1280);
    }
    #[tokio::test]
    async fn return_traffic_keeps_packet_boundaries_and_drops_nonconforming_packets() {
        let (device, peer) = datagram_device();
        let client = client_addresses();
        let small = ipv4_packet(REMOTE, client.ipv4);
        let mut large = small.clone();
        large.resize(512, 0xAB);
        large[2..4].copy_from_slice(&512u16.to_be_bytes());
        set_ipv4_checksum(&mut large);
        // What the kernel sends into a fresh interface: an ICMPv6 router solicitation.
        let solicitation = crate::test_support::ipv6_packet(
            "fe80::1".parse().expect("link-local"),
            "ff02::2".parse().expect("all routers"),
        );
        for packet in [&large[..], &[0xFF], &solicitation, &small] {
            peer.send(packet).expect("queue packet");
        }
        let expected = [
            &512u16.to_be_bytes()[..],
            &large,
            &(small.len() as u16).to_be_bytes(),
            &small,
        ]
        .concat();
        // A seven-byte pipe forces short writes.
        let (mut writer, mut reader) = tokio::io::duplex(7);
        let dropped = AtomicU64::new(0);
        let mut wire = vec![0u8; expected.len()];
        tokio::select! {
            result = tun_to_socket_loop(&device, &mut writer, 512, client, &dropped) => {
                panic!("a nonconforming packet ended the session: {result:?}")
            }
            read = timeout(Duration::from_secs(5), reader.read_exact(&mut wire)) => {
                read.expect("bounded read").expect("both conforming packets");
            }
        }
        assert_eq!(wire, expected);
        assert_eq!(dropped.load(Ordering::Relaxed), 2);
    }
    #[tokio::test]
    async fn client_traffic_drops_nonconforming_packets_but_a_broken_frame_is_fatal() {
        let (device, peer) = datagram_device();
        let client = client_addresses();
        let good = ipv4_packet(client.ipv4, REMOTE);
        let lan = ipv4_packet(client.ipv4, Ipv4Addr::new(192, 168, 1, 1));
        let mut wire = Vec::new();
        for packet in [&good, &lan, &good] {
            wire.extend_from_slice(&(packet.len() as u16).to_be_bytes());
            wire.extend_from_slice(packet);
        }
        let dropped = AtomicU64::new(0);
        socket_to_tun_loop(&device, &mut wire.as_slice(), 1280, client, &dropped)
            .await
            .expect("a protected destination must not end the session");
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        let mut buffer = [0u8; 64];
        for _ in 0..2 {
            let length = peer.recv(&mut buffer).expect("conforming packet");
            assert_eq!(&buffer[..length], good);
        }
        // An impossible length leaves the stream position unknown.
        socket_to_tun_loop(&device, &mut &[0xFF, 0xFF][..], 1280, client, &dropped)
            .await
            .expect_err("frame length outside the corridor");
    }
    #[tokio::test(start_paused = true)]
    async fn an_idle_session_stays_open() {
        let (device, _peer) = datagram_device();
        let (mut relay, mut backend) = tokio::io::duplex(4096);
        let dropped = DroppedPackets::default();
        tokio::select! {
            result = carry_packets(&device, &mut backend, 1280, client_addresses(), &dropped) => {
                panic!("idle session ended: {result:?}")
            }
            () = tokio::time::sleep(Duration::from_secs(24 * 3600)) => {}
        }
        relay.write_all(b"").await.expect("still connected");
    }
    #[tokio::test]
    async fn status_frames_match_their_wire_vectors() {
        for (name, ready, message) in [
            ("backend_status_ready", true, "ready"),
            ("backend_status_refused", false, "busy"),
        ] {
            let mut frame = Vec::new();
            write_vpn_backend_status(&mut frame, ready, message)
                .await
                .expect("status");
            assert_eq!(frame, wire(name));
        }
    }
    #[tokio::test]
    async fn a_refused_bootstrap_reports_its_reason() {
        let (_directory, server) = server();
        let (mut relay, backend) = tokio::io::duplex(4096);
        relay.write_all(b"NOTMAGIC").await.expect("bad magic");
        let error = server.serve(backend).await.expect_err("refused");
        let (status, message) = read_status(&mut relay).await;
        assert_ne!(status, VPN_BACKEND_STATUS_READY);
        assert_eq!(message, error.to_string());
        assert!(server.host().events().is_empty());
    }
    #[tokio::test(start_paused = true)]
    async fn a_silent_peer_is_refused_after_the_bootstrap_deadline() {
        let (_directory, server) = server();
        let (mut relay, backend) = tokio::io::duplex(4096);
        let error = server.serve(backend).await.expect_err("silent peer");
        assert!(error.to_string().contains("timed out"));
        assert_ne!(read_status(&mut relay).await.0, VPN_BACKEND_STATUS_READY);
    }
    #[tokio::test]
    async fn reconnecting_a_session_replaces_its_previous_tunnel() {
        let (_directory, server) = server();
        let (mut first, first_task) = connect(&server, 1).await;
        assert_eq!(read_status(&mut first).await.0, VPN_BACKEND_STATUS_READY);
        let (mut second, second_task) = connect(&server, 2).await;
        assert_eq!(read_status(&mut second).await.0, VPN_BACKEND_STATUS_READY);
        first_task.await.expect("task").expect("superseded session");
        assert_eq!(first.read(&mut [0; 1]).await.expect("closed"), 0);
        assert_eq!(
            server.host().events(),
            [
                "attach svpnaabbccddaab",
                "detach svpnaabbccddaab",
                "attach svpnaabbccddaab"
            ]
        );
        drop(second);
        second_task.await.expect("task").expect("orderly end");
    }
    #[tokio::test]
    async fn the_next_session_of_an_address_waits_until_the_previous_tunnel_is_gone() {
        let (_directory, server) = server();
        let (mut first, first_task) = connect(&server, 1).await;
        assert_eq!(read_status(&mut first).await.0, VPN_BACKEND_STATUS_READY);
        let next = VpnBackendBootstrap {
            session_id_hex: "11223344112233441122334411223344".to_owned(),
            ..bootstrap()
        };
        let (mut second, second_task) = connect_with(&server, 2, next).await;
        assert_eq!(read_status(&mut second).await.0, VPN_BACKEND_STATUS_READY);
        first_task.await.expect("task").expect("superseded session");
        assert_eq!(
            server.host().events(),
            [
                "attach svpnaabbccddaab",
                "detach svpnaabbccddaab",
                "attach svpn11223344112"
            ]
        );
        drop(second);
        second_task.await.expect("task").expect("orderly end");
    }
    #[tokio::test]
    async fn stopping_the_server_ends_and_detaches_every_session() {
        let (_directory, server) = server();
        let (mut relay, task) = connect(&server, 1).await;
        assert_eq!(read_status(&mut relay).await.0, VPN_BACKEND_STATUS_READY);
        server.stop();
        task.await.expect("task").expect("orderly end");
        assert_eq!(server.host().events().len(), 2);
        // A connection accepted just before the stop is refused.
        let (_late, late) = tokio::io::duplex(4096);
        let error = server.serve(late).await.expect_err("stopped");
        assert!(error.to_string().contains("shutdown"));
    }
    #[tokio::test]
    async fn a_relay_that_leaves_during_setup_does_not_leak_the_interface() {
        let (_directory, server) = server();
        let (relay, task) = connect(&server, 1).await;
        drop(relay);
        let _ = task.await.expect("task");
        let events = server.host().events();
        assert!(events.is_empty() || events.len() == 2, "{events:?}");
    }
}
