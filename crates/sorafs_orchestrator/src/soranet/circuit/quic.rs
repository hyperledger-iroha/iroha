//! Outbound ordered QUIC for a single private-read hop.
//!
//! The caller owns the UDP endpoint, a trust store and DNS policy. Each dial
//! consumes one signed destination. This module opens no listener, uses no
//! ambient resolver and never tries a different address after failure.
use super::{MAX_LIFETIME, ReadDeadline, RelayTarget};
use futures::future::BoxFuture;
use iroha_crypto::soranet::{
    certificate::{is_public_relay_ip, validate_quic_multiaddr},
    handshake::SORANET_QUIC_ALPN,
};
use quinn::{
    ClientConfig, Connection, Dir, Endpoint, RecvStream, SendStream, Side, StreamId,
    TransportConfig,
    crypto::rustls::{HandshakeData, QuicClientConfig},
    rustls::{self, RootCertStore, pki_types::CertificateDer},
};
use std::{
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    num::NonZeroUsize,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    task::{Context, Poll, ready},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Sleep, sleep_until, timeout_at},
};

/// Maximum number of addresses accepted in a single DNS response.
pub const MAX_ANSWERS: usize = 32;
const CREDIT: u32 = 2 * (u16::MAX as u32 + 2);

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

// SRCv2 validates canonical host syntax, transport, port and literal IP policy.
// Resolve only the selected signed name. Reject the entire answer set if one
// record violates policy, even when the first address would have been safe.
async fn destination<F, U>(address: &str, resolve: F) -> io::Result<SocketAddr>
where
    F: FnOnce(String) -> U,
    U: Future<Output = io::Result<Vec<IpAddr>>>,
{
    validate_quic_multiaddr(address).map_err(|_| denied())?;
    let mut fields = address.split('/').skip(1);
    let family = fields.next().ok_or_else(denied)?;
    let host = fields.next().ok_or_else(denied)?;
    let port = fields
        .nth(1)
        .ok_or_else(denied)?
        .parse()
        .map_err(|_| denied())?;
    let ip = match family {
        "ip4" | "ip6" => {
            let ip = host.parse::<IpAddr>().map_err(|_| denied())?;
            if ip != ip.to_canonical() {
                return Err(denied());
            }
            ip
        }
        "dns" | "dns4" | "dns6" => {
            let addresses = resolve(host.to_owned()).await.map_err(|_| denied())?;
            if addresses.len() > MAX_ANSWERS
                || addresses.iter().any(|&ip| {
                    !is_public_relay_ip(ip)
                        || ip != ip.to_canonical()
                        || (family == "dns4" && !ip.is_ipv4())
                        || (family == "dns6" && !ip.is_ipv6())
                })
            {
                return Err(denied());
            }
            *addresses.first().ok_or_else(denied)?
        }
        _ => return Err(denied()),
    };
    Ok(SocketAddr::new(ip, port))
}

/// An outbound endpoint with separate limits on live operations and open
/// connections. Clones share both limits.
#[derive(Clone)]
pub struct ReadConnector {
    endpoint: Arc<Mutex<Endpoint>>,
    max_open: usize,
    config: ClientConfig,
    slots: Arc<Semaphore>,
}

impl ReadConnector {
    /// Use independent certificate roots and a dedicated client endpoint per
    /// privacy context. Dial only through clones of this connector. Reusing
    /// an endpoint also shares its UDP port and connection ID generator.
    /// `active` covers DNS through stream drop. `max_open` includes QUIC
    /// connections still draining, so allow headroom for sequential reads.
    ///
    /// # Errors
    /// Rejects empty trust roots, invalid limits or unusable TLS policy.
    pub fn new(
        endpoint: Endpoint,
        roots: RootCertStore,
        active: NonZeroUsize,
        max_open: NonZeroUsize,
    ) -> io::Result<Self> {
        if roots.is_empty() || active.get() > Semaphore::MAX_PERMITS || active > max_open {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| denied())?
        .with_root_certificates(roots)
        .with_no_client_auth();
        tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
        tls.enable_early_data = false;
        tls.resumption = rustls::client::Resumption::disabled();
        let mut transport = TransportConfig::default();
        transport
            .allow_spin(false)
            .max_concurrent_bidi_streams(0u32.into())
            .max_concurrent_uni_streams(0u32.into())
            .datagram_receive_buffer_size(None)
            .datagram_send_buffer_size(0)
            .stream_receive_window(CREDIT.into())
            .receive_window(CREDIT.into())
            .send_window(u64::from(CREDIT))
            .max_idle_timeout(Some(MAX_LIFETIME.try_into().map_err(|_| denied())?));
        let crypto = QuicClientConfig::try_from(tls).map_err(|_| denied())?;
        let mut config = ClientConfig::new(Arc::new(crypto));
        config
            .token_store(Arc::new(quinn::NoneTokenStore))
            .transport_config(Arc::new(transport));
        Ok(Self {
            endpoint: Arc::new(Mutex::new(endpoint)),
            max_open: max_open.get(),
            config,
            slots: Arc::new(Semaphore::new(active.get())),
        })
    }

