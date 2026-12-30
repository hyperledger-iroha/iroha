//! Which host routes a session needs, and how each one is recognized again.
//!
//! This module only decides. The controller runs `ip` with the arguments given here and passes the
//! output back.
//!
//! Three kinds of routes make up a session:
//! - *Exempt* routes keep the relay itself, and the prefixes that the operator excludes, on the
//!   network of the host. The kernel drops them when their interface disappears. The controller
//!   then looks up the path again, because the host may have moved to another network.
//! - *Tunnel* routes send the pushed prefixes into the interface. The kernel drops them together
//!   with the interface.
//! - *Block* routes cover the same prefixes with a worse metric. They take over when the interface
//!   disappears, whatever the reason, so traffic stops instead of leaving outside the tunnel. They
//!   stay until the user disconnects. The exempt networks have such a route as well, with the worst
//!   metric. Without it, their traffic would enter the tunnel while the host has no path to them,
//!   and the packets of the tunnel itself would do so again and again.
//!
//! A default route is split into two halves. They win over every default route of the host, also
//! over one that router advertisements or a DHCP client add later, and the host's own default stays
//! as it was.
//!
//! The routes do not cover everything. More specific routes win over them: those of directly
//! connected networks, and those that other software or a DHCP server of the local network (option
//! 121) installs. Policy routing rules of other software are consulted before any of these routes.

use std::{cmp::Reverse, collections::BTreeSet, fmt, net::IpAddr, str::FromStr};

use norito::codec::{Decode, Encode};
use thiserror::Error;

/// Route protocol number that marks routes of this helper. It has no entry in the list `rt_protos`
/// of iproute2, which names the numbers of the known routing programs.
const PROTOCOL: &str = "222";
/// Route type `RTN_UNREACHABLE` of `linux/rtnetlink.h`, as `ip -N` writes it.
const RTN_UNREACHABLE: &str = "7";
/// Tunnel and exempt routes. An explicit value, because IPv4 and IPv6 have different defaults.
const TUNNEL_METRIC: u32 = 1;
/// Worse than the tunnel, and better than the exact routes that network managers install.
const BLOCK_METRIC: u32 = 2;
/// Behind every other route for the same network. The kernel documentation uses this value for the
/// same purpose, so both address families accept it.
const FALLBACK_METRIC: u32 = 4_278_198_272;

/// Reason for which no safe set of routes exists.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RouteError {
    /// The text is not a network in canonical form.
    #[error("invalid network prefix {0}")]
    Prefix(String),
    /// The output of `ip` cannot be understood.
    #[error("unexpected route listing: {0}")]
    Listing(String),
    /// The host cannot reach the relay without the tunnel.
    #[error("the host has no route to {0} outside the tunnel")]
    NoPath(IpAddr),
    /// A route that the helper must own exists already.
    #[error("the host already has a route for {0}")]
    Conflict(Network),
    /// A route carries the helper's mark but is not the one that the helper installed.
    #[error("the route for {0} changed after the helper installed it")]
    Drifted(Network),
}

/// Network in canonical form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Network {
    address: IpAddr,
    prefix: u8,
}

impl Network {
    /// Network of this prefix, or `None` if the address has bits outside of it.
    #[must_use]
    pub fn new(address: IpAddr, prefix: u8) -> Option<Self> {
        let network = Self { address, prefix };
        (prefix <= width(address) && network.masked(address) == bits(address)).then_some(network)
    }

    /// Network with only this address.
    #[must_use]
    pub const fn host(address: IpAddr) -> Self {
        Self {
            address,
            prefix: width(address),
        }
    }

    /// Lowest address.
    #[must_use]
    pub const fn address(&self) -> IpAddr {
        self.address
    }

    /// Number of leading bits that all addresses share.
    #[must_use]
    pub const fn prefix(&self) -> u8 {
        self.prefix
    }

    fn masked(&self, address: IpAddr) -> u128 {
        let host_bits = u32::from(width(address) - self.prefix);
        bits(address) & u128::MAX.checked_shl(host_bits).unwrap_or(0)
    }

    fn contains(&self, address: IpAddr) -> bool {
        self.address.is_ipv4() == address.is_ipv4() && self.masked(address) == bits(self.address)
    }

    fn covers(&self, other: Self) -> bool {
        self.prefix <= other.prefix && self.contains(other.address)
    }

    /// Networks that together cover this one and are more specific than a default route.
    fn below_default(self) -> Vec<Self> {
        if self.prefix > 0 {
            return vec![self];
        }
        halves(self.address.is_ipv4()).to_vec()
    }

    const fn is_ipv4(&self) -> bool {
        self.address.is_ipv4()
    }

    const fn family_flag(&self) -> &'static str {
        if self.is_ipv4() { "-4" } else { "-6" }
    }

    /// Arguments of `ip` that list the routes for exactly this network.
    #[must_use]
    pub fn listing_args(&self) -> Vec<String> {
        self.show_args("exact")
    }

    fn show_args(&self, selector: &str) -> Vec<String> {
        [self.family_flag(), "-N", "-o", "route", "show", selector]
            .into_iter()
            .map(ToOwned::to_owned)
            .chain([self.to_string()])
            .collect()
    }
}

const fn width(address: IpAddr) -> u8 {
    if address.is_ipv4() { 32 } else { 128 }
}

fn bits(address: IpAddr) -> u128 {
    match address {
        IpAddr::V4(address) => address.to_bits().into(),
        IpAddr::V6(address) => address.to_bits(),
    }
}

fn halves(ipv4: bool) -> [Network; 2] {
    let half = |text: &str| text.parse().expect("half of an address space");
    if ipv4 {
        [half("0.0.0.0/1"), half("128.0.0.0/1")]
    } else {
        [half("::/1"), half("8000::/1")]
    }
}

/// Address family of a network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode)]
#[norito(decode_from_slice)]
pub enum AddressFamily {
    /// Internet Protocol version 4.
    Ipv4,
    /// Internet Protocol version 6.
    Ipv6,
}

impl fmt::Display for AddressFamily {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Ipv4 => "IPv4",
            Self::Ipv6 => "IPv6",
        })
    }
}

impl fmt::Display for Network {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.address, self.prefix)
    }
}

impl FromStr for Network {
    type Err = RouteError;

