//! Bind the single signed instruction to its planning cut and verify actual execution.
use super::*;
use iroha_data_model::sorafs::pin_registry::{
    PinManifestRecord, PinStatus, ReplicationOrderRecord, ReplicationOrderStatus,
};

/// Leave the final millisecond outside the signed lifetime even on paths that
/// accept equality at expiry. Neither a restart nor a slow queue extends it.
fn envelope(
    policy: &Policy,
    scope: &Scope,
    order: &IssueReplicationOrder,
    created_ms: u64,
) -> Result<(TransactionBuilder, u64)> {
    ensure!(
        authorized(policy, created_ms)
            && scope.authority == policy.authority
            && policy.copies.contains(&(scope.manifest, scope.provider)),
        "outside recovery authorization"
    );
    let deadline_ms = order
        .deadline_epoch
        .checked_mul(1_000)
        .ok_or_else(|| eyre!("order deadline overflow"))?;
    let expires = created_ms
        .saturating_add(120_000)
        .min(policy.valid_until_unix_ms - 1)
        .min(deadline_ms.saturating_sub(1));
    ensure!(expires > created_ms, "no remaining recovery lifetime");
    let mut builder = TransactionBuilder::new(
        scope.network,
        scope.authority.clone(),
        policy.fee_payment.clone(),
    )
    .with_instructions([order.clone()]);
    builder.set_creation_time(Duration::from_millis(created_ms));
    builder.set_ttl(Duration::from_millis(expires - created_ms));
    Ok((builder, expires))
}

fn signed_order<'a>(scope: &Scope, attempt: &'a Attempt) -> Result<&'a IssueReplicationOrder> {
    let signed = &attempt.transaction;
    signed.verify_signature()?;
    ensure!(
        signed.authority() == &scope.authority && signed.network_id() == Some(&scope.network),
        "wrong recovery issuer or network"
    );
    let Executable::Instructions(instructions) = signed.instructions() else {
        return Err(eyre!("recovery requires a native instruction"));
    };
    let [only] = instructions.as_ref() else {
        return Err(eyre!("recovery requires exactly one instruction"));
    };
    let issue = only
        .as_any()
        .downcast_ref::<IssueReplicationOrder>()
        .ok_or_else(|| eyre!("wrong recovery instruction"))?;
    ensure!(
        issue.musubi_archive.is_none()
            && issue.order_id.as_bytes()
                == &ReplicationOrderV1::recovery_id(&scope.manifest, &attempt.ticket_id)
            && issue.issued_epoch == attempt.planned_at_unix_ms / 1_000,
        "wrong recovery target"
    );
    Ok(issue)
}

fn validate_envelope(
    policy: &Policy,
    scope: &Scope,
    attempt: &Attempt,
    planned: &IssueReplicationOrder,
) -> Result<u64> {
    ensure!(
        signed_order(scope, attempt)? == planned && authorized(policy, attempt.planned_at_unix_ms),
        "recovery plan no longer authorized"
    );
    let created = u64::try_from(attempt.transaction.creation_time().as_millis())?;
    let (builder, expires) = envelope(policy, scope, planned, created)?;
    ensure!(
        builder.payload() == attempt.transaction.payload(),
        "changed signed recovery payload"
    );
    Ok(expires)
}

fn plan(
    view: &StateView<'_>,
    scope: &Scope,
    ticket: &str,
    start: u64,
    planned_ms: u64,
) -> Option<IssueReplicationOrder> {
    view.world().accounts().get(&scope.authority)?;
    plan_automatic_replication_recovery(
        view,
        &scope.authority,
        ticket,
        (scope.manifest, scope.provider),
        start,
        planned_ms,
        wall_ms().ok()? / 1_000,
    )
    .ok()
}

fn verify_origin(view: &StateView<'_>, attempt: &Attempt) -> Result<()> {
    let chain = CertifiedChain::new(view).map_err(|_| eyre!("unavailable recovery history"))?;
    let origin = certified_block_v1(&chain, attempt.height, attempt.block_hash)
        .map_err(|_| eyre!("uncertified recovery origin"))?;
    ensure!(
        origin.block_time_ms() == attempt.planned_at_unix_ms,
        "changed recovery clock"
    );
    Ok(())
}

impl Worker {
    fn ready(&self, tip: RepairFinalizedCursorV1, expires: u64) -> Result<bool> {
        let now = wall_ms()?;
        self.root.revalidate()?;
        Ok(!self.shutdown.is_sent()
            && authorized(&self.policy, now)
            && now < expires
            && self
                .state
                .latest_block_hash_fast()
                .is_some_and(|hash| *hash.as_ref() == tip.block_hash))
    }

