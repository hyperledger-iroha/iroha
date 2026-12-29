//! One original terminal AMX carrier, retaining successful target/gap work across refusal.
//!
//! This is a private consumer of the existing native verifier, not another finality algorithm.
//! A gap moves into the original prefix only after every fallible successor check succeeds.
//! The terminal target moves once into the AMX archive reader, without cloning its result into
//! another tip. The borrowed chain retains the actual predecessor/genesis owners until normal
//! scoped retirement. Each original non-genesis frame owns its immutable funded metadata,
//! row table and canonical proposal through the last verifier and source check. The same
//! pool admits exact RS16 scratch and any replacement authority. Constructor/genesis-prefix
//! partial work, other nested graphs and durable Worker/restart ownership remain separate.

use super::*;
use iroha_allocation::{AllocationBudget, AllocationRefusal, AllocationReservation, ChargedBuffer};
use iroha_data_model::block::SharedSignedBlock;
use sealed_parent::{AuthorityOwner, SealedParent};

/// A single verified terminal target and its independently prepaid schedule.
/// The original archive job can outlive the borrowed chain and its predecessor.
#[derive(Debug)]
pub(crate) struct AmxTerminalReceipt {
    certified: CertifiedBlock,
    schedule: AllocationReservation,
}
impl core::ops::Deref for AmxTerminalReceipt {
    type Target = CertifiedBlock;
    fn deref(&self) -> &Self::Target {
        &self.certified
    }
}
impl AmxTerminalReceipt {
    pub(crate) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        let block = self.certified.block();
        self.schedule.belongs_to(budget)
            && block.belongs_to(budget)
            && block.signatures_admitted_to(budget)
            && block
                .commit_certificate()
                .is_some_and(|wire| wire.admitted_to(budget))
            && matches!((&self.certified.committed.header, &self.certified.commit_qc),
                (Some(PrefixHeader::Funded(header)), Some(PrefixQc::Funded(qc)))
                if header.belongs_to(budget) && qc.belongs_to(budget))
    }
}

// Field order retires decoded result/body owners before raw source bytes and pool handles.
struct OriginalReceipt<'kura> {
    committed: Option<ChargedBuffer<CommittedBlock>>,
    pending_authority:
        Option<iroha_allocation::ChargedShared<funded_authority::FundedPrefixAuthority>>,
    artifacts: amx_parent::AmxArtifactsRead,
    // Keep both actual verification slots when a later admission refuses.
    frame: AdmittedFrameRead,
    body: Option<SharedSignedBlock>,
    acquisition: native_acquisition::NativeCarrierAcquisition<'kura>,
    schedule: Option<AllocationReservation>,
}
impl<'kura> OriginalReceipt<'kura> {
    fn new<V: StateReadOnly + ?Sized>(
        view: &'kura V,
        height: u64,
        budget: &AllocationBudget,
    ) -> Result<Self, ExecutionAttemptError<ChainReadError>> {
        let index = usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(ChainReadError::NotCommitted { height })?;
        let expected = view
            .block_hashes()
            .get(index.get() - 1)
            .copied()
            .ok_or(ChainReadError::NotCommitted { height })?;
        Ok(Self {
            committed: None,
            pending_authority: None,
            artifacts: amx_parent::AmxArtifactsRead::default(),
            frame: AdmittedFrameRead::default(),
            body: None,
            schedule: None,
            acquisition: native_acquisition::NativeCarrierAcquisition::new(
                view.kura(),
                index,
                expected,
                budget.clone(),
                usize::MAX,
            ),
        })
    }

    fn acquire_body(&mut self) -> Result<(), ExecutionAttemptError<ChainReadError>> {
        // A retained body does not waive original slot/journal membership on retry.
        if self.body.is_some() || self.committed.is_some() {
            return self.acquisition.original_source();
        }
        self.body = Some(self.acquisition.complete()?);
        Ok(())
    }

    fn decode(
        &mut self,
        height: u64,
        prefix: &mut VerifiedPrefix,
        budget: &AllocationBudget,
    ) -> Result<(), ExecutionAttemptError<ChainReadError>> {
        self.decode_from(height, &mut PrefixRef::from_original(prefix), budget)
    }

