//! The version 1 remark recipient parser (`specs/account_id_commitment.md`
//! section 9.3.5, plan step 1).
//!
//! A version 1 recipient is a retired-layout literal. This parser decodes it
//! as `specs/account_structure.md` §2.3 defines it, exactly as the claim path
//! reads `sora_nexus_claim_recipient` today, validates its controller and
//! applies `R`, with the derived table `D` first. It is selected by the
//! remark's explicit version, reads a SORA 2 record rather than a Minamoto
//! address, and only [`super::resolve_recipient`] calls it (section 9.3.6).
//!
//! TODO: delete this module at the version 1 issuance end (section 9.3.5, plan
//! step 6), when the frozen recipient table replaces it.

use super::{
    super::{AdoptionRekey, decode_retired_literal, rekey_controller_id, retired_controller},
    CLAIM_CHAIN_DISCRIMINANT, ClaimRecipient, RecipientReview, ResolvedRecipient,
};
use crate::account::AccountController;

/// Resolve a version 1 recipient without surrounding whitespace.
pub(super) fn resolve(
    literal: &str,
    rekey: &AdoptionRekey,
) -> Result<ResolvedRecipient, RecipientReview> {
    let retired = decode_retired_literal(literal, CLAIM_CHAIN_DISCRIMINANT)
        .map_err(RecipientReview::RetiredLiteral)?;
    if let Some(entry) = rekey.derived_entry(&retired) {
        return Err(RecipientReview::DerivedAccount {
            domain: entry.domain,
            protocol_id: entry.new_id,
        });
    }
    let id = rekey_controller_id(&retired).map_err(RecipientReview::RetiredLiteral)?;
    let recipient = match retired_controller(&retired).map_err(RecipientReview::RetiredLiteral)? {
        AccountController::Single(_) => ClaimRecipient::SingleKey(id),
        AccountController::Multisig(policy) => ClaimRecipient::Multisig {
            id,
            policy: Some(policy),
        },
    };
    Ok(ResolvedRecipient {
        retired: Some(retired),
        recipient,
    })
}
