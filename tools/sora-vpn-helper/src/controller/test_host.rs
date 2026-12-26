//! Simulated host. Its `ip` accepts only the documented forms that the controller needs, and
//! answers like iproute2 on Linux.

use std::{
    cell::{RefCell, RefMut},
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fmt, io,
    net::IpAddr,
    rc::Rc,
};

use sora_vpn_helper::{routes::Network, tunnel::PacketDevice};
use tokio::time::Instant;

use crate::controller::{
    error::{ControllerError, refused},
    network::Host,
    state::State,
    test_policy::NOW_MS,
};

/// Route protocol that marks the routes of the controller.
const MARK: &str = "222";

/// Route in the main table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FakeRoute {
    network: Network,
    gateway: Option<IpAddr>,
    /// A route without a device refuses its traffic.
    device: Option<String>,
    onlink: bool,
    source: Option<IpAddr>,
    protocol: String,
    metric: u32,
}

impl FakeRoute {
    fn new(network: &str, protocol: &str, metric: u32) -> Self {
        Self {
            network: network.parse().expect("network"),
            gateway: None,
            device: None,
            onlink: false,
            source: None,
            protocol: protocol.to_owned(),
            metric,
        }
    }

    pub(crate) fn via(network: &str, gateway: &str, device: &str, metric: u32) -> Self {
        Self {
            gateway: Some(gateway.parse().expect("gateway")),
            device: Some(device.to_owned()),
            ..Self::new(network, "4", metric)
        }
    }

    pub(crate) fn default_via(gateway: &str, device: &str, metric: u32) -> Self {
        let any = if gateway.contains(':') {
            "::/0"
        } else {
            "0.0.0.0/0"
        };
        Self::via(any, gateway, device, metric)
    }

    /// Default route through a router that no route of the interface covers.
    pub(crate) fn onlink_default_via(gateway: &str, device: &str, metric: u32) -> Self {
        Self {
            onlink: true,
            ..Self::via("0.0.0.0/0", gateway, device, metric)
        }
    }

    /// The same route with a preferred source address.
    pub(crate) fn with_source(self, source: &str) -> Self {
        Self {
            source: Some(source.parse().expect("source")),
            ..self
        }
    }

    fn connected(network: &str, device: &str, metric: u32) -> Self {
        Self {
            device: Some(device.to_owned()),
            ..Self::new(network, "2", metric)
        }
    }

    pub(crate) fn marked_block(network: &str, metric: u32) -> Self {
        Self::new(network, MARK, metric)
    }

    pub(crate) fn is_marked(&self) -> bool {
        self.protocol == MARK
    }

    pub(crate) fn is_block(&self) -> bool {
        self.device.is_none()
    }

    pub(crate) fn uses(&self, device: &str) -> bool {
        self.device.as_deref() == Some(device)
    }

    /// The same route without the mark of the controller.
    pub(crate) fn owned_by_the_host(&self) -> Self {
        Self {
            protocol: "4".to_owned(),
            ..self.clone()
        }
    }

    fn is_ipv4(&self) -> bool {
        self.network.address().is_ipv4()
    }

    fn covers(&self, other: Network) -> bool {
        let aligned = |address: IpAddr| match address {
            IpAddr::V4(address) => u128::from(address.to_bits()) << 96,
            IpAddr::V6(address) => address.to_bits(),
        };
        let prefix = u32::from(self.network.prefix());
        let difference = aligned(self.network.address()) ^ aligned(other.address());
        self.is_ipv4() == other.address().is_ipv4()
            && self.network.prefix() <= other.prefix()
            && difference.leading_zeros() >= prefix
    }

