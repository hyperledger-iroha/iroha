// The Taira handover reserves each old proposal under two names: the ID from the old account ID
// and the ID that the same owner and nonce derive on this line.
fn contract_state_rows(tx: &StateTransaction<'_, '_>) -> Vec<(StatePath, Vec<u8>)> {
    tx.world
        .smart_contract_state
        .iter()
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect()
}

#[test]
fn multisig_occurrence_reserved_at_the_cut_is_refused_under_both_names() {
    with_occurrence_fixture(|tx, first, second, account, _, _| {
        let hash = |id: &MultisigProposalId| id.to_string().parse::<Hash>().unwrap();
        let foreign = |n: u8| -> MultisigProposalId { Hash::new([n]).to_string().parse().unwrap() };
        let inner = Vec::<InstructionBox>::new();
        let instructions = HashOf::new(&inner);
        let proposal = |n: u8| {
            let nonce = MultisigProposalNonce::new([n; 32]).unwrap();
            (
                MultisigProposalId::derive(&tx.network_id, account, &nonce),
                MultisigPropose::new(account.clone(), nonce, inner.clone(), None),
            )
        };
        let [
            (as_mapped, repeated),
            (as_original, colliding),
            (free, unrelated),
        ] = [0x81, 0x82, 0x83].map(proposal);
        let (old, new) = (foreign(1), foreign(2));
        let names = [old, as_mapped, as_original, new];
        // An absent row and a reserved name share the same public query error text.
        for id in &names {
            let absent = proposal_state(tx, account, id).unwrap_err();
            assert_eq!(
                absent,
                ValidationFail::QueryFailed(QueryExecutionFail::NotFound)
            );
            assert_ne!(absent, invalid_proposal_binding());
        }
        let table = taira_reservation_rows(&BTreeMap::from([
            (hash(&old), (hash(&as_mapped), Hash::from(instructions))),
            (hash(&as_original), (hash(&new), Hash::from(instructions))),
        ]))
        .unwrap();
        assert_eq!(table.len(), names.len());
        for (path, bytes) in table {
            tx.world.smart_contract_state.insert(path, bytes);
        }
        let before = contract_state_rows(tx);
        for instruction in [&repeated, &colliding] {
            let refusal = execute_propose(tx, first, instruction).unwrap_err();
            assert!(
                matches!(&refusal, ValidationFail::NotPermitted(text) if text.contains("already reserved")),
                "{refusal}"
            );
        }
        // No name can be approved or canceled, and neither has a readable body.
        for id in names {
            let approval = MultisigApprove::new(account.clone(), id, instructions);
            let cancellation = MultisigCancel::new(account.clone(), id, instructions);
            for refusal in [
                execute_approve(tx, second, &approval).unwrap_err(),
                execute_cancel(tx, account, &cancellation).unwrap_err(),
                proposal_state(tx, account, &id).unwrap_err(),
            ] {
                assert_eq!(refusal, invalid_proposal_binding());
            }
            assert!(!fee_proposal_key_is_unused(&tx.world, account, &id));
        }
        assert_eq!(contract_state_rows(tx), before);
        // The same instructions under a new nonce are a new proposal.
        execute_propose(tx, first, &unrelated).unwrap();
        assert_eq!(
            proposal_state(tx, account, &free).unwrap().proposal_id,
            free
        );
        assert!(!tx.is_execution_deferred());
    });
}

/// What the cut leaves of one closed proposal: two reserved names, and no other row.
struct CarriedProposal {
    nonces: [MultisigProposalNonce; 2],
    names: [MultisigProposalId; 2],
}

fn hash_of(inner: &[InstructionBox]) -> HashOf<Vec<InstructionBox>> {
    HashOf::new(&inner.to_vec())
}