    fn available_endpoint(&self) -> io::Result<MutexGuard<'_, Endpoint>> {
        let endpoint = self.endpoint.lock().map_err(|_| denied())?;
        if endpoint.open_connections() >= self.max_open {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(endpoint)
    }

    /// Open client bidirectional stream zero after verifying TLS identity,
    /// negotiated ALPN and the signed leaf public-key pin. A literal needs no
    /// lookup. For DNS the callback receives the exact signed name and must
    /// return the full answer set in preference order, bounded by [`MAX_ANSWERS`].
    ///
    /// # Errors
    /// Fails without queueing when full. Rejects expired targets, unusable DNS
    /// answers, a failed handshake or any mismatch before opening a stream.
    pub async fn connect<F, U>(&self, target: RelayTarget, resolve: F) -> io::Result<ReadStream>
    where
        F: FnOnce(String) -> U,
        U: Future<Output = io::Result<Vec<IpAddr>>>,
    {
        target.check_deadline()?;
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))?;
        timeout_at(target.dial_deadline().at, async {
            // Do not disclose the next hop to DNS if draining connections
            // already occupy all slots. Recheck after the resolver yields.
            drop(self.available_endpoint()?);
            target.check_deadline()?;
            let endpoint = target.endpoint();
            let address = destination(&endpoint.quic_multiaddr, resolve).await?;
            target.check_deadline()?;
            // Register the connection atomically with the capacity check
            // across clones. Never hold this lock across an await.
            let connecting = {
                let transport = self.available_endpoint()?;
                target.check_deadline()?;
                transport
                    .connect_with(self.config.clone(), address, &endpoint.tls_server_name)
                    .map_err(|_| denied())?
            };
            // Quinn implicitly closes with code zero on last handle drop.
            // Arm a failure close before checking the peer or awaiting credit.
            let transport = ReadConnection {
                connection: connecting.await.map_err(|_| denied())?,
                acknowledged: false,
                read: ReceiveState::Open,
            };
            let connection = &transport.connection;
            let remote = connection.remote_address();
            let handshake = connection
                .handshake_data()
                .and_then(|value| value.downcast::<HandshakeData>().ok())
                .ok_or_else(denied)?;
            let peer = connection
                .peer_identity()
                .and_then(|value| value.downcast::<Vec<CertificateDer<'static>>>().ok())
                .ok_or_else(denied)?;
            if SocketAddr::new(remote.ip().to_canonical(), remote.port()) != address {
                return Err(denied());
            }
            target.verify_tls_peer(
                handshake.protocol.as_deref().ok_or_else(denied)?,
                peer.first().ok_or_else(denied)?.as_ref(),
            )?;
            target.check_deadline()?;
            let (send, recv) = connection.open_bi().await.map_err(|_| denied())?;
            target.check_deadline()?;
            if recv.is_0rtt()
                || send.id() != StreamId::new(Side::Client, Dir::Bi, 0)
                || recv.id() != send.id()
            {
                return Err(denied());
            }
            Ok(ReadStream {
                transport,
                deadline: target.deadline,
                read_timer: Box::pin(sleep_until(target.deadline.at)),
                write_timer: Box::pin(sleep_until(target.deadline.at)),
                send,
                recv,
                fin: None,
                _slot: slot,
            })
        })
        .await?
    }
}

