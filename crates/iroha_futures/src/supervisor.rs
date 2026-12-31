//! Lightweight supervisor for tokio tasks.
//!
//! What it does:
//!
//! - Monitors multiple children (as spawned [`JoinHandle`])
//! - Provides a single shutdown signal for everything
//! - Supports graceful shutdown timeout before aborting a child (via [`OnShutdown`])
//! - If a child panics, initiates shutdown and exits with an error
//! - If a child exits before shutdown signal, also initiates shutdown and exits with an error.
//!   Note: this might not be always the desirable behaviour, but _currently_ there are no other
//!   cases in Iroha.
//!   This behaviour could be easily extended to support refined strategies.
//! - Cancels monitored Tokio tasks if the supervisor or its running future is dropped.
//! - Logs children's lifecycle
//!
//! What it doesn't:
//!
//! - Doesn't support restarting child.
//!   To implement that, we need a formal actor system, i.e. actors with a unified lifecycle,
//!   messaging system, and, most importantly, address registry
//!   (for reference, see [Registry - Elixir](https://hexdocs.pm/elixir/1.17.0-rc.1/Registry.html)).
use error_stack::Report;
use iroha_logger::{Instrument, prelude::Span};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    task::{AbortHandle, JoinHandle, JoinSet},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
/// Supervisor for tokio tasks.
#[derive(Debug, Default)]
pub struct Supervisor {
    children: Vec<Child>,
    shutdown_signal: ShutdownSignal,
}
impl Supervisor {
    /// Constructor
    pub fn new() -> Self {
        Self::default()
    }
    /// Get a copy of the supervisor's shutdown signal
    pub fn shutdown_signal(&self) -> ShutdownSignal {
        self.shutdown_signal.clone()
    }
    /// Monitor a given [`Child`]
    #[track_caller]
    pub fn monitor(&mut self, child: impl Into<Child>) {
        self.monitor_named("unnamed", child);
    }
    /// Monitor a child under a short, static service name for failure diagnostics.
    /// Use only a component label, never request data or configuration values.
    #[track_caller]
    pub fn monitor_named(&mut self, name: &'static str, child: impl Into<Child>) {
        let mut child = child.into();
        if (1..=48).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        {
            child.name = name;
        }
        self.children.push(child);
    }
    /// Spawns a task that will initiate supervisor shutdown on operating-system signals.
    ///
    /// Unix builds listen for SIGINT and SIGTERM. Windows builds listen for Ctrl-C.
    /// # Errors
    /// On Unix, see [`tokio::signal::unix::signal`] errors.
    pub fn setup_shutdown_on_os_signals(&mut self) -> Result<()> {
        setup_shutdown_on_os_signals(self)
    }
    /// Spawns a task that will shut down the supervisor once the external
    /// [`ShutdownSignal`] is sent.
    pub fn shutdown_on_external_signal(&mut self, external_signal: ShutdownSignal) {
        let self_signal = self.shutdown_signal();
        self.monitor_named(
            "external_shutdown",
            tokio::spawn(async move {
                external_signal.receive().await;
                self_signal.send();
            }),
        )
    }
    /// Start actual supervision and wait until all children terminate.
    ///
    /// Returns [`Ok`] if all children exited/aborted as expected after shutdown signal being sent.
    /// Dropping this future signals shutdown and aborts every monitored Tokio task.
    ///
    /// # Errors
    /// If any child panicked during execution or exited/aborted before shutdown signal being sent.
    ///
    /// # Panics
    /// Resumes an internal supervisor task's panic after requesting child cancellation.
    pub async fn start(mut self) -> Result<()> {
        // technically - should work without this check too
        if self.children.is_empty() {
            return Ok(());
        }
        let shutdown_signal = std::mem::take(&mut self.shutdown_signal);
        let children = std::mem::take(&mut self.children);
        let mut cancellation = SupervisionCancellation::new(&shutdown_signal, &children);
        let result = LoopBuilder::new(shutdown_signal)
            .monitor(children)
            .into_loop()
            .run()
            .await;
        cancellation.disarm();
        result
    }
}
impl Drop for Supervisor {
    fn drop(&mut self) {
        if self.children.is_empty() {
            return;
        }
        self.shutdown_signal.send();
        for child in &self.children {
            child.task.abort();
        }
    }
}
struct SupervisionCancellation {
    shutdown_signal: ShutdownSignal,
    child_abort_handles: Vec<AbortHandle>,
    armed: bool,
}
impl SupervisionCancellation {
    fn new(shutdown_signal: &ShutdownSignal, children: &[Child]) -> Self {
        Self {
            shutdown_signal: shutdown_signal.clone(),
            child_abort_handles: children
                .iter()
                .map(|child| child.task.abort_handle())
                .collect(),
            armed: true,
        }
    }
    fn disarm(&mut self) {
        self.armed = false;
    }
}
impl Drop for SupervisionCancellation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.shutdown_signal.send();
        for child in &self.child_abort_handles {
            child.abort();
        }
    }
}
#[cfg(unix)]
fn setup_shutdown_on_os_signals(supervisor: &mut Supervisor) -> Result<()> {
    use tokio::signal;
    let mut sigint = signal::unix::signal(signal::unix::SignalKind::interrupt())
        .map_err(|err| Report::new(Error::from(err)).expand())?;
    let mut sigterm = signal::unix::signal(signal::unix::SignalKind::terminate())
        .map_err(|err| Report::new(Error::from(err)).expand())?;
    let shutdown_signal = supervisor.shutdown_signal();
    supervisor.monitor_named(
        "os_shutdown",
        tokio::spawn(async move {
            tokio::select! {
                _ = sigint.recv() => {
                    iroha_logger::info!("SIGINT received, shutting down...");
                },
                _ = sigterm.recv() => {
                    iroha_logger::info!("SIGTERM received, shutting down...");
                },
            }
            shutdown_signal.send();
        }),
    );
    Ok(())
}
#[cfg(windows)]
fn setup_shutdown_on_os_signals(supervisor: &mut Supervisor) -> Result<()> {
    let shutdown_signal = supervisor.shutdown_signal();
    supervisor.monitor_named(
        "os_shutdown",
        tokio::spawn(async move {
            match tokio::signal::ctrl_c().await {
                Ok(()) => iroha_logger::info!("Ctrl-C received, shutting down..."),
                Err(err) => {
                    iroha_logger::error!(%err, "Ctrl-C listener failed, shutting down...");
                }
            }
            shutdown_signal.send();
        }),
    );
    Ok(())
}
#[cfg(not(any(unix, windows)))]
fn setup_shutdown_on_os_signals(_supervisor: &mut Supervisor) -> Result<()> {
    iroha_logger::warn!("OS signal shutdown handling is not supported on this platform");
    Ok(())
}
// A cancellation token is sticky, so notification cannot be lost between a
// waiter's state check and its registration.
#[derive(Clone, Debug, Default)]
struct NotifyOnce(CancellationToken);
impl NotifyOnce {
    fn new() -> Self {
        Self::default()
    }
    fn notify(&self) {
        self.0.cancel();
    }
    async fn notified(&self) {
        self.0.cancelled().await;
    }
}
struct LoopBuilder {
    set: JoinSet<()>,
    shutdown_signal: ShutdownSignal,
    exit: (mpsc::Sender<ChildExit>, mpsc::Receiver<ChildExit>),
}
impl LoopBuilder {
    fn new(shutdown_signal: ShutdownSignal) -> Self {
        Self {
            set: JoinSet::new(),
            shutdown_signal,
            exit: mpsc::channel(256),
        }
    }
    fn monitor(mut self, children: impl IntoIterator<Item = Child>) -> Self {
        for child in children {
            self.monitor_single(child);
        }
        self
    }
    fn monitor_single(
        &mut self,
        Child {
            name,
            task,
            on_shutdown,
            span,
        }: Child,
    ) {
        let exit_tx = self.exit.0.clone();
        let task_abort_handle = task.abort_handle();
        let exit_signal = NotifyOnce::new();
        let exit_signal_task = exit_signal.clone();
        let monitor_abort_handle = self.set.spawn(
            async move {
                iroha_logger::debug!("Start monitoring a child");
                let result = match task.await {
                    Ok(()) => {
                        iroha_logger::debug!("Child exited normally");
                        ChildExitResult::Ok
                    }
                    Err(err) if err.is_panic() => {
                        // we could call `err.into_panic()` and downcast `Any` to `String`,
                        // but the panic message was most probably already printed
                        iroha_logger::error!("Child panicked");
                        ChildExitResult::Panic
                    }
                    Err(err) if err.is_cancelled() => {
                        iroha_logger::debug!("Child aborted"); // oh..
                        ChildExitResult::Cancel
                    }
                    _ => unreachable!(),
                };
                let _ = exit_tx.send(ChildExit { name, result }).await;
                exit_signal_task.notify();
            }
            .instrument(span.clone()),
        );
        // task to handle graceful shutdown
        let shutdown_signal = self.shutdown_signal.clone();
        let exit_wait1 = exit_signal.clone();
        let exit_wait2 = exit_signal.clone();
        self.set.spawn(async move {
            let abort_child = || {
                task_abort_handle.abort();
                // A finished child can still be waiting for its monitor to
                // deliver a panic to the exit queue. Only detach a child
                // whose work can still hold up bounded shutdown.
                if !task_abort_handle.is_finished() {
                    monitor_abort_handle.abort();
                }
            };
            tokio::select! {
               () = exit_wait1.notified() => {
                   // exit
               }
               () =  shutdown_signal.receive() => {
                   match on_shutdown {
                        OnShutdown::Abort => {
                            iroha_logger::debug!("Shutdown signal received, aborting...");
                            abort_child();
                        }
                        OnShutdown::Drain => {
                            // The child owns a non-preemptible operation. Keep its monitor
                            // alive until the operation and the actor have actually exited.
                            iroha_logger::debug!("Shutdown signal received, draining child...");
                            exit_wait2.notified().await;
                        }
                        OnShutdown::Wait(duration) => {
                            iroha_logger::debug!(?duration, "Shutdown signal received, waiting for child shutdown...");
                            if timeout(duration, exit_wait2.notified()).await.is_err() {
                                iroha_logger::debug!(expected = ?duration, "Child shutdown took longer than expected, aborting...");
                                abort_child();
                            }
                        }
                    }
               }
           }
        }.instrument(span));
    }
    fn into_loop(self) -> SupervisorLoop {
        let Self {
            set,
            shutdown_signal,
            exit: (_tx, exit_rx),
        } = self;
        SupervisorLoop {
            set,
            shutdown_signal,
            exit: exit_rx,
            caught_panic: None,
            caught_unexpected_exit: None,
        }
    }
}
struct SupervisorLoop {
    set: JoinSet<()>,
    shutdown_signal: ShutdownSignal,
    exit: mpsc::Receiver<ChildExit>,
    caught_panic: Option<ChildExit>,
    caught_unexpected_exit: Option<ChildExit>,
}
impl SupervisorLoop {
    async fn run(mut self) -> Result<()> {
        loop {
            tokio::select! {
                // this should naturally finish when all supervisor-spawned tasks finish
                Some(result) = self.set.join_next() => {
                    if let Err(err) = result
                        && err.is_panic()
                    {
                        std::panic::resume_unwind(err.into_panic());
                    }
                }
                // this should finish when all task monitors finish
                Some(result) = self.exit.recv() => {
                    iroha_logger::debug!(?result, "Child exited");
                    self.handle_child_exit(result);
                }
                else => break,
            }
        }
        let mut report = self
            .caught_panic
            .map(|exit| Report::new(Error::ChildPanicked).attach(exit).expand());
        if let Some(exit) = self.caught_unexpected_exit {
            let unexpected = Report::new(Error::UnexpectedExit).attach(exit);
            match &mut report {
                Some(r) => r.push(unexpected),
                None => report = Some(unexpected.expand()),
            }
        }
        report.map_or(Ok(()), Err)
    }
    fn handle_child_exit(&mut self, exit: ChildExit) {
        let ChildExit { name, result } = exit;
        let shutdown_sent = self.shutdown_signal.is_sent();
        // Children finishing because shutdown was requested is the normal path out.
        if shutdown_sent && matches!(result, ChildExitResult::Ok | ChildExitResult::Cancel) {
            iroha_logger::debug!(?result, "Supervisor observed child exit during shutdown");
        } else {
            iroha_logger::warn!(
                child = name,
                ?result,
                shutdown_sent,
                "Supervisor observed child exit"
            );
        }
        match result {
            ChildExitResult::Ok | ChildExitResult::Cancel if !self.shutdown_signal.is_sent() => {
                iroha_logger::error!("Some task exited unexpectedly, shutting down everything...");
                self.caught_unexpected_exit = Some(exit);
                self.shutdown_signal.send();
            }
            ChildExitResult::Panic if self.caught_panic.is_none() => {
                iroha_logger::error!("Some task panicked, shutting down everything...");
                self.caught_panic = Some(exit);
                self.shutdown_signal.send();
            }
            _ => {}
        }
    }
}
// Keep at most one record per failure class. Never include the panic payload,
// tracing span, caller path or task arguments in the returned report.
#[derive(Copy, Clone, Debug)]
struct ChildExit {
    name: &'static str,
    result: ChildExitResult,
}
impl core::fmt::Display for ChildExit {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let reason = match self.result {
            ChildExitResult::Ok => "returned_before_shutdown",
            ChildExitResult::Cancel => "cancelled_before_shutdown",
            ChildExitResult::Panic => "panicked",
        };
        write!(f, "[supervisor child={} reason={reason}]", self.name)
    }
}
#[derive(Copy, Clone, Debug)]
enum ChildExitResult {
    Ok,
    Panic,
    Cancel,
}
/// A one-way shutdown signal shared by all clones.
///
/// Hot loops can check the flag without locking the list of asynchronous waiters.
#[derive(Clone, Debug, Default)]
pub struct ShutdownSignal(Arc<ShutdownState>);

