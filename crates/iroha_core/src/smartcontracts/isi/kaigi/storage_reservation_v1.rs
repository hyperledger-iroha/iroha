//! Bound retained state while reserving every live departure and host end.
//!
//! Each terminal action can append one scalar nullifier, increase a sequence,
//! and set the end timestamp/status. Its maximum JSON growth is below 256 bytes.
//! Each private seat carries one such reservation in addition to the host's.
//! Public rooms also retain space for every eviction to leave a ban. Usage,
//! metadata and relay updates must preserve the same reservations.

use super::{Error, KaigiRecord, KaigiStatus, admission::BAN_JSON_BYTES, privacy_error};
use crate::execution_attempt::canonical_decode_attempt_error;
use crate::state::StateTransaction;
use iroha_data_model::{
    kaigi::{KAIGI_RECORD_MAX_JSON_BYTES_V1, KaigiRoomPolicy},
    parameter::CustomParameterId,
    prelude::Json,
};

const ACTION_RESERVATION_BYTES: usize = 256;

fn required_bytes(record_bytes: usize, live: usize, active: bool) -> Result<usize, Error> {
    let reserved = if active {
        live.checked_add(1)
            .and_then(|actions| actions.checked_mul(ACTION_RESERVATION_BYTES))
            .ok_or_else(|| privacy_error("Kaigi terminal-action reservation overflow"))?
    } else {
        0
    };
    record_bytes
        .checked_add(reserved)
        .ok_or_else(|| privacy_error("Kaigi retained-state reservation overflow"))
}

// Measure only when the cheap upper bound cannot prove that all evictions fit.
// Read the encoded account literals without a second I105 conversion.
fn eviction_growth(record: &KaigiRecord, value: &Json) -> Result<usize, norito::json::Error> {
    let mut host_bytes = None;
    let mut seats = 0;
    let mut smallest = usize::MAX;
    let mut uncovered = 0_usize;
    let mut parser = norito::json::Parser::new(value.as_ref());
    parser.visit_object_fields(&mut |field, name| {
        match name.as_str() {
            "host" => host_bytes = Some(field.raw_value_slice()?.len()),
            "participants" => {
                field.expect(b'[')?;
                while !field.try_consume_char(b']')? {
                    if seats > 0 {
                        field.expect(b',')?;
                    }
                    let bytes = field.raw_value_slice()?.len();
                    seats += 1;
                    smallest = smallest.min(bytes);
                    // Every transparent eviction frees at least its quoted ID.
                    // Credit each separately, since large IDs may remain seated.
                    uncovered += BAN_JSON_BYTES.saturating_sub(bytes);
                }
            }
            _ => field.skip_value_lexical()?,
        }
        Ok(())
    })?;
    if seats != record.participants.len() {
        return Err(norito::json::Error::missing_field("participants"));
    }
    // The first ban can also add the host's quoted key and an inner map.
    // Its unused leading comma covers a possible outer map separator.
    let owner = if record.participant_metadata.contains_key(&record.host) {
        0
    } else {
        host_bytes.ok_or_else(|| norito::json::Error::missing_field("host"))? + ":{}".len()
    };
    // A private eviction frees the existing departure reservation instead
    // of writing a nullifier. Removing its commitment covers sequence growth.
    let first_credit = if seats == 0 {
        ACTION_RESERVATION_BYTES
    } else {
        smallest
    };
    Ok(uncovered + owner.saturating_sub(first_credit.saturating_sub(BAN_JSON_BYTES)))
}

