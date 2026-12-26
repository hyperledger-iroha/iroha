//! Consent and moderation for ledger membership. A signature by the host grants
//! admission, never the participant's consent or knowledge of their opening.
//! The host's native participant metadata is separate from caller-supplied room
//! metadata. Authenticated rooms retain one-use grants, public rooms retain bans.
//! Both sets expire with the call. Neither pins a pending account in State.

use super::*;
use iroha_data_model::kaigi::{KaigiRoomPolicy, authorization::kaigi_account_identity_v1};

const PREFIX: &str = "kaigi_admission_v1_";
// One compact JSON decision including the separator before a subsequent entry.
pub(super) const BAN_JSON_BYTES: usize = PREFIX.len() + 64 + r#","":true"#.len();

fn key(account: &AccountId) -> Result<Name, Error> {
    let id =
        kaigi_account_identity_v1(account).map_err(|err| Error::Conversion(err.to_string()))?;
    format!("{PREFIX}{}", hex::encode(id.as_bytes()))
        .parse()
        .map_err(|_| privacy_error("invalid Kaigi admission key"))
}

pub(super) fn validate(record: &KaigiRecord) -> Result<(), String> {
    if let Some(map) = record.participant_metadata.get(&record.host) {
        if map.iter().len() > KAIGI_MAX_PARTICIPANTS_V1 {
            return Err("too many Kaigi admission entries".into());
        }
        // An eviction swaps a public seat for a ban. Even if earlier banned
        // accounts disappear, the host can still remove every current member.
        if record.status == KaigiStatus::Active
            && record.room_policy == KaigiRoomPolicy::Public
            && record
                .participants
                .len()
                .saturating_add(record.roster_commitments.len())
                > KAIGI_MAX_PARTICIPANTS_V1 - map.iter().len()
        {
            return Err("public Kaigi admission must reserve a ban for every live seat".into());
        }
        for (key, value) in map.iter() {
            let literal: &str = key.as_ref();
            if let Some(digest) = literal.strip_prefix(PREFIX)
                && (digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    // Json::as_ref strips quotes, making a string look like a decision.
                    || value.get() != "true")
            {
                return Err("malformed Kaigi admission decision".into());
            }
        }
    }
    Ok(())
}

fn remove(record: &mut KaigiRecord, name: &Name) -> bool {
    let Some(map) = record.participant_metadata.get_mut(&record.host) else {
        return false;
    };
    let removed = map.remove(name).is_some();
    if map.is_empty() {
        record.participant_metadata.remove(&record.host);
    }
    removed
}

fn insert(record: &mut KaigiRecord, name: Name) -> Result<(), Error> {
    let map = record
        .participant_metadata
        .entry(record.host.clone())
        .or_default();
    if map.iter().len() >= KAIGI_MAX_PARTICIPANTS_V1 {
        return Err(privacy_error("Kaigi admission list full"));
    }
    map.insert(name, Json::new(true));
    Ok(())
}

fn target(
    stx: &StateTransaction<'_, '_>,
    record: &KaigiRecord,
    account: &AccountId,
) -> Result<KaigiParticipationViewV1, Error> {
    ensure_kaigi_active(record)?;
    if resolve_active_kaigi_account(stx, account)?.as_ref() != Some(account) {
        return Err(unauthorized("Kaigi admission requires the current account"));
    }
    let view = kaigi_participation_view_v1(&stx.world, record, account)?;
    if view.is_host {
        return Err(unauthorized("host cannot be a Kaigi participant"));
    }
    Ok(view)
}

fn decision_key(
    world: &impl WorldReadOnly,
    record: &KaigiRecord,
    account: &AccountId,
    view: &KaigiParticipationViewV1,
) -> Result<Name, Error> {
    // A transparent departure removes the roster ID. A successor must still
    // inherit a public ban for as long as the ledger authenticates that lineage.
    // Authenticated invitations without a retained seat are for the exact key.
    if !view.active
        && record.privacy_mode == KaigiPrivacyMode::Transparent
        && record.room_policy == KaigiRoomPolicy::Public
        && let Some(decisions) = record.participant_metadata.get(&record.host)
    {
        let graph = persisted_kaigi_rekey_graph(world, [account.clone()])?;
        for prior in persisted_kaigi_rekey_component(&graph.neighbours, account) {
            let name = key(&prior)?;
            if decisions.contains(&name) {
                return Ok(name);
            }
        }
    }
    key(&view.original_account)
}

