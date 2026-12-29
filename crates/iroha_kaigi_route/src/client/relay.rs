//! What a member knows about a relay before it dials.
use super::RouteError;
use futures::future::BoxFuture;
use iroha_crypto::{
    Algorithm, PublicKey,
    soranet::{
        certificate::{
            RelayCertificateV2, RelayEndpointV2, is_public_relay_ip, select_circuit_endpoint,
        },
        directory::AuthenticatedGuardDirectoryRelayV2,
        handshake::{
            DEFAULT_CLIENT_CAPABILITIES, RelayAuthenticationVerifierV1, RuntimeParams,
            read_relay_capabilities, require_strict_constant_rate, update_suite_list,
            validate_runtime_configuration,
        },
        pow::derive_admission_transcript,
        puzzle::{self, ChallengeBinding, mint_ticket_while},
    },
};
use iroha_data_model::soranet::RelayId;
use std::{
    fmt, io,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{net::lookup_host, sync::Semaphore, task::spawn_blocking};

const EXIT_ROLE: u8 = 4;
const MAX_ADDRESSES: usize = 32;

// Each search fills the relay's Argon2 memory. More at once would mostly compete for it.
static PUZZLES: Semaphore = Semaphore::const_new(2);

/// How a member earns a circuit at a relay.
#[derive(Clone)]
pub enum RelayAdmission {
    /// Solve the relay's published Argon2 puzzle for every circuit.
    Puzzle(puzzle::Parameters),
    /// Ask a service for a credential, for a relay that admits only signed ones.
    Issued(Arc<dyn IssueAdmission>),
}

impl fmt::Debug for RelayAdmission {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Puzzle(parameters) => formatter.debug_tuple("Puzzle").field(parameters).finish(),
            Self::Issued(_) => formatter.write_str("Issued"),
        }
    }
}

/// A service that signs admission credentials for the relay's operator.
pub trait IssueAdmission: Send + Sync {
    /// Obtain one credential for exactly this circuit.
    ///
    /// Return the encoded [`AdmissionToken`] or [`SignedTicket`], whichever the relay verifies.
    ///
    /// [`AdmissionToken`]: iroha_crypto::soranet::token::AdmissionToken
    /// [`SignedTicket`]: iroha_crypto::soranet::pow::SignedTicket
    fn issue(&self, request: AdmissionRequest) -> BoxFuture<'_, io::Result<Vec<u8>>>;
}

/// The circuit an admission credential is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionRequest {
    /// Identity of the relay.
    pub relay_id: RelayId,
    /// The relay's descriptor commitment.
    pub descriptor_commit: [u8; 32],
    /// Commitment to the circuit's first message.
    pub transcript_hash: [u8; 32],
}

/// One relay, pinned by the authenticated guard directory.
#[derive(Debug, Clone)]
pub struct RelayTarget {
    certificate: RelayCertificateV2,
    valid_until_unix: i64,
    endpoint: RelayEndpointV2,
    address: Option<SocketAddr>,
    pub(super) identity: RelayAuthenticationVerifierV1,
    client_capabilities: Vec<u8>,
    relay_capabilities: Vec<u8>,
    pub(super) strict: bool,
    admission: RelayAdmission,
}