    /// Route from the words that follow `ip -4 route add`.
    fn parse(mut words: &[&str]) -> Option<Self> {
        let is_block = words.first() == Some(&"unreachable");
        if is_block {
            words = &words[1..];
        }
        let (network, mut words) = words.split_first()?;
        let mut route = Self {
            network: network.parse().ok()?,
            // Routes without an explicit protocol are of the type `boot`.
            ..Self::new("::/0", "3", 0)
        };
        loop {
            words = match words {
                [] => break,
                ["onlink", rest @ ..] => {
                    route.onlink = true;
                    rest
                }
                // A router with the other address family needs the name of its family.
                ["via", "inet6", router, rest @ ..] if route.is_ipv4() => {
                    route.gateway = Some(IpAddr::V6(router.parse().ok()?));
                    rest
                }
                ["via", router, rest @ ..] => {
                    let router: IpAddr = router.parse().ok()?;
                    if router.is_ipv4() != route.is_ipv4() {
                        return None;
                    }
                    route.gateway = Some(router);
                    rest
                }
                ["dev", device, rest @ ..] => {
                    route.device = Some((*device).to_owned());
                    rest
                }
                ["src", source, rest @ ..] => {
                    route.source = Some(source.parse().ok()?);
                    rest
                }
                ["proto", protocol, rest @ ..] => {
                    (*protocol).clone_into(&mut route.protocol);
                    rest
                }
                ["metric", metric, rest @ ..] => {
                    route.metric = metric.parse().ok()?;
                    rest
                }
                _ => return None,
            };
        }
        (is_block == route.device.is_none()).then_some(route)
    }

    /// The router as `ip` writes it.
    fn router(&self) -> String {
        match self.gateway {
            Some(router) if router.is_ipv6() && self.is_ipv4() => format!("via inet6 {router} "),
            Some(router) => format!("via {router} "),
            None => String::new(),
        }
    }

    /// Whether the host reaches the router of `other` only because this route declares it.
    fn declares_router_of(&self, other: &Self) -> bool {
        self.onlink && (&self.gateway, &self.device) == (&other.gateway, &other.device)
    }
}

