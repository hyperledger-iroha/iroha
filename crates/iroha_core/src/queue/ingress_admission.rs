//! Ordered ingress admission of several inputs under one lane-lifecycle fence and one
//! committed view.
//!
//! Torii batches and inbound gossip batches used to acquire the lane-lifecycle fence and a
//! complete `StateView` for every routing decision, retry check, authority lookup and push.
//! An [`IngressAdmission`] acquires both once and evaluates each input's original
//! single-input operation against that view, in caller order.

use super::{
    AdmissionReads, AdmissionResources, Failure, GossipAdmission, LocalRoutingPlan, Queue,
    QueuePrivacyRetirements, RoutingDecision, RoutingPlan, RoutingResolveError, SubmissionOrigin,
    SubmissionSource, TeuBacklogPublication,
};
use crate::{
    execution_attempt::ExecutionDeferred,
    state::{
        LaneAuthorityCommittee, LaneAuthorityError, LaneAuthorityRoute, State, StateView,
        WorldReadOnly,
    },
    tx::AcceptedTransaction,
};
use iroha_crypto::HashOf;
use iroha_model_base::peer::PeerId;

/// Why an ordered ingress admission did not start.
///
/// Nothing was evaluated or mutated. The caller admits each input through its separate
/// single-input operation instead, which reaches the same local refusal one input at a time.
#[derive(Debug)]
pub enum IngressAdmissionUnavailable {
    /// Retirement custody for the declared operations could not be reserved.
    Reservation(ExecutionDeferred),
    /// Queue routing could not be aligned with the committed view.
    Routing(RoutingResolveError),
}

/// Several ingress operations evaluated against one committed view under one fence.
///
/// Each method is the single-input operation it names. The separate operations each take
/// the lane-lifecycle fence and a fresh view; when no State or lifecycle publication falls
/// between them they observe exactly this view. An admission is therefore one schedule the
/// separate calls already allowed: per-input refusals, their order, fee holds, capacity
/// decisions and the queue indexes they leave are unchanged.
pub struct IngressAdmission<'op, 'state> {
    queue: &'op Queue,
    view: &'op StateView<'state>,
    retired: &'op mut [QueuePrivacyRetirements],
    reads: AdmissionReads,
    used: usize,
    operations: usize,
    authorities: Vec<(
        LaneAuthorityRoute,
        Result<LaneAuthorityCommittee, LaneAuthorityError>,
    )>,
    enqueued: bool,
    /// Who sent the transactions that this admission takes from now on.
    origin: SubmissionOrigin,
}

impl QueuePrivacyRetirements {
    /// Whether an operation retained a detached owner in this slot.
    fn is_occupied(&self) -> bool {
        self.published.is_some() || self.admission.is_some()
    }
}

impl Queue {
    /// Evaluate up to `operations` ingress operations under one lane-lifecycle fence and one
    /// committed view.
    ///
    /// Routing is aligned with the acquired view exactly as
    /// [`Self::route_plan_with_state`] aligns it. Retirement custody for every declared
    /// operation is reserved before the fence, as
    /// [`Self::push_batch_with_lane_with_state_and_routing_plans`] reserves it, and released
    /// after the fence. The TEU backlog gauges are republished once after an admission that
    /// enqueued anything.
    ///
    /// # Errors
    /// Returns [`IngressAdmissionUnavailable`] without calling `admit` when retirement
    /// custody cannot be reserved or routing cannot be aligned with the view.
    ///
    /// # Panics
    /// `admit` performs at most `operations` operations.
    pub fn with_ingress_admission<T>(
        &self,
        state: &State,
        operations: usize,
        admit: impl FnOnce(&mut IngressAdmission<'_, '_>) -> T,
    ) -> Result<T, IngressAdmissionUnavailable> {
        let (value, enqueued) =
            self.with_unpublished_ingress_admission(state, operations, admit)?;
        if enqueued {
            self.publish_teu_backlog_with_state(state);
        }
        Ok(value)
    }

