//! Separates a provider that cannot serve now from a request that is wrong.
//!
//! A fetch from several providers must survive the loss of one of them. Only a condition that
//! arises on its own, a host name without a usable address or a token outside its lifetime,
//! leaves a provider out. A malformed or contradictory input still refuses the whole request.
use super::{
    GatewayBuildError, GatewayProviderInput, MAX_DNS_ADDRESSES_PER_HOST, is_public_ip,
    parse_base_url, parse_privacy_url,
};
use std::{
    collections::BTreeMap,
    io,
    net::{SocketAddr, ToSocketAddrs as _},
    sync::mpsc,
    time::{Duration, Instant},
};

/// A provider that a gateway context left out because it cannot serve now.
#[derive(Debug)]
pub struct SkippedGatewayProvider {
    /// Name that the caller gave to the provider.
    pub name: String,
    /// Why the provider cannot serve.
    pub reason: GatewayBuildError,
}

impl GatewayBuildError {
    /// Whether this error is about the current state of one provider only.
    pub(super) const fn leaves_other_providers_usable(&self) -> bool {
        matches!(
            self,
            Self::GatewayDnsResolution
                | Self::ExpiredStreamToken { .. }
                | Self::FutureStreamToken { .. }
        )
    }
}

/// Providers whose host names all have public addresses, and those addresses.
#[derive(Debug)]
pub(super) struct ReachableProviders {
    pub(super) inputs: Vec<GatewayProviderInput>,
    pub(super) addresses: BTreeMap<String, Vec<SocketAddr>>,
    pub(super) skipped: Vec<SkippedGatewayProvider>,
}

/// Look up every provider host within `limit`.
///
/// # Errors
/// Refuses the request when an endpoint URL is invalid. An unresolved name only leaves its
/// provider out.
pub(super) fn resolve_providers(
    inputs: Vec<GatewayProviderInput>,
    limit: Duration,
) -> Result<ReachableProviders, GatewayBuildError> {
    resolve_providers_using(inputs, limit, |host, port| {
        Ok((host, port).to_socket_addrs()?.collect())
    })
}

fn resolve_providers_using(
    inputs: Vec<GatewayProviderInput>,
    limit: Duration,
    lookup: impl Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Clone + Send + 'static,
) -> Result<ReachableProviders, GatewayBuildError> {
    let named = inputs
        .into_iter()
        .map(|input| Ok((host_names(&input)?, input)))
        .collect::<Result<Vec<_>, GatewayBuildError>>()?;
    let mut wanted = BTreeMap::new();
    for (hosts, _) in &named {
        for (host, port) in hosts {
            wanted.entry(host.clone()).or_insert(*port);
        }
    }
    let addresses = look_up(wanted, limit, lookup);
    let mut inputs = Vec::with_capacity(named.len());
    let mut skipped = Vec::new();
    for (hosts, input) in named {
        if hosts.keys().all(|host| addresses.contains_key(host)) {
            inputs.push(input);
        } else {
            skipped.push(SkippedGatewayProvider {
                name: input.name,
                reason: GatewayBuildError::GatewayDnsResolution,
            });
        }
    }
    Ok(ReachableProviders {
        inputs,
        addresses,
        skipped,
    })
}

/// The DNS names in one provider's endpoints. The URL parsers check a literal address.
fn host_names(input: &GatewayProviderInput) -> Result<BTreeMap<String, u16>, GatewayBuildError> {
    let base =
        parse_base_url(&input.base_url).map_err(|source| GatewayBuildError::InvalidBaseUrl {
            provider_id: input.provider_id_hex.clone(),
            source,
        })?;
    let privacy = input
        .privacy_events_url
        .as_deref()
        .map(parse_privacy_url)
        .transpose()
        .map_err(|source| GatewayBuildError::InvalidPrivacyUrl {
            provider_id: input.provider_id_hex.clone(),
            source,
        })?;
    let mut hosts = BTreeMap::new();
    for url in std::iter::once(&base).chain(&privacy) {
        if let Some(url::Host::Domain(host)) = url.host() {
            let port = url.port_or_known_default().unwrap_or(443);
            hosts.entry(host.to_owned()).or_insert(port);
        }
    }
    Ok(hosts)
}

/// Look up all hosts at once. The system resolver has no time limit of its own, so each host
/// gets a thread, and a host that does not answer in time delays no other. A late thread ends
/// with its lookup.
fn look_up(
    wanted: BTreeMap<String, u16>,
    limit: Duration,
    lookup: impl Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Clone + Send + 'static,
) -> BTreeMap<String, Vec<SocketAddr>> {
    let started = Instant::now();
    let (answers, received) = mpsc::channel();
    for (host, port) in wanted {
        let answers = answers.clone();
        let lookup = lookup.clone();
        // A thread that cannot start drops its sender, and the host stays unresolved.
        let _ = std::thread::Builder::new()
            .name("sorafs-gateway-dns".to_owned())
            .spawn(move || {
                if let Some(addresses) = lookup(&host, port).ok().and_then(public_addresses) {
                    let _ = answers.send((host, addresses));
                }
            });
    }
    drop(answers);
    let mut resolved = BTreeMap::new();
    while let Ok((host, addresses)) = received.recv_timeout(limit.saturating_sub(started.elapsed()))
    {
        resolved.insert(host, addresses);
    }
    resolved
}

