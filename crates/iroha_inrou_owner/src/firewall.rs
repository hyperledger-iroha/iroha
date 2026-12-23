//! The one filter chain that restricts a slot's loopback listener to its root supervisor.
//!
//! Installing a chain takes four commands and clearing it takes as many, so a killed supervisor
//! can leave any prefix behind. Every such state is recognised exactly from the complete filter
//! listing. A chain with any other content, reference or order has another author and is never
//! changed.

use std::time::{Duration, Instant};

use eyre::{Result, WrapErr as _, bail, eyre};

use crate::{
    OwnerSlot,
    command::{HostIptables, Iptables, MAX_OUTPUT_BYTES},
};

/// Time to remove a partly installed chain, also when the installation used up its own.
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(20);

/// Exact state of one owned chain in a complete filter listing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FirewallCensus {
    present: bool,
    jump: bool,
    port: Option<u16>,
    marker: bool,
}

impl FirewallCensus {
    const fn installed(port: u16) -> Self {
        Self {
            present: true,
            jump: true,
            port: Some(port),
            marker: true,
        }
    }

    /// Whether the owned chain does not exist.
    #[must_use]
    pub const fn is_absent(self) -> bool {
        !self.present
    }
}

/// Exclusive use of one slot's filter chain through the host's `iptables`.
#[derive(Clone, Debug)]
pub struct OwnerFirewall {
    slot: OwnerSlot,
    iptables: HostIptables,
}

impl OwnerFirewall {
    /// Locate the root-custodied `iptables` that will manage the chain of `slot`.
    ///
    /// # Errors
    ///
    /// Fails when no standard system path resolves in root custody.
    pub fn resolve(slot: OwnerSlot) -> Result<Self> {
        Ok(Self {
            slot,
            iptables: HostIptables::resolve()?,
        })
    }

    /// Read the current state of the owned chain.
    ///
    /// # Errors
    ///
    /// Fails when the chain has contents that this crate did not write.
    pub fn census(&self, deadline: Instant) -> Result<FirewallCensus> {
        census(self.slot, &mut self.iptables.clone(), deadline)
    }

    /// Install the chain for one loopback listener and attest the resulting rules.
    ///
    /// # Errors
    ///
    /// Fails when the chain already exists. Any other failure removes what was installed.
    pub fn install(&self, port: u16, deadline: Instant) -> Result<()> {
        install(self.slot, port, &mut self.iptables.clone(), deadline)
    }

    /// Remove the owned chain, one attested step at a time.
    ///
    /// # Errors
    ///
    /// Fails, leaving the remaining rules in place, when the chain changes concurrently.
    pub fn clear(&self, deadline: Instant) -> Result<()> {
        clear(self.slot, &mut self.iptables.clone(), deadline)
    }
}

