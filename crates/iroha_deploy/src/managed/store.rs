//! Private retained generations, context selection, and foreground control operations.

use super::*;
use iroha_fs::{PrivateDirectory, PublishMode};
pub(super) use iroha_managed_ipc::random_token;
use std::{
    fs::{self, File},
    io::{Read as _, Seek as _, SeekFrom, Write as _},
    net::{Ipv4Addr, TcpListener},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Instant,
};

/// Held loopback reservations for the four Torii and four P2P listeners.
///
/// Keep this value alive through native worker adoption. The worker retains these same
/// sockets and transfers them to its validators without releasing their bound endpoints.
pub struct LocalnetPorts {
    /// First of four consecutive Torii ports.
    pub base_api: u16,
    /// First of four consecutive P2P ports.
    pub base_p2p: u16,
    reservations: Vec<TcpListener>,
}

impl LocalnetPorts {
    /// Reserve two disjoint four-port blocks starting at OS-assigned IPv4 loopback ports.
    ///
    /// # Errors
    /// Returns an error when the operating system cannot allocate the listeners.
    pub fn reserve() -> Result<Self> {
        let (base_api, mut reservations) = reserve_block()?;
        let (base_p2p, p2p) = reserve_block()?;
        reservations.extend(p2p);
        Ok(Self {
            base_api,
            base_p2p,
            reservations,
        })
    }

    /// Reopen the exact stopped generation's listeners without choosing new endpoints.
    pub(super) fn reserve_prepared(prepared: &PreparedLocalnet) -> Result<Self> {
        let addresses = listeners::expected_addresses(prepared)?;
        let reservations = addresses
            .iter()
            .map(|address| bind_reserved_listener(*address))
            .collect::<std::io::Result<Vec<_>>>()?;
        Ok(Self {
            base_api: addresses[0].port(),
            base_p2p: addresses[4].port(),
            reservations,
        })
    }

    /// Lend the exact already-bound Torii sockets to an owned native test fixture.
    #[cfg(test)]
    pub(in crate::managed) fn clone_api_listeners(&self) -> std::io::Result<Vec<TcpListener>> {
        self.reservations[..4]
            .iter()
            .enumerate()
            .map(|(index, listener)| {
                assert_eq!(
                    listener.local_addr()?,
                    (
                        Ipv4Addr::LOCALHOST,
                        self.base_api + u16::try_from(index).unwrap()
                    )
                        .into()
                );
                listener.try_clone()
            })
            .collect()
    }

    /// Number of sockets still reserved by this preparation.
    #[must_use]
    pub fn reserved_count(&self) -> usize {
        self.reservations.len()
    }
}

fn reserve_block() -> Result<(u16, Vec<TcpListener>)> {
    for _ in 0..128 {
        // Fresh generations must not all reclaim the same well-known ports while another
        // retained generation is stopped. Keep the OS-selected first socket throughout
        // allocation so concurrent preparations cannot take it between probe and bind.
        let first = bind_reserved_listener((Ipv4Addr::LOCALHOST, 0).into())?;
        let base = first.local_addr()?.port();
        if base > u16::MAX - 3 {
            continue;
        }
        let mut listeners = Vec::with_capacity(4);
        listeners.push(first);
        for offset in 1..4 {
            match bind_reserved_listener((Ipv4Addr::LOCALHOST, base + offset).into()) {
                Ok(listener) => listeners.push(listener),
                Err(_) => break,
            }
        }
        if listeners.len() == 4 {
            return Ok((base, listeners));
        }
    }
    Err(Error::Invalid(
        "cannot reserve four consecutive loopback ports".into(),
    ))
}

fn bind_reserved_listener(address: std::net::SocketAddr) -> std::io::Result<TcpListener> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    // Match the native listeners' restart semantics without sharing a live listener.
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.bind(&address.into())?;
    socket.listen(128)?;
    Ok(socket.into())
}

/// Owner-private managed contexts and their retained localnet generations.
pub struct ManagedStore {
    root: PrivateDirectory,
    networks: PrivateDirectory,
}

/// Whether successful startup also changes the workspace's default environment.
#[derive(Clone, Copy)]
pub(super) enum StartupSelection {
    Select,
    Preserve,
}

impl StartupSelection {
    pub(super) fn for_requested_context(requested: Option<&str>) -> Self {
        if requested.is_some() {
            Self::Preserve
        } else {
            Self::Select
        }
    }

    pub(super) fn apply(
        self,
        store: &ManagedStore,
        expected: &ManagedContext,
        observe: impl FnOnce() -> Result<ManagedStatus>,
    ) -> Result<ManagedStatus> {
        // Complete generation custody and encoding before the final Ready/deadline check.
        // Only the uninterruptible native selection publication follows admitted readiness.
        let selection = if matches!(self, Self::Select) {
            let (context, bytes) = store.prepare_selection(&expected.name)?;
            if context != *expected {
                return Err(Error::Invalid(
                    "managed generation changed before startup selection".into(),
                ));
            }
            Some(bytes)
        } else {
            None
        };
        let status = observe()?;
        if status.phase == ManagedPhase::Ready
            && let Some(bytes) = selection
        {
            store
                .root
                .write_atomic("active.json", &bytes, PublishMode::Replace)?;
        }
        // Publication errors remain explicit, including uncertain native durability. Never
        // time out or cancel an already admitted startup after publishing its selection,
        // and never roll back a concurrently published workspace choice.
        Ok(status)
    }
}

/// Generation intent is enforced only while holding the named operation lock.
#[derive(Clone, Copy)]
enum GenerationPolicy<'selection> {
    CreateOrRetain,
    RetainOnly(&'selection ManagedContext),
    CreateOnly,
}

impl ManagedStore {
    /// Open or create a private store at an explicit application-selected path.
    ///
    /// # Errors
    /// Fails if custody cannot be established or the directory cannot be created.
    pub fn open(root: &Path) -> Result<Self> {
        let root = PrivateDirectory::open_or_create(root)?;
        let networks = root.ensure_child("networks")?;
        Ok(Self { root, networks })
    }

    /// Canonical private root passed to the worker entry point.
    #[must_use]
    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// Open the optional owner-private attachments container under the retained store root.
    /// Existing containers must keep private custody; this does not create or repair them.
    pub(super) fn attachments_directory(&self) -> Result<Option<PrivateDirectory>> {
        Ok(self.root.open_child_optional("attachments")?)
    }

    /// Publish a complete attachment through the original retained private store root.
    /// Validate its managed name before creating the private attachments container.
    pub(super) fn publish_attachment(
        &self,
        name: &str,
        files: &[(&str, &[u8])],
    ) -> Result<PrivateDirectory> {
        validate_name(name)?;
        Ok(self
            .root
            .ensure_child("attachments")?
            .publish_private_child(name, files)?)
    }

    pub(super) fn directory(&self, name: &str) -> Result<PrivateDirectory> {
        validate_name(name)?;
        Ok(self.networks.open_child(name)?)
    }

