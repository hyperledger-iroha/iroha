//! Native, non-executable reservations left by the Taira checkpoint.
//!
//! The old controller and its new account commitment derive different
//! occurrence IDs for the same nonce. Both names are permanently occupied.
//! Generic contract writes and overlay deletions already exclude multisig/*.
use super::*;
use sha2::{Digest, Sha256};

const PREFIX: &str = "multisig/reservation";
const PAIRS: usize = 87;
const DOMAIN: &[u8] = b"iroha:taira:multisig-reservations:v1\0";
// Independent replay commitment over sorted original, mapped and body hashes.
// Knowing this digest cannot authorize a checkpoint or any old proposal.
const INVENTORY: &str = "1c902f6479790bdfaf556de7013676f82d94aa1b2dd78ba1d92a89315ba74bde";

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::multisig::OccurrenceReservationV1")]
struct Reservation {
    original: Hash,
    mapped: Hash,
    instructions: Hash,
}

fn key(id: impl std::fmt::Display) -> StatePath {
    format!("{PREFIX}/{id}")
        .parse()
        .expect("a native occurrence hash is a valid path segment")
}

fn in_namespace(path: &StatePath) -> bool {
    path.as_ref()
        .strip_prefix(PREFIX)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
}

pub(super) fn ensure_unused(
    world: &impl WorldReadOnly,
    id: &MultisigProposalId,
) -> Result<(), ValidationFail> {
    // The existence of even a malformed reservation is enough to refuse.
    if world.smart_contract_state().get(&key(id)).is_some() {
        return Err(invalid_proposal_binding());
    }
    Ok(())
}

/// Encode the replayed Taira occurrence inventory for a checkpoint candidate.
///
/// # Errors
/// Rejects conflicting IDs and any input other than the exact independent replay.
pub fn taira_reservation_rows(
    slots: &BTreeMap<Hash, (Hash, Hash)>,
) -> Result<BTreeMap<StatePath, Vec<u8>>, Attempt<ValidationFail>> {
    if slots.len() != PAIRS {
        return Err(invalid_proposal_binding().into());
    }
    let mut rows = BTreeMap::new();
    for (&original, &(mapped, instructions)) in slots {
        let bytes = norito::encode_canonical(&Reservation {
            original,
            mapped,
            instructions,
        })
        .map_err(|error| {
            multisig_instruction_decode_attempt(error, |e| multisig_state_encode_error(&e))
        })?;
        if rows.insert(key(original), bytes.clone()).is_some()
            || rows.insert(key(mapped), bytes).is_some()
        {
            return Err(invalid_proposal_binding().into());
        }
    }
    verify_taira_reservations(&rows)?;
    Ok(rows)
}

/// Require the complete pinned reservation table in a commissioned target.
///
/// # Errors
/// Rejects missing rows (including total removal), extra rows and byte drift.
pub fn verify_taira_reservations(
    rows: &BTreeMap<StatePath, Vec<u8>>,
) -> Result<(), Attempt<ValidationFail>> {
    verify_inventory(rows.iter().filter(|(k, _)| in_namespace(k)), |k| {
        rows.get(k)
    })
}

// Both callers use canonical StatePath order. A pair must have identical bytes
// at its only two admissible keys. Hash each original exactly once in ID order.
fn verify_inventory<'a>(
    rows: impl Iterator<Item = (&'a StatePath, &'a Vec<u8>)>,
    get: impl Fn(&StatePath) -> Option<&'a Vec<u8>>,
) -> Result<(), Attempt<ValidationFail>> {
    let mut digest = Sha256::new();
    digest.update(DOMAIN);
    let mut count = 0;
    for (path, bytes) in rows {
        count += 1;
        if count > 2 * PAIRS {
            return Err(invalid_proposal_binding().into());
        }
        let row = norito::core::classify_decode_attempt(|| {
            let row = norito::decode_from_bytes::<Reservation>(bytes)?;
            norito::verify_exact_canonical_frame(&row, bytes)?;
            Ok(row)
        })
        .map_err(multisig_decode_attempt)?;
        let original = key(row.original);
        let mapped = key(row.mapped);
        if original == mapped
            || (path != &original && path != &mapped)
            || get(&original) != Some(bytes)
            || get(&mapped) != Some(bytes)
        {
            return Err(invalid_proposal_binding().into());
        }
        if path == &original {
            digest.update(row.original.as_ref());
            digest.update(row.mapped.as_ref());
            digest.update(row.instructions.as_ref());
        }
    }
    if count != 2 * PAIRS || hex::encode(digest.finalize()) != INVENTORY {
        return Err(invalid_proposal_binding().into());
    }
    Ok(())
}