fn chain(slot: OwnerSlot) -> String {
    format!("IROHA_INROU_S{}_V1", slot.index())
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn marker_rule(slot: OwnerSlot) -> Vec<String> {
    let marker = format!("iroha-inrou-owned-v1-slot-{}", slot.index());
    words(&[
        "-A",
        &chain(slot),
        "-m",
        "comment",
        "--comment",
        &marker,
        "-j",
        "RETURN",
    ])
}

fn listener_rule(slot: OwnerSlot, port: u16) -> Vec<String> {
    words(&[
        "-A",
        &chain(slot),
        "-d",
        "127.0.0.1/32",
        "-o",
        "lo",
        "-p",
        "tcp",
        "-m",
        "tcp",
        "--dport",
        &port.to_string(),
        "-m",
        "owner",
        "!",
        "--uid-owner",
        "0",
        "-j",
        "REJECT",
        "--reject-with",
        "tcp-reset",
    ])
}

/// Run one change, waiting briefly for another `iptables` user to finish.
fn run(iptables: &mut impl Iptables, operation: &[String], deadline: Instant) -> Result<Vec<u8>> {
    let mut arguments = words(&["-w", "5"]);
    arguments.extend_from_slice(operation);
    iptables.run(&arguments, deadline)
}

fn census(
    slot: OwnerSlot,
    iptables: &mut impl Iptables,
    deadline: Instant,
) -> Result<FirewallCensus> {
    parse(slot, &run(iptables, &words(&["-S"]), deadline)?)
}

fn install(
    slot: OwnerSlot,
    port: u16,
    iptables: &mut impl Iptables,
    deadline: Instant,
) -> Result<()> {
    if port == 0 {
        bail!("Inrou owner firewall requires one concrete listener port");
    }
    if !census(slot, iptables, deadline)?.is_absent() {
        bail!(
            "filter chain {} already exists; its owner must be reclaimed before another worker starts",
            chain(slot)
        );
    }
    let chain = chain(slot);
    // The listener rule precedes the marker, and the jump comes last: no packet reaches an
    // incomplete chain.
    let mut listener = listener_rule(slot, port);
    listener.splice(..2, words(&["-I", &chain, "1"]));
    let installed = [
        words(&["-N", &chain]),
        marker_rule(slot),
        listener,
        words(&["-I", "OUTPUT", "1", "-j", &chain]),
    ]
    .iter()
    .try_for_each(|operation| run(iptables, operation, deadline).map(drop))
    .and_then(|()| {
        let observed = census(slot, iptables, deadline)?;
        if observed != FirewallCensus::installed(port) {
            bail!("filter chain {chain} differs from its installation: {observed:?}");
        }
        Ok(())
    });
    installed.map_err(
        |error| match clear(slot, iptables, Instant::now() + ROLLBACK_TIMEOUT) {
            Ok(()) => error,
            Err(cleanup) => error.wrap_err(format!(
                "removing the partly installed filter chain {chain} also failed: {cleanup:#}"
            )),
        },
    )
}

fn clear(slot: OwnerSlot, iptables: &mut impl Iptables, deadline: Instant) -> Result<()> {
    let chain = chain(slot);
    let mut state = census(slot, iptables, deadline)?;
    while state.present {
        let mut expected = state;
        let mut operation = if state.jump {
            expected.jump = false;
            words(&["-D", "OUTPUT", "-j", &chain])
        } else if let Some(port) = state.port {
            expected.port = None;
            listener_rule(slot, port)
        } else if state.marker {
            expected.marker = false;
            marker_rule(slot)
        } else {
            // An empty, unreferenced chain with this reserved name is left by a crash right after
            // it was created or right before it was deleted. Removing it changes no policy.
            expected.present = false;
            words(&["-X", &chain])
        };
        if operation[0] == "-A" {
            "-D".clone_into(&mut operation[0]);
        }
        run(iptables, &operation, deadline)?;
        // Each accepted step removes one of at most four things, so the loop is finite.
        state = census(slot, iptables, deadline)?;
        if state != expected {
            bail!("filter chain {chain} changed during its removal: {state:?}");
        }
    }
    Ok(())
}

/// Split one listing line, honouring the quoting that `iptables -S` applies to comments.
fn tokens(line: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut token: Option<String> = None;
    let mut quoted = false;
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character.is_control() && character != '\t' {
            bail!("iptables listing contains control characters");
        }
        match character {
            '\\' => token.get_or_insert_default().push(
                characters
                    .next()
                    .ok_or_else(|| eyre!("iptables listing ends inside an escape"))?,
            ),
            '"' => {
                quoted = !quoted;
                token.get_or_insert_default();
            }
            _ if character.is_ascii_whitespace() && !quoted => tokens.extend(token.take()),
            _ => token.get_or_insert_default().push(character),
        }
    }
    if quoted {
        bail!("iptables listing contains an unterminated quote");
    }
    tokens.extend(token);
    Ok(tokens)
}

fn parse(slot: OwnerSlot, listing: &[u8]) -> Result<FirewallCensus> {
    if listing.len() > MAX_OUTPUT_BYTES {
        bail!("iptables listing exceeds its {MAX_OUTPUT_BYTES}-byte bound");
    }
    let chain = chain(slot);
    let text = std::str::from_utf8(listing).wrap_err("decode the iptables listing")?;
    let mut state = FirewallCensus::default();
    let mut policies = std::collections::BTreeSet::new();
    let mut rules = Vec::new();
    for line in text.lines() {
        let tokens = tokens(line)?;
        let words = tokens.iter().map(String::as_str).collect::<Vec<_>>();
        match words.as_slice() {
            [
                "-P",
                name @ ("INPUT" | "FORWARD" | "OUTPUT"),
                "ACCEPT" | "DROP",
            ] => {
                if !policies.insert((*name).to_owned()) {
                    bail!("iptables listing repeats a filter policy");
                }
            }
            ["-N", name] => {
                if *name == chain {
                    if state.present {
                        bail!("iptables listing repeats filter chain {chain}");
                    }
                    state.present = true;
                }
            }
            ["-A", owner, _, ..] => {
                if *owner == chain {
                    rules.push(tokens);
                } else if references(&words, &chain) {
                    if words != ["-A", "OUTPUT", "-j", chain.as_str()] || state.jump {
                        bail!("filter chain {chain} has a foreign or repeated reference");
                    }
                    state.jump = true;
                }
            }
            _ => {
                bail!("iptables listing contains a line that is not a filter policy, chain or rule")
            }
        }
    }
    if policies.len() != 3 {
        bail!("iptables listing omits a filter policy");
    }
    if let Some(last) = rules.pop() {
        if last != marker_rule(slot) {
            bail!("filter chain {chain} does not end with its ownership marker");
        }
        state.marker = true;
    }
    match rules.as_slice() {
        [] => {}
        [rule] => {
            let port = rule
                .get(11)
                .and_then(|port| port.parse::<u16>().ok())
                .filter(|port| *port != 0 && *rule == listener_rule(slot, *port))
                .ok_or_else(|| eyre!("filter chain {chain} has a changed listener rule"))?;
            state.port = Some(port);
        }
        _ => bail!("filter chain {chain} contains a foreign rule"),
    }
    if (!state.present && state != FirewallCensus::default())
        || (state.jump && (state.port.is_none() || !state.marker))
    {
        bail!("filter chain {chain} is not a state that installing or clearing it can leave");
    }
    Ok(state)
}

