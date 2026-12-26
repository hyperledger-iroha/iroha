//! The part of a session that has root rights: the interface, the routes and the saved state.
//!
//! The network worker talks to the relay and is not trusted. The supervisor checks what the worker
//! reports against the signed ticket, limits how long each step may take, and always ends the
//! worker before it undoes the changes of the host.

use std::{net::IpAddr, time::Duration};

use tokio::{
    sync::watch,
    time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until, timeout},
};
use zeroize::Zeroizing;

use crate::controller::{
    clock::TicketDeadline,
    error::{ControllerError, explain, refused},
    ipc::{Message, Progress, Status},
    issuer::IssuerKey,
    network::{Host, RouteFollower, clean_up, prepare},
    policy::SessionPolicy,
    relay_address::RelayAddress,
    state::{Phase, SessionBinding, State},
    status,
};

/// Limit of each step of the worker. Reaching the relay is the longest one.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// Limit for all changes of the host network together.
const PREPARATION_TIMEOUT: Duration = Duration::from_secs(45);
/// Time for the worker to tell the relay that the session is over.
const WORKER_STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// The worker ends an expired session itself. The supervisor waits a little longer.
const EXPIRY_GRACE: Duration = Duration::from_secs(5);
const STATE_INTERVAL: Duration = Duration::from_secs(1);
/// How often the routes of the session are compared with those of the host.
const FOLLOW_INTERVAL: Duration = Duration::from_secs(5);
/// Far more than the worker sends within one state interval.
const MAX_MESSAGES_PER_INTERVAL: u32 = 64;

/// The process of the network worker.
pub(crate) trait Worker<D> {
    /// Next message, or `None` when the worker has closed the connection.
    async fn receive(&mut self) -> Result<Option<Message>, ControllerError>;

    /// Session parameters, or `None` when the worker has closed the connection. Only their form
    /// has been checked.
    async fn receive_plan(&mut self) -> Result<Option<SessionPolicy>, ControllerError>;

    /// Send a message, together with the interface if there is one.
    async fn send(&mut self, message: Message, device: Option<&D>) -> Result<(), ControllerError>;

    /// Hand over the connect payload, which contains the credentials of the session.
    fn deliver(&mut self, payload: Zeroizing<Vec<u8>>) -> Result<(), ControllerError>;

    /// Fail unless the process has given up every right for good.
    fn check_isolation(&mut self) -> Result<(), ControllerError>;

    fn is_running(&mut self) -> Result<bool, ControllerError>;

    /// End the process if necessary, and return what it reported about a failure. An error means
    /// that the process may still exist and hold the interface.
    async fn end(&mut self) -> Result<Option<String>, ControllerError>;
}

/// Why a session is over.
#[derive(Debug)]
enum End {
    /// The user wants it.
    Requested,
    /// The worker has left. Its report says why.
    WorkerGone,
    Failed(ControllerError),
}

impl From<ControllerError> for End {
    fn from(error: ControllerError) -> Self {
        Self::Failed(error)
    }
}

fn failed<T>(reason: impl Into<String>) -> Result<T, End> {
    refused(reason).map_err(End::Failed)
}

struct Supervisor<'a, H: Host, W> {
    host: &'a mut H,
    worker: &'a mut W,
    state: &'a mut State,
    stop: watch::Receiver<bool>,
    progress: Progress,
    device: Option<H::Device>,
    follower: Option<RouteFollower>,
    connected: bool,
    /// Why the exempt routes could not follow the host.
    route_problem: Option<String>,
    messages: u32,
}

/// Run one session with a worker that has just been started, and undo everything at the end.
///
/// A session that ends on its own after it was active stays blocked until the user ends it.
pub(crate) async fn supervise<H: Host, W: Worker<H::Device>>(
    host: &mut H,
    worker: &mut W,
    state: &mut State,
    issuer: &IssuerKey,
    payload: Zeroizing<Vec<u8>>,
    stop: watch::Receiver<bool>,
) -> Result<(), ControllerError> {
    let mut supervisor = Supervisor {
        host,
        worker,
        state,
        stop,
        progress: Progress::Launched,
        device: None,
        follower: None,
        connected: false,
        route_problem: None,
        messages: 0,
    };
    let end = match supervisor.set_up(issuer, payload).await {
        Ok(deadline) => supervisor.keep_up(deadline).await,
        Err(end) => end,
    };
    supervisor.finish(end).await
}