    pub(super) fn prepare(&self, scope: &Scope, ticket_id: String) -> Result<Option<Attempt>> {
        if !authorized(&self.policy, wall_ms()?) {
            return Ok(None);
        }
        let (tip, planned_at_unix_ms, order) = {
            let view = self.state.view();
            let (tip, ms) = certified_tip(&view)?;
            if !authorized(&self.policy, ms) {
                return Ok(None);
            }
            let Some(order) = plan(&view, scope, &ticket_id, self.policy.valid_from_unix_ms, ms)
            else {
                return Ok(None);
            };
            (tip, ms, order)
        };
        let key = credential(&self.policy)?;
        let (builder, expires) = envelope(&self.policy, scope, &order, wall_ms()?)?;
        if planned_at_unix_ms >= expires || !self.ready(tip, expires)? {
            return Ok(None);
        }
        let transaction = builder.try_sign(key.private_key())?;
        Ok(Some(Attempt {
            ticket_id,
            planned_at_unix_ms,
            height: tip.height,
            block_hash: tip.block_hash,
            transaction,
        }))
    }

    pub(super) fn dispatch(
        &self,
        scope: &Scope,
        slot: &Slot,
        attempt: &Attempt,
    ) -> Result<Outcome> {
        // A new block may become durable while the marker is syncing. Only
        // this synchronous call can still know that no queue call has begun.
        // Permit one fresh admission check on the identical signed envelope.
        let mut own_marker = false;
        for _ in 0..2 {
            // Reload even for a previously prepared transaction. Withdrawing the
            // operator credential stops undispatched work on the next check.
            drop(credential(&self.policy)?);
            let (tip, expires) = {
                let view = self.state.view();
                let (tip, ms) = certified_tip(&view)?;
                verify_origin(&view, attempt)?;
                ensure!(
                    authorized(&self.policy, ms) && ms >= attempt.planned_at_unix_ms,
                    "inactive recovery cut"
                );
                // Reconstruct the same issuance epoch against current permissions,
                // capacity and provider eligibility. Never sign a changed selection.
                let order = plan(
                    &view,
                    scope,
                    &attempt.ticket_id,
                    self.policy.valid_from_unix_ms,
                    attempt.planned_at_unix_ms,
                )
                .ok_or_else(|| eyre!("recovery no longer eligible"))?;
                let expires = validate_envelope(&self.policy, scope, attempt, &order)?;
                ensure!(ms < expires, "expired recovery");
                (tip, expires)
            };
            let parameters = self.state.transaction_admission_parameters();
            let accepted = AcceptedTransaction::accept(
                attempt.transaction.clone(),
                self.state.network_id_ref(),
                parameters.sumeragi().max_clock_drift(),
                parameters.transaction(),
                parameters
                    .require_crypto_policy()
                    .map_err(|_| eyre!("crypto policy unavailable"))?,
            )
            .map_err(|_| eyre!("recovery admission refused"))?;
            drop(parameters);
            let route = self
                .queue
                .route_plan_with_state(&accepted, &self.state)
                .map_err(|_| eyre!("recovery route unavailable"))?;
            if !self.ready(tip, expires)? {
                continue;
            }
            if !own_marker {
                if !slot.mark_dispatch(attempt)? {
                    return Ok(Outcome::Waiting);
                }
                own_marker = true;
            }
            if !self.ready(tip, expires)? {
                continue;
            }
            // Every queue result, including an error, exits the loop permanently.
            self.queue
                .push_with_lane_with_state_and_routing_plan(accepted, &self.state, route)
                .map_err(|_| eyre!("ambiguous recovery dispatch"))?;
            return Ok(Outcome::Submitted);
        }
        Err(eyre!("recovery cut moved during dispatch"))
    }

    pub(super) fn reconcile(
        &self,
        scope: &Scope,
        slot: &Slot,
        attempt: &Attempt,
    ) -> Result<Outcome> {
        let signed = &attempt.transaction;
        let hash = TransactionEntrypoint::External(signed.clone()).hash();
        let Some(height) = self.state.committed_entrypoint_height(&hash) else {
            let ttl = signed
                .time_to_live()
                .ok_or_else(|| eyre!("missing recovery lifetime"))?;
            if Duration::from_millis(wall_ms()?) >= signed.creation_time().saturating_add(ttl) {
                iroha_logger::warn!(transaction = %hash, "SoraFS recovery expired without a certified result, operator reconciliation required");
            }
            return Ok(Outcome::Waiting);
        };
        let order = signed_order(scope, attempt)?;
        let index = height.get() - 1;
        let height = u64::try_from(height.get())?;
        ensure!(height > attempt.height, "recovery predates planning");
        let block_hash = {
            let view = self.state.view();
            certified_tip(&view)?;
            verify_origin(&view, attempt)?;
            let block_hash = *view
                .block_hashes()
                .get(index)
                .ok_or_else(|| eyre!("missing recovery block"))?
                .as_ref();
            let chain =
                CertifiedChain::new(&view).map_err(|_| eyre!("missing recovery history"))?;
            let block = certified_block_v1(&chain, height, block_hash)
                .map_err(|_| eyre!("uncertified recovery block"))?;
            let body = block.block();
            let position = body.network_entrypoints().position(|entry|
                matches!(entry, TransactionEntrypoint::External(actual) if actual == signed))
                .ok_or_else(|| eyre!("missing exact recovery transaction"))?;
            ensure!(
                body.validate_output_merkle_cache().is_ok()
                    && body
                        .network_execution_output_at(u32::try_from(position)?)
                        .is_some_and(|(_, output)| output.result().is_ok()),
                "recovery execution failed"
            );
            let (pin, record) = bound_order(&view, scope, order)?;
            ensure!(
                routing_loss(view.world(), pin, record).ok() == Some(scope.provider),
                "unbound recovery record"
            );
            block_hash
        };
        slot.mark_applied(attempt, height, block_hash)?;
        Ok(Outcome::Applied)
    }
}

