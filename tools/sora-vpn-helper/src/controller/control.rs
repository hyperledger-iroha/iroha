//! The actions of the user, and the main function of the supervisor.

use std::{
    io,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use sora_vpn_helper::quic::ensure_qualified_transport;
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::watch,
};
use zeroize::Zeroizing;

use crate::controller::{
    caller::Caller,
    cli::RUN_TUNNEL,
    clock::unix_now_ms,
    command,
    command_group::CommandGroup,
    error::{ControllerError, explain, refused},
    hex_text::parse_session_id,
    input::{INPUT_TIMEOUT, read_payload, write_until},
    issuer::{ISSUER_KEY_PATH, IssuerKey},
    network::{REQUIRED_PROGRAMS, clean_up},
    process::{EXECUTABLE, OwnChild, identify, is_alive, terminate},
    resolver::{RESOLVER_CONFIG_PATH, check_resolver_config},
    state::State,
    status::render,
    store::Store,
    supervisor::supervise,
    system_host::SystemHost,
    worker_process::WorkerProcess,
};

/// More than all steps of the supervisor together may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Time for the supervisor to say goodbye to the relay and to undo its changes.
const SUPERVISOR_GRACE: Duration = Duration::from_secs(10);
/// A worker without a supervisor has nothing left to do.
const WORKER_GRACE: Duration = Duration::from_secs(1);

/// Check that a session could be started.
pub(crate) fn install_check() -> Result<(), ControllerError> {
    Caller::current()?;
    check_installation()?;
    print(&State::default())
}

fn check_installation() -> Result<(), ControllerError> {
    IssuerKey::load(Path::new(ISSUER_KEY_PATH))?;
    for program in REQUIRED_PROGRAMS {
        if !command::is_available(program) {
            return refused(format!("the VPN needs the program {program}"));
        }
    }
    check_resolver_config(Path::new(RESOLVER_CONFIG_PATH))?;
    CommandGroup::open()?;
    // Without this, nothing should ask for credentials or change the host.
    Ok(ensure_qualified_transport()?)
}

pub(crate) fn status() -> Result<(), ControllerError> {
    let caller = Caller::current()?;
    let state = current(&Store::system())?;
    state.authorize_owner(caller.uid)?;
    print(&state)
}

/// Start a session and wait until it carries packets.
pub(crate) fn connect() -> Result<(), ControllerError> {
    let caller = Caller::current()?;
    check_installation()?;
    let store = Store::system();
    // Another user learns this before handing over the credentials.
    store.load()?.authorize_owner(caller.uid)?;
    let payload = read_payload()?;
    let _lock = store.lock()?;
    let mut host = SystemHost { store };
    host.store.load()?.authorize_owner(caller.uid)?;
    end_session(&mut host)?;

    let mut supervisor = OwnChild::spawn(
        Command::new(EXECUTABLE)
            .arg(RUN_TUNNEL)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped()),
    )?;
    let error = match start_session(&host.store, &mut supervisor, caller, payload) {
        Ok(Some(state)) => {
            supervisor.release();
            return print(&state);
        }
        Ok(None) => None,
        Err(error) => Some(error),
    };
    // This also lets the supervisor end in good order if it still runs.
    let undone = end_session(&mut host);
    let report = supervisor.end(Duration::ZERO)?;
    let error = explain(error, "the VPN supervisor", report);
    match undone {
        Ok(()) => Err(error),
        Err(problem) => refused(format!("{error}; undoing the setup failed: {problem}")),
    }
}

/// Hand the session over to the supervisor and wait. The result is `None` if it ended.
fn start_session(
    store: &Store,
    supervisor: &mut OwnChild,
    caller: Caller,
    payload: Zeroizing<Vec<u8>>,
) -> Result<Option<State>, ControllerError> {
    let identity = supervisor.identity().clone();
    // The supervisor changes nothing before it has found this record of itself.
    store.save(&State::starting(caller.uid, identity.clone()))?;
    let input = supervisor.take_input()?;
    let deadline = Instant::now() + INPUT_TIMEOUT;
    write_until(&input, &payload, deadline, "the connect payload")?;
    drop((input, payload));
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    while !supervisor.has_ended()? {
        let state = current(store)?;
        if state.is_set_up_by(&identity) {
            return Ok(Some(state));
        }
        if Instant::now() >= deadline {
            return refused("the VPN was not ready in time");
        }
        thread::sleep(POLL_INTERVAL);
    }
    Ok(None)
}

/// End a session of the caller. This also repairs the network after a crash.
pub(crate) fn disconnect(session_id: &str) -> Result<(), ControllerError> {
    let caller = Caller::current()?;
    let session_id = parse_session_id(session_id)?;
    let store = Store::system();
    let _lock = store.lock()?;
    let mut host = SystemHost { store };
    host.store
        .load()?
        .authorize_session(caller.uid, session_id)?;
    end_session(&mut host)?;
    print(&host.store.load()?)
}

/// End the processes of the saved session, whatever they are doing, and undo its changes.
fn end_session(host: &mut SystemHost) -> Result<(), ControllerError> {
    if let Some(supervisor) = host.store.load()?.supervisor {
        terminate(&supervisor, SUPERVISOR_GRACE)?;
    }
    // A killed supervisor could have left a command behind.
    CommandGroup::open()?.end_all()?;
    // The supervisor may have changed the state until its end.
    let mut state = host.store.load()?;
    if let Some(worker) = &state.worker {
        terminate(worker, WORKER_GRACE)?;
    }
    state.supervisor = None;
    state.worker = None;
    clean_up(host, &mut state)
}

/// Saved state, corrected by what really runs.
fn current(store: &Store) -> Result<State, ControllerError> {
    let mut state = store.load()?;
    state.refresh(unix_now_ms()?, is_alive)?;
    Ok(state)
}

fn print(state: &State) -> Result<(), ControllerError> {
    let mut text = render(state)?;
    text.push('\n');
    Ok(io::stdout().write_all(text.as_bytes())?)
}

/// Main function of the supervisor.
pub(crate) fn run_tunnel() -> Result<(), ControllerError> {
    let caller = Caller::current()?;
    let payload = read_payload()?;
    let mut host = SystemHost {
        store: Store::system(),
    };
    let mut state = host.store.load()?;
    // `connect` has written this and holds the lock.
    if state != State::starting(caller.uid, identify(std::process::id())?) {
        return refused("only `connect` can start a VPN supervisor");
    }
    let issuer = IssuerKey::load(Path::new(ISSUER_KEY_PATH))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let stop = stop_signal()?;
        let mut worker = WorkerProcess::launch()?;
        state.worker = Some(worker.identity().clone());
        host.store.save(&state)?;
        supervise(&mut host, &mut worker, &mut state, &issuer, payload, stop).await
    })
}

/// Turn the signals that ask a process to end into a request to stop.
fn stop_signal() -> Result<watch::Receiver<bool>, ControllerError> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hang_up = signal(SignalKind::hangup())?;
    let (stop, requested) = watch::channel(false);
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
            _ = hang_up.recv() => {}
        }
        stop.send_replace(true);
    });
    Ok(requested)
}
