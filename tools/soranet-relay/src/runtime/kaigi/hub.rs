//! The relay's one way to reach a hub: a single TLS WebSocket handshake with a configured URL.
//!
//! Nothing a member, a hub or a credential says can change the address, the server name or the
//! accepted certificates. An HTTP redirect is a failed handshake.
//!
//! The host of the URL is resolved once for each route. Every address of the answer is checked
//! before the first is dialled, and only those addresses are dialled. A hub may be on the
//! relay's own host or on a private network, so the check refuses only what no hub can have:
//! the unspecified address, multicast, broadcast and the documentation ranges.
use super::super::{TLS_CERTIFICATE_CHAIN_MAX_BYTES_V1, TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1};
use crate::config::{ConfigError, KaigiHubConfig, read_bounded_trusted_config_file};
use iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_HUB_MESSAGE_MAX_BYTES_V1 as HUB_MESSAGE_MAX_BYTES;
use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject as _};
use rustls_platform_verifier::BuilderVerifierExt as _;
use std::{
    io,
    net::{IpAddr, SocketAddr},
    path::Path,
    str::FromStr as _,
    sync::Arc,
};
use tokio::net::{TcpSocket, TcpStream};
use tokio_rustls::{TlsConnector, client::TlsStream};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{http::Uri, protocol::WebSocketConfig},
};

/// Addresses of a hub name that one route tries.
const HUB_ADDRESSES_MAX: usize = 8;
/// Kernel buffer of each direction. The route itself holds one message per direction.
const HUB_SOCKET_BUFFER_BYTES: u32 = 256 * 1024;
const HUB_READ_BUFFER_BYTES: usize = 16 * 1024;
const WSS_PORT: u16 = 443;

/// Live connection to a hub.
pub(super) type HubSocket = WebSocketStream<TlsStream<TcpStream>>;

/// One configured hub.
pub(super) struct Hub {
    url: String,
    host: String,
    port: u16,
    server_name: ServerName<'static>,
    tls: TlsConnector,
}
impl Hub {
    /// Resolve a validated hub entry and load its certificate authorities.
    pub(super) fn new(config: &KaigiHubConfig) -> Result<Self, ConfigError> {
        let invalid =
            || ConfigError::Routing("kaigi_stream.hubs.ws_url has no usable host".to_owned());
        let uri = Uri::from_str(&config.ws_url).map_err(|_| invalid())?;
        let authority = uri.authority().ok_or_else(invalid)?;
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        Ok(Self {
            url: config.ws_url.clone(),
            port: authority.port_u16().unwrap_or(WSS_PORT),
            server_name: ServerName::try_from(host.clone()).map_err(|_| invalid())?,
            host,
            tls: TlsConnector::from(Arc::new(tls_config(config.trust_anchor_path.as_deref())?)),
        })
    }

    /// The exact configured URL.
    pub(super) fn url(&self) -> &str {
        &self.url
    }

    /// Connect once. The caller bounds the whole attempt in time.
    pub(super) async fn connect(&self) -> io::Result<HubSocket> {
        let tcp = self.connect_tcp().await?;
        tcp.set_nodelay(true)?;
        let tls = self.tls.connect(self.server_name.clone(), tcp).await?;
        let limits = WebSocketConfig::default()
            .read_buffer_size(HUB_READ_BUFFER_BYTES)
            .write_buffer_size(0)
            .max_write_buffer_size(HUB_MESSAGE_MAX_BYTES + 1_024)
            .max_message_size(Some(HUB_MESSAGE_MAX_BYTES))
            .max_frame_size(Some(HUB_MESSAGE_MAX_BYTES));
        let (socket, _) = client_async_with_config(self.url.as_str(), tls, Some(limits))
            .await
            .map_err(io::Error::other)?;
        Ok(socket)
    }