impl RelayTarget {
    /// Use a relay from an authenticated guard-directory snapshot.
    ///
    /// The relay must be an exit with the Kaigi bridge. Its general endpoint with the lowest
    /// priority number is dialled; private reads have a listener of their own.
    ///
    /// # Errors
    /// Rejects a relay without the bridge, unusable keys and a suite list this crate cannot
    /// negotiate.
    pub fn new(
        relay: &AuthenticatedGuardDirectoryRelayV2,
        admission: RelayAdmission,
    ) -> Result<Self, RouteError> {
        let unusable = |error: &dyn fmt::Display| RouteError::Relay(error.to_string());
        let certificate = relay.relay.certificate.clone();
        if !certificate.roles.exit || !certificate.capability_flags.supports_kaigi_bridge() {
            return Err(RouteError::Relay("it is not a Kaigi exit".to_owned()));
        }
        let endpoint = select_circuit_endpoint(&certificate.endpoints)
            .ok_or_else(|| RouteError::Relay("it has no endpoint for circuits".to_owned()))?
            .clone();
        let key = |algorithm, bytes: &[u8]| {
            PublicKey::from_bytes(algorithm, bytes).map_err(|error| unusable(&error))
        };
        let bundle = relay
            .relay
            .try_to_cbor()
            .map_err(|error| unusable(&error))?;
        let identity = RelayAuthenticationVerifierV1::try_new(
            key(Algorithm::Ed25519, &certificate.identity_ed25519)?,
            key(Algorithm::MlDsa, &certificate.identity_mldsa65)?,
            iroha_crypto::sha256(bundle),
        )
        .map_err(|error| unusable(&error))?;
        let suites = &certificate.handshake_suites;
        let target = Self {
            client_capabilities: update_suite_list(&DEFAULT_CLIENT_CAPABILITIES, suites, true)
                .map_err(|error| unusable(&error))?,
            relay_capabilities: read_relay_capabilities(
                certificate.descriptor_commit,
                EXIT_ROLE,
                suites,
            )
            .map_err(|error| unusable(&error))?,
            valid_until_unix: relay.snapshot_valid_until_unix.min(certificate.valid_until),
            certificate,
            endpoint,
            address: None,
            strict: false,
            identity,
            admission,
        };
        validate_runtime_configuration(&target.handshake()).map_err(|error| unusable(&error))?;
        Ok(target)
    }

    /// Dial `address` in place of the advertised one, such as the near end of a tunnel.
    ///
    /// The relay still has to present the pinned TLS key and both of its identities.
    #[must_use]
    pub const fn with_address(mut self, address: SocketAddr) -> Self {
        self.address = Some(address);
        self
    }

    /// Require the strict core profile on this circuit. The client will send no unscheduled exit
    /// stream and refuses a relay that only offers best-effort cover. While transport
    /// qualification is open, strict connections are restricted to an explicit loopback address.
    ///
    /// # Errors
    /// Returns a relay error for an invalid capability vector or a repeated profile.
    pub fn with_strict_constant_rate(mut self) -> Result<Self, RouteError> {
        let invalid = |error: iroha_crypto::soranet::handshake::HarnessError| {
            RouteError::Relay(error.to_string())
        };
        self.client_capabilities =
            require_strict_constant_rate(&self.client_capabilities).map_err(invalid)?;
        self.relay_capabilities =
            require_strict_constant_rate(&self.relay_capabilities).map_err(invalid)?;
        validate_runtime_configuration(&self.handshake()).map_err(invalid)?;
        self.strict = true;
        Ok(self)
    }

    /// The relay identity that tickets name.
    #[must_use]
    pub const fn relay_id(&self) -> &RelayId {
        &self.certificate.relay_id
    }

    pub(super) const fn endpoint(&self) -> &RelayEndpointV2 {
        &self.endpoint
    }

    /// Refuse a relay whose directory entry has expired.
    pub(super) fn check_validity(&self, now_ms: u64) -> Result<(), RouteError> {
        let now = i64::try_from(now_ms / 1_000).unwrap_or(i64::MAX);
        if self.certificate.validate_at(now).is_err() || now >= self.valid_until_unix {
            return Err(RouteError::Relay(
                "its directory entry is not valid now".to_owned(),
            ));
        }
        Ok(())
    }

