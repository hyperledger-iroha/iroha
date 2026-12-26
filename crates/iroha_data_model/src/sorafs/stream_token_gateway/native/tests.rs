//! Native gateway policy commitment, authority separation and canonical codec tests.

use super::*;
use crate::account::{MultisigMember, MultisigPolicy};
use iroha_crypto::{Algorithm, HashOf, KeyPair};

fn account_key(seed: u8) -> iroha_crypto::PublicKey {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
        .public_key()
        .clone()
}

fn account(seed: u8) -> AccountId {
    AccountId::new(account_key(seed))
}

/// The single-key controller of [`account`]`(seed)`.
fn controller(seed: u8) -> AccountController {
    AccountController::single(account_key(seed))
}

/// A policy map entry: the account of `controller`, with `controller`.
fn entry(controller: AccountController) -> (AccountId, AccountController) {
    (controller.account_id().expect("live key"), controller)
}

/// The policy map entry of [`account`]`(seed)`.
fn authority(seed: u8) -> (AccountId, AccountController) {
    entry(controller(seed))
}

/// A threshold-one multisig controller over the keys of `members`.
fn multisig_controller(members: &[u8]) -> AccountController {
    AccountController::multisig(
        MultisigPolicy::new(
            1,
            members
                .iter()
                .map(|seed| MultisigMember::new(account_key(*seed), 1).unwrap())
                .collect(),
        )
        .unwrap(),
    )
}

fn policy() -> StreamTokenGatewayPolicyV1 {
    let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"gateway-policy-network",
    )));
    let compliance_gateway_id = "gateway.dev-registry".to_owned();
    let mut policy = StreamTokenGatewayPolicyV1 {
        network_id,
        qualification: StreamTokenGatewayAdmissionQualificationV1 {
            gateway_id: derive_stream_token_gateway_id_v1(&network_id, &compliance_gateway_id)
                .expect("gateway identity"),
            revision: 1,
            policy_digest: [1; 32],
            max_pending: 128,
            max_tracked_tokens: 64,
            lease_ttl_ms: 120_000,
        },
        compliance_gateway_id,
        operators: BTreeMap::from([authority(1)]),
        observers: BTreeMap::from([authority(2)]),
        valid_from_unix_ms: 1_800_000_000_000,
        valid_until_unix_ms: 1_800_003_600_000,
        max_observation_age_ms: 30_000,
        admission_enabled: true,
    };
    resign(&mut policy);
    policy
}

fn resign(policy: &mut StreamTokenGatewayPolicyV1) {
    policy.qualification.policy_digest = policy.calculate_policy_digest().expect("policy digest");
}

#[test]
fn policy_digest_binds_every_semantic_field_and_excludes_only_itself() {
    let original = policy();
    original.validate().expect("valid policy");
    let digest = original.qualification.policy_digest;
    let mut arbitrary_digest = original.clone();
    arbitrary_digest.qualification.policy_digest = [9; 32];
    assert_eq!(arbitrary_digest.calculate_policy_digest().unwrap(), digest);
    assert!(arbitrary_digest.validate().is_err());

    let mutations: [fn(&mut StreamTokenGatewayPolicyV1); 14] = [
        |p| {
            p.network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"other-network",
            )))
        },
        |p| p.compliance_gateway_id.push_str("-other"),
        |p| p.qualification.gateway_id = [3; 32],
        |p| p.qualification.revision += 1,
        |p| p.qualification.max_pending += 1,
        |p| p.qualification.max_tracked_tokens += 1,
        |p| p.qualification.lease_ttl_ms += 1,
        |p| {
            let (id, carried) = authority(3);
            p.operators.insert(id, carried);
        },
        |p| {
            let (id, carried) = authority(4);
            p.observers.insert(id, carried);
        },
        // The digest covers each carried controller, not only the accounts.
        |p| {
            p.operators.insert(account(1), controller(3));
        },
        |p| {
            p.observers.insert(account(2), controller(4));
        },
        |p| p.valid_from_unix_ms += 1,
        |p| p.valid_until_unix_ms += 1,
        |p| p.max_observation_age_ms += 1,
    ];
    for change in mutations {
        let mut changed = original.clone();
        change(&mut changed);
        assert_ne!(changed.calculate_policy_digest().unwrap(), digest);
        assert!(
            changed.validate().is_err(),
            "old digest cannot authorize new policy"
        );
    }
    let mut disabled = original;
    disabled.admission_enabled = false;
    assert_ne!(disabled.calculate_policy_digest().unwrap(), digest);
    assert!(disabled.validate().is_err());
}

