//! Host network state the daemon changes, and how it is undone.
//!
//! The daemon owns a fixed set of firewall chains per address family, named
//! after the interface prefix. They deny every tunnel interface from before it
//! exists, and each session adds only its own allow rules. A killed daemon
//! leaves chains behind; the next start removes them by name. The original
//! forwarding settings are recorded on disk before they change, so they survive
//! a crash as well.
//!
//! The kernel keeps the connections of a client after its interface is gone, and
//! a later client can receive the same address. Every session therefore deletes
//! the connections of its address before it adds its first allow rule. An
//! address whose connections cannot be deleted stays unusable, also after a
//! crash. The end of a session deletes them once more to free the entries.
use crate::{
    address::{IpFamily, ParsedCidr, validate_linux_interface_name},
    command::HostCommands,
    error::BackendError,
    replay::{HOST_FORWARDING_FILE, sync_replay_directory},
    session::{SessionRuntimeConfig, TunnelHost},
    tun::TunDevice,
};
use norito::{
    DecodeLimits,
    codec::{Decode, Encode},
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write as _},
    net::IpAddr,
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    sync::Mutex,
};

const IP: &str = "ip";
const SYSCTL: &str = "sysctl";
const CONNTRACK: &str = "conntrack";
/// Whether the host follows ICMP redirects. The kernel sets this to the opposite of the forwarding
/// setting whenever that changes, so a host that refused them would accept them after a stop.
const IPV4_REDIRECTS: &str = "net.ipv4.conf.all.accept_redirects";
/// Connections of one client address that may be open at the same time.
///
/// The kernel cannot evict an established connection from its table, so without a limit one client
/// could lock out everybody else.
const MAX_CLIENT_CONNECTIONS: usize = 512;
/// Connections that one client address may open at once after a pause, and per second after that.
///
/// The limit of open connections does not count closed ones, but the kernel keeps each for two
/// minutes and does not free it early when the table is full. The deployment guide requires a
/// table that has room for the open and closed connections of all sessions.
const NEW_CONNECTION_BURST: usize = 512;
const NEW_CONNECTIONS_PER_SECOND: usize = 16;
/// Follows the number of deleted flows in the last message of `conntrack -D`.
const FLOWS_DELETED: &str = " flow entries have been deleted";
/// `conntrack -D` gives up when a listed flow ends before it is deleted.
const FLOW_DELETION_ATTEMPTS: usize = 5;
const FORWARDING_RECORD_MAX_BYTES: u64 = 1024;
const FORWARDING_RECORD_DECODE_LIMITS: DecodeLimits = DecodeLimits::new(8, 1024, 8, 4096, 4);
/// Copies of one jump rule removed at startup. A daemon run adds at most one.
const MAX_STALE_JUMPS: usize = 64;

/// Public interface of each address family the exit serves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitInterfaces {
    /// IPv4 egress, or `None` when IPv4 traffic is refused.
    pub ipv4: Option<String>,
    /// IPv6 egress, or `None` when IPv6 traffic is refused.
    pub ipv6: Option<String>,
}
impl ExitInterfaces {
    fn get(&self, family: IpFamily) -> Option<&str> {
        match family {
            IpFamily::V4 => self.ipv4.as_deref(),
            IpFamily::V6 => self.ipv6.as_deref(),
        }
    }
}

/// Forwarding settings found before the daemon changed them.
///
/// The boot identifier marks a record from before a reboot, which already reset
/// the kernel settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
struct ForwardingRecord {
    boot_id: String,
    ipv4: Option<String>,
    ipv6: Option<String>,
    /// Value of [`IPV4_REDIRECTS`], recorded together with `ipv4`.
    ipv4_redirects: Option<String>,
}
impl ForwardingRecord {
    fn slot(&mut self, family: IpFamily) -> &mut Option<String> {
        match family {
            IpFamily::V4 => &mut self.ipv4,
            IpFamily::V6 => &mut self.ipv6,
        }
    }
}

struct OwnedChain {
    table: &'static str,
    name: String,
    /// Built-in chain that jumps here.
    hook: Option<&'static str>,
}

/// One host command with the command that undoes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    program: &'static str,
    apply: Vec<String>,
    undo: Option<Vec<String>>,
}

/// Host changes made for one session.
#[derive(Debug)]
pub struct SessionAttachment {
    undo: Vec<(&'static str, Vec<String>)>,
}

/// The daemon's firewall chains and forwarding settings.
pub struct HostNetwork<C> {
    commands: C,
    interface_prefix: String,
    exits: ExitInterfaces,
    record_path: PathBuf,
    record: Mutex<ForwardingRecord>,
}
impl<C: HostCommands> HostNetwork<C> {
    /// Removes what a crashed run left behind, then installs the chains and
    /// enables forwarding for each served family.
    ///
    /// `private_directory` holds the forwarding record and must be exclusive to
    /// this daemon.
    ///
    /// # Errors
    ///
    /// Returns an error when a host command fails. Changes already made are
    /// undone first.
    pub fn install(
        commands: C,
        interface_prefix: &str,
        exits: ExitInterfaces,
        private_directory: &Path,
        boot_id: &str,
    ) -> Result<Self, BackendError> {
        let record_path = private_directory.join(HOST_FORWARDING_FILE);
        let recorded = read_forwarding_record(&record_path)?
            .filter(|record| record.boot_id == boot_id)
            .unwrap_or_default();
        let network = Self {
            commands,
            interface_prefix: interface_prefix.to_owned(),
            exits,
            record_path,
            record: Mutex::new(ForwardingRecord {
                boot_id: boot_id.to_owned(),
                ..recorded
            }),
        };
        match network.install_all() {
            Ok(()) => Ok(network),
            Err(error) => Err(combine(error, network.remove())),
        }
    }
    fn install_all(&self) -> Result<(), BackendError> {
        for family in IpFamily::ALL {
            self.remove_chains(family)?;
            for arguments in self.chain_setup(family) {
                self.commands.run(family.firewall_program(), &arguments)?;
            }
            match self.exits.get(family) {
                Some(egress) => {
                    // Every session needs this command, so its absence must stop the daemon.
                    self.run_step(CONNTRACK, &flow_deletion(family.unused_address()))?;
                    self.enable_forwarding(family, egress)?;
                }
                None => self.restore_forwarding(family)?,
            }
        }
        Ok(())
    }
    /// Restores the forwarding settings and removes every owned chain.
    ///
    /// # Errors
    ///
    /// Returns all failures. The forwarding record stays on disk until its
    /// settings are restored, so the next start can retry.
    pub fn remove(&self) -> Result<(), BackendError> {
        let mut failures = Vec::new();
        for family in IpFamily::ALL {
            for result in [self.restore_forwarding(family), self.remove_chains(family)] {
                if let Err(error) = result {
                    failures.push(error.to_string());
                }
            }
        }
        aggregate("VPN host network removal", &failures)
    }
    /// Describes what another program has changed since the start, if anything.
    ///
    /// A program that loads a complete firewall removes the chains without a word, and a new
    /// default route leaves them on the old interface. Clients then stay connected and reach
    /// nothing. `exits` is `None` while the host has no default route, which a short interruption
    /// of its link also causes.
    ///
    /// # Errors
    ///
    /// Returns an error when a command fails, which says nothing about the host.
    pub fn change(&self, exits: Option<&ExitInterfaces>) -> Result<Option<String>, BackendError> {
        if let Some(exits) = exits.filter(|exits| **exits != self.exits) {
            return Ok(Some(format!(
                "the public interfaces were {:?} and are {exits:?}",
                self.exits
            )));
        }
        for family in IpFamily::ALL {
            let program = family.firewall_program();
            let is_served = self.exits.get(family).is_some();
            for chain in self.owned_chains() {
                if chain.table == "nat" && !is_served {
                    continue;
                }
                // The check of a jump fails in another way when its target does not exist.
                let mut checks = vec![firewall(chain.table, "-L", &chain.name, &["-n"])];
                if let Some(hook) = chain.hook {
                    checks.push(firewall(chain.table, "-C", hook, &["-j", &chain.name]));
                }
                for check in checks {
                    if !rule_exists(self.commands.run(program, &check))? {
                        return Ok(Some(format!(
                            "{program} has lost {} or its use",
                            chain.name
                        )));
                    }
                }
            }
            let key = family.forwarding_key();
            if is_served && self.read_setting(key)? != "1" {
                return Ok(Some(format!("{key} is off")));
            }
        }
        Ok(None)
    }

