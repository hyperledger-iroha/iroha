//! Native, non-executable reservations left by the Taira checkpoint.
//!
//! The old controller and its new account commitment derive different
//! occurrence IDs for the same nonce. Both names are permanently occupied.
//! Generic contract writes and overlay deletions already exclude multisig/*.
use super::*;
use sha2::{Digest, Sha256};

const PREFIX: &str = "multisig/reservation";
const DOMAIN: &[u8] = b"iroha:taira:multisig-reservations:v1\0";
// Only the reviewed runtime change of the Taira handover leaves this row. A World
// without it never passed that handover and has no reservation.
const RECEIPT: &str = crate::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;

/// The number of reserved proposals and the digest over them. The four validators
/// sign both values with the choices for the cut.
///
/// `sha256` is SHA-256 over the domain and, in ascending order of the original
/// occurrence, over each original, mapped and instruction hash. Knowing it cannot
/// authorize a checkpoint or any old proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TairaReservationCommitment {
    /// Reserved proposals. The table has two rows for each of them.
    pub count: u32,
    /// Digest over the reserved proposals.
    pub sha256: [u8; 32],
}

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

fn table_refused(reason: impl std::fmt::Display) -> Attempt<ValidationFail> {
    ValidationFail::NotPermitted(format!("multisig reservation table refused: {reason}")).into()
}

/// Encode the occurrences of the State at the cut for a checkpoint candidate. The key is
/// the original occurrence, the value its mapped occurrence and its instruction hash.
///
/// This does not decide which proposals belong into the table. The validators sign its
/// [`TairaReservationCommitment`], and [`verify_restored_reservations`] compares it.
///
/// # Errors
/// Rejects an occurrence that has two uses, under the same or under different proposals.
pub fn taira_reservation_rows(
    slots: &BTreeMap<Hash, (Hash, Hash)>,
) -> Result<BTreeMap<StatePath, Vec<u8>>, Attempt<ValidationFail>> {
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
    Ok(rows)
}

/// Check every pair of the reservation table in `rows` and measure the table. Other keys
/// are ignored. A table without rows has the count zero.
///
/// # Errors
/// Rejects an incomplete pair, a row at a foreign key and bytes that are not canonical.
pub fn measure_taira_reservations(
    rows: &BTreeMap<StatePath, Vec<u8>>,
) -> Result<TairaReservationCommitment, Attempt<ValidationFail>> {
    measure(rows.iter().filter(|(k, _)| in_namespace(k)), |k| {
        rows.get(k)
    })
}

/// Require exactly the signed reservation table in a commissioned target.
///
/// # Errors
/// Rejects missing rows (including total removal), extra rows and byte drift.
pub fn verify_taira_reservations(
    rows: &BTreeMap<StatePath, Vec<u8>>,
    signed: &TairaReservationCommitment,
) -> Result<(), Attempt<ValidationFail>> {
    require_signed(measure_taira_reservations(rows)?, signed)
}

/// Check the reservation table of a restored World against the value that the four
/// validators signed. The caller takes `signed` from their signed choices, never from the
/// State or from an unsigned file.
///
/// A World without the receipt of the Taira runtime change has no reservation, whatever
/// `signed` says. This is every other network.
///
/// # Errors
/// Refuses a reservation without the receipt. With the receipt it refuses an absent signed
/// value, a missing table, a missing or additional row and every changed byte.
pub fn verify_restored_reservations(
    world: &impl WorldReadOnly,
    signed: Option<&TairaReservationCommitment>,
) -> Result<(), Attempt<ValidationFail>> {
    let state = world.smart_contract_state();
    let prefix: StatePath = PREFIX.parse().expect("constant reservation namespace");
    let mut rows = state
        .range(prefix..)
        .take_while(|(k, _)| k.as_ref().starts_with(PREFIX))
        .filter(|(k, _)| in_namespace(k));
    if state.get(RECEIPT).is_none() {
        return match rows.next() {
            None => Ok(()),
            Some((path, _)) => Err(table_refused(format_args!(
                "`{path}` exists, but the State has no receipt of the Taira runtime change"
            ))),
        };
    }
    let signed = signed.ok_or_else(|| {
        table_refused("the State has the receipt of the Taira runtime change, but no signed value is available")
    })?;
    require_signed(measure(rows, |k| state.get(k))?, signed)
}