#[test]
fn policy_rejects_malformed_roles_time_scope_and_frame_size() {
    let mutations: [fn(&mut StreamTokenGatewayPolicyV1); 10] = [
        |p| p.operators.clear(),
        |p| p.observers.clear(),
        |p| p.observers = p.operators.clone(),
        |p| p.operators = (1..=17).map(authority).collect(),
        |p| p.observers = (32..=48).map(authority).collect(),
        |p| p.valid_from_unix_ms = 0,
        |p| p.valid_until_unix_ms = p.valid_from_unix_ms,
        |p| p.valid_until_unix_ms = u64::MAX,
        |p| p.max_observation_age_ms = 0,
        |p| p.max_observation_age_ms = STREAM_TOKEN_GATEWAY_MAX_OBSERVATION_AGE_MS_V1 + 1,
    ];
    for change in mutations {
        let mut changed = policy();
        change(&mut changed);
        resign(&mut changed);
        assert!(changed.validate().is_err());
    }
    let mut wrong_gateway = policy();
    wrong_gateway.compliance_gateway_id = "gateway.another".to_owned();
    resign(&mut wrong_gateway);
    assert!(wrong_gateway.validate().is_err());
    let mut oversized = policy();
    oversized.compliance_gateway_id = "a".repeat(STREAM_TOKEN_GATEWAY_MAX_POLICY_BYTES_V1);
    assert_eq!(
        oversized.calculate_policy_digest(),
        Err(StreamTokenGatewayAdmissionErrorV1::InvalidRequest)
    );
}

#[test]
fn replacement_rotates_authorities_and_limits_without_changing_gateway_identity() {
    let original = policy();
    let mut next = original.clone();
    next.qualification.revision += 1;
    next.qualification.lease_ttl_ms /= 2;
    next.qualification.max_pending = 1;
    next.qualification.max_tracked_tokens = 1;
    next.operators = BTreeMap::from([authority(3)]);
    next.observers = BTreeMap::from([authority(4)]);
    next.admission_enabled = false;
    resign(&mut next);
    next.validate_replacement(&original)
        .expect("adjacent governed replacement");
    assert_eq!(
        next.qualification.gateway_id,
        original.qualification.gateway_id
    );
    assert!(original.validate_replacement(&original).is_err());
    assert!(original.validate_replacement(&next).is_err());

    let mut gap = next.clone();
    gap.qualification.revision += 1;
    resign(&mut gap);
    assert!(gap.validate_replacement(&original).is_err());
    let mut renamed = next;
    renamed.compliance_gateway_id = "gateway.new".to_owned();
    renamed.qualification.gateway_id =
        derive_stream_token_gateway_id_v1(&renamed.network_id, &renamed.compliance_gateway_id)
            .unwrap();
    resign(&mut renamed);
    renamed.validate().expect("valid distinct gateway");
    assert!(renamed.validate_replacement(&original).is_err());
}

#[test]
fn admission_interval_is_half_open_and_disable_does_not_destroy_policy() {
    let mut policy = policy();
    assert!(!policy.allows_admission_at(policy.valid_from_unix_ms - 1));
    assert!(policy.allows_admission_at(policy.valid_from_unix_ms));
    assert!(policy.allows_admission_at(policy.valid_until_unix_ms - 1));
    assert!(!policy.allows_admission_at(policy.valid_until_unix_ms));
    policy.admission_enabled = false;
    resign(&mut policy);
    policy.validate().expect("valid recovery-only control");
    assert!(!policy.allows_admission_at(policy.valid_from_unix_ms));
}