// Match the occurrence in the authoritative key and the embedded identity.
// Current pending and terminal bodies are already bound to their precise keys
// by validate_persisted_proposals. Check the undo bodies independently here.
fn check_lifecycle(
    path: &StatePath,
    bytes: &[u8],
    undo: bool,
    reserved: impl Fn(&MultisigProposalId) -> bool,
) -> Result<(), Attempt<ValidationFail>> {
    let Some((family, suffix)) = path
        .as_ref()
        .strip_prefix("multisig/")
        .and_then(|s| s.split_once('/'))
    else {
        return Ok(());
    };
    macro_rules! decode {
        ($ty:ty) => {
            norito::core::classify_decode_attempt(|| norito::decode_from_bytes::<$ty>(bytes))
                .map_err(multisig_decode_attempt)?
        };
    }
    let embedded = match family {
        MULTISIG_PROPOSAL_STATE if undo => Some(decode!(MultisigProposalState).proposal_id),
        MULTISIG_PROPOSAL_TERMINAL_STATE if undo => {
            let terminal = decode!(MultisigProposalTerminalState);
            if terminal.proposal.proposal_id != terminal.proposal_id {
                return Err(invalid_proposal_binding().into());
            }
            Some(terminal.proposal_id)
        }
        MULTISIG_PROPOSAL_STATE | MULTISIG_PROPOSAL_TERMINAL_STATE => None,
        MULTISIG_PROPOSAL_TERMINAL_EXECUTION_STATE => {
            let terminal = decode!(MultisigProposalTerminalExecutionStateV1).terminal;
            if terminal.proposal.proposal_id != terminal.proposal_id {
                return Err(invalid_proposal_binding().into());
            }
            Some(terminal.proposal_id)
        }
        MULTISIG_APPROVAL_OUTCOME_STATE => Some(decode!(MultisigApprovalOutcomeV1).proposal_id),
        _ => return Ok(()),
    };
    let id = suffix
        .rsplit('/')
        .next()
        .and_then(|s| s.parse::<MultisigProposalId>().ok())
        .ok_or_else(invalid_proposal_binding)?;
    if reserved(&id) || embedded.is_some_and(|actual| actual != id) {
        return Err(invalid_proposal_binding().into());
    }
    Ok(())
}

