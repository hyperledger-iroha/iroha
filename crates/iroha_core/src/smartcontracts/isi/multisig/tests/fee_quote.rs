// The fee quote's simulation of multisig proposals and approvals against execution
// (`specs/account_id_commitment.md` section 7.1): an approval adds its proposal's record
// writes only when it executes them (C1), a proposal adds nothing (C2), and the simulation
// decodes each stored proposal once however many approvals name it (review F2).

/// The quote's record gas and counted work for `instructions` signed by `authority`.
fn quote_records(
    tx: &StateTransaction<'_, '_>,
    authority: &AccountId,
    now_ms: u64,
    instructions: &[InstructionBox],
) -> (u64, u64) {
    crate::executor::simulate_controller_record_quote_for_testing(
        &tx.world,
        authority,
        now_ms,
        tx.network_id,
        instructions,
    )
}

/// The record gas of registering `spec`'s policy.
fn registration_record_gas(spec: &MultisigSpec) -> u64 {
    crate::gas::account_controller_record_gas(&AccountController::multisig(spec.policy().clone()))
}

/// The stored bytes of proposal `id` of `account`, which the quote counts once as work.
fn stored_proposal_bytes(
    tx: &StateTransaction<'_, '_>,
    account: &AccountId,
    id: &MultisigProposalId,
) -> u64 {
    let bytes = tx
        .world
        .smart_contract_state
        .get(&multisig_proposal_state_key(account, id))
        .expect("stored proposal")
        .len();
    u64::try_from(bytes).expect("proposal length")
}

/// Register `spec`'s multisig account without a home domain, by a fresh registered owner.
fn register_unhomed(tx: &mut StateTransaction<'_, '_>, spec: &MultisigSpec) {
    let owner = new_account_id(&checked_keypair());
    Register::account(iroha_data_model::account::NewAccount::new(owner.clone()))
        .execute(&owner, tx)
        .expect("register the owner");
    execute_register(
        tx,
        &owner,
        MultisigRegister::from_spec(None::<iroha_model_base::domain::DomainId>, spec.clone()),
    )
    .expect("register the multisig account");
}

/// Register a three-of-three multisig account of fresh members and store a proposal by the
/// first member whose one instruction registers `inner`. Returns the members, the account,
/// the proposal and its instructions' hash.
fn three_of_three_with_proposal(
    tx: &mut StateTransaction<'_, '_>,
    inner: &MultisigSpec,
    nonce: u8,
) -> (
    [AccountId; 3],
    AccountId,
    MultisigProposalId,
    HashOf<Vec<InstructionBox>>,
) {
    let members =
        [checked_keypair(), checked_keypair(), checked_keypair()].map(|key| new_account_id(&key));
    let spec = spec(
        members.iter().map(|member| (member.clone(), 1)).collect(),
        3,
    );
    let account = spec.account_id();
    register_unhomed(tx, &spec);
    let (id, hash) = propose_registration(tx, &members[0], &account, inner, nonce);
    (members, account, id, hash)
}

/// Store a proposal by `proposer` for `account` whose one instruction registers `inner`.
fn propose_registration(
    tx: &mut StateTransaction<'_, '_>,
    proposer: &AccountId,
    account: &AccountId,
    inner: &MultisigSpec,
    nonce: u8,
) -> (MultisigProposalId, HashOf<Vec<InstructionBox>>) {
    let instructions: Vec<InstructionBox> = vec![
        MultisigRegister::from_spec(None::<iroha_model_base::domain::DomainId>, inner.clone())
            .into(),
    ];
    let hash = HashOf::new(&instructions);
    let nonce = MultisigProposalNonce::new([nonce; 32]).expect("nonce");
    let id = MultisigProposalId::derive(&tx.network_id, account, &nonce);
    execute_propose(
        tx,
        proposer,
        &MultisigPropose::new(account.clone(), nonce, instructions, None),
    )
    .expect("propose");
    (id, hash)
}