#[derive(Clone, Copy)]
enum ReceiveState {
    Open,
    Eof,
    Reset(quinn::VarInt),
    Failed(io::ErrorKind),
}

struct ReadConnection {
    connection: Connection,
    acknowledged: bool,
    read: ReceiveState,
}

impl Drop for ReadConnection {
    fn drop(&mut self) {
        let completed = self.acknowledged && matches!(self.read, ReceiveState::Eof);
        self.connection.close(u32::from(!completed).into(), b"");
    }
}

/// A single ordered stream. Shutdown waits for the request FIN to be
/// acknowledged. Dropping the stream closes its dedicated connection and
/// releases admission capacity even on cancellation or error.
pub struct ReadStream {
    transport: ReadConnection,
    deadline: ReadDeadline,
    // Sleep retains only the latest waker. Each half of a split stream may
    // be waiting in its own task, including when shutdown is pending.
    read_timer: Pin<Box<Sleep>>,
    write_timer: Pin<Box<Sleep>>,
    send: SendStream,
    recv: RecvStream,
    fin: Option<BoxFuture<'static, io::Result<()>>>,
    _slot: OwnedSemaphorePermit,
}

impl ReadStream {
    // Keep the absolute deadline when a record adapter issues several
    // transport operations in one poll, or a peer never acknowledges FIN.
    fn check(
        deadline: ReadDeadline,
        timer: Pin<&mut Sleep>,
        cx: &mut Context<'_>,
    ) -> io::Result<()> {
        deadline.check()?;
        if timer.poll(cx).is_ready() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

impl AsyncRead for ReadStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Self::check(self.deadline, self.read_timer.as_mut(), cx)?;
        let before = buf.remaining();
        match self.transport.read {
            ReceiveState::Eof => return Poll::Ready(Ok(())),
            ReceiveState::Failed(kind) => return Poll::Ready(Err(kind.into())),
            ReceiveState::Reset(code) => {
                return Poll::Ready(Err(quinn::ReadError::Reset(code).into()));
            }
            ReceiveState::Open if before == 0 => return Poll::Ready(Ok(())),
            ReceiveState::Open => {}
        }
        if let Err(error) = ready!(AsyncRead::poll_read(Pin::new(&mut self.recv), cx, buf)) {
            // Quinn reports Reset only once and then returns EOF. Keep the
            // failure terminal without retaining any peer-supplied text.
            if let Some(quinn::ReadError::Reset(code)) =
                error.get_ref().and_then(|source| source.downcast_ref())
            {
                self.transport.read = ReceiveState::Reset(*code);
                return Poll::Ready(Err(quinn::ReadError::Reset(*code).into()));
            }
            self.transport.read = ReceiveState::Failed(error.kind());
            return Poll::Ready(Err(error.kind().into()));
        }
        if let Err(error) = self.deadline.check() {
            buf.set_filled(buf.capacity() - before);
            self.transport.read = ReceiveState::Failed(error.kind());
            return Poll::Ready(Err(error));
        }
        if buf.remaining() == before {
            self.transport.read = ReceiveState::Eof;
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for ReadStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Self::check(self.deadline, self.write_timer.as_mut(), cx)?;
        if self.fin.is_some() || self.transport.acknowledged {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Pin::new(&mut self.send)
            .poll_write(cx, bytes)
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Self::check(self.deadline, self.write_timer.as_mut(), cx)?;
        Pin::new(&mut self.send).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Self::check(self.deadline, self.write_timer.as_mut(), cx)?;
        if self.transport.acknowledged {
            return Poll::Ready(Ok(()));
        }
        if self.fin.is_none() {
            self.send
                .finish()
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            let stopped = self.send.stopped();
            self.fin = Some(Box::pin(async move {
                match stopped.await {
                    Ok(None) => Ok(()),
                    _ => Err(io::ErrorKind::BrokenPipe.into()),
                }
            }));
        }
        let result = ready!(self.fin.as_mut().expect("FIN started").as_mut().poll(cx));
        self.fin = None;
        self.deadline.check()?;
        self.transport.acknowledged = result.is_ok();
        Poll::Ready(result)
    }
}

#[cfg(test)]
pub(in crate::soranet) mod loopback;
#[cfg(test)]
mod tests;