    /// [`Self::with_ingress_admission`] that leaves the TEU backlog gauges to the caller.
    ///
    /// Returns whether anything was enqueued, for a caller that republishes the gauges once
    /// per larger batch through [`Self::publish_teu_backlog_with_state`].
    ///
    /// # Errors
    /// As [`Self::with_ingress_admission`].
    pub(crate) fn with_unpublished_ingress_admission<T>(
        &self,
        state: &State,
        operations: usize,
        admit: impl FnOnce(&mut IngressAdmission<'_, '_>) -> T,
    ) -> Result<(T, bool), IngressAdmissionUnavailable> {
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                // One slot aligns routing; each declared operation owns at most one more.
                let slots = operations.saturating_add(1);
                let mut retired =
                    iroha_allocation::ChargedBuffer::new(slots, &state.ivm_execution_budget())
                        .map_err(|error| {
                            IngressAdmissionUnavailable::Reservation(match error {
                                iroha_allocation::ChargedBufferError::Admission(original) => {
                                    original.into()
                                }
                                original @ iroha_allocation::ChargedBufferError::Allocator {
                                    ..
                                } => iroha_allocation::AllocatorRefusal::try_from(original)
                                    .expect("matched original allocator refusal")
                                    .into(),
                            })
                        })?;
                for _ in 0..slots {
                    retired.push_reserved(QueuePrivacyRetirements::default());
                }
                let (alignment, retired) = retired
                    .as_mut_slice()
                    .split_first_mut()
                    .expect("one alignment slot was reserved");
                self.with_synced_routing_view(state, alignment, |view| {
                    let mut admission = IngressAdmission {
                        queue: self,
                        view,
                        retired,
                        reads: AdmissionReads::default(),
                        used: 0,
                        operations,
                        authorities: Vec::new(),
                        enqueued: false,
                        origin: SubmissionOrigin::Remote,
                    };
                    let value = admit(&mut admission);
                    Ok((value, admission.enqueued))
                })
                .map_err(IngressAdmissionUnavailable::Routing)
            })
    }
}

/// The source that the gossip of `producer`, an authenticated peer, counts against.
///
/// A public network accepts sessions under any fresh identity. So only a peer that this State
/// registers is a source of its own, and all others are the one remote source.
pub(super) fn gossip_origin(view: &StateView<'_>, producer: Option<&PeerId>) -> SubmissionOrigin {
    producer
        .filter(|peer| view.world().peers().iter().any(|known| known == *peer))
        .map_or(SubmissionOrigin::Remote, |peer| {
            SubmissionOrigin::Peer(HashOf::new(peer))
        })
}

