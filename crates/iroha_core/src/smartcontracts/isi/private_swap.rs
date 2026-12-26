//! Native global carrier execution of swap pools and priced private settlement.
//!
//! Each handler consumes the one-use binding of its signed carrier against
//! the exact instruction it executes, then delegates to the World execution in
//! `crate::state::private_swap_execution`. A refusal is reported as one
//! redacted invariant violation and writes nothing.

use super::*;
use crate::private_swap::carrier::{
    PrivateSwapCarrierKindV1, private_swap_carrier_instruction_identity_v1,
};
use iroha_data_model::isi::private_swap::{
    RecordPricedSettlementCommitV1, RegisterPricedSettlementPrepareV1, RegisterPrivateSwapPoolV1,
    ReleaseExpiredPricedSettlementV1, UpdatePrivateSwapPoolV1,
};

/// Consume the signed carrier binding for the exact executing instruction.
fn consume_carrier<T: norito::NoritoSerialize>(
    kind: PrivateSwapCarrierKindV1,
    instruction: &T,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let identity = private_swap_carrier_instruction_identity_v1(kind, instruction)
        .map_err(|_| invalid_carrier())?;
    state_transaction
        .consume_private_swap_carrier_binding_v1(identity)
        .map_err(|_| invalid_carrier())
}

impl Execute for RegisterPrivateSwapPoolV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        consume_carrier(
            PrivateSwapCarrierKindV1::RegisterPool,
            &self,
            state_transaction,
        )?;
        state_transaction
            .apply_private_swap_pool_registration_v1(authority, &self)
            .map_err(|_| invalid_carrier())?;
        Ok(())
    }
}

impl Execute for UpdatePrivateSwapPoolV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        consume_carrier(
            PrivateSwapCarrierKindV1::UpdatePool,
            &self,
            state_transaction,
        )?;
        state_transaction
            .apply_private_swap_pool_update_v1(authority, &self)
            .map_err(|_| invalid_carrier())?;
        Ok(())
    }
}

impl Execute for RegisterPricedSettlementPrepareV1 {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if authority != self.barrier.manifest.intent.material.sponsor() {
            return Err(invalid_carrier());
        }
        consume_carrier(
            PrivateSwapCarrierKindV1::RegisterPrepare,
            &self,
            state_transaction,
        )?;
        state_transaction
            .apply_priced_prepare_registration_v1(authority, &self.barrier)
            .map_err(|_| invalid_carrier())?;
        Ok(())
    }
}

impl Execute for RecordPricedSettlementCommitV1 {
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        // Any account may record: the certificate, not the signer, authorizes.
        consume_carrier(
            PrivateSwapCarrierKindV1::RecordCommit,
            &self,
            state_transaction,
        )?;
        state_transaction
            .apply_priced_commit_record_v1(&self.certificate)
            .map_err(|_| invalid_carrier())?;
        Ok(())
    }
}

impl Execute for ReleaseExpiredPricedSettlementV1 {
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        // Any account may release after expiry: the height authorizes.
        consume_carrier(
            PrivateSwapCarrierKindV1::ReleaseExpired,
            &self,
            state_transaction,
        )?;
        state_transaction
            .apply_priced_release_v1(&self.bundle_id, &self.prepared_bundle_digest)
            .map_err(|_| invalid_carrier())?;
        Ok(())
    }
}

fn invalid_carrier() -> Error {
    Error::InvariantViolation("private-swap global carrier is invalid".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_one_redacted_invariant_violation() {
        let Error::InvariantViolation(message) = invalid_carrier() else {
            panic!("a refused private-swap carrier is an invariant violation");
        };
        assert_eq!(
            message.to_string(),
            "private-swap global carrier is invalid"
        );
    }
}