impl fmt::Display for FakeRoute {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let address = self.network.address();
        // The type `RTN_UNREACHABLE`: `-N` turns the names of types into numbers as well.
        if self.device.is_none() {
            formatter.write_str("7 ")?;
        }
        if self.network.prefix() == 0 {
            formatter.write_str("default ")?;
        } else if self.network == Network::host(address) {
            write!(formatter, "{address} ")?;
        } else {
            write!(formatter, "{} ", self.network)?;
        }
        formatter.write_str(&self.router())?;
        match &self.device {
            Some(device) => write!(formatter, "dev {device} ")?,
            None if self.is_ipv4() => {}
            None => formatter.write_str("dev lo ")?,
        }
        write!(formatter, "proto {} ", self.protocol)?;
        if let Some(source) = self.source {
            write!(formatter, "src {source} ")?;
        }
        if self.metric != 0 {
            write!(formatter, "metric {} ", self.metric)?;
        }
        if self.onlink {
            formatter.write_str("onlink ")?;
        }
        if !self.is_ipv4() {
            formatter.write_str("pref medium")?;
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Machine {
    interfaces: Vec<String>,
    routes: Vec<FakeRoute>,
    ipv6: bool,
    /// Interfaces that stay without a descriptor.
    persistent: BTreeSet<String>,
    /// The resolver forgets them together with the interface.
    name_servers: BTreeMap<String, Vec<String>>,
    /// Answer of a policy routing rule to `ip route get`.
    policy_path: Option<String>,
    state: Option<Vec<u8>>,
    log: Vec<String>,
    /// Number of operations until the process dies, and whether the last one still happens.
    crash: Option<(usize, bool)>,
    dead: bool,
    custody_lost: bool,
    disk_full: bool,
    started: Option<Instant>,
}

impl Machine {
    fn now_ms(&self) -> u64 {
        let elapsed = self
            .started
            .map_or(0, |started| started.elapsed().as_millis());
        NOW_MS + u64::try_from(elapsed).expect("short test")
    }

    /// The most specific route wins, then the one with the lowest metric.
    fn best_route(&self, address: IpAddr) -> Option<&FakeRoute> {
        let target = Network::host(address);
        self.routes
            .iter()
            .filter(|route| route.covers(target))
            .max_by_key(|route| (route.network.prefix(), Reverse(route.metric)))
    }

    fn remove_interface(&mut self, name: &str) {
        self.interfaces.retain(|interface| interface != name);
        self.routes
            .retain(|route| route.device.as_deref() != Some(name));
        self.name_servers.remove(name);
        self.persistent.remove(name);
    }

    /// The last descriptor of an interface was closed.
    fn close_interface(&mut self, name: &str) {
        if !self.persistent.contains(name) {
            self.remove_interface(name);
        }
    }

    fn listing(&self, ipv4: bool, selected: impl Fn(&FakeRoute) -> bool) -> String {
        let mut listing = String::new();
        for route in &self.routes {
            if route.is_ipv4() == ipv4 && selected(route) {
                listing.push_str(&format!("{route}\n"));
            }
        }
        listing
    }

    fn command(&mut self, program: &str, words: &[&str]) -> Result<String, ControllerError> {
        let family = words.first().and_then(|flag| match *flag {
            "-4" => Some(true),
            "-6" if self.ipv6 => Some(false),
            _ => None,
        });
        let known = |interface: &&str| self.interfaces.iter().any(|name| name == interface);
        match (program, words) {
            ("ip", [_, "-N", "-o", "route", "show", selector, network]) => {
                let (Some(ipv4), Ok(network)) = (family, network.parse::<Network>()) else {
                    return refused("Error: inet prefix is expected");
                };
                return match *selector {
                    "exact" => Ok(self.listing(ipv4, |route| route.network == network)),
                    "match" => Ok(self.listing(ipv4, |route| route.covers(network))),
                    _ => refused("unknown selector"),
                };
            }
            ("ip", [_, "-N", "-o", "route", "get", address]) => {
                if let Some(path) = &self.policy_path {
                    return Ok(path.clone());
                }
                let path = family
                    .and(address.parse().ok())
                    .and_then(|address| self.best_route(address));
                // The answer does not repeat the flags of the route.
                return match path.and_then(|path| Some((path.router(), path.device.as_ref()?))) {
                    Some((router, device)) => Ok(format!(
                        "{address} {router}dev {device} src 192.0.2.99 uid 0 \\    cache \n"
                    )),
                    None => refused("RTNETLINK answers: Network is unreachable"),
                };
            }
            ("ip", [_, "route", "add", route @ ..]) => {
                let Some(route) = FakeRoute::parse(route).filter(|route| {
                    family == Some(route.is_ipv4())
                        && route.device.as_deref().is_none_or(|name| known(&name))
                }) else {
                    return refused("Error: invalid route");
                };
                let is_same = |other: &FakeRoute| {
                    other.network == route.network && other.metric == route.metric
                };
                if self.routes.iter().any(is_same) {
                    return refused("RTNETLINK answers: File exists");
                }
                let is_declared = |other: &FakeRoute| other.declares_router_of(&route);
                if !route.onlink && self.routes.iter().any(is_declared) {
                    return refused("Error: Nexthop has invalid gateway.");
                }
                self.routes.push(route);
            }
            ("ip", [_, "route", "del", route @ ..]) => {
                let position = FakeRoute::parse(route)
                    .filter(|route| family == Some(route.is_ipv4()))
                    .and_then(|route| self.routes.iter().position(|other| *other == route));
                let Some(position) = position else {
                    return refused("RTNETLINK answers: No such process");
                };
                self.routes.remove(position);
            }
            ("ip", ["link", "set", "dev", interface, "mtu", "1280", "up"]) if known(interface) => {}
            ("ip", ["link", "delete", "dev", interface]) if known(interface) => {
                self.remove_interface(interface);
            }
            ("ip", [_, "address", "add", address, "dev", interface])
                if known(interface) && family == Some(!address.contains(':')) => {}
            ("resolvectl", ["dns", interface, servers @ ..]) if known(interface) => {
                let servers = servers.iter().map(ToString::to_string).collect();
                self.name_servers.insert((*interface).to_owned(), servers);
            }
            ("resolvectl", ["domain", interface, "~."])
            | ("resolvectl", ["default-route", interface, "true"])
                if known(interface) => {}
            _ => return refused(format!("invalid command: {program} {}", words.join(" "))),
        }
        Ok(String::new())
    }
}

/// Handle of a simulated host. Clones share it.
#[derive(Debug, Clone)]
pub(crate) struct FakeHost(Rc<RefCell<Machine>>);

/// Descriptor of a tunnel interface. Like the kernel, the host keeps the interface until the last
/// copy is closed.
#[derive(Debug, Clone)]
pub(crate) struct FakeDevice(Rc<Interface>);

#[derive(Debug)]
struct Interface {
    host: FakeHost,
    name: String,
}

impl FakeDevice {
    pub(crate) fn name(&self) -> &str {
        &self.0.name
    }
}

/// No program on this host sends anything.
impl PacketDevice for FakeDevice {
    async fn recv(&self, _packet: &mut [u8]) -> io::Result<usize> {
        std::future::pending().await
    }

    async fn send(&self, packet: &[u8]) -> io::Result<usize> {
        Ok(packet.len())
    }
}

impl Drop for Interface {
    fn drop(&mut self) {
        self.host.machine().close_interface(&self.name);
    }
}

impl FakeHost {
    /// Host with a wired and an unused wireless interface.
    pub(crate) fn with_ipv4_and_ipv6() -> Self {
        let host = Self::with_ipv4_only();
        host.machine().ipv6 = true;
        host.add_route(FakeRoute::connected("fe80::/64", "eth0", 256));
        host.add_route(FakeRoute::default_via("fe80::1", "eth0", 1_024));
        host
    }

    pub(crate) fn with_ipv4_only() -> Self {
        let host = Self(Rc::new(RefCell::new(Machine {
            interfaces: vec!["eth0".to_owned(), "wlan0".to_owned()],
            started: Some(Instant::now()),
            ..Machine::default()
        })));
        host.add_route(FakeRoute::connected("192.168.1.0/24", "eth0", 100));
        host.add_route(FakeRoute::default_via("192.168.1.1", "eth0", 100));
        host
    }

    fn machine(&self) -> RefMut<'_, Machine> {
        self.0.borrow_mut()
    }

    pub(crate) fn routes(&self) -> Vec<FakeRoute> {
        self.machine().routes.clone()
    }

    /// Routes that do not belong to the VPN.
    pub(crate) fn foreign_routes(&self) -> Vec<FakeRoute> {
        let is_tunnel = |route: &FakeRoute| {
            let device = route.device.as_deref().unwrap_or_default();
            device.starts_with("srvpn")
        };
        let mut routes = self.routes();
        routes.retain(|route| !route.is_marked() && !is_tunnel(route));
        routes
    }

    pub(crate) fn add_route(&self, route: FakeRoute) {
        self.machine().routes.push(route);
    }

    pub(crate) fn remove_route(&self, route: &FakeRoute) {
        let mut machine = self.machine();
        let count = machine.routes.len();
        machine.routes.retain(|other| other != route);
        assert_eq!(machine.routes.len() + 1, count, "{route}");
    }

    pub(crate) fn interfaces(&self) -> Vec<String> {
        self.machine().interfaces.clone()
    }

    pub(crate) fn add_interface(&self, name: &str) {
        self.machine().interfaces.push(name.to_owned());
    }

    pub(crate) fn remove_interface(&self, name: &str) {
        self.machine().remove_interface(name);
    }

    /// Keep an interface without a descriptor. Every process that has one can ask for this.
    pub(crate) fn make_persistent(&self, name: &str) {
        assert!(self.interfaces().iter().any(|interface| interface == name));
        self.machine().persistent.insert(name.to_owned());
    }

    pub(crate) fn name_servers(&self) -> Vec<String> {
        let machine = self.machine();
        machine.name_servers.values().flatten().cloned().collect()
    }

    /// Interface for packets to this address, unless they are refused.
    pub(crate) fn device_for(&self, address: &str) -> Option<String> {
        let machine = self.machine();
        let route = machine.best_route(address.parse().expect("address"))?;
        route.device.clone()
    }

    pub(crate) fn gateway_for(&self, address: &str) -> Option<String> {
        let machine = self.machine();
        let route = machine.best_route(address.parse().expect("address"))?;
        route.gateway.map(|gateway| gateway.to_string())
    }

    pub(crate) fn set_policy_path(&self, path: &str) {
        self.machine().policy_path = Some(path.to_owned());
    }

    /// State in the file.
    pub(crate) fn saved(&self) -> State {
        match &self.machine().state {
            Some(frame) => State::decode_frame(frame).expect("saved state"),
            None => State::default(),
        }
    }

    /// Everything that the controller has done.
    pub(crate) fn log(&self) -> Vec<String> {
        self.machine().log.clone()
    }

    /// Kill the process during the operation after this number of further ones.
    pub(crate) fn crash_after(&self, operations: usize, effect_happens: bool) {
        self.machine().crash = Some((operations, effect_happens));
    }

    /// Continue with another process. The kernel has closed the interface of a killed one.
    pub(crate) fn repair(&self) {
        let mut machine = self.machine();
        machine.crash = None;
        machine.dead = false;
        for name in machine.interfaces.clone() {
            if name.starts_with("srvpn") {
                machine.close_interface(&name);
            }
        }
    }

    /// Make every command end without proof that it is over.
    pub(crate) fn lose_custody(&self) {
        self.machine().custody_lost = true;
    }

    /// Refuse to save the state from now on, or accept it again.
    pub(crate) fn fill_disk(&self, full: bool) {
        self.machine().disk_full = full;
    }

    fn operation<T>(
        &self,
        entry: String,
        effect: impl FnOnce(&mut Machine) -> Result<T, ControllerError>,
    ) -> Result<T, ControllerError> {
        let mut machine = self.machine();
        machine.log.push(entry);
        if machine.dead {
            return refused("the process is dead");
        }
        if let Some((operations, effect_happens)) = machine.crash {
            if operations == 0 {
                machine.dead = true;
                if effect_happens {
                    // The process does not learn the result.
                    let _ = effect(&mut machine);
                }
                return refused("the process is dead");
            }
            machine.crash = Some((operations - 1, effect_happens));
        }
        effect(&mut machine)
    }
}

impl Host for FakeHost {
    type Device = FakeDevice;

