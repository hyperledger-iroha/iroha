//! One-time producer. Delete alongside the predecessor decoder at issuance end.

use iroha_claim_issuer::{FreezeAnchor, FrozenRecipients, PublicationRow, ServiceError};

use super::{
    ClaimRekey, PaymentExclusions, VerifiedBurns, recipient_table, review_code, verify_consumed,
};

/// Construct the candidate public inventory from the authenticated adoption
/// checkpoint and the complete SORA 2 history through the last v1 block.
/// This operation alone does not establish completeness or finality. Each
/// validator must reproduce the digest before governance approves it.
///
/// # Errors
/// Refuses unresolved payment records, different checkpoint heights,
/// an unattested derived table, or burns past the finalized cutoff.
pub fn freeze(
    anchor: FreezeAnchor,
    burns: &VerifiedBurns,
    exclusions: &PaymentExclusions,
    mapping: &ClaimRekey<'_>,
) -> Result<FrozenRecipients, ServiceError> {
    if mapping.attested_at != Some(anchor.checkpoint)
        || exclusions.consumed.checkpoint != anchor.checkpoint
        || !exclusions.consumed.unreadable.is_empty()
        || !exclusions.unresolved.is_empty()
        || !exclusions.claimed_after.is_empty()
        || !exclusions.unreadable_later.is_empty()
        || burns.by_hash.values().any(|entries| {
            let Some((first, rest)) = entries.split_first() else {
                return true;
            };
            let block = first.sora2_block;
            block > anchor.cutoff || rest.iter().any(|burn| burn.sora2_block != block)
        })
    {
        return Err(ServiceError::Freeze);
    }
    let recipients = recipient_table(burns, exclusions, mapping);
    if !verify_consumed(&recipients, exclusions) {
        return Err(ServiceError::Freeze);
    }
    let rows = recipients.into_iter().map(|entry| PublicationRow {
        burn: entry.burn,
        recipient: entry
            .resolution
            .map(|resolved| resolved.recipient)
            .map_err(|review| review_code(&review)),
    });
    FrozenRecipients::prepare(
        anchor,
        rows,
        exclusions.consumed.by_hash.keys().copied(),
        exclusions.reserved.iter().copied(),
    )
}

#[cfg(test)]
mod tests;
