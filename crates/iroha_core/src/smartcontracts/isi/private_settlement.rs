//! Native global carrier execution for atomic private settlement.

use super::*;
use crate::private_settlement::{
    carrier::{
        private_settlement_abort_carrier_instruction_digest_v1,
        private_settlement_carrier_instruction_digest_v1,
        private_settlement_commit_bundle_digest_v1,
        private_settlement_prepare_lock_carrier_instruction_digest_v1,
    },
    global_state::PrivateSettlementGlobalStateOutcomeV1,
};
use iroha_data_model::isi::private_settlement::{
    AbortAtomicPrivateSettlementV1, ActivatePaddedPrivateSettlementPoolV1,
    ActivatePrivateSettlementPoolV1, FinalizeAtomicPrivateSettlementV1,
    RegisterAtomicPrivateSettlementPrepareV1, RotatePaddedPrivateSettlementPoolPolicyV1,
    RotatePrivateSettlementPoolPolicyV1,
};
use iroha_data_model::nexus::PrivateSettlementPoolGovernanceProjectionV1;
use iroha_data_model::nexus::{
    ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementAbortReasonV1,
    PrivateSettlementAbortReceiptV1,
};

impl Execute for ActivatePrivateSettlementPoolV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        super::privacy::ensure_privacy_governance(authority, state_transaction)?;
        self.validate().map_err(|_| invalid_pool_activation())?;
        let projection = PrivateSettlementPoolGovernanceProjectionV1 {
            version: self.version,
            route: self.route,
            pool_id: self.pool_id,
            asset_binding_commitment: self.asset_binding_commitment,
            audit_policy_digest: self.audit_policy_digest,
            audit_key_epoch: self.audit_key_epoch,
            lifecycle: self.lifecycle,
            governance_digest: self.governance_digest,
            prior_revisions: Vec::new(),
        };
        state_transaction
            .bootstrap_private_settlement_pool_v1(projection, &self.initial_commitments)
            .map_err(|_| invalid_pool_activation())?;
        Ok(())
    }
}

impl Execute for RotatePrivateSettlementPoolPolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        super::privacy::ensure_privacy_governance(authority, state_transaction)?;
        self.validate().map_err(|_| invalid_pool_activation())?;
        let replacement = PrivateSettlementPoolGovernanceProjectionV1 {
            version: self.version,
            route: self.route,
            pool_id: self.pool_id,
            asset_binding_commitment: self.asset_binding_commitment,
            audit_policy_digest: self.audit_policy_digest,
            audit_key_epoch: self.audit_key_epoch,
            lifecycle: self.lifecycle,
            governance_digest: self.governance_digest,
            prior_revisions: Vec::new(),
        };
        state_transaction
            .rotate_private_settlement_pool_policy_v1(self.expected_governance_digest, replacement)
            .map_err(|_| invalid_pool_activation())?;
        Ok(())
    }
}

// The successor rebinds both earlier interfaces to refusal. An old envelope
// cannot install an unclassified revision after the new table is selected.
pub(super) fn refuse_unclassified_pool(
    _: &InstructionBox,
    _: &AccountId,
    _: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    Some(Err(invalid_pool_activation()))
}

impl Execute for ActivatePaddedPrivateSettlementPoolV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        super::privacy::ensure_privacy_governance(authority, state_transaction)?;
        let activation = self.activation;
        activation
            .validate()
            .map_err(|_| invalid_pool_activation())?;
        let projection = PrivateSettlementPoolGovernanceProjectionV1 {
            version: activation.version,
            route: activation.route,
            pool_id: activation.pool_id,
            asset_binding_commitment: activation.asset_binding_commitment,
            audit_policy_digest: activation.audit_policy_digest,
            audit_key_epoch: activation.audit_key_epoch,
            lifecycle: activation.lifecycle,
            governance_digest: activation.governance_digest,
            prior_revisions: Vec::new(),
        };
        state_transaction
            .bootstrap_padded_private_settlement_pool_v1(
                projection,
                &activation.initial_commitments,
                Some(self.capsule_padding),
            )
            .map_err(|_| invalid_pool_activation())?;
        Ok(())
    }
}