    fn from_str(text: &str) -> Result<Self, RouteError> {
        text.split_once('/')
            .and_then(|(address, prefix)| Self::new(address.parse().ok()?, prefix.parse().ok()?))
            .ok_or_else(|| RouteError::Prefix(text.to_owned()))
    }
}

/// Arguments of `ip` that ask how the host reaches one address, for [`relay_route`].
#[must_use]
pub fn path_args(address: IpAddr) -> Vec<String> {
    let family = Network::host(address).family_flag();
    [family, "-N", "-o", "route", "get"]
        .into_iter()
        .map(ToOwned::to_owned)
        .chain([address.to_string()])
        .collect()
}

/// Where a packet goes on the physical network.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode)]
#[norito(decode_from_slice)]
pub struct NextHop {
    /// The router of an IPv4 route can have an IPv6 address.
    gateway: Option<String>,
    device: String,
    /// The router is reachable although no route of the interface covers its address.
    onlink: bool,
    /// The address that the host prefers for this route, where it names one. A host with several
    /// addresses may be reachable, or let through by its provider, only with this one.
    source: Option<String>,
}

impl NextHop {
    fn of(route: &RouteLine) -> Option<Self> {
        if route.kind != RouteKind::Unicast {
            return None;
        }
        Some(Self {
            gateway: route.gateway.map(|gateway| gateway.to_string()),
            device: route.device.clone()?,
            onlink: route.onlink,
            source: route.source.map(|source| source.to_string()),
        })
    }
}

/// Route that the helper adds to the host and must remove again.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode)]
#[norito(decode_from_slice)]
pub struct HostRoute {
    network: String,
    /// A route without a next hop refuses its traffic.
    next_hop: Option<NextHop>,
    metric: u32,
}

impl HostRoute {
    fn exempt(network: Network, next_hop: NextHop) -> Self {
        Self {
            network: network.to_string(),
            next_hop: Some(next_hop),
            metric: TUNNEL_METRIC,
        }
    }

    fn block(network: Network, metric: u32) -> Self {
        Self {
            network: network.to_string(),
            next_hop: None,
            metric,
        }
    }

    /// Network that the route covers.
    ///
    /// # Errors
    /// Fails when a journal was damaged.
    pub fn network(&self) -> Result<Network, RouteError> {
        self.network.parse()
    }

    /// Whether the route refuses its traffic.
    #[must_use]
    pub const fn is_block(&self) -> bool {
        self.next_hop.is_none()
    }

    /// Arguments of `ip` that install the route and fail when it exists.
    ///
    /// # Errors
    /// Fails when a journal was damaged.
    pub fn add_args(&self) -> Result<Vec<String>, RouteError> {
        self.change_args("add")
    }

    fn change_args(&self, action: &str) -> Result<Vec<String>, RouteError> {
        let network = self.network()?;
        let mut args = vec![network.family_flag(), "route", action];
        if self.is_block() {
            args.push("unreachable");
        }
        args.push(&self.network);
        if let Some(next_hop) = &self.next_hop {
            if let Some(gateway) = &next_hop.gateway {
                args.push("via");
                if network.is_ipv4() && gateway.contains(':') {
                    args.push("inet6");
                }
                args.push(gateway);
            }
            args.extend(["dev", next_hop.device.as_str()]);
            if next_hop.onlink {
                args.push("onlink");
            }
            if let Some(source) = &next_hop.source {
                args.extend(["src", source.as_str()]);
            }
        }
        let metric = self.metric.to_string();
        args.extend(["proto", PROTOCOL, "metric", metric.as_str()]);
        Ok(args.into_iter().map(ToOwned::to_owned).collect())
    }

    /// Arguments of `ip` that remove the route.
    ///
    /// # Errors
    /// Fails when a journal was damaged.
    pub fn remove_args(&self) -> Result<Vec<String>, RouteError> {
        self.change_args("del")
    }

    /// Refuse to install the route where an earlier session left one, or where a route of the host
    /// would win over it. Only the fallback of an exempt network gives way to routes of the host.
    ///
    /// # Errors
    /// Fails when `listing`, the current routes for the same network, holds such a route.
    pub fn ensure_installable(&self, listing: &str) -> Result<(), RouteError> {
        let conflicts = |route: &RouteLine| {
            route.is_marked()
                || route.metric == self.metric
                || (route.metric < self.metric && self.metric != FALLBACK_METRIC)
        };
        if parse_listing(listing)?.iter().any(conflicts) {
            Err(RouteError::Conflict(self.network()?))
        } else {
            Ok(())
        }
    }

    /// Whether `listing` contains this route.
    ///
    /// # Errors
    /// Fails for output that is no route listing.
    pub fn is_installed(&self, listing: &str) -> Result<bool, RouteError> {
        Ok(parse_listing(listing)?
            .iter()
            .any(|route| self.is_same_as(route)))
    }

    /// Compare what identifies the route. The kernel adds words such as `linkdown` on its own.
    fn is_same_as(&self, route: &RouteLine) -> bool {
        let same_path = match &self.next_hop {
            None => route.kind == RouteKind::Unreachable,
            Some(next_hop) => {
                route.kind == RouteKind::Unicast
                    && route.device.as_deref() == Some(next_hop.device.as_str())
                    && route.gateway.map(|gateway| gateway.to_string()) == next_hop.gateway
                    && route.onlink == next_hop.onlink
                    && route.source.map(|source| source.to_string()) == next_hop.source
            }
        };
        same_path
            && route.is_marked()
            && route.metric == self.metric
            && self.network() == Ok(route.network)
    }
}