pub(super) fn enforce(
    state: &StateTransaction<'_, '_>,
    record: &KaigiRecord,
    value: &Json,
) -> Result<(), Error> {
    let required = required_bytes(
        value.as_ref().len(),
        record.roster_commitments.len(),
        record.status == KaigiStatus::Active,
    )?;
    let params = state.world.parameters.get();
    let configured = params
        .custom()
        .get(&CustomParameterId(
            "max_metadata_value_bytes"
                .parse()
                .expect("static parameter name"),
        ))
        .and_then(|parameter| parameter.payload().try_into_any_norito::<u64>().ok())
        .map_or(crate::smartcontracts::limits::DEFAULT_JSON_LIMIT, |value| {
            usize::try_from(value).unwrap_or(usize::MAX)
        });
    let limit = KAIGI_RECORD_MAX_JSON_BYTES_V1.min(configured);
    if required > limit {
        return Err(privacy_error(
            "Kaigi call record is full: it must keep room for every live leave and the host end",
        ));
    }
    if record.status == KaigiStatus::Active
        && record.room_policy == KaigiRoomPolicy::Public
        && !(record.participants.is_empty() && record.roster_commitments.is_empty())
    {
        // The host's literal is already present once in the record. Assume
        // its entire size and no reclaimed transparent IDs for the fast path.
        let owner_bound = if record.participant_metadata.contains_key(&record.host) {
            0
        } else {
            value.as_ref().len() + ":{}".len()
        };
        let spare = limit - required;
        if spare < owner_bound + record.participants.len() * BAN_JSON_BYTES {
            let growth = norito::core::classify_decode_attempt(|| {
                eviction_growth(record, value).map_err(norito::json::Error::into_core_error)
            })
            .map_err(|error| {
                canonical_decode_attempt_error(error, |error| Error::Conversion(error.to_string()))
            })
            .map_err(|error| state.world.attempt_error_to_instruction_error(error))?;
            if growth > spare {
                return Err(privacy_error(
                    "Kaigi call record is full: it must keep room for every public eviction",
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        new_record, sample_commitment, sample_nullifier, with_state_transaction,
    };
    use super::*;
    use iroha_data_model::kaigi::{KaigiPrivacyMode, scalar::KaigiAuthorizationScalarV1};

    #[test]
    fn reservations_are_checked_exactly_and_release_only_at_departure_or_end() {
        assert_eq!(required_bytes(100, 0, true).unwrap(), 356);
        assert_eq!(required_bytes(100, 1, true).unwrap(), 612);
        assert_eq!(required_bytes(100, usize::MAX, false).unwrap(), 100);
        assert!(required_bytes(usize::MAX - 255, 0, true).is_err());
        assert!(required_bytes(0, usize::MAX, true).is_err());
    }

    #[test]
    fn transparent_seats_only_pay_for_their_own_eviction() {
        use iroha_data_model::account::AccountId;

        let (mut record, host, second) = new_record(KaigiPrivacyMode::Transparent);
        record.room_policy = KaigiRoomPolicy::Public;
        // User metadata must not be confused with the typed top-level fields.
        record
            .metadata
            .insert("host".parse().unwrap(), Json::new("other"));
        record
            .metadata
            .insert("participants".parse().unwrap(), Json::new(false));
        let pair =
            iroha_crypto::KeyPair::try_from_seed(vec![0x31; 32], iroha_crypto::Algorithm::MlDsa)
                .unwrap();
        let first = AccountId::new(pair.public_key().clone());
        let owner = Json::try_new(&host).unwrap().as_ref().len() + ":{}".len();
        let a = Json::try_new(&first).unwrap().as_ref().len();
        let b = Json::try_new(&second).unwrap().as_ref().len();
        record.push_participant(first);
        let growth = |record: &KaigiRecord| {
            eviction_growth(record, &Json::try_new(record).unwrap()).unwrap()
        };
        assert_eq!(growth(&record), (owner + BAN_JSON_BYTES).saturating_sub(a));
        // Check every nonempty subset. Capacity must survive either order,
        // including a single eviction while the other ID remains in the room.
        let worst_case = |map_cost: usize| {
            (map_cost + BAN_JSON_BYTES)
                .saturating_sub(a)
                .max((map_cost + BAN_JSON_BYTES).saturating_sub(b))
                .max((map_cost + 2 * BAN_JSON_BYTES).saturating_sub(a + b))
        };
        record.push_participant(second);
        assert_eq!(growth(&record), worst_case(owner));
        record
            .participant_metadata
            .entry(host)
            .or_default()
            .insert("extra".parse().unwrap(), Json::new(true));
        assert_eq!(growth(&record), worst_case(0));
    }

    #[test]
    fn largest_terminal_action_json_growth_fits_its_reservation() {
        let (mut record, _, participant) = new_record(KaigiPrivacyMode::ZkRosterV1);
        let mut commitment = sample_commitment();
        commitment.commitment = KaigiAuthorizationScalarV1::default();
        record
            .private_participation
            .commit_join(&participant, 1, commitment.commitment)
            .unwrap();
        record.push_commitment(commitment);
        let before = Json::try_new(record.clone()).unwrap().as_ref().len();
        record
            .private_participation
            .commit_leave(&participant, 1, commitment.commitment)
            .unwrap();
        assert!(record.remove_commitment(&commitment));
        let mut nullifier = sample_nullifier(1);
        // Largest decimal JSON byte representation in every unrestricted limb.
        let mut bytes = [255; 32];
        bytes[31] = 63;
        nullifier.digest = KaigiAuthorizationScalarV1::from_le_bytes(bytes).unwrap();
        record.push_nullifier(nullifier);
        let after_leave = Json::try_new(record.clone()).unwrap().as_ref().len();
        assert!(after_leave <= before + ACTION_RESERVATION_BYTES);
        record.status = KaigiStatus::Ended;
        record.ended_at_ms = Some(u64::MAX);
        record.push_nullifier(nullifier);
        let after_end = Json::try_new(record).unwrap().as_ref().len();
        assert!(after_end <= after_leave + ACTION_RESERVATION_BYTES);
    }

    /// Price each appended item independently, then check the first over-budget
    /// roster against the encoded record. The ID literal can vary in UTF-8 bytes.
    #[test]
    fn json_ceiling_sets_the_reachable_private_roster() {
        use iroha_crypto::Algorithm;

        for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa] {
            let (mut record, _, _) = new_record(KaigiPrivacyMode::ZkRosterV1);
            // new_record already includes the host's create nullifier.
            let mut budget = Json::try_new(&record).unwrap().as_ref().len() + 256;
            for joined in 1_u64.. {
                let mut seed = vec![0; 32];
                seed[..8].copy_from_slice(&joined.to_le_bytes());
                let key_pair = iroha_crypto::KeyPair::try_from_seed(seed, algorithm).unwrap();
                let account =
                    iroha_data_model::prelude::AccountId::new(key_pair.public_key().clone());
                let mut bytes = [0xFF; 32];
                bytes[..8].copy_from_slice(&joined.to_le_bytes());
                bytes[31] = 63;
                let commitment = KaigiAuthorizationScalarV1::from_le_bytes(bytes).unwrap();
                record
                    .private_participation
                    .commit_join(&account, 1, commitment)
                    .unwrap();
                let mut entry = sample_commitment();
                entry.commitment = commitment;
                record.push_commitment(entry);
                let mut nullifier = sample_nullifier(0);
                nullifier.digest = commitment;
                record.push_nullifier(nullifier);
                let subjects = record.private_participation.entries();
                let index = subjects
                    .binary_search_by(|item| item.original_account().cmp(&account))
                    .unwrap();
                // Only the nullifier log was nonempty before the first join.
                let separators = if joined == 1 { 1 } else { 3 };
                let previous = budget;
                budget += Json::try_new(&subjects[index]).unwrap().as_ref().len()
                    + Json::try_new(&entry).unwrap().as_ref().len()
                    + Json::try_new(&nullifier).unwrap().as_ref().len()
                    + separators
                    + 256;
                if budget > KAIGI_RECORD_MAX_JSON_BYTES_V1 {
                    let bytes = Json::try_new(&record).unwrap().as_ref().len();
                    let live = record.roster_commitments.len();
                    assert!(previous <= KAIGI_RECORD_MAX_JSON_BYTES_V1);
                    assert_eq!(required_bytes(bytes, live, true).unwrap(), budget);
                    assert!(live < iroha_data_model::kaigi::KAIGI_MAX_PARTICIPANTS_V1);
                    break;
                }
            }
        }
    }

    #[test]
    fn stored_value_must_leave_room_under_the_protocol_limit() {
        with_state_transaction(|state| {
            for mode in [KaigiPrivacyMode::Transparent, KaigiPrivacyMode::ZkRosterV1] {
                let (record, _, _) = new_record(mode);
                let at_limit =
                    Json::try_new("x".repeat(KAIGI_RECORD_MAX_JSON_BYTES_V1 - 2)).unwrap();
                assert!(enforce(state, &record, &at_limit).is_err());
                let at_reserved_limit = Json::try_new(
                    "x".repeat(KAIGI_RECORD_MAX_JSON_BYTES_V1 - ACTION_RESERVATION_BYTES - 2),
                )
                .unwrap();
                assert!(enforce(state, &record, &at_reserved_limit).is_ok());
            }
        });
    }
}