    /// The public inputs of the circuit handshake.
    pub(super) fn handshake(&self) -> RuntimeParams<'_> {
        RuntimeParams {
            descriptor_commit: &self.certificate.descriptor_commit,
            client_capabilities: &self.client_capabilities,
            relay_capabilities: &self.relay_capabilities,
            tls_server_name: &self.endpoint.tls_server_name,
            ..RuntimeParams::soranet_defaults()
        }
    }

    /// Earn the credential for a circuit that starts with `client_hello`.
    pub(super) async fn admission(&self, client_hello: &[u8]) -> Result<Vec<u8>, RouteError> {
        let request = AdmissionRequest {
            relay_id: self.certificate.relay_id,
            descriptor_commit: self.certificate.descriptor_commit,
            transcript_hash: derive_admission_transcript(client_hello),
        };
        match &self.admission {
            RelayAdmission::Puzzle(parameters) => solve(*parameters, request).await,
            RelayAdmission::Issued(issuer) => Ok(issuer.issue(request).await?),
        }
    }

    /// The one address to dial.
    pub(super) async fn resolve(&self) -> Result<SocketAddr, RouteError> {
        if self.strict
            && !self
                .address
                .is_some_and(|address| address.ip().is_loopback())
        {
            return Err(RouteError::Relay(
                "strict Kaigi transport is limited to loopback qualification".to_owned(),
            ));
        }
        if let Some(address) = self.address {
            return Ok(address);
        }
        // The certificate admitted only `/{ip4|ip6|dns|dns4|dns6}/host/udp/port/quic`.
        let mut parts = self.endpoint.quic_multiaddr.split('/').skip(1);
        let (Some(family), Some(host), Some(port)) = (parts.next(), parts.next(), parts.nth(1))
        else {
            return Err(RouteError::Relay("its address is malformed".to_owned()));
        };
        let port = port
            .parse::<u16>()
            .map_err(|_| RouteError::Relay("its port is malformed".to_owned()))?;
        let answers = lookup_host((host, port)).await?.map(|address| address.ip());
        let ip = public_address(family, answers).ok_or_else(|| {
            RouteError::Relay("its name resolves to no public address".to_owned())
        })?;
        Ok(SocketAddr::new(ip, port))
    }
}

/// The first of `answers`, unless any of them is private or of another family.
///
/// One private answer for a public relay means that the resolver is not trustworthy.
fn public_address(family: &str, answers: impl Iterator<Item = IpAddr>) -> Option<IpAddr> {
    let answers: Vec<_> = answers.take(MAX_ADDRESSES + 1).collect();
    let admitted = |ip: &IpAddr| {
        is_public_relay_ip(*ip)
            && match family {
                "ip4" | "dns4" => ip.is_ipv4(),
                "ip6" | "dns6" => ip.is_ipv6(),
                _ => true,
            }
    };
    (answers.len() <= MAX_ADDRESSES && answers.iter().all(admitted))
        .then(|| answers.first().copied())
        .flatten()
}

/// Search for a puzzle ticket. Dropping the future stops the search.
async fn solve(
    parameters: puzzle::Parameters,
    request: AdmissionRequest,
) -> Result<Vec<u8>, RouteError> {
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let _permit = PUZZLES.acquire().await.map_err(io::Error::other)?;
    let stop = Stop(Arc::default());
    let stopped = Arc::clone(&stop.0);
    // Between both bounds, the ticket outlives the dial and tolerates a relay with another clock.
    let lifetime = (parameters.min_ticket_ttl() + parameters.max_future_skew()) / 2;
    let ticket = spawn_blocking(move || {
        mint_ticket_while(
            &parameters,
            &ChallengeBinding::new(
                &request.descriptor_commit,
                &request.relay_id,
                &request.transcript_hash,
            ),
            lifetime,
            &mut rand::rngs::SysRng,
            || !stopped.load(Ordering::Relaxed),
        )
    })
    .await
    .map_err(io::Error::other)?;
    ticket
        .map(|ticket| ticket.to_vec())
        .map_err(|error| RouteError::Relay(format!("its puzzle was not solved: {error}")))
}

#[cfg(test)]
mod tests {
    use super::super::tests::relay::{TestRelay, puzzle_parameters};
    use super::*;
    use iroha_crypto::soranet::{pow::Ticket, puzzle::verify};
    use std::net::Ipv4Addr;

    #[test]
    fn only_a_kaigi_exit_with_a_live_directory_entry_is_a_target() {
        let relay = TestRelay::identity();
        let target = |edit: fn(&mut AuthenticatedGuardDirectoryRelayV2)| {
            let mut directory = relay.directory();
            edit(&mut directory);
            RelayTarget::new(&directory, RelayAdmission::Puzzle(puzzle_parameters()))
        };
        let valid = target(|_| {}).expect("exit with the bridge");
        assert_eq!(valid.relay_id(), relay.relay_id());
        assert!(matches!(
            target(|directory| directory.relay.certificate.roles.exit = false),
            Err(RouteError::Relay(_))
        ));
        assert!(matches!(
            target(|directory| {
                directory.relay.certificate.capability_flags =
                    iroha_crypto::soranet::certificate::RelayCapabilityFlagsV1::from_bits(0b0111);
            }),
            Err(RouteError::Relay(_))
        ));

        let until = target(|directory| directory.snapshot_valid_until_unix = 1_000)
            .expect("target with a short snapshot");
        until.check_validity(999_999).expect("last second");
        assert!(matches!(
            until.check_validity(1_000_000),
            Err(RouteError::Relay(_))
        ));
        assert!(until.check_validity(0).is_err(), "not valid yet");
    }

