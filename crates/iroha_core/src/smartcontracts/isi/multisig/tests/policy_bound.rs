// The stored multisig policy bound at the rekey writers (ruling R3, open item 45 of
// `specs/account_id_commitment.md`, section 7.1): `AddSignatory` grows a policy until the
// first addition whose policy would encode to more than
// `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` bytes, which is refused with `PolicyTooLarge`
// before any state change and writes no record.

/// A State whose committed crypto policy admits `algorithms` for accounts.
fn policy_bound_state(algorithms: Vec<Algorithm>, chain: &'static str) -> State {
    let mut world = World::new();
    world
        .set_parameter_for_testing(
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(algorithms)
                .expect("crypto policy")
                .into_parameter()
                .expect("crypto policy parameter"),
        )
        .expect("retain the crypto policy");
    State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(chain),
    )
}

/// The `threshold`-of-n policy of `keys`, each member of weight 1.
fn policy_of(threshold: u16, keys: &[KeyPair]) -> MultisigPolicy {
    MultisigPolicy::new(
        threshold,
        keys.iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).expect("member"))
            .collect(),
    )
    .expect("the starting policy")
}

/// Register the multisig account of `policy` without a home domain, by a fresh registered
/// owner, and return its ID.
fn register_policy(tx: &mut StateTransaction<'_, '_>, policy: &MultisigPolicy) -> AccountId {
    let owner = new_account_id(&checked_keypair());
    Register::account(iroha_data_model::account::NewAccount::new(owner.clone()))
        .execute(&owner, tx)
        .expect("register the owner");
    let spec = MultisigSpec::new(
        policy.clone(),
        NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("TTL"),
    );
    execute_register(
        tx,
        &owner,
        MultisigRegister::from_spec(None::<DomainId>, spec),
    )
    .expect("register the multisig account");
    AccountId::new_multisig(policy.clone())
}

