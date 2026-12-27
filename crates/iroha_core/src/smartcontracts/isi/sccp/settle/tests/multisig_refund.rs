//! Refunds to a multisig sender without an account row (`specs/sccp.md` §4.16, ruling R2 of
//! `specs/account_id_commitment.md` §7.1): the sender is re-registered from the controller
//! record it kept. What still strands stays recoverable through `ReleaseStranded`.

use super::*;
use iroha_data_model::{
    account::{
        AccountController, MultisigMember, MultisigPolicy, NewAccount,
        protocol_domains::BOND_VAULT,
        rekey::{AccountAlias, AccountRekeyRecord},
    },
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    isi::{AddSignatory, Register, Unregister},
};

/// The settlement fixture with a committed staking policy, which `Unregister<Account>` reads
/// to check that the account holds no staking role.
fn refund_state() -> State {
    let mut state = state();
    state
        .world
        .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
            crate::smartcontracts::isi::domain::monetary_test_support::staking()
                .into_custom_parameter()
                .expect("explicit staking policy"),
        ))
        .expect("retain the staking policy");
    state
}

/// A one-of-n policy of the deterministic keys `members`.
fn policy(members: &[(u8, Algorithm)]) -> MultisigPolicy {
    MultisigPolicy::new(
        1,
        members
            .iter()
            .map(|(seed, algorithm)| {
                let key = KeyPair::try_from_seed(vec![*seed; 32], *algorithm).expect("seed");
                MultisigMember::new(key.public_key().clone(), 1).expect("member")
            })
            .collect(),
    )
    .expect("policy")
}

/// Register the multisig account of `policy` with its controller and return its ID and
/// record.
fn register_multisig(
    stx: &mut StateTransaction<'_, '_>,
    policy: MultisigPolicy,
) -> (AccountId, AccountController) {
    let controller = AccountController::multisig(policy);
    let account = controller.account_id().expect("fixture controller commits");
    Register::account(
        NewAccount::with_revealed_controller(controller.clone())
            .expect("fixture controller commits"),
    )
    .execute(&holder(), stx)
    .expect("register the multisig sender with its policy");
    assert_eq!(stx.world.account_controller(&account), Some(&controller));
    (account, controller)
}

/// Remove the row of `account`; its controller record stays (§7.1).
fn unregister(stx: &mut StateTransaction<'_, '_>, account: &AccountId) {
    Unregister::account(account.clone())
        .execute(&holder(), stx)
        .expect("unregister the sender");
    assert!(stx.world.account(account).is_err());
    assert!(
        stx.world.account_controller(account).is_some(),
        "the record is kept"
    );
}

fn refund(stx: &mut StateTransaction<'_, '_>, nonce: u64) -> Result<(), Error> {
    execute_settle(SettleSccpV1::refund(ETH, 1, nonce), &holder(), stx)
}

fn registered_event(
    stx: &StateTransaction<'_, '_>,
    account: &AccountId,
    message: [u8; 32],
) -> bool {
    sccp_events(stx).iter().any(|event| {
        matches!(
            event,
            SccpEvent::RecipientRegistered(registered)
                if &registered.account == account && registered.message_id == Some(message)
        )
    })
}

/// r1 and r5: a multisig sender unregistered after sending is left pending by the void, which
/// never releases a multisig sender inline, and `SettleSccpV1::Refund` re-registers it from
/// its kept record and credits it. The registration writes no record, charges no record gas
/// and counts toward no creation quota: the quota is already used up here.
#[test]
fn a_refund_re_registers_an_unregistered_multisig_sender_from_its_record() {
    let state = refund_state();
    let mut block = state.block(header(5));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"multisig-refund-row"));
    install(&mut stx);
    let (multisig, record) = register_multisig(
        &mut stx,
        policy(&[(0x61, Algorithm::Ed25519), (0x62, Algorithm::Ed25519)]),
    );
    let message = seed_outbound(&mut stx, ETH, 0, &multisig, ONE_XOR);
    unregister(&mut stx, &multisig);
    void_expired(&mut stx, ETH, 0).expect("void");
    assert!(outbound_status(&stx, &message).is_refund_pending());
    assert!(
        stx.world.account(&multisig).is_err(),
        "nothing was registered"
    );
    assert_eq!(voided_events(&stx), vec![(0, true)]);
    stx.implicit_account_creations_in_tx = u32::MAX;
    refund(&mut stx, 0).expect("refund");
    assert!(matches!(
        outbound_status(&stx, &message),
        SccpOutboundStatusV1::Refunded(_)
    ));
    assert!(stx.world.account(&multisig).is_ok(), "re-registered");
    assert!(registered_event(&stx, &multisig, message));
    assert_eq!(xor_balance(&*stx.world, &multisig), ONE_XOR);
    assert_eq!(stx.world.account_controller(&multisig), Some(&record));
    assert_eq!(stx.execution_fee_controller_record_gas(), 0);
    assert_eq!(stx.implicit_account_creations_in_tx, u32::MAX);
    assert_eq!(liability(&stx, ETH, 1), 0);
    assert_escrow_invariant(&*stx.world, "after the multisig refund");
    assert_pending_counts(&stx, "after the multisig refund");
}