fn require_signed(
    found: TairaReservationCommitment,
    signed: &TairaReservationCommitment,
) -> Result<(), Attempt<ValidationFail>> {
    // The original network has finished proposals. Nobody can sign them away.
    if signed.count == 0 || found != *signed {
        return Err(table_refused(format_args!(
            "the State reserves {} proposals with digest {}, the validators signed {} with digest {}",
            found.count,
            hex::encode(found.sha256),
            signed.count,
            hex::encode(signed.sha256),
        )));
    }
    Ok(())
}

// All callers use canonical StatePath order. A pair must have identical bytes
// at its only two admissible keys. Hash each original exactly once in ID order.
fn measure<'a>(
    rows: impl Iterator<Item = (&'a StatePath, &'a Vec<u8>)>,
    get: impl Fn(&StatePath) -> Option<&'a Vec<u8>>,
) -> Result<TairaReservationCommitment, Attempt<ValidationFail>> {
    let mut digest = Sha256::new();
    digest.update(DOMAIN);
    let mut count = 0_u32;
    for (path, bytes) in rows {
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
        // The mapped row of the same pair exists with the same bytes, so every pair counts once.
        if path == &original {
            count = count.checked_add(1).ok_or_else(invalid_proposal_binding)?;
            digest.update(row.original.as_ref());
            digest.update(row.mapped.as_ref());
            digest.update(row.instructions.as_ref());
        }
    }
    Ok(TairaReservationCommitment {
        count,
        sha256: digest.finalize().into(),
    })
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

/// Check both images before exposing restored state: complete pairs, no change of a
/// reservation in the undo image, and no proposal under a reserved occurrence. Ordinary
/// snapshots have no reservations. Which reservations a migrated World must have is
/// [`verify_restored_reservations`], because a World alone does not know the signed value.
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
        measure(rows, |k| current.get(k))?;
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

    // The 87 proposals of the captured States at 22,483 and 22,508: 85 finalized, one canceled
    // and one expired while open. One line for each: original, mapped and instruction hash.
    const KNOWN: &str = include_str!("reservations/known_87.txt");
    const KNOWN_DIGEST: &str = "1c902f6479790bdfaf556de7013676f82d94aa1b2dd78ba1d92a89315ba74bde";

    type Rows = BTreeMap<StatePath, Vec<u8>>;

    fn known() -> TairaReservationCommitment {
        TairaReservationCommitment {
            count: 87,
            sha256: hex::decode(KNOWN_DIGEST).unwrap().try_into().unwrap(),
        }
    }

    fn known_slots() -> BTreeMap<Hash, (Hash, Hash)> {
        KNOWN
            .lines()
            .map(|line| {
                let mut hashes = line.split(' ').map(|text| text.parse::<Hash>().unwrap());
                let [original, mapped, instructions] =
                    std::array::from_fn(|_| hashes.next().unwrap());
                assert!(hashes.next().is_none());
                (original, (mapped, instructions))
            })
            .collect()
    }

    fn install(world: &mut World, rows: &Rows, receipt: bool) {
        let mut rows = rows.clone();
        if receipt {
            rows.insert(RECEIPT.parse().unwrap(), vec![1]);
        }
        world.smart_contract_state = rows.into_iter().collect();
    }

    fn world(rows: &Rows, receipt: bool) -> World {
        let mut world = World::default();
        install(&mut world, rows, receipt);
        world
    }

    #[test]
    fn the_known_proposals_keep_their_table_and_digest() {
        let slots = known_slots();
        assert_eq!(slots.len(), 87);
        let rows = taira_reservation_rows(&slots).unwrap();
        assert_eq!(rows.len(), 174);
        assert_eq!(measure_taira_reservations(&rows).unwrap(), known());
        verify_taira_reservations(&rows, &known()).unwrap();
        for (original, (mapped, _)) in &slots {
            assert_eq!(rows[&key(original)], rows[&key(mapped)]);
        }
    }

    // The expected bytes and digest were computed outside this workspace.
    #[test]
    fn one_reservation_has_the_published_bytes_and_digest() {
        let [original, mapped, instructions] =
            [1, 3, 5].map(|n| Hash::from_marked_bytes([n; 32]).unwrap());
        let rows =
            taira_reservation_rows(&BTreeMap::from([(original, (mapped, instructions))])).unwrap();
        let expected = format!(
            "4e52543000003e4d7945161f75c334a9470d74da6df1006300000000000000a347ca7504f35ad602\
             20{}20{}20{}",
            "01".repeat(32),
            "03".repeat(32),
            "05".repeat(32)
        );
        assert_eq!(
            rows.iter()
                .map(|(path, bytes)| (path.to_string(), hex::encode(bytes)))
                .collect::<Vec<_>>(),
            ["01", "03"].map(|id| (
                format!("multisig/reservation/{}", id.repeat(32)),
                expected.clone()
            ))
        );
        let measured = measure_taira_reservations(&rows).unwrap();
        assert_eq!(measured.count, 1);
        assert_eq!(
            hex::encode(measured.sha256),
            "f9b22c2d69c7a6d11e75c88d207879d7c3145206f5379a6befb5ba847cc176b3"
        );
        assert_eq!(
            measure_taira_reservations(&Rows::new()).unwrap().count,
            0,
            "no table"
        );
    }

    #[test]
    fn commissioned_cut_requires_the_replay_even_for_complete_disjoint_pairs() {
        assert!(verify_taira_reservations(&BTreeMap::new(), &known()).is_err());
        let mut synthetic = BTreeMap::new();
        for n in 0..87_u8 {
            synthetic.insert(Hash::new([0, n]), (Hash::new([1, n]), Hash::new([2])));
        }
        // The cardinalities and internal consistency alone are insufficient.
        let rows = taira_reservation_rows(&synthetic).unwrap();
        let measured = measure_taira_reservations(&rows).unwrap();
        assert_eq!(measured.count, known().count);
        assert!(verify_taira_reservations(&rows, &known()).is_err());
        // The digest alone or the count alone is insufficient too.
        for signed in [
            TairaReservationCommitment {
                count: 86,
                ..measured
            },
            TairaReservationCommitment {
                sha256: known().sha256,
                ..measured
            },
        ] {
            assert!(verify_taira_reservations(&rows, &signed).is_err());
        }
        verify_taira_reservations(&rows, &measured).unwrap();
        let first = *synthetic.first_key_value().unwrap().0;
        let other = *synthetic.last_key_value().unwrap().0;
        for conflicting in [first, other, synthetic[&other].0] {
            let mut slots = synthetic.clone();
            slots.get_mut(&first).unwrap().0 = conflicting;
            assert!(taira_reservation_rows(&slots).is_err());
        }
    }

    #[test]
    fn a_restored_table_must_equal_the_signed_value_in_every_byte() {
        let mut slots = known_slots();
        let rows = taira_reservation_rows(&slots).unwrap();
        let mut restored = World::default();
        let mut accepts = |rows: &Rows, signed: Option<&TairaReservationCommitment>| {
            install(&mut restored, rows, true);
            verify_restored_reservations(&restored.view(), signed).is_ok()
        };
        assert!(accepts(&rows, Some(&known())));
        assert!(!accepts(&rows, None), "no signed value");
        assert!(!accepts(&Rows::new(), Some(&known())), "missing table");
        let empty = measure_taira_reservations(&Rows::new()).unwrap();
        assert!(!accepts(&Rows::new(), Some(&empty)), "signed empty table");
        let original = *slots.first_key_value().unwrap().0;
        let pair = [key(original), key(slots[&original].0)];
        for path in &pair {
            let mut missing = rows.clone();
            missing.remove(path);
            assert!(!accepts(&missing, Some(&known())), "missing {path}");
        }
        // Each single byte of one row, and the same byte in both rows of its pair.
        for position in 0..rows[&pair[0]].len() {
            for changed in [&pair[..1], &pair[1..], &pair[..]] {
                let mut other = rows.clone();
                for path in changed {
                    // This bit is not the marker of a hash.
                    other.get_mut(path).unwrap()[position] ^= 2;
                }
                assert!(!accepts(&other, Some(&known())), "byte {position}");
            }
        }
        // A canonical pair with another instruction hash is complete, but it is not signed.
        let mut other = slots.clone();
        other.get_mut(&original).unwrap().1 = Hash::new([4]);
        let other = taira_reservation_rows(&other).unwrap();
        assert!(!accepts(&other, Some(&known())), "other instructions");
        let mut extra = rows.clone();
        extra.insert(key("extra"), rows[&pair[0]].clone());
        assert!(!accepts(&extra, Some(&known())), "extra row");
        // A proposal that finishes before the cut adds a pair, and the signed value names it.
        slots.insert(Hash::new([1]), (Hash::new([2]), Hash::new([3])));
        let more = taira_reservation_rows(&slots).unwrap();
        assert!(!accepts(&more, Some(&known())), "extra pair");
        let signed = measure_taira_reservations(&more).unwrap();
        assert_eq!(signed.count, 88);
        assert!(!accepts(&rows, Some(&signed)), "missing pair");
        assert!(accepts(&more, Some(&signed)));
    }

    #[test]
    fn a_network_without_the_receipt_has_no_reservations_and_needs_no_signed_value() {
        let foreign: Rows = [
            ("multisig/account/row", vec![1]),
            ("multisig/reservations/row", vec![2]),
            ("zzz", vec![3]),
        ]
        .map(|(path, bytes)| (path.parse().unwrap(), bytes))
        .into();
        for signed in [None, Some(&known())] {
            for rows in [&Rows::new(), &foreign] {
                verify_restored_reservations(&world(rows, false).view(), signed).unwrap();
            }
            let table = taira_reservation_rows(&known_slots()).unwrap();
            for rows in [table, [(PREFIX.parse().unwrap(), vec![1])].into()] {
                let refusal = verify_restored_reservations(&world(&rows, false).view(), signed);
                assert!(
                    matches!(
                        &refusal,
                        Err(Attempt::Rejected(ValidationFail::NotPermitted(text)))
                            if text.contains("no receipt")
                    ),
                    "{refusal:?}"
                );
            }
        }
    }

    /// The complete restore, not only the check itself.
    #[test]
    fn a_state_restore_refuses_a_table_that_no_receipt_explains() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, deserialize},
        };
        let state_with = |rows: &Rows| {
            State::new_for_testing(
                world(rows, false),
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            )
        };
        let restore = |state: &State| {
            deserialize::KuraSeed {
                execution_budget: state.ivm_execution_budget(),
                lane_manifests: state.lane_manifests.read().clone(),
                kura: Kura::blank_kura_for_testing(),
                query_handle: LiveQueryStore::start_test(),
                #[cfg(feature = "telemetry")]
                telemetry: crate::telemetry::StateTelemetry::default(),
            }
            .into_state_from_json(norito::json::to_value(state).unwrap())
            .map(drop)
        };
        restore(&state_with(&Rows::new())).unwrap();
        let table = taira_reservation_rows(&known_slots()).unwrap();
        let refusal = restore(&state_with(&table)).unwrap_err().to_string();
        assert!(refusal.contains("no receipt"), "{refusal}");
    }

    #[test]
    fn restore_accepts_any_complete_table_and_refuses_a_proposal_under_a_reserved_name() {
        let [original, mapped, instructions] = [1, 2, 3].map(|n| Hash::new([n]));
        let rows =
            taira_reservation_rows(&BTreeMap::from([(original, (mapped, instructions))])).unwrap();
        validate_reservation_history(&mut world(&rows, true)).unwrap();
        for (id, refused) in [(original, true), (mapped, true), (Hash::new([4]), false)] {
            let mut rows = rows.clone();
            rows.insert(
                format!("multisig/proposal/{}/{id}", Hash::new([9]))
                    .parse()
                    .unwrap(),
                vec![1],
            );
            assert_eq!(
                validate_reservation_history(&mut world(&rows, true)).is_err(),
                refused
            );
        }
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
