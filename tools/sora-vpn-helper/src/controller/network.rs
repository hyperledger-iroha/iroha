//! Changes of the host network: setting a session up, following the host, and undoing everything.
//!
//! The complete list of host routes is saved before the first one is added. Undoing it asks the
//! kernel which of them exist, so it works after a crash at any point and can be repeated.

use std::{collections::BTreeMap, net::IpAddr};

use iroha_data_model::soranet::vpn::VPN_DEFAULT_TUNNEL_MTU_BYTES;
use sora_vpn_helper::routes::{
    Exemption, HostRoute, Network, RouteError, RoutePlan, TunnelRoute, installed_routes, path_args,
    relay_route, uses_another_table,
};

use crate::controller::{
    error::{ControllerError, refused},
    policy::SessionPolicy,
    state::{JournalPhase, NetworkJournal, Phase, State},
};

const IP: &str = "ip";
const RESOLVECTL: &str = "resolvectl";
/// Programs without which no session is possible. The second one belongs to systemd-resolved.
pub(crate) const REQUIRED_PROGRAMS: [&str; 2] = [IP, RESOLVECTL];

/// The host as this module changes it. Tests replace it with a simulated one.
pub(crate) trait Host {
    /// Tunnel interface. The kernel removes it with the last descriptor, unless a process with a
    /// descriptor has made it persistent.
    type Device;

    /// Save the state so that another process can continue from it.
    fn save(&mut self, state: &State) -> Result<(), ControllerError>;

    /// Run a system program to its end and return its output.
    fn run(&mut self, program: &str, arguments: &[String]) -> Result<String, ControllerError>;

    /// Wall-clock time.
    fn now_ms(&self) -> Result<u64, ControllerError>;

    fn has_ipv6(&mut self) -> bool;

    fn create_interface(&mut self, name: &str) -> Result<Self::Device, ControllerError>;

    /// Have the kernel remove the interface with the last descriptor, whatever another process has
    /// asked for.
    fn end_persistence(&mut self, device: &Self::Device) -> Result<(), ControllerError>;

    /// Wait for a moment until an interface that has no descriptor is gone.
    fn interface_is_gone(&mut self, name: &str) -> Result<bool, ControllerError>;
}

/// Name of the interface of one session. Linux allows 15 bytes.
pub(crate) fn interface_name(session_id: &[u8; 16]) -> String {
    let digest = blake3::hash(session_id);
    format!("srvpn{}", hex::encode(&digest.as_bytes()[..5]))
}

/// Says whether the setup is still worthwhile. The session may end while a program runs.
type Check<'a> = &'a mut dyn FnMut() -> Result<(), ControllerError>;

fn step<H: Host>(
    host: &mut H,
    check: Check<'_>,
    program: &str,
    arguments: &[String],
) -> Result<String, ControllerError> {
    let output = host.run(program, arguments)?;
    check()?;
    Ok(output)
}

fn words<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.map(ToOwned::to_owned).to_vec()
}

fn list<H: Host>(host: &mut H, network: &Network) -> Result<String, ControllerError> {
    host.run(IP, &network.listing_args())
}

/// Add a route and check that the kernel has it as intended.
fn install<H: Host>(host: &mut H, route: &HostRoute) -> Result<(), ControllerError> {
    let network = route.network()?;
    add(host, &network, &route.add_args()?, |listing| {
        route.is_installed(listing)
    })
}

fn add<H: Host>(
    host: &mut H,
    network: &Network,
    arguments: &[String],
    is_installed: impl FnOnce(&str) -> Result<bool, RouteError>,
) -> Result<(), ControllerError> {
    host.run(IP, arguments)?;
    if is_installed(&list(host, network)?)? {
        Ok(())
    } else {
        refused(format!("the kernel did not keep the route for {network}"))
    }
}

/// Routes that must stay correct while the session lasts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RouteFollower {
    /// Networks whose routes follow the host to another network.
    exemptions: Vec<Exemption>,
    tunnel: Vec<TunnelRoute>,
}