/// Select the routes of `known`, the helper's routes for one network, that `listing` still contains.
/// Routes that somebody else installed for the same network are ignored.
///
/// # Errors
/// Fails when the listing has a route with the helper's mark that is not in `known`. Nobody would
/// remove it.
pub fn installed_routes(known: &[HostRoute], listing: &str) -> Result<Vec<HostRoute>, RouteError> {
    let mut installed = Vec::new();
    for route in parse_listing(listing)?
        .iter()
        .filter(|route| route.is_marked())
    {
        match known.iter().find(|known| known.is_same_as(route)) {
            Some(known) => installed.push(known.clone()),
            None => return Err(RouteError::Drifted(route.network)),
        }
    }
    Ok(installed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteKind {
    Unicast,
    Unreachable,
    Other,
}

/// One line of `ip -N -o route`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RouteLine {
    kind: RouteKind,
    network: Network,
    gateway: Option<IpAddr>,
    device: Option<String>,
    onlink: bool,
    source: Option<IpAddr>,
    /// Written only for a route outside the main table.
    table: Option<String>,
    protocol: Option<String>,
    metric: u32,
}

impl RouteLine {
    fn is_marked(&self) -> bool {
        self.protocol.as_deref() == Some(PROTOCOL)
    }

    fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_ascii_whitespace().peekable();
        // Only a type other than unicast is written. With `-N` it is the number of the kernel.
        let kind = match *words.peek()? {
            RTN_UNREACHABLE => RouteKind::Unreachable,
            word if word.bytes().all(|byte| byte.is_ascii_digit()) => RouteKind::Other,
            _ => RouteKind::Unicast,
        };
        if kind != RouteKind::Unicast {
            words.next();
        }
        let destination = words.next()?;
        let mut route = Self {
            kind,
            // The address family of `default` follows from the other words, if it matters at all.
            network: Network::host(IpAddr::from([0; 4])),
            gateway: None,
            device: None,
            onlink: false,
            source: None,
            table: None,
            protocol: None,
            metric: 0,
        };
        let mut is_ipv6 = false;
        while let Some(word) = words.next() {
            match word {
                "via" => {
                    let mut gateway = words.next()?;
                    let family = gateway;
                    // An IPv4 route through an IPv6 router is written `via inet6 ADDRESS`.
                    if family == "inet6" {
                        gateway = words.next()?;
                    }
                    let gateway: IpAddr = gateway.parse().ok()?;
                    is_ipv6 = gateway.is_ipv6() && family != "inet6";
                    route.gateway = Some(gateway);
                }
                "onlink" => route.onlink = true,
                "dev" => route.device = Some(words.next()?.to_owned()),
                "src" => route.source = Some(words.next()?.parse().ok()?),
                "table" => route.table = Some(words.next()?.to_owned()),
                "proto" => route.protocol = Some(words.next()?.to_owned()),
                "metric" => route.metric = words.next()?.parse().ok()?,
                // One route with several next hops. The first one is as good as the others.
                "nexthop" if route.device.is_some() => break,
                _ => {}
            }
        }
        route.network = if destination == "default" {
            let any = if is_ipv6 {
                IpAddr::from([0; 16])
            } else {
                IpAddr::from([0; 4])
            };
            Network::new(any, 0)?
        } else {
            match destination.parse() {
                Ok(network) => network,
                Err(_) => Network::host(destination.parse().ok()?),
            }
        };
        Some(route)
    }
}

fn parse_listing(output: &str) -> Result<Vec<RouteLine>, RouteError> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| RouteLine::parse(line).ok_or_else(|| RouteError::Listing(line.to_owned())))
        .collect()
}

/// Route into the tunnel. It belongs to the interface and disappears with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TunnelRoute(Network);

impl TunnelRoute {
    /// Network that the route covers.
    #[must_use]
    pub const fn network(&self) -> Network {
        self.0
    }

    /// Whether `listing` contains this route into `interface`.
    ///
    /// # Errors
    /// Fails for output that is no route listing.
    pub fn is_installed(&self, listing: &str, interface: &str) -> Result<bool, RouteError> {
        Ok(parse_listing(listing)?.iter().any(|route| {
            route.kind == RouteKind::Unicast
                && route.network == self.0
                && route.gateway.is_none()
                && route.device.as_deref() == Some(interface)
                && route.metric == TUNNEL_METRIC
        }))
    }

    /// Arguments of `ip` that install the route.
    #[must_use]
    pub fn add_args(&self, interface: &str) -> Vec<String> {
        let network = self.0.to_string();
        let metric = TUNNEL_METRIC.to_string();
        [
            self.0.family_flag(),
            "route",
            "add",
            &network,
            "dev",
            interface,
            "metric",
            &metric,
        ]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect()
    }
}

/// Network that needs a next hop outside the tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exemption {
    /// The relay of the session.
    Relay(IpAddr),
    /// A prefix that the signed policy excludes.
    Excluded(Network),
}

impl Exemption {
    /// Network that stays outside the tunnel.
    #[must_use]
    pub const fn network(&self) -> Network {
        match self {
            Self::Relay(address) => Network::host(*address),
            Self::Excluded(network) => *network,
        }
    }

    /// Arguments of `ip` that list the routes covering this network, for [`Self::route`]. They do
    /// not ask for the path that the host uses, because the answer would be the tunnel.
    #[must_use]
    pub fn lookup_args(&self) -> Vec<String> {
        self.network().show_args("match")
    }

    /// Route that keeps the network outside the tunnel now, given the output of
    /// [`Self::lookup_args`] and the name of the tunnel's interface.
    ///
    /// The result is `None` when the host has a route for exactly this network, which wins over the
    /// tunnel already, and when it has no path at all. Then the network's block route applies.
    ///
    /// # Errors
    /// Fails for output that is no route listing.
    pub fn route(&self, listing: &str, interface: &str) -> Result<Option<HostRoute>, RouteError> {
        let network = self.network();
        let routes = parse_listing(listing)?;
        let preferred = routes
            .iter()
            .filter(|route| !route.is_marked() && route.device.as_deref() != Some(interface))
            // The listing contains one family only, and `default` does not tell which one.
            .filter(|route| route.network.prefix == 0 || route.network.covers(network))
            .min_by_key(|route| (Reverse(route.network.prefix), route.metric));
        Ok(preferred
            .filter(|route| route.network != network)
            .and_then(NextHop::of)
            .map(|next_hop| HostRoute::exempt(network, next_hop)))
    }
}

/// Route that keeps the relay where it is before the tunnel exists, given the output of
/// [`path_args`]. This answer includes policy routing rules, for example those of another tunnel.
///
/// `main` is the result of [`Exemption::route`] for the relay. Only that listing says whether a
/// router is `onlink`, and whether the route names a source address. The answer for one address
/// always contains the one that the kernel has selected.
///
/// # Errors
/// Fails when the host has no path to the relay.
pub fn relay_route(
    relay: IpAddr,
    path: &str,
    main: Option<&HostRoute>,
) -> Result<HostRoute, RouteError> {
    let mut next_hop = parse_listing(path)?
        .first()
        .and_then(NextHop::of)
        .ok_or(RouteError::NoPath(relay))?;
    next_hop.source = None;
    if let Some(listed) = main.and_then(|route| route.next_hop.as_ref())
        && (&listed.gateway, &listed.device) == (&next_hop.gateway, &next_hop.device)
    {
        next_hop.onlink = listed.onlink;
        next_hop.source.clone_from(&listed.source);
    }
    Ok(HostRoute::exempt(Network::host(relay), next_hop))
}