/// r2: a multisig sender without an alias, rekeyed by `AddSignatory` after sending, is
/// refunded under its old ID and policy; the live ID is untouched.
#[test]
fn a_refund_re_registers_a_rekeyed_multisig_sender_under_its_old_policy() {
    use crate::smartcontracts::isi::multisig::{
        execute_multisig_instruction, policy_with_signatory,
    };
    use iroha_executor_data_model::isi::multisig::{
        MultisigInstructionBox, MultisigRegister, MultisigSpec,
    };

    let state = refund_state();
    let mut block = state.block(header(5));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"multisig-refund-rekey"));
    install(&mut stx);
    let old_policy = policy(&[(0x63, Algorithm::Ed25519), (0x64, Algorithm::Ed25519)]);
    let spec = MultisigSpec::new(
        old_policy.clone(),
        core::num::NonZeroU64::new(60_000).expect("TTL"),
    );
    let old = spec.account_id();
    execute_multisig_instruction(
        &mut stx,
        &holder(),
        MultisigInstructionBox::Register(MultisigRegister::from_spec(
            None::<iroha_model_base::domain::DomainId>,
            spec,
        )),
    )
    .expect("register the multisig sender");
    let old_record = stx.world.account_controller(&old).cloned().expect("record");
    let message = seed_outbound(&mut stx, ETH, 0, &old, ONE_XOR);
    let added = KeyPair::try_from_seed(vec![0x65; 32], Algorithm::Ed25519)
        .expect("seed")
        .public_key()
        .clone();
    let live = AccountId::new_multisig(
        policy_with_signatory(&old_policy, added.clone()).expect("rekeyed policy"),
    );
    AddSignatory::new(old.clone(), added)
        .execute(&holder(), &mut stx)
        .expect("rekey");
    assert!(stx.world.account(&old).is_err(), "the rekey moved the row");
    assert!(stx.world.account(&live).is_ok());
    let live_record = stx
        .world
        .account_controller(&live)
        .cloned()
        .expect("record");
    void_expired(&mut stx, ETH, 0).expect("void");
    assert!(outbound_status(&stx, &message).is_refund_pending());
    refund(&mut stx, 0).expect("refund");
    assert!(matches!(
        outbound_status(&stx, &message),
        SccpOutboundStatusV1::Refunded(_)
    ));
    assert!(registered_event(&stx, &old, message));
    assert_eq!(xor_balance(&*stx.world, &old), ONE_XOR);
    assert_eq!(stx.world.account_controller(&old), Some(&old_record));
    assert!(stx.world.account(&live).is_ok());
    assert_eq!(
        xor_balance(&*stx.world, &live),
        0,
        "the live ID is untouched"
    );
    assert_eq!(stx.world.account_controller(&live), Some(&live_record));
    assert_escrow_invariant(&*stx.world, "after the rekeyed refund");
    assert_pending_counts(&stx, "after the rekeyed refund");
}

