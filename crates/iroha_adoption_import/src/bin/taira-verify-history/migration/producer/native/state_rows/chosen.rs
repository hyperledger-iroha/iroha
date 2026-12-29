//! What a caller of the original network chose freely in a native row.
//!
//! The owner of an asset chooses the UID of a rule, an institution the reference of a link, and
//! whoever claims from the faucet the digest of his claim. Nobody checks what such a value means,
//! so it can be the digest of an original account, also by accident. A text or bytes of any
//! length can even hold a whole original address.
//!
//! None of that says anything about the conversion. So the last look passes over these places,
//! and what stands there goes on as it is: it is a word of its writer.
//!
//! Only a field with 32 bytes or more is in the list. No form of an account is shorter.
use iroha_model_base::state_path::StatePath;
use norito::core::{Header, WireLayout, read_len_from_slice_with_flags};
use std::{borrow::Cow, ops::Range};

/// The chosen places of one kind of row.
struct Chosen {
    /// The beginning of the path, as in [`super::paths::KINDS`].
    kind: &'static str,
    /// Steps of the path after that beginning.
    steps: &'static [usize],
    /// Members of the value by position: in the row, then in that member, and so on.
    members: &'static [&'static [usize]],
}

const fn chosen(
    kind: &'static str,
    steps: &'static [usize],
    members: &'static [&'static [usize]],
) -> Chosen {
    Chosen {
        kind,
        steps,
        members,
    }
}

const CHOSEN: &[Chosen] = &[
    // The digest of a claim comes from the metadata of the claimer's own transaction.
    chosen("faucet_claim_consumed_v1/", &[], &[&[2]]),
    // The UID of a rule.
    chosen("asset_uid_policy_v1/", &[1], &[&[1]]),
    chosen("asset_uid_binding_v1/", &[], &[&[2]]),
    chosen("asset_uid_usage_v1/", &[1], &[&[1]]),
    // The reference of an institution.
    chosen("asset_fi_link_attestation_v1/", &[3], &[&[3]]),
    chosen("asset_fi_link_v1/", &[], &[&[3]]),
    // The contract with the name of its entry, both references, and the UID. The rule compares
    // the account of the contract with its address.
    chosen(
        "sc/native/asset_fi_transfer_receipt_v1/",
        &[],
        &[&[6], &[8, 3], &[9, 3], &[10]],
    ),
    // The key of the issuer, his digest of an identity, and his digest of an order.
    chosen("retail_day_policy_v1/", &[], &[&[5]]),
    chosen("retail_day_usage_v1/", &[2], &[&[0, 2]]),
    chosen("retail_day_monetary_operation_v1/", &[1], &[&[4]]),
    // The digest of a manifest.
    chosen("sorafs_pin_accounting_v1/lineage/", &[0], &[]),
    chosen("sorafs_pin_accounting_v1/expiry/", &[1], &[]),
    chosen("sorafs_pin_accounting_v1/status/", &[1], &[]),
    // The ID of a provider, and the texts and bytes of any length that the council signed for it.
    chosen("sorafs/provider_admission/", &[0], &[&[8]]),
    // The IDs of a provider, of a movement and of an appeal, its evidence, and the reason of
    // whoever asks and of whoever decides.
    chosen("sorafs_reserve_provider_v1_", &[0], &[&[0, 0]]),
    chosen("sorafs_reserve_movement_v1_", &[0], &[&[0], &[1], &[11]]),
    chosen("sorafs_reserve_event_v1_", &[], &[&[3, 1], &[3, 2]]),
    chosen(
        "sorafs_reserve_appeal_v1_",
        &[0],
        &[&[0], &[1], &[4], &[5], &[11]],
    ),
];

/// The path and the value of a row without the places that a caller chose. A step of the path is
/// empty then, and a member of the value is zero in every byte.
pub(super) fn rest<'r>(
    path: &'r StatePath,
    value: Option<&'r [u8]>,
) -> (Cow<'r, str>, Option<Cow<'r, [u8]>>) {
    let text: &str = path.as_ref();
    let found = CHOSEN
        .iter()
        .find_map(|chosen| Some((chosen, text.strip_prefix(chosen.kind)?)));
    let Some((chosen, tail)) = found else {
        return (Cow::Borrowed(text), value.map(Cow::Borrowed));
    };
    let steps: Vec<&str> = tail
        .split('/')
        .enumerate()
        .map(|(at, step)| if chosen.steps.contains(&at) { "" } else { step })
        .collect();
    let value = value.map(|raw| {
        let mut rest = raw.to_vec();
        for member in chosen.members {
            if let Some(place) = place(raw, member) {
                rest[place].fill(0);
            }
        }
        Cow::Owned(rest)
    });
    let path = format!("{}{}", chosen.kind, steps.join("/"));
    (Cow::Owned(path), value)
}

/// Where a member stands. `None`: the row has another form, and then nothing of it is passed over.
fn place(raw: &[u8], member: &[usize]) -> Option<Range<usize>> {
    // Some kinds have a frame around the row, and some do not.
    let start = if raw.starts_with(b"NRT0") {
        Header::SIZE
    } else {
        0
    };
    let mut place = start..raw.len();
    for at in member {
        place = members(raw, place)?.into_iter().nth(*at)?;
    }
    Some(place)
}

/// The members of one struct. Each stands behind its length.
fn members(raw: &[u8], of: Range<usize>) -> Option<Vec<Range<usize>>> {
    let mut found = Vec::new();
    let mut at = of.start;
    while at < of.end {
        let rest = raw.get(at..of.end)?;
        let (length, skip) =
            read_len_from_slice_with_flags(rest, WireLayout::Compact.code()).ok()?;
        let start = at.checked_add(skip)?;
        let end = start.checked_add(length).filter(|end| *end <= of.end)?;
        found.push(start..end);
        at = end;
    }
    Some(found)
}

#[cfg(test)]
#[path = "chosen/tests.rs"]
mod tests;
