//! The part of a session that needs no rights: reaching the relay, paying it and carrying packets.

use std::{net::IpAddr, time::Duration};

use sora_vpn_helper::{
    session::{Connector, Session, SessionEnd},
    tunnel::PacketDevice,
};
use tokio::{sync::watch, time::Instant};
use zeroize::Zeroizing;

use crate::controller::{
    error::{ControllerError, refused},
    ipc::{Message, Progress, Status},
    issuer::IssuerKey,
    payload::ConnectRequest,
    policy::SessionPolicy,
};

/// How often the counters go to the supervisor. A lost or new circuit is reported sooner.
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Connection to the supervisor.
pub(crate) trait SupervisorLink {
    type Device: PacketDevice;

    async fn send(&mut self, message: Message) -> Result<(), ControllerError>;

    async fn send_plan(&mut self, policy: &SessionPolicy) -> Result<(), ControllerError>;

    async fn receive(&mut self) -> Result<Message, ControllerError>;

    /// Take over the interface that came with [`Message::Tun`], after checking that it is the one
    /// of this session.
    fn take_device(&mut self, session_id: &[u8; 16]) -> Result<Self::Device, ControllerError>;
}

/// Session that the relay has accepted.
pub(crate) trait PaidSession {
    /// Way to read the progress while the session runs.
    fn progress(&self) -> Box<dyn Fn() -> Status>;

    /// Carry the packets of the device until the session is over or a stop is requested.
    async fn carry<D: PacketDevice>(self, device: &D, stop: watch::Receiver<bool>) -> SessionEnd;
}

impl<C: Connector, N: Fn() -> u64> PaidSession for Session<C, N> {
    fn progress(&self) -> Box<dyn Fn() -> Status> {
        let status = self.status();
        Box::new(move || {
            let (sent, received) = status.traffic();
            Status {
                sent,
                received,
                connected: status.connected(),
            }
        })
    }

    async fn carry<D: PacketDevice>(self, device: &D, stop: watch::Receiver<bool>) -> SessionEnd {
        self.run(device, stop).await
    }
}

/// Announce the isolation, then receive the credentials and tell the supervisor what they permit.
pub(crate) async fn start<L: SupervisorLink>(
    link: &mut L,
    progress: &mut Progress,
    issuer: &IssuerKey,
    now_ms: u64,
    payload: impl Future<Output = Result<Zeroizing<Vec<u8>>, ControllerError>>,
) -> Result<ConnectRequest, ControllerError> {
    send(link, progress, Message::Isolated).await?;
    let request = ConnectRequest::parse(&payload.await?)?;
    request.policy.authenticate(issuer, now_ms)?;
    link.send_plan(&request.policy).await?;
    Ok(request)
}

/// Open the session, take over the interface and run until either side ends it.
pub(crate) async fn serve<L: SupervisorLink, S: PaidSession>(
    link: &mut L,
    progress: &mut Progress,
    session_id: &[u8; 16],
    open: impl Future<Output = Result<(IpAddr, S), ControllerError>>,
) -> Result<(), ControllerError> {
    let (relay, session) = tokio::select! {
        biased;
        message = receive(link, progress) => return expect_stop(message?),
        opened = open => opened?,
    };
    send(link, progress, Message::Ready(relay)).await?;
    match receive(link, progress).await? {
        Message::Tun => {}
        message => return expect_stop(message),
    }
    let device = link.take_device(session_id)?;
    send(link, progress, Message::TunAccepted).await?;
    match receive(link, progress).await? {
        Message::Start => {}
        message => return expect_stop(message),
    }
    send(link, progress, Message::Started).await?;

    let status = session.progress();
    let (stop, stopped) = watch::channel(false);
    let mut running = std::pin::pin!(session.carry(&device, stopped));
    let mut poll = tokio::time::interval(STATUS_POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut reported: Option<(Status, Instant)> = None;
    let end = loop {
        tokio::select! {
            biased;
            end = &mut running => break end,
            // The supervisor sends nothing after its request to stop.
            message = receive(link, progress), if !*stop.borrow() => {
                expect_stop(message?)?;
                stop.send_replace(true);
            }
            now = poll.tick() => {
                let status = status();
                let is_due = reported.is_none_or(|(last, time)| {
                    last.connected != status.connected || now >= time + STATUS_INTERVAL
                });
                if is_due {
                    send(link, progress, Message::Status(status)).await?;
                    reported = Some((status, now));
                }
            }
        }
    };
    send(link, progress, Message::Status(status())).await?;
    match end {
        SessionEnd::Stopped => Ok(()),
        SessionEnd::Expired => refused("the paid time has ended"),
        SessionEnd::Failed(error) => Err(error.into()),
    }
}

async fn send<L: SupervisorLink>(
    link: &mut L,
    progress: &mut Progress,
    message: Message,
) -> Result<(), ControllerError> {
    progress.advance(&message)?;
    link.send(message).await
}

async fn receive<L: SupervisorLink>(
    link: &mut L,
    progress: &mut Progress,
) -> Result<Message, ControllerError> {
    let message = link.receive().await?;
    progress.advance(&message)?;
    Ok(message)
}

fn expect_stop(message: Message) -> Result<(), ControllerError> {
    match message {
        Message::Stop => Ok(()),
        message => refused(format!("unexpected message of the supervisor: {message:?}")),
    }
}