    /// Prepare a fresh, stopped global generation for a test without launching or selecting it.
    ///
    /// # Errors
    /// Returns an error for an existing generation, invalid custody or failed preparation.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn prepare_stopped_fixture(&self, request: &LocalnetRequest) -> Result<PreparedLocalnet> {
        validate_name(&request.name)?;
        let directory = self.networks.ensure_child(&request.name)?;
        let _operation = acquire(&directory, "operation.lock", &request.name)?;
        if generation::read_optional(&directory)?.is_some() {
            return Err(Error::Invalid("fixture generation already exists".into()));
        }
        let ports = LocalnetPorts::reserve()?;
        let (launcher, daemon) = request.admit_programs()?.pins()?;
        Ok(generation::prepare(
            &directory,
            request,
            RootKind::Global,
            launcher,
            daemon,
            &ports,
        )?
        .prepared)
    }

    /// Start or reconnect to a named network, preparing its generation only once.
    ///
    /// Canonical generation runs only for a new context, with private fixed-path seed custody
    /// and reserved loopback ports. Existing identities, configuration and ledger are retained.
    ///
    /// # Errors
    /// Invalid input, competing ownership, preparation, binary changes, startup or readiness failure.
    pub fn up(&self, request: &LocalnetRequest) -> Result<ManagedStatus> {
        self.up_environment(
            request,
            RootKind::Global,
            GenerationPolicy::CreateOrRetain,
            StartupSelection::Select,
            None,
            |_| Ok(()),
        )
    }

    /// Create and select a new global localnet, refusing an existing named generation.
    ///
    /// The name check and generation publication share the operation lock. A context created
    /// concurrently by another frontend cannot turn this request into a restart or private root.
    ///
    /// # Errors
    /// Invalid input, an existing or concurrently owned name, unsafe custody or failed startup.
    pub fn create_localnet(&self, request: &LocalnetRequest) -> Result<ManagedStatus> {
        self.up_environment(
            request,
            RootKind::Global,
            GenerationPolicy::CreateOnly,
            StartupSelection::Select,
            None,
            |_| Ok(()),
        )
    }

    /// Start or reconnect to an independently signed private root under the same native owner.
    ///
    /// The caller authenticates parent admission separately. This operation prepares and starts
    /// only the local child validators; it does not publish parent registration or certificates.
    ///
    /// # Errors
    /// Rejects an invalid or changed private identity, unsafe custody, or failed native readiness.
    pub fn up_private_root(
        &self,
        request: &LocalnetRequest,
        spec: &crate::sora_network::PrivateRootSpec,
    ) -> Result<ManagedStatus> {
        self.up_private_root_bound(request, spec, |_| Ok(()))
    }

    pub(super) fn up_private_root_bound(
        &self,
        request: &LocalnetRequest,
        spec: &crate::sora_network::PrivateRootSpec,
        retain_context: impl FnOnce(&PreparedLocalnet) -> Result<()>,
    ) -> Result<ManagedStatus> {
        spec.validate()
            .map_err(|_| Error::Invalid("invalid private-root SNS identity".into()))?;
        self.up_environment(
            request,
            RootKind::Private { spec: spec.clone() },
            GenerationPolicy::CreateOrRetain,
            StartupSelection::Select,
            None,
            retain_context,
        )
    }

    /// Prepare only a fresh AMX manifest, or authenticate the original sources of a retained
    /// signed generation. Source creation and generation admission share the operation lock.
    pub(super) fn up_private_root_with_amx_bound(
        &self,
        request: &LocalnetRequest,
        spec: &crate::sora_network::PrivateRootSpec,
        selection: &crate::bootstrap::AmxSourceSelection<'_>,
        retain_context: impl FnOnce(&PreparedLocalnet) -> Result<()>,
    ) -> Result<ManagedStatus> {
        spec.validate()
            .map_err(|_| Error::Invalid("invalid private-root SNS identity".into()))?;
        self.up_environment(
            request,
            RootKind::Private { spec: spec.clone() },
            GenerationPolicy::CreateOrRetain,
            StartupSelection::Select,
            Some(selection),
            retain_context,
        )
    }

    /// Restart the generation originally selected by the caller, with its retained root and signer.
    ///
    /// The expected context is compared again while holding the named operation lock. A reset
    /// followed by a same-name replacement cannot silently change the selected signing identity.
    ///
    /// # Errors
    /// Rejects missing or malformed metadata, changed binaries, or failed native readiness.
    pub fn up_retained(
        &self,
        request: &LocalnetRequest,
        expected: &ManagedContext,
    ) -> Result<ManagedStatus> {
        self.up_retained_with_selection(request, expected, StartupSelection::Select, |_| Ok(()))
    }

    pub(super) fn up_retained_with_selection(
        &self,
        request: &LocalnetRequest,
        expected: &ManagedContext,
        selection: StartupSelection,
        retain_context: impl FnOnce(&PreparedLocalnet) -> Result<()>,
    ) -> Result<ManagedStatus> {
        let directory = self.directory(&request.name)?;
        let retained = generation::read(&directory)?;
        self.up_environment(
            request,
            retained.root_kind,
            GenerationPolicy::RetainOnly(expected),
            selection,
            None,
            retain_context,
        )
    }

    fn up_environment(
        &self,
        request: &LocalnetRequest,
        root_kind: RootKind,
        generation_policy: GenerationPolicy<'_>,
        selection: StartupSelection,
        amx: Option<&crate::bootstrap::AmxSourceSelection<'_>>,
        retain_context: impl FnOnce(&PreparedLocalnet) -> Result<()>,
    ) -> Result<ManagedStatus> {
        if matches!(root_kind, RootKind::Private { .. })
            && request.service_profile != crate::localnet::LocalnetServiceProfile::Standard
        {
            return Err(Error::Invalid(
                "service-authority profiles require a global managed root".into(),
            ));
        }
        transport::supported()?;
        validate_name(&request.name)?;
        if request.startup_timeout.is_zero()
            || request.startup_timeout > MAX_LOCALNET_STARTUP_TIMEOUT
        {
            return Err(Error::Invalid(
                "startup timeout must be greater than zero and at most ten minutes".into(),
            ));
        }
        let started = Instant::now();
        let startup_deadline_ns = runtime::startup_deadline(started, request.startup_timeout)?;
        // Buffer only closed phase labels. Do not create a log or change an existing
        // supervisor's log before this invocation owns a new worker session.
        let mut timeline = Vec::new();
        let mut mark = |phase: &'static str| {
            let _ = writeln!(
                timeline,
                "managed_startup component=foreground phase={phase} elapsed_us={}",
                started.elapsed().as_micros()
            );
        };
        let programs = request.admit_programs()?;
        let (launcher, daemon) = programs.pins()?;
        mark("programs_admitted");
        let directory = self.networks.ensure_child(&request.name)?;
        #[cfg(test)]
        selected_generation_tests::before_operation();
        let _operation = acquire(&directory, "operation.lock", &request.name)?;
        let mut reservations = None;
        let mut pending_check = None;
        let previous = generation::read_optional(&directory)?;
        if let (GenerationPolicy::RetainOnly(expected), Some(retained)) =
            (generation_policy, previous.as_ref())
            && retained.prepared.context != *expected
        {
            return Err(Error::Invalid(
                "retained managed generation changed before startup".into(),
            ));
        }
        let amx_sources = amx
            .map(|selection| {
                let RootKind::Private { spec } = &root_kind else {
                    return Err(Error::Invalid(
                        "AMX bootstrap requires the selected private generation".into(),
                    ));
                };
                selection
                    .retain(spec, previous.is_none())
                    .map_err(|error| Error::Invalid(error.to_string()))
            })
            .transpose()?;
        let retained = if let Some(retained) = previous {
            if matches!(generation_policy, GenerationPolicy::CreateOnly) {
                return Err(Error::Invalid(format!(
                    "managed environment `{}` already exists; select or start it explicitly",
                    request.name
                )));
            }
            if retained.prepared.service_profile != request.service_profile {
                return Err(Error::Invalid(
                    "managed generation has a different immutable service profile".into(),
                ));
            }
            if retained.root_kind != root_kind {
                return Err(Error::Invalid(
                    "managed generation has a different immutable root identity".into(),
                ));
            }
            validate_prepared(
                &request.name,
                directory.path(),
                &retained.prepared,
                &root_kind,
            )?;
            if programs_changed(&retained, &launcher, &daemon) {
                adopt_rebuilt_programs(
                    &directory,
                    &request.name,
                    retained,
                    launcher,
                    daemon,
                    Instant::now()
                        + runtime::startup_remaining_until(
                            started,
                            request.startup_timeout,
                            startup_deadline_ns,
                        )?,
                    request.startup_timeout,
                )?
            } else {
                retained
            }
        } else {
            if matches!(generation_policy, GenerationPolicy::RetainOnly(_)) {
                return Err(Error::Invalid(
                    "retained managed generation disappeared; refusing to replace its identity"
                        .into(),
                ));
            }
            let ports = LocalnetPorts::reserve()?;
            mark("ports_reserved");
            if matches!(root_kind, RootKind::Global) {
                runtime::startup_remaining_until(
                    started,
                    request.startup_timeout,
                    startup_deadline_ns,
                )?;
                programs.validate()?;
                pending_check = Some(preflight::DaemonCheck::prepare_global(
                    &daemon.path,
                    directory.path(),
                )?);
                mark("daemon_preflight_spawned");
            }
            let retained = generation::prepare_selected(
                &directory,
                request,
                root_kind,
                (launcher, daemon),
                &ports,
                amx_sources.as_ref(),
                &mut mark,
            )?;
            reservations = Some(ports);
            retained
        };
        if let Some(sources) = amx_sources.as_ref() {
            sources
                .require_signed_generation(&retained.prepared)
                .map_err(|error| Error::Invalid(error.to_string()))?;
        }
        // Binding is serialized with this exact validated generation, before spawn and before
        // any reset can acquire operation.lock. No callback may activate parent operations.
        programs.validate()?;
        #[cfg(test)]
        selected_generation_tests::before_startup(&retained.prepared)?;
        retain_context(&retained.prepared)?;
        mark("generation_validated");
        if reservations.is_some() && matches!(retained.root_kind, RootKind::Global) {
            let refusal = runtime::startup_remaining_until(
                started,
                request.startup_timeout,
                startup_deadline_ns,
            )
            .and_then(|remaining| {
                let check = pending_check.ok_or_else(|| {
                    Error::Invalid("fresh global generation has no daemon preflight".into())
                })?;
                check.check(
                    &retained.prepared.peers[0].config_path,
                    Instant::now() + remaining,
                    request.startup_timeout,
                )
            });
            let failure = match refusal {
                Ok(None) => None,
                Ok(Some(reason)) => Some(Error::RuntimeMismatch(format!(
                    "iroha3d rejected the configuration this kagami just generated, so nothing was started: {reason}\nThis usually means the two were built from different sources. Rebuild both with `cargo build -p iroha_kagami -p irohad`, or install a complete native developer bundle."
                ))),
                Err(error @ Error::Timeout(_)) => Some(error),
                Err(error) => return Err(error),
            };
            if let Some(failure) = failure {
                // Nothing ran, so there is no ledger to keep and the next attempt starts clean.
                drop(reservations.take());
                let _runtime = acquire(&directory, "runtime.lock", &request.name)?;
                discard_generation(&directory)?;
                return Err(failure);
            }
            mark("daemon_preflight");
        }
        runtime::startup_remaining_until(started, request.startup_timeout, startup_deadline_ns)?;
        if let Ok(status) = startup_exchange(
            &directory,
            started,
            request.startup_timeout,
            startup_deadline_ns,
        ) {
            let status = observe_startup_status(
                &directory,
                &retained.prepared.context,
                status,
                started,
                request.startup_timeout,
                startup_deadline_ns,
                true,
            )?;
            if status.phase == ManagedPhase::Ready {
                programs.validate()?;
                return selection.apply(self, &retained.prepared.context, || {
                    observe_startup_status(
                        &directory,
                        &retained.prepared.context,
                        status,
                        started,
                        request.startup_timeout,
                        startup_deadline_ns,
                        true,
                    )
                });
            }
            if status.phase == ManagedPhase::Failed {
                return Ok(status);
            }
        } else {
            // A timed-out initial observation cannot stop or replace a retained healthy owner.
            runtime::startup_remaining_until(
                started,
                request.startup_timeout,
                startup_deadline_ns,
            )?;
            // A crashed controller's still-running children keep this lock. Never adopt or kill
            // processes merely because their integer PID appears in a previous record.
            let available = acquire(&directory, "runtime.lock", &request.name)?;
            clear_worker_session(&directory)?;
            if reservations.is_none() {
                reservations = Some(LocalnetPorts::reserve_prepared(&retained.prepared)?);
            }
            let listener_handoff = listeners::FrontendListeners::bind(&directory)?;
            let mut output = directory.open_append("supervisor.log")?;
            mark("supervisor_open");
            let _ = output.write_all(&timeline);
            let errors = output.try_clone()?;
            let mut command = Command::new(programs.worker_launcher(&retained.launcher)?);
            command
                .arg("_managed-worker")
                .arg("--root")
                .arg(self.root())
                .arg("--name")
                .arg(&request.name)
                .stdin(Stdio::from(available.try_clone()?))
                .stdout(output)
                .stderr(errors);
            transport::detach(&mut command);
            directory.write_atomic(
                STATUS,
                &encode(&ManagedStatus {
                    context: retained.prepared.context.clone(),
                    phase: ManagedPhase::Starting,
                    running_peers: 0,
                    failure: None,
                    validators: Vec::new(),
                })?,
                PublishMode::Replace,
            )?;
            // Binary verification and durable status publication consume the caller's same
            // startup budget; the worker must not receive the earlier, larger remainder.
            let remaining = runtime::startup_remaining_until(
                started,
                request.startup_timeout,
                startup_deadline_ns,
            )?;
            let milliseconds = runtime::worker_startup_millis(remaining, request.startup_timeout)?;
            command
                .arg("--startup-timeout-ms")
                .arg(milliseconds.to_string())
                .arg("--startup-deadline-ns")
                .arg(startup_deadline_ns.to_string());
            programs.validate()?;
            // These original native owners remain alive across spawn. This is a source fence,
            // not a claim that pathname execution is atomic with the validation on every OS.
            runtime::startup_remaining_until(
                started,
                request.startup_timeout,
                startup_deadline_ns,
            )?;
            let handoff_deadline = Instant::now()
                .checked_add(runtime::startup_remaining_until(
                    started,
                    request.startup_timeout,
                    startup_deadline_ns,
                )?)
                .ok_or_else(|| Error::Invalid("listener handoff deadline overflow".into()))?;
            let mut worker = command.spawn()?;
            let handoff = listener_handoff.send_to_worker(
                &mut worker,
                &reservations
                    .as_ref()
                    .expect("reserved startup listeners")
                    .reservations,
                handoff_deadline,
            );
            // The inherited original remains held across process loading and admission.
            drop(available);
            // Reap this exact child eventually without blocking the CLI after successful startup.
            thread::spawn(move || {
                let _ = worker.wait();
            });
            if let Err(error) = handoff {
                let cleanup = expire_startup(
                    &directory,
                    &retained.prepared.context,
                    request.startup_timeout,
                );
                return match cleanup {
                    Ok(_) => Err(error.into()),
                    Err(cleanup) => Err(Error::Invalid(format!(
                        "listener handoff failed: {error}; startup cleanup is unconfirmed: {cleanup}"
                    ))),
                };
            }
            // The worker now owns the same bound sockets; there is no release-and-rebind gap.
            drop(reservations.take());
        }
        loop {
            match runtime::startup_remaining_until(
                started,
                request.startup_timeout,
                startup_deadline_ns,
            ) {
                Ok(_) => {}
                Err(Error::Timeout(_)) => {
                    return expire_startup(
                        &directory,
                        &retained.prepared.context,
                        request.startup_timeout,
                    );
                }
                Err(error) => return Err(error),
            }
            if let Ok(status) = startup_exchange(
                &directory,
                started,
                request.startup_timeout,
                startup_deadline_ns,
            ) {
                let status = observe_startup_status(
                    &directory,
                    &retained.prepared.context,
                    status,
                    started,
                    request.startup_timeout,
                    startup_deadline_ns,
                    false,
                )?;
                match status.phase {
                    ManagedPhase::Ready => {
                        programs.validate()?;
                        return selection.apply(self, &retained.prepared.context, || {
                            observe_startup_status(
                                &directory,
                                &retained.prepared.context,
                                status,
                                started,
                                request.startup_timeout,
                                startup_deadline_ns,
                                false,
                            )
                        });
                    }
                    ManagedPhase::Failed | ManagedPhase::Stopped => return Ok(status),
                    ManagedPhase::Starting => {}
                }
            } else if let Ok(bytes) = directory.read(STATUS, MAX_METADATA) {
                let status: ManagedStatus = decode(&bytes)?;
                if status.context != retained.prepared.context {
                    return Err(Error::Invalid(
                        "retained status belongs to another managed identity".into(),
                    ));
                }
                if status.phase == ManagedPhase::Failed && !runtime_owned(&directory)? {
                    return Ok(status);
                }
            }
            thread::sleep(POLL);
        }
    }

    /// Query the authenticated live worker, or report a stopped retained generation.
    ///
    /// # Errors
    /// Missing context, custody failure, or live ownership without a reachable control endpoint.
    pub fn status(&self, name: &str) -> Result<ManagedStatus> {
        self.status_until(name, Instant::now() + transport::IO_TIMEOUT)
    }

    /// Observe the same retained identity without extending a foreground caller's deadline.
    pub(super) fn status_until(&self, name: &str, deadline: Instant) -> Result<ManagedStatus> {
        let directory = self.directory(name)?;
        let retained = generation::read(&directory)?;
        validate_prepared(
            name,
            directory.path(),
            &retained.prepared,
            &retained.root_kind,
        )?;
        let observation_error = match exchange_until(&directory, ControlAction::Status, deadline) {
            Ok(status) => {
                if status.context != retained.prepared.context {
                    return Err(Error::Invalid(
                        "worker status belongs to another managed identity".into(),
                    ));
                }
                return Ok(status);
            }
            Err(error) => error,
        };
        if runtime_owned(&directory)? {
            // An admitted worker may be slow or unreachable. Keep that observation failure;
            // ownership contention describes only the handoff before a session exists.
            if directory.read_optional(WORKER, MAX_METADATA)?.is_some() {
                return Err(observation_error);
            }
            return Err(Error::Busy(name.into()));
        }
        retained_status(&directory, retained.prepared.context, true)
    }

    /// Stop exactly this worker's children while retaining all chain and signer material.
    ///
    /// # Errors
    /// Missing context, competing operation, failed custody or unreconciled process ownership.
    pub fn down(&self, name: &str) -> Result<ManagedStatus> {
        self.down_until(name, Instant::now() + STOP_OBSERVATION_MAXIMUM, None)
    }

    /// Stop only the previously captured generation, refusing a recreated name before IPC.
    ///
    /// # Errors
    /// Changed preparation, custody, competing operation or unconfirmed ownership is refused.
    pub fn down_captured(&self, expected: &PreparedLocalnet) -> Result<ManagedStatus> {
        self.down_until(
            &expected.context.name,
            Instant::now() + STOP_OBSERVATION_MAXIMUM,
            Some(expected),
        )
    }

    // The stop deadline is taken before admission, so admitting the retained generation and
    // observing the worker spend one budget. Tests inject a short bound; no user option or task
    // authorization is introduced.
    fn down_until(
        &self,
        name: &str,
        deadline: Instant,
        expected: Option<&PreparedLocalnet>,
    ) -> Result<ManagedStatus> {
        observe_down(self.admit_down(name, expected)?, deadline)
    }

    // Take the operation lock and authenticate the retained generation a stop applies to.
    fn admit_down<'a>(
        &self,
        name: &'a str,
        expected: Option<&PreparedLocalnet>,
    ) -> Result<DownAdmission<'a>> {
        let directory = self.directory(name)?;
        #[cfg(test)]
        selected_generation_tests::before_operation();
        let operation = acquire(&directory, "operation.lock", name)?;
        let retained = generation::read(&directory)?;
        validate_prepared(
            name,
            directory.path(),
            &retained.prepared,
            &retained.root_kind,
        )?;
        if expected.is_some_and(|expected| expected != &retained.prepared) {
            return Err(Error::Invalid(
                "captured managed generation changed before stop".into(),
            ));
        }
        Ok(DownAdmission {
            name,
            directory,
            _operation: operation,
            retained,
        })
    }

    /// Delete a stopped managed generation after the caller has obtained explicit reset intent.
    ///
    /// This is destructive: all chain state and signer material of the named context is removed.
    /// Running or orphan-owned generations are refused, and unrelated contexts are untouched.
    ///
    /// # Errors
    /// Competing operation, active ownership, malformed name, custody failure or deletion failure.
    pub fn reset(&self, name: &str) -> Result<()> {
        self.reset_selected(name, None)
    }

    /// Delete only the stopped generation whose complete preparation the caller confirmed.
    ///
    /// # Errors
    /// A removed/recreated name, changed preparation, custody or active ownership is refused
    /// before clearing an endpoint or deleting any retained material.
    pub fn reset_captured(&self, expected: &PreparedLocalnet) -> Result<()> {
        self.reset_selected(&expected.context.name, Some(expected))
    }

    fn reset_selected(&self, name: &str, expected: Option<&PreparedLocalnet>) -> Result<()> {
        let directory = self.directory(name)?;
        #[cfg(test)]
        selected_generation_tests::before_operation();
        let _operation = acquire(&directory, "operation.lock", name)?;
        if let Some(expected) = expected {
            let retained = generation::read(&directory)?;
            validate_prepared(
                name,
                directory.path(),
                &retained.prepared,
                &retained.root_kind,
            )?;
            if &retained.prepared != expected {
                return Err(Error::Invalid(
                    "captured managed generation changed before reset".into(),
                ));
            }
        }
        let _runtime = acquire(&directory, "runtime.lock", name)?;
        discard_generation(&directory)?;
        // The ownership directory and locked files remain pinned on every platform. Keep
        // selection resolution explicit: a reset selection should report the missing
        // generation, never silently switch transaction signing to another context.
        Ok(())
    }

    /// Drop a generation that never became ready, when these binaries did not create it.
    ///
    /// Such a generation has no ledger worth keeping, so a rebuild should not have to ask for an
    /// explicit reset. Private roots keep their identity, and anything with a recorded deployment
    /// or call is retained. Returns whether a generation was removed.
    ///
    /// # Errors
    /// Competing operation, unsafe custody, unreadable metadata or deletion failure.
    pub fn discard_unready_generation(&self, request: &LocalnetRequest) -> Result<bool> {
        validate_name(&request.name)?;
        let Some(directory) = self.networks.open_child_optional(&request.name)? else {
            return Ok(false);
        };
        let _operation = acquire(&directory, "operation.lock", &request.name)?;
        let Some(retained) = generation::read_optional(&directory)? else {
            return Ok(false);
        };
        let (launcher, daemon) = request.admit_programs()?.pins()?;
        let last_phase = directory
            .read_optional(STATUS, MAX_METADATA)?
            .map(|bytes| decode::<ManagedStatus>(&bytes))
            .transpose()?
            .map(|status| status.phase);
        let journaled = ["deployments", "calls"].iter().any(|journals| {
            self.root()
                .join(journals)
                .join(&request.name)
                .try_exists()
                .unwrap_or(true)
        });
        if !never_became_ready(
            &retained,
            (&launcher, &daemon),
            directory.read_optional(BECAME_READY, 1)?.is_some(),
            last_phase,
            journaled,
        ) {
            return Ok(false);
        }
        let _runtime = acquire(&directory, "runtime.lock", &request.name)?;
        discard_generation(&directory)?;
        Ok(true)
    }

    /// Select an existing context without exposing its signer or copying its secret config.
    ///
    /// # Errors
    /// The named generation is absent, malformed, or fails private custody checks.
    pub fn select(&self, name: &str) -> Result<ManagedContext> {
        let (context, bytes) = self.prepare_selection(name)?;
        self.root
            .write_atomic("active.json", &bytes, PublishMode::Replace)?;
        Ok(context)
    }

    fn prepare_selection(&self, name: &str) -> Result<(ManagedContext, Vec<u8>)> {
        let context = self.context(Some(name))?;
        Ok((context, encode(&name.to_owned())?))
    }

    /// Load the named context, or the currently selected managed context.
    ///
    /// # Errors
    /// Missing selection, missing generation or malformed retained public metadata.
    pub fn context(&self, name: Option<&str>) -> Result<ManagedContext> {
        let selected: String;
        let name = if let Some(name) = name {
            name
        } else {
            let bytes = self
                .root
                .read_optional("active.json", MAX_METADATA)?
                .ok_or(Error::NoSelection)?;
            selected = decode(&bytes)?;
            &selected
        };
        Ok(self.prepared(name)?.context)
    }

    /// Observe one retained generation's public context, peer endpoints and configuration paths.
    ///
    /// The returned metadata contains no key or token bytes and does not assert process health.
    /// Use [`Self::status`] for authenticated live lifecycle observations.
    ///
    /// # Errors
    /// Missing generation, malformed metadata, escaped paths or unsafe private custody.
    pub fn prepared(&self, name: &str) -> Result<PreparedLocalnet> {
        let directory = self.directory(name)?;
        let retained = generation::read(&directory)?;
        validate_prepared(
            name,
            directory.path(),
            &retained.prepared,
            &retained.root_kind,
        )?;
        Ok(retained.prepared)
    }

    /// List retained contexts in stable name order.
    ///
    /// # Errors
    /// A retained context or its parent cannot be read under private custody.
    pub fn contexts(&self) -> Result<Vec<ManagedContext>> {
        self.networks.revalidate()?;
        let mut names = Vec::new();
        for entry in fs::read_dir(self.networks.path())? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::Invalid("invalid context filename".into()))?;
            validate_name(&name)?;
            if entry.path().join(generation::DIRECTORY).try_exists()? {
                names.push(name);
            }
        }
        names.sort();
        names
            .into_iter()
            .map(|name| self.context(Some(&name)))
            .collect()
    }

    /// Read the bounded tail of one retained peer or supervisor log.
    ///
    /// # Errors
    /// An unknown log, insecure file, or more than one MiB was requested.
    pub fn logs(&self, name: &str, peer: Option<usize>, max_bytes: usize) -> Result<String> {
        if max_bytes == 0 || max_bytes > 1024 * 1024 {
            return Err(Error::Invalid(
                "log tail size must be between 1 byte and one MiB".into(),
            ));
        }
        let directory = self.directory(name)?;
        let retained = generation::read(&directory)?;
        validate_prepared(
            name,
            directory.path(),
            &retained.prepared,
            &retained.root_kind,
        )?;
        let mut file = open_log(&directory, &retained, peer)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(max_bytes as u64)))?;
        let mut bytes = Vec::new();
        file.take(max_bytes as u64).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Current length of one retained log, where following it starts.
    ///
    /// # Errors
    /// An unknown log, insecure file, or a read failure.
    pub fn log_len(&self, name: &str, peer: Option<usize>) -> Result<u64> {
        let directory = self.directory(name)?;
        let retained = generation::read(&directory)?;
        Ok(open_log(&directory, &retained, peer)?.metadata()?.len())
    }

    /// Read what one retained log gained after `offset`, for following it.
    ///
    /// Returns the new text and the offset to continue from. A log that shrank, as after a
    /// reset, is read from its start.
    ///
    /// # Errors
    /// An unknown log, insecure file, or a read failure.
    pub fn logs_since(
        &self,
        name: &str,
        peer: Option<usize>,
        offset: u64,
    ) -> Result<(String, u64)> {
        let directory = self.directory(name)?;
        let retained = generation::read(&directory)?;
        let mut file = open_log(&directory, &retained, peer)?;
        let length = file.metadata()?.len();
        let start = if offset > length { 0 } else { offset };
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(1024 * 1024).read_to_end(&mut bytes)?;
        let next = start + bytes.len() as u64;
        Ok((String::from_utf8_lossy(&bytes).into_owned(), next))
    }
}