#[test]
fn distinct_account_ids_cannot_hide_shared_operator_and_observer_keys() {
    let operator = authority(1);
    let overlapping = entry(multisig_controller(&[1, 3]));
    assert_ne!(operator.0, overlapping.0);
    for (operator, observer) in [
        (operator.clone(), overlapping.clone()),
        (overlapping, operator),
        (
            entry(multisig_controller(&[1, 3])),
            entry(multisig_controller(&[2, 3])),
        ),
    ] {
        let mut policy = policy();
        policy.operators = BTreeMap::from([operator]);
        policy.observers = BTreeMap::from([observer]);
        assert!(
            policy
                .operators
                .keys()
                .all(|id| !policy.observers.contains_key(id))
        );
        resign(&mut policy);
        assert_eq!(
            policy.validate(),
            Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch)
        );
    }
    let mut independent = policy();
    independent.operators = BTreeMap::from([entry(multisig_controller(&[1, 3]))]);
    independent.observers = BTreeMap::from([entry(multisig_controller(&[2, 4]))]);
    resign(&mut independent);
    independent
        .validate()
        .expect("disjoint multisig controllers");
}

/// `specs/account_id_commitment.md` section 6.2: every carried controller binds its account, in
/// either map, or the policy is refused with `BindingMismatch`, whatever the controller's keys.
#[test]
fn carried_controllers_must_bind_their_accounts_in_both_maps() {
    let valid = policy();
    valid.validate().expect("bound controllers");
    // Forgery: the entry names account 1 (or 2) but carries the controller of key 5, whose keys
    // are disjoint from the other map. Only the binding refuses it.
    let mut forged_operator = valid.clone();
    forged_operator.operators.insert(account(1), controller(5));
    let mut forged_observer = valid.clone();
    forged_observer.observers.insert(account(2), controller(5));
    // A multisig account carrying another multisig policy.
    let multisig = entry(multisig_controller(&[3, 4]));
    let mut forged_policy = valid.clone();
    forged_policy
        .operators
        .insert(multisig.0.clone(), multisig_controller(&[3, 6]));
    // A multisig account carrying a single key of its own policy, and the converse.
    let mut member_for_policy = valid.clone();
    member_for_policy
        .operators
        .insert(multisig.0, controller(3));
    let mut policy_for_key = valid.clone();
    policy_for_key
        .observers
        .insert(account(2), multisig_controller(&[2]));
    for mut forged in [
        forged_operator,
        forged_observer,
        forged_policy,
        member_for_policy,
        policy_for_key,
    ] {
        resign(&mut forged);
        assert!(
            controller_keys(forged.operator_controllers())
                .is_disjoint(&controller_keys(forged.observer_controllers())),
            "the carried keys alone would pass"
        );
        assert_eq!(
            forged.validate(),
            Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch)
        );
    }
    // The same shapes with each account's own controller validate.
    let mut bound = valid;
    let (id, carried) = entry(multisig_controller(&[3, 4]));
    bound.operators.insert(id, carried);
    resign(&mut bound);
    bound
        .validate()
        .expect("every controller binds its account");
}

/// The binding is checked before the key sets are compared, so a forged controller cannot hide
/// a key that the named accounts really share (section 6.2, gateway Check rule).
#[test]
fn a_forged_controller_cannot_hide_a_key_shared_between_operators_and_observers() {
    // Observer B is a threshold-one account over operator 1's key. Carried honestly, the key
    // disjointness refuses the pair.
    let observer = entry(multisig_controller(&[1]));
    let mut honest = policy();
    honest.observers = BTreeMap::from([observer.clone()]);
    resign(&mut honest);
    assert!(
        !controller_keys(honest.operator_controllers())
            .is_disjoint(&controller_keys(honest.observer_controllers()))
    );
    assert_eq!(
        honest.validate(),
        Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch)
    );
    // Carried with a forged controller over key 5, the key sets are disjoint and every other
    // check passes; the binding of B's entry still refuses it.
    let mut hidden = policy();
    hidden.observers = BTreeMap::from([(observer.0, controller(5))]);
    resign(&mut hidden);
    assert!(
        controller_keys(hidden.operator_controllers())
            .is_disjoint(&controller_keys(hidden.observer_controllers()))
    );
    assert_eq!(
        hidden.validate(),
        Err(StreamTokenGatewayAdmissionErrorV1::BindingMismatch)
    );
}