    fn chain(&self, suffix: &str) -> String {
        format!("{}-{suffix}", self.interface_prefix)
    }
    fn owned_chains(&self) -> [OwnedChain; 5] {
        [
            ("filter", "in", Some("INPUT")),
            ("filter", "out", Some("OUTPUT")),
            ("filter", "fwd", Some("FORWARD")),
            ("filter", "sess", None),
            ("nat", "nat", Some("POSTROUTING")),
        ]
        .map(|(table, suffix, hook)| OwnedChain {
            table,
            name: self.chain(suffix),
            hook,
        })
    }
    /// Commands that create the owned chains. Hooks come last, so a chain is
    /// complete before traffic reaches it.
    fn chain_setup(&self, family: IpFamily) -> Vec<Vec<String>> {
        let any_tunnel = format!("{}+", self.interface_prefix);
        let forward = self.chain("fwd");
        let nat = self.exits.get(family).is_some();
        let chains = self
            .owned_chains()
            .into_iter()
            .filter(|chain| nat || chain.table != "nat")
            .collect::<Vec<_>>();
        let mut setup = Vec::new();
        for chain in &chains {
            setup.push(firewall(chain.table, "-N", &chain.name, &[]));
        }
        let mut deny = |chain: &str, rule: &[&str]| {
            setup.push(firewall(
                "filter",
                "-A",
                chain,
                &[rule, &["-j", "DROP"]].concat(),
            ));
        };
        deny(&self.chain("in"), &["-i", &any_tunnel]);
        deny(&self.chain("out"), &["-o", &any_tunnel]);
        // Protected destinations are refused before any session rule can match.
        for destination in family.protected_destination_cidrs() {
            deny(&forward, &["-i", &any_tunnel, "-d", destination]);
        }
        if nat {
            // Sessions append their allow rules, so this rule stays in front of them.
            let limit = MAX_CLIENT_CONNECTIONS.to_string();
            let one_address = family.max_prefix().to_string();
            let new = ["-i", &any_tunnel, "-m", "conntrack", "--ctstate", "NEW"];
            let above_limit = ["-m", "connlimit", "--connlimit-above", &limit];
            let per_client = ["--connlimit-mask", &one_address];
            deny(
                &self.chain("sess"),
                &[&new[..], &above_limit, &per_client].concat(),
            );
        }
        setup.push(firewall(
            "filter",
            "-A",
            &forward,
            &["-j", &self.chain("sess")],
        ));
        for direction in ["-i", "-o"] {
            setup.push(firewall(
                "filter",
                "-A",
                &forward,
                &[direction, &any_tunnel, "-j", "DROP"],
            ));
        }
        for chain in &chains {
            if let Some(hook) = chain.hook {
                setup.push(firewall(chain.table, "-I", hook, &["1", "-j", &chain.name]));
            }
        }
        setup
    }
    fn remove_chains(&self, family: IpFamily) -> Result<(), BackendError> {
        let program = family.firewall_program();
        let mut present = Vec::new();
        for chain in self.owned_chains() {
            let listed = self
                .commands
                .run(program, &firewall(chain.table, "-L", &chain.name, &["-n"]));
            match rule_exists(listed) {
                Ok(true) => present.push(chain),
                Ok(false) => {}
                // A family without an exit does not need NAT support in the kernel.
                Err(_) if chain.table == "nat" && self.exits.get(family).is_none() => {}
                Err(error) => return Err(error),
            }
        }
        for chain in &present {
            let Some(hook) = chain.hook else { continue };
            for _ in 0..MAX_STALE_JUMPS {
                let removed = self.commands.run(
                    program,
                    &firewall(chain.table, "-D", hook, &["-j", &chain.name]),
                );
                if !rule_exists(removed)? {
                    break;
                }
            }
        }
        for action in ["-F", "-X"] {
            for chain in &present {
                self.commands
                    .run(program, &firewall(chain.table, action, &chain.name, &[]))?;
            }
        }
        Ok(())
    }

    fn enable_forwarding(&self, family: IpFamily, egress: &str) -> Result<(), BackendError> {
        let key = family.forwarding_key();
        let current = self.read_setting(key)?;
        if current == "1" {
            return Ok(());
        }
        if family == IpFamily::V6 {
            self.check_router_advertisements(egress)?;
        }
        let redirects = match family {
            IpFamily::V4 => Some(self.read_setting(IPV4_REDIRECTS)?),
            IpFamily::V6 => None,
        };
        let mut record = self.lock_record()?;
        if record.slot(family).is_none() {
            *record.slot(family) = Some(current);
            if redirects.is_some() {
                record.ipv4_redirects = redirects;
            }
        }
        write_forwarding_record(&self.record_path, &record)?;
        self.commands
            .run(SYSCTL, &["-w".to_owned(), format!("{key}=1")])?;
        Ok(())
    }
    fn restore_forwarding(&self, family: IpFamily) -> Result<(), BackendError> {
        let mut record = self.lock_record()?;
        let Some(original) = record.slot(family).clone() else {
            return Ok(());
        };
        let mut settings = vec![format!("{}={original}", family.forwarding_key())];
        if family == IpFamily::V4
            && let Some(redirects) = &record.ipv4_redirects
        {
            settings.push(format!("{IPV4_REDIRECTS}={redirects}"));
        }
        for setting in settings {
            self.commands.run(SYSCTL, &["-w".to_owned(), setting])?;
        }
        *record.slot(family) = None;
        if family == IpFamily::V4 {
            record.ipv4_redirects = None;
        }
        write_forwarding_record(&self.record_path, &record)
    }
    /// Refuses a setup in which enabling forwarding would remove this host's own
    /// IPv6 default route: the kernel then ignores router advertisements unless
    /// `accept_ra` is 2.
    fn check_router_advertisements(&self, egress: &str) -> Result<(), BackendError> {
        // Slashes keep an interface name such as `eth0.100` in one component.
        let accept = self.read_setting(&format!("net/ipv6/conf/{egress}/accept_ra"))?;
        let routes = self.commands.run(
            IP,
            &["-6", "-o", "route", "show", "default", "dev", egress].map(str::to_owned),
        )?;
        if loses_advertised_route(&accept, &routes) {
            return Err(BackendError::InvalidConfig(format!(
                "IPv6 forwarding would make {egress} ignore the router advertisements that provide this host's default route; set net.ipv6.conf.{egress}.accept_ra=2, or start with --ipv6-forward=false"
            )));
        }
        Ok(())
    }
    fn read_setting(&self, key: &str) -> Result<String, BackendError> {
        let value = self
            .commands
            .run(SYSCTL, &["-n".to_owned(), key.to_owned()])?;
        Ok(value.trim().to_owned())
    }
    fn lock_record(&self) -> Result<std::sync::MutexGuard<'_, ForwardingRecord>, BackendError> {
        self.record
            .lock()
            .map_err(|_| BackendError::State("forwarding record mutex poisoned".to_owned()))
    }

