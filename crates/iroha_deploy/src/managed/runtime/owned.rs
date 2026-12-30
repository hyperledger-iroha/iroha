//! Directly owned validator handles and background tasks remain fenced until their owner exits.

use super::*;
use crate::localnet::service_authorities::{
    RetainedGatewayCompliancePlan, RetainedProviderServicePlan,
};
use crate::managed::{
    gateway_compliance::LiveGatewayProcess,
    generated_service_runtime::{
        CatalogLaunchReads, GeneratedServiceRuntime, GeneratedServiceRuntimeRevision,
    },
    native_operation::{ManagedTransactionFinality, invalid},
    stream_token_custody::RetainedCustodyEnrollment,
};
use iroha_data_model::sorafs::capacity::ProviderId;
use std::sync::Mutex;

/// Exact original and opaque renderer revision retained for every owned launch.
pub(super) struct GeneratedLaunch {
    owner: Arc<GeneratedServiceRuntime>,
    revision: Arc<GeneratedServiceRuntimeRevision>,
    original: PreparedLocalnet,
    active: AtomicBool,
}
impl GeneratedLaunch {
    pub(super) fn new(
        owner: Arc<GeneratedServiceRuntime>,
        revision: GeneratedServiceRuntimeRevision,
        original: &PreparedLocalnet,
    ) -> Result<Arc<Self>> {
        owner.validate_for(original, &revision)?;
        Ok(Arc::new(Self {
            owner,
            revision: Arc::new(revision),
            original: original.clone(),
            active: AtomicBool::new(true),
        }))
    }

    fn validate(&self) -> Result<()> {
        self.validate_with(None)
    }

    fn validate_with(&self, imports: Option<&mut CatalogLaunchReads<'_>>) -> Result<()> {
        #[cfg(all(test, unix))]
        tests::batch_validation_tests::revision(imports.is_some());
        self.require_active()?;
        self.owner
            .validate_catalog_launch(&self.original, &self.revision, imports)?;
        self.require_active()
    }

    fn require_active(&self) -> Result<()> {
        if !self.active.load(Ordering::Acquire) {
            return Err(invalid("the original generated launch is stopping"));
        }
        Ok(())
    }

    fn command(
        &self,
        daemon: &std::path::Path,
        index: usize,
        reads: Option<&mut CatalogLaunchReads<'_>>,
    ) -> Result<Command> {
        self.validate_with(reads)?;
        let peer = self.revision.peer(index)?;
        let mut command = Command::new(daemon);
        command
            .arg("--sora")
            .arg("--config")
            .arg(peer.path())
            .arg("--config-blake3")
            .arg(hex::encode(peer.blake3()))
            .current_dir(self.revision.cwd());
        Ok(command)
    }
}

#[derive(Default)]
pub(super) struct PeerProcesses {
    pub(super) children: Vec<Arc<Mutex<Child>>>,
    launch: Option<Arc<GeneratedLaunch>>,
    background: Option<BackgroundTasks>,
}

// Fixed task slots belong to the same owner as the actual child handles. Receivers carry
// outcomes only; they cannot witness thread exit or release the original runtime ownership.
struct BackgroundTasks {
    cancelled: Arc<AtomicBool>,
    activation: Option<thread::JoinHandle<()>>,
    refresh: Option<thread::JoinHandle<()>>,
    attachment: Option<remote::AttachmentWorker>,
    replacement_panicked: bool,
}
impl BackgroundTasks {
    fn join_slot(slot: &mut Option<thread::JoinHandle<()>>, role: &str) -> Result<()> {
        slot.take().map_or_else(
            || Ok(()),
            |task| {
                task.join()
                    .map_err(|_| Error::Invalid(format!("owned {role} task panicked")))
            },
        )
    }