/// Whether a rule sends packets to `chain`, ignoring text inside comments.
fn references(words: &[&str], chain: &str) -> bool {
    words.iter().enumerate().any(|(index, word)| {
        if index > 0 && words[index - 1] == "--comment" {
            return false;
        }
        (matches!(*word, "-j" | "--jump" | "-g" | "--goto") && words.get(index + 1) == Some(&chain))
            || word
                .strip_prefix("--jump=")
                .or_else(|| word.strip_prefix("--goto="))
                == Some(chain)
    })
}

#[cfg(test)]
pub mod tests {
    use std::time::Duration;

    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    fn slot(index: usize) -> OwnerSlot {
        OwnerSlot::new(index).unwrap()
    }

    const FOREIGN: &str = "-N FOREIGN\n\
        -N IROHA_INROU_S3_V1\n\
        -A IROHA_INROU_S3_V1 -j ACCEPT\n\
        -A FOREIGN -m comment --comment \"-j IROHA_INROU_S2_V1\" -j RETURN\n";

    /// A filter table that executes the operations this crate issues.
    pub struct FakeIptables {
        rules: Vec<(String, Vec<String>)>,
        chains: Vec<String>,
        pub changes: Vec<String>,
        /// Fail this change, counted from one, instead of applying it.
        pub fail_change: Option<usize>,
    }

    impl FakeIptables {
        pub fn new() -> Self {
            Self {
                rules: Vec::new(),
                chains: Vec::new(),
                changes: Vec::new(),
                fail_change: None,
            }
        }

        fn listing(&self) -> String {
            let mut lines =
                "-P INPUT ACCEPT\n-P FORWARD DROP\n-P OUTPUT ACCEPT\n".to_owned() + FOREIGN;
            for chain in &self.chains {
                lines += &format!("-N {chain}\n");
            }
            for (chain, rule) in &self.rules {
                lines += &format!("-A {chain} {}\n", rule.join(" "));
            }
            lines
        }
    }

    impl Iptables for FakeIptables {
        fn run(&mut self, arguments: &[String], deadline: Instant) -> Result<Vec<u8>> {
            crate::require_time(deadline)?;
            let words = arguments.iter().map(String::as_str).collect::<Vec<_>>();
            let ["-w", "5", operation @ ..] = words.as_slice() else {
                bail!("missing lock wait");
            };
            if *operation == ["-S"] {
                return Ok(self.listing().into_bytes());
            }
            self.changes.push(operation.join(" "));
            if self.fail_change == Some(self.changes.len()) {
                bail!("fixture command failed");
            }
            let owned = |rule: &[&str]| rule.iter().map(|word| (*word).to_owned()).collect();
            match operation {
                ["-N", chain] => {
                    assert!(!self.chains.iter().any(|existing| existing == chain));
                    self.chains.push((*chain).to_owned());
                }
                ["-X", chain] => {
                    assert!(self.rules.iter().all(|(owner, rule)| {
                        owner != chain && !rule.iter().any(|word| word == chain)
                    }));
                    self.chains.retain(|existing| existing != chain);
                }
                ["-A", chain, rule @ ..] => self.rules.push(((*chain).to_owned(), owned(rule))),
                ["-I", chain, "1", rule @ ..] => {
                    self.rules.insert(0, ((*chain).to_owned(), owned(rule)));
                }
                ["-D", chain, rule @ ..] => {
                    let rule: Vec<String> = owned(rule);
                    let index = self
                        .rules
                        .iter()
                        .position(|(owner, existing)| owner == chain && *existing == rule)
                        .ok_or_else(|| eyre!("no such rule"))?;
                    self.rules.remove(index);
                }
                other => bail!("unexpected operation {other:?}"),
            }
            Ok(Vec::new())
        }
    }

