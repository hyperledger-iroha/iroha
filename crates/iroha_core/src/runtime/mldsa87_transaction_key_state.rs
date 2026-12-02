//! Original controller revocation and retention of committed ML-DSA-87 enrollment generations.

use iroha_data_model::{
    account::AccountId,
    isi::{
        InstructionBox, error::InstructionExecutionError,
        mldsa87_transaction_key::SetMlDsa87TransactionKeyV1,
    },
    runtime::definition::{DefinitionId, RootSelectionV1},
    transaction::mldsa87_enrollment::MlDsa87TransactionKeyRecordV1 as Record,
};
use mv::storage::StorageReadOnly as _;

use crate::state::{StateTransaction, WorldReadOnly};

const TABLE: &str = "world.mldsa87_transaction_keys";
const WIRE: &str = SetMlDsa87TransactionKeyV1::WIRE_ID;

/// An active member retains an ordinary algorithm which can sign its own revocation.
pub(crate) fn original_algorithm_allowed(
    account: &AccountId,
    policy: Option<&iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1>,
) -> bool {
    account
        .try_signatory()
        .zip(policy)
        .is_some_and(|(signer, policy)| policy.allows(signer.algorithm()))
}

/// Only the exact original controller can complete an existing enrollment under a restriction.
pub(super) fn completes_enrollment(
    tx: &StateTransaction<'_, '_>,
    instruction: &InstructionBox,
) -> bool {
    let Some(request) = instruction
        .as_any()
        .downcast_ref::<SetMlDsa87TransactionKeyV1>()
    else {
        return false;
    };
    if request.key_digest.is_some() {
        return false;
    }
    let Some(member) = tx
        .mldsa87_enrollment
        .as_ref()
        .and_then(|source| source.original_member(request))
    else {
        return false;
    };
    Record::successor(
        tx.world.mldsa87_transaction_keys().get(member).copied(),
        request.expected_generation,
        None,
    )
    .is_some()
}

