//! The supervisor and the network worker together, on a simulated host.
//!
//! The two sides run their real code and exchange their real frames. Only the relay session, the
//! processes and the host are simulated.

use std::{
    cell::{Cell, RefCell},
    net::IpAddr,
    rc::Rc,
    time::Duration,
};

use sora_vpn_helper::{
    session::SessionEnd,
    tunnel::{CircuitError, PacketDevice},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, LocalSet, spawn_local},
    time::{Instant, sleep, sleep_until, timeout},
};
use zeroize::Zeroizing;

use crate::controller::{
    error::{ControllerError, refused},
    ipc::{Message, Progress, Status},
    network::{Host as _, interface_name},
    plan,
    policy::SessionPolicy,
    state::{
        Phase, State,
        tests::{OWNER, supervisor_process, worker_process},
    },
    supervisor::{Worker, supervise},
    test_host::{FakeDevice, FakeHost, FakeRoute},
    test_policy::{NOW_MS, issuer, payload, policy},
    worker::{PaidSession, SupervisorLink, serve, start},
};

const RELAY: &str = "93.184.216.34";
/// Time that a frame needs to the other process. It makes the two sides disagree for a while.
const LATENCY: Duration = Duration::from_millis(10);

type Frame = (Instant, Vec<u8>, Option<FakeDevice>);

/// One end of the connection between the processes.
struct Pipe {
    sender: mpsc::UnboundedSender<Frame>,
    receiver: mpsc::UnboundedReceiver<Frame>,
    arriving: Option<Frame>,
}

impl Pipe {
    fn pair() -> (Self, Self) {
        let (left, right_receiver) = mpsc::unbounded_channel();
        let (right, left_receiver) = mpsc::unbounded_channel();
        let end = |sender, receiver| Self {
            sender,
            receiver,
            arriving: None,
        };
        (end(left, left_receiver), end(right, right_receiver))
    }

    fn send(&self, bytes: &[u8], device: Option<FakeDevice>) -> Result<(), ControllerError> {
        let frame = (Instant::now() + LATENCY, bytes.to_vec(), device);
        self.sender
            .send(frame)
            .or_else(|_| refused("the connection is closed"))
    }

    async fn receive(&mut self) -> Option<(Vec<u8>, Option<FakeDevice>)> {
        if self.arriving.is_none() {
            self.arriving = self.receiver.recv().await;
        }
        sleep_until(self.arriving.as_ref()?.0).await;
        self.arriving
            .take()
            .map(|(_, bytes, device)| (bytes, device))
    }
}

/// What the simulated processes do wrong, and what the test wants to know about them.
#[derive(Default)]
struct Behavior {
    /// Rights that the worker kept.
    not_isolated: Cell<bool>,
    /// The worker says nothing from this message on.
    silent_from: Cell<Option<Message>>,
    /// Parameters that the worker sends in place of its own.
    forged_policy: RefCell<Option<SessionPolicy>>,
    /// The kernel cannot say whether the worker is gone.
    unkillable: Cell<bool>,
    payload_delivered: Cell<bool>,
    killed: Cell<bool>,
}

/// Worker process as the supervisor sees it.
struct FakeProcess {
    pipe: Pipe,
    payload: Option<oneshot::Sender<Zeroizing<Vec<u8>>>>,
    task: JoinHandle<Result<(), ControllerError>>,
    behavior: Rc<Behavior>,
}

impl Worker<FakeDevice> for FakeProcess {
    async fn receive(&mut self) -> Result<Option<Message>, ControllerError> {
        match self.pipe.receive().await {
            Some((frame, _)) => Message::decode(&frame).map(Some),
            None => Ok(None),
        }
    }

    async fn receive_plan(&mut self) -> Result<Option<SessionPolicy>, ControllerError> {
        match self.pipe.receive().await {
            Some((frame, _)) => plan::decode(&frame).map(Some),
            None => Ok(None),
        }
    }

    async fn send(
        &mut self,
        message: Message,
        device: Option<&FakeDevice>,
    ) -> Result<(), ControllerError> {
        assert_eq!(device.is_some(), message == Message::Tun);
        self.pipe.send(&message.encode(), device.cloned())
    }

