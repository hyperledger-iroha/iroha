//! Membership in a multisig and the authority to propose and approve come from its own
//! specification. Registration writes no role on a signatory, the domain owner or the
//! multisig account, and no role confers authority over a multisig.
use super::*;
use iroha_data_model::{
    account::AccountController,
    isi::{Grant, Revoke},
    prelude::Domain,
};
use iroha_executor_data_model::permission::role::CanManageRoles;

fn ed25519(seed: u32) -> (AccountId, KeyPair) {
    let mut bytes = vec![0x6d; 32];
    bytes[..4].copy_from_slice(&seed.to_le_bytes());
    let key = KeyPair::from_seed(bytes, Algorithm::Ed25519);
    (AccountId::new(key.public_key().clone()), key)
}

fn account_id(seed: u32) -> AccountId {
    ed25519(seed).0
}

fn weighted(signatories: &[(&AccountId, u8)], quorum: u16) -> MultisigSpec {
    spec(
        signatories
            .iter()
            .map(|(account, weight)| ((*account).clone(), *weight))
            .collect(),
        quorum,
    )
}

fn register(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    home: Option<&DomainId>,
    spec: &MultisigSpec,
) -> AccountId {
    let id = AccountId::new_multisig(multisig_policy_from_spec(spec).expect("policy"));
    execute_register(
        tx,
        authority,
        MultisigRegister::new(id.clone(), home.cloned(), spec.clone()),
    )
    .expect("register multisig");
    id
}

fn empty_proposal(account: &AccountId, nonce: u8) -> MultisigPropose {
    let instructions: Vec<InstructionBox> = Vec::new();
    MultisigPropose::new(
        account.clone(),
        MultisigProposalNonce::new([nonce; 32]).expect("nonzero nonce"),
        instructions,
        None,
    )
}

fn approval(tx: &StateTransaction<'_, '_>, proposal: &MultisigPropose) -> MultisigApprove {
    let instructions_hash = HashOf::new(&proposal.instructions);
    MultisigApprove::new(
        proposal.account.clone(),
        MultisigProposalId::derive(&tx.network_id, &proposal.account, &proposal.proposal_nonce),
        instructions_hash,
    )
}

fn refused(result: Result<(), ValidationFail>, message: &str) {
    assert!(
        matches!(&result, Err(ValidationFail::NotPermitted(reason)) if reason == message),
        "{result:?}"
    );
}

#[test]
fn domain_owner_can_neither_propose_nor_nudge_a_multisig_of_its_domain() {
    tx!(
        state,
        block,
        tx,
        World::new(),
        "multisig-domain-owner-authority"
    );
    let domain_id = DomainId::try_new("acme", "universal").unwrap();
    let owner = account_id(1);
    domain!(tx, owner, domain_id, "domain registration");
    account!(tx, owner, domain_id, owner, "register owner");
    let heavy = account_id(2);
    let light = account_id(3);
    let roles_before: Vec<RoleId> = tx.world.account_roles_iter(&owner).cloned().collect();
    let multisig = register(
        &mut tx,
        &owner,
        Some(&domain_id),
        &weighted(&[(&heavy, 2), (&light, 1)], 2),
    );
    assert_eq!(
        tx.world
            .account_roles_iter(&owner)
            .cloned()
            .collect::<Vec<_>>(),
        roles_before
    );
    refused(
        execute_propose(&mut tx, &owner, &empty_proposal(&multisig, 1)),
        "not qualified to propose multisig",
    );
    // A signatory whose weight alone meets the quorum proposes; any approval would execute.
    let proposal = empty_proposal(&multisig, 2);
    execute_propose(&mut tx, &heavy, &proposal).expect("a signatory proposes");
    let approve = approval(&tx, &proposal);
    refused(
        execute_approve(&mut tx, &owner, &approve),
        "not qualified to approve multisig",
    );
    let pending = proposal_state(&tx, &multisig, &approve.proposal_id)
        .expect("the refused approval left the proposal pending");
    assert_eq!(pending.approvals, BTreeSet::from([heavy.clone()]));
    tx.tx_call_hash = Some(tx.direct_execution_identity());
    execute_approve(&mut tx, &light, &approve).expect("a signatory's approval executes");
}