    fn save(&mut self, state: &State) -> Result<(), ControllerError> {
        let entry = match &state.network {
            Some(journal) => format!("save {:?}", journal.phase),
            None => format!("save {:?}", state.phase),
        };
        self.operation(entry, |machine| {
            if machine.disk_full {
                return refused("no space left");
            }
            machine.state = Some(state.encode_frame()?);
            Ok(())
        })
    }

    fn run(&mut self, program: &str, arguments: &[String]) -> Result<String, ControllerError> {
        let words: Vec<_> = arguments.iter().map(String::as_str).collect();
        self.operation(format!("{program} {}", words.join(" ")), |machine| {
            if machine.custody_lost {
                return Err(ControllerError::CommandCustody("simulated".to_owned()));
            }
            machine.command(program, &words)
        })
    }

    fn now_ms(&self) -> Result<u64, ControllerError> {
        Ok(self.machine().now_ms())
    }

    fn has_ipv6(&mut self) -> bool {
        self.machine().ipv6
    }

    fn create_interface(&mut self, name: &str) -> Result<FakeDevice, ControllerError> {
        self.operation(format!("create {name}"), |machine| {
            if machine.interfaces.iter().any(|interface| interface == name) {
                return refused("the interface exists");
            }
            machine.interfaces.push(name.to_owned());
            Ok(())
        })?;
        Ok(FakeDevice(Rc::new(Interface {
            host: self.clone(),
            name: name.to_owned(),
        })))
    }

    fn end_persistence(&mut self, device: &FakeDevice) -> Result<(), ControllerError> {
        let name = device.name().to_owned();
        self.operation(format!("release {name}"), |machine| {
            machine.persistent.remove(&name);
            Ok(())
        })
    }

    fn interface_is_gone(&mut self, name: &str) -> Result<bool, ControllerError> {
        self.operation(format!("look for {name}"), |machine| {
            Ok(machine.interfaces.iter().all(|interface| interface != name))
        })
    }
}