    fn deliver(&mut self, payload: Zeroizing<Vec<u8>>) -> Result<(), ControllerError> {
        self.behavior.payload_delivered.set(true);
        let sender = self.payload.take().expect("one payload");
        sender.send(payload).or_else(|_| refused("broken pipe"))
    }

    fn check_isolation(&mut self) -> Result<(), ControllerError> {
        if self.behavior.not_isolated.get() {
            return refused("the network worker is not isolated");
        }
        Ok(())
    }

    fn is_running(&mut self) -> Result<bool, ControllerError> {
        Ok(!self.task.is_finished())
    }

    async fn end(&mut self) -> Result<Option<String>, ControllerError> {
        if self.behavior.unkillable.get() {
            return refused("the network worker did not end");
        }
        if let Ok(result) = timeout(Duration::from_millis(500), &mut self.task).await {
            let result = result.expect("the worker panicked");
            return Ok(result.err().map(|error| error.to_string()));
        }
        self.behavior.killed.set(true);
        self.task.abort();
        let _ = (&mut self.task).await;
        Ok(None)
    }
}

/// Connection of the worker to its supervisor.
struct FakeLink {
    pipe: Pipe,
    device: Option<FakeDevice>,
    behavior: Rc<Behavior>,
}

impl SupervisorLink for FakeLink {
    type Device = FakeDevice;

    async fn send(&mut self, message: Message) -> Result<(), ControllerError> {
        if self.behavior.silent_from.get() == Some(message) {
            return std::future::pending().await;
        }
        self.pipe.send(&message.encode(), None)
    }

    async fn send_plan(&mut self, policy: &SessionPolicy) -> Result<(), ControllerError> {
        let forged = self.behavior.forged_policy.take();
        let policy = forged.as_ref().unwrap_or(policy);
        self.pipe.send(&plan::encode(policy)?, None)
    }

    async fn receive(&mut self) -> Result<Message, ControllerError> {
        let Some((frame, device)) = self.pipe.receive().await else {
            return refused("the supervisor is gone");
        };
        self.device = device;
        Message::decode(&frame)
    }

    fn take_device(&mut self, session_id: &[u8; 16]) -> Result<FakeDevice, ControllerError> {
        let device = self.device.take().expect("a descriptor");
        assert_eq!(device.name(), interface_name(session_id));
        Ok(device)
    }
}

/// Relay session that does what the test says.
struct FakeSession {
    status: Rc<Cell<Status>>,
    end: mpsc::UnboundedReceiver<SessionEnd>,
}

impl PaidSession for FakeSession {
    fn progress(&self) -> Box<dyn Fn() -> Status> {
        let status = Rc::clone(&self.status);
        Box::new(move || status.get())
    }

    async fn carry<D: PacketDevice>(
        mut self,
        _device: &D,
        mut stop: watch::Receiver<bool>,
    ) -> SessionEnd {
        tokio::select! {
            _ = stop.wait_for(|stop| *stop) => SessionEnd::Stopped,
            Some(end) = self.end.recv() => end,
        }
    }
}

/// How the relay answers the first attempt.
type Opening = Result<IpAddr, &'static str>;

struct Rig {
    host: FakeHost,
    behavior: Rc<Behavior>,
    status: Rc<Cell<Status>>,
    end: mpsc::UnboundedSender<SessionEnd>,
    stop: watch::Sender<bool>,
    supervisor: JoinHandle<(Result<(), ControllerError>, State)>,
}

const CONNECTED: Status = Status {
    sent: 0,
    received: 0,
    connected: true,
};