#[test]
fn a_role_named_for_a_multisig_confers_no_authority() {
    // The executor refusals below are checked after genesis, with a committed root scope.
    let state = runtime_state(
        World::new(),
        ChainId::from("multisig-inert-role-authority"),
        None,
    );
    let mut block = state.block(runtime_header(&state, 0));
    let mut tx = block.transaction_for_callback_testing();
    let domain_id = DomainId::try_new("acme", "universal").unwrap();
    let first = account_id(11);
    let second = account_id(12);
    let delegate = account_id(13);
    domain!(tx, first, domain_id, "domain registration");
    account!(tx, first, domain_id, first, "register first");
    account!(tx, first, domain_id, delegate, "register delegate");
    let multisig = register(
        &mut tx,
        &first,
        None,
        &weighted(&[(&first, 1), (&second, 1)], 2),
    );
    // A World of an earlier release may hold the multisig's marker role, and its owner may
    // grant it. The role stays an ordinary inert role and authorizes nothing.
    let inert: RoleId = format!("MULTISIG_SIGNATORY/domainless/{}", HashOf::new(&multisig))
        .parse()
        .unwrap();
    Register::role(Role::new(inert.clone(), multisig.clone()))
        .execute(&multisig, &mut tx)
        .expect("seed an inert marker role");
    Grant::account_role(inert.clone(), delegate.clone())
        .execute(&multisig, &mut tx)
        .expect("the role owner grants it");
    assert!(
        tx.world
            .account_roles_iter(&delegate)
            .any(|role| role == &inert)
    );
    refused(
        execute_propose(&mut tx, &delegate, &empty_proposal(&multisig, 3)),
        "not qualified to propose multisig",
    );
    let proposal = empty_proposal(&multisig, 4);
    execute_propose(&mut tx, &first, &proposal).expect("a signatory proposes");
    let approve = approval(&tx, &proposal);
    refused(
        execute_approve(&mut tx, &delegate, &approve),
        "not qualified to approve multisig",
    );
    // Nobody can create another role in the reserved namespace through the executor.
    let another: RoleId = format!("MULTISIG_SIGNATORY/domainless/{}", HashOf::new(&first))
        .parse()
        .unwrap();
    let register_reserved: InstructionBox =
        Register::role(Role::new(another.clone(), delegate.clone())).into();
    refused(
        Executor::Initial.execute_instruction(&mut tx, &delegate, &register_reserved),
        "reserved multisig role names may not be registered",
    );
    assert!(tx.world.roles.get(&another).is_none());
    // Nor grant an existing one further, while its holder may still release the assignment.
    let bystander = account_id(14);
    account!(tx, first, domain_id, bystander, "register bystander");
    let grant_inert: InstructionBox = Grant::account_role(inert.clone(), bystander.clone()).into();
    refused(
        Executor::Initial.execute_instruction(&mut tx, &delegate, &grant_inert),
        "reserved multisig role names may not be granted",
    );
    assert_eq!(tx.world.account_roles_iter(&bystander).count(), 0);
    let release: InstructionBox = Revoke::account_role(inert.clone(), delegate.clone()).into();
    Executor::Initial
        .execute_instruction(&mut tx, &delegate, &release)
        .expect("the holder revokes its own inert assignment");
    assert_eq!(tx.world.account_roles_iter(&delegate).count(), 0);
}