/// Whether the output of [`path_args`] comes from another routing table than the main one, so that
/// a policy routing rule leads there. Other VPNs do this, for example WireGuard with `wg-quick`.
///
/// # Errors
/// Fails for output that is no route listing.
pub fn uses_another_table(path: &str) -> Result<bool, RouteError> {
    Ok(parse_listing(path)?
        .iter()
        .any(|route| route.table.is_some()))
}

/// Routes of one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePlan {
    /// Networks outside the tunnel. Their routes come first, so the relay stays reachable.
    pub exemptions: Vec<Exemption>,
    /// Routes that refuse what neither the tunnel nor an exempt route carries. They come before the
    /// tunnel routes, so that nothing leaves the host while the tunnel is set up.
    pub blocks: Vec<HostRoute>,
    /// Routes into the tunnel.
    pub tunnel: Vec<TunnelRoute>,
    /// Address family that is blocked because the tunnel does not carry it.
    pub blocked_family: Option<AddressFamily>,
}

impl RoutePlan {
    /// Decide the routes for the pushed and excluded prefixes of a signed policy.
    ///
    /// If only one address family has a default route into the tunnel, the other family is blocked
    /// completely except for its own pushed and excluded prefixes. A host that gains IPv6 access
    /// later leaks nothing either.
    ///
    /// # Errors
    /// Fails for an exempt network that equals a tunnel route.
    pub fn new(
        relay: IpAddr,
        pushed: &[Network],
        excluded: &[Network],
    ) -> Result<Self, RouteError> {
        let tunnel: BTreeSet<_> = pushed
            .iter()
            .copied()
            .flat_map(Network::below_default)
            .collect();
        let mut blocked = tunnel.clone();
        let is_full = |ipv4: bool| halves(ipv4).iter().all(|half| tunnel.contains(half));
        let blocked_family = match (is_full(true), is_full(false)) {
            (true, false) => Some(AddressFamily::Ipv6),
            (false, true) => Some(AddressFamily::Ipv4),
            _ => None,
        };
        if let Some(family) = blocked_family {
            blocked.extend(halves(family == AddressFamily::Ipv4));
        }
        let relay_network = Network::host(relay);
        if let Some(conflict) = excluded
            .iter()
            .chain([&relay_network])
            .find(|network| blocked.contains(network))
        {
            return Err(RouteError::Conflict(*conflict));
        }
        let mut exemptions = Vec::new();
        if blocked.iter().any(|network| network.contains(relay)) {
            exemptions.push(Exemption::Relay(relay));
        }
        for &network in excluded {
            if exemptions.iter().all(|known| known.network() != network) {
                exemptions.push(Exemption::Excluded(network));
            }
        }
        let blocks = blocked
            .into_iter()
            .map(|network| HostRoute::block(network, BLOCK_METRIC))
            .chain(
                exemptions
                    .iter()
                    .map(|exemption| HostRoute::block(exemption.network(), FALLBACK_METRIC)),
            )
            .collect();
        Ok(Self {
            exemptions,
            blocks,
            tunnel: tunnel.into_iter().map(TunnelRoute).collect(),
            blocked_family,
        })
    }

    /// Whether the tunnel takes over the default route of an address family.
    #[must_use]
    pub fn takes_default(&self) -> bool {
        [true, false].into_iter().any(|ipv4| {
            let carried = |half: &Network| self.tunnel.iter().any(|route| route.0 == *half);
            halves(ipv4).iter().all(carried)
        })
    }