    /// Resolve the configured host once and connect to an address of that answer.
    ///
    /// Nothing is resolved again between the check and the connection, so the address
    /// that was checked is the address that is dialled.
    async fn connect_tcp(&self) -> io::Result<TcpStream> {
        let resolved = tokio::net::lookup_host((self.host.as_str(), self.port)).await?;
        let addresses = hub_addresses(resolved)?;
        connect_first(&addresses).await
    }
}
/// Whether a hub can be at `ip`.
///
/// A hub is a peer that the operator configured. It may be on the public internet, on the
/// relay's own host or on a private network, so loopback and private addresses pass. No
/// host answers at the unspecified address, at a multicast or broadcast address or in a
/// documentation range, so no hub is there. An IPv4-mapped address is judged by its IPv4
/// address, which is where its packets go.
fn can_be_a_hub(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            !(ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.is_documentation())
        }
        IpAddr::V6(ip) => {
            // The standard library has no stable test for the IPv6 documentation ranges,
            // 2001:db8::/32 and 3fff::/20.
            let [a, b, ..] = ip.segments();
            !(ip.is_unspecified()
                || ip.is_multicast()
                || matches!((a, b), (0x2001, 0x0db8) | (0x3fff, 0..=0x0fff)))
        }
    }
}
/// Check every address that a hub's host resolved to, and keep the ones one route tries.
///
/// One address that no hub can have refuses the whole answer as `PermissionDenied`, before
/// anything is dialled: a resolver that names such an address is not believed about the
/// others. The caller logs only the kind of a failure, so this kind is what the operator sees.
fn hub_addresses(resolved: impl IntoIterator<Item = SocketAddr>) -> io::Result<Vec<SocketAddr>> {
    let mut addresses: Vec<SocketAddr> = resolved.into_iter().collect();
    if addresses.iter().any(|address| !can_be_a_hub(address.ip())) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    addresses.truncate(HUB_ADDRESSES_MAX);
    Ok(addresses)
}
/// Connect to the first of `addresses` that accepts. Only these addresses are dialled.
async fn connect_first(addresses: &[SocketAddr]) -> io::Result<TcpStream> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for &address in addresses {
        match connect_address(address).await {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}
async fn connect_address(address: SocketAddr) -> io::Result<TcpStream> {
    let socket = match address {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => TcpSocket::new_v6()?,
    };
    socket.set_send_buffer_size(HUB_SOCKET_BUFFER_BYTES)?;
    socket.set_recv_buffer_size(HUB_SOCKET_BUFFER_BYTES)?;
    socket.connect(address).await
}
fn tls_config(trust_anchor: Option<&Path>) -> Result<rustls::ClientConfig, ConfigError> {
    let invalid =
        |error: rustls::Error| ConfigError::Routing(format!("Kaigi hub TLS verification: {error}"));
    let builder = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(invalid)?;
    let builder = match trust_anchor {
        Some(path) => builder.with_root_certificates(load_trust_anchor(path)?),
        None => builder.with_platform_verifier().map_err(invalid)?,
    };
    Ok(builder.with_no_client_auth())
}
fn load_trust_anchor(path: &Path) -> Result<rustls::RootCertStore, ConfigError> {
    let invalid = |reason: &dyn std::fmt::Display| {
        ConfigError::Routing(format!(
            "Kaigi hub trust anchor {}: {reason}",
            path.display()
        ))
    };
    let pem = read_bounded_trusted_config_file(
        path,
        TLS_CERTIFICATE_CHAIN_MAX_BYTES_V1,
        "Kaigi hub trust anchor",
    )
    .map_err(|error| invalid(&error))?;
    let mut roots = rustls::RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(&pem) {
        if roots.len() == TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1 {
            return Err(invalid(&"too many certificates"));
        }
        let certificate = certificate.map_err(|error| invalid(&error))?;
        roots.add(certificate).map_err(|error| invalid(&error))?;
    }
    if roots.is_empty() {
        return Err(invalid(&"no certificate"));
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::tests::secure_test_tempdir;
    use tokio::net::TcpListener;

    fn config(url: &str, trust_anchor_path: Option<std::path::PathBuf>) -> KaigiHubConfig {
        KaigiHubConfig {
            public_key_hex: String::new(),
            ws_url: url.to_owned(),
            trust_anchor_path,
        }
    }
    fn ip(literal: &str) -> IpAddr {
        literal.parse().expect("address literal")
    }
    fn socket(literal: &str) -> SocketAddr {
        SocketAddr::new(ip(literal), 443)
    }

    #[test]
    fn a_hub_can_be_local_or_private_but_not_where_no_host_answers() {
        // The first and last address of each range, and IPv4-mapped forms.
        for refused in [
            "0.0.0.0",
            "::",
            "224.0.0.0",
            "239.255.255.255",
            "ff00::",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "255.255.255.255",
            "192.0.2.0",
            "192.0.2.255",
            "198.51.100.0",
            "198.51.100.255",
            "203.0.113.0",
            "203.0.113.255",
            "2001:db8::",
            "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff",
            "3fff::",
            "3fff:fff:ffff:ffff:ffff:ffff:ffff:ffff",
            "::ffff:0.0.0.0",
            "::ffff:224.0.0.1",
            "::ffff:255.255.255.255",
            "::ffff:192.0.2.1",
        ] {
            assert!(!can_be_a_hub(ip(refused)), "{refused}");
            // The shared public-address check refuses each of them as well.
            assert!(
                !iroha_crypto::is_public_ip(ip(refused).to_canonical()),
                "{refused}"
            );
        }
        // The operator's own host, private, shared and link-local networks and a NAT64
        // gateway. None of them is public, and a hub may be at each.
        for local in [
            "127.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "10.0.0.5",
            "172.16.0.1",
            "192.168.1.10",
            "100.64.0.1",
            "169.254.1.1",
            "fd00::5",
            "fe80::1",
            "64:ff9b::808:808",
        ] {
            assert!(can_be_a_hub(ip(local)), "{local}");
            assert!(
                !iroha_crypto::is_public_ip(ip(local).to_canonical()),
                "{local}"
            );
        }
        // Public addresses, among them the neighbours of the refused ranges.
        for public in [
            "8.8.8.8",
            "::ffff:8.8.8.8",
            "2606:4700:4700::1111",
            "192.0.1.0",
            "192.0.3.0",
            "198.51.99.255",
            "198.51.101.0",
            "203.0.112.255",
            "203.0.114.0",
            "223.255.255.255",
            "2001:db7:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:db9::",
            "3ffe:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "3fff:1000::",
        ] {
            assert!(
                iroha_crypto::is_public_ip(ip(public).to_canonical()),
                "{public}"
            );
            assert!(can_be_a_hub(ip(public)), "{public}");
        }
    }

    #[test]
    fn one_impossible_address_refuses_the_whole_answer() {
        let public = socket("8.8.8.8");
        let private = socket("10.0.0.5");
        assert_eq!(
            hub_addresses([public, private]).expect("both can be a hub"),
            [public, private]
        );
        for answer in [
            vec![socket("203.0.113.9")],
            vec![public, socket("0.0.0.0")],
            vec![socket("ff02::1"), public],
            vec![public, private, socket("::ffff:192.0.2.1")],
        ] {
            let error = hub_addresses(answer.clone()).expect_err("an impossible address");
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{answer:?}");
        }
    }

    #[test]
    fn a_route_tries_the_first_addresses_of_an_answer_that_was_checked_whole() {
        let mut answer: Vec<SocketAddr> = (1..=10_u8)
            .map(|host| SocketAddr::from(([10, 0, 0, host], 443)))
            .collect();
        assert_eq!(
            hub_addresses(answer.clone()).expect("a private hub"),
            answer[..HUB_ADDRESSES_MAX].to_vec()
        );
        // An address behind the ones a route tries still refuses the answer.
        answer.push(socket("0.0.0.0"));
        let error = hub_addresses(answer).expect_err("an impossible address");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            hub_addresses(Vec::<SocketAddr>::new())
                .expect("an empty answer")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn only_checked_addresses_are_dialled_and_in_their_order() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let open = listener.local_addr().expect("listener address");
        // Nobody listens on the other port.
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("free port");
        let closed = free.local_addr().expect("free address");
        drop(free);

        let addresses = hub_addresses([closed, open]).expect("a hub on this host");
        assert_eq!(addresses, [closed, open]);
        let stream = connect_first(&addresses)
            .await
            .expect("the second address answers");
        assert_eq!(stream.peer_addr().expect("peer address"), open);
        let (_, dialler) = listener.accept().await.expect("accepted connection");
        assert_eq!(dialler, stream.local_addr().expect("local address"));

        assert!(
            connect_first(&[closed]).await.is_err(),
            "nobody listens there"
        );
        let error = connect_first(&[]).await.expect_err("nothing to dial");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn a_configured_address_is_checked_and_then_dialled_as_written() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let address = listener.local_addr().expect("listener address");
        let hub = Hub::new(&config(&format!("wss://{address}/"), None)).expect("hub entry");
        let stream = hub.connect_tcp().await.expect("a hub on this host");
        assert_eq!(stream.peer_addr().expect("peer address"), address);

        // No lookup and no connection: the literal itself is refused.
        for url in [
            "wss://0.0.0.0:9000/",
            "wss://224.0.0.1:9000/",
            "wss://255.255.255.255:9000/",
            "wss://192.0.2.1:9000/",
            "wss://[2001:db8::1]:9000/",
        ] {
            let hub = Hub::new(&config(url, None)).expect("hub entry");
            let error = hub.connect_tcp().await.expect_err(url);
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{url}");
        }
    }

    #[test]
    fn addresses_come_from_the_configured_url_alone() {
        for (url, host, port) in [
            ("wss://hub.example/kaigi", "hub.example", 443),
            ("wss://hub.example:8443/kaigi", "hub.example", 8_443),
            ("wss://127.0.0.1:9000/", "127.0.0.1", 9_000),
            ("wss://[::1]:9000/", "::1", 9_000),
        ] {
            let hub = Hub::new(&config(url, None)).expect("hub entry");
            assert_eq!((hub.host.as_str(), hub.port, hub.url()), (host, port, url));
        }
    }

    #[test]
    fn a_trust_anchor_must_be_a_readable_certificate_list() {
        let directory = secure_test_tempdir();
        let path = directory.path().join("hub-ca.pem");
        let load = |path: &Path| {
            Hub::new(&config("wss://hub.example/", Some(path.to_path_buf()))).map(|_| ())
        };
        assert!(matches!(load(&path), Err(ConfigError::Routing(_))));
        std::fs::write(&path, b"").expect("write empty anchor");
        assert!(matches!(load(&path), Err(ConfigError::Routing(_))));
        std::fs::write(
            &path,
            b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
        )
        .expect("write malformed anchor");
        assert!(matches!(load(&path), Err(ConfigError::Routing(_))));
        let certificate = rcgen::generate_simple_self_signed(vec!["hub.example".to_owned()])
            .expect("certificate");
        std::fs::write(&path, certificate.cert.pem()).expect("write anchor");
        load(&path).expect("one certificate is enough");
    }
}
