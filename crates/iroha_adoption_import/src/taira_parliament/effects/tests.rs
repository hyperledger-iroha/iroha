//! Original public proposal fields from the accepted H17892 and H21448 inputs.
//! Expected row digests were measured separately in the authenticated H22411
//! SCCP batch. No participants, ballot rows or World snapshots are fixtures.
use super::*;
use iroha_data_model::sccp::light_client::{SccpLcHeadV1, SccpLcPointV1};

const REGISTRATION: &[u8] = include_bytes!("proposal-18071.bin");
const ACTIVATION: &[u8] = include_bytes!("proposal-21669.bin");

#[test]
fn projects_each_accepted_action_and_only_the_predecessor_escrow() -> Check<()> {
    let mut projected = project(REGISTRATION, ACTIVATION)?;
    let summary = projected.receipt;
    assert_eq!((summary.decisions, summary.actions), (2, 5));
    assert_eq!(
        (summary.registered_at, summary.activated_at),
        (18_071, 21_669)
    );
    assert_eq!(summary.bootstrap_seqno, 103_522_129);
    assert!(summary.bootstrap_time_ms > 0 && summary.bootstrap_time_ms <= ACTIVATE_MS);
    assert_eq!(projected.counters, [2, 2]);
    assert_eq!(summary.subject_counters, 2);
    assert_eq!(
        (summary.profiles, summary.profile_activation_height),
        (2, 18_072)
    );
    for (profile, expected) in projected.profiles.iter().zip([
        "3b8cafc81969816aa712431d87bcd0cf91ca93a0ae39dc423dd4667009aaabdc",
        "fc4a3a66095cd3a66446a3a0e08a1d7149fe02af0242a8160461540f0fac7217",
    ]) {
        assert_eq!(
            hex::encode(Sha256::digest(encode_adaptive(profile))),
            expected
        );
    }
    assert_eq!(
        hex::encode(Sha256::digest(encode_adaptive(&projected.route.escrow))),
        "6f1cea13fd0ebff2e7a8c1c7a5a7bc987b0ed051b88faca48932b036f25ef1f1"
    );
    let revision = projected
        .route
        .revisions
        .get_mut(&1)
        .ok_or("route revision")?;
    assert_eq!(revision.activation, SccpRouteActivationV1::Bidirectional);
    assert_eq!(revision.next_outbound_nonce, 0);
    assert_eq!(revision.liability, 0);
    assert_eq!(encode_adaptive(&revision.destination_word).len(), 64);
    assert_eq!(
        hex::encode(Sha256::digest(encode_adaptive(&(TON, revision.revision)))),
        "9ee8513b8f382b6ba13de45afa971f60edeeaccc423cec93c0fcdf4fc5e62f70"
    );
    revision.next_outbound_nonce = 1;
    assert_eq!(
        hex::encode(Sha256::digest(encode_adaptive(&projected.route))),
        "b407daf94511ede6ffb7ec0d2390a73bd30ab71846052de5f8643adb578d29f1"
    );
    Ok(())
}

#[test]
fn bootstrap_binds_both_the_enacted_profile_and_the_certified_time() -> Check<()> {
    use SccpGovernanceActionV1::{ActivateLightClientProfile, InitializeLightClient};
    let (one, _) = FIRST.decode(REGISTRATION)?;
    let (two, _) = SECOND.decode(ACTIVATION)?;
    let [
        ActivateLightClientProfile(v1),
        ActivateLightClientProfile(v2),
        _,
    ] = one.actions.as_slice()
    else {
        return Err("registration order");
    };
    let [InitializeLightClient(init), _] = two.actions.as_slice() else {
        return Err("initialization order");
    };
    let [stale, recorded] = [v1, v2].map(|action| SccpLcProfileRefV1 {
        version: action.version,
        profile_hash: action.profile_hash,
    });
    assert_eq!(bootstrap(init, recorded)?.0, 103_522_129);
    // V1 is compiled and authentic, but its signing set already expired at H21669.
    assert_eq!(
        bootstrap(init, stale),
        Err("historical TON bootstrap verification failed")
    );
    let mut changed = recorded;
    changed.profile_hash[0] ^= 1;
    assert_eq!(
        bootstrap(init, changed),
        Err("historical TON profile unavailable or mismatched")
    );
    assert_eq!(
        bootstrap(
            init,
            SccpLcProfileRefV1 {
                version: 1,
                ..recorded
            }
        ),
        Err("historical TON profile unavailable or mismatched")
    );
    Ok(())
}