/// t4 (C1): an approval quotes its proposal's record writes only when it executes them on
/// the quote's State, by the same decision execution makes: not one that leaves the threshold
/// unreached, not one that finds the proposal expired.
#[test]
fn an_approval_quotes_the_proposals_records_only_when_it_executes_them() {
    runtime_tx!(
        state,
        block,
        tx,
        World::new(),
        "multisig-quote-approval",
        1_000
    );
    tx.tx_call_hash = Some(tx.direct_execution_identity());
    let inner = spec(BTreeMap::from([(new_account_id(&checked_keypair()), 1)]), 1);
    let (members, account, id, hash) = three_of_three_with_proposal(&mut tx, &inner, 1);
    let approve: InstructionBox = MultisigApprove::new(account.clone(), id, hash).into();
    let record = registration_record_gas(&inner);
    // The second member's approval leaves two of three. Each approval is its own
    // transaction, so each executes under its own entrypoint hash: the immutable approval
    // outcome is keyed by it.
    assert_eq!(
        quote_records(&tx, &members[1], 1_000, &[approve.clone()]).0,
        0
    );
    tx.tx_call_hash = Some(Hash::prehashed([0xa4; Hash::LENGTH]));
    execute_approve(
        &mut tx,
        &members[1],
        &MultisigApprove::new(account.clone(), id, hash),
    )
    .expect("second approval");
    assert!(
        read_proposal_state(&tx.world, &account, &id)
            .unwrap()
            .is_some()
    );
    assert!(tx.world.account_controller(&inner.account_id()).is_none());
    // The third member's approval executes the proposal, unless it finds it expired.
    let expires = read_proposal_state(&tx.world, &account, &id)
        .unwrap()
        .unwrap()
        .expires_at_ms;
    assert_eq!(
        quote_records(&tx, &members[2], 1_000, &[approve.clone()]).0,
        record
    );
    assert_eq!(
        quote_records(&tx, &members[2], expires, &[approve.clone()]).0,
        0
    );
    // A repeated approval finds the proposal executed: the records are quoted once.
    assert_eq!(
        quote_records(&tx, &members[2], 1_000, &[approve.clone(), approve]).0,
        record
    );
    tx.tx_call_hash = Some(Hash::prehashed([0xa5; Hash::LENGTH]));
    execute_approve(
        &mut tx,
        &members[2],
        &MultisigApprove::new(account.clone(), id, hash),
    )
    .expect("completing approval");
    assert!(
        read_proposal_state(&tx.world, &account, &id)
            .unwrap()
            .is_none()
    );
    assert!(tx.world.account_controller(&inner.account_id()).is_some());
}

/// t5 (C2): a proposal executes nothing, so it quotes nothing; an approval in the same
/// transaction that executes it quotes its records once.
#[test]
fn a_proposal_quotes_nothing_until_an_approval_executes_it() {
    runtime_tx!(
        state,
        block,
        tx,
        World::new(),
        "multisig-quote-proposal",
        1_000
    );
    tx.tx_call_hash = Some(tx.direct_execution_identity());
    let inner = spec(BTreeMap::from([(new_account_id(&checked_keypair()), 1)]), 1);
    let (members, account, _, _) = three_of_three_with_proposal(&mut tx, &inner, 1);
    // A proposal whose instructions rekey the account and register another quotes nothing.
    let instructions: Vec<InstructionBox> = vec![
        AddSignatory::new(account.clone(), checked_keypair().public_key().clone()).into(),
        MultisigRegister::from_spec(None::<iroha_model_base::domain::DomainId>, inner.clone())
            .into(),
    ];
    let nonce = MultisigProposalNonce::new([2; 32]).unwrap();
    let propose: InstructionBox =
        MultisigPropose::new(account.clone(), nonce, instructions, None).into();
    assert_eq!(quote_records(&tx, &members[0], 1_000, &[propose]).0, 0);
    // A sole member proposes and approves in one transaction: the approval executes the
    // proposal the same transaction stored.
    let proposer = new_account_id(&checked_keypair());
    let sole = spec(BTreeMap::from([(proposer.clone(), 1)]), 1);
    let sole_account = sole.account_id();
    register_unhomed(&mut tx, &sole);
    let instructions: Vec<InstructionBox> = vec![
        MultisigRegister::from_spec(None::<iroha_model_base::domain::DomainId>, inner.clone())
            .into(),
    ];
    let hash = HashOf::new(&instructions);
    let nonce = MultisigProposalNonce::new([3; 32]).unwrap();
    let id = MultisigProposalId::derive(&tx.network_id, &sole_account, &nonce);
    let propose = MultisigPropose::new(sole_account.clone(), nonce, instructions, None);
    let approve = MultisigApprove::new(sole_account.clone(), id, hash);
    assert_eq!(
        quote_records(
            &tx,
            &proposer,
            1_000,
            &[propose.clone().into(), approve.clone().into()]
        )
        .0,
        registration_record_gas(&inner)
    );
    execute_propose(&mut tx, &proposer, &propose).expect("propose");
    execute_approve(&mut tx, &proposer, &approve).expect("approve");
    assert!(tx.world.account_controller(&inner.account_id()).is_some());
}