    fn join_all(&mut self) -> Result<()> {
        // Retain every result: a panic must neither detach the other tasks nor leave its
        // consumed handle pending for a later cleanup. No child mutex is held here.
        let activation = Self::join_slot(&mut self.activation, "activation").err();
        let refresh = Self::join_slot(&mut self.refresh, "maintenance").err();
        let attachment = self.attachment.take().and_then(|task| task.join().err());
        let earlier = std::mem::take(&mut self.replacement_panicked)
            .then(|| invalid("owned background task panicked before replacement"));
        let failures = [activation, refresh, attachment, earlier];
        let mut failures = failures.into_iter().flatten();
        failures.next().map_or_else(
            || Ok(()),
            |first| {
                let message = failures.fold(first.to_string(), |mut message, error| {
                    message.push_str("; ");
                    message.push_str(&error.to_string());
                    message
                });
                Err(Error::Invalid(message))
            },
        )
    }
}

impl PeerProcesses {
    pub(super) fn with_background(cancelled: Arc<AtomicBool>) -> Self {
        Self {
            children: Vec::new(),
            launch: None,
            background: Some(BackgroundTasks {
                cancelled,
                activation: None,
                refresh: None,
                attachment: None,
                replacement_panicked: false,
            }),
        }
    }

    pub(super) fn spawn_activation(
        &mut self,
        action: impl FnOnce() + Send + 'static,
    ) -> Result<()> {
        let tasks = self
            .background
            .as_mut()
            .ok_or_else(|| invalid("owned background task scope is absent"))?;
        if let Err(error) = BackgroundTasks::join_slot(&mut tasks.activation, "activation") {
            tasks.replacement_panicked = true;
            return Err(error);
        }
        tasks.activation = Some(thread::Builder::new().spawn(action)?);
        Ok(())
    }

    pub(super) fn spawn_refresh(&mut self, action: impl FnOnce() + Send + 'static) -> Result<()> {
        let tasks = self
            .background
            .as_mut()
            .ok_or_else(|| invalid("owned background task scope is absent"))?;
        if let Err(error) = BackgroundTasks::join_slot(&mut tasks.refresh, "maintenance") {
            tasks.replacement_panicked = true;
            return Err(error);
        }
        tasks.refresh = Some(thread::Builder::new().spawn(action)?);
        Ok(())
    }

    pub(super) fn attachment(&self) -> Option<&remote::AttachmentWorker> {
        self.background.as_ref()?.attachment.as_ref()
    }

    pub(super) fn start_attachment(
        &mut self,
        store: &ManagedStore,
        name: &str,
        prepared: &PreparedLocalnet,
    ) -> Result<()> {
        let tasks = self
            .background
            .as_mut()
            .ok_or_else(|| invalid("owned background task scope is absent"))?;
        if tasks
            .attachment
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return Err(invalid("original attachment task is still active"));
        }
        if let Some(previous) = tasks.attachment.take()
            && let Err(error) = previous.join()
        {
            tasks.replacement_panicked = true;
            return Err(error);
        }
        tasks.attachment =
            remote::AttachmentWorker::start(store, name, prepared, Arc::clone(&tasks.cancelled))?;
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn from_children(children: Vec<Child>) -> Self {
        Self {
            children: children
                .into_iter()
                .map(|child| Arc::new(Mutex::new(child)))
                .collect(),
            launch: None,
            background: None,
        }
    }

