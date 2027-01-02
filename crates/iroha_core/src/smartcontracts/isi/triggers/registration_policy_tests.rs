// Who may register triggers once genesis installs the list of registrars.
fn registrar_list(registrars: &[AccountId]) -> Parameter {
    Parameter::Custom(
        iroha_data_model::parameter::trigger_registration::custom_parameter(registrars)
            .expect("bounded registrar list"),
    )
}
/// The signed root scope every genesis commits. The executor requires it after block 1.
fn commit_global_root_scope(tx: &mut crate::state::StateTransaction<'_, '_>) {
    tx.world
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            iroha_data_model::block::consensus::SumeragiRootScope::Global,
        ))
        .expect("genesis commits the root scope");
}
fn run(
    tx: &mut crate::state::StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: impl Into<InstructionBox>,
) -> Result<(), ValidationFail> {
    crate::executor::Executor::Initial.execute_instruction(tx, authority, &instruction.into())
}
/// A refusal names the action, the network parameter and who can change it.
fn assert_not_listed(result: Result<(), ValidationFail>, action: &str) {
    let error = format!("{:?}", result.expect_err("an unlisted account is refused"));
    for part in [
        action,
        "only the accounts listed in the network parameter `trigger_registration_policy_v1`",
        "An account with CanSetParameters can add it",
    ] {
        assert!(error.contains(part), "`{part}` is missing in: {error}");
    }
}
fn stored(tx: &crate::state::StateTransaction<'_, '_>, id: &str) -> bool {
    let id: TriggerId = id.parse().unwrap();
    tx.world.triggers.inspect_by_id(&id, |_| ()).is_some()
        || tx.world.c10_triggers.get(&id).is_some()
}
fn call(id: &str, owner: &AccountId) -> Trigger {
    by_call_trigger(id.parse().unwrap(), owner.clone())
}
/// Alice and Bob exist, `genesis` runs in block 1 and `test` at height 2 of the same overlay.
fn with_registrars(
    registrars: Option<&[AccountId]>,
    genesis: impl FnOnce(&mut crate::state::StateTransaction<'_, '_>),
    test: impl FnOnce(&mut crate::state::StateTransaction<'_, '_>),
) {
    let state = State::new_for_testing(
        component_trigger_world(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    for addition in [
        crate::runtime::catalog::additions::DEFERRED_CONSENT,
        crate::runtime::catalog::additions::IVM_C10,
    ] {
        crate::runtime::activate_additions_for_testing(&state.world, addition.module).unwrap();
    }
    let mut block = state.block(BlockHeader::new(NonZeroU64::MIN, None, None, 1_000, 0));
    let mut tx = block.transaction();
    commit_global_root_scope(&mut tx);
    for account in [&*ALICE_ID, &*BOB_ID] {
        Register::account(Account::new(account.clone()))
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
    }
    if let Some(registrars) = registrars {
        SetParameter::new(registrar_list(registrars))
            .execute(&ALICE_ID, &mut tx)
            .expect("genesis installs the list");
    }
    genesis(&mut tx);
    tx._curr_block.set_height(NonZeroU64::new(2).unwrap());
    test(&mut tx);
}

#[test]
fn after_genesis_only_a_listed_account_registers_a_trigger() {
    with_registrars(
        None,
        |_| {},
        |tx| {
            run(tx, &BOB_ID, Register::trigger(call("free", &BOB_ID)))
                .expect("a network without the parameter keeps today's rule");
        },
    );
    with_registrars(
        Some(&[]),
        |_| {},
        |tx| {
            for account in [&*ALICE_ID, &*BOB_ID] {
                let result = run(tx, account, Register::trigger(call("own", account)));
                assert_not_listed(result, "cannot register trigger `own`");
                assert!(!stored(tx, "own"));
            }
        },
    );
    with_registrars(
        Some(&[BOB_ID.clone()]),
        |_| {},
        |tx| {
            run(tx, &BOB_ID, Register::trigger(call("listed", &BOB_ID))).expect("listed account");
            assert!(stored(tx, "listed"));
            let result = run(tx, &ALICE_ID, Register::trigger(call("other", &ALICE_ID)));
            assert_not_listed(result, "cannot register trigger `other`");
        },
    );
}

#[test]
fn the_list_comes_on_top_of_the_ownership_rules() {
    let consent = |owner: &AccountId| -> Permission {
        iroha_executor_data_model::permission::trigger::CanRegisterTrigger {
            authority: owner.clone(),
        }
        .into()
    };
    with_registrars(
        Some(&[BOB_ID.clone()]),
        |_| {},
        |tx| {
            // A listed account still needs the owner's consent.
            let foreign = || Register::trigger(call("foreign", &ALICE_ID));
            assert!(run(tx, &BOB_ID, foreign()).is_err());
            assert!(!stored(tx, "foreign"));
            run(
                tx,
                &ALICE_ID,
                Grant::account_permission(consent(&ALICE_ID), BOB_ID.clone()),
            )
            .expect("the owner consents");
            run(tx, &BOB_ID, foreign()).expect("listed and permitted by the owner");
            // The owner's own token is consent and never a place on the list.
            run(
                tx,
                &ALICE_ID,
                Grant::account_permission(consent(&ALICE_ID), ALICE_ID.clone()),
            )
            .expect("every account may issue its own token");
            let result = run(tx, &ALICE_ID, Register::trigger(call("self", &ALICE_ID)));
            assert_not_listed(result, "cannot register trigger `self`");
        },
    );
}

#[test]
fn the_c10_and_current_binding_registrations_follow_the_list() {
    use iroha_data_model::{
        isi::runtime_deferred::RegisterCurrentBindingTriggerV1,
        ivm_c10::{ActionC10V1, EventFilterBoxC10V1, RegisterTriggerC10V1, TriggerC10V1},
    };
    let c10 = || RegisterTriggerC10V1 {
        object: TriggerC10V1 {
            id: "c10".parse().unwrap(),
            action: ActionC10V1::new(
                Vec::<InstructionBox>::new(),
                Repeats::Exactly(1),
                BOB_ID.clone(),
                EventFilterBoxC10V1::ExecuteTrigger(
                    ExecuteTriggerEventFilter::new().for_trigger("c10".parse().unwrap()),
                ),
            )
            .unwrap(),
        },
    };
    let current = || RegisterCurrentBindingTriggerV1 {
        trigger: call("current", &BOB_ID),
    };
    with_registrars(
        Some(&[]),
        |_| {},
        |tx| {
            assert_not_listed(run(tx, &BOB_ID, c10()), "cannot register trigger `c10`");
            assert_not_listed(
                run(tx, &BOB_ID, current()),
                "cannot register trigger `current`",
            );
            assert!(!stored(tx, "c10") && !stored(tx, "current"));
        },
    );
    with_registrars(
        Some(&[BOB_ID.clone()]),
        |_| {},
        |tx| {
            run(tx, &BOB_ID, c10()).expect("listed C10 registration");
            run(tx, &BOB_ID, current()).expect("listed current-binding registration");
            assert!(stored(tx, "c10") && stored(tx, "current"));
        },
    );
}

#[test]
fn an_unlisted_owner_cannot_extend_wake_or_replace_its_genesis_trigger() {
    let flag: Name = TRIGGER_ENABLED_METADATA_KEY.parse().unwrap();
    let old: Name = "old".parse().unwrap();
    let mut metadata = Metadata::default();
    metadata.insert(flag.clone(), Json::new(false));
    metadata.insert(old.clone(), Json::new(1_u32));
    let limited = || {
        let id: TriggerId = "limited".parse().unwrap();
        Trigger::new(
            id.clone(),
            Action::new(
                Vec::<InstructionBox>::new(),
                Repeats::Exactly(3),
                BOB_ID.clone(),
                ExecuteTriggerEventFilter::new().for_trigger(id),
            )
            .unwrap()
            .with_metadata(metadata.clone()),
        )
    };
    let id: TriggerId = "limited".parse().unwrap();
    let key: Name = "note".parse().unwrap();
    for listed in [false, true] {
        let registrars = if listed {
            vec![BOB_ID.clone()]
        } else {
            Vec::new()
        };
        with_registrars(
            Some(&registrars),
            |tx| {
                Register::trigger(limited())
                    .execute(&ALICE_ID, tx)
                    .expect("genesis is free");
            },
            |tx| {
                let repeats = |tx: &crate::state::StateTransaction<'_, '_>| {
                    tx.world
                        .triggers
                        .inspect_by_id(&id, |action| *action.repeats())
                };
                let mint = run(tx, &BOB_ID, Mint::trigger_repetitions(5, id.clone()));
                let write = run(
                    tx,
                    &BOB_ID,
                    SetKeyValue::trigger(id.clone(), key.clone(), Json::new(1_u32)),
                );
                if listed {
                    mint.expect("listed owner adds repeats");
                    write.expect("listed owner writes metadata");
                    assert_eq!(repeats(tx), Some(Repeats::Exactly(8)));
                } else {
                    assert_not_listed(mint, "cannot add repeats to trigger `limited`");
                    assert_not_listed(write, "cannot write metadata of trigger `limited`");
                    assert_eq!(repeats(tx), Some(Repeats::Exactly(3)));
                }
                // Removing other metadata, making a trigger smaller or removing it stays open to
                // its owner. Removing the flag of a disabled trigger would wake it.
                let disabled = |tx: &crate::state::StateTransaction<'_, '_>| {
                    tx.world
                        .triggers
                        .inspect_by_id(&id, |action| !trigger_is_enabled(action.metadata()))
                };
                let wake = run(
                    tx,
                    &BOB_ID,
                    RemoveKeyValue::trigger(id.clone(), flag.clone()),
                );
                if listed {
                    wake.expect("listed owner wakes its trigger");
                } else {
                    assert_not_listed(wake, "cannot write metadata of trigger `limited`");
                }
                assert_eq!(disabled(tx), Some(!listed));
                run(
                    tx,
                    &BOB_ID,
                    RemoveKeyValue::trigger(id.clone(), old.clone()),
                )
                .unwrap();
                run(tx, &BOB_ID, Burn::trigger_repetitions(1, id.clone())).unwrap();
                run(tx, &BOB_ID, Unregister::trigger(id.clone())).unwrap();
                let again = run(tx, &BOB_ID, Register::trigger(limited()));
                if listed {
                    again.expect("listed owner registers again");
                } else {
                    assert_not_listed(again, "cannot register trigger `limited`");
                    assert!(!stored(tx, "limited"));
                }
            },
        );
    }
}

#[test]
fn removing_the_enabled_flag_follows_the_list_and_removing_other_metadata_does_not() {
    let id: TriggerId = "flagged".parse().unwrap();
    let flag: Name = TRIGGER_ENABLED_METADATA_KEY.parse().unwrap();
    let note: Name = "note".parse().unwrap();
    let mut metadata = Metadata::default();
    metadata.insert(flag.clone(), Json::new(false));
    metadata.insert(note.clone(), Json::new(1_u32));
    let flagged = || {
        Trigger::new(
            id.clone(),
            Action::new(
                Vec::<InstructionBox>::new(),
                Repeats::Exactly(1),
                BOB_ID.clone(),
                ExecuteTriggerEventFilter::new().for_trigger(id.clone()),
            )
            .unwrap()
            .with_metadata(metadata.clone()),
        )
    };
    let has = |tx: &crate::state::StateTransaction<'_, '_>, key: &Name| {
        tx.world
            .triggers
            .inspect_by_id(&id, |action| action.metadata().get(key).is_some())
            .expect("the trigger stays registered")
    };
    for listed in [false, true] {
        let registrars = if listed {
            vec![BOB_ID.clone()]
        } else {
            Vec::new()
        };
        with_registrars(
            Some(&registrars),
            |tx| {
                Register::trigger(flagged())
                    .execute(&ALICE_ID, tx)
                    .expect("genesis is free");
            },
            |tx| {
                let wake = run(
                    tx,
                    &BOB_ID,
                    RemoveKeyValue::trigger(id.clone(), flag.clone()),
                );
                if listed {
                    wake.expect("a listed owner removes the flag");
                } else {
                    assert_not_listed(wake, "cannot write metadata of trigger `flagged`");
                }
                assert_eq!(has(tx, &flag), !listed);
                run(
                    tx,
                    &BOB_ID,
                    RemoveKeyValue::trigger(id.clone(), note.clone()),
                )
                .expect("every owner removes other metadata");
                assert!(!has(tx, &note));
                assert_eq!(has(tx, &flag), !listed, "the flag stays as it was");
            },
        );
    }
}

#[test]
fn a_genesis_trigger_keeps_running_under_an_empty_list() {
    let state = State::new_for_testing(
        component_trigger_world(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let id: TriggerId = "genesis_service".parse().unwrap();
    let key: Name = "served".parse().unwrap();
    let mut block = state.block(BlockHeader::new(NonZeroU64::MIN, None, None, 1_000, 0));
    let mut tx = block.transaction_for_callback_testing();
    commit_global_root_scope(&mut tx);
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    SetParameter::new(registrar_list(&[]))
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    Register::trigger(Trigger::new(
        id.clone(),
        Action::new(
            vec![InstructionBox::from(SetKeyValue::account(
                ALICE_ID.clone(),
                key.clone(),
                Json::new(true),
            ))],
            Repeats::Exactly(2),
            ALICE_ID.clone(),
            ExecuteTriggerEventFilter::new().for_trigger(id.clone()),
        )
        .unwrap(),
    ))
    .execute(&ALICE_ID, &mut tx)
    .expect("genesis registers under an empty list");
    tx.apply_callback_for_testing().unwrap();
    block.commit_world_overlay_for_testing().unwrap();
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        None,
        None,
        2_000,
        0,
    ));
    let mut tx = block.transaction_for_callback_testing();
    ExecuteTrigger::new(id.clone())
        .execute(&ALICE_ID, &mut tx)
        .expect("the trigger still runs");
    assert!(
        tx.world
            .account(&ALICE_ID)
            .unwrap()
            .metadata()
            .get(&key)
            .is_some()
    );
    assert_eq!(
        tx.world
            .triggers
            .inspect_by_id(&id, |action| *action.repeats()),
        Some(Repeats::Exactly(1)),
        "the network counts the run itself"
    );
}

#[test]
fn only_genesis_installs_the_list_and_only_a_parameter_holder_changes_it() {
    let change = |registrars: &[AccountId]| SetParameter::new(registrar_list(registrars));
    let raw = |payload: &str| {
        Parameter::Custom(CustomParameter::new(
            "trigger_registration_policy_v1".parse().unwrap(),
            payload.parse::<Json>().unwrap(),
        ))
    };
    let operator = |tx: &mut crate::state::StateTransaction<'_, '_>| {
        tx.world.add_account_permission(
            &ALICE_ID,
            iroha_executor_data_model::permission::parameter::CanSetParameters.into(),
        );
    };
    with_registrars(None, operator, |tx| {
        let error = run(tx, &ALICE_ID, change(&[])).expect_err("an existing network has no switch");
        assert!(
            format!("{error:?}").contains("can only be installed by genesis"),
            "{error:?}"
        );
        run(tx, &BOB_ID, Register::trigger(call("still_free", &BOB_ID))).unwrap();
    });
    with_registrars(Some(&[]), operator, |tx| {
        assert!(run(tx, &BOB_ID, change(&[BOB_ID.clone()])).is_err());
        for invalid in ["42", "{}", r#"["nobody"]"#] {
            let error = run(tx, &ALICE_ID, SetParameter::new(raw(invalid)))
                .expect_err("an unreadable list is refused");
            assert!(
                format!("{error:?}").contains("must be a JSON array"),
                "{error:?}"
            );
        }
        run(tx, &ALICE_ID, change(&[BOB_ID.clone()])).expect("the holder lists an account");
        run(tx, &BOB_ID, Register::trigger(call("granted", &BOB_ID))).expect("now listed");
        run(tx, &ALICE_ID, change(&[])).expect("the holder removes it again");
        assert_not_listed(
            run(tx, &BOB_ID, Register::trigger(call("revoked", &BOB_ID))),
            "cannot register trigger `revoked`",
        );
        // A value no reader understands admits nobody, and the holder can repair it.
        tx.world.set_parameter_for_testing(raw("42")).unwrap();
        for account in [&*ALICE_ID, &*BOB_ID] {
            let error = run(tx, account, Register::trigger(call("closed", account)))
                .expect_err("an unreadable list admits nobody");
            assert!(
                format!("{error:?}").contains("is unreadable, so no account"),
                "{error:?}"
            );
            assert!(!stored(tx, "closed"));
        }
        run(tx, &ALICE_ID, change(&[BOB_ID.clone()])).expect("repair");
        run(tx, &BOB_ID, Register::trigger(call("repaired", &BOB_ID))).unwrap();
    });
}
