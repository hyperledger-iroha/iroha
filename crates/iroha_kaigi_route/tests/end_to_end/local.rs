//! In-process services using the same directory, configuration and tap as the four-peer campaign.
use super::network::Fixture;
use iroha_data_model::soranet::kaigi_route::KaigiHubFrameV1 as Frame;
use iroha_kaigi_route::{
    client::RelayTarget,
    hub::{Hub, config::HubConfig},
};
use soranet_relay::{
    config::RelayConfig,
    runtime::{RelayRuntime, loopback::LoopbackRelay},
};
use std::{
    io,
    net::SocketAddr,
    ops::Deref,
    sync::{Mutex, Once},
};
use tokio::{sync::oneshot, task::JoinHandle};

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Keeps what the relays, the hub and the members log at every level.
struct Log;

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        LOG.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn capture_log() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing_subscriber::fmt()
            .with_env_filter("soranet_relay=trace,iroha_kaigi_route=trace")
            .with_ansi(false)
            .with_writer(|| Log)
            .init();
    });
}

struct ServingHub {
    hub: Hub,
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ServingHub {
    /// Start the hub from its configuration file, as `kaigi-hub serve` does.
    async fn start(files: &Fixture) -> Self {
        let config = HubConfig::load(&files.path("hub.json")).expect("hub configuration");
        let (hub, tls) = (
            config.open().expect("hub state"),
            config.server_tls().expect("hub certificate"),
        );
        let listener =
            Hub::listen(config.listen_address().expect("address")).expect("hub listener");
        let address = listener.local_addr().expect("address");
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn({
            let hub = hub.clone();
            async move {
                hub.serve(listener, tls, async {
                    let _ = stopped.await;
                })
                .await;
            }
        });
        Self {
            hub,
            address,
            stop,
            task,
        }
    }

    /// Stop the hub, and let go of its state so that another can open it.
    async fn stop(self) {
        self.stop.send(()).expect("running hub");
        self.task.await.expect("hub task");
        drop(self.hub);
    }
}

/// The relay tasks and the hub task of a component test.
pub(crate) struct Network {
    fixture: Fixture,
    relays: Vec<Option<LoopbackRelay>>,
    hub: Option<ServingHub>,
}

impl Deref for Network {
    type Target = Fixture;

    fn deref(&self) -> &Fixture {
        &self.fixture
    }
}

impl Network {
    /// The room payloads in both directions.
    pub(crate) fn payloads(&self) -> Vec<Vec<u8>> {
        self.frames()
            .into_iter()
            .filter_map(|frame| match frame {
                Frame::Send { payload, .. } | Frame::Deliver { payload, .. } => Some(payload),
                _ => None,
            })
            .collect()
    }

    pub(crate) async fn start() -> Self {
        capture_log();
        let fixture = Fixture::prepare().await;
        let hub = ServingHub::start(&fixture).await;
        fixture.direct_to(Some(hub.address));
        let relays = (0..2)
            .map(|relay| {
                let config = RelayConfig::load(fixture.path(&format!("relay-{relay}.json")))
                    .expect("relay configuration");
                let running = RelayRuntime::new(config)
                    .and_then(RelayRuntime::serve_loopback)
                    .expect("relay");
                Some(running)
            })
            .collect();

        Self {
            fixture,
            relays,
            hub: Some(hub),
        }
    }

    pub(crate) fn relay(&self, relay: usize) -> RelayTarget {
        let address = self.relays[relay]
            .as_ref()
            .expect("running relay")
            .address();
        self.fixture.target(relay, address)
    }

    pub(crate) async fn restart_hub(&mut self) {
        self.fixture.direct_to(None);
        self.hub.take().expect("running hub").stop().await;
        let hub = ServingHub::start(&self.fixture).await;
        self.fixture.direct_to(Some(hub.address));
        self.hub = Some(hub);
    }

    /// Wait until the hub has no session left.
    pub(crate) async fn hub_is_empty(&self) {
        let hub = &self.hub.as_ref().expect("running hub").hub;
        while hub.status().sessions > 0 {
            tokio::task::yield_now().await;
        }
    }

    /// Stop one relay for good. It first gives open routes its drain time.
    pub(crate) async fn stop_relay(&mut self, relay: usize) {
        self.relays[relay]
            .take()
            .expect("running relay")
            .stop()
            .await;
    }

    /// Stop everything, so that every file is complete.
    pub(crate) async fn stop(&mut self) {
        for relay in &mut self.relays {
            if let Some(relay) = relay.take() {
                relay.stop().await;
            }
        }
        if let Some(hub) = self.hub.take() {
            hub.stop().await;
        }
    }

    /// Everything logged by any part of any test in this process.
    pub(crate) fn log() -> Vec<u8> {
        LOG.lock().expect("log").clone()
    }
}