fn open_log(
    directory: &PrivateDirectory,
    retained: &RetainedLocalnet,
    peer: Option<usize>,
) -> Result<File> {
    let log_name = match peer {
        Some(index) => retained
            .prepared
            .peers
            .get(index)
            .ok_or_else(|| Error::Invalid("localnet peer index must be 0..3".into()))?
            .log_name
            .as_str(),
        None => "supervisor.log",
    };
    match directory.open_read(log_name) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(Error::Invalid(peer.map_or_else(
                || "the supervisor has not written a log yet".into(),
                |index| {
                    format!("validator {index} has not written a log yet; it may not have started")
                },
            )))
        }
        Err(error) => Err(error.into()),
    }
}

/// Whether a generation was recorded against other binaries, or the same ones somewhere else.
fn programs_changed(retained: &RetainedLocalnet, launcher: &BinaryPin, daemon: &BinaryPin) -> bool {
    retained.launcher.blake3 != launcher.blake3
        || retained.launcher.path != launcher.path
        || retained.daemon.blake3 != daemon.blake3
        || retained.daemon.path != daemon.path
}

/// Decide whether a retained generation can be dropped instead of refused after a rebuild.
///
/// Older stores have no readiness marker, so the last status and any journal also protect them.
pub(super) fn never_became_ready(
    retained: &RetainedLocalnet,
    (launcher, daemon): (&BinaryPin, &BinaryPin),
    marked_ready: bool,
    last_phase: Option<ManagedPhase>,
    journaled: bool,
) -> bool {
    matches!(retained.root_kind, RootKind::Global)
        && programs_changed(retained, launcher, daemon)
        && !marked_ready
        && !journaled
        && matches!(
            last_phase,
            None | Some(ManagedPhase::Failed | ManagedPhase::Starting)
        )
}

