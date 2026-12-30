//! One-time projection of the four original Taira SCCP registrations.
//!
//! The original execution witness authenticates the unchanged delta before
//! this point. A member's opaque owner bytes must match the registration
//! signed at genesis for its exact consensus key. Recover the commitment
//! from that signed public key, never from an account layout in the delta.
//! Remove with the Taira adoption archive.

use super::{
    AllocationBudget, ChargedBuffer, Error, Preparation, RetainedSccpGeneration, TairaOriginV1,
    generation_error, invalid,
};
use iroha_crypto::{Algorithm, PreparedPublicKeyDecode};
use iroha_data_model::{
    account::{AccountId, AccountIdBytes},
    sccp::generation::SccpGenerationMemberV1,
};
use iroha_model_base::topology::LaneId;
use norito::{Error as WireError, codec::verify_exact_payload, core as wire};
use std::io::Write as _;

struct Registration<'a> {
    key: [u8; 48],
    owner: &'a [u8],
    validator: AccountId,
}

fn take<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], WireError> {
    let (len, width) = wire::inspect_len_from_slice(rest)?;
    let (field, tail) = rest
        .get(width..)
        .and_then(|bytes| bytes.split_at_checked(len))
        .ok_or(WireError::LengthMismatch)?;
    *rest = tail;
    Ok(field)
}

fn only(mut bytes: &[u8]) -> Result<&[u8], WireError> {
    let field = take(&mut bytes)?;
    if !bytes.is_empty() {
        return Err(WireError::LengthMismatch);
    }
    Ok(field)
}

// Fixed offsets in the unique SHA-pinned 89,625-byte signed proposal, as
// in TairaOriginV1::fee_policy. Each starts at the lane field of one
// RegisterPublicLaneValidator. The following fields are its controller,
// consensus PeerId and self-stake account. No delta chooses a key or offset.
fn registrations(origin: &TairaOriginV1) -> Result<[Registration<'_>; 4], WireError> {
    let registration = |offset: usize| {
        let mut row = origin
            .proposal()
            .get(offset..)
            .ok_or(WireError::LengthMismatch)?;
        verify_exact_payload(&LaneId::SINGLE, take(&mut row)?)?;
        let owner = take(&mut row)?;
        let peer = only(take(&mut row)?)?;
        if take(&mut row)? != owner {
            return Err(WireError::NonCanonicalEncoding);
        }
        // The signed AccountController::Single holds an ordinary canonical
        // Ed25519 public key. Both key reads use the allocation-free verifier.
        let signing = owner
            .strip_prefix(&[0; 4])
            .ok_or(WireError::NonCanonicalEncoding)?;
        let validator =
            PreparedPublicKeyDecode::with_validated_payload(only(signing)?, |algorithm, bytes| {
                if algorithm != Algorithm::Ed25519 {
                    return Err(WireError::NonCanonicalEncoding);
                }
                AccountIdBytes::single_key(algorithm, bytes)
                    .map(AccountId::from_id_bytes)
                    .map_err(|_| WireError::NonCanonicalEncoding)
            })?;
        let key = PreparedPublicKeyDecode::with_validated_payload(peer, |algorithm, bytes| {
            if algorithm != Algorithm::BlsNormal
                || !origin.validators().iter().any(|v| {
                    v.public_key
                        .borrowed_parts()
                        .is_ok_and(|parts| parts == (algorithm, bytes))
                })
            {
                return Err(WireError::NonCanonicalEncoding);
            }
            bytes.try_into().map_err(|_| WireError::LengthMismatch)
        })?;
        Ok(Registration {
            key,
            owner,
            validator,
        })
    };
    let mut slots = [
        registration(68309)?,
        registration(69183)?,
        registration(70057)?,
        registration(70931)?,
    ];
    // SCCP slots are ordered by their compressed BLS keys, independently
    // of both transaction order and the proof roster's positions.
    slots.sort_unstable_by_key(|slot| slot.key);
    if origin.validators().len() != slots.len()
        || slots.iter().enumerate().any(|(i, slot)| {
            slots[..i]
                .iter()
                .any(|old| old.key == slot.key || old.validator == slot.validator)
        })
    {
        return Err(WireError::NonCanonicalEncoding);
    }
    Ok(slots)
}

struct Members([Option<SccpGenerationMemberV1>; 4]);

impl wire::SerializePayload for Members {
    fn serialize(&self, out: &mut wire::Encoder<'_>) -> Result<(), WireError> {
        wire::write_element_sequence::<Option<SccpGenerationMemberV1>, _>(out, self.0.iter())
    }
}

fn members(bytes: &[u8], slots: &[Registration<'_>; 4]) -> Result<Members, WireError> {
    let (count, width) = wire::inspect_seq_len_slice(bytes)?;
    if count != slots.len() {
        return Err(WireError::LengthMismatch);
    }
    let mut rows = bytes.get(width..).ok_or(WireError::LengthMismatch)?;
    let mut result = Members([const { None }; 4]);
    for (mapped, slot) in result.0.iter_mut().zip(slots) {
        let option = take(&mut rows)?;
        if option == [0] {
            continue; // An unresolved member must remain unresolved.
        }
        let mut row = only(
            option
                .strip_prefix(&[1])
                .ok_or(WireError::NonCanonicalEncoding)?,
        )?;
        verify_exact_payload(&LaneId::SINGLE, take(&mut row)?)?;
        if take(&mut row)? != slot.owner {
            return Err(WireError::NonCanonicalEncoding);
        }
        let activation_height = u64::from_le_bytes(
            only(row)?
                .try_into()
                .map_err(|_| WireError::LengthMismatch)?,
        );
        *mapped = Some(SccpGenerationMemberV1 {
            lane_id: LaneId::SINGLE,
            validator: slot.validator.clone(),
            activation_height,
        });
    }
    if !rows.is_empty() {
        return Err(WireError::LengthMismatch);
    }
    Ok(result)
}

pub(super) fn generation(
    origin: &TairaOriginV1,
    bytes: &[u8],
    budget: &AllocationBudget,
) -> Result<RetainedSccpGeneration, Error> {
    // Four current IDs are no larger than the original controllers. The
    // source remains untouched for root validation, retries and later reads.
    let mut image = ChargedBuffer::new(bytes.len(), budget).map_err(Preparation::from)?;
    image.append(bytes).map_err(|_| Preparation::Invariant)?;
    let (len, slots) = wire::classify_decode_attempt(|| {
        let _flags = wire::DecodeFlagsGuard::enter(wire::default_encode_flags());
        let slots = registrations(origin)?;
        let mut source = bytes;
        for _ in 0..3 {
            take(&mut source)?; // generation, committee root, ordered keys
        }
        let prefix = bytes.len() - source.len();
        let mapped = members(take(&mut source)?, &slots)?;
        let mut remaining = &mut image.as_mut_slice()[prefix..];
        wire::write_len_prefixed(&mut wire::Encoder::new(&mut remaining), &mapped)?;
        remaining.write_all(source)?;
        Ok((bytes.len() - remaining.len(), slots))
    })?;
    // Require the ordinary exact canonical representation, key ordering,
    // committee root, lifecycle and activation constraints on the full row.
    let record = RetainedSccpGeneration::decode_canonical(&image.as_slice()[..len], budget)
        .map_err(generation_error)?;
    if record.keys.len() != slots.len()
        || record
            .keys
            .iter()
            .zip(&slots)
            .any(|(key, slot)| key != &slot.key)
    {
        return Err(invalid(
            "archived SCCP generation keys differ from signed registrations",
        ));
    }
    Ok(record)
}

#[cfg(test)]
mod tests;