impl<'state> IngressAdmission<'_, 'state> {
    /// The committed view every operation of this admission evaluates against.
    pub fn view(&self) -> &StateView<'state> {
        self.view
    }

    /// Run one operation with a retirement slot that no earlier operation occupied.
    fn with_retirement<R>(
        &mut self,
        operation: impl FnOnce(&Queue, &StateView<'state>, AdmissionResources<'_>) -> R,
    ) -> R {
        assert!(
            self.operations > 0,
            "ingress admission performs at most its declared operations"
        );
        self.operations -= 1;
        // Occupied slots never exceed performed operations, so this slot exists.
        let slot = &mut self.retired[self.used];
        let result = operation(
            self.queue,
            self.view,
            AdmissionResources {
                gossip_frame: None,
                retired: slot,
                reads: &mut self.reads,
            },
        );
        if slot.is_occupied() {
            self.used += 1;
        }
        result
    }

    /// [`Queue::route_plan_with_state`] for `tx`.
    ///
    /// # Errors
    /// As [`Queue::route_plan_with_state`].
    pub fn route_plan(
        &mut self,
        tx: &AcceptedTransaction<'_>,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.with_retirement(|queue, view, resources| {
            queue.sync_nexus_routing_with_view(view, resources.retired)?;
            queue
                .local_routing_plan_in_view(tx, view)
                .map(|local| local.plan)
        })
    }

    /// Whether a nonexpired input must leave the admission for a live replay check.
    ///
    /// A fresh membership reader could wait on a writer that needs this lane fence
    /// to retire fees. Use the admission's pinned index only for a current miss.
    /// For every other nonexpired input the caller must check membership and, on a
    /// hit, authenticate the original carrier after releasing the fence.
    pub fn requires_separate_replay_check(
        &self,
        transaction: &AcceptedTransaction<'static>,
    ) -> bool {
        !self.queue.is_expired(transaction)
            && !self
                .view
                .transactions
                .excludes_current_entrypoint(&transaction.hash_as_entrypoint())
    }

    /// [`Queue::contains_exact_pending_input`] for `transaction`.
    pub fn contains_exact_pending_input(&self, transaction: &AcceptedTransaction<'_>) -> bool {
        let queue = self.queue;
        let hash = transaction.hash_as_entrypoint();
        if !queue.contains_entrypoint_hash(hash) {
            return false;
        }
        let _guard = queue.push_remove_lock.lock();
        !queue.admission_faulted()
            && queue.txs.get(&hash).is_some_and(|tracked| {
                tracked.as_accepted().entrypoint_bytes() == transaction.entrypoint_bytes()
                    && !tracked.is_in_blockchain(self.view)
                    && !queue.is_expired(tracked.as_accepted())
                    && !queue.anonymous_ballot_decided(&hash, self.view)
            })
    }

    /// [`State::resolve_route_authority`] for `route`, resolved once per admission.
    ///
    /// # Errors
    /// As [`State::resolve_route_authority`].
    pub fn route_authority(
        &mut self,
        route: LaneAuthorityRoute,
    ) -> Result<&LaneAuthorityCommittee, LaneAuthorityError> {
        let index = match self
            .authorities
            .iter()
            .position(|(resolved, _)| *resolved == route)
        {
            Some(index) => index,
            None => {
                let committee = State::resolve_route_authority_in_view(self.view, route);
                self.authorities.push((route, committee));
                self.authorities.len() - 1
            }
        };
        self.authorities[index].1.as_ref().map_err(|error| *error)
    }

    /// [`Queue::push_with_lane_with_state_and_routing_plan`] for `tx`.
    ///
    /// # Errors
    /// As [`Queue::push_with_lane_with_state_and_routing_plan`].
    pub fn push(
        &mut self,
        tx: AcceptedTransaction<'static>,
        routing_plan: RoutingPlan,
    ) -> Result<RoutingDecision, Failure> {
        let origin = self.origin;
        let result = self.with_retirement(|queue, view, resources| {
            queue.push_in_fenced_view(
                tx,
                view,
                Some(LocalRoutingPlan {
                    plan: routing_plan,
                    view_router: None,
                }),
                resources,
                origin,
                TeuBacklogPublication::AfterBatch,
            )
        });
        self.enqueued |= result.is_ok();
        result
    }

    /// Count what [`Self::push`] admits from now on against `source`, in the limits that apply
    /// to each source.
    pub fn attribute_submissions_to(&mut self, source: SubmissionSource) {
        self.origin = source.0;
    }

    /// Count the gossip that this admission takes from now on against `peer`, the
    /// authenticated peer that produced it, in the limits that apply to each source.
    pub(crate) fn attribute_gossip_to(&mut self, peer: &PeerId) {
        self.origin = gossip_origin(self.view, Some(peer));
    }

    /// [`Queue::admit_gossip_with_state`] for `tx` and its advertised plan.
    pub(crate) fn admit_gossip(
        &mut self,
        tx: AcceptedTransaction<'static>,
        advertised: &RoutingPlan,
        gossip_frame: Option<&crate::gossiper::GossipFrame<'_>>,
    ) -> GossipAdmission {
        let local = match self.with_retirement(|queue, view, resources| {
            queue.sync_nexus_routing_with_view(view, resources.retired)?;
            queue.local_routing_plan_in_view(&tx, view)
        }) {
            Ok(local) => local,
            Err(error) => return GossipAdmission::Unrouted(error),
        };
        if local.plan != *advertised {
            return GossipAdmission::PlanMismatch(local.plan);
        }
        let origin = self.origin;
        let pushed = self.with_retirement(|queue, view, resources| {
            queue.push_in_fenced_view(
                tx,
                view,
                Some(local),
                AdmissionResources {
                    gossip_frame,
                    ..resources
                },
                origin,
                TeuBacklogPublication::AfterBatch,
            )
        });
        self.enqueued |= pushed.is_ok();
        GossipAdmission::Pushed(pushed)
    }
}