/// An original member must revoke an active key before its account can be removed or rekeyed.
pub(crate) fn guard_account_removal(
    world: &impl WorldReadOnly,
    account: &AccountId,
) -> Result<(), InstructionExecutionError> {
    // A dormant table is empty. Unrelated accounts and tombstones need no catalog lookup.
    if world
        .mldsa87_transaction_keys()
        .get(account)
        .is_none_or(|row| row.key_digest.is_none())
    {
        return Ok(());
    }
    let selected = authority(world.runtime_selection())
        .map_err(|reason| InstructionExecutionError::InvariantViolation(reason.into()))?;
    if selected.installed {
        return Err(InstructionExecutionError::InvariantViolation(
            "the original member must revoke its active ML-DSA-87 transaction key before account removal or rekey".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EnrollmentAuthority {
    installed: bool,
    revocation: Option<(DefinitionId, DefinitionId)>,
}

/// Resolve this release's original bindings and storage under the actual committed selection.
fn authority(selection: &RootSelectionV1) -> Result<EnrollmentAuthority, String> {
    let catalog = super::release_catalog().map_err(|error| error.to_string())?;
    let installed = catalog
        .world_storage
        .get(TABLE)
        .is_some_and(|storage| selection.installed_storage.binary_search(storage).is_ok());
    let revocation = catalog
        .mldsa87_enrollment_binding(selection)
        .map_err(|error| error.to_string())?
        .filter(|_| super::obligations::executable(selection, WIRE))
        .map(|binding| (binding.interface, binding.implementation));
    Ok(EnrollmentAuthority {
        installed,
        revocation,
    })
}

/// Persisted generations require their original storage; a live key also needs its revocation route.
pub(crate) fn validate_retained_selection(
    selection: &RootSelectionV1,
    occupied: bool,
    active: bool,
) -> Result<(), String> {
    if !occupied && !active {
        return Ok(());
    }
    let authority = authority(selection)?;
    if !authority.installed {
        return Err(
            "ML-DSA-87 enrollment replay generations require their original storage".into(),
        );
    }
    if active && authority.revocation.is_none() {
        return Err(
            "active ML-DSA-87 transaction keys require their original revocation binding".into(),
        );
    }
    Ok(())
}

/// Prevent activation from adopting stray keys or retirement from stranding original generations.
pub(super) fn check_transition(
    world: &impl WorldReadOnly,
    before: &RootSelectionV1,
    after: &RootSelectionV1,
) -> Result<(), String> {
    let previous = authority(before)?;
    let next = authority(after)?;
    if previous == next {
        return Ok(());
    }
    let rows = world.mldsa87_transaction_keys();
    let occupied = rows.iter().next().is_some();
    if occupied && !previous.installed {
        return Err("ML-DSA-87 enrollment activation cannot adopt preexisting rows".into());
    }
    if occupied && !next.installed {
        return Err(
            "ML-DSA-87 enrollment replay generations require their original storage".into(),
        );
    }
    if previous.revocation != next.revocation
        && rows.iter().any(|(_, row)| row.key_digest.is_some())
    {
        return Err(
            "active ML-DSA-87 transaction keys require their original revocation binding".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use iroha_crypto::Hash;
    use iroha_data_model::{
        Registrable,
        account::Account,
        prelude::BlockHeader,
        runtime::definition::{RestrictionEntryV1, RestrictionV1},
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};

    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        smartcontracts::Execute,
        state::{State, World},
    };

    #[test]
    fn closed_enrollment_preserves_exact_original_controller_revocation_and_generation() {
        for restriction in [
            RestrictionV1::AdmissionClosed(1),
            RestrictionV1::CompletionOnly(1),
        ] {
            check_controller_revocation(restriction);
        }
    }

    fn capture(
        tx: &mut StateTransaction<'_, '_>,
        who: &AccountId,
        instruction: &InstructionBox,
    ) -> Option<super::super::mldsa87_transaction::DirectEnrollment> {
        use crate::state::StateReadOnly;
        let signed = TransactionBuilder::new(
            *tx.network_id(),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(50_000_000)),
        )
        .with_instructions([instruction.clone()])
        .sign(ALICE_KEYPAIR.private_key());
        tx.current_tx_hash = Some(signed.hash());
        tx.current_network_entrypoint_hash = Some(signed.hash_as_entrypoint());
        tx.tx_call_hash = Some(Hash::from(signed.hash_as_entrypoint()));
        tx.current_entrypoint_index = Some(0);
        super::super::mldsa87_transaction::capture_enrollment(
            tx,
            &signed,
            who,
            instruction,
            0,
            true,
        )
        .unwrap()
    }

    #[test]
    fn signed_enrollment_requires_exact_governed_service_storage_and_bindings() {
        use iroha_data_model::runtime::lifecycle::RuntimeRejectionV1;

        for case in [
            "selected",
            "service",
            "raw",
            "storage",
            "interface",
            "disabled",
            "disabled revocation",
        ] {
            let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
            world
                .set_parameter_for_testing(
                    crate::sumeragi::test_chain::crypto_fixture_policy()
                        .into_parameter()
                        .unwrap(),
                )
                .unwrap();
            let baseline = world.runtime_selection.view().get().clone();
            crate::runtime::activate_additions_for_testing(
                &world,
                super::super::catalog::additions::MLDSA87_TRANSACTION_KEYS.module,
            )
            .unwrap();
            let catalog = super::super::release_catalog().unwrap();
            let mut b = world.block();
            let fields = &mut *b;
            let selection = fields.runtime_selection.get_mut();
            let binding = selection
                .bindings
                .iter_mut()
                .find(|row| row.wire_id == WIRE)
                .unwrap();
            match case {
                "selected" => {}
                "service" => selection.services_profile = baseline.services_profile,
                "raw" => {
                    let starter = catalog
                        .additions
                        .iter()
                        .find(|a| {
                            a.module
                                == super::super::catalog::additions::MLDSA87_TRANSACTION_KEYS.module
                        })
                        .unwrap();
                    selection.services_profile = baseline.services_profile;
                    binding.interface = starter.interfaces[WIRE];
                    binding.implementation = starter.implementation;
                    // Published starter descriptors make this a readable predecessor. The
                    // uncomposed binding still lacks the governed signing service.
                    for id in [binding.interface, binding.implementation] {
                        let descriptor = &catalog.definitions[&id];
                        assert_eq!(descriptor.id().unwrap(), id);
                        fields.runtime_definitions.insert(id, descriptor.clone());
                        selection.active.push(id);
                    }
                    selection.active.sort_unstable();
                    selection.active.dedup();
                }
                "storage" => selection
                    .installed_storage
                    .retain(|id| id != &catalog.world_storage[TABLE]),
                "interface" => binding.interface = baseline.kernel,
                "disabled" | "disabled revocation" => {
                    selection.restrictions.push(RestrictionEntryV1 {
                        definition: binding.interface,
                        restriction: RestrictionV1::Disabled(1),
                    });
                    selection.restrictions.sort_by_key(|row| row.definition);
                }
                _ => unreachable!(),
            }
            let selected_interface = binding.interface;
            b.commit();
            let state = State::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            );
            let mut block = state.block(BlockHeader::new(
                NonZeroU64::new(2).unwrap(),
                None,
                None,
                2_000,
                0,
            ));
            let mut tx = block.transaction();
            let digest = Some(Hash::new(b"owner key"));
            let previous = (case == "disabled revocation").then(|| {
                let active = Record::successor(None, 0, digest).unwrap();
                tx.world
                    .mldsa87_transaction_keys
                    .insert(ALICE_ID.clone(), active);
                active
            });
            let request = SetMlDsa87TransactionKeyV1 {
                expected_generation: previous.map_or(0, |record| record.generation.get()),
                key_digest: if previous.is_some() { None } else { digest },
            };
            let instruction = InstructionBox::from(request.clone());
            tx.mldsa87_enrollment = capture(&mut tx, &ALICE_ID, &instruction);
            assert!(tx.mldsa87_enrollment.is_some());
            let next = Record::successor(previous, request.expected_generation, request.key_digest)
                .unwrap();
            let result = request.execute(&ALICE_ID, &mut tx);
            let stored = tx.world.mldsa87_transaction_keys().get(&ALICE_ID);
            if case == "selected" {
                result.expect("selected owner signed installation");
                assert_eq!(stored, Some(&next));
            } else {
                let expected = if matches!(case, "disabled" | "disabled revocation") {
                    InstructionExecutionError::Runtime(RuntimeRejectionV1::DefinitionRestricted {
                        definition: selected_interface,
                        restriction: RestrictionV1::Disabled(1),
                    })
                } else {
                    InstructionExecutionError::InvariantViolation(
                        "ML-DSA-87 enrollment requires its governed service, binding and storage"
                            .into(),
                    )
                };
                assert_eq!(result.expect_err(case), expected, "{case}");
                assert_eq!(stored, previous.as_ref(), "{case}");
            }
        }
    }

    #[test]
    fn ordered_policy_changes_cannot_strand_original_mldsa87_revocation() {
        use iroha_crypto::Algorithm;
        use iroha_data_model::{
            crypto_admission_policy::CryptoAdmissionPolicyV1,
            isi::{SetParameter, error::InvalidParameterError},
        };

        const RETAIN_ORIGINAL: &str = "ordinary crypto policy must retain the original algorithm of every active ML-DSA-87 enrollment until revocation";
        let ordinary = Algorithm::Ed25519;
        let alternative = Algorithm::Secp256k1;
        assert_eq!(ALICE_ID.expect_single_signatory().algorithm(), ordinary);
        let policy = |v| {
            CryptoAdmissionPolicyV1::new(v)
                .unwrap()
                .into_parameter()
                .unwrap()
        };
        let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
        world
            .set_parameter_for_testing(policy(vec![ordinary, alternative]))
            .unwrap();
        crate::runtime::activate_additions_for_testing(
            &world,
            super::super::catalog::additions::MLDSA87_TRANSACTION_KEYS.module,
        )
        .unwrap();
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(
            NonZeroU64::new(2).unwrap(),
            None,
            None,
            2_000,
            0,
        ));
        let mut tx = block.transaction();
        let execute = |tx: &mut StateTransaction<'_, '_>, expected_generation, digest| {
            let request = SetMlDsa87TransactionKeyV1 {
                expected_generation,
                key_digest: digest,
            };
            tx.mldsa87_enrollment = capture(tx, &ALICE_ID, &InstructionBox::from(request.clone()));
            assert!(tx.mldsa87_enrollment.is_some());
            request.execute(&ALICE_ID, tx)
        };
        let change = |tx: &mut StateTransaction<'_, '_>, algorithms| {
            SetParameter::new(policy(algorithms)).execute(&ALICE_ID, tx)
        };
        let key = Some(Hash::new(b"original"));
        // The enrollment can arrive after parameter preparation and before publication.
        let prepared = tx
            .prepare_parameter_change(&policy(vec![alternative]), None, None)
            .unwrap();
        execute(&mut tx, 0, key).unwrap();
        let rejected = tx.world.install_parameter_change(prepared).unwrap_err();
        assert_eq!(rejected.to_string(), RETAIN_ORIGINAL);
        change(&mut tx, vec![ordinary]).expect("an unrelated algorithm can leave");
        let rejected = change(&mut tx, vec![alternative]).unwrap_err();
        assert_eq!(
            rejected,
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                RETAIN_ORIGINAL.to_owned()
            ))
        );
        assert_eq!(
            tx.world
                .parameters
                .get()
                .crypto_policy()
                .unwrap()
                .allowed_algorithms(),
            &[ordinary]
        );
        execute(&mut tx, 1, None).unwrap();
        change(&mut tx, vec![alternative]).expect("revocation frees the ordinary algorithm");
        let rejected = execute(&mut tx, 2, key).unwrap_err();
        assert!(
            rejected
                .to_string()
                .contains("successor ordinary crypto policy")
        );
        assert_eq!(
            tx.world.mldsa87_transaction_keys().get(&ALICE_ID),
            Some(&Record {
                generation: NonZeroU64::new(2).unwrap(),
                key_digest: None
            })
        );
        change(&mut tx, vec![ordinary, alternative]).unwrap();
        execute(&mut tx, 2, key)
            .expect("the next generation can be enrolled after restoring the member algorithm");
    }

    fn check_controller_revocation(restriction: RestrictionV1) {
        let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
        world
            .set_parameter_for_testing(
                crate::sumeragi::test_chain::crypto_fixture_policy()
                    .into_parameter()
                    .unwrap(),
            )
            .unwrap();
        let baseline = world.runtime_selection.view().get().clone();
        crate::runtime::activate_additions_for_testing(
            &world,
            super::super::catalog::additions::MLDSA87_TRANSACTION_KEYS.module,
        )
        .unwrap();
        let selected = world.runtime_selection.view().get().clone();
        let binding = selected
            .bindings
            .iter()
            .find(|b| b.wire_id == WIRE)
            .unwrap()
            .clone();
        let active = Record::successor(None, 0, Some(Hash::new(b"old key"))).unwrap();
        let mut closure = selected.clone();
        closure.restrictions.push(RestrictionEntryV1 {
            definition: binding.interface,
            restriction,
        });
        closure.restrictions.sort_by_key(|r| r.definition);
        let mut disabled = closure.clone();
        disabled
            .restrictions
            .iter_mut()
            .find(|r| r.definition == binding.interface)
            .unwrap()
            .restriction = RestrictionV1::Disabled(1);
        assert_eq!(
            check_transition(&world.view(), &baseline, &selected),
            Ok(())
        );
        {
            let mut block = world.block();
            *block.runtime_selection.get_mut() = closure.clone();
            block
                .mldsa87_transaction_keys
                .insert(ALICE_ID.clone(), active);
            block.commit();
        }
        assert!(check_transition(&world.view(), &baseline, &selected).is_err());
        assert!(check_transition(&world.view(), &selected, &baseline).is_err());
        assert_eq!(check_transition(&world.view(), &selected, &closure), Ok(()));
        assert!(check_transition(&world.view(), &closure, &disabled).is_err());
        let mut without_service = closure.clone();
        without_service.services_profile = baseline.services_profile;
        assert!(check_transition(&world.view(), &closure, &without_service).is_err());
        assert!(validate_retained_selection(&without_service, true, true).is_err());

        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let request = SetMlDsa87TransactionKeyV1 {
            expected_generation: 1,
            key_digest: None,
        };
        let instruction = InstructionBox::from(request.clone());
        let mut block = state.block(BlockHeader::new(
            NonZeroU64::new(2).unwrap(),
            None,
            None,
            2_000,
            0,
        ));
        let mut tx = block.transaction();
        let resolve = |tx: &StateTransaction<'_, '_>, i: &InstructionBox| {
            crate::runtime::resolve_executing(tx, i)
        };
        assert!(resolve(&tx, &instruction).is_err());
        assert!(capture(&mut tx, &BOB_ID, &instruction).is_none());
        tx.mldsa87_enrollment = capture(&mut tx, &ALICE_ID, &instruction);
        assert!(tx.mldsa87_enrollment.is_some());
        assert!(
            resolve(
                &tx,
                &SetMlDsa87TransactionKeyV1 {
                    key_digest: Some(Hash::new(b"replacement")),
                    ..request.clone()
                }
                .into()
            )
            .is_err()
        );
        assert!(
            resolve(
                &tx,
                &SetMlDsa87TransactionKeyV1 {
                    expected_generation: 2,
                    ..request.clone()
                }
                .into()
            )
            .is_err()
        );
        assert_eq!(
            resolve(&tx, &instruction).unwrap(),
            Some(binding.implementation)
        );
        request.execute(&ALICE_ID, &mut tx).unwrap();
        let revoked = Record::successor(Some(active), 1, None).unwrap();
        assert_eq!(
            tx.world.mldsa87_transaction_keys().get(&ALICE_ID),
            Some(&revoked)
        );
        assert!(tx.mldsa87_enrollment.is_none());
        assert!(resolve(&tx, &instruction).is_err());
        assert_eq!(check_transition(&*tx.world, &closure, &disabled), Ok(()));
        assert_eq!(
            check_transition(&*tx.world, &closure, &without_service),
            Ok(())
        );
        assert_eq!(
            validate_retained_selection(&without_service, true, false),
            Ok(())
        );
        assert!(check_transition(&*tx.world, &disabled, &baseline).is_err());
    }
}
