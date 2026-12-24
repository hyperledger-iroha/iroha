#[derive(Debug, Error)]
enum ExitStreamError {
    #[error("failed to read route open frame: {0}")]
    Read(io::Error),
    #[error(transparent)]
    Decode(#[from] RouteOpenFrameError),
    #[error("this relay does not serve {stream} routes")]
    StreamDisabled { stream: &'static str },
    /// The member did not take the record that says why its route ended.
    #[error("exit stream ended before its close record was delivered")]
    Undelivered,
}
impl ExitStreamError {
    /// The stream service, if it is known, and a stable code for the compliance log.
    const fn compliance_context(&self) -> (Option<&'static str>, &'static str) {
        match self {
            Self::StreamDisabled { stream } => (Some(*stream), "stream_disabled"),
            Self::Undelivered => (None, "close_undelivered"),
            Self::Read(_) => (None, "route_frame_read"),
            Self::Decode(_) => (None, "route_frame_decode"),
        }
    }
}
#[derive(Debug, Error)]
enum IncentiveStreamError {
    #[error("measurement frame length must be non-zero")]
    EmptyFrame,
    #[error(
        "measurement frame length {length} exceeds maximum of {MAX_BANDWIDTH_PROOF_FRAME_LEN} bytes"
    )]
    FrameTooLarge { length: usize },
    #[error("measurement frame ended prematurely (received {received} of {expected} bytes)")]
    UnexpectedEof { expected: usize, received: usize },

    #[error("failed to decode relay bandwidth proof: {0}")]
    Decode(#[from] norito::codec::Error),
    #[error("measurement frame contains {0} trailing bytes after decoding proof")]
    TrailingBytes(usize),
    #[error("relay incentive ingestion is disabled or has no trusted verifier roster")]
    IncentivesDisabled,
    #[error("relay bandwidth proof was signed by an untrusted verifier")]
    UntrustedVerifier,
    #[error("relay bandwidth proof was signed for another network")]
    ForeignNetwork,
    #[error("relay bandwidth proof signature is invalid: {0}")]
    InvalidSignature(String),
    #[error("relay bandwidth proof has no durable compliance record: {0}")]
    Unrecorded(ComplianceError),
    #[error("measurement stream read error: {0}")]
    Read(io::Error),
}
/// Describe how a connection failed, for the operator.
///
/// A client chooses the text of its own close, so that text must not reach a log.
fn connection_failure(error: &quinn::ConnectionError) -> String {
    use quinn::ConnectionError as Error;
    match error {
        Error::ApplicationClosed(close) => {
            format!("closed by the client (code {})", close.error_code)
        }
        Error::ConnectionClosed(close) => format!("closed by the client: {}", close.error_code),
        _ => error.to_string(),
    }
}
#[derive(Debug, Error)]
enum HandshakeError {
    #[error("timeout waiting for {0}")]
    Timeout(&'static str),
    #[error("connection error: {}", connection_failure(.0))]
    Connection(#[from] quinn::ConnectionError),
    #[error("read error: {0}")]
    Read(quinn::ReadExactError),
    #[error("write error: {0}")]
    Write(quinn::WriteError),
    #[error("failed to close handshake stream: {0}")]
    Finish(ClosedStream),
    #[error("handshake frame exceeded maximum length ({0} bytes)")]
    FrameTooLarge(usize),
    #[error("capability negotiation failed: {0}")]
    Capability(#[from] CapabilityError),
    #[error(
        "strict constant-rate transport is unavailable pending end-to-end transport requalification with locked Quinn / quinn-proto"
    )]
    StrictConstantRateUnavailable,
    #[error("invalid client handshake material: {0}")]
    InvalidClient(&'static str),
    #[error("handshake downgrade detected")]
    Downgrade { warnings: Vec<CapabilityWarning> },
    #[error("noise handshake error: {0}")]
    Noise(NoiseHandshakeError),
    #[error("pow verification failed: {0}")]
    Pow(#[from] pow::Error),
    #[error("puzzle verification failed: {0}")]
    Puzzle(#[from] puzzle::Error),
    #[error("ticket replay store failed closed: {0}")]
    ReplayStore(String),
    #[error("admission verifier worker failed: {0}")]
    AdmissionWorker(String),
    #[error("authenticated relay transport trust has expired")]
    TransportTrustExpired,
    #[error("token decode failed: {0}")]
    TokenDecode(TokenDecodeError),
    #[error("token verification failed: {0}")]
    Token(#[from] TokenPolicyError),
    #[error("paid VPN session refused: {0}")]
    Vpn(#[from] VpnOpenError),
}
impl HandshakeError {
    /// Whether the relay was unable to check a client that may well be honest.
    fn is_relay_fault(&self) -> bool {
        match self {
            Self::ReplayStore(_) | Self::AdmissionWorker(_) | Self::TransportTrustExpired => true,
            Self::Token(error) => error.is_relay_fault(),
            _ => false,
        }
    }
}