    fn snapshot(present: bool, jump: bool, port: Option<u16>, marker: bool) -> String {
        let mut table = FakeIptables::new();
        let slot = slot(2);
        let chain = chain(slot);
        if present {
            table.chains.push(chain.clone());
        }
        let mut push = |rule: Vec<String>| table.rules.push((rule[1].clone(), rule[2..].to_vec()));
        if jump {
            push(words(&["-A", "OUTPUT", "-j", &chain]));
        }
        if let Some(port) = port {
            push(listener_rule(slot, port));
        }
        if marker {
            push(marker_rule(slot));
        }
        table.listing()
    }

    #[test]
    fn listing_accepts_only_states_that_a_crash_can_leave() -> Result<()> {
        for (present, jump, port, marker) in [
            (false, false, None, false),
            (true, false, None, false),
            (true, false, None, true),
            (true, false, Some(43_291), true),
            (true, true, Some(43_291), true),
        ] {
            assert_eq!(
                parse(slot(2), snapshot(present, jump, port, marker).as_bytes())?,
                FirewallCensus {
                    present,
                    jump,
                    port,
                    marker
                }
            );
        }
        for (present, jump, port, marker) in [
            (true, false, Some(43_291), false),
            (true, true, None, false),
            (true, true, None, true),
            (true, true, Some(43_291), false),
            (false, true, None, false),
            (false, false, None, true),
        ] {
            assert!(
                parse(slot(2), snapshot(present, jump, port, marker).as_bytes()).is_err(),
                "{present} {jump} {port:?} {marker}"
            );
        }
        let full = snapshot(true, true, Some(43_291), true);
        let quoted = full.replace(
            "--comment iroha-inrou-owned-v1-slot-2",
            "--comment \"iroha-inrou-owned-v1-slot-2\"",
        );
        assert_ne!(quoted, full);
        assert_eq!(
            parse(slot(2), quoted.as_bytes())?,
            FirewallCensus::installed(43_291)
        );
        assert!(parse(slot(2), b"").is_err());
        assert!(parse(slot(2), full.replace("-P INPUT ACCEPT\n", "").as_bytes()).is_err());
        assert!(parse(slot(2), (full + "# Warning\n").as_bytes()).is_err());
        Ok(())
    }

    #[test]
    fn listing_rejects_foreign_references_and_changed_rules() -> Result<()> {
        let full = snapshot(true, true, Some(43_291), true);
        for suffix in [
            "-A FORWARD -j IROHA_INROU_S2_V1\n",
            "-A FOREIGN -g IROHA_INROU_S2_V1\n",
            "-A FOREIGN --goto IROHA_INROU_S2_V1\n",
            "-A FOREIGN --jump=IROHA_INROU_S2_V1\n",
            "-A OUTPUT -j IROHA_INROU_S2_V1\n",
            "-A IROHA_INROU_S2_V1 -j ACCEPT\n",
            "-N IROHA_INROU_S2_V1\n",
        ] {
            assert!(
                parse(slot(2), (full.clone() + suffix).as_bytes()).is_err(),
                "{suffix}"
            );
        }
        for (before, after) in [
            ("127.0.0.1/32", "127.0.0.0/8"),
            ("-o lo", "-o eth0"),
            ("! --uid-owner 0", "--uid-owner 0"),
            ("--uid-owner 0", "--uid-owner 70002"),
            ("--dport 43291", "--dport 043291"),
            ("--dport 43291", "--dport 0"),
            ("--dport 43291", "--dport 43291:43292"),
            (
                "--reject-with tcp-reset",
                "--reject-with icmp-port-unreachable",
            ),
            ("iroha-inrou-owned-v1-slot-2", "iroha-inrou-owned-v1-slot-3"),
        ] {
            let changed = full.replace(before, after);
            assert_ne!(changed, full);
            assert!(parse(slot(2), changed.as_bytes()).is_err(), "{after}");
        }
        let mut lines = full.lines().collect::<Vec<_>>();
        let length = lines.len();
        lines.swap(length - 1, length - 2);
        assert!(parse(slot(2), lines.join("\n").as_bytes()).is_err());
        assert!(tokens("-A FOREIGN --comment \"unterminated").is_err());
        assert!(tokens("-A FOREIGN --comment trailing\\").is_err());
        assert_eq!(tokens("a \"b \\\" c\"  \"\"")?, ["a", "b \" c", ""]);
        Ok(())
    }