    fn decode_from(
        &mut self,
        height: u64,
        prefix: &mut PrefixRef<'_>,
        budget: &AllocationBudget,
    ) -> Result<(), ExecutionAttemptError<ChainReadError>> {
        self.acquire_body()?;
        if self.committed.is_none() {
            // Borrow the same original body through a retained verification stage. A late
            // result-slot refusal must not refund the earlier receipt slot and satisfy this
            // operation's own release wait. Nested decoding keeps its original limits.
            // Keep this explicit match: rewriting it with `?` (clippy::question_mark)
            // deletes the §13.4 mutation hook below.
            match self.initialize_frame(height, prefix, budget) {
                Ok(()) => {}
                Err(cause) => {
                    // SPEC: §13.4 HC232 drops the completed slot on a later local refusal.
                    #[cfg(all(test, sumeragi_core_mutation = "HC232"))]
                    if matches!(&cause, ExecutionAttemptError::Deferred(_)) {
                        self.frame = AdmittedFrameRead::default();
                    }
                    return Err(cause);
                }
            }
            schedule_custody::check_outcome(&self.frame.committed().commitment().schedule)?;
            self.committed = Some(self.frame.take_committed());
            self.body = None;
        }
        Ok(())
    }

    fn initialize_frame(
        &mut self,
        height: u64,
        prefix: &mut PrefixRef<'_>,
        budget: &AllocationBudget,
    ) -> Result<(), ExecutionAttemptError<ChainReadError>> {
        let block = self.body.as_ref().expect("original acquired carrier");
        if !block.belongs_to(budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        // Preserve receipt-then-result slot admission and retention even when
        // the later metadata or payload cannot be materialized in this poll.
        if self.frame.committed.is_none() {
            self.frame.committed = Some(admit_verification_slot(budget)?);
        }
        if self.frame.result.is_none() {
            self.frame.result = Some(admit_verification_slot(budget)?);
        }
        if self.schedule.is_none() {
            let bytes = schedule_custody::outcome_bytes().ok_or_else(|| {
                ExecutionAttemptError::Deferred(AllocationRefusal::DemandOverflow.into())
            })?;
            self.schedule = Some(
                budget
                    .try_reserve_bytes(bytes)
                    .map_err(|error| ExecutionAttemptError::Deferred(error.into()))?,
            );
        }
        let header = if height == GENESIS_HEIGHT {
            None
        } else {
            Some(self.artifacts.complete(block, budget)?.header().clone())
        };
        self.frame.initialize_prepared(
            block.clone(),
            height,
            prefix.tip.root_scope,
            prefix.validation,
            budget,
            header,
        )
    }

    fn prepare_advance(
        &mut self,
        prefix: &mut PrefixRef<'_>,
        context: &PrefixVerifierContext,
        budget: &AllocationBudget,
    ) -> Result<PreparedAdvance, ExecutionAttemptError<ChainReadError>> {
        let committed = &self
            .committed
            .as_ref()
            .expect("original decoded receipt")
            .as_slice()[0];
        let artifacts = self.artifacts.complete(committed.block(), budget)?;
        let prepared = context.prepare_advance_source(
            prefix,
            CertificateSource::Original(committed),
            Some(artifacts.clone()),
            (false, None),
            Some(budget),
            Some(&mut self.pending_authority),
        )?;
        schedule_custody::check_prefix(&prepared.schedule)?;
        Ok(prepared)
    }

    fn borrowed(&self) -> &CommittedBlock {
        &self
            .committed
            .as_ref()
            .expect("original decoded receipt")
            .as_slice()[0]
    }

    fn take(&mut self) -> CommittedBlock {
        self.committed
            .as_mut()
            .expect("original decoded receipt")
            .pop()
            .expect("the exact initialized original slot")
    }

    fn deliver(&mut self, certificate: CertificateVerdict) -> AmxTerminalReceipt {
        AmxTerminalReceipt {
            certified: certificate.into_certified(self.take()),
            schedule: self
                .schedule
                .take()
                .expect("original terminal schedule reservation"),
        }
    }
}

// An authenticated checkpoint or archive lends only the verified parent predicates.
// A refusal at the first native carrier keeps the authority and schedule envelope.
struct SealedJoin {
    identity: Hash,
    parent: ChargedBuffer<SealedParent>,
    schedules: AllocationReservation,
}

// Inline state allocates no wrapper or identity graph. Each nonzero physical receipt slot,
// raw frame and shared carrier control is admitted by its actual existing source budget.
pub(super) struct TerminalSelection<'kura> {
    target: OriginalReceipt<'kura>,
    gap: Option<OriginalReceipt<'kura>>,
    join: Option<SealedJoin>,
    portable: crate::kura::checkpoint_prefix::ProofWindow,
    height: u64,
    delivered: bool,
    budget: AllocationBudget,
}
impl<'kura> TerminalSelection<'kura> {
    // After H+1 moves into the native cursor the parent slot is empty. The
    // immutable proof inputs still have to survive a later terminal retry.
    #[inline(never)]
    fn recheck_portable<V: StateReadOnly + ?Sized>(
        &mut self,
        view: &'kura V,
    ) -> Result<(), ExecutionAttemptError<ChainReadError>> {
        let Some(join) = &self.join else {
            return Ok(());
        };
        let height = self.height;
        let sealed = ChainSource::State(view)
            .portable_checkpoint_in(height, &mut self.portable)?
            .ok_or(ChainReadError::NotInView { height })?;
        if portable_proof_source(&sealed) != join.identity {
            return Err(ChainReadError::HeaderMismatch { height }.into());
        }
        Ok(())
    }