/// Only an unattached standard localnet may move to rebuilt binaries while keeping its ledger.
fn can_adopt_programs(retained: &RetainedLocalnet) -> bool {
    matches!(retained.root_kind, RootKind::Global)
        && retained.prepared.service_profile == crate::localnet::LocalnetServiceProfile::Standard
}

/// Move a stopped developer network to rebuilt binaries when they can still open it.
///
/// The daemon checks the retained configuration against the signed genesis, which is what a real
/// start would do. A change in the signed execution policy therefore still asks for a reset.
pub(super) fn adopt_rebuilt_programs(
    directory: &PrivateDirectory,
    name: &str,
    retained: RetainedLocalnet,
    launcher: BinaryPin,
    daemon: BinaryPin,
    deadline: Instant,
    timeout: Duration,
) -> Result<RetainedLocalnet> {
    if runtime_owned(directory)? {
        return Err(Error::RuntimeMismatch(format!(
            "managed environment `{name}` is running on binaries that have since been rebuilt; stop it with `kagami localnet down {name}`, then run `kagami localnet up {name}`"
        )));
    }
    if !can_adopt_programs(&retained) {
        return Err(Error::RuntimeMismatch(format!(
            "managed environment `{name}` was created by different kagami and iroha3d binaries; start it with that original installation, or run `kagami localnet reset {name}` to recreate it with these binaries (reset discards its ledger)"
        )));
    }
    if let Some(reason) = preflight::daemon_refusal(
        &daemon.path,
        &retained.prepared.peers[0].config_path,
        &retained.root_kind,
        deadline,
        timeout,
    )? {
        return Err(Error::RuntimeMismatch(format!(
            "managed environment `{name}` was created by different kagami and iroha3d binaries, and these cannot open it: {reason}\nRebuild the original code, or run `kagami localnet reset {name}` to recreate it with these binaries (reset discards its ledger)."
        )));
    }
    let adopted = RetainedLocalnet {
        launcher,
        daemon,
        ..retained
    };
    generation::replace_programs(directory, &adopted)?;
    Ok(adopted)
}

