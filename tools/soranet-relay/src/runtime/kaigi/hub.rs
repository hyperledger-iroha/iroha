//! The relay's one way to reach a hub: a single TLS WebSocket handshake with a configured URL.
//!
//! Nothing a member, a hub or a credential says can change the address, the server name or the
//! accepted certificates. An HTTP redirect is a failed handshake.
use super::super::{TLS_CERTIFICATE_CHAIN_MAX_BYTES_V1, TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1};
use crate::config::{ConfigError, KaigiHubConfig, read_bounded_trusted_config_file};
use iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_HUB_MESSAGE_MAX_BYTES_V1 as HUB_MESSAGE_MAX_BYTES;
use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject as _};
use rustls_platform_verifier::BuilderVerifierExt as _;
use std::{io, net::SocketAddr, path::Path, str::FromStr as _, sync::Arc};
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

    async fn connect_tcp(&self) -> io::Result<TcpStream> {
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        let addresses = tokio::net::lookup_host((self.host.as_str(), self.port)).await?;
        for address in addresses.take(HUB_ADDRESSES_MAX) {
            match connect_address(address).await {
                Ok(stream) => return Ok(stream),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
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

    fn config(url: &str, trust_anchor_path: Option<std::path::PathBuf>) -> KaigiHubConfig {
        KaigiHubConfig {
            public_key_hex: String::new(),
            ws_url: url.to_owned(),
            trust_anchor_path,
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