impl Execute for RotatePaddedPrivateSettlementPoolPolicyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        super::privacy::ensure_privacy_governance(authority, state_transaction)?;
        let rotation = self.rotation;
        rotation.validate().map_err(|_| invalid_pool_activation())?;
        let replacement = PrivateSettlementPoolGovernanceProjectionV1 {
            version: rotation.version,
            route: rotation.route,
            pool_id: rotation.pool_id,
            asset_binding_commitment: rotation.asset_binding_commitment,
            audit_policy_digest: rotation.audit_policy_digest,
            audit_key_epoch: rotation.audit_key_epoch,
            lifecycle: rotation.lifecycle,
            governance_digest: rotation.governance_digest,
            prior_revisions: Vec::new(),
        };
        state_transaction
            .rotate_padded_private_settlement_pool_policy_v1(
                rotation.expected_governance_digest,
                replacement,
                Some(self.capsule_padding),
            )
            .map_err(|_| invalid_pool_activation())?;
        Ok(())
    }
}

impl Execute for FinalizeAtomicPrivateSettlementV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if authority != self.commit_bundle.manifest.sponsor() {
            return Err(invalid_carrier());
        }
        let bundle_digest = private_settlement_commit_bundle_digest_v1(&self.commit_bundle)
            .map_err(|_| invalid_carrier())?;
        let instruction_digest = private_settlement_carrier_instruction_digest_v1(&self)
            .map_err(|_| invalid_carrier())?;
        state_transaction
            .consume_private_settlement_carrier_binding_v1(bundle_digest, instruction_digest)
            .map_err(|_| invalid_carrier())?;

        let batch_digest = self
            .account_authorization()
            .map_err(|_| invalid_carrier())?;
        // Read the pins before the receipt removes them with the bundle's other rows.
        let pinned = state_transaction
            .private_settlement_pinned_locks_v1(&self.commit_bundle.manifest.bundle_id);
        let finalized_height = state_transaction.block_height();
        let receipt = self.commit_bundle.into_receipt(finalized_height);
        let outcome = state_transaction
            .apply_private_settlement_receipt_v1(receipt)
            .map_err(|_| invalid_carrier())?;
        finalize_account_redemption_v1(
            state_transaction,
            outcome,
            self.account_batch.as_ref().zip(batch_digest),
            &pinned,
        )
    }
}

/// Pay a bridge bundle's ordinary recipients in the same transaction as its receipt.
///
/// A receipt that was not newly applied must never finalize an account plan: the credits
/// are owed exactly once, together with the private effects, so anything but
/// [`PrivateSettlementGlobalStateOutcomeV1::Applied`] with a plan is refused. `released`
/// are the funding locks the bundle pinned at Register, which the receipt just unpinned;
/// redemption accepts exactly the plan's debit locks, and a bundle without a plan pinned none.
fn finalize_account_redemption_v1(
    state_transaction: &mut StateTransaction<'_, '_>,
    outcome: PrivateSettlementGlobalStateOutcomeV1,
    account: Option<(
        &iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1,
        [u8; 32],
    )>,
    released: &[iroha_data_model::escrow::EscrowId],
) -> Result<(), Error> {
    match (outcome, account) {
        (_, None) if released.is_empty() => Ok(()),
        (_, None) => Err(Error::InvariantViolation(
            "private-settlement bundle pinned funding locks but carries no account plan".into(),
        )),
        (PrivateSettlementGlobalStateOutcomeV1::Applied, Some((batch, digest))) => {
            super::escrow::account_settlement::redeem(state_transaction, batch, digest, released)
        }
        (PrivateSettlementGlobalStateOutcomeV1::Idempotent, Some(_)) => {
            Err(Error::InvariantViolation(
                "private-settlement account plan needs a newly applied receipt".into(),
            ))
        }
    }
}

impl Execute for RegisterAtomicPrivateSettlementPrepareV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if authority != self.barrier.manifest.sponsor() {
            return Err(invalid_carrier());
        }
        // A bridge bundle registers the exact plan its Finalize will carry, and no
        // other bundle registers one.
        let digest = self
            .account_authorization()
            .map_err(|_| invalid_carrier())?;
        // Refuse a plan that Finalize could not settle in the current State, then pin
        // its funding locks: from here until Finalize, Abort or the bundle's expiry no
        // escrow path can move them, so the payers cannot withdraw after Commit.
        let pinned = match (&self.account_batch, digest) {
            (Some(batch), Some(digest)) => {
                super::escrow::account_settlement::ensure_settleable_plan(
                    state_transaction,
                    batch,
                )?;
                super::escrow::account_settlement::pin_funding_locks(
                    state_transaction,
                    batch,
                    digest,
                )?
            }
            (None, None) => Vec::new(),
            _ => return Err(invalid_carrier()),
        };
        let payload_digest = self.barrier.prepared_bundle_digest;
        let instruction_digest =
            private_settlement_prepare_lock_carrier_instruction_digest_v1(&self)
                .map_err(|_| invalid_carrier())?;
        state_transaction
            .consume_private_settlement_carrier_binding_v1(payload_digest, instruction_digest)
            .map_err(|_| invalid_carrier())?;
        state_transaction
            .apply_private_settlement_prepare_locks_v1(&(self.barrier), &pinned)
            .map_err(|_| invalid_carrier())?;
        Ok(())
    }
}