/// Add `key` to `account` by an `AddSignatory` the account executes, where `next` is the
/// policy with `key` and stays within the bound: the account is rekeyed and the new ID's
/// record written. Returns the new ID.
fn add_within_bound(
    tx: &mut StateTransaction<'_, '_>,
    account: &AccountId,
    key: &KeyPair,
    next: &MultisigPolicy,
) -> AccountId {
    use iroha_data_model::account::MULTISIG_POLICY_MAX_ENCODED_BYTES_V1;

    assert!(next.canonical_encoded_len() <= MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
    AddSignatory::new(account.clone(), key.public_key().clone())
        .execute(account, tx)
        .expect("an addition within the bound rekeys the account");
    let next_account = AccountId::new_multisig(next.clone());
    assert_eq!(
        tx.world.account_controller(&next_account),
        Some(&AccountController::multisig(next.clone())),
        "the new ID's record is written"
    );
    next_account
}

/// Register a one-of-`start` multisig account of the first `start` of `keys`, then add the
/// remaining keys one `AddSignatory` at a time, executed by the account. Every addition
/// whose policy stays within the bound rekeys the account and writes the new ID's record;
/// the first one over it is refused with `PolicyTooLarge`, leaving the account, its record
/// and the record table unchanged. Returns the member count at the refusal.
fn grow_until_refused(tx: &mut StateTransaction<'_, '_>, keys: &[KeyPair], start: usize) -> usize {
    use iroha_data_model::account::MULTISIG_POLICY_MAX_ENCODED_BYTES_V1;

    let mut policy = policy_of(1, &keys[..start]);
    let mut account = register_policy(tx, &policy);
    for key in &keys[start..] {
        match policy_with_signatory(&policy, key.public_key().clone()) {
            Ok(next) => {
                account = add_within_bound(tx, &account, key, &next);
                policy = next;
            }
            Err(error) => {
                let MultisigPolicyError::PolicyTooLarge {
                    encoded_bytes,
                    max_bytes,
                } = error
                else {
                    panic!("only the size bound refuses this addition: {error}");
                };
                assert_eq!(max_bytes, MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
                assert!(encoded_bytes > MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
                let records_before = tx.world.account_controllers.iter().count();
                let refusal = AddSignatory::new(account.clone(), key.public_key().clone())
                    .execute(&account, tx)
                    .expect_err("the addition over the bound is refused");
                assert!(
                    matches!(
                        &refusal,
                        InstructionExecutionError::InvalidParameter(
                            InvalidParameterError::SmartContract(reason)
                        ) if reason == &format!(
                            "invalid multisig policy: multisig policy encodes to \
                             {encoded_bytes} bytes, over the \
                             {MULTISIG_POLICY_MAX_ENCODED_BYTES_V1}-byte bound"
                        )
                    ),
                    "{refusal:?}"
                );
                assert_eq!(tx.world.account_controllers.iter().count(), records_before);
                assert!(
                    tx.world.account(&account).is_ok(),
                    "the account keeps its ID"
                );
                assert_eq!(
                    tx.world.account_controller(&account),
                    Some(&AccountController::multisig(policy.clone()))
                );
                return policy.members().len();
            }
        }
    }
    panic!("the keys ran out before the bound refused an addition");
}

/// `count` deterministic keys of `algorithm`.
fn policy_bound_keys(algorithm: Algorithm, count: usize, seed_base: u8) -> Vec<KeyPair> {
    (0..count)
        .map(|index| {
            let mut seed = vec![seed_base; 32];
            seed[..8].copy_from_slice(&(index as u64).to_le_bytes());
            KeyPair::from_seed(seed, algorithm)
        })
        .collect()
}

/// R3 t1 for ML-DSA-87, the largest admitted key: grown from one member, every addition
/// succeeds up to 50 members (260,066 bytes) and the 51st (265,267 bytes) is refused.
///
/// TODO(account-id cutover): un-ignore in the ID flip. Until then a multisig `AccountId`
/// embeds its policy, and every rekey renders the old and new IDs as i105 text (the role
/// suffix, permission JSON and the retail-fee digest) by repeated division of the whole
/// encoding, so each addition near the bound costs minutes in a debug build. With the
/// 50-byte ID the same run is ordinary.
#[test]
#[ignore = "TODO(account-id cutover): runs in the ID flip; embedded IDs near the 262,144-byte bound make each rekey render a ~260 KB ID"]
fn add_signatory_grows_an_ml_dsa_87_policy_to_the_bound_and_refuses_the_51st_member() {
    let state = policy_bound_state(
        vec![Algorithm::Ed25519, Algorithm::MlDsa87],
        "multisig-policy-bound-ml-dsa-87",
    );
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let mut tx = block.transaction();
    let keys = policy_bound_keys(Algorithm::MlDsa87, 51, 0x41);
    assert_eq!(grow_until_refused(&mut tx, &keys, 1), 50);
}

/// R3 t1 for Ed25519 (79 bytes a member): the largest policy within the bound has 3,318
/// members and the next addition is refused. Growing from one member would take 3,317
/// rekeys, each rewriting every member's index entry, so this run starts from a registered
/// 3,300-member policy and adds the rest one at a time; registration meets the same bound.
///
/// TODO(account-id cutover): un-ignore in the ID flip, for the reason on the ML-DSA-87 test.
#[test]
#[ignore = "TODO(account-id cutover): runs in the ID flip; embedded IDs near the 262,144-byte bound make each rekey render a ~260 KB ID"]
fn add_signatory_grows_an_ed25519_policy_to_the_bound_and_refuses_the_next_member() {
    let state = policy_bound_state(vec![Algorithm::Ed25519], "multisig-policy-bound-ed25519");
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let mut tx = block.transaction();
    let keys = policy_bound_keys(Algorithm::Ed25519, 3_319, 0x42);
    assert_eq!(grow_until_refused(&mut tx, &keys, 3_300), 3_318);
}

/// R3 at step 4, while the two tests above wait for the ID flip: the rekey writer's bound
/// check on a small policy. A two-of-three Ed25519 account grows to five members; each
/// addition is checked against `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`, keeps the threshold,
/// rekeys the account and writes the new ID's record, and every earlier ID keeps its record.
#[test]
fn add_signatory_rekeys_a_small_ed25519_policy_within_the_bound_and_keeps_every_record() {
    let state = policy_bound_state(vec![Algorithm::Ed25519], "multisig-policy-bound-small");
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let mut tx = block.transaction();
    let keys = policy_bound_keys(Algorithm::Ed25519, 5, 0x43);
    let mut policy = policy_of(2, &keys[..3]);
    let mut account = register_policy(&mut tx, &policy);
    let mut earlier = Vec::new();
    for key in &keys[3..] {
        let next = policy_with_signatory(&policy, key.public_key().clone())
            .expect("a small policy stays within the bound");
        let next_account = add_within_bound(&mut tx, &account, key, &next);
        earlier.push((account, policy));
        account = next_account;
        policy = next;
    }
    assert_eq!(policy.members().len(), 5);
    assert_eq!(policy.threshold(), 2);
    assert!(
        tx.world.account(&account).is_ok(),
        "the account lives at its last ID"
    );
    for (id, old) in &earlier {
        assert!(tx.world.account(id).is_err(), "a rekeyed ID has no account");
        assert_eq!(
            tx.world.account_controller(id),
            Some(&AccountController::multisig(old.clone())),
            "a record is never removed"
        );
    }
}