/// Remove one stopped generation. The caller holds both ownership locks.
fn discard_generation(directory: &PrivateDirectory) -> Result<()> {
    directory.revalidate()?;
    // The stopped State backend hard-links immutable shards between retained heights.
    // Check every alias within its own peer store before removing generation metadata.
    for index in 0..crate::localnet::MANAGED_PEERS {
        let peer = format!("peer{index}");
        directory.clear_snapshot_subtree(&[
            generation::DIRECTORY,
            "nodes",
            &peer,
            "state",
            "tiered_state",
        ])?;
    }
    transport::clear_stopped_endpoint(directory)?;
    directory.clear_contents_preserving(&["operation.lock", "runtime.lock"])?;
    Ok(())
}

pub(super) fn acquire(directory: &PrivateDirectory, file: &str, name: &str) -> Result<File> {
    let lock = directory.open_ownership_lock(file).map_err(|error| {
        if ownership_contended(&error) {
            Error::Busy(name.into())
        } else {
            error.into()
        }
    })?;
    lock.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => Error::Busy(name.into()),
        fs::TryLockError::Error(error) => error.into(),
    })?;
    Ok(lock)
}

fn runtime_owned(directory: &PrivateDirectory) -> Result<bool> {
    file_owned(directory, "runtime.lock")
}