    /// Commands that connect one session's interface, in order.
    fn session_steps(&self, session: &SessionRuntimeConfig) -> Vec<Step> {
        let interface = session.interface_name.as_str();
        let link = |rest: &[&str]| {
            [&["link", "set", "dev", interface], rest]
                .concat()
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        // Undoing runs backwards, so this ends the session. Closing the descriptor would remove the
        // interface too, but only with its last copy: a command that starts for another session
        // holds one until it runs, and a client that reconnects would find its name in use.
        let delete = ["link", "delete", "dev", interface].map(str::to_owned);
        // Without a link-local address the kernel has fewer packets of its own to
        // send into the tunnel. The firewall and packet filter drop the rest.
        let mut steps = vec![
            Step {
                program: IP,
                apply: link(&["addrgenmode", "none"]),
                undo: Some(delete.to_vec()),
            },
            Step {
                program: IP,
                apply: link(&["mtu", &session.mtu.to_string()]),
                undo: None,
            },
        ];
        // Addresses and routes disappear with the interface. `add` refuses to
        // take over existing host state, which `replace` would not. The kernel
        // would add the network of each address as a route of its own and then
        // refuse the same session route, so only the session routes are added.
        for address in &session.tunnel_addresses {
            steps.push(ip_add("address", address, interface, &["noprefixroute"]));
        }
        for family in IpFamily::ALL {
            let address = match family {
                IpFamily::V4 => IpAddr::V4(session.client_addresses.ipv4),
                IpFamily::V6 => IpAddr::V6(session.client_addresses.ipv6),
            };
            let client = host_cidr(address);
            if self.exits.get(family).is_some() {
                // Undoing runs backwards, so this comes before the allow rules when a session
                // starts and after their removal when it ends.
                steps.push(Step {
                    program: CONNTRACK,
                    apply: flow_deletion(address),
                    undo: Some(flow_deletion(address)),
                });
            }
            let mut rule = |table, chain: String, position: &[&str], rule: &[&str]| {
                let action = if position.is_empty() { "-A" } else { "-I" };
                steps.push(Step {
                    program: family.firewall_program(),
                    apply: firewall(table, action, &chain, &[position, rule].concat()),
                    undo: Some(firewall(table, "-D", &chain, rule)),
                });
            };
            // The host itself may answer the client, for example with ICMP errors.
            rule(
                "filter",
                self.chain("out"),
                &["1"],
                &["-o", interface, "-d", &client, "-j", "RETURN"],
            );
            let Some(egress) = self.exits.get(family) else {
                continue;
            };
            let sessions = self.chain("sess");
            let sent = ["-i", interface, "-o", egress, "-s", &client];
            // The kernel confirms a connection when it forwards the first packet. The rate below
            // must not slow down later packets, which stay `NEW` until the first answer.
            let known = ["-m", "conntrack", "--ctstatus", "CONFIRMED"];
            rule(
                "filter",
                sessions.clone(),
                &[],
                &[&sent[..], &known, &["-j", "ACCEPT"]].concat(),
            );
            let new = ["-m", "conntrack", "--ctstate", "NEW"];
            let rate = format!("{NEW_CONNECTIONS_PER_SECOND}/second");
            let burst = NEW_CONNECTION_BURST.to_string();
            let limit = ["-m", "limit", "--limit", &rate, "--limit-burst", &burst];
            rule(
                "filter",
                sessions.clone(),
                &[],
                &[&sent[..], &new, &limit, &["-j", "ACCEPT"]].concat(),
            );
            rule(
                "filter",
                sessions,
                &[],
                &[
                    &["-i", egress, "-o", interface, "-d", &client][..],
                    &["-m", "conntrack", "--ctstate", "ESTABLISHED,RELATED"],
                    &["-j", "ACCEPT"],
                ]
                .concat(),
            );
            // Client addresses are private, so an exit always translates them.
            rule(
                "nat",
                self.chain("nat"),
                &[],
                &["-s", &client, "-o", egress, "-j", "MASQUERADE"],
            );
        }
        steps.push(Step {
            program: IP,
            apply: link(&["up"]),
            undo: Some(link(&["down"])),
        });
        for route in &session.session_routes {
            steps.push(ip_add("route", route, interface, &[]));
        }
        steps
    }
    fn run_step(&self, program: &str, arguments: &[String]) -> Result<(), BackendError> {
        if program != CONNTRACK {
            return self.commands.run(program, arguments).map(drop);
        }
        let mut attempts = 0;
        loop {
            attempts += 1;
            // The command lists every flow it deletes, with the peers of the client.
            match self.commands.run_quietly(program, arguments) {
                Err(BackendError::CommandFailed {
                    exit_code: Some(1),
                    detail,
                    ..
                }) if no_flow_matched(&detail) => return Ok(()),
                Err(BackendError::CommandFailed {
                    exit_code: Some(1), ..
                }) if attempts < FLOW_DELETION_ATTEMPTS => {}
                result => return result,
            }
        }
    }
    fn attach_interface(
        &self,
        session: &SessionRuntimeConfig,
        may_continue: &dyn Fn() -> bool,
    ) -> Result<SessionAttachment, BackendError> {
        let mut attachment = SessionAttachment { undo: Vec::new() };
        for step in self.session_steps(session) {
            let applied = if may_continue() {
                self.run_step(step.program, &step.apply)
            } else {
                Err(BackendError::State(
                    "vpn backend shutdown was requested".to_owned(),
                ))
            };
            if let Err(error) = applied {
                return Err(combine(error, self.detach_interface(attachment)));
            }
            attachment
                .undo
                .extend(step.undo.map(|undo| (step.program, undo)));
        }
        Ok(attachment)
    }
    /// Undoes every change even when one of them fails.
    fn detach_interface(&self, attachment: SessionAttachment) -> Result<(), BackendError> {
        let mut failures = Vec::new();
        for (program, undo) in attachment.undo.iter().rev() {
            match self.run_step(program, undo) {
                Ok(()) => {}
                Err(error) if already_removed(program, &error) => {}
                Err(error) => failures.push(error.to_string()),
            }
        }
        aggregate("VPN network cleanup", &failures)
    }
}
impl<C: HostCommands + 'static> TunnelHost for HostNetwork<C> {
    type Device = TunDevice;
    type Attachment = SessionAttachment;

    fn attach(
        &self,
        session: &SessionRuntimeConfig,
        may_continue: &dyn Fn() -> bool,
    ) -> Result<(TunDevice, SessionAttachment), BackendError> {
        let device = TunDevice::create(&session.interface_name)?;
        let attachment = self.attach_interface(session, may_continue)?;
        Ok((device, attachment))
    }
    fn detach(&self, device: TunDevice, attachment: SessionAttachment) -> Result<(), BackendError> {
        // This deletes the interface with its addresses and routes. If that fails, the kernel still
        // does it when the descriptor is closed.
        let result = self.detach_interface(attachment);
        drop(device);
        result
    }
}

/// Finds the interface of the host's default route.
pub(crate) fn resolve_egress_interface(
    commands: &impl HostCommands,
    configured: Option<&str>,
    family: IpFamily,
) -> Result<String, BackendError> {
    if let Some(value) = configured {
        return validate_linux_interface_name(value, "egress interface");
    }
    let output = commands.run(
        IP,
        &[family.flag(), "-o", "route", "show", "default"].map(str::to_owned),
    )?;
    for line in output.lines() {
        if let Some(device) = parse_route_device(line)? {
            return Ok(device);
        }
    }
    Err(BackendError::InvalidConfig(format!(
        "this host has no {} default route; set --egress-interface, or stop serving {0} with --ip{}-forward=false",
        family.label(),
        family.label().trim_start_matches("IP"),
    )))
}
fn parse_route_device(line: &str) -> Result<Option<String>, BackendError> {
    let mut tokens = line.split_whitespace();
    while let Some(token) = tokens.next() {
        if token == "dev"
            && let Some(device) = tokens.next()
        {
            return validate_linux_interface_name(device, "discovered egress interface").map(Some);
        }
    }
    Ok(None)
}
fn loses_advertised_route(accept_ra: &str, default_routes: &str) -> bool {
    let tokens = default_routes.split_whitespace().collect::<Vec<_>>();
    accept_ra == "1" && tokens.windows(2).any(|pair| pair == ["proto", "ra"])
}
fn firewall(table: &str, action: &str, chain: &str, rest: &[&str]) -> Vec<String> {
    [&["-w", "-t", table, action, chain], rest]
        .concat()
        .into_iter()
        .map(str::to_owned)
        .collect()
}
/// `conntrack -D` also reports a failure when there was nothing to delete.
fn no_flow_matched(detail: &str) -> bool {
    detail
        .split_once(FLOWS_DELETED)
        .and_then(|(before, _)| before.split_whitespace().next_back())
        == Some("0")
}
/// Arguments that delete the connections opened from one address.
fn flow_deletion(source: IpAddr) -> Vec<String> {
    let family = match source {
        IpAddr::V4(_) => IpFamily::V4,
        IpAddr::V6(_) => IpFamily::V6,
    };
    [
        "-D",
        "-f",
        family.conntrack_name(),
        "-s",
        &source.to_string(),
    ]
    .map(str::to_owned)
    .to_vec()
}
fn ip_add(object: &str, cidr: &ParsedCidr, interface: &str, flags: &[&str]) -> Step {
    let address = cidr.render();
    let command = [
        cidr.family().flag(),
        object,
        "add",
        &address,
        "dev",
        interface,
    ];
    Step {
        program: IP,
        apply: [&command[..], flags]
            .concat()
            .into_iter()
            .map(str::to_owned)
            .collect(),
        undo: None,
    }
}
fn host_cidr(address: IpAddr) -> String {
    ParsedCidr {
        prefix: if address.is_ipv4() { 32 } else { 128 },
        address,
    }
    .render()
}
/// Interprets a firewall command whose exit status 1 means "no such rule or chain".
fn rule_exists(result: Result<String, BackendError>) -> Result<bool, BackendError> {
    match result {
        Ok(_) => Ok(true),
        Err(BackendError::CommandFailed {
            exit_code: Some(1), ..
        }) => Ok(false),
        Err(error) => Err(error),
    }
}
fn already_removed(program: &str, error: &BackendError) -> bool {
    let BackendError::CommandFailed {
        exit_code, detail, ..
    } = error
    else {
        return false;
    };
    match program {
        IP => detail.contains("Cannot find device") || detail.contains("does not exist"),
        CONNTRACK => false,
        _ => *exit_code == Some(1),
    }
}
fn combine(error: BackendError, cleanup: Result<(), BackendError>) -> BackendError {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => BackendError::State(format!("{error}; cleanup also failed: {cleanup}")),
    }
}
fn aggregate(operation: &str, failures: &[String]) -> Result<(), BackendError> {
    if failures.is_empty() {
        return Ok(());
    }
    Err(BackendError::State(format!(
        "{operation} encountered {} failure(s): {}",
        failures.len(),
        failures.join("; ")
    )))
}

