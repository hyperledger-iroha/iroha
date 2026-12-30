//! Narrow authority-shape exceptions used during transaction admission.

use iroha_data_model::{
    Registrable,
    account::{Account, AccountId},
    isi::InstructionBox,
    runtime::definition::RootSelectionV1,
    transaction::Executable,
};
use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;

use crate::execution_attempt::{ExecutionAttemptError, ExecutionDeferred};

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
///
/// # Errors
/// Returns the deferral of a local refusal while the multisig envelope is parsed.
pub fn allows_unregistered_authority(
    executable: &Executable,
    authority: &AccountId,
) -> Result<bool, ExecutionDeferred> {
    allows_unregistered_authority_with_selection(
        executable,
        authority,
        &crate::runtime::release_catalog()
            .expect("compiled release catalog")
            .baseline,
    )
}

/// Apply authority-shape exceptions using the committed runtime's payload grammar.
///
/// The shapes that need no decode are checked first, so only an answer that depends on the
/// multisig envelope parse can defer.
///
/// # Errors
/// Returns the deferral of a local refusal while the multisig envelope is parsed.
pub fn allows_unregistered_authority_with_selection(
    executable: &Executable,
    authority: &AccountId,
    selection: &RootSelectionV1,
) -> Result<bool, ExecutionDeferred> {
    if executable_self_registers_authority(executable, authority)
        || (crate::smartcontracts::isi::sccp::keepalive::is_standalone(executable)
            && authority.single_key_algorithm() == Ok(iroha_crypto::Algorithm::Ed25519))
        || crate::smartcontracts::isi::sccp::admission::allows_unregistered_authority(executable)
    {
        return Ok(true);
    }
    match executable {
        Executable::Instructions(instructions) => {
            instructions_allow_multisig_envelope_authority_with_selection(instructions, selection)
        }
        Executable::ContractCall(_)
        | Executable::Batch(_)
        | Executable::IvmProved(_)
        | Executable::Ivm(_) => Ok(false),
    }
}

/// Recognize the frozen baseline grammar when no committed State is available.
#[cfg(test)]
pub fn instructions_allow_multisig_envelope_authority(
    instructions: &[InstructionBox],
) -> Result<bool, ExecutionDeferred> {
    instructions_allow_multisig_envelope_authority_with_selection(
        instructions,
        &crate::runtime::release_catalog()
            .expect("compiled release catalog")
            .baseline,
    )
}