#[test]
fn controller_keys_are_every_single_and_member_key_of_the_controllers() {
    let key = |seed: u8| {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    };
    let mut policy = policy();
    policy.operators = BTreeMap::from([authority(1), entry(multisig_controller(&[1, 3]))]);
    let (one, three) = (key(1), key(3));
    assert_eq!(
        controller_keys(policy.operator_controllers()),
        BTreeSet::from([&one, &three])
    );
    assert!(controller_keys(core::iter::empty()).is_empty());
}

#[test]
fn operator_and_observer_controllers_pair_each_account_with_its_controller() {
    let mut policy = policy();
    let multisig_policy = MultisigPolicy::new(
        1,
        [3_u8, 4]
            .iter()
            .map(|seed| MultisigMember::new(account_key(*seed), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let multisig = AccountId::new_multisig(multisig_policy.clone());
    policy.operators.insert(
        multisig.clone(),
        AccountController::Multisig(multisig_policy.clone()),
    );

    let operators: Vec<_> = policy.operator_controllers().collect();
    assert_eq!(operators.len(), policy.operators.len());
    for ((account, controller), (expected_account, expected_controller)) in
        operators.iter().zip(&policy.operators)
    {
        assert_eq!(*account, expected_account);
        assert_eq!(*controller, expected_controller);
        assert!(account.is_bound_to(controller));
        assert_eq!(controller.account_id().as_ref(), Ok(*account));
    }
    assert!(operators.contains(&(&multisig, &AccountController::Multisig(multisig_policy))));
    let observers: Vec<_> = policy.observer_controllers().collect();
    assert_eq!(
        observers,
        vec![(&account(2), &AccountController::single(account_key(2)))]
    );
}

#[test]
fn policy_and_execution_roundtrip_canonical_frames_and_strict_json() {
    let original = policy();
    let frame = norito::encode_canonical(&original).expect("policy encode");
    let decoded: StreamTokenGatewayPolicyV1 =
        norito::decode_canonical(&frame).expect("policy decode");
    assert_eq!(decoded, original);
    decoded.validate().expect("decoded policy binding");
    let json = norito::json::to_json(&original).expect("policy JSON");
    assert_eq!(
        norito::json::from_str::<StreamTokenGatewayPolicyV1>(&json).unwrap(),
        original
    );
    let mut value: norito::json::Value = norito::json::from_str(&json).unwrap();
    // Each map is a JSON object keyed by the canonical account text, holding the controller.
    for (field, seed) in [("operators", 1), ("observers", 2)] {
        let map = value
            .as_object()
            .and_then(|object| object.get(field))
            .and_then(norito::json::Value::as_object)
            .expect("map object");
        assert_eq!(map.len(), 1);
        let literal = account(seed).canonical_i105().expect("account text");
        let carried = map
            .get(literal.as_str())
            .cloned()
            .expect("entry keyed by the account");
        assert_eq!(
            norito::json::from_value::<AccountController>(carried).expect("controller value"),
            controller(seed)
        );
    }
    value
        .as_object_mut()
        .unwrap()
        .insert("retired_authority".to_owned(), norito::json::Value::Null);
    assert!(norito::json::from_value::<StreamTokenGatewayPolicyV1>(value).is_err());

    let execution = StreamTokenGatewayExecutionV1 {
        height: 2,
        transaction_hash: *Hash::new(b"native-gateway-execution").as_ref(),
        entry_index: 1,
        instruction_index: 0,
        recorded_at_unix_ms: original.valid_from_unix_ms,
        authority: account(1),
    };
    let frame = norito::encode_canonical(&execution).expect("execution encode");
    assert_eq!(
        norito::decode_canonical::<StreamTokenGatewayExecutionV1>(&frame).unwrap(),
        execution
    );
    let json = norito::json::to_json(&execution).expect("execution JSON");
    assert_eq!(
        norito::json::from_str::<StreamTokenGatewayExecutionV1>(&json).unwrap(),
        execution
    );
}