    /// Rewalk a portable proof on every retry, or use the original audited archive.
    /// The first native successor is the target or the first gap, decoded only once.
    #[inline(never)]
    fn resume_sealed<V: StateReadOnly + ?Sized>(
        &mut self,
        cursor: &mut Option<VerifiedPrefix>,
        archived: Option<&TairaRoot>,
        context: &PrefixVerifierContext,
        view: &'kura V,
        #[cfg(test)] probe: &parking_lot::Mutex<Option<TerminalProbe<'kura>>>,
    ) -> Result<Option<AmxTerminalReceipt>, ExecutionAttemptError<ChainReadError>> {
        enum Source<'a> {
            Portable(&'a iroha_data_model::sumeragi_finality::VerifiedPortableCheckpointV1),
            Archived(&'a TairaRoot),
        }
        // Keep the sealed checkpoint's large return slot off the ordinary
        // signed-genesis path. Both candidates come from this exact State cut.
        let sealed;
        let (source, height, identity) = if let Some(root) = archived {
            (
                Source::Archived(root),
                root.first_current(),
                taira_proof_source(root),
            )
        } else {
            sealed = ChainSource::State(view)
                .portable_checkpoint_in(self.height, &mut self.portable)?
                .ok_or(ChainReadError::NotInView {
                    height: self.height,
                })?;
            (
                Source::Portable(&sealed),
                sealed.successor_header().height,
                portable_proof_source(&sealed),
            )
        };
        if height > self.height {
            return Err(ChainReadError::NotInView {
                height: self.height,
            }
            .into());
        }
        let budget = &self.budget;
        if self.join.is_none() {
            let bytes = schedule_custody::retained_schedule_bytes()
                .and_then(|n| n.checked_add(core::mem::size_of::<SealedParent>()))
                .ok_or_else(|| {
                    ExecutionAttemptError::Deferred(AllocationRefusal::DemandOverflow.into())
                })?;
            let mut schedules = budget
                .try_reserve_bytes(bytes)
                .map_err(|error| ExecutionAttemptError::Deferred(error.into()))?;
            let parent = prepaid_verification_slot(&mut schedules)?;
            self.join = Some(SealedJoin {
                identity,
                parent,
                schedules,
            });
        }
        let join = self.join.as_mut().expect("original sealed parent");
        if join.identity != identity {
            return Err(ChainReadError::HeaderMismatch { height }.into());
        }
        if !join.schedules.belongs_to(budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        if join.parent.as_slice().is_empty() {
            let owner = AuthorityOwner::Funded(budget);
            join.parent.push_reserved(match source {
                Source::Portable(proof) => portable_resume::portable_parent(
                    proof,
                    context.instance,
                    context.root_scope,
                    owner,
                )?,
                Source::Archived(root) => root.parent(owner)?,
            });
        }
        let parent = &mut join.parent.as_mut_slice()[0];
        let terminal = height == self.height;
        let original = if terminal {
            &mut self.target
        } else {
            if self.gap.is_none() {
                self.gap = Some(OriginalReceipt::new(view, height, budget)?);
            }
            self.gap.as_mut().expect("original native successor")
        };
        original.decode_from(height, &mut parent.borrowed(), budget)?;
        match source {
            Source::Portable(proof) => {
                if original.borrowed().header() != Some(proof.successor_header())
                    || original.borrowed().certified_result() != proof.successor_result()
                {
                    return Err(ChainReadError::HeaderMismatch { height }.into());
                }
            }
            Source::Archived(root) => root.check_first(original.borrowed())?,
        }
        #[cfg(test)]
        if terminal && let Some(observe) = probe.lock().take() {
            observe(original.borrowed());
        }
        let prepared = original.prepare_advance(&mut parent.borrowed(), context, budget)?;
        original.acquisition.original_source()?;
        if terminal {
            self.delivered = true;
            return Ok(Some(original.deliver(prepared.certificate)));
        }
        self.target.acquisition.original_source()?;
        *cursor = Some(VerifiedPrefix {
            tip: self.gap.as_mut().expect("completed successor").take(),
            schedule: prepared.schedule,
            authority: prepared.authority,
            validation: join.parent.pop().expect("original parent").validation,
            proof_source: prepared.proof_source,
        });
        self.gap = None;
        Ok(None)
    }

    // Genesis-prefix decoding has returned before these certificate/gap return
    // temporaries become live. The original cursor lock spans both phases.
    #[inline(never)]
    fn certify<V: StateReadOnly + ?Sized>(
        &mut self,
        prefix: &mut VerifiedPrefix,
        context: &PrefixVerifierContext,
        view: &'kura V,
        budget: &AllocationBudget,
        #[cfg(test)] probe: &parking_lot::Mutex<Option<TerminalProbe<'kura>>>,
    ) -> Result<AmxTerminalReceipt, ExecutionAttemptError<ChainReadError>> {
        let height = self.height;
        self.target.decode(height, prefix, budget)?;
        #[cfg(test)]
        if let Some(observe) = probe.lock().take() {
            observe(self.target.borrowed());
        }
        if height == GENESIS_HEIGHT {
            let committed = self.target.borrowed();
            if committed.core_hash != prefix.tip.core_hash || committed.result != prefix.tip.result
            {
                return Err(ChainReadError::ForeignGenesis.into());
            }
            let certificate =
                context.prepare_certificate(committed, &prefix.authority, None, None, None)?;
            self.target.acquisition.original_source()?;
            self.delivered = true;
            return Ok(self.target.deliver(certificate));
        }
        if prefix.tip.height == height {
            let block = self.target.borrowed().block().clone();
            let artifacts = self.target.artifacts.complete(&block, budget)?.clone();
            let certificate = context.prepare_retained_native_certificate(
                prefix,
                self.target.borrowed(),
                Some((artifacts, budget)),
            )?;
            self.target.acquisition.original_source()?;
            self.delivered = true;
            return Ok(self.target.deliver(certificate));
        }
        while prefix
            .tip
            .height
            .checked_add(1)
            .is_some_and(|next| next < height)
        {
            let next = prefix.tip.height + 1;
            if self.gap.is_none() {
                self.gap = Some(OriginalReceipt::new(view, next, budget)?);
            }
            let gap = self
                .gap
                .as_mut()
                .expect("same original missing predecessor");
            let prepared = (|| {
                gap.decode(next, prefix, budget)?;
                let prepared =
                    gap.prepare_advance(&mut PrefixRef::from_original(prefix), context, budget)?;
                gap.acquisition.original_source()?;
                self.target.acquisition.original_source()?;
                Ok::<_, ExecutionAttemptError<ChainReadError>>(prepared)
            })();
            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(cause) => {
                    #[cfg(all(test, sumeragi_core_mutation = "HC188"))]
                    if matches!(&cause, ExecutionAttemptError::Deferred(_)) {
                        // Deliberately forget only completed target-result work after a later
                        // genuine predecessor refusal. Authentication and source guards stay.
                        self.target.committed = None;
                    }
                    return Err(cause);
                }
            };
            // The private prepared value proves all fallible checks finished. Move the exact
            // gap graph into its original predecessor cursor; never clone a returned receipt.
            prefix.tip = gap.take();
            prefix.schedule = prepared.schedule;
            prefix.authority = prepared.authority;
            prefix.proof_source = prepared.proof_source;
            drop(prepared.certificate);
            self.gap = None;
        }
        // Full fallible schedule advancement must finish even though this terminal result
        // intentionally does not become another retained prefix tip.
        let prepared =
            self.target
                .prepare_advance(&mut PrefixRef::from_original(prefix), context, budget)?;
        self.target.acquisition.original_source()?;
        self.delivered = true;
        Ok(self.target.deliver(prepared.certificate))
    }

    pub(super) const fn delivered(&self) -> bool {
        self.delivered
    }
}

#[cfg(test)]
impl<'v, V: StateReadOnly + ?Sized> CertifiedChain<'v, V> {
    // One actual completed target observation; the test callback can apply real pool pressure
    // but cannot replace a carrier, result, source or verifier outcome.
    pub(crate) fn probe_terminal_target_once(
        &mut self,
        observe: impl FnOnce(&CommittedBlock) + Send + Sync + 'v,
    ) -> Result<(), ChainReadError> {
        if self.terminal.is_some() || self.terminal_probe.get_mut().is_some() {
            return Err(ChainReadError::NotInView { height: 0 });
        }
        *self.terminal_probe.get_mut() = Some(Box::new(observe));
        Ok(())
    }
}

impl<V: StateReadOnly + ?Sized> CertifiedChain<'_, V> {
    #[cfg(test)]
    pub(crate) fn terminal_target_for_test(&self) -> Option<&CommittedBlock> {
        self.terminal
            .as_ref()?
            .target
            .committed
            .as_ref()?
            .as_slice()
            .first()
    }

