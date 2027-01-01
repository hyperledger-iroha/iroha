//! A private Kaigi hub and two exit relay processes. The worker only binds to loopback.
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_fs::{PrivateDirectory, ProcessStdio as Stdio};
use iroha_kaigi_route::client::RelayTarget;
use iroha_test_network::{ResolvedAsyncChild, ResolvedProgram, resolve_development_binary};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader},
    time::timeout,
};

use super::network::Fixture;

const SERVICE_WAIT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy)]
pub(crate) enum Profile {
    Stream,
    Strict,
}

/// Resolve both executables before the lengthy Parliament campaign. The campaign
/// already uses a disposable genesis identity and cannot run as release admission.
pub(crate) struct Programs {
    hub: ResolvedProgram,
    relay: ResolvedProgram,
    profile: Profile,
}

impl Programs {
    pub(crate) fn resolve(profile: Profile) -> Result<Self> {
        let binary = |name: &str| -> Result<ResolvedProgram> {
            let path =
                PathBuf::from(std::env::var_os(name).ok_or_else(|| {
                    eyre!("set {name} to the matching Kaigi campaign executable")
                })?);
            ensure!(path.is_absolute(), "{name} must be an absolute path");
            resolve_development_binary(&path).wrap_err_with(|| format!("resolving {name}"))
        };
        Ok(Self {
            hub: binary("TEST_NETWORK_BIN_KAIGI_HUB")?,
            relay: binary("TEST_NETWORK_BIN_SORANET_RELAY")?,
            profile,
        })
    }
}

/// Read one deliberately narrow readiness record from the original child's stdout.
fn address(line: &str) -> Result<SocketAddr> {
    let address: SocketAddr = line
        .strip_prefix("listen=")
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or_else(|| eyre!("missing Kaigi listener announcement"))?
        .parse()?;
    ensure!(
        address.ip() == Ipv4Addr::LOCALHOST && address.port() > 0,
        "Kaigi service did not bind an ephemeral loopback port"
    );
    Ok(address)
}

struct Server {
    child: ResolvedAsyncChild,
    address: SocketAddr,
}

impl Server {
    async fn start(
        program: &ResolvedProgram,
        fixture: &Fixture,
        name: &str,
        args: &[&str],
    ) -> Result<Self> {
        let mut command = program.command()?;
        let root = fixture.path("");
        let log = PrivateDirectory::open(&root)?.open_append(format!("{name}.stderr"))?;
        command
            .args(args)
            .arg("--config")
            .arg(fixture.path(&format!("{name}.json")))
            .current_dir(root)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log))
            .kill_on_drop(true);
        let mut child = command
            .spawn_async()
            .wrap_err_with(|| format!("starting {name}"))?;
        let pipe = child
            .stdout
            .take()
            .ok_or_else(|| eyre!("no readiness pipe"))?;
        let mut line = String::new();
        timeout(
            SERVICE_WAIT,
            BufReader::new(pipe.take(128)).read_line(&mut line),
        )
        .await
        .wrap_err_with(|| format!("waiting for {name}"))??;
        let address = address(&line).wrap_err_with(|| format!("starting {name} on loopback"))?;
        ensure!(child.try_wait()?.is_none(), "{name} exited during startup");
        eprintln!(
            "KAIGI_PROCESS started={name} pid={:?} listen={address}",
            child.id()
        );
        Ok(Self { child, address })
    }

    async fn stop(&mut self) -> Result<()> {
        ensure!(
            self.child.try_wait()?.is_none(),
            "Kaigi service exited early"
        );
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process};
            let pid = self
                .child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .and_then(Pid::from_raw)
                .ok_or_else(|| eyre!("lost the owned Kaigi child"))?;
            kill_process(pid, Signal::TERM)?;
            let status = timeout(SERVICE_WAIT, self.child.wait()).await??;
            ensure!(
                status.success(),
                "Kaigi child {pid:?} stopped with {status}"
            );
        }
        #[cfg(not(unix))]
        timeout(SERVICE_WAIT, self.child.kill()).await??;
        Ok(())
    }
}

/// Service lifetimes are shorter than the private state directory, even on an early return.
pub(super) struct Processes {
    hub: Server,
    hub_program: ResolvedProgram,
    exits: [Option<Server>; 2],
    pub(super) profile: Profile,
    pub(super) fixture: Fixture,
}

impl Processes {
    pub(super) async fn start(programs: &Programs) -> Result<Self> {
        let fixture = Fixture::prepare().await;
        let hub = Server::start(&programs.hub, &fixture, "hub", &["serve"]).await?;
        fixture.direct_to(Some(hub.address));
        let args: &[&str] = match programs.profile {
            Profile::Stream => &[],
            Profile::Strict => &["--strict"],
        };
        let (primary, secondary) = tokio::try_join!(
            Server::start(&programs.relay, &fixture, "relay-0", args),
            Server::start(&programs.relay, &fixture, "relay-1", args)
        )?;
        ensure!(
            primary.address != secondary.address,
            "relay endpoints coincide"
        );
        Ok(Self {
            hub,
            hub_program: programs.hub.clone(),
            exits: [Some(primary), Some(secondary)],
            profile: programs.profile,
            fixture,
        })
    }

    pub(super) fn relays(&self, guest: bool) -> Result<Vec<RelayTarget>> {
        let mut relays: Vec<_> = self
            .exits
            .iter()
            .enumerate()
            .filter_map(|(index, server)| {
                server
                    .as_ref()
                    .map(|s| self.fixture.target(index, s.address))
            })
            .collect();
        if guest {
            relays.reverse();
        }
        match self.profile {
            Profile::Stream => Ok(relays),
            Profile::Strict => relays
                .into_iter()
                .map(|target| Ok(target.with_strict_constant_rate()?))
                .collect(),
        }
    }

    pub(super) async fn stop_relay(&mut self, index: usize) -> Result<()> {
        self.exits
            .get_mut(index)
            .and_then(Option::take)
            .ok_or_else(|| eyre!("missing selected relay"))?
            .stop()
            .await
    }

    pub(super) async fn restart_hub(&mut self) -> Result<()> {
        self.fixture.direct_to(None);
        let pid = self.hub.child.id();
        self.hub.stop().await?;
        self.hub = Server::start(&self.hub_program, &self.fixture, "hub", &["serve"]).await?;
        ensure!(pid != self.hub.child.id(), "hub process did not change");
        self.fixture.direct_to(Some(self.hub.address));
        Ok(())
    }

    pub(super) async fn stop(mut self) -> Result<Fixture> {
        for server in self.exits.iter_mut().flatten() {
            server.stop().await?;
        }
        self.hub.stop().await?;
        self.fixture.direct_to(None);
        Ok(self.fixture)
    }
}

#[test]
fn readiness_requires_a_bound_local_port() {
    assert!(address("listen=127.0.0.1:45123\n").is_ok());
    for line in [
        "",
        "listen=127.0.0.1:0\n",
        "listen=0.0.0.0:45123\n",
        "listen=127.0.0.1:45123",
        "ready 127.0.0.1:42\n",
    ] {
        assert!(address(line).is_err(), "{line:?}");
    }
}
