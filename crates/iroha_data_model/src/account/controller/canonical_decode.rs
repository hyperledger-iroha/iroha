//! Validate canonical V1 multisig identities at every binary and JSON decode boundary.

use super::PublicKey;
use super::{CanonicalPolicyValidation, MultisigMember, MultisigPolicy};

#[derive(crate::DeriveJsonDeserialize)]
#[norito(deny_unknown_fields, no_fast_from_json)]
struct PolicyFields {
    version: u8,
    threshold: u16,
    members: Vec<MultisigMember>,
}

#[derive(crate::DeriveJsonDeserialize)]
#[norito(deny_unknown_fields, no_fast_from_json)]
struct MemberFields {
    public_key: PublicKey,
    weight: u16,
}

impl PolicyFields {
    fn validate(self) -> Result<MultisigPolicy, super::MultisigPolicyError> {
        MultisigPolicy::from_serialized(self.version, self.threshold, self.members)
    }
}

impl MemberFields {
    fn validate(self) -> Result<MultisigMember, super::MultisigPolicyError> {
        MultisigMember::new(self.public_key, self.weight)
    }
}

fn policy_error(error: super::MultisigPolicyError) -> norito::Error {
    norito::core::prepaid_validation_error("invalid account controller", || {
        norito::Error::Message(error.to_string())
    })
}

pub(super) fn validate_policy(value: MultisigPolicy) -> Result<MultisigPolicy, norito::Error> {
    MultisigPolicy::from_serialized(value.version, value.threshold, value.members)
        .map_err(policy_error)
}

/// Refuse a policy over [`super::MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`] from the
/// extent of its frame, before any member is decoded.
///
/// `offset` is the start of the `members` field in the policy's payload. Under
/// the default layout the frame's extent is the canonical length. A frame in
/// another layout, or one whose framing the field decoder will refuse, is left
/// to that decoder and to the exact check in [`validate_policy`].
fn refuse_over_bound_frame(
    archived: &norito::core::Archived<MultisigPolicy>,
    offset: usize,
    version: u8,
) -> Result<(), norito::Error> {
    if !super::default_layout_active() {
        return Ok(());
    }
    let Some(rest) = norito::core::payload_slice(archived)?.get(offset..) else {
        return Ok(());
    };
    let Ok((len, prefix)) = norito::core::inspect_raw_len_from_slice_with_flags(
        rest,
        norito::core::default_encode_flags(),
    ) else {
        return Ok(());
    };
    let Some(field) = prefix
        .checked_add(len)
        .and_then(|end| rest.get(prefix..end))
    else {
        return Ok(());
    };
    let Ok((count, _)) = norito::core::inspect_raw_seq_len_slice(field) else {
        return Ok(());
    };
    let extent = offset.saturating_add(prefix).saturating_add(len);
    CanonicalPolicyValidation::shape(version, count, extent).map_err(policy_error)
}

impl<'de> norito::core::DeserializePayload<'de> for MultisigPolicy {
    fn deserialize(archived: &'de norito::core::Archived<Self>) -> Self {
        match <Self as norito::core::DeserializePayload<'de>>::try_deserialize(archived) {
            Ok(value) => value,
            Err(err) => panic!("norito: fallible deserialize failed for MultisigPolicy: {err:?}"),
        }
    }
    fn try_deserialize(
        archived: &'de norito::core::Archived<Self>,
    ) -> Result<Self, norito::core::Error> {
        let mut offset = 0_usize;
        let version = norito::core::decode_context_field_canonical::<u8>(archived, &mut offset)?;
        let threshold = norito::core::decode_context_field_canonical::<u16>(archived, &mut offset)?;
        refuse_over_bound_frame(archived, offset, version)?;
        let members = norito::core::decode_context_field_canonical::<Vec<MultisigMember>>(
            archived,
            &mut offset,
        )?;
        norito::core::finish_context_fields(archived, offset)?;
        validate_policy(MultisigPolicy {
            version,
            threshold,
            members,
        })
    }
}

pub(super) fn validate_member(value: MultisigMember) -> Result<MultisigMember, norito::Error> {
    MultisigMember::new(value.public_key, value.weight).map_err(|error| {
        norito::core::prepaid_validation_error("invalid account controller", || {
            norito::Error::Message(error.to_string())
        })
    })
}

macro_rules! validated_decode {
    ($target:ty, $fields:ty) => {
        impl<'de> norito::core::DecodeFromSlice<'de> for $target {
            fn decode_from_slice(bytes: &'de [u8]) -> Result<(Self, usize), norito::Error> {
                // The common field decoder honors the declared packed-struct layout
                // and calls the validating archived decoder derived on the owner.
                norito::core::decode_field_canonical::<Self>(bytes)
            }
        }

        impl norito::json::JsonDeserialize for $target {
            fn json_deserialize(
                parser: &mut norito::json::Parser<'_>,
            ) -> Result<Self, norito::json::Error> {
                let fields = <$fields as norito::json::JsonDeserialize>::json_deserialize(parser)?;
                fields
                    .validate()
                    .map_err(|error| norito::json::Error::Message(error.to_string()))
            }
        }
    };
}

validated_decode!(MultisigPolicy, PolicyFields);
validated_decode!(MultisigMember, MemberFields);

#[cfg(test)]
mod tests;