/// Whether the host's admission policy currently permits a self-join.
/// Use this with the caller's view from the same authenticated record. The
/// caller still has to check block time, capacity, account status and proofs.
///
/// # Errors
/// Returns an error on malformed rekey history or account encoding.
pub fn kaigi_admission_permits_join_v1(
    world: &impl WorldReadOnly,
    record: &KaigiRecord,
    account: &AccountId,
    view: &KaigiParticipationViewV1,
) -> Result<bool, Error> {
    if view.active || view.is_host || record.status != KaigiStatus::Active {
        return Ok(false);
    }
    let name = decision_key(world, record, account, view)?;
    let listed = record
        .participant_metadata
        .get(&record.host)
        .is_some_and(|map| map.contains(&name));
    Ok(listed == (record.room_policy == KaigiRoomPolicy::Authenticated))
}

pub(super) fn invite(
    stx: &StateTransaction<'_, '_>,
    record: &mut KaigiRecord,
    signer: &AccountId,
    account: &AccountId,
    artifacts: &PrivacyArtifacts<'_>,
) -> Result<AccessGrant, Error> {
    ensure_kaigi_active(record)?;
    if !accounts_share_active_lineage(stx, signer, &record.host)? {
        return Err(unauthorized("only the host may invite other accounts"));
    }
    if artifacts.commitment.is_some()
        || artifacts.nullifier.is_some()
        || artifacts.roster_root.is_some()
        || artifacts.proof.is_some()
    {
        return Err(privacy_error(
            "private Kaigi participation must be signed by the participant",
        ));
    }
    let view = target(stx, record, account)?;
    if view.active {
        return Err(privacy_error("participant already joined"));
    }
    let name = decision_key(&stx.world, record, account, &view)?;
    if record.room_policy == KaigiRoomPolicy::Public {
        if !remove(record, &name) {
            return Err(unauthorized(
                "a public Kaigi needs only participant consent",
            ));
        }
    } else {
        if record
            .participant_metadata
            .get(&record.host)
            .is_some_and(|map| map.contains(&name))
        {
            return Ok(AccessGrant::NoRecordUpdate);
        }
        insert(record, name)?;
    }
    Ok(AccessGrant::AdmissionOnly)
}

pub(super) fn accept(
    stx: &StateTransaction<'_, '_>,
    record: &mut KaigiRecord,
    account: &AccountId,
) -> Result<(), Error> {
    let view = target(stx, record, account)?;
    if view.active {
        return Ok(()); // The membership reducer rejects the duplicate with its typed error.
    }
    let name = decision_key(&stx.world, record, account, &view)?;
    match record.room_policy {
        KaigiRoomPolicy::Authenticated => {
            // The action mutates only the local candidate until every proof and limit passes.
            if !remove(record, &name) {
                return Err(unauthorized(
                    "Kaigi admission requires a fresh host invitation",
                ));
            }
        }
        KaigiRoomPolicy::Public => {
            if record
                .participant_metadata
                .get(&record.host)
                .is_some_and(|map| map.contains(&name))
            {
                return Err(unauthorized("Kaigi host revoked admission"));
            }
        }
    }
    Ok(())
}