/// r3, r4 and what still strands: a retired rekey predecessor of an aliased multisig account
/// (r3), a multisig sender with a member algorithm the committed policy no longer admits
/// (r4), an unregistered protocol account and the escrow strand. Each is recoverable through
/// `ReleaseStranded`, here to the predecessor's live ID. An unregistered multisig sender
/// whose algorithms are still admitted is refunded (the control).
#[test]
fn refunds_strand_retired_predecessors_refused_algorithms_protocol_accounts_and_escrow() {
    let mut state = refund_state();
    // r4: the committed policy no longer admits Secp256k1 when the refund runs. Execution
    // reads the policy committed before the block, so it is set before the block opens.
    state
        .world
        .set_parameter_for_testing(
            CryptoAdmissionPolicyV1::new(
                Algorithm::ALL
                    .iter()
                    .copied()
                    .filter(|algorithm| *algorithm != Algorithm::Secp256k1)
                    .collect(),
            )
            .expect("policy")
            .into_parameter()
            .expect("parameter"),
        )
        .expect("remove Secp256k1 from the committed policy");
    let mut block = state.block(header(5));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"multisig-refund-strand"));
    install(&mut stx);
    // r3: the sender's ID is the retired predecessor of an aliased account.
    let (predecessor, _) = register_multisig(
        &mut stx,
        policy(&[(0x66, Algorithm::Ed25519), (0x67, Algorithm::Ed25519)]),
    );
    let (live, _) = register_multisig(
        &mut stx,
        policy(&[(0x66, Algorithm::Ed25519), (0x68, Algorithm::Ed25519)]),
    );
    // r4: a sender registered while Secp256k1 was admitted and unregistered since; only
    // its record remains, as written then (the current policy would refuse the write).
    let refused_controller = AccountController::multisig(policy(&[
        (0x69, Algorithm::Ed25519),
        (0x6a, Algorithm::Secp256k1),
    ]));
    let refused = refused_controller
        .account_id()
        .expect("fixture controller commits");
    stx.world
        .account_controllers
        .insert(refused.clone(), refused_controller);
    let (control, _) = register_multisig(
        &mut stx,
        policy(&[(0x6b, Algorithm::Ed25519), (0x6c, Algorithm::Ed25519)]),
    );
    let protocol = AccountId::protocol(BOND_VAULT, &[b"sccp-refund-strand"]);
    let escrow = escrow_of(&stx, ETH);
    let senders = [&predecessor, &refused, &control, &protocol, &escrow];
    let messages: Vec<[u8; 32]> = senders
        .iter()
        .zip(0_u64..)
        .map(|(sender, nonce)| seed_unfunded(&mut stx, ETH, nonce, sender, ONE_XOR))
        .collect();
    fund(&mut stx, ETH, 1, 5 * ONE_XOR);
    for sender in [&predecessor, &control] {
        unregister(&mut stx, sender);
    }
    let alias = AccountAlias::new(
        "treasury".parse().expect("label"),
        None,
        iroha_model_base::topology::DataSpaceId::UNIVERSAL,
    );
    let history = AccountRekeyRecord::new(alias, predecessor.clone())
        .repoint_for_account_id_rekey(live.clone())
        .expect("rekey history");
    stx.world.replace_account_rekey_record_for_testing(history);
    assert_eq!(
        recipients::classify_refund_sender(&stx, refused.clone()).expect("classify"),
        SccpRecipientClassV1::Uncreditable {
            account: refused.clone(),
            reason: SccpBounceReasonV1::InadmissibleController,
        }
    );
    void_frozen(&mut stx, ETH, 0, 5).expect("void");
    for (nonce, message) in (0_u64..).zip(&messages) {
        if outbound_status(&stx, message).is_refund_pending() {
            refund(&mut stx, nonce).expect("refund");
        }
    }
    let status = |index: usize| outbound_status(&stx, &messages[index]);
    for index in [0, 1, 3, 4] {
        assert!(
            matches!(status(index), SccpOutboundStatusV1::Stranded(_)),
            "sender {index} strands: {:?}",
            status(index)
        );
    }
    assert!(matches!(status(2), SccpOutboundStatusV1::Refunded(_)));
    assert_eq!(xor_balance(&*stx.world, &control), ONE_XOR);
    for sender in [&predecessor, &refused, &protocol] {
        assert!(stx.world.account(sender).is_err(), "never registered");
    }
    assert_eq!(stranded(&stx, ETH), 4 * ONE_XOR);
    let network_id = *stx.network_id();
    governance::enact(
        &mut stx,
        [0x41; 32],
        [0x43; 32],
        iroha_data_model::governance::GovernanceAnchorV1 {
            height: 1,
            position: 0,
            timestamp_ms: 1,
        },
        &SccpGovernanceProposalV1 {
            network_id,
            base_revisions: Vec::new(),
            actions: vec![SccpGovernanceActionV1::ReleaseStranded(
                SccpReleaseStrandedActionV1 {
                    network: ETH,
                    amount: 4 * ONE_XOR,
                    recipient: live.clone(),
                    memo: "recovered refunds".to_owned(),
                },
            )],
        },
    )
    .expect("release the stranded refunds");
    assert_eq!(xor_balance(&*stx.world, &live), 4 * ONE_XOR);
    assert_eq!(stranded(&stx, ETH), 0);
    assert_escrow_invariant(&*stx.world, "after the release");
    assert_pending_counts(&stx, "after the release");
}