/// Set up the interface, the routes and the name servers of a session.
///
/// After an error the caller has to end the worker and call [`clean_up`].
pub(crate) fn prepare<H: Host>(
    host: &mut H,
    state: &mut State,
    policy: &SessionPolicy,
    relay: IpAddr,
    check: Check<'_>,
) -> Result<(H::Device, RouteFollower), ControllerError> {
    check()?;
    let interface = interface_name(&policy.session_id);
    let mut plan = RoutePlan::new(relay, &policy.pushed_routes, &policy.excluded_routes)?;
    if !host.has_ipv6() {
        plan = plan.without_ipv6();
    }
    if plan.tunnel.is_empty() {
        return refused("this VPN carries only IPv6, which this host does not have");
    }

    let mut routes = Vec::new();
    let mut following = Vec::new();
    for exemption in &plan.exemptions {
        let listing = step(host, check, IP, &exemption.lookup_args())?;
        let found = exemption.route(&listing, &interface)?;
        let route = match exemption {
            Exemption::Relay(relay) => {
                let path = step(host, check, IP, &path_args(*relay))?;
                // Such a VPN marks its own packets, so that they use the main table. The routes of
                // a full tunnel are there and would catch them: this VPN would carry the other one,
                // and the other one this VPN, so nothing would arrive.
                if plan.takes_default() && uses_another_table(&path)? {
                    return refused(
                        "another VPN already carries the traffic of this host with its own routing \
                         table; disconnect it first",
                    );
                }
                Some(relay_route(*relay, &path, found.as_ref())?)
            }
            Exemption::Excluded(_) => found.clone(),
        };
        // They differ when a policy routing rule, for example of another tunnel, carries the
        // relay. The main routing table cannot tell where that rule leads later.
        if route == found {
            following.push(*exemption);
        }
        routes.extend(route);
    }
    for block in &plan.blocks {
        let listing = step(host, check, IP, &block.network()?.listing_args())?;
        block.ensure_installable(&listing)?;
    }
    routes.extend(plan.blocks);

    state.network = Some(NetworkJournal {
        interface: interface.clone(),
        phase: JournalPhase::Planned,
        routes: routes.clone(),
        blocked_family: plan.blocked_family,
    });
    host.save(state)?;
    // From here on nothing leaves the host outside the tunnel unless it is exempt.
    for route in &routes {
        check()?;
        install(host, route)?;
    }

    check()?;
    let device = host.create_interface(&interface)?;
    let mtu = VPN_DEFAULT_TUNNEL_MTU_BYTES.to_string();
    step(
        host,
        check,
        IP,
        &words(["link", "set", "dev", &interface, "mtu", &mtu, "up"]),
    )?;
    for address in policy.tunnel_addresses() {
        let is_ipv4 = !address.contains(':');
        if is_ipv4 || host.has_ipv6() {
            let family = if is_ipv4 { "-4" } else { "-6" };
            step(
                host,
                check,
                IP,
                &words([family, "address", "add", &address, "dev", &interface]),
            )?;
        }
    }
    for route in &plan.tunnel {
        step(host, check, IP, &route.add_args(&interface))?;
    }
    let mut servers = words(["dns", &interface]);
    servers.extend(policy.dns_servers.iter().map(ToString::to_string));
    step(host, check, RESOLVECTL, &servers)?;
    step(
        host,
        check,
        RESOLVECTL,
        &words(["domain", &interface, "~."]),
    )?;
    step(
        host,
        check,
        RESOLVECTL,
        &words(["default-route", &interface, "true"]),
    )?;

    if let Some(journal) = &mut state.network {
        journal.phase = JournalPhase::Prepared;
    }
    host.save(state)?;
    Ok((
        device,
        RouteFollower {
            exemptions: following,
            tunnel: plan.tunnel,
        },
    ))
}

impl RouteFollower {
    /// Add the block and tunnel routes that are missing. Other software of the host may remove
    /// routes that it does not know, and traffic could then leave outside the tunnel.
    ///
    /// After an error the session cannot go on.
    pub(crate) fn restore<H: Host>(
        &self,
        host: &mut H,
        state: &State,
    ) -> Result<(), ControllerError> {
        let Some(journal) = &state.network else {
            return Ok(());
        };
        let interface = &journal.interface;
        for block in journal.routes.iter().filter(|route| route.is_block()) {
            let network = block.network()?;
            let listing = list(host, &network)?;
            if !block.is_installed(&listing)? {
                install(host, block)?;
            }
            // Every tunnel route has a block route for the same network.
            for route in self
                .tunnel
                .iter()
                .filter(|route| route.network() == network)
            {
                if !route.is_installed(&listing, interface)? {
                    add(host, &network, &route.add_args(interface), |listing| {
                        route.is_installed(listing, interface)
                    })?;
                }
            }
        }
        Ok(())
    }

    /// Bring the exempt routes in line with the network that the host uses now.
    ///
    /// The kernel drops them when their interface disappears, and a gateway of the previous network
    /// answers nobody. The relay is unreachable then until its route is replaced.
    ///
    /// A working circuit keeps the path that it has, so then only missing routes are added.
    pub(crate) fn follow<H: Host>(
        &self,
        host: &mut H,
        state: &mut State,
        connected: bool,
    ) -> Result<(), ControllerError> {
        for exemption in &self.exemptions {
            let Some(journal) = &state.network else {
                return Ok(());
            };
            let network = exemption.network();
            let listing = host.run(IP, &exemption.lookup_args())?;
            let wanted = exemption.route(&listing, &journal.interface)?;
            let current = journal
                .routes
                .iter()
                .find(|route| !route.is_block() && route.network() == Ok(network))
                .cloned();
            let installed = match &current {
                Some(route) => route.is_installed(&listing)?,
                None => false,
            };
            let is_right = current == wanted && (installed || wanted.is_none());
            if is_right || (connected && installed) {
                continue;
            }
            if installed && let Some(current) = &current {
                host.run(IP, &current.remove_args()?)?;
            }
            if current != wanted {
                // Neither route exists at this moment, so the journal is right before and after.
                // The memory changes only with the file. Otherwise the next call would add a route
                // that nobody could undo.
                let mut next = state.clone();
                if let Some(journal) = &mut next.network {
                    journal
                        .routes
                        .retain(|route| Some(route) != current.as_ref());
                    journal.routes.extend(wanted.clone());
                }
                host.save(&next)?;
                *state = next;
            }
            if let Some(wanted) = &wanted {
                install(host, wanted)?;
            }
        }
        Ok(())
    }
}

