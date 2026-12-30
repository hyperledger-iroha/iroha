//! Constructor constness, field preservation, wire bytes and instruction conversions.

use super::*;
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::account::MultisigMember;

fn account(seed: u8) -> AccountId {
    AccountId::of(
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("fixture key")
            .public_key()
            .clone(),
    )
}

fn instructions() -> Vec<InstructionBox> {
    vec![CustomInstruction::new(json::Value::from("constructor fixture")).into()]
}

fn proposal() -> MultisigProposalValue {
    let network_id =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x49; 32])));
    let proposal_nonce = MultisigProposalNonce::new([0x71; 32]).expect("nonzero nonce");
    MultisigProposalValue {
        network_id,
        proposal_nonce,
        proposal_id: MultisigProposalId::derive(&network_id, &account(1), &proposal_nonce),
        transaction_ttl_ms: None,
        instructions: instructions(),
        proposed_at_ms: 11,
        expires_at_ms: 29,
        approvals: BTreeSet::from([account(2)]),
    }
}

fn assert_same<T>(actual: T, expected: T)
where
    T: std::fmt::Debug
        + PartialEq
        + norito::NoritoSerialize
        + for<'de> norito::NoritoDeserialize<'de>,
{
    assert_eq!(actual, expected);
    let bytes = norito::to_bytes(&actual).expect("encode constructor result");
    assert_eq!(
        bytes,
        norito::to_bytes(&expected).expect("encode named fields")
    );
    let decoded: T = norito::decode_from_bytes(&bytes).expect("decode constructor result");
    assert_eq!(decoded, expected);
}

macro_rules! assert_constructor {
    ($ty:ident { $($field:ident: $field_ty:ty = $value:expr),+ $(,)? }) => {{
        // Forwarding each owned field must remain valid in a const function.
        const fn construct($($field: $field_ty),+) -> $ty {
            $ty::new($($field),+)
        }
        let expected = $ty { $($field: $value),+ };
        let actual = construct($(expected.$field.clone()),+);
        assert_same(actual, expected);
    }};
}

#[test]
fn instruction_constructors_preserve_fields_and_const_api() {
    let proposal = proposal();
    let instructions_hash = HashOf::new(&proposal.instructions);
    for ttl in [None, NonZeroU64::new(u64::MAX)] {
        assert_constructor!(MultisigPropose {
            account: AccountId = account(1),
            proposal_nonce: MultisigProposalNonce = proposal.proposal_nonce,
            instructions: Vec<InstructionBox> = proposal.instructions.clone(),
            transaction_ttl_ms: Option<NonZeroU64> = ttl,
        });
    }
    assert_constructor!(MultisigApprove {
        account: AccountId = account(2),
        proposal_id: MultisigProposalId = proposal.proposal_id,
        instructions_hash: HashOf<Vec<InstructionBox>> = instructions_hash,
    });
    assert_constructor!(MultisigCancel {
        account: AccountId = account(3),
        proposal_id: MultisigProposalId = proposal.proposal_id,
        instructions_hash: HashOf<Vec<InstructionBox>> = instructions_hash,
    });
    assert_constructor!(MultisigInvalidateOutstanding {
        account: AccountId = account(4),
    });
}

#[test]
fn state_constructors_preserve_fields_and_const_api() {
    let proposal = proposal();
    let instructions_hash = HashOf::new(&proposal.instructions);
    let terminal = MultisigProposalTerminalState {
        multisig_account_id: account(1),
        proposal_id: proposal.proposal_id,
        instructions_hash,
        proposal: proposal.clone(),
        status: MultisigProposalTerminalStatus::Canceled,
        terminal_at_ms: u64::MAX,
    };
    assert_constructor!(MultisigProposalTerminalState {
        multisig_account_id: AccountId = terminal.multisig_account_id.clone(),
        proposal_id: MultisigProposalId = terminal.proposal_id,
        instructions_hash: HashOf<Vec<InstructionBox>> = terminal.instructions_hash,
        proposal: MultisigProposalValue = terminal.proposal.clone(),
        status: MultisigProposalTerminalStatus = terminal.status,
        terminal_at_ms: u64 = terminal.terminal_at_ms,
    });
    assert_constructor!(MultisigProposalTerminalExecutionStateV1 {
        terminal: MultisigProposalTerminalState = terminal,
        entrypoint_account_id: AccountId = account(2),
        terminal_block_height: u64 = 17,
        terminal_entrypoint_hash: [u8; 32] = [0x32; 32],
    });
    assert_constructor!(MultisigApprovalOutcomeV1 {
        entrypoint_account_id: AccountId = account(2),
        resolved_multisig_account_id: AccountId = account(3),
        proposal_id: MultisigProposalId = proposal.proposal_id,
        instructions_hash: HashOf<Vec<InstructionBox>> = instructions_hash,
        status: MultisigApprovalOutcomeStatusV1 = MultisigApprovalOutcomeStatusV1::NotExecuted,
        block_height: u64 = 23,
        entrypoint_hash: [u8; 32] = [0x64; 32],
    });
}

#[test]
fn spec_constructor_preserves_policy_and_ttl() {
    assert_constructor!(MultisigSpec {
        policy: MultisigPolicy = policy(u16::MAX, &[(1, u16::MAX), (2, 1)]),
        transaction_ttl_ms: NonZeroU64 = NonZeroU64::new(u64::MAX).expect("nonzero TTL"),
    });
}