/// F2: the quote decodes a stored proposal once however many approvals name it, and decides
/// each approval, the executing one included, on that one decoded object; a second proposal
/// is decoded once more (positive control).
#[test]
fn the_quote_decodes_each_stored_proposal_once() {
    runtime_tx!(state, block, tx, World::new(), "multisig-quote-memo", 1_000);
    tx.tx_call_hash = Some(tx.direct_execution_identity());
    let inner = spec(BTreeMap::from([(new_account_id(&checked_keypair()), 1)]), 1);
    let (members, account, first, first_hash) = three_of_three_with_proposal(&mut tx, &inner, 1);
    let other = spec(BTreeMap::from([(new_account_id(&checked_keypair()), 1)]), 1);
    let (second, second_hash) = propose_registration(&mut tx, &members[0], &account, &other, 2);
    let approve_first: InstructionBox =
        MultisigApprove::new(account.clone(), first, first_hash).into();
    let approve_second: InstructionBox =
        MultisigApprove::new(account.clone(), second, second_hash).into();
    let account_record = crate::gas::account_controller_record_gas(
        tx.world
            .account_controller(&account)
            .expect("account record"),
    );
    let first_bytes = stored_proposal_bytes(&tx, &account, &first);
    let second_bytes = stored_proposal_bytes(&tx, &account, &second);
    // One approval reads the account's record and decodes its proposal.
    let one = quote_records(&tx, &members[1], 1_000, &[approve_first.clone()]);
    assert_eq!(one, (0, account_record + first_bytes));
    // Fifty approvals of it decode it once.
    let fifty: Vec<InstructionBox> = core::iter::repeat_n(approve_first.clone(), 50).collect();
    assert_eq!(quote_records(&tx, &members[1], 1_000, &fifty), one);
    // Positive control: an approval of another proposal decodes that one too.
    assert_eq!(
        quote_records(
            &tx,
            &members[1],
            1_000,
            &[approve_first.clone(), approve_second, approve_first.clone()]
        ),
        (0, account_record + first_bytes + second_bytes)
    );
    // The executing approval decides on the memoized object updated by the approvals before
    // it: after the second member's stored approval, the third member's approvals execute the
    // proposal once, decoding it once, and the inner registration is the only extra work.
    execute_approve(
        &mut tx,
        &members[1],
        &MultisigApprove::new(account.clone(), first, first_hash),
    )
    .expect("second approval");
    let first_bytes = stored_proposal_bytes(&tx, &account, &first);
    let record = registration_record_gas(&inner);
    // Computing the inner registration's record adds its gas to the work.
    let three: Vec<InstructionBox> = core::iter::repeat_n(approve_first, 3).collect();
    assert_eq!(
        quote_records(&tx, &members[2], 1_000, &three),
        (record, account_record + first_bytes + record)
    );
}