/// Only reached for a host signature targeting another account. Revocation
/// advances the private sequence but never fabricates a participant's proof or
/// nullifier. The signed host action remains separately visible in history.
pub(super) fn revoke(
    stx: &mut StateTransaction<'_, '_>,
    record: &mut KaigiRecord,
    account: &AccountId,
    artifacts: &PrivacyArtifacts<'_>,
) -> Result<AccessGrant, Error> {
    privacy::ensure_transparent_payload(artifacts)?;
    ensure_kaigi_active(record)?;
    // A grant never pins its target. Cancel the exact signed grant even if
    // its owner has since unregistered or moved to a different account ID.
    if record.room_policy == KaigiRoomPolicy::Authenticated && remove(record, &key(account)?) {
        return Ok(AccessGrant::AdmissionOnly);
    }
    let view = target(stx, record, account)?;
    let name = decision_key(&stx.world, record, account, &view)?;
    if !view.active {
        if record.room_policy == KaigiRoomPolicy::Authenticated && remove(record, &name) {
            return Ok(AccessGrant::AdmissionOnly);
        }
        return Err(Error::Find(FindError::Account(account.clone())));
    }
    match record.privacy_mode {
        KaigiPrivacyMode::Transparent => {
            if !record.remove_participant(&view.original_account) {
                return Err(Error::Find(FindError::Account(account.clone())));
            }
        }
        KaigiPrivacyMode::ZkRosterV1 => {
            let commitment = view
                .active_commitment
                .ok_or_else(|| privacy_error("missing commitment"))?;
            let sequence = view
                .sequence
                .ok_or_else(|| privacy_error("missing sequence"))?;
            record
                .private_participation
                .commit_leave(&view.original_account, sequence, commitment)
                .map_err(|err| privacy_error(err.to_string()))?;
            if !record.remove_commitment(&KaigiParticipantCommitment { commitment }) {
                return Err(privacy_error("revoked commitment is absent from roster"));
            }
        }
    }
    if record.room_policy == KaigiRoomPolicy::Public {
        insert(record, name)?;
    }
    Ok(AccessGrant::Default)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        assert_smart_contract_error, load_call_record, new_record, sample_commitment,
        with_state_transaction_at, with_state_transaction_for_algorithms,
    };
    use super::*;
    use iroha_data_model::prelude::{Account, Register};
    use iroha_test_samples::ALICE_ID;

    fn seed(stx: &mut StateTransaction<'_, '_>, record: &KaigiRecord, other: &AccountId) {
        Register::domain(Domain::new(record.id.domain_id.clone()))
            .execute(&ALICE_ID, stx)
            .unwrap();
        for account in [&record.host, other] {
            Register::account(Account::new(account.clone()))
                .execute(&ALICE_ID, stx)
                .unwrap();
        }
        store_kaigi_record_for_testing(stx, record).unwrap();
        stx.world.take_external_events();
    }

    fn join(record: &KaigiRecord, account: &AccountId) -> JoinKaigi {
        JoinKaigi {
            call_id: record.id.clone(),
            participant: account.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
    }

    fn leave(record: &KaigiRecord, account: &AccountId) -> LeaveKaigi {
        LeaveKaigi {
            call_id: record.id.clone(),
            participant: account.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
    }

    #[test]
    fn stored_decisions_require_the_boolean_true_in_both_room_policies() {
        let (mut record, host, subject) = new_record(KaigiPrivacyMode::Transparent);
        let name = key(&subject).unwrap();
        for policy in [KaigiRoomPolicy::Authenticated, KaigiRoomPolicy::Public] {
            record.room_policy = policy;
            for (value, accepted) in [
                (Json::new(true), true),
                (Json::new("true"), false),
                (Json::new(false), false),
                (Json::new(1_u8), false),
            ] {
                record
                    .participant_metadata
                    .entry(host.clone())
                    .or_default()
                    .insert(name.clone(), value);
                let stored: KaigiRecord = Json::try_new(&record)
                    .unwrap()
                    .try_into_any_norito()
                    .unwrap();
                assert_eq!(validate(&stored).is_ok(), accepted);
            }
        }
    }

    #[test]
    fn standing_tracks_consent_and_unregistered_grants_can_be_cancelled() {
        let (mut record, host, subject) = new_record(KaigiPrivacyMode::Transparent);
        let (_, _, retired) = super::super::tests::sample_ids();
        insert(&mut record, key(&retired).unwrap()).unwrap();
        with_state_transaction_at(1, |stx| {
            seed(stx, &record, &subject);
            leave(&record, &retired).execute(&host, stx).unwrap();
            assert!(
                load_call_record(stx, &record.id)
                    .participant_metadata
                    .is_empty()
            );
            for expected in [false, true, false] {
                let stored = load_call_record(stx, &record.id);
                let view = kaigi_participation_view_v1(&stx.world, &stored, &subject).unwrap();
                assert_eq!(
                    kaigi_admission_permits_join_v1(&stx.world, &stored, &subject, &view).unwrap(),
                    expected
                );
                if !view.active {
                    let signer = if expected { &subject } else { &host };
                    join(&record, &subject).execute(signer, stx).unwrap();
                }
            }
        });
    }

    #[test]
    fn invitation_needs_consent_is_one_use_and_can_be_cancelled() {
        let (record, host, subject) = new_record(KaigiPrivacyMode::Transparent);
        with_state_transaction_at(1, |stx| {
            seed(stx, &record, &subject);
            let offer = || join(&record, &subject);
            assert!(offer().execute(&subject, stx).is_err());
            offer().execute(&host, stx).unwrap();
            assert!(load_call_record(stx, &record.id).participants.is_empty());
            ensure_kaigi_account_can_unregister(stx, &subject).unwrap();
            assert!(stx.world.take_external_events().is_empty());
            leave(&record, &subject).execute(&host, stx).unwrap();
            assert!(offer().execute(&subject, stx).is_err());
            offer().execute(&host, stx).unwrap();
            offer().execute(&subject, stx).unwrap();
            assert!(load_call_record(stx, &record.id).has_participant(&subject));
            leave(&record, &subject).execute(&subject, stx).unwrap();
            assert!(offer().execute(&subject, stx).is_err());
            let mut malformed = record.clone();
            malformed
                .participant_metadata
                .entry(host.clone())
                .or_default()
                .insert(key(&subject).unwrap(), Json::new(false));
            assert!(validate(&malformed).is_err());
        });
    }

    #[test]
    fn failed_private_proof_does_not_consume_invitation_and_eviction_advances_sequence() {
        let (mut record, host, subject) = new_record(KaigiPrivacyMode::ZkRosterV1);
        with_state_transaction_at(1, |stx| {
            seed(stx, &record, &subject);
            join(&record, &subject).execute(&host, stx).unwrap();
            let invited = load_call_record(stx, &record.id);
            assert!(join(&record, &subject).execute(&subject, stx).is_err());
            assert_eq!(load_call_record(stx, &record.id), invited);
        });
        let commitment = sample_commitment();
        record
            .private_participation
            .commit_join(&subject, 1, commitment.commitment)
            .unwrap();
        record.push_commitment(commitment);
        with_state_transaction_at(1, |stx| {
            seed(stx, &record, &subject);
            let mut forged = leave(&record, &subject);
            forged.commitment = Some(commitment);
            assert!(forged.execute(&host, stx).is_err());
            leave(&record, &subject).execute(&host, stx).unwrap();
            let after = load_call_record(stx, &record.id);
            assert!(after.roster_commitments.is_empty());
            assert_eq!(
                after.private_participation.prepare_join(&subject).unwrap(),
                2
            );
            assert_eq!(after.nullifier_log, record.nullifier_log);
            assert!(join(&record, &subject).execute(&subject, stx).is_err());
        });
    }

    #[test]
    fn public_moderation_requires_host_approval_to_return() {
        let (mut record, host, subject) = new_record(KaigiPrivacyMode::Transparent);
        record.room_policy = KaigiRoomPolicy::Public;
        with_state_transaction_at(1, |stx| {
            seed(stx, &record, &subject);
            join(&record, &subject).execute(&subject, stx).unwrap();
            leave(&record, &subject).execute(&host, stx).unwrap();
            assert!(join(&record, &subject).execute(&subject, stx).is_err());
            join(&record, &subject).execute(&host, stx).unwrap();
            join(&record, &subject).execute(&subject, stx).unwrap();
        });
    }

    #[test]
    fn public_churn_preserves_the_last_eviction_and_lifting_a_ban_reopens_admission() {
        let (mut record, host, first) = new_record(KaigiPrivacyMode::Transparent);
        let (_, _, next) = super::super::tests::sample_ids();
        record.room_policy = KaigiRoomPolicy::Public;
        let map = record.participant_metadata.entry(host.clone()).or_default();
        for index in 0..KAIGI_MAX_PARTICIPANTS_V1 - 1 {
            map.insert(
                format!("{PREFIX}{index:064x}").parse().unwrap(),
                Json::new(true),
            );
        }
        with_state_transaction_at(1, |stx| {
            seed(stx, &record, &first);
            Register::account(Account::new(next.clone()))
                .execute(&ALICE_ID, stx)
                .unwrap();
            join(&record, &first).execute(&first, stx).unwrap();
            for evicted in [false, true] {
                if evicted {
                    leave(&record, &first).execute(&host, stx).unwrap();
                }
                let before = load_call_record(stx, &record.id);
                assert_eq!(before.has_participant(&first), !evicted);
                let denied = join(&record, &next).execute(&next, stx).unwrap_err();
                assert_smart_contract_error(denied, "reserve a ban");
                assert_eq!(load_call_record(stx, &record.id), before);
                // Restored records pass through the same slot check as writes.
                let mut invalid = before;
                invalid.push_participant(next.clone());
                assert!(
                    decode_stored_kaigi_record(
                        &record.id.domain_id,
                        &metadata_key(&record.id).unwrap(),
                        &Json::try_new(invalid).unwrap(),
                    )
                    .is_err()
                );
            }
            join(&record, &first).execute(&host, stx).unwrap();
            join(&record, &next).execute(&next, stx).unwrap();
            leave(&record, &next).execute(&host, stx).unwrap();
            let final_record = load_call_record(stx, &record.id);
            assert!(final_record.participants.is_empty());
            let map = &final_record.participant_metadata[&host];
            assert_eq!(map.iter().len(), KAIGI_MAX_PARTICIPANTS_V1);
            assert!(map.contains(&key(&next).unwrap()));
            assert!(!map.contains(&key(&first).unwrap()));
        });
    }

    #[test]
    fn first_public_ban_fits_the_exact_budget_in_both_roster_modes() {
        use iroha_crypto::Algorithm;
        use iroha_data_model::parameter::{CustomParameter, Parameter};

        let keys = iroha_crypto::KeyPair::try_from_seed(vec![0x4e; 32], Algorithm::MlDsa).unwrap();
        let host = AccountId::new(keys.public_key().clone());
        // The host ID becomes a quoted JSON object key on the first ban.
        let host_bytes = Json::try_new(&host).unwrap().get().len();
        for mode in [KaigiPrivacyMode::Transparent, KaigiPrivacyMode::ZkRosterV1] {
            let (mut record, _, subject) = new_record(mode);
            record.host = host.clone();
            record.room_policy = KaigiRoomPolicy::Public;
            let mut joined = record.clone();
            let released = match mode {
                KaigiPrivacyMode::Transparent => {
                    joined.push_participant(subject.clone());
                    Json::try_new(&subject).unwrap().get().len()
                }
                KaigiPrivacyMode::ZkRosterV1 => {
                    let seat = sample_commitment();
                    joined
                        .private_participation
                        .commit_join(&subject, 1, seat.commitment)
                        .unwrap();
                    joined.push_commitment(seat);
                    0 // The private departure reservation pays toward this first ban.
                }
            };
            let encoded = Json::try_new(&joined).unwrap();
            // A private seat already reserves a departure. It can use that
            // space for a ban instead, even when the host ID is short.
            let departure = if mode == KaigiPrivacyMode::ZkRosterV1 {
                256
            } else {
                0
            };
            let ban = (host_bytes + ":{}".len() + BAN_JSON_BYTES).saturating_sub(released);
            let limit = encoded.as_ref().len() + 256 + departure.max(ban);
            let reason = if ban > departure {
                "every public eviction"
            } else {
                "every live leave"
            };
            with_state_transaction_for_algorithms(
                1,
                vec![Algorithm::Ed25519, Algorithm::MlDsa],
                |stx| {
                    seed(stx, &record, &subject);
                    for cap in [limit - 1, limit] {
                        stx.world
                            .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                                "max_metadata_value_bytes".parse().unwrap(),
                                Json::new(u64::try_from(cap).unwrap()),
                            )))
                            .unwrap();
                        let result = if mode == KaigiPrivacyMode::Transparent {
                            join(&record, &subject).execute(&subject, stx)
                        } else {
                            store_kaigi_record_for_testing(stx, &joined)
                        };
                        if cap < limit {
                            assert_smart_contract_error(result.unwrap_err(), reason);
                            assert_eq!(load_call_record(stx, &record.id), record);
                        } else {
                            result.unwrap();
                        }
                    }
                    leave(&record, &subject).execute(&host, stx).unwrap();
                    let banned = load_call_record(stx, &record.id);
                    assert!(banned.participant_metadata[&host].contains(&key(&subject).unwrap()));
                    assert!(Json::try_new(&banned).unwrap().as_ref().len() + 256 <= limit);
                    join(&record, &subject).execute(&host, stx).unwrap();
                    assert!(
                        load_call_record(stx, &record.id)
                            .participant_metadata
                            .is_empty()
                    );
                },
            );
        }
    }

    #[test]
    fn public_ban_follows_the_registered_successor_until_lifted() {
        let (mut record, host, successor) = new_record(KaigiPrivacyMode::Transparent);
        let (_, _, retired) = super::super::tests::sample_ids();
        record.room_policy = KaigiRoomPolicy::Public;
        insert(&mut record, key(&retired).unwrap()).unwrap();
        with_state_transaction_at(1, |stx| {
            seed(stx, &record, &successor);
            super::super::tests::seed_active_account_id_rekey_lineage(
                stx,
                "kaigi-ban",
                &retired,
                &successor,
            );
            assert!(join(&record, &successor).execute(&successor, stx).is_err());
            join(&record, &successor).execute(&host, stx).unwrap();
            join(&record, &successor).execute(&successor, stx).unwrap();
            assert_eq!(
                load_call_record(stx, &record.id).participants,
                vec![successor.clone()]
            );
        });
    }

    #[test]
    fn exact_expiry_releases_dependencies_without_forging_a_host_action() {
        let (mut record, host, other) = new_record(KaigiPrivacyMode::ZkRosterV1);
        let c = sample_commitment().commitment;
        record
            .private_participation
            .commit_join(&other, 1, c)
            .unwrap();
        record
            .private_participation
            .commit_leave(&other, 1, c)
            .unwrap();
        let end = || EndKaigi {
            call_id: record.id.clone(),
            ended_at_ms: None,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        };
        with_state_transaction_at(record.expires_at_ms() - 1, |stx| {
            seed(stx, &record, &other);
            assert!(end().execute(&other, stx).is_err());
            assert!(end().execute(&host, stx).is_err());
        });
        for now in [record.expires_at_ms(), record.expires_at_ms() + 100] {
            with_state_transaction_at(now, |stx| {
                seed(stx, &record, &other);
                assert!(ensure_kaigi_account_can_unregister(stx, &other).is_err());
                assert!(join(&record, &other).execute(&host, stx).is_err());
                let mut invalid = end();
                invalid.ended_at_ms = Some(now);
                assert!(invalid.execute(&other, stx).is_err());
                end().execute(&other, stx).unwrap();
                let after = load_call_record(stx, &record.id);
                assert_eq!(after.ended_at_ms, Some(record.expires_at_ms()));
                assert_eq!(after.nullifier_log, record.nullifier_log);
                ensure_kaigi_account_can_unregister(stx, &host).unwrap();
                ensure_kaigi_account_can_unregister(stx, &other).unwrap();
                assert!(end().execute(&other, stx).is_err());
            });
        }
    }

    #[test]
    fn reports_check_cumulative_rounding_zero_price_and_lifetime_before_publication() {
        let (mut record, host, other) = new_record(KaigiPrivacyMode::Transparent);
        for rate in [0, 3] {
            record.gas_rate_per_minute = rate;
            with_state_transaction_at(record.created_at_ms + 20_001, |stx| {
                seed(stx, &record, &other);
                let usage = |duration_ms, billed_gas| RecordKaigiUsage {
                    call_id: record.id.clone(),
                    duration_ms,
                    billed_gas,
                    usage_commitment: None,
                    proof: None,
                };
                let unit = u64::from(rate != 0);
                assert!(usage(90, 900).execute(&host, stx).is_err());
                usage(1, unit).execute(&host, stx).unwrap();
                usage(19_999, 0).execute(&host, stx).unwrap();
                usage(1, unit).execute(&host, stx).unwrap();
                let after = load_call_record(stx, &record.id);
                assert_eq!(after.total_billed_gas, 2 * unit);
                // Even a correctly priced extra millisecond is in the future.
                assert!(usage(1, 0).execute(&host, stx).is_err());
                assert!(usage(86_400_000, 0).execute(&host, stx).is_err());
                assert_eq!(load_call_record(stx, &record.id), after);
            });
        }
    }
}