    pub(super) fn generated(
        &self,
    ) -> Result<Option<(Arc<GeneratedServiceRuntime>, [OwnedGateway; 3])>> {
        self.launch
            .as_ref()
            .map(|launch| {
                self.gateways()
                    .map(|gateways| (Arc::clone(&launch.owner), gateways))
            })
            .transpose()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "A restart receives its custody directory, record, ownership lock, daemon pin, launch, listeners and budget explicitly."
    )]
    pub(super) fn start(
        &mut self,
        directory: &PrivateDirectory,
        retained: &RetainedLocalnet,
        ownership: &File,
        daemon: &super::super::program::NativeProgram,
        launch: Option<Arc<GeneratedLaunch>>,
        listeners: Option<&super::super::listeners::WorkerListeners>,
        budget: &activation::Budget,
    ) -> Result<()> {
        if !self.children.is_empty() || self.launch.is_some() {
            return Err(invalid("the owned generation must stop before restarting"));
        }
        let mut reads = if let Some(launch) = &launch {
            if launch.original != retained.prepared
                || !matches!(retained.root_kind, RootKind::Global)
            {
                return Err(invalid(
                    "generated launch differs from its original global generation",
                ));
            }
            // Keep only immutable checkpoint imports through this start. Each command still
            // reopens its custody and configuration after opening its peer log.
            let mut reads = launch.owner.catalog_launch_reads();
            launch.validate_with(Some(&mut reads))?;
            Some(reads)
        } else {
            None
        };
        if daemon.path() != retained.daemon.path.as_path() {
            return Err(invalid("daemon differs from the retained runtime path"));
        }
        if daemon.pin()?.blake3 != retained.daemon.blake3 {
            return Err(invalid("daemon differs from the retained runtime contents"));
        }
        // Check every seat before dispatching any child. A launch marker or a
        // missing store can never authorize another installation.
        let generation = directory.open_child(generation::DIRECTORY)?;
        for index in 0..retained.prepared.peers.len() {
            let (records, log) = match retained.root_kind {
                RootKind::Global => crate::localnet::managed_record_paths(generation.path(), index),
                RootKind::Private { .. } => {
                    crate::sora_network::managed_record_paths(generation.path(), index)
                }
            };
            crate::first_boot::require_managed_history(&records, &log)?;
        }
        generation.revalidate()?;
        self.launch.clone_from(&launch);
        for (index, peer) in retained.prepared.peers.iter().enumerate() {
            let log = directory.open_append(&peer.log_name)?;
            let mut command = match &self.launch {
                Some(launch) => launch.command(&retained.daemon.path, index, reads.as_mut())?,
                None => daemon_command(
                    &retained.daemon.path,
                    &peer.config_path,
                    &retained.root_kind,
                )?,
            };
            command
                .stdin(Stdio::from(ownership.try_clone()?))
                .stdout(log.try_clone()?)
                .stderr(log);
            if let Some(listeners) = listeners {
                // The timestamp precedes the remaining-budget read, so argument construction
                // cannot grant the daemon time beyond this owner's original deadline.
                let now = iroha_primitives::time::native_continuous_clock_nanos()?;
                let remaining = budget
                    .check()
                    .map_err(|failure| Error::Invalid(failure.message()))?;
                let deadline = now
                    .checked_add(remaining.as_nanos())
                    .ok_or_else(|| invalid("listener handoff deadline overflow"))?;
                command
                    .arg("--managed-listeners")
                    .arg(listeners.directory())
                    .arg("--managed-listener-deadline-ns")
                    .arg(deadline.to_string());
            }
            daemon.validate()?;
            self.children
                .push(Arc::new(Mutex::new(spawn_with_launch_fence(
                    directory,
                    index,
                    &mut command,
                    daemon,
                    budget,
                )?)));
        }
        if let Some(listeners) = listeners {
            // Keep a storage restart's own diagnostic. At first launch the daemons
            // still have to validate their configurations before adopting sockets.
            if budget.progress.phase() == progress::Phase::ValidatorStart {
                budget.progress.enter(progress::Phase::ValidatorListeners);
                startup_mark(budget.started, "validators_spawned");
            }
            // Own every spawned process before waiting for any one daemon to finish preparing.
            // On error the worker still has all child handles for normal shutdown.
            let mut children = self
                .children
                .iter()
                .map(|child| child.lock().map_err(|_| invalid("owned child lock failed")))
                .collect::<Result<Vec<_>>>()?;
            let [first, second, third, fourth] = children.as_mut_slice() else {
                return Err(invalid(
                    "managed listener handoff requires four owned children",
                ));
            };
            listeners.send_to_children(
                [first, second, third, fourth],
                budget
                    .deadline()
                    .map_err(|failure| Error::Invalid(failure.message()))?,
            )?;
        }
        if let Some(launch) = &self.launch {
            launch.validate_with(reads.as_mut())?;
        }
        Ok(())
    }

    /// Capture only original process handles on the control thread. The caller must
    /// validate the selected launch, plans and children in the bounded operation.
    pub(super) fn defer_gateways(&self) -> Result<GatewaySelection> {
        let launch = self
            .launch
            .as_ref()
            .ok_or_else(|| invalid("generated launch absent"))?;
        let children: &[_; 4] = self
            .children
            .as_slice()
            .try_into()
            .map_err(|_| invalid("generated gateway has no complete owned committee"))?;
        Ok(GatewaySelection {
            launch: Arc::clone(launch),
            children: children.clone(),
        })
    }

    pub(super) fn gateway(&self, provider: ProviderId) -> Result<OwnedGateway> {
        self.defer_gateways()?.gateway(provider)
    }

    pub(super) fn gateways(&self) -> Result<[OwnedGateway; 3]> {
        self.defer_gateways()?.open()
    }

    #[cfg(test)]
    pub(super) fn any_exited(&mut self) -> Result<bool> {
        Ok(self.first_exit()?.is_some())
    }

    /// The lowest-index owned validator that has exited, with its native exit status.
    pub(super) fn first_exit(&mut self) -> Result<Option<(u8, std::process::ExitStatus)>> {
        for (index, child) in self.children.iter().enumerate() {
            if let Some(status) = child
                .lock()
                .map_err(|_| invalid("owned child lock failed"))?
                .try_wait()?
            {
                let index = u8::try_from(index)
                    .map_err(|_| invalid("owned validator index exceeds the committee bound"))?;
                return Ok(Some((index, status)));
            }
        }
        Ok(None)
    }

    /// One `Running` observation per owned child, in committee order.
    pub(super) fn running_validators(&self) -> Vec<ManagedValidatorStatus> {
        (0..self.children.len())
            .filter_map(|index| u8::try_from(index).ok())
            .map(|index| ManagedValidatorStatus {
                index,
                state: ManagedValidatorState::Running,
            })
            .collect()
    }

    pub(super) fn stop(&mut self) -> Result<()> {
        // A native child cleanup error must not skip the task drain. Terminal callers set
        // cancellation before stopping; a normal restart preserves the ongoing relay.
        let children = self.stop_children();
        let background = match self.background.as_mut() {
            Some(tasks) if tasks.cancelled.load(Ordering::Acquire) => tasks.join_all(),
            _ => Ok(()),
        };
        match (children, background) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(children), Err(background)) => Err(Error::WorkerFailure {
                failure: children.to_string(),
                cleanup: Some(Box::new(background)),
                publication: None,
            }),
        }
    }

    fn stop_children(&mut self) -> Result<()> {
        // Invalidate background guards before graceful shutdown begins, even if a child has
        // not exited yet. An already dispatched exact request retains its normal recovery.
        if let Some(launch) = &self.launch {
            launch.active.store(false, Ordering::Release);
        }
        // Only these directly owned, unreaped handles are eligible. A background gateway guard
        // borrows the same handles, so reaping immediately invalidates every old observation.
        for child in &self.children {
            let mut child = child
                .lock()
                .map_err(|_| invalid("owned child lock failed"))?;
            if child.try_wait()?.is_some() {
                continue;
            }
            #[cfg(unix)]
            if let Ok(raw_pid) = i32::try_from(child.id())
                && let Some(pid) = rustix::process::Pid::from_raw(raw_pid)
            {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
            }
            #[cfg(not(unix))]
            child.kill()?;
        }
        let deadline = Instant::now() + OWNED_PEER_STOP_GRACE;
        loop {
            let mut remaining = false;
            for child in &self.children {
                if child
                    .lock()
                    .map_err(|_| invalid("owned child lock failed"))?
                    .try_wait()?
                    .is_none()
                {
                    remaining = true;
                }
            }
            if !remaining || Instant::now() >= deadline {
                break;
            }
            thread::sleep(POLL);
        }
        for child in &self.children {
            let mut child = child
                .lock()
                .map_err(|_| invalid("owned child lock failed"))?;
            if child.try_wait()?.is_none() {
                child.kill()?;
            }
            child.wait()?;
        }
        self.children.clear();
        self.launch = None;
        Ok(())
    }
}