fn file_owned(directory: &PrivateDirectory, name: &str) -> Result<bool> {
    let lock = match directory.open_ownership_lock(name) {
        Ok(lock) => lock,
        Err(error) if ownership_contended(&error) => return Ok(true),
        Err(error) => return Err(error.into()),
    };
    match lock.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

fn ownership_contended(error: &std::io::Error) -> bool {
    // The native ownership opener alone maps Windows writer-share contention to WouldBlock.
    // Inherited duplicates retain that exclusion independently of process-owned LockFileEx.
    cfg!(windows) && error.kind() == std::io::ErrorKind::WouldBlock
}

#[cfg(test)]
pub(super) fn pin_binary(path: &Path) -> Result<BinaryPin> {
    super::program::NativeProgram::capture(path)?.pin()
}

#[cfg(test)]
pub(super) fn verify_binary(pin: &BinaryPin) -> Result<()> {
    super::program::NativeProgram::matching(pin)?.validate()?;
    Ok(())
}

pub(super) fn validate_prepared(
    name: &str,
    root: &Path,
    prepared: &PreparedLocalnet,
    root_kind: &RootKind,
) -> Result<()> {
    let generation_root = root.join(generation::DIRECTORY);
    let root = generation_root.as_path();
    if prepared.context.name != name || prepared.peers.len() != 4 {
        return Err(Error::Invalid(
            "prepared localnet must bind its exact name and four validators".into(),
        ));
    }
    match root_kind {
        RootKind::Global
            if prepared.context.dataspace_id != 0
                || prepared.context.dataspace_alias != "universal" =>
        {
            return Err(Error::Invalid(
                "global localnet must bind the universal dataspace".into(),
            ));
        }
        RootKind::Private { spec } => {
            if prepared.service_profile != crate::localnet::LocalnetServiceProfile::Standard {
                return Err(Error::Invalid(
                    "private roots cannot retain a service-authority profile".into(),
                ));
            }
            spec.validate()
                .map_err(|_| Error::Invalid("invalid retained private-root SNS identity".into()))?;
            if prepared.context.dataspace_id != spec.dataspace_id.as_u64()
                || prepared.context.dataspace_alias != spec.dataspace_alias
            {
                return Err(Error::Invalid(
                    "private context differs from its immutable root identity".into(),
                ));
            }
        }
        RootKind::Global => {}
    }
    let mut endpoints = std::collections::BTreeSet::new();
    let mut configs = std::collections::BTreeSet::new();
    let mut logs = std::collections::BTreeSet::new();
    for peer in &prepared.peers {
        let url: url::Url = peer
            .torii_url
            .parse()
            .map_err(|_| Error::Invalid("invalid managed Torii URL".into()))?;
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || url.port().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !endpoints.insert(peer.torii_url.clone())
        {
            return Err(Error::Invalid(
                "managed Torii endpoints must be distinct bare IPv4 loopback HTTP origins".into(),
            ));
        }
        if !confined_path(root, &peer.config_path)?
            || !configs.insert(peer.config_path.clone())
            || peer.log_name.contains(['/', '\\'])
            || Path::new(&peer.log_name).extension() != Some(std::ffi::OsStr::new("log"))
            || peer.log_name.starts_with('.')
            || peer.log_name == "supervisor.log"
            || !logs.insert(peer.log_name.clone())
        {
            return Err(Error::Invalid(
                "managed configs and log names must be distinct and confined to the generation"
                    .into(),
            ));
        }
        iroha_fs::read_private(&peer.config_path, MAX_METADATA)?;
    }
    if prepared.context.torii_url != prepared.peers[0].torii_url
        || !confined_path(root, &prepared.context.client_config)?
    {
        return Err(Error::Invalid(
            "client context must belong to this generation and its first validator".into(),
        ));
    }
    iroha_fs::read_private(&prepared.context.client_config, MAX_METADATA)?;
    if let RootKind::Private { spec } = root_kind {
        let generation =
            prepared.context.client_config.parent().ok_or_else(|| {
                Error::Invalid("private context has no generation directory".into())
            })?;
        crate::sora_network::verify_private_root(generation, prepared, spec)?;
    } else {
        crate::localnet::service_authorities::validate_retained(prepared)?;
    }
    Ok(())
}

fn confined_path(root: &Path, path: &Path) -> Result<bool> {
    use std::path::Component;
    // Do not normalize a malicious retained path into an allowed one: exact canonical spelling
    // is part of the context binding, and the custody reader subsequently pins every component.
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        || !path.starts_with(root)
    {
        return Ok(false);
    }
    let is_canonical = |candidate: &Path| -> std::io::Result<bool> {
        let canonical = candidate.canonicalize()?;
        // Windows returns a verbatim drive path even for an ordinary drive
        // input. Account only for that prefix, keeping the entire name exact.
        #[cfg(windows)]
        if let Some(Component::Prefix(prefix)) = candidate.components().next() {
            match prefix.kind() {
                std::path::Prefix::Disk(_) => {
                    let mut expected = std::ffi::OsString::from(r"\\?\");
                    expected.push(candidate.as_os_str());
                    return Ok(canonical.as_os_str() == expected);
                }
                std::path::Prefix::VerbatimDisk(_) => {}
                _ => return Ok(false),
            }
        }
        Ok(canonical.as_os_str() == candidate.as_os_str())
    };
    Ok(is_canonical(path)? && is_canonical(root)?)
}

pub(super) fn exchange(
    directory: &PrivateDirectory,
    action: ControlAction,
) -> Result<ManagedStatus> {
    let worker: WorkerRecord = decode(&directory.read(WORKER, MAX_METADATA)?)?;
    transport::request(
        directory,
        &ControlRequest {
            token: worker.token,
            action,
        },
    )
}

/// Retain the original worker session and bound its typed reply by the caller's deadline.
pub(super) fn exchange_until(
    directory: &PrivateDirectory,
    action: ControlAction,
    deadline: Instant,
) -> Result<ManagedStatus> {
    let worker: WorkerRecord = decode(&directory.read(WORKER, MAX_METADATA)?)?;
    transport::request_as_until(
        directory,
        &ControlRequest {
            token: worker.token,
            action,
        },
        deadline,
    )
}

/// Charge status I/O to the original local and suspend-inclusive startup clocks.
pub(super) fn startup_exchange(
    directory: &PrivateDirectory,
    started: Instant,
    timeout: Duration,
    startup_deadline_ns: u128,
) -> Result<ManagedStatus> {
    // Sample before reading either remainder: conversion to an Instant can only shorten it.
    let observed_at = Instant::now();
    let remaining = runtime::startup_remaining_until(started, timeout, startup_deadline_ns)?;
    exchange_until(directory, ControlAction::Status, observed_at + remaining)
}

// Only a public status observer may interpret a competing operation lock as a foreground
// handoff. Down already holds that operation lock and proves runtime availability itself.
fn retained_status(
    directory: &PrivateDirectory,
    context: ManagedContext,
    foreground_handoff: bool,
) -> Result<ManagedStatus> {
    if let Some(bytes) = directory.read_optional(STATUS, MAX_METADATA)? {
        let mut last: ManagedStatus = decode(&bytes)?;
        if last.context != context {
            return Err(Error::Invalid(
                "retained status belongs to another context".into(),
            ));
        }
        if last.phase != ManagedPhase::Stopped {
            if foreground_handoff
                && last.phase == ManagedPhase::Starting
                && file_owned(directory, "operation.lock")?
            {
                // The foreground operation publishes Starting before native spawn; its
                // lock distinguishes that small handoff window from a crashed owner.
                last.running_peers = 0;
                last.retain_validator_exits();
                return Ok(last);
            }
            if last.phase != ManagedPhase::Failed {
                last.failure = Some(
                    "the background controller stopped unexpectedly; inspect its retained log"
                        .into(),
                );
            }
            last.phase = ManagedPhase::Failed;
            last.running_peers = 0;
            // Without a live owner no retained process observation is current; exits remain.
            last.retain_validator_exits();
            return Ok(last);
        }
    }
    Ok(ManagedStatus {
        context,
        phase: ManagedPhase::Stopped,
        running_peers: 0,
        failure: None,
        validators: Vec::new(),
    })
}

/// A stop admitted under its operation lock; observation keeps that lock until it returns.
struct DownAdmission<'a> {
    name: &'a str,
    directory: PrivateDirectory,
    _operation: File,
    retained: RetainedLocalnet,
}

// One observation deadline covers session admission, terminal reply and original-owner exit.
fn observe_down(admission: DownAdmission<'_>, deadline: Instant) -> Result<ManagedStatus> {
    let DownAdmission {
        name,
        directory,
        _operation,
        retained,
    } = admission;
    let context = retained.prepared.context.clone();
    let mut stopped = None;
    loop {
        if Instant::now() >= deadline {
            return Err(Error::Busy(name.into()));
        }
        match acquire(&directory, "runtime.lock", name) {
            Ok(_runtime) => {
                // The inherited spawn gate prevents a delayed child from entering after
                // this availability proof. Retain it while closing public native custody.
                let current = generation::read(&directory)?;
                if encode(&current)? != encode(&retained)? {
                    return Err(Error::Invalid(
                        "managed generation changed during stop".into(),
                    ));
                }
                let status = match stopped {
                    Some(status) => status,
                    None => retained_status(&directory, context.clone(), false)?,
                };
                directory.revalidate()?;
                if Instant::now() >= deadline {
                    return Err(Error::Busy(name.into()));
                }
                return Ok(status);
            }
            Err(Error::Busy(_)) => {}
            Err(error) => return Err(error),
        }
        if stopped.is_none() {
            if let Some(status) =
                exchange_optional(&directory, ControlAction::Down, &retained, deadline)?
            {
                if status.context != context {
                    return Err(Error::Invalid(
                        "worker stop belongs to another managed identity".into(),
                    ));
                }
                if !matches!(status.phase, ManagedPhase::Stopped | ManagedPhase::Failed)
                    || status.running_peers != 0
                {
                    return Err(Error::Invalid(
                        "worker stop did not prove terminal zero-peer cleanup".into(),
                    ));
                }
                stopped = Some(status);
            } else {
                // Genuine initial session absence is a pre-session owner, never stopped
                // evidence. Native custody, malformed records and transport errors refuse.
                #[cfg(test)]
                pre_session_tests::before_wait();
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        // Observe-only: the deadline a validated terminal reply leaves the owner wait with.
        #[cfg(test)]
        pre_session_tests::owner_wait(stopped.is_some(), deadline);
        if remaining.is_zero() {
            return Err(Error::Busy(name.into()));
        }
        thread::sleep(POLL.min(remaining));
    }
}

// Only the initial native record absence waits for an already-owned worker's session.
// Present metadata uses the same exact decoder and authenticated transport as exchange.
fn exchange_optional(
    directory: &PrivateDirectory,
    action: ControlAction,
    retained: &RetainedLocalnet,
    deadline: Instant,
) -> Result<Option<ManagedStatus>> {
    let context = &retained.prepared.context;
    let Some(bytes) = directory.read_optional(WORKER, MAX_METADATA)? else {
        return Ok(None);
    };
    let worker: WorkerRecord = decode(&bytes)?;
    let original = directory.open_retained_private(WORKER)?;
    let snapshot = original.snapshot()?;
    if directory.read(WORKER, MAX_METADATA)?.as_slice() != bytes.as_slice()
        || original.snapshot()? != snapshot
    {
        return Err(Error::Invalid(
            "worker session changed during admission".into(),
        ));
    }
    #[cfg(test)]
    pre_session_tests::before_request();
    let observed = transport::request_observed_until(
        directory,
        &ControlRequest {
            token: worker.token,
            action,
        },
        deadline,
    );
    match observed {
        Ok(status) => Ok(Some(status)),
        Err(transport::RequestFailure::Refused(error)) => Err(error.into()),
        Err(transport::RequestFailure::Unavailable(error)) => {
            let error = Error::from(error);
            // A closing supervisor can drop the authenticated stream just before its
            // runtime gate. Observe that gate without resending Down or extending its deadline.
            let stream_eof =
                matches!(&error, Error::Io(io) if io.kind() == std::io::ErrorKind::UnexpectedEof);
            let release_by = deadline.min(Instant::now() + STOP_REPLY_ALLOWANCE);
            let _runtime = loop {
                match acquire(directory, "runtime.lock", &context.name) {
                    Ok(runtime) => break runtime,
                    Err(Error::Busy(_)) if stream_eof && Instant::now() < release_by => {
                        #[cfg(test)]
                        pre_session_tests::before_wait();
                        thread::sleep(
                            POLL.min(release_by.saturating_duration_since(Instant::now())),
                        );
                        if Instant::now() >= release_by {
                            return Err(error);
                        }
                    }
                    Err(Error::Busy(_)) => return Err(error),
                    Err(refusal) => return Err(refusal),
                }
            };
            // Only a closed original owner may reconcile an unavailable peer. The admitted
            // session's native object, exact metadata and bytes must remain unchanged.
            if original.snapshot()? != snapshot
                || directory.read(WORKER, MAX_METADATA)?.as_slice() != bytes.as_slice()
            {
                return Err(Error::Invalid("worker session changed during stop".into()));
            }
            let current = generation::read(directory)?;
            if encode(&current)? != encode(retained)? {
                return Err(Error::Invalid(
                    "managed generation changed during stop".into(),
                ));
            }
            let Some(saved) = directory.read_optional(STATUS, MAX_METADATA)? else {
                return Err(error);
            };
            let status: ManagedStatus = decode(&saved)?;
            if status.context != *context {
                return Err(Error::Invalid(
                    "retained cleanup belongs to another managed identity".into(),
                ));
            }
            if !matches!(status.phase, ManagedPhase::Stopped | ManagedPhase::Failed)
                || status.running_peers != 0
            {
                return Err(error);
            }
            if original.snapshot()? != snapshot {
                return Err(Error::Invalid("worker session changed during stop".into()));
            }
            directory.revalidate()?;
            Ok(Some(status))
        }
    }
}

pub(super) fn observe_startup_status(
    directory: &PrivateDirectory,
    context: &ManagedContext,
    status: ManagedStatus,
    started: Instant,
    timeout: Duration,
    startup_deadline_ns: u128,
    initial_observation: bool,
) -> Result<ManagedStatus> {
    if status.context != *context {
        return Err(Error::Invalid(
            "worker status belongs to another managed identity".into(),
        ));
    }
    // IPC consumes the same foreground budget. Do not select a late Ready. An initial
    // observation of a previously ready worker belongs to a prior successful invocation:
    // a slow repeated `up` must not stop that healthy retained network.
    match runtime::startup_remaining_until(started, timeout, startup_deadline_ns) {
        Ok(_) => Ok(status),
        Err(Error::Timeout(_)) => {
            if initial_observation && status.phase == ManagedPhase::Ready {
                return Err(Error::Timeout(timeout));
            }
            expire_startup(directory, context, timeout)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn expire_startup(
    directory: &PrivateDirectory,
    context: &ManagedContext,
    timeout: Duration,
) -> Result<ManagedStatus> {
    // Readiness has already expired. This separate ordinary IPC budget observes the owner's
    // cancellation/cleanup result; a timeout still cannot establish that cleanup completed.
    if let Ok(status) = exchange(directory, ControlAction::StartupExpired) {
        if status.context != *context {
            return Err(Error::Invalid(
                "startup cancellation belongs to another managed identity".into(),
            ));
        }
        if status.phase == ManagedPhase::Failed && status.running_peers == 0 {
            return Ok(status);
        }
    }
    // A worker already shutting down may not answer. Its own same bounded deadline still
    // publishes the closed failure; never replace that evidence with a fabricated stopped state.
    Err(Error::Timeout(timeout))
}

// Called only while the foreground holds operation.lock and the transferable runtime.lock.
pub(super) fn clear_worker_session(directory: &PrivateDirectory) -> Result<()> {
    directory.remove_private(WORKER)?;
    transport::clear_stopped_endpoint(directory)?;
    directory.revalidate()?;
    Ok(())
}

#[test]
fn ownership_contention_uses_only_the_platform_ownership_opener_class() {
    assert_eq!(
        ownership_contended(&std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        cfg!(windows)
    );
    assert!(!ownership_contended(&std::io::Error::from(
        std::io::ErrorKind::PermissionDenied
    )));
    assert!(!ownership_contended(&std::io::Error::from_raw_os_error(32)));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn port_reservations_close_owned_sockets_on_drop() {
    use std::os::fd::AsRawFd as _;

    const CHILD_ENV: &str = "IROHA_TEST_PORT_RESERVATION_DROP_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        // No other test may allocate descriptors between drop and inspection. Network
        // endpoints remain globally reusable, even in an otherwise isolated test process.
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "managed::store::port_reservations_close_owned_sockets_on_drop",
                "--test-threads=1",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "socket drop child failed: {}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr),
        );
        return;
    }

    let ports = LocalnetPorts::reserve().unwrap();
    let descriptors: Vec<_> = ports
        .reservations
        .iter()
        .map(|listener| format!("/dev/fd/{}", listener.as_raw_fd()))
        .collect();
    assert_eq!(descriptors.len(), 8);
    for descriptor in &descriptors {
        fs::metadata(descriptor).expect("reserved socket descriptor is live");
    }
    drop(ports);
    for descriptor in &descriptors {
        let error = fs::metadata(descriptor).expect_err("reservation retained a socket after drop");
        assert!(
            error.kind() == std::io::ErrorKind::NotFound
                || error.raw_os_error() == Some(rustix::io::Errno::BADF.raw_os_error()),
            "unexpected descriptor inspection error: {error}",
        );
    }
}

#[cfg(test)]
#[path = "pre_session_down_tests.rs"]
mod pre_session_tests;

#[cfg(test)]
#[path = "selected_generation_tests.rs"]
mod selected_generation_tests;

#[cfg(test)]
#[path = "startup_selection_tests.rs"]
mod startup_selection_tests;
