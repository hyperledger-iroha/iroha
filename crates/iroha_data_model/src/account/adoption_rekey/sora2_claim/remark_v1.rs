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
    has_surrounding_whitespace,
};
use crate::account::{
    AccountAddressError, AccountController,
    address::{
        CHAIN_DISCRIMINANT_DEV, CHAIN_DISCRIMINANT_SORA, CHAIN_DISCRIMINANT_TEST,
        write_i105_sentinel,
    },
};

/// The most I105 symbols a version 1 literal's payload may have after its
/// chain sentinel: about 53 KiB of ID bytes, a policy of twenty ML-DSA-87
/// members. The adoption import's predecessor decoder has the same bound. A
/// longer literal goes to review as a resource refusal before any symbol is
/// decoded: the retired decoder's work grows with the square of a literal's
/// length, and a remark can be as long as a SORA 2 block allows.
pub(super) const MAX_PAYLOAD_SYMBOLS: usize = 1 << 16;

/// The longest chain sentinel: `n` and five decimal digits.
pub(super) const LONGEST_SENTINEL_SYMBOLS: usize = 6;

/// The most decimal digits of a numeric chain sentinel.
const NUMERIC_SENTINEL_DIGITS: usize = 5;

/// The chains with a named sentinel (`sora`, `test`, `dev`).
const NAMED_CHAINS: [u16; 3] = [
    CHAIN_DISCRIMINANT_SORA,
    CHAIN_DISCRIMINANT_TEST,
    CHAIN_DISCRIMINANT_DEV,
];

/// Resolve a version 1 recipient: bound the literal, its surrounding
/// whitespace included, then refuse that whitespace, then decode it. The bound
/// comes first, so a literal over it is a resource refusal whatever its ends
/// hold, as in `scripts/sora2_claim_recipient_table.py`.
pub(super) fn resolve(
    literal: &str,
    rekey: &AdoptionRekey,
) -> Result<ResolvedRecipient, RecipientReview> {
    if exceeds_payload_bound(literal) {
        return Err(RecipientReview::RetiredLiteral(
            AccountAddressError::DecodeResourceLimit,
        ));
    }
    if has_surrounding_whitespace(literal) {
        return Err(RecipientReview::SurroundingWhitespace);
    }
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

/// Whether `literal` is longer than any payload [`MAX_PAYLOAD_SYMBOLS`] admits
/// after the longest sentinel, or a payload the retired decoder would read is
/// longer than that bound: the one after a named chain's sentinel, or any one
/// after a canonical numeric sentinel (the decoder tries each reading).
fn exceeds_payload_bound(literal: &str) -> bool {
    let longer_than = |text: &str, symbols: usize| text.chars().nth(symbols).is_some();
    if longer_than(literal, MAX_PAYLOAD_SYMBOLS + LONGEST_SENTINEL_SYMBOLS) {
        return true;
    }
    for chain in NAMED_CHAINS {
        let mut numeric = [0; 6];
        let sentinel = write_i105_sentinel(chain, &mut numeric);
        // A named sentinel is ASCII, so its length is a character boundary.
        if literal.as_bytes().starts_with(sentinel) {
            return longer_than(&literal[sentinel.len()..], MAX_PAYLOAD_SYMBOLS);
        }
    }
    let Some(rest) = literal.strip_prefix('n') else {
        return false;
    };
    (1..=NUMERIC_SENTINEL_DIGITS)
        .filter_map(|digits| numeric_payload(rest, digits))
        .any(|payload| longer_than(payload, MAX_PAYLOAD_SYMBOLS))
}

/// The payload after a canonical numeric sentinel of `digits` digits at the
/// start of `rest` (the text after `n`), as the retired decoder reads one: the
/// digits are the sentinel of their chain, so without a leading zero and not a
/// named chain.
fn numeric_payload(rest: &str, digits: usize) -> Option<&str> {
    let text = rest.get(..digits)?;
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let chain: u16 = text.parse().ok()?;
    let mut numeric = [0; 6];
    let sentinel = write_i105_sentinel(chain, &mut numeric);
    (sentinel.split_first() == Some((&b'n', text.as_bytes()))).then(|| &rest[digits..])
}