impl Drop for PeerProcesses {
    fn drop(&mut self) {
        if let Some(tasks) = &self.background {
            tasks.cancelled.store(true, Ordering::Release);
        }
        // A panic or ordinary early return still drains tasks before the caller's original
        // runtime.lock can drop. Join failures are returned by explicit stop, never re-panicked.
        let _ = self.stop();
    }
}

/// An immutable launch and its original child handles, without a liveness verdict.
pub(super) struct GatewaySelection {
    children: [Arc<Mutex<Child>>; 4],
    launch: Arc<GeneratedLaunch>,
}
impl GatewaySelection {
    /// Keep this exact renderer available for a refresh's immutable checkpoint imports.
    /// The selection itself and its fourth child handle still drop when opened.
    pub(super) fn refresh_renderer(&self) -> Arc<GeneratedServiceRuntime> {
        Arc::clone(&self.launch.owner)
    }

    fn gateway(&self, provider: ProviderId) -> Result<OwnedGateway> {
        let launch = &self.launch;
        launch.validate()?;
        let plan = launch
            .owner
            .original_provider_plan(&launch.original, provider)?
            .ok_or_else(|| invalid("original provider plan absent"))?;
        self.child_for_plan(&plan)
    }

    fn child_for_plan(&self, plan: &RetainedProviderServicePlan) -> Result<OwnedGateway> {
        let gateway = OwnedGateway {
            child: self
                .children
                .get(plan.peer_index())
                .ok_or_else(|| invalid("original provider child absent"))?
                .clone(),
            launch: Arc::clone(&self.launch),
            provider: plan.provider_id(),
        };
        gateway.require_running()?;
        Ok(gateway)
    }

