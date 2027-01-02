//! The BLS key under which destinations know each seat of a committee (§4.2.2 G0).
//!
//! A seat that votes with BLS is its own answer. A seat that votes with ML-DSA-65 has the key
//! that the genesis parameter `sccp_outbound_seats_v1` binds to it. Every comparison of a voter
//! with a generation key reads this one owner, so that no two rules can disagree on a seat.

use crate::{
    execution_attempt::{ExecutionAttemptError, json_decode_attempt_error},
    state::{ParameterChangeError, StateTransaction, WorldReadOnly},
};
use iroha_crypto::{Algorithm, PublicKey, bls_normal_pop_verify};
use iroha_data_model::parameter::{
    CustomParameter,
    sccp_outbound_seats::{SccpOutboundSeatV1, parameter_id, seats},
};
use iroha_model_base::peer::PeerId;

/// The seats fixed by signed genesis; none where the committee votes with BLS only.
#[derive(Default)]
pub(crate) struct OutboundSeats(Vec<SccpOutboundSeatV1>);

impl OutboundSeats {
    /// Read the committed seats.
    ///
    /// # Errors
    /// Keeps a local decode refusal apart from a parameter that holds no seats.
    pub(crate) fn read(
        world: &(impl WorldReadOnly + ?Sized),
    ) -> Result<Self, ExecutionAttemptError<()>> {
        world
            .parameters()
            .custom()
            .get(parameter_id())
            .map_or_else(|| Ok(Vec::new()), seats)
            .map(Self)
            .map_err(|error| json_decode_attempt_error(error, |_| ()))
    }

    /// The BLS key of `voter`; `None` when destinations know no key for it.
    pub(crate) fn key<'a>(&'a self, voter: &'a PeerId) -> Option<&'a [u8; 48]> {
        let (algorithm, bytes) = voter.public_key().borrowed_parts().ok()?;
        match algorithm {
            Algorithm::BlsNormal => bytes.try_into().ok(),
            Algorithm::MlDsa => self
                .0
                .iter()
                .find(|seat| seat.validator == *voter)
                .map(|seat| &seat.key),
            _ => None,
        }
    }
}

/// Admit the reserved custom parameter once, from the signed genesis whose committee it seats.
///
/// Every founding voter has exactly one row: by its own identity when it votes with ML-DSA-65,
/// by its BLS key when it votes with BLS. Each row proves possession of its BLS key, which the
/// aggregate signature needs against rogue keys.
///
/// # Errors
/// Refuses the parameter outside Global genesis, a second time, in a noncanonical form, for
/// other seats than the founding ones and with an invalid proof. Keeps a local decode refusal.
pub(crate) fn admit(
    stx: &StateTransaction<'_, '_>,
    parameter: &CustomParameter,
) -> Result<(), ParameterChangeError> {
    let genesis = stx
        .native_genesis_context
        .filter(|_| stx._curr_block.is_genesis())
        .ok_or(ParameterChangeError::Invalid(
            "SCCP outbound seats can only be set by signed Global genesis",
        ))?;
    if stx
        .world
        .parameters
        .get()
        .custom()
        .contains_key(parameter_id())
    {
        return Err(ParameterChangeError::Invalid(
            "SCCP outbound seats can only be set once",
        ));
    }
    let seats = seats(parameter).map_err(|error| {
        match json_decode_attempt_error(error, |_| {
            ParameterChangeError::Invalid("invalid SCCP outbound seats")
        }) {
            ExecutionAttemptError::Deferred(original) => ParameterChangeError::Deferred(original),
            ExecutionAttemptError::Rejected(invalid) => invalid,
        }
    })?;
    // The rows repeat neither a validator nor a key, so equal counts leave no row unmatched.
    let seated = |voter: &PeerId| {
        voter
            .public_key()
            .borrowed_parts()
            .is_ok_and(|(algorithm, bytes)| {
                seats.iter().any(|seat| match algorithm {
                    Algorithm::BlsNormal => seat.key == bytes,
                    _ => seat.validator == *voter,
                })
            })
    };
    if seats.len() != genesis.committee.len()
        || !genesis
            .committee
            .iter()
            .all(|member| seated(&member.validator))
    {
        return Err(ParameterChangeError::Invalid(
            "SCCP outbound seats differ from the founding committee",
        ));
    }
    let possessed = |seat: &SccpOutboundSeatV1| {
        PublicKey::from_bytes(Algorithm::BlsNormal, &seat.key)
            .is_ok_and(|key| bls_normal_pop_verify(&key, &seat.proof_of_possession).is_ok())
    };
    if !seats.iter().all(possessed) {
        return Err(ParameterChangeError::Invalid(
            "an SCCP outbound seat does not prove possession of its BLS key",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