    #[cfg(test)]
    pub(crate) fn terminal_frame_for_test(&self) -> Option<&crate::kura::NativeFrameBytes> {
        self.terminal.as_ref()?.target.acquisition.bytes_for_test()
    }

    // Only the actual move-only AMX reader uses terminal selection. Refusal keeps the original
    // acquisition in this chain; another height cannot clobber a pending or delivered request.
    pub(crate) fn certified_terminal_amx(
        &mut self,
        height: u64,
    ) -> Result<AmxTerminalReceipt, ExecutionAttemptError<ChainReadError>> {
        let ChainSource::State(view) = &self.source else {
            return Err(ChainReadError::NotInView { height }.into());
        };
        let budget = view.execution_budget();
        budget.with_deferred_refund_notifications(|_| self.select_terminal_amx(height, &budget))
    }

    fn select_terminal_amx(
        &mut self,
        height: u64,
        budget: &AllocationBudget,
    ) -> Result<AmxTerminalReceipt, ExecutionAttemptError<ChainReadError>> {
        let ChainSource::State(view) = &self.source else {
            return Err(ChainReadError::NotInView { height }.into());
        };
        self.root.require_current(height)?;
        let view = *view;
        if !budget.same_pool(&view.execution_budget()) {
            return Err(ChainReadError::NotInView { height }.into());
        }
        if let Some(pending) = &self.terminal {
            if pending.height != height || pending.delivered || !pending.budget.same_pool(budget) {
                return Err(ChainReadError::NotInView { height }.into());
            }
        } else {
            self.terminal = Some(TerminalSelection {
                target: OriginalReceipt::new(view, height, budget)?,
                gap: None,
                join: None,
                portable: crate::kura::checkpoint_prefix::ProofWindow::new(budget),
                height,
                delivered: false,
                budget: budget.clone(),
            });
        }
        // Preserve the original target-body-before-genesis-prefix order. Once acquired, the
        // same body remains even if genesis initialization or result decoding later refuses.
        self.terminal
            .as_mut()
            .expect("original terminal selection")
            .target
            .acquire_body()?;
        let context = PrefixVerifierContext {
            instance: self.instance,
            root_scope: self.root_scope,
        };
        let mut cursor = self.prefix.lock();
        if cursor
            .as_ref()
            .is_none_or(|prefix| prefix.tip.height >= height)
        {
            // Terminal readers cannot borrow shared ordinary prefixes. In particular
            // an omitted H must never enter the ordinary unfunded H+1 reader.
            let terminal = self.terminal.as_mut().expect("original terminal selection");
            let archived = self.root.archived();
            if archived.is_some()
                || (height > GENESIS_HEIGHT && view.kura().checkpoint_prefix_height().is_some())
            {
                if let Some(receipt) = terminal.resume_sealed(
                    &mut cursor,
                    archived,
                    &context,
                    view,
                    #[cfg(test)]
                    &self.terminal_probe,
                )? {
                    return Ok(receipt);
                }
            } else if terminal.join.is_some() {
                return Err(ChainReadError::NotInView { height }.into());
            } else {
                self.install_genesis_prefix(&mut cursor)?;
            }
        } else if self.root.archived().is_none()
            && let Some(terminal) = &mut self.terminal
            && terminal.join.is_some()
        {
            terminal.recheck_portable(view)?;
        }
        let prefix = cursor.as_mut().expect("authenticated original cursor");
        self.terminal
            .as_mut()
            .expect("original terminal selection")
            .certify(
                prefix,
                &context,
                view,
                budget,
                #[cfg(test)]
                &self.terminal_probe,
            )
    }
}

#[cfg(test)]
mod tests;