    pub(super) fn open(self) -> Result<[OwnedGateway; 3]> {
        self.open_with(None)
    }

    pub(super) fn open_with(
        self,
        mut reads: Option<&mut CatalogLaunchReads<'_>>,
    ) -> Result<[OwnedGateway; 3]> {
        let launch = &self.launch;
        let Some(plans) = launch.owner.shared_provider_plans(&launch.original)? else {
            let [a, b, c] = launch
                .original
                .provider_service_plans()?
                .ok_or_else(|| invalid("original provider plans absent"))?;
            return Ok([
                self.gateway(a.provider_id())?,
                self.gateway(b.provider_id())?,
                self.gateway(c.provider_id())?,
            ]);
        };
        // These are three direct child handles of one immutable launch. No HTTP, signing
        // or callback takes place between the two full material checks.
        launch.validate_with(reads.as_deref_mut())?;
        let handles = plans.each_ref().map(|plan| self.child_for_plan(plan));
        launch.validate_with(reads)?;
        let [first, second, third] = handles;
        let gateways = [first?, second?, third?];
        for gateway in &gateways {
            gateway.require_running()?;
        }
        Ok(gateways)
    }
}

pub(super) struct OwnedGateway {
    child: Arc<Mutex<Child>>,
    launch: Arc<GeneratedLaunch>,
    provider: ProviderId,
}
impl OwnedGateway {
    /// One callback-free observation of the three providers of an exact shared launch.
    /// Only the inactive decoder path uses this round. Full aggregate material and interval
    /// validation bracket all original provider projections and direct-child observations;
    /// no validation result survives this call or crosses a startup effect.
    pub(super) fn validate_shared_round(
        prepared: &PreparedLocalnet,
        live: &[Self; 3],
        budget: &activation::Budget,
        mut reads: Option<&mut CatalogLaunchReads<'_>>,
    ) -> std::result::Result<(), super::progress::Failure> {
        let plans = budget.call(|_| {
            live[0]
                .original_provider_plans(prepared)?
                .ok_or_else(|| invalid("original provider plans absent"))
        })?;
        budget.call(|_| {
            let launch = &live[0].launch;
            if live
                .iter()
                .any(|gateway| !Arc::ptr_eq(launch, &gateway.launch))
            {
                return Err(invalid(
                    "gateway round belongs to different original launches",
                ));
            }
            launch.validate_with(reads.as_deref_mut())?;
            #[cfg(all(test, unix))]
            tests::batch_validation_tests::after_entry();
            let result = (|| {
                for (index, (plan, gateway)) in plans.iter().zip(live).enumerate() {
                    if plan.provider_id() != gateway.provider() {
                        return Err(budget.progress.unconfirmed());
                    }
                    budget.call(|_| {
                        gateway.launch.owner.validate_gateway_compliance_pair(
                            prepared,
                            gateway.provider,
                            || {
                                gateway.require_running()?;
                                gateway.require_original(prepared)?;
                                #[cfg(all(test, unix))]
                                tests::batch_validation_tests::before_binding(index);
                                Ok(())
                            },
                        )?;
                        gateway.require_running()
                    })?;
                    #[cfg(all(test, unix))]
                    tests::batch_validation_tests::after_provider(index);
                    #[cfg(not(all(test, unix)))]
                    let _ = index;
                }
                Ok(())
            })();
            // Close on every ordinary result, even cancellation or expiry inside the round.
            // Evaluate all child observations before propagating material or child failures.
            // The enclosing Budget::call then preserves clock/cancellation precedence.
            let material = launch.validate_with(reads);
            #[cfg(all(test, unix))]
            tests::batch_validation_tests::exit_material(&material);
            let children = live.each_ref().map(OwnedGateway::require_running);
            material?;
            for child in children {
                child?;
            }
            Ok(result)
        })??;
        budget.check()?;
        Ok(())
    }

