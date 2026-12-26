//! The process of the network worker, seen from both sides.
//!
//! Its standard input is the connect payload, its standard output is the connection to the
//! supervisor, and its standard error is the reason why it failed.

use std::{
    fs, io,
    io::Read as _,
    os::{
        fd::{AsFd as _, OwnedFd},
        unix::{fs::MetadataExt as _, process::CommandExt as _},
    },
    path::Path,
    process::{ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

use sora_vpn_helper::{
    payment::{CreditCaps, Payer},
    quic::QuicConnector,
    session::Session,
};
use zeroize::Zeroizing;

use crate::controller::{
    caller::{Caller, WORKER_GID, WORKER_UID},
    cli::RUN_NETWORK_WORKER,
    clock::unix_now_ms,
    error::{ControllerError, refused},
    input::{INPUT_TIMEOUT, read_payload, write_until},
    ipc::{Message, Progress},
    ipc_socket::{Peer, Socket, creator, pair},
    issuer::{ISSUER_KEY_PATH, IssuerKey},
    network::interface_name,
    payload::ConnectRequest,
    policy::SessionPolicy,
    privilege::isolate,
    process::{EXECUTABLE, OwnChild},
    procfs::check_isolation,
    state::ProcessIdentity,
    supervisor::Worker,
    tun::TunDevice,
    worker::{SupervisorLink, serve, start},
};

/// Time in which a worker that has nothing more to do ends without being killed.
const EXIT_TIMEOUT: Duration = Duration::from_secs(1);

/// The worker as the supervisor sees it.
pub(crate) struct WorkerProcess {
    process: OwnChild,
    socket: Socket,
    input: Option<ChildStdin>,
}

impl WorkerProcess {
    /// Start a worker. This needs a runtime.
    pub(crate) fn launch() -> Result<Self, ControllerError> {
        let (end, worker_end) = pair()?;
        let mut command = Command::new(EXECUTABLE);
        command
            .arg(RUN_NETWORK_WORKER)
            .env_clear()
            // Ctrl-C reaches the supervisor, which gives the worker time to inform the relay.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(worker_end)
            .stderr(Stdio::piped());
        let mut process = OwnChild::spawn(&mut command)?;
        // The command still has the other end, which must close with the worker.
        drop(command);
        let peer = Peer {
            pid: process.identity().pid,
            uid: WORKER_UID,
            gid: WORKER_GID,
        };
        Ok(Self {
            input: Some(process.take_input()?),
            socket: Socket::new(end, peer)?,
            process,
        })
    }

    pub(crate) const fn identity(&self) -> &ProcessIdentity {
        self.process.identity()
    }
}

impl Worker<OwnedFd> for WorkerProcess {
    async fn receive(&mut self) -> Result<Option<Message>, ControllerError> {
        Ok(match self.socket.receive().await? {
            Some((Message::Tun, _)) => return refused("the network worker sent an interface"),
            Some((message, _)) => Some(message),
            None => None,
        })
    }

    async fn receive_plan(&mut self) -> Result<Option<SessionPolicy>, ControllerError> {
        self.socket.receive_plan().await
    }

    async fn send(
        &mut self,
        message: Message,
        device: Option<&OwnedFd>,
    ) -> Result<(), ControllerError> {
        let device = device.map(OwnedFd::as_fd);
        self.socket.send(message, device).await
    }

    fn deliver(&mut self, payload: Zeroizing<Vec<u8>>) -> Result<(), ControllerError> {
        let Some(input) = self.input.take() else {
            return refused("the network worker already has a connect payload");
        };
        let deadline = Instant::now() + INPUT_TIMEOUT;
        write_until(&input, &payload, deadline, "the connect payload")
    }

    fn check_isolation(&mut self) -> Result<(), ControllerError> {
        // The worker is not reaped yet, so its number is still its own.
        let mut file = fs::File::open(format!("/proc/{}/status", self.identity().pid))?;
        // The kernel gives this file to root when other programs with the same user must not look
        // into the process. The directory above always belongs to that user.
        let owner = file.metadata()?;
        if (owner.uid(), owner.gid()) != (0, 0) {
            return refused("the network worker is not protected against other programs");
        }
        let mut status = String::new();
        file.read_to_string(&mut status)?;
        check_isolation(&status)
    }

    fn is_running(&mut self) -> Result<bool, ControllerError> {
        Ok(!self.process.has_ended()?)
    }

    async fn end(&mut self) -> Result<Option<String>, ControllerError> {
        self.input = None;
        // Nothing else is going on in the supervisor at this time, so it may block.
        self.process.end(EXIT_TIMEOUT)
    }
}

/// The supervisor as the worker sees it.
struct Link {
    socket: Socket,
    interface: Option<OwnedFd>,
}

impl SupervisorLink for Link {
    type Device = TunDevice;

    async fn send(&mut self, message: Message) -> Result<(), ControllerError> {
        self.socket.send(message, None).await
    }

    async fn send_plan(&mut self, policy: &SessionPolicy) -> Result<(), ControllerError> {
        self.socket.send_plan(policy).await
    }

    async fn receive(&mut self) -> Result<Message, ControllerError> {
        let Some((message, interface)) = self.socket.receive().await? else {
            return refused("the VPN supervisor ended");
        };
        if interface.is_some() {
            self.interface = interface;
        }
        Ok(message)
    }

    fn take_device(&mut self, session_id: &[u8; 16]) -> Result<TunDevice, ControllerError> {
        match self.interface.take() {
            Some(interface) => TunDevice::adopt(interface, &interface_name(session_id)),
            None => refused("the supervisor has not sent an interface"),
        }
    }
}

/// Main function of the worker.
pub(crate) fn run() -> Result<(), ControllerError> {
    let caller = Caller::current()?;
    let socket = io::stdout().as_fd().try_clone_to_owned()?;
    let creator = creator(&socket).ok();
    let parent = nix::unistd::getppid().as_raw().unsigned_abs();
    if creator.is_none_or(|creator| (creator.pid, creator.uid) != (parent, 0)) {
        return refused("only the VPN supervisor can start a network worker");
    }
    let issuer = IssuerKey::load(Path::new(ISSUER_KEY_PATH))?;
    // The runtime creates a pair of local sockets for signals, which is forbidden afterwards. It
    // starts no thread.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    isolate(parent)?;

    // The kernel puts the real user of the sender into a message, which is the caller here.
    let supervisor = Peer {
        pid: parent,
        uid: caller.uid,
        gid: caller.gid,
    };
    let result = runtime.block_on(run_session(socket, supervisor, &issuer));
    // Nobody needs the result of a name lookup that still runs.
    runtime.shutdown_background();
    result
}

async fn run_session(
    socket: OwnedFd,
    supervisor: Peer,
    issuer: &IssuerKey,
) -> Result<(), ControllerError> {
    let mut link = Link {
        socket: Socket::new(socket, supervisor)?,
        interface: None,
    };
    let mut progress = Progress::Launched;
    let payload = async { read_payload() };
    let request = start(&mut link, &mut progress, issuer, unix_now_ms()?, payload).await?;
    let ConnectRequest {
        policy,
        relay,
        metering_seed,
    } = request;
    let ticket = policy.authenticate(issuer, unix_now_ms()?)?;
    let open = async {
        // A clock before 1970 has already ended the session above.
        let now_ms = || unix_now_ms().unwrap_or(u64::MAX);
        let address = relay.resolve().await?;
        let connector = QuicConnector::shipping(policy.pins.clone(), address, now_ms)?;
        let caps = CreditCaps::default();
        let payer = Payer::new(&metering_seed, ticket, policy.ticket_frame.clone(), caps)?;
        let session = Session::open(connector, payer, policy.padding_budget_ms, now_ms).await?;
        Ok::<_, ControllerError>((address.ip(), session))
    };
    serve(&mut link, &mut progress, &policy.session_id, open).await
}