fn read_forwarding_record(path: &Path) -> Result<Option<ForwardingRecord>, BackendError> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    io::Read::read_to_end(
        &mut io::Read::take(file, FORWARDING_RECORD_MAX_BYTES + 1),
        &mut bytes,
    )?;
    let record: ForwardingRecord =
        norito::codec::decode_exact_from_slice_with_limits(&bytes, FORWARDING_RECORD_DECODE_LIMITS)
            .map_err(|error| {
                BackendError::State(format!(
                    "forwarding record {} is damaged ({error}); check net.ipv4.ip_forward and net.ipv6.conf.all.forwarding, then remove it",
                    path.display()
                ))
            })?;
    // These values reach `sysctl -w`.
    for value in [&record.ipv4, &record.ipv6, &record.ipv4_redirects]
        .into_iter()
        .flatten()
    {
        if value.len() != 1 || !value.as_bytes()[0].is_ascii_digit() {
            return Err(BackendError::State(format!(
                "forwarding record {} holds an invalid setting",
                path.display()
            )));
        }
    }
    Ok(Some(record))
}
fn write_forwarding_record(path: &Path, record: &ForwardingRecord) -> Result<(), BackendError> {
    let directory = path
        .parent()
        .ok_or_else(|| BackendError::State("forwarding record has no directory".to_owned()))?;
    if record.ipv4.is_none() && record.ipv6.is_none() {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        return sync_replay_directory(directory);
    }
    // The directory is exclusive to this daemon, so one temporary name suffices.
    let temporary = path.with_extension("new");
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&record.encode())?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    sync_replay_directory(directory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestDirectory, bootstrap};
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::atomic::{AtomicUsize, Ordering},
    };

    /// The parts of a Linux host these commands change.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    struct HostState {
        settings: BTreeMap<String, String>,
        /// Rules by program, table and chain, in evaluation order.
        chains: BTreeMap<(String, String, String), Vec<String>>,
        interfaces: BTreeSet<String>,
        links_up: BTreeSet<String>,
        /// Open connections as client and remote address.
        flows: BTreeSet<(String, String)>,
        /// Connections that each client has opened since its rate limit was set. No time passes
        /// here, so the limit allows its burst and nothing more.
        opened: BTreeMap<String, usize>,
    }
    /// Addresses and routes, which the kernel removes together with their interface.
    #[derive(Default)]
    struct Network {
        /// Interface and address, and whether the kernel adds the network of the address as a route.
        addresses: Vec<(String, ParsedCidr, bool)>,
        /// Interface of each network, prefix length and metric.
        routes: BTreeMap<(IpAddr, u8, u32), String>,
    }
    impl Network {
        fn route(cidr: &ParsedCidr, metric: u32) -> (IpAddr, u8, u32) {
            let hosts = u32::from(cidr.family().max_prefix() - cidr.prefix);
            let network = match cidr.address {
                IpAddr::V4(ip) => {
                    IpAddr::V4((ip.to_bits() & u32::MAX.checked_shl(hosts).unwrap_or(0)).into())
                }
                IpAddr::V6(ip) => {
                    IpAddr::V6((ip.to_bits() & u128::MAX.checked_shl(hosts).unwrap_or(0)).into())
                }
            };
            (network, cidr.prefix, metric)
        }
        /// An interface that comes up receives the route of each address that did not refuse it.
        fn up(&mut self, name: &str) {
            for (owner, cidr, connected) in &self.addresses {
                if owner == name && *connected {
                    let metric = if cidr.address.is_ipv4() { 0 } else { 256 };
                    self.routes
                        .entry(Self::route(cidr, metric))
                        .or_insert_with(|| name.to_owned());
                }
            }
        }
        fn remove_routes(&mut self, name: &str) {
            self.routes.retain(|_, owner| owner != name);
        }
    }
    /// Interprets the commands against [`HostState`] and can fail one of them.
    #[derive(Default)]
    struct FakeHost {
        state: Mutex<HostState>,
        network: Mutex<Network>,
        log: Mutex<Vec<String>>,
        fail_at: Option<usize>,
        /// Client and remote address of packets that arrive between any two commands.
        busy: Mutex<Vec<(String, String)>>,
        /// Number of coming flow deletions that fail, and the message of each.
        failing_deletions: AtomicUsize,
        deletion_failure: &'static str,
    }
    impl FakeHost {
        /// The kernel removes the interfaces of a process that dies, and leaves the rest.
        fn crash(&self) {
            let mut state = self.state.lock().expect("state");
            state.interfaces.clear();
            state.links_up.clear();
        }
        /// A host with forwarding off and one firewall rule of its own.
        fn new() -> Self {
            let mut state = HostState::default();
            for family in IpFamily::ALL {
                state
                    .settings
                    .insert(family.forwarding_key().to_owned(), "0".to_owned());
                for (table, chain) in [
                    ("filter", "INPUT"),
                    ("filter", "OUTPUT"),
                    ("filter", "FORWARD"),
                    ("nat", "POSTROUTING"),
                ] {
                    state.chains.insert(
                        (
                            family.firewall_program().to_owned(),
                            table.to_owned(),
                            chain.to_owned(),
                        ),
                        vec!["-i lan0 -j ACCEPT".to_owned()],
                    );
                }
            }
            for refused in ["net/ipv6/conf/wan0/accept_ra", IPV4_REDIRECTS] {
                state.settings.insert(refused.to_owned(), "0".to_owned());
            }
            Self {
                state: Mutex::new(state),
                deletion_failure: "such conntrack doesn't exist",
                ..Self::default()
            }
        }
        fn state(&self) -> HostState {
            self.state.lock().expect("state").clone()
        }
        fn routes(&self) -> BTreeMap<(IpAddr, u8, u32), String> {
            self.network.lock().expect("network").routes.clone()
        }
        /// Forwards one packet from the client and tracks its connection, if a rule allows it.
        fn send(&self, client: &str, remote: &str) -> bool {
            let mut state = self.state.lock().expect("state");
            let forwarded = state
                .links_up
                .iter()
                .any(|tunnel| forwards(&state, tunnel, "wan0", client, remote));
            if forwarded && state.flows.insert((client.to_owned(), remote.to_owned())) {
                *state.opened.entry(client.to_owned()).or_default() += 1;
            }
            forwarded
        }
        /// The limit of open connections does not count a closed one any more.
        fn close(&self, client: &str, remote: &str) {
            let flow = (client.to_owned(), remote.to_owned());
            assert!(self.state.lock().expect("state").flows.remove(&flow));
        }
        /// Whether a packet from the Internet reaches the interface of the session.
        fn delivers(&self, remote: &str, client: &str) -> bool {
            let state = self.state();
            forwards(&state, "wan0", &session().interface_name, remote, client)
        }
        fn setting(&self, family: IpFamily) -> String {
            self.state().settings[family.forwarding_key()].clone()
        }
    }
    fn refused(exit_code: i32) -> BackendError {
        BackendError::CommandFailed {
            program: "fixture".to_owned(),
            arguments: String::new(),
            status: String::new(),
            exit_code: Some(exit_code),
            detail: "fixture failure".to_owned(),
        }
    }
    fn rtnetlink_failure(detail: &str) -> BackendError {
        BackendError::CommandFailed {
            program: IP.to_owned(),
            arguments: String::new(),
            status: String::new(),
            exit_code: Some(2),
            detail: format!("RTNETLINK answers: {detail}"),
        }
    }
    fn conntrack_failure(detail: &str) -> BackendError {
        BackendError::CommandFailed {
            program: CONNTRACK.to_owned(),
            arguments: String::new(),
            status: String::new(),
            exit_code: Some(1),
            detail: format!("conntrack v1.4.8 (conntrack-tools): {detail}."),
        }
    }
    impl HostCommands for &FakeHost {
        fn run(&self, program: &str, arguments: &[String]) -> Result<String, BackendError> {
            let result = self.execute(program, arguments);
            for (client, remote) in &*self.busy.lock().expect("busy") {
                self.send(client, remote);
            }
            result
        }
    }
    impl FakeHost {
        fn execute(&self, program: &str, arguments: &[String]) -> Result<String, BackendError> {
            let mut log = self.log.lock().expect("log");
            log.push(format!("{program} {}", arguments.join(" ")));
            if self.fail_at == Some(log.len()) {
                return Err(refused(4));
            }
            let mut state = self.state.lock().expect("state");
            let mut network = self.network.lock().expect("network");
            let words = arguments.iter().map(String::as_str).collect::<Vec<_>>();
            match (program, words.as_slice()) {
                (SYSCTL, ["-n", key]) => {
                    return Ok(format!(
                        "{}\n",
                        state.settings.get(*key).ok_or(refused(255))?
                    ));
                }
                (SYSCTL, ["-w", assignment]) => {
                    let (key, value) = assignment.split_once('=').expect("assignment");
                    let former = state.settings.insert(key.to_owned(), value.to_owned());
                    if key == IpFamily::V4.forwarding_key() && former.as_deref() != Some(value) {
                        let redirects = if value == "0" { "1" } else { "0" };
                        state
                            .settings
                            .insert(IPV4_REDIRECTS.to_owned(), redirects.to_owned());
                    }
                }
                // The first command for a tunnel, which has just been created.
                (IP, ["link", "set", "dev", name, "addrgenmode", "none"]) => {
                    state.interfaces.insert((*name).to_owned());
                    network.remove_routes(name);
                    network.addresses.retain(|(owner, ..)| owner != name);
                }
                (IP, ["link", "set", "dev", _, "mtu", _]) => {}
                (IP, ["link", "set", "dev", name, "up"]) => {
                    state.links_up.insert((*name).to_owned());
                    network.up(name);
                }
                (IP, ["link", "set", "dev", name, "down"]) => {
                    state.links_up.remove(*name);
                    network.remove_routes(name);
                }
                (IP, ["link", "delete", "dev", name]) => {
                    assert!(!state.links_up.contains(*name), "the link goes down first");
                    assert!(state.interfaces.remove(*name), "nobody else deletes it");
                    network.addresses.retain(|(owner, ..)| owner != name);
                }
                (IP, [_, "address", "add", cidr, "dev", name, flags @ ..]) => {
                    assert!(
                        !state.links_up.contains(*name),
                        "addresses precede the link"
                    );
                    let connected = match flags {
                        [] => true,
                        ["noprefixroute"] => false,
                        other => panic!("unexpected address flags {other:?}"),
                    };
                    let cidr = crate::address::parse_cidr(cidr).expect("address");
                    network
                        .addresses
                        .push(((*name).to_owned(), cidr, connected));
                }
                (IP, [_, "route", "add", cidr, "dev", name]) => {
                    if !state.links_up.contains(*name) {
                        return Err(rtnetlink_failure("Network is down"));
                    }
                    let cidr = crate::address::parse_cidr(cidr).expect("route");
                    let metric = if cidr.address.is_ipv4() { 0 } else { 1_024 };
                    let route = Network::route(&cidr, metric);
                    if network.routes.contains_key(&route) {
                        return Err(rtnetlink_failure("File exists"));
                    }
                    network.routes.insert(route, (*name).to_owned());
                }
                (IP, ["-6", "-o", "route", "show", "default", ..]) => {
                    return Ok("default via fe80::1 proto ra metric 1024\n".to_owned());
                }
                (CONNTRACK, ["-D", "-f", family, "-s", source]) => {
                    assert_eq!(*family == "ipv6", source.contains(':'));
                    let failures = &self.failing_deletions;
                    if failures.load(Ordering::Relaxed) > 0 {
                        failures.fetch_sub(1, Ordering::Relaxed);
                        return Err(conntrack_failure(self.deletion_failure));
                    }
                    let before = state.flows.len();
                    state.flows.retain(|(client, _)| client.as_str() != *source);
                    if state.flows.len() == before {
                        return Err(conntrack_failure("0 flow entries have been deleted"));
                    }
                }
                (_, ["-w", "-t", table, action, chain, rest @ ..]) => {
                    let key =
                        |chain: &str| (program.to_owned(), (*table).to_owned(), chain.to_owned());
                    let known = state.chains.contains_key(&key(chain));
                    if *action == "-N" {
                        assert!(!known, "chain {chain} was not removed first");
                        state.chains.insert(key(chain), Vec::new());
                        return Ok(String::new());
                    }
                    if !known {
                        return Err(refused(1));
                    }
                    if let Some(target) = rest.iter().position(|word| *word == "-j")
                        && rest[target + 1].starts_with("svpn")
                    {
                        assert!(state.chains.contains_key(&key(rest[target + 1])));
                    }
                    let referenced = state.chains.iter().any(|((user, name, _), rules)| {
                        user == program
                            && name == table
                            && rules
                                .iter()
                                .any(|rule| rule.ends_with(&format!("-j {chain}")))
                    });
                    let rules = state.chains.get_mut(&key(chain)).expect("known chain");
                    match *action {
                        "-L" => {}
                        "-C" => {
                            if !rules.contains(&rest.join(" ")) {
                                return Err(refused(1));
                            }
                        }
                        "-A" => rules.push(rest.join(" ")),
                        "-I" => {
                            assert_eq!(rest[0], "1");
                            rules.insert(0, rest[1..].join(" "));
                        }
                        "-D" => {
                            let rule = rest.join(" ");
                            let position = rules.iter().position(|known| *known == rule);
                            rules.remove(position.ok_or(refused(1))?);
                        }
                        "-F" => rules.clear(),
                        "-X" => {
                            assert!(rules.is_empty() && !referenced, "{chain} is in use");
                            state.chains.remove(&key(chain));
                        }
                        other => panic!("unexpected firewall action {other}"),
                    }
                    // The kernel keeps the count of a rate limit in its rule.
                    let HostState { chains, opened, .. } = &mut *state;
                    opened.retain(|client, _| {
                        let source = format!("-s {client}/");
                        chains
                            .values()
                            .flatten()
                            .any(|rule| rule.contains(&source) && rule.contains("--limit-burst"))
                    });
                }
                other => panic!("unexpected command {other:?}"),
            }
            Ok(String::new())
        }
    }
    fn exits() -> ExitInterfaces {
        ExitInterfaces {
            ipv4: Some("wan0".to_owned()),
            ipv6: Some("wan0".to_owned()),
        }
    }
    fn install<'a>(
        host: &'a FakeHost,
        directory: &TestDirectory,
        boot_id: &str,
    ) -> Result<HostNetwork<&'a FakeHost>, BackendError> {
        HostNetwork::install(host, "svpn", exits(), directory.path(), boot_id)
    }
    fn session() -> SessionRuntimeConfig {
        SessionRuntimeConfig::from_bootstrap("svpn", 1280, &bootstrap()).expect("session")
    }
    /// Verdict of the forwarding rules for a packet, which opens a connection unless it belongs to
    /// a tracked one.
    fn forwards(state: &HostState, input: &str, output: &str, source: &str, target: &str) -> bool {
        fn verdict(state: &HostState, chain: &str, packet: [&str; 4]) -> Option<bool> {
            let [_, _, source, target] = packet;
            let program = if source.contains(':') {
                "ip6tables"
            } else {
                "iptables"
            };
            let key = (program.to_owned(), "filter".to_owned(), chain.to_owned());
            // Connection tracking knows an open connection in both directions.
            let open = [(source, target), (target, source)]
                .iter()
                .any(|(client, remote)| {
                    state
                        .flows
                        .contains(&((*client).to_owned(), (*remote).to_owned()))
                });
            let connection = if open { "ESTABLISHED" } else { "NEW" };
            for rule in &state.chains[&key] {
                let words = rule.split(' ').collect::<Vec<_>>();
                let matches = words.windows(2).all(|pair| match pair[0] {
                    "-i" => interface_matches(pair[1], packet[0]),
                    "-o" => interface_matches(pair[1], packet[1]),
                    "-s" => cidr_matches(pair[1], packet[2]),
                    "-d" => cidr_matches(pair[1], packet[3]),
                    "--ctstate" => pair[1].contains(connection),
                    "--ctstatus" => {
                        assert_eq!(pair[1], "CONFIRMED");
                        open
                    }
                    "--limit-burst" => {
                        let opened = state.opened.get(source).copied().unwrap_or(0);
                        opened < pair[1].parse().expect("burst")
                    }
                    "--connlimit-above" => {
                        let open = state.flows.iter().filter(|(client, _)| client == source);
                        open.count() + 1 > pair[1].parse().expect("connection limit")
                    }
                    "--connlimit-mask" => {
                        assert_eq!(pair[1], if source.contains(':') { "128" } else { "32" });
                        true
                    }
                    _ => true,
                });
                if !matches {
                    continue;
                }
                match *words.last().expect("target") {
                    "ACCEPT" => return Some(true),
                    "DROP" => return Some(false),
                    "RETURN" => return None,
                    target => {
                        if let Some(result) = verdict(state, target, packet) {
                            return Some(result);
                        }
                    }
                }
            }
            None
        }
        verdict(state, "FORWARD", [input, output, source, target]).unwrap_or(true)
    }
    fn interface_matches(pattern: &str, name: &str) -> bool {
        match pattern.strip_suffix('+') {
            Some(prefix) => name.starts_with(prefix),
            None => pattern == name,
        }
    }
    fn cidr_matches(cidr: &str, address: &str) -> bool {
        crate::address::cidr_contains_ip(
            &crate::address::parse_cidr(cidr).expect("rule CIDR"),
            address.parse().expect("packet address"),
        )
    }

    #[test]
    fn sessions_reach_only_the_internet_and_only_with_their_own_address() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-policy");
        let network = install(&host, &directory, "boot").expect("install");
        let tunnel = session().interface_name;
        // Everything is denied before the session's own rules exist.
        assert!(!forwards(
            &host.state(),
            &tunnel,
            "wan0",
            "10.10.0.2",
            "1.1.1.1"
        ));

        let attachment = network
            .attach_interface(&session(), &|| true)
            .expect("attach");
        let state = host.state();
        assert!(forwards(&state, &tunnel, "wan0", "10.10.0.2", "1.1.1.1"));
        for (output, source, target) in [
            ("wan0", "10.10.0.3", "1.1.1.1"),
            ("lan0", "10.10.0.2", "1.1.1.1"),
            ("wan0", "10.10.0.2", "192.168.1.1"),
            ("wan0", "10.10.0.2", "169.254.169.254"),
            ("svpnother", "10.10.0.2", "1.1.1.1"),
        ] {
            assert!(
                !forwards(&state, &tunnel, output, source, target),
                "{source} to {target} through {output}"
            );
        }
        // The Internet may answer, but not open connections to the client.
        assert!(!forwards(&state, "wan0", &tunnel, "1.1.1.1", "10.10.0.2"));
        assert!(host.setting(IpFamily::V4) == "1" && host.setting(IpFamily::V6) == "1");
        for (program, client) in [
            ("iptables", "10.10.0.2/32"),
            ("ip6tables", "fd53:7261:6574::2/128"),
        ] {
            let key = (program.to_owned(), "nat".to_owned(), "svpn-nat".to_owned());
            assert_eq!(
                state.chains[&key],
                [format!("-s {client} -o wan0 -j MASQUERADE")]
            );
        }
        network.detach_interface(attachment).expect("detach");
        assert!(!forwards(
            &host.state(),
            &tunnel,
            "wan0",
            "10.10.0.2",
            "1.1.1.1"
        ));
    }
    /// Client and remote addresses of one connection for each family.
    const FLOWS: [(&str, &str); 2] = [
        ("10.10.0.2", "1.1.1.1"),
        ("fd53:7261:6574::2", "2606:4700:4700::1111"),
    ];
    #[test]
    fn a_later_client_of_an_address_receives_nothing_of_earlier_connections() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-flows");
        let network = install(&host, &directory, "boot").expect("install");
        let attach = |network: &HostNetwork<&FakeHost>| {
            network
                .attach_interface(&session(), &|| true)
                .expect("attach")
        };
        let attachment = attach(&network);
        // The client keeps sending until its interface is gone.
        *host.busy.lock().expect("busy") = FLOWS
            .map(|(client, remote)| (client.to_owned(), remote.to_owned()))
            .to_vec();
        for (client, remote) in FLOWS {
            assert!(host.send(client, remote));
            assert!(host.delivers(remote, client), "answers reach their client");
        }
        network.detach_interface(attachment).expect("detach");
        assert!(host.state().flows.is_empty(), "the entries are freed");
        host.busy.lock().expect("busy").clear();

        drop(attach(&network));
        for (client, remote) in FLOWS {
            assert!(!host.delivers(remote, client), "after an orderly end");
            assert!(host.send(client, remote));
        }
        // The daemon dies with connections open. The next one gives the address away again.
        host.crash();
        drop(network);
        let network = install(&host, &directory, "boot").expect("reinstall");
        drop(attach(&network));
        for (client, remote) in FLOWS {
            assert!(!host.delivers(remote, client), "after a crash");
        }
    }
    #[test]
    fn a_client_cannot_use_up_the_connection_table_of_the_host() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-connection-limit");
        let network = install(&host, &directory, "boot").expect("install");
        let attachment = network
            .attach_interface(&session(), &|| true)
            .expect("attach");
        for (client, _) in FLOWS {
            let remote = |index: usize| match client.contains(':') {
                true => format!("2606:4700:4700::{index:x}"),
                false => format!("1.1.{}.{}", index / 256, index % 256),
            };
            for index in 0..MAX_CLIENT_CONNECTIONS {
                assert!(host.send(client, &remote(index)), "{index}");
            }
            assert!(!host.send(client, &remote(MAX_CLIENT_CONNECTIONS)));
            assert!(host.send(client, &remote(0)), "open connections go on");
        }
        network.detach_interface(attachment).expect("detach");
        network
            .attach_interface(&session(), &|| true)
            .expect("attach again");
        for (client, remote) in FLOWS {
            assert!(host.send(client, remote), "the next session starts empty");
        }
    }
    #[test]
    fn closed_connections_of_one_client_leave_room_for_the_others() {
        /// Seconds for which Linux keeps a closed TCP connection by default.
        const KEPT_SECONDS: usize = 120;
        /// Size of the connection table that the deployment guide requires.
        const TABLE: usize = 1_048_576;
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-connection-rate");
        let network = install(&host, &directory, "boot").expect("install");
        let attach = || {
            network
                .attach_interface(&session(), &|| true)
                .expect("attach")
        };
        let attachment = attach();
        for (client, remote) in FLOWS {
            for index in 0..NEW_CONNECTION_BURST {
                assert!(host.send(client, remote), "{index}");
                assert!(host.send(client, remote), "later packets are not counted");
                host.close(client, remote);
            }
            assert!(!host.send(client, remote), "{client}");
        }
        network.detach_interface(attachment).expect("detach");
        drop(attach());
        for (client, remote) in FLOWS {
            assert!(host.send(client, remote), "the next session starts empty");
        }

        let guide = include_str!("../../soranet-relay/deploy/README.md");
        assert!(guide.contains("`net.netfilter.nf_conntrack_max` to at least 1,048,576"));
        assert!(guide.contains("`net.netfilter.nf_conntrack_buckets` to at least 262,144"));
        let closed = NEW_CONNECTION_BURST + NEW_CONNECTIONS_PER_SECOND * KEPT_SECONDS;
        let addresses = crate::daemon::MAX_CONCURRENT_SESSIONS_V1 * FLOWS.len();
        let all = addresses * (MAX_CLIENT_CONNECTIONS + closed);
        assert!(all <= TABLE / 4 * 3, "{all}");
    }
    #[test]
    fn an_address_stays_unusable_until_its_old_connections_are_deleted() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-flow-failure");
        let network = install(&host, &directory, "boot").expect("install");
        let [(client, remote), _] = FLOWS;
        let attachment = network
            .attach_interface(&session(), &|| true)
            .expect("attach");
        assert!(host.send(client, remote));

        host.failing_deletions.store(usize::MAX, Ordering::Relaxed);
        let error = network
            .detach_interface(attachment)
            .expect_err("a failed deletion is a failed cleanup");
        assert!(error.to_string().contains(CONNTRACK), "{error}");
        network
            .attach_interface(&session(), &|| true)
            .expect_err("the address still has connections of its last client");
        assert!(!host.delivers(remote, client));

        // A connection that ends meanwhile only makes the command fail once.
        host.failing_deletions
            .store(FLOW_DELETION_ATTEMPTS - 1, Ordering::Relaxed);
        network
            .attach_interface(&session(), &|| true)
            .expect("the address is usable again");
        assert!(host.state().flows.is_empty());
        assert!(!host.delivers(remote, client));
    }
    #[test]
    fn a_partial_deletion_is_repeated_and_never_taken_for_an_empty_one() {
        assert!(no_flow_matched(
            "conntrack v1.4.8 (conntrack-tools): 0 flow entries have been deleted."
        ));
        for detail in [
            "conntrack v1.4.8 (conntrack-tools): 10 flow entries have been deleted.",
            "120 flow entries have been deleted.",
            " flow entries have been deleted.",
            "Operation failed: such conntrack doesn't exist",
        ] {
            assert!(!no_flow_matched(detail), "{detail}");
        }
        let host = FakeHost {
            deletion_failure: "10 flow entries have been deleted",
            ..FakeHost::new()
        };
        let directory = TestDirectory::new("host-partial-deletion");
        let network = install(&host, &directory, "boot").expect("install");
        host.failing_deletions
            .store(FLOW_DELETION_ATTEMPTS, Ordering::Relaxed);
        network
            .attach_interface(&session(), &|| true)
            .expect_err("flows can remain after five partial deletions");
        assert_eq!(host.failing_deletions.load(Ordering::Relaxed), 0);
        network
            .attach_interface(&session(), &|| true)
            .expect("a complete deletion");
    }
    #[test]
    fn startup_requires_a_working_conntrack_command() {
        let host = FakeHost::new();
        let before = host.state();
        host.failing_deletions.store(usize::MAX, Ordering::Relaxed);
        let directory = TestDirectory::new("host-conntrack");
        let error = install(&host, &directory, "boot").err().expect("refused");
        assert!(error.to_string().contains(CONNTRACK), "{error}");
        assert_eq!(host.state(), before);
    }
    #[test]
    fn an_orderly_stop_restores_the_host() {
        let host = FakeHost::new();
        let before = host.state();
        let directory = TestDirectory::new("host-stop");
        let network = install(&host, &directory, "boot").expect("install");
        let attachment = network
            .attach_interface(&session(), &|| true)
            .expect("attach");
        network.detach_interface(attachment).expect("detach");
        network.remove().expect("remove");
        assert_eq!(host.state(), before);
        assert!(!directory.path().join(HOST_FORWARDING_FILE).exists());
    }
    #[test]
    fn the_end_of_a_session_deletes_its_interface_last() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-interface");
        let network = install(&host, &directory, "boot").expect("install");
        let attachment = network
            .attach_interface(&session(), &|| true)
            .expect("attach");
        assert_eq!(host.state().interfaces.len(), 1);
        network.detach_interface(attachment).expect("detach");
        assert!(host.state().interfaces.is_empty());
        // Until then, no other interface can take the name while rules for it remain.
        let log = host.log.lock().expect("log");
        assert_eq!(
            log.last().map(String::as_str),
            Some("ip link delete dev svpnaabbccddaab")
        );
    }
    /// Clients would stay connected and reach nothing.
    #[test]
    fn a_change_by_another_program_is_noticed() {
        type Change = fn(&mut HostState);
        let changes: [(&str, Change); 4] = [
            // Debian's default `nftables.conf` starts with `flush ruleset`.
            ("svpn-in", |state| {
                state
                    .chains
                    .retain(|(_, _, chain), _| !chain.starts_with("svpn"));
                state.chains.values_mut().for_each(Vec::clear);
            }),
            ("svpn-fwd", |state| {
                let forward = |rules: &mut Vec<String>| rules.retain(|rule| rule != "-j svpn-fwd");
                state.chains.values_mut().for_each(forward);
            }),
            ("svpn-nat", |state| {
                for ((_, table, _), rules) in &mut state.chains {
                    if table == "nat" {
                        rules.clear();
                    }
                }
            }),
            (IpFamily::V6.forwarding_key(), |state| {
                let key = IpFamily::V6.forwarding_key().to_owned();
                state.settings.insert(key, "0".to_owned());
            }),
        ];
        for (named, change) in changes {
            let (host, directory) = (FakeHost::new(), TestDirectory::new("changed-host"));
            let network = install(&host, &directory, "boot").expect("install");
            network
                .attach_interface(&session(), &|| true)
                .expect("attach");
            for exits in [None, Some(&exits())] {
                assert_eq!(network.change(exits).expect("check"), None);
            }
            let other = ExitInterfaces {
                ipv6: Some("wan1".to_owned()),
                ..exits()
            };
            let found = network.change(Some(&other)).expect("check");
            assert!(found.is_some_and(|found| found.contains("wan1")));

            change(&mut host.state.lock().expect("state"));
            let found = network.change(None).expect("check").expect("a change");
            assert!(found.contains(named), "{found}");
        }
        let failing = FakeHost {
            fail_at: Some(1),
            ..FakeHost::new()
        };
        let network = HostNetwork {
            commands: &failing,
            interface_prefix: "svpn".to_owned(),
            exits: exits(),
            record_path: PathBuf::new(),
            record: Mutex::default(),
        };
        assert!(
            network.change(None).is_err(),
            "a failed command is no change"
        );
    }
    #[test]
    fn a_restart_after_a_crash_still_restores_the_original_host() {
        let host = FakeHost::new();
        let before = host.state();
        let directory = TestDirectory::new("host-crash");
        let crashed = install(&host, &directory, "boot").expect("install");
        crashed
            .attach_interface(&session(), &|| true)
            .expect("attach");
        host.crash();
        drop(crashed);
        let restarted = install(&host, &directory, "boot").expect("reinstall");
        restarted.remove().expect("remove");
        assert_eq!(host.state(), before);
    }
    #[test]
    fn a_session_adds_only_its_own_routes_and_never_takes_one_of_the_host() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-routes");
        let network = install(&host, &directory, "boot").expect("install");
        let session = session();
        let attachment = network
            .attach_interface(&session, &|| true)
            .expect("attach");
        let own = |route: &ParsedCidr| {
            let metric = if route.address.is_ipv4() { 0 } else { 1_024 };
            (
                Network::route(route, metric),
                session.interface_name.clone(),
            )
        };
        let expected = session.session_routes.iter().map(own).collect();
        assert_eq!(host.routes(), expected);
        network.detach_interface(attachment).expect("detach");
        assert!(host.routes().is_empty());

        let taken = Network::route(&session.session_routes[0], 0);
        let routes = BTreeMap::from([(taken, "lan0".to_owned())]);
        host.network.lock().expect("network").routes = routes.clone();
        let error = network
            .attach_interface(&session, &|| true)
            .expect_err("the host already routes this network elsewhere");
        assert!(error.to_string().contains("File exists"), "{error}");
        assert_eq!(host.routes(), routes);
    }
    #[test]
    fn a_record_from_before_a_reboot_is_ignored() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-reboot");
        drop(install(&host, &directory, "boot-1").expect("install"));
        // After the reboot the administrator's configuration enables forwarding.
        let rebooted = FakeHost::new();
        for family in IpFamily::ALL {
            rebooted
                .state
                .lock()
                .expect("state")
                .settings
                .insert(family.forwarding_key().to_owned(), "1".to_owned());
        }
        let before = rebooted.state();
        install(&rebooted, &directory, "boot-2")
            .expect("install")
            .remove()
            .expect("remove");
        assert_eq!(rebooted.state(), before);
    }
    #[test]
    fn every_failed_command_leaves_the_host_unchanged() {
        let reference = FakeHost::new();
        let directory = TestDirectory::new("host-count");
        let network = install(&reference, &directory, "boot").expect("install");
        let installed = reference.log.lock().expect("log").len();
        network
            .attach_interface(&session(), &|| true)
            .expect("attach");
        let attached = reference.log.lock().expect("log").len();
        drop(network);
        for fail_at in 1..=attached {
            let host = FakeHost {
                fail_at: Some(fail_at),
                ..FakeHost::new()
            };
            let before = host.state();
            let directory = TestDirectory::new("host-fault");
            match install(&host, &directory, "boot") {
                // `install` has already undone what it changed.
                Err(_) => assert!(fail_at <= installed),
                Ok(network) => {
                    if fail_at > installed {
                        network
                            .attach_interface(&session(), &|| true)
                            .expect_err("injected session failure");
                    }
                    network.remove().expect("remove");
                }
            }
            assert_eq!(host.state(), before, "failure at command {fail_at}");
        }
    }
    #[test]
    fn cleanup_tries_every_step_and_reports_each_failure() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-cleanup");
        let network = install(&host, &directory, "boot").expect("install");
        let attachment = SessionAttachment {
            undo: vec![
                (
                    "iptables",
                    firewall("filter", "-D", "svpn-out", &["-j", "RETURN"]),
                ),
                (SYSCTL, vec!["-n".to_owned(), "missing.one".to_owned()]),
                (SYSCTL, vec!["-n".to_owned(), "missing.two".to_owned()]),
            ],
        };
        let start = host.log.lock().expect("log").len();
        let error = network
            .detach_interface(attachment)
            .expect_err("two failures");
        assert!(error.to_string().contains("2 failure(s)"), "{error}");
        assert_eq!(host.log.lock().expect("log").len(), start + 3);
    }
    #[test]
    fn session_setup_stops_when_the_daemon_stops() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-cancel");
        let network = install(&host, &directory, "boot").expect("install");
        let before = host.state();
        let steps = std::cell::Cell::new(0);
        let error = network
            .attach_interface(&session(), &|| steps.replace(steps.get() + 1) < 6)
            .expect_err("cancelled setup");
        assert!(error.to_string().contains("shutdown"));
        assert_eq!(host.state(), before);
    }
    #[test]
    fn interface_comes_up_only_behind_its_rules_and_without_kernel_addresses() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-order");
        let network = install(&host, &directory, "boot").expect("install");
        let steps = network.session_steps(&session());
        let position = |needle: &str| {
            steps
                .iter()
                .position(|step| step.apply.join(" ").contains(needle))
                .unwrap_or_else(|| panic!("missing step {needle}"))
        };
        let up = position("svpnaabbccddaab up");
        assert!(position("addrgenmode none") < up);
        assert!(position("svpn-out") < up && position("svpn-sess") < up);
        assert!(position("route add") > up);
        assert!(
            steps
                .iter()
                .all(|step| !step.apply.contains(&"replace".to_owned()))
        );
    }
    #[test]
    fn advertised_default_route_requires_accept_ra_two() {
        let host = FakeHost::new();
        host.state
            .lock()
            .expect("state")
            .settings
            .insert("net/ipv6/conf/wan0/accept_ra".to_owned(), "1".to_owned());
        let before = host.state();
        let directory = TestDirectory::new("host-ra");
        let error = install(&host, &directory, "boot").err().expect("refused");
        assert!(error.to_string().contains("accept_ra=2"), "{error}");
        assert_eq!(host.state(), before);

        assert!(!loses_advertised_route("2", "default via fe80::1 proto ra"));
        assert!(!loses_advertised_route(
            "1",
            "default via fe80::1 proto static"
        ));
    }
    #[test]
    fn damaged_forwarding_record_is_refused() {
        let host = FakeHost::new();
        let directory = TestDirectory::new("host-record");
        let path = directory.path().join(HOST_FORWARDING_FILE);
        fs::write(&path, b"\xFFnot a record").expect("damage record");
        assert!(install(&host, &directory, "boot").is_err());
        let hostile = Some("1 kernel.panic=1".to_owned());
        for (ipv4, ipv4_redirects) in [(hostile.clone(), None), (Some("0".to_owned()), hostile)] {
            let record = ForwardingRecord {
                boot_id: "boot".to_owned(),
                ipv4,
                ipv6: None,
                ipv4_redirects,
            };
            write_forwarding_record(&path, &record).expect("write record");
            assert!(install(&host, &directory, "boot").is_err());
        }
    }
    #[test]
    fn default_route_interface_is_found_or_the_remedy_is_named() {
        assert_eq!(
            parse_route_device("default via 192.0.2.1 dev eth0 proto dhcp metric 100")
                .expect("valid route")
                .as_deref(),
            Some("eth0")
        );
        assert!(parse_route_device("default dev -injected").is_err());
        struct NoRoute;
        impl HostCommands for NoRoute {
            fn run(&self, _: &str, _: &[String]) -> Result<String, BackendError> {
                Ok(String::new())
            }
        }
        let error = resolve_egress_interface(&NoRoute, None, IpFamily::V6).expect_err("no route");
        assert!(
            error.to_string().contains("--ipv6-forward=false"),
            "{error}"
        );
    }
    // TODO: Linux with CAP_NET_ADMIN and conntrack-tools; run
    // `sudo -E unshare --net cargo test -p sora-vpn-backend --lib a_late_answer -- --ignored`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "changes the network; needs CAP_NET_ADMIN in a private network namespace"]
    async fn a_late_answer_to_one_client_never_reaches_the_next_one() {
        use crate::{
            command::SystemCommands,
            test_support::{REAL_HOST, ipv4_packet, set_ipv4_checksum},
            tun::PacketDevice as _,
        };
        use std::{net::SocketAddrV4, time::Duration};

        fn datagram(source: SocketAddrV4, target: SocketAddrV4) -> Vec<u8> {
            let mut packet = ipv4_packet(*source.ip(), *target.ip());
            packet.truncate(20);
            for field in [source.port(), target.port(), 12, 0] {
                packet.extend_from_slice(&field.to_be_bytes());
            }
            packet.extend_from_slice(b"test");
            packet[2..4].copy_from_slice(&32_u16.to_be_bytes());
            set_ipv4_checksum(&mut packet);
            packet
        }
        async fn receive(device: &TunDevice, wait: Duration) -> Option<Vec<u8>> {
            let mut buffer = [0_u8; 2_048];
            tokio::time::timeout(wait, async {
                loop {
                    let length = device.recv(&mut buffer).await.expect("read packet");
                    if buffer[0] >> 4 == 4 && buffer[9] == 17 {
                        return buffer[..length].to_vec();
                    }
                }
            })
            .await
            .ok()
        }

        let _alone = REAL_HOST.lock().await;
        // The test plays the Internet on a second interface.
        let internet = TunDevice::create("wan0").expect("egress interface");
        for arguments in [
            "address add 203.0.113.1/24 dev wan0",
            "link set dev wan0 up",
            "route add default dev wan0",
        ] {
            let arguments = arguments.split(' ').map(str::to_owned).collect::<Vec<_>>();
            SystemCommands.run(IP, &arguments).expect("egress network");
        }
        let directory = TestDirectory::new("host-late-answer");
        let install = || {
            let exits = ExitInterfaces {
                ipv4: Some("wan0".to_owned()),
                ipv6: None,
            };
            HostNetwork::install(SystemCommands, "svpnt", exits, directory.path(), "boot")
                .expect("install")
        };
        let session =
            SessionRuntimeConfig::from_bootstrap("svpnt", 1280, &bootstrap()).expect("session");
        let client = |port| SocketAddrV4::new(session.client_addresses.ipv4, port);
        let remote = SocketAddrV4::new([1, 1, 1, 1].into(), 53);
        let soon = Duration::from_secs(5);
        let mut network = install();
        for crash in [false, true] {
            let (device, attachment) = network.attach(&session, &|| true).expect("attach");
            device
                .send(&datagram(client(5_000), remote))
                .await
                .expect("client packet");
            let translated = receive(&internet, soon)
                .await
                .expect("packet on the Internet");
            assert_eq!(translated[12..16], [203, 0, 113, 1]);
            let port = u16::from_be_bytes([translated[20], translated[21]]);
            let answer = datagram(remote, SocketAddrV4::new([203, 0, 113, 1].into(), port));
            internet.send(&answer).await.expect("answer");
            receive(&device, soon)
                .await
                .expect("the answer reaches its client");
            if crash {
                drop((device, attachment));
                network = install();
            } else {
                network.detach(device, attachment).expect("detach");
            }

            let (device, attachment) = network.attach(&session, &|| true).expect("attach again");
            internet.send(&answer).await.expect("late answer");
            let received = receive(&device, Duration::from_millis(500)).await;
            assert_eq!(received, None, "crash: {crash}");
            device
                .send(&datagram(client(5_001), remote))
                .await
                .expect("client packet");
            receive(&internet, soon)
                .await
                .expect("the next client is served");
            network.detach(device, attachment).expect("detach");
        }
        network.remove().expect("remove");
    }
    // TODO: Linux with CAP_NET_ADMIN and conntrack-tools; run
    // `sudo -E unshare --net cargo test -p sora-vpn-backend --lib host_restores -- --ignored`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "changes firewall and sysctl state; needs CAP_NET_ADMIN in a private network namespace"]
    async fn host_restores_firewall_and_forwarding_after_a_crash() {
        use crate::{command::SystemCommands, test_support::REAL_HOST};
        let _alone = REAL_HOST.lock().await;
        let snapshot = || {
            [
                ("iptables", vec!["-w", "-S"]),
                ("ip6tables", vec!["-w", "-S"]),
                (SYSCTL, vec!["-n", IpFamily::V4.forwarding_key()]),
                (SYSCTL, vec!["-n", IpFamily::V6.forwarding_key()]),
                (SYSCTL, vec!["-n", IPV4_REDIRECTS]),
            ]
            .map(|(program, arguments)| {
                let arguments = arguments.into_iter().map(str::to_owned).collect::<Vec<_>>();
                SystemCommands.run(program, &arguments).expect("snapshot")
            })
        };
        let exits = || ExitInterfaces {
            ipv4: Some("lo".to_owned()),
            ipv6: Some("lo".to_owned()),
        };
        let directory = TestDirectory::new("host-linux");
        // A hardened host. The kernel would turn this on when forwarding goes off.
        SystemCommands
            .run(SYSCTL, &["-w".to_owned(), format!("{IPV4_REDIRECTS}=0")])
            .expect("refuse redirects");
        let before = snapshot();
        let install =
            || HostNetwork::install(SystemCommands, "svpnt", exits(), directory.path(), "boot");
        let crashed = install().expect("install");
        let session =
            SessionRuntimeConfig::from_bootstrap("svpnt", 1280, &bootstrap()).expect("session");
        let attached = crashed.attach(&session, &|| true).expect("attach");
        assert_eq!(crashed.change(None).expect("check"), None);
        let flush = ["-w", "-F", "FORWARD"].map(str::to_owned);
        SystemCommands.run("iptables", &flush).expect("flush");
        let found = crashed.change(None).expect("check").expect("a change");
        assert!(found.contains("svpnt-fwd"), "{found}");
        // Dropping without `detach` or `remove` is what `kill -9` leaves behind.
        drop(attached);
        drop(crashed);
        install().expect("reinstall").remove().expect("remove");
        assert_eq!(snapshot(), before);
    }
    // TODO: Linux with CAP_NET_ADMIN; run
    // `sudo -E unshare --net cargo test -p sora-vpn-backend --lib a_client_reconnects -- --ignored`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "changes the network; needs CAP_NET_ADMIN in a private network namespace"]
    async fn a_client_reconnects_while_a_command_holds_its_old_interface() {
        use crate::{command::SystemCommands, test_support::REAL_HOST};
        let _alone = REAL_HOST.lock().await;
        let exits = ExitInterfaces {
            ipv4: Some("lo".to_owned()),
            ipv6: Some("lo".to_owned()),
        };
        let directory = TestDirectory::new("host-reconnect");
        let network =
            HostNetwork::install(SystemCommands, "svpnr", exits, directory.path(), "boot")
                .expect("install");
        let session =
            SessionRuntimeConfig::from_bootstrap("svpnr", 1280, &bootstrap()).expect("session");
        let (device, attachment) = network.attach(&session, &|| true).expect("attach");
        // Every command that starts for another session has such a copy until it runs.
        let copy = device.copy().expect("copy");
        network.detach(device, attachment).expect("detach");
        let (device, attachment) = network.attach(&session, &|| true).expect("attach again");
        drop(copy);
        network.detach(device, attachment).expect("detach again");
        network.remove().expect("remove");
    }
}