    pub(super) fn provider(&self) -> ProviderId {
        self.provider
    }
    /// This gateway's exact original plan, with fresh source checks and no serving authority.
    /// Active decode limits retain the renderer's standalone full-capture recipe.
    #[cfg(all(test, unix))]
    pub(super) fn original_provider_plan(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<Option<RetainedProviderServicePlan>> {
        self.launch
            .owner
            .original_provider_plan(prepared, self.provider)
    }

    /// Pure original intent; this does not replace the caller's live child/revision checks.
    pub(super) fn original_provider_plans(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<Option<[RetainedProviderServicePlan; 3]>> {
        self.launch.owner.original_provider_plans(prepared)
    }

    /// Pure original trust; native ownership and current serving remain independent.
    pub(super) fn original_gateway_compliance_plan(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<Option<RetainedGatewayCompliancePlan>> {
        self.launch
            .owner
            .original_gateway_compliance_plan(prepared, self.provider)
    }

    pub(super) fn open_catalog_writer(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<crate::managed::gateway_compliance::ManagedGatewayCompliance> {
        self.launch
            .owner
            .open_catalog_writer(prepared, self.provider)
    }

    pub(super) fn open_provider_advert(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<crate::managed::ManagedProviderAdvertisement> {
        self.launch
            .owner
            .open_provider_advert(prepared, self.provider)
    }

    pub(super) fn open_custody(
        &self,
        prepared: &PreparedLocalnet,
    ) -> Result<crate::managed::ManagedStreamTokenCustody> {
        self.launch.owner.open_custody(prepared, self.provider)
    }

    pub(super) fn publication_floor(
        &self,
        required: &[ManagedTransactionFinality],
    ) -> Result<ManagedTransactionFinality> {
        self.require_running()?;
        self.launch.validate()?;
        if self.launch.revision.required_transactions() != required {
            return Err(invalid(
                "restarted launch changed exact required transactions",
            ));
        }
        // Retain the physical validation recipe in an inherited decode scope.
        if norito::core::decode_limits_active() {
            self.require_running()?;
            self.launch.validate()?;
        }
        let floor = self.launch.revision.observation_floor()?;
        self.require_running()?;
        Ok(floor)
    }
    /// Borrow only the enrollment retained by this actual launch's opaque renderer revision.
    /// The requested transaction must be exactly the one that the worker confirmed on all peers.
    pub(super) fn selected_enrollment(
        &self,
        required: ManagedTransactionFinality,
    ) -> Result<&RetainedCustodyEnrollment> {
        self.require_running()?;
        self.launch.validate()?;
        if self.launch.revision.observation_floor()? != required {
            return Err(invalid(
                "owned runtime transaction differs from selected observation",
            ));
        }
        let selected = self
            .launch
            .revision
            .selected_enrollment(self.provider)?
            .ok_or_else(|| invalid("owned runtime has no retained enrollment"))?;
        self.require_running()?;
        Ok(selected)
    }

    /// Derive an exact successor of this actual launch, through its retained sole renderer.
    pub(super) fn prepare_successor(
        &self,
        sequence: u64,
        deadline: Instant,
    ) -> Result<(
        Arc<GeneratedServiceRuntime>,
        GeneratedServiceRuntimeRevision,
    )> {
        self.require_running()?;
        self.launch.validate()?;
        let revision = self.launch.owner.prepare_renewed_stream_tokens(
            &self.launch.revision,
            self.provider,
            sequence,
            deadline,
        )?;
        self.require_running()?;
        Ok((Arc::clone(&self.launch.owner), revision))
    }

    fn require_running(&self) -> Result<()> {
        #[cfg(all(test, unix))]
        tests::batch_validation_tests::running(self.provider);
        self.launch.require_active()?;
        if self
            .child
            .lock()
            .map_err(|_| invalid("owned gateway lock failed"))?
            .try_wait()?
            .is_some()
        {
            return Err(invalid("the original generated gateway process exited"));
        }
        self.launch.require_active()
    }
    fn require_original(&self, prepared: &PreparedLocalnet) -> Result<()> {
        if prepared != &self.launch.original {
            return Err(invalid(
                "the observed gateway belongs to another original generation",
            ));
        }
        Ok(())
    }

    fn validate_binding(
        &self,
        prepared: &PreparedLocalnet,
        plan: &RetainedGatewayCompliancePlan,
    ) -> Result<()> {
        let expected = self
            .original_gateway_compliance_plan(prepared)?
            .ok_or_else(|| invalid("original gateway plan absent"))?;
        if expected.network_id() != plan.network_id()
            || expected.original_commitment() != plan.original_commitment()
            || expected.trust_policy() != plan.trust_policy()
            || expected.gateway_id() != plan.gateway_id()
        {
            return Err(invalid("the observed gateway compliance binding differs"));
        }
        Ok(())
    }
}
impl OwnedGateway {
    /// Provider-specific admission always brackets the selected launch check.
    pub(in crate::managed::runtime) fn validate_with_launch(
        &self,
        prepared: &PreparedLocalnet,
        plan: &RetainedGatewayCompliancePlan,
        check: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.require_running()?;
        self.require_original(prepared)?;
        check()?;
        self.validate_binding(prepared, plan)?;
        self.require_running()
    }

    pub(in crate::managed::runtime) fn validate_launch(&self) -> Result<()> {
        self.launch.validate()
    }

    pub(in crate::managed::runtime) fn same_launch(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.launch, &other.launch)
    }
}

impl LiveGatewayProcess for OwnedGateway {
    fn validate(
        &mut self,
        prepared: &PreparedLocalnet,
        plan: &RetainedGatewayCompliancePlan,
    ) -> Result<()> {
        self.validate_with_launch(prepared, plan, || self.validate_launch())
    }
}

mod read_round;

#[cfg(test)]
mod tests;