impl Rig {
    fn start(behavior: Behavior, opening: Opening) -> Self {
        let host = FakeHost::with_ipv4_and_ipv6();
        let behavior = Rc::new(behavior);
        let status = Rc::new(Cell::new(CONNECTED));
        let (end, ended) = mpsc::unbounded_channel();
        let (payload_sender, payload_receiver) = oneshot::channel();
        let (supervisor_pipe, worker_pipe) = Pipe::pair();

        let mut link = FakeLink {
            pipe: worker_pipe,
            device: None,
            behavior: Rc::clone(&behavior),
        };
        let session = FakeSession {
            status: Rc::clone(&status),
            end: ended,
        };
        let task = spawn_local(async move {
            let mut progress = Progress::Launched;
            let payload = async {
                payload_receiver
                    .await
                    .or_else(|_| refused("the payload is missing"))
            };
            let request = start(&mut link, &mut progress, &issuer(), NOW_MS, payload).await?;
            let open = async {
                sleep(Duration::from_millis(50)).await;
                match opening {
                    Ok(relay) => Ok((relay, session)),
                    Err(reason) => refused(reason),
                }
            };
            serve(&mut link, &mut progress, &request.policy.session_id, open).await
        });

        let mut worker = FakeProcess {
            pipe: supervisor_pipe,
            payload: Some(payload_sender),
            task,
            behavior: Rc::clone(&behavior),
        };
        let (stop, stopped) = watch::channel(false);
        let mut supervisor_host = host.clone();
        let supervisor = spawn_local(async move {
            let mut state = State {
                worker: Some(worker_process()),
                ..State::starting(OWNER, supervisor_process())
            };
            supervisor_host.save(&state).expect("save");
            let payload = Zeroizing::new(payload(&policy()).into_bytes());
            let result = supervise(
                &mut supervisor_host,
                &mut worker,
                &mut state,
                &issuer(),
                payload,
                stopped,
            )
            .await;
            (result, state)
        });
        Self {
            host,
            behavior,
            status,
            end,
            stop,
            supervisor,
        }
    }

    fn working() -> Self {
        Self::start(Behavior::default(), Ok(RELAY.parse().expect("relay")))
    }

    async fn active() -> Self {
        let rig = Self::working();
        rig.wait_for("an active session", |state| state.phase == Phase::Active)
            .await;
        rig
    }

    /// Wait until the saved state is as described.
    async fn wait_for(&self, reason: &str, wanted: impl Fn(&State) -> bool) {
        let wait = async {
            while !wanted(&self.host.saved()) {
                sleep(LATENCY).await;
            }
        };
        if timeout(Duration::from_secs(100), wait).await.is_err() {
            panic!("no {reason}: {:?}", self.host.saved());
        }
    }

    /// Result of the supervisor, which must have undone everything.
    async fn finished(self) -> Result<(), ControllerError> {
        let expected = FakeHost::with_ipv4_and_ipv6();
        let (result, state) = timeout(Duration::from_secs(100), self.supervisor)
            .await
            .expect("the supervisor ends")
            .expect("the supervisor does not panic");
        assert_eq!(state, State::default());
        assert_eq!(self.host.saved(), State::default());
        assert_eq!(self.host.routes(), expected.routes());
        assert_eq!(self.host.interfaces(), expected.interfaces());
        assert_eq!(self.host.name_servers(), Vec::<String>::new());
        result
    }

    fn uses_the_tunnel(&self) -> bool {
        let device = self.host.device_for("9.9.9.9").unwrap_or_default();
        device == interface_name(&policy().session_id)
    }
}

async fn simulate(test: impl Future<Output = ()>) {
    LocalSet::new().run_until(test).await;
}

#[tokio::test(start_paused = true)]
async fn a_session_runs_until_the_user_ends_it() {
    simulate(async {
        let rig = Rig::active().await;
        assert!(rig.uses_the_tunnel());
        assert_eq!(rig.host.device_for(RELAY).as_deref(), Some("eth0"));
        assert_eq!(
            rig.host.saved().message,
            "connected; IPv6 is blocked because this VPN does not carry it"
        );
        rig.status.set(Status {
            sent: 5,
            received: 7,
            connected: true,
        });
        rig.wait_for("traffic", |state| {
            (state.bytes_out, state.bytes_in) == (5, 7) && state.phase == Phase::Active
        })
        .await;
        rig.stop.send_replace(true);
        let behavior = Rc::clone(&rig.behavior);
        rig.finished().await.expect("the user ended it");
        assert!(!behavior.killed.get(), "the relay was told");
    })
    .await;
}