impl Execute for AbortAtomicPrivateSettlementV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if authority != self.manifest.sponsor() {
            return Err(invalid_abort());
        }
        let manifest_digest = self
            .manifest
            .manifest_digest()
            .map_err(|_| invalid_abort())?;
        let instruction_digest = private_settlement_abort_carrier_instruction_digest_v1(&self)
            .map_err(|_| invalid_abort())?;
        state_transaction
            .consume_private_settlement_carrier_binding_v1(manifest_digest, instruction_digest)
            .map_err(|_| invalid_abort())?;

        let finalized_height = state_transaction.block_height();
        let receipt = private_settlement_abort_receipt_v1(&(self), authority, finalized_height)?;
        state_transaction
            .apply_private_settlement_abort_v1(receipt)
            .map_err(|_| invalid_abort())?;
        Ok(())
    }
}

fn private_settlement_abort_receipt_v1(
    carrier: &AbortAtomicPrivateSettlementV1,
    authority: &AccountId,
    finalized_height: u64,
) -> Result<PrivateSettlementAbortReceiptV1, Error> {
    carrier.manifest.validate().map_err(|_| invalid_abort())?;
    if authority != carrier.manifest.sponsor()
        || finalized_height < carrier.manifest.authority_context_height
        || (finalized_height > carrier.manifest.expiry_height)
            != (carrier.reason == PrivateSettlementAbortReasonV1::Expired)
    {
        return Err(invalid_abort());
    }
    let manifest_digest = carrier
        .manifest
        .manifest_digest()
        .map_err(|_| invalid_abort())?;
    let receipt = PrivateSettlementAbortReceiptV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: carrier.manifest.network_id,
        bundle_id: carrier.manifest.bundle_id,
        manifest_digest,
        finalized_height,
        reason: carrier.reason,
    };
    receipt.validate().map_err(|_| invalid_abort())?;
    Ok(receipt)
}

fn invalid_carrier() -> Error {
    Error::InvariantViolation("private-settlement global carrier is invalid".into())
}

fn invalid_pool_activation() -> Error {
    Error::InvariantViolation("private-settlement pool activation is invalid or inactive".into())
}