/// Recognize multisig envelopes under the committed selection, including successor proposals.
///
/// # Errors
/// Returns the deferral of a local refusal while an envelope is parsed: this node has no answer,
/// so it must not reject the transaction as an ordinary unregistered or direct signer.
pub fn instructions_allow_multisig_envelope_authority_with_selection(
    instructions: &[InstructionBox],
    selection: &RootSelectionV1,
) -> Result<bool, ExecutionDeferred> {
    if instructions.is_empty() {
        return Ok(false);
    }
    for instruction in instructions {
        if !matches!(
            multisig_envelope_attempt(instruction, selection)?,
            Some(
                MultisigInstructionBox::Propose(_)
                    | MultisigInstructionBox::Approve(_)
                    | MultisigInstructionBox::Cancel(_)
            )
        ) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Parse one custom multisig instruction and classify its failure under one observer that
/// covers the whole parse.
///
/// The observer encloses the custom JSON, the nested instruction envelopes and the
/// classification. A refusal by a limit the parse installed itself (a nested frame's own
/// canonical limits, or the budget of the frame that carries a tolerant envelope) is a completed
/// rejection, while the allocator or a node-local scope enclosing the call defers. A parse
/// classified after its observers have closed cannot tell a nested tolerant envelope's local
/// refusal from a verdict, so every admission and execution path that parses a custom multisig
/// instruction uses this function.
///
/// # Errors
/// `Deferred` for a local refusal. `Rejected` with the original error when the instruction is
/// not a multisig instruction under `selection`, which is the same answer on every node.
pub(crate) fn multisig_instruction_attempt(
    instruction: &InstructionBox,
    selection: &RootSelectionV1,
) -> Result<MultisigInstructionBox, ExecutionAttemptError<norito::Error>> {
    let observed = norito::core::classify_decode_attempt(|| {
        Ok::<_, norito::Error>(
            crate::runtime::ironwood::admission::multisig_instruction(instruction, selection)
                .map_err(|error| {
                    crate::smartcontracts::isi::multisig::multisig_instruction_decode_attempt(
                        error,
                        std::convert::identity,
                    )
                }),
        )
    });
    match observed {
        Ok(outcome) => outcome,
        // The closure never fails; keep the observer's own classification if it ever does.
        Err(attempt) => Err(crate::execution_attempt::canonical_decode_attempt_error(
            attempt,
            norito::core::DecodeAttemptError::into_error,
        )),
    }
}

/// Recognize one multisig envelope with [`multisig_instruction_attempt`].
///
/// `Ok(None)` means the instruction is not a multisig envelope on any node.
///
/// # Errors
/// Returns the deferral of a local refusal.
pub(crate) fn multisig_envelope_attempt(
    instruction: &InstructionBox,
    selection: &RootSelectionV1,
) -> Result<Option<MultisigInstructionBox>, ExecutionDeferred> {
    match multisig_instruction_attempt(instruction, selection) {
        Ok(multisig) => Ok(Some(multisig)),
        Err(ExecutionAttemptError::Deferred(reason)) => Err(reason),
        Err(ExecutionAttemptError::Rejected(_)) => Ok(None),
    }
}

/// Fixtures shared by the regressions of every multisig parse site (B15).
#[cfg(test)]
pub(crate) mod parse_fixtures {
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::{
        account::AccountId,
        isi::{
            InstructionBox, OpaqueInstructionV1, account_signing_key::SetAccountSigningKeyV1,
            runtime_carrier::StageRuntimeCarrierArtifactV1,
        },
    };
    use iroha_executor_data_model::isi::multisig::{MultisigProposalNonce, MultisigPropose};

    /// A tolerant instruction (an addition after the frozen baseline). Its envelope decodes
    /// under its own observer, which closes before the caller classifies a refusal (review F4).
    pub(crate) fn tolerant_instruction() -> InstructionBox {
        let key = KeyPair::try_from_seed(vec![8; 32], Algorithm::Ed25519).expect("seed");
        let account = AccountId::new(
            KeyPair::try_from_seed(vec![9; 32], Algorithm::Ed25519)
                .expect("seed")
                .public_key()
                .clone(),
        );
        SetAccountSigningKeyV1::install(account, key.public_key().clone()).into()
    }

    /// A proposal by `account` carrying `instructions`.
    pub(crate) fn proposal(
        account: AccountId,
        instructions: Vec<InstructionBox>,
    ) -> InstructionBox {
        MultisigPropose::new(
            account,
            MultisigProposalNonce::new([0x15; 32]).unwrap(),
            instructions,
            None,
        )
        .into()
    }

    /// Run `attempt` under a node-local scope whose allocation ceiling is `ceiling` bytes.
    pub(crate) fn within<R>(ceiling: usize, attempt: impl FnOnce() -> R) -> R {
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, ceiling, usize::MAX),
            attempt,
        )
    }

    /// The allocation ceilings a sweep tries: every byte to 4 KiB, then steps of 1/64. A refusal
    /// inside a small nested frame is a window a few bytes wide, so a site that decodes other
    /// input in the same scope before its parse needs its own dense range (see the private-root
    /// review's test).
    pub(crate) fn ceilings() -> impl Iterator<Item = usize> {
        std::iter::successors(Some(0_usize), |ceiling| {
            Some(ceiling + if *ceiling < 4096 { 1 } else { ceiling / 64 })
        })
        .take_while(|ceiling| *ceiling < 1 << 30)
    }

    /// A `StageRuntimeCarrierArtifactV1` frame whose code length prefix declares `declared`
    /// bytes, while the frame holds `CODE` of them, and the instruction frame that carries it.
    fn declared_code_frames(declared: u64) -> (Vec<u8>, Vec<u8>) {
        const CODE: usize = 16_384;
        let honest = norito::encode_canonical(&StageRuntimeCarrierArtifactV1 {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::new(71),
                Hash::new(b"carrying frame budget"),
            ),
            code: vec![0xA5; CODE],
        })
        .expect("encode the carrier fixture");
        let size = norito::core::Header::SIZE;
        let length = usize::try_from(u64::from_le_bytes(
            honest[size - 17..size - 9].try_into().unwrap(),
        ))
        .unwrap();
        let payload_start = honest.len() - length;
        assert_eq!(
            u64::from_le_bytes(honest[size - 9..size - 1].try_into().unwrap()),
            norito::core::hardware_crc64(&honest[payload_start..]),
            "the fixture reads the header's length and checksum"
        );
        // The code is the last field; its sequence count is the u64 just before its bytes.
        let count = honest.len() - CODE - 8;
        assert_eq!(
            honest[count..count + 8],
            u64::try_from(CODE).unwrap().to_le_bytes(),
            "the fixture finds the code length prefix"
        );
        let mut frame = honest;
        frame[count..count + 8].copy_from_slice(&declared.to_le_bytes());
        let checksum = norito::core::hardware_crc64(&frame[payload_start..]);
        frame[size - 9..size - 1].copy_from_slice(&checksum.to_le_bytes());
        let carrying = norito::encode_canonical(&InstructionBox::from(
            OpaqueInstructionV1::new(StageRuntimeCarrierArtifactV1::WIRE_ID, frame.clone())
                .expect("well-formed wire ID"),
        ))
        .expect("encode the carrying frame");
        (frame, carrying)
    }

    /// A proposal by `account` whose one instruction is a tolerant envelope with a declared code
    /// length that fits its own frame's canonical budget but not the remaining element budget of
    /// the instruction frame that carries it (review finding 1).
    ///
    /// On its own the envelope is merely invalid (it holds fewer bytes than it declares) and
    /// decodes as an opaque envelope. Carried, the carrying frame's budget refuses: that frame
    /// fails on every node, so the proposal is not a multisig instruction.
    pub(crate) fn proposal_with_an_over_budget_tolerant_frame(
        account: AccountId,
    ) -> InstructionBox {
        let refused = |bytes: &[u8]| {
            norito::decode_canonical::<InstructionBox>(bytes)
                .err()
                .is_some_and(|error| error.decode_resource_error().is_some())
        };
        let declared = (16_384_u64..=8 * 16_500)
            .rev()
            .step_by(64)
            .find(|declared| {
                let (frame, carrying) = declared_code_frames(*declared);
                // Its own budget admits the declared length: alone it is invalid, not refused.
                norito::decode_canonical::<StageRuntimeCarrierArtifactV1>(&frame)
                    .err()
                    .is_some_and(|error| error.decode_resource_error().is_none())
                    && refused(&carrying)
            })
            .expect("a declared length that only the carrying frame's budget refuses");
        let (frame, _) = declared_code_frames(declared);
        let envelope = OpaqueInstructionV1::new(StageRuntimeCarrierArtifactV1::WIRE_ID, frame)
            .expect("well-formed wire ID");
        proposal(account, vec![InstructionBox::from(envelope)])
    }

    /// A proposal by `account` whose one instruction is a tolerant envelope declaring a code
    /// length that no frame-derived limit admits: its own frame's canonical budget and the
    /// carrying instruction frame's both refuse it (Ruling 51, finding 1).
    ///
    /// It is invalid in itself, so it stays an opaque envelope and the proposal is a multisig
    /// instruction, under any observer, as on main.
    pub(crate) fn proposal_with_a_tolerant_frame_invalid_in_itself(
        account: AccountId,
    ) -> InstructionBox {
        let (frame, _) = declared_code_frames(u64::MAX >> 8);
        let envelope = OpaqueInstructionV1::new(StageRuntimeCarrierArtifactV1::WIRE_ID, frame)
            .expect("well-formed wire ID");
        proposal(account, vec![InstructionBox::from(envelope)])
    }

    /// Whether `multisig` is a proposal whose one instruction is an opaque envelope.
    pub(crate) fn proposes_one_opaque_envelope(
        multisig: &iroha_executor_data_model::isi::multisig::MultisigInstructionBox,
    ) -> bool {
        matches!(
            multisig,
            iroha_executor_data_model::isi::multisig::MultisigInstructionBox::Propose(proposal)
                if matches!(proposal.instructions.as_slice(), [only] if only.as_opaque().is_some())
        )
    }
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
                instructions_allow_multisig_envelope_authority(&values).unwrap(),
                baseline_accepts
            );
            assert_eq!(
                instructions_allow_multisig_envelope_authority_with_selection(
                    &values,
                    &catalog.baseline
                )
                .unwrap(),
                baseline_accepts
            );
            assert!(
                instructions_allow_multisig_envelope_authority_with_selection(
                    &values,
                    &catalog.ironwood.as_ref().unwrap().selection
                )
                .unwrap()
            );
        }
    }

    // B15 (review F2, F4): a valid multisig proposal is recognized or deferred at every
    // allocation ceiling of a node-local scope, never refused as an ordinary transaction. The
    // proposal carries a tolerant nested envelope (SetAccountSigningKeyV1), whose own observer
    // used to close before the refusal was classified.
    #[test]
    fn multisig_envelope_recognition_defers_a_local_refusal_at_every_ceiling() {
        use iroha_data_model::isi::account_signing_key::SetAccountSigningKeyV1;
        use iroha_executor_data_model::isi::multisig::{MultisigProposalNonce, MultisigPropose};
        let key = KeyPair::try_from_seed(vec![8; 32], Algorithm::Ed25519).expect("seed");
        let proposal: InstructionBox = MultisigPropose::new(
            account(9),
            MultisigProposalNonce::new([0x15; 32]).unwrap(),
            vec![InstructionBox::from(SetAccountSigningKeyV1::install(
                account(9),
                key.public_key().clone(),
            ))],
            None,
        )
        .into();
        let instructions = vec![proposal];
        let executable = Executable::Instructions(instructions.clone().into());
        let signer = account(7);
        let catalog = crate::runtime::release_catalog().unwrap();
        let selection = &catalog.baseline;
        let envelope = || {
            instructions_allow_multisig_envelope_authority_with_selection(&instructions, selection)
        };
        let unregistered =
            || allows_unregistered_authority_with_selection(&executable, &signer, selection);
        assert!(envelope().unwrap());
        assert!(unregistered().unwrap());
        let (mut ceiling, mut deferred) = (0_usize, 0_usize);
        loop {
            let limits =
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, ceiling, usize::MAX);
            let outcome = (
                norito::with_decode_limits_scope(limits, envelope),
                norito::with_decode_limits_scope(limits, unregistered),
            );
            match outcome {
                (Ok(true), Ok(true)) => break,
                (Err(_), Err(_)) => deferred += 1,
                other => panic!("a local refusal at allocation ceiling {ceiling} became {other:?}"),
            }
            ceiling += if ceiling < 4096 { 1 } else { ceiling / 64 };
            assert!(ceiling < 1 << 30, "the proposal never parsed");
        }
        assert!(deferred > 0, "the sweep never reached the parse");
    }

    // B15 (review finding 1): the proposal's tolerant envelope declares more code than the
    // remaining budget of the instruction frame that carries it. That frame fails on every node,
    // so the proposal is not a multisig envelope. The first cut of this unit parsed under an
    // outer observer, which made the nested tolerant decoder take the carrying frame's refusal for
    // its own frame's invalidity and keep the envelope opaque: the proposal was recognized, and
    // an absent authority or a multisig account signing directly gained its exemption.
    #[test]
    fn a_carrying_frames_budget_refusal_is_not_an_envelope() {
        let proposal = parse_fixtures::proposal_with_an_over_budget_tolerant_frame(account(9));
        let catalog = crate::runtime::release_catalog().unwrap();
        let selection = &catalog.baseline;
        // Without an observer the carrying frame's refusal fails the parse.
        assert!(
            crate::runtime::ironwood::admission::multisig_instruction(&proposal, selection)
                .is_err()
        );
        assert!(matches!(
            multisig_instruction_attempt(&proposal, selection),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        assert!(matches!(
            multisig_envelope_attempt(&proposal, selection),
            Ok(None)
        ));
        let instructions = vec![proposal];
        assert!(matches!(
            instructions_allow_multisig_envelope_authority_with_selection(&instructions, selection),
            Ok(false)
        ));
        let executable = Executable::Instructions(instructions.into());
        assert!(matches!(
            allows_unregistered_authority_with_selection(&executable, &account(7), selection),
            Ok(false)
        ));
    }

    // B15 (Ruling 51, finding 1): the proposal's tolerant envelope declares a code length that its
    // own frame's budget and the carrying instruction frame's budget both refuse. It is invalid in
    // itself, so main keeps it opaque and recognizes the proposal, with or without an outer
    // observer. The second cut parsed under an outer observer that met the carrying frame's
    // refusal first, so the proposal was "not a multisig instruction" there: an otherwise valid
    // proposal, which main stores, was rejected for ever as a custom instruction.
    #[test]
    fn a_frame_invalid_in_itself_keeps_its_proposal_a_multisig_instruction() {
        let proposal = parse_fixtures::proposal_with_a_tolerant_frame_invalid_in_itself(account(9));
        let catalog = crate::runtime::release_catalog().unwrap();
        let selection = &catalog.baseline;
        // Without an observer, as on main.
        let plain = crate::runtime::ironwood::admission::multisig_instruction(&proposal, selection)
            .expect("recognized without an observer");
        assert!(parse_fixtures::proposes_one_opaque_envelope(&plain));
        let observed = multisig_instruction_attempt(&proposal, selection)
            .unwrap_or_else(|_| panic!("recognized under the helper's observer"));
        assert!(parse_fixtures::proposes_one_opaque_envelope(&observed));
        assert!(matches!(
            multisig_envelope_attempt(&proposal, selection),
            Ok(Some(_))
        ));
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
        assert!(allows_unregistered_authority(&self_registration, &authority).unwrap());
        assert!(!allows_unregistered_authority(&self_registration, &account(2)).unwrap());
        let log = Executable::Instructions(
            vec![InstructionBox::from(iroha_data_model::isi::Log::new(
                iroha_data_model::Level::INFO,
                "not a registration".to_owned(),
            ))]
            .into(),
        );
        assert!(!allows_unregistered_authority(&log, &authority).unwrap());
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
        assert!(allows_unregistered_authority(&keepalive, &account(1)).unwrap());
        let secp256k1 =
            KeyPair::try_from_seed(vec![2; 32], Algorithm::Secp256k1).expect("deterministic seed");
        assert!(
            !allows_unregistered_authority(
                &keepalive,
                &AccountId::new(secp256k1.public_key().clone())
            )
            .unwrap()
        );
        let ed25519 =
            KeyPair::try_from_seed(vec![3; 32], Algorithm::Ed25519).expect("deterministic seed");
        let multisig = AccountId::new_multisig(
            MultisigPolicy::new(
                1,
                vec![MultisigMember::new(ed25519.public_key().clone(), 1).expect("member")],
            )
            .expect("policy"),
        );
        assert!(!allows_unregistered_authority(&keepalive, &multisig).unwrap());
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
            assert!(allows_unregistered_authority(&advance, &account(seed)).unwrap());
        }
        let backfill = executable(SccpLcAdvanceV1::Backfill {
            segment: SccpLcSegmentV1::Ethereum(EthereumHeaderSegmentV1 {
                headers: Vec::new(),
            }),
        });
        assert!(
            !allows_unregistered_authority(&backfill, &account(1)).unwrap(),
            "a Backfill pays the ordinary fee, so its authority must exist"
        );
    }
}