    #[test]
    fn installation_is_attested_and_refuses_an_existing_chain() -> Result<()> {
        let mut table = FakeIptables::new();
        install(slot(2), 43_291, &mut table, soon())?;
        assert_eq!(
            census(slot(2), &mut table, soon())?,
            FirewallCensus::installed(43_291)
        );
        assert_eq!(
            table.changes,
            [
                "-N IROHA_INROU_S2_V1",
                "-A IROHA_INROU_S2_V1 -m comment --comment iroha-inrou-owned-v1-slot-2 -j RETURN",
                "-I IROHA_INROU_S2_V1 1 -d 127.0.0.1/32 -o lo -p tcp -m tcp --dport 43291 -m owner ! --uid-owner 0 -j REJECT --reject-with tcp-reset",
                "-I OUTPUT 1 -j IROHA_INROU_S2_V1",
            ]
        );
        let changes = table.changes.len();
        assert!(install(slot(2), 43_292, &mut table, soon()).is_err());
        assert!(install(slot(1), 0, &mut table, soon()).is_err());
        assert_eq!(table.changes.len(), changes, "a refusal changes nothing");
        Ok(())
    }

    #[test]
    fn interrupted_installation_is_reclaimed_from_every_step() -> Result<()> {
        for failed in 1..=4 {
            let mut table = FakeIptables::new();
            table.fail_change = Some(failed);
            let error = install(slot(2), 43_291, &mut table, soon()).unwrap_err();
            assert!(error.to_string().contains("fixture command failed"));
            assert!(census(slot(2), &mut table, soon())?.is_absent());

            // The same prefix, left by a supervisor that never got to clean up.
            let mut killed = FakeIptables::new();
            install(slot(2), 43_291, &mut killed, soon())?;
            let operations = killed.changes.split_off(0);
            let mut survivor = FakeIptables::new();
            for operation in &operations[..failed - 1] {
                let arguments = operation.split(' ').map(str::to_owned).collect::<Vec<_>>();
                run(&mut survivor, &arguments, soon())?;
            }
            clear(slot(2), &mut survivor, soon())?;
            clear(slot(2), &mut survivor, soon())?;
            assert!(census(slot(2), &mut survivor, soon())?.is_absent());
            assert!(survivor.listing().ends_with(FOREIGN));
        }
        Ok(())
    }

    #[test]
    fn an_installation_that_ran_out_of_time_is_still_removed() -> Result<()> {
        /// Applies one change and then lets the deadline of its caller pass.
        struct Slow(FakeIptables);
        impl Iptables for Slow {
            fn run(&mut self, arguments: &[String], deadline: Instant) -> Result<Vec<u8>> {
                let result = self.0.run(arguments, deadline)?;
                if arguments.iter().any(|word| word == "-N") {
                    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                }
                Ok(result)
            }
        }
        let mut table = Slow(FakeIptables::new());
        let deadline = Instant::now() + Duration::from_millis(200);
        assert!(install(slot(2), 43_291, &mut table, deadline).is_err());
        assert!(census(slot(2), &mut table, soon())?.is_absent());
        Ok(())
    }

    #[test]
    fn clearing_stops_when_a_command_fails_or_the_chain_drifts() -> Result<()> {
        struct Drifting(FakeIptables, usize);
        impl Iptables for Drifting {
            fn run(&mut self, arguments: &[String], deadline: Instant) -> Result<Vec<u8>> {
                if arguments.last().is_some_and(|word| word == "-S") {
                    self.1 += 1;
                    if self.1 > 1 {
                        return Ok(snapshot(true, false, Some(12_345), true).into_bytes());
                    }
                }
                self.0.run(arguments, deadline)
            }
        }
        let mut table = FakeIptables::new();
        install(slot(2), 43_291, &mut table, soon())?;
        let installed = table.changes.len();
        table.fail_change = Some(installed + 1);
        assert!(clear(slot(2), &mut table, soon()).is_err());
        assert_eq!(table.changes.len(), installed + 1);

        let mut drifting = Drifting(table, 0);
        drifting.0.fail_change = None;
        let error = clear(slot(2), &mut drifting, soon()).unwrap_err();
        assert!(error.to_string().contains("changed during its removal"));
        assert_eq!(drifting.0.changes.len(), installed + 2);

        let mut expired = drifting.0;
        assert!(clear(slot(2), &mut expired, Instant::now()).is_err());
        Ok(())
    }
}