    #[test]
    fn the_endpoint_with_the_lowest_priority_number_is_dialled() {
        let mut directory = TestRelay::identity().directory();
        let endpoints = &mut directory.relay.certificate.endpoints;
        let mut second = endpoints[0].clone();
        endpoints[0].priority = 2;
        second.priority = 1;
        second.quic_multiaddr = "/ip4/9.9.9.9/udp/8443/quic".to_owned();
        endpoints.push(second.clone());
        let target = RelayTarget::new(&directory, RelayAdmission::Puzzle(puzzle_parameters()))
            .expect("target");
        assert_eq!(target.endpoint(), &second);
    }

    #[test]
    fn a_private_read_endpoint_is_never_dialled() {
        let mut directory = TestRelay::identity().directory();
        let endpoints = &mut directory.relay.certificate.endpoints;
        let general = endpoints[0].clone();
        // It sorts first, by address alone and by priority.
        let mut reads = general.clone();
        reads.quic_multiaddr = "/dns/a.test/udp/9442/quic".to_owned();
        reads.tags = vec!["private-read".to_owned()];
        endpoints.push(reads);
        for priority in [general.priority, 0] {
            directory.relay.certificate.endpoints[1].priority = priority;
            let target = RelayTarget::new(&directory, RelayAdmission::Puzzle(puzzle_parameters()))
                .expect("target");
            assert_eq!(target.endpoint(), &general);
        }
        directory.relay.certificate.endpoints.remove(0);
        assert!(matches!(
            RelayTarget::new(&directory, RelayAdmission::Puzzle(puzzle_parameters())),
            Err(RouteError::Relay(_))
        ));
    }

    #[tokio::test]
    async fn an_address_is_public_unless_the_caller_names_one() {
        let mut directory = TestRelay::identity().directory();
        directory.relay.certificate.endpoints[0].quic_multiaddr =
            "/ip4/9.9.9.9/udp/8443/quic".to_owned();
        let target = RelayTarget::new(&directory, RelayAdmission::Puzzle(puzzle_parameters()))
            .expect("target");
        assert_eq!(
            target.resolve().await.expect("literal"),
            "9.9.9.9:8443".parse().expect("address")
        );
        let tunnel = "127.0.0.1:1".parse().expect("address");
        assert_eq!(
            target.with_address(tunnel).resolve().await.expect("named"),
            tunnel
        );

        let (v4, v6) = (
            IpAddr::from([9, 9, 9, 9]),
            "2620:fe::fe".parse::<IpAddr>().expect("address"),
        );
        let private = IpAddr::V4(Ipv4Addr::LOCALHOST);
        for (family, answers, expected) in [
            ("dns", vec![v6, v4], Some(v6)),
            ("dns4", vec![v4], Some(v4)),
            ("dns4", vec![v4, v6], None),
            ("dns6", vec![v4], None),
            ("dns", vec![v4, private], None),
            ("dns", vec![], None),
            ("dns", vec![v4; MAX_ADDRESSES + 1], None),
        ] {
            assert_eq!(public_address(family, answers.into_iter()), expected);
        }
    }

    #[tokio::test]
    async fn a_puzzle_ticket_is_bound_to_its_circuit() {
        let relay = TestRelay::identity();
        let target = RelayTarget::new(
            &relay.directory(),
            RelayAdmission::Puzzle(puzzle_parameters()),
        )
        .expect("target");
        let ticket = target.admission(b"hello").await.expect("solved");
        let ticket = Ticket::parse(&ticket).expect("ticket");
        let check = |hello: &[u8]| {
            verify(
                &ticket,
                &ChallengeBinding::new(
                    target.handshake().descriptor_commit,
                    target.relay_id(),
                    &derive_admission_transcript(hello),
                ),
                &puzzle_parameters(),
            )
        };
        check(b"hello").expect("its own circuit");
        check(b"other").expect_err("another circuit");
    }
}