#[test]
fn no_substitute_proposal_or_bootstrap_can_enter() -> Check<()> {
    assert!(project(ACTIVATION, REGISTRATION).is_err());
    assert!(project(&REGISTRATION[1..], ACTIVATION).is_err());
    let (one, _) = FIRST.decode(REGISTRATION)?;
    assert!(matches!(
        one.validate_static(&one.network_id),
        Err(
            SccpGovernanceStaticError::GenesisLightClientProfileVersion {
                action: 0,
                version: 1
            }
        )
    ));
    let SccpGovernanceActionV1::ActivateLightClientProfile(v2) = &one.actions[1] else {
        return Err("profile order");
    };
    let recorded = SccpLcProfileRefV1 {
        version: v2.version,
        profile_hash: v2.profile_hash,
    };
    let mut changed = REGISTRATION.to_vec();
    changed[119] ^= 1;
    assert!(project(&changed, ACTIVATION).is_err());
    let (mut two, _) = SECOND.decode(ACTIVATION)?;
    assert!(two.validate_static(&one.network_id).is_ok());
    let SccpGovernanceActionV1::InitializeLightClient(init) = &mut two.actions[0] else {
        return Err("initialization order");
    };
    init.bootstrap.bytes[0] ^= 1;
    assert!(bootstrap(init, recorded).is_err());
    init.bootstrap.bytes[0] ^= 1;
    init.expected = SccpLcInitExpectationV1::Unusable;
    assert!(bootstrap(init, recorded).is_err());
    Ok(())
}

#[test]
fn advances_once_per_subject_and_rejects_stale_or_reordered_heads_atomically() -> Check<()> {
    let (one, _) = FIRST.decode(REGISTRATION)?;
    let (mut two, _) = SECOND.decode(ACTIVATION)?;
    let mut heads = [0; 2];
    assert!(advance(&mut heads, &two).is_err());
    advance(&mut heads, &one)?;
    assert_eq!(heads, [1; 2]);
    assert!(advance(&mut heads, &one).is_err());
    two.base_revisions.swap(0, 1);
    assert!(advance(&mut heads, &two).is_err());
    two.base_revisions.swap(0, 1);
    two.base_revisions[1].revision = 0;
    assert!(advance(&mut heads, &two).is_err());
    assert_eq!(heads, [1; 2]);
    Ok(())
}

#[test]
fn exact_positions_values_and_the_only_permitted_later_nonce() -> Check<()> {
    let mut view = project(REGISTRATION, ACTIVATION)?;
    let mut rows = BTreeMap::new();
    for subject in SUBJECTS {
        rows.insert(
            position("world.sccp_governance_revisions", encode_adaptive(&subject)),
            encode_adaptive(&2_u64),
        );
    }
    for (version, profile) in [1_u32, 2].into_iter().zip(&view.profiles) {
        rows.insert(
            position(
                "world.sccp_light_client_profiles",
                encode_adaptive(&(TON, version)),
            ),
            encode_adaptive(profile),
        );
    }
    // A local shape fixture. Witness and actual retained-head authentication
    // belong to the parent's independently pinned, full evidence test.
    let head = SccpLcHeadV1 {
        latest_set_id: u64::from(view.receipt.bootstrap_seqno),
        latest_finalized: SccpLcPointV1 {
            source_height: u64::from(view.receipt.bootstrap_seqno),
            block_hash: [42; 32],
            source_time_ms: view.receipt.bootstrap_time_ms,
        },
        last_progress_taira_ms: ACTIVATE_MS,
    };
    let client = SccpLightClientV1 {
        params: view.params,
        head,
        frozen: None,
        state_hash: state_hash(&view.params, &head, None),
    };
    rows.insert(
        position("world.sccp_light_clients", encode_adaptive(&TON)),
        encode_adaptive(&client),
    );
    let revision = view.route.revisions.get_mut(&1).ok_or("missing revision")?;
    let destination = position(
        "world.sccp_destination_words",
        encode_adaptive(&revision.destination_word),
    );
    rows.insert(destination.clone(), encode_adaptive(&(TON, 1_u32)));
    revision.next_outbound_nonce = 1;
    let route = position("world.sccp_routes", encode_adaptive(&TON));
    rows.insert(route.clone(), encode_adaptive(&view.route));
    let compare = |input: &BTreeMap<StateKeyV1, Vec<u8>>| {
        project(REGISTRATION, ACTIVATION)?.compare(
            input
                .iter()
                .map(|(k, v)| (k.clone(), v.as_slice()))
                .collect(),
        )
    };
    assert_eq!(compare(&rows)?.later_outbound_nonce, 1);
    for key in rows.keys() {
        let mut corrupt = rows.clone();
        corrupt.get_mut(key).ok_or("missing row")?[0] ^= 1;
        assert!(compare(&corrupt).is_err());
        corrupt.remove(key);
        assert!(compare(&corrupt).is_err());
    }
    let revision = view.route.revisions.get_mut(&1).ok_or("missing revision")?;
    revision.next_outbound_nonce = 2;
    let mut wrong_nonce = rows.clone();
    wrong_nonce.insert(route, encode_adaptive(&view.route));
    assert!(compare(&wrong_nonce).is_err());
    let wrong = position(
        "world.sccp_destination_words",
        view.route.revisions[&1].destination_word.to_vec(),
    );
    let value = rows.remove(&destination).ok_or("missing destination")?;
    rows.insert(wrong, value);
    assert!(compare(&rows).is_err());
    Ok(())
}