fn invalid_abort() -> Error {
    Error::InvariantViolation("private-settlement abort carrier is invalid".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_settlement::global_state::tests::fixture;
    use iroha_data_model::nexus::PrivateSettlementAbortReasonV1;
    use iroha_test_samples::gen_account_in;

    #[test]
    fn abort_carrier_derives_only_the_bound_public_receipt() {
        let (_, finalized, _) = fixture();
        let manifest = finalized.manifest;
        let sponsor = manifest.sponsor().clone();
        let height = manifest.expiry_height;
        let expected_digest = manifest.manifest_digest().expect("manifest digest");
        let receipt = private_settlement_abort_receipt_v1(
            &(AbortAtomicPrivateSettlementV1::new(
                manifest.clone(),
                PrivateSettlementAbortReasonV1::ParticipantRejected,
            )),
            &sponsor,
            height,
        )
        .expect("valid sponsor abort");

        assert_eq!(receipt.network_id, manifest.network_id);
        assert_eq!(receipt.bundle_id, manifest.bundle_id);
        assert_eq!(receipt.manifest_digest, expected_digest);
        assert_eq!(receipt.finalized_height, height);
        assert_eq!(
            receipt.reason,
            PrivateSettlementAbortReasonV1::ParticipantRejected
        );
    }

    /// A carrier that exhausts this node's encode-work allowance before its signed binding is
    /// checked has no verdict. Without a binding, the carrier is a rejection every node reaches.
    fn assert_undigested_carrier_is_retryable<C: Execute + Clone>(
        state: &crate::state::State,
        sponsor: &AccountId,
        carrier: &C,
    ) {
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            core::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        crate::execution_attempt::sweep_encode_work(|limits| {
            let mut transaction = block.transaction();
            let mut attempt = None;
            let _ = norito::core::with_bounded_encode_work(limits, || {
                let outcome = carrier.clone().execute(sponsor, &mut transaction);
                let exhausted = norito::core::encode_work_refusal().is_some();
                attempt = Some((outcome, exhausted, transaction.ensure_execution_ready()));
                Ok(())
            });
            let (outcome, exhausted, ready) = attempt.expect("the carrier ran");
            assert!(outcome.is_err());
            assert_eq!(
                ready.err().map(|retained| retained.reason()),
                exhausted.then_some(ivm::error::ExecutionDeferral::ActiveMemoryCapacity)
            );
            assert_eq!(transaction.is_execution_deferred(), exhausted);
            exhausted
        });
    }

    #[test]
    fn settlement_carriers_defer_when_this_node_cannot_encode_their_digests() {
        let (bundle, _) =
            crate::private_settlement::coordinator::tests::certified_commit_bundle_fixture();
        let sponsor = bundle.manifest.sponsor().clone();
        let state = crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let [register, finalize, abort] =
            crate::private_settlement::carrier::tests::original_carrier_instructions(&bundle);
        let carrier = register
            .as_any()
            .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
            .unwrap();
        assert_undigested_carrier_is_retryable(&state, &sponsor, carrier);
        let carrier = finalize
            .as_any()
            .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
            .unwrap();
        assert_undigested_carrier_is_retryable(&state, &sponsor, carrier);
        let carrier = abort
            .as_any()
            .downcast_ref::<AbortAtomicPrivateSettlementV1>()
            .unwrap();
        assert_undigested_carrier_is_retryable(&state, &sponsor, carrier);
    }

    #[test]
    fn finalize_pays_an_account_plan_only_with_a_newly_applied_receipt() {
        use crate::private_settlement::global_state::PrivateSettlementGlobalStateOutcomeV1::{
            Applied, Idempotent,
        };
        let state = crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            core::num::NonZeroU64::new(1).unwrap(),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block
            .transaction_for_fastpq_testing(iroha_crypto::Hash::new(b"finalize-account-outcome"));
        // An empty plan on this network redeems vacuously, so only the outcome decides.
        let plan = iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1 {
            network_id: *tx.network_id(),
            debits: Vec::new(),
            credits: Vec::new(),
        };
        let account = Some((&plan, [7; 32]));
        assert!(finalize_account_redemption_v1(&mut tx, Applied, account, &[]).is_ok());
        assert!(finalize_account_redemption_v1(&mut tx, Idempotent, account, &[]).is_err());
        assert!(finalize_account_redemption_v1(&mut tx, Applied, None, &[]).is_ok());
        assert!(finalize_account_redemption_v1(&mut tx, Idempotent, None, &[]).is_ok());
        // A bundle without a plan pinned nothing; a pin without a plan is an invariant breach.
        let stray = [iroha_data_model::escrow::EscrowId::new(
            iroha_crypto::Hash::new(b"stray pin"),
        )];
        assert!(finalize_account_redemption_v1(&mut tx, Applied, None, &stray).is_err());
        // An empty plan accepts no released lock either: redemption checks the exact set.
        assert!(finalize_account_redemption_v1(&mut tx, Applied, account, &stray).is_err());
        // With a plan, the Applied outcome reaches redemption and its custody checks.
        let foreign = iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1 {
            network_id: iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
                    [0x7f; 32],
                )),
            ),
            ..plan.clone()
        };
        assert!(
            finalize_account_redemption_v1(&mut tx, Applied, Some((&foreign, [7; 32])), &[])
                .is_err()
        );
    }

    #[test]
    fn abort_carrier_rejects_wrong_authority_and_expiry_reason() {
        let (_, finalized, _) = fixture();
        let manifest = finalized.manifest;
        let (outsider, _) = gen_account_in("private-settlement-abort-outsider");
        assert!(
            private_settlement_abort_receipt_v1(
                &AbortAtomicPrivateSettlementV1::new(
                    manifest.clone(),
                    PrivateSettlementAbortReasonV1::ParticipantRejected,
                ),
                &outsider,
                manifest.expiry_height,
            )
            .is_err()
        );
        assert!(
            private_settlement_abort_receipt_v1(
                &AbortAtomicPrivateSettlementV1::new(
                    manifest.clone(),
                    PrivateSettlementAbortReasonV1::ParticipantRejected,
                ),
                manifest.sponsor(),
                manifest.expiry_height + 1,
            )
            .is_err()
        );
        assert!(
            private_settlement_abort_receipt_v1(
                &AbortAtomicPrivateSettlementV1::new(
                    manifest.clone(),
                    PrivateSettlementAbortReasonV1::Expired,
                ),
                manifest.sponsor(),
                manifest.expiry_height,
            )
            .is_err()
        );
    }
}