/// Check both images before exposing restored state. Ordinary snapshots need
/// no reservations. Their installation is compulsory at the migration boundary,
/// after which the authenticated World root binds every key and value.
pub(crate) fn validate_reservation_history(
    world: &mut crate::state::World,
) -> Result<(), Attempt<ValidationFail>> {
    let history = world.smart_contract_state.history();
    let current = history.current();
    let prefix: StatePath = PREFIX.parse().expect("constant reservation namespace");
    let mut rows = current
        .range(prefix..)
        .take_while(|(k, _)| k.as_ref().starts_with(PREFIX))
        .filter(|(k, _)| in_namespace(k))
        .peekable();
    let installed = rows.peek().is_some();
    let reserved = |id: &MultisigProposalId| current.get(&key(id)).is_some();
    for (path, previous) in history.revert_map().iter() {
        // Includes null tombstones, unchanged values and wholesale removals.
        if in_namespace(path) {
            return Err(invalid_proposal_binding().into());
        }
        if installed && let Some(bytes) = previous {
            check_lifecycle(path, bytes, true, reserved)?;
        }
    }
    if installed {
        verify_inventory(rows, |k| current.get(k))?;
        let start: StatePath = "multisig/".parse().expect("constant multisig namespace");
        for (path, bytes) in current.range(start..) {
            if !path.as_ref().starts_with("multisig/") {
                break;
            }
            check_lifecycle(path, bytes, false, reserved)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::World;

    #[test]
    fn commissioned_cut_requires_the_replay_even_for_complete_disjoint_pairs() {
        assert!(verify_taira_reservations(&BTreeMap::new()).is_err());
        let mut synthetic = BTreeMap::new();
        for n in 0..PAIRS {
            synthetic.insert(
                Hash::new([0, n as u8]),
                (Hash::new([1, n as u8]), Hash::new([2])),
            );
        }
        // The cardinalities and internal consistency alone are insufficient.
        assert!(taira_reservation_rows(&synthetic).is_err());
        let first = *synthetic.first_key_value().unwrap().0;
        synthetic.get_mut(&first).unwrap().0 = first;
        assert!(taira_reservation_rows(&synthetic).is_err());
    }

    #[test]
    fn ordinary_restore_allows_absence_but_rejects_partial_tables_and_undo_only_changes() {
        let mut world = World::default();
        assert!(validate_reservation_history(&mut world).is_ok());
        let path = key(Hash::new([10]));
        let bytes = norito::encode_canonical(&Reservation {
            original: Hash::new([10]),
            mapped: Hash::new([11]),
            instructions: Hash::new([12]),
        })
        .unwrap();
        world.smart_contract_state = [(path.clone(), bytes.clone())].into_iter().collect();
        assert!(validate_reservation_history(&mut world).is_err());
        let mut block = world.smart_contract_state.block();
        block.remove(path.clone());
        block.commit();
        assert!(validate_reservation_history(&mut world).is_err());
        // Insert and delete in one block leaves only an absence tombstone.
        let mut block = world.smart_contract_state.block();
        block.insert(path.clone(), bytes);
        block.remove(path.clone());
        block.commit();
        assert_eq!(
            world.smart_contract_state.history().revert_map().get(&path),
            Some(&None)
        );
        assert!(validate_reservation_history(&mut world).is_err());
    }

    #[test]
    fn approval_outcome_cannot_hide_a_reserved_occurrence_at_a_different_key() {
        use iroha_crypto::{Algorithm, HashOf, KeyPair};
        use iroha_data_model::isi::InstructionBox;

        let keypair = KeyPair::from_seed(vec![10; 32], Algorithm::Ed25519);
        let account = AccountId::new(keypair.public_key().clone());
        let id: MultisigProposalId = Hash::new([1]).to_string().parse().unwrap();
        let other: MultisigProposalId = Hash::new([2]).to_string().parse().unwrap();
        let entry = Hash::new([3]);
        let record = MultisigApprovalOutcomeV1::new(
            account.clone(),
            account.clone(),
            id,
            HashOf::new(&Vec::<InstructionBox>::new()),
            MultisigApprovalOutcomeStatusV1::Executed,
            1,
            *entry.as_ref(),
        );
        let bytes = norito::to_bytes(&record).unwrap();
        let path = |occurrence| -> StatePath {
            format!(
                "multisig/approval-outcome/{entry}/{}/{occurrence}",
                HashOf::new(&account)
            )
            .parse()
            .unwrap()
        };
        for undo in [false, true] {
            assert!(check_lifecycle(&path(id), &bytes, undo, |_| false).is_ok());
            assert!(check_lifecycle(&path(id), &bytes, undo, |p| p == &id).is_err());
            assert!(check_lifecycle(&path(other), &bytes, undo, |p| p == &id).is_err());
        }
    }
}