/// Reserve the names of `nonce` and of the next nonce. This line cannot derive the name that the
/// old release gave a proposal, so the name of the second nonce stands for it. A test can then try
/// to propose under both names.
fn carry_over(
    tx: &mut StateTransaction<'_, '_>,
    account: &AccountId,
    nonce: u8,
    inner: &[InstructionBox],
) -> CarriedProposal {
    let nonces = [nonce, nonce + 1].map(|n| MultisigProposalNonce::new([n; 32]).unwrap());
    let names = nonces.map(|nonce| MultisigProposalId::derive(&tx.network_id, account, &nonce));
    let [mapped, original] = names.map(|id| id.to_string().parse::<Hash>().unwrap());
    let instructions = Hash::from(hash_of(inner));
    let table = taira_reservation_rows(&BTreeMap::from([(original, (mapped, instructions))]));
    for (path, bytes) in table.unwrap() {
        tx.world.smart_contract_state.insert(path, bytes);
    }
    CarriedProposal { nonces, names }
}

/// Try to reopen, approve, cancel, expire and invalidate a carried proposal of a registered
/// account, under both names and with the same instructions. Every act is refused, and no row
/// changes. `member` is a signer of the account.
fn refuse_every_act(
    tx: &mut StateTransaction<'_, '_>,
    account: &AccountId,
    member: &AccountId,
    carried: &CarriedProposal,
    inner: &[InstructionBox],
) {
    let before = contract_state_rows(tx);
    let hash = hash_of(inner);
    for (nonce, id) in carried.nonces.into_iter().zip(carried.names) {
        let again = MultisigPropose::new(account.clone(), nonce, inner.to_vec(), None);
        for proposer in [member, account] {
            let refusal = execute_propose(tx, proposer, &again).unwrap_err();
            assert!(
                matches!(&refusal, ValidationFail::NotPermitted(text) if text.contains("already reserved")),
                "{refusal}"
            );
        }
        let approval = MultisigApprove::new(account.clone(), id, hash);
        let cancellation = MultisigCancel::new(account.clone(), id, hash);
        for refusal in [
            execute_approve(tx, member, &approval).unwrap_err(),
            execute_approve(tx, account, &approval).unwrap_err(),
            execute_cancel(tx, account, &cancellation).unwrap_err(),
            prune_expired(tx, account, &id, account).unwrap_err(),
        ] {
            assert_eq!(refusal, invalid_proposal_binding());
        }
        assert!(!fee_proposal_key_is_unused(&tx.world, account, &id));
        assert!(matches!(
            read_pending_fee_proposal(&tx.world, account, &id, &hash, 0),
            Err(Attempt::Rejected(refusal)) if refusal == invalid_proposal_binding()
        ));
    }
    // An invalidation finds no open proposal, so it closes none a second time.
    let invalidated = invalidate_outstanding_proposals(tx, account).unwrap();
    assert!(invalidated.is_empty());
    assert_eq!(contract_state_rows(tx), before);
}

/// The same instructions run under a free nonce, so only the reservation stopped them before.
fn run_under_a_free_nonce(
    tx: &mut StateTransaction<'_, '_>,
    account: &AccountId,
    members: [&AccountId; 2],
    inner: &[InstructionBox],
) {
    let nonce = MultisigProposalNonce::new([0xaf; 32]).unwrap();
    let id = MultisigProposalId::derive(&tx.network_id, account, &nonce);
    let proposal = MultisigPropose::new(account.clone(), nonce, inner.to_vec(), None);
    execute_propose(tx, members[0], &proposal).unwrap();
    let approval = MultisigApprove::new(account.clone(), id, hash_of(inner));
    execute_approve(tx, members[1], &approval).unwrap();
}

/// A payment of 3 out of the 20 that `asset` holds.
fn payment(asset: &AssetId, receiver: &AccountId) -> Vec<InstructionBox> {
    vec![
        iroha_data_model::isi::Transfer::asset_quantity(asset.clone(), 3_u32, receiver.clone())
            .into(),
    ]
}

fn holds(tx: &StateTransaction<'_, '_>, asset: &AssetId, amount: u32) -> bool {
    let held: &Quantity = tx.world.assets.get(asset).unwrap().as_ref();
    *held == Quantity::from(amount)
}

// The owner decided on 25 December 2026 that the cut carries over three further kinds of closed
// proposals (questions 22, 23 and 28). A reservation only blocks. There is one test for each kind.