/// Wait for a request to stop. Losing the sender counts as one.
async fn stop_requested(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

impl<H: Host, W: Worker<H::Device>> Supervisor<'_, H, W> {
    async fn set_up(
        &mut self,
        issuer: &IssuerKey,
        payload: Zeroizing<Vec<u8>>,
    ) -> Result<TicketDeadline, End> {
        self.next().await?;
        // The credentials must not reach a process that could still use root rights.
        self.worker.check_isolation()?;
        self.worker.deliver(payload)?;
        let policy = tokio::select! {
            biased;
            () = stop_requested(&mut self.stop) => return Err(End::Requested),
            policy = self.worker.receive_plan() => policy?.ok_or(End::WorkerGone)?,
            () = sleep(STEP_TIMEOUT) => return failed("the connect payload was not checked in time"),
        };
        let ticket = policy.authenticate(issuer, self.host.now_ms()?)?;
        let deadline = TicketDeadline::new(ticket.expires_at_ms, || self.host.now_ms())?;
        let relay_address = RelayAddress::parse(&policy.pins.endpoint)?;
        self.state.session = Some(SessionBinding {
            session_id: policy.session_id,
            relay_endpoint: policy.pins.endpoint.clone(),
            ticket_expires_at_ms: ticket.expires_at_ms,
        });
        self.host.save(self.state)?;

        let Message::Ready(relay) = self.next().await? else {
            return Err(self.out_of_order());
        };
        if !relay_address.allows(relay) {
            return failed(format!(
                "the network worker reached {relay}, which is not an address of the relay"
            ));
        }
        self.prepare_network(&policy, relay, deadline)?;
        self.send(Message::Tun).await?;
        self.next().await?;
        self.send(Message::Start).await?;
        self.next().await?;
        match timeout(STEP_TIMEOUT, self.first_payment()).await {
            Ok(result) => result?,
            Err(_) => return failed("the first payment could not be sent in time"),
        }
        deadline.check(self.host.now_ms()?)?;
        // The state in memory changes only with the file. A failure still belongs to the setup.
        let mut active = self.state.clone();
        active.phase = Phase::Active;
        self.host.save(&active)?;
        *self.state = active;
        Ok(deadline)
    }

    /// Wait until the relay has accepted the ticket and the worker has sent the first voucher.
    async fn first_payment(&mut self) -> Result<(), End> {
        while !self.connected {
            let Message::Status(status) = self.next().await? else {
                return Err(self.out_of_order());
            };
            self.observe(status)?;
        }
        Ok(())
    }

    /// Next message in the course of the setup.
    async fn next(&mut self) -> Result<Message, End> {
        let message = tokio::select! {
            biased;
            () = stop_requested(&mut self.stop) => return Err(End::Requested),
            message = self.worker.receive() => message?,
            () = sleep(STEP_TIMEOUT) => {
                let step = self.progress;
                return failed(format!("the network worker did not answer in time ({step:?})"));
            }
        };
        let message = message.ok_or(End::WorkerGone)?;
        self.progress.advance(&message)?;
        Ok(message)
    }

    /// The protocol table has allowed a message that the caller did not expect.
    fn out_of_order(&self) -> End {
        End::Failed(ControllerError::State(format!(
            "the network worker sent a message at the wrong time ({:?})",
            self.progress
        )))
    }

    async fn send(&mut self, message: Message) -> Result<(), ControllerError> {
        self.progress.advance(&message)?;
        let device = match message {
            Message::Tun => self.device.as_ref(),
            _ => None,
        };
        self.worker.send(message, device).await
    }

    fn prepare_network(
        &mut self,
        policy: &SessionPolicy,
        relay: IpAddr,
        deadline: TicketDeadline,
    ) -> Result<(), ControllerError> {
        let limit = deadline.instant().min(Instant::now() + PREPARATION_TIMEOUT);
        let worker = &mut *self.worker;
        let mut check = || -> Result<(), ControllerError> {
            if Instant::now() >= limit {
                refused("setting up the network took too long")
            } else if !worker.is_running()? {
                refused("the network worker ended during the setup")
            } else {
                Ok(())
            }
        };
        let (device, follower) = prepare(self.host, self.state, policy, relay, &mut check)?;
        self.device = Some(device);
        self.follower = Some(follower);
        Ok(())
    }

    /// Take over the numbers of the worker.
    fn observe(&mut self, status: Status) -> Result<(), ControllerError> {
        self.messages += 1;
        if self.messages > MAX_MESSAGES_PER_INTERVAL {
            return refused("the network worker sends too many messages");
        }
        if status.sent < self.state.bytes_out || status.received < self.state.bytes_in {
            return refused("the traffic counters of the network worker went backwards");
        }
        self.state.bytes_out = status.sent;
        self.state.bytes_in = status.received;
        self.connected = status.connected;
        self.describe();
        Ok(())
    }

    fn describe(&mut self) {
        let blocked = self.state.network.as_ref();
        let blocked = blocked.and_then(|network| network.blocked_family);
        self.state.message = status::message(self.connected, blocked);
        if let Some(problem) = &self.route_problem {
            self.state.message.push_str("; ");
            self.state.message.push_str(problem);
        }
    }

    /// Watch an active session until something ends it.
    async fn keep_up(&mut self, deadline: TicketDeadline) -> End {
        let mut expired = std::pin::pin!(sleep_until(deadline.instant() + EXPIRY_GRACE));
        let mut tick = interval_at(Instant::now() + STATE_INTERVAL, STATE_INTERVAL);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut saved = self.state.clone();
        let mut checked = (Instant::now(), self.connected);
        self.messages = 0;
        loop {
            let message = tokio::select! {
                biased;
                () = stop_requested(&mut self.stop) => return End::Requested,
                () = &mut expired => {
                    let error = ControllerError::State("the paid time has ended".to_owned());
                    return End::Failed(error);
                }
                _ = tick.tick() => None,
                message = self.worker.receive() => Some(message),
            };
            let result = match message {
                None => {
                    self.messages = 0;
                    self.check_routes(&mut checked)
                }
                Some(Ok(None)) => return End::WorkerGone,
                Some(Ok(Some(message))) => self.progress.advance(&message).and_then(|()| {
                    match message {
                        Message::Status(status) => self.observe(status),
                        // The protocol table allows nothing else here.
                        _ => Ok(()),
                    }
                }),
                Some(Err(error)) => Err(error),
            };
            if let Err(error) = result {
                return End::Failed(error);
            }
            // The numbers can wait when the disk is full. The routes in the file are right anyway.
            if self.messages == 0 && *self.state != saved && self.host.save(self.state).is_ok() {
                saved = self.state.clone();
            }
        }
    }

    /// Compare the routes with those of the host at every interval, and at once when the circuit
    /// was lost, because the host may have moved to another network, or has returned. `last` is
    /// the time of the last check and whether there was a circuit.
    fn check_routes(&mut self, last: &mut (Instant, bool)) -> Result<(), ControllerError> {
        let now = Instant::now();
        let (checked, connected) = *last;
        if connected == self.connected && now < checked + FOLLOW_INTERVAL {
            return Ok(());
        }
        *last = (now, self.connected);
        let Some(follower) = &self.follower else {
            return Ok(());
        };
        follower.restore(self.host, self.state)?;
        self.route_problem = match follower.follow(self.host, self.state, self.connected) {
            Ok(()) => None,
            Err(error @ ControllerError::CommandCustody(_)) => return Err(error),
            // The networks concerned are blocked until a later attempt succeeds.
            Err(error) => Some(error.to_string()),
        };
        self.describe();
        Ok(())
    }

    async fn finish(mut self, end: End) -> Result<(), ControllerError> {
        let was_active = self.state.phase == Phase::Active;
        let report = match self.end_worker(&end).await {
            Ok(report) => report,
            Err(error) => {
                // The process could still hold the interface, so the routes must stay. The next
                // action of the user ends it by the identity in the state.
                if self.state.session.is_some() {
                    self.state.require_repair(&error.to_string());
                } else {
                    self.state.message = error.to_string();
                }
                self.host.save(self.state)?;
                return Err(error);
            }
        };
        self.state.worker = None;
        if let Some(device) = &self.device {
            // The interface must disappear with this process. `clean_up` deletes it if it does not.
            let _ = self.host.end_persistence(device);
        }
        let reason = match end {
            End::Requested => None,
            End::WorkerGone => Some(explain(None, "the network worker", report)),
            End::Failed(error) => Some(explain(Some(error), "the network worker", report)),
        };
        if was_active && let Some(reason) = &reason {
            self.state.require_repair(&reason.to_string());
            // Without the new text, the missing worker still shows that the session is over.
            let _ = self.host.save(self.state);
            // The interface stays as well. Its name servers keep queries away from a resolver in
            // the local network, whose own route wins over the block routes.
            stop_requested(&mut self.stop).await;
        }
        self.device = None;
        match (clean_up(self.host, self.state), reason) {
            (Ok(()), Some(reason)) if !was_active => Err(reason),
            (Ok(()), _) => Ok(()),
            (Err(error), Some(reason)) if !was_active => {
                refused(format!("{reason}; undoing the setup failed: {error}"))
            }
            (Err(error), _) => Err(error),
        }
    }

    /// End the worker and keep its last numbers.
    async fn end_worker(&mut self, end: &End) -> Result<Option<String>, ControllerError> {
        if !matches!(end, End::WorkerGone) {
            // The relay settles at once if the worker can still tell it. Any problem only means
            // that the process is killed.
            let _ = timeout(WORKER_STOP_TIMEOUT, self.stop_worker()).await;
        }
        self.worker.end().await
    }

    async fn stop_worker(&mut self) -> Result<(), ControllerError> {
        self.progress.advance(&Message::Stop)?;
        self.worker.send(Message::Stop, None).await?;
        self.messages = 0;
        while let Some(message) = self.worker.receive().await? {
            self.progress.advance(&message)?;
            if let Message::Status(status) = message {
                self.observe(status)?;
            }
        }
        Ok(())
    }
}
