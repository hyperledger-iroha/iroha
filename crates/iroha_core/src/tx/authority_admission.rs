//! Narrow authority-shape exceptions used during transaction admission.

use iroha_data_model::{
    Registrable,
    account::{Account, AccountId},
    isi::InstructionBox,
    runtime::definition::RootSelectionV1,
    transaction::Executable,
};
use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;

fn instruction_self_registers_authority(
    instruction: &InstructionBox,
    authority: &AccountId,
) -> bool {
    let maybe_registration = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::Register<Account>>()
        .map(iroha_data_model::isi::Register::object)
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::RegisterBox>()
                .and_then(|register| match register {
                    iroha_data_model::isi::RegisterBox::Account(register) => {
                        Some(register.object())
                    }
                    _ => None,
                })
        });
    let Some(registration) = maybe_registration else {
        return false;
    };
    registration.clone().build(authority).id == *authority
}

/// Return whether the executable's first instruction registers its exact authority.
///
/// Exact self-registration is one permitted shape for entering admission before the authority
/// exists in world state. Keeping this recognition in Core lets
/// pre-admission services, such as fee quoting, apply the same instruction-shape rule.
#[must_use]
pub fn executable_self_registers_authority(executable: &Executable, authority: &AccountId) -> bool {
    match executable {
        Executable::Instructions(instructions) => {
            let Some((first, _rest)) = instructions.split_first() else {
                return false;
            };
            instruction_self_registers_authority(first, authority)
        }
        Executable::ContractCall(_)
        | Executable::Batch(_)
        | Executable::IvmProved(_)
        | Executable::Ivm(_) => false,
    }
}

/// Return whether admission may accept an authority that is absent from world state.
///
/// This includes exact first-instruction account self-registration, the existing multisig
/// proposal envelope path, whose authorisation is established from multisig membership rather
/// than a materialised authority account, and the SCCP rules of
/// [`crate::smartcontracts::isi::sccp::admission::allows_unregistered_authority`]: a keeper
/// advance or sole forgery-evidence submission from any authority (`specs/sccp.md` §4.19).
#[must_use]
pub fn allows_unregistered_authority(executable: &Executable, authority: &AccountId) -> bool {
    allows_unregistered_authority_with_selection(
        executable,
        authority,
        &crate::runtime::release_catalog()
            .expect("compiled release catalog")
            .baseline,
    )
}

/// Apply authority-shape exceptions using the committed runtime's payload grammar.
#[must_use]
pub fn allows_unregistered_authority_with_selection(
    executable: &Executable,
    authority: &AccountId,
    selection: &RootSelectionV1,
) -> bool {
    executable_self_registers_authority(executable, authority)
        || (crate::smartcontracts::isi::sccp::keepalive::is_standalone(executable)
            && authority.single_key_algorithm() == Ok(iroha_crypto::Algorithm::Ed25519))
        || matches!(
            executable,
            Executable::Instructions(instructions)
                if instructions_allow_multisig_envelope_authority_with_selection(instructions, selection)
        )
        || crate::smartcontracts::isi::sccp::admission::allows_unregistered_authority(executable)
}

/// Recognize the frozen baseline grammar when no committed State is available.
#[cfg(test)]
pub fn instructions_allow_multisig_envelope_authority(instructions: &[InstructionBox]) -> bool {
    instructions_allow_multisig_envelope_authority_with_selection(
        instructions,
        &crate::runtime::release_catalog()
            .expect("compiled release catalog")
            .baseline,
    )
}