// Question 22. Its deadline passed on the old network, and it did not run.
#[test]
fn a_carried_expired_proposal_cannot_run_and_blocks_both_names() {
    with_occurrence_fixture(|tx, first, second, account, asset, _| {
        let inner = payment(asset, first);
        let carried = carry_over(tx, account, 0x91, &inner);
        refuse_every_act(tx, account, first, &carried, &inner);
        assert!(holds(tx, asset, 20));
        run_under_a_free_nonce(tx, account, [first, second], &inner);
        assert!(holds(tx, asset, 17));
    });
}

// Question 23. The proposal belongs to a controller that the account had before a change of the
// quorum. That controller has no account on this network, but its signers can register it again.
#[test]
fn a_carried_proposal_of_a_replaced_controller_cannot_run_and_blocks_both_names() {
    with_occurrence_fixture(|tx, first, second, account, asset, _| {
        let policy = spec(BTreeMap::from([(first.clone(), 2), (second.clone(), 1)]), 3);
        let replaced = policy.account_id();
        assert_ne!(&replaced, account);
        let asset = AssetId::new(asset.definition().clone(), replaced.clone());
        let inner = payment(&asset, first);
        let hash = HashOf::new(&inner);
        let carried = carry_over(tx, &replaced, 0x93, &inner);
        let before = contract_state_rows(tx);
        for (nonce, id) in carried.nonces.into_iter().zip(carried.names) {
            // Nobody can act for an account that is not registered.
            let again = MultisigPropose::new(replaced.clone(), nonce, inner.clone(), None);
            let approval = MultisigApprove::new(replaced.clone(), id, hash);
            let cancellation = MultisigCancel::new(replaced.clone(), id, hash);
            for refusal in [
                execute_propose(tx, first, &again).unwrap_err(),
                execute_approve(tx, first, &approval).unwrap_err(),
                execute_cancel(tx, &replaced, &cancellation).unwrap_err(),
            ] {
                assert_eq!(
                    refusal,
                    ValidationFail::InstructionFailed(InstructionExecutionError::Find(
                        FindError::Account(replaced.clone())
                    ))
                );
            }
            // The account with the new controller finds no proposal under these names either.
            let approval = MultisigApprove::new(account.clone(), id, hash);
            let refusal = execute_approve(tx, first, &approval).unwrap_err();
            assert_eq!(refusal, invalid_proposal_binding());
        }
        assert_eq!(contract_state_rows(tx), before);
        let registration = MultisigRegister::new(replaced.clone(), None, policy);
        execute_register(tx, first, registration).unwrap();
        Mint::asset_quantity(20_u32, asset.clone())
            .execute(first, tx)
            .unwrap();
        refuse_every_act(tx, &replaced, first, &carried, &inner);
        assert!(holds(tx, &asset, 20));
        run_under_a_free_nonce(tx, &replaced, [first, second], &inner);
        assert!(holds(tx, &asset, 17));
    });
}

// Question 28. The members canceled it in the name of the account, without an approved proposal.
#[test]
fn a_carried_direct_cancellation_cannot_run_and_blocks_both_names() {
    with_occurrence_fixture(|tx, first, second, account, asset, _| {
        let inner = payment(asset, first);
        let hash = HashOf::new(&inner);
        let carried = carry_over(tx, account, 0x95, &inner);
        // This includes a second cancellation in the name of the account.
        refuse_every_act(tx, account, first, &carried, &inner);
        run_under_a_free_nonce(tx, account, [first, second], &inner);
        assert!(holds(tx, asset, 17));
        // An approved proposal that cancels it fails and closes nothing under this name.
        let cancel: Vec<InstructionBox> =
            vec![MultisigCancel::new(account.clone(), carried.names[0], hash).into()];
        let nonce = MultisigProposalNonce::new([0xa1; 32]).unwrap();
        let id = MultisigProposalId::derive(&tx.network_id, account, &nonce);
        let wrapper = MultisigPropose::new(account.clone(), nonce, cancel.clone(), None);
        execute_propose(tx, first, &wrapper).unwrap();
        let approval = MultisigApprove::new(account.clone(), id, HashOf::new(&cancel));
        assert_eq!(
            execute_approve(tx, second, &approval).unwrap_err(),
            invalid_proposal_binding()
        );
        let closed = multisig_proposal_terminal_state_key(account, &carried.names[0]);
        assert!(tx.world.smart_contract_state.get(&closed).is_none());
    });
}