#[derive(Debug, Default)]
struct ShutdownState {
    sent: AtomicBool,
    waiters: Notify,
}

impl ShutdownSignal {
    /// Constructor
    pub fn new() -> Self {
        Self::default()
    }
    /// Send the shutdown signal, resolving all [`Self::receive`] futures.
    pub fn send(&self) {
        self.0.sent.store(true, Ordering::Release);
        // Even a concurrent sender must wake existing waiters before returning.
        self.0.waiters.notify_waiters();
    }
    /// Receive the shutdown signal. Resolves after [`Self::send`].
    pub async fn receive(&self) {
        // notify_waiters covers a Notified from creation, even before its
        // first poll. Create it before checking the flag to close the race.
        let notified = self.0.waiters.notified();
        if !self.is_sent() {
            notified.await;
        }
    }
    /// Check for shutdown without waiting for a lock.
    #[inline]
    pub fn is_sent(&self) -> bool {
        self.0.sent.load(Ordering::Acquire)
    }
}
/// Spawn [`std::thread`] as a future that finishes when the thread finishes and panics
/// when the thread panics.
///
/// Its intention is to link an OS thread to [`Supervisor`] in the following way:
///
/// ```
/// use std::time::Duration;
///
/// use iroha_futures::supervisor::{
///     Child, OnShutdown, ShutdownSignal, Supervisor, spawn_os_thread_as_future,
/// };
///
/// fn spawn_heavy_work(shutdown_signal: ShutdownSignal) -> Child {
///     Child::new(
///         tokio::spawn(spawn_os_thread_as_future(
///             std::thread::Builder::new().name("heavy_worker".to_owned()),
///             move || {
///                 loop {
///                     if shutdown_signal.is_sent() {
///                         break;
///                     }
///                     // do heavy work...
///                     std::thread::sleep(Duration::from_millis(100));
///                 }
///             },
///         )),
///         OnShutdown::Wait(Duration::from_secs(1)),
///     )
/// }
///
/// #[tokio::main]
/// async fn main() {
///     let mut supervisor = Supervisor::new();
///     supervisor.monitor(spawn_heavy_work(supervisor.shutdown_signal()));
///
///     let signal = supervisor.shutdown_signal();
///     tokio::spawn(async move {
///         tokio::time::sleep(Duration::from_millis(300)).await;
///         signal.send();
///     });
///
///     supervisor.start().await.unwrap();
/// }
/// ```
///
/// **Note:** this function doesn't provide a mechanism to shut down the thread.
/// You should handle it within the closure on your own, e.g. by passing [`ShutdownSignal`] inside.
pub async fn spawn_os_thread_as_future<F>(builder: std::thread::Builder, f: F)
where
    F: FnOnce(),
    F: Send + 'static,
{
    try_spawn_os_thread_as_future(builder, f)
        .expect("should spawn thread normally")
        .await;
}
/// Synchronously spawn an OS thread and return its completion future.
///
/// Unlike [`spawn_os_thread_as_future`], thread creation happens before this function returns, so
/// callers can propagate [`std::io::Error`] before publishing state that assumes the worker exists.
/// The returned future resumes the original panic payload when the spawned thread
/// panics. Worker unwinding runs once on the OS thread; the async boundary does not
/// invoke the process-global panic hook a second time.
///
/// # Errors
///
/// Returns the operating-system thread spawn error when the builder cannot
/// create the requested thread.
pub fn try_spawn_os_thread_as_future<F>(
    builder: std::thread::Builder,
    f: F,
) -> std::io::Result<impl Future<Output = ()> + Send + 'static>
where
    F: FnOnce(),
    F: Send + 'static,
{
    let (complete_tx, complete_rx) = oneshot::channel();
    // we are okay to drop the handle; thread will continue running in a detached way
    let _handle: std::thread::JoinHandle<_> = builder.spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        // The receiver may be dropped while physical work continues on this thread.
        let _ = complete_tx.send(outcome);
    })?;
    Ok(async move {
        let outcome = complete_rx
            .await
            .expect("thread completion notifier was dropped without its physical outcome");
        if let Err(payload) = outcome {
            std::panic::resume_unwind(payload);
        }
    })
}
/// Supervisor child.
#[derive(Debug)]
pub struct Child {
    name: &'static str,
    span: Span,
    task: JoinHandle<()>,
    on_shutdown: OnShutdown,
}
impl Child {
    /// Create a new supervisor child
    #[track_caller]
    pub fn new(task: JoinHandle<()>, on_shutdown: OnShutdown) -> Self {
        let caller_location = std::panic::Location::caller().to_string();
        let span = iroha_logger::debug_span!("supervisor_child_monitor", %caller_location);
        Self {
            name: "unnamed",
            span,
            task,
            on_shutdown,
        }
    }
}
impl From<JoinHandle<()>> for Child {
    #[track_caller]
    fn from(value: JoinHandle<()>) -> Self {
        Self::new(value, OnShutdown::Abort)
    }
}
/// Supervisor errors.
#[derive(Debug)]
pub enum Error {
    /// One or more supervised tasks panicked.
    ChildPanicked,
    /// One or more supervised tasks exited unexpectedly.
    UnexpectedExit,
    /// I/O error propagated from child tasks.
    IO(std::io::Error),
}
impl core::fmt::Display for Error {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::ChildPanicked => "Some of the supervisor children panicked",
            Self::UnexpectedExit => "Some of the supervisor children exited unexpectedly",
            Self::IO(_) => "IO error",
        })
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::IO(error) => Some(error),
            Self::ChildPanicked | Self::UnexpectedExit => None,
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::IO(error)
    }
}
/// Result type returned by supervisor methods.
pub type Result<T> = core::result::Result<T, Report<[Error]>>;
/// Specifies supervisor action regarding a [`Child`] when shutdown happens.
#[derive(Default, Copy, Clone, Debug)]
pub enum OnShutdown {
    /// Abort the child immediately
    #[default]
    Abort,
    /// Wait until the child exits/aborts on its own; abort if it takes too long
    Wait(Duration),
    /// Signal cooperative shutdown and retain supervision until the child exits.
    ///
    /// Use this for actors that retain non-preemptible work inline. The actor must stop
    /// admitting work on the shared shutdown signal. This policy has no timeout: a
    /// supervisor must not report a clean shutdown while that operation still runs.
    /// Dropping the supervisor still requests task cancellation; this policy describes
    /// an awaited, cooperative [`Supervisor::start`] shutdown.
    Drain,
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        sync::{mpsc, oneshot},
        time::sleep,
    };
    const TICK_TIMEOUT: Duration = Duration::from_millis(10);
    /// For some reason, when all tests are run simultaneously, tests with OS spawns take longer
    /// than just [`TICK_TIMEOUT`]
    const OS_THREAD_SPAWN_TICK: Duration = Duration::from_millis(500);
    const SHUTDOWN_WITHIN_TICK: OnShutdown = OnShutdown::Wait(TICK_TIMEOUT);
    #[test]
    fn supervisor_error_display_preserves_messages_flags_and_writer_failures() {
        use core::fmt::Write as _;

        struct Refuse;
        impl core::fmt::Write for Refuse {
            fn write_str(&mut self, _: &str) -> core::fmt::Result {
                Err(core::fmt::Error)
            }
        }

        for (error, expected) in [
            (
                Error::ChildPanicked,
                "Some of the supervisor children panicked",
            ),
            (
                Error::UnexpectedExit,
                "Some of the supervisor children exited unexpectedly",
            ),
            (
                Error::IO(std::io::Error::other("private detail 🦀\n\0")),
                "IO error",
            ),
        ] {
            assert_eq!(error.to_string(), expected);
            assert_eq!(format!("{error:*^80.3}"), expected);
            assert_eq!(format!("{error:+#080}"), expected);
            assert!(write!(Refuse, "{error}").is_err());
        }
    }

    #[test]
    fn supervisor_error_io_conversion_retains_the_original_source_and_payload() {
        use std::error::Error as _;

        #[derive(Debug)]
        struct Original(Box<str>);
        impl core::fmt::Display for Original {
            fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                formatter.write_str(&self.0)
            }
        }
        impl std::error::Error for Original {}

        fn assert_error_bounds<T: std::error::Error + Send + Sync + 'static>() {}
        assert_error_bounds::<Error>();
        assert!(Error::ChildPanicked.source().is_none());
        assert!(Error::UnexpectedExit.source().is_none());

        let original = Original("retained I/O cause 🦀\n\0".into());
        let original_text = original.0.as_ptr();
        let error = Error::from(std::io::Error::other(original));
        let Error::IO(io) = &error else {
            panic!("I/O conversion changed the variant");
        };
        let source = error
            .source()
            .expect("original I/O source")
            .downcast_ref::<std::io::Error>()
            .expect("I/O source type");
        assert!(core::ptr::eq(source, io));
        let original = source
            .get_ref()
            .expect("custom I/O payload")
            .downcast_ref::<Original>()
            .expect("original payload type");
        assert_eq!(original.0.as_ptr(), original_text);
        assert_eq!(source.to_string(), "retained I/O cause 🦀\n\0");
        assert_eq!(source.kind(), std::io::ErrorKind::Other);

        let error = Error::from(std::io::Error::from_raw_os_error(2));
        let source = error
            .source()
            .expect("OS I/O source")
            .downcast_ref::<std::io::Error>()
            .expect("OS I/O source type");
        assert_eq!(source.raw_os_error(), Some(2));
    }

    #[test]
    fn shutdown_signal_wakes_all_waiters_and_stays_sent_across_clones() {
        use std::task::{Context, Wake, Waker};

        #[derive(Default)]
        struct Woken(AtomicBool);
        impl Wake for Woken {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Release);
            }
        }

        let signal = ShutdownSignal::new();
        let other = signal.clone();
        assert!(!other.is_sent());
        let mut first = std::pin::pin!(signal.receive());
        let mut second = std::pin::pin!(other.receive());
        let woken = [Arc::new(Woken::default()), Arc::new(Woken::default())];
        for (waiter, flag) in [first.as_mut(), second.as_mut()].into_iter().zip(&woken) {
            let waker = Waker::from(Arc::clone(flag));
            assert!(waiter.poll(&mut Context::from_waker(&waker)).is_pending());
        }

        std::thread::scope(|scope| {
            scope
                .spawn(|| other.send())
                .join()
                .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        });
        assert!(signal.is_sent());
        assert!(woken.iter().all(|flag| flag.0.load(Ordering::Acquire)));
        signal.send();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(first.as_mut().poll(&mut cx).is_ready());
        assert!(second.as_mut().poll(&mut cx).is_ready());
        assert!(std::pin::pin!(other.receive()).poll(&mut cx).is_ready());
        assert!(!ShutdownSignal::default().is_sent());
    }

    #[tokio::test]
    async fn notify_once_wakes_existing_and_future_waiters() {
        let notification = NotifyOnce::new();
        let existing_waiter = tokio::spawn({
            let notification = notification.clone();
            async move { notification.notified().await }
        });
        tokio::task::yield_now().await;

        notification.notify();

        timeout(TICK_TIMEOUT * 10, existing_waiter)
            .await
            .expect("existing waiter should be notified")
            .expect("existing waiter should not panic");
        timeout(TICK_TIMEOUT * 10, notification.notified())
            .await
            .expect("notification should remain visible to future waiters");
    }
    #[tokio::test]
    async fn empty_supervisor_just_exits() {
        timeout(TICK_TIMEOUT, Supervisor::new().start())
            .await
            .expect("should exit immediately")
            .expect("should not emit error");
    }
    #[tokio::test]
    async fn dropping_unpolled_supervision_aborts_monitored_children() {
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = oneshot::channel();
        let child_dropped = Arc::clone(&dropped);
        let child = tokio::spawn(async move {
            let _drop_flag = DropFlag(child_dropped);
            let _ = started_tx.send(());
            std::future::pending::<()>().await;
        });
        started_rx.await.expect("child should start");

        let mut supervisor = Supervisor::new();
        supervisor.monitor(child);
        let supervision = supervisor.start();
        drop(supervision);

        timeout(TICK_TIMEOUT * 10, async {
            while !dropped.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("dropping unpolled supervision should abort its child");
    }
    #[tokio::test]
    async fn cancelling_running_supervision_aborts_monitored_children() {
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = oneshot::channel();
        let child_dropped = Arc::clone(&dropped);
        let child = tokio::spawn(async move {
            let _drop_flag = DropFlag(child_dropped);
            let _ = started_tx.send(());
            std::future::pending::<()>().await;
        });
        let mut supervisor = Supervisor::new();
        supervisor.monitor(child);
        let supervision = tokio::spawn(supervisor.start());
        started_rx.await.expect("child should start");

        supervision.abort();
        let _ = supervision.await;

        timeout(TICK_TIMEOUT * 10, async {
            while !dropped.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelling running supervision should abort its child");
    }
    #[tokio::test]
    async fn happy_graceful_shutdown() {
        #[derive(Debug)]
        enum Message {
            Ping { pong: oneshot::Sender<()> },
            Stopped,
        }
        let mut sup = Supervisor::new();
        let (tx_into, mut rx_into) = mpsc::channel(1);
        let (tx_out, rx_out) = oneshot::channel();
        {
            let shutdown = sup.shutdown_signal();
            sup.monitor(Child::new(
                tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            Some(Message::Ping { pong }) = rx_into.recv() => {
                                pong.send(()).unwrap();
                            },
                            () = shutdown.receive() => {
                                tx_out.send(Message::Stopped).unwrap();
                                break;
                            }
                        }
                    }
                }),
                SHUTDOWN_WITHIN_TICK,
            ));
        }
        // ensure task is spinning
        timeout(TICK_TIMEOUT, async {
            let (tx, rx) = oneshot::channel();
            tx_into.send(Message::Ping { pong: tx }).await.unwrap();
            rx.await.unwrap();
        })
        .await
        .unwrap();
        let shutdown = sup.shutdown_signal();
        let sup_handle = tokio::spawn(sup.start());
        // send shutdown signal
        shutdown.send();
        timeout(TICK_TIMEOUT, async {
            let Message::Stopped = rx_out.await.unwrap() else {
                panic!("expected stopped message");
            };
        })
        .await
        .unwrap();
        // we can now expect supervisor to stop without errors
        timeout(TICK_TIMEOUT, sup_handle)
            .await
            .unwrap()
            .expect("supervisor run should not panic")
            .expect("supervisor should not find any nested panics");
    }
    #[tokio::test]
    async fn named_child_failure_retains_only_the_service_and_exit_kind() {
        let cancelled = tokio::spawn(std::future::pending::<()>());
        cancelled.abort();
        for (name, child, expected) in [
            (
                "network_relay",
                tokio::spawn(async {}),
                "[supervisor child=network_relay reason=returned_before_shutdown]",
            ),
            (
                "kura",
                cancelled,
                "[supervisor child=kura reason=cancelled_before_shutdown]",
            ),
            (
                "torii",
                tokio::spawn(async { std::panic::resume_unwind(Box::new("private payload")) }),
                "[supervisor child=torii reason=panicked]",
            ),
            (
                "private payload\n",
                tokio::spawn(async {}),
                "[supervisor child=unnamed reason=returned_before_shutdown]",
            ),
            (
                "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz",
                tokio::spawn(async {}),
                "[supervisor child=unnamed reason=returned_before_shutdown]",
            ),
        ] {
            let mut supervisor = Supervisor::new();
            supervisor.monitor_named(name, child);
            let error = supervisor.start().await.expect_err("failed child");
            let rendered = format!("{error:?}");
            assert!(rendered.contains(expected), "{rendered}");
            assert!(!rendered.contains("private payload"));
            assert!(!rendered.contains("abcdefghijklmnopqrstuvwxyz"));
        }
    }
    #[tokio::test]
    async fn supervisor_catches_panic_of_a_monitored_task() {
        let mut sup = Supervisor::new();
        sup.monitor(tokio::spawn(async {
            // Inject a real unwind without charging panic-hook diagnostics to
            // the supervision deadline.
            std::panic::resume_unwind(Box::new("my panic should not be unnoticed"))
        }));
        let err = timeout(TICK_TIMEOUT, sup.start())
            .await
            .expect("should finish almost immediately")
            .expect_err("should catch the panic");
        let mut contexts = err.current_contexts();
        let first = contexts.next().expect("at least one context");
        assert!(matches!(first, Error::ChildPanicked));
        assert!(
            contexts.next().is_none(),
            "only the injected panic is reported"
        );
    }
    #[tokio::test(start_paused = true)]
    async fn shutdown_preserves_completed_panic_when_exit_queue_is_full() {
        for policy in [OnShutdown::Abort, SHUTDOWN_WITHIN_TICK] {
            let signal = ShutdownSignal::new();
            let mut builder = LoopBuilder::new(signal.clone());
            // Prevent the monitor from delivering its result until the shutdown
            // handler has finished, regardless of which task is polled first.
            builder.exit = mpsc::channel(1);
            builder
                .exit
                .0
                .try_send(ChildExit {
                    name: "other",
                    result: ChildExitResult::Ok,
                })
                .unwrap();
            let child =
                tokio::spawn(async { std::panic::resume_unwind(Box::new("private payload")) });
            while !child.is_finished() {
                tokio::task::yield_now().await;
            }
            builder.monitor_single(Child::new(child, policy));
            signal.send();
            builder.set.join_next().await.unwrap().unwrap();

            let report = builder
                .into_loop()
                .run()
                .await
                .expect_err("the child had already panicked before shutdown");
            assert!(matches!(
                report.current_contexts().next(),
                Some(Error::ChildPanicked)
            ));
        }
    }
    #[tokio::test]
    async fn supervisor_internal_panic_preserves_its_payload() {
        let mut builder = LoopBuilder::new(ShutdownSignal::new());
        builder.set.spawn(async {
            std::panic::resume_unwind(Box::new(42_u32));
        });
        let failure = tokio::spawn(builder.into_loop().run())
            .await
            .expect_err("an internal monitor failure cannot be a clean shutdown");
        assert_eq!(failure.into_panic().downcast_ref::<u32>(), Some(&42));
    }
    #[tokio::test]
    async fn supervisor_sends_shutdown_when_some_task_exits() {
        let mut sup = Supervisor::new();
        // exits immediately, not expected
        sup.monitor(tokio::spawn(async {}));
        // some task that needs shutdown gracefully
        let signal = sup.shutdown_signal();
        let (graceful_tx, graceful_rx) = oneshot::channel();
        sup.monitor(Child::new(
            tokio::spawn(async move {
                signal.receive().await;
                graceful_tx.send(()).unwrap();
            }),
            SHUTDOWN_WITHIN_TICK,
        ));
        let sup_handle = tokio::spawn(sup.start());
        timeout(TICK_TIMEOUT, graceful_rx)
            .await
            .expect("should shutdown everything immediately")
            .expect("should receive message fine");
        let err = timeout(TICK_TIMEOUT, sup_handle)
            .await
            .unwrap()
            .expect("supervisor should not panic")
            .expect_err("should handle unexpected exit");
        assert!(
            err.current_contexts()
                .any(|ctx| matches!(ctx, Error::UnexpectedExit))
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn draining_child_panic_inside_block_in_place_reaches_supervision() {
        let mut sup = Supervisor::new();
        let signal = sup.shutdown_signal();
        sup.monitor(Child::new(
            tokio::spawn(async {
                tokio::task::block_in_place(|| {
                    std::panic::resume_unwind(Box::new("explicit blocking panic"))
                });
            }),
            OnShutdown::Drain,
        ));
        // Hang guard only: the verdict is that the drained child's exit ends supervision.
        let err = timeout(Duration::from_secs(60), sup.start())
            .await
            .expect("a drained child that already exited must not block supervision")
            .expect_err("should catch the panic");
        assert!(matches!(
            err.current_contexts().next(),
            Some(Error::ChildPanicked)
        ));
        assert!(signal.is_sent());
    }
    #[tokio::test]
    async fn graceful_shutdown_when_some_task_panics() {
        let mut sup = Supervisor::new();
        let signal = sup.shutdown_signal();
        sup.monitor(tokio::spawn(async {
            std::panic::resume_unwind(Box::new("explicit panic"))
        }));
        let err = timeout(TICK_TIMEOUT, sup.start())
            .await
            .expect("should finish immediately")
            .expect_err("should catch the panic");
        let mut contexts = err.current_contexts();
        assert!(matches!(contexts.next(), Some(Error::ChildPanicked)));
        assert!(
            contexts.next().is_none(),
            "only the injected panic is reported"
        );
        assert!(signal.is_sent());
    }
    fn spawn_task_with_graceful_shutdown(
        sup: &mut Supervisor,
        shutdown_time: Duration,
        timeout: Duration,
    ) -> Arc<AtomicBool> {
        let graceful = Arc::new(AtomicBool::new(false));
        let signal = sup.shutdown_signal();
        let graceful_clone = graceful.clone();
        sup.monitor(Child::new(
            tokio::spawn(async move {
                signal.receive().await;
                sleep(shutdown_time).await;
                graceful_clone.fetch_or(true, Ordering::Relaxed);
            }),
            OnShutdown::Wait(timeout),
        ));
        graceful
    }
    // Check the supervisor's Tokio deadlines independently of OS timer granularity.
    #[tokio::test(start_paused = true)]
    async fn actually_waits_for_shutdown() {
        const ACTUAL_SHUTDOWN: Duration = Duration::from_millis(50);
        const TIMEOUT: Duration = Duration::from_millis(100);
        let mut sup = Supervisor::new();
        let signal = sup.shutdown_signal();
        let graceful = spawn_task_with_graceful_shutdown(&mut sup, ACTUAL_SHUTDOWN, TIMEOUT);
        let sup_fut = tokio::spawn(sup.start());
        let started = tokio::time::Instant::now();
        signal.send();
        timeout(ACTUAL_SHUTDOWN + TICK_TIMEOUT, sup_fut)
            .await
            .expect("should finish within this time")
            .expect("supervisor should not panic")
            .expect("supervisor should exit fine");
        assert!(started.elapsed() >= ACTUAL_SHUTDOWN);
        assert!(graceful.load(Ordering::Relaxed));
    }
    #[tokio::test(start_paused = true)]
    async fn aborts_task_if_shutdown_takes_long() {
        const ACTUAL_SHUTDOWN: Duration = Duration::from_millis(100);
        const TIMEOUT: Duration = Duration::from_millis(50);
        // Start system
        let mut sup = Supervisor::new();
        let signal = sup.shutdown_signal();
        let graceful = spawn_task_with_graceful_shutdown(&mut sup, ACTUAL_SHUTDOWN, TIMEOUT);
        let sup_fut = tokio::spawn(sup.start());
        // Initiate shutdown
        let started = tokio::time::Instant::now();
        signal.send();
        timeout(TIMEOUT + TICK_TIMEOUT, sup_fut)
            .await
            .expect("should finish within this time")
            .expect("supervisor should not panic")
            .expect("shutdown took too long, but it is not an error");
        assert!(started.elapsed() >= TIMEOUT);
        assert!(!graceful.load(Ordering::Relaxed));
        sleep(ACTUAL_SHUTDOWN + TICK_TIMEOUT).await;
        assert!(!graceful.load(Ordering::Relaxed));
    }
    #[tokio::test]
    async fn can_monitor_os_thread_shutdown() {
        const LOOP_SLEEP: Duration = Duration::from_millis(5);
        const TIMEOUT: Duration = Duration::from_millis(50);
        let mut sup = Supervisor::new();
        let signal = sup.shutdown_signal();
        let signal2 = sup.shutdown_signal();
        let ready = NotifyOnce::new();
        let ready2 = ready.clone();
        let graceful = Arc::new(AtomicBool::new(false));
        let graceful2 = graceful.clone();
        sup.monitor(Child::new(
            tokio::spawn(spawn_os_thread_as_future(
                std::thread::Builder::new(),
                move || {
                    ready2.notify();
                    loop {
                        if signal.is_sent() {
                            graceful.fetch_or(true, Ordering::Relaxed);
                            break;
                        }
                        std::thread::sleep(LOOP_SLEEP);
                    }
                },
            )),
            OnShutdown::Wait(TIMEOUT),
        ));
        // need to yield so that it can actually start the thread
        tokio::task::yield_now().await;
        let sup_fut = tokio::spawn(sup.start());
        timeout(OS_THREAD_SPAWN_TICK, ready.notified())
            .await
            .expect("thread should start by now");
        signal2.send();
        // It is too slow in CI sometimes
        timeout(TICK_TIMEOUT * 10, sup_fut)
            .await
            .expect("should shutdown within timeout")
            .expect("should not panic")
            .expect("should shutdown without errors");
        assert!(graceful2.load(Ordering::Relaxed));
    }
    #[tokio::test]
    async fn can_catch_os_thread_panic() {
        let mut sup = Supervisor::new();
        sup.monitor(tokio::spawn(spawn_os_thread_as_future(
            std::thread::Builder::new(),
            || std::panic::resume_unwind(Box::new("oops")),
        )));
        let err = timeout(OS_THREAD_SPAWN_TICK, sup.start())
            .await
            .expect("should terminate immediately")
            .expect_err("should catch panic");
        let mut contexts = err.current_contexts();
        assert!(matches!(contexts.next(), Some(Error::ChildPanicked)));
        assert!(
            contexts.next().is_none(),
            "only the injected panic is reported"
        );
    }
    #[tokio::test]
    async fn os_thread_adapter_preserves_panic_payload_after_physical_cleanup() {
        struct PhysicalGuard(Arc<AtomicBool>);
        impl Drop for PhysicalGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let cleaned = Arc::new(AtomicBool::new(false));
        let observed_cleanup = Arc::clone(&cleaned);
        let payload = Arc::new(17_u64);
        let expected_payload = Arc::clone(&payload);
        let physical = try_spawn_os_thread_as_future(std::thread::Builder::new(), move || {
            let _physical = PhysicalGuard(cleaned);
            std::panic::resume_unwind(Box::new(payload));
        })
        .expect("fixture OS thread must start");
        let joined = timeout(OS_THREAD_SPAWN_TICK, tokio::spawn(physical))
            .await
            .expect("physical unwind must reach the future within the existing OS-thread budget")
            .expect_err("the completion future must preserve the worker panic");
        assert!(joined.is_panic());
        assert!(observed_cleanup.load(Ordering::Acquire));
        let recovered = joined
            .into_panic()
            .downcast::<Arc<u64>>()
            .expect("the original typed payload must survive the OS-thread boundary");
        assert!(Arc::ptr_eq(&expected_payload, &recovered));
    }
    #[tokio::test]
    async fn dropping_os_thread_completion_keeps_physical_work_owned_until_return() {
        struct PhysicalGuard {
            cleaned: Arc<AtomicBool>,
            done: Option<oneshot::Sender<()>>,
        }
        impl Drop for PhysicalGuard {
            fn drop(&mut self) {
                self.cleaned.store(true, Ordering::Release);
                let _ = self.done.take().unwrap().send(());
            }
        }
        let cleaned = Arc::new(AtomicBool::new(false));
        let observed_cleanup = Arc::clone(&cleaned);
        let (entered_tx, entered_rx) = oneshot::channel();
        let (done_tx, done_rx) = oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let completion = try_spawn_os_thread_as_future(std::thread::Builder::new(), move || {
            let _physical = PhysicalGuard {
                cleaned,
                done: Some(done_tx),
            };
            entered_tx.send(()).unwrap();
            release_rx
                .recv_timeout(OS_THREAD_SPAWN_TICK)
                .expect("the test must release physical work within the existing OS-thread budget");
        })
        .expect("fixture OS thread must start");
        timeout(OS_THREAD_SPAWN_TICK, entered_rx)
            .await
            .expect("the OS thread must enter physical work")
            .unwrap();
        drop(completion);
        assert!(!observed_cleanup.load(Ordering::Acquire));
        release_tx.send(()).unwrap();
        timeout(OS_THREAD_SPAWN_TICK, done_rx)
            .await
            .expect("physical work must retire after its original release")
            .unwrap();
        assert!(observed_cleanup.load(Ordering::Acquire));
    }
    #[tokio::test]
    async fn aggregates_multiple_errors() {
        let mut sup = Supervisor::new();
        // one child panics and another exits unexpectedly
        sup.monitor_named("early_exit", tokio::spawn(async {}));
        sup.monitor_named(
            "late_panic",
            tokio::spawn(async { std::panic::resume_unwind(Box::new("boom")) }),
        );
        let err = timeout(TICK_TIMEOUT, sup.start())
            .await
            .expect("should terminate quickly")
            .expect_err("should report errors");
        let mut frame_count = 0;
        let mut seen_panic = false;
        let mut seen_exit = false;
        for frame in err.frames() {
            if let Some(ctx) = frame.downcast_ref::<Error>() {
                frame_count += 1;
                match ctx {
                    Error::ChildPanicked => seen_panic = true,
                    Error::UnexpectedExit => seen_exit = true,
                    _ => {}
                }
            }
        }
        assert_eq!(frame_count, 2);
        assert!(seen_panic && seen_exit);
        let rendered = format!("{err:?}");
        assert!(rendered.contains("[supervisor child=early_exit reason=returned_before_shutdown]"));
        assert!(rendered.contains("[supervisor child=late_panic reason=panicked]"));
    }
}
