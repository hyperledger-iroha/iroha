/// HTTP/1 limits enforced before request middleware.
#[derive(Debug, Clone, Copy)]
pub struct ToriiHttpTransport {
    /// Maximum accepted TCP connections retained by Torii.
    pub max_connections: NonZeroUsize,
    /// Maximum accepted TCP connections retained for one source IP.
    pub max_connections_per_ip: NonZeroUsize,
    /// Maximum accepted TCP connections retained for one trusted proxy, which carries many clients.
    pub max_connections_per_trusted_proxy: NonZeroUsize,
    /// Maximum event streams and WebSocket sessions held for all clients.
    pub max_streams: NonZeroUsize,
    /// Maximum event streams and WebSocket sessions held for one client address.
    pub max_streams_per_client: NonZeroUsize,
    /// Absolute deadline for reading one HTTP/1 request head.
    pub header_read_timeout: Duration,
    /// Maximum duration without socket write progress and graceful connection-drain deadline.
    pub write_timeout: Duration,
    /// Maximum number of HTTP/1 headers accepted in one request.
    pub max_headers: NonZeroUsize,
    /// Maximum HTTP/1 parser buffer, including the request head.
    pub max_header_bytes: Bytes,
}
impl Default for ToriiHttpTransport {
    fn default() -> Self {
        let max_connections = defaults::torii::transport::http::MAX_CONNECTIONS;
        let max_connections_per_trusted_proxy =
            defaults::torii::transport::http::max_connections_per_trusted_proxy(max_connections);
        Self {
            max_connections,
            max_connections_per_ip: defaults::torii::transport::http::MAX_CONNECTIONS_PER_IP,
            max_connections_per_trusted_proxy,
            max_streams: defaults::torii::transport::http::max_streams(
                max_connections_per_trusted_proxy,
            ),
            max_streams_per_client: defaults::torii::transport::http::MAX_STREAMS_PER_CLIENT,
            header_read_timeout: Duration::from_millis(
                defaults::torii::transport::http::HEADER_READ_TIMEOUT_MS,
            ),
            write_timeout: Duration::from_millis(
                defaults::torii::transport::http::WRITE_TIMEOUT_MS,
            ),
            max_headers: defaults::torii::transport::http::MAX_HEADERS,
            max_header_bytes: defaults::torii::transport::http::MAX_HEADER_BYTES,
        }
    }
}