/// Sort the addresses of one host, and refuse all of them when any is not public.
fn public_addresses(mut addresses: Vec<SocketAddr>) -> Option<Vec<SocketAddr>> {
    addresses.sort_unstable();
    addresses.dedup();
    let usable = !addresses.is_empty()
        && addresses.len() <= MAX_DNS_ADDRESSES_PER_HOST
        && addresses.iter().all(|address| is_public_ip(address.ip()));
    usable.then_some(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(name: &str, host: &str, privacy: Option<&str>) -> GatewayProviderInput {
        GatewayProviderInput {
            name: name.to_owned(),
            provider_id_hex: "11".repeat(32),
            gateway_public_key_hex: String::new(),
            base_url: format!("https://{host}/"),
            stream_token_b64: String::new(),
            privacy_events_url: privacy.map(|host| format!("https://{host}/privacy/events")),
        }
    }

    fn names(providers: &[GatewayProviderInput]) -> Vec<&str> {
        providers.iter().map(|input| input.name.as_str()).collect()
    }

    #[test]
    fn one_unusable_host_leaves_the_other_providers_reachable() {
        let public: SocketAddr = "8.8.8.8:443".parse().unwrap();
        let private: SocketAddr = "10.0.0.1:443".parse().unwrap();
        let started = Instant::now();
        let reachable = resolve_providers_using(
            vec![
                provider("dead", "dead.example", None),
                provider("slow", "slow.example", None),
                provider("mixed", "mixed.example", None),
                provider("literal", "8.8.4.4", None),
                provider("good", "good.example", None),
                provider("again", "good.example", None),
            ],
            Duration::from_secs(1),
            move |host, port| {
                assert_eq!(port, 443);
                match host {
                    "slow.example" => {
                        std::thread::sleep(Duration::from_secs(20));
                        Ok(vec![public])
                    }
                    "mixed.example" => Ok(vec![public, private]),
                    "good.example" => Ok(vec![public, public]),
                    "dead.example" => Err(io::Error::other("no such host")),
                    other => panic!("unexpected lookup of {other}"),
                }
            },
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(15));
        assert_eq!(names(&reachable.inputs), ["literal", "good", "again"]);
        assert_eq!(
            reachable.addresses,
            BTreeMap::from([("good.example".to_owned(), vec![public])])
        );
        let skipped: Vec<_> = reachable
            .skipped
            .iter()
            .map(|skipped| skipped.name.as_str())
            .collect();
        assert_eq!(skipped, ["dead", "slow", "mixed"]);
        assert!(
            reachable
                .skipped
                .iter()
                .all(|skipped| matches!(skipped.reason, GatewayBuildError::GatewayDnsResolution))
        );
    }

    #[test]
    fn a_provider_needs_every_host_that_it_names() {
        let input = provider("one", "a.example", Some("b.example"));
        assert_eq!(
            host_names(&input).unwrap(),
            BTreeMap::from([("a.example".to_owned(), 443), ("b.example".to_owned(), 443)])
        );
        let reachable =
            resolve_providers_using(vec![input], Duration::from_secs(5), |host, port| {
                Ok(if host == "a.example" {
                    vec![SocketAddr::from(([8, 8, 8, 8], port))]
                } else {
                    Vec::new()
                })
            })
            .unwrap();
        assert!(reachable.inputs.is_empty());
        assert_eq!(reachable.skipped.len(), 1);
    }

    #[test]
    fn an_invalid_endpoint_refuses_the_request_before_any_lookup() {
        let mut insecure = provider("insecure", "a.example", None);
        insecure.base_url = "http://a.example/".to_owned();
        let result = resolve_providers_using(
            vec![provider("good", "good.example", None), insecure],
            Duration::from_secs(5),
            |_, _| panic!("no lookup may precede URL validation"),
        );
        assert!(matches!(
            result,
            Err(GatewayBuildError::InvalidBaseUrl { .. })
        ));
    }

    #[test]
    fn too_many_addresses_are_refused() {
        let addresses = |count: u8| {
            (1..=count)
                .map(|last| SocketAddr::from(([8, 8, 8, last], 443)))
                .collect::<Vec<_>>()
        };
        let limit = u8::try_from(MAX_DNS_ADDRESSES_PER_HOST).unwrap();
        assert_eq!(public_addresses(addresses(limit)), Some(addresses(limit)));
        assert_eq!(public_addresses(addresses(limit + 1)), None);
        assert_eq!(public_addresses(Vec::new()), None);
    }
}