/// Undo all changes and forget the session. The caller has ended its processes and closed the
/// interface before.
///
/// Every route is attempted. After an error the state still has the journal, and the user can
/// repeat the attempt with `repair`.
pub(crate) fn clean_up<H: Host>(host: &mut H, state: &mut State) -> Result<(), ControllerError> {
    if let Some(journal) = &mut state.network {
        journal.phase = JournalPhase::Cleaning;
        let interface = journal.interface.clone();
        let routes = journal.routes.clone();
        state.phase = Phase::RepairRequired;
        "removing the routes of the VPN".clone_into(&mut state.message);
        host.save(state)?;
        if let Err(error) = remove_routes(host, &interface, &routes) {
            state.message = format!("the network could not be restored: {error}");
            host.save(state)?;
            return Err(error);
        }
    }
    *state = State::default();
    host.save(state)
}

fn remove_routes<H: Host>(
    host: &mut H,
    interface: &str,
    routes: &[HostRoute],
) -> Result<(), ControllerError> {
    if !host.interface_is_gone(interface)? {
        // The processes of the session have ended. A worker that somebody took over can have made
        // the interface persistent before.
        host.run(IP, &words(["link", "delete", "dev", interface]))?;
        if !host.interface_is_gone(interface)? {
            return refused(format!("the interface {interface} cannot be removed"));
        }
    }
    let mut networks: BTreeMap<Network, Vec<HostRoute>> = BTreeMap::new();
    for route in routes {
        networks
            .entry(route.network()?)
            .or_default()
            .push(route.clone());
    }
    let mut problems = Vec::new();
    for (network, known) in networks {
        match remove_network(host, &network, &known) {
            Ok(()) => {}
            // Another command could interfere with the one that may still be running.
            Err(error @ ControllerError::CommandCustody(_)) => return Err(error),
            Err(error) => problems.push(error.to_string()),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        refused(problems.join("; "))
    }
}

fn remove_network<H: Host>(
    host: &mut H,
    network: &Network,
    known: &[HostRoute],
) -> Result<(), ControllerError> {
    let listing = list(host, network)?;
    let installed = installed_routes(known, &listing)?;
    for route in &installed {
        host.run(IP, &route.remove_args()?)?;
    }
    if !installed.is_empty() && !installed_routes(known, &list(host, network)?)?.is_empty() {
        return Err(RouteError::Drifted(*network).into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::{
        state::{
            SessionBinding,
            tests::{OWNER, supervisor_process, worker_process},
        },
        test_host::{FakeHost, FakeRoute},
        test_policy::{EXPIRES_AT_MS, policy, sign},
    };

    const RELAY: &str = "93.184.216.34";

    fn relay() -> IpAddr {
        RELAY.parse().expect("relay")
    }

    fn starting(policy: &SessionPolicy) -> State {
        State {
            worker: Some(worker_process()),
            session: Some(SessionBinding {
                session_id: policy.session_id,
                relay_endpoint: policy.pins.endpoint.clone(),
                ticket_expires_at_ms: EXPIRES_AT_MS,
            }),
            ..State::starting(OWNER, supervisor_process())
        }
    }

    /// Full tunnel for both families with an excluded prefix in each of them.
    fn full_policy() -> SessionPolicy {
        let networks = |texts: &[&str]| -> Vec<Network> {
            texts
                .iter()
                .map(|text| text.parse().expect("network"))
                .collect()
        };
        let mut policy = policy();
        policy.pushed_routes = networks(&["0.0.0.0/0", "::/0"]);
        policy.excluded_routes = networks(&["192.0.2.0/24", "192.168.1.0/24", "2001:db8::/32"]);
        sign(&mut policy);
        policy
    }

    #[test]
    fn the_setup_runs_exactly_these_commands() {
        let policy = policy();
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        let (device, _follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        let interface = interface_name(&policy.session_id);
        assert_eq!(interface.len(), 15);
        let addresses = policy.tunnel_addresses();
        let show =
            |family: &str, network: &str| format!("ip {family} -N -o route show exact {network}");
        let half_blocks = [
            ("-4", "0.0.0.0/1"),
            ("-4", "128.0.0.0/1"),
            ("-6", "::/1"),
            ("-6", "8000::/1"),
        ];
        let mut expected = vec![
            format!("ip -4 -N -o route show match {RELAY}/32"),
            format!("ip -4 -N -o route get {RELAY}"),
            "ip -4 -N -o route show match 192.0.2.0/24".to_owned(),
        ];
        expected.extend(half_blocks.map(|(family, network)| show(family, network)));
        expected.push(show("-4", &format!("{RELAY}/32")));
        expected.push(show("-4", "192.0.2.0/24"));
        expected.push("save Planned".to_owned());
        let mut add = |route: String, family: &str, network: &str| {
            expected.push(format!("ip {family} route add {route}"));
            expected.push(show(family, network));
        };
        let exempt =
            |network: &str| format!("{network} via 192.168.1.1 dev eth0 proto 222 metric 1");
        let relay_network = format!("{RELAY}/32");
        add(exempt(&relay_network), "-4", &relay_network);
        add(exempt("192.0.2.0/24"), "-4", "192.0.2.0/24");
        for (family, network) in half_blocks {
            add(
                format!("unreachable {network} proto 222 metric 2"),
                family,
                network,
            );
        }
        for network in [relay_network.as_str(), "192.0.2.0/24"] {
            add(
                format!("unreachable {network} proto 222 metric 4278198272"),
                "-4",
                network,
            );
        }
        expected.extend([
            format!("create {interface}"),
            format!("ip link set dev {interface} mtu 1280 up"),
            format!("ip -4 address add {} dev {interface}", addresses[0]),
            format!("ip -6 address add {} dev {interface}", addresses[1]),
            format!("ip -4 route add 0.0.0.0/1 dev {interface} metric 1"),
            format!("ip -4 route add 128.0.0.0/1 dev {interface} metric 1"),
            format!("resolvectl dns {interface} 1.1.1.1"),
            format!("resolvectl domain {interface} ~."),
            format!("resolvectl default-route {interface} true"),
            "save Prepared".to_owned(),
        ]);
        assert_eq!(host.log(), expected);
        let journal = state.network.as_ref().expect("journal");
        assert_eq!(
            journal.blocked_family,
            Some(sora_vpn_helper::routes::AddressFamily::Ipv6)
        );
        assert_eq!(host.saved(), state);
        drop(device);
        assert_eq!(host.interfaces(), ["eth0", "wlan0"]);
    }

    /// Stop the process at every point of the setup, then let another process undo its changes.
    #[test]
    fn a_crash_at_any_point_can_be_undone() {
        let policy = full_policy();
        for effect_happens in [false, true] {
            let mut crash_after = 0;
            loop {
                let mut host = FakeHost::with_ipv4_and_ipv6();
                let before = host.routes();
                let mut state = starting(&policy);
                host.save(&state).expect("save");
                host.crash_after(crash_after, effect_happens);
                let result = prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(()));
                let finished = result.is_ok();
                // The kernel closes the descriptors of a dead process.
                drop(result);

                host.repair();
                let mut state = host.saved();
                clean_up(&mut host, &mut state).expect("clean up");
                assert_eq!(host.routes(), before, "crash after {crash_after} steps");
                assert_eq!(host.interfaces(), ["eth0", "wlan0"]);
                assert_eq!(host.name_servers(), Vec::<String>::new());
                assert_eq!(state, State::default());
                assert_eq!(host.saved(), State::default());
                if finished {
                    break;
                }
                crash_after += 1;
            }
            assert!(crash_after > 40, "only {crash_after} steps were tested");
        }
    }

    #[test]
    fn a_session_that_ends_during_the_setup_stops_it() {
        let policy = full_policy();
        let mut checks = 0;
        loop {
            let mut host = FakeHost::with_ipv4_and_ipv6();
            let before = host.routes();
            let mut state = starting(&policy);
            let mut remaining = checks;
            let mut check = || {
                if remaining == 0 {
                    return refused("the worker ended");
                }
                remaining -= 1;
                Ok(())
            };
            let result = prepare(&mut host, &mut state, &policy, relay(), &mut check);
            if result.is_ok() {
                break;
            }
            let commands = host.log().len();
            drop(result);
            clean_up(&mut host, &mut state).expect("clean up");
            assert!(commands <= 2 * checks + 3, "{commands} after {checks}");
            assert_eq!(host.routes(), before, "ended at check {checks}");
            checks += 1;
        }
        assert!(checks > 20, "only {checks} checks were tested");
    }

    #[test]
    fn a_crash_while_cleaning_up_can_be_undone_as_well() {
        let policy = full_policy();
        // A worker that somebody took over can have made the interface persistent.
        for (effect_happens, persistent) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let mut crash_after = 0;
            loop {
                let mut host = FakeHost::with_ipv4_and_ipv6();
                let before = host.routes();
                let mut state = starting(&policy);
                let (device, _follower) =
                    prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(()))
                        .expect("network");
                if persistent {
                    host.make_persistent(device.name());
                }
                drop(device);
                assert_eq!(host.interfaces().len(), 2 + usize::from(persistent));
                host.crash_after(crash_after, effect_happens);
                let finished = clean_up(&mut host, &mut state).is_ok();
                host.repair();
                let mut state = host.saved();
                clean_up(&mut host, &mut state).expect("clean up");
                assert_eq!(host.routes(), before, "crash after {crash_after} steps");
                assert_eq!(host.interfaces(), ["eth0", "wlan0"]);
                assert_eq!(host.saved(), State::default());
                if finished {
                    break;
                }
                crash_after += 1;
            }
            assert!(crash_after > 20, "only {crash_after} steps were tested");
        }
    }

    #[test]
    fn traffic_is_blocked_while_the_interface_is_missing() {
        let policy = full_policy();
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        let (device, _follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        let interface = interface_name(&policy.session_id);
        let destinations = |host: &FakeHost| {
            [
                "9.9.9.9",
                "2620:fe::fe",
                RELAY,
                "192.0.2.1",
                "192.168.1.9",
                "2001:db8::1",
            ]
            .map(|destination| host.device_for(destination))
        };
        let eth0 = Some("eth0".to_owned());
        let tunnel = Some(interface);
        let exempt = [eth0.clone(), eth0.clone(), eth0.clone(), eth0];
        let [relay, excluded, connected, excluded_ipv6] = exempt;
        assert_eq!(
            destinations(&host),
            [
                tunnel.clone(),
                tunnel,
                relay.clone(),
                excluded.clone(),
                connected.clone(),
                excluded_ipv6.clone()
            ]
        );
        drop(device);
        assert_eq!(
            destinations(&host),
            [None, None, relay, excluded, connected, excluded_ipv6]
        );
    }

    #[test]
    fn exempt_routes_follow_the_host_to_another_network() {
        let policy = full_policy();
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        let (device, follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        let steady = state.clone();
        follower
            .follow(&mut host, &mut state, false)
            .expect("no change");
        assert_eq!(state, steady);

        // The cable is unplugged. Nothing exempt may enter the tunnel, least of all the packets of
        // the tunnel itself.
        host.remove_interface("eth0");
        for destination in [RELAY, "192.0.2.1", "192.168.1.9", "2001:db8::1"] {
            assert_eq!(host.device_for(destination), None, "{destination}");
        }
        for _ in 0..2 {
            follower
                .follow(&mut host, &mut state, false)
                .expect("offline");
            assert_eq!(host.device_for(RELAY), None);
        }

        host.add_route(FakeRoute::default_via("10.0.0.1", "wlan0", 600));
        for _ in 0..2 {
            follower
                .follow(&mut host, &mut state, false)
                .expect("online");
            for destination in [RELAY, "192.0.2.1", "192.168.1.9"] {
                let device = host.device_for(destination);
                assert_eq!(device.as_deref(), Some("wlan0"), "{destination}");
            }
            assert_eq!(host.device_for("2001:db8::1"), None, "no IPv6 here");
        }

        // The same interface joins a network with another router.
        host.remove_route(&FakeRoute::default_via("10.0.0.1", "wlan0", 600));
        host.add_route(FakeRoute::default_via("10.9.0.1", "wlan0", 600));
        follower
            .follow(&mut host, &mut state, false)
            .expect("roaming");
        assert_eq!(host.gateway_for(RELAY).as_deref(), Some("10.9.0.1"));
        assert_eq!(host.saved(), state);

        let after: Vec<_> = host.foreign_routes();
        drop(device);
        clean_up(&mut host, &mut state).expect("clean up");
        assert_eq!(host.routes(), after, "only the routes of the host are left");
    }

    #[test]
    fn a_working_circuit_keeps_its_path_and_gets_a_lost_one_back() {
        let policy = full_policy();
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        let (_device, follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        host.add_route(FakeRoute::default_via("10.0.0.1", "wlan0", 1));
        let before = host.routes();
        follower
            .follow(&mut host, &mut state, true)
            .expect("follow");
        assert_eq!(host.routes(), before);

        let exempt: Vec<_> = before
            .into_iter()
            .filter(|route| route.is_marked() && !route.is_block())
            .collect();
        assert!(exempt.len() > 1);
        for route in &exempt {
            host.remove_route(route);
        }
        assert_eq!(host.device_for(RELAY), None);
        follower
            .follow(&mut host, &mut state, true)
            .expect("follow");
        assert_eq!(host.device_for(RELAY).as_deref(), Some("wlan0"));
        assert_eq!(host.saved(), state);
    }

    #[test]
    fn removed_block_and_tunnel_routes_are_added_again() {
        let policy = full_policy();
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        let (device, follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        let complete = host.routes();
        let tunnel = device.name().to_owned();
        let own: Vec<_> = complete
            .iter()
            .filter(|route| route.is_block() || route.uses(&tunnel))
            .cloned()
            .collect();
        assert!(own.len() > 8);
        let sorted = |mut routes: Vec<FakeRoute>| {
            routes.sort_by_key(ToString::to_string);
            routes
        };
        // One route after the other, then all of them.
        for lost in own.chunks(1).chain([own.as_slice()]) {
            for route in lost {
                host.remove_route(route);
            }
            follower.restore(&mut host, &state).expect("restore");
            assert_eq!(sorted(host.routes()), sorted(complete.clone()), "{lost:?}");
        }
        let commands = host.log().len();
        follower.restore(&mut host, &state).expect("nothing to do");
        let log = host.log();
        assert!(
            log[commands..]
                .iter()
                .all(|entry| entry.contains(" route show exact "))
        );

        // Somebody else took the place of a block route.
        let block = own.iter().find(|route| route.is_block()).expect("block");
        host.remove_route(block);
        host.add_route(block.owned_by_the_host());
        assert!(follower.restore(&mut host, &state).is_err());
        // The interface is gone although the session needs it.
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        let (device, follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        host.remove_interface(device.name());
        assert!(follower.restore(&mut host, &state).is_err());
    }

    /// A server with several addresses, of which the relay or the provider accepts only one.
    #[test]
    fn the_route_to_the_relay_keeps_the_source_address_of_the_host() {
        let policy = policy();
        let mut host = FakeHost::with_ipv4_only();
        let default = FakeRoute::default_via("192.168.1.1", "eth0", 100);
        host.remove_route(&default);
        host.add_route(default.with_source("203.0.113.5"));
        let mut state = starting(&policy);
        let (_device, follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        let to_the_relay = |host: &FakeHost| {
            let is_exempt = |route: &&FakeRoute| route.is_marked() && !route.is_block();
            host.routes()
                .iter()
                .filter(is_exempt)
                .cloned()
                .collect::<Vec<_>>()
        };
        let installed = to_the_relay(&host);
        assert!(!installed.is_empty());
        for route in &installed {
            assert!(route.to_string().contains("src 203.0.113.5"), "{route}");
        }
        follower
            .follow(&mut host, &mut state, false)
            .expect("no change");
        assert_eq!(to_the_relay(&host), installed);
    }

    /// A rented server whose router is outside the network of its interface.
    #[test]
    fn a_host_with_an_onlink_router_gets_a_tunnel() {
        let policy = policy();
        for router in ["172.31.1.1", "fe80::1"] {
            let mut host = FakeHost::with_ipv4_only();
            host.remove_route(&FakeRoute::default_via("192.168.1.1", "eth0", 100));
            host.add_route(FakeRoute::onlink_default_via(router, "eth0", 100));
            let before = host.routes();
            let mut state = starting(&policy);
            let (device, follower) =
                prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
            assert_eq!(host.gateway_for(RELAY).as_deref(), Some(router));
            let steady = host.routes();
            follower
                .follow(&mut host, &mut state, false)
                .expect("no change");
            assert_eq!(host.routes(), steady);
            assert_eq!(host.saved(), state);
            drop(device);
            clean_up(&mut host, &mut state).expect("clean up");
            assert_eq!(host.routes(), before);
        }
    }

    #[test]
    fn a_crash_while_following_the_host_can_be_undone() {
        let policy = full_policy();
        for effect_happens in [false, true] {
            let mut crash_after = 0;
            loop {
                let mut host = FakeHost::with_ipv4_and_ipv6();
                let mut state = starting(&policy);
                let (device, follower) =
                    prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(()))
                        .expect("network");
                host.add_route(FakeRoute::default_via("10.0.0.1", "wlan0", 1));
                let before = host.foreign_routes();
                host.crash_after(crash_after, effect_happens);
                let finished = follower.follow(&mut host, &mut state, false).is_ok();
                drop(device);
                host.repair();
                let mut state = host.saved();
                clean_up(&mut host, &mut state).expect("clean up");
                assert_eq!(host.routes(), before, "crash after {crash_after} steps");
                if finished {
                    break;
                }
                crash_after += 1;
            }
            assert!(crash_after > 8, "only {crash_after} steps were tested");
        }
    }

    /// What `wg-quick` sets up. Its own packets would enter the routes of a full tunnel.
    #[test]
    fn a_full_tunnel_is_refused_inside_another_one() {
        for policy in [policy(), full_policy()] {
            let mut host = FakeHost::with_ipv4_and_ipv6();
            host.add_interface("wg0");
            host.set_policy_path(&format!("{RELAY} dev wg0 table 51820 src 10.8.0.2 uid 0"));
            let before = host.routes();
            let mut state = starting(&policy);
            let error = prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(()))
                .expect_err("no traffic could arrive");
            assert!(error.to_string().contains("another VPN"), "{error}");
            assert_eq!(host.routes(), before);
            assert_eq!(state.network, None);
        }
    }

    /// Another VPN sends everything through itself with a policy routing rule.
    #[test]
    fn the_relay_of_a_partial_tunnel_stays_in_an_outer_tunnel() {
        let mut policy = policy();
        policy.pushed_routes = vec!["93.184.216.0/24".parse().expect("network")];
        sign(&mut policy);
        let mut host = FakeHost::with_ipv4_and_ipv6();
        host.add_interface("wg0");
        host.set_policy_path(&format!("{RELAY} dev wg0 table 51820 src 10.8.0.2 uid 0"));
        let mut state = starting(&policy);
        let (_device, follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        assert_eq!(host.device_for(RELAY).as_deref(), Some("wg0"));
        follower
            .follow(&mut host, &mut state, false)
            .expect("follow");
        assert_eq!(host.device_for(RELAY).as_deref(), Some("wg0"));
        // Without the outer tunnel the relay would see the address of this host.
        host.remove_interface("wg0");
        follower
            .follow(&mut host, &mut state, false)
            .expect("follow");
        assert_eq!(host.device_for(RELAY), None);
    }

    #[test]
    fn a_host_without_ipv6_gets_no_ipv6_commands() {
        let mut host = FakeHost::with_ipv4_only();
        let policy = full_policy();
        let mut state = starting(&policy);
        drop(prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network"));
        assert!(
            host.log().iter().all(|command| !command.contains("-6")),
            "{:?}",
            host.log()
        );

        let mut ipv6_only = policy;
        ipv6_only.pushed_routes.remove(0);
        let mut host = FakeHost::with_ipv4_only();
        let mut state = starting(&ipv6_only);
        assert!(prepare(&mut host, &mut state, &ipv6_only, relay(), &mut || Ok(())).is_err());
        assert_eq!(state.network, None);
    }

    #[test]
    fn nothing_changes_on_a_host_that_is_not_ready() {
        let policy = policy();
        type Change = fn(&mut FakeHost);
        let changes: [(&str, Change); 3] = [
            ("no path", |host| host.remove_interface("eth0")),
            ("route of an earlier session", |host| {
                host.add_route(FakeRoute::marked_block("0.0.0.0/1", 2));
            }),
            ("better route of the host", |host| {
                host.add_route(FakeRoute::via("128.0.0.0/1", "192.168.1.9", "eth0", 0));
            }),
        ];
        for (reason, change) in changes {
            let mut host = FakeHost::with_ipv4_and_ipv6();
            change(&mut host);
            let before = host.routes();
            let mut state = starting(&policy);
            let result = prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(()));
            assert!(result.is_err(), "{reason}");
            assert_eq!(state.network, None, "{reason}");
            assert_eq!(host.routes(), before, "{reason}");
        }
    }

    #[test]
    fn a_route_that_somebody_changed_is_reported_and_the_others_are_removed() {
        let policy = policy();
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        let (device, _follower) =
            prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network");
        host.remove_route(&FakeRoute::marked_block("0.0.0.0/1", 2));
        host.add_route(FakeRoute::marked_block("0.0.0.0/1", 9));

        drop(device);
        assert!(clean_up(&mut host, &mut state).is_err());
        assert_eq!(host.saved(), state);
        assert!(state.message.contains("0.0.0.0/1"), "{}", state.message);
        let marked: Vec<_> = host
            .routes()
            .into_iter()
            .filter(FakeRoute::is_marked)
            .collect();
        assert_eq!(marked, [FakeRoute::marked_block("0.0.0.0/1", 9)]);

        host.remove_route(&marked[0]);
        clean_up(&mut host, &mut state).expect("repair");
        assert_eq!(host.saved(), State::default());
    }

    #[test]
    fn uncertain_command_custody_stops_the_clean_up() {
        let policy = policy();
        let mut host = FakeHost::with_ipv4_and_ipv6();
        let mut state = starting(&policy);
        drop(prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(())).expect("network"));
        let commands = host.log().len();
        host.lose_custody();
        assert!(matches!(
            clean_up(&mut host, &mut state),
            Err(ControllerError::CommandCustody(_))
        ));
        let log = host.log();
        let run: Vec<_> = log[commands..]
            .iter()
            .filter(|entry| entry.starts_with("ip "))
            .collect();
        assert_eq!(run.len(), 1, "{run:?}");
        assert_eq!(state.phase, Phase::RepairRequired);
    }

    /// The kernel and the installed `ip` instead of the simulated host.
    #[cfg(target_os = "linux")]
    mod kernel {
        use std::os::fd::OwnedFd;

        use super::*;
        use crate::controller::{
            command::{self, COMMAND_TESTS},
            store::Store,
            system_host::SystemHost,
            test_dir::TestDir,
        };

        /// The host of the shipped program without its resolver, which does not see the interfaces
        /// of a private network namespace.
        struct KernelHost(SystemHost);

        impl Host for KernelHost {
            type Device = OwnedFd;

            fn save(&mut self, state: &State) -> Result<(), ControllerError> {
                self.0.save(state)
            }

            fn run(
                &mut self,
                program: &str,
                arguments: &[String],
            ) -> Result<String, ControllerError> {
                if program == RESOLVECTL {
                    return Ok(String::new());
                }
                self.0.run(program, arguments)
            }

            fn now_ms(&self) -> Result<u64, ControllerError> {
                self.0.now_ms()
            }

            fn has_ipv6(&mut self) -> bool {
                self.0.has_ipv6()
            }

            fn create_interface(&mut self, name: &str) -> Result<OwnedFd, ControllerError> {
                self.0.create_interface(name)
            }

            fn end_persistence(&mut self, device: &OwnedFd) -> Result<(), ControllerError> {
                self.0.end_persistence(device)
            }

            fn interface_is_gone(&mut self, name: &str) -> Result<bool, ControllerError> {
                self.0.interface_is_gone(name)
            }
        }

        fn ip(arguments: &str) -> Result<String, ControllerError> {
            let arguments: Vec<_> = arguments.split(' ').map(ToOwned::to_owned).collect();
            command::run(IP, &arguments)
        }

        fn change(arguments: &str) {
            ip(arguments).expect(arguments);
        }

        /// All routes of the host. The kernel reports the carrier of a link some time later.
        fn routes() -> String {
            ["-4 route show", "-6 route show"]
                .map(|listing| ip(listing).expect(listing).replace(" linkdown", ""))
                .concat()
        }

        /// Interface to which the kernel sends packets for this address, unless it refuses them.
        fn device_for(address: &str) -> Option<String> {
            let path = path_args(address.parse().expect("address")).join(" ");
            let answer = ip(&path).ok()?;
            let mut words = answer.split_whitespace();
            words.find(|word| *word == "dev")?;
            words.next().map(ToOwned::to_owned)
        }

        // TODO: run as root in a network namespace of its own, with `/sys` mounted there again:
        // `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored kernel`.
        #[test]
        #[ignore = "changes the network; needs root in a private network namespace"]
        fn the_kernel_carries_out_every_step_of_a_session() {
            let _alone = COMMAND_TESTS.lock();
            assert_eq!(routes(), "", "this namespace belongs to somebody else");
            let dir = TestDir::new();
            let mut host = KernelHost(SystemHost {
                store: Store::at(&dir.path().join("controller")),
            });
            for step in [
                "link add eth0 type dummy",
                "link set dev eth0 addrgenmode none",
                "link set dev eth0 up",
                "-4 address add 192.168.1.5/24 dev eth0",
                "-6 address add 2001:470:1::5/64 dev eth0 nodad",
                "-6 route add default via fe80::1 dev eth0 metric 1024",
            ] {
                change(step);
            }
            let policy = full_policy();
            let interface = interface_name(&policy.session_id);
            let outside = [RELAY, "192.0.2.1", "192.168.1.9", "2001:db8::1"];
            let inside = ["9.9.9.9", "2620:fe::fe"];
            let assert_paths = |tunnel: Option<&str>, moment: &str| {
                for address in outside {
                    let device = device_for(address);
                    assert_eq!(device.as_deref(), Some("eth0"), "{address} {moment}");
                }
                for address in inside {
                    assert_eq!(device_for(address).as_deref(), tunnel, "{address} {moment}");
                }
            };
            for router in [
                "via 192.168.1.1 dev eth0 metric 100",
                "via 172.31.1.1 dev eth0 metric 100 onlink",
                "via inet6 fe80::1 dev eth0 metric 100",
            ] {
                change(&format!("-4 route add default {router}"));
                let before = routes();
                assert_paths(Some("eth0"), "before");
                let mut state = starting(&policy);
                let (device, follower) =
                    prepare(&mut host, &mut state, &policy, relay(), &mut || Ok(()))
                        .expect("network");
                let complete = routes();
                assert_paths(Some(interface.as_str()), "in the session");
                follower.restore(&mut host, &state).expect("complete");
                follower
                    .follow(&mut host, &mut state, false)
                    .expect("no change");
                assert_eq!(routes(), complete);

                // Other software removes what it does not know.
                change("-4 route flush proto 222");
                change("-6 route flush proto 222");
                follower.restore(&mut host, &state).expect("restore");
                follower
                    .follow(&mut host, &mut state, false)
                    .expect("follow");
                assert_eq!(routes(), complete);

                // The host joins a network with another router.
                change(&format!("-4 route del default {router}"));
                change("-4 route add default via 192.168.1.9 dev eth0 metric 100");
                follower
                    .follow(&mut host, &mut state, false)
                    .expect("roaming");
                let route = ip(&format!("-4 route show exact {RELAY}/32")).expect("route");
                assert!(route.contains("via 192.168.1.9 dev eth0"), "{route}");
                assert_paths(Some(interface.as_str()), "in another network");
                change("-4 route del default via 192.168.1.9 dev eth0 metric 100");
                change(&format!("-4 route add default {router}"));

                // The supervisor dies. Nothing may take another path than before.
                drop(device);
                assert_paths(None, "without the interface");
                let mut state = host.0.store.load().expect("saved state");
                clean_up(&mut host, &mut state).expect("clean up");
                assert_eq!(routes(), before);
                assert_eq!(state, State::default());
                change(&format!("-4 route del default {router}"));
            }
        }
    }
}