/// Recognize multisig envelopes under the committed selection, including successor proposals.
pub fn instructions_allow_multisig_envelope_authority_with_selection(
    instructions: &[InstructionBox],
    selection: &RootSelectionV1,
) -> bool {
    !instructions.is_empty()
        && instructions.iter().all(|instruction| {
            matches!(
                crate::runtime::ironwood::admission::multisig_instruction(instruction, selection),
                Ok(MultisigInstructionBox::Propose(_)
                    | MultisigInstructionBox::Approve(_)
                    | MultisigInstructionBox::Cancel(_))
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};

    #[test]
    fn ironwood_opaque_proposal_authority_uses_the_selected_decoder() {
        use iroha_executor_data_model::isi::multisig::{MultisigProposalNonce, MultisigPropose};
        let catalog = crate::runtime::release_catalog().unwrap();
        let (old, new, _) = crate::runtime::catalog::tests::privacy_resolution_instructions();
        for (instruction, baseline_accepts) in [(old, true), (new, false)] {
            let proposal: InstructionBox = MultisigPropose::new(
                iroha_test_samples::ALICE_ID.clone(),
                MultisigProposalNonce::new([0x93; 32]).unwrap(),
                vec![instruction],
                None,
            )
            .into();
            let values = vec![proposal];
            assert_eq!(
                instructions_allow_multisig_envelope_authority(&values),
                baseline_accepts
            );
            assert_eq!(
                instructions_allow_multisig_envelope_authority_with_selection(
                    &values,
                    &catalog.baseline
                ),
                baseline_accepts
            );
            assert!(
                instructions_allow_multisig_envelope_authority_with_selection(
                    &values,
                    &catalog.ironwood.as_ref().unwrap().selection
                )
            );
        }
    }

    fn account(seed: u8) -> AccountId {
        let key_pair =
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("deterministic seed");
        AccountId::new(key_pair.public_key().clone())
    }

    #[test]
    fn only_the_listed_shapes_admit_an_absent_authority() {
        let authority = account(1);
        let self_registration = Executable::Instructions(
            vec![InstructionBox::from(
                iroha_data_model::isi::Register::account(Account::new(authority.clone())),
            )]
            .into(),
        );
        assert!(allows_unregistered_authority(
            &self_registration,
            &authority
        ));
        assert!(!allows_unregistered_authority(
            &self_registration,
            &account(2)
        ));
        let log = Executable::Instructions(
            vec![InstructionBox::from(iroha_data_model::isi::Log::new(
                iroha_data_model::Level::INFO,
                "not a registration".to_owned(),
            ))]
            .into(),
        );
        assert!(!allows_unregistered_authority(&log, &authority));
    }

    #[test]
    fn a_standalone_keepalive_admits_only_an_absent_ed25519_authority() {
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};
        let keepalive = Executable::Instructions(
            vec![InstructionBox::from(
                iroha_data_model::isi::chain::Keepalive {},
            )]
            .into(),
        );
        assert!(allows_unregistered_authority(&keepalive, &account(1)));
        let secp256k1 =
            KeyPair::try_from_seed(vec![2; 32], Algorithm::Secp256k1).expect("deterministic seed");
        assert!(!allows_unregistered_authority(
            &keepalive,
            &AccountId::new(secp256k1.public_key().clone())
        ));
        let ed25519 =
            KeyPair::try_from_seed(vec![3; 32], Algorithm::Ed25519).expect("deterministic seed");
        let multisig = AccountId::new_multisig(
            MultisigPolicy::new(
                1,
                vec![MultisigMember::new(ed25519.public_key().clone(), 1).expect("member")],
            )
            .expect("policy"),
        );
        assert!(!allows_unregistered_authority(&keepalive, &multisig));
    }

    #[test]
    fn a_keeper_advance_admits_any_absent_authority() {
        use iroha_data_model::{bridge::SccpNetworkV1, isi::sccp::AdvanceSccpLightClientV1};
        use iroha_sccp::light_client::{
            ethereum::{EthereumHeaderSegmentV1, EthereumLcAdvanceV1},
            proof::{SccpLcAdvanceV1, SccpLcSegmentV1},
        };
        let executable = |advance: SccpLcAdvanceV1| {
            Executable::Instructions(
                vec![InstructionBox::from(AdvanceSccpLightClientV1 {
                    network: SccpNetworkV1::EthereumMainnet,
                    expected_state_hash: None,
                    advance: advance.to_bytes().expect("bounded advance"),
                })]
                .into(),
            )
        };
        let advance = executable(SccpLcAdvanceV1::Ethereum(EthereumLcAdvanceV1 {
            updates: Vec::new(),
        }));
        for seed in [1, 2] {
            assert!(allows_unregistered_authority(&advance, &account(seed)));
        }
        let backfill = executable(SccpLcAdvanceV1::Backfill {
            segment: SccpLcSegmentV1::Ethereum(EthereumHeaderSegmentV1 {
                headers: Vec::new(),
            }),
        });
        assert!(
            !allows_unregistered_authority(&backfill, &account(1)),
            "a Backfill pays the ordinary fee, so its authority must exist"
        );
    }
}