fn assert_conversion<T>(value: T, expected: MultisigInstructionBox)
where
    T: Clone + Into<MultisigInstructionBox> + Into<InstructionBox>,
{
    let actual: MultisigInstructionBox = value.clone().into();
    assert_same(actual.clone(), expected.clone());
    assert_eq!(
        json::to_json(&actual).expect("serialize converted instruction"),
        json::to_json(&expected).expect("serialize named variant"),
    );
    let instruction: InstructionBox = value.into();
    assert_eq!(
        MultisigInstructionBox::try_from(&instruction).expect("decode custom instruction"),
        expected,
    );
}

#[test]
fn instruction_conversions_preserve_all_five_variants_and_custom_payloads() {
    let proposal = proposal();
    let instructions_hash = HashOf::new(&proposal.instructions);
    let register = MultisigRegister::new(
        account(1),
        None,
        MultisigSpec::new(
            policy(1, &[(2, 1)]),
            NonZeroU64::new(100).expect("nonzero TTL"),
        ),
    );
    assert_conversion(register.clone(), MultisigInstructionBox::Register(register));
    let propose = MultisigPropose::new(
        account(1),
        proposal.proposal_nonce,
        proposal.instructions,
        None,
    );
    assert_conversion(propose.clone(), MultisigInstructionBox::Propose(propose));
    let approve = MultisigApprove::new(account(2), proposal.proposal_id, instructions_hash);
    assert_conversion(approve.clone(), MultisigInstructionBox::Approve(approve));
    let cancel = MultisigCancel::new(account(3), proposal.proposal_id, instructions_hash);
    assert_conversion(cancel.clone(), MultisigInstructionBox::Cancel(cancel));
    let invalidate = MultisigInvalidateOutstanding::new(account(4));
    assert_conversion(
        invalidate.clone(),
        MultisigInstructionBox::InvalidateOutstanding(invalidate),
    );
}

fn key(seed: u8) -> iroha_crypto::PublicKey {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("fixture key")
        .public_key()
        .clone()
}

fn policy(threshold: u16, members: &[(u8, u16)]) -> MultisigPolicy {
    MultisigPolicy::new(
        threshold,
        members
            .iter()
            .map(|(seed, weight)| MultisigMember::new(key(*seed), *weight).expect("member"))
            .collect(),
    )
    .expect("policy")
}

#[test]
fn spec_identity_is_the_commitment_of_its_policy() {
    let ttl = NonZeroU64::new(5).expect("nonzero TTL");
    let expected = policy(2, &[(1, 2), (2, 1)]);
    let spec = MultisigSpec::new(expected.clone(), ttl);
    assert_eq!(spec.policy(), &expected);
    assert_eq!(spec.account_id(), AccountId::new_multisig(expected));
    assert_eq!(
        spec.member_accounts(),
        BTreeMap::from([(AccountId::new(key(1)), 2), (AccountId::new(key(2)), 1)])
    );
    let heavy = MultisigSpec::new(policy(3, &[(4, 1), (5, 2), (6, 256)]), ttl);
    assert_eq!(
        heavy.member_accounts().get(&AccountId::new(key(6))),
        Some(&256)
    );
    assert_eq!(heavy.policy().threshold(), 3);
}

/// A policy member is a key, so no member can be a multisig (or any non-key) account: the
/// type admits none, and a specification naming one does not decode. This replaces the
/// executor's runtime refusal of nested signatories (`specs/account_id_commitment.md`
/// section 7.3).
#[test]
fn spec_with_a_member_that_is_not_a_key_does_not_decode() {
    let ttl = NonZeroU64::new(60_000).expect("nonzero TTL");
    let inner = MultisigSpec::new(policy(1, &[(7, 1)]), ttl);
    let outer = MultisigSpec::new(policy(2, &[(8, 1), (9, 1)]), ttl);
    let encoded = json::to_json(&outer).expect("serialize specification");
    assert_eq!(
        json::from_str::<MultisigSpec>(&encoded).expect("untampered specification decodes"),
        outer
    );
    let member_key = key(8).to_string();
    assert!(
        encoded.contains(&member_key),
        "the fixture names the member's key"
    );
    for not_a_key in [inner.account_id().to_string(), "not-a-key".to_owned()] {
        let tampered = encoded.replace(&member_key, &not_a_key);
        assert!(
            json::from_str::<MultisigSpec>(&tampered).is_err(),
            "a member `{not_a_key}` that is not a key must not decode"
        );
        assert!(
            json::from_str::<MultisigRegister>(&format!(
                "{{\"account\":\"{}\",\"home_domain\":null,\"spec\":{tampered}}}",
                outer.account_id()
            ))
            .is_err(),
            "a registration whose policy names a non-key member must not decode"
        );
    }
    // The binary form carries the same member type: its canonical decode re-validates
    // every member key.
    let bytes = norito::codec::Encode::encode(&outer);
    assert_eq!(
        <MultisigSpec as norito::codec::DecodeAll>::decode_all(&mut bytes.as_slice())
            .expect("canonical specification decodes"),
        outer
    );
}