    /// Leave out all routes of a family that the kernel does not have. Nothing can leave the host
    /// over it, and `ip` would refuse the routes.
    #[must_use]
    pub fn without_ipv6(mut self) -> Self {
        self.exemptions
            .retain(|exemption| exemption.network().is_ipv4());
        self.blocks
            .retain(|route| route.network().is_ok_and(|network| network.is_ipv4()));
        self.tunnel.retain(|route| route.0.is_ipv4());
        self.blocked_family = self
            .blocked_family
            .filter(|family| *family != AddressFamily::Ipv6);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(relay: &str, pushed: &[&str], excluded: &[&str]) -> Result<RoutePlan, RouteError> {
        let networks = |texts: &[&str]| {
            texts
                .iter()
                .map(|text| text.parse())
                .collect::<Result<Vec<Network>, _>>()
        };
        RoutePlan::new(
            relay.parse().expect("relay"),
            &networks(pushed)?,
            &networks(excluded)?,
        )
    }

    fn full_ipv4_only() -> RoutePlan {
        plan("1.1.1.1", &["0.0.0.0/0"], &[]).expect("plan")
    }

    fn words(args: &[String]) -> String {
        args.join(" ")
    }

    fn added(routes: &[HostRoute]) -> Vec<String> {
        routes
            .iter()
            .map(|route| words(&route.add_args().expect("route")))
            .collect()
    }

    #[test]
    fn a_full_tunnel_exempts_its_relay_and_leaves_no_default_ambiguous() {
        let plan = plan("1.1.1.1", &["0.0.0.0/0", "::/0"], &["192.0.2.0/24"]).expect("plan");
        assert_eq!(
            plan.exemptions,
            [
                Exemption::Relay("1.1.1.1".parse().expect("relay")),
                Exemption::Excluded("192.0.2.0/24".parse().expect("network")),
            ]
        );
        let tunnel: Vec<_> = plan
            .tunnel
            .iter()
            .map(|route| words(&route.add_args("srvpn0")))
            .collect();
        assert_eq!(
            tunnel,
            [
                "-4 route add 0.0.0.0/1 dev srvpn0 metric 1",
                "-4 route add 128.0.0.0/1 dev srvpn0 metric 1",
                "-6 route add ::/1 dev srvpn0 metric 1",
                "-6 route add 8000::/1 dev srvpn0 metric 1",
            ]
        );
        assert_eq!(
            added(&plan.blocks),
            [
                "-4 route add unreachable 0.0.0.0/1 proto 222 metric 2",
                "-4 route add unreachable 128.0.0.0/1 proto 222 metric 2",
                "-6 route add unreachable ::/1 proto 222 metric 2",
                "-6 route add unreachable 8000::/1 proto 222 metric 2",
                "-4 route add unreachable 1.1.1.1/32 proto 222 metric 4278198272",
                "-4 route add unreachable 192.0.2.0/24 proto 222 metric 4278198272",
            ]
        );
    }

    #[test]
    fn the_family_without_a_tunnel_default_is_blocked() {
        let ipv4_only = plan("1.1.1.1", &["0.0.0.0/0", "2001:db8::/32"], &[]).expect("plan");
        assert_eq!(ipv4_only.tunnel.len(), 3);
        assert_eq!(
            added(&ipv4_only.blocks)[2..5],
            [
                "-6 route add unreachable ::/1 proto 222 metric 2",
                "-6 route add unreachable 2001:db8::/32 proto 222 metric 2",
                "-6 route add unreachable 8000::/1 proto 222 metric 2",
            ]
        );
        // The relay is reached over IPv6, which the tunnel does not carry but blocks.
        let ipv6_relay = plan("2606:4700::1", &["0.0.0.0/0"], &[]).expect("plan");
        assert_eq!(ipv6_relay.exemptions.len(), 1);
        // Two halves are a default route as well.
        let halves = plan("1.1.1.1", &["0.0.0.0/1", "128.0.0.0/1"], &[]).expect("plan");
        assert_eq!(halves.blocks[..4], full_ipv4_only().blocks[..4]);
    }

    /// Where the kernel sends a packet: the longest prefix wins, then the lowest metric.
    fn target(routes: &[(Network, u32, &'static str)], destination: &str) -> Option<&'static str> {
        let destination = destination.parse().expect("address");
        routes
            .iter()
            .filter(|(network, _, _)| network.contains(destination))
            .max_by_key(|(network, metric, _)| (network.prefix, std::cmp::Reverse(*metric)))
            .map(|(_, _, target)| *target)
    }

    #[test]
    fn traffic_never_uses_a_default_route_of_the_host() {
        let next_hop = || NextHop {
            gateway: Some("192.168.1.1".to_owned()),
            device: "eth0".to_owned(),
            onlink: false,
            source: None,
        };
        // Default routes that exist before, and that a router or a DHCP client adds later with any
        // metric. The last ones are what another tunnel or a DHCP server may add as halves.
        let foreign: Vec<_> = [
            ("0.0.0.0/0", 0),
            ("0.0.0.0/0", 100),
            ("::/0", 0),
            ("::/0", 1_024),
            ("0.0.0.0/1", 100),
            ("8000::/1", 1_024),
        ]
        .map(|(network, metric)| (network.parse::<Network>().expect("network"), metric, "host"))
        .to_vec();
        for (relay, pushed, carried, refused) in [
            (
                "1.1.1.1",
                &["0.0.0.0/0", "::/0"][..],
                vec!["9.9.9.9", "2620:fe::fe"],
                vec![],
            ),
            (
                "1.1.1.1",
                &["0.0.0.0/0"],
                vec!["9.9.9.9", "192.0.2.1"],
                vec!["2620:fe::fe"],
            ),
            (
                "2606:4700::1",
                &["0.0.0.0/0"],
                vec!["9.9.9.9"],
                vec!["2620:fe::fe", "2606:4700::2"],
            ),
            (
                "2606:4700::1",
                &["::/0"],
                vec!["2620:fe::fe", "2606:4700::2"],
                vec!["9.9.9.9"],
            ),
        ] {
            let plan = plan(relay, pushed, &[]).expect("plan");
            let mut routes = foreign.clone();
            for route in &plan.blocks {
                routes.push((route.network().expect("network"), route.metric, "refused"));
            }
            // The interface is gone after a crash, and its routes with it.
            let without_tunnel = routes.clone();
            for route in &plan.tunnel {
                routes.push((route.0, TUNNEL_METRIC, "tunnel"));
            }
            for mut routes in [routes.clone(), without_tunnel.clone()] {
                // The interface of the exempt route disappeared: the packets of the tunnel must not
                // enter the tunnel.
                assert_eq!(
                    target(&routes, relay),
                    Some("refused"),
                    "{relay} {pushed:?}"
                );
                let route = HostRoute::exempt(plan.exemptions[0].network(), next_hop());
                routes.push((route.network().expect("network"), route.metric, "relay"));
                assert_eq!(target(&routes, relay), Some("relay"), "{relay} {pushed:?}");
            }
            for destination in &carried {
                assert_eq!(
                    target(&routes, destination),
                    Some("tunnel"),
                    "{destination}"
                );
                assert_eq!(target(&without_tunnel, destination), Some("refused"));
            }
            for destination in &refused {
                assert_eq!(
                    target(&routes, destination),
                    Some("refused"),
                    "{destination}"
                );
                assert_eq!(target(&without_tunnel, destination), Some("refused"));
            }
        }
    }

    #[test]
    fn a_blocked_family_is_reported_and_skipped_only_if_the_kernel_lacks_it() {
        for (pushed, blocked) in [
            (&["0.0.0.0/0", "::/0"][..], None),
            (&["0.0.0.0/0"], Some(AddressFamily::Ipv6)),
            (&["::/0"], Some(AddressFamily::Ipv4)),
            (&["10.0.0.0/8"], None),
        ] {
            let plan = plan("1.1.1.1", pushed, &[]).expect("plan");
            assert_eq!(plan.blocked_family, blocked, "{pushed:?}");
        }
        assert_eq!(AddressFamily::Ipv4.to_string(), "IPv4");
        assert_eq!(AddressFamily::Ipv6.to_string(), "IPv6");
        for pushed in [&["0.0.0.0/0", "::/0"][..], &["0.0.0.0/0"]] {
            let reduced = plan("1.1.1.1", pushed, &["2001:db8::/32", "192.0.2.0/24"])
                .expect("plan")
                .without_ipv6();
            assert_eq!(reduced.blocked_family, None, "{pushed:?}");
            assert_eq!(reduced.exemptions.len(), 2, "{pushed:?}");
            assert_eq!(reduced.tunnel.len(), 2, "{pushed:?}");
            assert_eq!(
                added(&reduced.blocks),
                [
                    "-4 route add unreachable 0.0.0.0/1 proto 222 metric 2",
                    "-4 route add unreachable 128.0.0.0/1 proto 222 metric 2",
                    "-4 route add unreachable 1.1.1.1/32 proto 222 metric 4278198272",
                    "-4 route add unreachable 192.0.2.0/24 proto 222 metric 4278198272",
                ]
            );
        }
    }

    #[test]
    fn a_partial_tunnel_changes_only_its_own_prefixes() {
        let plan = plan("1.1.1.1", &["10.0.0.0/8"], &["10.1.0.0/16"]).expect("plan");
        assert_eq!(plan.tunnel.len(), 1);
        assert_eq!(
            added(&plan.blocks),
            [
                "-4 route add unreachable 10.0.0.0/8 proto 222 metric 2",
                "-4 route add unreachable 10.1.0.0/16 proto 222 metric 4278198272",
            ]
        );
        assert_eq!(
            plan.exemptions,
            [Exemption::Excluded("10.1.0.0/16".parse().expect("network"))],
            "the relay is not inside the tunnel's prefix"
        );
        let inside = super::RoutePlan::new(
            "10.2.0.1".parse().expect("relay"),
            &["10.0.0.0/8".parse().expect("network")],
            &["10.2.0.1/32".parse().expect("network")],
        )
        .expect("plan");
        assert_eq!(inside.exemptions.len(), 1, "one route per network");
    }

    #[test]
    fn invalid_and_contradictory_policies_are_refused() {
        for prefix in [
            "10.0.0.1/8",
            "10.0.0.0/33",
            "::/129",
            "10.0.0.0",
            "default",
            "",
        ] {
            assert_eq!(
                plan("1.1.1.1", &[prefix], &[]),
                Err(RouteError::Prefix(prefix.to_owned()))
            );
        }
        for excluded in ["10.0.0.0/8", "0.0.0.0/1", "::/1"] {
            let pushed = ["0.0.0.0/0", "10.0.0.0/8"];
            assert!(matches!(
                plan("1.1.1.1", &pushed, &[excluded]),
                Err(RouteError::Conflict(_))
            ));
        }
        // The tunnel cannot carry its own packets.
        assert!(matches!(
            plan("1.1.1.1", &["1.1.1.1/32"], &[]),
            Err(RouteError::Conflict(_))
        ));
    }

    #[test]
    fn the_relay_keeps_the_path_that_the_host_uses_before_the_tunnel() {
        let relay = "1.1.1.1".parse().expect("relay");
        assert_eq!(words(&path_args(relay)), "-4 -N -o route get 1.1.1.1");
        // The second relay is on the local network.
        for (path, args) in [
            (
                "1.1.1.1 via 192.168.1.1 dev wlan0 src 192.168.1.7 uid 0 \\    cache \n",
                "-4 route add 1.1.1.1/32 via 192.168.1.1 dev wlan0 proto 222 metric 1",
            ),
            (
                "1.1.1.1 dev eth0 src 1.1.1.7 uid 0 \\    cache",
                "-4 route add 1.1.1.1/32 dev eth0 proto 222 metric 1",
            ),
        ] {
            let route = relay_route(relay, path, None).expect("route");
            assert_eq!(added(&[route]), [args]);
        }
        for none in ["", "2 1.1.1.1 dev lo src 1.1.1.1 uid 0", "7 1.1.1.1"] {
            let route = relay_route(relay, none, None);
            assert_eq!(route, Err(RouteError::NoPath(relay)));
        }
    }

    #[test]
    fn a_router_outside_the_networks_of_the_interface_is_used_like_the_host_does() {
        let address = "1.1.1.1".parse().expect("relay");
        let relay = Exemption::Relay(address);
        // Rented servers often have such a router, and an IPv4 network can have IPv6 routers.
        for (listed, path, hop) in [
            (
                "default via 172.31.1.1 dev eth0 proto 16 metric 100 onlink",
                "via 172.31.1.1 dev eth0",
                "via 172.31.1.1 dev eth0 onlink",
            ),
            (
                "default via inet6 fe80::1 dev eth0 proto 16 metric 100",
                "via inet6 fe80::1 dev eth0",
                "via inet6 fe80::1 dev eth0",
            ),
            (
                "default via inet6 fe80::1 dev eth0 proto 16 metric 100 onlink",
                "via inet6 fe80::1 dev eth0",
                "via inet6 fe80::1 dev eth0 onlink",
            ),
        ] {
            let route = relay.route(listed, "srvpn0").expect("listing");
            let path = format!("1.1.1.1 {path} src 198.51.100.7 uid 0 \\    cache");
            let found = relay_route(address, &path, route.as_ref()).expect("route");
            assert_eq!(Some(&found), route.as_ref(), "{listed}");
            assert_eq!(
                words(&found.add_args().expect("route")),
                format!("-4 route add 1.1.1.1/32 {hop} proto 222 metric 1")
            );
            assert_eq!(
                words(&found.remove_args().expect("route")),
                format!("-4 route del 1.1.1.1/32 {hop} proto 222 metric 1")
            );
            // The kernel writes the flags at the end of the line.
            let (hop, flag) = match hop.strip_suffix(" onlink") {
                Some(hop) => (hop, "onlink"),
                None => (hop, ""),
            };
            let installed = format!("1.1.1.1 {hop} proto 222 metric 1 {flag}");
            assert_eq!(found.is_installed(&installed), Ok(true), "{installed}");
            let other = format!("1.1.1.1 {hop} proto 222 metric 1 linkdown");
            assert_eq!(found.is_installed(&other), Ok(flag.is_empty()), "{other}");
        }
        // The same router in the family of the route is written without a name.
        assert_eq!(
            parse_listing("default via inet6 fe80::1 dev eth0").expect("listing")[0].network,
            "0.0.0.0/0".parse().expect("network")
        );
        assert_eq!(
            parse_listing("default via fe80::1 dev eth0").expect("listing")[0].network,
            "::/0".parse().expect("network")
        );
        // Another path than the one of the main table says nothing about its router.
        let main = relay
            .route("default via 172.31.1.1 dev eth0 onlink", "srvpn0")
            .expect("listing");
        let outer = relay_route(address, "1.1.1.1 dev wg0 table 7", main.as_ref()).expect("route");
        assert_eq!(
            words(&outer.add_args().expect("route")),
            "-4 route add 1.1.1.1/32 dev wg0 proto 222 metric 1"
        );
    }

    /// A provider can drop packets that leave with another address of the host.
    #[test]
    fn a_route_keeps_the_source_address_that_the_host_names() {
        let address = "1.1.1.1".parse().expect("relay");
        for (listed, named) in [
            (
                "default via 192.0.2.1 dev eth0 proto 4 src 203.0.113.5 metric 100",
                true,
            ),
            ("default via 192.0.2.1 dev eth0 proto 4 metric 100", false),
        ] {
            let route = Exemption::Relay(address)
                .route(listed, "srvpn0")
                .expect("listing");
            let path = "1.1.1.1 via 192.0.2.1 dev eth0 src 203.0.113.5 uid 0 \\    cache";
            let found = relay_route(address, path, route.as_ref()).expect("route");
            assert_eq!(Some(&found), route.as_ref(), "{listed}");
            let source = if named { " src 203.0.113.5" } else { "" };
            assert_eq!(
                words(&found.add_args().expect("route")),
                format!(
                    "-4 route add 1.1.1.1/32 via 192.0.2.1 dev eth0{source} proto 222 metric 1"
                )
            );
            for (installed, same) in [(" src 203.0.113.5", named), ("", !named)] {
                let line = format!("1.1.1.1 via 192.0.2.1 dev eth0 proto 222{installed} metric 1");
                assert_eq!(found.is_installed(&line), Ok(same), "{line}");
            }
        }
    }

    #[test]
    fn a_path_of_another_vpn_is_recognized_by_its_table() {
        for (path, another) in [
            (
                "1.1.1.1 dev wg0 table 51820 src 10.8.0.2 uid 0 \\    cache",
                true,
            ),
            (
                "1.1.1.1 via 192.168.1.1 dev eth0 src 192.168.1.7 uid 0",
                false,
            ),
        ] {
            assert_eq!(uses_another_table(path), Ok(another), "{path}");
        }
        for (pushed, full) in [
            (&["0.0.0.0/0"][..], true),
            (&["::/1", "8000::/1"], true),
            (&["0.0.0.0/1", "10.0.0.0/8"], false),
        ] {
            let plan = plan("1.1.1.1", pushed, &[]).expect("plan");
            assert_eq!(plan.takes_default(), full, "{pushed:?}");
        }
    }

    #[test]
    fn a_tunnel_route_is_recognized_only_with_its_interface() {
        let route = TunnelRoute("0.0.0.0/1".parse().expect("network"));
        assert_eq!(route.network().to_string(), "0.0.0.0/1");
        for (listing, installed) in [
            ("", false),
            ("0.0.0.0/1 dev srvpn0 proto 3 scope 253 metric 1", true),
            ("0.0.0.0/1 dev srvpn0 proto 3 metric 1 linkdown", true),
            ("0.0.0.0/1 dev srvpn1 proto 3 metric 1", false),
            ("0.0.0.0/1 dev srvpn0 proto 3 metric 9", false),
            ("0.0.0.0/1 via 10.0.0.1 dev srvpn0 metric 1", false),
            ("7 0.0.0.0/1 proto 222 metric 2", false),
            ("128.0.0.0/1 dev srvpn0 proto 3 metric 1", false),
        ] {
            assert_eq!(
                route.is_installed(listing, "srvpn0"),
                Ok(installed),
                "{listing}"
            );
        }
    }

    #[test]
    fn exempt_routes_follow_the_host_to_another_network() {
        let relay = Exemption::Relay("1.1.1.1".parse().expect("relay"));
        assert_eq!(
            words(&relay.lookup_args()),
            "-4 -N -o route show match 1.1.1.1/32"
        );
        // Everything that the helper installs, in the order in which `ip` may print it.
        let own = "0.0.0.0/1 dev srvpn0 proto 3 scope 253 metric 1\n\
                   7 0.0.0.0/1 proto 222 metric 2\n\
                   1.1.1.1 via 192.168.1.1 dev eth0 proto 222 metric 1\n\
                   7 1.1.1.1 proto 222 metric 4278198272\n";
        for (host, expected) in [
            ("", None),
            (
                "default via 10.0.0.1 dev wlan0 proto 16 metric 600",
                Some("-4 route add 1.1.1.1/32 via 10.0.0.1 dev wlan0 proto 222 metric 1"),
            ),
            // The interface with the better metric is preferred, whatever the order.
            (
                "default via 10.0.0.1 dev wlan0 metric 600\ndefault via 192.168.1.1 dev eth0 metric 100",
                Some("-4 route add 1.1.1.1/32 via 192.168.1.1 dev eth0 proto 222 metric 1"),
            ),
            // A static route of the host is more specific than its default route.
            (
                "default via 10.0.0.1 dev wlan0\n1.1.1.0/24 via 10.0.0.9 dev wlan0 metric 700",
                Some("-4 route add 1.1.1.1/32 via 10.0.0.9 dev wlan0 proto 222 metric 1"),
            ),
            (
                "default metric 100 \\ nexthop via 10.0.0.1 dev eth0 weight 1 \\ nexthop via 10.1.0.1 dev eth1 weight 1",
                Some("-4 route add 1.1.1.1/32 via 10.0.0.1 dev eth0 proto 222 metric 1"),
            ),
            ("7 default metric 9", None),
        ] {
            let route = relay
                .route(&format!("{own}{host}\n"), "srvpn0")
                .expect("listing");
            assert_eq!(
                route.map(|route| words(&route.add_args().expect("route"))),
                expected.map(ToOwned::to_owned),
                "{host}"
            );
        }

        let excluded = Exemption::Excluded("2001:db8::/32".parse().expect("network"));
        assert_eq!(
            words(&excluded.lookup_args()),
            "-6 -N -o route show match 2001:db8::/32"
        );
        for (host, expected) in [
            (
                "default via fe80::2 dev wlan0 proto 9 metric 600 pref medium\n\
                 default via fe80::1 dev eth0 proto 9 metric 100 pref medium",
                Some("-6 route add 2001:db8::/32 via fe80::1 dev eth0 proto 222 metric 1"),
            ),
            // A link without a router, such as a mobile connection.
            (
                "default dev ppp0 metric 1024 pref medium",
                Some("-6 route add 2001:db8::/32 dev ppp0 proto 222 metric 1"),
            ),
            // The host's own route for the same network wins over the tunnel already.
            (
                "2001:db8::/32 dev eth0 proto 2 metric 256 pref medium\n\
                 default via fe80::1 dev eth0 metric 100",
                None,
            ),
        ] {
            let route = excluded.route(host, "srvpn0").expect("listing");
            assert_eq!(
                route.map(|route| words(&route.add_args().expect("route"))),
                expected.map(ToOwned::to_owned),
                "{host}"
            );
        }
    }

    #[test]
    fn a_route_is_installed_only_where_it_will_work() {
        let network = "10.0.0.0/8".parse().expect("network");
        let block = HostRoute::block(network, BLOCK_METRIC);
        let fallback = HostRoute::block(network, FALLBACK_METRIC);
        block.ensure_installable("").expect("free");
        let router = "10.0.0.0/8 via 192.168.1.9 dev eth0 proto 4";
        block
            .ensure_installable(&format!("{router} metric 100"))
            .expect("the block wins");
        for conflict in [router.to_owned(), format!("{router} metric 2")] {
            assert!(block.ensure_installable(&conflict).is_err(), "{conflict}");
            // An excluded prefix that is directly connected stays as it is.
            fallback
                .ensure_installable(&conflict)
                .expect("the host's route wins");
        }
        for left_behind in [
            "7 10.0.0.0/8 proto 222 metric 7",
            "10.0.0.0/8 via 192.168.1.1 dev eth0 proto 222 metric 5000",
        ] {
            for route in [&block, &fallback] {
                assert_eq!(
                    route.ensure_installable(left_behind),
                    Err(RouteError::Conflict(network))
                );
            }
        }
    }

    #[test]
    fn only_installed_routes_of_the_helper_are_removed() {
        let relay: IpAddr = "1.1.1.1".parse().expect("relay");
        let exempt = relay_route(relay, "1.1.1.1 via 192.168.1.1 dev eth0", None).expect("route");
        let fallback = HostRoute::block(Network::host(relay), FALLBACK_METRIC);
        let known = [exempt.clone(), fallback.clone()];
        assert_eq!(
            words(&exempt.network().expect("network").listing_args()),
            "-4 -N -o route show exact 1.1.1.1/32"
        );
        assert_eq!(
            words(&exempt.remove_args().expect("route")),
            "-4 route del 1.1.1.1/32 via 192.168.1.1 dev eth0 proto 222 metric 1"
        );
        let exempt_line = "1.1.1.1 via 192.168.1.1 dev eth0 proto 222 metric 1";
        let fallback_line = "7 1.1.1.1 proto 222 metric 4278198272";
        for (listing, installed) in [
            (String::new(), vec![]),
            (exempt_line.to_owned(), vec![exempt.clone()]),
            // A link that lost its carrier changes the text but not the route.
            (
                format!("{exempt_line} linkdown\n{fallback_line}"),
                known.to_vec(),
            ),
            // Another owner's route stays.
            (
                format!("1.1.1.1 via 192.168.1.1 dev eth0 proto 4 metric 50\n{fallback_line}"),
                vec![fallback],
            ),
        ] {
            assert_eq!(installed_routes(&known, &listing), Ok(installed.clone()));
            for route in &known {
                assert_eq!(
                    route.is_installed(&listing).expect("listing"),
                    installed.contains(route)
                );
            }
        }
        for drifted in [
            "1.1.1.1 via 192.168.1.2 dev eth0 proto 222 metric 1",
            "1.1.1.1 via 192.168.1.1 dev eth1 proto 222 metric 1",
            "1.1.1.1 via 192.168.1.1 dev eth0 proto 222 metric 9",
            "1.1.1.1 via 192.168.1.1 dev eth0 proto 222 metric 1 onlink",
            "7 1.1.1.1 proto 222 metric 1",
        ] {
            assert_eq!(
                installed_routes(&known, drifted),
                Err(RouteError::Drifted(Network::host(relay)))
            );
        }
    }

    #[test]
    fn block_routes_are_recognized_in_both_families() {
        for (network, listing, removal) in [
            (
                "0.0.0.0/1",
                "7 0.0.0.0/1 proto 222 metric 2",
                "-4 route del unreachable 0.0.0.0/1 proto 222 metric 2",
            ),
            (
                "8000::/1",
                "7 8000::/1 dev lo proto 222 metric 2 error -101 pref medium",
                "-6 route del unreachable 8000::/1 proto 222 metric 2",
            ),
        ] {
            let block = HostRoute::block(network.parse().expect("network"), BLOCK_METRIC);
            // The route of the live tunnel is in the same listing.
            let listing = format!("{network} dev srvpn0 scope 253 metric 1\n{listing}\n");
            assert_eq!(
                installed_routes(std::slice::from_ref(&block), &listing),
                Ok(vec![block.clone()])
            );
            assert_eq!(words(&block.remove_args().expect("route")), removal);
        }
    }

    #[test]
    fn unclear_listings_are_refused() {
        for listing in [
            "1.1.1.1 via",
            "1.1.1.1 via router dev eth0",
            "1.1.1.1 via inet6",
            "1.1.1.1 dev",
            "1.1.1.1 dev eth0 metric high",
            "somewhere dev eth0",
        ] {
            assert_eq!(
                parse_listing(listing),
                Err(RouteError::Listing(listing.to_owned()))
            );
        }
    }

    #[test]
    fn journaled_routes_survive_a_round_trip() {
        let routes = vec![
            HostRoute::block("::/1".parse().expect("network"), BLOCK_METRIC),
            HostRoute::exempt(
                Network::host("1.1.1.1".parse().expect("relay")),
                NextHop {
                    gateway: Some("fe80::1".to_owned()),
                    device: "eth0".to_owned(),
                    onlink: true,
                    source: Some("203.0.113.5".to_owned()),
                },
            ),
        ];
        let encoded = Encode::encode(&routes);
        let decoded: Vec<HostRoute> = Decode::decode(&mut encoded.as_slice()).expect("routes");
        assert_eq!(decoded, routes);
        let damaged = HostRoute {
            network: "10.0.0.0/8 dev eth0".to_owned(),
            next_hop: None,
            metric: 2,
        };
        assert!(damaged.add_args().is_err());
    }
}