/// The routes, the name servers and the interface must be complete before the worker may use them.
#[tokio::test(start_paused = true)]
async fn the_state_is_active_only_after_the_first_payment() {
    simulate(async {
        let rig = Rig::working();
        rig.status.set(Status::default());
        rig.wait_for("prepared network", |state| {
            let network = state.network.as_ref();
            network.is_some_and(|network| {
                network.phase == crate::controller::state::JournalPhase::Prepared
            })
        })
        .await;
        sleep(Duration::from_secs(20)).await;
        assert_eq!(rig.host.saved().phase, Phase::Starting);
        rig.status.set(CONNECTED);
        rig.wait_for("an active session", |state| state.phase == Phase::Active)
            .await;
        rig.stop.send_replace(true);
        rig.finished().await.expect("the user ended it");

        // A relay that never confirms the payment does not keep the user waiting.
        let rig = Rig::working();
        rig.status.set(Status::default());
        let error = rig.finished().await.expect_err("no payment");
        assert!(error.to_string().contains("first payment"), "{error}");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_session_stays_blocked_until_the_user_ends_it() {
    simulate(async {
        let ends: [(SessionEnd, &str); 2] = [
            (
                SessionEnd::Failed(CircuitError::Connect("simulated".to_owned())),
                "the relay could not be reached: simulated",
            ),
            (SessionEnd::Expired, "the paid time has ended"),
        ];
        for (end, reason) in ends {
            let rig = Rig::active().await;
            rig.end.send(end).expect("running session");
            rig.wait_for("failure", |state| state.phase == Phase::RepairRequired)
                .await;
            let state = rig.host.saved();
            assert!(state.message.starts_with(reason), "{}", state.message);
            assert_eq!(state.worker, None);
            sleep(Duration::from_secs(1_000)).await;
            assert!(rig.uses_the_tunnel(), "nothing leaves outside of it");
            assert_eq!(rig.host.name_servers(), ["1.1.1.1"]);
            assert!(!rig.supervisor.is_finished());
            rig.stop.send_replace(true);
            rig.finished().await.expect("the user ended it");
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_worker_that_ignores_the_end_of_the_ticket_is_stopped() {
    simulate(async {
        let started = Instant::now();
        let rig = Rig::active().await;
        rig.wait_for("the end", |state| state.phase == Phase::RepairRequired)
            .await;
        let elapsed = started.elapsed();
        assert!(
            (Duration::from_secs(65)..Duration::from_secs(67)).contains(&elapsed),
            "{elapsed:?}"
        );
        assert!(
            rig.host
                .saved()
                .message
                .starts_with("the paid time has ended")
        );
        rig.stop.send_replace(true);
        rig.finished().await.expect("the user ended it");
    })
    .await;
}

/// The request to stop may cross any message of the worker. Neither side takes that for an attack,
/// so the worker can always tell the relay.
#[tokio::test(start_paused = true)]
async fn a_stop_at_any_moment_is_orderly() {
    simulate(async {
        let mut active = 0;
        for delay in 0..400 {
            let rig = Rig::working();
            sleep(Duration::from_millis(delay)).await;
            active += u32::from(rig.host.saved().phase == Phase::Active);
            rig.stop.send_replace(true);
            let behavior = Rc::clone(&rig.behavior);
            let relay_was_reached = delay > 60;
            let result = rig.finished().await;
            assert!(result.is_ok(), "stopped after {delay} ms: {result:?}");
            assert!(
                !relay_was_reached || !behavior.killed.get(),
                "killed after {delay} ms"
            );
        }
        assert!((1..400).contains(&active), "{active}");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_silent_worker_ends_the_setup() {
    simulate(async {
        for message in [
            Message::Isolated,
            Message::Ready(RELAY.parse().expect("relay")),
            Message::TunAccepted,
            Message::Started,
        ] {
            let started = Instant::now();
            let behavior = Behavior::default();
            behavior.silent_from.set(Some(message));
            let rig = Rig::start(behavior, Ok(RELAY.parse().expect("relay")));
            let behavior = Rc::clone(&rig.behavior);
            let error = rig.finished().await.expect_err("silent worker");
            assert!(error.to_string().contains("in time"), "{error}");
            assert!(behavior.killed.get(), "{message:?}");
            assert!(started.elapsed() < Duration::from_secs(40), "{message:?}");
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_user_learns_why_the_worker_gave_up() {
    simulate(async {
        let rig = Rig::start(Behavior::default(), Err("the relay refused the ticket"));
        let host = rig.host.clone();
        let error = rig.finished().await.expect_err("no session");
        assert_eq!(error.to_string(), "the relay refused the ticket");
        assert!(host.log().iter().all(|entry| entry.starts_with("save ")));
    })
    .await;
}

/// Nothing that the worker claims can direct root rights to something the ticket does not cover.
#[tokio::test(start_paused = true)]
async fn a_dishonest_worker_changes_nothing_on_the_host() {
    simulate(async {
        let relay: IpAddr = RELAY.parse().expect("relay");
        let mut other_route = policy();
        other_route.excluded_routes = vec!["203.0.113.0/24".parse().expect("network")];
        let mut other_session = policy();
        other_session.session_id[0] ^= 1;
        let mut cases = vec![(Behavior::default(), Ok([1, 1, 1, 1].into()))];
        for forged in [other_route, other_session] {
            let behavior = Behavior::default();
            behavior.forged_policy.replace(Some(forged));
            cases.push((behavior, Ok(relay)));
        }
        let kept_rights = Behavior::default();
        kept_rights.not_isolated.set(true);
        cases.push((kept_rights, Ok(relay)));
        for (index, (behavior, opening)) in cases.into_iter().enumerate() {
            let is_isolated = !behavior.not_isolated.get();
            let rig = Rig::start(behavior, opening);
            let host = rig.host.clone();
            let behavior = Rc::clone(&rig.behavior);
            let result = rig.finished().await;
            assert!(result.is_err(), "case {index}");
            assert_eq!(behavior.payload_delivered.get(), is_isolated);
            assert!(
                host.log().iter().all(|entry| entry.starts_with("save ")),
                "case {index}: {:?}",
                host.log()
            );
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn impossible_numbers_end_the_session() {
    simulate(async {
        let rig = Rig::active().await;
        let traffic = |sent, received| Status {
            sent,
            received,
            connected: true,
        };
        rig.status.set(traffic(10, 10));
        rig.wait_for("traffic", |state| state.bytes_in == 10).await;
        rig.status.set(traffic(10, 9));
        rig.wait_for("failure", |state| state.phase == Phase::RepairRequired)
            .await;
        let state = rig.host.saved();
        assert!(state.message.contains("backwards"), "{}", state.message);
        assert_eq!((state.bytes_out, state.bytes_in), (10, 10));
        rig.stop.send_replace(true);
        rig.finished().await.expect("the user ended it");
    })
    .await;
}

/// The process could still hold the interface. Its identity and the routes stay in the state.
#[tokio::test(start_paused = true)]
async fn a_worker_that_may_be_alive_prevents_the_clean_up() {
    simulate(async {
        let rig = Rig::active().await;
        rig.behavior.unkillable.set(true);
        rig.stop.send_replace(true);
        let (result, state) = rig.supervisor.await.expect("supervisor");
        assert!(result.is_err());
        assert_eq!(state.phase, Phase::RepairRequired);
        assert_eq!(state.worker, Some(worker_process()));
        assert_eq!(rig.host.saved(), state);
        let blocked = |route: &FakeRoute| route.is_marked();
        assert!(rig.host.routes().iter().any(blocked));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_full_disk_does_not_end_a_session() {
    simulate(async {
        let rig = Rig::active().await;
        rig.host.fill_disk(true);
        rig.status.set(Status {
            sent: 5,
            ..CONNECTED
        });
        sleep(Duration::from_secs(10)).await;
        assert_eq!(rig.host.saved().bytes_out, 0);
        rig.host.fill_disk(false);
        rig.wait_for("traffic", |state| state.bytes_out == 5).await;
        assert_eq!(rig.host.saved().phase, Phase::Active);
        rig.stop.send_replace(true);
        rig.finished().await.expect("the user ended it");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_relay_stays_reachable_when_the_host_changes_its_network() {
    simulate(async {
        let rig = Rig::active().await;
        let wireless = FakeRoute::default_via("10.0.0.1", "wlan0", 50);
        rig.host.add_route(wireless.clone());
        sleep(Duration::from_secs(20)).await;
        // The circuit still works, so nothing touches its route.
        assert_eq!(rig.host.device_for(RELAY).as_deref(), Some("eth0"));

        rig.status.set(Status::default());
        rig.wait_for("reconnecting", |state| {
            state.message.starts_with("reconnecting") && state.phase == Phase::Active
        })
        .await;
        assert_eq!(rig.host.device_for(RELAY).as_deref(), Some("wlan0"));

        // The wireless network has gone, and the disk is full: the next change must wait, because
        // nobody could undo a route that is not in the file.
        rig.host.fill_disk(true);
        rig.host.remove_route(&wireless);
        sleep(Duration::from_secs(20)).await;
        assert_eq!(rig.host.device_for(RELAY), None);
        rig.host.fill_disk(false);
        sleep(Duration::from_secs(7)).await;
        assert_eq!(rig.host.device_for(RELAY).as_deref(), Some("eth0"));
        rig.status.set(CONNECTED);
        rig.wait_for("a new circuit", |state| {
            state.message.starts_with("connected;")
        })
        .await;
        rig.stop.send_replace(true);
        rig.finished().await.expect("the user ended it");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_uncertain_command_ends_an_active_session() {
    simulate(async {
        let rig = Rig::active().await;
        rig.host.lose_custody();
        rig.status.set(Status::default());
        rig.wait_for("failure", |state| state.phase == Phase::RepairRequired)
            .await;
        rig.stop.send_replace(true);
        let (result, state) = rig.supervisor.await.expect("supervisor");
        assert!(matches!(result, Err(ControllerError::CommandCustody(_))));
        assert_eq!(state.phase, Phase::RepairRequired);
        assert_eq!(rig.host.saved(), state);
    })
    .await;
}

/// Other software of the host can remove routes that it does not know. Without the block and tunnel
/// routes, traffic would leave outside the tunnel although the state says "connected".
#[tokio::test(start_paused = true)]
async fn routes_that_vanish_during_a_session_come_back() {
    simulate(async {
        let rig = Rig::active().await;
        let tunnel = interface_name(&policy().session_id);
        let own: Vec<_> = rig
            .host
            .routes()
            .into_iter()
            .filter(|route| route.is_marked() || route.uses(&tunnel))
            .collect();
        for route in &own {
            rig.host.remove_route(route);
        }
        assert!(!rig.uses_the_tunnel());
        sleep(Duration::from_secs(7)).await;
        let routes = rig.host.routes();
        assert!(own.iter().all(|route| routes.contains(route)));
        assert!(rig.uses_the_tunnel());
        assert_eq!(rig.host.saved().phase, Phase::Active);

        // Somebody else insists on one of them, so the session cannot keep its promise.
        let block = own.iter().find(|route| route.is_block()).expect("block");
        rig.host.remove_route(block);
        let foreign = block.owned_by_the_host();
        rig.host.add_route(foreign.clone());
        rig.wait_for("failure", |state| state.phase == Phase::RepairRequired)
            .await;
        assert_eq!(rig.host.saved().worker, None);
        rig.host.remove_route(&foreign);
        rig.stop.send_replace(true);
        rig.finished().await.expect("the user ended it");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_interface_that_the_worker_made_persistent_does_not_stay() {
    simulate(async {
        let rig = Rig::active().await;
        let interface = interface_name(&policy().session_id);
        rig.host.make_persistent(&interface);
        let host = rig.host.clone();
        rig.stop.send_replace(true);
        rig.finished().await.expect("the user ended it");
        // It was gone with the last descriptor. Only a repair has to delete it.
        let deletion = format!("ip link delete dev {interface}");
        assert!(!host.log().contains(&deletion));
    })
    .await;
}