fn bound_order<'a>(
    view: &'a StateView<'_>,
    scope: &Scope,
    order: &IssueReplicationOrder,
) -> Result<(&'a PinManifestRecord, &'a ReplicationOrderRecord)> {
    let world = view.world();
    let record = world
        .replication_orders()
        .get(&order.order_id)
        .ok_or_else(|| eyre!("missing recovery record"))?;
    let pin = world
        .pin_manifests()
        .get(&record.manifest_digest)
        .ok_or_else(|| eyre!("missing recovery pin"))?;
    let matches_scope =
        record.issued_by == scope.authority && record.manifest_digest.as_bytes() == &scope.manifest;
    ensure!(
        matches_scope
            && (record.order_id, record.issued_epoch, record.deadline_epoch)
                == (order.order_id, order.issued_epoch, order.deadline_epoch)
            && record.canonical_order == order.order_payload,
        "unbound recovery record"
    );
    Ok((pin, record))
}

fn has_anchor(view: &StateView<'_>, height: u64, hash: [u8; 32]) -> bool {
    height
        .checked_sub(1)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| view.block_hashes().get(index))
        .is_some_and(|entry| entry.as_ref() == &hash)
}

impl Worker {
    // The persisted application receipt only proves that issuance was previously
    // observed. Bind it back to this chain and read the spare's actual status.
    // This path never prepares, submits or updates a journal entry.
    pub(super) fn observe_replacement(
        &mut self,
        scope: &Scope,
        attempt: &Attempt,
        application: RepairFinalizedCursorV1,
        local_secs: u64,
    ) -> Result<Outcome> {
        let view = self.state.view();
        let (tip, ledger_ms) = certified_tip(&view)?;
        ensure!(
            has_anchor(&view, application.height, application.block_hash),
            "recovery issuance anchor changed"
        );
        let order = signed_order(scope, attempt)?;
        let (pin, record) = bound_order(&view, scope, order)?;
        if matches!(pin.status, PinStatus::Retired(_)) {
            return Ok(Outcome::Idle);
        }
        // Core checks the original ticket and loss, the assigned provider,
        // completion signer, revision, epoch and the order's lifecycle.
        ensure!(
            routing_loss(view.world(), pin, record).ok() == Some(scope.provider),
            "unbound replacement"
        );
        let id = *order.order_id.as_bytes();
        let outcome = match record.status {
            ReplicationOrderStatus::Completed(_) => {
                let [receipt] = record.provider_completions.as_slice() else {
                    return Err(eyre!("missing spare completion"));
                };
                let anchor = &receipt.finalized_anchor;
                // Core accepts a signed completion against any committed
                // prefix. The separately checked application receipt binds
                // issuance and need not predate the provider's chosen anchor.
                ensure!(
                    anchor.height < tip.height
                        && has_anchor(&view, anchor.height, anchor.block_hash),
                    "unbound spare completion"
                );
                Outcome::ReplicaCompleted(id)
            }
            ReplicationOrderStatus::Pending
                if local_secs.max(ledger_ms / 1_000) <= record.deadline_epoch =>
            {
                return Ok(Outcome::Idle);
            }
            ReplicationOrderStatus::Pending | ReplicationOrderStatus::Expired(_) => {
                Outcome::ReplicaOverdue(id)
            }
            ReplicationOrderStatus::Cancelled(_) => {
                return Err(eyre!("cancelled recovery on active pin"));
            }
        };
        // At most one notification entry per configured copy. A late
        // certified completion can follow a warning based on local time.
        let key = (scope.manifest, scope.provider);
        if self.notices.insert(key, outcome) == Some(outcome) {
            return Ok(Outcome::Idle);
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests;