#[test]
fn a_parent_multisig_has_no_authority_over_a_signatory_that_became_a_multisig() {
    tx!(state, block, tx, World::new(), "multisig-parent-authority");
    let domain_id = DomainId::try_new("acme", "universal").unwrap();
    let (child_signer, _) = ed25519(21);
    let other = account_id(22);
    domain!(tx, child_signer, domain_id, "domain registration");
    account!(tx, child_signer, domain_id, child_signer, "register signer");
    let parent = register(
        &mut tx,
        &child_signer,
        None,
        &weighted(&[(&child_signer, 1), (&other, 1)], 1),
    );
    // The signatory replaces its own controller with a multisig policy.
    let (member, member_key) = ed25519(23);
    let (second_member, second_key) = ed25519(24);
    let policy = MultisigPolicy::new(
        1,
        vec![
            MultisigMember::new(member_key.public_key().clone(), 1).expect("member"),
            MultisigMember::new(second_key.public_key().clone(), 1).expect("member"),
        ],
    )
    .expect("policy");
    let child = replace_account_controller(
        &child_signer,
        &mut tx,
        &child_signer,
        AccountController::multisig(policy),
    )
    .expect("the signatory becomes a multisig");
    assert!(multisig_spec(&tx, &child).is_ok());
    refused(
        execute_propose(&mut tx, &parent, &empty_proposal(&child, 5)),
        "not qualified to propose multisig",
    );
    let proposal = empty_proposal(&child, 6);
    execute_propose(&mut tx, &member, &proposal).expect("a member of the child proposes");
    let approve = approval(&tx, &proposal);
    refused(
        execute_approve(&mut tx, &parent, &approve),
        "not qualified to approve multisig",
    );
    for holder in [&parent, &child, &member, &second_member, &other] {
        assert_eq!(tx.world.account_roles_iter(holder).count(), 0);
    }
}

#[test]
fn unsolicited_registrations_in_certified_blocks_leave_a_signatory_grantable() {
    let domain_id = DomainId::try_new("acme", "universal").unwrap();
    let (manager, manager_key) = ed25519(31);
    let (attacker, attacker_key) = ed25519(32);
    let victim = account_id(33);
    let mut world = World::with(
        [Domain::new(domain_id).build(&manager)],
        [
            Account::new(manager.clone()).build(&manager),
            Account::new(attacker.clone()).build(&attacker),
            Account::new(victim.clone()).build(&victim),
        ],
        [],
    );
    world.account_permissions.insert(
        manager.clone(),
        [Permission::from(CanManageRoles)].into_iter().collect(),
    );
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000))
        .expect("signed genesis applies");
    let submit =
        |chain: &mut CertifiedTestChain, key: &KeyPair, instructions: Vec<InstructionBox>| {
            let at = 1_000 + chain.height() * 1_000;
            let signed = chain.sign(key, instructions, at - 1);
            chain.commit_at(at, vec![signed]) == vec![true]
        };
    // Third-party registrations, each in its own certified block, name the victim as a
    // signatory as many times as an account has role slots. The victim signs nothing.
    for n in 0..64_u32 {
        let spec = weighted(&[(&victim, 1), (&account_id(1_000 + n), 1)], 1);
        let id = AccountId::new_multisig(multisig_policy_from_spec(&spec).expect("policy"));
        assert!(
            submit(
                &mut chain,
                &attacker_key,
                vec![InstructionBox::from(MultisigRegister::new(id, None, spec))],
            ),
            "registration {n} commits"
        );
    }
    // A role manager then grants the victim an ordinary role in the next certified block.
    let role: RoleId = "auditor".parse().unwrap();
    assert!(
        submit(
            &mut chain,
            &manager_key,
            vec![
                InstructionBox::from(Register::role(Role::new(role.clone(), manager.clone()))),
                InstructionBox::from(Grant::account_role(role.clone(), victim.clone())),
            ],
        ),
        "unsolicited registrations must not exhaust the victim's role slots"
    );
    let view = chain.state().view();
    assert_eq!(
        view.world()
            .account_roles_iter(&victim)
            .cloned()
            .collect::<Vec<_>>(),
        vec![role]
    );
    assert!(
        view.world()
            .roles()
            .iter()
            .all(|(id, _)| !id.name().as_ref().starts_with("MULTISIG_SIGNATORY"))
    );
}
